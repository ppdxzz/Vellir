//! Self-contained HTML export (with embedded Base64 local images and print-ready PDF CSS).

use std::path::Path;

use pulldown_cmark::{CodeBlockKind, CowStr, Event, Options as MdOptions, Parser, Tag, TagEnd, html};

use crate::images::resolve_image_path;
use crate::markdown::{CalloutKind, frontmatter_byte_len, is_image_path_like};
use crate::syntax::{TokenKind, highlight_line};

/// Converts `markdown` into a clean, self-contained HTML5 document with Typora-inspired CSS
/// and print-ready `@media print` styling for crisp macOS PDF printing.
pub fn render_standalone_html(
    title: &str,
    markdown: &str,
    current_file: Option<&Path>,
    workspace_dir: Option<&Path>,
    auto_print: bool,
) -> String {
    let (frontmatter_html, body_md) = split_frontmatter_for_html(markdown);
    let preprocessed = preprocess_obsidian_embeds(body_md);

    let mut options = MdOptions::empty();
    options.insert(MdOptions::ENABLE_TABLES);
    options.insert(MdOptions::ENABLE_STRIKETHROUGH);
    options.insert(MdOptions::ENABLE_TASKLISTS);
    options.insert(MdOptions::ENABLE_FOOTNOTES);

    // Process `pulldown-cmark` AST events directly:
    // 1. Inline local images right on `Tag::Image` (using the raw unescaped URL, including
    //    absolute paths pasted into unsaved drafts!).
    // 2. Transform `==highlight==` strictly within each block (Paragraph / Heading / Item /
    //    TableCell), so `a == b` in one paragraph NEVER pairs across paragraphs with `==mark==`,
    //    while still supporting nested inline formatting like `==你好 **朋友**==`!
    let raw_events: Vec<Event<'_>> = Parser::new_ext(&preprocessed, options).collect();
    let mut events = Vec::with_capacity(raw_events.len());
    let mut block_buf: Vec<Event<'_>> = Vec::new();
    let mut in_inline_block = false;
    let mut active_fenced_code: Option<(String, String)> = None;

    for event in raw_events {
        if let Some((_, buf)) = active_fenced_code.as_mut() {
            match event {
                Event::Text(text) => {
                    buf.push_str(&text);
                    continue;
                }
                Event::End(TagEnd::CodeBlock) => {
                    let (lang, code) = active_fenced_code.take().unwrap();
                    let rendered = render_highlighted_code_block(&lang, &code);
                    let html_ev = Event::Html(CowStr::from(rendered));
                    if in_inline_block {
                        block_buf.push(html_ev);
                    } else {
                        events.push(html_ev);
                    }
                    continue;
                }
                _ => {}
            }
        }

        if let Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(ref lang))) = event {
            let lang_str = lang.split_whitespace().next().unwrap_or("").to_owned();
            active_fenced_code = Some((lang_str, String::new()));
            continue;
        }

        let mapped = match event {
            Event::Start(Tag::Image {
                link_type,
                dest_url,
                title,
                id,
            }) => {
                let resolved_url = if !dest_url.starts_with("http://")
                    && !dest_url.starts_with("https://")
                    && !dest_url.starts_with("data:")
                    && let Some(data_uri) = load_as_data_uri(&dest_url, current_file, workspace_dir)
                {
                    CowStr::from(data_uri)
                } else {
                    dest_url
                };
                Event::Start(Tag::Image {
                    link_type,
                    dest_url: resolved_url,
                    title,
                    id,
                })
            }
            other => other,
        };

        if matches!(
            mapped,
            Event::Start(
                Tag::Paragraph | Tag::Heading { .. } | Tag::TableCell | Tag::Item
            )
        ) {
            if !block_buf.is_empty() {
                flush_block_with_highlights(&mut block_buf, &mut events);
            }
            in_inline_block = true;
            block_buf.push(mapped);
        } else if in_inline_block {
            let closes_block = matches!(
                mapped,
                Event::End(
                    TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::TableCell | TagEnd::Item
                )
            );
            block_buf.push(mapped);
            if closes_block {
                flush_block_with_highlights(&mut block_buf, &mut events);
                in_inline_block = false;
            }
        } else {
            events.push(mapped);
        }
    }
    if !block_buf.is_empty() {
        flush_block_with_highlights(&mut block_buf, &mut events);
    }

    let events = transform_callouts(events);
    let mut body_html = String::new();
    html::push_html(&mut body_html, events.into_iter());

    let print_script = if auto_print {
        "<script>window.addEventListener('load', () => setTimeout(() => window.print(), 180));</script>"
    } else {
        ""
    };

    format!(
        r#"<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{escaped_title}</title>
<style>
  :root {{
    --bg: #ffffff;
    --fg: #1f2328;
    --muted: #656d76;
    --surface: #f6f8fa;
    --border: #d8dee4;
    --accent: #2563eb;
    --mark: rgba(250, 204, 21, 0.35);
    --tok-kw: #6d28d9;
    --tok-ty: #0369a1;
    --tok-str: #15803d;
    --tok-num: #b45309;
    --tok-cmt: #6b7280;
    --tok-fn: #1d4ed8;
    --tok-attr: #be185d;
    --tok-punc: #6b7280;
    --co-note: #2f5bea;
    --co-tip: #16a34a;
    --co-important: #9333ea;
    --co-warning: #d97706;
    --co-caution: #dc2626;
  }}
  @media (prefers-color-scheme: dark) {{
    :root {{
      --bg: #161619;
      --fg: #e4e4e7;
      --muted: #9ca3af;
      --surface: #1f2026;
      --border: #2e303a;
      --accent: #60a5fa;
      --mark: rgba(245, 158, 11, 0.3);
      --tok-kw: #c084fc;
      --tok-ty: #38bdf8;
      --tok-str: #86efac;
      --tok-num: #fdba74;
      --tok-cmt: #737a88;
      --tok-fn: #7aa2f7;
      --tok-attr: #f472b6;
      --tok-punc: #8e93a0;
      --co-note: #6b93ff;
      --co-tip: #42b883;
      --co-important: #c084fc;
      --co-warning: #f59e0b;
      --co-caution: #f87171;
    }}
  }}
  * {{ box-sizing: border-box; }}
  body {{
    margin: 0;
    padding: 40px 24px 80px;
    background: var(--bg);
    color: var(--fg);
    font: 15.5px/1.7 -apple-system, BlinkMacSystemFont, "PingFang SC", "Helvetica Neue", sans-serif;
  }}
  main {{ max-width: 780px; margin: 0 auto; }}
  h1, h2, h3, h4 {{ margin-top: 1.5em; margin-bottom: 0.6em; line-height: 1.3; font-weight: 650; }}
  h1 {{ font-size: 2em; padding-bottom: 0.3em; border-bottom: 1px solid var(--border); }}
  h2 {{ font-size: 1.45em; padding-bottom: 0.25em; border-bottom: 1px solid var(--border); }}
  p, ul, ol, blockquote, table, pre {{ margin: 0.8em 0; }}
  a {{ color: var(--accent); text-decoration: none; }}
  a:hover {{ text-decoration: underline; }}
  mark {{ background: var(--mark); color: inherit; padding: 1px 4px; border-radius: 3px; }}
  code {{
    font-family: ui-monospace, "SF Mono", Menlo, monospace;
    font-size: 0.88em;
    background: var(--surface);
    padding: 2px 5px;
    border-radius: 4px;
  }}
  pre {{
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: 8px;
    padding: 14px 16px;
    overflow-x: auto;
  }}
  pre code {{ background: none; padding: 0; font-size: 13px; line-height: 1.55; }}
  .tok-kw {{ color: var(--tok-kw); }}
  .tok-ty {{ color: var(--tok-ty); }}
  .tok-str {{ color: var(--tok-str); }}
  .tok-num {{ color: var(--tok-num); }}
  .tok-cmt {{ color: var(--tok-cmt); font-style: italic; }}
  .tok-fn {{ color: var(--tok-fn); }}
  .tok-attr {{ color: var(--tok-attr); }}
  .tok-punc {{ color: var(--tok-punc); }}
  blockquote {{
    margin-left: 0;
    padding: 4px 16px;
    border-left: 3px solid var(--accent);
    color: var(--muted);
  }}
  .vellir-callout {{
    margin: 1em 0;
    padding: 10px 14px;
    border-radius: 8px;
    border-left: 3.5px solid var(--co-accent, var(--co-note));
    background: var(--surface);
    background: color-mix(in srgb, var(--co-accent, var(--co-note)) 8%, var(--bg));
  }}
  .vellir-callout-title {{
    font-weight: 650;
    font-size: 0.94em;
    color: var(--co-accent, var(--co-note));
    margin-bottom: 4px;
  }}
  .vellir-callout-icon {{ margin-right: 6px; }}
  .vellir-callout-body > :first-child {{ margin-top: 0; }}
  .vellir-callout-body > :last-child {{ margin-bottom: 0; }}
  .callout-note {{ --co-accent: var(--co-note); }}
  .callout-tip {{ --co-accent: var(--co-tip); }}
  .callout-important {{ --co-accent: var(--co-important); }}
  .callout-warning {{ --co-accent: var(--co-warning); }}
  .callout-caution {{ --co-accent: var(--co-caution); }}
  table {{ width: 100%; border-collapse: collapse; font-size: 14.5px; }}
  th, td {{ border: 1px solid var(--border); padding: 8px 12px; text-align: left; }}
  th {{ background: var(--surface); font-weight: 600; }}
  img {{ max-width: 100%; height: auto; border-radius: 6px; border: 1px solid var(--border); display: block; margin: 14px auto; }}
  hr {{ border: none; border-top: 1px solid var(--border); margin: 24px 0; }}
  .vellir-props {{
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: 8px;
    padding: 10px 14px;
    margin-bottom: 22px;
    font-size: 13px;
  }}
  .vellir-props div {{ display: flex; gap: 12px; padding: 2px 0; }}
  .vellir-props .k {{ color: var(--muted); min-width: 96px; font-weight: 500; }}
  @media print {{
    :root {{
      --bg: #ffffff;
      --fg: #111827;
      --muted: #4b5563;
      --surface: #f8fafc;
      --border: #d1d5db;
      --tok-kw: #6d28d9;
      --tok-ty: #0369a1;
      --tok-str: #15803d;
      --tok-num: #b45309;
      --tok-cmt: #6b7280;
      --tok-fn: #1d4ed8;
      --tok-attr: #be185d;
      --tok-punc: #6b7280;
    }}
    body {{ padding: 0; }}
    pre, blockquote, .vellir-callout, table, img {{ break-inside: avoid; }}
  }}
</style>
</head>
<body>
<main>
{frontmatter_html}
{body_html}
</main>
{print_script}
</body>
</html>
"#,
        escaped_title = escape_html(title),
    )
}

