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

        let mut break_ci = adjust_cjk_break(text, &char_offsets, ci, lo.max(ci + 1));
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
