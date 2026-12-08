//! The canvas spike harness (Work Order item 45), entered only when
//! `SHARPR_CANVAS_SPIKE=<images.txt>` is set; Sharpr is otherwise unchanged.
//!
//! - `SHARPR_CANVAS_SPIKE_PREP=1`: make the 160 px thumbnails and a manifest
//!   of image sizes (not timed), then quit.
//! - `SHARPR_CANVAS_SPIKE_SCRIPT=1`: run the protocol's scripted session and
//!   write `result.json`, then quit.
//! - `SHARPR_CANVAS_SPIKE_SHOTS=1`: take the screenshot set, then quit.
//! - Otherwise: open the board for hands-on use.
//!
//! Output goes to `SHARPR_CANVAS_SPIKE_OUT` (default: `gtk/` beside the
//! images list). The thumbnail cache must be inside it (`XDG_CACHE_HOME`),
//! so the user's own cache is never written.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk4::prelude::*;
use gtk4::{glib, graphene};
use serde_json::{json, Value};

use super::canvas::{CardSource, TableCanvas};
use crate::table::board::{CardId, Hit};
use crate::table::camera::Camera;
use crate::table::geom::Rect;
use crate::table::lod::Tier;

const WINDOW: (i32, i32) = (1600, 900);

pub fn requested() -> bool {
    std::env::var_os("SHARPR_CANVAS_SPIKE").is_some()
}

fn flag(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| v == "1")
}

struct Config {
    images: PathBuf,
    large: PathBuf,
    out: PathBuf,
}

impl Config {
    fn from_env() -> Result<Config, String> {
        let images = PathBuf::from(std::env::var_os("SHARPR_CANVAS_SPIKE").ok_or("unset")?);
        let images =
            std::fs::canonicalize(&images).map_err(|e| format!("{}: {e}", images.display()))?;
        let dir = images.parent().unwrap_or(Path::new("/")).to_path_buf();
        let large = std::env::var_os("SHARPR_CANVAS_SPIKE_LARGE")
            .map(PathBuf::from)
            .unwrap_or_else(|| dir.join("large.txt"));
        let out = std::env::var_os("SHARPR_CANVAS_SPIKE_OUT")
            .map(PathBuf::from)
            .unwrap_or_else(|| dir.join("gtk"));
        std::fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
        let out = std::fs::canonicalize(&out).map_err(|e| e.to_string())?;
        // Thumbnails are read and, when missing, written: only ever inside
        // the spike's own folder.
        let cache = crate::thumbnails::cache::thumbnail_cache_dir().ok_or("no cache dir")?;
        if !cache.starts_with(&out) {
            return Err(format!(
                "XDG_CACHE_HOME must be inside {} (the thumbnail cache would be {})",
                out.display(),
                cache.display()
            ));
        }
        Ok(Config { images, large, out })
    }

    fn manifest(&self) -> PathBuf {
        self.out.join("manifest.tsv")
    }
}

fn read_list(path: &Path) -> Vec<PathBuf> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(PathBuf::from)
        .collect()
}

pub fn activate(app: &gtk4::Application) {
    let config = match Config::from_env() {
        Ok(config) => config,
        Err(error) => {
            glib::g_warning!("sharpr", "canvas spike: {error}");
            crate::bench_error!("spike.config", json!({ "error": error }));
            app.quit();
            return;
        }
    };
    if flag("SHARPR_CANVAS_SPIKE_PREP") {
        prep(&config);
        app.quit();
        return;
    }
    let sources = match read_manifest(&config.manifest()) {
        Some(sources) if !sources.is_empty() => sources,
        _ => {
            glib::g_warning!(
                "sharpr",
                "canvas spike: no manifest at {}; run with SHARPR_CANVAS_SPIKE_PREP=1 first",
                config.manifest().display()
            );
            app.quit();
            return;
        }
    };
    libadwaita::StyleManager::default().set_color_scheme(libadwaita::ColorScheme::ForceDark);
    let window = gtk4::ApplicationWindow::new(app);
    window.set_title(Some("Sharpr canvas spike"));
    window.set_default_size(WINDOW.0, WINDOW.1);
    crate::ui::fonts::install(&window);
    let canvas = TableCanvas::default();
    window.set_child(Some(&canvas));
    window.present();
    canvas.grab_focus();

    let config = Rc::new(config);
    if flag("SHARPR_CANVAS_SPIKE_SCRIPT") {
        let recorder = Recorder::attach(&canvas);
        let app = app.clone();
        glib::spawn_future_local(async move {
            let result = script(&canvas, &config, sources, &recorder).await;
            write_result(&config, result);
            app.quit();
        });
    } else if flag("SHARPR_CANVAS_SPIKE_SHOTS") {
        let app = app.clone();
        glib::spawn_future_local(async move {
            shots(&canvas, &config, sources).await;
            app.quit();
        });
    } else {
        canvas.load(sources, None);
    }
}

// ---------------------------------------------------------------------------
// Preparation: thumbnails and sizes (not timed)
// ---------------------------------------------------------------------------

