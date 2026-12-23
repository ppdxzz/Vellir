//! Document session metadata decoupled from `EditorView` rendering.
//!
//! Keeping file metadata (`file_path`, `last_known_mtime`, `external_conflict`) in
//! `DocumentSession` keeps future multi-tab support lightweight (one shared `EditorView`
//! and one 64 MiB `ImageStore` across all tabs).

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::i18n::Locale;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppView {
    Welcome,
    Editor,
}

#[derive(Debug, Default, Clone)]
pub struct DocumentSession {
    pub file_path: Option<PathBuf>,
    pub last_known_mtime: Option<SystemTime>,
    pub external_conflict: bool,
}

impl DocumentSession {
    pub fn document_name(&self, locale: Locale) -> String {
        self.file_path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| locale.strings().untitled_name.to_owned())
    }

    pub fn has_disk_conflict(&self, path: &Path) -> bool {
        if self.external_conflict {
            return true;
        }
        let disk_mtime = std::fs::metadata(path).ok().and_then(|m| m.modified().ok());
        self.last_known_mtime.is_some() && disk_mtime != self.last_known_mtime
    }

    pub fn reset_untitled(&mut self) {
        self.file_path = None;
        self.last_known_mtime = None;
        self.external_conflict = false;
    }

    pub fn bind_file(&mut self, path: PathBuf, mtime: Option<SystemTime>) {
        self.file_path = Some(path);
        self.last_known_mtime = mtime;
        self.external_conflict = false;
    }
}