fn split_frontmatter_for_html(markdown: &str) -> (String, &str) {
    let fm_len = frontmatter_byte_len(markdown);
    if fm_len == 0 {
        return (String::new(), markdown);
    }
    let fm_slice = &markdown[..fm_len];
    let body = &markdown[fm_len..];

    let mut rows = String::from("<section class=\"vellir-props\">");
    for line in fm_slice.lines() {
        let trimmed = line.trim();
        if trimmed == "---" || trimmed == "..." {
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            rows.push_str(&format!(
                "<div><span class=\"k\">{}</span><span>{}</span></div>",
                escape_html(k.trim()),
                escape_html(v.trim())
            ));
        }
    }
    rows.push_str("</section>");
    (rows, body)
}

/// Converts Obsidian image embeds `![[file name.png|400]]` into CommonMark
/// `![](<file name.png>)` (angle-bracketed so spaces in filenames parse cleanly!),
/// supporting multiple embeds + prose on the same line while skipping code blocks and inline code.
fn preprocess_obsidian_embeds(md: &str) -> String {
    let mut out = String::with_capacity(md.len());
    let mut in_fence: Option<(char, usize)> = None;

    for line in md.split('\n') {
        let trimmed = line.trim();
        if let Some((fch, flen)) = in_fence {
            if trimmed.len() >= flen && trimmed.chars().all(|c| c == fch) {
                in_fence = None;
            }
            out.push_str(line);
            out.push('\n');
            continue;
        }
        if let Some((fch, flen)) = opening_fence_prefix(trimmed) {
            in_fence = Some((fch, flen));
            out.push_str(line);
            out.push('\n');
            continue;
        }

        // Do not touch 4-space / tab indented code lines.
        if line.starts_with("    ") || line.starts_with('\t') || !line.contains("![[") {
            out.push_str(line);
            out.push('\n');
            continue;
        }

        // Expand each `![[target|width]]` inline without touching surrounding prose or inline code!
        let bytes = line.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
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
            if line[i..].starts_with("![[")
                && let Some(end_rel) = line[i + 3..].find("]]")
            {
                let inner = &line[i + 3..i + 3 + end_rel];
                let target = inner.split('|').next().unwrap_or(inner).trim();
                // Only convert actual image embeds (preserve `![[Note#Heading]]`, `![[file.pdf]]`, etc.).
                if !target.is_empty() && !inner.contains("![[") && is_image_path_like(target) {
                    out.push_str(&format!("![](<{target}>)"));
                    i += 3 + end_rel + 2;
                    continue;
                }
            }
            let ch_len = line[i..].chars().next().map_or(1, char::len_utf8);
            out.push_str(&line[i..i + ch_len]);
            i += ch_len;
        }
        out.push('\n');
    }
    out
}

