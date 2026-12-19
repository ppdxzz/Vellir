use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use cpui::{
    Color, CursorIcon, Font, FontKind, FontSystem, Frame, Key, Rect, Response, Sizing,
    TextDirection, Theme, Ui, Waker,
};

use crate::buffer::DocumentBuffer;
use crate::i18n::Locale;
use crate::images::{ImageStore, save_pasted_png};
use crate::markdown::{
    CalloutKind, InlineSpan, InlineStyle, LineKind, OutlineItem, TableAlign, TableBlock, TableCell,
    TableRowKind, classify_document, extract_outline, line_prefix_bytes, parse_inline_spans,
    prefix_marker_range,
};
use crate::math::{measure_display_math, paint_display_math};
use crate::mermaid::{measure_mermaid_height, paint_mermaid};
use crate::syntax::{highlight_line, token_color};

pub const EDITOR_AREA_TAG: u32 = 1;

const TOP_PADDING: f32 = 36.0;
const BOTTOM_PADDING: f32 = 160.0;
const SOURCE_GUTTER_WIDTH: f32 = 52.0;
const MAX_PREVIEW_COLUMN: f32 = 760.0;
const HORIZONTAL_MARGIN: f32 = 52.0;
const BODY_FONT_SIZE: f32 = 15.0;
const SOURCE_FONT_SIZE: f32 = 13.5;
const CODE_FONT_SIZE: f32 = 13.0;
const TABLE_FONT_SIZE: f32 = 14.0;
const TABLE_CELL_PAD_X: f32 = 12.0;
const TABLE_ROW_HEIGHT: f32 = 36.0;
const TABLE_TOP_GAP: f32 = 28.0;
const TABLE_TOOLBAR_H: f32 = 24.0;
const IMAGE_MAX_HEIGHT: f32 = 640.0;
const IMAGE_SOURCE_BAR_H: f32 = 26.0;
const IMAGE_PLACEHOLDER_H: f32 = 44.0;
const MATH_SOURCE_BAR_H: f32 = 26.0;
const MERMAID_HEADER_H: f32 = 26.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorMode {
    LivePreview,
    Source,
}

impl EditorMode {
    pub fn label(self, locale: Locale) -> &'static str {
        let s = locale.strings();
        match self {
            Self::LivePreview => s.mode_preview_full,
            Self::Source => s.mode_source_full,
        }
    }
}

#[derive(Debug, Clone)]
struct ImageDisplay {
    resolved_path: Option<PathBuf>,
    phys_w: u32,
    phys_h: u32,
    img_w: f32,
    img_h: f32,
    alt: String,
    target: String,
}

#[derive(Debug, Clone)]
struct DisplayMathVisual {
    expr: String,
    formula_h: f32,
    single_line: bool,
}

