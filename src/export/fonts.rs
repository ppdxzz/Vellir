//! Cross-platform system font discovery, TTC face selection, multi-font fallback, and
//! fast cached advance-width measurement for the native Krilla PDF engine.
//!
//! Design goals:
//! - Zero bundled font bloat: discovers OS-installed Latin, CJK, Monospace, and Math/Symbol fonts.
//! - Zero startup cost: lazily loaded once via `OnceLock` on the first PDF export.
//! - O(1) ASCII fast-path and per-export char cache so measuring 50k+ chars takes < 2 ms.

use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use krilla::Data;
use krilla::text::Font as KrillaFont;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FontStyle {
    Regular = 0,
    Bold = 1,
    Italic = 2,
    BoldItalic = 3,
    Mono = 4,
    MonoBold = 5,
    Math = 6,
}

impl FontStyle {
    pub const COUNT: usize = 7;

    pub fn from_flags(bold: bool, italic: bool) -> Self {
        match (bold, italic) {
            (false, false) => Self::Regular,
            (true, false) => Self::Bold,
            (false, true) => Self::Italic,
            (true, true) => Self::BoldItalic,
        }
    }
}

/// One loaded OpenType/TrueType face ready for both `ttf-parser` metrics and `krilla` PDF embedding.
pub struct LoadedFace {
    pub krilla: KrillaFont,
    pub bytes: Arc<Vec<u8>>,
    pub index: u32,
    pub units_per_em: f32,
    pub ascent_ratio: f32,
    pub descent_ratio: f32,
}

impl LoadedFace {
    fn from_shared_bytes(bytes: Arc<Vec<u8>>, index: u32) -> Option<Self> {
        let face = ttf_parser::Face::parse(&bytes, index).ok()?;
        let upem = face.units_per_em().max(1) as f32;
        let ascent_ratio = (face.ascender() as f32 / upem).clamp(0.65, 1.15);
        let descent_ratio = (-(face.descender() as f32) / upem).clamp(0.15, 0.45);
        let krilla = KrillaFont::new(Data::from(Arc::clone(&bytes)), index)?;
        Some(Self {
            krilla,
            bytes,
            index,
            units_per_em: upem,
            ascent_ratio,
            descent_ratio,
        })
    }

    /// Parses a zero-copy `ttf_parser::Face` view from the cached bytes.
    #[inline]
    fn ttf_face(&self) -> Option<ttf_parser::Face<'_>> {
        ttf_parser::Face::parse(&self.bytes, self.index).ok()
    }
}

/// Global immutable font catalog shared across PDF exports.
pub struct PdfFontSet {
    pub faces: Vec<LoadedFace>,
    /// Ordered fallback chains of indices into `faces` for each `FontStyle`.
    chains: [Vec<usize>; FontStyle::COUNT],
}

static GLOBAL_FONT_SET: OnceLock<Result<Arc<PdfFontSet>, String>> = OnceLock::new();

impl PdfFontSet {
    /// Returns the process-wide cached system font set, initializing it lazily on first PDF export.
    pub fn global() -> io::Result<Arc<Self>> {
        let res = GLOBAL_FONT_SET.get_or_init(|| Self::discover().map(Arc::new));
        match res {
            Ok(set) => Ok(Arc::clone(set)),
            Err(msg) => Err(io::Error::other(msg.clone())),
        }
    }

    /// Line ascent/descent ratios for the primary face of `style`.
    pub fn metrics(&self, style: FontStyle, font_size: f32) -> (f32, f32) {
        if let Some(&idx) = self.chains[style as usize].first()
            && let Some(face) = self.faces.get(idx)
        {
            return (face.ascent_ratio * font_size, face.descent_ratio * font_size);
        }
        (font_size * 0.82, font_size * 0.22)
    }

    fn discover() -> Result<Self, String> {
        let mut loader = FontCatalogBuilder::default();

        #[cfg(target_os = "macos")]
        load_macos_fonts(&mut loader);

        #[cfg(windows)]
        load_windows_fonts(&mut loader);

        #[cfg(not(any(target_os = "macos", windows)))]
        load_linux_fonts(&mut loader);

        loader.finish()
    }
}

