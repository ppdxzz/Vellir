//! Workspace file tree scanning, fuzzy file search, atomic file writes,
//! and external file modification watching.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, SystemTime};

use cpui::Waker;

use crate::i18n::Locale;

const MAX_WORKSPACE_FILES: usize = 10_000;
const MAX_SEARCH_FILE_BYTES: u64 = 4 * 1024 * 1024;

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
    pub revision: u64,
}

impl Workspace {
    pub fn set_root(&mut self, dir: PathBuf) {
        let mut flat = Vec::new();
        let tree = scan_markdown_tree(&dir, &dir, 0, 10, &mut flat);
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
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn rescan(&mut self) -> bool {
        let Some(dir) = self.root.clone() else {
            return false;
        };
        let mut flat = Vec::new();
        self.tree = scan_markdown_tree(&dir, &dir, 0, 10, &mut flat);
        self.flat_files = flat;
        self.revision = self.revision.wrapping_add(1);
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

    pub fn expand_all(&mut self) {
        fn collect(nodes: &[FileTreeNode], out: &mut HashSet<PathBuf>) {
            for node in nodes {
                if let FileTreeNode::Dir { path, children, .. } = node {
                    out.insert(path.clone());
                    collect(children, out);
                }
            }
        }
        collect(&self.tree, &mut self.expanded_dirs);
    }

    pub fn collapse_all(&mut self) {
        self.expanded_dirs.clear();
    }

    pub fn has_expanded_dirs(&self) -> bool {
        !self.expanded_dirs.is_empty()
    }

    /// Expands all ancestor directories of `path` within the workspace root.
    pub fn reveal_path(&mut self, path: &Path) {
        let Some(root) = self.root.as_deref() else {
            return;
        };
        if !path.starts_with(root) {
            return;
        }
        let mut cur = path.parent();
        while let Some(dir) = cur {
            if dir == root {
                break;
            }
            self.expanded_dirs.insert(dir.to_path_buf());
            cur = dir.parent();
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
        if flat.len() >= MAX_WORKSPACE_FILES {
            break;
        }
        let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else {
            continue;
        };
        if name.starts_with('.') || name == "target" || name == "node_modules" {
            continue;
        }
        if path.is_dir() {
            // Skip symlinks to prevent directory traversal cycles.
            if std::fs::symlink_metadata(&path)
                .ok()
                .is_some_and(|m| m.file_type().is_symlink())
            {
                continue;
            }
            if depth < max_depth {
                let sub_nodes = scan_markdown_tree(root, &path, depth + 1, max_depth, flat);
                let show_empty_dir = sub_nodes.is_empty()
                    && name != "assets"
                    && is_truly_empty_dir(&path);
                if !sub_nodes.is_empty() || show_empty_dir {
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

fn is_truly_empty_dir(dir: &Path) -> bool {
    let Ok(mut rd) = std::fs::read_dir(dir) else {
        return false;
    };
    !rd.any(|entry| {
        entry
            .ok()
            .and_then(|e| e.file_name().into_string().ok())
            .is_some_and(|n| !n.starts_with('.'))
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FsOpError {
    EmptyName,
    InvalidChars,
    AlreadyExists,
    Io(String),
}

impl FsOpError {
    pub fn localize(&self, locale: Locale) -> String {
        let s = locale.strings();
        match self {
            Self::EmptyName => s.err_name_empty.to_owned(),
            Self::InvalidChars => s.err_name_invalid.to_owned(),
            Self::AlreadyExists => s.err_target_exists.to_owned(),
            Self::Io(msg) => format!("{}{msg}", s.err_fs_op_failed),
        }
    }
}

fn validate_entry_name(raw: &str) -> Result<&str, FsOpError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(FsOpError::EmptyName);
    }
    if trimmed == "."
        || trimmed == ".."
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains('\0')
    {
        return Err(FsOpError::InvalidChars);
    }
    Ok(trimmed)
}

/// Creates a new Markdown note inside `dir`, automatically appending `.md` when no
/// supported Markdown extension is present. Never overwrites existing files.
pub fn create_note_in_dir(dir: &Path, raw_name: &str) -> Result<PathBuf, FsOpError> {
    let name = validate_entry_name(raw_name)?;
    let candidate = Path::new(name);
    let final_name = if is_markdown_file(candidate) {
        name.to_owned()
    } else {
        format!("{name}.md")
    };
    let target = dir.join(final_name);
    if target.exists() {
        return Err(FsOpError::AlreadyExists);
    }
    atomic_write_file(&target, b"").map_err(|e| FsOpError::Io(e.to_string()))?;
    Ok(target)
}

/// Creates a new subfolder inside `dir`. Fails if a file or folder with that name exists.
pub fn create_folder_in_dir(dir: &Path, raw_name: &str) -> Result<PathBuf, FsOpError> {
    let name = validate_entry_name(raw_name)?;
    let target = dir.join(name);
    if target.exists() {
        return Err(FsOpError::AlreadyExists);
    }
    std::fs::create_dir(&target).map_err(|e| FsOpError::Io(e.to_string()))?;
    Ok(target)
}

/// Renames a file or folder within its parent directory. Preserves the original `.md`
/// extension if renaming a Markdown file without typing an extension.
pub fn rename_entry(old_path: &Path, raw_new_name: &str) -> Result<PathBuf, FsOpError> {
    let name = validate_entry_name(raw_new_name)?;
    let parent = old_path
        .parent()
        .ok_or_else(|| FsOpError::Io("Cannot determine parent directory".to_owned()))?;
    let final_name = if old_path.is_file()
        && is_markdown_file(old_path)
        && Path::new(name).extension().is_none()
    {
        let ext = old_path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("md");
        format!("{name}.{ext}")
    } else {
        name.to_owned()
    };
    let new_path = parent.join(final_name);
    if new_path == old_path {
        return Ok(new_path);
    }
    let case_only_rename = old_path
        .file_name()
        .and_then(|a| a.to_str())
        .zip(new_path.file_name().and_then(|b| b.to_str()))
        .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b) && a != b);
    if new_path.exists() && !case_only_rename {
        return Err(FsOpError::AlreadyExists);
    }
    std::fs::rename(old_path, &new_path).map_err(|e| FsOpError::Io(e.to_string()))?;
    Ok(new_path)
}

/// Duplicates a file into `<stem> copy.<ext>` (or `copy 2`, `copy 3`, ...) in the same directory.
pub fn duplicate_file(path: &Path) -> Result<PathBuf, FsOpError> {
    let parent = path
        .parent()
        .ok_or_else(|| FsOpError::Io("Cannot determine parent directory".to_owned()))?;
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Untitled");
    let ext = path.extension().and_then(|e| e.to_str());
    let mut candidate = match ext {
        Some(e) => parent.join(format!("{stem} copy.{e}")),
        None => parent.join(format!("{stem} copy")),
    };
    let mut idx = 2u32;
    while candidate.exists() && idx < 1000 {
        candidate = match ext {
            Some(e) => parent.join(format!("{stem} copy {idx}.{e}")),
            None => parent.join(format!("{stem} copy {idx}")),
        };
        idx += 1;
    }
    let bytes = std::fs::read(path).map_err(|e| FsOpError::Io(e.to_string()))?;
    atomic_write_file(&candidate, &bytes).map_err(|e| FsOpError::Io(e.to_string()))?;
    Ok(candidate)
}

/// Deletes a file or directory from disk.
pub fn delete_entry(path: &Path) -> Result<(), FsOpError> {
    if path.is_dir() {
        std::fs::remove_dir_all(path).map_err(|e| FsOpError::Io(e.to_string()))
    } else {
        std::fs::remove_file(path).map_err(|e| FsOpError::Io(e.to_string()))
    }
}

#[derive(Debug, Clone)]
pub struct WorkspaceSearchMatch {
    pub line_idx: usize,
    pub byte_start: usize,
    pub byte_len: usize,
    pub preview: String,
}

#[derive(Debug, Clone)]
pub struct WorkspaceSearchFile {
    pub path: PathBuf,
    pub rel_path: String,
    pub matches: Vec<WorkspaceSearchMatch>,
}

#[derive(Debug, Clone, Default)]
pub struct WorkspaceSearchResults {
    pub files: Vec<WorkspaceSearchFile>,
    pub total_matches: usize,
    pub truncated: bool,
}

struct SearchJob {
    generation: u64,
    files: Vec<FlatFile>,
    live_overrides: HashMap<PathBuf, String>,
    query: String,
    case_sensitive: bool,
    max_total_matches: usize,
}

struct SearchShared {
    pending: Mutex<Option<SearchJob>>,
    cv: Condvar,
    latest_gen: AtomicU64,
    shutdown: AtomicBool,
    completed: Mutex<Option<(u64, WorkspaceSearchResults)>>,
}

/// Non-blocking, generation-cancellable workspace full-text search engine.
///
/// Lazy-spawns a single background thread on first search and parks on a `Condvar` when idle
/// (0% idle CPU). Typing a new character increments `latest_gen`, cancelling stale scans between
/// files immediately so even 10,000-file Obsidian vaults never hitch the UI thread.
pub struct WorkspaceSearchEngine {
    shared: Arc<SearchShared>,
    started: bool,
    in_flight_gen: u64,
    completed_gen: u64,
}

impl std::fmt::Debug for WorkspaceSearchEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WorkspaceSearchEngine")
            .field("started", &self.started)
            .field("in_flight_gen", &self.in_flight_gen)
            .field("completed_gen", &self.completed_gen)
            .finish()
    }
}

impl Default for WorkspaceSearchEngine {
    fn default() -> Self {
        Self {
            shared: Arc::new(SearchShared {
                pending: Mutex::new(None),
                cv: Condvar::new(),
                latest_gen: AtomicU64::new(0),
                shutdown: AtomicBool::new(false),
                completed: Mutex::new(None),
            }),
            started: false,
            in_flight_gen: 0,
            completed_gen: 0,
        }
    }
}

impl Drop for WorkspaceSearchEngine {
    fn drop(&mut self) {
        self.shared.shutdown.store(true, Ordering::Release);
        self.shared.latest_gen.fetch_add(1, Ordering::AcqRel);
        if let Ok(mut guard) = self.shared.pending.lock() {
            *guard = None;
            self.shared.cv.notify_all();
        }
    }
}

impl WorkspaceSearchEngine {
    pub fn is_searching(&self) -> bool {
        self.in_flight_gen > self.completed_gen
    }

    pub fn cancel(&mut self) {
        let next_gen = self.shared.latest_gen.fetch_add(1, Ordering::AcqRel) + 1;
        self.in_flight_gen = next_gen;
        self.completed_gen = next_gen;
        if let Ok(mut guard) = self.shared.pending.lock() {
            *guard = None;
        }
        if let Ok(mut guard) = self.shared.completed.lock() {
            *guard = None;
        }
    }

    pub fn submit(
        &mut self,
        waker: Waker,
        files: Vec<FlatFile>,
        live_overrides: HashMap<PathBuf, String>,
        query: String,
        case_sensitive: bool,
        max_total_matches: usize,
    ) {
        if !self.started {
            self.started = true;
            let shared = Arc::clone(&self.shared);
            std::thread::spawn(move || loop {
                let job = {
                    let mut guard = match shared.pending.lock() {
                        Ok(g) => g,
                        Err(_) => break,
                    };
                    while guard.is_none() {
                        if shared.shutdown.load(Ordering::Acquire) {
                            return;
                        }
                        guard = match shared.cv.wait(guard) {
                            Ok(g) => g,
                            Err(_) => return,
                        };
                    }
                    if shared.shutdown.load(Ordering::Acquire) {
                        return;
                    }
                    guard.take()
                };
                let Some(job) = job else {
                    continue;
                };
                if shared.latest_gen.load(Ordering::Acquire) != job.generation {
                    continue;
                }
                let res = search_workspace_files_cancellable(
                    &job.files,
                    &job.live_overrides,
                    &job.query,
                    job.case_sensitive,
                    job.max_total_matches,
                    Some((&shared.latest_gen, job.generation)),
                );
                if let Some(results) = res
                    && shared.latest_gen.load(Ordering::Acquire) == job.generation
                    && let Ok(mut done) = shared.completed.lock()
                {
                    *done = Some((job.generation, results));
                    waker.wake();
                }
            });
        }

        let job_gen = self.shared.latest_gen.fetch_add(1, Ordering::AcqRel) + 1;
        self.in_flight_gen = job_gen;
        if let Ok(mut guard) = self.shared.pending.lock() {
            *guard = Some(SearchJob {
                generation: job_gen,
                files,
                live_overrides,
                query,
                case_sensitive,
                max_total_matches,
            });
            self.shared.cv.notify_one();
        }
    }

    pub fn poll_results(&mut self) -> Option<WorkspaceSearchResults> {
        let mut guard = self.shared.completed.lock().ok()?;
        let (done_gen, res) = guard.take()?;
        if done_gen == self.in_flight_gen {
            self.completed_gen = done_gen;
            Some(res)
        } else {
            None
        }
    }
}

/// Scans all workspace Markdown files for `query` (UTF-8 safe, optional case sensitivity).
/// Uses `live_overrides` for open modified tabs so unsaved edits are searchable immediately.
/// Caps per-file size, per-file matches, and total matches so large Obsidian vaults stay responsive.
#[cfg(test)]
pub fn search_workspace_files(
    files: &[FlatFile],
    live_overrides: &HashMap<PathBuf, String>,
    query: &str,
    case_sensitive: bool,
    max_total_matches: usize,
) -> WorkspaceSearchResults {
    search_workspace_files_cancellable(
        files,
        live_overrides,
        query,
        case_sensitive,
        max_total_matches,
        None,
    )
    .unwrap_or_default()
}

fn search_workspace_files_cancellable(
    files: &[FlatFile],
    live_overrides: &HashMap<PathBuf, String>,
    query: &str,
    case_sensitive: bool,
    max_total_matches: usize,
    cancel: Option<(&AtomicU64, u64)>,
) -> Option<WorkspaceSearchResults> {
    let q = query.trim();
    if q.is_empty() || max_total_matches == 0 {
        return Some(WorkspaceSearchResults::default());
    }
    let q_lower = if case_sensitive {
        String::new()
    } else {
        q.to_lowercase()
    };
    let q_is_caseless_unicode =
        !case_sensitive && !q_lower.is_ascii() && q.chars().all(|c| !c.is_uppercase() && !c.is_lowercase());
    let mut out = WorkspaceSearchResults::default();
    const MAX_PER_FILE: usize = 30;

    for file in files {
        if let Some((latest, my_gen)) = cancel
            && latest.load(Ordering::Relaxed) != my_gen
        {
            return None;
        }
        if out.total_matches >= max_total_matches {
            out.truncated = true;
            break;
        }
        let disk_content;
        let content: &str = if let Some(live) = live_overrides.get(&file.path) {
            live.as_str()
        } else {
            if std::fs::metadata(&file.path)
                .ok()
                .is_some_and(|m| m.len() > MAX_SEARCH_FILE_BYTES)
            {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&file.path) else {
                continue;
            };
            disk_content = text;
            disk_content.as_str()
        };
        let mut file_matches = Vec::new();
        for (line_idx, raw_line) in content.split('\n').enumerate() {
            let line = raw_line.strip_suffix('\r').unwrap_or(raw_line);
            if line.is_empty() {
                continue;
            }
            if let Some((byte_start, byte_len)) = find_first_in_line(
                line,
                q,
                &q_lower,
                case_sensitive,
                q_is_caseless_unicode,
            ) {
                let preview = build_match_snippet(line, byte_start, 72);
                file_matches.push(WorkspaceSearchMatch {
                    line_idx,
                    byte_start,
                    byte_len,
                    preview,
                });
                out.total_matches += 1;
                if file_matches.len() >= MAX_PER_FILE || out.total_matches >= max_total_matches {
                    if out.total_matches >= max_total_matches {
                        out.truncated = true;
                    }
                    break;
                }
            }
        }
        if !file_matches.is_empty() {
            out.files.push(WorkspaceSearchFile {
                path: file.path.clone(),
                rel_path: file.rel_path.clone(),
                matches: file_matches,
            });
        }
    }
    Some(out)
}

/// Zero-allocation ASCII case-insensitive substring search on UTF-8 bytes.
/// Safe on arbitrary UTF-8 because ASCII bytes (`0x00..=0x7F`) never appear as continuation bytes.
fn find_ascii_case_insensitive(haystack: &[u8], needle_lower: &[u8]) -> Option<usize> {
    let n = needle_lower.len();
    if n == 0 || n > haystack.len() {
        return None;
    }
    let first = needle_lower[0];
    let limit = haystack.len() - n;
    for i in 0..=limit {
        if haystack[i].to_ascii_lowercase() == first
            && haystack[i + 1..i + n]
                .iter()
                .zip(&needle_lower[1..])
                .all(|(&h, &q)| h.to_ascii_lowercase() == q)
        {
            return Some(i);
        }
    }
    None
}

fn find_first_in_line(
    line: &str,
    query: &str,
    query_lower: &str,
    case_sensitive: bool,
    q_is_caseless_unicode: bool,
) -> Option<(usize, usize)> {
    if case_sensitive || q_is_caseless_unicode {
        let pos = line.find(query)?;
        return Some((pos, query.len()));
    }
    if query_lower.is_ascii() {
        let pos = find_ascii_case_insensitive(line.as_bytes(), query_lower.as_bytes())?;
        return Some((pos, query_lower.len()));
    }
    // Unicode-safe case-insensitive scan for cased non-ASCII queries (e.g., Ü, É, Cyrillic).
    let mut lowered = String::with_capacity(line.len());
    let mut byte_map: Vec<usize> = Vec::with_capacity(line.len() + 1);
    for (orig_idx, ch) in line.char_indices() {
        for lc in ch.to_lowercase() {
            let mut buf = [0u8; 4];
            let s = lc.encode_utf8(&mut buf);
            for _ in 0..s.len() {
                byte_map.push(orig_idx);
            }
            lowered.push_str(s);
        }
    }
    byte_map.push(line.len());
    let pos = lowered.find(query_lower)?;
    let end_pos = (pos + query_lower.len()).min(lowered.len());
    let orig_start = byte_map[pos];
    let orig_end = byte_map[end_pos];
    (orig_end > orig_start).then_some((orig_start, orig_end - orig_start))
}

fn build_match_snippet(line: &str, byte_start: usize, max_chars: usize) -> String {
    let trimmed = line.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_owned();
    }
    let leading_ws = line.len().saturating_sub(line.trim_start().len());
    let rel_byte = byte_start.saturating_sub(leading_ws).min(trimmed.len());
    let chars: Vec<(usize, char)> = trimmed.char_indices().collect();
    let match_ci = chars
        .binary_search_by_key(&rel_byte, |(b, _)| *b)
        .unwrap_or_else(|i| i.min(chars.len().saturating_sub(1)));
    let half = max_chars / 2;
    let start_ci = match_ci.saturating_sub(half);
    let end_ci = (start_ci + max_chars).min(chars.len());
    let start_ci = end_ci.saturating_sub(max_chars);
    let mut out = String::new();
    if start_ci > 0 {
        out.push('…');
    }
    for &(_, ch) in &chars[start_ci..end_ci] {
        out.push(ch);
    }
    if end_ci < chars.len() {
        out.push('…');
    }
    out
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

    #[test]
    fn workspace_crud_and_fulltext_search_work() {
        let dir = std::env::temp_dir().join(format!("vellir-ws-crud-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let note = create_note_in_dir(&dir, "Hello").unwrap();
        assert_eq!(note.file_name().unwrap(), "Hello.md");
        assert!(create_note_in_dir(&dir, "Hello").is_err());

        atomic_write_file(&note, "第一行\nHello Vellir 中文搜索\n第三行".as_bytes()).unwrap();
        let renamed = rename_entry(&note, "Greeting").unwrap();
        assert_eq!(renamed.file_name().unwrap(), "Greeting.md");

        let dup = duplicate_file(&renamed).unwrap();
        assert_eq!(dup.file_name().unwrap(), "Greeting copy.md");

        let sub = create_folder_in_dir(&dir, "Subfolder").unwrap();
        assert!(sub.is_dir());

        let mut ws = Workspace::default();
        ws.set_root(dir.clone());
        assert_eq!(ws.flat_files.len(), 2);
        // Empty newly created folder should be visible in tree.
        assert!(ws.tree.iter().any(|n| matches!(n, FileTreeNode::Dir { name, .. } if name == "Subfolder")));

        let empty_overrides = HashMap::new();
        let res = search_workspace_files(&ws.flat_files, &empty_overrides, "vellir", false, 50);
        assert_eq!(res.files.len(), 2);
        assert_eq!(res.total_matches, 2);
        assert_eq!(res.files[0].matches[0].line_idx, 1);

        let zh = search_workspace_files(&ws.flat_files, &empty_overrides, "中文搜索", false, 50);
        assert_eq!(zh.total_matches, 2);

        // Live in-memory override takes precedence over disk text for dirty tabs.
        let mut live = HashMap::new();
        live.insert(
            renamed.clone(),
            "line0\n中文 Unsaved_Live_Token 与 ÜBER\n".to_owned(),
        );
        // Zero-alloc ASCII case-insensitive search inside CJK text
        let live_res = search_workspace_files(&ws.flat_files, &live, "unsaved_live_token", false, 50);
        assert_eq!(live_res.files.len(), 1);
        assert_eq!(live_res.files[0].path, renamed);
        assert_eq!(live_res.files[0].matches[0].line_idx, 1);
        assert_eq!(
            &"中文 Unsaved_Live_Token 与 ÜBER"[live_res.files[0].matches[0].byte_start
                ..live_res.files[0].matches[0].byte_start + live_res.files[0].matches[0].byte_len],
            "Unsaved_Live_Token"
        );
        // Cased non-ASCII Unicode fallback (`ü` matches `Ü`)
        let umlaut = search_workspace_files(&ws.flat_files, &live, "über", false, 50);
        assert_eq!(umlaut.total_matches, 1);
        assert_eq!(
            &"中文 Unsaved_Live_Token 与 ÜBER"[umlaut.files[0].matches[0].byte_start
                ..umlaut.files[0].matches[0].byte_start + umlaut.files[0].matches[0].byte_len],
            "ÜBER"
        );
        // Localized FsOpError sanity check
        assert_eq!(create_note_in_dir(&dir, "   "), Err(FsOpError::EmptyName));
        assert_eq!(create_note_in_dir(&dir, "a/b"), Err(FsOpError::InvalidChars));
        assert!(!FsOpError::AlreadyExists.localize(Locale::ZhCn).is_empty());

        delete_entry(&dup).unwrap();
        delete_entry(&sub).unwrap();
        assert!(!dup.exists());
        assert!(!sub.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
