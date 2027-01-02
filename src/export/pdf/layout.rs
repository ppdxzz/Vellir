//! Publishing-grade pagination, CJK Kinsoku line-breaking, repeated-header multi-page tables,
//! vector Mermaid/Math layout, and two-pass TOC generation.

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::Path;

use cpui::Color;

use crate::export::ExportOptions;
use crate::export::doc::{Block, ExportDoc, InlineRun, InlineStyle};
use crate::export::fonts::{FontMeasurer, FontStyle};
use crate::i18n::Locale;
use crate::markdown::{CalloutKind, TableAlign};
use crate::math::{MathNode, format_latex_inline, parse_display_math};
use crate::mermaid::{
    FlowDir, FlowEdge, FlowNode, MermaidDiagram, NodeShape, SeqMessage, compute_flow_layers,
};
use crate::syntax::{HighlightState, highlight_line_stateful, token_color_with_palette};
use crate::theme::{CodeBlockStyle, HeadingStyle, QuoteStyle, ThemeSpec, callout_accent_color};

use super::{
    ExportImageCache, LinkDest, PdfOp, PdfPlan, PlannedBookmark, PlannedLink, PlannedPage,
};

const BASE_FONT_SIZE: f32 = 10.5;
const CODE_FONT_SIZE: f32 = 8.8;
const TABLE_FONT_SIZE: f32 = 9.2;
const CAPTION_FONT_SIZE: f32 = 8.5;

/// Lays out `doc` into paginated vector operations.
/// Performs a fast two-pass assembly when TOC is enabled so TOC page numbers and internal
/// link destinations are 100% exact.
pub(crate) fn layout_document(
    doc: &ExportDoc,
    opts: &ExportOptions,
    measurer: &mut FontMeasurer<'_>,
    current_file: Option<&Path>,
    workspace_dir: Option<&Path>,
) -> PdfPlan {
    let (page_w, page_h) = opts.paper.points();
    let margin_x = opts.margins.horizontal_pt();
    let margin_top = opts.margins.vertical_pt();
    let margin_bottom = opts.margins.vertical_pt();

    let mut images = ExportImageCache::new();
    let mut ctx = LayoutCtx::new(
        page_w,
        page_h,
        margin_x,
        margin_top,
        margin_bottom,
        opts,
        current_file,
        workspace_dir,
        &mut images,
        measurer,
    );

    // Optional Frontmatter card at top of page 1 (when requested).
    if opts.include_frontmatter && !doc.frontmatter.is_empty() {
        ctx.layout_frontmatter(&doc.frontmatter);
    }

    ctx.layout_blocks(&doc.blocks, 0.0, ctx.content_w(), 0);
    let (mut body_pages, mut anchors, mut bookmarks) = ctx.finish();

    // Two-pass TOC insertion: measure real TOC pages, shift body anchor page indices by `toc_pages`,
    // and prepend the TOC pages with exact 1-based page numbers and clickable destinations.
    if opts.include_toc && !doc.headings.is_empty() {
        let toc_pages = build_toc_pages(
            doc,
            opts,
            page_w,
            page_h,
            margin_x,
            margin_top,
            margin_bottom,
            &anchors,
            measurer,
        );
        let shift = toc_pages.len();
        if shift > 0 {
            for (p, _) in anchors.values_mut() {
                *p += shift;
            }
            for bm in &mut bookmarks {
                bm.page_idx += shift;
            }
            // Rebuild TOC pages with shifted page numbers so printed page numbers match actual pages.
            let final_toc = build_toc_pages(
                doc,
                opts,
                page_w,
                page_h,
                margin_x,
                margin_top,
                margin_bottom,
                &anchors,
                measurer,
            );
            let mut combined = final_toc;
            combined.append(&mut body_pages);
            body_pages = combined;
        }
    }

    PdfPlan {
        page_w,
        page_h,
        margin_x,
        margin_top,
        margin_bottom,
        pages: body_pages,
        anchors,
        bookmarks,
    }
}

#[allow(clippy::too_many_arguments)]
fn build_toc_pages(
    doc: &ExportDoc,
    opts: &ExportOptions,
    page_w: f32,
    page_h: f32,
    margin_x: f32,
    margin_top: f32,
    margin_bottom: f32,
    anchors: &HashMap<String, (usize, f32)>,
    measurer: &mut FontMeasurer<'_>,
) -> Vec<PlannedPage> {
    let content_w = (page_w - margin_x * 2.0).max(120.0);
    let max_y = page_h - margin_bottom;
    let theme = opts.theme_spec;

    let mut pages = Vec::new();
    let mut ops = Vec::new();
    let mut links = Vec::new();
    let mut y = margin_top;

    // TOC heading
    let toc_title = match opts.locale {
        Locale::ZhCn => "目录",
        Locale::En => "Table of Contents",
    };
    let (h_asc, h_desc) = measurer.metrics(FontStyle::Bold, 18.0);
    ops.push(PdfOp::Text {
        x: margin_x,
        baseline_y: y + h_asc,
        text: toc_title.to_owned(),
        style: FontStyle::Bold,
        font_size: 18.0,
        color: theme.heading,
    });
    y += h_asc + h_desc + 8.0;
    ops.push(PdfOp::Line {
        x0: margin_x,
        y0: y,
        x1: margin_x + content_w,
        y1: y,
        width: 0.75,
        color: theme.heading_rule,
        dashed: false,
    });
    y += 14.0;

    let min_level = doc.headings.iter().map(|h| h.level).min().unwrap_or(1);

    for heading in &doc.headings {
        let depth = heading.level.saturating_sub(min_level).min(4) as f32;
        let is_top = heading.level <= min_level;
        let font_size = if is_top { 10.5 } else { 9.6 };
        let style = if is_top {
            FontStyle::Bold
        } else {
            FontStyle::Regular
        };
        let row_h = if is_top { 22.0 } else { 19.0 };
        if y + row_h > max_y && !ops.is_empty() {
            pages.push(PlannedPage {
                bg_ops: Vec::new(),
                ops: std::mem::take(&mut ops),
                links: std::mem::take(&mut links),
                section_header: Some(toc_title.to_owned()),
                is_toc: true,
            });
            y = margin_top;
        }

        let indent = depth * 14.0;
        let (asc, _) = measurer.metrics(style, font_size);
        let baseline = y + asc + 2.0;

        let target_loc = anchors.get(&heading.id).copied();
        let page_num_str = target_loc
            .map(|(p, _)| format!("{}", p + 1))
            .unwrap_or_else(|| "1".to_owned());
        let num_w = measurer.measure_text(FontStyle::Regular, &page_num_str, font_size);
        let num_x = margin_x + content_w - num_w;

        let max_label_w = (num_x - (margin_x + indent) - 18.0).max(40.0);
        let label = truncate_text(measurer, style, &heading.text, font_size, max_label_w);
        let label_w = measurer.measure_text(style, &label, font_size);

        let text_color = if is_top {
            theme.heading
        } else {
            theme.ui.foreground
        };
        ops.push(PdfOp::Text {
            x: margin_x + indent,
            baseline_y: baseline,
            text: label,
            style,
            font_size,
            color: text_color,
        });

        // Dotted leader line between label and page number.
        let dot_start = margin_x + indent + label_w + 6.0;
        let dot_end = num_x - 6.0;
        if dot_end - dot_start > 10.0 {
            ops.push(PdfOp::Line {
                x0: dot_start,
                y0: baseline - 1.5,
                x1: dot_end,
                y1: baseline - 1.5,
                width: 0.55,
                color: theme.ui.border_strong,
                dashed: true,
            });
        }

        ops.push(PdfOp::Text {
            x: num_x,
            baseline_y: baseline,
            text: page_num_str,
            style: FontStyle::Regular,
            font_size,
            color: theme.ui.muted_foreground,
        });

        if let Some((target_page, target_y)) = target_loc {
            links.push(PlannedLink {
                x: margin_x + indent,
                y,
                w: (content_w - indent).max(10.0),
                h: row_h,
                target: LinkDest::PagePoint {
                    page_idx: target_page,
                    y: target_y,
                },
            });
        }

        y += row_h;
    }

    if !ops.is_empty() {
        pages.push(PlannedPage {
            bg_ops: Vec::new(),
            ops,
            links,
            section_header: Some(toc_title.to_owned()),
            is_toc: true,
        });
    }
    pages
}

fn truncate_text(
    measurer: &mut FontMeasurer<'_>,
    style: FontStyle,
    text: &str,
    font_size: f32,
    max_w: f32,
) -> String {
    if measurer.measure_text(style, text, font_size) <= max_w {
        return text.to_owned();
    }
    let ellipsis_w = measurer.measure_text(style, "…", font_size);
    let budget = (max_w - ellipsis_w).max(0.0);
    let mut out = String::new();
    let mut w = 0.0f32;
    for ch in text.chars() {
        let cw = measurer.char_width(style, ch, font_size);
        if w + cw > budget {
            break;
        }
        out.push(ch);
        w += cw;
    }
    out.push('…');
    out
}

/// Positioned inline piece on a single wrapped line.
#[derive(Clone)]
struct LinePiece {
    x_offset: f32,
    width: f32,
    text: String,
    style: FontStyle,
    font_size: f32,
    color: Color,
    bg_pill: Option<Color>,
    highlight: Option<Color>,
    strike: bool,
    underline: bool,
    link: Option<LinkDest>,
}

struct WrappedLine {
    pieces: Vec<LinePiece>,
    width: f32,
    height: f32,
    ascent: f32,
}

type LayoutOutput = (
    Vec<PlannedPage>,
    HashMap<String, (usize, f32)>,
    Vec<PlannedBookmark>,
);

struct LayoutCtx<'a, 'f> {
    page_w: f32,
    page_h: f32,
    margin_x: f32,
    margin_top: f32,
    margin_bottom: f32,
    opts: &'a ExportOptions,
    theme: ThemeSpec,
    current_file: Option<&'a Path>,
    workspace_dir: Option<&'a Path>,
    images: &'a mut ExportImageCache,
    measurer: &'a mut FontMeasurer<'f>,

    pages: Vec<PlannedPage>,
    cur_bg_ops: Vec<PdfOp>,
    cur_ops: Vec<PdfOp>,
    cur_links: Vec<PlannedLink>,
    cur_section: Option<String>,
    page_section: Option<String>,
    page_section_set_on_page: bool,
    y: f32,
    anchors: HashMap<String, (usize, f32)>,
    bookmarks: Vec<PlannedBookmark>,
}

impl<'a, 'f> LayoutCtx<'a, 'f> {
    #[allow(clippy::too_many_arguments)]
    fn new(
        page_w: f32,
        page_h: f32,
        margin_x: f32,
        margin_top: f32,
        margin_bottom: f32,
        opts: &'a ExportOptions,
        current_file: Option<&'a Path>,
        workspace_dir: Option<&'a Path>,
        images: &'a mut ExportImageCache,
        measurer: &'a mut FontMeasurer<'f>,
    ) -> Self {
        Self {
            page_w,
            page_h,
            margin_x,
            margin_top,
            margin_bottom,
            opts,
            theme: opts.theme_spec,
            current_file,
            workspace_dir,
            images,
            measurer,
            pages: Vec::new(),
            cur_bg_ops: Vec::new(),
            cur_ops: Vec::new(),
            cur_links: Vec::new(),
            cur_section: None,
            page_section: None,
            page_section_set_on_page: false,
            y: margin_top,
            anchors: HashMap::new(),
            bookmarks: Vec::new(),
        }
    }

    fn content_w(&self) -> f32 {
        (self.page_w - self.margin_x * 2.0).max(120.0)
    }

    fn max_y(&self) -> f32 {
        self.page_h - self.margin_bottom
    }

    fn at_page_top(&self) -> bool {
        (self.y - self.margin_top).abs() < 0.5 && self.cur_ops.is_empty()
    }

    fn current_page_idx(&self) -> usize {
        self.pages.len()
    }

    fn next_page(&mut self) {
        if self.at_page_top() && !self.pages.is_empty() {
            return;
        }
        let header = self.page_section.take().or_else(|| self.cur_section.clone());
        self.pages.push(PlannedPage {
            bg_ops: std::mem::take(&mut self.cur_bg_ops),
            ops: std::mem::take(&mut self.cur_ops),
            links: std::mem::take(&mut self.cur_links),
            section_header: header,
            is_toc: false,
        });
        self.y = self.margin_top;
        self.page_section = self.cur_section.clone();
        self.page_section_set_on_page = false;
    }

