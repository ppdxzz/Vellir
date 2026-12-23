use std::ops::Range;

use cpui::{Color, Font, Frame, Rect, Response, TextDirection, Theme, Ui};

use crate::markdown::{
    InlineSpan, LineKind, TableAlign, TableCell, TableRowKind, line_prefix_bytes,
    parse_inline_spans, prefix_marker_range,
};
use crate::math::paint_display_math;
use crate::mermaid::paint_mermaid;
use crate::syntax::{highlight_line, token_color_with_palette};

use super::inline::{
    aligned_cell_x, build_row_runs, callout_accent_color, measure_inline_spans, styled_font,
    table_cell_pad_x,
};
use super::{
    ActiveTableCell, BODY_FONT_SIZE, DisplayMathVisual, EditorMode, EditorView,
    IMAGE_PLACEHOLDER_H, IMAGE_SOURCE_BAR_H, ImageDisplay, MATH_SOURCE_BAR_H, MERMAID_HEADER_H,
    MermaidVisual, SOURCE_GUTTER_WIDTH, TABLE_FONT_SIZE, TABLE_TOOLBAR_H, TableAction,
    TableToolbarButton, VisualRow,
};

impl EditorView {
    /// Draws the visible portion of the document directly onto CPUI's CPU framebuffer.
    pub fn paint(&mut self, frame: &mut Frame<'_>, rect: Rect) {
        let theme = self.theme_spec.ui;
        frame.rect(rect, theme.background);

        let visible_top = self.scroll_y - 48.0;
        let visible_bottom = self.scroll_y + rect.h + 48.0;
        let (caret_line, caret_col) = self.buffer.byte_to_line_col(self.buffer.caret());
        let sel_range = self.buffer.selection_range();
        let active_cell = if self.mode == EditorMode::LivePreview {
            self.active_table_cell()
        } else {
            None
        };

        // Source mode gutter background & divider.
        if self.mode == EditorMode::Source {
            let gutter_rect = Rect::new(rect.x, rect.y, SOURCE_GUTTER_WIDTH, rect.h);
            frame.rect(gutter_rect, theme.muted.alpha(0.4));
            frame.rect(
                Rect::new(rect.x + SOURCE_GUTTER_WIDTH - 1.0, rect.y, 1.0, rect.h),
                theme.border,
            );
        }

        let start_idx = self.first_visible_row_idx(visible_top);
        for row in &self.layout.rows[start_idx..] {
            if row.height <= 0.0 {
                continue;
            }
            if row.y + row.height < visible_top {
                continue;
            }
            if row.y > visible_bottom {
                break;
            }

            let screen_y = rect.y + row.y - self.scroll_y;
            let line_idx = row.line_idx;
            let line_text = &self.layout.line_texts[line_idx];
            let kind = &self.layout.line_kinds[line_idx];
            let is_active = self.is_line_active(line_idx, caret_line, &sel_range);

            // Subtle active-line band ONLY in Source mode.
            if self.mode == EditorMode::Source && self.focused && line_idx == caret_line {
                let hl_rect = Rect::new(
                    rect.x + SOURCE_GUTTER_WIDTH,
                    screen_y,
                    (rect.w - SOURCE_GUTTER_WIDTH).max(0.0),
                    row.height,
                );
                frame.rect(hl_rect, theme.muted.alpha(0.45));
            }

            // Source mode line number.
            if self.mode == EditorMode::Source && row.is_first_of_line {
                let num_str = format!("{}", line_idx + 1);
                let num_font = Font::mono(11.5).tabular_nums();
                let num_w = frame.measure(num_font, &num_str);
                let num_color = if line_idx == caret_line {
                    theme.foreground
                } else {
                    theme.muted_foreground.alpha(0.65)
                };
                frame.text(
                    num_font,
                    (
                        rect.x + SOURCE_GUTTER_WIDTH - 10.0 - num_w,
                        screen_y + row.baseline,
                    ),
                    &num_str,
                    num_color,
                    rect,
                );
            }

            // GFM Table row ALWAYS renders visually in Live Preview — with Typora-style in-cell editing!
            if self.mode == EditorMode::LivePreview
                && let LineKind::TableRow {
                    table_id,
                    role,
                    is_last_row,
                    cells,
                    alignments,
                } = kind
            {
                let active_col = active_cell
                    .as_ref()
                    .filter(|c| c.line_idx == line_idx)
                    .map(|c| c.col_idx);
                self.paint_table_row(
                    frame,
                    rect,
                    row,
                    screen_y,
                    line_text,
                    *table_id,
                    role,
                    *is_last_row,
                    cells,
                    alignments,
                    active_col,
                    caret_col,
                    &sel_range,
                    theme,
                );
                continue;
            }

            // Standalone image line in Live Preview: render decoded RGBA pixels directly!
            if self.mode == EditorMode::LivePreview
                && let Some(img_display) = &row.image
            {
                let is_caret_row =
                    self.focused && line_idx == caret_line && self.caret_is_on_row(row, caret_col);
                self.paint_image_row(
                    frame,
                    rect,
                    row,
                    screen_y,
                    line_text,
                    img_display,
                    is_active,
                    is_caret_row,
                    caret_col,
                    &sel_range,
                    theme,
                );
                continue;
            }

            // Display math card (`$$ ... $$`) in Live Preview: stacked vertical fractions + live edit!
            if self.mode == EditorMode::LivePreview
                && let Some(math_vis) = &row.display_math
            {
                let is_caret_row =
                    self.focused && line_idx == caret_line && self.caret_is_on_row(row, caret_col);
                self.paint_display_math_row(
                    frame,
                    rect,
                    row,
                    screen_y,
                    line_text,
                    math_vis,
                    is_active,
                    is_caret_row,
                    caret_col,
                    &sel_range,
                    theme,
                );
                continue;
            }

            // Pure-Rust offline Mermaid diagram card (` ```mermaid `) in Live Preview!
            if self.mode == EditorMode::LivePreview
                && let Some(mermaid_vis) = &row.mermaid
            {
                self.paint_mermaid_row(frame, rect, row, screen_y, mermaid_vis, theme);
                continue;
            }

            if self.mode == EditorMode::LivePreview {
                self.paint_block_decoration(frame, rect, row, screen_y, kind, is_active, theme);
            }

            if self.mode == EditorMode::Source {
                self.paint_search_highlights_for_source_row(frame, rect, row, screen_y, line_text, theme);
                self.paint_source_selection(frame, rect, row, screen_y, line_text, &sel_range, theme);
                let is_caret_row =
                    self.focused && line_idx == caret_line && self.caret_is_on_row(row, caret_col);
                self.paint_source_row(
                    frame,
                    rect,
                    row,
                    screen_y,
                    line_text,
                    kind,
                    is_caret_row,
                    caret_col,
                    theme,
                );
            } else {
                // Live Preview: unified smart-inline pipeline (zero jump, only expands the span
                // the caret is currently touching!).
                let is_caret_row =
                    self.focused && line_idx == caret_line && self.caret_is_on_row(row, caret_col);
                self.paint_live_preview_row(
                    frame,
                    rect,
                    row,
                    screen_y,
                    line_text,
                    kind,
                    is_active,
                    is_caret_row,
                    caret_col,
                    &sel_range,
                    theme,
                );
            }
        }

        // Paint the floating mini table toolbar above the currently active table in Live Preview.
        if self.mode == EditorMode::LivePreview
            && self.focused
            && let Some(cell) = &active_cell
        {
            self.paint_table_toolbar(frame, rect, cell, theme);
        }

        self.paint_scrollbar(frame, rect, theme);
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_table_row(
        &self,
        frame: &mut Frame<'_>,
        clip: Rect,
        row: &VisualRow,
        screen_y: f32,
        line_text: &str,
        table_id: usize,
        role: &TableRowKind,
        is_last_row: bool,
        cells: &[TableCell],
        alignments: &[TableAlign],
        active_col: Option<usize>,
        caret_col: usize,
        sel_range: &Range<usize>,
        theme: Theme,
    ) {
        if *role == TableRowKind::Separator {
            return;
        }
        let Some(col_widths) = self.layout.table_col_widths.get(&table_id) else {
            return;
        };
        let table_w: f32 = col_widths.iter().sum();
        let table_x = clip.x + self.table_origin_x(table_w);
        let row_rect = Rect::new(table_x, screen_y, table_w, row.height);

        let is_header = *role == TableRowKind::Header;
        let row_bg = if is_header {
            self.theme_spec.code.header_bg
        } else if row.table_body_index % 2 == 1 {
            self.theme_spec.elevated.alpha(0.45)
        } else {
            theme.background
        };

        // Pixel-aligned crisp fill matching the 1px border grid (no square corners poking past
        // rounded backgrounds).
        frame.rect(row_rect, row_bg);

        let outer_border = theme.border.alpha(0.9);
        if is_header {
            frame.rect(Rect::new(table_x, screen_y, table_w, 1.0), outer_border);
            frame.rect(
                Rect::new(table_x, screen_y + row.height - 1.5, table_w, 1.5),
                theme.border_strong.alpha(0.85),
            );
        } else {
            let bottom_color = if is_last_row {
                outer_border
            } else {
                theme.border.alpha(0.65)
            };
            frame.rect(
                Rect::new(table_x, screen_y + row.height - 1.0, table_w, 1.0),
                bottom_color,
            );
        }
        frame.rect(Rect::new(table_x, screen_y, 1.0, row.height), outer_border);
        frame.rect(
            Rect::new(table_x + table_w - 1.0, screen_y, 1.0, row.height),
            outer_border,
        );

        let cell_font = if is_header {
            Font::ui(TABLE_FONT_SIZE).bold()
        } else {
            Font::ui(TABLE_FONT_SIZE)
        };
        let pad_x = table_cell_pad_x(col_widths.len());
        let baseline_y = screen_y + row.baseline;
        let line_start_byte = self.buffer.line_content_byte_range(row.line_idx).start;
        let mut cell_x = table_x;

        for (col_idx, &col_w) in col_widths.iter().enumerate() {
            if col_idx > 0 {
                frame.rect(
                    Rect::new(cell_x, screen_y, 1.0, row.height),
                    theme.border.alpha(0.32),
                );
            }

            let is_active_cell = self.focused && active_col == Some(col_idx);
            let cell = cells.get(col_idx);
            let align = alignments.get(col_idx).copied().unwrap_or(TableAlign::Left);
            let inner_clip = Rect::new(
                cell_x + 4.0,
                screen_y,
                (col_w - 8.0).max(0.0),
                row.height,
            )
            .intersect(clip);

            // Subtle accent ring around the cell currently being edited.
            if is_active_cell {
                frame.rect(
                    Rect::new(cell_x + 1.0, screen_y + 1.0, (col_w - 2.0).max(0.0), row.height - 2.0),
                    theme.accent.alpha(0.08),
                );
                let ring = theme.accent.alpha(0.7);
                frame.rect(Rect::new(cell_x, screen_y, col_w, 1.5), ring);
                frame.rect(Rect::new(cell_x, screen_y + row.height - 1.5, col_w, 1.5), ring);
                frame.rect(Rect::new(cell_x, screen_y, 1.5, row.height), ring);
                frame.rect(Rect::new(cell_x + col_w - 1.5, screen_y, 1.5, row.height), ring);
            }

            if is_active_cell && let Some(cell) = cell {
                // Draw editable raw cell content + selection + IME preedit + caret right inside cell!
                let raw_cell = &line_text[cell.content_range.clone()];
                let raw_w = frame.measure(cell_font, raw_cell)
                    + if self.preedit.is_empty() {
                        0.0
                    } else {
                        frame.measure(cell_font, &self.preedit)
                    };
                let draw_x = aligned_cell_x(cell_x, col_w, raw_w, align, pad_x);
                let cell_metrics = frame.metrics(cell_font);
                let caret_h = (cell_metrics.ascent + cell_metrics.descent).max(16.0);
                let caret_y = baseline_y - cell_metrics.ascent;

                // Cell selection highlight
                let cell_abs_start = line_start_byte + cell.content_range.start;
                let cell_abs_end = line_start_byte + cell.content_range.end;
                if sel_range.start < sel_range.end
                    && sel_range.end > cell_abs_start
                    && sel_range.start < cell_abs_end
                {
                    let ls = sel_range.start.saturating_sub(cell_abs_start);
                    let le = (sel_range.end - cell_abs_start).min(raw_cell.len());
                    let mut spans = Vec::new();
                    frame.selection_spans(
                        cell_font,
                        raw_cell,
                        TextDirection::Ltr,
                        ls..le,
                        |l, r| spans.push((l, r)),
                    );
                    for (l, r) in spans {
                        frame.rounded(
                            Rect::new(draw_x + l, caret_y - 1.0, (r - l).max(4.0), caret_h + 2.0),
                            3.0,
                            theme.selection,
                        );
                    }
                }

                let local_caret = caret_col
                    .saturating_sub(cell.content_range.start)
                    .min(raw_cell.len());

                if !self.preedit.is_empty() {
                    let before = &raw_cell[..local_caret];
                    let after = &raw_cell[local_caret..];
                    let mut x = draw_x;
                    if !before.is_empty() {
                        x = frame.text(cell_font, (x, baseline_y), before, theme.foreground, inner_clip);
                    }
                    let pre_start = x;
                    let pre_end = frame.text(
                        cell_font,
                        (pre_start, baseline_y),
                        &self.preedit,
                        theme.foreground,
                        inner_clip,
                    );
                    frame.rect(
                        Rect::new(pre_start, baseline_y + 2.0, (pre_end - pre_start).max(2.0), 1.5),
                        theme.accent,
                    );
                    if !after.is_empty() {
                        frame.text(cell_font, (pre_end, baseline_y), after, theme.foreground, inner_clip);
                    }
                    let cx = match &self.preedit_cursor {
                        Some(r) => pre_start + frame.measure(cell_font, &self.preedit[..r.end.min(self.preedit.len())]),
                        None => pre_end,
                    };
                    frame.rounded(
                        Rect::new(cx, caret_y, 2.0, caret_h),
                        1.0,
                        theme.accent,
                    );
                } else {
                    if !raw_cell.is_empty() {
                        frame.text(cell_font, (draw_x, baseline_y), raw_cell, theme.foreground, inner_clip);
                    }
                    let cx = draw_x
                        + frame.caret_x(cell_font, raw_cell, TextDirection::Ltr, local_caret);
                    frame.rounded(
                        Rect::new(cx, caret_y, 2.0, caret_h),
                        1.0,
                        theme.accent,
                    );
                }
            } else {
                // Non-active cell: render wrapped multi-line text when needed, otherwise clean inline spans.
                let cell_color = if is_header {
                    self.theme_spec.heading
                } else {
                    theme.foreground.alpha(0.92)
                };
                if let Some(wrapped_row) = &row.table_wrapped_cells
                    && let Some(wrapped_lines) = wrapped_row.get(col_idx)
                    && !wrapped_lines.is_empty()
                {
                    let metrics = frame.metrics(cell_font);
                    let raw_h = (metrics.ascent + metrics.descent).max(cell_font.size);
                    let line_h = (raw_h * 1.32).ceil();
                    let block_h = wrapped_lines.len() as f32 * line_h;
                    let start_y = screen_y
                        + ((row.height - block_h) * 0.5).max(7.0)
                        + (line_h - raw_h) * 0.5
                        + metrics.ascent;
                    for (li, line_txt) in wrapped_lines.iter().enumerate() {
                        if line_txt.is_empty() {
                            continue;
                        }
                        let lw = frame.measure(cell_font, line_txt);
                        let dx = aligned_cell_x(cell_x, col_w, lw, align, pad_x);
                        frame.text(
                            cell_font,
                            (dx, start_y + li as f32 * line_h),
                            line_txt,
                            cell_color,
                            inner_clip,
                        );
                    }
                } else {
                    let cell_text = cell.map(|c| c.text.as_str()).unwrap_or("");
                    let spans = parse_inline_spans(cell_text);
                    let measured_w = measure_inline_spans(frame, cell_font, &spans);
                    let mut draw_x = aligned_cell_x(cell_x, col_w, measured_w, align, pad_x);
                    for span in &spans {
                        draw_x = self.paint_inline_span(
                            frame,
                            inner_clip,
                            cell_font,
                            row.height,
                            screen_y,
                            baseline_y,
                            draw_x,
                            span,
                            cell_color,
                            false,
                            theme,
                        );
                    }
                }
            }

            cell_x += col_w;
        }
    }

    fn paint_table_toolbar(
        &self,
        frame: &mut Frame<'_>,
        clip: Rect,
        cell: &ActiveTableCell,
        theme: Theme,
    ) {
        let buttons = self.compute_table_toolbar_buttons(cell);
        if buttons.is_empty() {
            return;
        }
        let left = buttons.first().unwrap().rect.x - 4.0;
        let right = buttons.last().unwrap().rect.x + buttons.last().unwrap().rect.w + 4.0;
        let top = buttons.first().unwrap().rect.y - 2.0;
        let bar_rect = Rect::new(
            clip.x + left,
            clip.y + top,
            right - left,
            TABLE_TOOLBAR_H + 4.0,
        );

        frame.rounded(bar_rect, 6.0, theme.surface);
        // Subtle 1px border around floating toolbar
        frame.rect(Rect::new(bar_rect.x, bar_rect.y, bar_rect.w, 1.0), theme.border);
        frame.rect(
            Rect::new(bar_rect.x, bar_rect.y + bar_rect.h - 1.0, bar_rect.w, 1.0),
            theme.border,
        );
        frame.rect(Rect::new(bar_rect.x, bar_rect.y, 1.0, bar_rect.h), theme.border);
        frame.rect(
            Rect::new(bar_rect.x + bar_rect.w - 1.0, bar_rect.y, 1.0, bar_rect.h),
            theme.border,
        );

        let font = Font::ui(11.5);
        let metrics = frame.metrics(font);
        let raw_h = metrics.ascent + metrics.descent;

        for btn in buttons {
            let r = Rect::new(
                clip.x + btn.rect.x,
                clip.y + btn.rect.y,
                btn.rect.w,
                btn.rect.h,
            );
            let hovered = self.hovered_table_action == Some(btn.action);
            if btn.active {
                frame.rounded(r, 4.0, theme.accent.alpha(0.22));
            } else if hovered && btn.enabled {
                frame.rounded(r, 4.0, theme.muted);
            }
            let color = if !btn.enabled {
                theme.muted_foreground.alpha(0.35)
            } else if btn.active {
                theme.accent
            } else {
                theme.foreground.alpha(0.9)
            };
            let w = frame.measure(font, btn.label);
            let tx = r.x + (r.w - w) * 0.5;
            let ty = r.y + (r.h - raw_h) * 0.5 + metrics.ascent;
            frame.text(font, (tx, ty), btn.label, color, clip);
        }
    }

    fn compute_table_toolbar_buttons(&self, cell: &ActiveTableCell) -> Vec<TableToolbarButton> {
        let Some(table) = self.layout.tables.get(cell.table_id) else {
            return Vec::new();
        };
        let Some(&header_row_idx) = self.layout.line_first_row.get(table.header_line) else {
            return Vec::new();
        };
        let Some(header_row) = self.layout.rows.get(header_row_idx) else {
            return Vec::new();
        };
        let Some(col_widths) = self.layout.table_col_widths.get(&cell.table_id) else {
            return Vec::new();
        };
        let table_w: f32 = col_widths.iter().sum();
        let bar_y = header_row.y - self.scroll_y - TABLE_TOOLBAR_H - 5.0;
        let current_align = table
            .alignments
            .get(cell.col_idx)
            .copied()
            .unwrap_or(TableAlign::Left);
        let can_del_row = cell.role == TableRowKind::Body;
        let can_del_col = table.col_count > 1;

        let s = self.locale.strings();
        let specs: [(&'static str, f32, TableAction, bool, bool); 7] = [
            ("L", 22.0, TableAction::Align(TableAlign::Left), current_align == TableAlign::Left, true),
            ("C", 22.0, TableAction::Align(TableAlign::Center), current_align == TableAlign::Center, true),
            ("R", 22.0, TableAction::Align(TableAlign::Right), current_align == TableAlign::Right, true),
            (s.tbl_add_row, 42.0, TableAction::AddRow, false, true),
            (s.tbl_del_row, 40.0, TableAction::DeleteRow, false, can_del_row),
            (s.tbl_add_col, 40.0, TableAction::AddCol, false, true),
            (s.tbl_del_col, 38.0, TableAction::DeleteCol, false, can_del_col),
        ];

        let total_w: f32 = specs.iter().map(|s| s.1).sum::<f32>() + (specs.len() as f32 - 1.0) * 3.0;
        let table_x = self.table_origin_x(table_w);
        let mut x = (table_x + table_w - total_w - 4.0).max(table_x);
        let mut out = Vec::with_capacity(specs.len());
        for (label, w, action, active, enabled) in specs {
            out.push(TableToolbarButton {
                rect: Rect::new(x, bar_y, w, TABLE_TOOLBAR_H),
                label,
                action,
                active,
                enabled,
            });
            x += w + 3.0;
        }
        out
    }

    pub(super) fn table_toolbar_action_at_pointer(&self, ui: &Ui<'_>, response: &Response) -> Option<TableAction> {
        if self.mode != EditorMode::LivePreview || !self.focused {
            return None;
        }
        let (px, py) = ui.pointer()?;
        let rect = response.rect();
        let lx = px - rect.x;
        let ly = py - rect.y;
        let cell = self.active_table_cell()?;
        for btn in self.compute_table_toolbar_buttons(&cell) {
            if btn.enabled && btn.rect.contains(lx, ly) {
                return Some(btn.action);
            }
        }
        None
    }

    pub(super) fn execute_table_action(&mut self, action: TableAction) {
        let Some(cell) = self.active_table_cell() else {
            return;
        };
        let Some(table) = self.layout.tables.get(cell.table_id).cloned() else {
            return;
        };
        match action {
            TableAction::Align(align) => {
                self.buffer
                    .table_set_column_align(table.separator_line, cell.col_idx, align);
            }
            TableAction::AddRow => {
                let target_after = if cell.line_idx == table.header_line {
                    table.separator_line
                } else {
                    cell.line_idx
                };
                self.buffer
                    .table_insert_row_after(target_after, table.col_count);
            }
            TableAction::DeleteRow => {
                if cell.role == TableRowKind::Body {
                    let fallback = if cell.line_idx > table.separator_line + 1 {
                        cell.line_idx - 1
                    } else {
                        table.header_line
                    };
                    self.buffer.table_delete_body_row(cell.line_idx, fallback);
                }
            }
            TableAction::AddCol => {
                self.buffer
                    .table_add_column(table.header_line, table.separator_line, table.last_line);
            }
            TableAction::DeleteCol => {
                if table.col_count > 1 {
                    self.buffer
                        .table_delete_column(table.header_line, table.last_line, cell.col_idx);
                }
            }
        }
        self.need_scroll_to_caret = true;
        self.bump_paint();
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_image_row(
        &self,
        frame: &mut Frame<'_>,
        clip: Rect,
        row: &VisualRow,
        screen_y: f32,
        line_text: &str,
        img_display: &ImageDisplay,
        is_active: bool,
        is_caret_row: bool,
        caret_col: usize,
        sel_range: &Range<usize>,
        theme: Theme,
    ) {
        let content_x = clip.x + self.layout.content_x;
        let content_w = self.layout.content_w;

        let rendered = img_display
            .resolved_path
            .as_deref()
            .and_then(|p| self.images.get_cached(p, img_display.phys_w, img_display.phys_h));

        if let Some(rendered) = &rendered {
            let img_x = (content_x + ((content_w - img_display.img_w) * 0.5).max(0.0)).round();
            let img_y = (screen_y + 8.0).round();
            let img_rect = Rect::new(img_x, img_y, img_display.img_w, img_display.img_h);
            // Subtle crisp 1px border around the image
            frame.rounded(
                Rect::new(
                    img_rect.x - 1.0,
                    img_rect.y - 1.0,
                    img_rect.w + 2.0,
                    img_rect.h + 2.0,
                ),
                5.0,
                theme.border,
            );
            // Blit pre-resampled Retina pixels 1:1 with zero nearest-neighbor blur!
            frame.pixels(
                (img_rect.x, img_rect.y),
                rendered.phys_w,
                rendered.phys_h,
                &rendered.rgba,
                clip,
            );
        } else if img_display.img_w > 0.0 && img_display.img_h > 0.0 {
            // Subtle loading skeleton while background thread decodes & resamples.
            let img_x = (content_x + ((content_w - img_display.img_w) * 0.5).max(0.0)).round();
            let img_y = (screen_y + 8.0).round();
            frame.rounded(
                Rect::new(img_x, img_y, img_display.img_w, img_display.img_h),
                5.0,
                theme.muted.alpha(0.5),
            );
        } else {
            // Subtle missing-image card
            let card = Rect::new(
                content_x,
                screen_y + 6.0,
                content_w,
                IMAGE_PLACEHOLDER_H - 12.0,
            );
            frame.rounded(card, 6.0, theme.muted.alpha(0.6));
            let font = Font::ui(13.0);
            let m = frame.metrics(font);
            let s = self.locale.strings();
            let label = if img_display.target.starts_with("http://")
                || img_display.target.starts_with("https://")
            {
                format!("{}{}", s.remote_image_label, img_display.target)
            } else {
                format!("{}{}", s.missing_image_label, img_display.target)
            };
            frame.text(
                font,
                (
                    card.x + 12.0,
                    card.y + (card.h - m.ascent - m.descent) * 0.5 + m.ascent,
                ),
                &label,
                theme.muted_foreground,
                card.intersect(clip),
            );
        }

        // When the cursor is on this image line, show the editable Markdown syntax cleanly in a
        // slim strip right under the image so you can edit alt/path/width losslessly.
        if is_active {
            let bar_y = screen_y + row.height - IMAGE_SOURCE_BAR_H - 2.0;
            let bar_rect = Rect::new(content_x, bar_y, content_w, IMAGE_SOURCE_BAR_H);
            frame.rounded(bar_rect, 4.0, theme.muted.alpha(0.75));
            let font = Font::mono(12.5);
            let m = frame.metrics(font);
            let base_y = bar_y + (IMAGE_SOURCE_BAR_H - m.ascent - m.descent) * 0.5 + m.ascent;
            let text_x = bar_rect.x + 8.0;
            let bar_clip = bar_rect.intersect(clip);

            let line_start_byte = self.buffer.line_content_byte_range(row.line_idx).start;
            if sel_range.start < sel_range.end
                && sel_range.end > line_start_byte
                && sel_range.start < line_start_byte + line_text.len()
            {
                let ls = sel_range.start.saturating_sub(line_start_byte);
                let le = (sel_range.end - line_start_byte).min(line_text.len());
                let mut spans = Vec::new();
                frame.selection_spans(font, line_text, TextDirection::Ltr, ls..le, |l, r| {
                    spans.push((l, r));
                });
                for (l, r) in spans {
                    frame.rounded(
                        Rect::new(text_x + l, bar_y + 3.0, (r - l).max(4.0), IMAGE_SOURCE_BAR_H - 6.0),
                        2.0,
                        theme.selection,
                    );
                }
            }

            let local_caret = caret_col.min(line_text.len());
            if is_caret_row && !self.preedit.is_empty() {
                let before = &line_text[..local_caret];
                let after = &line_text[local_caret..];
                let mut x = text_x;
                if !before.is_empty() {
                    x = frame.text(font, (x, base_y), before, theme.foreground, bar_clip);
                }
                let pre_end = frame.text(font, (x, base_y), &self.preedit, theme.foreground, bar_clip);
                frame.rect(Rect::new(x, base_y + 2.0, (pre_end - x).max(2.0), 1.5), theme.accent);
                if !after.is_empty() {
                    frame.text(font, (pre_end, base_y), after, theme.foreground, bar_clip);
                }
                frame.rounded(
                    Rect::new(pre_end, bar_y + 4.0, 2.0, IMAGE_SOURCE_BAR_H - 8.0),
                    1.0,
                    theme.accent,
                );
            } else {
                frame.text(font, (text_x, base_y), line_text, theme.foreground, bar_clip);
                if is_caret_row {
                    let cx = text_x + frame.caret_x(font, line_text, TextDirection::Ltr, local_caret);
                    frame.rounded(
                        Rect::new(cx, bar_y + 4.0, 2.0, IMAGE_SOURCE_BAR_H - 8.0),
                        1.0,
                        theme.accent,
                    );
                }
            }
        } else if rendered.is_some() && !img_display.alt.is_empty() {
            // Subtle centered caption beneath the image when inactive.
            let cap_font = Font::ui(12.0);
            let m = frame.metrics(cap_font);
            let cap_w = frame.measure(cap_font, &img_display.alt);
            let cap_x = content_x + ((content_w - cap_w) * 0.5).max(0.0);
            let cap_y = screen_y + img_display.img_h + 12.0 + m.ascent;
            frame.text(
                cap_font,
                (cap_x, cap_y),
                &img_display.alt,
                theme.muted_foreground.alpha(0.85),
                clip,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_display_math_row(
        &self,
        frame: &mut Frame<'_>,
        clip: Rect,
        row: &VisualRow,
        screen_y: f32,
        line_text: &str,
        math_vis: &DisplayMathVisual,
        is_active: bool,
        is_caret_row: bool,
        caret_col: usize,
        sel_range: &Range<usize>,
        theme: Theme,
    ) {
        let content_x = clip.x + self.layout.content_x;
        let content_w = self.layout.content_w;
        let card_h = math_vis.formula_h + 14.0;
        let card_rect = Rect::new(content_x - 10.0, screen_y + 2.0, content_w + 20.0, card_h);
        let is_expanded_block =
            !math_vis.single_line && self.layout.active_special_block == Some(row.line_idx);
        let corners = if is_expanded_block {
            [6.0, 6.0, 0.0, 0.0]
        } else {
            [6.0, 6.0, 6.0, 6.0]
        };
        frame.rounded(card_rect, corners, theme.surface.alpha(0.85));
        frame.stroke_rounded(
            card_rect,
            6.0,
            cpui::StrokeStyle::new(1.0),
            theme.border.alpha(0.85),
            clip,
        );

        // Render each non-empty math line stacked cleanly inside the card.
        let math_lines: Vec<&str> = math_vis
            .expr
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect();
        if math_lines.is_empty() {
            let font = Font::ui(12.5);
            let m = frame.metrics(font);
            frame.text(
                font,
                (
                    card_rect.x + 14.0,
                    card_rect.y + (card_rect.h - m.ascent - m.descent) * 0.5 + m.ascent,
                ),
                self.locale.strings().math_empty_hint,
                theme.muted_foreground,
                clip,
            );
        } else {
            let per_h = math_vis.formula_h / math_lines.len() as f32;
            let mut ly = card_rect.y + 7.0;
            for expr_line in math_lines {
                let box_rect = Rect::new(card_rect.x + 8.0, ly, card_rect.w - 16.0, per_h);
                paint_display_math(frame, box_rect, card_rect.intersect(clip), expr_line, theme);
                ly += per_h;
            }
        }

        // For single-line `$$ expr $$`, reveal an inline monospace strip underneath when active.
        if math_vis.single_line && is_active {
            let bar_y = screen_y + row.height - MATH_SOURCE_BAR_H - 2.0;
            let bar_rect = Rect::new(content_x, bar_y, content_w, MATH_SOURCE_BAR_H);
            frame.rounded(bar_rect, 4.0, theme.muted.alpha(0.75));
            let font = Font::mono(12.5);
            let m = frame.metrics(font);
            let base_y = bar_y + (MATH_SOURCE_BAR_H - m.ascent - m.descent) * 0.5 + m.ascent;
            let text_x = bar_rect.x + 8.0;
            let bar_clip = bar_rect.intersect(clip);

            let line_start_byte = self.buffer.line_content_byte_range(row.line_idx).start;
            if sel_range.start < sel_range.end
                && sel_range.end > line_start_byte
                && sel_range.start < line_start_byte + line_text.len()
            {
                let ls = sel_range.start.saturating_sub(line_start_byte);
                let le = (sel_range.end - line_start_byte).min(line_text.len());
                let mut spans = Vec::new();
                frame.selection_spans(font, line_text, TextDirection::Ltr, ls..le, |l, r| {
                    spans.push((l, r));
                });
                for (l, r) in spans {
                    frame.rounded(
                        Rect::new(text_x + l, bar_y + 3.0, (r - l).max(4.0), MATH_SOURCE_BAR_H - 6.0),
                        2.0,
                        theme.selection,
                    );
                }
            }

            let local_caret = caret_col.min(line_text.len());
            if is_caret_row && !self.preedit.is_empty() {
                let before = &line_text[..local_caret];
                let after = &line_text[local_caret..];
                let mut x = text_x;
                if !before.is_empty() {
                    x = frame.text(font, (x, base_y), before, theme.foreground, bar_clip);
                }
                let pre_end = frame.text(font, (x, base_y), &self.preedit, theme.foreground, bar_clip);
                frame.rect(Rect::new(x, base_y + 2.0, (pre_end - x).max(2.0), 1.5), theme.accent);
                if !after.is_empty() {
                    frame.text(font, (pre_end, base_y), after, theme.foreground, bar_clip);
                }
                frame.rounded(
                    Rect::new(pre_end, bar_y + 4.0, 2.0, MATH_SOURCE_BAR_H - 8.0),
                    1.0,
                    theme.accent,
                );
            } else {
                frame.text(font, (text_x, base_y), line_text, theme.foreground, bar_clip);
                if is_caret_row {
                    let cx = text_x + frame.caret_x(font, line_text, TextDirection::Ltr, local_caret);
                    frame.rounded(
                        Rect::new(cx, bar_y + 4.0, 2.0, MATH_SOURCE_BAR_H - 8.0),
                        1.0,
                        theme.accent,
                    );
                }
            }
        }
    }

    fn paint_mermaid_row(
        &self,
        frame: &mut Frame<'_>,
        clip: Rect,
        row: &VisualRow,
        screen_y: f32,
        mermaid_vis: &MermaidVisual,
        theme: Theme,
    ) {
        let content_x = clip.x + self.layout.content_x;
        let content_w = self.layout.content_w;
        let is_expanded = self.layout.active_special_block == Some(row.line_idx);
        let card_rect = Rect::new(
            content_x - 10.0,
            screen_y,
            content_w + 20.0,
            row.height,
        );
        let corners = if is_expanded {
            [6.0, 6.0, 0.0, 0.0]
        } else {
            [6.0, 6.0, 6.0, 6.0]
        };
        frame.rounded(card_rect, corners, theme.surface.alpha(0.7));
        frame.stroke_rounded(
            card_rect,
            6.0,
            cpui::StrokeStyle::new(1.0),
            theme.border,
            clip,
        );

        // Slim header bar with "Mermaid" badge + "Click to edit" hint + Copy button
        let hdr_rect = Rect::new(card_rect.x, card_rect.y, card_rect.w, MERMAID_HEADER_H);
        frame.rounded(hdr_rect, [6.0, 6.0, 0.0, 0.0], theme.muted.alpha(0.65));
        frame.rect(
            Rect::new(hdr_rect.x, hdr_rect.y + MERMAID_HEADER_H - 1.0, hdr_rect.w, 1.0),
            theme.border.alpha(0.8),
        );

        let badge_font = Font::mono(11.0).bold();
        let bm = frame.metrics(badge_font);
        let by = hdr_rect.y + (MERMAID_HEADER_H - bm.ascent - bm.descent) * 0.5 + bm.ascent;
        frame.text(
            badge_font,
            (hdr_rect.x + 12.0, by),
            "Mermaid",
            theme.accent,
            clip,
        );

        let s = self.locale.strings();
        let hint_font = Font::ui(11.0);
        let hint_text = if is_expanded {
            s.mermaid_editing_hint
        } else {
            s.mermaid_edit_hint
        };
        frame.text(
            hint_font,
            (hdr_rect.x + 76.0, by),
            hint_text,
            theme.muted_foreground.alpha(0.75),
            clip,
        );

        // Reuse the unified Copy button pill on top-right!
        let copy_rect = self.code_copy_button_rect(row);
        let screen_btn = Rect::new(
            clip.x + copy_rect.x,
            clip.y + copy_rect.y,
            copy_rect.w,
            copy_rect.h,
        );
        let is_copied = self
            .copied_fence
            .is_some_and(|(line, _)| line == row.line_idx);
        let is_hovered = self.hovered_copy_fence == Some(row.line_idx);
        if is_copied {
            frame.rounded(screen_btn, 4.0, theme.accent.alpha(0.2));
        } else if is_hovered {
            frame.rounded(screen_btn, 4.0, theme.border.alpha(0.9));
        } else {
            frame.rounded(screen_btn, 4.0, theme.surface.alpha(0.75));
        }
        let btn_label = if is_copied { s.copied_btn } else { s.copy_btn };
        let btn_font = Font::ui(11.0);
        let m = frame.metrics(btn_font);
        let lw = frame.measure(btn_font, btn_label);
        frame.text(
            btn_font,
            (
                screen_btn.x + (screen_btn.w - lw) * 0.5,
                screen_btn.y + (screen_btn.h - m.ascent - m.descent) * 0.5 + m.ascent,
            ),
            btn_label,
            if is_copied {
                theme.accent
            } else {
                theme.muted_foreground
            },
            clip,
        );

        // Paint the pure-Rust vector diagram inside the card body!
        let diag_rect = Rect::new(
            card_rect.x + 6.0,
            card_rect.y + MERMAID_HEADER_H + 4.0,
            card_rect.w - 12.0,
            mermaid_vis.diagram_h,
        );
        paint_mermaid(
            frame,
            diag_rect,
            diag_rect.intersect(clip),
            &mermaid_vis.source,
            theme,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_live_preview_row(
        &self,
        frame: &mut Frame<'_>,
        clip: Rect,
        row: &VisualRow,
        screen_y: f32,
        line_text: &str,
        kind: &LineKind,
        is_active: bool,
        is_caret_row: bool,
        caret_col: usize,
        sel_range: &Range<usize>,
        theme: Theme,
    ) {
        let baseline_y = screen_y + row.baseline;
        let x0 = clip.x + row.text_x;

        // Typora-style: keep block visuals (bullets, checkboxes, numbers, quotes, headings) clean
        // and steady even while editing — never flash `- ` or `## ` in the margin!
        let _ = is_active;

        // Subtle placeholder hint when editing a completely empty document (capped at body size
        // so it never overflows on narrow windows at 150% zoom).
        if self.buffer.len_bytes() == 0 && self.preedit.is_empty() && row.line_idx == 0 {
            let ph_font = Font::ui(BODY_FONT_SIZE.min(row.font.size));
            frame.text(
                ph_font,
                (x0, baseline_y),
                self.locale.strings().empty_doc_placeholder,
                theme.muted_foreground.alpha(0.55),
                clip,
            );
        }

        // Inactive empty/rule/fence lines have no body text to draw.
        if !is_active
            && matches!(
                kind,
                LineKind::Empty
                    | LineKind::Rule
                    | LineKind::CodeFence { .. }
                    | LineKind::FrontmatterFence { .. }
                    | LineKind::MathFence { .. }
            )
        {
            return;
        }

        // Frontmatter property row: crisp 2-column Key / Value card (with tag pills!) when inactive,
        // seamless editable monospace `key: value` when active!
        if let LineKind::FrontmatterLine { key, value } = kind
            && !is_active
        {
            let key_font = Font::ui(12.5).bold();
            let val_font = Font::ui(13.0);
            frame.text(
                key_font,
                (x0, baseline_y),
                key,
                theme.muted_foreground,
                clip,
            );
            let trimmed = value.trim();
            if trimmed.starts_with('[') && trimmed.ends_with(']') && trimmed.len() >= 2 {
                let pill_font = Font::ui(11.5);
                let pm = frame.metrics(pill_font);
                let pill_h = (row.height - 6.0).max(16.0);
                let pill_y = screen_y + (row.height - pill_h) * 0.5;
                let pill_base = pill_y + (pill_h - pm.ascent - pm.descent) * 0.5 + pm.ascent;
                let mut tx = x0 + 116.0;
                for raw_tag in trimmed[1..trimmed.len() - 1].split(',') {
                    let tag = raw_tag.trim().trim_matches('"').trim_matches('\'');
                    if tag.is_empty() {
                        continue;
                    }
                    let tw = frame.measure(pill_font, tag);
                    let pw = tw + 14.0;
                    frame.rounded(
                        Rect::new(tx, pill_y, pw, pill_h),
                        pill_h * 0.5,
                        theme.accent.alpha(0.13),
                    );
                    frame.text(
                        pill_font,
                        (tx + 7.0, pill_base),
                        tag,
                        self.theme_spec.link,
                        clip,
                    );
                    tx += pw + 6.0;
                }
            } else {
                frame.text(
                    val_font,
                    (x0 + 116.0, baseline_y),
                    value,
                    theme.foreground.alpha(0.92),
                    clip,
                );
            }
            return;
        }

        // Obsidian/GitHub Callout header: colored icon + bold title when inactive,
        // editable raw `> [!TYPE] Title` when active!
        if let LineKind::CalloutHeader {
            kind: ckind, title, ..
        } = kind
            && !is_active
        {
            let fa = if self.typography.focus_mode { 0.35 } else { 1.0 };
            let accent = callout_accent_color(*ckind, theme).alpha(fa);
            let title_font = Font::ui(14.5 * self.font_scale).bold();
            let ix = frame.text(title_font, (x0, baseline_y), ckind.icon_glyph(), accent, clip);
            frame.text(title_font, (ix + 8.0, baseline_y), title, accent, clip);
            return;
        }

        let slice = &line_text[row.byte_range.clone()];
        let line_start_byte = self.buffer.line_content_byte_range(row.line_idx).start;
        let row_abs_start = line_start_byte + row.byte_range.start;
        let row_abs_end = line_start_byte + row.byte_range.end;

        // Code blocks / rules / fences / active frontmatter / active callout header / math blocks
        // draw as plain monospace (with syntax highlighting for code).
        if matches!(
            kind,
            LineKind::CodeBlockLine { .. }
                | LineKind::CodeFence { .. }
                | LineKind::Rule
                | LineKind::FrontmatterFence { .. }
                | LineKind::FrontmatterLine { .. }
                | LineKind::CalloutHeader { .. }
                | LineKind::MathFence { .. }
                | LineKind::MathBlockLine { .. }
        ) {
            self.paint_search_highlights_for_source_row(frame, clip, row, screen_y, line_text, theme);
            self.paint_source_selection(frame, clip, row, screen_y, line_text, sel_range, theme);
            self.paint_source_row(
                frame,
                clip,
                row,
                screen_y,
                line_text,
                kind,
                is_caret_row,
                caret_col,
                theme,
            );
            return;
        }

        let spec = self.theme_spec;
        let dim_for_focus = self.typography.focus_mode && !is_active;
        let base_color_raw = match kind {
            LineKind::Heading { .. } => spec.heading,
            LineKind::Quote { .. } => theme.muted_foreground,
            LineKind::TaskItem { checked: true, .. } => theme.muted_foreground,
            _ => theme.foreground,
        };
        let strike_whole = matches!(kind, LineKind::TaskItem { checked: true, .. });

        let local_caret_opt = if is_caret_row {
            Some(caret_col.saturating_sub(row.byte_range.start).min(slice.len()))
        } else {
            None
        };

        let local_sel_opt = if sel_range.start < sel_range.end
            && sel_range.end > row_abs_start
            && sel_range.start < row_abs_end
        {
            let ls = sel_range.start.saturating_sub(row_abs_start);
            let le = (sel_range.end - row_abs_start).min(slice.len());
            Some(ls..le)
        } else {
            None
        };

        let line_end_byte = line_start_byte + line_text.len();
        let line_caret_opt = if is_active { Some(caret_col) } else { None };
        let line_sel_opt = if sel_range.start < sel_range.end
            && sel_range.end > line_start_byte
            && sel_range.start < line_end_byte
        {
            let ls = sel_range.start.saturating_sub(line_start_byte);
            let le = (sel_range.end - line_start_byte).min(line_text.len());
            Some(ls..le)
        } else {
            None
        };

        let content_start = line_prefix_bytes(kind).min(line_text.len());
        let runs = build_row_runs(
            line_text,
            content_start,
            row.byte_range.clone(),
            row.font,
            line_caret_opt,
            line_sel_opt.as_ref(),
        );

        // Empty-line selection marker
        if slice.is_empty()
            && sel_range.start < sel_range.end
            && sel_range.start <= row_abs_start
            && sel_range.end > row_abs_start
        {
            frame.rounded(
                Rect::new(x0, screen_y + 2.0, 8.0, row.height - 4.0),
                2.0,
                theme.selection,
            );
        }

        let mut cursor_x = x0;
        let mut caret_drawn = false;

        for run in &runs {
            let raw_run_text = &slice[run.slice_range.clone()];
            let run_text = run.display_override.as_deref().unwrap_or(raw_run_text);
            let run_start_x = cursor_x + run.pad_left;

            // Paint search match highlights overlapping this run.
            if !self.search_matches.is_empty() && run.display_override.is_none() {
                let run_abs_start = row_abs_start + run.slice_range.start;
                let run_abs_end = row_abs_start + run.slice_range.end;
                for (mi, m) in self.search_matches.iter().enumerate() {
                    if m.end <= run_abs_start {
                        continue;
                    }
                    if m.start >= run_abs_end {
                        break;
                    }
                    let ls = m.start.saturating_sub(run_abs_start);
                    let le = (m.end - run_abs_start).min(raw_run_text.len());
                    let mut spans = Vec::new();
                    frame.selection_spans(run.font, raw_run_text, TextDirection::Ltr, ls..le, |l, r| {
                        spans.push((l, r));
                    });
                    let bg = if self.active_search_match == Some(mi) {
                        theme.warning.alpha(0.55)
                    } else {
                        theme.warning.alpha(0.24)
                    };
                    for (l, r) in spans {
                        frame.rounded(
                            Rect::new(run_start_x + l, screen_y + 2.0, (r - l).max(4.0), row.height - 4.0),
                            3.0,
                            bg,
                        );
                    }
                }
            }

            // Paint selection inside this run.
            if let Some(sel) = &local_sel_opt
                && run.display_override.is_none()
                && sel.end > run.slice_range.start
                && sel.start < run.slice_range.end
            {
                let ls = sel.start.saturating_sub(run.slice_range.start);
                let le = (sel.end - run.slice_range.start).min(raw_run_text.len());
                let mut spans = Vec::new();
                frame.selection_spans(run.font, raw_run_text, TextDirection::Ltr, ls..le, |l, r| {
                    spans.push((l, r));
                });
                for (l, r) in spans {
                    frame.rounded(
                        Rect::new(run_start_x + l, screen_y + 2.0, (r - l).max(4.0), row.height - 4.0),
                        3.0,
                        theme.selection,
                    );
                }
            }

            let color_raw = if run.is_marker {
                theme.muted_foreground.alpha(0.65)
            } else if run.style.link || run.style.wikilink {
                spec.link
            } else if run.style.code {
                spec.inline_code_fg
            } else {
                base_color_raw
            };
            let color = if dim_for_focus {
                color_raw.alpha(0.32)
            } else {
                color_raw
            };

            let caret_in_run = local_caret_opt.is_some_and(|c| {
                !caret_drawn && c >= run.slice_range.start && c <= run.slice_range.end
            });

            // Pill backgrounds for inline code, ==highlight==, [[WikiLink]], and collapsed $math$
            if !run.is_marker
                && (run.style.code
                    || run.style.highlight
                    || run.style.wikilink
                    || (run.style.math && run.display_override.is_some()))
            {
                let extra_pre = if caret_in_run && !self.preedit.is_empty() {
                    frame.measure(run.font, &self.preedit)
                } else {
                    0.0
                };
                let text_w = frame.measure(run.font, run_text) + extra_pre;
                let pill_bg = if run.style.highlight {
                    spec.highlight_bg
                } else if run.style.wikilink {
                    theme.accent.alpha(0.13)
                } else if run.style.math {
                    theme.accent.alpha(0.08)
                } else {
                    spec.inline_code_bg
                };
                let pill_bg = if dim_for_focus {
                    pill_bg.alpha(0.32)
                } else {
                    pill_bg
                };
                let pad_total = (run.pad_left + run.pad_right).max(4.0);
                frame.rounded(
                    Rect::new(
                        cursor_x + 1.0,
                        screen_y + 3.0,
                        text_w + pad_total - 2.0,
                        (row.height - 6.0).max(12.0),
                    ),
                    4.0,
                    pill_bg,
                );
            }

            let end_x = if caret_in_run && !self.preedit.is_empty() {
                let c_rel = local_caret_opt
                    .unwrap()
                    .saturating_sub(run.slice_range.start)
                    .min(run_text.len());
                let before = &run_text[..c_rel];
                let after = &run_text[c_rel..];
                let mut x = run_start_x;
                if !before.is_empty() {
                    x = frame.text(run.font, (x, baseline_y), before, color, clip);
                }
                let pre_start = x;
                let pre_end = frame.text(
                    run.font,
                    (pre_start, baseline_y),
                    &self.preedit,
                    theme.foreground,
                    clip,
                );
                frame.rect(
                    Rect::new(pre_start, baseline_y + 2.5, (pre_end - pre_start).max(2.0), 1.5),
                    theme.accent,
                );
                let cx = match &self.preedit_cursor {
                    Some(r) => {
                        pre_start + frame.measure(run.font, &self.preedit[..r.end.min(self.preedit.len())])
                    }
                    None => pre_end,
                };
                frame.rounded(
                    Rect::new(cx, screen_y + 3.0, 2.0, row.height - 6.0),
                    1.0,
                    theme.accent,
                );
                caret_drawn = true;
                if !after.is_empty() {
                    frame.text(run.font, (pre_end, baseline_y), after, color, clip)
                } else {
                    pre_end
                }
            } else {
                let end = if !run_text.is_empty() {
                    frame.text(run.font, (run_start_x, baseline_y), run_text, color, clip)
                } else {
                    run_start_x
                };
                if caret_in_run {
                    let c_rel = local_caret_opt
                        .unwrap()
                        .saturating_sub(run.slice_range.start)
                        .min(run_text.len());
                    let cx = run_start_x
                        + frame.caret_x(run.font, run_text, TextDirection::Ltr, c_rel);
                    frame.rounded(
                        Rect::new(cx, screen_y + 3.0, 2.0, row.height - 6.0),
                        1.0,
                        theme.accent,
                    );
                    caret_drawn = true;
                }
                end
            };

            if !run.is_marker && (run.style.link || run.style.wikilink) {
                let la = if dim_for_focus { 0.22 } else { 0.6 };
                frame.rect(
                    Rect::new(run_start_x, baseline_y + 2.0, (end_x - run_start_x).max(0.0), 1.0),
                    spec.link.alpha(la),
                );
            }
            if !run.is_marker && (run.style.strikethrough || strike_whole) {
                let sa = if dim_for_focus { 0.28 } else { 0.75 };
                let mid_y = screen_y + row.height * 0.5;
                frame.rect(
                    Rect::new(run_start_x, mid_y, (end_x - run_start_x).max(0.0), 1.0),
                    theme.muted_foreground.alpha(sa),
                );
            }

            cursor_x = end_x + run.pad_right;
        }

        // Empty row caret (or caret at end of empty slice) + IME preedit on empty line!
        if !caret_drawn && local_caret_opt.is_some() {
            if !self.preedit.is_empty() {
                let pre_end = frame.text(
                    row.font,
                    (cursor_x, baseline_y),
                    &self.preedit,
                    theme.foreground,
                    clip,
                );
                frame.rect(
                    Rect::new(cursor_x, baseline_y + 2.5, (pre_end - cursor_x).max(2.0), 1.5),
                    theme.accent,
                );
                let cx = match &self.preedit_cursor {
                    Some(r) => {
                        cursor_x + frame.measure(row.font, &self.preedit[..r.end.min(self.preedit.len())])
                    }
                    None => pre_end,
                };
                frame.rounded(
                    Rect::new(cx, screen_y + 3.0, 2.0, row.height - 6.0),
                    1.0,
                    theme.accent,
                );
            } else {
                frame.rounded(
                    Rect::new(cursor_x, screen_y + 3.0, 2.0, row.height - 6.0),
                    1.0,
                    theme.accent,
                );
            }
        }
    }

    fn paint_search_highlights_for_source_row(
        &self,
        frame: &mut Frame<'_>,
        rect: Rect,
        row: &VisualRow,
        screen_y: f32,
        line_text: &str,
        theme: Theme,
    ) {
        if self.search_matches.is_empty() {
            return;
        }
        let line_start_byte = self.buffer.line_content_byte_range(row.line_idx).start;
        let row_abs_start = line_start_byte + row.byte_range.start;
        let row_abs_end = line_start_byte + row.byte_range.end;
        let slice = &line_text[row.byte_range.clone()];
        let base_x = rect.x + row.text_x;

        for (mi, m) in self.search_matches.iter().enumerate() {
            if m.end <= row_abs_start {
                continue;
            }
            if m.start >= row_abs_end {
                break;
            }
            let ls = m.start.saturating_sub(row_abs_start);
            let le = (m.end - row_abs_start).min(slice.len());
            let mut spans = Vec::new();
            frame.selection_spans(row.font, slice, TextDirection::Ltr, ls..le, |l, r| {
                spans.push((l, r));
            });
            let bg = if self.active_search_match == Some(mi) {
                theme.warning.alpha(0.55)
            } else {
                theme.warning.alpha(0.24)
            };
            for (l, r) in spans {
                frame.rounded(
                    Rect::new(base_x + l, screen_y + 2.0, (r - l).max(4.0), row.height - 4.0),
                    3.0,
                    bg,
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_source_selection(
        &self,
        frame: &mut Frame<'_>,
        rect: Rect,
        row: &VisualRow,
        screen_y: f32,
        line_text: &str,
        sel_range: &Range<usize>,
        theme: Theme,
    ) {
        if sel_range.start >= sel_range.end {
            return;
        }
        let line_start_byte = self.buffer.line_content_byte_range(row.line_idx).start;
        let row_abs_start = line_start_byte + row.byte_range.start;
        let row_abs_end = line_start_byte + row.byte_range.end;

        if sel_range.end > row_abs_start && sel_range.start < row_abs_end {
            let local_start = sel_range.start.saturating_sub(row_abs_start);
            let local_end = (sel_range.end - row_abs_start).min(row.byte_range.len());
            let slice = &line_text[row.byte_range.clone()];
            let base_x = rect.x + row.text_x;
            let mut spans = Vec::new();
            frame.selection_spans(
                row.font,
                slice,
                TextDirection::Ltr,
                local_start..local_end,
                |left, right| spans.push((left, right)),
            );
            for (left, right) in spans {
                let w = (right - left).max(4.0);
                frame.rounded(
                    Rect::new(base_x + left, screen_y + 2.0, w, row.height - 4.0),
                    3.0,
                    theme.selection,
                );
            }
        } else if row.byte_range.is_empty()
            && sel_range.start <= row_abs_start
            && sel_range.end > row_abs_start
        {
            frame.rounded(
                Rect::new(rect.x + row.text_x, screen_y + 2.0, 8.0, row.height - 4.0),
                2.0,
                theme.selection,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_source_row(
        &self,
        frame: &mut Frame<'_>,
        clip: Rect,
        row: &VisualRow,
        screen_y: f32,
        line_text: &str,
        kind: &LineKind,
        is_caret_row: bool,
        caret_col: usize,
        theme: Theme,
    ) {
        let slice = &line_text[row.byte_range.clone()];
        let baseline_y = screen_y + row.baseline;
        let x0 = clip.x + row.text_x;

        let default_color = match kind {
            LineKind::CodeFence { .. }
            | LineKind::FrontmatterFence { .. }
            | LineKind::MathFence { .. }
            | LineKind::Rule => theme.muted_foreground,
            LineKind::Quote { .. } => theme.muted_foreground,
            LineKind::CalloutHeader { kind: ckind, .. } => callout_accent_color(*ckind, theme),
            _ => theme.foreground,
        };

        let caret_in_body = is_caret_row && caret_col >= row.byte_range.start;

        if caret_in_body && !self.preedit.is_empty() {
            let local_caret = caret_col
                .saturating_sub(row.byte_range.start)
                .min(slice.len());
            let before = &slice[..local_caret];
            let after = &slice[local_caret..];

            let mut x = x0;
            if !before.is_empty() {
                x = frame.text(row.font, (x, baseline_y), before, default_color, clip);
            }
            let preedit_start_x = x;
            let preedit_end_x = frame.text(
                row.font,
                (preedit_start_x, baseline_y),
                &self.preedit,
                theme.foreground,
                clip,
            );
            frame.rect(
                Rect::new(
                    preedit_start_x,
                    baseline_y + 2.5,
                    (preedit_end_x - preedit_start_x).max(2.0),
                    1.5,
                ),
                theme.accent,
            );
            let caret_x = match &self.preedit_cursor {
                Some(range) => {
                    preedit_start_x
                        + frame.measure(row.font, &self.preedit[..range.end.min(self.preedit.len())])
                }
                None => preedit_end_x,
            };
            if !after.is_empty() {
                frame.text(
                    row.font,
                    (preedit_end_x, baseline_y),
                    after,
                    default_color,
                    clip,
                );
            }
            frame.rounded(
                Rect::new(caret_x, screen_y + 3.0, 2.0, row.height - 6.0),
                1.0,
                theme.accent,
            );
            return;
        }

        let marker_range = if self.mode == EditorMode::Source && row.is_first_of_line {
            prefix_marker_range(kind)
        } else {
            None
        };

        if let LineKind::CodeBlockLine { lang } = kind
            && !lang.is_empty()
            && !slice.is_empty()
        {
            let tokens = highlight_line(lang, slice);
            let mut x = x0;
            for tok in tokens {
                let col = token_color_with_palette(tok.kind, self.theme_spec.code, theme.foreground);
                x = frame.text(row.font, (x, baseline_y), &slice[tok.range], col, clip);
            }
        } else if let Some(mrange) = marker_range
            && mrange.end <= row.byte_range.end
            && mrange.start >= row.byte_range.start
        {
            let m_start = mrange.start - row.byte_range.start;
            let m_end = mrange.end - row.byte_range.start;
            let mut x = x0;
            if m_start > 0 {
                x = frame.text(
                    row.font,
                    (x, baseline_y),
                    &slice[..m_start],
                    default_color,
                    clip,
                );
            }
            let marker_color = match kind {
                LineKind::Heading { .. } => theme.accent.alpha(0.75),
                _ => theme.muted_foreground.alpha(0.8),
            };
            x = frame.text(
                row.font,
                (x, baseline_y),
                &slice[m_start..m_end],
                marker_color,
                clip,
            );
            if m_end < slice.len() {
                frame.text(
                    row.font,
                    (x, baseline_y),
                    &slice[m_end..],
                    default_color,
                    clip,
                );
            }
        } else if !slice.is_empty() {
            frame.text(row.font, (x0, baseline_y), slice, default_color, clip);
        }

        if caret_in_body {
            let local_caret = caret_col
                .saturating_sub(row.byte_range.start)
                .min(slice.len());
            let caret_offset = frame.caret_x(row.font, slice, TextDirection::Ltr, local_caret);
            frame.rounded(
                Rect::new(x0 + caret_offset, screen_y + 3.0, 2.0, row.height - 6.0),
                1.0,
                theme.accent,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_block_decoration(
        &self,
        frame: &mut Frame<'_>,
        clip: Rect,
        row: &VisualRow,
        screen_y: f32,
        kind: &LineKind,
        is_active: bool,
        theme: Theme,
    ) {
        let content_x = clip.x + self.layout.content_x;
        let content_w = self.layout.content_w;

        match kind {
            LineKind::FrontmatterFence { opening } => {
                let card_x = content_x - 10.0;
                let card_w = content_w + 20.0;
                let corners = if *opening {
                    [6.0, 6.0, 0.0, 0.0]
                } else {
                    [0.0, 0.0, 6.0, 6.0]
                };
                frame.rounded(
                    Rect::new(card_x, screen_y, card_w, row.height),
                    corners,
                    theme.surface.alpha(0.85),
                );
                frame.rect(Rect::new(card_x, screen_y, 1.0, row.height), theme.border);
                frame.rect(
                    Rect::new(card_x + card_w - 1.0, screen_y, 1.0, row.height),
                    theme.border,
                );
                if *opening {
                    frame.rect(Rect::new(card_x, screen_y, card_w, 1.0), theme.border);
                    if !is_active {
                        let lbl_font = Font::ui(11.0).bold();
                        let m = frame.metrics(lbl_font);
                        frame.text(
                            lbl_font,
                            (
                                content_x + 4.0,
                                screen_y + (row.height - m.ascent - m.descent) * 0.5 + m.ascent,
                            ),
                            self.locale.strings().properties_header,
                            theme.muted_foreground.alpha(0.75),
                            clip,
                        );
                    }
                    frame.rect(
                        Rect::new(card_x + 1.0, screen_y + row.height - 1.0, card_w - 2.0, 1.0),
                        theme.border.alpha(0.6),
                    );
                } else {
                    frame.rect(
                        Rect::new(card_x, screen_y + row.height - 1.0, card_w, 1.0),
                        theme.border,
                    );
                }
            }
            LineKind::FrontmatterLine { .. } => {
                let card_x = content_x - 10.0;
                let card_w = content_w + 20.0;
                frame.rect(
                    Rect::new(card_x, screen_y, card_w, row.height),
                    theme.surface.alpha(0.6),
                );
                frame.rect(Rect::new(card_x, screen_y, 1.0, row.height), theme.border);
                frame.rect(
                    Rect::new(card_x + card_w - 1.0, screen_y, 1.0, row.height),
                    theme.border,
                );
            }
            LineKind::CalloutHeader {
                kind: ckind,
                is_last,
                ..
            } => {
                let accent = callout_accent_color(*ckind, theme);
                let card_x = content_x - 10.0;
                let card_w = content_w + 20.0;
                let corners = if *is_last {
                    [6.0, 6.0, 6.0, 6.0]
                } else {
                    [6.0, 6.0, 0.0, 0.0]
                };
                frame.rounded(
                    Rect::new(card_x, screen_y, card_w, row.height),
                    corners,
                    accent.alpha(0.1),
                );
                frame.rect(
                    Rect::new(card_x, screen_y, 3.0, row.height),
                    accent.alpha(0.85),
                );
            }
            LineKind::CalloutBody {
                kind: ckind,
                is_last,
                ..
            } => {
                let accent = callout_accent_color(*ckind, theme);
                let card_x = content_x - 10.0;
                let card_w = content_w + 20.0;
                let corners = if *is_last && self.is_last_row_of_line(row) {
                    [0.0, 0.0, 6.0, 6.0]
                } else {
                    [0.0, 0.0, 0.0, 0.0]
                };
                frame.rounded(
                    Rect::new(card_x, screen_y, card_w, row.height),
                    corners,
                    accent.alpha(0.08),
                );
                frame.rect(
                    Rect::new(card_x, screen_y, 3.0, row.height),
                    accent.alpha(0.85),
                );
            }
            LineKind::MathFence { opening, .. } => {
                let corners = if *opening {
                    [6.0, 6.0, 0.0, 0.0]
                } else {
                    [0.0, 0.0, 6.0, 6.0]
                };
                frame.rounded(
                    Rect::new(content_x - 10.0, screen_y, content_w + 20.0, row.height),
                    corners,
                    theme.muted.alpha(0.75),
                );
            }
            LineKind::MathBlockLine { .. } => {
                frame.rect(
                    Rect::new(content_x - 10.0, screen_y, content_w + 20.0, row.height),
                    theme.muted.alpha(0.75),
                );
            }
            LineKind::CodeFence { opening, lang } => {
                let spec = self.theme_spec;
                let card_x = content_x - 10.0;
                let card_w = content_w + 20.0;
                let corners = if *opening {
                    [8.0, 8.0, 0.0, 0.0]
                } else {
                    [0.0, 0.0, 8.0, 8.0]
                };
                let fill = if *opening {
                    spec.code.header_bg
                } else {
                    spec.code.background
                };
                frame.rounded(
                    Rect::new(card_x, screen_y, card_w, row.height),
                    corners,
                    fill,
                );
                frame.rect(Rect::new(card_x, screen_y, 1.0, row.height), spec.code.border);
                frame.rect(
                    Rect::new(card_x + card_w - 1.0, screen_y, 1.0, row.height),
                    spec.code.border,
                );
                if *opening {
                    frame.rect(Rect::new(card_x, screen_y, card_w, 1.0), spec.code.border);
                    frame.rect(
                        Rect::new(card_x + 1.0, screen_y + row.height - 1.0, card_w - 2.0, 1.0),
                        spec.code.border.alpha(0.6),
                    );
                } else {
                    frame.rect(
                        Rect::new(card_x, screen_y + row.height - 1.0, card_w, 1.0),
                        spec.code.border,
                    );
                }
                if *opening {
                    // Draw Copy button pill on top-right of every code block header!
                    let copy_rect = self.code_copy_button_rect(row);
                    let screen_btn = Rect::new(
                        clip.x + copy_rect.x,
                        clip.y + copy_rect.y,
                        copy_rect.w,
                        copy_rect.h,
                    );
                    let is_copied = self
                        .copied_fence
                        .is_some_and(|(line, _)| line == row.line_idx);
                    let is_hovered = self.hovered_copy_fence == Some(row.line_idx);
                    if is_copied {
                        frame.rounded(screen_btn, 4.0, theme.accent.alpha(0.2));
                    } else if is_hovered {
                        frame.rounded(screen_btn, 4.0, theme.border.alpha(0.9));
                    } else {
                        frame.rounded(screen_btn, 4.0, theme.background.alpha(0.65));
                    }
                    let s = self.locale.strings();
                    let btn_label = if is_copied { s.copied_btn } else { s.copy_btn };
                    let btn_font = Font::ui(11.0);
                    let m = frame.metrics(btn_font);
                    let lw = frame.measure(btn_font, btn_label);
                    let lx = screen_btn.x + (screen_btn.w - lw) * 0.5;
                    let ly = screen_btn.y + (screen_btn.h - m.ascent - m.descent) * 0.5 + m.ascent;
                    let lcolor = if is_copied {
                        theme.accent
                    } else {
                        theme.muted_foreground
                    };
                    frame.text(btn_font, (lx, ly), btn_label, lcolor, clip);

                    if !is_active && !lang.is_empty() {
                        let badge_font = Font::mono(11.0);
                        frame.text(
                            badge_font,
                            (content_x + 4.0, screen_y + row.baseline),
                            lang,
                            theme.muted_foreground.alpha(0.85),
                            clip,
                        );
                    }
                }
            }
            LineKind::CodeBlockLine { .. } => {
                let spec = self.theme_spec;
                let card_x = content_x - 10.0;
                let card_w = content_w + 20.0;
                frame.rect(
                    Rect::new(card_x, screen_y, card_w, row.height),
                    spec.code.background,
                );
                frame.rect(Rect::new(card_x, screen_y, 1.0, row.height), spec.code.border);
                frame.rect(
                    Rect::new(card_x + card_w - 1.0, screen_y, 1.0, row.height),
                    spec.code.border,
                );
            }
            LineKind::Quote { .. } => {
                let spec = self.theme_spec;
                let fa = if self.typography.focus_mode && !is_active { 0.35 } else { 1.0 };
                frame.rect(
                    Rect::new(content_x + 2.0, screen_y, content_w - 2.0, row.height),
                    spec.quote_bg.alpha(fa),
                );
                frame.rounded(
                    Rect::new(content_x + 2.0, screen_y, 3.0, row.height),
                    1.5,
                    spec.quote_bar.alpha(fa),
                );
            }
            LineKind::Rule if !is_active => {
                let mid_y = screen_y + row.height * 0.5;
                frame.rect(Rect::new(content_x, mid_y, content_w, 1.0), theme.border);
            }
            LineKind::Heading { level, .. } if *level <= 2 && self.is_last_row_of_line(row) => {
                let fa = if self.typography.focus_mode && !is_active { 0.30 } else { 0.75 };
                frame.rect(
                    Rect::new(content_x, screen_y + row.height - 2.0, content_w, 1.0),
                    self.theme_spec.heading_rule.alpha(fa),
                );
            }
            // Always keep block visuals rendered cleanly in Live Preview (Typora-style):
            // bullet dots, task checkboxes, ordered numbers, and quote bars stay steady
            // even while your cursor is editing that line!
            LineKind::BulletItem { indent, .. } if row.is_first_of_line => {
                let fa = if self.typography.focus_mode && !is_active { 0.30 } else { 0.80 };
                let dot_x = content_x + (*indent as f32 * 8.0) + 7.0;
                let dot_y = screen_y + row.height * 0.5 - 2.5;
                frame.rounded(
                    Rect::new(dot_x, dot_y, 5.0, 5.0),
                    2.5,
                    theme.accent.alpha(fa),
                );
            }
            LineKind::TaskItem {
                indent, checked, ..
            } if row.is_first_of_line => {
                let fa = if self.typography.focus_mode && !is_active { 0.35 } else { 1.0 };
                let box_x = content_x + (*indent as f32 * 8.0) + 3.0;
                let box_y = screen_y + (row.height - 14.0) * 0.5;
                let box_rect = Rect::new(box_x, box_y, 14.0, 14.0);
                if *checked {
                    frame.rounded(box_rect, 3.5, theme.accent.alpha(fa));
                    let check_font = Font::ui(10.5).bold();
                    let m = frame.metrics(check_font);
                    frame.text(
                        check_font,
                        (
                            box_x + 3.0,
                            box_y + (14.0 - m.ascent - m.descent) * 0.5 + m.ascent,
                        ),
                        "✓",
                        theme.accent_foreground.alpha(fa),
                        clip,
                    );
                } else {
                    frame.rounded(box_rect, 3.5, theme.border_strong.alpha(fa));
                    frame.rounded(
                        Rect::new(box_x + 1.5, box_y + 1.5, 11.0, 11.0),
                        2.5,
                        theme.background,
                    );
                }
            }
            LineKind::OrderedItem { indent, number, .. } if row.is_first_of_line => {
                let fa = if self.typography.focus_mode && !is_active { 0.32 } else { 1.0 };
                let num_x = content_x + (*indent as f32 * 8.0);
                frame.text(
                    Font::ui(BODY_FONT_SIZE * self.font_scale).tabular_nums(),
                    (num_x, screen_y + row.baseline),
                    number,
                    theme.muted_foreground.alpha(fa),
                    clip,
                );
            }
            _ => {}
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_inline_span(
        &self,
        frame: &mut Frame<'_>,
        clip: Rect,
        base_font: Font,
        row_height: f32,
        screen_y: f32,
        baseline_y: f32,
        x: f32,
        span: &InlineSpan,
        base_color: Color,
        strike_whole: bool,
        theme: Theme,
    ) -> f32 {
        let font = styled_font(base_font, span.style);
        let spec = self.theme_spec;
        let color = if span.style.link || span.style.wikilink {
            spec.link
        } else if span.style.code {
            spec.inline_code_fg
        } else {
            base_color
        };

        if span.style.code || span.style.highlight || span.style.wikilink {
            let text_w = frame.measure(font, &span.text);
            let pill_x = x + 1.0;
            let pad = if span.style.code { 8.0 } else { 6.0 };
            let pill_w = text_w + pad;
            let pill_bg = if span.style.highlight {
                spec.highlight_bg
            } else if span.style.wikilink {
                theme.accent.alpha(0.13)
            } else {
                spec.inline_code_bg
            };
            frame.rounded(
                Rect::new(pill_x, screen_y + 3.0, pill_w, (row_height - 6.0).max(12.0)),
                4.0,
                pill_bg,
            );
            frame.text(font, (pill_x + pad * 0.5, baseline_y), &span.text, color, clip);
            return pill_x + pill_w + 1.0;
        }

        let end_x = frame.text(font, (x, baseline_y), &span.text, color, clip);

        if span.style.link || span.style.wikilink {
            frame.rect(
                Rect::new(x, baseline_y + 2.0, (end_x - x).max(0.0), 1.0),
                theme.accent.alpha(0.65),
            );
        }
        if span.style.strikethrough || strike_whole {
            let mid_y = screen_y + row_height * 0.5;
            frame.rect(
                Rect::new(x, mid_y, (end_x - x).max(0.0), 1.0),
                theme.muted_foreground.alpha(0.75),
            );
        }

        end_x
    }

    fn paint_scrollbar(&self, frame: &mut Frame<'_>, rect: Rect, theme: Theme) {
        let total = self.layout.total_height;
        if total <= rect.h + 1.0 || rect.h <= 20.0 {
            return;
        }
        let track_h = rect.h - 12.0;
        let thumb_h = (track_h * rect.h / total).clamp(28.0, track_h);
        let max_scroll = (total - rect.h).max(1.0);
        let progress = (self.scroll_y / max_scroll).clamp(0.0, 1.0);
        let thumb_y = rect.y + 6.0 + (track_h - thumb_h) * progress;
        frame.rounded(
            Rect::new(rect.x + rect.w - 8.0, thumb_y, 4.5, thumb_h),
            2.25,
            theme.muted_foreground.alpha(0.32),
        );
    }

}
