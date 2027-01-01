//! 居中偏好设置弹窗。共用工具栏的主题控件，通过命令分发设置变更。

use std::borrow::Cow;

use cpui::{IconName, Place, Scrollbar, Ui};

use crate::command::Command;
use crate::config::{
    AppConfig, ImageLinkStyle, LocalePreference, PreferencesSnapshot, StartupBehavior,
    sanitize_image_folder,
};
use crate::export::{
    ExportDialogSettings, ExportThemeChoice, PageMargins, PaperSize, PostExportAction,
};
use crate::i18n::Locale;
use crate::ui::overlays::{
    AppearanceDialogProps, close_other_dialogs, render_appearance_themes_body, truncate_chars,
};
use crate::update::{CURRENT_VERSION, UpdateCheckInterval};

pub const PREFERENCES_DIALOG_ID: &str = "preferences";

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PreferencesSection {
    #[default]
    General,
    Appearance,
    Editor,
    Export,
    Shortcuts,
    Images,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub enum UpdateStatus {
    #[default]
    Idle,
    Checking,
    Current,
    Available,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreferencesDecision {
    None,
    Save,
    Cancel,
}

#[derive(Debug, Default)]
pub struct PreferencesState {
    pub trigger: bool,
    pub section: PreferencesSection,
    pub image_folder_draft: String,
    pub confirm_reset: bool,
    pub update_status: UpdateStatus,
}

impl PreferencesState {
    /// 打开时捕获当前配置快照并初始化草稿，保留上次选中的分类；若已打开则不覆盖初始基准。
    pub fn open(&mut self, config: &mut AppConfig) {
        if !config.begin_preview() {
            return;
        }
        self.sync_image_folder(&config.image_folder);
        self.update_status = UpdateStatus::Idle;
        self.confirm_reset = false;
        self.trigger = true;
    }

    pub fn has_changes(&self, config: &AppConfig) -> bool {
        config.preview_base.as_ref()
            .is_some_and(|snap| !snap.matches_config(config, &self.image_folder_draft))
    }

    pub fn take_snapshot(&mut self, config: &mut AppConfig) -> Option<PreferencesSnapshot> {
        self.trigger = false;
        self.confirm_reset = false;
        config.end_preview()
    }

    /// 预设、保存和重置后同步目录输入框。
    pub fn sync_image_folder(&mut self, current_image_folder: &str) {
        if self.image_folder_draft != current_image_folder {
            self.image_folder_draft.clear();
            self.image_folder_draft.push_str(current_image_folder);
        }
    }
}

pub struct PreferencesProps<'a> {
    pub config: &'a AppConfig,
    pub appearance: &'a AppearanceDialogProps<'a>,
    pub active_theme_label: &'a str,
}

/// 固定侧栏和页头，仅滚动当前分类的设置；返回本帧的保存或取消决策。
pub fn show_preferences_dialog(
    ui: &mut Ui<'_>,
    state: &mut PreferencesState,
    props: &PreferencesProps<'_>,
    out: &mut Vec<Command>,
) -> PreferencesDecision {
    if std::mem::take(&mut state.trigger) {
        close_other_dialogs(ui, Some(PREFERENCES_DIALOG_ID));
        ui.open_dialog(PREFERENCES_DIALOG_ID);
    }

    // CPUI 0.4 的弹窗宽度固定。保留遮罩、焦点和关闭行为，隐藏默认底板，避免淡入时叠出两层边框。
    let theme = ui.theme();
    let clear = theme.surface.alpha(0.0);
    let modal = cpui::Theme { surface: clear, border: clear, shadow: clear, ..theme };
    let action = ui.with_theme(modal, |ui| {
        ui.dialog(PREFERENCES_DIALOG_ID).children(|ui| {
            // 控件与说明文字只在面板内调色，保留当前主题的强调色和前景色搭配。
            let dark = theme.is_dark();
            let controls = cpui::Theme {
                surface: if dark { theme.background.mix(theme.foreground, 0.145) } else { theme.background },
                muted: if dark { theme.muted.mix(theme.background, 0.24) } else { theme.muted },
                muted_foreground: theme.muted_foreground.mix(theme.foreground, if dark { 0.22 } else { 0.30 }),
                secondary: theme.background.mix(theme.accent, if dark { 0.2 } else { 0.12 }),
                secondary_foreground: theme.foreground,
                radius: 7.0,
                radius_sm: 5.0,
                control_height: theme.control_height - 2.0,
                control_height_sm: theme.control_height_sm + 2.0,
                font_size: theme.text_size(14),
                font_size_sm: theme.text_size(12.5),
                ..theme
            };
            ui.with_theme(controls, |ui| render_preferences_panel(ui, state, props, theme.surface, out))
        })
    });

    match action {
        Some(PreferencesDecision::Save) => {
            ui.close_dialog(PREFERENCES_DIALOG_ID);
            PreferencesDecision::Save
        }
        Some(PreferencesDecision::Cancel) => {
            ui.close_dialog(PREFERENCES_DIALOG_ID);
            PreferencesDecision::Cancel
        }
        _ => {
            if ui.dialog_dismissed(PREFERENCES_DIALOG_ID)
                || (props.config.previewing() && !ui.is_dialog_open(PREFERENCES_DIALOG_ID))
            {
                PreferencesDecision::Cancel
            } else {
                PreferencesDecision::None
            }
        }
    }
}

/// 将图片目录输入框中的改动同步到当前预览配置，写盘留待用户点击「保存」。
fn sync_image_folder_preview(state: &mut PreferencesState, current: &str, out: &mut Vec<Command>) {
    if state.image_folder_draft == current
        || out.iter().any(|cmd| matches!(cmd, Command::SetImageFolder(_)))
    {
        return;
    }
    let sanitized = sanitize_image_folder(&state.image_folder_draft);
    if sanitized != current {
        out.push(Command::SetImageFolder(sanitized));
    } else {
        state.sync_image_folder(current);
    }
}

/// 用标题与组间留白区分相关设置。
fn setting_group(ui: &mut Ui<'_>, heading: &str, body: impl FnOnce(&mut Ui<'_>)) {
    ui.column().w_fill().gap(12).children(|ui| {
        let theme = ui.theme();
        ui.heading(heading).text_size(15).font_semibold().text_color(theme.foreground.mix(theme.accent, 0.2));
        body(ui);
    });
}

