//! Sidebar view: Outline (with folding, filtering & auto-scroll),
//! Workspace File Tree (with CRUD context menus, filtering, locate & expand/collapse),
//! and Workspace Full-Text Search.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use cpui::{CursorIcon, IconName, Style, Ui};

use crate::command::Command;
use crate::i18n::{Locale, format_search_summary};
use crate::markdown::OutlineItem;
use crate::theme::ThemeSpec;
use crate::ui::SidebarTab;
use crate::workspace::{
    FileTreeNode, Workspace, WorkspaceSearchEngine, WorkspaceSearchResults, fuzzy_filter_files,
    fuzzy_score_lowered,
};

#[derive(Debug)]
pub struct SidebarState {
    pub tab: SidebarTab,
    // Outline
    pub outline_filter: String,
    pub collapsed_outline_lines: HashSet<usize>,
    last_active_outline: Option<usize>,
    last_outline_doc_id: u64,
    outline_rows: OutlineRows,
    // Files
    pub files_filter: String,
    pub scroll_to_active_file: bool,
    file_rows: FileRows,
    // Workspace Search
    pub search_query: String,
    pub search_case_sensitive: bool,
    pub focus_search_input: bool,
    search_cache_key: Option<(u64, String, bool)>,
    search_engine: WorkspaceSearchEngine,
    pub(crate) search_results: WorkspaceSearchResults,
    collapsed_search_files: HashSet<PathBuf>,
    changed_paths: HashSet<PathBuf>,
    search_due: Option<Instant>,
    last_query_input: Option<Instant>,
}

impl Default for SidebarState {
    fn default() -> Self {
        Self {
            tab: SidebarTab::Outline,
            outline_filter: String::new(),
            collapsed_outline_lines: HashSet::new(),
            last_active_outline: None,
            last_outline_doc_id: 0,
            outline_rows: OutlineRows::default(),
            files_filter: String::new(),
            scroll_to_active_file: false,
            file_rows: FileRows::default(),
            search_query: String::new(),
            search_case_sensitive: false,
            focus_search_input: false,
            search_cache_key: None,
            search_engine: WorkspaceSearchEngine::default(),
            search_results: WorkspaceSearchResults::default(),
            collapsed_search_files: HashSet::new(),
            changed_paths: HashSet::new(),
            search_due: None,
            last_query_input: None,
        }
    }
}

impl SidebarState {
    pub fn open_workspace_search(&mut self) {
        self.tab = SidebarTab::Search;
        self.focus_search_input = true;
    }

    pub fn invalidate_search_cache(&mut self) {
        if self.search_engine.is_searching() {
            self.search_engine.cancel();
        }
        self.search_cache_key = None;
        self.search_results = WorkspaceSearchResults::default();
        self.changed_paths.clear();
        self.search_due = None;
        self.last_query_input = None;
    }

    /// 查询、大小写或目录快照发生变化时，不能复用旧命中。
    fn needs_search_refresh(&self, workspace_rev: u64) -> bool {
        self.search_cache_key.as_ref().is_none_or(|(rev, query, sensitive)| {
            *rev != workspace_rev || *query != self.search_query || *sensitive != self.search_case_sensitive
        })
    }

    fn sync_outline_doc(&mut self, doc_id: u64) {
        if self.last_outline_doc_id != doc_id {
            self.last_outline_doc_id = doc_id;
            self.collapsed_outline_lines.clear();
            self.last_active_outline = None;
            self.outline_rows = OutlineRows::default();
        }
    }

    /// 合并连续输入与正文编辑，增量更新等上轮结果返回后再提交。
    pub fn sync_async_search(
        &mut self,
        ui: &mut Ui<'_>,
        workspace: &Workspace,
        build_live_overrides: impl FnOnce(Option<&HashSet<PathBuf>>) -> HashMap<PathBuf, ropey::Rope>,
    ) {
        if self.search_query.trim().is_empty() {
            if self.search_cache_key.is_some() || self.last_query_input.is_some() {
                self.invalidate_search_cache();
            }
            return;
        }
        if workspace.is_scanning() {
            return;
        }

        if let Some(due) = self.search_due {
            let now = Instant::now();
            if now < due {
                ui.request_repaint_after(due - now);
                return;
            }
        }
        let refresh = if self.needs_search_refresh(workspace.revision) {
            self.search_cache_key = Some((workspace.revision, self.search_query.clone(), self.search_case_sensitive));
            None
        } else if !self.changed_paths.is_empty() {
            if self.search_engine.is_searching() {
                return;
            }
            Some((std::mem::take(&mut self.search_results), std::mem::take(&mut self.changed_paths)))
        } else {
            return;
        };

        self.changed_paths.clear();
        self.search_due = None;
        self.search_results = WorkspaceSearchResults::default();
        // 若上次结果截断，补查时还可能用到截断位置之后的后台草稿。
        let paths = refresh.as_ref().filter(|(base, _)| !base.truncated).map(|(_, paths)| paths);
        let live = build_live_overrides(paths);
        self.search_engine.submit(ui.waker(), workspace.flat_files.clone(), live, self.search_query.clone(), self.search_case_sensitive, refresh);
    }

