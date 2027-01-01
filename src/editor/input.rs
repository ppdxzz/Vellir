use std::time::Instant;

use cpui::{Key, Rect, Response, Ui, Waker};

use crate::images::save_pasted_png;
use crate::markdown::{LineKind, TableRowKind, line_prefix_bytes};
use crate::ui::NoticeKind;

use super::inline::build_row_runs;
use super::table::{TableDragMode, TableHandle, TableRangeSelection};
use super::{
    ActiveTableCell, CodeBlockMetrics, EditorMode, EditorView, HScrollGeom, HScrollTarget,
    LinkTarget, MERMAID_HEADER_H, PointerDrag, VisualRow,
};

impl EditorView {
    pub(super) fn active_table_cell(&self) -> Option<ActiveTableCell> {
        if self.layout.doc_id != self.buffer.doc_id() {
            return None;
        }
        let (caret_line, caret_col) = self.buffer.byte_to_line_col(self.buffer.caret());
        let LineKind::TableRow {
            table_id,
            role,
            cells,
            ..
        } = self.layout.line_kinds.get(caret_line)?
        else {
            return None;
        };
        if *role == TableRowKind::Separator || cells.is_empty() {
            return None;
        }
        if let Some((version, line, col_idx)) = self.virtual_cell
            && version == self.buffer.version() && line == caret_line
            && caret_col == self.layout.line_texts[line].len()
            && col_idx >= cells.len() && col_idx < self.layout.tables[*table_id].col_count
        {
            return Some(ActiveTableCell {
                table_id: *table_id, line_idx: line, col_idx, role: role.clone(),
                content_range: caret_col..caret_col,
            });
        }
        // Find the cell whose slot covers `caret_col`, or the closest cell.
        let mut col_idx = cells.len() - 1;
        for (i, cell) in cells.iter().enumerate() {
            if caret_col <= cell.slot_range.end {
                col_idx = i;
                break;
            }
        }
        Some(ActiveTableCell {
            table_id: *table_id,
            line_idx: caret_line,
            col_idx,
            role: role.clone(),
            content_range: cells[col_idx].content_range.clone(),
        })
    }

    fn jump_to_table_cell(&mut self, line_idx: usize, col_idx: usize, select_all_cell: bool) {
        self.table_selection = None;
        self.move_caret_into_cell(line_idx, col_idx, select_all_cell);
    }

    fn navigate_table_tab(&mut self, backwards: bool, allow_insert_row: bool, select_cell: bool) {
        let Some(cell) = self.active_table_cell() else {
            return;
        };
        let Some(table) = self.layout.tables.get(cell.table_id) else {
            return;
        };
        let Some(editable_rows) = self
            .table_metrics(cell.table_id)
            .map(|m| &m.editable_lines)
        else {
            return;
        };
        let Ok(pos) = editable_rows.binary_search(&cell.line_idx) else {
            return;
        };

        if !backwards {
            if cell.col_idx + 1 < table.col_count {
                self.jump_to_table_cell(cell.line_idx, cell.col_idx + 1, select_cell);
            } else if pos + 1 < editable_rows.len() {
                self.jump_to_table_cell(editable_rows[pos + 1], 0, select_cell);
            } else if allow_insert_row {
                self.table_selection = None;
                self.buffer
                    .table_insert_row_after(table.last_line, table.col_count);
            } else if table.last_line + 1 < self.buffer.line_count() {
                self.table_selection = None;
                let next_start = self.buffer.line_content_byte_range(table.last_line + 1).start;
                self.buffer.set_caret(next_start, false);
            }
        } else if cell.col_idx > 0 {
            self.jump_to_table_cell(cell.line_idx, cell.col_idx - 1, select_cell);
        } else if pos > 0 {
            self.jump_to_table_cell(editable_rows[pos - 1], table.col_count - 1, select_cell);
        } else if !allow_insert_row && table.header_line > 0 {
            self.table_selection = None;
            let prev_end = self.buffer.line_content_byte_range(table.header_line - 1).end;
            self.buffer.set_caret(prev_end, false);
        }
    }

    fn navigate_table_vertical(&mut self, down: bool) -> bool {
        let Some(cell) = self.active_table_cell() else {
            return false;
        };
        let Some(table) = self.layout.tables.get(cell.table_id) else {
            return false;
        };
        let Some(editable_rows) = self.table_metrics(cell.table_id).map(|m| &m.editable_lines) else {
            return false;
        };
        let Ok(pos) = editable_rows.binary_search(&cell.line_idx) else {
            return false;
        };
        if down {
            if pos + 1 < editable_rows.len() {
                self.jump_to_table_cell(editable_rows[pos + 1], cell.col_idx, false);
                return true;
            }
            if table.last_line + 1 < self.buffer.line_count() {
                self.table_selection = None;
                let next_start = self.buffer.line_content_byte_range(table.last_line + 1).start;
                self.buffer.set_caret(next_start, false);
                return true;
            }
        } else {
            if pos > 0 {
                self.jump_to_table_cell(editable_rows[pos - 1], cell.col_idx, false);
                return true;
            }
            if table.header_line > 0 {
                self.table_selection = None;
                let prev_end = self.buffer.line_content_byte_range(table.header_line - 1).end;
                self.buffer.set_caret(prev_end, false);
                return true;
            }
        }
        false
    }

    pub(super) fn code_copy_button_rect(&self, row: &VisualRow) -> Rect {
        let is_copied = self
            .copied_fence
            .is_some_and(|(line, _)| line == row.line_idx);
        let btn_w = if is_copied { 68.0 } else { 28.0 };
        let header_h = if row.mermaid().is_some() {
            MERMAID_HEADER_H
        } else {
            row.height
        };
        let btn_h = (header_h - 10.0).clamp(20.0, 24.0);
        let x = self.layout.content_x + self.layout.content_w - btn_w + 2.0;
        let y = row.y - self.scroll_y + (header_h - btn_h) * 0.5;
        Rect::new(x, y, btn_w, btn_h)
    }

    pub(super) fn copy_fence_at_pointer(&self, ui: &Ui<'_>, response: &Response) -> Option<usize> {
        if self.mode != EditorMode::LivePreview {
            return None;
        }
        let (px, py) = ui.pointer()?;
        let rect = response.rect();
        let lx = px - rect.x;
        let ly = py - rect.y;
        let doc_y = ly + self.scroll_y;
        let row = self.row_at_doc_y(doc_y)?;
        if matches!(
            self.layout.line_kinds.get(row.line_idx),
            Some(LineKind::CodeFence { opening: true, .. })
        ) && self.code_copy_button_rect(row).contains(lx, ly)
        {
            Some(row.line_idx)
        } else {
            None
        }
    }

