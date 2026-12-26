//! Modal panels, anchored popovers, and native dropdown menu content:
//! Appearance & Typography, More/Format Menu, Quick Open, Unsaved Changes, External Conflict.

use std::path::PathBuf;

use cpui::{CursorIcon, Frame, IconName, Key, Rect, Sizing, StrokeStyle, Ui};

use crate::command::Command;
use crate::i18n::{Locale, format_tab_words};
use crate::session::TabItemView;
use crate::theme::{
    AppearanceMode, ColumnWidth, LineSpacing, ThemeEntry, ThemeKey, ThemeRegistry,
    TypographyConfig,
};
use crate::ui::THEME_SWATCH_BASE_TAG;
use crate::workspace::{FlatFile, fuzzy_filter_files, fuzzy_score};

pub struct AppearanceDialogProps<'a> {
    pub locale: Locale,
    pub registry: &'a ThemeRegistry,
    pub appearance: AppearanceMode,
    pub active_is_dark: bool,
    pub light_theme: &'a ThemeKey,
    pub dark_theme: &'a ThemeKey,
    pub typography: TypographyConfig,
    pub theme_rev: u64,
}

/// Shared Appearance & Typography panel body used by both the anchored toolbar Popover
/// and the `Cmd+,` keyboard dialog.
pub fn render_appearance_panel_content(
    ui: &mut Ui<'_>,
    props: &AppearanceDialogProps<'_>,
    out: &mut Vec<Command>,
) {
    let s = props.locale.strings();
    let entries = props.registry.entries();

    ui.column().w_fill().gap(12).children(|ui| {
        // Appearance mode (System / Light / Dark)
        ui.column().w_fill().gap(6).children(|ui| {
            ui.text(s.appearance_mode_label).text_sm().font_bold().muted();
            let mut mode = props.appearance;
            if ui
                .segmented(&mut mode)
                .small()
                .w_fill()
                .aria_label(s.appearance_mode_label)
                .children(|g| {
                    g.item(AppearanceMode::System, s.appearance_auto);
                    g.item(AppearanceMode::Light, s.appearance_light);
                    g.item(AppearanceMode::Dark, s.appearance_dark);
                })
            {
                out.push(Command::SetAppearance(mode));
            }
        });

        // Light themes
        theme_group_section(
            ui,
            s.theme_section_light,
            entries,
            |e| !e.is_dark && !e.is_custom,
            props.light_theme,
            !props.active_is_dark,
            props.appearance == AppearanceMode::System,
            props.locale,
            props.theme_rev,
            out,
        );

        // Dark themes
        theme_group_section(
            ui,
            s.theme_section_dark,
            entries,
            |e| e.is_dark && !e.is_custom,
            props.dark_theme,
            props.active_is_dark,
            props.appearance == AppearanceMode::System,
            props.locale,
            props.theme_rev,
            out,
        );

        // Custom themes (if any)
        if entries.iter().any(|e| e.is_custom) {
            theme_group_section_any_active(
                ui,
                s.theme_section_custom,
                entries,
                |e| e.is_custom,
                props.light_theme,
                props.dark_theme,
                props.active_is_dark,
                props.appearance == AppearanceMode::System,
                props.locale,
                props.theme_rev,
                out,
            );
        }

        ui.separator();

        // Page width
        ui.column().w_fill().gap(6).children(|ui| {
            ui.text(s.typography_width_label)
                .text_sm()
                .font_bold()
                .muted();
            let mut width = props.typography.column_width;
            if ui
                .segmented(&mut width)
                .small()
                .w_fill()
                .aria_label(s.typography_width_label)
                .children(|g| {
                    g.item(ColumnWidth::Narrow, s.width_narrow);
                    g.item(ColumnWidth::Standard, s.width_standard);
                    g.item(ColumnWidth::Wide, s.width_wide);
                })
            {
                out.push(Command::SetColumnWidth(width));
            }
        });

        // Line spacing
        ui.column().w_fill().gap(6).children(|ui| {
            ui.text(s.typography_spacing_label)
                .text_sm()
                .font_bold()
                .muted();
            let mut spacing = props.typography.line_spacing;
            if ui
                .segmented(&mut spacing)
                .small()
                .w_fill()
                .aria_label(s.typography_spacing_label)
                .children(|g| {
                    g.item(LineSpacing::Compact, s.spacing_compact);
                    g.item(LineSpacing::Comfortable, s.spacing_comfortable);
                    g.item(LineSpacing::Relaxed, s.spacing_relaxed);
                })
            {
                out.push(Command::SetLineSpacing(spacing));
            }
        });

        // Writing flow toggles (Focus Mode + Typewriter Mode on one compact row)
        ui.column().w_fill().gap(6).children(|ui| {
            ui.text(s.flow_section_label).text_sm().font_bold().muted();
            ui.row().w_fill().gap(8).items_center().children(|ui| {
                let focus_btn = if props.typography.focus_mode {
                    ui.button(s.focus_badge).primary().small()
                } else {
                    ui.button(s.focus_badge).outline().small()
                };
                if focus_btn.tooltip(s.focus_mode_label).clicked() {
                    out.push(Command::ToggleFocusMode);
                }

                let tw_btn = if props.typography.typewriter_mode {
                    ui.button(s.typewriter_badge).primary().small()
                } else {
                    ui.button(s.typewriter_badge).outline().small()
                };
                if tw_btn.tooltip(s.typewriter_mode_label).clicked() {
                    out.push(Command::ToggleTypewriterMode);
                }
            });
        });

        ui.separator();

        // Custom themes folder + refresh
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            if ui
                .button(s.custom_themes_folder_btn)
                .icon(IconName::FolderOpen)
                .ghost()
                .small()
                .clicked()
            {
                out.push(Command::OpenThemesFolder);
            }
            ui.spacer();
            if ui
                .button(s.refresh_themes_btn)
                .icon(IconName::Refresh)
                .ghost()
                .small()
                .clicked()
            {
                out.push(Command::RefreshCustomThemes);
            }
        });
    });
}

