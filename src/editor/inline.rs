use std::ops::Range;

use cpui::{Font, FontKind, FontSystem};

use crate::markdown::{InlineSpan, InlineStyle, LineKind, parse_inline_spans};
use crate::math::{MathNode, measure_display_math_nodes, parse_display_math};

use super::{RenderRun, SpecialBlockRange};

/// 只处理与当前折行相交的片段，同一逻辑行可共用整行的解析结果。
pub(super) fn runs_from_spans(
    spans: &[InlineSpan],
    content_start: usize,
    row_range: Range<usize>,
    base_font: Font,
    line_caret: Option<usize>,
    line_sel: Option<&Range<usize>>,
) -> Vec<RenderRun> {
    if row_range.start >= row_range.end {
        return Vec::new();
    }
    let first = spans.partition_point(|span| content_start + span.full_range.end <= row_range.start);
    let spans = &spans[first..];
    let mut runs = Vec::with_capacity(spans.len().min(32) * 2);

    let clip_to_row = |r: Range<usize>| -> Option<Range<usize>> {
        let s = r.start.max(row_range.start);
        let e = r.end.min(row_range.end);
        if s < e {
            Some((s - row_range.start)..(e - row_range.start))
        } else {
            None
        }
    };

    for span in spans {
        let full = (content_start + span.full_range.start)..(content_start + span.full_range.end);
        if full.start >= row_range.end {
            break;
        }
        let inner =
            (content_start + span.inner_range.start)..(content_start + span.inner_range.end);

        if span.style.is_plain() {
            if let Some(sr) = clip_to_row(full) {
                runs.push(RenderRun {
                    slice_range: sr,
                    display_override: None,
                    font: base_font,
                    style: InlineStyle::default(),
                    is_marker: false,
                    pad_left: 0.0,
                    pad_right: 0.0,
                    target: None,
                });
            }
            continue;
        }

        let caret_touches = line_caret.is_some_and(|c| c >= full.start && c <= full.end);
        let sel_touches = line_sel.is_some_and(|s| s.start < full.end && s.end > full.start);
        let expanded = caret_touches || sel_touches;

        let font = if span.style.math && expanded {
            Font::mono((base_font.size - 1.5).max(12.0))
        } else {
            styled_font(base_font, span.style)
        };
        let pill_pad = if span.style.code {
            5.0
        } else if span.style.highlight || span.style.wikilink || (span.style.math && !expanded) {
            3.0
        } else {
            0.0
        };

        if expanded {
            if full.start < inner.start
                && let Some(sr) = clip_to_row(full.start..inner.start)
            {
                runs.push(RenderRun {
                    slice_range: sr,
                    display_override: None,
                    font: base_font,
                    style: InlineStyle::default(),
                    is_marker: true,
                    pad_left: 0.0,
                    pad_right: 0.0,
                    target: None,
                });
            }
            if let Some(sr) = clip_to_row(inner.clone()) {
                runs.push(RenderRun {
                    slice_range: sr,
                    display_override: None,
                    font,
                    style: span.style,
                    is_marker: false,
                    pad_left: pill_pad,
                    pad_right: pill_pad,
                    target: span.target.clone(),
                });
            }
            if inner.end < full.end
                && let Some(sr) = clip_to_row(inner.end..full.end)
            {
                runs.push(RenderRun {
                    slice_range: sr,
                    display_override: None,
                    font: base_font,
                    style: InlineStyle::default(),
                    is_marker: true,
                    pad_left: 0.0,
                    pad_right: 0.0,
                    target: None,
                });
            }
        } else if span.style.math {
            // Collapsed `$math$` renders its formatted expression once on the row where it begins.
            if inner.start >= row_range.start
                && inner.start < row_range.end
                && let Some(sr) = clip_to_row(inner)
            {
                runs.push(RenderRun {
                    slice_range: sr,
                    display_override: Some(span.text.clone()),
                    font,
                    style: span.style,
                    is_marker: false,
                    pad_left: pill_pad,
                    pad_right: pill_pad,
                    target: span.target.clone(),
                });
            }
        } else if let Some(sr) = clip_to_row(inner) {
            runs.push(RenderRun {
                slice_range: sr,
                display_override: None,
                font,
                style: span.style,
                is_marker: false,
                pad_left: pill_pad,
                pad_right: pill_pad,
                target: span.target.clone(),
            });
        }
    }

    runs
}