    fn ensure_space(&mut self, needed_h: f32) {
        if self.y + needed_h > self.max_y() && !self.at_page_top() {
            self.next_page();
        }
    }

    fn finish(mut self) -> LayoutOutput {
        if !self.cur_ops.is_empty() || !self.cur_bg_ops.is_empty() || self.pages.is_empty() {
            let header = self.page_section.take().or_else(|| self.cur_section.clone());
            self.pages.push(PlannedPage {
                bg_ops: self.cur_bg_ops,
                ops: self.cur_ops,
                links: self.cur_links,
                section_header: header,
                is_toc: false,
            });
        }
        (self.pages, self.anchors, self.bookmarks)
    }

    fn prepend_page_bg_ops(&mut self, page_idx: usize, mut ops: Vec<PdfOp>) {
        let target = if page_idx < self.pages.len() {
            &mut self.pages[page_idx].bg_ops
        } else {
            &mut self.cur_bg_ops
        };
        ops.append(target);
        *target = ops;
    }

    fn line_height(&self, font_size: f32) -> f32 {
        font_size * 1.56 * self.opts.line_spacing_mult.clamp(0.88, 1.25)
    }

    fn layout_frontmatter(&mut self, entries: &[(String, String)]) {
        let x = self.margin_x;
        let w = self.content_w();
        let pad_x = 12.0;
        let pad_y = 9.0;
        let row_h = 15.5;
        let card_h = pad_y * 2.0 + entries.len() as f32 * row_h;
        self.ensure_space(card_h);

        let top = self.y;
        self.cur_ops.push(PdfOp::FillRect {
            x,
            y: top,
            w,
            h: card_h,
            radius: 5.0,
            color: self.theme.ui.surface,
        });
        self.cur_ops.push(PdfOp::StrokeRect {
            x,
            y: top,
            w,
            h: card_h,
            radius: 5.0,
            width: 0.6,
            color: self.theme.ui.border,
        });

        let max_key_w = entries
            .iter()
            .map(|(k, _)| self.measurer.measure_text(FontStyle::Bold, k, 9.0))
            .fold(0.0f32, f32::max);
        let key_col_w = (max_key_w + 14.0).clamp(64.0, (w * 0.34).max(80.0));
        let key_text_max_w = (key_col_w - 10.0).max(36.0);
        let val_text_max_w = (w - pad_x * 2.0 - key_col_w).max(40.0);

        let (asc, _) = self.measurer.metrics(FontStyle::Regular, 9.0);
        let mut ry = top + pad_y;
        for (k, v) in entries {
            let baseline = ry + asc + 1.0;
            let key_label = truncate_text(self.measurer, FontStyle::Bold, k, 9.0, key_text_max_w);
            self.cur_ops.push(PdfOp::Text {
                x: x + pad_x,
                baseline_y: baseline,
                text: key_label,
                style: FontStyle::Bold,
                font_size: 9.0,
                color: self.theme.ui.muted_foreground,
            });
            let val = truncate_text(self.measurer, FontStyle::Regular, v, 9.0, val_text_max_w);
            self.cur_ops.push(PdfOp::Text {
                x: x + pad_x + key_col_w,
                baseline_y: baseline,
                text: val,
                style: FontStyle::Regular,
                font_size: 9.0,
                color: self.theme.ui.foreground,
            });
            ry += row_h;
        }
        self.y = top + card_h + 14.0;
    }

    fn layout_blocks(&mut self, blocks: &[Block], indent: f32, max_w: f32, depth: usize) {
        let x = self.margin_x + indent;
        for (i, block) in blocks.iter().enumerate() {
            let next_block = blocks.get(i + 1);
            match block {
                Block::Heading { level, id, runs } => {
                    self.layout_heading(*level, id, runs, x, max_w, next_block);
                }
                Block::Paragraph(runs) => {
                    self.layout_paragraph(runs, x, max_w, BASE_FONT_SIZE, self.theme.ui.foreground, 8.0);
                }
                Block::CodeBlock { lang, code } => {
                    self.layout_code_block(lang, code, x, max_w);
                }
                Block::MathBlock { raw } => {
                    self.layout_math_block(raw, x, max_w);
                }
                Block::Mermaid { source, diagram } => {
                    self.layout_mermaid(source, diagram, x, max_w);
                }
                Block::BlockQuote(inner) => {
                    self.layout_blockquote(inner, indent, max_w, depth);
                }
                Block::Callout {
                    kind,
                    title,
                    blocks: inner,
                } => {
                    self.layout_callout(*kind, title, inner, indent, max_w, depth);
                }
                Block::List { ordered, items } => {
                    self.layout_list(*ordered, items, indent, max_w, depth);
                }
                Block::Table {
                    alignments,
                    header,
                    rows,
                } => {
                    self.layout_table(alignments, header, rows, x, max_w);
                }
                Block::Figure {
                    src,
                    alt,
                    width_px,
                } => {
                    self.layout_figure(src, alt, *width_px, x, max_w);
                }
                Block::ThematicBreak => {
                    self.ensure_space(18.0);
                    let ly = self.y + 8.0;
                    self.cur_ops.push(PdfOp::Line {
                        x0: x,
                        y0: ly,
                        x1: x + max_w,
                        y1: ly,
                        width: 0.75,
                        color: self.theme.ui.border,
                        dashed: false,
                    });
                    self.y += 18.0;
                }
                Block::PageBreak => {
                    self.next_page();
                }
            }
        }
    }

    fn layout_heading(
        &mut self,
        level: u8,
        id: &str,
        runs: &[InlineRun],
        x: f32,
        max_w: f32,
        next_block: Option<&Block>,
    ) {
        let (font_size, top_gap, bottom_gap) = match level {
            1 => (19.5, 16.0, 9.0),
            2 => (15.0, 14.0, 7.0),
            3 => (12.5, 11.0, 5.5),
            4 => (11.2, 9.0, 4.5),
            _ => (10.5, 8.0, 4.0),
        };
        let has_rule = match self.theme.heading_style {
            HeadingStyle::Rule => level <= 2,
            HeadingStyle::Bar => level == 1,
            HeadingStyle::Clean => false,
        };
        let has_left_bar = self.theme.heading_style == HeadingStyle::Bar && level == 2;
        let text_x = if has_left_bar { x + 8.0 } else { x };
        let text_w = if has_left_bar {
            (max_w - 8.0).max(60.0)
        } else {
            max_w
        };
        let top_space = if self.at_page_top() { 0.0 } else { top_gap };
        let lines = self.wrap_inlines(
            runs,
            text_w,
            font_size,
            true,
            self.theme.heading,
            font_size * 1.32,
        );
        let text_h: f32 = lines.iter().map(|l| l.height).sum();
        let rule_h = if has_rule { 5.0 } else { 0.0 };
        let own_h = top_space + text_h + rule_h + bottom_gap;

        // Keep-with-next: reserve at least ~36pt below a heading so headings never sit orphaned at page bottom.
        let keep_follow = if next_block.is_some() { 36.0 } else { 0.0 };
        if self.y + own_h + keep_follow > self.max_y() && !self.at_page_top() {
            self.next_page();
        } else {
            self.y += top_space;
        }

        let anchor_y = self.y;
        let page_idx = self.current_page_idx();
        let plain = crate::export::doc::runs_plain_text(runs);
        self.anchors.insert(id.to_owned(), (page_idx, anchor_y));
        self.bookmarks.push(PlannedBookmark {
            level,
            title: plain.clone(),
            page_idx,
            y: anchor_y,
        });
        if level <= 2 && !plain.is_empty() {
            // Capture the first heading on this page as its running section header.
            if !self.page_section_set_on_page {
                self.page_section = Some(plain.clone());
                self.page_section_set_on_page = true;
            }
            self.cur_section = Some(plain);
        }

        if has_left_bar {
            let bar_h = (text_h * 0.72).max(11.0);
            let bar_y = self.y + (text_h - bar_h) * 0.4;
            self.cur_ops.push(PdfOp::FillRect {
                x,
                y: bar_y,
                w: 2.8,
                h: bar_h,
                radius: 1.4,
                color: self.theme.ui.accent,
            });
        }
        for line in &lines {
            self.emit_wrapped_line(line, text_x, text_w, TableAlign::Left);
            self.y += line.height;
        }
        if has_rule {
            self.y += 2.5;
            self.cur_ops.push(PdfOp::Line {
                x0: x,
                y0: self.y,
                x1: x + max_w,
                y1: self.y,
                width: if level == 1 { 0.85 } else { 0.55 },
                color: self.theme.heading_rule,
                dashed: false,
            });
            self.y += 2.5;
        }
        self.y += bottom_gap;
    }

    fn layout_paragraph(
        &mut self,
        runs: &[InlineRun],
        x: f32,
        max_w: f32,
        font_size: f32,
        base_color: Color,
        after_gap: f32,
    ) {
        let lh = self.line_height(font_size);
        let lines = self.wrap_inlines(runs, max_w, font_size, false, base_color, lh);
        if lines.is_empty() {
            return;
        }
        let n = lines.len();
        let mut i = 0usize;
        while i < n {
            let remaining_lines = n - i;
            let avail = self.max_y() - self.y;
            let line_h = lines[i].height;

            // Count how many consecutive lines fit on this page.
            let mut fit = 0usize;
            let mut sum_h = 0.0f32;
            while i + fit < n && sum_h + lines[i + fit].height <= avail + 0.5 {
                sum_h += lines[i + fit].height;
                fit += 1;
            }

            if fit == 0 {
                if self.at_page_top() {
                    // Single line taller than page (extreme edge case): emit 1 line to avoid infinite loop.
                    fit = 1;
                } else {
                    self.next_page();
                    continue;
                }
            } else if fit < remaining_lines {
                // Orphan protection: avoid leaving a single orphan line at bottom of page when paragraph has >= 2 lines.
                if fit == 1 && !self.at_page_top() && remaining_lines >= 2 {
                    self.next_page();
                    continue;
                }
                // Widow protection: avoid pushing just 1 lone widow line onto the next page.
                if remaining_lines - fit == 1 && fit >= 3 {
                    fit -= 1;
                }
            }

            for line in &lines[i..i + fit] {
                self.emit_wrapped_line(line, x, max_w, TableAlign::Left);
                self.y += line.height;
            }
            i += fit;
            if i < n && self.y + line_h > self.max_y() {
                self.next_page();
            }
        }
        self.y += after_gap;
    }