pub fn show_appearance_dialog(
    ui: &mut Ui<'_>,
    trigger: &mut bool,
    props: &AppearanceDialogProps<'_>,
    out: &mut Vec<Command>,
) {
    if std::mem::take(trigger) {
        ui.close_dialog("quick_open");
        ui.open_dialog("appearance");
    }

    let s = props.locale.strings();
    ui.dialog("appearance")
        .title(s.appearance_title)
        .children(|ui| {
            ui.column().w(360).children(|ui| {
                render_appearance_panel_content(ui, props, out);
            });
        });
}

#[allow(clippy::too_many_arguments)]
fn theme_group_section(
    ui: &mut Ui<'_>,
    title: &str,
    entries: &[ThemeEntry],
    predicate: impl Fn(&ThemeEntry) -> bool,
    selected_key: &ThemeKey,
    group_is_active: bool,
    show_paired_mark: bool,
    locale: Locale,
    theme_rev: u64,
    out: &mut Vec<Command>,
) {
    ui.column().w_fill().gap(6).children(|ui| {
        ui.text(title).text_sm().font_bold().muted();
        ui.row().w_fill().gap(8).items_center().children(|ui| {
            for (idx, entry) in entries.iter().enumerate() {
                if !predicate(entry) {
                    continue;
                }
                let is_selected = &entry.key == selected_key;
                let is_active = group_is_active && is_selected;
                let is_paired = !group_is_active && show_paired_mark && is_selected;
                render_theme_chip(ui, idx, entry, is_active, is_paired, locale, theme_rev, out);
            }
        });
    });
}

