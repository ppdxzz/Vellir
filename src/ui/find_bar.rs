//! In-document Find & Replace bar.

use std::ops::Range;
use std::sync::Arc;

use cpui::{IconName, Key, Ui};

use crate::i18n::Locale;

#[derive(Debug, Default)]
pub struct FindState {
    pub open: bool,
    pub replace_open: bool,
    pub query: String,
    pub replace_query: String,
    pub case_sensitive: bool,
    pub matches: Arc<[Range<usize>]>,
    pub active: Option<usize>,
    pub cache_key: (u64, u64, String, bool),
    pub focus_input: bool,
    /// 与命中范围对应的文稿长度，用于平移编辑区之后的字节偏移。
    pub matched_doc_bytes: usize,
}

impl FindState {
    pub fn invalidate_cache(&mut self) {
        self.cache_key = (0, 0, String::new(), false);
    }

    pub fn close(&mut self) {
        self.open = false;
        self.replace_open = false;
        self.matches = Arc::default();
        self.active = None;
        self.invalidate_cache();
    }
}

#[derive(Debug, Default)]
pub struct FindBarActions {
    pub close_now: bool,
    pub step_next: bool,
    pub step_prev: bool,
    pub do_replace: bool,
    pub do_replace_all: bool,
    pub query_changed: bool,
}

pub fn show_find_bar(ui: &mut Ui<'_>, state: &mut FindState, locale: Locale) -> FindBarActions {
    let mut actions = FindBarActions::default();
    if !state.open {
        return actions;
    }

    let theme = ui.theme();
    let s = locale.strings();
    let shift = ui.input().shift;

    ui.column()
        .w_fill()
        .px(12)
        .py(6)
        .gap(6)
        .bg(theme.surface)
        .children(|ui| {
            ui.row().w_fill().gap(6).items_center().children(|ui| {
                let toggle_icon = if state.replace_open {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                };
                if ui
                    .button("")
                    .icon(toggle_icon)
                    .ghost()
                    .small()
                    .tooltip(s.toggle_replace_tip)
                    .clicked()
                {
                    state.replace_open = !state.replace_open;
                }

                let input = ui
                    .text_input(&mut state.query)
                    .placeholder(s.find_placeholder)
                    .small()
                    .w_fill()
                    .response();

                if std::mem::take(&mut state.focus_input) {
                    ui.focus(&input);
                }
                actions.query_changed = input.changed();
                if input.submitted() && !input.changed() && ui.input().preedit.is_empty() {
                    if shift {
                        actions.step_prev = true;
                    } else {
                        actions.step_next = true;
                    }
                }
                if ui.key_pressed_on(&input, Key::Escape) {
                    actions.close_now = true;
                }

                let count_text = if state.query.is_empty() {
                    String::new()
                } else if state.matches.is_empty() {
                    "0 / 0".to_owned()
                } else {
                    let cur = state.active.map_or(1, |i| i + 1);
                    format!("{cur} / {}", state.matches.len())
                };
                if !count_text.is_empty() {
                    ui.text(count_text).text_sm().muted();
                }

                let case_btn = if state.case_sensitive {
                    ui.button("Aa").outline().small()
                } else {
                    ui.button("Aa").ghost().small()
                };
                if case_btn.tooltip(s.match_case_tip).clicked() {
                    state.case_sensitive = !state.case_sensitive;
                    actions.query_changed = true;
                }

                if ui
                    .button("")
                    .icon(IconName::ChevronUp)
                    .ghost()
                    .small()
                    .tooltip(s.prev_match_tip)
                    .clicked()
                {
                    actions.step_prev = true;
                }
                if ui
                    .button("")
                    .icon(IconName::ChevronDown)
                    .ghost()
                    .small()
                    .tooltip(s.next_match_tip)
                    .clicked()
                {
                    actions.step_next = true;
                }
                if ui
                    .button("")
                    .icon(IconName::Close)
                    .ghost()
                    .small()
                    .tooltip(s.close_tip)
                    .clicked()
                {
                    actions.close_now = true;
                }
            });

            if state.replace_open {
                ui.row().w_fill().pl(32).gap(6).items_center().children(|ui| {
                    let rep = ui
                        .text_input(&mut state.replace_query)
                        .placeholder(s.replace_placeholder)
                        .small()
                        .w_fill()
                        .response();
                    if rep.submitted() && !rep.changed() && ui.input().preedit.is_empty() {
                        actions.do_replace = true;
                    }
                    if ui.key_pressed_on(&rep, Key::Escape) {
                        actions.close_now = true;
                    }
                    if ui.button(s.replace_btn).outline().small().clicked() {
                        actions.do_replace = true;
                    }
                    if ui.button(s.replace_all_btn).outline().small().clicked() {
                        actions.do_replace_all = true;
                    }
                });
            }
        });
    ui.separator();

    actions
}
