use std::collections::HashSet;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Instant;

use async_channel::{Receiver, Sender};
use gtk4::gio;
use gtk4::prelude::*;

use crate::visual_search::prepare::{decode_with_glycin, heif_format};

use crate::metadata::orientation::{
    apply_exif_orientation, apply_exif_orientation_value, extract_exif_data,
};

/// Maximum combined uncompressed pixel bytes allowed in-flight across
/// non-streaming full-image thumbnail decodes (prevents multi-GB spikes while
/// allowing 3–4 concurrent 8K visible thumbnails).
const MAX_DECODE_BUDGET_BYTES: u64 = 512 << 20;

struct DecodeBudget {
    used: Mutex<u64>,
    cv: Condvar,
}

struct BudgetGuard {
    bytes: u64,
}

impl Drop for BudgetGuard {
    fn drop(&mut self) {
        if self.bytes > 0 {
            let b = decode_budget();
            let mut used = b.used.lock().unwrap_or_else(|e| e.into_inner());
            *used = used.saturating_sub(self.bytes);
            b.cv.notify_all();
        }
    }
}

fn decode_budget() -> &'static DecodeBudget {
    static BUDGET: OnceLock<DecodeBudget> = OnceLock::new();
    BUDGET.get_or_init(|| DecodeBudget {
        used: Mutex::new(0),
        cv: Condvar::new(),
    })
}

fn acquire_decode_budget(requested: u64) -> BudgetGuard {
    let bytes = requested.min(MAX_DECODE_BUDGET_BYTES);
    if bytes == 0 {
        return BudgetGuard { bytes: 0 };
    }
    let b = decode_budget();
    let mut used = b.used.lock().unwrap_or_else(|e| e.into_inner());
    while *used > 0 && (*used).saturating_add(bytes) > MAX_DECODE_BUDGET_BYTES {
        used = b.cv.wait(used).unwrap_or_else(|e| e.into_inner());
    }
    *used = used.saturating_add(bytes);
    BudgetGuard { bytes }
}

struct CacheWriteJob {
    cache_path: PathBuf,
    rgba: Vec<u8>,
    width: u32,
    height: u32,
}

fn cache_writer_tx() -> &'static Sender<CacheWriteJob> {
    static TX: OnceLock<Sender<CacheWriteJob>> = OnceLock::new();
    TX.get_or_init(|| {
        let (tx, rx) = async_channel::bounded::<CacheWriteJob>(512);
        let _ = std::thread::Builder::new()
            .name("thumb-cache-writer".into())
            .spawn(move || {
                let mut created_dir: Option<PathBuf> = None;
                while let Ok(CacheWriteJob {
                    cache_path,
                    rgba,
                    width,
                    height,
                }) = rx.recv_blocking()
                {
                    if let Some(parent) = cache_path.parent() {
                        if created_dir.as_deref() != Some(parent) {
                            let _ = std::fs::create_dir_all(parent);
                            created_dir = Some(parent.to_path_buf());
                        }
                    }
                    if let Ok(file) = std::fs::File::create(&cache_path) {
                        let writer = std::io::BufWriter::new(file);
                        use image::ImageEncoder;
                        let encoder = image::codecs::png::PngEncoder::new_with_quality(
                            writer,
                            image::codecs::png::CompressionType::Fast,
                            image::codecs::png::FilterType::Sub,
                        );
                        let _ = encoder.write_image(
                            &rgba,
                            width,
                            height,
                            image::ExtendedColorType::Rgba8,
                        );
                    }
                }
            });
        tx
    })
}

fn enqueue_thumbnail_cache_write(cache_path: PathBuf, rgba: Vec<u8>, width: u32, height: u32) {
    let _ = cache_writer_tx().try_send(CacheWriteJob {
        cache_path,
        rgba,
        width,
        height,
    });
}

/// Sent back when a sharpness score is computed for an image.
pub struct SharpnessResult {
    pub path: PathBuf,
    /// Raw Laplacian variance; pass through `blur::normalize_sharpness` for display.
    pub score: f64,
}

/// Message sent from the UI to the worker pool.
///
/// `gen` is the folder-switch generation at the time the request was queued.
/// Workers compare it against the shared atomic before starting expensive
/// decode work — stale requests (different generation) are skipped immediately.
pub enum WorkerRequest {
    Thumbnail {
        path: PathBuf,
        gen: u64,
    },
    Preload {
        path: PathBuf,
        gen: u64,
        preload_gen: u64,
    },
    Shutdown,
}

/// Message sent back from a worker thread to the GTK main thread.
///
/// `gen` is the generation the request was queued under. The receiver drops a
/// response whose `gen` is no longer current.
pub enum ThumbnailWorkerResponse {
    Success { result: ThumbnailResult, gen: u64 },
    Failed { path: PathBuf, gen: u64 },
}

impl ThumbnailWorkerResponse {
    pub fn gen(&self) -> u64 {
        match self {
            Self::Success { gen, .. } | Self::Failed { gen, .. } => *gen,
        }
    }
}

pub struct ThumbnailResult {
    pub path: PathBuf,
    /// Raw RGBA bytes at thumbnail resolution.
    pub rgba_bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub source: &'static str,
    pub worker_ms: u128,
}

/// A viewport-fed, serial thumbnail lane for transient review views. Its
/// generation cancels retired sessions; the existing filmstrip pools stay intact.
pub(crate) fn visible_requests<J: Send + 'static, R: Send + 'static>(
    decode: impl Fn(J) -> R + Send + 'static,
    current: Arc<AtomicU64>,
    generation: u64,
) -> (Sender<J>, Receiver<R>) {
    let (requests, incoming) = async_channel::unbounded::<J>();
    let (results, outgoing) = async_channel::bounded(8);
    std::thread::spawn(move || {
        while let Ok(job) = incoming.recv_blocking() {
            if current.load(Ordering::Relaxed) != generation {
                return;
            }
            let image = decode(job);
            if current.load(Ordering::Relaxed) != generation
                || results.send_blocking(image).is_err()
            {
                return;
            }
        }
    });
    (requests, outgoing)
}

/// Manages two pools of background threads: a high-priority visible pool and a
/// low-priority preload pool. Both share the same result receivers.
///
/// The caller owns the `result_rx` receiver and polls it via
/// `glib::MainContext::spawn_local`.
pub struct ThumbnailWorker {
    visible_tx: Sender<WorkerRequest>,
    preload_tx: Sender<WorkerRequest>,
    /// Monotonically increasing folder-switch counter shared with all workers.
    /// Bump this (via `bump_generation`) when the folder changes; workers skip
    /// any pending requests whose `gen` no longer matches.
    generation: Arc<AtomicU64>,
    /// Viewport-jump counter for preload requests; bumped on large scroll jumps
    /// so stale preload entries drain immediately without touching visible work.
    preload_generation: Arc<AtomicU64>,
    /// Paths currently queued or running in the preload pool.
    pending_paths: Arc<Mutex<HashSet<PathBuf>>>,
    /// Paths currently queued or running in the visible pool (separate from
    /// preload so visible rows can ALWAYS jump ahead of queued preloads).
    visible_pending_paths: Arc<Mutex<HashSet<PathBuf>>>,
    /// Number of visible-channel workers, used for clean shutdown.
    visible_worker_count: usize,
    preload_worker_count: usize,
    /// Sender side of the sharpness channel used by thumbnail workers.
    sharpness_tx: Sender<SharpnessResult>,
}