/// 将选项说明和控件分列对齐。
fn setting_row(
    ui: &mut Ui<'_>,
    title: impl std::fmt::Display,
    desc: Option<&str>,
    control: impl FnOnce(&mut Ui<'_>),
) {
    ui.row().w_fill().items_center().gap(16).children(|ui| {
        ui.column().w_fill().gap(4).children(|ui| {
            ui.text(title);
            if let Some(d) = desc {
                ui.text(d).text_sm().muted();
            }
        });
        control(ui);
    });
}

/// 仅在开关变化时返回用户选择。
fn setting_row_switch(ui: &mut Ui<'_>, title: &str, desc: Option<&str>, value: bool) -> Option<bool> {
    let mut next = value;
    let mut changed = false;
    setting_row(ui, title, desc, |ui| {
        changed = ui.switch(&mut next, "").min_h(if desc.is_some() { 42 } else { 24 }).aria_label(title).changed();
    });
    changed.then_some(next)
}

/// 对齐分段控件和下拉菜单，左侧留给选项说明。
fn setting_choice(
    ui: &mut Ui<'_>,
    title: &str,
    desc: Option<&str>,
    control: impl FnOnce(&mut Ui<'_>),
) {
    setting_row(ui, title, desc, |ui| {
        ui.column().w(266).children(control);
    });
}

/// 显示启动、更新和本地数据设置。
fn render_general_section(
    ui: &mut Ui<'_>,
    state: &mut PreferencesState,
    config: &AppConfig,
    zh: bool,
    out: &mut Vec<Command>,
) {
    let s = config.locale.strings();
    let action_width = (if zh { 104.0 } else { 158.0 }) * ui.theme().text_scale;

    ui.column().w_fill().gap(12).children(|ui| {
        let startup = if zh { "启动时" } else { "On Startup" };
        setting_choice(ui, startup, None, |ui| {
            let mut behavior = config.startup_behavior;
            if ui.segmented(&mut behavior).w_fill().aria_label(startup).children(|g| {
                g.item(StartupBehavior::Welcome, if zh { "打开欢迎页" } else { "Welcome" });
                g.item(StartupBehavior::RestoreSession, if zh { "恢复上次会话" } else { "Restore Session" });
            }) {
                out.push(Command::SetStartupBehavior(behavior));
            }
        });
        let language = if zh { "界面语言" } else { "Language" };
        setting_choice(ui, language, None, |ui| {
            let mut pref = config.locale_pref;
            let languages = [
                (LocalePreference::System, if zh { "跟随系统" } else { "System" }),
                (LocalePreference::ZhCn, "简体中文"),
                (LocalePreference::En, "English"),
            ];
            if ui.select(&mut pref, &languages).w_fill().aria_label(language).changed() {
                out.push(Command::SetLocalePreference(pref));
            }
        });
    });

    setting_group(ui, if zh { "软件更新" } else { "Software Updates" }, |ui| {
        let updates = if zh { s.menu_auto_check_updates } else { "Update Frequency" };
        setting_choice(ui, updates, None, |ui| {
            let mut interval = config.update_check;
            if ui.segmented(&mut interval).w_fill().aria_label(updates).children(|g| {
                g.item(UpdateCheckInterval::Off, s.update_interval_off);
                g.item(UpdateCheckInterval::Daily, if zh { "每天" } else { "Daily" });
                g.item(UpdateCheckInterval::Weekly, if zh { "每周" } else { "Weekly" });
            }) {
                out.push(Command::SetUpdateCheckInterval(interval));
            }
        });
        let checking = state.update_status == UpdateStatus::Checking;
        let status = match state.update_status {
            UpdateStatus::Idle | UpdateStatus::Checking => None,
            UpdateStatus::Current => Some(s.preferences_up_to_date),
            UpdateStatus::Available => Some(s.update_available),
            UpdateStatus::Failed => Some(s.notice_update_check_failed),
        };
        let check_label = if checking {
            if zh { "检查中…" } else { "Checking…" }
        } else {
            s.menu_check_updates.trim_end_matches('…')
        };
        setting_row(ui, format_args!("Vellir {CURRENT_VERSION}"), status, |ui| {
            if ui.button(check_label).icon(IconName::Refresh).outline().small().w(action_width).disabled(checking).clicked() {
                state.update_status = UpdateStatus::Checking;
                out.push(Command::CheckForUpdates);
            }
        });
    });

    setting_group(ui, if zh { "隐私与数据" } else { "Privacy & Data" }, |ui| {
        let recent_count = config.recent_files.len();
        let recent_desc = if recent_count == 0 {
            Cow::Borrowed(if zh { "暂无打开记录" } else { "No recent files" })
        } else if zh {
            Cow::Owned(format!("关闭后仍保留现有的 {recent_count} 条记录。"))
        } else {
            Cow::Owned(format!("Existing entries ({recent_count}) are kept when off."))
        };
        let recent_title = if zh { "记录最近打开的文件" } else { "Record Recent Files" };
        setting_row(ui, recent_title, Some(&recent_desc), |ui| {
            if ui.button(if zh { "清空记录" } else { "Clear" }).ghost().small().disabled(recent_count == 0).clicked() {
                out.push(Command::ClearRecentFiles);
            }
            let mut record = config.record_recent_files;
            if ui.switch(&mut record, "").min_h(24).aria_label(recent_title).changed() {
                out.push(Command::SetRecordRecentFiles(record));
            }
        });

        setting_row(
            ui,
            if zh { "配置目录" } else { "Configuration Folder" },
            Some(if zh {
                "存放偏好设置和自定义主题。"
            } else {
                "Stores settings and custom themes."
            }),
            |ui| {
                if ui
                    .button(if zh { "打开目录" } else { "Open Folder" })
                    .icon(IconName::FolderOpen)
                    .outline()
                    .small()
                    .w(action_width)
                    .clicked()
                {
                    out.push(Command::OpenConfigFolder);
                }
            },
        );
        setting_row(
            ui,
            if zh { "重置偏好设置" } else { "Reset Preferences" },
            Some(if zh {
                "保留文稿和最近打开的记录。"
            } else {
                "Keeps your notes and recent files."
            }),
            |ui| {
                if state.confirm_reset {
                    ui.row().gap(6).items_center().children(|ui| {
                        if ui.button(s.btn_cancel).ghost().small().clicked() {
                            state.confirm_reset = false;
                        }
                        if ui
                            .button(if zh { "确认重置" } else { "Reset" })
                            .danger()
                            .small()
                            .clicked()
                        {
                            state.confirm_reset = false;
                            out.push(Command::ResetPreferences);
                        }
                    });
                } else if ui
                    .button(if zh { "恢复默认…" } else { "Restore Defaults…" })
                    .icon(IconName::RotateCcw)
                    .outline()
                    .small()
                    .w(action_width)
                    .clicked()
                {
                    state.confirm_reset = true;
                }
            },
        );
    });
}

/// 显示主题、正文排版和代码块样式。
fn render_appearance_section(
    ui: &mut Ui<'_>,
    props: &PreferencesProps<'_>,
    zh: bool,
    out: &mut Vec<Command>,
) {
    let config = props.config;
    let s = config.locale.strings();

    ui.column().w_fill().gap(12).children(|ui| {
        render_appearance_themes_body(ui, props.appearance, out);
    });

    setting_group(ui, if zh { "正文排版" } else { "Typography" }, |ui| {
        setting_choice(ui, s.typography_width_label, None, |ui| {
            props.appearance.choose_width(ui, out);
        });

        setting_choice(ui, s.typography_spacing_label, None, |ui| {
            props.appearance.choose_spacing(ui, out);
        });

        let zoom_pct = (config.font_scale * 100.0).round() as u32;
        setting_row(
            ui,
            if zh { "字号缩放" } else { "Text Size" },
            Some(if zh {
                "可用快捷键调整，范围为 80%–150%。"
            } else {
                "Use zoom shortcuts to adjust from 80% to 150%."
            }),
            |ui| {
                ui.row().gap(6).items_center().children(|ui| {
                    if ui
                        .button("−")
                        .outline()
                        .small()
                        .aria_label(if zh { "缩小字号" } else { "Zoom Out" })
                        .disabled(zoom_pct <= 80)
                        .clicked()
                    {
                        out.push(Command::ZoomOut);
                    }
                    ui.row().w(44).items_center().children(|ui| {
                        ui.spacer();
                        ui.text(format_args!("{zoom_pct}%")).text_sm().font_semibold();
                        ui.spacer();
                    });
                    if ui
                        .button("+")
                        .outline()
                        .small()
                        .aria_label(if zh { "放大字号" } else { "Zoom In" })
                        .disabled(zoom_pct >= 150)
                        .clicked()
                    {
                        out.push(Command::ZoomIn);
                    }
                    if zoom_pct != 100
                        && ui
                            .button(if zh { "重置" } else { "Reset" })
                            .ghost()
                            .small()
                            .clicked()
                    {
                        out.push(Command::ZoomReset);
                    }
                });
            },
        );
    });

    setting_group(ui, s.code_block_section_label, |ui| {
        setting_choice(
            ui,
            if zh { "窗口样式" } else { "Window Style" },
            None,
            |ui| {
                props.appearance.choose_code_style(ui, out);
            },
        );

        if setting_row_switch(
            ui,
            s.code_line_numbers_label,
            Some(if zh {
                "在代码左侧显示行号。"
            } else {
                "Show line numbers to the left of the code."
            }),
            config.typography.code_line_numbers,
        )
        .is_some()
        {
            out.push(Command::ToggleCodeLineNumbers);
        }

        if setting_row_switch(
            ui,
            s.code_word_wrap_label,
            Some(if zh {
                "长行按窗口宽度折行，关闭后可横向滚动。"
            } else {
                "Wrap long code lines instead of scrolling horizontally."
            }),
            config.typography.code_word_wrap,
        )
        .is_some()
        {
            out.push(Command::ToggleCodeWordWrap);
        }
    });
}

/// 显示写作和保存设置。
fn render_editor_section(
    ui: &mut Ui<'_>,
    config: &AppConfig,
    zh: bool,
    out: &mut Vec<Command>,
) {
    let s = config.locale.strings();

    setting_group(ui, s.flow_section_label, |ui| {
        if setting_row_switch(
            ui,
            if zh { "专注模式" } else { "Focus Mode" },
            Some(if zh {
                "淡化当前段落以外的内容。"
            } else {
                "Dim text outside the current paragraph."
            }),
            config.typography.focus_mode,
        )
        .is_some()
        {
            out.push(Command::ToggleFocusMode);
        }

        if setting_row_switch(
            ui,
            if zh { "打字机模式" } else { "Typewriter Mode" },
            Some(if zh {
                "让光标所在行保持在窗口中央。"
            } else {
                "Keep the current line centered vertically."
            }),
            config.typography.typewriter_mode,
        )
        .is_some()
        {
            out.push(Command::ToggleTypewriterMode);
        }
    });

    setting_group(ui, if zh { "保存" } else { "Saving" }, |ui| {
        if let Some(next) = setting_row_switch(
            ui,
            if zh { "自动保存" } else { "Auto-Save" },
            Some(if zh {
                "停笔约 1.8 秒后保存已有文件，外部修改时暂停。"
            } else {
                "Save after 1.8 s idle. Pause on external changes."
            }),
            config.auto_save,
        ) {
            out.push(Command::SetAutoSave(next));
        }

        if let Some(next) = setting_row_switch(
            ui,
            if zh { "切换标签页时保存" } else { "Save When Switching Tabs" },
            Some(if zh {
                "仅保存已有文件，不影响未命名文稿。"
            } else {
                "Save existing files only. Untitled notes stay unsaved."
            }),
            config.save_on_tab_switch,
        ) {
            out.push(Command::SetSaveOnTabSwitch(next));
        }
    });
}

/// 编辑默认导出选项，沿用导出对话框的配置。
fn render_export_section(
    ui: &mut Ui<'_>,
    export: &ExportDialogSettings,
    active_theme_label: &str,
    zh: bool,
    out: &mut Vec<Command>,
) {
    let mut next = export.clone();
    let mut changed = false;

    ui.column().w_fill().gap(12).children(|ui| {
        let title = if zh { "导出主题" } else { "Export Theme" };
        setting_choice(ui, title, Some(if zh { "记住上次导出时的选择。" } else { "Remembers your last choice." }), |ui| {
            let name = truncate_chars(active_theme_label, 14);
            let follow = if zh { format!("跟随当前（{name}）") } else { format!("Current ({name})") };
            let themes = [
                (ExportThemeChoice::PaperLight, if zh { "纸白" } else { "Paper" }),
                (ExportThemeChoice::FollowCurrent, follow.as_str()),
            ];
            if ui.select(&mut next.theme_choice, &themes).w_fill().aria_label(title).changed() {
                changed = true;
            }
        });

        setting_choice(ui, if zh { "PDF 纸张" } else { "PDF Paper Size" }, None, |ui| {
            if ui
                .segmented(&mut next.paper)
                .w_fill()
                .aria_label(if zh { "PDF 纸张" } else { "PDF Paper Size" })
                .children(|g| {
                    g.item(PaperSize::A4, "A4");
                    g.item(PaperSize::Letter, "Letter");
                    g.item(PaperSize::B5, "B5");
                })
            {
                changed = true;
            }
        });

        setting_choice(ui, if zh { "PDF 页边距" } else { "PDF Margins" }, None, |ui| {
            if ui
                .segmented(&mut next.margins)
                .w_fill()
                .aria_label(if zh { "PDF 页边距" } else { "PDF Margins" })
                .children(|g| {
                    g.item(PageMargins::Compact, if zh { "紧凑" } else { "Compact" });
                    g.item(PageMargins::Standard, if zh { "标准" } else { "Standard" });
                    g.item(PageMargins::Wide, if zh { "宽松" } else { "Wide" });
                })
            {
                changed = true;
            }
        });
    });

    setting_group(ui, if zh { "内容与结构" } else { "Content & Structure" }, |ui| {
        if let Some(v) = setting_row_switch(
            ui,
            if zh { "包含目录页" } else { "Table of Contents" },
            None,
            next.include_toc,
        ) {
            next.include_toc = v;
            changed = true;
        }
        if let Some(v) = setting_row_switch(
            ui,
            if zh { "包含文稿属性（Frontmatter）" } else { "Include Frontmatter" },
            None,
            next.include_frontmatter,
        ) {
            next.include_frontmatter = v;
            changed = true;
        }
        if let Some(v) = setting_row_switch(
            ui,
            if zh { "PDF 页眉与页码" } else { "PDF Header & Page Numbers" },
            None,
            next.include_header_footer,
        ) {
            next.include_header_footer = v;
            changed = true;
        }
        if let Some(v) = setting_row_switch(
            ui,
            if zh { "PDF 书签" } else { "PDF Bookmarks" },
            None,
            next.include_bookmarks,
        ) {
            next.include_bookmarks = v;
            changed = true;
        }
    });

    setting_choice(ui, if zh { "导出完成后" } else { "After Export" }, None, |ui| {
        if ui
            .segmented(&mut next.post_action)
            .w_fill()
            .aria_label(if zh { "导出完成后" } else { "After Export" })
            .children(|g| {
                g.item(PostExportAction::Ask, if zh { "提示我" } else { "Ask" });
                g.item(
                    PostExportAction::OpenFile,
                    if zh { "直接打开" } else { "Auto Open" },
                );
                g.item(PostExportAction::None, if zh { "仅保存" } else { "Save Only" });
            })
        {
            changed = true;
        }
    });

    if changed {
        out.push(Command::SetExportSettings(next));
    }
}

struct ShortcutRow {
    zh: &'static str,
    en: &'static str,
    mac: &'static [&'static str],
    win: &'static [&'static str],
}

