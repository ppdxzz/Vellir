//! 文稿生命周期。所有标签切换都先装入目标，再交出当前缓冲区。
//! 文件选择器和冲突对话框共用同一续办入口，只有成功提交后才允许关闭或退出。

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use cpui::{FileDialog, Ui};

use super::{GUIDE_DOC, GUIDE_DOC_EN, PendingAction, VellirApp};
use crate::buffer::DocumentBuffer;
use crate::config::StartupBehavior;
use crate::session::{AppView, DocumentSession, TabSession};
use crate::ui::overlays::{ConflictDecision, UnsavedDecision};
use crate::ui::{NoticeKind, SidebarTab};
use crate::update::Restart;
use crate::workspace::{atomic_write_file, read_document};

impl VellirApp {
    pub(super) fn active_session(&self) -> Option<&DocumentSession> {
        self.tabs.active_session()
    }

    pub(super) fn active_session_mut(&mut self) -> Option<&mut DocumentSession> {
        self.tabs.active_session_mut()
    }

    pub(super) fn active_file_path(&self) -> Option<&PathBuf> {
        self.tabs.active_file_path()
    }

    pub(super) fn active_doc_label(&self) -> String {
        self.tabs
            .active_tab()
            .map(|t| t.display_name(self.config.locale))
            .unwrap_or_else(|| self.config.locale.strings().untitled_name.to_owned())
    }

    /// 离开文稿时执行切换保存策略，再将缓冲区及编辑状态移回原标签。
    fn stash_active_tab(&mut self) {
        if self.pending_action.is_none() && self.save_dialog_tab.is_none() {
            if self.config.save_on_tab_switch && let Some(index) = self.tabs.active_index() {
                self.queue_switch_save(index);
            } else if self.config.auto_save && self.editor.buffer.version() != self.last_edit_version {
                self.schedule_auto_save();
            }
        }
        let Some(tab) = self.tabs.active_tab() else { return };
        self.find_origin = None;
        if self.editor.buffer.version() != self.last_edit_version
            && let Some(path) = &tab.session.file_path
        {
            self.sidebar.note_search_change(&self.workspace, path);
        }
        self.tabs.store_active(self.editor.swap_document(
            DocumentBuffer::new(""),
            crate::editor::EditorMode::LivePreview,
            0.0,
        ));
    }

    /// Mounts tab `idx` into the shared `EditorView`, restoring its undo stack,
    /// caret, scroll offset, and LivePreview/Source mode.
    pub(super) fn mount_tab(&mut self, idx: usize) -> bool {
        if idx >= self.tabs.len() {
            return false;
        }
        if self.tabs.active_index() == Some(idx) {
            self.view = AppView::Editor;
            self.editor.request_focus();
            return true;
        }
        if let Err(err) = self.tabs.ensure_loaded(idx) {
            self.set_notice(
                format!("{}{err}", self.config.locale.strings().err_open_failed),
                NoticeKind::Error,
            );
            return false;
        }
        self.stash_active_tab();
        let (buf, mode, scroll_y) = self.tabs.mount(idx);
        self.editor.swap_document(buf, mode, scroll_y);
        self.view = AppView::Editor;
        self.last_edit_version = self.editor.buffer.version();
        self.sync_editor_paths();
        let file = self.active_file_path().cloned();
        let observed = self.watcher.watch(file.as_deref());
        if let Some(path) = file
            && self.active_session().is_some_and(|s| s.needs_disk_check(observed))
        {
            self.reconcile_disk_change(&path, observed);
        }
        self.find.invalidate_cache();
        if self.find.open {
            self.refresh_find_matches(false);
        }
        self.editor.request_focus();
        true
    }

    pub(super) fn sync_editor_paths(&mut self) {
        let file = self.active_file_path().cloned();
        self.editor.set_paths(file.as_deref(), self.workspace.root.as_deref());
    }

    fn update_watch_target(&mut self) {
        let file = self.active_file_path().cloned();
        let stamp = self.watcher.watch(file.as_deref());
        if let Some(sess) = self.active_session_mut() {
            sess.last_known_stamp = stamp;
        }
    }

    /// 处理已收到的磁盘变更通知，读取失败时保留内存中的正文与冲突保护。
    pub(super) fn handle_external_file_change(&mut self) {
        let Some(path) = self.active_file_path().cloned() else {
            return;
        };
        let observed = self.watcher.watch(Some(&path));
        self.reconcile_disk_change(&path, observed);
        self.find.invalidate_cache();
        self.refresh_find_matches(false);
    }

