//! 手动、离开标签和定时保存共用磁盘基线与两阶段写入。后台只准备临时文件。

use std::collections::VecDeque;
use std::io;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use cpui::Ui;
use sha2::{Digest, Sha256};

use super::{PendingAction, VellirApp};
use crate::buffer::format_save_text;
use crate::ui::NoticeKind;
use crate::workspace::{
    FileStamp, PreparedWrite, REPLACE_DELAY, REPLACE_RETRIES, prepare_atomic_write, read_document,
    read_file_stamp, replace_sync,
};

#[derive(Default)]
pub(super) struct SaveQueue {
    pub(super) deadlines: VecDeque<(u64, Instant)>,
    queued: VecDeque<SaveRequest>,
    running: Option<RunningSave>,
    retry: Option<(Instant, SaveResult)>,
}

struct RunningSave {
    tab_id: u64,
    // A cancelled worker may finish preparing its temp file, but cannot commit it.
    origin: Option<SaveOrigin>,
    receiver: Receiver<SaveResult>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SaveOrigin {
    Timer,
    Switch,
    Manual(u64),
    Confirmed,
}

struct SaveRequest {
    tab_id: u64,
    doc_id: u64,
    version: u64,
    /// 手动保存写入用户按键时的快照，后续输入仍为未保存。
    origin: SaveOrigin,
    saved_id: u64,
    path: PathBuf,
    stamp: Option<FileStamp>,
    digest: [u8; 32],
    text: ropey::Rope,
    crlf: bool,
}

struct SaveResult {
    request: SaveRequest,
    outcome: io::Result<Option<PreparedSave>>,
    retries: u8,
}

struct PreparedSave {
    write: PreparedWrite,
    digest: [u8; 32],
    observed: FileStamp,
}

impl SaveQueue {
    pub(super) fn forget(&mut self, id: u64) {
        self.deadlines.retain(|(tab, _)| *tab != id);
        self.queued.retain(|r| r.tab_id != id);
        if self
            .retry
            .as_ref()
            .is_some_and(|(_, result)| result.request.tab_id == id)
        {
            self.retry = None;
        }
    }

    fn cancel_tab(&mut self, id: u64) {
        self.forget(id);
        if let Some(worker) = &mut self.running && worker.tab_id == id {
            worker.origin = None;
        }
    }

    fn defer(&mut self, id: u64) {
        self.deadlines.retain(|(tab, _)| *tab != id);
        self.deadlines.push_back((id, Instant::now() + Duration::from_millis(1800)));
    }

    pub(super) fn disable_timer(&mut self) {
        self.deadlines.clear();
    }
}

enum Commit {
    Saved([u8; 32]),
    Retry(PreparedSave),
    Conflict,
}

impl SaveRequest {
    fn commit(&self, prepared: Option<PreparedSave>, conflict: bool, retries: u8, closing: bool) -> io::Result<Commit> {
        let Some(mut prepared) = prepared else {
            return Ok(Commit::Conflict);
        };
        // Revalidate even after a short lock: a different writer could have won.
        let mut attempt = || {
            if conflict || !prepared.write.targets(&self.path)
                || read_file_stamp(&self.path) != Some(prepared.observed)
            {
                return Ok(Commit::Conflict);
            }
            prepared.write.try_commit()?;
            Ok(Commit::Saved(prepared.digest))
        };
        let remaining = REPLACE_RETRIES.saturating_sub(retries);
        if closing || self.origin == SaveOrigin::Confirmed {
            return replace_sync(remaining, attempt);
        }
        match attempt() {
            Err(err) if remaining != 0 && err.kind() == io::ErrorKind::PermissionDenied => {
                Ok(Commit::Retry(prepared))
            }
            result => result,
        }
    }

    fn matches(&self, tab: &crate::session::TabSession, mounted: &crate::buffer::DocumentBuffer) -> bool {
        tab.session.file_path.as_ref() == Some(&self.path)
            && tab.session.disk_digest == Some(self.digest)
            && tab.buffer(Some(mounted)).is_some_and(|buffer| {
                buffer.doc_id() == self.doc_id
                    && buffer.saved_content_id() == self.saved_id
                    && match self.origin {
                        // Undo can return to the old disk baseline before this write commits.
                        // The explicit save still targets the snapshot the user selected.
                        SaveOrigin::Manual(point) => point != buffer.saved_content_id(),
                        _ => buffer.is_dirty() && buffer.version() == self.version,
                    }
            })
    }

