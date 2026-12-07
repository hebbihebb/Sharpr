//! Scripted sessions for performance baselines (Work Order item 41), run by
//! `tools/baseline.py`.
//!
//! Compiled only with `--features bench-script`, so it is in no shipped build,
//! and it does nothing unless `SHARPR_BENCH_SCRIPT` names a script. It refuses
//! to run against the user's own data directories. The steps only browse and
//! search; none can write to a library.
//!
//! Each step goes through the entry points the interface itself uses, and
//! times are written to the bench log as `script.*` events.
use super::*;
use crate::ui::filmstrip::FilmstripPane;
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::Duration;

/// How often a waiting step looks again. Bounds the error of a measured time.
const POLL: Duration = Duration::from_millis(4);
const TIMEOUT: Duration = Duration::from_secs(60);
/// A visible row still blank after this long with no other row filling is
/// counted as blank: nothing is going to fill it without more input.
const BLANK_AFTER: Duration = Duration::from_secs(3);

#[derive(Deserialize)]
#[serde(tag = "do", rename_all = "snake_case")]
enum Step {
    /// Waits for the folder opened at startup to be shown.
    Startup,
    /// Waits until background indexing is finished (`idle`) or running
    /// (`active`).
    WaitIndexing {
        state: String,
        timeout_s: u64,
    },
    /// Opens a folder as choosing it in the sidebar does, then rests for
    /// `settle_ms` so the next step does not overlap its preloading.
    Open {
        label: String,
        folder: PathBuf,
        settle_ms: u64,
    },
    /// Moves the filmstrip to each fraction of its length in turn.
    Jumps {
        label: String,
        fractions: Vec<f64>,
    },
    /// Scrolls the filmstrip steadily, then waits for the rows it stops on.
    Fling {
        label: String,
        pixels_per_tick: f64,
        ticks: u32,
        tick_ms: u64,
    },
    /// Opens folders one after another without waiting for any but the last.
    Switch {
        label: String,
        folders: Vec<PathBuf>,
        interval_ms: u64,
    },
    /// Presses Alt+Right, waiting for each image to be drawn.
    #[serde(rename = "step")]
    Walk {
        label: String,
        count: u32,
        pause_ms: u64,
    },
    /// Presses Alt+Right repeatedly, then waits for the last image only.
    Burst {
        label: String,
        count: u32,
        interval_ms: u64,
    },
    /// Types a query into the search box, then closes the search.
    Search {
        label: String,
        query: String,
        whole_library: bool,
    },
    Pause {
        ms: u64,
    },
}

/// Starts the script named by `SHARPR_BENCH_SCRIPT`, if any.
pub(crate) fn start(window: &SharprWindow) {
    let Some(path) = std::env::var_os("SHARPR_BENCH_SCRIPT") else {
        return;
    };
    let steps = isolated().and_then(|()| {
        let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
        serde_json::from_str::<Vec<Step>>(&text).map_err(|e| e.to_string())
    });
    let window = window.clone();
    glib::MainContext::default().spawn_local(async move {
        match steps {
            Ok(steps) => {
                for (number, step) in steps.into_iter().enumerate() {
                    run(&window, number, step).await;
                }
                crate::bench_event!(
                    "script.done",
                    json!({
                        "peak_rss_kb": peak_rss_kb(),
                        "indexing": indexing(&window),
                    }),
                );
            }
            Err(error) => crate::bench_error!("script.refused", json!({ "error": error })),
        }
        // Let the bench writer thread drain before the process ends.
        glib::timeout_future(Duration::from_millis(500)).await;
        window.close();
    });
}

/// The XDG directories must all be set, and none may be the user's own.
fn isolated() -> Result<(), String> {
    let home = std::env::var_os("HOME").ok_or("HOME is not set")?;
    for (variable, default) in [
        ("XDG_DATA_HOME", ".local/share"),
        ("XDG_CONFIG_HOME", ".config"),
        ("XDG_CACHE_HOME", ".cache"),
    ] {
        let value = std::env::var_os(variable)
            .map(PathBuf::from)
            .ok_or_else(|| format!("{variable} is not set"))?;
        if value == Path::new(&home).join(default) {
            return Err(format!("{variable} is the real one"));
        }
    }
    if std::env::var("GSETTINGS_BACKEND").as_deref() == Ok("dconf")
        || std::env::var_os("GSETTINGS_BACKEND").is_none()
    {
        return Err("GSETTINGS_BACKEND must not be the real settings".into());
    }
    Ok(())
}

