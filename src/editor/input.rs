use std::time::Instant;

use cpui::{Key, Rect, Response, Ui, Waker};

use crate::images::save_pasted_png;
use crate::markdown::{LineKind, TableRowKind, line_prefix_bytes};

use super::inline::build_row_runs;
use super::{
    ActiveTableCell, EditorMode, EditorView, LinkTarget, MERMAID_HEADER_H, PointerDrag, VisualRow,
};

impl EditorView {
    pub(super) fn active_table_cell(&self) -> Option<ActiveTableCell> {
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
        let Some(LineKind::TableRow { cells, .. }) = self.layout.line_kinds.get(line_idx) else {
            return;
        };
        let Some(cell) = cells.get(col_idx) else {
            return;
        };
        let line_start = self.buffer.line_content_byte_range(line_idx).start;
        let start = line_start + cell.content_range.start;
        let end = line_start + cell.content_range.end;
        if select_all_cell && start < end {
            self.buffer.set_selection(start, end);
        } else {
            self.buffer.set_caret(end, false);
        }
    }

    fn navigate_table_tab(&mut self, backwards: bool, allow_insert_row: bool, select_cell: bool) {
        let Some(cell) = self.active_table_cell() else {
            return;
        };
        let Some(table) = self.layout.tables.get(cell.table_id).cloned() else {
            return;
        };
        let editable_rows: Vec<usize> = (table.header_line..=table.last_line)
            .filter(|&l| l != table.separator_line)
            .collect();
        let Some(pos) = editable_rows.iter().position(|&l| l == cell.line_idx) else {
            return;
        };

        if !backwards {
            if cell.col_idx + 1 < table.col_count {
                self.jump_to_table_cell(cell.line_idx, cell.col_idx + 1, select_cell);
            } else if pos + 1 < editable_rows.len() {
                self.jump_to_table_cell(editable_rows[pos + 1], 0, select_cell);
            } else if allow_insert_row {
                // Classic Typora behavior: Tab on very last cell adds a new row!
                self.buffer
                    .table_insert_row_after(table.last_line, table.col_count);
            } else if table.last_line + 1 < self.buffer.line_count() {
                let next_start = self.buffer.line_content_byte_range(table.last_line + 1).start;
                self.buffer.set_caret(next_start, false);
            }
        } else if cell.col_idx > 0 {
            self.jump_to_table_cell(cell.line_idx, cell.col_idx - 1, select_cell);
        } else if pos > 0 {
            self.jump_to_table_cell(editable_rows[pos - 1], table.col_count - 1, select_cell);
        } else if !allow_insert_row && table.header_line > 0 {
            let prev_end = self.buffer.line_content_byte_range(table.header_line - 1).end;
            self.buffer.set_caret(prev_end, false);
        }
    }

    fn navigate_table_vertical(&mut self, down: bool) -> bool {
        let Some(cell) = self.active_table_cell() else {
            return false;
        };
        let Some(table) = self.layout.tables.get(cell.table_id).cloned() else {
            return false;
        };
        let editable_rows: Vec<usize> = (table.header_line..=table.last_line)
            .filter(|&l| l != table.separator_line)
            .collect();
        let Some(pos) = editable_rows.iter().position(|&l| l == cell.line_idx) else {
            return false;
        };
        if down {
            if pos + 1 < editable_rows.len() {
                self.jump_to_table_cell(editable_rows[pos + 1], cell.col_idx, false);
                return true;
            }
            // Exit table downward cleanly.
            if table.last_line + 1 < self.buffer.line_count() {
                let next_start = self.buffer.line_content_byte_range(table.last_line + 1).start;
                self.buffer.set_caret(next_start, false);
                return true;
            }
        } else {
            if pos > 0 {
                self.jump_to_table_cell(editable_rows[pos - 1], cell.col_idx, false);
                return true;
            }
            // Exit table upward cleanly.
            if table.header_line > 0 {
                let prev_end = self.buffer.line_content_byte_range(table.header_line - 1).end;
                self.buffer.set_caret(prev_end, false);
                return true;
            }
        }
        false
    }