    /// 先同步临时文件，再检查磁盘原文。时间戳和长度相同也可能有外部修改。
    fn prepare(self) -> SaveResult {
        let outcome = (|| {
            let Some(stamp) = self.stamp else { return Ok(None) };
            let text = format_save_text(&self.text, self.crlf);
            let write = prepare_atomic_write(&self.path, text.as_bytes())?;
            let digest = Sha256::digest(text.as_bytes()).into();
            drop(text);
            let Some(observed) = read_file_stamp(&self.path) else { return Ok(None) };
            if observed.basic != stamp.basic {
                return Ok(None);
            }
            let disk = read_document(&self.path)?;
            if Sha256::digest(disk.as_bytes()).as_slice() != self.digest {
                return Ok(None);
            }
            Ok(Some(PreparedSave {
                write,
                digest,
                observed,
            }))
        })();
        SaveResult {
            request: self,
            outcome,
            retries: 0,
        }
    }
}

impl VellirApp {
    /// 只更新当前标签的截止时间，切换到其他文稿不影响已经排队的保存。
    pub(super) fn schedule_auto_save(&mut self) {
        let Some(tab) = self.tabs.active_tab() else {
            return;
        };
        if self.editor.buffer.is_dirty() && tab.session.file_path.is_some() && !tab.session.external_conflict {
            self.auto_save.defer(tab.id);
        } else {
            self.auto_save.deadlines.retain(|(id, _)| *id != tab.id);
        }
    }

    /// 从挂载中或已暂存的文稿取得共享快照。
    fn save_request(&self, index: usize) -> Option<SaveRequest> {
        let tab = self.tabs.get(index)?;
        let buffer = tab.buffer(Some(&self.editor.buffer))?;
        if !buffer.is_dirty() || tab.session.external_conflict {
            return None;
        }
        let (text, crlf) = buffer.save_snapshot();
        Some(SaveRequest {
            tab_id: tab.id,
            doc_id: buffer.doc_id(),
            version: buffer.version(),
            origin: SaveOrigin::Confirmed,
            saved_id: buffer.saved_content_id(),
            path: tab.session.file_path.clone()?,
            stamp: tab.session.last_known_stamp,
            digest: tab.session.disk_digest?,
            text,
            crlf,
        })
    }

    pub(super) fn queue_switch_save(&mut self, index: usize) {
        let Some(mut request) = self.save_request(index) else {
            return;
        };
        self.auto_save.deadlines.retain(|(id, _)| *id != request.tab_id);
        self.auto_save
            .queued
            .retain(|r| r.tab_id != request.tab_id || r.origin != SaveOrigin::Switch);
        request.origin = SaveOrigin::Switch;
        self.auto_save.queued.push_back(request);
    }

    fn report_save_conflict(&mut self) {
        if let Some(tab) = self.tabs.active_tab() {
            self.auto_save.cancel_tab(tab.id);
        }
        self.pending_action.get_or_insert(PendingAction::SaveConflict);
        self.open_conflict_dialog = true;
        self.set_notice(self.config.locale.strings().notice_changed_on_disk, NoticeKind::Warning);
    }

    /// 普通保存可以异步完成。关闭或退出确认必须在继续前确认当前版本已提交。
    pub(super) fn save_bound_document(&mut self) -> bool {
        let Some(index) = self.tabs.active_index() else {
            return false;
        };
        let Some(session) = self.active_session() else {
            return false;
        };
        if session.external_conflict || session.disk_digest.is_none() {
            self.report_save_conflict();
            return false;
        }
        if !self.editor.buffer.is_dirty() {
            // Save → undo → save again explicitly selects the original baseline.
            let id = self.tabs.get(index).unwrap().id;
            self.auto_save.cancel_tab(id);
            return true;
        }
        let Some(mut request) = self.save_request(index) else {
            return false;
        };
        self.auto_save.forget(request.tab_id);
        if self.pending_action.is_some() {
            let ok = self.finish_auto_save(request.prepare());
            if !ok {
                if self.active_session().is_some_and(|s| s.external_conflict) {
                    self.report_save_conflict();
                } else {
                    self.pending_action = None;
                }
            }
            return ok;
        }
        request.origin = SaveOrigin::Manual(self.editor.buffer.save_point());
        self.auto_save.queued.push_front(request);
        false
    }