    // Watch notifications and reactivated tabs share exactly the same baseline.
    // Metadata-only changes (including a rename) must not conflict with local edits.
    fn reconcile_disk_change(&mut self, path: &Path, observed: Option<crate::workspace::FileStamp>) {
        use sha2::{Digest, Sha256};
        self.sidebar.note_disk_change(&self.workspace, path);
        let disk_text = match read_document(path) {
            Ok(text) => text,
            Err(err) => {
                if let Some(session) = self.active_session_mut() {
                    session.external_conflict = true;
                }
                self.set_notice(
                    format!("{}{err}", self.config.locale.strings().err_reload_failed),
                    NoticeKind::Warning,
                );
                return;
            }
        };
        let s = self.config.locale.strings();
        let digest: [u8; 32] = Sha256::digest(disk_text.as_bytes()).into();
        let unchanged = self.active_session().is_some_and(|s| s.disk_digest == Some(digest));
        let reload = !unchanged && !self.editor.buffer.is_dirty();
        if !unchanged && !reload {
            if disk_text != self.editor.buffer.text_for_save() {
                if let Some(session) = self.active_session_mut() {
                    session.external_conflict = true;
                }
                self.set_notice(s.notice_changed_on_disk, NoticeKind::Warning);
                return;
            }
            // An external writer saved our exact draft. Undo must now be dirty.
            self.editor.buffer.mark_saved();
        }
        if let Some(session) = self.active_session_mut() {
            session.last_known_stamp = observed;
            session.disk_digest = Some(digest);
            session.external_conflict = false;
        }
        if reload {
            self.editor.reload_preserving_view(&disk_text);
            self.last_edit_version = self.editor.buffer.version();
            self.set_notice(s.notice_reloaded, NoticeKind::Info);
        } else if self.status_notice.as_ref().is_some_and(|notice| {
            notice.text.starts_with(s.err_reload_failed) || notice.text == s.notice_changed_on_disk
        }) {
            self.status_notice = None;
        }
    }

    pub(super) fn new_document_now(&mut self) {
        self.stash_active_tab();
        self.close_find_bar();
        self.tabs.push_active(TabSession::new_active_untitled());
        self.editor.load_text("");
        self.last_edit_version = self.editor.buffer.version();
        self.view = AppView::Editor;
        self.sync_editor_paths();
        self.update_watch_target();
        self.find.invalidate_cache();
        self.editor.request_focus();
        self.set_notice(self.config.locale.strings().notice_new_doc, NoticeKind::Info);
    }

    pub(super) fn open_welcome_now(&mut self) {
        self.stash_active_tab();
        self.close_find_bar();
        self.view = AppView::Welcome;
        self.sync_editor_paths();
        self.watcher.watch(None);
        self.status_notice = None;
    }

    pub(super) fn open_guide_now(&mut self) {
        if let Some(existing) = self.tabs.index_of_guide() {
            self.mount_tab(existing);
            return;
        }
        let guide_title = self.config.locale.strings().guide_tab_title.to_owned();
        let reuse_active = self.tabs.active_is_pristine_untitled(&self.editor.buffer);

        self.close_find_bar();
        if reuse_active && let Some(tab) = self.tabs.active_tab_mut() {
            let old_id = tab.id;
            *tab = TabSession::new_active_guide(guide_title);
            self.forget_tab_positions(old_id);
            self.tabs.bump_revision();
        } else {
            self.stash_active_tab();
            self.tabs.push_active(TabSession::new_active_guide(guide_title));
        }
        let base_guide = if self.config.locale == crate::i18n::Locale::En {
            GUIDE_DOC_EN
        } else {
            GUIDE_DOC
        };
        #[cfg(windows)]
        let guide = base_guide
            .replace("Cmd + Option + F", "Ctrl + H")
            .replace("Cmd", "Ctrl")
            .replace("macOS", "Windows")
            .replace(
                "Retina",
                if self.config.locale == crate::i18n::Locale::En {
                    "HiDPI"
                } else {
                    "高分屏"
                },
            )
            .replace("格式 → 快速插入", "主菜单 → 插入")
            .replace("~5MB 单文件", "单文件");
        #[cfg(not(windows))]
        self.editor.load_text(base_guide);
        #[cfg(windows)]
        self.editor.load_text(&guide);
        self.last_edit_version = self.editor.buffer.version();
        self.view = AppView::Editor;
        self.sync_editor_paths();
        self.update_watch_target();
        self.find.invalidate_cache();
        self.editor.request_focus();
        self.status_notice = None;
    }

