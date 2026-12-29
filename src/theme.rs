//! Modern minimalist theme & typography engine for Vellir.
//!
//! - 4 curated built-in themes (2 Light + 2 Dark): Paper, Vue, Graphite, Vue Dark.
//! - Data-driven `ThemeRegistry` with built-in support for user custom `*.theme` files
//!   using zero-dependency `key = value` inheritance (`base = paper | vue | graphite | vue-dark`).
//! - Hot-path rendering consumes only `ThemeSpec` and `TypographyConfig` (`Copy` stack structs,
//!   zero heap allocations, zero relayout on theme switch).

use std::path::Path;

use cpui::{Appearance, Color, Theme};

use crate::i18n::Locale;
use crate::markdown::CalloutKind;

/// Unified accent color for Obsidian / GitHub Callouts across editor, PDF, and HTML export.
pub fn callout_accent_color(kind: CalloutKind, theme: Theme) -> Color {
    match kind {
        CalloutKind::Note => theme.accent,
        CalloutKind::Tip => theme.success,
        CalloutKind::Important => Color::hex(0xa855f7),
        CalloutKind::Warning => theme.warning,
        CalloutKind::Caution => theme.danger,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BuiltinTheme {
    Paper,
    Vue,
    Graphite,
    VueDark,
}

impl BuiltinTheme {
    pub const ALL: [Self; 4] = [Self::Paper, Self::Vue, Self::Graphite, Self::VueDark];

    pub fn id_str(self) -> &'static str {
        match self {
            Self::Paper => "paper",
            Self::Vue => "vue",
            Self::Graphite => "graphite",
            Self::VueDark => "vue-dark",
        }
    }

    pub fn from_id_str(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "paper" => Some(Self::Paper),
            "vue" => Some(Self::Vue),
            "graphite" => Some(Self::Graphite),
            "vue-dark" | "vuedark" | "vue_dark" => Some(Self::VueDark),
            _ => None,
        }
    }

    pub fn is_dark(self) -> bool {
        matches!(self, Self::Graphite | Self::VueDark)
    }

    pub fn label(self, locale: Locale) -> &'static str {
        match (self, locale) {
            (Self::Paper, Locale::ZhCn) => "纸白 Paper",
            (Self::Paper, Locale::En) => "Paper",
            (Self::Vue, Locale::ZhCn) => "翠绿 Vue",
            (Self::Vue, Locale::En) => "Vue",
            (Self::Graphite, Locale::ZhCn) => "石墨 Graphite",
            (Self::Graphite, Locale::En) => "Graphite",
            (Self::VueDark, Locale::ZhCn) => "深翠 Vue Dark",
            (Self::VueDark, Locale::En) => "Vue Dark",
        }
    }

    pub fn spec(self) -> ThemeSpec {
        match self {
            Self::Paper => paper_spec(),
            Self::Vue => vue_spec(),
            Self::Graphite => graphite_spec(),
            Self::VueDark => vue_dark_spec(),
        }
    }
}

/// Identifies either a curated built-in theme or a user-supplied custom `.theme` file.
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

/// Low-saturation, theme-matched syntax highlighting palette (`Copy`, zero runtime allocation).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CodePalette {
    pub background: Color,
    pub header_bg: Color,
    pub border: Color,
    pub keyword: Color,
    pub type_name: Color,
    pub string: Color,
    pub number: Color,
    pub comment: Color,
    pub function: Color,
    pub attribute: Color,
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
    pub quote_bar: Color,
    pub quote_bg: Color,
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
    pub is_dark: bool,
    pub is_custom: bool,
    pub spec: ThemeSpec,
}

impl ThemeEntry {
    pub fn display_name(&self, locale: Locale) -> &str {
        match locale {
            Locale::ZhCn => &self.name_zh,
            Locale::En => &self.name_en,
        }
    }
}