fn opening_fence_prefix(trimmed: &str) -> Option<(char, usize)> {
    let ch = trimmed.chars().next()?;
    if ch != '`' && ch != '~' {
        return None;
    }
    let count = trimmed.bytes().take_while(|&b| b == ch as u8).count();
    if count >= 3 {
        Some((ch, count))
    } else {
        None
    }
}

fn flush_block_with_highlights<'a>(block: &mut Vec<Event<'a>>, out: &mut Vec<Event<'a>>) {
    let total_eq = count_non_code_double_equals(block);
    let max_paired = total_eq - (total_eq % 2);
    let mut emitted = 0usize;
    let mut in_highlight = false;
    let mut in_code_block = false;

    for ev in block.drain(..) {
        match ev {
            Event::Start(Tag::CodeBlock(_)) => {
                in_code_block = true;
                out.push(ev);
            }
            Event::End(TagEnd::CodeBlock) => {
                in_code_block = false;
                out.push(ev);
            }
            Event::Text(text) if !in_code_block && max_paired >= 2 && text.contains("==") => {
                push_highlight_events(&text, &mut in_highlight, &mut emitted, max_paired, out);
            }
            other => out.push(other),
        }
    }
    if in_highlight {
        out.push(Event::Html(CowStr::Borrowed("</mark>")));
    }
}

