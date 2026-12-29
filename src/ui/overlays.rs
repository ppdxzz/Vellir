//! Modal panels, anchored popovers, and native dropdown menu content:
//! Appearance & Typography, More/Format Menu, Quick Open, Unsaved Changes, External Conflict.

use std::borrow::Cow;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use cpui::{CursorIcon, Frame, Gradient, IconName, Key, Rect, Sizing, StrokeStyle, Ui};

use crate::command::Command;
use crate::config::RecentFile;
use crate::export::{
    ExportDialogSettings, ExportFormat, ExportThemeChoice, PageMargins, PaperSize,
    PostExportAction,
};
use crate::i18n::{Locale, format_tab_words};
use crate::markdown::OutlineItem;
use crate::session::TabItemView;
use crate::theme::{
    AppearanceMode, CodeBlockStyle, CodeThemeEntry, CodeThemeKey, ColumnWidth, HeadingStyle,
    LineSpacing, QuoteStyle, ThemeEntry, ThemeKey, ThemeRegistry, ThemeSpec, TypographyConfig,
};
use crate::ui::{CODE_THEME_SWATCH_BASE_TAG, THEME_SWATCH_BASE_TAG, UPDATE_LOGO_TAG};
use crate::update::CURRENT_VERSION;
use crate::workspace::{Workspace, format_display_dir, fuzzy_filter_files, fuzzy_score, fuzzy_score_lowered};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum AppearanceTab {
    #[default]
    Themes,
    Layout,
}

pub struct AppearanceDialogProps<'a> {
    pub locale: Locale,
    pub registry: &'a ThemeRegistry,
    pub appearance: AppearanceMode,
    pub active_is_dark: bool,
    pub light_theme: &'a ThemeKey,
    pub dark_theme: &'a ThemeKey,
    pub light_code_theme: &'a CodeThemeKey,
    pub dark_code_theme: &'a CodeThemeKey,
    pub typography: TypographyConfig,
    pub theme_rev: u64,
}

/// Shared Appearance & Typography panel body used by both the anchored toolbar Popover
/// and the `Cmd+,` keyboard dialog.
pub fn render_appearance_panel_content(
    ui: &mut Ui<'_>,
    props: &AppearanceDialogProps<'_>,
    active_tab: &mut AppearanceTab,
    out: &mut Vec<Command>,
) {
    let s = props.locale.strings();
    let entries = props.registry.entries();
    let code_entries = props.registry.code_entries();
    let theme = ui.theme();
    let win_h = ui.window_size().1;
    let body_max_h = if win_h > 0.0 {
        (win_h - 132.0).clamp(240.0, 560.0)
    } else {
        540.0
    };

    ui.column().w_fill().gap(10).children(|ui| {
        // Clean 2-tab switcher pinned at top so Themes and Typography/Code never feel crowded.
        ui.segmented(active_tab)
            .small()
            .w_fill()
            .aria_label(s.appearance_title)
            .children(|g| {
                g.item(AppearanceTab::Themes, s.appearance_tab_themes);
                g.item(AppearanceTab::Layout, s.appearance_tab_typography);
            });

        ui.scroll()
            .w_fill()
            .max_h(body_max_h)
            .scrollbar(cpui::Scrollbar::Auto)
            .gap(10)
            .children(|ui| match *active_tab {
            AppearanceTab::Themes => {
                // 1. Appearance mode (System / Light / Dark)
                ui.column().w_fill().gap(5).children(|ui| {
                    ui.text(s.appearance_mode_label).text_sm().font_semibold().muted();
                    let mut mode = props.appearance;
                    if ui
                        .segmented(&mut mode)
                        .small()
                        .w_fill()
                        .aria_label(s.appearance_mode_label)
                        .children(|g| {
                            g.item(AppearanceMode::System, s.appearance_auto);
                            g.item(AppearanceMode::Light, s.appearance_light);
                            g.item(AppearanceMode::Dark, s.appearance_dark);
                        })
                    {
                        out.push(Command::SetAppearance(mode));
                    }
                });

                // 2. Built-in Page Themes: 3 Light + 3 Dark in neat 3-column mini-card grids
                page_theme_card_grid(
                    ui,
                    s.theme_section_light,
                    entries,
                    |e| !e.is_dark && !e.is_custom,
                    props.light_theme,
                    !props.active_is_dark,
                    props.appearance == AppearanceMode::System,
                    props.locale,
                    props.theme_rev,
                    out,
                );

                page_theme_card_grid(
                    ui,
                    s.theme_section_dark,
                    entries,
                    |e| e.is_dark && !e.is_custom,
                    props.dark_theme,
                    props.active_is_dark,
                    props.appearance == AppearanceMode::System,
                    props.locale,
                    props.theme_rev,
                    out,
                );

                // Custom page themes (only shown if installed / imported from Theme Market)
                if entries.iter().any(|e| e.is_custom) {
                    custom_page_theme_grid(
                        ui,
                        s.theme_section_custom,
                        entries,
                        props.light_theme,
                        props.dark_theme,
                        props.active_is_dark,
                        props.appearance == AppearanceMode::System,
                        props.locale,
                        props.theme_rev,
                        out,
                    );
                }

                ui.separator();

                // 3. Code Theme (independently remembered for Light & Dark modes)
                let (code_section_title, active_code_key, active_page_key) = if props.active_is_dark
                {
                    (
                        s.code_theme_section_dark,
                        props.dark_code_theme,
                        props.dark_theme,
                    )
                } else {
                    (
                        s.code_theme_section_light,
                        props.light_code_theme,
                        props.light_theme,
                    )
                };
                let default_code_name = props.registry.effective_code_theme_name(
                    &CodeThemeKey::FollowPage,
                    active_page_key,
                    props.locale,
                );
                let is_follow = *active_code_key == CodeThemeKey::FollowPage;

                ui.column().w_fill().gap(6).children(|ui| {
                    ui.row().w_fill().items_center().gap(6).children(|ui| {
                        ui.text(code_section_title)
                            .text_sm()
                            .font_semibold()
                            .muted();
                        ui.spacer();
                        let follow_prefix = if props.locale == Locale::ZhCn {
                            "默认"
                        } else {
                            "Default"
                        };
                        let follow_lbl = format!("{follow_prefix} · {default_code_name}");
                        let follow_short = truncate_chars(&follow_lbl, 26);
                        let (_, resp) = ui
                            .row()
                            .px(8)
                            .py(3)
                            .rounded_full()
                            .bg(if is_follow {
                                theme.accent.alpha(0.14)
                            } else {
                                theme.muted.alpha(0.7)
                            })
                            .border(
                                1,
                                if is_follow {
                                    theme.accent.alpha(0.55)
                                } else {
                                    theme.border
                                },
                            )
                            .hover(|st| st.bg(theme.accent.alpha(0.18)))
                            .children_with_response(|ui| {
                                ui.text(follow_short.as_ref())
                                    .text_size(11)
                                    .font_semibold()
                                    .text_color(if is_follow {
                                        theme.accent
                                    } else {
                                        theme.muted_foreground
                                    });
                            });
                        ui.tooltip(
                            &resp,
                            format!("{}: {default_code_name}", s.code_theme_follow_page),
                        );
                        if resp.hovered() {
                            ui.set_cursor(CursorIcon::Pointer);
                        }
                        if resp.clicked() {
                            out.push(Command::SelectCodeTheme(CodeThemeKey::FollowPage));
                        }
                    });

                    // 2-column grid of compact code theme cards
                    let mut idx = 0usize;
                    while idx < code_entries.len() {
                        ui.row().w_fill().gap(6).children(|ui| {
                            for col in 0..2 {
                                let ci = idx + col;
                                if let Some(centry) = code_entries.get(ci) {
                                    let is_selected = &centry.key == active_code_key;
                                    render_code_theme_card(
                                        ui,
                                        ci,
                                        centry,
                                        is_selected,
                                        props.locale,
                                        props.theme_rev,
                                        out,
                                    );
                                } else {
                                    ui.column().fill();
                                }
                            }
                        });
                        idx += 2;
                    }
                });

                ui.separator();

                // 4. Clean Theme Market / Custom Theme utility footer
                ui.row().w_fill().gap(4).items_center().children(|ui| {
                    if ui
                        .button(s.import_theme_btn)
                        .icon(IconName::FilePlus)
                        .ghost()
                        .small()
                        .clicked()
                    {
                        out.push(Command::ImportThemeDialog);
                    }
                    ui.spacer();
                    if ui
                        .button(s.custom_themes_folder_btn)
                        .icon(IconName::FolderOpen)
                        .ghost()
                        .small()
                        .clicked()
                    {
                        out.push(Command::OpenThemesFolder);
                    }
                    if ui
                        .button(s.refresh_themes_btn)
                        .icon(IconName::Refresh)
                        .ghost()
                        .small()
                        .clicked()
                    {
                        out.push(Command::RefreshCustomThemes);
                    }
                });
            }
            AppearanceTab::Layout => {
                // 1. Page width
                ui.column().w_fill().gap(6).children(|ui| {
                    ui.text(s.typography_width_label)
                        .text_sm()
                        .font_semibold()
                        .muted();
                    let mut width = props.typography.column_width;
                    if ui
                        .segmented(&mut width)
                        .small()
                        .w_fill()
                        .aria_label(s.typography_width_label)
                        .children(|g| {
                            g.item(ColumnWidth::Narrow, s.width_narrow);
                            g.item(ColumnWidth::Standard, s.width_standard);
                            g.item(ColumnWidth::Wide, s.width_wide);
                        })
                    {
                        out.push(Command::SetColumnWidth(width));
                    }
                });

                // 2. Line spacing
                ui.column().w_fill().gap(6).children(|ui| {
                    ui.text(s.typography_spacing_label)
                        .text_sm()
                        .font_semibold()
                        .muted();
                    let mut spacing = props.typography.line_spacing;
                    if ui
                        .segmented(&mut spacing)
                        .small()
                        .w_fill()
                        .aria_label(s.typography_spacing_label)
                        .children(|g| {
                            g.item(LineSpacing::Compact, s.spacing_compact);
                            g.item(LineSpacing::Comfortable, s.spacing_comfortable);
                            g.item(LineSpacing::Relaxed, s.spacing_relaxed);
                        })
                    {
                        out.push(Command::SetLineSpacing(spacing));
                    }
                });

                // 3. Writing flow toggles
                ui.column().w_fill().gap(6).children(|ui| {
                    ui.text(s.flow_section_label)
                        .text_sm()
                        .font_semibold()
                        .muted();
                    ui.row().w_fill().gap(8).items_center().children(|ui| {
                        let mut focus = props.typography.focus_mode;
                        if toggle_chip_with_tip(ui, s.focus_badge, Some(s.focus_mode_label), &mut focus) {
                            out.push(Command::ToggleFocusMode);
                        }
                        let mut tw = props.typography.typewriter_mode;
                        if toggle_chip_with_tip(ui, s.typewriter_badge, Some(s.typewriter_mode_label), &mut tw) {
                            out.push(Command::ToggleTypewriterMode);
                        }
                    });
                });

                ui.separator();

                // 4. Code block appearance & behavior
                ui.column().w_fill().gap(8).children(|ui| {
                    ui.text(s.code_block_section_label)
                        .text_sm()
                        .font_semibold()
                        .muted();
                    let mut code_style = props.typography.code_block_style;
                    if ui
                        .segmented(&mut code_style)
                        .small()
                        .w_fill()
                        .aria_label(s.code_block_section_label)
                        .children(|g| {
                            g.item(CodeBlockStyle::MacWindow, s.code_style_macos);
                            g.item(CodeBlockStyle::Minimal, s.code_style_minimal);
                        })
                    {
                        out.push(Command::SetCodeBlockStyle(code_style));
                    }

                    ui.row().w_fill().gap(8).items_center().children(|ui| {
                        let mut line_nums = props.typography.code_line_numbers;
                        if toggle_chip(ui, s.code_line_numbers_label, &mut line_nums) {
                            out.push(Command::ToggleCodeLineNumbers);
                        }
                        let mut word_wrap = props.typography.code_word_wrap;
                        if toggle_chip(ui, s.code_word_wrap_label, &mut word_wrap) {
                            out.push(Command::ToggleCodeWordWrap);
                        }
                    });
                });
            }
        });
    });
}

