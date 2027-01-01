use std::ops::Range;

use cpui::{Color, Font, Frame, Path, Rect, StrokeStyle, TextDirection, Theme};

use crate::markdown::{InlineSpan, LineKind, line_prefix_bytes, parse_inline_spans, prefix_marker_range};
use crate::math::paint_display_math_nodes;
use crate::mermaid::paint_prepared_mermaid;
use crate::syntax::{HighlightState, SyntaxToken, highlight_line_stateful, token_color_with_palette};
use crate::theme::{CodeBlockStyle, HeadingStyle, QuoteStyle};

use super::inline::{callout_accent_color, runs_from_spans, styled_font};
use super::{
    BODY_FONT_SIZE, DisplayMathVisual, EditorMode, EditorView, IMAGE_PLACEHOLDER_H,
    IMAGE_SOURCE_BAR_H, ImageDisplay, MATH_SOURCE_BAR_H, MERMAID_HEADER_H, MermaidVisual,
    SOURCE_GUTTER_WIDTH, VisualRow,
};

/// 只在本帧保留当前逻辑行，滚动到折行中段时也从完整行开始解析。
#[derive(Default)]
struct LineTokens {
    line: usize,
    code: Option<Vec<SyntaxToken>>,
    inline: Option<Vec<InlineSpan>>,
}

impl EditorView {
    /// Draws the visible portion of the document directly onto CPUI's CPU framebuffer.
    pub fn paint(&mut self, frame: &mut Frame<'_>, rect: Rect) {
        let theme = self.theme_spec.ui;
        frame.rect(rect, theme.background);

        let visible_top = self.scroll_y - 48.0;
        let visible_bottom = self.scroll_y + rect.h + 48.0;
        let (caret_line, caret_col) = self.buffer.byte_to_line_col(self.buffer.caret());
        let sel_range = self.buffer.selection_range();
        let table_sel = if self.mode == EditorMode::LivePreview {
            self.valid_table_selection()
        } else {
            None
        };
        let active_cell = self.active_editing_table_cell();
        let mut visible_tables: Vec<usize> = Vec::new();

        // Source mode gutter background & divider.
        if self.mode == EditorMode::Source {
            let gutter_rect = Rect::new(rect.x, rect.y, SOURCE_GUTTER_WIDTH, rect.h);
            frame.rect(gutter_rect, theme.muted.alpha(0.4));
            frame.rect(
                Rect::new(rect.x + SOURCE_GUTTER_WIDTH - 1.0, rect.y, 1.0, rect.h),
                theme.border,
            );
        } else {
            self.paint_visible_code_block_cards(frame, rect, visible_top, visible_bottom);
        }

        let mut tokens = LineTokens::default();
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
            if tokens.line != line_idx {
                tokens = LineTokens { line: line_idx, ..LineTokens::default() };
            }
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

            // GFM Table row ALWAYS renders visually in Live Preview — with refined in-cell
            // editing, multi-row range selection, and zero-allocation cached spans!
            if self.mode == EditorMode::LivePreview
                && let LineKind::TableRow {
                    table_id,
                    role,
                    is_last_row,
                    cells,
                    alignments,
                } = kind
            {
                if visible_tables.last() != Some(table_id) {
                    visible_tables.push(*table_id);
                }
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
                    table_sel,
                    theme,
                );
                continue;
            }

