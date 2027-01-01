use std::cell::Cell;
use std::collections::VecDeque;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use ropey::{Rope, RopeBuilder};

use crate::markdown::{TableAlign, split_table_cells_with_ranges};

pub(crate) const EMPTY_LINK: &str = "[](https://)";

const MAX_UNDO_HISTORY: usize = 1000;
const UNDO_COALESCE_WINDOW: Duration = Duration::from_millis(750);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UndoMerge {
    Typing { expected_caret: usize, at: Instant },
    Backspace { expected_caret: usize, at: Instant },
}

static NEXT_DOC_ID: AtomicU64 = AtomicU64::new(1);
static NEXT_CONTENT_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone)]
struct Snapshot {
    /// `ropey::Rope::clone()` is O(1) structural sharing via Arc — zero full-text copying!
    rope: Rope,
    caret: usize,
    anchor: usize,
    content_id: u64,
    word_count: Option<usize>,
}

#[derive(Debug)]
enum LastEdit {
    // Character offsets in the new Rope. Convert to bytes only for long-line reflow.
    SingleLine(Range<usize>),
    MultipleLines(usize, usize, usize),
}

/// Lossless UTF-8 document buffer backed by `ropey::Rope`.
///
/// All offsets (`caret`, `anchor`) are guaranteed to lie on UTF-8 character boundaries
/// within `0..=self.len_bytes()`.
#[derive(Debug)]
pub struct DocumentBuffer {
    doc_id: u64,
    rope: Rope,
    use_crlf: bool,
    caret: usize,
    anchor: usize,
    undo_stack: VecDeque<Snapshot>,
    redo_stack: Vec<Snapshot>,
    last_undo_merge: Option<UndoMerge>,
    content_id: u64,
    saved_content_id: u64,
    version: u64,
    /// Tracks consecutive edits confined to a single line (no `\n` added/removed) as
    /// `(since_version, line_idx)` so layout & outline can update in O(1) while typing.
    single_line_streak: Option<(u64, usize)>,
    cached_word_count: Cell<Option<usize>>,
    last_line_edit: Option<LastEdit>,
}

impl DocumentBuffer {
    pub fn new(initial: &str) -> Self {
        let use_crlf = initial.contains("\r\n");
        let normalized = normalize_newlines(initial);
        let doc_id = NEXT_DOC_ID.fetch_add(1, Ordering::Relaxed);
        let content_id = NEXT_CONTENT_ID.fetch_add(1, Ordering::Relaxed);
        Self {
            doc_id,
            rope: Rope::from_str(&normalized),
            use_crlf,
            caret: 0,
            anchor: 0,
            undo_stack: VecDeque::new(),
            redo_stack: Vec::new(),
            last_undo_merge: None,
            content_id,
            saved_content_id: content_id,
            version: 1,
            single_line_streak: None,
            cached_word_count: Cell::new(None),
            last_line_edit: None,
        }
    }

    pub fn doc_id(&self) -> u64 {
        self.doc_id
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    /// If every edit strictly after `cached_version` was confined to a single logical line
    /// (with no newlines inserted or removed), returns that line index.
    pub fn single_line_edit_since(&self, cached_version: u64) -> Option<usize> {
        let (since, line) = self.single_line_streak?;
        if cached_version >= since && cached_version < self.version {
            Some(line)
        } else {
            None
        }
    }

    pub fn is_dirty(&self) -> bool {
        self.content_id != self.saved_content_id
    }

    pub(crate) fn saved_content_id(&self) -> u64 {
        self.saved_content_id
    }

    /// End the typing group at an explicit save so undo can return to that exact snapshot.
    pub(crate) fn save_point(&mut self) -> u64 {
        self.last_undo_merge = None;
        self.content_id
    }

    pub(crate) fn mark_snapshot_saved(&mut self, content_id: u64) {
        self.saved_content_id = content_id;
    }

    pub fn mark_saved(&mut self) {
        self.saved_content_id = self.content_id;
        self.last_undo_merge = None;
    }

    /// Returns document text preserving original CRLF line endings if the file used CRLF.
    pub fn text_for_save(&self) -> String {
        format_save_text(&self.rope, self.use_crlf)
    }

    pub fn len_bytes(&self) -> usize {
        self.rope.len_bytes()
    }

    pub fn len_chars(&self) -> usize {
        self.rope.len_chars()
    }

    pub fn line_count(&self) -> usize {
        self.rope.len_lines().max(1)
    }

    pub fn caret(&self) -> usize {
        self.caret
    }

    pub fn has_selection(&self) -> bool {
        self.caret != self.anchor
    }

    pub fn selection_range(&self) -> Range<usize> {
        self.caret.min(self.anchor)..self.caret.max(self.anchor)
    }

    pub fn text(&self) -> String {
        self.rope.to_string()
    }

    /// Returns the content of `line_idx` without any trailing `\n`.
    pub fn line_text(&self, line_idx: usize) -> String {
        if line_idx >= self.rope.len_lines() {
            return String::new();
        }
        let mut s = self.rope.line(line_idx).to_string();
        if s.ends_with('\n') {
            s.pop();
        }
        s
    }

    /// Returns the byte range of `line_idx` excluding any trailing `\n`.
    pub fn line_content_byte_range(&self, line_idx: usize) -> Range<usize> {
        let clamped = line_idx.min(self.line_count().saturating_sub(1));
        let start = self.rope.line_to_byte(clamped);
        let slice = self.rope.line(clamped);
        let mut len = slice.len_bytes();
        if len > 0 && slice.byte(len - 1) == b'\n' {
            len -= 1;
        }
        start..start + len
    }

    /// Returns `(line_index, byte_offset_within_line)` for `byte_idx`.
    pub fn byte_to_line_col(&self, byte_idx: usize) -> (usize, usize) {
        let clamped = self.clamp_to_char_boundary(byte_idx);
        let line = self.rope.byte_to_line(clamped);
        let line_start = self.rope.line_to_byte(line);
        (line, clamped - line_start)
    }

    /// Returns `(line_1_based, col_chars_1_based)` for status bar display.
    pub fn caret_line_col_display(&self) -> (usize, usize) {
        let line = self.rope.byte_to_line(self.caret);
        let line_start_char = self.rope.line_to_char(line);
        let caret_char = self.rope.byte_to_char(self.caret);
        (line + 1, caret_char - line_start_char + 1)
    }

    /// 首次统计整篇文档，普通编辑只更新受影响的词首。
    pub fn word_count(&self) -> usize {
        if let Some(count) = self.cached_word_count.get() {
            return count;
        }
        let count = Self::count_word_starts(&self.rope, 0..self.rope.len_chars());
        self.cached_word_count.set(Some(count));
        count
    }

    pub fn selected_text(&self) -> String {
        let range = self.selection_range();
        if range.is_empty() {
            return String::new();
        }
        let start_char = self.rope.byte_to_char(range.start);
        let end_char = self.rope.byte_to_char(range.end);
        self.rope.slice(start_char..end_char).to_string()
    }

    pub fn set_caret(&mut self, byte_idx: usize, extend: bool) {
        let pos = self.clamp_to_char_boundary(byte_idx);
        self.caret = pos;
        if !extend {
            self.anchor = pos;
        }
        self.last_undo_merge = None;
    }

    pub fn set_selection(&mut self, anchor: usize, caret: usize) {
        self.anchor = self.clamp_to_char_boundary(anchor);
        self.caret = self.clamp_to_char_boundary(caret);
        self.last_undo_merge = None;
    }

    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.caret = self.len_bytes();
    }

    pub fn select_word_at(&mut self, byte_idx: usize) {
        let pos = self.clamp_to_char_boundary(byte_idx);
        let (line, col) = self.byte_to_line_col(pos);
        let line_start = self.rope.line_to_byte(line);
        let text = self.line_text(line);
        if text.is_empty() {
            self.set_caret(line_start, false);
            return;
        }
        let mut start = col;
        let mut end = col;
        let target_class = text[col..]
            .chars()
            .next()
            .or_else(|| text[..col].chars().next_back())
            .map(char_class);

        if let Some(cls) = target_class {
            while start > 0 {
                let Some(ch) = text[..start].chars().next_back() else {
                    break;
                };
                if char_class(ch) != cls {
                    break;
                }
                start -= ch.len_utf8();
            }
            while end < text.len() {
                let Some(ch) = text[end..].chars().next() else {
                    break;
                };
                if char_class(ch) != cls {
                    break;
                }
                end += ch.len_utf8();
            }
        }
        self.set_selection(line_start + start, line_start + end);
    }

    pub fn select_line(&mut self, line_idx: usize) {
        let range = self.line_content_byte_range(line_idx);
        self.set_selection(range.start, range.end);
    }

    pub fn insert_text(&mut self, raw: &str) {
        if raw.is_empty() {
            return;
        }
        let text = normalize_newlines(raw);
        let single_printable = {
            let mut chars = text.chars();
            matches!((chars.next(), chars.next()), (Some(ch), None) if !ch.is_whitespace())
        };
        let now = Instant::now();
        let can_coalesce = single_printable
            && !self.has_selection()
            && self.is_dirty()
            && matches!(
                self.last_undo_merge,
                Some(UndoMerge::Typing { expected_caret, at })
                    if expected_caret == self.caret && now.saturating_duration_since(at) <= UNDO_COALESCE_WINDOW
            );
        let prev_rope = if can_coalesce {
            Some((self.rope.clone(), self.cached_word_count.get()))
        } else {
            self.push_undo();
            None
        };
        if can_coalesce {
            self.redo_stack.clear();
        }
        let range = self.selection_range();
        let start_char = self.rope.byte_to_char(range.start);
        let end_char = self.rope.byte_to_char(range.end);
        if start_char != end_char {
            self.rope.remove(start_char..end_char);
        }
        self.rope.insert(start_char, &text);
        let new_caret = range.start + text.len();
        self.caret = new_caret;
        self.anchor = new_caret;
        self.last_undo_merge = if single_printable {
            Some(UndoMerge::Typing {
                expected_caret: new_caret,
                at: now,
            })
        } else {
            None
        };
        if let Some((old_rope, old_wc)) = prev_rope {
            self.mark_edited_range_from(&old_rope, old_wc, start_char..end_char, true);
        } else {
            self.mark_edited_range(start_char..end_char, true);
        }
    }

