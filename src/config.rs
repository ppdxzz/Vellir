//! Zero-dependency local preferences & recent-files persistence.
//!
//! 以可读的键值格式原子写入配置。macOS 保存在应用支持目录，Windows 保存在本地应用数据目录。

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::export::{
    ExportDialogSettings, ExportThemeChoice, PageMargins, PaperSize, PostExportAction,
};
use crate::i18n::Locale;
use crate::theme::{
    AppearanceMode, BuiltinTheme, CodeBlockStyle, CodeThemeKey, ColumnWidth, LineSpacing, ThemeKey,
    TypographyConfig,
};
use crate::update::{UpdateCheckInterval, normalize_release_version};
use crate::workspace::atomic_write_file;

const MAX_RECENT_FILES: usize = 10;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecentFile {
    pub path: PathBuf,
    pub opened_at_secs: u64,
}

#[derive(Debug, Clone)]
pub struct AppConfig {
    pub locale: Locale,
    pub appearance: AppearanceMode,
    pub light_theme: ThemeKey,
    pub dark_theme: ThemeKey,
    pub light_code_theme: CodeThemeKey,
    pub dark_code_theme: CodeThemeKey,
    pub typography: TypographyConfig,
    pub font_scale: f32,
    pub sidebar_visible: bool,
    pub sidebar_width: f32,
    pub export: ExportDialogSettings,
    pub update_check: UpdateCheckInterval,
    pub last_update_check_secs: u64,
    pub skipped_update_version: Option<String>,
    pub recent_files: Vec<RecentFile>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            locale: Locale::detect_default(),
            appearance: AppearanceMode::System,
            light_theme: ThemeKey::Builtin(BuiltinTheme::Paper),
            dark_theme: ThemeKey::Builtin(BuiltinTheme::Graphite),
            light_code_theme: CodeThemeKey::FollowPage,
            dark_code_theme: CodeThemeKey::FollowPage,
            typography: TypographyConfig::default(),
            font_scale: 1.0,
            sidebar_visible: true,
            sidebar_width: 242.0,
            export: ExportDialogSettings::default(),
            update_check: UpdateCheckInterval::Off,
            last_update_check_secs: 0,
            skipped_update_version: None,
            recent_files: Vec::new(),
        }
    }
}

