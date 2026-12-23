use std::collections::HashMap;
use std::ops::Range;

use cpui::{Font, FontSystem, Rect, TextDirection};

use crate::markdown::{
    LineKind, TableAlign, TableRowKind, classify_document, line_prefix_bytes, parse_inline_spans,
};

use super::inline::{
    aligned_cell_x, build_row_runs, collect_special_blocks, compute_table_column_widths,
    measure_multiline_math_height, table_cell_pad_x, wrap_line,
};
use super::{
    BODY_FONT_SIZE, BOTTOM_PADDING, CODE_FONT_SIZE, DisplayMathVisual, EditorMode, EditorView,
    HORIZONTAL_MARGIN, IMAGE_MAX_HEIGHT, IMAGE_PLACEHOLDER_H, IMAGE_SOURCE_BAR_H, ImageDisplay,
    LayoutCache, MATH_SOURCE_BAR_H, MERMAID_HEADER_H, MermaidVisual, SOURCE_FONT_SIZE,
    SOURCE_GUTTER_WIDTH, TABLE_FONT_SIZE, TABLE_ROW_HEIGHT, TABLE_TOP_GAP, TOP_PADDING, VisualRow,
};
use crate::math::measure_display_math;
use crate::mermaid::measure_mermaid_height;

impl EditorView {
    pub(super) fn ensure_layout(&mut self, fonts: &FontSystem, scale_factor: f32) {
        let viewport_w = self.viewport_size.0.max(260.0);
        let scale = scale_factor.max(1.0);
        let font_rev = fonts.revision();
        let (caret_line, _) = self.buffer.byte_to_line_col(self.buffer.caret());

        let desired_special = if self.mode == EditorMode::LivePreview
            && self.layout.doc_id == self.buffer.doc_id()
            && self.layout.doc_version == self.buffer.version()
        {
            self.layout
                .special_blocks
                .iter()
                .find(|b| caret_line >= b.open_line && caret_line <= b.close_line)
                .map(|b| b.open_line)
        } else {
            None
        };

        // Layout NEVER jumps when clicking headings, paragraphs, lists, quotes, tables, callouts,
        // or frontmatter! Only entering/leaving a multi-line Mermaid or `$$` block toggles its
        // live-editable source drawer below the rendered card.
        let up_to_date = self.layout.doc_id == self.buffer.doc_id()
            && self.layout.doc_version == self.buffer.version()
            && self.layout.mode == self.mode
            && (self.layout.viewport_w - viewport_w).abs() < 0.5
            && (self.layout.scale_factor - scale).abs() < 0.01
            && (self.layout.font_scale - self.font_scale).abs() < 0.005
            && self.layout.column_width == self.typography.column_width
            && self.layout.line_spacing == self.typography.line_spacing
            && self.layout.font_rev == font_rev
            && self.layout.active_special_block == desired_special;

        if up_to_date {
            return;
        }

        let full_text = self.buffer.text();
        let (line_kinds, tables) = classify_document(&full_text);
        let special_blocks = collect_special_blocks(&line_kinds);
        let active_special_block = if self.mode == EditorMode::LivePreview {
            special_blocks
                .iter()
                .find(|b| caret_line >= b.open_line && caret_line <= b.close_line)
                .map(|b| b.open_line)
        } else {
            None
        };

        let line_count = self.buffer.line_count();
        let mut line_texts = Vec::with_capacity(line_count);
        for i in 0..line_count {
            line_texts.push(self.buffer.line_text(i));
        }

        let (content_x, content_w) = match self.mode {
            EditorMode::LivePreview => {
                let max_col = self.typography.column_width.max_px();
                let w = (viewport_w - HORIZONTAL_MARGIN * 2.0).clamp(280.0, max_col);
                let x = ((viewport_w - w) * 0.5).max(HORIZONTAL_MARGIN);
                (x, w)
            }
            EditorMode::Source => {
                let x = SOURCE_GUTTER_WIDTH + 18.0;
                let w = (viewport_w - x - 24.0).max(200.0);
                (x, w)
            }
        };

        let max_table_w = (viewport_w - 56.0).max(content_w);
        let table_col_widths =
            compute_table_column_widths(fonts, &line_kinds, content_w, max_table_w);

        let mut rows = Vec::with_capacity(line_count + 16);
        let mut line_first_row = Vec::with_capacity(line_count);
        let mut table_body_counters: HashMap<usize, usize> = HashMap::new();
        let mut y = TOP_PADDING;

        for line_idx in 0..line_count {
            line_first_row.push(rows.len());
            let kind = line_kinds.get(line_idx).unwrap_or(&LineKind::Paragraph);
            let line_str = &line_texts[line_idx];

            // Check whether this line belongs to a collapsed Mermaid or multi-line Math block.
            if self.mode == EditorMode::LivePreview
                && let Some(blk) = special_blocks
                    .iter()
                    .find(|b| line_idx > b.open_line && line_idx <= b.close_line)
                && active_special_block != Some(blk.open_line)
            {
                rows.push(VisualRow {
                    line_idx,
                    byte_range: 0..line_str.len(),
                    y,
                    height: 0.0,
                    baseline: 0.0,
                    text_x: content_x + 10.0,
                    font: Font::mono(CODE_FONT_SIZE),
                    is_first_of_line: true,
                    hanging_prefix_bytes: 0,
                    table_body_index: 0,
                    table_wrapped_cells: None,
                    image: None,
                    display_math: None,
                    mermaid: None,
                });
                continue;
            }

            // Pure-Rust offline Mermaid diagram card on opening ` ```mermaid ` fence!
            if self.mode == EditorMode::LivePreview
                && let LineKind::CodeFence {
                    opening: true,
                    lang,
                } = kind
                && lang.eq_ignore_ascii_case("mermaid")
                && let Some(blk) = special_blocks.iter().find(|b| b.open_line == line_idx)
            {
                y += 6.0;
                let source = line_texts[(blk.open_line + 1)..blk.close_line].join("\n");
                let diagram_h = measure_mermaid_height(fonts, &source, content_w);
                let total_h = MERMAID_HEADER_H + diagram_h + 10.0;
                rows.push(VisualRow {
                    line_idx,
                    byte_range: 0..line_str.len(),
                    y,
                    height: total_h,
                    baseline: 16.0,
                    text_x: content_x + 10.0,
                    font: Font::mono(CODE_FONT_SIZE),
                    is_first_of_line: true,
                    hanging_prefix_bytes: 0,
                    table_body_index: 0,
                    table_wrapped_cells: None,
                    image: None,
                    display_math: None,
                    mermaid: Some(MermaidVisual { source, diagram_h }),
                });
                y += total_h;
                if active_special_block != Some(blk.open_line) {
                    y += 8.0;
                }
                continue;
            }

            // Multi-line `$$` ... `$$` Display Math card on opening fence!
            if self.mode == EditorMode::LivePreview
                && let LineKind::MathFence { opening: true, .. } = kind
                && let Some(blk) = special_blocks.iter().find(|b| b.open_line == line_idx)
            {
                y += 6.0;
                let expr = line_texts[(blk.open_line + 1)..blk.close_line].join("\n");
                let formula_h = measure_multiline_math_height(fonts, &expr);
                let total_h = formula_h + 18.0;
                rows.push(VisualRow {
                    line_idx,
                    byte_range: 0..line_str.len(),
                    y,
                    height: total_h,
                    baseline: 16.0,
                    text_x: content_x + 10.0,
                    font: Font::mono(CODE_FONT_SIZE),
                    is_first_of_line: true,
                    hanging_prefix_bytes: 0,
                    table_body_index: 0,
                    table_wrapped_cells: None,
                    image: None,
                    display_math: Some(DisplayMathVisual {
                        expr,
                        formula_h,
                        single_line: false,
                    }),
                    mermaid: None,
                });
                y += total_h;
                if active_special_block != Some(blk.open_line) {
                    y += 8.0;
                }
                continue;
            }

            // Single-line `$$ expr $$` Display Math card (zero-jump editable strip on active!).
            if self.mode == EditorMode::LivePreview
                && let LineKind::SingleLineMath { expr } = kind
            {
                y += 4.0;
                let (_, formula_h) = measure_display_math(fonts, expr);
                let total_h = formula_h + MATH_SOURCE_BAR_H + 18.0;
                rows.push(VisualRow {
                    line_idx,
                    byte_range: 0..line_str.len(),
                    y,
                    height: total_h,
                    baseline: total_h - 8.0,
                    text_x: content_x + 8.0,
                    font: Font::mono(12.5),
                    is_first_of_line: true,
                    hanging_prefix_bytes: 0,
                    table_body_index: 0,
                    table_wrapped_cells: None,
                    image: None,
                    display_math: Some(DisplayMathVisual {
                        expr: expr.clone(),
                        formula_h,
                        single_line: true,
                    }),
                    mermaid: None,
                });
                y += total_h + 4.0;
                continue;
            }

            if self.mode == EditorMode::LivePreview
                && let LineKind::Image {
                    alt,
                    target,
                    max_width,
                    ..
                } = kind
            {
                let nat = self.images.resolve_and_natural_size(
                    target,
                    self.current_file.as_deref(),
                    self.workspace_dir.as_deref(),
                );
                let (resolved_path, phys_w, phys_h, img_w, img_h, total_h) =
                    if let Some((path, nw, nh)) = nat {
                        let nat_w = nw.max(1) as f32;
                        let nat_h = nh.max(1) as f32;
                        // On Retina displays (scale=2), macOS screenshots are 2x physical pixels;
                        // keep natural cap at `content_w` and allow crisp full-column viewing.
                        let cap_w = max_width.unwrap_or(content_w).min(content_w);
                        let mut fit_scale = (cap_w / nat_w).min(1.0);
                        if nat_h * fit_scale > IMAGE_MAX_HEIGHT {
                            fit_scale = IMAGE_MAX_HEIGHT / nat_h;
                        }
                        let w = (nat_w * fit_scale).max(24.0).round();
                        let h = (nat_h * fit_scale).max(24.0).round();
                        let pw = (w * scale).round().max(1.0) as u32;
                        let ph = (h * scale).round().max(1.0) as u32;
                        (Some(path), pw, ph, w, h, h + IMAGE_SOURCE_BAR_H + 14.0)
                    } else {
                        (None, 0, 0, 0.0, 0.0, IMAGE_PLACEHOLDER_H + IMAGE_SOURCE_BAR_H + 4.0)
                    };

                rows.push(VisualRow {
                    line_idx,
                    byte_range: 0..line_str.len(),
                    y,
                    height: total_h,
                    baseline: total_h - 8.0,
                    text_x: content_x + 8.0,
                    font: Font::mono(12.5),
                    is_first_of_line: true,
                    hanging_prefix_bytes: 0,
                    table_body_index: 0,
                    table_wrapped_cells: None,
                    image: Some(ImageDisplay {
                        resolved_path,
                        phys_w,
                        phys_h,
                        img_w,
                        img_h,
                        alt: alt.clone(),
                        target: target.clone(),
                    }),
                    display_math: None,
                    mermaid: None,
                });
                y += total_h + 4.0;
                continue;
            }

            if self.mode == EditorMode::LivePreview
                && let LineKind::TableRow {
                    table_id,
                    role,
                    is_last_row,
                    cells,
                    ..
                } = kind
            {
                let col_widths = table_col_widths.get(table_id);
                match role {
                    TableRowKind::Separator => {
                        rows.push(VisualRow {
                            line_idx,
                            byte_range: 0..line_str.len(),
                            y,
                            height: 0.0,
                            baseline: 0.0,
                            text_x: content_x,
                            font: Font::ui(TABLE_FONT_SIZE),
                            is_first_of_line: true,
                            hanging_prefix_bytes: 0,
                            table_body_index: 0,
                            table_wrapped_cells: None,
                            image: None,
                            display_math: None,
                            mermaid: None,
                        });
                        continue;
                    }
                    TableRowKind::Header | TableRowKind::Body => {
                        let is_header = *role == TableRowKind::Header;
                        let body_idx = if is_header {
                            y += TABLE_TOP_GAP;
                            0
                        } else {
                            let idx = *table_body_counters.entry(*table_id).or_insert(0);
                            *table_body_counters.entry(*table_id).or_insert(0) += 1;
                            idx
                        };
                        let font = if is_header {
                            Font::ui(TABLE_FONT_SIZE).bold()
                        } else {
                            Font::ui(TABLE_FONT_SIZE)
                        };
                        let metrics = fonts.metrics(font);
                        let raw_h = (metrics.ascent + metrics.descent).max(font.size);
                        let line_h = (raw_h * 1.32).ceil();

                        let mut max_lines = 1usize;
                        let mut wrapped_all: Vec<Vec<String>> = Vec::with_capacity(cells.len());
                        if let Some(widths) = col_widths {
                            let pad_x = table_cell_pad_x(widths.len());
                            for (ci, cell) in cells.iter().enumerate() {
                                let col_w = widths.get(ci).copied().unwrap_or(100.0);
                                let avail_w = (col_w - pad_x * 2.0).max(24.0);
                                let plain: String = parse_inline_spans(&cell.text)
                                    .into_iter()
                                    .map(|s| s.text)
                                    .collect();
                                let ranges = wrap_line(fonts, font, &plain, 0, avail_w);
                                max_lines = max_lines.max(ranges.len());
                                let lines: Vec<String> = ranges
                                    .into_iter()
                                    .map(|r| plain[r].trim().to_owned())
                                    .collect();
                                wrapped_all.push(lines);
                            }
                        }

                        let min_h = if is_header {
                            TABLE_ROW_HEIGHT + 4.0
                        } else {
                            TABLE_ROW_HEIGHT
                        };
                        let row_h = if max_lines > 1 {
                            (max_lines as f32 * line_h + 14.0).max(min_h)
                        } else {
                            min_h
                        };
                        let baseline = if max_lines > 1 {
                            (7.0 + (line_h - raw_h) * 0.5 + metrics.ascent).round()
                        } else {
                            ((row_h - raw_h) * 0.5 + metrics.ascent).round()
                        };
                        let wrapped_opt = if max_lines > 1 {
                            Some(wrapped_all)
                        } else {
                            None
                        };

                        rows.push(VisualRow {
                            line_idx,
                            byte_range: 0..line_str.len(),
                            y,
                            height: row_h,
                            baseline,
                            text_x: content_x,
                            font,
                            is_first_of_line: true,
                            hanging_prefix_bytes: 0,
                            table_body_index: body_idx,
                            table_wrapped_cells: wrapped_opt,
                            image: None,
                            display_math: None,
                            mermaid: None,
                        });
                        y += row_h;
                        if *is_last_row {
                            y += 12.0;
                        }
                        continue;
                    }
                }
            }

            let (font, extra_top, extra_bottom, indent_px, line_spacing) =
                self.line_typography(kind);

            y += extra_top;

            let metrics = fonts.metrics(font);
            let raw_h = (metrics.ascent + metrics.descent).max(font.size);
            let row_h = match kind {
                LineKind::Empty if self.mode == EditorMode::LivePreview => 13.0,
                LineKind::FrontmatterFence { opening: false }
                    if self.mode == EditorMode::LivePreview =>
                {
                    16.0
                }
                _ => (raw_h * line_spacing).ceil(),
            };
            let baseline = ((row_h - raw_h) * 0.5 + metrics.ascent).round();

            let text_x = content_x + indent_px;
            let right_pad = if matches!(
                kind,
                LineKind::CodeBlockLine { .. } | LineKind::MathBlockLine { .. }
            ) {
                18.0
            } else {
                0.0
            };
            let wrap_width = (content_w - indent_px - right_pad).max(120.0);

            let hanging_prefix = if self.mode == EditorMode::LivePreview {
                line_prefix_bytes(kind).min(line_str.len())
            } else {
                0
            };

            let wrapped = wrap_line(fonts, font, line_str, hanging_prefix, wrap_width);
            for (sub_idx, range) in wrapped.into_iter().enumerate() {
                rows.push(VisualRow {
                    line_idx,
                    byte_range: range,
                    y,
                    height: row_h,
                    baseline,
                    text_x,
                    font,
                    is_first_of_line: sub_idx == 0,
                    hanging_prefix_bytes: if sub_idx == 0 { hanging_prefix } else { 0 },
                    table_body_index: 0,
                    table_wrapped_cells: None,
                    image: None,
                    display_math: None,
                    mermaid: None,
                });
                y += row_h;
            }

            y += extra_bottom;
        }

        self.layout = LayoutCache {
            doc_id: self.buffer.doc_id(),
            doc_version: self.buffer.version(),
            mode: self.mode,
            viewport_w,
            scale_factor: scale,
            font_scale: self.font_scale,
            column_width: self.typography.column_width,
            line_spacing: self.typography.line_spacing,
            font_rev,
            active_special_block,
            special_blocks,
            content_x,
            content_w,
            total_height: y + BOTTOM_PADDING,
            line_kinds,
            line_texts,
            tables,
            table_col_widths,
            rows,
            line_first_row,
        };
        self.bump_paint();
    }

