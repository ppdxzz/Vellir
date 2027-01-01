//! Workspace file tree scanning, fuzzy file search, atomic file writes,
//! and external file modification watching.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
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
    pub flat_files: Arc<[FlatFile]>,
    pub expanded_dirs: HashSet<PathBuf>,
    pub revision: u64,
    pub expansion_revision: u64,
    scan_generation: Arc<AtomicU64>,
    scan_waker: Option<Waker>,
    scan: Option<PendingScan>,
    expand_top_level: bool,
    pub has_file_links: bool,
}

#[derive(Debug)]
struct PendingScan {
    generation: u64,
    result: Receiver<std::io::Result<DirectorySnapshot>>,
}

#[derive(Debug)]
struct DirectorySnapshot {
    tree: Vec<FileTreeNode>,
    files: Arc<[FlatFile]>,
    has_file_links: bool,
}

impl Workspace {
    pub fn set_root(&mut self, dir: PathBuf) {
        if self.root.as_ref() != Some(&dir) {
            self.root = Some(dir);
            self.tree.clear();
            self.flat_files = Arc::default();
            self.has_file_links = false;
            self.expanded_dirs.clear();
            self.expand_top_level = true;
            self.revision = self.revision.wrapping_add(1);
        }
        self.rescan();
    }

    pub fn rescan(&mut self) -> bool {
        if self.root.is_none() {
            return false;
        }
        self.scan_generation.fetch_add(1, Ordering::Relaxed);
        if self.scan.is_none() {
            self.start_scan();
        }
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
        self.expansion_revision = self.expansion_revision.wrapping_add(1);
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
        let before = self.expanded_dirs.len();
        collect(&self.tree, &mut self.expanded_dirs);
        if self.expanded_dirs.len() != before {
            self.expansion_revision = self.expansion_revision.wrapping_add(1);
        }
    }

    pub fn collapse_all(&mut self) {
        self.expand_top_level = false;
        if !self.expanded_dirs.is_empty() {
            self.expanded_dirs.clear();
            self.expansion_revision = self.expansion_revision.wrapping_add(1);
        }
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
        let before = self.expanded_dirs.len();
        let mut cur = path.parent();
        while let Some(dir) = cur {
            if dir == root {
                break;
            }
            self.expanded_dirs.insert(dir.to_path_buf());
            cur = dir.parent();
        }
        if self.expanded_dirs.len() != before {
            self.expansion_revision = self.expansion_revision.wrapping_add(1);
        }
    }

    pub fn resolve_wikilink(&self, current_file: Option<&Path>, note: &str) -> Option<PathBuf> {
        #[cfg(windows)]
        if !is_local_path(Path::new(note)) {
            return None;
        }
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
        for entry in self.flat_files.iter() {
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

    /// 判断是否正在等待首次绘制或后台扫描结果。
    pub fn is_scanning(&self) -> bool {
        self.scan.is_some() || (self.root.is_some() && self.scan_waker.is_none())
    }

    /// 首次绘制时才启动目录遍历。任务进行中收到的刷新合并为下一次扫描。
    pub fn poll_scan(&mut self, waker: Waker) -> std::io::Result<bool> {
        if self.scan_waker.is_none() {
            self.scan_waker = Some(waker);
            self.start_scan();
        }
        let Some(scan) = &self.scan else {
            return Ok(false);
        };
        let result = match scan.result.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return Ok(false),
            Err(TryRecvError::Disconnected) => Err(std::io::Error::other("目录扫描意外中止")),
        };
        let stale = scan.generation != self.scan_generation.load(Ordering::Relaxed);
        self.scan = None;
        if stale {
            self.start_scan();
            return Ok(false);
        }

        let snapshot = result?;
        if self.expand_top_level {
            self.expand_top_level = false;
            for node in &snapshot.tree {
                if let FileTreeNode::Dir { path, .. } = node {
                    self.expanded_dirs.insert(path.clone());
                }
            }
        }
        self.tree = snapshot.tree;
        self.flat_files = snapshot.files;
        self.has_file_links = snapshot.has_file_links;
        self.revision = self.revision.wrapping_add(1);
        Ok(true)
    }

    /// 后台一次构建文件树和共享文件清单，空闲时不保留工作线程。
    fn start_scan(&mut self) {
        let (Some(root), Some(waker)) = (self.root.clone(), self.scan_waker.clone()) else {
            return;
        };
        let latest = Arc::clone(&self.scan_generation);
        let generation = latest.load(Ordering::Relaxed);
        let (tx, result) = mpsc::channel();
        self.scan = Some(PendingScan { generation, result });
        std::thread::spawn(move || {
            let mut files = Vec::new();
            let cancelled = || latest.load(Ordering::Relaxed) != generation;
            let mut has_file_links = false;
            let snapshot = scan_markdown_tree(&root, &root, 0, 10, &mut files, &cancelled, &mut has_file_links)
                .map(|(tree, _)| DirectorySnapshot { tree, files: files.into(), has_file_links });
            if tx.send(snapshot).is_ok() {
                waker.wake();
            }
        });
    }

    /// 区分首次加载与后续刷新，避免首次目录扫描完成时重复排版图片。
    pub fn is_refreshing(&self) -> bool {
        self.scan.is_some() && !self.expand_top_level
    }
}

// Keep the same observation for watching, reactivating tabs and committing a
// prepared write. Restoring the mtime does not restore native change metadata.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FileStamp {
    pub(crate) basic: (SystemTime, u64),
    #[cfg(unix)]
    change: (u64, u64, i64, i64),
    #[cfg(windows)]
    change: (i64, i64),
}

pub(crate) fn read_file_stamp(path: &Path) -> Option<FileStamp> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let m = std::fs::metadata(path).ok()?;
        Some(FileStamp {
            basic: (m.modified().ok()?, m.len()),
            change: (m.dev(), m.ino(), m.ctime(), m.ctime_nsec()),
        })
    }
    #[cfg(windows)]
    {
        use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_BASIC_INFO, FILE_READ_ATTRIBUTES, FileBasicInfo, GetFileInformationByHandleEx,
        };
        let file = std::fs::File::options().access_mode(FILE_READ_ATTRIBUTES).open(path).ok()?;
        let m = file.metadata().ok()?;
        let mut info = std::mem::MaybeUninit::<FILE_BASIC_INFO>::uninit();
        // SAFETY: the live file handle and output buffer match the requested information class.
        let info = unsafe {
            if GetFileInformationByHandleEx(file.as_raw_handle(), FileBasicInfo,
                info.as_mut_ptr().cast(), size_of::<FILE_BASIC_INFO>() as u32) == 0 {
                return None;
            }
            info.assume_init()
        };
        Some(FileStamp {
            basic: (m.modified().ok()?, m.len()),
            change: (info.CreationTime, info.ChangeTime),
        })
    }
}

struct WatchState {
    target: Option<(PathBuf, Option<FileStamp>)>,
    generation: u64,
    shutdown: bool,
}

struct WatchShared {
    state: Mutex<WatchState>,
    cv: Condvar,
    changed: AtomicBool,
}

/// Lightweight single-file modification watcher:
/// - Parks indefinitely on a `Condvar` (0% idle CPU) when no file is watched.
/// - Drops its mutex before invoking `std::fs::metadata` so slow mounts never block the UI thread.
/// - Uses a monotonic generation counter + clears `changed` in `watch()` to prevent cross-tab
///   and self-save race conditions, and cleanly terminates its worker in `Drop`.
pub struct FileWatcher {
    shared: Arc<WatchShared>,
    started: bool,
}

