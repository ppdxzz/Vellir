use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{SystemTime, UNIX_EPOCH};

use cpui::Waker;
use image::imageops::FilterType;

/// Maximum RGBA pixel cache budget (~64 MB) to keep Vellir lightweight on image-heavy vaults.
const MAX_CACHE_BYTES: usize = 64 * 1024 * 1024;
/// Maximum concurrent background image decode workers.
const MAX_CONCURRENT_DECODES: usize = 4;

/// A Retina-ready, pre-resampled RGBA bitmap sized to exact physical display pixels so
/// `Frame::pixels` can blit it 1:1 with zero nearest-neighbor blur.
#[derive(Debug, Clone)]
pub struct RenderedImage {
    pub phys_w: u32,
    pub phys_h: u32,
    pub rgba: Arc<[u8]>,
}

impl RenderedImage {
    fn byte_len(&self) -> usize {
        self.rgba.len()
    }
}

#[derive(Debug, Clone, Hash, PartialEq, Eq)]
struct CacheKey {
    path: PathBuf,
    phys_w: u32,
    phys_h: u32,
}

#[derive(Debug)]
struct CachedBitmap {
    mtime: Option<SystemTime>,
    last_used: u64,
    image: Option<RenderedImage>,
}

#[derive(Debug)]
struct DimEntry {
    mtime: Option<SystemTime>,
    dims: Option<(u32, u32)>,
}

struct DecodeResult {
    key: CacheKey,
    mtime: Option<SystemTime>,
    natural_dims: Option<(u32, u32)>,
    image: Option<RenderedImage>,
}

/// Summary of background image decodes drained on the current frame.
#[derive(Debug, Clone, Copy, Default)]
pub struct ImagePollStatus {
    pub arrived: bool,
    pub dims_changed: bool,
}

/// Non-blocking, LRU-bounded image cache:
/// - Reads image headers synchronously (`image::image_dimensions`, ~50us) so layout height is
///   known immediately on frame 1 with zero jump.
/// - Decodes and resamples (`FilterType::CatmullRom`) on a bounded background pool (max 4 workers)
///   only for images near the visible viewport, waking CPUI via `Waker::wake()` when ready.
/// - Evicts least-recently-used bitmaps above 64 MB while allowing multiple sizes of the same
///   path to coexist cleanly inside the budget.
pub struct ImageStore {
    dims: HashMap<PathBuf, DimEntry>,
    bitmaps: HashMap<CacheKey, CachedBitmap>,
    in_flight: HashSet<CacheKey>,
    resolved_cache: HashMap<String, Option<PathBuf>>,
    tx: Sender<DecodeResult>,
    rx: Receiver<DecodeResult>,
    total_bytes: usize,
    tick: u64,
}

impl Default for ImageStore {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            dims: HashMap::new(),
            bitmaps: HashMap::new(),
            in_flight: HashSet::new(),
            resolved_cache: HashMap::new(),
            tx,
            rx,
            total_bytes: 0,
            tick: 0,
        }
    }
}

impl ImageStore {
    pub fn clear_resolution_cache(&mut self) {
        self.resolved_cache.clear();
    }

    /// Drains any background-decoded images into the LRU cache.
    /// Reports whether new pixels arrived and whether any file's natural dimensions changed
    /// (e.g. externally replaced with a different aspect ratio).
    pub fn poll_ready(&mut self) -> ImagePollStatus {
        let mut status = ImagePollStatus::default();
        while let Ok(res) = self.rx.try_recv() {
            self.in_flight.remove(&res.key);

            if let Some(nat) = res.natural_dims {
                let prev = self.dims.get(&res.key.path).and_then(|d| d.dims);
                if prev != Some(nat) {
                    status.dims_changed = true;
                }
                self.dims.insert(
                    res.key.path.clone(),
                    DimEntry {
                        mtime: res.mtime,
                        dims: Some(nat),
                    },
                );
            }

            // Allow multiple display sizes of the same path to coexist inside the 64 MB LRU
            // budget (e.g. `![[a.png|300]]` and `![[a.png|400]]` in the same note never thrash!).
            if let Some(old) = self.bitmaps.remove(&res.key)
                && let Some(img) = old.image
            {
                self.total_bytes = self.total_bytes.saturating_sub(img.byte_len());
            }

            if let Some(img) = &res.image {
                self.total_bytes += img.byte_len();
            }

            self.tick = self.tick.wrapping_add(1);
            self.bitmaps.insert(
                res.key,
                CachedBitmap {
                    mtime: res.mtime,
                    last_used: self.tick,
                    image: res.image,
                },
            );
            self.evict_over_budget();
            status.arrived = true;
        }
        status
    }