#[allow(clippy::too_many_arguments)]
fn theme_group_section_any_active(
    ui: &mut Ui<'_>,
    title: &str,
    entries: &[ThemeEntry],
    predicate: impl Fn(&ThemeEntry) -> bool,
    light_key: &ThemeKey,
    dark_key: &ThemeKey,
    active_is_dark: bool,
    show_paired_mark: bool,
    locale: Locale,
    theme_rev: u64,
    out: &mut Vec<Command>,
) {
    ui.column().w_fill().gap(6).children(|ui| {
        ui.text(title).text_sm().font_bold().muted();
        ui.column().w_fill().gap(4).children(|ui| {
            for (idx, entry) in entries.iter().enumerate() {
                if !predicate(entry) {
                    continue;
                }
                let matches_slot = if entry.is_dark {
                    &entry.key == dark_key
                } else {
                    &entry.key == light_key
                };
                let is_active = matches_slot && (entry.is_dark == active_is_dark);
                let is_paired =
                    matches_slot && show_paired_mark && (entry.is_dark != active_is_dark);
                render_theme_chip(ui, idx, entry, is_active, is_paired, locale, theme_rev, out);
            }
        });
    });
}

#[allow(clippy::too_many_arguments)]
fn render_theme_chip(
    ui: &mut Ui<'_>,
    idx: usize,
    entry: &ThemeEntry,
    is_active: bool,
    is_paired: bool,
    locale: Locale,
    theme_rev: u64,
    out: &mut Vec<Command>,
) {
    ui.key(&entry.key, |ui| {
        ui.row().gap(6).items_center().children(|ui| {
            ui.column().w(20).h(20).children(|ui| {
                ui.custom_area(
                    THEME_SWATCH_BASE_TAG + idx as u32,
                    Sizing::FILL,
                    Sizing::FILL,
                )
                .revision(theme_rev)
                .response();
            });
            let base_label = entry.display_name(locale);
            let btn = if is_active {
                ui.button(base_label).primary().small()
            } else if is_paired {
                ui.button(format!("{base_label} ✓")).outline().small()
            } else {
                ui.button(base_label).outline().small()
            };
            if btn.clicked() {
                out.push(Command::SelectTheme(entry.key.clone()));
            }
        });
    });
}

/// Paints a crisp dual-tone circular swatch (canvas background + accent dot) for a theme entry.
pub fn paint_theme_swatch(frame: &mut Frame<'_>, rect: Rect, entry: &ThemeEntry) {
    let inset = 1.0;
    let r = Rect::new(
        rect.x + inset,
        rect.y + inset,
        (rect.w - inset * 2.0).max(4.0),
        (rect.h - inset * 2.0).max(4.0),
    );
    let rad = r.w * 0.5;
    frame.rounded(r, rad, entry.spec.swatch_bg);
    frame.stroke_rounded(
        r,
        rad,
        StrokeStyle::new(1.0),
        entry.spec.ui.border_strong,
        rect,
    );

    let dot = (r.w * 0.44).max(4.0);
    let dx = r.x + (r.w - dot) * 0.5;
    let dy = r.y + (r.h - dot) * 0.5;
    frame.rounded(Rect::new(dx, dy, dot, dot), dot * 0.5, entry.spec.swatch_accent);
}

#[derive(Debug, Default)]
pub struct QuickOpenState {
    pub trigger: bool,
    pub query: String,
    pub selected: usize,
    results: Vec<usize>,
    results_key: Option<(u64, String)>,
}

impl QuickOpenState {
    pub fn open(&mut self) {
        self.trigger = true;
        self.query.clear();
        self.selected = 0;
    }
}