/// Target height for generated thumbnails (in pixels).
const THUMB_HEIGHT: u32 = 160;

impl ThumbnailWorker {
    /// Spawn background workers split into a visible pool (`thread_count - 1`
    /// threads) and a preload pool (1 thread).
    /// Returns the worker handle and the receivers for thumbnail and sharpness results.
    pub fn spawn(
        thread_count: usize,
        db: Option<Arc<crate::tags::TagDatabase>>,
    ) -> (
        Self,
        Receiver<ThumbnailWorkerResponse>,
        Receiver<SharpnessResult>,
    ) {
        Self::spawn_with_queue_capacity(thread_count, db, 4096)
    }

    fn spawn_with_queue_capacity(
        thread_count: usize,
        db: Option<Arc<crate::tags::TagDatabase>>,
        queue_capacity: usize,
    ) -> (
        Self,
        Receiver<ThumbnailWorkerResponse>,
        Receiver<SharpnessResult>,
    ) {
        let (visible_workers, preload_workers) = split_thumbnail_workers(thread_count);

        let (visible_tx, visible_rx) = async_channel::bounded::<WorkerRequest>(queue_capacity);
        let (preload_tx, preload_rx) = async_channel::bounded::<WorkerRequest>(queue_capacity);
        let (result_tx, result_rx) = async_channel::unbounded::<ThumbnailWorkerResponse>();
        let (sharpness_tx, sharpness_rx) = async_channel::unbounded::<SharpnessResult>();
        let generation = Arc::new(AtomicU64::new(0));
        let preload_generation = Arc::new(AtomicU64::new(0));
        let pending_paths = Arc::new(Mutex::new(HashSet::new()));
        let visible_pending_paths = Arc::new(Mutex::new(HashSet::new()));
        let scored_sharpness = Arc::new(Mutex::new(rustc_hash::FxHashSet::<PathBuf>::default()));

        // Batched sharpness persistence thread: avoids N workers contending on
        // TagDatabase's single Mutex<Connection> with per-row autocommits.
        let sharpness_db_tx = db.as_ref().map(|db_arc| {
            let (s_tx, s_rx) = async_channel::bounded::<(PathBuf, f64, u64)>(2048);
            let db_writer = db_arc.clone();
            let _ = std::thread::Builder::new()
                .name("sharpness-db-writer".into())
                .spawn(move || {
                    let mut batch = Vec::with_capacity(64);
                    while let Ok(item) = s_rx.recv_blocking() {
                        batch.push(item);
                        while batch.len() < 64 {
                            match s_rx.try_recv() {
                                Ok(next) => batch.push(next),
                                Err(_) => break,
                            }
                        }
                        db_writer.upsert_sharpness_batch(&batch);
                        batch.clear();
                    }
                });
            s_tx
        });

        // Visible workers serve in-viewport tiles; preload workers make
        // off-screen thumbnails. Each pool has its own queue and dedup set so
        // visible rows are never blocked behind a queued preload.
        for (pool, is_visible, request_rx, count) in [
            ("visible", true, &visible_rx, visible_workers),
            ("preload", false, &preload_rx, preload_workers),
        ] {
            for _ in 0..count {
                let request_rx = request_rx.clone();
                let result_tx = result_tx.clone();
                let sharpness_tx = sharpness_tx.clone();
                let sharpness_db_tx = sharpness_db_tx.clone();
                let scored_sharpness = scored_sharpness.clone();
                let db = db.clone();
                let gen_arc = generation.clone();
                let preload_gen_arc = preload_generation.clone();
                let pending_paths = pending_paths.clone();
                let visible_pending_paths = visible_pending_paths.clone();
                std::thread::spawn(move || {
                    run_worker(
                        pool,
                        is_visible,
                        request_rx,
                        result_tx,
                        sharpness_tx,
                        sharpness_db_tx,
                        scored_sharpness,
                        db,
                        gen_arc,
                        preload_gen_arc,
                        pending_paths,
                        visible_pending_paths,
                    )
                });
            }
        }

        (
            Self {
                visible_tx,
                preload_tx,
                generation,
                preload_generation,
                pending_paths,
                visible_pending_paths,
                visible_worker_count: visible_workers,
                preload_worker_count: preload_workers,
                sharpness_tx,
            },
            result_rx,
            sharpness_rx,
        )
    }

    /// Increment the generation counter (call on every folder switch).
    /// Clears the in-flight dedup sets and returns the new generation value.
    pub fn bump_generation(&self) -> u64 {
        if let Ok(mut pending) = self.pending_paths.lock() {
            pending.clear();
        }
        if let Ok(mut visible_pending) = self.visible_pending_paths.lock() {
            visible_pending.clear();
        }
        self.preload_generation.fetch_add(1, Ordering::Relaxed);
        self.generation.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// Shared in-flight visible thumbnail path set for priority promotion.
    pub fn visible_pending_set(&self) -> Arc<Mutex<HashSet<PathBuf>>> {
        self.visible_pending_paths.clone()
    }

    /// Shared preload viewport generation counter.
    pub fn preload_generation_arc(&self) -> Arc<AtomicU64> {
        self.preload_generation.clone()
    }

    /// Current generation value — embed in `WorkerRequest::Thumbnail`.
    pub fn current_generation(&self) -> u64 {
        self.generation.load(Ordering::Relaxed)
    }

    /// Sender for in-viewport (high-priority) thumbnail requests.
    /// Whether visible thumbnails are waiting, for background work that
    /// should give way to them (real detail, D48). Holds no sender, so it
    /// never keeps the pool alive.
    pub fn visible_busy_probe(&self) -> impl Fn() -> bool + Send + Sync + 'static {
        let weak = self.visible_tx.downgrade();
        move || weak.upgrade().is_some_and(|tx| !tx.is_empty())
    }

    pub fn visible_sender(&self) -> Sender<WorkerRequest> {
        self.visible_tx.clone()
    }

    /// Sender for off-screen pre-generation (low-priority) requests.
    pub fn preload_sender(&self) -> Sender<WorkerRequest> {
        self.preload_tx.clone()
    }

    /// Shared in-flight thumbnail path set for enqueue deduplication.
    pub fn pending_set(&self) -> Arc<Mutex<HashSet<PathBuf>>> {
        self.pending_paths.clone()
    }

    /// Return a clone of the generation Arc for use in the filmstrip.
    pub fn generation_arc(&self) -> Arc<AtomicU64> {
        self.generation.clone()
    }

    /// Clone of the sharpness sender so external workers can report through
    /// the same channel.
    pub fn sharpness_sender(&self) -> Sender<SharpnessResult> {
        self.sharpness_tx.clone()
    }

