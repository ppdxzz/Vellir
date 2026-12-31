//! 标签页独立计时，后台只准备临时文件，最终替换由界面线程确认文稿版本后执行。

use std::collections::VecDeque;
use std::io;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use cpui::Ui;
use sha2::{Digest, Sha256};

use super::VellirApp;
use crate::buffer::format_save_text;
use crate::ui::NoticeKind;
use crate::workspace::{FileStamp, PreparedWrite, prepare_atomic_write, read_document, read_file_stamp};

#[derive(Default)]
pub(super) struct AutoSave {
    pub(super) deadlines: VecDeque<(u64, Instant)>,
    running: Option<Receiver<SaveResult>>,
}

struct SaveRequest {
    tab_id: u64,
    doc_id: u64,
    version: u64,
    path: PathBuf,
    stamp: Option<FileStamp>,
    digest: [u8; 32],
    text: ropey::Rope,
    crlf: bool,
}

struct SaveResult {
    request: SaveRequest,
    outcome: io::Result<Option<(PreparedWrite, [u8; 32])>>,
}

impl SaveRequest {
    /// 先同步临时文件，再检查磁盘原文。时间戳和长度相同也可能有外部修改。
    fn prepare(self) -> SaveResult {
        let outcome = (|| {
            if read_file_stamp(&self.path) != self.stamp {
                return Ok(None);
            }
            let text = format_save_text(&self.text, self.crlf);
            let write = prepare_atomic_write(&self.path, text.as_bytes())?;
            let digest = Sha256::digest(text.as_bytes()).into();
            drop(text);
            let disk = read_document(&self.path)?;
            if Sha256::digest(disk.as_bytes()).as_slice() != self.digest {
                return Ok(None);
            }
            Ok(Some((write, digest)))
        })();
        SaveResult { request: self, outcome }
    }
}

impl VellirApp {
    /// 只更新当前标签的截止时间，切换到其他文稿不影响已经排队的保存。
    pub(super) fn schedule_auto_save(&mut self) {
        let Some(tab) = self.tabs.active_tab() else {
            return;
        };
        self.auto_save.deadlines.retain(|(id, _)| *id != tab.id);
        if self.editor.buffer.is_dirty() && tab.session.file_path.is_some() && !tab.session.external_conflict {
            self.auto_save.deadlines.push_back((tab.id, Instant::now() + Duration::from_millis(1800)));
        }
    }

    /// 从挂载中或已暂存的文稿取得共享快照。
    fn save_request(&self, index: usize) -> Option<SaveRequest> {
        let tab = self.tabs.get(index)?;
        let buffer = tab.stashed_buffer.as_ref().unwrap_or(&self.editor.buffer);
        if !buffer.is_dirty() || tab.session.external_conflict {
            return None;
        }
        let (text, crlf) = buffer.save_snapshot();
        Some(SaveRequest {
            tab_id: tab.id,
            doc_id: buffer.doc_id(),
            version: buffer.version(),
            path: tab.session.file_path.clone()?,
            stamp: tab.session.last_known_stamp,
            digest: tab.session.disk_digest?,
            text,
            crlf,
        })
    }

    /// 仅显式开启离开时保存或退出应用时，等待当前文稿写入完成。
    pub(super) fn auto_save_active_if_eligible(&mut self) -> bool {
        let Some(request) = self.tabs.active_index().and_then(|index| self.save_request(index)) else {
            return false;
        };
        self.auto_save.deadlines.retain(|(id, _)| *id != request.tab_id);
        self.finish_auto_save(request.prepare())
    }

    /// 每次只启动一个后台任务。保存确认和另存为期间暂停提交。
    pub(super) fn poll_auto_save(&mut self, ui: &mut Ui<'_>) {
        if !self.config.auto_save || self.pending_action.is_some() || self.save_dialog_tab.is_some() {
            return;
        }
        if let Some(rx) = &self.auto_save.running {
            let result = rx.try_recv();
            if matches!(result, Err(TryRecvError::Empty)) {
                return;
            }
            self.auto_save.running = None;
            match result {
                Ok(result) => {
                    self.finish_auto_save(result);
                }
                Err(_) => self.set_notice(self.config.locale.strings().err_save_failed, NoticeKind::Error),
            }
            ui.request_repaint();
        }
        while let Some(&(id, deadline)) = self.auto_save.deadlines.front() {
            let delay = deadline.saturating_duration_since(Instant::now());
            if !delay.is_zero() {
                ui.request_repaint_after(delay);
                return;
            }
            self.auto_save.deadlines.pop_front();
            let Some(request) = self.tabs.index_by_id(id).and_then(|index| self.save_request(index)) else {
                continue;
            };
            let (tx, rx) = mpsc::channel();
            let waker = ui.waker();
            let worker = std::thread::Builder::new().name("vellir-autosave".into()).spawn(move || {
                let _ = tx.send(request.prepare());
                waker.wake();
            });
            match worker {
                Ok(_) => {
                    self.auto_save.running = Some(rx);
                    return;
                }
                Err(err) => self.set_notice(format!("{}{err}", self.config.locale.strings().err_save_failed), NoticeKind::Error),
            }
        }
    }

    /// 丢弃已关闭、已另存或继续编辑的旧快照，成功替换后只更新对应标签。
    fn finish_auto_save(&mut self, result: SaveResult) -> bool {
        let SaveResult { request, outcome } = result;
        let Some(index) = self.tabs.index_by_id(request.tab_id) else {
            return false;
        };
        let active = self.tabs.active_index() == Some(index);
        let tab = self.tabs.get_mut(index).unwrap();
        let buffer = tab.stashed_buffer.as_mut().unwrap_or(&mut self.editor.buffer);
        let session = &mut tab.session;
        if buffer.doc_id() != request.doc_id || buffer.version() != request.version || !buffer.is_dirty() || session.external_conflict {
            return false;
        }
        if session.file_path.as_ref() != Some(&request.path) {
            if self.config.auto_save && session.file_path.is_some() {
                self.auto_save.deadlines.push_front((tab.id, Instant::now()));
            }
            return false;
        }
        let s = self.config.locale.strings();
        let committed = outcome.and_then(|prepared| {
            let Some((write, digest)) = prepared else {
                return Ok(None);
            };
            if read_file_stamp(&request.path) != request.stamp {
                return Ok(None);
            }
            write.commit()?;
            Ok(Some(digest))
        });
        match committed {
            Ok(Some(digest)) => {
                buffer.mark_saved();
                session.disk_digest = Some(digest);
                session.last_known_stamp = if active {
                    self.watcher.watch(Some(&request.path))
                } else {
                    read_file_stamp(&request.path)
                };
                self.sidebar.note_disk_change(&self.workspace, &request.path);
                true
            }
            Ok(None) => {
                session.external_conflict = true;
                self.set_notice(s.notice_changed_on_disk, NoticeKind::Warning);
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
