//! "Find Copies…" (`ROADMAP.md` Phase 7, decision D14): groups of exact,
//! resized, and converted copies, each with the highest resolution first.
//! Nothing moves until the user confirms, and failures are reported.
//! Presented in Sharpr's unified in-window sheet host (D46, D58).

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use gtk4::prelude::*;

use crate::copies::{CopyGroup, CopyReport};
use crate::ui::library_overview::count;
use crate::ui::sheet_host::Sheet;
use crate::ui::sheets::{self, bytes, Row, Section, Tone};
use crate::ui::window::SharprWindow;

pub const NAME: &str = "copies";

/// One reviewed file and its "move to the trash" check.
struct Choice {
    path: PathBuf,
    stamp: (u64, i64),
    group: usize,
    check: glib::WeakRef<gtk4::CheckButton>,
}

type Checks = Rc<RefCell<Vec<Choice>>>;

fn format_of(path: &std::path::Path) -> String {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("jpg" | "jpeg") => "JPEG".into(),
        Some("jxl") => "JPEG XL".into(),
        Some(other) => other.to_ascii_uppercase(),
        None => "Image".into(),
    }
}

fn folder_of(path: &std::path::Path) -> String {
    let parent = path.parent().unwrap_or(path);
    match dirs::home_dir()
        .as_deref()
        .and_then(|home| parent.strip_prefix(home).ok())
    {
        Some(rest) => format!("~/{}", rest.display()),
        None => parent.display().to_string(),
    }
}

/// What is in view, for the sheet's wording: "in “Wallpapers”".
fn scope_label(state: &crate::ui::state::AppState) -> String {
    use crate::ui::state::ViewScope;
    match &state.scope {
        ViewScope::Folder(folder) => format!(
            "in \u{201c}{}\u{201d}",
            folder
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| folder.display().to_string())
        ),
        ViewScope::Collection(id) => state
            .collections
            .iter()
            .find(|c| c.id == *id)
            .map(|c| format!("in the bucket \u{201c}{}\u{201d}", c.name))
            .unwrap_or_else(|| "in this bucket".into()),
        ViewScope::Search => "among the search results".into(),
        _ => "among the images shown".into(),
    }
}

