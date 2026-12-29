//! Modern minimalist Welcome view with custom geometric vector brand mark,
//! rounded bordered action card with real keycap badges, and hoverable recent files list.

use cpui::{Color, ColorStop, CursorIcon, FillRule, Font, Frame, GradientShape, IconName, Path, Rect, Shortcut, Sizing, StrokeStyle, Ui};

use crate::command::Command;
use crate::config::{RecentFile, format_relative_time, now_unix_secs};
use crate::i18n::Locale;
use crate::theme::ThemeSpec;
use crate::ui::{NoticeKind, StatusNotice, WELCOME_LOGO_TAG};
use crate::workspace::{format_display_dir, truncate_middle};

pub struct WelcomeProps<'a> {
    pub locale: Locale,
    pub spec: ThemeSpec,
    pub recent_files: &'a [RecentFile],
    pub notice: Option<&'a StatusNotice>,
    pub theme_rev: u64,
}

pub fn show_welcome(ui: &mut Ui<'_>, props: &WelcomeProps<'_>, out: &mut Vec<Command>) {
    let s = props.locale.strings();
    let theme = props.spec.ui;
    let now = now_unix_secs();

    ui.column().fill().bg(theme.background).children(|ui| {
        ui.scroll().fill().children(|ui| {
            ui.row().w_fill().pt(44).pb(36).children(|ui| {
                ui.spacer();
                ui.column().w(450).gap(20).children(|ui| {
                    // Geometric vector brand emblem + crisp title & subtitle
                    ui.column().w_fill().h(132).children(|ui| {
                        ui.custom_area(WELCOME_LOGO_TAG, Sizing::FILL, Sizing::FILL)
                            .opaque()
                            .revision(props.theme_rev)
                            .response();
                    });

                    if let Some(notice) = props.notice {
                        let color = match notice.kind {
                            NoticeKind::Info => theme.muted_foreground,
                            NoticeKind::Success => theme.success,
                            NoticeKind::Warning => theme.warning,
                            NoticeKind::Error => theme.danger,
                        };
                        ui.row()
                            .w_fill()
                            .px(12)
                            .py(6)
                            .rounded(8)
                            .bg(props.spec.elevated)
                            .border(1, theme.border)
                            .items_center()
                            .children(|ui| {
                                ui.spacer();
                                ui.text(&notice.text).text_sm().text_color(color).truncate();
                                ui.spacer();
                            });
                    }

                    // Primary rounded elevated quick-actions card
                    ui.column()
                        .w_fill()
                        .p(6)
                        .gap(2)
                        .rounded(12)
                        .bg(props.spec.elevated)
                        .border(1, theme.border)
                        .shadow_sm()
                        .children(|ui| {
                            welcome_action_row(
                                ui,
                                IconName::FilePlus,
                                s.welcome_new_doc,
                                Some(Shortcut::command('n')),
                                props.spec,
                                Command::NewDocument,
                                out,
                            );
                            welcome_action_row(
                                ui,
                                IconName::FolderOpen,
                                s.welcome_open_file,
                                Some(Shortcut::command('o')),
                                props.spec,
                                Command::OpenFileDialog,
                                out,
                            );
                            welcome_action_row(
                                ui,
                                IconName::Folders,
                                s.welcome_open_folder,
                                Some(Shortcut::command('o').shift()),
                                props.spec,
                                Command::OpenFolderDialog,
                                out,
                            );
                            welcome_action_row(
                                ui,
                                IconName::Bookmark,
                                s.welcome_open_guide,
                                None,
                                props.spec,
                                Command::OpenGuide,
                                out,
                            );
                        });

                    // Recent files section
                    ui.column().w_fill().gap(6).children(|ui| {
                        ui.row().w_fill().px(6).items_center().children(|ui| {
                            ui.text(s.welcome_recent_title)
                                .text_sm()
                                .font_bold()
                                .muted();
                            ui.spacer();
                            if !props.recent_files.is_empty()
                                && ui
                                    .button(s.welcome_clear_recent)
                                    .ghost()
                                    .small()
                                    .clicked()
                            {
                                out.push(Command::ClearRecentFiles);
                            }
                        });

                        if props.recent_files.is_empty() {
                            ui.row()
                                .w_fill()
                                .px(10)
                                .py(10)
                                .rounded(10)
                                .border(1, theme.border.alpha(0.6))
                                .items_center()
                                .children(|ui| {
                                    ui.spacer();
                                    ui.text(s.welcome_empty_recent).text_sm().muted();
                                    ui.spacer();
                                });
                        } else {
                            ui.column().w_fill().gap(2).children(|ui| {
                                for item in props.recent_files.iter().take(7) {
                                    let raw_name = item
                                        .path
                                        .file_name()
                                        .map(|n| n.to_string_lossy().into_owned())
                                        .unwrap_or_else(|| item.path.display().to_string());
                                    let name = truncate_middle(&raw_name, 26);
                                    let dir_label = format_display_dir(&item.path, 24);
                                    let rel_time = format_relative_time(
                                        item.opened_at_secs,
                                        now,
                                        props.locale,
                                    );

                                    ui.key(&item.path, |ui| {
                                        let mut removed = false;
                                        let (_, row_resp) = ui
                                            .row()
                                            .w_fill()
                                            .px(10)
                                            .py(7)
                                            .rounded(8)
                                            .gap(8)
                                            .items_center()
                                            .hover(|s| s.bg(props.spec.elevated))
                                            .children_with_response(|ui| {
                                                ui.icon(IconName::FileMarkdown)
                                                    .size(15)
                                                    .text_color(theme.muted_foreground);
                                                ui.text(&name)
                                                    .text_sm()
                                                    .text_color(theme.foreground);
                                                ui.text(&dir_label)
                                                    .text_sm()
                                                    .text_color(theme.muted_foreground.alpha(0.75))
                                                    .truncate();
                                                ui.spacer();
                                                if !rel_time.is_empty() {
                                                    ui.text(&rel_time)
                                                        .text_sm()
                                                        .text_color(
                                                            theme.muted_foreground.alpha(0.65),
                                                        );
                                                }
                                                if ui
                                                    .button("")
                                                    .icon(IconName::Close)
                                                    .ghost()
                                                    .small()
                                                    .clicked()
                                                {
                                                    removed = true;
                                                }
                                            });
                                        if row_resp.hovered() {
                                            ui.set_cursor(CursorIcon::Pointer);
                                        }
                                        if removed {
                                            out.push(Command::RemoveRecentFile(item.path.clone()));
                                        } else if row_resp.clicked() {
                                            out.push(Command::OpenFile(item.path.clone()));
                                        }
                                    });
                                }
                            });
                        }
                    });
                });
                ui.spacer();
            });
        });
    });
}

