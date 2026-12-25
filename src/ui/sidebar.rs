//! Sidebar view: Outline (with folding, filtering & auto-scroll),
//! Workspace File Tree (with CRUD context menus, filtering, locate & expand/collapse),
//! and Workspace Full-Text Search.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use cpui::{CursorIcon, IconName, Ui};

use crate::command::Command;
use crate::i18n::{Locale, format_search_summary};
use crate::markdown::OutlineItem;
use crate::theme::ThemeSpec;
use crate::ui::SidebarTab;
use crate::workspace::{
    FileTreeNode, Workspace, WorkspaceSearchEngine, WorkspaceSearchResults, fuzzy_filter_files,
    fuzzy_score,
};

#[derive(Debug)]
pub struct SidebarState {
    pub tab: SidebarTab,
    // Outline
    pub outline_filter: String,
    pub collapsed_outline_lines: HashSet<usize>,
    last_active_outline: Option<usize>,
    last_outline_doc_id: u64,
    // Files
    pub files_filter: String,
    pub scroll_to_active_file: bool,
    // Workspace Search
    pub search_query: String,
    pub search_case_sensitive: bool,
    pub focus_search_input: bool,
    search_cache_key: (u64, u64, String, bool),
    search_engine: WorkspaceSearchEngine,
    search_results: WorkspaceSearchResults,
    collapsed_search_files: HashSet<PathBuf>,
}

impl Default for SidebarState {
    fn default() -> Self {
        Self {
            tab: SidebarTab::Outline,
            outline_filter: String::new(),
            collapsed_outline_lines: HashSet::new(),
            last_active_outline: None,
            last_outline_doc_id: 0,
            files_filter: String::new(),
            scroll_to_active_file: false,
            search_query: String::new(),
            search_case_sensitive: false,
            focus_search_input: false,
            search_cache_key: (0, 0, String::new(), false),
            search_engine: WorkspaceSearchEngine::default(),
            search_results: WorkspaceSearchResults::default(),
            collapsed_search_files: HashSet::new(),
        }
    }
}

impl SidebarState {
    pub fn open_workspace_search(&mut self) {
        self.tab = SidebarTab::Search;
        self.focus_search_input = true;
    }

    pub fn invalidate_search_cache(&mut self) {
        self.search_cache_key = (u64::MAX, u64::MAX, String::new(), false);
    }

    /// Zero-allocation check for whether workspace search needs to re-run this frame.
    pub fn needs_search_refresh(&self, workspace_rev: u64, live_content_rev: u64) -> bool {
        self.tab == SidebarTab::Search
            && !self.search_query.trim().is_empty()
            && (self.search_cache_key.0 != workspace_rev
                || self.search_cache_key.1 != live_content_rev
                || self.search_cache_key.2 != self.search_query
                || self.search_cache_key.3 != self.search_case_sensitive)
    }

    fn sync_outline_doc(&mut self, doc_id: u64) {
        if self.last_outline_doc_id != doc_id {
            self.last_outline_doc_id = doc_id;
            self.collapsed_outline_lines.clear();
            self.last_active_outline = None;
        }
    }

    fn sync_async_search(
        &mut self,
        ui: &Ui<'_>,
        workspace: &Workspace,
        live_content_rev: u64,
        build_live_overrides: impl FnOnce() -> HashMap<PathBuf, String>,
    ) {
        if let Some(done) = self.search_engine.poll_results() {
            self.search_results = done;
        }

        let trimmed_empty = self.search_query.trim().is_empty();
        if trimmed_empty {
            if self.search_engine.is_searching() || !self.search_results.files.is_empty() {
                self.search_engine.cancel();
                self.search_results = WorkspaceSearchResults::default();
            }
            self.search_cache_key = (
                workspace.revision,
                live_content_rev,
                self.search_query.clone(),
                self.search_case_sensitive,
            );
            return;
        }

        if self.needs_search_refresh(workspace.revision, live_content_rev) {
            self.search_cache_key = (
                workspace.revision,
                live_content_rev,
                self.search_query.clone(),
                self.search_case_sensitive,
            );
            self.search_engine.submit(
                ui.waker(),
                workspace.flat_files.clone(),
                build_live_overrides(),
                self.search_query.clone(),
                self.search_case_sensitive,
                300,
            );
        }
    }
}