    /// Inserts a newline with light Markdown list continuation (`- `, `* `, `- [ ] `, `1. `, `> `).
    pub fn insert_newline_smart(&mut self) {
        if self.has_selection() {
            self.insert_text("\n");
            return;
        }
        let (line_idx, col) = self.byte_to_line_col(self.caret);
        let line = self.line_text(line_idx);
        let before = &line[..col.min(line.len())];

        if let Some(continuation) = smart_list_continuation(before, &line) {
            match continuation {
                ListContinuation::Continue(prefix) => {
                    self.insert_text(&format!("\n{prefix}"));
                }
                ListContinuation::ExitEmptyItem => {
                    // Replace the empty list marker line with a blank line.
                    let range = self.line_content_byte_range(line_idx);
                    self.push_undo();
                    let start_char = self.rope.byte_to_char(range.start);
                    let end_char = self.rope.byte_to_char(range.end);
                    self.rope.remove(start_char..end_char);
                    self.caret = range.start;
                    self.anchor = range.start;
                    self.mark_edited_range(start_char..end_char, true);
                }
            }
        } else {
            self.insert_text("\n");
        }
    }

    pub fn backspace(&mut self) {
        if self.has_selection() {
            self.delete_selection();
            return;
        }
        if self.caret == 0 {
            return;
        }
        let end_char = self.rope.byte_to_char(self.caret);
        let start_char = end_char - 1;
        let deleted_ch = self.rope.char(start_char);
        let now = Instant::now();
        let can_coalesce = deleted_ch != '\n'
            && self.is_dirty()
            && matches!(
                self.last_undo_merge,
                Some(UndoMerge::Backspace { expected_caret, at })
                    if expected_caret == self.caret && now.saturating_duration_since(at) <= UNDO_COALESCE_WINDOW
            );
        let prev_rope = if can_coalesce {
            Some((self.rope.clone(), self.cached_word_count.get()))
        } else {
            self.push_undo();
            None
        };
        if can_coalesce {
            self.redo_stack.clear();
        }
        let new_caret = self.rope.char_to_byte(start_char);
        self.rope.remove(start_char..end_char);
        self.caret = new_caret;
        self.anchor = new_caret;
        self.last_undo_merge = if deleted_ch != '\n' {
            Some(UndoMerge::Backspace {
                expected_caret: new_caret,
                at: now,
            })
        } else {
            None
        };
        if let Some((old_rope, old_wc)) = prev_rope {
            self.mark_edited_range_from(&old_rope, old_wc, start_char..end_char, true);
        } else {
            self.mark_edited_range(start_char..end_char, true);
        }
    }

    pub fn delete_forward(&mut self) {
        if self.has_selection() {
            self.delete_selection();
            return;
        }
        if self.caret >= self.len_bytes() {
            return;
        }
        self.push_undo();
        let start_char = self.rope.byte_to_char(self.caret);
        let end_char = start_char + 1;
        self.rope.remove(start_char..end_char);
        self.mark_edited_range(start_char..end_char, true);
    }

    pub fn delete_selection(&mut self) {
        let range = self.selection_range();
        if range.is_empty() {
            return;
        }
        self.push_undo();
        let start_char = self.rope.byte_to_char(range.start);
        let end_char = self.rope.byte_to_char(range.end);
        self.rope.remove(start_char..end_char);
        self.caret = range.start;
        self.anchor = range.start;
        self.mark_edited_range(start_char..end_char, true);
    }

    pub fn move_left(&mut self, extend: bool) {
        if !extend && self.has_selection() {
            let start = self.selection_range().start;
            self.set_caret(start, false);
            return;
        }
        if self.caret == 0 {
            return;
        }
        let ch = self.rope.byte_to_char(self.caret);
        let next = self.rope.char_to_byte(ch - 1);
        self.set_caret(next, extend);
    }

    pub fn move_right(&mut self, extend: bool) {
        if !extend && self.has_selection() {
            let end = self.selection_range().end;
            self.set_caret(end, false);
            return;
        }
        if self.caret >= self.len_bytes() {
            return;
        }
        let ch = self.rope.byte_to_char(self.caret);
        let next = self.rope.char_to_byte(ch + 1);
        self.set_caret(next, extend);
    }

    pub fn move_word_left(&mut self, extend: bool) {
        if self.caret == 0 {
            if !extend {
                self.set_caret(0, false);
            }
            return;
        }
        let mut ch_idx = self.rope.byte_to_char(self.caret);
        // Skip whitespace/newlines before the word
        while ch_idx > 0 && self.rope.char(ch_idx - 1).is_whitespace() {
            ch_idx -= 1;
        }
        if ch_idx > 0 {
            let cls = char_class(self.rope.char(ch_idx - 1));
            while ch_idx > 0 && char_class(self.rope.char(ch_idx - 1)) == cls {
                ch_idx -= 1;
            }
        }
        let pos = self.rope.char_to_byte(ch_idx);
        self.set_caret(pos, extend);
    }

    pub fn move_word_right(&mut self, extend: bool) {
        let total = self.len_chars();
        let mut ch_idx = self.rope.byte_to_char(self.caret);
        if ch_idx >= total {
            if !extend {
                self.set_caret(self.len_bytes(), false);
            }
            return;
        }
        while ch_idx < total && self.rope.char(ch_idx).is_whitespace() {
            ch_idx += 1;
        }
        if ch_idx < total {
            let cls = char_class(self.rope.char(ch_idx));
            while ch_idx < total && char_class(self.rope.char(ch_idx)) == cls {
                ch_idx += 1;
            }
        }
        let pos = self.rope.char_to_byte(ch_idx);
        self.set_caret(pos, extend);
    }

    pub fn move_line_start(&mut self, extend: bool) {
        let (line, _) = self.byte_to_line_col(self.caret);
        let pos = self.rope.line_to_byte(line);
        self.set_caret(pos, extend);
    }

    pub fn move_line_end(&mut self, extend: bool) {
        let (line, _) = self.byte_to_line_col(self.caret);
        let range = self.line_content_byte_range(line);
        self.set_caret(range.end, extend);
    }

    pub fn move_vertical(&mut self, delta: isize, extend: bool) {
        let line = self.rope.byte_to_line(self.caret);
        let line_start_char = self.rope.line_to_char(line);
        let col_chars = self.rope.byte_to_char(self.caret) - line_start_char;

        let target_line = if delta < 0 {
            line.saturating_sub(delta.unsigned_abs())
        } else {
            (line + delta as usize).min(self.line_count().saturating_sub(1))
        };

        if target_line == line {
            if delta < 0 {
                self.set_caret(0, extend);
            } else {
                self.set_caret(self.len_bytes(), extend);
            }
            return;
        }

        let target_range = self.line_content_byte_range(target_line);
        let target_start_char = self.rope.byte_to_char(target_range.start);
        let target_end_char = self.rope.byte_to_char(target_range.end);
        let target_char = (target_start_char + col_chars).min(target_end_char);
        let target_byte = self.rope.char_to_byte(target_char);
        self.set_caret(target_byte, extend);
    }

    pub fn undo(&mut self) -> bool {
        let Some(prev) = self.undo_stack.pop_back() else {
            return false;
        };
        self.redo_stack.push(self.snapshot());
        self.apply_snapshot(prev);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo_stack.pop() else {
            return false;
        };
        self.undo_stack.push_back(self.snapshot());
        self.apply_snapshot(next);
        true
    }

    /// Replaces the entire buffer contents from disk while preserving undo history and clamping caret.
    pub fn reload_from_disk(&mut self, raw: &str) {
        let use_crlf = raw.contains("\r\n");
        let normalized = normalize_newlines(raw);
        let prev_caret = self.caret;
        self.push_undo();
        self.rope = Rope::from_str(&normalized);
        self.use_crlf = use_crlf;
        let clamped = self.clamp_to_char_boundary(prev_caret.min(self.rope.len_bytes()));
        self.caret = clamped;
        self.anchor = clamped;
        self.mark_edited();
        self.mark_saved();
    }

    /// Replaces `range` with `replacement` while keeping the user's current caret/selection intact
    /// (adjusted cleanly for byte-length delta). Ideal for toggling task checkboxes without moving focus.
    pub fn replace_range_preserving_caret(&mut self, range: Range<usize>, replacement: &str) {
        let start = self.clamp_to_char_boundary(range.start);
        let end = self.clamp_to_char_boundary(range.end);
        if start > end {
            return;
        }
        let norm = normalize_newlines(replacement);
        let old_len = end - start;
        let new_len = norm.len();
        let adjust = |pos: usize| -> usize {
            if pos <= start {
                pos
            } else if pos >= end {
                pos - old_len + new_len
            } else {
                start + new_len
            }
        };
        let next_caret = adjust(self.caret);
        let next_anchor = adjust(self.anchor);

        self.push_undo();
        let s_char = self.rope.byte_to_char(start);
        let e_char = self.rope.byte_to_char(end);
        if s_char != e_char {
            self.rope.remove(s_char..e_char);
        }
        self.rope.insert(s_char, &norm);
        self.caret = self.clamp_to_char_boundary(next_caret);
        self.anchor = self.clamp_to_char_boundary(next_anchor);
        self.mark_edited_range(s_char..e_char, false);
    }

    /// Indents (`outdent = false`) or outdents (`outdent = true`) all lines intersecting the current
    /// selection (or the caret line) by 2 spaces in one atomic undo step.
    pub fn indent_lines(&mut self, outdent: bool) -> bool {
        let sel = self.selection_range();
        let (first_line, _) = self.byte_to_line_col(sel.start);
        let (mut last_line, last_col) = self.byte_to_line_col(sel.end);
        if sel.end > sel.start && last_col == 0 && last_line > first_line {
            last_line -= 1;
        }

        let block_start = self.line_content_byte_range(first_line).start;
        let block_end = self.line_content_byte_range(last_line).end;
        let mut rebuilt = String::with_capacity(block_end - block_start + (last_line - first_line + 1) * 2);
        let mut changed = false;
        let mut first_delta: isize = 0;
        let mut total_delta: isize = 0;

        for line_idx in first_line..=last_line {
            if line_idx > first_line {
                rebuilt.push('\n');
            }
            let line = self.line_text(line_idx);
            let delta: isize = if outdent {
                if let Some(stripped) = line.strip_prefix("  ") {
                    rebuilt.push_str(stripped);
                    changed = true;
                    -2
                } else if let Some(stripped) = line.strip_prefix('\t') {
                    rebuilt.push_str(stripped);
                    changed = true;
                    -1
                } else if let Some(stripped) = line.strip_prefix(' ') {
                    rebuilt.push_str(stripped);
                    changed = true;
                    -1
                } else {
                    rebuilt.push_str(&line);
                    0
                }
            } else {
                rebuilt.push_str("  ");
                rebuilt.push_str(&line);
                changed = true;
                2
            };
            if line_idx == first_line {
                first_delta = delta;
            }
            total_delta += delta;
        }

        if !changed {
            return false;
        }

        let had_selection = self.has_selection();
        let caret_at_end = self.caret >= self.anchor;
        let old_start = sel.start;
        let old_end = sel.end;

        self.push_undo();
        let s_char = self.rope.byte_to_char(block_start);
        let e_char = self.rope.byte_to_char(block_end);
        if s_char != e_char {
            self.rope.remove(s_char..e_char);
        }
        self.rope.insert(s_char, &rebuilt);

        let shift_pos = |pos: usize, delta: isize, min_pos: usize| -> usize {
            if delta >= 0 {
                pos.saturating_add(delta as usize)
            } else {
                pos.saturating_sub(delta.unsigned_abs()).max(min_pos)
            }
        };

        if had_selection {
            let new_start = self.clamp_to_char_boundary(shift_pos(old_start, first_delta, block_start));
            let new_end = self.clamp_to_char_boundary(shift_pos(old_end, total_delta, new_start));
            if caret_at_end {
                self.anchor = new_start;
                self.caret = new_end;
            } else {
                self.caret = new_start;
                self.anchor = new_end;
            }
        } else {
            let next = self.clamp_to_char_boundary(shift_pos(old_start, first_delta, block_start));
            self.caret = next;
            self.anchor = next;
        }

        self.mark_edited_range(s_char..e_char, true);
        true
    }

