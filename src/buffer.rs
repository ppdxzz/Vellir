use std::cell::Cell;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};

use ropey::Rope;

use crate::markdown::{TableAlign, split_table_cells_with_ranges};

const MAX_UNDO_HISTORY: usize = 200;

static NEXT_DOC_ID: AtomicU64 = AtomicU64::new(1);
static NEXT_CONTENT_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone)]
struct Snapshot {
    /// `ropey::Rope::clone()` is O(1) structural sharing via Arc — zero full-text copying!
    rope: Rope,
    caret: usize,
    anchor: usize,
    content_id: u64,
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
    undo_stack: Vec<Snapshot>,
    redo_stack: Vec<Snapshot>,
    content_id: u64,
    saved_content_id: u64,
    version: u64,
    /// Tracks consecutive edits confined to a single line (no `\n` added/removed) as
    /// `(since_version, line_idx)` so layout & outline can update in O(1) while typing.
    single_line_streak: Option<(u64, usize)>,
    cached_word_count: Cell<(u64, usize)>,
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
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            content_id,
            saved_content_id: content_id,
            version: 1,
            single_line_streak: None,
            cached_word_count: Cell::new((0, 0)),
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

    pub fn mark_saved(&mut self) {
        self.saved_content_id = self.content_id;
    }

