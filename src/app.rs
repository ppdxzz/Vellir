use std::collections::HashSet;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use cpui::{
    App, Appearance, FileDialog, FileDialogOutcome, Frame, IconName, Key, Rect, Shortcut, Ui,
    Window,
};

use crate::editor::{EDITOR_AREA_TAG, EditorMode, EditorView};
use crate::export::render_standalone_html;
use crate::i18n::{
    Locale, format_ln_col, format_replaced_count, format_word_stats, format_zoom_notice,
};

const WELCOME_DOC: &str = r#"---
title: 欢迎使用 Vellir
author: Vellir
tags: [rust, markdown, cpui, obsidian]
---

# 欢迎使用 Vellir

Vellir 是一款基于 **纯 Rust + CPUI** 构建的轻量级本地 Markdown 编辑器——零 WebView、无 Electron 负担、原生 CPU 渲染。

> [!TIP] 轻快、克制、本地优先
> 支持 YAML 属性卡、Obsidian Callouts、离线 LaTeX 公式与 Mermaid 图表，右上角可一键导出 HTML 或打印为 PDF。

## 立即体验

1. **Typora 式表格原位编辑**：直接点击下方任意单元格就能在表格内输入和修改中文；按 `Tab` / `Shift+Tab` 切格，尾格按 `Tab` 自动新增行；表格右上角悬浮条可一键切换对齐或增删行列。
2. **Obsidian 语法友好 + 高清异步贴图**：
   - 截屏按 `Cmd + V` 自动存到 `./assets/` 并原位渲染（Retina 高清异步解码 + 64MB LRU 内存上限，兼容 `![](path)` 与 `![[image.png|400]]`）；
   - 支持 ==荧光笔高亮== 与 [[README|双链跳转]]（按住 `Cmd + 点击` 打开目标文档）；
   - 外部文件修改自动重载，可与 Obsidian / Git / AI 工具同时打开同一目录。
3. **效率与导出快捷键**：
   - `Cmd + F` / `Cmd + Option + F`：文内查找 / 查找替换
   - `Cmd + P`：模糊快搜切换当前目录或 Vault 内的任意 `.md` 文件
   - `Cmd + Shift + E` / `Cmd + Shift + P`：导出独立 HTML / 打印并保存 PDF
   - `Cmd + B` / `Cmd + I` / `Cmd + E` / `Cmd + K`：加粗 / 斜体 / 行内代码 / 链接
   - `Cmd + 1~6` / `Cmd + 0`：快速切换 H1~H6 标题或恢复正文
   - `Cmd + /` / `Cmd + \`：切换源码模式 / 开关侧边栏

---

## 数学公式与 Mermaid 图表（纯 Rust 离线渲染）

行内公式支持自动排版：$E = mc^2$、$\alpha + \beta \le \pi$、$x_i \in \mathbb{R}$；点击公式即可原位编辑源码。

$$x = \frac{-b \pm \sqrt{b^2 - 4ac}}{2a}$$

```mermaid
flowchart LR
  A[打开 .md] --> B{Vellir 解析}
  B -->|即时预览| C(CPUI CPU 渲染)
  B -->|一键导出| D((HTML / PDF))
