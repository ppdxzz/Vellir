#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

mod app;
mod buffer;
mod command;
mod config;
mod editor;
mod export;
mod i18n;
mod images;
#[cfg(target_os = "macos")]
mod macos_menu;
mod markdown;
mod math;
mod mermaid;
mod session;
mod syntax;
mod theme;
mod ui;
mod update;
mod workspace;
mod desktop;

use cpui::Options;

use crate::app::VellirApp;
use crate::config::AppConfig;
use crate::theme::{BuiltinTheme, ThemeRegistry};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let initial_paths: Vec<std::path::PathBuf> = std::env::args_os()
        .skip(1)
        .filter(|arg| !arg.to_string_lossy().starts_with("-psn_"))
        .map(std::path::absolute)
        .collect::<Result<_, _>>()?;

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
        .integrated_title_bar(cfg!(target_os = "macos"))
        .locale(config.locale.to_cpui())
        .appearance(config.appearance.to_cpui())
        .themes(light_spec.ui, dark_spec.ui);

    #[cfg(windows)]
    let options = options.app_id("io.github.vellir.app").icon(cpui::Bitmap::from_png(include_bytes!("../packaging/windows/window.png"))?);

    let app = VellirApp::with_config_and_paths(config, themes, initial_paths);
    let restart = app.restart.clone();
    cpui::run(options, app)?;
    if let Some(update) = restart.take() {
        update.install()?;
    }
    Ok(())
}