    // Finish saves the user already requested before checking for unsaved edits.
    // Timer saves and unrelated tabs keep their normal scheduling.
    pub(super) fn finish_pending_saves_before_close(&mut self, target: Option<u64>) {
        let switch = self.config.committed_save_on_tab_switch();
        let selected = |id, origin| {
            target.is_none_or(|tab| tab == id)
                && (matches!(origin, SaveOrigin::Manual(_)) || (switch && origin == SaveOrigin::Switch))
        };
        let pending = |r: &SaveRequest| selected(r.tab_id, r.origin);
        let queue = &mut self.auto_save;
        let prepared = if queue.running.as_ref().is_some_and(|w| w.origin.is_some_and(|o| selected(w.tab_id, o))) {
            queue.running.take().unwrap().receiver.recv().ok()
        } else if queue.retry.as_ref().is_some_and(|(_, r)| pending(&r.request)) {
            queue.retry.take().map(|(when, result)| {
                // Honour the backoff already scheduled for this Windows retry.
                if cfg!(windows) {
                    std::thread::sleep(when.saturating_duration_since(Instant::now()));
                }
                result
            })
        } else {
            None
        };
        if let Some(result) = prepared {
            self.finish_save(result, true);
        }
        while let Some(index) = self.auto_save.queued.iter().position(pending) {
            let request = self.auto_save.queued.remove(index).unwrap();
            if let Some(i) = self.tabs.index_by_id(request.tab_id)
                && request.matches(self.tabs.get(i).unwrap(), &self.editor.buffer)
            {
                self.finish_save(request.prepare(), true);
            }
        }
    }

    /// 退出应用时，等待当前文稿写入完成。
    pub(super) fn auto_save_active_if_eligible(&mut self) -> bool {
        let Some(request) = self.tabs.active_index().and_then(|index| self.save_request(index)) else {
            return false;
        };
        self.auto_save.deadlines.retain(|(id, _)| *id != request.tab_id);
        self.finish_auto_save(request.prepare())
    }

    /// 每次只启动一个后台任务。保存确认和另存为期间暂停提交。
    pub(super) fn poll_auto_save(&mut self, ui: &mut Ui<'_>) {
        if self.pending_action.is_some() || self.save_dialog_tab.is_some() {
            return;
        }
        if let Some((when, result)) = self.auto_save.retry.take() {
            if when > Instant::now() {
                ui.request_repaint_after(when.saturating_duration_since(Instant::now()));
                self.auto_save.retry = Some((when, result));
                return;
            }
            self.finish_auto_save(result);
            ui.request_repaint();
        }
        if let Some(worker) = &self.auto_save.running {
            let result = worker.receiver.try_recv();
            if matches!(result, Err(TryRecvError::Empty)) {
                return;
            }
            let superseded = worker.origin.is_none();
            self.auto_save.running = None;
            match result {
                _ if superseded => {}
                Ok(result) => {
                    self.finish_auto_save(result);
                }
                Err(_) => self.set_notice(self.config.locale.strings().err_save_failed, NoticeKind::Error),
            }
            ui.request_repaint();
        }
        if self.pending_action.is_some() || self.auto_save.retry.is_some() {
            return;
        }
        loop {
            let request = if let Some(req) = self.auto_save.queued.pop_front() {
                let Some(idx) = self.tabs.index_by_id(req.tab_id) else {
                    continue;
                };
                let tab = self.tabs.get(idx).unwrap();
                if req.origin == SaveOrigin::Switch && !self.config.committed_save_on_tab_switch() {
                    continue;
                }
                if tab.session.external_conflict
                    && matches!(req.origin, SaveOrigin::Manual(_))
                    && self.tabs.active_index() == Some(idx)
                {
                    self.report_save_conflict();
                    return;
                }
                if !req.matches(tab, &self.editor.buffer) {
                    continue;
                }
                req
            } else {
                let Some(&(id, deadline)) = self.auto_save.deadlines.front() else {
                    return;
                };
                let delay = deadline.saturating_duration_since(Instant::now());
                if !delay.is_zero() {
                    ui.request_repaint_after(delay);
                    return;
                }
                self.auto_save.deadlines.pop_front();
                if !self.config.committed_auto_save() {
                    continue;
                }
                let Some(mut req) = self.tabs.index_by_id(id).and_then(|index| self.save_request(index)) else {
                    continue;
                };
                req.origin = SaveOrigin::Timer;
                req
            };
            let (tab_id, origin) = (request.tab_id, request.origin);
            let (tx, rx) = mpsc::channel();
            let waker = ui.waker();
            let worker = std::thread::Builder::new()
                .name("vellir-autosave".into())
                .spawn(move || {
                    let _ = tx.send(request.prepare());
                    waker.wake();
                });
            match worker {
                Ok(_) => {
                    self.auto_save.running = Some(RunningSave {
                        tab_id,
                        origin: Some(origin),
                        receiver: rx,
                    });
                    return;
                }
                Err(err) => self.set_notice(
                    format!("{}{err}", self.config.locale.strings().err_save_failed),
                    NoticeKind::Error,
                ),
            }
        }
    }