```

## 表格与待办示例

| 特性 | 实现方式 | 体验亮点 |
| :--- | :---: | ---: |
| 渲染引擎 | 纯 Rust + CPUI | ~5MB 单文件，零 WebView |
| 表格编辑 | 单元格原位编辑 | 点击不切源码，Tab 切格 |
| 数学与图表 | 纯 Rust 离线渲染 | 竖排分数 + 矢量 Mermaid |

- [x] 纯 Rust + CPUI 0.4 原生架构与 macOS 中文 IME 支持
- [x] Typora 式表格原位单元格编辑、零闪烁块级样式与中文排版禁则
- [x] Retina 异步高清贴图（64MB LRU）、`==高亮==`、`[[双链]]` 与外部改动重载
- [x] YAML Frontmatter、Callouts、LaTeX 公式、Mermaid 图表与 HTML/PDF 导出

### 代码块示例（支持语法高亮与右上角一键 Copy）

```rust
fn main() {
    let app = "Vellir";
    let memory_mb = 30;
    println!("Hello from {app} — pure Rust, ~{memory_mb}MB RAM, zero WebView!");
}
```
"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SidebarTab {
    Outline,
    Files,
}

#[derive(Debug, Clone)]
enum FileTreeNode {
    Dir {
        name: String,
        path: PathBuf,
        children: Vec<FileTreeNode>,
    },
    File {
        name: String,
        path: PathBuf,
    },
}

#[derive(Debug, Clone)]
struct FlatFile {
    name: String,
    rel_path: String,
    path: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NoticeKind {
    Info,
    Success,
    Warning,
    Error,
}

#[derive(Debug, Clone)]
struct StatusNotice {
    text: String,
    kind: NoticeKind,
}

#[derive(Debug, Clone)]
enum PendingAction {
    Quit,
    NewDocument,
    OpenFile(PathBuf),
    OpenFileDialog,
    OpenWikiLink(String),
    ReloadFromDisk,
}

type WatchTarget = Arc<Mutex<Option<(PathBuf, Option<SystemTime>)>>>;

pub struct VellirApp {
    editor: EditorView,
    locale: Locale,
    current_file: Option<PathBuf>,
    workspace_dir: Option<PathBuf>,
    workspace_tree: Vec<FileTreeNode>,
    workspace_flat_files: Vec<FlatFile>,
    expanded_dirs: HashSet<PathBuf>,
    show_sidebar: bool,
    sidebar_width: f32,
    sidebar_tab: SidebarTab,
    appearance: Appearance,
    status_notice: Option<StatusNotice>,
    last_edit_version: u64,

    // Unified unsaved-changes & external-conflict protection
    pending_action: Option<PendingAction>,
    open_unsaved_dialog: bool,
    open_conflict_dialog: bool,
    last_known_mtime: Option<SystemTime>,

    // External file change watcher
    watch_target: WatchTarget,
    watch_changed: Arc<AtomicBool>,
    watcher_started: bool,
    external_conflict: bool,

    // In-file Find & Replace (`Cmd+F` / `Cmd+Option+F`)
    find_open: bool,
    replace_open: bool,
    find_query: String,
    replace_query: String,
    find_case_sensitive: bool,
    find_matches: Vec<Range<usize>>,
    find_active: Option<usize>,
    find_cache_key: (u64, u64, String, bool),
    focus_find_input: bool,

    // Quick Open fuzzy switcher (`Cmd+P`)
    quick_open_trigger: bool,
    quick_open_query: String,
    quick_open_selected: usize,
}

impl Default for VellirApp {
    fn default() -> Self {
        Self::new()
    }
}

impl VellirApp {
    pub fn new() -> Self {
        let locale = Locale::detect_default();
        let editor = EditorView::new(WELCOME_DOC, locale);
        let last_edit_version = editor.buffer.version();
        Self {
            editor,
            locale,
            current_file: None,
            workspace_dir: None,
            workspace_tree: Vec::new(),
            workspace_flat_files: Vec::new(),
            expanded_dirs: HashSet::new(),
            show_sidebar: true,
            sidebar_width: 242.0,
            sidebar_tab: SidebarTab::Outline,
            appearance: Appearance::System,
            status_notice: None,
            last_edit_version,
            pending_action: None,
            open_unsaved_dialog: false,
            open_conflict_dialog: false,
            last_known_mtime: None,
            watch_target: Arc::new(Mutex::new(None)),
            watch_changed: Arc::new(AtomicBool::new(false)),
            watcher_started: false,
            external_conflict: false,
            find_open: false,
            replace_open: false,
            find_query: String::new(),
            replace_query: String::new(),
            find_case_sensitive: false,
            find_matches: Vec::new(),
            find_active: None,
            find_cache_key: (0, 0, String::new(), false),
            focus_find_input: false,
            quick_open_trigger: false,
            quick_open_query: String::new(),
            quick_open_selected: 0,
        }
    }

    /// Creates the app and immediately opens a CLI-supplied file or workspace folder.
    pub fn with_initial_path(path: Option<PathBuf>) -> Self {
        let mut app = Self::new();
        if let Some(p) = path {
            if p.is_dir() {
                app.set_workspace_dir(p);
                app.show_sidebar = true;
                app.sidebar_tab = SidebarTab::Files;
            } else if p.is_file() {
                app.open_file_path(p);
            }
        }
        app
    }

    fn ensure_file_watcher(&mut self, ui: &Ui<'_>) {
        if self.watcher_started {
            return;
        }
        self.watcher_started = true;
        let target = Arc::clone(&self.watch_target);
        let changed = Arc::clone(&self.watch_changed);
        let waker = ui.waker();
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_millis(450));
            let mut guard = match target.lock() {
                Ok(g) => g,
                Err(_) => break,
            };
            if let Some((path, last_mtime)) = guard.as_mut() {
                let current_mtime = std::fs::metadata(&*path)
                    .ok()
                    .and_then(|m| m.modified().ok());
                if current_mtime.is_some() && current_mtime != *last_mtime {
                    *last_mtime = current_mtime;
                    changed.store(true, Ordering::Release);
                    waker.wake();
                }
            }
        });
    }

    fn update_watch_target(&mut self) {
        let mtime = self
            .current_file
            .as_deref()
            .and_then(|p| std::fs::metadata(p).ok())
            .and_then(|m| m.modified().ok());
        self.last_known_mtime = mtime;
        if let Ok(mut guard) = self.watch_target.lock() {
            *guard = self.current_file.as_ref().map(|p| (p.clone(), mtime));
        }
    }

    fn sync_editor_paths(&mut self) {
        self.editor
            .set_paths(self.current_file.as_deref(), self.workspace_dir.as_deref());
    }

    fn invalidate_find_cache(&mut self) {
        self.find_cache_key = (0, 0, String::new(), false);
    }

    fn has_disk_conflict(&self, path: &Path) -> bool {
        if self.external_conflict {
            return true;
        }
        let disk_mtime = std::fs::metadata(path).ok().and_then(|m| m.modified().ok());
        // If the file existed when opened/saved (`last_known_mtime.is_some()`), both an external
        // edit (`disk_mtime != last_known_mtime`) AND an external delete/move (`disk_mtime == None`)
        // must be flagged so we never silently overwrite or recreate without asking!
        self.last_known_mtime.is_some() && disk_mtime != self.last_known_mtime
    }

    fn set_notice(&mut self, text: impl Into<String>, kind: NoticeKind) {
        self.status_notice = Some(StatusNotice {
            text: text.into(),
            kind,
        });
    }

    fn toggle_locale(&mut self) {
        self.locale = self.locale.toggle();
        self.editor.set_locale(self.locale);
        // Clear stale notice in previous language (or re-translate active conflict warning).
        if self.external_conflict {
            self.set_notice(self.locale.strings().notice_changed_on_disk, NoticeKind::Warning);
        } else {
            self.status_notice = None;
        }
        self.editor.request_focus();
    }

    fn poll_external_file_change(&mut self) {
        if !self.watch_changed.swap(false, Ordering::AcqRel) {
            return;
        }
        let Some(path) = self.current_file.clone() else {
            return;
        };
        let Ok(disk_text) = std::fs::read_to_string(&path) else {
            return;
        };
        if disk_text == self.editor.buffer.text_for_save() {
            self.update_watch_target();
            return;
        }
        let s = self.locale.strings();
        if !self.editor.buffer.is_dirty() {
            self.editor.reload_preserving_view(&disk_text);
            self.last_edit_version = self.editor.buffer.version();
            self.external_conflict = false;
            self.update_watch_target();
            self.invalidate_find_cache();
            self.refresh_find_matches(false);
            self.set_notice(s.notice_reloaded, NoticeKind::Info);
        } else {
            self.external_conflict = true;
            self.set_notice(s.notice_changed_on_disk, NoticeKind::Warning);
        }
    }

    fn document_name(&self) -> String {
        self.current_file
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.locale.strings().untitled_name.to_owned())
    }

    fn new_document_now(&mut self) {
        self.close_find_bar();
        self.editor.load_text("");
        self.last_edit_version = self.editor.buffer.version();
        self.current_file = None;
        self.external_conflict = false;
        self.sync_editor_paths();
        self.update_watch_target();
        self.invalidate_find_cache();
        self.editor.request_focus();
        self.set_notice(self.locale.strings().notice_new_doc, NoticeKind::Info);
    }

    fn reload_current_from_disk_now(&mut self) {
        let Some(path) = self.current_file.clone() else {
            return;
        };
        let s = self.locale.strings();
        match std::fs::read_to_string(&path) {
            Ok(disk_text) => {
                self.editor.reload_preserving_view(&disk_text);
                self.last_edit_version = self.editor.buffer.version();
                self.external_conflict = false;
                self.update_watch_target();
                self.invalidate_find_cache();
                self.refresh_find_matches(false);
                self.set_notice(s.notice_reloaded, NoticeKind::Success);
            }
            Err(err) => {
                self.set_notice(format!("{}{err}", s.err_reload_failed), NoticeKind::Error);
            }
        }
    }

    fn request_guarded_action(&mut self, action: PendingAction, ui: &mut Ui<'_>) {
        if self.editor.buffer.is_dirty() {
            self.pending_action = Some(action);
            self.open_unsaved_dialog = true;
        } else {
            self.execute_pending_action(action, ui);
        }
    }

    fn execute_pending_action(&mut self, action: PendingAction, ui: &mut Ui<'_>) {
        match action {
            PendingAction::Quit => {
                self.editor.buffer.mark_saved();
                ui.quit();
            }
            PendingAction::NewDocument => self.new_document_now(),
            PendingAction::OpenFile(path) => {
                self.open_file_path(path);
                self.editor.request_focus();
            }
            PendingAction::OpenFileDialog => self.trigger_open_file(ui),
            PendingAction::OpenWikiLink(target) => self.open_wikilink(&target),
            PendingAction::ReloadFromDisk => self.reload_current_from_disk_now(),
        }
    }

    fn open_file_path(&mut self, path: PathBuf) {
        let s = self.locale.strings();
        match std::fs::read_to_string(&path) {
            Ok(content) => {
                self.editor.load_text(&content);
                self.last_edit_version = self.editor.buffer.version();
                if self.workspace_dir.is_none()
                    && let Some(parent) = path.parent()
                {
                    self.set_workspace_dir(parent.to_path_buf());
                }
                self.current_file = Some(path);
                self.external_conflict = false;
                self.sync_editor_paths();
                self.update_watch_target();
                self.invalidate_find_cache();
                self.refresh_find_matches(false);
                self.set_notice(s.notice_opened, NoticeKind::Info);
            }
            Err(err) => {
                self.set_notice(format!("{}{err}", s.err_open_failed), NoticeKind::Error);
            }
        }
    }

    fn set_workspace_dir(&mut self, dir: PathBuf) {
        let mut flat = Vec::new();
        let tree = scan_markdown_tree(&dir, &dir, 0, 5, &mut flat);
        // Auto-expand top-level folders so Vault contents are immediately visible.
        self.expanded_dirs.clear();
        for node in &tree {
            if let FileTreeNode::Dir { path, .. } = node {
                self.expanded_dirs.insert(path.clone());
            }
        }
        self.workspace_tree = tree;
        self.workspace_flat_files = flat;
        self.workspace_dir = Some(dir);
        self.sync_editor_paths();
    }

    fn rescan_workspace(&mut self) {
        if let Some(dir) = self.workspace_dir.clone() {
            let mut flat = Vec::new();
            self.workspace_tree = scan_markdown_tree(&dir, &dir, 0, 5, &mut flat);
            self.workspace_flat_files = flat;
            self.set_notice(self.locale.strings().notice_refreshed_folder, NoticeKind::Info);
        }
    }

    fn save_to_path(&mut self, path: PathBuf) -> bool {
        let s = self.locale.strings();
        let content = self.editor.buffer.text_for_save();
        match atomic_write_file(&path, content.as_bytes()) {
            Ok(()) => {
                self.editor.buffer.mark_saved();
                let is_new_in_ws = self
                    .workspace_dir
                    .as_deref()
                    .is_some_and(|ws| path.starts_with(ws))
                    && !self.workspace_flat_files.iter().any(|f| f.path == path);
                self.current_file = Some(path);
                self.external_conflict = false;
                self.sync_editor_paths();
                self.update_watch_target();
                if is_new_in_ws {
                    self.rescan_workspace();
                }
                self.set_notice(s.notice_saved, NoticeKind::Success);
                true
            }
            Err(err) => {
                self.set_notice(format!("{}{err}", s.err_save_failed), NoticeKind::Error);
                false
            }
        }
    }

    fn open_wikilink(&mut self, raw_target: &str) {
        let (note_part, heading_part) = raw_target
            .split_once('#')
            .map_or((raw_target.trim(), None), |(n, h)| (n.trim(), Some(h.trim())));

        if note_part.is_empty() {
            if let Some(h) = heading_part {
                self.jump_to_heading_title(h);
            }
            return;
        }

        if let Some(found) = self.resolve_wikilink_path(note_part) {
            self.open_file_path(found);
            if let Some(h) = heading_part {
                self.jump_to_heading_title(h);
            }
        } else {
            let prefix = self.locale.strings().err_note_not_found;
            self.set_notice(format!("{prefix}{note_part}"), NoticeKind::Warning);
        }
    }

    fn jump_to_heading_title(&mut self, heading: &str) {
        let target_line = self
            .editor
            .outline()
            .iter()
            .find(|item| item.title.eq_ignore_ascii_case(heading))
            .map(|item| item.line);
        if let Some(line) = target_line {
            self.editor.jump_to_line(line);
        }
    }

    fn resolve_wikilink_path(&self, note: &str) -> Option<PathBuf> {
        let normalized = note.strip_suffix(".md").unwrap_or(note);
        let with_md = format!("{normalized}.md");

        for base in [
            self.current_file.as_deref().and_then(|p| p.parent()),
            self.workspace_dir.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            for cand in [base.join(note), base.join(&with_md)] {
                if cand.is_file() {
                    return Some(cand);
                }
            }
        }

        let target_stem = Path::new(normalized)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(normalized);
        for entry in &self.workspace_flat_files {
            if entry
                .path
                .file_stem()
                .and_then(|s| s.to_str())
                .is_some_and(|stem| stem.eq_ignore_ascii_case(target_stem))
            {
                return Some(entry.path.clone());
            }
        }
        None
    }

    fn open_find_bar(&mut self, with_replace: bool) {
        self.find_open = true;
        self.replace_open = with_replace;
        self.focus_find_input = true;
        if self.editor.buffer.has_selection() {
            let sel = self.editor.buffer.selected_text();
            if !sel.is_empty() && !sel.contains('\n') && sel.len() <= 120 {
                self.find_query = sel;
            }
        }
        self.refresh_find_matches(true);
    }

    fn close_find_bar(&mut self) {
        self.find_open = false;
        self.replace_open = false;
        self.find_matches.clear();
        self.find_active = None;
        self.invalidate_find_cache();
        self.editor.set_search_highlights(Vec::new(), None);
        self.editor.request_focus();
    }

    fn refresh_find_matches(&mut self, jump_to_nearest: bool) {
        if !self.find_open || self.find_query.is_empty() {
            self.find_matches.clear();
            self.find_active = None;
            self.invalidate_find_cache();
            self.editor.set_search_highlights(Vec::new(), None);
            return;
        }

        let key = (
            self.editor.buffer.doc_id(),
            self.editor.buffer.version(),
            self.find_query.clone(),
            self.find_case_sensitive,
        );
        if self.find_cache_key != key {
            self.find_matches = self
                .editor
                .buffer
                .find_matches(&self.find_query, self.find_case_sensitive);
            self.find_cache_key = key;

            if self.find_matches.is_empty() {
                self.find_active = None;
            } else {
                let caret = self.editor.buffer.caret();
                let idx = self
                    .find_matches
                    .iter()
                    .position(|r| r.start >= caret)
                    .unwrap_or(0);
                self.find_active = Some(idx);
                if jump_to_nearest {
                    let r = self.find_matches[idx].clone();
                    self.editor.reveal_byte_range(r);
                }
            }
            self.editor
                .set_search_highlights(self.find_matches.clone(), self.find_active);
        }
    }

    fn step_find_match(&mut self, backwards: bool) {
        self.refresh_find_matches(false);
        if self.find_matches.is_empty() {
            return;
        }
        let len = self.find_matches.len();
        let next = match self.find_active {
            Some(i) if !backwards => (i + 1) % len,
            Some(i) => (i + len - 1) % len,
            None => 0,
        };
        self.find_active = Some(next);
        let range = self.find_matches[next].clone();
        self.editor.reveal_byte_range(range);
        self.editor
            .set_search_highlights(self.find_matches.clone(), self.find_active);
    }

    fn replace_current_match(&mut self) {
        self.refresh_find_matches(false);
        let Some(idx) = self.find_active else {
            return;
        };
        let Some(range) = self.find_matches.get(idx).cloned() else {
            return;
        };
        if range.end > self.editor.buffer.len_bytes() {
            self.invalidate_find_cache();
            self.refresh_find_matches(false);
            return;
        }
        self.editor.buffer.replace_range(range, &self.replace_query);
        self.invalidate_find_cache();
        self.refresh_find_matches(true);
    }

    fn replace_all_matches(&mut self) {
        if self.find_query.is_empty() {
            return;
        }
        let count = self.editor.buffer.replace_all(
            &self.find_query,
            &self.replace_query,
            self.find_case_sensitive,
        );
        self.invalidate_find_cache();
        self.refresh_find_matches(false);
        self.set_notice(format_replaced_count(self.locale, count), NoticeKind::Success);
    }

    fn handle_global_shortcuts(&mut self, ui: &mut Ui<'_>) {
        // Font zoom shortcuts (`Cmd + =` / `Cmd + -` / `Cmd + Option + 0`)
        if ui.shortcut_pressed(Shortcut::command('='))
            || ui.shortcut_pressed(Shortcut::command('+'))
        {
            let pct = self.editor.adjust_font_scale(0.1);
            self.set_notice(format_zoom_notice(self.locale, pct), NoticeKind::Info);
        }
        if ui.shortcut_pressed(Shortcut::command('-')) {
            let pct = self.editor.adjust_font_scale(-0.1);
            self.set_notice(format_zoom_notice(self.locale, pct), NoticeKind::Info);
        }
        if ui.shortcut_pressed(Shortcut::command('0').alt()) {
            let pct = self.editor.reset_font_scale();
            self.set_notice(format_zoom_notice(self.locale, pct), NoticeKind::Info);
        }
        if ui.shortcut_pressed(Shortcut::command('p').shift()) {
            self.trigger_print_pdf();
        } else if ui.shortcut_pressed(Shortcut::command('p')) {
            self.quick_open_trigger = true;
            self.quick_open_query.clear();
            self.quick_open_selected = 0;
        }
        if ui.shortcut_pressed(Shortcut::command('e').shift()) {
            self.trigger_export_html(ui);
        }
        if ui.shortcut_pressed(Shortcut::command('f').alt()) {
            self.open_find_bar(true);
        } else if ui.shortcut_pressed(Shortcut::command('f')) {
            self.open_find_bar(false);
        }
        if self.find_open && ui.key_pressed(Key::Escape) {
            self.close_find_bar();
        }
        if ui.shortcut_pressed(Shortcut::command('/')) {
            self.editor.toggle_mode();
            self.status_notice = None;
        }
        if ui.shortcut_pressed(Shortcut::command('\\')) {
            self.show_sidebar = !self.show_sidebar;
        }
        if ui.shortcut_pressed(Shortcut::command('o')) {
            self.request_guarded_action(PendingAction::OpenFileDialog, ui);
        }
        if ui.shortcut_pressed(Shortcut::command('o').shift()) {
            self.trigger_open_folder(ui);
        }
        if ui.shortcut_pressed(Shortcut::command('s')) {
            self.pending_action = None;
            self.trigger_save(ui);
        }
        if ui.shortcut_pressed(Shortcut::command('s').shift()) {
            self.pending_action = None;
            self.trigger_save_as(ui);
        }
        if ui.shortcut_pressed(Shortcut::command('n')) {
            self.request_guarded_action(PendingAction::NewDocument, ui);
        }

        // Typora-style writing & formatting shortcuts: active ONLY when the document editor has
        // focus (never mutate document body while typing inside Find, Replace, or Quick Open!).
        if self.editor.is_focused() {
            if ui.shortcut_pressed(Shortcut::command('b')) {
                self.editor.toggle_inline_wrap("**");
            }
            if ui.shortcut_pressed(Shortcut::command('i')) {
                self.editor.toggle_inline_wrap("*");
            }
            if ui.shortcut_pressed(Shortcut::command('e')) {
                self.editor.toggle_inline_wrap("`");
            }
            if ui.shortcut_pressed(Shortcut::command('x').shift()) {
                self.editor.toggle_inline_wrap("~~");
            }
            if ui.shortcut_pressed(Shortcut::command('k')) {
                self.editor.insert_link();
            }
            for (ch, level) in [
                ('0', 0u8),
                ('1', 1),
                ('2', 2),
                ('3', 3),
                ('4', 4),
                ('5', 5),
                ('6', 6),
            ] {
                if ui.shortcut_pressed(Shortcut::command(ch)) {
                    self.editor.set_heading_level(level);
                }
            }
        }
    }

    fn trigger_open_file(&self, ui: &mut Ui<'_>) {
        let mut dialog = FileDialog::open_file()
            .title(self.locale.strings().dlg_open_file)
            .filter("Markdown", &["md", "markdown", "mdown", "txt"]);
        if let Some(dir) = &self.workspace_dir {
            dialog = dialog.directory(dir);
        }
        ui.show_file_dialog("open_file", dialog);
    }

    fn trigger_open_folder(&self, ui: &mut Ui<'_>) {
        let mut dialog = FileDialog::open_folder().title(self.locale.strings().dlg_open_folder);
        if let Some(dir) = &self.workspace_dir {
            dialog = dialog.directory(dir);
        }
        ui.show_file_dialog("open_folder", dialog);
    }

    fn trigger_save(&mut self, ui: &mut Ui<'_>) -> bool {
        if let Some(path) = self.current_file.clone() {
            if self.has_disk_conflict(&path) {
                self.external_conflict = true;
                self.open_conflict_dialog = true;
                self.set_notice(self.locale.strings().notice_changed_on_disk, NoticeKind::Warning);
                return false;
            }
            let ok = self.save_to_path(path);
            if !ok {
                self.pending_action = None;
            }
            ok
        } else {
            self.trigger_save_as(ui);
            false
        }
    }

    fn trigger_save_as(&self, ui: &mut Ui<'_>) {
        let mut dialog = FileDialog::save_file()
            .title(self.locale.strings().dlg_save_file)
            .file_name(self.document_name())
            .filter("Markdown", &["md", "markdown"]);
        if let Some(dir) = &self.workspace_dir {
            dialog = dialog.directory(dir);
        }
        ui.show_file_dialog("save_file", dialog);
    }

    fn export_base_dir(&self) -> Option<&Path> {
        self.current_file
            .as_deref()
            .and_then(|p| p.parent())
            .or(self.workspace_dir.as_deref())
    }

    fn trigger_export_html(&self, ui: &mut Ui<'_>) {
        let stem = self
            .current_file
            .as_deref()
            .and_then(|p| p.file_stem())
            .and_then(|s| s.to_str())
            .unwrap_or("Untitled");
        let mut dialog = FileDialog::save_file()
            .title(self.locale.strings().dlg_export_html)
            .file_name(format!("{stem}.html"))
            .filter("HTML", &["html", "htm"]);
        if let Some(dir) = self.export_base_dir() {
            dialog = dialog.directory(dir);
        }
        ui.show_file_dialog("export_html", dialog);
    }

    fn export_html_to_path(&mut self, path: PathBuf) {
        let s = self.locale.strings();
        let title = self.document_name();
        let md = self.editor.buffer.text();
        let html = render_standalone_html(
            &title,
            &md,
            self.current_file.as_deref(),
            self.workspace_dir.as_deref(),
            false,
        );
        match std::fs::write(&path, html) {
            Ok(()) => {
                self.set_notice(s.notice_exported_html, NoticeKind::Success);
            }
            Err(err) => {
                self.set_notice(format!("{}{err}", s.err_export_failed), NoticeKind::Error);
            }
        }
    }

    fn trigger_print_pdf(&mut self) {
        let s = self.locale.strings();
        let title = self.document_name();
        let md = self.editor.buffer.text();
        let html = render_standalone_html(
            &title,
            &md,
            self.current_file.as_deref(),
            self.workspace_dir.as_deref(),
            true,
        );
        let tmp_path = std::env::temp_dir().join("vellir-print-preview.html");
        match std::fs::write(&tmp_path, html) {
            Ok(()) => {
                let status = std::process::Command::new("open").arg(&tmp_path).spawn();
                match status {
                    Ok(_) => {
                        self.set_notice(s.notice_print_preview, NoticeKind::Success);
                    }
                    Err(err) => {
                        self.set_notice(format!("{}{err}", s.err_print_failed), NoticeKind::Error);
                    }
                }
            }
            Err(err) => {
                self.set_notice(format!("{}{err}", s.err_print_failed), NoticeKind::Error);
            }
        }
    }

    fn handle_file_dialogs_and_drops(&mut self, ui: &mut Ui<'_>) {
        if let Some(paths) = ui.file_dialog_result("open_file")
            && let Some(path) = paths.first().cloned()
        {
            self.open_file_path(path);
        }
        if let Some(paths) = ui.file_dialog_result("open_folder")
            && let Some(dir) = paths.first().cloned()
        {
            self.set_workspace_dir(dir);
            self.show_sidebar = true;
            self.sidebar_tab = SidebarTab::Files;
        }
        if let Some(outcome) = ui.file_dialog_outcome("save_file") {
            match outcome {
                FileDialogOutcome::Chosen(paths) => {
                    if let Some(path) = paths.first().cloned() {
                        if self.save_to_path(path) {
                            if let Some(action) = self.pending_action.take() {
                                self.execute_pending_action(action, ui);
                            }
                        } else {
                            self.pending_action = None;
                        }
                    } else {
                        self.pending_action = None;
                    }
                }
                FileDialogOutcome::Cancelled | FileDialogOutcome::Unavailable | _ => {
                    self.pending_action = None;
                }
            }
        }
        if let Some(paths) = ui.file_dialog_result("export_html")
            && let Some(path) = paths.first().cloned()
        {
            self.export_html_to_path(path);
        }

        if let Some(dropped) = ui.dropped_files().first().cloned() {
            if dropped.is_dir() {
                self.set_workspace_dir(dropped);
                self.show_sidebar = true;
                self.sidebar_tab = SidebarTab::Files;
            } else {
                self.request_guarded_action(PendingAction::OpenFile(dropped), ui);
            }
        }
    }

    fn cycle_appearance(&mut self, ui: &mut Ui<'_>) {
        self.appearance = match self.appearance {
            Appearance::System => Appearance::Light,
            Appearance::Light => Appearance::Dark,
            Appearance::Dark => Appearance::System,
        };
        ui.set_appearance(self.appearance);
        self.editor.request_focus();
    }

    fn show_toolbar(&mut self, ui: &mut Ui<'_>) {
        let theme = ui.theme();
        let s = self.locale.strings();
        ui.row()
            .w_fill()
            .h(42)
            .px(12)
            .gap(6)
            .items_center()
            .bg(theme.surface)
            .children(|ui| {
                let sidebar_icon = if self.show_sidebar {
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
                    self.show_sidebar = !self.show_sidebar;
                }

                if ui
                    .button(s.open_btn)
                    .icon(IconName::FolderOpen)
                    .ghost()
                    .small()
                    .tooltip(s.open_file_tip)
                    .clicked()
                {
                    self.request_guarded_action(PendingAction::OpenFileDialog, ui);
                }

                if ui
                    .button(s.folder_btn)
                    .icon(IconName::Folder)
                    .ghost()
                    .small()
                    .tooltip(s.open_folder_tip)
                    .clicked()
                {
                    self.trigger_open_folder(ui);
                }

                if ui
                    .button(s.save_btn)
                    .icon(IconName::Save)
                    .ghost()
                    .small()
                    .tooltip(s.save_tip)
                    .clicked()
                {
                    self.pending_action = None;
                    self.trigger_save(ui);
                }

                if self.external_conflict
                    && ui
                        .button(s.reload_btn)
                        .icon(IconName::Refresh)
                        .outline()
                        .small()
                        .tooltip(s.reload_tip)
                        .clicked()
                {
                    self.request_guarded_action(PendingAction::ReloadFromDisk, ui);
                }

                ui.spacer();

                let dirty_mark = if self.editor.buffer.is_dirty() {
                    " •"
                } else {
                    ""
                };
                ui.text(format_args!("{}{dirty_mark}", self.document_name()))
                    .text_sm()
                    .font_bold()
                    .truncate();

                ui.spacer();

                if ui
                    .button("")
                    .icon(IconName::Search)
                    .ghost()
                    .small()
                    .tooltip(s.find_tip)
                    .clicked()
                {
                    if self.find_open {
                        self.close_find_bar();
                    } else {
                        self.open_find_bar(false);
                    }
                }

                if ui
                    .button("")
                    .icon(IconName::Download)
                    .ghost()
                    .small()
                    .tooltip(s.export_html_tip)
                    .clicked()
                {
                    self.trigger_export_html(ui);
                }

                if ui
                    .button("")
                    .icon(IconName::Printer)
                    .ghost()
                    .small()
                    .tooltip(s.print_pdf_tip)
                    .clicked()
                {
                    self.trigger_print_pdf();
                }

                let mut mode = self.editor.mode;
                if ui
                    .segmented(&mut mode)
                    .small()
                    .aria_label(s.mode_aria)
                    .children(|group| {
                        group.item(EditorMode::LivePreview, s.mode_preview);
                        group.item(EditorMode::Source, s.mode_source);
                    })
                {
                    self.editor.set_mode(mode);
                }

                if ui
                    .button(self.locale.short_label())
                    .ghost()
                    .small()
                    .tooltip(s.lang_switch_tip)
                    .clicked()
                {
                    self.toggle_locale();
                }

                let theme_icon = match self.appearance {
                    Appearance::System => IconName::Monitor,
                    Appearance::Light => IconName::Sun,
                    Appearance::Dark => IconName::Moon,
                };
                let theme_tip = match self.appearance {
                    Appearance::System => s.theme_system,
                    Appearance::Light => s.theme_light,
                    Appearance::Dark => s.theme_dark,
                };
                if ui
                    .button("")
                    .icon(theme_icon)
                    .ghost()
                    .small()
                    .tooltip(theme_tip)
                    .clicked()
                {
                    self.cycle_appearance(ui);
                }
            });
        ui.separator();
    }

    fn show_find_bar(&mut self, ui: &mut Ui<'_>) {
        if !self.find_open {
            return;
        }
        let theme = ui.theme();
        let s = self.locale.strings();
        let mut close_now = false;
        let mut step_next = false;
        let mut step_prev = false;
        let mut do_replace = false;
        let mut do_replace_all = false;
        let shift = ui.input().shift;

        ui.column()
            .w_fill()
            .px(12)
            .py(6)
            .gap(6)
            .bg(theme.surface)
            .children(|ui| {
                ui.row().w_fill().gap(6).items_center().children(|ui| {
                    let toggle_icon = if self.replace_open {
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
                        self.replace_open = !self.replace_open;
                    }

                    let input = ui
                        .text_input(&mut self.find_query)
                        .placeholder(s.find_placeholder)
                        .small()
                        .w_fill()
                        .response();

                    if std::mem::take(&mut self.focus_find_input) {
                        ui.focus(&input);
                    }
                    if input.submitted() {
                        if shift {
                            step_prev = true;
                        } else {
                            step_next = true;
                        }
                    }
                    if ui.key_pressed_on(&input, Key::Escape) {
                        close_now = true;
                    }

                    let count_text = if self.find_query.is_empty() {
                        String::new()
                    } else if self.find_matches.is_empty() {
                        "0 / 0".to_owned()
                    } else {
                        let cur = self.find_active.map_or(1, |i| i + 1);
                        format!("{cur} / {}", self.find_matches.len())
                    };
                    if !count_text.is_empty() {
                        ui.text(count_text).text_sm().muted();
                    }

                    let case_btn = if self.find_case_sensitive {
                        ui.button("Aa").outline().small()
                    } else {
                        ui.button("Aa").ghost().small()
                    };
                    if case_btn.tooltip(s.match_case_tip).clicked() {
                        self.find_case_sensitive = !self.find_case_sensitive;
                    }

                    if ui
                        .button("")
                        .icon(IconName::ChevronUp)
                        .ghost()
                        .small()
                        .tooltip(s.prev_match_tip)
                        .clicked()
                    {
                        step_prev = true;
                    }
                    if ui
                        .button("")
                        .icon(IconName::ChevronDown)
                        .ghost()
                        .small()
                        .tooltip(s.next_match_tip)
                        .clicked()
                    {
                        step_next = true;
                    }

                    if ui
                        .button("")
                        .icon(IconName::Close)
                        .ghost()
                        .small()
                        .tooltip(s.close_tip)
                        .clicked()
                    {
                        close_now = true;
                    }
                });

                if self.replace_open {
                    ui.row().w_fill().pl(32).gap(6).items_center().children(|ui| {
                        let rep = ui
                            .text_input(&mut self.replace_query)
                            .placeholder(s.replace_placeholder)
                            .small()
                            .w_fill()
                            .response();
                        if rep.submitted() {
                            do_replace = true;
                        }
                        if ui.key_pressed_on(&rep, Key::Escape) {
                            close_now = true;
                        }
                        if ui.button(s.replace_btn).outline().small().clicked() {
                            do_replace = true;
                        }
                        if ui.button(s.replace_all_btn).outline().small().clicked() {
                            do_replace_all = true;
                        }
                    });
                }
            });
        ui.separator();

        self.refresh_find_matches(true);

        if step_next {
            self.step_find_match(false);
        }
        if step_prev {
            self.step_find_match(true);
        }
        if do_replace {
            self.replace_current_match();
        }
        if do_replace_all {
            self.replace_all_matches();
        }
        if close_now {
            self.close_find_bar();
        }
    }

    fn show_quick_open_dialog(&mut self, ui: &mut Ui<'_>) {
        if std::mem::take(&mut self.quick_open_trigger) {
            ui.open_dialog("quick_open");
        }

        let mut picked_path: Option<PathBuf> = None;
        let mut close_dialog = false;

        let s = self.locale.strings();
        ui.dialog("quick_open")
            .title(s.quick_open_title)
            .children(|ui| {
                // Capture Up/Down/Enter before text_input consumes them.
                let mut move_down = ui.take_key(Key::Down);
                let mut move_up = ui.take_key(Key::Up);
                let enter_pressed = ui.take_key(Key::Enter);

                let search = ui
                    .text_input(&mut self.quick_open_query)
                    .placeholder(s.quick_open_placeholder)
                    .autofocus()
                    .response();
                if search.changed() {
                    self.quick_open_selected = 0;
                    move_down = false;
                    move_up = false;
                }

                let matches = fuzzy_filter_files(&self.workspace_flat_files, &self.quick_open_query);
                let visible_count = matches.len().min(40);

                if visible_count > 0 {
                    if move_down {
                        self.quick_open_selected = (self.quick_open_selected + 1) % visible_count;
                    }
                    if move_up {
                        self.quick_open_selected =
                            (self.quick_open_selected + visible_count - 1) % visible_count;
                    }
                    self.quick_open_selected = self.quick_open_selected.min(visible_count - 1);
                    if enter_pressed {
                        picked_path = Some(matches[self.quick_open_selected].path.clone());
                        close_dialog = true;
                    }
                }

                ui.separator();

                let compact = ui.theme().compact();
                ui.with_theme(compact, |ui| {
                    ui.scroll().w(440).h(280).gap(2).children(|ui| {
                        if self.workspace_dir.is_none() {
                            ui.text(s.quick_open_need_folder)
                                .text_sm()
                                .muted()
                                .m(8);
                        } else if visible_count == 0 {
                            ui.text(s.quick_open_empty).text_sm().muted().m(8);
                        } else {
                            let mut cur = Some(self.quick_open_selected);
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
            self.request_guarded_action(PendingAction::OpenFile(path), ui);
        }
    }

    fn show_sidebar(&mut self, ui: &mut Ui<'_>) {
        let theme = ui.theme();
        let s = self.locale.strings();
        ui.column()
            .fill()
            .bg(theme.surface)
            .children(|ui| {
                ui.row().w_fill().px(10).py(8).children(|ui| {
                    ui.segmented(&mut self.sidebar_tab)
                        .small()
                        .w_fill()
                        .aria_label(s.sidebar_aria)
                        .children(|group| {
                            group.item(SidebarTab::Outline, s.tab_outline);
                            group.item(SidebarTab::Files, s.tab_files);
                        });
                });
                ui.separator();

                match self.sidebar_tab {
                    SidebarTab::Outline => self.show_outline_panel(ui),
                    SidebarTab::Files => self.show_files_panel(ui),
                }
            });
    }

    fn show_outline_panel(&mut self, ui: &mut Ui<'_>) {
        let s = self.locale.strings();
        let active_idx = self.editor.active_outline_index();
        let items: Vec<_> = self.editor.outline().to_vec();
        let mut selected = active_idx;
        let mut jump_line = None;

        let compact = ui.theme().compact();
        ui.with_theme(compact, |ui| {
            ui.scroll().fill().px(8).py(8).gap(1).children(|ui| {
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
                                    jump_line = Some(item.line);
                                }
                            });
                        });
                    }
                }
            });
        });

        if let Some(line) = jump_line {
            self.editor.jump_to_line(line);
        }
    }

    fn show_files_panel(&mut self, ui: &mut Ui<'_>) {
        let s = self.locale.strings();
        let mut selected_file = self.current_file.clone();
        let mut open_path: Option<PathBuf> = None;
        let mut toggle_dir: Option<PathBuf> = None;
        let mut open_folder_clicked = false;
        let mut refresh_clicked = false;
        let mut quick_open_clicked = false;

        let compact = ui.theme().compact();
        ui.with_theme(compact, |ui| {
            ui.scroll().fill().px(8).py(8).gap(1).children(|ui| {
                if let Some(dir) = &self.workspace_dir {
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
                                quick_open_clicked = true;
                            }
                            if ui
                                .button("")
                                .icon(IconName::Refresh)
                                .ghost()
                                .small()
                                .tooltip(s.refresh_folder_tip)
                                .clicked()
                            {
                                refresh_clicked = true;
                            }
                        });

                    if self.workspace_tree.is_empty() {
                        ui.text(s.no_md_files).text_sm().muted().m(8);
                    } else {
                        render_file_tree_nodes(
                            ui,
                            &self.workspace_tree,
                            0,
                            &self.expanded_dirs,
                            &mut selected_file,
                            &mut open_path,
                            &mut toggle_dir,
                        );
                    }
                } else {
                    ui.column().p(10).gap(8).children(|ui| {
                        ui.text(s.open_folder_prompt).text_sm().muted();
                        if ui.button(s.open_folder_btn).outline().small().clicked() {
                            open_folder_clicked = true;
                        }
                    });
                }
            });
        });

        if open_folder_clicked {
            self.trigger_open_folder(ui);
        }
        if refresh_clicked {
            self.rescan_workspace();
        }
        if quick_open_clicked {
            self.quick_open_trigger = true;
            self.quick_open_query.clear();
            self.quick_open_selected = 0;
        }
        if let Some(dir) = toggle_dir
            && !self.expanded_dirs.remove(&dir)
        {
            self.expanded_dirs.insert(dir);
        }
        if let Some(path) = open_path {
            self.request_guarded_action(PendingAction::OpenFile(path), ui);
        }
    }

    fn show_status_bar(&self, ui: &mut Ui<'_>) {
        let theme = ui.theme();
        let s = self.locale.strings();
        let (line, col) = self.editor.buffer.caret_line_col_display();
        let words = self.editor.buffer.word_count();
        let chars = self.editor.buffer.len_chars();
        let approx_win_w = self.editor.viewport_width()
            + if self.show_sidebar {
                self.sidebar_width
            } else {
                0.0
            };
        let show_full_path = approx_win_w >= 860.0;
        let show_word_stats = approx_win_w >= 720.0;

        ui.separator();
        ui.row()
            .w_fill()
            .h(26)
            .px(12)
            .gap(10)
            .items_center()
            .bg(theme.surface)
            .children(|ui| {
                ui.text(format_ln_col(self.locale, line, col))
                    .text_sm()
                    .muted();
                if show_word_stats {
                    ui.text(format_word_stats(self.locale, words, chars))
                        .text_sm()
                        .muted();
                }
                if let Some(notice) = &self.status_notice {
                    let color = match notice.kind {
                        NoticeKind::Info => theme.muted_foreground,
                        NoticeKind::Success => theme.success,
                        NoticeKind::Warning => theme.warning,
                        NoticeKind::Error => theme.danger,
                    };
                    ui.text(&notice.text).text_sm().text_color(color).truncate();
                }
                ui.spacer();
                if show_full_path {
                    if let Some(path) = &self.current_file {
                        ui.text(path.display()).text_sm().muted().truncate();
                    } else {
                        ui.text(s.local_draft).text_sm().muted();
                    }
                }
                ui.text(self.editor.mode.label(self.locale))
                    .text_sm()
                    .muted();
            });
    }
}

