//! Unified application command bus.
//!
//! Every user action — whether triggered by keyboard shortcuts, minimalist toolbar buttons,
//! welcome screen cards, in-app menus, a future `Cmd+K` command palette, or a future
//! macOS native top `NSMenu` — dispatches through `Command`.

use std::path::PathBuf;

use crate::theme::{AppearanceMode, ColumnWidth, LineSpacing, ThemeKey};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    // File & Navigation
    NewDocument,
    OpenWelcome,
    OpenGuide,
    OpenFileDialog,
    OpenFolderDialog,
    OpenFile(PathBuf),
    OpenFolder(PathBuf),
    Save,
    SaveAs,
    ReloadFromDisk,
    ExportHtml,
    PrintPdf,
    RemoveRecentFile(PathBuf),
    ClearRecentFiles,

    // Search & Quick Open
    OpenFind { replace: bool },
    ToggleFind,
    CloseFind,
    OpenQuickOpen,

    // Format & Paragraph (editor-scoped)
    FormatWrap(&'static str),
    InsertLink,
    SetHeading(u8),

    // View & Writing Flow
    ToggleSidebar,
    ToggleMode,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    SetColumnWidth(ColumnWidth),
    SetLineSpacing(LineSpacing),
    ToggleFocusMode,
    ToggleTypewriterMode,

    // Theme & Appearance
    SetAppearance(AppearanceMode),
    SelectTheme(ThemeKey),
    OpenAppearancePanel,
    OpenThemesFolder,
    RefreshCustomThemes,

    // Locale & Workspace
    ToggleLocale,
    RefreshWorkspace,
}
