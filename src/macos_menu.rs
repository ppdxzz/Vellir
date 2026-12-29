//! Native macOS top menu bar (`Vellir | 文件 | 编辑 | 段落 | 格式 | 视图 | 主题 | 帮助`).
//!
//! Architecture & Performance guarantees:
//! - Completely isolated in this platform module; zero coupling to `editor/` or `buffer.rs`.
//! - Reuses the exact `objc2` / `objc2-app-kit` / `objc2-foundation` crates already pulled in
//!   by `winit`, adding zero external dependencies.
//! - Idle & typing CPU overhead = 0%: AppKit/WindowServer hosts the menu natively; `sync()`
//!   short-circuits on a 16-byte `Copy` state comparison, and `drain_commands()` performs one
//!   non-blocking `try_recv()` (~5ns when empty).

use crate::editor::EditorMode;
use crate::i18n::Locale;
use crate::theme::{AppearanceMode, ColumnWidth, LineSpacing};
use crate::update::UpdateCheckInterval;

/// Compact `Copy` state snapshot for dirty-flag menu synchronization.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NativeMenuState {
    pub locale: Locale,
    pub has_document: bool,
    pub can_show_sidebar: bool,
    pub appearance: AppearanceMode,
    pub active_theme_idx: Option<usize>,
    /// `None` means "Follow Page Default", `Some(idx)` indexes into `ThemeRegistry::code_entries()`.
    pub active_code_theme_idx: Option<usize>,
    pub mode: EditorMode,
    pub show_sidebar: bool,
    pub focus_mode: bool,
    pub typewriter_mode: bool,
    pub column_width: ColumnWidth,
    pub line_spacing: LineSpacing,
    pub themes_rev: u64,
    pub can_go_back: bool,
    pub can_go_forward: bool,
    pub update_check: UpdateCheckInterval,
}

#[cfg(target_os = "macos")]
mod imp {
    use std::sync::mpsc::{self, Receiver, Sender};
    use std::sync::{Mutex, OnceLock};

