//! Document and multi-tab session management decoupled from `EditorView` rendering.
//!
//! Architecture & Extensibility:
//! - `TabManager` owns all open `TabSession` instances and enforces the active-tab invariant
//!   (active tab's `DocumentBuffer` is mounted inside the shared `EditorView`; inactive tabs
//!   stash their `DocumentBuffer`, undo/redo history, scroll offset, and mode with O(1) swap).
//! - Caching `canonical_path` on `DocumentSession` avoids repeated `canonicalize` syscalls
//!   when deduplicating opens or saves across many tabs.
//! - Keeping `TabManager` completely independent of `VellirApp` and `EditorView` enables
//!   future Split View (one `TabManager` per pane), drag-to-reorder tabs (`move_tab`),
//!   session persistence across restarts, and background auto-save with minimal churn.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use sha2::{Digest, Sha256};

use crate::buffer::DocumentBuffer;
use crate::editor::EditorMode;
use crate::i18n::Locale;
use crate::workspace::{FileStamp, format_display_dir, read_file_stamp};

static NEXT_TAB_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppView {
    Welcome,
    Editor,
}

#[derive(Debug, Default, Clone)]
pub struct DocumentSession {
    pub file_path: Option<PathBuf>,
    canonical_path: Option<PathBuf>,
    pub last_known_stamp: Option<FileStamp>,
    pub external_conflict: bool,
    /// 最近读入或成功保存的原始字节摘要，识别同时间戳、同长度的外部修改。
    pub disk_digest: Option<[u8; 32]>,
}

impl DocumentSession {
    pub fn document_name(&self, locale: Locale) -> String {
        self.file_path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| locale.strings().untitled_name.to_owned())
    }

    pub fn needs_disk_check(&self, observed: Option<FileStamp>) -> bool {
        self.external_conflict || self.last_known_stamp != observed
    }

    pub fn reset_untitled(&mut self) {
        self.file_path = None;
        self.canonical_path = None;
        self.last_known_stamp = None;
        self.external_conflict = false;
        self.disk_digest = None;
    }

    pub fn bind_file(&mut self, path: PathBuf, stamp: Option<FileStamp>) {
        self.canonical_path = std::fs::canonicalize(&path).ok();
        self.file_path = Some(path);
        self.last_known_stamp = stamp;
        self.external_conflict = false;
        self.disk_digest = None;
    }

    pub fn rebind_path_only(&mut self, new_path: PathBuf) {
        self.canonical_path = std::fs::canonicalize(&new_path).ok();
        self.file_path = Some(new_path);
    }

    pub fn matches_path(&self, path: &Path, path_canonical: Option<&Path>) -> bool {
        let Some(ref p) = self.file_path else {
            return false;
        };
        if p == path {
            return true;
        }
        match (self.canonical_path.as_deref(), path_canonical) {
            (Some(a), Some(b)) => a == b,
            _ => false,
        }
    }

    /// 保存最近一次确认的磁盘原文摘要，作为下次自动保存的比较基准。
    pub fn accept_disk_text(&mut self, text: &str) {
        self.disk_digest = Some(Sha256::digest(text.as_bytes()).into());
        self.external_conflict = false;
    }
}

/// The editor holds the mounted buffer exclusively. A deferred tab has never
/// owned text, so it cannot be dirty or supply a snapshot for another tab.
#[derive(Debug)]
enum TabDocument {
    Deferred,
    Mounted,
    Stored(Box<DocumentBuffer>),
}

#[derive(Debug)]
pub struct TabSession {
    pub id: u64,
    pub session: DocumentSession,
    pub title_override: Option<String>,
    document: TabDocument,
    pub mode: EditorMode,
    pub scroll_y: f32,
    pub is_guide: bool,
}

impl TabSession {
    pub fn new_active_untitled() -> Self {
        Self {
            id: NEXT_TAB_ID.fetch_add(1, Ordering::Relaxed),
            session: DocumentSession::default(),
            title_override: None,
            document: TabDocument::Mounted,
            mode: EditorMode::LivePreview,
            scroll_y: 0.0,
            is_guide: false,
        }
    }

    pub fn new_active_guide(title: String) -> Self {
        Self {
            id: NEXT_TAB_ID.fetch_add(1, Ordering::Relaxed),
            session: DocumentSession::default(),
            title_override: Some(title),
            document: TabDocument::Mounted,
            mode: EditorMode::LivePreview,
            scroll_y: 0.0,
            is_guide: true,
        }
    }

