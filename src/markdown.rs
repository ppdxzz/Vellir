use std::ops::Range;
use std::sync::Arc;

use pulldown_cmark::{Event, HeadingLevel, Options as MdOptions, Parser, Tag, TagEnd};

/// One entry in the document heading outline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutlineItem {
    pub level: u8,
    pub title: String,
    pub line: usize,
    /// 标题的末行，包含 Setext 标题下方的分隔线。
    pub end_line: usize,
}

/// Column alignment in a GFM table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TableAlign {
    #[default]
    Left,
    Center,
    Right,
}

impl TableAlign {
    pub fn separator_token(self) -> &'static str {
        match self {
            Self::Left => ":---",
            Self::Center => ":---:",
            Self::Right => "---:",
        }
    }
}

/// Role of a line belonging to a GFM table block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TableRowKind {
    Header,
    Separator,
    Body,
}

/// One cell of a GFM table row with its exact byte range inside the source line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableCell {
    pub text: String,
    /// Exact UTF-8 byte range of the trimmed cell content within its source line.
    /// If the cell is empty, `content_range` is an empty range pointing inside the cell slot.
    pub content_range: Range<usize>,
    /// Full interior byte range between the cell's surrounding `|` delimiters.
    pub slot_range: Range<usize>,
}

/// Metadata for a complete GFM table block in the document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableBlock {
    pub table_id: usize,
    pub header_line: usize,
    pub separator_line: usize,
    pub last_line: usize,
    pub col_count: usize,
    pub alignments: Arc<[TableAlign]>,
}

/// Callout category for Obsidian / GitHub Alerts (`> [!NOTE]`, `> [!WARNING]`, etc.).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CalloutKind {
    Note,
    Tip,
    Important,
    Warning,
    Caution,
}

impl CalloutKind {
    pub fn parse(tag: &str) -> Option<Self> {
        match tag.trim().to_ascii_lowercase().as_str() {
            "note" | "info" | "todo" | "abstract" | "summary" => Some(Self::Note),
            "tip" | "hint" | "success" | "check" | "done" => Some(Self::Tip),
            "important" | "example" | "quote" => Some(Self::Important),
            "warning" | "attention" | "question" | "help" => Some(Self::Warning),
            "caution" | "danger" | "error" | "bug" | "failure" => Some(Self::Caution),
            _ => None,
        }
    }

    pub fn default_title(self) -> &'static str {
        match self {
            Self::Note => "Note",
            Self::Tip => "Tip",
            Self::Important => "Important",
            Self::Warning => "Warning",
            Self::Caution => "Caution",
        }
    }

    pub fn icon_glyph(self) -> &'static str {
        match self {
            Self::Note => "ℹ",
            Self::Tip => "✦",
            Self::Important => "◈",
            Self::Warning => "▲",
            Self::Caution => "✕",
        }
    }
}

/// Structural classification for a single line in the document.
#[derive(Debug, Clone, PartialEq)]
pub enum LineKind {
    Empty,
    Paragraph,
    FrontmatterFence {
        opening: bool,
    },
    FrontmatterLine {
        key: String,
        value: String,
    },
    Heading {
        level: u8,
        prefix_bytes: usize,
    },
    Quote {
        prefix_bytes: usize,
    },
    CalloutHeader {
        kind: CalloutKind,
        title: String,
        is_last: bool,
        prefix_bytes: usize,
    },
    CalloutBody {
        kind: CalloutKind,
        is_last: bool,
        prefix_bytes: usize,
    },
    BulletItem {
        indent: usize,
        prefix_bytes: usize,
    },
    TaskItem {
        indent: usize,
        prefix_bytes: usize,
        checked: bool,
    },
    OrderedItem {
        indent: usize,
        prefix_bytes: usize,
        number: String,
    },
    CodeFence {
        opening: bool,
        lang: String,
    },
    CodeBlockLine {
        lang: String,
    },
    MathFence {
        opening: bool,
        block_id: usize,
    },
    MathBlockLine {
        block_id: usize,
    },
    SingleLineMath {
        expr: String,
    },
    TableRow {
        table_id: usize,
        role: TableRowKind,
        is_last_row: bool,
        cells: Vec<TableCell>,
        alignments: Arc<[TableAlign]>,
    },
    Image {
        alt: String,
        target: String,
        max_width: Option<f32>,
        is_wikilink: bool,
    },
    Rule,
}

/// Inline visual span with exact source-relative byte ranges so Live Preview can expand
/// ONLY the span the caret is currently touching.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineSpan {
    pub text: String,
    pub style: InlineStyle,
    /// Byte range covering delimiters + content inside the sliced text passed to `parse_inline_spans`.
    pub full_range: Range<usize>,
    /// Byte range covering the inner visible content (without Markdown delimiters).
    pub inner_range: Range<usize>,
    /// Optional resolved target (e.g. WikiLink note target or link destination).
    pub target: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct InlineStyle {
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub math: bool,
    pub strikethrough: bool,
    pub highlight: bool,
    pub link: bool,
    pub wikilink: bool,
}

impl InlineStyle {
    pub fn is_plain(self) -> bool {
        !self.bold
            && !self.italic
            && !self.code
            && !self.math
            && !self.strikethrough
            && !self.highlight
            && !self.link
            && !self.wikilink
    }
}

/// Use the same CommonMark extensions for outline ranges, preview headings and exports.
pub(crate) fn parser_options() -> MdOptions {
    MdOptions::ENABLE_STRIKETHROUGH | MdOptions::ENABLE_TASKLISTS | MdOptions::ENABLE_TABLES
        | MdOptions::ENABLE_FOOTNOTES | MdOptions::ENABLE_MATH
}