    /// Resolves `target` and reads natural `(width, height)` cheaply from image file headers
    /// (zero pixel decoding).
    pub fn resolve_and_natural_size(
        &mut self,
        target: &str,
        current_file: Option<&Path>,
        workspace_dir: Option<&Path>,
    ) -> Option<(PathBuf, u32, u32)> {
        let path = self.resolve_path(target, current_file, workspace_dir)?;
        let mtime = std::fs::metadata(&path).ok().and_then(|m| m.modified().ok());
        if let Some(entry) = self.dims.get(&path)
            && entry.mtime == mtime
        {
            return entry.dims.map(|(w, h)| (path, w, h));
        }
        let dims = image::image_dimensions(&path).ok();
        self.dims.insert(path.clone(), DimEntry { mtime, dims });
        dims.map(|(w, h)| (path, w, h))
    }

    /// Fast read-only lookup for painting (returns exact cached size, or temporary fallback
    /// size during window resize so images never flicker blank).
    pub fn get_cached(&self, path: &Path, phys_w: u32, phys_h: u32) -> Option<RenderedImage> {
        let key = CacheKey {
            path: path.to_path_buf(),
            phys_w: phys_w.max(1),
            phys_h: phys_h.max(1),
        };
        if let Some(entry) = self.bitmaps.get(&key) {
            return entry.image.clone();
        }
        self.bitmaps
            .iter()
            .find(|(k, _)| k.path == path)
            .and_then(|(_, e)| e.image.clone())
    }

    /// Ensures `(path, phys_w, phys_h)` is cached or queued for background decode.
    /// Called ONLY for images near the visible viewport so large documents (>64 MB total images)
    /// never thrash the LRU cache!
    pub fn request_for_path(&mut self, path: &Path, phys_w: u32, phys_h: u32, waker: &Waker) {
        let key = CacheKey {
            path: path.to_path_buf(),
            phys_w: phys_w.max(1),
            phys_h: phys_h.max(1),
        };
        let mtime = std::fs::metadata(path).ok().and_then(|m| m.modified().ok());

        if let Some(entry) = self.bitmaps.get_mut(&key)
            && entry.mtime == mtime
        {
            self.tick = self.tick.wrapping_add(1);
            entry.last_used = self.tick;
            return;
        }

        if !self.in_flight.contains(&key) && self.in_flight.len() < MAX_CONCURRENT_DECODES {
            self.in_flight.insert(key.clone());
            let tx = self.tx.clone();
            let waker = waker.clone();
            std::thread::spawn(move || {
                let (natural_dims, image) = decode_and_resample(&key.path, key.phys_w, key.phys_h);
                let _ = tx.send(DecodeResult {
                    key,
                    mtime,
                    natural_dims,
                    image,
                });
                waker.wake();
            });
        }
    }

    fn evict_over_budget(&mut self) {
        while self.total_bytes > MAX_CACHE_BYTES && self.bitmaps.len() > 1 {
            let oldest = self
                .bitmaps
                .iter()
                .min_by_key(|(_, entry)| entry.last_used)
                .map(|(k, _)| k.clone());
            let Some(oldest_key) = oldest else {
                break;
            };
            if let Some(removed) = self.bitmaps.remove(&oldest_key)
                && let Some(img) = removed.image
            {
                self.total_bytes = self.total_bytes.saturating_sub(img.byte_len());
            }
        }
    }

    fn resolve_path(
        &mut self,
        target: &str,
        current_file: Option<&Path>,
        workspace_dir: Option<&Path>,
    ) -> Option<PathBuf> {
        if target.starts_with("http://") || target.starts_with("https://") {
            return None;
        }
        let decoded_target = percent_decode(target);
        if let Some(cached) = self.resolved_cache.get(&decoded_target)
            && cached.as_ref().is_some_and(|p| p.exists())
        {
            return cached.clone();
        }

        let found = find_image_path(&decoded_target, current_file, workspace_dir);
        self.resolved_cache.insert(decoded_target, found.clone());
        found
    }
}