    fn line_typography(&self, kind: &LineKind) -> (Font, f32, f32, f32, f32) {
        let z = self.font_scale;
        if self.mode == EditorMode::Source {
            let sz = SOURCE_FONT_SIZE * z;
            let font = match kind {
                LineKind::Heading { .. } => Font::mono(sz).bold(),
                _ => Font::mono(sz),
            };
            return (font, 0.0, 0.0, 0.0, 1.52);
        }

        let body = BODY_FONT_SIZE * z;
        let code = CODE_FONT_SIZE * z;
        let sp = self.typography.line_spacing.multiplier();
        match kind {
            LineKind::Empty => (Font::ui(body), 0.0, 0.0, 0.0, 1.0),
            LineKind::FrontmatterFence { opening } => {
                if *opening {
                    (Font::mono(12.5 * z), 2.0, 0.0, 6.0, 1.55)
                } else {
                    (Font::mono(12.5 * z), 0.0, 12.0, 6.0, 1.1)
                }
            }
            LineKind::FrontmatterLine { .. } => (Font::mono(12.5 * z), 0.0, 0.0, 6.0, 1.7),
            LineKind::Heading { level, .. } => {
                let (size, top, bottom) = match level {
                    1 => (28.0 * z, 16.0, 10.0),
                    2 => (22.0 * z, 13.0, 7.0),
                    3 => (17.5 * z, 10.0, 5.0),
                    4 => (16.0 * z, 7.0, 3.0),
                    5 => (15.0 * z, 5.0, 2.0),
                    _ => (14.5 * z, 4.0, 2.0),
                };
                (Font::ui(size).bold(), top, bottom, 0.0, 1.30 * sp.clamp(0.95, 1.1))
            }
            LineKind::Quote { .. } => (Font::ui(body), 2.0, 2.0, 18.0, 1.55 * sp),
            LineKind::CalloutHeader { is_last, .. } => (
                Font::ui(14.5 * z).bold(),
                8.0,
                if *is_last { 8.0 } else { 0.0 },
                8.0,
                1.75,
            ),
            LineKind::CalloutBody { is_last, .. } => (
                Font::ui(body),
                0.0,
                if *is_last { 8.0 } else { 0.0 },
                8.0,
                1.6 * sp,
            ),
            LineKind::BulletItem { indent, .. } => (
                Font::ui(body),
                1.0,
                1.5,
                *indent as f32 * 8.0 + 20.0,
                1.55 * sp,
            ),
            LineKind::TaskItem { indent, .. } => (
                Font::ui(body),
                1.0,
                1.5,
                *indent as f32 * 8.0 + 24.0,
                1.55 * sp,
            ),
            LineKind::OrderedItem { indent, .. } => (
                Font::ui(body),
                1.0,
                1.5,
                *indent as f32 * 8.0 + 26.0,
                1.55 * sp,
            ),
            LineKind::CodeFence { opening, .. } | LineKind::MathFence { opening, .. } => {
                if *opening {
                    (Font::mono(code), 6.0, 0.0, 10.0, 1.45)
                } else {
                    (Font::mono(code), 0.0, 6.0, 10.0, 1.2)
                }
            }
            LineKind::CodeBlockLine { .. } | LineKind::MathBlockLine { .. } => {
                (Font::mono(code), 0.0, 0.0, 10.0, 1.5)
            }
            LineKind::SingleLineMath { .. } => (Font::mono(12.5 * z), 4.0, 4.0, 0.0, 1.4),
            LineKind::TableRow { .. } => (Font::mono(code), 0.0, 0.0, 8.0, 1.5),
            LineKind::Image { .. } => (Font::mono(12.5 * z), 4.0, 4.0, 0.0, 1.4),
            LineKind::Rule => (Font::ui(12.0), 8.0, 8.0, 0.0, 1.2),
            LineKind::Paragraph => (Font::ui(body), 1.5, 2.5, 0.0, 1.62 * sp),
        }
    }