#[derive(Debug, Clone)]
struct MermaidVisual {
    source: String,
    diagram_h: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SpecialBlockRange {
    open_line: usize,
    close_line: usize,
}

#[derive(Debug, Clone)]
struct VisualRow {
    line_idx: usize,
    /// Byte range within the logical line (excluding trailing `\n`).
    byte_range: Range<usize>,
    /// Top y in document coordinates (before scroll).
    y: f32,
    height: f32,
    /// Baseline offset relative to `y`.
    baseline: f32,
    /// Left x of the line's main body text in canvas-local coordinates.
    text_x: f32,
    font: Font,
    is_first_of_line: bool,
    /// Leading prefix byte count drawn in the hanging left gutter when active in Live Preview.
    hanging_prefix_bytes: usize,
    /// For rendered table body rows: 0-based body row index for subtle zebra striping.
    table_body_index: usize,
    /// For standalone image lines in Live Preview.
    image: Option<ImageDisplay>,
    /// For `$$ ... $$` display math cards in Live Preview.
    display_math: Option<DisplayMathVisual>,
    /// For ` ```mermaid ` vector diagram cards in Live Preview.
    mermaid: Option<MermaidVisual>,
}

#[derive(Debug, Clone)]
struct ActiveTableCell {
    table_id: usize,
    line_idx: usize,
    col_idx: usize,
    role: TableRowKind,
    content_range: Range<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TableAction {
    Align(TableAlign),
    AddRow,
    DeleteRow,
    AddCol,
    DeleteCol,
}

#[derive(Debug, Clone, Copy)]
struct TableToolbarButton {
    rect: Rect,
    label: &'static str,
    action: TableAction,
    active: bool,
    enabled: bool,
}

#[derive(Debug, Clone)]
struct RenderRun {
    /// Byte range relative to the row's `slice` (`&line_text[row.byte_range]`).
    slice_range: Range<usize>,
    /// Optional visual text replacement (used for collapsed inline `$math$` spans).
    display_override: Option<String>,
    font: Font,
    style: InlineStyle,
    is_marker: bool,
    pad_left: f32,
    pad_right: f32,
    target: Option<String>,
}

#[derive(Debug, Clone)]
struct LayoutCache {
    doc_id: u64,
    doc_version: u64,
    mode: EditorMode,
    viewport_w: f32,
    scale_factor: f32,
    font_scale: f32,
    font_rev: u64,
    active_special_block: Option<usize>,
    special_blocks: Vec<SpecialBlockRange>,
    content_x: f32,
    content_w: f32,
    total_height: f32,
    line_kinds: Vec<LineKind>,
    line_texts: Vec<String>,
    tables: Vec<TableBlock>,
    table_col_widths: HashMap<usize, Vec<f32>>,
    rows: Vec<VisualRow>,
    line_first_row: Vec<usize>,
}

impl Default for LayoutCache {
    fn default() -> Self {
        Self {
            doc_id: 0,
            doc_version: 0,
            mode: EditorMode::LivePreview,
            viewport_w: 0.0,
            scale_factor: 1.0,
            font_scale: 1.0,
            font_rev: 0,
            active_special_block: None,
            special_blocks: Vec::new(),
            content_x: HORIZONTAL_MARGIN,
            content_w: 600.0,
            total_height: 0.0,
            line_kinds: Vec::new(),
            line_texts: Vec::new(),
            tables: Vec::new(),
            table_col_widths: HashMap::new(),
            rows: Vec::new(),
            line_first_row: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PointerDrag {
    None,
    Selecting,
    /// Press was handled by an inline control (Copy button, table toolbar, checkbox, WikiLink);
    /// suppress drag-selection until pointer release.
    ConsumedByControl,
}

pub struct EditorView {
    pub buffer: DocumentBuffer,
    pub mode: EditorMode,
    pub scroll_y: f32,
    locale: Locale,
    font_scale: f32,
    outline_version: u64,
    outline: Vec<OutlineItem>,
    layout: LayoutCache,
    images: ImageStore,
    current_file: Option<PathBuf>,
    workspace_dir: Option<PathBuf>,
    pending_wikilink: Option<String>,
    pending_notice: Option<String>,
    preedit: String,
    preedit_cursor: Option<Range<usize>>,
    focused: bool,
    pointer_drag: PointerDrag,
    hovered_table_action: Option<TableAction>,
    hovered_wikilink: Option<String>,
    hovered_copy_fence: Option<usize>,
    copied_fence: Option<(usize, Instant)>,
    pending_copy_text: Option<String>,
    search_matches: Vec<Range<usize>>,
    active_search_match: Option<usize>,
    last_theme: Theme,
    viewport_size: (f32, f32),
    paint_revision: u64,
    need_scroll_to_caret: bool,
    pending_scroll_anchor_line: Option<usize>,
    request_initial_focus: bool,
}

impl EditorView {
    pub fn new(initial_text: &str, locale: Locale) -> Self {
        let buffer = DocumentBuffer::new(initial_text);
        let outline = extract_outline(&buffer.text());
        let outline_version = buffer.version();
        Self {
            buffer,
            mode: EditorMode::LivePreview,
            scroll_y: 0.0,
            locale,
            font_scale: 1.0,
            outline_version,
            outline,
            layout: LayoutCache::default(),
            images: ImageStore::default(),
            current_file: None,
            workspace_dir: None,
            pending_wikilink: None,
            pending_notice: None,
            preedit: String::new(),
            preedit_cursor: None,
            focused: false,
            pointer_drag: PointerDrag::None,
            hovered_table_action: None,
            hovered_wikilink: None,
            hovered_copy_fence: None,
            copied_fence: None,
            pending_copy_text: None,
            search_matches: Vec::new(),
            active_search_match: None,
            last_theme: Theme::light(),
            viewport_size: (800.0, 600.0),
            paint_revision: 1,
            need_scroll_to_caret: false,
            pending_scroll_anchor_line: None,
            request_initial_focus: true,
        }
    }

    pub fn request_focus(&mut self) {
        self.request_initial_focus = true;
    }

    pub fn is_focused(&self) -> bool {
        self.focused
    }

    pub fn viewport_width(&self) -> f32 {
        self.viewport_size.0
    }

    pub fn set_locale(&mut self, locale: Locale) {
        if self.locale != locale {
            self.locale = locale;
            self.bump_paint();
        }
    }

    fn top_visible_line(&self) -> Option<usize> {
        self.layout
            .rows
            .iter()
            .find(|r| r.height > 0.0 && r.y + r.height >= self.scroll_y)
            .map(|r| r.line_idx)
    }

    pub fn adjust_font_scale(&mut self, delta: f32) -> u32 {
        let next = ((self.font_scale + delta) * 10.0).round() / 10.0;
        let clamped = next.clamp(0.8, 1.5);
        if (clamped - self.font_scale).abs() > 0.005 {
            self.pending_scroll_anchor_line = self.top_visible_line();
            self.font_scale = clamped;
            self.bump_paint();
        }
        (self.font_scale * 100.0).round() as u32
    }

    pub fn reset_font_scale(&mut self) -> u32 {
        if (self.font_scale - 1.0).abs() > 0.005 {
            self.pending_scroll_anchor_line = self.top_visible_line();
            self.font_scale = 1.0;
            self.bump_paint();
        }
        100
    }

    pub fn set_search_highlights(&mut self, matches: Vec<Range<usize>>, active: Option<usize>) {
        if self.search_matches != matches || self.active_search_match != active {
            self.search_matches = matches;
            self.active_search_match = active;
            self.bump_paint();
        }
    }

    pub fn reveal_byte_range(&mut self, range: Range<usize>) {
        self.buffer.set_selection(range.start, range.end);
        self.need_scroll_to_caret = true;
        self.bump_paint();
    }

    pub fn set_paths(&mut self, current_file: Option<&Path>, workspace_dir: Option<&Path>) {
        let new_file = current_file.map(Path::to_path_buf);
        let new_ws = workspace_dir.map(Path::to_path_buf);
        if self.current_file != new_file || self.workspace_dir != new_ws {
            self.current_file = new_file;
            self.workspace_dir = new_ws;
            self.images.clear_resolution_cache();
            self.layout.doc_version = 0;
            self.bump_paint();
        }
    }

    pub fn take_pending_wikilink(&mut self) -> Option<String> {
        self.pending_wikilink.take()
    }

    pub fn take_pending_notice(&mut self) -> Option<String> {
        self.pending_notice.take()
    }

    /// Reloads document text from disk while preserving scroll position and clamping caret.
    pub fn reload_preserving_view(&mut self, text: &str) {
        let prev_caret = self.buffer.caret();
        let prev_scroll = self.scroll_y;
        self.buffer = DocumentBuffer::new(text);
        self.buffer.set_caret(prev_caret.min(self.buffer.len_bytes()), false);
        self.buffer.mark_saved();
        self.scroll_y = prev_scroll;
        self.preedit.clear();
        self.preedit_cursor = None;
        self.outline_version = 0;
        self.layout.doc_version = 0;
        self.bump_paint();
    }

    pub fn load_text(&mut self, text: &str) {
        self.buffer = DocumentBuffer::new(text);
        self.scroll_y = 0.0;
        self.preedit.clear();
        self.preedit_cursor = None;
        self.outline_version = 0;
        self.layout.doc_version = 0;
        self.bump_paint();
    }

    pub fn set_mode(&mut self, mode: EditorMode) {
        if self.mode != mode {
            self.mode = mode;
            self.need_scroll_to_caret = true;
            self.bump_paint();
        }
    }

    pub fn toggle_mode(&mut self) {
        let next = match self.mode {
            EditorMode::LivePreview => EditorMode::Source,
            EditorMode::Source => EditorMode::LivePreview,
        };
        self.set_mode(next);
    }

    pub fn toggle_inline_wrap(&mut self, marker: &str) {
        self.buffer.toggle_inline_wrap(marker);
        self.need_scroll_to_caret = true;
        self.bump_paint();
    }

    pub fn insert_link(&mut self) {
        self.buffer.insert_link();
        self.need_scroll_to_caret = true;
        self.bump_paint();
    }

    pub fn set_heading_level(&mut self, level: u8) {
        self.buffer.set_heading_level(level);
        self.need_scroll_to_caret = true;
        self.bump_paint();
    }

    pub fn outline(&mut self) -> &[OutlineItem] {
        if self.outline_version != self.buffer.version() {
            self.outline = extract_outline(&self.buffer.text());
            self.outline_version = self.buffer.version();
        }
        &self.outline
    }

    pub fn active_outline_index(&mut self) -> Option<usize> {
        let (caret_line, _) = self.buffer.byte_to_line_col(self.buffer.caret());
        let outline = self.outline();
        let mut active = None;
        for (i, item) in outline.iter().enumerate() {
            if item.line <= caret_line {
                active = Some(i);
            } else {
                break;
            }
        }
        active
    }

    pub fn jump_to_line(&mut self, line_idx: usize) {
        let clamped = line_idx.min(self.buffer.line_count().saturating_sub(1));
        let range = self.buffer.line_content_byte_range(clamped);
        let prefix = if self.mode == EditorMode::LivePreview {
            self.layout
                .line_kinds
                .get(clamped)
                .map_or(0, line_prefix_bytes)
                .min(range.len())
        } else {
            0
        };
        self.buffer.set_caret(range.start + prefix, false);
        if let Some(&row_idx) = self.layout.line_first_row.get(clamped)
            && let Some(row) = self.layout.rows.get(row_idx)
        {
            let target = (row.y - 36.0).max(0.0);
            self.scroll_y = target.min(self.max_scroll());
        } else {
            self.need_scroll_to_caret = true;
        }
        self.bump_paint();
    }

    pub fn show(&mut self, ui: &mut Ui<'_>) -> Response {
        let theme = ui.theme();
        if theme != self.last_theme {
            self.last_theme = theme;
            self.bump_paint();
        }

        let response = ui
            .custom_area(EDITOR_AREA_TAG, Sizing::FILL, Sizing::FILL)
            .ime()
            .keys(&[Key::Tab, Key::PageUp, Key::PageDown])
            .opaque()
            .track_pointer()
            .revision(self.paint_revision)
            .response();

        if std::mem::take(&mut self.request_initial_focus) {
            ui.focus(&response);
        }

        let rect = response.rect();
        if rect.w > 1.0
            && rect.h > 1.0
            && ((rect.w - self.viewport_size.0).abs() > 0.5
                || (rect.h - self.viewport_size.1).abs() > 0.5)
        {
            self.viewport_size = (rect.w, rect.h);
            self.bump_paint();
        }

        if self.focused != response.focused() {
            self.focused = response.focused();
            if !self.focused {
                self.preedit.clear();
                self.preedit_cursor = None;
            }
            self.bump_paint();
        }

        // Drain any images that finished decoding/resampling in the background.
        // Repaint normally; only invalidate layout if a file's natural aspect ratio changed!
        let img_poll = self.images.poll_ready();
        if img_poll.dims_changed {
            self.layout.doc_version = 0;
        }
        if img_poll.arrived {
            self.bump_paint();
        }

        // Expire "Copied!" badge cleanly after 1.5s.
        if let Some((_, at)) = self.copied_fence {
            if at.elapsed() >= Duration::from_millis(1500) {
                self.copied_fence = None;
                self.bump_paint();
            } else {
                ui.request_repaint_after(Duration::from_millis(400));
            }
        }

        if let Some(code) = self.pending_copy_text.take() {
            ui.copy_text(code);
        }

        let waker = ui.waker();
        self.ensure_layout(ui.font_system(), ui.scale_factor());

        // Track hover over floating table toolbar buttons, code Copy buttons, task checkboxes,
        // and Cmd+hover WikiLinks.
        let prev_hover = self.hovered_table_action;
        self.hovered_table_action = self.table_toolbar_action_at_pointer(ui, &response);
        if prev_hover != self.hovered_table_action {
            self.bump_paint();
        }

        let prev_copy_hover = self.hovered_copy_fence;
        self.hovered_copy_fence = self.copy_fence_at_pointer(ui, &response);
        if prev_copy_hover != self.hovered_copy_fence {
            self.bump_paint();
        }

        self.hovered_wikilink = if ui.input().command {
            self.wikilink_at_pointer(ui, &response)
        } else {
            None
        };

        if response.hovered() {
            let cursor = if self.hovered_table_action.is_some()
                || self.hovered_copy_fence.is_some()
                || self.hovered_wikilink.is_some()
                || self.is_pointer_on_task_checkbox(ui, &response)
            {
                CursorIcon::Pointer
            } else {
                CursorIcon::Text
            };
            ui.set_cursor(cursor);
        }

        // Smooth trackpad/wheel scrolling when pointer is over the editor.
        if response.hovered() {
            let wheel = ui.input().scroll;
            if wheel.abs() > 0.01 {
                let next = (self.scroll_y + wheel).clamp(0.0, self.max_scroll());
                if (next - self.scroll_y).abs() > 0.01 {
                    self.scroll_y = next;
                    self.bump_paint();
                }
            }
        }

        self.handle_pointer(ui, &response);

        if response.focused() {
            self.handle_keyboard_and_ime(ui, &response);
        }

        self.ensure_layout(ui.font_system(), ui.scale_factor());

        if let Some(anchor_line) = self.pending_scroll_anchor_line.take()
            && let Some(&row_idx) = self.layout.line_first_row.get(anchor_line)
            && let Some(row) = self.layout.rows.get(row_idx)
        {
            self.scroll_y = (row.y - TOP_PADDING).max(0.0);
        }
        if std::mem::take(&mut self.need_scroll_to_caret) {
            self.scroll_caret_into_view();
        }
        self.scroll_y = self.scroll_y.clamp(0.0, self.max_scroll());

        // Decode ONLY images inside or within ~1 screen of the current viewport so documents
        // with >64 MiB of total images never thrash the LRU cache!
        self.request_visible_images(&waker);

        if response.focused()
            && let Some(caret_rect) = self.compute_ime_caret_rect(ui.font_system())
        {
            ui.set_ime_caret(&response, caret_rect);
        }

        response
    }

    /// Draws the visible portion of the document directly onto CPUI's CPU framebuffer.
    pub fn paint(&mut self, frame: &mut Frame<'_>, rect: Rect) {
        let theme = self.last_theme;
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

        for row in &self.layout.rows {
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
        let table_x = clip.x + self.layout.content_x;
        let row_rect = Rect::new(table_x, screen_y, table_w, row.height);

        let is_header = *role == TableRowKind::Header;
        let row_bg = if is_header {
            theme.muted.alpha(0.75)
        } else if row.table_body_index % 2 == 1 {
            theme.muted.alpha(0.26)
        } else {
            theme.surface.alpha(0.35)
        };

        let corners = match (is_header, is_last_row) {
            (true, true) => [6.0, 6.0, 6.0, 6.0],
            (true, false) => [6.0, 6.0, 0.0, 0.0],
            (false, true) => [0.0, 0.0, 6.0, 6.0],
            (false, false) => [0.0, 0.0, 0.0, 0.0],
        };
        frame.rounded(row_rect, corners, row_bg);

        let border = theme.border;
        if is_header {
            frame.rect(Rect::new(table_x, screen_y, table_w, 1.0), border);
        }
        let bottom_color = if is_header {
            theme.border_strong.alpha(0.85)
        } else {
            border
        };
        frame.rect(
            Rect::new(table_x, screen_y + row.height - 1.0, table_w, 1.0),
            bottom_color,
        );
        frame.rect(Rect::new(table_x, screen_y, 1.0, row.height), border);
        frame.rect(
            Rect::new(table_x + table_w - 1.0, screen_y, 1.0, row.height),
            border,
        );

        let cell_font = if is_header {
            Font::ui(TABLE_FONT_SIZE).bold()
        } else {
            Font::ui(TABLE_FONT_SIZE)
        };
        let baseline_y = screen_y + row.baseline;
        let line_start_byte = self.buffer.line_content_byte_range(row.line_idx).start;
        let mut cell_x = table_x;

        for (col_idx, &col_w) in col_widths.iter().enumerate() {
            if col_idx > 0 {
                frame.rect(
                    Rect::new(cell_x, screen_y, 1.0, row.height),
                    border.alpha(0.75),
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
                let draw_x = aligned_cell_x(cell_x, col_w, raw_w, align);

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
                            Rect::new(draw_x + l, screen_y + 5.0, (r - l).max(4.0), row.height - 10.0),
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
                        Rect::new(cx, screen_y + 6.0, 2.0, row.height - 12.0),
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
                        Rect::new(cx, screen_y + 6.0, 2.0, row.height - 12.0),
                        1.0,
                        theme.accent,
                    );
                }
            } else {
                // Non-active cell: render clean formatted inline spans.
                let cell_text = cell.map(|c| c.text.as_str()).unwrap_or("");
                let spans = parse_inline_spans(cell_text);
                let measured_w = measure_inline_spans(frame, cell_font, &spans);
                let mut draw_x = aligned_cell_x(cell_x, col_w, measured_w, align);
                let cell_color = if is_header {
                    theme.foreground
                } else {
                    theme.foreground.alpha(0.92)
                };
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
        let mut x = (self.layout.content_x + table_w - total_w - 4.0).max(self.layout.content_x);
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

    fn table_toolbar_action_at_pointer(&self, ui: &Ui<'_>, response: &Response) -> Option<TableAction> {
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

    fn execute_table_action(&mut self, action: TableAction) {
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

        // Frontmatter property row: crisp 2-column Key / Value card when inactive,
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
            frame.text(
                val_font,
                (x0 + 116.0, baseline_y),
                value,
                theme.foreground.alpha(0.92),
                clip,
            );
            return;
        }

        // Obsidian/GitHub Callout header: colored icon + bold title when inactive,
        // editable raw `> [!TYPE] Title` when active!
        if let LineKind::CalloutHeader {
            kind: ckind, title, ..
        } = kind
            && !is_active
        {
            let accent = callout_accent_color(*ckind, theme);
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

        let base_color = match kind {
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

        let runs = build_row_runs(slice, row.font, local_caret_opt, local_sel_opt.as_ref());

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

            let color = if run.is_marker {
                theme.muted_foreground.alpha(0.65)
            } else if run.style.link || run.style.wikilink {
                theme.accent
            } else if run.style.code {
                theme.accent_hover
            } else {
                base_color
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
                    theme.warning.alpha(0.28)
                } else if run.style.wikilink {
                    theme.accent.alpha(0.13)
                } else if run.style.math {
                    theme.accent.alpha(0.08)
                } else {
                    theme.muted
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
                frame.rect(
                    Rect::new(run_start_x, baseline_y + 2.0, (end_x - run_start_x).max(0.0), 1.0),
                    theme.accent.alpha(0.6),
                );
            }
            if !run.is_marker && (run.style.strikethrough || strike_whole) {
                let mid_y = screen_y + row.height * 0.5;
                frame.rect(
                    Rect::new(run_start_x, mid_y, (end_x - run_start_x).max(0.0), 1.0),
                    theme.muted_foreground.alpha(0.75),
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
                let col = token_color(tok.kind, theme);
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
                        frame.rounded(screen_btn, 4.0, theme.surface.alpha(0.65));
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
                        let w = frame.measure(badge_font, lang);
                        frame.text(
                            badge_font,
                            (screen_btn.x - w - 10.0, screen_y + row.baseline),
                            lang,
                            theme.muted_foreground.alpha(0.8),
                            clip,
                        );
                    }
                }
            }
            LineKind::CodeBlockLine { .. } => {
                frame.rect(
                    Rect::new(content_x - 10.0, screen_y, content_w + 20.0, row.height),
                    theme.muted.alpha(0.75),
                );
            }
            LineKind::Quote { .. } => {
                frame.rounded(
                    Rect::new(content_x + 2.0, screen_y + 1.0, 3.0, row.height - 2.0),
                    1.5,
                    theme.accent.alpha(0.65),
                );
            }
            LineKind::Rule if !is_active => {
                let mid_y = screen_y + row.height * 0.5;
                frame.rect(Rect::new(content_x, mid_y, content_w, 1.0), theme.border);
            }
            LineKind::Heading { level, .. } if *level <= 2 && self.is_last_row_of_line(row) => {
                frame.rect(
                    Rect::new(content_x, screen_y + row.height - 2.0, content_w, 1.0),
                    theme.border.alpha(0.55),
                );
            }
            // Always keep block visuals rendered cleanly in Live Preview (Typora-style):
            // bullet dots, task checkboxes, ordered numbers, and quote bars stay steady
            // even while your cursor is editing that line!
            LineKind::BulletItem { indent, .. } if row.is_first_of_line => {
                let dot_x = content_x + (*indent as f32 * 8.0) + 7.0;
                let dot_y = screen_y + row.height * 0.5 - 2.5;
                frame.rounded(
                    Rect::new(dot_x, dot_y, 5.0, 5.0),
                    2.5,
                    theme.accent.alpha(0.8),
                );
            }
            LineKind::TaskItem {
                indent, checked, ..
            } if row.is_first_of_line => {
                let box_x = content_x + (*indent as f32 * 8.0) + 3.0;
                let box_y = screen_y + (row.height - 14.0) * 0.5;
                let box_rect = Rect::new(box_x, box_y, 14.0, 14.0);
                if *checked {
                    frame.rounded(box_rect, 3.5, theme.accent);
                    let check_font = Font::ui(10.5).bold();
                    let m = frame.metrics(check_font);
                    frame.text(
                        check_font,
                        (
                            box_x + 3.0,
                            box_y + (14.0 - m.ascent - m.descent) * 0.5 + m.ascent,
                        ),
                        "✓",
                        theme.accent_foreground,
                        clip,
                    );
                } else {
                    frame.rounded(box_rect, 3.5, theme.border_strong);
                    frame.rounded(
                        Rect::new(box_x + 1.5, box_y + 1.5, 11.0, 11.0),
                        2.5,
                        theme.background,
                    );
                }
            }
            LineKind::OrderedItem { indent, number, .. } if row.is_first_of_line => {
                let num_x = content_x + (*indent as f32 * 8.0);
                frame.text(
                    Font::ui(BODY_FONT_SIZE * self.font_scale).tabular_nums(),
                    (num_x, screen_y + row.baseline),
                    number,
                    theme.muted_foreground,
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
        let color = if span.style.link || span.style.wikilink {
            theme.accent
        } else if span.style.code {
            theme.accent_hover
        } else {
            base_color
        };

        if span.style.code || span.style.highlight || span.style.wikilink {
            let text_w = frame.measure(font, &span.text);
            let pill_x = x + 1.0;
            let pad = if span.style.code { 8.0 } else { 6.0 };
            let pill_w = text_w + pad;
            let pill_bg = if span.style.highlight {
                theme.warning.alpha(0.28)
            } else if span.style.wikilink {
                theme.accent.alpha(0.13)
            } else {
                theme.muted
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

    fn active_table_cell(&self) -> Option<ActiveTableCell> {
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

    fn code_copy_button_rect(&self, row: &VisualRow) -> Rect {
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

    fn copy_fence_at_pointer(&self, ui: &Ui<'_>, response: &Response) -> Option<usize> {
        if self.mode != EditorMode::LivePreview {
            return None;
        }
        let (px, py) = ui.pointer()?;
        let rect = response.rect();
        let lx = px - rect.x;
        let ly = py - rect.y;
        let doc_y = ly + self.scroll_y;
        let row = self
            .layout
            .rows
            .iter()
            .find(|r| r.height > 0.0 && doc_y >= r.y && doc_y < r.y + r.height)?;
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

    fn wikilink_at_pointer(&self, ui: &Ui<'_>, response: &Response) -> Option<String> {
        if self.mode != EditorMode::LivePreview {
            return None;
        }
        let (px, py) = ui.pointer()?;
        let rect = response.rect();
        let local_x = px - rect.x;
        let local_y = py - rect.y;
        let doc_y = local_y + self.scroll_y;
        let row = self
            .layout
            .rows
            .iter()
            .find(|r| r.height > 0.0 && doc_y >= r.y && doc_y < r.y + r.height)?;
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
        let local_caret = if row.line_idx == caret_line && caret_col >= row.byte_range.start {
            Some(caret_col.saturating_sub(row.byte_range.start).min(slice.len()))
        } else {
            None
        };
        let runs = build_row_runs(slice, row.font, local_caret, None);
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
                    return run.target.clone();
                }
                return None;
            }
            x += total_w;
        }
        None
    }

    fn is_pointer_on_task_checkbox(&self, ui: &Ui<'_>, response: &Response) -> bool {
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
        let row = self
            .layout
            .rows
            .iter()
            .find(|r| r.height > 0.0 && doc_y >= r.y && doc_y < r.y + r.height)?;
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

    fn handle_pointer(&mut self, ui: &Ui<'_>, response: &Response) {
        let rect = response.rect();
        let Some((px, py)) = ui.pointer() else {
            self.pointer_drag = PointerDrag::None;
            return;
        };
        let local_x = px - rect.x;
        let local_y = py - rect.y;

        let over_inline_control = self.hovered_table_action.is_some()
            || self.hovered_copy_fence.is_some()
            || self.hovered_wikilink.is_some()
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
                    // Cmd+Click on an Obsidian [[WikiLink]] opens the linked note!
                    if ui.input().command
                        && let Some(target) = self.hovered_wikilink.clone()
                    {
                        self.pending_wikilink = Some(target);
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

    fn handle_keyboard_and_ime(&mut self, ui: &mut Ui<'_>, response: &Response) {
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

    fn request_visible_images(&mut self, waker: &Waker) {
        if self.mode != EditorMode::LivePreview {
            return;
        }
        let view_h = self.viewport_size.1.max(300.0);
        let min_y = (self.scroll_y - view_h * 0.75).max(0.0);
        let max_y = self.scroll_y + view_h * 1.75;
        for row in &self.layout.rows {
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

    fn ensure_layout(&mut self, fonts: &FontSystem, scale_factor: f32) {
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
                let w = (viewport_w - HORIZONTAL_MARGIN * 2.0).clamp(280.0, MAX_PREVIEW_COLUMN);
                let x = ((viewport_w - w) * 0.5).max(HORIZONTAL_MARGIN);
                (x, w)
            }
            EditorMode::Source => {
                let x = SOURCE_GUTTER_WIDTH + 18.0;
                let w = (viewport_w - x - 24.0).max(200.0);
                (x, w)
            }
        };

        let table_col_widths = compute_table_column_widths(fonts, &line_kinds, content_w);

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
                    ..
                } = kind
            {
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
                            image: None,
                            display_math: None,
                            mermaid: None,
                        });
                        continue;
                    }
                    TableRowKind::Header => {
                        y += TABLE_TOP_GAP;
                        let font = Font::ui(TABLE_FONT_SIZE).bold();
                        let metrics = fonts.metrics(font);
                        let raw_h = (metrics.ascent + metrics.descent).max(font.size);
                        let row_h = TABLE_ROW_HEIGHT + 2.0;
                        let baseline = ((row_h - raw_h) * 0.5 + metrics.ascent).round();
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
                            table_body_index: 0,
                            image: None,
                            display_math: None,
                            mermaid: None,
                        });
                        y += row_h;
                        if *is_last_row {
                            y += 10.0;
                        }
                        continue;
                    }
                    TableRowKind::Body => {
                        let body_idx = *table_body_counters.entry(*table_id).or_insert(0);
                        *table_body_counters.entry(*table_id).or_insert(0) += 1;
                        let font = Font::ui(TABLE_FONT_SIZE);
                        let metrics = fonts.metrics(font);
                        let raw_h = (metrics.ascent + metrics.descent).max(font.size);
                        let row_h = TABLE_ROW_HEIGHT;
                        let baseline = ((row_h - raw_h) * 0.5 + metrics.ascent).round();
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
                            image: None,
                            display_math: None,
                            mermaid: None,
                        });
                        y += row_h;
                        if *is_last_row {
                            y += 10.0;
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
        match kind {
            LineKind::Empty => (Font::ui(body), 0.0, 0.0, 0.0, 1.0),
            LineKind::FrontmatterFence { opening } => {
                if *opening {
                    (Font::mono(12.5 * z), 2.0, 0.0, 6.0, 1.55)
                } else {
                    (Font::mono(12.5 * z), 0.0, 12.0, 6.0, 1.1)
                }
            }
            LineKind::FrontmatterLine { .. } => (Font::mono(12.5 * z), 0.0, 0.0, 6.0, 1.65),
            LineKind::Heading { level, .. } => {
                let (size, top, bottom) = match level {
                    1 => (27.0 * z, 12.0, 8.0),
                    2 => (21.5 * z, 10.0, 6.0),
                    3 => (17.5 * z, 8.0, 4.0),
                    4 => (16.0 * z, 6.0, 3.0),
                    5 => (15.0 * z, 5.0, 2.0),
                    _ => (14.5 * z, 4.0, 2.0),
                };
                (Font::ui(size).bold(), top, bottom, 0.0, 1.32)
            }
            LineKind::Quote { .. } => (Font::ui(body), 1.5, 1.5, 18.0, 1.55),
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
                1.6,
            ),
            LineKind::BulletItem { indent, .. } => (
                Font::ui(body),
                1.0,
                1.5,
                *indent as f32 * 8.0 + 20.0,
                1.55,
            ),
            LineKind::TaskItem { indent, .. } => (
                Font::ui(body),
                1.0,
                1.5,
                *indent as f32 * 8.0 + 24.0,
                1.55,
            ),
            LineKind::OrderedItem { indent, .. } => (
                Font::ui(body),
                1.0,
                1.5,
                *indent as f32 * 8.0 + 26.0,
                1.55,
            ),
            LineKind::CodeFence { opening, .. } | LineKind::MathFence { opening, .. } => {
                if *opening {
                    (Font::mono(code), 5.0, 0.0, 10.0, 1.35)
                } else {
                    (Font::mono(code), 0.0, 5.0, 10.0, 1.2)
                }
            }
            LineKind::CodeBlockLine { .. } | LineKind::MathBlockLine { .. } => {
                (Font::mono(code), 0.0, 0.0, 10.0, 1.48)
            }
            LineKind::SingleLineMath { .. } => (Font::mono(12.5 * z), 4.0, 4.0, 0.0, 1.4),
            LineKind::TableRow { .. } => (Font::mono(code), 0.0, 0.0, 8.0, 1.5),
            LineKind::Image { .. } => (Font::mono(12.5 * z), 4.0, 4.0, 0.0, 1.4),
            LineKind::Rule => (Font::ui(12.0), 6.0, 6.0, 0.0, 1.2),
            LineKind::Paragraph => (Font::ui(body), 1.0, 2.0, 0.0, 1.6),
        }
    }

    fn is_line_active(&self, line_idx: usize, caret_line: usize, sel: &Range<usize>) -> bool {
        if line_idx == caret_line {
            return true;
        }
        if sel.start < sel.end {
            let range = self.buffer.line_content_byte_range(line_idx);
            return sel.start <= range.end && sel.end >= range.start;
        }
        false
    }

    fn caret_is_on_row(&self, row: &VisualRow, caret_col: usize) -> bool {
        if row.is_first_of_line && caret_col < row.byte_range.start {
            return true;
        }
        caret_col >= row.byte_range.start
            && caret_col <= row.byte_range.end
            && (caret_col < row.byte_range.end || self.is_last_row_of_line(row))
    }

    fn is_last_row_of_line(&self, row: &VisualRow) -> bool {
        let line_len = self.layout.line_texts[row.line_idx].len();
        row.byte_range.end >= line_len
    }

    fn hit_test(&self, fonts: &FontSystem, local_x: f32, local_y: f32) -> usize {
        if self.layout.rows.is_empty() {
            return 0;
        }
        let doc_y = local_y + self.scroll_y;
        let row = self
            .layout
            .rows
            .iter()
            .filter(|r| r.height > 0.0)
            .find(|r| doc_y < r.y + r.height)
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
            let mut cell_x = self.layout.content_x;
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
                let text_start_x = aligned_cell_x(hit_cell_x, hit_col_w, raw_w, align);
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
            let local_caret = if row.line_idx == caret_line && caret_col >= row.byte_range.start {
                Some(caret_col.saturating_sub(row.byte_range.start).min(slice.len()))
            } else {
                None
            };
            let runs = build_row_runs(slice, row.font, local_caret, None);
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

    fn compute_ime_caret_rect(&self, fonts: &FontSystem) -> Option<Rect> {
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
            let cell_x: f32 =
                self.layout.content_x + col_widths.iter().take(cell.col_idx).sum::<f32>();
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
            let draw_x = aligned_cell_x(
                cell_x,
                col_w,
                fonts.measure(cell_font, raw_cell) + pre_w,
                align,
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
            let runs = build_row_runs(slice, row.font, Some(local_caret), None);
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

    fn scroll_caret_into_view(&mut self) {
        let Some((row, _)) = self.find_caret_row() else {
            return;
        };
        let view_h = self.viewport_size.1.max(100.0);
        let margin = 52.0;
        let row_top = row.y;
        let row_bottom = row.y + row.height;

        if row_top < self.scroll_y + margin {
            self.scroll_y = (row_top - margin).max(0.0);
        } else if row_bottom > self.scroll_y + view_h - margin {
            self.scroll_y = (row_bottom - view_h + margin).min(self.max_scroll());
        }
    }

    fn max_scroll(&self) -> f32 {
        (self.layout.total_height - self.viewport_size.1).max(0.0)
    }

    fn bump_paint(&mut self) {
        self.paint_revision = self.paint_revision.wrapping_add(1);
    }

    fn clamp_caret_past_prefix(&mut self) {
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

/// Builds the unified visual runs for one wrapped Live Preview row:
/// - Spans the caret/selection is NOT touching render cleanly without delimiters.
/// - ONLY the specific span the caret or selection touches reveals its Markdown delimiters.
fn build_row_runs(
    slice: &str,
    base_font: Font,
    local_caret: Option<usize>,
    local_sel: Option<&Range<usize>>,
) -> Vec<RenderRun> {
    let spans = parse_inline_spans(slice);
    let mut runs = Vec::with_capacity(spans.len() * 2);

    for span in spans {
        if span.style.is_plain() {
            runs.push(RenderRun {
                slice_range: span.full_range,
                display_override: None,
                font: base_font,
                style: InlineStyle::default(),
                is_marker: false,
                pad_left: 0.0,
                pad_right: 0.0,
                target: None,
            });
            continue;
        }

        let caret_touches = local_caret
            .is_some_and(|c| c >= span.full_range.start && c <= span.full_range.end);
        let sel_touches = local_sel
            .is_some_and(|s| s.start < span.full_range.end && s.end > span.full_range.start);
        let expanded = caret_touches || sel_touches;

        let font = if span.style.math && expanded {
            Font::mono((base_font.size - 1.5).max(12.0))
        } else {
            styled_font(base_font, span.style)
        };
        let pill_pad = if span.style.code {
            5.0
        } else if span.style.highlight || span.style.wikilink || (span.style.math && !expanded) {
            3.0
        } else {
            0.0
        };

        if expanded {
            if span.full_range.start < span.inner_range.start {
                runs.push(RenderRun {
                    slice_range: span.full_range.start..span.inner_range.start,
                    display_override: None,
                    font: base_font,
                    style: InlineStyle::default(),
                    is_marker: true,
                    pad_left: 0.0,
                    pad_right: 0.0,
                    target: None,
                });
            }
            runs.push(RenderRun {
                slice_range: span.inner_range.clone(),
                display_override: None,
                font,
                style: span.style,
                is_marker: false,
                pad_left: pill_pad,
                pad_right: pill_pad,
                target: span.target.clone(),
            });
            if span.inner_range.end < span.full_range.end {
                runs.push(RenderRun {
                    slice_range: span.inner_range.end..span.full_range.end,
                    display_override: None,
                    font: base_font,
                    style: InlineStyle::default(),
                    is_marker: true,
                    pad_left: 0.0,
                    pad_right: 0.0,
                    target: None,
                });
            }
        } else {
            let display_override = if span.style.math {
                Some(span.text)
            } else {
                None
            };
            runs.push(RenderRun {
                slice_range: span.inner_range,
                display_override,
                font,
                style: span.style,
                is_marker: false,
                pad_left: pill_pad,
                pad_right: pill_pad,
                target: span.target,
            });
        }
    }

    runs
}

fn styled_font(base: Font, style: InlineStyle) -> Font {
    if style.code {
        return Font::mono((base.size - 1.5).max(12.0));
    }
    if style.math {
        return Font::new(FontKind::Math, base.size + 0.5);
    }
    let mut font = base;
    if style.bold {
        font = font.bold();
    }
    if style.italic {
        font = font.italic();
    }
    font
}

fn callout_accent_color(kind: CalloutKind, theme: Theme) -> Color {
    match kind {
        CalloutKind::Note => theme.accent,
        CalloutKind::Tip => theme.success,
        CalloutKind::Important => Color::hex(0xa855f7),
        CalloutKind::Warning => theme.warning,
        CalloutKind::Caution => theme.danger,
    }
}

fn collect_special_blocks(kinds: &[LineKind]) -> Vec<SpecialBlockRange> {
    let mut blocks = Vec::new();
    let mut i = 0usize;
    while i < kinds.len() {
        match &kinds[i] {
            LineKind::CodeFence {
                opening: true,
                lang,
            } if lang.eq_ignore_ascii_case("mermaid") => {
                let mut end = i + 1;
                while end < kinds.len() {
                    if matches!(kinds[end], LineKind::CodeFence { opening: false, .. }) {
                        blocks.push(SpecialBlockRange {
                            open_line: i,
                            close_line: end,
                        });
                        break;
                    }
                    end += 1;
                }
                i = end + 1;
            }
            LineKind::MathFence {
                opening: true,
                block_id,
            } => {
                let id = *block_id;
                let mut end = i + 1;
                while end < kinds.len() {
                    if matches!(
                        kinds[end],
                        LineKind::MathFence {
                            opening: false,
                            block_id
                        } if block_id == id
                    ) {
                        blocks.push(SpecialBlockRange {
                            open_line: i,
                            close_line: end,
                        });
                        break;
                    }
                    end += 1;
                }
                i = end + 1;
            }
            _ => i += 1,
        }
    }
    blocks
}

fn measure_multiline_math_height(fonts: &FontSystem, expr: &str) -> f32 {
    let lines: Vec<&str> = expr
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if lines.is_empty() {
        return 38.0;
    }
    lines
        .iter()
        .map(|l| measure_display_math(fonts, l).1)
        .sum::<f32>()
        .max(40.0)
}

fn aligned_cell_x(cell_x: f32, col_w: f32, content_w: f32, align: TableAlign) -> f32 {
    let avail_w = (col_w - TABLE_CELL_PAD_X * 2.0).max(0.0);
    match align {
        TableAlign::Left => cell_x + TABLE_CELL_PAD_X,
        TableAlign::Center => cell_x + TABLE_CELL_PAD_X + ((avail_w - content_w) * 0.5).max(0.0),
        TableAlign::Right => cell_x + TABLE_CELL_PAD_X + (avail_w - content_w).max(0.0),
    }
}

fn measure_inline_spans(frame: &mut Frame<'_>, base_font: Font, spans: &[InlineSpan]) -> f32 {
    let mut total = 0.0;
    for span in spans {
        let font = styled_font(base_font, span.style);
        if span.style.code {
            total += frame.measure(font, &span.text) + 10.0;
        } else {
            total += frame.measure(font, &span.text);
        }
    }
    total
}

fn compute_table_column_widths(
    fonts: &FontSystem,
    kinds: &[LineKind],
    content_w: f32,
) -> HashMap<usize, Vec<f32>> {
    let mut natural: HashMap<usize, Vec<f32>> = HashMap::new();
    let header_font = Font::ui(TABLE_FONT_SIZE).bold();
    let body_font = Font::ui(TABLE_FONT_SIZE);

    for kind in kinds {
        if let LineKind::TableRow {
            table_id,
            role,
            cells,
            ..
        } = kind
        {
            if *role == TableRowKind::Separator {
                continue;
            }
            let font = if *role == TableRowKind::Header {
                header_font
            } else {
                body_font
            };
            let entry = natural
                .entry(*table_id)
                .or_insert_with(|| vec![64.0; cells.len()]);
            if entry.len() < cells.len() {
                entry.resize(cells.len(), 64.0);
            }
            for (i, cell) in cells.iter().enumerate() {
                let plain: String = parse_inline_spans(&cell.text)
                    .into_iter()
                    .map(|s| s.text)
                    .collect();
                let w = fonts.measure(font, &plain) + TABLE_CELL_PAD_X * 2.0 + 14.0;
                if w > entry[i] {
                    entry[i] = w;
                }
            }
        }
    }

    for widths in natural.values_mut() {
        let sum: f32 = widths.iter().sum();
        if sum <= 0.0 {
            continue;
        }
        let target = content_w.max(200.0);
        if sum > target {
            let scale = target / sum;
            for w in widths.iter_mut() {
                *w = (*w * scale).max(52.0);
            }
        } else {
            let extra_per_col = (target - sum) / widths.len() as f32;
            for w in widths.iter_mut() {
                *w += extra_per_col;
            }
        }
    }

    natural
}

fn wrap_line(
    fonts: &FontSystem,
    font: Font,
    text: &str,
    start_byte: usize,
    max_width: f32,
) -> Vec<Range<usize>> {
    let start_byte = start_byte.min(text.len());
    let content = &text[start_byte..];
    if content.is_empty() || (content.len() <= 512 && fonts.measure(font, content) <= max_width) {
        return std::iter::once(start_byte..text.len()).collect();
    }

    // Build character byte-offset table ONCE for the entire line.
    let mut char_offsets: Vec<usize> = content.char_indices().map(|(i, _)| start_byte + i).collect();
    char_offsets.push(text.len());
    let total_chars = char_offsets.len() - 1;

    let mut ranges = Vec::new();
    let mut ci = 0usize;
    let est_chars = ((max_width / (font.size * 0.52).max(4.0)) as usize).clamp(8, 128);

    while ci < total_chars {
        let row_start = char_offsets[ci];
        let remaining_chars = total_chars - ci;

        // If the remaining tail is short enough to possibly fit on one row, check once.
        if remaining_chars <= est_chars * 2
            && fonts.measure(font, &text[row_start..text.len()]) <= max_width
        {
            ranges.push(row_start..text.len());
            break;
        }

        // Exponential (galloping) search to bracket the line break locally without ever
        // measuring the entire rest of a 40,000-char line!
        let mut lo = ci + 1;
        let mut hi = (ci + est_chars).min(total_chars);
        while hi < total_chars
            && fonts.measure(font, &text[row_start..char_offsets[hi]]) <= max_width
        {
            lo = hi;
            hi = (ci + (hi - ci) * 2).min(total_chars);
        }
        if hi == total_chars
            && fonts.measure(font, &text[row_start..char_offsets[hi]]) <= max_width
        {
            ranges.push(row_start..text.len());
            break;
        }

        // Binary search strictly within `[lo, hi]`.
        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            if fonts.measure(font, &text[row_start..char_offsets[mid]]) <= max_width {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }

        let mut break_ci = lo.max(ci + 1);
        let break_byte = char_offsets[break_ci];
        let segment = &text[row_start..break_byte];

        // Prefer breaking on an ASCII space near the break point (for English prose).
        if let Some(space_rel) = segment.rfind(' ')
            && space_rel > 0
            && (segment.len() - space_rel) < 24
        {
            let target_byte = row_start + space_rel + 1;
            if let Ok(found_ci) = char_offsets[ci..=break_ci].binary_search(&target_byte) {
                break_ci = ci + found_ci;
            }
        } else if break_ci < total_chars
            && break_ci > ci + 1
            && let Some(next_ch) = text[char_offsets[break_ci]..].chars().next()
            && is_cjk_line_start_forbidden(next_ch)
        {
            // CJK Kinsoku: avoid starting a wrapped line with closing punctuation (`。`, `，`, `、`, etc.).
            break_ci -= 1;
        }

        let row_end = char_offsets[break_ci];
        ranges.push(row_start..row_end);
        ci = break_ci;
    }

    if ranges.is_empty() {
        ranges.push(start_byte..text.len());
    }
    ranges
}

fn is_cjk_line_start_forbidden(ch: char) -> bool {
    matches!(
        ch,
        '。' | '，' | '、' | '；' | '：' | '！' | '？' | '）' | '】' | '》' | '」' | '』' | '”' | '’'
            | '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']'
    )
}