    /// Finds all non-overlapping byte ranges matching `query` in the document (UTF-8 & CJK safe).
    pub fn find_matches(&self, query: &str, case_sensitive: bool) -> Vec<Range<usize>> {
        if query.is_empty() {
            return Vec::new();
        }
        Self::find_in(self.rope.slice(..), query, case_sensitive)
    }

    /// Replaces `range` with `replacement` as one undo step and positions caret at the end.
    pub fn replace_range(&mut self, range: Range<usize>, replacement: &str) {
        let start = self.clamp_to_char_boundary(range.start);
        let end = self.clamp_to_char_boundary(range.end);
        if start > end {
            return;
        }
        let norm = normalize_newlines(replacement);
        self.push_undo();
        let s_char = self.rope.byte_to_char(start);
        let e_char = self.rope.byte_to_char(end);
        if s_char != e_char {
            self.rope.remove(s_char..e_char);
        }
        self.rope.insert(s_char, &norm);
        let new_pos = start + norm.len();
        self.anchor = new_pos;
        self.caret = new_pos;
        self.mark_edited_range(s_char..e_char, false);
    }

    /// 按当前文稿已排序且互不重叠的查找结果，顺序重建正文并保留一次撤销。
    pub fn replace_all(&mut self, matches: &[Range<usize>], replacement: &str) -> usize {
        if matches.is_empty() {
            return 0;
        }
        let norm = normalize_newlines(replacement);
        let mut builder = RopeBuilder::new();
        let mut pending = matches.iter().peekable();
        let mut offset = 0;
        let mut cursor = 0;
        for chunk in self.rope.chunks() {
            let end = offset + chunk.len();
            // 跨块命中只在起始块写一次替换文本，后续块跳过已替换的字节。
            while let Some(hit) = pending.next_if(|hit| hit.start < end) {
                if cursor < hit.start {
                    builder.append(&chunk[cursor - offset..hit.start - offset]);
                }
                if !norm.is_empty() {
                    builder.append(&norm);
                }
                cursor = hit.end;
            }
            if cursor < end {
                builder.append(&chunk[cursor - offset..]);
                cursor = end;
            }
            offset = end;
        }
        let rebuilt = builder.finish();

        self.push_undo();
        self.rope = rebuilt;
        let clamped = self.clamp_to_char_boundary(self.caret.min(self.rope.len_bytes()));
        self.caret = clamped;
        self.anchor = clamped;
        self.mark_edited();
        matches.len()
    }

    /// Toggles an inline Markdown delimiter (`**`, `*`, `` ` ``, `~~`) around the selection,
    /// or inserts a paired delimiter with the caret placed inside when nothing is selected.
    pub fn toggle_inline_wrap(&mut self, marker: &str) {
        let mlen = marker.len();
        let mchars = marker.chars().count();
        let range = self.selection_range();
        let s_char = self.rope.byte_to_char(range.start);
        let e_char = self.rope.byte_to_char(range.end);

        // UTF-8 safe prefix/suffix check directly on Rope slices (zero full-doc String clone!).
        let has_before = s_char >= mchars && self.rope.slice(s_char - mchars..s_char) == marker;
        let has_after =
            e_char + mchars <= self.rope.len_chars() && self.rope.slice(e_char..e_char + mchars) == marker;
        if has_before && has_after {
            self.push_undo();
            let outer_start = range.start - mlen;
            let inner = self.rope.slice(s_char..e_char).to_string();
            self.rope.remove(s_char - mchars..e_char + mchars);
            self.rope.insert(s_char - mchars, &inner);
            self.anchor = outer_start;
            self.caret = outer_start + inner.len();
            self.mark_edited_range(s_char - mchars..e_char + mchars, false);
            return;
        }

        self.push_undo();
        let inner = self.rope.slice(s_char..e_char).to_string();
        let wrapped = format!("{marker}{inner}{marker}");
        if s_char != e_char {
            self.rope.remove(s_char..e_char);
        }
        self.rope.insert(s_char, &wrapped);
        if inner.is_empty() {
            let mid = range.start + mlen;
            self.anchor = mid;
            self.caret = mid;
        } else {
            self.anchor = range.start + mlen;
            self.caret = range.start + mlen + inner.len();
        }
        self.mark_edited_range(s_char..e_char, false);
    }

    /// Wraps the current selection in `[selection](url)` (selecting `url`), or inserts `[](url)`
    /// with the caret positioned inside `[]`.
    pub fn insert_link(&mut self) {
        let range = self.selection_range();
        let selected = self.selected_text();
        self.push_undo();
        let s_char = self.rope.byte_to_char(range.start);
        let e_char = self.rope.byte_to_char(range.end);
        if s_char != e_char {
            self.rope.remove(s_char..e_char);
        }
        if selected.is_empty() {
            self.rope.insert(s_char, EMPTY_LINK);
            self.anchor = range.start + 1;
            self.caret = range.start + 1;
        } else {
            let replacement = format!("[{selected}](https://)");
            self.rope.insert(s_char, &replacement);
            let url_start = range.start + 1 + selected.len() + 2;
            let url_end = url_start + "https://".len();
            self.anchor = url_start;
            self.caret = url_end;
        }
        self.mark_edited_range(s_char..e_char, false);
    }

    /// Transform the whole parsed Setext block in one undo step. Levels 1
    /// and 2 retain the underline style. ATX headings must occupy one line.
    pub(crate) fn edit_setext(&mut self, first: usize, underline: usize, current: u8, level: u8) {
        let head = self.line_content_byte_range(first).start;
        let body_end = self.line_content_byte_range(underline - 1).end;
        let marker = self.line_content_byte_range(underline);
        let caret = self.caret.min(body_end);
        if level == 0 || level == current {
            self.replace_range(body_end..marker.end, "");
            self.set_caret(caret, false);
        } else if level <= 2 {
            let token = self.line_text(underline);
            let from = marker.start + token.len() - token.trim_start().len();
            let to = from + token.trim().len();
            let mark = if level == 1 { "=" } else { "-" };
            self.replace_range(from..to, &mark.repeat(to - from));
            self.set_caret(caret, false);
        } else {
            let prefix = format!("{} ", "#".repeat(usize::from(level.min(6))));
            let body = self.rope.byte_slice(head..body_end).to_string().replace('\n', " ");
            self.replace_range(head..marker.end, &format!("{prefix}{body}"));
            self.set_caret(caret + prefix.len(), false);
        }
    }

    /// Sets the Markdown heading level (`1..=6`) on the caret's current line, or removes any
    /// heading prefix when `level == 0` (or when toggling the exact same level).
    pub fn set_heading_level(&mut self, level: u8) {
        let (line_idx, col) = self.byte_to_line_col(self.caret);
        let line_text = self.line_text(line_idx);
        let line_range = self.line_content_byte_range(line_idx);

        let existing_hashes = line_text.bytes().take_while(|&b| b == b'#').count();
        let existing_prefix = if (1..=6).contains(&existing_hashes)
            && (existing_hashes == line_text.len()
                || line_text[existing_hashes..].starts_with(' '))
        {
            if existing_hashes == line_text.len() {
                existing_hashes
            } else {
                existing_hashes + 1
            }
        } else {
            0
        };

        let new_prefix = if level == 0 || level as usize == existing_hashes {
            String::new()
        } else {
            format!("{} ", "#".repeat(level.min(6) as usize))
        };

        let body = &line_text[existing_prefix..];
        let updated = format!("{new_prefix}{body}");
        if updated == line_text { return; }
        self.push_undo();
        let s_char = self.rope.byte_to_char(line_range.start);
        let e_char = self.rope.byte_to_char(line_range.end);
        self.rope.remove(s_char..e_char);
        self.rope.insert(s_char, &updated);

        let body_col = col.saturating_sub(existing_prefix);
        let new_caret = line_range.start + new_prefix.len() + body_col.min(body.len());
        self.caret = new_caret;
        self.anchor = new_caret;
        self.mark_edited_range(s_char..e_char, false);
    }

    /// Inserts an empty GFM table row directly below `after_line` and moves the caret into its
    /// first cell.
    pub fn table_insert_row_after(&mut self, after_line: usize, col_count: usize) {
        let cols = col_count.max(1);
        let after_range = self.line_content_byte_range(after_line);
        let mut new_row = String::from("\n|");
        for _ in 0..cols {
            new_row.push_str("  |");
        }
        self.push_undo();
        let insert_char = self.rope.byte_to_char(after_range.end);
        self.rope.insert(insert_char, &new_row);
        // Place caret inside the first cell (`\n| ` -> offset +3).
        let caret = after_range.end + 3;
        self.caret = caret;
        self.anchor = caret;
        self.mark_edited();
    }