pub fn show_quick_open_dialog(
    ui: &mut Ui<'_>,
    state: &mut QuickOpenState,
    has_workspace: bool,
    flat_files: &[FlatFile],
    workspace_revision: u64,
    locale: Locale,
    out: &mut Vec<Command>,
) {
    if std::mem::take(&mut state.trigger) {
        ui.close_dialog("appearance");
        ui.open_dialog("quick_open");
    }

    let mut picked_path: Option<PathBuf> = None;
    let mut close_dialog = false;

    let s = locale.strings();
    ui.dialog("quick_open")
        .title(s.quick_open_title)
        .children(|ui| {
            let mut move_down = ui.take_key(Key::Down);
            let mut move_up = ui.take_key(Key::Up);
            let enter_pressed = ui.take_key(Key::Enter);

            let search = ui
                .text_input(&mut state.query)
                .placeholder(s.quick_open_placeholder)
                .autofocus()
                .response();
            if search.changed() {
                state.selected = 0;
                move_down = false;
                move_up = false;
            }

            if state.results_key.as_ref().is_none_or(|(rev, q)| *rev != workspace_revision || *q != state.query) {
                state.results = fuzzy_filter_files(flat_files, &state.query, 40);
                state.results_key = Some((workspace_revision, state.query.clone()));
            }
            let matches = &state.results;
            let visible_count = matches.len();

            if visible_count > 0 {
                if move_down {
                    state.selected = (state.selected + 1) % visible_count;
                }
                if move_up {
                    state.selected = (state.selected + visible_count - 1) % visible_count;
                }
                state.selected = state.selected.min(visible_count - 1);
                if enter_pressed {
                    picked_path = Some(flat_files[matches[state.selected]].path.clone());
                    close_dialog = true;
                }
            }

            ui.separator();

            let compact = ui.theme().compact();
            ui.with_theme(compact, |ui| {
                ui.scroll().w(440).h(280).gap(2).children(|ui| {
                    if !has_workspace {
                        ui.text(s.quick_open_need_folder).text_sm().muted().m(8);
                    } else if visible_count == 0 {
                        ui.text(s.quick_open_empty).text_sm().muted().m(8);
                    } else {
                        let mut cur = Some(state.selected);
                        for (i, &index) in matches.iter().enumerate() {
                            let file = &flat_files[index];
                            ui.key(&file.path, |ui| {
                                let resp = ui
                                    .sidebar_item(&mut cur, Some(i), &file.rel_path)
                                    .icon(IconName::FileMarkdown)
                                    .response();
                                if (move_down || move_up || search.changed()) && i == state.selected {
                                    ui.scroll_into_view(&resp);
                                }
                                if resp.clicked() || resp.changed() {
                                    picked_path = Some(file.path.clone());
                                    close_dialog = true;
                                }
                            });
                        }
                    }
                });
            });
        });

    if close_dialog {
        ui.close_dialog("quick_open");
    }
    if let Some(path) = picked_path {
        out.push(Command::OpenFile(path));
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnsavedDecision {
    None,
    Cancel,
    Discard,
    Save,
}

pub fn show_unsaved_dialog(
    ui: &mut Ui<'_>,
    trigger: &mut bool,
    doc_label: &str,
    locale: Locale,
) -> UnsavedDecision {
    if std::mem::take(trigger) {
        ui.close_dialog("all_tabs");
        ui.close_dialog("quick_open");
        ui.close_dialog("appearance");
        ui.close_dialog("path_prompt");
        ui.close_dialog("delete_confirm");
        ui.open_dialog("unsaved_changes");
    }
    let s = locale.strings();
    let mut decision = UnsavedDecision::None;
    ui.dialog("unsaved_changes")
        .title(s.unsaved_title)
        .children(|ui| {
            ui.column().w(380).gap(14).children(|ui| {
                ui.text(format_args!(
                    "{}{doc_label}{}",
                    s.unsaved_prompt_prefix, s.unsaved_prompt_suffix
                ))
                .text_sm();
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    if ui.button(s.btn_discard).danger().small().clicked() {
                        decision = UnsavedDecision::Discard;
                    }
                    ui.spacer();
                    if ui.button(s.btn_cancel).ghost().small().clicked() {
                        decision = UnsavedDecision::Cancel;
                    }
                    if ui.button(s.btn_save).primary().small().clicked() {
                        decision = UnsavedDecision::Save;
                    }
                });
            });
        });

    if decision != UnsavedDecision::None {
        ui.close_dialog("unsaved_changes");
        return decision;
    }
    if ui.dialog_dismissed("unsaved_changes") {
        return UnsavedDecision::Cancel;
    }
    UnsavedDecision::None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictDecision {
    None,
    Cancel,
    Reload,
    SaveAs,
    Overwrite,
}

pub fn show_conflict_dialog(
    ui: &mut Ui<'_>,
    trigger: &mut bool,
    doc_label: &str,
    locale: Locale,
) -> ConflictDecision {
    if std::mem::take(trigger) {
        ui.open_dialog("external_conflict");
    }
    let s = locale.strings();
    let mut decision = ConflictDecision::None;
    ui.dialog("external_conflict")
        .title(s.conflict_title)
        .children(|ui| {
            ui.column().w(420).gap(14).children(|ui| {
                ui.text(format_args!(
                    "{}{doc_label}{}",
                    s.conflict_prompt_prefix, s.conflict_prompt_suffix
                ))
                .text_sm();
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    if ui.button(s.btn_overwrite).danger().small().clicked() {
                        decision = ConflictDecision::Overwrite;
                    }
                    if ui.button(s.btn_reload_disk).outline().small().clicked() {
                        decision = ConflictDecision::Reload;
                    }
                    ui.spacer();
                    if ui.button(s.btn_cancel).ghost().small().clicked() {
                        decision = ConflictDecision::Cancel;
                    }
                    if ui.button(s.btn_save_as).primary().small().clicked() {
                        decision = ConflictDecision::SaveAs;
                    }
                });
            });
        });

    if decision != ConflictDecision::None {
        ui.close_dialog("external_conflict");
        return decision;
    }
    if ui.dialog_dismissed("external_conflict") {
        return ConflictDecision::Cancel;
    }
    ConflictDecision::None
}