/// Extracts document headings with line indices, skipping leading YAML frontmatter.
pub fn extract_outline(markdown: &str) -> Vec<OutlineItem> {
    let options = parser_options();
    let line_starts = compute_line_starts(markdown);
    let fm_end_byte = frontmatter_byte_len(markdown);
    let body = &markdown[fm_end_byte..];
    let parser = Parser::new_ext(body, options).into_offset_iter();

    let mut items = Vec::new();
    let mut current: Option<(u8, usize, String)> = None;

    for (event, range) in parser {
        let abs_start = fm_end_byte + range.start;
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                current = Some((heading_level_num(level), abs_start, String::new()));
            }
            Event::Text(text) | Event::Code(text) | Event::InlineMath(text) | Event::DisplayMath(text) => {
                if let Some((_, _, ref mut title)) = current {
                    title.push_str(&text);
                }
            }
            Event::SoftBreak | Event::HardBreak => {
                if let Some((_, _, ref mut title)) = current {
                    title.push(' ');
                }
            }
            Event::End(TagEnd::Heading(_)) => {
                if let Some((level, byte_offset, title)) = current.take() {
                    let trimmed = title.trim();
                    if !trimmed.is_empty() {
                        let line = byte_to_line(&line_starts, byte_offset);
                        let end = fm_end_byte + range.end;
                        let end_line = if line_starts.get(line + 1).is_some_and(|&next| next < end) {
                            byte_to_line(&line_starts, end - 1)
                        } else {
                            line
                        };
                        items.push(OutlineItem {
                            level,
                            title: trimmed.to_owned(),
                            line,
                            end_line,
                        });
                    }
                }
            }
            _ => {}
        }
    }

    items
}

/// Classifies every line of `markdown` and returns both per-line kinds and GFM table blocks.
#[cfg(test)]
pub fn classify_document(markdown: &str) -> (Vec<LineKind>, Vec<TableBlock>) {
    let raw_lines: Vec<&str> = markdown
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    classify_lines(&raw_lines)
}

// At 56 bytes each, two cell arrays at this limit use ~14 MiB before
// strings and inline spans. Keep an oversized table editable as source.
const PREVIEW_TABLE_CELLS: usize = 128 * 1024;

/// Classify source lines, sharing table metadata and retaining source byte ranges.
pub fn classify_lines(raw_lines: &[&str]) -> (Vec<LineKind>, Vec<TableBlock>) {
    if raw_lines.is_empty() {
        return (vec![LineKind::Empty], Vec::new());
    }

    let mut result = vec![LineKind::Paragraph; raw_lines.len()];
    let mut tables = Vec::new();
    let mut remaining_cells = PREVIEW_TABLE_CELLS;
    let mut in_fence: Option<(char, usize, &str)> = None;
    let mut in_math_block: Option<usize> = None;
    let mut next_math_block_id = 0usize;
    let mut i = 0usize;

    if let Some(close_idx) = frontmatter_end(raw_lines.iter().copied()) {
        result[0] = LineKind::FrontmatterFence { opening: true };
        for row_i in 1..close_idx {
            let line = raw_lines[row_i];
            let (k, v) = line
                .split_once(':')
                .map_or((line.trim().to_owned(), String::new()), |(a, b)| {
                    (a.trim().to_owned(), b.trim().to_owned())
                });
            result[row_i] = LineKind::FrontmatterLine { key: k, value: v };
        }
        result[close_idx] = LineKind::FrontmatterFence { opening: false };
        i = close_idx + 1;
    }

    while i < raw_lines.len() {
        let line = raw_lines[i];
        let trimmed = line.trim_start();

        if let Some((fence_ch, fence_len, fence_lang)) = in_fence {
            if is_closing_fence(trimmed, fence_ch, fence_len) {
                in_fence = None;
                result[i] = LineKind::CodeFence {
                    opening: false,
                    lang: String::new(),
                };
            } else {
                result[i] = LineKind::CodeBlockLine {
                    lang: fence_lang.to_owned(),
                };
            }
            i += 1;
            continue;
        }

        if let Some(block_id) = in_math_block {
            if trimmed.trim() == "$$" {
                in_math_block = None;
                result[i] = LineKind::MathFence {
                    opening: false,
                    block_id,
                };
            } else {
                result[i] = LineKind::MathBlockLine { block_id };
            }
            i += 1;
            continue;
        }

        if let Some((fence_ch, fence_len, lang)) = parse_opening_fence(trimmed) {
            in_fence = Some((fence_ch, fence_len, lang));
            result[i] = LineKind::CodeFence {
                opening: true,
                lang: lang.to_owned(),
            };
            i += 1;
            continue;
        }

        // Single-line display math: `$$ expr $$`
        let trimmed_both = trimmed.trim_end();
        if let Some(inner) = trimmed_both
            .strip_prefix("$$")
            .and_then(|s| s.strip_suffix("$$"))
            .map(str::trim)
            && !inner.is_empty()
        {
            result[i] = LineKind::SingleLineMath {
                expr: inner.to_owned(),
            };
            i += 1;
            continue;
        }

        // Multi-line display math block: `$$` ... `$$`
        if trimmed_both == "$$" && raw_lines[i + 1..].iter().any(|l| l.trim() == "$$") {
            let block_id = next_math_block_id;
            next_math_block_id += 1;
            in_math_block = Some(block_id);
            result[i] = LineKind::MathFence {
                opening: true,
                block_id,
            };
            i += 1;
            continue;
        }

        // Obsidian / GitHub Callout block: `> [!NOTE] Optional Title` + following `> ...` lines
        if let Some((kind, title, prefix_bytes)) = parse_callout_header(line) {
            let mut end = i + 1;
            while end < raw_lines.len() && raw_lines[end].trim_start().starts_with('>') {
                end += 1;
            }
            result[i] = LineKind::CalloutHeader {
                kind,
                title,
                is_last: end == i + 1,
                prefix_bytes,
            };
            for row_i in (i + 1)..end {
                let row_line = raw_lines[row_i];
                let trimmed = row_line.trim_start();
                let indent = row_line.len() - trimmed.len();
                let after = &trimmed[1..];
                let extra = if after.starts_with(' ') { 1 } else { 0 };
                result[row_i] = LineKind::CalloutBody {
                    kind,
                    is_last: row_i + 1 == end,
                    prefix_bytes: indent + 1 + extra,
                };
            }
            i = end;
            continue;
        }

        // Detect GFM table block: header row + separator row (+ 0 or more body rows).
        if i + 1 < raw_lines.len()
            && looks_like_table_row(line)
            && looks_like_table_row(raw_lines[i + 1])
            && let Some(mut alignments) = parse_table_separator(raw_lines[i + 1])
        {
            let mut end = i + 2;
            while end < raw_lines.len() && looks_like_table_row(raw_lines[end]) {
                end += 1;
            }
            let cost = raw_lines[i..end].iter().try_fold(remaining_cells, |left, line| {
                left.checked_sub(table_slots(line).take(left + 1).count())
            });
            let Some(left) = cost else {
                i = end;
                continue;
            };
            let sep_cells = split_table_cells_with_ranges(raw_lines[i + 1]);
            remaining_cells = left;
            let header_cells = split_table_cells_with_ranges(line);
            let col_count = header_cells.len().max(alignments.len());
            alignments.resize(col_count, TableAlign::Left);
            let norm_align: Arc<[TableAlign]> = alignments.into();
            let table_id = tables.len();
            result[i] = LineKind::TableRow {
                table_id,
                role: TableRowKind::Header,
                is_last_row: end == i + 2,
                cells: header_cells,
                alignments: norm_align.clone(),
            };

            result[i + 1] = LineKind::TableRow {
                table_id,
                role: TableRowKind::Separator,
                is_last_row: false,
                cells: sep_cells,
                alignments: norm_align.clone(),
            };

            for row_i in (i + 2)..end {
                let cells = split_table_cells_with_ranges(raw_lines[row_i]);
                result[row_i] = LineKind::TableRow {
                    table_id,
                    role: TableRowKind::Body,
                    is_last_row: row_i + 1 == end,
                    cells,
                    alignments: norm_align.clone(),
                };
            }

            tables.push(TableBlock {
                table_id,
                header_line: i,
                separator_line: i + 1,
                last_line: end - 1,
                col_count,
                alignments: norm_align,
            });

            i = end;
            continue;
        }

        result[i] = classify_non_code_line(line);
        i += 1;
    }

    // Resolve ambiguous underlines through the same block parser as the outline.
    // Avoid building a second full string for documents without candidates.
    if raw_lines.windows(2).any(|lines| is_setext_marker(lines[1]) && !lines[0].trim().is_empty()) {
        for item in extract_outline(&raw_lines.join("\n")) {
            if item.end_line <= item.line || !is_setext_marker(raw_lines[item.end_line]) {
                continue;
            }
            let body = &mut result[item.line..item.end_line];
            if body.iter().all(|kind| matches!(kind, LineKind::Paragraph)) {
                body.fill(LineKind::Heading { level: item.level, prefix_bytes: 0 });
                result[item.end_line] = LineKind::Rule;
            }
        }
    }
    (result, tables)
}