/// Opens the Find Copies sheet and looks for copies among the images in view
/// on a worker.
pub fn present(window: &SharprWindow) {
    let (paths, scope, index) = {
        let state = window.app_state();
        let st = state.borrow();
        let paths: Vec<PathBuf> = (0..st.library.image_count())
            .filter_map(|i| st.library.entry_at(i).map(|e| e.path()))
            .collect();
        (paths, scope_label(&st), st.library_index.clone())
    };

    let root = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    root.set_width_request(720);
    root.set_height_request(460);
    {
        let weak = window.downgrade();
        root.append(&sheets::sheet_bar("Copies", move || {
            if let Some(w) = weak.upgrade() {
                w.close_sheet();
            }
        }));
    }

    let stack = gtk4::Stack::new();
    stack.set_vexpand(true);
    let spinner = gtk4::Spinner::new();
    spinner.set_size_request(28, 28);
    spinner.start();
    let (searching, search_title, search_desc) = sheets::status_panel(
        &format!("Looking for Copies {scope}…"),
        Some("Exact copies, and resized or converted copies of the same picture"),
        Some(&spinner),
    );
    stack.add_named(&searching, Some("searching"));
    root.append(&stack);

    let canceled = Arc::new(AtomicBool::new(false));
    let paused_for_compare = Rc::new(Cell::new(false));
    {
        let canceled = canceled.clone();
        let paused = paused_for_compare.clone();
        let mut sheet = Sheet::new(NAME, "Copies", &root);
        sheet.on_closed = Some(Box::new(move || {
            if !paused.get() {
                canceled.store(true, Ordering::Relaxed);
            }
        }));
        window.present_sheet(sheet);
    }

    let Some(index) = index else {
        search_title.set_text("No Library");
        spinner.stop();
        return;
    };
    if paths.len() < 2 {
        search_title.set_text("Nothing to Compare");
        search_desc.set_text("Open a folder with at least two images first.");
        search_desc.set_visible(true);
        spinner.stop();
        return;
    }

    let progress = Arc::new((AtomicUsize::new(0), AtomicUsize::new(0)));
    let finished = Arc::new(AtomicBool::new(false));
    {
        let progress = progress.clone();
        let search_desc = search_desc.downgrade();
        let canceled = canceled.clone();
        let finished = finished.clone();
        glib::timeout_add_local(std::time::Duration::from_millis(250), move || {
            if canceled.load(Ordering::Relaxed) || finished.load(Ordering::Relaxed) {
                return glib::ControlFlow::Break;
            }
            let Some(desc) = search_desc.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let (done, total) = (
                progress.0.load(Ordering::Relaxed),
                progress.1.load(Ordering::Relaxed),
            );
            if total > 0 {
                desc.set_text(&format!("Comparing similar pictures: {done} of {total}"));
                desc.set_visible(true);
            }
            glib::ControlFlow::Continue
        });
    }

    let (tx, rx) = async_channel::bounded(1);
    let canceled_worker = canceled.clone();
    std::thread::spawn(move || {
        let vectors = crate::visual_search::files::locate()
            .ok()
            .and_then(|files| {
                let store = crate::visual_search::store::Store::open(
                    &crate::visual_search::store::default_path(),
                )
                .ok()?;
                let key = store.model_key(&files).ok()?;
                store.vectors(&key).ok()
            })
            .unwrap_or_default();
        let result = crate::copies::find(
            &index,
            &paths,
            &vectors,
            &|| canceled_worker.load(Ordering::Relaxed),
            &|done, total| {
                progress.0.store(done, Ordering::Relaxed);
                progress.1.store(total, Ordering::Relaxed);
            },
        );
        let _ = tx.send_blocking(result);
    });

    let window = window.downgrade();
    let root_weak = root.downgrade();
    glib::MainContext::default().spawn_local(async move {
        let result = rx
            .recv()
            .await
            .unwrap_or_else(|_| Err("The search stopped unexpectedly.".into()));
        finished.store(true, Ordering::Relaxed);
        let (Some(window), Some(root)) = (window.upgrade(), root_weak.upgrade()) else {
            return;
        };
        if canceled.load(Ordering::Relaxed) {
            return;
        }
        spinner.stop();
        match result {
            Ok(report) if report.groups.is_empty() => {
                let (empty, _, _) = sheets::status_panel(
                    &format!("No Copies Found {scope}"),
                    Some(&checked_note(&report)),
                    None::<&gtk4::Widget>,
                );
                stack.add_named(&empty, Some("empty"));
                stack.set_visible_child_name("empty");
            }
            Ok(report) => {
                let results = results_page(&window, &root, &paused_for_compare, &report, &scope);
                stack.add_named(&results, Some("results"));
                stack.set_visible_child_name("results");
            }
            Err(error) => {
                search_title.set_text("Couldn't Look for Copies");
                search_desc.set_text(&error);
                search_desc.set_visible(true);
            }
        }
    });
}

fn checked_note(report: &CopyReport) -> String {
    let mut note = format!("{} checked.", images_text(report.images));
    if report.not_indexed > 0 {
        note.push_str(&format!(
            " {} aren't indexed for visual search yet, so only their exact copies could be found.",
            count(report.not_indexed)
        ));
    }
    note
}

pub(crate) fn images_text(n: usize) -> String {
    format!("{} {}", count(n), if n == 1 { "image" } else { "images" })
}