impl AppConfig {
    pub fn app_data_dir() -> Option<PathBuf> {
        #[cfg(not(windows))]
        let home = std::env::var_os("HOME").map(PathBuf::from)?;
        #[cfg(target_os = "macos")]
        {
            Some(home.join("Library").join("Application Support").join("Vellir"))
        }
        #[cfg(windows)]
        {
            let base = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
            (base.is_absolute() && crate::workspace::is_local_path(&base)).then(|| base.join("Vellir"))
        }
        #[cfg(not(any(target_os = "macos", windows)))]
        {
            let base = std::env::var_os("XDG_CONFIG_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".config"));
            Some(base.join("vellir"))
        }
    }

    pub fn config_file_path() -> Option<PathBuf> {
        Self::app_data_dir().map(|dir| dir.join("config"))
    }

    pub fn themes_dir() -> Option<PathBuf> {
        Self::app_data_dir().map(|dir| dir.join("themes"))
    }

    pub fn load() -> Self {
        let Some(path) = Self::config_file_path() else {
            return Self::default();
        };
        let Ok(text) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        Self::parse(&text)
    }

    pub fn save(&self) {
        // 测试会模拟打开、重命名和保存文档，不能覆盖用户的本地偏好。
        if cfg!(test) {
            return;
        }
        let Some(path) = Self::config_file_path() else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let body = self.serialize();
        let _ = atomic_write_file(&path, body.as_bytes());
    }

    pub fn record_recent_file(&mut self, path: PathBuf) {
        let now = now_unix_secs();
        self.recent_files.retain(|r| r.path != path);
        self.recent_files.insert(
            0,
            RecentFile {
                path,
                opened_at_secs: now,
            },
        );
        self.recent_files.truncate(MAX_RECENT_FILES);
    }

    pub fn remove_recent_file(&mut self, path: &Path) {
        self.recent_files.retain(|r| r.path != path);
    }

    pub fn remove_recent_under(&mut self, path: &Path) {
        self.recent_files
            .retain(|r| r.path != path && !r.path.starts_with(path));
    }

    pub fn rename_recent_prefix(&mut self, old_dir: &Path, new_dir: &Path) {
        for r in &mut self.recent_files {
            if let Ok(rel) = r.path.strip_prefix(old_dir) {
                r.path = new_dir.join(rel);
            }
        }
    }

    pub fn clear_recent_files(&mut self) {
        self.recent_files.clear();
    }

    pub fn serialize(&self) -> String {
        let mut out = String::with_capacity(512);
        out.push_str("# Vellir preferences (auto-managed)\n");
        let loc = match self.locale {
            Locale::ZhCn => "zh",
            Locale::En => "en",
        };
        out.push_str(&format!("locale = {loc}\n"));
        out.push_str(&format!("appearance = {}\n", self.appearance.to_config_str()));
        out.push_str(&format!("light_theme = {}\n", self.light_theme.to_config_value()));
        out.push_str(&format!("dark_theme = {}\n", self.dark_theme.to_config_value()));
        out.push_str(&format!(
            "light_code_theme = {}\n",
            self.light_code_theme.to_config_value()
        ));
        out.push_str(&format!(
            "dark_code_theme = {}\n",
            self.dark_code_theme.to_config_value()
        ));
        out.push_str(&format!(
            "column_width = {}\n",
            self.typography.column_width.to_config_str()
        ));
        out.push_str(&format!(
            "line_spacing = {}\n",
            self.typography.line_spacing.to_config_str()
        ));
        out.push_str(&format!("focus_mode = {}\n", self.typography.focus_mode));
        out.push_str(&format!(
            "typewriter_mode = {}\n",
            self.typography.typewriter_mode
        ));
        out.push_str(&format!(
            "code_block_style = {}\n",
            self.typography.code_block_style.to_config_str()
        ));
        out.push_str(&format!(
            "code_line_numbers = {}\n",
            self.typography.code_line_numbers
        ));
        out.push_str(&format!(
            "code_word_wrap = {}\n",
            self.typography.code_word_wrap
        ));
        out.push_str(&format!("font_scale = {:.2}\n", self.font_scale.clamp(0.8, 1.5)));
        out.push_str(&format!("sidebar_visible = {}\n", self.sidebar_visible));
        out.push_str(&format!(
            "sidebar_width = {:.0}\n",
            self.sidebar_width.clamp(190.0, 420.0)
        ));
        out.push_str(&format!("export_theme = {}\n", self.export.theme_choice.to_config_str()));
        out.push_str(&format!("export_paper = {}\n", self.export.paper.to_config_str()));
        out.push_str(&format!("export_margins = {}\n", self.export.margins.to_config_str()));
        out.push_str(&format!("export_toc = {}\n", self.export.include_toc));
        out.push_str(&format!("export_frontmatter = {}\n", self.export.include_frontmatter));
        out.push_str(&format!("export_header_footer = {}\n", self.export.include_header_footer));
        out.push_str(&format!("export_bookmarks = {}\n", self.export.include_bookmarks));
        out.push_str(&format!("export_post_action = {}\n", self.export.post_action.to_config_str()));
        out.push_str(&format!("update_check = {}\n", self.update_check.to_config_str()));
        if self.last_update_check_secs > 0 {
            out.push_str(&format!("last_update_check_secs = {}\n", self.last_update_check_secs));
        }
        if let Some(ver) = &self.skipped_update_version
            && let Some(clean) = normalize_release_version(ver)
        {
            out.push_str(&format!("skipped_update_version = {clean}\n"));
        }
        for item in &self.recent_files {
            if let Some(path_str) = item.path.to_str()
                && !path_str.contains('\n')
                && !path_str.contains('\r')
            {
                out.push_str(&format!("recent_file = {}\t{path_str}\n", item.opened_at_secs));
            }
        }
        out
    }

    pub fn parse(text: &str) -> Self {
        let mut cfg = Self::default();
        for raw_line in text.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let key = k.trim();
            let val = v.trim();
            match key {
                "locale" => {
                    cfg.locale = match val {
                        "en" | "EN" => Locale::En,
                        "zh" | "zh-CN" | "zh_cn" => Locale::ZhCn,
                        _ => cfg.locale,
                    };
                }
                "appearance" => cfg.appearance = AppearanceMode::from_config_str(val),
                "light_theme" => {
                    cfg.light_theme = ThemeKey::from_config_value(val, BuiltinTheme::Paper);
                }
                "dark_theme" => {
                    cfg.dark_theme = ThemeKey::from_config_value(val, BuiltinTheme::Graphite);
                }
                "light_code_theme" => {
                    cfg.light_code_theme = CodeThemeKey::from_config_value(val);
                }
                "dark_code_theme" => {
                    cfg.dark_code_theme = CodeThemeKey::from_config_value(val);
                }
                "column_width" => cfg.typography.column_width = ColumnWidth::from_config_str(val),
                "line_spacing" => cfg.typography.line_spacing = LineSpacing::from_config_str(val),
                "focus_mode" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.typography.focus_mode = b;
                    }
                }
                "typewriter_mode" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.typography.typewriter_mode = b;
                    }
                }
                "code_block_style" => {
                    cfg.typography.code_block_style = CodeBlockStyle::from_config_str(val);
                }
                "code_line_numbers" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.typography.code_line_numbers = b;
                    }
                }
                "code_word_wrap" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.typography.code_word_wrap = b;
                    }
                }
                "font_scale" => {
                    if let Ok(s) = val.parse::<f32>() {
                        cfg.font_scale = s.clamp(0.8, 1.5);
                    }
                }
                "sidebar_visible" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.sidebar_visible = b;
                    }
                }
                "sidebar_width" => {
                    if let Ok(w) = val.parse::<f32>() {
                        cfg.sidebar_width = w.clamp(190.0, 420.0);
                    }
                }
                "export_theme" => cfg.export.theme_choice = ExportThemeChoice::from_config_str(val),
                "export_paper" => cfg.export.paper = PaperSize::from_config_str(val),
                "export_margins" => cfg.export.margins = PageMargins::from_config_str(val),
                "export_toc" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.export.include_toc = b;
                    }
                }
                "export_frontmatter" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.export.include_frontmatter = b;
                    }
                }
                "export_header_footer" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.export.include_header_footer = b;
                    }
                }
                "export_bookmarks" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.export.include_bookmarks = b;
                    }
                }
                "export_post_action" => {
                    cfg.export.post_action = PostExportAction::from_config_str(val);
                }
                "update_check" => {
                    cfg.update_check = UpdateCheckInterval::from_config_str(val);
                }
                "last_update_check_secs" => {
                    if let Ok(ts) = val.parse::<u64>() {
                        cfg.last_update_check_secs = ts;
                    }
                }
                "skipped_update_version" => {
                    cfg.skipped_update_version = normalize_release_version(val);
                }
                "recent_file" => {
                    if cfg.recent_files.len() < MAX_RECENT_FILES
                        && let Some((ts_str, path_str)) = val.split_once('\t')
                        && let Ok(ts) = ts_str.trim().parse::<u64>()
                        && !path_str.is_empty()
                    {
                        let p = PathBuf::from(path_str);
                        #[cfg(windows)]
                        if !crate::workspace::is_local_path(&p) {
                            continue;
                        }
                        if !cfg.recent_files.iter().any(|r| r.path == p) {
                            cfg.recent_files.push(RecentFile {
                                path: p,
                                opened_at_secs: ts,
                            });
                        }
                    }
                }
                _ => {}
            }
        }
        cfg
    }
}