pub(crate) fn is_setext_marker(line: &str) -> bool {
    let marker = line.trim();
    marker.starts_with(['-', '=']) && marker.bytes().all(|c| c == marker.as_bytes()[0])
}

impl LineKind {
    pub(crate) fn is_setext_title(&self) -> bool {
        matches!(self, Self::Heading { prefix_bytes: 0, .. })
    }
}

/// Parses lightweight inline Markdown formatting (`**bold**`, `*italic*`, `` `code` ``,
/// `~~strike~~`, `==highlight==`, `[[WikiLink|Alias]]`, `[label](url)`) while preserving exact
/// byte offsets for smart Live Preview.
pub fn parse_inline_spans(text: &str) -> Vec<InlineSpan> {
    const NO_CODE: u8 = 1 << 0;
    const NO_MATH: u8 = 1 << 1;
    const NO_HIGHLIGHT: u8 = 1 << 2;
    const NO_BOLD: u8 = 1 << 3;
    const NO_STRIKE: u8 = 1 << 4;
    const NO_WIKILINK: u8 = 1 << 5;
    const NO_ITALIC: u8 = 1 << 6;

    let mut spans = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;
    let mut plain_start = 0;
    let mut exhausted: u8 = 0;
    let mut next_link_start = 0;

    let flush_plain = |spans: &mut Vec<InlineSpan>, start: usize, end: usize| {
        if start < end {
            spans.push(InlineSpan {
                text: text[start..end].to_owned(),
                style: InlineStyle::default(),
                full_range: start..end,
                inner_range: start..end,
                target: None,
            });
        }
    };

    while i < bytes.len() {
        // Inline code: `...`
        if bytes[i] == b'`' && (exhausted & NO_CODE) == 0 {
            if let Some(rel_end) = text[i + 1..].find('`') {
                if rel_end > 0 {
                    flush_plain(&mut spans, plain_start, i);
                    let inner_start = i + 1;
                    let inner_end = inner_start + rel_end;
                    let full_end = inner_end + 1;
                    spans.push(InlineSpan {
                        text: text[inner_start..inner_end].to_owned(),
                        style: InlineStyle {
                            code: true,
                            ..InlineStyle::default()
                        },
                        full_range: i..full_end,
                        inner_range: inner_start..inner_end,
                        target: None,
                    });
                    i = full_end;
                    plain_start = i;
                    continue;
                }
            } else {
                exhausted |= NO_CODE;
            }
        }

        // Inline math: `$...$` (not `$$`, and non-empty without leading/trailing space)
        if bytes[i] == b'$' && !text[i..].starts_with("$$") && (exhausted & NO_MATH) == 0 {
            if let Some(rel_end) = text[i + 1..].find('$') {
                if rel_end > 0
                    && !text[i + 1..i + 1 + rel_end].starts_with(' ')
                    && !text[i + 1..i + 1 + rel_end].ends_with(' ')
                {
                    flush_plain(&mut spans, plain_start, i);
                    let inner_start = i + 1;
                    let inner_end = inner_start + rel_end;
                    let full_end = inner_end + 1;
                    let formatted = crate::math::format_latex_inline(&text[inner_start..inner_end]);
                    spans.push(InlineSpan {
                        text: formatted,
                        style: InlineStyle {
                            math: true,
                            ..InlineStyle::default()
                        },
                        full_range: i..full_end,
                        inner_range: inner_start..inner_end,
                        target: None,
                    });
                    i = full_end;
                    plain_start = i;
                    continue;
                }
            } else {
                exhausted |= NO_MATH;
            }
        }

        // Obsidian highlight: ==...==
        if text[i..].starts_with("==") && (exhausted & NO_HIGHLIGHT) == 0 {
            if let Some(rel_end) = text[i + 2..].find("==") {
                if rel_end > 0 {
                    flush_plain(&mut spans, plain_start, i);
                    let inner_start = i + 2;
                    let inner_end = inner_start + rel_end;
                    let full_end = inner_end + 2;
                    spans.push(InlineSpan {
                        text: text[inner_start..inner_end].to_owned(),
                        style: InlineStyle {
                            highlight: true,
                            ..InlineStyle::default()
                        },
                        full_range: i..full_end,
                        inner_range: inner_start..inner_end,
                        target: None,
                    });
                    i = full_end;
                    plain_start = i;
                    continue;
                }
            } else {
                exhausted |= NO_HIGHLIGHT;
            }
        }

        // Bold: **...**
        if text[i..].starts_with("**") && (exhausted & NO_BOLD) == 0 {
            if let Some(rel_end) = text[i + 2..].find("**") {
                if rel_end > 0 {
                    flush_plain(&mut spans, plain_start, i);
                    let inner_start = i + 2;
                    let inner_end = inner_start + rel_end;
                    let full_end = inner_end + 2;
                    spans.push(InlineSpan {
                        text: text[inner_start..inner_end].to_owned(),
                        style: InlineStyle {
                            bold: true,
                            ..InlineStyle::default()
                        },
                        full_range: i..full_end,
                        inner_range: inner_start..inner_end,
                        target: None,
                    });
                    i = full_end;
                    plain_start = i;
                    continue;
                }
            } else {
                exhausted |= NO_BOLD;
            }
        }

        // Strikethrough: ~~...~~
        if text[i..].starts_with("~~") && (exhausted & NO_STRIKE) == 0 {
            if let Some(rel_end) = text[i + 2..].find("~~") {
                if rel_end > 0 {
                    flush_plain(&mut spans, plain_start, i);
                    let inner_start = i + 2;
                    let inner_end = inner_start + rel_end;
                    let full_end = inner_end + 2;
                    spans.push(InlineSpan {
                        text: text[inner_start..inner_end].to_owned(),
                        style: InlineStyle {
                            strikethrough: true,
                            ..InlineStyle::default()
                        },
                        full_range: i..full_end,
                        inner_range: inner_start..inner_end,
                        target: None,
                    });
                    i = full_end;
                    plain_start = i;
                    continue;
                }
            } else {
                exhausted |= NO_STRIKE;
            }
        }

        // Obsidian WikiLink: [[Target]] or [[Target|Alias]] (not preceded by `!`)
        if text[i..].starts_with("[[")
            && (i == 0 || bytes[i - 1] != b'!')
            && (exhausted & NO_WIKILINK) == 0
        {
            if let Some((inner_range, target, end_idx)) = parse_wikilink_at(text, i) {
                flush_plain(&mut spans, plain_start, i);
                spans.push(InlineSpan {
                    text: text[inner_range.clone()].to_owned(),
                    style: InlineStyle {
                        wikilink: true,
                        ..InlineStyle::default()
                    },
                    full_range: i..end_idx,
                    inner_range,
                    target: Some(target),
                });
                i = end_idx;
                plain_start = i;
                continue;
            } else if !text[i + 2..].contains("]]") {
                exhausted |= NO_WIKILINK;
            }
        }

        // 只跳过已排除的普通链接起点，区间内的双链和其他行内语法仍照常解析。
        if bytes[i] == b'[' && i >= next_link_start && (i == 0 || bytes[i - 1] != b'!') {
            match parse_link_at(text, i) {
                Ok((label_range, url, end_idx)) => {
                    flush_plain(&mut spans, plain_start, i);
                    spans.push(InlineSpan {
                        text: text[label_range.clone()].to_owned(),
                        style: InlineStyle {
                            link: true,
                            ..InlineStyle::default()
                        },
                        full_range: i..end_idx,
                        inner_range: label_range,
                        target: Some(url),
                    });
                    i = end_idx;
                    plain_start = i;
                    continue;
                }
                Err(next) => next_link_start = next,
            }
        }

        // Italic: *...*
        if bytes[i] == b'*' && !text[i..].starts_with("**") && (exhausted & NO_ITALIC) == 0 {
            if let Some(rel_end) = text[i + 1..].find('*') {
                if rel_end > 0 {
                    flush_plain(&mut spans, plain_start, i);
                    let inner_start = i + 1;
                    let inner_end = inner_start + rel_end;
                    let full_end = inner_end + 1;
                    spans.push(InlineSpan {
                        text: text[inner_start..inner_end].to_owned(),
                        style: InlineStyle {
                            italic: true,
                            ..InlineStyle::default()
                        },
                        full_range: i..full_end,
                        inner_range: inner_start..inner_end,
                        target: None,
                    });
                    i = full_end;
                    plain_start = i;
                    continue;
                }
            } else {
                exhausted |= NO_ITALIC;
            }
        }

        let ch_len = text[i..].chars().next().map_or(1, char::len_utf8);
        i += ch_len;
    }

    flush_plain(&mut spans, plain_start, bytes.len());
    spans
}