#[derive(Debug, Default)]
pub struct AllTabsState {
    pub trigger: bool,
    pub query: String,
    pub selected: usize,
}

impl AllTabsState {
    pub fn open_with_active(&mut self, active_idx: usize) {
        self.trigger = true;
        self.query.clear();
        self.selected = active_idx;
    }
}

/// Visual overview & fuzzy switcher for all currently open tabs (`Cmd+Shift+\`).
pub fn show_all_tabs_dialog(
    ui: &mut Ui<'_>,
    state: &mut AllTabsState,
    tabs: &[TabItemView],
    locale: Locale,
    out: &mut Vec<Command>,
) {
    if std::mem::take(&mut state.trigger) {
        ui.close_dialog("appearance");
        ui.close_dialog("quick_open");
        ui.open_dialog("all_tabs");
    }
    if tabs.is_empty() && ui.is_dialog_open("all_tabs") {
        ui.close_dialog("all_tabs");
        return;
    }

    let s = locale.strings();
    let theme = ui.theme();
    let mut picked_id: Option<u64> = None;
    let mut close_id: Option<u64> = None;
    let mut close_dialog = false;

    ui.dialog("all_tabs")
        .title(s.all_tabs_title)
        .children(|ui| {
            let mut move_down = ui.take_key(Key::Down);
            let mut move_up = ui.take_key(Key::Up);
            let enter_pressed = ui.take_key(Key::Enter);

            let search = ui
                .text_input(&mut state.query)
                .placeholder(s.all_tabs_placeholder)
                .autofocus()
                .response();
            if search.changed() {
                state.selected = 0;
                move_down = false;
                move_up = false;
            }

            let q = state.query.trim();
            let filtered: Vec<&TabItemView> = if q.is_empty() {
                tabs.iter().collect()
            } else {
                let mut scored: Vec<(i32, &TabItemView)> = tabs
                    .iter()
                    .filter_map(|t| {
                        let s_title = fuzzy_score(q, &t.title).map(|v| v + 20);
                        let s_sub = t.subtitle.as_deref().and_then(|sub| fuzzy_score(q, sub));
                        let best = match (s_title, s_sub) {
                            (Some(a), Some(b)) => Some(a.max(b)),
                            (a, b) => a.or(b),
                        }?;
                        Some((best, t))
                    })
                    .collect();
                scored.sort_by_key(|a| std::cmp::Reverse(a.0));
                scored.into_iter().map(|(_, t)| t).collect()
            };

            let count = filtered.len();
            let nav_moved = move_down || move_up;
            if count > 0 {
                if move_down {
                    state.selected = (state.selected + 1) % count;
                }
                if move_up {
                    state.selected = (state.selected + count - 1) % count;
                }
                state.selected = state.selected.min(count - 1);
                if enter_pressed {
                    picked_id = Some(filtered[state.selected].id);
                    close_dialog = true;
                }
            }

            ui.separator();

            let compact = ui.theme().compact();
            ui.with_theme(compact, |ui| {
                ui.scroll().w(480).h(300).gap(4).children(|ui| {
                    if filtered.is_empty() {
                        ui.text(s.all_tabs_empty).text_sm().muted().m(8);
                    } else {
                        for (i, tab) in filtered.iter().enumerate() {
                            let is_sel = i == state.selected;
                            let row_bg = if is_sel {
                                theme.accent.alpha(0.12)
                            } else if tab.is_active {
                                theme.muted.alpha(0.55)
                            } else {
                                theme.surface
                            };
                            let border = if is_sel {
                                theme.accent.alpha(0.45)
                            } else {
                                theme.border.alpha(0.6)
                            };
                            ui.key(tab.id, |ui| {
                                let (_, resp) = ui
                                    .row()
                                    .w_fill()
                                    .px(10)
                                    .py(7)
                                    .gap(8)
                                    .items_center()
                                    .bg(row_bg)
                                    .border(1, border)
                                    .rounded(6)
                                    .hover(|st| st.bg(theme.muted.alpha(0.75)))
                                    .children_with_response(|ui| {
                                        ui.icon(IconName::FileMarkdown);
                                        ui.column().w_fill().gap(1).children(|ui| {
                                            ui.row().w_fill().gap(6).items_center().children(|ui| {
                                                ui.text(&tab.title)
                                                    .text_sm()
                                                    .font_semibold()
                                                    .truncate();
                                                if tab.is_dirty {
                                                    ui.text("•")
                                                        .text_sm()
                                                        .font_bold()
                                                        .text_color(theme.accent);
                                                }
                                                if tab.external_conflict {
                                                    ui.text("!")
                                                        .text_sm()
                                                        .font_bold()
                                                        .text_color(theme.warning);
                                                }
                                            });
                                            ui.row().w_fill().gap(8).items_center().children(|ui| {
                                                if let Some(ref sub) = tab.subtitle {
                                                    ui.text(sub).text_sm().muted().truncate();
                                                }
                                                ui.spacer();
                                                ui.text(format_tab_words(locale, tab.word_count))
                                                    .text_sm()
                                                    .muted();
                                            });
                                        });
                                        if ui
                                            .button("")
                                            .icon(IconName::Close)
                                            .ghost()
                                            .small()
                                            .tooltip(s.close_tab_tip)
                                            .clicked()
                                        {
                                            close_id = Some(tab.id);
                                        }
                                    });
                                if nav_moved && is_sel {
                                    ui.scroll_into_view(&resp);
                                }
                                if resp.hovered() {
                                    ui.set_cursor(CursorIcon::Pointer);
                                }
                                if resp.clicked() {
                                    picked_id = Some(tab.id);
                                    close_dialog = true;
                                }
                            });
                        }
                    }
                });
            });
        });

    if close_dialog {
        ui.close_dialog("all_tabs");
    }
    if let Some(id) = close_id {
        out.push(Command::CloseTab(id));
    }
    if let Some(id) = picked_id {
        out.push(Command::SwitchTab(id));
    }
}