/// Per-export fast font measurer and fallback splitter.
/// Uses an O(1) ASCII table plus a char HashMap so measuring long documents is nearly free.
pub struct FontMeasurer {
    fonts: Arc<PdfFontSet>,
    /// ASCII fast-path: `(face_idx, advance_in_em)` per `FontStyle`.
    ascii: [[Option<(usize, f32)>; 128]; FontStyle::COUNT],
    /// Non-ASCII cache: `(FontStyle, char) -> (face_idx, advance_in_em)`.
    non_ascii: HashMap<(FontStyle, char), (usize, f32)>,
}

/// A contiguous run of text guaranteed to be covered by a single font face.
#[derive(Debug, Clone)]
pub struct FontRun<'a> {
    pub face_idx: usize,
    pub text: &'a str,
    pub width: f32,
}

impl FontMeasurer {
    pub fn new(fonts: Arc<PdfFontSet>) -> Self {
        Self {
            fonts,
            ascii: [[None; 128]; FontStyle::COUNT],
            non_ascii: HashMap::with_capacity(512),
        }
    }

    pub fn face(&self, idx: usize) -> &LoadedFace {
        &self.fonts.faces[idx]
    }

    pub fn metrics(&self, style: FontStyle, font_size: f32) -> (f32, f32) {
        self.fonts.metrics(style, font_size)
    }

    /// Resolves `(face_idx, advance_in_em)` for `ch` under `style`.
    #[inline]
    pub fn resolve_char(&mut self, style: FontStyle, ch: char) -> (usize, f32) {
        let code = ch as u32;
        if code < 128 {
            if let Some(hit) = self.ascii[style as usize][code as usize] {
                return hit;
            }
            let resolved = self.lookup_char_uncached(style, ch);
            self.ascii[style as usize][code as usize] = Some(resolved);
            return resolved;
        }
        if let Some(&hit) = self.non_ascii.get(&(style, ch)) {
            return hit;
        }
        let resolved = self.lookup_char_uncached(style, ch);
        self.non_ascii.insert((style, ch), resolved);
        resolved
    }

    /// Measures a single character's advance width at `font_size` in PDF points.
    #[inline]
    pub fn char_width(&mut self, style: FontStyle, ch: char, font_size: f32) -> f32 {
        let (_, adv_em) = self.resolve_char(style, ch);
        adv_em * font_size
    }

    /// Measures the full string advance width at `font_size` in PDF points.
    pub fn measure_text(&mut self, style: FontStyle, text: &str, font_size: f32) -> f32 {
        let mut total_em = 0.0f32;
        for ch in text.chars() {
            total_em += self.resolve_char(style, ch).1;
        }
        total_em * font_size
    }

    /// Splits `text` into contiguous runs served by the same fallback face.
    pub fn split_runs<'a>(
        &mut self,
        style: FontStyle,
        text: &'a str,
        font_size: f32,
    ) -> Vec<FontRun<'a>> {
        if text.is_empty() {
            return Vec::new();
        }
        let mut runs = Vec::new();
        let mut cur_face: Option<usize> = None;
        let mut run_start = 0usize;
        let mut run_em = 0.0f32;

        for (byte_idx, ch) in text.char_indices() {
            let (face_idx, adv_em) = self.resolve_char(style, ch);
            match cur_face {
                Some(prev) if prev == face_idx => {
                    run_em += adv_em;
                }
                Some(prev) => {
                    runs.push(FontRun {
                        face_idx: prev,
                        text: &text[run_start..byte_idx],
                        width: run_em * font_size,
                    });
                    cur_face = Some(face_idx);
                    run_start = byte_idx;
                    run_em = adv_em;
                }
                None => {
                    cur_face = Some(face_idx);
                    run_start = byte_idx;
                    run_em = adv_em;
                }
            }
        }
        if let Some(prev) = cur_face {
            runs.push(FontRun {
                face_idx: prev,
                text: &text[run_start..],
                width: run_em * font_size,
            });
        }
        runs
    }

    fn lookup_char_uncached(&self, style: FontStyle, ch: char) -> (usize, f32) {
        let chain = &self.fonts.chains[style as usize];
        for &face_idx in chain {
            let face = &self.fonts.faces[face_idx];
            if let Some(ttf) = face.ttf_face()
                && let Some(gid) = ttf.glyph_index(ch)
                && gid.0 != 0
            {
                let adv = ttf
                    .glyph_hor_advance(gid)
                    .map(|a| a as f32 / face.units_per_em)
                    .unwrap_or_else(|| fallback_em_width(ch));
                return (face_idx, adv);
            }
        }
        // Fallback to primary face with heuristic width if glyph is missing everywhere.
        let fallback_idx = chain.first().copied().unwrap_or(0);
        (fallback_idx, fallback_em_width(ch))
    }
}

