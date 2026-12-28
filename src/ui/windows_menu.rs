//! Windows 工具栏主菜单。菜单关闭时仅绘制入口，所有动作走已有命令分发。

use cpui::{IconName, Shortcut, Ui};

use super::shell::ToolbarProps;
use crate::command::Command;
use crate::i18n::Locale;
use crate::session::AppView;
use crate::update::UpdateCheckInterval;

/// 按当前文稿状态显示可用操作，欢迎页也能直接打开文稿和切换语言。
pub(super) fn show(ui: &mut Ui<'_>, props: &ToolbarProps<'_>, out: &mut Vec<Command>) {
    let zh = props.locale == Locale::ZhCn;
    let title = if zh { "主菜单" } else { "Main Menu" };
    let trigger = ui.button("").icon(IconName::Menu).ghost().small().aria_label(title).tooltip(title).response();
    ui.dropdown_menu(&trigger).children(|ui| {
        let s = props.locale.strings();
        let editing = props.view == AppView::Editor;
        item(ui, out, s.welcome_new_doc, IconName::FilePlus, Some(Shortcut::command('n')), Command::NewDocument);
        item(ui, out, s.welcome_open_file, IconName::FileOpen, Some(Shortcut::command('o')), Command::OpenFileDialog);
        item(ui, out, s.welcome_open_folder, IconName::Folders, Some(Shortcut::command('o').shift()), Command::OpenFolderDialog);
        item(ui, out, if zh { "快速打开…" } else { "Quick Open…" }, IconName::FileSearch, Some(Shortcut::command('p')), Command::OpenQuickOpen);
        if editing {
            ui.menu_separator();
            item(ui, out, s.btn_save, IconName::Save, Some(Shortcut::command('s')), Command::Save);
            item(ui, out, s.btn_save_as, IconName::File, Some(Shortcut::command('s').shift()), Command::SaveAs);
            ui.submenu(if zh { "导出" } else { "Export" }).icon(IconName::Download).children(|ui| {
                item(ui, out, if zh { "导出 PDF…" } else { "Export PDF…" }, IconName::FileText, Some(Shortcut::command('p').shift()), Command::OpenExportDialog(crate::export::ExportFormat::Pdf));
                item(ui, out, if zh { "导出独立 HTML…" } else { "Export Standalone HTML…" }, IconName::FileCode, Some(Shortcut::command('e').shift()), Command::OpenExportDialog(crate::export::ExportFormat::Html));
            });
        }
        if props.can_show_sidebar {
            ui.menu_separator();
            ui.submenu(s.tab_search).icon(IconName::Search).children(|ui| {
                if editing {
                    item(ui, out, if zh { "文内查找" } else { "Find in File" }, IconName::Search, Some(Shortcut::command('f')), Command::OpenFind { replace: false });
                    item(ui, out, if zh { "查找与替换" } else { "Find and Replace" }, IconName::Replace, Some(Shortcut::command('h')), Command::OpenFind { replace: true });
                }
                item(ui, out, if zh { "工作区搜索" } else { "Search in Workspace" }, IconName::FileSearch, Some(Shortcut::command('g').shift()), Command::OpenWorkspaceSearch);
            });
        }
        if editing {
            ui.submenu(if zh { "格式" } else { "Format" }).icon(IconName::Format).children(|ui| {
                ui.submenu(if zh { "段落" } else { "Paragraph" }).icon(IconName::Hash).children(|ui| {
                    let labels = if zh {
                        ["正文", "一级标题", "二级标题", "三级标题", "四级标题", "五级标题", "六级标题"]
                    } else {
                        ["Paragraph", "Heading 1", "Heading 2", "Heading 3", "Heading 4", "Heading 5", "Heading 6"]
                    };
                    for (level, label) in (0u8..).zip(labels) {
                        if ui.menu_item(label).shortcut(Shortcut::command(char::from(b'0' + level))).clicked() {
                            out.push(Command::SetHeading(level));
                        }
                    }
                });
                item(ui, out, if zh { "加粗" } else { "Bold" }, IconName::Bold, Some(Shortcut::command('b')), Command::FormatWrap("**"));
                item(ui, out, if zh { "斜体" } else { "Italic" }, IconName::Italic, Some(Shortcut::command('i')), Command::FormatWrap("*"));
                item(ui, out, if zh { "行内代码" } else { "Inline Code" }, IconName::Code, Some(Shortcut::command('e')), Command::FormatWrap("`"));
                item(ui, out, if zh { "删除线" } else { "Strikethrough" }, IconName::Strikethrough, Some(Shortcut::command('x').shift()), Command::FormatWrap("~~"));
                item(ui, out, if zh { "高亮标记" } else { "Highlight" }, IconName::Highlight, None, Command::FormatWrap("=="));
            });
            ui.submenu(if zh { "插入" } else { "Insert" }).icon(IconName::Plus).children(|ui| {
                let table = if zh { "| 项目 | 说明 |\n| --- | --- |\n| 内容 | 内容 |" } else { "| Item | Description |\n| --- | --- |\n| Text | Text |" };
                let callout = if zh { "> [!NOTE] 提示\n> 正文" } else { "> [!NOTE] Note\n> Text" };
                item(ui, out, if zh { "链接" } else { "Link" }, IconName::Link, Some(Shortcut::command('k')), Command::InsertLink);
                item(ui, out, if zh { "表格" } else { "Table" }, IconName::Table, None, Command::InsertBlock(table));
                item(ui, out, if zh { "公式" } else { "Math Block" }, IconName::Sigma, None, Command::InsertBlock("$$\nx^2 + y^2 = r^2\n$$"));
                item(ui, out, if zh { "提示块" } else { "Callout" }, IconName::Callout, None, Command::InsertBlock(callout));
            });
            ui.submenu(if zh { "视图" } else { "View" }).icon(IconName::Eye).children(|ui| {
                if ui.menu_item(if zh { "后退" } else { "Back" }).icon(IconName::ArrowLeft).shortcut(Shortcut::command('[')).disabled(!props.can_go_back).clicked() {
                    out.push(Command::NavigateBack);
                }
                if ui.menu_item(if zh { "前进" } else { "Forward" }).icon(IconName::ArrowRight).shortcut(Shortcut::command(']')).disabled(!props.can_go_forward).clicked() {
                    out.push(Command::NavigateForward);
                }
                item(ui, out, s.all_tabs_title, IconName::Layers, Some(Shortcut::command('\\').shift()), Command::OpenAllTabs);
                ui.menu_separator();
                item(ui, out, if zh { "放大" } else { "Zoom In" }, IconName::ZoomIn, Some(Shortcut::command('=')), Command::ZoomIn);
                item(ui, out, if zh { "缩小" } else { "Zoom Out" }, IconName::ZoomOut, Some(Shortcut::command('-')), Command::ZoomOut);
                item(ui, out, if zh { "恢复字号" } else { "Reset Zoom" }, IconName::Type, Some(Shortcut::command('0').alt()), Command::ZoomReset);
                item(ui, out, s.appearance_title, IconName::Palette, Some(Shortcut::command(',')), Command::OpenAppearancePanel);
            });
        }
        ui.menu_separator();
        ui.submenu(if zh { "帮助" } else { "Help" }).icon(IconName::Help).children(|ui| {
            if editing {
                item(ui, out, if zh { "返回欢迎页" } else { "Welcome Screen" }, IconName::Home, None, Command::OpenWelcome);
            }
            item(ui, out, s.welcome_open_guide, IconName::Bookmark, None, Command::OpenGuide);
            ui.menu_separator();
            item(ui, out, s.menu_check_updates, IconName::Refresh, None, Command::CheckForUpdates);
            ui.submenu(s.menu_auto_check_updates).icon(IconName::History).children(|ui| {
                for (interval, label) in [
                    (UpdateCheckInterval::Off, s.update_interval_off),
                    (UpdateCheckInterval::Daily, s.update_interval_daily),
                    (UpdateCheckInterval::Weekly, s.update_interval_weekly),
                ] {
                    if ui.menu_item(label).checked(props.update_check == interval).clicked() {
                        out.push(Command::SetUpdateCheckInterval(interval));
                    }
                }
            });
        });
        item(ui, out, if zh { "English" } else { "简体中文" }, IconName::Globe, None, Command::ToggleLocale);
    });
}

/// 快捷键只在菜单项中显示，按键处理由应用统一完成，避免命令重复执行。
fn item(ui: &mut Ui<'_>, out: &mut Vec<Command>, label: &str, icon: IconName, shortcut: Option<Shortcut>, command: Command) {
    let mut item = ui.menu_item(label).icon(icon);
    if let Some(shortcut) = shortcut {
        item = item.shortcut(shortcut);
    }
    if item.clicked() {
        out.push(command);
    }
}
