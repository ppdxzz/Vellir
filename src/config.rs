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
const MAX_SESSION_FILES: usize = 16;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum StartupBehavior {
    #[default]
    Welcome,
    RestoreSession,
}

impl StartupBehavior {
    pub fn to_config_str(self) -> &'static str {
        match self {
            Self::Welcome => "welcome",
            Self::RestoreSession => "restore",
        }
    }

    pub fn from_config_str(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "restore" | "restore_session" | "last" => Self::RestoreSession,
            _ => Self::Welcome,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum LocalePreference {
    #[default]
    System,
    ZhCn,
    En,
}

impl LocalePreference {
    pub fn resolve(self) -> Locale {
        match self {
            Self::System => Locale::detect_default(),
            Self::ZhCn => Locale::ZhCn,
            Self::En => Locale::En,
        }
    }

    pub fn from_locale(locale: Locale) -> Self {
        match locale {
            Locale::ZhCn => Self::ZhCn,
            Locale::En => Self::En,
        }
    }

    pub fn to_config_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::ZhCn => "zh",
            Self::En => "en",
        }
    }

    pub fn from_config_str(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "system" | "auto" => Some(Self::System),
            "en" => Some(Self::En),
            "zh" | "zh-cn" | "zh_cn" => Some(Self::ZhCn),
            _ => None,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum ImageLinkStyle {
    #[default]
    Markdown,
    WikiLink,
}

impl ImageLinkStyle {
    pub fn to_config_str(self) -> &'static str {
        match self {
            Self::Markdown => "markdown",
            Self::WikiLink => "wikilink",
        }
    }

    pub fn from_config_str(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "wikilink" | "wiki" | "obsidian" => Self::WikiLink,
            _ => Self::Markdown,
        }
    }
}

