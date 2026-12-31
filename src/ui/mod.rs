//! Pure declarative UI views for Vellir.
//!
//! View modules render layout and emit `Command` values without performing file IO directly.

pub mod find_bar;
pub mod overlays;
pub mod preferences;
pub mod shell;
pub mod sidebar;
pub mod welcome;
#[cfg(windows)]
mod windows_menu;

pub const WELCOME_LOGO_TAG: u32 = 2;
pub const UPDATE_LOGO_TAG: u32 = 3;
pub const THEME_SWATCH_BASE_TAG: u32 = 100;
pub const CODE_THEME_SWATCH_BASE_TAG: u32 = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeKind {
    Info,
    Success,
    Warning,
    Error,
}

#[derive(Debug, Clone)]
pub struct StatusNotice {
    pub text: String,
    pub kind: NoticeKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarTab {
    Outline,
    Files,
    Search,
}