fn welcome_action_row(
    ui: &mut Ui<'_>,
    icon: IconName,
    label: &str,
    shortcut: Option<Shortcut>,
    spec: ThemeSpec,
    command: Command,
    out: &mut Vec<Command>,
) {
    let theme = spec.ui;
    let (_, resp) = ui
        .row()
        .w_fill()
        .px(12)
        .py(9)
        .rounded(8)
        .gap(12)
        .items_center()
        .hover(|s| s.bg(theme.muted.alpha(0.78)))
        .children_with_response(|ui| {
            ui.icon(icon).size(16).text_color(theme.accent);
            ui.text(label).text_color(theme.foreground);
            ui.spacer();
            if let Some(sc) = shortcut {
                ui.kbd(sc);
            }
        });
    if resp.hovered() {
        ui.set_cursor(CursorIcon::Pointer);
    }
    if resp.clicked() {
        out.push(command);
    }
}

/// Paints the geometric Vellir squircle brand mark scaled cleanly into `rect`.
pub fn paint_brand_mark(frame: &mut Frame<'_>, rect: Rect, spec: ThemeSpec) {
    let theme = spec.ui;
    let size = rect.w.min(rect.h);
    let bx = rect.x + (rect.w - size) * 0.5;
    let by = rect.y + (rect.h - size) * 0.5;
    let s = size / 58.0;
    let badge_rect = Rect::new(bx, by, size, size);
    let radius = (15.0 * s).clamp(8.0, 16.0);

    // Subtle elevated squircle backdrop with accent ring tint
    frame.rounded(badge_rect, radius, spec.elevated);
    frame.stroke_rounded(
        badge_rect,
        radius,
        StrokeStyle::new(1.0),
        theme.border_strong.alpha(0.75),
        rect,
    );

    // 沿用应用图标的 V 字比例和光标位置，颜色随主题变化。
    let mut left_wing = Path::new();
    left_wing
        .move_to(bx + 13.0 * s, by + 14.0 * s)
        .line_to(bx + 21.0 * s, by + 14.0 * s)
        .line_to(bx + 30.0 * s, by + 38.5 * s)
        .line_to(bx + 27.0 * s, by + 44.0 * s)
        .line_to(bx + 26.0 * s, by + 44.0 * s)
        .close();
    frame.fill_path(&left_wing, FillRule::NonZero, spec.heading, rect);

    let mut right_wing = Path::new();
    right_wing
        .move_to(bx + 45.0 * s, by + 14.0 * s)
        .line_to(bx + 37.0 * s, by + 14.0 * s)
        .line_to(bx + 26.5 * s, by + 44.0 * s)
        .line_to(bx + 32.0 * s, by + 44.0 * s)
        .close();
    frame.fill_path(&right_wing, FillRule::NonZero, theme.accent, rect);
    frame.rounded(
        Rect::new(bx + 40.0 * s, by + 35.0 * s, (2.0 * s).max(1.5), 8.5 * s),
        (1.0 * s).max(0.75),
        theme.accent,
    );
}

