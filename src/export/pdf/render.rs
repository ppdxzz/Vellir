//! Streams a paginated `PdfPlan` directly into `krilla::Document`, emitting OpenType-subsetted
//! text runs, vector shapes, images, running headers/footers, clickable link annotations,
//! PDF document metadata, and hierarchical bookmarks (`Outline`).

use std::io;

use cpui::Color;
use krilla::action::{Action, LinkAction};
use krilla::annotation::{Annotation, LinkAnnotation, Target};
use krilla::color::rgb;
use krilla::destination::{Destination, XyzDestination};
use krilla::geom::{Path, PathBuilder, Point, Rect, Size, Transform};
use krilla::metadata::Metadata;
use krilla::num::NormalizedF32;
use krilla::outline::{Outline, OutlineNode};
use krilla::page::PageSettings;
use krilla::paint::{Fill, FillRule, LineCap, LineJoin, Stroke, StrokeDash};
use krilla::surface::Surface;
use krilla::text::TextDirection;
use krilla::Document;

use crate::export::ExportOptions;
use crate::export::doc::ExportDoc;
use crate::export::fonts::{FontMeasurer, FontStyle};

use super::{LinkDest, PdfOp, PdfPlan, PlannedBookmark};

pub(crate) fn emit_pdf(
    doc: &ExportDoc,
    opts: &ExportOptions,
    plan: &PdfPlan,
    measurer: &mut FontMeasurer,
) -> io::Result<Vec<u8>> {
    let mut pdf = Document::new();

    // Document Metadata (Title, Author, Keywords, Creator)
    let mut meta = Metadata::new()
        .title(doc.title.clone())
        .creator("Vellir".to_owned())
        .producer("Vellir Native PDF Engine (krilla)".to_owned());
    if let Some((_, author)) = doc
        .frontmatter
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("author"))
    {
        meta = meta.authors(vec![author.clone()]);
    }
    if let Some((_, tags)) = doc
        .frontmatter
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("tags") || k.eq_ignore_ascii_case("keywords"))
    {
        let cleaned = tags.trim_matches(|c| c == '[' || c == ']');
        let kw: Vec<String> = cleaned
            .split(',')
            .map(|s| s.trim().trim_matches(|c| c == '"' || c == '\'').to_owned())
            .filter(|s| !s.is_empty())
            .collect();
        if !kw.is_empty() {
            meta = meta.keywords(kw);
        }
    }
    pdf.set_metadata(meta);

    let total_pages = plan.pages.len().max(1);
    let page_settings = PageSettings::from_wh(plan.page_w, plan.page_h)
        .ok_or_else(|| io::Error::other("无效的 PDF 页面尺寸"))?;
    let bg_color = opts.theme_spec.ui.background;
    let paint_page_bg = opts.theme_is_dark
        || (bg_color.r < 0.99 || bg_color.g < 0.99 || bg_color.b < 0.99);

    for (page_idx, planned) in plan.pages.iter().enumerate() {
        let mut page = pdf.start_page_with(page_settings.clone());

        // Attach clickable LinkAnnotations (external URIs + internal heading/TOC jumps).
        for link in &planned.links {
            let Some(rect) = Rect::from_xywh(link.x, link.y, link.w.max(1.0), link.h.max(1.0))
            else {
                continue;
            };
            let target = match &link.target {
                LinkDest::External(url) => {
                    if url.starts_with("http://")
                        || url.starts_with("https://")
                        || url.starts_with("mailto:")
                    {
                        Target::Action(Action::Link(LinkAction::new(url.clone())))
                    } else {
                        continue;
                    }
                }
                LinkDest::InternalAnchor(slug) => {
                    let Some(&(dest_page, dest_y)) = plan.anchors.get(slug) else {
                        continue;
                    };
                    let clamped_page = dest_page.min(total_pages - 1);
                    Target::Destination(Destination::Xyz(XyzDestination::new(
                        clamped_page,
                        Point::from_xy(0.0, dest_y.max(0.0)),
                    )))
                }
                LinkDest::PagePoint {
                    page_idx: dest_page,
                    y: dest_y,
                } => {
                    let clamped_page = (*dest_page).min(total_pages - 1);
                    Target::Destination(Destination::Xyz(XyzDestination::new(
                        clamped_page,
                        Point::from_xy(0.0, dest_y.max(0.0)),
                    )))
                }
            };
            page.add_annotation(Annotation::new_link(LinkAnnotation::new(rect, target), None));
        }

        let mut surface = page.surface();

        // Full-page theme background fill when using a toned paper or dark theme.
        if paint_page_bg
            && let Some(bg_path) = build_rect_path(0.0, 0.0, plan.page_w, plan.page_h, 0.0)
        {
            set_fill_color(&mut surface, bg_color);
            surface.set_stroke(None);
            surface.draw_path(&bg_path);
        }

        // Running Header & Footer (clean typographic rule + document/section title + page numbers).
        if opts.include_header_footer {
            draw_running_chrome(
                &mut surface,
                measurer,
                doc,
                opts,
                plan,
                page_idx,
                total_pages,
                planned.section_header.as_deref(),
                planned.is_toc,
            );
        }

        // Emit all vector/text/image operations for this page.
        for op in &planned.ops {
            match op {
                PdfOp::FillRect {
                    x,
                    y,
                    w,
                    h,
                    radius,
                    color,
                } => {
                    if let Some(path) = build_rect_path(*x, *y, *w, *h, *radius) {
                        set_fill_color(&mut surface, *color);
                        surface.set_stroke(None);
                        surface.draw_path(&path);
                    }
                }
                PdfOp::FillTopRoundedRect {
                    x,
                    y,
                    w,
                    h,
                    radius,
                    color,
                } => {
                    if let Some(path) = build_top_rounded_rect_path(*x, *y, *w, *h, *radius) {
                        set_fill_color(&mut surface, *color);
                        surface.set_stroke(None);
                        surface.draw_path(&path);
                    }
                }
                PdfOp::StrokeRect {
                    x,
                    y,
                    w,
                    h,
                    radius,
                    width,
                    color,
                } => {
                    if let Some(path) = build_rect_path(*x, *y, *w, *h, *radius) {
                        surface.set_fill(None);
                        set_stroke_color(&mut surface, *color, *width, false);
                        surface.draw_path(&path);
                    }
                }
                PdfOp::Line {
                    x0,
                    y0,
                    x1,
                    y1,
                    width,
                    color,
                    dashed,
                } => {
                    let mut pb = PathBuilder::new();
                    pb.move_to(*x0, *y0);
                    pb.line_to(*x1, *y1);
                    if let Some(path) = pb.finish() {
                        surface.set_fill(None);
                        set_stroke_color(&mut surface, *color, *width, *dashed);
                        surface.draw_path(&path);
                    }
                }
                PdfOp::Polygon {
                    points,
                    fill,
                    stroke,
                } => {
                    if points.len() >= 3 {
                        let mut pb = PathBuilder::new();
                        pb.move_to(points[0].0, points[0].1);
                        for &(px, py) in &points[1..] {
                            pb.line_to(px, py);
                        }
                        pb.close();
                        if let Some(path) = pb.finish() {
                            if let Some(fc) = fill {
                                set_fill_color(&mut surface, *fc);
                            } else {
                                surface.set_fill(None);
                            }
                            if let Some((sw, sc)) = stroke {
                                set_stroke_color(&mut surface, *sc, *sw, false);
                            } else {
                                surface.set_stroke(None);
                            }
                            surface.draw_path(&path);
                        }
                    }
                }
                PdfOp::Text {
                    x,
                    baseline_y,
                    text,
                    style,
                    font_size,
                    color,
                } => {
                    draw_fallback_text(
                        &mut surface,
                        measurer,
                        *x,
                        *baseline_y,
                        text,
                        *style,
                        *font_size,
                        *color,
                    );
                }
                PdfOp::Image { x, y, w, h, image } => {
                    if let Some(size) = Size::from_wh(*w, *h) {
                        surface.push_transform(&Transform::from_translate(*x, *y));
                        surface.draw_image(image.clone(), size);
                        surface.pop();
                    }
                }
            }
        }

        surface.finish();
        page.finish();
    }

    // Hierarchical PDF Outline / Bookmarks
    if opts.include_bookmarks && !plan.bookmarks.is_empty() {
        let outline = build_pdf_outline(&plan.bookmarks, total_pages);
        pdf.set_outline(outline);
    }

    pdf.finish()
        .map_err(|err| io::Error::other(format!("生成 PDF 失败：{err:?}")))
}