async fn run(window: &SharprWindow, number: usize, step: Step) {
    match step {
        Step::Startup => {
            input(number, "startup", "startup", json!({}));
            let ok = wait_until(|| viewer_shown(window).is_some()).await;
            next_paint(window).await;
            crate::bench_event!("script.viewer", json!({ "id": number, "ok": ok }));
            visible_filled(window, number, None).await;
        }
        Step::WaitIndexing { state, timeout_s } => {
            let deadline = Instant::now() + Duration::from_secs(timeout_s);
            let mut reached = false;
            while !reached && Instant::now() < deadline {
                reached = match state.as_str() {
                    "idle" => indexing_idle(window),
                    _ => indexing_active(window),
                };
                glib::timeout_future(Duration::from_millis(200)).await;
            }
            crate::bench_event!(
                "script.indexing",
                json!({ "wanted": state, "reached": reached, "now": indexing(window) }),
            );
        }
        Step::Open {
            label,
            folder,
            settle_ms,
        } => {
            input(number, &label, "open", json!({ "folder": folder }));
            open(window, &folder);
            let ok = wait_until(|| {
                viewer_shown(window).is_some_and(|p| p.parent() == Some(folder.as_path()))
            })
            .await;
            next_paint(window).await;
            crate::bench_event!("script.viewer", json!({ "id": number, "ok": ok }));
            visible_filled(window, number, Some(&folder)).await;
            glib::timeout_future(Duration::from_millis(settle_ms)).await;
        }
        Step::Jumps { label, fractions } => {
            let Some(filmstrip) = window.imp().filmstrip.borrow().clone() else {
                return;
            };
            for (jump, fraction) in fractions.into_iter().enumerate() {
                // One id per jump keeps their rows apart in the log.
                let id = number * 1000 + jump;
                let adjustment = filmstrip.imp().scroll.vadjustment();
                input(id, &label, "jump", json!({}));
                adjustment.set_value(fraction * (adjustment.upper() - adjustment.page_size()));
                next_paint(window).await;
                visible_filled(window, id, None).await;
                glib::timeout_future(Duration::from_millis(100)).await;
            }
        }
        Step::Fling {
            label,
            pixels_per_tick,
            ticks,
            tick_ms,
        } => {
            let Some(filmstrip) = window.imp().filmstrip.borrow().clone() else {
                return;
            };
            let adjustment = filmstrip.imp().scroll.vadjustment();
            adjustment.set_value(0.0);
            glib::timeout_future(Duration::from_millis(500)).await;
            for _ in 0..ticks {
                adjustment.set_value(adjustment.value() + pixels_per_tick);
                glib::timeout_future(Duration::from_millis(tick_ms)).await;
            }
            // Timed from the moment the scrolling stops.
            input(number, &label, "fling", json!({}));
            next_paint(window).await;
            visible_filled(window, number, None).await;
        }
        Step::Switch {
            label,
            folders,
            interval_ms,
        } => {
            let Some((last, passed)) = folders.split_last() else {
                return;
            };
            for folder in passed {
                open(window, folder);
                glib::timeout_future(Duration::from_millis(interval_ms)).await;
            }
            input(number, &label, "switch", json!({ "folder": last }));
            open(window, last);
            let ok = wait_until(|| {
                viewer_shown(window).is_some_and(|p| p.parent() == Some(last.as_path()))
            })
            .await;
            next_paint(window).await;
            crate::bench_event!("script.viewer", json!({ "id": number, "ok": ok }));
            visible_filled(window, number, Some(last)).await;
            glib::timeout_future(Duration::from_millis(1000)).await;
        }
        Step::Walk {
            label,
            count,
            pause_ms,
        } => {
            select_first(window).await;
            for press in 0..count {
                let before = current_path(window);
                let started = Instant::now();
                if !press_next(window) {
                    break;
                }
                let ok =
                    wait_until(|| current_path(window) != before && viewer_shown(window).is_some())
                        .await;
                next_paint(window).await;
                measure(&label, "step", started, ok, json!({ "press": press }));
                glib::timeout_future(Duration::from_millis(pause_ms)).await;
            }
        }
        Step::Burst {
            label,
            count,
            interval_ms,
        } => {
            select_first(window).await;
            let mut started = Instant::now();
            for press in 0..count {
                if press > 0 {
                    glib::timeout_future(Duration::from_millis(interval_ms)).await;
                }
                started = Instant::now();
                press_next(window);
            }
            let ok = wait_until(|| viewer_shown(window).is_some()).await;
            next_paint(window).await;
            measure(&label, "burst", started, ok, json!({}));
            glib::timeout_future(Duration::from_millis(500)).await;
        }
        Step::Search {
            label,
            query,
            whole_library,
        } => {
            window.show_inline_search();
            let entry = window.imp().inline_search_entry.borrow().clone();
            let all = window.imp().search_whole_library.borrow().clone();
            let (Some(entry), Some(all)) = (entry, all) else {
                return;
            };
            all.set_active(whole_library);
            glib::timeout_future(Duration::from_millis(500)).await;
            // Applying results retires the current thumbnail generation.
            let generation = thumbnail_generation(window);
            input(number, &label, "search", json!({ "query": query }));
            let started = Instant::now();
            entry.set_text(&query);
            let ok = wait_until(|| thumbnail_generation(window) != generation).await;
            next_paint(window).await;
            let results = window.imp().state.borrow().library.image_count();
            measure(
                &label,
                "search",
                started,
                ok,
                json!({ "results": results, "indexing": indexing(window) }),
            );
            if results > 0 {
                visible_filled(window, number, None).await;
            }
            glib::timeout_future(Duration::from_millis(500)).await;
            window.close_browse_search();
            glib::timeout_future(Duration::from_millis(1000)).await;
        }
        Step::Pause { ms } => glib::timeout_future(Duration::from_millis(ms)).await,
    }
}

