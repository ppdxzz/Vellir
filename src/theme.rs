//! Modern minimalist theme & typography engine for Vellir.
//!
//! - 6 curated built-in page themes (3 Light + 3 Dark): Paper, Ivory, Vue, Graphite, Vue Dark, Midnight.
//! - 6 curated built-in code themes (4 Dark + 2 Light): Atom One Dark, GitHub Dark, Tokyo Night,
//!   Dracula, GitHub Light, One Light — decoupled from page themes with per-mode memory and
//!   "Follow Page Default".
//! - Theme Market ready: data-driven `ThemeRegistry` loads user `*.theme` page packages and
//!   `*.code-theme` code packages with zero external parser crates.
//! - Hot-path rendering consumes only `ThemeSpec` and `TypographyConfig` (`Copy` stack structs,
//!   zero heap allocations, zero relayout on theme switch).

use std::path::Path;

use cpui::{Appearance, Color, Theme};

use crate::i18n::Locale;
use crate::markdown::CalloutKind;

/// Unified accent color for Obsidian / GitHub Callouts across editor, PDF, and HTML export.
pub fn callout_accent_color(kind: CalloutKind, theme: Theme) -> Color {
    if theme.is_dark() {
        match kind {
            CalloutKind::Note => Color::hex(0x60a5fa),
            CalloutKind::Tip => Color::hex(0x4ade80),
            CalloutKind::Important => Color::hex(0xc084fc),
            CalloutKind::Warning => Color::hex(0xfbbf24),
            CalloutKind::Caution => Color::hex(0xf87171),
        }
    } else {
        match kind {
            CalloutKind::Note => Color::hex(0x1d4ed8),
            CalloutKind::Tip => Color::hex(0x116b32),
            CalloutKind::Important => Color::hex(0x7e22ce),
            CalloutKind::Warning => Color::hex(0x9a4408),
            CalloutKind::Caution => Color::hex(0xb91c1c),
        }
    }
}

/// Structural decoration style for H1/H2 headings so page themes have distinct editorial character.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeadingStyle {
    /// Classic crisp horizontal hairline under H1 and H2.
    Rule,
    /// Subtle left accent bar on H2 paired with a clean H1 rule.
    Bar,
    /// Pure minimalist typography without heavy rules.
    Clean,
}

impl HeadingStyle {
    pub fn from_str(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "rule" | "underline" => Some(Self::Rule),
            "bar" | "accent-bar" | "left-bar" => Some(Self::Bar),
            "clean" | "none" | "minimal" => Some(Self::Clean),
            _ => None,
        }
    }
}

/// Structural style for blockquotes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QuoteStyle {
    /// Soft tinted card background + left accent bar.
    Tinted,
    /// Clean transparent background + refined left bar.
    Line,
}

impl QuoteStyle {
    pub fn from_str(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "tinted" | "card" | "filled" => Some(Self::Tinted),
            "line" | "bar" | "minimal" => Some(Self::Line),
            _ => None,
        }
    }
}

/// Visual chrome style for fenced code blocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodeBlockStyle {
    /// Classic macOS window chrome with subtle red/yellow/green dots and refined card frame.
    MacWindow,
    /// Minimalist clean header bar without traffic-light dots.
    Minimal,
}

impl CodeBlockStyle {
    pub fn to_config_str(self) -> &'static str {
        match self {
            Self::MacWindow => "macos",
            Self::Minimal => "minimal",
        }
    }

    pub fn from_config_str(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "minimal" | "plain" | "clean" => Self::Minimal,
            _ => Self::MacWindow,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BuiltinTheme {
    Paper,
    Ivory,
    Vue,
    Graphite,
    VueDark,
    Midnight,
}

impl BuiltinTheme {
    pub const ALL: [Self; 6] = [
        Self::Paper,
        Self::Ivory,
        Self::Vue,
        Self::Graphite,
        Self::VueDark,
        Self::Midnight,
    ];

    pub fn id_str(self) -> &'static str {
        match self {
            Self::Paper => "paper",
            Self::Ivory => "ivory",
            Self::Vue => "vue",
            Self::Graphite => "graphite",
            Self::VueDark => "vue-dark",
            Self::Midnight => "midnight",
        }
    }

    pub fn from_id_str(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "paper" => Some(Self::Paper),
            "ivory" | "sepia" | "warm" => Some(Self::Ivory),
            "vue" => Some(Self::Vue),
            "graphite" => Some(Self::Graphite),
            "vue-dark" | "vuedark" | "vue_dark" => Some(Self::VueDark),
            "midnight" | "tokyo" | "night" => Some(Self::Midnight),
            _ => None,
        }
    }

    pub fn is_dark(self) -> bool {
        matches!(self, Self::Graphite | Self::VueDark | Self::Midnight)
    }

    pub fn default_code_theme(self) -> BuiltinCodeTheme {
        match self {
            Self::Paper => BuiltinCodeTheme::GitHubLight,
            Self::Ivory => BuiltinCodeTheme::OneLight,
            Self::Vue => BuiltinCodeTheme::GitHubLight,
            Self::Graphite => BuiltinCodeTheme::AtomOneDark,
            Self::VueDark => BuiltinCodeTheme::GitHubDark,
            Self::Midnight => BuiltinCodeTheme::TokyoNight,
        }
    }

    pub fn label(self, locale: Locale) -> &'static str {
        match (self, locale) {
            (Self::Paper, Locale::ZhCn) => "纸白 Paper",
            (Self::Paper, Locale::En) => "Paper",
            (Self::Ivory, Locale::ZhCn) => "暖笺 Ivory",
            (Self::Ivory, Locale::En) => "Ivory",
            (Self::Vue, Locale::ZhCn) => "翠绿 Vue",
            (Self::Vue, Locale::En) => "Vue",
            (Self::Graphite, Locale::ZhCn) => "石墨 Graphite",
            (Self::Graphite, Locale::En) => "Graphite",
            (Self::VueDark, Locale::ZhCn) => "深翠 Vue Dark",
            (Self::VueDark, Locale::En) => "Vue Dark",
            (Self::Midnight, Locale::ZhCn) => "夜蓝 Midnight",
            (Self::Midnight, Locale::En) => "Midnight",
        }
    }

    pub fn short_label(self, locale: Locale) -> &'static str {
        match (self, locale) {
            (Self::Paper, Locale::ZhCn) => "纸白",
            (Self::Paper, Locale::En) => "Paper",
            (Self::Ivory, Locale::ZhCn) => "暖笺",
            (Self::Ivory, Locale::En) => "Ivory",
            (Self::Vue, Locale::ZhCn) => "翠绿",
            (Self::Vue, Locale::En) => "Vue",
            (Self::Graphite, Locale::ZhCn) => "石墨",
            (Self::Graphite, Locale::En) => "Graphite",
            (Self::VueDark, Locale::ZhCn) => "深翠",
            (Self::VueDark, Locale::En) => "Vue Dark",
            (Self::Midnight, Locale::ZhCn) => "夜蓝",
            (Self::Midnight, Locale::En) => "Midnight",
        }
    }

    pub fn spec(self) -> ThemeSpec {
        match self {
            Self::Paper => paper_spec(),
            Self::Ivory => ivory_spec(),
            Self::Vue => vue_spec(),
            Self::Graphite => graphite_spec(),
            Self::VueDark => vue_dark_spec(),
            Self::Midnight => midnight_spec(),
        }
    }
}

/// Identifies either a curated built-in page theme or a user-supplied custom `.theme` file.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ThemeKey {
    Builtin(BuiltinTheme),
    Custom(String),
}

impl ThemeKey {
    pub fn to_config_value(&self) -> String {
        match self {
            Self::Builtin(b) => b.id_str().to_owned(),
            Self::Custom(name) => format!("custom:{name}"),
        }
    }