impl Default for FileWatcher {
    fn default() -> Self {
        Self {
            shared: Arc::new(WatchShared {
                state: Mutex::new(WatchState {
                    target: None,
                    generation: 0,
                    shutdown: false,
                }),
                cv: Condvar::new(),
                changed: AtomicBool::new(false),
            }),
            started: false,
        }
    }
}

impl Drop for FileWatcher {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.shared.state.lock() {
            guard.shutdown = true;
            guard.target = None;
            self.shared.cv.notify_all();
        }
    }
}

impl FileWatcher {
    pub fn ensure_started(&mut self, waker: Waker) {
        if self.started {
            return;
        }
        self.started = true;
        let shared = Arc::clone(&self.shared);
        let _ = std::thread::Builder::new()
            .name("vellir-file-watcher".to_owned())
            .spawn(move || {
                loop {
                    let (path, last_stamp, watch_gen) = {
                        let Ok(mut guard) = shared.state.lock() else {
                            break;
                        };
                        while guard.target.is_none() && !guard.shutdown {
                            guard = match shared.cv.wait(guard) {
                                Ok(g) => g,
                                Err(_) => return,
                            };
                        }
                        if guard.shutdown {
                            break;
                        }
                        let (next_guard, _) = match shared
                            .cv
                            .wait_timeout(guard, Duration::from_millis(450))
                        {
                            Ok(res) => res,
                            Err(_) => break,
                        };
                        if next_guard.shutdown {
                            break;
                        }
                        let Some((ref p, stamp)) = next_guard.target else {
                            continue;
                        };
                        (p.clone(), stamp, next_guard.generation)
                    };

                    // Perform filesystem stat outside the mutex so slow/network mounts never stall UI.
                    let current_stamp = read_file_stamp(&path);
                    if current_stamp == last_stamp {
                        continue;
                    }

                    let Ok(mut guard) = shared.state.lock() else {
                        break;
                    };
                    if guard.shutdown || guard.generation != watch_gen {
                        continue;
                    }
                    if let Some((_, ref mut stored_stamp)) = guard.target
                        && current_stamp != *stored_stamp
                    {
                        *stored_stamp = current_stamp;
                        shared.changed.store(true, Ordering::Release);
                        drop(guard);
                        waker.wake();
                    }
                }
            });
    }

    pub fn watch(&self, path: Option<&Path>) -> Option<FileStamp> {
        let stamp = path.and_then(read_file_stamp);
        if let Ok(mut guard) = self.shared.state.lock() {
            guard.generation = guard.generation.wrapping_add(1);
            guard.target = path.map(|p| (p.to_path_buf(), stamp));
            self.shared.changed.store(false, Ordering::Release);
            self.shared.cv.notify_one();
        }
        stamp
    }

    pub fn take_changed(&self) -> bool {
        self.shared.changed.swap(false, Ordering::AcqRel)
    }
}

/// 在目标目录写入并同步临时文件，保留原文件权限与链接处理方式。
pub(crate) fn prepare_atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<PreparedWrite> {
    #[cfg(windows)]
    if !is_local_path(path) {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "仅支持本地文件路径"));
    }
    let target = match std::fs::symlink_metadata(path) {
        #[cfg(windows)]
        Ok(meta) if meta.is_symlink() => return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "不能通过链接保存文件")),
        #[cfg(not(windows))]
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
    // Windows 只读目标无法正常替换，提前退出，避免临时副本继承只读标志后无法清理。
    #[cfg(windows)]
    if prev_perms.as_ref().is_some_and(std::fs::Permissions::readonly) {
        return Err(std::io::ErrorKind::PermissionDenied.into());
    }

    let pid = std::process::id();
    let mut allocated = None;
    for attempt in 0u32..32 {
        let cand = parent.join(format!(".vellir.{pid}.{attempt}.tmp"));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&cand) {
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
    let written = file
        .write_all(bytes)
        .and_then(|()| file.sync_data())
        .and_then(|()| {
            if let Some(perms) = prev_perms {
                file.set_permissions(perms)?;
            }
            Ok(())
        });
    if let Err(err) = written {
        drop(file);
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err);
    }
    drop(file);
    Ok(PreparedWrite { tmp_path: tempfile::TempPath::try_from_path(tmp_path)?, target })
}