    pub fn new_active_file(path: PathBuf, stamp: Option<FileStamp>, content: &str) -> Self {
        let mut session = DocumentSession::default();
        session.bind_file(path, stamp);
        session.accept_disk_text(content);
        Self {
            id: NEXT_TAB_ID.fetch_add(1, Ordering::Relaxed),
            session,
            title_override: None,
            document: TabDocument::Mounted,
            mode: EditorMode::LivePreview,
            scroll_y: 0.0,
            is_guide: false,
        }
    }

    fn deferred(path: PathBuf) -> Self {
        let mut tab = Self::new_active_untitled();
        tab.session.bind_file(path, None);
        tab.document = TabDocument::Deferred;
        tab
    }

    pub fn buffer<'a>(&'a self, mounted: Option<&'a DocumentBuffer>) -> Option<&'a DocumentBuffer> {
        match &self.document {
            TabDocument::Mounted => mounted,
            TabDocument::Stored(buf) => Some(buf),
            TabDocument::Deferred => None,
        }
    }

    pub fn buffer_mut<'a>(&'a mut self, mounted: &'a mut DocumentBuffer) -> Option<&'a mut DocumentBuffer> {
        match &mut self.document {
            TabDocument::Mounted => Some(mounted),
            TabDocument::Stored(buf) => Some(buf),
            TabDocument::Deferred => None,
        }
    }

    pub fn display_name(&self, locale: Locale) -> String {
        if let Some(ref title) = self.title_override
            && self.session.file_path.is_none()
        {
            return title.clone();
        }
        self.session.document_name(locale)
    }

    pub fn is_dirty(&self, active_buffer: Option<&DocumentBuffer>) -> bool {
        self.buffer(active_buffer).is_some_and(DocumentBuffer::is_dirty)
    }

    /// True if this tab is a completely empty, untouched untitled draft that can be
    /// cleanly replaced when opening a file instead of leaving empty tabs behind.
    pub fn is_pristine_untitled(&self, active_buffer: Option<&DocumentBuffer>) -> bool {
        if self.session.file_path.is_some() || self.is_guide {
            return false;
        }
        let Some(buf) = self.buffer(active_buffer) else {
            return false;
        };
        !buf.is_dirty() && buf.len_bytes() == 0
    }
}

/// Lightweight read-only snapshot of a tab passed to declarative UI views (`TabBar`, `AllTabs`).
#[derive(Debug, Clone)]
pub struct TabItemView {
    pub id: u64,
    pub title: String,
    pub subtitle: Option<String>,
    pub file_path: Option<PathBuf>,
    pub is_active: bool,
    pub is_dirty: bool,
    pub external_conflict: bool,
    pub word_count: Option<usize>,
}

/// Cache signature for avoiding per-frame `Vec<TabItemView>` allocations during idle/hover/scroll.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct TabViewsCacheKey {
    structure_rev: u64,
    view: Option<AppView>,
    locale: Option<Locale>,
    workspace_rev: u64,
    active_doc_version: u64,
    active_dirty: bool,
    active_conflict: bool,
    active_doc_id: u64,
}

/// Cohesive owner of open tabs, active index invariant, path lookup, and cached tab view snapshots.
#[derive(Debug, Default)]
pub struct TabManager {
    tabs: Vec<TabSession>,
    active: Option<usize>,
    revision: u64,
    cached_views_key: TabViewsCacheKey,
    cached_views: Vec<TabItemView>,
}

impl TabManager {
    pub fn len(&self) -> usize {
        self.tabs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    pub fn active_index(&self) -> Option<usize> {
        self.active
    }

    pub fn active_tab(&self) -> Option<&TabSession> {
        self.active.and_then(|i| self.tabs.get(i))
    }

    pub fn active_tab_mut(&mut self) -> Option<&mut TabSession> {
        let i = self.active?;
        self.tabs.get_mut(i)
    }

    pub fn active_session(&self) -> Option<&DocumentSession> {
        self.active_tab().map(|t| &t.session)
    }

    pub fn active_session_mut(&mut self) -> Option<&mut DocumentSession> {
        self.bump_revision();
        self.active_tab_mut().map(|t| &mut t.session)
    }

    pub fn active_file_path(&self) -> Option<&PathBuf> {
        self.active_session().and_then(|s| s.file_path.as_ref())
    }

    pub fn get(&self, idx: usize) -> Option<&TabSession> {
        self.tabs.get(idx)
    }

    pub fn get_mut(&mut self, idx: usize) -> Option<&mut TabSession> {
        self.bump_revision();
        self.tabs.get_mut(idx)
    }

    pub fn iter(&self) -> std::slice::Iter<'_, TabSession> {
        self.tabs.iter()
    }

