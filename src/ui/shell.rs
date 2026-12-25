//! Unified macOS integrated titlebar and quiet status bar.

use cpui::{Align, CursorIcon, IconName, Scrollbar, Ui};

use crate::command::Command;
use crate::editor::EditorMode;
use crate::i18n::{Locale, format_ln_col, format_word_stats};
use crate::session::{AppView, TabItemView};
use crate::theme::{ThemeSpec, TypographyConfig};
use crate::ui::overlays::{AppearanceDialogProps, render_appearance_panel_content};
use crate::ui::{NoticeKind, StatusNotice};

pub struct ToolbarProps<'a> {
    pub view: AppView,
    pub locale: Locale,
    pub spec: ThemeSpec,
    pub can_show_sidebar: bool,
    pub show_sidebar: bool,
    pub doc_name: &'a str,
    pub is_dirty: bool,
    pub external_conflict: bool,
    pub mode: EditorMode,
    pub scrolled: bool,
    pub appearance: &'a AppearanceDialogProps<'a>,
}

pub fn show_toolbar(ui: &mut Ui<'_>, props: &ToolbarProps<'_>, out: &mut Vec<Command>) {
    let s = props.locale.strings();
    let in_editor = props.view == AppView::Editor;
    let theme = props.spec.ui;
    let insets = ui.title_bar_insets();
    let bar_h = insets.height.max(40.0);
    let pad_l = if insets.left > 0.0 {
        insets.left + 8.0
    } else {
        12.0
    };
    let pad_r = insets.right + 12.0;

    let mut palette_resp = None;

    ui.row()
        .w_fill()
        .h(bar_h)
        .pl(pad_l)
        .pr(pad_r)
        .gap(4)
        .items_center()
        .bg(theme.background)
        .drag_window()
        .children(|ui| {
            if props.can_show_sidebar {
                let sidebar_icon = if props.show_sidebar {
                    IconName::Sidebar
                } else {
                    IconName::SidebarCollapsed
                };
                if ui
                    .button("")
                    .icon(sidebar_icon)
                    .ghost()
                    .small()
                    .tooltip(s.toggle_sidebar_tip)
                    .clicked()
                {
                    out.push(Command::ToggleSidebar);
                }
            }

            if in_editor {
                if ui
                    .button("")
                    .icon(IconName::Plus)
                    .ghost()
                    .small()
                    .tooltip(s.new_doc_tip)
                    .clicked()
                {
                    out.push(Command::NewDocument);
                }

                if props.external_conflict
                    && ui
                        .button(s.reload_btn)
                        .icon(IconName::Refresh)
                        .outline()
                        .small()
                        .tooltip(s.reload_tip)
                        .clicked()
                {
                    out.push(Command::ReloadFromDisk);
                }
            }

            ui.spacer();

            if in_editor {
                let dirty_mark = if props.is_dirty { " •" } else { "" };
                ui.text(format_args!("{}{dirty_mark}", props.doc_name))
                    .text_sm()
                    .font_bold()
                    .text_color(theme.foreground.alpha(0.84))
                    .truncate();
            }

            ui.spacer();

            if in_editor {
                if ui
                    .button("")
                    .icon(IconName::Search)
                    .ghost()
                    .small()
                    .tooltip(s.find_tip)
                    .clicked()
                {
                    out.push(Command::ToggleFind);
                }

                let mode_btn = match props.mode {
                    EditorMode::Source => ui.button("").icon(IconName::Code).outline().small(),
                    EditorMode::LivePreview => ui.button("").icon(IconName::Code).ghost().small(),
                };
                if mode_btn.tooltip(s.toggle_mode_tip).clicked() {
                    out.push(Command::ToggleMode);
                }
            }

            palette_resp = Some(
                ui.button("")
                    .icon(IconName::Palette)
                    .ghost()
                    .small()
                    .tooltip(s.appearance_tip)
                    .response(),
            );
        });

    if let Some(trigger) = palette_resp {
        ui.popover(&trigger)
            .align(Align::End)
            .w(348)
            .children(|ui| {
                render_appearance_panel_content(ui, props.appearance, out);
            });
    }

    // Seamless paper canvas when at top; whisper-thin hairline only after scrolling.
    if in_editor && props.scrolled {
        ui.separator();
    }
}

