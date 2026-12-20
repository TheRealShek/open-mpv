//! Async image loading through glycin's sandboxed loaders (FR-2,
//! NFR-3.2) and a small bounded cache so neighbor navigation is
//! instant without memory growing with folder size (NFR-1.2, NFR-2.1).
//! The scheduler owns first-frame concurrency, demand and cancellation; the
//! window supplies destination tokens and presents completed results.

mod scheduler;
pub(crate) use scheduler::{Interest, Scheduler};

use std::cell::RefCell;
use std::collections::VecDeque;
use std::fmt;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk4::{gdk, gio};

/// Longest edge we ask glycin to re-render an SVG at while zooming;
/// bounds memory for pathological zoom levels.
pub(crate) const SVG_RENDER_MAX: u32 = 4096;

pub(crate) enum Decoded {
    Static {
        texture: gdk::Texture,
        bytes: usize,
    },
    /// Keeps the glycin image (and its loader process) alive so frames
    /// can be pulled for playback.
    Animated {
        image: glycin::Image,
        first: gdk::Texture,
        bytes: usize,
    },
    /// Keeps the glycin image alive to re-render sharply at new zoom
    /// levels; `nominal` is the document's own size in px.
    Svg {
        image: glycin::Image,
        first: gdk::Texture,
        bytes: usize,
        nominal: (f64, f64),
    },
}

#[derive(Debug)]
pub(crate) enum DecodeError {
    Load(Box<glycin::ErrorCtx>),
    FirstFrame(Box<glycin::ErrorCtx>),
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DecodeError::Load(source) => write!(f, "image loader failed: {source}"),
            DecodeError::FirstFrame(source) => write!(f, "could not decode first frame: {source}"),
        }
    }
}

impl std::error::Error for DecodeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            DecodeError::Load(source) | DecodeError::FirstFrame(source) => Some(source.as_ref()),
        }
    }
}

impl Decoded {
    pub(crate) fn first_texture(&self) -> gdk::Texture {
        match self {
            Decoded::Static { texture, .. } => texture.clone(),
            Decoded::Animated { first, .. } => first.clone(),
            Decoded::Svg { first, .. } => first.clone(),
        }
    }
}

/// Check the latest demand after loading metadata. A promoted neighbor must
/// always get its full frame, regardless of the speculative byte budget.
pub(crate) async fn decode(
    path: &Path,
    cancellable: &gio::Cancellable,
    svg_size: impl FnOnce((f64, f64)) -> (u32, u32),
    neighbor_budget: impl FnOnce() -> Option<usize>,
) -> Result<Option<(Rc<Decoded>, String)>, DecodeError> {
    #[cfg(test)]
    if let Some(gate) = slow_test_gate(path) {
        use gio::prelude::CancellableExtManual;
        gate.future().await;
    }
    let started = std::time::Instant::now();
    let file = gio::File::for_path(path);
    let mut loader = glycin::Loader::new(file);
    loader.cancellable(cancellable.clone());
    let image = loader
        .load()
        .await
        .map_err(|source| DecodeError::Load(Box::new(source)))?;
    let mime = image.mime_type().to_string();
    let is_svg = matches!(mime.as_str(), "image/svg+xml" | "image/svg+xml-compressed");
    let details = image.details();
    let dimensions = (details.width(), details.height());
    let nominal = is_svg
        .then_some(dimensions)
        .filter(|&(width, height)| width > 0 && height > 0);
    let target = nominal.map(|(width, height)| svg_size((f64::from(width), f64::from(height))));

    if let Some(budget) = neighbor_budget() {
        // Estimate ordinary RGB or SVG RGBA. Grayscale may need less, and
        // high precision or padding more. Only the actual buffer is charged.
        let (width, height) = target.unwrap_or(dimensions);
        let pixels = u64::from(width) * u64::from(height);
        let estimate = pixels.saturating_mul(if is_svg { 4 } else { 3 });
        if budget == 0 || estimate > budget as u64 {
            crate::applog!(
                "prefetch: skipping {} ({width}x{height}, {budget} bytes available)",
                path.display()
            );
            return Ok(None);
        }
    }

    let frame = if let Some((width, height)) = target.filter(|_| target != nominal) {
        match image
            .specific_frame(glycin::FrameRequest::new().scale(width, height))
            .await
        {
            Ok(frame) => Ok(frame),
            Err(error) if !gio::prelude::CancellableExt::is_cancelled(cancellable) => {
                eprintln!("kina: SVG scaling failed, trying nominal size: {error}");
                image.next_frame().await
            }
            Err(error) => Err(error),
        }
    } else {
        image.next_frame().await
    }
    .map_err(|source| DecodeError::FirstFrame(Box::new(source)))?;
    crate::applog!(
        "decode: {} {}x{} {} in {:.1} ms",
        path.display(),
        frame.width(),
        frame.height(),
        mime,
        started.elapsed().as_secs_f64() * 1000.0
    );
    let bytes = frame.buf_slice().len();
    let decoded = if is_svg {
        let (width, height) = nominal.unwrap_or((frame.width(), frame.height()));
        Decoded::Svg {
            bytes,
            nominal: (f64::from(width), f64::from(height)),
            first: frame.texture(),
            image,
        }
    } else if frame.delay().is_some() {
        Decoded::Animated {
            bytes,
            first: frame.texture(),
            image,
        }
    } else {
        Decoded::Static {
            bytes,
            texture: frame.texture(),
        }
    };
    Ok(Some((Rc::new(decoded), mime)))
}