fn fallback_em_width(ch: char) -> f32 {
    if ch == ' ' {
        0.28
    } else if ch == '\t' {
        1.12
    } else if is_wide_cjk(ch) {
        1.0
    } else {
        0.55
    }
}

#[inline]
pub fn is_wide_cjk(ch: char) -> bool {
    matches!(
        ch as u32,
        0x2E80..=0x9FFF | 0xF900..=0xFAFF | 0xFE30..=0xFE6F | 0xFF00..=0xFF60 | 0x20000..=0x2FA1F
    )
}

#[derive(Default)]
struct FontCatalogBuilder {
    file_cache: HashMap<PathBuf, Arc<Vec<u8>>>,
    faces: Vec<LoadedFace>,
    face_map: HashMap<(PathBuf, u32), usize>,
    chains: [Vec<usize>; FontStyle::COUNT],
}

impl FontCatalogBuilder {
    fn read_file(&mut self, path: &Path) -> Option<Arc<Vec<u8>>> {
        if let Some(cached) = self.file_cache.get(path) {
            return Some(Arc::clone(cached));
        }
        let bytes = std::fs::read(path).ok()?;
        let arc = Arc::new(bytes);
        self.file_cache.insert(path.to_path_buf(), Arc::clone(&arc));
        Some(arc)
    }

    fn push_face_to(&mut self, style: FontStyle, path: &Path, index: u32) -> bool {
        let key = (path.to_path_buf(), index);
        let idx = if let Some(&existing) = self.face_map.get(&key) {
            existing
        } else {
            let Some(bytes) = self.read_file(path) else {
                return false;
            };
            let Some(loaded) = LoadedFace::from_shared_bytes(bytes, index) else {
                return false;
            };
            let idx = self.faces.len();
            self.faces.push(loaded);
            self.face_map.insert(key, idx);
            idx
        };
        let chain = &mut self.chains[style as usize];
        if !chain.contains(&idx) {
            chain.push(idx);
        }
        true
    }