    pub fn bump_revision(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn index_by_id(&self, id: u64) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    pub fn index_by_path(&self, path: &Path) -> Option<usize> {
        let canon = std::fs::canonicalize(path).ok();
        self.tabs
            .iter()
            .position(|t| t.session.matches_path(path, canon.as_deref()))
    }

    pub fn index_of_guide(&self) -> Option<usize> {
        self.tabs.iter().position(|t| t.is_guide)
    }

    pub fn is_dirty(&self, idx: usize, active_buffer: &DocumentBuffer) -> bool {
        let Some(tab) = self.tabs.get(idx) else {
            return false;
        };
        let mounted = (self.active == Some(idx)).then_some(active_buffer);
        tab.is_dirty(mounted)
    }

    pub fn first_dirty_index(&self, active_buffer: &DocumentBuffer, discarded: &[(u64, u64)]) -> Option<usize> {
        self.tabs.iter().enumerate().position(|(i, tab)| {
            let buffer = tab.buffer((self.active == Some(i)).then_some(active_buffer));
            buffer.is_some_and(|b| b.is_dirty() && !discarded.contains(&(tab.id, b.version())))
        })
    }

    pub fn active_is_pristine_untitled(&self, active_buffer: &DocumentBuffer) -> bool {
        self.active_tab()
            .is_some_and(|t| t.is_pristine_untitled(Some(active_buffer)))
    }

    pub fn push_active(&mut self, tab: TabSession) -> usize {
        assert!(self.active.is_none(), "store the mounted buffer before opening a tab");
        self.tabs.push(tab);
        let idx = self.tabs.len() - 1;
        self.active = Some(idx);
        self.bump_revision();
        idx
    }

    pub fn restore_path(&mut self, path: PathBuf) {
        self.tabs.push(TabSession::deferred(path));
        self.bump_revision();
    }

    /// Load before detaching the current editor. Failed reads leave both tabs intact.
    pub fn ensure_loaded(&mut self, index: usize) -> std::io::Result<()> {
        let tab = &mut self.tabs[index];
        if matches!(tab.document, TabDocument::Deferred) {
            let path = tab.session.file_path.as_deref().ok_or(std::io::ErrorKind::NotFound)?;
            let stamp = read_file_stamp(path);
            let content = crate::workspace::read_document(path)?;
            tab.session.last_known_stamp = stamp;
            tab.session.accept_disk_text(&content);
            tab.document = TabDocument::Stored(Box::new(DocumentBuffer::new(&content)));
            self.bump_revision();
        }
        Ok(())
    }

    pub fn store_active(&mut self, (buf, mode, scroll_y): (DocumentBuffer, EditorMode, f32)) {
        let index = self.active.take().expect("only a mounted document can be stored");
        let tab = &mut self.tabs[index];
        tab.document = TabDocument::Stored(Box::new(buf));
        tab.mode = mode;
        tab.scroll_y = scroll_y;
        self.bump_revision();
    }

    pub fn mount(&mut self, index: usize) -> (DocumentBuffer, EditorMode, f32) {
        debug_assert!(self.active.is_none());
        let tab = &mut self.tabs[index];
        let TabDocument::Stored(buf) = std::mem::replace(&mut tab.document, TabDocument::Mounted) else {
            unreachable!("load document before mount");
        };
        let state = (*buf, tab.mode, tab.scroll_y);
        self.active = Some(index);
        self.bump_revision();
        state
    }

    /// 返回是否关闭了当前标签、建议激活的下标和需要更新搜索结果的原路径。
    pub fn remove_by_id(&mut self, tab_id: u64) -> Option<(bool, Option<usize>, Option<PathBuf>)> {
        let idx = self.index_by_id(tab_id)?;
        let was_active = self.active == Some(idx);
        let path = self.tabs.remove(idx).session.file_path;
        self.bump_revision();

        if was_active {
            self.active = None;
            let next = (!self.tabs.is_empty()).then(|| idx.min(self.tabs.len() - 1));
            Some((true, next, path))
        } else {
            if let Some(active) = self.active
                && active > idx
            {
                self.active = Some(active - 1);
            }
            Some((false, self.active, path))
        }
    }

    pub fn ids_other_than(&self, keep_id: u64) -> Vec<u64> {
        self.tabs
            .iter()
            .filter(|t| t.id != keep_id)
            .map(|t| t.id)
            .collect()
    }

    pub fn ids_to_right_of(&self, id: u64) -> Vec<u64> {
        let Some(pos) = self.index_by_id(id) else {
            return Vec::new();
        };
        self.tabs[pos + 1..].iter().map(|t| t.id).collect()
    }

    pub fn next_cycle_index(&self, delta: isize) -> Option<usize> {
        if self.tabs.len() <= 1 {
            return None;
        }
        let len = self.tabs.len() as isize;
        let cur = self.active.unwrap_or(0) as isize;
        Some((cur + delta).rem_euclid(len) as usize)
    }

    /// Reorders a tab from `from` to `to` while preserving the active tab reference.
    /// Ready for future drag-to-reorder tab bar support.
    #[allow(dead_code)]
    pub fn move_tab(&mut self, from: usize, to: usize) {
        if from >= self.tabs.len() || to >= self.tabs.len() || from == to {
            return;
        }
        let active_id = self.active_tab().map(|t| t.id);
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.active = active_id.and_then(|id| self.index_by_id(id));
        self.bump_revision();
    }

    pub fn sync_guide_titles(&mut self, guide_title: &str) {
        let mut changed = false;
        for tab in &mut self.tabs {
            if tab.is_guide && tab.session.file_path.is_none() {
                tab.title_override = Some(guide_title.to_owned());
                changed = true;
            }
        }
        if changed {
            self.bump_revision();
        }
    }

    /// Updates all open tab paths affected by a file or folder rename on disk.
    pub fn apply_rename(&mut self, old_path: &Path, new_path: &Path, is_dir: bool) {
        for tab in &mut self.tabs {
            let Some(ref p) = tab.session.file_path else {
                continue;
            };
            if is_dir {
                if let Ok(rel) = p.strip_prefix(old_path) {
                    tab.session.rebind_path_only(new_path.join(rel));
                }
            } else if p == old_path {
                tab.session.rebind_path_only(new_path.to_path_buf());
            }
        }
        self.bump_revision();
    }

    /// Returns `(tab_id, is_dirty)` for every inactive tab whose path matches `path`
    /// (used to deduplicate tabs after `Save As`).
    pub fn inactive_duplicates_of(&self, path: &Path, active_buffer: &DocumentBuffer) -> Vec<(u64, bool)> {
        let canon = std::fs::canonicalize(path).ok();
        self.tabs
            .iter()
            .enumerate()
            .filter(|(i, _)| Some(*i) != self.active)
            .filter(|(_, t)| t.session.matches_path(path, canon.as_deref()))
            .map(|(i, t)| (t.id, self.is_dirty(i, active_buffer)))
            .collect()
    }

    pub fn collect_dirty_files(&self, active_buffer: &DocumentBuffer) -> HashSet<PathBuf> {
        let mut out = HashSet::new();
        for (i, tab) in self.tabs.iter().enumerate() {
            if self.is_dirty(i, active_buffer)
                && let Some(ref path) = tab.session.file_path
            {
                out.insert(path.clone());
            }
        }
        out
    }

    /// 在提交搜索任务时才获取未保存的快照，增量更新只收集指定路径。
    pub fn collect_dirty_tab_texts(&self, active_buffer: &DocumentBuffer, paths: Option<&HashSet<PathBuf>>) -> HashMap<PathBuf, ropey::Rope> {
        let mut out = HashMap::new();
        for (i, tab) in self.tabs.iter().enumerate() {
            let Some(ref path) = tab.session.file_path else {
                continue;
            };
            if paths.is_some_and(|changed| !changed.contains(path)) {
                continue;
            }
            if let Some(buf) = tab.buffer((self.active == Some(i)).then_some(active_buffer))
                && buf.is_dirty()
            {
                out.insert(path.clone(), buf.text_snapshot());
            }
        }
        out
    }

    /// Returns a cached slice of `TabItemView` snapshots, rebuilding ONLY when tab structure,
    /// active state, dirty/conflict flags, locale, workspace, or active doc version actually change.
    pub fn views(
        &mut self,
        view: AppView,
        locale: Locale,
        workspace_root: Option<&Path>,
        workspace_rev: u64,
        active_buffer: &DocumentBuffer,
    ) -> &[TabItemView] {
        let active_dirty = self.active.is_some() && active_buffer.is_dirty();
        let active_conflict = self
            .active_session()
            .is_some_and(|s| s.external_conflict);
        let key = TabViewsCacheKey {
            structure_rev: self.revision,
            view: Some(view),
            locale: Some(locale),
            workspace_rev,
            active_doc_version: if self.active.is_some() {
                active_buffer.version()
            } else {
                0
            },
            active_dirty,
            active_conflict,
            active_doc_id: active_buffer.doc_id(),
        };

        if self.cached_views_key != key {
            // 仅正文或保存状态变化时，保留所有标签的标题及路径。
            let previous = self.cached_views_key;
            if previous.structure_rev == key.structure_rev && previous.view == key.view && previous.locale == key.locale && previous.workspace_rev == key.workspace_rev
                && let Some(index) = self.active
            {
                let item = &mut self.cached_views[index];
                item.word_count = Some(active_buffer.word_count());
                item.is_dirty = active_dirty;
                item.external_conflict = active_conflict;
                self.cached_views_key = key;
                return &self.cached_views;
            }
            self.cached_views.clear();
            self.cached_views.reserve(self.tabs.len());
            for (i, tab) in self.tabs.iter().enumerate() {
                let is_active = view == AppView::Editor && self.active == Some(i);
                let mounted = (self.active == Some(i)).then_some(active_buffer);
                let subtitle = tab.session.file_path.as_ref().map(|p| {
                    workspace_root
                        .and_then(|root| p.strip_prefix(root).ok())
                        .map(|rel| rel.display().to_string())
                        .unwrap_or_else(|| format_display_dir(p, 48))
                });
                self.cached_views.push(TabItemView {
                    id: tab.id,
                    title: tab.display_name(locale),
                    subtitle,
                    file_path: tab.session.file_path.clone(),
                    is_active,
                    is_dirty: tab.is_dirty(mounted),
                    external_conflict: tab.session.external_conflict,
                    word_count: tab.buffer(mounted).map(DocumentBuffer::word_count),
                });
            }
            self.cached_views_key = key;
        }

        &self.cached_views
    }

    /// 快速打开仅在标签结构或活动文稿变化时更新候选。
    pub fn revision(&self) -> u64 {
        self.revision
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pristine_untitled_detection_works_for_active_and_stashed_tabs() {
        let mut tab = TabSession::new_active_untitled();
        let empty = DocumentBuffer::new("");
        assert!(tab.is_pristine_untitled(Some(&empty)));

        let mut edited = DocumentBuffer::new("");
        edited.insert_text("hello");
        assert!(!tab.is_pristine_untitled(Some(&edited)));

        tab.document = TabDocument::Stored(Box::new(empty));
        assert!(tab.is_pristine_untitled(None));

        tab.is_guide = true;
        assert!(!tab.is_pristine_untitled(None));
    }

    #[test]
    fn tab_display_name_prefers_file_name_over_title_override() {
        let mut tab = TabSession::new_active_guide("Guide".to_owned());
        assert_eq!(tab.display_name(Locale::En), "Guide");
        tab.session.bind_file(PathBuf::from("/tmp/notes.md"), None);
        assert_eq!(tab.display_name(Locale::En), "notes.md");
    }

    #[test]
    fn tab_manager_reorder_and_remove_preserve_active_invariant() {
        let mut mgr = TabManager::default();
        let t0 = TabSession::new_active_untitled();
        let t1 = TabSession::new_active_untitled();
        let t2 = TabSession::new_active_untitled();
        let id0 = t0.id;
        let id1 = t1.id;
        let id2 = t2.id;
        mgr.push_active(t0);
        mgr.store_active((DocumentBuffer::new("first"), EditorMode::LivePreview, 0.));
        mgr.push_active(t1);
        mgr.store_active((DocumentBuffer::new("second"), EditorMode::LivePreview, 0.));
        mgr.push_active(t2);
        assert_eq!(mgr.active_index(), Some(2));
        assert_eq!(mgr.ids_other_than(id1), vec![id0, id2]);
        assert_eq!(mgr.ids_to_right_of(id0), vec![id1, id2]);

        // Move active tab from index 2 to index 0 -> active index follows to 0.
        mgr.move_tab(2, 0);
        assert_eq!(mgr.active_index(), Some(0));
        assert_eq!(mgr.active_tab().map(|t| t.id), Some(id2));

        // Remove inactive tab after active -> active stays 0.
        assert_eq!(mgr.remove_by_id(id1), Some((false, Some(0), None)));
        assert_eq!(mgr.active_index(), Some(0));

        // Remove active tab -> suggests index 0 (id0).
        assert_eq!(mgr.remove_by_id(id2), Some((true, Some(0), None)));
        assert_eq!(mgr.mount(0).0.text(), "first");
        assert_eq!(mgr.remove_by_id(id0), Some((true, None, None)));
        assert!(mgr.is_empty());
    }
}
