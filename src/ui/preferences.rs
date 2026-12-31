//! 居中偏好设置弹窗。共用工具栏的主题控件，通过命令分发设置变更。

use cpui::{IconName, Key, Scrollbar, Ui};

use crate::command::Command;
use crate::config::{
    AppConfig, ImageLinkStyle, LocalePreference, StartupBehavior, sanitize_image_folder,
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
}

#[derive(Debug, Default, PartialEq, Eq)]
pub enum UpdateStatus {
    #[default]
    Idle,
    Checking,
    Current,
    Failed,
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
    /// 打开时用已保存目录初始化草稿，保留上次选中的分类。
    pub fn open(&mut self, current_image_folder: &str) {
        self.sync_image_folder(current_image_folder);
        self.update_status = UpdateStatus::Idle;
        self.confirm_reset = false;
        self.trigger = true;
    }

    /// 预设、应用和重置后同步目录输入框。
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

/// 将标题与分类固定在顶部，正文按分类独立滚动。
pub fn show_preferences_dialog(
    ui: &mut Ui<'_>,
    state: &mut PreferencesState,
    props: &PreferencesProps<'_>,
    out: &mut Vec<Command>,
) {
    if std::mem::take(&mut state.trigger) {
        close_other_dialogs(ui, Some(PREFERENCES_DIALOG_ID));
        ui.open_dialog(PREFERENCES_DIALOG_ID);
    }

    let zh = props.config.locale == Locale::ZhCn;
    let s = props.config.locale.strings();
    let height = (ui.window_size().1 - 92.0).clamp(320.0, 608.0);
    let mut done = false;
    ui.dialog(PREFERENCES_DIALOG_ID).children(|ui| {
        ui.column().w_fill().h(height).gap(14).children(|ui| {
            ui.row().w_fill().items_center().children(|ui| {
                ui.text(s.preferences_title).text_size(18).font_semibold();
                ui.spacer();
                done = ui.button(s.preferences_done).outline().clicked();
            });

            let changed = ui.segmented(&mut state.section).w_fill().aria_label(s.preferences_title).children(|group| {
                for ((section, icon), label) in [
                    (PreferencesSection::General, IconName::Settings),
                    (PreferencesSection::Appearance, IconName::Palette),
                    (PreferencesSection::Editor, IconName::Edit),
                    (PreferencesSection::Export, IconName::Download),
                    (PreferencesSection::Shortcuts, IconName::Keyboard),
                ].into_iter().zip(s.preferences_sections) {
                    let item = group.item(section, label);
                    if zh {
                        item.icon(icon);
                    }
                }
            });
            if changed {
                state.confirm_reset = false;
            }

            ui.key(state.section, |ui| {
                ui.scroll().fill().scrollbar(Scrollbar::Auto).pr(10).gap(15).children(|ui| match state.section {
                    PreferencesSection::General => render_general_section(ui, state, props.config, zh, out),
                    PreferencesSection::Appearance => render_appearance_section(ui, props, zh, out),
                    PreferencesSection::Editor => render_editor_section(ui, state, props.config, zh, out),
                    PreferencesSection::Export => render_export_section(ui, &props.config.export, props.active_theme_label, zh, out),
                    PreferencesSection::Shortcuts => render_shortcuts_section(ui, zh),
                });
            });
        });
    });

    if done {
        if state.image_folder_draft != props.config.image_folder {
            out.push(Command::SetImageFolder(state.image_folder_draft.clone()));
        }
        ui.close_dialog(PREFERENCES_DIALOG_ID);
    }
}

/// 用小标题和边框归组相关选项。
fn setting_group(ui: &mut Ui<'_>, heading: &str, body: impl FnOnce(&mut Ui<'_>)) {
    let theme = ui.theme();
    ui.column().w_fill().gap(6).children(|ui| {
        ui.text(heading).text_size(12).font_semibold().muted();
        ui.column()
            .w_fill()
            .px(14)
            .py(11)
            .gap(9)
            .rounded(10)
            .bg(theme.background)
            .border(1, theme.border)
            .children(body);
    });
}