const MODAL_DIALOGS: [&str; 8] = [
    "appearance",
    "quick_open",
    "all_tabs",
    "export_dialog",
    "export_complete",
    "update_available",
    "path_prompt",
    "delete_confirm",
];

/// Closes all non-confirmation modal dialogs except `keep` so modals never stack on top of each other.
pub fn close_other_dialogs(ui: &mut Ui<'_>, keep: Option<&str>) {
    for id in MODAL_DIALOGS {
        if keep != Some(id) {
            ui.close_dialog(id);
        }
    }
}

/// Returns true when any non-confirmation modal dialog is currently open.
pub fn any_modal_dialog_open(ui: &Ui<'_>) -> bool {
    MODAL_DIALOGS.iter().any(|id| ui.is_dialog_open(id))
}

pub fn show_appearance_dialog(
    ui: &mut Ui<'_>,
    trigger: &mut bool,
    props: &AppearanceDialogProps<'_>,
    active_tab: &mut AppearanceTab,
    out: &mut Vec<Command>,
) {
    if std::mem::take(trigger) {
        close_other_dialogs(ui, Some("appearance"));
        ui.open_dialog("appearance");
    }

    let s = props.locale.strings();
    ui.dialog("appearance")
        .title(s.appearance_title)
        .children(|ui| {
            ui.column().w(356).children(|ui| {
                render_appearance_panel_content(ui, props, active_tab, out);
            });
        });
}

#[derive(Debug, Default)]
pub struct ExportDialogState {
    pub trigger: bool,
    pub settings: ExportDialogSettings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportDialogDecision {
    None,
    Cancel,
    Confirm,
}

/// Modern in-app Export configuration modal for direct native PDF & standalone HTML export.
pub fn show_export_dialog(
    ui: &mut Ui<'_>,
    state: &mut ExportDialogState,
    locale: Locale,
    active_theme_label: &str,
    active_code_label: &str,
    active_is_dark: bool,
) -> ExportDialogDecision {
    if std::mem::take(&mut state.trigger) {
        close_other_dialogs(ui, Some("export_dialog"));
        ui.open_dialog("export_dialog");
    }

    let zh = locale == Locale::ZhCn;
    let title = if zh { "导出文稿" } else { "Export Document" };
    let mut decision = ExportDialogDecision::None;
    let win_h = ui.window_size().1;
    let compact_scroll = win_h > 0.0 && win_h < 540.0;

    ui.dialog("export_dialog").title(title).children(|ui| {
        let cfg = &mut state.settings;
        let is_pdf = cfg.format == ExportFormat::Pdf;
        let mut interacted = false;

        ui.column().w(432).gap(10).children(|ui| {
            let render_fields = |ui: &mut Ui<'_>, cfg: &mut ExportDialogSettings, interacted: &mut bool| {
                // 1. Export format (PDF / HTML)
                ui.column().w_fill().gap(5).children(|ui| {
                    ui.text(if zh { "导出格式" } else { "Format" })
                        .text_sm()
                        .font_bold()
                        .muted();
                    if ui
                        .segmented(&mut cfg.format)
                        .small()
                        .w_fill()
                        .aria_label("Export Format")
                        .children(|g| {
                            g.item(ExportFormat::Pdf, if zh { "PDF 文档" } else { "PDF Document" });
                            g.item(ExportFormat::Html, if zh { "独立 HTML" } else { "Standalone HTML" });
                        })
                    {
                        *interacted = true;
                    }
                });

                // 2. Theme preset for exported document
                ui.column().w_fill().gap(5).children(|ui| {
                    ui.text(if zh { "主题风格" } else { "Theme Style" })
                        .text_sm()
                        .font_bold()
                        .muted();
                    let mut theme_mode = match cfg.theme_choice {
                        ExportThemeChoice::PaperLight => 0u8,
                        ExportThemeChoice::FollowCurrent => 1u8,
                    };
                    let short_theme = truncate_chars(active_theme_label, 14);
                    let current_lbl = if zh {
                        format!("跟随当前（{short_theme}）")
                    } else {
                        format!("Current ({short_theme})")
                    };
                    if ui
                        .segmented(&mut theme_mode)
                        .small()
                        .w_fill()
                        .aria_label("Export Theme")
                        .children(|g| {
                            g.item(
                                0u8,
                                if zh {
                                    "正式纸白（原生）"
                                } else {
                                    "Formal Paper"
                                },
                            );
                            g.item(1u8, current_lbl.as_str());
                        })
                    {
                        cfg.theme_choice = if theme_mode == 0 {
                            ExportThemeChoice::PaperLight
                        } else {
                            ExportThemeChoice::FollowCurrent
                        };
                        *interacted = true;
                    }
                    if matches!(cfg.theme_choice, ExportThemeChoice::PaperLight) {
                        ui.text(if zh {
                            "纯净白底正式排版，代码块采用素雅线框，适合正式文档与打印。"
                        } else {
                            "Clean white paper with understated code frames for formal documents & print."
                        })
                        .text_size(11.5)
                        .muted();
                    } else {
                        let summary = if zh {
                            if is_pdf && active_is_dark {
                                format!("页面：{active_theme_label} · 代码：{active_code_label}（深色页面将铺满背景）")
                            } else {
                                format!("页面：{active_theme_label} · 代码：{active_code_label}")
                            }
                        } else if is_pdf && active_is_dark {
                            format!("Page: {active_theme_label} · Code: {active_code_label} (dark page background)")
                        } else {
                            format!("Page: {active_theme_label} · Code: {active_code_label}")
                        };
                        ui.text(summary).text_size(11.5).muted();
                    }
                });

                // 3. Page setup (PDF only)
                if is_pdf {
                    ui.row().w_fill().gap(12).children(|ui| {
                        ui.column().w_fill().gap(5).children(|ui| {
                            ui.text(if zh { "纸张大小" } else { "Paper Size" })
                                .text_sm()
                                .font_bold()
                                .muted();
                            if ui
                                .segmented(&mut cfg.paper)
                                .small()
                                .w_fill()
                                .aria_label("Paper Size")
                                .children(|g| {
                                    g.item(PaperSize::A4, "A4");
                                    g.item(PaperSize::Letter, "Letter");
                                    g.item(PaperSize::B5, "B5");
                                })
                            {
                                *interacted = true;
                            }
                        });
                        ui.column().w_fill().gap(5).children(|ui| {
                            ui.text(if zh { "页边距" } else { "Margins" })
                                .text_sm()
                                .font_bold()
                                .muted();
                            if ui
                                .segmented(&mut cfg.margins)
                                .small()
                                .w_fill()
                                .aria_label("Margins")
                                .children(|g| {
                                    g.item(PageMargins::Compact, if zh { "紧凑" } else { "Compact" });
                                    g.item(PageMargins::Standard, if zh { "标准" } else { "Standard" });
                                    g.item(PageMargins::Wide, if zh { "宽阔" } else { "Wide" });
                                })
                            {
                                *interacted = true;
                            }
                        });
                    });
                }

                // 4. Content & structure toggles (aligned 2-column grid, zero jitter on toggle)
                ui.column().w_fill().gap(5).children(|ui| {
                    ui.text(if zh { "内容与排版选项" } else { "Content & Layout" })
                        .text_sm()
                        .font_bold()
                        .muted();
                    ui.row().w_fill().gap(8).items_center().children(|ui| {
                        *interacted |= toggle_chip(
                            ui,
                            if zh { "目录页 TOC" } else { "Table of Contents" },
                            &mut cfg.include_toc,
                        );
                        *interacted |= toggle_chip(
                            ui,
                            if zh { "文档属性" } else { "Frontmatter" },
                            &mut cfg.include_frontmatter,
                        );
                    });
                    if is_pdf {
                        ui.row().w_fill().gap(8).items_center().children(|ui| {
                            *interacted |= toggle_chip(
                                ui,
                                if zh { "页眉与页码" } else { "Header & Page #" },
                                &mut cfg.include_header_footer,
                            );
                            *interacted |= toggle_chip(
                                ui,
                                if zh { "PDF 书签大纲" } else { "PDF Bookmarks" },
                                &mut cfg.include_bookmarks,
                            );
                        });
                    }
                });

                // 5. Post-export action
                ui.column().w_fill().gap(5).children(|ui| {
                    ui.text(if zh { "导出完成后" } else { "After Export" })
                        .text_sm()
                        .font_bold()
                        .muted();
                    if ui
                        .segmented(&mut cfg.post_action)
                        .small()
                        .w_fill()
                        .aria_label("After Export")
                        .children(|g| {
                            g.item(PostExportAction::Ask, if zh { "完成后提示" } else { "Ask" });
                            g.item(PostExportAction::OpenFile, if zh { "直接打开" } else { "Auto Open" });
                            g.item(PostExportAction::None, if zh { "仅保存" } else { "Save Only" });
                        })
                    {
                        *interacted = true;
                    }
                });
            };

            if compact_scroll {
                let body_h = (win_h - 168.0).max(160.0);
                ui.scroll().w_fill().h(body_h).gap(10).children(|ui| {
                    render_fields(ui, cfg, &mut interacted);
                });
            } else {
                ui.column().w_fill().gap(10).children(|ui| {
                    render_fields(ui, cfg, &mut interacted);
                });
            }

            ui.separator();

            // 6. Action buttons (pinned outside scroll container so always reachable at 680x460)
            ui.row().w_fill().gap(8).items_center().children(|ui| {
                ui.spacer();
                if ui.button(locale.strings().btn_cancel).ghost().small().clicked() {
                    decision = ExportDialogDecision::Cancel;
                }
                let cta = match (is_pdf, zh) {
                    (true, true) => "导出 PDF…",
                    (true, false) => "Export PDF…",
                    (false, true) => "导出 HTML…",
                    (false, false) => "Export HTML…",
                };
                if ui.button(cta).icon(IconName::Download).primary().small().clicked() {
                    decision = ExportDialogDecision::Confirm;
                }
            });

            if decision == ExportDialogDecision::None
                && !interacted
                && ui.input().preedit.is_empty()
                && ui.take_key(Key::Enter)
            {
                decision = ExportDialogDecision::Confirm;
            }
        });
    });

