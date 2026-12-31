//! Top-level application state coordinator.
//!
//! Coordinates `AppConfig`, `ThemeRegistry`, `Workspace`, multi-tab `TabSession`s,
//! shared `EditorView`, and declarative `ui::*` views via the unified `Command` bus.

use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};

use cpui::{App, FileDialog, FileDialogOutcome, Frame, Key, KeyCode, Rect, Shortcut, Ui, Window};

mod autosave;
use autosave::AutoSave;

use crate::buffer::DocumentBuffer;
use crate::command::Command;
use crate::config::{AppConfig, LocalePreference, StartupBehavior, now_unix_secs, sanitize_image_folder};
use crate::desktop::{self, Target};
use crate::editor::{EDITOR_AREA_TAG, EditorView, LinkTarget};
use crate::export::{
    ExportFormat, ExportJob, ExportOptions, ExportThemeChoice, PostExportAction,
};
use crate::i18n::{format_replaced_count, format_zoom_notice};
use crate::images::percent_decode;
#[cfg(target_os = "macos")]
use crate::macos_menu::{NativeMenu, NativeMenuState};
use crate::session::{AppView, DocumentSession, TabItemView, TabManager, TabSession};
use crate::theme::{
    AppearanceMode, BuiltinTheme, CodeBlockStyle, ThemeKey, ThemeRegistry, ThemeSpec,
    formal_paper_spec,
};
use crate::ui::find_bar::{FindState, show_find_bar};
use crate::ui::overlays::{
    AllTabsState, AppearanceDialogProps, AppearanceTab, ConflictDecision, DeleteConfirmState,
    ExportCompleteDecision, ExportCompleteState, ExportDialogDecision, ExportDialogState,
    PathPromptKind, PathPromptState, QuickOpenProps, QuickOpenState, UnsavedDecision,
    UpdateDialogDecision, UpdateDialogState, UpdatePhase, any_modal_dialog_open,
    paint_code_theme_swatch, paint_theme_swatch, show_all_tabs_dialog,
    show_conflict_dialog, show_delete_confirm_dialog, show_export_complete_dialog,
    show_export_dialog, show_path_prompt_dialog, show_quick_open_dialog, show_unsaved_dialog,
    show_update_dialog,
};
use crate::ui::preferences::{
    PREFERENCES_DIALOG_ID, PreferencesProps, PreferencesState, UpdateStatus,
    show_preferences_dialog,
};
use crate::ui::shell::{
    StatusBarProps, ToolbarProps, show_status_bar, show_tab_bar, show_toolbar,
};
use crate::ui::sidebar::{SidebarProps, SidebarState, show_sidebar};
use crate::ui::welcome::{WelcomeProps, paint_update_hero, paint_welcome_hero, show_welcome};
use crate::ui::{
    CODE_THEME_SWATCH_BASE_TAG, NoticeKind, SidebarTab, StatusNotice, THEME_SWATCH_BASE_TAG,
    UPDATE_LOGO_TAG, WELCOME_LOGO_TAG,
};
use crate::update::{
    CURRENT_VERSION, GITHUB_DOWNLOAD_URL, UpdateCheckInterval, UpdateCheckJob, UpdateCheckOutcome,
    WEBSITE_DOWNLOAD_URL, DownloadEvent, DownloadJob, Package, PreparedUpdate, Restart,
};
use crate::workspace::{
    FileWatcher, Workspace, atomic_write_file, create_folder_in_dir, create_note_in_dir,
    delete_entry, duplicate_file, is_markdown_file, read_document, rename_entry,
};

const GUIDE_DOC: &str = r#"---
title: 欢迎使用 Vellir
author: Vellir
tags: [rust, markdown, cpui, obsidian]
---

# 欢迎使用 Vellir

Vellir 是一款基于 **纯 Rust + CPUI** 构建的现代极简本地 Markdown 编辑器——零 WebView、无 Electron 负担、原生 CPU 渲染。

> [!TIP] 轻快、克制、本地优先
> 支持 6 套现代极简主题（含 **Vue 翠绿** 与 **Vue Dark 深翠**）以及自定义 `.theme` 主题，点击右上角的调色板或按 `Cmd + ,` 随时切换外观、页宽、行距、专注模式与打字机模式。

## 核心亮点

1. **多标签页 + 增强侧边栏**：支持同窗多文档标签页（`Cmd+T` 新建、`Cmd+W` 关闭、`Cmd+Shift+\` 总览、双击重命名、右键菜单），侧边栏集成了可折叠大纲、文件树增删改与工作区全文搜索（`Cmd+Shift+G`）。
2. **Typora 式表格原位编辑**：直接点击下方任意单元格就能输入和修改中文；按 `Tab` / `Shift+Tab` 切格，尾格按 `Tab` 自动新增行；表头悬浮条可一键调整对齐与增删行列。
3. **Obsidian 语法友好 + 高清异步贴图**：
   - 截屏按 `Cmd + V` 自动存到 `./assets/` 并原位渲染（Retina 高清异步解码 + 64MB LRU 内存上限，兼容 `![](path)` 与 `![[image.png|400]]`）；
   - 支持 ==荧光笔高亮== 与 [[README|双链跳转]]（按住 `Cmd + 点击` 打开目标文档）；
   - 外部文件修改自动重载，可与 Obsidian / Git / AI 工具同时打开同一目录。
4. **常用快捷键**：
   - `Cmd + T` / `Cmd + W`：新建 / 关闭标签页；`Cmd + Shift + [` / `]` 切换标签页；`Cmd + Shift + \` 查看所有标签页
   - `Cmd + ,`：打开偏好设置
   - `Cmd + F` / `Cmd + Option + F`：文内查找 / 查找替换；`Cmd + Shift + G`：工作区全文搜索
   - `Cmd + P`：切换已打开、最近使用或工作区内的文稿，输入 `#` 跳转到当前文稿的标题
   - `Cmd + [` / `Cmd + ]`：在跳转位置间后退 / 前进
   - 从「格式 → 快速插入」添加表格、公式或提示块
   - `Cmd + Shift + F` / `Cmd + Shift + T`：专注模式 / 打字机模式
   - `Cmd + Shift + P` / `Cmd + Shift + E`：自研出版级 PDF / 独立 HTML 导出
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
| 主题系统 | 4 套极简 + 自定义 `.theme` | 零依赖，秒级无重排切换 |
| 数学与图表 | 纯 Rust 离线渲染 | 竖排分数 + 矢量 Mermaid |

- [x] 纯 Rust + CPUI 0.4 原生架构与 macOS 中文 IME 支持
- [x] 多标签页、标签总览、可折叠大纲、文件树管理与工作区全文搜索
- [x] 现代极简界面、Vue 翠绿主题、专属欢迎页与本地偏好持久化
- [x] 专注模式、打字机模式、页宽与行距调节、自定义主题支持
- [x] YAML Frontmatter 标签胶囊、Callouts、LaTeX 公式、Mermaid 图表与 HTML/PDF 导出

### 代码块示例（支持配套色板与右上角一键 Copy）

```rust
fn main() {
    let app = "Vellir";
    let memory_mb = 30;
    println!("Hello from {app} — pure Rust, ~{memory_mb}MB RAM, zero WebView!");
}
```
"#;

const GUIDE_DOC_EN: &str = r#"---
title: Welcome to Vellir
author: Vellir
tags: [rust, markdown, cpui, obsidian]
---

# Welcome to Vellir

Vellir is a minimalist, local-first Markdown editor built with **pure Rust + CPUI** — zero WebView, zero Electron overhead, native CPU rendering.

> [!TIP] Fast, focused, local-first
> Choose from 6 minimalist built-in themes (including **Vue** and **Vue Dark**) or add custom `.theme` files. Click the palette icon or press `Cmd + ,` to adjust appearance, column width, line spacing, Focus mode, and Typewriter mode.

## Highlights