/// Sanitizes a user-configured relative image folder (e.g. `"assets"`, `"images"`, `"."`).
/// Prevents absolute paths, parent traversal (`..`), or control characters.
pub fn sanitize_image_folder(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == "./" || trimmed == ".\\" {
        return ".".to_owned();
    }
    // Fast path for already-clean single/nested relative folder names (no extra Vec/String churn).
    if !trimmed.starts_with('/')
        && !trimmed.ends_with('/')
        && !trimmed.contains('\\')
        && !trimmed.contains("//")
        && trimmed.split('/').all(|seg| {
            !seg.is_empty()
                && seg != "."
                && seg != ".."
                && !seg.ends_with('.')
                && seg.trim() == seg
                && !seg
                    .chars()
                    .any(|c| c.is_control() || matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|'))
        })
    {
        return trimmed.to_owned();
    }
    let mut parts = Vec::new();
    for seg in trimmed.replace('\\', "/").split('/') {
        let seg = seg.trim();
        if seg.is_empty() || seg == "." || seg == ".." {
            continue;
        }
        let cleaned: String = seg
            .chars()
            .filter(|c| !c.is_control() && !matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|'))
            .collect();
        let cleaned = cleaned.trim().trim_end_matches('.');
        if !cleaned.is_empty() {
            parts.push(cleaned.to_owned());
        }
    }
    if parts.is_empty() {
        "assets".to_owned()
    } else {
        parts.join("/")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecentFile {
    pub path: PathBuf,
    pub opened_at_secs: u64,
}

#[derive(Debug, Clone)]
pub struct PreferencesSnapshot {
    pub locale_pref: LocalePreference,
    pub locale: Locale,
    pub startup_behavior: StartupBehavior,
    pub appearance: AppearanceMode,
    pub light_theme: ThemeKey,
    pub dark_theme: ThemeKey,
    pub light_code_theme: CodeThemeKey,
    pub dark_code_theme: CodeThemeKey,
    pub typography: TypographyConfig,
    pub font_scale: f32,
    pub auto_save: bool,
    pub save_on_tab_switch: bool,
    pub record_recent_files: bool,
    pub image_folder: String,
    pub image_link_style: ImageLinkStyle,
    pub export: ExportDialogSettings,
    pub update_check: UpdateCheckInterval,
}

impl PreferencesSnapshot {
    /// 目录草稿未变时直接比较，编辑中按规范化后的路径比较。
    pub fn matches_config(&self, cfg: &AppConfig, image_folder_draft: &str) -> bool {
        let folder_matches = if image_folder_draft == cfg.image_folder {
            self.image_folder == cfg.image_folder
        } else {
            self.image_folder == sanitize_image_folder(image_folder_draft)
        };
        folder_matches
            && self.locale_pref == cfg.locale_pref
            && self.locale == cfg.locale
            && self.startup_behavior == cfg.startup_behavior
            && self.appearance == cfg.appearance
            && self.light_theme == cfg.light_theme
            && self.dark_theme == cfg.dark_theme
            && self.light_code_theme == cfg.light_code_theme
            && self.dark_code_theme == cfg.dark_code_theme
            && self.typography == cfg.typography
            && (self.font_scale - cfg.font_scale).abs() < 1e-4
            && self.auto_save == cfg.auto_save
            && self.save_on_tab_switch == cfg.save_on_tab_switch
            && self.record_recent_files == cfg.record_recent_files
            && self.image_link_style == cfg.image_link_style
            && self.export == cfg.export
            && self.update_check == cfg.update_check
    }
}

#[derive(Debug, Clone)]
pub struct AppConfig {
    // --- User Preferences (resettable via `reset_preferences`) ---
    pub locale_pref: LocalePreference,
    pub locale: Locale,
    pub startup_behavior: StartupBehavior,
    pub appearance: AppearanceMode,
    pub light_theme: ThemeKey,
    pub dark_theme: ThemeKey,
    pub light_code_theme: CodeThemeKey,
    pub dark_code_theme: CodeThemeKey,
    pub typography: TypographyConfig,
    pub font_scale: f32,
    pub auto_save: bool,
    pub save_on_tab_switch: bool,
    pub record_recent_files: bool,
    pub image_folder: String,
    pub image_link_style: ImageLinkStyle,
    pub export: ExportDialogSettings,
    pub update_check: UpdateCheckInterval,

    // 预览时界面读取当前值，后台任务和持久化仍使用打开前的偏好。
    pub(crate) preview_base: Option<Box<PreferencesSnapshot>>,

    // --- Runtime & Session State (preserved across preference resets) ---
    pub sidebar_visible: bool,
    pub sidebar_width: f32,
    pub last_update_check_secs: u64,
    pub skipped_update_version: Option<String>,
    pub recent_files: Vec<RecentFile>,
    pub last_workspace: Option<PathBuf>,
    pub last_open_files: Vec<PathBuf>,
    pub last_active_file: Option<PathBuf>,
}

impl Default for AppConfig {
    fn default() -> Self {
        let locale_pref = LocalePreference::System;
        Self {
            locale_pref,
            locale: locale_pref.resolve(),
            startup_behavior: StartupBehavior::Welcome,
            appearance: AppearanceMode::System,
            light_theme: ThemeKey::Builtin(BuiltinTheme::Paper),
            dark_theme: ThemeKey::Builtin(BuiltinTheme::Graphite),
            light_code_theme: CodeThemeKey::FollowPage,
            dark_code_theme: CodeThemeKey::FollowPage,
            typography: TypographyConfig::default(),
            font_scale: 1.0,
            auto_save: false,
            save_on_tab_switch: false,
            record_recent_files: true,
            image_folder: "assets".to_owned(),
            image_link_style: ImageLinkStyle::Markdown,
            export: ExportDialogSettings::default(),
            update_check: UpdateCheckInterval::Off,
            preview_base: None,
            sidebar_visible: true,
            sidebar_width: 242.0,
            last_update_check_secs: 0,
            skipped_update_version: None,
            recent_files: Vec::new(),
            last_workspace: None,
            last_open_files: Vec::new(),
            last_active_file: None,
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

    pub fn begin_preview(&mut self) -> bool {
        if self.previewing() {
            return false;
        }
        self.preview_base = Some(Box::new(self.preferences_snapshot()));
        true
    }

    pub fn end_preview(&mut self) -> Option<PreferencesSnapshot> {
        self.preview_base.take().map(|base| *base)
    }

    pub fn previewing(&self) -> bool {
        self.preview_base.is_some()
    }

    pub fn committed_auto_save(&self) -> bool {
        self.preview_base.as_ref().map_or(self.auto_save, |base| base.auto_save)
    }

    pub fn committed_save_on_tab_switch(&self) -> bool {
        self.preview_base.as_ref().map_or(self.save_on_tab_switch, |base| base.save_on_tab_switch)
    }

    pub fn committed_startup_behavior(&self) -> StartupBehavior {
        self.preview_base.as_ref().map_or(self.startup_behavior, |base| base.startup_behavior)
    }

    pub fn record_recent_file(&mut self, path: PathBuf) {
        if !self.preview_base.as_ref().map_or(self.record_recent_files, |base| base.record_recent_files) {
            return;
        }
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

    pub fn set_locale_preference(&mut self, pref: LocalePreference) {
        self.locale_pref = pref;
        self.locale = pref.resolve();
    }

    /// 捕获用户偏好设置快照，保留运行态与会话数据不变。
    /// 穷举解构 `Self`，新增字段时会在编译期强制决定归属。
    fn preferences_snapshot(&self) -> PreferencesSnapshot {
        let Self {
            locale_pref,
            locale,
            startup_behavior,
            appearance,
            light_theme,
            dark_theme,
            light_code_theme,
            dark_code_theme,
            typography,
            font_scale,
            auto_save,
            save_on_tab_switch,
            record_recent_files,
            image_folder,
            image_link_style,
            export,
            update_check,
            preview_base: _,
            sidebar_visible: _,
            sidebar_width: _,
            last_update_check_secs: _,
            skipped_update_version: _,
            recent_files: _,
            last_workspace: _,
            last_open_files: _,
            last_active_file: _,
        } = self;

        PreferencesSnapshot {
            locale_pref: *locale_pref,
            locale: *locale,
            startup_behavior: *startup_behavior,
            appearance: *appearance,
            light_theme: light_theme.clone(),
            dark_theme: dark_theme.clone(),
            light_code_theme: light_code_theme.clone(),
            dark_code_theme: dark_code_theme.clone(),
            typography: *typography,
            font_scale: *font_scale,
            auto_save: *auto_save,
            save_on_tab_switch: *save_on_tab_switch,
            record_recent_files: *record_recent_files,
            image_folder: image_folder.clone(),
            image_link_style: *image_link_style,
            export: export.clone(),
            update_check: *update_check,
        }
    }

    /// 将用户偏好设置恢复为指定快照，不影响运行态与会话数据。
    pub fn restore_preferences(&mut self, snapshot: PreferencesSnapshot) {
        let Self {
            locale_pref,
            locale,
            startup_behavior,
            appearance,
            light_theme,
            dark_theme,
            light_code_theme,
            dark_code_theme,
            typography,
            font_scale,
            auto_save,
            save_on_tab_switch,
            record_recent_files,
            image_folder,
            image_link_style,
            export,
            update_check,
            preview_base: _,
            sidebar_visible: _,
            sidebar_width: _,
            last_update_check_secs: _,
            skipped_update_version: _,
            recent_files: _,
            last_workspace: _,
            last_open_files: _,
            last_active_file: _,
        } = self;

        *locale_pref = snapshot.locale_pref;
        *locale = snapshot.locale;
        *startup_behavior = snapshot.startup_behavior;
        *appearance = snapshot.appearance;
        *light_theme = snapshot.light_theme;
        *dark_theme = snapshot.dark_theme;
        *light_code_theme = snapshot.light_code_theme;
        *dark_code_theme = snapshot.dark_code_theme;
        *typography = snapshot.typography;
        *font_scale = snapshot.font_scale;
        *auto_save = snapshot.auto_save;
        *save_on_tab_switch = snapshot.save_on_tab_switch;
        *record_recent_files = snapshot.record_recent_files;
        *image_folder = snapshot.image_folder;
        *image_link_style = snapshot.image_link_style;
        *export = snapshot.export;
        *update_check = snapshot.update_check;
    }

    /// Resets only user-facing preference fields back to factory defaults while
    /// preserving runtime & session state (recent files, sidebar layout, update metadata).
    pub fn reset_preferences(&mut self) {
        self.restore_preferences(Self::default().preferences_snapshot());
    }

    /// 存储最近会话，达到数量上限时为活动文稿保留一个位置。
    pub fn update_session_snapshot(
        &mut self,
        workspace: Option<PathBuf>,
        open_files: impl Iterator<Item = PathBuf>,
        active_file: Option<PathBuf>,
    ) {
        self.last_workspace = workspace;
        self.last_open_files = open_files.take(MAX_SESSION_FILES).collect();
        if let Some(active) = &active_file && self.last_open_files.len() == MAX_SESSION_FILES && !self.last_open_files.contains(active) {
            self.last_open_files[MAX_SESSION_FILES - 1] = active.clone();
        }
        self.last_active_file = active_file;
    }

    pub fn clear_session_snapshot(&mut self) {
        self.last_workspace = None;
        self.last_open_files.clear();
        self.last_active_file = None;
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
        // 检查更新、清空最近记录或打开文稿仍需保存运行态，不能顺带提交预览。
        if !self.previewing() {
            return self.serialize_fields();
        }
        let mut committed = self.clone();
        if let Some(base) = committed.end_preview() {
            committed.restore_preferences(base);
        }
        committed.serialize_fields()
    }

    fn serialize_fields(&self) -> String {
        let mut out = String::with_capacity(768);
        out.push_str("# Vellir preferences (auto-managed)\n");
        out.push_str(&format!("locale = {}\n", self.locale_pref.to_config_str()));
        out.push_str(&format!(
            "startup_behavior = {}\n",
            self.startup_behavior.to_config_str()
        ));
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
        out.push_str(&format!("auto_save = {}\n", self.auto_save));
        out.push_str(&format!("save_on_tab_switch = {}\n", self.save_on_tab_switch));
        out.push_str(&format!("record_recent_files = {}\n", self.record_recent_files));
        out.push_str(&format!("image_folder = {}\n", self.image_folder));
        out.push_str(&format!(
            "image_link_style = {}\n",
            self.image_link_style.to_config_str()
        ));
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
        if self.startup_behavior == StartupBehavior::RestoreSession {
            if let Some(ws) = &self.last_workspace
                && let Some(ws_str) = ws.to_str()
                && !ws_str.contains('\n')
                && !ws_str.contains('\r')
            {
                out.push_str(&format!("last_workspace = {ws_str}\n"));
            }
            for path in self.last_open_files.iter().take(MAX_SESSION_FILES) {
                if let Some(path_str) = path.to_str()
                    && !path_str.contains('\n')
                    && !path_str.contains('\r')
                {
                    out.push_str(&format!("last_open_file = {path_str}\n"));
                }
            }
            if let Some(active) = &self.last_active_file
                && let Some(active_str) = active.to_str()
                && !active_str.contains('\n')
                && !active_str.contains('\r')
            {
                out.push_str(&format!("last_active_file = {active_str}\n"));
            }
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
                    if let Some(pref) = LocalePreference::from_config_str(val) {
                        cfg.set_locale_preference(pref);
                    }
                }
                "startup_behavior" => {
                    cfg.startup_behavior = StartupBehavior::from_config_str(val);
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
                "auto_save" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.auto_save = b;
                    }
                }
                "save_on_tab_switch" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.save_on_tab_switch = b;
                    }
                }
                "record_recent_files" => {
                    if let Ok(b) = val.parse::<bool>() {
                        cfg.record_recent_files = b;
                    }
                }
                "image_folder" => {
                    cfg.image_folder = sanitize_image_folder(val);
                }
                "image_link_style" => {
                    cfg.image_link_style = ImageLinkStyle::from_config_str(val);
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
                "last_workspace" => {
                    if !val.is_empty() {
                        let p = PathBuf::from(val);
                        #[cfg(windows)]
                        if !crate::workspace::is_local_path(&p) {
                            continue;
                        }
                        cfg.last_workspace = Some(p);
                    }
                }
                "last_open_file" => {
                    if cfg.last_open_files.len() < MAX_SESSION_FILES && !val.is_empty() {
                        let p = PathBuf::from(val);
                        #[cfg(windows)]
                        if !crate::workspace::is_local_path(&p) {
                            continue;
                        }
                        if !cfg.last_open_files.contains(&p) {
                            cfg.last_open_files.push(p);
                        }
                    }
                }
                "last_active_file" => {
                    if !val.is_empty() {
                        let p = PathBuf::from(val);
                        #[cfg(windows)]
                        if !crate::workspace::is_local_path(&p) {
                            continue;
                        }
                        cfg.last_active_file = Some(p);
                    }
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
            locale_pref: LocalePreference::En,
            locale: Locale::En,
            startup_behavior: StartupBehavior::RestoreSession,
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
            auto_save: true,
            save_on_tab_switch: true,
            record_recent_files: true,
            image_folder: "images/notes".to_owned(),
            image_link_style: ImageLinkStyle::WikiLink,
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
            last_workspace: Some(std::env::temp_dir().join("vault")),
            last_open_files: vec![std::env::temp_dir().join("alpha.md")],
            last_active_file: Some(std::env::temp_dir().join("alpha.md")),
            ..AppConfig::default()
        };
        let first = std::env::temp_dir().join("alpha.md");
        cfg.record_recent_file(first.clone());
        cfg.record_recent_file(std::env::temp_dir().join("beta.md"));
        cfg.record_recent_file(first.clone());

        let mut text = cfg.serialize();
        text.push_str("corrupted line without equals\nfont_scale = nope\n");

        let parsed = AppConfig::parse(&text);
        assert_eq!(parsed.locale_pref, LocalePreference::En);
        assert_eq!(parsed.locale, Locale::En);
        assert_eq!(parsed.startup_behavior, StartupBehavior::RestoreSession);
        assert_eq!(parsed.appearance, AppearanceMode::Dark);
        assert!(parsed.auto_save);
        assert!(parsed.save_on_tab_switch);
        assert!(parsed.record_recent_files);
        assert_eq!(parsed.image_folder, "images/notes");
        assert_eq!(parsed.image_link_style, ImageLinkStyle::WikiLink);
        assert_eq!(parsed.last_workspace, Some(std::env::temp_dir().join("vault")));
        assert_eq!(parsed.last_open_files, vec![std::env::temp_dir().join("alpha.md")]);
        assert_eq!(parsed.last_active_file, Some(std::env::temp_dir().join("alpha.md")));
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

    #[test]
    fn sanitize_image_folder_prevents_traversal_and_normalizes() {
        assert_eq!(sanitize_image_folder("assets"), "assets");
        assert_eq!(sanitize_image_folder("./images/"), "images");
        assert_eq!(sanitize_image_folder("."), ".");
        assert_eq!(sanitize_image_folder(""), ".");
        assert_eq!(sanitize_image_folder("../escape/pics"), "escape/pics");
        assert_eq!(sanitize_image_folder(".."), "assets");
        assert_eq!(sanitize_image_folder(r"docs\media\img"), "docs/media/img");
        assert_eq!(sanitize_image_folder("bad:name*dir?"), "badnamedir");
    }

    #[test]
    fn runtime_writes_exclude_preview_and_preserve_new_metadata() {
        let mut cfg = AppConfig {
            startup_behavior: StartupBehavior::RestoreSession,
            record_recent_files: false,
            last_open_files: vec![std::env::temp_dir().join("session.md")],
            ..Default::default()
        };
        assert!(cfg.begin_preview());
        cfg.reset_preferences();
        cfg.auto_save = true;
        cfg.font_scale = 1.3;
        cfg.last_update_check_secs = 12345;
        cfg.record_recent_file(std::env::temp_dir().join("private.md"));
        let saved = AppConfig::parse(&cfg.serialize());
        assert_eq!(saved.last_update_check_secs, 12345);
        assert_eq!(saved.last_open_files, cfg.last_open_files);
        assert!(saved.recent_files.is_empty());
        assert!(!saved.auto_save);
        assert_eq!(saved.font_scale, 1.0);
        assert!(cfg.auto_save);
        cfg.end_preview();
        assert!(AppConfig::parse(&cfg.serialize()).auto_save);
    }

    #[test]
    fn reset_preferences_preserves_runtime_and_session_state() {
        let mut cfg = AppConfig {
            locale_pref: LocalePreference::En,
            locale: Locale::En,
            startup_behavior: StartupBehavior::RestoreSession,
            appearance: AppearanceMode::Dark,
            font_scale: 1.4,
            auto_save: true,
            save_on_tab_switch: true,
            record_recent_files: false,
            image_folder: "images".to_owned(),
            image_link_style: ImageLinkStyle::WikiLink,
            sidebar_visible: false,
            sidebar_width: 310.0,
            last_update_check_secs: 1_700_000_999,
            skipped_update_version: Some("0.99.0".to_owned()),
            last_workspace: Some(PathBuf::from("/tmp/vault")),
            last_open_files: vec![PathBuf::from("/tmp/vault/a.md")],
            last_active_file: Some(PathBuf::from("/tmp/vault/a.md")),
            ..AppConfig::default()
        };
        // Privacy flag off blocks recording new recent files.
        cfg.record_recent_file(PathBuf::from("/tmp/ignored.md"));
        assert!(cfg.recent_files.is_empty());

        cfg.record_recent_files = true;
        cfg.record_recent_file(PathBuf::from("/tmp/kept.md"));
        assert_eq!(cfg.recent_files.len(), 1);

        cfg.reset_preferences();
        assert_eq!(cfg.locale_pref, LocalePreference::System);
        assert_eq!(cfg.startup_behavior, StartupBehavior::Welcome);
        assert_eq!(cfg.appearance, AppearanceMode::System);
        assert_eq!(cfg.font_scale, 1.0);
        assert!(!cfg.auto_save);
        assert!(!cfg.save_on_tab_switch);
        assert!(cfg.record_recent_files);
        assert_eq!(cfg.image_folder, "assets");
        assert_eq!(cfg.image_link_style, ImageLinkStyle::Markdown);

        // Runtime & session state must be preserved.
        assert!(!cfg.sidebar_visible);
        assert_eq!(cfg.sidebar_width, 310.0);
        assert_eq!(cfg.last_update_check_secs, 1_700_000_999);
        assert_eq!(cfg.skipped_update_version.as_deref(), Some("0.99.0"));
        assert_eq!(cfg.recent_files.len(), 1);
        assert_eq!(cfg.last_workspace, Some(PathBuf::from("/tmp/vault")));
        assert_eq!(cfg.last_open_files.len(), 1);
        assert_eq!(cfg.last_active_file, Some(PathBuf::from("/tmp/vault/a.md")));

        // Welcome startup mode must not serialize session paths to disk.
        let serialized = cfg.serialize();
        assert!(!serialized.contains("last_workspace"));
        assert!(!serialized.contains("last_open_file"));
        assert!(!serialized.contains("last_active_file"));
    }

    /// 超出恢复数量上限的活动文稿仍应保留。
    #[test]
    fn session_keeps_active_file_beyond_limit() {
        let mut cfg = AppConfig { startup_behavior: StartupBehavior::RestoreSession, ..Default::default() };
        let active = PathBuf::from("active.md");
        let paths = (0..MAX_SESSION_FILES).map(|i| PathBuf::from(format!("{i}.md"))).chain([active.clone()]);
        cfg.update_session_snapshot(None, paths, Some(active.clone()));
        let restored = AppConfig::parse(&cfg.serialize());
        assert_eq!(restored.last_open_files.len(), MAX_SESSION_FILES);
        assert_eq!(restored.last_open_files.last(), Some(&active));
        assert_eq!(restored.last_active_file, Some(active));
    }
}
