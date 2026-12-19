//! Self-contained HTML export (with embedded Base64 local images and print-ready PDF CSS).

use std::path::Path;

use pulldown_cmark::{CowStr, Event, Options as MdOptions, Parser, Tag, TagEnd, html};

use crate::images::resolve_image_path;
use crate::markdown::frontmatter_byte_len;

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

    // Transform `==highlight==` strictly inside non-code `Event::Text` nodes from pulldown-cmark,
    // so fenced blocks (3/4 backticks), 4-space indented code blocks, and single/double-backtick
    // inline code are NEVER altered!
    let mut events = Vec::new();
    let mut in_code_block = false;
    for event in Parser::new_ext(&preprocessed, options) {
        match event {
            Event::Start(Tag::CodeBlock(_)) => {
                in_code_block = true;
                events.push(event);
            }
            Event::End(TagEnd::CodeBlock) => {
                in_code_block = false;
                events.push(event);
            }
            Event::Text(text) if !in_code_block && text.contains("==") => {
                push_highlight_events(&text, &mut events);
            }
            other => events.push(other),
        }
    }

    let mut body_html = String::new();
    html::push_html(&mut body_html, events.into_iter());

    let body_html = if current_file.is_some() || workspace_dir.is_some() {
        inline_local_images_as_base64(&body_html, current_file, workspace_dir)
    } else {
        body_html
    };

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
  blockquote {{
    margin-left: 0;
    padding: 4px 16px;
    border-left: 3px solid var(--accent);
    color: var(--muted);
  }}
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
    }}
    body {{ padding: 0; }}
    pre, blockquote, table, img {{ break-inside: avoid; }}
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

/// Converts standalone Obsidian image embeds `![[file name.png|400]]` into CommonMark
/// `![](<file name.png>)` (angle-bracketed so spaces in filenames parse cleanly!),
/// while skipping fenced/indented code blocks.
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
        if !line.starts_with("    ")
            && !line.starts_with('\t')
            && let Some(inner) = trimmed
                .strip_prefix("![[")
                .and_then(|s| s.strip_suffix("]]"))
        {
            let target = inner.split('|').next().unwrap_or(inner).trim();
            if !target.is_empty() {
                out.push_str(&format!("![](<{target}>)\n"));
                continue;
            }
        }
        out.push_str(line);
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

fn push_highlight_events<'a>(text: &str, out: &mut Vec<Event<'a>>) {
    let mut cursor = text;
    while let Some(start) = cursor.find("==") {
        if start > 0 {
            out.push(Event::Text(CowStr::from(cursor[..start].to_owned())));
        }
        let after = &cursor[start + 2..];
        if let Some(end) = after.find("==")
            && end > 0
        {
            out.push(Event::Html(CowStr::Borrowed("<mark>")));
            out.push(Event::Text(CowStr::from(after[..end].to_owned())));
            out.push(Event::Html(CowStr::Borrowed("</mark>")));
            cursor = &after[end + 2..];
        } else {
            out.push(Event::Text(CowStr::Borrowed("==")));
            cursor = after;
        }
    }
    if !cursor.is_empty() {
        out.push(Event::Text(CowStr::from(cursor.to_owned())));
    }
}

/// Replaces `<img src="local_path">` with base64 data URIs so exported HTML is 100% standalone.
fn inline_local_images_as_base64(
    html_in: &str,
    current_file: Option<&Path>,
    workspace_dir: Option<&Path>,
) -> String {
    let mut out = String::with_capacity(html_in.len());
    let mut rest = html_in;
    while let Some(pos) = rest.find("<img src=\"") {
        out.push_str(&rest[..pos + 10]);
        let after = &rest[pos + 10..];
        let Some(end_quote) = after.find('"') else {
            out.push_str(after);
            return out;
        };
        let src = &after[..end_quote];
        if !src.starts_with("http://")
            && !src.starts_with("https://")
            && !src.starts_with("data:")
            && let Some(data_uri) = load_as_data_uri(src, current_file, workspace_dir)
        {
            out.push_str(&data_uri);
        } else {
            out.push_str(src);
        }
        rest = &after[end_quote..];
    }
    out.push_str(rest);
    out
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
}