    /// 丢弃已关闭、已另存或继续编辑的旧快照，成功替换后只更新对应标签。
    fn finish_auto_save(&mut self, result: SaveResult) -> bool {
        self.finish_save(result, false)
    }

    fn finish_save(&mut self, result: SaveResult, closing: bool) -> bool {
        let SaveResult {
            request,
            outcome,
            retries,
        } = result;
        if (request.origin == SaveOrigin::Timer && !self.config.committed_auto_save())
            || (request.origin == SaveOrigin::Switch && !self.config.committed_save_on_tab_switch())
        {
            return false;
        }
        let Some(index) = self.tabs.index_by_id(request.tab_id) else {
            return false;
        };
        let active = self.tabs.active_index() == Some(index);
        let tab = self.tabs.get_mut(index).unwrap();
        if !request.matches(tab, &self.editor.buffer) {
            return false;
        }
        let manual = matches!(request.origin, SaveOrigin::Manual(_));
        let s = self.config.locale.strings();
        let committed = outcome.and_then(|prepared| {
            request.commit(prepared, tab.session.external_conflict, retries, closing)
        });
        match committed {
            Ok(Commit::Retry(prepared)) => {
                self.auto_save.retry = Some((
                    Instant::now() + REPLACE_DELAY,
                    SaveResult {
                        request,
                        outcome: Ok(Some(prepared)),
                        retries: retries + 1,
                    },
                ));
                false
            }
            Ok(Commit::Saved(digest)) => {
                let buffer = tab.buffer_mut(&mut self.editor.buffer).unwrap();
                // An undo to the previous baseline looked clean when edit and switch
                // handlers ran. Committing the earlier snapshot makes it dirty again.
                let reverted = manual && !buffer.is_dirty();
                if let SaveOrigin::Manual(point) = request.origin {
                    buffer.mark_snapshot_saved(point);
                } else {
                    buffer.mark_saved();
                }
                let notify = active && manual && !buffer.is_dirty();
                let saved_id = buffer.saved_content_id();
                let session = &mut tab.session;
                session.disk_digest = Some(digest);
                session.last_known_stamp = if active {
                    self.watcher.watch(Some(&request.path))
                } else {
                    read_file_stamp(&request.path)
                };
                // Rebase only onto a successful commit of our own. Reload and
                // Save As invalidate requests, even if the file text is identical.
                for queued in &mut self.auto_save.queued {
                    if queued.tab_id == request.tab_id
                        && queued.doc_id == request.doc_id
                        && queued.saved_id == request.saved_id
                        && queued.path == request.path
                    {
                        queued.saved_id = saved_id;
                        queued.digest = digest;
                        queued.stamp = session.last_known_stamp;
                    }
                }
                self.sidebar.note_disk_change(&self.workspace, &request.path);
                if reverted && !closing {
                    if !active && self.config.committed_save_on_tab_switch() {
                        self.queue_switch_save(index);
                    } else if self.config.committed_auto_save() {
                        self.auto_save.defer(request.tab_id);
                    }
                }
                if notify {
                    self.set_notice(s.notice_saved, NoticeKind::Success);
                }
                true
            }
            Ok(Commit::Conflict) => {
                tab.session.external_conflict = true;
                if active && manual && !closing {
                    self.report_save_conflict();
                } else {
                    self.auto_save.cancel_tab(request.tab_id);
                    self.set_notice(s.notice_changed_on_disk, NoticeKind::Warning);
                }
                false
            }
            Err(err) => {
                self.set_notice(format!("{}{err}", s.err_save_failed), NoticeKind::Error);
                false
            }
        }
    }
}

/// 后台完成后再输入的文字不能被旧快照标记为已保存。
#[test]
fn stale_prepared_write_is_discarded() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("file.md");
    std::fs::write(&path, "note").unwrap();
    let mut app = VellirApp::with_config_and_path(Default::default(), Default::default(), Some(path.clone()));
    app.editor.buffer.insert_text("first ");
    let result = app.save_request(0).unwrap().prepare();
    app.editor.buffer.insert_text("second ");
    assert!(!app.finish_auto_save(result));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "note");
    assert!(app.editor.buffer.is_dirty());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    assert!(app.auto_save_active_if_eligible());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "first second note");
}