fn prep(config: &Config) {
    use rayon::prelude::*;
    let started = Instant::now();
    let paths = read_list(&config.images);
    let pool = rayon::ThreadPoolBuilder::new().num_threads(4).build();
    let rows: Vec<Result<(u32, u32, PathBuf), String>> = match pool {
        Ok(pool) => pool.install(|| paths.par_iter().map(|p| prep_one(p)).collect()),
        Err(error) => vec![Err(error.to_string())],
    };
    let mut manifest = String::new();
    let mut skipped = Vec::new();
    for row in rows {
        match row {
            Ok((w, h, path)) => manifest.push_str(&format!("{w}\t{h}\t{}\n", path.display())),
            Err(error) => skipped.push(error),
        }
    }
    let _ = std::fs::write(config.manifest(), manifest);
    let summary = json!({
        "images": paths.len(),
        "skipped": skipped,
        "seconds": started.elapsed().as_secs_f64(),
    });
    let _ = std::fs::write(
        config.out.join("prep.json"),
        serde_json::to_string_pretty(&summary).unwrap_or_default(),
    );
    crate::bench_event!("spike.prep", summary);
}

fn prep_one(path: &Path) -> Result<(u32, u32, PathBuf), String> {
    let error = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    let (mut w, mut h) = if crate::jxl::is_jxl_path(path) {
        crate::jxl::image_dimensions(path).map_err(|e| error(&e))?
    } else {
        image::image_dimensions(path).map_err(|e| error(&e))?
    };
    let thumb = crate::thumbnails::worker::generate_thumbnail(path)
        .ok_or_else(|| error(&"no thumbnail"))?;
    // The thumbnail is upright; a quarter-turned original swaps its sides.
    if (thumb.width > thumb.height) != (w > h) && w != h {
        std::mem::swap(&mut w, &mut h);
    }
    Ok((w, h, path.to_path_buf()))
}

fn read_manifest(path: &Path) -> Option<Vec<CardSource>> {
    let text = std::fs::read_to_string(path).ok()?;
    Some(
        text.lines()
            .filter_map(|line| {
                let mut parts = line.splitn(3, '\t');
                let w = parts.next()?.parse().ok()?;
                let h = parts.next()?.parse().ok()?;
                Some(CardSource {
                    size: (w, h),
                    path: PathBuf::from(parts.next()?),
                })
            })
            .collect(),
    )
}

// ---------------------------------------------------------------------------
// Measurement
// ---------------------------------------------------------------------------

struct Frame {
    phase: &'static str,
    /// Since the previous frame, counted only while an animation ran.
    interval_ms: Option<f64>,
    /// Frame clock before-paint → after-paint: update, layout, snapshot
    /// and rendering on the main thread.
    work_ms: f64,
    snapshot_ms: f64,
    visible: usize,
}

#[derive(Default)]
struct Memory {
    rss_mb: f64,
    vram_mb: Option<f64>,
    gtt_mb: Option<f64>,
}

#[derive(Default)]
struct Log {
    phase: &'static str,
    animating: bool,
    frames: Vec<Frame>,
    last_after: Option<Instant>,
    before: Option<Instant>,
    stalls: Vec<(&'static str, f64)>,
    peak_rss: f64,
    peak_vram: f64,
    peak_gtt: f64,
    /// Peak RSS per phase.
    phase_peaks: Vec<(&'static str, f64)>,
    first_full_frame: Option<Instant>,
    peek_shown_at: Option<Instant>,
    peek_400_at: Option<Instant>,
    drm_driver: Option<String>,
}

struct Recorder {
    log: Rc<RefCell<Log>>,
}

impl Recorder {
    fn attach(canvas: &TableCanvas) -> Recorder {
        let log = Rc::new(RefCell::new(Log {
            phase: "idle",
            ..Log::default()
        }));
        let stats = canvas.stats();
        {
            let log = log.clone();
            let hook = move |canvas: &TableCanvas| {
                let Some(clock) = canvas.frame_clock() else {
                    return;
                };
                let before = log.clone();
                clock.connect_before_paint(move |_| {
                    before.borrow_mut().before = Some(Instant::now());
                });
                let log = log.clone();
                let stats = stats.clone();
                clock.connect_after_paint(move |_| {
                    let now = Instant::now();
                    let mut log = log.borrow_mut();
                    let stats = stats.borrow();
                    let work_ms = log
                        .before
                        .take()
                        .map_or(0.0, |b| now.duration_since(b).as_secs_f64() * 1000.0);
                    let interval_ms = log
                        .last_after
                        .filter(|_| log.animating)
                        .map(|last| now.duration_since(last).as_secs_f64() * 1000.0);
                    log.last_after = Some(now);
                    if log.phase == "load"
                        && log.first_full_frame.is_none()
                        && stats.visible > 0
                        && stats.textured == stats.visible
                    {
                        log.first_full_frame = Some(now);
                    }
                    if stats.peek_shown && log.peek_shown_at.is_none() {
                        log.peek_shown_at = Some(now);
                    }
                    if stats.peek_shown && stats.peek_zoom >= 4.0 && log.peek_400_at.is_none() {
                        log.peek_400_at = Some(now);
                    }
                    let phase = log.phase;
                    log.frames.push(Frame {
                        phase,
                        interval_ms,
                        work_ms,
                        snapshot_ms: stats.snapshot_ms,
                        visible: stats.visible,
                    });
                });
            };
            if canvas.is_realized() {
                hook(canvas);
            } else {
                canvas.connect_realize(hook);
            }
        }
        // The main-loop probe (as bench.rs): a 100 ms timer ticking 50 ms
        // or more late is a stall. It also samples memory.
        {
            let log = log.clone();
            let mut last = Instant::now();
            glib::timeout_add_local(Duration::from_millis(100), move || {
                let now = Instant::now();
                let late = now.duration_since(last).as_secs_f64() * 1000.0 - 100.0;
                last = now;
                let memory = memory();
                let mut log = log.borrow_mut();
                if late >= 50.0 {
                    let phase = log.phase;
                    log.stalls.push((phase, late));
                }
                log.peak_rss = log.peak_rss.max(memory.rss_mb);
                log.peak_vram = log.peak_vram.max(memory.vram_mb.unwrap_or(0.0));
                log.peak_gtt = log.peak_gtt.max(memory.gtt_mb.unwrap_or(0.0));
                let phase = log.phase;
                match log.phase_peaks.iter_mut().find(|(p, _)| *p == phase) {
                    Some((_, peak)) => *peak = peak.max(memory.rss_mb),
                    None => log.phase_peaks.push((phase, memory.rss_mb)),
                }
                if log.drm_driver.is_none() {
                    log.drm_driver = drm_driver();
                }
                glib::ControlFlow::Continue
            });
        }
        Recorder { log }
    }

    fn phase(&self, phase: &'static str) {
        let mut log = self.log.borrow_mut();
        log.phase = phase;
        log.last_after = None;
        crate::bench_event!("spike.phase", json!({ "phase": phase }));
    }
}

fn memory() -> Memory {
    let rss_kb = std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find_map(|l| l.strip_prefix("VmRSS:"))
                .and_then(|v| v.split_whitespace().next()?.parse::<f64>().ok())
        })
        .unwrap_or(0.0);
    let (vram, gtt) = drm_memory();
    Memory {
        rss_mb: rss_kb / 1024.0,
        vram_mb: vram,
        gtt_mb: gtt,
    }
}

