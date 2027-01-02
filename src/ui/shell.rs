//! Unified macOS integrated titlebar and quiet status bar.

use std::path::Path;

use cpui::{Align, CursorIcon, IconName, Scrollbar, Ui};

use crate::command::Command;
use crate::editor::EditorMode;
use crate::i18n::{Locale, format_ln_col, format_word_stats};
use crate::session::{AppView, TabItemView};
use crate::theme::{ThemeSpec, TypographyConfig};
use crate::ui::overlays::{AppearanceDialogProps, AppearanceTab, render_appearance_panel_content};
use crate::ui::{NoticeKind, StatusNotice};
#[cfg(windows)]
use crate::update::UpdateCheckInterval;

pub struct ToolbarProps<'a> {
    pub view: AppView,
    pub locale: Locale,
    pub spec: ThemeSpec,
    pub can_show_sidebar: bool,
    pub show_sidebar: bool,
    pub mode: EditorMode,
    pub scrolled: bool,
    pub appearance: &'a AppearanceDialogProps<'a>,
    pub tabs: &'a [TabItemView],
    #[cfg(windows)]
    pub can_go_back: bool,
    #[cfg(windows)]
    pub can_go_forward: bool,
    #[cfg(windows)]
    pub update_check: UpdateCheckInterval,
}