pub(super) fn styled_font(base: Font, style: InlineStyle) -> Font {
    if style.code {
        return Font::mono((base.size - 1.5).max(12.0));
    }
    if style.math {
        return Font::new(FontKind::Math, base.size + 0.5);
    }
    let mut font = base;
    if style.bold {
        font = font.bold();
    }
    if style.italic {
        font = font.italic();
    }
    font
}

pub(super) use crate::theme::callout_accent_color;

pub(super) fn collect_special_blocks(kinds: &[LineKind]) -> Vec<SpecialBlockRange> {
    let mut blocks = Vec::new();
    let mut i = 0usize;
    while i < kinds.len() {
        match &kinds[i] {
            LineKind::CodeFence {
                opening: true,
                lang,
            } if lang.eq_ignore_ascii_case("mermaid") => {
                let mut end = i + 1;
                while end < kinds.len() {
                    if matches!(kinds[end], LineKind::CodeFence { opening: false, .. }) {
                        blocks.push(SpecialBlockRange {
                            open_line: i,
                            close_line: end,
                        });
                        break;
                    }
                    end += 1;
                }
                i = end + 1;
            }
            LineKind::MathFence {
                opening: true,
                block_id,
            } => {
                let id = *block_id;
                let mut end = i + 1;
                while end < kinds.len() {
                    if matches!(
                        kinds[end],
                        LineKind::MathFence {
                            opening: false,
                            block_id
                        } if block_id == id
                    ) {
                        blocks.push(SpecialBlockRange {
                            open_line: i,
                            close_line: end,
                        });
                        break;
                    }
                    end += 1;
                }
                i = end + 1;
            }
            _ => i += 1,
        }
    }
    blocks
}

pub(super) fn prepare_multiline_math(fonts: &FontSystem, expr: &str) -> (Vec<Vec<MathNode>>, f32) {
    let parsed_lines: Vec<Vec<MathNode>> = expr
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(parse_display_math)
        .collect();
    if parsed_lines.is_empty() {
        return (parsed_lines, 38.0);
    }
    let height = parsed_lines
        .iter()
        .map(|nodes| measure_display_math_nodes(fonts, nodes).1)
        .sum::<f32>()
        .max(40.0);
    (parsed_lines, height)
}

pub(super) fn wrap_line(
    fonts: &FontSystem,
    font: Font,
    text: &str,
    start_byte: usize,
    max_width: f32,
) -> Vec<Range<usize>> {
    wrap_until(fonts, font, text, start_byte, max_width, Some(CHUNK_CHARS), |_, _| false)
}

/// Once a break lands at an old row start in the common suffix, all remaining
/// input and wrap parameters are identical. No font queries are needed there.
pub(super) fn rewrap_changed_line(
    fonts: &FontSystem,
    text: &str,
    start: usize,
    width: f32,
    old: &str,
    rows: &[super::VisualRow],
    replacement: Option<Range<usize>>,
) -> Vec<Range<usize>> {
    let font = rows[0].font;
    let (prefix, suffix) = if let Some(range) = replacement {
        (range.start, text.len() - range.end)
    } else {
        // Multiple edits between two frames have no single recorded span.
        let prefix = old.bytes().zip(text.bytes()).take_while(|(a, b)| a == b).count();
        let suffix = old.bytes().rev().zip(text.bytes().rev()).take_while(|(a, b)| a == b).count();
        (prefix, suffix)
    };
    // Retain a lookahead for punctuation and word backtracking. The last row
    // must always be reconsidered on append.
    let keep = rows
        .partition_point(|r| r.byte_range.end.saturating_add(16) <= prefix)
        .saturating_sub(1);
    let resume = rows.get(keep).map_or(start, |r| r.byte_range.start);
    let mut cursor = rows.partition_point(|r| r.byte_range.start < old.len() - suffix);
    let changed =
        wrap_until(fonts, font, text, resume, width, Some(256), |offset, ranges| {
            if offset < text.len() - suffix {
                return false;
            }
            let old_offset = old.len() - (text.len() - offset);
            while cursor < rows.len() && rows[cursor].byte_range.start < old_offset {
                cursor += 1;
            }
            if rows.get(cursor).is_none_or(|r| r.byte_range.start != old_offset) {
                return false;
            }
            ranges.extend(rows[cursor..].iter().map(|r| {
                (offset + (r.byte_range.start - old_offset))..(offset + (r.byte_range.end - old_offset))
            }));
            true
        });
    if keep == 0 {
        return changed;
    }
    let mut result = Vec::with_capacity(keep + changed.len());
    result.extend(rows[..keep].iter().map(|r| r.byte_range.clone()));
    result.extend(changed);
    result
}