#[cfg(test)]
fn edited_file() -> (tempfile::TempDir, PathBuf, VellirApp) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("file.md");
    std::fs::write(&path, "old").unwrap();
    let mut app = VellirApp::with_config_and_path(Default::default(), Default::default(), Some(path.clone()));
    app.editor.buffer.insert_text("one ");
    (dir, path, app)
}

#[test]
fn manual_snapshot_preserves_follow_up_edits_and_undo() {
    let (_dir, path, mut app) = edited_file();
    app.save_bound_document();
    let first = app.auto_save.queued.pop_front().unwrap().prepare();
    app.editor.buffer.insert_text("two ");
    assert!(app.finish_auto_save(first));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "one old");
    assert!(app.editor.buffer.is_dirty());
    assert!(app.editor.buffer.undo());
    assert_eq!(app.editor.buffer.text(), "one old");
    assert!(!app.editor.buffer.is_dirty());
}

#[test]
fn manual_queue_rebases_only_after_own_commit() {
    let (_dir, path, mut app) = edited_file();
    app.save_bound_document();
    let first = app.auto_save.queued.pop_front().unwrap().prepare();
    app.editor.buffer.insert_text("two ");
    app.save_bound_document();
    assert!(app.finish_auto_save(first));
    let second = app.auto_save.queued.pop_front().unwrap().prepare();
    assert!(app.finish_auto_save(second));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "one two old");
    app.editor.buffer.insert_text("three ");
    app.save_bound_document();
    let stale = app.auto_save.queued.pop_front().unwrap().prepare();
    app.reload_current_from_disk_now();
    app.editor.buffer.insert_text("four ");
    assert!(!app.finish_auto_save(stale));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "one two old");
    assert!(app.editor.buffer.is_dirty());
}

#[test]
fn external_replacement_during_handoff_preserves_both_versions() {
    let (dir, path, mut app) = edited_file();
    app.save_bound_document();
    let result = app.auto_save.queued.pop_front().unwrap().prepare();
    let stamp = result.request.stamp.unwrap();
    let other = dir.path().join("other.md");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
    loop {
        std::fs::write(&other, "new").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&other)
            .unwrap()
            .set_modified(stamp.basic.0)
            .unwrap();
        std::fs::rename(&other, &path).unwrap();
        let next = read_file_stamp(&path).unwrap();
        assert_eq!(next.basic, stamp.basic);
        if next != stamp {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "native file stamp did not advance");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(!app.finish_auto_save(result));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "new");
    assert!(app.editor.buffer.is_dirty());
    assert!(app.open_conflict_dialog);
}

#[test]
fn disabled_save_or_rebound_document_rejects_inflight_snapshot() {
    let (dir, path, mut app) = edited_file();
    for origin in [SaveOrigin::Timer, SaveOrigin::Switch] {
        let mut request = app.save_request(0).unwrap();
        request.origin = origin;
        assert!(!app.finish_auto_save(request.prepare()));
    }
    app.save_bound_document();
    let result = app.auto_save.queued.pop_front().unwrap().prepare();
    let dest = dir.path().join("renamed.md");
    std::fs::rename(&path, &dest).unwrap();
    app.update_paths_after_rename(&path, &dest, false);
    assert!(!app.finish_auto_save(result));
    assert!(app.editor.buffer.is_dirty());
    assert_eq!(std::fs::read_to_string(dest).unwrap(), "old");
    assert!(app.auto_save.deadlines.is_empty());
}