/// The groups, each file with a "move to the trash" check.
fn results_page(
    window: &SharprWindow,
    sheet_root: &gtk4::Box,
    paused_for_compare: &Rc<Cell<bool>>,
    report: &CopyReport,
    scope: &str,
) -> gtk4::Widget {
    let page = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    page.set_vexpand(true);

    let list_col = gtk4::Box::new(gtk4::Orientation::Vertical, 14);
    sheets::pad(&list_col, 14);

    let extras: usize = report.groups.iter().map(|g| g.files.len() - 1).sum();
    let summary_head = gtk4::Label::new(Some(&format!(
        "{} {} of copies {scope}",
        count(report.groups.len()),
        if report.groups.len() == 1 {
            "group"
        } else {
            "groups"
        }
    )));
    summary_head.add_css_class("heading");
    summary_head.set_xalign(0.0);
    let summary_desc = sheets::wrap_label(
        Some(&format!(
            "{} beyond the first of each group. The highest resolution comes first, marked Keep. \
             Nothing is ticked: tick what should go, or use Select All Extras. {}",
            images_text(extras),
            checked_note(report)
        )),
        Some("sharpr-group-desc"),
    );
    let summary_box = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    summary_box.append(&summary_head);
    summary_box.append(&summary_desc);
    list_col.append(&summary_box);

    let checks: Checks = Rc::default();
    let mut thumbnails = Vec::new();
    for (group_index, group) in report.groups.iter().enumerate() {
        let compare = compare_button(
            window,
            sheet_root,
            paused_for_compare,
            group,
            group_index,
            &checks,
        );
        let section = group_section(group, group_index, &checks, &mut thumbnails, &compare);
        list_col.append(&section.root);
    }
    load_thumbnails(thumbnails);

    let scroller = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vscrollbar_policy(gtk4::PolicyType::Automatic)
        .vexpand(true)
        .child(&list_col)
        .build();
    page.append(&scroller);

    let bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    bar.add_css_class("sharpr-sheet-footer");
    let select_extras = gtk4::Button::with_label("Select All Extras");
    select_extras.set_tooltip_text(Some("Tick every file except the one marked Keep"));
    let select_none = gtk4::Button::with_label("Select None");
    {
        let all = checks.clone();
        select_extras.connect_clicked(move |_| {
            let checks = all.borrow();
            for (i, choice) in checks.iter().enumerate() {
                let first = i == 0 || checks[i - 1].group != choice.group;
                if let Some(check) = choice.check.upgrade() {
                    check.set_active(!first);
                }
            }
        });
        let checks = checks.clone();
        select_none.connect_clicked(move |_| {
            for choice in checks.borrow().iter() {
                if let Some(check) = choice.check.upgrade() {
                    check.set_active(false);
                }
            }
        });
    }
    bar.append(&select_extras);
    bar.append(&select_none);
    let selected = gtk4::Label::new(None);
    selected.add_css_class("dim-label");
    selected.add_css_class("numeric");
    selected.set_hexpand(true);
    selected.set_xalign(0.0);
    let trash = gtk4::Button::with_label("Move to Trash…");
    trash.add_css_class("destructive-action");
    bar.append(&selected);
    bar.append(&trash);
    page.append(&bar);

    let refresh = {
        let checks = checks.clone();
        let selected = selected.downgrade();
        let trash = trash.downgrade();
        move || {
            let checks = checks.borrow();
            let chosen: Vec<_> = checks
                .iter()
                .filter(|c| c.check.upgrade().is_some_and(|b| b.is_active()))
                .collect();
            let size: u64 = chosen.iter().map(|c| c.stamp.0).sum();
            if let Some(selected) = selected.upgrade() {
                selected.set_text(&format!(
                    "{} ticked · {}",
                    images_text(chosen.len()),
                    bytes(size)
                ));
            }
            if let Some(trash) = trash.upgrade() {
                trash.set_sensitive(!chosen.is_empty());
            }
        }
    };
    refresh();
    for choice in checks.borrow().iter() {
        let refresh = refresh.clone();
        if let Some(check) = choice.check.upgrade() {
            check.connect_toggled(move |_| refresh());
        }
    }

    {
        let window = window.downgrade();
        let checks = checks.clone();
        let groups = report.groups.len();
        trash.connect_clicked(move |_| {
            let Some(window) = window.upgrade() else {
                return;
            };
            let checks = checks.borrow();
            let mut plan = vec![crate::copies::TrashGroup::default(); groups];
            for choice in checks.iter() {
                let entry = (choice.path.clone(), choice.stamp);
                if choice.check.upgrade().is_some_and(|b| b.is_active()) {
                    plan[choice.group].extras.push(entry);
                } else {
                    plan[choice.group].kept.push(entry);
                }
            }
            plan.retain(|group| !group.extras.is_empty());
            confirm_trash(&window, plan);
        });
    }
    page.upcast()
}