    fn copy_code_block(&mut self, opening_line: usize) {
        let mut lines = Vec::new();
        for i in (opening_line + 1)..self.layout.line_kinds.len() {
            match self.layout.line_kinds.get(i) {
                Some(LineKind::CodeBlockLine { .. }) => {
                    lines.push(self.buffer.line_text(i));
                }
                _ => break,
            }
        }
        self.pending_copy_text = Some(lines.join("\n"));
        self.copied_fence = Some((opening_line, Instant::now()));
        self.set_notice(self.locale.strings().notice_copied_code, NoticeKind::Success);
        self.bump_paint();
    }

    pub(super) fn link_at_pointer(&self, ui: &Ui<'_>, response: &Response) -> Option<LinkTarget> {
        if self.mode != EditorMode::LivePreview {
            return None;
        }
        let (px, py) = ui.pointer()?;
        let rect = response.rect();
        let local_x = px - rect.x;
        let local_y = py - rect.y;
        let doc_y = local_y + self.scroll_y;
        let row = self.row_at_doc_y(doc_y)?;
        if row.special.is_some() {
            return None;
        }
        let kind = self.layout.line_kinds.get(row.line_idx)?;
        if matches!(
            kind,
            LineKind::CodeBlockLine { .. }
                | LineKind::CodeFence { .. }
                | LineKind::Rule
                | LineKind::TableRow { .. }
                | LineKind::FrontmatterFence { .. }
                | LineKind::FrontmatterLine { .. }
                | LineKind::CalloutHeader { .. }
                | LineKind::MathFence { .. }
                | LineKind::MathBlockLine { .. }
                | LineKind::SingleLineMath { .. }
        ) {
            return None;
        }
        let line_text = &self.layout.line_texts[row.line_idx];
        let slice = &line_text[row.byte_range.clone()];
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
        let fonts = ui.font_system();
        let mut x = row.text_x;
        for run in &runs {
            let rt = run
                .display_override
                .as_deref()
                .unwrap_or(&slice[run.slice_range.clone()]);
            let total_w = run.pad_left + fonts.measure(run.font, rt) + run.pad_right;
            if local_x >= x && local_x <= x + total_w {
                if run.style.wikilink {
                    return run.target.clone().map(LinkTarget::Wiki);
                }
                if run.style.link {
                    return run.target.clone().map(LinkTarget::Link);
                }
                return None;
            }
            x += total_w;
        }
        None
    }

    pub(super) fn is_pointer_on_task_checkbox(&self, ui: &Ui<'_>, response: &Response) -> bool {
        if self.mode != EditorMode::LivePreview {
            return false;
        }
        let Some((px, py)) = ui.pointer() else {
            return false;
        };
        let rect = response.rect();
        self.task_checkbox_line_at(px - rect.x, py - rect.y).is_some()
    }

    fn task_checkbox_line_at(&self, local_x: f32, local_y: f32) -> Option<usize> {
        let doc_y = local_y + self.scroll_y;
        let row = self.row_at_doc_y(doc_y)?;
        if !row.is_first_of_line {
            return None;
        }
        let LineKind::TaskItem { indent, .. } = self.layout.line_kinds.get(row.line_idx)? else {
            return None;
        };
        let box_x = self.layout.content_x + (*indent as f32 * 8.0) + 1.0;
        if local_x >= box_x - 4.0 && local_x <= box_x + 18.0 {
            Some(row.line_idx)
        } else {
            None
        }
    }

    fn toggle_task_checkbox(&mut self, line_idx: usize) {
        let Some(LineKind::TaskItem { prefix_bytes, .. }) = self.layout.line_kinds.get(line_idx)
        else {
            return;
        };
        let line_text = self.buffer.line_text(line_idx);
        let prefix_end = (*prefix_bytes).min(line_text.len());
        let prefix_slice = &line_text[..prefix_end];
        let line_start = self.buffer.line_content_byte_range(line_idx).start;
        // Search strictly inside the task marker prefix so `[ ]` inside task body text is never modified!
        let Some(bracket_pos) = prefix_slice
            .find("[ ]")
            .or_else(|| prefix_slice.find("[x]"))
            .or_else(|| prefix_slice.find("[X]"))
        else {
            return;
        };
        let replacement = if &line_text[bracket_pos..bracket_pos + 3] == "[ ]" {
            "[x]"
        } else {
            "[ ]"
        };
        let start = line_start + bracket_pos;
        let was_in_prefix = self.buffer.caret() >= line_start
            && self.buffer.caret() < line_start + prefix_end;
        self.buffer
            .replace_range_preserving_caret(start..start + 3, replacement);
        if was_in_prefix {
            self.buffer.set_caret(line_start + prefix_end, false);
        }
        self.bump_paint();
    }

    /// 计算代码块底部横向滚动条的本地坐标几何，绘制与点击/拖拽复用同一套公式。
    pub(super) fn code_block_scrollbar_geom(&self, blk: &CodeBlockMetrics) -> Option<HScrollGeom> {
        if self.mode != EditorMode::LivePreview
            || self.typography.code_word_wrap
            || !blk.has_closing_fence
        {
            return None;
        }
        let max_scroll = blk.max_scroll_x();
        if max_scroll <= 0.5 {
            return None;
        }
        let card_x = self.layout.content_x - 10.0;
        let card_w = self.layout.content_w + 20.0;
        let card_h = (blk.bottom_y - blk.top_y).max(blk.header_h + 12.0);
        let track_x = card_x + blk.gutter_w + 14.0;
        let track_w = (card_w - blk.gutter_w - 28.0).max(24.0);
        let track_y = blk.top_y - self.scroll_y + card_h - 7.5;
        let total_w = blk.viewport_w + max_scroll;
        let thumb_w = (track_w * (blk.viewport_w / total_w)).clamp(28.0_f32.min(track_w), track_w);
        let sx = self.code_block_scroll_x(blk.open_line);
        let progress = (sx / max_scroll).clamp(0.0, 1.0);
        let thumb_x = track_x + (track_w - thumb_w) * progress;
        Some(HScrollGeom {
            track_x,
            track_y,
            track_w,
            thumb_x,
            thumb_w,
            max_scroll,
        })
    }