    pub(super) fn is_line_active(&self, line_idx: usize, caret_line: usize, sel: &Range<usize>) -> bool {
        if line_idx == caret_line {
            return true;
        }
        if sel.start < sel.end {
            let range = self.buffer.line_content_byte_range(line_idx);
            return sel.start <= range.end && sel.end >= range.start;
        }
        false
    }

    pub(super) fn caret_is_on_row(&self, row: &VisualRow, caret_col: usize) -> bool {
        if row.is_first_of_line && caret_col < row.byte_range.start {
            return true;
        }
        caret_col >= row.byte_range.start
            && caret_col <= row.byte_range.end
            && (caret_col < row.byte_range.end || self.is_last_row_of_line(row))
    }

    pub(super) fn is_last_row_of_line(&self, row: &VisualRow) -> bool {
        let line_len = self.layout.line_texts[row.line_idx].len();
        row.byte_range.end >= line_len
    }

    /// Horizontal left origin for a table of width `table_w`:
    /// wide tables break out symmetrically past the prose column up to viewport margins.
    pub(super) fn table_origin_x(&self, table_w: f32) -> f32 {
        if table_w > self.layout.content_w + 1.0 {
            ((self.layout.viewport_w - table_w) * 0.5).max(28.0)
        } else {
            self.layout.content_x
        }
    }