#[derive(Debug, Clone)]
pub enum PathPromptKind {
    NewFile(PathBuf),
    NewFolder(PathBuf),
    Rename(PathBuf),
}

#[derive(Debug, Default)]
pub struct PathPromptState {
    pub trigger: bool,
    pub select_stem_on_open: bool,
    pub kind: Option<PathPromptKind>,
    pub value: String,
    pub error: Option<String>,
}

impl PathPromptState {
    pub fn open(&mut self, kind: PathPromptKind, initial_value: String) {
        self.select_stem_on_open = matches!(kind, PathPromptKind::Rename(ref p) if p.is_file());
        self.kind = Some(kind);
        self.value = initial_value;
        self.error = None;
        self.trigger = true;
    }

    pub fn clear(&mut self) {
        self.kind = None;
        self.value.clear();
        self.error = None;
        self.select_stem_on_open = false;
    }
}

#[derive(Debug, Clone)]
pub struct PathPromptSubmit {
    pub kind: PathPromptKind,
    pub value: String,
}

pub fn show_path_prompt_dialog(
    ui: &mut Ui<'_>,
    state: &mut PathPromptState,
    locale: Locale,
) -> Option<PathPromptSubmit> {
    if std::mem::take(&mut state.trigger) {
        ui.close_dialog("all_tabs");
        ui.close_dialog("quick_open");
        ui.close_dialog("appearance");
        ui.open_dialog("path_prompt");
    }
    let kind = state.kind.clone()?;
    let s = locale.strings();
    let (title, placeholder, ok_label) = match &kind {
        PathPromptKind::NewFile(_) => (s.dlg_new_file_title, s.dlg_new_file_placeholder, s.btn_create),
        PathPromptKind::NewFolder(_) => {
            (s.dlg_new_folder_title, s.dlg_new_folder_placeholder, s.btn_create)
        }
        PathPromptKind::Rename(_) => {
            (s.dlg_rename_title, s.dlg_rename_placeholder, s.btn_confirm_rename)
        }
    };

    let mut submit = false;
    let mut cancel = false;

    ui.dialog("path_prompt")
        .title(title)
        .children(|ui| {
            ui.column().w(380).gap(12).children(|ui| {
                let input = ui
                    .text_input(&mut state.value)
                    .placeholder(placeholder)
                    .autofocus()
                    .response();
                if std::mem::take(&mut state.select_stem_on_open) && !state.value.is_empty() {
                    let stem_end = state
                        .value
                        .rfind('.')
                        .filter(|&dot| dot > 0)
                        .unwrap_or(state.value.len());
                    ui.focus(&input);
                    ui.select_text(&input, 0..stem_end);
                }
                if input.changed() {
                    state.error = None;
                }
                if input.submitted() {
                    submit = true;
                }
                if let Some(ref err) = state.error {
                    let danger = ui.theme().danger;
                    ui.text(err).text_sm().text_color(danger);
                }
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    ui.spacer();
                    if ui.button(s.btn_cancel).ghost().small().clicked() {
                        cancel = true;
                    }
                    if ui.button(ok_label).primary().small().clicked() {
                        submit = true;
                    }
                });
            });
        });

    if cancel || ui.dialog_dismissed("path_prompt") {
        ui.close_dialog("path_prompt");
        state.clear();
        return None;
    }
    if submit {
        return Some(PathPromptSubmit {
            kind,
            value: state.value.clone(),
        });
    }
    None
}