/// Registry owning the 4 built-in themes plus any user custom `.theme` files.
#[derive(Debug, Clone)]
pub struct ThemeRegistry {
    entries: Vec<ThemeEntry>,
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
                is_dark: b.is_dark(),
                is_custom: false,
                spec: b.spec(),
            })
            .collect();
        Self { entries }
    }

    pub fn entries(&self) -> &[ThemeEntry] {
        &self.entries
    }

    pub fn find(&self, key: &ThemeKey) -> Option<&ThemeEntry> {
        self.entries.iter().find(|e| &e.key == key)
    }

    #[cfg(target_os = "macos")]
    pub fn index_of(&self, key: &ThemeKey) -> Option<usize> {
        self.entries.iter().position(|e| &e.key == key)
    }

    pub fn resolve_key(&self, key: &ThemeKey, fallback: BuiltinTheme) -> ThemeSpec {
        self.find(key)
            .map(|e| e.spec)
            .unwrap_or_else(|| fallback.spec())
    }

    /// Resolves the active `ThemeSpec` given user preferences and current OS dark mode state.
    pub fn resolve_active(
        &self,
        light_key: &ThemeKey,
        dark_key: &ThemeKey,
        appearance: AppearanceMode,
        system_is_dark: bool,
    ) -> ThemeSpec {
        let want_dark = match appearance {
            AppearanceMode::System => system_is_dark,
            AppearanceMode::Light => false,
            AppearanceMode::Dark => true,
        };
        if want_dark {
            self.resolve_key(dark_key, BuiltinTheme::Graphite)
        } else {
            self.resolve_key(light_key, BuiltinTheme::Paper)
        }
    }

    /// Loads (or reloads) custom `*.theme` files from `dir` without any third-party parser crate.
    /// Invalid files or lines degrade gracefully to their `base` theme.
    pub fn reload_custom_themes(&mut self, dir: &Path) -> usize {
        self.entries.retain(|e| !e.is_custom);
        let Ok(read_dir) = std::fs::read_dir(dir) else {
            return 0;
        };
        let mut files: Vec<_> = read_dir
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                p.is_file()
                    && p.extension()
                        .and_then(|s| s.to_str())
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("theme"))
            })
            .collect();
        files.sort();

        let mut loaded = 0usize;
        for path in files {
            let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            if let Some(entry) = parse_custom_theme(stem, &text) {
                self.entries.push(entry);
                loaded += 1;
            }
        }
        loaded
    }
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

/// Stack-copied typography & writing-flow settings consumed directly by `EditorView`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TypographyConfig {
    pub column_width: ColumnWidth,
    pub line_spacing: LineSpacing,
    pub focus_mode: bool,
    pub typewriter_mode: bool,
}