    /// O(log N) binary search for the first row whose bottom edge reaches `min_y`.
    pub(super) fn first_visible_row_idx(&self, min_y: f32) -> usize {
        self.layout
            .rows
            .partition_point(|r| r.y + r.height < min_y)
    }

    /// O(log N) binary search for the non-collapsed visual row strictly containing `doc_y`.
    pub(super) fn row_at_doc_y(&self, doc_y: f32) -> Option<&VisualRow> {
        let start = self
            .layout
            .rows
            .partition_point(|r| r.y + r.height <= doc_y);
        for row in &self.layout.rows[start..] {
            if row.y > doc_y {
                break;
            }
            if row.height > 0.0 && doc_y >= row.y && doc_y < row.y + row.height {
                return Some(row);
            }
        }
        None
    }

    pub(super) fn hit_test(&self, fonts: &FontSystem, local_x: f32, local_y: f32) -> usize {
        if self.layout.rows.is_empty() {
            return 0;
        }
        let doc_y = local_y + self.scroll_y;
        let start = self
            .layout
            .rows
            .partition_point(|r| r.y + r.height <= doc_y);
        let row = self.layout.rows[start..]
            .iter()
            .find(|r| r.height > 0.0)
            .or_else(|| self.layout.rows.iter().rev().find(|r| r.height > 0.0))
            .unwrap_or(&self.layout.rows[0]);

        let line_text = &self.layout.line_texts[row.line_idx];
        let line_start = self.buffer.line_content_byte_range(row.line_idx).start;
        let kind = &self.layout.line_kinds[row.line_idx];

        // Hit-test directly into the exact clicked GFM table cell and character!
        if self.mode == EditorMode::LivePreview
            && let LineKind::TableRow {
                table_id,
                role,
                cells,
                alignments,
                ..
            } = kind
            && *role != TableRowKind::Separator
            && let Some(col_widths) = self.layout.table_col_widths.get(table_id)
        {
            let table_w: f32 = col_widths.iter().sum();
            let mut cell_x = self.table_origin_x(table_w);
            let mut hit_col = col_widths.len().saturating_sub(1);
            let mut hit_cell_x = cell_x;
            let mut hit_col_w = col_widths.last().copied().unwrap_or(100.0);
            for (ci, &cw) in col_widths.iter().enumerate() {
                if local_x < cell_x + cw {
                    hit_col = ci;
                    hit_cell_x = cell_x;
                    hit_col_w = cw;
                    break;
                }
                cell_x += cw;
            }
            if let Some(cell) = cells.get(hit_col) {
                let cell_font = if *role == TableRowKind::Header {
                    Font::ui(TABLE_FONT_SIZE).bold()
                } else {
                    Font::ui(TABLE_FONT_SIZE)
                };
                let align = alignments.get(hit_col).copied().unwrap_or(TableAlign::Left);
                let raw_cell = &line_text[cell.content_range.clone()];
                let raw_w = fonts.measure(cell_font, raw_cell);
                let pad_x = table_cell_pad_x(col_widths.len());
                let text_start_x = aligned_cell_x(hit_cell_x, hit_col_w, raw_w, align, pad_x);
                let rel_x = (local_x - text_start_x).max(0.0);
                let rel_byte = fonts.index_at(cell_font, raw_cell, TextDirection::Ltr, rel_x);
                return line_start + cell.content_range.start + rel_byte;
            }
            return line_start;
        }

        // Clicking to the left of `text_x` on a Live Preview list/quote/heading snaps cleanly to
        // the start of its visible text (never exposing hidden prefix bytes).
        if self.mode == EditorMode::LivePreview
            && row.is_first_of_line
            && row.hanging_prefix_bytes > 0
            && local_x < row.text_x
        {
            return line_start + row.byte_range.start;
        }

        let slice = &line_text[row.byte_range.clone()];

        // Clicking a Mermaid diagram card opens its live source drawer on the first code line!
        if self.mode == EditorMode::LivePreview && row.mermaid.is_some() {
            let next_line = row.line_idx + 1;
            if next_line < self.buffer.line_count()
                && matches!(
                    self.layout.line_kinds.get(next_line),
                    Some(LineKind::CodeBlockLine { .. })
                )
            {
                return self.buffer.line_content_byte_range(next_line).end;
            }
            return line_start + line_text.len();
        }

        // Clicking a display math card: single-line hit-tests its editable bar; multi-line opens its source drawer.
        if self.mode == EditorMode::LivePreview
            && let Some(math_vis) = &row.display_math
        {
            if math_vis.single_line {
                let rel_x = (local_x - row.text_x).max(0.0);
                let rel_byte = fonts.index_at(row.font, line_text, TextDirection::Ltr, rel_x);
                return line_start + rel_byte;
            }
            let next_line = row.line_idx + 1;
            if next_line < self.buffer.line_count()
                && matches!(
                    self.layout.line_kinds.get(next_line),
                    Some(LineKind::MathBlockLine { .. })
                )
            {
                return self.buffer.line_content_byte_range(next_line).end;
            }
            return line_start + line_text.len();
        }

        // Hit-test an image line's editable source bar cleanly.
        if self.mode == EditorMode::LivePreview && row.image.is_some() {
            let rel_x = (local_x - row.text_x).max(0.0);
            let rel_byte = fonts.index_at(row.font, line_text, TextDirection::Ltr, rel_x);
            return line_start + rel_byte;
        }

        // Hit-test using the exact same `RenderRun` list in Live Preview!
        if self.mode == EditorMode::LivePreview
            && !matches!(
                kind,
                LineKind::CodeBlockLine { .. }
                    | LineKind::CodeFence { .. }
                    | LineKind::Rule
                    | LineKind::FrontmatterFence { .. }
                    | LineKind::FrontmatterLine { .. }
                    | LineKind::CalloutHeader { .. }
                    | LineKind::MathFence { .. }
                    | LineKind::MathBlockLine { .. }
            )
        {
            let (caret_line, caret_col) = self.buffer.byte_to_line_col(self.buffer.caret());
            let line_caret = if row.line_idx == caret_line {
                Some(caret_col)
            } else {
                None
            };
            let content_start = line_prefix_bytes(kind).min(line_text.len());
            let runs = build_row_runs(
                line_text,
                content_start,
                row.byte_range.clone(),
                row.font,
                line_caret,
                None,
            );
            let mut x = row.text_x;
            for run in &runs {
                let raw_text = &slice[run.slice_range.clone()];
                let run_text = run.display_override.as_deref().unwrap_or(raw_text);
                let run_w = fonts.measure(run.font, run_text);
                let total_w = run.pad_left + run_w + run.pad_right;
                if local_x <= x + total_w {
                    if run.display_override.is_some() {
                        // Clicking a collapsed `$math$` span snaps to its start/end and expands it.
                        let mid = x + total_w * 0.5;
                        let target = if local_x < mid {
                            run.slice_range.start
                        } else {
                            run.slice_range.end
                        };
                        return line_start + row.byte_range.start + target;
                    }
                    let rel_x = (local_x - (x + run.pad_left)).max(0.0);
                    let rel_b = fonts.index_at(run.font, raw_text, TextDirection::Ltr, rel_x);
                    return line_start + row.byte_range.start + run.slice_range.start + rel_b;
                }
                x += total_w;
            }
            return line_start + row.byte_range.end;
        }

        let rel_x = (local_x - row.text_x).max(0.0);
        let rel_byte = fonts.index_at(row.font, slice, TextDirection::Ltr, rel_x);
        line_start + row.byte_range.start + rel_byte
    }