impl App for VellirApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        let dirty_prefix = if self.editor.buffer.is_dirty() {
            "• "
        } else {
            ""
        };
        ui.set_title(format_args!(
            "{dirty_prefix}{} — Vellir",
            self.document_name()
        ));

        self.ensure_file_watcher(ui);
        self.poll_external_file_change();
        self.handle_file_dialogs_and_drops(ui);
        self.handle_global_shortcuts(ui);

        let current_ver = self.editor.buffer.version();
        if current_ver != self.last_edit_version {
            self.last_edit_version = current_ver;
            if self.editor.buffer.is_dirty() {
                self.status_notice = None;
            }
            if self.find_open {
                self.refresh_find_matches(false);
            }
        }

        ui.column().fill().children(|ui| {
            self.show_toolbar(ui);

            ui.row().fill().children(|ui| {
                if self.show_sidebar {
                    let mut width = self.sidebar_width;
                    ui.resizable(&mut width)
                        .min(180)
                        .max(400)
                        .min_rest(380)
                        .first(|ui| {
                            self.show_sidebar(ui);
                        })
                        .second(|ui| {
                            ui.column().fill().children(|ui| {
                                self.show_find_bar(ui);
                                self.editor.show(ui);
                            });
                        });
                    self.sidebar_width = width;
                } else {
                    ui.column().fill().children(|ui| {
                        self.show_find_bar(ui);
                        self.editor.show(ui);
                    });
                }
            });

            self.show_status_bar(ui);
        });

        self.show_quick_open_dialog(ui);

        if let Some(target) = self.editor.take_pending_wikilink() {
            // Same-document `#Heading` jump never discards edits; cross-file WikiLink is guarded.
            if target.trim_start().starts_with('#') {
                self.open_wikilink(&target);
            } else {
                self.request_guarded_action(PendingAction::OpenWikiLink(target), ui);
            }
        }
        if let Some(notice) = self.editor.take_pending_notice() {
            self.set_notice(notice, NoticeKind::Success);
        }

        let s = self.locale.strings();

        // Unified unsaved-changes confirmation dialog (Quit / New / Open / Switch / Reload).
        if std::mem::take(&mut self.open_unsaved_dialog) {
            ui.open_dialog("unsaved_changes");
        }
        let mut unsaved_choice: Option<&'static str> = None;
        let doc_label = self.document_name();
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
                            unsaved_choice = Some("discard");
                        }
                        ui.spacer();
                        if ui.button(s.btn_cancel).ghost().small().clicked() {
                            unsaved_choice = Some("cancel");
                        }
                        if ui.button(s.btn_save).primary().small().clicked() {
                            unsaved_choice = Some("save");
                        }
                    });
                });
            });
        match unsaved_choice {
            Some("cancel") => {
                self.pending_action = None;
                ui.close_dialog("unsaved_changes");
            }
            Some("discard") => {
                ui.close_dialog("unsaved_changes");
                if let Some(action) = self.pending_action.take() {
                    self.execute_pending_action(action, ui);
                }
            }
            Some("save") => {
                ui.close_dialog("unsaved_changes");
                if self.trigger_save(ui)
                    && let Some(action) = self.pending_action.take()
                {
                    self.execute_pending_action(action, ui);
                }
            }
            _ if ui.dialog_dismissed("unsaved_changes") => {
                // Esc or backdrop click dismisses the dialog — clear pending action!
                self.pending_action = None;
            }
            _ => {}
        }

        // External file conflict protection dialog (never silently overwrite disk edits!).
        if std::mem::take(&mut self.open_conflict_dialog) {
            ui.open_dialog("external_conflict");
        }
        let mut conflict_choice: Option<&'static str> = None;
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
                            conflict_choice = Some("overwrite");
                        }
                        if ui.button(s.btn_reload_disk).outline().small().clicked() {
                            conflict_choice = Some("reload");
                        }
                        ui.spacer();
                        if ui.button(s.btn_cancel).ghost().small().clicked() {
                            conflict_choice = Some("cancel");
                        }
                        if ui.button(s.btn_save_as).primary().small().clicked() {
                            conflict_choice = Some("save_as");
                        }
                    });
                });
            });
        match conflict_choice {
            Some("cancel") => {
                self.pending_action = None;
                ui.close_dialog("external_conflict");
            }
            Some("reload") => {
                self.pending_action = None;
                ui.close_dialog("external_conflict");
                self.reload_current_from_disk_now();
            }
            Some("save_as") => {
                ui.close_dialog("external_conflict");
                self.trigger_save_as(ui);
            }
            Some("overwrite") => {
                ui.close_dialog("external_conflict");
                if let Some(path) = self.current_file.clone() {
                    if self.save_to_path(path) {
                        if let Some(action) = self.pending_action.take() {
                            self.execute_pending_action(action, ui);
                        }
                    } else {
                        self.pending_action = None;
                    }
                } else {
                    self.pending_action = None;
                }
            }
            _ if ui.dialog_dismissed("external_conflict") => {
                self.pending_action = None;
            }
            _ => {}
        }
    }

    fn paint(&mut self, tag: u32, frame: &mut Frame<'_>, rect: Rect) {
        if tag == EDITOR_AREA_TAG {
            self.editor.paint(frame, rect);
        }
    }

    fn close_requested(&mut self, _window: Window) -> bool {
        if self.editor.buffer.is_dirty() {
            self.pending_action = Some(PendingAction::Quit);
            self.open_unsaved_dialog = true;
            false
        } else {
            true
        }
    }
}

