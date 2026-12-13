//! The Library Overview: how big the library is and what its indexes hold
//! (`ROADMAP.md` Phase 5). Statistics are gathered on a worker when the
//! sheet opens and every 30 seconds while it stays open; the visual-search
//! and real-detail figures update every second.

use std::cell::Cell;
use std::rc::Rc;

use gtk4::glib;
use gtk4::prelude::*;

use crate::library_overview::LibraryStats;
use crate::ui::sheet_host::Sheet;
use crate::ui::sheets::{self, bytes, Section, Tone};
use crate::ui::window::SharprWindow;
use crate::visual_search::index::{Coverage, Status};

pub const NAME: &str = "library-overview";

/// How often the open Overview counts again. Tests don't wait that long.
const RECOUNT_SECONDS: u32 = if cfg!(test) { 1 } else { 30 };

/// `12345` → `12,345`.
pub fn count(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// `754 s` → `about 13 minutes`.
pub fn duration(d: std::time::Duration) -> String {
    let minutes = d.as_secs().div_ceil(60);
    if minutes < 2 {
        "about a minute".into()
    } else if minutes < 90 {
        format!("about {minutes} minutes")
    } else {
        format!("about {:.1} hours", minutes as f64 / 60.0)
    }
}

fn images(n: usize) -> String {
    format!("{} {}", count(n), if n == 1 { "image" } else { "images" })
}

pub fn present(window: &SharprWindow) {
    let (root, body, _) = sheets::scrollable_sheet(window, "Library Overview", 580, 480);

    let (roots, disabled, library_id) = {
        let state = window.app_state();
        let st = state.borrow();
        (
            st.settings.library_roots(),
            st.disabled_folders.clone(),
            st.settings.active_library_id.clone(),
        )
    };

    let roots_shown = roots
        .iter()
        .map(|r| r.display().to_string())
        .collect::<Vec<_>>()
        .join("\n");
    let library = Section::new(
        Some("Library"),
        (!roots_shown.is_empty()).then_some(roots_shown.as_str()),
        None::<&gtk4::Widget>,
    );
    let (size_box, size_val) = sheets::property_row("Images", None::<&gtk4::Widget>);
    let (formats_box, formats_val) = sheets::property_row("Formats", None::<&gtk4::Widget>);
    let (below_box, below_val) = sheets::property_row("Below 4K", None::<&gtk4::Widget>);
    let (disabled_box, disabled_val) =
        sheets::property_row("Disabled Folders", None::<&gtk4::Widget>);
    for r in [&size_box, &formats_box, &below_box, &disabled_box] {
        library.add(r);
    }
    body.append(&library.root);

    let identity = Section::new(
        Some("File Identity"),
        Some("Fingerprints let buckets follow images that are moved or renamed outside Sharpr."),
        None::<&gtk4::Widget>,
    );
    let (fp_box, fp_val) = sheets::property_row("Fingerprinted", None::<&gtk4::Widget>);
    let (copies_box, copies_val) = sheets::property_row("Exact Copies", None::<&gtk4::Widget>);
    identity.add(&fp_box);
    identity.add(&copies_box);
    body.append(&identity.root);

    let visual = Section::new(Some("Visual Search"), None, None::<&gtk4::Widget>);
    let (cov_box, cov_val) = sheets::property_row("Indexed", None::<&gtk4::Widget>);
    let (act_box, act_val) = sheets::property_row("Indexing", None::<&gtk4::Widget>);
    let open_button = sheets::flat_btn("Open Folder", None);
    open_button.connect_clicked(|_| {
        let dir = crate::visual_search::files::model_dir();
        let _ = std::fs::create_dir_all(&dir);
        let uri = gio::File::for_path(&dir).uri();
        let _ = gio::AppInfo::launch_default_for_uri(&uri, gio::AppLaunchContext::NONE);
    });
    let (model_box, model_val) = sheets::property_row("Model", Some(&open_button));
    model_val.set_text(&format!(
        "EmbeddingGemma 2 · {}",
        crate::visual_search::files::model_dir().display()
    ));

    let rebuild_button = gtk4::Button::with_label("Rebuild…");
    rebuild_button.set_valign(gtk4::Align::Center);
    rebuild_button.add_css_class("destructive-action");
    {
        let window = window.downgrade();
        rebuild_button.connect_clicked(move |_| {
            if let Some(window) = window.upgrade() {
                confirm_rebuild(&window);
            }
        });
    }
    let (file_box, file_val) = sheets::property_row("Index File", Some(&rebuild_button));
    for r in [&cov_box, &act_box, &model_box, &file_box] {
        visual.add(r);
    }
    body.append(&visual.root);

    let detail = Section::new(Some("Real Detail"), None, None::<&gtk4::Widget>);
    let (detail_box, detail_val) = sheets::property_row("Measured", None::<&gtk4::Widget>);
    detail.add(&detail_box);
    body.append(&detail.root);

    let alive = Rc::new(Cell::new(true));

    let refresh_detail = {
        let window = window.downgrade();
        let detail_val = detail_val.clone();
        move || {
            let Some(window) = window.upgrade() else {
                return;
            };
            let progress = window.detail_progress();
            let text = match progress {
                None => "Not started".to_string(),
                Some(p) if p.images == 0 => "Waiting for fingerprints".to_string(),
                Some(p) => {
                    let mut text = format!("{} of {}", count(p.measured), images(p.images));
                    if p.running {
                        text.push_str(" · measuring");
                        if let Some(rate) = p.per_second {
                            text.push_str(&format!(" · {rate:.1} images/s"));
                        }
                    }
                    text
                }
            };
            detail_val.set_text(&text);
        }
    };
    refresh_detail();
    {
        let alive = alive.clone();
        glib::timeout_add_seconds_local(1, move || {
            if !alive.get() {
                return glib::ControlFlow::Break;
            }
            refresh_detail();
            glib::ControlFlow::Continue
        });
    }

    let buckets = Section::new(Some("Buckets"), None, None::<&gtk4::Widget>);
    let (buckets_box, buckets_val) = sheets::property_row("Buckets", None::<&gtk4::Widget>);
    let (missing_box, missing_val) = sheets::property_row("Can't Be Found", None::<&gtk4::Widget>);
    buckets.add(&buckets_box);
    buckets.add(&missing_box);
    body.append(&buckets.root);

    let stats_vals = [
        size_val.clone(),
        formats_val.clone(),
        below_val.clone(),
        disabled_val.clone(),
        fp_val.clone(),
        copies_val.clone(),
        file_val.clone(),
        buckets_val.clone(),
        missing_val.clone(),
    ];
    let fill_stats = move |stats: &LibraryStats| {
        size_val.set_text(&format!(
            "{} · {}",
            images(stats.images),
            bytes(stats.bytes)
        ));
        let formats: Vec<String> = stats
            .formats
            .iter()
            .map(|(format, n)| format!("{format} {}", count(*n)))
            .collect();
        formats_val.set_text(&if formats.is_empty() {
            "None".into()
        } else {
            formats.join(" · ")
        });
        let mut below = images(stats.below_4k);
        if stats.size_unknown > 0 {
            below.push_str(&format!(
                " · sizes of {} not read yet",
                count(stats.size_unknown)
            ));
        }
        below_val.set_text(&below);
        disabled_val.set_text(&if stats.disabled.is_empty() {
            "None".into()
        } else {
            stats
                .disabled
                .iter()
                .map(|(folder, n)| {
                    let name = folder
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| folder.display().to_string());
                    format!("{name} ({})", images(*n))
                })
                .collect::<Vec<_>>()
                .join(" · ")
        });
        fp_val.set_text(&format!(
            "{} of {}",
            count(stats.fingerprinted),
            images(stats.images)
        ));
        copies_val.set_text(&if stats.copy_groups == 0 {
            "None".into()
        } else {
            format!(
                "{} {} of identical files ({} extra)",
                count(stats.copy_groups),
                if stats.copy_groups == 1 {
                    "group"
                } else {
                    "groups"
                },
                count(stats.extra_copies)
            )
        });
        file_val.set_text(&match stats.vector_file_bytes {
            Some(n) => format!("{} · safe to delete; it rebuilds", bytes(n)),
            None => "Not created yet".into(),
        });
        buckets_val.set_text(&format!(
            "{} {} · {} in them",
            count(stats.buckets),
            if stats.buckets == 1 {
                "bucket"
            } else {
                "buckets"
            },
            images(stats.bucket_images)
        ));
        missing_val.set_text(&if stats.bucket_missing == 0 {
            "None".into()
        } else {
            format!(
                "{} · kept until a complete scan can safely establish loss; trash, unavailable locations and uncertain scans retain membership",
                images(stats.bucket_missing)
            )
        });
    };

    let library = Rc::new(library);
    let index = window.app_state().borrow().library_index.clone();
    if let (false, Some(index)) = (roots.is_empty(), index) {
        let counting = Rc::new(Cell::new(false));
        let gather = {
            let alive = alive.clone();
            let library = library.clone();
            let fill_stats = Rc::new(fill_stats);
            move || {
                if counting.replace(true) {
                    return;
                }
                let (tx, rx) = async_channel::bounded(1);
                let vector_file = crate::visual_search::store::default_path();
                let (index, roots, disabled, library_id) = (
                    index.clone(),
                    roots.clone(),
                    disabled.clone(),
                    library_id.clone(),
                );
                std::thread::spawn(move || {
                    let _ = tx.send_blocking(crate::library_overview::gather(
                        &index,
                        &roots,
                        &disabled,
                        library_id.as_deref(),
                        &vector_file,
                    ));
                });
                let (alive, library, fill_stats, stats_vals, roots_shown, counting) = (
                    alive.clone(),
                    library.clone(),
                    fill_stats.clone(),
                    stats_vals.clone(),
                    roots_shown.clone(),
                    counting.clone(),
                );
                glib::MainContext::default().spawn_local(async move {
                    let result = rx.recv().await;
                    counting.set(false);
                    let Ok(result) = result else { return };
                    if !alive.get() {
                        return;
                    }
                    match result {
                        Ok(stats) => {
                            fill_stats(&stats);
                            let time = glib::DateTime::now_local()
                                .and_then(|now| now.format("%H:%M"))
                                .map(|t| t.to_string())
                                .unwrap_or_default();
                            library.set_description(&format!(
                                "{roots_shown}\nCounted at {time}; counted again every 30 seconds"
                            ));
                        }
                        Err(error) => {
                            crate::bench_warn!(
                                "library_overview.fail",
                                serde_json::json!({"error": error})
                            );
                            for val in &stats_vals {
                                val.set_text(&format!("Couldn't be counted: {error}"));
                            }
                        }
                    }
                });
            }
        };
        gather();
        let alive = alive.clone();
        glib::timeout_add_seconds_local(RECOUNT_SECONDS, move || {
            if !alive.get() {
                return glib::ControlFlow::Break;
            }
            gather();
            glib::ControlFlow::Continue
        });
    }

    let refresh_visual = {
        let window = window.downgrade();
        let cov_val = cov_val.clone();
        let act_val = act_val.clone();
        move || {
            let Some(window) = window.upgrade() else {
                return;
            };
            let failed = |c: Coverage| {
                let mut text = String::new();
                if c.failed > 0 {
                    text.push_str(&format!(" · {} couldn't be read", count(c.failed)));
                }
                if c.unsupported > 0 {
                    text.push_str(&format!(
                        " · {} AVIF or HEIC need glycin's HEIF loader (the glycin-loaders package)",
                        count(c.unsupported)
                    ));
                }
                text
            };
            let (coverage, activity) = match window.visual_search_status() {
                None | Some(Status::Waiting) => (
                    "Waiting for fingerprints".to_string(),
                    "Not started".to_string(),
                ),
                Some(Status::Unavailable(message)) => ("Not available".to_string(), message),
                Some(Status::Failed(error)) => (
                    "Stopped".to_string(),
                    format!("{error}. It tries again after the next fingerprint pass"),
                ),
                Some(Status::Indexing(c)) => {
                    let pace = window.visual_search_pace();
                    let mut activity = format!(
                        "Running on {}",
                        window
                            .visual_search_device()
                            .unwrap_or_else(|| "the processor".into())
                    );
                    if let (Some(rate), Some(left)) = (pace.per_second, pace.remaining) {
                        activity
                            .push_str(&format!(" · {rate:.1} images/s · {} left", duration(left)));
                    }
                    (
                        format!("{} of {}{}", count(c.indexed), images(c.images), failed(c)),
                        activity,
                    )
                }
                Some(Status::Done(c)) => {
                    let pace = window.visual_search_pace();
                    let finished = pace
                        .last_finished
                        .map(|t| {
                            let ago = t.elapsed().unwrap_or_default();
                            if ago.as_secs() < 60 {
                                " · last pass finished just now".to_string()
                            } else {
                                format!(
                                    " · last pass finished {} ago",
                                    duration(ago).trim_start_matches("about ")
                                )
                            }
                        })
                        .unwrap_or_default();
                    (
                        format!("{} of {}{}", count(c.indexed), images(c.images), failed(c)),
                        format!("Idle{finished}"),
                    )
                }
            };
            cov_val.set_text(&coverage);
            act_val.set_text(&activity);
        }
    };
    refresh_visual();
    {
        let alive = alive.clone();
        glib::timeout_add_seconds_local(1, move || {
            if !alive.get() {
                return glib::ControlFlow::Break;
            }
            refresh_visual();
            glib::ControlFlow::Continue
        });
    }

    let mut sheet = Sheet::new(NAME, "Library Overview", &root);
    sheet.on_closed = Some(Box::new(move || alive.set(false)));
    window.present_sheet(sheet);
}