/// Exact backing-buffer length supplied to GDK, including high-precision
/// pixels and row padding. This excludes decoder processes and GPU copies.
fn frame_bytes(decoded: &Decoded) -> usize {
    match decoded {
        Decoded::Static { bytes, .. }
        | Decoded::Animated { bytes, .. }
        | Decoded::Svg { bytes, .. } => *bytes,
    }
}

/// Tiny LRU keyed by path: current image plus pre-decoded neighbors.
/// Bounded twice — by entry count and by retained first-frame buffer bytes
/// (NFR-2.1) — so a folder of 100 MP photos cannot triple its RAM the
/// way it would with a count-only cap. Pin changes and insertions enforce both
/// limits without evicting the foreground entry. Speculative entries, including
/// the newest, must fit the extra-memory budget; zero retains no neighbors.
pub(crate) struct Cache {
    cap: usize,
    budget_bytes: usize,
    entries: RefCell<VecDeque<Entry>>,
    /// The image currently on screen. It is resident regardless of the
    /// cache (the window holds its own Rc), so evicting it frees
    /// nothing — it is never evicted and does not count against the
    /// budget, which therefore bounds only the *extra* memory spent on
    /// preloaded neighbors.
    pinned: RefCell<Option<PathBuf>>,
    preferred: RefCell<Option<PathBuf>>,
}

struct Entry {
    path: PathBuf,
    decoded: Rc<Decoded>,
    mime: String,
    bytes: usize,
}

impl Cache {
    /// Reserve at least one entry for the foreground image.
    pub(crate) fn new(cap: usize, budget_bytes: usize) -> Cache {
        Cache {
            cap: cap.max(1),
            budget_bytes,
            entries: RefCell::new(VecDeque::new()),
            pinned: RefCell::new(None),
            preferred: RefCell::new(None),
        }
    }

    /// Mark `path` as the image on screen (see `pinned`).
    pub(crate) fn pin(&self, path: &Path) {
        *self.pinned.borrow_mut() = Some(path.to_path_buf());
        self.evict(&mut self.entries.borrow_mut());
    }

    pub(crate) fn get(&self, path: &Path) -> Option<(Rc<Decoded>, String)> {
        let mut entries = self.entries.borrow_mut();
        let index = entries.iter().position(|entry| entry.path == path)?;
        let entry = entries.remove(index)?;
        let result = (entry.decoded.clone(), entry.mime.clone());
        entries.push_front(entry);
        Some(result)
    }

    pub(crate) fn contains(&self, path: &Path) -> bool {
        self.entries.borrow().iter().any(|entry| entry.path == path)
    }

    /// Reserve the nearest prediction before spending space on a farther one.
    pub(crate) fn prefer(&self, path: Option<&Path>) {
        self.preferred.replace(path.map(Path::to_owned));
    }

    pub(crate) fn neighbor_budget(&self, path: &Path) -> usize {
        let preferred = self.preferred.borrow();
        let Some(near) = preferred.as_deref().filter(|near| *near != path) else {
            return self.budget_bytes;
        };
        let reserved = self
            .entries
            .borrow()
            .iter()
            .find(|entry| entry.path == near)
            .map_or(0, |entry| entry.bytes);
        self.budget_bytes.saturating_sub(reserved)
    }