// Only the built-in UI and monospace faces are used here. Reserve 1.4 em
// even for narrow Latin letters, plus one em for rounding. Never estimate
// actual break positions, or skip shaping tabs, combining marks or emoji.
fn simple_prose(c: char) -> bool {
    matches!(c, ' '..='~' | '\u{4e00}'..='\u{9fff}' | '。' | '，' | '、' | '：' | '；' | '！' | '？')
}

fn fits_short_line(text: &str, font: Font, width: f32) -> bool {
    let limit = ((width / font.size - 1.0) / 1.4) as usize;
    text.len() <= limit * 3 && text.chars().count() <= limit && text.chars().all(simple_prose)
}

/// A small direct-mapped cache for one paragraph font and one layout pass.
/// Measure each distinct glyph on demand. Reserve extra space for contextual
/// positioning and rounding. Only return a single row when it fits comfortably.
/// Complex scripts and borderline widths still go through CPUI's full shaper.
pub(super) struct ParagraphFit {
    font: Font,
    glyphs: [(char, f32); 512],
}

impl ParagraphFit {
    pub(super) fn new(font: Font) -> Self {
        Self { font, glyphs: [('\0', 0.); 512] }
    }

    pub(super) fn fits(&mut self, fonts: &FontSystem, text: &str, width: f32) -> bool {
        if text.len() > 512 { return false; }
        if fits_short_line(text, self.font, width) { return true; }
        let mut remaining = width - self.font.size;
        for c in text.chars() {
            if !simple_prose(c) { return false; }
            // Keep the ASCII slots separate from CJK, even for mixed prose.
            let index = if c.is_ascii() { c as usize } else { 128 + c as usize % 384 };
            let slot = &mut self.glyphs[index];
            if slot.0 == '\0' {
                let advance = fonts.measure(self.font, c.encode_utf8(&mut [0; 4]));
                *slot = (c, advance + self.font.size * 0.12);
            }
            // Never evict during a pass. Chinese prose with many distinct
            // characters must not cause a shaping call per character.
            remaining -= if slot.0 == c { slot.1 } else { self.font.size * 1.4 };
            if remaining < 0. { return false; }
        }
        true
    }
}

// The built-in faces shape Han and Latin in separate runs. Within simple
// prose, a space or Han character isolates the adjacent Latin word. Never
// cut a kerning pair or squeezed punctuation using a cached advance.
fn isolated_edge(text: &str, pos: usize) -> bool {
    let independent = |c: char| matches!(c, ' ' | '\u{4e00}'..='\u{9fff}');
    pos == 0 || pos == text.len()
        || text[pos..].starts_with(independent) || text[..pos].ends_with(independent)
}

const CHUNK_CHARS: usize = 1024;

/// Keep only the current window. Its final, possibly incomplete visual row
/// starts the next window, so chunk edges never become artificial line breaks.
#[derive(Default)]
struct WrapWindow {
    offsets: Vec<usize>,
    widths: Vec<f32>,
    simple: bool,
}