    /// Returns document text preserving original CRLF line endings if the file used CRLF.
    pub fn text_for_save(&self) -> String {
        let text = self.rope.to_string();
        if self.use_crlf {
            text.replace('\n', "\r\n")
        } else {
            text
        }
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

    /// CJK-aware word/character count (cached per document version for O(1) status-bar frames).
    pub fn word_count(&self) -> usize {
        let (cached_ver, cached_val) = self.cached_word_count.get();
        if cached_ver == self.version {
            return cached_val;
        }
        let mut count = 0usize;
        let mut in_latin_word = false;
        for ch in self.rope.chars() {
            if is_cjk(ch) {
                if in_latin_word {
                    in_latin_word = false;
                }
                count += 1;
            } else if ch.is_alphanumeric() {
                if !in_latin_word {
                    count += 1;
                    in_latin_word = true;
                }
            } else {
                in_latin_word = false;
            }
        }
        self.cached_word_count.set((self.version, count));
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
    }

    pub fn set_selection(&mut self, anchor: usize, caret: usize) {
        self.anchor = self.clamp_to_char_boundary(anchor);
        self.caret = self.clamp_to_char_boundary(caret);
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
        self.push_undo();
        let range = self.selection_range();
        let start_char = self.rope.byte_to_char(range.start);
        let end_char = self.rope.byte_to_char(range.end);
        let start_line = self.rope.char_to_line(start_char);
        let end_line = self.rope.char_to_line(end_char);
        if start_char != end_char {
            self.rope.remove(start_char..end_char);
        }
        self.rope.insert(start_char, &text);
        let new_caret = range.start + text.len();
        self.caret = new_caret;
        self.anchor = new_caret;
        if start_line == end_line && !text.contains('\n') {
            self.mark_edited_single_line(start_line);
        } else {
            self.mark_edited();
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
                    self.mark_edited_single_line(line_idx);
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
        self.push_undo();
        let end_char = self.rope.byte_to_char(self.caret);
        let start_char = end_char - 1;
        let removed_nl = self.rope.char(start_char) == '\n';
        let line_idx = self.rope.char_to_line(start_char);
        let new_caret = self.rope.char_to_byte(start_char);
        self.rope.remove(start_char..end_char);
        self.caret = new_caret;
        self.anchor = new_caret;
        if !removed_nl {
            self.mark_edited_single_line(line_idx);
        } else {
            self.mark_edited();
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
        let removed_nl = self.rope.char(start_char) == '\n';
        let line_idx = self.rope.char_to_line(start_char);
        self.rope.remove(start_char..end_char);
        if !removed_nl {
            self.mark_edited_single_line(line_idx);
        } else {
            self.mark_edited();
        }
    }

    pub fn delete_selection(&mut self) -> String {
        let range = self.selection_range();
        if range.is_empty() {
            return String::new();
        }
        let removed = self.selected_text();
        self.push_undo();
        let start_char = self.rope.byte_to_char(range.start);
        let end_char = self.rope.byte_to_char(range.end);
        let start_line = self.rope.char_to_line(start_char);
        let end_line = self.rope.char_to_line(end_char);
        self.rope.remove(start_char..end_char);
        self.caret = range.start;
        self.anchor = range.start;
        if start_line == end_line {
            self.mark_edited_single_line(start_line);
        } else {
            self.mark_edited();
        }
        removed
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
        let Some(prev) = self.undo_stack.pop() else {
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
        self.undo_stack.push(self.snapshot());
        self.apply_snapshot(next);
        true
    }

    /// Finds all non-overlapping byte ranges matching `query` in the document (UTF-8 & CJK safe).
    pub fn find_matches(&self, query: &str, case_sensitive: bool) -> Vec<Range<usize>> {
        if query.is_empty() {
            return Vec::new();
        }
        let text = self.rope.to_string();
        let mut matches = Vec::new();
        if case_sensitive {
            let mut offset = 0usize;
            while let Some(pos) = text[offset..].find(query) {
                let start = offset + pos;
                let end = start + query.len();
                matches.push(start..end);
                offset = end;
            }
            return matches;
        }

        // Case-insensitive search preserving exact byte offsets in `text`.
        let needle: Vec<char> = query.chars().flat_map(char::to_lowercase).collect();
        if needle.is_empty() {
            return matches;
        }
        let chars_with_idx: Vec<(usize, char)> = text.char_indices().collect();
        let mut i = 0usize;
        while i < chars_with_idx.len() {
            let mut ci = i;
            let mut ni = 0usize;
            while ci < chars_with_idx.len() && ni < needle.len() {
                let mut next_ni = ni;
                let mut matched_char = true;
                for lc in chars_with_idx[ci].1.to_lowercase() {
                    if next_ni >= needle.len() || lc != needle[next_ni] {
                        matched_char = false;
                        break;
                    }
                    next_ni += 1;
                }
                if !matched_char {
                    break;
                }
                ni = next_ni;
                ci += 1;
            }
            if ni == needle.len() && ci > i {
                let start = chars_with_idx[i].0;
                let end = if ci < chars_with_idx.len() {
                    chars_with_idx[ci].0
                } else {
                    text.len()
                };
                matches.push(start..end);
                i = ci;
            } else {
                i += 1;
            }
        }
        matches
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
        let start_line = self.rope.char_to_line(s_char);
        let end_line = self.rope.char_to_line(e_char);
        if s_char != e_char {
            self.rope.remove(s_char..e_char);
        }
        self.rope.insert(s_char, &norm);
        let new_pos = start + norm.len();
        self.anchor = new_pos;
        self.caret = new_pos;
        if start_line == end_line && !norm.contains('\n') {
            self.mark_edited_single_line(start_line);
        } else {
            self.mark_edited();
        }
    }

    /// Replaces every occurrence of `query` with `replacement` in a single atomic undo step.
    pub fn replace_all(&mut self, query: &str, replacement: &str, case_sensitive: bool) -> usize {
        let matches = self.find_matches(query, case_sensitive);
        if matches.is_empty() {
            return 0;
        }
        let norm = normalize_newlines(replacement);
        let old = self.rope.to_string();
        let mut rebuilt = String::with_capacity(old.len());
        let mut last = 0usize;
        for m in &matches {
            rebuilt.push_str(&old[last..m.start]);
            rebuilt.push_str(&norm);
            last = m.end;
        }
        rebuilt.push_str(&old[last..]);

        self.push_undo();
        self.rope = Rope::from_str(&rebuilt);
        let clamped = self.clamp_to_char_boundary(self.caret.min(rebuilt.len()));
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
        let start_line = self.rope.char_to_line(s_char);
        let end_line = self.rope.char_to_line(e_char);
        let single_line = start_line == end_line && !marker.contains('\n');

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
            if single_line {
                self.mark_edited_single_line(start_line);
            } else {
                self.mark_edited();
            }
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
        if single_line {
            self.mark_edited_single_line(start_line);
        } else {
            self.mark_edited();
        }
    }

    /// Wraps the current selection in `[selection](url)` (selecting `url`), or inserts `[](url)`
    /// with the caret positioned inside `[]`.
    pub fn insert_link(&mut self) {
        let range = self.selection_range();
        let selected = self.selected_text();
        self.push_undo();
        let s_char = self.rope.byte_to_char(range.start);
        let e_char = self.rope.byte_to_char(range.end);
        let start_line = self.rope.char_to_line(s_char);
        let end_line = self.rope.char_to_line(e_char);
        if s_char != e_char {
            self.rope.remove(s_char..e_char);
        }
        if selected.is_empty() {
            self.rope.insert(s_char, "[](https://)");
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
        if start_line == end_line {
            self.mark_edited_single_line(start_line);
        } else {
            self.mark_edited();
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
        self.push_undo();
        let s_char = self.rope.byte_to_char(line_range.start);
        let e_char = self.rope.byte_to_char(line_range.end);
        self.rope.remove(s_char..e_char);
        self.rope.insert(s_char, &updated);

        let body_col = col.saturating_sub(existing_prefix);
        let new_caret = line_range.start + new_prefix.len() + body_col.min(body.len());
        self.caret = new_caret;
        self.anchor = new_caret;
        self.mark_edited_single_line(line_idx);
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
        let header_cells = split_table_cells_with_ranges(&self.line_text(header_line));
        let total_cols = header_cells.len();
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
            let hi = clamped_end.min(cells.len().saturating_sub(1));
            if col_start <= hi && cells.len() > 1 {
                cells.drain(col_start..=hi);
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

    /// Clears all cells inside the editable-row rectangle `row_start..=row_end` × `col_start..=col_end`
    /// in a single atomic undo step without ever breaking `|` column structure.
    #[allow(clippy::too_many_arguments)]
    pub fn table_clear_rect(
        &mut self,
        header_line: usize,
        last_line: usize,
        editable_lines: &[usize],
        row_start: usize,
        row_end: usize,
        col_start: usize,
        col_end: usize,
    ) {
        if editable_lines.is_empty() || row_start > row_end || col_start > col_end {
            return;
        }
        let max_row = row_end.min(editable_lines.len() - 1);
        let target_lines = &editable_lines[row_start..=max_row];
        let range = self.line_content_byte_range(header_line).start
            ..self.line_content_byte_range(last_line).end;

        let mut rebuilt = Vec::with_capacity(last_line - header_line + 1);
        let mut changed = false;
        for line_i in header_line..=last_line {
            let line = self.line_text(line_i);
            if target_lines.contains(&line_i) {
                let mut cells: Vec<String> = split_table_cells_with_ranges(&line)
                    .into_iter()
                    .map(|c| escape_table_cell(&c.text))
                    .collect();
                for ci in col_start..=col_end.min(cells.len().saturating_sub(1)) {
                    if !cells[ci].is_empty() {
                        cells[ci].clear();
                        changed = true;
                    }
                }
                rebuilt.push(format_table_row(&cells));
            } else {
                rebuilt.push(line);
            }
        }
        if !changed {
            let anchor_line = editable_lines[row_start].min(self.line_count().saturating_sub(1));
            let anchor_text = self.line_text(anchor_line);
            let anchor_start = self.line_content_byte_range(anchor_line).start;
            let caret = split_table_cells_with_ranges(&anchor_text)
                .get(col_start)
                .map_or(anchor_start, |c| anchor_start + c.content_range.start);
            self.caret = self.clamp_to_char_boundary(caret);
            self.anchor = self.caret;
            return;
        }
        let replacement = rebuilt.join("\n");
        self.push_undo();
        let s_char = self.rope.byte_to_char(range.start);
        let e_char = self.rope.byte_to_char(range.end);
        self.rope.remove(s_char..e_char);
        self.rope.insert(s_char, &replacement);

        let anchor_line = editable_lines[row_start].min(self.line_count().saturating_sub(1));
        let anchor_text = self.line_text(anchor_line);
        let anchor_start = self.line_content_byte_range(anchor_line).start;
        let caret = split_table_cells_with_ranges(&anchor_text)
            .get(col_start)
            .map_or(anchor_start, |c| anchor_start + c.content_range.start);
        self.caret = self.clamp_to_char_boundary(caret);
        self.anchor = self.caret;
        self.mark_edited();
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
        let mut editable_rows: Vec<Vec<String>> = Vec::new();
        let mut sep_cells: Vec<String> = Vec::new();

        for line_i in header_line..=last_line {
            let line = self.line_text(line_i);
            let mut cells: Vec<String> = split_table_cells_with_ranges(&line)
                .into_iter()
                .map(|c| {
                    if line_i == sep_line {
                        c.text
                    } else {
                        escape_table_cell(&c.text)
                    }
                })
                .collect();
            if line_i == sep_line {
                cells.resize(new_col_count, "---".to_owned());
                sep_cells = cells;
            } else {
                cells.resize(new_col_count, String::new());
                editable_rows.push(cells);
            }
        }
        if editable_rows.is_empty() {
            editable_rows.push(vec![String::new(); new_col_count]);
        }
        if sep_cells.is_empty() {
            sep_cells = vec!["---".to_owned(); new_col_count];
        }

        let needed_rows = start_editable_row + grid.len();
        while editable_rows.len() < needed_rows {
            editable_rows.push(vec![String::new(); new_col_count]);
        }

        for (r_off, paste_row) in grid.iter().enumerate() {
            let dst_row = &mut editable_rows[start_editable_row + r_off];
            for (c_off, raw_val) in paste_row.iter().enumerate() {
                let sanitized = raw_val.replace(['\r', '\n'], " ");
                dst_row[start_col + c_off] = escape_table_cell(sanitized.trim());
            }
        }

        let mut rebuilt = Vec::with_capacity(editable_rows.len() + 1);
        rebuilt.push(format_table_row(&editable_rows[0]));
        rebuilt.push(format_table_row(&sep_cells));
        for row in &editable_rows[1..] {
            rebuilt.push(format_table_row(row));
        }

        let range = self.line_content_byte_range(header_line).start
            ..self.line_content_byte_range(last_line).end;
        let replacement = rebuilt.join("\n");
        self.push_undo();
        let s_char = self.rope.byte_to_char(range.start);
        let e_char = self.rope.byte_to_char(range.end);
        self.rope.remove(s_char..e_char);
        self.rope.insert(s_char, &replacement);

        let end_editable_row = start_editable_row + grid.len() - 1;
        let end_col = start_col + max_paste_cols - 1;
        let end_line = if end_editable_row == 0 {
            header_line
        } else {
            sep_line + end_editable_row
        }
        .min(self.line_count().saturating_sub(1));
        let end_text = self.line_text(end_line);
        let end_line_start = self.line_content_byte_range(end_line).start;
        let caret = split_table_cells_with_ranges(&end_text)
            .get(end_col)
            .map_or(end_line_start, |c| end_line_start + c.content_range.end);
        self.caret = self.clamp_to_char_boundary(caret);
        self.anchor = self.caret;
        self.mark_edited();

        (end_editable_row, end_col)
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            rope: self.rope.clone(),
            caret: self.caret,
            anchor: self.anchor,
            content_id: self.content_id,
        }
    }

    fn push_undo(&mut self) {
        if self.undo_stack.len() >= MAX_UNDO_HISTORY {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(self.snapshot());
        self.redo_stack.clear();
    }

    fn apply_snapshot(&mut self, snap: Snapshot) {
        self.rope = snap.rope;
        self.caret = self.clamp_to_char_boundary(snap.caret);
        self.anchor = self.clamp_to_char_boundary(snap.anchor);
        self.content_id = snap.content_id;
        self.single_line_streak = None;
        self.bump_version();
    }

    fn mark_edited(&mut self) {
        self.single_line_streak = None;
        self.content_id = NEXT_CONTENT_ID.fetch_add(1, Ordering::Relaxed);
        self.bump_version();
    }

    fn mark_edited_single_line(&mut self, line_idx: usize) {
        let prev_ver = self.version;
        self.single_line_streak = match self.single_line_streak {
            Some((since, prev_line)) if prev_line == line_idx => Some((since, line_idx)),
            _ => Some((prev_ver, line_idx)),
        };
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
        self.version = self.version.wrapping_add(1);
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
fn normalize_newlines(s: &str) -> String {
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

        let count = buf.replace_all("hello", "Hi", false);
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
        buf.table_clear_rect(0, 4, &[0, 2, 3, 4], 1, 2, 0, 1);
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
}