fn input(id: usize, label: &str, kind: &str, extra: Value) {
    crate::bench_event!(
        "script.input",
        json!({ "id": id, "label": label, "kind": kind, "extra": extra }),
    );
}

fn measure(label: &str, kind: &str, started: Instant, ok: bool, extra: Value) {
    let ms = started.elapsed().as_secs_f64() * 1000.0;
    crate::bench_event!(
        "script.measure",
        json!({ "label": label, "kind": kind, "ms": ms, "ok": ok, "extra": extra }),
    );
}

async fn wait_until(mut condition: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + TIMEOUT;
    while !condition() {
        if Instant::now() > deadline {
            return false;
        }
        glib::timeout_future(POLL).await;
    }
    true
}

/// Waits until the window has painted once more.
async fn next_paint(window: &SharprWindow) {
    let Some(clock) = window.frame_clock() else {
        return;
    };
    let (tx, rx) = async_channel::bounded::<()>(1);
    let late = tx.clone();
    let handler = clock.connect_after_paint(move |_| {
        let _ = tx.try_send(());
    });
    // A compositor that draws no frame must not hang the session.
    let guard = glib::MainContext::default().spawn_local(async move {
        glib::timeout_future(Duration::from_secs(1)).await;
        let _ = late.try_send(());
    });
    window.queue_draw();
    let _ = rx.recv().await;
    guard.abort();
    clock.disconnect(handler);
}

fn open(window: &SharprWindow, folder: &Path) {
    let open = window.imp().open_folder_cb.borrow().clone();
    if let Some(open) = open {
        open(folder.to_path_buf());
    }
}

fn current_path(window: &SharprWindow) -> Option<PathBuf> {
    window.imp_viewer()?.current_path()
}

/// The viewer's image once its pixels, or its error, are on the widget.
fn viewer_shown(window: &SharprWindow) -> Option<PathBuf> {
    let viewer = window.imp_viewer()?;
    let shown = viewer.imp().picture.paintable().is_some() || viewer.imp().error_label.is_visible();
    viewer.current_path().filter(|_| shown)
}

/// A filmstrip row on screen, and how many of its pixels are.
struct Row {
    path: PathBuf,
    shown_px: f32,
    height_px: f32,
}

fn visible_rows(filmstrip: &FilmstripPane) -> Vec<Row> {
    fn walk(widget: &gtk4::Widget, view: &gtk4::ScrolledWindow, rows: &mut Vec<Row>) {
        if !widget.is_mapped() {
            return;
        }
        // SAFETY: the filmstrip stores a PathBuf under this key and nothing
        // else; the value is copied while the widget is alive.
        let path = unsafe {
            widget
                .data::<PathBuf>("fs-path")
                .map(|p| p.as_ref().clone())
        };
        if let Some(path) = path {
            if let Some(bounds) = widget.compute_bounds(view) {
                let top = bounds.y().max(0.0);
                let bottom = (bounds.y() + bounds.height()).min(view.height() as f32);
                if bottom > top {
                    rows.push(Row {
                        path,
                        shown_px: bottom - top,
                        height_px: bounds.height(),
                    });
                }
            }
            return;
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            walk(&current, view, rows);
            child = current.next_sibling();
        }
    }
    let mut rows = Vec::new();
    walk(
        filmstrip.imp().list_view.upcast_ref(),
        &filmstrip.imp().scroll,
        &mut rows,
    );
    rows
}