    /// Insert a foreground result only after the caller validates its generation.
    pub(crate) fn put_foreground(&self, path: PathBuf, decoded: Rc<Decoded>, mime: String) {
        self.pin(&path);
        self.put_neighbor(path, decoded, mime);
    }

    /// Speculative results receive no exemption from the neighbor budget.
    pub(crate) fn put_neighbor(&self, path: PathBuf, decoded: Rc<Decoded>, mime: String) {
        let bytes = frame_bytes(&decoded);
        if self.pinned.borrow().as_deref() != Some(&path)
            && (self.budget_bytes == 0 || bytes > self.neighbor_budget(&path))
        {
            return;
        }

        let mut entries = self.entries.borrow_mut();
        if let Some(index) = entries.iter().position(|entry| entry.path == path) {
            entries.remove(index);
        }
        entries.push_front(Entry {
            path,
            decoded,
            mime,
            bytes,
        });
        self.evict(&mut entries);
    }

    fn evict(&self, entries: &mut VecDeque<Entry>) {
        let pinned = self.pinned.borrow();
        let is_pinned = |entry: &Entry| Some(entry.path.as_path()) == pinned.as_deref();
        // An oversized foreground loses its exemption on navigation. Drop
        // it before considering any of the smaller, older neighbors.
        entries.retain(|entry| is_pinned(entry) || entry.bytes <= self.budget_bytes);
        loop {
            // Recompute after each eviction: subtracting from a saturated total
            // could undercount the remaining entries. Overflow is over-budget.
            let mut has_neighbors = false;
            let mut total = Some(0usize);
            for entry in entries.iter().filter(|entry| !is_pinned(entry)) {
                has_neighbors = true;
                total = total.and_then(|sum| sum.checked_add(entry.bytes));
            }
            if entries.len() <= self.cap
                && total.is_some_and(|sum| sum <= self.budget_bytes)
                && (self.budget_bytes != 0 || !has_neighbors)
            {
                break;
            }
            let preferred = self.preferred.borrow();
            let Some(index) = entries
                .iter()
                .rposition(|entry| !is_pinned(entry) && Some(&entry.path) != preferred.as_ref())
                .or_else(|| entries.iter().rposition(|entry| !is_pinned(entry)))
            else {
                break;
            };
            let Some(evicted) = entries.remove(index) else {
                break;
            };
            crate::applog!(
                "cache: evicted {} ({:.1} MB, budget {:.0} MB)",
                evicted.path.display(),
                evicted.bytes as f64 / (1024.0 * 1024.0),
                self.budget_bytes as f64 / (1024.0 * 1024.0)
            );
        }
    }

    /// Keep only direct children of the selected folder. `None` releases all
    /// cached storage when the Viewer has no displayed media. Callers must
    /// cancel obsolete decode demand before pruning its completed results.
    pub(crate) fn retain_folder(&self, directory: Option<&Path>) {
        let belongs = |path: &Path| directory.is_some() && path.parent() == directory;
        self.entries
            .borrow_mut()
            .retain(|entry| belongs(&entry.path));
        let mut pinned = self.pinned.borrow_mut();
        if pinned.as_deref().is_some_and(|path| !belongs(path)) {
            *pinned = None;
        }
    }