// 按目录优先顺序递归收集笔记，同时返回目录内是否存在任意可见项（避免对无笔记目录二次 read_dir）。
fn scan_markdown_tree(
    root: &Path,
    dir: &Path,
    depth: usize,
    max_depth: usize,
    flat: &mut Vec<FlatFile>,
    cancelled: &dyn Fn() -> bool,
    has_file_links: &mut bool,
) -> std::io::Result<(Vec<FileTreeNode>, bool)> {
    #[cfg(windows)]
    if depth == 0 && (!is_local_path(dir) || std::fs::symlink_metadata(dir)?.is_symlink()) {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "仅支持本地工作区目录"));
    }
    let read_dir = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) if depth > 0 => return Ok((Vec::new(), true)),
        Err(err) => return Err(err),
    };

    // 排序前过滤无关项，仅跟随指向普通文稿的文件链接。
    let mut children = Vec::new();
    let mut has_visible_entries = false;
    for entry in read_dir.flatten() {
        if cancelled() {
            return Err(std::io::ErrorKind::Interrupted.into());
        }
        let path = entry.path();
        let Some(name) = path.file_name() else {
            continue;
        };
        if name.as_encoded_bytes().starts_with(b".") {
            continue;
        }
        has_visible_entries = true;
        if name == "target" || name == "node_modules" {
            continue;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        // Windows 的目录联接和文件链接都可能指向其他卷或网络共享，扫描时不跟随。
        #[cfg(windows)]
        if kind.is_symlink() || name.to_str().is_none_or(invalid_windows_name) {
            continue;
        }
        if !kind.is_dir() {
            if !is_markdown_file(&path) {
                continue;
            }
            if !(kind.is_file() || kind.is_symlink() && path.is_file()) {
                continue;
            }
            *has_file_links |= kind.is_symlink();
        }
        children.push((path, kind.is_dir()));
    }
    children.sort_unstable_by(|(a, a_dir), (b, b_dir)| b_dir.cmp(a_dir).then_with(|| a.file_name().cmp(&b.file_name())));

    let mut nodes = Vec::new();
    for (path, is_dir) in children {
        if flat.len() >= MAX_WORKSPACE_FILES {
            break;
        }
        if cancelled() {
            return Err(std::io::ErrorKind::Interrupted.into());
        }
        let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else {
            continue;
        };
        if is_dir {
            if depth < max_depth {
                let (sub_nodes, sub_has_visible) = scan_markdown_tree(
                    root,
                    &path,
                    depth + 1,
                    max_depth,
                    flat,
                    cancelled,
                    has_file_links,
                )?;
                let show_empty_dir = sub_nodes.is_empty() && name != "assets" && !sub_has_visible;
                if !sub_nodes.is_empty() || show_empty_dir {
                    nodes.push(FileTreeNode::Dir {
                        name,
                        path,
                        children: sub_nodes,
                    });
                }
            }
        } else {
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
    Ok((nodes, has_visible_entries))
}

// 只对要显示的匹配项排序，分数相同时依次按相对路径和原始顺序排。
pub fn fuzzy_filter_files(files: &[FlatFile], query: &str, limit: usize) -> Vec<usize> {
    let q: Vec<char> = query.trim().chars().flat_map(char::to_lowercase).collect();
    if q.is_empty() {
        return (0..files.len().min(limit)).collect();
    }
    let mut scored: Vec<_> = files
        .iter()
        .enumerate()
        .filter_map(|(idx, f)| {
            let s_name = fuzzy_score_lowered(&q, &f.name).map(|s| s + 20);
            let best = if f.name == f.rel_path {
                s_name
            } else {
                s_name.max(fuzzy_score_lowered(&q, &f.rel_path))
            }?;
            Some((std::cmp::Reverse(best), f.rel_path.as_str(), idx))
        })
        .collect();
    if scored.len() > limit {
        scored.select_nth_unstable(limit);
        scored.truncate(limit);
    }
    scored.sort_unstable();
    scored.iter().map(|&(_, _, idx)| idx).collect()
}

/// Simple, fast subsequence fuzzy scorer (favors consecutive & word-boundary matches).
pub fn fuzzy_score(query: &str, candidate: &str) -> Option<i32> {
    let q_chars: Vec<char> = query.chars().flat_map(char::to_lowercase).collect();
    fuzzy_score_lowered(&q_chars, candidate)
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
    #[cfg(windows)]
    if invalid_windows_name(trimmed) {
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
    match std::fs::File::create_new(&target) {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Err(FsOpError::AlreadyExists),
        Err(e) => return Err(FsOpError::Io(e.to_string())),
    }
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
    if let Ok(target) = std::fs::symlink_metadata(&new_path) {
        if !case_only_rename {
            return Err(FsOpError::AlreadyExists);
        }
        // 在区分大小写的卷上，同名异大小写的目标可能是另一篇文稿。
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let source = std::fs::symlink_metadata(old_path).map_err(|e| FsOpError::Io(e.to_string()))?;
            if source.dev() != target.dev() || source.ino() != target.ino() {
                return Err(FsOpError::AlreadyExists);
            }
        }
        #[cfg(windows)]
        {
            if target.is_symlink() {
                return Err(FsOpError::AlreadyExists);
            }
            let source_path = std::fs::canonicalize(old_path).map_err(|e| FsOpError::Io(e.to_string()))?;
            let target_path = std::fs::canonicalize(&new_path).map_err(|e| FsOpError::Io(e.to_string()))?;
            if source_path != target_path {
                return Err(FsOpError::AlreadyExists);
            }
        }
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
    let mut source = std::fs::File::open(path).map_err(|e| FsOpError::Io(e.to_string()))?;
    for idx in 1..1000 {
        let suffix = if idx == 1 { String::new() } else { format!(" {idx}") };
        let candidate = match ext {
            Some(e) => parent.join(format!("{stem} copy{suffix}.{e}")),
            None => parent.join(format!("{stem} copy{suffix}")),
        };
        let mut dest = match std::fs::File::create_new(&candidate) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(FsOpError::Io(e.to_string())),
        };
        if let Err(e) = std::io::copy(&mut source, &mut dest) {
            drop(dest);
            let _ = std::fs::remove_file(&candidate);
            return Err(FsOpError::Io(e.to_string()));
        }
        return Ok(candidate);
    }
    Err(FsOpError::AlreadyExists)
}

/// 将工作区条目交给系统废纸篓，失败时保留原文件。
#[cfg(target_os = "macos")]
pub fn delete_entry(path: &Path) -> Result<(), FsOpError> {
    use objc2_foundation::{NSFileManager, NSURL};
    use std::os::unix::ffi::OsStrExt;

    let name = std::ffi::CString::new(path.as_os_str().as_bytes()).map_err(|_| FsOpError::InvalidChars)?;
    // 文件系统路径以 NUL 结尾，在创建 NSURL 期间保持有效，避免非 UTF-8 文件名被替换。
    unsafe {
        let url = NSURL::fileURLWithFileSystemRepresentation_isDirectory_relativeToURL(std::ptr::NonNull::from(name.as_c_str()).cast(), path.is_dir(), None);
        NSFileManager::defaultManager().trashItemAtURL_resultingItemURL_error(&url, None).map_err(|e| FsOpError::Io(e.localizedDescription().to_string()))
    }
}

/// Windows 优先移入系统回收站（`FOF_ALLOWUNDO`），避免误删目录造成不可逆丢失。
#[cfg(windows)]
pub fn delete_entry(path: &Path) -> Result<(), FsOpError> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::Shell::{
        FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT,
        SHFILEOPSTRUCTW, SHFileOperationW,
    };

    if !is_local_path(path) {
        return Err(FsOpError::InvalidChars);
    }
    // `SHFileOperationW` requires an absolute path with backslash separators (and no `\\?\` prefix)
    // for `FOF_ALLOWUNDO` to move entries into the Recycle Bin reliably.
    let abs = std::path::absolute(path).map_err(|e| FsOpError::Io(e.to_string()))?;
    let mut wide: Vec<u16> = abs
        .as_os_str()
        .encode_wide()
        .map(|u| if u == b'/' as u16 { b'\\' as u16 } else { u })
        .collect();
    if wide.starts_with(&[b'\\' as u16, b'\\' as u16, b'?' as u16, b'\\' as u16]) {
        wide.drain(..4);
    }
    if wide.contains(&0) {
        return Err(FsOpError::InvalidChars);
    }
    // `SHFILEOPSTRUCTW.pFrom` requires double-NUL termination.
    wide.push(0);
    wide.push(0);
    let mut op = SHFILEOPSTRUCTW {
        hwnd: std::ptr::null_mut(),
        wFunc: FO_DELETE,
        pFrom: wide.as_ptr(),
        pTo: std::ptr::null(),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI) as u16,
        fAnyOperationsAborted: 0,
        hNameMappings: std::ptr::null_mut(),
        lpszProgressTitle: std::ptr::null(),
    };
    let status = unsafe { SHFileOperationW(&mut op) };
    if status != 0 || op.fAnyOperationsAborted != 0 {
        return Err(FsOpError::Io(format!("Recycle Bin operation failed (code {status})")));
    }
    Ok(())
}

/// 其他平台保持原有的文件和目录删除方式。
#[cfg(not(any(target_os = "macos", windows)))]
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
    files: Arc<[FlatFile]>,
    live_overrides: HashMap<PathBuf, ropey::Rope>,
    query: String,
    case_sensitive: bool,
    refresh: Option<(WorkspaceSearchResults, HashSet<PathBuf>)>,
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
        files: Arc<[FlatFile]>,
        live_overrides: HashMap<PathBuf, ropey::Rope>,
        query: String,
        case_sensitive: bool,
        refresh: Option<(WorkspaceSearchResults, HashSet<PathBuf>)>,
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
                    300,
                    job.refresh,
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
                refresh,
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
    live_overrides: &HashMap<PathBuf, ropey::Rope>,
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
        None,
    )
    .unwrap_or_default()
}