struct ShortcutGroup {
    zh: &'static str,
    en: &'static str,
    rows: &'static [ShortcutRow],
}

const SHORTCUT_GROUPS: &[ShortcutGroup] = &[
    ShortcutGroup {
        zh: "文件与标签",
        en: "Files & Tabs",
        rows: &[
            ShortcutRow { zh: "新建标签页 / 文档", en: "New Tab / Document", mac: &["⌘", "T"], win: &["Ctrl", "T"] },
            ShortcutRow { zh: "打开文件", en: "Open File", mac: &["⌘", "O"], win: &["Ctrl", "O"] },
            ShortcutRow { zh: "打开目录 / Vault", en: "Open Folder / Vault", mac: &["⌘", "⇧", "O"], win: &["Ctrl", "Shift", "O"] },
            ShortcutRow { zh: "保存", en: "Save", mac: &["⌘", "S"], win: &["Ctrl", "S"] },
            ShortcutRow { zh: "另存为", en: "Save As", mac: &["⌘", "⇧", "S"], win: &["Ctrl", "Shift", "S"] },
            ShortcutRow { zh: "关闭当前标签页", en: "Close Active Tab", mac: &["⌘", "W"], win: &["Ctrl", "W"] },
            ShortcutRow { zh: "上一个标签页", en: "Previous Tab", mac: &["⌘", "⇧", "["], win: &["Ctrl", "Shift", "Tab"] },
            ShortcutRow { zh: "下一个标签页", en: "Next Tab", mac: &["⌘", "⇧", "]"], win: &["Ctrl", "Tab"] },
            ShortcutRow { zh: "查看所有标签页", en: "All Tabs Overview", mac: &["⌘", "⇧", "\\"], win: &["Ctrl", "Shift", "\\"] },
            ShortcutRow { zh: "导出 PDF", en: "Export PDF", mac: &["⌘", "⇧", "P"], win: &["Ctrl", "Shift", "P"] },
            ShortcutRow { zh: "导出独立 HTML", en: "Export Standalone HTML", mac: &["⌘", "⇧", "E"], win: &["Ctrl", "Shift", "E"] },
        ],
    },
    ShortcutGroup {
        zh: "查找与导航",
        en: "Search & Navigation",
        rows: &[
            ShortcutRow { zh: "快速打开（输入 # 搜标题）", en: "Quick Open (# for headings)", mac: &["⌘", "P"], win: &["Ctrl", "P"] },
            ShortcutRow { zh: "文内查找", en: "Find in File", mac: &["⌘", "F"], win: &["Ctrl", "F"] },
            ShortcutRow { zh: "查找与替换", en: "Find & Replace", mac: &["⌘", "⌥", "F"], win: &["Ctrl", "H"] },
            ShortcutRow { zh: "工作区全文搜索", en: "Search Workspace", mac: &["⌘", "⇧", "G"], win: &["Ctrl", "Shift", "G"] },
            ShortcutRow { zh: "后退", en: "Navigate Back", mac: &["⌘", "["], win: &["Ctrl", "["] },
            ShortcutRow { zh: "前进", en: "Navigate Forward", mac: &["⌘", "]"], win: &["Ctrl", "]"] },
        ],
    },
    ShortcutGroup {
        zh: "编辑与格式",
        en: "Editing & Formatting",
        rows: &[
            ShortcutRow { zh: "加粗", en: "Bold", mac: &["⌘", "B"], win: &["Ctrl", "B"] },
            ShortcutRow { zh: "斜体", en: "Italic", mac: &["⌘", "I"], win: &["Ctrl", "I"] },
            ShortcutRow { zh: "行内代码", en: "Inline Code", mac: &["⌘", "E"], win: &["Ctrl", "E"] },
            ShortcutRow { zh: "删除线", en: "Strikethrough", mac: &["⌘", "⇧", "X"], win: &["Ctrl", "Shift", "X"] },
            ShortcutRow { zh: "插入链接", en: "Insert Link", mac: &["⌘", "K"], win: &["Ctrl", "K"] },
            ShortcutRow { zh: "设置 1–6 级标题", en: "Heading 1–6", mac: &["⌘", "1–6"], win: &["Ctrl", "1–6"] },
            ShortcutRow { zh: "正文", en: "Paragraph", mac: &["⌘", "0"], win: &["Ctrl", "0"] },
        ],
    },
    ShortcutGroup {
        zh: "视图与写作",
        en: "View & Writing",
        rows: &[
            ShortcutRow { zh: "打开偏好设置", en: "Open Preferences", mac: &["⌘", ","], win: &["Ctrl", ","] },
            ShortcutRow { zh: "切换即时预览 / 源码", en: "Toggle Preview / Source", mac: &["⌘", "/"], win: &["Ctrl", "/"] },
            ShortcutRow { zh: "显示 / 隐藏侧边栏", en: "Toggle Sidebar", mac: &["⌘", "\\"], win: &["Ctrl", "\\"] },
            ShortcutRow { zh: "专注模式", en: "Focus Mode", mac: &["⌘", "⇧", "F"], win: &["Ctrl", "Shift", "F"] },
            ShortcutRow { zh: "打字机模式", en: "Typewriter Mode", mac: &["⌘", "⇧", "T"], win: &["Ctrl", "Shift", "T"] },
            ShortcutRow { zh: "放大字号", en: "Zoom In", mac: &["⌘", "+"], win: &["Ctrl", "+"] },
            ShortcutRow { zh: "缩小字号", en: "Zoom Out", mac: &["⌘", "-"], win: &["Ctrl", "-"] },
            ShortcutRow { zh: "恢复字号", en: "Reset Zoom", mac: &["⌘", "⌥", "0"], win: &["Ctrl", "Alt", "0"] },
        ],
    },
];