/// Returns the leading syntax prefix byte count (`## `, `- `, `- [x] `, `1. `, `> `) if any.
pub fn line_prefix_bytes(kind: &LineKind) -> usize {
    match kind {
        LineKind::Heading { prefix_bytes, .. }
        | LineKind::Quote { prefix_bytes }
        | LineKind::CalloutBody { prefix_bytes, .. }
        | LineKind::BulletItem { prefix_bytes, .. }
        | LineKind::TaskItem { prefix_bytes, .. }
        | LineKind::OrderedItem { prefix_bytes, .. } => *prefix_bytes,
        _ => 0,
    }
}

/// Returns the byte range of the Markdown line prefix for dimming markers in Source mode.
pub fn prefix_marker_range(kind: &LineKind) -> Option<Range<usize>> {
    match kind {
        LineKind::Heading { prefix_bytes, .. } => Some(0..*prefix_bytes),
        LineKind::Quote { prefix_bytes }
        | LineKind::CalloutHeader { prefix_bytes, .. }
        | LineKind::CalloutBody { prefix_bytes, .. } => Some(0..*prefix_bytes),
        LineKind::BulletItem {
            indent,
            prefix_bytes,
        }
        | LineKind::TaskItem {
            indent,
            prefix_bytes,
            ..
        }
        | LineKind::OrderedItem {
            indent,
            prefix_bytes,
            ..
        } => Some(*indent..*prefix_bytes),
        _ => None,
    }
}