fn search_workspace_files_cancellable(
    files: &[FlatFile],
    live_overrides: &HashMap<PathBuf, ropey::Rope>,
    query: &str,
    case_sensitive: bool,
    max_total_matches: usize,
    refresh: Option<(WorkspaceSearchResults, HashSet<PathBuf>)>,
    cancel: Option<(&AtomicU64, u64)>,
) -> Option<WorkspaceSearchResults> {
    let q = query.trim();
    if q.is_empty() || max_total_matches == 0 {
        return Some(WorkspaceSearchResults::default());
    }
    let mut search = LineSearch::new(q, case_sensitive);
    let mut out = WorkspaceSearchResults::default();
    const MAX_PER_FILE: usize = 30;
    // 目录与查询条件相同时，按目录顺序消耗上次命中，不需要维护第二份文件索引。
    let mut cached = refresh.map(|(base, changed)| (base.files.into_iter().peekable(), changed, base.truncated));
    // Reuse a single scratch String buffer across files instead of up to 10,000 heap alloc/frees.
    let mut text_buf = String::new();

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
        if let Some((previous, changed, truncated)) = &mut cached {
            let hit = previous.next_if(|hit| hit.path == file.path);
            let dirty = changed.contains(&file.path);
            let remaining = max_total_matches - out.total_matches;
            // 上次达到总上限时，末篇可能只查了一部分。前面的命中减少时从该篇继续查。
            let at_cutoff = *truncated && previous.peek().is_none();
            if at_cutoff && (dirty || hit.as_ref().is_none_or(|entry| entry.matches.len() < remaining)) {
                cached = None;
            } else if !dirty {
                if let Some(mut hit) = hit {
                    hit.matches.truncate(remaining);
                    out.total_matches += hit.matches.len();
                    out.truncated = out.total_matches == max_total_matches;
                    out.files.push(hit);
                }
                continue;
            }
        }
        let mut file_matches = Vec::new();
        let limit = MAX_PER_FILE.min(max_total_matches - out.total_matches);
        if let Some(live) = live_overrides.get(&file.path) {
            search_draft_lines(live, cancel, &mut search, limit, &mut file_matches)?;
        } else {
            let Ok((source, size)) = open_document_file(&file.path, Some(MAX_SEARCH_FILE_BYTES)) else {
                continue;
            };
            // 文件打开后仍可能增长，多读一个字节区分恰好达到上限和超限，避免返回残缺结果。
            text_buf.clear();
            if text_buf.capacity() < size as usize {
                text_buf.reserve(size as usize - text_buf.capacity());
            }
            let mut limited = source.take(MAX_SEARCH_FILE_BYTES + 1);
            if limited.read_to_string(&mut text_buf).is_err() || text_buf.len() as u64 > MAX_SEARCH_FILE_BYTES {
                if text_buf.capacity() > 256 * 1024 {
                    text_buf = String::new();
                }
                continue;
            }
            let (lines, scanned) = search_text_lines(&text_buf, 0, cancel, &mut search, limit, &mut file_matches)?;
            // 只核对有命中的已扫描部分。独立 CR 和 Unicode 换行符会让编辑器行号与按 LF 切分的结果不同。
            if !file_matches.is_empty() && ropey::RopeSlice::from(&text_buf[..scanned]).len_lines() != lines {
                file_matches.clear();
                let normalized = crate::buffer::normalize_newlines(&text_buf);
                search_text_lines(&normalized, 0, cancel, &mut search, limit, &mut file_matches)?;
            }
            if text_buf.capacity() > 512 * 1024 {
                text_buf = String::new();
            }
        }
        out.total_matches += file_matches.len();
        out.truncated = out.total_matches == max_total_matches;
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
#[inline]
fn find_ascii_case_insensitive(haystack: &[u8], needle_lower: &[u8]) -> Option<usize> {
    let n = needle_lower.len();
    if n == 0 || n > haystack.len() {
        return None;
    }
    let first = needle_lower[0];
    let limit = haystack.len() - n;
    // 短行直接比较。候选较多时，先批量定位大小写首字节，只核对可能的起点。
    if limit >= 16 {
        return memchr::memchr2_iter(first, first.to_ascii_uppercase(), &haystack[..=limit])
            .find(|&i| haystack[i + 1..i + n].eq_ignore_ascii_case(&needle_lower[1..]));
    }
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

fn build_match_snippet(line: &str, byte_start: usize, max_chars: usize) -> String {
    let left_trimmed = line.trim_start();
    let trimmed = left_trimmed.trim_end();
    if trimmed.len() <= max_chars {
        return trimmed.to_owned();
    }
    let leading_ws = line.len() - left_trimmed.len();
    let rel_byte = byte_start.saturating_sub(leading_ws).min(trimmed.len());
    // 只向命中两侧读取摘要需要的字符，避免给整条长行构建字符索引。
    let half = max_chars / 2;
    let mut start = trimmed[..rel_byte].char_indices().rev().take(half).last().map_or(rel_byte, |(i, _)| i);
    let end = trimmed[start..].char_indices().nth(max_chars).map_or(trimmed.len(), |(i, _)| start + i);
    if end == trimmed.len() && start > 0 {
        start = trimmed.char_indices().rev().take(max_chars).last().map_or(end, |(i, _)| i);
    }
    let mut out = String::with_capacity(end - start + 6);
    if start > 0 {
        out.push('…');
    }
    out.push_str(&trimmed[start..end]);
    if end < trimmed.len() {
        out.push('…');
    }
    out
}

/// Formats a path with cached home-directory tilde compression and middle truncation so the
/// leaf folder name is always preserved without repeated env lookups per frame.
pub fn format_display_dir(path: &Path, max_chars: usize) -> String {
    static HOME_DIR: OnceLock<Option<String>> = OnceLock::new();
    let home = HOME_DIR.get_or_init(|| std::env::var(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).ok().filter(|h| !h.is_empty()));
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

// 复用已转小写的查询，逐字符计分，不为每个候选路径创建字符数组。
pub(crate) fn fuzzy_score_lowered(query: &[char], candidate: &str) -> Option<i32> {
    if query.is_empty() {
        return Some(0);
    }
    let mut matched = 0;
    let mut length = 0;
    let mut score = 0;
    let mut consecutive = false;
    let mut boundary = true;
    for ch in candidate.chars().flat_map(char::to_lowercase) {
        let hit = query.get(matched) == Some(&ch) || (cfg!(windows) && ch == '\\' && query.get(matched) == Some(&'/'));
        if hit {
            score += 10;
            if consecutive {
                score += 8;
            }
            if boundary {
                score += 6;
            }
            matched += 1;
        }
        consecutive = hit;
        boundary = matches!(ch, '/' | '_' | '-' | ' ' | '.') || (cfg!(windows) && ch == '\\');
        length += 1;
    }
    (matched == query.len()).then_some(score - length / 4)
}

/// 手动打开和重新载入文稿时读取完整的 UTF-8 内容，不受工作区搜索上限影响。
pub fn read_document(path: &Path) -> std::io::Result<String> {
    let (mut file, size) = open_document_file(path, None)?;
    let mut text = String::new();
    text.try_reserve_exact(size as usize).map_err(std::io::Error::other)?;
    file.read_to_string(&mut text)?;
    Ok(text)
}

/// 打开前排除特殊文件，再核对实际句柄，避免沿用目录扫描时的过期类型或大小。
fn open_document_file(path: &Path, max_bytes: Option<u64>) -> std::io::Result<(std::fs::File, u64)> {
    // 对路径和已打开文件应用同一组类型及大小限制。
    let check = |meta: std::fs::Metadata| {
        if !meta.is_file() {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "只能读取普通文件"));
        }
        if max_bytes.is_some_and(|limit| meta.len() > limit) {
            return Err(std::io::Error::new(std::io::ErrorKind::FileTooLarge, "文稿超过工作区搜索大小上限"));
        }
        Ok(meta.len())
    };
    // Windows 工作区不跟随文件链接，避免目录扫描后被替换的条目指向共享目录。
    #[cfg(windows)]
    check(std::fs::symlink_metadata(path)?)?;
    #[cfg(not(windows))]
    check(std::fs::metadata(path)?)?;
    let file = std::fs::File::open(path)?;
    let size = check(file.metadata()?)?;
    Ok((file, size))
}

/// 按块查询未保存的快照，完整短行直接借用。超长行保留可能跨窗口的末尾，命中后跳过该行余下部分。
fn search_draft_lines(
    live: &ropey::Rope,
    cancel: Option<(&AtomicU64, u64)>,
    search: &mut LineSearch<'_>,
    limit: usize,
    matches: &mut Vec<WorkspaceSearchMatch>,
) -> Option<()> {
    let overlap = search.overlap();
    let window = (32 * 1024).max(overlap * 2);
    let mut partial = String::new();
    let mut line_idx = 0;
    let mut cursor = 0;
    let mut start = 0;
    let mut offset = 0;
    let mut hit = None;
    // 虚拟换行让没有行尾换行的末段同样走跨块收尾逻辑。
    for chunk in live.chunks().chain(std::iter::once("\n")) {
        if let Some((latest, my_gen)) = cancel && latest.load(Ordering::Relaxed) != my_gen {
            return None;
        }
        cursor += chunk.len();
        let mut body = chunk;
        if !partial.is_empty() {
            let Some((end, rest)) = chunk.split_once('\n') else {
                if hit.is_some() {
                    continue;
                }
                partial.push_str(chunk);
                if partial.len() < window {
                    continue;
                }
                hit = search.find(&partial);
                if hit.is_none() {
                    let drop_bytes = partial.floor_char_boundary(partial.len() - overlap);
                    partial.drain(..drop_bytes);
                    offset += drop_bytes;
                }
                continue;
            };
            partial.push_str(end);
            let text = partial.strip_suffix('\r').unwrap_or(&partial);
            if let Some((pos, byte_len)) = hit.or_else(|| search.find(text)) {
                let byte_start = offset + pos;
                let preview = if offset == 0 && hit.is_none() {
                    build_match_snippet(text, byte_start, 72)
                } else {
                    draft_match_snippet(live.byte_slice(start..cursor - rest.len() - 1), byte_start, 72)
                };
                matches.push(WorkspaceSearchMatch { line_idx, byte_start, byte_len, preview });
                if matches.len() == limit {
                    return Some(());
                }
            }
            partial.clear();
            offset = 0;
            hit = None;
            line_idx += 1;
            body = rest;
        }

        // 块内的完整行直接按字符串切分，不为每一行分配或定位 Rope。
        if let Some((lines, tail)) = body.rsplit_once('\n') {
            (line_idx, _) = search_text_lines(lines, line_idx, None, search, limit, matches)?;
            if matches.len() == limit {
                return Some(());
            }
            body = tail;
        }
        start = cursor - body.len();
        partial.push_str(body);
    }
    Some(())
}

/// 仅复制超长行中命中附近的摘要，计算首尾时沿用普通行的空白和省略号规则。
fn draft_match_snippet(line: ropey::RopeSlice<'_>, byte_start: usize, max_chars: usize) -> String {
    let left = line.chars().take_while(|ch| ch.is_whitespace()).count();
    let right = line.len_chars() - line.chars_at(line.len_chars()).reversed().take_while(|ch| ch.is_whitespace()).count();
    let center = line.byte_to_char(byte_start);
    let end = (center.saturating_sub(max_chars / 2).max(left) + max_chars).min(right);
    let start = end.saturating_sub(max_chars).max(left);
    let mut text = String::new();
    if start > left {
        text.push('…');
    }
    for chunk in line.slice(start..end).chunks() {
        text.push_str(chunk);
    }
    if end < right {
        text.push('…');
    }
    text
}

/// 处理磁盘文件或单个文本块中的完整行，返回下一行编号与已扫描的字节数。
fn search_text_lines(
    text: &str,
    mut line_idx: usize,
    cancel: Option<(&AtomicU64, u64)>,
    search: &mut LineSearch<'_>,
    limit: usize,
    matches: &mut Vec<WorkspaceSearchMatch>,
) -> Option<(usize, usize)> {
    let mut scanned = 0;
    for raw in text.split('\n') {
        if let Some((latest, my_gen)) = cancel && line_idx.is_multiple_of(1024) && latest.load(Ordering::Relaxed) != my_gen {
            return None;
        }
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if let Some((byte_start, byte_len)) = search.find(line) {
            let preview = build_match_snippet(line, byte_start, 72);
            matches.push(WorkspaceSearchMatch { line_idx, byte_start, byte_len, preview });
            if matches.len() == limit {
                return Some((line_idx + 1, scanned + line.len()));
            }
        }
        line_idx += 1;
        scanned += raw.len() + 1;
    }
    Some((line_idx, text.len()))
}

/// 每次查询只准备一次匹配器，磁盘文件与未保存的快照沿用相同的规则。
enum LineSearch<'a> {
    Exact(&'a str),
    Ascii { lower: String, has_k: bool, kelvin: Option<crate::buffer::CaselessPattern> },
    Unicode(crate::buffer::CaselessPattern, usize),
}

impl<'a> LineSearch<'a> {
    /// 中日韩等没有大小写的关键词可直接查找，普通英文保留字节匹配路径。
    fn new(query: &'a str, case_sensitive: bool) -> Self {
        if case_sensitive || (!query.is_ascii() && query.chars().all(|c| !c.is_lowercase() && c.to_lowercase().eq(std::iter::once(c)))) {
            return Self::Exact(query);
        }
        if query.chars().all(|c| c.is_ascii() || c == 'K') {
            let lower = query.to_lowercase();
            // 开尔文符号 K 会转成 k，仅含 k 的查询需要兼顾这种变长匹配。
            let has_k = lower.contains('k');
            return Self::Ascii { lower, has_k, kelvin: None };
        }
        let max_bytes = query.chars().flat_map(char::to_lowercase).count() * 4;
        Self::Unicode(crate::buffer::CaselessPattern::new(query), max_bytes)
    }

    /// 按原文字节数保留可能跨越两个窗口的最长匹配。
    fn overlap(&self) -> usize {
        match self {
            Self::Exact(query) => query.len(),
            Self::Ascii { lower, has_k: true, .. } => lower.len() * 3,
            Self::Ascii { lower, .. } => lower.len(),
            Self::Unicode(_, max_bytes) => *max_bytes,
        }
    }

    /// 仅返回首个完整命中，起点和长度均以原文的 UTF-8 字节计。
    #[inline]
    fn find(&mut self, line: &str) -> Option<(usize, usize)> {
        let pattern = match self {
            Self::Exact(query) => return line.find(*query).map(|start| (start, query.len())),
            Self::Ascii { lower, has_k: true, kelvin } if line.contains('K') => kelvin.get_or_insert_with(|| crate::buffer::CaselessPattern::new(lower)),
            Self::Ascii { lower, .. } => return find_ascii_case_insensitive(line.as_bytes(), lower.as_bytes()).map(|start| (start, lower.len())),
            Self::Unicode(_, _) if line.is_ascii() => return None,
            Self::Unicode(pattern, _) => pattern,
        };
        let mut hit = None;
        pattern.scan(std::iter::once(line), |range| {
            hit = Some((range.start, range.len()));
            false
        });
        hit
    }
}

/// 在访问文件系统前排除 UNC、设备路径、盘符相对路径与 NTFS 备用数据流。
#[cfg(windows)]
pub(crate) fn is_local_path(path: &Path) -> bool {
    use std::path::{Component, Prefix};

    if path.as_os_str().is_empty() || (path.has_root() && !path.is_absolute()) {
        return false;
    }
    path.components().all(|part| match part {
        Component::Prefix(prefix) => path.is_absolute() && matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)),
        Component::Normal(name) => name.to_str().is_some_and(|s| !invalid_windows_name(s)),
        _ => true,
    })
}

