//! Cohesive GFM table subsystem: geometry caching, zero-allocation rendering,
//! multi-line in-cell editing, structured rectangular selection, TSV/Markdown
//! clipboard interop, and incremental single-table layout.

use std::ops::Range;

use cpui::{Font, FontSystem, Frame, Rect, Response, StrokeStyle, TextDirection, Theme, Ui};

use crate::markdown::{
    InlineSpan, LineKind, TableAlign, TableBlock, TableCell, TableRowKind, looks_like_table_row,
    parse_inline_spans, split_table_cells_with_ranges,
};

use super::inline::{adjust_cjk_break, styled_font, wrap_line};
use super::{ActiveTableCell, EditorMode, EditorView, VisualRow};

pub(super) const TABLE_TOP_GAP: f32 = 20.0;
pub(super) const TABLE_BOTTOM_GAP: f32 = 14.0;
pub(super) const TABLE_TOOLBAR_H: f32 = 22.0;
pub(super) const TABLE_CORNER_RADIUS: f32 = 6.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct TableCellCoord {
    pub table_id: usize,
    pub editable_row: usize,
    pub col: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct TableRangeSelection {
    pub table_id: usize,
    pub anchor_row: usize,
    pub anchor_col: usize,
    pub focus_row: usize,
    pub focus_col: usize,
}

impl TableRangeSelection {
    pub(super) fn single(coord: TableCellCoord) -> Self {
        Self {
            table_id: coord.table_id,
            anchor_row: coord.editable_row,
            anchor_col: coord.col,
            focus_row: coord.editable_row,
            focus_col: coord.col,
        }
    }

    pub(super) fn row_bounds(self) -> (usize, usize) {
        (
            self.anchor_row.min(self.focus_row),
            self.anchor_row.max(self.focus_row),
        )
    }

    pub(super) fn col_bounds(self) -> (usize, usize) {
        (
            self.anchor_col.min(self.focus_col),
            self.anchor_col.max(self.focus_col),
        )
    }

    pub(super) fn contains(self, editable_row: usize, col: usize) -> bool {
        let (r0, r1) = self.row_bounds();
        let (c0, c1) = self.col_bounds();
        editable_row >= r0 && editable_row <= r1 && col >= c0 && col <= c1
    }

    pub(super) fn is_full_table(self, row_count: usize, col_count: usize) -> bool {
        let (r0, r1) = self.row_bounds();
        let (c0, c1) = self.col_bounds();
        row_count > 0 && col_count > 0 && r0 == 0 && r1 + 1 >= row_count && c0 == 0 && c1 + 1 >= col_count
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TableDragMode {
    Cells,
    Rows,
    Cols,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TableHandle {
    Row {
        table_id: usize,
        editable_row: usize,
    },
    Col {
        table_id: usize,
        col: usize,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TableAction {
    Align(TableAlign),
    AddRow,
    DeleteRow,
    AddCol,
    DeleteCol,
    CopyTsv,
    CopyMarkdown,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct TableToolbarButton {
    pub rect: Rect,
    pub label: &'static str,
    pub action: TableAction,
    pub active: bool,
    pub enabled: bool,
}

/// Cached per-table geometry computed once at layout time and indexed directly by `table_id`.
/// Extensible for future column-resize overrides or horizontal scroll offsets.
#[derive(Debug, Clone)]
pub(super) struct TableMetrics {
    pub table_id: usize,
    pub origin_x: f32,
    pub scroll_x: f32,
    pub total_w: f32,
    pub col_widths: Vec<f32>,
    /// Cumulative left x of each column relative to editor canvas.
    pub col_xs: Vec<f32>,
    pub pad_x: f32,
    pub top_y: f32,
    pub bottom_y: f32,
    /// Document line indices of editable rows in visual order (0 = header, 1.. = body).
    pub editable_lines: Vec<usize>,
    pub font_scale: f32,
    natural_widths: Vec<f32>,
}

impl TableMetrics {
    pub(super) fn new(
        table_id: usize,
        origin_x: f32,
        widths: TableWidths,
        editable_lines: Vec<usize>,
        font_scale: f32,
    ) -> Self {
        let col_widths = widths.fitted;
        let pad_x = table_cell_pad_x(col_widths.len());
        let mut metrics = Self {
            table_id,
            origin_x,
            scroll_x: 0.0,
            total_w: 0.0,
            col_xs: Vec::with_capacity(col_widths.len()),
            col_widths,
            pad_x,
            top_y: 0.0,
            bottom_y: 0.0,
            editable_lines,
            font_scale,
            natural_widths: widths.natural,
        };
        metrics.update_column_positions();
        metrics
    }

    pub(super) fn col_count(&self) -> usize {
        self.col_widths.len()
    }

    pub(super) fn row_count(&self) -> usize {
        self.editable_lines.len()
    }

    pub(super) fn col_at_x(&self, local_x: f32) -> usize {
        if self.col_widths.is_empty() {
            return 0;
        }
        self.col_xs.partition_point(|&x| x <= local_x).saturating_sub(1)
    }

    pub(super) fn col_strictly_at_x(&self, local_x: f32) -> Option<usize> {
        if local_x < self.origin_x || local_x > self.origin_x + self.total_w {
            return None;
        }
        Some(self.col_at_x(local_x))
    }

    pub(super) fn editable_row_of_line(&self, line_idx: usize) -> Option<usize> {
        self.editable_lines.binary_search(&line_idx).ok()
    }

    pub(super) fn font_for_role(&self, role: &TableRowKind) -> Font {
        table_font_for_role(role, self.font_scale)
    }

    // 首次排版和列宽变化时，按相同的累加顺序更新列起点和表格总宽。
    pub(super) fn max_scroll(&self, viewport: f32) -> f32 {
        let margin = self.origin_x + self.scroll_x;
        (self.total_w + margin * 2.0 - viewport).max(0.0)
    }

    /// Keep one set of viewport-relative coordinates for painting, hit tests,
    /// range selection, drag handles and input method candidate positioning.
    pub(super) fn scroll_to(&mut self, offset: f32, viewport: f32) -> bool {
        let next = offset.clamp(0.0, self.max_scroll(viewport));
        if (self.scroll_x - next).abs() < 0.01 { return false; }
        self.origin_x += self.scroll_x - next;
        self.scroll_x = next;
        self.update_column_positions();
        true
    }

    fn update_column_positions(&mut self) {
        self.col_xs.clear();
        let mut x = self.origin_x;
        for &width in &self.col_widths {
            self.col_xs.push(x);
            x += width;
        }
        self.total_w = x - self.origin_x;
    }
}

#[derive(Debug, Clone)]
#[cfg_attr(test, derive(PartialEq))]
pub(super) struct WrappedCellLine {
    pub text: String,
    pub width: f32,
}

/// Pre-parsed and pre-measured visual data for a single inactive table cell.
#[derive(Debug, Clone)]
#[cfg_attr(test, derive(PartialEq))]
pub(super) struct CachedTableCell {
    pub spans: Vec<InlineSpan>,
    pub single_line_w: f32,
    pub wrapped_lines: Option<Vec<WrappedCellLine>>,
}

/// Attached to `VisualRow.table_row` so hot-path `paint` performs zero heap allocations
/// and zero redundant Markdown parsing or text width measurement.
#[derive(Debug, Clone)]
#[cfg_attr(test, derive(PartialEq))]
pub(super) struct TableRowRenderCache {
    pub table_id: usize,
    pub editable_row_idx: usize,
    pub body_index: usize,
    pub line_h: f32,
    pub cells: Vec<CachedTableCell>,
}

pub(super) fn table_body_font_size(font_scale: f32) -> f32 {
    (13.5 * font_scale).clamp(11.0, 21.0)
}

pub(super) fn table_header_font_size(font_scale: f32) -> f32 {
    (12.75 * font_scale).clamp(10.5, 20.0)
}

pub(super) fn table_font_for_role(role: &TableRowKind, font_scale: f32) -> Font {
    if *role == TableRowKind::Header {
        Font::ui(table_header_font_size(font_scale)).bold()
    } else {
        Font::ui(table_body_font_size(font_scale))
    }
}

/// Adaptive horizontal cell padding: generous for small tables, compact for wide data tables.
pub(super) fn table_cell_pad_x(col_count: usize) -> f32 {
    if col_count >= 9 {
        8.0
    } else if col_count >= 6 {
        10.0
    } else {
        13.0
    }
}

pub(super) fn aligned_cell_x(
    cell_x: f32,
    col_w: f32,
    content_w: f32,
    align: TableAlign,
    pad_x: f32,
) -> f32 {
    let avail_w = (col_w - pad_x * 2.0).max(0.0);
    match align {
        TableAlign::Left => cell_x + pad_x,
        TableAlign::Center => cell_x + pad_x + ((avail_w - content_w) * 0.5).max(0.0),
        TableAlign::Right => cell_x + pad_x + (avail_w - content_w).max(0.0),
    }
}

pub(super) fn table_origin_x_for(
    table_w: f32,
    content_x: f32,
    content_w: f32,
    viewport_w: f32,
) -> f32 {
    if table_w > content_w + 1.0 {
        ((viewport_w - table_w) * 0.5).max(28.0)
    } else {
        content_x
    }
}

fn measure_spans_with_fonts(fonts: &FontSystem, base_font: Font, spans: &[InlineSpan]) -> f32 {
    let mut total = 0.0;
    for span in spans {
        let font = styled_font(base_font, span.style);
        if span.style.code {
            total += fonts.measure(font, &span.text) + 10.0;
        } else if span.style.highlight || span.style.wikilink {
            total += fonts.measure(font, &span.text) + 8.0;
        } else {
            total += fonts.measure(font, &span.text);
        }
    }
    total
}

/// 全量布局同时测量每个单元格的样式与自然宽度，避免建行时重复解析和字形测量（省掉 50% 排版开销）。
pub(super) fn measure_single_table(
    fonts: &FontSystem,
    kinds: &[LineKind],
    table: &TableBlock,
    content_w: f32,
    max_table_w: f32,
    font_scale: f32,
) -> (TableWidths, Vec<Vec<CachedTableCell>>) {
    let col_count = table.col_count.max(1);
    let mut widths = vec![58.0 * font_scale; col_count];
    let header_font = table_font_for_role(&TableRowKind::Header, font_scale);
    let body_font = table_font_for_role(&TableRowKind::Body, font_scale);
    let pad_x = table_cell_pad_x(col_count);
    let mut row_cells: Vec<Vec<CachedTableCell>> = Vec::new();

    let end = (table.last_line + 1).min(kinds.len());
    for kind in &kinds[table.header_line.min(end)..end] {
        let LineKind::TableRow {
            table_id,
            role,
            cells,
            ..
        } = kind
        else {
            continue;
        };
        if *table_id != table.table_id || *role == TableRowKind::Separator {
            continue;
        }
        let font = if *role == TableRowKind::Header {
            header_font
        } else {
            body_font
        };
        let mut measured_row = Vec::with_capacity(cells.len().min(col_count));
        for (i, cell) in cells.iter().take(col_count).enumerate() {
            let measured = CachedTableCell::measure(fonts, font, &cell.text);
            let w = measured.single_line_w + pad_x * 2.0 + 4.0;
            if w > widths[i] {
                widths[i] = w;
            }
            measured_row.push(measured);
        }
        row_cells.push(measured_row);
    }

    let fitted = fit_table_widths(widths.clone(), content_w, max_table_w, font_scale);
    (TableWidths { natural: widths, fitted }, row_cells)
}

/// Builds a single pre-cached `VisualRow` from pre-measured cells (zero redundant parsing/measurement).
#[allow(clippy::too_many_arguments)]
pub(super) fn build_table_visual_row_from_cells(
    fonts: &FontSystem,
    line_idx: usize,
    line_str: &str,
    role: &TableRowKind,
    mut cached_cells: Vec<CachedTableCell>,
    metrics: &TableMetrics,
    editable_row_idx: usize,
    body_index: usize,
    y: f32,
) -> VisualRow {
    let font = metrics.font_for_role(role);
    let mut max_lines = 1;
    for (cell, &col_w) in cached_cells.iter_mut().zip(metrics.col_widths.iter()) {
        cell.rewrap(fonts, font, col_w, metrics.pad_x);
        if let Some(lines) = &cell.wrapped_lines {
            max_lines = max_lines.max(lines.len());
        }
    }
    let (row_h, baseline, line_h) = table_row_geometry(fonts, font, *role == TableRowKind::Header, metrics.font_scale, max_lines);

    VisualRow {
        line_idx,
        byte_range: 0..line_str.len(),
        y,
        height: row_h,
        baseline,
        text_x: metrics.origin_x,
        font,
        is_first_of_line: true,
        hanging_prefix_bytes: 0,
        table_row: Some(Box::new(TableRowRenderCache {
            table_id: metrics.table_id,
            editable_row_idx,
            body_index,
            line_h,
            cells: cached_cells,
        })),
        special: None,
    }
}

/// Generic word- and CJK-aware line wrapper over an arbitrary text width measurer.
/// Used identically by active-cell painting (`Frame::measure`), `hit_test`, and IME caret
/// positioning (`FontSystem::measure`) so wrapped in-cell editing never drifts or jumps.
fn wrap_text_ranges<F>(text: &str, max_width: f32, font_size: f32, mut measure: F) -> Vec<Range<usize>>
where
    F: FnMut(&str) -> f32,
{
    if text.is_empty() || measure(text) <= max_width {
        return std::iter::once(0..text.len()).collect();
    }

    let mut char_offsets: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
    char_offsets.push(text.len());
    let total_chars = char_offsets.len() - 1;

    let mut ranges = Vec::new();
    let mut ci = 0usize;
    let est_chars = ((max_width / (font_size * 0.52).max(4.0)) as usize).clamp(4, 128);

    while ci < total_chars {
        let row_start = char_offsets[ci];
        if total_chars - ci <= est_chars * 2 && measure(&text[row_start..]) <= max_width {
            ranges.push(row_start..text.len());
            break;
        }

        let mut lo = ci + 1;
        let mut hi = (ci + est_chars).min(total_chars);
        while hi < total_chars && measure(&text[row_start..char_offsets[hi]]) <= max_width {
            lo = hi;
            hi = (ci + (hi - ci) * 2).min(total_chars);
        }
        if hi == total_chars && measure(&text[row_start..char_offsets[hi]]) <= max_width {
            ranges.push(row_start..text.len());
            break;
        }

        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            if measure(&text[row_start..char_offsets[mid]]) <= max_width {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }

        let mut break_ci = adjust_cjk_break(text, &char_offsets, ci, lo.max(ci + 1));
        let break_byte = char_offsets[break_ci];
        let segment = &text[row_start..break_byte];

        let splitting_ascii = break_ci < total_chars
            && segment.chars().next_back().is_some_and(|c| c.is_ascii_alphanumeric())
            && text[break_byte..]
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphanumeric());

        if splitting_ascii {
            let mut ws = segment.len();
            while ws > 0
                && let Some(prev) = segment[..ws].chars().next_back()
                && (prev.is_ascii_alphanumeric() || prev == '_')
            {
                ws -= prev.len_utf8();
            }
            if ws > 0 && (segment.len() - ws) < 24 {
                let target_byte = row_start + ws;
                if let Ok(found_ci) = char_offsets[ci..=break_ci].binary_search(&target_byte) {
                    break_ci = ci + found_ci;
                }
            }
        }

        ranges.push(row_start..char_offsets[break_ci]);
        ci = break_ci;
    }

    if ranges.is_empty() {
        ranges.push(0..text.len());
    }
    ranges
}

/// Parses clipboard text as a 2D TSV / multi-line grid when it contains `\t` or multiple lines.
pub(super) fn parse_tsv_grid(text: &str) -> Option<Vec<Vec<String>>> {
    if !text.contains('\t') && !text.contains('\n') && !text.contains('\r') {
        return None;
    }
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let trimmed = normalized.strip_suffix('\n').unwrap_or(&normalized);
    if trimmed.is_empty() {
        return None;
    }
    let rows: Vec<Vec<String>> = trimmed
        .split('\n')
        .map(|line| line.split('\t').map(str::to_owned).collect())
        .collect();
    if rows.len() == 1 && rows[0].len() <= 1 {
        return None;
    }
    Some(rows)
}

fn clean_cell_plain_data(cell_text: &str) -> String {
    let plain: String = parse_inline_spans(cell_text)
        .into_iter()
        .map(|s| s.text)
        .collect();
    plain
        .replace(['\t', '\r', '\n'], " ")
        .trim()
        .to_owned()
}

fn escape_md_cell_text(text: &str) -> String {
    text.replace('|', "\\|")
}

impl EditorView {
    pub(super) fn scroll_table_at(&mut self, doc_y: f32, delta: f32) -> bool {
        let Some(table) = self.table_near_doc_y(doc_y, 0.0, 0.0) else { return false };
        if table.max_scroll(self.viewport_size.0) < 0.5 { return false; }
        self.set_table_scroll(table.table_id, table.scroll_x + delta);
        true
    }

    pub(super) fn set_table_scroll(&mut self, id: usize, offset: f32) {
        if self.layout.table_metrics[id].scroll_to(offset, self.viewport_size.0) {
            self.ime_caret_cache = None;
            self.bump_paint();
        }
    }

    pub(super) fn reveal_table_column(&mut self, force: bool) {
        let cell = (self.mode == EditorMode::LivePreview && !self.layout.table_metrics.is_empty())
            .then(|| self.active_editing_table_cell().or_else(|| self.active_table_cell())).flatten();
        let target = cell.map(|c| (c.table_id, c.line_idx, c.col_idx));
        if !force && self.last_table_focus == target { return; }
        self.last_table_focus = target;
        let Some((id, _, col)) = target else { return };
        let m = &self.layout.table_metrics[id];
        let Some(&x) = m.col_xs.get(col) else { return };
        let spare = self.viewport_size.0 - 20.0 - x - m.col_widths[col];
        let dx = if x < 20.0 { x - 20.0 } else { (-spare).max(0.0) };
        self.set_table_scroll(id, m.scroll_x + dx);
    }

    pub(super) fn table_metrics(&self, table_id: usize) -> Option<&TableMetrics> {
        self.layout.table_metrics.get(table_id)
    }

    /// Validates `self.table_selection` against the current layout and returns it if still in bounds.
    pub(super) fn valid_table_selection(&self) -> Option<TableRangeSelection> {
        let sel = self.table_selection?;
        let metrics = self.table_metrics(sel.table_id)?;
        if metrics.row_count() == 0 || metrics.col_count() == 0 {
            return None;
        }
        let max_r = metrics.row_count() - 1;
        let max_c = metrics.col_count() - 1;
        Some(TableRangeSelection {
            table_id: sel.table_id,
            anchor_row: sel.anchor_row.min(max_r),
            anchor_col: sel.anchor_col.min(max_c),
            focus_row: sel.focus_row.min(max_r),
            focus_col: sel.focus_col.min(max_c),
        })
    }

    /// 多选时仅在预编辑期间显示左上格的临时输入，避免修改真实光标和选区。
    pub(super) fn active_editing_table_cell(&self) -> Option<ActiveTableCell> {
        if self.mode != EditorMode::LivePreview {
            return None;
        }
        if self.table_selection.is_some() {
            if self.preedit.is_empty() {
                return None;
            }
            let sel = self.valid_table_selection()?;
            let line_idx = self.layout.table_metrics[sel.table_id].editable_lines[sel.row_bounds().0];
            let col_idx = sel.col_bounds().0;
            let LineKind::TableRow { role, cells, .. } = &self.layout.line_kinds[line_idx] else {
                return None;
            };
            return Some(ActiveTableCell {
                table_id: sel.table_id,
                line_idx,
                col_idx,
                role: role.clone(),
                content_range: cells.get(col_idx).map_or_else(|| {
                    let end = self.layout.line_texts[line_idx].len();
                    end..end
                }, |cell| cell.content_range.clone()),
            });
        }
        let cell = self.active_table_cell()?;
        let sel = self.buffer.selection_range();
        if sel.start < sel.end {
            let line_start = self.buffer.line_content_byte_range(cell.line_idx).start;
            let cell_abs_start = line_start + cell.content_range.start;
            let cell_abs_end = line_start + cell.content_range.end;
            if sel.start < cell_abs_start || sel.end > cell_abs_end {
                // Stream selection extends outside this cell -> suppress single-cell edit frame!
                return None;
            }
        }
        Some(cell)
    }

    /// Resolves `(table_id, editable_row, col)` if `(local_x, local_y)` lands strictly inside a table cell.
    pub(super) fn table_cell_at_point(&self, local_x: f32, local_y: f32) -> Option<TableCellCoord> {
        if self.mode != EditorMode::LivePreview {
            return None;
        }
        let doc_y = local_y + self.scroll_y;
        let row = self.row_at_doc_y(doc_y)?;
        let cache = row.table_row.as_deref()?;
        let metrics = self.table_metrics(cache.table_id)?;
        let col = metrics.col_strictly_at_x(local_x)?;
        Some(TableCellCoord {
            table_id: cache.table_id,
            editable_row: cache.editable_row_idx,
            col,
        })
    }

    /// Binary search including the handle above or scrollbar below the table.
    pub(super) fn table_near_doc_y(&self, doc_y: f32, top_pad: f32, bottom_pad: f32) -> Option<&TableMetrics> {
        let idx = self
            .layout
            .table_metrics
            .partition_point(|m| m.bottom_y + bottom_pad < doc_y);
        let metrics = self.layout.table_metrics.get(idx)?;
        if doc_y >= metrics.top_y - top_pad {
            Some(metrics)
        } else {
            None
        }
    }

    /// O(log N) lookup of the editable row index inside `metrics` containing `doc_y`.
    fn editable_row_at_doc_y(&self, metrics: &TableMetrics, doc_y: f32) -> Option<usize> {
        let row = self.row_at_doc_y(doc_y)?;
        let cache = row.table_row.as_deref()?;
        if cache.table_id == metrics.table_id {
            Some(cache.editable_row_idx)
        } else {
            None
        }
    }

    /// Resolves `(editable_row, col)` clamped to the table's bounds while dragging a `TableRangeSelection`.
    pub(super) fn table_cell_clamped_at_point(
        &self,
        table_id: usize,
        local_x: f32,
        local_y: f32,
    ) -> Option<(usize, usize)> {
        let metrics = self.table_metrics(table_id)?;
        if metrics.row_count() == 0 || metrics.col_count() == 0 {
            return None;
        }
        let doc_y = local_y + self.scroll_y;
        let col = metrics.col_at_x(local_x);

        let best_row = if doc_y <= metrics.top_y {
            0
        } else if doc_y >= metrics.bottom_y {
            metrics.row_count() - 1
        } else if let Some(er) = self.editable_row_at_doc_y(metrics, doc_y) {
            er
        } else {
            // Binary search fallback when doc_y lands directly on a zero-height separator boundary.
            let pos = metrics.editable_lines.partition_point(|&line_idx| {
                self.layout
                    .line_first_row
                    .get(line_idx)
                    .and_then(|&ridx| self.layout.rows.get(ridx))
                    .is_some_and(|r| r.y + r.height <= doc_y)
            });
            pos.min(metrics.row_count() - 1)
        };
        Some((best_row, col))
    }

    /// Detects whether the pointer is over a subtle row handle (left gutter) or column handle (top edge).
    /// Runs in O(log N) via binary search regardless of document/table size.
    pub(super) fn table_handle_at_pointer(&self, ui: &Ui<'_>, response: &Response) -> Option<TableHandle> {
        if self.mode != EditorMode::LivePreview || self.layout.table_metrics.is_empty() {
            return None;
        }
        let (px, py) = ui.pointer()?;
        let rect = response.rect();
        let lx = px - rect.x;
        let ly = py - rect.y;
        let doc_y = ly + self.scroll_y;

        let metrics = self.table_near_doc_y(doc_y, 12.0, 0.0)?;
        if metrics.row_count() == 0 || metrics.col_count() == 0 {
            return None;
        }

        // Left row handle strip: 17px wide immediately outside the left border.
        if lx >= metrics.origin_x - 18.0
            && lx < metrics.origin_x - 1.0
            && doc_y >= metrics.top_y
            && doc_y <= metrics.bottom_y
            && let Some(er) = self.editable_row_at_doc_y(metrics, doc_y)
        {
            return Some(TableHandle::Row {
                table_id: metrics.table_id,
                editable_row: er,
            });
        }

        // Top column handle strip: 10px strip directly above the table header
        // (suppressed directly behind the floating table toolbar so handles never flicker).
        if doc_y >= metrics.top_y - 11.0
            && doc_y < metrics.top_y - 1.0
            && !self.point_in_table_toolbar_bar(lx, ly)
            && let Some(col) = metrics.col_strictly_at_x(lx)
        {
            return Some(TableHandle::Col {
                table_id: metrics.table_id,
                col,
            });
        }
        None
    }

    /// Tracks which table & editable row the pointer is hovering (for subtle row hover tint & handles).
    /// Runs in O(log N) via binary search regardless of document/table size.
    pub(super) fn hovered_table_row_at_pointer(
        &self,
        ui: &Ui<'_>,
        response: &Response,
    ) -> Option<(usize, usize)> {
        if self.mode != EditorMode::LivePreview || self.layout.table_metrics.is_empty() {
            return None;
        }
        let (px, py) = ui.pointer()?;
        let rect = response.rect();
        let lx = px - rect.x;
        let ly = py - rect.y;
        let doc_y = ly + self.scroll_y;

        let metrics = self.table_near_doc_y(doc_y, 0.0, 0.0)?;
        if lx >= metrics.origin_x - 20.0
            && lx <= metrics.origin_x + metrics.total_w + 4.0
            && doc_y >= metrics.top_y
            && doc_y <= metrics.bottom_y
        {
            let er = self.editable_row_at_doc_y(metrics, doc_y)?;
            return Some((metrics.table_id, er));
        }
        None
    }

    /// Multi-line aware character hit-testing inside a visual table row.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn table_hit_test_row(
        &self,
        fonts: &FontSystem,
        row: &VisualRow,
        line_text: &str,
        line_start: usize,
        table_id: usize,
        role: &TableRowKind,
        cells: &[TableCell],
        alignments: &[TableAlign],
        local_x: f32,
        local_y: f32,
    ) -> usize {
        let Some(metrics) = self.table_metrics(table_id) else {
            return line_start;
        };
        let hit_col = metrics.col_at_x(local_x);
        let Some(cell) = cells.get(hit_col) else {
            return line_start + line_text.len();
        };
        let cell_x = metrics.col_xs[hit_col];
        let col_w = metrics.col_widths[hit_col];
        let cell_font = metrics.font_for_role(role);
        let align = alignments.get(hit_col).copied().unwrap_or(TableAlign::Left);
        let raw_cell = &line_text[cell.content_range.clone()];
        let avail_w = (col_w - metrics.pad_x * 2.0).max(24.0);
        let wrapped = wrap_text_ranges(raw_cell, avail_w, cell_font.size, |s| {
            fonts.measure(cell_font, s)
        });

        let target_range = if wrapped.len() <= 1 {
            wrapped[0].clone()
        } else {
            let line_h = row
                .table_row
                .as_deref()
                .map(|c| c.line_h)
                .unwrap_or_else(|| {
                    let fm = fonts.metrics(cell_font);
                    ((fm.ascent + fm.descent).max(cell_font.size) * 1.38).ceil()
                });
            let block_h = wrapped.len() as f32 * line_h;
            let top_pad = ((row.height - block_h) * 0.5).max(8.0 * metrics.font_scale);
            let doc_y = local_y + self.scroll_y;
            let rel_y = (doc_y - (row.y + top_pad)).max(0.0);
            let sub_idx = ((rel_y / line_h).floor() as usize).min(wrapped.len() - 1);
            wrapped[sub_idx].clone()
        };

        let seg = &raw_cell[target_range.clone()];
        let seg_w = fonts.measure(cell_font, seg);
        let text_start_x = aligned_cell_x(cell_x, col_w, seg_w, align, metrics.pad_x);
        let rel_x = (local_x - text_start_x).max(0.0);
        let rel_byte = fonts.index_at(cell_font, seg, TextDirection::Ltr, rel_x);
        line_start + cell.content_range.start + target_range.start + rel_byte
    }

    /// Multi-line aware IME caret rectangle inside an active visual table cell.
    pub(super) fn table_ime_caret_rect(
        &self,
        fonts: &FontSystem,
        row: &VisualRow,
        cell: &ActiveTableCell,
        caret_col: usize,
    ) -> Option<Rect> {
        let metrics = self.table_metrics(cell.table_id)?;
        let LineKind::TableRow { alignments, .. } = self.layout.line_kinds.get(row.line_idx)? else {
            return None;
        };
        let line_text = &self.layout.line_texts[row.line_idx];
        let cell_x = *metrics.col_xs.get(cell.col_idx)?;
        let col_w = *metrics.col_widths.get(cell.col_idx)?;
        let cell_font = metrics.font_for_role(&cell.role);
        let align = alignments
            .get(cell.col_idx)
            .copied()
            .unwrap_or(TableAlign::Left);
        let raw_cell = if self.table_selection.is_some() { "" } else { &line_text[cell.content_range.clone()] };
        let local_caret = caret_col
            .saturating_sub(cell.content_range.start)
            .min(raw_cell.len());

        let (composed, display_caret) = if self.preedit.is_empty() {
            (raw_cell.to_owned(), local_caret)
        } else {
            let mut buf = String::with_capacity(raw_cell.len() + self.preedit.len());
            buf.push_str(&raw_cell[..local_caret]);
            buf.push_str(&self.preedit);
            buf.push_str(&raw_cell[local_caret..]);
            let pre_off = match &self.preedit_cursor {
                Some(c) => c.end.min(self.preedit.len()),
                None => self.preedit.len(),
            };
            (buf, local_caret + pre_off)
        };

        let avail_w = (col_w - metrics.pad_x * 2.0).max(24.0);
        let wrapped = wrap_text_ranges(&composed, avail_w, cell_font.size, |s| {
            fonts.measure(cell_font, s)
        });
        let fm = fonts.metrics(cell_font);
        let raw_h = (fm.ascent + fm.descent).max(cell_font.size);
        let line_h = row
            .table_row
            .as_deref()
            .map(|c| c.line_h)
            .unwrap_or((raw_h * 1.38).ceil());

        let sub_idx = wrapped
            .iter()
            .enumerate()
            .find(|(idx, r)| {
                display_caret >= r.start
                    && (display_caret < r.end || *idx + 1 == wrapped.len() || display_caret == r.end)
            })
            .map(|(idx, _)| idx)
            .unwrap_or(0);
        let r = &wrapped[sub_idx];
        let seg = &composed[r.clone()];
        let seg_w = fonts.measure(cell_font, seg);
        let draw_x = aligned_cell_x(cell_x, col_w, seg_w, align, metrics.pad_x);
        let cx = draw_x
            + fonts.caret_x(
                cell_font,
                seg,
                TextDirection::Ltr,
                display_caret.saturating_sub(r.start).min(seg.len()),
            );

        let block_h = wrapped.len() as f32 * line_h;
        let v_shift = active_cell_vertical_shift(
            row.height,
            block_h,
            line_h,
            sub_idx,
            metrics.font_scale,
        );
        let top_y = if wrapped.len() > 1 {
            row.y + ((row.height - block_h) * 0.5).max(8.0 * metrics.font_scale)
                + sub_idx as f32 * line_h
                - v_shift
        } else {
            row.y + (row.height - raw_h) * 0.5
        };

        Some(Rect::new(cx, top_y - self.scroll_y, 2.0, raw_h.max(16.0)))
    }

    /// Serializes a `TableRangeSelection` as pure tab-separated data (TSV).
    pub(super) fn serialize_table_range_tsv(&self, sel: TableRangeSelection) -> String {
        let Some(metrics) = self.table_metrics(sel.table_id) else {
            return String::new();
        };
        let (r0, r1) = sel.row_bounds();
        let (c0, c1) = sel.col_bounds();
        let mut out_lines = Vec::with_capacity(r1 - r0 + 1);

        for er in r0..=r1.min(metrics.row_count().saturating_sub(1)) {
            let line_idx = metrics.editable_lines[er];
            let Some(LineKind::TableRow { cells, .. }) = self.layout.line_kinds.get(line_idx)
            else {
                continue;
            };
            let mut cols = Vec::with_capacity(c1 - c0 + 1);
            for ci in c0..=c1.min(metrics.col_count().saturating_sub(1)) {
                let raw = cells.get(ci).map(|c| c.text.as_str()).unwrap_or("");
                cols.push(clean_cell_plain_data(raw));
            }
            out_lines.push(cols.join("\t"));
        }
        out_lines.join("\n")
    }

    /// Serializes a `TableRangeSelection` as a valid GFM Markdown table.
    pub(super) fn serialize_table_range_markdown(&self, sel: TableRangeSelection) -> String {
        let Some(metrics) = self.table_metrics(sel.table_id) else {
            return String::new();
        };
        let Some(table) = self.layout.tables.get(sel.table_id) else {
            return String::new();
        };
        let (r0, r1) = sel.row_bounds();
        let (c0, c1) = sel.col_bounds();
        let max_c = c1.min(metrics.col_count().saturating_sub(1));
        let mut lines = Vec::with_capacity(r1 - r0 + 2);

        for (out_idx, er) in (r0..=r1.min(metrics.row_count().saturating_sub(1))).enumerate() {
            let line_idx = metrics.editable_lines[er];
            let Some(LineKind::TableRow { cells, .. }) = self.layout.line_kinds.get(line_idx)
            else {
                continue;
            };
            let mut row_s = String::from("|");
            for ci in c0..=max_c {
                let txt = cells
                    .get(ci)
                    .map(|c| escape_md_cell_text(&c.text))
                    .unwrap_or_default();
                row_s.push(' ');
                row_s.push_str(&txt);
                row_s.push_str(" |");
            }
            lines.push(row_s);

            if out_idx == 0 {
                let mut sep_s = String::from("|");
                for ci in c0..=max_c {
                    let align = table.alignments.get(ci).copied().unwrap_or(TableAlign::Left);
                    sep_s.push(' ');
                    sep_s.push_str(align.separator_token());
                    sep_s.push_str(" |");
                }
                lines.push(sep_s);
            }
        }
        lines.join("\n")
    }

    /// Handles 4-level progressive `Cmd+A` inside a table:
    /// cell text -> full row -> full table -> full document.
    pub(super) fn handle_table_select_all(&mut self) -> bool {
        if self.mode != EditorMode::LivePreview {
            return false;
        }
        if let Some(sel) = self.valid_table_selection() {
            let Some(metrics) = self.table_metrics(sel.table_id) else {
                return false;
            };
            let rows = metrics.row_count();
            let cols = metrics.col_count();
            if sel.is_full_table(rows, cols) {
                self.table_selection = None;
                self.buffer.select_all();
            } else {
                self.table_selection = Some(TableRangeSelection {
                    table_id: sel.table_id,
                    anchor_row: 0,
                    anchor_col: 0,
                    focus_row: rows - 1,
                    focus_col: cols - 1,
                });
            }
            return true;
        }

        let Some(cell) = self.active_table_cell() else {
            return false;
        };
        let Some(metrics) = self.table_metrics(cell.table_id) else {
            return false;
        };
        let line_start = self.buffer.line_content_byte_range(cell.line_idx).start;
        let s = line_start + cell.content_range.start;
        let e = line_start + cell.content_range.end;
        if s < e && self.buffer.selection_range() != (s..e) {
            self.buffer.set_selection(s, e);
            return true;
        }
        if let Some(er) = metrics.editable_row_of_line(cell.line_idx)
            && metrics.col_count() > 0
        {
            self.table_selection = Some(TableRangeSelection {
                table_id: cell.table_id,
                anchor_row: er,
                anchor_col: 0,
                focus_row: er,
                focus_col: metrics.col_count() - 1,
            });
            return true;
        }
        false
    }

    /// Expands or contracts a `TableRangeSelection` with `Shift+Arrow`.
    pub(super) fn extend_table_selection(&mut self, dr: isize, dc: isize) -> bool {
        if self.mode != EditorMode::LivePreview {
            return false;
        }
        let current = if let Some(sel) = self.valid_table_selection() {
            sel
        } else if let Some(cell) = self.active_table_cell()
            && let Some(metrics) = self.table_metrics(cell.table_id)
            && let Some(er) = metrics.editable_row_of_line(cell.line_idx)
        {
            TableRangeSelection::single(TableCellCoord {
                table_id: cell.table_id,
                editable_row: er,
                col: cell.col_idx,
            })
        } else {
            return false;
        };

        let Some(metrics) = self.table_metrics(current.table_id) else {
            return false;
        };
        let max_r = metrics.row_count().saturating_sub(1);
        let max_c = metrics.col_count().saturating_sub(1);
        let next_r = (current.focus_row as isize + dr).clamp(0, max_r as isize) as usize;
        let next_c = (current.focus_col as isize + dc).clamp(0, max_c as isize) as usize;

        let target_line = metrics.editable_lines.get(next_r).copied();
        self.table_selection = Some(TableRangeSelection {
            focus_row: next_r,
            focus_col: next_c,
            ..current
        });
        if let Some(target_line) = target_line {
            self.move_caret_into_cell(target_line, next_c, false);
        }
        true
    }

    pub(super) fn move_caret_into_cell(&mut self, line_idx: usize, col_idx: usize, select_all_cell: bool) {
        let Some(LineKind::TableRow { cells, .. }) = self.layout.line_kinds.get(line_idx) else {
            return;
        };
        self.virtual_cell = None;
        let Some(cell) = cells.get(col_idx) else {
            self.buffer.set_caret(self.buffer.line_content_byte_range(line_idx).end, false);
            self.virtual_cell = Some((self.buffer.version(), line_idx, col_idx));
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

    /// Missing cells share the row-end byte offset. Materialize the visual
    /// column and insert its initial contents in one undo record.
    pub(super) fn insert_in_virtual_cell(&mut self, text: &str, caret_back: usize) -> bool {
        if self.virtual_cell.is_none() || self.table_selection.is_some() || self.buffer.has_selection() {
            return false;
        }
        let Some(cell) = self.active_editing_table_cell() else { return false };
        let line = cell.line_idx;
        let col = cell.col_idx;
        if !matches!(&self.layout.line_kinds[line], LineKind::TableRow { cells, .. } if col >= cells.len()) {
            return false;
        }
        if !text.is_empty() {
            self.buffer.table_replace_rect(&[line], col, col, text);
            self.buffer.set_caret(self.buffer.caret().saturating_sub(caret_back), false);
            self.virtual_cell = None;
        }
        true
    }

    /// 在一次撤销操作内替换多选单元格，传入空文本时清空选区。
    pub(super) fn replace_table_selection_cells(&mut self, text: &str) -> bool {
        let Some(sel) = self.valid_table_selection() else {
            return false;
        };
        let (r0, r1) = sel.row_bounds();
        let (c0, c1) = sel.col_bounds();
        let lines = &self.layout.table_metrics[sel.table_id].editable_lines[r0..=r1];
        self.buffer.table_replace_rect(lines, c0, c1, text);
        true
    }

    /// Pastes a TSV / multi-line grid into the active table cell or top-left of `TableRangeSelection`.
    pub(super) fn try_paste_tsv_into_table(&mut self, text: &str) -> bool {
        if self.mode != EditorMode::LivePreview {
            return false;
        }
        let Some(grid) = parse_tsv_grid(text) else {
            return false;
        };

        let (table_id, start_row, start_col) = if let Some(sel) = self.valid_table_selection() {
            let (r0, _) = sel.row_bounds();
            let (c0, _) = sel.col_bounds();
            (sel.table_id, r0, c0)
        } else if let Some(cell) = self.active_table_cell()
            && let Some(metrics) = self.table_metrics(cell.table_id)
            && let Some(er) = metrics.editable_row_of_line(cell.line_idx)
        {
            (cell.table_id, er, cell.col_idx)
        } else {
            return false;
        };

        let Some(table) = self.layout.tables.get(table_id).cloned() else {
            return false;
        };
        let (end_r, end_c) = self.buffer.table_paste_tsv(
            table.header_line,
            table.separator_line,
            table.last_line,
            table.col_count,
            start_row,
            start_col,
            &grid,
        );
        self.table_selection = Some(TableRangeSelection {
            table_id,
            anchor_row: start_row,
            anchor_col: start_col,
            focus_row: end_r,
            focus_col: end_c,
        });
        true
    }

    /// 只测量修改过的单元格。列宽变化时复用其余行的文本和测量值，仅更新受影响的折行。
    pub(super) fn try_incremental_table_line_layout(&mut self, fonts: &FontSystem, edit_line: usize) -> bool {
        if self.mode != EditorMode::LivePreview {
            return false;
        }
        let Some(LineKind::TableRow { table_id, role, cells, .. }) = self.layout.line_kinds.get_mut(edit_line) else {
            return false;
        };
        if *role == TableRowKind::Separator {
            return false;
        }
        let table_id = *table_id;
        let Some(table) = self.layout.tables.get(table_id) else {
            return false;
        };
        let new_str = self.buffer.line_text(edit_line);
        if !looks_like_table_row(&new_str) {
            return false;
        }
        let new_cells = split_table_cells_with_ranges(&new_str);
        if new_cells.is_empty() || new_cells.len() > table.col_count || (edit_line == table.header_line && new_cells.len() != table.col_count) {
            return false;
        }
        if new_cells.len() != cells.len() {
            // Only the first commit to a missing cell changes the row's shape.
            return false;
        }

        let Some(&row_idx) = self.layout.line_first_row.get(edit_line) else {
            return false;
        };
        let Some(metrics) = self.layout.table_metrics.get_mut(table_id) else {
            return false;
        };
        let font = metrics.font_for_role(role);
        let mut widths_changed = false;
        for (col, (old, new)) in cells.iter().zip(&new_cells).enumerate() {
            if old.text == new.text {
                continue;
            }
            let Some(cache) = &mut self.layout.rows[row_idx].table_row else {
                return false;
            };
            let old_w = cache.cells[col].single_line_w + metrics.pad_x * 2.0 + 4.0;
            cache.cells[col] = CachedTableCell::measure(fonts, font, &new.text);
            let new_w = cache.cells[col].single_line_w + metrics.pad_x * 2.0 + 4.0;
            let widest = &mut metrics.natural_widths[col];
            if new_w > *widest {
                *widest = new_w;
                widths_changed = true;
            } else if old_w == *widest && new_w < old_w && old_w > 58.0 * self.font_scale {
                // 原最宽格缩短时只扫描本列缓存，保留其他同宽单元格的影响。
                let mut next = 58.0 * self.font_scale;
                for &line in &metrics.editable_lines {
                    let row = &self.layout.rows[self.layout.line_first_row[line]];
                    let Some(cached) = &row.table_row else {
                        return false;
                    };
                    if let Some(cell) = cached.cells.get(col) {
                        next = next.max(cell.single_line_w + metrics.pad_x * 2.0 + 4.0);
                    }
                    if next == *widest {
                        break;
                    }
                }
                widths_changed |= next != *widest;
                *widest = next;
            }
        }

        let mut old_widths = None;
        if widths_changed {
            let max_table_w = (self.layout.viewport_w - 56.0).max(self.layout.content_w);
            let fitted = fit_table_widths(metrics.natural_widths.clone(), self.layout.content_w, max_table_w, self.font_scale);
            if fitted != metrics.col_widths {
                old_widths = Some(std::mem::replace(&mut metrics.col_widths, fitted));
                metrics.origin_x = table_origin_x_for(metrics.col_widths.iter().sum(), self.layout.content_x, self.layout.content_w, self.layout.viewport_w);
                let offset = std::mem::take(&mut metrics.scroll_x);
                metrics.update_column_positions();
                metrics.scroll_to(offset, self.layout.viewport_w);
            }
        }

        let (first, last) = if old_widths.is_some() {
            (self.layout.line_first_row[table.header_line], self.layout.line_first_row[table.last_line])
        } else {
            (row_idx, row_idx)
        };
        self.layout.rows[row_idx].byte_range = 0..new_str.len();
        let mut dy = 0.0;
        for row in &mut self.layout.rows[first..=last] {
            row.y += dy;
            row.text_x = metrics.origin_x;
            let Some(cache) = &mut row.table_row else {
                // 分隔行只需更新位置，高度始终为零。
                continue;
            };
            let mut max_lines = 1;
            let mut reflow = false;
            for (col, cell) in cache.cells.iter_mut().enumerate() {
                let width = metrics.col_widths[col];
                let edited = row.line_idx == edit_line && cells[col].text != new_cells[col].text;
                let resized = old_widths.as_ref().is_some_and(|old| old[col] != width);
                if edited || resized {
                    reflow |= cell.rewrap(fonts, row.font, width, metrics.pad_x) || edited;
                }
                if let Some(lines) = &cell.wrapped_lines {
                    max_lines = max_lines.max(lines.len());
                }
            }
            if reflow {
                let old_height = row.height;
                (row.height, row.baseline, cache.line_h) = table_row_geometry(fonts, row.font, row.line_idx == table.header_line, self.font_scale, max_lines);
                dy += row.height - old_height;
            }
        }
        *cells = new_cells;
        self.layout.line_texts[edit_line] = new_str;
        if dy.abs() > 0.0001 {
            for row in &mut self.layout.rows[last + 1..] {
                row.y += dy;
            }
            metrics.bottom_y += dy;
            for m in &mut self.layout.table_metrics[table_id + 1..] {
                m.top_y += dy;
                m.bottom_y += dy;
            }
            let first_block = self.layout.code_blocks.partition_point(|block| block.open_line <= table.last_line);
            for block in &mut self.layout.code_blocks[first_block..] {
                block.top_y += dy;
                block.bottom_y += dy;
            }
            self.layout.total_height += dy;
        }

        self.layout.doc_version = self.buffer.version();
        self.bump_paint();
        true
    }

    /// Zero-allocation hot-path painter for a single GFM table row.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn paint_table_row(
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
        table_sel: Option<TableRangeSelection>,
        theme: Theme,
    ) {
        if *role == TableRowKind::Separator {
            return;
        }
        let Some(metrics) = self.table_metrics(table_id) else {
            return;
        };
        let Some(cache) = row.table_row.as_deref() else {
            return;
        };

        let tp = self.theme_spec.table;
        let table_x = clip.x + metrics.origin_x;
        let table_w = metrics.total_w;
        let row_rect = Rect::new(table_x, screen_y, table_w, row.height);

        let is_header = *role == TableRowKind::Header;
        let base_bg = if is_header {
            tp.header_bg
        } else if cache.body_index % 2 == 1 {
            tp.stripe_bg
        } else {
            theme.background
        };

        // Match rounded outer corners on the top and bottom rows so fills never poke past borders.
        let corners = match (is_header, is_last_row) {
            (true, true) => [TABLE_CORNER_RADIUS; 4],
            (true, false) => [TABLE_CORNER_RADIUS, TABLE_CORNER_RADIUS, 0.0, 0.0],
            (false, true) => [0.0, 0.0, TABLE_CORNER_RADIUS, TABLE_CORNER_RADIUS],
            (false, false) => [0.0; 4],
        };
        frame.rounded(row_rect, corners, base_bg);

        // Subtle row hover wash for effortless horizontal scanning on wide tables.
        let row_hovered = !is_header
            && self.hovered_table_row == Some((table_id, cache.editable_row_idx));
        if row_hovered {
            frame.rounded(row_rect, corners, tp.hover_bg);
        }

        // Crisp internal horizontal rules (outer rounded frame is painted once in `paint_table_overlays`).
        if is_header && !is_last_row {
            frame.rect(
                Rect::new(table_x + 1.0, screen_y + row.height - 1.0, (table_w - 2.0).max(0.0), 1.0),
                tp.header_border,
            );
        } else if !is_last_row {
            frame.rect(
                Rect::new(table_x + 1.0, screen_y + row.height - 1.0, (table_w - 2.0).max(0.0), 1.0),
                tp.grid,
            );
        }

        let cell_font = metrics.font_for_role(role);
        let pad_x = metrics.pad_x;
        let baseline_y = screen_y + row.baseline;
        let line_start_byte = self.buffer.line_content_byte_range(row.line_idx).start;
        let has_stream_sel = table_sel.is_none() && sel_range.start < sel_range.end;
        let row_is_focused = active_col.is_some()
            || table_sel.is_some_and(|s| {
                let (r0, r1) = s.row_bounds();
                s.table_id == table_id
                    && cache.editable_row_idx >= r0
                    && cache.editable_row_idx <= r1
            });
        let focus_alpha = if self.typography.focus_mode && !row_is_focused {
            0.38
        } else {
            1.0
        };

        let vline_top = screen_y + if is_header { 1.0 } else { 0.0 };
        let vline_h = (row.height
            - if is_header { 1.0 } else { 0.0 }
            - if is_last_row { 1.0 } else { 0.0 })
            .max(0.0);

        let first = metrics.col_at_x(0.0);
        for (col_idx, (&col_x_local, &col_w)) in
            metrics.col_xs.iter().zip(&metrics.col_widths).enumerate().skip(first)
        {
            if col_x_local >= clip.w { break; }
            let cell_x = clip.x + col_x_local;
            if col_idx > 0 {
                frame.rect(
                    Rect::new(cell_x, vline_top, 1.0, vline_h),
                    tp.grid.alpha(0.6),
                );
            }

            let is_rect_selected = table_sel
                .is_some_and(|s| s.table_id == table_id && s.contains(cache.editable_row_idx, col_idx));
            let is_active_cell = self.focused && active_col == Some(col_idx);
            let cell = cells.get(col_idx);
            let align = alignments.get(col_idx).copied().unwrap_or(TableAlign::Left);

            // Check whether a cross-cell / cross-block stream selection covers this cell.
            let is_stream_selected = has_stream_sel
                && !is_active_cell
                && cell.is_some_and(|c| {
                    let abs_s = line_start_byte + c.slot_range.start;
                    let abs_e = line_start_byte + c.slot_range.end;
                    sel_range.start < abs_e && sel_range.end > abs_s
                });

            let cell_corners = cell_corner_radii(
                is_header,
                is_last_row,
                col_idx == 0,
                col_idx + 1 == metrics.col_count(),
            );

            // Zero-overhead search highlight check (only runs when Find bar has active matches).
            if !self.search_matches.is_empty()
                && let Some(cell) = cell
                && cell.content_range.start < cell.content_range.end
            {
                let cell_abs_start = line_start_byte + cell.content_range.start;
                let cell_abs_end = line_start_byte + cell.content_range.end;
                let start_m = self
                    .search_matches
                    .partition_point(|m| m.end <= cell_abs_start);
                let mut has_match = false;
                let mut is_active_match = false;
                for (mi, m) in self.search_matches[start_m..].iter().enumerate() {
                    if m.start >= cell_abs_end {
                        break;
                    }
                    has_match = true;
                    if self.active_search_match == Some(start_m + mi) {
                        is_active_match = true;
                        break;
                    }
                }
                if has_match {
                    let hl = if is_active_match {
                        theme.warning.alpha(0.34)
                    } else {
                        theme.warning.alpha(0.16)
                    };
                    frame.rounded(
                        Rect::new(cell_x + 1.0, screen_y + 1.0, (col_w - 2.0).max(0.0), (row.height - 2.0).max(0.0)),
                        cell_corners,
                        hl,
                    );
                }
            }

            if is_rect_selected || is_stream_selected {
                frame.rounded(
                    Rect::new(cell_x, screen_y, col_w, row.height),
                    cell_corners,
                    theme.selection,
                );
            } else if is_active_cell {
                // Restrained, refined single-cell focus: whisper-soft wash + subtle 1px hairline.
                let focus_rect = Rect::new(
                    cell_x + 0.5,
                    screen_y + 0.5,
                    (col_w - 1.0).max(0.0),
                    (row.height - 1.0).max(0.0),
                );
                frame.rounded(focus_rect, cell_corners, theme.accent.alpha(0.04));
                frame.stroke_rounded(
                    focus_rect,
                    cell_corners,
                    StrokeStyle::new(1.0),
                    theme.accent.alpha(0.32),
                    clip,
                );
            }

            let inner_clip = Rect::new(
                cell_x + 4.0,
                screen_y + 1.0,
                (col_w - 8.0).max(0.0),
                (row.height - 2.0).max(0.0),
            )
            .intersect(clip);

            if is_active_cell {
                let end = line_text.len();
                let placeholder = TableCell { text: String::new(), content_range: end..end, slot_range: end..end };
                let cell = cell.unwrap_or(&placeholder);
                self.paint_active_table_cell(
                    frame,
                    inner_clip,
                    row,
                    cache,
                    metrics,
                    screen_y,
                    baseline_y,
                    cell_x,
                    col_w,
                    cell_font,
                    align,
                    line_text,
                    line_start_byte,
                    cell,
                    caret_col,
                    sel_range,
                    theme,
                );
            } else if let Some(cached) = cache.cells.get(col_idx) {
                let cell_color = if is_header {
                    self.theme_spec.heading.alpha(focus_alpha)
                } else {
                    theme.foreground.alpha(0.92 * focus_alpha)
                };
                if let Some(wrapped_lines) = &cached.wrapped_lines {
                    let fm = frame.metrics(cell_font);
                    let raw_h = (fm.ascent + fm.descent).max(cell_font.size);
                    let block_h = wrapped_lines.len() as f32 * cache.line_h;
                    let start_y = screen_y
                        + ((row.height - block_h) * 0.5).max(8.0 * metrics.font_scale)
                        + (cache.line_h - raw_h) * 0.5
                        + fm.ascent;
                    for (li, wl) in wrapped_lines.iter().enumerate() {
                        if wl.text.is_empty() {
                            continue;
                        }
                        let dx = aligned_cell_x(cell_x, col_w, wl.width, align, pad_x);
                        frame.text(
                            cell_font,
                            (dx, start_y + li as f32 * cache.line_h),
                            &wl.text,
                            cell_color,
                            inner_clip,
                        );
                    }
                } else {
                    let mut draw_x =
                        aligned_cell_x(cell_x, col_w, cached.single_line_w, align, pad_x);
                    for span in &cached.spans {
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
        }
    }

    /// Multi-line aware in-place cell editor (supports wrapped text, intra-cell selection,
    /// and macOS Chinese IME composition without single-line clipping jumps).
    #[allow(clippy::too_many_arguments)]
    fn paint_active_table_cell(
        &self,
        frame: &mut Frame<'_>,
        inner_clip: Rect,
        row: &VisualRow,
        cache: &TableRowRenderCache,
        metrics: &TableMetrics,
        screen_y: f32,
        baseline_y: f32,
        cell_x: f32,
        col_w: f32,
        cell_font: Font,
        align: TableAlign,
        line_text: &str,
        line_start_byte: usize,
        cell: &TableCell,
        caret_col: usize,
        sel_range: &Range<usize>,
        theme: Theme,
    ) {
        let raw_cell = if self.table_selection.is_some() { "" } else { &line_text[cell.content_range.clone()] };
        let local_caret = caret_col
            .saturating_sub(cell.content_range.start)
            .min(raw_cell.len());
        let pad_x = metrics.pad_x;
        let avail_w = (col_w - pad_x * 2.0).max(24.0);
        let fm = frame.metrics(cell_font);
        let raw_h = (fm.ascent + fm.descent).max(cell_font.size);
        let caret_h = raw_h.max(15.0);

        // Compose text with active IME preedit if present.
        let (composed_owned, pre_range_in_composed, display_caret) = if self.preedit.is_empty() {
            (None, None, local_caret)
        } else {
            let mut buf = String::with_capacity(raw_cell.len() + self.preedit.len());
            buf.push_str(&raw_cell[..local_caret]);
            let pre_start = buf.len();
            buf.push_str(&self.preedit);
            let pre_end = buf.len();
            buf.push_str(&raw_cell[local_caret..]);
            let pre_cursor_off = match &self.preedit_cursor {
                Some(r) => r.end.min(self.preedit.len()),
                None => self.preedit.len(),
            };
            (Some(buf), Some(pre_start..pre_end), local_caret + pre_cursor_off)
        };
        let display_text = composed_owned.as_deref().unwrap_or(raw_cell);

        let wrapped = wrap_text_ranges(display_text, avail_w, cell_font.size, |s| {
            frame.measure(cell_font, s)
        });
        let multi = wrapped.len() > 1;
        let block_h = wrapped.len() as f32 * cache.line_h;
        let caret_sub_idx = wrapped
            .iter()
            .enumerate()
            .find(|(idx, r)| {
                display_caret >= r.start
                    && (display_caret < r.end
                        || *idx + 1 == wrapped.len()
                        || display_caret == r.end)
            })
            .map(|(idx, _)| idx)
            .unwrap_or(0);
        let v_shift = active_cell_vertical_shift(
            row.height,
            block_h,
            cache.line_h,
            caret_sub_idx,
            metrics.font_scale,
        );
        let first_base_y = if multi {
            screen_y
                + ((row.height - block_h) * 0.5).max(8.0 * metrics.font_scale)
                + (cache.line_h - raw_h) * 0.5
                + fm.ascent
                - v_shift
        } else {
            baseline_y
        };

        let cell_abs_start = line_start_byte + cell.content_range.start;
        let cell_abs_end = line_start_byte + cell.content_range.end;
        let cell_sel = if self.preedit.is_empty()
            && sel_range.start < sel_range.end
            && sel_range.end > cell_abs_start
            && sel_range.start < cell_abs_end
        {
            let ls = sel_range.start.saturating_sub(cell_abs_start);
            let le = (sel_range.end - cell_abs_start).min(raw_cell.len());
            Some(ls..le)
        } else {
            None
        };

        let mut caret_drawn = false;
        for (li, seg_range) in wrapped.iter().enumerate() {
            let seg = &display_text[seg_range.clone()];
            let seg_w = frame.measure(cell_font, seg);
            let draw_x = aligned_cell_x(cell_x, col_w, seg_w, align, pad_x);
            let line_base_y = first_base_y + li as f32 * cache.line_h;
            let caret_y = line_base_y - fm.ascent;

            // Per-line selection highlight
            if let Some(csel) = &cell_sel
                && csel.end > seg_range.start
                && csel.start < seg_range.end
            {
                let ls = csel.start.saturating_sub(seg_range.start);
                let le = (csel.end - seg_range.start).min(seg.len());
                let mut spans = Vec::new();
                frame.selection_spans(cell_font, seg, TextDirection::Ltr, ls..le, |l, r| {
                    spans.push((l, r));
                });
                for (l, r) in spans {
                    frame.rounded(
                        Rect::new(draw_x + l, caret_y - 1.0, (r - l).max(4.0), caret_h + 2.0),
                        3.0,
                        theme.selection,
                    );
                }
            }

            if !seg.is_empty() {
                frame.text(
                    cell_font,
                    (draw_x, line_base_y),
                    seg,
                    theme.foreground,
                    inner_clip,
                );
            }

            // IME preedit underline on this wrapped segment
            if let Some(pr) = &pre_range_in_composed
                && pr.end > seg_range.start
                && pr.start < seg_range.end
            {
                let ps = pr.start.saturating_sub(seg_range.start);
                let pe = (pr.end - seg_range.start).min(seg.len());
                let ux0 = draw_x + frame.caret_x(cell_font, seg, TextDirection::Ltr, ps);
                let ux1 = draw_x + frame.caret_x(cell_font, seg, TextDirection::Ltr, pe);
                frame.rect(
                    Rect::new(ux0, line_base_y + 2.0, (ux1 - ux0).max(2.0), 1.5),
                    theme.accent,
                );
            }

            // Caret on this wrapped segment
            if !caret_drawn
                && display_caret >= seg_range.start
                && (display_caret < seg_range.end
                    || li + 1 == wrapped.len()
                    || display_caret == seg_range.end)
            {
                let local_c = display_caret.saturating_sub(seg_range.start).min(seg.len());
                let cx = draw_x + frame.caret_x(cell_font, seg, TextDirection::Ltr, local_c);
                frame.rounded(Rect::new(cx, caret_y, 1.8, caret_h), 0.9, theme.accent);
                caret_drawn = true;
            }
        }
    }

    /// Paints per-table overlays once per visible table:
    /// 1) Crisp 1px rounded outer card border
    /// 2) Unified outer selection border for `TableRangeSelection`
    /// 3) Subtle hover/active row & column selection handles
    pub(super) fn paint_table_overlays(
        &self,
        frame: &mut Frame<'_>,
        clip: Rect,
        visible_tables: &[usize],
        table_sel: Option<TableRangeSelection>,
        theme: Theme,
    ) {
        let tp = self.theme_spec.table;
        for &table_id in visible_tables {
            let Some(metrics) = self.table_metrics(table_id) else {
                continue;
            };
            let table_rect = Rect::new(
                clip.x + metrics.origin_x,
                clip.y + metrics.top_y - self.scroll_y,
                metrics.total_w,
                (metrics.bottom_y - metrics.top_y).max(0.0),
            );

            // 1. Crisp 1px rounded outer frame
            frame.stroke_rounded(
                table_rect,
                TABLE_CORNER_RADIUS,
                StrokeStyle::new(1.0),
                tp.border,
                clip,
            );

            if let Some(geom) = self.table_scrollbar_geom(metrics, clip.w, clip.h) {
                let active = self.is_hscroll_active(super::HScrollTarget::Table { table_id });
                let bar_h = if active { 4.5 } else { 3.0 };
                let bar_y = clip.y + geom.track_y - (bar_h - 3.0) * 0.5;
                let bar_r = bar_h * 0.5;
                frame.rounded(
                    Rect::new(clip.x + geom.track_x, bar_y, geom.track_w, bar_h),
                    bar_r,
                    tp.border.alpha(if active { 0.78 } else { 0.6 }),
                );
                frame.rounded(
                    Rect::new(clip.x + geom.thumb_x, bar_y, geom.thumb_w, bar_h),
                    bar_r,
                    theme.muted_foreground.alpha(if active { 0.90 } else { 0.65 }),
                );
            }

            // 1b. Preview affected column(s) when hovering column-scoped toolbar actions (L/C/R or -列).
            if let Some(action) = self.hovered_table_action
                && matches!(action, TableAction::Align(_) | TableAction::DeleteCol)
                && let Some((target_tid, col_idx, _)) = self.toolbar_target()
                && target_tid == table_id
            {
                let (c0, c1) = if let Some(sel) = table_sel
                    && sel.table_id == table_id
                {
                    sel.col_bounds()
                } else {
                    (col_idx, col_idx)
                };
                if let (Some(&x0), Some(&x1), Some(&w1)) = (
                    metrics.col_xs.get(c0),
                    metrics.col_xs.get(c1),
                    metrics.col_widths.get(c1),
                ) {
                    let col_rect = Rect::new(
                        clip.x + x0,
                        table_rect.y,
                        (x1 + w1) - x0,
                        table_rect.h,
                    );
                    let corners = cell_corner_radii(
                        true,
                        true,
                        c0 == 0,
                        c1 + 1 >= metrics.col_count(),
                    );
                    let tint = if matches!(action, TableAction::DeleteCol) {
                        theme.danger
                    } else {
                        theme.accent
                    };
                    frame.rounded(col_rect, corners, tint.alpha(0.08));
                    frame.stroke_rounded(
                        col_rect,
                        corners,
                        StrokeStyle::new(1.25),
                        tint.alpha(0.45),
                        clip,
                    );
                }
            }

            // 2. Unified rectangular range selection outer border
            if let Some(sel) = table_sel
                && sel.table_id == table_id
                && let Some(sel_rect) = self.table_range_screen_rect(metrics, sel, clip)
            {
                let (r0, r1) = sel.row_bounds();
                let (c0, c1) = sel.col_bounds();
                let corners = cell_corner_radii(
                    r0 == 0,
                    r1 + 1 >= metrics.row_count(),
                    c0 == 0,
                    c1 + 1 >= metrics.col_count(),
                );
                frame.stroke_rounded(
                    sel_rect,
                    corners,
                    StrokeStyle::new(1.5),
                    theme.accent.alpha(0.55),
                    clip,
                );
            }

            // 3. Row & column selection handles appear only when directly hovering their edge strips.
            if let Some(TableHandle::Row { table_id: ht, editable_row: hr }) = self.hovered_table_handle
                && ht == table_id
                && let Some(&line_idx) = metrics.editable_lines.get(hr)
                && let Some(&ridx) = self.layout.line_first_row.get(line_idx)
                && let Some(row) = self.layout.rows.get(ridx)
            {
                let pill_h = (row.height * 0.44).clamp(12.0, 18.0);
                let pill_w = 4.0;
                let px = clip.x + metrics.origin_x - 8.0 - pill_w * 0.5;
                let py = clip.y + row.y - self.scroll_y + (row.height - pill_h) * 0.5;
                frame.rounded(
                    Rect::new(px, py, pill_w, pill_h),
                    pill_w * 0.5,
                    theme.accent.alpha(0.85),
                );
            }

            if let Some(TableHandle::Col { table_id: ht, col }) = self.hovered_table_handle
                && ht == table_id
                && let (Some(&cx), Some(&cw)) = (metrics.col_xs.get(col), metrics.col_widths.get(col))
            {
                let pill_w = (cw * 0.28).clamp(16.0, 32.0);
                let pill_h = 4.0;
                let px = clip.x + cx + (cw - pill_w) * 0.5;
                let py = clip.y + metrics.top_y - self.scroll_y - 7.0;
                frame.rounded(
                    Rect::new(px, py, pill_w, pill_h),
                    2.0,
                    theme.accent.alpha(0.85),
                );
            }
        }
    }

    fn table_range_screen_rect(
        &self,
        metrics: &TableMetrics,
        sel: TableRangeSelection,
        clip: Rect,
    ) -> Option<Rect> {
        let (r0, r1) = sel.row_bounds();
        let (c0, c1) = sel.col_bounds();
        let top_line = *metrics.editable_lines.get(r0)?;
        let bot_line = *metrics.editable_lines.get(r1)?;
        let top_row = self.layout.rows.get(*self.layout.line_first_row.get(top_line)?)?;
        let bot_row = self.layout.rows.get(*self.layout.line_first_row.get(bot_line)?)?;
        let left_x = *metrics.col_xs.get(c0)?;
        let right_x = *metrics.col_xs.get(c1)? + *metrics.col_widths.get(c1)?;
        Some(Rect::new(
            clip.x + left_x,
            clip.y + top_row.y - self.scroll_y,
            right_x - left_x,
            (bot_row.y + bot_row.height) - top_row.y,
        ))
    }

    /// Resolves which table should currently display the floating mini toolbar.
    pub(super) fn toolbar_target(&self) -> Option<(usize, usize, Option<usize>)> {
        if self.mode != EditorMode::LivePreview || !self.focused {
            return None;
        }
        if let Some(sel) = self.valid_table_selection() {
            let (r0, _) = sel.row_bounds();
            let (c0, _) = sel.col_bounds();
            return Some((sel.table_id, c0, Some(r0)));
        }
        let cell = self.active_table_cell()?;
        let metrics = self.table_metrics(cell.table_id)?;
        let er = metrics.editable_row_of_line(cell.line_idx);
        Some((cell.table_id, cell.col_idx, er))
    }

    pub(super) fn paint_table_toolbar(
        &self,
        frame: &mut Frame<'_>,
        clip: Rect,
        theme: Theme,
    ) {
        let Some(buttons) = self.compute_table_toolbar_buttons() else {
            return;
        };
        let left = buttons[0].rect.x - 4.0;
        let right = buttons[buttons.len() - 1].rect.x + buttons[buttons.len() - 1].rect.w + 4.0;
        let top = buttons[0].rect.y - 2.0;
        if top < 2.0 || top > clip.h - 10.0 {
            return;
        }
        let bar_rect = Rect::new(
            clip.x + left,
            clip.y + top,
            right - left,
            TABLE_TOOLBAR_H + 4.0,
        );

        frame.rounded(bar_rect, 6.0, theme.surface);
        frame.stroke_rounded(
            bar_rect,
            6.0,
            StrokeStyle::new(1.0),
            theme.border.alpha(0.9),
            clip,
        );

        let font = Font::ui(11.0);
        let fm = frame.metrics(font);
        let raw_h = fm.ascent + fm.descent;

        let mut hovered_tip: Option<(Rect, &'static str)> = None;
        for btn in buttons {
            let r = Rect::new(
                clip.x + btn.rect.x,
                clip.y + btn.rect.y,
                btn.rect.w,
                btn.rect.h,
            );
            let hovered = self.hovered_table_action == Some(btn.action);
            if hovered && btn.enabled {
                hovered_tip = Some((r, table_action_tooltip(btn.action, self.locale)));
            }
            if btn.active {
                frame.rounded(r, 4.0, theme.accent.alpha(0.18));
            } else if hovered && btn.enabled {
                frame.rounded(r, 4.0, theme.muted);
            }
            let color = if !btn.enabled {
                theme.muted_foreground.alpha(0.35)
            } else if btn.active {
                self.theme_spec.link
            } else {
                theme.foreground.alpha(0.88)
            };
            let w = frame.measure(font, btn.label);
            let tx = r.x + (r.w - w) * 0.5;
            let ty = r.y + (r.h - raw_h) * 0.5 + fm.ascent;
            frame.text(font, (tx, ty), btn.label, color, clip);
        }

        if let Some((btn_rect, tip)) = hovered_tip {
            let tip_font = Font::ui(11.0);
            let tm = frame.metrics(tip_font);
            let tip_text_w = frame.measure(tip_font, tip);
            let tip_w = tip_text_w + 14.0;
            let tip_h = (tm.ascent + tm.descent + 8.0).max(22.0);
            let tip_x = (btn_rect.x + (btn_rect.w - tip_w) * 0.5)
                .clamp(clip.x + 8.0, (clip.x + clip.w - tip_w - 8.0).max(clip.x + 8.0));
            let above_y = bar_rect.y - tip_h - 4.0;
            let tip_y = if above_y >= clip.y + 2.0 {
                above_y
            } else {
                bar_rect.y + bar_rect.h + 4.0
            };
            let tip_rect = Rect::new(tip_x, tip_y, tip_w, tip_h);
            frame.rounded(tip_rect, 5.0, theme.surface);
            frame.stroke_rounded(
                tip_rect,
                5.0,
                StrokeStyle::new(1.0),
                theme.border.alpha(0.9),
                clip,
            );
            let text_y = tip_y + (tip_h - tm.ascent - tm.descent) * 0.5 + tm.ascent;
            frame.text(tip_font, (tip_x + 7.0, text_y), tip, theme.foreground, clip);
        }
    }

    /// Computes toolbar button rects directly on the stack (zero heap allocation per frame).
    pub(super) fn compute_table_toolbar_buttons(&self) -> Option<[TableToolbarButton; 9]> {
        let (table_id, col_idx, active_er) = self.toolbar_target()?;
        let table = self.layout.tables.get(table_id)?;
        let metrics = self.table_metrics(table_id)?;
        let bar_y = metrics.top_y - self.scroll_y - TABLE_TOOLBAR_H - 5.0;
        if bar_y < 2.0 {
            return None;
        }
        let current_align = table
            .alignments
            .get(col_idx)
            .copied()
            .unwrap_or(TableAlign::Left);

        let can_del_row = if let Some(sel) = self.valid_table_selection()
            && sel.table_id == table_id
        {
            let (_, r1) = sel.row_bounds();
            r1 >= 1
        } else {
            active_er.is_some_and(|r| r >= 1)
        };
        let can_del_col = table.col_count > 1;

        let s = self.locale.strings();
        let specs: [(&'static str, f32, TableAction, bool, bool); 9] = [
            ("L", 20.0, TableAction::Align(TableAlign::Left), current_align == TableAlign::Left, true),
            ("C", 20.0, TableAction::Align(TableAlign::Center), current_align == TableAlign::Center, true),
            ("R", 20.0, TableAction::Align(TableAlign::Right), current_align == TableAlign::Right, true),
            (s.tbl_add_row, 38.0, TableAction::AddRow, false, true),
            (s.tbl_del_row, 36.0, TableAction::DeleteRow, false, can_del_row),
            (s.tbl_add_col, 38.0, TableAction::AddCol, false, true),
            (s.tbl_del_col, 36.0, TableAction::DeleteCol, false, can_del_col),
            (s.copy_btn, 36.0, TableAction::CopyTsv, false, true),
            (s.tbl_copy_md, 28.0, TableAction::CopyMarkdown, false, true),
        ];

        let total_w: f32 =
            specs.iter().map(|s| s.1).sum::<f32>() + (specs.len() as f32 - 1.0) * 2.5 + 8.0;
        let mut x = (metrics.origin_x + metrics.total_w - total_w - 2.0)
            .max(metrics.origin_x).clamp(8.0, (self.viewport_size.0 - total_w - 8.0).max(8.0));
        let out = std::array::from_fn(|idx| {
            let (label, w, action, active, enabled) = specs[idx];
            if idx == 3 || idx == 7 {
                x += 4.0;
            }
            let btn = TableToolbarButton {
                rect: Rect::new(x, bar_y, w, TABLE_TOOLBAR_H),
                label,
                action,
                active,
                enabled,
            };
            x += w + 2.5;
            btn
        });
        Some(out)
    }

    fn point_in_table_toolbar_bar(&self, lx: f32, ly: f32) -> bool {
        let Some(buttons) = self.compute_table_toolbar_buttons() else {
            return false;
        };
        let left = buttons[0].rect.x - 4.0;
        let right = buttons[buttons.len() - 1].rect.x + buttons[buttons.len() - 1].rect.w + 4.0;
        let top = buttons[0].rect.y - 2.0;
        Rect::new(left, top, right - left, TABLE_TOOLBAR_H + 4.0).contains(lx, ly)
    }

    pub(super) fn table_toolbar_action_at_pointer(
        &self,
        ui: &Ui<'_>,
        response: &Response,
    ) -> Option<TableAction> {
        if self.mode != EditorMode::LivePreview || !self.focused {
            return None;
        }
        let (px, py) = ui.pointer()?;
        let rect = response.rect();
        let lx = px - rect.x;
        let ly = py - rect.y;
        let buttons = self.compute_table_toolbar_buttons()?;
        for btn in buttons {
            if btn.enabled && btn.rect.contains(lx, ly) {
                return Some(btn.action);
            }
        }
        None
    }

    pub(super) fn execute_table_action(&mut self, action: TableAction) {
        let Some((table_id, col_idx, active_er)) = self.toolbar_target() else {
            return;
        };
        let Some(table) = self.layout.tables.get(table_id).cloned() else {
            return;
        };
        let Some(metrics) = self.table_metrics(table_id).cloned() else {
            return;
        };
        let range_sel = self
            .valid_table_selection()
            .filter(|s| s.table_id == table_id);

        match action {
            TableAction::Align(align) => {
                if let Some(sel) = range_sel {
                    let (c0, c1) = sel.col_bounds();
                    self.buffer.table_set_columns_align(
                        table.separator_line,
                        c0,
                        c1.min(table.col_count.saturating_sub(1)),
                        align,
                    );
                } else {
                    self.buffer
                        .table_set_column_align(table.separator_line, col_idx, align);
                }
            }
            TableAction::AddRow => {
                let target_er = range_sel
                    .map(|s| s.row_bounds().1)
                    .or(active_er)
                    .unwrap_or(0);
                let target_after = if target_er == 0 {
                    table.separator_line
                } else {
                    metrics
                        .editable_lines
                        .get(target_er)
                        .copied()
                        .unwrap_or(table.last_line)
                };
                self.table_selection = None;
                self.buffer
                    .table_insert_row_after(target_after, table.col_count);
            }
            TableAction::DeleteRow => {
                if let Some(sel) = range_sel {
                    let (r0, r1) = sel.row_bounds();
                    let body_lines: Vec<usize> = (r0.max(1)..=r1.min(metrics.row_count().saturating_sub(1)))
                        .map(|er| metrics.editable_lines[er])
                        .collect();
                    if !body_lines.is_empty() {
                        let fallback = if r0 > 1 {
                            metrics.editable_lines[r0 - 1]
                        } else {
                            table.header_line
                        };
                        self.table_selection = None;
                        self.buffer.table_delete_body_rows(&body_lines, fallback);
                    }
                } else if let Some(er) = active_er
                    && er >= 1
                    && let Some(&line_idx) = metrics.editable_lines.get(er)
                {
                    let fallback = if er > 1 {
                        metrics.editable_lines[er - 1]
                    } else {
                        table.header_line
                    };
                    self.buffer.table_delete_body_row(line_idx, fallback);
                }
            }
            TableAction::AddCol => {
                self.table_selection = None;
                self.buffer
                    .table_add_column(table.header_line, table.separator_line, table.last_line);
            }
            TableAction::DeleteCol => {
                if table.col_count > 1 {
                    self.table_selection = None;
                    if let Some(sel) = range_sel {
                        let (c0, c1) = sel.col_bounds();
                        self.buffer.table_delete_columns(
                            table.header_line,
                            table.last_line,
                            c0,
                            c1,
                        );
                    } else {
                        self.buffer.table_delete_column(
                            table.header_line,
                            table.last_line,
                            col_idx,
                        );
                    }
                }
            }
            TableAction::CopyTsv => {
                let sel = range_sel.unwrap_or(TableRangeSelection {
                    table_id,
                    anchor_row: 0,
                    anchor_col: 0,
                    focus_row: metrics.row_count().saturating_sub(1),
                    focus_col: metrics.col_count().saturating_sub(1),
                });
                let tsv = self.serialize_table_range_tsv(sel);
                self.pending_copy_text = Some(tsv);
                self.set_notice(self.locale.strings().notice_copied_table, crate::ui::NoticeKind::Success);
            }
            TableAction::CopyMarkdown => {
                let sel = range_sel.unwrap_or(TableRangeSelection {
                    table_id,
                    anchor_row: 0,
                    anchor_col: 0,
                    focus_row: metrics.row_count().saturating_sub(1),
                    focus_col: metrics.col_count().saturating_sub(1),
                });
                let md = self.serialize_table_range_markdown(sel);
                self.pending_copy_text = Some(md);
                self.set_notice(self.locale.strings().notice_copied_table_md, crate::ui::NoticeKind::Success);
            }
        }
        self.need_scroll_to_caret = true;
        self.bump_paint();
    }
}

fn table_action_tooltip(action: TableAction, locale: crate::i18n::Locale) -> &'static str {
    let zh = locale == crate::i18n::Locale::ZhCn;
    match action {
        TableAction::Align(TableAlign::Left) => {
            if zh { "整列左对齐（Markdown 按列对齐）" } else { "Align column left (Markdown)" }
        }
        TableAction::Align(TableAlign::Center) => {
            if zh { "整列居中（Markdown 按列对齐）" } else { "Center column (Markdown)" }
        }
        TableAction::Align(TableAlign::Right) => {
            if zh { "整列右对齐（Markdown 按列对齐）" } else { "Align column right (Markdown)" }
        }
        TableAction::AddRow => if zh { "在下方插入一行" } else { "Insert row below" },
        TableAction::DeleteRow => if zh { "删除所选正文行" } else { "Delete selected body row(s)" },
        TableAction::AddCol => if zh { "在表格末尾添加一列" } else { "Append column" },
        TableAction::DeleteCol => if zh { "删除所选列" } else { "Delete selected column(s)" },
        TableAction::CopyTsv => if zh { "复制表格内容（TSV）" } else { "Copy table as TSV" },
        TableAction::CopyMarkdown => if zh { "复制为 Markdown 源码" } else { "Copy as Markdown" },
    }
}

/// Keeps the active caret line inside the cell's visible height without causing row-height
/// jumps when raw Markdown syntax (e.g., long `[label](url)`) wraps taller than rendered text.
fn active_cell_vertical_shift(
    row_h: f32,
    block_h: f32,
    line_h: f32,
    caret_sub_idx: usize,
    font_scale: f32,
) -> f32 {
    let pad = 8.0 * font_scale;
    let avail_h = (row_h - pad).max(line_h);
    if block_h <= avail_h {
        return 0.0;
    }
    let max_shift = (block_h - avail_h).max(0.0);
    let caret_bottom = (caret_sub_idx + 1) as f32 * line_h;
    (caret_bottom - avail_h).clamp(0.0, max_shift)
}

fn cell_corner_radii(
    is_top: bool,
    is_bottom: bool,
    is_left: bool,
    is_right: bool,
) -> [f32; 4] {
    let r = TABLE_CORNER_RADIUS;
    [
        if is_top && is_left { r } else { 0.0 },
        if is_top && is_right { r } else { 0.0 },
        if is_bottom && is_right { r } else { 0.0 },
        if is_bottom && is_left { r } else { 0.0 },
    ]
}

pub(super) struct TableWidths {
    natural: Vec<f32>,
    pub(super) fitted: Vec<f32>,
}

impl CachedTableCell {
    // 保存单元格的行内格式和单行宽度，调整列宽时无需重新解析。
    fn measure(fonts: &FontSystem, font: Font, text: &str) -> Self {
        let spans = parse_inline_spans(text);
        let single_line_w = measure_spans_with_fonts(fonts, font, &spans);
        Self { spans, single_line_w, wrapped_lines: None }
    }

    // 更新折行缓存，返回列宽变化是否可能影响行高。
    fn rewrap(&mut self, fonts: &FontSystem, font: Font, width: f32, pad_x: f32) -> bool {
        let avail_w = (width - pad_x * 2.0).max(24.0);
        if self.single_line_w <= avail_w + 1.0 {
            return self.wrapped_lines.take().is_some();
        }
        let plain: String = self.spans.iter().map(|s| s.text.as_str()).collect();
        let ranges = wrap_line(fonts, font, &plain, 0, avail_w);
        if ranges.len() > 1 {
            let lines = ranges.into_iter().map(|range| {
                let text = plain[range].trim().to_owned();
                let width = fonts.measure(font, &text);
                WrappedCellLine { text, width }
            }).collect();
            self.wrapped_lines = Some(lines);
        } else {
            self.wrapped_lines = None;
        }
        true
    }
}

// 根据可用宽度平衡各列，保证完整排版与局部更新分配相同。
fn fit_table_widths(mut widths: Vec<f32>, content_w: f32, max_table_w: f32, font_scale: f32) -> Vec<f32> {
    let min_target = content_w.max(200.0);
    let max_target = max_table_w.max(min_target);
    let sum: f32 = widths.iter().sum();
    if sum <= 0.0 {
        return widths;
    }

    if sum <= min_target {
        let extra_per_col = (min_target - sum) / widths.len() as f32;
        for w in &mut widths {
            *w += extra_per_col;
        }
    } else if sum > max_target {
        let floor_cap = (116.0 * font_scale).min(150.0);
        let floor_min = 44.0 * font_scale;
        let floors: Vec<f32> = widths.iter().map(|&w| w.clamp(floor_min, floor_cap)).collect();
        let floor_sum: f32 = floors.iter().sum();
        if floor_sum >= max_target {
            let scale = max_target / sum;
            for w in &mut widths {
                *w = (*w * scale).clamp(floor_min, max_target.max(floor_min));
            }
        } else {
            let surplus_avail = max_target - floor_sum;
            let surplus_total: f32 = widths
                .iter()
                .zip(&floors)
                .map(|(&w, &f)| (w - f).max(0.0))
                .sum();
            if surplus_total > 0.0 {
                for (w, &f) in widths.iter_mut().zip(&floors) {
                    let extra = (*w - f).max(0.0) / surplus_total * surplus_avail;
                    *w = f + extra;
                }
            }
        }
    }

    widths
}

// 根据折行数量计算表格行高、基线位置和行距。
fn table_row_geometry(fonts: &FontSystem, font: Font, is_header: bool, z: f32, max_lines: usize) -> (f32, f32, f32) {
    let fm = fonts.metrics(font);
    let raw_h = (fm.ascent + fm.descent).max(font.size);
    let line_h = (raw_h * 1.38).ceil();
    let min_h = if is_header {
        (37.0 * z).round()
    } else {
        (35.0 * z).round()
    };
    let pad_v = (16.0 * z).round();
    let row_h = if max_lines > 1 {
        (max_lines as f32 * line_h + pad_v).max(min_h)
    } else {
        min_h
    };
    let baseline = if max_lines > 1 {
        (pad_v * 0.5 + (line_h - raw_h) * 0.5 + fm.ascent).round()
    } else {
        ((row_h - raw_h) * 0.5 + fm.ascent).round()
    };

    (row_h, baseline, line_h)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::Locale;

    #[test]
    fn tsv_and_markdown_serialization_produce_clean_output() {
        let fonts = FontSystem::new(&cpui::FontSet::default()).expect("default font set");
        let doc = "| 名称 | 状态 | 备注 |\n| :--- | :---: | ---: |\n| **任务A** | `done` | x\\|y |\n| 任务B | [link](https://example.com) | 100 |";
        let mut editor = EditorView::new(doc, Locale::ZhCn);
        editor.ensure_layout(&fonts, 2.0);

        // Multi-row body selection -> pure data TSV (no `|`, no separator, inline markers stripped).
        let body_sel = TableRangeSelection {
            table_id: 0,
            anchor_row: 1,
            anchor_col: 0,
            focus_row: 2,
            focus_col: 2,
        };
        assert_eq!(
            editor.serialize_table_range_tsv(body_sel),
            "任务A\tdone\tx|y\n任务B\tlink\t100"
        );

        // Partial column range including header -> TSV
        let sub_sel = TableRangeSelection {
            table_id: 0,
            anchor_row: 0,
            anchor_col: 0,
            focus_row: 2,
            focus_col: 1,
        };
        assert_eq!(
            editor.serialize_table_range_tsv(sub_sel),
            "名称\t状态\n任务A\tdone\n任务B\tlink"
        );

        // Markdown serialization preserves raw inline syntax, escaped pipes, and alignments!
        assert_eq!(
            editor.serialize_table_range_markdown(TableRangeSelection {
                table_id: 0,
                anchor_row: 0,
                anchor_col: 0,
                focus_row: 1,
                focus_col: 2,
            }),
            "| 名称 | 状态 | 备注 |\n| :--- | :---: | ---: |\n| **任务A** | `done` | x\\|y |"
        );
    }

    #[test]
    fn parse_tsv_grid_handles_crlf_trailing_newline_and_single_cell() {
        assert!(parse_tsv_grid("plain cell text").is_none());
        assert!(parse_tsv_grid("single\n").is_none());
        assert_eq!(
            parse_tsv_grid("a\tb\r\nc\td\r\n"),
            Some(vec![
                vec!["a".to_owned(), "b".to_owned()],
                vec!["c".to_owned(), "d".to_owned()],
            ])
        );
        assert_eq!(
            parse_tsv_grid("col1\tcol2\tcol3"),
            Some(vec![vec![
                "col1".to_owned(),
                "col2".to_owned(),
                "col3".to_owned()
            ]])
        );
    }

    #[test]
    fn wide_table_keyboard_scroll_hit_test_and_ime_share_columns() {
        struct App(EditorView);
        impl cpui::App for App {
            fn ui(&mut self, ui: &mut Ui<'_>) { self.0.show(ui); }
            fn paint(&mut self, _: u32, frame: &mut Frame<'_>, rect: Rect) { self.0.paint(frame, rect); }
        }
        let doc = format!("{}|\n{}|\n|a|b|", "|列".repeat(12), "|---".repeat(12));
        let mut app = App(EditorView::new(&doc, Locale::ZhCn));
        let mut ctx = cpui::Context::new(Theme::light());
        let mut screen = cpui::Offscreen::new(380.0, 460.0, 1.0).unwrap();
        app.0.request_focus();
        for _ in 0..3 { ctx.frame(&mut screen, &mut app); }
        app.0.move_caret_into_cell(2, 1, false);
        for col in 2..12 {
            ctx.input.push_key(cpui::Key::Tab);
            ctx.frame(&mut screen, &mut app);
            assert_eq!(app.0.active_table_cell().unwrap().col_idx, col);
            let caret = app.0.ime_caret_cache.as_ref().unwrap().1.unwrap();
            let metrics = &app.0.layout.table_metrics[0];
            let x = metrics.col_xs[col];
            assert!(caret.x >= x && caret.x < x + metrics.col_widths[col]);
        }
        let m = &app.0.layout.table_metrics[0];
        assert!(m.scroll_x > 0.0);
        let y = m.bottom_y - 12.0;
        let x = m.col_xs[11] + m.col_widths[11] / 2.0;
        assert!(x < 380.0);
        assert_eq!(app.0.table_cell_at_point(x, y).unwrap().col, 11);
        assert!(app.0.compute_table_toolbar_buttons().unwrap().iter().all(|b| b.rect.x > 0.0 && b.rect.x + b.rect.w < 380.0));
        ctx.input.preedit = "pin".into();
        ctx.frame(&mut screen, &mut app);
        let rect = app.0.ime_caret_cache.as_ref().unwrap().1.unwrap();
        assert!(rect.x >= 0.0 && rect.x < 380.0);
        assert_eq!(app.0.buffer.text(), doc);
        ctx.input.preedit.clear();
        ctx.input.text.push('文');
        ctx.frame(&mut screen, &mut app);
        let cells = split_table_cells_with_ranges(&app.0.buffer.line_text(2));
        assert_eq!(cells.len(), 12);
        assert_eq!(cells[11].text, "文");
        assert!(app.0.buffer.undo());
        assert_eq!(app.0.buffer.text(), doc);
        ctx.frame(&mut screen, &mut app);
        ctx.input.pointer = Some((100.0, y));
        ctx.input.scroll_x = -1000.0;
        ctx.frame(&mut screen, &mut app);
        assert_eq!(app.0.layout.table_metrics[0].scroll_x, 0.0);
    }

    #[test]
    fn shift_click_virtual_cell_preserves_external_anchor() {
        struct App(EditorView);
        impl cpui::App for App {
            fn ui(&mut self, ui: &mut Ui<'_>) { self.0.show(ui); }
            fn paint(&mut self, _: u32, frame: &mut Frame<'_>, rect: Rect) { self.0.paint(frame, rect); }
        }
        let doc = "before\n\n|1|2|3|4|\n|---|---|---|---|\n|a|b|";
        let mut app = App(EditorView::new(doc, Locale::En));
        let mut ctx = cpui::Context::new(Theme::light());
        let mut screen = cpui::Offscreen::new(760., 480., 1.).unwrap();
        app.0.request_focus();
        for _ in 0..3 { ctx.frame(&mut screen, &mut app); }
        let m = &app.0.layout.table_metrics[0];
        let x = m.col_xs[3] + m.col_widths[3] / 2.;
        let y = m.bottom_y - 12.;
        assert_eq!(app.0.table_cell_at_point(x, y).unwrap().col, 3);
        ctx.input.pointer = Some((x, y));
        ctx.input.shift = true;
        ctx.input.pressed = true;
        ctx.input.down = true;
        ctx.frame(&mut screen, &mut app);
        ctx.input.down = false;
        ctx.input.released = true;
        ctx.frame(&mut screen, &mut app);
        assert_eq!(app.0.buffer.selection_range(), 0..doc.len());
        assert!(app.0.virtual_cell.is_none() && app.0.table_selection.is_none());
    }

    #[test]
    fn formatting_materializes_the_selected_virtual_column_once() {
        let fonts = FontSystem::new(&cpui::FontSet::default()).unwrap();
        let doc = "|1|2|3|4|\n|-|-|-|-|\n|a|b|";
        for (marker, expected) in [("**", "**文**"), ("*", "*文*"), ("", "[文](https://)")] {
            let mut ed = EditorView::new(doc, Locale::En);
            ed.ensure_layout(&fonts, 2.);
            ed.move_caret_into_cell(2, 3, false);
            if marker.is_empty() { ed.insert_link(); } else { ed.toggle_inline_wrap(marker); }
            ed.ensure_layout(&fonts, 2.);
            assert_eq!(ed.active_table_cell().unwrap().col_idx, 3);
            assert!(ed.buffer.undo());
            assert_eq!(ed.buffer.text(), doc);
            assert!(ed.buffer.redo());
            ed.buffer.insert_text("文");
            let cells = split_table_cells_with_ranges(&ed.buffer.line_text(2));
            assert_eq!(cells.len(), 4);
            assert!(cells[2].text.is_empty());
            assert_eq!(cells[3].text, expected);
        }
    }

    #[test]
    fn sparse_table_storage_tracks_real_cells() {
        let fonts = FontSystem::new(&cpui::FontSet::default()).unwrap();
        let doc = format!("{}|\n{}|\n{}", "|X".repeat(200), "|---".repeat(200), "|a|b|\n".repeat(2000));
        let mut ed = EditorView::new(&doc, Locale::En);
        ed.ensure_layout(&fonts, 2.0);
        let mut parsed = 0;
        for kind in &ed.layout.line_kinds {
            if let LineKind::TableRow { cells, alignments, .. } = kind {
                assert!(std::sync::Arc::ptr_eq(alignments, &ed.layout.tables[0].alignments));
                parsed += cells.len();
            }
        }
        let rendered: usize = ed.layout.rows.iter().filter_map(|r| r.table_row.as_ref()).map(|r| r.cells.len()).sum();
        assert_eq!((parsed, rendered), (4400, 4200));
    }

    #[test]
    fn progressive_select_all_cycles_cell_row_table_document() {
        let fonts = FontSystem::new(&cpui::FontSet::default()).expect("default font set");
        let doc = "Intro\n\n| A | B |\n| --- | --- |\n| alpha | beta |\n| gamma | delta |\n\nOutro";
        let mut editor = EditorView::new(doc, Locale::En);
        editor.ensure_layout(&fonts, 2.0);

        let pos = doc.find("alpha").unwrap() + 2;
        editor.buffer.set_caret(pos, false);

        // 1st Cmd+A: selects cell content `"alpha"`
        assert!(editor.handle_table_select_all());
        assert!(editor.table_selection.is_none());
        assert_eq!(editor.buffer.selected_text(), "alpha");

        // 2nd Cmd+A: selects entire editable row 1 (cols 0..=1)
        assert!(editor.handle_table_select_all());
        assert_eq!(
            editor.table_selection,
            Some(TableRangeSelection {
                table_id: 0,
                anchor_row: 1,
                anchor_col: 0,
                focus_row: 1,
                focus_col: 1,
            })
        );

        // 3rd Cmd+A: selects entire table (rows 0..=2, cols 0..=1)
        assert!(editor.handle_table_select_all());
        assert_eq!(
            editor.table_selection,
            Some(TableRangeSelection {
                table_id: 0,
                anchor_row: 0,
                anchor_col: 0,
                focus_row: 2,
                focus_col: 1,
            })
        );

        // 4th Cmd+A: selects full document
        assert!(editor.handle_table_select_all());
        assert!(editor.table_selection.is_none());
        assert_eq!(editor.buffer.selected_text(), doc);
    }

    #[test]
    fn incremental_table_layout_matches_full_layout_for_both_fast_and_resize_paths() {
        let fonts = FontSystem::new(&cpui::FontSet::default()).expect("default font set");
        let doc = "# Title\n\n| Col1 | Col2 | Col3 |\n| --- | --- | --- |\n| 1 | short | ok |\n| 2 | mid | ok |\n\nAfter paragraph.\n\n| X | Y |\n| --- | --- |\n| p | q |";
        let mut inc = EditorView::new(doc, Locale::En);
        inc.ensure_layout(&fonts, 2.0);

        let assert_matches_fresh = |ed: &EditorView| {
            let mut fresh = EditorView::new(&ed.buffer.text(), Locale::En);
            fresh.ensure_layout(&fonts, 2.0);
            assert_eq!(ed.layout.line_kinds, fresh.layout.line_kinds);
            assert_eq!(ed.layout.rows.len(), fresh.layout.rows.len());
            assert_eq!(ed.layout.table_metrics.len(), fresh.layout.table_metrics.len());
            assert!((ed.layout.total_height - fresh.layout.total_height).abs() < 0.05);
            for (a, b) in ed.layout.rows.iter().zip(&fresh.layout.rows) {
                assert_eq!(a.line_idx, b.line_idx);
                assert!((a.y - b.y).abs() < 0.05);
                assert!((a.height - b.height).abs() < 0.05);
            }
            for (a, b) in ed.layout.table_metrics.iter().zip(&fresh.layout.table_metrics) {
                assert!((a.top_y - b.top_y).abs() < 0.05);
                assert!((a.bottom_y - b.bottom_y).abs() < 0.05);
                assert!((a.origin_x - b.origin_x).abs() < 0.05);
                assert_eq!(a.col_widths.len(), b.col_widths.len());
                for (wa, wb) in a.col_widths.iter().zip(&b.col_widths) {
                    assert!((wa - wb).abs() < 0.05);
                }
            }
        };

        // 1. O(1) fast path: tiny edit inside cell that does NOT change column widths or row height.
        let pos1 = inc.buffer.text().find("mid").unwrap() + 3;
        inc.buffer.set_caret(pos1, false);
        inc.buffer.insert_text("!");
        inc.ensure_layout(&fonts, 2.0);
        assert_matches_fresh(&inc);

        // 2. Single-table relayout path: typing a very long sentence that widens Col2 AND wraps
        //    onto multiple lines, shifting the downstream paragraph and second table!
        let pos2 = inc.buffer.text().find("short").unwrap() + 5;
        inc.buffer.set_caret(pos2, false);
        inc.buffer.insert_text(
            " this is a deliberately long description inside a table cell so it triggers both column width rebalancing and multi-line wrapping cleanly",
        );
        inc.ensure_layout(&fonts, 2.0);
        assert_matches_fresh(&inc);

        // 3. Editing prose above the table shifts both tables' `top_y` / `bottom_y` accurately.
        let title_end = inc.buffer.line_content_byte_range(0).end;
        inc.buffer.set_caret(title_end, false);
        inc.buffer.insert_text(
            " with a very long heading continuation that forces the heading itself to wrap onto a second visual line",
        );
        inc.ensure_layout(&fonts, 2.0);
        assert_matches_fresh(&inc);
    }

    #[test]
    fn multiline_wrapped_cell_hit_test_and_font_scale_work() {
        let fonts = FontSystem::new(&cpui::FontSet::default()).expect("default font set");
        let doc = "| ID | Description |\n| --- | --- |\n| 001 | Alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron pi rho sigma tau upsilon phi chi psi omega |";
        let mut editor = EditorView::new(doc, Locale::En);
        editor.ensure_layout(&fonts, 2.0);

        let row = &editor.layout.rows[editor.layout.line_first_row[2]];
        let metrics = &editor.layout.table_metrics[0];
        let base_h = row.height;
        assert!(base_h > 45.0, "long cell should wrap onto multiple lines");

        // Hit-test near top of col 1 vs near bottom of col 1 -> bottom byte offset must be strictly greater!
        let col1_x = metrics.col_xs[1] + metrics.pad_x + 24.0;
        let top_byte = editor.hit_test(&fonts, col1_x, row.y + 12.0);
        let bot_byte = editor.hit_test(&fonts, col1_x, row.y + row.height - 12.0);
        assert!(
            bot_byte > top_byte,
            "clicking lower wrapped line ({bot_byte}) must land after upper line ({top_byte})"
        );

        // IME caret on the lower byte must have a larger y coordinate than on the upper byte.
        editor.buffer.set_caret(top_byte, false);
        let top_ime = editor.compute_ime_caret_rect(&fonts).expect("top ime rect");
        editor.buffer.set_caret(bot_byte, false);
        let bot_ime = editor.compute_ime_caret_rect(&fonts).expect("bot ime rect");
        assert!(bot_ime.y > top_ime.y + 4.0);

        // Scaling font up must scale table row height cleanly.
        editor.adjust_font_scale(0.3);
        editor.ensure_layout(&fonts, 2.0);
        let scaled_h = editor.layout.rows[editor.layout.line_first_row[2]].height;
        assert!(scaled_h > base_h + 6.0);
    }

    // 离屏注入真实预编辑、取消、失焦与提交事件，验证仅提交时可撤销一次。
    #[test]
    fn table_composition_is_temporary_until_commit() {
        struct TestApp {
            editor: EditorView,
            blur: bool,
        }

        impl cpui::App for TestApp {
            // 用另一个控件接管焦点，覆盖预编辑时切换焦点的路径。
            fn ui(&mut self, ui: &mut Ui<'_>) {
                let other = ui.button("切换焦点").response();
                if self.blur {
                    ui.focus(&other);
                }
                self.editor.show(ui);
            }

            // 触发实际的表格预编辑绘制。
            fn paint(&mut self, _: u32, frame: &mut Frame<'_>, rect: Rect) {
                self.editor.paint(frame, rect);
            }
        }

        let initial = "| A | B |\n| --- | --- |\n| 甲 | 乙 |\n| 丙 | 丁 |";
        let mut app = TestApp { editor: EditorView::new(initial, Locale::ZhCn), blur: false };
        let mut ctx = cpui::Context::new(Theme::light());
        let mut target = cpui::Offscreen::new(800.0, 600.0, 1.0).unwrap();
        ctx.frame(&mut target, &mut app);
        ctx.frame(&mut target, &mut app);
        app.editor.move_caret_into_cell(3, 1, false);
        let selection = TableRangeSelection { table_id: 0, anchor_row: 1, anchor_col: 0, focus_row: 2, focus_col: 1 };
        app.editor.table_selection = Some(selection);
        let caret = app.editor.buffer.caret();

        ctx.input.preedit = "pin".into();
        ctx.frame(&mut target, &mut app);
        let preview = app.editor.active_editing_table_cell().unwrap();
        assert_eq!((preview.line_idx, preview.col_idx), (2, 0));
        assert_eq!(app.editor.buffer.caret(), caret);
        ctx.input.preedit = "pi".into();
        ctx.input.push_key(cpui::Key::Backspace);
        ctx.frame(&mut target, &mut app);
        ctx.input.preedit.clear();
        ctx.input.push_key(cpui::Key::Escape);
        ctx.frame(&mut target, &mut app);
        assert_eq!(app.editor.table_selection, Some(selection));
        assert_eq!(app.editor.buffer.text(), initial);
        assert!(!app.editor.buffer.is_dirty());

        ctx.input.preedit = "pin".into();
        ctx.frame(&mut target, &mut app);
        app.blur = true;
        ctx.frame(&mut target, &mut app);
        ctx.frame(&mut target, &mut app);
        assert!(!app.editor.is_focused());
        assert!(app.editor.preedit.is_empty());
        assert!(!app.editor.buffer.undo());

        app.blur = false;
        ctx.input.preedit.clear();
        app.editor.request_focus();
        ctx.frame(&mut target, &mut app);
        ctx.frame(&mut target, &mut app);
        ctx.input.preedit = "pin".into();
        ctx.frame(&mut target, &mut app);
        ctx.input.preedit.clear();
        ctx.input.text = "拼|音".into();
        ctx.frame(&mut target, &mut app);
        assert_eq!(app.editor.buffer.line_text(2), "| 拼\\|音 |  |");
        assert_eq!(app.editor.buffer.line_text(3), "|  |  |");
        assert!(app.editor.buffer.undo());
        assert_eq!(app.editor.buffer.text(), initial);
        assert_eq!(app.editor.buffer.caret(), caret);
        assert!(!app.editor.buffer.is_dirty());
        assert!(!app.editor.buffer.undo());
    }

    // 交替缩短并列最宽格、扩大表头和正文，验证宽度、折行和下游位置与完整排版一致。
    #[test]
    fn cached_table_widths_match_fresh_layout_when_maxima_change() {
        let fonts = FontSystem::new(&cpui::FontSet::default()).unwrap();
        let doc = "| 标题 | 说明 |\n| --- | --- |\n| 同样长的名称 | **格式** |\n| 同样长的名称 | 乙 |\n\n| 空表 | 列名 |\n| --- | --- |\n\n正文\n\n```rs\nfn main() {}\n```";
        let mut ed = EditorView::new(doc, Locale::ZhCn);
        ed.ensure_layout(&fonts, 2.0);
        let stable_row = ed.layout.line_first_row[2];
        let spans = ed.layout.rows[stable_row].table_row.as_ref().unwrap().cells[1].spans.as_ptr();
        let long = "跨行的中文和 `code` ".repeat(18);
        for (line, col, text) in [
            (2, 0, "短"),
            (3, 0, "短"),
            (0, 1, long.as_str()),
            (2, 0, long.as_str()),
            (0, 1, "说明"),
            (2, 0, "短"),
            (5, 0, long.as_str()),
            (5, 0, "空表"),
        ] {
            let start = ed.buffer.line_content_byte_range(line).start;
            let cells = split_table_cells_with_ranges(&ed.buffer.line_text(line));
            let range = &cells[col].content_range;
            ed.buffer.set_selection(start + range.start, start + range.end);
            ed.buffer.insert_text(text);
            assert!(ed.try_incremental_table_line_layout(&fonts, line));
            assert_eq!(ed.layout.rows[stable_row].table_row.as_ref().unwrap().cells[1].spans.as_ptr(), spans);

            let mut fresh = EditorView::new(&ed.buffer.text(), Locale::ZhCn);
            fresh.ensure_layout(&fonts, 2.0);
            assert_eq!(ed.layout.line_kinds, fresh.layout.line_kinds);
            assert_eq!(ed.layout.total_height, fresh.layout.total_height);
            assert_eq!(ed.layout.line_first_row, fresh.layout.line_first_row);
            let block = &ed.layout.code_blocks[0];
            let expected = &fresh.layout.code_blocks[0];
            assert_eq!((block.top_y, block.bottom_y), (expected.top_y, expected.bottom_y));
            for (a, b) in ed.layout.table_metrics.iter().zip(&fresh.layout.table_metrics) {
                assert_eq!(a.natural_widths, b.natural_widths);
                assert_eq!(a.col_widths, b.col_widths);
                assert_eq!(a.col_xs, b.col_xs);
                assert_eq!((a.top_y, a.bottom_y), (b.top_y, b.bottom_y));
            }
            for (a, b) in ed.layout.rows.iter().zip(&fresh.layout.rows) {
                assert_eq!(a.table_row, b.table_row);
                assert_eq!(a.byte_range, b.byte_range);
                assert_eq!((a.text_x, a.y, a.height, a.baseline), (b.text_x, b.y, b.height, b.baseline));
            }
        }
    }

    #[test]
    fn wide_table_scrollbar_works_below_last_row_and_at_viewport_edge() {
        struct Host(EditorView);
        impl cpui::App for Host {
            fn ui(&mut self, ui: &mut cpui::Ui<'_>) { self.0.show(ui); }
            fn paint(&mut self, _: u32, frame: &mut cpui::Frame<'_>, rect: Rect) {
                self.0.paint(frame, rect);
            }
        }
        for rows in [1, 40] {
            let doc = format!("{}|\n{}|\n{}", "|col".repeat(12), "|---".repeat(12), "|a|b|\n".repeat(rows));
            let mut host = Host(EditorView::new(&doc, Locale::En));
            let mut ctx = cpui::Context::new(Theme::light());
            let mut screen = cpui::Offscreen::new(380.0, 400.0, 1.0).unwrap();
            for _ in 0..3 { ctx.frame(&mut screen, &mut host); }
            let m = &host.0.layout.table_metrics[0];
            let geom = host.0.table_scrollbar_geom(m, 380.0, 400.0).unwrap();
            assert_eq!(geom.track_y > m.bottom_y, rows == 1);
            let caret = host.0.buffer.caret();
            let y = geom.track_y + 1.5;
            ctx.input.pointer = Some((geom.thumb_x + 8.0, y));
            ctx.frame(&mut screen, &mut host);
            assert_eq!(host.0.hovered_hscroll, Some((super::super::HScrollTarget::Table { table_id: 0 }, true)));
            ctx.input.pressed = true;
            ctx.input.down = true;
            ctx.frame(&mut screen, &mut host);
            ctx.input.pressed = false;
            ctx.input.pointer = Some((geom.track_x + geom.track_w, y));
            ctx.frame(&mut screen, &mut host);
            ctx.input.down = false;
            ctx.input.released = true;
            ctx.frame(&mut screen, &mut host);
            assert!((host.0.layout.table_metrics[0].scroll_x - geom.max_scroll).abs() < 0.1);
            ctx.input.released = false;
            ctx.input.pointer = Some((geom.track_x + 4.0, y));
            ctx.input.pressed = true;
            ctx.input.down = true;
            ctx.frame(&mut screen, &mut host);
            assert_eq!(host.0.layout.table_metrics[0].scroll_x, 0.0);
            assert_eq!(host.0.buffer.caret(), caret);
            assert!(host.0.table_selection.is_none());
        }
    }

    #[test]
    fn code_block_scrollbar_supports_hover_drag_and_track_click() {
        struct Host(EditorView);
        impl cpui::App for Host {
            fn ui(&mut self, ui: &mut cpui::Ui<'_>) {
                self.0.show(ui);
            }
            fn paint(&mut self, tag: u32, frame: &mut cpui::Frame<'_>, rect: Rect) {
                if tag == crate::editor::EDITOR_AREA_TAG {
                    self.0.paint(frame, rect);
                }
            }
        }

        let long_code = format!("```java\n{}\n```\n", "GuEndorEndorHeadDao endorHeadDao = BeanManager.getBean(\"guEndor\"); ".repeat(4));
        let mut host = Host(EditorView::new(&long_code, Locale::ZhCn));
        host.0.typography.code_word_wrap = false;
        let mut ctx = cpui::Context::new(cpui::Theme::dark());
        let mut screen = cpui::Offscreen::new(640.0, 400.0, 1.0).unwrap();
        ctx.frame(&mut screen, &mut host);
        ctx.frame(&mut screen, &mut host);

        let geom = host
            .0
            .code_block_scrollbar_geom(&host.0.layout.code_blocks[0])
            .expect("overflowing code block should expose scrollbar geometry");
        assert_eq!(host.0.code_block_scroll_x(0), 0.0);

        // Hover thumb -> detected on thumb, drag right -> scrolls code block horizontally.
        ctx.input.pointer = Some((geom.thumb_x + 10.0, geom.track_y + 1.5));
        ctx.frame(&mut screen, &mut host);
        assert_eq!(
            host.0.hovered_hscroll,
            Some((super::super::HScrollTarget::CodeBlock { open_line: 0 }, true))
        );

        ctx.input.pressed = true;
        ctx.input.down = true;
        ctx.frame(&mut screen, &mut host);
        ctx.input.pressed = false;
        ctx.input.pointer = Some((geom.track_x + geom.track_w, geom.track_y + 1.5));
        ctx.frame(&mut screen, &mut host);
        ctx.input.down = false;
        ctx.input.released = true;
        ctx.frame(&mut screen, &mut host);
        ctx.input.released = false;
        assert!(
            host.0.code_block_scroll_x(0) > geom.max_scroll * 0.8,
            "dragging thumb to right end should scroll near max_scroll"
        );

        // Click left empty track -> jumps back near start.
        ctx.input.pointer = Some((geom.track_x + 4.0, geom.track_y + 1.5));
        ctx.frame(&mut screen, &mut host);
        ctx.input.pressed = true;
        ctx.input.down = true;
        ctx.frame(&mut screen, &mut host);
        ctx.input.pressed = false;
        ctx.input.down = false;
        ctx.input.released = true;
        ctx.frame(&mut screen, &mut host);
        assert!(host.0.code_block_scroll_x(0) < 1.0);
    }
}