pub fn show_tab_bar(
    ui: &mut Ui<'_>,
    tabs: &[TabItemView],
    last_active_tab_id: &mut Option<u64>,
    locale: Locale,
    spec: ThemeSpec,
    out: &mut Vec<Command>,
) {
    if tabs.is_empty() {
        *last_active_tab_id = None;
        return;
    }
    let s = locale.strings();
    let theme = spec.ui;
    let total = tabs.len();
    let current_active_id = tabs.iter().find(|t| t.is_active).map(|t| t.id);
    let active_changed = current_active_id != *last_active_tab_id;
    *last_active_tab_id = current_active_id;

    ui.row()
        .w_fill()
        .h(34)
        .bg(theme.surface)
        .items_center()
        .children(|ui| {
            ui.scroll()
                .both_axes()
                .scrollbar(Scrollbar::Scroll)
                .flex_row()
                .fill()
                .items_center()
                .px(8)
                .gap(4)
                .children(|ui| {
                    for (idx, tab) in tabs.iter().enumerate() {
                        ui.key(tab.id, |ui| {
                            let bg = if tab.is_active {
                                theme.background
                            } else {
                                theme.surface
                            };
                            let border_color = if tab.is_active {
                                theme.accent.alpha(0.38)
                            } else {
                                theme.surface
                            };
                            let hover_bg = if tab.is_active {
                                theme.background
                            } else {
                                theme.muted.alpha(0.65)
                            };
                            let text_color = if tab.is_active {
                                theme.foreground
                            } else {
                                theme.muted_foreground
                            };

                            let (_, resp) = ui
                                .row()
                                .h(26)
                                .min_w(84)
                                .max_w(200)
                                .pl(10)
                                .pr(4)
                                .gap(5)
                                .items_center()
                                .bg(bg)
                                .border(1, border_color)
                                .rounded(6)
                                .hover(|st| st.bg(hover_bg))
                                .children_with_response(|ui| {
                                    if tab.external_conflict {
                                        ui.text("•")
                                            .text_sm()
                                            .font_bold()
                                            .text_color(theme.warning);
                                    } else if tab.is_dirty {
                                        ui.text("•")
                                            .text_sm()
                                            .font_bold()
                                            .text_color(theme.accent);
                                    }

                                    if tab.is_active {
                                        ui.text(&tab.title)
                                            .text_sm()
                                            .font_semibold()
                                            .text_color(text_color)
                                            .truncate();
                                    } else {
                                        ui.text(&tab.title)
                                            .text_sm()
                                            .text_color(text_color)
                                            .truncate();
                                    }

                                    ui.spacer();

                                    if ui
                                        .button("")
                                        .icon(IconName::Close)
                                        .ghost()
                                        .small()
                                        .tooltip(s.close_tab_tip)
                                        .clicked()
                                    {
                                        out.push(Command::CloseTab(tab.id));
                                    }
                                });

                            if active_changed && tab.is_active {
                                ui.scroll_into_view(&resp);
                            }
                            if resp.hovered() {
                                ui.set_cursor(CursorIcon::Pointer);
                            }
                            if resp.middle_clicked() {
                                out.push(Command::CloseTab(tab.id));
                            } else if resp.double_clicked() {
                                out.push(Command::RenameTab(tab.id));
                            } else if resp.clicked() && !tab.is_active {
                                out.push(Command::SwitchTab(tab.id));
                            }

                            ui.context_menu(&resp).children(|ui| {
                                if ui
                                    .menu_item(s.ctx_close_tab)
                                    .icon(IconName::Close)
                                    .clicked()
                                {
                                    out.push(Command::CloseTab(tab.id));
                                }
                                if total > 1
                                    && ui.menu_item(s.ctx_close_other_tabs).clicked()
                                {
                                    out.push(Command::CloseOtherTabs(tab.id));
                                }
                                if idx + 1 < total
                                    && ui.menu_item(s.ctx_close_tabs_right).clicked()
                                {
                                    out.push(Command::CloseTabsToRight(tab.id));
                                }
                                ui.menu_separator();
                                if let Some(ref path) = tab.file_path {
                                    if ui
                                        .menu_item(s.ctx_rename)
                                        .icon(IconName::Edit)
                                        .clicked()
                                    {
                                        out.push(Command::RenameTab(tab.id));
                                    }
                                    if ui
                                        .menu_item(s.ctx_reveal_finder)
                                        .icon(IconName::ExternalLink)
                                        .clicked()
                                    {
                                        out.push(Command::RevealInFinder(path.clone()));
                                    }
                                    if ui
                                        .menu_item(s.ctx_copy_path)
                                        .icon(IconName::Copy)
                                        .clicked()
                                    {
                                        out.push(Command::CopyPath(path.clone()));
                                    }
                                } else if ui
                                    .menu_item(s.ctx_save_as)
                                    .icon(IconName::Save)
                                    .clicked()
                                {
                                    out.push(Command::RenameTab(tab.id));
                                }
                            });
                        });
                    }
                });

            ui.row().px(6).gap(2).items_center().children(|ui| {
                if ui
                    .button("")
                    .icon(IconName::Plus)
                    .ghost()
                    .small()
                    .tooltip(s.new_tab_tip)
                    .clicked()
                {
                    out.push(Command::NewDocument);
                }
                if total > 1
                    && ui
                        .button(format_args!("{total}"))
                        .icon(IconName::Layers)
                        .ghost()
                        .small()
                        .tooltip(s.all_tabs_tip)
                        .clicked()
                {
                    out.push(Command::OpenAllTabs);
                }
            });
        });

    ui.separator();
}

