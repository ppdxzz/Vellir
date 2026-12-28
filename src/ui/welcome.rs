//! Modern minimalist Welcome view with custom geometric vector brand mark,
//! rounded bordered action card with real keycap badges, and hoverable recent files list.

use cpui::{Color, CursorIcon, FillRule, Font, Frame, IconName, Path, Rect, Shortcut, Sizing, StrokeStyle, Ui};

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

/// Paints a static, zero-animation celebratory hero behind the Vellir brand mark for the
/// "Update Available" modal: soft accent aura, floating icon shadow, curved 4-point sparkles,
/// and airy geometric micro-confetti.
pub fn paint_update_hero(frame: &mut Frame<'_>, rect: Rect, spec: ThemeSpec) {
    let theme = spec.ui;
    let is_dark = theme.is_dark();
    let cx = rect.x + rect.w * 0.5;
    let cy = rect.y + rect.h * 0.52;

    // 1. Soft concentric glow aura behind the squircle
    let aura_outer = if is_dark { 0.08 } else { 0.045 };
    let aura_inner = if is_dark { 0.13 } else { 0.075 };
    fill_circle(frame, cx, cy, 48.0, theme.accent.alpha(aura_outer));
    fill_circle(frame, cx, cy, 35.0, theme.accent.alpha(aura_inner));

    // 2. Harmonious celebration palette (subtle on Paper, luminous on Graphite)
    let gold = if is_dark {
        Color::hex(0xfbbf24)
    } else {
        Color::hex(0xf59e0b)
    };
    let emerald = if is_dark {
        Color::hex(0x34d399)
    } else {
        Color::hex(0x10b981)
    };
    let coral = if is_dark {
        Color::hex(0xf472b6)
    } else {
        Color::hex(0xec4899)
    };
    let violet = if is_dark {
        Color::hex(0xa78bfa)
    } else {
        Color::hex(0x8b5cf6)
    };
    let alpha_main = if is_dark { 0.90 } else { 0.80 };
    let alpha_soft = if is_dark { 0.65 } else { 0.55 };

    // 3. Curved 4-point sparkles (✦) framing the icon cleanly outside its bounding radius
    fill_sparkle(frame, cx - 54.0, cy - 22.0, 6.8, gold.alpha(alpha_main), rect);
    fill_sparkle(frame, cx + 56.0, cy - 18.0, 6.2, theme.accent.alpha(alpha_main), rect);
    fill_sparkle(frame, cx + 48.0, cy + 25.0, 4.8, emerald.alpha(alpha_main), rect);
    fill_sparkle(frame, cx - 64.0, cy + 16.0, 4.2, violet.alpha(alpha_soft), rect);

    // 4. Airy tilted micro-confetti ribbons
    fill_confetti_ribbon(frame, cx - 76.0, cy - 8.0, 8.0, 2.5, -0.55, coral.alpha(alpha_main), rect);
    fill_confetti_ribbon(frame, cx + 78.0, cy - 4.0, 8.0, 2.5, 0.52, gold.alpha(alpha_main), rect);
    fill_confetti_ribbon(frame, cx - 46.0, cy + 27.0, 7.0, 2.4, 0.42, theme.accent.alpha(alpha_soft), rect);
    fill_confetti_ribbon(frame, cx + 68.0, cy + 15.0, 7.0, 2.4, -0.48, coral.alpha(alpha_soft), rect);
    fill_confetti_ribbon(frame, cx - 32.0, cy - 35.0, 6.5, 2.2, 0.65, emerald.alpha(alpha_soft), rect);
    fill_confetti_ribbon(frame, cx + 34.0, cy - 34.0, 6.5, 2.2, -0.60, violet.alpha(alpha_soft), rect);

    // 5. Delicate outer sparkle dots
    fill_circle(frame, cx - 94.0, cy + 6.0, 2.1, gold.alpha(alpha_soft));
    fill_circle(frame, cx + 95.0, cy - 14.0, 2.0, emerald.alpha(alpha_soft));
    fill_circle(frame, cx - 86.0, cy - 26.0, 1.8, theme.accent.alpha(alpha_soft));
    fill_circle(frame, cx + 88.0, cy + 24.0, 1.8, violet.alpha(alpha_soft));
    fill_circle(frame, cx, cy - 42.0, 1.9, coral.alpha(alpha_soft));

    // 6. Soft floating elevation shadow under the 62x62 brand squircle
    let size = 62.0;
    let bx = cx - size * 0.5;
    let by = cy - size * 0.5;
    let shadow_color = Color::hex(0x000000);
    let (s1, s2) = if is_dark { (0.28, 0.14) } else { (0.08, 0.04) };
    frame.rounded(
        Rect::new(bx - 1.0, by + 5.0, size + 2.0, size),
        17.0,
        shadow_color.alpha(s2),
    );
    frame.rounded(
        Rect::new(bx, by + 2.5, size, size),
        16.0,
        shadow_color.alpha(s1),
    );

    // 7. Crisp Vellir geometric brand squircle on top
    paint_brand_mark(frame, Rect::new(bx, by, size, size), spec);
}

fn fill_circle(frame: &mut Frame<'_>, cx: f32, cy: f32, r: f32, color: Color) {
    frame.rounded(Rect::new(cx - r, cy - r, r * 2.0, r * 2.0), r, color);
}

fn fill_sparkle(frame: &mut Frame<'_>, cx: f32, cy: f32, r: f32, color: Color, clip: Rect) {
    let mut p = Path::new();
    p.move_to(cx, cy - r)
        .quad_to(cx, cy, cx + r, cy)
        .quad_to(cx, cy, cx, cy + r)
        .quad_to(cx, cy, cx - r, cy)
        .quad_to(cx, cy, cx, cy - r)
        .close();
    frame.fill_path(&p, FillRule::NonZero, color, clip);
}

#[allow(clippy::too_many_arguments)]
fn fill_confetti_ribbon(
    frame: &mut Frame<'_>,
    cx: f32,
    cy: f32,
    len: f32,
    thickness: f32,
    angle: f32,
    color: Color,
    clip: Rect,
) {
    let (sin, cos) = angle.sin_cos();
    let hw = len * 0.5;
    let hh = thickness * 0.5;
    let pt = |dx: f32, dy: f32| (cx + dx * cos - dy * sin, cy + dx * sin + dy * cos);
    let (x0, y0) = pt(-hw, -hh);
    let (x1, y1) = pt(hw, -hh);
    let (x2, y2) = pt(hw, hh);
    let (x3, y3) = pt(-hw, hh);
    let mut p = Path::new();
    p.move_to(x0, y0)
        .line_to(x1, y1)
        .line_to(x2, y2)
        .line_to(x3, y3)
        .close();
    frame.fill_path(&p, FillRule::NonZero, color, clip);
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