fn count_non_code_double_equals(events: &[Event<'_>]) -> usize {
    let mut total = 0usize;
    let mut in_code_block = false;
    for ev in events {
        match ev {
            Event::Start(Tag::CodeBlock(_)) => in_code_block = true,
            Event::End(TagEnd::CodeBlock) => in_code_block = false,
            Event::Text(text) if !in_code_block => {
                let mut rest: &str = text;
                while let Some(pos) = rest.find("==") {
                    total += 1;
                    rest = &rest[pos + 2..];
                }
            }
            _ => {}
        }
    }
    total
}

fn push_highlight_events<'a>(
    text: &str,
    in_highlight: &mut bool,
    emitted: &mut usize,
    max_paired: usize,
    out: &mut Vec<Event<'a>>,
) {
    let mut cursor = text;
    while let Some(pos) = cursor.find("==") {
        if pos > 0 {
            out.push(Event::Text(CowStr::from(cursor[..pos].to_owned())));
        }
        if *emitted < max_paired {
            *emitted += 1;
            if !*in_highlight {
                out.push(Event::Html(CowStr::Borrowed("<mark>")));
                *in_highlight = true;
            } else {
                out.push(Event::Html(CowStr::Borrowed("</mark>")));
                *in_highlight = false;
            }
        } else {
            out.push(Event::Text(CowStr::Borrowed("==")));
        }
        cursor = &cursor[pos + 2..];
    }
    if !cursor.is_empty() {
        out.push(Event::Text(CowStr::from(cursor.to_owned())));
    }
}