    /// Deletes a single body row from a GFM table and moves the caret cleanly to an adjacent row.
    pub fn table_delete_body_row(&mut self, row_line: usize, fallback_line: usize) {
        if row_line >= self.line_count() {
            return;
        }
        let line_start = self.rope.line_to_byte(row_line);
        let line_slice = self.rope.line(row_line);
        let mut remove_start = line_start;
        let remove_end = line_start + line_slice.len_bytes();
        // If deleting the very last line (no trailing `\n`), also remove the preceding `\n`.
        if remove_end == self.len_bytes() && remove_start > 0 {
            remove_start -= 1;
        }
        self.push_undo();
        let s_char = self.rope.byte_to_char(remove_start);
        let e_char = self.rope.byte_to_char(remove_end);
        self.rope.remove(s_char..e_char);

        let target_line = fallback_line.min(self.line_count().saturating_sub(1));
        let target_text = self.line_text(target_line);
        let target_start = self.line_content_byte_range(target_line).start;
        let caret = split_table_cells_with_ranges(&target_text)
            .first()
            .map_or(target_start, |c| target_start + c.content_range.start);
        self.caret = self.clamp_to_char_boundary(caret);
        self.anchor = self.caret;
        self.mark_edited();
    }

    /// Appends one new column to every row in `header_line..=last_line`.
    pub fn table_add_column(&mut self, header_line: usize, sep_line: usize, last_line: usize) {
        let range = self.line_content_byte_range(header_line).start
            ..self.line_content_byte_range(last_line).end;
        let mut rebuilt = Vec::with_capacity(last_line - header_line + 1);
        for line_i in header_line..=last_line {
            let line = self.line_text(line_i);
            let mut cells: Vec<String> = split_table_cells_with_ranges(&line)
                .into_iter()
                .map(|c| escape_table_cell(&c.text))
                .collect();
            if line_i == sep_line {
                cells.push("---".to_owned());
            } else {
                cells.push(String::new());
            }
            rebuilt.push(format_table_row(&cells));
        }
        let replacement = rebuilt.join("\n");
        self.push_undo();
        let s_char = self.rope.byte_to_char(range.start);
        let e_char = self.rope.byte_to_char(range.end);
        self.rope.remove(s_char..e_char);
        self.rope.insert(s_char, &replacement);
        // Place caret in the newly added header cell.
        let new_header = self.line_text(header_line);
        let new_cells = split_table_cells_with_ranges(&new_header);
        let caret = new_cells
            .last()
            .map_or(range.start, |c| range.start + c.content_range.start);
        self.caret = self.clamp_to_char_boundary(caret);
        self.anchor = self.caret;
        self.mark_edited();
    }

    /// Removes column `col_idx` from every row in `header_line..=last_line` when `col_count > 1`.
    pub fn table_delete_column(
        &mut self,
        header_line: usize,
        last_line: usize,
        col_idx: usize,
    ) {
        self.table_delete_columns(header_line, last_line, col_idx, col_idx);
    }

    /// Removes inclusive column range `col_start..=col_end` in a single atomic undo step,
    /// always preserving at least one column.
    pub fn table_delete_columns(
        &mut self,
        header_line: usize,
        last_line: usize,
        col_start: usize,
        col_end: usize,
    ) {
        let sep_line = header_line + 1;
        let header_cells = split_table_cells_with_ranges(&self.line_text(header_line));
        let sep_cols = if sep_line <= last_line {
            split_table_cells_with_ranges(&self.line_text(sep_line)).len()
        } else {
            0
        };
        let total_cols = header_cells.len().max(sep_cols);
        if total_cols <= 1 || col_start > col_end || col_start >= total_cols {
            return;
        }
        let mut clamped_end = col_end.min(total_cols - 1);
        let remove_count = clamped_end - col_start + 1;
        if remove_count >= total_cols {
            // Never delete the final remaining column.
            if clamped_end > col_start {
                clamped_end -= 1;
            } else {
                return;
            }
        }

        let range = self.line_content_byte_range(header_line).start
            ..self.line_content_byte_range(last_line).end;
        let mut rebuilt = Vec::with_capacity(last_line - header_line + 1);
        for line_i in header_line..=last_line {
            let line = self.line_text(line_i);
            let mut cells: Vec<String> = split_table_cells_with_ranges(&line)
                .into_iter()
                .map(|c| escape_table_cell(&c.text))
                .collect();
            // Only header and separator define column count. Never expand short body rows.
            if line_i > sep_line && cells.len() <= col_start {
                rebuilt.push(line);
                continue;
            }
            if line_i <= sep_line && cells.len() < total_cols {
                let filler = if line_i == sep_line {
                    "---".to_owned()
                } else {
                    String::new()
                };
                cells.resize(total_cols, filler);
            }
            cells.drain(col_start..(clamped_end + 1).min(cells.len()));
            if cells.is_empty() {
                cells.push(String::new());
            }
            rebuilt.push(format_table_row(&cells));
        }
        let replacement = rebuilt.join("\n");
        self.push_undo();
        let s_char = self.rope.byte_to_char(range.start);
        let e_char = self.rope.byte_to_char(range.end);
        self.rope.remove(s_char..e_char);
        self.rope.insert(s_char, &replacement);

        let new_header = self.line_text(header_line);
        let new_cells = split_table_cells_with_ranges(&new_header);
        let target_col = col_start.min(new_cells.len().saturating_sub(1));
        let caret = new_cells
            .get(target_col)
            .map_or(range.start, |c| range.start + c.content_range.start);
        self.caret = self.clamp_to_char_boundary(caret);
        self.anchor = self.caret;
        self.mark_edited();
    }

    /// Updates column `col_idx`'s alignment token in `sep_line` while preserving the caret's cell.
    pub fn table_set_column_align(
        &mut self,
        sep_line: usize,
        col_idx: usize,
        align: TableAlign,
    ) {
        self.table_set_columns_align(sep_line, col_idx, col_idx, align);
    }

    /// Updates alignment tokens for inclusive columns `col_start..=col_end` in a single atomic undo step.
    pub fn table_set_columns_align(
        &mut self,
        sep_line: usize,
        col_start: usize,
        col_end: usize,
        align: TableAlign,
    ) {
        if col_start > col_end {
            return;
        }
        let (caret_line, caret_col) = self.byte_to_line_col(self.caret);
        let sep_range = self.line_content_byte_range(sep_line);
        let sep_text = self.line_text(sep_line);
        let mut cells: Vec<String> = split_table_cells_with_ranges(&sep_text)
            .into_iter()
            .map(|c| c.text)
            .collect();
        if col_start >= cells.len() {
            return;
        }
        let hi = col_end.min(cells.len() - 1);
        for cell in &mut cells[col_start..=hi] {
            *cell = align.separator_token().to_owned();
        }
        let updated = format_table_row(&cells);
        self.push_undo();
        let s_char = self.rope.byte_to_char(sep_range.start);
        let e_char = self.rope.byte_to_char(sep_range.end);
        self.rope.remove(s_char..e_char);
        self.rope.insert(s_char, &updated);

        // Restore caret to the exact same line & column offset.
        let restored_range = self.line_content_byte_range(caret_line);
        let restored = restored_range.start + caret_col.min(restored_range.len());
        self.caret = self.clamp_to_char_boundary(restored);
        self.anchor = self.caret;
        self.mark_edited();
    }

    /// 一次替换矩形选区，左上格写入提交文本，其余格清空，保留表格分隔行。
    pub fn table_replace_rect(&mut self, editable_lines: &[usize], col_start: usize, col_end: usize, text: &str) {
        let Some(&first) = editable_lines.first() else {
            return;
        };
        let last = editable_lines[editable_lines.len() - 1];
        let value = escape_table_cell(&normalize_newlines(text).replace('\n', " "));
        let mut rebuilt = Vec::with_capacity(last - first + 1);
        let mut changed = false;
        let mut target = editable_lines.iter().copied().peekable();
        for line_i in first..=last {
            let mut line = self.line_text(line_i);
            if target.next_if_eq(&line_i).is_some() {
                let mut cells: Vec<_> = split_table_cells_with_ranges(&line).into_iter().map(|c| escape_table_cell(&c.text)).collect();
                if line_i == first && col_start >= cells.len() && !value.is_empty() {
                    // 预览可能补出了原文中缺失的列，首次输入时再补齐。
                    cells.resize(col_start + 1, String::new());
                }
                let mut row_changed = false;
                for (col, cell) in cells.iter_mut().enumerate().take(col_end + 1).skip(col_start) {
                    let replacement = if line_i == first && col == col_start { value.as_str() } else { "" };
                    if cell != replacement {
                        cell.clear();
                        cell.push_str(replacement);
                        row_changed = true;
                    }
                }
                if row_changed {
                    line = format_table_row(&cells);
                    changed = true;
                }
            }
            rebuilt.push(line);
        }

        let start = self.line_content_byte_range(first).start;
        if changed {
            let end = self.line_content_byte_range(last).end;
            self.replace_range(start..end, &rebuilt.join("\n"));
        }
        let caret = split_table_cells_with_ranges(&rebuilt[0]).get(col_start).map_or(start, |c| start + c.content_range.end);
        self.set_caret(caret, false);
    }

    /// Deletes one or more body rows in a single atomic undo step.
    pub fn table_delete_body_rows(&mut self, row_lines: &[usize], fallback_line: usize) {
        let mut sorted: Vec<usize> = row_lines
            .iter()
            .copied()
            .filter(|&l| l < self.line_count())
            .collect();
        sorted.sort_unstable();
        sorted.dedup();
        if sorted.is_empty() {
            return;
        }
        self.push_undo();
        for &row_line in sorted.iter().rev() {
            let line_start = self.rope.line_to_byte(row_line);
            let line_slice = self.rope.line(row_line);
            let mut remove_start = line_start;
            let remove_end = line_start + line_slice.len_bytes();
            if remove_end == self.len_bytes() && remove_start > 0 {
                remove_start -= 1;
            }
            let s_char = self.rope.byte_to_char(remove_start);
            let e_char = self.rope.byte_to_char(remove_end);
            self.rope.remove(s_char..e_char);
        }

        let target_line = fallback_line.min(self.line_count().saturating_sub(1));
        let target_text = self.line_text(target_line);
        let target_start = self.line_content_byte_range(target_line).start;
        let caret = split_table_cells_with_ranges(&target_text)
            .first()
            .map_or(target_start, |c| target_start + c.content_range.start);
        self.caret = self.clamp_to_char_boundary(caret);
        self.anchor = self.caret;
        self.mark_edited();
    }