    /// 计算宽表格底部横向滚动条的本地坐标几何，绘制与点击/拖拽复用同一套公式。
    pub(super) fn table_scrollbar_geom(
        &self,
        metrics: &super::table::TableMetrics,
        viewport_w: f32,
        viewport_h: f32,
    ) -> Option<HScrollGeom> {
        if self.mode != EditorMode::LivePreview {
            return None;
        }
        let overflow = metrics.max_scroll(viewport_w);
        if overflow <= 0.5 {
            return None;
        }
        let track_w = (viewport_w - 56.0).max(24.0);
        let thumb_w = (track_w * track_w / metrics.total_w).clamp(24.0_f32.min(track_w), track_w);
        let table_top = metrics.top_y - self.scroll_y;
        let table_bot = metrics.bottom_y - self.scroll_y;
        let track_y = (table_bot + 3.0).min(viewport_h - 5.0);
        if track_y <= table_top || track_y <= 0.0 {
            return None;
        }
        let track_x = 28.0;
        let thumb_x = track_x + (track_w - thumb_w) * (metrics.scroll_x / overflow).clamp(0.0, 1.0);
        Some(HScrollGeom {
            track_x,
            track_y,
            track_w,
            thumb_x,
            thumb_w,
            max_scroll: overflow,
        })
    }

    pub(super) fn hscroll_geom(&self, target: HScrollTarget, rect: Rect) -> Option<HScrollGeom> {
        match target {
            HScrollTarget::CodeBlock { open_line } => {
                let idx = self
                    .layout
                    .code_blocks
                    .binary_search_by_key(&open_line, |b| b.open_line)
                    .ok()?;
                self.code_block_scrollbar_geom(&self.layout.code_blocks[idx])
            }
            HScrollTarget::Table { table_id } => {
                let metrics = self.table_metrics(table_id)?;
                self.table_scrollbar_geom(metrics, rect.w, rect.h)
            }
        }
    }

    pub(super) fn is_hscroll_active(&self, target: HScrollTarget) -> bool {
        self.hovered_hscroll.is_some_and(|(t, _)| t == target)
            || matches!(self.pointer_drag, PointerDrag::HorizontalScroll { target: t, .. } if t == target)
    }

    pub(super) fn set_hscroll(&mut self, target: HScrollTarget, next: f32) {
        match target {
            HScrollTarget::CodeBlock { open_line } => {
                let Ok(idx) = self
                    .layout
                    .code_blocks
                    .binary_search_by_key(&open_line, |b| b.open_line)
                else {
                    return;
                };
                let max_sx = self.layout.code_blocks[idx].max_scroll_x();
                let clamped = next.clamp(0.0, max_sx);
                let cur = self.code_block_scroll_x(open_line);
                if (clamped - cur).abs() > 0.01 {
                    if clamped <= 0.01 {
                        self.code_scroll_x.remove(&open_line);
                    } else {
                        self.code_scroll_x.insert(open_line, clamped);
                    }
                    self.bump_paint();
                }
            }
            HScrollTarget::Table { table_id } => {
                self.set_table_scroll(table_id, next);
            }
        }
    }

    pub(super) fn hscroll_at_pointer(
        &self,
        ui: &Ui<'_>,
        response: &Response,
    ) -> Option<(HScrollTarget, bool)> {
        if self.mode != EditorMode::LivePreview {
            return None;
        }
        let (px, py) = ui.pointer()?;
        let rect = response.rect();
        let local_x = px - rect.x;
        let local_y = py - rect.y;
        let doc_y = local_y + self.scroll_y;

        // 1. 优先命中代码块底部横向滚动条（上下留足点击容差，避免 3.5px 细条难瞄准）。
        if !self.typography.code_word_wrap
            && let Some(blk) = self.code_block_at_doc_y(doc_y)
            && let Some(geom) = self.code_block_scrollbar_geom(blk)
            && local_x >= geom.track_x - 2.0
            && local_x <= geom.track_x + geom.track_w + 2.0
            && local_y >= geom.track_y - 6.0
            && local_y <= geom.track_y + 9.0
        {
            let on_thumb = local_x >= geom.thumb_x - 2.0 && local_x <= geom.thumb_x + geom.thumb_w + 2.0;
            return Some((HScrollTarget::CodeBlock { open_line: blk.open_line }, on_thumb));
        }

        // 2. 宽表格底部横向滚动条（包含吸底显示在视口底部的情形）。
        if let Some(metrics) = self.table_near_doc_y(doc_y, 0.0, 12.0)
            && let Some(geom) = self.table_scrollbar_geom(metrics, rect.w, rect.h)
            && local_x >= geom.track_x - 2.0
            && local_x <= geom.track_x + geom.track_w + 2.0
            && local_y >= geom.track_y - 6.0
            && local_y <= geom.track_y + 9.0
        {
            let on_thumb = local_x >= geom.thumb_x - 2.0 && local_x <= geom.thumb_x + geom.thumb_w + 2.0;
            return Some((HScrollTarget::Table { table_id: metrics.table_id }, on_thumb));
        }

        None
    }

