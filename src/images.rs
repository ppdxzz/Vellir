use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use cpui::Waker;
use image::imageops::FilterType;
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageReader};

/// Maximum RGBA pixel cache budget (~64 MB) to keep Vellir lightweight on image-heavy vaults.
const MAX_CACHE_BYTES: usize = 64 * 1024 * 1024;
/// Maximum concurrent background image decode workers.
const MAX_CONCURRENT_DECODES: usize = 4;
// 按原图和缩放中间缓冲估算并发占用，单张大图独占处理。
const DECODE_BUDGET: u64 = 128 * 1024 * 1024;
/// Minimum interval between `stat()` re-validations for an already-cached bitmap so mouse
/// movement and scrolling never spam synchronous filesystem syscalls on the UI thread.
const CACHE_REVALIDATE_INTERVAL: Duration = Duration::from_secs(2);

type FileStamp = (SystemTime, u64);

fn file_stamp(path: &Path) -> Option<FileStamp> {
    let meta = std::fs::metadata(path).ok()?;
    let mtime = meta.modified().ok()?;
    Some((mtime, meta.len()))
}

fn read_oriented_dimensions(path: &Path) -> Option<(u32, u32)> {
    let reader = ImageReader::open(path).ok()?.with_guessed_format().ok()?;
    let mut decoder = reader.into_decoder().ok()?;
    let (w, h) = decoder.dimensions();
    let orient = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    if matches!(
        orient,
        Orientation::Rotate90
            | Orientation::Rotate270
            | Orientation::Rotate90FlipH
            | Orientation::Rotate270FlipH
    ) {
        Some((h, w))
    } else {
        Some((w, h))
    }
}

/// A Retina-ready, pre-resampled RGBA bitmap sized to exact physical display pixels so
/// `Frame::pixels` can blit it 1:1 with zero nearest-neighbor blur.
#[derive(Debug, Clone)]
pub struct RenderedImage {
    pub phys_w: u32,
    pub phys_h: u32,
    pub rgba: Arc<Vec<u8>>,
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
    stamp: Option<FileStamp>,
    last_checked: Instant,
    last_used: u64,
    image: Option<RenderedImage>,
}

#[derive(Debug)]
struct DimEntry {
    stamp: Option<FileStamp>,
    dims: Option<(u32, u32)>,
}

struct DecodeResult {
    key: CacheKey,
    stamp: Option<FileStamp>,
    natural_dims: Option<(u32, u32)>,
    image: Option<RenderedImage>,
}

struct ImageLookup {
    cancelled: Arc<AtomicBool>,
    results: Receiver<HashMap<String, PathBuf>>,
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
    in_flight: HashMap<CacheKey, u64>,
    resolved_cache: HashMap<String, Option<PathBuf>>,
    tx: Sender<DecodeResult>,
    rx: Receiver<DecodeResult>,
    total_bytes: usize,
    tick: u64,
    pending: Vec<String>,
    lookup: Option<ImageLookup>,
    /// 粘贴图片与解析无目录双链共用的文稿相对目录。
    pub(crate) extra_folder: String,
}

impl Default for ImageStore {
    fn default() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            dims: HashMap::new(),
            bitmaps: HashMap::new(),
            in_flight: HashMap::new(),
            resolved_cache: HashMap::new(),
            tx,
            rx,
            total_bytes: 0,
            tick: 0,
            pending: Vec::new(),
            lookup: None,
            extra_folder: "assets".to_owned(),
        }
    }
}

impl ImageStore {
    pub fn clear_resolution_cache(&mut self) -> bool {
        if let Some(lookup) = &self.lookup {
            lookup.cancelled.store(true, Ordering::Relaxed);
        }
        self.pending.clear();
        // Expire cached bitmap stat timestamps so explicit refreshes immediately re-check disk.
        let expired = Instant::now()
            .checked_sub(CACHE_REVALIDATE_INTERVAL)
            .unwrap_or_else(Instant::now);
        for entry in self.bitmaps.values_mut() {
            entry.last_checked = expired;
        }
        let had_entries = !self.resolved_cache.is_empty();
        self.resolved_cache.clear();
        had_entries
    }