/// This process's GPU memory from DRM fdinfo (amdgpu and others report
/// `drm-memory-vram`/`drm-memory-gtt`), counted once per DRM client.
fn drm_memory() -> (Option<f64>, Option<f64>) {
    let Ok(dir) = std::fs::read_dir("/proc/self/fdinfo") else {
        return (None, None);
    };
    let mut clients = std::collections::HashSet::new();
    let (mut vram, mut gtt, mut any) = (0.0, 0.0, false);
    for entry in dir.flatten() {
        let Ok(text) = std::fs::read_to_string(entry.path()) else {
            continue;
        };
        let Some(client) = text.lines().find_map(|l| l.strip_prefix("drm-client-id:")) else {
            continue;
        };
        if !clients.insert(client.trim().to_string()) {
            continue;
        }
        any = true;
        for line in text.lines() {
            let parse = |v: &str| -> f64 {
                let mut it = v.split_whitespace();
                let n: f64 = it.next().and_then(|n| n.parse().ok()).unwrap_or(0.0);
                match it.next() {
                    Some("KiB") => n / 1024.0,
                    Some("MiB") => n,
                    Some("GiB") => n * 1024.0,
                    _ => n / (1024.0 * 1024.0),
                }
            };
            if let Some(v) = line.strip_prefix("drm-memory-vram:") {
                vram += parse(v);
            } else if let Some(v) = line.strip_prefix("drm-memory-gtt:") {
                gtt += parse(v);
            }
        }
    }
    if any {
        (Some(vram), Some(gtt))
    } else {
        (None, None)
    }
}

fn drm_driver() -> Option<String> {
    let dir = std::fs::read_dir("/proc/self/fdinfo").ok()?;
    dir.flatten().find_map(|entry| {
        let text = std::fs::read_to_string(entry.path()).ok()?;
        text.lines()
            .find_map(|l| l.strip_prefix("drm-driver:"))
            .map(|d| d.trim().to_string())
    })
}

// ---------------------------------------------------------------------------
// Script helpers
// ---------------------------------------------------------------------------

/// Calls `step(t)` once per frame with `t` running 0 → 1 over `duration`.
async fn animate(
    canvas: &TableCanvas,
    recorder: &Recorder,
    duration: Duration,
    step: impl Fn(f64) + 'static,
) {
    recorder.log.borrow_mut().animating = true;
    recorder.log.borrow_mut().last_after = None;
    let (tx, rx) = async_channel::bounded::<()>(1);
    let start: Rc<Cell<Option<i64>>> = Rc::new(Cell::new(None));
    let total = duration.as_micros() as f64;
    canvas.add_tick_callback(move |_, clock| {
        let now = clock.frame_time();
        let start = match start.get() {
            Some(start) => start,
            None => {
                start.set(Some(now));
                now
            }
        };
        let t = ((now - start) as f64 / total).min(1.0);
        step(t);
        if t >= 1.0 {
            let _ = tx.try_send(());
            glib::ControlFlow::Break
        } else {
            glib::ControlFlow::Continue
        }
    });
    let _ = rx.recv().await;
    recorder.log.borrow_mut().animating = false;
}

