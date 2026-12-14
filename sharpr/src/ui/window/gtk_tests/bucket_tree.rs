//! The sidebar's bucket list at a size that shows how refreshes scale.
use super::*;
use crate::library_index::Collection;
use std::time::{Duration, Instant};

const NODES: i64 = 1000;

/// 1,000 buckets in fifty families. Each family mixes a ten-deep chain with
/// ten direct children, and every seventh bucket has a colour of its own.
fn mixed_depth_buckets() -> Vec<Collection> {
    (0..NODES)
        .map(|index| {
            let first = index - index % 20;
            let parent = match index % 20 {
                0 => None,
                1..=9 => Some(index),
                _ => Some(first + 1),
            };
            Collection {
                id: index + 1,
                parent_id: parent,
                name: format!("Bucket {index:04}"),
                primary_tag: String::new(),
                extra_tags: Vec::new(),
                color: (index % 7 == 0).then(|| format!("#{:06x}", 0x40_4040 + index * 4099)),
                icon_name: None,
                created_at: 0,
                updated_at: 0,
                item_count: (index % 50) as usize,
            }
        })
        .collect()
}

pub(super) fn window_with_one_picture(case: &str) -> SharprWindow {
    let root = isolated_fixture(case);
    std::fs::create_dir_all(&root).unwrap();
    image::RgbImage::new(64, 36)
        .save(root.join("one.png"))
        .unwrap();
    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Main", root.clone(), FolderMode::TopLevel)
        .unwrap();
    settings.set_active_library_last_folder(Some(root));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1600, 900);
    window.present();
    pump_until(|| {
        let state = window.app_state();
        let state = state.borrow();
        window.is_mapped() && state.library.image_count() == 1 && !state.bucket_migration_pending
    });
    settle(500);
    window
}

fn resident_kib() -> u64 {
    let statm = std::fs::read_to_string("/proc/self/statm").unwrap();
    statm
        .split_whitespace()
        .nth(1)
        .unwrap()
        .parse::<u64>()
        .unwrap()
        * 4
}

/// Runs `step` `runs` times; reports the time it holds the main loop and the
/// time until the window has painted the result.
fn measure(window: &SharprWindow, name: &str, runs: usize, mut step: impl FnMut(usize)) {
    let painted = Rc::new(Cell::new(0u32));
    let clock = window.frame_clock().unwrap();
    let count = painted.clone();
    let handler = clock.connect_after_paint(move |_| count.set(count.get() + 1));
    let context = glib::MainContext::default();
    let (mut held, mut shown) = (Vec::new(), Vec::new());
    for run in 0..runs {
        let started = Instant::now();
        step(run);
        held.push(started.elapsed());
        let before = painted.get();
        window.queue_draw();
        while painted.get() == before {
            context.iteration(true);
        }
        shown.push(started.elapsed());
        settle(40);
    }
    clock.disconnect(handler);
    let ms = |times: &mut Vec<Duration>, at: f64| {
        times.sort();
        times[((times.len() - 1) as f64 * at).round() as usize].as_secs_f64() * 1000.0
    };
    eprintln!(
        "bucket-bench {name:<12} held p50 {:8.2} p95 {:8.2} ms | painted p50 {:8.2} p95 {:8.2} ms",
        ms(&mut held, 0.5),
        ms(&mut held, 0.95),
        ms(&mut shown, 0.5),
        ms(&mut shown, 0.95),
    );
}