impl WrapWindow {
    fn load(&mut self, fonts: &FontSystem, font: Font, text: &str, start: usize, count: usize, shape: bool) {
        self.offsets.clear();
        self.widths.clear();
        self.simple = shape;
        if shape {
            let capacity = count.min(text.len() - start);
            self.offsets.reserve(capacity + 1);
            self.widths.reserve(capacity);
        }
        self.offsets.push(start);
        let mut end = start;
        for ch in text[start..].chars().take(count) {
            self.simple &= ch.is_ascii_alphanumeric() || matches!(ch, ' ' | '\u{4e00}'..='\u{9fff}' | '，' | '。');
            end += ch.len_utf8();
            self.offsets.push(end);
        }
        if shape {
            fonts.clusters(font, &text[start..end], cpui::TextDirection::Ltr, |c| self.widths.push(c.width));
            if self.widths.len() + 1 != self.offsets.len() {
                // A cluster spans multiple characters. Measure row slices directly.
                self.widths.clear();
            }
        }
    }

    fn fit_end(&self, fonts: &FontSystem, font: Font, text: &str, ci: usize, max_width: f32) -> usize {
        let char_offsets = &self.offsets;
        let widths = &self.widths;
        let total_chars = char_offsets.len() - 1;
        let row_start = char_offsets[ci];
        if !widths.is_empty() {
            let mut guess = ci;
            let mut w = 0.;
            while guess < total_chars {
                w += widths[guess];
                if w > max_width { break; }
                guess += 1;
            }
            let last = (guess + 1).min(total_chars);
            let independent = self.simple && isolated_edge(text, row_start);
            let fits = |end: usize| {
                if independent && (guess..=last).contains(&end) && isolated_edge(text, char_offsets[end]) {
                    let width = if end == last { w } else { w - widths[guess] };
                    // Chunk and row accumulation round differently near a break.
                    if (width - max_width).abs() > 0.5 {
                        #[cfg(test)]
                        debug_assert_eq!(width <= max_width, fonts.measure(font, &text[row_start..char_offsets[end]]) <= max_width);
                        return width <= max_width;
                    }
                }
                fonts.measure(font, &text[row_start..char_offsets[end]]) <= max_width
            };
            let mut end = guess.max(ci + 1);
            if end > ci + 1 && !fits(end) {
                end -= 1;
                while end > ci + 1 && !fits(end) {
                    end -= 1;
                }
            } else {
                while end < total_chars && fits(end + 1) {
                    end += 1;
                }
            }
            return end;
        }
        let est_chars = ((max_width / (font.size * 0.52).max(4.0)) as usize).clamp(8, 128);
        let fits = |end: usize| fonts.measure(font, &text[row_start..char_offsets[end]]) <= max_width;
        if total_chars - ci <= est_chars * 2 && fits(total_chars) {
            return total_chars;
        }
        let mut lo = ci + 1;
        let mut hi = (ci + est_chars).min(total_chars);
        while hi < total_chars && fits(hi) {
            lo = hi;
            hi = (ci + (hi - ci) * 2).min(total_chars);
        }
        if hi == total_chars && fits(hi) {
            return hi;
        }
        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            if fits(mid) { lo = mid; } else { hi = mid - 1; }
        }
        lo
    }
}