/// Windows 设备名带扩展名后仍然保留，串口与打印端口还识别上标数字。
#[cfg(any(windows, test))]
fn invalid_windows_name(name: &str) -> bool {
    if name.ends_with([' ', '.']) || name.bytes().any(|b| matches!(b, 0..=31 | b'<' | b'>' | b':' | b'"' | b'/' | b'\\' | b'|' | b'?' | b'*')) {
        return true;
    }
    let stem = name.split('.').next().unwrap().trim_end_matches(' ');
    if ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].iter().any(|reserved| stem.eq_ignore_ascii_case(reserved)) {
        return true;
    }
    stem.split_at_checked(3).is_some_and(|(port, number)| {
        (port.eq_ignore_ascii_case("COM") || port.eq_ignore_ascii_case("LPT")) && matches!(number, "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
    })
}

// Windows scanners can temporarily deny replacement. Frame-driven saves use
// the same budget but schedule a wakeup instead of sleeping on the UI thread.
pub(crate) const REPLACE_RETRIES: u8 = if cfg!(windows) { 3 } else { 0 };
pub(crate) const REPLACE_DELAY: Duration = Duration::from_millis(20);

pub(crate) fn replace_sync<T>(
    mut remaining: u8,
    mut attempt: impl FnMut() -> std::io::Result<T>,
) -> std::io::Result<T> {
    loop {
        match attempt() {
            Err(err) if remaining > 0 && err.kind() == std::io::ErrorKind::PermissionDenied => {
                remaining -= 1;
                std::thread::sleep(REPLACE_DELAY);
            }
            result => return result,
        }
    }
}