pub struct SidebarProps<'a> {
    pub locale: Locale,
    pub spec: ThemeSpec,
    pub doc_id: u64,
    pub outline: &'a [OutlineItem],
    pub active_outline: Option<usize>,
    pub workspace: &'a Workspace,
    pub current_file: Option<&'a PathBuf>,
    pub dirty_files: &'a HashSet<PathBuf>,
    pub live_content_rev: u64,
}

pub fn show_sidebar(
    ui: &mut Ui<'_>,
    state: &mut SidebarState,
    props: &SidebarProps<'_>,
    build_live_overrides: impl FnOnce() -> HashMap<PathBuf, String>,
    out_commands: &mut Vec<Command>,
    out_jump_line: &mut Option<usize>,
    out_toggle_dir: &mut Option<PathBuf>,
) {
    let s = props.locale.strings();
    let theme = props.spec.ui;

    state.sync_outline_doc(props.doc_id);

    ui.column()
        .fill()
        .bg(theme.surface)
        .children(|ui| {
            ui.row().w_fill().px(10).py(8).children(|ui| {
                ui.segmented(&mut state.tab)
                    .small()
                    .w_fill()
                    .aria_label(s.sidebar_aria)
                    .children(|group| {
                        group.item(SidebarTab::Outline, s.tab_outline);
                        group.item(SidebarTab::Files, s.tab_files);
                        group.item(SidebarTab::Search, s.tab_search);
                    });
            });

            match state.tab {
                SidebarTab::Outline => {
                    show_outline_panel(
                        ui,
                        state,
                        props.locale,
                        props.outline,
                        props.active_outline,
                        out_jump_line,
                    );
                }
                SidebarTab::Files => {
                    show_files_panel(
                        ui,
                        state,
                        props.locale,
                        props.workspace,
                        props.current_file,
                        props.dirty_files,
                        out_commands,
                        out_toggle_dir,
                    );
                }
                SidebarTab::Search => {
                    show_search_panel(
                        ui,
                        state,
                        props.locale,
                        props.workspace,
                        props.live_content_rev,
                        build_live_overrides,
                        out_commands,
                    );
                }
            }
        });
}