fn wrap_until(
    fonts: &FontSystem,
    font: Font,
    text: &str,
    start_byte: usize,
    max_width: f32,
    first_chunk: Option<usize>,
    mut reuse: impl FnMut(usize, &mut Vec<Range<usize>>) -> bool,
) -> Vec<Range<usize>> {
    let start_byte = start_byte.min(text.len());
    let content = &text[start_byte..];
    if content.is_empty()
        || (content.len() <= 512
            && (fits_short_line(content, font, max_width) || fonts.measure(font, content) <= max_width))
    {
        return std::iter::once(start_byte..text.len()).collect();
    }

    let mut window = WrapWindow::default();
    let mut count = first_chunk.unwrap_or(content.len());
    let shape = first_chunk.is_some() && text.len() >= 4096;
    let mut ranges = Vec::new();
    let mut ci = 0;
    let mut row_start = start_byte;
    while row_start < text.len() {
        if reuse(row_start, &mut ranges) {
            break;
        }
        if ci == 0 {
            window.load(fonts, font, text, row_start, count, shape);
        }
        let char_offsets = &window.offsets;
        let total_chars = char_offsets.len() - 1;
        let lo = window.fit_end(fonts, font, text, ci, max_width);
        if lo == total_chars {
            if char_offsets[lo] == text.len() {
                ranges.push(row_start..text.len());
                break;
            }
            // Grow beyond the usual cap only if a single row fills the whole window.
            count = if ci == 0 { count * 2 } else { (count * 2).min(CHUNK_CHARS) };
            ci = 0;
            continue;
        }
        let mut break_ci = adjust_cjk_break(text, char_offsets, ci, lo);
        let break_byte = char_offsets[break_ci];
        let segment = &text[row_start..break_byte];

        // When breaking mid-ASCII-word (e.g. `alpha,beta, ga|mma` or `、**Gr|aphite**`),
        // backtrack to the start of that ASCII word (including any immediately attached opening
        // Markdown markers like `**` or `` ` ``) so English words stay intact while CJK text
        // continues to wrap naturally without leaving awkward gaps.
        let splitting_ascii_word = break_ci < total_chars
            && segment.chars().next_back().is_some_and(|c| c.is_ascii_alphanumeric())
            && text[break_byte..]
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric());

        if splitting_ascii_word {
            let mut ws = segment.len();
            while ws > 0
                && let Some(prev) = segment[..ws].chars().next_back()
                && (prev.is_ascii_alphanumeric() || prev == '_')
            {
                ws -= prev.len_utf8();
            }
            // Pull immediately preceding inline opening markers onto the next line with the word.
            while ws > 0
                && let Some(prev) = segment[..ws].chars().next_back()
                && matches!(prev, '*' | '`' | '~' | '=')
            {
                ws -= prev.len_utf8();
            }
            if ws > 0 && (segment.len() - ws) < 24 {
                let target_byte = row_start + ws;
                if let Ok(found_ci) = char_offsets[ci..=break_ci].binary_search(&target_byte) {
                    break_ci = ci + found_ci;
                }
            }
        }

        let row_end = char_offsets[break_ci];
        ranges.push(row_start..row_end);
        ci = break_ci;
        row_start = row_end;
    }

    if ranges.is_empty() {
        ranges.push(start_byte..text.len());
    }
    ranges
}

pub(super) fn is_cjk_line_start_forbidden(ch: char) -> bool {
    matches!(
        ch,
        '。' | '，' | '、' | '；' | '：' | '！' | '？' | '）' | '】' | '》' | '」' | '』' | '”' | '’'
            | '…' | '〕' | '〉' | '］' | '｝' | '％'
            | '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']'
    )
}

/// 将连续的闭合标点和 Markdown 结束标记连同前一个正文字符移到下一行。
pub(super) fn adjust_cjk_break(text: &str, offsets: &[usize], start: usize, split: usize) -> usize {
    let marker = |ch| matches!(ch, '*' | '`' | '~' | '=');
    let next = text[offsets[split]..].chars().take(4).find(|&ch| !marker(ch));
    if !next.is_some_and(is_cjk_line_start_forbidden) {
        return split;
    }
    for idx in (start + 1..split).rev() {
        let ch = text[offsets[idx]..].chars().next().unwrap();
        if !is_cjk_line_start_forbidden(ch) && !marker(ch) && !ch.is_whitespace() {
            return idx;
        }
    }
    split
}