/// 写入完成后再由调用方决定是否替换目标，丢弃过期结果时自动清理临时文件。
pub(crate) struct PreparedWrite {
    tmp_path: tempfile::TempPath,
    target: PathBuf,
}

impl PreparedWrite {
    // The frame loop schedules retries itself. Never sleep inside a rename.
    pub(crate) fn try_commit(&mut self) -> std::io::Result<()> {
        std::fs::rename(&self.tmp_path, &self.target)?;
        self.tmp_path.disable_cleanup(true);
        Ok(())
    }

    pub(crate) fn commit(mut self) -> std::io::Result<()> {
        replace_sync(REPLACE_RETRIES, || self.try_commit())
    }

    pub(crate) fn targets(&self, path: &Path) -> bool {
        self.target == path || std::fs::canonicalize(path).is_ok_and(|p| p == self.target)
    }
}

/// 在同一目录独占创建临时文件后原子替换。Windows 拒绝文件链接，其他平台保留链接并写入其目标。
pub fn atomic_write_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    prepare_atomic_write(path, bytes)?.commit()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synchronous_replace_retries_only_transient_denials_within_budget() {
        use std::io::ErrorKind::{NotFound, PermissionDenied};
        for (budget, kind, failures, attempts) in [
            (3, PermissionDenied, 3, 4),
            (3, PermissionDenied, 5, 4),
            (0, PermissionDenied, 1, 1),
            (3, NotFound, 1, 1),
        ] {
            let mut calls = 0;
            let result = replace_sync(budget, || {
                calls += 1;
                if calls <= failures { Err(kind.into()) } else { Ok(()) }
            });
            assert_eq!(calls, attempts);
            assert_eq!(result.is_ok(), attempts > failures);
        }
    }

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
        #[cfg(unix)]
        let link = dir.join("alias.md");
        let pre_tmp = dir.join(".real.md.vellir.tmp");
        std::fs::write(&real, "old").unwrap();
        std::fs::write(&pre_tmp, "untouched").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&real, &link).unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o640)).unwrap();
            atomic_write_file(&link, b"updated").unwrap();
            assert_eq!(std::fs::metadata(&real).unwrap().permissions().mode() & 0o777, 0o640);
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
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&long_path).unwrap().permissions().mode() & 0o077, 0);
        }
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
        finish_scan(&mut ws).unwrap();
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
            ropey::Rope::from_str("line0\n中文 Unsaved_Live_Token 与 ÜBER\n"),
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

        std::fs::remove_file(&dup).unwrap();
        std::fs::remove_dir_all(&sub).unwrap();
        assert!(!dup.exists());
        assert!(!sub.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    // 等待异步目录结果，确保测试有明确的超时边界。
    fn finish_scan(ws: &mut Workspace) -> std::io::Result<()> {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !ws.poll_scan(Waker::new(|| {}))? {
            assert!(std::time::Instant::now() < deadline, "目录扫描超时");
            std::thread::sleep(Duration::from_millis(1));
        }
        Ok(())
    }

    // 多次切换根目录时忽略过期快照，并保持当前文稿的祖先目录展开。
    #[test]
    fn scan_accepts_only_latest_root_and_preserves_expansion() {
        let dir = std::env::temp_dir().join(format!("vellir-scan-{}", std::process::id()));
        let notes = dir.join("notes");
        let deep = notes.join("a/b");
        let path = deep.join("文档.md");
        std::fs::create_dir(&dir).unwrap();
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(dir.join("old.md"), "").unwrap();
        std::fs::write(&path, "").unwrap();
        std::fs::write(notes.join(".hidden.md"), "").unwrap();
        std::fs::write(notes.join("z.md"), "").unwrap();
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&notes, notes.join("cycle.md")).unwrap();
            std::os::unix::fs::symlink(&path, notes.join("link.md")).unwrap();
        }
        let mut ws = Workspace::default();
        assert!(!ws.poll_scan(Waker::new(|| {})).unwrap());
        ws.set_root(dir.clone());
        ws.set_root(notes.clone());
        ws.reveal_path(&path);
        let revision = ws.revision;
        assert!(ws.is_scanning());
        finish_scan(&mut ws).unwrap();
        assert_eq!(ws.revision, revision + 1);
        assert!(!ws.is_scanning());
        assert!(ws.expanded_dirs.contains(&deep));
        assert_eq!(ws.has_file_links, cfg!(unix));
        let names: Vec<_> = ws.flat_files.iter().map(|f| f.name.as_str()).collect();
        #[cfg(unix)]
        assert_eq!(names, ["文档.md", "link.md", "z.md"]);
        #[cfg(not(unix))]
        assert_eq!(names, ["文档.md", "z.md"]);
        ws.collapse_all();
        ws.rescan();
        finish_scan(&mut ws).unwrap();
        assert!(ws.expanded_dirs.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
        ws.rescan();
        assert_eq!(finish_scan(&mut ws).unwrap_err().kind(), std::io::ErrorKind::NotFound);
        assert!(!ws.is_scanning());
    }

    // 验证模糊排序截断时的路径顺序、大小写与空查询限制。
    #[test]
    fn fuzzy_filter_preserves_ties_and_limits() {
        let files = ["b/Öne.md", "a/Öne.md", "a/Öne.md", "a/NONE.md"].map(|s| FlatFile {
            name: s.split_once('/').unwrap().1.to_owned(),
            rel_path: s.to_owned(),
            path: PathBuf::from(s),
        });
        assert_eq!(fuzzy_filter_files(&files, " ön ", 2), [1, 2]);
        assert_eq!(fuzzy_filter_files(&files, "ÖN", 9), [1, 2, 0]);
        assert_eq!(fuzzy_filter_files(&files, " ", 2), [0, 1]);
        assert!(fuzzy_filter_files(&files, "n", 0).is_empty());
    }

    /// 搜索只读取上限以内的文件，手动打开不截断原文，未保存内容仍优先。
    #[test]
    fn search_limit_does_not_truncate_open_documents() {
        let dir = std::env::temp_dir().join(format!("vellir-limit-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("note.md");
        std::fs::write(&path, "范围\n").unwrap();
        let file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        file.set_len(MAX_SEARCH_FILE_BYTES).unwrap();
        let mut ws = Workspace::default();
        ws.set_root(dir.clone());
        finish_scan(&mut ws).unwrap();
        let mut live = HashMap::new();
        assert_eq!(search_workspace_files(&ws.flat_files, &live, "范围", true, 10).total_matches, 1);
        file.set_len(MAX_SEARCH_FILE_BYTES + 1).unwrap();
        drop(file);
        assert_eq!(search_workspace_files(&ws.flat_files, &live, "范围", true, 10).total_matches, 0);
        assert_eq!(read_document(&path).unwrap().len() as u64, MAX_SEARCH_FILE_BYTES + 1);
        live.insert(path, ropey::Rope::from_str("范围"));
        assert_eq!(search_workspace_files(&ws.flat_files, &live, "范围", true, 10).total_matches, 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// 扫描后链接目标变为目录或失效时，读取和搜索都不能沿用旧的文件类型。
    #[cfg(unix)]
    #[test]
    fn document_links_are_checked_again_on_read() {
        use std::os::unix::fs::symlink;
        let dir = std::env::temp_dir().join(format!("vellir-links-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let note = dir.join("source");
        let link = dir.join("link.md");
        std::fs::write(&note, "插图").unwrap();
        symlink(&note, &link).unwrap();
        symlink(dir.join("missing"), dir.join("missing.md")).unwrap();
        let mut ws = Workspace::default();
        ws.set_root(dir.clone());
        finish_scan(&mut ws).unwrap();
        assert_eq!(ws.flat_files.len(), 1);
        assert_eq!(ws.flat_files[0].path, link);
        assert_eq!(read_document(&link).unwrap(), "插图");
        std::fs::remove_file(&note).unwrap();
        assert_eq!(read_document(&link).unwrap_err().kind(), std::io::ErrorKind::NotFound);
        std::fs::create_dir(&note).unwrap();
        assert_eq!(read_document(&link).unwrap_err().kind(), std::io::ErrorKind::InvalidInput);
        assert_eq!(search_workspace_files(&ws.flat_files, &HashMap::new(), "插图", true, 10).total_matches, 0);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// 两篇改稿分别新增和移除命中，未改稿件沿用旧结果，仍按工作区原顺序合并。
    #[test]
    fn incremental_search_reuses_only_unchanged_files() {
        let files = ["z.md", "b.md", "c.md", "a.md"].map(|name| FlatFile {
            name: name.to_owned(),
            rel_path: name.to_owned(),
            path: PathBuf::from(name),
        });
        let initial = HashMap::from([
            (files[0].path.clone(), ropey::Rope::from_str("空")),
            (files[1].path.clone(), ropey::Rope::from_str("旧命中")),
            (files[2].path.clone(), ropey::Rope::from_str("原文")),
            (files[3].path.clone(), ropey::Rope::from_str("标题\r\n保留命中\n末行命中")),
        ]);
        let base = search_workspace_files(&files, &initial, "命中", true, 4);
        assert_eq!(base.total_matches, 3);
        let mut live = HashMap::from([
            (files[0].path.clone(), ropey::Rope::from_str("新增命中")),
            (files[1].path.clone(), ropey::Rope::from_str("删除")),
        ]);
        let changed = live.keys().cloned().collect();
        let refreshed = search_workspace_files_cancellable(&files, &live, "命中", true, 4, Some((base, changed)), None).unwrap();
        assert_eq!(refreshed.total_matches, 3);
        assert!(!refreshed.truncated);
        assert_eq!(refreshed.files.len(), 2);
        assert_eq!(refreshed.files[0].path, files[0].path);
        assert_eq!(refreshed.files[1].path, files[3].path);
        assert_eq!(refreshed.files[1].matches[0].line_idx, 1);
        assert_eq!(refreshed.files[1].matches[1].preview, "末行命中");

        live.insert(files[1].path.clone(), ropey::Rope::from_str("命中\n命中"));
        let changed = HashSet::from([files[1].path.clone()]);
        let limited = search_workspace_files_cancellable(&files, &live, "命中", true, 4, Some((refreshed, changed)), None).unwrap();
        assert_eq!(limited.total_matches, 4);
        assert!(limited.truncated);
        assert_eq!(limited.files.len(), 3);
        assert_eq!(limited.files[2].matches.len(), 1);
        assert_eq!(limited.files[2].matches[0].preview, "保留命中");

        // 截断前的首篇不再提供快照，必须复用；尾篇需要恢复上次未查到的行。
        live.remove(&files[0].path);
        live.insert(files[1].path.clone(), ropey::Rope::from_str("无"));
        live.insert(files[3].path.clone(), initial[&files[3].path].clone());
        let changed = HashSet::from([files[1].path.clone()]);
        let recovered = search_workspace_files_cancellable(&files, &live, "命中", true, 4, Some((limited, changed)), None).unwrap();
        assert_eq!(recovered.total_matches, 3);
        assert!(!recovered.truncated);
        assert_eq!(recovered.files[0].matches[0].preview, "新增命中");
        assert_eq!(recovered.files[1].matches[1].preview, "末行命中");
    }

    /// 摘要在多字节字符、首尾截断与单行长文中保留原有的字符边界。
    #[test]
    fn snippets_keep_the_match_and_utf8_boundaries() {
        let text = "  甲乙丙丁😊戊己庚辛壬癸  ";
        assert_eq!(build_match_snippet(text, 2, 6), "甲乙丙丁😊戊…");
        assert_eq!(build_match_snippet(text, text.find('😊').unwrap(), 6), "…乙丙丁😊戊己…");
        assert_eq!(build_match_snippet(text, text.find('癸').unwrap(), 6), "…戊己庚辛壬癸");
        assert_eq!(build_match_snippet(text, 2, 72), text.trim());
        let long = format!("{}目标{}", "甲".repeat(100_000), "乙".repeat(100_000));
        assert_eq!(build_match_snippet(&long, 300_000, 6), "…甲甲甲目标乙…");
    }

    /// 大小写转换改变 UTF-8 长度时，结果仍应精确截取原文，包括命中前方与内部的变化。
    #[test]
    fn unicode_search_maps_only_matching_ranges() {
        for (line, query, expected) in [
            ("中文 ÜBER", "über", "ÜBER"),
            ("K开头 Café 末尾", "CAFÉ", "Café"),
            ("中文İ前缀 ÜBER", "über", "ÜBER"),
            ("前 İSTANBUL 后", "İstanbul", "İSTANBUL"),
            ("İK试 İK", "K试", "K试"),
            ("AKB 中文", "中文", "中文"),
            ("0123456789012345 AabC", "abc", "abC"),
            ("0123456789abcdef +", "+", "+"),
        ] {
            let (start, len) = LineSearch::new(query, false).find(line).unwrap();
            assert_eq!(&line[start..start + len], expected);
        }
        assert_eq!(LineSearch::new("É", false).find("ASCII"), None);
        assert_eq!(LineSearch::new("abc", false).find("0123456789012345 aaBC"), Some((18, 3)));
        let long = format!("{}文İ案", "Kİ中文".repeat(3000));
        let query = "文İ案";
        assert_eq!(LineSearch::new(query, false).find(&long), Some((long.len() - query.len(), query.len())));
    }

    /// 在真实块和搜索窗口的交界处插入唯一关键词，并与完整文本的命中和摘要对照。
    #[test]
    fn draft_windows_keep_original_offsets_and_previews() {
        let files = [FlatFile { name: "draft.md".into(), rel_path: "draft.md".into(), path: "draft.md".into() }];
        for (word, query) in [("跨块中文", "跨块中文"), ("ÉCHO", "écho"), ("İstanbul", "i\u{307}stanbul"), ("Window", "window"), ("Kelvin", "kelvin")] {
            let mut line = "文".repeat(30000);
            let boundary = ropey::Rope::from_str(&line).chunks().map(str::len).scan(0, |sum, n| {
                *sum += n;
                Some(*sum)
            }).find(|&n| n >= 32 * 1024).unwrap();
            let start = boundary - word.chars().next().unwrap().len_utf8();
            if !line.is_char_boundary(start) {
                line.replace_range(boundary - 3..boundary, "abc");
            }
            line.insert_str(start, word);
            let text = format!("{line}\r\n\n开头{word}\n{word}");
            let live = HashMap::from([(files[0].path.clone(), ropey::Rope::from_str(&text))]);
            let result = search_workspace_files(&files, &live, query, false, 3);
            assert_eq!(result.total_matches, 3);
            let hits = &result.files[0].matches;
            assert_eq!((hits[0].byte_start, hits[0].byte_len), (start, word.len()));
            assert_eq!(hits[0].preview, build_match_snippet(&line, start, 72));
            assert_eq!((hits[1].line_idx, hits[2].line_idx), (2, 3));
            let cancelled = AtomicU64::new(1);
            assert!(search_workspace_files_cancellable(&files, &live, query, false, 3, None, Some((&cancelled, 0))).is_none());
        }
    }

    /// 大小写展开的一部分不能作为独立匹配，后续完整命中仍然有效。
    #[test]
    fn skip_partial_unicode_expansion_and_continue() {
        let line = "中İ 后 中i";
        assert_eq!(LineSearch::new("中i", false).find(line), Some(("中İ 后 ".len(), "中i".len())));
        assert_eq!(LineSearch::new("中i", false).find("中İ"), None);
        assert_eq!(LineSearch::new("\u{307}文", false).find("İ文"), None);
        let files = [FlatFile { name: "draft.md".into(), rel_path: "draft.md".into(), path: "draft.md".into() }];
        for (text, query) in [("词 ÌΣ 测试", "ÌΣ"), ("中İ 后 中i", "中i"), ("中文İST", "i\u{307}st"), ("K 先于 k", "k"), ("K", "K"), ("Kelvin", "Kelvin"), ("ǆ", "ǅ")] {
            let doc = crate::buffer::DocumentBuffer::new(text);
            let live = HashMap::from([(files[0].path.clone(), doc.text_snapshot())]);
            let result = search_workspace_files(&files, &live, query, false, 30);
            let hit = &result.files[0].matches[0];
            assert_eq!(hit.byte_start..hit.byte_start + hit.byte_len, doc.find_matches(query, false)[0]);
        }
    }

    /// 含多种换行符的磁盘文件，打开前后的搜索位置与摘要应完全一致。
    #[test]
    fn disk_matches_use_editor_line_breaks() {
        let path = std::env::temp_dir().join(format!("vellir-breaks-{}.md", std::process::id()));
        let files = [FlatFile { name: "breaks.md".into(), rel_path: "breaks.md".into(), path: path.clone() }];
        let text = "一\r\n二\r目标\u{000B}3目标\u{000C}4目标\u{0085}5目标\u{2028}6目标\u{2029}7目标\r\n8目标";
        std::fs::write(&path, text).unwrap();
        let live = HashMap::from([(path.clone(), crate::buffer::DocumentBuffer::new(text).text_snapshot())]);
        for limit in [1, 4, 30] {
            let disk = search_workspace_files(&files, &HashMap::new(), "目标", true, limit);
            let draft = search_workspace_files(&files, &live, "目标", true, limit);
            assert_eq!(disk.total_matches, 7.min(limit));
            for (a, b) in disk.files[0].matches.iter().zip(&draft.files[0].matches) {
                assert_eq!((a.line_idx, a.byte_start, &a.preview), (b.line_idx, b.byte_start, &b.preview));
            }
        }
        std::fs::remove_file(path).unwrap();
    }

    /// 工作区新建、重命名和保存均不应使用设备名或引入额外路径。
    #[test]
    fn windows_names_reject_devices_and_streams() {
        for name in ["a:b", "a|b", "a?", "a.", "a ", "a\u{1}b", "cON.md", "PRN .txt", "COM1", "Lpt³.md", "nul.tar.gz", "CONOUT$"] {
            assert!(invalid_windows_name(name), "{name}");
        }
        for name in ["笔记.md", "COM10.md", "contact.md", "LPT.md", "a.b.c", ".hidden", "计划 1"] {
            assert!(!invalid_windows_name(name), "{name}");
        }
    }

    /// 检查本地盘符与相对路径，同时排除系统设备和网络共享。
    #[cfg(windows)]
    #[test]
    fn windows_local_paths_exclude_shares_and_devices() {
        assert_eq!(fuzzy_score("dir/note", r"dir\note.md"), fuzzy_score("dir/note", "dir/note.md"));
        for path in [r"C:\notes\笔记.md", "D:/docs/a.md", r"\\?\C:\notes\a.md", "../assets/a.png", r".\assets\b.png"] {
            assert!(is_local_path(Path::new(path)), "{path}");
        }
        for path in [r"\\host\share\a.md", "//host/share", r"\\?\UNC\host\share", r"\\.\C:\notes", r"C:note.md", r"\note.md", "file.md:stream", "nul.md", ""] {
            assert!(!is_local_path(Path::new(path)), "{path}");
        }
    }

    /// 只读保存失败后，原文件内容完整且目录中没有残留的临时稿。
    #[cfg(windows)]
    #[test]
    fn windows_readonly_save_keeps_original() {
        let dir = std::env::temp_dir().join(format!("vellir-readonly-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("只读.md");
        atomic_write_file(&path, b"original").unwrap();
        let previous = std::fs::metadata(&path).unwrap().permissions();
        let mut readonly = previous.clone();
        readonly.set_readonly(true);
        std::fs::set_permissions(&path, readonly).unwrap();
        assert_eq!(atomic_write_file(&path, b"changes").unwrap_err().kind(), std::io::ErrorKind::PermissionDenied);
        assert_eq!(std::fs::read(&path).unwrap(), b"original");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::set_permissions(&path, previous).unwrap();
        atomic_write_file(&path, b"changes").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"changes");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn file_watcher_clears_pending_flag_on_target_switch_and_drops_cleanly() {
        let dir = std::env::temp_dir().join(format!("vellir-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        let a = dir.join("a.md");
        let b = dir.join("b.md");
        std::fs::write(&a, "one").unwrap();
        std::fs::write(&b, "two").unwrap();

        let mut watcher = FileWatcher::default();
        watcher.ensure_started(Waker::new(|| {}));
        watcher.watch(Some(&a));
        watcher.shared.changed.store(true, Ordering::Release);
        // Switching to another file must clear any stale pending change from the previous file.
        watcher.watch(Some(&b));
        assert!(!watcher.take_changed());
        drop(watcher);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