    /// Current number of paths enqueued or running.
    pub fn pending_count(&self) -> usize {
        let p = self
            .pending_paths
            .lock()
            .map(|pending| pending.len())
            .unwrap_or(0);
        let v = self
            .visible_pending_paths
            .lock()
            .map(|pending| pending.len())
            .unwrap_or(0);
        p + v
    }
}

#[allow(clippy::too_many_arguments)]
fn run_worker(
    pool: &'static str,
    is_visible: bool,
    request_rx: Receiver<WorkerRequest>,
    result_tx: Sender<ThumbnailWorkerResponse>,
    sharpness_tx: Sender<SharpnessResult>,
    sharpness_db_tx: Option<Sender<(PathBuf, f64, u64)>>,
    scored_sharpness: Arc<Mutex<rustc_hash::FxHashSet<PathBuf>>>,
    db: Option<Arc<crate::tags::TagDatabase>>,
    gen_arc: Arc<AtomicU64>,
    preload_gen_arc: Arc<AtomicU64>,
    pending_paths: Arc<Mutex<HashSet<PathBuf>>>,
    visible_pending_paths: Arc<Mutex<HashSet<PathBuf>>>,
) {
    let own_pending = if is_visible {
        &visible_pending_paths
    } else {
        &pending_paths
    };

    // A shutdown request or a closed queue ends the loop.
    while let Ok(req) = request_rx.recv_blocking() {
        let (mut path, mut gen, mut pgen) = match req {
            WorkerRequest::Thumbnail { path, gen } => (path, gen, None),
            WorkerRequest::Preload {
                path,
                gen,
                preload_gen,
            } => (path, gen, Some(preload_gen)),
            WorkerRequest::Shutdown => break,
        };

        let is_stale = |g: u64, pg: Option<u64>| {
            g != gen_arc.load(Ordering::Relaxed)
                || pg.is_some_and(|p| p != preload_gen_arc.load(Ordering::Relaxed))
        };

        // Skip stale requests immediately — no decode needed.
        if is_stale(gen, pgen) {
            let drained = match own_pending.lock() {
                Ok(mut pending) => {
                    pending.remove(&path);
                    drain_stale(&request_rx, &gen_arc, &preload_gen_arc, &mut pending)
                }
                Err(_) => Drained::Empty,
            };
            match drained {
                Drained::Fresh(p, g, pg) => {
                    path = p;
                    gen = g;
                    pgen = pg;
                }
                Drained::Empty => continue,
                Drained::Shutdown => break,
            }
        }

        // If this is a preload request and a visible worker already picked up
        // the exact same path, skip redundant decoding.
        if !is_visible
            && visible_pending_paths
                .lock()
                .map(|vp| vp.contains(&path))
                .unwrap_or(false)
        {
            if let Ok(mut pending) = own_pending.lock() {
                pending.remove(&path);
            }
            continue;
        }

        crate::bench_event!(
            "thumbnail.start",
            serde_json::json!({
                "path": path.display().to_string(),
                "pool": pool,
                "gen": gen,
            }),
        );
        if let Some((result, mtime_secs)) = generate_thumbnail_with_mtime(&path) {
            if is_stale(gen, pgen) {
                crate::bench_event!(
                    "thumbnail.stale_result",
                    serde_json::json!({
                        "path": path.display().to_string(),
                        "pool": pool,
                        "gen": gen,
                        "duration_ms": result.worker_ms,
                    }),
                );
                if let Ok(mut pending) = own_pending.lock() {
                    pending.remove(&path);
                }
                continue;
            }
            crate::bench_event!(
                "thumbnail.finish",
                serde_json::json!({
                    "path": path.display().to_string(),
                    "pool": pool,
                    "gen": gen,
                    "source": result.source,
                    "width": result.width,
                    "height": result.height,
                    "duration_ms": result.worker_ms,
                }),
            );
            let sharpness = maybe_score_sharpness(
                &path,
                &result,
                mtime_secs,
                &db,
                &sharpness_db_tx,
                &scored_sharpness,
            );
            let _ = result_tx.send_blocking(ThumbnailWorkerResponse::Success { result, gen });
            if let Some(sr) = sharpness {
                let _ = sharpness_tx.send_blocking(sr);
            }
        } else {
            crate::bench_warn!(
                "thumbnail.fail",
                serde_json::json!({
                    "path": path.display().to_string(),
                    "pool": pool,
                    "gen": gen,
                    "error": "decode_failed",
                }),
            );
            report_failure(&result_tx, &gen_arc, &path, gen, pool);
        }

        if let Ok(mut pending) = own_pending.lock() {
            pending.remove(&path);
        }
        if is_visible {
            if let Ok(mut preload_p) = pending_paths.lock() {
                preload_p.remove(&path);
            }
        }
    }
}

fn split_thumbnail_workers(thread_count: usize) -> (usize, usize) {
    let total = thread_count.max(2);
    // Give roughly 40% of threads to background preloading, at least 1.
    let preload_workers = (total * 4 / 10).clamp(1, total - 1);
    let visible_workers = total.saturating_sub(preload_workers).max(1);
    (visible_workers, preload_workers)
}

/// Reports a decode failure unless the request's generation has been retired
/// since it was queued; a failure from an old view must not mark a new one.
fn report_failure(
    result_tx: &Sender<ThumbnailWorkerResponse>,
    current: &AtomicU64,
    path: &Path,
    gen: u64,
    pool: &str,
) {
    if gen != current.load(Ordering::Relaxed) {
        crate::bench_event!(
            "thumbnail.stale_failure",
            serde_json::json!({
                "path": path.display().to_string(),
                "pool": pool,
                "gen": gen,
            }),
        );
        return;
    }
    let _ = result_tx.send_blocking(ThumbnailWorkerResponse::Failed {
        path: path.to_path_buf(),
        gen,
    });
}

/// Outcome of skipping past queued stale thumbnail requests.
enum Drained {
    /// A current thumbnail request to process next.
    Fresh(PathBuf, u64, Option<u64>),
    /// Nothing current is queued.
    Empty,
    /// A shutdown request was found; the worker must stop.
    Shutdown,
}

/// Drops queued stale thumbnail requests until a current one turns up.
/// A shutdown request is honoured rather than lost.
fn drain_stale(
    request_rx: &Receiver<WorkerRequest>,
    generation: &AtomicU64,
    preload_generation: &AtomicU64,
    pending: &mut HashSet<PathBuf>,
) -> Drained {
    loop {
        match request_rx.try_recv() {
            Ok(WorkerRequest::Thumbnail { path, gen }) => {
                if gen == generation.load(Ordering::Relaxed) {
                    break Drained::Fresh(path, gen, None);
                }
                pending.remove(&path);
            }
            Ok(WorkerRequest::Preload {
                path,
                gen,
                preload_gen,
            }) => {
                if gen == generation.load(Ordering::Relaxed)
                    && preload_gen == preload_generation.load(Ordering::Relaxed)
                {
                    break Drained::Fresh(path, gen, Some(preload_gen));
                }
                pending.remove(&path);
            }
            Ok(WorkerRequest::Shutdown) => break Drained::Shutdown,
            Err(_) => break Drained::Empty,
        }
    }
}

