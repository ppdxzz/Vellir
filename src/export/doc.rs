//! Unified export intermediate representation (IR) shared by the native Krilla PDF engine
//! and the upgraded standalone HTML exporter.
//!
//! Preserves all Vellir/Obsidian authoring constructs in one canonical AST:
//! - YAML Frontmatter (`---` / `...`)
//! - Headings with deduplicated anchor slugs for PDF bookmarks, TOC, and `#anchor` jumps
//! - Rich inline runs (bold, italic, strikethrough, `==highlight==`, code, `$math$`, links, `[[wikilinks]]`)
//! - Obsidian Callouts (`> [!NOTE]` ...), nested blockquotes, task/bullet/ordered lists
//! - GFM tables with column alignments and rich inline cells
//! - Fenced code blocks, block `$$math$$`, parsed Mermaid diagrams, and manual page breaks
//! - Local/Obsidian images preserving `![[file.png|width]]` sizing hints

use std::collections::HashMap;
use std::sync::Arc;

use pulldown_cmark::{
    Alignment, CodeBlockKind, CowStr, Event, HeadingLevel, Options as MdOptions, Parser, Tag,
    TagEnd,
};

use crate::markdown::{CalloutKind, TableAlign, frontmatter_byte_len, is_closing_fence, is_image_path_like, parse_opening_fence};
use crate::mermaid::{MermaidDiagram, parse_mermaid};

const WIDTH_TITLE_PREFIX: &str = "\x1fvellir-w:";