/// Atomically writes `bytes` to `path` via an exclusively created short temp file in the
/// target directory + `rename`. Resolves symlinks so saving updates the real target without
/// replacing the link; returns an explicit error on broken symlinks.
fn atomic_write_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let target = match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => std::fs::canonicalize(path).map_err(|e| {
            std::io::Error::new(
                e.kind(),
                format!("symlink target no longer exists ({e})"),
            )
        })?,
        _ => path.to_path_buf(),
    };
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    let prev_perms = std::fs::metadata(&target).ok().map(|m| m.permissions());

    // Short temp filename independent of `target` length (supports 240+ char filenames cleanly!).
    let pid = std::process::id();
    let mut allocated = None;
    for attempt in 0u32..32 {
        let cand = parent.join(format!(".vellir.{pid}.{attempt}.tmp"));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&cand)
        {
            Ok(f) => {
                allocated = Some((cand, f));
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    let Some((tmp_path, mut file)) = allocated else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "failed to allocate unique temp file",
        ));
    };

    use std::io::Write;
    if let Err(err) = file.write_all(bytes).and_then(|()| file.flush()) {
        drop(file);
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err);
    }
    drop(file);
    if let Some(perms) = prev_perms {
        let _ = std::fs::set_permissions(&tmp_path, perms);
    }
    if let Err(err) = std::fs::rename(&tmp_path, &target) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(())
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