pub fn show_toolbar(
    ui: &mut Ui<'_>,
    props: &ToolbarProps<'_>,
    appearance_tab: &mut AppearanceTab,
    out: &mut Vec<Command>,
) {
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
    let active = props.tabs.iter().find(|tab| tab.is_active);
    let single = active.filter(|_| props.tabs.len() == 1);
    let title_max_w = (ui.window_size().0 - pad_l - pad_r).max(0.0) * 0.40;

    let mut palette_resp = None;

    let toolbar = ui
        .row()
        .w_fill()
        .h(bar_h)
        .pl(pad_l)
        .pr(pad_r)
        .gap(4)
        .items_center()
        .bg(theme.background);
    #[cfg(target_os = "macos")]
    let toolbar = toolbar.drag_window();
    toolbar.children(|ui| {
            #[cfg(windows)]
            super::windows_menu::show(ui, props, out);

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
                    .tooltip(if props.tabs.len() > 1 { s.new_tab_tip } else { s.new_doc_tip })
                    .clicked()
                {
                    out.push(Command::NewDocument);
                }

                if let Some(tab) = single {
                    show_close_button(ui, tab.id, props.locale, out);
                }

                if active.is_some_and(|tab| tab.external_conflict)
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

            if let Some(tab) = single {
                ui.key(tab.id, |ui| {
                    let (_, resp) = ui.row()
                        .h(26)
                        .max_w(title_max_w)
                        .px(7)
                        .gap(5)
                        .items_center()
                        .rounded(5)
                        .hover(|st| st.bg(theme.muted))
                        .children_with_response(|ui| show_tab_title(ui, tab, &props.spec));
                    handle_tab_actions(ui, &resp, props.tabs, 0, props.locale, out);
                });
            } else if let Some(dir) = active.and_then(|tab| duplicate_title_parent(tab, props.tabs)) {
                ui.row().max_w(title_max_w).children(|ui| {
                    ui.text(dir.display()).text_sm().text_color(theme.muted_foreground).truncate();
                });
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

                if ui
                    .button("")
                    .icon(IconName::Download)
                    .ghost()
                    .small()
                    .tooltip(s.export_tip)
                    .clicked()
                {
                    out.push(Command::OpenExportDialog(crate::export::ExportFormat::Pdf));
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

            if ui
                .button("")
                .icon(IconName::Settings)
                .ghost()
                .small()
                .tooltip(s.preferences_tip)
                .clicked()
            {
                out.push(Command::OpenPreferences);
            }
        });

    if let Some(trigger) = palette_resp {
        ui.popover(&trigger)
            .align(Align::End)
            .w(372)
            .children(|ui| {
                render_appearance_panel_content(ui, props.appearance, appearance_tab, out);
            });
    }

    // 始终保留 1px 顶栏底边槽位，滚动越过阈值时仅切换颜色，避免整页和侧边栏上下错位跳动。
    let hairline = if in_editor && props.scrolled {
        theme.border
    } else {
        theme.background
    };
    ui.row().w_fill().h(1).bg(hairline).children(|_| {});
}

pub fn show_tab_bar(
    ui: &mut Ui<'_>,
    tabs: &[TabItemView],
    last_active_tab_id: &mut Option<u64>,
    locale: Locale,
    spec: ThemeSpec,
    out: &mut Vec<Command>,
) {
    // 欢迎页上仍需保留单个后台标签，用户可以点击它回到文稿。
    if tabs.is_empty() || matches!(tabs, [tab] if tab.is_active) {
        *last_active_tab_id = None;
        return;
    }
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
                                spec.link.alpha(0.42)
                            } else {
                                theme.surface
                            };
                            let hover_bg = if tab.is_active {
                                theme.background
                            } else {
                                theme.muted.alpha(0.65)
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
                                    show_tab_title(ui, tab, &spec);
                                    ui.spacer();
                                    show_close_button(ui, tab.id, locale, out);
                                });

                            if active_changed && tab.is_active {
                                ui.scroll_into_view(&resp);
                            }
                            handle_tab_actions(ui, &resp, tabs, idx, locale, out);
                        });
                    }
                });

            if total > 1 {
                ui.row().px(6).items_center().children(|ui| {
                    if ui.button(format_args!("{total}")).icon(IconName::Layers).ghost().small().tooltip(locale.strings().all_tabs_tip).clicked() {
                        out.push(Command::OpenAllTabs);
                    }
                });
            }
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
    let quiet = theme.muted_foreground.mix(theme.foreground, 0.22);
    let active = theme.foreground.mix(theme.accent, 0.38);

    ui.separator();
    ui.row()
        .w_fill()
        .h(28)
        .px(14)
        .gap(12)
        .items_center()
        .bg(theme.background)
        .children(|ui| {
            ui.text(format_ln_col(props.locale, props.line, props.col)).text_size(12).text_color(quiet).truncate();

            if let Some(notice) = props.notice {
                let color = match notice.kind {
                    NoticeKind::Info => quiet,
                    NoticeKind::Success => theme.success,
                    NoticeKind::Warning => theme.warning,
                    NoticeKind::Error => theme.danger,
                };
                ui.text(&notice.text).text_size(12).text_color(color).truncate().layout_priority(-1.0).tooltip(&notice.text);
            }

            ui.spacer();

            if props.typography.focus_mode {
                ui.text(s.focus_badge).text_size(12).text_color(active).truncate();
            }
            if props.typography.typewriter_mode {
                ui.text(s.typewriter_badge).text_size(12).text_color(active).truncate();
            }

            if show_word_stats {
                ui.text(format_word_stats(props.locale, props.words, props.chars)).text_size(12).text_color(quiet).truncate();
            }

            ui.text(props.mode.label(props.locale)).text_size(12).text_color(quiet).truncate();
        });
}

// 仅在文件同名时显示当前文稿所在目录，避免额外构造完整路径字符串。
fn duplicate_title_parent<'a>(active: &'a TabItemView, tabs: &[TabItemView]) -> Option<&'a Path> {
    let parent = active.file_path.as_deref()?.parent()?;
    let mut depth = 0;
    for tab in tabs {
        if tab.id != active.id && tab.title == active.title && let Some(other) = tab.file_path.as_deref().and_then(Path::parent) {
            // 两个项目都有 docs 等同名目录时，向前多显示一级即可区分。
            let shared = parent.components().rev().zip(other.components().rev()).take_while(|(a, b)| a == b).count();
            depth = depth.max(shared + 1);
        }
    }
    if depth == 0 {
        return None;
    }
    let prefix = parent.ancestors().nth(depth);
    Some(prefix.and_then(|base| parent.strip_prefix(base).ok()).unwrap_or(parent))
}