    fn layout_code_block(&mut self, lang: &str, code: &str, x: f32, max_w: f32) {
        let is_mac = self.opts.code_block_style == CodeBlockStyle::MacWindow;
        let show_ln = self.opts.code_line_numbers;
        let pad_x = 11.0;
        let pad_y = 8.5;
        let lh = CODE_FONT_SIZE * 1.5;

        let raw_code = code.strip_suffix('\n').unwrap_or(code);
        let raw_lines = raw_code.split('\n');
        let ln_gutter_w = if show_ln {
            let digits = raw_lines.clone().count().to_string().len().max(2);
            let sample = "8".repeat(digits);
            (self.measurer.measure_text(FontStyle::Mono, &sample, 7.6) + 12.0).max(22.0)
        } else {
            0.0
        };
        let inner_w = (max_w - pad_x * 2.0 - ln_gutter_w).max(60.0);

        type CodeVisualLine = (Option<usize>, Vec<(String, Color, f32)>);
        // Pre-wrap code lines with stateful syntax highlighting tokens preserved.
        let mut visual_lines: Vec<CodeVisualLine> = Vec::new();
        let mut state = HighlightState::default();
        for (line_idx, raw_line) in raw_lines.enumerate() {
            let expanded = if raw_line.contains('\t') { Cow::Owned(raw_line.replace('\t', "    ")) } else { Cow::Borrowed(raw_line) };
            let segments: Vec<(&str, Color)> = if lang.is_empty() || expanded.is_empty() {
                vec![(&expanded, self.theme.code.foreground)]
            } else {
                highlight_line_stateful(lang, &expanded, &mut state)
                    .into_iter()
                    .map(|tok| {
                        let color = token_color_with_palette(tok.kind, self.theme.code);
                        (&expanded[tok.range], color)
                    })
                    .collect()
            };
            let wrapped = wrap_code_segments(self.measurer, &segments, inner_w, CODE_FONT_SIZE);
            for (sub, segs) in wrapped.into_iter().enumerate() {
                visual_lines.push((if sub == 0 { Some(line_idx + 1) } else { None }, segs));
            }
        }
        if visual_lines.is_empty() {
            visual_lines.push((Some(1), Vec::new()));
        }

        let show_header = is_mac || !lang.is_empty();
        let header_h = if !show_header {
            0.0
        } else if is_mac {
            21.0
        } else {
            18.0
        };
        let radius = if is_mac { 6.0 } else { 4.5 };
        let (asc, _) = self.measurer.metrics(FontStyle::Mono, CODE_FONT_SIZE);
        let mut idx = 0usize;
        let total = visual_lines.len();
        let mut visual_lines = visual_lines.into_iter();

        while idx < total {
            let is_first = idx == 0;
            let top_chrome = if is_first { header_h + pad_y } else { pad_y };
            let min_needed = top_chrome + lh + pad_y;
            if self.y + min_needed > self.max_y() && !self.at_page_top() {
                self.next_page();
            }

            let avail_for_lines = (self.max_y() - self.y - top_chrome - pad_y).max(lh);
            let fit = ((avail_for_lines / lh).floor() as usize)
                .max(1)
                .min(total - idx);
            let block_h = top_chrome + fit as f32 * lh + pad_y;
            let top = self.y;

            self.cur_ops.push(PdfOp::FillRect {
                x,
                y: top,
                w: max_w,
                h: block_h,
                radius,
                color: self.theme.code.background,
            });
            if is_first && show_header {
                self.cur_ops.push(PdfOp::FillTopRoundedRect {
                    x,
                    y: top,
                    w: max_w,
                    h: header_h,
                    radius,
                    color: self.theme.code.header_bg,
                });
                if is_mac {
                    let dot_d = 6.2;
                    let dot_y = top + (header_h - dot_d) * 0.5;
                    for (di, col) in [
                        Color::hex(0xff5f56),
                        Color::hex(0xffbd2e),
                        Color::hex(0x27c93f),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        self.cur_ops.push(PdfOp::FillRect {
                            x: x + pad_x + di as f32 * 10.5,
                            y: dot_y,
                            w: dot_d,
                            h: dot_d,
                            radius: dot_d * 0.5,
                            color: col,
                        });
                    }
                }
                if !lang.is_empty() {
                    let (h_asc, _) = self.measurer.metrics(FontStyle::MonoBold, 7.6);
                    let lang_x = if is_mac { x + pad_x + 38.0 } else { x + pad_x };
                    self.cur_ops.push(PdfOp::Text {
                        x: lang_x,
                        baseline_y: top + (header_h - 7.6) * 0.5 + h_asc,
                        text: lang.to_ascii_uppercase(),
                        style: FontStyle::MonoBold,
                        font_size: 7.6,
                        color: self.theme.code.header_fg,
                    });
                }
                self.cur_ops.push(PdfOp::Line {
                    x0: x,
                    y0: top + header_h,
                    x1: x + max_w,
                    y1: top + header_h,
                    width: 0.5,
                    color: self.theme.code.border,
                    dashed: false,
                });
            }
            if show_ln {
                self.cur_ops.push(PdfOp::Line {
                    x0: x + pad_x + ln_gutter_w - 5.0,
                    y0: top + if is_first { header_h } else { 0.0 },
                    x1: x + pad_x + ln_gutter_w - 5.0,
                    y1: top + block_h,
                    width: 0.45,
                    color: self.theme.code.border,
                    dashed: false,
                });
            }
            self.cur_ops.push(PdfOp::StrokeRect {
                x,
                y: top,
                w: max_w,
                h: block_h,
                radius,
                width: 0.6,
                color: self.theme.code.border,
            });

            let mut cy = top + top_chrome;
            for (line_num, line) in visual_lines.by_ref().take(fit) {
                let baseline = cy + asc + (lh - CODE_FONT_SIZE) * 0.2;
                if show_ln && let Some(n) = line_num {
                    let n_str = format!("{n}");
                    let nw = self.measurer.measure_text(FontStyle::Mono, &n_str, 7.6);
                    self.cur_ops.push(PdfOp::Text {
                        x: x + pad_x + ln_gutter_w - 9.0 - nw,
                        baseline_y: baseline,
                        text: n_str,
                        style: FontStyle::Mono,
                        font_size: 7.6,
                        color: self.theme.code.line_number,
                    });
                }
                let mut cx = x + pad_x + ln_gutter_w;
                for (seg_text, seg_color, seg_w) in line {
                    if !seg_text.is_empty() {
                        self.cur_ops.push(PdfOp::Text {
                            x: cx,
                            baseline_y: baseline,
                            text: seg_text,
                            style: FontStyle::Mono,
                            font_size: CODE_FONT_SIZE,
                            color: seg_color,
                        });
                        cx += seg_w;
                    }
                }
                cy += lh;
            }

            self.y = top + block_h;
            idx += fit;
            if idx < total {
                self.next_page();
            }
        }
        self.y += 9.0;
    }

    fn layout_math_block(&mut self, raw: &str, x: f32, max_w: f32) {
        let lines: Vec<&str> = raw.lines().filter(|l| !l.trim().is_empty()).collect();
        if lines.is_empty() {
            return;
        }
        let main_size = 12.5;
        let frac_size = 10.0;
        let parsed: Vec<Vec<MathNode>> = lines.iter().map(|l| parse_display_math(l)).collect();
        let row_heights: Vec<f32> = parsed
            .iter()
            .map(|nodes| {
                if nodes.iter().any(|n| matches!(n, MathNode::Frac { .. })) {
                    38.0
                } else {
                    24.0
                }
            })
            .collect();
        let total_h: f32 = row_heights.iter().sum::<f32>() + 16.0;
        self.ensure_space(total_h);

        let top = self.y;
        self.cur_ops.push(PdfOp::FillRect {
            x,
            y: top,
            w: max_w,
            h: total_h,
            radius: 4.5,
            color: self.theme.ui.surface,
        });

        let ink = self.theme.ui.foreground;
        let mut cy = top + 8.0;

        for (nodes, rh) in parsed.iter().zip(row_heights) {
            let mut raw_total_w = 0.0f32;
            for node in nodes {
                match node {
                    MathNode::Text(s) => {
                        raw_total_w += self.measurer.measure_text(FontStyle::Math, s, main_size) + 2.0;
                    }
                    MathNode::Frac { num, den } => {
                        let nw = self.measurer.measure_text(FontStyle::Math, num, frac_size);
                        let dw = self.measurer.measure_text(FontStyle::Math, den, frac_size);
                        raw_total_w += nw.max(dw) + 12.0;
                    }
                }
            }
            let avail_w = (max_w - 20.0).max(40.0);
            let scale = if raw_total_w > avail_w {
                (avail_w / raw_total_w).clamp(0.35, 1.0)
            } else {
                1.0
            };
            let eff_main = main_size * scale;
            let eff_frac = frac_size * scale;
            let (main_asc, main_desc) = self.measurer.metrics(FontStyle::Math, eff_main);
            let (frac_asc, frac_desc) = self.measurer.metrics(FontStyle::Math, eff_frac);
            let total_w = raw_total_w * scale;

            let mid_y = cy + rh * 0.5;
            let main_baseline = mid_y + (main_asc - main_desc) * 0.5;
            let mut cx = x + ((max_w - total_w) * 0.5).max(10.0);

            for node in nodes {
                match node {
                    MathNode::Text(s) => {
                        self.cur_ops.push(PdfOp::Text {
                            x: cx,
                            baseline_y: main_baseline,
                            text: s.clone(),
                            style: FontStyle::Math,
                            font_size: eff_main,
                            color: ink,
                        });
                        cx += self.measurer.measure_text(FontStyle::Math, s, eff_main) + 2.0 * scale;
                    }
                    MathNode::Frac { num, den } => {
                        let nw = self.measurer.measure_text(FontStyle::Math, num, eff_frac);
                        let dw = self.measurer.measure_text(FontStyle::Math, den, eff_frac);
                        let bar_w = nw.max(dw) + 8.0 * scale;
                        let bar_x = cx + 2.0 * scale;
                        // Vector fraction bar
                        self.cur_ops.push(PdfOp::Line {
                            x0: bar_x,
                            y0: mid_y,
                            x1: bar_x + bar_w,
                            y1: mid_y,
                            width: 0.75,
                            color: ink,
                            dashed: false,
                        });
                        // Numerator
                        self.cur_ops.push(PdfOp::Text {
                            x: bar_x + (bar_w - nw) * 0.5,
                            baseline_y: mid_y - 3.0 * scale - frac_desc,
                            text: num.clone(),
                            style: FontStyle::Math,
                            font_size: eff_frac,
                            color: ink,
                        });
                        // Denominator
                        self.cur_ops.push(PdfOp::Text {
                            x: bar_x + (bar_w - dw) * 0.5,
                            baseline_y: mid_y + 3.0 * scale + frac_asc,
                            text: den.clone(),
                            style: FontStyle::Math,
                            font_size: eff_frac,
                            color: ink,
                        });
                        cx += bar_w + 4.0 * scale;
                    }
                }
            }
            cy += rh;
        }
        self.y = top + total_h + 10.0;
    }

    fn layout_mermaid(&mut self, source: &str, diagram: &MermaidDiagram, x: f32, max_w: f32) {
        let max_page_h = (self.max_y() - self.margin_top - 12.0).max(160.0);
        match diagram {
            MermaidDiagram::Flowchart { dir, nodes, edges } if !nodes.is_empty() => {
                let h = measure_mermaid_pdf_height(diagram, max_page_h);
                self.ensure_space(h + 10.0);
                let top = self.y;
                self.cur_ops.push(PdfOp::FillRect {
                    x,
                    y: top,
                    w: max_w,
                    h,
                    radius: 5.0,
                    color: self.theme.ui.surface,
                });
                self.cur_ops.push(PdfOp::StrokeRect {
                    x,
                    y: top,
                    w: max_w,
                    h,
                    radius: 5.0,
                    width: 0.6,
                    color: self.theme.ui.border,
                });
                emit_flowchart_ops(
                    &mut self.cur_ops,
                    self.measurer,
                    self.theme,
                    x,
                    top,
                    max_w,
                    h,
                    *dir,
                    nodes,
                    edges,
                );
                self.y = top + h + 10.0;
            }
            MermaidDiagram::Sequence {
                participants,
                messages,
            } if !participants.is_empty() => {
                let h = measure_mermaid_pdf_height(diagram, max_page_h);
                self.ensure_space(h + 10.0);
                let top = self.y;
                self.cur_ops.push(PdfOp::FillRect {
                    x,
                    y: top,
                    w: max_w,
                    h,
                    radius: 5.0,
                    color: self.theme.ui.surface,
                });
                self.cur_ops.push(PdfOp::StrokeRect {
                    x,
                    y: top,
                    w: max_w,
                    h,
                    radius: 5.0,
                    width: 0.6,
                    color: self.theme.ui.border,
                });
                emit_sequence_ops(
                    &mut self.cur_ops,
                    self.measurer,
                    self.theme,
                    x,
                    top,
                    max_w,
                    h,
                    participants,
                    messages,
                );
                self.y = top + h + 10.0;
            }
            _ => {
                self.layout_code_block("mermaid", source, x, max_w);
            }
        }
    }

    fn layout_blockquote(&mut self, inner: &[Block], indent: f32, max_w: f32, depth: usize) {
        let bar_x = self.margin_x + indent;
        let inner_indent = indent + 12.0;
        let inner_w = (max_w - 12.0).max(60.0);
        let start_page = self.current_page_idx();
        let start_y = self.y;

        self.layout_blocks(inner, inner_indent, inner_w, depth + 1);

        let end_page = self.current_page_idx();
        let has_content_on_end_page = end_page == start_page || self.y > self.margin_top + 0.5;
        let last_drawn_page = if has_content_on_end_page {
            end_page
        } else {
            end_page.saturating_sub(1)
        };
        let end_y = if last_drawn_page == start_page {
            (self.y - 4.0).max(start_y + 10.0)
        } else if has_content_on_end_page {
            (self.y - 4.0).max(self.margin_top + 10.0)
        } else {
            self.max_y()
        };

        // Draw continuous vertical quote bar across all pages spanned by the blockquote.
        let bar_color = self.theme.quote_bar;
        for p in start_page..=last_drawn_page {
            let y0 = if p == start_page {
                start_y
            } else {
                self.margin_top
            };
            let y1 = if p == last_drawn_page {
                end_y
            } else {
                self.max_y()
            };
            if y1 > y0 {
                let mut ops = Vec::new();
                if self.theme.quote_style == QuoteStyle::Tinted {
                    ops.push(PdfOp::FillRect {
                        x: bar_x,
                        y: y0,
                        w: max_w,
                        h: y1 - y0,
                        radius: 3.0,
                        color: self.theme.quote_bg,
                    });
                }
                ops.push(PdfOp::FillRect {
                    x: bar_x,
                    y: y0,
                    w: 2.4,
                    h: y1 - y0,
                    radius: 1.0,
                    color: bar_color,
                });
                self.prepend_page_bg_ops(p, ops);
            }
        }
        self.y += 4.0;
    }

