//! Theme-aware, self-contained HTML5 exporter consuming the shared `ExportDoc` IR.
//!
//! Upgrades over the legacy exporter:
//! - Dynamically reflects the selected `ThemeSpec` (Paper / Vue / Graphite / Vue Dark / custom `.theme`)
//! - Renders Mermaid flowcharts & sequence diagrams as crisp inline `<svg>` (zero JS)
//! - Renders inline & display LaTeX math as native MathML (`<math>` / `<mfrac>`)
//! - Emits heading `id` anchors and an optional clickable Table of Contents
//! - Preserves Obsidian `![[img.png|width]]` sizing hints and caches Base64 data URIs per path

use std::collections::HashMap;
use std::path::Path;

use cpui::Color;

use crate::export::ExportOptions;
use crate::export::doc::{Block, ExportDoc, InlineRun, ListItem};
use crate::i18n::Locale;
use crate::images::resolve_image_path;
use crate::markdown::{CalloutKind, TableAlign};
use crate::math::{MathNode, format_latex_inline, parse_display_math};
use crate::mermaid::{
    FlowDir, FlowEdge, FlowNode, MermaidDiagram, NodeShape, SeqMessage, compute_flow_layers,
};
use crate::syntax::{HighlightState, TokenKind, highlight_line_stateful};
use crate::theme::{CodeBlockStyle, HeadingStyle, QuoteStyle, callout_accent_color};

pub fn render_html(
    doc: &ExportDoc,
    opts: &ExportOptions,
    current_file: Option<&Path>,
    workspace_dir: Option<&Path>,
) -> String {
    let mut img_cache: HashMap<String, Option<String>> = HashMap::new();
    let mut svg_seq = 0usize;
    let mut body = String::with_capacity(4096);

    if opts.include_frontmatter && !doc.frontmatter.is_empty() {
        render_frontmatter_html(&doc.frontmatter, &mut body);
    }

    if opts.include_toc && !doc.headings.is_empty() {
        render_toc_html(doc, opts.locale, &mut body);
    }

    render_blocks_html(
        &doc.blocks,
        current_file,
        workspace_dir,
        &mut img_cache,
        &mut svg_seq,
        opts,
        &mut body,
    );

    let css = build_theme_css(opts);
    let lang_attr = match opts.locale {
        Locale::ZhCn => "zh-CN",
        Locale::En => "en",
    };

    format!(
        r#"<!DOCTYPE html>
<html lang="{lang_attr}">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="generator" content="Vellir">
<title>{title}</title>
<style>
{css}
</style>
</head>
<body>
<main>
{body}
</main>
</body>
</html>
"#,
        title = escape_html(&doc.title),
    )
}

fn color_hex(c: Color) -> String {
    let r = (c.r.clamp(0.0, 1.0) * 255.0).round() as u8;
    let g = (c.g.clamp(0.0, 1.0) * 255.0).round() as u8;
    let b = (c.b.clamp(0.0, 1.0) * 255.0).round() as u8;
    if c.a < 0.99 {
        format!("rgba({r}, {g}, {b}, {:.2})", c.a.clamp(0.0, 1.0))
    } else {
        format!("#{r:02x}{g:02x}{b:02x}")
    }
}