    pub fn from_config_value(raw: &str, default_builtin: BuiltinTheme) -> Self {
        let trimmed = raw.trim();
        if let Some(name) = trimmed.strip_prefix("custom:")
            && !name.is_empty()
        {
            return Self::Custom(name.to_owned());
        }
        BuiltinTheme::from_id_str(trimmed)
            .map(Self::Builtin)
            .unwrap_or(Self::Builtin(default_builtin))
    }
}

/// Curated built-in code syntax themes (4 Dark + 2 Light), decoupled from page themes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BuiltinCodeTheme {
    AtomOneDark,
    GitHubDark,
    TokyoNight,
    Dracula,
    GitHubLight,
    OneLight,
}

impl BuiltinCodeTheme {
    pub const ALL: [Self; 6] = [
        Self::AtomOneDark,
        Self::GitHubDark,
        Self::TokyoNight,
        Self::Dracula,
        Self::GitHubLight,
        Self::OneLight,
    ];

    pub fn id_str(self) -> &'static str {
        match self {
            Self::AtomOneDark => "atom-one-dark",
            Self::GitHubDark => "github-dark",
            Self::TokyoNight => "tokyo-night",
            Self::Dracula => "dracula",
            Self::GitHubLight => "github-light",
            Self::OneLight => "one-light",
        }
    }

    pub fn from_id_str(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "atom-one-dark" | "one-dark" | "onedark" | "atom_one_dark" => Some(Self::AtomOneDark),
            "github-dark" | "github_dark" => Some(Self::GitHubDark),
            "tokyo-night" | "tokyo_night" | "tokyonight" => Some(Self::TokyoNight),
            "dracula" => Some(Self::Dracula),
            "github-light" | "github_light" => Some(Self::GitHubLight),
            "one-light" | "one_light" | "atom-one-light" => Some(Self::OneLight),
            _ => None,
        }
    }

    #[cfg(test)]
    pub fn is_dark(self) -> bool {
        !matches!(self, Self::GitHubLight | Self::OneLight)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::AtomOneDark => "Atom One Dark",
            Self::GitHubDark => "GitHub Dark",
            Self::TokyoNight => "Tokyo Night",
            Self::Dracula => "Dracula",
            Self::GitHubLight => "GitHub Light",
            Self::OneLight => "One Light",
        }
    }

    pub fn palette(self) -> CodePalette {
        match self {
            Self::AtomOneDark => atom_one_dark_palette(),
            Self::GitHubDark => github_dark_palette(),
            Self::TokyoNight => tokyo_night_palette(),
            Self::Dracula => dracula_palette(),
            Self::GitHubLight => github_light_palette(),
            Self::OneLight => one_light_palette(),
        }
    }
}

/// Identifies the active code block theme choice (Follow Page Default, Built-in, or Custom `.code-theme`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub enum CodeThemeKey {
    #[default]
    FollowPage,
    Builtin(BuiltinCodeTheme),
    Custom(String),
}

impl CodeThemeKey {
    pub fn to_config_value(&self) -> String {
        match self {
            Self::FollowPage => "auto".to_owned(),
            Self::Builtin(b) => b.id_str().to_owned(),
            Self::Custom(name) => format!("custom:{name}"),
        }
    }

    pub fn from_config_value(raw: &str) -> Self {
        let trimmed = raw.trim();
        if trimmed.is_empty()
            || trimmed.eq_ignore_ascii_case("auto")
            || trimmed.eq_ignore_ascii_case("follow")
            || trimmed.eq_ignore_ascii_case("follow-page")
        {
            return Self::FollowPage;
        }
        if let Some(name) = trimmed.strip_prefix("custom:")
            && !name.is_empty()
        {
            return Self::Custom(name.to_owned());
        }
        BuiltinCodeTheme::from_id_str(trimmed)
            .map(Self::Builtin)
            .unwrap_or(Self::FollowPage)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppearanceMode {
    System,
    Light,
    Dark,
}

impl AppearanceMode {
    pub fn to_cpui(self) -> Appearance {
        match self {
            Self::System => Appearance::System,
            Self::Light => Appearance::Light,
            Self::Dark => Appearance::Dark,
        }
    }

    pub fn to_config_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    pub fn from_config_str(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "light" => Self::Light,
            "dark" => Self::Dark,
            _ => Self::System,
        }
    }
}

/// Complete, self-contained code block & syntax highlighting palette (`Copy`, zero runtime allocation).
/// Supports dark code blocks inside light pages (and vice versa) with crisp foreground, caret,
/// selection, header chrome, and line-number contrast.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CodePalette {
    pub is_dark: bool,
    pub background: Color,
    pub header_bg: Color,
    pub border: Color,
    pub foreground: Color,
    pub header_fg: Color,
    pub line_number: Color,
    pub selection: Color,
    pub caret: Color,
    pub copy_bg: Color,
    pub copy_hover_bg: Color,
    pub copy_fg: Color,
    pub keyword: Color,
    pub type_name: Color,
    pub string: Color,
    pub number: Color,
    pub comment: Color,
    pub function: Color,
    pub attribute: Color,
    pub operator: Color,
    pub constant: Color,
    pub property: Color,
    pub punct: Color,
}

/// Semantic, low-contrast table palette (`Copy`, zero runtime allocation).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TablePalette {
    pub header_bg: Color,
    pub stripe_bg: Color,
    pub hover_bg: Color,
    pub border: Color,
    pub header_border: Color,
    pub grid: Color,
}

/// Complete semantic theme token set consumed by both CPUI chrome and custom `Frame` painting.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThemeSpec {
    pub ui: Theme,
    pub elevated: Color,
    pub heading: Color,
    pub heading_rule: Color,
    pub heading_style: HeadingStyle,
    pub quote_bar: Color,
    pub quote_bg: Color,
    pub quote_style: QuoteStyle,
    pub inline_code_fg: Color,
    pub inline_code_bg: Color,
    pub link: Color,
    pub highlight_bg: Color,
    pub code: CodePalette,
    pub table: TablePalette,
    pub swatch_bg: Color,
    pub swatch_accent: Color,
}

#[derive(Debug, Clone)]
pub struct ThemeEntry {
    pub key: ThemeKey,
    pub name_zh: String,
    pub name_en: String,
    pub short_zh: String,
    pub short_en: String,
    pub author: Option<String>,
    pub is_dark: bool,
    pub is_custom: bool,
    pub default_code_theme: CodeThemeKey,
    pub spec: ThemeSpec,
}

impl ThemeEntry {
    pub fn display_name(&self, locale: Locale) -> &str {
        match locale {
            Locale::ZhCn => &self.name_zh,
            Locale::En => &self.name_en,
        }
    }

    pub fn card_name(&self, locale: Locale) -> &str {
        match locale {
            Locale::ZhCn => &self.short_zh,
            Locale::En => &self.short_en,
        }
    }
}

#[derive(Debug, Clone)]
pub struct CodeThemeEntry {
    pub key: CodeThemeKey,
    pub name_zh: String,
    pub name_en: String,
    pub author: Option<String>,
    pub is_custom: bool,
    pub palette: CodePalette,
}

impl CodeThemeEntry {
    pub fn display_name(&self, locale: Locale) -> &str {
        match locale {
            Locale::ZhCn => &self.name_zh,
            Locale::En => &self.name_en,
        }
    }
}

/// Registry owning the 6 built-in page themes, 6 built-in code themes, plus user custom
/// `*.theme` and `*.code-theme` packages.
#[derive(Debug, Clone)]
pub struct ThemeRegistry {
    entries: Vec<ThemeEntry>,
    code_entries: Vec<CodeThemeEntry>,
}