impl Drop for ThumbnailWorker {
    fn drop(&mut self) {
        // Signal all threads to stop — one Shutdown per spawned thread.
        for _ in 0..self.visible_worker_count {
            let _ = self.visible_tx.try_send(WorkerRequest::Shutdown);
        }
        for _ in 0..self.preload_worker_count {
            let _ = self.preload_tx.try_send(WorkerRequest::Shutdown);
        }
    }
}

// ---------------------------------------------------------------------------
// Thumbnail generation (runs on worker threads)
// ---------------------------------------------------------------------------

pub(crate) fn generate_thumbnail(path: &Path) -> Option<ThumbnailResult> {
    generate_thumbnail_with_mtime(path).map(|(r, _)| r)
}

fn generate_thumbnail_with_mtime(path: &Path) -> Option<(ThumbnailResult, u64)> {
    let started = Instant::now();
    // Single stat up front for both disk-cache lookup/write and sharpness mtime.
    let cache_info = super::cache::thumbnail_cache_path_and_mtime(path);
    let mtime_secs = cache_info.as_ref().map(|(_, m)| *m).unwrap_or(0);
    let cache_path = cache_info.map(|(p, _)| p);

    // 1. Check Sharpr's own 160 px disk cache first (0.3 ms, zero GIO IPC,
    //    already sized to THUMB_HEIGHT).
    if let Some(ref cp) = cache_path {
        if let Some(mut cached) = load_cached_thumbnail_from(path, cp) {
            cached.worker_ms = crate::bench::duration_ms(started);
            return Some((cached, mtime_secs));
        }
    }

    // 2. Fall back to GNOME/Freedesktop system thumbnails, always resized to
    //    THUMB_HEIGHT (saves ~3.2x RAM vs 512x288 x-large system thumbs) and
    //    copied asynchronously into Sharpr's 160 px cache.
    if let Some(mut system_cached) = load_system_thumbnail(path) {
        if let Some(cp) = cache_path {
            enqueue_thumbnail_cache_write(
                cp,
                system_cached.rgba_bytes.clone(),
                system_cached.width,
                system_cached.height,
            );
        }
        system_cached.worker_ms = crate::bench::duration_ms(started);
        return Some((system_cached, mtime_secs));
    }

    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();

    if matches!(ext.as_str(), "jpg" | "jpeg") {
        let (thumb_opt, orientation) = extract_exif_data(path, THUMB_HEIGHT);
        if let Some(img) = thumb_opt {
            let img = apply_exif_orientation_value(img, orientation);
            let mut result = build_thumbnail_and_cache(path, cache_path, img, "embedded_jpeg")?;
            result.worker_ms = crate::bench::duration_ms(started);
            return Some((result, mtime_secs));
        }

        let img = decode_jpeg_scaled(path).or_else(|| decode_with_image_crate(path))?;
        let img = apply_exif_orientation_value(img, orientation);
        let mut result = build_thumbnail_and_cache(path, cache_path, img, "decoded_jpeg")?;
        result.worker_ms = crate::bench::duration_ms(started);
        return Some((result, mtime_secs));
    }

    if is_webp_path(path) {
        let img = decode_webp_scaled(path, THUMB_HEIGHT)?;
        let img = apply_exif_orientation(img, path);
        let mut result = build_thumbnail_and_cache(path, cache_path, img, "decoded_webp")?;
        result.worker_ms = crate::bench::duration_ms(started);
        return Some((result, mtime_secs));
    }

    // AVIF and HEIC: the `image` crate reads neither, so decode them with
    // glycin's HEIF loader, as the viewer and visual search do.
    if let Some(format) = heif_format(path) {
        let _budget = acquire_decode_budget(64 << 20);
        let img = decode_with_glycin(path, format).ok()?;
        let mut result = build_thumbnail_and_cache(path, cache_path, img, "decoded_glycin")?;
        result.worker_ms = crate::bench::duration_ms(started);
        return Some((result, mtime_secs));
    }

    // Streaming row-by-row PNG thumbnailer: reduces peak RAM for 9536x9536 PNGs
    // from ~600 MB to ~180 KB and skips full-image RGBA conversion.
    if ext == "png" {
        match decode_png_thumbnail_streamed(path) {
            PngThumbOutcome::Decoded {
                rgba_bytes,
                width,
                height,
            } => {
                if let Some(cp) = cache_path {
                    enqueue_thumbnail_cache_write(cp, rgba_bytes.clone(), width, height);
                }
                return Some((
                    ThumbnailResult {
                        path: path.to_path_buf(),
                        rgba_bytes,
                        width,
                        height,
                        source: "decoded_png_stream",
                        worker_ms: crate::bench::duration_ms(started),
                    },
                    mtime_secs,
                ));
            }
            PngThumbOutcome::Failed => return None,
            PngThumbOutcome::Fallback => {}
        }
    }

    let est_bytes = estimate_decoded_bytes(path);
    let _budget = acquire_decode_budget(est_bytes);
    let img = decode_with_image_crate(path)?;
    let img = apply_exif_orientation(img, path);
    let mut result = build_thumbnail_and_cache(path, cache_path, img, "decoded_image")?;
    result.worker_ms = crate::bench::duration_ms(started);
    Some((result, mtime_secs))
}

enum PngThumbOutcome {
    Decoded {
        rgba_bytes: Vec<u8>,
        width: u32,
        height: u32,
    },
    Fallback,
    Failed,
}

fn decode_png_thumbnail_streamed(path: &Path) -> PngThumbOutcome {
    let Ok(file) = std::fs::File::open(path) else {
        return PngThumbOutcome::Failed;
    };
    let mut decoder = png::Decoder::new(BufReader::with_capacity(64 * 1024, file));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = match decoder.read_info() {
        Ok(r) => r,
        Err(_) => return PngThumbOutcome::Failed,
    };
    let info = reader.info();
    if info.interlaced || info.exif_metadata.is_some() {
        return PngThumbOutcome::Fallback;
    }
    let (orig_w, orig_h) = (info.width, info.height);
    if orig_w == 0 || orig_h == 0 {
        return PngThumbOutcome::Failed;
    }
    let src_channels = match reader.output_color_type().0 {
        png::ColorType::Grayscale => 1usize,
        png::ColorType::GrayscaleAlpha => 2usize,
        png::ColorType::Rgb => 3usize,
        png::ColorType::Rgba => 4usize,
        png::ColorType::Indexed => return PngThumbOutcome::Fallback,
    };
    let thumb_h = THUMB_HEIGHT;
    let thumb_w = ((orig_w as f64 / orig_h as f64) * thumb_h as f64)
        .round()
        .max(1.0) as u32;
    if orig_h < thumb_h || orig_w < thumb_w {
        return PngThumbOutcome::Fallback;
    }
    match stream_png_rgba_downscale(
        &mut reader,
        (orig_w, orig_h),
        (thumb_w, thumb_h),
        src_channels,
    ) {
        Some(rgba_bytes) => PngThumbOutcome::Decoded {
            rgba_bytes,
            width: thumb_w,
            height: thumb_h,
        },
        None => PngThumbOutcome::Failed,
    }
}