fn scan_markdown_tree(
    root: &Path,
    dir: &Path,
    depth: usize,
    max_depth: usize,
    flat: &mut Vec<FlatFile>,
) -> Vec<FileTreeNode> {
    let Ok(read_dir) = std::fs::read_dir(dir) else {
        return Vec::new();
    };

    let mut children: Vec<PathBuf> = read_dir.filter_map(|e| e.ok().map(|e| e.path())).collect();
    children.sort_by(|a, b| {
        let a_dir = a.is_dir();
        let b_dir = b.is_dir();
        b_dir
            .cmp(&a_dir)
            .then_with(|| a.file_name().cmp(&b.file_name()))
    });

    let mut nodes = Vec::new();
    for path in children {
        let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else {
            continue;
        };
        if name.starts_with('.') || name == "target" || name == "node_modules" {
            continue;
        }
        if path.is_dir() {
            if depth < max_depth {
                let sub_nodes = scan_markdown_tree(root, &path, depth + 1, max_depth, flat);
                if !sub_nodes.is_empty() {
                    nodes.push(FileTreeNode::Dir {
                        name,
                        path,
                        children: sub_nodes,
                    });
                }
            }
        } else if is_markdown_file(&path) {
            let rel_path = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .into_owned();
            flat.push(FlatFile {
                name: name.clone(),
                rel_path,
                path: path.clone(),
            });
            nodes.push(FileTreeNode::File { name, path });
        }
    }
    nodes
}