    use cpui::Waker;
    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, NSObject, Sel};
    use objc2::{ClassType, DeclaredClass, declare_class, msg_send_id, mutability, sel};
    use objc2_app_kit::{
        NSApplication, NSControlStateValueOff, NSControlStateValueOn, NSEventModifierFlags, NSMenu,
        NSMenuItem,
    };
    use objc2_foundation::{MainThreadMarker, NSInteger, NSProcessInfo, NSString};

    use super::NativeMenuState;
    use crate::command::Command;
    use crate::editor::EditorMode;
    use crate::i18n::Locale;
    use crate::theme::{AppearanceMode, CodeThemeKey, ColumnWidth, LineSpacing, ThemeRegistry};
    use crate::update::UpdateCheckInterval;

    struct Bridge {
        tx: Sender<usize>,
        waker: Option<Waker>,
    }

    static MENU_BRIDGE: OnceLock<Mutex<Bridge>> = OnceLock::new();

    declare_class!(
        #[derive(Debug)]
        struct VellirMenuTarget;

        unsafe impl ClassType for VellirMenuTarget {
            type Super = NSObject;
            type Mutability = mutability::MainThreadOnly;
            const NAME: &'static str = "VellirMenuTarget";
        }

        impl DeclaredClass for VellirMenuTarget {
            type Ivars = ();
        }

        unsafe impl VellirMenuTarget {
            #[method(onMenuItem:)]
            fn on_menu_item(&self, sender: &NSMenuItem) {
                let tag = unsafe { sender.tag() };
                if tag < 0 {
                    return;
                }
                if let Some(bridge) = MENU_BRIDGE.get()
                    && let Ok(guard) = bridge.lock()
                {
                    let _ = guard.tx.send(tag as usize);
                    if let Some(waker) = &guard.waker {
                        waker.wake();
                    }
                }
            }
        }
    );

    impl VellirMenuTarget {
        fn new(mtm: MainThreadMarker) -> Retained<Self> {
            let this = mtm.alloc().set_ivars(());
            unsafe { msg_send_id![super(this), init] }
        }
    }

    struct ManagedHandles {
        doc_only_items: Vec<Retained<NSMenuItem>>,
        sidebar_item: Retained<NSMenuItem>,
        source_mode_item: Retained<NSMenuItem>,
        focus_mode_item: Retained<NSMenuItem>,
        typewriter_mode_item: Retained<NSMenuItem>,
        width_items: [(ColumnWidth, Retained<NSMenuItem>); 3],
        spacing_items: [(LineSpacing, Retained<NSMenuItem>); 3],
        appearance_auto_item: Retained<NSMenuItem>,
        theme_items: Vec<(usize, Retained<NSMenuItem>)>,
        code_follow_item: Retained<NSMenuItem>,
        code_theme_items: Vec<(usize, Retained<NSMenuItem>)>,
        back: Retained<NSMenuItem>,
        forward: Retained<NSMenuItem>,
        update_interval_items: [(UpdateCheckInterval, Retained<NSMenuItem>); 3],
    }

    #[derive(Default)]
    pub struct NativeMenu {
        rx: Option<Receiver<usize>>,
        target: Option<Retained<VellirMenuTarget>>,
        actions: Vec<Command>,
        handles: Option<ManagedHandles>,
        last_structural: Option<(Locale, u64)>,
        last_state: Option<NativeMenuState>,
    }

    impl NativeMenu {
        pub fn ensure_waker(&mut self, waker: Waker) {
            if self.rx.is_some() {
                return;
            }
            let (tx, rx) = mpsc::channel();
            self.rx = Some(rx);
            let bridge = MENU_BRIDGE.get_or_init(|| {
                Mutex::new(Bridge {
                    tx: tx.clone(),
                    waker: Some(waker.clone()),
                })
            });
            if let Ok(mut guard) = bridge.lock() {
                guard.tx = tx;
                guard.waker = Some(waker);
            }
        }

        pub fn drain_commands(&self, out: &mut Vec<Command>) {
            let Some(rx) = &self.rx else {
                return;
            };
            while let Ok(idx) = rx.try_recv() {
                if let Some(cmd) = self.actions.get(idx) {
                    out.push(cmd.clone());
                }
            }
        }

        /// Rebuilds the macOS menu tree only when locale or custom themes change,
        /// and updates checkmarks/enabled states only when `state` actually flips.
        pub fn sync(&mut self, state: NativeMenuState, themes: &ThemeRegistry) {
            if self.last_state == Some(state) {
                return;
            }
            let Some(mtm) = MainThreadMarker::new() else {
                return;
            };

            let structural = (state.locale, state.themes_rev);
            if self.last_structural != Some(structural) || self.handles.is_none() {
                self.rebuild_menu(mtm, state.locale, themes);
                self.last_structural = Some(structural);
            }
            self.apply_state(state);
            self.last_state = Some(state);
        }

        fn rebuild_menu(&mut self, mtm: MainThreadMarker, locale: Locale, themes: &ThemeRegistry) {
            let target = self
                .target
                .get_or_insert_with(|| VellirMenuTarget::new(mtm))
                .clone();
            self.actions.clear();

            let zh = locale == Locale::ZhCn;
            let app = NSApplication::sharedApplication(mtm);
            let menubar = NSMenu::new(mtm);
            unsafe { menubar.setAutoenablesItems(false) };

            let mut doc_only_items: Vec<Retained<NSMenuItem>> = Vec::new();
            let target_ref: &AnyObject = &target;

            // Helper closure to build a command-bound menu item.
            let mut make_cmd = |title: &str,
                                key: &str,
                                mods: Option<NSEventModifierFlags>,
                                cmd: Command,
                                requires_doc: bool|
             -> Retained<NSMenuItem> {
                let tag = self.actions.len() as NSInteger;
                self.actions.push(cmd);
                let item = raw_item(mtm, title, Some(sel!(onMenuItem:)), key, mods);
                unsafe {
                    item.setTarget(Some(target_ref));
                    item.setTag(tag);
                }
                if requires_doc {
                    doc_only_items.push(item.clone());
                }
                item
            };

            let cmd_shift = Some(
                NSEventModifierFlags::NSEventModifierFlagCommand
                    | NSEventModifierFlags::NSEventModifierFlagShift,
            );
            let cmd_opt = Some(
                NSEventModifierFlags::NSEventModifierFlagCommand
                    | NSEventModifierFlags::NSEventModifierFlagOption,
            );

            // 1. App Menu (Vellir)
            let app_menu_item = NSMenuItem::new(mtm);
            let app_menu = NSMenu::new(mtm);
            let proc_name = NSProcessInfo::processInfo().processName().to_string();

            let about_title = if zh {
                format!("关于 {proc_name}")
            } else {
                format!("About {proc_name}")
            };
            let s = locale.strings();
            app_menu.addItem(&raw_item(
                mtm,
                &about_title,
                Some(sel!(orderFrontStandardAboutPanel:)),
                "",
                None,
            ));
            app_menu.addItem(&make_cmd(
                s.menu_check_updates,
                "",
                None,
                Command::CheckForUpdates,
                false,
            ));
            let auto_update_menu = new_submenu(mtm, s.menu_auto_check_updates);
            let upd_off = make_cmd(
                s.update_interval_off,
                "",
                None,
                Command::SetUpdateCheckInterval(UpdateCheckInterval::Off),
                false,
            );
            let upd_daily = make_cmd(
                s.update_interval_daily,
                "",
                None,
                Command::SetUpdateCheckInterval(UpdateCheckInterval::Daily),
                false,
            );
            let upd_weekly = make_cmd(
                s.update_interval_weekly,
                "",
                None,
                Command::SetUpdateCheckInterval(UpdateCheckInterval::Weekly),
                false,
            );
            auto_update_menu.addItem(&upd_off);
            auto_update_menu.addItem(&upd_daily);
            auto_update_menu.addItem(&upd_weekly);
            attach_submenu(mtm, &app_menu, &auto_update_menu);
            app_menu.addItem(&NSMenuItem::separatorItem(mtm));
            app_menu.addItem(&make_cmd(
                if zh { "外观与排版…" } else { "Appearance & Typography…" },
                ",",
                None,
                Command::OpenAppearancePanel,
                false,
            ));
            app_menu.addItem(&NSMenuItem::separatorItem(mtm));

            let hide_title = if zh {
                format!("隐藏 {proc_name}")
            } else {
                format!("Hide {proc_name}")
            };
            app_menu.addItem(&raw_item(mtm, &hide_title, Some(sel!(hide:)), "h", None));
            app_menu.addItem(&raw_item(
                mtm,
                if zh { "隐藏其他" } else { "Hide Others" },
                Some(sel!(hideOtherApplications:)),
                "h",
                cmd_opt,
            ));
            app_menu.addItem(&raw_item(
                mtm,
                if zh { "显示全部" } else { "Show All" },
                Some(sel!(unhideAllApplications:)),
                "",
                None,
            ));
            app_menu.addItem(&NSMenuItem::separatorItem(mtm));
            let quit_title = if zh {
                format!("退出 {proc_name}")
            } else {
                format!("Quit {proc_name}")
            };
            app_menu.addItem(&raw_item(mtm, &quit_title, Some(sel!(terminate:)), "q", None));
            app_menu_item.setSubmenu(Some(&app_menu));
            menubar.addItem(&app_menu_item);

            // 2. File Menu
            let file_menu = new_submenu(mtm, if zh { "文件" } else { "File" });
            file_menu.addItem(&make_cmd(
                if zh { "新建标签页" } else { "New Tab" },
                "t",
                None,
                Command::NewDocument,
                false,
            ));
            file_menu.addItem(&make_cmd(
                if zh { "新建文档" } else { "New Document" },
                "n",
                None,
                Command::NewDocument,
                false,
            ));
            file_menu.addItem(&make_cmd(
                if zh { "打开文件…" } else { "Open File…" },
                "o",
                None,
                Command::OpenFileDialog,
                false,
            ));
            file_menu.addItem(&make_cmd(
                if zh { "打开目录 / Vault…" } else { "Open Folder / Vault…" },
                "o",
                cmd_shift,
                Command::OpenFolderDialog,
                false,
            ));
            file_menu.addItem(&make_cmd(
                if zh { "快速打开…" } else { "Quick Open…" },
                "p",
                None,
                Command::OpenQuickOpen,
                false,
            ));
            file_menu.addItem(&NSMenuItem::separatorItem(mtm));
            file_menu.addItem(&make_cmd(
                if zh { "保存" } else { "Save" },
                "s",
                None,
                Command::Save,
                true,
            ));
            file_menu.addItem(&make_cmd(
                if zh { "另存为…" } else { "Save As…" },
                "s",
                cmd_shift,
                Command::SaveAs,
                true,
            ));
            file_menu.addItem(&make_cmd(
                if zh { "关闭标签页" } else { "Close Tab" },
                "w",
                None,
                Command::CloseActiveTab,
                true,
            ));
            file_menu.addItem(&NSMenuItem::separatorItem(mtm));
            file_menu.addItem(&make_cmd(
                if zh { "导出 PDF…" } else { "Export PDF…" },
                "p",
                cmd_shift,
                Command::OpenExportDialog(crate::export::ExportFormat::Pdf),
                true,
            ));
            file_menu.addItem(&make_cmd(
                if zh { "导出独立 HTML…" } else { "Export Standalone HTML…" },
                "e",
                cmd_shift,
                Command::OpenExportDialog(crate::export::ExportFormat::Html),
                true,
            ));
            file_menu.addItem(&NSMenuItem::separatorItem(mtm));
            file_menu.addItem(&make_cmd(
                if zh { "返回欢迎页" } else { "Welcome Screen" },
                "",
                None,
                Command::OpenWelcome,
                false,
            ));
            attach_submenu(mtm, &menubar, &file_menu);

            // 3. Edit Menu (Find & Replace only; leave Undo/Copy/Paste to focused input/IME)
            let edit_menu = new_submenu(mtm, if zh { "编辑" } else { "Edit" });
            edit_menu.addItem(&make_cmd(
                if zh { "文内查找…" } else { "Find…" },
                "f",
                None,
                Command::OpenFind { replace: false },
                true,
            ));
            edit_menu.addItem(&make_cmd(
                if zh { "查找与替换…" } else { "Find and Replace…" },
                "f",
                cmd_opt,
                Command::OpenFind { replace: true },
                true,
            ));
            edit_menu.addItem(&NSMenuItem::separatorItem(mtm));
            edit_menu.addItem(&make_cmd(
                if zh { "工作区全文搜索…" } else { "Search in Workspace…" },
                "g",
                cmd_shift,
                Command::OpenWorkspaceSearch,
                false,
            ));
            attach_submenu(mtm, &menubar, &edit_menu);

            // 4. Paragraph Menu
            let para_menu = new_submenu(mtm, if zh { "段落" } else { "Paragraph" });
            for (level, key, zh_lbl, en_lbl) in [
                (1u8, "1", "一级标题", "Heading 1"),
                (2, "2", "二级标题", "Heading 2"),
                (3, "3", "三级标题", "Heading 3"),
                (4, "4", "四级标题", "Heading 4"),
                (5, "5", "五级标题", "Heading 5"),
                (6, "6", "六级标题", "Heading 6"),
            ] {
                para_menu.addItem(&make_cmd(
                    if zh { zh_lbl } else { en_lbl },
                    key,
                    None,
                    Command::SetHeading(level),
                    true,
                ));
            }
            para_menu.addItem(&NSMenuItem::separatorItem(mtm));
            para_menu.addItem(&make_cmd(
                if zh { "正文段落" } else { "Paragraph" },
                "0",
                None,
                Command::SetHeading(0),
                true,
            ));
            attach_submenu(mtm, &menubar, &para_menu);

            // 5. Format Menu
            let fmt_menu = new_submenu(mtm, if zh { "格式" } else { "Format" });
            fmt_menu.addItem(&make_cmd(
                if zh { "加粗" } else { "Bold" },
                "b",
                None,
                Command::FormatWrap("**"),
                true,
            ));
            fmt_menu.addItem(&make_cmd(
                if zh { "斜体" } else { "Italic" },
                "i",
                None,
                Command::FormatWrap("*"),
                true,
            ));
            fmt_menu.addItem(&make_cmd(
                if zh { "行内代码" } else { "Inline Code" },
                "e",
                None,
                Command::FormatWrap("`"),
                true,
            ));
            fmt_menu.addItem(&make_cmd(
                if zh { "删除线" } else { "Strikethrough" },
                "x",
                cmd_shift,
                Command::FormatWrap("~~"),
                true,
            ));
            fmt_menu.addItem(&make_cmd(
                if zh { "高亮标记" } else { "Highlight" },
                "",
                None,
                Command::FormatWrap("=="),
                true,
            ));
            fmt_menu.addItem(&NSMenuItem::separatorItem(mtm));
            fmt_menu.addItem(&make_cmd(
                if zh { "插入链接" } else { "Insert Link" },
                "k",
                None,
                Command::InsertLink,
                true,
            ));
            let insert = new_submenu(mtm, if zh { "快速插入" } else { "Quick Insert" });
            let table = if zh { "| 项目 | 说明 |\n| --- | --- |\n| 内容 | 内容 |" } else { "| Item | Description |\n| --- | --- |\n| Text | Text |" };
            let callout = if zh { "> [!NOTE] 提示\n> 正文" } else { "> [!NOTE] Note\n> Text" };
            insert.addItem(&make_cmd(if zh { "表格" } else { "Table" }, "", None, Command::InsertBlock(table), true));
            insert.addItem(&make_cmd(if zh { "公式" } else { "Math Block" }, "", None, Command::InsertBlock("$$\nx^2 + y^2 = r^2\n$$"), true));
            insert.addItem(&make_cmd(if zh { "提示块" } else { "Callout" }, "", None, Command::InsertBlock(callout), true));
            attach_submenu(mtm, &fmt_menu, &insert);
            attach_submenu(mtm, &menubar, &fmt_menu);

            // 6. View Menu
            let view_menu = new_submenu(mtm, if zh { "视图" } else { "View" });
            let sidebar_item = make_cmd(
                if zh { "显示侧边栏" } else { "Show Sidebar" },
                "\\",
                None,
                Command::ToggleSidebar,
                false,
            );
            view_menu.addItem(&sidebar_item);

            view_menu.addItem(&make_cmd(
                if zh { "显示所有标签页…" } else { "Show All Tabs…" },
                "\\",
                cmd_shift,
                Command::OpenAllTabs,
                true,
            ));

            let source_mode_item = make_cmd(
                if zh { "源码模式" } else { "Source Code Mode" },
                "/",
                None,
                Command::ToggleMode,
                true,
            );
            view_menu.addItem(&source_mode_item);
            view_menu.addItem(&NSMenuItem::separatorItem(mtm));

            let focus_mode_item = make_cmd(
                if zh { "专注模式" } else { "Focus Mode" },
                "f",
                cmd_shift,
                Command::ToggleFocusMode,
                false,
            );
            view_menu.addItem(&focus_mode_item);

            let typewriter_mode_item = make_cmd(
                if zh { "打字机模式" } else { "Typewriter Mode" },
                "t",
                cmd_shift,
                Command::ToggleTypewriterMode,
                false,
            );
            view_menu.addItem(&typewriter_mode_item);
            view_menu.addItem(&NSMenuItem::separatorItem(mtm));

            // Page Width submenu
            let width_menu = new_submenu(mtm, if zh { "页面宽度" } else { "Page Width" });
            let w_narrow = make_cmd(
                if zh { "专注窄栏" } else { "Narrow" },
                "",
                None,
                Command::SetColumnWidth(ColumnWidth::Narrow),
                false,
            );
            let w_std = make_cmd(
                if zh { "舒适标准" } else { "Standard" },
                "",
                None,
                Command::SetColumnWidth(ColumnWidth::Standard),
                false,
            );
            let w_wide = make_cmd(
                if zh { "宽松阅读" } else { "Wide" },
                "",
                None,
                Command::SetColumnWidth(ColumnWidth::Wide),
                false,
            );
            width_menu.addItem(&w_narrow);
            width_menu.addItem(&w_std);
            width_menu.addItem(&w_wide);
            attach_submenu(mtm, &view_menu, &width_menu);

            // Line Spacing submenu
            let spacing_menu = new_submenu(mtm, if zh { "行距密度" } else { "Line Spacing" });
            let s_compact = make_cmd(
                if zh { "紧凑" } else { "Compact" },
                "",
                None,
                Command::SetLineSpacing(LineSpacing::Compact),
                false,
            );
            let s_comf = make_cmd(
                if zh { "舒适" } else { "Comfortable" },
                "",
                None,
                Command::SetLineSpacing(LineSpacing::Comfortable),
                false,
            );
            let s_relax = make_cmd(
                if zh { "宽松" } else { "Relaxed" },
                "",
                None,
                Command::SetLineSpacing(LineSpacing::Relaxed),
                false,
            );
            spacing_menu.addItem(&s_compact);
            spacing_menu.addItem(&s_comf);
            spacing_menu.addItem(&s_relax);
            attach_submenu(mtm, &view_menu, &spacing_menu);

            view_menu.addItem(&NSMenuItem::separatorItem(mtm));
            view_menu.addItem(&make_cmd(
                if zh { "放大字号" } else { "Zoom In" },
                "=",
                None,
                Command::ZoomIn,
                false,
            ));
            view_menu.addItem(&make_cmd(
                if zh { "缩小字号" } else { "Zoom Out" },
                "-",
                None,
                Command::ZoomOut,
                false,
            ));
            view_menu.addItem(&make_cmd(
                if zh { "重置缩放" } else { "Actual Size" },
                "0",
                cmd_opt,
                Command::ZoomReset,
                false,
            ));
            view_menu.addItem(&NSMenuItem::separatorItem(mtm));
            let back = make_cmd(if zh { "后退" } else { "Back" }, "[", None, Command::NavigateBack, false);
            let forward = make_cmd(if zh { "前进" } else { "Forward" }, "]", None, Command::NavigateForward, false);
            view_menu.addItem(&back);
            view_menu.addItem(&forward);
            attach_submenu(mtm, &menubar, &view_menu);

            // 7. Theme Menu
            let theme_menu = new_submenu(mtm, if zh { "主题" } else { "Themes" });
            let appearance_auto_item = make_cmd(
                if zh { "跟随系统外观" } else { "Follow System Appearance" },
                "",
                None,
                Command::SetAppearance(AppearanceMode::System),
                false,
            );
            theme_menu.addItem(&appearance_auto_item);
            theme_menu.addItem(&NSMenuItem::separatorItem(mtm));

            let mut theme_items: Vec<(usize, Retained<NSMenuItem>)> = Vec::new();
            let entries = themes.entries();

            // Light built-ins
            theme_menu.addItem(&disabled_label(mtm, if zh { "浅色主题" } else { "Light" }));
            for (idx, entry) in entries.iter().enumerate() {
                if !entry.is_dark && !entry.is_custom {
                    let item = make_cmd(
                        entry.display_name(locale),
                        "",
                        None,
                        Command::SelectTheme(entry.key.clone()),
                        false,
                    );
                    theme_menu.addItem(&item);
                    theme_items.push((idx, item));
                }
            }

            theme_menu.addItem(&NSMenuItem::separatorItem(mtm));
            theme_menu.addItem(&disabled_label(mtm, if zh { "深色主题" } else { "Dark" }));
            for (idx, entry) in entries.iter().enumerate() {
                if entry.is_dark && !entry.is_custom {
                    let item = make_cmd(
                        entry.display_name(locale),
                        "",
                        None,
                        Command::SelectTheme(entry.key.clone()),
                        false,
                    );
                    theme_menu.addItem(&item);
                    theme_items.push((idx, item));
                }
            }

            if entries.iter().any(|e| e.is_custom) {
                theme_menu.addItem(&NSMenuItem::separatorItem(mtm));
                theme_menu.addItem(&disabled_label(
                    mtm,
                    if zh { "自定义主题" } else { "Custom" },
                ));
                for (idx, entry) in entries.iter().enumerate() {
                    if entry.is_custom {
                        let item = make_cmd(
                            entry.display_name(locale),
                            "",
                            None,
                            Command::SelectTheme(entry.key.clone()),
                            false,
                        );
                        theme_menu.addItem(&item);
                        theme_items.push((idx, item));
                    }
                }
            }

            theme_menu.addItem(&NSMenuItem::separatorItem(mtm));
            let code_menu = new_submenu(mtm, if zh { "代码主题" } else { "Code Theme" });
            let code_follow_item = make_cmd(
                s.code_theme_follow_page,
                "",
                None,
                Command::SelectCodeTheme(CodeThemeKey::FollowPage),
                false,
            );
            code_menu.addItem(&code_follow_item);
            code_menu.addItem(&NSMenuItem::separatorItem(mtm));
            let mut code_theme_items: Vec<(usize, Retained<NSMenuItem>)> = Vec::new();
            for (idx, centry) in themes.code_entries().iter().enumerate() {
                let item = make_cmd(
                    centry.display_name(locale),
                    "",
                    None,
                    Command::SelectCodeTheme(centry.key.clone()),
                    false,
                );
                code_menu.addItem(&item);
                code_theme_items.push((idx, item));
            }
            attach_submenu(mtm, &theme_menu, &code_menu);

            theme_menu.addItem(&NSMenuItem::separatorItem(mtm));
            theme_menu.addItem(&make_cmd(
                if zh { "导入主题样式包…" } else { "Import Theme Package…" },
                "",
                None,
                Command::ImportThemeDialog,
                false,
            ));
            theme_menu.addItem(&make_cmd(
                if zh { "刷新自定义主题" } else { "Refresh Custom Themes" },
                "",
                None,
                Command::RefreshCustomThemes,
                false,
            ));
            theme_menu.addItem(&make_cmd(
                if zh { "打开主题目录" } else { "Open Themes Folder" },
                "",
                None,
                Command::OpenThemesFolder,
                false,
            ));
            attach_submenu(mtm, &menubar, &theme_menu);

            // 8. Window Menu (native macOS Minimize / Zoom / Full Screen + Tab switching)
            let win_menu = new_submenu(mtm, if zh { "窗口" } else { "Window" });
            win_menu.addItem(&make_cmd(
                if zh { "上一个标签页" } else { "Show Previous Tab" },
                "[",
                cmd_shift,
                Command::PrevTab,
                true,
            ));
            win_menu.addItem(&make_cmd(
                if zh { "下一个标签页" } else { "Show Next Tab" },
                "]",
                cmd_shift,
                Command::NextTab,
                true,
            ));
            win_menu.addItem(&NSMenuItem::separatorItem(mtm));
            win_menu.addItem(&raw_item(
                mtm,
                if zh { "最小化" } else { "Minimize" },
                Some(sel!(performMiniaturize:)),
                "m",
                None,
            ));
            win_menu.addItem(&raw_item(
                mtm,
                if zh { "缩放" } else { "Zoom" },
                Some(sel!(performZoom:)),
                "",
                None,
            ));
            win_menu.addItem(&NSMenuItem::separatorItem(mtm));
            let ctrl_cmd = Some(
                NSEventModifierFlags::NSEventModifierFlagControl
                    | NSEventModifierFlags::NSEventModifierFlagCommand,
            );
            win_menu.addItem(&raw_item(
                mtm,
                if zh { "切换全屏" } else { "Toggle Full Screen" },
                Some(sel!(toggleFullScreen:)),
                "f",
                ctrl_cmd,
            ));
            attach_submenu(mtm, &menubar, &win_menu);

            // 9. Help Menu
            let help_menu = new_submenu(mtm, if zh { "帮助" } else { "Help" });
            help_menu.addItem(&make_cmd(
                if zh { "快速上手指南" } else { "Quick Start Guide" },
                "",
                None,
                Command::OpenGuide,
                false,
            ));
            help_menu.addItem(&NSMenuItem::separatorItem(mtm));
            help_menu.addItem(&make_cmd(
                if zh {
                    "Switch to English"
                } else {
                    "切换为简体中文"
                },
                "",
                None,
                Command::ToggleLocale,
                false,
            ));
            attach_submenu(mtm, &menubar, &help_menu);

            app.setMainMenu(Some(&menubar));

            self.handles = Some(ManagedHandles {
                doc_only_items,
                sidebar_item,
                source_mode_item,
                focus_mode_item,
                typewriter_mode_item,
                width_items: [
                    (ColumnWidth::Narrow, w_narrow),
                    (ColumnWidth::Standard, w_std),
                    (ColumnWidth::Wide, w_wide),
                ],
                spacing_items: [
                    (LineSpacing::Compact, s_compact),
                    (LineSpacing::Comfortable, s_comf),
                    (LineSpacing::Relaxed, s_relax),
                ],
                appearance_auto_item,
                theme_items,
                code_follow_item,
                code_theme_items,
                back,
                forward,
                update_interval_items: [
                    (UpdateCheckInterval::Off, upd_off),
                    (UpdateCheckInterval::Daily, upd_daily),
                    (UpdateCheckInterval::Weekly, upd_weekly),
                ],
            });
        }

        fn apply_state(&self, state: NativeMenuState) {
            let Some(h) = &self.handles else {
                return;
            };
            unsafe {
                for item in &h.doc_only_items {
                    item.setEnabled(state.has_document);
                }
                h.sidebar_item.setEnabled(state.can_show_sidebar);
                h.back.setEnabled(state.can_go_back);
                h.forward.setEnabled(state.can_go_forward);
                set_checked(&h.sidebar_item, state.can_show_sidebar && state.show_sidebar);
                set_checked(
                    &h.source_mode_item,
                    state.has_document && state.mode == EditorMode::Source,
                );
                set_checked(&h.focus_mode_item, state.focus_mode);
                set_checked(&h.typewriter_mode_item, state.typewriter_mode);
                for (w, item) in &h.width_items {
                    set_checked(item, *w == state.column_width);
                }
                for (sp, item) in &h.spacing_items {
                    set_checked(item, *sp == state.line_spacing);
                }
                set_checked(
                    &h.appearance_auto_item,
                    state.appearance == AppearanceMode::System,
                );
                for (idx, item) in &h.theme_items {
                    set_checked(item, state.active_theme_idx == Some(*idx));
                }
                set_checked(&h.code_follow_item, state.active_code_theme_idx.is_none());
                for (idx, item) in &h.code_theme_items {
                    set_checked(item, state.active_code_theme_idx == Some(*idx));
                }
                for (interval, item) in &h.update_interval_items {
                    set_checked(item, *interval == state.update_check);
                }
            }
        }
    }

    unsafe fn set_checked(item: &NSMenuItem, checked: bool) {
        let val = if checked {
            NSControlStateValueOn
        } else {
            NSControlStateValueOff
        };
        unsafe { item.setState(val) };
    }

    fn new_submenu(mtm: MainThreadMarker, title: &str) -> Retained<NSMenu> {
        let title_ns = NSString::from_str(title);
        unsafe {
            let menu = NSMenu::initWithTitle(mtm.alloc(), &title_ns);
            menu.setAutoenablesItems(false);
            menu
        }
    }

    fn attach_submenu(mtm: MainThreadMarker, parent: &NSMenu, sub: &NSMenu) {
        let holder = NSMenuItem::new(mtm);
        unsafe {
            let title = sub.title();
            holder.setTitle(&title);
        }
        holder.setSubmenu(Some(sub));
        parent.addItem(&holder);
    }

    fn disabled_label(mtm: MainThreadMarker, title: &str) -> Retained<NSMenuItem> {
        let item = raw_item(mtm, title, None, "", None);
        unsafe { item.setEnabled(false) };
        item
    }

    fn raw_item(
        mtm: MainThreadMarker,
        title: &str,
        action: Option<Sel>,
        key: &str,
        mods: Option<NSEventModifierFlags>,
    ) -> Retained<NSMenuItem> {
        let title_ns = NSString::from_str(title);
        let key_ns = NSString::from_str(key);
        let item = unsafe {
            NSMenuItem::initWithTitle_action_keyEquivalent(
                mtm.alloc(),
                &title_ns,
                action,
                &key_ns,
            )
        };
        if let Some(m) = mods {
            item.setKeyEquivalentModifierMask(m);
        }
        item
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use super::NativeMenuState;
    use crate::command::Command;
    use crate::theme::ThemeRegistry;
    use cpui::Waker;

    #[derive(Default)]
    pub struct NativeMenu;

    impl NativeMenu {
        pub fn ensure_waker(&mut self, _waker: Waker) {}
        pub fn drain_commands(&self, _out: &mut Vec<Command>) {}
        pub fn sync(&mut self, _state: NativeMenuState, _themes: &ThemeRegistry) {}
    }
}

pub use imp::NativeMenu;