/// Box-filter downscale a non-interlaced 8-bit PNG into an RGBA8 buffer one
/// scanline at a time so huge PNGs never allocate a full-resolution decode
/// buffer (peak memory is proportional to one source row + output thumbnail).
fn stream_png_rgba_downscale(
    reader: &mut png::Reader<BufReader<std::fs::File>>,
    src: (u32, u32),
    target: (u32, u32),
    src_channels: usize,
) -> Option<Vec<u8>> {
    let (sw, sh) = (src.0 as usize, src.1 as usize);
    let (tw, th) = (target.0.max(1) as usize, target.1.max(1) as usize);
    let bin_x: Vec<usize> = (0..sw).map(|x| (x * tw) / sw).collect();
    let mut sums = vec![0u32; tw * 4];
    let mut counts = vec![0u32; tw];
    let mut out = vec![0u8; tw * th * 4];
    let mut cur_ty = 0usize;

    let flush_row = |ty: usize, sums: &mut [u32], counts: &mut [u32], out: &mut [u8]| {
        let base = ty * tw * 4;
        for (x, &c) in counts.iter().enumerate().take(tw) {
            if c > 0 {
                let half = c / 2;
                let s = x * 4;
                for ch in 0..4 {
                    out[base + s + ch] = ((sums[s + ch] + half) / c) as u8;
                }
            }
        }
        sums.fill(0);
        counts.fill(0);
    };

    for y in 0..sh {
        let ty = (y * th) / sh;
        if ty != cur_ty {
            flush_row(cur_ty, &mut sums, &mut counts, &mut out);
            cur_ty = ty;
        }
        let row = reader.next_row().ok()??;
        let data = row.data();
        match src_channels {
            3 => {
                for (&tx, px) in bin_x.iter().zip(data.as_chunks::<3>().0) {
                    let s = tx * 4;
                    sums[s] += u32::from(px[0]);
                    sums[s + 1] += u32::from(px[1]);
                    sums[s + 2] += u32::from(px[2]);
                    sums[s + 3] += 255;
                    counts[tx] += 1;
                }
            }
            4 => {
                for (&tx, px) in bin_x.iter().zip(data.as_chunks::<4>().0) {
                    let s = tx * 4;
                    sums[s] += u32::from(px[0]);
                    sums[s + 1] += u32::from(px[1]);
                    sums[s + 2] += u32::from(px[2]);
                    sums[s + 3] += u32::from(px[3]);
                    counts[tx] += 1;
                }
            }
            1 => {
                for (&tx, &g) in bin_x.iter().zip(&data[..sw]) {
                    let gv = u32::from(g);
                    let s = tx * 4;
                    sums[s] += gv;
                    sums[s + 1] += gv;
                    sums[s + 2] += gv;
                    sums[s + 3] += 255;
                    counts[tx] += 1;
                }
            }
            2 => {
                for (&tx, px) in bin_x.iter().zip(data.as_chunks::<2>().0) {
                    let gv = u32::from(px[0]);
                    let s = tx * 4;
                    sums[s] += gv;
                    sums[s + 1] += gv;
                    sums[s + 2] += gv;
                    sums[s + 3] += u32::from(px[1]);
                    counts[tx] += 1;
                }
            }
            _ => return None,
        }
    }
    flush_row(cur_ty, &mut sums, &mut counts, &mut out);
    Some(out)
}

fn estimate_decoded_bytes(path: &Path) -> u64 {
    if crate::jxl::is_jxl_path(path) {
        if let Ok((w, h)) = crate::jxl::image_dimensions(path) {
            return u64::from(w).saturating_mul(u64::from(h)).saturating_mul(4);
        }
    }
    if let Ok(reader) = image::ImageReader::open(path).and_then(|r| r.with_guessed_format()) {
        if let Ok((w, h)) = reader.into_dimensions() {
            return u64::from(w).saturating_mul(u64::from(h)).saturating_mul(4);
        }
    }
    32 << 20
}

fn decode_jpeg_scaled(path: &Path) -> Option<image::DynamicImage> {
    let file = std::fs::File::open(path).ok()?;
    // Safety: the file is read-only and not modified while the map is live.
    // The map is dropped (unmapped) at the end of this function.
    let mmap = unsafe { memmap2::MmapOptions::new().map(&file).ok()? };
    let data: &[u8] = &mmap;
    let mut decompressor = turbojpeg::Decompressor::new().ok()?;
    let header = decompressor.read_header(data).ok()?;
    if header.is_lossless {
        return None;
    }

    let short_side = header.width.min(header.height);
    let factor = turbojpeg::Decompressor::supported_scaling_factors()
        .into_iter()
        .filter(|factor| factor.scale(short_side) >= THUMB_HEIGHT as usize)
        .min_by_key(|factor| factor.scale(short_side))
        .unwrap_or(turbojpeg::ScalingFactor::ONE);

    decompressor.set_scaling_factor(factor).ok()?;
    let scaled = header.scaled(factor);
    let pitch = scaled.width * turbojpeg::PixelFormat::RGBA.size();
    let mut image = turbojpeg::Image {
        pixels: vec![0; pitch * scaled.height],
        width: scaled.width,
        pitch,
        height: scaled.height,
        format: turbojpeg::PixelFormat::RGBA,
    };

    decompressor.decompress(data, image.as_deref_mut()).ok()?;

    let rgba = image::RgbaImage::from_raw(scaled.width as u32, scaled.height as u32, image.pixels)?;
    Some(image::DynamicImage::ImageRgba8(rgba))
}

fn is_webp_path(path: &Path) -> bool {
    let by_extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| matches!(ext.to_ascii_lowercase().as_str(), "webp"))
        .unwrap_or(false);
    if by_extension {
        return true;
    }

    let mut file = std::fs::File::open(path).ok();
    let Some(file) = file.as_mut() else {
        return false;
    };
    let mut magic = [0u8; 12];
    std::io::Read::read_exact(file, &mut magic).is_ok()
        && &magic[0..4] == b"RIFF"
        && &magic[8..12] == b"WEBP"
}