    /// 只记录当前工作区内的变动路径，连续输入期间不复制文稿快照。
    pub fn note_search_change(&mut self, workspace: &Workspace, path: &Path) {
        if self.search_cache_key.is_none() || !workspace.root.as_deref().is_some_and(|root| path.starts_with(root)) {
            return;
        }
        if !self.changed_paths.contains(path) {
            self.changed_paths.insert(path.to_path_buf());
        }
        self.search_due = Some(Instant::now() + Duration::from_millis(160));
    }

    /// 磁盘写入可能同时改变链接与源文件，存在别名时重新确认完整结果。
    pub fn note_disk_change(&mut self, workspace: &Workspace, path: &Path) {
        if workspace.has_file_links {
            self.invalidate_search_cache();
        } else {
            self.note_search_change(workspace, path);
        }
    }

    /// 首次输入立即查询，连续输入时取消过期任务，停顿后只搜索最后的关键词。
    fn note_query_input(&mut self, now: Instant) {
        let pause = Duration::from_millis(120);
        let typing = self.last_query_input.is_some_and(|last| now.duration_since(last) < pause);
        self.invalidate_search_cache();
        if !self.search_query.trim().is_empty() {
            self.last_query_input = Some(now);
            if typing {
                self.search_due = Some(now + pause);
            }
        }
    }
}

pub struct SidebarProps<'a> {
    pub locale: Locale,
    pub spec: ThemeSpec,
    pub doc_id: u64,
    pub outline: Option<&'a Arc<[OutlineItem]>>,
    pub active_outline: Option<usize>,
    pub workspace: &'a Workspace,
    pub current_file: Option<&'a PathBuf>,
    pub dirty_files: &'a HashSet<PathBuf>,
}