    /// Picks the best matching face inside a `.ttf`/`.otf`/`.ttc` file using name & style predicates.
    fn push_matching_face(
        &mut self,
        style: FontStyle,
        path: &Path,
        want_bold: bool,
        want_italic: bool,
        preferred_substrings: &[&str],
    ) -> bool {
        let Some(bytes) = self.read_file(path) else {
            return false;
        };
        let count = ttf_parser::fonts_in_collection(&bytes).unwrap_or(1);
        let mut best: Option<(i32, u32)> = None;

        for idx in 0..count {
            let Ok(face) = ttf_parser::Face::parse(&bytes, idx) else {
                continue;
            };
            let mut score = 0i32;
            let is_bold = face.is_bold() || face.weight().to_number() >= 600;
            let is_italic = face.is_italic() || face.is_oblique();

            if is_bold == want_bold {
                score += 40;
            } else {
                score -= 20;
            }
            if is_italic == want_italic {
                score += 30;
            } else {
                score -= 15;
            }

            // Inspect PostScript / Full / Subfamily names for exact matches (e.g. PingFangSC-Regular, W3/W6).
            let mut full_names = String::new();
            for name in face.names() {
                if matches!(
                    name.name_id,
                    ttf_parser::name_id::FAMILY
                        | ttf_parser::name_id::SUBFAMILY
                        | ttf_parser::name_id::FULL_NAME
                        | ttf_parser::name_id::POST_SCRIPT_NAME
                ) && let Some(s) = name.to_string()
                {
                    full_names.push_str(&s);
                    full_names.push(' ');
                }
            }
            let lower = full_names.to_ascii_lowercase();
            for &needle in preferred_substrings {
                if lower.contains(&needle.to_ascii_lowercase()) {
                    score += 50;
                }
            }
            // Penalize Condensed / Ultralight / Thin / Black for body text.
            for bad in ["condensed", "ultralight", "thin", "black", "heavy", "narrow"] {
                if lower.contains(bad) {
                    score -= 35;
                }
            }
            if best.is_none_or(|(best_score, _)| score > best_score) {
                best = Some((score, idx));
            }
        }

        if let Some((_, best_idx)) = best {
            self.push_face_to(style, path, best_idx)
        } else {
            false
        }
    }

    fn finish(mut self) -> Result<PdfFontSet, String> {
        if self.faces.is_empty() {
            return Err("未找到可用的系统字体以生成 PDF".to_owned());
        }
        // Ensure every style has a complete fallback chain inheriting from Regular.
        let regular_chain = self.chains[FontStyle::Regular as usize].clone();
        for style_idx in 0..FontStyle::COUNT {
            if style_idx == FontStyle::Regular as usize {
                continue;
            }
            for &face_idx in &regular_chain {
                if !self.chains[style_idx].contains(&face_idx) {
                    self.chains[style_idx].push(face_idx);
                }
            }
            if self.chains[style_idx].is_empty() {
                self.chains[style_idx].push(0);
            }
        }
        Ok(PdfFontSet {
            faces: self.faces,
            chains: self.chains,
        })
    }
}