fn parse_callout_header(line: &str) -> Option<(CalloutKind, String, usize)> {
    let indent = line.len() - line.trim_start_matches([' ', '\t']).len();
    let rest = line[indent..].strip_prefix('>')?;
    let trimmed = rest.trim_start();
    let after_open = trimmed.strip_prefix("[!")?;
    let close_bracket = after_open.find(']')?;
    let tag = &after_open[..close_bracket];
    let kind = CalloutKind::parse(tag)?;
    let custom_title = after_open[close_bracket + 1..].trim();
    let title = if custom_title.is_empty() {
        kind.default_title().to_owned()
    } else {
        custom_title.to_owned()
    };
    let prefix_bytes = line.len() - after_open[close_bracket + 1..].len();
    Some((kind, title, prefix_bytes))
}

pub(crate) fn looks_like_table_row(line: &str) -> bool {
    let trimmed = line.trim();
    !trimmed.is_empty() && trimmed.contains('|')
}

/// Splits a GFM table row into cells while preserving each cell's exact byte ranges in `line`.
pub fn split_table_cells_with_ranges(line: &str) -> Vec<TableCell> {
    table_slots(line).map(|r| make_table_cell(line, r.start, r.end)).collect()
}

fn table_slots(line: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    let bytes = line.as_bytes();
    let mut start = 0usize;
    let mut end = bytes.len();

    while start < end && bytes[start].is_ascii_whitespace() {
        start += 1;
    }
    while end > start && bytes[end - 1].is_ascii_whitespace() {
        end -= 1;
    }
    if start < end && bytes[start] == b'|' {
        start += 1;
    }
    if end > start && bytes[end - 1] == b'|' {
        // Keep escaped trailing `\|`
        if end < 2 || bytes[end - 2] != b'\\' {
            end -= 1;
        }
    }

    let mut cell_start = start;
    memchr::memchr_iter(b'|', &bytes[start..end])
        .map(move |i| start + i)
        .filter(move |&i| i == start || bytes[i - 1] != b'\\')
        .chain(std::iter::once(end))
        .map(move |pos| {
            let slot = cell_start..pos;
            cell_start = pos + 1;
            slot
        })
}

fn make_table_cell(line: &str, slot_start: usize, slot_end: usize) -> TableCell {
    let raw = &line[slot_start..slot_end];
    let lead = raw.len() - raw.trim_start().len();
    let trail = raw.len() - raw.trim_end().len();
    let content_range = if slot_start + lead <= slot_end.saturating_sub(trail) {
        (slot_start + lead)..(slot_end - trail)
    } else {
        // Empty or whitespace-only cell: stay strictly on a UTF-8 char boundary
        // (avoids panicking inside multi-byte whitespace like U+3000 or U+00A0!).
        let mid = if raw.starts_with(' ') {
            (slot_start + 1).min(slot_end)
        } else {
            slot_start
        };
        mid..mid
    };
    let text = line[content_range.clone()].replace("\\|", "|");
    TableCell {
        text,
        content_range,
        slot_range: slot_start..slot_end,
    }
}

/// Returns the byte length of a leading YAML Frontmatter block (`---` ... `---`/`...`)
/// including its trailing newline, or `0` if none is present.
pub(crate) fn frontmatter_byte_len(markdown: &str) -> usize {
    let mut offset = 0;
    let lines = markdown.split_inclusive('\n').inspect(|line| offset += line.len());
    if frontmatter_end(lines).is_some() {
        offset
    } else {
        0
    }
}

/// 返回文首 YAML 的结束行号。预览、大纲和导出共用判定，遇到普通正文立即停止。
pub(crate) fn frontmatter_end<'a>(mut lines: impl Iterator<Item = &'a str>) -> Option<usize> {
    if lines.next()?.trim() != "---" {
        return None;
    }
    let mut has_key_value = false;
    for (i, line) in lines.enumerate() {
        let trimmed = line.trim();
        if matches!(trimmed, "---" | "...") {
            return has_key_value.then_some(i + 1);
        }
        if trimmed.is_empty() {
            if i == 0 {
                return None;
            }
            continue;
        }
        // Indented continuation or YAML sequence item (`- item`)
        if line.starts_with(' ') || line.starts_with('\t') || trimmed.starts_with("- ") {
            continue;
        }
        // Markdown ATX heading (`# Title`) is not YAML frontmatter
        if trimmed.starts_with("# ") || trimmed.starts_with("##") {
            return None;
        }
        if trimmed.starts_with('#') {
            continue;
        }
        if let Some((key, _)) = trimmed.split_once(':') {
            let k = key.trim();
            if !k.is_empty()
                && !k.contains(char::is_whitespace)
                && !k.starts_with(['[', '!', '`', '>'])
            {
                has_key_value = true;
                continue;
            }
        }
        return None;
    }
    None
}

fn parse_table_separator(line: &str) -> Option<Vec<TableAlign>> {
    // Validate before scanning body rows. Ordinary lines with pipes must stay O(n).
    table_slots(line).take(PREVIEW_TABLE_CELLS + 1).map(|range| {
        let token = line[range].trim();
        let inner = token.strip_prefix(':').unwrap_or(token);
        let inner = inner.strip_suffix(':').unwrap_or(inner);
        if inner.is_empty() || !inner.bytes().all(|b| b == b'-') {
            return None;
        }
        Some(match (token.starts_with(':'), token.ends_with(':')) {
            (true, true) => TableAlign::Center,
            (false, true) => TableAlign::Right,
            _ => TableAlign::Left,
        })
    }).collect()
}