fn decode_and_resample(
    path: &Path,
    phys_w: u32,
    phys_h: u32,
) -> (Option<(u32, u32)>, Option<RenderedImage>) {
    let Ok(src) = image::open(path) else {
        return (None, None);
    };
    let nat = (src.width(), src.height());
    let rgba_img = if src.width() == phys_w && src.height() == phys_h {
        src.to_rgba8()
    } else {
        // CatmullRom bicubic: crisp text on Retina 2x displays and ~2.5x faster than Lanczos3.
        src.resize_exact(phys_w, phys_h, FilterType::CatmullRom)
            .to_rgba8()
    };
    (
        Some(nat),
        Some(RenderedImage {
            phys_w,
            phys_h,
            rgba: Arc::from(rgba_img.into_raw()),
        }),
    )
}

/// Saves a pasted PNG screenshot into `<base_dir>/assets/vellir-<ts>.png` and returns the
/// Markdown link path to insert into the document.
pub fn save_pasted_png(
    png_bytes: &[u8],
    current_file: Option<&Path>,
    workspace_dir: Option<&Path>,
) -> Result<(PathBuf, String), String> {
    let base_dir = current_file
        .and_then(|p| p.parent())
        .map(Path::to_path_buf)
        .or_else(|| workspace_dir.map(Path::to_path_buf))
        .unwrap_or_else(|| {
            std::env::var_os("HOME")
                .map(|h| PathBuf::from(h).join("Pictures").join("Vellir"))
                .unwrap_or_else(std::env::temp_dir)
        });

    let assets_dir = base_dir.join("assets");
    std::fs::create_dir_all(&assets_dir)
        .map_err(|e| format!("Failed to create assets dir: {e}"))?;

    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let file_name = format!("vellir-{millis}.png");
    let full_path = assets_dir.join(&file_name);

    std::fs::write(&full_path, png_bytes).map_err(|e| format!("Failed to save image: {e}"))?;

    let link_target = if current_file.is_some() || workspace_dir.is_some() {
        format!("assets/{file_name}")
    } else {
        full_path.to_string_lossy().into_owned()
    };

    Ok((full_path, link_target))
}

/// Resolves a Markdown / Obsidian image target relative to `current_file` or `workspace_dir`
/// (supports percent-encoding and common attachment folders like `assets/`, `attachments/`, etc.).
pub fn resolve_image_path(
    target: &str,
    current_file: Option<&Path>,
    workspace_dir: Option<&Path>,
) -> Option<PathBuf> {
    if target.starts_with("http://") || target.starts_with("https://") {
        return None;
    }
    let decoded = percent_decode(target);
    find_image_path(&decoded, current_file, workspace_dir)
}

fn find_image_path(
    target: &str,
    current_file: Option<&Path>,
    workspace_dir: Option<&Path>,
) -> Option<PathBuf> {
    let direct = PathBuf::from(target);
    if direct.is_absolute() && direct.is_file() {
        return Some(direct);
    }

    let doc_dir = current_file.and_then(|p| p.parent());
    let attachment_dirs = ["", "assets", "attachments", "images", "media", "Pasted"];

    if let Some(dir) = doc_dir {
        for sub in attachment_dirs {
            let cand = if sub.is_empty() {
                dir.join(target)
            } else {
                dir.join(sub).join(target)
            };
            if cand.is_file() {
                return Some(cand);
            }
        }
    }

    if let Some(ws) = workspace_dir {
        for sub in attachment_dirs {
            let cand = if sub.is_empty() {
                ws.join(target)
            } else {
                ws.join(sub).join(target)
            };
            if cand.is_file() {
                return Some(cand);
            }
        }
        if let Some(file_name) = Path::new(target).file_name()
            && let Some(found) = search_by_filename(ws, file_name, 0, 4)
        {
            return Some(found);
        }
    }

    None
}

fn search_by_filename(
    dir: &Path,
    target_name: &std::ffi::OsStr,
    depth: usize,
    max_depth: usize,
) -> Option<PathBuf> {
    let read_dir = std::fs::read_dir(dir).ok()?;
    let mut subdirs = Vec::new();
    for entry in read_dir.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.starts_with('.') || name_str == "target" || name_str == "node_modules" {
            continue;
        }
        if path.is_file() {
            if name == target_name {
                return Some(path);
            }
        } else if path.is_dir() && depth < max_depth {
            subdirs.push(path);
        }
    }
    for sub in subdirs {
        if let Some(found) = search_by_filename(&sub, target_name, depth + 1, max_depth) {
            return Some(found);
        }
    }
    None
}

pub(crate) fn percent_decode(s: &str) -> String {
    if !s.contains('%') {
        return s.to_owned();
    }
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_owned())
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}