    /// Pastes a 2D TSV grid into a GFM table starting at `(start_editable_row, start_col)`,
    /// automatically expanding rows/columns when the pasted region overflows the current grid.
    /// Returns the inclusive bottom-right `(end_editable_row, end_col)` written.
    #[allow(clippy::too_many_arguments)]
    pub fn table_paste_tsv(
        &mut self,
        header_line: usize,
        sep_line: usize,
        last_line: usize,
        col_count: usize,
        start_editable_row: usize,
        start_col: usize,
        grid: &[Vec<String>],
    ) -> (usize, usize) {
        if grid.is_empty() {
            return (start_editable_row, start_col);
        }
        let max_paste_cols = grid.iter().map(Vec::len).max().unwrap_or(0);
        if max_paste_cols == 0 {
            return (start_editable_row, start_col);
        }

        let new_col_count = col_count.max(1).max(start_col + max_paste_cols);
        let end_editable_row = start_editable_row + grid.len() - 1;
        let end_col = start_col + max_paste_cols - 1;
        let end_line = if end_editable_row == 0 { header_line } else { sep_line + end_editable_row };
        let start_line = if start_editable_row == 0 { header_line } else { sep_line + start_editable_row };

        // 未扩列时只重建粘贴涉及的行，整表扩列也不能截断不规则行的额外单元格。
        let expand = new_col_count > col_count;
        let first = if expand { header_line } else { start_line };
        let last = if expand { end_line.max(sep_line) } else { end_line };
        let mut rebuilt = Vec::with_capacity(last - first + 1);
        for line_i in first..=last {
            let line = if line_i <= last_line { self.line_text(line_i) } else { String::new() };
            if (line_i == sep_line && !expand) || (line_i > sep_line && line_i < start_line) {
                rebuilt.push(line);
                continue;
            }
            let mut cells: Vec<_> = split_table_cells_with_ranges(&line).into_iter().map(|c| escape_table_cell(&c.text)).collect();
            let required = if line_i <= sep_line { new_col_count } else { end_col + 1 };
            if cells.len() < required {
                let filler = if line_i == sep_line { "---".to_owned() } else { String::new() };
                cells.resize(required, filler);
            }
            if line_i != sep_line && (start_line..=end_line).contains(&line_i) {
                let row = if line_i == header_line { 0 } else { line_i - sep_line };
                for (c_off, raw_val) in grid[row - start_editable_row].iter().enumerate() {
                    let sanitized = raw_val.replace(['\r', '\n'], " ");
                    cells[start_col + c_off] = escape_table_cell(sanitized.trim());
                }
            }
            rebuilt.push(format_table_row(&cells));
        }

        let start = self.line_content_byte_range(first).start;
        let end = self.line_content_byte_range(last.min(last_line)).end;
        self.replace_range(start..end, &rebuilt.join("\n"));

        let end_text = self.line_text(end_line);
        let end_line_start = self.line_content_byte_range(end_line).start;
        let caret = split_table_cells_with_ranges(&end_text)
            .get(end_col)
            .map_or(end_line_start, |c| end_line_start + c.content_range.end);
        self.caret = self.clamp_to_char_boundary(caret);
        self.anchor = self.caret;

        (end_editable_row, end_col)
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            rope: self.rope.clone(),
            caret: self.caret,
            anchor: self.anchor,
            content_id: self.content_id,
            word_count: self.cached_word_count.get(),
        }
    }

    fn push_undo(&mut self) {
        if self.undo_stack.len() >= MAX_UNDO_HISTORY {
            self.undo_stack.pop_front();
        }
        self.undo_stack.push_back(self.snapshot());
        self.redo_stack.clear();
        self.last_undo_merge = None;
    }

    fn apply_snapshot(&mut self, snap: Snapshot) {
        self.rope = snap.rope;
        self.caret = self.clamp_to_char_boundary(snap.caret);
        self.anchor = self.clamp_to_char_boundary(snap.anchor);
        self.content_id = snap.content_id;
        self.cached_word_count.set(snap.word_count);
        self.single_line_streak = None;
        self.last_undo_merge = None;
        self.bump_version();
    }

    fn mark_edited(&mut self) {
        self.cached_word_count.set(None);
        self.single_line_streak = None;
        self.content_id = NEXT_CONTENT_ID.fetch_add(1, Ordering::Relaxed);
        self.bump_version();
    }

    fn clamp_to_char_boundary(&self, byte_idx: usize) -> usize {
        let mut idx = byte_idx.min(self.rope.len_bytes());
        while idx > 0 && !self.is_char_boundary(idx) {
            idx -= 1;
        }
        idx
    }

    fn is_char_boundary(&self, byte_idx: usize) -> bool {
        if byte_idx == 0 || byte_idx == self.rope.len_bytes() {
            return true;
        }
        let ch_idx = self.rope.byte_to_char(byte_idx);
        self.rope.char_to_byte(ch_idx) == byte_idx
    }

    fn bump_version(&mut self) {
        self.last_line_edit = None;
        self.version = self.version.wrapping_add(1);
    }

    /// 共享文本节点，供后台搜索和导出读取当前版本的内容。
    pub fn text_snapshot(&self) -> Rope {
        self.rope.clone()
    }

    /// 仅对紧邻上一版的普通跨行编辑返回首行、旧行数和新行数，均包含首尾边界行。
    pub fn line_edit_since(&self, cached_version: u64) -> Option<(usize, usize, usize)> {
        match self.last_line_edit {
            Some(LastEdit::MultipleLines(first, old, new)) if cached_version.wrapping_add(1) == self.version => {
                Some((first, old, new))
            }
            _ => None,
        }
    }

    /// Byte range of the replacement in the new line, only for one known edit.
    pub(crate) fn replacement_in_line(&self, cached_version: u64) -> Option<Range<usize>> {
        let LastEdit::SingleLine(range) = self.last_line_edit.as_ref()? else { return None };
        if cached_version.wrapping_add(1) != self.version {
            return None;
        }
        let line_start = self.rope.line_to_byte(self.single_line_streak?.1);
        let start = self.rope.char_to_byte(range.start) - line_start;
        let end = self.rope.char_to_byte(range.end) - line_start;
        Some(start..end)
    }

    /// 统计改动区间及其后一个字符的词首，确保插入或删除分隔符时正确拆分或合并单词。
    fn count_word_starts(rope: &Rope, range: Range<usize>) -> usize {
        let mut chars = rope.chars_at(range.start.saturating_sub(1));
        let mut in_word = range.start > 0 && chars.next().is_some_and(|ch| !is_cjk(ch) && ch.is_alphanumeric());
        let mut count = 0;
        for ch in chars.take(range.len() + 1) {
            let cjk = is_cjk(ch);
            let word = !cjk && ch.is_alphanumeric();
            if cjk || (word && !in_word) {
                count += 1;
            }
            in_word = word;
        }
        count
    }

    /// 用撤销快照中的旧字符区间计算字数差和行范围，结构化命令不触发跨行增量排版。
    fn mark_edited_range(&mut self, old_range: Range<usize>, allow_multiline: bool) {
        let previous = self.undo_stack.back().expect("编辑前已保存撤销快照");
        let old = previous.rope.clone();
        let old_wc = previous.word_count;
        self.mark_edited_range_from(&old, old_wc, old_range, allow_multiline);
    }

    fn mark_edited_range_from(
        &mut self,
        old: &Rope,
        old_word_count: Option<usize>,
        old_range: Range<usize>,
        allow_multiline: bool,
    ) {
        let first = old.char_to_line(old_range.start);
        let old_lines = old.char_to_line(old_range.end) - first + 1;
        let new_lines = self.rope.len_lines() - (old.len_lines() - old_lines);
        let replacement = old_range.start..self.rope.len_chars() - (old.len_chars() - old_range.end);
        let word_count = old_word_count.map(|total| {
            let added = Self::count_word_starts(&self.rope, replacement.clone());
            total - Self::count_word_starts(old, old_range) + added
        });
        self.cached_word_count.set(word_count);
        let prev_ver = self.version;
        self.content_id = NEXT_CONTENT_ID.fetch_add(1, Ordering::Relaxed);
        self.bump_version();
        if old_lines == 1 && new_lines == 1 {
            self.last_line_edit = Some(LastEdit::SingleLine(replacement));
            self.single_line_streak = match self.single_line_streak {
                Some((since, prev_line)) if prev_line == first => Some((since, first)),
                _ => Some((prev_ver, first)),
            };
        } else {
            self.single_line_streak = None;
            if allow_multiline {
                self.last_line_edit = Some(LastEdit::MultipleLines(first, old_lines, new_lines));
            }
        }
    }

    /// 同一文稿的单行查询只重搜改动涉及的完整行，合并输入或拆行后按字节差平移后续命中。
    pub fn refresh_matches(&self, query: &str, case_sensitive: bool, version: u64, old_len: usize, previous: &[Range<usize>]) -> Vec<Range<usize>> {
        let (first, count) = if let Some(line) = self.single_line_edit_since(version) {
            (line, 1)
        } else if let Some((first, _, new)) = self.line_edit_since(version) {
            (first, new)
        } else {
            return self.find_matches(query, case_sensitive);
        };
        let start = self.rope.line_to_byte(first);
        let end = self.rope.line_to_byte(first + count);
        if start == 0 && end == self.len_bytes() {
            return self.find_matches(query, case_sensitive);
        }
        let old_end = old_len - (self.len_bytes() - end);
        let prefix = previous.partition_point(|r| r.start < start);
        let suffix = previous.partition_point(|r| r.start < old_end);
        let changed = Self::find_in(self.rope.byte_slice(start..end), query, case_sensitive);
        let mut result = Vec::with_capacity(prefix + changed.len() + (previous.len() - suffix));
        result.extend_from_slice(&previous[..prefix]);
        result.extend(changed.into_iter().map(|r| start + r.start..start + r.end));
        result.extend(previous[suffix..].iter().map(|r| r.start - old_end + end..r.end - old_end + end));
        result
    }

    /// 在整篇文稿或改动行的 Rope 切片中查找，返回相对切片起点的字节范围。
    fn find_in(text: ropey::RopeSlice<'_>, query: &str, case_sensitive: bool) -> Vec<Range<usize>> {
        let mut matches = Vec::new();
        if case_sensitive {
            if query.len() > text.len_bytes() {
                return matches;
            }
            let needle = query.as_bytes();
            let finder = memchr::memmem::Finder::new(needle);
            // 合并短块后再查找，保留可能跨越任意多个块的尾部，已命中部分不再参与匹配。
            let mut window = Vec::new();
            let mut offset = 0;
            let mut chunks = text.chunks().peekable();
            while let Some(chunk) = chunks.next() {
                window.extend_from_slice(chunk.as_bytes());
                if window.len() < needle.len() * 2 && chunks.peek().is_some() {
                    continue;
                }
                let mut consumed = window.len().saturating_sub(needle.len() - 1);
                for pos in finder.find_iter(&window) {
                    let end = pos + needle.len();
                    matches.push(offset + pos..offset + end);
                    consumed = consumed.max(end);
                }
                window.drain(..consumed);
                offset += consumed;
            }
            return matches;
        }

        CaselessPattern::new(query).scan(text.chunks(), |range| {
            matches.push(range);
            true
        });
        matches
    }

    /// 共享当前正文和换行格式，供自动保存线程生成文件内容。
    pub(crate) fn save_snapshot(&self) -> (Rope, bool) {
        (self.rope.clone(), self.use_crlf)
    }
}