    fn layout_callout(
        &mut self,
        kind: CalloutKind,
        title: &str,
        inner: &[Block],
        indent: f32,
        max_w: f32,
        depth: usize,
    ) {
        let accent = callout_accent_color(kind, self.theme.ui);
        let bg = blend_tint(self.theme.ui.background, accent, 0.08);
        let card_x = self.margin_x + indent;
        let pad_x = 12.0;
        let pad_y = 8.0;
        let title_h = 16.0;

        // Ensure title + first line stay together on the same page.
        self.ensure_space(pad_y * 2.0 + title_h + 18.0);
        let start_page = self.current_page_idx();
        let start_y = self.y;

        let (asc, _) = self.measurer.metrics(FontStyle::Bold, 9.8);
        self.y += pad_y;
        // Draw crisp cross-platform vector callout icon (zero font/tofu dependency).
        emit_callout_vector_icon(&mut self.cur_ops, kind, card_x + pad_x, self.y + 1.2, 9.5, accent);
        self.cur_ops.push(PdfOp::Text {
            x: card_x + pad_x + 14.5,
            baseline_y: self.y + asc + 1.0,
            text: title.to_owned(),
            style: FontStyle::Bold,
            font_size: 9.8,
            color: accent,
        });
        self.y += title_h + 2.0;

        let inner_w = (max_w - pad_x * 2.0).max(60.0);
        self.layout_blocks(inner, indent + pad_x, inner_w, depth + 1);
        let end_page = self.current_page_idx();
        let has_content_on_end_page = end_page == start_page || self.y > self.margin_top + 0.5;
        let last_drawn_page = if has_content_on_end_page {
            end_page
        } else {
            end_page.saturating_sub(1)
        };
        if has_content_on_end_page {
            self.y = if last_drawn_page == start_page {
                (self.y - 4.0).max(start_y + pad_y + title_h) + pad_y
            } else {
                (self.y - 4.0).max(self.margin_top + 10.0) + pad_y
            };
        }
        let end_y = if has_content_on_end_page {
            self.y
        } else {
            (self.max_y() + 2.0).min(self.page_h - 24.0)
        };

        // Paint callout background card + left accent bar behind content on each spanned page.
        for p in start_page..=last_drawn_page {
            let y0 = if p == start_page {
                start_y
            } else {
                (self.margin_top - 5.0).max(0.0)
            };
            let y1 = if p == last_drawn_page {
                end_y
            } else {
                (self.max_y() + 2.0).min(self.page_h - 24.0)
            };
            if y1 <= y0 {
                continue;
            }
            let bg_op = PdfOp::FillRect {
                x: card_x,
                y: y0,
                w: max_w,
                h: y1 - y0,
                radius: 4.5,
                color: bg,
            };
            let bar_op = PdfOp::FillRect {
                x: card_x,
                y: y0,
                w: 3.0,
                h: y1 - y0,
                radius: 1.5,
                color: accent,
            };
            self.prepend_page_bg_ops(p, vec![bg_op, bar_op]);
        }
        self.y += 8.0;
    }

    fn layout_list(
        &mut self,
        ordered: Option<u64>,
        items: &[crate::export::doc::ListItem],
        indent: f32,
        max_w: f32,
        depth: usize,
    ) {
        let marker_w = if let Some(start) = ordered {
            let max_num = start.saturating_add(items.len().saturating_sub(1) as u64);
            let sample = format!("{max_num}.");
            (self
                .measurer
                .measure_text(FontStyle::Regular, &sample, BASE_FONT_SIZE)
                + 6.0)
                .max(18.0)
        } else {
            18.0
        };
        // Cap cumulative nesting indent so deeply nested lists never overflow the right page margin,
        // while still honoring narrower parent widths (such as inside Callouts / BlockQuotes).
        let max_indent = (self.content_w() * 0.55).max(0.0);
        let effective_indent = indent.min(max_indent);
        let item_indent = (effective_indent + marker_w).min(max_indent + marker_w);
        let added_indent = (item_indent - effective_indent).max(0.0);
        let item_w = (max_w - added_indent)
            .min(self.content_w() - item_indent)
            .max(60.0);
        let (asc, _) = self.measurer.metrics(FontStyle::Regular, BASE_FONT_SIZE);
        let lh = self.line_height(BASE_FONT_SIZE);

        for (i, item) in items.iter().enumerate() {
            // Keep list marker paired with the first line of its content across page breaks:
            // match `layout_paragraph`'s 2-line orphan guard BEFORE committing the marker!
            if let Some(Block::Paragraph(first_runs)) = item.blocks.first() {
                let first_lines = self.wrap_inlines(
                    first_runs,
                    item_w,
                    BASE_FONT_SIZE,
                    false,
                    self.theme.ui.foreground,
                    lh,
                );
                let needed = if first_lines.len() >= 2 { lh * 2.0 } else { lh };
                self.ensure_space(needed);
            } else {
                self.ensure_space(lh);
            }
            let marker_x = self.margin_x + effective_indent + 2.0;
            let marker_y = self.y;

            if let Some(checked) = item.task {
                // Draw clean vector checkbox
                let box_s = 8.2;
                let box_y = marker_y + (self.line_height(BASE_FONT_SIZE) - box_s) * 0.42;
                if checked {
                    self.cur_ops.push(PdfOp::FillRect {
                        x: marker_x,
                        y: box_y,
                        w: box_s,
                        h: box_s,
                        radius: 1.8,
                        color: self.theme.ui.accent,
                    });
                    // Crisp white checkmark
                    let check = Color::hex(0xffffff);
                    self.cur_ops.push(PdfOp::Line {
                        x0: marker_x + 2.0,
                        y0: box_y + 4.3,
                        x1: marker_x + 3.5,
                        y1: box_y + 6.0,
                        width: 1.1,
                        color: check,
                        dashed: false,
                    });
                    self.cur_ops.push(PdfOp::Line {
                        x0: marker_x + 3.5,
                        y0: box_y + 6.0,
                        x1: marker_x + 6.4,
                        y1: box_y + 2.3,
                        width: 1.1,
                        color: check,
                        dashed: false,
                    });
                } else {
                    self.cur_ops.push(PdfOp::StrokeRect {
                        x: marker_x,
                        y: box_y,
                        w: box_s,
                        h: box_s,
                        radius: 1.8,
                        width: 0.8,
                        color: self.theme.ui.border_strong,
                    });
                }
            } else if let Some(start) = ordered {
                let label = format!("{}.", start + i as u64);
                self.cur_ops.push(PdfOp::Text {
                    x: marker_x,
                    baseline_y: marker_y + asc + (self.line_height(BASE_FONT_SIZE) - BASE_FONT_SIZE) * 0.25,
                    text: label,
                    style: FontStyle::Regular,
                    font_size: BASE_FONT_SIZE,
                    color: self.theme.ui.muted_foreground,
                });
            } else {
                // Bullet dot
                let r = if depth == 0 { 2.0 } else { 1.6 };
                let cy = marker_y + self.line_height(BASE_FONT_SIZE) * 0.46;
                let bx = marker_x + 3.5;
                if depth == 0 {
                    self.cur_ops.push(PdfOp::FillRect {
                        x: bx - r,
                        y: cy - r,
                        w: r * 2.0,
                        h: r * 2.0,
                        radius: r,
                        color: self.theme.ui.muted_foreground,
                    });
                } else {
                    self.cur_ops.push(PdfOp::StrokeRect {
                        x: bx - r,
                        y: cy - r,
                        w: r * 2.0,
                        h: r * 2.0,
                        radius: r,
                        width: 0.7,
                        color: self.theme.ui.muted_foreground,
                    });
                }
            }

            // Lay out item blocks with tighter inter-paragraph gap for list items.
            for (bi, blk) in item.blocks.iter().enumerate() {
                if let Block::Paragraph(runs) = blk {
                    let gap = if bi + 1 < item.blocks.len() { 4.0 } else { 3.5 };
                    self.layout_paragraph(runs, self.margin_x + item_indent, item_w, BASE_FONT_SIZE, self.theme.ui.foreground, gap);
                } else {
                    self.layout_blocks(std::slice::from_ref(blk), item_indent, item_w, depth + 1);
                }
            }
        }
        if depth == 0 {
            self.y += 5.0;
        }
    }

    fn layout_table(
        &mut self,
        alignments: &[TableAlign],
        header: &[Vec<InlineRun>],
        rows: &[Vec<Vec<InlineRun>>],
        x: f32,
        max_w: f32,
    ) {
        let col_count = header
            .len()
            .max(alignments.len())
            .max(rows.iter().map(Vec::len).max().unwrap_or(0));
        if col_count == 0 {
            return;
        }
        let pad_x = if col_count > 10 {
            3.0
        } else if col_count > 6 {
            5.0
        } else {
            7.0
        };
        let pad_y = 5.5;
        let lh = TABLE_FONT_SIZE * 1.42;

        // Compute proportional column widths from natural content widths so short columns stay compact
        // and long text columns get generous wrapping space.
        let mut natural = vec![36.0f32; col_count];
        for (c, cell) in header.iter().enumerate() {
            let plain = crate::export::doc::runs_plain_text(cell);
            let w = self.measurer.measure_text(FontStyle::Bold, &plain, TABLE_FONT_SIZE) + pad_x * 2.0 + 4.0;
            natural[c] = natural[c].max(w);
        }
        for row in rows {
            for (c, cell) in row.iter().enumerate().take(col_count) {
                let plain = crate::export::doc::runs_plain_text(cell);
                let w = self
                    .measurer
                    .measure_text(FontStyle::Regular, &plain, TABLE_FONT_SIZE)
                    .min(220.0)
                    + pad_x * 2.0
                    + 4.0;
                natural[c] = natural[c].max(w);
            }
        }
        let sum: f32 = natural.iter().sum::<f32>().max(1.0);
        let min_col = (max_w / col_count as f32).min(42.0);
        let mut col_widths: Vec<f32> = natural
            .iter()
            .map(|&n| (n / sum * max_w).max(min_col))
            .collect();
        let adj_sum: f32 = col_widths.iter().sum::<f32>().max(1.0);
        for w in &mut col_widths {
            *w = *w / adj_sum * max_w;
        }

        // Pre-wrap header cells once (reused automatically whenever table spans pages!).
        let header_wrapped = self.wrap_table_row(header, &col_widths, pad_x, true, lh);
        let header_h = row_height_from_cells(&header_wrapped, pad_y, lh);

        // Pre-wrap all body rows.
        let wrapped_rows: Vec<(Vec<Vec<WrappedLine>>, f32)> = rows
            .iter()
            .map(|r| {
                let cells = self.wrap_table_row(r, &col_widths, pad_x, false, lh);
                let h = row_height_from_cells(&cells, pad_y, lh);
                (cells, h)
            })
            .collect();

        // Ensure header + at least the first body row fit together.
        let first_body_h = wrapped_rows.first().map(|(_, h)| *h).unwrap_or(0.0);
        if self.y + header_h + first_body_h > self.max_y() && !self.at_page_top() {
            self.next_page();
        }
        let started_at_top = self.at_page_top();

        self.emit_table_row(
            &header_wrapped,
            header_h,
            &col_widths,
            alignments,
            x,
            pad_x,
            pad_y,
            true,
            false,
        );

        for (row_idx, (cells, rh)) in wrapped_rows.iter().enumerate() {
            // Avoid emitting an orphaned header on a fresh page when row 0 itself exceeds page height.
            let skip_break = row_idx == 0 && started_at_top;
            if !skip_break && self.y + *rh > self.max_y() && !self.at_page_top() {
                self.next_page();
                // Automatically repeat table header on the new page!
                self.emit_table_row(
                    &header_wrapped,
                    header_h,
                    &col_widths,
                    alignments,
                    x,
                    pad_x,
                    pad_y,
                    true,
                    false,
                );
            }
            self.emit_table_row(
                cells,
                *rh,
                &col_widths,
                alignments,
                x,
                pad_x,
                pad_y,
                false,
                row_idx % 2 == 1,
            );
        }

        self.y += 10.0;
    }