#[allow(clippy::too_many_arguments)]
fn draw_running_chrome(
    surface: &mut Surface<'_>,
    measurer: &mut FontMeasurer,
    doc: &ExportDoc,
    opts: &ExportOptions,
    plan: &PdfPlan,
    page_idx: usize,
    total_pages: usize,
    section_header: Option<&str>,
    is_toc: bool,
) {
    let muted = opts.theme_spec.ui.muted_foreground;
    let border = opts.theme_spec.ui.border;
    let font_size = 8.0;
    let content_w = plan.page_w - plan.margin_x * 2.0;

    // Running Header (shown on pages after page 1, or on TOC pages after first)
    if page_idx > 0 && !is_toc {
        let header_y = (plan.margin_top - 18.0).max(16.0);
        draw_fallback_text(
            surface,
            measurer,
            plan.margin_x,
            header_y,
            &doc.title,
            FontStyle::Regular,
            font_size,
            muted,
        );
        if let Some(sec) = section_header
            && sec != doc.title
        {
            let sw = measurer.measure_text(FontStyle::Regular, sec, font_size);
            let max_sec_w = content_w * 0.48;
            let (label, lw) = if sw <= max_sec_w {
                (sec.to_owned(), sw)
            } else {
                let mut truncated = String::new();
                let mut acc = 0.0f32;
                let ell = measurer.measure_text(FontStyle::Regular, "…", font_size);
                for ch in sec.chars() {
                    let cw = measurer.char_width(FontStyle::Regular, ch, font_size);
                    if acc + cw + ell > max_sec_w {
                        break;
                    }
                    truncated.push(ch);
                    acc += cw;
                }
                truncated.push('…');
                (truncated, acc + ell)
            };
            draw_fallback_text(
                surface,
                measurer,
                plan.margin_x + content_w - lw,
                header_y,
                &label,
                FontStyle::Regular,
                font_size,
                muted,
            );
        }
        let rule_y = header_y + 5.0;
        let mut pb = PathBuilder::new();
        pb.move_to(plan.margin_x, rule_y);
        pb.line_to(plan.margin_x + content_w, rule_y);
        if let Some(path) = pb.finish() {
            surface.set_fill(None);
            set_stroke_color(surface, border, 0.45, false);
            surface.draw_path(&path);
        }
    }

    // Running Footer: subtle hairline + centered page number `X / Y`
    let footer_y = (plan.page_h - plan.margin_bottom + 20.0).min(plan.page_h - 14.0);
    let page_label = format!("{} / {}", page_idx + 1, total_pages);
    let pw = measurer.measure_text(FontStyle::Regular, &page_label, font_size);
    draw_fallback_text(
        surface,
        measurer,
        plan.margin_x + (content_w - pw) * 0.5,
        footer_y,
        &page_label,
        FontStyle::Regular,
        font_size,
        muted,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_fallback_text(
    surface: &mut Surface<'_>,
    measurer: &mut FontMeasurer,
    x: f32,
    baseline_y: f32,
    text: &str,
    style: FontStyle,
    font_size: f32,
    color: Color,
) {
    if text.is_empty() {
        return;
    }
    set_fill_color(surface, color);
    surface.set_stroke(None);
    let runs = measurer.split_runs(style, text, font_size);
    let mut cx = x;
    for run in runs {
        let font = measurer.face(run.face_idx).krilla.clone();
        surface.draw_text(
            Point::from_xy(cx, baseline_y),
            font,
            font_size,
            run.text,
            false,
            TextDirection::LeftToRight,
        );
        cx += run.width;
    }
}

/// Builds a properly nested PDF bookmark tree (`H1 -> H2 -> H3 ...`).
fn build_pdf_outline(bookmarks: &[PlannedBookmark], total_pages: usize) -> Outline {
    struct StackEntry {
        level: u8,
        node: OutlineNode,
    }

    let mut outline = Outline::new();
    let mut stack: Vec<StackEntry> = Vec::new();

    for bm in bookmarks {
        let page_idx = bm.page_idx.min(total_pages.saturating_sub(1));
        let dest = XyzDestination::new(page_idx, Point::from_xy(0.0, bm.y.max(0.0)));
        let node = OutlineNode::new(bm.title.clone(), dest).with_open(bm.level <= 2);

        while let Some(top) = stack.last()
            && top.level >= bm.level
        {
            let finished = stack.pop().unwrap().node;
            if let Some(parent) = stack.last_mut() {
                parent.node.push_child(finished);
            } else {
                outline.push_child(finished);
            }
        }
        stack.push(StackEntry {
            level: bm.level,
            node,
        });
    }

    while let Some(entry) = stack.pop() {
        if let Some(parent) = stack.last_mut() {
            parent.node.push_child(entry.node);
        } else {
            outline.push_child(entry.node);
        }
    }
    outline
}

fn to_krilla_rgb(c: Color) -> (rgb::Color, NormalizedF32) {
    let r = (c.r.clamp(0.0, 1.0) * 255.0).round() as u8;
    let g = (c.g.clamp(0.0, 1.0) * 255.0).round() as u8;
    let b = (c.b.clamp(0.0, 1.0) * 255.0).round() as u8;
    let a = NormalizedF32::new(c.a.clamp(0.0, 1.0)).unwrap_or(NormalizedF32::ONE);
    (rgb::Color::new(r, g, b), a)
}

fn set_fill_color(surface: &mut Surface<'_>, color: Color) {
    let (rgb_color, opacity) = to_krilla_rgb(color);
    surface.set_fill(Some(Fill {
        paint: rgb_color.into(),
        opacity,
        rule: FillRule::NonZero,
    }));
}

fn set_stroke_color(surface: &mut Surface<'_>, color: Color, width: f32, dashed: bool) {
    let (rgb_color, opacity) = to_krilla_rgb(color);
    let dash = dashed.then(|| StrokeDash {
        array: vec![2.5, 2.5],
        offset: 0.0,
    });
    surface.set_stroke(Some(Stroke {
        paint: rgb_color.into(),
        width,
        miter_limit: 4.0,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        opacity,
        dash,
    }));
}

fn build_rect_path(x: f32, y: f32, w: f32, h: f32, radius: f32) -> Option<Path> {
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let mut pb = PathBuilder::new();
    let r = radius.min(w * 0.5).min(h * 0.5).max(0.0);
    if r < 0.01 {
        let rect = Rect::from_xywh(x, y, w, h)?;
        pb.push_rect(rect);
    } else {
        // Standard cubic Bezier quarter-circle approximation (k = 0.55228475).
        let k = r * 0.552_284_8;
        pb.move_to(x + r, y);
        pb.line_to(x + w - r, y);
        pb.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
        pb.line_to(x + w, y + h - r);
        pb.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
        pb.line_to(x + r, y + h);
        pb.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
        pb.line_to(x, y + r);
        pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
        pb.close();
    }
    pb.finish()
}

fn build_top_rounded_rect_path(x: f32, y: f32, w: f32, h: f32, radius: f32) -> Option<Path> {
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let mut pb = PathBuilder::new();
    let r = radius.min(w * 0.5).min(h).max(0.0);
    if r < 0.01 {
        let rect = Rect::from_xywh(x, y, w, h)?;
        pb.push_rect(rect);
    } else {
        let k = r * 0.552_284_8;
        pb.move_to(x + r, y);
        pb.line_to(x + w - r, y);
        pb.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
        pb.line_to(x + w, y + h);
        pb.line_to(x, y + h);
        pb.line_to(x, y + r);
        pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
        pb.close();
    }
    pb.finish()
}