impl Default for ThemeRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl ThemeRegistry {
    pub fn new() -> Self {
        let entries = BuiltinTheme::ALL
            .into_iter()
            .map(|b| ThemeEntry {
                key: ThemeKey::Builtin(b),
                name_zh: b.label(Locale::ZhCn).to_owned(),
                name_en: b.label(Locale::En).to_owned(),
                short_zh: b.short_label(Locale::ZhCn).to_owned(),
                short_en: b.short_label(Locale::En).to_owned(),
                author: None,
                is_dark: b.is_dark(),
                is_custom: false,
                default_code_theme: CodeThemeKey::Builtin(b.default_code_theme()),
                spec: b.spec(),
            })
            .collect();
        let code_entries = BuiltinCodeTheme::ALL
            .into_iter()
            .map(|c| {
                let name = c.label().to_owned();
                CodeThemeEntry {
                    key: CodeThemeKey::Builtin(c),
                    name_zh: name.clone(),
                    name_en: name,
                    author: None,
                    is_custom: false,
                    palette: c.palette(),
                }
            })
            .collect();
        Self {
            entries,
            code_entries,
        }
    }

    pub fn entries(&self) -> &[ThemeEntry] {
        &self.entries
    }

    pub fn code_entries(&self) -> &[CodeThemeEntry] {
        &self.code_entries
    }

    pub fn find(&self, key: &ThemeKey) -> Option<&ThemeEntry> {
        self.entries.iter().find(|e| &e.key == key)
    }

    pub fn find_code(&self, key: &CodeThemeKey) -> Option<&CodeThemeEntry> {
        if *key == CodeThemeKey::FollowPage {
            return None;
        }
        self.code_entries.iter().find(|e| &e.key == key)
    }

    #[cfg(target_os = "macos")]
    pub fn index_of(&self, key: &ThemeKey) -> Option<usize> {
        self.entries.iter().position(|e| &e.key == key)
    }

    #[cfg(target_os = "macos")]
    pub fn code_index_of(&self, key: &CodeThemeKey) -> Option<usize> {
        if *key == CodeThemeKey::FollowPage {
            return None;
        }
        self.code_entries.iter().position(|e| &e.key == key)
    }

    pub fn resolve_key(&self, key: &ThemeKey, fallback: BuiltinTheme) -> ThemeSpec {
        self.resolve_page(key, fallback).spec
    }

    /// Resolves the active `ThemeSpec` merging the active page theme and active mode's code theme.
    pub fn resolve_active_with_code(
        &self,
        light_key: &ThemeKey,
        dark_key: &ThemeKey,
        light_code_key: &CodeThemeKey,
        dark_code_key: &CodeThemeKey,
        appearance: AppearanceMode,
        system_is_dark: bool,
    ) -> ThemeSpec {
        let want_dark = match appearance {
            AppearanceMode::System => system_is_dark,
            AppearanceMode::Light => false,
            AppearanceMode::Dark => true,
        };
        let (page_key, code_key, fallback) = if want_dark {
            (dark_key, dark_code_key, BuiltinTheme::Graphite)
        } else {
            (light_key, light_code_key, BuiltinTheme::Paper)
        };
        let mut spec = self.resolve_key(page_key, fallback);
        if let Some(entry) = self.find_code(code_key) {
            spec.code = entry.palette;
        }
        spec
    }

    /// 代码主题失效时，显示当前页面实际继承的方案名。
    pub fn effective_code_theme_name(&self, code_key: &CodeThemeKey, page: &ThemeEntry, locale: Locale) -> &str {
        let entry = self.find_code(code_key).or_else(|| self.find_code(&page.default_code_theme)).expect("页面加载时已解析默认代码主题");
        entry.display_name(locale)
    }

    /// 重新加载主题目录和 code 子目录，跳过无法识别的文件，未指定的样式沿用基础主题。
    pub fn reload_custom_themes(&mut self, dir: &Path) -> usize {
        self.entries.retain(|e| !e.is_custom);
        self.code_entries.retain(|e| !e.is_custom);

        let mut loaded = 0usize;

        // 1. Load custom `*.code-theme` first so custom page themes can reference them via `default_code_theme`.
        let mut code_files = collect_files_with_ext(dir, "code-theme");
        code_files.sort();
        // 同名时优先使用导入到主题根目录的版本。
        let mut extra_files = collect_files_with_ext(&dir.join("code"), "code-theme");
        extra_files.sort();
        code_files.extend(extra_files);
        for path in code_files {
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            if self
                .code_entries
                .iter()
                .any(|e| matches!(&e.key, CodeThemeKey::Custom(s) if s == stem))
            {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            if let Some(entry) = parse_custom_code_theme(stem, &text) {
                self.code_entries.push(entry);
                loaded += 1;
            }
        }

        // 2. Load custom `*.theme` page themes.
        let mut page_files = collect_files_with_ext(dir, "theme");
        page_files.sort();
        for path in page_files {
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            if let Some(entry) = parse_custom_theme(stem, &text, self) {
                self.entries.push(entry);
                loaded += 1;
            }
        }

        loaded
    }

    /// 自定义页面暂时不可用时，配色、外观卡片和导出摘要使用同一个内置页面。
    pub fn resolve_page(&self, key: &ThemeKey, fallback: BuiltinTheme) -> &ThemeEntry {
        self.find(key).or_else(|| self.find(&ThemeKey::Builtin(fallback))).expect("内置页面始终保留在主题注册表中")
    }
}

fn collect_files_with_ext(dir: &Path, target_ext: &str) -> Vec<std::path::PathBuf> {
    let Ok(read_dir) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    read_dir
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case(target_ext))
        })
        .collect()
}

/// Returns a clean, formal white-paper theme spec tailored for official PDF printing & formal documents.
pub fn formal_paper_spec() -> ThemeSpec {
    let mut spec = paper_spec();
    spec.ui.background = Color::hex(0xffffff);
    spec.elevated = Color::hex(0xffffff);
    spec.heading_style = HeadingStyle::Rule;
    spec.quote_style = QuoteStyle::Line;
    spec.code = github_light_palette();
    spec
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColumnWidth {
    Narrow,
    Standard,
    Wide,
}

impl ColumnWidth {
    pub fn max_px(self) -> f32 {
        match self {
            Self::Narrow => 680.0,
            Self::Standard => 760.0,
            Self::Wide => 880.0,
        }
    }

    pub fn to_config_str(self) -> &'static str {
        match self {
            Self::Narrow => "narrow",
            Self::Standard => "standard",
            Self::Wide => "wide",
        }
    }

    pub fn from_config_str(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "narrow" => Self::Narrow,
            "wide" => Self::Wide,
            _ => Self::Standard,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineSpacing {
    Compact,
    Comfortable,
    Relaxed,
}

impl LineSpacing {
    pub fn multiplier(self) -> f32 {
        match self {
            Self::Compact => 0.92,
            Self::Comfortable => 1.04,
            Self::Relaxed => 1.18,
        }
    }

    pub fn to_config_str(self) -> &'static str {
        match self {
            Self::Compact => "compact",
            Self::Comfortable => "comfortable",
            Self::Relaxed => "relaxed",
        }
    }

    pub fn from_config_str(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "compact" => Self::Compact,
            "relaxed" => Self::Relaxed,
            _ => Self::Comfortable,
        }
    }
}

/// Stack-copied typography, writing-flow, and code block settings consumed directly by `EditorView`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TypographyConfig {
    pub column_width: ColumnWidth,
    pub line_spacing: LineSpacing,
    pub focus_mode: bool,
    pub typewriter_mode: bool,
    pub code_block_style: CodeBlockStyle,
    pub code_line_numbers: bool,
    pub code_word_wrap: bool,
}

impl Default for TypographyConfig {
    fn default() -> Self {
        Self {
            column_width: ColumnWidth::Standard,
            line_spacing: LineSpacing::Comfortable,
            focus_mode: false,
            typewriter_mode: false,
            code_block_style: CodeBlockStyle::MacWindow,
            code_line_numbers: false,
            code_word_wrap: false,
        }
    }
}