fn show_outline_panel(
    ui: &mut Ui<'_>,
    state: &mut SidebarState,
    locale: Locale,
    items: &[OutlineItem],
    active_idx: Option<usize>,
    out_jump_line: &mut Option<usize>,
) {
    let s = locale.strings();
    let active_changed = active_idx != state.last_active_outline;
    state.last_active_outline = active_idx;

    // Identify which headings have nested child headings for folding controls.
    let has_children: Vec<bool> = (0..items.len())
        .map(|i| items.get(i + 1).is_some_and(|next| next.level > items[i].level))
        .collect();
    let any_collapsible = has_children.iter().any(|&b| b);

    if !items.is_empty() {
        ui.row()
            .w_fill()
            .px(8)
            .pb(4)
            .gap(4)
            .items_center()
            .children(|ui| {
                ui.text_input(&mut state.outline_filter)
                    .small()
                    .w_fill()
                    .placeholder(s.outline_filter_placeholder);
                if !state.outline_filter.is_empty()
                    && ui
                        .button("")
                        .icon(IconName::Close)
                        .ghost()
                        .small()
                        .clicked()
                {
                    state.outline_filter.clear();
                }
                if any_collapsible {
                    let any_collapsed = !state.collapsed_outline_lines.is_empty();
                    let (icon, tip) = if any_collapsed {
                        (IconName::ExpandAll, s.outline_expand_all_tip)
                    } else {
                        (IconName::CollapseAll, s.outline_collapse_all_tip)
                    };
                    if ui
                        .button("")
                        .icon(icon)
                        .ghost()
                        .small()
                        .tooltip(tip)
                        .clicked()
                    {
                        if any_collapsed {
                            state.collapsed_outline_lines.clear();
                        } else {
                            for (i, &has_ch) in has_children.iter().enumerate() {
                                if has_ch {
                                    state.collapsed_outline_lines.insert(items[i].line);
                                }
                            }
                        }
                    }
                }
            });
    }

    let filter = state.outline_filter.trim().to_owned();

    // Precompute visible indices and fall back active highlight to the enclosing collapsed parent
    // when the active heading is hidden inside a collapsed section.
    let mut visible_indices = Vec::with_capacity(items.len());
    let mut effective_active = active_idx;
    if !filter.is_empty() {
        for (idx, item) in items.iter().enumerate() {
            if fuzzy_score(&filter, &item.title).is_some() {
                visible_indices.push(idx);
            }
        }
    } else {
        let mut hidden_by: Option<(usize, u8)> = None;
        for (idx, item) in items.iter().enumerate() {
            if let Some((parent_idx, col_lvl)) = hidden_by {
                if item.level > col_lvl {
                    if active_idx == Some(idx) {
                        effective_active = Some(parent_idx);
                    }
                    continue;
                }
                hidden_by = None;
            }
            visible_indices.push(idx);
            if has_children[idx] && state.collapsed_outline_lines.contains(&item.line) {
                hidden_by = Some((idx, item.level));
            }
        }
    }

    let mut selected = effective_active;
    let compact = ui.theme().compact();

    ui.with_theme(compact, |ui| {
        ui.scroll().fill().px(8).py(4).gap(1).children(|ui| {
            if items.is_empty() {
                ui.text(s.no_headings).text_sm().muted().m(8);
                return;
            }
            if visible_indices.is_empty() {
                ui.text(s.no_matching_headings).text_sm().muted().m(8);
                return;
            }

            for idx in visible_indices {
                let item = &items[idx];
                let indent = (item.level.saturating_sub(1) as f32) * 11.0;
                let collapsible = filter.is_empty() && has_children[idx];
                let is_collapsed = state.collapsed_outline_lines.contains(&item.line);

                ui.key(idx, |ui| {
                    ui.row()
                        .w_fill()
                        .pl(indent)
                        .gap(1)
                        .items_center()
                        .children(|ui| {
                            if collapsible {
                                let icon = if is_collapsed {
                                    IconName::ChevronRight
                                } else {
                                    IconName::ChevronDown
                                };
                                if ui.button("").icon(icon).ghost().small().clicked() {
                                    if is_collapsed {
                                        state.collapsed_outline_lines.remove(&item.line);
                                    } else {
                                        state.collapsed_outline_lines.insert(item.line);
                                    }
                                }
                            } else if any_collapsible && filter.is_empty() {
                                ui.column().w(20).children(|_| {});
                            }

                            let resp = ui
                                .sidebar_item(&mut selected, Some(idx), &item.title)
                                .response();
                            if active_changed && effective_active == Some(idx) {
                                ui.scroll_into_view(&resp);
                            }
                            if resp.clicked() || resp.changed() {
                                *out_jump_line = Some(item.line);
                            }
                        });
                });
            }
        });
    });
}