fn build_theme_css(opts: &ExportOptions) -> String {
    let spec = opts.theme_spec;
    let line_height = (1.68 * opts.line_spacing_mult.clamp(0.88, 1.25)).clamp(1.4, 2.1);
    let co_note = color_hex(callout_accent_color(CalloutKind::Note, spec.ui));
    let co_tip = color_hex(callout_accent_color(CalloutKind::Tip, spec.ui));
    let co_imp = color_hex(callout_accent_color(CalloutKind::Important, spec.ui));
    let co_warn = color_hex(callout_accent_color(CalloutKind::Warning, spec.ui));
    let co_caut = color_hex(callout_accent_color(CalloutKind::Caution, spec.ui));

    let h1_css = match spec.heading_style {
        HeadingStyle::Clean => "font-size: 2em;",
        HeadingStyle::Rule | HeadingStyle::Bar => {
            "font-size: 2em; padding-bottom: 0.28em; border-bottom: 1px solid var(--heading-rule);"
        }
    };
    let h2_css = match spec.heading_style {
        HeadingStyle::Rule => {
            "font-size: 1.48em; padding-bottom: 0.22em; border-bottom: 1px solid var(--heading-rule);"
        }
        HeadingStyle::Bar => {
            "font-size: 1.48em; padding-left: 11px; border-left: 3.5px solid var(--accent);"
        }
        HeadingStyle::Clean => "font-size: 1.48em;",
    };
    let quote_bg_css = if spec.quote_style == QuoteStyle::Tinted {
        "background: var(--quote-bg); border-radius: 0 6px 6px 0; padding: 8px 16px;"
    } else {
        "padding: 4px 16px;"
    };
    let code_shadow_css = if opts.code_block_style == CodeBlockStyle::MacWindow && !opts.theme_is_dark {
        if spec.code.is_dark {
            "box-shadow: 0 10px 28px rgba(0, 0, 0, 0.16), 0 2px 6px rgba(0, 0, 0, 0.08);"
        } else {
            "box-shadow: 0 4px 16px rgba(0, 0, 0, 0.06);"
        }
    } else {
        ""
    };

    format!(
        r#"  :root {{
    --bg: {bg};
    --fg: {fg};
    --heading: {heading};
    --heading-rule: {heading_rule};
    --muted: {muted};
    --surface: {surface};
    --border: {border};
    --accent: {accent};
    --link: {link};
    --quote-bar: {quote_bar};
    --quote-bg: {quote_bg};
    --inline-code-fg: {ic_fg};
    --inline-code-bg: {ic_bg};
    --mark: {mark};
    --code-bg: {code_bg};
    --code-fg: {code_fg};
    --code-header: {code_hdr};
    --code-hdr-fg: {code_hdr_fg};
    --code-border: {code_border};
    --code-ln: {code_ln};
    --tok-kw: {tok_kw};
    --tok-ty: {tok_ty};
    --tok-str: {tok_str};
    --tok-num: {tok_num};
    --tok-cmt: {tok_cmt};
    --tok-fn: {tok_fn};
    --tok-attr: {tok_attr};
    --tok-op: {tok_op};
    --tok-const: {tok_const};
    --tok-prop: {tok_prop};
    --tok-punc: {tok_punc};
    --tbl-head: {tbl_head};
    --tbl-stripe: {tbl_stripe};
    --tbl-border: {tbl_border};
    --co-note: {co_note};
    --co-tip: {co_tip};
    --co-important: {co_imp};
    --co-warning: {co_warn};
    --co-caution: {co_caut};
  }}
  * {{ box-sizing: border-box; }}
  body {{
    margin: 0;
    padding: 44px 24px 88px;
    background: var(--bg);
    color: var(--fg);
    font: 15.5px/{line_height:.2} -apple-system, BlinkMacSystemFont, "PingFang SC", "Hiragino Sans GB", "Microsoft YaHei", "Helvetica Neue", sans-serif;
    -webkit-font-smoothing: antialiased;
  }}
  main {{ max-width: 780px; margin: 0 auto; }}
  h1, h2, h3, h4, h5, h6 {{
    color: var(--heading);
    margin-top: 1.55em;
    margin-bottom: 0.55em;
    line-height: 1.32;
    font-weight: 650;
  }}
  h1 {{ {h1_css} }}
  h2 {{ {h2_css} }}
  h3 {{ font-size: 1.22em; }}
  p, ul, ol, blockquote, table, pre, figure {{ margin: 0.85em 0; }}
  a {{ color: var(--link); text-decoration: none; }}
  a:hover {{ text-decoration: underline; }}
  mark {{ background: var(--mark); color: inherit; padding: 1px 4px; border-radius: 3px; }}
  code {{
    font-family: ui-monospace, "SF Mono", Menlo, Consolas, monospace;
    font-size: 0.88em;
    color: var(--inline-code-fg);
    background: var(--inline-code-bg);
    padding: 2px 5px;
    border-radius: 4px;
  }}
  .vellir-code {{
    margin: 1.15em 0;
    border: 1px solid var(--code-border);
    border-radius: 10px;
    overflow: hidden;
    background: var(--code-bg);
    {code_shadow_css}
  }}
  .vellir-code-bar {{
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 8px 14px;
    background: var(--code-header);
    border-bottom: 1px solid var(--code-border);
  }}
  .vellir-mac-dots {{ display: inline-flex; gap: 6px; align-items: center; }}
  .vellir-mac-dots i {{ display: inline-block; width: 10px; height: 10px; border-radius: 50%; }}
  .vellir-mac-dots .r {{ background: #ff5f56; }}
  .vellir-mac-dots .y {{ background: #ffbd2e; }}
  .vellir-mac-dots .g {{ background: #27c93f; }}
  .vellir-code-lang {{
    font: 600 11px/1.4 ui-monospace, "SF Mono", Menlo, Consolas, monospace;
    letter-spacing: 0.04em;
    color: var(--code-hdr-fg);
  }}
  .vellir-code pre {{ margin: 0; padding: 14px 16px; overflow-x: auto; background: transparent; border: none; }}
  .vellir-code pre code {{
    background: none;
    color: var(--code-fg);
    padding: 0;
    font-size: 13px;
    line-height: 1.6;
    display: block;
    counter-reset: code-line;
    margin-left: var(--ln-gutter, 0px);
  }}
  .vellir-code-ln {{
    counter-increment: code-line;
    user-select: none;
    display: inline-block;
    text-align: right;
    width: var(--ln-gutter);
    margin-left: calc(-1 * var(--ln-gutter));
    padding-right: 14px;
    color: var(--code-ln);
  }}
  .vellir-code-ln::before {{ content: counter(code-line); }}
  .tok-kw {{ color: var(--tok-kw); }}
  .tok-ty {{ color: var(--tok-ty); }}
  .tok-str {{ color: var(--tok-str); }}
  .tok-num {{ color: var(--tok-num); }}
  .tok-cmt {{ color: var(--tok-cmt); font-style: italic; }}
  .tok-fn {{ color: var(--tok-fn); }}
  .tok-attr {{ color: var(--tok-attr); }}
  .tok-op {{ color: var(--tok-op); }}
  .tok-const {{ color: var(--tok-const); }}
  .tok-prop {{ color: var(--tok-prop); }}
  .tok-punc {{ color: var(--tok-punc); }}
  blockquote {{
    margin-left: 0;
    {quote_bg_css}
    border-left: 3px solid var(--quote-bar);
    color: var(--muted);
  }}
  .vellir-callout {{
    margin: 1em 0;
    padding: 11px 15px;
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
  th, td {{ border: 1px solid var(--tbl-border); padding: 8px 12px; }}
  th {{ background: var(--tbl-head); color: var(--heading); font-weight: 600; }}
  tbody tr:nth-child(even) {{ background: var(--tbl-stripe); }}
  figure.vellir-fig {{ text-align: center; margin: 1.2em 0; }}
  figure.vellir-fig img {{ max-width: 100%; height: auto; border-radius: 6px; border: 1px solid var(--border); display: inline-block; }}
  figure.vellir-fig figcaption {{ font-size: 0.86em; color: var(--muted); margin-top: 6px; }}
  .vellir-math-block {{
    margin: 1em 0;
    padding: 14px 16px;
    background: var(--surface);
    border-radius: 8px;
    text-align: center;
    font-family: "STIX Two Math", "Cambria Math", "Times New Roman", serif;
    font-size: 1.15em;
    overflow-x: auto;
  }}
  .vellir-math-inline {{
    font-family: "STIX Two Math", "Cambria Math", "Times New Roman", serif;
  }}
  .vellir-mermaid {{
    margin: 1em 0;
    padding: 10px;
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: 8px;
    text-align: center;
    overflow-x: auto;
  }}
  .vellir-mermaid svg {{ max-width: 100%; height: auto; display: block; margin: 0 auto; }}
  .vellir-props {{
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: 8px;
    padding: 10px 14px;
    margin-bottom: 22px;
    font-size: 13px;
  }}
  .vellir-props .prop-row {{ display: flex; gap: 12px; padding: 3px 0; align-items: baseline; }}
  .vellir-props .k {{ color: var(--muted); min-width: 96px; font-weight: 500; }}
  .vellir-tag {{
    display: inline-block;
    padding: 1px 8px;
    margin: 0 5px 2px 0;
    border-radius: 999px;
    background: var(--inline-code-bg);
    color: var(--link);
    font-size: 12px;
  }}
  .vellir-toc {{
    background: var(--surface);
    border: 1px solid var(--border);
    border-radius: 8px;
    padding: 14px 18px;
    margin: 0 0 24px;
  }}
  .vellir-toc-title {{ font-weight: 650; color: var(--heading); margin-bottom: 8px; font-size: 0.95em; }}
  .vellir-toc ul {{ list-style: none; margin: 0; padding: 0; }}
  .vellir-toc li {{ margin: 3px 0; font-size: 0.92em; }}
  ul.task-list {{ list-style: none; padding-left: 1.4em; }}
  li.task-item input[type="checkbox"] {{ margin-right: 6px; vertical-align: middle; accent-color: var(--accent); }}
  hr {{ border: none; border-top: 1px solid var(--border); margin: 24px 0; }}
  .vellir-pagebreak {{ page-break-after: always; break-after: page; }}
  @media print {{
    :root {{
      --bg: #ffffff;
      --fg: #1f2328;
      --heading: #111827;
      --heading-rule: #d8dee4;
      --muted: #59636e;
      --surface: #f6f8fa;
      --border: #d0d7de;
      --quote-bg: #f6f8fa;
      --code-bg: #f6f8fa;
      --code-fg: #24292f;
      --code-header: #eef1f4;
      --code-hdr-fg: #57606a;
      --code-border: #d8dee4;
      --code-ln: #8c959f;
      --inline-code-bg: #f0f2f5;
      --inline-code-fg: #1e40af;
      --tok-kw: #6d28d9;
      --tok-ty: #0369a1;
      --tok-str: #116329;
      --tok-num: #953800;
      --tok-cmt: #59636e;
      --tok-fn: #1d4ed8;
      --tok-attr: #be185d;
      --tok-op: #cf222e;
      --tok-const: #0550ae;
      --tok-prop: #0550ae;
      --tok-punc: #59636e;
      --tbl-head: #f6f8fa;
      --tbl-stripe: #fafbfc;
      --tbl-border: #d0d7de;
      --accent: #1e40af;
      --link: #1e40af;
    }}
    body {{ padding: 0; background: #ffffff; color: #1f2328; }}
    pre, pre code {{ white-space: pre-wrap; overflow-wrap: anywhere; }}
    h1, h2, h3, h4 {{ break-after: avoid; }}
    thead {{ display: table-header-group; }}
    tr, figure, .vellir-mermaid, .vellir-math-block, .vellir-callout, .vellir-code {{ break-inside: avoid; }}
  }}"#,
        bg = color_hex(spec.ui.background),
        fg = color_hex(spec.ui.foreground),
        heading = color_hex(spec.heading),
        heading_rule = color_hex(spec.heading_rule),
        muted = color_hex(spec.ui.muted_foreground),
        surface = color_hex(spec.ui.surface),
        border = color_hex(spec.ui.border),
        accent = color_hex(spec.ui.accent),
        link = color_hex(spec.link),
        quote_bar = color_hex(spec.quote_bar),
        quote_bg = color_hex(spec.quote_bg),
        ic_fg = color_hex(spec.inline_code_fg),
        ic_bg = color_hex(spec.inline_code_bg),
        mark = color_hex(spec.highlight_bg),
        code_bg = color_hex(spec.code.background),
        code_fg = color_hex(spec.code.foreground),
        code_hdr = color_hex(spec.code.header_bg),
        code_hdr_fg = color_hex(spec.code.header_fg),
        code_border = color_hex(spec.code.border),
        code_ln = color_hex(spec.code.line_number),
        tok_kw = color_hex(spec.code.keyword),
        tok_ty = color_hex(spec.code.type_name),
        tok_str = color_hex(spec.code.string),
        tok_num = color_hex(spec.code.number),
        tok_cmt = color_hex(spec.code.comment),
        tok_fn = color_hex(spec.code.function),
        tok_attr = color_hex(spec.code.attribute),
        tok_op = color_hex(spec.code.operator),
        tok_const = color_hex(spec.code.constant),
        tok_prop = color_hex(spec.code.property),
        tok_punc = color_hex(spec.code.punct),
        tbl_head = color_hex(spec.table.header_bg),
        tbl_stripe = color_hex(spec.table.stripe_bg),
        tbl_border = color_hex(spec.table.grid),
    )
}

fn render_frontmatter_html(entries: &[(String, String)], out: &mut String) {
    out.push_str("<section class=\"vellir-props\">\n");
    for (k, v) in entries {
        out.push_str("<div class=\"prop-row\"><span class=\"k\">");
        out.push_str(&escape_html(k));
        out.push_str("</span><span>");
        if k.eq_ignore_ascii_case("tags") {
            let trimmed = v.trim_matches(|c| c == '[' || c == ']');
            for tag in trimmed.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                let clean = tag.trim_matches(|c| c == '"' || c == '\'');
                out.push_str("<span class=\"vellir-tag\">");
                out.push_str(&escape_html(clean));
                out.push_str("</span>");
            }
        } else {
            out.push_str(&escape_html(v));
        }
        out.push_str("</span></div>\n");
    }
    out.push_str("</section>\n");
}

fn render_toc_html(doc: &ExportDoc, locale: Locale, out: &mut String) {
    let heading = match locale {
        Locale::ZhCn => "目录",
        Locale::En => "Table of Contents",
    };
    let min_level = doc.headings.iter().map(|h| h.level).min().unwrap_or(1);
    out.push_str("<nav class=\"vellir-toc\"><div class=\"vellir-toc-title\">");
    out.push_str(heading);
    out.push_str("</div><ul>\n");
    for h in &doc.headings {
        let indent = h.level.saturating_sub(min_level).min(4) as usize * 16;
        out.push_str(&format!(
            "<li style=\"padding-left:{indent}px\"><a href=\"#{}\">{}</a></li>\n",
            escape_html(&h.id),
            escape_html(&h.text)
        ));
    }
    out.push_str("</ul></nav>\n");
}

#[allow(clippy::too_many_arguments)]
fn render_blocks_html(
    blocks: &[Block],
    current_file: Option<&Path>,
    workspace_dir: Option<&Path>,
    img_cache: &mut HashMap<String, Option<String>>,
    svg_seq: &mut usize,
    opts: &ExportOptions,
    out: &mut String,
) {
    for block in blocks {
        match block {
            Block::Heading { level, id, runs } => {
                let lvl = (*level).clamp(1, 6);
                out.push_str(&format!("<h{lvl} id=\"{}\">", escape_html(id)));
                render_inlines_html(runs, current_file, workspace_dir, img_cache, out);
                out.push_str(&format!("</h{lvl}>\n"));
            }
            Block::Paragraph(runs) => {
                out.push_str("<p>");
                render_inlines_html(runs, current_file, workspace_dir, img_cache, out);
                out.push_str("</p>\n");
            }
            Block::CodeBlock { lang, code } => {
                render_code_block_html(lang, code, opts, out);
            }
            Block::MathBlock { raw } => {
                render_math_block_html(raw, out);
            }
            Block::Mermaid { source, diagram } => {
                render_mermaid_svg_html(source, diagram, opts, svg_seq, out);
            }
            Block::BlockQuote(inner) => {
                out.push_str("<blockquote>\n");
                render_blocks_html(inner, current_file, workspace_dir, img_cache, svg_seq, opts, out);
                out.push_str("</blockquote>\n");
            }
            Block::Callout {
                kind,
                title,
                blocks: inner,
            } => {
                let slug = callout_css_slug(*kind);
                out.push_str(&format!(
                    "<div class=\"vellir-callout callout-{slug}\"><div class=\"vellir-callout-title\"><span class=\"vellir-callout-icon\">{}</span>{}</div><div class=\"vellir-callout-body\">\n",
                    kind.icon_glyph(),
                    escape_html(title)
                ));
                render_blocks_html(inner, current_file, workspace_dir, img_cache, svg_seq, opts, out);
                out.push_str("</div></div>\n");
            }
            Block::List { ordered, items } => {
                render_list_html(*ordered, items, current_file, workspace_dir, img_cache, svg_seq, opts, out);
            }
            Block::Table {
                alignments,
                header,
                rows,
            } => {
                render_table_html(alignments, header, rows, current_file, workspace_dir, img_cache, out);
            }
            Block::Figure {
                src,
                alt,
                width_px,
            } => {
                let resolved = resolve_html_img_src(src, current_file, workspace_dir, img_cache);
                let style_attr = width_px
                    .map(|w| format!(" style=\"width:{w:.0}px;max-width:100%\""))
                    .unwrap_or_default();
                out.push_str("<figure class=\"vellir-fig\"><img src=\"");
                out.push_str(&escape_html(&resolved));
                out.push_str("\" alt=\"");
                out.push_str(&escape_html(alt));
                out.push('"');
                out.push_str(&style_attr);
                out.push('>');
                if !alt.trim().is_empty() {
                    out.push_str("<figcaption>");
                    out.push_str(&escape_html(alt.trim()));
                    out.push_str("</figcaption>");
                }
                out.push_str("</figure>\n");
            }
            Block::ThematicBreak => out.push_str("<hr>\n"),
            Block::PageBreak => out.push_str("<div class=\"vellir-pagebreak\"></div>\n"),
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_list_html(
    ordered: Option<u64>,
    items: &[ListItem],
    current_file: Option<&Path>,
    workspace_dir: Option<&Path>,
    img_cache: &mut HashMap<String, Option<String>>,
    svg_seq: &mut usize,
    opts: &ExportOptions,
    out: &mut String,
) {
    let has_tasks = items.iter().any(|i| i.task.is_some());
    match ordered {
        Some(1) => out.push_str("<ol>\n"),
        Some(start) => out.push_str(&format!("<ol start=\"{start}\">\n")),
        None if has_tasks => out.push_str("<ul class=\"task-list\">\n"),
        None => out.push_str("<ul>\n"),
    }
    for item in items {
        if let Some(checked) = item.task {
            let chk = if checked { " checked" } else { "" };
            out.push_str("<li class=\"task-item\"><input type=\"checkbox\" disabled");
            out.push_str(chk);
            out.push('>');
        } else {
            out.push_str("<li>");
        }
        // Keep tight single-paragraph list items compact.
        if item.blocks.len() == 1
            && let Block::Paragraph(runs) = &item.blocks[0]
        {
            render_inlines_html(runs, current_file, workspace_dir, img_cache, out);
        } else {
            render_blocks_html(&item.blocks, current_file, workspace_dir, img_cache, svg_seq, opts, out);
        }
        out.push_str("</li>\n");
    }
    if ordered.is_some() {
        out.push_str("</ol>\n");
    } else {
        out.push_str("</ul>\n");
    }
}

fn render_table_html(
    alignments: &[TableAlign],
    header: &[Vec<InlineRun>],
    rows: &[Vec<Vec<InlineRun>>],
    current_file: Option<&Path>,
    workspace_dir: Option<&Path>,
    img_cache: &mut HashMap<String, Option<String>>,
    out: &mut String,
) {
    out.push_str("<table>\n<thead><tr>");
    for (c, cell) in header.iter().enumerate() {
        let align = table_align_style(alignments.get(c).copied().unwrap_or(TableAlign::Left));
        out.push_str(&format!("<th{align}>"));
        render_inlines_html(cell, current_file, workspace_dir, img_cache, out);
        out.push_str("</th>");
    }
    out.push_str("</tr></thead>\n<tbody>\n");
    for row in rows {
        out.push_str("<tr>");
        for (c, cell) in row.iter().enumerate() {
            let align = table_align_style(alignments.get(c).copied().unwrap_or(TableAlign::Left));
            out.push_str(&format!("<td{align}>"));
            render_inlines_html(cell, current_file, workspace_dir, img_cache, out);
            out.push_str("</td>");
        }
        out.push_str("</tr>\n");
    }
    out.push_str("</tbody>\n</table>\n");
}

fn table_align_style(align: TableAlign) -> &'static str {
    match align {
        TableAlign::Left => " style=\"text-align:left\"",
        TableAlign::Center => " style=\"text-align:center\"",
        TableAlign::Right => " style=\"text-align:right\"",
    }
}

fn render_inlines_html(
    runs: &[InlineRun],
    current_file: Option<&Path>,
    workspace_dir: Option<&Path>,
    img_cache: &mut HashMap<String, Option<String>>,
    out: &mut String,
) {
    for run in runs {
        match run {
            InlineRun::Text { text, style } => {
                open_inline_tags(style, out);
                out.push_str(&escape_html(text));
                close_inline_tags(style, out);
            }
            InlineRun::Code { text, style } => {
                open_inline_tags(style, out);
                out.push_str("<code>");
                out.push_str(&escape_html(text));
                out.push_str("</code>");
                close_inline_tags(style, out);
            }
            InlineRun::Math { raw, style, .. } => {
                open_inline_tags(style, out);
                out.push_str("<span class=\"vellir-math-inline\">");
                out.push_str(&escape_html(&format_latex_inline(raw)));
                out.push_str("</span>");
                close_inline_tags(style, out);
            }
            InlineRun::Image {
                src,
                alt,
                width_px,
            } => {
                let resolved = resolve_html_img_src(src, current_file, workspace_dir, img_cache);
                let style_attr = width_px
                    .map(|w| format!(" style=\"width:{w:.0}px;max-width:100%\""))
                    .unwrap_or_default();
                out.push_str("<img src=\"");
                out.push_str(&escape_html(&resolved));
                out.push_str("\" alt=\"");
                out.push_str(&escape_html(alt));
                out.push('"');
                out.push_str(&style_attr);
                out.push('>');
            }
            InlineRun::SoftBreak => out.push('\n'),
            InlineRun::HardBreak => out.push_str("<br>\n"),
        }
    }
}

fn is_safe_href(url: &str) -> bool {
    let cleaned: String = url
        .chars()
        .filter(|c| !c.is_ascii_control() && !c.is_whitespace())
        .collect();
    if cleaned.is_empty() {
        return false;
    }
    if cleaned.starts_with('#') || cleaned.starts_with('/') || cleaned.starts_with("./") || cleaned.starts_with("../") {
        return !cleaned.starts_with("//");
    }
    let lower = cleaned.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("mailto:") {
        return true;
    }
    // Allow plain relative paths that do not declare a URI scheme before `/`, `?`, or `#`.
    let head = lower.split(&['/', '?', '#'][..]).next().unwrap_or("");
    !head.contains(':')
}

fn open_inline_tags(style: &crate::export::doc::InlineStyle, out: &mut String) {
    if let Some(link) = &style.link
        && is_safe_href(link)
    {
        out.push_str("<a href=\"");
        out.push_str(&escape_html(link));
        out.push_str("\">");
    }
    if style.highlight {
        out.push_str("<mark>");
    }
    if style.bold {
        out.push_str("<strong>");
    }
    if style.italic {
        out.push_str("<em>");
    }
    if style.strike {
        out.push_str("<del>");
    }
}

fn close_inline_tags(style: &crate::export::doc::InlineStyle, out: &mut String) {
    if style.strike {
        out.push_str("</del>");
    }
    if style.italic {
        out.push_str("</em>");
    }
    if style.bold {
        out.push_str("</strong>");
    }
    if style.highlight {
        out.push_str("</mark>");
    }
    if let Some(link) = &style.link
        && is_safe_href(link)
    {
        out.push_str("</a>");
    }
}

fn render_code_block_html(lang: &str, code: &str, opts: &ExportOptions, out: &mut String) {
    let is_mac = opts.code_block_style == CodeBlockStyle::MacWindow;
    out.push_str("<div class=\"vellir-code\">");
    if is_mac || !lang.is_empty() {
        out.push_str("<div class=\"vellir-code-bar\">");
        if is_mac {
            out.push_str("<span class=\"vellir-mac-dots\"><i class=\"r\"></i><i class=\"y\"></i><i class=\"g\"></i></span>");
        }
        if !lang.is_empty() {
            out.push_str("<span class=\"vellir-code-lang\">");
            out.push_str(&escape_html(lang));
            out.push_str("</span>");
        }
        out.push_str("</div>");
    }
    if opts.code_line_numbers {
        let digits = code.lines().count().to_string().len().max(2);
        out.push_str(&format!("<pre style=\"--ln-gutter: calc({digits}ch + 14px)\">"));
    } else {
        out.push_str("<pre>");
    }
    if lang.is_empty() {
        out.push_str("<code>");
    } else {
        out.push_str("<code class=\"language-");
        out.push_str(&escape_html(lang));
        out.push_str("\">");
    }
    let mut state = HighlightState::default();
    for line in code.split_inclusive('\n') {
        let (body, nl) = match line.strip_suffix('\n') {
            Some(b) => (b, "\n"),
            None => (line, ""),
        };
        if opts.code_line_numbers {
            // 用 CSS 生成行号，复制代码时保留原始空行、缩进和换行。
            out.push_str("<span class=\"vellir-code-ln\" aria-hidden=\"true\"></span>");
        }
        if lang.is_empty() || body.is_empty() {
            out.push_str(&escape_html(body));
        } else {
            for tok in highlight_line_stateful(lang, body, &mut state) {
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
    out.push_str("</code></pre></div>\n");
}

fn render_math_block_html(raw: &str, out: &mut String) {
    out.push_str("<div class=\"vellir-math-block\">");
    for line in raw.lines().filter(|l| !l.trim().is_empty()) {
        out.push_str("<math display=\"block\"><mrow>");
        for node in parse_display_math(line) {
            match node {
                MathNode::Text(t) => {
                    out.push_str("<mi>");
                    out.push_str(&escape_html(&t));
                    out.push_str("</mi>");
                }
                MathNode::Frac { num, den } => {
                    out.push_str("<mfrac><mrow><mi>");
                    out.push_str(&escape_html(&num));
                    out.push_str("</mi></mrow><mrow><mi>");
                    out.push_str(&escape_html(&den));
                    out.push_str("</mi></mrow></mfrac>");
                }
            }
        }
        out.push_str("</mrow></math>");
    }
    out.push_str("</div>\n");
}

fn render_mermaid_svg_html(
    source: &str,
    diagram: &MermaidDiagram,
    opts: &ExportOptions,
    svg_seq: &mut usize,
    out: &mut String,
) {
    let spec = opts.theme_spec;
    let bg = color_hex(spec.ui.background);
    let fg = color_hex(spec.ui.foreground);
    let muted = color_hex(spec.ui.muted_foreground);
    let accent = color_hex(spec.ui.accent);
    let border = color_hex(spec.ui.border_strong);
    let marker_id = *svg_seq;
    *svg_seq += 1;

    match diagram {
        MermaidDiagram::Flowchart { dir, nodes, edges } if !nodes.is_empty() => {
            let svg = mermaid_flowchart_svg(*dir, nodes, edges, &bg, &fg, &muted, &accent, marker_id);
            out.push_str("<div class=\"vellir-mermaid\">");
            out.push_str(&svg);
            out.push_str("</div>\n");
        }
        MermaidDiagram::Sequence {
            participants,
            messages,
        } if !participants.is_empty() => {
            let svg = mermaid_sequence_svg(participants, messages, &bg, &fg, &accent, &border, marker_id);
            out.push_str("<div class=\"vellir-mermaid\">");
            out.push_str(&svg);
            out.push_str("</div>\n");
        }
        _ => render_code_block_html("mermaid", source, opts, out),
    }
}

fn approx_text_px(s: &str, font_px: f32) -> f32 {
    s.chars()
        .map(|c| {
            if crate::export::fonts::is_wide_cjk(c) {
                font_px
            } else {
                font_px * 0.58
            }
        })
        .sum()
}

#[allow(clippy::too_many_arguments)]
fn mermaid_flowchart_svg(
    dir: FlowDir,
    nodes: &[FlowNode],
    edges: &[FlowEdge],
    bg: &str,
    fg: &str,
    muted: &str,
    accent: &str,
    marker_id: usize,
) -> String {
    let layers = compute_flow_layers(nodes.len(), edges);
    let num_layers = layers.iter().copied().max().unwrap_or(0) + 1;
    let mut groups: Vec<Vec<usize>> = vec![Vec::new(); num_layers];
    for (idx, &l) in layers.iter().enumerate() {
        groups[l].push(idx);
    }
    let max_in_layer = groups.iter().map(Vec::len).max().unwrap_or(1);

    let (w, h) = match dir {
        FlowDir::TopDown => (
            (max_in_layer as f32 * 165.0 + 48.0).clamp(320.0, 960.0),
            (num_layers as f32 * 78.0 + 36.0).max(120.0),
        ),
        FlowDir::LeftRight => (
            (num_layers as f32 * 175.0 + 40.0).clamp(360.0, 1100.0),
            (max_in_layer as f32 * 64.0 + 44.0).max(120.0),
        ),
    };

    let pad = 18.0;
    let mut rects = vec![(0.0f32, 0.0f32, 0.0f32, 0.0f32); nodes.len()];
    match dir {
        FlowDir::TopDown => {
            let row_h = (h - pad * 2.0) / num_layers as f32;
            for (li, group) in groups.iter().enumerate() {
                let slot_w = (w - pad * 2.0) / group.len().max(1) as f32;
                let max_nw = (slot_w - 12.0).max(32.0);
                let cy = pad + row_h * (li as f32 + 0.5);
                for (gi, &ni) in group.iter().enumerate() {
                    let tw = approx_text_px(&nodes[ni].label, 12.5);
                    let (raw_w, min_w, nh) = if nodes[ni].shape == NodeShape::Diamond {
                        (tw * 1.45 + 34.0, 90.0, 48.0_f32.min((row_h - 12.0).max(34.0)))
                    } else {
                        (tw + 28.0, 76.0, 34.0)
                    };
                    let nw = raw_w.min(max_nw).max(max_nw.min(min_w));
                    let cx = pad + slot_w * (gi as f32 + 0.5);
                    rects[ni] = (cx - nw * 0.5, cy - nh * 0.5, nw, nh);
                }
            }
        }
        FlowDir::LeftRight => {
            let col_w = (w - pad * 2.0) / num_layers as f32;
            let max_nw = (col_w - 18.0).max(32.0);
            for (li, group) in groups.iter().enumerate() {
                let slot_h = (h - pad * 2.0) / group.len().max(1) as f32;
                let cx = pad + col_w * (li as f32 + 0.5);
                for (gi, &ni) in group.iter().enumerate() {
                    let tw = approx_text_px(&nodes[ni].label, 12.5);
                    let (raw_w, min_w, nh) = if nodes[ni].shape == NodeShape::Diamond {
                        (tw * 1.45 + 34.0, 90.0, 48.0_f32.min((slot_h - 10.0).max(28.0)))
                    } else {
                        (tw + 26.0, 72.0, 34.0_f32.min((slot_h - 10.0).max(20.0)))
                    };
                    let nw = raw_w.min(max_nw).max(max_nw.min(min_w));
                    let cy = pad + slot_h * (gi as f32 + 0.5);
                    rects[ni] = (cx - nw * 0.5, cy - nh * 0.5, nw, nh);
                }
            }
        }
    }

    let arrow_id = format!("vellir-arrow-{marker_id}");
    let mut svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {w:.1} {h:.1}\" width=\"{w:.0}\" height=\"{h:.0}\">\
         <defs><marker id=\"{arrow_id}\" viewBox=\"0 0 10 10\" refX=\"9\" refY=\"5\" markerWidth=\"6\" markerHeight=\"6\" orient=\"auto-start-reverse\">\
         <path d=\"M 0 1 L 10 5 L 0 9 z\" fill=\"{muted}\"/></marker></defs>"
    );

    for e in edges {
        let (Some(&a), Some(&b)) = (rects.get(e.from), rects.get(e.to)) else {
            continue;
        };
        let (x0, y0, x1, y1) = match dir {
            FlowDir::TopDown => {
                if b.1 + b.3 < a.1 {
                    (a.0 + a.2 * 0.5, a.1, b.0 + b.2 * 0.5, b.1 + b.3)
                } else {
                    (a.0 + a.2 * 0.5, a.1 + a.3, b.0 + b.2 * 0.5, b.1)
                }
            }
            FlowDir::LeftRight => {
                if b.0 + b.2 < a.0 {
                    (a.0, a.1 + a.3 * 0.5, b.0 + b.2, b.1 + b.3 * 0.5)
                } else {
                    (a.0 + a.2, a.1 + a.3 * 0.5, b.0, b.1 + b.3 * 0.5)
                }
            }
        };
        let dash = if e.dashed { " stroke-dasharray=\"5 4\"" } else { "" };
        svg.push_str(&format!(
            "<line x1=\"{x0:.1}\" y1=\"{y0:.1}\" x2=\"{x1:.1}\" y2=\"{y1:.1}\" stroke=\"{muted}\" stroke-width=\"1.4\"{dash} marker-end=\"url(#{arrow_id})\"/>"
        ));
        if let Some(lbl) = &e.label {
            let mx = (x0 + x1) * 0.5;
            let my = (y0 + y1) * 0.5;
            let lw = approx_text_px(lbl, 11.0) + 12.0;
            svg.push_str(&format!(
                "<rect x=\"{:.1}\" y=\"{:.1}\" width=\"{lw:.1}\" height=\"18\" rx=\"4\" fill=\"{bg}\"/>\
                 <text x=\"{mx:.1}\" y=\"{:.1}\" text-anchor=\"middle\" font-size=\"11\" fill=\"{muted}\">{}</text>",
                mx - lw * 0.5,
                my - 9.0,
                my + 4.0,
                escape_html(lbl)
            ));
        }
    }

    for (ni, node) in nodes.iter().enumerate() {
        let (nx, ny, nw, nh) = rects[ni];
        match node.shape {
            NodeShape::Diamond => {
                let cx = nx + nw * 0.5;
                let cy = ny + nh * 0.5;
                svg.push_str(&format!(
                    "<polygon points=\"{cx:.1},{ny:.1} {:.1},{cy:.1} {cx:.1},{:.1} {nx:.1},{cy:.1}\" fill=\"{bg}\" stroke=\"{accent}\" stroke-width=\"1.4\"/>",
                    nx + nw,
                    ny + nh
                ));
            }
            NodeShape::Circle => {
                let rad = (nh * 0.5).max(16.0);
                svg.push_str(&format!(
                    "<rect x=\"{nx:.1}\" y=\"{ny:.1}\" width=\"{nw:.1}\" height=\"{nh:.1}\" rx=\"{rad:.1}\" fill=\"{bg}\" stroke=\"{accent}\" stroke-width=\"1.4\"/>"
                ));
            }
            NodeShape::Rounded => {
                svg.push_str(&format!(
                    "<rect x=\"{nx:.1}\" y=\"{ny:.1}\" width=\"{nw:.1}\" height=\"{nh:.1}\" rx=\"8\" fill=\"{bg}\" stroke=\"{accent}\" stroke-width=\"1.4\"/>"
                ));
            }
            NodeShape::Rect => {
                svg.push_str(&format!(
                    "<rect x=\"{nx:.1}\" y=\"{ny:.1}\" width=\"{nw:.1}\" height=\"{nh:.1}\" rx=\"3\" fill=\"{bg}\" stroke=\"{accent}\" stroke-width=\"1.4\"/>"
                ));
            }
        }
        svg.push_str(&format!(
            "<text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"middle\" font-size=\"12.5\" fill=\"{fg}\">{}</text>",
            nx + nw * 0.5,
            ny + nh * 0.5 + 4.5,
            escape_html(&node.label)
        ));
    }

    svg.push_str("</svg>");
    svg
}

fn mermaid_sequence_svg(
    participants: &[String],
    messages: &[SeqMessage],
    bg: &str,
    fg: &str,
    accent: &str,
    border: &str,
    marker_id: usize,
) -> String {
    let count = participants.len();
    let w = (count as f32 * 160.0 + 40.0).clamp(320.0, 960.0);
    let h = (92.0 + messages.len() as f32 * 40.0).max(120.0);
    let pad_x = 20.0;
    let slot_w = (w - pad_x * 2.0) / count as f32;
    let header_y = 14.0;
    let header_h = 30.0;
    let max_bw = (slot_w - 10.0).max(28.0);
    let arrow_id = format!("vellir-seq-arrow-{marker_id}");

    let mut svg = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {w:.1} {h:.1}\" width=\"{w:.0}\" height=\"{h:.0}\">\
         <defs><marker id=\"{arrow_id}\" viewBox=\"0 0 10 10\" refX=\"9\" refY=\"5\" markerWidth=\"6\" markerHeight=\"6\" orient=\"auto-start-reverse\">\
         <path d=\"M 0 1 L 10 5 L 0 9 z\" fill=\"{accent}\"/></marker></defs>"
    );

    let mut xs = Vec::with_capacity(count);
    for (i, name) in participants.iter().enumerate() {
        let cx = pad_x + slot_w * (i as f32 + 0.5);
        xs.push(cx);
        let bw = (approx_text_px(name, 12.5) + 24.0)
            .min(max_bw)
            .max(max_bw.min(64.0));
        svg.push_str(&format!(
            "<rect x=\"{:.1}\" y=\"{header_y:.1}\" width=\"{bw:.1}\" height=\"{header_h:.1}\" rx=\"6\" fill=\"{bg}\" stroke=\"{accent}\" stroke-width=\"1.25\"/>\
             <text x=\"{cx:.1}\" y=\"{:.1}\" text-anchor=\"middle\" font-size=\"12.5\" font-weight=\"600\" fill=\"{fg}\">{}</text>\
             <line x1=\"{cx:.1}\" y1=\"{:.1}\" x2=\"{cx:.1}\" y2=\"{:.1}\" stroke=\"{border}\" stroke-width=\"1\" stroke-dasharray=\"4 4\"/>",
            cx - bw * 0.5,
            header_y + header_h * 0.5 + 4.5,
            escape_html(name),
            header_y + header_h + 2.0,
            h - 14.0
        ));
    }

    for (mi, msg) in messages.iter().enumerate() {
        let (Some(&x0), Some(&x1)) = (xs.get(msg.from), xs.get(msg.to)) else {
            continue;
        };
        let y = header_y + header_h + 30.0 + mi as f32 * 40.0;
        if (x0 - x1).abs() < 1.0 {
            continue;
        }
        let dash = if msg.dashed { " stroke-dasharray=\"5 4\"" } else { "" };
        svg.push_str(&format!(
            "<line x1=\"{x0:.1}\" y1=\"{y:.1}\" x2=\"{x1:.1}\" y2=\"{y:.1}\" stroke=\"{accent}\" stroke-width=\"1.4\"{dash} marker-end=\"url(#{arrow_id})\"/>"
        ));
        if !msg.label.is_empty() {
            svg.push_str(&format!(
                "<text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"middle\" font-size=\"11.5\" fill=\"{fg}\">{}</text>",
                (x0 + x1) * 0.5,
                y - 6.0,
                escape_html(&msg.label)
            ));
        }
    }

    svg.push_str("</svg>");
    svg
}

fn resolve_html_img_src(
    src: &str,
    current_file: Option<&Path>,
    workspace_dir: Option<&Path>,
    cache: &mut HashMap<String, Option<String>>,
) -> String {
    if src.contains("://") || src.starts_with("//") || src.starts_with("data:") {
        return src.to_owned();
    }
    if let Some(hit) = cache.get(src) {
        return hit.clone().unwrap_or_else(|| src.to_owned());
    }
    let data_uri = load_as_data_uri(src, current_file, workspace_dir);
    cache.insert(src.to_owned(), data_uri.clone());
    data_uri.unwrap_or_else(|| src.to_owned())
}

pub(crate) fn load_as_data_uri(
    src: &str,
    current_file: Option<&Path>,
    workspace_dir: Option<&Path>,
) -> Option<String> {
    let path = resolve_image_path(src, current_file, workspace_dir)?;
    let meta = std::fs::metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > 15 * 1024 * 1024 {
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

pub(crate) fn encode_base64(input: &[u8]) -> String {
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
        TokenKind::Operator => Some("tok-op"),
        TokenKind::Constant => Some("tok-const"),
        TokenKind::Property => Some("tok-prop"),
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

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}
