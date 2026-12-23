//! Workspace file tree scanning, fuzzy file search, atomic file writes,
//! and external file modification watching.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime};

use cpui::Waker;

#[derive(Debug, Clone)]
pub enum FileTreeNode {
    Dir {
        name: String,
        path: PathBuf,
        children: Vec<FileTreeNode>,
    },
    File {
        name: String,
        path: PathBuf,
    },
}

#[derive(Debug, Clone)]
pub struct FlatFile {
    pub name: String,
    pub rel_path: String,
    pub path: PathBuf,
}

/// Manages the currently opened folder / Obsidian Vault and its scanned Markdown tree.
#[derive(Debug, Default)]
pub struct Workspace {
    pub root: Option<PathBuf>,
    pub tree: Vec<FileTreeNode>,
    pub flat_files: Vec<FlatFile>,
    pub expanded_dirs: HashSet<PathBuf>,
}

impl Workspace {
    pub fn set_root(&mut self, dir: PathBuf) {
        let mut flat = Vec::new();
        let tree = scan_markdown_tree(&dir, &dir, 0, 5, &mut flat);
        // Auto-expand top-level folders so vault contents are immediately visible.
        self.expanded_dirs.clear();
        for node in &tree {
            if let FileTreeNode::Dir { path, .. } = node {
                self.expanded_dirs.insert(path.clone());
            }
        }
        self.tree = tree;
        self.flat_files = flat;
        self.root = Some(dir);
    }

    pub fn rescan(&mut self) -> bool {
        let Some(dir) = self.root.clone() else {
            return false;
        };
        let mut flat = Vec::new();
        self.tree = scan_markdown_tree(&dir, &dir, 0, 5, &mut flat);
        self.flat_files = flat;
        true
    }

    pub fn contains_and_missing(&self, path: &Path) -> bool {
        self.root.as_deref().is_some_and(|ws| path.starts_with(ws))
            && !self.flat_files.iter().any(|f| f.path == path)
    }

    pub fn toggle_dir(&mut self, dir: PathBuf) {
        if !self.expanded_dirs.remove(&dir) {
            self.expanded_dirs.insert(dir);
        }
    }

    pub fn resolve_wikilink(&self, current_file: Option<&Path>, note: &str) -> Option<PathBuf> {
        let normalized = note.strip_suffix(".md").unwrap_or(note);
        let with_md = format!("{normalized}.md");

        for base in [
            current_file.and_then(|p| p.parent()),
            self.root.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            for cand in [base.join(note), base.join(&with_md)] {
                if cand.is_file() {
                    return Some(cand);
                }
            }
        }

        let target_stem = Path::new(normalized)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(normalized);
        for entry in &self.flat_files {
            if entry
                .path
                .file_stem()
                .and_then(|s| s.to_str())
                .is_some_and(|stem| stem.eq_ignore_ascii_case(target_stem))
            {
                return Some(entry.path.clone());
            }
        }
        None
    }
}

type WatchTarget = Arc<Mutex<Option<(PathBuf, Option<SystemTime>)>>>;

/// Lightweight single-file modification watcher (450ms stat on active file only; zero CPU when no file open).
pub struct FileWatcher {
    target: WatchTarget,
    changed: Arc<AtomicBool>,
    started: bool,
}

impl Default for FileWatcher {
    fn default() -> Self {
        Self {
            target: Arc::new(Mutex::new(None)),
            changed: Arc::new(AtomicBool::new(false)),
            started: false,
        }
    }
}

impl FileWatcher {
    pub fn ensure_started(&mut self, waker: Waker) {
        if self.started {
            return;
        }
        self.started = true;
        let target = Arc::clone(&self.target);
        let changed = Arc::clone(&self.changed);
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_millis(450));
            let mut guard = match target.lock() {
                Ok(g) => g,
                Err(_) => break,
            };
            if let Some((path, last_mtime)) = guard.as_mut() {
                let current_mtime = std::fs::metadata(&*path)
                    .ok()
                    .and_then(|m| m.modified().ok());
                if current_mtime.is_some() && current_mtime != *last_mtime {
                    *last_mtime = current_mtime;
                    changed.store(true, Ordering::Release);
                    waker.wake();
                }
            }
        });
    }

    pub fn watch(&self, path: Option<&Path>) -> Option<SystemTime> {
        let mtime = path.and_then(|p| std::fs::metadata(p).ok().and_then(|m| m.modified().ok()));
        if let Ok(mut guard) = self.target.lock() {
            *guard = path.map(|p| (p.to_path_buf(), mtime));
        }
        mtime
    }

    pub fn take_changed(&self) -> bool {
        self.changed.swap(false, Ordering::AcqRel)
    }
}

