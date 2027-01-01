use std::ops::Range;

use cpui::{Font, FontSystem, Rect, TextDirection};

use crate::markdown::{
    LineKind, TableRowKind, classify_lines, classify_non_code_line, line_prefix_bytes,
};
use crate::syntax::{HighlightState, advance_highlight_state};

use super::inline::{build_row_runs, collect_special_blocks, prepare_multiline_math, wrap_line};
use super::table::{
    TABLE_BOTTOM_GAP, TABLE_TOP_GAP, TableMetrics, build_table_visual_row_from_cells,
    measure_single_table, table_body_font_size, table_origin_x_for,
};
use super::{
    BODY_FONT_SIZE, BOTTOM_PADDING, CODE_FONT_SIZE, CodeBlockMetrics, DisplayMathVisual,
    EditorMode, EditorView, HORIZONTAL_MARGIN, IMAGE_MAX_HEIGHT, IMAGE_PLACEHOLDER_H,
    IMAGE_SOURCE_BAR_H, ImageDisplay, LayoutCache, MATH_SOURCE_BAR_H, MERMAID_HEADER_H,
    MermaidVisual, SOURCE_FONT_SIZE, SOURCE_GUTTER_WIDTH, SpecialVisual, TOP_PADDING, VisualRow,
};
use crate::math::{measure_display_math_nodes, parse_display_math};
use crate::mermaid::{measure_prepared_mermaid_height, prepare_mermaid};

/// 缓存最近切出的文稿或模式的折行边界，不保存正文、图片或完整视觉行。
pub(super) struct WrapCache {
    doc_id: u64,
    doc_version: u64,
    mode: EditorMode,
    content_w: f32,
    font_scale: f32,
    scale_factor: f32,
    code_block_style: crate::theme::CodeBlockStyle,
    code_word_wrap: bool,
    code_line_numbers: bool,
    font_rev: u64,
    first: Vec<usize>,
    ranges: Vec<Range<usize>>,
    // Consecutive edits of ordinary lines leave the other mode reusable outside this span.
    dirty: Range<usize>,
    active_special_block: Option<usize>,
}

impl EditorView {
    pub(super) fn ensure_layout(&mut self, fonts: &FontSystem, scale_factor: f32) {
        let viewport_w = self.viewport_size.0.max(1.0);
        let scale = scale_factor.max(1.0);
        let font_rev = fonts.revision();
        let (caret_line, _) = self.buffer.byte_to_line_col(self.buffer.caret());

        let same_text = self.layout.doc_id == self.buffer.doc_id() && self.layout.doc_version == self.buffer.version();
        let desired_special = active_block(&self.layout.special_blocks, caret_line, self.mode);

        // Layout NEVER jumps when clicking headings, paragraphs, lists, quotes, tables, callouts,
        // or frontmatter! Only entering/leaving a multi-line Mermaid or `$$` block toggles its
        // live-editable source drawer below the rendered card.
        let up_to_date = same_text
            && self.layout.mode == self.mode
            && (self.layout.viewport_w - viewport_w).abs() < 0.5
            && (self.layout.scale_factor - scale).abs() < 0.01
            && (self.layout.font_scale - self.font_scale).abs() < 0.005
            && self.layout.column_width == self.typography.column_width
            && self.layout.line_spacing == self.typography.line_spacing
            && self.layout.code_block_style == self.typography.code_block_style
            && self.layout.code_word_wrap == self.typography.code_word_wrap
            && self.layout.code_line_numbers == self.typography.code_line_numbers
            && self.layout.font_rev == font_rev
            && self.layout.active_special_block == desired_special;

        if up_to_date {
            return;
        }

        // 局部编辑只重测受影响的行。
        if !same_text && self.try_incremental_layout(fonts, viewport_w, scale, font_rev, desired_special) {
            return;
        }

        #[cfg(test)]
        { self.full_layout_passes += 1; }
        let line_count = self.buffer.line_count();
        // 窗口、字号、预览模式或折叠状态改变时，只重建受视图影响的几何信息。
        let (line_texts, line_kinds, tables, special_blocks, active_special_block) = if same_text {
            (
                std::mem::take(&mut self.layout.line_texts),
                std::mem::take(&mut self.layout.line_kinds),
                std::mem::take(&mut self.layout.tables),
                std::mem::take(&mut self.layout.special_blocks),
                desired_special,
            )
        } else {
            let mut texts = Vec::with_capacity(line_count);
            for line in self.buffer.text_snapshot().lines() {
                let mut text = line.to_string();
                if text.ends_with('\n') {
                    text.pop();
                }
                texts.push(text);
            }
            let line_refs: Vec<&str> = texts.iter().map(String::as_str).collect();
            let (kinds, tables) = classify_lines(&line_refs);
            let blocks = collect_special_blocks(&kinds);
            let active = active_block(&blocks, caret_line, self.mode);
            (texts, kinds, tables, blocks, active)
        };

        let (content_x, content_w) = match self.mode {
            EditorMode::LivePreview => {
                let max_col = self.typography.column_width.max_px();
                // 按编辑区实际宽度收边，侧栏展开时也保留可用的正文宽度。
                let margin = (22.0 + (viewport_w - 440.0).max(0.0) * 0.1).min(HORIZONTAL_MARGIN);
                let w = (viewport_w - margin * 2.0).clamp(1.0, max_col);
                ((viewport_w - w) * 0.5, w)
            }
            EditorMode::Source => {
                let x = (SOURCE_GUTTER_WIDTH + 18.0).min(viewport_w * 0.5);
                let w = (viewport_w - x - 24.0).max(1.0);
                (x, w)
            }
        };

        let max_table_w = (viewport_w - 56.0).max(content_w);
        // 源码模式按普通文本折行，不生成预览专用的列宽和单元格坐标。
        let preview_tables = if self.mode == EditorMode::LivePreview { tables.as_slice() } else { &[] };
        let mut table_metrics: Vec<TableMetrics> = Vec::with_capacity(preview_tables.len());
        let mut table_row_cells: Vec<std::collections::VecDeque<Vec<super::table::CachedTableCell>>> =
            Vec::with_capacity(preview_tables.len());
        for table in preview_tables {
            let (widths, measured_rows) = measure_single_table(
                fonts,
                &line_kinds,
                table,
                content_w,
                max_table_w,
                self.font_scale,
            );
            let total_w: f32 = widths.fitted.iter().sum();
            let origin_x = table_origin_x_for(total_w, content_x, content_w, viewport_w);
            let editable_lines: Vec<usize> = (table.header_line..=table.last_line)
                .filter(|&l| l != table.separator_line)
                .collect();
            table_metrics.push(TableMetrics::new(
                table.table_id,
                origin_x,
                widths,
                editable_lines,
                self.font_scale,
            ));
            if self.layout.doc_id == self.buffer.doc_id()
                && let Some(old) = self.layout.table_metrics.get(table.table_id)
            {
                table_metrics[table.table_id].scroll_to(old.scroll_x, viewport_w);
            }
            table_row_cells.push(measured_rows.into());
        }

        let mut code_blocks = collect_code_blocks(
            &line_kinds,
            &line_texts,
            fonts,
            content_w,
            self.font_scale,
            self.mode == EditorMode::LivePreview && self.typography.code_line_numbers,
            self.mode == EditorMode::LivePreview && !self.typography.code_word_wrap,
        );

        let mut rows = Vec::with_capacity(line_count + 16);
        let mut line_first_row = Vec::with_capacity(line_count);
        let mut table_body_counters = vec![0usize; preview_tables.len()];
        let mut y = TOP_PADDING;
        let mut blocks = special_blocks.iter().peekable();
        let cached = self.recent_wraps.iter().find(|wrap| {
            wrap.doc_id == self.buffer.doc_id()
                && wrap.doc_version == self.buffer.version()
                && wrap.mode == self.mode
                && wrap.content_w == content_w
                && wrap.scale_factor == scale
                && wrap.font_scale == self.font_scale
                && wrap.code_block_style == self.typography.code_block_style
                && wrap.code_word_wrap == self.typography.code_word_wrap
                && wrap.code_line_numbers == self.typography.code_line_numbers
                && wrap.font_rev == font_rev
                && wrap.active_special_block == active_special_block
        });

        let reuse_lines = self.layout.doc_id == self.buffer.doc_id()
            && self.layout.mode == self.mode
            && self.layout.content_w == content_w
            && self.layout.scale_factor == scale
            && self.layout.font_scale == self.font_scale
            && self.layout.code_word_wrap == self.typography.code_word_wrap
            && self.layout.code_line_numbers == self.typography.code_line_numbers
            && self.layout.font_rev == font_rev;
        let mut reused = Vec::new();
        let mut paragraph_fit = super::inline::ParagraphFit::new(self.line_typography(&LineKind::Paragraph).0);
        let mut code_blk_cursor = 0usize;
        for line_idx in 0..line_count {
            line_first_row.push(rows.len());
            let kind = line_kinds.get(line_idx).unwrap_or(&LineKind::Paragraph);
            let line_str = &line_texts[line_idx];

            // 块按行号有序且互不重叠，每个块仅向前推进一次。
            while blocks.peek().is_some_and(|b| b.close_line < line_idx) {
                blocks.next();
            }
            let block = blocks.peek().copied();
            if self.mode == EditorMode::LivePreview
                && let Some(blk) = block
                && line_idx > blk.open_line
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
                    table_row: None,
                    special: None,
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
                && let Some(blk) = block.filter(|b| b.open_line == line_idx)
            {
                y += 6.0;
                let source = line_texts[(blk.open_line + 1)..blk.close_line].join("\n");
                let prepared = prepare_mermaid(&source);
                let diagram_h = measure_prepared_mermaid_height(&prepared);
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
                    table_row: None,
                    special: Some(Box::new(SpecialVisual::Mermaid(MermaidVisual {
                        prepared,
                        diagram_h,
                    }))),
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
                && let Some(blk) = block.filter(|b| b.open_line == line_idx)
            {
                y += 6.0;
                let expr = line_texts[(blk.open_line + 1)..blk.close_line].join("\n");
                let (parsed_lines, formula_h) = prepare_multiline_math(fonts, &expr);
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
                    table_row: None,
                    special: Some(Box::new(SpecialVisual::DisplayMath(DisplayMathVisual {
                        parsed_lines,
                        formula_h,
                        single_line: false,
                    }))),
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
                let nodes = parse_display_math(expr);
                let (_, formula_h) = measure_display_math_nodes(fonts, &nodes);
                let parsed_lines = if expr.trim().is_empty() {
                    Vec::new()
                } else {
                    vec![nodes]
                };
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
                    table_row: None,
                    special: Some(Box::new(SpecialVisual::DisplayMath(DisplayMathVisual {
                        parsed_lines,
                        formula_h,
                        single_line: true,
                    }))),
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
                    table_row: None,
                    special: Some(Box::new(SpecialVisual::Image(ImageDisplay {
                        resolved_path,
                        phys_w,
                        phys_h,
                        img_w,
                        img_h,
                        alt: alt.clone(),
                        target: target.clone(),
                    }))),
                });
                y += total_h + 4.0;
                continue;
            }

            if self.mode == EditorMode::LivePreview
                && let LineKind::TableRow {
                    table_id,
                    role,
                    is_last_row,
                    ..
                } = kind
            {
                let tid = *table_id;
                match role {
                    TableRowKind::Separator => {
                        let origin_x = table_metrics.get(tid).map_or(content_x, |m| m.origin_x);
                        rows.push(VisualRow {
                            line_idx,
                            byte_range: 0..line_str.len(),
                            y,
                            height: 0.0,
                            baseline: 0.0,
                            text_x: origin_x,
                            font: Font::ui(table_body_font_size(self.font_scale)),
                            is_first_of_line: true,
                            hanging_prefix_bytes: 0,
                            table_row: None,
                            special: None,
                        });
                        continue;
                    }
                    TableRowKind::Header | TableRowKind::Body => {
                        let is_header = *role == TableRowKind::Header;
                        let (editable_row_idx, body_idx) = if is_header {
                            y += TABLE_TOP_GAP;
                            if let Some(m) = table_metrics.get_mut(tid) {
                                m.top_y = y;
                            }
                            (0, 0)
                        } else {
                            let idx = table_body_counters[tid];
                            table_body_counters[tid] += 1;
                            (idx + 1, idx)
                        };
                        let measured_cells = table_row_cells[tid].pop_front().unwrap_or_default();
                        let vrow = build_table_visual_row_from_cells(
                            fonts,
                            line_idx,
                            line_str,
                            role,
                            measured_cells,
                            &table_metrics[tid],
                            editable_row_idx,
                            body_idx,
                            y,
                        );
                        y += vrow.height;
                        rows.push(vrow);
                        if *is_last_row {
                            if let Some(m) = table_metrics.get_mut(tid) {
                                m.bottom_y = y;
                            }
                            y += TABLE_BOTTOM_GAP;
                        }
                        continue;
                    }
                }
            }

            while code_blk_cursor < code_blocks.len() && code_blocks[code_blk_cursor].close_line < line_idx {
                code_blk_cursor += 1;
            }
            let active_code_blk = code_blocks.get_mut(code_blk_cursor).filter(|blk| line_idx >= blk.open_line);
            let ranges = if let Some(wrap) = cached {
                let end = wrap.first.get(line_idx + 1).copied().unwrap_or(wrap.ranges.len());
                (!wrap.dirty.contains(&line_idx)).then(|| &wrap.ranges[wrap.first[line_idx]..end])
            } else if reuse_lines
                && matches!(
                    kind,
                    LineKind::Paragraph
                        | LineKind::Empty
                        | LineKind::Heading { .. }
                        | LineKind::BulletItem { .. }
                        | LineKind::TaskItem { .. }
                        | LineKind::OrderedItem { .. }
                        | LineKind::Quote { .. }
                        | LineKind::CodeBlockLine { .. }
                        | LineKind::CalloutBody { .. }
                        | LineKind::FrontmatterLine { .. }
                )
            {
                let can_reuse = |i: usize| {
                    // 折叠时的占位行覆盖整行原文，展开时需要重新折行。
                    if self.layout.rows[self.layout.line_first_row[i]].height <= 0.0 {
                        return false;
                    }
                    // 跨过行号位数边界时，旧代码行的可用折行宽度会变化。
                    if let Some(blk) = &active_code_blk
                        && self.typography.code_word_wrap
                        && blk.gutter_w > 0.0
                    {
                        return self.code_block_at_line(i).is_some_and(|old| old.gutter_w == blk.gutter_w);
                    }
                    true
                };
                // 结构变化时已重新分类，按原行号或距文末的行数定位内容和样式都未变的行。
                let old = if same_text {
                    Some(line_idx).filter(|&i| can_reuse(i))
                } else {
                    let old_count = self.layout.line_texts.len();
                    let shifted = old_count.checked_sub(line_count - line_idx).filter(|&i| i != line_idx);
                    [Some(line_idx), shifted].into_iter().flatten().find(|&i| {
                        self.layout.line_texts.get(i) == Some(line_str)
                            && self.layout.line_kinds[i] == *kind
                            && can_reuse(i)
                    })
                };
                old.map(|i| {
                    let start = self.layout.line_first_row[i];
                    let end = self.layout.line_first_row.get(i + 1).copied().unwrap_or(self.layout.rows.len());
                    reused.clear();
                    reused.extend(self.layout.rows[start..end].iter().map(|row| row.byte_range.clone()));
                    reused.as_slice()
                })
            } else {
                None
            };
            let unwrapped = 0..line_str.len();
            let ranges = ranges.or_else(|| {
                (matches!(kind, LineKind::Paragraph) && paragraph_fit.fits(fonts, line_str, content_w))
                    .then(|| std::slice::from_ref(&unwrapped))
            });
            let row_start_idx = rows.len();
            y = self.append_text_line_rows(
                fonts,
                line_idx,
                kind,
                line_str,
                content_x,
                content_w,
                y,
                &mut rows,
                ranges,
                active_code_blk.as_deref(),
            );
            if let Some(blk) = active_code_blk {
                if line_idx == blk.open_line {
                    blk.top_y = rows[row_start_idx].y;
                    blk.header_h = rows[row_start_idx].height;
                }
                if let Some(last_r) = rows.last() {
                    blk.bottom_y = last_r.y + last_r.height;
                }
            }
        }