pub fn show_sidebar(
    ui: &mut Ui<'_>,
    state: &mut SidebarState,
    props: &SidebarProps<'_>,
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
                ui.with_theme(super::control_surface_theme(theme), |ui| {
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
    source: Option<&Arc<[OutlineItem]>>,
    active_idx: Option<usize>,
    out_jump_line: &mut Option<usize>,
) {
    let s = locale.strings();
    let Some(items) = source.filter(|items| !items.is_empty()) else {
        state.last_active_outline = None;
        state.outline_rows = OutlineRows::default();
        ui.text(s.no_headings).text_sm().muted().m(8);
        return;
    };
    let active_changed = active_idx != state.last_active_outline;
    state.last_active_outline = active_idx;
    let rows = &mut state.outline_rows;
    if !rows.source.as_ref().is_some_and(|old| Arc::ptr_eq(items, old)) {
        rows.source = Some(Arc::clone(items));
        rows.any_collapsible = items.windows(2).any(|pair| pair[0].level < pair[1].level);
        rows.dirty = true;
    }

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
            if rows.any_collapsible {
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
                    rows.dirty = true;
                    if any_collapsed {
                        state.collapsed_outline_lines.clear();
                    } else {
                        for pair in items.windows(2) {
                            if pair[0].level < pair[1].level {
                                state.collapsed_outline_lines.insert(pair[0].line);
                            }
                        }
                    }
                }
            }
        });

    let filter = state.outline_filter.trim();
    let filter_changed = filter != rows.filter;
    rows.sync(items, filter, &state.collapsed_outline_lines);
    let active_row = active_idx.and_then(|idx| rows.active_row(idx));
    let mut selected = active_row;
    let compact = ui.theme().compact();
    ui.with_theme(compact, |ui| {
        if rows.visible.is_empty() {
            ui.text(s.no_matching_headings).text_sm().muted().m(8);
            return;
        }
        ui.key(("outline", state.last_outline_doc_id, filter.is_empty()), |ui| {
            let list = ui.list(rows.visible.len()).row_height(25).style(Style::column().fill().px(8).py(4))
                .row_key(|row| items[rows.visible[row]].line)
                .show(|ui, row| {
                    let idx = rows.visible[row];
                    let item = &items[idx];
                    let indent = item.level.saturating_sub(1) as f32 * 11.0;
                    ui.row().w_fill().pl(indent).gap(1).items_center().children(|ui| {
                        if filter.is_empty() && items.get(idx + 1).is_some_and(|next| next.level > item.level) {
                            let is_collapsed = state.collapsed_outline_lines.contains(&item.line);
                            let icon = if is_collapsed { IconName::ChevronRight } else { IconName::ChevronDown };
                            if ui.button("").icon(icon).ghost().small().clicked() {
                                if !state.collapsed_outline_lines.remove(&item.line) {
                                    state.collapsed_outline_lines.insert(item.line);
                                }
                                rows.dirty = true;
                            }
                        } else if rows.any_collapsible && filter.is_empty() {
                            ui.column().w(20).children(|_| {});
                        }

                        let resp = ui.sidebar_item(&mut selected, Some(row), &item.title).response();
                        if resp.clicked() || resp.changed() {
                            *out_jump_line = Some(item.line);
                        }
                    });
                });
            if (active_changed || (filter_changed && filter.is_empty())) && let Some(row) = active_row {
                ui.scroll_to_row(&list, row);
            } else if filter_changed {
                ui.set_top_row(&list, 0, 0);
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

    let filter = state.files_filter.trim();
    let rows = &mut state.file_rows;
    let filter_changed = filter != rows.filter;
    let previous_count = rows.tree.len();
    rows.sync(workspace, filter);
    let compact = ui.theme().compact();
    ui.with_theme(compact, |ui| {
        if workspace.tree.is_empty() {
            let notice = if workspace.is_scanning() { s.workspace_searching } else { s.no_md_files };
            ui.text(notice).text_sm().muted().m(8);
            return;
        }
        if !filter.is_empty() && rows.matches.is_empty() {
            ui.text(s.no_matching_files).text_sm().muted().m(8);
            return;
        }

        ui.key(("files", &workspace.root, filter.is_empty()), |ui| {
            let count = if filter.is_empty() { rows.tree.len() } else { rows.matches.len() };
            let list = ui.list(count).row_height(25).style(Style::column().fill().px(8).py(4))
                .row_key(|row| rows.entry(workspace, row).path)
                .show(|ui, row| {
                    let entry = rows.entry(workspace, row);
                    let path = entry.path;
                    let indent = entry.depth as f32 * 14.0;
                    ui.row().w_fill().pl(indent).children(|ui| {
                        if let Some(child_count) = entry.child_count {
                            let icon = if workspace.expanded_dirs.contains(path) { IconName::FolderOpen } else { IconName::Folder };
                            let mut dummy = false;
                            let resp = ui.sidebar_item(&mut dummy, true, entry.label).icon(icon).badge(child_count).response();
                            if resp.clicked() || resp.changed() {
                                *out_toggle_dir = Some(path.clone());
                            }
                            attach_folder_context_menu(ui, &resp, path, locale, out_commands);
                        } else {
                            let mut selected = current_file == Some(path);
                            let mut item = ui.sidebar_item(&mut selected, true, entry.label).icon(IconName::FileMarkdown);
                            if dirty_files.contains(path) {
                                item = item.badge("•");
                            }
                            let resp = item.response();
                            if resp.clicked() || resp.changed() {
                                out_commands.push(Command::OpenFile(path.clone()));
                            }
                            attach_file_context_menu(ui, &resp, path, locale, out_commands);
                        }
                    });
                });
            if state.scroll_to_active_file && filter.is_empty() && !workspace.is_scanning() {
                // CPUI 依据上次排版的滚动范围判断行是否可见，展开目录后等新范围生效。
                if count != previous_count {
                    ui.request_repaint();
                } else {
                    state.scroll_to_active_file = false;
                    if let Some(path) = current_file && let Some(row) = (0..count).find(|&row| rows.entry(workspace, row).path == path) {
                        ui.scroll_to_row(&list, row);
                    }
                }
            } else if filter_changed {
                ui.set_top_row(&list, 0, 0);
            }
        });
    });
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
            if input.changed() {
                state.note_query_input(Instant::now());
            } else if input.submitted() && ui.input().preedit.is_empty() {
                state.search_due = None;
            }

            let case_btn = if state.search_case_sensitive {
                ui.button("Aa").primary().small()
            } else {
                ui.button("Aa").ghost().small()
            };
            if case_btn.tooltip(s.match_case_tip).clicked() {
                state.search_case_sensitive = !state.search_case_sensitive;
                state.invalidate_search_cache();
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

    if state.search_query.trim().is_empty() {
        ui.text(s.workspace_search_prompt).text_sm().muted().m(10);
        return;
    }
    if state.needs_search_refresh(workspace.revision) || workspace.is_scanning() {
        ui.text(s.workspace_searching).text_sm().muted().m(10);
        return;
    }
    if let Some(done) = state.search_engine.poll_results() {
        state.search_results = done;
    }

    // 等待更新期间不允许按旧行号跳转。
    if state.search_due.is_some() || state.search_engine.is_searching() {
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
    });

    let compact = ui.theme().compact();
    let results = &state.search_results;
    let mut toggle_file: Option<PathBuf> = None;

    // Flatten visible search headers + expanded matches into a lightweight index list
    // so `ui.list()` virtualizes rendering instead of laying out up to 300 rows every frame.
    enum SearchRow {
        FileHeader(usize),
        Match(usize, usize),
    }
    let mut rows = Vec::with_capacity(results.files.len() + results.total_matches);
    for (fi, file) in results.files.iter().enumerate() {
        rows.push(SearchRow::FileHeader(fi));
        if !state.collapsed_search_files.contains(&file.path) {
            for mi in 0..file.matches.len() {
                rows.push(SearchRow::Match(fi, mi));
            }
        }
    }

    ui.with_theme(compact, |ui| {
        ui.list(rows.len())
            .row_height(25)
            .style(Style::column().fill().px(8).py(2))
            .row_key(|idx| match rows[idx] {
                SearchRow::FileHeader(fi) => (0u8, fi, 0usize),
                SearchRow::Match(fi, mi) => (1u8, fi, mi),
            })
            .show(|ui, idx| match rows[idx] {
                SearchRow::FileHeader(fi) => {
                    let file = &results.files[fi];
                    let collapsed = state.collapsed_search_files.contains(&file.path);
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
                }
                SearchRow::Match(fi, mi) => {
                    let file = &results.files[fi];
                    let m = &file.matches[mi];
                    let (_, resp) = ui
                        .row()
                        .w_fill()
                        .pl(18)
                        .pr(6)
                        .py(3)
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
                }
            });
    });

    if let Some(path) = toggle_file
        && !state.collapsed_search_files.remove(&path)
    {
        state.collapsed_search_files.insert(path);
    }
}

#[derive(Debug, Default)]
struct OutlineRows {
    source: Option<Arc<[OutlineItem]>>,
    any_collapsible: bool,
    filter: String,
    visible: Vec<usize>,
    dirty: bool,
}

impl OutlineRows {
    // 仅在大纲、折叠状态或筛选词变化时重建标题索引。
    fn sync(&mut self, items: &[OutlineItem], filter: &str, collapsed: &HashSet<usize>) {
        if !self.dirty && self.filter == filter {
            return;
        }
        self.dirty = false;
        filter.clone_into(&mut self.filter);
        self.visible.clear();
        let query: Vec<char> = filter.chars().flat_map(char::to_lowercase).collect();
        let mut hidden_below = None;
        for (idx, item) in items.iter().enumerate() {
            if !filter.is_empty() {
                if fuzzy_score_lowered(&query, &item.title).is_some() {
                    self.visible.push(idx);
                }
            } else if !hidden_below.is_some_and(|level| item.level > level) {
                self.visible.push(idx);
                hidden_below = collapsed.contains(&item.line).then_some(item.level);
            }
        }
    }

    // 折叠时定位到可见父标题，筛选时只高亮实际匹配的标题。
    fn active_row(&self, idx: usize) -> Option<usize> {
        match self.visible.binary_search(&idx) {
            Ok(row) => Some(row),
            Err(row) if self.filter.is_empty() => row.checked_sub(1),
            Err(_) => None,
        }
    }
}

#[derive(Debug, Default)]
struct FileRows {
    tree_version: Option<(u64, u64)>,
    tree: Vec<TreeRow>,
    filter: String,
    filter_version: u64,
    matches: Vec<usize>,
}

#[derive(Debug)]
struct TreeRow {
    parent: Option<usize>,
    child: usize,
}

struct FileEntry<'a> {
    path: &'a PathBuf,
    label: &'a str,
    depth: usize,
    child_count: Option<usize>,
}

impl FileRows {
    // 分别缓存树的展开顺序和筛选结果，避免每次绘制都遍历目录或进行模糊排序。
    fn sync(&mut self, workspace: &Workspace, filter: &str) {
        if filter.is_empty() {
            self.filter.clear();
            let version = (workspace.revision, workspace.expansion_revision);
            if self.tree_version != Some(version) {
                self.tree.clear();
                self.collect(&workspace.tree, None, &workspace.expanded_dirs);
                self.tree_version = Some(version);
            }
        } else if self.filter_version != workspace.revision || self.filter != filter {
            self.matches = fuzzy_filter_files(&workspace.flat_files, filter, 100);
            self.filter_version = workspace.revision;
            filter.clone_into(&mut self.filter);
        }
    }

    // 只记录父行和目录内下标，不复制文件名、路径或折叠的子树。
    fn collect(&mut self, nodes: &[FileTreeNode], parent: Option<usize>, expanded: &HashSet<PathBuf>) {
        for (child, node) in nodes.iter().enumerate() {
            let row = self.tree.len();
            self.tree.push(TreeRow { parent, child });
            if let FileTreeNode::Dir { path, children, .. } = node && expanded.contains(path) {
                self.collect(children, Some(row), expanded);
            }
        }
    }

    // 沿父行下标取回原树节点和缩进深度，只访问当前行的祖先。
    fn node<'a>(&self, root: &'a [FileTreeNode], row: usize) -> (&'a FileTreeNode, usize) {
        let pos = &self.tree[row];
        if let Some(parent) = pos.parent {
            let (dir, depth) = self.node(root, parent);
            let FileTreeNode::Dir { children, .. } = dir else {
                unreachable!("文件树父行必须是目录");
            };
            (&children[pos.child], depth + 1)
        } else {
            (&root[pos.child], 0)
        }
    }

    // 从当前目录快照借用可见行数据，筛选结果直接展示相对路径。
    fn entry<'a>(&self, workspace: &'a Workspace, row: usize) -> FileEntry<'a> {
        if !self.filter.is_empty() {
            let file = &workspace.flat_files[self.matches[row]];
            return FileEntry { path: &file.path, label: &file.rel_path, depth: 0, child_count: None };
        }
        let (node, depth) = self.node(&workspace.tree, row);
        match node {
            FileTreeNode::Dir { path, name, children } => FileEntry { path, label: name, depth, child_count: Some(children.len()) },
            FileTreeNode::File { path, name } => FileEntry { path, label: name, depth, child_count: None },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::FlatFile;

    // 验证嵌套目录的折叠、筛选和目录替换不会复用失效的下标。
    #[test]
    fn file_rows_follow_expansion_and_scan_revisions() {
        let mut workspace = Workspace::default();
        let path = PathBuf::from("notes/chapter/a.md");
        workspace.flat_files = vec![FlatFile { name: "a.md".into(), rel_path: "chapter/a.md".into(), path: path.clone() }].into();
        workspace.tree.push(FileTreeNode::Dir {
            name: "chapter".into(),
            path: "notes/chapter".into(),
            children: vec![FileTreeNode::File { name: "a.md".into(), path: path.clone() }],
        });
        let mut rows = FileRows::default();
        rows.sync(&workspace, "");
        assert_eq!(rows.tree.len(), 1);
        assert_eq!(rows.entry(&workspace, 0).child_count, Some(1));
        workspace.expand_all();
        rows.sync(&workspace, "");
        assert_eq!(rows.tree.len(), 2);
        assert_eq!(rows.entry(&workspace, 1).path, &path);
        assert_eq!(rows.entry(&workspace, 1).depth, 1);
        rows.sync(&workspace, "a.md");
        assert_eq!(rows.entry(&workspace, 0).label, "chapter/a.md");
        workspace.collapse_all();
        rows.sync(&workspace, "");
        assert_eq!(rows.tree.len(), 1);
        rows.sync(&workspace, "a.md");
        workspace.flat_files = Arc::default();
        workspace.tree.clear();
        workspace.revision += 1;
        rows.sync(&workspace, "a.md");
        assert!(rows.matches.is_empty());
        rows.sync(&workspace, "");
        assert!(rows.tree.is_empty());
    }

    // 验证折叠后能从视口外定位到父标题，筛选结果只高亮原目标。
    #[test]
    fn outline_scrolls_to_hidden_heading_parent_and_filtered_match() {
        struct Outline {
            state: SidebarState,
            items: Arc<[OutlineItem]>,
        }

        impl cpui::App for Outline {
            // 在离屏窗口内展示长大纲，当前光标位于末尾的子标题。
            fn ui(&mut self, ui: &mut Ui<'_>) {
                show_outline_panel(ui, &mut self.state, Locale::ZhCn, Some(&self.items), Some(100), &mut None);
            }
        }

        let mut doc = "# A\n".repeat(99);
        doc.push_str("# 父标题\n## 子标题");
        let mut app = Outline { state: SidebarState::default(), items: crate::markdown::extract_outline(&doc).into() };
        app.state.collapsed_outline_lines.insert(99);
        let mut ctx = cpui::Context::new(cpui::Theme::light());
        let mut target = cpui::Offscreen::new(240.0, 240.0, 1.0).unwrap();
        for (filter, selected) in [("", "父标题"), ("子", "子标题"), ("", "父标题")] {
            app.state.outline_filter = filter.into();
            ctx.frame(&mut target, &mut app);
            let tree = ctx.accessibility();
            assert!(tree.nodes.iter().any(|(_, node)| node.label() == Some(selected) && node.aria_current().is_some()));
            assert!(tree.nodes.iter().filter(|(_, node)| node.role() == cpui::accesskit::Role::Link).count() < 20);
        }
    }

    // 目录从折叠变为展开后，即使文件位于之前的滚动范围外也能定位。
    #[test]
    fn locate_newly_expanded_file_outside_viewport() {
        #[derive(Default)]
        struct Files {
            state: SidebarState,
            workspace: Workspace,
            commands: Vec<Command>,
        }

        impl cpui::App for Files {
            // 使用内存目录验证实际文件列表的选中、滚动和点击。
            fn ui(&mut self, ui: &mut Ui<'_>) {
                if self.workspace.root.is_none() {
                    self.workspace.poll_scan(ui.waker()).unwrap();
                    self.workspace.root = Some("notes".into());
                }
                show_files_panel(ui, &mut self.state, Locale::ZhCn, &self.workspace, Some(&"notes/f/99.md".into()), &HashSet::new(), &mut self.commands, &mut None);
            }
        }

        let mut app = Files::default();
        app.workspace.tree.push(FileTreeNode::Dir {
            name: "f".into(),
            path: "notes/f".into(),
            children: (0..100).map(|i| FileTreeNode::File { name: format!("{i}.md"), path: format!("notes/f/{i}.md").into() }).collect(),
        });
        let mut ctx = cpui::Context::new(cpui::Theme::light());
        let mut target = cpui::Offscreen::new(260.0, 240.0, 1.0).unwrap();
        ctx.frame(&mut target, &mut app);
        app.workspace.expand_all();
        app.state.scroll_to_active_file = true;
        ctx.frame(&mut target, &mut app);
        ctx.frame(&mut target, &mut app);
        let tree = ctx.accessibility();
        let (_, node) = tree.nodes.iter().find(|(_, node)| node.label() == Some("99.md")).unwrap();
        assert!(node.aria_current().is_some());
        let rect = node.bounds().unwrap();
        ctx.input.pointer = Some(((rect.x0 + rect.x1) as f32 / 2.0, (rect.y0 + rect.y1) as f32 / 2.0));
        ctx.input.pressed = true;
        ctx.input.down = true;
        ctx.frame(&mut target, &mut app);
        ctx.input.released = true;
        ctx.input.down = false;
        ctx.frame(&mut target, &mut app);
        assert_eq!(app.commands, vec![Command::OpenFile("notes/f/99.md".into())]);
    }

    /// 首次查询与停顿后的新查询不延迟，连续输入只保留最新截止时间，清空时取消等待。
    #[test]
    fn workspace_query_coalesces_only_a_typing_burst() {
        let mut state = SidebarState { search_query: "中".into(), ..SidebarState::default() };
        let start = Instant::now();
        state.note_query_input(start);
        assert!(state.search_due.is_none());
        state.search_cache_key = Some((1, state.search_query.clone(), false));
        state.search_query.push('文');
        state.note_query_input(start + Duration::from_millis(50));
        let due = state.search_due.unwrap();
        assert!(state.search_cache_key.is_none());
        state.search_query.push('稿');
        state.note_query_input(start + Duration::from_millis(80));
        assert!(state.search_due.unwrap() > due);
        state.search_query.push('件');
        state.note_query_input(start + Duration::from_secs(1));
        assert!(state.search_due.is_none());
        state.search_query.clear();
        state.note_query_input(start + Duration::from_millis(1010));
        assert!(state.last_query_input.is_none());
        assert!(state.search_due.is_none());
    }
}
