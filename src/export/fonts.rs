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
use std::sync::{Arc, Mutex, Weak};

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
    pub(crate) fn ttf_face(&self) -> Option<ttf_parser::Face<'_>> {
        ttf_parser::Face::parse(&self.bytes, self.index).ok()
    }

    #[cfg(not(any(target_os = "macos", windows)))]
    fn has_glyph(&self, ch: char) -> bool {
        self.ttf_face()
            .is_some_and(|f| f.glyph_index(ch).is_some())
    }
}

/// Immutable font catalog shared across concurrent PDF exports and released when idle.
pub struct PdfFontSet {
    pub faces: Vec<LoadedFace>,
    /// Ordered fallback chains of indices into `faces` for each `FontStyle`.
    chains: [Vec<usize>; FontStyle::COUNT],
}

static ACTIVE_FONT_SET: Mutex<Weak<PdfFontSet>> = Mutex::new(Weak::new());

impl PdfFontSet {
    /// Returns a shared system font set for the duration of an export.
    ///
    /// Uses a `Weak` cache so concurrent exports share one loaded catalog while idle memory
    /// (typically 25–60 MB of system `.ttc` archives) is returned to the OS as soon as the export
    /// finishes, and transient discovery failures are never permanently cached.
    pub fn global() -> io::Result<Arc<Self>> {
        let mut guard = ACTIVE_FONT_SET
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(existing) = guard.upgrade() {
            return Ok(existing);
        }
        let discovered = Self::discover().map(Arc::new).map_err(io::Error::other)?;
        *guard = Arc::downgrade(&discovered);
        Ok(discovered)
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
/// Pre-parses OpenType table directories once per face and uses an O(1) ASCII table plus
/// a char HashMap so measuring long CJK documents requires zero per-character `Face::parse` calls.
pub struct FontMeasurer<'a> {
    fonts: &'a PdfFontSet,
    ttf_faces: Vec<Option<ttf_parser::Face<'a>>>,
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

impl<'a> FontMeasurer<'a> {
    pub fn new(fonts: &'a PdfFontSet) -> Self {
        let ttf_faces = fonts.faces.iter().map(LoadedFace::ttf_face).collect();
        Self {
            fonts,
            ttf_faces,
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
    pub fn split_runs<'s>(
        &mut self,
        style: FontStyle,
        text: &'s str,
        font_size: f32,
    ) -> Vec<FontRun<'s>> {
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
            if let Some(ttf) = self.ttf_faces.get(face_idx).and_then(|f| f.as_ref())
                && let Some(gid) = ttf.glyph_index(ch)
                && gid.0 != 0
            {
                let face = &self.fonts.faces[face_idx];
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
    file_cache: HashMap<PathBuf, Option<Arc<Vec<u8>>>>,
    match_cache: HashMap<(PathBuf, bool, bool, String), Option<u32>>,
    faces: Vec<LoadedFace>,
    face_map: HashMap<(PathBuf, u32), usize>,
    chains: [Vec<usize>; FontStyle::COUNT],
}

impl FontCatalogBuilder {
    fn read_file(&mut self, path: &Path) -> Option<Arc<Vec<u8>>> {
        if let Some(cached) = self.file_cache.get(path) {
            return cached.as_ref().map(Arc::clone);
        }
        let loaded = std::fs::read(path).ok().map(Arc::new);
        self.file_cache.insert(path.to_path_buf(), loaded.clone());
        loaded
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
        let cache_key = (
            path.to_path_buf(),
            want_bold,
            want_italic,
            preferred_substrings.join("\x1f"),
        );
        if let Some(&cached_idx) = self.match_cache.get(&cache_key) {
            return cached_idx.is_some_and(|idx| self.push_face_to(style, path, idx));
        }
        let Some(bytes) = self.read_file(path) else {
            self.match_cache.insert(cache_key, None);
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

        let best_idx = best.map(|(_, idx)| idx);
        self.match_cache.insert(cache_key, best_idx);
        if let Some(idx) = best_idx {
            self.push_face_to(style, path, idx)
        } else {
            false
        }
    }

    fn finish(mut self) -> Result<PdfFontSet, String> {
        if self.faces.is_empty() {
            return Err("未找到可用的系统字体以生成 PDF".to_owned());
        }
        // Ensure Regular is always populated before other styles inherit from it.
        if self.chains[FontStyle::Regular as usize].is_empty() {
            self.chains[FontStyle::Regular as usize].push(0);
        }
        // Ensure every style has a complete fallback chain inheriting from Regular.
        let regular_chain = self.chains[FontStyle::Regular as usize].clone();
        for (style_idx, chain) in self.chains.iter_mut().enumerate() {
            if style_idx == FontStyle::Regular as usize {
                continue;
            }
            for &face_idx in &regular_chain {
                if !chain.contains(&face_idx) {
                    chain.push(face_idx);
                }
            }
            if chain.is_empty() {
                chain.push(0);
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
    // On macOS 15+, Apple moved PingFang.ttc into MobileAsset_Font7.
    let pingfang = {
        let legacy = sys.join("PingFang.ttc");
        if legacy.is_file() {
            legacy
        } else {
            find_macos_mobile_asset_font("PingFang.ttc").unwrap_or(legacy)
        }
    };
    let hiragino = sys.join("Hiragino Sans GB.ttc");
    let heiti_light = sys.join("STHeiti Light.ttc");
    let heiti_med = sys.join("STHeiti Medium.ttc");
    let songti = sup.join("Songti.ttc");
    let arial_uni = sup.join("Arial Unicode.ttf");
    let korean_gothic = sys.join("AppleSDGothicNeo.ttc");

    let push_cjk_regular = |b: &mut FontCatalogBuilder, style: FontStyle| {
        let _ = b.push_matching_face(style, &pingfang, false, false, &["pingfangsc-regular", "sc regular"])
            || b.push_matching_face(style, &hiragino, false, false, &["w3"])
            || b.push_matching_face(style, &songti, false, false, &["sc regular", "regular"])
            || b.push_matching_face(style, &heiti_light, false, false, &[])
            || b.push_matching_face(style, &arial_uni, false, false, &[]);
        b.push_matching_face(style, &korean_gothic, false, false, &["regular"]);
    };
    let push_cjk_bold = |b: &mut FontCatalogBuilder, style: FontStyle| {
        let _ = b.push_matching_face(style, &pingfang, true, false, &["pingfangsc-semibold", "sc semibold"])
            || b.push_matching_face(style, &hiragino, true, false, &["w6"])
            || b.push_matching_face(style, &songti, true, false, &["sc bold", "bold"])
            || b.push_matching_face(style, &heiti_med, true, false, &[])
            || b.push_matching_face(style, &arial_uni, false, false, &[]);
        b.push_matching_face(style, &korean_gothic, true, false, &["semibold", "bold"]);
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

#[cfg(target_os = "macos")]
fn find_macos_mobile_asset_font(filename: &str) -> Option<PathBuf> {
    let root = Path::new("/System/Library/AssetsV2/com_apple_MobileAsset_Font7");
    let entries = std::fs::read_dir(root).ok()?;
    for entry in entries.flatten() {
        let cand = entry.path().join("AssetData").join(filename);
        if cand.is_file() {
            return Some(cand);
        }
    }
    None
}

#[cfg(windows)]
fn load_windows_fonts(b: &mut FontCatalogBuilder) {
    let windir = std::env::var_os("WINDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let fonts = windir.join("Fonts");
    let user_fonts = std::env::var_os("LOCALAPPDATA")
        .map(|d| PathBuf::from(d).join("Microsoft").join("Windows").join("Fonts"));

    // 1. Latin Sans (Segoe UI -> Arial)
    let _ = b.push_matching_face(FontStyle::Regular, &fonts.join("segoeui.ttf"), false, false, &[])
        || b.push_matching_face(FontStyle::Regular, &fonts.join("arial.ttf"), false, false, &[]);
    let _ = b.push_matching_face(FontStyle::Bold, &fonts.join("segoeuib.ttf"), true, false, &[])
        || b.push_matching_face(FontStyle::Bold, &fonts.join("arialbd.ttf"), true, false, &[]);
    let _ = b.push_matching_face(FontStyle::Italic, &fonts.join("segoeuii.ttf"), false, true, &[])
        || b.push_matching_face(FontStyle::Italic, &fonts.join("ariali.ttf"), false, true, &[]);
    let _ = b.push_matching_face(FontStyle::BoldItalic, &fonts.join("segoeuiz.ttf"), true, true, &[])
        || b.push_matching_face(FontStyle::BoldItalic, &fonts.join("arialbi.ttf"), true, true, &[]);

    // 2. CJK Sans (SC -> TC/JA/KO fallbacks for non-zh-CN Windows installs)
    let push_cjk_regular = |b: &mut FontCatalogBuilder, style: FontStyle| {
        let _ = b.push_matching_face(style, &fonts.join("msyh.ttc"), false, false, &["yahei", "regular"])
            || b.push_matching_face(style, &fonts.join("simhei.ttf"), false, false, &[])
            || b.push_matching_face(style, &fonts.join("simsun.ttc"), false, false, &[])
            || b.push_matching_face(style, &fonts.join("msjh.ttc"), false, false, &["regular"])
            || b.push_matching_face(style, &fonts.join("YuGothM.ttc"), false, false, &[]);
        b.push_matching_face(style, &fonts.join("malgun.ttf"), false, false, &[]);
    };
    let push_cjk_bold = |b: &mut FontCatalogBuilder, style: FontStyle| {
        let _ = b.push_matching_face(style, &fonts.join("msyhbd.ttc"), true, false, &["bold"])
            || b.push_matching_face(style, &fonts.join("msyh.ttc"), false, false, &[])
            || b.push_matching_face(style, &fonts.join("simhei.ttf"), false, false, &[])
            || b.push_matching_face(style, &fonts.join("msjhbd.ttc"), true, false, &["bold"])
            || b.push_matching_face(style, &fonts.join("YuGothB.ttc"), true, false, &[]);
        b.push_matching_face(style, &fonts.join("malgunbd.ttf"), true, false, &[]);
    };
    push_cjk_regular(b, FontStyle::Regular);
    push_cjk_regular(b, FontStyle::Italic);
    push_cjk_bold(b, FontStyle::Bold);
    push_cjk_bold(b, FontStyle::BoldItalic);

    // 3. Monospace (Consolas -> CascadiaMono in system or per-user Fonts -> CJK fallback)
    let _ = b.push_matching_face(FontStyle::Mono, &fonts.join("consola.ttf"), false, false, &[])
        || b.push_matching_face(FontStyle::Mono, &fonts.join("CascadiaMono.ttf"), false, false, &[])
        || user_fonts
            .as_deref()
            .is_some_and(|uf| b.push_matching_face(FontStyle::Mono, &uf.join("CascadiaMono.ttf"), false, false, &[]));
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
        (FontStyle::Italic, "/usr/share/fonts/truetype/dejavu/DejaVuSans-Oblique.ttf", false, true),
        (FontStyle::BoldItalic, "/usr/share/fonts/truetype/dejavu/DejaVuSans-BoldOblique.ttf", true, true),
        (FontStyle::Regular, "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", false, false),
        (FontStyle::Italic, "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", false, false),
        (FontStyle::Bold, "/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc", true, false),
        (FontStyle::BoldItalic, "/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc", true, false),
        (FontStyle::Mono, "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf", false, false),
        (FontStyle::MonoBold, "/usr/share/fonts/truetype/dejavu/DejaVuSansMono-Bold.ttf", true, false),
        (FontStyle::Mono, "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", false, false),
        (FontStyle::MonoBold, "/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc", true, false),
        (FontStyle::Math, "/usr/share/fonts/truetype/dejavu/DejaVuSerif.ttf", false, false),
    ];
    for (style, path, bold, italic) in candidates {
        b.push_matching_face(style, Path::new(path), bold, italic, &[]);
    }

    // Fallback directory scan for non-Debian distros (Fedora, Arch, NixOS, user fonts),
    // also triggered if Latin fonts loaded but CJK fonts live in another distro path.
    let needs_cjk = !b.faces.iter().any(|f| f.has_glyph('中'));
    if b.faces.is_empty() || needs_cjk {
        let mut stack: Vec<(PathBuf, usize)> = vec![(PathBuf::from("/usr/share/fonts"), 0)];
        if let Some(home) = std::env::var_os("HOME") {
            stack.push((PathBuf::from(home).join(".local/share/fonts"), 0));
        }
        let mut visited = 0usize;
        while let Some((dir, depth)) = stack.pop() {
            if depth > 4 || visited > 512 {
                break;
            }
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                visited += 1;
                if visited > 512 {
                    break;
                }
                let path = entry.path();
                if path.is_dir() {
                    stack.push((path, depth + 1));
                    continue;
                }
                let ext = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|s| s.to_ascii_lowercase());
                if !matches!(ext.as_deref(), Some("ttf" | "otf" | "ttc")) {
                    continue;
                }
                let name = path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if b.faces.is_empty() {
                    if name.contains("mono") {
                        b.push_matching_face(FontStyle::Mono, &path, false, false, &[]);
                    } else {
                        b.push_matching_face(FontStyle::Regular, &path, false, false, &[]);
                        b.push_matching_face(FontStyle::Bold, &path, true, false, &[]);
                    }
                } else if name.contains("cjk") || name.contains("han") || name.contains("wqy") || name.contains("noto") {
                    if b.push_matching_face(FontStyle::Regular, &path, false, false, &["regular"])
                        && b.faces.last().is_some_and(|f| f.has_glyph('中'))
                    {
                        b.push_matching_face(FontStyle::Bold, &path, true, false, &["bold"]);
                        b.push_matching_face(FontStyle::Italic, &path, false, false, &["regular"]);
                        b.push_matching_face(FontStyle::Mono, &path, false, false, &["regular"]);
                        return;
                    }
                }
            }
        }
    }
}