            // Standalone image line in Live Preview: render decoded RGBA pixels directly!
            if self.mode == EditorMode::LivePreview
                && let Some(img_display) = row.image()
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
                && let Some(math_vis) = row.display_math()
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
                && let Some(mermaid_vis) = row.mermaid()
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
                    &mut tokens,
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
                    &mut tokens,
                    theme,
                );
            }
        }

        // Paint crisp per-table rounded frames, selection range borders, hover handles, and toolbar.
        if self.mode == EditorMode::LivePreview {
            if !visible_tables.is_empty() {
                self.paint_table_overlays(frame, rect, &visible_tables, table_sel, theme);
            }
            self.paint_table_toolbar(frame, rect, theme);
        }

        self.paint_scrollbar(frame, rect, theme);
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

        // Render each pre-parsed math line stacked cleanly inside the card (zero per-frame parsing).
        if math_vis.parsed_lines.is_empty() {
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
            let per_h = math_vis.formula_h / math_vis.parsed_lines.len() as f32;
            let mut ly = card_rect.y + 7.0;
            for nodes in &math_vis.parsed_lines {
                let box_rect = Rect::new(card_rect.x + 8.0, ly, card_rect.w - 16.0, per_h);
                paint_display_math_nodes(frame, box_rect, card_rect.intersect(clip), nodes, theme);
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

        // Reuse the unified minimalist vector Copy icon button on top-right!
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
        paint_code_copy_button(
            frame,
            screen_btn,
            clip,
            is_copied.then_some(s.copied_btn),
            is_hovered,
            theme.is_dark(),
            theme.muted_foreground,
            theme.foreground,
            theme.border.alpha(0.75),
        );

        // Paint the pre-parsed vector diagram inside the card body (zero per-frame parsing/layering).
        let diag_rect = Rect::new(
            card_rect.x + 6.0,
            card_rect.y + MERMAID_HEADER_H + 4.0,
            card_rect.w - 12.0,
            mermaid_vis.diagram_h,
        );
        paint_prepared_mermaid(
            frame,
            diag_rect,
            diag_rect.intersect(clip),
            &mermaid_vis.prepared,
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
        tokens: &mut LineTokens,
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
        if let LineKind::FrontmatterLine { key, value } = kind && !is_active {
            let key_font = Font::ui(12.5).bold();
            let val_font = Font::ui(13.0);
            let pill_font = Font::ui(11.5);
            let tags = value.strip_prefix('[').and_then(|v| v.strip_suffix(']'));
            let value_x = x0 + 116.0;
            let available = clip.x + self.layout.content_x + self.layout.content_w - value_x;
            // 两列和标签胶囊放不下时沿用编辑态的折行，保持文字与命中范围一致。
            let fits = row.is_first_of_line && self.is_last_row_of_line(row) && frame.measure(key_font, key) + 8.0 <= value_x - x0
                && match tags {
                    Some(tags) => tags.split(',').map(|tag| frame.measure(pill_font, tag.trim()) + 20.0).sum::<f32>() <= available,
                    None => frame.measure(val_font, value) <= available,
                };
            if !fits {
                let slice = &line_text[row.byte_range.clone()];
                frame.text(row.font, (x0, baseline_y), slice, theme.foreground, clip);
                return;
            }
            frame.text(
                key_font,
                (x0, baseline_y),
                key,
                theme.muted_foreground,
                clip,
            );
            if let Some(tags) = tags {
                let pm = frame.metrics(pill_font);
                let pill_h = (row.height - 6.0).max(16.0);
                let pill_y = screen_y + (row.height - pill_h) * 0.5;
                let pill_base = pill_y + (pill_h - pm.ascent - pm.descent) * 0.5 + pm.ascent;
                let mut tx = value_x;
                for raw_tag in tags.split(',') {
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
                    (value_x, baseline_y),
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
            kind: ckind, title, prefix_bytes, ..
        } = kind
            && !is_active
        {
            let fa = if self.typography.focus_mode { 0.35 } else { 1.0 };
            let accent = callout_accent_color(*ckind, theme).alpha(fa);
            // 首行用图标替代语法前缀，续行只绘制本行对应的标题片段。
            let x = if row.is_first_of_line {
                frame.text(row.font, (x0, baseline_y), ckind.icon_glyph(), accent, clip) + 8.0
            } else {
                x0
            };
            let part = if row.is_first_of_line && self.is_last_row_of_line(row) {
                title.as_str()
            } else {
                let start = row.byte_range.start.max(*prefix_bytes).min(row.byte_range.end);
                line_text[start..row.byte_range.end].trim_start()
            };
            frame.text(row.font, (x, baseline_y), part, accent, clip);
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
            // 展开的 Mermaid 源码有独立的背景绘制路径，也需要与该背景配套的代码配色。
            let is_code_card = matches!(kind, LineKind::CodeBlockLine { .. } | LineKind::CodeFence { .. });
            let (code_clip, scroll_x) = if let Some(blk) = self.code_block_at_line(row.line_idx) {
                let card_x = clip.x + self.layout.content_x - 10.0;
                let card_w = self.layout.content_w + 20.0;
                if matches!(kind, LineKind::CodeBlockLine { .. }) {
                    let sx = if self.typography.code_word_wrap {
                        0.0
                    } else {
                        self.code_block_scroll_x(blk.open_line)
                    };
                    let inner = Rect::new(
                        card_x + blk.gutter_w + 10.0,
                        clip.y,
                        (card_w - blk.gutter_w - 24.0).max(8.0),
                        clip.h,
                    )
                    .intersect(clip);
                    (inner, sx)
                } else if matches!(kind, LineKind::CodeFence { opening: true, .. }) {
                    let left = if self.typography.code_block_style == CodeBlockStyle::MacWindow {
                        card_x + 72.0
                    } else {
                        card_x + 10.0
                    };
                    let right = (card_x + card_w - 68.0).max(left + 16.0);
                    let inner = Rect::new(left, clip.y, right - left, clip.h).intersect(clip);
                    (inner, 0.0)
                } else {
                    let inner = Rect::new(card_x + 8.0, clip.y, (card_w - 16.0).max(8.0), clip.h)
                        .intersect(clip);
                    (inner, 0.0)
                }
            } else {
                (clip, 0.0)
            };
            self.paint_search_highlights_for_source_row_shifted(
                frame,
                clip,
                code_clip,
                row,
                screen_y,
                line_text,
                scroll_x,
                theme,
            );
            self.paint_source_selection_shifted(
                frame,
                clip,
                code_clip,
                row,
                screen_y,
                line_text,
                sel_range,
                scroll_x,
                if is_code_card {
                    self.theme_spec.code.selection
                } else {
                    theme.selection
                },
            );
            self.paint_source_row_shifted(
                frame,
                clip,
                code_clip,
                row,
                screen_y,
                line_text,
                kind,
                is_caret_row,
                caret_col,
                scroll_x,
                is_code_card,
                tokens,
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
        let spans = tokens.inline.get_or_insert_with(|| parse_inline_spans(&line_text[content_start..]));
        let runs = runs_from_spans(
            spans,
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
                let first = self.search_matches.partition_point(|m| m.end <= run_abs_start);
                for (mi, m) in self.search_matches.iter().enumerate().skip(first) {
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
        self.paint_search_highlights_for_source_row_shifted(
            frame, rect, rect, row, screen_y, line_text, 0.0, theme,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_search_highlights_for_source_row_shifted(
        &self,
        frame: &mut Frame<'_>,
        rect: Rect,
        text_clip: Rect,
        row: &VisualRow,
        screen_y: f32,
        line_text: &str,
        scroll_x: f32,
        theme: Theme,
    ) {
        if self.search_matches.is_empty() {
            return;
        }
        let line_start_byte = self.buffer.line_content_byte_range(row.line_idx).start;
        let row_abs_start = line_start_byte + row.byte_range.start;
        let row_abs_end = line_start_byte + row.byte_range.end;
        let slice = &line_text[row.byte_range.clone()];
        let base_x = rect.x + row.text_x - scroll_x;

        let first = self.search_matches.partition_point(|m| m.end <= row_abs_start);
        for (mi, m) in self.search_matches.iter().enumerate().skip(first) {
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
                let hl = Rect::new(
                    base_x + l,
                    screen_y + 2.0,
                    (r - l).max(4.0),
                    row.height - 4.0,
                )
                .intersect(text_clip);
                if hl.w > 0.0 && hl.h > 0.0 {
                    frame.rounded(hl, 3.0, bg);
                }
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
        self.paint_source_selection_shifted(
            frame,
            rect,
            rect,
            row,
            screen_y,
            line_text,
            sel_range,
            0.0,
            theme.selection,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_source_selection_shifted(
        &self,
        frame: &mut Frame<'_>,
        rect: Rect,
        text_clip: Rect,
        row: &VisualRow,
        screen_y: f32,
        line_text: &str,
        sel_range: &Range<usize>,
        scroll_x: f32,
        sel_color: Color,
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
            let base_x = rect.x + row.text_x - scroll_x;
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
                let sel_rect = Rect::new(base_x + left, screen_y + 2.0, w, row.height - 4.0)
                    .intersect(text_clip);
                if sel_rect.w > 0.0 && sel_rect.h > 0.0 {
                    frame.rounded(sel_rect, 3.0, sel_color);
                }
            }
        } else if row.byte_range.is_empty()
            && sel_range.start <= row_abs_start
            && sel_range.end > row_abs_start
        {
            let sel_rect = Rect::new(
                rect.x + row.text_x - scroll_x,
                screen_y + 2.0,
                8.0,
                row.height - 4.0,
            )
            .intersect(text_clip);
            if sel_rect.w > 0.0 && sel_rect.h > 0.0 {
                frame.rounded(sel_rect, 2.0, sel_color);
            }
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
        tokens: &mut LineTokens,
        theme: Theme,
    ) {
        self.paint_source_row_shifted(
            frame, clip, clip, row, screen_y, line_text, kind, is_caret_row, caret_col, 0.0, false,
            tokens, theme,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_source_row_shifted(
        &self,
        frame: &mut Frame<'_>,
        origin_rect: Rect,
        clip: Rect,
        row: &VisualRow,
        screen_y: f32,
        line_text: &str,
        kind: &LineKind,
        is_caret_row: bool,
        caret_col: usize,
        scroll_x: f32,
        is_code_card: bool,
        tokens: &mut LineTokens,
        theme: Theme,
    ) {
        let slice = &line_text[row.byte_range.clone()];
        let baseline_y = screen_y + row.baseline;
        let x0 = origin_rect.x + row.text_x - scroll_x;
        let code_pal = self.theme_spec.code;

        let default_color = if is_code_card {
            match kind {
                LineKind::CodeFence { .. } => code_pal.header_fg,
                _ => code_pal.foreground,
            }
        } else {
            match kind {
                LineKind::CodeFence { .. }
                | LineKind::FrontmatterFence { .. }
                | LineKind::MathFence { .. }
                | LineKind::Rule => theme.muted_foreground,
                LineKind::Quote { .. } => theme.muted_foreground,
                LineKind::CalloutHeader { kind: ckind, .. } => callout_accent_color(*ckind, theme),
                _ => theme.foreground,
            }
        };
        let caret_color = if is_code_card {
            code_pal.caret
        } else {
            theme.accent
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
                default_color,
                clip,
            );
            let underline = Rect::new(preedit_start_x, baseline_y + 2.5, (preedit_end_x - preedit_start_x).max(2.0), 1.5);
            frame.rect(underline.intersect(clip), caret_color);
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
            if caret_x >= clip.x - 1.0 && caret_x <= clip.x + clip.w + 1.0 {
                frame.rounded(
                    Rect::new(caret_x, screen_y + 3.0, 2.0, row.height - 6.0),
                    1.0,
                    caret_color,
                );
            }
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
            let tokens = tokens.code.get_or_insert_with(|| {
                let mut st = self.code_block_at_line(row.line_idx).map_or(HighlightState::Normal, |blk| blk.line_states[row.line_idx - blk.open_line - 1]);
                highlight_line_stateful(lang, line_text, &mut st)
            });
            let row_start = row.byte_range.start;
            let row_end = row.byte_range.end;
            let mut x = x0;
            // 源码模式的背景取自页面，每行只需选择一次与背景匹配的调色板。
            let palette = if is_code_card || theme.is_dark() == code_pal.is_dark {
                code_pal
            } else if theme.is_dark() {
                crate::theme::atom_one_dark_palette()
            } else {
                crate::theme::github_light_palette()
            };
            let first = tokens.partition_point(|tok| tok.range.end <= row_start);
            for tok in &tokens[first..] {
                if tok.range.start >= row_end || x >= clip.x + clip.w {
                    break;
                }
                let s = tok.range.start.max(row_start);
                let e = tok.range.end.min(row_end);
                if s < e {
                    let col = token_color_with_palette(tok.kind, palette);
                    x = frame.text(row.font, (x, baseline_y), &line_text[s..e], col, clip);
                }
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
            let cx = x0 + caret_offset;
            if cx >= clip.x - 1.0 && cx <= clip.x + clip.w + 1.0 {
                frame.rounded(
                    Rect::new(cx, screen_y + 3.0, 2.0, row.height - 6.0),
                    1.0,
                    caret_color,
                );
            }
        }
    }

    /// Paints complete, rounded code block cards (with subtle elevation shadow, macOS traffic
    /// lights, header bar, line-number divider, and horizontal scroll indicator) once per block.
    fn paint_visible_code_block_cards(
        &self,
        frame: &mut Frame<'_>,
        clip: Rect,
        visible_top: f32,
        visible_bottom: f32,
    ) {
        if self.layout.code_blocks.is_empty() {
            return;
        }
        let code = self.theme_spec.code;
        let page_is_dark = self.theme_spec.ui.is_dark();
        let is_mac = self.typography.code_block_style == CodeBlockStyle::MacWindow;
        let radius = if is_mac { 10.0 } else { 8.0 };
        let card_x = clip.x + self.layout.content_x - 10.0;
        let card_w = self.layout.content_w + 20.0;

        let start = self
            .layout
            .code_blocks
            .partition_point(|b| b.bottom_y < visible_top);
        for blk in &self.layout.code_blocks[start..] {
            if blk.top_y > visible_bottom {
                break;
            }
            let top_y = clip.y + blk.top_y - self.scroll_y;
            let card_h = (blk.bottom_y - blk.top_y).max(blk.header_h + 12.0);
            let card_rect = Rect::new(card_x, top_y, card_w, card_h);

            // Smooth native Gaussian elevation shadow (skips covered interior pixels for 0 overhead).
            if !page_is_dark {
                let (blur, offset, alpha) = if code.is_dark {
                    (16.0, 6.0, 0.16)
                } else if is_mac {
                    (10.0, 3.0, 0.065)
                } else {
                    (0.0, 0.0, 0.0)
                };
                if alpha > 0.0 {
                    let covered = frame.covered(card_rect, radius);
                    frame.shadow(
                        card_rect,
                        radius,
                        blur,
                        offset,
                        Color::hex(0x000000).alpha(alpha),
                        Some(covered),
                    );
                }
            }

            // Main card fill
            frame.rounded(card_rect, radius, code.background);

            // Header bar
            let hdr_h = blk.header_h.min(card_h);
            let hdr_rect = Rect::new(card_x, top_y, card_w, hdr_h);
            frame.rounded(hdr_rect, [radius, radius, 0.0, 0.0], code.header_bg);
            frame.rect(
                Rect::new(card_x + 1.0, top_y + hdr_h - 1.0, card_w - 2.0, 1.0),
                code.border.alpha(0.55),
            );

            // macOS traffic-light dots
            if is_mac {
                let dot_d = 10.5;
                let dot_r = dot_d * 0.5;
                let dot_y = top_y + (hdr_h - dot_d) * 0.5;
                let dot_colors = [
                    Color::hex(0xff5f56),
                    Color::hex(0xffbd2e),
                    Color::hex(0x27c93f),
                ];
                for (i, col) in dot_colors.into_iter().enumerate() {
                    let dx = card_x + 14.0 + i as f32 * 18.0;
                    frame.rounded(Rect::new(dx, dot_y, dot_d, dot_d), dot_r, col);
                }
            }

            // Optional line-number gutter divider
            if blk.gutter_w > 0.0 && card_h > hdr_h + 2.0 {
                frame.rect(
                    Rect::new(
                        card_x + blk.gutter_w,
                        top_y + hdr_h,
                        1.0,
                        (card_h - hdr_h - 1.0).max(0.0),
                    ),
                    code.border.alpha(0.45),
                );
            }

            // Outer crisp card border
            frame.stroke_rounded(
                card_rect,
                radius,
                cpui::StrokeStyle::new(1.0),
                code.border,
                clip,
            );

            // Subtle horizontal scroll indicator at the bottom edge when overflowing
            if !self.typography.code_word_wrap && blk.has_closing_fence {
                let max_sx = blk.max_scroll_x();
                if max_sx > 0.5 {
                    let track_x = card_x + blk.gutter_w + 14.0;
                    let track_w = (card_w - blk.gutter_w - 28.0).max(24.0);
                    let track_y = top_y + card_h - 7.5;
                    let total_w = blk.viewport_w + max_sx;
                    let thumb_w = (track_w * (blk.viewport_w / total_w)).clamp(28.0, track_w);
                    let sx = self.code_block_scroll_x(blk.open_line);
                    let progress = (sx / max_sx).clamp(0.0, 1.0);
                    let thumb_x = track_x + (track_w - thumb_w) * progress;
                    frame.rounded(
                        Rect::new(track_x, track_y, track_w, 3.5),
                        1.75,
                        code.border.alpha(0.35),
                    );
                    frame.rounded(
                        Rect::new(thumb_x, track_y, thumb_w, 3.5),
                        1.75,
                        code.header_fg.alpha(0.55),
                    );
                }
            }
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
                let top = if row.is_first_of_line { 6.0 } else { 0.0 };
                let bottom = if *is_last && self.is_last_row_of_line(row) { 6.0 } else { 0.0 };
                let corners = [top, top, bottom, bottom];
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
                let code = self.theme_spec.code;
                let card_x = content_x - 10.0;
                let card_w = content_w + 20.0;
                let in_card = self.code_block_at_line(row.line_idx).is_some();

                // Fallback strip fill for Mermaid source drawer fences (not in `code_blocks`).
                if !in_card {
                    let corners = if *opening {
                        [8.0, 8.0, 0.0, 0.0]
                    } else {
                        [0.0, 0.0, 8.0, 8.0]
                    };
                    let fill = if *opening {
                        code.header_bg
                    } else {
                        code.background
                    };
                    frame.rounded(
                        Rect::new(card_x, screen_y, card_w, row.height),
                        corners,
                        fill,
                    );
                    frame.rect(Rect::new(card_x, screen_y, 1.0, row.height), code.border);
                    frame.rect(
                        Rect::new(card_x + card_w - 1.0, screen_y, 1.0, row.height),
                        code.border,
                    );
                    if *opening {
                        frame.rect(Rect::new(card_x, screen_y, card_w, 1.0), code.border);
                        frame.rect(
                            Rect::new(card_x + 1.0, screen_y + row.height - 1.0, card_w - 2.0, 1.0),
                            code.border.alpha(0.6),
                        );
                    } else {
                        frame.rect(
                            Rect::new(card_x, screen_y + row.height - 1.0, card_w, 1.0),
                            code.border,
                        );
                    }
                }

                if *opening {
                    // Minimalist ghost vector Copy icon (transparent at rest, soft pill on hover,
                    // expands to `✓ Copied` feedback pill on click).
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
                    paint_code_copy_button(
                        frame,
                        screen_btn,
                        clip,
                        is_copied.then_some(self.locale.strings().copied_btn),
                        is_hovered,
                        code.is_dark,
                        code.copy_fg,
                        code.foreground,
                        code.copy_hover_bg,
                    );

                    if !is_active && !lang.is_empty() {
                        let badge_font = Font::mono(11.0);
                        let bm = frame.metrics(badge_font);
                        let by = screen_y + (row.height - bm.ascent - bm.descent) * 0.5 + bm.ascent;
                        let badge_x = if in_card
                            && self.typography.code_block_style == CodeBlockStyle::MacWindow
                        {
                            card_x + 76.0
                        } else {
                            card_x + 14.0
                        };
                        frame.text(badge_font, (badge_x, by), lang, code.header_fg, clip);
                    }
                }
            }
            LineKind::CodeBlockLine { .. } => {
                let code = self.theme_spec.code;
                let card_x = content_x - 10.0;
                let card_w = content_w + 20.0;
                if let Some(blk) = self.code_block_at_line(row.line_idx) {
                    if blk.gutter_w > 0.0 && row.is_first_of_line {
                        let line_num = row.line_idx.saturating_sub(blk.open_line);
                        let num_str = format!("{line_num}");
                        let num_font = Font::mono(11.5 * self.font_scale).tabular_nums();
                        let num_w = frame.measure(num_font, &num_str);
                        let nx = card_x + blk.gutter_w - 10.0 - num_w;
                        frame.text(
                            num_font,
                            (nx, screen_y + row.baseline),
                            &num_str,
                            code.line_number,
                            clip,
                        );
                    }
                } else {
                    frame.rect(
                        Rect::new(card_x, screen_y, card_w, row.height),
                        code.background,
                    );
                    frame.rect(Rect::new(card_x, screen_y, 1.0, row.height), code.border);
                    frame.rect(
                        Rect::new(card_x + card_w - 1.0, screen_y, 1.0, row.height),
                        code.border,
                    );
                }
            }
            LineKind::Quote { .. } => {
                let spec = self.theme_spec;
                let fa = if self.typography.focus_mode && !is_active { 0.35 } else { 1.0 };
                if spec.quote_style == QuoteStyle::Tinted {
                    frame.rect(
                        Rect::new(content_x + 2.0, screen_y, content_w - 2.0, row.height),
                        spec.quote_bg.alpha(spec.quote_bg.a * fa),
                    );
                }
                let bar_w = if spec.quote_style == QuoteStyle::Line { 2.5 } else { 3.0 };
                frame.rounded(
                    Rect::new(content_x + 2.0, screen_y, bar_w, row.height),
                    1.5,
                    spec.quote_bar.alpha(spec.quote_bar.a * fa),
                );
            }
            LineKind::Rule if !is_active => {
                if row.line_idx > 0 && self.layout.line_kinds[row.line_idx - 1].is_setext_title() {
                    return;
                }
                let mid_y = screen_y + row.height * 0.5;
                frame.rect(Rect::new(content_x, mid_y, content_w, 1.0), theme.border);
            }
            LineKind::Heading { level, .. } => {
                if kind.is_setext_title() && self.layout.line_kinds.get(row.line_idx + 1).is_some_and(LineKind::is_setext_title) {
                    return;
                }
                let fa = if self.typography.focus_mode && !is_active { 0.30 } else { 0.80 };
                match self.theme_spec.heading_style {
                    HeadingStyle::Rule if *level <= 2 && self.is_last_row_of_line(row) => {
                        frame.rect(
                            Rect::new(content_x, screen_y + row.height - 2.0, content_w, 1.0),
                            self.theme_spec.heading_rule.alpha(fa),
                        );
                    }
                    HeadingStyle::Bar => {
                        if *level == 1 && self.is_last_row_of_line(row) {
                            frame.rect(
                                Rect::new(content_x, screen_y + row.height - 2.0, content_w, 1.0),
                                self.theme_spec.heading_rule.alpha(fa),
                            );
                        } else if *level == 2 && row.is_first_of_line {
                            let bar_h = (row.height * 0.62).max(14.0);
                            let bar_y = screen_y + (row.height - bar_h) * 0.5;
                            frame.rounded(
                                Rect::new(content_x - 10.0, bar_y, 3.5, bar_h),
                                1.75,
                                theme.accent.alpha(fa),
                            );
                        }
                    }
                    HeadingStyle::Clean | HeadingStyle::Rule => {}
                }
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
    pub(super) fn paint_inline_span(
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

/// 绘制代码块的复制按钮，复制成功后显示勾号和本地化提示。
#[allow(clippy::too_many_arguments)]
fn paint_code_copy_button(
    frame: &mut Frame<'_>,
    btn: Rect,
    clip: Rect,
    copied_label: Option<&str>,
    is_hovered: bool,
    is_dark_surface: bool,
    muted_fg: Color,
    active_fg: Color,
    hover_bg: Color,
) {
    if let Some(label) = copied_label {
        let ok_color = if is_dark_surface {
            Color::hex(0x4ade80)
        } else {
            Color::hex(0x15803d)
        };
        frame.rounded(btn, 5.0, ok_color.alpha(0.16));

        // Crisp vector checkmark on the left
        let cx = btn.x + 11.5;
        let cy = btn.y + btn.h * 0.5;
        let mut check = Path::new();
        check.move_to(cx - 3.6, cy + 0.3);
        check.line_to(cx - 1.0, cy + 3.0);
        check.line_to(cx + 4.0, cy - 2.6);
        frame.stroke_path(&check, StrokeStyle::new(1.5), ok_color, clip);

        let font = Font::ui(11.0).bold();
        let m = frame.metrics(font);
        let ly = btn.y + (btn.h - m.ascent - m.descent) * 0.5 + m.ascent;
        frame.text(font, (btn.x + 19.5, ly), label, ok_color, clip);
        return;
    }

    if is_hovered {
        frame.rounded(btn, 5.0, hover_bg);
    }

    let icon_color = if is_hovered {
        active_fg
    } else {
        muted_fg.alpha(0.78)
    };
    let cx = btn.x + btn.w * 0.5;
    let cy = btn.y + btn.h * 0.5;

    // Back sheet: crisp top-left L-bracket with rounded top-left corner (Lucide Copy geometry)
    let mut back = Path::new();
    back.move_to(cx - 2.6, cy + 2.2);
    back.line_to(cx - 4.0, cy + 2.2);
    back.quad_to(cx - 5.4, cy + 2.2, cx - 5.4, cy + 0.8);
    back.line_to(cx - 5.4, cy - 4.0);
    back.quad_to(cx - 5.4, cy - 5.4, cx - 4.0, cy - 5.4);
    back.line_to(cx + 0.8, cy - 5.4);
    back.quad_to(cx + 2.2, cy - 5.4, cx + 2.2, cy - 4.0);
    back.line_to(cx + 2.2, cy - 2.6);
    frame.stroke_path(&back, StrokeStyle::new(1.25), icon_color, clip);

    // Front sheet: crisp rounded square overlapping bottom-right
    let front = Rect::new(cx - 1.6, cy - 1.6, 7.2, 7.2);
    frame.stroke_rounded(front, 1.7, StrokeStyle::new(1.25), icon_color, clip);
}

/// 浅色页面配深色代码主题时，展开的 Mermaid 源码也应响应代码前景色变化。
#[test]
fn mermaid_source_uses_code_foreground() {
    struct Preview(EditorView);

    impl cpui::App for Preview {
        /// 让编辑器按实际视口排版。
        fn ui(&mut self, ui: &mut cpui::Ui<'_>) {
            self.0.show(ui);
        }

        /// 通过编辑器的真实绘制路径生成离屏画面。
        fn paint(&mut self, _: u32, frame: &mut Frame<'_>, rect: Rect) {
            self.0.paint(frame, rect);
        }
    }

    let mut app = Preview(EditorView::new("```mermaid\ngraph LR\nA --> B\n```", crate::i18n::Locale::ZhCn));
    let mut spec = app.0.theme_spec;
    spec.code = crate::theme::atom_one_dark_palette();
    app.0.set_theme_spec(spec);
    app.0.buffer.set_caret(app.0.buffer.line_content_byte_range(1).start, false);
    let mut ctx = cpui::Context::new(spec.ui);
    let mut screen = cpui::Offscreen::new(800.0, 600.0, 1.0).unwrap();
    ctx.frame(&mut screen, &mut app);
    ctx.frame(&mut screen, &mut app);
    let before = screen.snapshot().pixels.to_vec();
    spec.code.foreground = Color::hex(0x00ff00);
    app.0.set_theme_spec(spec);
    ctx.frame(&mut screen, &mut app);
    assert!(before != screen.snapshot().pixels);
}

/// 卡片式引用背景应保留主题自带透明度，不能在非专注模式下被覆盖为不透明色块。
#[test]
fn tinted_quote_preserves_theme_alpha() {
    struct Preview(EditorView);

    impl cpui::App for Preview {
        fn ui(&mut self, ui: &mut cpui::Ui<'_>) {
            self.0.show(ui);
        }

        fn paint(&mut self, _: u32, frame: &mut Frame<'_>, rect: Rect) {
            self.0.paint(frame, rect);
        }
    }

    for builtin in [crate::theme::BuiltinTheme::Vue, crate::theme::BuiltinTheme::VueDark] {
        let mut view = EditorView::new("> 引用示例\n\n正文", crate::i18n::Locale::ZhCn);
        let spec = builtin.spec();
        view.set_theme_spec(spec);
        let end = view.buffer.len_bytes();
        view.buffer.set_caret(end, false);
        let mut app = Preview(view);
        let mut ctx = cpui::Context::new(spec.ui);
        let mut screen = cpui::Offscreen::new(600.0, 200.0, 1.0).unwrap();
        ctx.frame(&mut screen, &mut app);
        ctx.frame(&mut screen, &mut app);

        let snap = screen.snapshot();
        // 采样引用行右侧空白背景（远离文字与左侧竖条），验证已按透明度与页面背景混合而非实心强调色。
        let quote_row = &app.0.layout.rows[0];
        let sample_y = (quote_row.y + quote_row.height * 0.5) as usize;
        let sample_x = (snap.width as usize * 3) / 4;
        let px = snap.pixels[sample_y * snap.width as usize + sample_x];
        let r = ((px >> 16) & 0xff) as i32;
        let g = ((px >> 8) & 0xff) as i32;
        let b = (px & 0xff) as i32;
        let bg = spec.ui.background;
        let bg_r = (bg.r * 255.0).round() as i32;
        let bg_g = (bg.g * 255.0).round() as i32;
        let bg_b = (bg.b * 255.0).round() as i32;
        // 浅色/深色主题的引用底色透明度约 0.08~0.09，RGB 距页面底色应很小，远低于实心强调色。
        assert!((r - bg_r).abs() <= 24 && (g - bg_g).abs() <= 24 && (b - bg_b).abs() <= 24,
            "quote background for {:?} lost alpha: got ({r},{g},{b}) vs bg ({bg_r},{bg_g},{bg_b})",
            builtin
        );
        assert!(px != ((bg_r as u32) << 16 | (bg_g as u32) << 8 | bg_b as u32),
            "quote background for {:?} should still be visibly tinted",
            builtin
        );
    }
}