#[test]
fn close_immediately_after_manual_save_finishes_only_that_snapshot() {
    let (_dir, path, mut app) = edited_file();
    let id = app.tabs.get(0).unwrap().id;
    app.save_bound_document();
    app.editor.buffer.insert_text("new ");
    app.request_close_tabs(vec![id]);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "one old");
    assert!(app.open_unsaved_dialog);
    assert!(app.editor.buffer.is_dirty());
    app.pending_action = None;
    app.open_unsaved_dialog = false;
    app.save_bound_document();
    app.request_close_tabs(vec![id]);
    assert!(app.tabs.is_empty());
    assert!(!app.open_unsaved_dialog);
    assert_eq!(std::fs::read_to_string(path).unwrap(), "one new old");
}

#[test]
fn explicit_save_then_undo_is_independent_of_worker_timing() {
    for finish_first in [true, false] {
        let (_dir, path, mut app) = edited_file();
        app.save_bound_document();
        let mut request = app.auto_save.queued.pop_front();
        if finish_first {
            assert!(app.finish_auto_save(request.take().unwrap().prepare()));
        }
        assert!(app.editor.buffer.undo());
        if let Some(request) = request {
            assert!(app.finish_auto_save(request.prepare()));
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "one old");
        assert_eq!(app.editor.buffer.text(), "old");
        assert!(app.editor.buffer.is_dirty());
        assert!(app.editor.buffer.redo());
        assert!(!app.editor.buffer.is_dirty());
    }
}

#[test]
fn saving_reverted_text_supersedes_an_older_manual_save() {
    for running in [false, true] {
        let (_dir, path, mut app) = edited_file();
        app.save_bound_document();
        if running {
            let (tx, receiver) = mpsc::channel();
            let request = app.auto_save.queued.pop_front().unwrap();
            let (tab_id, origin) = (request.tab_id, Some(request.origin));
            assert!(tx.send(request.prepare()).is_ok());
            app.auto_save.running = Some(RunningSave { tab_id, origin, receiver });
        }
        assert!(app.editor.buffer.undo());
        assert!(app.save_bound_document());
        let mut ctx = cpui::Context::new(cpui::Theme::light());
        let mut screen = cpui::Offscreen::new(720., 480., 1.).unwrap();
        ctx.frame(&mut screen, &mut app);
        app.finish_pending_saves_before_close(None);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "old");
        assert!(!app.editor.buffer.is_dirty());
    }
}

#[test]
fn undo_before_save_completion_respects_automatic_save_preferences() {
    for (timer, switch, leave) in [(false, false, false), (true, false, false), (true, false, true), (false, true, true)] {
        let (_dir, path, mut app) = edited_file();
        app.config.auto_save = timer;
        app.config.save_on_tab_switch = switch;
        let id = app.tabs.get(0).unwrap().id;
        app.save_bound_document();
        let prepared = app.auto_save.queued.pop_front().unwrap().prepare();
        assert!(app.editor.buffer.undo());
        app.sync_document_edits();
        if leave { app.new_document_now(); }
        assert!(app.auto_save.deadlines.is_empty());
        assert!(app.finish_auto_save(prepared));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "one old");
        assert_eq!(app.auto_save.deadlines.front().map(|d| d.0), timer.then_some(id));
        assert_eq!(app.auto_save.queued.len(), usize::from(switch));
        if switch {
            let save = app.auto_save.queued.pop_front().unwrap();
            assert!(app.finish_auto_save(save.prepare()));
            assert_eq!(std::fs::read_to_string(&path).unwrap(), "old");
        }
    }
}