    pub(super) fn handle_pointer(&mut self, ui: &Ui<'_>, response: &Response) {
        let rect = response.rect();
        if matches!(self.pointer_drag, PointerDrag::HorizontalScroll { .. })
            && (!response.pressed() || ui.pointer().is_none())
        {
            self.pointer_drag = PointerDrag::None;
            self.bump_paint();
            return;
        }
        let Some((px, py)) = ui.pointer() else {
            self.pointer_drag = PointerDrag::None;
            return;
        };
        let local_x = px - rect.x;
        let local_y = py - rect.y;

        let over_inline_control = self.hovered_table_action.is_some()
            || self.hovered_table_handle.is_some()
            || self.hovered_copy_fence.is_some()
            || self.hovered_hscroll.is_some()
            || self.hovered_link.is_some()
            || (self.mode == EditorMode::LivePreview
                && self.task_checkbox_line_at(local_x, local_y).is_some());

        if response.pressed() {
            self.preferred_x = None;
        }

        if response.clicks() == 2 {
            if over_inline_control || self.pointer_drag == PointerDrag::ConsumedByControl {
                return;
            }
            self.table_selection = None;
            let byte_idx = self.hit_test(ui.font_system(), local_x, local_y);
            self.buffer.select_word_at(byte_idx);
            // Guard double-click inside a visual table cell so selection NEVER crosses a `|` pipe!
            if self.mode == EditorMode::LivePreview
                && let Some(cell) = self.active_table_cell()
            {
                let line_start = self.buffer.line_content_byte_range(cell.line_idx).start;
                let cell_s = line_start + cell.content_range.start;
                let cell_e = line_start + cell.content_range.end;
                let sel = self.buffer.selection_range();
                let clamped_s = sel.start.clamp(cell_s, cell_e);
                let clamped_e = sel.end.clamp(cell_s, cell_e);
                if clamped_s < clamped_e {
                    self.buffer.set_selection(clamped_s, clamped_e);
                } else {
                    self.buffer.set_caret(byte_idx.clamp(cell_s, cell_e), false);
                }
            }
            self.pointer_drag = PointerDrag::None;
            self.bump_paint();
            return;
        }
        if response.clicks() >= 3 {
            if over_inline_control || self.pointer_drag == PointerDrag::ConsumedByControl {
                return;
            }
            // Triple-click inside a visual table row selects the ENTIRE visual row cleanly!
            if let Some(coord) = self.table_cell_at_point(local_x, local_y)
                && let Some(metrics) = self.table_metrics(coord.table_id)
                && metrics.col_count() > 0
            {
                let cols = metrics.col_count();
                let line_idx = metrics.editable_lines[coord.editable_row];
                self.table_selection = Some(TableRangeSelection {
                    table_id: coord.table_id,
                    anchor_row: coord.editable_row,
                    anchor_col: 0,
                    focus_row: coord.editable_row,
                    focus_col: cols - 1,
                });
                self.move_caret_into_cell(line_idx, 0, false);
                self.pointer_drag = PointerDrag::None;
                self.bump_paint();
                return;
            }
            self.table_selection = None;
            let byte_idx = self.hit_test(ui.font_system(), local_x, local_y);
            let (line, _) = self.buffer.byte_to_line_col(byte_idx);
            self.buffer.select_line(line);
            self.pointer_drag = PointerDrag::None;
            self.bump_paint();
            return;
        }

        if response.pressed() {
            match self.pointer_drag {
                PointerDrag::None => {
                    // 0. Horizontal scrollbar click & drag (code blocks & wide tables)
                    if let Some((target, on_thumb)) = self.hovered_hscroll
                        && let Some(geom) = self.hscroll_geom(target, rect)
                    {
                        let grab_offset = if on_thumb {
                            local_x - geom.thumb_x
                        } else {
                            let half = geom.thumb_w * 0.5;
                            let travel = (geom.track_w - geom.thumb_w).max(1.0);
                            let ratio = ((local_x - half - geom.track_x) / travel).clamp(0.0, 1.0);
                            self.set_hscroll(target, ratio * geom.max_scroll);
                            half
                        };
                        self.pointer_drag = PointerDrag::HorizontalScroll {
                            target,
                            grab_offset,
                        };
                        self.bump_paint();
                        return;
                    }
                    // 1. Floating table toolbar clicks
                    if let Some(action) = self.hovered_table_action {
                        self.execute_table_action(action);
                        self.pointer_drag = PointerDrag::ConsumedByControl;
                        return;
                    }
                    // 2. Subtle row / column handle clicks (select full row/col, drag to sweep)
                    if let Some(handle) = self.hovered_table_handle {
                        let shift = ui.input().shift;
                        match handle {
                            TableHandle::Row {
                                table_id,
                                editable_row,
                            } => {
                                if let Some(metrics) = self.table_metrics(table_id).cloned()
                                    && metrics.col_count() > 0
                                {
                                    let anchor_row = if shift
                                        && let Some(prev) = self.valid_table_selection()
                                        && prev.table_id == table_id
                                    {
                                        prev.anchor_row
                                    } else {
                                        editable_row
                                    };
                                    self.table_selection = Some(TableRangeSelection {
                                        table_id,
                                        anchor_row,
                                        anchor_col: 0,
                                        focus_row: editable_row,
                                        focus_col: metrics.col_count() - 1,
                                    });
                                    self.move_caret_into_cell(
                                        metrics.editable_lines[editable_row],
                                        0,
                                        false,
                                    );
                                    self.pointer_drag = PointerDrag::TableRect {
                                        table_id,
                                        mode: TableDragMode::Rows,
                                    };
                                    self.bump_paint();
                                    return;
                                }
                            }
                            TableHandle::Col { table_id, col } => {
                                if let Some(metrics) = self.table_metrics(table_id).cloned()
                                    && metrics.row_count() > 0
                                {
                                    let anchor_col = if shift
                                        && let Some(prev) = self.valid_table_selection()
                                        && prev.table_id == table_id
                                    {
                                        prev.anchor_col
                                    } else {
                                        col
                                    };
                                    self.table_selection = Some(TableRangeSelection {
                                        table_id,
                                        anchor_row: 0,
                                        anchor_col,
                                        focus_row: metrics.row_count() - 1,
                                        focus_col: col,
                                    });
                                    self.move_caret_into_cell(metrics.editable_lines[0], col, false);
                                    self.pointer_drag = PointerDrag::TableRect {
                                        table_id,
                                        mode: TableDragMode::Cols,
                                    };
                                    self.bump_paint();
                                    return;
                                }
                            }
                        }
                    }
                    // 3. Code block Copy button clicks
                    if let Some(fence_line) = self.hovered_copy_fence {
                        self.copy_code_block(fence_line);
                        self.pointer_drag = PointerDrag::ConsumedByControl;
                        return;
                    }
                    // 4. Cmd+Click on an Obsidian [[WikiLink]] or Markdown [label](url)
                    if ui.input().command
                        && let Some(target) = self.hovered_link.clone()
                    {
                        self.pending_link = Some(target);
                        self.pointer_drag = PointerDrag::ConsumedByControl;
                        return;
                    }
                    // 5. Task checkbox toggle clicks
                    if self.mode == EditorMode::LivePreview
                        && let Some(task_line) = self.task_checkbox_line_at(local_x, local_y)
                    {
                        self.toggle_task_checkbox(task_line);
                        self.pointer_drag = PointerDrag::ConsumedByControl;
                        return;
                    }

                    let cell_coord = self.table_cell_at_point(local_x, local_y);
                    let extend = ui.input().shift;

                    // Shift+Click across cells in the same table forms a crisp rectangular range!
                    if extend && let Some(coord) = cell_coord {
                        if let Some(prev) = self.valid_table_selection()
                            && prev.table_id == coord.table_id
                        {
                            self.table_selection = Some(TableRangeSelection {
                                focus_row: coord.editable_row,
                                focus_col: coord.col,
                                ..prev
                            });
                            if let Some(line_idx) = self
                                .table_metrics(coord.table_id)
                                .and_then(|m| m.editable_lines.get(coord.editable_row).copied())
                            {
                                self.move_caret_into_cell(line_idx, coord.col, false);
                            }
                            self.pointer_drag = PointerDrag::TableRect {
                                table_id: coord.table_id,
                                mode: TableDragMode::Cells,
                            };
                            self.bump_paint();
                            return;
                        } else if let Some(active) = self.active_table_cell()
                            && active.table_id == coord.table_id
                            && let Some(metrics) = self.table_metrics(coord.table_id)
                            && let Some(active_er) = metrics.editable_row_of_line(active.line_idx)
                            && (active_er != coord.editable_row || active.col_idx != coord.col)
                        {
                            let line_idx = metrics.editable_lines[coord.editable_row];
                            self.table_selection = Some(TableRangeSelection {
                                table_id: coord.table_id,
                                anchor_row: active_er,
                                anchor_col: active.col_idx,
                                focus_row: coord.editable_row,
                                focus_col: coord.col,
                            });
                            self.move_caret_into_cell(line_idx, coord.col, false);
                            self.pointer_drag = PointerDrag::TableRect {
                                table_id: coord.table_id,
                                mode: TableDragMode::Cells,
                            };
                            self.bump_paint();
                            return;
                        }
                    }

                    self.table_selection = None;
                    self.virtual_cell = None;
                    if !extend
                        && let Some(coord) = cell_coord
                        && let Some(metrics) = self.table_metrics(coord.table_id)
                        && let Some(&line) = metrics.editable_lines.get(coord.editable_row)
                        && let LineKind::TableRow { cells, .. } = &self.layout.line_kinds[line]
                        && coord.col >= cells.len()
                    {
                        self.move_caret_into_cell(line, coord.col, false);
                    }
                    let byte_idx = self.hit_test(ui.font_system(), local_x, local_y);
                    self.buffer.set_caret(byte_idx, extend);
                    self.pointer_drag = PointerDrag::Selecting {
                        table_anchor: cell_coord,
                    };
                    self.bump_paint();
                }
                PointerDrag::Selecting { table_anchor } => {
                    // Seamless drag-to-range upgrade: once pointer crosses into another cell of
                    // the same table, switch cleanly to `TableRangeSelection`!
                    if let Some(anchor) = table_anchor {
                        if let Some(cur) = self.table_cell_at_point(local_x, local_y)
                            && cur.table_id == anchor.table_id
                            && (cur.editable_row != anchor.editable_row || cur.col != anchor.col)
                        {
                            self.table_selection = Some(TableRangeSelection {
                                table_id: anchor.table_id,
                                anchor_row: anchor.editable_row,
                                anchor_col: anchor.col,
                                focus_row: cur.editable_row,
                                focus_col: cur.col,
                            });
                            if let Some(line_idx) = self
                                .table_metrics(anchor.table_id)
                                .and_then(|m| m.editable_lines.get(cur.editable_row).copied())
                            {
                                self.move_caret_into_cell(line_idx, cur.col, false);
                            }
                            self.pointer_drag = PointerDrag::TableRect {
                                table_id: anchor.table_id,
                                mode: TableDragMode::Cells,
                            };
                            self.bump_paint();
                            return;
                        }
                        // If pointer moved outside the table vertically, downgrade cleanly to stream selection.
                        if let Some(metrics) = self.table_metrics(anchor.table_id) {
                            let doc_y = local_y + self.scroll_y;
                            if doc_y < metrics.top_y - 4.0 || doc_y > metrics.bottom_y + 4.0 {
                                self.pointer_drag = PointerDrag::Selecting { table_anchor: None };
                            }
                        }
                    }
                    let byte_idx = self.hit_test(ui.font_system(), local_x, local_y);
                    if byte_idx != self.buffer.caret() {
                        self.buffer.set_caret(byte_idx, true);
                        self.bump_paint();
                    }
                }
                PointerDrag::TableRect { table_id, mode } => {
                    let Some(metrics) = self.table_metrics(table_id).cloned() else {
                        return;
                    };
                    // If user drags a cell range outside the table vertically into prose,
                    // smoothly transition to document stream selection so table + prose copy together!
                    if mode == TableDragMode::Cells {
                        let doc_y = local_y + self.scroll_y;
                        if (doc_y < metrics.top_y - 12.0 || doc_y > metrics.bottom_y + 12.0)
                            && let Some(sel) = self.valid_table_selection()
                            && let Some(&anchor_line) = metrics.editable_lines.get(sel.anchor_row)
                        {
                            let line_range = self.buffer.line_content_byte_range(anchor_line);
                            let anchor_byte = if doc_y < metrics.top_y {
                                line_range.end
                            } else {
                                line_range.start
                            };
                            let byte_idx = self.hit_test(ui.font_system(), local_x, local_y);
                            self.table_selection = None;
                            self.buffer.set_selection(anchor_byte, byte_idx);
                            self.pointer_drag = PointerDrag::Selecting { table_anchor: None };
                            self.bump_paint();
                            return;
                        }
                    }
                    if let Some((r, c)) =
                        self.table_cell_clamped_at_point(table_id, local_x, local_y)
                        && let Some(prev) = self.valid_table_selection()
                    {
                        let next = match mode {
                            TableDragMode::Cells => TableRangeSelection {
                                focus_row: r,
                                focus_col: c,
                                ..prev
                            },
                            TableDragMode::Rows => TableRangeSelection {
                                anchor_col: 0,
                                focus_row: r,
                                focus_col: metrics.col_count().saturating_sub(1),
                                ..prev
                            },
                            TableDragMode::Cols => TableRangeSelection {
                                anchor_row: 0,
                                focus_row: metrics.row_count().saturating_sub(1),
                                focus_col: c,
                                ..prev
                            },
                        };
                        if Some(next) != self.table_selection {
                            self.table_selection = Some(next);
                            self.bump_paint();
                        }
                    }
                }
                PointerDrag::HorizontalScroll {
                    target,
                    grab_offset,
                } => {
                    if let Some(geom) = self.hscroll_geom(target, rect) {
                        let travel = (geom.track_w - geom.thumb_w).max(1.0);
                        let ratio = ((local_x - grab_offset - geom.track_x) / travel).clamp(0.0, 1.0);
                        self.set_hscroll(target, ratio * geom.max_scroll);
                    }
                }
                PointerDrag::ConsumedByControl => {
                    // Press started on an inline control (Copy / checkbox / toolbar / WikiLink);
                    // never start text selection while mouse button stays held down.
                }
            }
        } else {
            self.pointer_drag = PointerDrag::None;
        }
    }