fn fuzzy_filter_files<'a>(files: &'a [FlatFile], query: &str) -> Vec<&'a FlatFile> {
    let q = query.trim();
    if q.is_empty() {
        return files.iter().collect();
    }
    let mut scored: Vec<(i32, &FlatFile)> = files
        .iter()
        .filter_map(|f| {
            let s_name = fuzzy_score(q, &f.name).map(|s| s + 20);
            let s_rel = fuzzy_score(q, &f.rel_path);
            let best = match (s_name, s_rel) {
                (Some(a), Some(b)) => Some(a.max(b)),
                (a, b) => a.or(b),
            }?;
            Some((best, f))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.rel_path.cmp(&b.1.rel_path)));
    scored.into_iter().map(|(_, f)| f).collect()
}

/// Simple, fast subsequence fuzzy scorer (favors consecutive & word-boundary matches).
fn fuzzy_score(query: &str, candidate: &str) -> Option<i32> {
    let q_chars: Vec<char> = query.chars().flat_map(char::to_lowercase).collect();
    if q_chars.is_empty() {
        return Some(0);
    }
    let c_chars: Vec<char> = candidate.chars().flat_map(char::to_lowercase).collect();
    let mut qi = 0usize;
    let mut score = 0i32;
    let mut prev_match: Option<usize> = None;

    for (ci, &ch) in c_chars.iter().enumerate() {
        if qi < q_chars.len() && ch == q_chars[qi] {
            score += 10;
            if prev_match == Some(ci.saturating_sub(1)) && ci > 0 {
                score += 8; // consecutive match bonus
            }
            if ci == 0 || matches!(c_chars[ci - 1], '/' | '_' | '-' | ' ' | '.') {
                score += 6; // boundary bonus
            }
            prev_match = Some(ci);
            qi += 1;
        }
    }

    if qi == q_chars.len() {
        Some(score - (c_chars.len() as i32 / 4))
    } else {
        None
    }
}