/// Atomically writes `bytes` to `path` via an exclusively created short temp file in the
/// target directory + `rename`. Resolves symlinks so saving updates the real target without
/// replacing the link; returns an explicit error on broken symlinks.
pub fn atomic_write_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let target = match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => std::fs::canonicalize(path).map_err(|e| {
            std::io::Error::new(
                e.kind(),
                format!("symlink target no longer exists ({e})"),
            )
        })?,
        _ => path.to_path_buf(),
    };
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    let prev_perms = std::fs::metadata(&target).ok().map(|m| m.permissions());

    let pid = std::process::id();
    let mut allocated = None;
    for attempt in 0u32..32 {
        let cand = parent.join(format!(".vellir.{pid}.{attempt}.tmp"));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&cand)
        {
            Ok(f) => {
                allocated = Some((cand, f));
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    let Some((tmp_path, mut file)) = allocated else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "failed to allocate unique temp file",
        ));
    };

    use std::io::Write;
    if let Err(err) = file.write_all(bytes).and_then(|()| file.flush()) {
        drop(file);
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err);
    }
    drop(file);
    if let Some(perms) = prev_perms {
        let _ = std::fs::set_permissions(&tmp_path, perms);
    }
    if let Err(err) = std::fs::rename(&tmp_path, &target) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(())
}

pub fn scan_markdown_tree(
    root: &Path,
    dir: &Path,
    depth: usize,
    max_depth: usize,
    flat: &mut Vec<FlatFile>,
) -> Vec<FileTreeNode> {
    let Ok(read_dir) = std::fs::read_dir(dir) else {
        return Vec::new();
    };

    let mut children: Vec<PathBuf> = read_dir.filter_map(|e| e.ok().map(|e| e.path())).collect();
    children.sort_by(|a, b| {
        let a_dir = a.is_dir();
        let b_dir = b.is_dir();
        b_dir
            .cmp(&a_dir)
            .then_with(|| a.file_name().cmp(&b.file_name()))
    });

    let mut nodes = Vec::new();
    for path in children {
        let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else {
            continue;
        };
        if name.starts_with('.') || name == "target" || name == "node_modules" {
            continue;
        }
        if path.is_dir() {
            if depth < max_depth {
                let sub_nodes = scan_markdown_tree(root, &path, depth + 1, max_depth, flat);
                if !sub_nodes.is_empty() {
                    nodes.push(FileTreeNode::Dir {
                        name,
                        path,
                        children: sub_nodes,
                    });
                }
            }
        } else if is_markdown_file(&path) {
            let rel_path = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .into_owned();
            flat.push(FlatFile {
                name: name.clone(),
                rel_path,
                path: path.clone(),
            });
            nodes.push(FileTreeNode::File { name, path });
        }
    }
    nodes
}

pub fn fuzzy_filter_files<'a>(files: &'a [FlatFile], query: &str) -> Vec<&'a FlatFile> {
    let q = query.trim();
    if q.is_empty() {
        return files.iter().collect();
    }
    let mut scored: Vec<(i32, &FlatFile)> = files
        .iter()
        .filter_map(|f| {
            let s_name = fuzzy_score(q, &f.name).map(|s| s + 20);
            let s_rel = fuzzy_score(q, &f.rel_path);
            let best = match (s_name, s_rel) {
                (Some(a), Some(b)) => Some(a.max(b)),
                (a, b) => a.or(b),
            }?;
            Some((best, f))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.rel_path.cmp(&b.1.rel_path)));
    scored.into_iter().map(|(_, f)| f).collect()
}