#[derive(Debug, Default)]
pub struct DeleteConfirmState {
    pub trigger: bool,
    pub target: Option<PathBuf>,
}

impl DeleteConfirmState {
    pub fn open(&mut self, target: PathBuf) {
        self.target = Some(target);
        self.trigger = true;
    }
}

pub fn show_delete_confirm_dialog(
    ui: &mut Ui<'_>,
    state: &mut DeleteConfirmState,
    locale: Locale,
) -> Option<PathBuf> {
    if std::mem::take(&mut state.trigger) {
        ui.open_dialog("delete_confirm");
    }
    let target = state.target.clone()?;
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| target.display().to_string());
    let s = locale.strings();
    let mut confirmed = false;
    let mut cancelled = false;

    ui.dialog("delete_confirm")
        .title(s.dlg_delete_title)
        .children(|ui| {
            ui.column().w(380).gap(14).children(|ui| {
                ui.text(format_args!(
                    "{}{name}{}",
                    s.dlg_delete_prompt_prefix, s.dlg_delete_prompt_suffix
                ))
                .text_sm();
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    ui.spacer();
                    if ui.button(s.btn_cancel).ghost().small().clicked() {
                        cancelled = true;
                    }
                    if ui.button(s.btn_delete).danger().small().clicked() {
                        confirmed = true;
                    }
                });
            });
        });

    if confirmed {
        ui.close_dialog("delete_confirm");
        state.target = None;
        return Some(target);
    }
    if cancelled || ui.dialog_dismissed("delete_confirm") {
        ui.close_dialog("delete_confirm");
        state.target = None;
    }
    None
}