    /// Drains any background-decoded images into the LRU cache.
    /// Reports whether new pixels arrived and whether any file's natural dimensions changed
    /// (e.g. externally replaced with a different aspect ratio).
    pub fn poll_ready(&mut self) -> ImagePollStatus {
        let mut status = ImagePollStatus::default();
        if let Some(lookup) = &self.lookup {
            match lookup.results.try_recv() {
                Ok(found) => {
                    if !lookup.cancelled.load(Ordering::Relaxed) && !found.is_empty() {
                        self.resolved_cache.extend(found.into_iter().map(|(target, path)| (target, Some(path))));
                        status.dims_changed = true;
                        status.arrived = true;
                    }
                    self.lookup = None;
                }
                Err(TryRecvError::Disconnected) => self.lookup = None,
                Err(TryRecvError::Empty) => {}
            }
        }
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
                        stamp: res.stamp,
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
                    stamp: res.stamp,
                    last_checked: Instant::now(),
                    last_used: self.tick,
                    image: res.image,
                },
            );
            self.evict_over_budget();
            status.arrived = true;
        }
        status
    }

    /// Resolves `target` and reads EXIF-oriented natural `(width, height)` cheaply from image headers
    /// (zero pixel decoding).
    pub fn resolve_and_natural_size(
        &mut self,
        target: &str,
        current_file: Option<&Path>,
        workspace_dir: Option<&Path>,
    ) -> Option<(PathBuf, u32, u32)> {
        let path = self.resolve_path(target, current_file, workspace_dir)?;
        let stamp = file_stamp(&path);
        if let Some(entry) = self.dims.get(&path)
            && entry.stamp == stamp
        {
            return entry.dims.map(|(w, h)| (path, w, h));
        }
        let dims = read_oriented_dimensions(&path);
        self.dims.insert(path.clone(), DimEntry { stamp, dims });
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
    /// never thrash the LRU cache! Avoids per-frame `stat()` syscalls on hot cache hits.
    pub fn request_for_path(&mut self, path: &Path, phys_w: u32, phys_h: u32, waker: &Waker) {
        let key = CacheKey {
            path: path.to_path_buf(),
            phys_w: phys_w.max(1),
            phys_h: phys_h.max(1),
        };
        let now = Instant::now();
        let stamp = if let Some(entry) = self.bitmaps.get_mut(&key) {
            if now.saturating_duration_since(entry.last_checked) < CACHE_REVALIDATE_INTERVAL {
                self.tick = self.tick.wrapping_add(1);
                entry.last_used = self.tick;
                return;
            }
            let current = file_stamp(path);
            entry.last_checked = now;
            if entry.stamp == current {
                self.tick = self.tick.wrapping_add(1);
                entry.last_used = self.tick;
                return;
            }
            current
        } else {
            file_stamp(path)
        };

        if !self.in_flight.contains_key(&key) && self.in_flight.len() < MAX_CONCURRENT_DECODES {
            let pixels = u64::from(key.phys_w) * u64::from(key.phys_h);
            if pixels > (MAX_CACHE_BYTES / 4) as u64 {
                return;
            }
            // image 的双三次缩放先生成原始宽度 × 目标高度的浮点 RGBA 缓冲。
            let (width, height) = self.dims.get(path).and_then(|entry| entry.dims).unwrap_or((key.phys_w, key.phys_h));
            let source = (u64::from(width) * u64::from(height)).saturating_mul(4);
            let scratch = if (width, height) == (key.phys_w, key.phys_h) { 0 } else { u64::from(width) * u64::from(key.phys_h) * 16 };
            let bytes = source.saturating_add(scratch).saturating_add(pixels * 4);
            if !self.in_flight.is_empty() && self.in_flight.values().sum::<u64>().saturating_add(bytes) > DECODE_BUDGET {
                return;
            }
            self.in_flight.insert(key.clone(), bytes);
            let tx = self.tx.clone();
            let waker = waker.clone();
            std::thread::spawn(move || {
                // Guarantee `in_flight` release even if a corrupt image panics inside a codec.
                struct DecodeGuard {
                    key: Option<CacheKey>,
                    stamp: Option<FileStamp>,
                    tx: Sender<DecodeResult>,
                    waker: Waker,
                }
                impl Drop for DecodeGuard {
                    fn drop(&mut self) {
                        if let Some(key) = self.key.take() {
                            let _ = self.tx.send(DecodeResult {
                                key,
                                stamp: self.stamp,
                                natural_dims: None,
                                image: None,
                            });
                            self.waker.wake();
                        }
                    }
                }
                let mut guard = DecodeGuard {
                    key: Some(key.clone()),
                    stamp,
                    tx: tx.clone(),
                    waker: waker.clone(),
                };
                let (natural_dims, image) = decode_and_resample(&key.path, key.phys_w, key.phys_h);
                guard.key = None;
                let _ = tx.send(DecodeResult {
                    key,
                    stamp,
                    natural_dims,
                    image,
                });
                waker.wake();
            });
        }
    }

    fn evict_over_budget(&mut self) {
        while self.total_bytes > MAX_CACHE_BYTES {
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
        #[cfg(windows)]
        if !crate::workspace::is_local_path(Path::new(&decoded_target)) {
            return None;
        }
        if let Some(cached) = self.resolved_cache.get(&decoded_target)
            && cached.as_ref().is_none_or(|p| p.exists())
        {
            return cached.clone();
        }

        let found = find_image_path_with_extra(&decoded_target, current_file, workspace_dir, Some(&self.extra_folder));
        if found.is_none() && workspace_dir.is_some() {
            self.pending.push(decoded_target.clone());
        }
        self.resolved_cache.insert(decoded_target, found.clone());
        found
    }

    /// 同一批未解析图片只在后台遍历一次目录，切换文稿时丢弃旧路径。
    pub fn resolve_pending(&mut self, workspace_dir: Option<&Path>, waker: &Waker) {
        if self.pending.is_empty() || self.lookup.is_some() {
            return;
        }
        let Some(root) = workspace_dir.map(Path::to_path_buf) else {
            return;
        };
        let targets = std::mem::take(&mut self.pending);
        let cancelled = Arc::new(AtomicBool::new(false));
        let (tx, results) = mpsc::channel();
        self.lookup = Some(ImageLookup { cancelled: Arc::clone(&cancelled), results });
        let waker = waker.clone();
        std::thread::spawn(move || {
            let mut missing = HashMap::new();
            for target in targets {
                if let Some(name) = Path::new(&target).file_name() {
                    missing.entry(name.to_owned()).or_insert_with(Vec::new).push(target);
                }
            }
            let mut found = HashMap::new();
            search_by_filename(&root, 0, 4, &mut |name, entry| {
                if cancelled.load(Ordering::Relaxed) {
                    return true;
                }
                if let std::collections::hash_map::Entry::Occupied(group) = missing.entry(name) && entry.path().is_file() {
                    for target in group.remove() {
                        found.insert(target, entry.path());
                    }
                }
                missing.is_empty()
            });
            if tx.send(found).is_ok() {
                waker.wake();
            }
        });
    }
}

fn decode_and_resample(
    path: &Path,
    phys_w: u32,
    phys_h: u32,
) -> (Option<(u32, u32)>, Option<RenderedImage>) {
    let Ok(reader) = ImageReader::open(path).and_then(|r| r.with_guessed_format()) else {
        return (None, None);
    };
    let Ok(mut decoder) = reader.into_decoder() else {
        return (None, None);
    };
    let orient = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let Ok(mut src) = DynamicImage::from_decoder(decoder) else {
        return (None, None);
    };
    if orient != Orientation::NoTransforms {
        src.apply_orientation(orient);
    }
    let nat = (src.width(), src.height());
    let rgba_img = if src.width() == phys_w && src.height() == phys_h {
        src.into_rgba8()
    } else if u64::from(src.width()) * u64::from(phys_h) > DECODE_BUDGET / 16 {
        // 极宽图像使用不需要大块浮点中间缓冲的缩略算法。
        src.thumbnail_exact(phys_w, phys_h).into_rgba8()
    } else {
        // CatmullRom bicubic: crisp text on Retina 2x displays and ~2.5x faster than Lanczos3.
        src.resize_exact(phys_w, phys_h, FilterType::CatmullRom)
            .into_rgba8()
    };
    (
        Some(nat),
        Some(RenderedImage {
            phys_w,
            phys_h,
            rgba: Arc::new(rgba_img.into_raw()),
        }),
    )
}

/// Saves a pasted PNG screenshot into `<base_dir>/<image_folder>/vellir-<ts>.png` and returns the
/// Markdown link path to insert into the document.
pub fn save_pasted_png(
    png_bytes: &[u8],
    current_file: Option<&Path>,
    workspace_dir: Option<&Path>,
    image_folder: &str,
) -> Result<(PathBuf, String), String> {
    save_pasted_image_bytes(png_bytes, "png", current_file, workspace_dir, image_folder)
}

/// Saves image bytes into `<base_dir>/<image_folder>/vellir-<ts>.<ext>` using collision-safe creation
/// so rapid consecutive pastes/drops never overwrite earlier images.
pub fn save_pasted_image_bytes(
    bytes: &[u8],
    ext: &str,
    current_file: Option<&Path>,
    workspace_dir: Option<&Path>,
    image_folder: &str,
) -> Result<(PathBuf, String), String> {
    let base_dir = current_file
        .and_then(|p| p.parent())
        .map(Path::to_path_buf)
        .or_else(|| workspace_dir.map(Path::to_path_buf))
        .unwrap_or_else(|| {
            std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
                .map(|h| PathBuf::from(h).join("Pictures").join("Vellir"))
                .unwrap_or_else(std::env::temp_dir)
        });

    let folder = crate::config::sanitize_image_folder(image_folder);
    let target_dir = if folder == "." {
        base_dir.clone()
    } else {
        base_dir.join(&folder)
    };
    std::fs::create_dir_all(&target_dir)
        .map_err(|e| format!("Failed to create image dir: {e}"))?;

    let clean_ext: String = ext
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_lowercase())
        .collect();
    let ext = if clean_ext.is_empty() { "png" } else { clean_ext.as_str() };

    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let mut created = None;
    for suffix in 0u32..1000 {
        let file_name = if suffix == 0 {
            format!("vellir-{millis}.{ext}")
        } else {
            format!("vellir-{millis}-{suffix}.{ext}")
        };
        let full_path = target_dir.join(&file_name);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&full_path)
        {
            Ok(mut f) => {
                if let Err(err) = f.write_all(bytes) {
                    drop(f);
                    let _ = std::fs::remove_file(&full_path);
                    return Err(format!("Failed to save image: {err}"));
                }
                created = Some((file_name, full_path));
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("Failed to save image: {e}")),
        }
    }
    let Some((file_name, full_path)) = created else {
        return Err("Failed to allocate unique image filename".to_owned());
    };

    let link_target = if current_file.is_some() || workspace_dir.is_some() {
        if folder == "." {
            file_name
        } else {
            format!("{folder}/{file_name}")
        }
    } else {
        #[cfg(windows)]
        {
            windows_image_link(&full_path)
        }
        #[cfg(not(windows))]
        {
            full_path.to_string_lossy().into_owned()
        }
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
    #[cfg(windows)]
    if !crate::workspace::is_local_path(Path::new(&decoded)) {
        return None;
    }
    if let Some(path) = find_image_path_with_extra(&decoded, current_file, workspace_dir, None) {
        return Some(path);
    }
    let name = Path::new(&decoded).file_name()?;
    let mut found = None;
    search_by_filename(workspace_dir?, 0, 4, &mut |filename, entry| {
        if filename == name && entry.path().is_file() {
            found = Some(entry.path());
        }
        found.is_some()
    });
    found
}