/// 命中测试与光标定位只请求一个折行，直接解析对应逻辑行。
pub(super) fn build_row_runs(
    line_text: &str,
    content_start: usize,
    row_range: Range<usize>,
    base_font: Font,
    line_caret: Option<usize>,
    line_sel: Option<&Range<usize>>,
) -> Vec<RenderRun> {
    let content_start = content_start.min(line_text.len());
    let spans = parse_inline_spans(&line_text[content_start..]);
    runs_from_spans(&spans, content_start, row_range, base_font, line_caret, line_sel)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_row_runs_preserves_inline_styles_across_wrapped_rows() {
        let line = "- 支持 **Graphite** 以及 `~/Library/Vellir/themes/` 目录下的 `.theme` 和 `O(log N)` 算法";
        let content_start = 2; // after "- "
        let base = Font::ui(15.0);

        // Split right inside `**Graphite**` (`**Gr` | `aphite**`) and inside code span (`~/` | `Library/...`)
        // and right after opening backtick of `` `O(log N)` ``.
        let split1 = line.find("aphite").unwrap();
        let split2 = line.find("Library/").unwrap();
        let split3 = line.find("O(log N)").unwrap();

        let row1 = content_start..split1;
        let row2 = split1..split2;
        let row3 = split2..split3;
        let row4 = split3..line.len();

        let render_text = |r: Range<usize>| -> Vec<(String, bool, bool)> {
            let slice = &line[r.clone()];
            build_row_runs(line, content_start, r, base, None, None)
                .into_iter()
                .map(|run| (slice[run.slice_range].to_owned(), run.style.bold, run.style.code))
                .collect()
        };

        let r1 = render_text(row1);
        let r2 = render_text(row2);
        let r3 = render_text(row3);
        let r4 = render_text(row4);

        // Neither row should leak raw `**` or `` ` `` markers when inactive.
        assert!(r1.iter().any(|(t, b, _)| t == "Gr" && *b));
        assert!(r1.iter().all(|(t, _, _)| !t.contains("**")));
        assert!(r2.iter().any(|(t, b, _)| t == "aphite" && *b));
        assert!(r2.iter().any(|(t, _, c)| t == "~/" && *c));
        assert!(r2.iter().all(|(t, _, _)| !t.contains("**") && !t.contains('`')));

        // Row 3: continuation of path is code, prose between is NOT code, `.theme` IS code,
        // and trailing orphan opening `` ` `` before `O(log N)` is completely hidden!
        assert!(r3.iter().any(|(t, _, c)| t == "Library/Vellir/themes/" && *c));
        assert!(r3.iter().any(|(t, _, c)| t.contains("目录下的") && !*c));
        assert!(r3.iter().any(|(t, _, c)| t == ".theme" && *c));
        assert!(r3.iter().all(|(t, _, _)| !t.contains('`')));

        // Row 4: `O(log N)` renders cleanly as inline code with zero raw backticks.
        assert!(r4.iter().any(|(t, _, c)| t == "O(log N)" && *c));
        assert!(r4.iter().all(|(t, _, _)| !t.contains('`')));

        // When caret touches `aphite` on row 2, BOTH row 1 and row 2 expand `**Graphite**` markers!
        let caret_pos = split1 + 1;
        let r1_exp = build_row_runs(line, content_start, content_start..split1, base, Some(caret_pos), None);
        let r2_exp = build_row_runs(line, content_start, split1..split2, base, Some(caret_pos), None);
        assert!(r1_exp.iter().any(|run| run.is_marker && &line[content_start..split1][run.slice_range.clone()] == "**"));
        assert!(r2_exp.iter().any(|run| run.is_marker && &line[split1..split2][run.slice_range.clone()] == "**"));
    }

    #[test]
    fn build_row_runs_ignores_asterisk_list_prefix() {
        let line = "* 普通列表项与 *斜体* 文本";
        let runs = build_row_runs(line, 2, 2..line.len(), Font::ui(15.0), None, None);
        let slice = &line[2..];
        assert!(runs.iter().any(|r| &slice[r.slice_range.clone()] == "斜体" && r.style.italic));
        assert!(runs.iter().any(|r| slice[r.slice_range.clone()].contains("普通列表项") && !r.style.italic));
    }

    #[test]
    fn long_wrap_matches_measured_breaks() {
        let fonts = FontSystem::new(&cpui::FontSet::default()).unwrap();
        for text in [
            "AVToWjfV".repeat(530),
            "中文AVToWjfV中文 0123 字距，。测量。".repeat(160),
            "甲乙 LATIN 数字 23456 文字，英文。 ".repeat(170),
            "甲乙，。、。中文英 AV To fi abc ".repeat(180),
            "中文。 hello world 123，".repeat(200),
            "a\t中👩‍💻e\u{301}。 العربية 123 ffi ".repeat(120),
        ] {
            for width in [136., 398., 760.] {
                for font in [Font::ui(15.), Font::mono(13.5)] {
                    let actual = wrap_line(&fonts, font, &text, 0, width);
                    let expected = wrap_until(&fonts, font, &text, 0, width, None, |_, _| false);
                    let incremental = wrap_until(&fonts, font, &text, 0, width, Some(256), |_, _| false);
                    assert_eq!(incremental, expected);
                    let mismatch = actual.iter().zip(&expected).position(|(a, b)| a != b);
                    assert!(
                        actual == expected,
                        "{font:?} {width} {mismatch:?} {:?}",
                        &text[..text.floor_char_boundary(9)]
                    );
                }
            }
        }
    }

    #[test]
    fn wrap_windows_expand_for_wide_rows_and_stop_at_reused_breaks() {
        let fonts = FontSystem::new(&cpui::FontSet::default()).unwrap();
        let font = Font::ui(15.);
        let text = "中英文 abc，。".repeat(800);
        let expected = wrap_until(&fonts, font, &text, 0, 18000., None, |_, _| false);
        let actual = wrap_until(&fonts, font, &text, 0, 18000., Some(256), |_, _| false);
        assert_eq!(actual, expected);
        let mut window = WrapWindow::default();
        window.load(&fonts, font, &text, 0, 256, true);
        assert_eq!(window.offsets.len(), 257);
        assert_eq!(window.offsets[256], text.char_indices().nth(256).unwrap().0);
        let one = wrap_until(&fonts, font, &text, 0, 400., Some(256), |offset, _| offset != 0);
        assert_eq!(one.len(), 1);
        assert_eq!(one[0], wrap_line(&fonts, font, &text, 0, 400.)[0]);
    }

    #[test]
    fn short_line_fit_is_conservative_for_editor_fonts() {
        let fonts = FontSystem::new(&cpui::FontSet::default()).unwrap();
        for size in [10., 13.5, 15., 22., 36., 60.] {
            for font in [Font::ui(size), Font::mono(size), Font::ui(size).bold()] {
                let mut fit = ParagraphFit::new(font);
                for text in ["WWMW@@", "AAWWWAVATo fi 0123456789 中文！？@#12345", "AV ffi To", "汉字測試！？。，", "中文 Markdown 12345。"] {
                    let bound = (text.chars().count() as f32 * 1.4 + 1.) * size;
                    assert!(fonts.measure(font, text) <= bound);
                    let width = fonts.measure(font, text);
                    assert!(!fits_short_line(text, font, width - 1.));
                    assert!(!fit.fits(&fonts, text, width - 0.01));
                    assert!(fit.fits(&fonts, text, bound + size));
                }
                for text in ["a\tb", "अक्षर", "👩‍💻", "e\u{301}", "אבג"] {
                    assert!(!fits_short_line(text, font, 760.));
                    assert!(!fit.fits(&fonts, text, 760.));
                }
            }
        }
    }

    // 连续的闭合标点和隐藏的行内结束标记不应单独落到新行。
    #[test]
    fn wrap_keeps_closing_punctuation_with_text() {
        let fonts = FontSystem::new(&cpui::FontSet::default()).unwrap();
        let font = Font::ui(15.0);
        for (prefix, tail) in [
            ("这是中文的最后一句", "。”"),
            ("请确认这个结果", "？！"),
            ("混合排版 **最后两个字", "**。”"),
            ("中文可搭配 WebView", "。”"),
        ] {
            let text = format!("{prefix}{tail}");
            let width = fonts.measure(font, &text[..text.char_indices().next_back().unwrap().0]);
            let ranges = wrap_line(&fonts, font, &text, 0, width);
            assert_eq!(ranges.len(), 2);
            assert_eq!(ranges[0].end, ranges[1].start);
            let last = &text[ranges[1].clone()];
            assert!(last.ends_with(tail));
            assert!(last.len() > tail.len());
            assert!(fonts.measure(font, last) <= width);
        }
    }
}