    if decision != ExportDialogDecision::None {
        ui.close_dialog("export_dialog");
        return decision;
    }
    if ui.dialog_dismissed("export_dialog") {
        return ExportDialogDecision::Cancel;
    }
    ExportDialogDecision::None
}

fn truncate_chars(s: &str, max_units: usize) -> Cow<'_, str> {
    let char_units = |ch: char| -> usize {
        if crate::export::fonts::is_wide_cjk(ch) { 2 } else { 1 }
    };
    let total: usize = s.chars().map(char_units).sum();
    if total <= max_units {
        return Cow::Borrowed(s);
    }
    let budget = max_units.saturating_sub(1);
    let mut out = String::new();
    let mut used = 0usize;
    for ch in s.chars() {
        let u = char_units(ch);
        if used + u > budget {
            break;
        }
        out.push(ch);
        used += u;
    }
    out.push('…');
    Cow::Owned(out)
}

fn toggle_chip(ui: &mut Ui<'_>, label: &str, value: &mut bool) -> bool {
    toggle_chip_with_tip(ui, label, None, value)
}

fn toggle_chip_with_tip(
    ui: &mut Ui<'_>,
    label: &str,
    tip: Option<&str>,
    value: &mut bool,
) -> bool {
    let text = if *value {
        format!("✓ {label}")
    } else {
        label.to_owned()
    };
    let mut btn = if *value {
        ui.button(text).primary().small().w_fill()
    } else {
        ui.button(text).outline().small().w_fill()
    };
    if let Some(tip) = tip {
        btn = btn.tooltip(tip);
    }
    if btn.clicked() {
        *value = !*value;
        return true;
    }
    false
}

#[derive(Debug, Default)]
pub struct ExportCompleteState {
    pub trigger: bool,
    pub format: Option<ExportFormat>,
    pub path: Option<PathBuf>,
}