#[test]
fn switch_save_finishes_before_tab_close_and_quit() {
    use cpui::App;
    for quit in [false, true] {
        for auto_save in [false, true] {
            for stage in ["queued", "running", "retry"] {
                let (dir, path, mut app) = edited_file();
                app.config.save_on_tab_switch = true;
                app.config.auto_save = auto_save;
                app.silent_update_checked = true;
                let id = app.tabs.active_tab().unwrap().id;
                let second = dir.path().join("second.md");
                std::fs::write(&second, "second").unwrap();
                assert!(app.open_file_path(second));
                assert!(app.auto_save.queued.front().is_some_and(|r| r.origin == SaveOrigin::Switch));
                if stage == "running" {
                    let mut ctx = cpui::Context::new(cpui::Theme::light());
                    let mut screen = cpui::Offscreen::new(720., 480., 1.).unwrap();
                    ctx.frame(&mut screen, &mut app);
                    assert!(app.auto_save.running.is_some());
                } else if stage == "retry" {
                    let mut result = app.auto_save.queued.pop_front().unwrap().prepare();
                    result.retries = 1;
                    app.auto_save.retry = Some((Instant::now() + REPLACE_DELAY, result));
                }
                if quit {
                    assert!(app.close_requested(cpui::Window::MAIN), "{stage} auto={auto_save}");
                } else {
                    app.request_close_tabs(vec![id]);
                    assert!(app.tabs.index_by_id(id).is_none(), "{stage} auto={auto_save}");
                }
                assert_eq!(std::fs::read_to_string(path).unwrap(), "one old");
                assert!(app.pending_action.is_none() && !app.open_unsaved_dialog);
                assert!(app.auto_save.queued.is_empty() && app.auto_save.retry.is_none() && app.auto_save.running.is_none());
            }
        }
    }
}

#[test]
fn cancelling_save_conflict_does_not_replay_queued_save() {
    let (_dir, path, mut app) = edited_file();
    app.silent_update_checked = true;
    app.save_bound_document();
    let first = app.auto_save.queued.pop_front().unwrap().prepare();
    app.editor.buffer.insert_text("two ");
    app.save_bound_document();
    assert_eq!(app.auto_save.queued.len(), 1);
    std::fs::write(&path, "external").unwrap();
    assert!(!app.finish_auto_save(first));
    let mut ctx = cpui::Context::new(cpui::Theme::light());
    let mut screen = cpui::Offscreen::new(720., 480., 1.).unwrap();
    for _ in 0..2 { ctx.frame(&mut screen, &mut app); }
    let cancel = app.config.locale.strings().btn_cancel;
    let rect = ctx.accessibility().nodes.iter()
        .find(|(_, node)| node.label() == Some(cancel))
        .and_then(|(_, node)| node.bounds()).unwrap();
    ctx.input.pointer = Some(((rect.x0 + rect.x1) as f32 / 2., (rect.y0 + rect.y1) as f32 / 2.));
    ctx.input.pressed = true;
    ctx.input.down = true;
    ctx.frame(&mut screen, &mut app);
    ctx.input.down = false;
    ctx.input.released = true;
    ctx.frame(&mut screen, &mut app);
    assert!(app.pending_action.is_none());
    for _ in 0..10 { ctx.frame(&mut screen, &mut app); }
    assert!(app.pending_action.is_none());
    assert!(!ctx.accessibility().nodes.iter().any(|(_, node)| node.label() == Some(cancel)));
    assert_eq!(app.editor.buffer.text(), "one two old");
    assert_eq!(std::fs::read_to_string(path).unwrap(), "external");
    assert!(app.active_session().unwrap().external_conflict);
    app.save_bound_document();
    assert!(app.open_conflict_dialog);
}

#[test]
fn switch_close_respects_conflicts_new_edits_and_disabled_saves() {
    for condition in ["external", "edited", "disabled"] {
        let (_dir, path, mut app) = edited_file();
        app.config.save_on_tab_switch = true;
        let id = app.tabs.active_tab().unwrap().id;
        app.new_document_now();
        match condition {
            "external" => std::fs::write(&path, "external").unwrap(),
            "edited" => {
                app.mount_tab(0);
                app.editor.buffer.insert_text("two ");
            }
            _ => app.config.save_on_tab_switch = false,
        }
        app.request_close_tabs(vec![id]);
        assert!(app.open_unsaved_dialog && app.editor.buffer.is_dirty());
        assert_eq!(app.active_session().unwrap().external_conflict, condition == "external");
        assert_eq!(app.editor.buffer.text(), if condition == "edited" { "one two old" } else { "one old" });
        assert_eq!(std::fs::read_to_string(path).unwrap(), if condition == "external" { "external" } else { "old" });
    }
}
