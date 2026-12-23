use std::collections::HashMap;
use std::ops::Range;

use cpui::{Color, Font, FontKind, FontSystem, Frame, Theme};

use crate::markdown::{
    CalloutKind, InlineSpan, InlineStyle, LineKind, TableAlign, TableRowKind, parse_inline_spans,
};
use crate::math::measure_display_math;

use super::{RenderRun, SpecialBlockRange, TABLE_FONT_SIZE};

pub(super) fn build_row_runs(
    line_text: &str,
    content_start: usize,
    row_range: Range<usize>,
    base_font: Font,
    line_caret: Option<usize>,
    line_sel: Option<&Range<usize>>,
) -> Vec<RenderRun> {
    if row_range.start >= row_range.end {
        return Vec::new();
    }
    let content_start = content_start.min(line_text.len());
    let spans = parse_inline_spans(&line_text[content_start..]);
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
        if full.end <= row_range.start || full.start >= row_range.end {
            continue;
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
                    display_override: Some(span.text),
                    font,
                    style: span.style,
                    is_marker: false,
                    pad_left: pill_pad,
                    pad_right: pill_pad,
                    target: span.target,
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
                target: span.target,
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

pub(super) fn callout_accent_color(kind: CalloutKind, theme: Theme) -> Color {
    match kind {
        CalloutKind::Note => theme.accent,
        CalloutKind::Tip => theme.success,
        CalloutKind::Important => Color::hex(0xa855f7),
        CalloutKind::Warning => theme.warning,
        CalloutKind::Caution => theme.danger,
    }
}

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

pub(super) fn measure_multiline_math_height(fonts: &FontSystem, expr: &str) -> f32 {
    let lines: Vec<&str> = expr
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if lines.is_empty() {
        return 38.0;
    }
    lines
        .iter()
        .map(|l| measure_display_math(fonts, l).1)
        .sum::<f32>()
        .max(40.0)
}

/// Adaptive horizontal cell padding: generous for small tables, tighter for wide data tables.
pub(super) fn table_cell_pad_x(col_count: usize) -> f32 {
    if col_count >= 9 {
        7.0
    } else if col_count >= 6 {
        9.0
    } else {
        12.0
    }
}

pub(super) fn aligned_cell_x(
    cell_x: f32,
    col_w: f32,
    content_w: f32,
    align: TableAlign,
    pad_x: f32,
) -> f32 {
    let avail_w = (col_w - pad_x * 2.0).max(0.0);
    match align {
        TableAlign::Left => cell_x + pad_x,
        TableAlign::Center => cell_x + pad_x + ((avail_w - content_w) * 0.5).max(0.0),
        TableAlign::Right => cell_x + pad_x + (avail_w - content_w).max(0.0),
    }
}

pub(super) fn measure_inline_spans(frame: &mut Frame<'_>, base_font: Font, spans: &[InlineSpan]) -> f32 {
    let mut total = 0.0;
    for span in spans {
        let font = styled_font(base_font, span.style);
        if span.style.code {
            total += frame.measure(font, &span.text) + 10.0;
        } else {
            total += frame.measure(font, &span.text);
        }
    }
    total
}

pub(super) fn compute_table_column_widths(
    fonts: &FontSystem,
    kinds: &[LineKind],
    content_w: f32,
    max_table_w: f32,
) -> HashMap<usize, Vec<f32>> {
    let mut natural: HashMap<usize, Vec<f32>> = HashMap::new();
    let header_font = Font::ui(TABLE_FONT_SIZE).bold();
    let body_font = Font::ui(TABLE_FONT_SIZE);

    for kind in kinds {
        if let LineKind::TableRow {
            table_id,
            role,
            cells,
            ..
        } = kind
        {
            if *role == TableRowKind::Separator {
                continue;
            }
            let font = if *role == TableRowKind::Header {
                header_font
            } else {
                body_font
            };
            let entry = natural
                .entry(*table_id)
                .or_insert_with(|| vec![56.0; cells.len()]);
            if entry.len() < cells.len() {
                entry.resize(cells.len(), 56.0);
            }
            let pad_x = table_cell_pad_x(cells.len());
            for (i, cell) in cells.iter().enumerate() {
                let plain: String = parse_inline_spans(&cell.text)
                    .into_iter()
                    .map(|s| s.text)
                    .collect();
                let w = fonts.measure(font, &plain) + pad_x * 2.0 + 4.0;
                if w > entry[i] {
                    entry[i] = w;
                }
            }
        }
    }

    let min_target = content_w.max(200.0);
    let max_target = max_table_w.max(min_target);

    for widths in natural.values_mut() {
        let sum: f32 = widths.iter().sum();
        if sum <= 0.0 {
            continue;
        }
        if sum <= min_target {
            // Narrow table: stretch gently to align cleanly with prose column.
            let extra_per_col = (min_target - sum) / widths.len() as f32;
            for w in widths.iter_mut() {
                *w += extra_per_col;
            }
        } else if sum > max_target {
            // Wide table exceeding viewport budget: protect narrow/compact columns up to 112px
            // (keeps dates like `2026-01-15`, IDs like `TASK-1024`, and short CJK headers
            // on a single line) while compressing wide prose columns cleanly.
            let floors: Vec<f32> = widths.iter().map(|&w| w.clamp(42.0, 112.0)).collect();
            let floor_sum: f32 = floors.iter().sum();
            if floor_sum >= max_target {
                let scale = max_target / sum;
                for w in widths.iter_mut() {
                    *w = (*w * scale).max(44.0);
                }
            } else {
                let surplus_avail = max_target - floor_sum;
                let surplus_total: f32 = widths
                    .iter()
                    .zip(&floors)
                    .map(|(&w, &f)| (w - f).max(0.0))
                    .sum();
                if surplus_total > 0.0 {
                    for (w, &f) in widths.iter_mut().zip(&floors) {
                        let extra = (*w - f).max(0.0) / surplus_total * surplus_avail;
                        *w = f + extra;
                    }
                }
            }
        }
        // If `min_target < sum <= max_target`: keep exact natural widths with zero clipping!
    }

    natural
}

pub(super) fn wrap_line(
    fonts: &FontSystem,
    font: Font,
    text: &str,
    start_byte: usize,
    max_width: f32,
) -> Vec<Range<usize>> {
    let start_byte = start_byte.min(text.len());
    let content = &text[start_byte..];
    if content.is_empty() || (content.len() <= 512 && fonts.measure(font, content) <= max_width) {
        return std::iter::once(start_byte..text.len()).collect();
    }

    // Build character byte-offset table ONCE for the entire line.
    let mut char_offsets: Vec<usize> = content.char_indices().map(|(i, _)| start_byte + i).collect();
    char_offsets.push(text.len());
    let total_chars = char_offsets.len() - 1;

    let mut ranges = Vec::new();
    let mut ci = 0usize;
    let est_chars = ((max_width / (font.size * 0.52).max(4.0)) as usize).clamp(8, 128);

    while ci < total_chars {
        let row_start = char_offsets[ci];
        let remaining_chars = total_chars - ci;

        // If the remaining tail is short enough to possibly fit on one row, check once.
        if remaining_chars <= est_chars * 2
            && fonts.measure(font, &text[row_start..text.len()]) <= max_width
        {
            ranges.push(row_start..text.len());
            break;
        }

        // Exponential (galloping) search to bracket the line break locally without ever
        // measuring the entire rest of a 40,000-char line!
        let mut lo = ci + 1;
        let mut hi = (ci + est_chars).min(total_chars);
        while hi < total_chars
            && fonts.measure(font, &text[row_start..char_offsets[hi]]) <= max_width
        {
            lo = hi;
            hi = (ci + (hi - ci) * 2).min(total_chars);
        }
        if hi == total_chars
            && fonts.measure(font, &text[row_start..char_offsets[hi]]) <= max_width
        {
            ranges.push(row_start..text.len());
            break;
        }

        // Binary search strictly within `[lo, hi]`.
        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            if fonts.measure(font, &text[row_start..char_offsets[mid]]) <= max_width {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }

        let mut break_ci = lo.max(ci + 1);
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
        } else if break_ci < total_chars
            && break_ci > ci + 1
            && let Some(next_ch) = text[char_offsets[break_ci]..].chars().next()
            && is_cjk_line_start_forbidden(next_ch)
        {
            // CJK Kinsoku: avoid starting a wrapped line with closing punctuation (`。`, `，`, `、`, etc.).
            break_ci -= 1;
        }

        let row_end = char_offsets[break_ci];
        ranges.push(row_start..row_end);
        ci = break_ci;
    }

    if ranges.is_empty() {
        ranges.push(start_byte..text.len());
    }
    ranges
}

fn is_cjk_line_start_forbidden(ch: char) -> bool {
    matches!(
        ch,
        '。' | '，' | '、' | '；' | '：' | '！' | '？' | '）' | '】' | '》' | '」' | '』' | '”' | '’'
            | '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']'
    )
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
}