// ─── Curated Built-in Code Palettes (4 Dark + 2 Light) ────────────────────────

pub fn atom_one_dark_palette() -> CodePalette {
    CodePalette {
        is_dark: true,
        background: Color::hex(0x282c34),
        header_bg: Color::hex(0x21252b),
        border: Color::hex(0x343a46),
        foreground: Color::hex(0xdcdfe4),
        header_fg: Color::hex(0x8b93a3),
        line_number: Color::hex(0x5c6370),
        selection: Color::hex(0x3e4451),
        caret: Color::hex(0x528bff),
        copy_bg: Color::hex(0x2c313c),
        copy_hover_bg: Color::hex(0x3b4252),
        copy_fg: Color::hex(0xa6aebc),
        keyword: Color::hex(0xc678dd),
        type_name: Color::hex(0xe5c07b),
        string: Color::hex(0x98c379),
        number: Color::hex(0xd19a66),
        comment: Color::hex(0x7f848e),
        function: Color::hex(0x61afef),
        attribute: Color::hex(0xe06c75),
        operator: Color::hex(0x56b6c2),
        constant: Color::hex(0xd19a66),
        property: Color::hex(0xe06c75),
        punct: Color::hex(0xabb2bf),
    }
}

pub fn github_dark_palette() -> CodePalette {
    CodePalette {
        is_dark: true,
        background: Color::hex(0x0d1117),
        header_bg: Color::hex(0x161b22),
        border: Color::hex(0x30363d),
        foreground: Color::hex(0xe6edf3),
        header_fg: Color::hex(0x8b949e),
        line_number: Color::hex(0x6e7681),
        selection: Color::hex(0x264f78),
        caret: Color::hex(0x58a6ff),
        copy_bg: Color::hex(0x21262d),
        copy_hover_bg: Color::hex(0x30363d),
        copy_fg: Color::hex(0xa3acb8),
        keyword: Color::hex(0xff7b72),
        type_name: Color::hex(0xffa657),
        string: Color::hex(0xa5d6ff),
        number: Color::hex(0x79c0ff),
        comment: Color::hex(0x8b949e),
        function: Color::hex(0xd2a8ff),
        attribute: Color::hex(0x7ee787),
        operator: Color::hex(0xff7b72),
        constant: Color::hex(0x79c0ff),
        property: Color::hex(0x79c0ff),
        punct: Color::hex(0xc9d1d9),
    }
}

pub fn tokyo_night_palette() -> CodePalette {
    CodePalette {
        is_dark: true,
        background: Color::hex(0x1a1b26),
        header_bg: Color::hex(0x16161e),
        border: Color::hex(0x292e42),
        foreground: Color::hex(0xc0caf5),
        header_fg: Color::hex(0x787c99),
        line_number: Color::hex(0x565f89),
        selection: Color::hex(0x33467c),
        caret: Color::hex(0x7aa2f7),
        copy_bg: Color::hex(0x24283b),
        copy_hover_bg: Color::hex(0x343b58),
        copy_fg: Color::hex(0x9aa5ce),
        keyword: Color::hex(0xbb9af7),
        type_name: Color::hex(0x2ac3de),
        string: Color::hex(0x9ece6a),
        number: Color::hex(0xff9e64),
        comment: Color::hex(0x626c94),
        function: Color::hex(0x7aa2f7),
        attribute: Color::hex(0xf7768e),
        operator: Color::hex(0x89ddff),
        constant: Color::hex(0xff9e64),
        property: Color::hex(0x73daca),
        punct: Color::hex(0xa9b1d6),
    }
}

pub fn dracula_palette() -> CodePalette {
    CodePalette {
        is_dark: true,
        background: Color::hex(0x282a36),
        header_bg: Color::hex(0x21222c),
        border: Color::hex(0x3c3f52),
        foreground: Color::hex(0xf8f8f2),
        header_fg: Color::hex(0x929bc2),
        line_number: Color::hex(0x6272a4),
        selection: Color::hex(0x44475a),
        caret: Color::hex(0xbd93f9),
        copy_bg: Color::hex(0x343746),
        copy_hover_bg: Color::hex(0x44475a),
        copy_fg: Color::hex(0xb8bfd9),
        keyword: Color::hex(0xff79c6),
        type_name: Color::hex(0x8be9fd),
        string: Color::hex(0xf1fa8c),
        number: Color::hex(0xbd93f9),
        comment: Color::hex(0x7484b5),
        function: Color::hex(0x50fa7b),
        attribute: Color::hex(0xffb86c),
        operator: Color::hex(0xff79c6),
        constant: Color::hex(0xbd93f9),
        property: Color::hex(0x8be9fd),
        punct: Color::hex(0xd8d8d2),
    }
}

pub fn github_light_palette() -> CodePalette {
    CodePalette {
        is_dark: false,
        background: Color::hex(0xf6f8fa),
        header_bg: Color::hex(0xedf0f4),
        border: Color::hex(0xd8dee4),
        foreground: Color::hex(0x24292f),
        header_fg: Color::hex(0x57606a),
        line_number: Color::hex(0x8c959f),
        selection: Color::hex(0x0969da).alpha(0.16),
        caret: Color::hex(0x0969da),
        copy_bg: Color::hex(0xffffff),
        copy_hover_bg: Color::hex(0xe4e9ef),
        copy_fg: Color::hex(0x57606a),
        keyword: Color::hex(0xcf222e),
        type_name: Color::hex(0x953800),
        string: Color::hex(0x0a3069),
        number: Color::hex(0x0550ae),
        comment: Color::hex(0x6e7781),
        function: Color::hex(0x8250df),
        attribute: Color::hex(0x116329),
        operator: Color::hex(0xcf222e),
        constant: Color::hex(0x0550ae),
        property: Color::hex(0x0550ae),
        punct: Color::hex(0x57606a),
    }
}

pub fn one_light_palette() -> CodePalette {
    CodePalette {
        is_dark: false,
        background: Color::hex(0xfafafa),
        header_bg: Color::hex(0xf0f0f2),
        border: Color::hex(0xe0e0e4),
        foreground: Color::hex(0x383a42),
        header_fg: Color::hex(0x696c77),
        line_number: Color::hex(0x9d9fa7),
        selection: Color::hex(0x4078f2).alpha(0.16),
        caret: Color::hex(0x4078f2),
        copy_bg: Color::hex(0xffffff),
        copy_hover_bg: Color::hex(0xe5e5e8),
        copy_fg: Color::hex(0x696c77),
        keyword: Color::hex(0xa626a4),
        type_name: Color::hex(0xc18401),
        string: Color::hex(0x50a14f),
        number: Color::hex(0x986801),
        comment: Color::hex(0x8c8e99),
        function: Color::hex(0x4078f2),
        attribute: Color::hex(0xe45649),
        operator: Color::hex(0x0184bc),
        constant: Color::hex(0x986801),
        property: Color::hex(0xe45649),
        punct: Color::hex(0x696c77),
    }
}

// ─── Curated Built-in Page Themes (3 Light + 3 Dark) ──────────────────────────