fn parse_wikilink_at(text: &str, start: usize) -> Option<(Range<usize>, String, usize)> {
    let rest = &text[start + 2..];
    let close = rest.find("]]")?;
    if close == 0 {
        return None;
    }
    let inner = &rest[..close];
    if inner.contains('\n') {
        return None;
    }
    let end_idx = start + 2 + close + 2;
    if let Some(pipe) = inner.find('|') {
        let target = inner[..pipe].trim();
        let alias_start = start + 2 + pipe + 1;
        let alias_end = start + 2 + close;
        if target.is_empty() || alias_start >= alias_end {
            return None;
        }
        Some((alias_start..alias_end, target.to_owned(), end_idx))
    } else {
        let target = inner.trim();
        if target.is_empty() {
            return None;
        }
        Some(((start + 2)..(start + 2 + close), target.to_owned(), end_idx))
    }
}

/// 解析普通链接，匹配失败时返回下一次可能匹配的起点，避免重复搜索同一段文本。
fn parse_link_at(text: &str, start: usize) -> Result<(Range<usize>, String, usize), usize> {
    let label_start = start + 1;
    let label_end = label_start + text[label_start..].find(']').ok_or(text.len())?;
    if label_start == label_end || text.as_bytes().get(label_end + 1) != Some(&b'(') {
        return Err(label_end + 1);
    }
    let url_start = label_end + 2;
    let url_end = url_start + text[url_start..].find(')').ok_or(text.len())?;
    let url = text[url_start..url_end].trim().to_owned();
    Ok((label_start..label_end, url, url_end + 1))
}

/// Parses a standalone image line:
/// - Standard Markdown: `![alt](path/to/image.png)` or `![alt](<path with spaces.png> "title")`
/// - Obsidian embed: `![[image.png]]` or `![[image.png|400]]`
fn parse_standalone_image(trimmed: &str) -> Option<LineKind> {
    // Obsidian image embed: ![[target]] or ![[target|width]]
    if let Some(rest) = trimmed.strip_prefix("![[")
        && let Some(inner) = rest.strip_suffix("]]")
        && !inner.is_empty()
        && !inner.contains("]]")
    {
        let (target_raw, max_width) = if let Some(pipe) = inner.find('|') {
            let t = inner[..pipe].trim();
            let meta = inner[pipe + 1..].trim();
            let w = meta
                .split('x')
                .next()
                .and_then(|s| s.parse::<f32>().ok())
                .filter(|&v| v > 16.0);
            (t, w)
        } else {
            (inner.trim(), None)
        };
        if is_image_path_like(target_raw) {
            return Some(LineKind::Image {
                alt: target_raw.to_owned(),
                target: target_raw.to_owned(),
                max_width,
                is_wikilink: true,
            });
        }
    }

    // Standard Markdown image: ![alt](target)
    if let Some(rest) = trimmed.strip_prefix("![")
        && let Some(close_bracket) = rest.find("](")
        && trimmed.ends_with(')')
    {
        let alt = rest[..close_bracket].trim().to_owned();
        let after = &rest[close_bracket + 2..rest.len() - 1].trim();
        if !after.is_empty() {
            let target = if let Some(inner) = after.strip_prefix('<') {
                inner.split('>').next().unwrap_or("").trim().to_owned()
            } else {
                // Drop optional `"title"` suffix
                after
                    .split_once(" \"")
                    .map_or(*after, |(path, _)| path)
                    .trim()
                    .to_owned()
            };
            if !target.is_empty() {
                return Some(LineKind::Image {
                    alt,
                    target,
                    max_width: None,
                    is_wikilink: false,
                });
            }
        }
    }

    None
}

pub(crate) fn is_image_path_like(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    [".png", ".jpg", ".jpeg", ".gif", ".webp", ".bmp"]
        .iter()
        .any(|ext| lower.ends_with(ext))
}

pub(crate) fn classify_non_code_line(line: &str) -> LineKind {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return LineKind::Empty;
    }
    if is_thematic_break(trimmed) {
        return LineKind::Rule;
    }
    if let Some(img) = parse_standalone_image(trimmed) {
        return img;
    }

    let hash_count = line.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hash_count) {
        let after = &line[hash_count..];
        if after.is_empty() || after.starts_with(' ') || after.starts_with('\t') {
            let prefix_bytes = if after.is_empty() {
                hash_count
            } else {
                hash_count + 1
            };
            return LineKind::Heading {
                level: hash_count as u8,
                prefix_bytes,
            };
        }
    }

    let indent = line.len() - line.trim_start_matches([' ', '\t']).len();
    let rest = &line[indent..];

    if let Some(after_gt) = rest.strip_prefix('>') {
        let extra = if after_gt.starts_with(' ') { 1 } else { 0 };
        return LineKind::Quote {
            prefix_bytes: indent + 1 + extra,
        };
    }

    for (marker, checked) in [
        ("- [ ] ", false),
        ("- [x] ", true),
        ("- [X] ", true),
        ("* [ ] ", false),
        ("* [x] ", true),
        ("* [X] ", true),
    ] {
        if rest.starts_with(marker) {
            return LineKind::TaskItem {
                indent,
                prefix_bytes: indent + marker.len(),
                checked,
            };
        }
    }

    for marker in ["- ", "* ", "+ "] {
        if rest.starts_with(marker) {
            return LineKind::BulletItem {
                indent,
                prefix_bytes: indent + marker.len(),
            };
        }
    }

    let digits = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits > 0 && rest[digits..].starts_with(". ") {
        return LineKind::OrderedItem {
            indent,
            prefix_bytes: indent + digits + 2,
            number: rest[..digits + 1].to_owned(),
        };
    }

    LineKind::Paragraph
}

fn is_thematic_break(trimmed: &str) -> bool {
    if trimmed.len() < 3 {
        return false;
    }
    let Some(first) = trimmed.chars().next() else {
        return false;
    };
    if !matches!(first, '-' | '*' | '_') {
        return false;
    }
    let mut count = 0;
    for ch in trimmed.chars() {
        if ch == first {
            count += 1;
        } else if ch != ' ' {
            return false;
        }
    }
    count >= 3
}

