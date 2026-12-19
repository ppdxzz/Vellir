mod app;
mod buffer;
mod editor;
mod export;
mod i18n;
mod images;
mod markdown;
mod math;
mod mermaid;
mod syntax;

use cpui::{Appearance, Color, Options, Theme};

use crate::app::VellirApp;

fn light_theme() -> Theme {
    let accent = Color::hex(0x3b6cf5);
    Theme {
        background: Color::hex(0xfcfcfa),
        surface: Color::hex(0xf5f5f2),
        foreground: Color::hex(0x1f2328),
        muted: Color::hex(0xebebe6),
        muted_foreground: Color::hex(0x6b7280),
        border: Color::hex(0xe2e2dc),
        border_strong: Color::hex(0xc9c9c0),
        selection: accent.alpha(0.18),
        ..Theme::light().with_accent(accent)
    }
}

fn dark_theme() -> Theme {
    let accent = Color::hex(0x5b8def);
    Theme {
        background: Color::hex(0x161619),
        surface: Color::hex(0x1b1b1f),
        foreground: Color::hex(0xe4e4e7),
        muted: Color::hex(0x232329),
        muted_foreground: Color::hex(0x8e8e98),
        border: Color::hex(0x2b2b33),
        border_strong: Color::hex(0x3d3d48),
        selection: accent.alpha(0.26),
        ..Theme::dark().with_accent(accent)
    }
}

fn main() -> Result<(), cpui::Error> {
    let initial_path = std::env::args_os()
        .skip(1)
        .find(|arg| !arg.to_string_lossy().starts_with("-psn_"))
        .map(std::path::PathBuf::from);

    let options = Options::new("Vellir")
        .size(1160, 760)
        .min_size(680, 460)
        .centered()
        .appearance(Appearance::System)
        .themes(light_theme(), dark_theme());

    cpui::run(options, VellirApp::with_initial_path(initial_path))
}