/// 按当前平台展示分组快捷键。
fn render_shortcuts_section(ui: &mut Ui<'_>, zh: bool) {
    for group in SHORTCUT_GROUPS {
        setting_group(ui, if zh { group.zh } else { group.en }, |ui| {
            for row in group.rows {
                let keys = if cfg!(target_os = "macos") {
                    row.mac
                } else {
                    row.win
                };
                ui.row().w_fill().items_center().gap(8).children(|ui| {
                    ui.text(if zh { row.zh } else { row.en }).truncate().w_fill();
                    ui.row().gap(4).items_center().children(|ui| {
                        for k in keys {
                            ui.kbd(*k);
                        }
                    });
                });
            }
        });
    }
}

/// 回车、失焦或切换分类时同步路径预览，保存后才改变图片写入位置。
fn render_images_section(ui: &mut Ui<'_>, state: &mut PreferencesState, config: &AppConfig, zh: bool, out: &mut Vec<Command>) {
    let folder = if zh { "图片保存位置" } else { "Image Folder" };
    setting_group(ui, folder, |ui| {
        ui.text(if zh { "粘贴或拖入的图片保存在此目录，路径相对于当前文稿。" } else { "Pasted and dropped images are saved relative to the document." }).text_sm().muted();
        // 常用目录直接生效。
        let presets = [
            ("assets", "assets"),
            ("images", "images"),
            ("attachments", "attachments"),
            (".", if zh { "文稿目录" } else { "Same Folder" }),
        ];
        let mut preset_clicked = false;
        ui.row().w_fill().gap(6).children(|ui| {
            for (folder_val, label) in presets {
                let active = config.image_folder == folder_val;
                let btn = if active {
                    ui.button(label).icon(IconName::Check).w_fill()
                } else {
                    ui.button(label).outline().w_fill()
                };
                if btn.clicked() {
                    preset_clicked = true;
                    state.sync_image_folder(folder_val);
                    out.push(Command::SetImageFolder(folder_val.to_owned()));
                }
            }
        });

        // 自定义目录和预设共用路径预览。
        let input = ui.text_input(&mut state.image_folder_draft)
            .icon(IconName::Folder)
            .aria_label(folder)
            .placeholder(if zh { "自定义相对目录，例如 media/img" } else { "Custom folder, e.g. media/img" })
            .w_fill()
            .response();
        let preview = if state.image_folder_draft == config.image_folder {
            Cow::Borrowed(config.image_folder.as_str())
        } else {
            Cow::Owned(sanitize_image_folder(&state.image_folder_draft))
        };
        if !preset_clicked && (input.submitted() || input.lost_focus()) {
            sync_image_folder_preview(state, &config.image_folder, out);
        }
        ui.row().w_fill().items_center().gap(10).children(|ui| {
            ui.text(if zh { "路径预览" } else { "Preview" }).text_sm().muted();
            let prefix = if preview == "." { "" } else { "./" };
            let path = format_args!("{prefix}{preview}/vellir-*.png");
            ui.text(path).mono().text_sm().muted().truncate().w_fill().tooltip(path);
        });
    });

    let syntax = if zh { "图片链接格式" } else { "Image Link Format" };
    setting_group(ui, syntax, |ui| {
        let mut style = config.image_link_style;
        let theme = ui.theme();
        for (value, name, example) in [
            (ImageLinkStyle::Markdown, "Markdown", "![](path/to/image.png)"),
            (ImageLinkStyle::WikiLink, "Obsidian", "![[image.png]]"),
        ] {
            ui.row().w_fill().min_h(26).items_center().gap(16).children(|ui| {
                ui.column().w(120).children(|ui| {
                    if ui.radio(&mut style, value, name).aria_description(example).changed() {
                        out.push(Command::SetImageLinkStyle(style));
                    }
                });
                let ink = if style == value { theme.foreground.mix(theme.accent, 0.4) } else { theme.muted_foreground };
                ui.text(example).mono().text_sm().text_color(ink);
            });
        }
    });
}