fn paper_spec() -> ThemeSpec {
    let accent = Color::hex(0x2f5bea);
    let bg = Color::hex(0xfbfbfa);
    let surface = Color::hex(0xf4f4f1);
    let ui = Theme {
        background: bg,
        surface,
        foreground: Color::hex(0x1c1e21),
        muted: Color::hex(0xebebea),
        muted_foreground: Color::hex(0x6b7280),
        border: Color::hex(0xe5e5e0),
        border_strong: Color::hex(0xcfcfc8),
        success: Color::hex(0x15803d),
        warning: Color::hex(0xb45309),
        selection: accent.alpha(0.16),
        ..Theme::light().with_accent(accent)
    };
    ThemeSpec {
        ui,
        elevated: Color::hex(0xffffff),
        heading: Color::hex(0x111318),
        heading_rule: Color::hex(0xe5e5e0),
        heading_style: HeadingStyle::Rule,
        quote_bar: Color::hex(0x94a3b8),
        quote_bg: Color::hex(0xf4f4f1).alpha(0.55),
        quote_style: QuoteStyle::Tinted,
        inline_code_fg: Color::hex(0x1e40af),
        inline_code_bg: Color::hex(0xefefec),
        link: accent,
        highlight_bg: Color::hex(0xfef08a).alpha(0.62),
        code: github_light_palette(),
        table: TablePalette {
            header_bg: Color::hex(0xf3f3ee),
            stripe_bg: Color::hex(0xf7f7f4),
            hover_bg: accent.alpha(0.035),
            border: Color::hex(0xe2e2dc),
            header_border: Color::hex(0xd4d4cc),
            grid: Color::hex(0xe8e8e2),
        },
        swatch_bg: bg,
        swatch_accent: accent,
    }
}

fn ivory_spec() -> ThemeSpec {
    // Warm editorial paper with muted amber-gold accent and clean typographic hierarchy.
    let accent = Color::hex(0xb4690e);
    let bg = Color::hex(0xfaf6ee);
    let surface = Color::hex(0xf2ecdf);
    let ui = Theme {
        background: bg,
        surface,
        foreground: Color::hex(0x2e261f),
        muted: Color::hex(0xeae2d2),
        muted_foreground: Color::hex(0x6d6256),
        border: Color::hex(0xe4dac8),
        border_strong: Color::hex(0xcfc2ab),
        success: Color::hex(0x15803d),
        warning: Color::hex(0xb45309),
        selection: accent.alpha(0.18),
        ..Theme::light().with_accent(accent)
    };
    ThemeSpec {
        ui,
        elevated: Color::hex(0xfffdf8),
        heading: Color::hex(0x1f1812),
        heading_rule: Color::hex(0xe0d5c0),
        heading_style: HeadingStyle::Clean,
        quote_bar: Color::hex(0xc27820),
        quote_bg: Color::hex(0xf2ecdf).alpha(0.45),
        quote_style: QuoteStyle::Line,
        inline_code_fg: Color::hex(0x8f4206),
        inline_code_bg: Color::hex(0xf0e7d6),
        link: Color::hex(0x9a5408),
        highlight_bg: Color::hex(0xfde68a).alpha(0.65),
        code: one_light_palette(),
        table: TablePalette {
            header_bg: Color::hex(0xf1e9da),
            stripe_bg: Color::hex(0xf6f0e4),
            hover_bg: accent.alpha(0.045),
            border: Color::hex(0xdfd4c0),
            header_border: Color::hex(0xd0c2aa),
            grid: Color::hex(0xe7decb),
        },
        swatch_bg: bg,
        swatch_accent: accent,
    }
}

fn vue_spec() -> ThemeSpec {
    // 保留装饰用的亮绿，正文中的链接和行内代码单独使用深色。
    let accent = Color::hex(0x42b983);
    let bg = Color::hex(0xffffff);
    let surface = Color::hex(0xf8f8f8);
    let ui = Theme {
        background: bg,
        surface,
        foreground: Color::hex(0x34495e),
        muted: Color::hex(0xf2f2f2),
        muted_foreground: Color::hex(0x5a6a7a),
        border: Color::hex(0xdfe2e5),
        border_strong: Color::hex(0xcbd2d9),
        success: Color::hex(0x15803d),
        warning: Color::hex(0xb45309),
        selection: accent.alpha(0.20),
        ..Theme::light().with_accent(accent)
    };
    ThemeSpec {
        ui,
        elevated: Color::hex(0xfafafa),
        heading: Color::hex(0x2c3e50),
        heading_rule: Color::hex(0xeaecef),
        heading_style: HeadingStyle::Bar,
        quote_bar: accent,
        quote_bg: accent.alpha(0.09),
        quote_style: QuoteStyle::Tinted,
        inline_code_fg: Color::hex(0xb44b00),
        inline_code_bg: Color::hex(0xeef2f5),
        link: Color::hex(0x227754),
        highlight_bg: Color::hex(0xfef08a).alpha(0.62),
        code: github_light_palette(),
        table: TablePalette {
            header_bg: Color::hex(0xf6f8fa),
            stripe_bg: Color::hex(0xfafbfc),
            hover_bg: accent.alpha(0.045),
            border: Color::hex(0xdfe2e5),
            header_border: Color::hex(0xcfd6dd),
            grid: Color::hex(0xeaecef),
        },
        swatch_bg: bg,
        swatch_accent: accent,
    }
}

fn graphite_spec() -> ThemeSpec {
    let accent = Color::hex(0x6b93ff);
    let bg = Color::hex(0x18191d);
    let surface = Color::hex(0x131418);
    let ui = Theme {
        background: bg,
        surface,
        foreground: Color::hex(0xe6e8ee),
        muted: Color::hex(0x252730),
        muted_foreground: Color::hex(0x8e93a0),
        border: Color::hex(0x2c2f3a),
        border_strong: Color::hex(0x3e4252),
        selection: accent.alpha(0.24),
        ..Theme::dark().with_accent(accent)
    };
    ThemeSpec {
        ui,
        elevated: Color::hex(0x202229),
        heading: Color::hex(0xf5f6fa),
        heading_rule: Color::hex(0x2b2e38),
        heading_style: HeadingStyle::Rule,
        quote_bar: Color::hex(0x6e7b91),
        quote_bg: Color::hex(0x1e2027),
        quote_style: QuoteStyle::Tinted,
        inline_code_fg: Color::hex(0x93c5fd),
        inline_code_bg: Color::hex(0x242731),
        link: accent,
        highlight_bg: Color::hex(0xeab308).alpha(0.26),
        code: atom_one_dark_palette(),
        table: TablePalette {
            header_bg: Color::hex(0x20222a),
            stripe_bg: Color::hex(0x1c1e25),
            hover_bg: accent.alpha(0.055),
            border: Color::hex(0x2f323f),
            header_border: Color::hex(0x3e4254),
            grid: Color::hex(0x282b36),
        },
        swatch_bg: bg,
        swatch_accent: accent,
    }
}

fn vue_dark_spec() -> ThemeSpec {
    // Pure neutral charcoal canvas, crisp ivory text, vibrant `#42b883` Vue green accents.
    let accent = Color::hex(0x42b883);
    let bg = Color::hex(0x1a1a1a);
    let surface = Color::hex(0x141416);
    let ui = Theme {
        background: bg,
        surface,
        foreground: Color::hex(0xe2e2df),
        muted: Color::hex(0x26262a),
        muted_foreground: Color::hex(0x90929a),
        border: Color::hex(0x2e2e32),
        border_strong: Color::hex(0x42424a),
        selection: accent.alpha(0.24),
        ..Theme::dark().with_accent(accent)
    };
    ThemeSpec {
        ui,
        elevated: Color::hex(0x222226),
        heading: Color::hex(0xf5f5f4),
        heading_rule: Color::hex(0x2e2e32),
        heading_style: HeadingStyle::Bar,
        quote_bar: accent,
        quote_bg: accent.alpha(0.08),
        quote_style: QuoteStyle::Tinted,
        inline_code_fg: Color::hex(0xf09348),
        inline_code_bg: Color::hex(0x262629),
        link: Color::hex(0x42d392),
        highlight_bg: Color::hex(0xeab308).alpha(0.26),
        code: github_dark_palette(),
        table: TablePalette {
            header_bg: Color::hex(0x222226),
            stripe_bg: Color::hex(0x1e1e21),
            hover_bg: accent.alpha(0.055),
            border: Color::hex(0x303036),
            header_border: Color::hex(0x414149),
            grid: Color::hex(0x29292e),
        },
        swatch_bg: bg,
        swatch_accent: accent,
    }
}