fn is_markdown_file(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "md" | "markdown" | "mdown" | "mkd" | "txt"
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuzzy_score_ranks_exact_and_boundary_matches_higher() {
        let s1 = fuzzy_score("no", "NOTES.md").unwrap();
        let s2 = fuzzy_score("no", "archive/long_doc_notes.md").unwrap();
        assert!(s1 > s2);
        assert!(fuzzy_score("xyz", "NOTES.md").is_none());
    }

    #[test]
    fn atomic_write_preserves_symlinks_and_avoids_existing_tmp_files() {
        let dir = std::env::temp_dir().join(format!("vellir-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let real = dir.join("real.md");
        let link = dir.join("alias.md");
        let pre_tmp = dir.join(".real.md.vellir.tmp");
        std::fs::write(&real, "old").unwrap();
        std::fs::write(&pre_tmp, "untouched").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&real, &link).unwrap();

        #[cfg(unix)]
        {
            atomic_write_file(&link, b"updated").unwrap();
            assert!(
                std::fs::symlink_metadata(&link)
                    .unwrap()
                    .file_type()
                    .is_symlink()
            );
            assert_eq!(std::fs::read_to_string(&real).unwrap(), "updated");
            assert_eq!(std::fs::read_to_string(&pre_tmp).unwrap(), "untouched");

            // Broken symlink should fail cleanly instead of replacing link with a regular file.
            let broken = dir.join("broken.md");
            std::os::unix::fs::symlink(dir.join("missing.md"), &broken).unwrap();
            assert!(atomic_write_file(&broken, b"nope").is_err());
            assert!(
                std::fs::symlink_metadata(&broken)
                    .unwrap()
                    .file_type()
                    .is_symlink()
            );
        }

        // Long 240-char filename atomic save should succeed with short temp file name.
        let long_name = format!("{}.md", "a".repeat(235));
        let long_path = dir.join(long_name);
        atomic_write_file(&long_path, b"long ok").unwrap();
        assert_eq!(std::fs::read_to_string(&long_path).unwrap(), "long ok");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