#[cfg(target_os = "macos")]
fn load_macos_fonts(b: &mut FontCatalogBuilder) {
    let sys = Path::new("/System/Library/Fonts");
    let sup = sys.join("Supplemental");

    // 1. Latin Sans-Serif: HelveticaNeue.ttc covers Regular/Bold/Italic/BoldItalic in one 4.4MB file.
    let hn = sys.join("HelveticaNeue.ttc");
    if !b.push_matching_face(FontStyle::Regular, &hn, false, false, &["regular", "helveticaneue "]) {
        b.push_matching_face(FontStyle::Regular, &sup.join("Arial.ttf"), false, false, &[]);
    }
    if !b.push_matching_face(FontStyle::Bold, &hn, true, false, &["bold", "medium"]) {
        b.push_matching_face(FontStyle::Bold, &sup.join("Arial Bold.ttf"), true, false, &[]);
    }
    if !b.push_matching_face(FontStyle::Italic, &hn, false, true, &["italic"]) {
        b.push_matching_face(FontStyle::Italic, &sup.join("Arial Italic.ttf"), false, true, &[]);
    }
    if !b.push_matching_face(FontStyle::BoldItalic, &hn, true, true, &["bold italic", "bolditalic"]) {
        b.push_matching_face(FontStyle::BoldItalic, &sup.join("Arial Bold Italic.ttf"), true, true, &[]);
    }

    // 2. CJK Sans-Serif: short-circuit on the first available high-quality CJK family
    // so we never load multiple 50MB+ TTC archives simultaneously.
    let pingfang = sys.join("PingFang.ttc");
    let hiragino = sys.join("Hiragino Sans GB.ttc");
    let heiti_light = sys.join("STHeiti Light.ttc");
    let heiti_med = sys.join("STHeiti Medium.ttc");
    let songti = sup.join("Songti.ttc");
    let arial_uni = sup.join("Arial Unicode.ttf");

    let push_cjk_regular = |b: &mut FontCatalogBuilder, style: FontStyle| {
        let _ = b.push_matching_face(style, &pingfang, false, false, &["pingfangsc-regular", "sc regular"])
            || b.push_matching_face(style, &hiragino, false, false, &["w3"])
            || b.push_matching_face(style, &songti, false, false, &["sc regular", "regular"])
            || b.push_matching_face(style, &heiti_light, false, false, &[])
            || b.push_matching_face(style, &arial_uni, false, false, &[]);
    };
    let push_cjk_bold = |b: &mut FontCatalogBuilder, style: FontStyle| {
        let _ = b.push_matching_face(style, &pingfang, true, false, &["pingfangsc-semibold", "sc semibold"])
            || b.push_matching_face(style, &hiragino, true, false, &["w6"])
            || b.push_matching_face(style, &songti, true, false, &["sc bold", "bold"])
            || b.push_matching_face(style, &heiti_med, true, false, &[])
            || b.push_matching_face(style, &arial_uni, false, false, &[]);
    };

    push_cjk_regular(b, FontStyle::Regular);
    push_cjk_regular(b, FontStyle::Italic);
    push_cjk_bold(b, FontStyle::Bold);
    push_cjk_bold(b, FontStyle::BoldItalic);

    // 3. Monospace: Menlo.ttc covers Regular & Bold in 2.1MB.
    let menlo = sys.join("Menlo.ttc");
    if !b.push_matching_face(FontStyle::Mono, &menlo, false, false, &["regular"]) {
        b.push_matching_face(FontStyle::Mono, &sys.join("SFNSMono.ttf"), false, false, &[]);
    }
    if !b.push_matching_face(FontStyle::MonoBold, &menlo, true, false, &["bold"]) {
        b.push_matching_face(FontStyle::MonoBold, &sys.join("SFNSMono.ttf"), true, false, &[]);
    }
    push_cjk_regular(b, FontStyle::Mono);
    push_cjk_bold(b, FontStyle::MonoBold);

    // 4. Math & Symbols: STIXTwoMath.otf (~600KB) + Apple Symbols.ttf (~2MB).
    let stix_math = sup.join("STIXTwoMath.otf");
    let apple_sym = sys.join("Apple Symbols.ttf");
    b.push_matching_face(FontStyle::Math, &stix_math, false, false, &[]);
    b.push_matching_face(FontStyle::Math, &apple_sym, false, false, &[]);

    for style in [
        FontStyle::Regular,
        FontStyle::Bold,
        FontStyle::Italic,
        FontStyle::BoldItalic,
        FontStyle::Mono,
        FontStyle::MonoBold,
    ] {
        b.push_matching_face(style, &apple_sym, false, false, &[]);
        b.push_matching_face(style, &stix_math, false, false, &[]);
    }
}