/// "Compare": closes the Copies sheet temporarily, opens Compare on the group,
/// and re-presents the same Copies sheet with dismissed items ticked on return.
fn compare_button(
    window: &SharprWindow,
    sheet_root: &gtk4::Box,
    paused_for_compare: &Rc<Cell<bool>>,
    group: &CopyGroup,
    group_index: usize,
    checks: &Checks,
) -> gtk4::Button {
    let button = sheets::flat_btn(
        "Compare",
        Some("Look at these side by side; the ones you dismiss come back ticked"),
    );
    let paths: Vec<PathBuf> = group.files.iter().map(|f| f.path.clone()).collect();
    let window = window.downgrade();
    let sheet_root = sheet_root.downgrade();
    let paused = paused_for_compare.clone();
    let checks = checks.clone();
    button.connect_clicked(move |_| {
        let (Some(window), Some(root)) = (window.upgrade(), sheet_root.upgrade()) else {
            return;
        };
        paused.set(true);
        window.close_sheet();
        // Detach from the old card so we can re-present the exact same widget.
        if let Some(old_parent) = root.parent().and_downcast::<gtk4::Box>() {
            old_parent.remove(&root);
        }
        let paused = paused.clone();
        let checks = checks.clone();
        let parent = window.downgrade();
        window.compare_then(paths.clone(), move |survivors| {
            for choice in checks.borrow().iter() {
                if choice.group == group_index {
                    if let Some(check) = choice.check.upgrade() {
                        check.set_active(!survivors.contains(&choice.path));
                    }
                }
            }
            paused.set(false);
            if let Some(parent) = parent.upgrade() {
                parent.present_sheet(Sheet::new(NAME, "Copies", &root));
            }
        });
    });
    button
}

fn group_section(
    group: &CopyGroup,
    group_index: usize,
    checks: &Checks,
    thumbnails: &mut Vec<(PathBuf, gtk4::Picture)>,
    compare: &gtk4::Button,
) -> Section {
    let section = Section::new(
        Some(if group.identical {
            "Identical Files"
        } else {
            "Same Picture"
        }),
        Some(&format!(
            "{} · the extras take {}",
            images_text(group.files.len()),
            bytes(group.extra_bytes())
        )),
        Some(compare),
    );
    for (i, file) in group.files.iter().enumerate() {
        let title = file
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let size = file
            .size
            .map(|(w, h)| format!("{w} × {h}"))
            .unwrap_or_else(|| "size unknown".into());
        let subtitle = format!(
            "{size} · {} · {} · {}",
            format_of(&file.path),
            bytes(file.bytes),
            folder_of(&file.path)
        );
        let row = Row::new(&title, Some(&subtitle));
        let picture = gtk4::Picture::new();
        picture.set_size_request(64, 48);
        picture.set_content_fit(gtk4::ContentFit::Cover);
        picture.set_can_shrink(true);
        picture.add_css_class("card");
        row.add_prefix(&picture);
        thumbnails.push((file.path.clone(), picture));
        if i == 0 {
            let keep = gtk4::Label::new(Some("Keep"));
            keep.add_css_class("success");
            keep.add_css_class("caption-heading");
            row.add_suffix(&keep);
        }
        let check = gtk4::CheckButton::new();
        check.set_valign(gtk4::Align::Center);
        check.set_tooltip_text(Some("Move to the trash"));
        check.update_property(&[gtk4::accessible::Property::Label(&format!(
            "Move {title} to the trash"
        ))]);
        check.set_active(false);
        row.add_suffix(&check);
        // Clicking anywhere on the row toggles the check button.
        let click = gtk4::GestureClick::new();
        let check_w = check.downgrade();
        click.connect_released(move |_, _, _, _| {
            if let Some(check) = check_w.upgrade() {
                check.set_active(!check.is_active());
            }
        });
        row.root.add_controller(click);
        section.add(&row.root);
        checks.borrow_mut().push(Choice {
            path: file.path.clone(),
            stamp: file.stamp,
            group: group_index,
            check: check.downgrade(),
        });
    }
    section
}