/// A refresh reads each bucket once, touches only rows that changed, and
/// never reparses the stylesheet; selection, focus, scroll and folding hold.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn bucket_refresh_keeps_unchanged_rows_and_loads_colours_once() {
    use crate::ui::sidebar::{BucketRefresh, CollectionRow, BUCKET_TREES_BUILT};

    let window = window_with_one_picture("bucket-refresh");
    let sidebar = window.imp().sidebar.borrow().clone().unwrap();
    let list = sidebar.imp().collection_list.clone();
    let mut buckets = mixed_depth_buckets();
    let refresh = |buckets: &[Collection]| {
        let built = BUCKET_TREES_BUILT.get();
        let done = sidebar.refresh_collections(buckets);
        assert_eq!(BUCKET_TREES_BUILT.get() - built, 1, "one adjacency index");
        assert!(done.visited <= buckets.len(), "each bucket visited once");
        assert_eq!(done.style_loads.base, 0, "the stylesheet is loaded once");
        done
    };
    let rows = || find_widgets::<CollectionRow>(list.upcast_ref());
    let row = |id: i64| rows().into_iter().find(|r| r.collection_id() == id);
    let icon_class = |id: i64| {
        find_widgets::<gtk4::Image>(row(id).unwrap().upcast_ref())
            .iter()
            .flat_map(|image| image.css_classes())
            .map(|class| class.to_string())
            .filter(|class| class.starts_with("sharpr-icon-color"))
            .collect::<Vec<_>>()
    };

    let first = refresh(&buckets);
    assert_eq!((first.visited, first.created), (1000, 1000));
    assert_eq!(first.style_loads.colors, 1, "all new colours in one load");
    assert_eq!(
        refresh(&buckets),
        BucketRefresh {
            visited: 1000,
            ..Default::default()
        }
    );

    // Fold one family, select a bucket and scroll to it, focus another.
    row(1).unwrap().disclosure_button().emit_clicked();
    assert_eq!(rows().len(), 981);
    sidebar.set_collection_selected(510);
    settle(100);
    let scroll = list
        .ancestor(gtk4::ScrolledWindow::static_type())
        .and_downcast::<gtk4::ScrolledWindow>()
        .unwrap();
    assert!(row(508).unwrap().grab_focus());
    settle(400);
    let scope = window.app_state().borrow().scope.clone();
    let selected = || {
        list.selected_row()
            .and_downcast::<CollectionRow>()
            .map(|row| row.collection_id())
    };
    sidebar.set_collection_selected(510);
    let offset = scroll.vadjustment().value();
    assert!(offset > 1000.0, "scrolled into the list: {offset}");

    let before = rows();
    for bucket in buckets.iter_mut().skip(20).step_by(10) {
        bucket.item_count += 3;
    }
    let counts = refresh(&buckets);
    assert_eq!(
        counts,
        BucketRefresh {
            visited: 981,
            updated: 98,
            ..Default::default()
        }
    );
    assert!(before == rows(), "every row keeps its widget");
    // A refreshed leaf can move into a family. File drops stay separate.
    let controllers = |id| {
        let model = row(id).unwrap().observe_controllers();
        (0..model.n_items()).filter_map(move |i| model.item(i))
    };
    let source = |id| {
        controllers(id)
            .find_map(|c| c.downcast::<gtk4::DragSource>().ok())
            .unwrap()
    };
    assert_eq!(
        source(501).propagation_phase(),
        gtk4::PropagationPhase::None
    );
    let leaf_drag = source(510);
    assert_eq!(
        leaf_drag.propagation_phase(),
        gtk4::PropagationPhase::Bubble
    );
    let offer = leaf_drag
        .emit_by_name::<Option<gdk4::ContentProvider>>("prepare", &[&0.0f64, &0.0f64])
        .unwrap();
    let target = controllers(501)
        .find_map(|c| c.downcast::<gtk4::DropTarget>().ok())
        .unwrap();
    assert!(offer.formats().contains_type(target.types()[0]));
    assert!(!offer.formats().contain_mime_type("text/uri-list"));
    assert!(controllers(501).any(|c| c.is::<gtk4::DropTargetAsync>()));
    settle(100);
    assert_eq!(scroll.vadjustment().value(), offset);
    assert_eq!(selected(), Some(510));
    assert!(focus_of(&window) == row(508).map(|row| row.upcast()));
    assert!(find_widgets::<gtk4::Label>(row(501).unwrap().upcast_ref())
        .iter()
        .any(|label| label.text() == "3"));

    // Bucket 501 heads a family: its colour reaches the uncoloured ones in it.
    buckets[500].color = Some("#123456".into());
    let recolored = refresh(&buckets);
    assert_eq!(recolored.style_loads.colors, 1);
    assert_eq!((recolored.created, recolored.moved), (0, 0));
    assert_eq!(icon_class(501), ["sharpr-icon-color-123456"]);
    let plain = (501..520).find(|id| buckets[*id].color.is_none()).unwrap();
    assert_eq!(icon_class(plain as i64 + 1), ["sharpr-icon-color-123456"]);

    // A new name moves one leaf; nothing else is touched.
    buckets[507].name = "Bucket 9999".into();
    let leaf = buckets[519].id;
    buckets[519].name = "A leaf".into();
    let renamed = refresh(&buckets);
    assert_eq!((renamed.created, renamed.removed, renamed.moved), (0, 0, 1));
    assert_eq!(renamed.updated, 2);
    assert!(row(leaf).is_some());
    assert_eq!(selected(), Some(510));

    // Deleting the focused bucket hands the focus to the selected one, and
    // opens nothing.
    assert!(row(leaf).unwrap().grab_focus());
    sidebar.set_collection_selected(510);
    let opened = Rc::new(Cell::new(0));
    let count = opened.clone();
    list.connect_selected_rows_changed(move |_| count.set(count.get() + 1));
    buckets.retain(|bucket| bucket.id != leaf);
    let deleted = refresh(&buckets);
    assert_eq!((deleted.removed, deleted.created), (1, 0));
    assert_eq!(selected(), Some(510));
    assert!(focus_of(&window) == row(510).map(|row| row.upcast()));
    settle(200);
    assert_eq!(window.app_state().borrow().scope, scope);

    // The folded family is still folded, and opens with its rows in place.
    assert_eq!(rows().len(), 980);
    row(1).unwrap().disclosure_button().emit_clicked();
    assert_eq!(rows().len(), 999);
    assert_eq!(
        list.row_at_index(19)
            .and_downcast::<CollectionRow>()
            .unwrap()
            .collection_id(),
        20
    );
    window.close();
}