pub struct StatusBarProps<'a> {
    pub locale: Locale,
    pub spec: ThemeSpec,
    pub line: usize,
    pub col: usize,
    pub words: usize,
    pub chars: usize,
    pub mode: EditorMode,
    pub typography: TypographyConfig,
    pub notice: Option<&'a StatusNotice>,
    pub approx_win_w: f32,
}

pub fn show_status_bar(ui: &mut Ui<'_>, props: &StatusBarProps<'_>) {
    let theme = props.spec.ui;
    let s = props.locale.strings();
    let show_word_stats = props.approx_win_w >= 680.0;
    let quiet = theme.muted_foreground.alpha(0.74);

    ui.separator();
    ui.row()
        .w_fill()
        .h(26)
        .px(14)
        .gap(12)
        .items_center()
        .bg(theme.background)
        .children(|ui| {
            ui.text(format_ln_col(props.locale, props.line, props.col))
                .text_sm()
                .text_color(quiet);

            if let Some(notice) = props.notice {
                let color = match notice.kind {
                    NoticeKind::Info => theme.muted_foreground,
                    NoticeKind::Success => theme.success,
                    NoticeKind::Warning => theme.warning,
                    NoticeKind::Error => theme.danger,
                };
                ui.text(&notice.text).text_sm().text_color(color).truncate();
            }

            ui.spacer();

            if props.typography.focus_mode {
                ui.text(s.focus_badge)
                    .text_sm()
                    .text_color(theme.accent.alpha(0.88));
            }
            if props.typography.typewriter_mode {
                ui.text(s.typewriter_badge)
                    .text_sm()
                    .text_color(theme.accent.alpha(0.88));
            }

            if show_word_stats {
                ui.text(format_word_stats(props.locale, props.words, props.chars))
                    .text_sm()
                    .text_color(quiet);
            }

            ui.text(props.mode.label(props.locale))
                .text_sm()
                .text_color(quiet);
        });
}