async fn pause(ms: u64) {
    glib::timeout_future(Duration::from_millis(ms)).await;
}

/// Waits until `done()` holds (checked every 5 ms) or `timeout` passes.
async fn until(timeout: Duration, done: impl Fn() -> bool) -> bool {
    let start = Instant::now();
    while !done() {
        if start.elapsed() > timeout {
            return false;
        }
        pause(5).await;
    }
    true
}

fn stats_of(values: &mut [f64]) -> Value {
    if values.is_empty() {
        return Value::Null;
    }
    values.sort_by(|a, b| a.total_cmp(b));
    let pick = |q: f64| values[((values.len() - 1) as f64 * q).round() as usize];
    json!({
        "n": values.len(),
        "p50": round(pick(0.5)),
        "p95": round(pick(0.95)),
        "max": round(values[values.len() - 1]),
    })
}

fn median(values: &mut [f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    values.sort_by(|a, b| a.total_cmp(b));
    Some(round(values[values.len() / 2]))
}

fn round(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

// ---------------------------------------------------------------------------
// The scripted session (protocol.md)
// ---------------------------------------------------------------------------

const ANIMATED: [&str; 5] = ["pan_fit", "zoom_sweep", "pan_200", "zoom_400", "pile"];

async fn script(
    canvas: &TableCanvas,
    config: &Config,
    sources: Vec<CardSource>,
    recorder: &Recorder,
) -> Value {
    let cards = sources.len();
    // Idle: the window shown with an empty canvas.
    until(Duration::from_secs(10), || canvas.width() > 0).await;
    pause(1500).await;
    let rss_idle = memory().rss_mb;
    recorder.log.borrow_mut().peak_rss = rss_idle;

    // 1. Load: cold textures, warm disk thumbnails.
    recorder.phase("load");
    let load_start = Instant::now();
    canvas.load(sources, None);
    let stats = canvas.stats();
    let loaded = until(Duration::from_secs(60), || {
        recorder.log.borrow().first_full_frame.is_some()
    })
    .await;
    let first_frame_ms = recorder
        .log
        .borrow()
        .first_full_frame
        .map(|t| t.duration_since(load_start).as_secs_f64() * 1000.0);
    let visible_at_load = stats.borrow().visible;
    pause(500).await;

    let (w, h) = (f64::from(canvas.width()), f64::from(canvas.height()));
    let viewport = (w, h);
    let bounds = canvas.with_board(|b| b.bounds()).unwrap_or_default();
    let board_center = bounds.center();

    // 2. Fit, then 5 s of continuous panning across the board: one full
    // sine cycle, the board sliding half its fitted width left and right.
    canvas.fit();
    pause(300).await;
    recorder.phase("pan_fit");
    let fit = canvas.fit_camera().unwrap_or_default();
    let swing = bounds.w * fit.zoom / 2.0;
    {
        let c = canvas.clone();
        animate(canvas, recorder, Duration::from_secs(5), move |t| {
            let dx = -(t * std::f64::consts::TAU).sin() * swing;
            c.set_camera(fit.panned(dx, 0.0));
        })
        .await;
    }

    // 3. Zoom 25% → 200% → 25% around the board centre over 5 s, then 5 s
    // of panning at 200% (2400 px to the right along the middle row).
    recorder.phase("zoom_sweep");
    {
        let c = canvas.clone();
        animate(canvas, recorder, Duration::from_secs(5), move |t| {
            let up = 1.0 - (2.0 * t - 1.0).abs();
            let zoom = 0.25 * 8f64.powf(up);
            c.set_camera(Camera::centered_on(board_center, zoom, viewport));
        })
        .await;
    }
    recorder.phase("pan_200");
    {
        let c = canvas.clone();
        let start = Camera::centered_on(board_center, 2.0, viewport);
        animate(canvas, recorder, Duration::from_secs(5), move |t| {
            c.set_camera(start.panned(-2400.0 * t, 0.0));
        })
        .await;
    }

    // 4. To 400% on one card; wait for its 1600 px tier.
    recorder.phase("zoom_400");
    let target = canvas
        .with_board(|b| b.nearest(board_center))
        .flatten()
        .unwrap_or(0);
    let target_center = canvas
        .with_board(|b| b.card(target).rect.center())
        .unwrap_or(board_center);
    let lod_before = stats.borrow().lod.len();
    {
        let c = canvas.clone();
        let from = canvas.camera().unwrap_or_default();
        let to = Camera::centered_on(target_center, 4.0, viewport);
        animate(canvas, recorder, Duration::from_millis(600), move |t| {
            let eased = 1.0 - (1.0 - t).powi(3);
            c.set_camera(from.lerp(&to, eased, viewport));
        })
        .await;
    }
    let deep_reached = until(Duration::from_secs(20), || {
        stats.borrow().lod[lod_before..]
            .iter()
            .any(|e| e.card == target && e.to == Tier::Deep)
    })
    .await;
    let (card_mid_ms, card_deep_ms) = {
        let stats = stats.borrow();
        let find = |tier: Tier| {
            stats.lod[lod_before..]
                .iter()
                .find(|e| e.card == target && e.to == tier)
                .map(|e| round(e.ms))
        };
        (find(Tier::Mid), find(Tier::Deep))
    };
    pause(300).await;

    // 5. Lasso 20 cards, drag them 600 px, drop onto another card (a
    // pile), move the pile.
    recorder.phase("pile");
    canvas.set_camera(Camera::centered_on(board_center, 0.5, viewport));
    pause(100).await;
    let lasso_from = (w * 0.30, h * 0.22);
    let picked = Rc::new(Cell::new(0usize));
    {
        let c = canvas.clone();
        let picked = picked.clone();
        animate(canvas, recorder, Duration::from_millis(600), move |t| {
            if picked.get() >= 20 {
                return;
            }
            let to = (lasso_from.0 + 900.0 * t, lasso_from.1 + 500.0 * t);
            c.set_lasso(Some(Rect::from_points(lasso_from, to)));
            picked.set(c.with_board(|b| b.selection.len()).unwrap_or(0));
        })
        .await;
    }
    let selection: Vec<CardId> = canvas
        .with_board(|b| {
            let mut ids: Vec<CardId> = b.selection.iter().copied().collect();
            ids.sort_by(|&a, &c| {
                let (ra, rc) = (b.card(a).rect, b.card(c).rect);
                (ra.y, ra.x)
                    .partial_cmp(&(rc.y, rc.x))
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
            ids.truncate(20);
            b.selection = ids.iter().copied().collect();
            ids
        })
        .unwrap_or_default();
    canvas.set_lasso(None);
    // Restore the trimmed selection, which `set_lasso(None)` keeps.
    canvas.with_board(|b| b.selection = selection.iter().copied().collect());
    let camera = canvas.camera().unwrap_or_default();
    let lead = selection.first().copied().unwrap_or(0);
    let grab = canvas
        .with_board(|b| camera.to_screen(b.card(lead).rect.center()))
        .unwrap_or((w / 2.0, h / 2.0));
    canvas.begin_card_drag(lead, grab);
    {
        let c = canvas.clone();
        animate(canvas, recorder, Duration::from_secs(1), move |t| {
            c.drag_to((grab.0 + 600.0 * t, grab.1));
        })
        .await;
    }
    // Land on a card that is not being dragged: the nearest to the pointer.
    let end = (grab.0 + 600.0, grab.1);
    let landing = canvas
        .with_board(|b| {
            let world = camera.to_world(end);
            match b.hit_excluding(world, &selection) {
                Hit::Card(_) | Hit::Pile(_) => end,
                Hit::Empty => {
                    let nearest = (0..b.len() as CardId)
                        .filter(|id| !selection.contains(id))
                        .min_by(|&a, &c| {
                            let d = |id: CardId| {
                                let (x, y) = b.card(id).rect.center();
                                (x - world.0).hypot(y - world.1)
                            };
                            d(a).total_cmp(&d(c))
                        });
                    nearest.map_or(end, |id| camera.to_screen(b.card(id).rect.center()))
                }
            }
        })
        .unwrap_or(end);
    if landing != end {
        let c = canvas.clone();
        animate(canvas, recorder, Duration::from_millis(200), move |t| {
            c.drag_to((
                end.0 + (landing.0 - end.0) * t,
                end.1 + (landing.1 - end.1) * t,
            ));
        })
        .await;
    }
    canvas.end_drag(landing);
    let pile = canvas
        .with_board(|b| {
            b.piles()
                .iter()
                .find(|p| selection.iter().all(|id| p.members.contains(id)))
                .map(|p| (p.id, p.members.len(), p.frame))
        })
        .flatten();
    if let Some((pid, _, frame)) = pile {
        let head = camera.to_screen((frame.x + 20.0, frame.y + 10.0));
        canvas.begin_pile_drag(pid, head);
        let c = canvas.clone();
        animate(canvas, recorder, Duration::from_secs(1), move |t| {
            c.drag_to((head.0 - 300.0 * t, head.1 + 200.0 * t));
        })
        .await;
        canvas.end_drag((head.0 - 300.0, head.1 + 200.0));
    }
    pause(300).await;
    let board_peak = recorder.log.borrow().peak_rss;

    // 6. Peek each large image at 100% then 400%.
    recorder.phase("peek");
    let mut peeks = Vec::new();
    for path in read_list(&config.large) {
        {
            let mut log = recorder.log.borrow_mut();
            log.peek_shown_at = None;
            log.peek_400_at = None;
        }
        let started = Instant::now();
        canvas.peek(path.clone(), 1.0);
        let shown = until(Duration::from_secs(60), || {
            recorder.log.borrow().peek_shown_at.is_some()
        })
        .await;
        let peek_ms = recorder
            .log
            .borrow()
            .peek_shown_at
            .map(|t| round(t.duration_since(started).as_secs_f64() * 1000.0));
        pause(400).await;
        let zoom_started = Instant::now();
        canvas.set_peek_zoom(4.0);
        until(Duration::from_secs(5), || {
            recorder.log.borrow().peek_400_at.is_some()
        })
        .await;
        let zoom_ms = recorder
            .log
            .borrow()
            .peek_400_at
            .map(|t| round(t.duration_since(zoom_started).as_secs_f64() * 1000.0));
        pause(400).await;
        canvas.close_peek();
        pause(300).await;
        peeks.push(json!({
            "path": path.display().to_string(),
            "shown": shown,
            "ms_to_100": peek_ms,
            "ms_100_to_400": zoom_ms,
            "rss_mb": round(memory().rss_mb),
        }));
    }

    // 7. Leave the board and idle 2 s.
    recorder.phase("left");
    let rss_before_leave = memory().rss_mb;
    canvas.leave();
    pause(2000).await;
    let rss_after = memory().rss_mb;

    summarize(SummaryInput {
        canvas,
        recorder,
        cards,
        viewport,
        rss_idle,
        board_peak,
        rss_before_leave,
        rss_after,
        loaded,
        first_frame_ms,
        visible_at_load,
        target,
        deep_reached,
        card_mid_ms,
        card_deep_ms,
        selection: selection.len(),
        pile: pile.map(|(_, n, _)| n),
        peeks,
    })
}

struct SummaryInput<'a> {
    canvas: &'a TableCanvas,
    recorder: &'a Recorder,
    cards: usize,
    viewport: (f64, f64),
    rss_idle: f64,
    board_peak: f64,
    rss_before_leave: f64,
    rss_after: f64,
    loaded: bool,
    first_frame_ms: Option<f64>,
    visible_at_load: usize,
    target: CardId,
    deep_reached: bool,
    card_mid_ms: Option<f64>,
    card_deep_ms: Option<f64>,
    selection: usize,
    pile: Option<usize>,
    peeks: Vec<Value>,
}

fn summarize(input: SummaryInput<'_>) -> Value {
    let log = input.recorder.log.borrow();
    let stats = input.canvas.stats();
    let stats = stats.borrow();

    let mut per_phase = serde_json::Map::new();
    let mut all_work = Vec::new();
    let mut all_interval = Vec::new();
    for phase in ANIMATED {
        let mut work: Vec<f64> = log
            .frames
            .iter()
            .filter(|f| f.phase == phase)
            .map(|f| f.work_ms)
            .collect();
        let mut interval: Vec<f64> = log
            .frames
            .iter()
            .filter(|f| f.phase == phase)
            .filter_map(|f| f.interval_ms)
            .collect();
        let mut snapshot: Vec<f64> = log
            .frames
            .iter()
            .filter(|f| f.phase == phase)
            .map(|f| f.snapshot_ms)
            .collect();
        all_work.extend_from_slice(&work);
        all_interval.extend_from_slice(&interval);
        per_phase.insert(
            phase.to_string(),
            json!({
                "frame_work_ms": stats_of(&mut work),
                "frame_interval_ms": stats_of(&mut interval),
                "snapshot_ms": stats_of(&mut snapshot),
            }),
        );
    }
    let mut work_overall = all_work.clone();
    let overall_work = stats_of(&mut work_overall);
    let overall_interval = stats_of(&mut all_interval.clone());
    let long_intervals = all_interval.iter().filter(|&&v| v >= 50.0).count();
    let dropped = all_interval.iter().filter(|&&v| v > 1.5 * 16.667).count();
    let mut snap_100: Vec<f64> = log
        .frames
        .iter()
        .filter(|f| ANIMATED.contains(&f.phase) && (80..=120).contains(&f.visible))
        .map(|f| f.snapshot_ms)
        .collect();
    let snap_100_n = snap_100.len();

    let mut mid: Vec<f64> = stats
        .lod
        .iter()
        .filter(|e| e.to == Tier::Mid && e.from == Some(Tier::Thumb))
        .map(|e| e.ms)
        .collect();
    let mut deep: Vec<f64> = stats
        .lod
        .iter()
        .filter(|e| e.to == Tier::Deep && e.from == Some(Tier::Mid))
        .map(|e| e.ms)
        .collect();
    let mut deep_from_thumb: Vec<f64> = stats
        .lod
        .iter()
        .filter(|e| e.to == Tier::Deep && e.from == Some(Tier::Thumb))
        .map(|e| e.ms)
        .collect();
    let decode = |tier: Tier| {
        let mut v: Vec<f64> = stats
            .decode_ms
            .iter()
            .filter(|(t, _)| *t == tier)
            .map(|(_, ms)| *ms)
            .collect();
        stats_of(&mut v)
    };
    let stalls_animated: Vec<f64> = log
        .stalls
        .iter()
        .filter(|(p, _)| ANIMATED.contains(p))
        .map(|(_, ms)| round(*ms))
        .collect();
    let stalls_all: Vec<Value> = log
        .stalls
        .iter()
        .map(|(p, ms)| json!({"phase": p, "late_ms": round(*ms)}))
        .collect();

    let renderer = input
        .canvas
        .native()
        .and_then(|n| n.renderer())
        .map(|r| r.type_().name().to_string());
    let env = |k: &str| std::env::var(k).ok();
    let binary_mb = std::env::current_exe()
        .ok()
        .and_then(|p| std::fs::metadata(p).ok())
        .map(|m| round(m.len() as f64 / 1e6));
    let scale = input
        .canvas
        .native()
        .and_then(|n| n.surface())
        .map(|s| s.scale());
    let p95 = overall_work
        .get("p95")
        .and_then(Value::as_f64)
        .unwrap_or(f64::MAX);
    let max = overall_work
        .get("max")
        .and_then(Value::as_f64)
        .unwrap_or(f64::MAX);
    let snap_median = median(&mut snap_100);
    let mid_median = median(&mut mid.clone());
    let above_idle = input.board_peak - input.rss_idle;
    let back_within = input.rss_after - input.rss_idle;

    let gates = json!({
        "frame_p95_le_16_6": p95 <= 16.6,
        "no_stall_ge_50": stalls_animated.is_empty() && long_intervals == 0 && max < 50.0,
        "snapshot_median_le_2_5_at_100_visible": snap_median.is_some_and(|m| m <= 2.5),
        "lod_160_512_median_le_180": mid_median.is_some_and(|m| m <= 180.0),
        "rss_le_220_above_idle": above_idle <= 220.0,
        "rss_back_within_15_after_2s": back_within <= 15.0,
        "rss_above_idle_mb": round(above_idle),
        "rss_after_minus_idle_mb": round(back_within),
    });
    let script = json!({
        "pan_fit": "fit, then 5 s: one sine cycle of horizontal pan, amplitude half the fitted board width",
        "zoom_sweep": "5 s: zoom 25% -> 200% -> 25% (geometric) centred on the board centre",
        "pan_200": "5 s at 200%: 2400 screen px to the right from the board centre (480 px/s)",
        "zoom_400": "0.6 s ease-out from 200% to 400% centred on the card nearest the board centre; wait for its 1600 px tier",
        "pile": "at 50%: lasso grown until >= 20 cards (trimmed to 20), drag 600 px right over 1 s, drop on the card under the pointer (or nearest), move the pile 360 px over 1 s",
        "peek": "each large.txt image at 100% (centre crop at full resolution) then 400%, 0.4 s each",
        "left": "drop the board and every texture, malloc_trim, idle 2 s",
    });
    let session = json!({
        "cards": input.cards,
        "visible_at_load": input.visible_at_load,
        "loaded": input.loaded,
        "viewport": [input.viewport.0, input.viewport.1],
        "device_scale": scale,
        "lasso_selected": input.selection,
        "pile_members": input.pile,
        "texture_budget_mib": 208,
        "lanes": {"thumb_threads": 3, "lod_threads": 2, "nice": 10},
        "script": script,
    });
    let method = json!({
        "frame_ms": "GdkFrameClock before-paint -> after-paint on the main thread (update + layout + snapshot + GSK render submission), every frame of phases 2-5",
        "frame_interval_ms": "after-paint to after-paint while a scripted animation ran",
        "snapshot_ms": "Instant bracket inside TableCanvas::snapshot",
        "stalls": "100 ms main-loop probe ticking >= 50 ms late (as bench.rs) plus frame intervals >= 50 ms, phases 2-5",
        "lod_ms": "first frame a card wanted the tier -> first frame it was drawn at that tier (includes queueing behind other cards)",
        "rss": "/proc/self/status VmRSS sampled every 100 ms",
        "vram": "DRM fdinfo drm-memory-vram/gtt for this process (none under software rendering)",
        "renderer": renderer,
        "drm_driver": log.drm_driver,
        "GSK_RENDERER": env("GSK_RENDERER"),
        "LIBGL_ALWAYS_SOFTWARE": env("LIBGL_ALWAYS_SOFTWARE"),
        "GDK_BACKEND": env("GDK_BACKEND"),
        "WAYLAND_DISPLAY": env("WAYLAND_DISPLAY"),
    });
    let lod_detail = json!({
        "160_512": stats_of(&mut mid),
        "512_1600": stats_of(&mut deep),
        "160_1600": stats_of(&mut deep_from_thumb),
        "decode_ms_160": decode(Tier::Thumb),
        "decode_ms_512": decode(Tier::Mid),
        "decode_ms_1600": decode(Tier::Deep),
        "phase4_card": input.target,
        "phase4_card_160_512_ms": input.card_mid_ms,
        "phase4_card_512_1600_ms": input.card_deep_ms,
        "phase4_1600_reached": input.deep_reached,
    });
    let stalls_detail = json!({
        "mainloop_probe_during_phases_2_5": stalls_animated,
        "frame_intervals_ge_50ms_during_phases_2_5": long_intervals,
        "mainloop_probe_all": stalls_all,
    });
    let phase_peaks: serde_json::Map<String, Value> = log
        .phase_peaks
        .iter()
        .map(|(p, v)| (p.to_string(), json!(round(*v))))
        .collect();
    let mut out = json!({
        "spike": "gtk",
        "first_frame_ms": input.first_frame_ms.map(round),
        "frame_ms_p50": overall_work.get("p50"),
        "frame_ms_p95": overall_work.get("p95"),
        "frame_ms_max": overall_work.get("max"),
        "frame_ms_by_phase": per_phase,
        "frame_interval_ms": overall_interval,
        "dropped_frames": dropped,
        "stalls_50ms": stalls_animated.len() + long_intervals,
        "stalls_detail": stalls_detail,
        "snapshot_ms_median_100_visible": snap_median,
        "snapshot_frames_80_120_visible": snap_100_n,
        "lod_160_512_ms_median": mid_median,
        "lod_512_1600_ms_median": median(&mut deep.clone()),
        "lod_detail": lod_detail,
    });
    let rest = json!({
        "peek_ms": input.peeks,
        "rss_idle_mb": round(input.rss_idle),
        "rss_peak_mb": round(input.board_peak),
        "rss_peak_with_peek_mb": round(log.peak_rss),
        "rss_peak_by_phase_mb": phase_peaks,
        "rss_before_leave_mb": round(input.rss_before_leave),
        "rss_after_exit_2s_mb": round(input.rss_after),
        "vram_peak_mb": (log.peak_vram > 0.0).then(|| round(log.peak_vram)),
        "gtt_peak_mb": (log.peak_gtt > 0.0).then(|| round(log.peak_gtt)),
        "build_release_s": Value::Null,
        "binary_mb": binary_mb,
        "gates": gates,
        "session": session,
        "method": method,
        "notes": Value::Null,
    });
    if let (Some(out), Value::Object(rest)) = (out.as_object_mut(), rest) {
        out.extend(rest);
    }
    out
}

fn write_result(config: &Config, mut result: Value) {
    let name = std::env::var("SHARPR_CANVAS_SPIKE_RESULT").unwrap_or_else(|_| "result.json".into());
    // Fold in build numbers measured outside the app, if given.
    if let Some(extra) = std::fs::read_to_string(config.out.join("build.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
    {
        if let (Some(result), Some(extra)) = (result.as_object_mut(), extra.as_object()) {
            for (k, v) in extra {
                result.insert(k.clone(), v.clone());
            }
        }
    }
    let path = config.out.join(name);
    let _ = std::fs::write(
        &path,
        serde_json::to_string_pretty(&result).unwrap_or_default(),
    );
    crate::bench_event!(
        "spike.result",
        json!({ "path": path.display().to_string() })
    );
}

// ---------------------------------------------------------------------------
// Screenshots
// ---------------------------------------------------------------------------

fn save_png(canvas: &TableCanvas, path: &Path) {
    let (w, h) = (canvas.width(), canvas.height());
    let paintable = gtk4::WidgetPaintable::new(Some(canvas));
    let snapshot = gtk4::Snapshot::new();
    paintable.snapshot(&snapshot, f64::from(w), f64::from(h));
    let Some(node) = snapshot.to_node() else {
        return;
    };
    let Some(renderer) = canvas.native().and_then(|n| n.renderer()) else {
        return;
    };
    let texture = renderer.render_texture(
        &node,
        Some(&graphene::Rect::new(0.0, 0.0, w as f32, h as f32)),
    );
    let _ = texture.save_to_png(path);
}

async fn shots(canvas: &TableCanvas, config: &Config, sources: Vec<CardSource>) {
    until(Duration::from_secs(10), || canvas.width() > 0).await;
    let (w, h) = (f64::from(canvas.width()), f64::from(canvas.height()));
    canvas.load(sources, None);
    let stats = canvas.stats();
    until(Duration::from_secs(60), || {
        let s = stats.borrow();
        s.visible > 0 && s.textured == s.visible
    })
    .await;
    pause(500).await;
    save_png(canvas, &config.out.join("shot-1-fit.png"));

    // A pile of four, seen at 200%.
    let center = canvas
        .with_board(|b| b.bounds().center())
        .unwrap_or_default();
    canvas.set_camera(Camera::centered_on(center, 0.5, (w, h)));
    pause(200).await;
    let ids = canvas
        .with_board(|b| {
            let first = b.nearest(center)?;
            let mut ids = vec![first];
            let mut at = first;
            for _ in 0..3 {
                at = b.neighbor(at, crate::table::board::Direction::Right)?;
                ids.push(at);
            }
            b.checkpoint_named("Group");
            b.group(&ids)?;
            b.selection = ids[1..2].iter().copied().collect();
            Some(ids)
        })
        .flatten()
        .unwrap_or_default();
    if let Some(&first) = ids.first() {
        let frame = canvas
            .with_board(|b| b.card(first).pile.and_then(|p| b.pile(p)).map(|p| p.frame))
            .flatten()
            .unwrap_or_default();
        let at = (frame.x + frame.w * 0.35, frame.y + frame.h * 0.5);
        canvas.set_camera(Camera::centered_on(at, 2.0, (w, h)));
    }
    until(Duration::from_secs(20), || {
        let s = stats.borrow();
        s.lod.iter().filter(|e| e.to == Tier::Mid).count() >= 3
    })
    .await;
    pause(1500).await;
    save_png(canvas, &config.out.join("shot-2-200-pile.png"));

    if let Some(path) = read_list(&config.large).into_iter().next() {
        canvas.peek(path, 4.0);
        until(Duration::from_secs(60), || stats.borrow().peek_shown).await;
        pause(300).await;
        save_png(canvas, &config.out.join("shot-3-peek-400.png"));
        canvas.close_peek();
    }
}