impl ExportCompleteState {
    pub fn open(&mut self, format: ExportFormat, path: PathBuf) {
        self.format = Some(format);
        self.path = Some(path);
        self.trigger = true;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportCompleteDecision {
    None,
    Close,
    OpenFile,
    Reveal,
}

/// Typora-style post-export completion modal letting the user freely choose Open / Reveal / Close.
pub fn show_export_complete_dialog(
    ui: &mut Ui<'_>,
    state: &mut ExportCompleteState,
    locale: Locale,
) -> ExportCompleteDecision {
    if std::mem::take(&mut state.trigger) {
        close_other_dialogs(ui, Some("export_complete"));
        ui.open_dialog("export_complete");
    }

    let zh = locale == Locale::ZhCn;
    let title = match (state.format, zh) {
        (Some(ExportFormat::Pdf), true) => "PDF 导出完成",
        (Some(ExportFormat::Pdf), false) => "PDF Exported",
        (Some(ExportFormat::Html), true) => "HTML 导出完成",
        (Some(ExportFormat::Html), false) => "HTML Exported",
        (None, true) => "导出完成",
        (None, false) => "Export Complete",
    };

    let mut decision = ExportCompleteDecision::None;

    ui.dialog("export_complete").title(title).children(|ui| {
        let file_name = state
            .path
            .as_deref()
            .and_then(|p| p.file_name())
            .and_then(|s| s.to_str())
            .unwrap_or("");
        let parent_dir = state
            .path
            .as_deref()
            .map(|p| format_display_dir(p, 48))
            .unwrap_or_default();

        ui.column().w(400).gap(14).children(|ui| {
            ui.column().w_fill().gap(4).children(|ui| {
                ui.text(if zh {
                    format!("已保存到「{file_name}」")
                } else {
                    format!("Saved to \"{file_name}\"")
                })
                .text_sm()
                .font_semibold();
                if !parent_dir.is_empty() {
                    ui.text(&parent_dir).text_sm().muted().truncate();
                }
            });

            ui.row().w_fill().gap(8).items_center().children(|ui| {
                let reveal_lbl = if cfg!(target_os = "macos") {
                    if zh { "在访达中显示" } else { "Reveal in Finder" }
                } else if zh {
                    "打开所在位置"
                } else {
                    "Reveal in Explorer"
                };
                if ui
                    .button(reveal_lbl)
                    .icon(IconName::ExternalLink)
                    .outline()
                    .small()
                    .clicked()
                {
                    decision = ExportCompleteDecision::Reveal;
                }
                ui.spacer();
                if ui
                    .button(if zh { "关闭" } else { "Close" })
                    .ghost()
                    .small()
                    .clicked()
                {
                    decision = ExportCompleteDecision::Close;
                }
                if ui
                    .button(if zh { "打开文件" } else { "Open File" })
                    .icon(IconName::FileOpen)
                    .primary()
                    .small()
                    .clicked()
                {
                    decision = ExportCompleteDecision::OpenFile;
                }
            });

            if decision == ExportCompleteDecision::None
                && ui.input().preedit.is_empty()
                && ui.take_key(Key::Enter)
            {
                decision = ExportCompleteDecision::OpenFile;
            }
        });
    });

    if decision != ExportCompleteDecision::None {
        ui.close_dialog("export_complete");
        return decision;
    }
    if ui.dialog_dismissed("export_complete") {
        return ExportCompleteDecision::Close;
    }
    ExportCompleteDecision::None
}

#[allow(clippy::too_many_arguments)]
fn page_theme_card_grid(
    ui: &mut Ui<'_>,
    title: &str,
    entries: &[ThemeEntry],
    predicate: impl Fn(&ThemeEntry) -> bool,
    selected_key: &ThemeKey,
    group_is_active: bool,
    show_paired_mark: bool,
    locale: Locale,
    theme_rev: u64,
    out: &mut Vec<Command>,
) {
    let matched: Vec<(usize, &ThemeEntry)> = entries
        .iter()
        .enumerate()
        .filter(|(_, e)| predicate(e))
        .collect();
    if matched.is_empty() {
        return;
    }
    ui.column().w_fill().gap(6).children(|ui| {
        ui.text(title).text_sm().font_semibold().muted();
        let mut i = 0usize;
        while i < matched.len() {
            ui.row().w_fill().gap(8).children(|ui| {
                for col in 0..3 {
                    if let Some(&(idx, entry)) = matched.get(i + col) {
                        let is_selected = &entry.key == selected_key;
                        let is_active = group_is_active && is_selected;
                        let is_paired = !group_is_active && show_paired_mark && is_selected;
                        render_page_theme_card(
                            ui, idx, entry, is_active, is_paired, locale, theme_rev, out,
                        );
                    } else {
                        ui.column().fill();
                    }
                }
            });
            i += 3;
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn custom_page_theme_grid(
    ui: &mut Ui<'_>,
    title: &str,
    entries: &[ThemeEntry],
    light_key: &ThemeKey,
    dark_key: &ThemeKey,
    active_is_dark: bool,
    show_paired_mark: bool,
    locale: Locale,
    theme_rev: u64,
    out: &mut Vec<Command>,
) {
    let matched: Vec<(usize, &ThemeEntry)> = entries
        .iter()
        .enumerate()
        .filter(|(_, e)| e.is_custom)
        .collect();
    if matched.is_empty() {
        return;
    }
    ui.column().w_fill().gap(6).children(|ui| {
        ui.text(title).text_sm().font_semibold().muted();
        let mut i = 0usize;
        while i < matched.len() {
            ui.row().w_fill().gap(8).children(|ui| {
                for col in 0..3 {
                    if let Some(&(idx, entry)) = matched.get(i + col) {
                        let matches_slot = if entry.is_dark {
                            &entry.key == dark_key
                        } else {
                            &entry.key == light_key
                        };
                        let is_active = matches_slot && (entry.is_dark == active_is_dark);
                        let is_paired =
                            matches_slot && show_paired_mark && (entry.is_dark != active_is_dark);
                        render_page_theme_card(
                            ui, idx, entry, is_active, is_paired, locale, theme_rev, out,
                        );
                    } else {
                        ui.column().fill();
                    }
                }
            });
            i += 3;
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn render_page_theme_card(
    ui: &mut Ui<'_>,
    idx: usize,
    entry: &ThemeEntry,
    is_active: bool,
    is_paired: bool,
    locale: Locale,
    theme_rev: u64,
    out: &mut Vec<Command>,
) {
    let ui_theme = ui.theme();
    let border_col = if is_active {
        ui_theme.accent
    } else if is_paired {
        ui_theme.accent.alpha(0.45)
    } else {
        ui_theme.border
    };
    let card_bg = if is_active {
        ui_theme.accent.alpha(0.08)
    } else {
        ui_theme.surface.alpha(0.55)
    };
    let hover_bg = if is_active {
        ui_theme.accent.alpha(0.11)
    } else {
        ui_theme.muted.alpha(0.75)
    };

    ui.key(&entry.key, |ui| {
        let (_, resp) = ui
            .column()
            .fill()
            .p(5)
            .gap(5)
            .rounded(8)
            .bg(card_bg)
            .border(if is_active { 1.5 } else { 1.0 }, border_col)
            .hover(|st| st.bg(hover_bg))
            .children_with_response(|ui| {
                ui.column().w_fill().h(38).children(|ui| {
                    ui.custom_area(
                        THEME_SWATCH_BASE_TAG + idx as u32,
                        Sizing::FILL,
                        Sizing::FILL,
                    )
                    .revision(theme_rev)
                    .pointer_events_none()
                    .response();
                });
                ui.row().w_fill().items_center().gap(4).px(2).children(|ui| {
                    let label = truncate_chars(entry.card_name(locale), 10);
                    let txt = ui.text(label.as_ref()).text_size(11.5).truncate();
                    if is_active {
                        txt.font_semibold().text_color(ui_theme.foreground);
                    } else {
                        txt.text_color(ui_theme.muted_foreground);
                    }
                    ui.spacer();
                    if is_active {
                        ui.row().size(6, 6).rounded_full().bg(ui_theme.accent);
                    } else if is_paired {
                        ui.row()
                            .size(5, 5)
                            .rounded_full()
                            .bg(ui_theme.accent.alpha(0.45));
                    }
                });
            });
        if let Some(author) = &entry.author {
            ui.tooltip(&resp, format!("{} · {author}", entry.display_name(locale)));
        }
        if resp.hovered() {
            ui.set_cursor(CursorIcon::Pointer);
        }
        if resp.clicked() {
            out.push(Command::SelectTheme(entry.key.clone()));
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn render_code_theme_card(
    ui: &mut Ui<'_>,
    idx: usize,
    entry: &CodeThemeEntry,
    is_selected: bool,
    locale: Locale,
    theme_rev: u64,
    out: &mut Vec<Command>,
) {
    let ui_theme = ui.theme();
    let border_col = if is_selected {
        ui_theme.accent
    } else {
        ui_theme.border
    };
    let card_bg = if is_selected {
        ui_theme.accent.alpha(0.09)
    } else {
        ui_theme.surface.alpha(0.55)
    };
    let hover_bg = if is_selected {
        ui_theme.accent.alpha(0.13)
    } else {
        ui_theme.muted.alpha(0.75)
    };

    ui.key(&entry.key, |ui| {
        let (_, resp) = ui
            .row()
            .fill()
            .h(38)
            .px(6)
            .py(5)
            .gap(7)
            .items_center()
            .rounded(7)
            .bg(card_bg)
            .border(if is_selected { 1.5 } else { 1.0 }, border_col)
            .hover(|st| st.bg(hover_bg))
            .children_with_response(|ui| {
                ui.column().w(44).h(26).children(|ui| {
                    ui.custom_area(
                        CODE_THEME_SWATCH_BASE_TAG + idx as u32,
                        Sizing::FILL,
                        Sizing::FILL,
                    )
                    .revision(theme_rev)
                    .pointer_events_none()
                    .response();
                });
                let label = truncate_chars(entry.display_name(locale), 15);
                let txt = ui.text(label.as_ref()).text_size(11.5).truncate();
                if is_selected {
                    txt.font_semibold().text_color(ui_theme.foreground);
                } else {
                    txt.text_color(ui_theme.muted_foreground);
                }
            });
        if let Some(author) = &entry.author {
            ui.tooltip(&resp, format!("{} · {author}", entry.display_name(locale)));
        }
        if resp.hovered() {
            ui.set_cursor(CursorIcon::Pointer);
        }
        if resp.clicked() {
            out.push(Command::SelectCodeTheme(entry.key.clone()));
        }
    });
}

/// Paints a refined mini-page preview card reflecting the theme's canvas, heading decoration,
/// prose tone, and quote accent.
pub fn paint_theme_swatch(frame: &mut Frame<'_>, rect: Rect, entry: &ThemeEntry) {
    let spec = entry.spec;
    let r = Rect::new(
        rect.x + 0.5,
        rect.y + 0.5,
        (rect.w - 1.0).max(8.0),
        (rect.h - 1.0).max(8.0),
    );
    frame.rounded(r, 5.0, spec.ui.background);
    frame.stroke_rounded(r, 5.0, StrokeStyle::new(1.0), spec.ui.border, rect);

    let pad_x = r.x + 7.0;
    let inner_w = (r.w - 14.0).max(10.0);

    // Mini heading bar reflecting `heading_style`
    let h_y = r.y + 7.0;
    match spec.heading_style {
        HeadingStyle::Bar => {
            frame.rounded(Rect::new(pad_x, h_y, 2.5, 5.0), 1.0, spec.ui.accent);
            frame.rounded(
                Rect::new(pad_x + 5.0, h_y + 0.5, inner_w * 0.54, 4.0),
                1.5,
                spec.heading,
            );
        }
        HeadingStyle::Rule => {
            frame.rounded(
                Rect::new(pad_x, h_y, inner_w * 0.52, 4.0),
                1.5,
                spec.heading,
            );
            frame.rect(
                Rect::new(pad_x, h_y + 6.0, inner_w, 1.0),
                spec.heading_rule,
            );
        }
        HeadingStyle::Clean => {
            frame.rounded(
                Rect::new(pad_x, h_y, inner_w * 0.58, 4.0),
                1.5,
                spec.heading,
            );
        }
    }

    // Two subtle prose lines
    let p_y = r.y + 17.5;
    frame.rounded(
        Rect::new(pad_x, p_y, inner_w * 0.9, 2.5),
        1.0,
        spec.ui.foreground.alpha(0.42),
    );
    frame.rounded(
        Rect::new(pad_x, p_y + 5.0, inner_w * 0.68, 2.5),
        1.0,
        spec.ui.foreground.alpha(0.28),
    );

    // Mini quote strip + accent dot
    let q_y = r.y + 28.0;
    if spec.quote_style == QuoteStyle::Tinted {
        frame.rounded(Rect::new(pad_x, q_y, inner_w, 5.5), 2.0, spec.quote_bg);
    }
    frame.rounded(Rect::new(pad_x, q_y, 2.0, 5.5), 1.0, spec.quote_bar);
    frame.rounded(
        Rect::new(pad_x + 5.0, q_y + 1.5, inner_w * 0.48, 2.5),
        1.0,
        spec.link.alpha(0.75),
    );
}

/// Paints a crisp mini macOS-style code block preview showing background, traffic-light dots,
/// and representative syntax token colors.
pub fn paint_code_theme_swatch(frame: &mut Frame<'_>, rect: Rect, entry: &CodeThemeEntry) {
    let p = entry.palette;
    let r = Rect::new(
        rect.x + 0.5,
        rect.y + 0.5,
        (rect.w - 1.0).max(8.0),
        (rect.h - 1.0).max(8.0),
    );
    frame.rounded(r, 4.5, p.background);
    frame.rounded(Rect::new(r.x, r.y, r.w, 8.0), [4.5, 4.5, 0.0, 0.0], p.header_bg);
    frame.stroke_rounded(r, 4.5, StrokeStyle::new(1.0), p.border, rect);

    // Tiny macOS dots
    for (i, col) in [
        cpui::Color::hex(0xff5f56),
        cpui::Color::hex(0xffbd2e),
        cpui::Color::hex(0x27c93f),
    ]
    .into_iter()
    .enumerate()
    {
        frame.rounded(
            Rect::new(r.x + 3.5 + i as f32 * 4.5, r.y + 2.5, 3.0, 3.0),
            1.5,
            col,
        );
    }

    // Two crisp mini syntax lines
    let lx = r.x + 4.5;
    let y1 = r.y + 12.0;
    frame.rounded(Rect::new(lx, y1, 9.0, 2.5), 1.0, p.keyword);
    frame.rounded(Rect::new(lx + 11.5, y1, 13.0, 2.5), 1.0, p.function);
    frame.rounded(Rect::new(lx + 27.0, y1, 7.0, 2.5), 1.0, p.type_name);

    let y2 = r.y + 17.5;
    frame.rounded(Rect::new(lx + 4.0, y2, 11.0, 2.5), 1.0, p.property);
    frame.rounded(Rect::new(lx + 17.5, y2, 16.0, 2.5), 1.0, p.string);
}

#[derive(Debug, Default)]
pub struct QuickOpenState {
    pub trigger: bool,
    pub query: String,
    pub selected: usize,
    results: Vec<QuickOpenRow>,
    results_key: Option<(u64, u64, Locale)>,
    cached_query: String,
    recent: Vec<RecentFile>,
    outline: Option<Arc<[OutlineItem]>>,
}

impl QuickOpenState {
    pub fn open(&mut self) {
        self.trigger = true;
        self.query.clear();
        self.selected = 0;
        self.results_key = None;
    }

    /// 仅在查询或对应来源变化后重新筛选，文件模式无需读取大纲。
    fn refresh(&mut self, props: QuickOpenProps<'_, impl FnOnce() -> Option<Arc<[OutlineItem]>>>) -> bool {
        let query = self.query.trim();
        if let Some(title) = query.strip_prefix('#') {
            let outline = (props.outline)();
            let unchanged = match (&self.outline, &outline) {
                (Some(old), Some(new)) => Arc::ptr_eq(old, new),
                (None, None) => true,
                _ => false,
            };
            if unchanged && self.cached_query == query {
                return false;
            }
            self.results = quick_heading_rows(outline.as_deref().unwrap_or_default(), title.trim());
            self.outline = outline;
        } else {
            let key = (props.workspace.revision, props.tab_revision, props.locale);
            let recent_changed = self.recent != props.recent;
            if self.results_key == Some(key) && self.cached_query == query && !recent_changed {
                return false;
            }
            self.results = quick_file_rows(props.workspace, props.tabs, props.recent, query);
            self.results_key = Some(key);
            if recent_changed {
                props.recent.clone_into(&mut self.recent);
            }
            self.outline = None;
        }
        query.clone_into(&mut self.cached_query);
        self.selected = self.selected.min(self.results.len().saturating_sub(1));
        true
    }
}

pub fn show_quick_open_dialog(
    ui: &mut Ui<'_>,
    state: &mut QuickOpenState,
    props: QuickOpenProps<'_, impl FnOnce() -> Option<Arc<[OutlineItem]>>>,
    out: &mut Vec<Command>,
) {
    let opening = std::mem::take(&mut state.trigger);
    if opening {
        close_other_dialogs(ui, Some("quick_open"));
        ui.open_dialog("quick_open");
    }

    let open = ui.is_dialog_open("quick_open");
    let mut picked = None;
    let s = props.locale.strings();
    let (workspace, tabs, recent) = (props.workspace, props.tabs, props.recent);
    ui.dialog("quick_open")
        .title(s.quick_open_title)
        .children(|ui| {
            // 输入法选择候选词时不移动结果，也不打开文稿。
            let navigating = ui.input().preedit.is_empty();
            let mut move_down = navigating && ui.take_key(Key::Down);
            let mut move_up = navigating && ui.take_key(Key::Up);
            let enter_pressed = navigating && ui.take_key(Key::Enter);

            let search = ui
                .text_input(&mut state.query)
                .placeholder(s.quick_open_placeholder)
                .autofocus()
                .response();
            if search.changed() {
                state.selected = 0;
                move_down = false;
                move_up = false;
            }

            // CPUI 淡出期间仍会绘制内容，只显示缓存，避免读到切换后的文稿。
            let refreshed = open && state.refresh(props);
            let matches = &state.results;
            let visible_count = matches.len();

            if visible_count > 0 {
                if move_down {
                    state.selected = (state.selected + 1) % visible_count;
                }
                if move_up {
                    state.selected = (state.selected + visible_count - 1) % visible_count;
                }
                if enter_pressed && !search.changed() {
                    picked = Some(matches[state.selected].target);
                }
            }

            ui.separator();

            let compact = ui.theme().compact();
            ui.with_theme(compact, |ui| {
                ui.scroll().w(440).h(280).gap(2).children(|ui| {
                    if visible_count == 0 {
                        let message = if state.query.trim_start().starts_with('#') {
                            s.quick_open_heading_empty
                        } else if workspace.root.is_none() && tabs.is_empty() && recent.is_empty() {
                            s.quick_open_need_folder
                        } else {
                            s.quick_open_empty
                        };
                        ui.text(message).text_sm().muted().m(8);
                    } else {
                        let mut cur = state.selected;
                        for (i, row) in matches.iter().enumerate() {
                            ui.key(row.target, |ui| {
                                let item = ui.sidebar_item(&mut cur, i, &row.label);
                                let resp = match row.target {
                                    QuickTarget::Tab { position, .. } => item.icon(IconName::Layers).badge(format_args!("{} · {position}", s.quick_open_open_tab)),
                                    QuickTarget::Recent(_) => item.icon(IconName::History).badge(s.quick_open_recent),
                                    QuickTarget::File(_) => item.icon(IconName::FileMarkdown),
                                    QuickTarget::Heading { line, level } => item.icon(IconName::Hash).badge(format_args!("H{level} · {}", line + 1)),
                                }.response();
                                if (opening || move_down || move_up || search.changed() || refreshed) && i == state.selected {
                                    ui.scroll_into_view(&resp);
                                }
                                if resp.clicked() || resp.changed() {
                                    picked = Some(row.target);
                                }
                            });
                        }
                    }
                });
            });
        });

    if open && let Some(target) = picked {
        ui.close_dialog("quick_open");
        out.push(match target {
            QuickTarget::Tab { id, .. } => Command::JumpToTab(id),
            QuickTarget::Recent(index) => Command::JumpToFile(recent[index].path.clone()),
            QuickTarget::File(index) => Command::JumpToFile(workspace.flat_files[index].path.clone()),
            QuickTarget::Heading { line, .. } => Command::JumpToLine(line),
        });
    }
    if !open && state.outline.take().is_some() {
        state.cached_query.clear();
        state.results_key = None;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnsavedDecision {
    None,
    Cancel,
    Discard,
    Save,
}

pub fn show_unsaved_dialog(
    ui: &mut Ui<'_>,
    trigger: &mut bool,
    doc_label: &str,
    locale: Locale,
) -> UnsavedDecision {
    if std::mem::take(trigger) {
        close_other_dialogs(ui, None);
        ui.open_dialog("unsaved_changes");
    }
    let s = locale.strings();
    let mut decision = UnsavedDecision::None;
    ui.dialog("unsaved_changes")
        .title(s.unsaved_title)
        .children(|ui| {
            ui.column().w_fill().gap(14).children(|ui| {
                ui.text(format_args!(
                    "{}{doc_label}{}",
                    s.unsaved_prompt_prefix, s.unsaved_prompt_suffix
                ))
                .text_sm();
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    if ui.button(s.btn_discard).danger().small().clicked() {
                        decision = UnsavedDecision::Discard;
                    }
                    ui.spacer();
                    if ui.button(s.btn_cancel).ghost().small().clicked() {
                        decision = UnsavedDecision::Cancel;
                    }
                    if ui.button(s.btn_save).primary().small().clicked() {
                        decision = UnsavedDecision::Save;
                    }
                });
            });
        });

    if decision != UnsavedDecision::None {
        ui.close_dialog("unsaved_changes");
        return decision;
    }
    if ui.dialog_dismissed("unsaved_changes") {
        return UnsavedDecision::Cancel;
    }
    UnsavedDecision::None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictDecision {
    None,
    Cancel,
    Reload,
    SaveAs,
    Overwrite,
}

pub fn show_conflict_dialog(
    ui: &mut Ui<'_>,
    trigger: &mut bool,
    doc_label: &str,
    locale: Locale,
) -> ConflictDecision {
    if std::mem::take(trigger) {
        close_other_dialogs(ui, None);
        ui.open_dialog("external_conflict");
    }
    let s = locale.strings();
    let mut decision = ConflictDecision::None;
    ui.dialog("external_conflict")
        .title(s.conflict_title)
        .children(|ui| {
            ui.column().w_fill().gap(14).children(|ui| {
                ui.text(format_args!(
                    "{}{doc_label}{}",
                    s.conflict_prompt_prefix, s.conflict_prompt_suffix
                ))
                .text_sm();
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    if ui.button(s.btn_overwrite).danger().small().clicked() {
                        decision = ConflictDecision::Overwrite;
                    }
                    if ui.button(s.btn_reload_disk).outline().small().clicked() {
                        decision = ConflictDecision::Reload;
                    }
                    ui.spacer();
                    if ui.button(s.btn_cancel).ghost().small().clicked() {
                        decision = ConflictDecision::Cancel;
                    }
                    if ui.button(s.btn_save_as).primary().small().clicked() {
                        decision = ConflictDecision::SaveAs;
                    }
                });
            });
        });

    if decision != ConflictDecision::None {
        ui.close_dialog("external_conflict");
        return decision;
    }
    if ui.dialog_dismissed("external_conflict") {
        return ConflictDecision::Cancel;
    }
    ConflictDecision::None
}

#[derive(Debug, Default)]
pub struct AllTabsState {
    pub trigger: bool,
    pub query: String,
    pub selected: usize,
    cached_key: Option<(u64, String)>,
    cached_indices: Vec<usize>,
}

impl AllTabsState {
    pub fn open_with_active(&mut self, active_idx: usize) {
        self.trigger = true;
        self.query.clear();
        self.selected = active_idx;
        self.cached_key = None;
    }

    fn filtered_indices(&mut self, tabs: &[TabItemView], tab_revision: u64) -> &[usize] {
        let q = self.query.trim();
        let cache_hit = self
            .cached_key
            .as_ref()
            .is_some_and(|(rev, prev_q)| *rev == tab_revision && prev_q == q);
        if !cache_hit {
            self.cached_indices.clear();
            if q.is_empty() {
                self.cached_indices.extend(0..tabs.len());
            } else {
                let mut scored: Vec<(i32, usize)> = tabs
                    .iter()
                    .enumerate()
                    .filter_map(|(i, t)| {
                        let s_title = fuzzy_score(q, &t.title).map(|v| v + 20);
                        let s_sub = t.subtitle.as_deref().and_then(|sub| fuzzy_score(q, sub));
                        let best = match (s_title, s_sub) {
                            (Some(a), Some(b)) => Some(a.max(b)),
                            (a, b) => a.or(b),
                        }?;
                        Some((best, i))
                    })
                    .collect();
                scored.sort_by_key(|a| std::cmp::Reverse(a.0));
                self.cached_indices.extend(scored.into_iter().map(|(_, i)| i));
            }
            self.cached_key = Some((tab_revision, q.to_owned()));
        }
        &self.cached_indices
    }
}

/// Visual overview & fuzzy switcher for all currently open tabs (`Cmd+Shift+\`).
pub fn show_all_tabs_dialog(
    ui: &mut Ui<'_>,
    state: &mut AllTabsState,
    tabs: &[TabItemView],
    tab_revision: u64,
    locale: Locale,
    out: &mut Vec<Command>,
) {
    if std::mem::take(&mut state.trigger) {
        close_other_dialogs(ui, Some("all_tabs"));
        ui.open_dialog("all_tabs");
    }
    if tabs.is_empty() && ui.is_dialog_open("all_tabs") {
        ui.close_dialog("all_tabs");
        return;
    }

    let s = locale.strings();
    let theme = ui.theme();
    let mut picked_id: Option<u64> = None;
    let mut close_id: Option<u64> = None;
    let mut close_dialog = false;

    ui.dialog("all_tabs")
        .title(s.all_tabs_title)
        .children(|ui| {
            // 输入法选择候选词时不移动结果，也不打开文稿。
            let navigating = ui.input().preedit.is_empty();
            let mut move_down = navigating && ui.take_key(Key::Down);
            let mut move_up = navigating && ui.take_key(Key::Up);
            let enter_pressed = navigating && ui.take_key(Key::Enter);

            let search = ui
                .text_input(&mut state.query)
                .placeholder(s.all_tabs_placeholder)
                .autofocus()
                .response();
            if search.changed() {
                state.selected = 0;
                move_down = false;
                move_up = false;
            }

            let count = state.filtered_indices(tabs, tab_revision).len();
            let nav_moved = move_down || move_up;
            if count > 0 {
                if move_down {
                    state.selected = (state.selected + 1) % count;
                }
                if move_up {
                    state.selected = (state.selected + count - 1) % count;
                }
                state.selected = state.selected.min(count - 1);
                if enter_pressed && !search.changed() {
                    let tab_idx = state.cached_indices[state.selected];
                    if let Some(tab) = tabs.get(tab_idx) {
                        picked_id = Some(tab.id);
                        close_dialog = true;
                    }
                }
            }

            ui.separator();

            let compact = ui.theme().compact();
            ui.with_theme(compact, |ui| {
                ui.scroll().w_fill().h(300).gap(4).children(|ui| {
                    if state.cached_indices.is_empty() {
                        ui.text(s.all_tabs_empty).text_sm().muted().m(8);
                    } else {
                        for (i, &tab_idx) in state.cached_indices.iter().enumerate() {
                            let Some(tab) = tabs.get(tab_idx) else {
                                continue;
                            };
                            let is_sel = i == state.selected;
                            let row_bg = if is_sel {
                                theme.accent.alpha(0.12)
                            } else if tab.is_active {
                                theme.muted.alpha(0.55)
                            } else {
                                theme.surface
                            };
                            let border = if is_sel {
                                theme.accent.alpha(0.45)
                            } else {
                                theme.border.alpha(0.6)
                            };
                            ui.key(tab.id, |ui| {
                                let (_, resp) = ui
                                    .row()
                                    .w_fill()
                                    .px(10)
                                    .py(7)
                                    .gap(8)
                                    .items_center()
                                    .bg(row_bg)
                                    .border(1, border)
                                    .rounded(6)
                                    .hover(|st| st.bg(theme.muted.alpha(0.75)))
                                    .children_with_response(|ui| {
                                        ui.icon(IconName::FileMarkdown);
                                        ui.column().w_fill().gap(1).children(|ui| {
                                            ui.row().w_fill().gap(6).items_center().children(|ui| {
                                                ui.text(&tab.title)
                                                    .text_sm()
                                                    .font_semibold()
                                                    .truncate();
                                                if tab.is_dirty {
                                                    ui.text("•")
                                                        .text_sm()
                                                        .font_bold()
                                                        .text_color(theme.accent);
                                                }
                                                if tab.external_conflict {
                                                    ui.text("!")
                                                        .text_sm()
                                                        .font_bold()
                                                        .text_color(theme.warning);
                                                }
                                            });
                                            ui.row().w_fill().gap(8).items_center().children(|ui| {
                                                if let Some(ref sub) = tab.subtitle {
                                                    ui.text(sub).text_sm().muted().truncate();
                                                }
                                                ui.spacer();
                                                ui.text(format_tab_words(locale, tab.word_count))
                                                    .text_sm()
                                                    .muted();
                                            });
                                        });
                                        if ui
                                            .button("")
                                            .icon(IconName::Close)
                                            .ghost()
                                            .small()
                                            .tooltip(s.close_tab_tip)
                                            .clicked()
                                        {
                                            close_id = Some(tab.id);
                                        }
                                    });
                                if nav_moved && is_sel {
                                    ui.scroll_into_view(&resp);
                                }
                                if resp.hovered() {
                                    ui.set_cursor(CursorIcon::Pointer);
                                }
                                if resp.clicked() {
                                    picked_id = Some(tab.id);
                                    close_dialog = true;
                                }
                            });
                        }
                    }
                });
            });
        });

    if close_dialog {
        ui.close_dialog("all_tabs");
    }
    if let Some(id) = close_id {
        out.push(Command::CloseTab(id));
    }
    if let Some(id) = picked_id {
        out.push(Command::SwitchTab(id));
    }
}

#[derive(Debug, Clone)]
pub enum PathPromptKind {
    NewFile(PathBuf),
    NewFolder(PathBuf),
    Rename(PathBuf),
}

#[derive(Debug, Default)]
pub struct PathPromptState {
    pub trigger: bool,
    pub select_stem_on_open: bool,
    pub kind: Option<PathPromptKind>,
    pub value: String,
    pub error: Option<String>,
}

impl PathPromptState {
    pub fn open(&mut self, kind: PathPromptKind, initial_value: String) {
        self.select_stem_on_open = matches!(kind, PathPromptKind::Rename(ref p) if p.is_file());
        self.kind = Some(kind);
        self.value = initial_value;
        self.error = None;
        self.trigger = true;
    }

    pub fn clear(&mut self) {
        self.kind = None;
        self.value.clear();
        self.error = None;
        self.select_stem_on_open = false;
    }
}

#[derive(Debug, Clone)]
pub struct PathPromptSubmit {
    pub kind: PathPromptKind,
    pub value: String,
}

pub fn show_path_prompt_dialog(
    ui: &mut Ui<'_>,
    state: &mut PathPromptState,
    locale: Locale,
) -> Option<PathPromptSubmit> {
    if std::mem::take(&mut state.trigger) {
        close_other_dialogs(ui, Some("path_prompt"));
        ui.open_dialog("path_prompt");
    }
    if !ui.is_dialog_open("path_prompt") {
        if state.kind.is_some() {
            state.clear();
        }
        return None;
    }
    let kind = state.kind.clone()?;
    let s = locale.strings();
    let (title, placeholder, ok_label) = match &kind {
        PathPromptKind::NewFile(_) => (s.dlg_new_file_title, s.dlg_new_file_placeholder, s.btn_create),
        PathPromptKind::NewFolder(_) => {
            (s.dlg_new_folder_title, s.dlg_new_folder_placeholder, s.btn_create)
        }
        PathPromptKind::Rename(_) => {
            (s.dlg_rename_title, s.dlg_rename_placeholder, s.btn_confirm_rename)
        }
    };

    let mut submit = false;
    let mut cancel = false;

    ui.dialog("path_prompt")
        .title(title)
        .children(|ui| {
            ui.column().w_fill().gap(12).children(|ui| {
                let input = ui
                    .text_input(&mut state.value)
                    .placeholder(placeholder)
                    .autofocus()
                    .response();
                if std::mem::take(&mut state.select_stem_on_open) && !state.value.is_empty() {
                    let stem_end = state
                        .value
                        .rfind('.')
                        .filter(|&dot| dot > 0)
                        .unwrap_or(state.value.len());
                    ui.focus(&input);
                    ui.select_text(&input, 0..stem_end);
                }
                if input.changed() {
                    state.error = None;
                }
                if input.submitted() {
                    submit = true;
                }
                if let Some(ref err) = state.error {
                    let danger = ui.theme().danger;
                    ui.text(err).text_sm().text_color(danger);
                }
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    ui.spacer();
                    if ui.button(s.btn_cancel).ghost().small().clicked() {
                        cancel = true;
                    }
                    if ui.button(ok_label).primary().small().clicked() {
                        submit = true;
                    }
                });
            });
        });

    if cancel || ui.dialog_dismissed("path_prompt") {
        ui.close_dialog("path_prompt");
        state.clear();
        return None;
    }
    if submit {
        return Some(PathPromptSubmit {
            kind,
            value: state.value.clone(),
        });
    }
    None
}

#[derive(Debug, Default)]
pub struct DeleteConfirmState {
    pub trigger: bool,
    pub target: Option<PathBuf>,
}

impl DeleteConfirmState {
    pub fn open(&mut self, target: PathBuf) {
        self.target = Some(target);
        self.trigger = true;
    }
}

pub fn show_delete_confirm_dialog(
    ui: &mut Ui<'_>,
    state: &mut DeleteConfirmState,
    locale: Locale,
) -> Option<PathBuf> {
    if std::mem::take(&mut state.trigger) {
        close_other_dialogs(ui, Some("delete_confirm"));
        ui.open_dialog("delete_confirm");
    }
    if !ui.is_dialog_open("delete_confirm") {
        state.target = None;
        return None;
    }
    let target = state.target.clone()?;
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| target.display().to_string());
    let s = locale.strings();
    let mut confirmed = false;
    let mut cancelled = false;

    ui.dialog("delete_confirm")
        .title(s.dlg_delete_title)
        .children(|ui| {
            ui.column().w_fill().gap(14).children(|ui| {
                ui.text(format_args!(
                    "{}{name}{}",
                    s.dlg_delete_prompt_prefix, s.dlg_delete_prompt_suffix
                ))
                .text_sm();
                ui.row().w_fill().gap(8).items_center().children(|ui| {
                    ui.spacer();
                    if ui.button(s.btn_cancel).ghost().small().clicked() {
                        cancelled = true;
                    }
                    if ui.button(s.btn_delete).danger().small().clicked() {
                        confirmed = true;
                    }
                });
            });
        });

    if confirmed {
        ui.close_dialog("delete_confirm");
        state.target = None;
        return Some(target);
    }
    if cancelled || ui.dialog_dismissed("delete_confirm") {
        ui.close_dialog("delete_confirm");
        state.target = None;
    }
    None
}

#[derive(Debug, Default)]
pub struct UpdateDialogState {
    pub trigger: bool,
    pub latest_version: Option<String>,
    pub phase: UpdatePhase,
    pub notes: Vec<String>,
    pub date: String,
    pub can_install: bool,
}

impl UpdateDialogState {
    /// 打开新版本提示，清除上个版本的说明及下载状态。
    pub fn open(&mut self, latest: String) {
        *self = Self { trigger: true, latest_version: Some(latest), ..Self::default() };
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub enum UpdatePhase {
    #[default]
    Available,
    Downloading { received: u64, total: u64 },
    Verifying,
    Ready,
    Failed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateDialogDecision {
    None,
    DownloadWebsite,
    DownloadGitHub,
    Skip,
    Later,
    Start,
    Cancel,
    Install,
    Hide,
}

/// 更新弹窗将可滚动的版本说明与固定操作区分开，后台下载期间允许收起。
pub fn show_update_dialog(
    ui: &mut Ui<'_>,
    state: &mut UpdateDialogState,
    locale: Locale,
    spec: ThemeSpec,
    theme_rev: u64,
) -> UpdateDialogDecision {
    if std::mem::take(&mut state.trigger) {
        close_other_dialogs(ui, Some("update_available"));
        ui.open_dialog("update_available");
    }
    let Some(latest) = state.latest_version.as_deref() else {
        return UpdateDialogDecision::None;
    };
    let open = ui.is_dialog_open("update_available");

    let s = locale.strings();
    let theme = spec.ui.with_radius(8);
    let title = match state.phase {
        UpdatePhase::Available => s.update_available,
        UpdatePhase::Downloading { .. } => s.update_downloading,
        UpdatePhase::Verifying => s.update_verifying,
        UpdatePhase::Ready => s.update_ready,
        UpdatePhase::Failed(_) => s.update_failed,
    };
    let dismiss = match state.phase {
        UpdatePhase::Available | UpdatePhase::Failed(_) => UpdateDialogDecision::Later,
        _ => UpdateDialogDecision::Hide,
    };
    let mut decision = UpdateDialogDecision::None;

    // 只调整弹窗外层的内边距，横幅与底栏贴边，内部控件仍使用常规间距。
    let panel = cpui::Theme { spacing: 0.0, radius_lg: 16.0, surface: spec.elevated, ..theme };
    ui.with_theme(panel, |ui| {
        ui.dialog("update_available").children(|ui| {
            ui.with_theme(theme, |ui| {
                let win_h = ui.window_size().1;
                let compact = win_h > 0.0 && win_h < 540.0;
                let tint = Gradient::linear(110.0, theme.accent.alpha(0.11), theme.success.alpha(0.08)).via(spec.elevated);
                let header_height = (win_h - 372.0).clamp(84.0, 106.0);
                ui.stack().w_fill().h(header_height).rounded_t(16).bg_gradient(tint).overflow_hidden().children(|ui| {
                    ui.custom_area(UPDATE_LOGO_TAG, Sizing::FILL, Sizing::FILL).revision(theme_rev).pointer_events_none().response();
                    ui.column().fill().pl(102).pr(52).justify_center().gap(8).children(|ui| {
                        ui.heading(title).text_size(20).font_bold().text_color(spec.heading);
                        ui.row().items_center().gap(8).children(|ui| {
                            ui.text(format_args!("Vellir {CURRENT_VERSION}")).text_size(13).muted();
                            ui.icon(IconName::ArrowRight).size(14).text_color(theme.muted_foreground);
                            ui.row().px(10).py(3).rounded_full().bg(theme.accent.alpha(0.12)).children(|ui| {
                                ui.text(format_args!("v{latest}")).text_size(13).font_semibold().text_color(spec.link).truncate();
                            });
                        });
                    });
                    ui.row().absolute().right(12).top(12).rounded_full().bg(spec.elevated.alpha(0.92)).children(|ui| {
                        if ui.button(s.close_tip).small().ghost().icon(IconName::Close).icon_only().tooltip(s.close_tip).clicked() {
                            decision = dismiss;
                        }
                    });
                });
                ui.separator();
                let (pt, pb) = if compact { (16, 14) } else { (20, 18) };
                ui.column().w_fill().px(28).pt(pt).pb(pb).gap(14).children(|ui| {
                    if !state.notes.is_empty() || matches!(state.phase, UpdatePhase::Available) {
                        ui.row().w_fill().items_center().children(|ui| {
                            ui.text(s.update_notes).text_size(15).font_bold().text_color(spec.heading);
                            ui.spacer();
                            ui.text(&state.date).text_size(12).muted();
                        });
                    }
                    if !state.notes.is_empty() {
                        ui.key(latest, |ui| show_update_notes(ui, &state.notes, spec));
                    } else if matches!(state.phase, UpdatePhase::Available) && ui.button(s.update_details).link().icon_end(IconName::ExternalLink).clicked() {
                        decision = UpdateDialogDecision::DownloadGitHub;
                    }
                    show_update_status(ui, state, locale, spec);
                });
                ui.separator();
                let (px, py, gap) = if compact { (18, 12, 8) } else { (20, 16, 10) };
                ui.row().w_fill().px(px).py(py).gap(gap).items_center().rounded_b(16).bg(theme.surface.alpha(0.66)).children(|ui| {
                    // 下载完成时换一组按钮标识，避免“后台下载”的松开事件误触安装。
                    let action = ui.key(std::mem::discriminant(&state.phase), |ui| show_update_actions(ui, state, locale, open));
                    if action != UpdateDialogDecision::None {
                        decision = action;
                    }
                });
            });
        });
    });
    if open && ui.dialog_dismissed("update_available") {
        decision = dismiss;
    }
    if !matches!(decision, UpdateDialogDecision::None | UpdateDialogDecision::Start) {
        ui.close_dialog("update_available");
    }
    decision
}

pub struct QuickOpenProps<'a, O> {
    pub workspace: &'a Workspace,
    pub tabs: &'a [TabItemView],
    pub tab_revision: u64,
    pub recent: &'a [RecentFile],
    pub locale: Locale,
    pub outline: O,
}

const QUICK_OPEN_LIMIT: usize = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum QuickTarget {
    Tab { id: u64, position: usize },
    Recent(usize),
    File(usize),
    Heading { line: usize, level: u8 },
}

#[derive(Debug)]
struct QuickOpenRow {
    label: String,
    target: QuickTarget,
}

/// 优先使用已打开的标签和最近文件，按路径去重，保留没有路径的每一份草稿。
fn quick_file_rows(workspace: &Workspace, tabs: &[TabItemView], recent: &[RecentFile], query: &str) -> Vec<QuickOpenRow> {
    let q: Vec<char> = query.chars().flat_map(char::to_lowercase).collect();
    let open = tabs.iter().enumerate().map(|(i, t)| {
        (QuickTarget::Tab { id: t.id, position: i + 1 }, t.file_path.as_deref(), Cow::Borrowed(t.title.as_str()))
    });
    let history = recent.iter().enumerate().map(|(i, file)| {
        let name = file.path.file_name().unwrap_or(file.path.as_os_str()).to_string_lossy();
        (QuickTarget::Recent(i), Some(file.path.as_path()), name)
    });
    let files = fuzzy_filter_files(&workspace.flat_files, query, QUICK_OPEN_LIMIT).into_iter().map(|i| {
        let file = &workspace.flat_files[i];
        (QuickTarget::File(i), Some(file.path.as_path()), Cow::Borrowed(file.name.as_str()))
    });
    let mut seen = HashSet::new();
    let mut matches = Vec::new();
    for (target, path, name) in open.chain(history).chain(files) {
        if path.is_some_and(|p| !seen.insert(p)) {
            continue;
        }
        let relative = path.and_then(|p| p.strip_prefix(workspace.root.as_ref()?).ok());
        let score = if q.is_empty() {
            0
        } else {
            let title = fuzzy_score_lowered(&q, &name).map(|s| s + 20);
            let location = relative.or(path).map(|p| p.to_string_lossy()).filter(|p| *p != name);
            let Some(best) = title.max(location.and_then(|p| fuzzy_score_lowered(&q, &p))) else {
                continue;
            };
            best
        };
        matches.push((std::cmp::Reverse(score), target, relative, path, name));
        if q.is_empty() && matches.len() == QUICK_OPEN_LIMIT {
            break;
        }
    }
    if !q.is_empty() {
        // 同分时保持标签、最近文件和工作区各自的顺序。
        matches.sort_by_key(|row| row.0);
    }
    matches.into_iter().take(QUICK_OPEN_LIMIT).map(|(_, target, relative, path, name)| {
        let label = if let Some(relative) = relative {
            relative.to_string_lossy().into_owned()
        } else if let Some(path) = path {
            format!("{name} · {}", format_display_dir(path, 36))
        } else {
            name.into_owned()
        };
        QuickOpenRow { label, target }
    }).collect()
}

/// 空标题查询保持文稿顺序，搜索时按匹配度排序并保留同名标题各自的行号。
fn quick_heading_rows(items: &[OutlineItem], query: &str) -> Vec<QuickOpenRow> {
    let q: Vec<char> = query.chars().flat_map(char::to_lowercase).collect();
    let mut matches = Vec::new();
    for (index, item) in items.iter().enumerate() {
        if let Some(score) = fuzzy_score_lowered(&q, &item.title) {
            matches.push((std::cmp::Reverse(score), index));
            if q.is_empty() && matches.len() == QUICK_OPEN_LIMIT {
                break;
            }
        }
    }
    if matches.len() > QUICK_OPEN_LIMIT {
        matches.select_nth_unstable(QUICK_OPEN_LIMIT);
        matches.truncate(QUICK_OPEN_LIMIT);
    }
    if !q.is_empty() {
        matches.sort_unstable();
    }
    matches.into_iter().map(|(_, index)| {
        let item = &items[index];
        QuickOpenRow {
            label: item.title.clone(),
            target: QuickTarget::Heading { line: item.line, level: item.level },
        }
    }).collect()
}

/// 下载时显示真实字节进度，其他阶段只展示对应的操作提示。
fn show_update_status(ui: &mut Ui<'_>, state: &UpdateDialogState, locale: Locale, spec: ThemeSpec) {
    let s = locale.strings();
    let theme = spec.ui;
    let (icon, text, color) = match &state.phase {
        UpdatePhase::Available if state.can_install => (IconName::Refresh, s.dlg_update_subtitle, theme.muted_foreground),
        UpdatePhase::Available => (IconName::Info, s.update_manual, theme.muted_foreground),
        UpdatePhase::Downloading { received, total } => {
            ui.column().w_fill().gap(8).children(|ui| {
                let fraction = *received as f64 / *total as f64;
                let mib = 1_048_576.0;
                ui.row().w_fill().items_center().children(|ui| {
                    ui.text(format_args!("{:.1} / {:.1} MiB", *received as f64 / mib, *total as f64 / mib)).text_sm().muted();
                    ui.spacer();
                    ui.text(format_args!("{:.0}%", fraction * 100.0)).text_sm().font_semibold().text_color(spec.link);
                });
                ui.progress(fraction);
            });
            return;
        }
        UpdatePhase::Verifying => (IconName::ShieldCheck, s.update_checking_package, theme.muted_foreground),
        UpdatePhase::Ready => (IconName::Success, s.update_verified, spec.link),
        UpdatePhase::Failed(error) => (IconName::Alert, error.as_str(), theme.danger),
    };
    ui.row().w_fill().items_center().gap(8).children(|ui| {
        ui.icon(icon).size(15).text_color(color);
        ui.text(text).text_size(13).line_height(20).text_color(color);
    });
}

/// 按当前阶段提供下载、取消或重启入口，只有主动确认才能安装。
fn show_update_actions(ui: &mut Ui<'_>, state: &UpdateDialogState, locale: Locale, open: bool) -> UpdateDialogDecision {
    let s = locale.strings();
    let mut action = UpdateDialogDecision::None;
    match state.phase {
        UpdatePhase::Available => {
            if ui.button(s.btn_skip_version).ghost().small().clicked() {
                action = UpdateDialogDecision::Skip;
            }
            ui.spacer();
            if ui.button(s.btn_later).outline().clicked() {
                action = UpdateDialogDecision::Later;
            }
            if state.can_install {
                if ui.button(s.btn_update_now).icon(IconName::Download).primary().clicked() {
                    action = UpdateDialogDecision::Start;
                }
            } else {
                let website = (s.btn_download_website, UpdateDialogDecision::DownloadWebsite);
                let github = (s.btn_download_github, UpdateDialogDecision::DownloadGitHub);
                let (primary, secondary) = if locale == Locale::ZhCn { (website, github) } else { (github, website) };
                if ui.button(secondary.0).icon_end(IconName::ExternalLink).outline().clicked() {
                    action = secondary.1;
                }
                if ui.button(primary.0).icon(IconName::Download).primary().clicked() {
                    action = primary.1;
                }
            }
        }
        UpdatePhase::Downloading { .. } => {
            if ui.button(s.btn_update_cancel).ghost().clicked() {
                action = UpdateDialogDecision::Cancel;
            }
            ui.spacer();
            if ui.button(s.btn_update_background).primary().clicked() {
                action = UpdateDialogDecision::Hide;
            }
        }
        UpdatePhase::Verifying => {
            ui.spacer();
            if ui.button(s.btn_update_hide).primary().clicked() {
                action = UpdateDialogDecision::Hide;
            }
        }
        UpdatePhase::Ready => {
            if ui.button(s.btn_skip_version).ghost().small().clicked() {
                action = UpdateDialogDecision::Skip;
            }
            ui.spacer();
            if ui.button(s.btn_later).outline().clicked() {
                action = UpdateDialogDecision::Hide;
            }
            // 按钮控件也会接收回车，仅在弹窗打开时消费按键以免下载结束误触安装，淡出期不吞掉按键。
            if open {
                ui.take_key(Key::Enter);
            }
            if ui.button(s.btn_update_install).icon(IconName::Refresh).primary().clicked() {
                action = UpdateDialogDecision::Install;
            }
        }
        UpdatePhase::Failed(_) => {
            let manual = if locale == Locale::ZhCn {
                UpdateDialogDecision::DownloadWebsite
            } else {
                UpdateDialogDecision::DownloadGitHub
            };
            ui.spacer();
            if state.can_install {
                if ui.button(s.btn_update_manual).icon_end(IconName::ExternalLink).outline().clicked() {
                    action = manual;
                }
                if ui.button(s.btn_update_retry).icon(IconName::Refresh).primary().clicked() {
                    action = UpdateDialogDecision::Start;
                }
            } else if ui.button(s.btn_update_manual).icon_end(IconName::ExternalLink).primary().clicked() {
                action = manual;
            }
        }
    }
    action
}

/// 将发布说明排成悬挂缩进的条目，给固定的标题、状态提示和操作栏预留空间。
fn show_update_notes(ui: &mut Ui<'_>, notes: &[String], spec: ThemeSpec) {
    let max_height = (ui.window_size().1 - 332.0).clamp(56.0, 220.0);
    ui.scroll().w_fill().max_h(max_height).scrollbar(cpui::Scrollbar::Auto).pr(12).gap(10).children(|ui| {
        for note in notes {
            ui.row().w_fill().items_start().gap(10).children(|ui| {
                ui.row().mt(8).size(5, 5).rounded_full().bg(spec.ui.accent);
                ui.rich_text::<()>(|line| {
                    // 保留正文原样，只加粗简短的条目标题。
                    if let Some((label, body)) = note.split_once(['：', ':']) && label.chars().count() <= 24 && !body.starts_with("//") {
                        line.bold(label).text_color(spec.heading);
                        line.text(&note[label.len()..]);
                    } else {
                        line.text(note);
                    }
                }).w_fill().text_size(13.5).line_height(22);
            });
        }
    });
}

#[cfg(test)]
mod quick_open_tests {
    use super::*;
    use crate::workspace::FlatFile;

    /// 同路径只展示优先级最高的一项，同名无路径标签按各自的 ID 跳转。
    #[test]
    fn default_order_deduplicates_paths_and_keeps_drafts() {
        let mut workspace = Workspace::default();
        let root = PathBuf::from("notes");
        workspace.root = Some(root.clone());
        workspace.flat_files = ["open.md", "recent.md", "other.md"].map(|name| FlatFile {
            name: name.to_owned(),
            rel_path: name.to_owned(),
            path: root.join(name),
        }).into();
        let draft = TabItemView {
            id: 1,
            title: "未命名".to_owned(),
            subtitle: None,
            file_path: None,
            is_active: false,
            is_dirty: true,
            external_conflict: false,
            word_count: 1,
        };
        let tabs = [
            TabItemView { id: 2, title: "open.md".to_owned(), file_path: Some(root.join("open.md")), ..draft.clone() },
            TabItemView { id: 3, ..draft.clone() },
            draft,
        ];
        let recent = ["open.md", "recent.md"].map(|name| RecentFile { path: root.join(name), opened_at_secs: 1 });
        let rows = quick_file_rows(&workspace, &tabs, &recent, "");
        assert_eq!(rows.iter().map(|r| r.target).collect::<Vec<_>>(), [
            QuickTarget::Tab { id: 2, position: 1 }, QuickTarget::Tab { id: 3, position: 2 }, QuickTarget::Tab { id: 1, position: 3 },
            QuickTarget::Recent(1), QuickTarget::File(2),
        ]);
        assert_eq!(rows[4].label, "other.md");
        assert_eq!(quick_file_rows(&workspace, &tabs, &recent, "otH")[0].target, QuickTarget::File(2));
        assert_eq!(quick_file_rows(&Workspace::default(), &tabs, &recent, "rcnt")[0].target, QuickTarget::Recent(1));
        assert_eq!(quick_file_rows(&Workspace::default(), &tabs, &recent, "未名").len(), 2);
    }

    /// 文件查询不获取大纲，改变选择不重算，目录、标签及最近路径改变时更新。
    #[test]
    fn file_results_track_versions_and_ignore_navigation() {
        let mut workspace = Workspace::default();
        workspace.root = Some(PathBuf::from("notes"));
        workspace.flat_files = (0..80).map(|i| {
            let name = format!("file{i}.md");
            FlatFile { path: PathBuf::from("notes").join(&name), rel_path: name.clone(), name }
        }).collect();
        let mut state = QuickOpenState::default();
        let refresh = |state: &mut QuickOpenState, workspace: &Workspace, revision, recent: &[RecentFile]| {
            state.refresh(QuickOpenProps {
                workspace, tabs: &[], tab_revision: revision, recent, locale: Locale::En,
                outline: || panic!("文件查询不应解析正文"),
            })
        };
        assert!(refresh(&mut state, &workspace, 0, &[]));
        assert_eq!(state.results.len(), QUICK_OPEN_LIMIT);
        state.selected = 31;
        assert!(!refresh(&mut state, &workspace, 0, &[]));
        assert_eq!(state.selected, 31);
        state.open();
        assert!(refresh(&mut state, &workspace, 0, &[]));
        assert_eq!(state.selected, 0);
        state.selected = 31;
        state.query = "file79".to_owned();
        assert!(refresh(&mut state, &workspace, 0, &[]));
        assert_eq!(state.selected, 0);
        assert_eq!(state.results[0].target, QuickTarget::File(79));
        assert!(refresh(&mut state, &workspace, 1, &[]));
        let recent = [RecentFile { path: PathBuf::from("notes/file79.md"), opened_at_secs: 2 }];
        assert!(refresh(&mut state, &workspace, 1, &recent));
        assert_eq!(state.results[0].target, QuickTarget::Recent(0));
        workspace.revision += 1;
        assert!(refresh(&mut state, &workspace, 1, &recent));
        assert!(!refresh(&mut state, &workspace, 1, &recent));
    }

    /// 标题查询复用快照，重复标题按行号区分，切换文稿后立即失效。
    #[test]
    fn heading_matches_follow_outline_snapshots_and_preserve_lines() {
        let workspace = Workspace::default();
        let outline: Arc<[OutlineItem]> = (0..60).map(|i| OutlineItem {
            line: i * 3, end_line: i * 3, level: 2,
            title: if i >= 58 { "小节总结".to_owned() } else { format!("第{i}节") },
        }).collect();
        let mut state = QuickOpenState { query: "#".to_owned(), ..QuickOpenState::default() };
        let refresh = |state: &mut QuickOpenState, outline| state.refresh(QuickOpenProps {
            workspace: &workspace, tabs: &[], tab_revision: 0, recent: &[], locale: Locale::ZhCn,
            outline: || outline,
        });
        assert!(refresh(&mut state, Some(Arc::clone(&outline))));
        assert_eq!(state.results.len(), QUICK_OPEN_LIMIT);
        assert_eq!(state.results[1].target, QuickTarget::Heading { line: 3, level: 2 });
        state.query = " # 小总 ".to_owned();
        assert!(refresh(&mut state, Some(Arc::clone(&outline))));
        assert_eq!(state.results.len(), 2);
        assert_eq!(state.results[0].target, QuickTarget::Heading { line: 174, level: 2 });
        assert_eq!(state.results[1].target, QuickTarget::Heading { line: 177, level: 2 });
        state.selected = 1;
        assert!(!refresh(&mut state, Some(outline)));
        assert!(refresh(&mut state, Some(Arc::from([]))));
        assert!(state.results.is_empty());
        assert!(refresh(&mut state, None));
        assert!(!refresh(&mut state, None));
    }
}

/// 最小窗口里关闭进度、后台完成并重新打开时，须明确点击安装才能重启。
#[cfg(test)]
#[test]
fn update_dialog_preserves_hidden_download_until_explicit_install() {
    use cpui::{App, Context, Offscreen, accesskit::Role};
    use crate::theme::BuiltinTheme;

    struct Preview(UpdateDialogState, UpdateDialogDecision);

    impl App for Preview {
        /// 仅渲染更新弹窗，记录本帧的按钮操作。
        fn ui(&mut self, ui: &mut Ui<'_>) {
            let action = show_update_dialog(ui, &mut self.0, Locale::ZhCn, BuiltinTheme::Paper.spec(), 1);
            if action != UpdateDialogDecision::None {
                self.1 = action;
            }
        }
    }

    let mut app = Preview(UpdateDialogState::default(), UpdateDialogDecision::None);
    app.0.open("9.9.9".to_owned());
    app.0.can_install = true;
    app.0.notes = vec!["编辑体验：修复多标签页关闭时的保存确认问题。".repeat(4); 12];
    let mut ctx = Context::new(BuiltinTheme::Paper.spec().ui);
    let mut screen = Offscreen::new(680.0, 460.0, 1.0).unwrap();

    // 按实际按钮坐标点击，同时检查长日志没有把底栏挤出可见区域。
    let click = |ctx: &mut Context, screen: &mut Offscreen, app: &mut Preview, label: &str| {
        ctx.frame(screen, app);
        ctx.frame(screen, app);
        let tree = ctx.accessibility();
        let rect = tree.nodes.iter().find(|(_, node)| node.role() == Role::Button && node.label() == Some(label)).and_then(|(_, node)| node.bounds()).unwrap_or_else(|| panic!("找不到按钮 {label}"));
        assert!(rect.x0 >= 0.0 && rect.y0 >= 0.0 && rect.x1 <= 680.0 && rect.y1 <= 460.0, "{label} 坐标超出窗口 {rect:?}");
        ctx.input.pointer = Some(((rect.x0 + rect.x1) as f32 * 0.5, (rect.y0 + rect.y1) as f32 * 0.5));
        ctx.input.pressed = true;
        ctx.input.down = true;
        ctx.frame(screen, app);
        ctx.input.released = true;
        ctx.input.down = false;
        ctx.frame(screen, app);
    };
    click(&mut ctx, &mut screen, &mut app, "立即更新");
    assert_eq!(app.1, UpdateDialogDecision::Start);
    app.0.phase = UpdatePhase::Downloading { received: 1, total: 2 };
    click(&mut ctx, &mut screen, &mut app, "后台下载");
    assert_eq!(app.1, UpdateDialogDecision::Hide);
    app.0.phase = UpdatePhase::Ready;
    ctx.frame(&mut screen, &mut app);
    assert_eq!(app.0.latest_version.as_deref(), Some("9.9.9"));
    assert_eq!(app.0.notes.len(), 12);
    app.0.trigger = true;
    ctx.frame(&mut screen, &mut app);
    ctx.input.push_key(Key::Enter);
    ctx.frame(&mut screen, &mut app);
    assert_ne!(app.1, UpdateDialogDecision::Install);
    click(&mut ctx, &mut screen, &mut app, "重启并安装");
    assert_eq!(app.1, UpdateDialogDecision::Install);
}

/// 最小窗口下长说明与两行错误均不触发外层二次滚动，失败手动入口按语言匹配并隐藏无效重试。
#[cfg(test)]
#[test]
fn update_dialog_min_window_layout_and_failed_manual_actions() {
    use cpui::{App, Context, Offscreen, accesskit::Role};
    use crate::theme::BuiltinTheme;

    struct Preview(UpdateDialogState, Locale, UpdateDialogDecision);

    impl App for Preview {
        fn ui(&mut self, ui: &mut Ui<'_>) {
            let action = show_update_dialog(ui, &mut self.0, self.1, BuiltinTheme::Paper.spec(), 1);
            if action != UpdateDialogDecision::None {
                self.2 = action;
            }
        }
    }

    let long_notes = vec!["编辑体验：修复多标签页关闭时的保存确认问题。".repeat(3); 12];
    for locale in [Locale::ZhCn, Locale::En] {
        let two_line_err = "Download failed because the target installation directory is currently not writable. Please download manually.";
        for (can_install, phase) in [
            (false, UpdatePhase::Available),
            (true, UpdatePhase::Downloading { received: 5_242_880, total: 10_485_760 }),
            (true, UpdatePhase::Ready),
            (false, UpdatePhase::Failed(two_line_err.to_owned())),
        ] {
            let mut state = UpdateDialogState::default();
            state.open("9.9.9".to_owned());
            state.can_install = can_install;
            state.date = "2026-12-29".to_owned();
            state.notes = long_notes.clone();
            state.phase = phase;
            let mut app = Preview(state, locale, UpdateDialogDecision::None);
            let mut ctx = Context::new(BuiltinTheme::Paper.spec().ui);
            let mut screen = Offscreen::new(680.0, 460.0, 1.0).unwrap();
            ctx.frame(&mut screen, &mut app);
            ctx.frame(&mut screen, &mut app);
            let tree = ctx.accessibility();
            let dlg = tree.nodes.iter().find(|(_, n)| n.role() == Role::Dialog).and_then(|(_, n)| n.bounds()).unwrap();
            // 最小窗口 460px 减去上下 16px 边距与 2px 边框上限为 426px，避免出现嵌套滚动。
            assert!(dlg.y1 - dlg.y0 <= 426.0, "弹窗高度超限 ({locale:?}): {:.1}", dlg.y1 - dlg.y0);
            for (_, node) in &tree.nodes {
                if node.role() == Role::Button {
                    let b = node.bounds().unwrap();
                    assert!(b.x0 >= dlg.x0 && b.x1 <= dlg.x1 && b.y0 >= dlg.y0 && b.y1 <= dlg.y1, "按钮 {:?} 越界: {b:?} vs {dlg:?}", node.label());
                }
            }
            if matches!(app.0.phase, UpdatePhase::Failed(_)) && !can_install {
                assert!(!tree.nodes.iter().any(|(_, n)| n.role() == Role::Button && n.label() == Some(locale.strings().btn_update_retry)));
                let manual = tree.nodes.iter().find(|(_, n)| n.role() == Role::Button && n.label() == Some(locale.strings().btn_update_manual)).and_then(|(_, n)| n.bounds()).unwrap();
                ctx.input.pointer = Some(((manual.x0 + manual.x1) as f32 * 0.5, (manual.y0 + manual.y1) as f32 * 0.5));
                ctx.input.pressed = true;
                ctx.input.down = true;
                ctx.frame(&mut screen, &mut app);
                ctx.input.released = true;
                ctx.input.down = false;
                ctx.frame(&mut screen, &mut app);
                let expected = if locale == Locale::ZhCn { UpdateDialogDecision::DownloadWebsite } else { UpdateDialogDecision::DownloadGitHub };
                assert_eq!(app.2, expected);
            }
        }
    }
}