    fn wrap_table_row(
        &mut self,
        row: &[Vec<InlineRun>],
        col_widths: &[f32],
        pad_x: f32,
        is_header: bool,
        lh: f32,
    ) -> Vec<Vec<WrappedLine>> {
        let fg = if is_header {
            self.theme.heading
        } else {
            self.theme.ui.foreground
        };
        (0..col_widths.len())
            .map(|c| {
                let inner_w = (col_widths[c] - pad_x * 2.0)
                    .max(col_widths[c] * 0.5)
                    .max(8.0);
                if let Some(runs) = row.get(c) {
                    self.wrap_inlines(runs, inner_w, TABLE_FONT_SIZE, is_header, fg, lh)
                } else {
                    Vec::new()
                }
            })
            .collect()
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_table_row(
        &mut self,
        cells: &[Vec<WrappedLine>],
        row_h: f32,
        col_widths: &[f32],
        alignments: &[TableAlign],
        x: f32,
        pad_x: f32,
        pad_y: f32,
        is_header: bool,
        striped: bool,
    ) {
        let total_w: f32 = col_widths.iter().sum();
        let top = self.y;
        if is_header {
            self.cur_ops.push(PdfOp::FillRect {
                x,
                y: top,
                w: total_w,
                h: row_h,
                radius: 0.0,
                color: self.theme.table.header_bg,
            });
        } else if striped {
            self.cur_ops.push(PdfOp::FillRect {
                x,
                y: top,
                w: total_w,
                h: row_h,
                radius: 0.0,
                color: self.theme.table.stripe_bg,
            });
        }

        // Top border for header; bottom border for every row.
        if is_header {
            self.cur_ops.push(PdfOp::Line {
                x0: x,
                y0: top,
                x1: x + total_w,
                y1: top,
                width: 0.8,
                color: self.theme.table.header_border,
                dashed: false,
            });
        }
        self.cur_ops.push(PdfOp::Line {
            x0: x,
            y0: top + row_h,
            x1: x + total_w,
            y1: top + row_h,
            width: if is_header { 0.8 } else { 0.45 },
            color: if is_header {
                self.theme.table.header_border
            } else {
                self.theme.table.grid
            },
            dashed: false,
        });

        // Subtle vertical borders + cell text.
        let mut cx = x;
        for (c, &cw) in col_widths.iter().enumerate() {
            if c > 0 {
                self.cur_ops.push(PdfOp::Line {
                    x0: cx,
                    y0: top,
                    x1: cx,
                    y1: top + row_h,
                    width: 0.4,
                    color: self.theme.table.grid,
                    dashed: false,
                });
            }
            let align = alignments.get(c).copied().unwrap_or(TableAlign::Left);
            let inner_w = (cw - pad_x * 2.0).max(12.0);
            let mut cy = top + pad_y;
            if let Some(cell_lines) = cells.get(c) {
                for line in cell_lines {
                    self.emit_wrapped_line_at(line, cx + pad_x, cy, inner_w, align);
                    cy += line.height;
                }
            }
            cx += cw;
        }
        // Left & right outer borders
        self.cur_ops.push(PdfOp::Line {
            x0: x,
            y0: top,
            x1: x,
            y1: top + row_h,
            width: 0.5,
            color: self.theme.table.border,
            dashed: false,
        });
        self.cur_ops.push(PdfOp::Line {
            x0: x + total_w,
            y0: top,
            x1: x + total_w,
            y1: top + row_h,
            width: 0.5,
            color: self.theme.table.border,
            dashed: false,
        });

        self.y = top + row_h;
    }

    fn layout_figure(
        &mut self,
        src: &str,
        alt: &str,
        width_px: Option<f32>,
        x: f32,
        max_w: f32,
    ) {
        let Some(img) = self.images.load(src, self.current_file, self.workspace_dir) else {
            // Render a neat caption placeholder for remote/missing images instead of blank gaps.
            let label = if alt.is_empty() { src } else { alt };
            let text = format!("[Image: {label}]");
            let runs = vec![InlineRun::Text {
                text,
                style: InlineStyle {
                    italic: true,
                    ..InlineStyle::default()
                },
            }];
            self.layout_paragraph(&runs, x, max_w, 9.2, self.theme.ui.muted_foreground, 8.0);
            return;
        };

        let nat_w = (img.width_px as f32).max(1.0);
        let nat_h = (img.height_px as f32).max(1.0);
        let aspect = nat_h / nat_w;

        // Convert optional px hint to pt (0.75 pt/px), clamped to content width.
        let target_w = width_px
            .map(|px| (px * 0.75).min(max_w))
            .unwrap_or_else(|| (nat_w * 0.75).min(max_w));
        let max_img_h = (self.max_y() - self.margin_top - 36.0).max(100.0);
        let mut draw_w = target_w.max(24.0);
        let mut draw_h = draw_w * aspect;
        if draw_h > max_img_h {
            draw_h = max_img_h;
            draw_w = draw_h / aspect;
        }
        let caption_h = if alt.trim().is_empty() { 0.0 } else { 16.0 };
        self.ensure_space(draw_h + caption_h + 10.0);

        let img_x = x + (max_w - draw_w) * 0.5;
        let img_y = self.y + 2.0;
        self.cur_ops.push(PdfOp::Image {
            x: img_x,
            y: img_y,
            w: draw_w,
            h: draw_h,
            image: img.krilla.clone(),
        });
        self.cur_ops.push(PdfOp::StrokeRect {
            x: img_x,
            y: img_y,
            w: draw_w,
            h: draw_h,
            radius: 0.0,
            width: 0.45,
            color: self.theme.ui.border,
        });
        self.y = img_y + draw_h + 4.0;

        if !alt.trim().is_empty() {
            let cap = truncate_text(self.measurer, FontStyle::Italic, alt.trim(), CAPTION_FONT_SIZE, max_w);
            let cw = self.measurer.measure_text(FontStyle::Italic, &cap, CAPTION_FONT_SIZE);
            let (asc, _) = self.measurer.metrics(FontStyle::Italic, CAPTION_FONT_SIZE);
            self.cur_ops.push(PdfOp::Text {
                x: x + (max_w - cw) * 0.5,
                baseline_y: self.y + asc + 1.0,
                text: cap,
                style: FontStyle::Italic,
                font_size: CAPTION_FONT_SIZE,
                color: self.theme.ui.muted_foreground,
            });
            self.y += caption_h;
        }
        self.y += 8.0;
    }

    fn emit_wrapped_line(&mut self, line: &WrappedLine, x: f32, max_w: f32, align: TableAlign) {
        self.emit_wrapped_line_at(line, x, self.y, max_w, align);
    }

    fn emit_wrapped_line_at(
        &mut self,
        line: &WrappedLine,
        x: f32,
        y: f32,
        max_w: f32,
        align: TableAlign,
    ) {
        let align_dx = match align {
            TableAlign::Left => 0.0,
            TableAlign::Center => ((max_w - line.width) * 0.5).max(0.0),
            TableAlign::Right => (max_w - line.width).max(0.0),
        };
        let baseline_y = y + line.ascent + (line.height - line.ascent) * 0.22;

        for piece in &line.pieces {
            let px = x + align_dx + piece.x_offset;
            if let Some(hl) = piece.highlight {
                self.cur_ops.push(PdfOp::FillRect {
                    x: px - 1.0,
                    y: y + 1.0,
                    w: piece.width + 2.0,
                    h: (line.height - 2.0).max(piece.font_size),
                    radius: 2.0,
                    color: hl,
                });
            }
            if let Some(pill) = piece.bg_pill {
                self.cur_ops.push(PdfOp::FillRect {
                    x: px,
                    y: baseline_y - piece.font_size * 0.86,
                    w: piece.width,
                    h: piece.font_size * 1.18,
                    radius: 2.5,
                    color: pill,
                });
            }
            let text_x = if piece.bg_pill.is_some() { px + 3.0 } else { px };
            self.cur_ops.push(PdfOp::Text {
                x: text_x,
                baseline_y,
                text: piece.text.clone(),
                style: piece.style,
                font_size: piece.font_size,
                color: piece.color,
            });
            if piece.underline {
                self.cur_ops.push(PdfOp::Line {
                    x0: px,
                    y0: baseline_y + 1.4,
                    x1: px + piece.width,
                    y1: baseline_y + 1.4,
                    width: 0.55,
                    color: piece.color,
                    dashed: false,
                });
            }
            if piece.strike {
                let sy = baseline_y - piece.font_size * 0.30;
                self.cur_ops.push(PdfOp::Line {
                    x0: px,
                    y0: sy,
                    x1: px + piece.width,
                    y1: sy,
                    width: 0.65,
                    color: piece.color,
                    dashed: false,
                });
            }
            if let Some(target) = &piece.link {
                self.cur_links.push(PlannedLink {
                    x: px,
                    y,
                    w: piece.width,
                    h: line.height,
                    target: target.clone(),
                });
            }
        }
    }

    /// Wraps rich inline runs into lines with CJK Kinsoku punctuation rules (避头尾禁则).
    fn wrap_inlines(
        &mut self,
        runs: &[InlineRun],
        max_w: f32,
        font_size: f32,
        force_bold: bool,
        base_color: Color,
        line_h: f32,
    ) -> Vec<WrappedLine> {
        let mut atoms = Vec::new();
        for run in runs {
            match run {
                InlineRun::Text { text, style } => {
                    let font_style = FontStyle::from_flags(force_bold || style.bold, style.italic);
                    let color = if style.link.is_some() {
                        self.theme.link
                    } else {
                        base_color
                    };
                    let link = style.link.as_deref().map(parse_link_dest);
                    let highlight = style.highlight.then_some(self.theme.highlight_bg);
                    tokenize_text_into_atoms(
                        self.measurer,
                        text,
                        max_w,
                        font_style,
                        font_size,
                        color,
                        None,
                        highlight,
                        style.strike,
                        style.link.is_some(),
                        link,
                        &mut atoms,
                    );
                }
                InlineRun::Code { text, style } => {
                    let code_size = (font_size * 0.88).max(7.5);
                    let w = self.measurer.measure_text(FontStyle::Mono, text, code_size) + 6.0;
                    let link = style.link.as_deref().map(parse_link_dest);
                    let highlight = style.highlight.then_some(self.theme.highlight_bg);
                    let color = if style.link.is_some() {
                        self.theme.link
                    } else {
                        self.theme.inline_code_fg
                    };
                    if w > max_w && text.chars().count() > 1 {
                        // Split oversized inline code spans so narrow table cells never overflow.
                        let budget = (max_w - 6.0).max(code_size);
                        let mut start = 0usize;
                        let mut cw_acc = 0.0f32;
                        for (byte_idx, ch) in text.char_indices() {
                            let ch_w = self.measurer.char_width(FontStyle::Mono, ch, code_size);
                            if cw_acc + ch_w > budget && byte_idx > start {
                                atoms.push(InlineAtom::Piece {
                                    text: Cow::Borrowed(&text[start..byte_idx]),
                                    width: cw_acc + 6.0,
                                    style: FontStyle::Mono,
                                    font_size: code_size,
                                    color,
                                    bg_pill: Some(self.theme.inline_code_bg),
                                    highlight,
                                    strike: style.strike,
                                    underline: style.link.is_some(),
                                    link: link.clone(),
                                    is_space: false,
                                    no_break_before: false,
                                    no_break_after: false,
                                });
                                start = byte_idx;
                                cw_acc = 0.0;
                            }
                            cw_acc += ch_w;
                        }
                        if start < text.len() {
                            atoms.push(InlineAtom::Piece {
                                text: Cow::Borrowed(&text[start..]),
                                width: cw_acc + 6.0,
                                style: FontStyle::Mono,
                                font_size: code_size,
                                color,
                                bg_pill: Some(self.theme.inline_code_bg),
                                highlight,
                                strike: style.strike,
                                underline: style.link.is_some(),
                                link,
                                is_space: false,
                                no_break_before: false,
                                no_break_after: false,
                            });
                        }
                    } else {
                        atoms.push(InlineAtom::Piece {
                            text: Cow::Borrowed(text.as_str()),
                            width: w,
                            style: FontStyle::Mono,
                            font_size: code_size,
                            color,
                            bg_pill: Some(self.theme.inline_code_bg),
                            highlight,
                            strike: style.strike,
                            underline: style.link.is_some(),
                            link,
                            is_space: false,
                            no_break_before: false,
                            no_break_after: false,
                        });
                    }
                }
                InlineRun::Math { raw, style, .. } => {
                    let formatted = format_latex_inline(raw);
                    let w = self
                        .measurer
                        .measure_text(FontStyle::Math, &formatted, font_size);
                    let highlight = style.highlight.then_some(self.theme.highlight_bg);
                    atoms.push(InlineAtom::Piece {
                        text: Cow::Owned(formatted),
                        width: w,
                        style: FontStyle::Math,
                        font_size,
                        color: base_color,
                        bg_pill: None,
                        highlight,
                        strike: style.strike,
                        underline: false,
                        link: None,
                        is_space: false,
                        no_break_before: false,
                        no_break_after: false,
                    });
                }
                InlineRun::Image { alt, src, .. } => {
                    let label = if alt.is_empty() { src } else { alt };
                    let text = format!("[{label}]");
                    let w = self.measurer.measure_text(FontStyle::Italic, &text, font_size);
                    atoms.push(InlineAtom::Piece {
                        text: Cow::Owned(text),
                        width: w,
                        style: FontStyle::Italic,
                        font_size,
                        color: self.theme.ui.muted_foreground,
                        bg_pill: None,
                        highlight: None,
                        strike: false,
                        underline: false,
                        link: None,
                        is_space: false,
                        no_break_before: false,
                        no_break_after: false,
                    });
                }
                InlineRun::SoftBreak => {
                    let w = self.measurer.char_width(FontStyle::Regular, ' ', font_size);
                    atoms.push(InlineAtom::Piece {
                        text: Cow::Borrowed(" "),
                        width: w,
                        style: FontStyle::Regular,
                        font_size,
                        color: base_color,
                        bg_pill: None,
                        highlight: None,
                        strike: false,
                        underline: false,
                        link: None,
                        is_space: true,
                        no_break_before: false,
                        no_break_after: false,
                    });
                }
                InlineRun::HardBreak => {
                    atoms.push(InlineAtom::HardBreak);
                }
            }
        }

        let (base_asc, _) = self.measurer.metrics(
            if force_bold {
                FontStyle::Bold
            } else {
                FontStyle::Regular
            },
            font_size,
        );
        pack_atoms_into_lines(atoms, max_w, line_h, base_asc)
    }
}

fn parse_link_dest(url: &str) -> LinkDest {
    if let Some(anchor) = url.strip_prefix('#') {
        let decoded = crate::images::percent_decode(anchor);
        let mut dummy = HashMap::new();
        LinkDest::InternalAnchor(crate::export::doc::unique_heading_slug(&decoded, &mut dummy))
    } else {
        LinkDest::External(url.to_owned())
    }
}

enum InlineAtom<'s> {
    Piece {
        text: Cow<'s, str>,
        width: f32,
        style: FontStyle,
        font_size: f32,
        color: Color,
        bg_pill: Option<Color>,
        highlight: Option<Color>,
        strike: bool,
        underline: bool,
        link: Option<LinkDest>,
        is_space: bool,
        no_break_before: bool,
        no_break_after: bool,
    },
    HardBreak,
}