    pub(super) fn code_copy_button_rect(&self, row: &VisualRow) -> Rect {
        let btn_w = 48.0;
        let header_h = if row.mermaid.is_some() {
            MERMAID_HEADER_H
        } else {
            row.height
        };
        let btn_h = (header_h - 6.0).clamp(16.0, 20.0);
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
        self.pending_notice = Some(self.locale.strings().notice_copied_code.to_owned());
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
        if row.image.is_some() || row.display_math.is_some() || row.mermaid.is_some() {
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
        self.buffer.set_selection(start, start + 3);
        self.buffer.insert_text(replacement);
        self.bump_paint();
    }

    pub(super) fn handle_pointer(&mut self, ui: &Ui<'_>, response: &Response) {
        let rect = response.rect();
        let Some((px, py)) = ui.pointer() else {
            self.pointer_drag = PointerDrag::None;
            return;
        };
        let local_x = px - rect.x;
        let local_y = py - rect.y;

        let over_inline_control = self.hovered_table_action.is_some()
            || self.hovered_copy_fence.is_some()
            || self.hovered_link.is_some()
            || (self.mode == EditorMode::LivePreview
                && self.task_checkbox_line_at(local_x, local_y).is_some());

        if response.clicks() == 2 {
            if over_inline_control || self.pointer_drag == PointerDrag::ConsumedByControl {
                return;
            }
            let byte_idx = self.hit_test(ui.font_system(), local_x, local_y);
            self.buffer.select_word_at(byte_idx);
            self.pointer_drag = PointerDrag::None;
            self.bump_paint();
            return;
        }
        if response.clicks() >= 3 {
            if over_inline_control || self.pointer_drag == PointerDrag::ConsumedByControl {
                return;
            }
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
                    // First check floating table toolbar clicks!
                    if let Some(action) = self.hovered_table_action {
                        self.execute_table_action(action);
                        self.pointer_drag = PointerDrag::ConsumedByControl;
                        return;
                    }
                    // Next check code block Copy button clicks!
                    if let Some(fence_line) = self.hovered_copy_fence {
                        self.copy_code_block(fence_line);
                        self.pointer_drag = PointerDrag::ConsumedByControl;
                        return;
                    }
                    // Cmd+Click on an Obsidian [[WikiLink]] or Markdown [label](url) opens it!
                    if ui.input().command
                        && let Some(target) = self.hovered_link.clone()
                    {
                        self.pending_link = Some(target);
                        self.pointer_drag = PointerDrag::ConsumedByControl;
                        return;
                    }
                    // Next check task checkbox toggle clicks (works even on the active line!).
                    if self.mode == EditorMode::LivePreview
                        && let Some(task_line) = self.task_checkbox_line_at(local_x, local_y)
                    {
                        self.toggle_task_checkbox(task_line);
                        self.pointer_drag = PointerDrag::ConsumedByControl;
                        return;
                    }
                    let byte_idx = self.hit_test(ui.font_system(), local_x, local_y);
                    let extend = ui.input().shift;
                    self.buffer.set_caret(byte_idx, extend);
                    self.pointer_drag = PointerDrag::Selecting;
                    self.bump_paint();
                }
                PointerDrag::Selecting => {
                    let byte_idx = self.hit_test(ui.font_system(), local_x, local_y);
                    if byte_idx != self.buffer.caret() {
                        self.buffer.set_caret(byte_idx, true);
                        self.bump_paint();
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
        let in_live_table = if self.mode == EditorMode::LivePreview {
            self.active_table_cell()
        } else {
            None
        };

        if let Some(ime) = ui.ime_on(response) {
            let preedit = ime.preedit();
            let preedit_cursor = ime.preedit_cursor();
            if self.preedit != preedit || self.preedit_cursor != preedit_cursor {
                self.preedit.clear();
                self.preedit.push_str(preedit);
                self.preedit_cursor = preedit_cursor;
                self.bump_paint();
            }

            let committed = ime.text();
            let pasted_flag = ime.pasted();
            if !committed.is_empty() {
                if in_live_table.is_some() && committed.contains('|') {
                    // Escape raw pipe inside visual table cell so columns never break.
                    let safe = committed.replace('|', "\\|");
                    self.buffer.insert_text(&safe);
                } else {
                    self.buffer.insert_text(committed);
                }
                edited = true;
            } else if pasted_flag
                && let Some(clip_img) = ui.clipboard_image()
            {
                match save_pasted_png(
                    clip_img.png(),
                    self.current_file.as_deref(),
                    self.workspace_dir.as_deref(),
                ) {
                    Ok((_, rel_path)) => {
                        let (line_idx, _) = self.buffer.byte_to_line_col(self.buffer.caret());
                        let line_non_empty = !self.buffer.line_text(line_idx).trim().is_empty();
                        let snippet = if line_non_empty {
                            format!("\n![]({rel_path})\n")
                        } else {
                            format!("![]({rel_path})\n")
                        };
                        self.buffer.insert_text(&snippet);
                        self.images.clear_resolution_cache();
                        self.pending_notice = Some(format!(
                            "{}{rel_path}",
                            self.locale.strings().notice_pasted_image
                        ));
                        edited = true;
                    }
                    Err(err) => {
                        self.pending_notice = Some(err);
                    }
                }
            }
        }

        if ui.key_pressed_on(response, Key::Backspace) {
            if let Some(cell) = &in_live_table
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
            if let Some(cell) = &in_live_table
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
            if let Some(cell) = &in_live_table {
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
        if ui.key_pressed_on(response, Key::Tab) {
            if in_live_table.is_some() {
                self.navigate_table_tab(shift, true, true);
            } else {
                self.buffer.insert_text("  ");
            }
            edited = true;
        }
        if ui.key_pressed_on(response, Key::Left) {
            if let Some(cell) = &in_live_table
                && !shift
                && !self.buffer.has_selection()
            {
                let (_, caret_col) = self.buffer.byte_to_line_col(self.buffer.caret());
                if caret_col <= cell.content_range.start {
                    self.navigate_table_tab(true, false, false);
                } else {
                    self.buffer.move_left(false);
                }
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
            } else {
                self.buffer.move_left(shift);
            }
            edited = true;
        }
        if ui.key_pressed_on(response, Key::Right) {
            if let Some(cell) = &in_live_table
                && !shift
                && !self.buffer.has_selection()
            {
                let (_, caret_col) = self.buffer.byte_to_line_col(self.buffer.caret());
                if caret_col >= cell.content_range.end {
                    self.navigate_table_tab(false, false, false);
                } else {
                    self.buffer.move_right(false);
                }
            } else {
                self.buffer.move_right(shift);
            }
            edited = true;
        }
        if ui.key_pressed_on(response, Key::WordLeft) {
            self.buffer.move_word_left(shift);
            edited = true;
        }
        if ui.key_pressed_on(response, Key::WordRight) {
            self.buffer.move_word_right(shift);
            edited = true;
        }
        if ui.key_pressed_on(response, Key::Up) {
            if in_live_table.is_some() && !shift && self.navigate_table_vertical(false) {
                edited = true;
            } else {
                self.buffer.move_vertical(-1, shift);
                if self.mode == EditorMode::LivePreview && !shift {
                    self.clamp_caret_past_prefix();
                }
                edited = true;
            }
        }
        if ui.key_pressed_on(response, Key::Down) {
            if in_live_table.is_some() && !shift && self.navigate_table_vertical(true) {
                edited = true;
            } else {
                self.buffer.move_vertical(1, shift);
                if self.mode == EditorMode::LivePreview && !shift {
                    self.clamp_caret_past_prefix();
                }
                edited = true;
            }
        }
        if ui.key_pressed_on(response, Key::PageUp) {
            self.buffer.move_vertical(-16, shift);
            edited = true;
        }
        if ui.key_pressed_on(response, Key::PageDown) {
            self.buffer.move_vertical(16, shift);
            edited = true;
        }
        if ui.key_pressed_on(response, Key::Home) {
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
            if let Some(cell) = &in_live_table {
                let line_start = self.buffer.line_content_byte_range(cell.line_idx).start;
                let s = line_start + cell.content_range.start;
                let e = line_start + cell.content_range.end;
                if self.buffer.selection_range() == (s..e) {
                    self.buffer.select_all();
                } else {
                    self.buffer.set_selection(s, e);
                }
            } else {
                self.buffer.select_all();
            }
            edited = true;
        }
        if ui.key_pressed_on(response, Key::Copy) && self.buffer.has_selection() {
            ui.copy_text(self.buffer.selected_text());
        }
        if ui.key_pressed_on(response, Key::Cut) && self.buffer.has_selection() {
            let cut = self.buffer.delete_selection();
            ui.copy_text(cut);
            edited = true;
        }
        if ui.key_pressed_on(response, Key::Undo) && self.buffer.undo() {
            edited = true;
        }
        if ui.key_pressed_on(response, Key::Redo) && self.buffer.redo() {
            edited = true;
        }

        if edited {
            self.need_scroll_to_caret = true;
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
            if let Some(img) = &row.image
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