    fn find_caret_row(&self) -> Option<(&VisualRow, usize)> {
        let (caret_line, caret_col) = self.buffer.byte_to_line_col(self.buffer.caret());
        let first = *self.layout.line_first_row.get(caret_line)?;
        let mut matched = None;
        for row in &self.layout.rows[first..] {
            if row.line_idx != caret_line {
                break;
            }
            if self.caret_is_on_row(row, caret_col) {
                matched = Some((row, caret_col));
                break;
            }
        }
        matched.or_else(|| self.layout.rows.get(first).map(|r| (r, caret_col)))
    }

    pub(super) fn compute_ime_caret_rect(&self, fonts: &FontSystem) -> Option<Rect> {
        let (row, caret_col) = self.find_caret_row()?;
        let line_text = &self.layout.line_texts[row.line_idx];
        let kind = &self.layout.line_kinds[row.line_idx];

        // Active visual table cell IME caret positioning!
        if self.mode == EditorMode::LivePreview
            && let Some(cell) = self.active_table_cell()
            && cell.line_idx == row.line_idx
            && let Some(col_widths) = self.layout.table_col_widths.get(&cell.table_id)
            && let LineKind::TableRow { alignments, .. } = kind
        {
            let table_w: f32 = col_widths.iter().sum();
            let cell_x: f32 =
                self.table_origin_x(table_w) + col_widths.iter().take(cell.col_idx).sum::<f32>();
            let col_w = col_widths.get(cell.col_idx).copied().unwrap_or(100.0);
            let cell_font = if cell.role == TableRowKind::Header {
                Font::ui(TABLE_FONT_SIZE).bold()
            } else {
                Font::ui(TABLE_FONT_SIZE)
            };
            let align = alignments
                .get(cell.col_idx)
                .copied()
                .unwrap_or(TableAlign::Left);
            let raw_cell = &line_text[cell.content_range.clone()];
            let pre_w = if self.preedit.is_empty() {
                0.0
            } else {
                fonts.measure(cell_font, &self.preedit)
            };
            let pad_x = table_cell_pad_x(col_widths.len());
            let draw_x = aligned_cell_x(
                cell_x,
                col_w,
                fonts.measure(cell_font, raw_cell) + pre_w,
                align,
                pad_x,
            );
            let local_caret = caret_col
                .saturating_sub(cell.content_range.start)
                .min(raw_cell.len());
            let mut x =
                draw_x + fonts.caret_x(cell_font, raw_cell, TextDirection::Ltr, local_caret);
            if !self.preedit.is_empty() {
                let before = match &self.preedit_cursor {
                    Some(c) => &self.preedit[..c.end.min(self.preedit.len())],
                    None => &self.preedit,
                };
                x += fonts.measure(cell_font, before);
            }
            return Some(Rect::new(x, row.y - self.scroll_y, 2.0, row.height));
        }

        if self.mode == EditorMode::LivePreview && row.image.is_some() {
            let local_caret = caret_col.min(line_text.len());
            let x = row.text_x + fonts.caret_x(row.font, line_text, TextDirection::Ltr, local_caret);
            let bar_y = row.y + row.height - IMAGE_SOURCE_BAR_H - 2.0 - self.scroll_y;
            return Some(Rect::new(x, bar_y, 2.0, IMAGE_SOURCE_BAR_H));
        }

        if self.mode == EditorMode::LivePreview
            && let Some(math_vis) = &row.display_math
            && math_vis.single_line
        {
            let local_caret = caret_col.min(line_text.len());
            let x = row.text_x + fonts.caret_x(row.font, line_text, TextDirection::Ltr, local_caret);
            let bar_y = row.y + row.height - MATH_SOURCE_BAR_H - 2.0 - self.scroll_y;
            return Some(Rect::new(x, bar_y, 2.0, MATH_SOURCE_BAR_H));
        }

        let mut x = if self.mode == EditorMode::LivePreview
            && !matches!(
                kind,
                LineKind::CodeBlockLine { .. }
                    | LineKind::CodeFence { .. }
                    | LineKind::Rule
                    | LineKind::FrontmatterFence { .. }
                    | LineKind::FrontmatterLine { .. }
                    | LineKind::CalloutHeader { .. }
                    | LineKind::MathFence { .. }
                    | LineKind::MathBlockLine { .. }
            )
        {
            let slice = &line_text[row.byte_range.clone()];
            let local_caret = caret_col
                .saturating_sub(row.byte_range.start)
                .min(slice.len());
            let content_start = line_prefix_bytes(kind).min(line_text.len());
            let runs = build_row_runs(
                line_text,
                content_start,
                row.byte_range.clone(),
                row.font,
                Some(caret_col),
                None,
            );
            let mut acc_x = row.text_x;
            let mut found = None;
            for run in &runs {
                let raw_t = &slice[run.slice_range.clone()];
                let rt = run.display_override.as_deref().unwrap_or(raw_t);
                if local_caret >= run.slice_range.start && local_caret <= run.slice_range.end {
                    let c_rel = local_caret - run.slice_range.start;
                    found = Some(
                        acc_x
                            + run.pad_left
                            + fonts.caret_x(run.font, raw_t, TextDirection::Ltr, c_rel),
                    );
                    break;
                }
                acc_x += run.pad_left + fonts.measure(run.font, rt) + run.pad_right;
            }
            found.unwrap_or(acc_x)
        } else {
            let slice = &line_text[row.byte_range.clone()];
            let local_caret = caret_col
                .saturating_sub(row.byte_range.start)
                .min(slice.len());
            row.text_x + fonts.caret_x(row.font, slice, TextDirection::Ltr, local_caret)
        };

        if !self.preedit.is_empty() {
            let before = match &self.preedit_cursor {
                Some(cursor) => &self.preedit[..cursor.end.min(self.preedit.len())],
                None => &self.preedit,
            };
            x += fonts.measure(row.font, before);
        }
        let y = row.y - self.scroll_y;
        Some(Rect::new(x, y, 2.0, row.height.max(18.0)))
    }