fn midnight_spec() -> ThemeSpec {
    // Calm deep blue-slate dark theme inspired by Tokyo Night for long night sessions.
    let accent = Color::hex(0x7aa2f7);
    let bg = Color::hex(0x161925);
    let surface = Color::hex(0x11141f);
    let ui = Theme {
        background: bg,
        surface,
        foreground: Color::hex(0xd8dee9),
        muted: Color::hex(0x23283b),
        muted_foreground: Color::hex(0x8b95b0),
        border: Color::hex(0x282e42),
        border_strong: Color::hex(0x3b435e),
        selection: accent.alpha(0.24),
        ..Theme::dark().with_accent(accent)
    };
    ThemeSpec {
        ui,
        elevated: Color::hex(0x1d2130),
        heading: Color::hex(0xeef2ff),
        heading_rule: Color::hex(0x282e42),
        heading_style: HeadingStyle::Clean,
        quote_bar: accent,
        quote_bg: Color::hex(0x1c2132),
        quote_style: QuoteStyle::Tinted,
        inline_code_fg: Color::hex(0x7dcfff),
        inline_code_bg: Color::hex(0x21273a),
        link: accent,
        highlight_bg: Color::hex(0xe0af68).alpha(0.24),
        code: tokyo_night_palette(),
        table: TablePalette {
            header_bg: Color::hex(0x1c2131),
            stripe_bg: Color::hex(0x191d2b),
            hover_bg: accent.alpha(0.06),
            border: Color::hex(0x2a3147),
            header_border: Color::hex(0x3a435f),
            grid: Color::hex(0x242a3d),
        },
        swatch_bg: bg,
        swatch_accent: accent,
    }
}

// ─── Custom Theme & Code Theme Package Parsers (Theme Market Ready) ───────────

pub(crate) fn parse_custom_theme(stem: &str, text: &str, registry: &ThemeRegistry) -> Option<ThemeEntry> {
    let mut base = None;
    let mut name: Option<String> = None;
    let mut name_zh: Option<String> = None;
    let mut author: Option<String> = None;
    let mut default_code_override: Option<CodeThemeKey> = None;
    let mut heading_style_override: Option<HeadingStyle> = None;
    let mut quote_style_override: Option<QuoteStyle> = None;
    let mut overrides: Vec<(&str, &str)> = Vec::new();
    let mut background = None;

    for raw_line in text.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
            continue;
        }
        let Some((k, v)) = trimmed.split_once('=') else {
            continue;
        };
        let key = k.trim();
        let val = strip_inline_comment(v.trim());
        match key.to_ascii_lowercase().as_str() {
            "base" => {
                if let Some(b) = BuiltinTheme::from_id_str(val) {
                    base = Some(b);
                }
            }
            "name" | "name_en" => {
                if !val.is_empty() {
                    name = Some(val.to_owned());
                }
            }
            "name_zh" => {
                if !val.is_empty() {
                    name_zh = Some(val.to_owned());
                }
            }
            "author" => {
                if !val.is_empty() {
                    author = Some(val.to_owned());
                }
            }
            "default_code_theme" | "code_theme" => {
                let parsed = CodeThemeKey::from_config_value(val);
                if parsed != CodeThemeKey::FollowPage {
                    default_code_override = Some(parsed);
                }
            }
            "heading_style" => {
                heading_style_override = HeadingStyle::from_str(val);
            }
            "quote_style" => {
                quote_style_override = QuoteStyle::from_str(val);
            }
            "background" => {
                if let Some(color) = parse_hex_color(val) {
                    background = Some(color);
                }
            }
            _ => overrides.push((key, val)),
        }
    }

    let mut valid = base.is_some() || name.is_some() || name_zh.is_some() || default_code_override.is_some() || heading_style_override.is_some() || quote_style_override.is_some() || background.is_some();
    let base = base.unwrap_or(BuiltinTheme::Paper);
    let mut spec = base.spec();
    if let Some(color) = background {
        spec.ui.background = color;
        spec.swatch_bg = color;
    }
    let actual_is_dark = spec.ui.is_dark();
    // 加载时先确定代码底色和高亮方案，再叠加页面包里的局部颜色。
    let default_code_theme = if let Some(entry) = default_code_override.as_ref().and_then(|key| registry.find_code(key)) {
        spec.code = entry.palette;
        entry.key.clone()
    } else if actual_is_dark != base.is_dark() {
        let code = if actual_is_dark { BuiltinCodeTheme::AtomOneDark } else { BuiltinCodeTheme::GitHubLight };
        spec.code = code.palette();
        CodeThemeKey::Builtin(code)
    } else {
        CodeThemeKey::Builtin(base.default_code_theme())
    };
    if let Some(hs) = heading_style_override {
        spec.heading_style = hs;
    }
    if let Some(qs) = quote_style_override {
        spec.quote_style = qs;
    }

    let mut accent_override: Option<Color> = None;
    for (key, val) in overrides {
        let Some(color) = parse_hex_color(val) else {
            continue;
        };
        match key.to_ascii_lowercase().as_str() {
            "surface" => spec.ui.surface = color,
            "elevated" => spec.elevated = color,
            "foreground" => spec.ui.foreground = color,
            "muted" => spec.ui.muted = color,
            "muted_foreground" => spec.ui.muted_foreground = color,
            "border" => spec.ui.border = color,
            "border_strong" => spec.ui.border_strong = color,
            "accent" => accent_override = Some(color),
            "heading" => spec.heading = color,
            "heading_rule" => spec.heading_rule = color,
            "quote_bar" => spec.quote_bar = color,
            "quote_bg" => spec.quote_bg = color,
            "inline_code_fg" => spec.inline_code_fg = color,
            "inline_code_bg" => spec.inline_code_bg = color,
            "link" => spec.link = color,
            "highlight_bg" => spec.highlight_bg = color.alpha(0.28),
            "code_bg" => {
                spec.code.background = color;
                spec.code.is_dark = is_color_dark(color);
            }
            "code_header_bg" => spec.code.header_bg = color,
            "code_border" => spec.code.border = color,
            "code_fg" | "code_foreground" => spec.code.foreground = color,
            "code_keyword" => spec.code.keyword = color,
            "code_type" => spec.code.type_name = color,
            "code_string" => spec.code.string = color,
            "code_number" => spec.code.number = color,
            "code_comment" => spec.code.comment = color,
            "code_function" => spec.code.function = color,
            "code_attribute" => spec.code.attribute = color,
            "code_operator" => spec.code.operator = color,
            "code_constant" => spec.code.constant = color,
            "code_property" => spec.code.property = color,
            "code_punct" => spec.code.punct = color,
            "table_header_bg" => spec.table.header_bg = color,
            "table_stripe_bg" => spec.table.stripe_bg = color,
            "table_border" => {
                spec.table.border = color;
                spec.table.header_border = color;
            }
            "table_grid" => spec.table.grid = color,
            _ => continue,
        }
        valid = true;
    }
    if !valid {
        return None;
    }

    if let Some(accent) = accent_override {
        spec.ui = spec.ui.with_accent(accent);
        spec.ui.selection = accent.alpha(if actual_is_dark { 0.24 } else { 0.18 });
        spec.table.hover_bg = accent.alpha(if actual_is_dark { 0.055 } else { 0.04 });
        spec.swatch_accent = accent;
    }

    let label_en = name.unwrap_or_else(|| stem.to_owned());
    let label_zh = name_zh.unwrap_or_else(|| label_en.clone());
    Some(ThemeEntry {
        key: ThemeKey::Custom(stem.to_owned()),
        short_zh: label_zh.clone(),
        short_en: label_en.clone(),
        name_zh: label_zh,
        name_en: label_en,
        author,
        is_dark: actual_is_dark,
        is_custom: true,
        default_code_theme,
        spec,
    })
}