#[allow(clippy::too_many_arguments)]
fn show_files_panel(
    ui: &mut Ui<'_>,
    state: &mut SidebarState,
    locale: Locale,
    workspace: &Workspace,
    current_file: Option<&PathBuf>,
    dirty_files: &HashSet<PathBuf>,
    out_commands: &mut Vec<Command>,
    out_toggle_dir: &mut Option<PathBuf>,
) {
    let s = locale.strings();
    let Some(root_dir) = workspace.root.clone() else {
        ui.column().p(12).gap(8).children(|ui| {
            ui.text(s.open_folder_prompt).text_sm().muted();
            if ui.button(s.open_folder_btn).outline().small().clicked() {
                out_commands.push(Command::OpenFolderDialog);
            }
        });
        return;
    };

    let dir_name = root_dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| root_dir.display().to_string());

    // Workspace header & action bar
    ui.row()
        .w_fill()
        .px(10)
        .pb(4)
        .gap(2)
        .items_center()
        .children(|ui| {
            ui.text(dir_name).text_sm().font_bold().muted().truncate();
            ui.spacer();
            if ui
                .button("")
                .icon(IconName::FilePlus)
                .ghost()
                .small()
                .tooltip(s.new_file_tip)
                .clicked()
            {
                out_commands.push(Command::PromptNewFile(root_dir.clone()));
            }
            if ui
                .button("")
                .icon(IconName::FolderPlus)
                .ghost()
                .small()
                .tooltip(s.new_folder_tip)
                .clicked()
            {
                out_commands.push(Command::PromptNewFolder(root_dir.clone()));
            }
            if current_file.is_some_and(|p| p.starts_with(&root_dir))
                && ui
                    .button("")
                    .icon(IconName::Locate)
                    .ghost()
                    .small()
                    .tooltip(s.locate_file_tip)
                    .clicked()
            {
                out_commands.push(Command::LocateActiveFileInTree);
            }
            let any_expanded = workspace.has_expanded_dirs();
            let (fold_icon, fold_tip, fold_cmd) = if any_expanded {
                (
                    IconName::CollapseAll,
                    s.collapse_folders_tip,
                    Command::CollapseAllFolders,
                )
            } else {
                (
                    IconName::ExpandAll,
                    s.expand_folders_tip,
                    Command::ExpandAllFolders,
                )
            };
            if ui
                .button("")
                .icon(fold_icon)
                .ghost()
                .small()
                .tooltip(fold_tip)
                .clicked()
            {
                out_commands.push(fold_cmd);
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

    // Inline filter input + quick open shortcut
    ui.row()
        .w_fill()
        .px(8)
        .pb(4)
        .gap(4)
        .items_center()
        .children(|ui| {
            ui.text_input(&mut state.files_filter)
                .small()
                .w_fill()
                .placeholder(s.files_filter_placeholder);
            if !state.files_filter.is_empty()
                && ui
                    .button("")
                    .icon(IconName::Close)
                    .ghost()
                    .small()
                    .clicked()
            {
                state.files_filter.clear();
            } else if ui
                .button("")
                .icon(IconName::Search)
                .ghost()
                .small()
                .tooltip(s.quick_open_tip)
                .clicked()
            {
                out_commands.push(Command::OpenQuickOpen);
            }
        });

    let mut selected_file = current_file.cloned();
    let mut open_path: Option<PathBuf> = None;
    let filter = state.files_filter.trim().to_owned();
    let compact = ui.theme().compact();

    ui.with_theme(compact, |ui| {
        ui.scroll().fill().px(8).py(4).gap(1).children(|ui| {
            if workspace.tree.is_empty() {
                ui.text(s.no_md_files).text_sm().muted().m(8);
            } else if !filter.is_empty() {
                let matches = fuzzy_filter_files(&workspace.flat_files, &filter);
                if matches.is_empty() {
                    ui.text(s.no_matching_files).text_sm().muted().m(8);
                } else {
                    for file in matches.into_iter().take(100) {
                        ui.key(&file.path, |ui| {
                            let is_dirty = dirty_files.contains(&file.path);
                            let mut item = ui
                                .sidebar_item(&mut selected_file, Some(file.path.clone()), &file.rel_path)
                                .icon(IconName::FileMarkdown);
                            if is_dirty {
                                item = item.badge("•");
                            }
                            let resp = item.response();
                            if resp.clicked() || resp.changed() {
                                open_path = Some(file.path.clone());
                            }
                            attach_file_context_menu(ui, &resp, &file.path, locale, out_commands);
                        });
                    }
                }
            } else {
                render_file_tree_nodes(
                    ui,
                    &workspace.tree,
                    0,
                    &workspace.expanded_dirs,
                    dirty_files,
                    locale,
                    &mut state.scroll_to_active_file,
                    &mut selected_file,
                    &mut open_path,
                    out_toggle_dir,
                    out_commands,
                );
            }
        });
    });

    if let Some(path) = open_path {
        out_commands.push(Command::OpenFile(path));
    }
}

#[allow(clippy::too_many_arguments)]
fn render_file_tree_nodes(
    ui: &mut Ui<'_>,
    nodes: &[FileTreeNode],
    depth: usize,
    expanded: &HashSet<PathBuf>,
    dirty_files: &HashSet<PathBuf>,
    locale: Locale,
    scroll_to_active: &mut bool,
    selected_file: &mut Option<PathBuf>,
    open_path: &mut Option<PathBuf>,
    toggle_dir: &mut Option<PathBuf>,
    out_commands: &mut Vec<Command>,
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
                        attach_folder_context_menu(ui, &resp, path, locale, out_commands);
                    });
                });
                if is_open {
                    render_file_tree_nodes(
                        ui,
                        children,
                        depth + 1,
                        expanded,
                        dirty_files,
                        locale,
                        scroll_to_active,
                        selected_file,
                        open_path,
                        toggle_dir,
                        out_commands,
                    );
                }
            }
            FileTreeNode::File { name, path } => {
                ui.key(path, |ui| {
                    ui.row().w_fill().pl(indent).children(|ui| {
                        let is_dirty = dirty_files.contains(path);
                        let is_selected = selected_file.as_ref() == Some(path);
                        let mut item = ui
                            .sidebar_item(selected_file, Some(path.clone()), name)
                            .icon(IconName::FileMarkdown);
                        if is_dirty {
                            item = item.badge("•");
                        }
                        let resp = item.response();
                        if *scroll_to_active && is_selected {
                            *scroll_to_active = false;
                            ui.scroll_into_view(&resp);
                        }
                        if resp.clicked() || resp.changed() {
                            *open_path = Some(path.clone());
                        }
                        attach_file_context_menu(ui, &resp, path, locale, out_commands);
                    });
                });
            }
        }
    }
}