enum ListContinuation {
    Continue(String),
    ExitEmptyItem,
}

fn smart_list_continuation(before_caret: &str, full_line: &str) -> Option<ListContinuation> {
    let trimmed_start = before_caret.trim_start_matches([' ', '\t']);
    let indent = &before_caret[..before_caret.len() - trimmed_start.len()];

    // Task item: - [ ] / - [x]
    for marker in ["- [ ] ", "- [x] ", "- [X] ", "* [ ] ", "* [x] ", "* [X] "] {
        if let Some(rest) = trimmed_start.strip_prefix(marker) {
            let bullet = &marker[..1];
            return if rest.trim().is_empty() && full_line.trim().len() <= marker.trim().len() {
                Some(ListContinuation::ExitEmptyItem)
            } else {
                Some(ListContinuation::Continue(format!("{indent}{bullet} [ ] ")))
            };
        }
    }

    // Unordered list: - / * / +
    for marker in ["- ", "* ", "+ "] {
        if let Some(rest) = trimmed_start.strip_prefix(marker) {
            return if rest.trim().is_empty() && full_line.trim().len() <= 1 {
                Some(ListContinuation::ExitEmptyItem)
            } else {
                Some(ListContinuation::Continue(format!("{indent}{marker}")))
            };
        }
    }

    // Blockquote: >
    if let Some(rest) = trimmed_start.strip_prefix("> ") {
        return if rest.trim().is_empty() && full_line.trim() == ">" {
            Some(ListContinuation::ExitEmptyItem)
        } else {
            Some(ListContinuation::Continue(format!("{indent}> ")))
        };
    }

    // Ordered list: 1. / 2.
    let digits_len = trimmed_start
        .bytes()
        .take_while(|b| b.is_ascii_digit())
        .count();
    if digits_len > 0 && trimmed_start[digits_len..].starts_with(". ") {
        let num: usize = trimmed_start[..digits_len].parse().ok()?;
        let rest = &trimmed_start[digits_len + 2..];
        return if rest.trim().is_empty() && full_line.trim().len() <= digits_len + 1 {
            Some(ListContinuation::ExitEmptyItem)
        } else {
            Some(ListContinuation::Continue(format!("{indent}{}. ", num + 1)))
        };
    }

    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CharClass {
    Whitespace,
    Word,
    Cjk,
    Punct,
}

fn char_class(ch: char) -> CharClass {
    if ch.is_whitespace() {
        CharClass::Whitespace
    } else if is_cjk(ch) {
        CharClass::Cjk
    } else if ch.is_alphanumeric() || ch == '_' {
        CharClass::Word
    } else {
        CharClass::Punct
    }
}

fn is_cjk(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0x3040..=0x30FF
            | 0xAC00..=0xD7AF
    )
}

fn escape_table_cell(text: &str) -> String {
    text.replace('|', "\\|")
}

fn format_table_row(cells: &[String]) -> String {
    let mut out = String::from("|");
    for cell in cells {
        out.push(' ');
        out.push_str(cell);
        out.push_str(" |");
    }
    out
}

/// Normalizes CRLF/CR and Unicode line breaks (`U+000B`, `U+000C`, `U+0085`, `U+2028`, `U+2029`)
/// to `\n` so Ropey's line count always matches `\n`-based Markdown line classification 1:1.
pub(crate) fn normalize_newlines(s: &str) -> String {
    let needs_norm = s.chars().any(|c| {
        matches!(
            c,
            '\r' | '\u{000B}' | '\u{000C}' | '\u{0085}' | '\u{2028}' | '\u{2029}'
        )
    });
    if !needs_norm {
        return s.to_owned();
    }
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push('\n');
            }
            '\u{000B}' | '\u{000C}' | '\u{0085}' | '\u{2028}' | '\u{2029}' => out.push('\n'),
            other => out.push(other),
        }
    }
    out
}

/// 文内查找和工作区搜索共享同一套大小写匹配规则，分配量只随查询词增长。
pub(crate) struct CaselessPattern {
    needle: Vec<char>,
    prefix: Vec<usize>,
    starts: Vec<Option<usize>>,
}

impl CaselessPattern {
    /// 预处理非空查询词，前缀表和位置缓冲区可在多行之间复用。
    pub(crate) fn new(query: &str) -> Self {
        // KMP 前缀表仅随查询长度增长，直接遍历 Rope，保留跨块和跨行匹配。
        let needle: Vec<char> = query.chars().flat_map(char::to_lowercase).collect();
        let mut prefix = vec![0; needle.len()];
        for i in 1..needle.len() {
            let mut len = prefix[i - 1];
            while len > 0 && needle[i] != needle[len] {
                len = prefix[len - 1];
            }
            prefix[i] = len + usize::from(needle[i] == needle[len]);
        }

        // 只记录最近一个查询长度的原文字节位置，大小写展开的中间位置不能作为匹配边界。
        let starts = vec![None; needle.len()];
        Self { needle, prefix, starts }
    }

    /// 每次从头扫描一段连续文本，命中回调返回 false 时立即停止。
    pub(crate) fn scan<'a>(&mut self, chunks: impl Iterator<Item = &'a str>, mut on_match: impl FnMut(Range<usize>) -> bool) {
        let Self { needle, prefix, starts } = self;
        let mut slot = 0;
        let mut matched = 0;
        let mut byte = 0;
        for chunk in chunks {
            for (offset, ch) in chunk.char_indices() {
                // ASCII 和中日韩字符无需展开即可排除不匹配的首字符。
                if matched == 0 && (ch.is_ascii() || is_cjk(ch)) && ch.to_ascii_lowercase() != needle[0] {
                    continue;
                }
                let start = byte + offset;
                let end = start + ch.len_utf8();
                let lowered = ch.to_lowercase();
                let parts = lowered.len();
                for (part, lc) in lowered.enumerate() {
                    starts[slot] = (part == 0).then_some(start);
                    slot += 1;
                    if slot == needle.len() {
                        slot = 0;
                    }
                    while matched > 0 && lc != needle[matched] {
                        matched = prefix[matched - 1];
                    }
                    if lc == needle[matched] {
                        matched += 1;
                    }
                    if matched == needle.len() {
                        if part + 1 == parts && let Some(start) = starts[slot] {
                            if !on_match(start..end) {
                                return;
                            }
                            matched = 0;
                        } else {
                            matched = prefix[matched - 1];
                        }
                    }
                }
            }
            byte += chunk.len();
        }
    }
}