#[allow(clippy::too_many_arguments)]
fn tokenize_text_into_atoms<'s>(
    measurer: &mut FontMeasurer<'_>,
    text: &'s str,
    max_w: f32,
    style: FontStyle,
    font_size: f32,
    color: Color,
    bg_pill: Option<Color>,
    highlight: Option<Color>,
    strike: bool,
    underline: bool,
    link: Option<LinkDest>,
    out: &mut Vec<InlineAtom<'s>>,
) {
    let mut iter = text.char_indices().peekable();
    while let Some((byte_idx, ch)) = iter.next() {
        if ch == ' ' || ch == '\t' {
            let s = if ch == '\t' { "    " } else { " " };
            let w = measurer.measure_text(style, s, font_size);
            out.push(InlineAtom::Piece {
                text: Cow::Borrowed(s),
                width: w,
                style,
                font_size,
                color,
                bg_pill,
                highlight,
                strike,
                underline,
                link: link.clone(),
                is_space: true,
                no_break_before: false,
                no_break_after: false,
            });
            continue;
        }
        // CJK or punctuation becomes individual zero-allocation slices for crisp CJK Kinsoku.
        if is_cjk_or_breakable_char(ch) {
            let end = byte_idx + ch.len_utf8();
            let w = measurer.char_width(style, ch, font_size);
            out.push(InlineAtom::Piece {
                text: Cow::Borrowed(&text[byte_idx..end]),
                width: w,
                style,
                font_size,
                color,
                bg_pill,
                highlight,
                strike,
                underline,
                link: link.clone(),
                is_space: false,
                no_break_before: is_kinsoku_no_start(ch),
                no_break_after: is_kinsoku_no_end(ch),
            });
            continue;
        }
        // Group Latin/numeric word as a borrowed slice until whitespace, CJK, or breakable punctuation.
        let mut word_end = byte_idx + ch.len_utf8();
        let mut char_count = 1usize;
        let mut ends_no_break_after = is_kinsoku_no_end(ch);
        let starts_no_break_before = is_kinsoku_no_start(ch);
        while let Some(&(next_idx, next)) = iter.peek() {
            if next == ' ' || next == '\t' || is_cjk_or_breakable_char(next) {
                break;
            }
            word_end = next_idx + next.len_utf8();
            char_count += 1;
            ends_no_break_after = is_kinsoku_no_end(next);
            iter.next();
            if next == '-' || next == '/' {
                break;
            }
        }
        let word = &text[byte_idx..word_end];
        let w = measurer.measure_text(style, word, font_size);
        if w > max_w && char_count > 1 {
            // Split oversized unbroken tokens (e.g. long URLs inside narrow table cells) by character.
            for (rel_idx, sub_ch) in word.char_indices() {
                let cw = measurer.char_width(style, sub_ch, font_size);
                out.push(InlineAtom::Piece {
                    text: Cow::Borrowed(&word[rel_idx..rel_idx + sub_ch.len_utf8()]),
                    width: cw,
                    style,
                    font_size,
                    color,
                    bg_pill,
                    highlight,
                    strike,
                    underline,
                    link: link.clone(),
                    is_space: false,
                    no_break_before: false,
                    no_break_after: false,
                });
            }
        } else {
            out.push(InlineAtom::Piece {
                text: Cow::Borrowed(word),
                width: w,
                style,
                font_size,
                color,
                bg_pill,
                highlight,
                strike,
                underline,
                link: link.clone(),
                is_space: false,
                no_break_before: starts_no_break_before,
                no_break_after: ends_no_break_after,
            });
        }
    }
}

fn is_cjk_or_breakable_char(ch: char) -> bool {
    crate::export::fonts::is_wide_cjk(ch) || is_kinsoku_no_start(ch) || is_kinsoku_no_end(ch)
}

/// CJK fullwidth punctuation forbidden at the start of a wrapped line (避头点).
/// ASCII punctuation stays attached to Latin words/identifiers (`v0.13.0`, `foo.bar`) naturally.
fn is_kinsoku_no_start(ch: char) -> bool {
    matches!(
        ch,
        '，' | '。' | '、' | '；' | '：' | '！' | '？' | '）' | '》' | '】' | '」' | '』'
            | '”' | '’' | '…' | '—' | '·'
    )
}

/// CJK fullwidth opening brackets forbidden at the end of a wrapped line (避尾点).
fn is_kinsoku_no_end(ch: char) -> bool {
    matches!(ch, '（' | '《' | '【' | '「' | '『' | '“' | '‘')
}

struct PendingAtom<'s> {
    text: Cow<'s, str>,
    width: f32,
    style: FontStyle,
    font_size: f32,
    color: Color,
    bg_pill: Option<Color>,
    highlight: Option<Color>,
    strike: bool,
    underline: bool,
    link: Option<LinkDest>,
    is_space: bool,
    no_break_after: bool,
}

fn pack_atoms_into_lines<'s>(
    atoms: Vec<InlineAtom<'s>>,
    max_w: f32,
    line_h: f32,
    ascent: f32,
) -> Vec<WrappedLine> {
    let mut lines = Vec::new();
    let mut cur: Vec<PendingAtom<'s>> = Vec::new();
    let mut cur_w = 0.0f32;

    let flush_line = |cur: &mut Vec<PendingAtom<'s>>, cur_w: &mut f32, lines: &mut Vec<WrappedLine>| {
        while cur.last().is_some_and(|a| a.is_space) {
            if let Some(sp) = cur.pop() {
                *cur_w = (*cur_w - sp.width).max(0.0);
            }
        }
        // Merge adjacent text pieces sharing identical styling so `krilla` shapes complete runs!
        let mut pieces: Vec<LinePiece> = Vec::new();
        let mut x = 0.0f32;
        for atom in cur.drain(..) {
            if let Some(prev) = pieces.last_mut()
                && prev.style == atom.style
                && (prev.font_size - atom.font_size).abs() < 0.01
                && prev.color == atom.color
                && prev.bg_pill.is_none()
                && atom.bg_pill.is_none()
                && prev.highlight == atom.highlight
                && prev.strike == atom.strike
                && prev.underline == atom.underline
                && links_eq(&prev.link, &atom.link)
            {
                prev.text.push_str(&atom.text);
                prev.width += atom.width;
            } else {
                pieces.push(LinePiece {
                    x_offset: x,
                    width: atom.width,
                    text: atom.text.into_owned(),
                    style: atom.style,
                    font_size: atom.font_size,
                    color: atom.color,
                    bg_pill: atom.bg_pill,
                    highlight: atom.highlight,
                    strike: atom.strike,
                    underline: atom.underline,
                    link: atom.link,
                });
            }
            x += atom.width;
        }
        lines.push(WrappedLine {
            pieces,
            width: x,
            height: line_h,
            ascent,
        });
        *cur_w = 0.0;
    };

    for atom in atoms {
        match atom {
            InlineAtom::HardBreak => {
                flush_line(&mut cur, &mut cur_w, &mut lines);
            }
            InlineAtom::Piece {
                text,
                width,
                style,
                font_size,
                color,
                bg_pill,
                highlight,
                strike,
                underline,
                link,
                is_space,
                no_break_before,
                no_break_after,
            } => {
                if cur.is_empty() && is_space {
                    continue;
                }
                if !cur.is_empty() && !is_space && cur_w + width > max_w + 0.5 {
                    // Apply CJK Kinsoku rules:
                    // 1) If incoming atom cannot start a line (e.g. `。`), pull the previous atom onto next line.
                    // 2) If previous atom cannot end a line (e.g. `（`), pull it onto next line too.
                    let mut carried = Vec::new();
                    if no_break_before
                        && cur.len() > 1
                        && let Some(prev) = cur.pop()
                    {
                        cur_w = (cur_w - prev.width).max(0.0);
                        carried.push(prev);
                    }
                    while cur.len() > 1 && cur.last().is_some_and(|a| a.no_break_after) {
                        if let Some(prev) = cur.pop() {
                            cur_w = (cur_w - prev.width).max(0.0);
                            carried.push(prev);
                        }
                    }
                    carried.reverse();
                    flush_line(&mut cur, &mut cur_w, &mut lines);
                    for c in carried {
                        cur_w += c.width;
                        cur.push(c);
                    }
                }
                cur_w += width;
                cur.push(PendingAtom {
                    text,
                    width,
                    style,
                    font_size,
                    color,
                    bg_pill,
                    highlight,
                    strike,
                    underline,
                    link,
                    is_space,
                    no_break_after,
                });
            }
        }
    }

    if !cur.is_empty() {
        flush_line(&mut cur, &mut cur_w, &mut lines);
    }
    lines
}

fn links_eq(a: &Option<LinkDest>, b: &Option<LinkDest>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(LinkDest::External(x)), Some(LinkDest::External(y))) => x == y,
        (Some(LinkDest::InternalAnchor(x)), Some(LinkDest::InternalAnchor(y))) => x == y,
        _ => false,
    }
}

fn wrap_code_segments(
    measurer: &mut FontMeasurer<'_>,
    segments: &[(&str, Color)],
    max_w: f32,
    font_size: f32,
) -> Vec<Vec<(String, Color, f32)>> {
    let mut out: Vec<Vec<(String, Color, f32)>> = Vec::new();
    let mut cur_line: Vec<(String, Color, f32)> = Vec::new();
    let mut cur_w = 0.0f32;

    for (text, color) in segments {
        let mut buf = String::new();
        let mut buf_w = 0.0f32;
        for ch in text.chars() {
            let cw = measurer.char_width(FontStyle::Mono, ch, font_size);
            if cur_w + cw > max_w && (!cur_line.is_empty() || !buf.is_empty()) {
                if !buf.is_empty() {
                    cur_line.push((std::mem::take(&mut buf), *color, buf_w));
                    buf_w = 0.0;
                }
                out.push(std::mem::take(&mut cur_line));
                cur_w = 0.0;
            }
            buf.push(ch);
            buf_w += cw;
            cur_w += cw;
        }
        if !buf.is_empty() {
            cur_line.push((buf, *color, buf_w));
        }
    }
    out.push(cur_line);
    out
}