    pub(super) fn open_file_path(&mut self, path: PathBuf) -> bool {
        #[cfg(windows)]
        if !self.allow_local_path(&path) {
            return false;
        }
        if let Some(existing) = self.tabs.index_by_path(&path) {
            return self.mount_tab(existing);
        }

        let s = self.config.locale.strings();
        match read_document(&path) {
            Ok(content) => {
                let reuse_active = self.tabs.active_is_pristine_untitled(&self.editor.buffer);
                if !reuse_active {
                    self.stash_active_tab();
                }
                let stamp = self.watcher.watch(Some(&path));
                if reuse_active && let Some(tab) = self.tabs.active_tab_mut() {
                    let old_id = tab.id;
                    *tab = TabSession::new_active_file(path.clone(), stamp, &content);
                    self.forget_tab_positions(old_id);
                    self.tabs.bump_revision();
                } else {
                    self.tabs
                        .push_active(TabSession::new_active_file(path.clone(), stamp, &content));
                }

                self.editor.load_text(&content);
                self.last_edit_version = self.editor.buffer.version();
                if self.workspace.root.is_none()
                    && let Some(parent) = path.parent()
                {
                    self.set_workspace_dir(parent.to_path_buf());
                } else {
                    self.workspace.reveal_path(&path);
                }
                self.view = AppView::Editor;
                self.sync_editor_paths();
                self.find.invalidate_cache();
                self.refresh_find_matches(false);
                self.config.record_recent_file(path);
                self.sync_session_snapshot();
                self.config.save();
                self.editor.request_focus();
                self.set_notice(s.notice_opened, NoticeKind::Info);
                true
            }
            Err(err) => {
                self.set_notice(format!("{}{err}", s.err_open_failed), NoticeKind::Error);
                false
            }
        }
    }

    pub(super) fn close_tab_now(&mut self, tab_id: u64) {
        let Some((was_active, next_idx, path)) = self.tabs.remove_by_id(tab_id) else {
            return;
        };
        if let Some(path) = path {
            self.sidebar.note_search_change(&self.workspace, &path);
        }
        self.auto_save.forget(tab_id);
        self.forget_tab_positions(tab_id);
        if was_active && next_idx.is_none_or(|next| !self.mount_available_tab(next)) {
            self.close_find_bar();
            self.editor.load_text("");
            self.last_edit_version = self.editor.buffer.version();
            self.view = AppView::Welcome;
            self.sync_editor_paths();
            self.watcher.watch(None);
            self.status_notice = None;
        }
        self.sync_session_snapshot();
    }

    /// Closes a batch of tabs, prompting for any dirty tab one by one while keeping
    /// the remaining tabs queued until resolved.
    pub(super) fn request_close_tabs(&mut self, mut tab_ids: Vec<u64>) {
        while let Some(&id) = tab_ids.first() {
            let Some(idx) = self.tabs.index_by_id(id) else {
                tab_ids.remove(0);
                continue;
            };
            self.finish_pending_saves_before_close(Some(id));
            if self.tabs.is_dirty(idx, &self.editor.buffer) {
                self.pending_action = Some(PendingAction::CloseTabs(tab_ids));
                self.mount_tab(idx);
                self.open_unsaved_dialog = true;
                return;
            }
            tab_ids.remove(0);
            self.close_tab_now(id);
        }
    }

    pub(super) fn switch_tab_by_id(&mut self, tab_id: u64) {
        if let Some(idx) = self.tabs.index_by_id(tab_id) {
            self.mount_tab(idx);
        }
    }

    pub(super) fn cycle_tab(&mut self, delta: isize) {
        if let Some(next) = self.tabs.next_cycle_index(delta) {
            self.mount_tab(next);
        }
    }