pub fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

pub fn format_relative_time(opened_at_secs: u64, now_secs: u64, locale: Locale) -> String {
    if opened_at_secs == 0 || now_secs < opened_at_secs {
        return String::new();
    }
    let delta = now_secs - opened_at_secs;
    match locale {
        Locale::ZhCn => {
            if delta < 60 {
                "刚刚".to_owned()
            } else if delta < 3600 {
                format!("{} 分钟前", delta / 60)
            } else if delta < 86_400 {
                format!("{} 小时前", delta / 3600)
            } else if delta < 172_800 {
                "昨天".to_owned()
            } else {
                format!("{} 天前", delta / 86_400)
            }
        }
        Locale::En => {
            if delta < 60 {
                "Just now".to_owned()
            } else if delta < 3600 {
                format!("{}m ago", delta / 60)
            } else if delta < 86_400 {
                format!("{}h ago", delta / 3600)
            } else if delta < 172_800 {
                "Yesterday".to_owned()
            } else {
                format!("{}d ago", delta / 86_400)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_roundtrip_and_corrupt_line_tolerance() {
        let mut cfg = AppConfig {
            locale: Locale::En,
            appearance: AppearanceMode::Dark,
            light_theme: ThemeKey::Builtin(BuiltinTheme::Vue),
            dark_theme: ThemeKey::Builtin(BuiltinTheme::VueDark),
            light_code_theme: CodeThemeKey::Builtin(crate::theme::BuiltinCodeTheme::AtomOneDark),
            dark_code_theme: CodeThemeKey::Builtin(crate::theme::BuiltinCodeTheme::TokyoNight),
            typography: TypographyConfig {
                column_width: ColumnWidth::Wide,
                line_spacing: LineSpacing::Relaxed,
                focus_mode: true,
                typewriter_mode: false,
                code_block_style: CodeBlockStyle::Minimal,
                code_line_numbers: true,
                code_word_wrap: true,
            },
            font_scale: 1.2,
            export: ExportDialogSettings {
                theme_choice: ExportThemeChoice::FollowCurrent,
                paper: PaperSize::Letter,
                margins: PageMargins::Wide,
                include_toc: true,
                include_frontmatter: true,
                include_header_footer: false,
                include_bookmarks: true,
                post_action: PostExportAction::OpenFile,
                ..ExportDialogSettings::default()
            },
            update_check: UpdateCheckInterval::Weekly,
            last_update_check_secs: 1_700_000_000,
            skipped_update_version: Some("0.15.0".to_owned()),
            ..AppConfig::default()
        };
        let first = std::env::temp_dir().join("alpha.md");
        cfg.record_recent_file(first.clone());
        cfg.record_recent_file(std::env::temp_dir().join("beta.md"));
        cfg.record_recent_file(first.clone());

        let mut text = cfg.serialize();
        text.push_str("corrupted line without equals\nfont_scale = nope\n");

        let parsed = AppConfig::parse(&text);
        assert_eq!(parsed.locale, Locale::En);
        assert_eq!(parsed.appearance, AppearanceMode::Dark);
        assert_eq!(parsed.light_theme, ThemeKey::Builtin(BuiltinTheme::Vue));
        assert_eq!(parsed.dark_theme, ThemeKey::Builtin(BuiltinTheme::VueDark));
        assert_eq!(
            parsed.light_code_theme,
            CodeThemeKey::Builtin(crate::theme::BuiltinCodeTheme::AtomOneDark)
        );
        assert_eq!(
            parsed.dark_code_theme,
            CodeThemeKey::Builtin(crate::theme::BuiltinCodeTheme::TokyoNight)
        );
        assert_eq!(parsed.typography.column_width, ColumnWidth::Wide);
        assert_eq!(parsed.typography.line_spacing, LineSpacing::Relaxed);
        assert!(parsed.typography.focus_mode);
        assert_eq!(parsed.typography.code_block_style, CodeBlockStyle::Minimal);
        assert!(parsed.typography.code_line_numbers);
        assert!(parsed.typography.code_word_wrap);
        assert_eq!(parsed.export.theme_choice, ExportThemeChoice::FollowCurrent);
        assert_eq!(parsed.export.paper, PaperSize::Letter);
        assert_eq!(parsed.export.margins, PageMargins::Wide);
        assert!(parsed.export.include_toc);
        assert!(parsed.export.include_frontmatter);
        assert!(!parsed.export.include_header_footer);
        assert_eq!(parsed.export.post_action, PostExportAction::OpenFile);
        assert_eq!(parsed.update_check, UpdateCheckInterval::Weekly);
        assert_eq!(parsed.last_update_check_secs, 1_700_000_000);
        assert_eq!(parsed.skipped_update_version.as_deref(), Some("0.15.0"));
        assert_eq!(parsed.recent_files.len(), 2);
        assert_eq!(parsed.recent_files[0].path, first);
    }
}