/// Not a pass/fail gate: prints refresh times for comparing two builds. Run
/// in release mode on one machine (`development.md`, "Structured Logging").
#[test]
#[ignore = "benchmark; requires isolated data directories and a graphical session"]
fn bucket_refresh_benchmark_report() {
    let window = window_with_one_picture("bucket-bench");
    let sidebar = window.imp().sidebar.borrow().clone().unwrap();
    let mut buckets = mixed_depth_buckets();
    let before = resident_kib();
    measure(&window, "first", 1, |_| {
        sidebar.refresh_collections(&buckets);
    });
    eprintln!(
        "bucket-bench rows {} resident +{} KiB",
        find_widgets::<crate::ui::sidebar::CollectionRow>(sidebar.upcast_ref()).len(),
        resident_kib() - before
    );
    measure(&window, "unchanged", 15, |_| {
        sidebar.refresh_collections(&buckets);
    });
    measure(&window, "counts", 15, |run| {
        for bucket in buckets.iter_mut().step_by(10) {
            bucket.item_count += run + 1;
        }
        sidebar.refresh_collections(&buckets);
    });
    measure(&window, "new colour", 15, |run| {
        buckets[500].color = Some(format!("#10{run:02x}30"));
        sidebar.refresh_collections(&buckets);
    });
    measure(&window, "fold", 14, |_| {
        find_widgets::<crate::ui::sidebar::CollectionRow>(sidebar.upcast_ref())[0]
            .disclosure_button()
            .emit_clicked();
    });
    eprintln!("bucket-bench end resident {} KiB", resident_kib());
    window.close();
}