    /// 按启动偏好记录会话，默认启动方式无需收集路径。
    pub(super) fn sync_session_snapshot(&mut self) {
        if self.config.startup_behavior != StartupBehavior::RestoreSession {
            self.config.clear_session_snapshot();
            return;
        }
        let open_files = self.tabs.iter().filter_map(|tab| tab.session.file_path.clone());
        let active_file = self.active_file_path().cloned();
        self.config
            .update_session_snapshot(self.workspace.root.clone(), open_files, active_file);
    }

    /// A restored path can disappear before activation. Skip unreadable placeholders
    /// only when the previous document is already closed or no document is mounted.
    fn mount_available_tab(&mut self, mut index: usize) -> bool {
        while !self.tabs.is_empty() {
            index = index.min(self.tabs.len() - 1);
            if self.mount_tab(index) {
                return true;
            }
            let id = self.tabs.get(index).unwrap().id;
            self.tabs.remove_by_id(id);
            self.forget_tab_positions(id);
        }
        false
    }

    /// 恢复工作区和文稿，仅挂载活动标签，不改动最近文件记录。
    pub(super) fn restore_last_session(&mut self) {
        let workspace = self.config.last_workspace.clone();
        let open_files = self.config.last_open_files.clone();
        let active_file = self.config.last_active_file.clone();

        if let Some(dir) = workspace
            && dir.is_dir()
        {
            self.set_workspace_dir(dir);
            self.sidebar.tab = SidebarTab::Files;
        }

        let mut first_restored_parent: Option<PathBuf> = None;
        for path in open_files {
            #[cfg(windows)]
            if !crate::workspace::is_local_path(&path) {
                continue;
            }
            if !path.is_file() || self.tabs.index_by_path(&path).is_some() {
                continue;
            }
            if first_restored_parent.is_none() {
                first_restored_parent = path.parent().map(Path::to_path_buf);
            }
            self.tabs.restore_path(path);
        }

        if self.workspace.root.is_none()
            && let Some(parent) = first_restored_parent
        {
            self.set_workspace_dir(parent);
        }

        if !self.tabs.is_empty() {
            let target_idx = active_file
                .as_deref()
                .and_then(|p| self.tabs.index_by_path(p))
                .unwrap_or(self.tabs.len() - 1);
            self.mount_available_tab(target_idx);
            if let Some(active) = self.active_file_path().cloned() {
                self.workspace.reveal_path(&active);
            }
        }
        self.sync_session_snapshot();
        self.status_notice = None;
    }

    pub(super) fn reload_current_from_disk_now(&mut self) {
        let Some(path) = self.active_file_path().cloned() else {
            return;
        };
        let s = self.config.locale.strings();
        self.sidebar.note_disk_change(&self.workspace, &path);
        match read_document(&path) {
            Ok(disk_text) => {
                self.editor.reload_preserving_view(&disk_text);
                self.last_edit_version = self.editor.buffer.version();
                if let Some(sess) = self.active_session_mut() {
                    sess.accept_disk_text(&disk_text);
                }
                self.update_watch_target();
                self.find.invalidate_cache();
                self.refresh_find_matches(false);
                self.set_notice(s.notice_reloaded, NoticeKind::Success);
            }
            Err(err) => {
                self.set_notice(format!("{}{err}", s.err_reload_failed), NoticeKind::Error);
            }
        }
    }

    pub(super) fn set_workspace_dir(&mut self, dir: PathBuf) {
        #[cfg(windows)]
        if !self.allow_local_path(&dir) {
            return;
        }
        self.workspace.set_root(dir);
        self.sidebar.invalidate_search_cache();
        if let Some(active_path) = self.active_file_path().cloned() {
            self.workspace.reveal_path(&active_path);
        }
        self.sync_editor_paths();
    }