/// 仅显示分类导航，返回当前分类的本地化标题。
fn render_preferences_sidebar(
    ui: &mut Ui<'_>,
    state: &mut PreferencesState,
    locale: Locale,
    width: f32,
    header: i32,
    background: cpui::Color,
) -> &'static str {
    let s = locale.strings();
    let theme = ui.theme();
    let sidebar = cpui::Theme {
        row_height: theme.row_height + 9.0,
        radius_sm: 8.0,
        muted: background.mix(theme.accent, if theme.is_dark() { 0.23 } else { 0.14 }),
        ..theme
    };
    ui.column().w(width).h_fill().px(13).pb(14).bg(background).rounded_l(14).children(|ui| {
        ui.row().h(header).pl(10).items_center().children(|ui| {
            ui.text(s.preferences_title).text_size(15).font_semibold();
        });
        let mut title = s.preferences_title;
        ui.with_theme(sidebar, |ui| {
            ui.column().w_fill().gap(5).children(|ui| {
                for ((section, icon), label) in [
                    (PreferencesSection::General, IconName::Settings),
                    (PreferencesSection::Appearance, IconName::Palette),
                    (PreferencesSection::Editor, IconName::Edit),
                    (PreferencesSection::Images, IconName::Image),
                    (PreferencesSection::Export, IconName::Download),
                    (PreferencesSection::Shortcuts, IconName::Keyboard),
                ].into_iter().zip(s.preferences_sections) {
                    if ui.sidebar_item(&mut state.section, section, label).icon(icon).changed() {
                        state.confirm_reset = false;
                    }
                    if state.section == section {
                        title = label;
                    }
                }
            });
        });
        title
    })
}