pub(crate) fn parse_custom_code_theme(stem: &str, text: &str) -> Option<CodeThemeEntry> {
    let mut base = None;
    let mut name: Option<String> = None;
    let mut name_zh: Option<String> = None;
    let mut author: Option<String> = None;
    let mut overrides: Vec<(&str, &str)> = Vec::new();

    for raw_line in text.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
            continue;
        }
        let Some((k, v)) = trimmed.split_once('=') else {
            continue;
        };
        let key = k.trim();
        let val = strip_inline_comment(v.trim());
        match key.to_ascii_lowercase().as_str() {
            "base" => {
                if let Some(b) = BuiltinCodeTheme::from_id_str(val) {
                    base = Some(b);
                }
            }
            "name" | "name_en" => {
                if !val.is_empty() {
                    name = Some(val.to_owned());
                }
            }
            "name_zh" => {
                if !val.is_empty() {
                    name_zh = Some(val.to_owned());
                }
            }
            "author" => {
                if !val.is_empty() {
                    author = Some(val.to_owned());
                }
            }
            _ => overrides.push((key, val)),
        }
    }

    let mut valid = base.is_some() || name.is_some() || name_zh.is_some();
    let mut palette = base.unwrap_or(BuiltinCodeTheme::AtomOneDark).palette();
    let mut selection = None;
    for (key, val) in overrides {
        let Some(color) = parse_hex_color(val) else {
            continue;
        };
        match key.to_ascii_lowercase().as_str() {
            "background" | "code_bg" => {
                palette.background = color;
                palette.is_dark = is_color_dark(color);
            }
            "header_bg" | "code_header_bg" => palette.header_bg = color,
            "border" | "code_border" => palette.border = color,
            "foreground" | "plain" | "code_fg" => palette.foreground = color,
            "header_fg" => palette.header_fg = color,
            "line_number" => palette.line_number = color,
            "selection" => selection = Some(color),
            "caret" => palette.caret = color,
            "copy_bg" => palette.copy_bg = color,
            "copy_hover_bg" => palette.copy_hover_bg = color,
            "copy_fg" => palette.copy_fg = color,
            "keyword" | "code_keyword" => palette.keyword = color,
            "type" | "type_name" | "code_type" => palette.type_name = color,
            "string" | "code_string" => palette.string = color,
            "number" | "code_number" => palette.number = color,
            "comment" | "code_comment" => palette.comment = color,
            "function" | "code_function" => palette.function = color,
            "attribute" | "code_attribute" => palette.attribute = color,
            "operator" | "code_operator" => palette.operator = color,
            "constant" | "code_constant" => palette.constant = color,
            "property" | "code_property" => palette.property = color,
            "punct" | "punctuation" | "code_punct" => palette.punct = color,
            _ => continue,
        }
        valid = true;
    }
    if !valid {
        return None;
    }
    if let Some(color) = selection {
        palette.selection = color.alpha(if palette.is_dark { 0.45 } else { 0.2 });
    }

    let label_en = name.unwrap_or_else(|| stem.to_owned());
    let label_zh = name_zh.unwrap_or_else(|| label_en.clone());
    Some(CodeThemeEntry {
        key: CodeThemeKey::Custom(stem.to_owned()),
        name_zh: label_zh,
        name_en: label_en,
        author,
        is_custom: true,
        palette,
    })
}

fn is_color_dark(c: Color) -> bool {
    0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b < 0.45
}

/// Strips trailing `# ...` or `; ...` inline comments preceded by whitespace while preserving
/// leading `#rrggbb` hex color literals.
fn strip_inline_comment(val: &str) -> &str {
    let bytes = val.as_bytes();
    for i in 1..bytes.len() {
        if matches!(bytes[i], b'#' | b';') && bytes[i - 1].is_ascii_whitespace() {
            return val[..i].trim_end();
        }
    }
    val
}

pub fn ensure_themes_readme(dir: &Path) {
    let readme = dir.join("README.txt");
    if readme.exists() {
        return;
    }
    let sample = "\
# Vellir Custom Themes & Code Themes
#
# Place `*.theme` (page themes) or `*.code-theme` (code block themes) in this folder,
# or click 'Import Theme...' / 'Refresh' in Appearance (Cmd+,).
# Only override the keys you want; omitted keys inherit automatically from `base`.
#
# Page Theme Example (`my-mint.theme`):
#   name = My Mint
#   name_zh = 我的薄荷
#   author = Your Name
#   base = vue                # paper | ivory | vue | graphite | vue-dark | midnight
#   default_code_theme = github-light   # or atom-one-dark | github-dark | tokyo-night | dracula | one-light
#   heading_style = bar       # rule | bar | clean
#   quote_style = tinted      # tinted | line
#   background = #f8fbf9
#   surface = #eff6f2
#   elevated = #ffffff
#   foreground = #243442
#   accent = #2f9e6f
#   heading = #1a2c38
#   quote_bar = #2f9e6f
#   link = #288a60
#   inline_code_fg = #247855
#   inline_code_bg = #e9f5ef
#
# Code Theme Example (`my-ocean.code-theme`):
#   name = My Ocean Dark
#   base = atom-one-dark      # atom-one-dark | github-dark | tokyo-night | dracula | github-light | one-light
#   background = #1b2230
#   header_bg = #151b26
#   border = #293245
#   foreground = #dce3f0
#   keyword = #c792ea
#   function = #82aaff
#   string = #c3e88d
#   type_name = #ffcb6b
#   number = #f78c6c
#   comment = #676e95
#   operator = #89ddff
#   property = #f07178
";
    #[cfg(windows)]
    let sample = sample.replace("Cmd+,", "Ctrl+,");
    let _ = std::fs::write(readme, sample);
}