fn row_height_from_cells(cells: &[Vec<WrappedLine>], pad_y: f32, lh: f32) -> f32 {
    let max_lines = cells.iter().map(Vec::len).max().unwrap_or(1).max(1);
    max_lines as f32 * lh + pad_y * 2.0
}

/// Draws a crisp cross-platform vector callout icon (circle-i, sparkle, diamond, triangle-!, circle-x)
/// so Callout headers never depend on OS dingbat fonts or render tofu boxes.
fn emit_callout_vector_icon(
    ops: &mut Vec<PdfOp>,
    kind: CalloutKind,
    x: f32,
    y: f32,
    size: f32,
    color: Color,
) {
    let cx = x + size * 0.5;
    let cy = y + size * 0.5;
    let r = size * 0.46;
    match kind {
        CalloutKind::Note => {
            ops.push(PdfOp::StrokeRect {
                x: cx - r,
                y: cy - r,
                w: r * 2.0,
                h: r * 2.0,
                radius: r,
                width: 0.9,
                color,
            });
            ops.push(PdfOp::FillRect {
                x: cx - 0.65,
                y: cy - r * 0.55,
                w: 1.3,
                h: 1.3,
                radius: 0.65,
                color,
            });
            ops.push(PdfOp::Line {
                x0: cx,
                y0: cy - 0.5,
                x1: cx,
                y1: cy + r * 0.58,
                width: 1.05,
                color,
                dashed: false,
            });
        }
        CalloutKind::Tip => {
            // Crisp 4-point star / sparkle
            let inner = r * 0.34;
            ops.push(PdfOp::Polygon {
                points: vec![
                    (cx, cy - r),
                    (cx + inner, cy - inner),
                    (cx + r, cy),
                    (cx + inner, cy + inner),
                    (cx, cy + r),
                    (cx - inner, cy + inner),
                    (cx - r, cy),
                    (cx - inner, cy - inner),
                ],
                fill: Some(color),
                stroke: None,
            });
        }
        CalloutKind::Important => {
            // Rotated diamond
            ops.push(PdfOp::Polygon {
                points: vec![(cx, cy - r), (cx + r, cy), (cx, cy + r), (cx - r, cy)],
                fill: None,
                stroke: Some((1.0, color)),
            });
            ops.push(PdfOp::FillRect {
                x: cx - 1.3,
                y: cy - 1.3,
                w: 2.6,
                h: 2.6,
                radius: 1.3,
                color,
            });
        }
        CalloutKind::Warning => {
            // Warning triangle + exclamation
            ops.push(PdfOp::Polygon {
                points: vec![(cx, cy - r), (cx + r, cy + r * 0.85), (cx - r, cy + r * 0.85)],
                fill: None,
                stroke: Some((0.95, color)),
            });
            ops.push(PdfOp::Line {
                x0: cx,
                y0: cy - r * 0.25,
                x1: cx,
                y1: cy + r * 0.32,
                width: 1.0,
                color,
                dashed: false,
            });
            ops.push(PdfOp::FillRect {
                x: cx - 0.6,
                y: cy + r * 0.48,
                w: 1.2,
                h: 1.2,
                radius: 0.6,
                color,
            });
        }
        CalloutKind::Caution => {
            // Circle with cross
            ops.push(PdfOp::StrokeRect {
                x: cx - r,
                y: cy - r,
                w: r * 2.0,
                h: r * 2.0,
                radius: r,
                width: 0.9,
                color,
            });
            let d = r * 0.42;
            ops.push(PdfOp::Line {
                x0: cx - d,
                y0: cy - d,
                x1: cx + d,
                y1: cy + d,
                width: 1.0,
                color,
                dashed: false,
            });
            ops.push(PdfOp::Line {
                x0: cx + d,
                y0: cy - d,
                x1: cx - d,
                y1: cy + d,
                width: 1.0,
                color,
                dashed: false,
            });
        }
    }
}

fn blend_tint(bg: Color, accent: Color, t: f32) -> Color {
    let mix = |a: f32, b: f32| a * (1.0 - t) + b * t;
    Color {
        r: mix(bg.r, accent.r),
        g: mix(bg.g, accent.g),
        b: mix(bg.b, accent.b),
        a: 1.0,
    }
}

