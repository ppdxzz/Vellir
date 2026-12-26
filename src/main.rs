mod app;
mod buffer;
mod command;
mod config;
mod editor;
mod export;
mod i18n;
mod images;
mod macos_menu;
mod markdown;
mod math;
mod mermaid;
mod session;
mod syntax;
mod theme;
mod ui;
mod workspace;

use cpui::Options;

use crate::app::VellirApp;
use crate::config::AppConfig;
use crate::theme::{BuiltinTheme, ThemeRegistry};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let initial_path = std::env::args_os()
        .skip(1)
        .find(|arg| !arg.to_string_lossy().starts_with("-psn_"))
        .map(std::path::absolute)
        .transpose()?;

    let config = AppConfig::load();
    let mut themes = ThemeRegistry::new();
    if let Some(dir) = AppConfig::themes_dir() {
        themes.reload_custom_themes(&dir);
    }

    let light_spec = themes.resolve_key(&config.light_theme, BuiltinTheme::Paper);
    let dark_spec = themes.resolve_key(&config.dark_theme, BuiltinTheme::Graphite);

    let options = Options::new("Vellir")
        .size(1200, 780)
        .min_size(680, 460)
        .centered()
        .integrated_title_bar(true)
        .appearance(config.appearance.to_cpui())
        .themes(light_spec.ui, dark_spec.ui);

    cpui::run(
        options,
        VellirApp::with_config_and_path(config, themes, initial_path),
    )?;
    Ok(())
}