/// Simple, fast subsequence fuzzy scorer (favors consecutive & word-boundary matches).
pub fn fuzzy_score(query: &str, candidate: &str) -> Option<i32> {
    let q_chars: Vec<char> = query.chars().flat_map(char::to_lowercase).collect();
    if q_chars.is_empty() {
        return Some(0);
    }
    let c_chars: Vec<char> = candidate.chars().flat_map(char::to_lowercase).collect();
    let mut qi = 0usize;
    let mut score = 0i32;
    let mut prev_match: Option<usize> = None;

    for (ci, &ch) in c_chars.iter().enumerate() {
        if qi < q_chars.len() && ch == q_chars[qi] {
            score += 10;
            if prev_match == Some(ci.saturating_sub(1)) && ci > 0 {
                score += 8;
            }
            if ci == 0 || matches!(c_chars[ci - 1], '/' | '_' | '-' | ' ' | '.') {
                score += 6;
            }
            prev_match = Some(ci);
            qi += 1;
        }
    }

    if qi == q_chars.len() {
        Some(score - (c_chars.len() as i32 / 4))
    } else {
        None
    }
}

pub fn is_markdown_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "md" | "markdown" | "mdown" | "mkd" | "txt"
            )
        })
}

/// Formats a path with cached home-directory tilde compression and middle truncation so the
/// leaf folder name is always preserved without repeated env lookups per frame.
pub fn format_display_dir(path: &Path, max_chars: usize) -> String {
    static HOME_DIR: OnceLock<Option<String>> = OnceLock::new();
    let home = HOME_DIR.get_or_init(|| std::env::var("HOME").ok().filter(|h| !h.is_empty()));
    let parent = path.parent().unwrap_or(path);
    let raw = parent.display().to_string();
    let home_short = if let Some(home) = home.as_deref()
        && let Some(rest) = raw.strip_prefix(home)
    {
        if rest.is_empty() {
            "~".to_owned()
        } else {
            format!("~{rest}")
        }
    } else {
        raw
    };
    truncate_middle(&home_short, max_chars)
}

pub fn truncate_middle(s: &str, max_chars: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= max_chars || max_chars < 6 {
        return s.to_owned();
    }
    let head = (max_chars - 1) / 3;
    let tail = max_chars - 1 - head;
    let mut out = String::with_capacity(s.len());
    for &c in &chars[..head] {
        out.push(c);
    }
    out.push('…');
    for &c in &chars[chars.len() - tail..] {
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzzy_score_ranks_exact_and_boundary_matches_higher() {
        let s1 = fuzzy_score("no", "NOTES.md").unwrap();
        let s2 = fuzzy_score("no", "archive/long_doc_notes.md").unwrap();
        assert!(s1 > s2);
        assert!(fuzzy_score("xyz", "NOTES.md").is_none());
    }

    #[test]
    fn truncate_middle_preserves_leaf_directory_name() {
        let out = truncate_middle("~/Documents/Projects/vellir-notes", 24);
        assert!(out.starts_with("~/Docu"));
        assert!(out.contains('…'));
        assert!(out.ends_with("vellir-notes"));
    }

    #[test]
    fn atomic_write_preserves_symlinks_and_avoids_existing_tmp_files() {
        let dir = std::env::temp_dir().join(format!("vellir-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let real = dir.join("real.md");
        let link = dir.join("alias.md");
        let pre_tmp = dir.join(".real.md.vellir.tmp");
        std::fs::write(&real, "old").unwrap();
        std::fs::write(&pre_tmp, "untouched").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&real, &link).unwrap();

        #[cfg(unix)]
        {
            atomic_write_file(&link, b"updated").unwrap();
            assert!(
                std::fs::symlink_metadata(&link)
                    .unwrap()
                    .file_type()
                    .is_symlink()
            );
            assert_eq!(std::fs::read_to_string(&real).unwrap(), "updated");
            assert_eq!(std::fs::read_to_string(&pre_tmp).unwrap(), "untouched");

            let broken = dir.join("broken.md");
            std::os::unix::fs::symlink(dir.join("missing.md"), &broken).unwrap();
            assert!(atomic_write_file(&broken, b"nope").is_err());
            assert!(
                std::fs::symlink_metadata(&broken)
                    .unwrap()
                    .file_type()
                    .is_symlink()
            );
        }

        let long_name = format!("{}.md", "a".repeat(235));
        let long_path = dir.join(long_name);
        atomic_write_file(&long_path, b"long ok").unwrap();
        assert_eq!(std::fs::read_to_string(&long_path).unwrap(), "long ok");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