        if self.layout.doc_id != self.buffer.doc_id() || (same_text && self.layout.mode != self.mode) {
            self.remember_wrap();
        } else if !same_text {
            // 编辑元数据可能改变整个文首的分类，已删除的围栏也无法再从新行分类中识别。
            let was_yaml = matches!(self.layout.line_kinds.first(), Some(LineKind::FrontmatterFence { .. }));
            let is_yaml = matches!(line_kinds.first(), Some(LineKind::FrontmatterFence { .. }));
            let old_kind = self.buffer.single_line_edit_since(self.outline_version).and_then(|line| self.layout.line_kinds.get(line));
            if was_yaml != is_yaml || matches!(old_kind, Some(LineKind::CodeFence { .. } | LineKind::FrontmatterFence { .. })) {
                self.outline_version = 0;
            }
        }
        // Prune stale code_scroll_x entries for code blocks that no longer exist or no longer overflow.
        self.code_scroll_x.retain(|open_line, sx| {
            code_blocks
                .binary_search_by_key(open_line, |b| b.open_line)
                .ok()
                .is_some_and(|i| {
                    let max_sx = code_blocks[i].max_scroll_x();
                    *sx = sx.clamp(0.0, max_sx);
                    *sx > 0.01
                })
        });
        let reveal_code_caret = self.layout.mode != self.mode || self.layout.code_word_wrap != self.typography.code_word_wrap || self.layout.code_line_numbers != self.typography.code_line_numbers;
        self.ime_caret_cache = None;
        self.last_table_focus = None;
        self.layout = LayoutCache {
            doc_id: self.buffer.doc_id(),
            doc_version: self.buffer.version(),
            mode: self.mode,
            viewport_w,
            scale_factor: scale,
            font_scale: self.font_scale,
            column_width: self.typography.column_width,
            line_spacing: self.typography.line_spacing,
            code_block_style: self.typography.code_block_style,
            code_word_wrap: self.typography.code_word_wrap,
            code_line_numbers: self.typography.code_line_numbers,
            font_rev,
            active_special_block,
            special_blocks,
            content_x,
            content_w,
            total_height: y + BOTTOM_PADDING,
            line_kinds,
            line_texts,
            tables,
            table_metrics,
            code_blocks,
            rows,
            line_first_row,
        };
        if reveal_code_caret {
            self.scroll_code_caret_into_view(fonts);
        }
        self.bump_paint();
    }

    #[allow(clippy::too_many_arguments)]
    fn append_text_line_rows(
        &self,
        fonts: &FontSystem,
        line_idx: usize,
        kind: &LineKind,
        line_str: &str,
        content_x: f32,
        content_w: f32,
        mut y: f32,
        out: &mut Vec<VisualRow>,
        cached: Option<&[Range<usize>]>,
        code_blk: Option<&CodeBlockMetrics>,
    ) -> f32 {
        let (font, extra_top, extra_bottom, indent_px, line_spacing) = self.line_typography(kind);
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
            LineKind::CodeFence { opening: true, .. }
                if self.mode == EditorMode::LivePreview && code_blk.is_some() =>
            {
                (34.0 * self.font_scale).round().max(30.0)
            }
            LineKind::CodeFence { opening: false, .. }
                if self.mode == EditorMode::LivePreview && code_blk.is_some() =>
            {
                18.0
            }
            _ => (raw_h * line_spacing).ceil(),
        };
        let baseline = ((row_h - raw_h) * 0.5 + metrics.ascent).round();

        let (text_x, wrap_width, skip_wrap) = if let Some(blk) = code_blk
            && self.mode == EditorMode::LivePreview
        {
            let card_x = content_x - 10.0;
            match kind {
                LineKind::CodeBlockLine { .. } => {
                    let tx = card_x + blk.gutter_w + 16.0;
                    (tx, blk.viewport_w.max(font.size), !self.typography.code_word_wrap)
                }
                LineKind::CodeFence { opening: true, .. } => {
                    let tx = if self.typography.code_block_style == crate::theme::CodeBlockStyle::MacWindow {
                        card_x + 76.0
                    } else {
                        card_x + 14.0
                    };
                    let max_w = ((content_x + content_w + 10.0) - tx - 72.0).max(font.size);
                    (tx, max_w, true)
                }
                LineKind::CodeFence { opening: false, .. } => {
                    let tx = card_x + 16.0;
                    (tx, blk.viewport_w.max(font.size), true)
                }
                _ => (content_x + indent_px, (content_w - indent_px).max(font.size), false),
            }
        } else {
            let tx = content_x + indent_px;
            let right_pad = match kind {
                LineKind::CodeBlockLine { .. } | LineKind::MathBlockLine { .. } => 18.0,
                LineKind::CalloutHeader { kind: ckind, .. }
                    if self.mode == EditorMode::LivePreview =>
                {
                    fonts.measure(font, ckind.icon_glyph()) + 8.0
                }
                _ => 0.0,
            };
            (tx, (content_w - indent_px - right_pad).max(font.size), false)
        };

        let hanging_prefix = if self.mode == EditorMode::LivePreview {
            line_prefix_bytes(kind).min(line_str.len())
        } else {
            0
        };

        if skip_wrap {
            out.push(VisualRow {
                line_idx,
                byte_range: 0..line_str.len(),
                y,
                height: row_h,
                baseline,
                text_x,
                font,
                is_first_of_line: true,
                hanging_prefix_bytes: 0,
                table_row: None,
                special: None,
            });
            y += row_h;
            return y + extra_bottom;
        }

        let measured;
        let wrapped = match cached {
            Some(ranges) => ranges,
            None => {
                measured = wrap_line(fonts, font, line_str, hanging_prefix, wrap_width);
                &measured
            }
        };
        for (sub_idx, range) in wrapped.iter().cloned().enumerate() {
            out.push(VisualRow {
                line_idx,
                byte_range: range,
                y,
                height: row_h,
                baseline,
                text_x,
                font,
                is_first_of_line: sub_idx == 0,
                hanging_prefix_bytes: if sub_idx == 0 { hanging_prefix } else { 0 },
                table_row: None,
                special: None,
            });
            y += row_h;
        }

        y + extra_bottom
    }

    /// 仅在排版约束未变且已知编辑范围时尝试局部排版。
    fn try_incremental_layout(
        &mut self,
        fonts: &FontSystem,
        viewport_w: f32,
        scale: f32,
        font_rev: u64,
        desired_special: Option<usize>,
    ) -> bool {
        if self.layout.doc_id != self.buffer.doc_id()
            || self.layout.mode != self.mode
            || (self.layout.viewport_w - viewport_w).abs() >= 0.5
            || (self.layout.scale_factor - scale).abs() >= 0.01
            || (self.layout.font_scale - self.font_scale).abs() >= 0.005
            || self.layout.column_width != self.typography.column_width
            || self.layout.line_spacing != self.typography.line_spacing
            || self.layout.code_block_style != self.typography.code_block_style
            || self.layout.code_word_wrap != self.typography.code_word_wrap
            || self.layout.code_line_numbers != self.typography.code_line_numbers
            || self.layout.font_rev != font_rev
        {
            return false;
        }

        let Some(edit_line) = self.buffer.single_line_edit_since(self.layout.doc_version) else {
            return self.buffer.line_edit_since(self.layout.doc_version).is_some_and(|(first, old, new)| self.rewrap_paragraphs(fonts, first, old, new));
        };
        let line_count = self.buffer.line_count();
        if line_count != self.layout.line_texts.len() || edit_line >= self.layout.line_kinds.len() {
            return false;
        }

        if self.layout.active_special_block != desired_special {
            return false;
        }

        // Fast path for edits inside a visual GFM table cell: update ONLY this table (or just
        // this single row in O(1)) instead of re-laying out the whole document!
        if matches!(
            self.layout.line_kinds.get(edit_line),
            Some(LineKind::TableRow { .. })
        ) {
            return self.try_incremental_table_line_layout(fonts, edit_line);
        }

        // A neighbouring paragraph without a pipe cannot become a table row.
        // A newly typed pipe is already handled by the structural fallback below.
        if self.layout.line_texts[edit_line].contains('|')
            && (edit_line.checked_sub(1).is_some_and(|i| matches!(self.layout.line_kinds[i], LineKind::TableRow { .. }))
                || matches!(self.layout.line_kinds.get(edit_line + 1), Some(LineKind::TableRow { .. })))
        {
            return false;
        }

        let new_str = self.buffer.line_text(edit_line);
        let trimmed = new_str.trim();
        let old_kind = &self.layout.line_kinds[edit_line];
        let keep_setext = old_kind.is_setext_title()
            && new_str.starts_with(|c: char| c.is_alphabetic() || c.is_ascii_digit())
            && !new_str.trim_start_matches(|c: char| c.is_ascii_digit()).starts_with(['.', ')'])
            && !new_str.contains('|')
            && matches!(classify_non_code_line(&new_str), LineKind::Paragraph);
        if !keep_setext && self.touches_setext(edit_line, edit_line + 1) {
            return false;
        }
        if self.forms_frontmatter(edit_line..edit_line + 1, std::slice::from_ref(&new_str)) {
            return false;
        }

        let new_kind = match old_kind {
            LineKind::Heading { .. } if keep_setext => old_kind.clone(),
            LineKind::CodeBlockLine { lang } if !lang.eq_ignore_ascii_case("mermaid") => {
                if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
                    return false;
                }
                old_kind.clone()
            }
            LineKind::CalloutBody { kind, is_last, .. } => {
                if !trimmed.starts_with('>') || trimmed.contains("[!") {
                    return false;
                }
                let prefix_bytes = new_str
                    .find('>')
                    .map(|p| {
                        let after = p + 1;
                        if new_str.as_bytes().get(after) == Some(&b' ') {
                            after + 1
                        } else {
                            after
                        }
                    })
                    .unwrap_or(0);
                LineKind::CalloutBody {
                    kind: *kind,
                    prefix_bytes,
                    is_last: *is_last,
                }
            }
            LineKind::FrontmatterLine { .. } => {
                // 仅修改冒号后的值不改变 YAML 判定，键名、缩进及列表项变化需重新分类。
                let Some((key, value)) = new_str.split_once(':') else {
                    return false;
                };
                if self.layout.line_texts[edit_line].split_once(':').map(|(k, _)| k) != Some(key) {
                    return false;
                }
                LineKind::FrontmatterLine { key: key.trim().to_owned(), value: value.trim().to_owned() }
            }
            LineKind::Empty
            | LineKind::Paragraph
            | LineKind::Heading { .. }
            | LineKind::Quote { .. }
            | LineKind::BulletItem { .. }
            | LineKind::TaskItem { .. }
            | LineKind::OrderedItem { .. }
            | LineKind::Rule => {
                // Any potential multi-line / structural syntax trigger falls back to full layout.
                if trimmed.starts_with("```")
                    || trimmed.starts_with("~~~")
                    || trimmed.starts_with("$$")
                    || trimmed == "..."
                    || new_str.contains('|')
                    || (trimmed.starts_with('>')
                        && (trimmed.contains("[!")
                            || edit_line
                                .checked_sub(1)
                                .and_then(|p| self.layout.line_kinds.get(p))
                                .is_some_and(|k| {
                                    matches!(
                                        k,
                                        LineKind::CalloutHeader { .. }
                                            | LineKind::CalloutBody { .. }
                                    )
                                })))
                    || (edit_line == 0 && trimmed == "---")
                    || (!trimmed.is_empty()
                        && trimmed
                            .bytes()
                            .all(|b| matches!(b, b'-' | b':' | b'=' | b' ' | b'\t')))
                {
                    return false;
                }
                let classified = classify_non_code_line(&new_str);
                if matches!(classified, LineKind::Image { .. }) {
                    return false;
                }
                classified
            }
            _ => return false,
        };

        let old_start = self.layout.line_first_row[edit_line];
        let old_end = self
            .layout
            .line_first_row
            .get(edit_line + 1)
            .copied()
            .unwrap_or(self.layout.rows.len());
        if old_start >= old_end {
            return false;
        }

        let (_, old_extra_top, old_extra_bottom, _, _) = self.line_typography(old_kind);
        let slot_start_y = self.layout.rows[old_start].y - old_extra_top;
        let old_last = &self.layout.rows[old_end - 1];
        let old_slot_end_y = old_last.y + old_last.height + old_extra_bottom;

        let mut new_rows = Vec::with_capacity(old_end - old_start + 1);
        // Only reuse a row boundary within exactly the same typography and indentation.
        let changed_wrap = (new_str.len() > 4096 && *old_kind == new_kind
            && matches!(new_kind, LineKind::Paragraph | LineKind::Heading { .. }
                | LineKind::Quote { .. } | LineKind::BulletItem { .. }
                | LineKind::OrderedItem { .. } | LineKind::TaskItem { .. }))
            .then(|| {
                let first = &self.layout.rows[old_start];
                let (_, _, _, indent, _) = self.line_typography(old_kind);
                super::inline::rewrap_changed_line(
                    fonts, &new_str, first.hanging_prefix_bytes,
                    (self.layout.content_w - indent).max(first.font.size),
                    &self.layout.line_texts[edit_line], &self.layout.rows[old_start..old_end],
                    self.buffer.replacement_in_line(self.layout.doc_version),
                )
            });
        let new_slot_end_y = self.append_text_line_rows(
            fonts,
            edit_line,
            &new_kind,
            &new_str,
            self.layout.content_x,
            self.layout.content_w,
            slot_start_y,
            &mut new_rows,
            changed_wrap.as_deref(),
            self.code_block_at_line(edit_line),
        );

        let dy = new_slot_end_y - old_slot_end_y;
        let old_count = old_end - old_start;
        let new_count = new_rows.len();

        let tail_start = if new_count == old_count {
            for (dst, src) in self.layout.rows[old_start..old_end]
                .iter_mut()
                .zip(new_rows)
            {
                *dst = src;
            }
            old_end
        } else {
            let delta = new_count as isize - old_count as isize;
            self.layout.rows.splice(old_start..old_end, new_rows);
            for first in &mut self.layout.line_first_row[edit_line + 1..] {
                *first = (*first as isize + delta) as usize;
            }
            (old_end as isize + delta) as usize
        };

        if dy.abs() > 0.0001 {
            for row in &mut self.layout.rows[tail_start..] {
                row.y += dy;
            }
            for (table, metrics) in self
                .layout
                .tables
                .iter()
                .zip(&mut self.layout.table_metrics)
            {
                if table.header_line > edit_line {
                    metrics.top_y += dy;
                    metrics.bottom_y += dy;
                }
            }
            for blk in &mut self.layout.code_blocks {
                if blk.open_line > edit_line {
                    blk.top_y += dy;
                    blk.bottom_y += dy;
                } else if edit_line >= blk.open_line && edit_line <= blk.close_line {
                    blk.bottom_y += dy;
                }
            }
            self.layout.total_height += dy;
        }

        for cache in &mut self.recent_wraps {
            if cache.doc_id == self.layout.doc_id && cache.doc_version == self.layout.doc_version
                && cache.mode != self.mode
            {
                cache.doc_version = self.buffer.version();
                cache.dirty = if cache.dirty.is_empty() {
                    edit_line..edit_line + 1
                } else {
                    cache.dirty.start.min(edit_line)..cache.dirty.end.max(edit_line + 1)
                };
            }
        }
        self.layout.line_texts[edit_line] = new_str;
        self.layout.line_kinds[edit_line] = new_kind;
        if let Some(blk_idx) = self.code_block_index_at_line(edit_line) {
            self.refresh_code_block(fonts, blk_idx, edit_line, 1, 1);
        }
        self.layout.doc_version = self.buffer.version();
        self.bump_paint();
        true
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
            LineKind::CodeFence { opening, .. } => {
                if *opening {
                    (Font::mono(code), 10.0, 8.0, 10.0, 1.45)
                } else {
                    (Font::mono(code), 4.0, 10.0, 10.0, 1.2)
                }
            }
            LineKind::MathFence { opening, .. } => {
                if *opening {
                    (Font::mono(code), 6.0, 0.0, 10.0, 1.45)
                } else {
                    (Font::mono(code), 0.0, 6.0, 10.0, 1.2)
                }
            }
            LineKind::CodeBlockLine { .. } => (Font::mono(code), 0.0, 0.0, 10.0, 1.58),
            LineKind::MathBlockLine { .. } => (Font::mono(code), 0.0, 0.0, 10.0, 1.5),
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

        // Hit-test directly into the exact clicked GFM table cell and wrapped line/character!
        if self.mode == EditorMode::LivePreview
            && let LineKind::TableRow {
                table_id,
                role,
                cells,
                alignments,
                ..
            } = kind
            && *role != TableRowKind::Separator
        {
            return self.table_hit_test_row(
                fonts, row, line_text, line_start, *table_id, role, cells, alignments, local_x,
                local_y,
            );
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
        if self.mode == EditorMode::LivePreview && row.mermaid().is_some() {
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
            && let Some(math_vis) = row.display_math()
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
        if self.mode == EditorMode::LivePreview && row.image().is_some() {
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

        let scroll_x = if self.mode == EditorMode::LivePreview
            && matches!(kind, LineKind::CodeBlockLine { .. })
            && !self.typography.code_word_wrap
        {
            self.code_block_at_line(row.line_idx)
                .map_or(0.0, |blk| self.code_block_scroll_x(blk.open_line))
        } else {
            0.0
        };
        let rel_x = (local_x - row.text_x + scroll_x).max(0.0);
        let rel_byte = fonts.index_at(row.font, slice, TextDirection::Ltr, rel_x);
        line_start + row.byte_range.start + rel_byte
    }

    fn find_caret_row(&self) -> Option<(&VisualRow, usize)> {
        let (caret_line, caret_col) = self.buffer.byte_to_line_col(self.buffer.caret());
        let index = self.visual_row_index(caret_line, caret_col)?;
        Some((&self.layout.rows[index], caret_col))
    }

    pub(super) fn compute_ime_caret_rect(&self, fonts: &FontSystem) -> Option<Rect> {
        let (row, caret_col) = self.find_caret_row()?;
        let line_text = &self.layout.line_texts[row.line_idx];
        let kind = &self.layout.line_kinds[row.line_idx];

        // 矩形选区的预编辑位置取左上格，实际光标可能落在另一行。
        if let Some(cell) = self.active_editing_table_cell() {
            let cell_row = &self.layout.rows[self.layout.line_first_row[cell.line_idx]];
            return self.table_ime_caret_rect(fonts, cell_row, &cell, caret_col);
        }

        if self.mode == EditorMode::LivePreview && row.image().is_some() {
            let local_caret = caret_col.min(line_text.len());
            let mut x =
                row.text_x + fonts.caret_x(row.font, line_text, TextDirection::Ltr, local_caret);
            if !self.preedit.is_empty() {
                let before = match &self.preedit_cursor {
                    Some(cursor) => &self.preedit[..cursor.end.min(self.preedit.len())],
                    None => &self.preedit,
                };
                x += fonts.measure(row.font, before);
            }
            let bar_y = row.y + row.height - IMAGE_SOURCE_BAR_H - 2.0 - self.scroll_y;
            return Some(Rect::new(x, bar_y, 2.0, IMAGE_SOURCE_BAR_H));
        }

        if self.mode == EditorMode::LivePreview
            && let Some(math_vis) = row.display_math()
            && math_vis.single_line
        {
            let local_caret = caret_col.min(line_text.len());
            let mut x =
                row.text_x + fonts.caret_x(row.font, line_text, TextDirection::Ltr, local_caret);
            if !self.preedit.is_empty() {
                let before = match &self.preedit_cursor {
                    Some(cursor) => &self.preedit[..cursor.end.min(self.preedit.len())],
                    None => &self.preedit,
                };
                x += fonts.measure(row.font, before);
            }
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
            let scroll_x = if self.mode == EditorMode::LivePreview
                && matches!(kind, LineKind::CodeBlockLine { .. })
                && !self.typography.code_word_wrap
            {
                self.code_block_at_line(row.line_idx)
                    .map_or(0.0, |blk| self.code_block_scroll_x(blk.open_line))
            } else {
                0.0
            };
            row.text_x - scroll_x
                + fonts.caret_x(row.font, slice, TextDirection::Ltr, local_caret)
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

    pub(super) fn code_block_index_at_line(&self, line_idx: usize) -> Option<usize> {
        let pos = self
            .layout
            .code_blocks
            .partition_point(|b| b.close_line < line_idx);
        let blk = self.layout.code_blocks.get(pos)?;
        if line_idx >= blk.open_line && line_idx <= blk.close_line {
            Some(pos)
        } else {
            None
        }
    }

    pub(super) fn code_block_at_line(&self, line_idx: usize) -> Option<&CodeBlockMetrics> {
        self.code_block_index_at_line(line_idx)
            .map(|i| &self.layout.code_blocks[i])
    }

    pub(super) fn code_block_at_doc_y(&self, doc_y: f32) -> Option<&CodeBlockMetrics> {
        let pos = self
            .layout
            .code_blocks
            .partition_point(|b| b.bottom_y <= doc_y);
        let blk = self.layout.code_blocks.get(pos)?;
        if doc_y >= blk.top_y && doc_y <= blk.bottom_y {
            Some(blk)
        } else {
            None
        }
    }

    pub(super) fn code_block_scroll_x(&self, open_line: usize) -> f32 {
        self.code_scroll_x.get(&open_line).copied().unwrap_or(0.0)
    }

    /// Keeps the horizontal scroll offset of a non-wrapping code block tracking the caret.
    pub(super) fn scroll_code_caret_into_view(&mut self, fonts: &FontSystem) {
        if self.mode != EditorMode::LivePreview || self.typography.code_word_wrap {
            return;
        }
        let Some((row, caret_col)) = self.find_caret_row() else {
            return;
        };
        if !matches!(
            self.layout.line_kinds.get(row.line_idx),
            Some(LineKind::CodeBlockLine { .. })
        ) {
            return;
        }
        let Some(blk) = self.code_block_at_line(row.line_idx) else {
            return;
        };
        let open_line = blk.open_line;
        let viewport_w = blk.viewport_w;
        let max_sx = blk.max_scroll_x();
        if max_sx <= 0.5 {
            self.code_scroll_x.remove(&open_line);
            return;
        }
        let line_text = &self.layout.line_texts[row.line_idx];
        let local_caret = caret_col
            .saturating_sub(row.byte_range.start)
            .min(row.byte_range.len());
        let slice = &line_text[row.byte_range.clone()];
        let caret_rel_x = fonts.caret_x(row.font, slice, TextDirection::Ltr, local_caret);
        let cur = self.code_scroll_x.get(&open_line).copied().unwrap_or(0.0);
        let margin = 28.0;
        let mut next = cur;
        if caret_rel_x < cur + margin {
            next = (caret_rel_x - margin).max(0.0);
        } else if caret_rel_x > cur + viewport_w - margin {
            next = (caret_rel_x - viewport_w + margin).min(max_sx);
        }
        next = next.clamp(0.0, max_sx);
        if (next - cur).abs() > 0.5 {
            if next <= 0.01 {
                self.code_scroll_x.remove(&open_line);
            } else {
                self.code_scroll_x.insert(open_line, next);
            }
            self.bump_paint();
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

    /// Changing a paragraph boundary can turn multiple adjacent lines into
    /// a heading, including when typing immediately above an isolated marker.
    fn touches_setext(&self, first: usize, end: usize) -> bool {
        let layout = &self.layout;
        layout.line_kinds[first.saturating_sub(1)..(end + 1).min(layout.line_kinds.len())]
            .iter().any(LineKind::is_setext_title)
            || layout.line_texts.get(end).is_some_and(|s| crate::markdown::is_setext_marker(s))
    }

    /// 普通段落、列表、引用、代码块与 ATX 标题拆行或合并后只测量受影响的行，结构语法及相邻块边界交给完整排版。
    fn rewrap_paragraphs(&mut self, fonts: &FontSystem, first: usize, old: usize, new: usize) -> bool {
        let layout = &self.layout;
        let end = first + old;
        if layout.active_special_block.is_some() || old.max(new) > 32 || self.touches_setext(first, end) {
            return false;
        }
        let around = first.saturating_sub(1)..(end + 1).min(layout.line_kinds.len());
        let is_code_block_edit = layout.line_kinds[first..end].iter().all(|kind| {
            matches!(kind, LineKind::CodeBlockLine { lang } if !lang.eq_ignore_ascii_case("mermaid"))
        });
        let code_idx = self.code_block_index_at_line(first).filter(|_| is_code_block_edit);
        let code_block = code_idx.map(|idx| &layout.code_blocks[idx]);
        if let Some(blk) = code_block && blk.gutter_w > 0.0 {
            let count = blk.line_states.len();
            if count.max(10).ilog10() != (count - old + new).max(10).ilog10() {
                return false;
            }
        }
        let is_plain_flow_edit = !is_code_block_edit
            && layout.line_kinds[around].iter().all(|kind| {
                matches!(
                    kind,
                    LineKind::Paragraph
                        | LineKind::Empty
                        | LineKind::Heading { .. }
                        | LineKind::BulletItem { .. }
                        | LineKind::TaskItem { .. }
                        | LineKind::OrderedItem { .. }
                        | LineKind::Quote { .. }
                )
            });
        if !is_plain_flow_edit && code_block.is_none() {
            return false;
        }
        let mut texts = Vec::with_capacity(new);
        let mut kinds = Vec::with_capacity(new);
        let mut starts = Vec::with_capacity(new);
        let mut rows = Vec::with_capacity(new);
        let start_row = layout.line_first_row[first];
        let end_row = layout.line_first_row.get(end).copied().unwrap_or(layout.rows.len());
        let (_, top, _, _, _) = self.line_typography(&layout.line_kinds[first]);
        let (_, _, bottom, _, _) = self.line_typography(&layout.line_kinds[end - 1]);
        let mut y = layout.rows[start_row].y - top;
        for line in first..first + new {
            let text = self.buffer.line_text(line);
            let trimmed = text.trim();
            let kind = if let Some(blk) = code_block {
                if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
                    return false;
                }
                LineKind::CodeBlockLine { lang: blk.lang.clone() }
            } else {
                if text.contains('|')
                    || trimmed.starts_with("```")
                    || trimmed.starts_with("~~~")
                    || trimmed.starts_with("$$")
                    || trimmed == "..."
                    || (trimmed.starts_with('>') && trimmed.contains("[!"))
                    || (line == 0 && trimmed == "---")
                    || (!trimmed.is_empty()
                        && trimmed
                            .bytes()
                            .all(|b| matches!(b, b'-' | b':' | b'=' | b' ' | b'\t')))
                {
                    return false;
                }
                let classified = classify_non_code_line(&text);
                if !matches!(
                    classified,
                    LineKind::Paragraph
                        | LineKind::Empty
                        | LineKind::Heading { .. }
                        | LineKind::BulletItem { .. }
                        | LineKind::TaskItem { .. }
                        | LineKind::OrderedItem { .. }
                        | LineKind::Quote { .. }
                ) {
                    return false;
                }
                classified
            };
            starts.push(start_row + rows.len());
            y = self.append_text_line_rows(fonts, line, &kind, &text, layout.content_x, layout.content_w, y, &mut rows, None, code_block);
            texts.push(text);
            kinds.push(kind);
        }

        if self.forms_frontmatter(first..end, &texts) {
            return false;
        }
        let line_delta = new as isize - old as isize;
        let row_delta = rows.len() as isize - (end_row - start_row) as isize;
        let tail = start_row + rows.len();
        let last = &layout.rows[end_row - 1];
        let dy = y - (last.y + last.height + bottom);
        let layout = &mut self.layout;
        layout.rows.splice(start_row..end_row, rows);
        layout.line_first_row.splice(first..end, starts);
        layout.line_texts.splice(first..end, texts);
        layout.line_kinds.splice(first..end, kinds);
        for start in &mut layout.line_first_row[first + new..] {
            *start = start.checked_add_signed(row_delta).unwrap();
        }
        for row in &mut layout.rows[tail..] {
            row.line_idx = row.line_idx.checked_add_signed(line_delta).unwrap();
            row.y += dy;
        }
        for block in &mut layout.special_blocks {
            if block.open_line >= end {
                block.open_line = block.open_line.checked_add_signed(line_delta).unwrap();
                block.close_line = block.close_line.checked_add_signed(line_delta).unwrap();
            }
        }
        for blk in &mut layout.code_blocks {
            if blk.open_line >= end {
                blk.open_line = blk.open_line.checked_add_signed(line_delta).unwrap();
                blk.close_line = blk.close_line.checked_add_signed(line_delta).unwrap();
                blk.top_y += dy;
                blk.bottom_y += dy;
            }
        }
        if let Some(idx) = code_idx {
            let blk = &mut layout.code_blocks[idx];
            blk.close_line = blk.close_line.checked_add_signed(line_delta).unwrap();
            blk.bottom_y += dy;
        }
        if line_delta != 0 && !self.code_scroll_x.is_empty() {
            self.code_scroll_x = self
                .code_scroll_x
                .drain()
                .map(|(open, sx)| {
                    let next = if open >= end {
                        open.checked_add_signed(line_delta).unwrap()
                    } else {
                        open
                    };
                    (next, sx)
                })
                .collect();
        }
        for table in &mut layout.tables {
            if table.header_line >= end {
                table.header_line = table.header_line.checked_add_signed(line_delta).unwrap();
                table.separator_line = table.separator_line.checked_add_signed(line_delta).unwrap();
                table.last_line = table.last_line.checked_add_signed(line_delta).unwrap();
                if let Some(metrics) = layout.table_metrics.get_mut(table.table_id) {
                    for line in &mut metrics.editable_lines {
                        *line = line.checked_add_signed(line_delta).unwrap();
                    }
                    metrics.top_y += dy;
                    metrics.bottom_y += dy;
                }
            }
        }
        layout.total_height += dy;
        layout.doc_version = self.buffer.version();
        if let Some(idx) = code_idx {
            self.refresh_code_block(fonts, idx, first, old, new);
        }
        self.bump_paint();
        true
    }

    /// 在指定逻辑行的折行区间内查找光标，软换行的边界归入下一行。
    pub(super) fn visual_row_index(&self, line: usize, byte: usize) -> Option<usize> {
        let first = *self.layout.line_first_row.get(line)?;
        let end = self.layout.line_first_row.get(line + 1).copied().unwrap_or(self.layout.rows.len());
        let rows = &self.layout.rows[first..end];
        let offset = rows.partition_point(|row| row.byte_range.end <= byte);
        Some(first + offset.min(rows.len() - 1))
    }

    /// 沿视觉行或视口高度上下移动。翻页后若光标已在视口内，就保留翻页后的滚动位置。
    pub(super) fn move_visual(&mut self, fonts: &FontSystem, down: bool, page: bool, extend: bool) -> bool {
        if self.layout.doc_id != self.buffer.doc_id() || self.layout.doc_version != self.buffer.version() {
            self.buffer.move_vertical(if down { 1 } else { -1 }, extend);
            self.preferred_x = None;
            return true;
        }
        let Some((current, _)) = self.find_caret_row() else {
            return false;
        };
        let goal = self.preferred_x.or_else(|| self.compute_ime_caret_rect(fonts).map(|rect| rect.x)).unwrap_or(current.text_x);
        let height = self.viewport_size.1;
        let step = if page { height } else { 0.0 };
        let center = current.y + current.height * 0.5;
        let rows = &self.layout.rows;
        let target = if down {
            let y = (center + step).max(current.y + current.height);
            let start = rows.partition_point(|row| row.y + row.height <= y);
            rows[start..].iter().find(|row| row.height > 0.0)
        } else {
            let y = (center - step).min(current.y);
            let end = rows.partition_point(|row| row.y < y);
            rows[..end].iter().rev().find(|row| row.height > 0.0)
        };
        self.preferred_x = Some(goal);
        let Some(row) = target else {
            self.buffer.set_caret(if down { self.buffer.len_bytes() } else { 0 }, extend);
            if !extend && self.mode == EditorMode::LivePreview {
                self.clamp_caret_past_prefix();
            }
            return true;
        };
        let line = self.buffer.line_content_byte_range(row.line_idx);
        let y = row.y + row.height * 0.5;
        let mut byte = if row.mermaid().is_some() || row.display_math().is_some_and(|math| !math.single_line) {
            // 键盘先落在块首，避免点击卡片的展开逻辑把光标送回原来的源码行。
            line.end
        } else {
            self.hit_test(fonts, goal, y - self.scroll_y)
        };
        if !self.is_last_row_of_line(row) && byte == line.start + row.byte_range.end {
            // 短折行的末端与下一行共享偏移，退到最后一个完整字符前，避免跳过该行。
            let text = &self.layout.line_texts[row.line_idx];
            byte = line.start + text.floor_char_boundary(row.byte_range.end - 1);
        }
        self.buffer.set_caret(byte, extend);
        if page {
            self.scroll_y = (self.scroll_y + if down { height } else { -height }).clamp(0.0, self.max_scroll());
            return self.typography.typewriter_mode || y < self.scroll_y || y >= self.scroll_y + height;
        }
        true
    }

    /// 移除已切回的文稿，按最近切出顺序淘汰旧记录，所有折行数组共用原有内存上限。
    fn remember_wrap(&mut self) {
        const BUDGET: usize = 2 * 1024 * 1024;
        const MAX_DOCS: usize = 4;
        self.recent_wraps.retain(|wrap| {
            let mounted = wrap.doc_id == self.buffer.doc_id()
                && (wrap.mode == self.mode || wrap.doc_version != self.buffer.version());
            let replaced = wrap.doc_id == self.layout.doc_id
                && (wrap.mode == self.layout.mode || wrap.doc_version != self.layout.doc_version);
            !mounted && !replaced
        });
        let layout = &mut self.layout;
        let bytes = layout.line_first_row.capacity() * size_of::<usize>() + layout.rows.len() * size_of::<Range<usize>>();
        if layout.doc_version == 0 || bytes > BUDGET {
            return;
        }
        let mut available = BUDGET - bytes;
        let mut keep = 0;
        for wrap in self.recent_wraps.iter().rev().take(MAX_DOCS - 1) {
            let size = wrap.first.capacity() * size_of::<usize>() + wrap.ranges.capacity() * size_of::<Range<usize>>();
            if size > available {
                break;
            }
            available -= size;
            keep += 1;
        }
        self.recent_wraps.drain(..self.recent_wraps.len() - keep);
        self.recent_wraps.push(WrapCache {
            doc_id: layout.doc_id,
            doc_version: layout.doc_version,
            mode: layout.mode,
            content_w: layout.content_w,
            font_scale: layout.font_scale,
            scale_factor: layout.scale_factor,
            code_block_style: layout.code_block_style,
            code_word_wrap: layout.code_word_wrap,
            code_line_numbers: layout.code_line_numbers,
            font_rev: layout.font_rev,
            first: std::mem::take(&mut layout.line_first_row),
            dirty: 0..0,
            ranges: layout.rows.iter().map(|row| row.byte_range.clone()).collect(),
            active_special_block: layout.active_special_block,
        });
    }

    /// 文首原为分隔线时，检查局部编辑是否让它变成 YAML 起始标记。
    fn forms_frontmatter(&self, old: Range<usize>, replacement: &[String]) -> bool {
        if self.layout.line_kinds[0] != LineKind::Rule {
            return false;
        }
        let texts = &self.layout.line_texts;
        let lines = texts[..old.start].iter().chain(replacement).chain(&texts[old.end..]);
        crate::markdown::frontmatter_end(lines.map(String::as_str)).is_some()
    }

    /// 同步改动行的词法状态和宽度，最长行缩短时收回多余的横向滚动距离。
    fn refresh_code_block(&mut self, fonts: &FontSystem, idx: usize, first: usize, old: usize, new: usize) {
        let blk = &mut self.layout.code_blocks[idx];
        let code_font = (self.mode == EditorMode::LivePreview && !self.typography.code_word_wrap).then(|| Font::mono(CODE_FONT_SIZE * self.font_scale));
        blk.update_lines(&self.layout.line_texts, first, old, new, fonts, code_font);
        if let Some(sx) = self.code_scroll_x.get_mut(&blk.open_line) {
            *sx = sx.min(blk.max_scroll_x());
            if *sx <= 0.01 {
                self.code_scroll_x.remove(&blk.open_line);
            }
        }
    }
}

/// 特殊块按行号有序且互不重叠，直接定位光标所在的公式或 Mermaid 块。
fn active_block(blocks: &[super::SpecialBlockRange], line: usize, mode: EditorMode) -> Option<usize> {
    if mode == EditorMode::Source {
        return None;
    }
    let idx = blocks.partition_point(|block| block.close_line < line);
    blocks.get(idx).filter(|block| block.open_line <= line).map(|block| block.open_line)
}

fn collect_code_blocks(
    line_kinds: &[LineKind],
    line_texts: &[String],
    fonts: &FontSystem,
    content_w: f32,
    font_scale: f32,
    show_line_numbers: bool,
    horizontal_scroll: bool,
) -> Vec<CodeBlockMetrics> {
    let mut out = Vec::new();
    let code_font = horizontal_scroll.then(|| Font::mono(CODE_FONT_SIZE * font_scale));
    let card_w = content_w + 20.0;
    let mut i = 0usize;
    while i < line_kinds.len() {
        if let LineKind::CodeFence { opening: true, lang } = &line_kinds[i]
            && !lang.eq_ignore_ascii_case("mermaid")
        {
            let open_line = i;
            let mut close_line = i;
            let mut has_closing_fence = false;
            let mut body_lines = 0usize;
            let mut j = i + 1;
            while j < line_kinds.len() {
                match &line_kinds[j] {
                    LineKind::CodeBlockLine { .. } => {
                        body_lines += 1;
                        close_line = j;
                        j += 1;
                    }
                    LineKind::CodeFence { opening: false, .. } => {
                        close_line = j;
                        has_closing_fence = true;
                        j += 1;
                        break;
                    }
                    _ => break,
                }
            }
            let gutter_w = if show_line_numbers {
                let digits = body_lines.max(1).to_string().len().max(2);
                let sample = "8".repeat(digits);
                (fonts.measure(Font::mono(11.5 * font_scale).tabular_nums(), &sample) + 22.0)
                    .max(36.0)
            } else {
                0.0
            };
            let viewport_w = (card_w - gutter_w - 32.0).max(60.0);
            let mut blk = CodeBlockMetrics {
                open_line,
                close_line,
                has_closing_fence,
                lang: lang.clone(),
                max_line_w: 0.0,
                gutter_w,
                viewport_w,
                top_y: 0.0,
                bottom_y: 0.0,
                header_h: (34.0 * font_scale).round().max(30.0),
                line_states: Vec::new(),
                line_widths: Vec::new(),
            };
            blk.update_lines(line_texts, open_line + 1, 0, body_lines, fonts, code_font);
            out.push(blk);
            i = j;
        } else {
            i += 1;
        }
    }
    out
}

impl CodeBlockMetrics {
    /// 只重测修改行，跨行注释和字符串的状态传播到与原缓存一致的第一行为止。
    fn update_lines(&mut self, texts: &[String], first: usize, old: usize, new: usize, fonts: &FontSystem, code_font: Option<Font>) {
        let body = self.open_line + 1;
        let start = first - body;
        let end = start + new;
        let mut state = self.line_states.get(start).copied().unwrap_or_default();
        if old != new {
            self.line_states.splice(start..start + old, std::iter::repeat_n(HighlightState::Normal, new));
        }
        if !self.lang.is_empty() {
            for i in start..self.line_states.len() {
                if i >= end && self.line_states[i] == state {
                    break;
                }
                self.line_states[i] = state;
                advance_highlight_state(&self.lang, &texts[body + i], &mut state);
            }
        }
        if let Some(font) = code_font {
            let was_longest = self.line_widths[start..start + old].contains(&self.max_line_w);
            if old != new {
                self.line_widths.splice(start..start + old, std::iter::repeat_n(0.0, new));
            }
            let mut widest = 0.0f32;
            for i in start..end {
                let width = fonts.measure(font, &texts[body + i]);
                self.line_widths[i] = width;
                widest = widest.max(width);
            }
            if widest >= self.max_line_w {
                self.max_line_w = widest;
            } else if was_longest {
                self.max_line_w = self.line_widths.iter().copied().fold(0.0, f32::max);
            }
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
            table_row: None,
            special: None,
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

    #[test]
    fn incremental_single_line_layout_matches_full_layout_and_outline_fast_path() {
        let fonts = FontSystem::new(&cpui::FontSet::default()).expect("default font set");
        let doc = "# Heading One\n\nShort paragraph.\n\n```rust\nlet x = 1;\n```\n\n## Heading Two\nTail line.";
        let mut inc = EditorView::new(doc, Locale::En);
        inc.ensure_layout(&fonts, 2.0);
        let initial_outline = inc.outline().to_vec();
        assert_eq!(initial_outline.len(), 2);

        // 1. Typing on paragraph line 2 (growing enough to wrap onto multiple visual rows)
        let l2_end = inc.buffer.line_content_byte_range(2).end;
        inc.buffer.set_caret(l2_end, false);
        inc.buffer.insert_text(
            " Adding a long continuation sentence with plenty of words so that the paragraph wraps across multiple visual rows cleanly.",
        );
        inc.ensure_layout(&fonts, 2.0);
        // Outline fast path must preserve exact headings without full re-parse.
        assert_eq!(inc.outline(), initial_outline.as_slice());

        // Compare incremental layout field-for-field against a fresh full layout of the same text!
        let mut fresh = EditorView::new(&inc.buffer.text(), Locale::En);
        fresh.ensure_layout(&fonts, 2.0);
        assert_eq!(inc.layout.line_kinds, fresh.layout.line_kinds);
        assert_eq!(inc.layout.line_texts, fresh.layout.line_texts);
        assert_eq!(inc.layout.line_first_row, fresh.layout.line_first_row);
        assert_eq!(inc.layout.rows.len(), fresh.layout.rows.len());
        assert!((inc.layout.total_height - fresh.layout.total_height).abs() < 0.01);
        for (a, b) in inc.layout.rows.iter().zip(fresh.layout.rows.iter()) {
            assert_eq!(a.line_idx, b.line_idx);
            assert_eq!(a.byte_range, b.byte_range);
            assert!((a.y - b.y).abs() < 0.01);
            assert!((a.height - b.height).abs() < 0.01);
        }

        // 2. Editing inside a Rust code block stays on incremental fast path and matches full layout.
        let code_end = inc.buffer.line_content_byte_range(5).end;
        inc.buffer.set_caret(code_end, false);
        inc.buffer.insert_text(" // comment");
        inc.ensure_layout(&fonts, 2.0);

        let mut fresh2 = EditorView::new(&inc.buffer.text(), Locale::En);
        fresh2.ensure_layout(&fonts, 2.0);
        assert_eq!(inc.layout.rows.len(), fresh2.layout.rows.len());
        assert!((inc.layout.total_height - fresh2.layout.total_height).abs() < 0.01);

        // 3. Converting the tail line into a heading updates outline accurately.
        let tail_start = inc.buffer.line_content_byte_range(9).start;
        inc.buffer.set_caret(tail_start, false);
        inc.buffer.set_heading_level(3);
        inc.ensure_layout(&fonts, 2.0);
        assert_eq!(inc.outline().len(), 3);
        assert_eq!(inc.outline()[2].title, "Tail line.");

        // 4. Extending a Callout on the following line and unclosing a code fence must fall back cleanly.
        let mut co = EditorView::new("> [!NOTE] Hi\nbody", Locale::En);
        co.ensure_layout(&fonts, 2.0);
        let l1_start = co.buffer.line_content_byte_range(1).start;
        co.buffer.set_caret(l1_start, false);
        co.buffer.insert_text("> ");
        co.ensure_layout(&fonts, 2.0);
        assert!(matches!(
            co.layout.line_kinds[1],
            LineKind::CalloutBody { is_last: true, .. }
        ));

        let mut fence = EditorView::new("```\n# Hidden Heading\n```", Locale::En);
        fence.ensure_layout(&fonts, 2.0);
        assert!(fence.outline().is_empty());
        fence.buffer.set_caret(3, false);
        fence.buffer.backspace(); // "```" -> "``", exposing "# Hidden Heading"
        assert_eq!(fence.outline().len(), 1);
        assert_eq!(fence.outline()[0].title, "Hidden Heading");
    }

    /// 用全量结果核对局部排版和切换缓存的行位置、命中测试及大纲。
    fn compare_with_fresh(editor: &mut EditorView, fonts: &FontSystem) {
        editor.ensure_layout(fonts, 2.0);
        let mut full = EditorView::new(&editor.buffer.text(), Locale::En);
        full.viewport_size = editor.viewport_size;
        full.mode = editor.mode;
        full.font_scale = editor.font_scale;
        full.typography = editor.typography;
        full.buffer.set_caret(editor.buffer.caret(), false);
        full.ensure_layout(fonts, 2.0);
        assert_eq!(editor.layout.line_kinds, full.layout.line_kinds);
        assert_eq!(editor.layout.line_texts, full.layout.line_texts);
        assert_eq!(editor.layout.line_first_row, full.layout.line_first_row);
        assert_eq!(editor.layout.total_height, full.layout.total_height);
        assert_eq!(editor.layout.tables, full.layout.tables);
        assert_eq!(editor.layout.code_blocks, full.layout.code_blocks);
        assert_eq!(editor.layout.special_blocks, full.layout.special_blocks);
        assert_eq!(editor.layout.active_special_block, full.layout.active_special_block);
        assert_eq!(editor.layout.table_metrics.len(), full.layout.table_metrics.len());
        for (a, b) in editor.layout.table_metrics.iter().zip(&full.layout.table_metrics) {
            assert_eq!((&a.editable_lines, a.top_y, a.bottom_y), (&b.editable_lines, b.top_y, b.bottom_y));
        }
        assert_eq!(editor.layout.rows.len(), full.layout.rows.len());
        for (a, b) in editor.layout.rows.iter().zip(&full.layout.rows) {
            assert_eq!((a.line_idx, &a.byte_range, a.y, a.height), (b.line_idx, &b.byte_range, b.y, b.height));
            assert_eq!((a.font, a.baseline, a.text_x, a.hanging_prefix_bytes), (b.font, b.baseline, b.text_x, b.hanging_prefix_bytes));
            assert_eq!(editor.hit_test(fonts, 92.0, a.y + 1.0), full.hit_test(fonts, 92.0, b.y + 1.0));
        }
        assert_eq!(editor.outline(), full.outline());
        assert_eq!(editor.compute_ime_caret_rect(fonts), full.compute_ime_caret_rect(fonts));
    }

    #[test]
    fn heading_commands_cover_setext_body_and_underline_in_one_edit() {
        let fonts = FontSystem::new(&cpui::FontSet::default()).unwrap();
        for mode in [EditorMode::LivePreview, EditorMode::Source] {
            for (line, level, result) in [
                (0, 0, "首行\n标题"), (1, 1, "首行\n标题"),
                (2, 2, "首行\n标题\n---"), (1, 3, "### 首行 标题"),
            ] {
                let original = "首行\r\n标题\r\n===\r\n\r\n正文";
                let mut editor = EditorView::new(original, Locale::En);
                editor.viewport_size = (540., 440.);
                editor.mode = mode;
                editor.buffer.set_caret(editor.buffer.line_content_byte_range(line).end, false);
                if line != 1 { editor.ensure_layout(&fonts, 2.0); }
                editor.set_heading_level(level);
                assert_eq!(editor.buffer.text_for_save(), format!("{}\r\n\r\n正文", result.replace('\n', "\r\n")));
                compare_with_fresh(&mut editor, &fonts);
                assert!(editor.buffer.undo());
                assert_eq!(editor.buffer.text_for_save(), original);
                compare_with_fresh(&mut editor, &fonts);
                assert!(!editor.buffer.undo());
            }
        }
        let mut editor = EditorView::new("正文", Locale::En);
        let version = editor.buffer.version();
        editor.set_heading_level(0);
        assert_eq!(editor.buffer.version(), version);
        assert!(!editor.buffer.undo());
    }

    #[test]
    fn simple_setext_and_table_neighbour_edits_preserve_layout() {
        let fonts = FontSystem::new(&cpui::FontSet::default()).unwrap();
        for mode in [EditorMode::LivePreview, EditorMode::Source] {
            let mut editor = EditorView::new("标题\n===\n\n前文\n|a|b|\n|---|---|\n|1|2|\n后文", Locale::En);
            editor.viewport_size = (540., 440.);
            editor.mode = mode;
            editor.ensure_layout(&fonts, 2.);
            for line in [0, 3, 7] {
                let end = editor.buffer.line_content_byte_range(line).end;
                editor.buffer.replace_range(end..end, "追加");
                compare_with_fresh(&mut editor, &fonts);
                assert_eq!(editor.full_layout_passes, 1, "{mode:?} line {line}");
            }
            for (line, text) in [(7, "|3|4|"), (0, "1) 列表"), (0, "# 标题"), (1, "---")] {
                editor.buffer.replace_range(editor.buffer.line_content_byte_range(line), text);
                compare_with_fresh(&mut editor, &fonts);
            }
        }
    }

    #[test]
    fn mode_cache_invalidates_edited_rows_and_setext_ranges() {
        let fonts = FontSystem::new(&cpui::FontSet::default()).unwrap();
        let mut editor = EditorView::new("before\n\ntitle\n===\n\nend", Locale::En);
        editor.viewport_size = (420., 460.);
        for _ in 0..2 {
            editor.toggle_mode();
            compare_with_fresh(&mut editor, &fonts);
        }
        for (line, text) in [(0, "正文 ".repeat(36)), (5, "word ".repeat(30)), (3, "abc".into()), (3, "---".into())] {
            editor.buffer.replace_range(editor.buffer.line_content_byte_range(line), &text);
            compare_with_fresh(&mut editor, &fonts);
            editor.toggle_mode();
            compare_with_fresh(&mut editor, &fonts);
        }
    }

    #[test]
    #[ignore = "Release layout benchmark, run with --ignored --nocapture --test-threads=1"]
    fn long_line_edit_layout_timing() {
        let fonts = FontSystem::new(&cpui::FontSet::default()).unwrap();
        for count in [3000, 15000] {
            let text: String = (0..count)
                .map(|i| format!("第{i:05}行 记录 Markdown 编辑器的性能，含数字和英文。 "))
                .collect();
            let mut editor = EditorView::new(&text, Locale::En);
            editor.viewport_size = (1000., 780.);
            editor.ensure_layout(&fonts, 2.);
            let mut samples = Vec::new();
            for i in 0..63 {
                editor.buffer.insert_text("文");
                let start = std::time::Instant::now();
                editor.ensure_layout(&fonts, 2.);
                if i >= 3 {
                    samples.push(start.elapsed().as_secs_f64() * 1000.);
                }
            }
            samples.sort_by(f64::total_cmp);
            println!("{} bytes, layout ms median {:.3}, p95 {:.3}", text.len(), samples[30], samples[56]);
        }
    }

    #[test]
    fn long_line_replacement_spans_are_relative_to_the_line_and_version() {
        let fonts = FontSystem::new(&cpui::FontSet::default()).unwrap();
        let text = format!("前文\n\n{}尾\n\n结束", "中文 abc def. ".repeat(320));
        let mut editor = EditorView::new(&text, Locale::En);
        editor.ensure_layout(&fonts, 2.);
        let start = editor.buffer.line_content_byte_range(2).start;
        editor.buffer.replace_range(start..start + 6, "é");
        assert_eq!(editor.buffer.replacement_in_line(editor.layout.doc_version), Some(0..2));
        compare_with_fresh(&mut editor, &fonts);
        editor.buffer.insert_text("🙂");
        editor.buffer.insert_text("文");
        assert!(editor.buffer.replacement_in_line(editor.layout.doc_version).is_none());
        compare_with_fresh(&mut editor, &fonts);
    }

    #[test]
    fn long_edits_rejoin_the_same_rows_as_full_layout() {
        let fonts = FontSystem::new(&cpui::FontSet::default()).unwrap();
        let doc = (0..128).map(|i| format!("第{i:05}行 English 测量文字，words and numbers。 ")).collect::<String>();
        let mut editor = EditorView::new(&doc, Locale::En);
        for mode in [EditorMode::LivePreview, EditorMode::Source, EditorMode::LivePreview] {
            editor.set_mode(mode);
            editor.ensure_layout(&fonts, 2.0);
            for offset in [0, doc.len()/2, doc.len()] {
                let pos = editor.buffer.text().floor_char_boundary(offset);
                editor.buffer.set_caret(pos, false);
                editor.buffer.insert_text("文A");
                compare_with_fresh(&mut editor, &fonts);
                editor.buffer.backspace();
                compare_with_fresh(&mut editor, &fonts);
                editor.buffer.backspace();
                compare_with_fresh(&mut editor, &fonts);
            }
        }
    }

    /// 校验中英文折行、空行、表格与公式前后的增量位移及结构回退。
    #[test]
    fn split_merge_and_tab_wrap_match_full_layout() {
        let fonts = FontSystem::new(&cpui::FontSet::default()).unwrap();
        let text = format!("开头\n\n{}尾部\n\n# 标题\n\n|a|b|\n|--|--|\n|1|2|\n\n$$\nx\n$$\n尾声", "长段落 Word ".repeat(12));
        for mode in [EditorMode::LivePreview, EditorMode::Source] {
            let mut editor = EditorView::new(&text, Locale::En);
            editor.mode = mode;
            editor.ensure_layout(&fonts, 2.0);
            assert_eq!(editor.layout.table_metrics.is_empty(), mode == EditorMode::Source);
            let pos = text.find("尾部").unwrap();
            editor.buffer.set_caret(pos, false);
            for value in ["\n", "\n\n", "\n# 新标题\n", "\n$$\n", "\n---\n"] {
                editor.buffer.insert_text(value);
                compare_with_fresh(&mut editor, &fonts);
                editor.buffer.set_selection(pos, pos + value.len());
                editor.buffer.backspace();
                compare_with_fresh(&mut editor, &fonts);
            }
            for width in [800.0, 380.0] {
                let (old, _, _) = editor.swap_document(crate::buffer::DocumentBuffer::new("其他"), mode, 0.0);
                editor.ensure_layout(&fonts, 2.0);
                editor.swap_document(old, mode, 0.0);
                editor.viewport_size.0 = width;
                compare_with_fresh(&mut editor, &fonts);
            }
        }
    }

    // 使用真实按键事件验证连续移动的目标横坐标、选区和输入法对方向键的优先权。
    #[test]
    fn visual_keys_preserve_column_and_respect_preedit_and_tables() {
        struct Keys(EditorView);

        impl cpui::App for Keys {
            // 将按键送往当前聚焦的编辑区。
            fn ui(&mut self, ui: &mut cpui::Ui<'_>) {
                self.0.show(ui);
            }
        }

        let long = "中文 Abcdef 123 中文";
        let text = format!("{long}\n短\n{long}\n\n| 甲 | 乙 |\n| --- | --- |\n| A | B |\n| C | D |");
        let mut app = Keys(EditorView::new(&text, Locale::ZhCn));
        let mut ctx = cpui::Context::new(cpui::Theme::light());
        let mut target = cpui::Offscreen::new(438.0, 360.0, 2.0).unwrap();
        ctx.frame(&mut target, &mut app);
        ctx.frame(&mut target, &mut app);
        let col = "中文 Abcdef".len();
        app.0.buffer.set_caret(col, false);
        for key in [cpui::Key::Up, cpui::Key::Down, cpui::Key::PageUp, cpui::Key::PageDown] {
            ctx.input.preedit = "拼音".into();
            ctx.input.preedit_cursor = Some((3, 6));
            ctx.input.push_key(key);
            ctx.frame(&mut target, &mut app);
            assert_eq!(app.0.buffer.caret(), col);
            assert_eq!(app.0.scroll_y, 0.0);
        }
        ctx.input.preedit.clear();
        ctx.input.preedit_cursor = None;
        ctx.input.push_key(cpui::Key::PageDown);
        ctx.frame(&mut target, &mut app);
        assert_eq!(app.0.buffer.caret(), col);
        ctx.input.push_key(cpui::Key::Down);
        ctx.frame(&mut target, &mut app);
        let short_end = app.0.buffer.line_content_byte_range(1).end;
        assert_eq!(app.0.buffer.caret(), short_end);
        ctx.input.shift = true;
        ctx.input.push_key(cpui::Key::Down);
        ctx.frame(&mut target, &mut app);
        let far = app.0.buffer.line_content_byte_range(2).start + col;
        assert_eq!(app.0.buffer.selection_range(), short_end..far);
        ctx.input.shift = false;
        ctx.input.push_key(cpui::Key::Up);
        ctx.frame(&mut target, &mut app);
        ctx.input.push_key(cpui::Key::Up);
        ctx.frame(&mut target, &mut app);
        assert_eq!(app.0.buffer.caret(), col);
        assert!(!app.0.buffer.has_selection());
        app.0.move_caret_into_cell(4, 1, false);
        ctx.input.push_key(cpui::Key::Down);
        ctx.frame(&mut target, &mut app);
        let cell = app.0.active_table_cell().unwrap();
        assert_eq!((cell.line_idx, cell.col_idx), (6, 1));
        ctx.input.shift = true;
        ctx.input.push_key(cpui::Key::Down);
        ctx.frame(&mut target, &mut app);
        assert!(app.0.table_selection.is_some());
        assert_eq!(app.0.buffer.text(), text);

        ctx.input.shift = false;
        app.0.load_text(&"正文中文测试\n".repeat(90));
        ctx.frame(&mut target, &mut app);
        ctx.input.push_key(cpui::Key::PageDown);
        ctx.frame(&mut target, &mut app);
        assert_eq!(app.0.scroll_y, app.0.viewport_size.1);
        ctx.input.push_key(cpui::Key::PageUp);
        ctx.frame(&mut target, &mut app);
        assert_eq!(app.0.scroll_y, 0.0);
        assert_eq!(app.0.buffer.caret(), 0);
    }

    // 覆盖中英文长段落的软换行边界，短折行的末端不能使上移停在原处。
    #[test]
    fn visual_navigation_stays_on_each_wrapped_row() {
        let fonts = FontSystem::new(&cpui::FontSet::default()).unwrap();
        let text = "中文 English 另一个词 WebView 甲乙丙丁 ".repeat(90);
        for mode in [EditorMode::LivePreview, EditorMode::Source] {
            let mut editor = EditorView::new(&text, Locale::ZhCn);
            editor.viewport_size = (260.0, 220.0);
            editor.set_mode(mode);
            editor.ensure_layout(&fonts, 1.0);
            assert!(editor.layout.rows.len() > 20);
            editor.preferred_x = Some(400.0);
            for index in (1..20).chain((0..19).rev()) {
                let down = index > editor.visual_row_index(0, editor.buffer.caret()).unwrap();
                editor.move_visual(&fonts, down, false, true);
                let caret = editor.buffer.caret();
                assert!(text.is_char_boundary(caret));
                assert_eq!(editor.visual_row_index(0, caret), Some(index));
                assert_eq!(editor.buffer.selection_range(), 0..caret);
            }
        }
    }

    // 不同视口高度精确翻页，跨过表格分隔行也只落到可见行。
    #[test]
    fn page_moves_by_the_viewport_and_skips_zero_height_rows() {
        let fonts = FontSystem::new(&cpui::FontSet::default()).unwrap();
        for height in [147.0, 432.0] {
            let mut ed = EditorView::new(&"中文 page\n".repeat(120), Locale::ZhCn);
            ed.viewport_size = (438.0, height);
            ed.ensure_layout(&fonts, 1.0);
            ed.buffer.set_caret("中文".len(), false);
            let origin = ed.compute_ime_caret_rect(&fonts).unwrap();
            assert!(!ed.move_visual(&fonts, true, true, true));
            let next = ed.compute_ime_caret_rect(&fonts).unwrap();
            assert_eq!(ed.scroll_y, height);
            assert!((next.y - origin.y).abs() <= origin.h * 0.5);
            assert!(ed.buffer.has_selection());
            ed.move_visual(&fonts, false, true, false);
            assert_eq!(ed.buffer.caret(), "中文".len());
            assert_eq!(ed.scroll_y, 0.0);
        }
        let mut ed = EditorView::new("| 甲 | 乙 |\n| --- | --- |\n| A | B |", Locale::ZhCn);
        ed.ensure_layout(&fonts, 1.0);
        ed.move_caret_into_cell(0, 0, false);
        ed.move_visual(&fonts, true, false, false);
        assert_eq!(ed.active_table_cell().unwrap().line_idx, 2);
        ed.move_visual(&fonts, false, false, false);
        assert_eq!(ed.active_table_cell().unwrap().line_idx, 0);
    }

    // 窄屏保留对称边距，宽屏限制列宽，切换源码时保留长段落内的阅读位置。
    #[test]
    fn responsive_width_and_mode_anchor_follow_visible_text() {
        let fonts = FontSystem::new(&cpui::FontSet::default()).unwrap();
        let mut ed = EditorView::new(&"中文 WebView 与折行内容 ".repeat(250), Locale::ZhCn);
        for width in [180.0, 438.0, 590.0, 740.0, 1300.0] {
            ed.viewport_size = (width, 300.0);
            ed.ensure_layout(&fonts, 1.0);
            assert_eq!(ed.layout.content_x * 2.0 + ed.layout.content_w, width);
            assert_eq!(ed.layout.content_x, match width {
                180.0 | 438.0 => 22.0,
                590.0 => 37.0,
                740.0 => 52.0,
                _ => (width - ed.typography.column_width.max_px()) * 0.5,
            });
        }
        ed.viewport_size = (438.0, 300.0);
        ed.ensure_layout(&fonts, 1.0);
        ed.scroll_y = ed.layout.rows[28].y + 7.0;
        for mode in [EditorMode::Source, EditorMode::LivePreview] {
            let (line, byte, offset) = ed.scroll_anchor().unwrap();
            ed.set_mode(mode);
            ed.ensure_layout(&fonts, 1.0);
            ed.restore_scroll_position();
            let row = &ed.layout.rows[ed.visual_row_index(line, byte).unwrap()];
            assert_eq!(row.y - ed.scroll_y, offset);
            assert!(!ed.need_scroll_to_caret);
            assert_eq!(ed.buffer.caret(), 0);
        }
    }

    // 文稿版本号相同但文稿 ID 不同，跳转需等待新布局，异步查找选区不可丢失。
    #[test]
    fn jump_uses_only_the_mounted_document_layout() {
        let fonts = FontSystem::new(&cpui::FontSet::default()).unwrap();
        let mut ed = EditorView::new("标题\n##### 旧标题", Locale::ZhCn);
        ed.ensure_layout(&fonts, 1.0);
        ed.load_text("开头\n新文稿正文");
        ed.jump_to_line(1);
        assert_eq!(ed.buffer.caret(), "开头\n".len());
        ed.ensure_layout(&fonts, 1.0);
        ed.restore_scroll_position();
        assert_eq!(ed.buffer.caret(), "开头\n".len());
        ed.load_text("开头\n## 标题");
        ed.jump_to_line(1);
        ed.ensure_layout(&fonts, 1.0);
        ed.restore_scroll_position();
        assert_eq!(ed.buffer.caret(), "开头\n## ".len());
        ed.load_text("正文\n查找关键词");
        ed.jump_to_line_and_select(1, "查找".len(), "关键词".len());
        ed.ensure_layout(&fonts, 1.0);
        ed.restore_scroll_position();
        assert_eq!(ed.buffer.selected_text(), "关键词");
    }

    // 快速插入在选区、表格、预编辑和未排版文稿中均保留原文，且支持一次撤销。
    #[test]
    fn insert_block_preserves_selection_and_tables_in_one_undo() {
        let fonts = FontSystem::new(&cpui::FontSet::default()).unwrap();
        let template = "$$\na + b\n$$";
        let table = "| 名称 | 内容 |\n| --- | --- |\n| A | B |";
        let text = format!("{table}\n正文");
        for layout_ready in [false, true] {
            let mut ed = EditorView::new(&text, Locale::ZhCn);
            if layout_ready {
                ed.ensure_layout(&fonts, 1.0);
            }
            let selected = 2..2 + "名称".len();
            ed.buffer.set_selection(selected.start, selected.end);
            ed.preedit = "pin".into();
            ed.insert_block(template);
            assert_eq!(ed.buffer.text(), text);
            ed.preedit.clear();
            ed.insert_block(template);
            assert_eq!(ed.buffer.text(), format!("{table}\n\n{template}\n\n正文"));
            assert!(ed.buffer.undo());
            assert_eq!(ed.buffer.selection_range(), selected);
            assert_eq!(ed.buffer.text(), text);
            assert!(!ed.buffer.undo());
        }
        let mut ed = EditorView::new("前文\n\n后文", Locale::ZhCn);
        ed.buffer.set_caret("前文\n".len(), false);
        ed.insert_block("> [!NOTE]\n> 提示");
        assert_eq!(ed.buffer.text(), "前文\n\n> [!NOTE]\n> 提示\n\n后文");
        ed.load_text("");
        ed.insert_block(table);
        assert_eq!(ed.buffer.text(), table);
    }

    /// 标题拆分、合并及相邻结构改变后，预览和源码都应与完整重排一致。
    #[test]
    fn heading_edits_match_full_layout() {
        let fonts = FontSystem::new(&cpui::FontSet::default()).unwrap();
        let text = format!("#\t中文\n## {}标题\n######\n正文\n\n| a | b |\n| --- | --- |\n| x | y |\n\n$$\nx\n$$\n", "长段落 words ".repeat(10));
        for mode in [EditorMode::LivePreview, EditorMode::Source] {
            let mut editor = EditorView::new(&text, Locale::En);
            editor.mode = mode;
            editor.viewport_size.0 = 360.0;
            compare_with_fresh(&mut editor, &fonts);
            let pos = text.find("标题").unwrap();
            for insertion in ["\n# ", "\n###无空格\n", "\n####### 超限\n", "\n---\n", "\n~~~\n", "\n$$\n", "\n# A | B\n|---|---|\n"] {
                editor.buffer.set_caret(pos, false);
                editor.buffer.insert_text(insertion);
                compare_with_fresh(&mut editor, &fonts);
                editor.buffer.set_selection(pos, pos + insertion.len());
                editor.buffer.backspace();
                compare_with_fresh(&mut editor, &fonts);
            }
            let split = text.find('\n').unwrap();
            editor.buffer.set_caret(split + 1, false);
            editor.buffer.backspace();
            compare_with_fresh(&mut editor, &fonts);
            assert!(editor.buffer.undo());
            compare_with_fresh(&mut editor, &fonts);
            assert!(editor.buffer.redo());
            compare_with_fresh(&mut editor, &fonts);
        }
    }

    /// 轮换多篇文稿并改变折行条件，核对缓存更新与总容量淘汰。
    #[test]
    fn recent_wraps_follow_document_and_budget() {
        use crate::buffer::DocumentBuffer;
        let fonts = FontSystem::new(&cpui::FontSet::default()).unwrap();
        let mut editor = EditorView::new(&"中文 heading words ".repeat(24), Locale::En);
        editor.ensure_layout(&fonts, 2.0);
        let mut docs = std::collections::VecDeque::from([DocumentBuffer::new(&"## 第二篇\n正文\n".repeat(8)), DocumentBuffer::new(&"第三篇字数不同 ".repeat(32))]);
        for step in 0..12 {
            let (previous, _, _) = editor.swap_document(docs.pop_front().unwrap(), EditorMode::LivePreview, 0.0);
            docs.push_back(previous);
            if step == 4 {
                editor.viewport_size.0 = 350.0;
            } else if step == 7 {
                editor.font_scale = 1.2;
            } else if step == 9 {
                editor.buffer.insert_text("前缀");
            }
            compare_with_fresh(&mut editor, &fonts);
            assert_eq!(editor.recent_wraps.len(), (step + 1).min(2));
            assert!(editor.recent_wraps.iter().all(|wrap| wrap.doc_id != editor.buffer.doc_id()));
        }
        for _ in 0..5 {
            editor.swap_document(DocumentBuffer::new("文稿"), EditorMode::Source, 0.0);
            editor.ensure_layout(&fonts, 2.0);
        }
        assert_eq!(editor.recent_wraps.len(), 4);
        for _ in 0..2 {
            editor.layout.line_first_row.reserve_exact(1024 * 1024 / size_of::<usize>());
            editor.swap_document(DocumentBuffer::new("下一篇"), EditorMode::Source, 0.0);
            editor.ensure_layout(&fonts, 2.0);
        }
        assert_eq!(editor.recent_wraps.len(), 1);
    }

    /// 正文输入可复用大纲，跨行 Setext 标题与分隔线的修改必须刷新。
    #[test]
    fn outline_tracks_heading_extent_without_absolute_offsets() {
        let text = "# 标题\n正文\n\n第一行\n第二行\n第三行\n===\n\n# 结尾";
        let fonts = FontSystem::new(&cpui::FontSet::default()).unwrap();
        let mut editor = EditorView::new(text, Locale::En);
        let outline = editor.outline_arc();
        assert_eq!((outline[1].line, outline[1].end_line), (3, 6));
        editor.buffer.set_caret(text.find("正文").unwrap(), false);
        editor.buffer.insert_text("补充");
        compare_with_fresh(&mut editor, &fonts);
        assert!(std::sync::Arc::ptr_eq(&outline, &editor.outline_arc()));
        for line in [5, 2, 6] {
            editor.buffer.set_caret(editor.buffer.line_content_byte_range(line).start, false);
            editor.buffer.insert_text("内容");
            compare_with_fresh(&mut editor, &fonts);
        }
        let mut fenced = EditorView::new("# 开头\n~~~\n# 围栏内\n~~~", Locale::En);
        compare_with_fresh(&mut fenced, &fonts);
        fenced.buffer.set_selection("# 开头\n".len(), "# 开头\n~~~".len());
        fenced.buffer.backspace();
        compare_with_fresh(&mut fenced, &fonts);
    }

    /// 普通行可在单次输入后成为下划线式标题、引用标题或列表标题。
    #[test]
    fn single_line_edits_can_introduce_headings_after_atx() {
        for (line, tail) in [("新标题", "==="), ("新标题", "   ---"), ("> # 引用", ""), ("- # 列表", ""), ("1. ## 编号", ""), ("> 引用标题", "> ==="), ("> - ## 嵌套", "")] {
            let mut editor = EditorView::new(&format!("# 开头\n\n{tail}"), Locale::En);
            assert_eq!(editor.outline().len(), 1);
            editor.buffer.set_caret("# 开头\n".len(), false);
            editor.buffer.insert_text(line);
            let expected = crate::markdown::extract_outline(&editor.buffer.text());
            assert_eq!(expected.len(), 2);
            assert_eq!(editor.outline(), expected);
        }
        let mut quoted = EditorView::new("# 开头\n> 引用标题\n> ", Locale::En);
        assert_eq!(quoted.outline().len(), 1);
        quoted.buffer.set_caret(quoted.buffer.len_bytes(), false);
        quoted.buffer.insert_text("===");
        assert_eq!(quoted.outline().len(), 2);
        for line in ["- 任务 #待办", "> 看 issue #123", "2026 年 #标签", "- #待办", "> #123"] {
            let mut editor = EditorView::new("# 开头\n\n- 普通列表", Locale::En);
            let outline = editor.outline_arc();
            editor.buffer.set_caret("# 开头\n".len(), false);
            editor.buffer.insert_text(line);
            assert!(std::sync::Arc::ptr_eq(&outline, &editor.outline_arc()));
        }
    }

    #[test]
    fn incremental_rewrap_works_with_frontmatter_lists_and_code_blocks() {
        let doc = "---\ntitle: Demo\n---\n\n# Heading\n\n- item one\n- item two\n\n```rust\nlet a = 1;\nlet b = 2;\n```\n\nParagraph text.\n";
        let fonts = FontSystem::new(&cpui::FontSet::default()).unwrap();
        let mut editor = EditorView::new(doc, Locale::En);
        editor.ensure_layout(&fonts, 1.0);

        // Splitting a paragraph in a document WITH YAML frontmatter must match fresh layout.
        let p_pos = doc.find("Paragraph").unwrap() + 5;
        editor.buffer.set_caret(p_pos, false);
        editor.buffer.insert_text("\n");
        compare_with_fresh(&mut editor, &fonts);

        // Splitting a bullet item must also match fresh layout.
        let li_pos = editor.buffer.text().find("item one").unwrap() + 4;
        editor.buffer.set_caret(li_pos, false);
        editor.buffer.insert_newline_smart();
        compare_with_fresh(&mut editor, &fonts);

        // Splitting inside a code block must stay CodeBlockLine and match fresh layout.
        let code_pos = editor.buffer.text().find("let a = 1;").unwrap() + 10;
        editor.buffer.set_caret(code_pos, false);
        editor.buffer.insert_text("\nlet c = 3;");
        compare_with_fresh(&mut editor, &fonts);
    }

    #[test]
    fn narrow_callout_header_reserves_icon_width_on_first_row() {
        let doc = "> [!NOTE] 这是一段在窄窗口下会折行的提示框标题文字用于检查首行不越界\n> 正文内容";
        let fonts = FontSystem::new(&cpui::FontSet::default()).unwrap();
        let mut editor = EditorView::new(doc, Locale::ZhCn);
        editor.viewport_size = (260.0, 400.0);
        editor.ensure_layout(&fonts, 1.0);
        let LineKind::CalloutHeader {
            kind: ckind,
            prefix_bytes,
            ..
        } = &editor.layout.line_kinds[0]
        else {
            panic!("expected CalloutHeader");
        };
        let first_row = &editor.layout.rows[0];
        assert!(first_row.is_first_of_line);
        assert!(!editor.is_last_row_of_line(first_row));
        let start = first_row.byte_range.start.max(*prefix_bytes).min(first_row.byte_range.end);
        let part = editor.layout.line_texts[0][start..first_row.byte_range.end].trim_start();
        let drawn_end = first_row.text_x
            + fonts.measure(first_row.font, ckind.icon_glyph())
            + 8.0
            + fonts.measure(first_row.font, part);
        assert!(
            drawn_end <= editor.layout.content_x + editor.layout.content_w + 0.5,
            "drawn_end={drawn_end}, content_right={}",
            editor.layout.content_x + editor.layout.content_w
        );
    }

    #[test]
    fn code_blocks_default_to_single_line_horizontal_scroll_and_optional_line_numbers() {
        let long_go = "```go\nfunc Chat(question string) string {\n    qianfan.GetConfig().AccessKey = viper.GetString(\"qianfan.AccessKey.with.a.very.long.configuration.path.exceeding.column.width\")\n}\n```\n";
        let fonts = FontSystem::new(&cpui::FontSet::default()).unwrap();
        let mut editor = EditorView::new(long_go, Locale::ZhCn);
        editor.viewport_size = (640.0, 500.0);
        editor.ensure_layout(&fonts, 1.0);

        // Default: no forced wrap, single visual row per code line, positive horizontal scroll range, no gutter.
        assert_eq!(editor.layout.code_blocks.len(), 1);
        let blk = &editor.layout.code_blocks[0];
        assert!(blk.max_scroll_x() > 40.0, "expected overflowing code block to scroll horizontally");
        assert_eq!(blk.gutter_w, 0.0);
        let line2_start = editor.layout.line_first_row[2];
        let line2_end = editor.layout.line_first_row[3];
        assert_eq!(line2_end - line2_start, 1, "long code line should stay unwrapped by default");

        // Enabling line numbers reserves fixed gutter width.
        let mut typo = editor.typography;
        typo.code_line_numbers = true;
        editor.set_typography(typo);
        editor.ensure_layout(&fonts, 1.0);
        assert!(editor.layout.code_blocks[0].gutter_w >= 36.0);

        // Enabling word wrap splits the long line across multiple visual rows.
        typo.code_word_wrap = true;
        editor.set_typography(typo);
        editor.ensure_layout(&fonts, 1.0);
        let wrapped_start = editor.layout.line_first_row[2];
        let wrapped_end = editor.layout.line_first_row[3];
        assert!(wrapped_end - wrapped_start > 1, "word wrap toggle should wrap long code lines");

        // 关闭折行后，行尾光标仍应在代码视口内。
        editor.buffer.set_caret(editor.buffer.line_content_byte_range(2).end, false);
        typo.code_word_wrap = false;
        editor.set_typography(typo);
        editor.ensure_layout(&fonts, 1.0);
        assert!(editor.code_block_scroll_x(0) > 0.0);
        assert!(editor.compute_ime_caret_rect(&fonts).unwrap().x <= editor.layout.content_x + editor.layout.content_w);
    }

    /// 对照全量排版，检查拆合行、最长行缩短、跨行注释传播以及后续代码块的位置。
    #[test]
    fn code_edits_preserve_states_widths_and_block_positions() {
        let fonts = FontSystem::new(&cpui::FontSet::default()).unwrap();
        let text = format!("```rust\nlet a = 1;\n{}\n*/\nreturn;\n```\n\n```js\nx = 1;", "中 abc".repeat(30));
        for (mode, wrap) in [(EditorMode::LivePreview, false), (EditorMode::LivePreview, true), (EditorMode::Source, false)] {
            let mut editor = EditorView::new(&text, Locale::En);
            editor.mode = mode;
            editor.typography.code_word_wrap = wrap;
            editor.typography.code_line_numbers = true;
            editor.viewport_size = (400.0, 500.0);
            editor.ensure_layout(&fonts, 2.0);
            editor.buffer.set_caret(editor.buffer.line_content_byte_range(1).end, false);
            editor.buffer.insert_text("/*");
            compare_with_fresh(&mut editor, &fonts);
            assert_eq!(editor.layout.code_blocks[0].line_states, [HighlightState::Normal, HighlightState::BlockComment, HighlightState::BlockComment, HighlightState::Normal]);
            editor.buffer.insert_text("\n");
            compare_with_fresh(&mut editor, &fonts);
            editor.buffer.backspace();
            compare_with_fresh(&mut editor, &fonts);
            editor.buffer.backspace();
            compare_with_fresh(&mut editor, &fonts);
            let range = editor.buffer.line_content_byte_range(2);
            editor.buffer.set_selection(range.start, range.end);
            editor.buffer.insert_text("x");
            compare_with_fresh(&mut editor, &fonts);
            assert_eq!(editor.layout.code_blocks[0].max_scroll_x(), 0.0);
            editor.buffer.set_caret(editor.buffer.len_bytes(), false);
            editor.buffer.insert_text("\nmore");
            compare_with_fresh(&mut editor, &fonts);
        }
    }

    /// 行号由两位变为三位时，整块应使用新的折行宽度。
    #[test]
    fn code_wrap_tracks_gutter_width() {
        let fonts = FontSystem::new(&cpui::FontSet::default()).unwrap();
        let text = format!("```js\n{}```", (1..100).map(|i| format!("{}\n", "x".repeat(i))).collect::<String>());
        let mut editor = EditorView::new(&text, Locale::En);
        editor.viewport_size = (400.0, 500.0);
        editor.typography.code_word_wrap = true;
        editor.typography.code_line_numbers = true;
        editor.ensure_layout(&fonts, 2.0);
        let gutter = editor.layout.code_blocks[0].gutter_w;
        editor.buffer.set_caret(editor.buffer.line_content_byte_range(1).end, false);
        editor.buffer.insert_text("\n");
        compare_with_fresh(&mut editor, &fonts);
        assert!(editor.layout.code_blocks[0].gutter_w > gutter);
    }

    /// 展开 Mermaid 源码时，不能把折叠占位行当成已经折好的正文。
    #[test]
    fn expanded_mermaid_rewraps_hidden_source() {
        let fonts = FontSystem::new(&cpui::FontSet::default()).unwrap();
        let text = format!("正文\n\n```mermaid\ngraph LR\nA[{}] --> B\n```", "长标签".repeat(40));
        let mut editor = EditorView::new(&text, Locale::ZhCn);
        editor.ensure_layout(&fonts, 2.0);
        assert_eq!(editor.layout.rows[editor.layout.line_first_row[4]].height, 0.0);
        editor.buffer.set_caret(editor.buffer.line_content_byte_range(4).start, false);
        compare_with_fresh(&mut editor, &fonts);
        assert!(editor.layout.line_first_row[5] > editor.layout.line_first_row[4] + 1);
    }

    /// 文稿未变时沿用行文本和分类，切换视图后的行、表格及光标位置与重新打开一致。
    #[test]
    fn reflow_reuses_parsed_text_until_document_changes() {
        let fonts = FontSystem::new(&cpui::FontSet::default()).unwrap();
        let text = "# 标题\n\n|甲|乙|\n|---|---|\n|中文|✍️|\n\n$$\nx + y\n$$\n\n尾行\n";
        let mut editor = EditorView::new(text, Locale::ZhCn);
        editor.ensure_layout(&fonts, 2.0);
        let texts = editor.layout.line_texts.as_ptr();
        let kinds = editor.layout.line_kinds.as_ptr();
        for mode in [EditorMode::Source, EditorMode::LivePreview] {
            editor.set_mode(mode);
            compare_with_fresh(&mut editor, &fonts);
            editor.viewport_size.0 -= 100.0;
            editor.set_font_scale(1.2);
            compare_with_fresh(&mut editor, &fonts);
            assert_eq!(editor.layout.line_texts.as_ptr(), texts);
            assert_eq!(editor.layout.line_kinds.as_ptr(), kinds);
        }
        editor.buffer.insert_text("```rs\n");
        compare_with_fresh(&mut editor, &fonts);
        editor.load_text("另一份文稿\n");
        compare_with_fresh(&mut editor, &fonts);
    }

    /// 修改开头分隔线之间的内容时，YAML 和普通 Markdown 可以相互转换。
    #[test]
    fn reflow_tracks_frontmatter_boundaries_after_source_edits() {
        let fonts = FontSystem::new(&cpui::FontSet::default()).unwrap();
        let mut editor = EditorView::new("---\ntitle: abc\n---\n正文", Locale::ZhCn);
        for (line, replacement) in [(1, "title: def"), (1, "# 标题"), (1, "title: abc\n错误"), (2, ""), (2, "普通文字")] {
            editor.set_mode(EditorMode::Source);
            editor.ensure_layout(&fonts, 2.0);
            let range = editor.buffer.line_content_byte_range(line);
            editor.buffer.set_selection(range.start, range.end);
            if replacement.is_empty() {
                editor.buffer.delete_selection();
            } else {
                editor.buffer.insert_text(replacement);
            }
            editor.ensure_layout(&fonts, 2.0);
            editor.set_mode(EditorMode::LivePreview);
            compare_with_fresh(&mut editor, &fonts);
        }
    }
}