fn decode_webp_scaled(path: &Path, min_short_edge: u32) -> Option<image::DynamicImage> {
    let webp_data = std::fs::read(path).ok()?;
    let mut config = libwebp_sys::WebPDecoderConfig::new().ok()?;
    let status = unsafe {
        libwebp_sys::WebPGetFeatures(webp_data.as_ptr(), webp_data.len(), &mut config.input)
    };
    if status != libwebp_sys::VP8StatusCode::VP8_STATUS_OK {
        return None;
    }
    if config.input.has_animation != 0 {
        return None;
    }

    let src_width = u32::try_from(config.input.width).ok()?;
    let src_height = u32::try_from(config.input.height).ok()?;
    // Lossless VP8L allocates a full-resolution ARGB buffer internally inside
    // libwebp even when scaling is requested; gate large WebPs under budget.
    let _budget = if config.input.format == 2 {
        acquire_decode_budget(
            u64::from(src_width)
                .saturating_mul(u64::from(src_height))
                .saturating_mul(4),
        )
    } else {
        BudgetGuard { bytes: 0 }
    };
    let (target_width, target_height) =
        choose_thumbnail_webp_dimensions(src_width, src_height, min_short_edge);
    let stride = usize::try_from(target_width).ok()?.checked_mul(4)?;
    let mut rgba = vec![0u8; stride.checked_mul(usize::try_from(target_height).ok()?)?];

    config.options.use_threads = 1;
    let use_scaling = target_width != src_width || target_height != src_height;
    config.options.use_scaling = i32::from(use_scaling);
    config.options.scaled_width = i32::try_from(target_width).ok()?;
    config.options.scaled_height = i32::try_from(target_height).ok()?;
    config.output.colorspace = libwebp_sys::WEBP_CSP_MODE::MODE_RGBA;
    config.output.width = i32::try_from(target_width).ok()?;
    config.output.height = i32::try_from(target_height).ok()?;
    config.output.is_external_memory = 1;
    config.output.u.RGBA.rgba = rgba.as_mut_ptr();
    config.output.u.RGBA.stride = i32::try_from(stride).ok()?;
    config.output.u.RGBA.size = rgba.len();

    let status =
        unsafe { libwebp_sys::WebPDecode(webp_data.as_ptr(), webp_data.len(), &mut config) };
    if status != libwebp_sys::VP8StatusCode::VP8_STATUS_OK {
        return None;
    }

    let rgba = image::RgbaImage::from_raw(target_width, target_height, rgba)?;
    Some(image::DynamicImage::ImageRgba8(rgba))
}

fn decode_with_image_crate(path: &Path) -> Option<image::DynamicImage> {
    if crate::jxl::is_jxl_path(path) {
        return match crate::jxl::decode_preview_or_full(path, 0).ok()? {
            crate::jxl::JxlPreviewResult::Embedded(preview) => {
                image::RgbaImage::from_raw(preview.width, preview.height, preview.rgba)
                    .map(image::DynamicImage::ImageRgba8)
            }
            crate::jxl::JxlPreviewResult::Full(img) => Some(img),
        };
    }

    let file = std::fs::File::open(path).ok()?;
    let reader = image::ImageReader::new(std::io::BufReader::new(file))
        .with_guessed_format()
        .ok()?;
    reader.decode().ok()
}

fn choose_thumbnail_webp_dimensions(width: u32, height: u32, min_short_edge: u32) -> (u32, u32) {
    if width == 0 || height == 0 {
        return (width, height);
    }

    let short_edge = width.min(height);
    if short_edge <= min_short_edge {
        return (width, height);
    }

    let scale = min_short_edge as f64 / short_edge as f64;
    let scaled_width = ((width as f64) * scale).round().max(1.0) as u32;
    let scaled_height = ((height as f64) * scale).round().max(1.0) as u32;
    (scaled_width, scaled_height)
}

fn build_thumbnail_and_cache(
    path: &Path,
    cache_path: Option<PathBuf>,
    img: image::DynamicImage,
    source: &'static str,
) -> Option<ThumbnailResult> {
    use image::imageops::{self, FilterType};

    let orig_w = img.width();
    let orig_h = img.height();
    if orig_h == 0 {
        return None;
    }

    let thumb_h = THUMB_HEIGHT;
    let thumb_w = ((orig_w as f64 / orig_h as f64) * thumb_h as f64).round() as u32;
    let thumb_w = thumb_w.max(1);

    // Resize RGB8 directly before converting to RGBA8 so we never allocate a
    // full-resolution RGBA copy of opaque images.
    let rgba_bytes = match img {
        image::DynamicImage::ImageRgb8(rgb) => {
            let resized = if orig_w == thumb_w && orig_h == thumb_h {
                rgb
            } else {
                imageops::resize(&rgb, thumb_w, thumb_h, FilterType::Triangle)
            };
            let raw = resized.into_raw();
            let mut rgba = Vec::with_capacity((thumb_w * thumb_h * 4) as usize);
            for px in raw.as_chunks::<3>().0 {
                rgba.extend_from_slice(&[px[0], px[1], px[2], 255]);
            }
            rgba
        }
        other => {
            let rgba = other.into_rgba8();
            if orig_w == thumb_w && orig_h == thumb_h {
                rgba.into_raw()
            } else {
                imageops::resize(&rgba, thumb_w, thumb_h, FilterType::Triangle).into_raw()
            }
        }
    };

    if let Some(cp) = cache_path {
        enqueue_thumbnail_cache_write(cp, rgba_bytes.clone(), thumb_w, thumb_h);
    }

    Some(ThumbnailResult {
        path: path.to_path_buf(),
        rgba_bytes,
        width: thumb_w,
        height: thumb_h,
        source,
        worker_ms: 0,
    })
}

fn load_cached_thumbnail(path: &Path) -> Option<ThumbnailResult> {
    let cache_path = thumbnail_cache_path(path)?;
    load_cached_thumbnail_from(path, &cache_path)
}

fn load_cached_thumbnail_from(path: &Path, cache_path: &Path) -> Option<ThumbnailResult> {
    let img = image::open(cache_path).ok()?.into_rgba8();
    let (width, height) = img.dimensions();
    if height != THUMB_HEIGHT {
        return None;
    }
    Some(ThumbnailResult {
        path: path.to_path_buf(),
        rgba_bytes: img.into_raw(),
        width,
        height,
        source: "sharpr_disk",
        worker_ms: 0,
    })
}

fn load_system_thumbnail(path: &Path) -> Option<ThumbnailResult> {
    let abs_path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().ok()?.join(path)
    };
    let file = gio::File::for_path(&abs_path);

    let info = file
        .query_info(
            "thumbnail::path,thumbnail::is-valid",
            gio::FileQueryInfoFlags::NONE,
            None::<&gio::Cancellable>,
        )
        .ok()?;

    // Treat absent `thumbnail::is-valid` as "not explicitly invalid": some GIO
    // backends omit the attribute even for fresh thumbnails.  Only skip if it is
    // explicitly "FALSE".  A missing/corrupt file is handled by `image::open()`.
    let explicitly_invalid = info
        .attribute_as_string("thumbnail::is-valid")
        .map(|s| s.as_str() == "FALSE")
        .unwrap_or(false);

    if !explicitly_invalid {
        if let Some(thumb_path) = info.attribute_as_string("thumbnail::path") {
            let thumb_path = PathBuf::from(thumb_path.as_str());
            if let Ok(img) = image::open(&thumb_path) {
                let mut img = img.into_rgba8();
                let (mut width, mut height) = img.dimensions();

                // Always normalize system thumbnails to THUMB_HEIGHT (160 px)
                // instead of retaining 512x288 x-large thumbnails (~3.2x RAM).
                if height != THUMB_HEIGHT && height > 0 {
                    let new_w =
                        ((width as f64 / height as f64) * THUMB_HEIGHT as f64).round() as u32;
                    img = image::imageops::resize(
                        &img,
                        new_w.max(1),
                        THUMB_HEIGHT,
                        image::imageops::FilterType::Triangle,
                    );
                    let (w, h) = img.dimensions();
                    width = w;
                    height = h;
                }

                return Some(ThumbnailResult {
                    path: path.to_path_buf(),
                    rgba_bytes: img.into_raw(),
                    width,
                    height,
                    source: "system",
                    worker_ms: 0,
                });
            }
        }
    }

    None
}