/// 绘制更新页的应用图标和版本分支图案，内容固定，仅随主题和布局重绘。
pub fn paint_update_hero(frame: &mut Frame<'_>, rect: Rect, spec: ThemeSpec) {
    let theme = spec.ui;
    let badge = Rect::new(rect.x + 28.0, rect.y + (rect.h - 56.0) * 0.5, 56.0, 56.0);
    let mut logo = spec;
    logo.elevated = Color::hex(0x171b2c).alpha(0.0);
    logo.heading = Color::hex(0xf5f7ff);
    logo.ui.accent = Color::hex(0x619cff);
    logo.ui.border_strong = Color::hex(0x384463);
    let glass = [ColorStop::new(Color::hex(0x293553), 0.0), ColorStop::new(Color::hex(0x101321), 1.0)];
    frame.shadow(badge, 14.5, 10.0, 4.0, Color::hex(0x142d6a).alpha(0.2), None);
    frame.fill_gradient(badge, 14.5, GradientShape::Linear(165.0), &glass, rect);
    paint_brand_mark(frame, badge, logo);

    // 窄窗口优先保留版本信息，右侧装饰随可用空间收窄。
    let width = (rect.w - 310.0).min(196.0);
    if width < 110.0 {
        return;
    }
    let x = rect.x + rect.w;
    let y = rect.y + rect.h;
    let branch = theme.accent;
    let second = Color::hex(if theme.is_dark() { 0x52dfbe } else { 0x179673 });
    for (inset, height, color) in [
        (0.0, 0.72, branch.alpha(0.15)),
        (0.09, 0.61, branch.alpha(0.48)),
        (0.37, 0.29, second.alpha(0.55)),
    ] {
        let start = x - width * (1.0 - inset);
        let level = y - rect.h * height;
        let bend = start + width * (height - 0.1) * 0.58;
        let end = bend + width * 0.23;
        let mut trace = Path::new();
        trace.move_to(start, y)
            .line_to(bend, level + 10.0)
            .quad_to(bend + 10.0, level, bend + 24.0, level)
            .line_to(end, level)
            .quad_to(end + 15.0, level, end + 25.0, level - 10.0)
            .line_to(x + 12.0, level - (x - end - 3.0));
        frame.stroke_path(&trace, StrokeStyle::new(1.25), color, rect);
        if inset > 0.0 {
            let dot = Rect::new(end - 4.0, level - 4.0, 8.0, 8.0);
            frame.rounded(dot, 4.0, spec.elevated);
            frame.stroke_rounded(dot, 4.0, StrokeStyle::new(1.4), color, rect);
        }
    }
}

/// Paints the minimalist geometric Vellir brand mark + wordmark + subtitle directly onto CPU framebuffer.
pub fn paint_welcome_hero(frame: &mut Frame<'_>, rect: Rect, spec: ThemeSpec, locale: Locale) {
    let theme = spec.ui;
    frame.rect(rect, theme.background);

    let cx = rect.x + rect.w * 0.5;
    let badge_size = 58.0;
    let bx = cx - badge_size * 0.5;
    let by = rect.y + 4.0;
    let badge_rect = Rect::new(bx, by, badge_size, badge_size);
    paint_brand_mark(frame, badge_rect, spec);

    // Wordmark
    let title_font = Font::ui(27.0).bold();
    let tm = frame.metrics(title_font);
    let tw = frame.measure(title_font, "Vellir");
    let ty = by + badge_size + 14.0 + tm.ascent;
    frame.text(title_font, (cx - tw * 0.5, ty), "Vellir", spec.heading, rect);

    // Subtitle
    let sub = locale.strings().welcome_subtitle;
    let sub_font = Font::ui(13.0);
    let sm = frame.metrics(sub_font);
    let sw = frame.measure(sub_font, sub);
    let sy = ty + tm.descent + 8.0 + sm.ascent;
    frame.text(
        sub_font,
        (cx - sw * 0.5, sy),
        sub,
        theme.muted_foreground,
        rect,
    );
}
