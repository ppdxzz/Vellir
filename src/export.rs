//! Self-contained HTML export (with embedded Base64 local images and print-ready PDF CSS).

use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::thread::{self, JoinHandle};

use pulldown_cmark::{CodeBlockKind, CowStr, Event, Options as MdOptions, Parser, Tag, TagEnd, html};

use crate::images::resolve_image_path;
use crate::markdown::{CalloutKind, frontmatter_byte_len, is_image_path_like};
use crate::syntax::{TokenKind, highlight_line};
use crate::workspace::atomic_write_file;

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

    // 按段落、标题、列表项或单元格配对高亮标记，避免跨段误配。
    let raw_events = Parser::new_ext(&preprocessed, options);
    let mut events = Vec::new();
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
            // 打印页会自动打开，原文中的 HTML 只允许不含属性的简单排版标签。
            Event::Html(raw) | Event::InlineHtml(raw) if auto_print && !matches!(
                raw.trim(),
                "<br>" | "<br/>" | "<br />" | "<hr>" | "<hr/>" | "<hr />"
                    | "<b>" | "</b>" | "<strong>" | "</strong>" | "<i>" | "</i>" | "<em>" | "</em>"
                    | "<u>" | "</u>" | "<del>" | "</del>" | "<mark>" | "</mark>"
                    | "<sup>" | "</sup>" | "<sub>" | "</sub>" | "<kbd>" | "</kbd>" | "<code>" | "</code>"
            ) => Event::Text(raw),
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

    // 输出时才内嵌图片，避免在事件和引用块副本中同时保留所有图片的 Base64。
    let events = transform_callouts(events).into_iter().map(|mut event| {
        if let Event::Start(Tag::Image { dest_url, .. }) = &mut event {
            if !dest_url.contains("://") && !dest_url.starts_with("//") && !dest_url.starts_with("data:")
                && let Some(data_uri) = load_as_data_uri(dest_url, current_file, workspace_dir)
            {
                *dest_url = CowStr::from(data_uri);
            } else if auto_print && !dest_url.starts_with("data:image/") {
                // 打印预览不会向远端请求图片，也不把未解析的本机路径写入页面。
                *dest_url = CowStr::Borrowed("data:,");
            }
        }
        event
    });
    let mut body_html = String::new();
    html::push_html(&mut body_html, events);

    // 打印页仅允许内嵌图片和下方固定脚本。修改脚本文本时同步更新其 SHA-256 摘要。
    let (print_policy, print_script) = if auto_print {
        (
            r#"<meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src data:; style-src 'unsafe-inline'; script-src 'sha256-lgrUFr8qizEpJ3/4K6aVKppLueHDT74Tqne10K3e8xU='; base-uri 'none'; form-action 'none'">
<meta http-equiv="X-DNS-Prefetch-Control" content="off">
<meta name="referrer" content="no-referrer">"#,
            "<script>window.addEventListener('load', () => setTimeout(() => window.print(), 180));</script>",
        )
    } else {
        ("", "")
    };

    format!(
        r#"<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
{print_policy}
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
    if !meta.is_file() || meta.len() > 5 * 1024 * 1024 {
        return None;
    }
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
    // 防止非图片文件经同名后缀或符号链接被打包到可分享的 HTML 里。
    let bytes = std::fs::read(&path).ok()?;
    if mime == "image/svg+xml" {
        if !bytes.windows(4).any(|tag| tag == b"<svg") {
            return None;
        }
    } else if image::guess_format(&bytes).ok()?.to_mime_type() != mime {
        return None;
    }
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

pub struct ExportJob {
    print: bool,
    worker: Option<JoinHandle<()>>,
    result: Receiver<io::Result<Option<PrintPreview>>>,
}

pub struct PrintPreview(PathBuf);

impl ExportJob {
    /// 用触发导出时的文稿快照和路径解析附件，在后台生成并写入 HTML。
    pub fn start(
        title: String,
        text: ropey::Rope,
        file: Option<PathBuf>,
        workspace: Option<PathBuf>,
        destination: Option<PathBuf>,
        waker: cpui::Waker,
    ) -> io::Result<Self> {
        let print = destination.is_none();
        let (tx, result) = mpsc::channel();
        let worker = thread::Builder::new().name("vellir-export".to_owned()).spawn(move || {
            let html = render_standalone_html(&title, &text.to_string(), file.as_deref(), workspace.as_deref(), print);
            let written = match destination {
                Some(path) => atomic_write_file(&path, html.as_bytes()).map(|()| None),
                None => PrintPreview::create(html.as_bytes()).and_then(|preview| {
                    let status = std::process::Command::new("/usr/bin/open").arg(preview.path()).status()?;
                    if !status.success() {
                        return Err(io::Error::other(format!("打开打印预览失败（{status}）")));
                    }
                    Ok(Some(preview))
                }),
            };
            if tx.send(written).is_ok() {
                waker.wake();
            }
        })?;
        Ok(Self { print, worker: Some(worker), result })
    }

    /// 写入完成后仅交付一次结果，渲染期间不阻塞界面。
    pub fn poll(&mut self) -> Option<io::Result<Option<PrintPreview>>> {
        self.worker.as_ref()?;
        let result = match self.result.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err(io::Error::other("导出任务意外中止")),
        };
        self.worker = None;
        Some(result)
    }

    /// 区分打印预览和用户指定路径的导出结果。
    pub fn is_print(&self) -> bool {
        self.print
    }
}