    pub(super) fn handle_keyboard_and_ime(&mut self, ui: &mut Ui<'_>, response: &Response) {
        let shift = ui.input().shift;
        let mut edited = false;
        let mut vertical = false;
        let mut reveal = true;
        let mut composing = !self.preedit.is_empty();
        let mut table_sel = if self.mode == EditorMode::LivePreview {
            self.valid_table_selection()
        } else {
            None
        };

        if let Some(ime) = ui.ime_on(response) {
            let preedit = ime.preedit();
            let preedit_cursor = ime.preedit_cursor();
            composing |= !preedit.is_empty();
            if self.preedit != preedit || self.preedit_cursor != preedit_cursor {
                self.preedit.clear();
                self.preedit.push_str(preedit);
                self.preedit_cursor = preedit_cursor;
                self.bump_paint();
            }

            let committed = ime.text();
            if composing && committed.is_empty() {
                return;
            }
            let pasted_flag = ime.pasted();
            if !committed.is_empty() {
                // 文本选区末端落在表格内，不代表整个选区都在同一格内。
                let cell_input = table_sel.is_some() || self.active_editing_table_cell().is_some();
                if cell_input && self.try_paste_tsv_into_table(committed) {
                    edited = true;
                } else {
                    // 多行数据已按网格处理，单格粘贴不写入剪贴板附带的行尾。
                    let text = if cell_input { committed.trim_end_matches(['\r', '\n']) } else { committed };
                    if table_sel.is_some() {
                        edited = self.replace_table_selection_cells(text);
                        self.table_selection = None;
                    } else if cell_input && self.insert_in_virtual_cell(text, 0) {
                        edited = true;
                    } else {
                        if cell_input && text.contains('|') {
                            self.buffer.insert_text(&text.replace('|', "\\|"));
                        } else {
                            self.buffer.insert_text(text);
                        }
                        edited = true;
                    }
                }
            } else if pasted_flag
                && let Some(clip_img) = ui.clipboard_image()
            {
                match save_pasted_png(
                    clip_img.png(),
                    self.current_file.as_deref(),
                    self.workspace_dir.as_deref(),
                    &self.images.extra_folder,
                ) {
                    Ok((_, rel_path)) => {
                        self.table_selection = None;
                        let (line_idx, _) = self.buffer.byte_to_line_col(self.buffer.caret());
                        let line_non_empty = !self.buffer.line_text(line_idx).trim().is_empty();
                        let snippet = self.format_image_snippet(&rel_path, line_non_empty);
                        self.buffer.insert_text(&snippet);
                        self.images.clear_resolution_cache();
                        self.set_notice(
                            format!("{}{rel_path}", self.locale.strings().notice_pasted_image),
                            NoticeKind::Success,
                        );
                        edited = true;
                    }
                    Err(err) => {
                        self.set_notice(err, NoticeKind::Error);
                    }
                }
            }
        }

        // 候选词的方向键、取消和提交按键由输入法消费，避免同帧再次移动光标或删除选区。
        if composing {
            if edited {
                self.preferred_x = None;
                self.need_scroll_to_caret = true;
                self.bump_paint();
            }
            return;
        }

        // Refresh layout & table cell coordinates if IME commit mutated the buffer in this frame,
        // so subsequent key handlers in the same frame never operate on stale byte ranges.
        if edited {
            self.ensure_layout(ui.font_system(), ui.scale_factor());
            table_sel = if self.mode == EditorMode::LivePreview {
                self.valid_table_selection()
            } else {
                None
            };
        }
        // 跨出单个单元格的流式文本选区（如文末为表格时的全选）不走单格按键拦截。
        let in_live_table = if self.mode == EditorMode::LivePreview {
            self.active_table_cell().filter(|cell| {
                let sel = self.buffer.selection_range();
                if sel.start == sel.end {
                    return true;
                }
                let line_start = self.buffer.line_content_byte_range(cell.line_idx).start;
                sel.start >= line_start + cell.content_range.start
                    && sel.end <= line_start + cell.content_range.end
            })
        } else {
            None
        };

        if table_sel.is_some() && ui.key_pressed_on(response, Key::Escape) {
            self.table_selection = None;
            self.bump_paint();
            return;
        }

        if ui.key_pressed_on(response, Key::Backspace) {
            if table_sel.is_some() {
                if self.replace_table_selection_cells("") {
                    edited = true;
                }
            } else if let Some(cell) = &in_live_table
                && !self.buffer.has_selection()
            {
                let (_, caret_col) = self.buffer.byte_to_line_col(self.buffer.caret());
                if caret_col > cell.content_range.start {
                    self.buffer.backspace();
                    edited = true;
                }
            } else if self.mode == EditorMode::LivePreview && !self.buffer.has_selection() {
                // Typora behavior: pressing Backspace at the start of a list/quote/heading's
                // visible text unwraps the block prefix into a normal paragraph cleanly.
                let (caret_line, caret_col) = self.buffer.byte_to_line_col(self.buffer.caret());
                let prefix_len = self
                    .layout
                    .line_kinds
                    .get(caret_line)
                    .map_or(0, line_prefix_bytes);
                if prefix_len > 0 && caret_col <= prefix_len {
                    let line_start = self.buffer.line_content_byte_range(caret_line).start;
                    self.buffer
                        .set_selection(line_start, line_start + prefix_len);
                    self.buffer.delete_selection();
                    edited = true;
                } else {
                    self.buffer.backspace();
                    edited = true;
                }
            } else {
                self.buffer.backspace();
                edited = true;
            }
        }
        if ui.key_pressed_on(response, Key::Delete) {
            if table_sel.is_some() {
                if self.replace_table_selection_cells("") {
                    edited = true;
                }
            } else if let Some(cell) = &in_live_table
                && !self.buffer.has_selection()
            {
                let (_, caret_col) = self.buffer.byte_to_line_col(self.buffer.caret());
                if caret_col < cell.content_range.end {
                    self.buffer.delete_forward();
                    edited = true;
                }
            } else {
                self.buffer.delete_forward();
                edited = true;
            }
        }
        if ui.key_pressed_on(response, Key::Enter) {
            if table_sel.is_some() {
                self.table_selection = None;
                self.navigate_table_vertical(true);
                edited = true;
            } else if let Some(cell) = &in_live_table {
                let Some(table) = self.layout.tables.get(cell.table_id).cloned() else {
                    return;
                };
                if !self.navigate_table_vertical(true) || cell.line_idx == table.last_line {
                    self.buffer
                        .table_insert_row_after(table.last_line, table.col_count);
                }
                edited = true;
            } else {
                self.buffer.insert_newline_smart();
                edited = true;
            }
        }
        // CPUI 还会把 Windows 切换标签的组合键投递为普通 Tab。
        if ui.key_pressed_on(response, Key::Tab) && !(cfg!(windows) && ui.input().shortcuts.iter().any(|key| *key == cpui::Shortcut::new(Key::Tab).ctrl() || *key == cpui::Shortcut::new(Key::Tab).ctrl().shift())) {
            if table_sel.is_some() || in_live_table.is_some() {
                self.table_selection = None;
                self.navigate_table_tab(shift, true, true);
                edited = true;
            } else if shift {
                if self.buffer.indent_lines(true) {
                    edited = true;
                }
            } else {
                let sel = self.buffer.selection_range();
                let (first_line, _) = self.buffer.byte_to_line_col(sel.start);
                let (last_line, _) = self.buffer.byte_to_line_col(sel.end);
                let is_list_line = !self.buffer.has_selection()
                    && matches!(
                        self.layout.line_kinds.get(first_line),
                        Some(
                            LineKind::BulletItem { .. }
                                | LineKind::TaskItem { .. }
                                | LineKind::OrderedItem { .. }
                        )
                    );
                if (self.buffer.has_selection() && last_line > first_line) || is_list_line {
                    if self.buffer.indent_lines(false) {
                        edited = true;
                    }
                } else {
                    self.buffer.insert_text("  ");
                    edited = true;
                }
            }
        }
        if ui.key_pressed_on(response, Key::Left) {
            if shift && table_sel.is_some() {
                if self.extend_table_selection(0, -1) {
                    edited = true;
                }
            } else if shift
                && let Some(cell) = &in_live_table
                && self.buffer.byte_to_line_col(self.buffer.caret()).1 <= cell.content_range.start
            {
                if self.extend_table_selection(0, -1) {
                    edited = true;
                }
            } else if !shift && table_sel.is_some() {
                self.table_selection = None;
                self.navigate_table_tab(true, false, false);
                edited = true;
            } else if let Some(cell) = &in_live_table
                && !shift
                && !self.buffer.has_selection()
            {
                let (_, caret_col) = self.buffer.byte_to_line_col(self.buffer.caret());
                if caret_col <= cell.content_range.start {
                    self.navigate_table_tab(true, false, false);
                } else {
                    self.buffer.move_left(false);
                }
                edited = true;
            } else if self.mode == EditorMode::LivePreview
                && !shift
                && !self.buffer.has_selection()
            {
                let (caret_line, caret_col) = self.buffer.byte_to_line_col(self.buffer.caret());
                let prefix_len = self
                    .layout
                    .line_kinds
                    .get(caret_line)
                    .map_or(0, line_prefix_bytes);
                if prefix_len > 0 && caret_col <= prefix_len {
                    if caret_line > 0 {
                        let prev_end = self.buffer.line_content_byte_range(caret_line - 1).end;
                        self.buffer.set_caret(prev_end, false);
                    }
                } else {
                    self.buffer.move_left(false);
                }
                edited = true;
            } else {
                self.buffer.move_left(shift);
                edited = true;
            }
        }
        if ui.key_pressed_on(response, Key::Right) {
            if shift && table_sel.is_some() {
                if self.extend_table_selection(0, 1) {
                    edited = true;
                }
            } else if shift
                && let Some(cell) = &in_live_table
                && self.buffer.byte_to_line_col(self.buffer.caret()).1 >= cell.content_range.end
            {
                if self.extend_table_selection(0, 1) {
                    edited = true;
                }
            } else if !shift && table_sel.is_some() {
                self.table_selection = None;
                self.navigate_table_tab(false, false, false);
                edited = true;
            } else if let Some(cell) = &in_live_table
                && !shift
                && !self.buffer.has_selection()
            {
                let (_, caret_col) = self.buffer.byte_to_line_col(self.buffer.caret());
                if caret_col >= cell.content_range.end {
                    self.navigate_table_tab(false, false, false);
                } else {
                    self.buffer.move_right(false);
                }
                edited = true;
            } else if self.mode == EditorMode::LivePreview
                && !shift
                && !self.buffer.has_selection()
            {
                let (caret_line, caret_col) = self.buffer.byte_to_line_col(self.buffer.caret());
                let line_len = self.buffer.line_content_byte_range(caret_line).len();
                if caret_col >= line_len {
                    if caret_line + 1 < self.buffer.line_count() {
                        let next_range = self.buffer.line_content_byte_range(caret_line + 1);
                        let next_prefix = self
                            .layout
                            .line_kinds
                            .get(caret_line + 1)
                            .map_or(0, line_prefix_bytes);
                        self.buffer.set_caret(
                            next_range.start + next_prefix.min(next_range.len()),
                            false,
                        );
                    }
                } else {
                    self.buffer.move_right(false);
                    self.clamp_caret_past_prefix();
                }
                edited = true;
            } else {
                self.buffer.move_right(shift);
                edited = true;
            }
        }
        if ui.key_pressed_on(response, Key::WordLeft) {
            self.table_selection = None;
            if let Some(cell) = &in_live_table {
                let line_start = self.buffer.line_content_byte_range(cell.line_idx).start;
                let cell_s = line_start + cell.content_range.start;
                self.buffer.move_word_left(shift);
                if self.buffer.caret() < cell_s {
                    self.buffer.set_caret(cell_s, shift);
                }
            } else if self.mode == EditorMode::LivePreview && !shift {
                let (prev_line, prev_col) = self.buffer.byte_to_line_col(self.buffer.caret());
                let prev_prefix = self
                    .layout
                    .line_kinds
                    .get(prev_line)
                    .map_or(0, line_prefix_bytes);
                if prev_prefix > 0 && prev_col <= prev_prefix {
                    if prev_line > 0 {
                        let up_end = self.buffer.line_content_byte_range(prev_line - 1).end;
                        self.buffer.set_caret(up_end, false);
                    }
                } else {
                    self.buffer.move_word_left(false);
                    self.clamp_caret_past_prefix();
                }
            } else {
                self.buffer.move_word_left(shift);
            }
            edited = true;
        }
        if ui.key_pressed_on(response, Key::WordRight) {
            self.table_selection = None;
            if let Some(cell) = &in_live_table {
                let line_start = self.buffer.line_content_byte_range(cell.line_idx).start;
                let cell_e = line_start + cell.content_range.end;
                self.buffer.move_word_right(shift);
                if self.buffer.caret() > cell_e {
                    self.buffer.set_caret(cell_e, shift);
                }
            } else {
                self.buffer.move_word_right(shift);
                if self.mode == EditorMode::LivePreview && !shift {
                    self.clamp_caret_past_prefix();
                }
            }
            edited = true;
        }
        for (key, down) in [(Key::Up, false), (Key::Down, true)] {
            if !ui.key_pressed_on(response, key) {
                continue;
            }
            let in_table = table_sel.is_some() || in_live_table.is_some();
            if shift && in_table {
                edited |= self.extend_table_selection(if down { 1 } else { -1 }, 0);
            } else if in_table && self.navigate_table_vertical(down) {
                edited = true;
            } else {
                self.table_selection = None;
                reveal = self.move_visual(ui.font_system(), down, false, shift);
                vertical = true;
                edited = true;
            }
        }
        for (key, down) in [(Key::PageUp, false), (Key::PageDown, true)] {
            if ui.key_pressed_on(response, key) {
                self.table_selection = None;
                reveal = self.move_visual(ui.font_system(), down, true, shift);
                vertical = true;
                edited = true;
            }
        }
        if ui.key_pressed_on(response, Key::Home) {
            self.table_selection = None;
            if let Some(cell) = &in_live_table {
                let line_start = self.buffer.line_content_byte_range(cell.line_idx).start;
                self.buffer
                    .set_caret(line_start + cell.content_range.start, shift);
            } else if self.mode == EditorMode::LivePreview {
                let (caret_line, _) = self.buffer.byte_to_line_col(self.buffer.caret());
                let prefix_len = self
                    .layout
                    .line_kinds
                    .get(caret_line)
                    .map_or(0, line_prefix_bytes);
                let line_range = self.buffer.line_content_byte_range(caret_line);
                self.buffer.set_caret(
                    line_range.start + prefix_len.min(line_range.len()),
                    shift,
                );
            } else {
                self.buffer.move_line_start(shift);
            }
            edited = true;
        }
        if ui.key_pressed_on(response, Key::End) {
            self.table_selection = None;
            if let Some(cell) = &in_live_table {
                let line_start = self.buffer.line_content_byte_range(cell.line_idx).start;
                self.buffer
                    .set_caret(line_start + cell.content_range.end, shift);
            } else {
                self.buffer.move_line_end(shift);
            }
            edited = true;
        }
        if ui.key_pressed_on(response, Key::SelectAll) {
            if !self.handle_table_select_all() {
                self.table_selection = None;
                self.buffer.select_all();
            }
            edited = true;
        }
        if ui.key_pressed_on(response, Key::Copy) {
            if let Some(sel) = table_sel {
                if shift {
                    ui.copy_text(self.serialize_table_range_markdown(sel));
                    self.set_notice(self.locale.strings().notice_copied_table_md, NoticeKind::Success);
                } else {
                    ui.copy_text(self.serialize_table_range_tsv(sel));
                    self.set_notice(self.locale.strings().notice_copied_table, NoticeKind::Success);
                }
            } else if self.buffer.has_selection() {
                ui.copy_text(self.buffer.selected_text());
            }
        }
        // Windows 的删除线快捷键同时映射到剪切，保留原选区给格式命令。
        if ui.key_pressed_on(response, Key::Cut) && !(cfg!(windows) && ui.input().shortcuts.contains(&cpui::Shortcut::command('x').shift())) {
            if let Some(sel) = table_sel {
                ui.copy_text(self.serialize_table_range_tsv(sel));
                self.set_notice(self.locale.strings().notice_copied_table, NoticeKind::Success);
                if self.replace_table_selection_cells("") {
                    edited = true;
                }
            } else if self.buffer.has_selection() {
                ui.copy_text(self.buffer.selected_text());
                self.buffer.delete_selection();
                edited = true;
            }
        }
        if ui.key_pressed_on(response, Key::Undo) && self.buffer.undo() {
            self.table_selection = None;
            edited = true;
        }
        if ui.key_pressed_on(response, Key::Redo) && self.buffer.redo() {
            self.table_selection = None;
            edited = true;
        }

        if edited {
            if !vertical {
                self.preferred_x = None;
            }
            self.need_scroll_to_caret = reveal;
            self.bump_paint();
        }
    }