fn attach_file_context_menu(
    ui: &mut Ui<'_>,
    resp: &cpui::Response,
    path: &Path,
    locale: Locale,
    out_commands: &mut Vec<Command>,
) {
    let s = locale.strings();
    ui.context_menu(resp).children(|ui| {
        if ui
            .menu_item(s.ctx_open_file)
            .icon(IconName::FileOpen)
            .clicked()
        {
            out_commands.push(Command::OpenFile(path.to_path_buf()));
        }
        ui.menu_separator();
        if ui.menu_item(s.ctx_rename).icon(IconName::Edit).clicked() {
            out_commands.push(Command::PromptRenamePath(path.to_path_buf()));
        }
        if ui.menu_item(s.ctx_duplicate).icon(IconName::Copy).clicked() {
            out_commands.push(Command::DuplicateFile(path.to_path_buf()));
        }
        if ui
            .menu_item(s.ctx_reveal_finder)
            .icon(IconName::ExternalLink)
            .clicked()
        {
            out_commands.push(Command::RevealInFinder(path.to_path_buf()));
        }
        if ui.menu_item(s.ctx_copy_path).icon(IconName::Link).clicked() {
            out_commands.push(Command::CopyPath(path.to_path_buf()));
        }
        ui.menu_separator();
        if ui
            .menu_item(s.ctx_delete)
            .icon(IconName::Trash)
            .danger()
            .clicked()
        {
            out_commands.push(Command::PromptDeletePath(path.to_path_buf()));
        }
    });
}

fn attach_folder_context_menu(
    ui: &mut Ui<'_>,
    resp: &cpui::Response,
    path: &Path,
    locale: Locale,
    out_commands: &mut Vec<Command>,
) {
    let s = locale.strings();
    ui.context_menu(resp).children(|ui| {
        if ui
            .menu_item(s.ctx_new_note_here)
            .icon(IconName::FilePlus)
            .clicked()
        {
            out_commands.push(Command::PromptNewFile(path.to_path_buf()));
        }
        if ui
            .menu_item(s.ctx_new_folder_here)
            .icon(IconName::FolderPlus)
            .clicked()
        {
            out_commands.push(Command::PromptNewFolder(path.to_path_buf()));
        }
        ui.menu_separator();
        if ui.menu_item(s.ctx_rename).icon(IconName::Edit).clicked() {
            out_commands.push(Command::PromptRenamePath(path.to_path_buf()));
        }
        if ui
            .menu_item(s.ctx_reveal_finder)
            .icon(IconName::ExternalLink)
            .clicked()
        {
            out_commands.push(Command::RevealInFinder(path.to_path_buf()));
        }
        ui.menu_separator();
        if ui
            .menu_item(s.ctx_delete)
            .icon(IconName::Trash)
            .danger()
            .clicked()
        {
            out_commands.push(Command::PromptDeletePath(path.to_path_buf()));
        }
    });
}