    /// Drop a path after an application-owned or externally observed file change.
    pub(crate) fn invalidate(&self, path: &Path) {
        let mut entries = self.entries.borrow_mut();
        if let Some(index) = entries.iter().position(|entry| entry.path == path) {
            entries.remove(index);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A solid-color texture of the given size; MemoryTexture needs no
    /// display connection, so these tests run headless.
    fn decoded(w: i32, h: i32) -> Rc<Decoded> {
        let bytes = gtk4::glib::Bytes::from_owned(vec![0u8; (w * h * 4) as usize]);
        let tex =
            gdk::MemoryTexture::new(w, h, gdk::MemoryFormat::R8g8b8a8, &bytes, (w * 4) as usize);
        Rc::new(Decoded::Static {
            texture: tex.into(),
            bytes: bytes.len(),
        })
    }

    fn put(cache: &Cache, name: &str, w: i32, h: i32) {
        cache.put_neighbor(PathBuf::from(name), decoded(w, h), "image/png".into());
    }

    #[test]
    fn high_precision_neighbors_use_their_full_buffer_charge() {
        for (format, pixel_bytes) in [
            (gdk::MemoryFormat::R16g16b16a16, 8),
            (gdk::MemoryFormat::R32g32b32a32Float, 16),
        ] {
            let width = 100;
            let height = 100;
            let stride = width * pixel_bytes + 64;
            let bytes = gtk4::glib::Bytes::from_owned(vec![0u8; stride * height]);
            let texture =
                gdk::MemoryTexture::new(width as i32, height as i32, format, &bytes, stride);
            let decoded = Rc::new(Decoded::Static {
                texture: texture.into(),
                bytes: bytes.len(),
            });
            let cache = Cache::new(3, stride * height);
            cache.put_foreground("shown".into(), decoded.clone(), "image/tiff".into());
            cache.put_neighbor("a".into(), decoded.clone(), "image/tiff".into());
            cache.put_neighbor("b".into(), decoded.clone(), "image/tiff".into());
            assert!(
                !cache.contains(Path::new("a")),
                "high-precision neighbor must be evicted: {format:?}"
            );
            assert!(cache.contains(Path::new("b")));
            cache.pin(Path::new("b"));
            cache.put_neighbor("c".into(), decoded.clone(), "image/tiff".into());
            assert!(!cache.contains(Path::new("shown")));
            cache.retain_folder(None);
            assert!(cache.entries.borrow().is_empty());
            assert_eq!(Rc::strong_count(&decoded), 1);
        }
    }

    #[test]
    fn folder_retention_releases_foreground_and_excludes_subdirectories() {
        let cache = Cache::new(4, usize::MAX);
        cache.put_foreground("old/a".into(), decoded(2, 2), "image/png".into());
        put(&cache, "new/b", 2, 2);
        put(&cache, "new/sub/c", 2, 2);
        let kept = cache.get(Path::new("new/b")).unwrap().0;
        cache.retain_folder(Some(Path::new("new")));
        assert!(!cache.contains(Path::new("old/a")));
        assert!(!cache.contains(Path::new("new/sub/c")));
        assert!(cache.pinned.borrow().is_none());
        assert!(Rc::ptr_eq(&kept, &cache.get(Path::new("new/b")).unwrap().0));
        cache.pin(Path::new("new/b"));
        cache.retain_folder(Some(Path::new("new")));
        assert_eq!(cache.pinned.borrow().as_deref(), Some(Path::new("new/b")));
        cache.retain_folder(None);
        assert!(cache.entries.borrow().is_empty());
        assert!(cache.pinned.borrow().is_none());
    }

    #[test]
    fn evicts_oldest_over_byte_budget() {
        // Budget fits two 100x100 RGBA frames (40 000 B each), not three.
        let cache = Cache::new(3, 90_000);
        put(&cache, "a", 100, 100);
        put(&cache, "b", 100, 100);
        put(&cache, "c", 100, 100);
        assert!(!cache.contains(Path::new("a")), "oldest should be evicted");
        assert!(cache.contains(Path::new("b")));
        assert!(cache.contains(Path::new("c")));
    }

    #[test]
    fn foreground_survives_even_over_budget() {
        let cache = Cache::new(3, 10_000);
        cache.put_foreground("big".into(), decoded(200, 200), "image/png".into()); // 160 000 B, alone over budget
        assert!(cache.contains(Path::new("big")));
        cache.put_foreground("big2".into(), decoded(200, 200), "image/png".into());
        assert!(cache.contains(Path::new("big2")));
        assert!(
            !cache.contains(Path::new("big")),
            "only the newest oversized frame is kept"
        );
    }

    #[test]
    fn pinned_shown_image_is_never_evicted() {
        // Budget fits one 100x100 neighbor beyond the pinned image.
        let cache = Cache::new(3, 50_000);
        put(&cache, "shown", 100, 100);
        cache.pin(Path::new("shown"));
        put(&cache, "n1", 100, 100);
        put(&cache, "n2", 100, 100);
        assert!(cache.contains(Path::new("shown")));
        assert!(cache.contains(Path::new("n2")));
        assert!(!cache.contains(Path::new("n1")), "older neighbor evicted");
    }

    #[test]
    fn pinned_entry_survives_count_pressure() {
        let cache = Cache::new(3, usize::MAX);
        put(&cache, "shown", 10, 10);
        cache.pin(Path::new("shown"));
        for name in ["a", "b", "c"] {
            put(&cache, name, 10, 10);
        }
        assert!(cache.contains(Path::new("shown")));
        assert!(!cache.contains(Path::new("a")));
        assert_eq!(cache.entries.borrow().len(), 3);
    }

    #[test]
    fn oversized_neighbor_preserves_cached_revisits() {
        let cache = Cache::new(3, 10_000);
        put(&cache, "small", 10, 10);
        put(&cache, "neighbor", 100, 100);
        assert!(!cache.contains(Path::new("neighbor")));
        assert!(cache.contains(Path::new("small")));

        cache.put_foreground("large".into(), decoded(100, 100), "image/png".into());
        cache.pin(Path::new("next"));
        assert!(!cache.contains(Path::new("large")));
        assert!(cache.contains(Path::new("small")));
    }

    #[test]
    fn second_prediction_cannot_displace_the_next_image() {
        let cache = Cache::new(4, 1000);
        put(&cache, "next", 10, 10);
        put(&cache, "old", 10, 10);
        cache.prefer(Some(Path::new("next")));

        assert_eq!(cache.neighbor_budget(Path::new("far")), 600);
        put(&cache, "far", 20, 10);
        assert!(!cache.contains(Path::new("far")));
        assert!(cache.contains(Path::new("old")));
        put(&cache, "far", 15, 10);
        assert!(cache.contains(Path::new("next")));
        assert!(cache.contains(Path::new("far")));
        assert!(!cache.contains(Path::new("old")));
    }

    #[test]
    fn zero_budget_retains_no_neighbors() {
        let cache = Cache::new(3, 0);
        cache.pin(Path::new("shown"));
        put(&cache, "shown", 100, 100);
        put(&cache, "neighbor", 10, 10);
        assert!(cache.contains(Path::new("shown")));
        assert!(!cache.contains(Path::new("neighbor")));
    }

    #[test]
    fn changing_pin_rechecks_neighbor_budget() {
        let cache = Cache::new(3, 0);
        cache.put_foreground("old".into(), decoded(100, 100), "image/png".into());
        cache.pin(Path::new("new"));
        assert!(!cache.contains(Path::new("old")));
    }

    #[test]
    fn overflowing_charges_do_not_underestimate_remaining_bytes() {
        let cache = Cache::new(3, usize::MAX);
        for name in ["a", "b"] {
            put(&cache, name, 10, 10);
            cache.entries.borrow_mut().front_mut().unwrap().bytes = usize::MAX;
        }
        put(&cache, "c", 10, 10);
        assert!(!cache.contains(Path::new("a")));
        assert!(!cache.contains(Path::new("b")));
        assert!(cache.contains(Path::new("c")));
    }

    #[test]
    fn foreground_survives_zero_count_and_byte_budgets() {
        let cache = Cache::new(0, 0);
        cache.put_foreground("shown".into(), decoded(100, 100), "image/png".into());
        put(&cache, "neighbor", 10, 10);
        assert!(cache.contains(Path::new("shown")));
        assert_eq!(cache.entries.borrow().len(), 1);
    }

    #[test]
    fn count_cap_still_applies_under_budget() {
        let cache = Cache::new(3, usize::MAX);
        for name in ["a", "b", "c", "d"] {
            put(&cache, name, 10, 10);
        }
        assert!(!cache.contains(Path::new("a")));
        assert!(cache.contains(Path::new("d")));
    }
}

#[cfg(test)]
thread_local! {
    pub(crate) static SLOW_TEST: RefCell<Option<(Vec<PathBuf>, gio::Cancellable)>> = const { RefCell::new(None) };
}

// The desktop regression holds real window requests at the decoder boundary,
// including cancelled ones, until it explicitly releases them.
#[cfg(test)]
fn slow_test_gate(path: &Path) -> Option<gio::Cancellable> {
    SLOW_TEST.with(|state| {
        let mut state = state.borrow_mut();
        let (paths, gate) = state.as_mut()?;
        paths.push(path.to_path_buf());
        Some(gate.clone())
    })
}