pub fn parse_hex_color(raw: &str) -> Option<Color> {
    let hex = raw.trim().strip_prefix('#').unwrap_or(raw.trim());
    if hex.len() != 6 {
        return None;
    }
    let val = u32::from_str_radix(hex, 16).ok()?;
    Some(Color::hex(val))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_theme_inherits_base_and_applies_overrides() {
        let content = r#"
            # Custom emerald tweak
            name = My Mint
            base = vue
            heading_style = clean
            default_code_theme = atom-one-dark
            background = #f8fbf9
            accent = #2f9e6f
            invalid_color = not-hex
        "#;
        let entry = parse_custom_theme("my-mint", content, &ThemeRegistry::new()).expect("custom theme parses");
        assert_eq!(entry.name_en, "My Mint");
        assert!(!entry.is_dark);
        assert_eq!(entry.spec.heading_style, HeadingStyle::Clean);
        assert_eq!(
            entry.default_code_theme,
            CodeThemeKey::Builtin(BuiltinCodeTheme::AtomOneDark)
        );
        assert_eq!(entry.spec.ui.background, Color::hex(0xf8fbf9));
        assert_eq!(entry.spec.swatch_accent, Color::hex(0x2f9e6f));
        assert_eq!(entry.spec.heading, vue_spec().heading);
        assert_ne!(
            BuiltinTheme::Paper.spec().table.stripe_bg,
            BuiltinTheme::Paper.spec().ui.background
        );
    }

    #[test]
    fn custom_code_theme_parses_and_merges_with_light_page() {
        let content = "\
name = Nord Code
base = atom-one-dark
background = #2e3440
keyword = #81a1c1
";
        let code = parse_custom_code_theme("nord", content).expect("code theme parses");
        assert!(code.palette.is_dark);
        assert_eq!(code.palette.background, Color::hex(0x2e3440));
        assert_eq!(code.palette.keyword, Color::hex(0x81a1c1));
        assert_eq!(code.palette.string, atom_one_dark_palette().string);

        let mut reg = ThemeRegistry::new();
        reg.code_entries.push(code);
        let spec = reg.resolve_active_with_code(
            &ThemeKey::Builtin(BuiltinTheme::Paper),
            &ThemeKey::Builtin(BuiltinTheme::Graphite),
            &CodeThemeKey::Custom("nord".to_owned()),
            &CodeThemeKey::FollowPage,
            AppearanceMode::Light,
            false,
        );
        assert!(!spec.ui.is_dark());
        assert!(spec.code.is_dark);
        assert_eq!(spec.code.background, Color::hex(0x2e3440));
    }

    #[test]
    fn theme_key_roundtrips_builtin_and_custom() {
        let k1 = ThemeKey::Builtin(BuiltinTheme::Vue);
        assert_eq!(
            ThemeKey::from_config_value(&k1.to_config_value(), BuiltinTheme::Paper),
            k1
        );
        let k2 = ThemeKey::Custom("studio".to_owned());
        assert_eq!(
            ThemeKey::from_config_value(&k2.to_config_value(), BuiltinTheme::Paper),
            k2
        );

        let ck1 = CodeThemeKey::Builtin(BuiltinCodeTheme::AtomOneDark);
        assert_eq!(CodeThemeKey::from_config_value(&ck1.to_config_value()), ck1);
        let ck2 = CodeThemeKey::FollowPage;
        assert_eq!(CodeThemeKey::from_config_value(&ck2.to_config_value()), ck2);
    }

    #[test]
    fn small_text_contrasts_with_its_background() {
        let luminance = |c: Color| {
            let [r, g, b] = [c.r, c.g, c.b].map(|v| {
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            });
            0.2126 * r + 0.7152 * g + 0.0722 * b
        };
        let contrast = |fg: Color, bg: Color| {
            let (a, b) = (luminance(fg), luminance(bg));
            (a.max(b) + 0.05) / (a.min(b) + 0.05)
        };
        for builtin in BuiltinTheme::ALL {
            let spec = builtin.spec();
            let ui = spec.ui;
            for (name, fg, bg) in [
                ("muted_fg/bg", ui.muted_foreground, ui.background),
                ("link/bg", spec.link, ui.background),
                ("inline_code", spec.inline_code_fg, spec.inline_code_bg),
                ("success/bg", ui.success, ui.background),
                ("warning/bg", ui.warning, ui.background),
            ] {
                assert_eq!(fg.a, 1.0);
                let ratio = contrast(fg, bg);
                assert!(ratio >= 4.5, "{builtin:?} {name} contrast {ratio:.2} < 4.5");
            }
            for kind in [
                CalloutKind::Note,
                CalloutKind::Tip,
                CalloutKind::Important,
                CalloutKind::Warning,
                CalloutKind::Caution,
            ] {
                let accent = callout_accent_color(kind, ui);
                let tinted = ui.background.mix(accent, 0.10);
                let ratio = contrast(accent, tinted);
                assert!(ratio >= 4.5, "{builtin:?} callout {kind:?} contrast {ratio:.2} < 4.5");
            }
            let controls = crate::ui::control_surface_theme(ui);
            assert!(
                luminance(controls.surface) > luminance(controls.muted),
                "{builtin:?} segmented active surface should be brighter than muted track"
            );
        }
    }

    #[test]
    fn light_pages_default_to_light_code_and_dark_pages_default_to_dark_code() {
        for b in BuiltinTheme::ALL {
            assert_eq!(b.is_dark(), b.default_code_theme().is_dark());
            assert_eq!(b.is_dark(), b.spec().code.is_dark);
        }
    }

    #[test]
    fn custom_theme_strips_inline_comments_and_infers_dark_from_background() {
        let src = "\
name = Mint Sample # display name
base = vue                # paper | ivory | vue | graphite | vue-dark | midnight
accent = #2f9e6f          # primary accent
";
        let entry = parse_custom_theme("mint", src, &ThemeRegistry::new()).unwrap();
        assert_eq!(entry.name_en, "Mint Sample");
        assert!(!entry.is_dark);
        assert_eq!(entry.spec.ui.background, BuiltinTheme::Vue.spec().ui.background);

        let dark_src = "base = paper\nbackground = #1a1b26 ; dark override\n";
        let dark_entry = parse_custom_theme("night", dark_src, &ThemeRegistry::new()).unwrap();
        assert!(dark_entry.is_dark);
    }

    /// 页面继承基础方案，明确指定的代码主题优先于页面底色，局部颜色最后生效。
    #[test]
    fn custom_page_merges_default_code_theme_before_overrides() {
        let dir = tempfile::tempdir().unwrap();
        let mut registry = ThemeRegistry::new();
        for base in BuiltinTheme::ALL {
            let entry = parse_custom_theme("test", &format!("base = {}", base.id_str()), &registry).unwrap();
            assert_eq!(entry.spec.code, base.spec().code);
            assert_eq!(entry.default_code_theme, CodeThemeKey::Builtin(base.default_code_theme()));
        }
        std::fs::create_dir(dir.path().join("code")).unwrap();
        std::fs::write(dir.path().join("code/nord.code-theme"), "name = Old").unwrap();
        std::fs::write(dir.path().join("nord.code-theme"), "name = Nord\nbase = dracula\nnumber = #112233").unwrap();
        std::fs::write(dir.path().join("mint.theme"), "code_keyword = #123456\nbase = paper\ndefault_code_theme = custom:nord").unwrap();
        assert_eq!(registry.reload_custom_themes(dir.path()), 2);
        let light = ThemeKey::Custom("mint".to_owned());
        let dark = ThemeKey::Builtin(BuiltinTheme::Graphite);
        let missing = CodeThemeKey::Custom("removed".to_owned());
        for key in [&CodeThemeKey::FollowPage, &missing] {
            let spec = registry.resolve_active_with_code(&light, &dark, key, &CodeThemeKey::FollowPage, AppearanceMode::System, false);
            assert_eq!(spec.code, CodePalette { keyword: Color::hex(0x123456), number: Color::hex(0x112233), ..dracula_palette() });
            assert_eq!(registry.effective_code_theme_name(key, registry.resolve_page(&light, BuiltinTheme::Paper), Locale::En), "Nord");
        }
        let explicit = CodeThemeKey::Builtin(BuiltinCodeTheme::OneLight);
        let spec = registry.resolve_active_with_code(&light, &dark, &explicit, &CodeThemeKey::FollowPage, AppearanceMode::Light, false);
        assert_eq!(spec.code, one_light_palette());
        std::fs::remove_file(dir.path().join("code/nord.code-theme")).unwrap();
        std::fs::remove_file(dir.path().join("nord.code-theme")).unwrap();
        assert_eq!(registry.reload_custom_themes(dir.path()), 1);
        assert_eq!(registry.effective_code_theme_name(&missing, registry.resolve_page(&light, BuiltinTheme::Paper), Locale::En), "GitHub Light");
        assert_eq!(registry.find(&light).unwrap().spec.code, CodePalette { keyword: Color::hex(0x123456), ..github_light_palette() });
        let dark_page = registry.resolve_page(&ThemeKey::Custom("removed".to_owned()), BuiltinTheme::Graphite);
        assert_eq!(dark_page.spec.code, atom_one_dark_palette());
        assert_eq!(registry.effective_code_theme_name(&missing, dark_page, Locale::En), "Atom One Dark");
    }

    /// 选区透明度取决于最终背景色，与配置顺序无关。
    #[test]
    fn custom_code_selection_uses_final_background() {
        let first = parse_custom_code_theme("test", "selection = #123456\nbackground = #ffffff").unwrap();
        let last = parse_custom_code_theme("test", "background = #ffffff\nselection = #123456").unwrap();
        assert_eq!(first.palette.selection, last.palette.selection);
        assert_eq!(first.palette.selection, Color::hex(0x123456).alpha(0.2));
    }
}