    pub(super) fn request_visible_images(&mut self, waker: &Waker) {
        if self.mode != EditorMode::LivePreview {
            return;
        }
        let view_h = self.viewport_size.1.max(300.0);
        let min_y = (self.scroll_y - view_h * 0.75).max(0.0);
        let max_y = self.scroll_y + view_h * 1.75;
        let start = self.first_visible_row_idx(min_y);
        for row in &self.layout.rows[start..] {
            if row.y + row.height < min_y {
                continue;
            }
            if row.y > max_y {
                break;
            }
            if let Some(img) = row.image()
                && let Some(path) = &img.resolved_path
                && img.phys_w > 0
                && img.phys_h > 0
            {
                self.images
                    .request_for_path(path, img.phys_w, img.phys_h, waker);
            }
        }
    }

}

/// 长围栏里的短围栏属于示例正文，整块复制和下一节标题都要保留。
#[test]
fn nested_fence_copy_preserves_example() {
    let fonts = cpui::FontSystem::new(&cpui::FontSet::default()).unwrap();
    for marker in ["~~~", "```"] {
        let outer = format!("{marker}{}", &marker[..1]);
        let example = format!("{marker}rust\nlet x = 1;\n{marker}\n示例说明");
        let doc = format!("{outer}md\n{example}\n{outer}\n# 下一节");
        let mut editor = EditorView::new(&doc, crate::i18n::Locale::ZhCn);
        editor.ensure_layout(&fonts, 1.0);
        editor.copy_code_block(0);
        assert_eq!(editor.pending_copy_text.as_deref(), Some(example.as_str()));
        assert!(matches!(editor.layout.line_kinds[6], LineKind::Heading { .. }));
    }
}