    /// Only for a new destination confirmed by the file picker or an explicit conflict override.
    pub(super) fn save_to_path(&mut self, path: PathBuf) -> bool {
        let s = self.config.locale.strings();
        let content = self.editor.buffer.text_for_save();
        let same_bound_path = self.tabs.active_file_path() == Some(&path);
        match atomic_write_file(&path, content.as_bytes()) {
            Ok(()) => {
                if !same_bound_path && let Some(old_path) = self.tabs.active_file_path() {
                    self.sidebar.note_search_change(&self.workspace, old_path);
                }
                self.sidebar.note_disk_change(&self.workspace, &path);
                self.editor.buffer.mark_saved();
                let stamp = self.watcher.watch(Some(&path));
                let is_new_in_ws = self.workspace.contains_and_missing(&path);
                if let Some(tab) = self.tabs.active_tab_mut() {
                    if same_bound_path {
                        tab.session.last_known_stamp = stamp;
                    } else {
                        tab.session.bind_file(path.clone(), stamp);
                    }
                    tab.session.accept_disk_text(&content);
                    tab.title_override = None;
                    tab.is_guide = false;
                    self.tabs.bump_revision();
                }
                // Deduplicate if Save As overwrote a file already open in another inactive tab.
                let dup_ids = self.tabs.inactive_duplicates_of(&path, &self.editor.buffer);
                for (dup_id, dup_dirty) in dup_ids {
                    if dup_dirty {
                        if let Some(i) = self.tabs.index_by_id(dup_id)
                            && let Some(t) = self.tabs.get_mut(i)
                        {
                            t.session.external_conflict = true;
                        }
                    } else {
                        self.close_tab_now(dup_id);
                    }
                }
                self.sync_editor_paths();
                if is_new_in_ws {
                    self.workspace.rescan();
                }
                self.config.record_recent_file(path);
                self.sync_session_snapshot();
                self.config.save();
                self.set_notice(s.notice_saved, NoticeKind::Success);
                true
            }
            Err(err) => {
                self.set_notice(format!("{}{err}", s.err_save_failed), NoticeKind::Error);
                false
            }
        }
    }

    pub(super) fn update_paths_after_rename(&mut self, old_path: &Path, new_path: &Path, is_dir: bool) {
        self.tabs.apply_rename(old_path, new_path, is_dir);
        if is_dir {
            let mut next_expanded = HashSet::new();
            for d in &self.workspace.expanded_dirs {
                if let Ok(rel) = d.strip_prefix(old_path) {
                    next_expanded.insert(new_path.join(rel));
                } else {
                    next_expanded.insert(d.clone());
                }
            }
            self.workspace.expanded_dirs = next_expanded;
            self.workspace.expansion_revision = self.workspace.expansion_revision.wrapping_add(1);
            self.config.rename_recent_prefix(old_path, new_path);
            self.sync_session_snapshot();
            self.config.save();
        } else {
            self.config.remove_recent_file(old_path);
            self.config.record_recent_file(new_path.to_path_buf());
            self.sync_session_snapshot();
            self.config.save();
        }
        self.sync_editor_paths();
        self.watcher.watch(self.active_file_path().map(PathBuf::as_path));
        self.workspace.rescan();
        self.workspace.reveal_path(new_path);
        self.sidebar.invalidate_search_cache();
    }

    pub(super) fn handle_path_deleted(&mut self, target: &Path) {
        let affected_ids: Vec<(u64, bool)> = self
            .tabs
            .iter()
            .enumerate()
            .filter_map(|(i, t)| {
                let p = t.session.file_path.as_deref()?;
                if p == target || p.starts_with(target) {
                    Some((t.id, self.tabs.is_dirty(i, &self.editor.buffer)))
                } else {
                    None
                }
            })
            .collect();

        for (id, dirty) in affected_ids {
            if dirty {
                if let Some(idx) = self.tabs.index_by_id(id)
                    && let Some(tab) = self.tabs.get_mut(idx)
                {
                    tab.session.reset_untitled();
                }
            } else {
                self.close_tab_now(id);
            }
        }
        self.config.remove_recent_under(target);
        self.sync_session_snapshot();
        self.config.save();
        self.sync_editor_paths();
        self.watcher.watch(self.active_file_path().map(PathBuf::as_path));
        self.workspace.rescan();
        self.sidebar.invalidate_search_cache();
    }