1. **Multi-Tab & Workspace Sidebar**: Open multiple notes in tabs (`Cmd+T` new, `Cmd+W` close, `Cmd+Shift+\` overview, double-click to rename), paired with a collapsible outline, file tree management, and full-vault search (`Cmd+Shift+G`).
2. **In-Place Table Editing**: Click any cell below to edit directly with native IME support; press `Tab` / `Shift+Tab` to move between cells (pressing `Tab` in the last cell appends a row); hover the table header for alignment and row/column controls.
3. **Obsidian-Friendly & Async HD Images**:
   - Paste screenshots with `Cmd + V` or drag-and-drop images directly into the editor (saved to `./assets/`, Retina async decoding with 64 MB LRU cache, supporting both `![](path)` and `![[image.png|400]]`);
   - Supports ==highlights== and [[README|wikilinks]] (`Cmd + click` to jump);
   - Watches external disk changes automatically so you can work alongside Obsidian, Git, or AI tools.
4. **Key Shortcuts**:
   - `Cmd + T` / `Cmd + W`: New / close tab; `Cmd + Shift + [` / `]` cycle tabs; `Cmd + Shift + \` all tabs
   - `Cmd + ,`: Open Preferences
   - `Cmd + F` / `Cmd + Option + F`: Find / Find & Replace; `Cmd + Shift + G`: Search workspace
   - `Cmd + P`: Quick Open (type `#` to jump to headings in the current document)
   - `Cmd + [` / `Cmd + ]`: Navigate back / forward
   - `Cmd + Shift + F` / `Cmd + Shift + T`: Focus mode / Typewriter mode
   - `Cmd + Shift + P` / `Cmd + Shift + E`: Pure-Rust PDF / standalone HTML export
   - `Cmd + /` / `Cmd + \`: Toggle Source mode / toggle sidebar

---

## Offline LaTeX Math & Mermaid Diagrams

Inline math renders cleanly: $E = mc^2$, $\alpha + \beta \le \pi$, $x_i \in \mathbb{R}$. Click any equation to edit its source in place.

$$x = \frac{-b \pm \sqrt{b^2 - 4ac}}{2a}$$

```mermaid
flowchart LR
  A[Open .md] --> B{Vellir Engine}
  B -->|Live Preview| C(CPUI CPU Render)
  B -->|Export| D((HTML / PDF))
```

## Table & Task List Example

| Feature | Implementation | Benefit |
| :--- | :---: | ---: |
| Render Engine | Pure Rust + CPUI | ~5 MB binary, zero WebView |
| Themes | 4 built-in + `.theme` | Instant switching, zero reflow |
| Math & Diagrams | Pure Rust offline | Stacked fractions + vector Mermaid |

- [x] Pure Rust + CPUI 0.4 native desktop architecture
- [x] Multi-tab editing, collapsible outline, file tree & workspace search
- [x] Focus mode, typewriter mode, column width, line spacing & custom themes
- [x] YAML frontmatter tags, Callouts, LaTeX math, Mermaid & native PDF/HTML export

### Code Block Example

```rust
fn main() {
    let app = "Vellir";
    let memory_mb = 30;
    println!("Hello from {app} — pure Rust, ~{memory_mb}MB RAM, zero WebView!");
}
```
"#;

#[derive(Debug, Clone)]
enum PendingAction {
    Quit { discarded: Vec<(u64, u64)>, install: bool },
    CloseTabs(Vec<u64>),
    ReloadFromDisk,
    SaveConflict,
}

struct ExportSnapshot {
    title: String,
    text: ropey::Rope,
    file: Option<PathBuf>,
    workspace: Option<PathBuf>,
    options: ExportOptions,
}

/// 跳转位置只引用标签和文内坐标，改名后仍可定位，不保存路径或正文。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct JumpLocation {
    tab_id: u64,
    line: usize,
    col: usize,
    len: usize,
    doc_id: u64,
    version: u64,
}

pub struct VellirApp {
    config: AppConfig,
    themes: ThemeRegistry,
    #[cfg(target_os = "macos")]
    themes_rev: u64,
    active_spec: ThemeSpec,
    theme_rev: u64,
    #[cfg(target_os = "macos")]
    native_menu: NativeMenu,

    view: AppView,
    tabs: TabManager,
    workspace: Workspace,
    watcher: FileWatcher,
    editor: EditorView,

    sidebar: SidebarState,
    last_active_tab_id: Option<u64>,
    status_notice: Option<StatusNotice>,
    last_edit_version: u64,

    // Modals & command triggers
    pending_action: Option<PendingAction>,
    open_unsaved_dialog: bool,
    open_conflict_dialog: bool,
    preferences: PreferencesState,
    appearance_tab: AppearanceTab,
    auto_save: AutoSave,
    save_dialog_tab: Option<u64>,
    all_tabs: AllTabsState,
    path_prompt: PathPromptState,
    delete_confirm: DeleteConfirmState,

    // In-file Find & Replace (`Cmd+F` / `Cmd+Option+F`)
    find: FindState,

    // Quick Open fuzzy switcher (`Cmd+P`) & Export modals
    quick_open: QuickOpenState,
    export_dialog: ExportDialogState,
    export_complete: ExportCompleteState,
    pending_export: Option<ExportSnapshot>,
    export_job: Option<ExportJob>,
    update_dialog: UpdateDialogState,
    update_job: Option<UpdateCheckJob>,
    silent_update_checked: bool,
    back: VecDeque<JumpLocation>,
    forward: VecDeque<JumpLocation>,
    find_origin: Option<JumpLocation>,
    update_package: Option<Package>,
    download_job: Option<DownloadJob>,
    prepared_update: Option<PreparedUpdate>,
    pub restart: std::rc::Rc<std::cell::Cell<Option<Restart>>>,
}

impl VellirApp {
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn with_config_and_path(
        config: AppConfig,
        themes: ThemeRegistry,
        initial_path: Option<PathBuf>,
    ) -> Self {
        Self::with_config_and_paths(config, themes, initial_path.into_iter().collect())
    }

    pub fn with_config_and_paths(
        config: AppConfig,
        themes: ThemeRegistry,
        initial_paths: Vec<PathBuf>,
    ) -> Self {
        let initial_spec = themes.resolve_active_with_code(
            &config.light_theme,
            &config.dark_theme,
            &config.light_code_theme,
            &config.dark_code_theme,
            config.appearance,
            config.appearance == AppearanceMode::Dark,
        );
        let mut editor = EditorView::new("", config.locale);
        editor.set_theme_spec(initial_spec);
        editor.set_typography(config.typography);
        editor.set_font_scale(config.font_scale);
        editor.set_image_preferences(&config.image_folder, config.image_link_style);
        let last_edit_version = editor.buffer.version();

        let initial_export = config.export.clone();
        let mut app = Self {
            config,
            themes,
            #[cfg(target_os = "macos")]
            themes_rev: 1,
            active_spec: initial_spec,
            theme_rev: 1,
            #[cfg(target_os = "macos")]
            native_menu: NativeMenu::default(),
            view: AppView::Welcome,
            tabs: TabManager::default(),
            workspace: Workspace::default(),
            watcher: FileWatcher::default(),
            editor,
            sidebar: SidebarState::default(),
            last_active_tab_id: None,
            status_notice: None,
            last_edit_version,
            pending_action: None,
            open_unsaved_dialog: false,
            open_conflict_dialog: false,
            preferences: PreferencesState::default(),
            appearance_tab: AppearanceTab::Themes,
            auto_save: AutoSave::default(),
            save_dialog_tab: None,
            all_tabs: AllTabsState::default(),
            path_prompt: PathPromptState::default(),
            delete_confirm: DeleteConfirmState::default(),
            find: FindState::default(),
            quick_open: QuickOpenState::default(),
            export_dialog: ExportDialogState {
                trigger: false,
                settings: initial_export,
            },
            export_complete: ExportCompleteState::default(),
            pending_export: None,
            export_job: None,
            update_dialog: UpdateDialogState::default(),
            update_job: None,
            silent_update_checked: false,
            back: VecDeque::new(),
            forward: VecDeque::new(),
            find_origin: None,
            update_package: None,
            download_job: None,
            prepared_update: None,
            restart: Default::default(),
        };

        let update_failed = std::env::var_os("VELLIR_UPDATE_FAILED").is_some();
        let had_initial_paths = !initial_paths.is_empty();
        for p in initial_paths {
            #[cfg(windows)]
            if !app.allow_local_path(&p) {
                continue;
            }
            if p.is_dir() {
                app.set_workspace_dir(p);
                if !update_failed && std::env::var_os("VELLIR_UPDATE_STAGE").is_none() {
                    app.config.sidebar_visible = true;
                }
                app.sidebar.tab = SidebarTab::Files;
            } else if p.is_file() {
                app.open_file_path(p);
            }
        }
        if !had_initial_paths && app.config.startup_behavior == StartupBehavior::RestoreSession {
            app.restore_last_session();
        }
        if update_failed {
            let msg = if app.config.locale == crate::i18n::Locale::ZhCn { "更新失败，已保留原版本。请尝试手动下载。" } else { "Update failed. Your previous version is still installed. Please download manually." };
            app.set_notice(msg, NoticeKind::Error);
        }
        app
    }

    fn active_session(&self) -> Option<&DocumentSession> {
        self.tabs.active_session()
    }

    fn active_session_mut(&mut self) -> Option<&mut DocumentSession> {
        self.tabs.active_session_mut()
    }

    fn active_file_path(&self) -> Option<&PathBuf> {
        self.tabs.active_file_path()
    }

    fn active_doc_label(&self) -> String {
        self.tabs
            .active_tab()
            .map(|t| t.display_name(self.config.locale))
            .unwrap_or_else(|| self.config.locale.strings().untitled_name.to_owned())
    }

    /// 离开文稿时执行切换保存策略，再将缓冲区及编辑状态移回原标签。
    fn stash_active_tab(&mut self) {
        if self.pending_action.is_none() && self.save_dialog_tab.is_none() {
            if self.config.save_on_tab_switch {
                self.auto_save_active_if_eligible();
            } else if self.config.auto_save && self.editor.buffer.version() != self.last_edit_version {
                self.schedule_auto_save();
            }
        }
        let Some(idx) = self.tabs.take_active_for_stash() else {
            return;
        };
        self.find_origin = None;
        let (buf, mode, scroll_y) = self.editor.swap_document(
            DocumentBuffer::new(""),
            crate::editor::EditorMode::LivePreview,
            0.0,
        );
        if let Some(tab) = self.tabs.get_mut(idx) {
            // 同一帧输入后立即切换标签时，下一帧已无法通过当前文稿版本发现这次修改。
            if buf.version() != self.last_edit_version && let Some(path) = &tab.session.file_path {
                self.sidebar.note_search_change(&self.workspace, path);
            }
            tab.stashed_buffer = Some(buf);
            tab.mode = mode;
            tab.scroll_y = scroll_y;
        }
    }

    /// Mounts tab `idx` into the shared `EditorView`, restoring its undo stack,
    /// caret, scroll offset, and LivePreview/Source mode.
    fn mount_tab(&mut self, idx: usize) {
        if idx >= self.tabs.len() {
            return;
        }
        if self.tabs.active_index() == Some(idx) {
            self.view = AppView::Editor;
            self.editor.request_focus();
            return;
        }
        self.stash_active_tab();

        let (buf, mode, scroll_y) = {
            let Some(tab) = self.tabs.get_mut(idx) else {
                return;
            };
            (
                tab.stashed_buffer
                    .take()
                    .unwrap_or_else(|| DocumentBuffer::new("")),
                tab.mode,
                tab.scroll_y,
            )
        };
        self.editor.swap_document(buf, mode, scroll_y);
        self.tabs.set_active_index(Some(idx));
        self.view = AppView::Editor;
        self.last_edit_version = self.editor.buffer.version();
        self.sync_editor_paths();
        self.check_active_tab_disk_change();
        let preserve_conflict_stamp = self
            .active_session()
            .is_some_and(|s| s.external_conflict);
        if preserve_conflict_stamp {
            let file = self.active_file_path().cloned();
            let _ = self.watcher.watch(file.as_deref());
        } else {
            self.update_watch_target();
        }
        self.find.invalidate_cache();
        if self.find.open {
            self.refresh_find_matches(false);
        }
        self.editor.request_focus();
    }

    /// Checks whether the newly activated tab's file was modified on disk while inactive.
    fn check_active_tab_disk_change(&mut self) {
        let Some(path) = self.active_file_path().cloned() else {
            return;
        };
        let changed = self
            .active_session()
            .is_some_and(|s| s.has_disk_conflict(&path));
        if !changed {
            return;
        }
        self.sidebar.note_disk_change(&self.workspace, &path);
        let Ok(disk_text) = read_document(&path) else {
            if let Some(sess) = self.active_session_mut() {
                sess.external_conflict = true;
            }
            return;
        };
        if disk_text == self.editor.buffer.text_for_save() {
            if let Some(sess) = self.active_session_mut() {
                sess.accept_disk_text(&disk_text);
            }
            return;
        }
        let s = self.config.locale.strings();
        if !self.editor.buffer.is_dirty() {
            self.editor.reload_preserving_view(&disk_text);
            self.last_edit_version = self.editor.buffer.version();
            if let Some(sess) = self.active_session_mut() {
                sess.accept_disk_text(&disk_text);
            }
            self.set_notice(s.notice_reloaded, NoticeKind::Info);
        } else {
            if let Some(sess) = self.active_session_mut() {
                sess.external_conflict = true;
            }
            self.set_notice(s.notice_changed_on_disk, NoticeKind::Warning);
        }
    }

    fn sync_cpui_themes(&self, ui: &mut Ui<'_>) {
        let light_spec = self
            .themes
            .resolve_key(&self.config.light_theme, BuiltinTheme::Paper);
        let dark_spec = self
            .themes
            .resolve_key(&self.config.dark_theme, BuiltinTheme::Graphite);
        ui.set_themes(light_spec.ui, dark_spec.ui);
    }

    fn sync_theme(&mut self, ui: &Ui<'_>) {
        let system_is_dark = ui.theme().is_dark();
        let next = self.themes.resolve_active_with_code(
            &self.config.light_theme,
            &self.config.dark_theme,
            &self.config.light_code_theme,
            &self.config.dark_code_theme,
            self.config.appearance,
            system_is_dark,
        );
        if next != self.active_spec {
            self.active_spec = next;
            self.theme_rev = self.theme_rev.wrapping_add(1);
            self.editor.set_theme_spec(next);
        }
    }

    /// 先解析选中的主题，再原子写入并刷新注册表，沿用菜单的主题切换命令。
    fn import_theme_file(&mut self, src: &Path, dir: &Path) -> std::io::Result<Command> {
        use std::io::ErrorKind;

        let stem = src.file_stem().and_then(|s| s.to_str()).ok_or(ErrorKind::InvalidInput)?;
        let ext = src.extension().and_then(|s| s.to_str()).ok_or(ErrorKind::InvalidInput)?;
        let text = std::fs::read_to_string(src)?;
        let command = if ext.eq_ignore_ascii_case("theme") {
            crate::theme::parse_custom_theme(stem, &text, &self.themes).map(|entry| Command::SelectTheme(entry.key))
        } else if ext.eq_ignore_ascii_case("code-theme") {
            crate::theme::parse_custom_code_theme(stem, &text).map(|entry| Command::SelectCodeTheme(entry.key))
        } else {
            None
        }.ok_or(ErrorKind::InvalidData)?;

        let dst = dir.join(src.file_name().ok_or(ErrorKind::InvalidInput)?);
        if src != dst {
            std::fs::create_dir_all(dir)?;
            atomic_write_file(&dst, text.as_bytes())?;
        }
        self.themes.reload_custom_themes(dir);
        #[cfg(target_os = "macos")]
        {
            self.themes_rev = self.themes_rev.wrapping_add(1);
        }
        self.theme_rev = self.theme_rev.wrapping_add(1);
        match &command {
            Command::SelectTheme(key) if self.themes.find(key).is_some() => Ok(command),
            Command::SelectCodeTheme(key) if self.themes.find_code(key).is_some() => Ok(command),
            _ => Err(ErrorKind::NotFound.into()),
        }
    }

    fn sync_editor_paths(&mut self) {
        let file = self.active_file_path().cloned();
        self.editor
            .set_paths(file.as_deref(), self.workspace.root.as_deref());
    }

    fn update_watch_target(&mut self) {
        let file = self.active_file_path().cloned();
        let stamp = self.watcher.watch(file.as_deref());
        if let Some(sess) = self.active_session_mut() {
            sess.last_known_stamp = stamp;
        }
    }

    fn set_notice(&mut self, text: impl Into<String>, kind: NoticeKind) {
        self.status_notice = Some(StatusNotice {
            text: text.into(),
            kind,
        });
    }

    /// 处理已收到的磁盘变更通知，读取失败时保留内存中的正文与冲突保护。
    fn handle_external_file_change(&mut self) {
        let Some(path) = self.active_file_path().cloned() else {
            return;
        };
        self.sidebar.note_disk_change(&self.workspace, &path);
        let disk_text = match read_document(&path) {
            Ok(text) => text,
            Err(err) => {
                if let Some(session) = self.active_session_mut() {
                    session.external_conflict = true;
                }
                self.set_notice(format!("{}{err}", self.config.locale.strings().err_reload_failed), NoticeKind::Warning);
                return;
            }
        };
        let s = self.config.locale.strings();
        if disk_text == self.editor.buffer.text_for_save() {
            if let Some(session) = self.active_session_mut() {
                session.accept_disk_text(&disk_text);
            }
            if self.status_notice.as_ref().is_some_and(|notice| notice.text.starts_with(s.err_reload_failed) || notice.text == s.notice_changed_on_disk) {
                self.status_notice = None;
            }
            self.update_watch_target();
            return;
        }
        if !self.editor.buffer.is_dirty() {
            self.editor.reload_preserving_view(&disk_text);
            self.last_edit_version = self.editor.buffer.version();
            if let Some(sess) = self.active_session_mut() {
                sess.accept_disk_text(&disk_text);
            }
            self.update_watch_target();
            self.find.invalidate_cache();
            self.refresh_find_matches(false);
            self.set_notice(s.notice_reloaded, NoticeKind::Info);
        } else {
            if let Some(sess) = self.active_session_mut() {
                sess.external_conflict = true;
            }
            self.set_notice(s.notice_changed_on_disk, NoticeKind::Warning);
        }
    }

    fn new_document_now(&mut self) {
        self.stash_active_tab();
        self.close_find_bar();
        self.tabs.push_active(TabSession::new_active_untitled());
        self.editor.load_text("");
        self.last_edit_version = self.editor.buffer.version();
        self.view = AppView::Editor;
        self.sync_editor_paths();
        self.update_watch_target();
        self.find.invalidate_cache();
        self.editor.request_focus();
        self.set_notice(self.config.locale.strings().notice_new_doc, NoticeKind::Info);
    }

    fn open_welcome_now(&mut self) {
        self.stash_active_tab();
        self.close_find_bar();
        self.view = AppView::Welcome;
        self.sync_editor_paths();
        self.watcher.watch(None);
        self.status_notice = None;
    }

    fn open_guide_now(&mut self) {
        if let Some(existing) = self.tabs.index_of_guide() {
            self.mount_tab(existing);
            return;
        }
        let guide_title = self.config.locale.strings().guide_tab_title.to_owned();
        let reuse_active = self.tabs.active_is_pristine_untitled(&self.editor.buffer);

        self.close_find_bar();
        if reuse_active && let Some(tab) = self.tabs.active_tab_mut() {
            let old_id = tab.id;
            *tab = TabSession::new_active_guide(guide_title);
            self.forget_tab_positions(old_id);
            self.tabs.bump_revision();
        } else {
            self.stash_active_tab();
            self.tabs.push_active(TabSession::new_active_guide(guide_title));
        }
        let base_guide = if self.config.locale == crate::i18n::Locale::En {
            GUIDE_DOC_EN
        } else {
            GUIDE_DOC
        };
        #[cfg(windows)]
        let guide = base_guide
            .replace("Cmd + Option + F", "Ctrl + H")
            .replace("Cmd", "Ctrl")
            .replace("macOS", "Windows")
            .replace("Retina", if self.config.locale == crate::i18n::Locale::En { "HiDPI" } else { "高分屏" })
            .replace("格式 → 快速插入", "主菜单 → 插入")
            .replace("~5MB 单文件", "单文件");
        #[cfg(not(windows))]
        self.editor.load_text(base_guide);
        #[cfg(windows)]
        self.editor.load_text(&guide);
        self.last_edit_version = self.editor.buffer.version();
        self.view = AppView::Editor;
        self.sync_editor_paths();
        self.update_watch_target();
        self.find.invalidate_cache();
        self.editor.request_focus();
        self.status_notice = None;
    }

    fn open_file_path(&mut self, path: PathBuf) -> bool {
        #[cfg(windows)]
        if !self.allow_local_path(&path) {
            return false;
        }
        if let Some(existing) = self.tabs.index_by_path(&path) {
            self.mount_tab(existing);
            return true;
        }

        let s = self.config.locale.strings();
        match read_document(&path) {
            Ok(content) => {
                let reuse_active = self.tabs.active_is_pristine_untitled(&self.editor.buffer);
                if !reuse_active {
                    self.stash_active_tab();
                }
                let stamp = self.watcher.watch(Some(&path));
                if reuse_active && let Some(tab) = self.tabs.active_tab_mut() {
                    let old_id = tab.id;
                    *tab = TabSession::new_active_file(path.clone(), stamp, &content);
                    self.forget_tab_positions(old_id);
                    self.tabs.bump_revision();
                } else {
                    self.tabs.push_active(TabSession::new_active_file(path.clone(), stamp, &content));
                }

                self.editor.load_text(&content);
                self.last_edit_version = self.editor.buffer.version();
                if self.workspace.root.is_none()
                    && let Some(parent) = path.parent()
                {
                    self.set_workspace_dir(parent.to_path_buf());
                } else {
                    self.workspace.reveal_path(&path);
                }
                self.view = AppView::Editor;
                self.sync_editor_paths();
                self.find.invalidate_cache();
                self.refresh_find_matches(false);
                self.config.record_recent_file(path);
                self.sync_session_snapshot();
                self.config.save();
                self.editor.request_focus();
                self.set_notice(s.notice_opened, NoticeKind::Info);
                true
            }
            Err(err) => {
                self.set_notice(format!("{}{err}", s.err_open_failed), NoticeKind::Error);
                false
            }
        }
    }

    fn close_tab_now(&mut self, tab_id: u64) {
        let Some((was_active, next_idx, path)) = self.tabs.remove_by_id(tab_id) else {
            return;
        };
        if let Some(path) = path {
            self.sidebar.note_search_change(&self.workspace, &path);
        }
        self.forget_tab_positions(tab_id);
        if was_active {
            if let Some(next) = next_idx {
                self.mount_tab(next);
            } else {
                self.close_find_bar();
                self.editor.load_text("");
                self.last_edit_version = self.editor.buffer.version();
                self.view = AppView::Welcome;
                self.sync_editor_paths();
                self.watcher.watch(None);
                self.status_notice = None;
            }
        }
        self.sync_session_snapshot();
    }

    /// Closes a batch of tabs, prompting for any dirty tab one by one while keeping
    /// the remaining tabs queued until resolved.
    fn request_close_tabs(&mut self, mut tab_ids: Vec<u64>) {
        while let Some(&id) = tab_ids.first() {
            let Some(idx) = self.tabs.index_by_id(id) else {
                tab_ids.remove(0);
                continue;
            };
            if self.tabs.is_dirty(idx, &self.editor.buffer) {
                self.pending_action = Some(PendingAction::CloseTabs(tab_ids));
                self.mount_tab(idx);
                self.open_unsaved_dialog = true;
                return;
            }
            tab_ids.remove(0);
            self.close_tab_now(id);
        }
    }

    fn switch_tab_by_id(&mut self, tab_id: u64) {
        if let Some(idx) = self.tabs.index_by_id(tab_id) {
            self.mount_tab(idx);
        }
    }

    fn cycle_tab(&mut self, delta: isize) {
        if let Some(next) = self.tabs.next_cycle_index(delta) {
            self.mount_tab(next);
        }
    }

    /// 按启动偏好记录会话，默认启动方式无需收集路径。
    fn sync_session_snapshot(&mut self) {
        if self.config.startup_behavior != StartupBehavior::RestoreSession {
            self.config.clear_session_snapshot();
            return;
        }
        let open_files = self.tabs.iter().filter_map(|tab| tab.session.file_path.clone());
        let active_file = self.active_file_path().cloned();
        self.config
            .update_session_snapshot(self.workspace.root.clone(), open_files, active_file);
    }

    /// 恢复工作区和文稿，仅挂载活动标签，不改动最近文件记录。
    fn restore_last_session(&mut self) {
        let workspace = self.config.last_workspace.clone();
        let open_files = self.config.last_open_files.clone();
        let active_file = self.config.last_active_file.clone();

        if let Some(dir) = workspace
            && dir.is_dir()
        {
            self.set_workspace_dir(dir);
            self.sidebar.tab = SidebarTab::Files;
        }

        let mut first_restored_parent: Option<PathBuf> = None;
        for path in open_files {
            #[cfg(windows)]
            if !crate::workspace::is_local_path(&path) {
                continue;
            }
            if !path.is_file() || self.tabs.index_by_path(&path).is_some() {
                continue;
            }
            let Ok(content) = read_document(&path) else {
                continue;
            };
            let stamp = crate::workspace::read_file_stamp(&path);
            if first_restored_parent.is_none() {
                first_restored_parent = path.parent().map(Path::to_path_buf);
            }
            self.tabs.push_stashed(TabSession::new_stashed_file(path, stamp, &content));
        }

        if self.workspace.root.is_none()
            && let Some(parent) = first_restored_parent
        {
            self.set_workspace_dir(parent);
        }

        if !self.tabs.is_empty() {
            let target_idx = active_file
                .as_deref()
                .and_then(|p| self.tabs.index_by_path(p))
                .unwrap_or(self.tabs.len() - 1);
            self.mount_tab(target_idx);
            if let Some(active) = self.active_file_path().cloned() {
                self.workspace.reveal_path(&active);
            }
        }
        self.sync_session_snapshot();
        self.status_notice = None;
    }

    fn reload_current_from_disk_now(&mut self) {
        let Some(path) = self.active_file_path().cloned() else {
            return;
        };
        let s = self.config.locale.strings();
        self.sidebar.note_disk_change(&self.workspace, &path);
        match read_document(&path) {
            Ok(disk_text) => {
                self.editor.reload_preserving_view(&disk_text);
                self.last_edit_version = self.editor.buffer.version();
                if let Some(sess) = self.active_session_mut() {
                    sess.accept_disk_text(&disk_text);
                }
                self.update_watch_target();
                self.find.invalidate_cache();
                self.refresh_find_matches(false);
                self.set_notice(s.notice_reloaded, NoticeKind::Success);
            }
            Err(err) => {
                self.set_notice(format!("{}{err}", s.err_reload_failed), NoticeKind::Error);
            }
        }
    }

    fn set_workspace_dir(&mut self, dir: PathBuf) {
        #[cfg(windows)]
        if !self.allow_local_path(&dir) {
            return;
        }
        self.workspace.set_root(dir);
        self.sidebar.invalidate_search_cache();
        if let Some(active_path) = self.active_file_path().cloned() {
            self.workspace.reveal_path(&active_path);
        }
        self.sync_editor_paths();
    }

    fn save_to_path(&mut self, path: PathBuf) -> bool {
        let s = self.config.locale.strings();
        let content = self.editor.buffer.text_for_save();
        let same_bound_path = self.tabs.active_file_path() == Some(&path);
        match atomic_write_file(&path, content.as_bytes()) {
            Ok(()) => {
                if !same_bound_path
                    && let Some(old_path) = self.tabs.active_file_path()
                {
                    self.sidebar.note_search_change(&self.workspace, old_path);
                }
                self.sidebar.note_disk_change(&self.workspace, &path);
                self.editor.buffer.mark_saved();
                let stamp = self.watcher.watch(Some(&path));
                let is_new_in_ws = self.workspace.contains_and_missing(&path);
                if let Some(tab) = self.tabs.active_tab_mut() {
                    if same_bound_path {
                        tab.session.last_known_stamp = stamp;
                    } else {
                        tab.session.bind_file(path.clone(), stamp);
                    }
                    tab.session.accept_disk_text(&content);
                    tab.title_override = None;
                    tab.is_guide = false;
                    self.tabs.bump_revision();
                }
                // Deduplicate if Save As overwrote a file already open in another inactive tab.
                let dup_ids = self
                    .tabs
                    .inactive_duplicates_of(&path, &self.editor.buffer);
                for (dup_id, dup_dirty) in dup_ids {
                    if dup_dirty {
                        if let Some(i) = self.tabs.index_by_id(dup_id)
                            && let Some(t) = self.tabs.get_mut(i)
                        {
                            t.session.external_conflict = true;
                        }
                    } else {
                        self.close_tab_now(dup_id);
                    }
                }
                self.sync_editor_paths();
                if is_new_in_ws {
                    self.workspace.rescan();
                }
                self.config.record_recent_file(path);
                self.sync_session_snapshot();
                self.config.save();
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

        let current = self.active_file_path().cloned();
        if let Some(found) = self.workspace.resolve_wikilink(current.as_deref(), note_part) {
            if self.open_file_path(found)
                && let Some(h) = heading_part
            {
                self.jump_to_heading_title(h);
            }
        } else {
            let prefix = self.config.locale.strings().err_note_not_found;
            self.set_notice(format!("{prefix}{note_part}"), NoticeKind::Warning);
        }
    }

    fn open_markdown_link(&mut self, raw_url: &str) {
        let trimmed = raw_url.trim();
        if trimmed.is_empty() {
            return;
        }
        let lower_prefix = trimmed
            .get(..8)
            .unwrap_or(trimmed)
            .to_ascii_lowercase();
        if lower_prefix.starts_with("http://")
            || lower_prefix.starts_with("https://")
            || lower_prefix.starts_with("mailto:")
        {
            self.open_external(Target::Url(trimmed));
            return;
        }
        if let Some(anchor) = trimmed.strip_prefix('#') {
            self.jump_to_heading_title(&percent_decode(anchor));
            return;
        }

        let (raw_path_part, heading_part) = trimmed
            .split_once('#')
            .map_or((trimmed, None), |(p, h)| {
                let decoded = percent_decode(h.trim());
                (p, (!decoded.is_empty()).then_some(decoded))
            });
        let path_part = percent_decode(raw_path_part);
        #[cfg(windows)]
        if !self.allow_local_path(Path::new(&path_part)) {
            return;
        }
        let current = self.active_file_path().cloned();
        let resolved = current
            .as_deref()
            .and_then(|p| p.parent())
            .map(|dir| dir.join(&path_part))
            .filter(|p| p.is_file())
            .or_else(|| {
                self.workspace
                    .root
                    .as_deref()
                    .map(|ws| ws.join(&path_part))
                    .filter(|p| p.is_file())
            });

        if let Some(path) = resolved {
            if is_markdown_file(&path) {
                if self.open_file_path(path)
                    && let Some(h) = heading_part
                {
                    self.jump_to_heading_title(&h);
                }
            } else {
                self.open_external(Target::Attachment(&path));
            }
        } else {
            let prefix = self.config.locale.strings().err_note_not_found;
            self.set_notice(format!("{prefix}{path_part}"), NoticeKind::Warning);
        }
    }

    fn jump_to_heading_title(&mut self, heading: &str) {
        let needle = heading.trim();
        let needle_slug = slugify_heading(needle);
        let target_line = self
            .editor
            .outline()
            .iter()
            .find(|item| {
                item.title.eq_ignore_ascii_case(needle)
                    || (!needle_slug.is_empty() && slugify_heading(&item.title) == needle_slug)
            })
            .map(|item| item.line);
        if let Some(line) = target_line {
            self.editor.jump_to_line(line);
        }
    }

    fn update_paths_after_rename(&mut self, old_path: &Path, new_path: &Path, is_dir: bool) {
        self.tabs.apply_rename(old_path, new_path, is_dir);
        if is_dir {
            let mut next_expanded = HashSet::new();
            for d in &self.workspace.expanded_dirs {
                if let Ok(rel) = d.strip_prefix(old_path) {
                    next_expanded.insert(new_path.join(rel));
                } else {
                    next_expanded.insert(d.clone());
                }
            }
            self.workspace.expanded_dirs = next_expanded;
            self.workspace.expansion_revision = self.workspace.expansion_revision.wrapping_add(1);
            self.config.rename_recent_prefix(old_path, new_path);
            self.sync_session_snapshot();
            self.config.save();
        } else {
            self.config.remove_recent_file(old_path);
            self.config.record_recent_file(new_path.to_path_buf());
            self.sync_session_snapshot();
            self.config.save();
        }
        self.sync_editor_paths();
        self.watcher.watch(self.active_file_path().map(PathBuf::as_path));
        self.workspace.rescan();
        self.workspace.reveal_path(new_path);
        self.sidebar.invalidate_search_cache();
    }

    fn handle_path_deleted(&mut self, target: &Path) {
        let affected_ids: Vec<(u64, bool)> = self
            .tabs
            .iter()
            .enumerate()
            .filter_map(|(i, t)| {
                let p = t.session.file_path.as_deref()?;
                if p == target || p.starts_with(target) {
                    Some((t.id, self.tabs.is_dirty(i, &self.editor.buffer)))
                } else {
                    None
                }
            })
            .collect();

        for (id, dirty) in affected_ids {
            if dirty {
                if let Some(idx) = self.tabs.index_by_id(id)
                    && let Some(tab) = self.tabs.get_mut(idx)
                {
                    tab.session.reset_untitled();
                }
            } else {
                self.close_tab_now(id);
            }
        }
        self.config.remove_recent_under(target);
        self.sync_session_snapshot();
        self.config.save();
        self.sync_editor_paths();
        self.watcher.watch(self.active_file_path().map(PathBuf::as_path));
        self.workspace.rescan();
        self.sidebar.invalidate_search_cache();
    }

    fn execute_pending_action(&mut self, action: PendingAction, ui: &mut Ui<'_>, discard_active: bool) {
        match action {
            PendingAction::Quit { mut discarded, install } => {
                if discard_active && let Some(tab) = self.tabs.active_tab() {
                    discarded.push((tab.id, self.editor.buffer.version()));
                }
                if let Some(next_dirty) = self.tabs.first_dirty_index(&self.editor.buffer, &discarded) {
                    self.pending_action = Some(PendingAction::Quit { discarded, install });
                    self.mount_tab(next_dirty);
                    self.open_unsaved_dialog = true;
                } else {
                    if install {
                        let Some(staged) = self.prepared_update.take() else {
                            return;
                        };
                        let mut paths: Vec<_> = self.workspace.root.iter().chain(self.tabs.iter().filter_map(|tab| tab.session.file_path.as_ref())).cloned().collect();
                        // 再次传入活动路径会切回已打开的标签，不会重复加载文件。
                        if let Some(active) = self.active_file_path() && paths.last() != Some(active) {
                            paths.push(active.clone());
                        }
                        self.restart.set(Some(Restart { staged, paths }));
                    }
                    self.sync_session_snapshot();
                    self.config.save();
                    ui.quit();
                }
            }
            PendingAction::CloseTabs(mut ids) => {
                if let Some(first_id) = ids.first().copied() {
                    if self.tabs.active_tab().is_none_or(|tab| tab.id != first_id) {
                        self.request_close_tabs(ids);
                        return;
                    }
                    ids.remove(0);
                    self.close_tab_now(first_id);
                }
                if !ids.is_empty() {
                    self.request_close_tabs(ids);
                }
            }
            PendingAction::ReloadFromDisk => self.reload_current_from_disk_now(),
            PendingAction::SaveConflict => {}
        }
    }

    fn dispatch(&mut self, cmd: Command, ui: &mut Ui<'_>) {
        match cmd {
            Command::NewDocument => self.new_document_now(),
            Command::OpenWelcome => self.open_welcome_now(),
            Command::OpenGuide => self.open_guide_now(),
            Command::OpenFileDialog => self.trigger_open_file(ui),
            Command::OpenFolderDialog => self.trigger_open_folder(ui),
            Command::OpenFile(path) => {
                self.open_file_path(path);
            }
            Command::OpenFileAtLine {
                path,
                line_idx,
                byte_start,
                byte_len,
            } => {
                let from = self.jump_location();
                if self.open_file_path(path.clone()) {
                    // 非活动文件可能在后台被改写。只核对目标片段，不能按旧坐标选中无关内容。
                    let snapshot = self.editor.buffer.text_snapshot();
                    let query = self.sidebar.search_query.trim();
                    let selected = snapshot.get_line(line_idx).and_then(|line| line.get_byte_slice(byte_start..byte_start + byte_len));
                    let valid = selected.is_some_and(|text| {
                        if self.sidebar.search_case_sensitive {
                            text == query
                        } else {
                            text.chars().flat_map(char::to_lowercase).eq(query.chars().flat_map(char::to_lowercase))
                        }
                    });
                    if valid {
                        self.editor.jump_to_line_and_select(line_idx, byte_start, byte_len);
                    } else {
                        self.sidebar.note_disk_change(&self.workspace, &path);
                    }
                    self.record_jump(from);
                } else {
                    self.sidebar.note_disk_change(&self.workspace, &path);
                }
            }
            Command::OpenFolder(dir) => {
                self.set_workspace_dir(dir);
                self.config.sidebar_visible = true;
                self.sidebar.tab = SidebarTab::Files;
                self.sync_session_snapshot();
                self.config.save();
            }
            Command::Save => {
                if self.view == AppView::Editor {
                    self.pending_action = None;
                    self.trigger_save(ui);
                }
            }
            Command::SaveAs => {
                if self.view == AppView::Editor {
                    self.pending_action = None;
                    self.trigger_save_as(ui);
                }
            }
            Command::ReloadFromDisk => {
                if self.view == AppView::Editor {
                    if self.editor.buffer.is_dirty() {
                        self.pending_action = Some(PendingAction::ReloadFromDisk);
                        self.open_unsaved_dialog = true;
                    } else {
                        self.reload_current_from_disk_now();
                    }
                }
            }
            Command::OpenExportDialog(format) => {
                if self.view == AppView::Editor {
                    if self.export_job.is_some() || self.pending_export.is_some() {
                        self.set_notice(self.config.locale.strings().notice_exporting, NoticeKind::Info);
                        return;
                    }
                    self.export_dialog.settings = self.config.export.clone();
                    self.export_dialog.settings.format = format;
                    self.export_dialog.trigger = true;
                }
            }
            Command::RemoveRecentFile(path) => {
                self.config.remove_recent_file(&path);
                self.config.save();
            }
            Command::ClearRecentFiles => {
                self.config.clear_recent_files();
                self.config.save();
            }

            // Multi-Tab commands
            Command::SwitchTab(id) => self.switch_tab_by_id(id),
            Command::CloseTab(id) => self.request_close_tabs(vec![id]),
            Command::CloseActiveTab => {
                if let Some(tab) = self.tabs.active_tab() {
                    self.request_close_tabs(vec![tab.id]);
                }
            }
            Command::CloseOtherTabs(keep_id) => {
                let ids = self.tabs.ids_other_than(keep_id);
                self.request_close_tabs(ids);
            }
            Command::CloseTabsToRight(id) => {
                let ids = self.tabs.ids_to_right_of(id);
                self.request_close_tabs(ids);
            }
            Command::NextTab => self.cycle_tab(1),
            Command::PrevTab => self.cycle_tab(-1),
            Command::OpenAllTabs => {
                if !self.tabs.is_empty() {
                    self.all_tabs
                        .open_with_active(self.tabs.active_index().unwrap_or(0));
                }
            }
            Command::RenameTab(id) => {
                if let Some(idx) = self.tabs.index_by_id(id)
                    && let Some(tab) = self.tabs.get(idx)
                {
                    if let Some(path) = tab.session.file_path.clone() {
                        let current_name = path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        self.path_prompt
                            .open(PathPromptKind::Rename(path), current_name);
                    } else {
                        self.mount_tab(idx);
                        self.trigger_save_as(ui);
                    }
                }
            }

            // Search & Quick Open
            Command::OpenFind { replace } => {
                if self.view == AppView::Editor {
                    self.open_find_bar(replace);
                }
            }
            Command::ToggleFind => {
                if self.view == AppView::Editor {
                    if self.find.open && !self.find.replace_open {
                        self.close_find_bar();
                    } else {
                        self.open_find_bar(false);
                    }
                }
            }
            Command::CloseFind => self.close_find_bar(),
            Command::OpenQuickOpen => self.quick_open.open(),
            Command::OpenWorkspaceSearch => {
                self.config.sidebar_visible = true;
                self.sidebar.open_workspace_search();
                self.config.save();
            }

            // Workspace File Tree CRUD & Helpers
            Command::PromptNewFile(dir) => {
                self.path_prompt
                    .open(PathPromptKind::NewFile(dir), String::new());
            }
            Command::PromptNewFolder(dir) => {
                self.path_prompt
                    .open(PathPromptKind::NewFolder(dir), String::new());
            }
            Command::PromptRenamePath(path) => {
                let current_name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                self.path_prompt
                    .open(PathPromptKind::Rename(path), current_name);
            }
            Command::DuplicateFile(path) => {
                let locale = self.config.locale;
                let s = locale.strings();
                match duplicate_file(&path) {
                    Ok(new_path) => {
                        self.workspace.rescan();
                        self.workspace.reveal_path(&new_path);
                        self.sidebar.invalidate_search_cache();
                        self.open_file_path(new_path);
                        self.set_notice(s.notice_duplicated, NoticeKind::Success);
                    }
                    Err(err) => {
                        self.set_notice(err.localize(locale), NoticeKind::Error);
                    }
                }
            }
            Command::PromptDeletePath(path) => {
                self.delete_confirm.open(path);
            }
            Command::RevealInFinder(path) => {
                self.open_external(Target::Reveal(&path));
            }
            Command::CopyPath(path) => {
                let display = self
                    .workspace
                    .root
                    .as_deref()
                    .and_then(|r| path.strip_prefix(r).ok())
                    .map(|rel| rel.display().to_string())
                    .unwrap_or_else(|| path.display().to_string());
                ui.copy_text(display);
                self.set_notice(
                    self.config.locale.strings().notice_copied_path,
                    NoticeKind::Success,
                );
            }
            Command::LocateActiveFileInTree => {
                if let Some(path) = self.active_file_path().cloned() {
                    self.workspace.reveal_path(&path);
                    self.sidebar.files_filter.clear();
                    self.sidebar.scroll_to_active_file = true;
                }
            }
            Command::ExpandAllFolders => self.workspace.expand_all(),
            Command::CollapseAllFolders => self.workspace.collapse_all(),

            // Format & Paragraph
            Command::FormatWrap(marker) => {
                if self.view == AppView::Editor && (cfg!(windows) || self.editor.is_focused()) {
                    self.editor.toggle_inline_wrap(marker);
                    #[cfg(windows)]
                    self.editor.request_focus();
                }
            }
            Command::InsertLink => {
                if self.view == AppView::Editor && (cfg!(windows) || self.editor.is_focused()) {
                    self.editor.insert_link();
                    #[cfg(windows)]
                    self.editor.request_focus();
                }
            }
            Command::SetHeading(level) => {
                if self.view == AppView::Editor && (cfg!(windows) || self.editor.is_focused()) {
                    self.editor.set_heading_level(level);
                    #[cfg(windows)]
                    self.editor.request_focus();
                }
            }

            // View & Writing Flow
            Command::ToggleSidebar => {
                self.config.sidebar_visible = !self.config.sidebar_visible;
                // 分栏切换会改变正文控件的父节点，恢复切换前的输入焦点。
                if self.view == AppView::Editor && self.editor.is_focused() {
                    self.editor.request_focus();
                }
                self.config.save();
                ui.request_repaint();
            }
            Command::ToggleMode => {
                if self.view == AppView::Editor {
                    self.editor.toggle_mode();
                    self.status_notice = None;
                }
            }
            Command::ZoomIn => {
                let pct = self.editor.adjust_font_scale(0.1);
                self.config.font_scale = self.editor.font_scale();
                self.config.save();
                self.set_notice(format_zoom_notice(self.config.locale, pct), NoticeKind::Info);
            }
            Command::ZoomOut => {
                let pct = self.editor.adjust_font_scale(-0.1);
                self.config.font_scale = self.editor.font_scale();
                self.config.save();
                self.set_notice(format_zoom_notice(self.config.locale, pct), NoticeKind::Info);
            }
            Command::ZoomReset => {
                let pct = self.editor.reset_font_scale();
                self.config.font_scale = self.editor.font_scale();
                self.config.save();
                self.set_notice(format_zoom_notice(self.config.locale, pct), NoticeKind::Info);
            }
            Command::SetColumnWidth(w) => {
                self.config.typography.column_width = w;
                self.editor.set_typography(self.config.typography);
                self.config.save();
            }
            Command::SetLineSpacing(sp) => {
                self.config.typography.line_spacing = sp;
                self.editor.set_typography(self.config.typography);
                self.config.save();
            }
            Command::ToggleFocusMode => {
                self.config.typography.focus_mode = !self.config.typography.focus_mode;
                self.editor.set_typography(self.config.typography);
                self.config.save();
                let s = self.config.locale.strings();
                let msg = if self.config.typography.focus_mode {
                    s.notice_focus_on
                } else {
                    s.notice_focus_off
                };
                self.set_notice(msg, NoticeKind::Info);
            }
            Command::ToggleTypewriterMode => {
                self.config.typography.typewriter_mode = !self.config.typography.typewriter_mode;
                self.editor.set_typography(self.config.typography);
                self.config.save();
                let s = self.config.locale.strings();
                let msg = if self.config.typography.typewriter_mode {
                    s.notice_typewriter_on
                } else {
                    s.notice_typewriter_off
                };
                self.set_notice(msg, NoticeKind::Info);
            }

            // Preferences & Theme
            Command::OpenPreferences => {
                self.preferences.open(&self.config.image_folder);
            }
            Command::SetAppearance(mode) => {
                self.config.appearance = mode;
                ui.set_appearance(mode.to_cpui());
                self.config.save();
                self.sync_theme(ui);
            }
            Command::SelectTheme(key) => {
                if let Some(entry) = self.themes.find(&key) {
                    let currently_dark = self.active_spec.ui.is_dark();
                    if entry.is_dark {
                        self.config.dark_theme = key;
                        if !currently_dark {
                            self.config.appearance = AppearanceMode::Dark;
                            ui.set_appearance(AppearanceMode::Dark.to_cpui());
                        }
                    } else {
                        self.config.light_theme = key;
                        if currently_dark {
                            self.config.appearance = AppearanceMode::Light;
                            ui.set_appearance(AppearanceMode::Light.to_cpui());
                        }
                    }
                    self.config.save();
                    self.sync_cpui_themes(ui);
                    self.sync_theme(ui);
                }
            }
            Command::SelectCodeTheme(code_key) => {
                if self.active_spec.ui.is_dark() {
                    self.config.dark_code_theme = code_key;
                } else {
                    self.config.light_code_theme = code_key;
                }
                self.config.save();
                self.sync_theme(ui);
            }
            Command::SetCodeBlockStyle(style) => {
                self.config.typography.code_block_style = style;
                self.editor.set_typography(self.config.typography);
                self.config.save();
            }
            Command::ToggleCodeLineNumbers => {
                self.config.typography.code_line_numbers = !self.config.typography.code_line_numbers;
                self.editor.set_typography(self.config.typography);
                self.config.save();
            }
            Command::ToggleCodeWordWrap => {
                self.config.typography.code_word_wrap = !self.config.typography.code_word_wrap;
                self.editor.set_typography(self.config.typography);
                self.config.save();
            }
            Command::ImportThemeDialog => {
                let dialog = FileDialog::open_file()
                    .title(self.config.locale.strings().dlg_import_theme)
                    .filter("Vellir Theme", &["theme", "code-theme"]);
                ui.show_file_dialog("import_theme", dialog);
            }
            Command::OpenThemesFolder => {
                if let Some(dir) = AppConfig::themes_dir() {
                    if let Err(err) = std::fs::create_dir_all(&dir) {
                        self.set_notice(format!("{}{err}", self.config.locale.strings().err_fs_op_failed), NoticeKind::Error);
                        return;
                    }
                    crate::theme::ensure_themes_readme(&dir);
                    self.open_external(Target::Folder(&dir));
                }
            }
            Command::RefreshCustomThemes => {
                if let Some(dir) = AppConfig::themes_dir() {
                    self.themes.reload_custom_themes(&dir);
                }
                #[cfg(target_os = "macos")]
                {
                    self.themes_rev = self.themes_rev.wrapping_add(1);
                }
                self.theme_rev = self.theme_rev.wrapping_add(1);
                self.sync_cpui_themes(ui);
                self.sync_theme(ui);
                self.set_notice(
                    self.config.locale.strings().notice_themes_reloaded,
                    NoticeKind::Success,
                );
            }

            // General, Editor, Image & Export Preferences
            Command::SetLocalePreference(pref) => {
                self.apply_locale(pref, ui);
            }
            Command::SetStartupBehavior(behavior) => {
                self.config.startup_behavior = behavior;
                self.sync_session_snapshot();
                self.config.save();
            }
            Command::SetAutoSave(enabled) => {
                self.config.auto_save = enabled;
                if enabled {
                    self.schedule_auto_save();
                } else {
                    self.auto_save = AutoSave::default();
                }
                self.config.save();
            }
            Command::SetSaveOnTabSwitch(enabled) => {
                self.config.save_on_tab_switch = enabled;
                self.config.save();
            }
            Command::SetRecordRecentFiles(enabled) => {
                self.config.record_recent_files = enabled;
                self.config.save();
            }
            Command::SetImageFolder(raw) => {
                self.config.image_folder = sanitize_image_folder(&raw);
                self.preferences.sync_image_folder(&self.config.image_folder);
                self.editor.set_image_preferences(&self.config.image_folder, self.config.image_link_style);
                self.config.save();
            }
            Command::SetImageLinkStyle(style) => {
                self.config.image_link_style = style;
                self.editor
                    .set_image_preferences(&self.config.image_folder, style);
                self.config.save();
            }
            Command::SetExportSettings(settings) => {
                self.config.export = settings.clone();
                self.export_dialog.settings = settings;
                self.config.save();
            }
            Command::OpenConfigFolder => {
                if let Some(dir) = AppConfig::app_data_dir() {
                    if let Err(err) = std::fs::create_dir_all(&dir) {
                        self.set_notice(
                            format!("{}{err}", self.config.locale.strings().err_fs_op_failed),
                            NoticeKind::Error,
                        );
                        return;
                    }
                    self.open_external(Target::Folder(&dir));
                }
            }
            Command::ResetPreferences => {
                self.config.reset_preferences();
                self.auto_save = AutoSave::default();
                ui.set_locale(self.config.locale.to_cpui());
                ui.set_appearance(self.config.appearance.to_cpui());
                self.sync_cpui_themes(ui);
                self.sync_theme(ui);
                self.editor.set_locale(self.config.locale);
                self.editor.set_typography(self.config.typography);
                self.editor.set_font_scale(self.config.font_scale);
                self.editor.set_image_preferences(
                    &self.config.image_folder,
                    self.config.image_link_style,
                );
                let guide_title = self.config.locale.strings().guide_tab_title;
                self.tabs.sync_guide_titles(guide_title);
                self.export_dialog.settings = self.config.export.clone();
                self.preferences.sync_image_folder(&self.config.image_folder);
                self.theme_rev = self.theme_rev.wrapping_add(1);
                self.config.save();
                self.set_notice(
                    self.config.locale.strings().notice_preferences_reset,
                    NoticeKind::Success,
                );
            }

            // Locale & Workspace
            Command::ToggleLocale => {
                let next = LocalePreference::from_locale(self.config.locale.toggle());
                self.apply_locale(next, ui);
            }
            Command::RefreshWorkspace => {
                if self.workspace.rescan() {
                    self.sidebar.invalidate_search_cache();
                    self.set_notice(
                        self.config.locale.strings().notice_refreshing_folder,
                        NoticeKind::Info,
                    );
                }
            }
            Command::CheckForUpdates => self.start_manual_update_check(ui.waker()),
            Command::SetUpdateCheckInterval(interval) => {
                self.config.update_check = interval;
                self.config.save();
                let s = self.config.locale.strings();
                let msg = match interval {
                    UpdateCheckInterval::Off => s.notice_auto_check_off,
                    UpdateCheckInterval::Daily => s.notice_auto_check_daily,
                    UpdateCheckInterval::Weekly => s.notice_auto_check_weekly,
                };
                self.set_notice(msg, NoticeKind::Info);
            }
            Command::JumpToLine(line) => {
                if self.view == AppView::Editor {
                    let from = self.jump_location();
                    self.editor.jump_to_line(line);
                    self.editor.request_focus();
                    self.record_jump(from);
                }
            }
            Command::JumpToTab(id) => {
                let from = self.jump_location();
                self.switch_tab_by_id(id);
                self.record_jump(from);
            }
            Command::JumpToFile(path) => {
                let from = self.jump_location();
                if self.open_file_path(path) {
                    self.record_jump(from);
                }
            }
            Command::NavigateBack | Command::NavigateForward => {
                if !any_modal_dialog_open(ui) {
                    self.navigate(matches!(cmd, Command::NavigateForward));
                }
            }
            Command::InsertBlock(template) => {
                if self.view == AppView::Editor && (cfg!(windows) || self.editor.is_focused()) {
                    self.editor.insert_block(template);
                    #[cfg(windows)]
                    self.editor.request_focus();
                }
            }
        }
    }

    fn collect_global_shortcuts(&self, ui: &Ui<'_>, out: &mut Vec<Command>) {
        #[cfg(windows)]
        if ui.input().shortcuts.is_empty() && !ui.input().back && !ui.input().forward && !(self.find.open && ui.key_pressed(Key::Escape)) {
            return;
        }
        if !ui.input().preedit.is_empty() || any_modal_dialog_open(ui) {
            return;
        }
        if self.find.open && ui.key_pressed(Key::Escape) {
            out.push(Command::CloseFind);
        }

        // Windows 编辑区会认领 Tab，切换标签仍需读取完整的组合键。
        let cycle = Shortcut::new(KeyCode::Named(Key::Tab)).ctrl();
        if ui.shortcut_pressed(cycle.shift()) || (cfg!(windows) && self.editor.is_focused() && ui.input().shortcuts.contains(&cycle.shift())) {
            out.push(Command::PrevTab);
        } else if ui.shortcut_pressed(cycle) || (cfg!(windows) && self.editor.is_focused() && ui.input().shortcuts.contains(&cycle)) {
            out.push(Command::NextTab);
        }

        if ui.input().back {
            out.push(Command::NavigateBack);
        } else if ui.input().forward {
            out.push(Command::NavigateForward);
        }

        // On macOS, native `NSMenuItem` key equivalents handle all top-menu shortcuts directly
        // (preventing double-firing); only keep the Shift+= (`+`) alias here.
        #[cfg(target_os = "macos")]
        {
            if ui.shortcut_pressed(Shortcut::command('+')) {
                out.push(Command::ZoomIn);
            }
        }

        #[cfg(not(target_os = "macos"))]
        {
            if ui.shortcut_pressed(Shortcut::command(',')) {
                out.push(Command::OpenPreferences);
            }
            if ui.shortcut_pressed(Shortcut::command('='))
                || ui.shortcut_pressed(Shortcut::command('+'))
                || (cfg!(windows) && ui.shortcut_pressed(Shortcut::command('=').shift()))
            {
                out.push(Command::ZoomIn);
            }
            if ui.shortcut_pressed(Shortcut::command('-')) {
                out.push(Command::ZoomOut);
            }
            if ui.shortcut_pressed(Shortcut::command('0').alt()) {
                out.push(Command::ZoomReset);
            }
            if ui.shortcut_pressed(Shortcut::command('p').shift()) {
                out.push(Command::OpenExportDialog(ExportFormat::Pdf));
            } else if ui.shortcut_pressed(Shortcut::command('p')) {
                out.push(Command::OpenQuickOpen);
            }
            if ui.shortcut_pressed(Shortcut::command('e').shift()) {
                out.push(Command::OpenExportDialog(ExportFormat::Html));
            }
            if ui.shortcut_pressed(Shortcut::command('g').shift()) {
                out.push(Command::OpenWorkspaceSearch);
            }
            if ui.shortcut_pressed(Shortcut::command('f').shift()) {
                out.push(Command::ToggleFocusMode);
            } else if ui.shortcut_pressed(Shortcut::command('f').alt()) || (cfg!(windows) && ui.shortcut_pressed(Shortcut::command('h'))) {
                out.push(Command::OpenFind { replace: true });
            } else if ui.shortcut_pressed(Shortcut::command('f')) {
                out.push(Command::OpenFind { replace: false });
            }
            if ui.shortcut_pressed(Shortcut::command('t').shift()) {
                out.push(Command::ToggleTypewriterMode);
            } else if ui.shortcut_pressed(Shortcut::command('t')) {
                out.push(Command::NewDocument);
            }
            if ui.shortcut_pressed(Shortcut::command('w')) {
                out.push(Command::CloseActiveTab);
            }
            if ui.shortcut_pressed(Shortcut::command('[').shift()) {
                out.push(Command::PrevTab);
            }
            if ui.shortcut_pressed(Shortcut::command(']').shift()) {
                out.push(Command::NextTab);
            }
            if ui.shortcut_pressed(Shortcut::command('\\').shift()) {
                out.push(Command::OpenAllTabs);
            } else if ui.shortcut_pressed(Shortcut::command('\\')) {
                out.push(Command::ToggleSidebar);
            }
            if ui.shortcut_pressed(Shortcut::command('/')) {
                out.push(Command::ToggleMode);
            }
            if ui.shortcut_pressed(Shortcut::command('o').shift()) {
                out.push(Command::OpenFolderDialog);
            } else if ui.shortcut_pressed(Shortcut::command('o')) {
                out.push(Command::OpenFileDialog);
            }
            if ui.shortcut_pressed(Shortcut::command('s').shift()) {
                out.push(Command::SaveAs);
            } else if ui.shortcut_pressed(Shortcut::command('s')) {
                out.push(Command::Save);
            }
            if ui.shortcut_pressed(Shortcut::command('n')) {
                out.push(Command::NewDocument);
            }

            #[cfg(windows)]
            if ui.shortcut_pressed(Shortcut::command('[')) {
                out.push(Command::NavigateBack);
            } else if ui.shortcut_pressed(Shortcut::command(']')) {
                out.push(Command::NavigateForward);
            }

            // Formatting shortcuts active ONLY when the document editor has focus.
            if self.view == AppView::Editor && self.editor.is_focused() {
                if ui.shortcut_pressed(Shortcut::command('b')) {
                    out.push(Command::FormatWrap("**"));
                }
                if ui.shortcut_pressed(Shortcut::command('i')) {
                    out.push(Command::FormatWrap("*"));
                }
                if ui.shortcut_pressed(Shortcut::command('e')) {
                    out.push(Command::FormatWrap("`"));
                }
                if ui.shortcut_pressed(Shortcut::command('x').shift()) || (cfg!(windows) && ui.input().shortcuts.contains(&Shortcut::command('x').shift())) {
                    out.push(Command::FormatWrap("~~"));
                }
                if ui.shortcut_pressed(Shortcut::command('k')) {
                    out.push(Command::InsertLink);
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
                        out.push(Command::SetHeading(level));
                    }
                }
            }
        }
    }

    fn open_find_bar(&mut self, with_replace: bool) {
        if !self.find.open {
            self.find_origin = self.jump_location();
        }
        self.find.open = true;
        self.find.replace_open = with_replace;
        self.find.focus_input = true;
        if (1..=120).contains(&self.editor.buffer.selection_range().len()) {
            let sel = self.editor.buffer.selected_text();
            if !sel.contains('\n') {
                self.find.query = sel;
            }
        }
        self.refresh_find_matches(true);
    }

    fn close_find_bar(&mut self) {
        self.find_origin = None;
        self.find.close();
        self.editor.set_search_highlights(Default::default(), None);
        if self.view == AppView::Editor {
            self.editor.request_focus();
        }
    }

    fn refresh_find_matches(&mut self, jump_to_nearest: bool) {
        if !self.find.open || self.find.query.is_empty() {
            self.find.matches = Default::default();
            self.find.active = None;
            self.find.invalidate_cache();
            self.editor.set_search_highlights(Default::default(), None);
            return;
        }

        let doc_id = self.editor.buffer.doc_id();
        let version = self.editor.buffer.version();
        let (previous_id, previous_version, query, sensitive) = &self.find.cache_key;
        let same_search = *previous_id == doc_id && *query == self.find.query && *sensitive == self.find.case_sensitive;
        if !same_search || *previous_version != version {
            let buffer = &self.editor.buffer;
            let matches = if same_search && !query.contains('\n') {
                buffer.refresh_matches(query, *sensitive, *previous_version, self.find.matched_doc_bytes, &self.find.matches)
            } else {
                buffer.find_matches(&self.find.query, self.find.case_sensitive)
            };
            self.find.matches = matches.into();
            self.find.matched_doc_bytes = buffer.len_bytes();
            self.find.cache_key = (doc_id, version, self.find.query.clone(), self.find.case_sensitive);

            if self.find.matches.is_empty() {
                self.find.active = None;
            } else {
                let caret = self.editor.buffer.caret();
                let next = self.find.matches.partition_point(|r| r.start < caret);
                let idx = if next == self.find.matches.len() { 0 } else { next };
                self.find.active = Some(idx);
                if jump_to_nearest {
                    let r = self.find.matches[idx].clone();
                    self.editor.reveal_byte_range(r);
                    if let Some(from) = self.find_origin.take() {
                        self.record_jump(Some(from));
                    }
                }
            }
            self.editor
                .set_search_highlights(self.find.matches.clone(), self.find.active);
        }
    }

    fn step_find_match(&mut self, backwards: bool) {
        self.refresh_find_matches(false);
        if self.find.matches.is_empty() {
            return;
        }
        let len = self.find.matches.len();
        let next = match self.find.active {
            Some(i) if !backwards => (i + 1) % len,
            Some(i) => (i + len - 1) % len,
            None => 0,
        };
        let from = self.jump_location();
        self.find.active = Some(next);
        let range = self.find.matches[next].clone();
        self.editor.reveal_byte_range(range);
        self.record_jump(from);
        self.editor
            .set_search_highlights(self.find.matches.clone(), self.find.active);
    }

    fn replace_current_match(&mut self) {
        self.refresh_find_matches(false);
        let Some(idx) = self.find.active else {
            return;
        };
        let Some(range) = self.find.matches.get(idx).cloned() else {
            return;
        };
        if range.end > self.editor.buffer.len_bytes() {
            self.find.invalidate_cache();
            self.refresh_find_matches(false);
            return;
        }
        self.editor
            .buffer
            .replace_range(range, &self.find.replace_query);
        self.refresh_find_matches(true);
    }

    fn replace_all_matches(&mut self) {
        if self.find.query.is_empty() {
            return;
        }
        self.refresh_find_matches(false);
        let count = self.editor.buffer.replace_all(&self.find.matches, &self.find.replace_query);
        self.refresh_find_matches(false);
        self.set_notice(
            format_replaced_count(self.config.locale, count),
            NoticeKind::Success,
        );
    }

    fn trigger_open_file(&self, ui: &mut Ui<'_>) {
        let mut dialog = FileDialog::open_file()
            .title(self.config.locale.strings().dlg_open_file)
            .filter("Markdown", &["md", "markdown", "mdown", "txt"]);
        if let Some(dir) = &self.workspace.root {
            dialog = dialog.directory(dir);
        }
        ui.show_file_dialog("open_file", dialog);
    }

    fn trigger_open_folder(&self, ui: &mut Ui<'_>) {
        let mut dialog =
            FileDialog::open_folder().title(self.config.locale.strings().dlg_open_folder);
        if let Some(dir) = &self.workspace.root {
            dialog = dialog.directory(dir);
        }
        ui.show_file_dialog("open_folder", dialog);
    }

    fn trigger_save(&mut self, ui: &mut Ui<'_>) -> bool {
        if let Some(path) = self.active_file_path().cloned() {
            let has_conflict = self
                .active_session()
                .is_some_and(|s| s.has_disk_conflict(&path));
            if has_conflict {
                if let Some(sess) = self.active_session_mut() {
                    sess.external_conflict = true;
                }
                self.pending_action.get_or_insert(PendingAction::SaveConflict);
                self.open_conflict_dialog = true;
                self.set_notice(
                    self.config.locale.strings().notice_changed_on_disk,
                    NoticeKind::Warning,
                );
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

    fn trigger_save_as(&mut self, ui: &mut Ui<'_>) {
        self.save_dialog_tab = self.tabs.active_tab().map(|t| t.id);
        let name = self.active_doc_label();
        #[cfg(windows)]
        let name = if self.active_file_path().is_none() && Path::new(&name).extension().is_none() { format!("{name}.md") } else { name };
        let mut dialog = FileDialog::save_file()
            .title(self.config.locale.strings().dlg_save_file)
            .file_name(name)
            .filter("Markdown", &["md", "markdown"]);
        if let Some(dir) = &self.workspace.root {
            dialog = dialog.directory(dir);
        }
        ui.show_file_dialog("save_file", dialog);
    }

    fn export_base_dir(&self) -> Option<&Path> {
        self.active_file_path()
            .and_then(|p| p.parent())
            .or(self.workspace.root.as_deref())
    }

    fn resolve_export_options(&self, active_is_dark: bool) -> ExportOptions {
        let cfg = &self.export_dialog.settings;
        let (theme_spec, theme_is_dark, code_block_style, code_line_numbers) = match cfg.theme_choice
        {
            ExportThemeChoice::PaperLight => (
                formal_paper_spec(),
                false,
                CodeBlockStyle::Minimal,
                false,
            ),
            ExportThemeChoice::FollowCurrent => (
                self.active_spec,
                active_is_dark,
                self.config.typography.code_block_style,
                self.config.typography.code_line_numbers,
            ),
        };
        ExportOptions {
            format: cfg.format,
            theme_spec,
            theme_is_dark,
            code_block_style,
            code_line_numbers,
            paper: cfg.paper,
            margins: cfg.margins,
            include_toc: cfg.include_toc,
            include_frontmatter: cfg.include_frontmatter,
            include_header_footer: cfg.include_header_footer,
            include_bookmarks: cfg.include_bookmarks,
            post_action: cfg.post_action,
            line_spacing_mult: self.config.typography.line_spacing.multiplier(),
            locale: self.config.locale,
        }
    }

    fn trigger_export_dialog(&self, ui: &mut Ui<'_>, format: ExportFormat) {
        let stem = self
            .active_file_path()
            .and_then(|p| p.file_stem())
            .and_then(|s| s.to_str())
            .unwrap_or("Untitled");
        let s = self.config.locale.strings();
        let (title, ext, filter_label, exts): (&str, &str, &str, &[&str]) = match format {
            ExportFormat::Pdf => (s.dlg_export_pdf, "pdf", "PDF", &["pdf"]),
            ExportFormat::Html => (s.dlg_export_html, "html", "HTML", &["html", "htm"]),
        };
        let mut dialog = FileDialog::save_file()
            .title(title)
            .file_name(format!("{stem}.{ext}"))
            .filter(filter_label, exts);
        if let Some(dir) = self.export_base_dir() {
            dialog = dialog.directory(dir);
        }
        ui.show_file_dialog("export_file", dialog);
    }

    fn handle_file_dialogs_and_drops(&mut self, ui: &mut Ui<'_>, out: &mut Vec<Command>) {
        let open = ui.file_dialog_outcome("open_file");
        let folder = ui.file_dialog_outcome("open_folder");
        let save = ui.file_dialog_outcome("save_file");
        let export = ui.file_dialog_outcome("export_file");
        let import_theme = ui.file_dialog_outcome("import_theme");
        if [open, folder, save, export, import_theme].contains(&Some(FileDialogOutcome::Unavailable)) {
            let message = if self.config.locale == crate::i18n::Locale::ZhCn { "无法打开系统文件对话框" } else { "The system file dialog is unavailable" };
            self.set_notice(message.to_owned(), NoticeKind::Error);
        }
        let import_theme_path = match import_theme {
            Some(FileDialogOutcome::Chosen(paths)) => paths.first().cloned(),
            _ => None,
        };
        if let Some(FileDialogOutcome::Chosen(paths)) = open {
            out.extend(paths.iter().cloned().map(Command::OpenFile));
        }
        if let Some(FileDialogOutcome::Chosen(paths)) = folder
            && let Some(dir) = paths.first().cloned()
        {
            out.push(Command::OpenFolder(dir));
        }
        // 保存确认可能再次打开系统对话框，先取出同帧导出的目标路径。
        let export_path = export.map(|outcome| match outcome {
            FileDialogOutcome::Chosen(paths) => paths.first().cloned(),
            _ => None,
        });
        let save_paths = save.map(|outcome| match outcome {
            FileDialogOutcome::Chosen(paths) => Some(paths.to_vec()),
            _ => None,
        });
        if let Some(path) = import_theme_path {
            #[cfg(windows)]
            if !self.allow_local_path(&path) {
                return;
            }
            let s = self.config.locale.strings();
            let result = AppConfig::themes_dir().ok_or(std::io::ErrorKind::NotFound.into()).and_then(|dir| self.import_theme_file(&path, &dir));
            match result {
                Ok(command) => {
                    if matches!(command, Command::SelectCodeTheme(_)) {
                        self.sync_cpui_themes(ui);
                    }
                    self.dispatch(command, ui);
                    let name = path.file_stem().expect("导入时已解析主题文件名").to_string_lossy();
                    self.set_notice(format!("{}{name}", s.notice_theme_imported), NoticeKind::Success);
                }
                Err(err) => self.set_notice(format!("{}{err}", s.err_fs_op_failed), NoticeKind::Error),
            }
        }
        if let Some(outcome) = save_paths {
            let target = self.save_dialog_tab.take();
            match outcome {
                Some(paths) if target.is_some() && target == self.tabs.active_tab().map(|t| t.id) => {
                    if let Some(path) = paths.first().cloned() {
                        if self.save_to_path(path) {
                            if let Some(action) = self.pending_action.take() {
                                self.execute_pending_action(action, ui, false);
                            }
                        } else {
                            self.pending_action = None;
                        }
                    } else {
                        self.pending_action = None;
                    }
                }
                _ => {
                    self.pending_action = None;
                }
            }
        }
        if let Some(chosen) = export_path
            && let Some(snapshot) = self.pending_export.take()
            && let Some(mut path) = chosen
        {
            #[cfg(windows)]
            if !self.allow_local_path(&path) {
                return;
            }
            let ext = snapshot.options.format.extension();
            if path.extension().is_none() {
                path.set_extension(ext);
            }
            self.start_export(snapshot, path, ui.waker());
        }

        for dropped in ui.dropped_files().iter().cloned() {
            #[cfg(windows)]
            if !self.allow_local_path(&dropped) {
                continue;
            }
            if dropped.is_dir() {
                out.push(Command::OpenFolder(dropped));
            } else if self.view == AppView::Editor && is_supported_dropped_image(&dropped) {
                self.editor.insert_dropped_image(&dropped);
            } else {
                out.push(Command::OpenFile(dropped));
            }
        }
    }

    /// 在打开保存对话框时固定文本、路径与导出参数，切换标签后也导出原文稿。
    fn start_export(&mut self, snapshot: ExportSnapshot, path: PathBuf, waker: cpui::Waker) {
        let s = self.config.locale.strings();
        match ExportJob::start(
            snapshot.title,
            snapshot.text,
            snapshot.file,
            snapshot.workspace,
            path,
            snapshot.options,
            waker,
        ) {
            Ok(job) => {
                self.export_job = Some(job);
                self.set_notice(s.notice_exporting, NoticeKind::Info);
            }
            Err(err) => self.set_notice(format!("{}{err}", s.err_export_failed), NoticeKind::Error),
        }
    }

    /// 导出写盘完成后通知结果。
    fn poll_export(&mut self) {
        let Some(job) = &mut self.export_job else {
            return;
        };
        let Some(result) = job.poll() else {
            return;
        };
        let s = self.config.locale.strings();
        self.export_job = None;
        match result {
            Ok(res) => {
                let prefix = match res.format {
                    ExportFormat::Pdf => s.notice_exported_pdf,
                    ExportFormat::Html => s.notice_exported_html,
                };
                let notice = match res.path.file_name().and_then(|n| n.to_str()) {
                    Some(name) if self.config.locale == crate::i18n::Locale::ZhCn => {
                        format!("{prefix}：{name}")
                    }
                    Some(name) => format!("{prefix}: {name}"),
                    None => prefix.to_owned(),
                };
                self.set_notice(notice, NoticeKind::Success);
                match res.post_action {
                    PostExportAction::Ask => {
                        self.export_complete.open(res.format, res.path);
                    }
                    PostExportAction::OpenFile if !cfg!(test) => {
                        if let Err(err) = desktop::open(Target::ExportedFile(&res.path)) {
                            self.set_notice(
                                format!("{}{err}", self.config.locale.strings().err_open_failed),
                                NoticeKind::Error,
                            );
                        }
                    }
                    PostExportAction::OpenFile | PostExportAction::None => {}
                }
            }
            Err(err) => self.set_notice(format!("{}{err}", s.err_export_failed), NoticeKind::Error),
        }
    }

    /// 仅在用户主动开启低频检查且达到间隔时，在会话启动后静默触发一次检查。
    fn maybe_start_silent_update_check(&mut self, waker: cpui::Waker) {
        self.silent_update_checked = true;
        if cfg!(test) || self.update_job.is_some() {
            return;
        }
        if self
            .config
            .update_check
            .is_due(self.config.last_update_check_secs, now_unix_secs())
        {
            let prefer_website = self.config.locale == crate::i18n::Locale::ZhCn;
            self.update_job = Some(UpdateCheckJob::start(waker, false, prefer_website));
        }
    }

    /// 手动检查更新；若后台静默检查正在进行则直接复用并升级为手动提示。
    fn start_manual_update_check(&mut self, waker: cpui::Waker) {
        if let Some(job) = &self.download_job {
            job.set_visible(true);
            if let UpdatePhase::Downloading { received, .. } = &mut self.update_dialog.phase {
                *received = job.received();
            }
            self.update_dialog.trigger = true;
            return;
        }
        if self.prepared_update.is_some() {
            self.update_dialog.trigger = true;
            return;
        }
        if let Some(job) = &mut self.update_job {
            job.promote_to_manual();
        } else {
            let prefer_website = self.config.locale == crate::i18n::Locale::ZhCn;
            self.update_job = Some(UpdateCheckJob::start(waker, true, prefer_website));
        }
        self.set_notice(
            self.config.locale.strings().notice_checking_updates,
            NoticeKind::Info,
        );
    }

    fn poll_update_check(&mut self) {
        let Some(job) = &mut self.update_job else {
            return;
        };
        let Some(result) = job.poll() else {
            return;
        };
        self.update_job = None;
        self.apply_update_result(result);
    }

    fn apply_update_result(&mut self, result: crate::update::UpdateCheckResult) {
        let locale = self.config.locale;
        let s = locale.strings();

        if result.manual
            && self
                .status_notice
                .as_ref()
                .is_some_and(|n| n.text == s.notice_checking_updates)
        {
            self.status_notice = None;
        }

        if result.manual && self.preferences.update_status == UpdateStatus::Checking {
            match &result.outcome {
                Ok(UpdateCheckOutcome::UpToDate) => self.preferences.update_status = UpdateStatus::Current,
                Err(_) => self.preferences.update_status = UpdateStatus::Failed,
                Ok(UpdateCheckOutcome::UpdateAvailable { .. }) => {}
            }
        }
        match result.outcome {
            Ok(UpdateCheckOutcome::UpdateAvailable { latest, release }) => {
                self.config.last_update_check_secs = now_unix_secs();
                self.config.save();
                let skipped = !result.manual
                    && self.config.skipped_update_version.as_deref() == Some(latest.as_str());
                if !skipped {
                    self.update_dialog.open(latest);
                    self.update_package = release.and_then(|release| {
                        self.update_dialog.can_install = release.can_install;
                        self.update_dialog.notes = release.notes;
                        self.update_dialog.date = release.date;
                        release.can_install.then_some(release.package)
                    });
                }
            }
            Ok(UpdateCheckOutcome::UpToDate) => {
                self.config.last_update_check_secs = now_unix_secs();
                self.config.save();
                if result.manual {
                    let msg = if locale == crate::i18n::Locale::ZhCn {
                        format!("当前已是最新版本（v{CURRENT_VERSION}）")
                    } else {
                        format!("Vellir is up to date (v{CURRENT_VERSION})")
                    };
                    self.set_notice(msg, NoticeKind::Success);
                }
            }
            Err(_) => {
                if result.manual {
                    self.set_notice(s.notice_update_check_failed, NoticeKind::Error);
                }
            }
        }
    }

    /// 仅在主动跳转时读取光标，单行搜索选区随历史一起恢复。
    fn jump_location(&self) -> Option<JumpLocation> {
        let tab_id = self.tabs.active_tab()?.id;
        let buffer = &self.editor.buffer;
        let selection = buffer.selection_range();
        let (line, col) = buffer.byte_to_line_col(buffer.caret());
        let len = if selection.end == buffer.caret() && selection.len() <= col { selection.len() } else { 0 };
        Some(JumpLocation { tab_id, line, col, len, doc_id: buffer.doc_id(), version: buffer.version() })
    }

    /// 取消、失败和原地跳转都不占用历史。每个窗口只保留最近 64 个位置。
    fn record_jump(&mut self, from: Option<JumpLocation>) {
        let Some(origin) = from else {
            return;
        };
        if self.jump_location() == from || self.tabs.index_by_id(origin.tab_id).is_none() {
            return;
        }
        self.forward.clear();
        if self.back.back() != Some(&origin) {
            if self.back.len() == 64 {
                self.back.pop_front();
            }
            self.back.push_back(origin);
        }
    }

    /// 后退与前进复用现有标签。文稿缩短时限制行列范围，字符边界由缓冲区校正。
    fn navigate(&mut self, forward: bool) {
        let Some(current) = self.jump_location() else {
            return;
        };
        let (source, destination) = if forward { (&mut self.forward, &mut self.back) } else { (&mut self.back, &mut self.forward) };
        while let Some(target) = source.pop_back() {
            if target == current {
                continue;
            }
            let Some(index) = self.tabs.index_by_id(target.tab_id) else {
                continue;
            };
            destination.push_back(current);
            self.mount_tab(index);
            let buffer = &self.editor.buffer;
            let line = buffer.line_content_byte_range(target.line);
            let end = if target.line < buffer.line_count() { line.start + target.col.min(line.len()) } else { buffer.len_bytes() };
            // 原文已修改或重载时仅恢复光标，旧选区可能对应完全不同的内容。
            let start = if target.doc_id == buffer.doc_id() && target.version == buffer.version() { end - target.len } else { end };
            self.editor.reveal_byte_range(start..end);
            self.editor.request_focus();
            return;
        }
    }

    /// 关闭或复用空白标签时清理历史，避免错误跳转到新文稿。
    fn forget_tab_positions(&mut self, tab_id: u64) {
        self.back.retain(|pos| pos.tab_id != tab_id);
        self.forward.retain(|pos| pos.tab_id != tab_id);
        if self.find_origin.is_some_and(|pos| pos.tab_id == tab_id) {
            self.find_origin = None;
        }
    }

    /// 语言切换时同步菜单、编辑器和指南标题，保持设置页焦点。
    fn apply_locale(&mut self, pref: LocalePreference, ui: &mut Ui<'_>) {
        self.config.set_locale_preference(pref);
        ui.set_locale(self.config.locale.to_cpui());
        self.editor.set_locale(self.config.locale);
        let guide_title = self.config.locale.strings().guide_tab_title;
        self.tabs.sync_guide_titles(guide_title);
        self.theme_rev = self.theme_rev.wrapping_add(1);
        self.config.save();
        if self.active_session().is_some_and(|s| s.external_conflict) {
            self.set_notice(
                self.config.locale.strings().notice_changed_on_disk,
                NoticeKind::Warning,
            );
        } else {
            self.status_notice = None;
        }
        if self.view == AppView::Editor && !ui.is_dialog_open(PREFERENCES_DIALOG_ID) {
            self.editor.request_focus();
        }
    }

    /// 在绘制前和命令处理后同步文稿版本，避免漏掉这一帧的正文编辑和撤销。
    fn sync_document_edits(&mut self) {
        let current_ver = self.editor.buffer.version();
        if current_ver != self.last_edit_version {
            self.last_edit_version = current_ver;
            if let Some(path) = self.tabs.active_file_path() {
                self.sidebar.note_search_change(&self.workspace, path);
            }
            if self.editor.buffer.is_dirty() {
                self.status_notice = None;
            }
            if self.config.auto_save {
                self.schedule_auto_save();
            }
            if self.find.open {
                self.refresh_find_matches(false);
            }
        }
    }

    /// 系统启动失败只展示操作错误，避免在提示里回显带有隐私参数的链接。
    fn open_external(&mut self, target: Target<'_>) {
        if let Err(err) = desktop::open(target) {
            self.set_notice(format!("{}{err}", self.config.locale.strings().err_open_failed), NoticeKind::Error);
        }
    }

    /// 访问文件系统前排除 Windows 网络、设备和数据流路径。
    #[cfg(windows)]
    fn allow_local_path(&mut self, path: &Path) -> bool {
        if crate::workspace::is_local_path(path) {
            return true;
        }
        let message = if self.config.locale == crate::i18n::Locale::ZhCn { "仅支持本地文件和文件夹" } else { "Only local files and folders are supported" };
        self.set_notice(message.to_owned(), NoticeKind::Warning);
        false
    }

    /// 下载过程中允许收起弹窗，后台静默写入进度零唤醒，完成时再提示用户。
    fn poll_download(&mut self, ui: &Ui<'_>) {
        let Some(job) = self.download_job.as_ref() else {
            return;
        };
        let open = ui.is_dialog_open("update_available") || self.update_dialog.trigger;
        if open && let UpdatePhase::Downloading { received, .. } = &mut self.update_dialog.phase {
            *received = job.received();
        }
        let Some(event) = job.poll(open) else {
            return;
        };
        match event {
            DownloadEvent::Verifying => self.update_dialog.phase = UpdatePhase::Verifying,
            DownloadEvent::Finished(result) => {
                self.download_job = None;
                match result {
                    Ok(staged) => {
                        self.prepared_update = Some(staged);
                        self.update_dialog.phase = UpdatePhase::Ready;
                    }
                    Err(err) => self.fail_download(err),
                }
                self.update_dialog.trigger = !ui.is_dialog_open("update_available");
            }
        }
    }

    /// 手动下载、取消和忽略均释放本次更新；重启复用原有逐标签保存确认。
    fn handle_update_decision(&mut self, decision: UpdateDialogDecision, ui: &mut Ui<'_>) {
        match decision {
            UpdateDialogDecision::DownloadWebsite => self.open_external(Target::Url(WEBSITE_DOWNLOAD_URL)),
            UpdateDialogDecision::DownloadGitHub => self.open_external(Target::Url(GITHUB_DOWNLOAD_URL)),
            UpdateDialogDecision::Skip => {
                self.config.skipped_update_version = self.update_dialog.latest_version.take();
                self.config.save();
            }
            UpdateDialogDecision::Later | UpdateDialogDecision::Cancel => {}
            UpdateDialogDecision::None => return,
            UpdateDialogDecision::Hide => {
                if let Some(job) = &self.download_job {
                    job.set_visible(false);
                }
                return;
            }
            UpdateDialogDecision::Start => {
                if let Some(package) = &self.update_package && self.download_job.is_none() {
                    match DownloadJob::start(package.clone(), ui.waker()) {
                        Ok(job) => {
                            self.download_job = Some(job);
                            self.update_dialog.phase = UpdatePhase::Downloading { received: 0, total: package.size };
                        }
                        Err(err) => self.fail_download(err),
                    }
                    ui.request_repaint();
                }
                return;
            }
            UpdateDialogDecision::Install => {
                if self.export_job.is_some() || self.pending_export.is_some() {
                    let msg = if self.config.locale == crate::i18n::Locale::ZhCn { "请等待导出完成，再从“检查更新”重启安装。" } else { "Wait for export to finish, then choose Check for Updates to restart." };
                    self.set_notice(msg, NoticeKind::Warning);
                } else if self.prepared_update.is_some() && self.pending_action.is_none() && self.save_dialog_tab.is_none() {
                    self.execute_pending_action(PendingAction::Quit { discarded: Vec::new(), install: true }, ui, false);
                }
                return;
            }
        }
        self.download_job = None;
        self.prepared_update = None;
        self.update_package = None;
        self.update_dialog = UpdateDialogState::default();
    }

    /// 区分校验、安装位置和网络错误，保留重试及手动下载入口。
    fn fail_download(&mut self, err: std::io::Error) {
        use std::io::ErrorKind;
        let zh = self.config.locale == crate::i18n::Locale::ZhCn;
        if matches!(err.kind(), ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem | ErrorKind::Unsupported) {
            self.update_dialog.can_install = false;
            self.update_package = None;
        }
        let message = match err.kind() {
            ErrorKind::InvalidData => if zh { "更新包校验失败，已停止安装。" } else { "Package verification failed. Installation stopped." },
            ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem | ErrorKind::Unsupported => if zh { "当前目录无法安装更新，请手动下载。" } else { "Can't update in this location. Download manually." },
            ErrorKind::StorageFull => if zh { "磁盘空间不足，请清理后重试。" } else { "Not enough disk space. Free up space and retry." },
            _ => if zh { "下载失败，请检查网络后重试。" } else { "Download failed. Check your connection and retry." },
        };
        self.update_dialog.phase = UpdatePhase::Failed(message.to_owned());
    }
}

impl App for VellirApp {
    fn ui(&mut self, ui: &mut Ui<'_>) {
        self.sync_theme(ui);

        self.watcher.ensure_started(ui.waker());
        #[cfg(target_os = "macos")]
        self.native_menu.ensure_waker(ui.waker());
        if self.watcher.take_changed() {
            self.handle_external_file_change();
        }
        self.poll_export();
        self.poll_update_check();
        self.poll_download(ui);
        let refreshing = self.workspace.is_refreshing();
        match self.workspace.poll_scan(ui.waker()) {
            Ok(true) => {
                if refreshing {
                    self.editor.refresh_image_paths();
                }
                if self.status_notice.as_ref().is_some_and(|n| n.text == self.config.locale.strings().notice_refreshing_folder) {
                    self.status_notice = None;
                }
            }
            Err(err) => self.set_notice(format!("{}{err}", self.config.locale.strings().err_open_failed), NoticeKind::Error),
            _ => {}
        }

        let mut commands = Vec::new();
        let confirming = self.open_unsaved_dialog || self.open_conflict_dialog || ui.is_dialog_open("unsaved_changes") || ui.is_dialog_open("external_conflict");
        let modal_open = confirming || any_modal_dialog_open(ui);
        #[cfg(target_os = "macos")]
        {
            if modal_open {
                // Drain and ignore native menu shortcuts while a modal dialog is active.
                let mut ignored = Vec::new();
                self.native_menu.drain_commands(&mut ignored);
            } else {
                self.native_menu.drain_commands(&mut commands);
            }
        }
        if !confirming {
            self.handle_file_dialogs_and_drops(ui, &mut commands);
            if !modal_open {
                self.collect_global_shortcuts(ui, &mut commands);
            }
        }

        self.sync_document_edits();

        let doc_label = self.active_doc_label();
        let active_dirty = self.view == AppView::Editor && self.editor.buffer.is_dirty();

        if self.view == AppView::Editor {
            let dirty_prefix = if active_dirty { "• " } else { "" };
            ui.set_title(format_args!("{dirty_prefix}{doc_label} — Vellir"));
        } else {
            ui.set_title("Vellir");
        }

        let active_spec = self.active_spec;
        let locale = self.config.locale;
        let mut jump_line: Option<usize> = None;
        let mut toggle_dir: Option<PathBuf> = None;
        let mut find_actions = crate::ui::find_bar::FindBarActions::default();

        let can_show_sidebar = self.view == AppView::Editor || self.workspace.root.is_some();
        let show_sidebar_now = can_show_sidebar && self.config.sidebar_visible;

        // O(1) Arc refcount share — zero heap allocation or String cloning per frame!
        let (outline_items, active_outline) = if show_sidebar_now
            && self.sidebar.tab == SidebarTab::Outline
            && self.view == AppView::Editor
        {
            let (items, active) = self.editor.sidebar_outline(ui);
            (Some(items), active)
        } else {
            (None, None)
        };

        let dirty_files = if show_sidebar_now && self.sidebar.tab == SidebarTab::Files {
            self.tabs.collect_dirty_files(&self.editor.buffer)
        } else {
            HashSet::new()
        };
        let active_file_cloned = self.active_file_path().cloned();
        let tab_revision = self.tabs.revision();
        let tab_views = self.tabs.views(
            self.view,
            locale,
            self.workspace.root.as_deref(),
            self.workspace.revision,
            &self.editor.buffer,
        );

        let mut unsaved_decision = UnsavedDecision::None;
        let mut conflict_decision = ConflictDecision::None;
        let mut export_decision = ExportDialogDecision::None;
        let mut export_complete_decision = ExportCompleteDecision::None;
        let mut update_decision = UpdateDialogDecision::None;
        let mut path_prompt_submit = None;
        let mut delete_confirmed = None;
        let active_is_dark = active_spec.ui.is_dark();
        let need_theme_labels = self.export_dialog.trigger
            || ui.is_dialog_open("export_dialog")
            || self.preferences.trigger
            || ui.is_dialog_open(PREFERENCES_DIALOG_ID);
        let (active_theme_label, active_code_label) = if need_theme_labels {
            let (page, code_key) = if active_is_dark {
                (self.themes.resolve_page(&self.config.dark_theme, BuiltinTheme::Graphite), &self.config.dark_code_theme)
            } else {
                (self.themes.resolve_page(&self.config.light_theme, BuiltinTheme::Paper), &self.config.light_code_theme)
            };
            (page.display_name(locale), self.themes.effective_code_theme_name(code_key, page, locale))
        } else {
            ("", "")
        };

        let mut next_sidebar_width = self.config.sidebar_width;
        let appearance_props = AppearanceDialogProps {
            locale,
            registry: &self.themes,
            appearance: self.config.appearance,
            active_is_dark,
            light_theme: &self.config.light_theme,
            dark_theme: &self.config.dark_theme,
            light_code_theme: &self.config.light_code_theme,
            dark_code_theme: &self.config.dark_code_theme,
            typography: self.config.typography,
            theme_rev: self.theme_rev,
        };

        ui.with_theme(active_spec.ui, |ui| {
            ui.column().fill().bg(active_spec.ui.background).children(|ui| {
                show_toolbar(
                    ui,
                    &ToolbarProps {
                        view: self.view,
                        locale,
                        spec: active_spec,
                        can_show_sidebar,
                        show_sidebar: show_sidebar_now,
                        tabs: tab_views,
                        mode: self.editor.mode,
                        scrolled: self.editor.scroll_y > 2.0,
                        appearance: &appearance_props,
                        #[cfg(windows)]
                        can_go_back: !self.back.is_empty(),
                        #[cfg(windows)]
                        can_go_forward: !self.forward.is_empty(),
                        #[cfg(windows)]
                        update_check: self.config.update_check,
                    },
                    &mut self.appearance_tab,
                    &mut commands,
                );

                ui.row().fill().children(|ui| {
                    if show_sidebar_now {
                        let mut width = next_sidebar_width;
                        let sidebar_props = SidebarProps {
                            locale,
                            spec: active_spec,
                            doc_id: self.editor.buffer.doc_id(),
                            outline: outline_items.as_ref(),
                            active_outline,
                            workspace: &self.workspace,
                            current_file: active_file_cloned.as_ref(),
                            dirty_files: &dirty_files,
                        };
                        ui.resizable(&mut width)
                            .min(190)
                            .max(420)
                            .min_rest(380)
                            .first(|ui| {
                                show_sidebar(
                                    ui,
                                    &mut self.sidebar,
                                    &sidebar_props,
                                    &mut commands,
                                    &mut jump_line,
                                    &mut toggle_dir,
                                );
                            })
                            .second(|ui| {
                                find_actions = render_main_pane(
                                    ui,
                                    self.view,
                                    locale,
                                    active_spec,
                                    tab_views,
                                    &mut self.last_active_tab_id,
                                    &self.config.recent_files,
                                    self.status_notice.as_ref(),
                                    self.theme_rev,
                                    &mut self.find,
                                    &mut self.editor,
                                    &mut commands,
                                );
                            });
                        next_sidebar_width = width;
                    } else {
                        find_actions = render_main_pane(
                            ui,
                            self.view,
                            locale,
                            active_spec,
                            tab_views,
                            &mut self.last_active_tab_id,
                            &self.config.recent_files,
                            self.status_notice.as_ref(),
                            self.theme_rev,
                            &mut self.find,
                            &mut self.editor,
                            &mut commands,
                        );
                    }
                });

                if self.view == AppView::Editor {
                    let (line, col) = self.editor.buffer.caret_line_col_display();
                    let approx_win_w = ui.window_size().0;
                    show_status_bar(
                        ui,
                        &StatusBarProps {
                            locale,
                            spec: active_spec,
                            line,
                            col,
                            words: self.editor.buffer.word_count(),
                            chars: self.editor.buffer.len_chars(),
                            mode: self.editor.mode,
                            typography: self.config.typography,
                            notice: self.status_notice.as_ref(),
                            approx_win_w,
                        },
                    );
                }
            });

            // Overlays & Modals
            show_preferences_dialog(
                ui,
                &mut self.preferences,
                &PreferencesProps {
                    config: &self.config,
                    appearance: &appearance_props,
                    active_theme_label,
                },
                &mut commands,
            );

            export_decision = show_export_dialog(
                ui,
                &mut self.export_dialog,
                locale,
                active_theme_label,
                active_code_label,
                active_is_dark,
            );
            export_complete_decision =
                show_export_complete_dialog(ui, &mut self.export_complete, locale);
            if !confirming && self.update_dialog.trigger && self.preferences.update_status == UpdateStatus::Checking && ui.is_dialog_open(PREFERENCES_DIALOG_ID) {
                self.preferences.update_status = UpdateStatus::Idle;
                ui.close_dialog(PREFERENCES_DIALOG_ID);
            }
            if !confirming && (!self.update_dialog.trigger || !any_modal_dialog_open(ui)) {
                update_decision = show_update_dialog(
                    ui,
                    &mut self.update_dialog,
                    locale,
                    active_spec,
                    self.theme_rev,
                );
            }

            show_quick_open_dialog(
                ui,
                &mut self.quick_open,
                QuickOpenProps {
                    workspace: &self.workspace,
                    tabs: tab_views,
                    tab_revision,
                    recent: &self.config.recent_files,
                    outline: || (self.view == AppView::Editor).then(|| self.editor.outline_arc()),
                    locale,
                },
                &mut commands,
            );

            show_all_tabs_dialog(ui, &mut self.all_tabs, tab_views, tab_revision, locale, &mut commands);

            path_prompt_submit = show_path_prompt_dialog(ui, &mut self.path_prompt, locale);
            delete_confirmed = show_delete_confirm_dialog(ui, &mut self.delete_confirm, locale);

            unsaved_decision =
                show_unsaved_dialog(ui, &mut self.open_unsaved_dialog, &doc_label, locale);
            conflict_decision =
                show_conflict_dialog(ui, &mut self.open_conflict_dialog, &doc_label, locale);
        });
        self.config.sidebar_width = next_sidebar_width;

        // Process Export Dialog Confirmation
        if export_decision == ExportDialogDecision::Confirm && self.view == AppView::Editor {
            if self.config.export != self.export_dialog.settings {
                self.config.export = self.export_dialog.settings.clone();
                self.config.save();
            }
            let options = self.resolve_export_options(active_is_dark);
            let format = options.format;
            self.pending_export = Some(ExportSnapshot {
                title: self.active_doc_label(),
                text: self.editor.buffer.text_snapshot(),
                file: self.active_file_path().cloned(),
                workspace: self.workspace.root.clone(),
                options,
            });
            self.trigger_export_dialog(ui, format);
        }

        // Process Post-Export Completion Modal Actions
        match export_complete_decision {
            ExportCompleteDecision::OpenFile => {
                if let Some(path) = self.export_complete.path.take()
                    && let Err(err) = desktop::open(Target::ExportedFile(&path))
                {
                    self.set_notice(
                        format!("{}{err}", self.config.locale.strings().err_open_failed),
                        NoticeKind::Error,
                    );
                }
            }
            ExportCompleteDecision::Reveal => {
                if let Some(path) = self.export_complete.path.take()
                    && let Err(err) = desktop::open(Target::Reveal(&path))
                {
                    self.set_notice(
                        format!("{}{err}", self.config.locale.strings().err_open_failed),
                        NoticeKind::Error,
                    );
                }
            }
            ExportCompleteDecision::Close => {
                self.export_complete.path = None;
            }
            ExportCompleteDecision::None => {}
        }

        if update_decision != UpdateDialogDecision::None {
            self.handle_update_decision(update_decision, ui);
        }

        // Process Path Prompt (New Note / New Folder / Rename)
        if let Some(sub) = path_prompt_submit {
            let locale = self.config.locale;
            let s = locale.strings();
            let result = match sub.kind {
                PathPromptKind::NewFile(dir) => create_note_in_dir(&dir, &sub.value).map(|p| {
                    self.workspace.rescan();
                    self.workspace.reveal_path(&p);
                    self.sidebar.files_filter.clear();
                    self.sidebar.scroll_to_active_file = true;
                    self.sidebar.invalidate_search_cache();
                    self.open_file_path(p);
                    s.notice_created_file
                }),
                PathPromptKind::NewFolder(dir) => {
                    create_folder_in_dir(&dir, &sub.value).map(|p| {
                        self.workspace.rescan();
                        self.workspace.expanded_dirs.insert(dir);
                        self.workspace.expanded_dirs.insert(p);
                        self.workspace.expansion_revision = self.workspace.expansion_revision.wrapping_add(1);
                        self.sidebar.files_filter.clear();
                        self.sidebar.invalidate_search_cache();
                        s.notice_created_folder
                    })
                }
                PathPromptKind::Rename(old_path) => {
                    let is_dir = old_path.is_dir();
                    rename_entry(&old_path, &sub.value).map(|new_path| {
                        self.update_paths_after_rename(&old_path, &new_path, is_dir);
                        s.notice_renamed
                    })
                }
            };
            match result {
                Ok(notice) => {
                    ui.close_dialog("path_prompt");
                    self.path_prompt.clear();
                    self.set_notice(notice, NoticeKind::Success);
                }
                Err(err) => {
                    self.path_prompt.error = Some(err.localize(locale));
                }
            }
        }

        // Process Delete Confirmation
        if let Some(target) = delete_confirmed {
            let locale = self.config.locale;
            let s = locale.strings();
            match delete_entry(&target) {
                Ok(()) => {
                    self.handle_path_deleted(&target);
                    self.set_notice(s.notice_deleted, NoticeKind::Info);
                }
                Err(err) => {
                    self.set_notice(err.localize(locale), NoticeKind::Error);
                }
            }
        }

        // 正文输入只刷新高亮，查询条件改变或主动导航时才移动光标。
        if self.find.open {
            self.refresh_find_matches(find_actions.query_changed);
            if find_actions.step_next {
                self.step_find_match(false);
            }
            if find_actions.step_prev {
                self.step_find_match(true);
            }
            if find_actions.do_replace {
                self.replace_current_match();
            }
            if find_actions.do_replace_all {
                self.replace_all_matches();
            }
            if find_actions.close_now {
                self.close_find_bar();
            }
        }

        if let Some(line) = jump_line {
            commands.push(Command::JumpToLine(line));
        }
        if let Some(dir) = toggle_dir {
            self.workspace.toggle_dir(dir);
        }

        // Editor async notifications
        if let Some(link) = self.editor.take_pending_link() {
            let from = self.jump_location();
            match link {
                LinkTarget::Wiki(target) => self.open_wikilink(&target),
                LinkTarget::Link(url) => self.open_markdown_link(&url),
            }
            self.record_jump(from);
        }
        if let Some((notice, kind)) = self.editor.take_pending_notice() {
            self.set_notice(notice, kind);
        }

        // 保存与冲突确认期间固定目标文稿，避免同帧快捷键或系统菜单切走标签。
        for cmd in commands {
            if confirming || self.pending_action.is_some() || self.save_dialog_tab.is_some() {
                break;
            }
            self.dispatch(cmd, ui);
        }

        // Handle modal decisions
        match unsaved_decision {
            UnsavedDecision::Cancel => self.pending_action = None,
            UnsavedDecision::Discard => {
                if let Some(action) = self.pending_action.take() {
                    self.execute_pending_action(action, ui, true);
                }
            }
            UnsavedDecision::Save => {
                if self.trigger_save(ui)
                    && let Some(action) = self.pending_action.take()
                {
                    self.execute_pending_action(action, ui, false);
                }
            }
            UnsavedDecision::None => {}
        }

        match conflict_decision {
            ConflictDecision::Cancel => self.pending_action = None,
            ConflictDecision::Reload => {
                self.pending_action = None;
                self.reload_current_from_disk_now();
            }
            ConflictDecision::SaveAs => self.trigger_save_as(ui),
            ConflictDecision::Overwrite => {
                if let Some(path) = self.active_file_path().cloned() {
                    if self.save_to_path(path) {
                        if let Some(action) = self.pending_action.take() {
                            self.execute_pending_action(action, ui, false);
                        }
                    } else {
                        self.pending_action = None;
                    }
                } else {
                    self.pending_action = None;
                }
            }
            ConflictDecision::None => {}
        }

        // 输入、标签和文件操作都完成后，用最终查询条件与同一时刻的未保存内容发起搜索。
        self.sync_document_edits();
        self.poll_auto_save(ui);
        if self.config.sidebar_visible && self.sidebar.tab == SidebarTab::Search && self.workspace.root.is_some() {
            self.sidebar.sync_async_search(ui, &self.workspace, |paths| self.tabs.collect_dirty_tab_texts(&self.editor.buffer, paths));
        }

        // Ensure any modal freshly triggered after layout opens immediately on the next frame.
        let still_confirming = self.open_unsaved_dialog
            || self.open_conflict_dialog
            || ui.is_dialog_open("unsaved_changes")
            || ui.is_dialog_open("external_conflict");
        if self.open_unsaved_dialog
            || self.open_conflict_dialog
            || self.preferences.trigger
            || self.export_dialog.trigger
            || self.export_complete.trigger
            || self.quick_open.trigger
            || self.all_tabs.trigger
            || self.path_prompt.trigger
            || self.delete_confirm.trigger
            || (self.update_dialog.trigger && !still_confirming && !any_modal_dialog_open(ui))
        {
            ui.request_repaint();
        }

        #[cfg(target_os = "macos")]
        let active_key = if self.active_spec.ui.is_dark() {
            &self.config.dark_theme
        } else {
            &self.config.light_theme
        };
        #[cfg(target_os = "macos")]
        let active_code_key = if self.active_spec.ui.is_dark() {
            &self.config.dark_code_theme
        } else {
            &self.config.light_code_theme
        };
        #[cfg(target_os = "macos")]
        self.native_menu.sync(
            NativeMenuState {
                locale: self.config.locale,
                has_document: self.view == AppView::Editor,
                can_show_sidebar,
                appearance: self.config.appearance,
                active_theme_idx: self.themes.index_of(active_key).or_else(|| {
                    let fallback = if self.active_spec.ui.is_dark() { BuiltinTheme::Graphite } else { BuiltinTheme::Paper };
                    self.themes.index_of(&ThemeKey::Builtin(fallback))
                }),
                active_code_theme_idx: self.themes.code_index_of(active_code_key),
                mode: self.editor.mode,
                show_sidebar: show_sidebar_now,
                focus_mode: self.config.typography.focus_mode,
                typewriter_mode: self.config.typography.typewriter_mode,
                column_width: self.config.typography.column_width,
                line_spacing: self.config.typography.line_spacing,
                themes_rev: self.themes_rev,
                can_go_back: self.view == AppView::Editor && !self.back.is_empty(),
                can_go_forward: self.view == AppView::Editor && !self.forward.is_empty(),
                update_check: self.config.update_check,
            },
            &self.themes,
        );
        if !self.silent_update_checked {
            crate::update::confirm_startup();
            self.maybe_start_silent_update_check(ui.waker());
        }
    }

    fn paint(&mut self, tag: u32, frame: &mut Frame<'_>, rect: Rect) {
        if tag == EDITOR_AREA_TAG {
            self.editor.paint(frame, rect);
        } else if tag == WELCOME_LOGO_TAG {
            paint_welcome_hero(frame, rect, self.active_spec, self.config.locale);
        } else if tag == UPDATE_LOGO_TAG {
            paint_update_hero(frame, rect, self.active_spec);
        } else if tag >= CODE_THEME_SWATCH_BASE_TAG {
            let idx = (tag - CODE_THEME_SWATCH_BASE_TAG) as usize;
            if let Some(entry) = self.themes.code_entries().get(idx) {
                paint_code_theme_swatch(frame, rect, entry);
            }
        } else if tag >= THEME_SWATCH_BASE_TAG {
            let idx = (tag - THEME_SWATCH_BASE_TAG) as usize;
            if let Some(entry) = self.themes.entries().get(idx) {
                paint_theme_swatch(frame, rect, entry);
            }
        }
    }

    fn close_requested(&mut self, _window: Window) -> bool {
        if self.pending_action.is_some() || self.save_dialog_tab.is_some() {
            return false;
        }
        if self.config.auto_save {
            self.auto_save_active_if_eligible();
        }
        if let Some(dirty_idx) = self.tabs.first_dirty_index(&self.editor.buffer, &[]) {
            self.pending_action = Some(PendingAction::Quit { discarded: Vec::new(), install: false });
            self.mount_tab(dirty_idx);
            self.open_unsaved_dialog = true;
            false
        } else {
            self.sync_session_snapshot();
            self.config.save();
            true
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_main_pane(
    ui: &mut Ui<'_>,
    view: AppView,
    locale: crate::i18n::Locale,
    active_spec: ThemeSpec,
    tabs: &[TabItemView],
    last_active_tab_id: &mut Option<u64>,
    recent_files: &[crate::config::RecentFile],
    notice: Option<&StatusNotice>,
    theme_rev: u64,
    find: &mut FindState,
    editor: &mut EditorView,
    commands: &mut Vec<Command>,
) -> crate::ui::find_bar::FindBarActions {
    let mut find_actions = crate::ui::find_bar::FindBarActions::default();
    ui.column().fill().children(|ui| {
        if !tabs.is_empty() {
            show_tab_bar(ui, tabs, last_active_tab_id, locale, active_spec, commands);
        }
        match view {
            AppView::Welcome => {
                show_welcome(
                    ui,
                    &WelcomeProps {
                        locale,
                        spec: active_spec,
                        recent_files,
                        notice,
                        theme_rev,
                    },
                    commands,
                );
            }
            AppView::Editor => {
                find_actions = show_find_bar(ui, find, locale);
                editor.show(ui);
            }
        }
    });
    find_actions
}

fn slugify_heading(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_dash = false;
    for ch in s.trim().chars() {
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
            prev_dash = false;
        } else if (ch == ' ' || ch == '-' || ch == '_') && !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    if out.ends_with('-') {
        out.pop();
    }
    out
}

fn is_supported_dropped_image(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "gif" | "webp"
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::EditorMode;
    use crate::theme::CodeThemeKey;

    fn test_app() -> VellirApp {
        VellirApp::with_config_and_path(AppConfig::default(), ThemeRegistry::default(), None)
    }

    #[test]
    fn multi_tab_lifecycle_preserves_state_deduplicates_and_reuses_blank_tab() {
        let dir = std::env::temp_dir().join(format!("vellir-tabs-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let f1 = dir.join("one.md");
        let f2 = dir.join("two.md");
        std::fs::write(&f1, "# One\nAlpha").unwrap();
        std::fs::write(&f2, "# Two\nBeta").unwrap();

        let mut app = test_app();
        assert_eq!(app.view, AppView::Welcome);
        assert!(app.tabs.is_empty());

        // Creating a blank untitled tab and immediately opening a file reuses the blank tab.
        app.new_document_now();
        assert_eq!(app.tabs.len(), 1);
        assert!(app.open_file_path(f1.clone()));
        assert_eq!(app.tabs.len(), 1);
        assert_eq!(app.active_file_path(), Some(&f1));

        // Mutate tab 1 (edit text, switch to Source mode, scroll)
        app.editor.buffer.insert_text(" edited");
        app.editor.set_mode(EditorMode::Source);
        app.editor.scroll_y = 128.0;
        assert!(app.tabs.is_dirty(0, &app.editor.buffer));

        // Opening f2 opens a second tab without losing tab 1's state.
        assert!(app.open_file_path(f2.clone()));
        assert_eq!(app.tabs.len(), 2);
        assert_eq!(app.tabs.active_index(), Some(1));
        assert_eq!(app.editor.mode, EditorMode::LivePreview);
        assert!(app.editor.buffer.text().contains("Beta"));
        assert!(app.tabs.is_dirty(0, &app.editor.buffer));
        assert!(!app.tabs.is_dirty(1, &app.editor.buffer));

        // Opening f1 again activates existing tab 0 rather than duplicating it.
        assert!(app.open_file_path(f1.clone()));
        assert_eq!(app.tabs.len(), 2);
        assert_eq!(app.tabs.active_index(), Some(0));
        assert_eq!(app.editor.mode, EditorMode::Source);
        assert!((app.editor.scroll_y - 128.0).abs() < 0.01);
        assert!(app.editor.buffer.text().contains("edited"));
        assert!(app.editor.buffer.undo());

        // Cycle forward and backward between tabs.
        app.cycle_tab(1);
        assert_eq!(app.tabs.active_index(), Some(1));
        app.cycle_tab(-1);
        assert_eq!(app.tabs.active_index(), Some(0));

        // Rename f2 on disk and verify inactive tab path updates cleanly.
        let f2_renamed = rename_entry(&f2, "two-renamed").unwrap();
        app.update_paths_after_rename(&f2, &f2_renamed, false);
        assert_eq!(
            app.tabs.get(1).and_then(|t| t.session.file_path.as_ref()),
            Some(&f2_renamed)
        );

        // Close tabs until empty -> returns cleanly to Welcome.
        let id0 = app.tabs.get(0).unwrap().id;
        let id1 = app.tabs.get(1).unwrap().id;
        app.close_tab_now(id0);
        assert_eq!(app.tabs.len(), 1);
        assert_eq!(app.tabs.active_index(), Some(0));
        app.close_tab_now(id1);
        assert!(app.tabs.is_empty());
        assert_eq!(app.tabs.active_index(), None);
        assert_eq!(app.view, AppView::Welcome);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_as_deduplicates_tabs_and_folder_ops_sync_tabs_and_recents() {
        let dir = std::env::temp_dir().join(format!("vellir-tabs-edge-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let sub = dir.join("notes");
        std::fs::create_dir_all(&sub).unwrap();
        let f1 = sub.join("a.md");
        std::fs::write(&f1, "initial").unwrap();

        let mut app = test_app();
        app.set_workspace_dir(dir.clone());
        assert!(app.open_file_path(f1.clone()));
        assert_eq!(app.tabs.len(), 1);

        // Create a second untitled tab, edit it, and Save As over f1 -> clean duplicate tab closes!
        app.new_document_now();
        app.editor.buffer.insert_text("replaced");
        assert_eq!(app.tabs.len(), 2);
        assert!(app.save_to_path(f1.clone()));
        assert_eq!(app.tabs.len(), 1);
        assert_eq!(app.active_file_path(), Some(&f1));

        // Rename parent folder -> open tab path AND recent_files update cleanly.
        let sub_renamed = rename_entry(&sub, "docs").unwrap();
        app.update_paths_after_rename(&sub, &sub_renamed, true);
        let expected = sub_renamed.join("a.md");
        assert_eq!(app.active_file_path(), Some(&expected));
        assert!(app.config.recent_files.iter().any(|r| r.path == expected));

        // Delete parent folder while tab is dirty -> tab detaches to untitled (no data loss) & recents pruned.
        app.editor.buffer.insert_text(" unsaved");
        std::fs::remove_dir_all(&sub_renamed).unwrap();
        app.handle_path_deleted(&sub_renamed);
        assert_eq!(app.tabs.len(), 1);
        assert_eq!(app.active_file_path(), None);
        assert!(app.editor.buffer.is_dirty());
        assert!(app.config.recent_files.iter().all(|r| !r.path.starts_with(&sub_renamed)));

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 退出途中放弃首个文稿再取消，所有尚未保存的内容仍须获得关闭保护。
    #[test]
    fn cancelled_quit_keeps_discarded_tab_dirty() {
        struct QuitStep(VellirApp);

        impl App for QuitStep {
            // 模拟确认框的放弃动作。
            fn ui(&mut self, ui: &mut Ui<'_>) {
                if self.0.tabs.active_index() == Some(0) && let Some(action) = self.0.pending_action.take() {
                    self.0.execute_pending_action(action, ui, true);
                }
            }
        }

        let mut app = test_app();
        app.new_document_now();
        app.editor.buffer.insert_text("甲");
        app.new_document_now();
        app.editor.buffer.insert_text("乙");
        assert!(!app.close_requested(Window::MAIN));
        let mut step = QuitStep(app);
        let mut ctx = cpui::Context::new(cpui::Theme::light());
        let mut target = cpui::Offscreen::new(680.0, 460.0, 1.0).unwrap();
        ctx.frame(&mut target, &mut step);
        let app = &mut step.0;
        assert_eq!(app.tabs.active_index(), Some(1));
        assert!(!app.close_requested(Window::MAIN));
        assert_eq!(app.tabs.active_index(), Some(1));
        app.pending_action = None;
        assert!(!app.close_requested(Window::MAIN));
        assert_eq!(app.tabs.active_index(), Some(0));
        assert!(app.editor.buffer.is_dirty());
        assert_eq!(app.editor.buffer.text(), "甲");
    }

    /// 文件改名及目录改名都不应接受未确认的磁盘版本。
    #[test]
    fn rename_preserves_disk_conflict_and_base_time() {
        let dir = std::env::temp_dir().join(format!("vellir-conflict-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("note.md");
        std::fs::write(&file, "original").unwrap();
        let mut app = test_app();
        assert!(app.open_file_path(file.clone()));
        app.editor.buffer.insert_text("私有草稿");
        let session = app.active_session_mut().unwrap();
        session.last_known_stamp = Some((std::time::UNIX_EPOCH, 0));
        session.external_conflict = true;
        let renamed = rename_entry(&file, "updated").unwrap();
        app.update_paths_after_rename(&file, &renamed, false);
        assert!(app.active_session().unwrap().external_conflict);
        assert_eq!(app.active_session().unwrap().last_known_stamp, Some((std::time::UNIX_EPOCH, 0)));
        app.active_session_mut().unwrap().external_conflict = false;
        assert!(app.active_session().unwrap().has_disk_conflict(&renamed));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// 让真实搜索框接收首次输入，验证命中后台标签尚未保存的词。
    #[test]
    fn first_workspace_query_sees_unsaved_text() {
        let dir = std::env::temp_dir().join(format!("vellir-live-query-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("note.md");
        std::fs::write(&file, "original").unwrap();
        let mut app = test_app();
        assert!(app.open_file_path(file));
        app.editor.buffer.insert_text("UniqueDraft ");
        app.new_document_now();
        let mut ctx = cpui::Context::new(cpui::Theme::light());
        let mut target = cpui::Offscreen::new(960.0, 600.0, 1.0).unwrap();
        for _ in 0..4 {
            ctx.frame(&mut target, &mut app);
        }
        app.sidebar.open_workspace_search();
        for _ in 0..4 {
            ctx.frame(&mut target, &mut app);
        }
        ctx.input.text.push_str("UniqueDraft");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            ctx.frame(&mut target, &mut app);
            if app.sidebar.search_results.total_matches == 1 {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "未命中后台标签未保存的内容");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(app.sidebar.search_query, "UniqueDraft");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// 大量命中时切换高亮只更新序号，正文变化后再更换匹配数组。
    #[test]
    fn stepping_shares_matches_and_edit_invalidates_them() {
        let mut app = test_app();
        app.new_document_now();
        app.editor.load_text(&"文档 ".repeat(10_000));
        app.open_find_bar(false);
        app.find.query = "文档".to_owned();
        app.refresh_find_matches(true);
        let matches = app.find.matches.clone();
        assert_eq!(matches.len(), 10_000);
        app.step_find_match(true);
        assert_eq!(app.find.active, Some(9_999));
        assert!(std::sync::Arc::ptr_eq(&matches, &app.find.matches));
        app.editor.buffer.insert_text("修改");
        app.refresh_find_matches(false);
        assert_eq!(app.find.matches.len(), 9_999);
        assert_eq!(app.find.active, Some(0));
    }

    /// 验证工作区命中、改名、历史双向切换、失效行列与关闭清理。
    #[test]
    fn jump_history_tracks_tabs_and_clamps_after_edits() {
        let mut app = test_app();
        app.new_document_now();
        app.editor.buffer.insert_text("文稿\n中文内容");
        let first_id = app.tabs.active_tab().unwrap().id;
        let from = app.jump_location();
        app.new_document_now();
        app.editor.load_text("另一篇文稿\n命中词");
        app.editor.jump_to_line_and_select(1, 0, "命中".len());
        app.record_jump(from);
        assert_eq!(app.back.len(), 1);
        app.tabs.active_tab_mut().unwrap().title_override = Some("新标题".into());
        app.navigate(false);
        assert_eq!(app.tabs.active_tab().unwrap().id, first_id);
        assert_eq!(app.editor.buffer.caret(), "文稿\n中文内容".len());
        app.navigate(true);
        assert_eq!(app.active_doc_label(), "新标题");
        assert_eq!(app.editor.buffer.selected_text(), "命中");
        app.navigate(false);
        let second = app.tabs.get_mut(1).unwrap().stashed_buffer.as_mut().unwrap();
        second.select_all();
        second.insert_text("甲");
        app.navigate(true);
        assert_eq!(app.editor.buffer.caret(), "甲".len());
        assert!(!app.editor.buffer.has_selection());
        app.close_tab_now(first_id);
        assert!(app.back.is_empty());
        assert!(app.forward.is_empty());
    }

    /// 检查连续跳转的容量、原地跳转以及后退后选择不同目标时的前进栈。
    #[test]
    fn jump_history_is_bounded_and_drops_abandoned_branch() {
        let mut app = test_app();
        app.new_document_now();
        app.editor.load_text(&"中文\n".repeat(100));
        for line in 1..=90 {
            let from = app.jump_location();
            app.editor.jump_to_line(line);
            app.record_jump(from);
        }
        assert_eq!(app.back.len(), 64);
        app.navigate(false);
        assert_eq!(app.jump_location().unwrap().line, 89);
        app.record_jump(app.jump_location());
        assert_eq!(app.forward.len(), 1);
        let from = app.jump_location();
        app.editor.jump_to_line(3);
        app.record_jump(from);
        assert!(app.forward.is_empty());
        assert_eq!(app.back.len(), 64);
    }

    /// 使用真实弹窗输入和后退按键验证标题跳转不修改文稿。
    #[test]
    fn quick_open_heading_and_back_preserve_document() {
        let mut app = test_app();
        app.new_document_now();
        app.editor.load_text("# 起点\n正文\n\n## 第二节\n正文");
        let mut ctx = cpui::Context::new(cpui::Theme::light());
        let mut target = cpui::Offscreen::new(680.0, 460.0, 1.0).unwrap();
        for _ in 0..3 {
            ctx.frame(&mut target, &mut app);
        }
        let original = app.jump_location();
        app.quick_open.open();
        for _ in 0..4 {
            ctx.frame(&mut target, &mut app);
        }
        ctx.input.preedit = "di er".to_owned();
        ctx.input.push_key(Key::Down);
        ctx.input.push_key(Key::Enter);
        ctx.frame(&mut target, &mut app);
        assert_eq!(app.quick_open.selected, 0);
        assert_eq!(app.jump_location(), original);
        ctx.input.preedit.clear();
        ctx.input.text.push_str("#第二节");
        ctx.input.push_key(Key::Enter);
        ctx.frame(&mut target, &mut app);
        assert_eq!(app.jump_location(), original);
        ctx.input.push_key(Key::Enter);
        ctx.frame(&mut target, &mut app);
        assert_eq!(app.jump_location().unwrap().line, 3);
        ctx.input.back = true;
        ctx.frame(&mut target, &mut app);
        assert_eq!(app.jump_location(), original);
        assert!(!app.editor.buffer.is_dirty());
        ctx.input.forward = true;
        ctx.frame(&mut target, &mut app);
        assert_eq!(app.jump_location().unwrap().line, 3);
    }

    /// 查找框保留查询时继续输入，匹配可以刷新，但不能把正文光标带走。
    #[test]
    fn editing_with_find_open_preserves_the_caret() {
        let mut app = test_app();
        app.new_document_now();
        app.editor.load_text("甲 target 乙 target");
        let mut ctx = cpui::Context::new(cpui::Theme::light());
        let mut screen = cpui::Offscreen::new(680.0, 460.0, 1.0).unwrap();
        for _ in 0..3 {
            ctx.frame(&mut screen, &mut app);
        }
        app.open_find_bar(false);
        for _ in 0..3 {
            ctx.frame(&mut screen, &mut app);
        }
        ctx.input.text.push_str("target");
        ctx.input.push_key(Key::Enter);
        ctx.frame(&mut screen, &mut app);
        assert_eq!(app.editor.buffer.selected_text(), "target");
        assert_eq!(app.find.active, Some(0));
        ctx.input.push_key(Key::Enter);
        ctx.frame(&mut screen, &mut app);
        assert_eq!(app.find.active, Some(1));
        app.editor.buffer.set_caret(0, false);
        app.editor.request_focus();
        ctx.frame(&mut screen, &mut app);
        ctx.frame(&mut screen, &mut app);
        assert!(app.editor.is_focused());
        for ch in ['中', '文'] {
            ctx.input.text.push(ch);
            ctx.frame(&mut screen, &mut app);
        }
        assert_eq!(app.editor.buffer.text(), "中文甲 target 乙 target");
        assert_eq!(app.editor.buffer.caret(), "中文".len());
        assert_eq!(app.find.matches.len(), 2);
        app.step_find_match(false);
        assert_eq!(app.editor.buffer.selected_text(), "target");
    }

    /// 文件暂时不可读时保留修改，恢复为相同内容后清除旧的冲突提示。
    #[test]
    fn external_read_recovery_preserves_edits_and_clears_conflict() {
        let dir = std::env::temp_dir().join(format!("vellir-recovery-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("note.md");
        std::fs::write(&path, "原文").unwrap();
        let mut app = test_app();
        assert!(app.open_file_path(path.clone()));
        app.editor.buffer.insert_text("本地");
        std::fs::write(&path, [0xff]).unwrap();
        app.handle_external_file_change();
        assert!(app.active_session().unwrap().external_conflict);
        assert_eq!(app.status_notice.as_ref().unwrap().kind, NoticeKind::Warning);
        assert_eq!(app.editor.buffer.text(), "本地原文");
        std::fs::write(&path, "外部内容").unwrap();
        app.handle_external_file_change();
        assert!(app.active_session().unwrap().external_conflict);
        assert_eq!(app.editor.buffer.text(), "本地原文");
        std::fs::write(&path, app.editor.buffer.text_for_save()).unwrap();
        app.handle_external_file_change();
        assert!(!app.active_session().unwrap().external_conflict);
        assert!(app.status_notice.is_none());
        assert!(app.editor.buffer.is_dirty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// 同一帧换出刚编辑的文稿，搜索仍需更新两个标签，并在关闭后台草稿后恢复磁盘命中。
    #[test]
    fn workspace_search_tracks_stashed_edits_and_discard() {
        let dir = std::env::temp_dir().join(format!("vellir-search-tabs-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let first = dir.join("a.md");
        let second = dir.join("b.md");
        std::fs::write(&first, "命中原文").unwrap();
        std::fs::write(&second, "正文").unwrap();
        let mut app = test_app();
        assert!(app.open_file_path(first.clone()));
        let id = app.tabs.active_tab().unwrap().id;
        assert!(app.open_file_path(second.clone()));
        app.config.sidebar_visible = true;
        app.sidebar.open_workspace_search();
        app.sidebar.search_query = "命中".into();
        let mut ctx = cpui::Context::new(cpui::Theme::light());
        let mut screen = cpui::Offscreen::new(960.0, 600.0, 1.0).unwrap();
        for step in 0..3 {
            if step == 1 {
                app.mount_tab(0);
                app.editor.buffer.replace_range(0.."命中".len(), "改写");
                app.mount_tab(1);
                app.editor.buffer.insert_text("命中");
            } else if step == 2 {
                app.close_tab_now(id);
            }
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            let expected = match step {
                0 => vec![&first],
                1 => vec![&second],
                _ => vec![&first, &second],
            };
            loop {
                ctx.frame(&mut screen, &mut app);
                if app.sidebar.search_results.files.iter().map(|file| &file.path).eq(expected.iter().copied()) {
                    break;
                }
                assert!(std::time::Instant::now() < deadline, "第 {step} 步的工作区搜索结果未更新");
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
        assert_eq!(std::fs::read_to_string(&first).unwrap(), "命中原文");
        assert_eq!(std::fs::read_to_string(&second).unwrap(), "正文");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// 通过真实命令收起与展开侧栏，确认仍可直接向正文输入。
    #[test]
    fn toggling_sidebar_keeps_editor_focus() {
        struct Toggle(VellirApp, bool);
        impl App for Toggle {
            // 按主界面的顺序在绘制后派发切换命令。
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.ui(ui);
                if std::mem::take(&mut self.1) {
                    self.0.dispatch(Command::ToggleSidebar, ui);
                }
            }
        }
        let mut app = Toggle(test_app(), false);
        app.0.new_document_now();
        app.0.config.sidebar_visible = true;
        let mut ctx = cpui::Context::new(cpui::Theme::light());
        let mut screen = cpui::Offscreen::new(960.0, 600.0, 1.0).unwrap();
        for ch in ['收', '展'] {
            for _ in 0..3 {
                ctx.frame(&mut screen, &mut app);
            }
            assert!(app.0.editor.is_focused());
            app.1 = true;
            for _ in 0..3 {
                ctx.frame(&mut screen, &mut app);
            }
            ctx.input.text.push(ch);
            ctx.frame(&mut screen, &mut app);
        }
        assert_eq!(app.0.editor.buffer.text(), "收展");
    }

    /// 未打开的文稿被替换后，旧命中即使长度相同也不能选中无关内容。
    #[test]
    fn stale_workspace_hit_never_selects_replaced_text() {
        struct Jump(VellirApp, Option<Command>);
        impl App for Jump {
            // 模拟点击实际工作区搜索结果。
            fn ui(&mut self, ui: &mut Ui<'_>) {
                self.0.ui(ui);
                if let Some(command) = self.1.take() {
                    self.0.dispatch(command, ui);
                }
            }
        }
        let dir = std::env::temp_dir().join(format!("vellir-stale-match-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("b.md");
        std::fs::write(&path, "target").unwrap();
        let mut app = Jump(test_app(), None);
        app.0.set_workspace_dir(dir.clone());
        app.0.config.sidebar_visible = true;
        app.0.sidebar.open_workspace_search();
        app.0.sidebar.search_query = "target".into();
        let mut ctx = cpui::Context::new(cpui::Theme::light());
        let mut screen = cpui::Offscreen::new(960.0, 600.0, 1.0).unwrap();
        for line_idx in [0, 1] {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            loop {
                ctx.frame(&mut screen, &mut app);
                if let Some(hit) = app.0.sidebar.search_results.files.first().and_then(|file| file.matches.first()) && hit.line_idx == line_idx {
                    app.1 = Some(Command::OpenFileAtLine { path: path.clone(), line_idx, byte_start: hit.byte_start, byte_len: hit.byte_len });
                    break;
                }
                assert!(std::time::Instant::now() < deadline, "未刷新过期的搜索结果");
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            if line_idx == 0 {
                std::fs::write(&path, "xxxxxx\nTarget").unwrap();
            }
            ctx.frame(&mut screen, &mut app);
            assert_eq!(app.0.editor.buffer.selected_text(), if line_idx == 0 { "" } else { "Target" });
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Windows 组合键只执行一次操作，不额外剪切选区或往正文插入制表空格。
    #[cfg(windows)]
    #[test]
    fn windows_editor_shortcuts_preserve_text() {
        let mut app = test_app();
        let mut ctx = cpui::Context::new(cpui::Theme::light());
        let mut screen = cpui::Offscreen::new(960.0, 600.0, 1.0).unwrap();
        app.new_document_now();
        app.editor.buffer.insert_text("甲");
        app.new_document_now();
        app.editor.buffer.insert_text("乙");
        app.editor.buffer.set_selection(0, "乙".len());
        for _ in 0..3 {
            ctx.frame(&mut screen, &mut app);
        }
        ctx.input.push_shortcut(Shortcut::command('x').shift());
        ctx.frame(&mut screen, &mut app);
        assert_eq!(app.editor.buffer.text(), "~~乙~~");
        let cycle = Shortcut::new(Key::Tab).ctrl();
        for (shortcut, expected) in [(cycle, "甲"), (cycle.shift(), "~~乙~~")] {
            ctx.frame(&mut screen, &mut app);
            ctx.input.push_shortcut(shortcut);
            ctx.frame(&mut screen, &mut app);
            assert_eq!(app.editor.buffer.text(), expected);
        }
        ctx.input.push_shortcut(Shortcut::command('h'));
        ctx.frame(&mut screen, &mut app);
        assert!(app.find.open && app.find.replace_open);
    }

    /// 在最小窗口中点击实际菜单，检查切换语言及失焦后的格式、插入命令。
    #[cfg(windows)]
    #[test]
    fn windows_menu_edits_the_current_document() {
        use cpui::accesskit::Role;
        use crate::i18n::Locale;

        let mut app = test_app();
        app.config.locale = Locale::ZhCn;
        let mut ctx = cpui::Context::new(cpui::Theme::light());
        let mut screen = cpui::Offscreen::new(680.0, 460.0, 1.0).unwrap();
        ctx.frame(&mut screen, &mut app);
        for label in ["主菜单", "English", "Main Menu", "New Document", "Main Menu", "Format", "Bold", "Main Menu", "Insert", "Table", "Main Menu", "Help", "Welcome Screen"] {
            let tree = ctx.accessibility();
            let role = if matches!(label, "主菜单" | "Main Menu") { Role::Button } else { Role::MenuItem };
            let node = tree.nodes.iter().find(|(_, node)| node.label() == Some(label) && node.role() == role).unwrap_or_else(|| panic!("未找到菜单项 {label}"));
            let bounds = node.1.bounds().unwrap();
            assert!(bounds.x0 >= 0.0 && bounds.y0 >= 0.0 && bounds.x1 <= 680.0 && bounds.y1 <= 460.0, "{label}");
            ctx.input.pointer = Some((((bounds.x0 + bounds.x1) / 2.0) as f32, ((bounds.y0 + bounds.y1) / 2.0) as f32));
            ctx.input.pressed = true;
            ctx.input.down = true;
            ctx.frame(&mut screen, &mut app);
            ctx.input.released = true;
            ctx.input.down = false;
            ctx.frame(&mut screen, &mut app);
            ctx.frame(&mut screen, &mut app);
            if matches!(label, "Bold" | "Table") {
                assert!(app.editor.is_focused());
            }
            match label {
                "English" => assert_eq!(app.config.locale, Locale::En),
                "New Document" => assert_eq!(app.view, AppView::Editor),
                "Bold" => assert!(app.editor.buffer.text().contains("**")),
                "Table" => assert!(app.editor.buffer.text().contains("Item")),
                "Welcome Screen" => assert_eq!(app.view, AppView::Welcome),
                _ => {}
            }
        }
    }

    /// 导出弹窗在最小窗口（680x460）下完整可见、2x2 选项等宽对齐无抖动、取消回滚改动且弹窗互斥。
    #[test]
    fn export_dialog_fits_min_window_rolls_back_cancel_and_stays_exclusive() {
        use cpui::accesskit::Role;
        use crate::i18n::Locale;

        let mut app = test_app();
        app.new_document_now();
        app.config.appearance = AppearanceMode::Dark;
        app.config.export.theme_choice = ExportThemeChoice::FollowCurrent;
        app.config.export.include_toc = false;

        let mut ctx = cpui::Context::new(cpui::Theme::dark());
        let mut screen = cpui::Offscreen::new(680.0, 460.0, 1.0).unwrap();

        for (locale, cancel_lbl, export_lbl, toc_lbl, fm_lbl) in [
            (Locale::ZhCn, "取消", "导出 PDF…", "目录页 TOC", "文档属性"),
            (Locale::En, "Cancel", "Export PDF…", "Table of Contents", "Frontmatter"),
        ] {
            app.config.locale = locale;
            app.export_dialog.settings = app.config.export.clone();
            app.export_dialog.settings.format = ExportFormat::Pdf;
            app.export_dialog.trigger = true;
            ctx.frame(&mut screen, &mut app);
            ctx.frame(&mut screen, &mut app);

            let tree = ctx.accessibility();
            let find_btn = |label: &str| {
                tree.nodes
                    .iter()
                    .find(|(_, n)| n.role() == Role::Button && n.label() == Some(label))
                    .and_then(|(_, n)| n.bounds())
                    .unwrap_or_else(|| panic!("missing button '{label}' in {locale:?}"))
            };

            let cancel_b = find_btn(cancel_lbl);
            let export_b = find_btn(export_lbl);
            for (name, b) in [(cancel_lbl, cancel_b), (export_lbl, export_b)] {
                assert!(
                    b.x0 >= 0.0 && b.x1 <= 680.0 && b.y0 >= 0.0 && b.y1 <= 460.0,
                    "button '{name}' out of 680x460 viewport: {b:?}"
                );
            }

            // Equal-width 2-column toggle chips: left and right widths match closely.
            let toc_b = find_btn(toc_lbl);
            let fm_b = find_btn(fm_lbl);
            assert!(
                ((toc_b.x1 - toc_b.x0) - (fm_b.x1 - fm_b.x0)).abs() < 2.0,
                "toggle chips should have equal widths: toc={toc_b:?}, fm={fm_b:?}"
            );

            // Toggle TOC chip via click: right chip x0 must not shift horizontally!
            ctx.input.pointer = Some((((toc_b.x0 + toc_b.x1) / 2.0) as f32, ((toc_b.y0 + toc_b.y1) / 2.0) as f32));
            ctx.input.pressed = true;
            ctx.input.down = true;
            ctx.frame(&mut screen, &mut app);
            ctx.input.released = true;
            ctx.input.down = false;
            ctx.frame(&mut screen, &mut app);
            assert!(app.export_dialog.settings.include_toc);

            let tree_after = ctx.accessibility();
            let fm_after = tree_after
                .nodes
                .iter()
                .find(|(_, n)| n.role() == Role::Button && n.label() == Some(fm_lbl))
                .and_then(|(_, n)| n.bounds())
                .unwrap();
            assert!(
                (fm_after.x0 - fm_b.x0).abs() < 1.0,
                "toggling left chip must not shift right chip: before={fm_b:?}, after={fm_after:?}"
            );

            // Clicking Cancel (fired on release) even if Enter is pressed on the same frame must NOT confirm export.
            ctx.input.pointer = Some((((cancel_b.x0 + cancel_b.x1) / 2.0) as f32, ((cancel_b.y0 + cancel_b.y1) / 2.0) as f32));
            ctx.input.pressed = true;
            ctx.input.down = true;
            ctx.frame(&mut screen, &mut app);
            ctx.input.released = true;
            ctx.input.down = false;
            ctx.input.push_key(Key::Enter);
            ctx.frame(&mut screen, &mut app);
            assert!(
                app.pending_export.is_none(),
                "Cancel click + Enter must not trigger export confirmation"
            );
            assert!(!app.config.export.include_toc);
        }

        // Re-opening via OpenExportDialog command must roll back cancelled changes from config.export.
        struct Dispatch(VellirApp, Option<Command>);
        impl App for Dispatch {
            fn ui(&mut self, ui: &mut Ui<'_>) {
                if let Some(cmd) = self.1.take() {
                    self.0.dispatch(cmd, ui);
                }
                self.0.ui(ui);
            }
        }
        app.export_dialog.settings.include_toc = true;
        let mut runner = Dispatch(app, Some(Command::OpenExportDialog(ExportFormat::Pdf)));
        ctx.frame(&mut screen, &mut runner);
        ctx.frame(&mut screen, &mut runner);
        assert!(!runner.0.export_dialog.settings.include_toc);

        // Opening Quick Open while export_dialog is open must close export_dialog (no stacking).
        runner.0.quick_open.open();
        ctx.frame(&mut screen, &mut runner);
        ctx.frame(&mut screen, &mut runner);
        let tree = ctx.accessibility();
        assert!(
            !tree
                .nodes
                .iter()
                .any(|(_, n)| n.role() == Role::Button && n.label() == Some("Export PDF…")),
            "export_dialog should be closed when quick_open opens"
        );
    }

    /// 静默检查失败和已是最新时不打扰用户，忽略版本仅屏蔽静默弹窗，手动检查仍弹窗并可记录忽略。
    #[test]
    fn update_check_distinguishes_silent_vs_manual_and_skip_persists() {
        use cpui::accesskit::Role;
        use crate::i18n::Locale;
        use crate::update::{UpdateCheckError, UpdateCheckResult};

        let mut app = test_app();
        app.config.locale = Locale::ZhCn;

        // Silent failure and silent UpToDate must stay completely quiet.
        app.apply_update_result(UpdateCheckResult {
            manual: false,
            outcome: Err(UpdateCheckError::Network),
        });
        assert!(app.status_notice.is_none());
        assert!(app.update_dialog.latest_version.is_none());

        app.apply_update_result(UpdateCheckResult {
            manual: false,
            outcome: Ok(UpdateCheckOutcome::UpToDate),
        });
        assert!(app.status_notice.is_none());
        assert!(app.config.last_update_check_secs > 0);

        // Manual UpToDate and manual failure surface clear notices.
        app.apply_update_result(UpdateCheckResult {
            manual: true,
            outcome: Ok(UpdateCheckOutcome::UpToDate),
        });
        assert_eq!(app.status_notice.as_ref().map(|n| n.kind), Some(NoticeKind::Success));

        app.apply_update_result(UpdateCheckResult {
            manual: true,
            outcome: Err(UpdateCheckError::Network),
        });
        assert_eq!(app.status_notice.as_ref().map(|n| n.kind), Some(NoticeKind::Error));

        // Silent update available opens modal; clicking "忽略此版本" records skipped_update_version.
        app.apply_update_result(UpdateCheckResult {
            manual: false,
            outcome: Ok(UpdateCheckOutcome::UpdateAvailable {
                latest: "9.9.9".to_owned(),
                release: None,
            }),
        });
        assert_eq!(app.update_dialog.latest_version.as_deref(), Some("9.9.9"));

        let mut ctx = cpui::Context::new(cpui::Theme::light());
        let mut screen = cpui::Offscreen::new(680.0, 460.0, 1.0).unwrap();
        ctx.frame(&mut screen, &mut app);
        ctx.frame(&mut screen, &mut app);

        let tree = ctx.accessibility();
        for label in ["GitHub 下载", "官网下载", "忽略此版本", "稍后提醒"] {
            let b = tree
                .nodes
                .iter()
                .find(|(_, n)| n.role() == Role::Button && n.label() == Some(label))
                .and_then(|(_, n)| n.bounds())
                .unwrap_or_else(|| panic!("missing button '{label}' in update dialog"));
            assert!(
                b.x0 >= 0.0 && b.x1 <= 680.0 && b.y0 >= 0.0 && b.y1 <= 460.0,
                "button '{label}' out of 680x460 viewport: {b:?}"
            );
        }
        let skip_b = tree
            .nodes
            .iter()
            .find(|(_, n)| n.role() == Role::Button && n.label() == Some("忽略此版本"))
            .and_then(|(_, n)| n.bounds())
            .expect("missing skip button in update dialog");

        ctx.input.pointer = Some((((skip_b.x0 + skip_b.x1) / 2.0) as f32, ((skip_b.y0 + skip_b.y1) / 2.0) as f32));
        ctx.input.pressed = true;
        ctx.input.down = true;
        ctx.frame(&mut screen, &mut app);
        ctx.input.released = true;
        ctx.input.down = false;
        ctx.frame(&mut screen, &mut app);
        assert_eq!(app.config.skipped_update_version.as_deref(), Some("9.9.9"));
        assert!(app.update_dialog.latest_version.is_none());

        // Subsequent silent check for the same skipped version stays quiet.
        app.apply_update_result(UpdateCheckResult {
            manual: false,
            outcome: Ok(UpdateCheckOutcome::UpdateAvailable {
                latest: "9.9.9".to_owned(),
                release: None,
            }),
        });
        assert!(app.update_dialog.latest_version.is_none());

        // Manual check still surfaces the update even if previously skipped.
        app.apply_update_result(UpdateCheckResult {
            manual: true,
            outcome: Ok(UpdateCheckOutcome::UpdateAvailable {
                latest: "9.9.9".to_owned(),
                release: None,
            }),
        });
        assert_eq!(app.update_dialog.latest_version.as_deref(), Some("9.9.9"));
    }

    /// 切换标签期间文件长度变化，即使时间戳不变也必须阻止直接保存。
    #[test]
    fn inactive_file_with_same_timestamp_keeps_disk_changes() {
        let dir = std::env::temp_dir().join(format!("vellir-stamp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("note.md");
        std::fs::write(&path, "原文").unwrap();
        let mut app = test_app();
        assert!(app.open_file_path(path.clone()));
        let (time, _) = app.active_session().unwrap().last_known_stamp.unwrap();
        app.editor.buffer.insert_text("本地");
        app.new_document_now();
        std::fs::write(&path, "外部更新的正文").unwrap();
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(time).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), time);
        app.mount_tab(0);
        assert!(app.active_session().unwrap().external_conflict);
        assert_eq!(app.editor.buffer.text(), "本地原文");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "外部更新的正文");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// 即时预览按文本选区范围区分整篇替换、单格粘贴和多行表格粘贴。
    #[test]
    fn paste_respects_selection_and_table_boundaries() {
        let doc = "文档开头\n\n| 姓名 | 金额 |\n| --- | --- |\n| 张三 | 500 |";
        let mut ctx = cpui::Context::new(cpui::Theme::light());
        let mut screen = cpui::Offscreen::new(680.0, 460.0, 1.0).unwrap();
        let mut app = test_app();
        app.new_document_now();
        for (paste, all, expected) in [
            ("第一行\n第二行", true, "第一行\n第二行".to_owned()),
            ("保留|竖线", true, "保留|竖线".to_owned()),
            ("小王\n", false, doc.replace("张三", "小王")),
            ("小王\r\n", false, doc.replace("张三", "小王")),
            ("小王\r", false, doc.replace("张三", "小王")),
            ("小王|李四\n", false, doc.replace("张三", "小王\\|李四")),
            ("小王\t100\n李四\t200\n", false, doc.replace("张三 | 500", "小王 | 100 |\n| 李四 | 200")),
        ] {
            app.editor.load_text(doc);
            ctx.frame(&mut screen, &mut app);
            ctx.frame(&mut screen, &mut app);
            if all {
                ctx.input.push_key(Key::SelectAll);
                ctx.frame(&mut screen, &mut app);
                assert_eq!(app.editor.buffer.selected_text(), doc);
            } else {
                let pos = doc.find("张三").unwrap();
                app.editor.buffer.set_selection(pos, pos + "张三".len());
            }
            ctx.input.text.push_str(paste);
            ctx.input.shortcuts.push(Shortcut::command('v'));
            ctx.frame(&mut screen, &mut app);
            assert_eq!(app.editor.buffer.text(), expected, "{paste:?}");
            assert!(app.editor.buffer.undo());
            assert_eq!(app.editor.buffer.text(), doc);
        }

        // 文末为表格时，全选后按 Enter 应替换为换行、按 Tab 应缩进选中行，不能误操作表格。
        app.editor.load_text(doc);
        ctx.frame(&mut screen, &mut app);
        ctx.frame(&mut screen, &mut app);
        ctx.input.push_key(Key::SelectAll);
        ctx.frame(&mut screen, &mut app);
        ctx.input.push_key(Key::Enter);
        ctx.frame(&mut screen, &mut app);
        assert_eq!(app.editor.buffer.text(), "\n");

        app.editor.load_text(doc);
        ctx.frame(&mut screen, &mut app);
        ctx.frame(&mut screen, &mut app);
        ctx.input.push_key(Key::SelectAll);
        ctx.frame(&mut screen, &mut app);
        ctx.input.push_key(Key::Tab);
        ctx.frame(&mut screen, &mut app);
        assert!(app.editor.buffer.text().starts_with("  文档开头\n"));

        // 单个单元格内选中文本后按 Tab 仍可连续跳转到下一格。
        app.editor.load_text(doc);
        app.editor.request_focus();
        ctx.frame(&mut screen, &mut app);
        ctx.frame(&mut screen, &mut app);
        let pos = doc.find("张三").unwrap();
        app.editor.buffer.set_selection(pos, pos + "张三".len());
        ctx.input.push_key(Key::Tab);
        ctx.frame(&mut screen, &mut app);
        assert_eq!(app.editor.buffer.selected_text(), "500");
    }

    /// 重启安装遇到未保存的文稿必须等待确认，取消后仍可从菜单恢复并保存再重启。
    #[test]
    fn update_restart_can_be_cancelled_before_saving() {
        use cpui::accesskit::Role;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("文稿.md");
        std::fs::write(&path, "正文").unwrap();
        let mut app = test_app();
        app.config.locale = crate::i18n::Locale::ZhCn;
        assert!(app.open_file_path(path.clone()));
        app.editor.buffer.insert_text("改动");
        let edited = app.editor.buffer.text();
        app.update_dialog.open("999.0.0".to_owned());
        app.update_dialog.phase = UpdatePhase::Ready;
        app.prepared_update = Some(PreparedUpdate::for_dialog_test());
        let mut ctx = cpui::Context::new(cpui::Theme::light());
        let mut screen = cpui::Offscreen::new(680.0, 460.0, 1.0).unwrap();
        // 在同一窗口中依次点击安装和保存对话框的按钮。
        let mut click = |app: &mut VellirApp, label: &str| {
            ctx.frame(&mut screen, app);
            ctx.frame(&mut screen, app);
            let tree = ctx.accessibility();
            let rect = tree.nodes.iter().find(|(_, node)| node.role() == Role::Button && node.label() == Some(label)).and_then(|(_, node)| node.bounds()).unwrap_or_else(|| panic!("未找到按钮 {label}"));
            ctx.input.pointer = Some(((rect.x0 + rect.x1) as f32 * 0.5, (rect.y0 + rect.y1) as f32 * 0.5));
            ctx.input.pressed = true;
            ctx.input.down = true;
            ctx.frame(&mut screen, app);
            ctx.input.released = true;
            ctx.input.down = false;
            ctx.frame(&mut screen, app);
        };
        click(&mut app, "重启并安装");
        assert!(matches!(app.pending_action, Some(PendingAction::Quit { install: true, .. })));
        click(&mut app, "取消");
        assert!(app.pending_action.is_none());
        assert!(app.restart.take().is_none());
        assert!(app.editor.buffer.is_dirty());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "正文");
        app.start_manual_update_check(cpui::Waker::new(|| {}));
        assert!(app.update_job.is_none());
        click(&mut app, "重启并安装");
        click(&mut app, "保存");
        assert_eq!(app.restart.take().unwrap().paths, [dir.path().to_owned(), path.clone()]);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), edited);
    }

    /// Ready 状态忽略版本会释放已下载包，取消确认弹窗当帧即重绘挂起的更新弹窗。
    #[test]
    fn ready_update_can_be_skipped_and_deferred_trigger_repaints_after_confirm_cancel() {
        use cpui::accesskit::Role;

        let mut app = test_app();
        app.config.locale = crate::i18n::Locale::ZhCn;
        app.update_dialog.open("999.0.0".to_owned());
        app.update_dialog.phase = UpdatePhase::Ready;
        app.prepared_update = Some(PreparedUpdate::for_dialog_test());
        let mut ctx = cpui::Context::new(cpui::Theme::light());
        let mut screen = cpui::Offscreen::new(680.0, 460.0, 1.0).unwrap();
        let click = |ctx: &mut cpui::Context, screen: &mut cpui::Offscreen, app: &mut VellirApp, label: &str| {
            ctx.frame(screen, app);
            ctx.frame(screen, app);
            let tree = ctx.accessibility();
            let rect = tree.nodes.iter().find(|(_, node)| node.role() == Role::Button && node.label() == Some(label)).and_then(|(_, node)| node.bounds()).unwrap_or_else(|| panic!("未找到按钮 {label}"));
            ctx.input.pointer = Some(((rect.x0 + rect.x1) as f32 * 0.5, (rect.y0 + rect.y1) as f32 * 0.5));
            ctx.input.pressed = true;
            ctx.input.down = true;
            ctx.frame(screen, app);
            ctx.input.released = true;
            ctx.input.down = false;
            ctx.frame(screen, app);
        };

        // 1. Ready 状态下点「忽略此版本」释放已下载包并持久化跳过版本。
        click(&mut ctx, &mut screen, &mut app, "忽略此版本");
        assert!(app.prepared_update.is_none());
        assert!(app.update_dialog.latest_version.is_none());
        assert_eq!(app.config.skipped_update_version.as_deref(), Some("999.0.0"));

        // 2. 确认弹窗打开期间更新弹窗被挂起；取消确认弹窗后立即触发重绘并弹出更新弹窗。
        app.editor.buffer.insert_text("草稿");
        app.open_unsaved_dialog = true;
        ctx.frame(&mut screen, &mut app);
        ctx.frame(&mut screen, &mut app);
        app.update_dialog.open("999.1.0".to_owned());
        ctx.frame(&mut screen, &mut app);
        assert!(app.update_dialog.trigger);
        click(&mut ctx, &mut screen, &mut app, "取消");
        ctx.frame(&mut screen, &mut app);
        assert!(!app.update_dialog.trigger);
        let tree = ctx.accessibility();
        assert!(tree.nodes.iter().any(|(_, n)| n.role() == Role::Button && n.label() == Some("官网下载")));
    }

    /// 逐次对照全量查找，覆盖大小写展开、拆行、合行、空行、末行以及跨行查询。
    #[test]
    fn edited_find_matches_agree_with_full_scan() {
        let mut app = test_app();
        app.new_document_now();
        app.find.open = true;
        for (query, sensitive) in [("ab", true), ("ab", false), ("i\u{307}", false), ("ab\n", false)] {
            app.editor.load_text("abİ\n\nAb\nİab");
            app.find.query = query.to_owned();
            app.find.case_sensitive = sensitive;
            app.refresh_find_matches(false);
            for (line, replacement) in [(1, "abİ"), (2, "ab\nAB"), (3, ""), (0, "İ\nab"), (5, "ab"), (5, "")] {
                let range = app.editor.buffer.line_content_byte_range(line);
                app.editor.buffer.set_selection(range.start, range.end);
                if replacement.is_empty() {
                    app.editor.buffer.delete_selection();
                } else {
                    app.editor.buffer.insert_text(replacement);
                }
                let caret = app.editor.buffer.caret();
                app.refresh_find_matches(false);
                assert_eq!(app.editor.buffer.caret(), caret);
                assert_eq!(&*app.find.matches, app.editor.buffer.find_matches(query, sensitive));
            }
            app.editor.buffer.set_caret(app.editor.buffer.line_content_byte_range(2).start, false);
            app.editor.buffer.backspace();
            app.refresh_find_matches(false);
            assert_eq!(&*app.find.matches, app.editor.buffer.find_matches(query, sensitive));
            assert!(app.editor.buffer.undo());
            app.refresh_find_matches(false);
            assert_eq!(&*app.find.matches, app.editor.buffer.find_matches(query, sensitive));
        }
    }

    /// 全部替换必须使用最新文稿的命中，撤销后再次查找也要恢复原偏移。
    #[test]
    fn replace_all_refreshes_before_reusing_cached_ranges() {
        let mut app = test_app();
        app.new_document_now();
        app.editor.load_text("ab\nAB\n末尾");
        app.open_find_bar(true);
        app.find.query = "ab".to_owned();
        app.find.replace_query = "文".to_owned();
        app.refresh_find_matches(false);
        app.editor.buffer.insert_text("前缀ab");
        app.replace_all_matches();
        assert_eq!(app.editor.buffer.text(), "前缀文文\n文\n末尾");
        assert!(app.find.matches.is_empty());
        assert!(app.editor.buffer.undo());
        app.refresh_find_matches(false);
        assert_eq!(&*app.find.matches, app.editor.buffer.find_matches("ab", false));
    }

    /// 窗口最小时所有偏好页都居中显示，且保留各模式下的代码主题。
    #[test]
    fn preferences_centered_at_min_window_and_remember_per_mode_code_themes() {
        use cpui::accesskit::Role;

        let mut app = test_app();
        app.config.locale = crate::i18n::Locale::ZhCn;
        app.config.appearance = AppearanceMode::Light;
        app.config.light_theme = ThemeKey::Builtin(BuiltinTheme::Paper);
        app.config.dark_theme = ThemeKey::Builtin(BuiltinTheme::Graphite);
        app.config.light_code_theme =
            CodeThemeKey::Builtin(crate::theme::BuiltinCodeTheme::AtomOneDark);
        app.config.dark_code_theme =
            CodeThemeKey::Builtin(crate::theme::BuiltinCodeTheme::Dracula);

        let mut ctx = cpui::Context::new(cpui::Theme::light());
        let mut screen = cpui::Offscreen::new(680.0, 460.0, 1.0).unwrap();

        for locale in [crate::i18n::Locale::ZhCn, crate::i18n::Locale::En] {
            app.config.locale = locale;
            for section in [
                crate::ui::preferences::PreferencesSection::General,
                crate::ui::preferences::PreferencesSection::Appearance,
                crate::ui::preferences::PreferencesSection::Editor,
                crate::ui::preferences::PreferencesSection::Export,
                crate::ui::preferences::PreferencesSection::Shortcuts,
                crate::ui::preferences::PreferencesSection::Images,
            ] {
                app.preferences.section = section;
                app.preferences.open(&app.config.image_folder);
                app.preferences.update_status = UpdateStatus::Failed;
                ctx.frame(&mut screen, &mut app);
                ctx.frame(&mut screen, &mut app);
                let tree = ctx.accessibility();
                let dlg = tree
                    .nodes
                    .iter()
                    .find(|(_, n)| n.role() == Role::Dialog)
                    .and_then(|(_, n)| n.bounds())
                    .expect("preferences dialog open");
                assert!(dlg.x0 > 0.0 && dlg.x1 < 680.0 && dlg.y0 > 0.0 && dlg.y1 < 460.0);
                assert!((dlg.x0 + dlg.x1 - 680.0).abs() < 2.0);
                // 弹窗负责模态交互，实际的宽面板用两侧控件检查居中和可见范围。
                let done = tree.nodes.iter().find(|(_, node)| node.role() == Role::Button && node.label() == Some(locale.strings().preferences_done)).and_then(|(_, node)| node.bounds()).unwrap();
                assert!(done.y0 > 360.0 && done.y1 < 460.0, "{locale:?}/{section:?}: {done:?}");
                let mut bottom = 0.0;
                for label in locale.strings().preferences_sections {
                    let item = tree.nodes.iter().find(|(_, node)| node.role() == Role::Link && node.label() == Some(label)).and_then(|(_, node)| node.bounds()).expect("分类可见");
                    assert!(item.x0 > 0.0 && item.x1 < 340.0 && item.y0 >= bottom && item.y1 < done.y0, "{locale:?}/{label}: {item:?}");
                    assert!(done.x1 < 680.0 && done.x1 - item.x0 > 560.0 && (done.x1 + item.x0 - 680.0).abs() < 16.0);
                    bottom = item.y1;
                }
                let failure = tree.nodes.iter().find(|(_, node)| node.value().or(node.label()) == Some(locale.strings().notice_update_check_failed)).and_then(|(_, node)| node.bounds());
                if section == crate::ui::preferences::PreferencesSection::General {
                    let failure = failure.expect("通用页显示更新结果");
                    assert!(failure.x0 > 176.0 && failure.y1 < done.y0, "{locale:?}: {failure:?}");
                } else {
                    assert!(failure.is_none());
                }
                // CPUI 打开动画会从中心下方 8 像素处淡入。
                assert!(((dlg.y0 + dlg.y1) * 0.5 - 230.0).abs() <= 8.5, "{locale:?}/{section:?}: {dlg:?}");
            }
        }

        // Light mode resolves Paper + Atom One Dark; switching to Dark mode resolves Graphite + Dracula.
        let light_spec = app.themes.resolve_active_with_code(
            &app.config.light_theme,
            &app.config.dark_theme,
            &app.config.light_code_theme,
            &app.config.dark_code_theme,
            AppearanceMode::Light,
            false,
        );
        assert!(!light_spec.ui.is_dark());
        assert_eq!(light_spec.code, crate::theme::atom_one_dark_palette());

        let dark_spec = app.themes.resolve_active_with_code(
            &app.config.light_theme,
            &app.config.dark_theme,
            &app.config.light_code_theme,
            &app.config.dark_code_theme,
            AppearanceMode::Dark,
            true,
        );
        assert!(dark_spec.ui.is_dark());
        assert_eq!(dark_spec.code, crate::theme::dracula_palette());
    }

    /// 已安装主题可以直接选用，无法解析的同名导入不能破坏原文件或当前注册表。
    #[test]
    fn theme_import_preserves_installed_files_on_failure() {
        let dir = tempfile::tempdir().unwrap();
        let themes = dir.path().join("themes");
        let mut app = test_app();
        for (file, command) in [
            ("my.theme", Command::SelectTheme(ThemeKey::Custom("my".to_owned()))),
            ("my.code-theme", Command::SelectCodeTheme(CodeThemeKey::Custom("my".to_owned()))),
        ] {
            let src = dir.path().join(file);
            let dst = themes.join(file);
            let original = "name = 自定义\n";
            std::fs::write(&src, original).unwrap();
            assert_eq!(app.import_theme_file(&src, &themes).unwrap(), command);
            assert_eq!(app.import_theme_file(&dst, &themes).unwrap(), command);
            let before = app.theme_rev;
            for bytes in [b"unknown = none".as_slice(), b"\xff\xfe"] {
                std::fs::write(&src, bytes).unwrap();
                assert_eq!(app.import_theme_file(&src, &themes).unwrap_err().kind(), std::io::ErrorKind::InvalidData);
                assert_eq!(std::fs::read_to_string(&dst).unwrap(), original);
                assert_eq!(app.theme_rev, before);
            }
        }
    }

    #[test]
    fn debounced_auto_save_and_external_conflict_protection() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("auto.md");
        std::fs::write(&path, "initial").unwrap();

        let mut app = test_app();
        app.config.auto_save = true;
        assert!(app.open_file_path(path.clone()));

        // Edit document: schedules a debounced deadline without writing immediately.
        app.editor.buffer.insert_text(" edited");
        app.sync_document_edits();
        assert_eq!(app.auto_save.deadlines.len(), 1);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "initial");

        // Trigger auto-save once debounce expires: saves quietly and clears dirty state.
        assert!(app.auto_save_active_if_eligible());
        assert!(!app.editor.buffer.is_dirty());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), " editedinitial");

        // Simulate external disk modification with different size/mtime while local buffer is dirty.
        app.editor.buffer.insert_text(" local");
        app.sync_document_edits();
        std::fs::write(&path, "external overwrite with much longer content").unwrap();
        assert!(!app.auto_save_active_if_eligible());
        assert!(app.active_session().unwrap().external_conflict);
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "external overwrite with much longer content"
        );
    }

    #[test]
    fn save_on_tab_switch_saves_dirty_file_backed_tab_only() {
        let dir = tempfile::tempdir().unwrap();
        let f1 = dir.path().join("one.md");
        let f2 = dir.path().join("two.md");
        std::fs::write(&f1, "one").unwrap();
        std::fs::write(&f2, "two").unwrap();

        let mut app = test_app();
        app.config.save_on_tab_switch = true;
        assert!(app.open_file_path(f1.clone()));
        assert!(app.open_file_path(f2.clone()));

        // Edit f2 and switch back to f1 -> f2 should be saved automatically.
        app.editor.buffer.insert_text(" updated");
        assert!(app.editor.buffer.is_dirty());
        let tab1_id = app.tabs.get(0).unwrap().id;
        app.switch_tab_by_id(tab1_id);
        assert_eq!(std::fs::read_to_string(&f2).unwrap(), " updatedtwo");
        assert!(!app.tabs.is_dirty(1, &app.editor.buffer));

        // Untitled dirty tab must remain untouched on switch (no bogus disk path).
        app.new_document_now();
        app.editor.buffer.insert_text("draft");
        assert!(app.editor.buffer.is_dirty());
        app.switch_tab_by_id(tab1_id);
        assert!(app.tabs.is_dirty(2, &app.editor.buffer));
    }

    #[test]
    fn startup_restore_session_reopens_workspace_and_files() {
        let dir = tempfile::tempdir().unwrap();
        let f1 = dir.path().join("first.md");
        let f2 = dir.path().join("second.md");
        let missing = dir.path().join("deleted.md");
        std::fs::write(&f1, "# First").unwrap();
        std::fs::write(&f2, "# Second").unwrap();

        let cfg = AppConfig {
            startup_behavior: StartupBehavior::RestoreSession,
            last_workspace: Some(dir.path().to_path_buf()),
            last_open_files: vec![f1.clone(), missing, f2.clone()],
            last_active_file: Some(f1.clone()),
            ..AppConfig::default()
        };
        let app = VellirApp::with_config_and_paths(cfg.clone(), ThemeRegistry::new(), vec![]);
        assert_eq!(app.workspace.root.as_deref(), Some(dir.path()));
        assert_eq!(app.tabs.len(), 2);
        assert_eq!(app.active_file_path(), Some(&f1));
        assert!(app.config.recent_files.is_empty(), "session restore must not mutate recent_files");
        assert!(!app.editor.buffer.is_dirty());
        assert_eq!(app.editor.buffer.text_for_save(), "# First");

        // Explicit CLI path takes precedence over RestoreSession.
        let cli_app = VellirApp::with_config_and_paths(cfg, ThemeRegistry::new(), vec![f2.clone()]);
        assert_eq!(cli_app.tabs.len(), 1);
        assert_eq!(cli_app.active_file_path(), Some(&f2));

        // Welcome startup mode does not populate or persist session paths.
        let mut welcome_app = test_app();
        assert!(welcome_app.open_file_path(f1));
        assert!(welcome_app.config.last_workspace.is_none());
        assert!(welcome_app.config.last_open_files.is_empty());
        assert!(welcome_app.config.last_active_file.is_none());
    }

    #[test]
    fn close_requested_flushes_eligible_auto_save_without_nag_but_protects_untitled() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("flush.md");
        std::fs::write(&path, "old").unwrap();

        let mut app = test_app();
        app.config.auto_save = true;
        assert!(app.open_file_path(path.clone()));
        app.editor.buffer.insert_text("new ");
        assert!(app.editor.buffer.is_dirty());

        // File-backed conflict-free dirty doc auto-saves cleanly on quit.
        assert!(app.close_requested(Window::MAIN));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new old");

        // Untitled dirty draft still prompts before quitting.
        app.new_document_now();
        app.editor.buffer.insert_text("unsaved draft");
        assert!(!app.close_requested(Window::MAIN));
        assert!(app.open_unsaved_dialog);
    }

    #[test]
    fn image_link_style_formatting_markdown_and_wikilink() {
        let mut editor = EditorView::new("", crate::i18n::Locale::ZhCn);
        editor.set_image_preferences("assets", crate::config::ImageLinkStyle::Markdown);
        assert_eq!(
            editor.format_image_snippet("assets/vellir-1.png", false),
            "![](assets/vellir-1.png)\n"
        );
        assert_eq!(
            editor.format_image_snippet("assets/my pic (1).png", true),
            "\n![](<assets/my pic (1).png>)\n"
        );

        editor.set_image_preferences("assets", crate::config::ImageLinkStyle::WikiLink);
        assert_eq!(
            editor.format_image_snippet("assets/vellir-1.png", false),
            "![[vellir-1.png]]\n"
        );

        editor.set_image_preferences("custom/pics", crate::config::ImageLinkStyle::WikiLink);
        assert_eq!(
            editor.format_image_snippet("custom/pics/vellir-2.png", false),
            "![[custom/pics/vellir-2.png]]\n"
        );
    }

    /// 同一时间戳和长度不足以证明文件内容未被外部程序改写。
    #[test]
    fn auto_save_protects_same_stamp_same_length_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("note.md");
        std::fs::write(&path, "old").unwrap();
        let mut app = test_app();
        app.open_file_path(path.clone());
        let stamp = app.active_session().unwrap().last_known_stamp.unwrap();
        app.editor.buffer.insert_text("local ");
        std::fs::write(&path, "new").unwrap();
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(stamp.0).unwrap();
        assert_eq!(crate::workspace::read_file_stamp(&path), Some(stamp));
        assert!(!app.auto_save_active_if_eligible());
        assert!(app.active_session().unwrap().external_conflict);
        assert!(app.editor.buffer.is_dirty());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    /// 切换标签不提前触发定时保存，到期后只保存原标签的内容。
    #[test]
    fn delayed_save_follows_stashed_tab_and_preserves_crlf() {
        use std::time::{Duration, Instant};

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("note.md");
        std::fs::write(&path, "first\r\nsecond").unwrap();
        let mut app = test_app();
        app.config.auto_save = true;
        app.open_file_path(path.clone());
        app.editor.buffer.insert_text("edited ");
        app.sync_document_edits();
        app.new_document_now();
        app.editor.buffer.insert_text("draft");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "first\r\nsecond");
        app.auto_save.deadlines.front_mut().unwrap().1 = Instant::now();
        let mut ctx = cpui::Context::new(cpui::Theme::light());
        let mut screen = cpui::Offscreen::new(680.0, 460.0, 1.0).unwrap();
        let limit = Instant::now() + Duration::from_secs(5);
        while app.tabs.is_dirty(0, &app.editor.buffer) {
            ctx.frame(&mut screen, &mut app);
            assert!(Instant::now() < limit);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "edited first\r\nsecond");
        assert_eq!(app.editor.buffer.text(), "draft");
        assert!(app.editor.buffer.is_dirty());
    }

    /// 跨标签的历史导航和普通切换遵循同一项离开时保存设置。
    #[test]
    fn history_navigation_honors_save_on_switch() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("note.md");
        std::fs::write(&path, "note").unwrap();
        let mut app = test_app();
        app.config.save_on_tab_switch = true;
        app.open_guide_now();
        let origin = app.jump_location();
        app.open_file_path(path.clone());
        app.record_jump(origin);
        app.editor.buffer.insert_text("edited ");
        app.navigate(false);
        assert_eq!(app.tabs.active_index(), Some(0));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "edited note");
    }

    /// 分类独立滚动，切换后保留目录草稿，点击完成时应用目录。
    #[test]
    fn preferences_keep_draft_and_apply_on_done() {
        use crate::ui::preferences::PreferencesSection;
        use cpui::accesskit::Role;

        let mut app = test_app();
        app.config.locale = crate::i18n::Locale::ZhCn;
        app.preferences.section = PreferencesSection::Images;
        app.preferences.open(&app.config.image_folder);
        app.preferences.image_folder_draft = "media/photos".into();
        let mut ctx = cpui::Context::new(cpui::Theme::light());
        let mut screen = cpui::Offscreen::new(680.0, 460.0, 1.0).unwrap();
        ctx.frame(&mut screen, &mut app);
        ctx.frame(&mut screen, &mut app);
        for label in ["快捷键", "通用", "完成"] {
            if label == "通用" {
                assert_eq!(app.preferences.section, PreferencesSection::Shortcuts);
                ctx.input.pointer = Some((340.0, 260.0));
                ctx.input.scroll = 1200.0;
            }
            ctx.frame(&mut screen, &mut app);
            ctx.frame(&mut screen, &mut app);
            let tree = ctx.accessibility();
            if label == "完成" {
                let startup = tree.nodes.iter().find(|(_, node)| node.label() == Some("打开欢迎页")).and_then(|(_, node)| node.bounds()).unwrap();
                let nav = tree.nodes.iter().find(|(_, node)| node.role() == Role::Link && node.label() == Some("通用") && node.aria_current().is_some()).and_then(|(_, node)| node.bounds()).unwrap();
                assert!(startup.x0 > nav.x1 && startup.y1 > nav.y0 && startup.y0 < nav.y1, "切换后首行应在通用分类右侧可见，首行 {startup:?}，分类 {nav:?}");
            }
            let bounds = tree.nodes.iter()
                .find(|(_, node)| node.label() == Some(label) && matches!(node.role(), Role::Link | Role::Button))
                .and_then(|(_, node)| node.bounds()).unwrap();
            ctx.input.pointer = Some((((bounds.x0 + bounds.x1) * 0.5) as f32, ((bounds.y0 + bounds.y1) * 0.5) as f32));
            ctx.input.pressed = true;
            ctx.input.down = true;
            ctx.frame(&mut screen, &mut app);
            ctx.input.down = false;
            ctx.input.released = true;
            ctx.frame(&mut screen, &mut app);
        }
        assert_eq!(app.preferences.section, PreferencesSection::General);
        assert_eq!(app.config.image_folder, "media/photos");
    }

    /// 从偏好设置手动检查更新时，直接展示结果或切换到新版本弹窗。
    #[test]
    fn preferences_show_manual_update_result() {
        use crate::update::{UpdateCheckError, UpdateCheckResult};
        let mut app = test_app();
        let mut ctx = cpui::Context::new(cpui::Theme::light());
        let mut screen = cpui::Offscreen::new(680.0, 460.0, 1.0).unwrap();
        app.preferences.open(&app.config.image_folder);
        ctx.frame(&mut screen, &mut app);
        app.preferences.update_status = UpdateStatus::Checking;
        app.apply_update_result(UpdateCheckResult { manual: true, outcome: Ok(UpdateCheckOutcome::UpToDate) });
        assert_eq!(app.preferences.update_status, UpdateStatus::Current);
        app.preferences.update_status = UpdateStatus::Checking;
        app.apply_update_result(UpdateCheckResult { manual: true, outcome: Err(UpdateCheckError::Network) });
        assert_eq!(app.preferences.update_status, UpdateStatus::Failed);
        app.preferences.update_status = UpdateStatus::Checking;
        app.apply_update_result(UpdateCheckResult {
            manual: true,
            outcome: Ok(UpdateCheckOutcome::UpdateAvailable { latest: "9.9.9".into(), release: None }),
        });
        ctx.frame(&mut screen, &mut app);
        ctx.frame(&mut screen, &mut app);
        assert!(!app.update_dialog.trigger);
        assert_eq!(app.preferences.update_status, UpdateStatus::Idle);
        assert!(ctx.accessibility().nodes.iter().any(|(_, node)| node.value().or(node.label()) == Some(app.config.locale.strings().update_available)));
    }

    /// 混合明暗主题时，按名称点击卡片应切换到对应主题，动画结束后停止重绘。
    #[test]
    fn preferences_custom_theme_selection_settles() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("day.theme"), "name = Day\nbase = paper").unwrap();
        std::fs::write(dir.path().join("night.theme"), "name = Night\nbase = graphite").unwrap();
        let mut app = test_app();
        assert_eq!(app.themes.reload_custom_themes(dir.path()), 2);
        app.config.appearance = AppearanceMode::Light;
        app.preferences.section = crate::ui::preferences::PreferencesSection::Appearance;
        app.preferences.open(&app.config.image_folder);
        let mut ctx = cpui::Context::new(cpui::Theme::light());
        let mut screen = cpui::Offscreen::new(900.0, 640.0, 1.0).unwrap();
        let start = std::time::Instant::now();
        for step in 0..20 {
            ctx.input.time = Some(start + std::time::Duration::from_millis(step * 100));
            if step == 8 {
                let label = ctx.accessibility().nodes.iter().find(|(_, node)| node.value().or(node.label()) == Some("Night")).and_then(|(_, node)| node.bounds()).expect("自定义主题名称可见");
                ctx.input.pointer = Some((((label.x0 + label.x1) * 0.5) as f32, ((label.y0 + label.y1) * 0.5) as f32));
                ctx.input.pressed = true;
                ctx.input.down = true;
            } else if step == 9 {
                ctx.input.down = false;
                ctx.input.released = true;
            }
            ctx.frame(&mut screen, &mut app);
        }
        assert_eq!(app.config.dark_theme, ThemeKey::Custom("night".into()));
        assert!(app.active_spec.ui.is_dark());
        ctx.input.time = Some(start + std::time::Duration::from_secs(2));
        let frame = ctx.frame(&mut screen, &mut app);
        assert!(!frame.repaint && frame.damaged == 0.0);
    }
}