/// 用居中浮层布局偏好设置，随窗口一起收缩，避免宽屏或窄屏下比例失衡。
fn render_preferences_panel(ui: &mut Ui<'_>, state: &mut PreferencesState, props: &PreferencesProps<'_>, sidebar_bg: cpui::Color, out: &mut Vec<Command>) -> PreferencesDecision {
    let theme = ui.theme();
    let locale = props.config.locale;
    let s = locale.strings();
    let zh = locale == Locale::ZhCn;
    let (window_w, window_h) = ui.window_size();
    let max_height = window_h - 52.0;
    let width = (window_w - 48.0).min(780.0).min((max_height * 1.65).round());
    let height = max_height.min((width * 0.68).round());
    let gutter = if width < 700.0 { 20 } else { 32 };
    let compact = height < 480.0;
    let header = if compact { 54 } else { 64 };

    let panel = ui.overlay(Place::Center).size(width, height).flex_row().p(1).bg(theme.background).border(1, theme.border).rounded(15).shadow(38, 14, theme.shadow);
    let mut decision = PreferencesDecision::None;
    panel.children(|ui| {
        let previous_section = state.section;
        let title = render_preferences_sidebar(
            ui,
            state,
            locale,
            (width * 0.24).round().max(164.0),
            header,
            sidebar_bg,
        );
        if previous_section == PreferencesSection::Images && state.section != previous_section {
            sync_image_folder_preview(state, &props.config.image_folder, out);
        }
        ui.column().fill().children(|ui| {
            ui.row().w_fill().h(header).px(gutter).items_center().children(|ui| {
                ui.heading(title).text_size(20).font_semibold();
            });
            ui.key(state.section, |ui| {
                let group_gap = match state.section {
                    PreferencesSection::Editor | PreferencesSection::Images if !compact => 32,
                    _ if compact => 17,
                    _ => 21,
                };
                ui.scroll().fill().scrollbar(Scrollbar::Auto).px(gutter).pt(4).pb(if compact { 10 } else { 16 }).gap(group_gap).children(|ui| match state.section {
                    PreferencesSection::General => render_general_section(ui, state, props.config, zh, out),
                    PreferencesSection::Appearance => render_appearance_section(ui, props, zh, out),
                    PreferencesSection::Editor => render_editor_section(ui, props.config, zh, out),
                    PreferencesSection::Export => render_export_section(ui, &props.config.export, props.active_theme_label, zh, out),
                    PreferencesSection::Shortcuts => render_shortcuts_section(ui, zh),
                    PreferencesSection::Images => render_images_section(ui, state, props.config, zh, out),
                });
            });
            let dirty = state.has_changes(props.config);
            ui.column().w_fill().px(gutter).children(|ui| {
                ui.separator();
                ui.row().w_fill().h(if compact { 50 } else { 60 }).gap(8).items_center().children(|ui| {
                    if dirty {
                        ui.text(s.preferences_unsaved_hint)
                            .text_sm()
                            .font_medium()
                            .text_color(theme.foreground.mix(theme.accent, 0.35))
                            .truncate()
                            .layout_priority(-1.0);
                    } else {
                        ui.text(s.preferences_preview_hint)
                            .muted()
                            .text_sm()
                            .truncate()
                            .layout_priority(-1.0);
                    }
                    ui.spacer();
                    if dirty {
                        if ui.button(s.btn_cancel).w(84).outline().clicked() {
                            decision = PreferencesDecision::Cancel;
                        }
                        if ui.button(s.btn_save).w(84).primary().clicked() {
                            decision = PreferencesDecision::Save;
                        }
                    } else if ui.button(s.preferences_close).w(84).outline().clicked() {
                        decision = PreferencesDecision::Cancel;
                    }
                });
            });
        });
    });
    decision
}