/// 预览和导出共用围栏符号、起始长度及语言标识。
pub(crate) fn parse_opening_fence(trimmed: &str) -> Option<(char, usize, &str)> {
    let ch = trimmed.chars().next()?;
    if ch != '`' && ch != '~' {
        return None;
    }
    let count = trimmed.chars().take_while(|&c| c == ch).count();
    if count < 3 {
        return None;
    }
    let info = trimmed[count..].trim();
    if ch == '`' && info.contains('`') {
        return None;
    }
    let lang = info.split_whitespace().next().unwrap_or("");
    Some((ch, count, lang))
}

/// 结束围栏必须与起始符号一致且长度不短于起始围栏。
pub(crate) fn is_closing_fence(trimmed: &str, fence_ch: char, fence_len: usize) -> bool {
    let count = trimmed.chars().take_while(|&c| c == fence_ch).count();
    count >= fence_len && trimmed[count..].trim().is_empty()
}

fn heading_level_num(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

fn compute_line_starts(text: &str) -> Vec<usize> {
    let mut starts = vec![0];
    for (idx, b) in text.bytes().enumerate() {
        if b == b'\n' {
            starts.push(idx + 1);
        }
    }
    starts
}

fn byte_to_line(line_starts: &[usize], byte_offset: usize) -> usize {
    match line_starts.binary_search(&byte_offset) {
        Ok(i) => i,
        Err(i) => i.saturating_sub(1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outline_extracts_cjk_headings_with_line_numbers() {
        let doc = "# Vellir 简介\n\n正文内容\n\n## 核心特性\n### 纯 Rust 渲染\n";
        let outline = extract_outline(doc);
        assert_eq!(outline.len(), 3);
        assert_eq!(outline[0].level, 1);
        assert_eq!(outline[0].title, "Vellir 简介");
        assert_eq!(outline[0].line, 0);
        assert_eq!(outline[1].level, 2);
        assert_eq!(outline[1].title, "核心特性");
        assert_eq!(outline[1].line, 4);
        assert_eq!(outline[2].level, 3);
        assert_eq!(outline[2].title, "纯 Rust 渲染");
        assert_eq!(outline[2].line, 5);
    }

    #[test]
    fn classifies_code_fences_and_tasks() {
        let doc = "# Title\n- [x] Done\n```rust\nlet x = 1;\n```\n---";
        let (kinds, _) = classify_document(doc);
        assert_eq!(
            kinds[0],
            LineKind::Heading {
                level: 1,
                prefix_bytes: 2
            }
        );
        assert_eq!(
            kinds[1],
            LineKind::TaskItem {
                indent: 0,
                prefix_bytes: 6,
                checked: true
            }
        );
        assert_eq!(
            kinds[2],
            LineKind::CodeFence {
                opening: true,
                lang: "rust".into()
            }
        );
        assert_eq!(
            kinds[3],
            LineKind::CodeBlockLine {
                lang: "rust".into()
            }
        );
        assert_eq!(
            kinds[4],
            LineKind::CodeFence {
                opening: false,
                lang: String::new()
            }
        );
        assert_eq!(kinds[5], LineKind::Rule);
    }

    #[test]
    fn dense_table_falls_back_as_a_whole_without_hiding_following_content() {
        let text = format!("{}|\n{}|\n{}\n# next\n\n|x|y|\n|-|-|", "|H".repeat(200),
            "|---".repeat(200), format!("{}|\n", "|d".repeat(200)).repeat(2000));
        let (kinds, tables) = classify_document(&text);
        assert_eq!(tables.len(), 1);
        assert_eq!(tables[0].col_count, 2);
        assert!(kinds[..2002].iter().all(|kind| *kind == LineKind::Paragraph));
        assert!(matches!(kinds[2003], LineKind::Heading { level: 1, .. }));
    }

    #[test]
    fn setext_headings_agree_across_preview_outline_and_export() {
        let doc = "---\ntitle: YAML\n---\n\n一级\n===\n\n两行\n标题\n---\n\n~~~\n伪标题\n===\n~~~\n\n---";
        let (kinds, _) = classify_document(doc);
        let outline = extract_outline(doc);
        let exported = crate::export::doc::parse_export_doc("title", doc);
        assert_eq!(outline.len(), 2);
        assert_eq!(exported.headings.len(), outline.len());
        for (item, heading) in outline.iter().zip(exported.headings) {
            assert_eq!((item.level, &item.title), (heading.level, &heading.text));
            assert!(kinds[item.line..item.end_line].iter().all(|k| *k == LineKind::Heading { level: item.level, prefix_bytes: 0 }));
            assert_eq!(kinds[item.end_line], LineKind::Rule);
        }
        assert!(matches!(kinds[12], LineKind::CodeBlockLine { .. }));
        assert_eq!(kinds.last(), Some(&LineKind::Rule));
    }

    #[test]
    fn classifies_gfm_table_with_exact_cell_ranges() {
        let line0 = "| 项目 | 默认编码 | 备注 |";
        let line1 = "| :--- | :---: | ---: |";
        let line2 = "| claim | GBK | 历史 |";
        let doc = format!("{line0}\n{line1}\n{line2}");
        let (kinds, tables) = classify_document(&doc);
        assert_eq!(tables.len(), 1);
        assert_eq!(tables[0].col_count, 3);
        assert_eq!(
            tables[0].alignments.as_ref(),
            vec![TableAlign::Left, TableAlign::Center, TableAlign::Right]
        );
        match &kinds[0] {
            LineKind::TableRow { cells, .. } => {
                assert_eq!(&line0[cells[0].content_range.clone()], "项目");
                assert_eq!(&line0[cells[1].content_range.clone()], "默认编码");
                assert_eq!(&line0[cells[2].content_range.clone()], "备注");
            }
            other => panic!("expected Header, got {other:?}"),
        }
    }

    #[test]
    fn inline_spans_preserve_exact_source_ranges() {
        let s = "支持 **粗体**、`代码`、==高亮==、[[笔记|别名]] 和 [官网](https://example.com)";
        let spans = parse_inline_spans(s);
        assert_eq!(&s[spans[1].full_range.clone()], "**粗体**");
        assert_eq!(&s[spans[1].inner_range.clone()], "粗体");
        assert_eq!(&s[spans[3].full_range.clone()], "`代码`");
        assert_eq!(&s[spans[3].inner_range.clone()], "代码");
        assert_eq!(&s[spans[5].full_range.clone()], "==高亮==");
        assert!(spans[5].style.highlight);
        assert_eq!(&s[spans[7].full_range.clone()], "[[笔记|别名]]");
        assert!(spans[7].style.wikilink);
        assert_eq!(spans[7].text, "别名");
        assert_eq!(spans[7].target.as_deref(), Some("笔记"));
        assert_eq!(&s[spans[9].full_range.clone()], "[官网](https://example.com)");
        assert_eq!(&s[spans[9].inner_range.clone()], "官网");
    }

    #[test]
    fn parses_standard_and_obsidian_images() {
        let doc = "![架构图](assets/arch.png)\n![[Pasted image 1.png|420]]";
        let (kinds, _) = classify_document(doc);
        assert_eq!(
            kinds[0],
            LineKind::Image {
                alt: "架构图".into(),
                target: "assets/arch.png".into(),
                max_width: None,
                is_wikilink: false,
            }
        );
        assert_eq!(
            kinds[1],
            LineKind::Image {
                alt: "Pasted image 1.png".into(),
                target: "Pasted image 1.png".into(),
                max_width: Some(420.0),
                is_wikilink: true,
            }
        );
    }

    #[test]
    fn classifies_frontmatter_callouts_and_math() {
        let doc = "---\ntags: [rust, md]\n---\n\n> [!WARNING] 注意\n> 切勿覆盖未保存文件\n\n$$E = mc^2$$";
        let (kinds, _) = classify_document(doc);
        assert_eq!(kinds[0], LineKind::FrontmatterFence { opening: true });
        assert_eq!(
            kinds[1],
            LineKind::FrontmatterLine {
                key: "tags".into(),
                value: "[rust, md]".into()
            }
        );
        assert_eq!(kinds[2], LineKind::FrontmatterFence { opening: false });
        assert!(matches!(
            kinds[4],
            LineKind::CalloutHeader {
                kind: CalloutKind::Warning,
                is_last: false,
                ..
            }
        ));
        assert!(matches!(
            kinds[5],
            LineKind::CalloutBody {
                kind: CalloutKind::Warning,
                is_last: true,
                ..
            }
        ));
        assert_eq!(
            kinds[7],
            LineKind::SingleLineMath {
                expr: "E = mc^2".into()
            }
        );
    }

    #[test]
    fn table_fullwidth_and_nbsp_cells_do_not_panic() {
        let doc = "| H1 | H2 |\n| --- | --- |\n| \u{3000} | \u{00A0} |";
        let (kinds, tables) = classify_document(doc);
        assert_eq!(tables.len(), 1);
        match &kinds[2] {
            LineKind::TableRow { cells, .. } => {
                assert_eq!(cells.len(), 2);
                assert_eq!(cells[0].text, "");
                assert_eq!(cells[1].text, "");
            }
            other => panic!("expected TableRow, got {other:?}"),
        }
    }

    #[test]
    fn outline_skips_yaml_frontmatter_and_preserves_line_numbers() {
        let doc = "---\ntitle: Demo\ntags: [rust]\n---\n\n# Real Heading\n\n## Sub\n";
        let items = extract_outline(doc);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].title, "Real Heading");
        assert_eq!(items[0].line, 5);
        assert_eq!(items[1].title, "Sub");
        assert_eq!(items[1].line, 7);
    }

    #[test]
    fn leading_horizontal_rule_is_not_misread_as_frontmatter() {
        let doc = "---\n\n# 第一章\n\n正文\n\n---\n\n第二章\n";
        assert_eq!(frontmatter_byte_len(doc), 0);
        let (kinds, _) = classify_document(doc);
        assert_eq!(kinds[0], LineKind::Rule);
        let items = extract_outline(doc);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "第一章");
    }

    // 提示块正文前的缩进可能含有多字节空白，折行起点必须落在字符边界。
    #[test]
    fn callout_body_indent_preserves_utf8_boundary() {
        for indent in [" ", "\t", "\u{3000}", "\u{00a0}", " \u{3000}\t"] {
            let body = format!("{indent}> 正文");
            let (kinds, _) = classify_lines(&["> [!NOTE] 提示", &body]);
            assert!(matches!(kinds[1], LineKind::CalloutBody { .. }));
            assert_eq!(&body[line_prefix_bytes(&kinds[1])..], "正文");
        }
    }

    #[test]
    fn unmatched_delimiters_stay_linear_and_lossless() {
        let line = "[a $b *c `d ".repeat(2000);
        let spans = parse_inline_spans(&line);
        let reconstructed: String = spans.iter().map(|s| &line[s.full_range.clone()]).collect();
        assert_eq!(reconstructed, line);
    }

    /// 大量普通方括号后仍能识别双链和普通链接，空标签与未闭合链接保留原文。
    #[test]
    fn literal_brackets_preserve_later_links() {
        let prefix = "[1] ".repeat(10_000);
        let line = format!("{prefix}[]() [外层 [[笔记|别名]]] [甲[乙]( url )[丙]() [缺尾]( [末尾](");
        let spans = parse_inline_spans(&line);
        assert_eq!(spans.len(), 6);
        assert_eq!(spans[0].text, format!("{prefix}[]() [外层 "));
        assert!(spans[1].style.wikilink);
        assert_eq!(&line[spans[1].inner_range.clone()], "别名");
        assert_eq!(spans[2].text, "] ");
        assert!(spans[3].style.link);
        assert_eq!(&line[spans[3].full_range.clone()], "[甲[乙]( url )");
        assert_eq!(spans[3].target.as_deref(), Some("url"));
        assert_eq!(spans[4].target.as_deref(), Some(""));
        assert_eq!(spans[5].text, " [缺尾]( [末尾](");
    }
}