fn confirm_rebuild(window: &SharprWindow) {
    let weak = window.downgrade();
    sheets::push_confirm(
        window,
        "confirm-rebuild-index",
        "Rebuild the Visual Search Index?",
        "Every image's search data is deleted and indexed again: about 20 minutes on a \
         graphics card, or several hours on the processor. Searches match file names until \
         indexing catches up. Buckets, fingerprints, and images are not touched.",
        "Cancel",
        Some(("Rebuild", Tone::Destructive)),
        move || {
            if let Some(window) = weak.upgrade() {
                window.rebuild_visual_index();
            }
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_and_durations_read_naturally() {
        assert_eq!(count(5), "5");
        assert_eq!(count(5854), "5,854");
        assert_eq!(count(1234567), "1,234,567");
        assert_eq!(bytes(7_400_000), "7.4 MB");
        assert_eq!(bytes(18_300_000_000), "18.3 GB");
        assert_eq!(
            duration(std::time::Duration::from_secs(30)),
            "about a minute"
        );
        assert_eq!(
            duration(std::time::Duration::from_secs(754)),
            "about 13 minutes"
        );
        assert_eq!(
            duration(std::time::Duration::from_secs(5 * 3600)),
            "about 5.0 hours"
        );
        assert_eq!(images(1), "1 image");
    }
}