    pub(super) fn scroll_caret_into_view(&mut self) {
        let Some((row, _)) = self.find_caret_row() else {
            return;
        };
        let view_h = self.viewport_size.1.max(100.0);
        if self.typography.typewriter_mode {
            let target = (row.y + row.height * 0.5 - view_h * 0.45).max(0.0);
            self.scroll_y = target.min(self.max_scroll());
            return;
        }
        let margin = 52.0;
        let row_top = row.y;
        let row_bottom = row.y + row.height;

        if row_top < self.scroll_y + margin {
            self.scroll_y = (row_top - margin).max(0.0);
        } else if row_bottom > self.scroll_y + view_h - margin {
            self.scroll_y = (row_bottom - view_h + margin).min(self.max_scroll());
        }
    }

    pub(super) fn max_scroll(&self) -> f32 {
        let extra = if self.typography.typewriter_mode {
            (self.viewport_size.1 * 0.45 - BOTTOM_PADDING).max(0.0)
        } else {
            0.0
        };
        (self.layout.total_height + extra - self.viewport_size.1).max(0.0)
    }

    pub(super) fn bump_paint(&mut self) {
        self.paint_revision = self.paint_revision.wrapping_add(1);
    }

    pub(super) fn clamp_caret_past_prefix(&mut self) {
        let (line, col) = self.buffer.byte_to_line_col(self.buffer.caret());
        let prefix = self
            .layout
            .line_kinds
            .get(line)
            .map_or(0, line_prefix_bytes);
        if col < prefix {
            let range = self.buffer.line_content_byte_range(line);
            self.buffer
                .set_caret(range.start + prefix.min(range.len()), false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Locale;

    fn make_row(line_idx: usize, y: f32, height: f32) -> VisualRow {
        VisualRow {
            line_idx,
            byte_range: 0..0,
            y,
            height,
            baseline: 0.0,
            text_x: 0.0,
            font: Font::ui(15.0),
            is_first_of_line: true,
            hanging_prefix_bytes: 0,
            table_body_index: 0,
            table_wrapped_cells: None,
            image: None,
            display_math: None,
            mermaid: None,
        }
    }

    #[test]
    fn binary_search_row_lookup_handles_collapsed_rows_and_gaps() {
        let mut editor = EditorView::new("", Locale::En);
        editor.layout.rows = vec![
            make_row(0, 36.0, 24.0),   // 36..60
            make_row(1, 60.0, 0.0),    // collapsed
            make_row(2, 60.0, 0.0),    // collapsed
            make_row(3, 72.0, 30.0),   // 72..102 (gap 60..72)
            make_row(4, 102.0, 24.0),  // 102..126
        ];

        assert!(editor.row_at_doc_y(10.0).is_none());
        assert_eq!(editor.row_at_doc_y(36.0).map(|r| r.line_idx), Some(0));
        assert_eq!(editor.row_at_doc_y(59.9).map(|r| r.line_idx), Some(0));
        assert!(editor.row_at_doc_y(60.0).is_none()); // in collapsed/gap
        assert!(editor.row_at_doc_y(71.5).is_none()); // in gap
        assert_eq!(editor.row_at_doc_y(72.0).map(|r| r.line_idx), Some(3));
        assert_eq!(editor.row_at_doc_y(102.0).map(|r| r.line_idx), Some(4));
        assert!(editor.row_at_doc_y(126.0).is_none());

        assert_eq!(editor.first_visible_row_idx(70.0), 3);
        assert_eq!(editor.first_visible_row_idx(102.0), 3);
        assert_eq!(editor.first_visible_row_idx(103.0), 4);
    }
}