fn load_as_data_uri(
    src: &str,
    current_file: Option<&Path>,
    workspace_dir: Option<&Path>,
) -> Option<String> {
    let path = resolve_image_path(src, current_file, workspace_dir)?;
    let meta = std::fs::metadata(&path).ok()?;
    if meta.len() > 5 * 1024 * 1024 {
        return None;
    }
    let bytes = std::fs::read(&path).ok()?;
    let mime = match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("svg") => "image/svg+xml",
        _ => return None,
    };
    Some(format!("data:{mime};base64,{}", encode_base64(&bytes)))
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0];
        let b1 = chunk.get(1).copied().unwrap_or(0);
        let b2 = chunk.get(2).copied().unwrap_or(0);
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(b2 & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

fn render_highlighted_code_block(lang: &str, code: &str) -> String {
    let mut out = String::with_capacity(code.len() + 64);
    if lang.is_empty() {
        out.push_str("<pre><code>");
    } else {
        out.push_str("<pre><code class=\"language-");
        out.push_str(&escape_html(lang));
        out.push_str("\">");
    }

    for line in code.split_inclusive('\n') {
        let (body, nl) = match line.strip_suffix('\n') {
            Some(b) => (b, "\n"),
            None => (line, ""),
        };
        if lang.is_empty() || body.is_empty() {
            out.push_str(&escape_html(body));
        } else {
            for tok in highlight_line(lang, body) {
                let seg = escape_html(&body[tok.range]);
                if let Some(cls) = token_css_class(tok.kind) {
                    out.push_str("<span class=\"");
                    out.push_str(cls);
                    out.push_str("\">");
                    out.push_str(&seg);
                    out.push_str("</span>");
                } else {
                    out.push_str(&seg);
                }
            }
        }
        out.push_str(nl);
    }

    out.push_str("</code></pre>\n");
    out
}

fn token_css_class(kind: TokenKind) -> Option<&'static str> {
    match kind {
        TokenKind::Plain => None,
        TokenKind::Keyword => Some("tok-kw"),
        TokenKind::TypeName => Some("tok-ty"),
        TokenKind::String => Some("tok-str"),
        TokenKind::Number => Some("tok-num"),
        TokenKind::Comment => Some("tok-cmt"),
        TokenKind::Function => Some("tok-fn"),
        TokenKind::Attribute => Some("tok-attr"),
        TokenKind::Punct => Some("tok-punc"),
    }
}

fn callout_css_slug(kind: CalloutKind) -> &'static str {
    match kind {
        CalloutKind::Note => "note",
        CalloutKind::Tip => "tip",
        CalloutKind::Important => "important",
        CalloutKind::Warning => "warning",
        CalloutKind::Caution => "caution",
    }
}

/// Converts Obsidian / GitHub Alert blockquotes (`> [!NOTE] ...`) into styled callout cards
/// while leaving regular blockquotes untouched.
fn transform_callouts<'a>(events: Vec<Event<'a>>) -> Vec<Event<'a>> {
    if !events
        .iter()
        .any(|e| matches!(e, Event::Start(Tag::BlockQuote(_))))
    {
        return events;
    }
    let mut out = Vec::with_capacity(events.len());
    transform_callouts_slice(&events, &mut out);
    out
}