/// 依次查找文稿目录、工作区内置图片目录和自定义目录。
fn find_image_path_with_extra(
    target: &str,
    current_file: Option<&Path>,
    workspace_dir: Option<&Path>,
    extra_folder: Option<&str>,
) -> Option<PathBuf> {
    let direct = PathBuf::from(target);
    if direct.is_absolute() && direct.is_file() {
        return Some(direct);
    }

    let doc_dir = current_file.and_then(|p| p.parent());
    let attachment_dirs = ["", "assets", "attachments", "images", "media", "Pasted"];
    let custom_dir = extra_folder.filter(|d| !d.is_empty() && *d != "." && !attachment_dirs.contains(d));

    if let Some(dir) = doc_dir {
        for sub in attachment_dirs.into_iter().chain(custom_dir) {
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

    if let Some(ws) = workspace_dir && Some(ws) != doc_dir {
        for sub in attachment_dirs.into_iter().chain(custom_dir) {
            let cand = if sub.is_empty() {
                ws.join(target)
            } else {
                ws.join(sub).join(target)
            };
            if cand.is_file() {
                return Some(cand);
            }
        }
    }

    None
}

// 先查当前目录再查子目录，找齐目标后提前退出，不追踪目录符号链接。
fn search_by_filename(
    dir: &Path,
    depth: usize,
    max_depth: usize,
    visit: &mut dyn FnMut(std::ffi::OsString, &std::fs::DirEntry) -> bool,
) -> bool {
    let Ok(read_dir) = std::fs::read_dir(dir) else {
        return false;
    };
    let mut subdirs = Vec::new();
    for entry in read_dir.flatten() {
        let name = entry.file_name();
        if name.as_encoded_bytes().starts_with(b".") || name == "target" || name == "node_modules" {
            continue;
        }
        #[cfg(windows)]
        if entry.file_type().is_ok_and(|kind| kind.is_symlink()) {
            continue;
        }
        if visit(name, &entry) {
            return true;
        }
        if depth < max_depth && entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            subdirs.push(entry.path());
        }
    }
    subdirs.iter().any(|sub| search_by_filename(sub, depth + 1, max_depth, visit))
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

/// 未保存文稿使用绝对路径，转义 Markdown 链接中的空白、括号及片段分隔符。
#[cfg(windows)]
fn windows_image_link(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/").replace('%', "%25").replace(' ', "%20").replace('#', "%23").replace('(', "%28").replace(')', "%29")
}

#[cfg(test)]
mod tests {
    use super::*;

    // 同名图片在不同工作区不得互串，缺图不应每次排版都遍历目录。
    #[test]
    fn lookup_batches_misses_and_rejects_stale_paths() {
        let dir = std::env::temp_dir().join(format!("vellir-lookup-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let old = dir.join("old");
        let new = dir.join("new");
        for root in [&old, &new] {
            std::fs::create_dir_all(root.join("nested")).unwrap();
            std::fs::write(root.join("nested/a b.png"), "").unwrap();
        }
        let mut store = ImageStore::default();
        let (tx, rx) = mpsc::channel();
        let waker = Waker::new(move || tx.send(()).unwrap());
        assert_eq!(store.resolve_path("a%20b.png", None, Some(&old)), None);
        store.resolve_pending(Some(&old), &waker);
        rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        assert!(store.clear_resolution_cache());
        assert!(!store.poll_ready().dims_changed);
        for _ in 0..2 {
            for target in ["a%20b.png", "sub/a b.png", "missing.png"] {
                assert_eq!(store.resolve_path(target, None, Some(&new)), None);
            }
        }
        assert_eq!(store.pending.len(), 3);
        store.resolve_pending(Some(&new), &waker);
        rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        assert!(store.poll_ready().dims_changed);
        for target in ["a%20b.png", "sub/a b.png"] {
            assert_eq!(store.resolve_path(target, None, Some(&new)), Some(new.join("nested/a b.png")));
            assert_eq!(resolve_image_path(target, None, Some(&new)), Some(new.join("nested/a b.png")));
        }
        std::fs::write(new.join("missing.png"), "").unwrap();
        assert_eq!(store.resolve_path("missing.png", None, Some(&new)), None);
        assert!(store.pending.is_empty());
        store.clear_resolution_cache();
        assert_eq!(store.resolve_path("missing.png", None, Some(&new)), Some(new.join("missing.png")));
        std::fs::remove_dir_all(dir).unwrap();
    }

    // 验证超大输出不会进入队列，大图释放预算后可继续加载并命中成品缓存。
    #[test]
    fn decode_limits_concurrency_and_reuses_bitmap() {
        let dir = std::env::temp_dir().join(format!("vellir-images-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("sample.png");
        image::RgbaImage::new(8, 6).save(&path).unwrap();
        let mut store = ImageStore::default();
        let (tx, rx) = mpsc::channel();
        let waker = Waker::new(move || tx.send(()).unwrap());
        assert_eq!(store.resolve_and_natural_size("sample.png", None, Some(&dir)), Some((path.clone(), 8, 6)));
        store.request_for_path(&path, u32::MAX, u32::MAX, &waker);
        assert!(store.in_flight.is_empty());
        let large = CacheKey { path: path.clone(), phys_w: 4096, phys_h: 4096 };
        store.in_flight.insert(large.clone(), DECODE_BUDGET);
        store.request_for_path(&path, 4, 3, &waker);
        assert_eq!(store.in_flight.len(), 1);
        store.in_flight.remove(&large);
        store.request_for_path(&path, 4, 3, &waker);
        rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        assert!(store.poll_ready().arrived);
        assert_eq!(store.get_cached(&path, 4, 3).unwrap().rgba.len(), 48);
        assert_eq!(store.total_bytes, 48);
        store.request_for_path(&path, 4, 3, &waker);
        assert!(store.in_flight.is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn save_pasted_image_respects_custom_and_same_dir_folder() {
        let dir = std::env::temp_dir().join(format!("vellir-img-folder-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let note = dir.join("note.md");
        std::fs::write(&note, "# Note\n").unwrap();

        let (saved_custom, link_custom) =
            save_pasted_image_bytes(b"pngdata", "png", Some(&note), Some(&dir), "custom_pics/sub")
                .unwrap();
        assert!(saved_custom.is_file());
        assert!(link_custom.starts_with("custom_pics/sub/vellir-"));

        // Custom folder is also discoverable by bare filename when configured on ImageStore.
        let mut store = ImageStore { extra_folder: "custom_pics/sub".to_owned(), ..ImageStore::default() };
        let bare_name = saved_custom.file_name().unwrap().to_str().unwrap();
        assert_eq!(
            store.resolve_path(bare_name, Some(&note), Some(&dir)),
            Some(saved_custom)
        );

        let (saved_same, link_same) =
            save_pasted_image_bytes(b"pngdata", "png", Some(&note), Some(&dir), ".").unwrap();
        assert_eq!(saved_same.parent(), Some(dir.as_path()));
        assert!(!link_same.contains('/'));

        std::fs::remove_dir_all(dir).unwrap();
    }

    /// 本地图片路径可在预览和导出中还原，网络路径不进入查找队列。
    #[cfg(windows)]
    #[test]
    fn windows_image_paths_are_local_and_markdown_safe() {
        let path = Path::new(r"C:\测试 路径\100% (#1)\图片.png");
        let link = windows_image_link(path);
        assert_eq!(link, "C:/测试%20路径/100%25%20%28%231%29/图片.png");
        assert_eq!(Path::new(&percent_decode(&link)), path);
        let mut store = ImageStore::default();
        for url in ["//host/share/pic.png", "%5C%5Chost%5Cshare%5Cpic.png", "file.png:stream", "NUL.png"] {
            assert_eq!(store.resolve_path(url, None, Some(Path::new("."))), None);
            assert_eq!(resolve_image_path(url, None, Some(Path::new("."))), None);
        }
        assert!(store.pending.is_empty());
    }
}