#[cfg(windows)]
fn load_windows_fonts(b: &mut FontCatalogBuilder) {
    let windir = std::env::var_os("WINDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let fonts = windir.join("Fonts");

    // 1. Latin Sans (Segoe UI -> Arial)
    let _ = b.push_matching_face(FontStyle::Regular, &fonts.join("segoeui.ttf"), false, false, &[])
        || b.push_matching_face(FontStyle::Regular, &fonts.join("arial.ttf"), false, false, &[]);
    let _ = b.push_matching_face(FontStyle::Bold, &fonts.join("segoeuib.ttf"), true, false, &[])
        || b.push_matching_face(FontStyle::Bold, &fonts.join("arialbd.ttf"), true, false, &[]);
    let _ = b.push_matching_face(FontStyle::Italic, &fonts.join("segoeuii.ttf"), false, true, &[])
        || b.push_matching_face(FontStyle::Italic, &fonts.join("ariali.ttf"), false, true, &[]);
    let _ = b.push_matching_face(FontStyle::BoldItalic, &fonts.join("segoeuiz.ttf"), true, true, &[])
        || b.push_matching_face(FontStyle::BoldItalic, &fonts.join("arialbi.ttf"), true, true, &[]);

    // 2. CJK Sans (short-circuit on Microsoft YaHei -> SimHei -> SimSun)
    let push_cjk_regular = |b: &mut FontCatalogBuilder, style: FontStyle| {
        let _ = b.push_matching_face(style, &fonts.join("msyh.ttc"), false, false, &["yahei", "regular"])
            || b.push_matching_face(style, &fonts.join("simhei.ttf"), false, false, &[])
            || b.push_matching_face(style, &fonts.join("simsun.ttc"), false, false, &[]);
    };
    let push_cjk_bold = |b: &mut FontCatalogBuilder, style: FontStyle| {
        let _ = b.push_matching_face(style, &fonts.join("msyhbd.ttc"), true, false, &["bold"])
            || b.push_matching_face(style, &fonts.join("msyh.ttc"), false, false, &[])
            || b.push_matching_face(style, &fonts.join("simhei.ttf"), false, false, &[]);
    };
    push_cjk_regular(b, FontStyle::Regular);
    push_cjk_regular(b, FontStyle::Italic);
    push_cjk_bold(b, FontStyle::Bold);
    push_cjk_bold(b, FontStyle::BoldItalic);

    // 3. Monospace (Consolas -> CascadiaMono -> CJK fallback)
    let _ = b.push_matching_face(FontStyle::Mono, &fonts.join("consola.ttf"), false, false, &[])
        || b.push_matching_face(FontStyle::Mono, &fonts.join("CascadiaMono.ttf"), false, false, &[]);
    let _ = b.push_matching_face(FontStyle::MonoBold, &fonts.join("consolab.ttf"), true, false, &[])
        || b.push_matching_face(FontStyle::MonoBold, &fonts.join("consola.ttf"), false, false, &[]);
    push_cjk_regular(b, FontStyle::Mono);
    push_cjk_bold(b, FontStyle::MonoBold);

    // 4. Math & Symbols (Cambria Math -> Segoe UI Symbol)
    let cambria = fonts.join("cambria.ttc");
    let sym = fonts.join("seguisym.ttf");
    b.push_matching_face(FontStyle::Math, &cambria, false, false, &["cambria math", "math"]);
    b.push_matching_face(FontStyle::Math, &sym, false, false, &[]);
    for style in [
        FontStyle::Regular,
        FontStyle::Bold,
        FontStyle::Italic,
        FontStyle::BoldItalic,
        FontStyle::Mono,
        FontStyle::MonoBold,
    ] {
        b.push_matching_face(style, &sym, false, false, &[]);
        b.push_matching_face(style, &cambria, false, false, &["math"]);
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
fn load_linux_fonts(b: &mut FontCatalogBuilder) {
    let candidates = [
        (FontStyle::Regular, "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf", false, false),
        (FontStyle::Bold, "/usr/share/fonts/truetype/noto/NotoSans-Bold.ttf", true, false),
        (FontStyle::Italic, "/usr/share/fonts/truetype/noto/NotoSans-Italic.ttf", false, true),
        (FontStyle::BoldItalic, "/usr/share/fonts/truetype/noto/NotoSans-BoldItalic.ttf", true, true),
        (FontStyle::Regular, "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf", false, false),
        (FontStyle::Bold, "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf", true, false),
        (FontStyle::Regular, "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", false, false),
        (FontStyle::Bold, "/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc", true, false),
        (FontStyle::Mono, "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf", false, false),
        (FontStyle::MonoBold, "/usr/share/fonts/truetype/dejavu/DejaVuSansMono-Bold.ttf", true, false),
        (FontStyle::Math, "/usr/share/fonts/truetype/dejavu/DejaVuSerif.ttf", false, false),
    ];
    for (style, path, bold, italic) in candidates {
        b.push_matching_face(style, Path::new(path), bold, italic, &[]);
    }
}