impl Drop for ExportJob {
    /// 窗口退出时等待尚未完成的导出，避免中途截断写入。
    fn drop(&mut self) {
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl PrintPreview {
    /// 独占创建仅当前用户可读写的预览文件，写入出错时也清理临时文件。
    fn create(html: &[u8]) -> io::Result<Self> {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let pid = std::process::id();
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(io::Error::other)?.as_nanos();
        let path = std::env::temp_dir().join(format!("vellir-print-{pid}-{stamp}.html"));
        let mut file = options.open(&path)?;
        let preview = Self(path);
        file.write_all(html)?;
        file.flush()?;
        Ok(preview)
    }

    /// 返回供系统打开的已写完预览文件。
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for PrintPreview {
    /// 替换预览或退出时只删除本次创建的临时文件。
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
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

    /// 验证导出使用启动时的快照，完成通知和结果只交付一次。
    #[test]
    fn export_job_writes_snapshot_and_reports_errors() {
        let dir = std::env::temp_dir().join(format!("vellir-html-export-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let destination = dir.join("note.html");
        let mut text = ropey::Rope::from_str("# 初稿");
        let (tx, rx) = mpsc::channel();
        let waker = cpui::Waker::new(move || tx.send(()).unwrap());
        let mut job = ExportJob::start("笔记".to_owned(), text.clone(), None, None, Some(destination.clone()), waker.clone()).unwrap();
        text.insert(0, "修订");
        assert!(!job.is_print());
        rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        assert!(job.poll().unwrap().unwrap().is_none());
        assert!(job.poll().is_none());
        let html = std::fs::read_to_string(&destination).unwrap();
        assert!(html.contains("<h1>初稿</h1>"));
        assert!(!html.contains("修订"));
        assert!(!html.contains("window.print()"));

        let mut failed = ExportJob::start("笔记".to_owned(), text.clone(), None, None, Some(dir.join("missing/note.html")), waker.clone()).unwrap();
        rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        assert!(failed.poll().unwrap().is_err());
        assert!(failed.poll().is_none());

        // 退出时未轮询的导出也应当写完，且原子替换已有文件。
        drop(ExportJob::start("笔记".to_owned(), text, None, None, Some(destination.clone()), waker).unwrap());
        assert!(std::fs::read_to_string(destination).unwrap().contains("修订"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// 验证预览独占创建、仅本人可读写，释放后不残留。
    #[test]
    fn preview_is_private_and_removed_on_drop() {
        let preview = PrintPreview::create(b"preview").unwrap();
        let path = preview.path().to_path_buf();
        let other = PrintPreview::create(b"other").unwrap();
        assert_ne!(path, other.path());
        assert_eq!(std::fs::read(&path).unwrap(), b"preview");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        drop(preview);
        assert!(!path.exists());
        assert!(other.path().exists());
    }

    /// 打印只允许固定脚本和内嵌图片，普通导出仍保留原始 HTML 和远程链接。
    #[test]
    fn preview_blocks_external_requests_and_injected_html() {
        let md = concat!(
            "![外链](https://example.invalid/track.png) ![相对](//example.invalid/pixel.png)\n\n",
            "![内嵌](data:image/png;base64,iVBORw0KGgo=) <kbd>⌘</kbd>\n\n",
            "<script>window.alert(1)</script>\n\n",
            "<meta http-equiv=\"refresh\" content=\"0;URL=https://example.invalid\">\n\n",
            "<img src=\"https://example.invalid/a\" onerror=\"alert(2)\">\n"
        );
        let html = render_standalone_html("打印", md, None, None, true);
        assert!(html.contains("default-src 'none'; img-src data:"));
        assert!(html.contains("script-src 'sha256-"));
        assert_eq!(html.matches("<script>").count(), 1);
        assert!(html.contains("window.print()"));
        assert!(html.contains("<kbd>⌘</kbd>"));
        assert!(html.contains("data:image/png;base64,iVBORw0KGgo="));
        assert!(!html.contains("<meta http-equiv=\"refresh\""));
        assert!(!html.contains("<img src=\"http"));
        assert!(!html.contains("<img src=\"//"));
        let exported = render_standalone_html("笔记", md, None, None, false);
        assert!(exported.contains("<img src=\"https://example.invalid/track.png\""));
        assert!(!exported.contains("Content-Security-Policy"));
    }

    /// 图片后缀不能让普通文本或配置内容混入分享文件。
    #[test]
    fn non_image_files_are_not_embedded() {
        let dir = std::env::temp_dir().join(format!("vellir-html-images-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        for name in ["fake.png", "fake.svg"] {
            std::fs::write(dir.join(name), b"plain text").unwrap();
            assert!(load_as_data_uri(name, None, Some(&dir)).is_none());
        }
        std::fs::write(dir.join("img.svg"), b"<svg></svg>").unwrap();
        assert!(load_as_data_uri("img.svg", None, Some(&dir)).unwrap().starts_with("data:image/svg+xml;base64,"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