fn thumbnail_cache_path(source_path: &Path) -> Option<PathBuf> {
    super::cache::thumbnail_cache_path(source_path)
}

/// Load cached thumbnail pixels from the Sharpr disk cache or system GNOME cache.
/// Used by Find Copies, which can reuse existing thumbnail pixels.
pub(crate) fn load_cached_rgba(path: &Path) -> Option<(Vec<u8>, u32, u32)> {
    load_cached_thumbnail(path)
        .or_else(|| load_system_thumbnail(path))
        .map(|t| (t.rgba_bytes, t.width, t.height))
}

/// Compute and persist a sharpness score if the image is not already scored.
/// Returns `Some(SharpnessResult)` when a new score was calculated.
fn maybe_score_sharpness(
    path: &Path,
    result: &ThumbnailResult,
    mtime_secs: u64,
    db: &Option<Arc<crate::tags::TagDatabase>>,
    sharpness_db_tx: &Option<Sender<(PathBuf, f64, u64)>>,
    scored_cache: &Arc<Mutex<rustc_hash::FxHashSet<PathBuf>>>,
) -> Option<SharpnessResult> {
    let db = db.as_ref()?;
    // Fast-path: skip DB lock if already checked/scored in this session.
    if scored_cache
        .lock()
        .map(|set| set.contains(path))
        .unwrap_or(false)
    {
        return None;
    }
    if db.get_sharpness(path).is_some() {
        if let Ok(mut set) = scored_cache.lock() {
            set.insert(path.to_path_buf());
        }
        return None;
    }
    let score =
        crate::quality::blur::laplacian_variance(&result.rgba_bytes, result.width, result.height);
    if let Ok(mut set) = scored_cache.lock() {
        set.insert(path.to_path_buf());
    }
    if let Some(tx) = sharpness_db_tx {
        let _ = tx.try_send((path.to_path_buf(), score, mtime_secs));
    } else {
        db.upsert_sharpness(path, score, mtime_secs);
    }
    Some(SharpnessResult {
        path: path.to_path_buf(),
        score,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn make_worker() -> ThumbnailWorker {
        // spawn() creates background threads that block waiting for requests.
        // We never send any requests, so they never touch GTK.
        // Drop sends Shutdown to all threads, so cleanup is automatic.
        let (worker, _result_rx, _sharp_rx) = ThumbnailWorker::spawn(2, None);
        worker
    }

    #[test]
    fn bump_generation_increments_monotonically() {
        let worker = make_worker();
        let gen1 = worker.bump_generation();
        let gen2 = worker.bump_generation();
        let gen3 = worker.bump_generation();
        assert!(gen2 > gen1, "each bump must increase the generation");
        assert!(gen3 > gen2, "each bump must increase the generation");
    }

    #[test]
    fn current_generation_matches_last_bump() {
        let worker = make_worker();
        let bumped = worker.bump_generation();
        assert_eq!(worker.current_generation(), bumped);
    }

    #[test]
    fn pending_set_is_cleared_after_bump() {
        let worker = make_worker();
        {
            let arc = worker.pending_set();
            let mut pending = arc.lock().unwrap();
            pending.insert(PathBuf::from("/fake/a.jpg"));
            pending.insert(PathBuf::from("/fake/b.jpg"));
            assert_eq!(pending.len(), 2);
        }
        worker.bump_generation();
        let arc = worker.pending_set();
        let pending = arc.lock().unwrap();
        assert!(
            pending.is_empty(),
            "bump_generation must clear the in-flight dedup set"
        );
    }

    #[test]
    fn worker_split_prioritizes_visible_pool() {
        assert_eq!(split_thumbnail_workers(2), (1, 1));
        assert_eq!(split_thumbnail_workers(4), (3, 1));
        assert_eq!(split_thumbnail_workers(8), (5, 3));
        assert_eq!(split_thumbnail_workers(16), (10, 6));
    }

    #[test]
    fn stale_request_generation_skipped_by_worker() {
        // Send a thumbnail request with an old generation. The worker must skip
        // it without producing a result. We can verify no result arrives within
        // a short timeout because the decode path is bypassed before any file I/O.
        let (worker, result_rx, _sharp_rx) = ThumbnailWorker::spawn(2, None);
        let current_gen = worker.current_generation();

        // Bump so any request carrying current_gen is now stale.
        worker.bump_generation();

        let tx = worker.visible_sender();
        let _ = tx.send_blocking(WorkerRequest::Thumbnail {
            path: PathBuf::from("/nonexistent/stale.jpg"),
            gen: current_gen, // stale generation
        });

        // Give the worker a moment to process (it should skip immediately).
        std::thread::sleep(std::time::Duration::from_millis(100));
        assert!(
            result_rx.try_recv().is_err(),
            "stale request must not produce a ThumbnailResult"
        );
    }

    #[test]
    fn decode_failure_after_a_generation_bump_is_not_reported() {
        // A FIFO holds the decode open, so the generation can be bumped while
        // the worker is mid-request. The empty file then fails to decode.
        let dir = std::env::temp_dir().join(format!("sharpr-fifo-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let fifo = dir.join("held.png");
        assert!(std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success());

        let (worker, result_rx, _sharp_rx) = ThumbnailWorker::spawn(2, None);
        let gen = worker.current_generation();
        worker
            .visible_sender()
            .send_blocking(WorkerRequest::Thumbnail {
                path: fifo.clone(),
                gen,
            })
            .unwrap();

        // Opening for write returns once the worker has opened it to read, so
        // the request is past its start-of-request staleness check.
        let release = |fifo: PathBuf| {
            let (done_tx, done_rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                drop(std::fs::OpenOptions::new().write(true).open(&fifo));
                let _ = done_tx.send(());
            });
            done_rx
                .recv_timeout(std::time::Duration::from_secs(10))
                .expect("worker never opened the file");
        };
        release(fifo.clone()); // the WebP header sniff reads nothing
        worker.bump_generation();
        release(fifo.clone()); // the decoder gets an empty file and fails

        std::thread::sleep(std::time::Duration::from_millis(300));
        let response = result_rx.try_recv();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            response.is_err(),
            "a failure from a retired generation must not reach the view"
        );
    }

    #[test]
    fn rapid_generation_bumps_are_monotonic_and_clear_pending() {
        let worker = make_worker();
        let mut previous = worker.current_generation();

        for idx in 0..50 {
            {
                let arc = worker.pending_set();
                let mut pending = arc.lock().unwrap();
                pending.insert(PathBuf::from(format!("/nonexistent/pending-{idx}.jpg")));
            }

            let bumped = worker.bump_generation();
            assert!(
                bumped > previous,
                "generation must strictly increase on rapid bump {idx}"
            );
            assert_eq!(worker.current_generation(), bumped);
            assert_eq!(
                worker.pending_count(),
                0,
                "pending set must be empty after rapid bump {idx}"
            );
            previous = bumped;
        }
    }

    #[test]
    fn multiple_stale_requests_are_silently_dropped_by_worker() {
        let (worker, result_rx, _sharp_rx) = ThumbnailWorker::spawn(2, None);
        let stale_gen = worker.current_generation();
        worker.bump_generation();

        let tx = worker.visible_sender();
        for idx in 0..5 {
            tx.send_blocking(WorkerRequest::Thumbnail {
                path: PathBuf::from(format!("/nonexistent/stale-{idx}.jpg")),
                gen: stale_gen,
            })
            .unwrap();
        }

        std::thread::sleep(std::time::Duration::from_millis(100));
        assert!(
            result_rx.try_recv().is_err(),
            "stale requests must not produce thumbnail results"
        );
    }

    #[test]
    fn fresh_request_after_stale_burst_is_the_only_result() {
        let (worker, result_rx, _sharp_rx) = ThumbnailWorker::spawn(2, None);
        let stale_gen = worker.current_generation();
        let current_gen = worker.bump_generation();

        let tx = worker.visible_sender();
        for idx in 0..5 {
            tx.send_blocking(WorkerRequest::Thumbnail {
                path: PathBuf::from(format!("/nonexistent/stale-burst-{idx}.jpg")),
                gen: stale_gen,
            })
            .unwrap();
        }

        let fresh_path = PathBuf::from("/nonexistent/fresh-after-stale.jpg");
        tx.send_blocking(WorkerRequest::Thumbnail {
            path: fresh_path.clone(),
            gen: current_gen,
        })
        .unwrap();

        std::thread::sleep(std::time::Duration::from_millis(100));
        match result_rx.try_recv() {
            Ok(ThumbnailWorkerResponse::Failed { path, .. }) => assert_eq!(path, fresh_path),
            Ok(ThumbnailWorkerResponse::Success { result, .. }) => {
                panic!(
                    "nonexistent fresh path unexpectedly succeeded: {:?}",
                    result.path
                )
            }
            Err(err) => panic!("fresh request must produce one failed result: {err}"),
        }
        assert!(
            result_rx.try_recv().is_err(),
            "only the fresh request should produce a result"
        );
    }

    #[test]
    fn overfilled_queue_never_stalls_workers_or_leaves_paths_pending() {
        // A flood through a tiny queue: every request still gets a result
        // and leaves the pending set.
        let (worker, result_rx, _sharp_rx) = ThumbnailWorker::spawn_with_queue_capacity(2, None, 2);
        let gen = worker.current_generation();
        let tx = worker.visible_sender();
        let pending = worker.pending_set();
        let total = 64;
        let producer = std::thread::spawn(move || {
            for idx in 0..total {
                let path = PathBuf::from(format!("/nonexistent/flood-{idx}.jpg"));
                pending.lock().unwrap().insert(path.clone());
                tx.send_blocking(WorkerRequest::Thumbnail { path, gen })
                    .unwrap();
            }
        });

        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        let mut results = 0;
        while results < total {
            assert!(
                Instant::now() < deadline,
                "workers stalled after {results} of {total} results"
            );
            match result_rx.try_recv() {
                Ok(_) => results += 1,
                Err(_) => std::thread::sleep(std::time::Duration::from_millis(5)),
            }
        }
        producer.join().unwrap();
        while worker.pending_count() > 0 {
            assert!(Instant::now() < deadline, "paths left pending");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[test]
    fn draining_stale_requests_honours_shutdown() {
        let (tx, rx) = async_channel::bounded::<WorkerRequest>(8);
        let generation = AtomicU64::new(2);
        for request in [
            WorkerRequest::Thumbnail {
                path: PathBuf::from("/x/stale.jpg"),
                gen: 1,
            },
            WorkerRequest::Shutdown,
        ] {
            tx.try_send(request).unwrap();
        }
        let mut pending = HashSet::from([PathBuf::from("/x/stale.jpg")]);
        let preload_gen = AtomicU64::new(0);

        let drained = drain_stale(&rx, &generation, &preload_gen, &mut pending);

        assert!(matches!(drained, Drained::Shutdown));
        assert!(pending.is_empty(), "stale paths leave the pending set");
    }

    #[test]
    fn jxl_thumbnail_worker_emits_result_for_real_sample() {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/assets/test.jxl");
        if !path.exists() {
            println!("Skipping JXL test: asset not found at {:?}", path);
            return;
        }

        let (worker, result_rx, _sharp_rx) = ThumbnailWorker::spawn(2, None);
        let gen = worker.current_generation();
        worker
            .visible_sender()
            .send_blocking(WorkerRequest::Thumbnail {
                path: path.clone(),
                gen,
            })
            .unwrap();

        let started = std::time::Instant::now();
        loop {
            if let Ok(response) = result_rx.try_recv() {
                match response {
                    ThumbnailWorkerResponse::Success { result, .. } => {
                        assert_eq!(result.path, path);
                        assert!(result.width > 0 && result.height > 0);
                    }
                    ThumbnailWorkerResponse::Failed {
                        path: failed_path, ..
                    } => {
                        panic!("thumbnail failed for {:?}", failed_path);
                    }
                }
                break;
            }
            assert!(
                started.elapsed() < std::time::Duration::from_secs(30),
                "timed out waiting for JXL thumbnail result"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }

    /// Work Order item 30: AVIF and HEIC thumbnails decode through glycin,
    /// which the `image` crate can't stand in for.
    #[test]
    fn avif_and_heic_thumbnails_decode_through_glycin() {
        let dir = std::env::temp_dir().join(format!(
            "sharpr-thumb-heif-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        for (mime, name) in [("image/avif", "green.avif"), ("image/heif", "green.heic")] {
            let path = dir.join(name);
            crate::visual_search::prepare::write_green_heif(mime, &path);
            let cache_path = thumbnail_cache_path(&path);
            let result = generate_thumbnail(&path).unwrap_or_else(|| panic!("{name}"));
            if let Some(cache_path) = cache_path {
                let _ = std::fs::remove_file(cache_path);
            }
            assert_eq!(result.source, "decoded_glycin", "{name}");
            assert_eq!((result.width, result.height), (284, THUMB_HEIGHT), "{name}");
            let middle = ((result.height / 2 * result.width + result.width / 2) * 4) as usize;
            let [r, g, b, _] = result.rgba_bytes[middle..middle + 4] else {
                unreachable!()
            };
            assert!(g > 150 && r < 80 && b < 90, "{name}: {r},{g},{b}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn choose_thumbnail_webp_dimensions_scales_short_edge_to_target() {
        let (w, h) = choose_thumbnail_webp_dimensions(4000, 3000, THUMB_HEIGHT);
        assert_eq!((w, h), (213, 160));
    }

    #[test]
    fn choose_thumbnail_webp_dimensions_keeps_small_images() {
        let (w, h) = choose_thumbnail_webp_dimensions(120, 90, THUMB_HEIGHT);
        assert_eq!((w, h), (120, 90));
    }
}