pub(crate) fn load_thumbnails(rows: Vec<(PathBuf, gtk4::Picture)>) {
    let paths: Vec<PathBuf> = rows.iter().map(|(path, _)| path.clone()).collect();
    let pictures: Vec<glib::WeakRef<gtk4::Picture>> = rows
        .iter()
        .map(|(_, picture)| picture.downgrade())
        .collect();
    let (tx, rx) = async_channel::bounded(4);
    std::thread::spawn(move || {
        for (i, path) in paths.into_iter().enumerate() {
            let image = crate::thumbnails::worker::load_cached_rgba(&path)
                .and_then(|(rgba, w, h)| {
                    image::RgbaImage::from_raw(w, h, rgba).map(image::DynamicImage::ImageRgba8)
                })
                .or_else(|| {
                    let png = crate::visual_search::prepare::prepare_png(&path).ok()?;
                    image::load_from_memory(&png).ok()
                });
            let thumbnail = image.map(|image| {
                let small = image.thumbnail(96, 64).to_rgba8();
                let (w, h) = small.dimensions();
                (small.into_raw(), w, h)
            });
            if tx.send_blocking((i, thumbnail)).is_err() {
                return;
            }
        }
    });
    glib::MainContext::default().spawn_local(async move {
        while let Ok((i, thumbnail)) = rx.recv().await {
            let Some(picture) = pictures[i].upgrade() else {
                return;
            };
            let Some((rgba, width, height)) = thumbnail else {
                continue;
            };
            let texture = gdk4::MemoryTexture::new(
                width as i32,
                height as i32,
                gdk4::MemoryFormat::R8g8b8a8,
                &glib::Bytes::from_owned(rgba),
                width as usize * 4,
            );
            picture.set_paintable(Some(&texture));
        }
    });
}

fn confirm_trash(window: &SharprWindow, plan: Vec<crate::copies::TrashGroup>) {
    let files: Vec<_> = plan.iter().flat_map(|g| &g.extras).collect();
    let size: u64 = files.iter().map(|(_, stamp)| stamp.0).sum();
    let emptied_groups = plan.iter().filter(|g| g.kept.is_empty()).count();
    let mut body = format!(
        "{} ({}) will move to the trash, where you can restore them. Any file that changes before then stays.",
        images_text(files.len()),
        bytes(size)
    );
    if emptied_groups > 0 {
        body.push_str(&format!(
            " Every file of {} {} is ticked: no copy of {} will be left.",
            count(emptied_groups),
            if emptied_groups == 1 {
                "group"
            } else {
                "groups"
            },
            if emptied_groups == 1 {
                "that picture"
            } else {
                "those pictures"
            }
        ));
    }
    let weak = window.downgrade();
    sheets::push_confirm(
        window,
        "confirm-trash-copies",
        "Move Copies to the Trash?",
        &body,
        "Cancel",
        Some(("Move to Trash", Tone::Destructive)),
        move || {
            if let Some(window) = weak.upgrade() {
                // Close the underlying Copies sheet too before running the trash job.
                if let Some(host) = window.sheet_host() {
                    host.close_all();
                }
                window.trash_copies(plan);
            }
        },
    );
}