fn measure_mermaid_pdf_height(diagram: &MermaidDiagram, max_page_h: f32) -> f32 {
    let cap = max_page_h.min(540.0);
    match diagram {
        MermaidDiagram::Flowchart { dir, nodes, edges } => {
            let layers = compute_flow_layers(nodes.len(), edges);
            let max_layer = layers.iter().copied().max().unwrap_or(0) + 1;
            let mut per_layer = vec![0usize; max_layer];
            for &l in &layers {
                per_layer[l] += 1;
            }
            let max_in_layer = per_layer.into_iter().max().unwrap_or(1);
            match dir {
                FlowDir::TopDown => (max_layer as f32 * 58.0 + 28.0).clamp(90.0, cap),
                FlowDir::LeftRight => (max_in_layer as f32 * 50.0 + 36.0).clamp(96.0, cap.min(420.0)),
            }
        }
        MermaidDiagram::Sequence { messages, .. } => {
            (72.0 + messages.len() as f32 * 32.0).clamp(96.0, cap)
        }
        MermaidDiagram::Unsupported(_) => 48.0,
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_flowchart_ops(
    ops: &mut Vec<PdfOp>,
    measurer: &mut FontMeasurer<'_>,
    theme: ThemeSpec,
    rx: f32,
    ry: f32,
    rw: f32,
    rh: f32,
    dir: FlowDir,
    nodes: &[FlowNode],
    edges: &[FlowEdge],
) {
    let font_size = 9.0;
    let (asc, desc) = measurer.metrics(FontStyle::Regular, font_size);
    let layers = compute_flow_layers(nodes.len(), edges);
    let num_layers = layers.iter().copied().max().unwrap_or(0) + 1;
    let mut groups: Vec<Vec<usize>> = vec![Vec::new(); num_layers];
    for (idx, &l) in layers.iter().enumerate() {
        groups[l].push(idx);
    }

    let mut rects = vec![(0.0f32, 0.0f32, 0.0f32, 0.0f32); nodes.len()];
    let pad = 14.0;
    let inner_w = (rw - pad * 2.0).max(40.0);
    let inner_h = (rh - pad * 2.0).max(40.0);

    match dir {
        FlowDir::TopDown => {
            let row_h = (inner_h / num_layers as f32).min(64.0);
            let total_h = row_h * num_layers as f32;
            let start_y = ry + pad + (inner_h - total_h) * 0.5;
            for (li, group) in groups.iter().enumerate() {
                let count = group.len().max(1);
                let slot_w = inner_w / count as f32;
                let cy = start_y + row_h * (li as f32 + 0.5);
                let max_nw = (slot_w - 8.0).max(20.0);
                let max_nh = (row_h - 8.0).max(16.0);
                for (gi, &ni) in group.iter().enumerate() {
                    let tw = measurer.measure_text(FontStyle::Regular, &nodes[ni].label, font_size);
                    let (raw_w, min_w, nh) = if nodes[ni].shape == NodeShape::Diamond {
                        (tw * 1.45 + 24.0, 68.0, 38.0_f32.min(max_nh))
                    } else {
                        (tw + 20.0, 58.0, 26.0_f32.min(max_nh))
                    };
                    let nw = raw_w.min(max_nw).max(max_nw.min(min_w));
                    let cx = rx + pad + slot_w * (gi as f32 + 0.5);
                    rects[ni] = (cx - nw * 0.5, cy - nh * 0.5, nw, nh);
                }
            }
        }
        FlowDir::LeftRight => {
            let col_w = (inner_w / num_layers as f32).min(170.0);
            let total_w = col_w * num_layers as f32;
            let start_x = rx + pad + (inner_w - total_w) * 0.5;
            let max_nw = (col_w - 14.0).max(20.0);
            for (li, group) in groups.iter().enumerate() {
                let count = group.len().max(1);
                let slot_h = inner_h / count as f32;
                let cx = start_x + col_w * (li as f32 + 0.5);
                let max_nh = (slot_h - 8.0).max(16.0);
                for (gi, &ni) in group.iter().enumerate() {
                    let tw = measurer.measure_text(FontStyle::Regular, &nodes[ni].label, font_size);
                    let (raw_w, min_w, nh) = if nodes[ni].shape == NodeShape::Diamond {
                        (tw * 1.45 + 24.0, 68.0, 38.0_f32.min(max_nh))
                    } else {
                        (tw + 18.0, 54.0, 26.0_f32.min(max_nh))
                    };
                    let nw = raw_w.min(max_nw).max(max_nw.min(min_w));
                    let cy = ry + pad + slot_h * (gi as f32 + 0.5);
                    rects[ni] = (cx - nw * 0.5, cy - nh * 0.5, nw, nh);
                }
            }
        }
    }

    let edge_color = theme.ui.muted_foreground;
    for e in edges {
        let (Some(&a), Some(&b)) = (rects.get(e.from), rects.get(e.to)) else {
            continue;
        };
        let (p0, p1) = match dir {
            FlowDir::TopDown => {
                if b.1 + b.3 < a.1 {
                    ((a.0 + a.2 * 0.5, a.1), (b.0 + b.2 * 0.5, b.1 + b.3))
                } else {
                    ((a.0 + a.2 * 0.5, a.1 + a.3), (b.0 + b.2 * 0.5, b.1))
                }
            }
            FlowDir::LeftRight => {
                if b.0 + b.2 < a.0 {
                    ((a.0, a.1 + a.3 * 0.5), (b.0 + b.2, b.1 + b.3 * 0.5))
                } else {
                    ((a.0 + a.2, a.1 + a.3 * 0.5), (b.0, b.1 + b.3 * 0.5))
                }
            }
        };
        emit_arrow(ops, p0, p1, edge_color, e.dashed);
        if let Some(lbl) = &e.label {
            let lsize = 7.8;
            let (lasc, ldesc) = measurer.metrics(FontStyle::Regular, lsize);
            let lw = measurer.measure_text(FontStyle::Regular, lbl, lsize);
            let mx = (p0.0 + p1.0) * 0.5;
            let my = (p0.1 + p1.1) * 0.5;
            let pill_h = 13.0;
            ops.push(PdfOp::FillRect {
                x: mx - lw * 0.5 - 4.0,
                y: my - pill_h * 0.5,
                w: lw + 8.0,
                h: pill_h,
                radius: 3.0,
                color: theme.ui.background,
            });
            ops.push(PdfOp::Text {
                x: mx - lw * 0.5,
                baseline_y: my + (lasc - ldesc) * 0.5,
                text: lbl.clone(),
                style: FontStyle::Regular,
                font_size: lsize,
                color: theme.ui.muted_foreground,
            });
        }
    }

    let node_bg = theme.ui.background;
    let node_border = theme.ui.accent;
    for (ni, node) in nodes.iter().enumerate() {
        let (nx, ny, nw, nh) = rects[ni];
        match node.shape {
            NodeShape::Diamond => {
                let cx = nx + nw * 0.5;
                let cy = ny + nh * 0.5;
                ops.push(PdfOp::Polygon {
                    points: vec![(cx, ny), (nx + nw, cy), (cx, ny + nh), (nx, cy)],
                    fill: Some(node_bg),
                    stroke: Some((1.0, node_border)),
                });
            }
            NodeShape::Circle => {
                let rad = (nh * 0.5).max(12.0);
                ops.push(PdfOp::FillRect {
                    x: nx,
                    y: ny,
                    w: nw,
                    h: nh,
                    radius: rad,
                    color: node_bg,
                });
                ops.push(PdfOp::StrokeRect {
                    x: nx,
                    y: ny,
                    w: nw,
                    h: nh,
                    radius: rad,
                    width: 1.0,
                    color: node_border,
                });
            }
            NodeShape::Rounded => {
                ops.push(PdfOp::FillRect {
                    x: nx,
                    y: ny,
                    w: nw,
                    h: nh,
                    radius: 6.0,
                    color: node_bg,
                });
                ops.push(PdfOp::StrokeRect {
                    x: nx,
                    y: ny,
                    w: nw,
                    h: nh,
                    radius: 6.0,
                    width: 1.0,
                    color: node_border,
                });
            }
            NodeShape::Rect => {
                ops.push(PdfOp::FillRect {
                    x: nx,
                    y: ny,
                    w: nw,
                    h: nh,
                    radius: 2.5,
                    color: node_bg,
                });
                ops.push(PdfOp::StrokeRect {
                    x: nx,
                    y: ny,
                    w: nw,
                    h: nh,
                    radius: 2.5,
                    width: 1.0,
                    color: node_border,
                });
            }
        }
        let max_label_w = if node.shape == NodeShape::Diamond {
            (nw * 0.68).max(12.0)
        } else {
            (nw - 8.0).max(12.0)
        };
        let lbl = truncate_text(measurer, FontStyle::Regular, &node.label, font_size, max_label_w);
        let tw = measurer.measure_text(FontStyle::Regular, &lbl, font_size);
        ops.push(PdfOp::Text {
            x: nx + (nw - tw) * 0.5,
            baseline_y: ny + (nh + asc - desc) * 0.5,
            text: lbl,
            style: FontStyle::Regular,
            font_size,
            color: theme.ui.foreground,
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_sequence_ops(
    ops: &mut Vec<PdfOp>,
    measurer: &mut FontMeasurer<'_>,
    theme: ThemeSpec,
    rx: f32,
    ry: f32,
    rw: f32,
    rh: f32,
    participants: &[String],
    messages: &[SeqMessage],
) {
    let font_size = 9.0;
    let (asc, desc) = measurer.metrics(FontStyle::Bold, font_size);

    let pad_x = 16.0;
    let count = participants.len();
    let slot_w = (rw - pad_x * 2.0) / count as f32;
    let header_y = ry + 10.0;
    let header_h = 24.0;
    let max_bw = (slot_w - 8.0).max(24.0);
    let mut xs = Vec::with_capacity(count);

    for (i, name) in participants.iter().enumerate() {
        let cx = rx + pad_x + slot_w * (i as f32 + 0.5);
        xs.push(cx);
        let tw = measurer.measure_text(FontStyle::Bold, name, font_size);
        let bw = (tw + 16.0).min(max_bw).max(max_bw.min(52.0));
        let bx = cx - bw * 0.5;
        ops.push(PdfOp::FillRect {
            x: bx,
            y: header_y,
            w: bw,
            h: header_h,
            radius: 4.5,
            color: theme.ui.background,
        });
        ops.push(PdfOp::StrokeRect {
            x: bx,
            y: header_y,
            w: bw,
            h: header_h,
            radius: 4.5,
            width: 0.9,
            color: theme.ui.accent,
        });
        let lbl = truncate_text(measurer, FontStyle::Bold, name, font_size, bw - 6.0);
        let lw = measurer.measure_text(FontStyle::Bold, &lbl, font_size);
        ops.push(PdfOp::Text {
            x: bx + (bw - lw) * 0.5,
            baseline_y: header_y + (header_h + asc - desc) * 0.5,
            text: lbl,
            style: FontStyle::Bold,
            font_size,
            color: theme.ui.foreground,
        });

        ops.push(PdfOp::Line {
            x0: cx,
            y0: header_y + header_h + 2.0,
            x1: cx,
            y1: (ry + rh - 10.0).max(header_y + header_h + 12.0),
            width: 0.7,
            color: theme.ui.border_strong,
            dashed: true,
        });
    }

    // Fit all messages strictly within the card bounds `[ry, ry + rh]`.
    let body_top = header_y + header_h + 8.0;
    let body_h = (ry + rh - 12.0 - body_top).max(16.0);
    let msg_count = messages.len().max(1) as f32;
    let msg_step = (body_h / msg_count).min(32.0);
    let msg_size = (msg_step * 0.42).clamp(5.5, 8.4);
    let (_, mdesc) = measurer.metrics(FontStyle::Regular, msg_size);

    for (mi, msg) in messages.iter().enumerate() {
        let (Some(&x0), Some(&x1)) = (xs.get(msg.from), xs.get(msg.to)) else {
            continue;
        };
        let y = body_top + msg_step * (mi as f32 + 0.65);
        if (x0 - x1).abs() < 1.0 {
            continue;
        }
        emit_arrow(ops, (x0, y), (x1, y), theme.ui.accent, msg.dashed);
        if !msg.label.is_empty() {
            let max_lbl_w = ((x1 - x0).abs() - 10.0).max(24.0);
            let lbl = truncate_text(measurer, FontStyle::Regular, &msg.label, msg_size, max_lbl_w);
            let lw = measurer.measure_text(FontStyle::Regular, &lbl, msg_size);
            ops.push(PdfOp::Text {
                x: (x0 + x1) * 0.5 - lw * 0.5,
                baseline_y: y - 3.5 - mdesc,
                text: lbl,
                style: FontStyle::Regular,
                font_size: msg_size,
                color: theme.ui.foreground,
            });
        }
    }
}

fn emit_arrow(ops: &mut Vec<PdfOp>, from: (f32, f32), to: (f32, f32), color: Color, dashed: bool) {
    ops.push(PdfOp::Line {
        x0: from.0,
        y0: from.1,
        x1: to.0,
        y1: to.1,
        width: 1.0,
        color,
        dashed,
    });
    let dx = to.0 - from.0;
    let dy = to.1 - from.1;
    let len = (dx * dx + dy * dy).sqrt();
    if len > 2.0 {
        let ux = dx / len;
        let uy = dy / len;
        let size = 5.0;
        let left = (
            to.0 - ux * size - uy * (size * 0.5),
            to.1 - uy * size + ux * (size * 0.5),
        );
        let right = (
            to.0 - ux * size + uy * (size * 0.5),
            to.1 - uy * size - ux * (size * 0.5),
        );
        ops.push(PdfOp::Polygon {
            points: vec![to, left, right],
            fill: Some(color),
            stroke: None,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::doc::parse_export_doc;
    use crate::export::fonts::{FontMeasurer, PdfFontSet};
    use crate::theme::BuiltinTheme;

    fn plan_for(md: &str, opts: &ExportOptions) -> PdfPlan {
        let doc = parse_export_doc("Test", md);
        let fonts = PdfFontSet::global().expect("system fonts");
        let mut measurer = FontMeasurer::new(&fonts);
        layout_document(&doc, opts, &mut measurer, None, None)
    }

    #[test]
    fn mermaid_diagrams_stay_strictly_within_page_and_card_bounds() {
        let mut md = String::from("```mermaid\nsequenceDiagram\n");
        for i in 0..20 {
            let from = format!("Svc{}", i % 5);
            let to = format!("Svc{}", (i + 1) % 5);
            md.push_str(&format!("  {from}->>{to}: message payload number {i}\n"));
        }
        md.push_str("```\n\n```mermaid\nflowchart LR\n");
        for i in 0..9 {
            md.push_str(&format!("  N{i}[Step {i}] --> N{}[Step {}]\n", i + 1, i + 1));
        }
        md.push_str("```\n\n```mermaid\nflowchart TD\n");
        for i in 0..12 {
            md.push_str(&format!("  T{i}[Stage {i}] --> T{}[Stage {}]\n", i + 1, i + 1));
        }
        md.push_str("```\n");

        let opts = ExportOptions::default();
        let plan = plan_for(&md, &opts);
        let min_x = plan.margin_x - 1.0;
        let max_x = plan.page_w - plan.margin_x + 1.0;
        let min_y = plan.margin_top - 1.0;
        let max_y = plan.page_h - plan.margin_bottom + 1.0;

        for (pi, page) in plan.pages.iter().enumerate() {
            for op in &page.ops {
                match op {
                    PdfOp::FillRect { x, y, w, h, .. } | PdfOp::StrokeRect { x, y, w, h, .. } => {
                        assert!(
                            *x >= min_x && *x + *w <= max_x,
                            "page {pi}: rect x={x}..{} outside [{min_x}, {max_x}]",
                            *x + *w
                        );
                        assert!(
                            *y >= min_y && *y + *h <= max_y,
                            "page {pi}: rect y={y}..{} outside [{min_y}, {max_y}]",
                            *y + *h
                        );
                    }
                    PdfOp::Line { x0, y0, x1, y1, .. } => {
                        assert!(
                            *x0 >= min_x && *x0 <= max_x && *x1 >= min_x && *x1 <= max_x,
                            "page {pi}: line x={x0}..{x1} outside [{min_x}, {max_x}]"
                        );
                        assert!(
                            *y0 >= min_y && *y0 <= max_y && *y1 >= min_y && *y1 <= max_y,
                            "page {pi}: line y={y0}..{y1} outside [{min_y}, {max_y}]"
                        );
                    }
                    _ => {}
                }
            }
        }
    }

    #[test]
    fn frontmatter_long_keys_never_overlap_values() {
        let md = "---\nlast_modified_timestamp_utc: 2026-12-28T20:00:00Z\nauthor: Vellir\n---\n\n正文\n";
        let opts = ExportOptions {
            include_frontmatter: true,
            ..ExportOptions::default()
        };
        let fonts = PdfFontSet::global().expect("system fonts");
        let mut measurer = FontMeasurer::new(&fonts);
        let doc = parse_export_doc("FM", md);
        let plan = layout_document(&doc, &opts, &mut measurer, None, None);

        let texts: Vec<(f32, f32, &str, FontStyle, f32)> = plan.pages[0]
            .ops
            .iter()
            .filter_map(|op| match op {
                PdfOp::Text {
                    x,
                    baseline_y,
                    text,
                    style,
                    font_size,
                    ..
                } => Some((*x, *baseline_y, text.as_str(), *style, *font_size)),
                _ => None,
            })
            .collect();
        // First two text ops are the first frontmatter row's key and value on the same baseline.
        let (kx, ky, kt, ks, ksz) = texts[0];
        let (vx, vy, _, _, _) = texts[1];
        assert!((ky - vy).abs() < 0.5);
        let kw = measurer.measure_text(ks, kt, ksz);
        assert!(
            kx + kw + 4.0 <= vx,
            "frontmatter key '{kt}' end ({}) overlaps value x ({vx})",
            kx + kw
        );
    }

    #[test]
    fn callout_bg_uses_bg_layer_and_percent_encoded_anchor_resolves() {
        let md = "# 第一章\n\n> [!NOTE] 提示\n> 内容\n\n[跳回](#%E7%AC%AC%E4%B8%80%E7%AB%A0)\n";
        let opts = ExportOptions {
            theme_spec: BuiltinTheme::Vue.spec(),
            ..ExportOptions::default()
        };
        let plan = plan_for(md, &opts);
        assert!(
            plan.pages[0].bg_ops.len() >= 2,
            "callout background and accent bar should be in bg_ops"
        );
        let has_internal_link = plan.pages[0].links.iter().any(|l| {
            matches!(&l.target, LinkDest::InternalAnchor(slug) if plan.anchors.contains_key(slug))
        });
        assert!(has_internal_link, "percent-encoded CJK anchor should resolve to heading anchor");
    }

    /// 验证跨页引用按主题绘制底色，正式纸张仅保留竖线。
    #[test]
    fn quote_background_follows_theme_across_pages() {
        let opts = ExportOptions {
            theme_spec: BuiltinTheme::Vue.spec(),
            ..ExportOptions::default()
        };
        let plan = plan_for(&"> 引用\n>\n".repeat(80), &opts);
        assert!(plan.pages.len() > 1);
        for page in &plan.pages {
            assert!(matches!(page.bg_ops.as_slice(), [
                PdfOp::FillRect { color: bg, .. },
                PdfOp::FillRect { color: bar, .. }
            ] if *bg == opts.theme_spec.quote_bg && *bar == opts.theme_spec.quote_bar));
        }
        let formal = plan_for("> 引用\n", &ExportOptions::default());
        assert_eq!(formal.pages[0].bg_ops.len(), 1);
    }

    /// 验证代码块分页时每个逻辑行只输出一次，且制表符照常展开。
    #[test]
    fn numbered_code_preserves_lines_across_pages() {
        let md = format!("```rust\n{}```\n", "\tlet x = 1;\n".repeat(100));
        let opts = ExportOptions {
            code_line_numbers: true,
            ..ExportOptions::default()
        };
        let plan = plan_for(&md, &opts);
        assert!(plan.pages.len() > 1);
        let mut text = String::new();
        let mut expected = String::new();
        for page in &plan.pages {
            for op in &page.ops {
                if let PdfOp::Text { text: segment, style: FontStyle::Mono, .. } = op {
                    text.push_str(segment);
                }
            }
        }
        for n in 1..=100 {
            expected.push_str(&format!("{n}    let x = 1;"));
        }
        assert_eq!(text, expected);
    }
}