fn transform_callouts_slice<'a>(events: &[Event<'a>], out: &mut Vec<Event<'a>>) {
    let mut i = 0usize;
    while i < events.len() {
        if matches!(events[i], Event::Start(Tag::BlockQuote(_)))
            && let Some(end_idx) = find_matching_blockquote_end(events, i)
            && let Some(callout) = parse_callout_prefix(events, i + 1, end_idx)
        {
            let slug = callout_css_slug(callout.kind);
            let header = format!(
                "<div class=\"vellir-callout callout-{slug}\"><div class=\"vellir-callout-title\"><span class=\"vellir-callout-icon\">{}</span>{}</div><div class=\"vellir-callout-body\">\n",
                callout.kind.icon_glyph(),
                escape_html(&callout.title),
            );
            out.push(Event::Html(CowStr::from(header)));
            if callout.reopen_paragraph {
                out.push(Event::Start(Tag::Paragraph));
            }
            // Recursively preserve any nested callouts inside the body without extra Vec allocs.
            transform_callouts_slice(&events[callout.body_start..end_idx], out);
            out.push(Event::Html(CowStr::Borrowed("</div></div>\n")));
            i = end_idx + 1;
            continue;
        }
        out.push(events[i].clone());
        i += 1;
    }
}

fn find_matching_blockquote_end(events: &[Event<'_>], start_idx: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (idx, ev) in events.iter().enumerate().skip(start_idx) {
        match ev {
            Event::Start(Tag::BlockQuote(_)) => depth += 1,
            Event::End(TagEnd::BlockQuote(_)) => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(idx);
                }
            }
            _ => {}
        }
    }
    None
}

struct ParsedCallout {
    kind: CalloutKind,
    title: String,
    body_start: usize,
    reopen_paragraph: bool,
}