    pub(super) fn execute_pending_action(&mut self, action: PendingAction, ui: &mut Ui<'_>, discard_active: bool) {
        match action {
            PendingAction::Quit { mut discarded, install } => {
                self.finish_pending_saves_before_close(None);
                if discard_active && let Some(tab) = self.tabs.active_tab() {
                    discarded.push((tab.id, self.editor.buffer.version()));
                }
                if let Some(next_dirty) = self.tabs.first_dirty_index(&self.editor.buffer, &discarded) {
                    self.pending_action = Some(PendingAction::Quit { discarded, install });
                    self.mount_tab(next_dirty);
                    self.open_unsaved_dialog = true;
                } else {
                    if install {
                        let Some(staged) = self.prepared_update.take() else {
                            return;
                        };
                        let mut paths: Vec<_> = self
                            .workspace
                            .root
                            .iter()
                            .chain(self.tabs.iter().filter_map(|tab| tab.session.file_path.as_ref()))
                            .cloned()
                            .collect();
                        // 再次传入活动路径会切回已打开的标签，不会重复加载文件。
                        if let Some(active) = self.active_file_path()
                            && paths.last() != Some(active)
                        {
                            paths.push(active.clone());
                        }
                        self.restart.set(Some(Restart { staged, paths }));
                    }
                    self.sync_session_snapshot();
                    self.config.save();
                    ui.quit();
                }
            }
            PendingAction::CloseTabs(mut ids) => {
                if let Some(first_id) = ids.first().copied() {
                    if self.tabs.active_tab().is_none_or(|tab| tab.id != first_id) {
                        self.request_close_tabs(ids);
                        return;
                    }
                    ids.remove(0);
                    self.close_tab_now(first_id);
                }
                if !ids.is_empty() {
                    self.request_close_tabs(ids);
                }
            }
            PendingAction::ReloadFromDisk => self.reload_current_from_disk_now(),
            PendingAction::SaveConflict => {}
        }
    }

    pub(super) fn trigger_save(&mut self, ui: &mut Ui<'_>) -> bool {
        if self.active_file_path().is_some() {
            self.save_bound_document()
        } else {
            self.trigger_save_as(ui);
            false
        }
    }

    pub(super) fn trigger_save_as(&mut self, ui: &mut Ui<'_>) {
        self.save_dialog_tab = self.tabs.active_tab().map(|t| t.id);
        let name = self.active_doc_label();
        #[cfg(windows)]
        let name = if self.active_file_path().is_none() && Path::new(&name).extension().is_none() {
            format!("{name}.md")
        } else {
            name
        };
        let mut dialog = FileDialog::save_file()
            .title(self.config.locale.strings().dlg_save_file)
            .file_name(name)
            .filter("Markdown", &["md", "markdown"]);
        if let Some(dir) = &self.workspace.root {
            dialog = dialog.directory(dir);
        }
        ui.show_file_dialog("save_file", dialog);
    }

    pub(super) fn resolve_save_dialog(&mut self, ui: &mut Ui<'_>, path: Option<PathBuf>) {
        let target = self.save_dialog_tab.take();
        let Some(path) = path.filter(|_| target.is_some() && target == self.tabs.active_tab().map(|t| t.id))
        else {
            self.pending_action = None;
            return;
        };
        #[cfg(windows)]
        if !self.allow_local_path(&path) {
            self.pending_action = None;
            return;
        }
        let same_file = self
            .active_session()
            .is_some_and(|session| session.matches_path(&path, std::fs::canonicalize(&path).ok().as_deref()));
        if same_file {
            if self.save_bound_document() {
                self.resume_after_save(ui);
            }
        } else if self.save_to_path(path) {
            self.resume_after_save(ui);
        } else {
            self.pending_action = None;
        }
    }

    fn resume_after_save(&mut self, ui: &mut Ui<'_>) {
        if let Some(action) = self.pending_action.take() {
            self.execute_pending_action(action, ui, false);
        }
    }

    pub(super) fn resolve_document_decisions(
        &mut self,
        ui: &mut Ui<'_>,
        unsaved: UnsavedDecision,
        conflict: ConflictDecision,
    ) {
        match unsaved {
            UnsavedDecision::Cancel => self.pending_action = None,
            UnsavedDecision::Discard => {
                if let Some(action) = self.pending_action.take() {
                    self.execute_pending_action(action, ui, true);
                }
            }
            UnsavedDecision::Save => {
                if self.trigger_save(ui) {
                    self.resume_after_save(ui);
                }
            }
            UnsavedDecision::None => {}
        }
        match conflict {
            ConflictDecision::Cancel => self.pending_action = None,
            ConflictDecision::Reload => {
                self.pending_action = None;
                self.reload_current_from_disk_now();
            }
            ConflictDecision::SaveAs => self.trigger_save_as(ui),
            ConflictDecision::Overwrite => {
                if self
                    .active_file_path()
                    .cloned()
                    .is_some_and(|path| self.save_to_path(path))
                {
                    self.resume_after_save(ui);
                } else {
                    self.pending_action = None;
                }
            }
            ConflictDecision::None => {}
        }
    }
}