fn show_search_panel(
    ui: &mut Ui<'_>,
    state: &mut SidebarState,
    locale: Locale,
    workspace: &Workspace,
    live_content_rev: u64,
    build_live_overrides: impl FnOnce() -> HashMap<PathBuf, String>,
    out_commands: &mut Vec<Command>,
) {
    let s = locale.strings();
    let theme = ui.theme();

    if workspace.root.is_none() {
        ui.column().p(12).gap(8).children(|ui| {
            ui.text(s.workspace_search_need_folder).text_sm().muted();
            if ui.button(s.open_folder_btn).outline().small().clicked() {
                out_commands.push(Command::OpenFolderDialog);
            }
        });
        return;
    }

    let focus_now = std::mem::take(&mut state.focus_search_input);

    ui.row()
        .w_fill()
        .px(8)
        .pb(4)
        .gap(4)
        .items_center()
        .children(|ui| {
            let input = ui
                .text_input(&mut state.search_query)
                .small()
                .w_fill()
                .placeholder(s.workspace_search_placeholder)
                .response();
            if focus_now {
                ui.focus(&input);
            }

            let case_btn = if state.search_case_sensitive {
                ui.button("Aa").primary().small()
            } else {
                ui.button("Aa").ghost().small()
            };
            if case_btn.tooltip(s.match_case_tip).clicked() {
                state.search_case_sensitive = !state.search_case_sensitive;
            }
            if !state.search_query.is_empty()
                && ui
                    .button("")
                    .icon(IconName::Close)
                    .ghost()
                    .small()
                    .clicked()
            {
                state.search_query.clear();
            }
        });

    state.sync_async_search(ui, workspace, live_content_rev, build_live_overrides);

    if state.search_query.trim().is_empty() {
        ui.text(s.workspace_search_prompt).text_sm().muted().m(10);
        return;
    }

    if state.search_engine.is_searching() && state.search_results.files.is_empty() {
        ui.text(s.workspace_searching).text_sm().muted().m(10);
        return;
    }

    if state.search_results.files.is_empty() {
        ui.text(s.workspace_search_empty).text_sm().muted().m(10);
        return;
    }

    ui.row().w_fill().px(10).pb(4).gap(6).items_center().children(|ui| {
        ui.text(format_search_summary(
            locale,
            state.search_results.total_matches,
            state.search_results.files.len(),
            state.search_results.truncated,
        ))
        .text_sm()
        .muted();
        if state.search_engine.is_searching() {
            ui.text(s.workspace_searching).text_sm().muted();
        }
    });

    let compact = ui.theme().compact();
    let results = &state.search_results;
    let mut toggle_file: Option<PathBuf> = None;

    ui.with_theme(compact, |ui| {
        ui.scroll().fill().px(8).py(2).gap(4).children(|ui| {
            for file in &results.files {
                let collapsed = state.collapsed_search_files.contains(&file.path);
                ui.key(&file.path, |ui| {
                    ui.column().w_fill().gap(1).children(|ui| {
                        let icon = if collapsed {
                            IconName::ChevronRight
                        } else {
                            IconName::ChevronDown
                        };
                        let mut dummy = false;
                        let hdr = ui
                            .sidebar_item(&mut dummy, true, &file.rel_path)
                            .icon(icon)
                            .badge(file.matches.len())
                            .response();
                        if hdr.clicked() || hdr.changed() {
                            toggle_file = Some(file.path.clone());
                        }

                        if !collapsed {
                            for (mi, m) in file.matches.iter().enumerate() {
                                ui.key(mi, |ui| {
                                    let (_, resp) = ui
                                        .row()
                                        .w_fill()
                                        .pl(18)
                                        .pr(6)
                                        .py(4)
                                        .gap(6)
                                        .items_center()
                                        .rounded(5)
                                        .hover(|st| st.bg(theme.muted.alpha(0.65)))
                                        .children_with_response(|ui| {
                                            ui.text(format_args!("{}", m.line_idx + 1))
                                                .text_sm()
                                                .mono()
                                                .muted();
                                            ui.text(&m.preview).text_sm().truncate();
                                        });
                                    if resp.hovered() {
                                        ui.set_cursor(CursorIcon::Pointer);
                                    }
                                    if resp.clicked() {
                                        out_commands.push(Command::OpenFileAtLine {
                                            path: file.path.clone(),
                                            line_idx: m.line_idx,
                                            byte_start: m.byte_start,
                                            byte_len: m.byte_len,
                                        });
                                    }
                                });
                            }
                        }
                    });
                });
            }
        });
    });

    if let Some(path) = toggle_file
        && !state.collapsed_search_files.remove(&path)
    {
        state.collapsed_search_files.insert(path);
    }
}