fn parse_callout_prefix(
    events: &[Event<'_>],
    start: usize,
    end: usize,
) -> Option<ParsedCallout> {
    if start >= end || !matches!(events[start], Event::Start(Tag::Paragraph)) {
        return None;
    }
    let mut idx = start + 1;
    let mut first_line = String::new();
    while idx < end {
        match &events[idx] {
            Event::Text(t) => {
                first_line.push_str(t);
                idx += 1;
            }
            _ => break,
        }
    }
    let trimmed = first_line.trim_start();
    let after_open = trimmed.strip_prefix("[!")?;
    let close_bracket = after_open.find(']')?;
    let kind = CalloutKind::parse(&after_open[..close_bracket])?;
    let custom_title = after_open[close_bracket + 1..].trim();
    let title = if custom_title.is_empty() {
        kind.default_title().to_owned()
    } else {
        custom_title.to_owned()
    };

    // Title line must terminate cleanly at a line break or paragraph end.
    match events.get(idx) {
        Some(Event::SoftBreak | Event::HardBreak) => Some(ParsedCallout {
            kind,
            title,
            body_start: idx + 1,
            reopen_paragraph: true,
        }),
        Some(Event::End(TagEnd::Paragraph)) => Some(ParsedCallout {
            kind,
            title,
            body_start: idx + 1,
            reopen_paragraph: false,
        }),
        _ => None,
    }
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_clean_standalone_html_with_frontmatter_and_highlights() {
        let md = "---\ntags: [rust]\n---\n\n# 标题\n\n支持 ==高亮== 与表格。";
        let html = render_standalone_html("Demo", md, None, None, false);
        assert!(html.contains("vellir-props"));
        assert!(html.contains("<h1>标题</h1>"));
        assert!(html.contains("<mark>高亮</mark>"));
    }

    #[test]
    fn base64_encoder_matches_rfc4648() {
        assert_eq!(encode_base64(b"Vellir"), "VmVsbGly");
        assert_eq!(encode_base64(b"a"), "YQ==");
        assert_eq!(encode_base64(b"ab"), "YWI=");
    }

    #[test]
    fn html_export_ignores_double_equals_inside_code_blocks_and_inline_code() {
        let md = concat!(
            "正文 ==高亮== 与 `a == b == c` 与 ``x == y == z``\n\n",
            "    if a == b && c == d\n\n",
            "````markdown\n",
            "```js\n",
            "if (a == b && c == d) {}\n",
            "```\n",
            "````\n"
        );
        let html = render_standalone_html("Code", md, None, None, false);
        assert!(html.contains("<mark>高亮</mark>"));
        assert!(html.contains("<code>a == b == c</code>"));
        assert!(html.contains("<code>x == y == z</code>"));
        assert!(html.contains("if a == b &amp;&amp; c == d"));
        assert!(html.contains("if (a == b &amp;&amp; c == d) {}"));
        assert!(!html.contains("<mark> b"));
        assert!(!html.contains("<mark> y"));
    }

    #[test]
    fn html_export_handles_dot_frontmatter_and_spaced_obsidian_images() {
        let md = "---\ntitle: Demo\n...\n\n# 重要标题\n\n第一部分正文\n\n---\n\n![[图片 1.png|300]]\n";
        let html = render_standalone_html("DotFM", md, None, None, false);
        assert!(html.contains("<h1>重要标题</h1>"));
        assert!(html.contains("第一部分正文"));
        assert!(html.contains("<img src="));
    }

    #[test]
    fn html_export_preserves_multi_embeds_horizontal_rules_nested_marks_and_special_filenames() {
        let dir = std::env::temp_dir().join(format!("vellir-exp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let att = dir.join("attachments");
        std::fs::create_dir_all(&att).unwrap();
        // Minimal valid 1x1 PNG header bytes (base64 inline only checks file bytes & extension)
        let png = [0x89u8, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        std::fs::write(att.join("a&b.png"), png).unwrap();
        std::fs::write(att.join("cat's image.png"), png).unwrap();

        let md = concat!(
            "---\n\n# 第一章\n\n",
            "![[a&b.png|300]] 中间正文 ![[cat's image.png|400]]\n\n",
            "==你好 **朋友**==\n\n",
            "---\n第二章\n"
        );
        let html = render_standalone_html("All", md, None, Some(&dir), false);
        let _ = std::fs::remove_dir_all(&dir);

        assert!(html.contains("<h1>第一章</h1>"));
        assert!(html.contains("中间正文"));
        assert!(html.contains("<mark>你好 <strong>朋友</strong></mark>"));
        assert_eq!(html.matches("data:image/png;base64,").count(), 2);
    }

    #[test]
    fn html_export_scopes_highlights_per_block_inlines_draft_abs_images_and_keeps_non_image_embeds() {
        let dir = std::env::temp_dir().join(format!("vellir-exp2-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let abs_png = dir.join("draft.png");
        std::fs::write(&abs_png, [0x89u8, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]).unwrap();

        let md = format!(
            "a == b\n\n==真正高亮==\n\n![[笔记#第二章]] 与 ![[笔记.pdf]]\n\n![](<{}>)\n",
            abs_png.display()
        );
        // Unsaved draft: both current_file and workspace_dir are None!
        let html = render_standalone_html("Draft", &md, None, None, false);
        let _ = std::fs::remove_dir_all(&dir);

        assert!(html.contains("<p>a == b</p>"));
        assert!(html.contains("<p><mark>真正高亮</mark></p>"));
        assert!(html.contains("![[笔记#第二章]]"));
        assert!(html.contains("![[笔记.pdf]]"));
        assert!(html.contains("data:image/png;base64,"));
        assert!(!html.contains(&abs_png.to_string_lossy().into_owned()));
    }

    #[test]
    fn html_export_highlights_fenced_code_and_renders_callouts() {
        let md = concat!(
            "> [!TIP] 轻快写作\n",
            "> 支持 ==高亮== 与正文。\n\n",
            "> 普通引用块保持原样。\n\n",
            "```rust\n",
            "fn main() {\n",
            "    let msg = \"a < b\"; // 注释\n",
            "}\n",
            "```\n"
        );
        let html = render_standalone_html("Rich", md, None, None, false);

        assert!(html.contains("vellir-callout callout-tip"));
        assert!(html.contains("轻快写作"));
        assert!(html.contains("<mark>高亮</mark>"));
        assert!(html.contains("<blockquote>\n<p>普通引用块保持原样。</p>\n</blockquote>"));
        assert!(html.contains("<code class=\"language-rust\">"));
        assert!(html.contains("<span class=\"tok-kw\">fn</span>"));
        assert!(html.contains("<span class=\"tok-str\">&quot;a &lt; b&quot;</span>"));
        assert!(html.contains("<span class=\"tok-cmt\">// 注释</span>"));
    }
}