/// 将选项说明和控件分列对齐。
fn setting_row(
    ui: &mut Ui<'_>,
    title: &str,
    desc: Option<&str>,
    control: impl FnOnce(&mut Ui<'_>),
) {
    ui.row().w_fill().items_center().gap(12).children(|ui| {
        ui.column().w_fill().gap(2).children(|ui| {
            ui.text(title).text_size(13).font_medium();
            if let Some(d) = desc {
                ui.text(d).text_size(12).muted();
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
        changed = ui.switch(&mut next, "").aria_label(title).changed();
    });
    changed.then_some(next)
}

/// 将宽控件放在选项说明下方。
fn setting_row_stacked(
    ui: &mut Ui<'_>,
    title: &str,
    desc: Option<&str>,
    control: impl FnOnce(&mut Ui<'_>),
) {
    ui.column().w_fill().gap(6).children(|ui| {
        ui.column().w_fill().gap(2).children(|ui| {
            ui.text(title).text_size(13).font_medium();
            if let Some(d) = desc {
                ui.text(d).text_size(12).muted();
            }
        });
        control(ui);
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

    setting_group(ui, if zh { "启动与语言" } else { "Startup & Language" }, |ui| {
        let startup = if zh { "启动 Vellir 时" } else { "On Startup" };
        setting_row(ui, startup, None, |ui| {
            let mut behavior = config.startup_behavior;
            ui.column().w(268).children(|ui| {
                if ui.segmented(&mut behavior).w_fill().aria_label(startup).children(|g| {
                    g.item(StartupBehavior::Welcome, if zh { "打开欢迎页" } else { "Welcome" });
                    g.item(StartupBehavior::RestoreSession, if zh { "恢复上次会话" } else { "Restore Session" });
                }) {
                    out.push(Command::SetStartupBehavior(behavior));
                }
            });
        });
        ui.separator();
        let language = if zh { "界面语言" } else { "Language" };
        setting_row(ui, language, None, |ui| {
            let mut pref = config.locale_pref;
            ui.column().w(268).children(|ui| {
                if ui.segmented(&mut pref).w_fill().aria_label(language).children(|g| {
                    g.item(LocalePreference::System, if zh { "跟随系统" } else { "System" });
                    g.item(LocalePreference::ZhCn, "简体中文");
                    g.item(LocalePreference::En, "English");
                }) {
                    out.push(Command::SetLocalePreference(pref));
                }
            });
        });
    });

    setting_group(ui, if zh { "更新" } else { "Updates" }, |ui| {
        let updates = if zh { s.menu_auto_check_updates } else { "Check for Updates" };
        setting_row(ui, updates, None, |ui| {
            let mut interval = config.update_check;
            ui.column().w(268).children(|ui| {
                if ui.segmented(&mut interval).w_fill().aria_label(updates).children(|g| {
                    g.item(UpdateCheckInterval::Off, s.update_interval_off);
                    g.item(UpdateCheckInterval::Daily, if zh { "每天" } else { "Daily" });
                    g.item(UpdateCheckInterval::Weekly, if zh { "每周" } else { "Weekly" });
                }) {
                    out.push(Command::SetUpdateCheckInterval(interval));
                }
            });
        });
        ui.separator();

        let ver_desc = match state.update_status {
            UpdateStatus::Idle => format!("Vellir v{CURRENT_VERSION}"),
            UpdateStatus::Checking => s.notice_checking_updates.to_owned(),
            UpdateStatus::Current => format!("{} v{CURRENT_VERSION}", s.preferences_up_to_date),
            UpdateStatus::Failed => s.notice_update_check_failed.to_owned(),
        };
        setting_row(
            ui,
            if zh { "检查更新" } else { "Software Update" },
            Some(&ver_desc),
            |ui| {
                if ui
                    .button(if zh { "立即检查" } else { "Check Now" })
                    .icon(IconName::Refresh)
                    .disabled(state.update_status == UpdateStatus::Checking)
                    .outline()
                    .small()
                    .clicked()
                {
                    state.update_status = UpdateStatus::Checking;
                    out.push(Command::CheckForUpdates);
                }
            },
        );
    });

    setting_group(ui, if zh { "隐私与本地数据" } else { "Privacy & Data" }, |ui| {
        if let Some(next) = setting_row_switch(
            ui,
            if zh {
                "记录最近打开的文件"
            } else {
                "Record Recent Files"
            },
            Some(if zh {
                "关闭后停止记录，已有记录会保留。"
            } else {
                "Turning this off keeps existing history."
            }),
            config.record_recent_files,
        ) {
            out.push(Command::SetRecordRecentFiles(next));
        }

        ui.separator();

        let recent_count = config.recent_files.len();
        let recent_desc = if zh {
            if recent_count == 0 {
                "暂无记录".to_owned()
            } else {
                format!("当前共保存 {recent_count} 条最近打开记录。")
            }
        } else if recent_count == 0 {
            "No recent file entries stored.".to_owned()
        } else {
            format!("{recent_count} recent file entries stored.")
        };
        setting_row(
            ui,
            if zh { "最近文件记录" } else { "Recent File History" },
            Some(&recent_desc),
            |ui| {
                if ui
                    .button(if zh { "清空记录" } else { "Clear" })
                    .icon(IconName::Trash)
                    .outline()
                    .small()
                    .disabled(recent_count == 0)
                    .clicked()
                {
                    out.push(Command::ClearRecentFiles);
                }
            },
        );

        ui.separator();

        setting_row(
            ui,
            if zh { "本地配置目录" } else { "Configuration Folder" },
            Some(if zh {
                "存放偏好设置和自定义主题。"
            } else {
                "Stores settings and custom themes."
            }),
            |ui| {
                if ui
                    .button(if zh { "打开目录" } else { "Reveal" })
                    .icon(IconName::FolderOpen)
                    .outline()
                    .small()
                    .clicked()
                {
                    out.push(Command::OpenConfigFolder);
                }
            },
        );
        ui.separator();
        setting_row(
            ui,
            if zh { "恢复默认偏好设置" } else { "Reset Preferences" },
            Some(if zh {
                "保留文稿和最近打开记录。"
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
                            .button(if zh { "确认恢复" } else { "Confirm" })
                            .danger()
                            .small()
                            .clicked()
                        {
                            state.confirm_reset = false;
                            out.push(Command::ResetPreferences);
                        }
                    });
                } else if ui
                    .button(if zh { "恢复默认…" } else { "Reset…" })
                    .icon(IconName::RotateCcw)
                    .outline()
                    .small()
                    .clicked()
                {
                    state.confirm_reset = true;
                }
            },
        );
    });
}

/// 显示主题、阅读排版和代码块样式。
fn render_appearance_section(
    ui: &mut Ui<'_>,
    props: &PreferencesProps<'_>,
    zh: bool,
    out: &mut Vec<Command>,
) {
    let config = props.config;
    let s = config.locale.strings();

    setting_group(ui, if zh { "主题与代码配色" } else { "Themes & Code Colors" }, |ui| {
        render_appearance_themes_body(ui, props.appearance, out);
    });

    setting_group(ui, if zh { "阅读排版" } else { "Reading Typography" }, |ui| {
        setting_row_stacked(ui, s.typography_width_label, None, |ui| {
            props.appearance.choose_width(ui, out);
        });

        ui.separator();

        setting_row_stacked(ui, s.typography_spacing_label, None, |ui| {
            props.appearance.choose_spacing(ui, out);
        });

        ui.separator();

        let zoom_pct = (config.font_scale * 100.0).round() as u32;
        setting_row(
            ui,
            if zh { "正文字号缩放" } else { "Editor Font Scale" },
            Some(if zh {
                "也可在写作时使用快捷键缩放（80% – 150%）。"
            } else {
                "Also adjustable while writing (80% – 150%)."
            }),
            |ui| {
                ui.row().gap(6).items_center().children(|ui| {
                    if ui
                        .button("−")
                        .outline()
                        .small()
                        .disabled(zoom_pct <= 80)
                        .clicked()
                    {
                        out.push(Command::ZoomOut);
                    }
                    ui.row().w(44).items_center().children(|ui| {
                        ui.spacer();
                        ui.text(format!("{zoom_pct}%")).text_sm().font_semibold();
                        ui.spacer();
                    });
                    if ui
                        .button("+")
                        .outline()
                        .small()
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
        setting_row_stacked(
            ui,
            if zh { "代码块风格" } else { "Code Block Style" },
            None,
            |ui| {
                props.appearance.choose_code_style(ui, out);
            },
        );

        ui.separator();

        if setting_row_switch(
            ui,
            s.code_line_numbers_label,
            Some(if zh {
                "在代码块左侧显示行号标尺。"
            } else {
                "Show line numbers along the left gutter of code blocks."
            }),
            config.typography.code_line_numbers,
        )
        .is_some()
        {
            out.push(Command::ToggleCodeLineNumbers);
        }

        ui.separator();

        if setting_row_switch(
            ui,
            s.code_word_wrap_label,
            Some(if zh {
                "关闭时单行横向滚动，开启时按窗口宽度自动折行。"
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

/// 显示写作、保存和插图设置。
fn render_editor_section(
    ui: &mut Ui<'_>,
    state: &mut PreferencesState,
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
                "淡化非当前段落，让视线集中在正在书写的内容。"
            } else {
                "Dim surrounding blocks so attention stays on the current line."
            }),
            config.typography.focus_mode,
        )
        .is_some()
        {
            out.push(Command::ToggleFocusMode);
        }

        ui.separator();

        if setting_row_switch(
            ui,
            if zh { "打字机模式" } else { "Typewriter Mode" },
            Some(if zh {
                "让正在输入的这一行保持在窗口中间。"
            } else {
                "Keep the active caret vertically centered while typing."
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
                "停止输入约 1.8 秒后保存已有文件。遇到外部修改时暂停。"
            } else {
                "Save after 1.8 seconds of inactivity. Pause on external changes."
            }),
            config.auto_save,
        ) {
            out.push(Command::SetAutoSave(next));
        }

        ui.separator();

        if let Some(next) = setting_row_switch(
            ui,
            if zh { "切换标签页时保存" } else { "Save When Switching Tabs" },
            Some(if zh {
                "离开标签页前立即保存已有文件。"
            } else {
                "Quietly save file-backed changes before switching to another tab."
            }),
            config.save_on_tab_switch,
        ) {
            out.push(Command::SetSaveOnTabSwitch(next));
        }
    });

    setting_group(ui, if zh { "图像" } else { "Images" }, |ui| {
        let sanitized_preview = sanitize_image_folder(&state.image_folder_draft);
        let preview_hint = if sanitized_preview == "." {
            if zh {
                "粘贴或拖入图片将保存到文档同级目录：./vellir-*.png".to_owned()
            } else {
                "Pasted/dropped images save beside the note: ./vellir-*.png".to_owned()
            }
        } else if zh {
            format!("粘贴或拖入图片将保存到：./{sanitized_preview}/vellir-*.png")
        } else {
            format!("Pasted/dropped images save to: ./{sanitized_preview}/vellir-*.png")
        };

        setting_row_stacked(
            ui,
            if zh { "图片存放目录" } else { "Image Storage Folder" },
            Some(&preview_hint),
            |ui| {
                // 常用目录直接生效。
                let presets = [
                    ("assets", "assets"),
                    ("images", "images"),
                    ("attachments", "attachments"),
                    (".", if zh { "同级目录" } else { "Same Dir" }),
                ];
                ui.row().w_fill().gap(6).children(|ui| {
                    for (folder_val, label) in presets {
                        let active = config.image_folder == folder_val;
                        let btn = if active {
                            ui.button(label).primary().small().w_fill()
                        } else {
                            ui.button(label).outline().small().w_fill()
                        };
                        if btn.clicked() {
                            state.sync_image_folder(folder_val);
                            out.push(Command::SetImageFolder(folder_val.to_owned()));
                        }
                    }
                });

                // 自定义目录支持回车或完成时应用。
                let mut apply_custom = false;
                ui.row().w_fill().gap(6).items_center().children(|ui| {
                    let input = ui
                        .text_input(&mut state.image_folder_draft)
                        .placeholder(if zh {
                            "自定义相对目录，例如 assets 或 media/img"
                        } else {
                            "Custom relative folder, e.g. assets or media/img"
                        })
                        .small()
                        .w_fill()
                        .response();
                    if input.focused() && ui.input().preedit.is_empty() && ui.take_key(Key::Enter) {
                        apply_custom = true;
                    }
                    let dirty = sanitized_preview != config.image_folder;
                    if ui
                        .button(if zh { "应用" } else { "Apply" })
                        .outline()
                        .small()
                        .disabled(!dirty)
                        .clicked()
                    {
                        apply_custom = true;
                    }
                });
                if apply_custom {
                    out.push(Command::SetImageFolder(state.image_folder_draft.clone()));
                }
            },
        );

        ui.separator();

        setting_row_stacked(
            ui,
            if zh { "插入图片语法" } else { "Inserted Image Syntax" },
            Some(if zh {
                "粘贴截屏或拖入本地图片时默认插入的 Markdown 格式。"
            } else {
                "Link syntax inserted when pasting screenshots or dropping images."
            }),
            |ui| {
                let mut style = config.image_link_style;
                if ui
                    .segmented(&mut style)
                    .small()
                    .w_fill()
                    .aria_label(if zh { "插入图片语法" } else { "Image Syntax" })
                    .children(|g| {
                        g.item(ImageLinkStyle::Markdown, "Markdown ![](path)");
                        g.item(ImageLinkStyle::WikiLink, "Obsidian ![[file]]");
                    })
                {
                    out.push(Command::SetImageLinkStyle(style));
                }
            },
        );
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

    setting_group(ui, if zh { "默认版式与主题" } else { "Default Style & Page Setup" }, |ui| {
        setting_row_stacked(
            ui,
            if zh { "默认导出主题" } else { "Default Export Theme" },
            Some(if zh {
                "确认导出时会记住所选主题。"
            } else {
                "Confirming an export saves the selected theme."
            }),
            |ui| {
                let active_theme_label = truncate_chars(active_theme_label, 14);
                let follow_lbl = if zh {
                    format!("跟随当前（{active_theme_label}）")
                } else {
                    format!("Current ({active_theme_label})")
                };
                if ui
                    .segmented(&mut next.theme_choice)
                    .small()
                    .w_fill()
                    .aria_label(if zh { "默认导出主题" } else { "Default Export Theme" })
                    .children(|g| {
                        g.item(
                            ExportThemeChoice::PaperLight,
                            if zh { "纸白" } else { "Paper" },
                        );
                        g.item(ExportThemeChoice::FollowCurrent, follow_lbl.as_str());
                    })
                {
                    changed = true;
                }
            },
        );

        ui.separator();

        setting_row_stacked(ui, if zh { "PDF 纸张大小" } else { "PDF Paper Size" }, None, |ui| {
            if ui
                .segmented(&mut next.paper)
                .small()
                .w_fill()
                .aria_label(if zh { "PDF 纸张大小" } else { "PDF Paper Size" })
                .children(|g| {
                    g.item(PaperSize::A4, "A4");
                    g.item(PaperSize::Letter, "Letter");
                    g.item(PaperSize::B5, "B5");
                })
            {
                changed = true;
            }
        });

        ui.separator();

        setting_row_stacked(ui, if zh { "PDF 页边距" } else { "PDF Margins" }, None, |ui| {
            if ui
                .segmented(&mut next.margins)
                .small()
                .w_fill()
                .aria_label(if zh { "PDF 页边距" } else { "PDF Margins" })
                .children(|g| {
                    g.item(PageMargins::Compact, if zh { "紧凑" } else { "Compact" });
                    g.item(PageMargins::Standard, if zh { "标准" } else { "Standard" });
                    g.item(PageMargins::Wide, if zh { "宽阔" } else { "Wide" });
                })
            {
                changed = true;
            }
        });
    });

    setting_group(ui, if zh { "内容与结构" } else { "Content & Structure" }, |ui| {
        if let Some(v) = setting_row_switch(
            ui,
            if zh { "包含目录页（TOC）" } else { "Table of Contents" },
            None,
            next.include_toc,
        ) {
            next.include_toc = v;
            changed = true;
        }
        ui.separator();
        if let Some(v) = setting_row_switch(
            ui,
            if zh { "包含文档属性（Frontmatter）" } else { "Include Frontmatter" },
            None,
            next.include_frontmatter,
        ) {
            next.include_frontmatter = v;
            changed = true;
        }
        ui.separator();
        if let Some(v) = setting_row_switch(
            ui,
            if zh { "PDF 页眉与页码" } else { "PDF Header & Page Numbers" },
            None,
            next.include_header_footer,
        ) {
            next.include_header_footer = v;
            changed = true;
        }
        ui.separator();
        if let Some(v) = setting_row_switch(
            ui,
            if zh { "PDF 书签大纲" } else { "PDF Bookmarks Outline" },
            None,
            next.include_bookmarks,
        ) {
            next.include_bookmarks = v;
            changed = true;
        }
    });

    setting_group(ui, if zh { "导出完成后" } else { "After Export" }, |ui| {
        if ui
            .segmented(&mut next.post_action)
            .small()
            .w_fill()
            .aria_label(if zh { "导出完成后" } else { "After Export" })
            .children(|g| {
                g.item(PostExportAction::Ask, if zh { "完成后提示" } else { "Ask" });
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
            for (idx, row) in group.rows.iter().enumerate() {
                if idx > 0 {
                    ui.separator();
                }
                let keys = if cfg!(target_os = "macos") {
                    row.mac
                } else {
                    row.win
                };
                ui.row().w_fill().items_center().gap(8).children(|ui| {
                    ui.text(if zh { row.zh } else { row.en }).text_sm().truncate().w_fill();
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