impl Default for TypographyConfig {
    fn default() -> Self {
        Self {
            column_width: ColumnWidth::Standard,
            line_spacing: LineSpacing::Comfortable,
            focus_mode: false,
            typewriter_mode: false,
        }
    }
}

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
        selection: accent.alpha(0.16),
        ..Theme::light().with_accent(accent)
    };
    ThemeSpec {
        ui,
        elevated: Color::hex(0xffffff),
        heading: Color::hex(0x111318),
        heading_rule: Color::hex(0xe5e5e0),
        quote_bar: Color::hex(0x94a3b8),
        quote_bg: Color::hex(0xf4f4f1).alpha(0.55),
        inline_code_fg: Color::hex(0x1e40af),
        inline_code_bg: Color::hex(0xefefec),
        link: accent,
        highlight_bg: Color::hex(0xfef08a).alpha(0.62),
        code: CodePalette {
            background: Color::hex(0xf5f5f3),
            header_bg: Color::hex(0xeeeeea),
            border: Color::hex(0xe4e4de),
            keyword: Color::hex(0x6d28d9),
            type_name: Color::hex(0x0369a1),
            string: Color::hex(0x15803d),
            number: Color::hex(0xb45309),
            comment: Color::hex(0x8892a0),
            function: Color::hex(0x1d4ed8),
            attribute: Color::hex(0xbe185d),
            punct: Color::hex(0x6b7280),
        },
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
        muted_foreground: Color::hex(0x708090),
        border: Color::hex(0xdfe2e5),
        border_strong: Color::hex(0xcbd2d9),
        selection: accent.alpha(0.20),
        ..Theme::light().with_accent(accent)
    };
    ThemeSpec {
        ui,
        elevated: Color::hex(0xfafafa),
        heading: Color::hex(0x2c3e50),
        heading_rule: Color::hex(0xeaecef),
        quote_bar: accent,
        quote_bg: accent.alpha(0.09),
        inline_code_fg: Color::hex(0xb44b00),
        inline_code_bg: Color::hex(0xf8f8f8),
        link: Color::hex(0x227754),
        highlight_bg: accent.alpha(0.22),
        code: CodePalette {
            background: Color::hex(0xf8f8f8),
            header_bg: Color::hex(0xf2f2f2),
            border: Color::hex(0xe6e8eb),
            keyword: Color::hex(0x7c3aed),
            type_name: Color::hex(0x0e7490),
            string: Color::hex(0x2e8b57),
            number: Color::hex(0xd96000),
            comment: Color::hex(0x8c9aa6),
            function: Color::hex(0x2973b7),
            attribute: Color::hex(0xc02668),
            punct: Color::hex(0x708090),
        },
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
        quote_bar: Color::hex(0x6e7b91),
        quote_bg: Color::hex(0x1e2027),
        inline_code_fg: Color::hex(0x93c5fd),
        inline_code_bg: Color::hex(0x242731),
        link: accent,
        highlight_bg: Color::hex(0xeab308).alpha(0.26),
        code: CodePalette {
            background: Color::hex(0x1d1f25),
            header_bg: Color::hex(0x24262e),
            border: Color::hex(0x2e313c),
            keyword: Color::hex(0xc084fc),
            type_name: Color::hex(0x38bdf8),
            string: Color::hex(0x86efac),
            number: Color::hex(0xfdba74),
            comment: Color::hex(0x737a88),
            function: Color::hex(0x7aa2f7),
            attribute: Color::hex(0xf472b6),
            punct: Color::hex(0x8e93a0),
        },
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
    // Official Vue 3 / VitePress Dark palette: pure neutral charcoal canvas (no muddy green tint),
    // crisp ivory text, vibrant `#42b883` Vue green accents, warm orange inline code.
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
        quote_bar: accent,
        quote_bg: accent.alpha(0.08),
        inline_code_fg: Color::hex(0xf09348),
        inline_code_bg: Color::hex(0x262629),
        link: Color::hex(0x42d392),
        highlight_bg: accent.alpha(0.24),
        code: CodePalette {
            background: Color::hex(0x202023),
            header_bg: Color::hex(0x26262a),
            border: Color::hex(0x303036),
            keyword: Color::hex(0xc4b5fd),
            type_name: Color::hex(0x67e8f9),
            string: Color::hex(0x42d392),
            number: Color::hex(0xfdba74),
            comment: Color::hex(0x767880),
            function: Color::hex(0x7aa2f7),
            attribute: Color::hex(0xf472b6),
            punct: Color::hex(0x90929a),
        },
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

fn parse_custom_theme(stem: &str, text: &str) -> Option<ThemeEntry> {
    let mut base = BuiltinTheme::Paper;
    let mut name: Option<String> = None;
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
        if key.eq_ignore_ascii_case("base") {
            if let Some(b) = BuiltinTheme::from_id_str(val) {
                base = b;
            }
        } else if key.eq_ignore_ascii_case("name") {
            if !val.is_empty() {
                name = Some(val.to_owned());
            }
        } else {
            overrides.push((key, val));
        }
    }

    let mut spec = base.spec();
    let mut accent_override: Option<Color> = None;
    for (key, val) in overrides {
        let Some(color) = parse_hex_color(val) else {
            continue;
        };
        match key.to_ascii_lowercase().as_str() {
            "background" => {
                spec.ui.background = color;
                spec.swatch_bg = color;
            }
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
            "code_bg" => spec.code.background = color,
            "code_header_bg" => spec.code.header_bg = color,
            "code_border" => spec.code.border = color,
            "code_keyword" => spec.code.keyword = color,
            "code_type" => spec.code.type_name = color,
            "code_string" => spec.code.string = color,
            "code_number" => spec.code.number = color,
            "code_comment" => spec.code.comment = color,
            "code_function" => spec.code.function = color,
            "code_attribute" => spec.code.attribute = color,
            "table_header_bg" => spec.table.header_bg = color,
            "table_stripe_bg" => spec.table.stripe_bg = color,
            "table_border" => {
                spec.table.border = color;
                spec.table.header_border = color;
            }
            "table_grid" => spec.table.grid = color,
            _ => {}
        }
    }

    let actual_is_dark = spec.ui.is_dark();
    if let Some(accent) = accent_override {
        spec.ui = spec.ui.with_accent(accent);
        spec.ui.selection = accent.alpha(if actual_is_dark { 0.24 } else { 0.18 });
        spec.table.hover_bg = accent.alpha(if actual_is_dark { 0.055 } else { 0.04 });
        spec.swatch_accent = accent;
    }

    let label = name.unwrap_or_else(|| stem.to_owned());
    Some(ThemeEntry {
        key: ThemeKey::Custom(stem.to_owned()),
        name_zh: label.clone(),
        name_en: label,
        is_dark: actual_is_dark,
        is_custom: true,
        spec,
    })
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
# Vellir Custom Themes
#
# Create any `*.theme` file in this folder, then click 'Refresh' in Appearance (Cmd+,).
# Only override the keys you want; omitted keys inherit automatically from `base`.
#
# Example (`my-mint.theme`):
#   name = My Mint
#   base = vue                # paper | vue | graphite | vue-dark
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
#   code_bg = #f3f8f5
#   code_header_bg = #e8f2ec
#   table_header_bg = #eef5f1
#   table_stripe_bg = #f6faf8
#   table_border = #dce7e1
#   table_grid = #e5efe9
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
            background = #f8fbf9
            accent = #2f9e6f
            invalid_color = not-hex
        "#;
        let entry = parse_custom_theme("my-mint", content).expect("custom theme parses");
        assert_eq!(entry.name_en, "My Mint");
        assert!(!entry.is_dark);
        assert_eq!(entry.spec.ui.background, Color::hex(0xf8fbf9));
        assert_eq!(entry.spec.swatch_accent, Color::hex(0x2f9e6f));
        // Inherited heading color from Vue base
        assert_eq!(entry.spec.heading, vue_spec().heading);
        // Built-in Paper stripe must differ from canvas background cleanly
        assert_ne!(
            BuiltinTheme::Paper.spec().table.stripe_bg,
            BuiltinTheme::Paper.spec().ui.background
        );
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
    }

    // 按实际相邻背景的相对亮度验证小字对比度，避免装饰色覆盖正文样式。
    #[test]
    fn small_text_contrasts_with_its_background() {
        let luminance = |c: Color| {
            let [r, g, b] = [c.r, c.g, c.b].map(|v| if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            });
            0.2126 * r + 0.7152 * g + 0.0722 * b
        };
        let paper = paper_spec().ui;
        let graphite = graphite_spec().ui;
        let vue = vue_spec();
        for (fg, bg) in [
            (paper.muted_foreground, paper.background),
            (graphite.muted_foreground, graphite.background),
            (vue.link, vue.ui.background),
            (vue.inline_code_fg, vue.inline_code_bg),
        ] {
            let (a, b) = (luminance(fg), luminance(bg));
            assert_eq!(fg.a, 1.0);
            assert!((a.max(b) + 0.05) / (a.min(b) + 0.05) >= 4.5);
        }
    }

    #[test]
    fn custom_theme_strips_inline_comments_and_infers_dark_from_background() {
        let src = "\
name = Mint Sample # display name
base = vue                # paper | vue | graphite | vue-dark
accent = #2f9e6f          # primary accent
";
        let entry = parse_custom_theme("mint", src).unwrap();
        assert_eq!(entry.name_en, "Mint Sample");
        assert!(!entry.is_dark);
        // Must inherit Vue base (not silently fall back to Paper due to inline comment).
        assert_eq!(entry.spec.ui.background, BuiltinTheme::Vue.spec().ui.background);

        let dark_src = "base = paper\nbackground = #1a1b26 ; dark override\n";
        let dark_entry = parse_custom_theme("night", dark_src).unwrap();
        assert!(dark_entry.is_dark);
    }
}