/// Waits until every row on screen (all under `folder`, when given) has its
/// thumbnail or has failed, and logs the rows. Rows nothing fills are logged
/// as blank, with the time the last of the others filled.
async fn visible_filled(window: &SharprWindow, id: usize, folder: Option<&Path>) {
    let Some(filmstrip) = window.imp().filmstrip.borrow().clone() else {
        return;
    };
    let started = Instant::now();
    let mut changed = started;
    let mut rows = Vec::new();
    let mut blank = Vec::new();
    let mut filled_count = 0;
    let ok = loop {
        rows.clear();
        blank.clear();
        if let Ok(state) = window.imp().state.try_borrow() {
            for row in visible_rows(&filmstrip) {
                let right_folder = folder.is_none_or(|folder| row.path.parent() == Some(folder));
                let filled = right_folder
                    && state
                        .library
                        .entry_for_path(&row.path)
                        .is_some_and(|e| e.thumbnail().is_some() || e.thumbnail_failed());
                if !filled {
                    blank.push(json!({
                        "path": row.path.display().to_string(),
                        "shown_px": row.shown_px,
                        "height_px": row.height_px,
                    }));
                }
                rows.push(row.path.display().to_string());
            }
        }
        if !rows.is_empty() && blank.is_empty() {
            break true;
        }
        let now_filled = rows.len() - blank.len();
        if now_filled != filled_count {
            filled_count = now_filled;
            changed = Instant::now();
        }
        if (filled_count > 0 && changed.elapsed() > BLANK_AFTER) || started.elapsed() > TIMEOUT {
            break false;
        }
        glib::timeout_future(POLL).await;
    };
    let waited = if ok {
        started.elapsed()
    } else {
        changed.duration_since(started)
    };
    crate::bench_event!(
        "script.visible",
        json!({
            "id": id,
            "ok": ok,
            "waited_ms": waited.as_millis(),
            "paths": rows,
            "blank": blank,
        }),
    );
}

async fn select_first(window: &SharprWindow) {
    let filmstrip = window.imp().filmstrip.borrow().clone();
    if let Some(filmstrip) = filmstrip {
        filmstrip.navigate_to(0);
    }
    glib::timeout_future(Duration::from_millis(200)).await;
    wait_until(|| viewer_shown(window).is_some()).await;
    glib::timeout_future(Duration::from_millis(500)).await;
}

/// Runs the window's own Alt+Right shortcut.
fn press_next(window: &SharprWindow) -> bool {
    let Some(expected) = gtk4::ShortcutTrigger::parse_string("<Alt>Right") else {
        return false;
    };
    let expected = expected.to_str();
    let controllers = window.observe_controllers();
    for i in 0..controllers.n_items() {
        let Some(controller) = controllers
            .item(i)
            .and_downcast::<gtk4::ShortcutController>()
        else {
            continue;
        };
        for j in 0..controller.n_items() {
            let Some(shortcut) = controller.item(j).and_downcast::<gtk4::Shortcut>() else {
                continue;
            };
            if shortcut.trigger().is_some_and(|t| t.to_str() == expected) {
                return shortcut.action().is_some_and(|action| {
                    action.activate(
                        gtk4::ShortcutActionFlags::empty(),
                        window,
                        shortcut.arguments().as_ref(),
                    )
                });
            }
        }
    }
    false
}

fn thumbnail_generation(window: &SharprWindow) -> u64 {
    window
        .imp()
        .thumbnail_worker
        .borrow()
        .as_ref()
        .map_or(0, |worker| worker.current_generation())
}

/// Background indexing as it stands, for the log.
fn indexing(window: &SharprWindow) -> Value {
    use crate::visual_search::index::Status;
    let visual = match window.visual_search_status() {
        None => "none".to_string(),
        Some(Status::Waiting) => "waiting".into(),
        Some(Status::Unavailable(why)) => format!("unavailable: {why}"),
        Some(Status::Indexing(c)) => format!("indexing {}/{}", c.indexed, c.images),
        Some(Status::Done(c)) => format!("done {}/{}", c.indexed, c.images),
        Some(Status::Failed(why)) => format!("failed: {why}"),
    };
    let detail = window
        .detail_progress()
        .map(|p| json!({ "running": p.running, "measured": p.measured, "images": p.images }));
    json!({ "visual": visual, "detail": detail })
}

fn indexing_idle(window: &SharprWindow) -> bool {
    use crate::visual_search::index::Status;
    let visual_over = matches!(
        window.visual_search_status(),
        Some(Status::Done(_) | Status::Unavailable(_) | Status::Failed(_))
    );
    // `images` is zero until the first detail pass has reported.
    let detail_over = window
        .detail_progress()
        .is_some_and(|p| !p.running && p.images > 0);
    visual_over && detail_over
}

fn indexing_active(window: &SharprWindow) -> bool {
    use crate::visual_search::index::Status;
    matches!(window.visual_search_status(), Some(Status::Indexing(_)))
        && window.detail_progress().is_some_and(|p| p.running)
}

fn peak_rss_kb() -> Option<u64> {
    std::fs::read_to_string("/proc/self/status")
        .ok()?
        .lines()
        .find_map(|line| line.strip_prefix("VmHWM:"))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}