// 标题和标签共用状态标记，磁盘冲突与本地未保存可以同时出现。
fn show_tab_title(ui: &mut Ui<'_>, tab: &TabItemView, spec: &ThemeSpec) {
    let theme = &spec.ui;
    if tab.is_dirty {
        ui.text("•").text_sm().font_bold().text_color(spec.link);
    }
    if tab.external_conflict {
        ui.text("!").text_sm().font_bold().text_color(theme.warning);
    }
    let title = ui.text(&tab.title).text_sm().truncate();
    if tab.is_active {
        title.font_semibold().text_color(theme.foreground);
    } else {
        title.text_color(theme.muted_foreground);
    }
}

// 标题栏和标签行的关闭按钮都通过原命令执行未保存检查。
fn show_close_button(ui: &mut Ui<'_>, id: u64, locale: Locale, out: &mut Vec<Command>) {
    if ui.button("").icon(IconName::Close).ghost().small().tooltip(locale.strings().close_tab_tip).clicked() {
        out.push(Command::CloseTab(id));
    }
}

// 复用标签的鼠标操作和上下文菜单，单文稿收起标签行时保留全部入口。
fn handle_tab_actions(ui: &mut Ui<'_>, resp: &cpui::Response, tabs: &[TabItemView], idx: usize, locale: Locale, out: &mut Vec<Command>) {
    let tab = &tabs[idx];
    let total = tabs.len();
    let s = locale.strings();
    if tab.external_conflict {
        ui.tooltip(resp, s.notice_changed_on_disk);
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

    ui.context_menu(resp).children(|ui| {
        if ui.menu_item(s.ctx_close_tab).icon(IconName::Close).clicked() {
            out.push(Command::CloseTab(tab.id));
        }
        if total > 1 && ui.menu_item(s.ctx_close_other_tabs).clicked() {
            out.push(Command::CloseOtherTabs(tab.id));
        }
        if idx + 1 < total && ui.menu_item(s.ctx_close_tabs_right).clicked() {
            out.push(Command::CloseTabsToRight(tab.id));
        }
        ui.menu_separator();
        if let Some(ref path) = tab.file_path {
            if ui.menu_item(s.ctx_rename).icon(IconName::Edit).clicked() {
                out.push(Command::RenameTab(tab.id));
            }
            if ui.menu_item(s.ctx_reveal_finder).icon(IconName::ExternalLink).clicked() {
                out.push(Command::RevealInFinder(path.clone()));
            }
            if ui.menu_item(s.ctx_copy_path).icon(IconName::Copy).clicked() {
                out.push(Command::CopyPath(path.clone()));
            }
        } else if ui.menu_item(s.ctx_save_as).icon(IconName::Save).clicked() {
            out.push(Command::RenameTab(tab.id));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    // 同名文件只展示足以区分它们的目录，切换文稿后不保留上一个目录。
    #[test]
    fn title_disambiguates_files_with_matching_parent_names() {
        let mut tabs = vec![TabItemView {
            id: 1,
            title: "notes.md".into(),
            subtitle: None,
            file_path: Some("work/red/docs/notes.md".into()),
            is_active: true,
            is_dirty: false,
            external_conflict: false,
            word_count: Some(0),
        }];
        assert_eq!(duplicate_title_parent(&tabs[0], &tabs), None);
        tabs.push(TabItemView {
            id: 2,
            file_path: Some("work/blue/docs/notes.md".into()),
            is_active: false,
            ..tabs[0].clone()
        });
        assert_eq!(duplicate_title_parent(&tabs[0], &tabs), Some(Path::new("red/docs")));
        assert_eq!(duplicate_title_parent(&tabs[1], &tabs), Some(Path::new("blue/docs")));
        tabs[1].file_path = Some("work/blue/notes.md".into());
        assert_eq!(duplicate_title_parent(&tabs[0], &tabs), Some(Path::new("docs")));
        tabs[1].title = "other.md".into();
        assert_eq!(duplicate_title_parent(&tabs[0], &tabs), None);
    }
}
