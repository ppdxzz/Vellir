//! Unified application command bus.
//!
//! Every user action — whether triggered by keyboard shortcuts, minimalist toolbar buttons,
//! tab bar controls, sidebar context menus, welcome screen cards, or macOS native top
//! `NSMenu` — dispatches through `Command`.

use std::path::PathBuf;

use crate::config::{ImageLinkStyle, LocalePreference, StartupBehavior};
use crate::export::{ExportDialogSettings, ExportFormat};
use crate::theme::{
    AppearanceMode, CodeBlockStyle, CodeThemeKey, ColumnWidth, LineSpacing, ThemeKey,
};
use crate::update::UpdateCheckInterval;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    // File & Navigation
    NewDocument,
    OpenWelcome,
    OpenGuide,
    OpenFileDialog,
    OpenFolderDialog,
    OpenFile(PathBuf),
    OpenFileAtLine {
        path: PathBuf,
        line_idx: usize,
        byte_start: usize,
        byte_len: usize,
    },
    OpenFolder(PathBuf),
    Save,
    SaveAs,
    ReloadFromDisk,
    OpenExportDialog(ExportFormat),
    RemoveRecentFile(PathBuf),
    ClearRecentFiles,

    // Multi-Tab Management
    SwitchTab(u64),
    CloseTab(u64),
    CloseActiveTab,
    CloseOtherTabs(u64),
    CloseTabsToRight(u64),
    NextTab,
    PrevTab,
    OpenAllTabs,
    RenameTab(u64),

    // Search & Quick Open
    OpenFind { replace: bool },
    ToggleFind,
    CloseFind,
    OpenQuickOpen,
    OpenWorkspaceSearch,
    JumpToTab(u64),
    JumpToFile(PathBuf),
    JumpToLine(usize),
    NavigateBack,
    NavigateForward,

    // Workspace File Tree CRUD & Helpers
    PromptNewFile(PathBuf),
    PromptNewFolder(PathBuf),
    PromptRenamePath(PathBuf),
    DuplicateFile(PathBuf),
    PromptDeletePath(PathBuf),
    RevealInFinder(PathBuf),
    CopyPath(PathBuf),
    LocateActiveFileInTree,
    ExpandAllFolders,
    CollapseAllFolders,

    // Format & Paragraph (editor-scoped)
    FormatWrap(&'static str),
    InsertLink,
    SetHeading(u8),
    InsertBlock(&'static str),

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

    // Preferences & Theme
    OpenPreferences,
    SetAppearance(AppearanceMode),
    SelectTheme(ThemeKey),
    SelectCodeTheme(CodeThemeKey),
    SetCodeBlockStyle(CodeBlockStyle),
    ToggleCodeLineNumbers,
    ToggleCodeWordWrap,
    ImportThemeDialog,
    OpenThemesFolder,
    RefreshCustomThemes,

    // General, Editor, Image & Export Preferences
    SetLocalePreference(LocalePreference),
    SetStartupBehavior(StartupBehavior),
    SetAutoSave(bool),
    SetSaveOnTabSwitch(bool),
    SetRecordRecentFiles(bool),
    SetImageFolder(String),
    SetImageLinkStyle(ImageLinkStyle),
    SetExportSettings(ExportDialogSettings),
    OpenConfigFolder,
    ResetPreferences,

    // Locale, Workspace & Updates
    ToggleLocale,
    RefreshWorkspace,
    CheckForUpdates,
    SetUpdateCheckInterval(UpdateCheckInterval),
}
