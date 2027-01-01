mod inline;
mod input;
mod layout;
mod paint;
mod table;

use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use cpui::{CursorIcon, Font, Key, Rect, Response, Sizing, Ui};

use crate::buffer::DocumentBuffer;
use crate::config::ImageLinkStyle;
use crate::i18n::Locale;
use crate::images::ImageStore;
use crate::markdown::{
    InlineStyle, LineKind, OutlineItem, TableBlock, TableRowKind, extract_outline,
    line_prefix_bytes,
};
use crate::math::MathNode;
use crate::mermaid::PreparedMermaid;
use crate::theme::{BuiltinTheme, ColumnWidth, LineSpacing, ThemeSpec, TypographyConfig};
use crate::ui::NoticeKind;

use self::table::{
    TableAction, TableCellCoord, TableDragMode, TableHandle, TableMetrics, TableRangeSelection,
    TableRowRenderCache,
};

pub const EDITOR_AREA_TAG: u32 = 1;

const TOP_PADDING: f32 = 36.0;
const BOTTOM_PADDING: f32 = 160.0;
const SOURCE_GUTTER_WIDTH: f32 = 52.0;
const HORIZONTAL_MARGIN: f32 = 52.0;
const BODY_FONT_SIZE: f32 = 15.0;
const SOURCE_FONT_SIZE: f32 = 13.5;
const CODE_FONT_SIZE: f32 = 13.0;
const IMAGE_MAX_HEIGHT: f32 = 640.0;
const IMAGE_SOURCE_BAR_H: f32 = 26.0;
const IMAGE_PLACEHOLDER_H: f32 = 44.0;
const MATH_SOURCE_BAR_H: f32 = 26.0;
const MERMAID_HEADER_H: f32 = 26.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkTarget {
    Wiki(String),
    Link(String),
}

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
    parsed_lines: Vec<Vec<MathNode>>,
    formula_h: f32,
    single_line: bool,
}

#[derive(Debug, Clone)]
struct MermaidVisual {
    prepared: PreparedMermaid,
    diagram_h: f32,
}

#[derive(Debug, Clone)]
enum SpecialVisual {
    Image(ImageDisplay),
    DisplayMath(DisplayMathVisual),
    Mermaid(MermaidVisual),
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
    /// Pre-parsed and pre-measured table row cache (`None` for non-table rows).
    table_row: Option<Box<TableRowRenderCache>>,
    /// Boxed special visual payload (standalone image, display math card, or Mermaid diagram)
    /// so ordinary text rows stay compact and cache-friendly.
    special: Option<Box<SpecialVisual>>,
}

impl VisualRow {
    fn image(&self) -> Option<&ImageDisplay> {
        match self.special.as_deref() {
            Some(SpecialVisual::Image(img)) => Some(img),
            _ => None,
        }
    }

    fn display_math(&self) -> Option<&DisplayMathVisual> {
        match self.special.as_deref() {
            Some(SpecialVisual::DisplayMath(math)) => Some(math),
            _ => None,
        }
    }