#[derive(Debug, Clone)]
pub struct ExportDoc {
    pub title: String,
    pub frontmatter: Vec<(String, String)>,
    pub headings: Vec<HeadingEntry>,
    pub blocks: Vec<Block>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadingEntry {
    pub id: String,
    pub level: u8,
    pub text: String,
}

#[derive(Debug, Clone)]
#[allow(clippy::enum_variant_names)]
pub enum Block {
    Heading {
        level: u8,
        id: String,
        runs: Vec<InlineRun>,
    },
    Paragraph(Vec<InlineRun>),
    CodeBlock {
        lang: String,
        code: String,
    },
    MathBlock {
        raw: String,
    },
    Mermaid {
        source: String,
        diagram: MermaidDiagram,
    },
    BlockQuote(Vec<Block>),
    Callout {
        kind: CalloutKind,
        title: String,
        blocks: Vec<Block>,
    },
    List {
        ordered: Option<u64>,
        items: Vec<ListItem>,
    },
    Table {
        alignments: Vec<TableAlign>,
        header: Vec<Vec<InlineRun>>,
        rows: Vec<Vec<Vec<InlineRun>>>,
    },
    Figure {
        src: String,
        alt: String,
        width_px: Option<f32>,
    },
    ThematicBreak,
    PageBreak,
}

#[derive(Debug, Clone)]
pub struct ListItem {
    pub task: Option<bool>,
    pub blocks: Vec<Block>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InlineStyle {
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub highlight: bool,
    pub link: Option<Arc<str>>,
}

#[derive(Debug, Clone)]
pub enum InlineRun {
    Text {
        text: String,
        style: InlineStyle,
    },
    Code {
        text: String,
        style: InlineStyle,
    },
    Math {
        raw: String,
        display: bool,
        style: InlineStyle,
    },
    Image {
        src: String,
        alt: String,
        width_px: Option<f32>,
    },
    SoftBreak,
    HardBreak,
}

/// Parses Markdown source into a canonical `ExportDoc`.
pub fn parse_export_doc(title: &str, markdown: &str) -> ExportDoc {
    let (frontmatter, body_md) = extract_frontmatter(markdown);
    let preprocessed = preprocess_markdown(body_md);

    let mut options = MdOptions::empty();
    options.insert(MdOptions::ENABLE_TABLES);
    options.insert(MdOptions::ENABLE_STRIKETHROUGH);
    options.insert(MdOptions::ENABLE_TASKLISTS);
    options.insert(MdOptions::ENABLE_FOOTNOTES);
    options.insert(MdOptions::ENABLE_MATH);

    let events: Vec<Event<'_>> = Parser::new_ext(&preprocessed, options).collect();
    let mut slug_counts: HashMap<String, usize> = HashMap::new();
    let mut headings = Vec::new();
    let mut idx = 0usize;
    let blocks = parse_blocks(&events, &mut idx, None, &mut slug_counts, &mut headings);

    ExportDoc {
        title: title.to_owned(),
        frontmatter,
        headings,
        blocks,
    }
}

/// Extracts plain text from inline runs (used for TOC entries, PDF bookmarks, and heading slugs).
pub fn runs_plain_text(runs: &[InlineRun]) -> String {
    let mut out = String::new();
    for run in runs {
        match run {
            InlineRun::Text { text, .. } | InlineRun::Code { text, .. } => out.push_str(text),
            InlineRun::Math { raw, .. } => out.push_str(&crate::math::format_latex_inline(raw)),
            InlineRun::Image { alt, .. } => out.push_str(alt),
            InlineRun::SoftBreak | InlineRun::HardBreak => out.push(' '),
        }
    }
    out.trim().to_owned()
}

/// GitHub/Obsidian-compatible heading anchor slug with deduplication (`-1`, `-2`).
pub fn unique_heading_slug(text: &str, counts: &mut HashMap<String, usize>) -> String {
    let mut base = String::with_capacity(text.len());
    let mut prev_dash = false;
    for ch in text.trim().chars() {
        if ch.is_alphanumeric() {
            for lower in ch.to_lowercase() {
                base.push(lower);
            }
            prev_dash = false;
        } else if (ch.is_whitespace() || ch == '-' || ch == '_') && !base.is_empty() && !prev_dash {
            base.push('-');
            prev_dash = true;
        }
    }
    while base.ends_with('-') {
        base.pop();
    }
    if base.is_empty() {
        base.push_str("section");
    }
    // 标题自身可能已经带有数字后缀，生成的完整锚点也要登记。
    let mut next = counts.get(&base).copied().unwrap_or(0);
    if next == 0 {
        counts.insert(base.clone(), 1);
        return base;
    }
    loop {
        let slug = format!("{base}-{next}");
        next += 1;
        if !counts.contains_key(&slug) {
            counts.insert(base, next);
            counts.insert(slug.clone(), 1);
            return slug;
        }
    }
}

fn extract_frontmatter(markdown: &str) -> (Vec<(String, String)>, &str) {
    let fm_len = frontmatter_byte_len(markdown);
    if fm_len == 0 {
        return (Vec::new(), markdown);
    }
    let fm_slice = &markdown[..fm_len];
    let body = &markdown[fm_len..];
    let mut entries: Vec<(String, String)> = Vec::new();
    for line in fm_slice.lines() {
        let trimmed = line.trim();
        if trimmed == "---" || trimmed == "..." || trimmed.is_empty() {
            continue;
        }
        // Support multi-line YAML lists (e.g. `tags:\n  - rust\n  - markdown`).
        if let Some(item) = trimmed.strip_prefix("- ")
            && let Some((_, val)) = entries.last_mut()
        {
            let clean = item.trim();
            if !clean.is_empty() {
                if !val.is_empty() {
                    val.push_str(", ");
                }
                val.push_str(clean);
            }
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim();
            if !key.is_empty() {
                entries.push((key.to_owned(), v.trim().to_owned()));
            }
        }
    }
    (entries, body)
}

/// Preprocesses Obsidian image embeds `![[img.png|400]]`, wikilinks `[[Note|Alias]]`,
/// and multi-line `$$` display math blocks while skipping fenced/indented code and inline code.
fn preprocess_markdown(md: &str) -> String {
    let mut out = String::with_capacity(md.len() + 64);
    let mut in_fence: Option<(char, usize)> = None;
    let mut in_display_math = false;

    for line in md.split('\n') {
        let line_clean = line.strip_suffix('\r').unwrap_or(line);
        let trimmed = line_clean.trim();

        if let Some((fch, flen)) = in_fence {
            if is_closing_fence(trimmed, fch, flen) {
                in_fence = None;
            }
            out.push_str(line_clean);
            out.push('\n');
            continue;
        }
        if !in_display_math && let Some((fch, flen, _)) = parse_opening_fence(trimmed) {
            in_fence = Some((fch, flen));
            out.push_str(line_clean);
            out.push('\n');
            continue;
        }

        if trimmed == "$$" {
            in_display_math = !in_display_math;
            out.push_str(line_clean);
            out.push('\n');
            continue;
        }
        if in_display_math {
            out.push_str(line_clean);
            out.push('\n');
            continue;
        }

        // Manual page break shorthand: `\newpage` on its own line.
        if trimmed == "\\newpage" || trimmed == "\\pagebreak" {
            out.push_str("<!-- pagebreak -->\n");
            continue;
        }

        // Preserve 4-space / tab indented code lines untouched.
        if line_clean.starts_with("    ")
            || line_clean.starts_with('\t')
            || (!line_clean.contains("![[") && !line_clean.contains("[["))
        {
            out.push_str(line_clean);
            out.push('\n');
            continue;
        }

        expand_obsidian_line(line_clean, &mut out);
        out.push('\n');
    }
    out
}

fn expand_obsidian_line(line: &str, out: &mut String) {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        // Skip inline code spans faithfully.
        if bytes[i] == b'`' {
            let tick_len = bytes[i..].iter().take_while(|&&b| b == b'`').count();
            let ticks = &line[i..i + tick_len];
            if let Some(close_rel) = line[i + tick_len..].find(ticks) {
                let end = i + tick_len + close_rel + tick_len;
                out.push_str(&line[i..end]);
                i = end;
                continue;
            }
        }
        // Obsidian image embed `![[file name.png|400]]`
        if line[i..].starts_with("![[")
            && let Some(end_rel) = line[i + 3..].find("]]")
        {
            let inner = &line[i + 3..i + 3 + end_rel];
            if !inner.contains("![[") {
                let mut parts = inner.split('|');
                let target = parts.next().unwrap_or("").trim();
                let width_hint = parts
                    .next()
                    .and_then(|s| s.trim().split('x').next())
                    .and_then(|s| s.trim().parse::<f32>().ok())
                    .filter(|w| *w >= 16.0 && *w <= 4000.0);
                if !target.is_empty() && is_image_path_like(target) {
                    if let Some(w) = width_hint {
                        out.push_str(&format!("![](<{target}> \"{WIDTH_TITLE_PREFIX}{w}\")"));
                    } else {
                        out.push_str(&format!("![](<{target}>)"));
                    }
                    i += 3 + end_rel + 2;
                    continue;
                }
            }
        }
        // Obsidian wikilink `[[Target|Alias]]` or `[[#Heading]]`
        if line[i..].starts_with("[[")
            && (i == 0 || bytes[i - 1] != b'!')
            && let Some(end_rel) = line[i + 2..].find("]]")
        {
            let inner = &line[i + 2..i + 2 + end_rel];
            if !inner.is_empty() && !inner.contains("[[") && !inner.contains('\n') {
                let (target, alias) = match inner.split_once('|') {
                    Some((t, a)) => (t.trim(), a.trim()),
                    None => (inner.trim(), inner.trim().trim_start_matches('#')),
                };
                let label = if alias.is_empty() { target } else { alias };
                if let Some(anchor) = target.strip_prefix('#') {
                    let mut dummy = HashMap::new();
                    let slug = unique_heading_slug(anchor, &mut dummy);
                    out.push_str(&format!("[{label}](#{slug})"));
                } else {
                    out.push_str(label);
                }
                i += 2 + end_rel + 2;
                continue;
            }
        }

        let ch_len = line[i..].chars().next().map_or(1, char::len_utf8);
        out.push_str(&line[i..i + ch_len]);
        i += ch_len;
    }
}

fn heading_level_u8(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

fn map_alignment(a: Alignment) -> TableAlign {
    match a {
        Alignment::Center => TableAlign::Center,
        Alignment::Right => TableAlign::Right,
        Alignment::Left | Alignment::None => TableAlign::Left,
    }
}

fn parse_blocks(
    events: &[Event<'_>],
    idx: &mut usize,
    stop_tag: Option<TagEnd>,
    slug_counts: &mut HashMap<String, usize>,
    headings: &mut Vec<HeadingEntry>,
) -> Vec<Block> {
    let mut blocks = Vec::new();
    while *idx < events.len() {
        if let Some(stop) = stop_tag
            && matches!(&events[*idx], Event::End(end) if tag_end_matches(*end, stop))
        {
            *idx += 1;
            break;
        }
        if let Some(block) = parse_one_block(events, idx, slug_counts, headings) {
            blocks.push(block);
        }
    }
    blocks
}

fn parse_one_block(
    events: &[Event<'_>],
    idx: &mut usize,
    slug_counts: &mut HashMap<String, usize>,
    headings: &mut Vec<HeadingEntry>,
) -> Option<Block> {
    if *idx >= events.len() {
        return None;
    }
    match &events[*idx] {
        Event::Start(Tag::Heading { level, .. }) => {
            let lvl = heading_level_u8(*level);
            *idx += 1;
            let runs = parse_inline_runs(events, idx, TagEnd::Heading(*level));
            let plain = runs_plain_text(&runs);
            let id = unique_heading_slug(&plain, slug_counts);
            headings.push(HeadingEntry {
                id: id.clone(),
                level: lvl,
                text: plain,
            });
            Some(Block::Heading {
                level: lvl,
                id,
                runs,
            })
        }
        Event::Start(Tag::Paragraph) => {
            *idx += 1;
            let runs = parse_inline_runs(events, idx, TagEnd::Paragraph);
            if runs.len() == 1
                && let InlineRun::Image {
                    src,
                    alt,
                    width_px,
                } = &runs[0]
            {
                Some(Block::Figure {
                    src: src.clone(),
                    alt: alt.clone(),
                    width_px: *width_px,
                })
            } else if runs.len() == 1
                && let InlineRun::Math { raw, display, .. } = &runs[0]
                && (*display || raw.contains('\n'))
            {
                Some(Block::MathBlock {
                    raw: raw.trim().to_owned(),
                })
            } else if !runs.is_empty() {
                Some(Block::Paragraph(runs))
            } else {
                None
            }
        }
        Event::Start(Tag::CodeBlock(kind)) => {
            let lang = match kind {
                CodeBlockKind::Fenced(info) => {
                    info.split_whitespace().next().unwrap_or("").to_owned()
                }
                CodeBlockKind::Indented => String::new(),
            };
            *idx += 1;
            let mut code = String::new();
            while *idx < events.len() {
                match &events[*idx] {
                    Event::Text(t) | Event::Code(t) => code.push_str(t),
                    Event::End(TagEnd::CodeBlock) => {
                        *idx += 1;
                        break;
                    }
                    _ => {}
                }
                *idx += 1;
            }
            if lang.eq_ignore_ascii_case("mermaid") {
                let diagram = parse_mermaid(&code);
                Some(Block::Mermaid {
                    source: code,
                    diagram,
                })
            } else if lang.eq_ignore_ascii_case("math") || lang.eq_ignore_ascii_case("latex") {
                Some(Block::MathBlock {
                    raw: code.trim().to_owned(),
                })
            } else {
                Some(Block::CodeBlock { lang, code })
            }
        }
        Event::DisplayMath(raw) => {
            *idx += 1;
            Some(Block::MathBlock {
                raw: raw.trim().to_owned(),
            })
        }
        Event::Start(Tag::BlockQuote(kind)) => {
            let stop = TagEnd::BlockQuote(*kind);
            *idx += 1;
            let inner = parse_blocks(events, idx, Some(stop), slug_counts, headings);
            match try_extract_callout(inner) {
                Ok((ckind, ctitle, body)) => Some(Block::Callout {
                    kind: ckind,
                    title: ctitle,
                    blocks: body,
                }),
                Err(orig) => Some(Block::BlockQuote(orig)),
            }
        }
        Event::Start(Tag::List(start)) => {
            let ordered = *start;
            let stop = TagEnd::List(ordered.is_some());
            *idx += 1;
            let mut items = Vec::new();
            while *idx < events.len() {
                match &events[*idx] {
                    Event::End(end) if tag_end_matches(*end, stop) => {
                        *idx += 1;
                        break;
                    }
                    Event::Start(Tag::Item) => {
                        *idx += 1;
                        items.push(parse_list_item(events, idx, slug_counts, headings));
                    }
                    _ => *idx += 1,
                }
            }
            Some(Block::List { ordered, items })
        }
        Event::Start(Tag::Table(aligns)) => {
            let alignments = aligns.iter().copied().map(map_alignment).collect();
            *idx += 1;
            let (header, rows) = parse_table(events, idx);
            Some(Block::Table {
                alignments,
                header,
                rows,
            })
        }
        Event::Rule => {
            *idx += 1;
            Some(Block::ThematicBreak)
        }
        Event::Html(raw) => {
            let is_pb = is_pagebreak_html(raw);
            *idx += 1;
            is_pb.then_some(Block::PageBreak)
        }
        Event::Start(Tag::FootnoteDefinition(label)) => {
            let label = label.to_string();
            *idx += 1;
            let mut inner = parse_blocks(
                events,
                idx,
                Some(TagEnd::FootnoteDefinition),
                slug_counts,
                headings,
            );
            let mut prefix = vec![
                InlineRun::Text {
                    text: format!("[{label}] "),
                    style: InlineStyle {
                        bold: true,
                        ..InlineStyle::default()
                    },
                },
            ];
            if let Some(Block::Paragraph(first_runs)) = inner.first_mut() {
                prefix.append(first_runs);
                *first_runs = prefix;
                if inner.len() == 1 {
                    return inner.pop();
                }
            } else {
                inner.insert(0, Block::Paragraph(prefix));
            }
            Some(Block::BlockQuote(inner))
        }
        Event::Start(Tag::HtmlBlock) => {
            *idx += 1;
            let mut raw = String::new();
            while *idx < events.len() {
                match &events[*idx] {
                    Event::Html(t) | Event::Text(t) => raw.push_str(t),
                    Event::End(TagEnd::HtmlBlock) => {
                        *idx += 1;
                        break;
                    }
                    _ => {}
                }
                *idx += 1;
            }
            is_pagebreak_html(&raw).then_some(Block::PageBreak)
        }
        _ => {
            *idx += 1;
            None
        }
    }
}

fn tag_end_matches(a: TagEnd, b: TagEnd) -> bool {
    match (a, b) {
        (TagEnd::BlockQuote(_), TagEnd::BlockQuote(_)) => true,
        (TagEnd::List(_), TagEnd::List(_)) => true,
        (TagEnd::Heading(_), TagEnd::Heading(_)) => true,
        _ => a == b,
    }
}

fn is_pagebreak_html(raw: &str) -> bool {
    let lower = raw.trim().to_ascii_lowercase();
    lower.contains("pagebreak")
        || lower.contains("page-break")
        || lower.contains("break-after: page")
        || lower.contains("break-after:page")
}

/// Checks if a parsed blockquote begins with an Obsidian/GitHub Alert header (`[!NOTE] Title`).
/// Returns `Ok((kind, title, remaining_blocks))` when matched, or `Err(original_blocks)`.
fn try_extract_callout(mut inner: Vec<Block>) -> Result<(CalloutKind, String, Vec<Block>), Vec<Block>> {
    let Some(Block::Paragraph(first_runs)) = inner.first() else {
        return Err(inner);
    };
    // Collect leading plain text up to first SoftBreak / HardBreak.
    let mut header_text = String::new();
    let mut break_pos = None;
    for (i, run) in first_runs.iter().enumerate() {
        match run {
            InlineRun::Text { text, style }
                if !style.bold && !style.italic && !style.strike && style.link.is_none() =>
            {
                header_text.push_str(text);
            }
            InlineRun::SoftBreak | InlineRun::HardBreak => {
                break_pos = Some(i);
                break;
            }
            _ => return Err(inner),
        }
    }
    let trimmed = header_text.trim_start();
    let Some(after_open) = trimmed.strip_prefix("[!") else {
        return Err(inner);
    };
    let Some(close_idx) = after_open.find(']') else {
        return Err(inner);
    };
    let Some(kind) = CalloutKind::parse(&after_open[..close_idx]) else {
        return Err(inner);
    };
    let custom_title = after_open[close_idx + 1..].trim();
    let title = if custom_title.is_empty() {
        kind.default_title().to_owned()
    } else {
        custom_title.to_owned()
    };

    if let Some(bp) = break_pos {
        if let Block::Paragraph(runs) = &mut inner[0] {
            let remaining: Vec<InlineRun> = runs.drain(bp + 1..).collect();
            if remaining.is_empty() {
                inner.remove(0);
            } else {
                *runs = remaining;
            }
        }
    } else {
        inner.remove(0);
    }
    Ok((kind, title, inner))
}

fn parse_list_item(
    events: &[Event<'_>],
    idx: &mut usize,
    slug_counts: &mut HashMap<String, usize>,
    headings: &mut Vec<HeadingEntry>,
) -> ListItem {
    let mut task = None;
    let mut blocks = Vec::new();
    let mut loose_inlines = Vec::new();
    let mut style = InlineStyle::default();

    let flush_loose = |loose: &mut Vec<InlineRun>, blocks: &mut Vec<Block>| {
        if !loose.is_empty() {
            let runs = apply_highlight_marks(std::mem::take(loose));
            if !runs.is_empty() {
                blocks.push(Block::Paragraph(runs));
            }
        }
    };

    while *idx < events.len() {
        match &events[*idx] {
            Event::End(TagEnd::Item) => {
                *idx += 1;
                break;
            }
            Event::TaskListMarker(checked) => {
                if task.is_none() {
                    task = Some(*checked);
                }
                *idx += 1;
            }
            Event::Start(Tag::Paragraph) => {
                flush_loose(&mut loose_inlines, &mut blocks);
                // Loose task lists (`- [x] a\n\n- [ ] b`) emit `TaskListMarker` right after `Start(Paragraph)`.
                if task.is_none()
                    && let Some(Event::TaskListMarker(checked)) = events.get(*idx + 1)
                {
                    task = Some(*checked);
                }
                if let Some(sub) = parse_one_block(events, idx, slug_counts, headings) {
                    blocks.push(sub);
                }
            }
            Event::Start(
                Tag::Heading { .. }
                | Tag::CodeBlock(_)
                | Tag::BlockQuote(_)
                | Tag::List(_)
                | Tag::Table(_)
                | Tag::HtmlBlock,
            )
            | Event::DisplayMath(_)
            | Event::Rule => {
                flush_loose(&mut loose_inlines, &mut blocks);
                if let Some(sub) = parse_one_block(events, idx, slug_counts, headings) {
                    blocks.push(sub);
                }
            }
            _ => {
                consume_inline_event(events, idx, &mut style, &mut loose_inlines);
            }
        }
    }
    flush_loose(&mut loose_inlines, &mut blocks);
    ListItem { task, blocks }
}

fn parse_table(
    events: &[Event<'_>],
    idx: &mut usize,
) -> (Vec<Vec<InlineRun>>, Vec<Vec<Vec<InlineRun>>>) {
    let mut header = Vec::new();
    let mut rows = Vec::new();
    let mut in_head = false;
    let mut current_row: Vec<Vec<InlineRun>> = Vec::new();

    while *idx < events.len() {
        match &events[*idx] {
            Event::End(TagEnd::Table) => {
                *idx += 1;
                break;
            }
            Event::Start(Tag::TableHead) => {
                in_head = true;
                *idx += 1;
            }
            Event::End(TagEnd::TableHead) => {
                if !current_row.is_empty() {
                    header = std::mem::take(&mut current_row);
                }
                in_head = false;
                *idx += 1;
            }
            Event::Start(Tag::TableRow) => {
                current_row.clear();
                *idx += 1;
            }
            Event::End(TagEnd::TableRow) => {
                let row = std::mem::take(&mut current_row);
                if in_head {
                    header = row;
                } else {
                    rows.push(row);
                }
                *idx += 1;
            }
            Event::Start(Tag::TableCell) => {
                *idx += 1;
                let cell = parse_inline_runs(events, idx, TagEnd::TableCell);
                current_row.push(cell);
            }
            _ => *idx += 1,
        }
    }
    (header, rows)
}

fn parse_inline_runs(events: &[Event<'_>], idx: &mut usize, stop: TagEnd) -> Vec<InlineRun> {
    let mut raw_runs = Vec::new();
    let mut style = InlineStyle::default();
    while *idx < events.len() {
        if matches!(&events[*idx], Event::End(end) if tag_end_matches(*end, stop)) {
            *idx += 1;
            break;
        }
        consume_inline_event(events, idx, &mut style, &mut raw_runs);
    }
    apply_highlight_marks(raw_runs)
}

fn consume_inline_event(
    events: &[Event<'_>],
    idx: &mut usize,
    style: &mut InlineStyle,
    out: &mut Vec<InlineRun>,
) {
    match &events[*idx] {
        Event::Start(Tag::Strong) => {
            style.bold = true;
            *idx += 1;
        }
        Event::End(TagEnd::Strong) => {
            style.bold = false;
            *idx += 1;
        }
        Event::Start(Tag::Emphasis) => {
            style.italic = true;
            *idx += 1;
        }
        Event::End(TagEnd::Emphasis) => {
            style.italic = false;
            *idx += 1;
        }
        Event::Start(Tag::Strikethrough) => {
            style.strike = true;
            *idx += 1;
        }
        Event::End(TagEnd::Strikethrough) => {
            style.strike = false;
            *idx += 1;
        }
        Event::Start(Tag::Link { dest_url, .. }) => {
            style.link = Some(Arc::from(dest_url.as_ref()));
            *idx += 1;
        }
        Event::End(TagEnd::Link) => {
            style.link = None;
            *idx += 1;
        }
        Event::Start(Tag::Image {
            dest_url, title, ..
        }) => {
            let src = dest_url.to_string();
            let width_px = title
                .strip_prefix(WIDTH_TITLE_PREFIX)
                .and_then(|s| s.parse::<f32>().ok());
            *idx += 1;
            let mut alt = String::new();
            while *idx < events.len() {
                match &events[*idx] {
                    Event::Text(t) | Event::Code(t) => alt.push_str(t),
                    Event::End(TagEnd::Image) => {
                        *idx += 1;
                        break;
                    }
                    _ => {}
                }
                *idx += 1;
            }
            out.push(InlineRun::Image { src, alt, width_px });
        }
        Event::Text(t) => {
            push_text_run(out, t, style);
            *idx += 1;
        }
        Event::Code(t) => {
            out.push(InlineRun::Code {
                text: t.to_string(),
                style: style.clone(),
            });
            *idx += 1;
        }
        Event::InlineMath(raw) => {
            out.push(InlineRun::Math {
                raw: raw.to_string(),
                display: false,
                style: style.clone(),
            });
            *idx += 1;
        }
        Event::DisplayMath(raw) => {
            out.push(InlineRun::Math {
                raw: raw.to_string(),
                display: true,
                style: style.clone(),
            });
            *idx += 1;
        }
        Event::SoftBreak => {
            out.push(InlineRun::SoftBreak);
            *idx += 1;
        }
        Event::HardBreak => {
            out.push(InlineRun::HardBreak);
            *idx += 1;
        }
        Event::InlineHtml(html) => {
            let trimmed = html.trim();
            if trimmed.eq_ignore_ascii_case("<br>")
                || trimmed.eq_ignore_ascii_case("<br/>")
                || trimmed.eq_ignore_ascii_case("<br />")
            {
                out.push(InlineRun::HardBreak);
            } else if trimmed.eq_ignore_ascii_case("<mark>") {
                style.highlight = true;
            } else if trimmed.eq_ignore_ascii_case("</mark>") {
                style.highlight = false;
            }
            *idx += 1;
        }
        Event::FootnoteReference(name) => {
            push_text_run(out, &CowStr::from(format!("[{name}]")), style);
            *idx += 1;
        }
        _ => {
            *idx += 1;
        }
    }
}

fn push_text_run(out: &mut Vec<InlineRun>, text: &CowStr<'_>, style: &InlineStyle) {
    if text.is_empty() {
        return;
    }
    if let Some(InlineRun::Text {
        text: prev,
        style: prev_style,
    }) = out.last_mut()
        && prev_style == style
    {
        prev.push_str(text);
        return;
    }
    out.push(InlineRun::Text {
        text: text.to_string(),
        style: style.clone(),
    });
}

/// Pairs `==highlight==` markers strictly within a single inline container (paragraph/heading/cell),
/// leaving odd trailing `==` and code spans untouched.
fn apply_highlight_marks(runs: Vec<InlineRun>) -> Vec<InlineRun> {
    let mut total_eq = 0usize;
    for run in &runs {
        if let InlineRun::Text { text, .. } = run {
            let mut rest = text.as_str();
            while let Some(pos) = rest.find("==") {
                total_eq += 1;
                rest = &rest[pos + 2..];
            }
        }
    }
    let max_paired = total_eq - (total_eq % 2);
    if max_paired < 2 {
        return runs;
    }

    let mut out = Vec::with_capacity(runs.len() + max_paired);
    let mut emitted = 0usize;
    let mut active_hl = false;

    for run in runs {
        match run {
            InlineRun::Text { text, style } if text.contains("==") => {
                let mut cursor = text.as_str();
                while let Some(pos) = cursor.find("==") {
                    if pos > 0 {
                        let mut st = style.clone();
                        st.highlight |= active_hl;
                        out.push(InlineRun::Text {
                            text: cursor[..pos].to_owned(),
                            style: st,
                        });
                    }
                    if emitted < max_paired {
                        emitted += 1;
                        active_hl = !active_hl;
                    } else {
                        let mut st = style.clone();
                        st.highlight |= active_hl;
                        out.push(InlineRun::Text {
                            text: "==".to_owned(),
                            style: st,
                        });
                    }
                    cursor = &cursor[pos + 2..];
                }
                if !cursor.is_empty() {
                    let mut st = style.clone();
                    st.highlight |= active_hl;
                    out.push(InlineRun::Text {
                        text: cursor.to_owned(),
                        style: st,
                    });
                }
            }
            InlineRun::Text { text, mut style } => {
                style.highlight |= active_hl;
                out.push(InlineRun::Text { text, style });
            }
            InlineRun::Code { text, mut style } => {
                style.highlight |= active_hl;
                out.push(InlineRun::Code { text, style });
            }
            InlineRun::Math {
                raw,
                display,
                mut style,
            } => {
                style.highlight |= active_hl;
                out.push(InlineRun::Math {
                    raw,
                    display,
                    style,
                });
            }
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_frontmatter_callouts_math_mermaid_and_obsidian_widths() {
        let md = concat!(
            "---\n",
            "title: 测试文档\n",
            "tags: [rust, pdf]\n",
            "---\n\n",
            "# 第一章 概述\n\n",
            "正文支持 ==高亮 **加粗**==、行内公式 $E = mc^2$ 和 [[#第一章 概述|跳转]]。\n\n",
            "> [!TIP] 提示标题\n",
            "> 卡片正文\n\n",
            "![[diagram 1.png|360]]\n\n",
            "$$\n",
            "x = \\frac{-b \\pm \\sqrt{b^2 - 4ac}}{2a}\n",
            "$$\n\n",
            "```mermaid\n",
            "flowchart LR\n",
            "  A[Start] --> B[End]\n",
            "```\n\n",
            "<!-- pagebreak -->\n\n",
            "## 第二章\n"
        );
        let doc = parse_export_doc("Demo", md);
        assert_eq!(doc.frontmatter.len(), 2);
        assert_eq!(doc.headings.len(), 2);
        assert_eq!(doc.headings[0].id, "第一章-概述");
        assert!(doc.blocks.iter().any(|b| matches!(b, Block::Callout { kind: CalloutKind::Tip, title, .. } if title == "提示标题")));
        assert!(doc.blocks.iter().any(|b| matches!(b, Block::Figure { src, width_px: Some(w), .. } if src == "diagram 1.png" && (*w - 360.0).abs() < 0.5)));
        assert!(doc.blocks.iter().any(|b| matches!(b, Block::MathBlock { .. })));
        assert!(doc.blocks.iter().any(|b| matches!(b, Block::Mermaid { .. })));
        assert!(doc.blocks.iter().any(|b| matches!(b, Block::PageBreak)));
    }

    #[test]
    fn parses_loose_task_lists_multiline_yaml_lists_and_footnotes() {
        let md = "\
---
title: Notes
tags:
  - rust
  - markdown
---

- [x] Done task

- [ ] Open task

See note[^1].

[^1]: Footnote body text.
";
        let doc = parse_export_doc("Notes", md);
        let tags = doc
            .frontmatter
            .iter()
            .find(|(k, _)| k == "tags")
            .map(|(_, v)| v.as_str());
        assert_eq!(tags, Some("rust, markdown"));

        let list = doc
            .blocks
            .iter()
            .find_map(|b| match b {
                Block::List { items, .. } => Some(items),
                _ => None,
            })
            .expect("expected list block");
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].task, Some(true));
        assert_eq!(list[1].task, Some(false));

        let has_labeled_footnote = doc.blocks.iter().any(|b| match b {
            Block::Paragraph(runs) => runs_plain_text(runs).starts_with("[1] Footnote body text."),
            _ => false,
        });
        assert!(has_labeled_footnote);
    }

    /// 重名标题的自动编号和手写编号按出现顺序避让。
    #[test]
    fn anchors_avoid_generated_and_explicit_suffixes() {
        let doc = parse_export_doc("test", "## Foo\n## Foo\n## Foo-1\n## Foo-2\n## Foo");
        let ids: Vec<_> = doc.headings.iter().map(|h| h.id.as_str()).collect();
        assert_eq!(ids, ["foo", "foo-1", "foo-1-1", "foo-2", "foo-3"]);
    }
}
