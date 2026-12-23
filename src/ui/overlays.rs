//! Modal panels, anchored popovers, and native dropdown menu content:
//! Appearance & Typography, More/Format Menu, Quick Open, Unsaved Changes, External Conflict.

use std::path::PathBuf;

use cpui::{Frame, IconName, Key, Rect, Sizing, StrokeStyle, Ui};

use crate::command::Command;
use crate::i18n::Locale;
use crate::theme::{
    AppearanceMode, ColumnWidth, LineSpacing, ThemeEntry, ThemeKey, ThemeRegistry,
    TypographyConfig,
};
use crate::ui::THEME_SWATCH_BASE_TAG;
use crate::workspace::{FlatFile, fuzzy_filter_files};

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

            let matches = fuzzy_filter_files(flat_files, &state.query);
            let visible_count = matches.len().min(40);

            if visible_count > 0 {
                if move_down {
                    state.selected = (state.selected + 1) % visible_count;
                }
                if move_up {
                    state.selected = (state.selected + visible_count - 1) % visible_count;
                }
                state.selected = state.selected.min(visible_count - 1);
                if enter_pressed {
                    picked_path = Some(matches[state.selected].path.clone());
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
                        for (i, file) in matches.iter().take(visible_count).enumerate() {
                            ui.key(&file.path, |ui| {
                                let resp = ui
                                    .sidebar_item(&mut cur, Some(i), &file.rel_path)
                                    .icon(IconName::FileMarkdown)
                                    .response();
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