    fn mermaid(&self) -> Option<&MermaidVisual> {
        match self.special.as_deref() {
            Some(SpecialVisual::Mermaid(mermaid)) => Some(mermaid),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub(super) struct ActiveTableCell {
    pub table_id: usize,
    pub line_idx: usize,
    pub col_idx: usize,
    pub role: TableRowKind,
    pub content_range: Range<usize>,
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

#[derive(Debug, Clone, PartialEq)]
pub(super) struct CodeBlockMetrics {
    pub open_line: usize,
    pub close_line: usize,
    pub has_closing_fence: bool,
    pub lang: String,
    pub max_line_w: f32,
    pub gutter_w: f32,
    pub viewport_w: f32,
    pub top_y: f32,
    pub bottom_y: f32,
    pub header_h: f32,
    /// 按块内正文行保存入行状态，块前增删行时无需搬移。
    line_states: Vec<crate::syntax::HighlightState>,
    /// 仅横向滚动时记录每行宽度。
    line_widths: Vec<f32>,
}

impl CodeBlockMetrics {
    pub fn max_scroll_x(&self) -> f32 {
        if self.max_line_w > self.viewport_w {
            self.max_line_w - self.viewport_w + 20.0
        } else {
            0.0
        }
    }
}

#[derive(Debug, Clone)]
struct LayoutCache {
    doc_id: u64,
    doc_version: u64,
    mode: EditorMode,
    viewport_w: f32,
    scale_factor: f32,
    font_scale: f32,
    column_width: ColumnWidth,
    line_spacing: LineSpacing,
    code_block_style: crate::theme::CodeBlockStyle,
    code_word_wrap: bool,
    code_line_numbers: bool,
    font_rev: u64,
    active_special_block: Option<usize>,
    special_blocks: Vec<SpecialBlockRange>,
    content_x: f32,
    content_w: f32,
    total_height: f32,
    line_kinds: Vec<LineKind>,
    line_texts: Vec<String>,
    tables: Vec<TableBlock>,
    table_metrics: Vec<TableMetrics>,
    code_blocks: Vec<CodeBlockMetrics>,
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
            column_width: ColumnWidth::Standard,
            line_spacing: LineSpacing::Comfortable,
            code_block_style: crate::theme::CodeBlockStyle::MacWindow,
            code_word_wrap: false,
            code_line_numbers: false,
            font_rev: 0,
            active_special_block: None,
            special_blocks: Vec::new(),
            content_x: HORIZONTAL_MARGIN,
            content_w: 600.0,
            total_height: 0.0,
            line_kinds: Vec::new(),
            line_texts: Vec::new(),
            tables: Vec::new(),
            table_metrics: Vec::new(),
            code_blocks: Vec::new(),
            rows: Vec::new(),
            line_first_row: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HScrollTarget {
    CodeBlock { open_line: usize },
    Table { table_id: usize },
}

#[derive(Debug, Clone, Copy)]
pub(super) struct HScrollGeom {
    pub track_x: f32,
    pub track_y: f32,
    pub track_w: f32,
    pub thumb_x: f32,
    pub thumb_w: f32,
    pub max_scroll: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum PointerDrag {
    None,
    /// Standard text selection; tracks starting table cell so dragging across a cell border
    /// seamlessly upgrades to rectangular table range selection.
    Selecting {
        table_anchor: Option<TableCellCoord>,
    },
    /// Dragging a rectangular range of cells, rows, or columns inside a visual table.
    TableRect {
        table_id: usize,
        mode: TableDragMode,
    },
    /// Dragging the horizontal scrollbar thumb of an overflowing code block or wide table.
    HorizontalScroll {
        target: HScrollTarget,
        grab_offset: f32,
    },
    /// Press was handled by an inline control (Copy button, table toolbar, checkbox, WikiLink);
    /// suppress drag-selection until pointer release.
    ConsumedByControl,
}

#[derive(Debug, Clone, PartialEq)]
struct ImeCaretCacheKey {
    doc_id: u64,
    doc_version: u64,
    mode: EditorMode,
    caret: usize,
    scroll_y_bits: u32,
    code_scroll_x_bits: u32,
    viewport_w_bits: u32,
    font_scale_bits: u32,
    preedit: String,
    preedit_cursor: Option<Range<usize>>,
    table_sel: Option<TableRangeSelection>,
    virtual_cell: Option<(u64, usize, usize)>,
}

pub struct EditorView {
    pub buffer: DocumentBuffer,
    pub mode: EditorMode,
    pub scroll_y: f32,
    locale: Locale,
    font_scale: f32,
    outline_version: u64,
    outline: Arc<[OutlineItem]>,
    outline_due: Option<Instant>,
    layout: LayoutCache,
    images: ImageStore,
    current_file: Option<PathBuf>,
    workspace_dir: Option<PathBuf>,
    pending_link: Option<LinkTarget>,
    pending_notice: Option<(String, NoticeKind)>,
    preedit: String,
    preedit_cursor: Option<Range<usize>>,
    focused: bool,
    pointer_drag: PointerDrag,
    table_selection: Option<TableRangeSelection>,
    /// Version, line and destination column for an unmaterialized trailing cell.
    virtual_cell: Option<(u64, usize, usize)>,
    last_table_focus: Option<(usize, usize, usize)>,
    #[cfg(test)]
    full_layout_passes: usize,
    hovered_table_action: Option<TableAction>,
    hovered_table_handle: Option<TableHandle>,
    hovered_table_row: Option<(usize, usize)>,
    hovered_link: Option<LinkTarget>,
    hovered_copy_fence: Option<usize>,
    hovered_hscroll: Option<(HScrollTarget, bool)>,
    copied_fence: Option<(usize, Instant)>,
    pending_copy_text: Option<String>,
    search_matches: Arc<[Range<usize>]>,
    active_search_match: Option<usize>,
    theme_spec: ThemeSpec,
    typography: TypographyConfig,
    viewport_size: (f32, f32),
    paint_revision: u64,
    need_scroll_to_caret: bool,
    pending_scroll_anchor: Option<(usize, usize, f32)>,
    request_initial_focus: bool,
    recent_wraps: Vec<layout::WrapCache>,
    preferred_x: Option<f32>,
    pending_jump_line: Option<usize>,
    ime_caret_cache: Option<(ImeCaretCacheKey, Option<Rect>)>,
    /// Per-code-block horizontal scroll offsets (keyed by opening fence line index).
    code_scroll_x: HashMap<usize, f32>,
    image_link_style: ImageLinkStyle,
}

impl EditorView {
    pub fn new(initial_text: &str, locale: Locale) -> Self {
        let buffer = DocumentBuffer::new(initial_text);
        let outline: Arc<[OutlineItem]> = extract_outline(&buffer.text()).into();
        let outline_version = buffer.version();
        Self {
            buffer,
            mode: EditorMode::LivePreview,
            scroll_y: 0.0,
            locale,
            font_scale: 1.0,
            outline_version,
            outline,
            outline_due: None,
            layout: LayoutCache::default(),
            images: ImageStore::default(),
            current_file: None,
            workspace_dir: None,
            pending_link: None,
            pending_notice: None,
            preedit: String::new(),
            preedit_cursor: None,
            focused: false,
            pointer_drag: PointerDrag::None,
            table_selection: None,
            virtual_cell: None,
            last_table_focus: None,
            #[cfg(test)]
            full_layout_passes: 0,
            hovered_table_action: None,
            hovered_table_handle: None,
            hovered_table_row: None,
            hovered_link: None,
            hovered_copy_fence: None,
            hovered_hscroll: None,
            copied_fence: None,
            pending_copy_text: None,
            search_matches: Arc::default(),
            active_search_match: None,
            theme_spec: BuiltinTheme::Paper.spec(),
            typography: TypographyConfig::default(),
            viewport_size: (800.0, 600.0),
            paint_revision: 1,
            need_scroll_to_caret: false,
            pending_scroll_anchor: None,
            request_initial_focus: true,
            recent_wraps: Vec::new(),
            preferred_x: None,
            pending_jump_line: None,
            ime_caret_cache: None,
            code_scroll_x: HashMap::new(),
            image_link_style: ImageLinkStyle::Markdown,
        }
    }

    /// 目录由配置入口规范化，变更时同时刷新路径缓存和已排版的图片。
    pub fn set_image_preferences(&mut self, folder: &str, style: ImageLinkStyle) {
        if self.images.extra_folder != folder {
            folder.clone_into(&mut self.images.extra_folder);
            self.refresh_image_paths();
        }
        self.image_link_style = style;
    }

    /// 按偏好生成 Markdown 或双链图片引用。
    pub(super) fn format_image_snippet(&self, rel_path: &str, line_non_empty: bool) -> String {
        let is_relative = !Path::new(rel_path).is_absolute();
        let body = if self.image_link_style == ImageLinkStyle::WikiLink && is_relative {
            let standard_parent = matches!(
                Path::new(rel_path).parent().and_then(|p| p.to_str()),
                None | Some("" | "." | "assets" | "attachments" | "images" | "media" | "Pasted")
            );
            let target = if standard_parent {
                Path::new(rel_path)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or(rel_path)
            } else {
                rel_path
            };
            format!("![[{target}]]")
        } else {
            let target = if rel_path.contains([' ', '(', ')']) {
                format!("<{rel_path}>")
            } else {
                rel_path.to_owned()
            };
            format!("![]({target})")
        };
        if line_non_empty {
            format!("\n{body}\n")
        } else {
            format!("{body}\n")
        }
    }

    pub fn request_focus(&mut self) {
        self.request_initial_focus = true;
    }

    pub fn is_focused(&self) -> bool {
        self.focused
    }

    pub fn set_locale(&mut self, locale: Locale) {
        if self.locale != locale {
            self.locale = locale;
            self.bump_paint();
        }
    }

    pub fn set_theme_spec(&mut self, spec: ThemeSpec) {
        if self.theme_spec != spec {
            self.theme_spec = spec;
            self.bump_paint();
        }
    }

    pub fn set_typography(&mut self, typography: TypographyConfig) {
        if self.typography != typography {
            if self.typography.column_width != typography.column_width
                || self.typography.line_spacing != typography.line_spacing
                || self.typography.code_word_wrap != typography.code_word_wrap
                || self.typography.code_line_numbers != typography.code_line_numbers
            {
                self.pending_scroll_anchor = self.scroll_anchor();
            }
            if typography.code_word_wrap {
                self.code_scroll_x.clear();
            }
            self.typography = typography;
            if self.typography.typewriter_mode {
                self.need_scroll_to_caret = true;
            }
            self.bump_paint();
        }
    }

    pub fn font_scale(&self) -> f32 {
        self.font_scale
    }

    pub fn set_font_scale(&mut self, scale: f32) {
        let clamped = scale.clamp(0.8, 1.5);
        if (clamped - self.font_scale).abs() > 0.005 {
            self.pending_scroll_anchor = self.scroll_anchor();
            self.font_scale = clamped;
            self.bump_paint();
        }
    }

    /// 记录视口顶部所见的原文字节和行内偏移，切模式和缩放时保持阅读位置。
    fn scroll_anchor(&self) -> Option<(usize, usize, f32)> {
        if self.layout.doc_id != self.buffer.doc_id() || self.layout.doc_version != self.buffer.version() {
            return None;
        }
        let start = self.first_visible_row_idx(self.scroll_y);
        self.layout.rows[start..].iter()
            .find(|r| r.height > 0.0 && r.y + r.height > self.scroll_y)
            .map(|r| (r.line_idx, r.byte_range.start, r.y - self.scroll_y))
    }

    pub fn adjust_font_scale(&mut self, delta: f32) -> u32 {
        let next = ((self.font_scale + delta) * 10.0).round() / 10.0;
        let clamped = next.clamp(0.8, 1.5);
        if (clamped - self.font_scale).abs() > 0.005 {
            self.pending_scroll_anchor = self.scroll_anchor();
            self.font_scale = clamped;
            self.bump_paint();
        }
        (self.font_scale * 100.0).round() as u32
    }

    pub fn reset_font_scale(&mut self) -> u32 {
        if (self.font_scale - 1.0).abs() > 0.005 {
            self.pending_scroll_anchor = self.scroll_anchor();
            self.font_scale = 1.0;
            self.bump_paint();
        }
        100
    }

    pub fn set_search_highlights(&mut self, matches: Arc<[Range<usize>]>, active: Option<usize>) {
        if self.active_search_match != active || (!Arc::ptr_eq(&self.search_matches, &matches) && !(self.search_matches.is_empty() && matches.is_empty())) {
            self.search_matches = matches;
            self.active_search_match = active;
            self.bump_paint();
        }
    }

    pub fn reveal_byte_range(&mut self, range: Range<usize>) {
        self.preferred_x = None;
        self.pending_jump_line = None;
        self.pending_scroll_anchor = None;
        self.table_selection = None;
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
            if self.layout.doc_id == self.buffer.doc_id() {
                self.layout.doc_version = 0;
            }
            self.bump_paint();
        }
    }

    pub fn take_pending_link(&mut self) -> Option<LinkTarget> {
        self.pending_link.take()
    }

    pub fn take_pending_notice(&mut self) -> Option<(String, NoticeKind)> {
        self.pending_notice.take()
    }

    pub(super) fn set_notice(&mut self, text: impl Into<String>, kind: NoticeKind) {
        self.pending_notice = Some((text.into(), kind));
    }

    /// Inserts a Markdown image link for a local file path dropped onto the editor.
    /// Copies external images into `./assets/` next to the active document when possible.
    pub fn insert_dropped_image(&mut self, path: &Path) {
        let rel_path = match std::fs::read(path) {
            Ok(bytes) => {
                let base_dir = self
                    .current_file
                    .as_deref()
                    .and_then(|p| p.parent())
                    .or(self.workspace_dir.as_deref());
                let direct_rel = base_dir
                    .and_then(|dir| path.strip_prefix(dir).ok())
                    .map(|rel| rel.to_string_lossy().replace('\\', "/"));
                if let Some(rel) = direct_rel {
                    rel
                } else {
                    let ext = path
                        .extension()
                        .and_then(|e| e.to_str())
                        .unwrap_or("png");
                    match crate::images::save_pasted_image_bytes(
                        &bytes,
                        ext,
                        self.current_file.as_deref(),
                        self.workspace_dir.as_deref(),
                        &self.images.extra_folder,
                    ) {
                        Ok((_, rel)) => rel,
                        Err(err) => {
                            self.set_notice(err, NoticeKind::Error);
                            return;
                        }
                    }
                }
            }
            Err(err) => {
                self.set_notice(
                    format!("{}{err}", self.locale.strings().err_open_failed),
                    NoticeKind::Error,
                );
                return;
            }
        };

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
        self.need_scroll_to_caret = true;
        self.bump_paint();
    }

    /// Reloads document text from disk while preserving scroll position, undo history, and clamping caret.
    pub fn reload_preserving_view(&mut self, text: &str) {
        self.images.clear_resolution_cache();
        let prev_scroll = self.scroll_y;
        self.buffer.reload_from_disk(text);
        self.scroll_y = prev_scroll;
        self.table_selection = None;
        self.virtual_cell = None;
        self.preedit.clear();
        self.preedit_cursor = None;
        self.outline_version = 0;
        self.preferred_x = None;
        self.pending_jump_line = None;
        self.pending_scroll_anchor = None;
        self.need_scroll_to_caret = false;
        self.ime_caret_cache = None;
        self.bump_paint();
    }

    pub fn load_text(&mut self, text: &str) {
        self.buffer = DocumentBuffer::new(text);
        self.code_scroll_x.clear();
        self.scroll_y = 0.0;
        self.table_selection = None;
        self.virtual_cell = None;
        self.preedit.clear();
        self.preedit_cursor = None;
        self.outline_version = 0;
        self.preferred_x = None;
        self.pending_jump_line = None;
        self.pending_scroll_anchor = None;
        self.need_scroll_to_caret = false;
        self.bump_paint();
    }

    /// Mounts an existing `DocumentBuffer` (with its undo history, caret, mode, and scroll offset)
    /// into the editor and returns the previously mounted tab's state in O(1).
    pub fn swap_document(
        &mut self,
        buffer: DocumentBuffer,
        mode: EditorMode,
        scroll_y: f32,
    ) -> (DocumentBuffer, EditorMode, f32) {
        let prev_buffer = std::mem::replace(&mut self.buffer, buffer);
        let prev_mode = std::mem::replace(&mut self.mode, mode);
        let prev_scroll = std::mem::replace(&mut self.scroll_y, scroll_y);
        self.table_selection = None;
        self.virtual_cell = None;
        self.preedit.clear();
        self.preedit_cursor = None;
        self.outline_version = 0;
        self.preferred_x = None;
        self.pending_jump_line = None;
        self.pending_scroll_anchor = None;
        self.need_scroll_to_caret = false;
        self.search_matches = Arc::default();
        self.active_search_match = None;
        self.code_scroll_x.clear();
        self.bump_paint();
        (prev_buffer, prev_mode, prev_scroll)
    }

    /// Ensures the active document's outline is fresh without requiring a layout pass.
    pub fn jump_to_line_and_select(&mut self, line_idx: usize, byte_start_in_line: usize, byte_len: usize) {
        self.jump_to_line(line_idx);
        let clamped = line_idx.min(self.buffer.line_count().saturating_sub(1));
        let range = self.buffer.line_content_byte_range(clamped);
        if byte_len > 0 && byte_start_in_line + byte_len <= range.len() {
            let s = range.start + byte_start_in_line;
            let e = s + byte_len;
            self.buffer.set_selection(s, e);
            self.pending_jump_line = None;
            self.need_scroll_to_caret = true;
            self.bump_paint();
        }
    }

    pub fn set_mode(&mut self, mode: EditorMode) {
        if self.mode != mode {
            self.pending_scroll_anchor = self.scroll_anchor();
            self.preferred_x = None;
            self.mode = mode;
            self.virtual_cell = None;
            self.table_selection = None;
            self.need_scroll_to_caret = false;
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
        self.table_selection = None;
        if self.virtual_cell.is_none() || !self.insert_in_virtual_cell(&marker.repeat(2), marker.len()) {
            self.buffer.toggle_inline_wrap(marker);
        }
        self.need_scroll_to_caret = true;
        self.bump_paint();
    }

    pub fn insert_link(&mut self) {
        self.table_selection = None;
        use crate::buffer::EMPTY_LINK;
        if !self.insert_in_virtual_cell(EMPTY_LINK, EMPTY_LINK.len() - 1) {
            self.buffer.insert_link();
        }
        self.need_scroll_to_caret = true;
        self.bump_paint();
    }

    /// The layout already has the parser's boundaries. A command delivered
    /// before the next frame must resolve against the current text instead.
    fn setext_at_caret(&mut self) -> Option<(usize, usize, u8)> {
        let (line, _) = self.buffer.byte_to_line_col(self.buffer.caret());
        if self.layout.doc_id != self.buffer.doc_id() || self.layout.doc_version != self.buffer.version() {
            let outline = self.outline_arc();
            let i = outline.partition_point(|item| item.end_line < line);
            let item = outline.get(i)?;
            return (item.line <= line && item.end_line > item.line
                && crate::markdown::is_setext_marker(&self.buffer.line_text(item.end_line)))
                .then_some((item.line, item.end_line, item.level));
        }
        let kinds = &self.layout.line_kinds;
        let title = if matches!(kinds[line], LineKind::Rule) { line.checked_sub(1)? } else { line };
        let LineKind::Heading { level, prefix_bytes: 0 } = kinds[title] else { return None };
        let mut first = title;
        while first > 0 && kinds[first - 1].is_setext_title() { first -= 1; }
        let mut marker = title + 1;
        while kinds.get(marker).is_some_and(LineKind::is_setext_title) { marker += 1; }
        (marker < kinds.len()).then_some((first, marker, level))
    }

    pub fn set_heading_level(&mut self, level: u8) {
        if self.mode == EditorMode::LivePreview && self.active_table_cell().is_some() {
            return;
        }
        self.table_selection = None;
        if let Some((first, marker, old)) = self.setext_at_caret() {
            self.buffer.edit_setext(first, marker, old, level);
        } else {
            self.buffer.set_heading_level(level);
        }
        self.need_scroll_to_caret = true;
        self.bump_paint();
    }

    /// 普通行编辑优先复用大纲，仅侧栏请求允许合并大文稿的全量重建。
    fn refresh_outline(&mut self, sidebar: Option<&mut Ui<'_>>) {
        let ver = self.buffer.version();
        if self.outline_version != ver {
            // Fast path: if a single-line edit cannot affect any heading, skip cloning the full
            // document and re-running `pulldown-cmark`.
            if let Some(edit_line) = self.buffer.single_line_edit_since(self.outline_version) {
                // Setext 标题可跨多行，也可能向上扩展到刚输入的段落。ATX 标题后的正文可直接复用大纲。
                let next = self.outline.partition_point(|it| it.end_line < edit_line);
                let touches_existing = self.outline.get(next).is_some_and(|it| {
                    it.line <= edit_line || (it.end_line > it.line && it.line == edit_line + 1)
                });
                if !touches_existing {
                    let prev_fence = self.layout.doc_id == self.buffer.doc_id()
                        && self
                            .layout
                            .line_kinds
                            .get(edit_line)
                            .is_some_and(|k| {
                                matches!(
                                    k,
                                    LineKind::CodeFence { .. } | LineKind::FrontmatterFence { .. }
                                )
                            });
                    let line = self.buffer.line_text(edit_line);
                    let t = line.trim();
                    let unquoted = t.trim_start_matches(['>', ' ', '\t']);
                    let nested = t.trim_start_matches(|ch| matches!(ch, '>' | '-' | '*' | '+' | '0'..='9' | '.' | ')' | ' ' | '\t'));
                    let may_affect_headings = prev_fence
                        || t.starts_with('#')
                        || t.starts_with("``")
                        || t.starts_with("~~")
                        || t == "..."
                        || (!unquoted.is_empty() && unquoted.bytes().all(|b| matches!(b, b'=' | b'-' | b' ' | b'\t')))
                        || (nested.starts_with('#') && nested.trim_start_matches('#').starts_with([' ', '\t']))
                        // 空行变成文字后，下一行原本孤立的下划线可能把它变成标题。
                        || self.buffer.text_snapshot().get_line(edit_line + 1).is_some_and(|next| {
                            let mut chars = next.chars().skip_while(|ch| matches!(ch, ' ' | '\t' | '>'));
                            matches!(chars.next(), Some('=' | '-')) && chars.all(|ch| matches!(ch, '=' | '-' | ' ' | '\t' | '\n'))
                        });
                    if !may_affect_headings {
                        self.outline_version = ver;
                        self.outline_due = None;
                        return;
                    }
                }
            }
            if let Some(ui) = sidebar && self.outline_version != 0 && self.buffer.len_bytes() >= 1024 * 1024 && !ui.input().pressed && !ui.input().released {
                let now = Instant::now();
                let due = *self.outline_due.get_or_insert_with(|| now + Duration::from_millis(120));
                if now < due {
                    ui.request_repaint_after(due - now);
                    return;
                }
            }
            self.outline_due = None;
            self.outline = extract_outline(&self.buffer.text()).into();
            self.outline_version = ver;
        }
    }

    pub fn outline_arc(&mut self) -> Arc<[OutlineItem]> {
        self.refresh_outline(None);
        Arc::clone(&self.outline)
    }

    /// 大文稿连续编辑时合并侧栏刷新，换文稿和点击跳转时立即使用最新大纲。
    pub fn sidebar_outline(&mut self, ui: &mut Ui<'_>) -> (Arc<[OutlineItem]>, Option<usize>) {
        let (caret_line, _) = self.buffer.byte_to_line_col(self.buffer.caret());
        self.refresh_outline(Some(ui));
        let active = self.outline.partition_point(|item| item.line <= caret_line).checked_sub(1);
        (Arc::clone(&self.outline), active)
    }

    pub fn jump_to_line(&mut self, line_idx: usize) {
        self.table_selection = None;
        self.preferred_x = None;
        self.pending_scroll_anchor = None;
        self.need_scroll_to_caret = false;
        let clamped = line_idx.min(self.buffer.line_count().saturating_sub(1));
        let range = self.buffer.line_content_byte_range(clamped);
        // 切换文稿后先定位原文，首帧排版完成后再使用新文稿的前缀和行高。
        if self.layout.doc_id != self.buffer.doc_id() || self.layout.doc_version != self.buffer.version() || self.layout.mode != self.mode {
            self.buffer.set_caret(range.start, false);
            self.pending_jump_line = Some(clamped);
            self.bump_paint();
            return;
        }
        self.pending_jump_line = None;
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
            let target = (row.y - TOP_PADDING).max(0.0);
            self.scroll_y = target.min(self.max_scroll());
        } else {
            self.need_scroll_to_caret = true;
        }
        self.bump_paint();
    }

    #[cfg(test)]
    pub(crate) fn measured_layout(&self) -> (f32, usize) {
        (self.layout.viewport_w, self.full_layout_passes)
    }

    pub fn show(&mut self, ui: &mut Ui<'_>) -> Response {
        // Drain background image decodes and expire transient badges BEFORE submitting
        // `custom_area().revision(self.paint_revision)` so this frame immediately paints them.
        let img_poll = self.images.poll_ready();
        if img_poll.dims_changed {
            self.layout.doc_version = 0;
        }
        if img_poll.arrived {
            self.bump_paint();
        }

        if let Some((_, at)) = self.copied_fence {
            let elapsed = at.elapsed();
            let ttl = Duration::from_millis(1500);
            if elapsed >= ttl {
                self.copied_fence = None;
                self.bump_paint();
            } else {
                ui.request_repaint_after(ttl - elapsed);
            }
        }

        // 订阅父容器实际宽度，分栏变化时 CPUI 会在本帧内重新测量编辑区。
        ui.available_width();
        let submitted_rev = self.paint_revision;
        let response = ui
            .custom_area(EDITOR_AREA_TAG, Sizing::FILL, Sizing::FILL)
            .ime()
            .keys(&[Key::Tab, Key::PageUp, Key::PageDown])
            .opaque()
            .track_pointer()
            .revision(submitted_rev)
            .response();

        if std::mem::take(&mut self.request_initial_focus) {
            ui.focus(&response);
        }

        let rect = response.rect();
        // CPUI first measures the control without a rect. Wait for the resolved
        // viewport instead of shaping the entire document at the fallback width.
        if rect.w <= 1.0 || rect.h <= 1.0 {
            return response;
        }
        if (rect.w - self.viewport_size.0).abs() > 0.5
            || (rect.h - self.viewport_size.1).abs() > 0.5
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

        if let Some(code) = self.pending_copy_text.take() {
            ui.copy_text(code);
        }

        let waker = ui.waker();
        self.ensure_layout(ui.font_system(), ui.scale_factor());
        self.restore_scroll_position();

        // Track hover over floating table toolbar buttons, code Copy buttons, task checkboxes,
        // and Cmd+hover WikiLinks ONLY when the pointer is actually over the editor canvas
        // (prevents bleed-through hover repaints behind open modal dialogs or sidebar).
        let is_hovered = response.hovered();
        let prev_hover = self.hovered_table_action;
        self.hovered_table_action = if is_hovered {
            self.table_toolbar_action_at_pointer(ui, &response)
        } else {
            None
        };
        if prev_hover != self.hovered_table_action {
            self.bump_paint();
        }

        let prev_handle = self.hovered_table_handle;
        self.hovered_table_handle = if is_hovered && self.hovered_table_action.is_none() {
            self.table_handle_at_pointer(ui, &response)
        } else {
            None
        };
        if prev_handle != self.hovered_table_handle {
            self.bump_paint();
        }

        let prev_tbl_row = self.hovered_table_row;
        self.hovered_table_row = if is_hovered {
            self.hovered_table_row_at_pointer(ui, &response)
        } else {
            None
        };
        if prev_tbl_row != self.hovered_table_row {
            self.bump_paint();
        }

        let prev_copy_hover = self.hovered_copy_fence;
        self.hovered_copy_fence = if is_hovered {
            self.copy_fence_at_pointer(ui, &response)
        } else {
            None
        };
        if prev_copy_hover != self.hovered_copy_fence {
            self.bump_paint();
        }

        let prev_hscroll = self.hovered_hscroll;
        self.hovered_hscroll = if is_hovered {
            self.hscroll_at_pointer(ui, &response)
        } else {
            None
        };
        if prev_hscroll != self.hovered_hscroll {
            self.bump_paint();
        }

        self.hovered_link = if is_hovered && ui.input().command {
            self.link_at_pointer(ui, &response)
        } else {
            None
        };

        let dragging_hscroll = matches!(self.pointer_drag, PointerDrag::HorizontalScroll { .. });
        if is_hovered || dragging_hscroll {
            let cursor = if dragging_hscroll {
                CursorIcon::Grabbing
            } else if let Some((_, on_thumb)) = self.hovered_hscroll {
                if on_thumb {
                    CursorIcon::Grab
                } else {
                    CursorIcon::Pointer
                }
            } else if self.hovered_table_action.is_some()
                || self.hovered_table_handle.is_some()
                || self.hovered_copy_fence.is_some()
                || self.hovered_link.is_some()
                || self.is_pointer_on_task_checkbox(ui, &response)
            {
                CursorIcon::Pointer
            } else {
                CursorIcon::Text
            };
            ui.set_cursor(cursor);
        }

        // Smooth trackpad/wheel scrolling when pointer is over the editor, including
        // horizontal scrolling inside overflowing code blocks (trackpad horizontal scroll or Shift+wheel).
        if is_hovered {
            let wheel_y = ui.input().scroll;
            let wheel_x = ui.input().scroll_x;
            let shift = ui.input().shift;
            let mut consumed_y = false;

            let horizontal = if wheel_x.abs() > 0.01 { wheel_x } else if shift { wheel_y } else { 0.0 };
            if self.mode == EditorMode::LivePreview
                && horizontal.abs() > 0.01
                && let Some((_, py)) = ui.pointer()
                && self.scroll_table_at(py - rect.y + self.scroll_y, horizontal)
            {
                consumed_y = wheel_x.abs() <= 0.01;
            } else if self.mode == EditorMode::LivePreview
                && !self.typography.code_word_wrap
                && let Some((px, py)) = ui.pointer()
            {
                let rect = response.rect();
                let doc_y = (py - rect.y) + self.scroll_y;
                let local_x = px - rect.x;
                let card_left = self.layout.content_x - 10.0;
                let card_right = self.layout.content_x + self.layout.content_w + 10.0;
                if local_x >= card_left
                    && local_x <= card_right
                    && let Some(blk) = self.code_block_at_doc_y(doc_y)
                {
                    let open_line = blk.open_line;
                    let max_sx = blk.max_scroll_x();
                    if max_sx > 0.5 {
                        let dx = if wheel_x.abs() > 0.01 {
                            wheel_x
                        } else if shift && wheel_y.abs() > 0.01 {
                            consumed_y = true;
                            wheel_y
                        } else {
                            0.0
                        };
                        if dx.abs() > 0.01 {
                            let cur = self.code_scroll_x.get(&open_line).copied().unwrap_or(0.0);
                            let next = (cur + dx).clamp(0.0, max_sx);
                            if (next - cur).abs() > 0.01 {
                                if next <= 0.01 {
                                    self.code_scroll_x.remove(&open_line);
                                } else {
                                    self.code_scroll_x.insert(open_line, next);
                                }
                                self.bump_paint();
                            }
                        }
                    }
                }
            }

            if !consumed_y && wheel_y.abs() > 0.01 {
                let next = (self.scroll_y + wheel_y).clamp(0.0, self.max_scroll());
                if (next - self.scroll_y).abs() > 0.01 {
                    self.scroll_y = next;
                    self.bump_paint();
                }
            }
        }

        let ver_before_pointer = self.buffer.version();
        self.handle_pointer(ui, &response);
        if self.buffer.version() != ver_before_pointer {
            self.ensure_layout(ui.font_system(), ui.scale_factor());
        }

        if response.focused() {
            self.handle_keyboard_and_ime(ui, &response);
        }

        self.ensure_layout(ui.font_system(), ui.scale_factor());

        self.reveal_table_column(self.need_scroll_to_caret);
        if std::mem::take(&mut self.need_scroll_to_caret) {
            self.scroll_caret_into_view();
            self.scroll_code_caret_into_view(ui.font_system());
        }
        self.scroll_y = self.scroll_y.clamp(0.0, self.max_scroll());

        // Decode ONLY images inside or within ~1 screen of the current viewport so documents
        // with >64 MiB of total images never thrash the LRU cache!
        self.request_visible_images(&waker);
        self.images.resolve_pending(self.workspace_dir.as_deref(), &waker);

        if response.focused() {
            let (caret_line, _) = self.buffer.byte_to_line_col(self.buffer.caret());
            let code_sx = self
                .code_block_at_line(caret_line)
                .map_or(0.0, |b| self.code_block_scroll_x(b.open_line));
            let cache_key = ImeCaretCacheKey {
                doc_id: self.buffer.doc_id(),
                doc_version: self.buffer.version(),
                mode: self.mode,
                caret: self.buffer.caret(),
                scroll_y_bits: self.scroll_y.to_bits(),
                code_scroll_x_bits: code_sx.to_bits(),
                viewport_w_bits: self.viewport_size.0.to_bits(),
                font_scale_bits: self.font_scale.to_bits(),
                preedit: self.preedit.clone(),
                preedit_cursor: self.preedit_cursor.clone(),
                table_sel: self.table_selection,
                virtual_cell: self.virtual_cell,
            };
            let cached_rect = match &self.ime_caret_cache {
                Some((k, rect)) if *k == cache_key => *rect,
                _ => {
                    let rect = self.compute_ime_caret_rect(ui.font_system());
                    self.ime_caret_cache = Some((cache_key, rect));
                    rect
                }
            };
            if let Some(caret_rect) = cached_rect {
                ui.set_ime_caret(&response, caret_rect);
            }
        }

        // If anything mutated paint state after `custom_area` froze `submitted_rev`
        // (wheel scroll, hover transitions, IME preedit, etc.), request the repaint cleanly.
        if self.paint_revision != submitted_rev {
            ui.request_repaint();
        }

        response
    }

    /// 工作区刷新后重新解析当前文稿中的图片，包括上次未找到的文件。
    pub fn refresh_image_paths(&mut self) {
        if self.images.clear_resolution_cache() && self.layout.doc_id == self.buffer.doc_id() {
            self.layout.doc_version = 0;
            self.bump_paint();
        }
    }

    /// 插入独立 Markdown 块，保留原选区及所在行，表格内操作落在整张表之后。
    pub fn insert_block(&mut self, template: &str) {
        let template = template.trim_matches(['\r', '\n']);
        if template.is_empty() || !self.preedit.is_empty() {
            return;
        }
        let (mut line, _) = self.buffer.byte_to_line_col(self.buffer.selection_range().end);
        let line_count = self.buffer.line_count();
        if self.layout.doc_id == self.buffer.doc_id() && self.layout.doc_version == self.buffer.version() {
            if let Some(LineKind::TableRow { table_id, .. }) = self.layout.line_kinds.get(line) {
                line = self.layout.tables[*table_id].last_line;
            }
        } else if crate::markdown::looks_like_table_row(&self.buffer.line_text(line)) {
            // 本帧刚编辑过，旧布局尚未更新，只向后检查连续的表格行。
            while line + 1 < line_count && crate::markdown::looks_like_table_row(&self.buffer.line_text(line + 1)) {
                line += 1;
            }
        }
        let range = self.buffer.line_content_byte_range(line);
        let before = if !range.is_empty() {
            "\n\n"
        } else if line > 0 && !self.buffer.line_content_byte_range(line - 1).is_empty() {
            "\n"
        } else {
            ""
        };
        let after = if line + 1 < line_count && !self.buffer.line_content_byte_range(line + 1).is_empty() { "\n" } else { "" };
        self.buffer.replace_range(range.end..range.end, &format!("{before}{template}{after}"));
        self.table_selection = None;
        self.preferred_x = None;
        self.pending_jump_line = None;
        self.pending_scroll_anchor = None;
        self.need_scroll_to_caret = true;
        self.request_focus();
        self.bump_paint();
    }

    /// 在新布局上恢复顶部折行，遇到折叠块或表格分隔行则定位到前一可见行。
    fn restore_scroll_position(&mut self) {
        if let Some(line) = self.pending_jump_line.take() {
            self.jump_to_line(line);
        } else if let Some((line, byte, offset)) = self.pending_scroll_anchor.take()
            && let Some(index) = self.visual_row_index(line, byte)
            && let Some(row) = self.layout.rows[..=index].iter().rev().find(|row| row.height > 0.0)
        {
            // 高图片或公式切换为单行源码时，偏移不能越过目标行底部。
            self.scroll_y = (row.y - offset.max(1.0 - row.height)).clamp(0.0, self.max_scroll());
        }
    }

    /// 标题跳转直接取当前版本，避免使用侧栏等待刷新时的旧行号。
    pub fn outline(&mut self) -> &[OutlineItem] {
        self.refresh_outline(None);
        &self.outline
    }
}

/// 合并大文稿的连续标题编辑，刷新到期或切换文稿时不得显示过期标题。
#[test]
fn large_outline_batches_edits_without_crossing_documents() {
    struct Panel(EditorView);

    impl cpui::App for Panel {
        /// 仅触发侧栏所需的大纲查询，不测量正文。
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.sidebar_outline(ui);
        }
    }

    let mut panel = Panel(EditorView::new(&format!("# A\n\n{}", "正文\n".repeat(150000)), Locale::ZhCn));
    let mut ctx = cpui::Context::new(cpui::Theme::light());
    let mut screen = cpui::Offscreen::new(300.0, 200.0, 1.0).unwrap();
    panel.0.buffer.set_caret(3, false);
    panel.0.buffer.insert_text("B");
    ctx.frame(&mut screen, &mut panel);
    assert_eq!(panel.0.outline[0].title, "A");
    panel.0.buffer.insert_text("C");
    panel.0.outline_due = Some(Instant::now());
    ctx.frame(&mut screen, &mut panel);
    assert_eq!(panel.0.outline[0].title, "ABC");
    panel.0.buffer.insert_text("D");
    ctx.frame(&mut screen, &mut panel);
    ctx.input.pressed = true;
    ctx.frame(&mut screen, &mut panel);
    assert_eq!(panel.0.outline[0].title, "ABCD");
    panel.0.buffer.insert_text("E");
    ctx.frame(&mut screen, &mut panel);
    panel.0.load_text("# 新文稿");
    ctx.frame(&mut screen, &mut panel);
    assert_eq!(panel.0.outline[0].title, "新文稿");
}

/// 修改图片目录后，已打开文稿应重新解析同名图片，无需手动刷新。
#[test]
fn image_folder_change_updates_visible_image() {
    struct Preview(EditorView);

    impl cpui::App for Preview {
        /// 在离屏窗口中排版文稿。
        fn ui(&mut self, ui: &mut Ui<'_>) {
            self.0.show(ui);
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let note = dir.path().join("note.md");
    let mut preview = Preview(EditorView::new("![[picture.png]]\n", Locale::ZhCn));
    preview.0.set_paths(Some(&note), None);
    let mut ctx = cpui::Context::new(cpui::Theme::light());
    let mut screen = cpui::Offscreen::new(640.0, 480.0, 1.0).unwrap();
    for folder in ["first", "second"] {
        let path = dir.path().join(folder).join("picture.png");
        std::fs::create_dir(path.parent().unwrap()).unwrap();
        image::RgbaImage::new(16, 16).save(&path).unwrap();
        preview.0.set_image_preferences(folder, ImageLinkStyle::WikiLink);
        ctx.frame(&mut screen, &mut preview);
        ctx.frame(&mut screen, &mut preview);
        let image = preview.0.layout.rows.iter().find_map(VisualRow::image).unwrap();
        assert_eq!(image.resolved_path.as_ref(), Some(&path));
    }
}

#[test]
fn first_frame_uses_only_the_resolved_viewport() {
    struct TestApp(EditorView);
    impl cpui::App for TestApp {
        fn ui(&mut self, ui: &mut Ui<'_>) { self.0.show(ui); }
        fn paint(&mut self, _: u32, frame: &mut cpui::Frame<'_>, rect: Rect) { self.0.paint(frame, rect); }
    }
    let mut app = TestApp(EditorView::new(&"正文\n".repeat(200), Locale::ZhCn));
    let mut ctx = cpui::Context::new(cpui::Theme::light());
    let mut surface = cpui::Offscreen::new(953., 720., 2.).unwrap();
    app.0.request_focus();
    for _ in 0..3 { ctx.frame(&mut surface, &mut app); }
    assert_eq!(app.0.layout.viewport_w, 953.);
    assert_eq!(app.0.full_layout_passes, 1);
    ctx.input.text.push('字');
    ctx.frame(&mut surface, &mut app);
    assert!(app.0.buffer.text().starts_with('字'));
    assert_eq!(app.0.full_layout_passes, 1);
}