/// 手动和后台保存共用同一套换行还原规则。
pub(crate) fn format_save_text(rope: &Rope, use_crlf: bool) -> String {
    let text = rope.to_string();
    if use_crlf {
        text.replace('\n', "\r\n")
    } else {
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insert_and_delete_cjk_safely() {
        let mut buf = DocumentBuffer::new("你好");
        buf.set_caret(buf.len_bytes(), false);
        buf.insert_text("世界！");
        assert_eq!(buf.text(), "你好世界！");
        assert_eq!(buf.word_count(), 4);

        buf.backspace();
        assert_eq!(buf.text(), "你好世界");

        buf.move_left(true);
        buf.move_left(true);
        assert_eq!(buf.selected_text(), "世界");
        buf.insert_text("Vellir");
        assert_eq!(buf.text(), "你好Vellir");
        assert_eq!(buf.word_count(), 3);
    }

    #[test]
    fn undo_and_redo_preserve_text_and_caret() {
        let mut buf = DocumentBuffer::new("");
        buf.insert_text("# 标题");
        buf.insert_text("\n正文");
        assert_eq!(buf.text(), "# 标题\n正文");

        assert!(buf.undo());
        assert_eq!(buf.text(), "# 标题");
        assert!(buf.undo());
        assert_eq!(buf.text(), "");
        assert!(buf.redo());
        assert_eq!(buf.text(), "# 标题");
    }

    #[test]
    fn smart_list_continuation_works() {
        let mut buf = DocumentBuffer::new("- 第一项");
        buf.set_caret(buf.len_bytes(), false);
        buf.insert_newline_smart();
        assert_eq!(buf.text(), "- 第一项\n- ");

        // Pressing enter on an empty bullet exits the list cleanly.
        buf.insert_newline_smart();
        assert_eq!(buf.text(), "- 第一项\n");
    }

    #[test]
    fn ordered_list_increments_number() {
        let mut buf = DocumentBuffer::new("1. First");
        buf.set_caret(buf.len_bytes(), false);
        buf.insert_newline_smart();
        assert_eq!(buf.text(), "1. First\n2. ");
    }

    #[test]
    fn inline_wrap_and_heading_shortcuts_work() {
        let mut buf = DocumentBuffer::new("你好世界");
        buf.set_selection(0, "你好".len());
        buf.toggle_inline_wrap("**");
        assert_eq!(buf.text(), "**你好**世界");
        buf.toggle_inline_wrap("**");
        assert_eq!(buf.text(), "你好世界");

        buf.set_heading_level(2);
        assert_eq!(buf.text(), "## 你好世界");
        buf.set_heading_level(2);
        assert_eq!(buf.text(), "你好世界");
    }

    #[test]
    fn table_row_col_and_align_operations_stay_lossless() {
        let mut buf = DocumentBuffer::new("| A | B |\n| --- | --- |\n| 1 | 2 |");
        buf.table_insert_row_after(2, 2);
        assert_eq!(buf.line_count(), 4);
        assert_eq!(buf.line_text(3), "|  |  |");

        buf.table_add_column(0, 1, 3);
        assert_eq!(buf.line_text(0), "| A | B |  |");
        assert_eq!(buf.line_text(1), "| --- | --- | --- |");

        buf.table_set_column_align(1, 1, TableAlign::Center);
        assert_eq!(buf.line_text(1), "| --- | :---: | --- |");

        buf.table_delete_column(0, 3, 2);
        assert_eq!(buf.line_text(0), "| A | B |");
    }

    #[test]
    fn find_and_replace_handles_cjk_and_case_insensitivity() {
        let mut buf = DocumentBuffer::new("Hello 世界, hello RUST, HELLO!");
        let ci = buf.find_matches("hello", false);
        assert_eq!(ci.len(), 3);
        let cs = buf.find_matches("hello", true);
        assert_eq!(cs.len(), 1);

        let count = buf.replace_all(&ci, "Hi");
        assert_eq!(count, 3);
        assert_eq!(buf.text(), "Hi 世界, Hi RUST, Hi!");
        assert!(buf.undo());
        assert_eq!(buf.text(), "Hello 世界, hello RUST, HELLO!");
    }

    #[test]
    fn toggle_inline_wrap_between_cjk_and_emoji_does_not_panic() {
        for marker in ["**", "*", "`", "~~"] {
            let mut buf = DocumentBuffer::new("中文");
            buf.set_caret("中".len(), false);
            buf.toggle_inline_wrap(marker);
            assert_eq!(buf.text(), format!("中{marker}{marker}文"));
            buf.toggle_inline_wrap(marker);
            assert_eq!(buf.text(), "中文");
        }

        let mut emoji = DocumentBuffer::new("😀🎉");
        emoji.set_caret("😀".len(), false);
        emoji.toggle_inline_wrap("**");
        assert_eq!(emoji.text(), "😀****🎉");
    }

    #[test]
    fn undo_to_saved_clears_dirty_preserves_crlf_and_normalizes_unicode_breaks() {
        let mut buf = DocumentBuffer::new("第一行\r\n第二行");
        assert!(!buf.is_dirty());
        buf.insert_text("前缀");
        assert!(buf.is_dirty());
        assert_eq!(buf.text_for_save(), "前缀第一行\r\n第二行");

        assert!(buf.undo());
        assert!(!buf.is_dirty());
        assert_eq!(buf.text_for_save(), "第一行\r\n第二行");

        let unicode_breaks = DocumentBuffer::new("a\u{2028}b\u{000C}c");
        assert_eq!(unicode_breaks.line_count(), 3);
        assert_eq!(unicode_breaks.text(), "a\nb\nc");
    }

    #[test]
    fn table_add_and_delete_column_preserve_escaped_pipes() {
        let mut buf = DocumentBuffer::new("| Col |\n| --- |\n| a\\|b |");
        buf.table_add_column(0, 1, 2);
        assert_eq!(buf.text(), "| Col |  |\n| --- | --- |\n| a\\|b |  |");
        buf.table_delete_column(0, 2, 1);
        assert_eq!(buf.text(), "| Col |\n| --- |\n| a\\|b |");
    }

    #[test]
    fn table_clear_rect_delete_rows_and_paste_tsv_are_lossless_and_atomic() {
        let initial = "| Name | Score | Note |\n| :--- | :---: | ---: |\n| Alice | 95 | ok |\n| Bob | 88 | good |\n| Carol | 91 | fine |";
        let mut buf = DocumentBuffer::new(initial);

        // 1. Clear 2x2 sub-rectangle (rows 1..=2, cols 0..=1) while keeping col 2 and pipes intact.
        buf.table_replace_rect(&[2, 3], 0, 1, "");
        assert_eq!(buf.line_text(2), "|  |  | ok |");
        assert_eq!(buf.line_text(3), "|  |  | good |");
        assert_eq!(buf.line_text(4), "| Carol | 91 | fine |");

        // Single undo restores all cleared cells cleanly.
        assert!(buf.undo());
        assert_eq!(buf.text(), initial);

        // 2. Delete multiple body rows in one atomic undo step.
        buf.table_delete_body_rows(&[2, 4], 0);
        assert_eq!(buf.line_count(), 3);
        assert_eq!(buf.line_text(2), "| Bob | 88 | good |");
        assert!(buf.undo());
        assert_eq!(buf.text(), initial);

        // 3. Paste a 3x3 TSV grid starting at (row=2, col=1) -> auto-expands rows & columns and escapes `|`.
        let grid = vec![
            vec!["100".to_owned(), "a|b".to_owned(), "extra1".to_owned()],
            vec!["200".to_owned(), "c".to_owned(), "extra2".to_owned()],
            vec!["300".to_owned(), "d".to_owned(), "extra3".to_owned()],
        ];
        let (end_r, end_c) = buf.table_paste_tsv(0, 1, 4, 3, 2, 1, &grid);
        assert_eq!((end_r, end_c), (4, 3));
        assert_eq!(buf.line_count(), 6);
        assert_eq!(buf.line_text(1), "| :--- | :---: | ---: | --- |");
        assert_eq!(buf.line_text(3), "| Bob | 100 | a\\|b | extra1 |");
        assert_eq!(buf.line_text(4), "| Carol | 200 | c | extra2 |");
        assert_eq!(buf.line_text(5), "|  | 300 | d | extra3 |");
        assert!(buf.undo());
        assert_eq!(buf.text(), initial);

        // 4. Atomic multi-column align and multi-column delete (preserving at least 1 column).
        buf.table_set_columns_align(1, 0, 2, TableAlign::Right);
        assert_eq!(buf.line_text(1), "| ---: | ---: | ---: |");
        assert!(buf.undo());
        assert_eq!(buf.text(), initial);

        buf.table_delete_columns(0, 4, 0, 2); // attempts all 3 cols -> safely keeps last col!
        assert_eq!(buf.line_text(0), "| Note |");
        assert_eq!(buf.line_text(2), "| ok |");
        assert!(buf.undo());
        assert_eq!(buf.text(), initial);
    }

    #[test]
    fn case_insensitive_find_never_emits_zero_length_matches() {
        let buf = DocumentBuffer::new("İstanbul");
        let matches = buf.find_matches("i", false);
        assert!(matches.iter().all(|r| r.start < r.end));

        let buf2 = DocumentBuffer::new("Aİ 中İ aİb");
        assert!(buf2.find_matches("ai", false).is_empty());
        assert!(buf2.find_matches("中i", false).is_empty());
    }

    #[test]
    fn single_line_edit_streak_tracks_and_invalidates_accurately() {
        let mut buf = DocumentBuffer::new("line 0\nline 1\nline 2");
        let v0 = buf.version();
        assert_eq!(buf.single_line_edit_since(v0), None);

        // Consecutive edits on line 1 preserve the streak since v0.
        let l1_start = buf.line_content_byte_range(1).start;
        buf.set_caret(l1_start, false);
        buf.insert_text("A");
        let v1 = buf.version();
        buf.insert_text("B");
        assert_eq!(buf.single_line_edit_since(v0), Some(1));
        assert_eq!(buf.single_line_edit_since(v1), Some(1));

        // Moving to line 2 starts a fresh streak from v2; older v0 consumer must fall back.
        let v2 = buf.version();
        let l2_start = buf.line_content_byte_range(2).start;
        buf.set_caret(l2_start, false);
        buf.insert_text("C");
        assert_eq!(buf.single_line_edit_since(v2), Some(2));
        assert_eq!(buf.single_line_edit_since(v0), None);

        // Inserting a newline or undoing always clears the single-line streak.
        let v3 = buf.version();
        buf.insert_text("\n");
        assert_eq!(buf.single_line_edit_since(v3), None);

        let v4 = buf.version();
        assert!(buf.undo());
        assert_eq!(buf.single_line_edit_since(v4), None);
    }

    // 粘贴时保留未涉及的原文，覆盖同一行的额外列、跨表头粘贴及自动增行。
    #[test]
    fn paste_preserves_extra_cells_and_surrounding_text() {
        let initial = "| A | B |\n| :--- | ---: |\n|甲|乙|未选中|\n| 丙 | 丁 | a\\|b |\n正文";
        let mut buf = DocumentBuffer::new(initial);
        let grid = vec![vec!["戊".into(), "己".into()]];
        buf.table_paste_tsv(0, 1, 3, 2, 2, 0, &grid);
        assert_eq!(buf.line_text(2), "|甲|乙|未选中|");
        assert_eq!(buf.line_text(3), "| 戊 | 己 | a\\|b |");
        assert!(buf.undo());
        assert_eq!(buf.text(), initial);
        let grid = vec![vec!["一".into()]; 4];
        buf.table_paste_tsv(0, 1, 3, 2, 0, 1, &grid);
        assert_eq!(buf.line_text(0), "| A | 一 |");
        assert_eq!(buf.line_text(1), "| :--- | ---: |");
        assert_eq!(buf.line_text(2), "| 甲 | 一 | 未选中 |");
        assert_eq!(buf.line_text(4), "|  | 一 |");
        assert_eq!(buf.line_text(5), "正文");
        assert!(buf.undo());
        assert_eq!(buf.text(), initial);
    }

    /// 对照整篇统计，检查词内拆合、中日韩文字、空行、格式命令和撤销重做的缓存。
    #[test]
    fn incremental_word_count_survives_edits_and_history() {
        let mut buf = DocumentBuffer::new("AlphaBeta中文 123\nかな\n");
        assert_eq!(buf.word_count(), 6);
        let check = |buf: &DocumentBuffer| {
            let expected = DocumentBuffer::new(&buf.text()).word_count();
            assert_eq!(buf.cached_word_count.get(), Some(expected));
        };
        buf.set_caret(5, false);
        buf.insert_newline_smart();
        check(&buf);
        buf.backspace();
        check(&buf);
        buf.insert_text(" 中文🙂\r\n\n");
        check(&buf);
        buf.set_selection(buf.line_content_byte_range(3).start, 3);
        buf.delete_selection();
        check(&buf);
        buf.set_selection(1, 2);
        buf.toggle_inline_wrap("**");
        check(&buf);
        buf.toggle_inline_wrap("**");
        check(&buf);
        buf.insert_link();
        check(&buf);
        buf.set_heading_level(2);
        check(&buf);
        buf.replace_range(0..buf.len_bytes(), "one\ntwo");
        check(&buf);
        buf.set_caret(3, false);
        buf.delete_forward();
        assert_eq!(buf.cached_word_count.get(), Some(1));
        assert!(buf.undo());
        assert_eq!(buf.cached_word_count.get(), Some(2));
        assert!(buf.redo());
        assert_eq!(buf.cached_word_count.get(), Some(1));
        buf.select_all();
        buf.delete_selection();
        assert_eq!(buf.cached_word_count.get(), Some(0));
        buf.insert_text("中文");
        assert_eq!(buf.cached_word_count.get(), Some(2));
        buf.replace_all(&buf.find_matches("中文", true), "text");
        assert_eq!(buf.word_count(), 1);
    }

    /// 跨行差量包含编辑两端的逻辑行，单行、非相邻版本和结构化编辑不应复用。
    #[test]
    fn line_edit_ranges_only_describe_the_previous_plain_edit() {
        let mut buf = DocumentBuffer::new("首行\nabc\n尾行");
        buf.set_caret(buf.line_content_byte_range(1).start + 1, false);
        let v0 = buf.version();
        buf.insert_text("\r\n中\u{2028}");
        assert_eq!(buf.line_edit_since(v0), Some((1, 1, 3)));
        assert_eq!(buf.line_edit_since(buf.version()), None);
        let v1 = buf.version();
        buf.backspace();
        assert_eq!(buf.line_edit_since(v0), None);
        assert_eq!(buf.line_edit_since(v1), Some((2, 2, 1)));
        buf.set_caret(buf.line_content_byte_range(1).end, false);
        let v2 = buf.version();
        buf.delete_forward();
        assert_eq!(buf.line_edit_since(v2), Some((1, 2, 1)));
        buf.set_selection(buf.len_bytes(), buf.line_content_byte_range(1).start);
        let v3 = buf.version();
        buf.insert_text("line\n");
        assert_eq!(buf.line_edit_since(v3), Some((1, 2, 2)));
        buf.select_all();
        let v4 = buf.version();
        buf.delete_selection();
        assert_eq!(buf.line_edit_since(v4), Some((0, 3, 1)));
        let v5 = buf.version();
        assert!(buf.undo());
        assert_eq!(buf.line_edit_since(v5), None);
        let v6 = buf.version();
        assert!(buf.redo());
        assert_eq!(buf.line_edit_since(v6), None);
        let v7 = buf.version();
        buf.insert_text("x");
        assert_eq!(buf.line_edit_since(v7), None);
        let v8 = buf.version();
        buf.replace_range(0..1, "a\nb");
        assert_eq!(buf.line_edit_since(v8), None);
    }

    /// 大小写展开只能按完整原字符匹配，跨 Rope 块和换行也要返回原文的字节边界。
    #[test]
    fn insensitive_find_preserves_unicode_boundaries_across_chunks() {
        let mut buf = DocumentBuffer::new("🙂İi\u{307}İ İx\u{307}x");
        assert_eq!(buf.find_matches("İ", false), vec![4..6, 6..9, 9..11, 12..14]);
        assert_eq!(buf.find_matches("i", false), vec![6..7]);
        assert_eq!(buf.find_matches("\u{307}x", false), vec![15..18]);
        assert_eq!(buf.replace_all(&buf.find_matches("i\u{307}", false), "A"), 4);
        assert_eq!(buf.text(), "🙂AAA Ax\u{307}x");

        let long = "Ab".repeat(1200);
        let text = format!("中{long}\nÉ{long}\né");
        let query = format!("{}\né", long.to_lowercase());
        let buf = DocumentBuffer::new(&text);
        let mid = "中".len() + query.len();
        assert_eq!(buf.find_matches(&query, false), vec!["中".len()..mid, mid..text.len()]);
        assert_eq!(DocumentBuffer::new("aaaaaB").find_matches("aaab", false), vec![2..6]);
    }

    /// 验证不同来源的换行符归一化后，增量范围与 Rope 的真实行数一致。
    #[test]
    fn line_edit_ranges_follow_normalized_breaks() {
        for separator in ["\r", "\r\n", "\u{000b}", "\u{000c}", "\u{0085}", "\u{2028}", "\u{2029}"] {
            let mut buf = DocumentBuffer::new(&format!("a{separator}b"));
            buf.set_caret(buf.len_bytes(), false);
            let before = buf.version();
            buf.insert_text(separator);
            assert_eq!(buf.text(), "a\nb\n");
            assert_eq!(buf.line_count(), 3);
            assert_eq!(buf.single_line_edit_since(before), None);
            assert_eq!(buf.line_edit_since(before), Some((1, 1, 2)));
            let split = buf.version();
            buf.backspace();
            assert_eq!(buf.line_edit_since(split), Some((1, 2, 1)));
            assert_eq!(buf.line_count(), 2);
            let merged = buf.version();
            buf.insert_text("c");
            assert_eq!(buf.single_line_edit_since(merged), Some(1));
        }
    }

    #[test]
    fn undo_coalescing_groups_typing_and_preserves_word_count_and_clean_save() {
        let mut buf = DocumentBuffer::new("");
        assert!(!buf.is_dirty());
        for ch in ["h", "e", "l", "l", "o"] {
            buf.insert_text(ch);
        }
        assert_eq!(buf.text(), "hello");
        assert_eq!(buf.word_count(), 1);
        // Single undo reverts the coalesced typing burst back to the clean saved state.
        assert!(buf.undo());
        assert_eq!(buf.text(), "");
        assert!(!buf.is_dirty());
        assert_eq!(buf.word_count(), 0);

        // Space breaks the coalescing group into separate words.
        for ch in ["a", "b", " ", "c", "d"] {
            buf.insert_text(ch);
        }
        assert_eq!(buf.text(), "ab cd");
        assert_eq!(buf.word_count(), 2);
        assert!(buf.undo());
        assert_eq!(buf.text(), "ab ");
        assert_eq!(buf.word_count(), 1);
    }

    #[test]
    fn streaming_case_sensitive_find_handles_multi_chunk_boundaries() {
        let filler = "x".repeat(1500);
        let text = format!("{filler}Needle{filler}Needle");
        let buf = DocumentBuffer::new(&text);
        let hits = buf.find_matches("Needle", true);
        assert_eq!(hits.len(), 2);
        assert_eq!(&text[hits[0].clone()], "Needle");
        assert_eq!(&text[hits[1].clone()], "Needle");
        assert_eq!(hits[0].start, 1500);
        assert_eq!(hits[1].start, 1500 + 6 + 1500);
    }

    #[test]
    fn reload_preserves_undo_checkbox_preserves_caret_and_indent_lines_works() {
        let mut buf = DocumentBuffer::new("- [ ] Task\nSecond line");
        let end = buf.len_bytes();
        buf.set_caret(end, false);
        buf.replace_range_preserving_caret(2..5, "[x]");
        assert_eq!(buf.text(), "- [x] Task\nSecond line");
        assert_eq!(buf.caret(), end);

        buf.select_all();
        assert!(buf.indent_lines(false));
        assert_eq!(buf.text(), "  - [x] Task\n  Second line");
        assert!(buf.indent_lines(true));
        assert_eq!(buf.text(), "- [x] Task\nSecond line");

        buf.reload_from_disk("External update");
        assert_eq!(buf.text(), "External update");
        assert!(!buf.is_dirty());
        assert!(buf.undo());
        assert_eq!(buf.text(), "- [x] Task\nSecond line");
    }

    /// 删列按表头对齐短行，同时保留多出的单元格、修复短分隔行并支持整步撤销。
    #[test]
    fn sparse_table_edits_do_not_expand_untouched_columns() {
        let doc = format!("{}|\n{}|\n|a|b|\n|c|d|", "|h".repeat(200), "|---".repeat(200));
        let mut buffer = DocumentBuffer::new(&doc);
        buffer.table_delete_column(0, 3, 110);
        assert_eq!(buffer.line_text(2), "|a|b|");
        assert!(buffer.undo());
        buffer.table_paste_tsv(0, 1, 3, 200, 1, 0, &[vec!["x".into(), "y".into()]]);
        assert_eq!(buffer.line_text(2), "| x | y |");
        assert!(buffer.undo());
        buffer.table_paste_tsv(0, 1, 3, 200, 2, 199, &[vec!["x".into(), "y".into()]]);
        assert_eq!(buffer.line_text(2), "|a|b|");
        assert!(buffer.undo());
        assert_eq!(buffer.text(), doc);
    }

    #[test]
    fn deleting_column_keeps_short_and_long_rows_aligned() {
        let doc = "| 姓名 | 金额 |\n| --- | --- |\n| 张三 |\n| 李四 | 500 | 备注 |";
        let mut buf = DocumentBuffer::new(doc);
        buf.table_delete_column(0, 3, 0);
        assert_eq!(buf.text(), "| 金额 |\n| --- |\n|  |\n| 500 | 备注 |");
        assert!(buf.undo());
        assert_eq!(buf.text(), doc);

        // 分隔行列数少于表头时，删列后分隔行仍须保持有效（不能补成空单元格）。
        let short_sep = "| A | B | C |\n| --- | --- |\n| 1 | 2 | 3 |";
        let mut buf2 = DocumentBuffer::new(short_sep);
        buf2.table_delete_column(0, 2, 0);
        assert_eq!(buf2.text(), "| B | C |\n| --- | --- |\n| 2 | 3 |");

        // 分隔行列数多于表头时，按最大列数对齐删列。
        let wide_sep = "| A |\n| --- | --- |\n| 1 | 2 |";
        let mut buf3 = DocumentBuffer::new(wide_sep);
        buf3.table_delete_column(0, 2, 0);
        assert_eq!(buf3.text(), "|  |\n| --- |\n| 2 |");
    }

    /// 长查询跨多个块时，查找和全部替换都按原文的非重叠字节范围执行。
    #[test]
    fn exact_search_across_many_chunks() {
        let word = "甲".repeat(800);
        let doc = format!("A{word}{word}甲");
        let mut buf = DocumentBuffer::new(&doc);
        assert!(buf.text_snapshot().chunks().count() > 3);
        assert_eq!(buf.find_matches(&word, true), vec![1..2401, 2401..4801]);
        assert_eq!(buf.replace_all(&buf.find_matches(&word, true), "乙"), 2);
        assert_eq!(buf.text(), "A乙乙甲");
        assert!(buf.undo());
        for size in [1, 2, 30, 331, 700, 1600, 1602] {
            let query = "甲".repeat(size);
            let expected: Vec<_> = doc.match_indices(&query).map(|(i, _)| i..i + query.len()).collect();
            assert_eq!(buf.find_matches(&query, true), expected);
        }
    }

    /// 跨块命中、相邻命中和删除替换都应保持未匹配原文，且一次撤销可恢复。
    #[test]
    fn replace_all_streams_across_chunks() {
        let text = format!("前缀{}后缀", "012345中a中a\n".repeat(2000));
        for (query, replacement) in [("中a", ""), ("中a\n0", "新\n值"), ("0", "0🙂"), ("后缀", "尾")] {
            let mut buf = DocumentBuffer::new(&text);
            let matches = buf.find_matches(query, true);
            assert_eq!(buf.replace_all(&matches, replacement), text.matches(query).count());
            assert_eq!(buf.text(), text.replace(query, replacement));
            assert!(buf.undo());
            assert_eq!(buf.text(), text);
        }
    }
}
