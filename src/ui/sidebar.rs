//! Sidebar view: Outline and Workspace File Tree.

use std::collections::HashSet;
use std::path::PathBuf;

use cpui::{IconName, Ui};

use crate::command::Command;
use crate::i18n::Locale;
use crate::markdown::OutlineItem;
use crate::theme::ThemeSpec;
use crate::ui::SidebarTab;
use crate::workspace::{FileTreeNode, Workspace};

pub struct SidebarProps<'a> {
    pub locale: Locale,
    pub spec: ThemeSpec,
    pub outline: &'a [OutlineItem],
    pub active_outline: Option<usize>,
    pub workspace: &'a Workspace,
    pub current_file: Option<&'a PathBuf>,
}

pub fn show_sidebar(
    ui: &mut Ui<'_>,
    tab: &mut SidebarTab,
    props: &SidebarProps<'_>,
    out_commands: &mut Vec<Command>,
    out_jump_line: &mut Option<usize>,
    out_toggle_dir: &mut Option<PathBuf>,
) {
    let s = props.locale.strings();
    let theme = props.spec.ui;

    ui.column()
        .fill()
        .bg(theme.surface)
        .children(|ui| {
            ui.row().w_fill().px(10).py(8).children(|ui| {
                ui.segmented(tab)
                    .small()
                    .w_fill()
                    .aria_label(s.sidebar_aria)
                    .children(|group| {
                        group.item(SidebarTab::Outline, s.tab_outline);
                        group.item(SidebarTab::Files, s.tab_files);
                    });
            });

            match *tab {
                SidebarTab::Outline => {
                    show_outline_panel(
                        ui,
                        props.locale,
                        props.outline,
                        props.active_outline,
                        out_jump_line,
                    );
                }
                SidebarTab::Files => {
                    show_files_panel(
                        ui,
                        props.locale,
                        props.workspace,
                        props.current_file,
                        out_commands,
                        out_toggle_dir,
                    );
                }
            }
        });
}

fn show_outline_panel(
    ui: &mut Ui<'_>,
    locale: Locale,
    items: &[OutlineItem],
    active_idx: Option<usize>,
    out_jump_line: &mut Option<usize>,
) {
    let s = locale.strings();
    let mut selected = active_idx;

    let compact = ui.theme().compact();
    ui.with_theme(compact, |ui| {
        ui.scroll().fill().px(8).py(6).gap(1).children(|ui| {
            if items.is_empty() {
                ui.text(s.no_headings).text_sm().muted().m(8);
            } else {
                for (idx, item) in items.iter().enumerate() {
                    let indent = (item.level.saturating_sub(1) as f32) * 12.0;
                    ui.key(idx, |ui| {
                        ui.row().w_fill().pl(indent).children(|ui| {
                            let resp = ui
                                .sidebar_item(&mut selected, Some(idx), &item.title)
                                .response();
                            if resp.clicked() || resp.changed() {
                                *out_jump_line = Some(item.line);
                            }
                        });
                    });
                }
            }
        });
    });
}

fn show_files_panel(
    ui: &mut Ui<'_>,
    locale: Locale,
    workspace: &Workspace,
    current_file: Option<&PathBuf>,
    out_commands: &mut Vec<Command>,
    out_toggle_dir: &mut Option<PathBuf>,
) {
    let s = locale.strings();
    let mut selected_file = current_file.cloned();
    let mut open_path: Option<PathBuf> = None;

    let compact = ui.theme().compact();
    ui.with_theme(compact, |ui| {
        ui.scroll().fill().px(8).py(6).gap(1).children(|ui| {
            if let Some(dir) = &workspace.root {
                let dir_name = dir
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| dir.display().to_string());
                ui.row()
                    .w_fill()
                    .px(4)
                    .pb(4)
                    .gap(4)
                    .items_center()
                    .children(|ui| {
                        ui.text(dir_name)
                            .text_sm()
                            .font_bold()
                            .muted()
                            .truncate();
                        ui.spacer();
                        if ui
                            .button("")
                            .icon(IconName::Search)
                            .ghost()
                            .small()
                            .tooltip(s.quick_open_tip)
                            .clicked()
                        {
                            out_commands.push(Command::OpenQuickOpen);
                        }
                        if ui
                            .button("")
                            .icon(IconName::Refresh)
                            .ghost()
                            .small()
                            .tooltip(s.refresh_folder_tip)
                            .clicked()
                        {
                            out_commands.push(Command::RefreshWorkspace);
                        }
                    });

                if workspace.tree.is_empty() {
                    ui.text(s.no_md_files).text_sm().muted().m(8);
                } else {
                    render_file_tree_nodes(
                        ui,
                        &workspace.tree,
                        0,
                        &workspace.expanded_dirs,
                        &mut selected_file,
                        &mut open_path,
                        out_toggle_dir,
                    );
                }
            } else {
                ui.column().p(10).gap(8).children(|ui| {
                    ui.text(s.open_folder_prompt).text_sm().muted();
                    if ui.button(s.open_folder_btn).outline().small().clicked() {
                        out_commands.push(Command::OpenFolderDialog);
                    }
                });
            }
        });
    });

    if let Some(path) = open_path {
        out_commands.push(Command::OpenFile(path));
    }
}

fn render_file_tree_nodes(
    ui: &mut Ui<'_>,
    nodes: &[FileTreeNode],
    depth: usize,
    expanded: &HashSet<PathBuf>,
    selected_file: &mut Option<PathBuf>,
    open_path: &mut Option<PathBuf>,
    toggle_dir: &mut Option<PathBuf>,
) {
    let indent = (depth as f32) * 14.0;
    for node in nodes {
        match node {
            FileTreeNode::Dir {
                name,
                path,
                children,
            } => {
                let is_open = expanded.contains(path);
                let icon = if is_open {
                    IconName::FolderOpen
                } else {
                    IconName::Folder
                };
                ui.key(path, |ui| {
                    ui.row().w_fill().pl(indent).children(|ui| {
                        let mut dummy = false;
                        let resp = ui
                            .sidebar_item(&mut dummy, true, name)
                            .icon(icon)
                            .badge(children.len())
                            .response();
                        if resp.clicked() || resp.changed() {
                            *toggle_dir = Some(path.clone());
                        }
                    });
                });
                if is_open {
                    render_file_tree_nodes(
                        ui,
                        children,
                        depth + 1,
                        expanded,
                        selected_file,
                        open_path,
                        toggle_dir,
                    );
                }
            }
            FileTreeNode::File { name, path } => {
                ui.key(path, |ui| {
                    ui.row().w_fill().pl(indent).children(|ui| {
                        let resp = ui
                            .sidebar_item(selected_file, Some(path.clone()), name)
                            .icon(IconName::FileMarkdown)
                            .response();
                        if resp.clicked() || resp.changed() {
                            *open_path = Some(path.clone());
                        }
                    });
                });
            }
        }
    }
}
