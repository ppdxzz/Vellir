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

/// 统一分段控件与开关标签在深浅主题下的层次，避免深色模式选中滑块反比轨道更暗。
pub(crate) fn control_surface_theme(theme: cpui::Theme) -> cpui::Theme {
    let dark = theme.is_dark();
    cpui::Theme {
        surface: if dark {
            theme.background.mix(theme.foreground, 0.145)
        } else {
            theme.background
        },
        muted: if dark {
            theme.muted.mix(theme.background, 0.24)
        } else {
            theme.muted
        },
        secondary: theme.background.mix(theme.accent, if dark { 0.2 } else { 0.12 }),
        secondary_foreground: theme.foreground,
        ..theme
    }
}
