//! Native pure-Rust publishing-grade PDF engine built on `krilla`.
//!
//! Architecture:
//! - `layout.rs`: CJK Kinsoku line-breaking, two-pass TOC pagination, keep-with-next headings,
//!   widow/orphan control, multi-page tables with repeated headers, and vector Mermaid/Math layout.
//! - `render.rs`: Streams laid-out pages directly into `krilla::Document` with OpenType font
//!   subsetting, hierarchical PDF bookmarks (`Outline`), internal/external link annotations,
//!   and crisp vector paths.

mod layout;
mod render;

use std::collections::HashMap;
use std::io;
use std::path::Path;
use std::sync::Arc;

use cpui::Color;
use krilla::image::Image as KrillaImage;

use crate::export::ExportOptions;
use crate::export::doc::ExportDoc;
use crate::export::fonts::{FontMeasurer, FontStyle, PdfFontSet};

/// Renders `doc` into a complete, self-contained PDF byte buffer.
pub fn render_pdf(
    doc: &ExportDoc,
    opts: &ExportOptions,
    current_file: Option<&Path>,
    workspace_dir: Option<&Path>,
) -> io::Result<Vec<u8>> {
    let font_set = PdfFontSet::global()?;
    let mut measurer = FontMeasurer::new(&font_set);
    let plan = layout::layout_document(doc, opts, &mut measurer, current_file, workspace_dir);
    render::emit_pdf(doc, opts, &plan, &mut measurer)
}

/// Complete paginated plan ready for single-pass emission to `krilla`.
pub(crate) struct PdfPlan {
    pub page_w: f32,
    pub page_h: f32,
    pub margin_x: f32,
    pub margin_top: f32,
    pub margin_bottom: f32,
    pub pages: Vec<PlannedPage>,
    /// Resolved anchor locations `(page_index, y_pt)` keyed by heading `id`.
    pub anchors: HashMap<String, (usize, f32)>,
    /// Ordered headings with final 0-based page index and y position for PDF bookmarks.
    pub bookmarks: Vec<PlannedBookmark>,
}

pub(crate) struct PlannedPage {
    /// Background cards & quote bars emitted behind `ops` in O(1) without shifting foreground ops.
    pub bg_ops: Vec<PdfOp>,
    pub ops: Vec<PdfOp>,
    pub links: Vec<PlannedLink>,
    pub section_header: Option<String>,
    pub is_toc: bool,
}

pub(crate) struct PlannedBookmark {
    pub level: u8,
    pub title: String,
    pub page_idx: usize,
    pub y: f32,
}

pub(crate) struct PlannedLink {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub target: LinkDest,
}

#[derive(Clone)]
pub(crate) enum LinkDest {
    External(String),
    InternalAnchor(String),
    PagePoint { page_idx: usize, y: f32 },
}

pub(crate) enum PdfOp {
    FillRect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        radius: f32,
        color: Color,
    },
    FillTopRoundedRect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        radius: f32,
        color: Color,
    },
    StrokeRect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        radius: f32,
        width: f32,
        color: Color,
    },
    Line {
        x0: f32,
        y0: f32,
        x1: f32,
        y1: f32,
        width: f32,
        color: Color,
        dashed: bool,
    },
    Polygon {
        points: Vec<(f32, f32)>,
        fill: Option<Color>,
        stroke: Option<(f32, Color)>,
    },
    Text {
        x: f32,
        baseline_y: f32,
        text: String,
        style: FontStyle,
        font_size: f32,
        color: Color,
    },
    Image {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        image: KrillaImage,
    },
}

/// Shared loaded image cache per PDF export so duplicate images are decoded & embedded only once.
pub(crate) struct ExportImageCache {
    items: HashMap<String, Option<Arc<CachedPdfImage>>>,
}

pub(crate) struct CachedPdfImage {
    pub krilla: KrillaImage,
    pub width_px: u32,
    pub height_px: u32,
}

impl ExportImageCache {
    pub fn new() -> Self {
        Self {
            items: HashMap::new(),
        }
    }

    pub fn load(
        &mut self,
        src: &str,
        current_file: Option<&Path>,
        workspace_dir: Option<&Path>,
    ) -> Option<Arc<CachedPdfImage>> {
        if let Some(entry) = self.items.get(src) {
            return entry.clone();
        }
        let loaded = load_pdf_image(src, current_file, workspace_dir).map(Arc::new);
        self.items.insert(src.to_owned(), loaded.clone());
        loaded
    }
}

fn load_pdf_image(
    src: &str,
    current_file: Option<&Path>,
    workspace_dir: Option<&Path>,
) -> Option<CachedPdfImage> {
    if src.contains("://") || src.starts_with("//") || src.starts_with("data:") {
        return None;
    }
    let path = crate::images::resolve_image_path(src, current_file, workspace_dir)?;
    let meta = std::fs::metadata(&path).ok()?;
    if !meta.is_file() || meta.len() > 25 * 1024 * 1024 {
        return None;
    }
    let bytes = std::fs::read(&path).ok()?;
    let format = image::guess_format(&bytes).ok()?;

    // Apply EXIF orientation when present (e.g. smartphone portrait JPEGs) since PDF viewers ignore EXIF tags.
    let oriented_png = if let Ok(reader) =
        image::ImageReader::with_format(std::io::Cursor::new(&bytes), format).into_decoder()
    {
        use image::ImageDecoder;
        let mut decoder = reader;
        let orient = decoder
            .orientation()
            .unwrap_or(image::metadata::Orientation::NoTransforms);
        if orient != image::metadata::Orientation::NoTransforms {
            let mut img = image::DynamicImage::from_decoder(decoder).ok()?;
            img.apply_orientation(orient);
            let mut buf = std::io::Cursor::new(Vec::new());
            img.write_to(&mut buf, image::ImageFormat::Png).ok()?;
            Some(buf.into_inner())
        } else {
            None
        }
    } else {
        None
    };

    let krilla_img = if let Some(png_bytes) = oriented_png {
        KrillaImage::from_png(krilla::Data::from(png_bytes), true).ok()?
    } else {
        let data = krilla::Data::from(bytes);
        match format {
            image::ImageFormat::Png => KrillaImage::from_png(data, true).ok()?,
            image::ImageFormat::Jpeg => KrillaImage::from_jpeg(data, true).ok()?,
            image::ImageFormat::Gif => KrillaImage::from_gif(data, true).ok()?,
            image::ImageFormat::WebP => KrillaImage::from_webp(data, true).ok()?,
            _ => return None,
        }
    };
    let (w, h) = krilla_img.size();
    Some(CachedPdfImage {
        krilla: krilla_img,
        width_px: w,
        height_px: h,
    })
}
