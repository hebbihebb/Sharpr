//! Run explicitly with isolated data/settings and a graphical session.
use super::*;
use std::collections::HashSet;

mod bucket_tree;
mod shell;

fn isolated_fixture(case: &str) -> PathBuf {
    assert_eq!(std::env::var("GSETTINGS_BACKEND").unwrap(), "memory");
    let fixtures = PathBuf::from(std::env::var("SHARPR_GTK_FIXTURE").unwrap());
    let parent = fixtures.parent().expect("isolated fixture parent");
    assert!(parent.is_absolute());
    assert!(
        parent.starts_with(std::env::temp_dir())
            || parent.components().any(|c| c.as_os_str() == ".tmp")
    );
    let unique = format!("{case}-{}", std::process::id());
    for variable in ["XDG_DATA_HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME"] {
        let base = PathBuf::from(std::env::var(variable).expect("explicit isolated XDG directory"));
        assert!(
            base.starts_with(parent),
            "XDG directories must be beside the fixtures"
        );
        let directory = base.join(&unique);
        std::fs::create_dir_all(&directory).unwrap();
        // Nextest runs each GTK test in its own process, before GTK/GIO starts.
        std::env::set_var(variable, directory);
    }
    fixtures.join(unique)
}

#[track_caller]
fn pump_until(mut condition: impl FnMut() -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !condition() {
        assert!(
            std::time::Instant::now() < deadline,
            "GTK operation did not complete"
        );
        let context = glib::MainContext::default();
        while context.pending() {
            context.iteration(false);
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// Whether the bound row for `path` shows its index pill with `class`.
fn pill_has_class(widget: &gtk4::Widget, path: &Path, class: &str) -> bool {
    fn has_pill(widget: &gtk4::Widget, class: &str) -> bool {
        if widget.has_css_class("filmstrip-index-label") {
            return widget.has_css_class(class);
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            if has_pill(&current, class) {
                return true;
            }
            child = current.next_sibling();
        }
        false
    }
    let row_path = unsafe {
        widget
            .data::<PathBuf>("fs-path")
            .map(|p| p.as_ref().clone())
    };
    if row_path.as_deref() == Some(path) {
        return has_pill(widget, class);
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        if pill_has_class(&current, path, class) {
            return true;
        }
        child = current.next_sibling();
    }
    false
}

/// The widget's render node, once it has drawn. Right after mapping, or
/// while the desktop is busy, a frame can take a moment; a window the
/// compositor isn't drawing (covered, on another workspace) may give none.
/// Delivers Ctrl+A as GTK's bubble phase does: from `focus` up to the window,
/// the first shortcut that handles it wins. Returns the widget that did.
fn bubble_ctrl_a(focus: &gtk4::Widget) -> Option<gtk4::Widget> {
    let mut widget = Some(focus.clone());
    while let Some(current) = widget {
        let controllers = current.observe_controllers();
        for i in 0..controllers.n_items() {
            let Some(controller) = controllers
                .item(i)
                .and_downcast::<gtk4::ShortcutController>()
            else {
                continue;
            };
            for j in 0..controller.n_items() {
                let shortcut = controller.item(j).and_downcast::<gtk4::Shortcut>().unwrap();
                let trigger = shortcut.trigger().map(|t| t.to_str());
                let Some(action) = shortcut.action() else {
                    continue;
                };
                if trigger.as_deref() == Some("<Control>a")
                    && action.activate(
                        gtk4::ShortcutActionFlags::empty(),
                        &current,
                        shortcut.arguments().as_ref(),
                    )
                {
                    return Some(current);
                }
            }
        }
        widget = current.parent();
    }
    None
}

fn window_shortcut(window: &SharprWindow, trigger: &str) -> bool {
    let expected = gtk4::ShortcutTrigger::parse_string(trigger)
        .unwrap()
        .to_str();
    let controllers = window.observe_controllers();
    for i in 0..controllers.n_items() {
        let Some(controller) = controllers
            .item(i)
            .and_downcast::<gtk4::ShortcutController>()
        else {
            continue;
        };
        for j in 0..controller.n_items() {
            let shortcut = controller.item(j).and_downcast::<gtk4::Shortcut>().unwrap();
            if shortcut.trigger().is_some_and(|t| t.to_str() == expected) {
                return shortcut.action().unwrap().activate(
                    gtk4::ShortcutActionFlags::empty(),
                    window,
                    shortcut.arguments().as_ref(),
                );
            }
        }
    }
    panic!("{trigger} shortcut is installed");
}

fn render_node(widget: &gtk4::Widget) -> Option<gtk4::gsk::RenderNode> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let paintable = gtk4::WidgetPaintable::new(Some(widget));
        let snapshot = gtk4::Snapshot::new();
        paintable.snapshot(&snapshot, widget.width() as f64, widget.height() as f64);
        if let Some(node) = snapshot.to_node() {
            return Some(node);
        }
        if std::time::Instant::now() > deadline {
            return None;
        }
        let context = glib::MainContext::default();
        while context.pending() {
            context.iteration(false);
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

fn screenshot(window: &SharprWindow, path: &Path) {
    screenshot_widget(window, window.upcast_ref(), path);
}

/// Renders a single widget, such as a popover, with the window's renderer.
/// Screenshots are for people to review, not assertions: when the desktop
/// gives no frame, the test notes it and carries on.
fn screenshot_widget(window: &impl IsA<gtk4::Window>, widget: &gtk4::Widget, path: &Path) {
    let Some(node) = render_node(widget) else {
        eprintln!("screenshot skipped, no frame drawn: {}", path.display());
        return;
    };
    let renderer = window
        .as_ref()
        .renderer()
        .expect("realized window has a renderer");
    renderer
        .render_texture(&node, None)
        .save_to_png(path)
        .unwrap();
}

#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn scoped_search_restores_folder_and_bucket_and_crop_dialog_renders() {
    let root = isolated_fixture("search-copy");
    std::fs::create_dir_all(&root).unwrap();
    for (name, (w, h)) in [("mountain.png", (160, 90)), ("sea.png", (160, 120))] {
        let mut image = image::RgbImage::new(w, h);
        for (x, y, pixel) in image.enumerate_pixels_mut() {
            *pixel = image::Rgb([x as u8, y as u8, 150]);
        }
        image.save(root.join(name)).unwrap();
    }
    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Test", root.clone(), FolderMode::TopLevel)
        .unwrap();
    settings.set_active_library_last_folder(Some(root.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1024, 600);
    window.present();
    pump_until(|| window.imp().state.borrow().library.image_count() == 2 && window.is_mapped());
    let sea = root.join("sea.png");
    let index = window
        .imp()
        .state
        .borrow()
        .library
        .index_of_path(&sea)
        .unwrap();
    window
        .imp()
        .filmstrip
        .borrow()
        .as_ref()
        .unwrap()
        .navigate_to(index);
    let entry = window.imp().inline_search_entry.borrow().clone().unwrap();
    window.show_inline_search();
    entry.set_text("mountain");
    pump_until(|| {
        window.imp().state.borrow().library.image_count() == 1
            && window
                .imp()
                .state
                .borrow()
                .library
                .entry_at(0)
                .unwrap()
                .path()
                .ends_with("mountain.png")
    });
    entry.set_text("sea");
    pump_until(|| {
        window.imp().state.borrow().library.image_count() == 1
            && window
                .imp()
                .state
                .borrow()
                .library
                .entry_at(0)
                .unwrap()
                .path()
                == sea
    });
    entry.set_text("");
    pump_until(|| window.imp().state.borrow().library.image_count() == 2);
    assert_eq!(
        window.imp().state.borrow().scope,
        ViewScope::Folder(root.clone())
    );
    assert_eq!(
        window.imp().state.borrow().library.current_folder,
        Some(root.clone())
    );
    assert_eq!(
        window
            .imp()
            .state
            .borrow()
            .library
            .entry_at(window.imp().state.borrow().library.selected_index.unwrap())
            .unwrap()
            .path(),
        sea
    );
    entry.set_text("sea");
    pump_until(|| window.imp().state.borrow().library.image_count() == 1);
    window.imp().state.borrow_mut().sort_order = crate::model::library::SortOrder::NameDesc;
    window.run_browse_query("sea".into(), true);
    entry.set_text("");
    pump_until(|| {
        let st = window.imp().state.borrow();
        st.library.image_count() == 2 && st.library.entry_at(0).is_some_and(|e| e.path() == sea)
    });
    // Exercise the exact Escape operation order, not only clearing text.
    entry.set_text("sea");
    pump_until(|| window.imp().state.borrow().library.image_count() == 1);
    window.imp().state.borrow_mut().sort_order = crate::model::library::SortOrder::NameAsc;
    window.run_browse_query("sea".into(), true);
    window.close_browse_search();
    pump_until(|| {
        let st = window.imp().state.borrow();
        st.library.image_count() == 2
            && st
                .library
                .entry_at(0)
                .is_some_and(|e| e.path().ends_with("mountain.png"))
    });
    // Typing part of a filter word offers completions (decision D16).
    window.show_inline_search();
    entry.set_text("4");
    pump_until(|| {
        window
            .imp()
            .search_suggestions
            .borrow()
            .as_ref()
            .is_some_and(|s| s.is_visible() && s.first_child().is_some())
    });
    let settled_at = std::time::Instant::now();
    pump_until(|| settled_at.elapsed() > std::time::Duration::from_millis(400));
    screenshot(
        &window,
        &root.parent().unwrap().join("search-suggestions.png"),
    );
    entry.set_text("");
    pump_until(|| window.imp().state.borrow().library.image_count() == 2);
    // Finished filter words become chips and narrow the view (decision D16).
    window.show_inline_search();
    entry.set_text("png 16:9 ");
    pump_until(|| {
        let st = window.imp().state.borrow();
        st.library.image_count() == 1
            && st
                .library
                .entry_at(0)
                .is_some_and(|e| e.path().ends_with("mountain.png"))
    });
    assert_eq!(entry.text().as_str(), "");
    assert_eq!(window.imp().browse_options.borrow().chips.chips.len(), 2);
    let settled_at = std::time::Instant::now();
    pump_until(|| settled_at.elapsed() > std::time::Duration::from_millis(400));
    screenshot(&window, &root.parent().unwrap().join("search-chips.png"));
    // Ctrl+I's Info panel opens once the image's details are loaded (D18).
    let viewer = window.imp().viewer.borrow().clone().unwrap();
    viewer.show_info();
    let info = viewer.imp().metadata_chip.imp().details.clone();
    pump_until(|| info.is_visible());
    let settled_at = std::time::Instant::now();
    pump_until(|| settled_at.elapsed() > std::time::Duration::from_millis(300));
    screenshot_widget(
        &window,
        info.upcast_ref(),
        &root.parent().unwrap().join("info-panel.png"),
    );
    viewer.imp().metadata_chip.hide_info();
    window
        .imp()
        .browse_options
        .borrow_mut()
        .chips
        .chips
        .retain(|chip| chip.label() != "16:9");
    window.rebuild_search_chips();
    window.run_scoped_search(String::new());
    pump_until(|| window.imp().state.borrow().library.image_count() == 2);
    window.close_browse_search();
    pump_until(|| window.imp().state.borrow().library.image_count() == 2);
    assert!(window.imp().browse_options.borrow().chips.is_empty());
    let bucket = {
        let st = window.imp().state.borrow();
        let bucket = st
            .library_index
            .as_ref()
            .unwrap()
            .create_collection(
                st.settings.active_library_id.as_deref().unwrap(),
                None,
                "Test bucket",
                &[],
                None,
                None,
            )
            .unwrap();
        crate::buckets::add_to_bucket(
            st.library_index.as_ref().unwrap(),
            bucket.id,
            &[root.join("mountain.png"), sea.clone()],
        )
        .unwrap();
        bucket.id
    };
    // Open the bucket the way a sidebar click does: membership loads on a
    // worker. Narrow the folder view first so the bucket's two images prove it.
    window.show_inline_search();
    entry.set_text("sea");
    pump_until(|| window.imp().state.borrow().library.image_count() == 1);
    window
        .imp()
        .sidebar
        .borrow()
        .as_ref()
        .unwrap()
        .emit_collection_selected(bucket);
    pump_until(|| {
        let st = window.imp().state.borrow();
        st.scope == ViewScope::Collection(bucket) && st.library.image_count() == 2
    });
    window.show_inline_search();
    window.imp().state.borrow_mut().scope = ViewScope::Collection(bucket);
    entry.set_text("mountain");
    pump_until(|| window.imp().state.borrow().library.image_count() == 1);
    entry.set_text("");
    pump_until(|| window.imp().state.borrow().library.image_count() == 2);
    assert_eq!(
        window.imp().state.borrow().scope,
        ViewScope::Collection(bucket)
    );
    // Searching before a bucket's members arrive must search that bucket, not
    // the view still on screen, and clearing must show the bucket.
    let second = {
        let st = window.imp().state.borrow();
        let second = st
            .library_index
            .as_ref()
            .unwrap()
            .create_collection(
                st.settings.active_library_id.as_deref().unwrap(),
                None,
                "Second bucket",
                &[],
                None,
                None,
            )
            .unwrap();
        crate::buckets::add_to_bucket(
            st.library_index.as_ref().unwrap(),
            second.id,
            &[root.join("mountain.png")],
        )
        .unwrap();
        second.id
    };
    let sidebar = window.imp().sidebar.borrow().clone().unwrap();
    sidebar.emit_collection_selected(second);
    window.show_inline_search();
    entry.set_text("sea");
    window.run_scoped_search("sea".into());
    pump_until(|| {
        let st = window.imp().state.borrow();
        window.imp().bucket_open_pending.get().is_none()
            && window.imp().browse_snapshot.borrow().is_some()
            && st.library.image_count() == 0
    });
    let ready = std::time::Instant::now() + std::time::Duration::from_millis(300);
    pump_until(|| std::time::Instant::now() > ready);
    assert_eq!(window.imp().state.borrow().library.image_count(), 0);
    entry.set_text("");
    pump_until(|| window.imp().state.borrow().library.image_count() == 1);
    {
        let st = window.imp().state.borrow();
        assert_eq!(st.scope, ViewScope::Collection(second));
        assert!(st
            .library
            .entry_at(0)
            .unwrap()
            .path()
            .ends_with("mountain.png"));
    }
    sidebar.emit_collection_selected(bucket);
    pump_until(|| {
        let st = window.imp().state.borrow();
        st.scope == ViewScope::Collection(bucket) && st.library.image_count() == 2
    });
    // A visible row takes a new bucket colour without being scrolled away.
    {
        let st = window.imp().state.borrow();
        let index = st.library_index.as_ref().unwrap();
        let red = index
            .create_collection(
                st.settings.active_library_id.as_deref().unwrap(),
                None,
                "Red bucket",
                &[],
                Some("#e01b24"),
                None,
            )
            .unwrap();
        crate::buckets::add_to_bucket(
            st.library_index.as_ref().unwrap(),
            red.id,
            &[root.join("mountain.png")],
        )
        .unwrap();
        let filmstrip = window.imp().filmstrip.borrow().clone().unwrap();
        filmstrip.refresh_collection_colors(&index.list_collections().unwrap());
    }
    let list_view = window
        .imp()
        .filmstrip
        .borrow()
        .as_ref()
        .unwrap()
        .imp()
        .list_view
        .clone();
    pump_until(|| {
        pill_has_class(
            list_view.upcast_ref(),
            &root.join("mountain.png"),
            "filmstrip-pill-color-e01b24",
        )
    });
    // Exercise the visible menu and chips, not the retired hidden controls.
    let open = window.imp().open_folder_cb.borrow().clone().unwrap();
    open(root.clone());
    pump_until(|| {
        let st = window.app_state();
        let st = st.borrow();
        st.scope == ViewScope::Folder(root.clone()) && st.library.image_count() == 2
    });
    let filmstrip = window.imp().filmstrip.borrow().clone().unwrap();
    let sea_index = window
        .app_state()
        .borrow()
        .library
        .index_of_path(&sea)
        .unwrap();
    filmstrip.navigate_to(sea_index);
    let controls: Vec<_> = find_widgets::<gtk4::MenuButton>(window.upcast_ref())
        .into_iter()
        .filter(|b| b.tooltip_text().as_deref() == Some("Sort and filter"))
        .collect();
    assert_eq!(
        controls.len(),
        1,
        "one combined control survives header handoff"
    );
    let activate_sort_row = |text: &str| {
        controls[0].popup();
        let menu = controls[0].popover().unwrap();
        pump_until(|| menu.is_mapped());
        let label = find_widgets::<gtk4::Label>(menu.upcast_ref())
            .into_iter()
            .find(|label| label.label() == text)
            .unwrap();
        let mut row = label.parent().unwrap();
        while row.type_().name() != "GtkModelButton" {
            row = row.parent().expect("sort belongs to a native menu row");
        }
        assert!(row.is_sensitive(), "{text} must be enabled");
        assert!(row.activate(), "activate {text}");
        controls[0].popdown();
    };
    activate_sort_row("Name");
    for (label, order, first) in [
        (
            "Ascending",
            crate::model::library::SortOrder::NameAsc,
            root.join("mountain.png"),
        ),
        (
            "Descending",
            crate::model::library::SortOrder::NameDesc,
            sea.clone(),
        ),
    ] {
        activate_sort_row(label);
        pump_until(|| {
            let st = window.app_state();
            let st = st.borrow();
            st.sort_order == order && st.library.entry_at(0).is_some_and(|e| e.path() == first)
        });
        assert_eq!(
            window
                .app_state()
                .borrow()
                .library
                .selected_index
                .and_then(|i| window.app_state().borrow().library.entry_at(i))
                .unwrap()
                .path(),
            sea,
            "changing direction preserves the selected image"
        );
    }
    for (theme, scheme) in [
        ("light-desktop", gtk4::InterfaceColorScheme::Default),
        ("dark", gtk4::InterfaceColorScheme::Dark),
    ] {
        gtk4::Settings::default()
            .unwrap()
            .set_gtk_interface_color_scheme(scheme);
        assert_dark();
        for (width, height) in [(1600, 900), (1024, 600)] {
            window.set_default_size(width, height);
            pump_until(|| window.width() == width && window.height() == height);
            controls[0].popup();
            pump_until(|| controls[0].popover().is_some_and(|p| p.is_mapped()));
            settle(200);
            screenshot(
                &window,
                &root
                    .parent()
                    .unwrap()
                    .join(format!("sort-filter-{theme}-{width}.png")),
            );
            screenshot_widget(
                &window,
                controls[0].popover().unwrap().upcast_ref(),
                &root
                    .parent()
                    .unwrap()
                    .join(format!("sort-filter-menu-{theme}-{width}.png")),
            );
            controls[0].popdown();
            settle(50);
        }
    }
    controls[0].popup();
    let menu = controls[0].popover().unwrap();
    pump_until(|| menu.is_mapped());
    let ratio = find_widgets::<gtk4::Label>(menu.upcast_ref())
        .into_iter()
        .find(|l| l.label() == "16:9")
        .unwrap();
    let mut row = ratio.parent().unwrap();
    while row.type_().name() != "GtkModelButton" {
        row = row.parent().expect("filter belongs to a native menu row");
    }
    assert!(row.activate(), "activate the actual menu item");
    controls[0].popdown();
    pump_until(|| window.app_state().borrow().library.image_count() == 1);
    let menu_result = window
        .app_state()
        .borrow()
        .library
        .entry_at(0)
        .unwrap()
        .path();
    assert_eq!(menu_result, root.join("mountain.png"));
    assert_eq!(
        window.imp().browse_options.borrow().chips.chips[0].label(),
        "16:9"
    );
    find_widgets::<gtk4::Button>(window.upcast_ref())
        .into_iter()
        .find(|b| b.tooltip_text().as_deref() == Some("Remove filter"))
        .unwrap()
        .emit_clicked();
    pump_until(|| window.app_state().borrow().library.image_count() == 2);
    window.close_browse_search();
    window.show_inline_search();
    entry.set_text("16:9 ");
    pump_until(|| window.app_state().borrow().library.image_count() == 1);
    assert_eq!(
        window
            .app_state()
            .borrow()
            .library
            .entry_at(0)
            .unwrap()
            .path(),
        menu_result
    );
    window.close_browse_search();
    pump_until(|| {
        let st = window.app_state();
        let st = st.borrow();
        st.library.image_count() == 2
            && st
                .library
                .selected_index
                .and_then(|i| st.library.entry_at(i))
                .is_some_and(|e| e.path() == sea)
    });
    assert_eq!(
        window.app_state().borrow().scope,
        ViewScope::Folder(root.clone())
    );
    assert!(window.imp().browse_options.borrow().chips.is_empty());
    let index = window
        .imp()
        .state
        .borrow()
        .library
        .index_of_path(&sea)
        .unwrap();
    window
        .imp()
        .filmstrip
        .borrow()
        .as_ref()
        .unwrap()
        .navigate_to(index);
    // Shift+F10 opens the current image's menu from the keyboard (D21).
    let filmstrip = window.imp().filmstrip.borrow().clone().unwrap();
    pump_until(|| filmstrip.open_context_menu_for_current());
    assert_eq!(
        filmstrip
            .imp()
            .menu_ctx
            .borrow()
            .as_ref()
            .map(|c| c.clicked_path.clone()),
        Some(sea.clone())
    );
    // The right-click menu opens copies through this entry point (D21):
    // Crop Copy crops in the viewer at full size (Phase 6). Its folder is
    // set first; the default, Wallpapers, is the real Pictures folder.
    {
        let state = window.app_state();
        let mut st = state.borrow_mut();
        let mut export = st.settings.webp_export.clone();
        export.dir = Some(root.join("crops"));
        st.settings.set_webp_export(export);
    }
    window.present_copy_dialog(crate::ui::filmstrip::CopyKind::Crop, vec![sea.clone()]);
    pump_until(|| window.crop_session().is_some());
    let session = window.crop_session().unwrap();
    assert!(
        super::file_actions_blocked(window.upcast_ref()),
        "Delete, F2, Ctrl+D, and Shift+F10 are off while cropping"
    );
    assert_eq!(
        session.rect(),
        crate::export::CropRect {
            x: 0,
            y: 15,
            width: 160,
            height: 90
        },
        "starts as the largest centred 16:9"
    );
    session.set_rect(crate::export::CropRect {
        x: 16,
        y: 9,
        width: 128,
        height: 72,
    });
    let ready = std::time::Instant::now() + std::time::Duration::from_millis(500);
    pump_until(|| std::time::Instant::now() > ready);
    screenshot(&window, &root.parent().unwrap().join("crop-mode.png"));
    session.save();
    assert!(window.crop_session().is_none(), "saving leaves crop mode");
    assert!(!super::file_actions_blocked(window.upcast_ref()));
    // The finished copy, not the hidden partial file it is written as.
    let finished = || {
        std::fs::read_dir(root.join("crops"))
            .ok()
            .and_then(|entries| {
                entries
                    .filter_map(Result::ok)
                    .map(|entry| entry.path())
                    .find(|path| !path.file_name().unwrap().to_string_lossy().starts_with('.'))
            })
    };
    pump_until(|| finished().is_some());
    let cropped = finished().unwrap();
    assert_eq!(
        cropped.extension().unwrap(),
        "png",
        "viewer crop keeps the PNG source format"
    );
    assert_eq!(image::image_dimensions(&cropped).unwrap(), (128, 72));
    let output = crate::export::crop_copy(&crate::export::CropConfig {
        format: crate::export::OutputFormat::Original,
        source: sea.clone(),
        destination_dir: root.join("outputs"),
        rectangle: crate::export::CropRect {
            x: 0,
            y: 0,
            width: 160,
            height: 120,
        },
    })
    .unwrap()
    .output;
    window.show_created_copy(output.clone());
    pump_until(|| {
        let st = window.imp().state.borrow();
        st.library
            .selected_index
            .and_then(|i| st.library.entry_at(i))
            .is_some_and(|e| e.path() == output)
    });
    // A very large image is shown as a screen-sized copy at its original size;
    // zooming to 1:1 loads full resolution.
    let large = root.parent().unwrap().join("large-6000x4000.bmp");
    image::RgbImage::from_pixel(6000, 4000, image::Rgb([40, 90, 160]))
        .save(&large)
        .unwrap();
    let viewer = window.imp().viewer.borrow().clone().unwrap();
    viewer.load_image(large.clone());
    let shown_width = || {
        viewer
            .imp()
            .picture
            .paintable()
            .map(|p| p.intrinsic_width())
            .unwrap_or(0)
    };
    pump_until(|| shown_width() > 0);
    assert!(shown_width() < 6000, "copy expected, got {}", shown_width());
    assert_eq!(viewer.imp().full_size.get(), Some((6000, 4000)));
    viewer.set_zoom_mode(crate::ui::viewer::ZoomMode::OneToOne);
    pump_until(|| shown_width() == 6000);
    assert_eq!(viewer.imp().full_size.get(), None);
    // A bucket member moved and renamed outside Sharpr, as in Nautilus.
    let moved = root.join("sub/mountain-moved.png");
    std::fs::create_dir_all(moved.parent().unwrap()).unwrap();
    std::fs::rename(root.join("mountain.png"), &moved).unwrap();
    // A fingerprint pass covers the library, and the index caches the result.
    window.request_fingerprints();
    pump_until(|| {
        window
            .fingerprint_progress()
            .is_some_and(|p| p.total > 0 && p.done == p.total)
    });
    let cached = window
        .imp()
        .state
        .borrow()
        .library_index
        .as_ref()
        .unwrap()
        .cached_fingerprints()
        .unwrap();
    assert_eq!(
        cached[sea.to_str().unwrap()].2,
        crate::fingerprint::hash_file(&sea).unwrap()
    );
    // After the pass, the member follows the file into its bucket. The view
    // finds it by fingerprint before the re-link stores the new path.
    let index = window.imp().state.borrow().library_index.clone().unwrap();
    pump_until(|| {
        crate::buckets::view(&index, bucket, std::slice::from_ref(&root), &[])
            .is_ok_and(|v| v.paths.contains(&moved) && v.missing == 0)
            && index
                .all_bucket_members()
                .is_ok_and(|rows| rows.iter().any(|m| m.last_path == moved))
    });
    assert!(index
        .all_bucket_members()
        .unwrap()
        .iter()
        .all(|m| m.last_path != root.join("mountain.png")));
    window.close();
}

#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn rapid_navigation_and_folder_switch_preserve_latest_view() {
    let fixtures = isolated_fixture("navigation");
    let root = fixtures.join("navigation");
    let first = root.join("first");
    let second = root.join("second");
    for (folder, count) in [(&first, 5000), (&second, 40)] {
        std::fs::create_dir_all(folder).unwrap();
        for i in 0..count {
            image::RgbImage::from_pixel(32, 18, image::Rgb([i as u8, 100, 150]))
                .save(folder.join(format!("image-{i:04}.bmp")))
                .unwrap();
        }
    }
    gtk4::init().unwrap();
    crate::bench::init();
    crate::bench::start_main_loop_probe();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Navigation test", root, FolderMode::TopLevel)
        .unwrap();
    settings.set_active_library_last_folder(Some(first.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.NavigationTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.present();
    pump_until(|| window.imp().state.borrow().library.image_count() == 5000 && window.is_mapped());
    let filmstrip = window.imp().filmstrip.borrow().clone().unwrap();
    let scroll = filmstrip.imp().scroll.vadjustment();
    pump_until(|| scroll.page_size() > 0.0 && scroll.upper() > scroll.page_size());
    for fraction in [0.0, 0.8, 0.2, 1.0, 0.4, 0.0] {
        scroll.set_value((scroll.upper() - scroll.page_size()) * fraction);
        drain_main_loop();
    }
    for i in (0..5000).step_by(97).rev() {
        filmstrip.navigate_to(i);
    }
    let open = window.imp().open_folder_cb.borrow().clone().unwrap();
    open(second.clone());
    open(first.clone());
    open(second.clone());
    // The last folder asked for has finished loading, so the earlier opens
    // can no longer replace its rows.
    pump_until(|| {
        let st = window.imp().state.borrow();
        st.library.current_folder == Some(second.clone())
            && st.library.image_count() == 40
            && !st.library.is_loading_folder()
    });
    for i in (0..40).rev() {
        filmstrip.navigate_to(i);
    }
    pump_until(|| window.imp().state.borrow().library.selected_index == Some(0));
    drain_main_loop();
    let st = window.imp().state.borrow();
    assert_eq!(st.scope, ViewScope::Folder(second.clone()));
    assert_eq!(st.library.image_count(), 40);
    for i in 0..40 {
        assert!(st.library.entry_at(i).unwrap().path().starts_with(&second));
    }
    assert!(st.library.selected_index.is_some());
    drop(st);
    // The handle stays wide to grab, without padding its column (user, October 15).
    let fast_scroll = filmstrip.imp().scroll.vscrollbar();
    assert!(
        fast_scroll.is_mapped() && fast_scroll.width() <= 16,
        "{}",
        fast_scroll.width()
    );
    screenshot_widget(
        &window,
        filmstrip.upcast_ref(),
        &fixtures.join("filmstrip-scroll.png"),
    );
    window.close();
}

/// Visual search end to end with the real model: indexing in the
/// background, then words ranking images by content, file-name matches
/// first. Needs `SHARPR_TEST_MODEL_DIR` (the two GGUF files) and
/// `SHARPR_LLAMA_SERVER`; without them it only checks the name fallback.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn visual_search_ranks_by_content() {
    let root = isolated_fixture("visual-search");
    std::fs::create_dir_all(&root).unwrap();
    // Names say nothing about content, except one misleading name.
    for (name, colour) in [
        ("one.png", [220, 30, 30]),
        ("two.png", [30, 40, 220]),
        ("three.png", [30, 190, 40]),
        ("green-notes.png", [235, 220, 40]),
    ] {
        image::RgbImage::from_pixel(256, 192, image::Rgb(colour))
            .save(root.join(name))
            .unwrap();
    }
    let model = std::env::var_os("SHARPR_TEST_MODEL_DIR").map(PathBuf::from);
    if let Some(model) = &model {
        // Installed the way a user would (D23), inside the isolated data folder.
        let dir = crate::visual_search::files::model_dir();
        std::fs::create_dir_all(dir.join("runtime")).unwrap();
        for file in [
            crate::visual_search::files::MODEL_FILE,
            crate::visual_search::files::PROJECTOR_FILE,
        ] {
            std::os::unix::fs::symlink(model.join(file), dir.join(file)).unwrap();
        }
        let server = PathBuf::from(std::env::var_os("SHARPR_LLAMA_SERVER").unwrap());
        std::fs::remove_dir(dir.join("runtime")).unwrap();
        std::os::unix::fs::symlink(server.parent().unwrap(), dir.join("runtime")).unwrap();
    }
    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Test", root.clone(), FolderMode::TopLevel)
        .unwrap();
    settings.set_active_library_last_folder(Some(root.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1024, 600);
    window.present();
    pump_until(|| window.imp().state.borrow().library.image_count() == 4 && window.is_mapped());
    let status_text = || {
        window
            .imp()
            .search_status
            .borrow()
            .as_ref()
            .filter(|status| status.bar.is_visible())
            .map(|status| status.label.text().to_string())
    };
    let entry = window.imp().inline_search_entry.borrow().clone().unwrap();
    let paths = || {
        let st = window.imp().state.borrow();
        (0..st.library.image_count())
            .map(|i| st.library.entry_at(i).unwrap().path())
            .collect::<Vec<_>>()
    };

    if model.is_none() {
        window.show_inline_search();
        entry.set_text("green");
        pump_until(|| paths() == vec![root.join("green-notes.png")]);
        pump_until(|| status_text().is_some_and(|t| t.starts_with("Matching file names only")));
        window.close();
        return;
    }

    // Fingerprints start 10 s after launch; indexing follows them.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(180);
    loop {
        use crate::visual_search::index::Status;
        match window.visual_search_status() {
            Some(Status::Done(coverage)) if coverage.indexed == 4 => break,
            Some(Status::Unavailable(message)) | Some(Status::Failed(message)) => {
                panic!("{message}")
            }
            _ => {}
        }
        assert!(std::time::Instant::now() < deadline, "indexing timed out");
        let context = glib::MainContext::default();
        while context.pending() {
            context.iteration(false);
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }

    window.show_inline_search();
    entry.set_text("green");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while status_text().is_none_or(|t| !t.contains("by file name")) {
        assert!(std::time::Instant::now() < deadline, "search timed out");
        let context = glib::MainContext::default();
        while context.pending() {
            context.iteration(false);
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    // The name match and the strong match (the green image), sorted by
    // name; the weaker matches wait behind Show More (user, October 19).
    let found = paths();
    assert_eq!(
        found,
        vec![root.join("green-notes.png"), root.join("three.png")],
        "good matches only, sorted"
    );
    let status = status_text().unwrap();
    assert!(status.contains("all 4 images searched"), "{status}");
    assert!(status.contains("Show More adds weaker matches"), "{status}");
    assert_eq!(
        window.imp().state.borrow().library.selected_index,
        Some(0),
        "ranked results start at the top"
    );
    let status = window.imp().search_status.borrow().clone().unwrap();
    assert!(status.more.is_visible());
    assert!(
        status.add.is_visible(),
        "ranked results can go into a bucket"
    );
    status.more.emit_clicked();
    pump_until(|| paths().len() == 4);
    assert_eq!(&paths()[..2], &found[..], "the good matches stay on top");
    assert!(!status.more.is_visible());

    entry.set_text("red");
    pump_until(|| paths().first() == Some(&root.join("one.png")));
    if paths().len() < 4 {
        window.show_more_visual_results();
        pump_until(|| paths().len() == 4);
    }
    let settle = std::time::Instant::now();
    pump_until(|| settle.elapsed() > std::time::Duration::from_millis(400));
    screenshot(&window, &root.parent().unwrap().join("visual-search.png"));
    eprintln!("status: {}", status_text().unwrap());
    // Shift-click from the top selects a range, and the line counts it.
    let filmstrip = window.imp().filmstrip.borrow().clone().unwrap();
    let first = paths()[0].clone();
    let third = paths()[2].clone();
    filmstrip.set_action_selection_to_path(&first);
    filmstrip.select_range_to_path(&third);
    assert_eq!(window.imp().state.borrow().selection.selected_count(), 3);
    let status = window.imp().search_status.borrow().clone().unwrap();
    assert_eq!(status.selected.text().as_str(), "3 selected");
    // Ctrl-clicking all but one away leaves a selection of one, which
    // actions honour instead of the image being viewed.
    let second = paths()[1].clone();
    filmstrip.toggle_action_selection_path(&paths()[0].clone());
    filmstrip.toggle_action_selection_path(&third);
    assert_eq!(filmstrip.selected_paths_for_action(), vec![second.clone()]);
    assert!(status.selected.is_visible());
    assert_eq!(status.selected.text().as_str(), "1 selected");
    // A plain click is navigation, not a selection of one.
    filmstrip.set_action_selection_to_path(&third);
    assert!(!status.selected.is_visible());
    // Without a selection, "Add to Bucket…" asks which results, then the
    // bucket picker opens.
    window.create_collection_with_paths("Picked".into(), Vec::new(), Vec::new());
    pump_until(|| {
        window
            .imp()
            .state
            .borrow()
            .collections
            .iter()
            .any(|c| c.name == "Picked")
    });
    filmstrip.clear_multi_selection();
    window.add_search_results_to_bucket();
    // A small popup at the pointer (I7) offers the strong matches or all
    // shown; the bucket picker follows.
    let choice = || {
        find_widgets::<gtk4::Popover>(window.upcast_ref())
            .into_iter()
            .find(|p| {
                p.is_visible()
                    && find_widgets::<gtk4::Label>(p.upcast_ref())
                        .iter()
                        .any(|l| l.text() == "Add which results?")
            })
    };
    pump_until(|| choice().is_some());
    let buttons: Vec<String> = find_widgets::<gtk4::Button>(choice().unwrap().upcast_ref())
        .iter()
        .filter_map(|b| b.label().map(|l| l.to_string()))
        .collect();
    assert!(
        buttons.iter().any(|l| l.starts_with("Strong Matches (")),
        "{buttons:?}"
    );
    assert!(
        buttons.contains(&"All Shown (4)".to_string()),
        "{buttons:?}"
    );
    choice().unwrap().popdown();

    // A negative word leaves out the most alike images (here 1 of 4) and
    // file names containing it.
    window.show_inline_search();
    entry.set_text("green -red");
    pump_until(|| {
        status_text().is_some_and(|t| t.contains("1 left out"))
            && !paths().contains(&root.join("one.png"))
    });
    entry.set_text("green -notes");
    pump_until(|| {
        let shown = paths();
        !shown.is_empty() && !shown.contains(&root.join("green-notes.png"))
    });

    // Escape closes the search, and its status line with it.
    window.close_browse_search();
    pump_until(|| window.imp().state.borrow().library.image_count() == 4);
    assert!(status_text().is_none(), "the old search's status is gone");
    window.close();
}

/// Retiring tags (Phase 5): unused manual tags are offered as buckets, and a
/// chosen one becomes a bucket with the same images; tag rows stay.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn unused_tags_are_offered_as_buckets() {
    let root = isolated_fixture("tag-offers");
    std::fs::create_dir_all(&root).unwrap();
    let mut images = Vec::new();
    for name in ["a.png", "b.png", "c.png"] {
        image::RgbImage::from_pixel(64, 48, image::Rgb([90, 120, 150]))
            .save(root.join(name))
            .unwrap();
        images.push(root.join(name));
    }
    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Test", root.clone(), FolderMode::TopLevel)
        .unwrap();
    settings.set_active_library_last_folder(Some(root.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1024, 600);
    window.present();
    pump_until(|| window.imp().state.borrow().library.image_count() == 3 && window.is_mapped());
    let tags = window.imp().state.borrow().tags.clone().unwrap();
    for path in &images {
        tags.add_tag(path, "mountain");
    }
    tags.add_tag(&images[0], "comics");
    let rows_before = {
        let mut rows = tags.stored_rows().unwrap();
        rows.sort();
        rows
    };

    window.offer_tags_as_buckets(false);
    pump_until(|| window.has_modal_sheet());
    let sheet = active_sheet(&window).unwrap();
    let rows = find_sharpr_rows(sheet.upcast_ref());
    let first = &rows[0];
    assert_eq!(
        row_title_text(first).as_deref(),
        Some("mountain"),
        "most images first"
    );
    assert_eq!(
        row_subtitle(sheet.upcast_ref(), "mountain").as_deref(),
        Some("3 images")
    );
    let create_btn = sheet_button(sheet.upcast_ref(), "Create Buckets");
    assert!(!create_btn.is_sensitive(), "nothing chosen yet");
    find_widgets::<gtk4::CheckButton>(first.upcast_ref())[0].set_active(true);
    pump_until(|| create_btn.is_sensitive());
    let settle = std::time::Instant::now();
    pump_until(|| settle.elapsed() > std::time::Duration::from_millis(400));
    screenshot(&window, &root.parent().unwrap().join("tag-offers.png"));
    create_btn.emit_clicked();
    pump_until(|| !window.has_modal_sheet());
    let index = window.imp().state.borrow().library_index.clone().unwrap();
    pump_until(|| {
        index
            .list_collections()
            .unwrap()
            .iter()
            .any(|c| c.name == "mountain")
    });
    let bucket = index
        .list_collections()
        .unwrap()
        .into_iter()
        .find(|c| c.name == "mountain")
        .unwrap();
    assert_eq!(
        crate::buckets::view(&index, bucket.id, std::slice::from_ref(&root), &[])
            .unwrap()
            .paths
            .len(),
        3
    );
    assert!(index
        .list_collections()
        .unwrap()
        .iter()
        .all(|c| c.name != "comics"));
    let mut rows_after = tags.stored_rows().unwrap();
    rows_after.sort();
    assert_eq!(rows_after, rows_before, "tag rows are untouched");
    window.close();
}

fn active_sheet(window: &SharprWindow) -> Option<gtk4::Box> {
    window.sheet_host().and_then(|h| h.card())
}

fn close_active_sheets(window: &SharprWindow) {
    if let Some(host) = window.sheet_host() {
        host.close_all();
    }
}

fn sheet_button(sheet: &gtk4::Widget, label: &str) -> gtk4::Button {
    find_widgets::<gtk4::Button>(sheet)
        .into_iter()
        .find(|b| b.label().as_deref() == Some(label))
        .unwrap_or_else(|| panic!("sheet button {label:?} not found"))
}

/// D65: the export sheet opens on the Edit Bench every time; this picks
/// "Folder only" and returns the confirm button.
fn export_to_folder_only(sheet: &gtk4::Widget) -> gtk4::Button {
    let named = |name: &str| {
        find_widgets::<gtk4::ToggleButton>(sheet)
            .into_iter()
            .find(|b| b.widget_name() == name)
            .unwrap_or_else(|| panic!("export toggle {name:?} not found"))
    };
    let confirm = || {
        find_widgets::<gtk4::Button>(sheet)
            .into_iter()
            .find(|b| b.widget_name() == "export-confirm")
            .expect("export confirm button")
    };
    let bench = named("export-dest-bench");
    if bench.is_sensitive() {
        assert!(bench.is_active(), "export defaults to the Edit Bench");
        assert_eq!(confirm().label().as_deref(), Some("Export to Edit Bench"));
    }
    named("export-dest-folder").set_active(true);
    assert!(!bench.is_active());
    let button = confirm();
    assert!(button
        .label()
        .is_some_and(|l| l.starts_with("Export to ") && l != "Export to Edit Bench"));
    button
}

fn find_sharpr_rows(widget: &gtk4::Widget) -> Vec<gtk4::Box> {
    find_widgets::<gtk4::Box>(widget)
        .into_iter()
        .filter(|b| b.has_css_class("sharpr-row"))
        .collect()
}

fn row_title_text(row: &gtk4::Box) -> Option<String> {
    find_widgets::<gtk4::Label>(row.upcast_ref())
        .into_iter()
        .find(|l| l.has_css_class("sharpr-row-title") || l.has_css_class("sharpr-prop-label"))
        .map(|l| l.text().to_string())
}

/// The subtitle/value of the first `.sharpr-row` titled `title` under `widget`.
fn row_subtitle(widget: &gtk4::Widget, title: &str) -> Option<String> {
    for row in find_sharpr_rows(widget) {
        if row_title_text(&row).as_deref() == Some(title) {
            return find_widgets::<gtk4::Label>(row.upcast_ref())
                .into_iter()
                .find(|l| {
                    l.has_css_class("sharpr-row-subtitle") || l.has_css_class("sharpr-prop-value")
                })
                .map(|l| l.text().to_string());
        }
    }
    None
}

/// The Library Overview shows the library's size, formats, copies, and
/// buckets (Phase 5).
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn library_overview_counts_the_library() {
    let root = isolated_fixture("overview");
    std::fs::create_dir_all(&root).unwrap();
    for (name, colour) in [("one.png", [200, 40, 40]), ("two.png", [40, 200, 40])] {
        image::RgbImage::from_pixel(64, 48, image::Rgb(colour))
            .save(root.join(name))
            .unwrap();
    }
    std::fs::copy(root.join("one.png"), root.join("one-copy.png")).unwrap();
    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Test", root.clone(), FolderMode::TopLevel)
        .unwrap();
    settings.set_active_library_last_folder(Some(root.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1024, 700);
    window.present();
    pump_until(|| window.imp().state.borrow().library.image_count() == 3 && window.is_mapped());
    let index = window.imp().state.borrow().library_index.clone().unwrap();
    crate::fingerprint::run_pass(
        &index,
        std::slice::from_ref(&root),
        &[],
        &[],
        &|| false,
        &|_| {},
    )
    .unwrap();

    crate::ui::library_overview::present(&window);
    pump_until(|| window.has_modal_sheet());
    let dialog: gtk4::Widget = active_sheet(&window).unwrap().upcast();
    pump_until(|| row_subtitle(&dialog, "Images").is_some_and(|s| s != "…"));
    assert!(row_subtitle(&dialog, "Images")
        .unwrap()
        .starts_with("3 images"));
    assert_eq!(row_subtitle(&dialog, "Formats").unwrap(), "PNG 3");
    assert_eq!(
        row_subtitle(&dialog, "Fingerprinted").unwrap(),
        "3 of 3 images"
    );
    assert_eq!(
        row_subtitle(&dialog, "Exact Copies").unwrap(),
        "1 group of identical files (1 extra)"
    );
    // While it stays open it counts again: a new image shows up.
    image::RgbImage::from_pixel(64, 48, image::Rgb([40, 40, 200]))
        .save(root.join("three.png"))
        .unwrap();
    pump_until(|| row_subtitle(&dialog, "Images").is_some_and(|s| s.starts_with("4 images")));
    let settle = std::time::Instant::now();
    pump_until(|| settle.elapsed() > std::time::Duration::from_millis(500));
    screenshot(
        &window,
        &root.parent().unwrap().join("library-overview.png"),
    );
    window.close();
}

/// Phase 6: the export dialog opens for the selection, and the background
/// job writes lossless WebP copies without touching the originals.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
#[allow(deprecated)] // Inspect GTK's native-chooser fallback in this process only.
fn export_formats_run_in_the_background() {
    let root = isolated_fixture("export");
    // Exercise the real FileDialog callbacks without driving a host portal.
    std::env::set_var("GDK_DEBUG", "no-portals");
    std::fs::create_dir_all(&root).unwrap();
    let mut sources = Vec::new();
    for (name, colour) in [("a.png", [200, 40, 40]), ("b.png", [40, 40, 200])] {
        image::RgbImage::from_pixel(96, 54, image::Rgb(colour))
            .save(root.join(name))
            .unwrap();
        sources.push(root.join(name));
    }
    let originals: Vec<Vec<u8>> = sources.iter().map(|p| std::fs::read(p).unwrap()).collect();
    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    let mut export_settings = settings.webp_export.clone();
    export_settings.dir = Some(root.clone());
    settings.set_webp_export(export_settings);
    settings.libraries.clear();
    settings
        .add_library("Test", root.clone(), FolderMode::TopLevel)
        .unwrap();
    settings.set_active_library_last_folder(Some(root.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1024, 600);
    window.present();
    pump_until(|| window.imp().state.borrow().library.image_count() == 2 && window.is_mapped());

    crate::ui::export_dialog::present(&window, sources.clone());
    pump_until(|| window.has_modal_sheet());
    let dialog = active_sheet(&window).unwrap();
    assert!(dialog.has_css_class("sharpr-sheet"));
    assert_eq!(
        window.sheet_host().unwrap().name(),
        Some(crate::ui::export_dialog::NAME)
    );
    pump_until(|| dialog.is_mapped());
    let main_surface = window.surface().unwrap();
    assert_eq!(
        dialog.native().unwrap().surface().as_ref(),
        Some(&main_surface)
    );
    assert!(!find_widgets::<gtk4::Popover>(window.upcast_ref())
        .iter()
        .any(|p| p.is_visible() && p.has_css_class("sharpr-picker")));
    for (theme, scheme) in [
        ("light-desktop", gtk4::InterfaceColorScheme::Default),
        ("dark", gtk4::InterfaceColorScheme::Dark),
    ] {
        gtk4::Settings::default()
            .unwrap()
            .set_gtk_interface_color_scheme(scheme);
        assert_dark();
        for (width, height) in [(1600, 900), (1024, 600)] {
            window.set_default_size(width, height);
            pump_until(|| window.width() == width && window.height() == height);
            settle(250);
            let bounds = dialog.compute_bounds(&window).unwrap();
            assert!(bounds.width() <= width as f32 && bounds.height() <= height as f32);
            screenshot(
                &window,
                &root
                    .parent()
                    .unwrap()
                    .join(format!("export-{theme}-{width}.png")),
            );
        }
    }
    let button = |sheet: &gtk4::Box, label: &str| sheet_button(sheet.upcast_ref(), label);
    button(&dialog, "Cancel").emit_clicked();
    pump_until(|| !window.has_modal_sheet());
    crate::ui::export_dialog::present(&window, sources.clone());
    pump_until(|| window.has_modal_sheet());
    let dialog = active_sheet(&window).unwrap();
    settle(400);
    let backdrop = window.sheet_host().unwrap().widget().clone();
    let controllers = backdrop.observe_controllers();
    let outside = (0..controllers.n_items())
        .filter_map(|i| controllers.item(i).and_downcast::<gtk4::GestureClick>())
        .next()
        .unwrap();
    let center = dialog.compute_bounds(&backdrop).unwrap().center();
    outside.emit_by_name::<()>(
        "pressed",
        &[&1i32, &f64::from(center.x()), &f64::from(center.y())],
    );
    assert_eq!(active_sheet(&window).as_ref(), Some(&dialog));
    outside.emit_by_name::<()>("pressed", &[&1i32, &4.0f64, &4.0f64]);
    pump_until(|| !window.has_modal_sheet());
    crate::ui::export_dialog::present(&window, sources.clone());
    pump_until(|| window.has_modal_sheet());
    let dialog = active_sheet(&window).unwrap();
    let confirm = export_to_folder_only(dialog.upcast_ref());
    let picker = find_widgets::<gtk4::DropDown>(dialog.upcast_ref())
        .into_iter()
        .find(|w| w.widget_name() == "output-format")
        .unwrap();
    assert_eq!(
        picker.selected(),
        0,
        "PNG is the default on an upgraded installation"
    );
    picker.set_selected(1);
    let lossless = find_widgets::<gtk4::CheckButton>(dialog.upcast_ref())
        .into_iter()
        .find(|row| row.widget_name() == "export-lossless")
        .unwrap();
    lossless.set_active(false);
    let quality = find_widgets::<gtk4::SpinButton>(dialog.upcast_ref())
        .into_iter()
        .find(|row| row.widget_name() == "export-quality")
        .unwrap();
    quality.set_value(83.0);
    let native_chooser = || {
        gtk4::Window::toplevels()
            .iter::<glib::Object>()
            .filter_map(Result::ok)
            .filter_map(|w| w.downcast::<gtk4::FileChooserDialog>().ok())
            .find(|w| w.is_visible())
    };
    let out = root.join("export-out");
    std::fs::create_dir_all(&out).unwrap();
    for response in [gtk4::ResponseType::Cancel, gtk4::ResponseType::Accept] {
        button(&dialog, "Choose…").emit_clicked();
        pump_until(|| native_chooser().is_some());
        let chooser = native_chooser().unwrap();
        if response == gtk4::ResponseType::Accept {
            // FileDialog applies its initial folder asynchronously. Wait for
            // that before navigating, or it can replace our test selection.
            pump_until(|| chooser.current_folder().and_then(|f| f.path()).as_ref() == Some(&root));
            chooser
                .set_current_folder(Some(&gio::File::for_path(&out)))
                .unwrap();
            pump_until(|| chooser.file().and_then(|f| f.path()).as_ref() == Some(&out));
        }
        chooser.response(response);
        pump_until(|| !chooser.is_visible());
        settle(200);
        assert!(
            active_sheet(&window).as_ref() == Some(&dialog) && dialog.is_mapped(),
            "the same export sheet must stay mapped after the chooser: {response:?}"
        );
        assert!(!lossless.is_active(), "folder choice keeps edited options");
        assert_eq!(quality.value(), 83.0);
    }
    assert!(find_widgets::<gtk4::Label>(dialog.upcast_ref())
        .iter()
        .any(|r| r.text().ends_with("/export-out")));
    // Use lossless export below for an exact decoded-pixel comparison.
    lossless.set_active(true);
    find_widgets::<gtk4::CheckButton>(dialog.upcast_ref())
        .into_iter()
        .find(|row| row.widget_name() == "export-fit")
        .unwrap()
        .set_active(true);
    for row in find_widgets::<gtk4::SpinButton>(dialog.upcast_ref()) {
        if row.widget_name() == "export-width" || row.widget_name() == "export-height" {
            row.set_value(48.0);
        }
    }
    // The whole folder, so an export never lands somewhere unexpected.
    assert_eq!(
        confirm.label().as_deref(),
        Some(format!("Export to {}", out.display()).as_str())
    );
    confirm.emit_clicked();
    pump_until(|| !window.has_modal_sheet());
    assert_eq!(
        window
            .app_state()
            .borrow()
            .settings
            .webp_export
            .dir
            .as_ref(),
        Some(&out)
    );
    pump_until(|| out.join("a.webp").exists() && out.join("b.webp").exists());
    let exported = image::open(out.join("a.webp")).unwrap();
    assert_eq!((exported.width(), exported.height()), (48, 27), "fitted");
    assert!(exported.to_rgb8().pixels().all(|p| p.0 == [200, 40, 40]));
    for (source, original) in sources.iter().zip(&originals) {
        assert_eq!(&std::fs::read(source).unwrap(), original);
    }
    window.close();
}

/// Phase 7: "Find Copies…" groups identical files, keeps the first, and
/// trashes only what the user confirms. (The isolated `XDG_DATA_HOME` holds
/// the test's trash.)
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn copies_are_found_and_trashed_only_on_request() {
    let root = isolated_fixture("copies");
    std::fs::create_dir_all(&root).unwrap();
    image::RgbImage::from_pixel(96, 54, image::Rgb([30, 140, 90]))
        .save(root.join("keep.png"))
        .unwrap();
    std::fs::copy(root.join("keep.png"), root.join("keep copy.png")).unwrap();
    image::RgbImage::from_pixel(96, 54, image::Rgb([200, 30, 30]))
        .save(root.join("other.png"))
        .unwrap();
    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Test", root.clone(), FolderMode::TopLevel)
        .unwrap();
    settings.set_active_library_last_folder(Some(root.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1024, 700);
    window.present();
    pump_until(|| window.imp().state.borrow().library.image_count() == 3 && window.is_mapped());
    let index = window.imp().state.borrow().library_index.clone().unwrap();
    crate::fingerprint::run_pass(
        &index,
        std::slice::from_ref(&root),
        &[],
        &[],
        &|| false,
        &|_| {},
    )
    .unwrap();

    crate::ui::copies_dialog::present(&window);
    pump_until(|| window.has_modal_sheet());
    let dialog: gtk4::Widget = active_sheet(&window).unwrap().upcast();
    pump_until(|| row_subtitle(&dialog, "keep copy.png").is_some());
    assert!(
        row_subtitle(&dialog, "other.png").is_none(),
        "a different picture"
    );
    // Nothing is ticked at first; the buttons tick the extras or nothing.
    fn descendants(widget: &gtk4::Widget, out: &mut Vec<gtk4::Widget>) {
        let mut child = widget.first_child();
        while let Some(c) = child {
            out.push(c.clone());
            descendants(&c, out);
            child = c.next_sibling();
        }
    }
    let mut all = Vec::new();
    descendants(&dialog, &mut all);
    let checks: Vec<gtk4::CheckButton> = all
        .iter()
        .filter_map(|w| w.clone().downcast::<gtk4::CheckButton>().ok())
        .collect();
    let ticked = || checks.iter().filter(|c| c.is_active()).count();
    assert_eq!(checks.len(), 2, "one group of two");
    assert_eq!(ticked(), 0, "nothing is ticked for deletion");
    let button = |label: &str| {
        all.iter()
            .filter_map(|w| w.clone().downcast::<gtk4::Button>().ok())
            .find(|b| b.label().as_deref() == Some(label))
            .unwrap()
    };
    button("Select All Extras").emit_clicked();
    assert_eq!(ticked(), 1, "every file but the one to keep");
    assert!(!checks[0].is_active(), "the keeper stays unticked");
    let settle = std::time::Instant::now();
    pump_until(|| settle.elapsed() > std::time::Duration::from_millis(500));
    screenshot(&window, &root.parent().unwrap().join("copies.png"));
    button("Select None").emit_clicked();
    assert_eq!(ticked(), 0);
    // "Compare" opens the group there; dismissing the copy and pressing
    // Done comes back with it ticked and the keeper not.
    button("Compare").emit_clicked();
    pump_until(|| window.imp().state.borrow().scope == ViewScope::Compare);
    let page = window.imp().compare_page.borrow().clone().unwrap();
    pump_until(|| page.survivors().len() == 2);
    page.handle_key(gdk4::Key::bracketright, gdk4::ModifierType::empty());
    page.close();
    pump_until(|| window.has_modal_sheet());
    assert_eq!(ticked(), 1);
    assert!(!checks[0].is_active(), "the survivor is not ticked");
    assert!(
        !window.imp().state.borrow().selection.explicit,
        "browsing selection untouched"
    );
    button("Select None").emit_clicked();
    assert!(
        root.join("keep copy.png").exists(),
        "nothing moves before confirming"
    );
    close_active_sheets(&window);

    let stamp = |name: &str| {
        let path = root.join(name);
        let stamp = crate::fingerprint::file_stamp(&std::fs::metadata(&path).unwrap());
        (path, stamp)
    };
    window.trash_copies(vec![crate::copies::TrashGroup {
        extras: vec![stamp("keep copy.png")],
        kept: vec![stamp("keep.png")],
    }]);
    pump_until(|| !root.join("keep copy.png").exists());
    assert!(root.join("keep.png").exists());
    assert!(root.join("other.png").exists());
    pump_until(|| window.imp().state.borrow().library.image_count() == 2);
    window.close();
}

/// Phase 8 acceptance: five images narrow down to one; zoom lock keeps the
/// same view when flipping; the split works while zoomed; leaving Compare
/// selects the survivors.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn compare_narrows_five_images_to_one() {
    let root = isolated_fixture("compare");
    std::fs::create_dir_all(&root).unwrap();
    let colours = [
        [200, 40, 40],
        [40, 200, 40],
        [40, 40, 200],
        [200, 200, 40],
        [40, 200, 200],
    ];
    let mut paths = Vec::new();
    for (i, colour) in colours.iter().enumerate() {
        let path = root.join(format!("{i}.png"));
        image::RgbImage::from_fn(320, 180, |x, _| {
            image::Rgb(if x < 160 {
                *colour
            } else {
                [colour[2], colour[0], colour[1]]
            })
        })
        .save(&path)
        .unwrap();
        paths.push(path);
    }
    let originals: Vec<Vec<u8>> = paths.iter().map(|p| std::fs::read(p).unwrap()).collect();
    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Test", root.clone(), FolderMode::TopLevel)
        .unwrap();
    settings.set_active_library_last_folder(Some(root.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1024, 600);
    window.present();
    pump_until(|| window.imp().state.borrow().library.image_count() == 5 && window.is_mapped());

    let filmstrip = window.imp().filmstrip.borrow().clone().unwrap();
    // Ctrl+A from the focused filmstrip list reaches the window's shortcut,
    // which selects every image (user test of `ef91d32`: the list's own
    // Ctrl+A swallowed it).
    filmstrip.imp().list_view.grab_focus();
    assert!(
        !window_shortcut(&window, "<Control><Shift>c"),
        "one image cannot open Compare"
    );
    let handled_by = bubble_ctrl_a(filmstrip.imp().list_view.upcast_ref());
    assert_eq!(
        handled_by.as_ref(),
        Some(window.upcast_ref::<gtk4::Widget>()),
        "Ctrl+A is handled by the window, not the list"
    );
    assert_eq!(window.imp().state.borrow().selection.selected_count(), 5);
    window.show_inline_search();
    window
        .imp()
        .inline_search_entry
        .borrow()
        .as_ref()
        .unwrap()
        .grab_focus();
    super::gtk_tests::settle(150);
    assert!(
        !window_shortcut(&window, "<Control><Shift>c"),
        "typing keeps its shortcut keys"
    );
    filmstrip.imp().list_view.grab_focus();
    super::gtk_tests::settle(150);
    let blocker = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    window.present_sheet(crate::ui::sheet_host::Sheet::new(
        "test-modal",
        "Test",
        &blocker,
    ));
    pump_until(|| window.has_modal_sheet());
    assert!(
        !window_shortcut(&window, "<Control><Shift>c"),
        "a modal sheet blocks Compare"
    );
    window.close_sheet();
    pump_until(|| !window.has_modal_sheet());
    filmstrip.imp().list_view.grab_focus();
    super::gtk_tests::settle(250);
    window.imp().crop_preparing.set(true);
    assert!(
        !window_shortcut(&window, "<Control><Shift>c"),
        "crop preparation blocks Compare"
    );
    window.imp().crop_preparing.set(false);
    assert!(
        window_shortcut(&window, "<Control><Shift>c"),
        "two or more selected images open Compare"
    );
    let page = window.imp().compare_page.borrow().clone().unwrap();
    pump_until(|| page.survivors().len() == 5);
    let view = page.view();
    pump_until(|| page.imp().shown.borrow().iter().all(Option::is_some));

    // Zoom lock: at 100%, flipping shows the same region.
    view.set_mode(crate::ui::compare_view::Mode::Flip);
    view.set_zoom(Some(1.0));
    let before = view.views();
    view.flip();
    assert_eq!(view.views(), before);
    assert_eq!(before[0], before[1], "one shared view while locked");
    // The split moves at any zoom.
    view.set_mode(crate::ui::compare_view::Mode::Split);
    view.set_split(0.3);
    assert!((view.split() - 0.3).abs() < 1e-9);
    view.set_zoom(None);
    let stack = window.imp().content_stack.borrow().clone().unwrap();
    let settle = std::time::Instant::now();
    pump_until(|| {
        !stack.is_transition_running() && settle.elapsed() > std::time::Duration::from_millis(500)
    });
    screenshot(&window, &root.parent().unwrap().join("compare-split.png"));

    assert!(super::file_actions_blocked(window.upcast_ref()));
    let inner = window
        .imp()
        .presentation_inner_split
        .borrow()
        .clone()
        .unwrap();
    assert!(!inner.shows_sidebar(), "the filmstrip makes way");
    // The focus moved into Compare, off the filmstrip.
    let focus = gtk4::prelude::GtkWindowExt::focus(&window).expect("something has focus");
    assert!(
        focus.is_ancestor(&page) || focus == *page.upcast_ref::<gtk4::Widget>(),
        "focus is on {focus:?}"
    );
    // A thumbnail's halves send it to that side (D45); there is no
    // standing Replace target.
    use crate::ui::compare_item::Side;
    let candidates = &page.imp().candidates;
    assert_eq!(candidates.store.n_items(), 5);
    assert!(candidates.root.is_visible(), "the strip shows with five");
    let shown = |side: usize| page.imp().shown.borrow()[side].clone();
    pump_until(|| candidates.half(3, Side::Right).is_some());
    candidates.half(3, Side::Right).unwrap().emit_clicked();
    pump_until(|| shown(1).as_ref() == Some(&paths[3]));
    assert_eq!(page.survivors(), paths, "choosing dismisses nobody");
    // Sending the right image to the left swaps the pair.
    candidates.half(3, Side::Left).unwrap().emit_clicked();
    pump_until(|| shown(0).as_ref() == Some(&paths[3]));
    assert_eq!(shown(1).as_ref(), Some(&paths[0]));
    // Enter on a thumbnail sends it to the right.
    candidates.list.emit_by_name::<()>("activate", &[&2u32]);
    pump_until(|| shown(1).as_ref() == Some(&paths[2]));
    // From the keyboard: L and R send the focused thumbnail to that side;
    // the arrows still move along the strip.
    candidates.list.grab_focus();
    candidates
        .list
        .scroll_to(4, gtk4::ListScrollFlags::FOCUS, None);
    pump_until(|| candidates.focused_number() == Some(4));
    super::gtk_tests::settle(200);
    screenshot(
        &window,
        &root.parent().unwrap().join("compare-halves-focus.png"),
    );
    let none = gdk4::ModifierType::empty();
    assert_eq!(page.handle_key(gdk4::Key::l, none), glib::Propagation::Stop);
    pump_until(|| shown(0).as_ref() == Some(&paths[4]));
    assert_eq!(page.handle_key(gdk4::Key::r, none), glib::Propagation::Stop);
    pump_until(|| shown(1).as_ref() == Some(&paths[4]));
    assert_eq!(
        page.handle_key(gdk4::Key::Left, none),
        glib::Propagation::Proceed
    );
    assert_eq!(page.survivors(), paths, "choosing dismisses nobody");
    page.choose(Side::Left, 0);
    page.choose(Side::Right, 1);
    pump_until(|| shown(0).as_ref() == Some(&paths[0]) && shown(1).as_ref() == Some(&paths[1]));
    // Cold-cache rows acquire actual thumbnails off-thread.
    pump_until(|| {
        find_widgets::<gtk4::Picture>(&candidates.root.clone().upcast())
            .iter()
            .filter(|p| p.paintable().is_some())
            .count()
            == 5
    });
    for (theme, scheme) in [
        ("light-desktop", gtk4::InterfaceColorScheme::Default),
        ("dark", gtk4::InterfaceColorScheme::Dark),
    ] {
        gtk4::Settings::default()
            .unwrap()
            .set_gtk_interface_color_scheme(scheme);
        assert_dark();
        for (width, height) in [(1024, 600), (1600, 900)] {
            window.set_default_size(width, height);
            pump_until(|| window.width() == width && window.height() == height);
            super::gtk_tests::settle(200);
            screenshot(
                &window,
                &root
                    .parent()
                    .unwrap()
                    .join(format!("compare-candidates-{theme}-{width}.png")),
            );
            // Item 33 (D45): the layout in each mode.
            for (mode, name) in [(1, "split"), (2, "flip"), (0, "side-by-side")] {
                page.imp().mode_buttons.borrow()[mode].set_active(true);
                super::gtk_tests::settle(200);
                screenshot(
                    &window,
                    &root
                        .parent()
                        .unwrap()
                        .join(format!("compare-five-{name}-{theme}-{width}.png")),
                );
            }
        }
    }
    let all = page.survivors();
    page.keep(crate::ui::compare_item::Side::Left);
    assert_eq!(candidates.store.n_items(), 4);
    page.undo();
    assert_eq!(candidates.store.n_items(), 5);
    assert_eq!(page.survivors(), all, "Undo restores original order");
    candidates.list.grab_focus();
    assert_eq!(
        window.handle_mode_key(gdk4::Key::Right, gdk4::ModifierType::empty()),
        glib::Propagation::Proceed
    );
    assert_eq!(
        page.survivors(),
        all,
        "candidate navigation cannot pick a winner"
    );
    page.view().grab_focus();
    for key in [
        gdk4::Key::bracketleft,
        gdk4::Key::bracketright,
        gdk4::Key::bracketleft,
    ] {
        assert_eq!(page.handle_key(key, none), glib::Propagation::Stop);
    }
    // With two left there is nothing to swap in: the strip makes way.
    assert_eq!(page.survivors().len(), 2);
    assert!(!candidates.root.is_visible(), "no strip with two left");
    assert!(page.imp().keep_bar.is_visible());
    for (width, height) in [(1024, 600), (1600, 900)] {
        window.set_default_size(width, height);
        pump_until(|| window.width() == width && window.height() == height);
        for (mode, name) in [(1, "split"), (2, "flip"), (0, "side-by-side")] {
            page.imp().mode_buttons.borrow()[mode].set_active(true);
            super::gtk_tests::settle(200);
            screenshot(
                &window,
                &root
                    .parent()
                    .unwrap()
                    .join(format!("compare-two-{name}-{width}.png")),
            );
        }
    }
    window.set_default_size(1024, 600);
    page.handle_key(gdk4::Key::bracketright, none);
    assert_eq!(page.survivors().len(), 1, "five narrow down to one");
    assert!(!page.imp().keep_bar.is_visible());
    assert!(page.imp().last_line.is_visible(), "the last image says so");
    super::gtk_tests::settle(200);
    screenshot(&window, &root.parent().unwrap().join("compare-last.png"));
    assert_eq!(
        view.mode(),
        crate::ui::compare_view::Mode::Flip,
        "the last image fills the canvas"
    );
    assert!(!view.flipped());
    let winner = page.survivors()[0].clone();
    page.close();
    pump_until(|| window.imp().state.borrow().scope != ViewScope::Compare);
    let st = window.imp().state.borrow();
    assert_eq!(
        st.selection.selected_paths_in_order(&st.library, &[]),
        vec![winner.clone()],
        "the survivor stays selected"
    );
    drop(st);

    // Switching the content away (as searching or opening a folder does)
    // closes Compare properly, keeping who was left.
    filmstrip.select_all();
    gio::prelude::ActionGroupExt::activate_action(&window, "compare", None);
    pump_until(|| page.survivors().len() == 5);
    page.handle_key(gdk4::Key::bracketright, none);
    stack.set_visible_child_name("viewer");
    pump_until(|| window.imp().state.borrow().scope != ViewScope::Compare);
    assert_eq!(window.imp().state.borrow().selection.selected_count(), 4);
    assert!(page.survivors().is_empty(), "Compare was closed");
    assert!(!super::file_actions_blocked(window.upcast_ref()));
    assert!(inner.shows_sidebar(), "the filmstrip is back");

    // A large candidate set creates only visible row widgets. Scrolling and
    // starting another session must not apply an earlier session's thumbnails.
    let many: Vec<_> = (0..500)
        .map(|i| {
            let path = root.join(format!("candidate-{i:04}.png"));
            std::fs::hard_link(&paths[i % paths.len()], &path).unwrap();
            path
        })
        .collect();
    window.enter_compare_mode(many);
    pump_until(|| page.imp().candidates.store.n_items() == 500);
    super::gtk_tests::settle(200);
    let widgets = find_widgets::<gtk4::Picture>(&page.imp().candidates.root.clone().upcast());
    assert!(
        widgets.len() < 500,
        "candidate rows are virtualized, got {}",
        widgets.len()
    );
    assert!(
        widgets.iter().filter(|p| p.paintable().is_some()).count() < 50,
        "only visible candidates request thumbnail decodes"
    );
    page.imp()
        .candidates
        .list
        .scroll_to(499, gtk4::ListScrollFlags::FOCUS, None);
    super::gtk_tests::settle(200);
    page.imp()
        .candidates
        .list
        .emit_by_name::<()>("activate", &[&499u32]);
    assert!(page.imp().shown.borrow()[1]
        .as_ref()
        .unwrap()
        .ends_with("candidate-0499.png"));
    page.close();
    window.enter_compare_mode(paths.clone());
    assert_eq!(page.imp().candidates.store.n_items(), 5);
    super::gtk_tests::settle(200);
    page.close();

    for (path, original) in paths.iter().zip(&originals) {
        assert_eq!(
            &std::fs::read(path).unwrap(),
            original,
            "Compare changes no file"
        );
    }
    window.close();
}

/// Item 33 (D45): each image's caption sits in its outer corner with its
/// filename, resolution, format and file size, the larger resolution
/// marked; an image that can't be read shows its error in its own half and
/// can't be kept, while the other side still can; Flip shows the shown
/// image's caption only. No file changes.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn compare_shows_captions_and_errors_in_the_image() {
    use crate::ui::compare_item::Side;
    let root = isolated_fixture("compare-captions");
    std::fs::create_dir_all(&root).unwrap();
    let big = root.join("big.png");
    let small = root.join("small.png");
    let broken = root.join("broken.png");
    image::RgbImage::from_pixel(1600, 1200, image::Rgb([30, 140, 90]))
        .save(&big)
        .unwrap();
    image::RgbImage::from_pixel(800, 600, image::Rgb([140, 30, 90]))
        .save(&small)
        .unwrap();
    std::fs::write(&broken, b"not a picture").unwrap();
    let paths = vec![big.clone(), small.clone(), broken.clone()];
    let originals: Vec<_> = paths.iter().map(|p| std::fs::read(p).unwrap()).collect();
    gtk4::init().unwrap();
    crate::register_resources();
    let page = crate::ui::compare_page::ComparePage::new();
    let host = gtk4::Window::new();
    host.set_default_size(1024, 600);
    host.set_child(Some(&page));
    host.present();
    pump_until(|| page.view().width() > 0);
    page.start(paths.clone());
    let captions = &page.imp().captions;
    pump_until(|| {
        captions[0].resolution.text() == "1600 × 1200"
            && captions[1].resolution.text() == "800 × 600"
    });
    assert_eq!(captions[0].name.text(), "big.png");
    assert_eq!(captions[1].name.text(), "small.png");
    assert!(
        captions[0].details.text().starts_with(" · PNG · "),
        "{}",
        captions[0].details.text()
    );
    assert!(
        captions[0].resolution.has_css_class("marked"),
        "more pixels"
    );
    assert!(!captions[1].resolution.has_css_class("marked"));
    assert!(captions[0].root.is_visible() && captions[1].root.is_visible());
    assert_eq!(captions[0].root.halign(), gtk4::Align::Start);
    assert_eq!(captions[1].root.halign(), gtk4::Align::End);
    assert!(
        !captions[0].root.can_target(),
        "pan and zoom reach the canvas"
    );

    // The broken file on the right: its error shows in its half, and only
    // its Keep stands down.
    page.choose(Side::Right, 2);
    pump_until(|| page.imp().failed.get()[1]);
    assert!(captions[1].error.is_visible());
    assert!(captions[1].error.text().contains("Could not load"));
    assert_eq!(captions[1].resolution.text(), "Could not load");
    assert!(!captions[0].error.is_visible());
    assert!(!page.imp().keep[1].is_sensitive());
    assert!(page.imp().keep[0].is_sensitive());
    assert!(
        !captions[0].resolution.has_css_class("marked"),
        "nothing to be better than"
    );
    let none = gdk4::ModifierType::empty();
    assert_eq!(
        page.handle_key(gdk4::Key::Right, none),
        glib::Propagation::Stop
    );
    assert_eq!(page.survivors().len(), 3, "the broken side can't be kept");
    page.handle_key(gdk4::Key::Left, none);
    assert_eq!(page.survivors(), vec![big.clone(), small.clone()]);
    page.undo();
    pump_until(|| page.imp().failed.get()[1]);

    // Flip: only the shown image's caption and error.
    page.imp().mode_buttons.borrow()[2].set_active(true);
    assert!(captions[0].root.is_visible());
    assert!(!captions[1].root.is_visible() && !captions[1].column.is_visible());
    page.handle_key(gdk4::Key::space, none);
    assert!(!captions[0].root.is_visible());
    assert!(captions[1].root.is_visible() && captions[1].column.is_visible());
    page.close();
    host.close();
    for (path, bytes) in paths.iter().zip(originals) {
        assert_eq!(
            std::fs::read(path).unwrap(),
            bytes,
            "Compare changes no file"
        );
    }
}

/// Item 8: Compare decodes at most one image per side at a time, drops the
/// ones a quick choice supersedes, and holds a screen-sized preview at Fit
/// that becomes the full image only once zoomed in.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn compare_bounds_decodes_and_previews_at_fit() {
    use crate::ui::compare_item::Side;
    let root = isolated_fixture("compare-decodes");
    std::fs::create_dir_all(&root).unwrap();
    let mut paths = Vec::new();
    for i in 0..8u8 {
        let path = root.join(format!("{i}.png"));
        image::RgbImage::from_pixel(64, 48, image::Rgb([i * 30, 80, 200]))
            .save(&path)
            .unwrap();
        paths.push(path);
    }
    let big = root.join("big.png");
    image::RgbImage::from_pixel(5000, 1000, image::Rgb([30, 140, 90]))
        .save(&big)
        .unwrap();
    gtk4::init().unwrap();
    crate::register_resources();

    let page = crate::ui::compare_page::ComparePage::new();
    let host = gtk4::Window::new();
    host.set_default_size(1024, 600);
    host.set_child(Some(&page));
    host.present();
    pump_until(|| page.view().width() > 0);
    crate::ui::compare_page::probe::reset();
    page.start(paths.clone());
    // Seven quick choices before any decode can finish.
    for number in 2..8 {
        page.choose(Side::Right, number);
    }
    pump_until(|| {
        let view = page.view();
        view.texture_size(0).is_some() && view.texture_size(1).is_some()
    });
    settle(600);
    let (peak, started) = crate::ui::compare_page::probe::counts();
    assert!(peak <= 2, "one decode per side at most, saw {peak} at once");
    assert!(
        started <= 4,
        "superseded decodes are dropped, {started} started"
    );
    assert!(page.imp().shown.borrow()[1]
        .as_ref()
        .unwrap()
        .ends_with("7.png"));

    // Fit holds a preview; the full pixels arrive only once zoomed in.
    page.start(vec![big.clone(), paths[0].clone()]);
    pump_until(|| page.view().texture_size(0).is_some());
    let (width, _) = page.view().texture_size(0).unwrap();
    assert!(
        width <= 2560,
        "Fit shows a preview, got {width} pixels wide"
    );
    page.view().set_zoom(Some(2.0));
    pump_until(|| page.view().texture_size(0) == Some((5000, 1000)));
    // Back at Fit the full pixels are given up for the preview.
    page.view().set_zoom(None);
    pump_until(|| page.view().texture_size(0).is_some_and(|(w, _)| w <= 2560));
}

/// A minus word typed last becomes a chip when Enter is pressed, as it
/// does after a space.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn enter_turns_a_final_minus_word_into_a_chip() {
    let root = isolated_fixture("minus-chip");
    std::fs::create_dir_all(&root).unwrap();
    image::RgbImage::from_pixel(64, 36, image::Rgb([90, 90, 90]))
        .save(root.join("tower.png"))
        .unwrap();
    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Test", root.clone(), FolderMode::TopLevel)
        .unwrap();
    settings.set_active_library_last_folder(Some(root.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.present();
    pump_until(|| window.imp().state.borrow().library.image_count() == 1 && window.is_mapped());

    let entry = window.imp().inline_search_entry.borrow().clone().unwrap();
    entry.set_text("tower -water");
    entry.emit_activate();
    let chips = window.imp().browse_options.borrow().chips.chips.clone();
    assert_eq!(
        chips,
        vec![crate::model::search_query::Chip::Without("water".into())]
    );
    assert_eq!(entry.text(), "tower");
    // Plain words stay in the box.
    entry.emit_activate();
    assert_eq!(entry.text(), "tower");
    window.close();
}

/// D25: Delete trashes at once, and Undo puts the image back where it was,
/// never over a file that has since taken its name. (The isolated
/// `XDG_DATA_HOME` holds the test's trash.)
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn filmstrip_trash_can_be_undone() {
    let root = isolated_fixture("trash-undo");
    std::fs::create_dir_all(&root).unwrap();
    for (name, colour) in [
        ("a.png", [200, 40, 40]),
        ("b.png", [40, 200, 40]),
        ("c.png", [40, 40, 200]),
    ] {
        image::RgbImage::from_pixel(96, 54, image::Rgb(colour))
            .save(root.join(name))
            .unwrap();
    }
    let (a, b) = (root.join("a.png"), root.join("b.png"));
    let (a_bytes, b_bytes) = (std::fs::read(&a).unwrap(), std::fs::read(&b).unwrap());
    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Test", root.clone(), FolderMode::TopLevel)
        .unwrap();
    settings.set_active_library_last_folder(Some(root.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1024, 600);
    window.present();
    let count = || window.imp().state.borrow().library.image_count();
    pump_until(|| count() == 3 && window.is_mapped());
    let state = window.app_state();

    window.trash_paths(vec![a.clone()]);
    // The worker trashes; the view drops the image once it reports.
    pump_until(|| !a.exists() && count() == 2);
    window.restore_trashed(vec![a.clone()]);
    pump_until(|| {
        a.exists()
            && count() == 3
            && state.borrow().library.selected_entry().map(|e| e.path()) == Some(a.clone())
    });
    assert_eq!(std::fs::read(&a).unwrap(), a_bytes, "back unchanged");

    // A new file at the name stays; the trashed one waits in the trash.
    window.trash_paths(vec![b.clone()]);
    pump_until(|| !b.exists() && count() == 2);
    std::fs::write(&b, b"a new file").unwrap();
    assert_eq!(
        crate::file_ops::restore_from_trash(&b).unwrap_err(),
        "another file now has its name"
    );
    assert_eq!(std::fs::read(&b).unwrap(), b"a new file");
    std::fs::remove_file(&b).unwrap();
    crate::file_ops::restore_from_trash(&b).unwrap();
    assert_eq!(std::fs::read(&b).unwrap(), b_bytes, "still restorable");
    window.close();
}

/// Sky top, sky horizon, sun, near ridge.
type Palette = [[u8; 3]; 4];

/// A generated landscape for screenshots: a sky gradient, a sun, and two
/// ridges of hills.
fn scene(width: u32, height: u32, palette: Palette, phase: f32) -> image::RgbImage {
    let mix = |a: [u8; 3], b: [u8; 3], t: f32| {
        image::Rgb([0, 1, 2].map(|i| (a[i] as f32 + (b[i] as f32 - a[i] as f32) * t) as u8))
    };
    let (w, h) = (width as f32, height as f32);
    let (sun_x, sun_y, sun_r) = (w * (0.3 + 0.4 * phase), h * 0.42, h.min(w) * 0.09);
    image::RgbImage::from_fn(width, height, |x, y| {
        let (fx, fy) = (x as f32, y as f32);
        let ridge = |base: f32, amp: f32, freq: f32| {
            h * base
                + amp
                    * h
                    * ((fx / w * freq + phase * 6.0).sin() * 0.6
                        + (fx / w * freq * 2.3).cos() * 0.4)
        };
        if fy > ridge(0.78, 0.05, 9.0) {
            return mix(palette[3], [8, 8, 12], (fy / h - 0.75) * 2.0);
        }
        if fy > ridge(0.62, 0.07, 5.0) {
            return mix(palette[3], palette[1], 0.45);
        }
        let d = ((fx - sun_x).powi(2) + (fy - sun_y).powi(2)).sqrt();
        if d < sun_r {
            return image::Rgb(palette[2]);
        }
        let sky = mix(palette[0], palette[1], (fy / (h * 0.7)).min(1.0));
        let glow = (1.0 - (d / (sun_r * 5.0))).max(0.0) * 0.5;
        mix([sky.0[0], sky.0[1], sky.0[2]], palette[2], glow)
    })
}

/// Every widget of type `T` under `root`, popovers included.
fn find_widgets<T: IsA<gtk4::Widget>>(root: &gtk4::Widget) -> Vec<T> {
    let mut found = Vec::new();
    let mut child = root.first_child();
    while let Some(c) = child {
        if let Ok(t) = c.clone().downcast::<T>() {
            found.push(t);
        }
        found.extend(find_widgets::<T>(&c));
        child = c.next_sibling();
    }
    found
}

/// Runs every event the main loop has ready, without waiting for more.
fn drain_main_loop() {
    let context = glib::MainContext::default();
    while context.iteration(false) {}
}

fn settle(ms: u64) {
    let until = std::time::Instant::now() + std::time::Duration::from_millis(ms);
    pump_until(|| std::time::Instant::now() > until);
}

/// D36: Ctrl+G toggles the 16:9 guide without touching files, and the guide
/// stays 16:9 and inside the image at Fit across images and window sizes.
/// D38: zooming leaves it where it is on screen.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn guide_toggles_and_tracks_the_displayed_image() {
    let root = isolated_fixture("guide");
    std::fs::create_dir_all(&root).unwrap();
    let sizes = [(320, 90), (320, 240), (180, 320), (320, 180), (200, 200)];
    let mut paths = Vec::new();
    for (i, (w, h)) in sizes.iter().enumerate() {
        let path = root.join(format!("{i}.png"));
        image::RgbImage::from_pixel(*w, *h, image::Rgb([90, 120, 200]))
            .save(&path)
            .unwrap();
        paths.push(path);
    }
    let originals: Vec<Vec<u8>> = paths.iter().map(|p| std::fs::read(p).unwrap()).collect();
    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Test", root.clone(), FolderMode::TopLevel)
        .unwrap();
    settings.set_active_library_last_folder(Some(root.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1024, 600);
    window.present();
    pump_until(|| window.imp().state.borrow().library.image_count() == 5 && window.is_mapped());
    let viewer = window.imp().viewer.borrow().clone().unwrap();

    assert!(!viewer.guide_visible());
    assert!(window_shortcut(&window, "<Control>g"));
    assert!(viewer.guide_visible());

    for (path, (w, h)) in paths.iter().zip(sizes) {
        for (win_w, win_h) in [(1024, 600), (1280, 720), (1024, 600)] {
            window.set_default_size(win_w, win_h);
            viewer.load_image(path.clone());
            pump_until(|| viewer.imp().picture.paintable().is_some());
            settle(300);
            let mut at_fit = None;
            for mode in [ZoomMode::Fit, ZoomMode::OneToOne, ZoomMode::Fit] {
                viewer.set_zoom_mode(mode);
                settle(150);
                let imp = viewer.imp();
                let img = imp.picture.compute_bounds(&imp.overlay).unwrap();
                let (guide, _) = viewer.guide_geometry().unwrap();
                let (x, y, gw, gh) = guide;
                assert!((gw * 9.0 - gh * 16.0).abs() < 1e-6);
                match at_fit {
                    None => {
                        // At Fit the guide sits inside the displayed image.
                        let tol = 1.0;
                        assert!(x >= f64::from(img.x()) - tol && y >= f64::from(img.y()) - tol);
                        assert!(x + gw <= f64::from(img.x() + img.width()) + tol);
                        assert!(y + gh <= f64::from(img.y() + img.height()) + tol);
                        // The displayed picture keeps the image's own aspect ratio.
                        let shown = f64::from(img.width()) / f64::from(img.height());
                        assert!(
                            (shown - f64::from(w) / f64::from(h)).abs() < 0.05,
                            "{shown}"
                        );
                        at_fit = Some(guide);
                    }
                    // Zoomed or back at Fit, it hasn't moved on screen.
                    Some(fit) => assert_eq!(guide, fit),
                }
            }
        }
    }

    assert!(window_shortcut(&window, "<Control>g"));
    assert!(!viewer.guide_visible());
    for (path, bytes) in paths.iter().zip(&originals) {
        assert_eq!(&std::fs::read(path).unwrap(), bytes);
    }
    window.close();
}

/// D38: corners resize the guide and its outline moves it, presses inside
/// still pan, a moved guide stays put through zoom and image changes, showing
/// it again refits it, and Ctrl+Shift+G opens Crop Copy on the guide.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn guide_moves_resizes_and_crops_to_its_frame() {
    use crate::export::{Corner, CropRect};
    use crate::ui::viewer::{guide_moved, guide_resized, GuideGrab};
    let root = isolated_fixture("guide-grab");
    std::fs::create_dir_all(&root).unwrap();
    let mut paths = Vec::new();
    for (i, (w, h)) in [(640, 360), (640, 480)].into_iter().enumerate() {
        let path = root.join(format!("{i}.png"));
        image::RgbImage::from_pixel(w, h, image::Rgb([90, 120, 200]))
            .save(&path)
            .unwrap();
        paths.push(path);
    }
    let originals: Vec<Vec<u8>> = paths.iter().map(|p| std::fs::read(p).unwrap()).collect();
    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Test", root.clone(), FolderMode::TopLevel)
        .unwrap();
    settings.set_active_library_last_folder(Some(root.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1024, 600);
    window.present();
    pump_until(|| window.imp().state.borrow().library.image_count() == 2 && window.is_mapped());
    let viewer = window.imp().viewer.borrow().clone().unwrap();
    viewer.load_image(paths[0].clone());
    pump_until(|| viewer.imp().picture.paintable().is_some());
    settle(300);

    // Hidden, the guide neither grabs presses nor crops.
    assert!(window_shortcut(&window, "<Control><Shift>g"));
    pump_until(|| window.crop_session().is_some());
    window.crop_session().unwrap().close();
    pump_until(|| window.crop_session().is_none());
    assert!(window_shortcut(&window, "<Control>g"));
    settle(100);
    let ((x, y, w, h), view) = viewer.guide_geometry().unwrap();
    assert_eq!(
        viewer.guide_grab_at(x + w, y + h).map(|g| g.0),
        Some(GuideGrab::Corner(Corner::BottomRight))
    );
    assert_eq!(
        viewer.guide_grab_at(x + w / 2.0, y).map(|g| g.0),
        Some(GuideGrab::Edge)
    );
    assert!(viewer.guide_grab_at(x + w / 2.0, y + h / 2.0).is_none());

    // What a corner drag and then an outline drag set.
    let resized = guide_resized((x, y, w, h), Corner::BottomRight, -w / 2.0, 0.0, view);
    let moved = guide_moved(resized, 40.0, 30.0, view);
    viewer.imp().guide_manual.set(Some(moved));
    viewer.imp().guide.queue_draw();
    let shown = viewer.guide_geometry().unwrap().0;
    assert_eq!(shown, moved);
    for (mode, name) in [(ZoomMode::OneToOne, "zoomed"), (ZoomMode::Fit, "fit")] {
        viewer.set_zoom_mode(mode);
        settle(150);
        assert_eq!(viewer.guide_geometry().unwrap().0, moved);
        screenshot(&window, &root.join(format!("guide-moved-{name}.png")));
    }
    viewer.load_image(paths[1].clone());
    pump_until(|| viewer.imp().picture.paintable().is_some());
    settle(300);
    assert_eq!(viewer.guide_geometry().unwrap().0, moved);
    viewer.load_image(paths[0].clone());
    pump_until(|| viewer.imp().picture.paintable().is_some());
    settle(300);

    // Crop Copy starts on the guide's share of the image.
    let frame = viewer.guide_frame().unwrap();
    assert!(window_shortcut(&window, "<Control><Shift>g"));
    pump_until(|| window.crop_session().is_some());
    let crop = window.crop_session().unwrap();
    assert_eq!(
        crop.rect(),
        CropRect::framed((640, 360), frame, Some((16, 9)))
    );
    assert!(crop.rect().width < 640 && crop.rect().x > 0);
    settle(200);
    screenshot(&window, &root.join("crop-from-guide.png"));
    crop.close();
    pump_until(|| window.crop_session().is_none());

    // Showing it again fits it to the image.
    assert!(window_shortcut(&window, "<Control>g"));
    assert!(window_shortcut(&window, "<Control>g"));
    settle(100);
    assert!(viewer.imp().guide_manual.get().is_none());
    assert_eq!(viewer.guide_geometry().unwrap().0, (x, y, w, h));

    for (path, bytes) in paths.iter().zip(&originals) {
        assert_eq!(&std::fs::read(path).unwrap(), bytes);
    }
    window.close();
}

/// Crop Copy opens on the viewer's zoom and position, the selection stays on
/// the same pixels as it zooms, the viewer is left as it was, and zooming past
/// the preview loads the full image.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn crop_zooms_with_the_selection_attached() {
    let root = isolated_fixture("crop-zoom");
    std::fs::create_dir_all(&root).unwrap();
    let small = root.join("a-small.png");
    image::RgbImage::from_pixel(640, 360, image::Rgb([90, 120, 200]))
        .save(&small)
        .unwrap();
    let big = root.join("b-big.png");
    image::RgbImage::from_pixel(4000, 2250, image::Rgb([200, 120, 90]))
        .save(&big)
        .unwrap();
    let originals: Vec<Vec<u8>> = [&small, &big]
        .iter()
        .map(|p| std::fs::read(p).unwrap())
        .collect();
    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Test", root.clone(), FolderMode::TopLevel)
        .unwrap();
    settings.set_active_library_last_folder(Some(root.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1700, 700);
    window.present();
    pump_until(|| window.imp().state.borrow().library.image_count() == 2 && window.is_mapped());
    let viewer = window.imp().viewer.borrow().clone().unwrap();
    viewer.load_image(small.clone());
    pump_until(|| viewer.imp().picture.paintable().is_some());
    settle(300);

    // With the side panels already away, the viewer is as large as Crop
    // Copy's canvas, so the view carries over to the pixel. Zoom the viewer
    // in at a point, with the guide shown.
    let _panels = window.hide_side_panels();
    settle(300);
    assert!(window_shortcut(&window, "<Control>g"));
    viewer.imp().pointer_pos.set((300.0, 200.0));
    for _ in 0..10 {
        viewer.apply_zoom(1.1);
        settle(40);
    }
    // Let the picture reach the size the zoom asked for.
    pump_until(|| {
        let picture = &viewer.imp().picture;
        picture.width() == picture.size_request().0
    });
    settle(300);
    let zoom = viewer.imp().zoom.get();
    assert!(zoom > 2.0, "the viewer is zoomed: {zoom}");
    let overlay = viewer.imp().overlay.clone();
    let shown = viewer.imp().picture.compute_bounds(&overlay).unwrap();
    let (guide, _) = viewer.guide_geometry().unwrap();

    // Crop opens on the same view: the image is where it was, and the
    // selection is inside the guide.
    assert!(window_shortcut(&window, "<Control><Shift>g"));
    pump_until(|| window.crop_session().is_some());
    let crop = window.crop_session().unwrap();
    settle(300);
    let canvas = crop.canvas().compute_bounds(&overlay).unwrap();
    assert!(
        canvas.x().abs() < 1.0 && canvas.y().abs() < 1.0,
        "{canvas:?}"
    );
    let (ox, oy, scale) = crop.image_on_canvas();
    let near = |a: f64, b: f64| (a - b).abs() < 2.0;
    assert!(near(ox, f64::from(shown.x())), "{ox} vs {}", shown.x());
    assert!(near(oy, f64::from(shown.y())), "{oy} vs {}", shown.y());
    assert!(near(scale * 640.0, f64::from(shown.width())));
    let (x, y, w, h) = crop.selection_on_canvas();
    assert!(x >= guide.0 - 1.0 && y >= guide.1 - 1.0);
    assert!(x + w <= guide.0 + guide.2 + 1.0 && y + h <= guide.1 + guide.3 + 1.0);
    assert!(near(x + w / 2.0, guide.0 + guide.2 / 2.0));
    assert!(near(y + h / 2.0, guide.1 + guide.3 / 2.0));

    // Scrolling zooms at the pointer: the image pixel under it stays, and
    // the selection stays on the same pixels.
    let rect = crop.rect();
    let at = (400.0, 250.0);
    let under = ((at.0 - ox) / scale, (at.1 - oy) / scale);
    crop.zoom_at(1.1f64.powi(4), at);
    let (nx, ny, nscale) = crop.image_on_canvas();
    assert!(nscale > scale);
    assert!(near(under.0 * nscale + nx, at.0) && near(under.1 * nscale + ny, at.1));
    assert_eq!(crop.rect(), rect, "zooming leaves the selection alone");
    let (sx, sy, sw, _) = crop.selection_on_canvas();
    assert!(near(sx, nx + f64::from(rect.x) * nscale));
    assert!(near(sy, ny + f64::from(rect.y) * nscale));
    assert!(near(sw, f64::from(rect.width) * nscale));
    // Zooming out reaches the whole image, centred, and no further.
    crop.zoom_at(1e-6, at);
    assert_eq!(crop.view(), crate::ui::crop_view::CropView::fit((640, 360)));

    // Leaving puts the viewer back as it was.
    crop.close();
    pump_until(|| window.crop_session().is_none());
    settle(100);
    assert_eq!(viewer.imp().zoom.get(), zoom);
    assert_eq!(
        viewer.imp().picture.compute_bounds(&overlay).unwrap(),
        shown
    );

    // With the panels showing (and taking room: the window is wide), opening
    // Crop Copy hides them and widens the canvas; the image keeps its scale.
    let showing = super::SidePanels {
        outer_shown: true,
        inner_shown: true,
        outer_collapsed: false,
        inner_collapsed: false,
        width: window.width(),
    };
    window.restore_side_panels(showing);
    settle(500);
    let narrow = viewer.imp().scrolled_window.width();
    assert!(narrow < 1700, "the panels take room: {narrow}");
    let (scale_before, (fx, fy)) = viewer.view_state().unwrap();
    assert!(window_shortcut(&window, "<Control><Shift>g"));
    pump_until(|| window.crop_session().is_some());
    let crop = window.crop_session().unwrap();
    settle(300);
    let (_, _, scale) = crop.image_on_canvas();
    assert!((scale - scale_before).abs() < 0.01 * scale_before);
    // The centre carries over, as far as the wider canvas allows.
    let canvas_size = (
        f64::from(crop.canvas().width()),
        f64::from(crop.canvas().height()),
    );
    assert!(canvas_size.0 > f64::from(narrow));
    assert_eq!(
        crop.view(),
        crate::ui::crop_view::CropView::from_scale(scale_before, (fx, fy), (640, 360), canvas_size)
    );
    let (x, y, w, h) = crop.selection_on_canvas();
    let canvas = crop.canvas();
    assert!(x >= 0.0 && y >= 0.0);
    assert!(x + w <= f64::from(canvas.width()) && y + h <= f64::from(canvas.height()));
    crop.close();
    pump_until(|| window.crop_session().is_none());

    // An image the viewer isn't showing opens on a 2560 pixel preview, and
    // zooming past it loads the full image.
    crate::ui::crop_mode::start(
        &window,
        big.clone(),
        crate::ui::crop_mode::CropStart::Copy { frame: None },
    );
    pump_until(|| window.crop_session().is_some());
    let crop = window.crop_session().unwrap();
    assert_eq!(crop.picture_width(), 2560);
    assert_eq!(
        crop.view(),
        crate::ui::crop_view::CropView::fit((4000, 2250))
    );
    crop.zoom_at(6.0, (400.0, 250.0));
    pump_until(|| crop.picture_width() == 4000);
    assert_eq!(crop.rect().width % 16, 0, "the selection is untouched");
    crop.close();
    pump_until(|| window.crop_session().is_none());

    for (path, bytes) in [&small, &big].into_iter().zip(&originals) {
        assert_eq!(&std::fs::read(path).unwrap(), bytes);
    }
    window.close();
}

/// Contextual controls preserve browsing state and reach the same actions
/// from the keyboard, including when a header button has focus.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn mode_headers_keep_choices_and_restore_search() {
    let root = isolated_fixture("mode-headers");
    let output = root.join("a deliberately long crop destination folder name");
    std::fs::create_dir_all(&output).unwrap();
    let paths: Vec<_> = (0..5)
        .map(|i| root.join(format!("image-{i}-a-long-name-for-the-image-picker.png")))
        .collect();
    for (i, path) in paths.iter().enumerate() {
        image::RgbImage::from_pixel(160, 90, image::Rgb([40 + i as u8 * 30, 90, 130]))
            .save(path)
            .unwrap();
    }
    let originals: Vec<_> = paths.iter().map(|p| std::fs::read(p).unwrap()).collect();
    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Test", root.clone(), FolderMode::TopLevel)
        .unwrap();
    settings.set_active_library_last_folder(Some(root.clone()));
    let mut export = settings.webp_export.clone();
    export.dir = Some(output.clone());
    settings.set_webp_export(export);
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1024, 600);
    window.present();
    pump_until(|| window.is_mapped() && window.app_state().borrow().library.image_count() == 5);
    window.show_inline_search();
    let entry = window.imp().inline_search_entry.borrow().clone().unwrap();
    entry.set_text("image png ");
    pump_until(|| {
        !window.imp().browse_options.borrow().chips.is_empty()
            && window.app_state().borrow().library.image_count() == 5
    });
    let query = entry.text();
    let chips = window.imp().browse_options.borrow().chips.clone();
    let header = window.imp().presentation_header.borrow().clone().unwrap();
    let page = window.imp().compare_page.borrow().clone().unwrap();
    let none = gdk4::ModifierType::empty();
    for (scheme, theme) in [
        (gtk4::InterfaceColorScheme::Default, "light-desktop"),
        (gtk4::InterfaceColorScheme::Dark, "dark"),
    ] {
        gtk4::Settings::default()
            .unwrap()
            .set_gtk_interface_color_scheme(scheme);
        assert_dark();
        for (width, height) in [(1024, 600), (1600, 900)] {
            window.set_default_size(width, height);
            window.enter_compare_mode(paths.clone());
            settle(500);
            assert_eq!(
                window.width(),
                width,
                "controls fit without enlarging the window"
            );
            assert!(window
                .imp()
                .presentation_outer_split
                .borrow()
                .as_ref()
                .unwrap()
                .is_collapsed());
            assert!(!window
                .imp()
                .presentation_outer_split
                .borrow()
                .as_ref()
                .unwrap()
                .shows_sidebar());
            assert!(window
                .imp()
                .presentation_inner_split
                .borrow()
                .as_ref()
                .unwrap()
                .is_collapsed());
            assert!(!window
                .imp()
                .presentation_inner_split
                .borrow()
                .as_ref()
                .unwrap()
                .shows_sidebar());
            assert!(!entry.is_mapped(), "search makes way at {theme} {width}: scope={:?}, page={:?}, header active={}, survivors={}", window.app_state().borrow().scope, window.imp().content_stack.borrow().as_ref().unwrap().visible_child_name(), window.imp().mode_header.borrow().as_ref().unwrap().active(), page.survivors().len());
            assert!(!window
                .imp()
                .search_chip_bar
                .borrow()
                .as_ref()
                .unwrap()
                .is_mapped());
            assert!(
                page.header().start.is_ancestor(&header),
                "controls belong to the top bar"
            );
            let controls = page.header().start.compute_bounds(&window).unwrap();
            assert!(
                controls.x() >= 0.0 && controls.x() + controls.width() <= window.width() as f32
            );
            assert_eq!(
                window.handle_mode_key(gdk4::Key::Left, none),
                glib::Propagation::Stop
            );
            assert_eq!(page.imp().shown.borrow()[0].as_ref(), Some(&paths[0]));
            assert!(!page.survivors().contains(&paths[1]), "left keeps left");
            window.handle_mode_key(gdk4::Key::z, gdk4::ModifierType::CONTROL_MASK);
            assert_eq!(page.survivors(), paths);
            window.handle_mode_key(gdk4::Key::Right, none);
            assert_eq!(page.imp().shown.borrow()[1].as_ref(), Some(&paths[1]));
            assert!(!page.survivors().contains(&paths[0]), "right keeps right");
            page.undo();
            page.imp().keep[0].emit_clicked();
            assert!(
                !page.survivors().contains(&paths[1]),
                "the matching button does the same"
            );
            page.undo();
            assert_eq!(
                window.handle_mode_key(gdk4::Key::Left, gdk4::ModifierType::ALT_MASK),
                glib::Propagation::Proceed
            );
            assert_eq!(page.survivors(), paths);
            page.imp().candidates.list.grab_focus();
            assert_eq!(
                window.handle_mode_key(gdk4::Key::Right, none),
                glib::Propagation::Proceed,
                "candidate arrows never choose a winner"
            );
            settle(200);
            page.view().grab_focus();
            screenshot(&window, &root.join(format!("{theme}-{width}-compare.png")));
            page.close();
            pump_until(|| entry.is_mapped());
            assert_eq!(entry.text(), query);
            assert_eq!(window.imp().browse_options.borrow().chips, chips);
            crate::ui::crop_mode::start(
                &window,
                paths[0].clone(),
                crate::ui::crop_mode::CropStart::Copy { frame: None },
            );
            pump_until(|| window.crop_session().is_some());
            settle(500);
            assert!(!entry.is_mapped());
            let save = find_widgets::<gtk4::Button>(header.upcast_ref())
                .into_iter()
                .find(|b| button_text(b) == "Save Copy")
                .unwrap();
            let bounds = save.compute_bounds(&window).unwrap();
            assert!(bounds.y() < 42.0 && bounds.x() + bounds.width() <= window.width() as f32);
            screenshot(&window, &root.join(format!("{theme}-{width}-crop.png")));
            save.grab_focus();
            assert_eq!(
                window.handle_mode_key(gdk4::Key::Escape, none),
                glib::Propagation::Stop
            );
            pump_until(|| entry.is_mapped());
            assert_eq!(entry.text(), query);
            assert_eq!(window.imp().browse_options.borrow().chips, chips);
        }
    }
    crate::ui::crop_mode::start(
        &window,
        paths[0].clone(),
        crate::ui::crop_mode::CropStart::Copy { frame: None },
    );
    pump_until(|| window.crop_session().is_some());
    assert!(header.has_css_class("sharpr-mode-active"));
    let cancel = find_widgets::<gtk4::Button>(header.upcast_ref())
        .into_iter()
        .find(|b| button_text(b) == "Cancel")
        .unwrap();
    // Enter on a focused bar control is that control's (D58): on Cancel
    // it never saves.
    cancel.grab_focus();
    assert_eq!(
        window.handle_mode_key(gdk4::Key::Return, none),
        glib::Propagation::Proceed
    );
    assert!(window.crop_session().is_some());
    settle(100);
    assert!(!std::fs::read_dir(&output)
        .unwrap()
        .filter_map(Result::ok)
        .any(|e| e.path().extension().is_some_and(|e| e == "png")));
    // The keyboard moves and resizes the selection inside the image,
    // keeping 16:9: arrows move, Shift+arrows resize, Alt takes ten steps.
    gtk4::prelude::GtkWindowExt::set_focus(&window, None::<&gtk4::Widget>);
    let crop = window.crop_session().unwrap();
    let start = crop.rect();
    let alt = gdk4::ModifierType::ALT_MASK;
    let shift = gdk4::ModifierType::SHIFT_MASK;
    let press = |key, modifiers| {
        assert_eq!(
            window.handle_mode_key(key, modifiers),
            glib::Propagation::Stop
        );
        crop.rect()
    };
    let shrunk = press(gdk4::Key::Left, shift);
    assert!(shrunk.width < start.width && shrunk.width * 9 == shrunk.height * 16);
    let moved = press(gdk4::Key::Right, gdk4::ModifierType::empty());
    assert!(moved.x > shrunk.x && moved.width == shrunk.width);
    let far = press(gdk4::Key::Right, alt);
    assert!(far.x > moved.x && far.x + far.width <= 160, "{far:?}");
    let down = press(gdk4::Key::Down, alt);
    assert!(
        down.y + down.height <= 90 && down.width == far.width,
        "{down:?}"
    );
    let back = press(gdk4::Key::Up, gdk4::ModifierType::empty());
    assert!(back.y <= down.y);
    let free = find_widgets::<gtk4::ToggleButton>(header.upcast_ref())
        .into_iter()
        .find(|b| b.label().as_deref() == Some("Free"))
        .unwrap();
    free.set_active(true);
    let before = crop.rect();
    let narrower = press(gdk4::Key::Left, shift);
    assert_eq!(
        (narrower.width, narrower.height),
        (before.width - 1, before.height)
    );
    let shorter = press(gdk4::Key::Up, shift);
    assert_eq!(shorter.height, narrower.height - 1);
    crop.set_rect(start);
    // Enter with the canvas focused saves.
    let save = find_widgets::<gtk4::Button>(header.upcast_ref())
        .into_iter()
        .find(|b| button_text(b) == "Save Copy")
        .unwrap();
    assert!(save.is_mapped());
    gtk4::prelude::GtkWindowExt::set_focus(&window, None::<&gtk4::Widget>);
    assert_eq!(
        window.handle_mode_key(gdk4::Key::Return, none),
        glib::Propagation::Stop
    );
    pump_until(|| {
        std::fs::read_dir(&output)
            .unwrap()
            .filter_map(Result::ok)
            .any(|e| e.path().extension().is_some_and(|e| e == "png"))
    });
    let copy = std::fs::read_dir(&output)
        .unwrap()
        .filter_map(Result::ok)
        .find(|e| e.path().extension().is_some_and(|e| e == "png"))
        .unwrap()
        .path();
    assert_eq!(
        image::open(&copy).unwrap().to_rgb8(),
        image::open(&paths[0]).unwrap().to_rgb8()
    );
    assert!(window.crop_session().is_none());
    for (path, bytes) in paths.iter().zip(originals) {
        assert_eq!(std::fs::read(path).unwrap(), bytes);
    }
    window.close();
}

/// A real Fontconfig configuration with no font directories proves that
/// Pango loads the embedded files, rather than a matching desktop font.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn bundled_fonts_work_without_system_fonts() {
    let root = isolated_fixture("bundled-fonts");
    std::fs::create_dir_all(&root).unwrap();
    let config = root.join("fonts.conf");
    std::fs::write(
        &config,
        format!(
            "<?xml version=\"1.0\"?><!DOCTYPE fontconfig SYSTEM \"urn:fontconfig:fonts.dtd\">\n\
             <fontconfig><reset-dirs/><cachedir>{}</cachedir></fontconfig>",
            root.join("font-cache").display()
        ),
    )
    .unwrap();
    // Nextest starts this test in its own process, before GTK/Pango starts.
    std::env::set_var("FONTCONFIG_FILE", config);
    gtk4::init().unwrap();
    crate::register_resources();
    let window = gtk4::Window::new();
    let context = window.pango_context();
    let font_map = context.font_map().unwrap();
    // Pango still lists generic families such as "Sans" in an empty map.
    assert!(
        !font_map
            .list_families()
            .iter()
            .any(|f| f.name().contains("JetBrains")),
        "the UI font is unavailable before loading the bundled files"
    );
    crate::ui::look::install(&window);
    // Loading again must leave the original anonymous files alive.
    crate::ui::look::install(&window);
    for weight in [
        pango::Weight::Normal,
        pango::Weight::Medium,
        pango::Weight::Bold,
    ] {
        for style in [pango::Style::Normal, pango::Style::Italic] {
            let mut description = pango::FontDescription::from_string("JetBrains Mono 13");
            description.set_weight(weight);
            description.set_style(style);
            let font = context
                .load_font(&description)
                .expect("embedded font is usable");
            assert_eq!(font.describe().family().as_deref(), Some("JetBrains Mono"));
            assert_eq!(font.describe().weight(), weight);
            assert_eq!(font.describe().style(), style);
            for character in "Sharpr ÆÞÐ 3840×2160 →".chars() {
                assert!(font.has_char(character), "missing {character}");
            }
        }
    }
    window.add_css_class("sharpr");
    window.add_css_class("sharpr-mono-all");
    let label = gtk4::Label::new(Some("Sharpr  ·  3840×2160  ·  ÆÞÐ  ·  Ctrl+?"));
    window.set_child(Some(&label));
    window.set_default_size(800, 160);
    window.present();
    pump_until(|| window.is_mapped());
    settle(500);
    screenshot_widget(&window, label.upcast_ref(), &root.join("bundled-font.png"));
    window.close();
}

/// The sheets must belong to the styled window, preserve settings wiring,
/// and expose the single library-root action.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn preferences_and_shortcuts_share_the_main_window() {
    let root = isolated_fixture("styled-sheets");
    std::fs::create_dir_all(&root).unwrap();
    image::RgbImage::from_pixel(96, 54, image::Rgb([40, 90, 130]))
        .save(root.join("sample.png"))
        .unwrap();
    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Test", root.clone(), FolderMode::TopLevel)
        .unwrap();
    settings.set_active_library_last_folder(Some(root.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1024, 600);
    window.present();
    pump_until(|| window.is_mapped() && window.app_state().borrow().library.image_count() == 1);
    assert_eq!(
        app.accels_for_action("win.show-help-overlay"),
        ["<Control>question"]
    );
    let out = root.join("screenshots");
    std::fs::create_dir_all(&out).unwrap();
    for (scheme, theme) in [
        (gtk4::InterfaceColorScheme::Default, "light-desktop"),
        (gtk4::InterfaceColorScheme::Dark, "dark"),
    ] {
        gtk4::Settings::default()
            .unwrap()
            .set_gtk_interface_color_scheme(scheme);
        assert_dark();
        for (width, height) in [(1024, 600), (1600, 900)] {
            window.set_default_size(width, height);
            settle(300);
            gtk4::prelude::WidgetExt::activate_action(&window, "win.show-preferences", None)
                .unwrap();
            pump_until(|| window.has_modal_sheet());
            let prefs = active_sheet(&window).unwrap();
            pump_until(|| prefs.is_mapped());
            assert_eq!(prefs.root(), Some(window.clone().upcast()));
            assert_eq!(app.windows().len(), 1, "no separate Preferences window");
            let root_button = find_widgets::<gtk4::Button>(prefs.upcast_ref())
                .into_iter()
                .find(|button| button.action_name().as_deref() == Some("win.choose-library-root"))
                .expect("one root chooser shares the window action");
            assert!(root_button.is_sensitive());
            assert!(
                window.library_root_chooser_allowed(),
                "Preferences may still open the shared chooser"
            );
            settle(250);
            screenshot(
                &window,
                &out.join(format!("{theme}-{width}-preferences-library.png")),
            );
            let gpu_row = find_sharpr_rows(prefs.upcast_ref())
                .into_iter()
                .find(|row| row_title_text(row).as_deref() == Some("Use Graphics Card"))
                .unwrap();
            let gpu = find_widgets::<gtk4::Switch>(gpu_row.upcast_ref()).remove(0);
            let original = gpu.is_active();
            gpu.set_active(!original);
            assert_eq!(
                window.app_state().borrow().settings.visual_search_gpu,
                !original
            );
            gpu.set_active(original);
            // Read the effective font from a rendered label, rather than just
            // checking a class that might not reach the sheet's contents.
            let label = find_widgets::<gtk4::Label>(prefs.upcast_ref())
                .into_iter()
                .find(|l| l.text().eq_ignore_ascii_case("Library Roots"))
                .unwrap();
            assert!(label
                .pango_context()
                .font_description()
                .unwrap()
                .family()
                .unwrap()
                .contains("JetBrains"));
            screenshot(
                &window,
                &out.join(format!("{theme}-{width}-preferences-settings.png")),
            );
            window.close_sheet();
            pump_until(|| !window.has_modal_sheet());
            gtk4::prelude::WidgetExt::activate_action(&window, "win.show-help-overlay", None)
                .unwrap();
            let host = window.sheet_host().unwrap();
            assert_eq!(host.name(), Some(crate::ui::keys_sheet::NAME));
            let keys = host.card().unwrap();
            assert_eq!(keys.root(), Some(window.clone().upcast()));
            assert_eq!(app.windows().len(), 1, "no separate Keys window");
            pump_until(|| keys.is_mapped());
            settle(250);
            screenshot(&window, &out.join(format!("{theme}-{width}-shortcuts.png")));
            window.close_sheet();
            assert!(!window.has_modal_sheet());
        }
    }
    window.close();
}

/// Phase 9 inventory: screenshots of every surface and state, at 1024×600
/// and 1600×900, light and dark, into `tour/` beside the fixtures. Generated
/// pictures only; nothing is asserted beyond reaching each state.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn interface_tour_screenshots() {
    let root = isolated_fixture("Wallpapers");
    let phone = root.join("Phone");
    std::fs::create_dir_all(&phone).unwrap();
    let out = root.parent().unwrap().join("tour");
    std::fs::create_dir_all(&out).unwrap();
    let dawn = [
        [40, 60, 120],
        [240, 150, 110],
        [255, 230, 170],
        [50, 45, 70],
    ];
    let night = [[8, 12, 35], [40, 50, 110], [235, 235, 210], [15, 20, 40]];
    let desert = [
        [70, 140, 210],
        [230, 200, 150],
        [255, 245, 215],
        [170, 100, 60],
    ];
    let forest = [
        [150, 175, 170],
        [205, 215, 200],
        [245, 245, 230],
        [40, 75, 55],
    ];
    let aurora = [[10, 30, 40], [40, 160, 130], [190, 255, 220], [20, 30, 45]];
    let coast = [[90, 60, 120], [250, 120, 80], [255, 210, 120], [35, 40, 75]];
    let files: [(&Path, &str, u32, u32, Palette, f32); 10] = [
        (&root, "alpine-dawn.png", 1920, 1080, dawn, 0.2),
        (&root, "harbour-night.jpg", 1920, 1080, night, 0.7),
        (&root, "desert-noon.jpg", 3840, 2160, desert, 0.5),
        (&root, "forest-mist.png", 1080, 1350, forest, 0.4),
        (&root, "aurora-ultrawide.png", 2560, 1080, aurora, 0.9),
        (&root, "coast-sunset.png", 1920, 1080, coast, 0.1),
        (&root, "city-dusk.jpg", 1600, 900, night, 0.3),
        (&root, "square-tile.png", 1200, 1200, desert, 0.8),
        (&phone, "dawn-portrait.png", 1080, 1920, dawn, 0.6),
        (&phone, "aurora-portrait.png", 1080, 1920, aurora, 0.2),
    ];
    for (dir, name, w, h, palette, phase) in files {
        scene(w, h, palette, phase).save(dir.join(name)).unwrap();
    }
    // An exact copy for Find Copies.
    std::fs::copy(
        root.join("alpine-dawn.png"),
        root.join("alpine-dawn (1).png"),
    )
    .unwrap();

    gtk4::init().unwrap();
    crate::register_resources();
    let settings_gtk = gtk4::Settings::default().unwrap();
    // A light desktop: the window still opens dark.
    settings_gtk.set_gtk_interface_color_scheme(gtk4::InterfaceColorScheme::Default);
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Pictures", root.clone(), FolderMode::DrillDown)
        .unwrap();
    settings.set_active_library_last_folder(Some(root.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1024, 600);
    window.present();
    let count = || window.imp().state.borrow().library.image_count();
    pump_until(|| count() >= 1 && window.is_mapped());
    // Full screen, so the sidebar shows (user, October 15).
    window.maximize();
    pump_until(|| window.is_maximized());
    let state = window.app_state();
    let filmstrip = window.imp().filmstrip.borrow().clone().unwrap();
    let viewer = window.imp().viewer.borrow().clone().unwrap();
    let sidebar = window.imp().sidebar.borrow().clone().unwrap();
    let path_at = |name: &str| root.join(name);
    let go_to = |name: &str| {
        let index = state
            .borrow()
            .library
            .index_of_path(&path_at(name))
            .unwrap();
        filmstrip.navigate_to(index);
    };
    let shot = |name: &str| {
        settle(500);
        screenshot(&window, &out.join(format!("{name}.png")));
    };
    let shot_widget = |widget: &gtk4::Widget, name: &str| {
        settle(400);
        screenshot_widget(&window, widget, &out.join(format!("{name}.png")));
    };
    let close_dialog = || {
        close_active_sheets(&window);
        pump_until(|| !window.has_modal_sheet());
    };
    // Look prototype: quick pickers are popovers.
    let picker = || {
        find_widgets::<gtk4::Popover>(window.upcast_ref())
            .into_iter()
            .find(|p| p.is_visible() && p.has_css_class("sharpr-picker"))
    };
    let menu_button = |tooltip: &str| {
        find_widgets::<gtk4::MenuButton>(window.upcast_ref())
            .into_iter()
            .find(|b| b.tooltip_text().as_deref() == Some(tooltip))
    };

    // Buckets, so the sidebar and chips show them.
    for (name, members) in [
        (
            "Favourites",
            vec![
                "alpine-dawn.png",
                "aurora-ultrawide.png",
                "coast-sunset.png",
            ],
        ),
        (
            "Desktop 16:9",
            vec![
                "alpine-dawn.png",
                "harbour-night.jpg",
                "desert-noon.jpg",
                "coast-sunset.png",
            ],
        ),
    ] {
        let paths = members.iter().map(|m| path_at(m)).collect();
        window.create_collection_with_paths(name.into(), Vec::new(), paths);
        pump_until(|| state.borrow().collections.iter().any(|c| c.name == name));
    }
    let open_root = || {
        window.imp().state.borrow_mut().library.current_folder = None;
        if let Some(open) = window.imp().open_folder_cb.borrow().as_ref() {
            open(root.clone());
        }
        pump_until(|| count() == 9);
    };
    open_root();
    // Buckets and Find Copies work from fingerprints.
    let index = state.borrow().library_index.clone().unwrap();
    crate::fingerprint::run_pass(
        &index,
        std::slice::from_ref(&root),
        &[],
        &[],
        &|| false,
        &|_| {},
    )
    .unwrap();
    go_to("alpine-dawn.png");
    pump_until(|| viewer.imp().metadata_chip.is_visible());
    // Let the "Added to bucket" receipts pass, and every thumbnail load.
    settle(11_000);

    // 01: the main window, full screen and small, both themes.
    viewer.reveal_chip();
    shot("01-main-full-light-desktop");
    settings_gtk.set_gtk_interface_color_scheme(gtk4::InterfaceColorScheme::Dark);
    shot("01-main-full-dark");
    window.unmaximize();
    window.set_default_size(1024, 600);
    let small = std::time::Instant::now() + std::time::Duration::from_secs(3);
    pump_until(|| window.width() == 1024 || std::time::Instant::now() > small);
    shot("01-main-1024-dark");
    settings_gtk.set_gtk_interface_color_scheme(gtk4::InterfaceColorScheme::Default);
    assert_dark();
    shot("01-main-1024-light-desktop");
    window.maximize();
    pump_until(|| window.is_maximized());

    // 02: menus and popovers.
    for (tooltip, name) in [
        ("Main Menu", "02-main-menu"),
        ("Sort and filter", "02-sort-and-filter-menu"),
        ("Switch Library", "02-library-switcher"),
    ] {
        let Some(button) = menu_button(tooltip) else {
            // The look prototype merges Filter into Sort.
            continue;
        };
        let mapped = std::time::Instant::now() + std::time::Duration::from_secs(2);
        pump_until(|| button.is_mapped() || std::time::Instant::now() > mapped);
        if !button.is_mapped() {
            // The look prototype hides the library switcher.
            continue;
        }
        button.popup();
        let popover = button.popover().unwrap();
        pump_until(|| popover.is_visible());
        shot_widget(popover.upcast_ref(), name);
        button.popdown();
    }
    assert!(filmstrip.open_context_menu_for_current());
    let context = || {
        find_widgets::<gtk4::PopoverMenu>(filmstrip.upcast_ref())
            .into_iter()
            .find(|p| p.is_visible())
    };
    pump_until(|| context().is_some());
    shot_widget(context().unwrap().upcast_ref(), "02-right-click-one");
    context().unwrap().popdown();
    viewer.show_info();
    let info = viewer.imp().metadata_chip.imp().details.clone();
    pump_until(|| info.is_visible());
    shot_widget(info.upcast_ref(), "02-info-panel");
    viewer.imp().metadata_chip.hide_info();

    // 03: a selection of four, its right-click menu.
    for name in [
        "alpine-dawn.png",
        "harbour-night.jpg",
        "desert-noon.jpg",
        "coast-sunset.png",
    ] {
        filmstrip.toggle_action_selection_path(&path_at(name));
    }
    shot("03-selection");
    assert!(filmstrip.open_context_menu_for_current());
    pump_until(|| context().is_some());
    shot_widget(context().unwrap().upcast_ref(), "03-right-click-several");
    context().unwrap().popdown();

    // 04: Compare in its three modes.
    let selected: Vec<PathBuf> = filmstrip.selected_paths_for_action();
    gio::prelude::ActionGroupExt::activate_action(&window, "compare", None);
    let page = window.imp().compare_page.borrow().clone().unwrap();
    pump_until(|| page.survivors().len() == selected.len());
    // The 4K JPEG decodes slowly in a debug build.
    settle(3000);
    shot("04-compare-side-by-side");
    page.imp().mode_buttons.borrow()[1].set_active(true);
    shot("04-compare-split");
    page.imp().mode_buttons.borrow()[2].set_active(true);
    shot("04-compare-flip");
    settings_gtk.set_gtk_interface_color_scheme(gtk4::InterfaceColorScheme::Dark);
    page.imp().mode_buttons.borrow()[0].set_active(true);
    shot("04-compare-side-by-side-dark");
    settings_gtk.set_gtk_interface_color_scheme(gtk4::InterfaceColorScheme::Default);
    assert_dark();
    page.close();
    pump_until(|| {
        window
            .imp()
            .compare_page
            .borrow()
            .as_ref()
            .is_none_or(|p| !p.is_mapped())
    });
    filmstrip.clear_multi_selection();

    // 05: crop at full size.
    go_to("coast-sunset.png");
    window.present_copy_dialog(
        crate::ui::filmstrip::CopyKind::Crop,
        vec![path_at("coast-sunset.png")],
    );
    pump_until(|| window.crop_session().is_some());
    shot("05-crop");
    window.crop_session().unwrap().close();
    pump_until(|| window.crop_session().is_none());

    // 06: search, with chips and the results line.
    let entry = window.imp().inline_search_entry.borrow().clone().unwrap();
    window.show_inline_search();
    entry.set_text("dawn 16:9 -water ");
    settle(800);
    shot("06-search-chips");
    window.add_search_results_to_bucket();
    pump_until(|| picker().is_some());
    shot_widget(picker().unwrap().upcast_ref(), "06-add-results-choice");
    picker().unwrap().popdown();
    window.close_browse_search();
    settle(400);

    // 07: a bucket, and the dialogs that act on images.
    let favourites = state
        .borrow()
        .collections
        .iter()
        .find(|c| c.name == "Favourites")
        .map(|c| c.id)
        .unwrap();
    sidebar.emit_collection_selected(favourites);
    // Four: the exact copy shares its fingerprint, so it belongs too.
    pump_until(|| window.imp().bucket_open_pending.get().is_none() && count() == 4);
    shot("07-bucket-view");
    filmstrip.request_add_paths_to_bucket(vec![path_at("city-dusk.jpg")]);
    pump_until(|| picker().is_some());
    shot_widget(picker().unwrap().upcast_ref(), "07-bucket-picker");
    picker().unwrap().popdown();
    crate::ui::export_dialog::present(
        &window,
        vec![path_at("alpine-dawn.png"), path_at("city-dusk.jpg")],
    );
    pump_until(|| window.has_modal_sheet());
    shot("07-export");
    close_dialog();
    let new_bucket = find_widgets::<gtk4::Button>(sidebar.upcast_ref())
        .into_iter()
        .find(|b| b.tooltip_text().as_deref() == Some("New Bucket"))
        .unwrap();
    new_bucket.emit_clicked();
    pump_until(|| window.has_modal_sheet());
    shot("07-new-bucket");
    close_dialog();
    sidebar.select_folder(&root);
    open_root();

    // 08: library tools.
    crate::ui::copies_dialog::present(&window);
    pump_until(|| window.has_modal_sheet());
    let copies: gtk4::Widget = active_sheet(&window).unwrap().upcast();
    pump_until(|| row_subtitle(&copies, "alpine-dawn (1).png").is_some());
    shot("08-find-copies");
    close_dialog();
    crate::ui::library_overview::present(&window);
    pump_until(|| window.has_modal_sheet());
    settle(800);
    shot("08-library-overview");
    close_dialog();
    crate::ui::help_window::show_help_window(&window);
    pump_until(|| window.has_modal_sheet());
    shot("08-manual");
    close_dialog();
    gtk4::prelude::WidgetExt::activate_action(&window, "win.show-help-overlay", None).unwrap();
    pump_until(|| window.has_modal_sheet());
    settle(150);
    shot("08-shortcuts");
    window.close_sheet();
    gtk4::prelude::WidgetExt::activate_action(&window, "win.show-preferences", None).unwrap();
    pump_until(|| window.has_modal_sheet());
    shot("08-preferences-library");
    close_dialog();

    // 10: the readout face everywhere (the look prototype's variant).
    go_to("alpine-dawn.png");
    window.set_mono_everywhere(true);
    viewer.reveal_chip();
    shot("10-mono-all-main");
    if let Some(button) = menu_button("Sort and filter") {
        button.popup();
        let popover = button.popover().unwrap();
        pump_until(|| popover.is_visible());
        shot_widget(popover.upcast_ref(), "10-mono-all-sort-menu");
        button.popdown();
    }
    assert!(filmstrip.open_context_menu_for_current());
    pump_until(|| context().is_some());
    shot_widget(context().unwrap().upcast_ref(), "10-mono-all-right-click");
    context().unwrap().popdown();
    window.set_mono_everywhere(false);

    // 09: presentation (fullscreen).
    go_to("aurora-ultrawide.png");
    window.enter_presentation_mode();
    settle(1000);
    shot("09-presentation");
    window.exit_presentation_mode();
    settle(600);
    window.close();
}

#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn repeat_bucket_and_expanding_info_preserve_originals() {
    let root = isolated_fixture("repeat-info");
    std::fs::create_dir_all(&root).unwrap();
    let paths: Vec<_> = (0..2)
        .map(|i| {
            let path = root.join(format!("image-{i}.png"));
            image::RgbImage::from_pixel(160, 90, image::Rgb([70, 100, 150]))
                .save(&path)
                .unwrap();
            path
        })
        .collect();
    let originals: Vec<_> = paths.iter().map(|p| std::fs::read(p).unwrap()).collect();
    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    let library = settings
        .add_library("Test", root.clone(), FolderMode::DrillDown)
        .unwrap();
    settings.set_active_library_last_folder(Some(root.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1024, 600);
    window.present();
    pump_until(|| window.app_state().borrow().library.image_count() == 2 && window.is_mapped());
    let index = window.app_state().borrow().library_index.clone().unwrap();
    let bucket = index
        .create_collection(&library, None, "Wallpapers", &[], None, None)
        .unwrap();
    window
        .app_state()
        .borrow_mut()
        .collections
        .push(bucket.clone());
    window.change_collection_tags(bucket.id, vec![paths[0].clone()], false);
    pump_until(|| window.app_state().borrow().settings.last_bucket() == Some(bucket.id));
    let strip = window.imp().filmstrip.borrow().clone().unwrap();
    strip.set_action_selection_to_path(&paths[1]);
    let entry = window.imp().inline_search_entry.borrow().clone().unwrap();
    window.show_inline_search();
    entry.grab_focus();
    settle(150);
    assert!(
        !window_shortcut(&window, "<Control><Shift>b"),
        "typing blocks repeat-add"
    );
    strip.imp().list_view.grab_focus();
    settle(150);
    assert!(window_shortcut(&window, "<Control><Shift>b"));
    pump_until(|| {
        crate::buckets::view(&index, bucket.id, std::slice::from_ref(&root), &[])
            .unwrap()
            .paths
            .len()
            == 2
    });
    window.app_state().borrow_mut().disabled_folders = vec![root.clone()];
    window.add_to_last_bucket(vec![paths[0].clone()]);
    settle(150);
    assert_eq!(
        crate::buckets::view(&index, bucket.id, std::slice::from_ref(&root), &[])
            .unwrap()
            .paths
            .len(),
        2
    );
    window.app_state().borrow_mut().disabled_folders.clear();
    let viewer = window.imp().viewer.borrow().clone().unwrap();
    let chip = &viewer.imp().metadata_chip;
    pump_until(|| chip.imp().has_metadata.get());
    pump_until(|| chip.imp().buckets_label.text().contains("Wallpapers"));
    chip.set_hovered(true);
    pump_until(|| chip.is_info_open());
    assert!(
        find_widgets::<gtk4::Popover>(chip.upcast_ref()).is_empty(),
        "details stay inside the chip"
    );
    chip.set_hovered(false);
    pump_until(|| !chip.is_info_open());
    assert!(chip.show_info());
    chip.set_hovered(false);
    settle(250);
    assert!(chip.is_info_open(), "keyboard/click info stays pinned");
    for (theme, scheme) in [
        ("light-desktop", gtk4::InterfaceColorScheme::Default),
        ("dark", gtk4::InterfaceColorScheme::Dark),
    ] {
        gtk4::Settings::default()
            .unwrap()
            .set_gtk_interface_color_scheme(scheme);
        assert_dark();
        for (width, height) in [(1024, 600), (1600, 900)] {
            window.set_default_size(width, height);
            pump_until(|| window.width() == width && window.height() == height);
            settle(100);
            let bounds = chip.compute_bounds(&window).unwrap();
            assert!(bounds.x() >= 0.0 && bounds.x() + bounds.width() <= width as f32);
            screenshot(
                &window,
                &root
                    .parent()
                    .unwrap()
                    .join(format!("expanded-info-{theme}-{width}.png")),
            );
        }
    }
    assert!(viewer.hide_info());
    chip.set_hovered(true);
    chip.clear();
    settle(250);
    assert!(
        !chip.is_info_open(),
        "a delayed hover cannot reopen a cleared image"
    );
    for (path, bytes) in paths.iter().zip(originals) {
        assert_eq!(std::fs::read(path).unwrap(), bytes);
    }
    window.close();
}

#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn one_root_preserves_library_identity_members_fingerprints_and_vectors() {
    let root = isolated_fixture("one-root");
    let narrow = root.join("keep");
    let deep = narrow.join("nested");
    let disabled = root.join("disabled");
    let blocked = narrow.join("blocked");
    for path in [&root, &narrow, &deep, &disabled, &blocked] {
        std::fs::create_dir_all(path).unwrap();
    }
    let paths = [
        root.join("outside.png"),
        narrow.join("inside.png"),
        deep.join("deep.png"),
        disabled.join("secret.png"),
        blocked.join("blocked.png"),
    ];
    for (i, path) in paths.iter().enumerate() {
        image::RgbImage::from_pixel(64, 48, image::Rgb([i as u8 * 40, 90, 150]))
            .save(path)
            .unwrap();
    }
    let originals: Vec<_> = paths
        .iter()
        .map(|path| std::fs::read(path).unwrap())
        .collect();
    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    let library = settings
        .add_library("Original identity", root.clone(), FolderMode::TopLevel)
        .unwrap();
    settings.set_active_library_last_folder(Some(root.clone()));
    settings.set_active_library_ignored_folders(vec![disabled.clone(), blocked.clone()]);
    let mut inactive = settings.active_library().unwrap().clone();
    inactive.id = "inactive-preserved".into();
    inactive.name = "Retired configuration".into();
    inactive.root = deep.clone();
    settings.libraries.push(inactive.clone());
    settings.save();
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1024, 600);
    window.present();
    pump_until(|| window.app_state().borrow().library.image_count() == 1 && window.is_mapped());
    let index = window.app_state().borrow().library_index.clone().unwrap();
    let tags = window.app_state().borrow().tags.clone().unwrap();
    tags.add_tag(&paths[0], "legacy-kept");
    let tag_rows = tags.stored_rows().unwrap();
    let bucket = index
        .create_collection(&library, None, "Kept", &[], None, None)
        .unwrap();
    crate::buckets::add_to_bucket(&index, bucket.id, &paths[..3]).unwrap();
    let members = index.all_bucket_members().unwrap();
    let fingerprints = index.cached_fingerprints().unwrap();
    let vectors =
        crate::visual_search::store::Store::open(&crate::visual_search::store::default_path())
            .unwrap();
    for row in &members {
        vectors
            .put_vector(
                "root-test",
                row.fingerprint.as_ref().unwrap(),
                &vec![0.25; crate::visual_search::DIMENSIONS],
            )
            .unwrap();
    }
    let before_vectors = vectors.vectors("root-test").unwrap();
    let sidebar = window.imp().sidebar.borrow().clone().unwrap();
    // Even a legacy top-level config now exposes deep folders. Expanding
    // doesn't decode files or enter disabled children.
    sidebar.imp().collapsed_folder_paths.borrow_mut().clear();
    sidebar.refresh_active_library(window.app_state());
    settle(150);
    let visible_folder_paths = || {
        find_widgets::<crate::ui::sidebar::FolderRow>(sidebar.upcast_ref())
            .iter()
            .map(|row| row.path())
            .collect::<Vec<_>>()
    };
    // Root is initially collapsed by the default tree. Open it and keep.
    let expand = |path: &Path| {
        let row = find_widgets::<crate::ui::sidebar::FolderRow>(sidebar.upcast_ref())
            .into_iter()
            .find(|row| row.path() == path)
            .unwrap();
        row.disclosure_button().unwrap().emit_clicked();
    };
    expand(&narrow);
    pump_until(|| visible_folder_paths().contains(&deep));
    assert!(window.lookup_action("choose-library-root").is_some());
    assert!(window
        .change_library_root(PathBuf::from("relative"))
        .is_err());
    window.change_library_root(narrow.clone()).unwrap();
    pump_until(|| {
        window
            .app_state()
            .borrow()
            .settings
            .active_library()
            .unwrap()
            .root
            == narrow
            && window.app_state().borrow().library.image_count() == 1
    });
    let view = crate::buckets::view(
        &index,
        bucket.id,
        std::slice::from_ref(&narrow),
        &[disabled.clone(), blocked.clone()],
    )
    .unwrap();
    assert_eq!(view.paths.len(), 2);
    assert!(!view.paths.contains(&paths[0]));
    assert_eq!(view.missing, 0);
    let reloaded = AppSettings::load();
    assert_eq!(
        reloaded.active_library_id.as_deref(),
        Some(library.as_str())
    );
    assert_eq!(
        reloaded.active_library().unwrap().folder_mode,
        FolderMode::TopLevel
    );
    assert_eq!(
        reloaded.active_library().unwrap().ignored_folders,
        vec![disabled.clone(), blocked.clone()]
    );
    assert_eq!(reloaded.libraries[1], inactive);
    // Narrow again then widen immediately: the old sidebar worker must not
    // restore its tree or open the stale root after the latest choice.
    window.change_library_root(deep.clone()).unwrap();
    window.change_library_root(root.clone()).unwrap();
    pump_until(|| {
        window.app_state().borrow().library.current_folder.as_ref() == Some(&deep)
            && visible_folder_paths().contains(&root)
    });
    settle(200);
    assert_eq!(
        window
            .app_state()
            .borrow()
            .settings
            .active_library()
            .unwrap()
            .root,
        root
    );
    let view = crate::buckets::view(
        &index,
        bucket.id,
        std::slice::from_ref(&root),
        &[disabled.clone(), blocked.clone()],
    )
    .unwrap();
    assert_eq!((view.paths.len(), view.missing), (3, 0));
    assert_eq!(index.all_bucket_members().unwrap().len(), members.len());
    for (path, value) in fingerprints {
        assert_eq!(
            index.cached_fingerprints().unwrap().get(&path),
            Some(&value)
        );
    }
    assert_eq!(vectors.vectors("root-test").unwrap(), before_vectors);
    assert_eq!(tags.stored_rows().unwrap(), tag_rows);
    for (path, bytes) in paths.iter().zip(originals) {
        assert_eq!(std::fs::read(path).unwrap(), bytes);
    }
    gio::prelude::ActionGroupExt::activate_action(&window, "show-preferences", None);
    pump_until(|| window.has_modal_sheet());
    let prefs_card = active_sheet(&window).unwrap();
    let rows = find_sharpr_rows(prefs_card.upcast_ref());
    // The root is listed on its own row, with its switch on.
    assert!(rows.iter().any(|row| {
        find_widgets::<gtk4::Switch>(row.upcast_ref())
            .first()
            .is_some_and(|switch| switch.is_active())
    }));
    assert!(!rows.iter().any(|row| matches!(
        row_title_text(row).as_deref(),
        Some("Add Library" | "Export Buckets" | "Import Buckets")
    )));
    pump_until(|| active_sheet(&window).is_some_and(|sheet| sheet.is_mapped()));
    settle(200);
    screenshot(
        &window,
        &root.parent().unwrap().join("one-root-preferences.png"),
    );
    window.close_sheet();
    window.close();
}

fn menu_rows(model: &gio::MenuModel) -> Vec<(String, String)> {
    let mut rows = Vec::new();
    for i in 0..model.n_items() {
        let label = model
            .item_attribute_value(i, "label", None)
            .and_then(|value| value.get::<String>());
        let action = model
            .item_attribute_value(i, "action", None)
            .and_then(|value| value.get::<String>());
        if let Some(label) = label {
            rows.push((label, action.unwrap_or_default()));
        }
        for link in ["section", "submenu"] {
            if let Some(child) = model.item_link(i, link) {
                rows.extend(menu_rows(&child));
            }
        }
    }
    rows
}

#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn phase_nine_help_viewer_menu_and_theme_layouts() {
    let root = isolated_fixture("phase-nine-polish");
    std::fs::create_dir_all(&root).unwrap();
    for i in 0..3 {
        image::RgbImage::from_fn(640, 360, |x, y| {
            image::Rgb([(x / 3) as u8, (y / 2) as u8, 70 + i * 50])
        })
        .save(root.join(format!("image-{i}.png")))
        .unwrap();
    }
    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    let library = settings
        .add_library("Polish", root.clone(), FolderMode::TopLevel)
        .unwrap();
    settings.set_active_library_last_folder(Some(root.clone()));
    settings.set_metadata_visible(false); // Retired switch must not hide the contextual readout.
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1024, 600);
    window.present();
    pump_until(|| window.app_state().borrow().library.image_count() == 3 && window.is_mapped());
    let strip = window.imp().filmstrip.borrow().clone().unwrap();
    let viewer = window.imp().viewer.borrow().clone().unwrap();
    pump_until(|| {
        viewer.current_path().is_some()
            && viewer.imp().picture.paintable().is_some()
            && viewer.imp().metadata_chip.imp().has_metadata.get()
    });
    assert!(viewer.imp().metadata_chip.imp().enabled.get());
    assert!(
        !AppSettings::load().metadata_visible,
        "legacy key stays stored"
    );
    let icons = gtk4::IconTheme::for_display(&gdk4::Display::default().unwrap());
    for name in [
        "bucket",
        "add-bucket",
        "compare",
        "crop",
        "export",
        "below-4k",
        "copies",
    ] {
        assert!(
            icons.has_icon(&format!("sharpr-{name}-symbolic")),
            "bundled {name} icon"
        );
    }
    let primary = menu_rows(SharprWindow::build_primary_menu().upcast_ref());
    assert!(primary.iter().any(|(label, _)| label == "Help"));
    assert!(!primary.iter().any(|(label, _)| matches!(
        label.as_str(),
        "Show Overlay" | "Fit to Window" | "Manual" | "Keyboard Shortcuts" | "About Sharpr"
    )));
    let path = viewer.current_path().unwrap();
    strip.set_action_selection_to_path(&path);
    assert!(strip.open_context_menu_for_current());
    let row_menu = find_widgets::<gtk4::PopoverMenu>(strip.upcast_ref())
        .into_iter()
        .find(|menu| menu.is_visible())
        .unwrap();
    let expected = menu_rows(&row_menu.menu_model().unwrap());
    row_menu.popdown();
    assert!(strip.open_viewer_menu(&viewer, 100.0, 100.0));
    let image_menu = &viewer.imp().image_menu;
    pump_until(|| image_menu.is_mapped());
    assert_eq!(menu_rows(&image_menu.menu_model().unwrap()), expected);
    settle(250);
    screenshot(
        &window,
        &root.parent().unwrap().join("viewer-image-menu.png"),
    );
    image_menu.popdown();
    // Invoke the shared bucket writer from the large viewer's action group.
    let index = window.app_state().borrow().library_index.clone().unwrap();
    let bucket = index
        .create_collection(&library, None, "Viewer choice", &[], None, None)
        .unwrap();
    window
        .app_state()
        .borrow_mut()
        .collections
        .push(bucket.clone());
    window
        .app_state()
        .borrow()
        .settings
        .remember_bucket(bucket.id);
    gtk4::prelude::WidgetExt::activate_action(&viewer, "filmstrip.add-last-bucket", None).unwrap();
    pump_until(|| index.all_bucket_members().unwrap().len() == 1);
    assert_eq!(index.all_bucket_members().unwrap()[0].last_path, path);
    window.enter_presentation_mode();
    pump_until(|| window.is_fullscreen());
    settle(350);
    viewer.grab_focus();
    if !strip.is_mapped() {
        assert!(!strip.open_context_menu_for_current());
    }
    assert!(window_shortcut(&window, "<Shift>F10|Menu"));
    pump_until(|| {
        find_widgets::<gtk4::PopoverMenu>(window.upcast_ref())
            .iter()
            .any(|popover| popover.is_mapped())
    });
    for popover in find_widgets::<gtk4::PopoverMenu>(window.upcast_ref()) {
        popover.popdown();
    }
    window.exit_presentation_mode();
    pump_until(|| !window.is_fullscreen());
    settle(350);
    let settings_gtk = gtk4::Settings::default().unwrap();
    if std::env::var("SHARPR_HIGH_CONTRAST").as_deref() == Ok("1") {
        assert!(crate::ui::look::is_high_contrast());
        assert!(window.has_css_class("sharpr-high-contrast"));
    }
    for (theme, scheme) in [
        ("light-desktop", gtk4::InterfaceColorScheme::Default),
        ("dark", gtk4::InterfaceColorScheme::Dark),
    ] {
        settings_gtk.set_gtk_interface_color_scheme(scheme);
        assert_dark();
        for (width, height) in [(1024, 600), (1600, 900)] {
            window.set_default_size(width, height);
            pump_until(|| window.width() == width && window.height() == height);
            settle(150);
            let menu = find_widgets::<gtk4::MenuButton>(window.upcast_ref())
                .into_iter()
                .find(|button| button.tooltip_text().as_deref() == Some("Main Menu"))
                .unwrap();
            let before = menu.compute_bounds(&window).unwrap();
            window.show_inline_search();
            let entry = window.imp().inline_search_entry.borrow().clone().unwrap();
            entry.set_text("png ");
            pump_until(|| {
                window.app_state().borrow().library.current_folder.is_none()
                    && window.app_state().borrow().library.image_count() == 3
            });
            settle(150);
            let after = menu.compute_bounds(&window).unwrap();
            assert_eq!((before.x(), before.y()), (after.x(), after.y()));
            assert!(after.x() + after.width() <= width as f32);
            screenshot(
                &window,
                &root
                    .parent()
                    .unwrap()
                    .join(format!("polish-{theme}-{width}.png")),
            );
            window.close_browse_search();
            settle(350);
            gtk4::prelude::WidgetExt::activate_action(&window, "win.show-help", None).unwrap();
            pump_until(|| active_sheet(&window).is_some_and(|sheet| sheet.is_mapped()));
            settle(150);
            let help = active_sheet(&window).unwrap();
            let rows = find_widgets::<gtk4::ListBoxRow>(help.upcast_ref());
            assert_eq!(rows.len(), 5);
            screenshot(
                &window,
                &root
                    .parent()
                    .unwrap()
                    .join(format!("help-{theme}-{width}.png")),
            );
            rows.into_iter()
                .find(|row| {
                    find_widgets::<gtk4::Label>(row.upcast_ref())
                        .iter()
                        .any(|l| l.text() == "Keyboard Shortcuts")
                })
                .unwrap()
                .emit_by_name::<()>("activate", &[]);
            // Help closes first, then the Keys Sheet opens in front.
            pump_until(|| window.sheet_host().unwrap().name() == Some(crate::ui::keys_sheet::NAME));
            assert_eq!(app.windows().len(), 1);
            window.close_sheet();
            assert!(!window.has_modal_sheet());
        }
    }
    window.close();
}

/// An image smaller than the screen keeps filling the viewer when the view
/// grows (fullscreen, sidebar, resize), not only after a zoom (user, October
/// 15: a 2,048 px crop copy stayed small in fullscreen).
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn small_image_keeps_fitting_when_the_viewer_grows() {
    let root = isolated_fixture("fit-on-resize");
    std::fs::create_dir_all(&root).unwrap();
    image::RgbImage::from_pixel(320, 180, image::Rgb([40, 120, 200]))
        .save(root.join("small.png"))
        .unwrap();
    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Fit", root.clone(), FolderMode::TopLevel)
        .unwrap();
    settings.set_active_library_last_folder(Some(root.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1600, 900);
    window.present();
    let viewer = window.imp().viewer.borrow().clone().unwrap();
    pump_until(|| window.is_mapped() && viewer.imp().picture.paintable().is_some());
    let fitted = |viewer: &crate::ui::viewer::ViewerPane| {
        let imp = viewer.imp();
        let (view_w, view_h) = (
            imp.scrolled_window.width() as f64,
            imp.scrolled_window.height() as f64,
        );
        let expected = (view_w / 320.0).min(view_h / 180.0) * 320.0;
        (imp.picture.width() as f64 - expected).abs() <= 2.0
    };
    pump_until(|| fitted(&viewer));
    // Presentation hides both side panels, so the view grows without the
    // viewer being remapped.
    let before = viewer.imp().scrolled_window.width();
    window.enter_presentation_mode();
    pump_until(|| viewer.imp().scrolled_window.width() > before);
    // The side panels animate away; the picture must end up filling the view.
    pump_until(|| fitted(&viewer));
    window.close();
}

/// D65/D66: Crop Copy, Duplicate and Export from Browse put the result and
/// the original in the image's own workspace on the Edit Bench, show it
/// there, and Undo takes all of it back, the emptied workspace included.
/// Nothing joins the old Edits buckets, and no original changes.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn edits_from_browse_go_to_the_edit_bench_and_undo_home() {
    let root = isolated_fixture("edit-bench");
    let (photos, work) = (root.join("Photos"), root.join("Work"));
    std::fs::create_dir_all(&photos).unwrap();
    let files = ["a.png", "b.png", "c.png"].map(|name| photos.join(name));
    for (path, shade) in files.iter().zip([60u8, 120, 180]) {
        image::RgbImage::from_pixel(160, 90, image::Rgb([shade, 60, 40]))
            .save(path)
            .unwrap();
    }
    let [a, b, c] = &files;
    let bytes = files.each_ref().map(|path| std::fs::read(path).unwrap());
    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Bench", root.clone(), FolderMode::DrillDown)
        .unwrap();
    settings.set_workbench_root(&work).unwrap();
    settings.set_active_library_last_folder(Some(photos.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1024, 600);
    window.present();
    let state = window.app_state();
    pump_until(|| {
        let st = state.borrow();
        window.is_mapped() && st.library.image_count() == 3 && !st.bucket_migration_pending
    });
    let line = window.receipt_line().unwrap();
    let strip = window.imp().filmstrip.borrow().clone().unwrap();
    let viewer = window.imp_viewer().unwrap();
    let texts = || line.buttons().iter().map(button_text).collect::<Vec<_>>();
    let press = |label: &str| {
        line.buttons()
            .into_iter()
            .find(|button| button_text(button) == label)
            .unwrap_or_else(|| panic!("no {label} on the receipt"))
            .emit_clicked();
    };
    let listed = || -> Vec<PathBuf> {
        let st = state.borrow();
        (0..st.library.image_count())
            .filter_map(|i| st.library.entry_at(i))
            .map(|entry| entry.path())
            .collect()
    };
    let in_stage = |stage: &str| -> Vec<PathBuf> {
        let mut paths: Vec<_> = std::fs::read_dir(work.join(stage))
            .map(|entries| entries.filter_map(Result::ok).map(|e| e.path()).collect())
            .unwrap_or_default();
        paths.sort();
        paths
    };
    let cue = |path: &Path| {
        strip
            .imp()
            .bench_cues
            .borrow()
            .get(path)
            .map(|cue| (cue.label.clone(), cue.warning))
    };
    // Each edit from Browse opens the image's own workspace (D66).
    let in_workspace = |name: &str| {
        window
            .selected_workbench()
            .is_some_and(|bench| bench.folder.path == work.join(name))
    };
    let shots = root.with_extension("captures");
    std::fs::create_dir_all(&shots).unwrap();

    // Crop the second image: the view follows its crop to its workspace.
    window.select_path(b);
    pump_until(|| viewer.current_path().as_ref() == Some(b));
    window.present_copy_dialog(crate::ui::filmstrip::CopyKind::Crop, vec![b.clone()]);
    pump_until(|| window.crop_session().is_some());
    let session = window.crop_session().unwrap();
    session.set_rect(crate::export::CropRect {
        x: 16,
        y: 9,
        width: 128,
        height: 72,
    });
    session.save();
    let staged = work.join("b/originals/b.png");
    pump_until(|| in_workspace("b") && listed().len() == 2 && texts() == ["Undo"]);
    let crop = in_stage("b/cropped").remove(0);
    assert_eq!(listed(), [staged.clone(), crop.clone()]);
    pump_until(|| viewer.current_path().as_ref() == Some(&crop));
    assert!(!b.exists());
    assert_eq!(std::fs::read(&staged).unwrap(), bytes[1]);
    assert_eq!(cue(&staged), Some(("Original".into(), false)));
    assert_eq!(cue(&crop), Some(("Crop".into(), false)));
    window
        .imp()
        .presentation_outer_split
        .borrow()
        .as_ref()
        .unwrap()
        .set_show_sidebar(true);
    settle(350);
    screenshot(&window, &shots.join("bench-after-crop-1024.png"));

    // Undo: the crop goes, the original is home, and so is the user.
    press("Undo");
    pump_until(|| b.is_file() && !crop.exists() && !staged.exists());
    // The emptied workspace goes too.
    pump_until(|| !work.join("b").exists());
    pump_until(|| state.borrow().scope == ViewScope::Folder(photos.clone()) && listed().len() == 3);
    pump_until(|| viewer.current_path().as_ref() == Some(b));
    assert_eq!(std::fs::read(b).unwrap(), bytes[1]);

    // Duplicate, then export the same original again: one group, and the
    // original moves only once.
    window.duplicate_file(a.clone());
    let staged = work.join("a/originals/a.png");
    pump_until(|| in_workspace("a") && listed().len() == 2);
    let duplicate = in_stage("a/duplicated").remove(0);
    assert_eq!(std::fs::read(&duplicate).unwrap(), bytes[0]);
    let options = crate::export::batch::ExportOptions {
        format: crate::export::OutputFormat::Png,
        destination: PathBuf::new(),
        lossless: true,
        quality: 90,
        fit: Some((80, 80)),
    };
    window.start_export_to_bench(vec![staged.clone()], "my sizes".into(), options);
    pump_until(|| listed().len() == 3);
    let export = in_stage("a/my sizes").remove(0);
    assert_eq!(
        listed(),
        [staged.clone(), duplicate.clone(), export.clone()]
    );
    assert_eq!(cue(&export), Some(("Export".into(), false)));
    assert_eq!(std::fs::read(&staged).unwrap(), bytes[0]);

    // A chip shows one subfolder of the workspace; the rest does not
    // "arrive" beside it, and the whole workspace's Table layout is left alone.
    window.set_edit_bench_subfolder(Some("my sizes".into()));
    assert_eq!(listed(), std::slice::from_ref(&export));
    window.roots_changed();
    settle(1500);
    assert_eq!(listed(), std::slice::from_ref(&export));
    let bench = window.selected_workbench().unwrap();
    window.enter_table(None);
    pump_until(|| window.table_active());
    assert!(!window.table_has_whole_workbench(bench.id));
    window.exit_table();
    pump_until(|| !window.table_active());

    // Another program saves into a new folder of the workspace: it belongs
    // to the workspace's one original, nothing to sort out, and only All
    // shows it.
    let external = work.join("a/gimp/stray.png");
    std::fs::create_dir_all(external.parent().unwrap()).unwrap();
    std::fs::copy(c, &external).unwrap();
    window.roots_changed();
    pump_until(|| {
        window
            .imp()
            .workbenches
            .all_paths
            .borrow()
            .contains(&external)
    });
    assert_eq!(listed(), std::slice::from_ref(&export));
    window.set_edit_bench_subfolder(None);
    pump_until(|| listed().contains(&external) && listed().len() == 4);
    assert!(!cue(&external).is_some_and(|(_, warning)| warning));
    assert!(!window.can_assign_bench_original(&external));
    settle(200);
    screenshot(&window, &shots.join("bench-groups-1024.png"));
    window.set_default_size(1920, 1080);
    pump_until(|| window.width() == 1920);
    settle(350);
    screenshot(&window, &shots.join("bench-groups-1920.png"));
    window.set_default_size(1024, 600);

    // The user is typing when an edit ends: they stay, with a way there.
    window.go_to(&location::Place::Folder(photos.clone()));
    pump_until(|| state.borrow().scope == ViewScope::Folder(photos.clone()) && listed().len() == 2);
    line.dismiss_all();
    window.show_inline_search();
    let entry = window.imp().inline_search_entry.borrow().clone().unwrap();
    entry.grab_focus();
    settle(100);
    window.duplicate_file(c.clone());
    pump_until(|| texts() == ["Open", "Undo"]);
    assert_eq!(state.borrow().scope, ViewScope::Folder(photos.clone()));
    pump_until(|| listed() == [b.clone()]);
    window.close_browse_search();
    press("Open");
    pump_until(|| in_workspace("c") && listed().len() == 2);
    press("Undo");
    pump_until(|| c.is_file() && !work.join("c").exists());
    assert_eq!(std::fs::read(c).unwrap(), bytes[2]);

    // D35's buckets are no longer filled.
    let index = state.borrow().library_index.clone().unwrap();
    assert!(index.list_collections().unwrap().is_empty());
    window.close();
}

/// Reported December 15: an export once landed in the Sharpr repository
/// (the folder chosen earlier for README screenshots, offered again as
/// "Export to Sharpr"), and a WebP export sometimes needed a second try
/// (an image still being moved was skipped without a word).
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn export_never_reuses_an_outside_folder_and_waits_for_a_move() {
    let root = isolated_fixture("export-outside-folder");
    let (photos, work, outside) = (
        root.join("Lib/Photos"),
        root.join("Lib/Work"),
        root.join("Projects/Sharpr"),
    );
    std::fs::create_dir_all(&photos).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    let a = photos.join("a.png");
    image::RgbImage::from_pixel(160, 90, image::Rgb([90, 60, 40]))
        .save(&a)
        .unwrap();
    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Lib", root.join("Lib"), FolderMode::DrillDown)
        .unwrap();
    settings.set_workbench_root(&work).unwrap();
    settings.set_active_library_last_folder(Some(photos.clone()));
    let mut export = settings.webp_export.clone();
    export.dir = Some(outside.clone());
    settings.set_webp_export(export);
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1024, 600);
    window.present();
    let state = window.app_state();
    pump_until(|| {
        let st = state.borrow();
        window.is_mapped() && st.library.image_count() == 1 && !st.bucket_migration_pending
    });
    assert_eq!(
        state.borrow().settings.webp_export.dir.as_ref(),
        Some(&outside)
    );

    // Folder only offers Wallpapers, not the outside folder used before.
    crate::ui::export_dialog::present(&window, vec![a.clone()]);
    pump_until(|| window.has_modal_sheet());
    let dialog = active_sheet(&window).unwrap();
    let confirm = export_to_folder_only(dialog.upcast_ref());
    let label = confirm.label().unwrap();
    assert!(label.ends_with("Wallpapers"), "{label}");
    assert!(!label.contains("Sharpr"), "{label}");
    window.close_sheet();
    pump_until(|| !window.has_modal_sheet());

    // An image still being moved: the export waits and then runs.
    window
        .imp()
        .file_jobs_pending
        .borrow_mut()
        .insert(a.clone());
    let options = crate::export::batch::ExportOptions {
        format: crate::export::OutputFormat::Webp,
        destination: PathBuf::new(),
        lossless: true,
        quality: 90,
        fit: None,
    };
    window.start_export_to_bench(vec![a.clone()], "compressed".into(), options);
    settle(300);
    assert!(a.is_file(), "nothing moves while the file job runs");
    assert!(!work.join("a").exists());
    window.imp().file_jobs_pending.borrow_mut().clear();
    window.run_file_job_waiters();
    // One image: its own workspace (D66).
    pump_until(|| work.join("a/compressed/a.webp").is_file());
    assert!(work.join("a/originals/a.png").is_file());
    assert!(!outside.read_dir().unwrap().any(|_| true));
    window.close();
}

/// D67: an image edited elsewhere is added to its original, compared, and
/// sent home under the original's name; copies pasted into a workspace leave
/// their source alone; several covers open on the Table together.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn an_external_edit_is_compared_and_takes_its_originals_place() {
    let root = isolated_fixture("external-edit");
    let (photos, downloads, work) = (
        root.join("Photos"),
        root.join("Downloads"),
        root.join("Work"),
    );
    let outside = root.with_extension("outside");
    for dir in [&photos, &downloads, &outside] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let save = |path: &Path, shade: u8| {
        image::RgbImage::from_pixel(160, 90, image::Rgb([shade, 60, 40]))
            .save(path)
            .unwrap();
        std::fs::read(path).unwrap()
    };
    let (wall, tower) = (photos.join("wall.jpg"), photos.join("tower.png"));
    let wall_bytes = save(&wall, 40);
    save(&tower, 90);
    let edit = outside.join("Horned Rider.png");
    let edit_bytes = save(&edit, 160);
    let download = downloads.join("Other Edit.png");
    let download_bytes = save(&download, 200);

    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("External", root.clone(), FolderMode::DrillDown)
        .unwrap();
    settings.set_workbench_root(&work).unwrap();
    settings.set_active_library_last_folder(Some(photos.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1024, 600);
    window.present();
    let state = window.app_state();
    pump_until(|| {
        let st = state.borrow();
        window.is_mapped() && st.library.image_count() == 2 && !st.bucket_migration_pending
    });
    let strip = window.imp().filmstrip.borrow().clone().unwrap();
    let shots = root.with_extension("captures");
    std::fs::create_dir_all(&shots).unwrap();
    let comparing = || state.borrow().scope == ViewScope::Compare;
    let mapped_button = |label: &str| {
        find_widgets::<gtk4::Button>(window.upcast_ref())
            .into_iter()
            .find(|button| button_text(button) == label && button.is_mapped())
    };

    // The picker says so when nothing looks alike, and nothing is chosen.
    window.add_as_edit_of(wall.clone());
    let picker = || work_sheet(&window, "add-as-edit-of");
    pump_until(|| {
        picker().is_some_and(|card| {
            find_widgets::<gtk4::Label>(card.upcast_ref())
                .iter()
                .any(|label| label.text().starts_with("No similar image"))
        })
    });
    assert!(!mapped_button("Add & Compare").unwrap().is_sensitive());
    settle(150);
    screenshot(&window, &shots.join("add-as-edit-of.png"));
    window.close_sheet();

    // With Visual Search's vectors, the closest library image comes first.
    let index = state.borrow().library_index.clone().unwrap();
    let mut rows = Vec::new();
    let model_dir = crate::visual_search::files::model_dir();
    if crate::visual_search::files::locate().is_err() {
        std::fs::create_dir_all(model_dir.join("runtime")).unwrap();
        for file in [
            crate::visual_search::files::MODEL_FILE,
            crate::visual_search::files::PROJECTOR_FILE,
        ] {
            std::fs::write(model_dir.join(file), b"GGUF placeholder").unwrap();
        }
        // A server that never starts, so indexing records nothing.
        let server = model_dir.join("runtime").join("llama-server");
        std::fs::write(&server, "#!/bin/sh\nexit 1\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&server, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let store =
        crate::visual_search::store::Store::open(&crate::visual_search::store::default_path())
            .unwrap();
    let key = store
        .model_key(&crate::visual_search::files::locate().unwrap())
        .unwrap();
    for (path, degrees) in [(&download, 0f32), (&wall, 12.0), (&tower, 24.0)] {
        let (size, mtime) = crate::fingerprint::file_stamp(&std::fs::metadata(path).unwrap());
        let hash = crate::fingerprint::hash_file(path).unwrap();
        let mut vector = vec![0.0; crate::visual_search::DIMENSIONS];
        vector[0] = degrees.to_radians().cos();
        vector[1] = degrees.to_radians().sin();
        store.put_vector(&key, &hash, &vector).unwrap();
        rows.push((path.clone(), size, mtime, hash));
    }
    index.store_fingerprints(&rows).unwrap();
    window.add_as_edit_of(download.clone());
    pump_until(|| {
        picker().is_some_and(|card| {
            find_widgets::<gtk4::Label>(card.upcast_ref())
                .iter()
                .any(|label| label.text() == "wall.jpg" && label.is_mapped())
        })
    });
    settle(400);
    screenshot(&window, &shots.join("add-as-edit-of-found.png"));
    window.close_sheet();

    // Added: the original is staged, the edit beside it, both in Compare.
    window.add_edits(
        vec![edit.clone()],
        crate::workbench::EditTarget::Original(wall.clone()),
    );
    let (staged, placed) = (
        work.join("wall/originals/wall.jpg"),
        work.join("wall/edited/Horned Rider.png"),
    );
    pump_until(comparing);
    let page = window.imp().compare_page.borrow().clone().unwrap();
    assert_eq!(page.survivors(), [staged.clone(), placed.clone()]);
    assert_eq!(std::fs::read(&staged).unwrap(), wall_bytes);
    assert_eq!(std::fs::read(&edit).unwrap(), edit_bytes);
    assert!(mapped_button("Use This Edit…").is_none());
    // Its notice waits for Compare to close, clear of the buttons there.
    let notice = || window.receipt_line().unwrap().shown();
    assert!(notice().is_none());
    // The original alone offers nothing to use; the edit does.
    page.handle_key(gdk4::Key::Left, gdk4::ModifierType::empty());
    settle(50);
    assert!(mapped_button("Use This Edit…").is_none());
    page.handle_key(gdk4::Key::z, gdk4::ModifierType::CONTROL_MASK);
    page.handle_key(gdk4::Key::Right, gdk4::ModifierType::empty());
    assert_eq!(page.survivors(), std::slice::from_ref(&placed));
    pump_until(|| mapped_button("Use This Edit…").is_some());
    settle(600);
    screenshot(&window, &shots.join("use-this-edit.png"));
    mapped_button("Use This Edit…").unwrap().emit_clicked();
    let send_home = crate::ui::window::workbench_sidebar::SEND_HOME;
    pump_until(|| work_sheet(&window, send_home).is_some_and(|card| card.is_mapped()));
    // Cancelled, the edit can still be taken back.
    assert!(notice().is_none());
    window.close_sheet();
    pump_until(|| notice().is_some_and(|shown| shown.title().starts_with("Added")));
    window.receipt_line().unwrap().dismiss_all();
    window.request_use_edit(placed.clone());
    pump_until(|| work_sheet(&window, send_home).is_some_and(|card| card.is_mapped()));
    let sheet = work_sheet(&window, send_home).unwrap();
    let filename = find_widgets::<gtk4::Entry>(sheet.upcast_ref()).remove(0);
    assert_eq!(
        filename.text(),
        "wall.png",
        "the original's name, its own format"
    );
    settle(150);
    screenshot(&window, &shots.join("use-this-edit-sheet.png"));
    window
        .sheet_host()
        .unwrap()
        .handle_key(gdk4::Key::Return, gdk4::ModifierType::empty());
    let home = photos.join("wall.png");
    pump_until(|| home.is_file() && !placed.exists());
    assert_eq!(std::fs::read(&home).unwrap(), edit_bytes);
    assert_eq!(std::fs::read(&staged).unwrap(), wall_bytes);

    // A copy pasted into a workspace stays a copy, linked to its original.
    pump_until(|| !window.imp().workbenches.open_pending.get());
    settle(800);
    let bench = window.selected_workbench().unwrap();
    assert_eq!(bench.folder.path, work.join("wall"));
    assert!(window.copy_files(vec![download.clone()], false));
    pump_until(|| {
        window
            .clipboard()
            .formats()
            .contains_type(gdk4::FileList::static_type())
    });
    assert!(window.paste_files());
    pump_until(comparing);
    let pasted = work.join("wall/edited/Other Edit.png");
    assert_eq!(page.survivors(), [staged.clone(), pasted.clone()]);
    assert_eq!(std::fs::read(&download).unwrap(), download_bytes);
    page.close();
    pump_until(|| !comparing());
    pump_until(|| notice().is_some_and(|shown| shown.has_action()));

    // On that workspace's Table: files copy, and another edit opens there.
    window.enter_table(None);
    pump_until(|| window.table_active());
    let table = window.table().unwrap();
    pump_until(|| table.page.canvas.with_board(|board| board.len()) == Some(2));
    window
        .clipboard()
        .set_content(None::<&gdk4::ContentProvider>)
        .unwrap();
    table
        .page
        .canvas
        .select_paths(std::slice::from_ref(&staged), Some(&staged));
    assert!(window.can_return_bench_original(&staged));
    gtk4::prelude::ActionGroupExt::activate_action(&window, "table-copy-files", None);
    pump_until(|| {
        window
            .clipboard()
            .formats()
            .contains_type(gdk4::FileList::static_type())
    });
    window.add_edits(
        vec![edit.clone()],
        crate::workbench::EditTarget::Original(staged.clone()),
    );
    pump_until(comparing);
    page.handle_key(gdk4::Key::Right, gdk4::ModifierType::empty());
    assert!(mapped_button("Use This Edit…").is_some());
    page.close();
    pump_until(|| window.table_active());
    pump_until(|| table.page.canvas.with_board(|board| board.len()) == Some(3));
    window.exit_table();

    // Two covers chosen on the overview share one Table.
    window.request_send_paths(vec![tower.clone()]);
    pump_until(|| window.table_active());
    window.exit_table();
    window.open_workbench(window.edit_bench_workbench().unwrap(), false, |_| {});
    pump_until(|| window.edit_bench_overview_open() && state.borrow().library.image_count() == 2);
    strip.select_all();
    window.enter_table(None);
    pump_until(|| window.table_active());
    pump_until(|| table.page.canvas.with_board(|board| board.len()) == Some(2));
    let cards: HashSet<PathBuf> = {
        table.page.canvas.select_paths(
            &[staged.clone(), work.join("tower/originals/tower.png")],
            None,
        );
        table.page.canvas.selection().into_iter().collect()
    };
    assert_eq!(cards.len(), 2, "both covers are on the board");
    window.exit_table();
    window.close();
    let _ = std::fs::remove_dir_all(&outside);
}

/// D66: Edit on two images makes a workspace for each; the Edit Bench lists
/// one cover per workspace, and activating a cover opens that workspace on
/// its own Table. Exporting several images outside a workspace makes one
/// batch workspace.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn the_edit_bench_lists_workspaces_and_a_batch_export_gets_one() {
    let root = isolated_fixture("edit-workspaces");
    let (photos, work) = (root.join("Photos"), root.join("Work"));
    std::fs::create_dir_all(&photos).unwrap();
    let files = ["a.png", "b.png", "c.png", "d.png"].map(|name| photos.join(name));
    for (path, shade) in files.iter().zip([40u8, 90, 140, 190]) {
        image::RgbImage::from_pixel(160, 90, image::Rgb([shade, 60, 40]))
            .save(path)
            .unwrap();
    }
    let [a, b, c, d] = &files;
    let bytes = files.each_ref().map(|path| std::fs::read(path).unwrap());
    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Workspaces", root.clone(), FolderMode::DrillDown)
        .unwrap();
    settings.set_workbench_root(&work).unwrap();
    settings.set_active_library_last_folder(Some(photos.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1024, 600);
    window.present();
    let state = window.app_state();
    pump_until(|| {
        let st = state.borrow();
        window.is_mapped() && st.library.image_count() == 4 && !st.bucket_migration_pending
    });
    let strip = window.imp().filmstrip.borrow().clone().unwrap();
    let listed = || -> Vec<PathBuf> {
        let st = state.borrow();
        (0..st.library.image_count())
            .filter_map(|i| st.library.entry_at(i))
            .map(|entry| entry.path())
            .collect()
    };

    // Edit on two images: a workspace each, then the Edit Bench's overview.
    window.request_send_paths(vec![a.clone(), b.clone()]);
    let (in_a, in_b) = (
        work.join("a/originals/a.png"),
        work.join("b/originals/b.png"),
    );
    pump_until(|| in_a.is_file() && in_b.is_file() && window.edit_bench_overview_open());
    // Newest workspace first.
    pump_until(|| listed() == [in_b.clone(), in_a.clone()]);
    assert_eq!(std::fs::read(&in_a).unwrap(), bytes[0]);
    let cue = |path: &Path| {
        strip
            .imp()
            .bench_cues
            .borrow()
            .get(path)
            .map(|cue| cue.label.clone())
    };
    assert_eq!(cue(&in_a).as_deref(), Some("a"));
    assert_eq!(cue(&in_b).as_deref(), Some("b"));

    // A file saved into a workspace changes its cover's count, not the list.
    let made = work.join("b/upscaled/b-4x.png");
    std::fs::create_dir_all(made.parent().unwrap()).unwrap();
    std::fs::copy(&in_b, &made).unwrap();
    window.roots_changed();
    pump_until(|| {
        strip
            .imp()
            .bench_cues
            .borrow()
            .get(&in_b)
            .is_some_and(|cue| cue.detail.starts_with("2 images"))
    });
    assert_eq!(listed(), [in_b.clone(), in_a.clone()]);

    // The images a cover stands for are not arrivals: once settled, the
    // overview is not listed again, so marks and the open menu stay.
    let wait = |ms: u64| {
        let until = std::time::Instant::now() + std::time::Duration::from_millis(ms);
        pump_until(|| std::time::Instant::now() >= until);
    };
    wait(1500);
    let opened = window.imp().workbenches.open_generation.get();
    strip.select_all();
    assert!(strip.open_context_menu_for_current());
    let menu_open = || {
        let mut open = false;
        let mut rows = vec![strip.imp().list_view.clone().upcast::<gtk4::Widget>()];
        while let Some(widget) = rows.pop() {
            open |= widget.is::<gtk4::PopoverMenu>() && widget.is_visible();
            rows.extend(std::iter::successors(widget.first_child(), |w| {
                w.next_sibling()
            }));
        }
        open
    };
    assert!(menu_open());
    window.schedule_view_look(root_watch::VIEW_AFTER_ROWS, true);
    wait(2500);
    assert_eq!(window.imp().workbenches.open_generation.get(), opened);
    assert!(menu_open(), "the image menu must stay open");
    assert_eq!(strip.selected_paths_for_action().len(), 2);
    // Compare from that menu takes both covers, across their workspaces.
    strip
        .activate_action("filmstrip.compare", None)
        .expect("compare is in the image menu");
    pump_until(|| state.borrow().scope == ViewScope::Compare);
    window.exit_compare_mode(Vec::new());
    pump_until(|| window.edit_bench_overview_open() && listed() == [in_b.clone(), in_a.clone()]);
    strip.clear_multi_selection();

    // An image behind a cover that goes away still updates the count.
    let spare = work.join("b/upscaled/b-8x.png");
    std::fs::copy(&in_b, &spare).unwrap();
    pump_until(|| {
        let cues = strip.imp().bench_cues.borrow();
        cues.get(&in_b)
            .is_some_and(|cue| cue.detail.starts_with("3 images"))
    });
    std::fs::remove_file(&spare).unwrap();
    pump_until(|| {
        let cues = strip.imp().bench_cues.borrow();
        cues.get(&in_b)
            .is_some_and(|cue| cue.detail.starts_with("2 images"))
    });
    // A cover that goes away makes room for the workspace's next image, and
    // takes its place again when it comes back.
    let aside = root.join("aside.png");
    std::fs::rename(&in_b, &aside).unwrap();
    pump_until(|| listed() == [made.clone(), in_a.clone()]);
    std::fs::rename(&aside, &in_b).unwrap();
    pump_until(|| listed() == [in_b.clone(), in_a.clone()]);

    // Activating a cover opens its workspace on its own Table.
    strip
        .imp()
        .list_view
        .emit_by_name::<()>("activate", &[&0u32]);
    pump_until(|| window.table_active());
    let table = window.table().unwrap();
    assert_eq!(table.page.source_text(), "b");
    pump_until(|| table.page.canvas.with_board(|board| board.len()) == Some(2));
    window.exit_table();
    pump_until(|| !window.table_active());
    assert!(window
        .selected_workbench()
        .is_some_and(|bench| bench.folder.path == work.join("b")));

    // Export of two images outside a workspace: one batch workspace.
    let options = crate::export::batch::ExportOptions {
        format: crate::export::OutputFormat::Png,
        destination: PathBuf::new(),
        lossless: true,
        quality: 90,
        fit: Some((80, 80)),
    };
    window.start_export_to_bench(vec![c.clone(), d.clone()], "exported".into(), options);
    let batch = || {
        std::fs::read_dir(&work)
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .find(|path| {
                path.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("Export ")
            })
    };
    pump_until(|| {
        batch().is_some_and(|dir| {
            std::fs::read_dir(dir.join("exported")).is_ok_and(|entries| entries.count() == 2)
        })
    });
    let batch = batch().unwrap();
    assert_eq!(
        std::fs::read(batch.join("originals/c.png")).unwrap(),
        bytes[2]
    );
    assert_eq!(
        std::fs::read(batch.join("originals/d.png")).unwrap(),
        bytes[3]
    );
    assert!(!c.exists() && !d.exists());
    window.close();
}

/// Reported December 15: images placed on the Edit Bench did not show on its
/// Table. A board put away earlier and a saved layout both held new edits
/// back in the Arrived tray (or left them off entirely). What Sharpr made
/// goes beside the image it came from.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn edits_made_while_the_bench_table_is_away_join_it() {
    let root = isolated_fixture("bench-table-joins");
    let (photos, work) = (root.join("Photos"), root.join("Work"));
    std::fs::create_dir_all(&photos).unwrap();
    let files = ["a.png", "b.png"].map(|name| photos.join(name));
    for (path, shade) in files.iter().zip([60u8, 160]) {
        image::RgbImage::from_pixel(160, 90, image::Rgb([shade, 60, 40]))
            .save(path)
            .unwrap();
    }
    let [a, _] = &files;
    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Bench", root.clone(), FolderMode::DrillDown)
        .unwrap();
    settings.set_workbench_root(&work).unwrap();
    settings.set_active_library_last_folder(Some(photos.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1024, 600);
    window.present();
    let state = window.app_state();
    pump_until(|| {
        let st = state.borrow();
        window.is_mapped() && st.library.image_count() == 2 && !st.bucket_migration_pending
    });
    let listed = || state.borrow().library.image_count();
    let in_workspace = || {
        window
            .selected_workbench()
            .is_some_and(|bench| bench.folder.path == work.join("a"))
    };
    let live = |path: &Path| {
        let table = window.table().unwrap();
        table
            .page
            .canvas
            .snapshot(|board, _| board.id_for(path).is_some_and(|id| board.is_live(id)))
            .unwrap_or(false)
    };

    // The first edit takes the user to the image's workspace; its Table is
    // saved.
    window.duplicate_file(a.clone());
    pump_until(|| in_workspace() && listed() == 2);
    let staged_a = work.join("a/originals/a.png");
    let bench = window.selected_workbench().unwrap();
    window.enter_table(Some(HashSet::new()));
    pump_until(|| window.table_active() && live(&staged_a));
    pump_until(|| window.table_has_whole_workbench(bench.id));
    settle(300);
    window.exit_table();
    pump_until(|| !window.table_active());

    // Another edit of it, made from Browse while the board is put away.
    let first_copies: Vec<PathBuf> = std::fs::read_dir(work.join("a/duplicated"))
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .collect();
    window.go_to(&location::Place::Folder(photos.clone()));
    pump_until(|| state.borrow().scope == ViewScope::Folder(photos.clone()));
    window.duplicate_file(staged_a.clone());
    pump_until(|| in_workspace() && listed() == 3);
    let staged_b = staged_a.clone();
    let copy_b = std::fs::read_dir(work.join("a/duplicated"))
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .find(|path| !first_copies.contains(path))
        .unwrap();
    window.enter_table(Some(HashSet::new()));
    pump_until(|| window.table_active() && live(&staged_b) && live(&copy_b));
    let table = window.table().unwrap();
    assert!(!table.page.is_arrived(&copy_b));
    assert!(!table.page.is_arrived(&staged_b));
    // The new copy sits beside its original.
    let (orig_rect, copy_rect) = table
        .page
        .canvas
        .snapshot(|board, _| {
            (
                board.card(board.id_for(&staged_b).unwrap()).rect,
                board.card(board.id_for(&copy_b).unwrap()).rect,
            )
        })
        .unwrap();
    assert!((copy_rect.y - orig_rect.y).abs() < 1.0 && copy_rect.x > orig_rect.x);

    // A file from another program still waits in Arrived.
    let stray = work.join("a/gimp/stray.png");
    std::fs::create_dir_all(stray.parent().unwrap()).unwrap();
    std::fs::copy(&staged_a, &stray).unwrap();
    window.roots_changed();
    pump_until(|| table.page.is_arrived(&stray));
    assert!(!live(&stray));
    window.exit_table();
    window.close();
}

#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn rename_from_the_menu_types_over_the_name_and_keeps_the_extension() {
    let root = isolated_fixture("rename-sheet");
    std::fs::create_dir_all(&root).unwrap();
    let original = root.join("holiday.photo.png");
    let neighbour = root.join("taken.png");
    for path in [&original, &neighbour] {
        image::RgbImage::from_pixel(160, 90, image::Rgb([200, 40, 40]))
            .save(path)
            .unwrap();
    }
    let bytes = std::fs::read(&original).unwrap();
    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Rename sheet", root.clone(), FolderMode::DrillDown)
        .unwrap();
    settings.set_active_library_last_folder(Some(root.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.present();
    pump_until(|| window.is_mapped() && window.app_state().borrow().library.image_count() == 2);
    // Rename… as a user picks it, from the image's menu (File Actions). The
    // menu hands the keyboard focus back to the filmstrip as it closes.
    let filmstrip = window.imp().filmstrip.borrow().clone().unwrap();
    let index = window
        .app_state()
        .borrow()
        .library
        .index_of_path(&original)
        .unwrap();
    filmstrip.navigate_to(index);
    pump_until(|| filmstrip.open_context_menu_for_current());
    let rename_item = || {
        find_widgets::<gtk4::Label>(window.upcast_ref())
            .into_iter()
            .filter(|label| label.label() == "Rename\u{2026}")
            .find_map(|label| {
                std::iter::successors(label.parent(), |w| w.parent())
                    .find(|w| w.type_().name() == "GtkModelButton")
            })
    };
    pump_until(|| rename_item().is_some());
    rename_item().unwrap().emit_by_name::<()>("clicked", &[]);
    pump_until(|| window.has_modal_sheet());
    let dialog = active_sheet(&window).unwrap();
    assert!(dialog.has_css_class("sharpr-sheet"));
    let entry = find_widgets::<gtk4::Entry>(dialog.upcast_ref())
        .into_iter()
        .next()
        .unwrap();
    let chip = find_widgets::<gtk4::Button>(dialog.upcast_ref())
        .into_iter()
        .find(|button| button.has_css_class("sharpr-extension-chip"))
        .unwrap();
    let rename = find_widgets::<gtk4::Button>(dialog.upcast_ref())
        .into_iter()
        .find(|button| button.label().as_deref() == Some("Rename"))
        .unwrap();
    assert_eq!(entry.text(), "holiday.photo");
    assert_eq!(chip.label().as_deref(), Some(".png"));
    // The field has the keyboard focus (on its inner text) with the whole
    // name selected, and keeps both once the menu has gone.
    let focused = || {
        gtk4::prelude::GtkWindowExt::focus(&window).is_some_and(|widget| widget.is_ancestor(&entry))
    };
    pump_until(|| focused() && entry.selection_bounds() == Some((0, 13)));
    settle(500);
    assert!(focused());
    assert_eq!(entry.selection_bounds(), Some((0, 13)));
    // Unchanged, empty, or another file's name: Rename stays off.
    assert!(!rename.is_sensitive());
    let shots = root.parent().unwrap();
    screenshot(&window, &shots.join("rename-sheet.png"));
    entry.set_text("taken");
    assert!(!rename.is_sensitive());
    let settings_gtk = gtk4::Settings::default().unwrap();
    settings_gtk.set_gtk_interface_color_scheme(gtk4::InterfaceColorScheme::Dark);
    settle(200);
    screenshot(&window, &shots.join("rename-sheet-taken-dark.png"));
    settings_gtk.set_gtk_interface_color_scheme(gtk4::InterfaceColorScheme::Default);
    assert_dark();
    entry.set_text("");
    assert!(!rename.is_sensitive());
    // The chip turns back into text, selecting the extension to edit.
    chip.emit_clicked();
    assert!(!chip.is_visible());
    assert_eq!(entry.text(), ".png");
    entry.set_text("trip");
    assert!(rename.is_sensitive());
    entry.set_text("trip.png");
    // Enter in the field renames.
    find_widgets::<gtk4::Text>(entry.upcast_ref())[0].emit_by_name::<()>("activate", &[]);
    let renamed = root.join("trip.png");
    pump_until(|| renamed.exists());
    assert!(!original.exists());
    assert_eq!(std::fs::read(&renamed).unwrap(), bytes);
    assert!(!window.has_modal_sheet());
    window.close();
}

#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn internal_rename_keeps_buckets_when_the_old_filename_is_reused() {
    let root = isolated_fixture("audit-rename");
    std::fs::create_dir_all(&root).unwrap();
    let original = root.join("a.png");
    let renamed = root.join("b.png");
    image::RgbImage::from_pixel(160, 90, image::Rgb([200, 40, 40]))
        .save(&original)
        .unwrap();
    let bytes = std::fs::read(&original).unwrap();
    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Audit rename", root.clone(), FolderMode::DrillDown)
        .unwrap();
    settings.set_active_library_last_folder(Some(root.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.present();
    pump_until(|| window.is_mapped() && window.app_state().borrow().library.image_count() == 1);
    let state = window.app_state();
    let index = state.borrow().library_index.clone().unwrap();
    let tags = state.borrow().tags.clone().unwrap();
    let library = state.borrow().settings.active_library_id.clone().unwrap();
    let bucket = index
        .create_collection(&library, None, "Keep", &[], None, None)
        .unwrap();
    crate::buckets::add_to_bucket(&index, bucket.id, std::slice::from_ref(&original)).unwrap();
    tags.add_tag(&original, "legacy");
    window
        .imp()
        .filmstrip
        .borrow()
        .as_ref()
        .unwrap()
        .emit_rename_requested(original.clone());
    pump_until(|| window.has_modal_sheet());
    let dialog = active_sheet(&window).unwrap();
    let entries = find_widgets::<gtk4::Entry>(dialog.upcast_ref());
    assert_eq!(entries.len(), 1);
    // The extension is a chip beside the name, so only the name is typed.
    entries[0].set_text("b");
    find_widgets::<gtk4::Button>(dialog.upcast_ref())
        .into_iter()
        .find(|button| button.label().as_deref() == Some("Rename"))
        .unwrap()
        .emit_clicked();
    pump_until(|| renamed.exists());
    image::RgbImage::from_pixel(160, 90, image::Rgb([40, 40, 200]))
        .save(&original)
        .unwrap();
    crate::fingerprint::run_pass(
        &index,
        std::slice::from_ref(&root),
        &[],
        &[],
        &|| false,
        &|_| {},
    )
    .unwrap();
    crate::buckets::relink(&index, &[], &[], &root.join("backups")).unwrap();
    assert_eq!(
        crate::buckets::view(&index, bucket.id, std::slice::from_ref(&root), &[])
            .unwrap()
            .paths,
        vec![renamed.clone()]
    );
    assert_eq!(std::fs::read(&renamed).unwrap(), bytes);
    assert_eq!(tags.tags_for_path(&renamed), vec!["legacy"]);
    window.close();
}

#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn clipboard_decode_failure_is_reported_without_changing_the_source() {
    let root = isolated_fixture("clipboard-error");
    std::fs::create_dir_all(&root).unwrap();
    let broken = root.join("broken.png");
    std::fs::write(&broken, b"invalid image bytes").unwrap();
    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Clipboard", root.clone(), FolderMode::DrillDown)
        .unwrap();
    settings.set_active_library_last_folder(Some(root));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.present();
    pump_until(|| window.is_mapped() && window.app_state().borrow().library.image_count() == 1);
    let viewer = window.imp_viewer().unwrap();
    viewer.load_image(broken.clone());
    let strip = window.imp().filmstrip.borrow().clone().unwrap();
    assert!(strip.open_viewer_menu(&viewer, 10.0, 10.0));
    gtk4::prelude::WidgetExt::activate_action(&strip, "filmstrip.copy-to-clipboard", None).unwrap();
    for popover in find_widgets::<gtk4::Popover>(window.upcast_ref()) {
        popover.popdown();
    }
    pump_until(|| {
        find_widgets::<gtk4::Label>(window.upcast_ref())
            .iter()
            .any(|label| label.text().contains("Could not copy image"))
    });
    assert_eq!(std::fs::read(&broken).unwrap(), b"invalid image bytes");
    let good = broken.with_file_name("good.png");
    image::RgbImage::from_pixel(4, 2, image::Rgb([21, 43, 65]))
        .save(&good)
        .unwrap();
    let original = std::fs::read(&good).unwrap();
    pump_until(|| {
        window
            .app_state()
            .borrow()
            .library
            .index_of_path(&good)
            .is_some()
    });
    let index = window
        .app_state()
        .borrow()
        .library
        .index_of_path(&good)
        .unwrap();
    strip.navigate_to(index);
    pump_until(|| strip.selected_single_path().as_ref() == Some(&good));
    viewer.grab_focus();
    assert!(window_shortcut(&window, "<Control>c"));
    // The GTK loop delivers the worker's texture; the clipboard is readable
    // locally, without opening another application or changing any source.
    pump_until(|| {
        strip
            .clipboard()
            .formats()
            .contains_type(gdk4::Texture::static_type())
    });
    let read = Rc::new(RefCell::new(None));
    let received = read.clone();
    let clipboard = strip.clipboard();
    glib::MainContext::default().spawn_local(async move {
        *received.borrow_mut() = Some(clipboard.read_texture_future().await);
    });
    pump_until(|| read.borrow().is_some());
    let texture = read.borrow_mut().take().unwrap().unwrap().unwrap();
    assert_eq!((texture.width(), texture.height()), (4, 2));
    assert_eq!(std::fs::read(good).unwrap(), original);
    window.close();
}

#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn bucket_upgrade_is_deferred_until_after_window_construction_and_preserves_data() {
    check_bucket_upgrade(false);
}

#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn failed_bucket_upgrade_preserves_data_and_keeps_bucket_controls_disabled() {
    check_bucket_upgrade(true);
}

fn check_bucket_upgrade(fail_backup: bool) {
    let root = isolated_fixture("bucket-upgrade");
    std::fs::create_dir_all(&root).unwrap();
    let photo = root.join("a.png");
    image::RgbImage::from_pixel(32, 18, image::Rgb([20, 40, 60]))
        .save(&photo)
        .unwrap();
    let bytes = std::fs::read(&photo).unwrap();
    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    let library = settings
        .add_library("Upgrade", root.clone(), FolderMode::DrillDown)
        .unwrap();
    settings.set_active_library_last_folder(Some(root));
    let (index, _) = LibraryIndex::open().unwrap();
    let tags = crate::tags::TagDatabase::open().unwrap();
    let bucket = index
        .create_collection(&library, None, "Keep", &[], None, None)
        .unwrap();
    tags.add_tag(&photo, &bucket.primary_tag);
    let rows = tags.stored_rows().unwrap();
    assert!(!index.is_membership_migrated().unwrap());
    let backups = PathBuf::from(std::env::var("XDG_DATA_HOME").unwrap()).join("sharpr/backups");
    if fail_backup {
        std::fs::create_dir_all(backups.parent().unwrap()).unwrap();
        std::fs::write(&backups, b"block backup creation").unwrap();
    }
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    // Construction must return before migration/backup work starts. A worker
    // is launched after the window has had an opportunity to be presented.
    assert!(window.app_state().borrow().bucket_migration_pending);
    if !fail_backup {
        assert!(
            !backups.exists(),
            "window construction must not perform the bucket upgrade"
        );
    }
    window.present();
    pump_until(|| {
        !window.app_state().borrow().bucket_migration_pending
            && window.app_state().borrow().library.image_count() == 1
    });
    assert!(window.is_mapped());
    assert_eq!(index.is_membership_migrated().unwrap(), !fail_backup);
    assert_eq!(
        index.bucket_members(&[bucket.id]).unwrap().len(),
        usize::from(!fail_backup)
    );
    assert_eq!(
        window
            .imp()
            .sidebar
            .borrow()
            .as_ref()
            .unwrap()
            .imp()
            .bucket_box
            .is_sensitive(),
        !fail_backup
    );
    assert_eq!(
        window.app_state().borrow().bucket_migration_error.is_some(),
        fail_backup
    );
    assert_eq!(tags.stored_rows().unwrap(), rows);
    assert_eq!(std::fs::read(photo).unwrap(), bytes);
    if fail_backup {
        pump_until(|| {
            find_widgets::<gtk4::Label>(window.upcast_ref())
                .iter()
                .any(|label| label.text().contains("Buckets could not be upgraded"))
        });
        assert_eq!(std::fs::read(backups).unwrap(), b"block backup creation");
        assert_eq!(index.list_collections().unwrap().len(), 1);
        window.close();
        return;
    }
    let backup_paths: Vec<_> = std::fs::read_dir(backups)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    let backup_for = |prefix: &str| {
        backup_paths
            .iter()
            .find(|path| {
                path.file_name()
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .starts_with(prefix)
            })
            .unwrap_or_else(|| panic!("missing backup for {prefix}"))
    };
    let bucket_backup = backup_for("before-bucket-membership-");
    assert!(bucket_backup.join("library-index.sqlite").is_file());
    assert!(bucket_backup.join("tags.sqlite3").is_file());
    assert!(backup_for("before-workbench-v3-")
        .join("library-index.sqlite")
        .is_file());
    window.close();
}

#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn late_bucket_write_preserves_newer_search_and_navigation() {
    let root = isolated_fixture("late-bucket-write");
    std::fs::create_dir_all(&root).unwrap();
    let a = root.join("a.png");
    let b = root.join("b.png");
    for (path, color) in [(&a, [60, 90, 120]), (&b, [120, 90, 60])] {
        image::RgbImage::from_pixel(32, 18, image::Rgb(color))
            .save(path)
            .unwrap();
    }
    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    let library = settings
        .add_library("Late write", root.clone(), FolderMode::DrillDown)
        .unwrap();
    settings.set_active_library_last_folder(Some(root.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.present();
    pump_until(|| window.is_mapped() && window.app_state().borrow().library.image_count() == 2);
    let index = window.app_state().borrow().library_index.clone().unwrap();
    let bucket = index
        .create_collection(&library, None, "Keep", &[], None, None)
        .unwrap();
    crate::buckets::add_to_bucket(&index, bucket.id, &[a.clone(), b.clone()]).unwrap();
    window.app_state().borrow_mut().scope = ViewScope::Collection(bucket.id);
    load_virtual_async(&window.app_state(), &[a.clone(), b.clone()]);
    window.change_collection_tags(bucket.id, vec![a.clone()], true);
    // Finish the worker but hold its GTK completion while the user starts a
    // newer query. These pictures must differ, since bucket removal uses identity.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while index.bucket_members(&[bucket.id]).unwrap().len() != 1 {
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let entry = window.imp().inline_search_entry.borrow().clone().unwrap();
    entry.set_text("a");
    window.run_scoped_search("a".into());
    settle(400);
    assert_eq!(
        entry.text().as_str(),
        "a",
        "a late bucket completion must not erase newer input"
    );
    pump_until(|| window.app_state().borrow().library.image_count() == 0);
    entry.set_text("");
    window.run_scoped_search(String::new());
    pump_until(|| window.app_state().borrow().library.image_count() == 1);
    assert_eq!(
        window
            .app_state()
            .borrow()
            .library
            .entry_at(0)
            .unwrap()
            .path(),
        b
    );

    window.change_collection_tags(bucket.id, vec![a.clone()], false);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while index.bucket_members(&[bucket.id]).unwrap().len() != 2 {
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    window.imp().open_folder_cb.borrow().as_ref().unwrap()(root.clone());
    settle(400);
    assert_eq!(window.app_state().borrow().scope, ViewScope::Folder(root));
    assert_eq!(window.app_state().borrow().library.image_count(), 2);
    window.close();
}

#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn fullscreen_shortcuts_share_presentation_and_preserve_mode_controls() {
    let root = isolated_fixture("fullscreen-entry-points");
    std::fs::create_dir_all(&root).unwrap();
    let paths: Vec<_> = ["a.png", "b.png"].map(|name| root.join(name)).into();
    for path in &paths {
        image::RgbImage::from_pixel(64, 36, image::Rgb([60, 90, 120]))
            .save(path)
            .unwrap();
    }
    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Fullscreen", root.clone(), FolderMode::DrillDown)
        .unwrap();
    settings.set_active_library_last_folder(Some(root));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.present();
    let viewer = window.imp().viewer.borrow().clone().unwrap();
    pump_until(|| window.is_mapped() && viewer.imp().picture.paintable().is_some());
    let outer = window
        .imp()
        .presentation_outer_split
        .borrow()
        .clone()
        .unwrap();
    let inner = window
        .imp()
        .presentation_inner_split
        .borrow()
        .clone()
        .unwrap();
    let header = window.imp().presentation_header.borrow().clone().unwrap();
    let panels = (outer.shows_sidebar(), inner.shows_sidebar());
    assert!(window_shortcut(&window, "F11"));
    pump_until(|| window.is_fullscreen());
    assert!(
        window.imp().presentation_mode.get(),
        "F11 must enter the same mode as double-click"
    );
    assert!(!outer.shows_sidebar() && !inner.shows_sidebar());
    assert!(!header.is_visible());
    viewer.show_info();
    pump_until(|| viewer.imp().metadata_chip.is_info_open());
    assert!(window_shortcut(&window, "Escape"));
    assert!(
        window.imp().presentation_mode.get(),
        "Info closes before fullscreen"
    );
    assert!(!viewer.imp().metadata_chip.is_info_open());
    assert!(window_shortcut(&window, "Escape"));
    pump_until(|| !window.is_fullscreen());
    pump_until(|| (outer.shows_sidebar(), inner.shows_sidebar()) == panels);
    // The double-click action and F11 must also toggle each other's state.
    gtk4::prelude::WidgetExt::activate_action(&viewer, "win.toggle-presentation", None).unwrap();
    pump_until(|| window.is_fullscreen());
    assert!(window_shortcut(&window, "F11"));
    pump_until(|| !window.is_fullscreen());
    for crop in [false, true] {
        if crop {
            window
                .present_copy_dialog(crate::ui::filmstrip::CopyKind::Crop, vec![paths[0].clone()]);
            pump_until(|| window.crop_session().is_some());
        } else {
            window.enter_compare_mode(paths.clone());
            pump_until(|| window.imp().compare_page.borrow().is_some());
        }
        assert!(window_shortcut(&window, "F11"));
        pump_until(|| window.is_fullscreen());
        assert!(
            header.is_visible(),
            "mode controls remain available in fullscreen"
        );
        assert!(window_shortcut(&window, "F11"));
        pump_until(|| !window.is_fullscreen());
        assert!(header.is_visible());
        if crop {
            window.crop_session().unwrap().close();
            pump_until(|| window.crop_session().is_none());
        } else {
            let page = window.imp().compare_page.borrow().clone().unwrap();
            page.close();
            pump_until(|| window.app_state().borrow().scope != ViewScope::Compare);
        }
    }
    window.close();
}

#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn application_stylesheet_parses_without_errors() {
    isolated_fixture("stylesheet-parser");
    gtk4::init().unwrap();
    let errors = Rc::new(RefCell::new(Vec::new()));
    let captured = errors.clone();
    let provider = gtk4::CssProvider::new();
    provider.connect_parsing_error(move |_, _, error| {
        captured.borrow_mut().push(error.to_string());
    });
    provider.load_from_string(include_str!("../../../data/style.css"));
    assert!(
        errors.borrow().is_empty(),
        "CSS errors: {:?}",
        errors.borrow()
    );
}

/// Work Order item 9: the files a file action makes appear in the open
/// folder straight away, in the folder's sort order, without a reload: the
/// selection stays on the same image and the thumbnail generation stays put.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn file_actions_add_their_results_to_the_open_folder() {
    let root = isolated_fixture("file-action-rows");
    let other = root.join("other");
    std::fs::create_dir_all(&other).unwrap();
    // Old modification times, so files made now sort ahead of them (newest
    // first), and so each copy lands before the selected image.
    let set_age = |path: &Path, secs: u64| {
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs))
            .unwrap();
    };
    let make = |path: &Path, width: u32, secs: u64| {
        image::RgbImage::from_pixel(width, 90, image::Rgb([90, 120, 200]))
            .save(path)
            .unwrap();
        set_age(path, secs);
    };
    let (a, b, c) = (root.join("a.png"), root.join("b.png"), root.join("c.png"));
    make(&a, 160, 1_000_000);
    make(&b, 168, 2_000_000);
    make(&c, 176, 3_000_000);
    let outside = other.join("m.png");
    make(&outside, 184, 4_000_000);
    let originals: Vec<Vec<u8>> = [&a, &b, &c, &outside]
        .iter()
        .map(|p| std::fs::read(p).unwrap())
        .collect();

    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("File action rows", root.clone(), FolderMode::DrillDown)
        .unwrap();
    settings.set_active_library_last_folder(Some(root.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.present();
    pump_until(|| window.is_mapped() && window.app_state().borrow().library.image_count() == 3);
    let state = window.app_state();
    let strip = window.imp().filmstrip.borrow().clone().unwrap();

    // The rows as the folder would list them: newest first, then by name.
    let on_disk = || -> Vec<PathBuf> {
        let mut files: Vec<(i64, String, PathBuf)> = std::fs::read_dir(&root)
            .unwrap()
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.is_file())
            .map(|path| {
                let info = crate::library_index::basic_info_from_path(&root, path.clone());
                (
                    -info.modified_secs.unwrap_or(0),
                    info.filename.to_lowercase(),
                    path,
                )
            })
            .collect();
        files.sort();
        files.into_iter().map(|(_, _, path)| path).collect()
    };
    let shown = || -> Vec<PathBuf> {
        let st = state.borrow();
        (0..st.library.image_count())
            .map(|i| st.library.entry_at(i).unwrap().path())
            .collect()
    };
    let generation = || {
        window
            .imp()
            .thumbnail_worker
            .borrow()
            .as_ref()
            .unwrap()
            .current_generation()
    };
    let selected_path = || state.borrow().library.selected_entry().map(|e| e.path());

    // Look at b, which every copy below sorts ahead of.
    let b_index = state.borrow().library.index_of_path(&b).unwrap();
    strip.navigate_to(b_index);
    pump_until(|| selected_path().as_deref() == Some(b.as_path()));
    let generation_before = generation();

    // Duplicate three times: three new rows, one per press.
    for expected in 4..=6 {
        strip.emit_duplicate_requested(b.clone());
        pump_until(|| on_disk().len() == expected);
        settle(300);
        assert_eq!(
            state.borrow().library.image_count() as usize,
            expected,
            "each duplicate adds a row without reopening the folder"
        );
        assert_eq!(shown(), on_disk(), "rows stay in the folder's sort order");
        assert_eq!(selected_path().as_deref(), Some(b.as_path()));
        let index = state.borrow().library.selected_index.unwrap();
        assert_eq!(
            state.borrow().library.index_of_path(&b),
            Some(index),
            "the selected index follows the image as rows go in above it"
        );
    }
    assert_eq!(generation(), generation_before, "no thumbnail restart");

    // Copy to Folder into the open folder.
    window.copy_to_folder(vec![a.clone()], root.clone());
    pump_until(|| on_disk().len() == 7);
    settle(300);
    assert_eq!(shown(), on_disk());
    assert_eq!(
        selected_path().as_deref(),
        Some(b.as_path()),
        "after the copy"
    );

    // A move from another folder into the open one.
    window.move_to_folder(vec![outside.clone()], root.clone());
    pump_until(|| !outside.exists());
    settle(300);
    let moved = root.join("m.png");
    assert!(moved.exists());
    assert_eq!(shown(), on_disk());
    assert!(shown().contains(&moved));
    assert_eq!(
        selected_path().as_deref(),
        Some(b.as_path()),
        "after the move"
    );

    // Renaming the image in view keeps it in view under its new name.
    let renamed = root.join("renamed.png");
    window.rename_file(b.clone(), "renamed.png".to_string());
    pump_until(|| renamed.exists());
    settle(300);
    assert_eq!(shown(), on_disk());
    assert!(!shown().contains(&b), "the old name is gone");
    assert_eq!(selected_path().as_deref(), Some(renamed.as_path()));
    assert_eq!(generation(), generation_before, "no thumbnail restart");

    // The new rows get thumbnails from the running scheduler.
    pump_until(|| {
        let st = state.borrow();
        (0..st.library.image_count()).all(|i| st.library.entry_at(i).unwrap().thumbnail().is_some())
    });

    // A copy into an empty open folder: the first row, selected and shown.
    let open = window.imp().open_folder_cb.borrow().clone().unwrap();
    open(other.clone());
    pump_until(|| {
        let st = state.borrow();
        st.scope == ViewScope::Folder(other.clone()) && !st.library.is_loading_folder()
    });
    settle(300);
    assert_eq!(state.borrow().library.image_count(), 0);
    window.copy_to_folder(vec![a.clone()], other.clone());
    pump_until(|| state.borrow().library.image_count() == 1);
    let first = state.borrow().library.entry_at(0).unwrap().path();
    assert_eq!(first.parent(), Some(other.as_path()));
    pump_until(|| window.imp_viewer().unwrap().current_path().as_deref() == Some(first.as_path()));
    assert_eq!(selected_path().as_deref(), Some(first.as_path()));

    assert_eq!(std::fs::read(&a).unwrap(), originals[0]);
    assert_eq!(std::fs::read(&c).unwrap(), originals[2]);
    assert_eq!(std::fs::read(&renamed).unwrap(), originals[1]);
    assert_eq!(std::fs::read(&moved).unwrap(), originals[3]);
    window.close();
}

/// Work Order item 9: with a search narrowing the view, a new file does not
/// jump into the results, but it is in the folder when the search is cleared.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn file_action_results_wait_for_a_cleared_search() {
    let root = isolated_fixture("file-action-search");
    std::fs::create_dir_all(&root).unwrap();
    for name in ["mountain.png", "sea.png"] {
        image::RgbImage::from_pixel(160, 90, image::Rgb([90, 120, 200]))
            .save(root.join(name))
            .unwrap();
    }
    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("File action search", root.clone(), FolderMode::TopLevel)
        .unwrap();
    settings.set_active_library_last_folder(Some(root.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1024, 600);
    window.present();
    pump_until(|| window.is_mapped() && window.app_state().borrow().library.image_count() == 2);
    let state = window.app_state();
    let count = || state.borrow().library.image_count();

    let entry = window.imp().inline_search_entry.borrow().clone().unwrap();
    window.show_inline_search();
    entry.set_text("sea");
    pump_until(|| count() == 1);
    let shown = state.borrow().library.entry_at(0).unwrap().path();

    window.copy_to_folder(vec![root.join("mountain.png")], root.clone());
    pump_until(|| std::fs::read_dir(&root).unwrap().count() == 3);
    settle(300);
    assert_eq!(count(), 1, "the narrowed view keeps showing its results");
    assert_eq!(
        state.borrow().library.entry_at(0).unwrap().path(),
        shown,
        "and does not move"
    );

    entry.set_text("");
    pump_until(|| count() == 3);
    assert_eq!(
        state.borrow().scope,
        ViewScope::Folder(root.clone()),
        "back in the folder, with the copy listed"
    );
    window.close();
}

/// Work Order item 10: a broad root such as Home lists its image folders,
/// skips hidden ones such as `.cache`, and opens the first folder once the
/// scan is done.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn a_broad_root_lists_image_folders_without_hidden_ones() {
    let root = isolated_fixture("broad-root");
    let picture = |path: &str| {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        image::RgbImage::from_pixel(160, 90, image::Rgb([90, 120, 200]))
            .save(&path)
            .unwrap();
    };
    picture("Pictures/a.png");
    picture("Pictures/Trips/b.png");
    picture(".cache/thumbs/c.png");
    std::fs::create_dir_all(root.join("Documents")).unwrap();
    std::fs::write(root.join("Documents/readme.txt"), b"").unwrap();

    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Broad root", root.clone(), FolderMode::DrillDown)
        .unwrap();
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.present();
    // The first folder opens when the scan has finished.
    pump_until(|| window.is_mapped() && window.app_state().borrow().library.image_count() == 1);
    assert_eq!(
        window.app_state().borrow().scope,
        ViewScope::Folder(root.join("Pictures"))
    );
    let sidebar = window.imp().sidebar.borrow().clone().unwrap();
    let rows = || {
        find_widgets::<crate::ui::sidebar::FolderRow>(sidebar.upcast_ref())
            .iter()
            .map(|row| row.path())
            .collect::<Vec<_>>()
    };
    assert_eq!(rows(), vec![root.clone(), root.join("Pictures")]);

    let pictures = find_widgets::<crate::ui::sidebar::FolderRow>(sidebar.upcast_ref())
        .into_iter()
        .find(|row| row.path() == root.join("Pictures"))
        .unwrap();
    pictures.disclosure_button().unwrap().emit_clicked();
    pump_until(|| rows().contains(&root.join("Pictures/Trips")));
    assert_eq!(
        rows(),
        vec![
            root.clone(),
            root.join("Pictures"),
            root.join("Pictures/Trips")
        ],
        "no .cache and no Documents"
    );
    window.close();
}

/// Work Order item 25 (D41): a second root is listed below the first with its
/// own folder colour, joins the library-wide scope, rejects an overlap, and is
/// only forgotten when removed.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn a_second_root_is_listed_below_the_first_and_removing_it_only_forgets_it() {
    let base = isolated_fixture("second-root");
    let (pictures, downloads) = (base.join("Pictures"), base.join("Downloads"));
    let picture = |path: &Path| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        image::RgbImage::from_pixel(160, 90, image::Rgb([90, 120, 200]))
            .save(path)
            .unwrap();
    };
    picture(&pictures.join("a.png"));
    picture(&pictures.join("Art/b.png"));
    picture(&downloads.join("c.png"));

    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Pictures", pictures.clone(), FolderMode::DrillDown)
        .unwrap();
    let library_id = settings.active_library_id.clone();
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.present();
    let sidebar = window.imp().sidebar.borrow().clone().unwrap();
    let rows = || {
        find_widgets::<crate::ui::sidebar::FolderRow>(sidebar.upcast_ref())
            .iter()
            .map(|row| row.path())
            .collect::<Vec<_>>()
    };
    pump_until(|| {
        window.is_mapped()
            && !window.app_state().borrow().bucket_migration_pending
            && rows() == vec![pictures.clone(), pictures.join("Art")]
    });

    // An overlapping root is refused and names the root in the way.
    let error = window.add_library_root(pictures.join("Art")).unwrap_err();
    assert!(
        error.contains("overlaps") && error.contains("Pictures"),
        "{error}"
    );

    window.add_library_root(downloads.clone()).unwrap();
    pump_until(|| rows() == vec![pictures.clone(), pictures.join("Art"), downloads.clone()]);
    let icon_class = |path: &Path| {
        let row = find_widgets::<crate::ui::sidebar::FolderRow>(sidebar.upcast_ref())
            .into_iter()
            .find(|row| row.path() == path)
            .unwrap();
        find_widgets::<gtk4::Image>(row.upcast_ref())
            .iter()
            .flat_map(|image| image.css_classes())
            .map(|class| class.to_string())
            .find(|class| class.starts_with("sharpr-icon-color"))
    };
    let blue = crate::ui::look::color_class(crate::palette::ROOTS[0], false);
    let orange = crate::ui::look::color_class(crate::palette::ROOTS[1], false);
    assert_eq!(icon_class(&pictures.join("Art")), Some(blue));
    assert_eq!(icon_class(&downloads), Some(orange));
    {
        let state = window.app_state();
        let state = state.borrow();
        assert_eq!(state.settings.active_library_id, library_id, "same library");
        assert_eq!(
            state.settings.library_roots(),
            vec![pictures.clone(), downloads.clone()]
        );
    }
    // Reloaded settings keep both roots.
    assert_eq!(
        AppSettings::load().library_roots(),
        vec![pictures.clone(), downloads.clone()]
    );

    // The second root's folder opens like any other.
    sidebar.select_folder(&downloads);
    if let Some(open) = window.imp().open_folder_cb.borrow().as_ref() {
        open(downloads.clone());
    }
    pump_until(|| {
        let state = window.app_state();
        let state = state.borrow();
        state.scope == ViewScope::Folder(downloads.clone()) && state.library.image_count() == 1
    });

    // Preferences lists each root; its switch turns it off and on as
    // "Disable Folder" does, and Remove forgets it (user, October 19).
    gtk4::prelude::ActionGroupExt::activate_action(&window, "show-preferences", None);
    pump_until(|| window.has_modal_sheet());
    let dialog: gtk4::Widget = active_sheet(&window).unwrap().upcast();
    let root_row = |title: &str| {
        find_sharpr_rows(&dialog)
            .into_iter()
            .find(|row| row_title_text(row).as_deref() == Some(title))
    };
    pump_until(|| root_row("Pictures").is_some() && root_row("Downloads").is_some());
    assert!(
        find_widgets::<gtk4::Button>(root_row("Downloads").unwrap().upcast_ref())
            .iter()
            .any(|b| b.label().as_deref() == Some("Remove")),
        "a root is removable while another remains"
    );
    let disabled = || {
        window
            .app_state()
            .borrow()
            .disabled_folders
            .contains(&downloads)
    };
    let switch = || {
        find_widgets::<gtk4::Switch>(root_row("Downloads").unwrap().upcast_ref())
            .pop()
            .unwrap()
    };
    assert!(switch().is_active());
    let focused_switch = switch();
    assert!(focused_switch.grab_focus());
    let focused_widget: gtk4::Widget = focused_switch.clone().upcast();
    assert!(focused_switch.is_focus());
    assert_eq!(
        window.root().and_then(|root| root.focus()),
        Some(focused_widget.clone())
    );
    focused_switch.set_active(false);
    pump_until(disabled);
    // A preference refresh must retain the switch the keyboard user is on.
    // Let the one-second refresh run before checking widget identity and focus.
    let refreshed = std::time::Instant::now();
    pump_until(|| refreshed.elapsed() > std::time::Duration::from_secs(2));
    assert_eq!(
        switch(),
        focused_switch,
        "refresh replaced the focused root switch"
    );
    // Off-screen windows may lack global input focus; assert the actual
    // focused widget within the toplevel, before and after the refresh.
    assert!(focused_switch.is_focus());
    assert_eq!(
        window.root().and_then(|root| root.focus()),
        Some(focused_widget.clone()),
        "the root switch lost keyboard focus"
    );
    switch().set_active(true);
    pump_until(|| !disabled());

    // A change from the sidebar also updates the same focused control.
    sidebar.change_folder_ignored(downloads.clone(), true);
    pump_until(|| !focused_switch.is_active());
    assert_eq!(switch(), focused_switch);
    assert!(focused_switch.is_focus());
    assert_eq!(
        window.root().and_then(|root| root.focus()),
        Some(focused_widget)
    );
    focused_switch.set_active(true);
    pump_until(|| !disabled());

    // Removing it only forgets it.
    find_widgets::<gtk4::Button>(root_row("Downloads").unwrap().upcast_ref())
        .into_iter()
        .find(|b| b.label().as_deref() == Some("Remove"))
        .unwrap()
        .emit_clicked();
    pump_until(|| rows() == vec![pictures.clone(), pictures.join("Art")]);
    pump_until(|| root_row("Downloads").is_none());
    assert!(
        !find_widgets::<gtk4::Button>(root_row("Pictures").unwrap().upcast_ref())
            .iter()
            .any(|b| b.label().as_deref() == Some("Remove")),
        "the last root has no Remove"
    );
    close_active_sheets(&window);
    assert!(downloads.join("c.png").is_file(), "files are untouched");
    assert_eq!(AppSettings::load().library_roots(), vec![pictures.clone()]);
    assert_eq!(
        window.app_state().borrow().settings.last_folder,
        Some(pictures.clone()),
        "the view leaves the forgotten root"
    );
    // The last root cannot be removed.
    assert!(window.remove_library_root(&pictures).is_err());
    window.close();
}

/// Root settings and destructive missing-member cleanup share a gate. The
/// GTK thread must defer scope changes rather than block or save them early.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn root_scope_changes_wait_for_cleanup_without_blocking_gtk() {
    let base = isolated_fixture("root-scope-gate");
    let pictures = base.join("Pictures");
    let downloads = base.join("Downloads");
    for root in [&pictures, &downloads] {
        std::fs::create_dir_all(root).unwrap();
        image::RgbImage::from_pixel(160, 90, image::Rgb([90, 120, 200]))
            .save(root.join("image.png"))
            .unwrap();
    }
    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Scope gate", pictures.clone(), FolderMode::DrillDown)
        .unwrap();
    settings.add_library_root(downloads.clone()).unwrap();
    settings.set_active_library_last_folder(Some(pictures.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.present();
    pump_until(|| {
        window.is_mapped()
            && !window.app_state().borrow().bucket_migration_pending
            && window.imp().fingerprints.borrow().is_some()
            && window.app_state().borrow().library.image_count() == 1
    });
    let service = window.imp().fingerprints.borrow().clone().unwrap();
    let gate = service.scope_gate();
    let sidebar = window.imp().sidebar.borrow().clone().unwrap();
    let roots = vec![pictures.clone(), downloads.clone()];
    let is_disabled = |settings: &AppSettings| {
        settings
            .active_library()
            .unwrap()
            .ignored_folders
            .contains(&downloads)
    };
    // A GTK timeout proves the main loop stays responsive through several
    // retries while cleanup owns the gate. Check settings on every iteration.
    let heartbeat = || {
        let fired = std::rc::Rc::new(std::cell::Cell::new(false));
        let fired_later = fired.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(100), move || {
            fired_later.set(true);
        });
        fired
    };
    {
        let cleanup = gate.lock().unwrap();
        sidebar.change_folder_ignored(downloads.clone(), true);
        let responsive = heartbeat();
        pump_until(|| {
            assert!(!is_disabled(&window.app_state().borrow().settings));
            assert!(!is_disabled(&AppSettings::load()));
            assert!(!window
                .app_state()
                .borrow()
                .disabled_folders
                .contains(&downloads));
            responsive.get()
        });
        drop(cleanup);
    }
    pump_until(|| {
        is_disabled(&window.app_state().borrow().settings)
            && is_disabled(&AppSettings::load())
            && window
                .app_state()
                .borrow()
                .disabled_folders
                .contains(&downloads)
    });
    {
        let cleanup = gate.lock().unwrap();
        assert!(
            !window.remove_library_root(&downloads).unwrap(),
            "root removal should be queued"
        );
        let responsive = heartbeat();
        pump_until(|| {
            assert_eq!(window.app_state().borrow().settings.library_roots(), roots);
            assert_eq!(AppSettings::load().library_roots(), roots);
            responsive.get()
        });
        drop(cleanup);
    }
    pump_until(|| {
        window.app_state().borrow().settings.library_roots() == [pictures.clone()]
            && AppSettings::load().library_roots() == [pictures.clone()]
    });
    assert!(downloads.join("image.png").is_file());
    window.close();
}

/// Work Order item 11: a folder or image made outside Sharpr while it runs is
/// listed, indexed and shown without a restart; hidden folders stay out.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn folders_and_images_made_outside_sharpr_are_noticed() {
    let root = isolated_fixture("outside-changes");
    let picture = |path: &Path| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        image::RgbImage::from_pixel(160, 90, image::Rgb([90, 120, 200]))
            .save(path)
            .unwrap();
    };
    picture(&root.join("a.png"));

    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Outside changes", root.clone(), FolderMode::DrillDown)
        .unwrap();
    settings.set_active_library_last_folder(Some(root.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.present();
    let sidebar = window.imp().sidebar.borrow().clone().unwrap();
    let rows = || {
        find_widgets::<crate::ui::sidebar::FolderRow>(sidebar.upcast_ref())
            .iter()
            .map(|row| row.path())
            .collect::<Vec<_>>()
    };
    let state = window.app_state();
    pump_until(|| {
        window.is_mapped()
            && state.borrow().library.image_count() == 1
            && rows() == vec![root.clone()]
            && window
                .imp()
                .root_watch
                .borrow()
                .monitors
                .contains_key(&root)
    });

    // A folder with a picture appears beside the open one.
    picture(&root.join("Fresh/b.png"));
    std::fs::create_dir_all(root.join(".secret")).unwrap();
    picture(&root.join(".secret/hidden.png"));
    pump_until(|| rows() == vec![root.clone(), root.join("Fresh")]);

    // And the index covers it.
    let index = state.borrow().library_index.clone().unwrap();
    let fresh = root.join("Fresh/b.png");
    pump_until(|| {
        index
            .cached_fingerprints()
            .unwrap()
            .contains_key(fresh.to_str().unwrap())
    });
    assert!(!index
        .cached_fingerprints()
        .unwrap()
        .keys()
        .any(|path| path.contains(".secret")));

    // A burst of pictures in the open folder is added to it, the one being
    // viewed stays selected, and the thumbnail generation is left alone.
    let generation = || {
        window
            .imp()
            .thumbnail_worker
            .borrow()
            .as_ref()
            .unwrap()
            .current_generation()
    };
    let selected_path = || state.borrow().library.selected_entry().map(|e| e.path());
    let (before, viewing) = (generation(), selected_path());
    assert!(viewing.is_some());
    for n in 0..30 {
        picture(&root.join(format!("burst-{n:02}.png")));
    }
    pump_until(|| state.borrow().library.image_count() == 31);
    assert_eq!(selected_path(), viewing, "the image in view stays selected");
    assert_eq!(
        generation(),
        before,
        "no reload, no new thumbnail generation"
    );
    assert_eq!(rows(), vec![root.clone(), root.join("Fresh")]);
    window.close();
}

/// Work Order item 11: Move and Copy to a folder the sidebar has never listed
/// (made in the chooser, with nothing watching it) list the folder and index
/// the copy.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn a_folder_made_in_the_move_chooser_is_listed_and_indexed() {
    let root = isolated_fixture("move-chooser-folder");
    std::fs::create_dir_all(&root).unwrap();
    let make = |name: &str, width: u32| {
        let path = root.join(name);
        image::RgbImage::from_pixel(width, 90, image::Rgb([90, 120, 200]))
            .save(&path)
            .unwrap();
        path
    };
    let (a, b) = (make("a.png", 160), make("b.png", 168));

    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Move chooser", root.clone(), FolderMode::DrillDown)
        .unwrap();
    settings.set_active_library_last_folder(Some(root.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.present();
    let sidebar = window.imp().sidebar.borrow().clone().unwrap();
    let rows = || {
        find_widgets::<crate::ui::sidebar::FolderRow>(sidebar.upcast_ref())
            .iter()
            .map(|row| row.path())
            .collect::<Vec<_>>()
    };
    let state = window.app_state();
    pump_until(|| {
        window.is_mapped()
            && state.borrow().library.image_count() == 2
            && rows() == vec![root.clone()]
            && window
                .imp()
                .root_watch
                .borrow()
                .monitors
                .contains_key(&root)
    });

    // Nothing is watching: only the file job's own report can reveal the folders.
    window.imp().root_watch.borrow_mut().monitors.clear();
    let (moved_to, copied_to) = (root.join("Moved"), root.join("Copied"));
    std::fs::create_dir_all(&moved_to).unwrap();
    std::fs::create_dir_all(&copied_to).unwrap();
    let original = std::fs::read(&b).unwrap();

    window.copy_to_folder(vec![b.clone()], copied_to.clone());
    pump_until(|| rows().contains(&copied_to));
    let index = state.borrow().library_index.clone().unwrap();
    let copy = copied_to.join("b.png");
    pump_until(|| {
        index
            .cached_fingerprints()
            .unwrap()
            .contains_key(copy.to_str().unwrap())
    });

    window.move_to_folder(vec![a.clone()], moved_to.clone());
    pump_until(|| rows().contains(&moved_to));
    let moved = moved_to.join("a.png");
    pump_until(|| {
        index
            .cached_fingerprints()
            .unwrap()
            .contains_key(moved.to_str().unwrap())
    });
    assert_eq!(
        std::fs::read(&b).unwrap(),
        original,
        "the source is only read"
    );
    window.close();
}

/// Work Order item 13: a bucket member moved outside Sharpr, while its bucket
/// is open, shows up at its new path without opening that folder or the
/// bucket again; a same-named picture elsewhere is not taken for it.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn a_member_moved_outside_sharpr_shows_in_the_open_bucket() {
    let root = isolated_fixture("member-moved-outside");
    let picture = |path: &Path, color: [u8; 3]| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        image::RgbImage::from_pixel(160, 90, image::Rgb(color))
            .save(path)
            .unwrap();
    };
    let (first, second, wander) = (
        root.join("A/first.png"),
        root.join("A/second.png"),
        root.join("A/wander.png"),
    );
    picture(&first, [200, 60, 60]);
    picture(&second, [60, 200, 60]);
    picture(&wander, [60, 60, 200]);
    // Same name as the member, other content, in another folder.
    let decoy = root.join("C/wander.png");
    picture(&decoy, [200, 200, 60]);
    // A folder the sidebar lists, so it is watched.
    picture(&root.join("B/resident.png"), [120, 120, 120]);

    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    let library = settings
        .add_library("Moved outside", root.clone(), FolderMode::DrillDown)
        .unwrap();
    settings.set_active_library_last_folder(Some(root.join("A")));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.present();
    let state = window.app_state();
    pump_until(|| {
        let watch = window.imp().root_watch.borrow();
        window.is_mapped()
            && state.borrow().library.image_count() == 3
            && [root.join("A"), root.join("B")]
                .iter()
                .all(|folder| watch.monitors.contains_key(folder))
    });
    let index = state.borrow().library_index.clone().unwrap();
    let bucket = index
        .create_collection(&library, None, "Keep", &[], None, None)
        .unwrap()
        .id;
    crate::buckets::add_to_bucket(
        &index,
        bucket,
        &[first.clone(), second.clone(), wander.clone()],
    )
    .unwrap();
    window
        .imp()
        .sidebar
        .borrow()
        .as_ref()
        .unwrap()
        .emit_collection_selected(bucket);
    let shown = || {
        let st = state.borrow();
        let mut paths: Vec<PathBuf> = (0..st.library.image_count())
            .filter_map(|i| st.library.entry_at(i))
            .map(|e| e.path())
            .collect();
        paths.sort();
        paths
    };
    pump_until(|| state.borrow().scope == ViewScope::Collection(bucket) && shown().len() == 3);
    let selected = || state.borrow().library.selected_entry().map(|e| e.path());
    let viewing = selected();
    assert!(viewing.is_some());
    // Settle the opening passes, so the move is not caught by one by chance.
    settle(1500);

    // Moved in a file manager, renamed on the way.
    let moved = root.join("B/far away.png");
    std::fs::rename(&wander, &moved).unwrap();
    let mut expected = vec![first.clone(), second.clone(), moved.clone()];
    expected.sort();
    pump_until(|| shown() == expected);
    assert_eq!(state.borrow().scope, ViewScope::Collection(bucket));
    assert_eq!(selected(), viewing, "the image in view stays selected");
    assert!(!shown().contains(&decoy));
    let rows = index.bucket_members(&[bucket]).unwrap();
    assert!(rows.iter().any(|row| row.last_path == moved));
    assert!(!rows
        .iter()
        .any(|row| row.last_path == wander || row.last_path == decoy));
    window.close();
}

/// Work Order item 26: Move to Folder from inside a bucket, with the keyboard
/// focus on the filmstrip as after a click, keeps the bucket open. Removing
/// the focused row used to make GTK move the focus on, as Tab does, into the
/// sidebar's folder list, which selected its first folder and opened it:
/// "No images in this folder" in place of the bucket. The moved image stays
/// in its bucket, at its new path.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn moving_an_image_out_of_an_open_bucket_keeps_the_bucket() {
    let root = isolated_fixture("move-out-of-bucket");
    let picture = |path: &Path, color: [u8; 3]| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        image::RgbImage::from_pixel(160, 90, image::Rgb(color))
            .save(path)
            .unwrap();
    };
    let a = root.join("A/a.png");
    let b = root.join("A/b.png");
    let c = root.join("A/c.png");
    let solo = root.join("D/solo.png");
    picture(&a, [200, 60, 60]);
    picture(&b, [60, 200, 60]);
    picture(&c, [60, 60, 200]);
    picture(&solo, [200, 200, 60]);
    let dest = root.join("B");
    picture(&dest.join("resident.png"), [120, 120, 120]);

    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    let library = settings
        .add_library("Move out of bucket", root.clone(), FolderMode::DrillDown)
        .unwrap();
    settings.set_active_library_last_folder(Some(root.join("A")));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.present();
    let state = window.app_state();
    let sidebar = window.imp().sidebar.borrow().clone().unwrap();
    let filmstrip = window.imp().filmstrip.borrow().clone().unwrap();
    pump_until(|| window.is_mapped() && state.borrow().library.image_count() == 3);
    // Both side panels shown, as on the desktop, so the folder list can take
    // the focus.
    for split in find_widgets::<crate::ui::split_view::SplitView>(window.upcast_ref()) {
        split.set_collapsed(false);
        split.set_show_sidebar(true);
    }
    pump_until(|| sidebar.is_mapped());
    let index = state.borrow().library_index.clone().unwrap();
    let bucket = |name: &str, members: &[PathBuf]| {
        let id = index
            .create_collection(&library, None, name, &[], None, None)
            .unwrap()
            .id;
        crate::buckets::add_to_bucket(&index, id, members).unwrap();
        id
    };
    let three = bucket("Three", &[a.clone(), b.clone(), c.clone()]);
    let one = bucket("One", std::slice::from_ref(&solo));
    window
        .imp()
        .refresh_sidebar_collections_cb
        .borrow()
        .as_ref()
        .unwrap()();

    let shown = || {
        let st = state.borrow();
        let mut paths: Vec<PathBuf> = (0..st.library.image_count())
            .filter_map(|i| st.library.entry_at(i))
            .map(|e| e.path())
            .collect();
        paths.sort();
        paths
    };
    let selected = || state.borrow().library.selected_entry().map(|e| e.path());
    let focus_in_filmstrip = || {
        gtk4::prelude::GtkWindowExt::focus(&window)
            .is_some_and(|focus| focus.is_ancestor(&filmstrip.imp().list_view))
    };
    let folder_selected = || {
        find_widgets::<crate::ui::sidebar::FolderRow>(sidebar.upcast_ref())
            .iter()
            .any(|row| row.is_selected())
    };
    // Opens the bucket as a click on its sidebar row does, then clicks the
    // image at `at` in the filmstrip, which takes the focus.
    let open = |id: i64, count: usize, at: u32| {
        let find_row = || {
            find_widgets::<crate::ui::sidebar::CollectionRow>(sidebar.upcast_ref())
                .into_iter()
                .find(|row| row.collection_id() == id)
        };
        pump_until(|| find_row().is_some_and(|row| row.is_mapped()));
        let row = find_row().unwrap();
        row.parent()
            .and_downcast::<gtk4::ListBox>()
            .unwrap()
            .select_row(Some(&row));
        pump_until(|| {
            state.borrow().scope == ViewScope::Collection(id)
                && window.imp().bucket_open_pending.get().is_none()
                && shown().len() == count
        });
        assert!(!folder_selected());
        filmstrip.navigate_to(at);
        settle(300);
        assert!(filmstrip.imp().list_view.grab_focus());
        pump_until(focus_in_filmstrip);
    };

    // The focus is never left on a row the filmstrip has removed: GTK would
    // pick a new focus as Tab does, which on the desktop selected and opened
    // the sidebar's first folder.
    let focus_not_orphaned =
        || gtk4::prelude::GtkWindowExt::focus(&window).is_none_or(|focus| focus.root().is_some());
    open(three, 3, 1);
    filmstrip.refresh();
    assert!(focus_not_orphaned(), "the focused image row was removed");
    pump_until(focus_in_filmstrip);
    assert_eq!(state.borrow().scope, ViewScope::Collection(three));
    assert!(!folder_selected());

    // A bucket of three: move the middle one out of its folder.
    open(three, 3, 1);
    assert_eq!(selected(), Some(b.clone()));
    window.move_to_folder(vec![b.clone()], dest.clone());
    pump_until(|| {
        assert!(focus_not_orphaned(), "the focused image row was removed");
        !shown().contains(&b)
    });
    let moved = dest.join("b.png");
    let mut expected = vec![a.clone(), moved.clone(), c.clone()];
    expected.sort();
    pump_until(|| shown() == expected);
    settle(1500);
    assert_eq!(state.borrow().scope, ViewScope::Collection(three));
    assert!(
        !folder_selected(),
        "no folder opened in place of the bucket"
    );
    assert_eq!(shown(), expected, "the moved image stays in its bucket");
    assert!(selected().is_some_and(|path| path == c || path == a));
    assert!(moved.exists() && !b.exists());

    // A bucket of one: the image moves, and the bucket still shows it.
    open(one, 1, 0);
    window.move_to_folder(vec![solo.clone()], dest.clone());
    pump_until(|| {
        assert!(focus_not_orphaned(), "the focused image row was removed");
        !shown().contains(&solo)
    });
    let moved_solo = dest.join("solo.png");
    pump_until(|| shown() == vec![moved_solo.clone()]);
    settle(1500);
    assert_eq!(state.borrow().scope, ViewScope::Collection(one));
    assert!(
        !folder_selected(),
        "no folder opened in place of the bucket"
    );
    assert_eq!(shown(), vec![moved_solo.clone()]);
    assert_eq!(selected(), Some(moved_solo));
    assert_eq!(
        filmstrip
            .imp()
            .content_stack
            .visible_child_name()
            .as_deref(),
        Some("list")
    );
    window.close();
}

/// Show Similar (Work Order item 28, D44): from the image menu's action, a
/// search ranks the images in the folder by how like the image they look,
/// closest first. Versions of the image in its own folder are left out of
/// Similar and listed by Exact; Close lists other takes of the scene; the
/// Whole library box widens it to versions and pictures elsewhere; removing
/// the chip returns to the folder. Vectors are written directly, under
/// placeholder model files when no model is installed, so the test needs
/// no model and runs no server.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn show_similar_lists_close_images_through_search() {
    let root = isolated_fixture("show-similar");
    let here = root.join("here");
    let elsewhere = root.join("elsewhere");
    std::fs::create_dir_all(&here).unwrap();
    std::fs::create_dir_all(&elsewhere).unwrap();
    // Each picture's vector is at an angle from the shot's: cos 12° ≈ 0.978
    // (another take), 20° ≈ 0.940, 32° ≈ 0.848, 60° = 0.5. Colours differ
    // widely, so only true copies pass the pixel check.
    let pictures = [
        (here.join("shot.png"), 0.0f32, [0u8, 90, 160]),
        (here.join("retake.png"), 12.0, [200, 30, 30]),
        (here.join("lava.png"), 32.0, [240, 200, 20]),
        (here.join("other.png"), 60.0, [20, 220, 60]),
        (elsewhere.join("near.png"), 20.0, [250, 250, 250]),
    ];
    for (path, _, colour) in &pictures {
        image::RgbImage::from_pixel(64, 48, image::Rgb(*colour))
            .save(path)
            .unwrap();
    }
    // Identical copies of the shot, in its folder and elsewhere.
    std::fs::copy(here.join("shot.png"), here.join("shot-copy.png")).unwrap();
    std::fs::copy(here.join("shot.png"), elsewhere.join("shot-backup.png")).unwrap();
    let all: Vec<PathBuf> = [&here, &elsewhere]
        .iter()
        .flat_map(|dir| std::fs::read_dir(dir).unwrap())
        .map(|e| e.unwrap().path())
        .collect();
    let originals: Vec<_> = all.iter().map(|p| std::fs::read(p).unwrap()).collect();
    let model_dir = crate::visual_search::files::model_dir();
    let placeholder = crate::visual_search::files::locate().is_err();
    if placeholder {
        std::fs::create_dir_all(model_dir.join("runtime")).unwrap();
        for file in [
            crate::visual_search::files::MODEL_FILE,
            crate::visual_search::files::PROJECTOR_FILE,
        ] {
            std::fs::write(model_dir.join(file), b"GGUF placeholder").unwrap();
        }
        // A server that never starts, so indexing records nothing.
        let server = model_dir.join("runtime").join("llama-server");
        std::fs::write(&server, "#!/bin/sh\nexit 1\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&server, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Similar", root.clone(), FolderMode::DrillDown)
        .unwrap();
    settings.set_active_library_last_folder(Some(here.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1024, 600);
    window.present();
    pump_until(|| window.app_state().borrow().library.image_count() == 5 && window.is_mapped());
    let index = window.app_state().borrow().library_index.clone().unwrap();
    pump_until(|| {
        let cached = index.cached_fingerprints().unwrap();
        all.iter()
            .all(|p| cached.contains_key(p.to_string_lossy().as_ref()))
    });
    let cached = index.cached_fingerprints().unwrap();
    let store =
        crate::visual_search::store::Store::open(&crate::visual_search::store::default_path())
            .unwrap();
    let key = store
        .model_key(&crate::visual_search::files::locate().unwrap())
        .unwrap();
    for (path, degrees, _) in &pictures {
        let mut vector = vec![0.0; crate::visual_search::DIMENSIONS];
        vector[0] = degrees.to_radians().cos();
        vector[1] = degrees.to_radians().sin();
        let (_, _, hash) = &cached[path.to_string_lossy().as_ref()];
        store.put_vector(&key, hash, &vector).unwrap();
    }
    let shown = || -> Vec<String> {
        let state = window.app_state();
        let state = state.borrow();
        (0..state.library.image_count())
            .filter_map(|i| state.library.entry_at(i))
            .map(|e| e.path().file_name().unwrap().to_string_lossy().into_owned())
            .collect()
    };
    let status = || {
        window
            .imp()
            .search_status
            .borrow()
            .as_ref()
            .unwrap()
            .label
            .text()
            .to_string()
    };
    gio::prelude::ActionGroupExt::activate_action(
        &window,
        "show-similar",
        Some(&here.join("shot.png").to_string_lossy().to_variant()),
    );
    // Similar, in the folder: the copy here is left out, nothing elsewhere.
    pump_until(|| shown() == ["shot.png", "retake.png", "lava.png", "other.png"]);
    assert!(
        status().contains("1 version in this folder left out"),
        "{}",
        status()
    );
    assert_eq!(
        window.app_state().borrow().library.selected_index,
        Some(0),
        "the image itself is selected first"
    );
    let chips = window.imp().search_chips.borrow().clone().unwrap();
    let switch = |label: &str| {
        find_widgets::<gtk4::ToggleButton>(chips.upcast_ref())
            .into_iter()
            .find(|b| b.label().as_deref() == Some(label))
            .unwrap()
    };
    assert!(switch("Similar").is_active());
    switch("Exact").set_active(true);
    pump_until(|| shown() == ["shot.png", "shot-copy.png"]);
    assert!(status().starts_with("1 version ·"), "{}", status());
    // Close holds at least the nearest few, so in a small folder it is all
    // of them; the copy here still shows only under Exact.
    switch("Close").set_active(true);
    pump_until(|| shown() == ["shot.png", "retake.png", "lava.png", "other.png"]);
    assert!(status().starts_with("3 close images"), "{}", status());
    // The Whole library box widens it: the backup elsewhere and the near
    // picture join; the copy in the image's own folder stays out.
    let whole = window.imp().search_whole_library.borrow().clone().unwrap();
    whole.set_active(true);
    pump_until(|| {
        shown()
            == [
                "shot.png",
                "shot-backup.png",
                "retake.png",
                "near.png",
                "lava.png",
                "other.png",
            ]
    });
    // Identical copies tie, so their order is the library's.
    switch("Exact").set_active(true);
    pump_until(|| {
        let mut versions = shown();
        versions[1..].sort();
        versions == ["shot.png", "shot-backup.png", "shot-copy.png"]
    });
    switch("Similar").set_active(true);
    pump_until(|| {
        shown()
            == [
                "shot.png",
                "shot-backup.png",
                "retake.png",
                "near.png",
                "lava.png",
                "other.png",
            ]
    });
    whole.set_active(false);
    pump_until(|| shown() == ["shot.png", "retake.png", "lava.png", "other.png"]);
    // Removing the chip returns to the folder.
    let remove = find_widgets::<gtk4::Button>(chips.upcast_ref())
        .into_iter()
        .find(|b| b.tooltip_text().as_deref() == Some("Stop showing similar images"))
        .unwrap();
    remove.emit_clicked();
    pump_until(|| shown().len() == 5 && window.imp().browse_options.borrow().similar.is_none());
    // Info's close count (item 29): over the whole library, the backup
    // elsewhere; the copy here is only under Exact, and nothing stands out
    // from the nearest pictures in so small a library.
    let shot = window
        .app_state()
        .borrow()
        .library
        .index_of_path(&here.join("shot.png"))
        .unwrap();
    window
        .imp()
        .filmstrip
        .borrow()
        .clone()
        .unwrap()
        .navigate_to(shot);
    let viewer = window.imp().viewer.borrow().clone().unwrap();
    pump_until(|| viewer.current_path() == Some(here.join("shot.png")));
    viewer.show_info();
    let close = viewer.imp().metadata_chip.imp().close_button.clone();
    pump_until(|| close.is_visible());
    assert_eq!(close.label().as_deref(), Some("1 close image"));
    // Clicking it opens Show Similar at Close, Whole library ticked. With
    // the button focused (from the keyboard), the search must survive Info
    // collapsing under it: GTK used to move the focus on into the sidebar's
    // folder list, which opened its folder in place of the results (user,
    // October 19). Both side panels shown, as on the desktop.
    for split in find_widgets::<crate::ui::split_view::SplitView>(window.upcast_ref()) {
        split.set_collapsed(false);
        split.set_show_sidebar(true);
    }
    let sidebar = window.imp().sidebar.borrow().clone().unwrap();
    pump_until(|| sidebar.is_mapped());
    assert!(close.grab_focus());
    close.emit_clicked();
    pump_until(|| {
        shown()
            == [
                "shot.png",
                "shot-backup.png",
                "retake.png",
                "near.png",
                "lava.png",
                "other.png",
            ]
    });
    viewer.hide_info();
    settle(500);
    assert!(
        window.imp().browse_options.borrow().similar.is_some(),
        "the search stays open"
    );
    assert_eq!(shown().len(), 6);
    assert!(switch("Close").is_active());
    assert!(whole.is_active());
    for (path, bytes) in all.iter().zip(originals) {
        assert_eq!(std::fs::read(path).unwrap(), bytes);
    }
    window.close();
    if placeholder {
        std::fs::remove_dir_all(&model_dir).unwrap();
    }
}

#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn crop_and_export_choices_cover_menus_guide_fullscreen_and_keyboard() {
    use crate::export::{CropRect, OutputFormat};
    let root = isolated_fixture("output-formats");
    std::fs::create_dir_all(&root).unwrap();
    let jpeg = root.join("a.jpg");
    let png = root.join("b.png");
    for p in [&jpeg, &png] {
        image::RgbImage::from_fn(320, 180, |x, y| image::Rgb([x as u8, y as u8, 80]))
            .save(p)
            .unwrap();
    }
    let originals: Vec<_> = [&jpeg, &png]
        .map(|p| std::fs::read(p).unwrap())
        .into_iter()
        .collect();
    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Outputs", root.clone(), FolderMode::TopLevel)
        .unwrap();
    settings.set_active_library_last_folder(Some(root.clone()));
    let mut export = settings.webp_export.clone();
    export.dir = Some(root.join("out"));
    export.format = OutputFormat::Png;
    settings.set_webp_export(export);
    settings.set_crop_output_format(OutputFormat::Png);
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1024, 600);
    window.present();
    pump_until(|| window.is_mapped() && window.imp().state.borrow().library.image_count() == 2);
    let viewer = window.imp().viewer.borrow().clone().unwrap();
    let strip = window.imp().filmstrip.borrow().clone().unwrap();
    let picker = || {
        find_widgets::<gtk4::DropDown>(window.upcast_ref())
            .into_iter()
            .find(|w| w.widget_name() == "output-format")
            .unwrap()
    };
    let outputs = || {
        std::fs::read_dir(root.join("out"))
            .map(|entries| {
                entries
                    .filter_map(Result::ok)
                    .map(|e| e.path())
                    .filter(|p| !p.file_name().unwrap().to_string_lossy().starts_with('.'))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default()
    };
    for (i, choice) in [0, 1, 2, 0].into_iter().enumerate() {
        // Viewer menu, filmstrip menu (a different viewed image), guide key,
        // and viewer menu with the guide visible in fullscreen.
        viewer.load_image(if i == 1 { png.clone() } else { jpeg.clone() });
        pump_until(|| viewer.imp().picture.paintable().is_some());
        settle(200);
        if i == 2 {
            assert!(window_shortcut(&window, "<Control>g"));
            assert!(window_shortcut(&window, "<Control><Shift>g"));
        } else if i == 1 {
            assert!(strip.open_context_menu_for_current());
            strip.activate_action("filmstrip.crop-copy", None).unwrap();
        } else {
            if i == 3 {
                window.fullscreen();
                pump_until(|| window.is_fullscreen());
            }
            assert!(strip.open_viewer_menu(&viewer, 50.0, 50.0));
            viewer.imp().image_menu.popdown();
            viewer.activate_action("filmstrip.crop-copy", None).unwrap();
        }
        pump_until(|| window.crop_session().is_some());
        let format = picker();
        if i == 0 {
            assert_eq!(format.selected(), 0, "JPEG crop defaults to PNG");
        }
        format.set_selected(choice);
        let crop = window.crop_session().unwrap();
        crop.set_rect(CropRect {
            x: 8,
            y: 6,
            width: 160,
            height: 90,
        });
        settle(150);
        screenshot(
            &window,
            &root.parent().unwrap().join(format!("crop-format-{i}.png")),
        );
        let before = outputs();
        if i % 2 == 0 {
            find_widgets::<gtk4::Button>(window.upcast_ref())
                .into_iter()
                .find(|b| button_text(b) == "Save Copy")
                .unwrap()
                .emit_clicked();
        } else {
            assert_eq!(
                window.handle_mode_key(gdk4::Key::Return, gdk4::ModifierType::empty()),
                glib::Propagation::Stop
            );
        }
        pump_until(|| outputs().len() == before.len() + 1);
        let path = outputs().into_iter().find(|p| !before.contains(p)).unwrap();
        let extension = match choice {
            1 => "webp",
            2 => "jpg",
            _ => "png",
        };
        assert_eq!(path.extension().unwrap(), extension);
        assert_eq!(image::image_dimensions(&path).unwrap(), (160, 90));
        if choice != 2 {
            assert_eq!(
                image::open(&path).unwrap().to_rgb8(),
                crate::export::decode_oriented(&jpeg)
                    .unwrap()
                    .crop_imm(8, 6, 160, 90)
                    .to_rgb8()
            );
        }
        assert!(window.crop_session().is_none());
    }
    window.unfullscreen();
    pump_until(|| !window.is_fullscreen());
    // Ctrl+E, the viewer menu and the filmstrip menu reach the same form.
    for choice in [0, 1, 2] {
        if choice == 0 {
            assert!(window_shortcut(&window, "<Control>e"));
        } else if choice == 1 {
            assert!(strip.open_viewer_menu(&viewer, 50.0, 50.0));
            viewer.imp().image_menu.popdown();
            viewer.activate_action("filmstrip.export", None).unwrap();
        } else {
            assert!(strip.open_context_menu_for_current());
            strip.activate_action("filmstrip.export", None).unwrap();
        }
        pump_until(|| window.has_modal_sheet());
        let dialog = active_sheet(&window).unwrap();
        pump_until(|| dialog.is_mapped());
        settle(150);
        let format = find_widgets::<gtk4::DropDown>(dialog.upcast_ref())
            .into_iter()
            .find(|w| w.widget_name() == "output-format")
            .unwrap();
        if choice == 0 {
            assert_eq!(format.selected(), 0);
        }
        format.set_selected(choice);
        let before = outputs().len();
        let button = export_to_folder_only(dialog.upcast_ref());
        if choice == 1 {
            button.grab_focus();
            assert!(button.activate());
        } else {
            button.emit_clicked();
        }
        pump_until(|| outputs().len() == before + 1 && !window.has_modal_sheet());
    }
    let reopened = AppSettings::load();
    assert_eq!(reopened.webp_export.format, OutputFormat::Original);
    assert_eq!(reopened.crop_output_format(), OutputFormat::Png);
    for (p, original) in [&jpeg, &png].into_iter().zip(originals) {
        assert_eq!(std::fs::read(p).unwrap(), original);
    }
    window.close();
}

/// Replace with upgrade (D49), whole flow: a bucket of upgrades without
/// visual-search vectors gets the honest "not indexed" message; the review
/// shows each pair in Compare's replace mode; Replace (R) and Skip (S) are
/// chosen; after the one confirmation the upgrade takes the original's
/// place and buckets, the original is in the trash, and Undo puts back the
/// files and buckets.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn replace_with_upgrade_full_flow() {
    use crate::ui::compare_page::replace::ReviewItem;
    let root = isolated_fixture("replace-upgrade");
    let walls = root.join("Wallpapers");
    let upscale = root.join("upscale");
    std::fs::create_dir_all(&walls).unwrap();
    std::fs::create_dir_all(&upscale).unwrap();
    let original = walls.join("sunset.jpg");
    let other = walls.join("lake.png");
    image::RgbImage::from_fn(96, 54, |x, y| {
        image::Rgb([(x * 2) as u8, (y * 4) as u8, 90])
    })
    .save(&original)
    .unwrap();
    image::RgbImage::from_pixel(96, 54, image::Rgb([20, 60, 200]))
        .save(&other)
        .unwrap();
    let new = upscale.join("sunset_seedvr2_00001.png");
    let skipped = upscale.join("lake_x2.png");
    image::RgbImage::from_fn(192, 108, |x, y| image::Rgb([x as u8, (y * 2) as u8, 90]))
        .save(&new)
        .unwrap();
    image::RgbImage::from_pixel(192, 108, image::Rgb([20, 60, 200]))
        .save(&skipped)
        .unwrap();
    let original_bytes = std::fs::read(&original).unwrap();
    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Test", root.clone(), FolderMode::TopLevel)
        .unwrap();
    settings.set_active_library_last_folder(Some(walls.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1280, 800);
    window.present();
    pump_until(|| window.is_mapped() && !window.imp().state.borrow().bucket_migration_pending);
    let index = window.imp().state.borrow().library_index.clone().unwrap();
    crate::fingerprint::run_pass(
        &index,
        std::slice::from_ref(&root),
        &[],
        &[],
        &|| false,
        &|_| {},
    )
    .unwrap();
    let fingerprint = |p: &Path| {
        index
            .cached_fingerprints()
            .unwrap()
            .get(p.to_string_lossy().as_ref())
            .map(|r| r.2.clone())
    };
    let kept = index
        .create_collection("test", None, "Kept", &[], None, None)
        .unwrap()
        .id;
    index
        .add_bucket_members(kept, &[(original.clone(), fingerprint(&original))])
        .unwrap();
    let batch = index
        .create_collection("test", None, "Batch", &[], None, None)
        .unwrap()
        .id;
    index
        .add_bucket_members(
            batch,
            &[
                (new.clone(), fingerprint(&new)),
                (skipped.clone(), fingerprint(&skipped)),
            ],
        )
        .unwrap();
    let members_before = index.all_bucket_members().unwrap();

    // From the bucket: with no visual-search index the message says so.
    gio::prelude::ActionGroupExt::activate_action(
        &window,
        "replace-originals-in-bucket",
        Some(&batch.to_variant()),
    );
    pump_until(|| window.has_modal_sheet());
    let alert = active_sheet(&window).unwrap();
    let body_text: String = find_widgets::<gtk4::Label>(alert.upcast_ref())
        .into_iter()
        .map(|l| l.text().to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(
        body_text.contains("aren't indexed for visual search"),
        "{body_text}"
    );
    assert!(
        !sheet_button(alert.upcast_ref(), "Review Pairs").is_sensitive(),
        "nothing to review"
    );
    window.close_sheet();
    pump_until(|| !window.has_modal_sheet());

    // The review, as matching would hand it over.
    window.review_upgrades(vec![
        ReviewItem {
            new: new.clone(),
            candidates: vec![original.clone()],
            weak: false,
        },
        ReviewItem {
            new: skipped.clone(),
            candidates: vec![other.clone()],
            weak: true,
        },
    ]);
    pump_until(|| window.imp().state.borrow().scope == ViewScope::Compare);
    let page = window.imp().compare_page.borrow().clone().unwrap();
    assert!(page.reviewing());
    let bar_visible = || page.imp().replace_bar.root.is_visible();
    pump_until(|| bar_visible() && page.imp().replace_bar.replace.is_sensitive());
    assert!(
        !page.imp().keep_bar.is_visible(),
        "Keep gives way to Replace"
    );
    let settle = std::time::Instant::now();
    pump_until(|| settle.elapsed() > std::time::Duration::from_millis(600));
    screenshot(&window, &root.parent().unwrap().join("replace-review.png"));
    page.handle_key(gdk4::Key::r, gdk4::ModifierType::empty());
    // The second, weak pair is labelled so.
    pump_until(|| page.imp().captions[0].name.text().contains("weak match"));
    assert!(page.imp().replace_bar.note.text().contains("weak"));
    page.handle_key(gdk4::Key::s, gdk4::ModifierType::empty());

    // One confirmation for everything chosen.
    pump_until(|| window.has_modal_sheet());
    let confirm = active_sheet(&window).unwrap();
    assert!(find_widgets::<gtk4::Label>(confirm.upcast_ref())
        .iter()
        .any(|l| l.text().eq_ignore_ascii_case("Replace 1 Original?")));
    assert!(
        original.exists() && new.exists(),
        "nothing changes before confirming"
    );
    sheet_button(confirm.upcast_ref(), "Replace").emit_clicked();
    let placed = walls.join("sunset.png");
    pump_until(|| placed.exists() && !original.exists());
    assert!(!new.exists());
    assert!(
        skipped.exists() && other.exists(),
        "the skipped pair is untouched"
    );
    pump_until(|| !window.imp().last_replaced.borrow().is_empty());
    let kept_paths: Vec<PathBuf> = index
        .all_bucket_members()
        .unwrap()
        .into_iter()
        .filter(|m| m.collection_id == kept)
        .map(|m| m.last_path)
        .collect();
    assert_eq!(
        kept_paths,
        vec![placed.clone()],
        "the bucket follows the upgrade"
    );

    // Undo puts back the files and the buckets.
    let replaced = window.imp().last_replaced.borrow().clone();
    window.undo_replacements(replaced);
    pump_until(|| original.exists() && new.exists() && !placed.exists());
    assert_eq!(std::fs::read(&original).unwrap(), original_bytes);
    // The bucket rows follow the files, in a later transaction.
    let sorted = |mut rows: Vec<crate::library_index::MemberRow>| {
        rows.sort_by(|a, b| a.last_path.cmp(&b.last_path));
        rows
    };
    let before = sorted(members_before);
    pump_until(|| sorted(index.all_bucket_members().unwrap()) == before);
    close_active_sheets(&window);
    pump_until(|| !window.has_modal_sheet());
    // A broken upgrade never enables Replace, even when the original decoded.
    let broken = new.with_file_name("broken.png");
    std::fs::write(&broken, b"invalid PNG").unwrap();
    window.review_upgrades(vec![ReviewItem {
        new: broken,
        candidates: vec![original.clone()],
        weak: false,
    }]);
    assert!(page.reviewing());
    assert!(!page.imp().replace_bar.replace.is_sensitive());
    pump_until(|| page.imp().captions[1].error.is_visible());
    assert!(!page.imp().replace_bar.replace.is_sensitive());
    page.handle_key(gdk4::Key::r, gdk4::ModifierType::empty());
    assert!(page.reviewing());
    page.handle_key(gdk4::Key::s, gdk4::ModifierType::empty());

    // A replacement uses the stamp from the loaded preview, including if
    // the file was edited before clicking Replace in the review.
    window.review_upgrades(vec![ReviewItem {
        new: new.clone(),
        candidates: vec![original.clone()],
        weak: false,
    }]);
    assert!(!page.imp().replace_bar.replace.is_sensitive());
    pump_until(|| page.imp().replace_bar.replace.is_sensitive());
    assert!(page.imp().captions[0]
        .name
        .text()
        .starts_with("ORIGINAL · "));
    assert!(page.imp().captions[1].name.text().starts_with("UPGRADE · "));
    std::fs::write(&new, b"modified externally after preview").unwrap();
    page.handle_key(gdk4::Key::r, gdk4::ModifierType::empty());
    pump_until(|| window.has_modal_sheet());
    let confirm2 = active_sheet(&window).unwrap();
    sheet_button(confirm2.upcast_ref(), "Replace").emit_clicked();
    assert!(!window.imp().file_jobs_pending.borrow().is_empty());
    pump_until(|| window.imp().file_jobs_pending.borrow().is_empty());
    assert_eq!(std::fs::read(&original).unwrap(), original_bytes);
    assert_eq!(
        std::fs::read(&new).unwrap(),
        b"modified externally after preview"
    );
    assert!(!placed.exists());
    window.close();
}

/// Replace review mode keeps keyboard control when the candidate thumbnail
/// strip has focus (Escape finishes the review and clears review state, `[`
/// never dismisses), and replacing while viewing a bucket refreshes the open
/// bucket's filmstrip both on Replace and on Undo.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn replace_review_focus_keys_and_bucket_view_refresh() {
    use crate::ui::compare_page::replace::ReviewItem;
    let root = isolated_fixture("replace-review-bucket");
    let walls = root.join("Wallpapers");
    let upscale = root.join("upscale");
    std::fs::create_dir_all(&walls).unwrap();
    std::fs::create_dir_all(&upscale).unwrap();
    let original = walls.join("sunset.jpg");
    let alt = walls.join("sunset-alt.jpg");
    let new = upscale.join("sunset_up.png");
    for (path, color) in [
        (&original, [180, 90, 40]),
        (&alt, [160, 80, 60]),
        (&new, [200, 100, 50]),
    ] {
        image::RgbImage::from_pixel(96, 54, image::Rgb(color))
            .save(path)
            .unwrap();
    }
    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Test", root.clone(), FolderMode::TopLevel)
        .unwrap();
    settings.set_active_library_last_folder(Some(walls.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1280, 800);
    window.present();
    pump_until(|| window.is_mapped() && !window.imp().state.borrow().bucket_migration_pending);
    let index = window.imp().state.borrow().library_index.clone().unwrap();
    crate::fingerprint::run_pass(
        &index,
        std::slice::from_ref(&root),
        &[],
        &[],
        &|| false,
        &|_| {},
    )
    .unwrap();
    let fp = |p: &Path| {
        index
            .cached_fingerprints()
            .unwrap()
            .get(p.to_string_lossy().as_ref())
            .map(|r| r.2.clone())
    };
    let kept = index
        .create_collection("test", None, "Kept", &[], None, None)
        .unwrap()
        .id;
    index
        .add_bucket_members(kept, &[(original.clone(), fp(&original))])
        .unwrap();

    // Open Replace review with two candidates so the candidate strip is shown.
    window.review_upgrades(vec![ReviewItem {
        new: new.clone(),
        candidates: vec![original.clone(), alt.clone()],
        weak: false,
    }]);
    pump_until(|| window.imp().state.borrow().scope == ViewScope::Compare);
    let page = window.imp().compare_page.borrow().clone().unwrap();
    pump_until(|| page.imp().candidates.list.is_visible());
    page.imp().candidates.list.grab_focus();
    pump_until(|| page.imp().candidates.has_keyboard_focus());
    // `[` must not dismiss a candidate in Replace mode.
    let before_survivors = page.survivors();
    page.handle_key(gdk4::Key::bracketleft, gdk4::ModifierType::empty());
    assert_eq!(page.survivors(), before_survivors);
    // Escape while candidate strip is focused must finish the review cleanly.
    page.handle_key(gdk4::Key::Escape, gdk4::ModifierType::empty());
    pump_until(|| window.imp().state.borrow().scope != ViewScope::Compare);
    assert!(!page.reviewing(), "review state cleared on Escape");
    assert!(!page.imp().replace_bar.root.is_visible());
    // Reopening normal Compare must show the Keep bar, not Replace mode.
    window.enter_compare_mode(vec![original.clone(), alt.clone()]);
    pump_until(|| window.imp().state.borrow().scope == ViewScope::Compare);
    assert!(!page.reviewing());
    assert!(page.imp().keep_bar.is_visible());
    assert!(!page.imp().replace_bar.root.is_visible());
    page.close();
    pump_until(|| window.imp().state.borrow().scope != ViewScope::Compare);

    // Open the Kept bucket and run a replacement while viewing it.
    window.app_state().borrow_mut().scope = ViewScope::Collection(kept);
    window.refresh_current_bucket(kept);
    let shown = || -> Vec<PathBuf> {
        let st = window.app_state();
        let st = st.borrow();
        (0..st.library.image_count())
            .filter_map(|i| st.library.entry_at(i))
            .map(|e| e.path())
            .collect()
    };
    pump_until(|| {
        window.imp().state.borrow().scope == ViewScope::Collection(kept)
            && shown() == vec![original.clone()]
    });
    let stamp = |p: &Path| crate::fingerprint::file_stamp(&std::fs::metadata(p).unwrap());
    window.run_replacements(vec![crate::upgrade::Pair {
        new: new.clone(),
        original: original.clone(),
        also_trash: Vec::new(),
        new_stamp: stamp(&new),
        original_stamp: stamp(&original),
    }]);
    let placed = walls.join("sunset.png");
    pump_until(|| shown() == vec![placed.clone()]);
    let replaced = window.imp().last_replaced.borrow().clone();
    window.undo_replacements(replaced);
    pump_until(|| shown() == vec![original.clone()]);
    window.close();
}

/// Real detail (D48): typing `upscaled` makes a "Looks upscaled" chip that
/// keeps only images measured as upscaled; the Real Detail sort puts the
/// lowest detail first and unmeasured images last; Info says the detail in
/// words, and says plainly when an image isn't measured yet.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn real_detail_filter_sort_and_info() {
    use crate::detail::{Status, Stored};
    let root = isolated_fixture("real-detail");
    std::fs::create_dir_all(&root).unwrap();
    for (name, colour) in [
        ("a-native.png", [40, 120, 200]),
        ("b-fake.png", [200, 80, 40]),
        ("c-unmeasured.png", [60, 160, 60]),
    ] {
        image::RgbImage::from_pixel(96, 54, image::Rgb(colour))
            .save(root.join(name))
            .unwrap();
    }
    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Test", root.clone(), FolderMode::TopLevel)
        .unwrap();
    settings.set_active_library_last_folder(Some(root.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    // The background pass would measure these tiny fixtures as too small;
    // holding it (as visible thumbnails do) keeps the test's measurements.
    window
        .imp()
        .detail_index
        .borrow()
        .as_ref()
        .unwrap()
        .set_busy(|| true);
    window.set_default_size(1280, 800);
    window.present();
    pump_until(|| window.is_mapped() && window.app_state().borrow().library.image_count() == 3);
    let index = window.imp().state.borrow().library_index.clone().unwrap();
    crate::fingerprint::run_pass(
        &index,
        std::slice::from_ref(&root),
        &[],
        &[],
        &|| false,
        &|_| {},
    )
    .unwrap();
    let fingerprint = |name: &str| {
        index
            .cached_fingerprints()
            .unwrap()
            .get(root.join(name).to_string_lossy().as_ref())
            .unwrap()
            .2
            .clone()
    };
    // Measurements as the background pass stores them.
    index
        .store_detail(
            &fingerprint("a-native.png"),
            &Stored {
                status: Status::Full,
                size: (3840, 2160),
                detail: Some((3840, 2160)),
            },
        )
        .unwrap();
    index
        .store_detail(
            &fingerprint("b-fake.png"),
            &Stored {
                status: Status::Below,
                size: (3840, 2160),
                detail: Some((1920, 1080)),
            },
        )
        .unwrap();
    let shown = || -> Vec<String> {
        let state = window.app_state();
        let st = state.borrow();
        (0..st.library.image_count())
            .filter_map(|i| st.library.entry_at(i))
            .map(|e| e.filename())
            .collect()
    };

    // The filter word becomes a chip, and only the measured fake stays.
    window.show_inline_search();
    let entry = window.imp().inline_search_entry.borrow().clone().unwrap();
    entry.set_text("upscaled ");
    pump_until(|| {
        window
            .imp()
            .browse_options
            .borrow()
            .chips
            .chips
            .contains(&crate::model::search_query::Chip::Upscaled)
            && shown() == ["b-fake.png"]
    });
    assert_eq!(entry.text(), "", "the word became a chip");
    let settle = std::time::Instant::now();
    pump_until(|| settle.elapsed() > std::time::Duration::from_millis(500));
    screenshot(
        &window,
        &root.parent().unwrap().join("real-detail-chip.png"),
    );
    window.imp().browse_options.borrow_mut().chips.chips.clear();
    window.run_browse_query(String::new(), true);
    pump_until(|| shown().len() == 3);

    // Lowest detail first, the unmeasured image last.
    let filmstrip = window.imp().filmstrip.borrow().clone().unwrap();
    gtk4::prelude::WidgetExt::activate_action(
        &filmstrip,
        "filmstrip-sort.sort-field",
        Some(&"detail".to_variant()),
    )
    .unwrap();
    pump_until(|| shown() == ["b-fake.png", "a-native.png", "c-unmeasured.png"]);

    // Info says it in words; an unmeasured image says so.
    let viewer = window.imp().viewer.borrow().clone().unwrap();
    let info_line = || {
        viewer
            .imp()
            .metadata_chip
            .imp()
            .info_detail
            .text()
            .to_string()
    };
    filmstrip.navigate_to(0);
    pump_until(|| viewer.imp().current_path.borrow().as_ref() == Some(&root.join("b-fake.png")));
    pump_until(|| viewer.imp().picture.paintable().is_some());
    viewer.show_info();
    pump_until(|| info_line() == "Real detail ≈ 1920×1080 · looks upscaled");
    let settle = std::time::Instant::now();
    pump_until(|| settle.elapsed() > std::time::Duration::from_millis(400));
    screenshot(
        &window,
        &root.parent().unwrap().join("real-detail-info.png"),
    );
    filmstrip.navigate_to(2);
    pump_until(|| {
        viewer.imp().current_path.borrow().as_ref() == Some(&root.join("c-unmeasured.png"))
    });
    pump_until(|| viewer.imp().picture.paintable().is_some());
    viewer.show_info();
    pump_until(|| info_line() == "Real detail: not measured yet");
    window.close();
}

/// Real detail (D48) never stalls the filmstrip: the same rapid scrolling,
/// navigation and folder switching run first with the detail pass held, then
/// while it decodes and measures 4K images (giving way to visible thumbnails
/// through the real probe). The longest single main-loop iteration in each
/// phase is compared and printed, as the off-screen stand-in for the desktop
/// rapid-scroll check.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn filmstrip_stays_responsive_while_measuring_detail() {
    let fixtures = isolated_fixture("detail-responsive");
    let root = fixtures.join("library");
    let small = root.join("small");
    let big = root.join("big");
    std::fs::create_dir_all(&small).unwrap();
    std::fs::create_dir_all(&big).unwrap();
    for i in 0..1500 {
        image::RgbImage::from_pixel(32, 18, image::Rgb([i as u8, 100, 150]))
            .save(small.join(format!("image-{i:04}.bmp")))
            .unwrap();
    }
    for i in 0..12u32 {
        image::RgbImage::from_fn(3840, 2160, |x, y| {
            let v = ((x.wrapping_mul(2654435761) ^ y.wrapping_mul(40503 + i)) >> 13) as u8;
            image::Rgb([v, (v / 2).wrapping_add((x / 15) as u8), 128])
        })
        .save(big.join(format!("big-{i:02}.jpg")))
        .unwrap();
    }
    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Responsive test", root.clone(), FolderMode::TopLevel)
        .unwrap();
    settings.set_active_library_last_folder(Some(small.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    let detail = window.imp().detail_index.borrow().clone().unwrap();
    detail.set_busy(|| true);
    window.present();
    pump_until(|| window.imp().state.borrow().library.image_count() == 1500 && window.is_mapped());
    let index = window.imp().state.borrow().library_index.clone().unwrap();
    crate::fingerprint::run_pass(
        &index,
        std::slice::from_ref(&root),
        &[],
        &[],
        &|| false,
        &|_| {},
    )
    .unwrap();
    detail.request(crate::detail_index::Job {
        roots: vec![root.clone()],
        disabled: Vec::new(),
    });
    let filmstrip = window.imp().filmstrip.borrow().clone().unwrap();
    let scroll = filmstrip.imp().scroll.vadjustment();
    pump_until(|| scroll.page_size() > 0.0 && scroll.upper() > scroll.page_size());
    let open = window.imp().open_folder_cb.borrow().clone().unwrap();
    // One round of rapid browsing; returns the longest main-loop iteration.
    let browse = || -> std::time::Duration {
        let context = glib::MainContext::default();
        let mut longest = std::time::Duration::ZERO;
        let mut step = || loop {
            let started = std::time::Instant::now();
            if !context.iteration(false) {
                break;
            }
            longest = longest.max(started.elapsed());
        };
        for fraction in [0.0, 0.8, 0.2, 1.0, 0.4, 0.0, 0.6, 0.1] {
            scroll.set_value((scroll.upper() - scroll.page_size()) * fraction);
            step();
            std::thread::sleep(std::time::Duration::from_millis(40));
            step();
        }
        for i in (0..1500).step_by(53).rev() {
            filmstrip.navigate_to(i);
            step();
        }
        open(big.clone());
        open(small.clone());
        let until = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while std::time::Instant::now() < until {
            step();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        pump_until(|| {
            let st = window.imp().state.borrow();
            st.library.current_folder == Some(small.clone()) && !st.library.is_loading_folder()
        });
        longest
    };
    let held = browse();
    assert_eq!(
        detail.progress().measured,
        0,
        "held while the baseline runs"
    );
    // Now measuring for real, giving way to visible thumbnails.
    let probe = window
        .imp()
        .thumbnail_worker
        .borrow()
        .as_ref()
        .unwrap()
        .visible_busy_probe();
    detail.set_busy(probe);
    pump_until(|| {
        detail.progress().running && detail.progress().measured < detail.progress().images
    });
    // Browse again and again until the pass has measured some 4K images
    // in between, so the comparison covers real decodes.
    let mut measuring = std::time::Duration::ZERO;
    let mut rounds = 0;
    while detail.progress().measured < 3 && rounds < 12 {
        measuring = measuring.max(browse());
        rounds += 1;
    }
    let progress = detail.progress();
    assert!(
        progress.measured >= 1,
        "the pass measured nothing while browsing"
    );
    eprintln!(
        "longest main-loop iteration: {held:?} with the detail pass held, {measuring:?} over {rounds} rounds while it measured ({} of {} measured)",
        progress.measured, progress.images
    );
    assert!(
        measuring <= held * 2 + std::time::Duration::from_millis(60),
        "measuring stalled browsing: {measuring:?} against {held:?}"
    );
    window.close();
}

#[test]
#[ignore = "requires isolated GSettings/data directories and an off-screen GTK session"]
fn table_mode_keyboard_round_trip_and_session_layout() {
    let root = isolated_fixture("table-mode");
    std::fs::create_dir_all(&root).unwrap();
    let paths: Vec<_> = (0..6)
        .map(|i| {
            let path = root.join(format!("{i}.png"));
            image::RgbImage::from_pixel(192, 108, image::Rgb([30 + 30 * i, 100, 160]))
                .save(&path)
                .unwrap();
            path
        })
        .collect();
    gtk4::init().unwrap();
    gtk4::Settings::default()
        .unwrap()
        .set_gtk_interface_color_scheme(gtk4::InterfaceColorScheme::Dark);
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Test", root.clone(), FolderMode::TopLevel)
        .unwrap();
    settings.set_active_library_last_folder(Some(root.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.TableTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1024, 600);
    window.present();
    pump_until(|| {
        let state = window.imp().state.borrow();
        window.is_mapped() && state.library.image_count() == 6 && !state.bucket_migration_pending
    });
    let stack = window.imp().content_stack.borrow().clone().unwrap();
    let outer = window
        .imp()
        .presentation_outer_split
        .borrow()
        .clone()
        .unwrap();
    let inner = window
        .imp()
        .presentation_inner_split
        .borrow()
        .clone()
        .unwrap();
    outer.set_show_sidebar(true);
    inner.set_show_sidebar(true);
    let show = || (outer.shows_sidebar(), inner.shows_sidebar());
    let initial_panels = show();
    let original_selection: HashSet<_> = paths[..4].iter().cloned().collect();
    {
        let mut state = window.imp().state.borrow_mut();
        state.scope = ViewScope::Folder(root.clone());
        let crate::ui::state::AppState {
            ref library,
            ref mut selection,
            ..
        } = *state;
        selection.set_explicit_paths(library, original_selection.iter().cloned());
    }
    let original_focus = gtk4::prelude::GtkWindowExt::focus(&window).unwrap();
    let enter = || {
        assert!(window_shortcut(&window, "<Alt>t"));
        assert!(window.table_active());
        assert_eq!(stack.visible_child_name().as_deref(), Some("table"));
        assert_eq!(show(), (false, false));
    };
    enter();
    let table = window.table().unwrap();
    let canvas = &table.page.canvas;
    pump_until(|| canvas.width() > 900 && canvas.camera().is_some_and(|c| c != Default::default()));
    assert_eq!(canvas.with_board(|b| b.len()), Some(4));
    let key = |key, modifiers| {
        assert_eq!(
            window.handle_mode_key(key, modifiers),
            glib::Propagation::Stop
        );
    };
    let none = gdk4::ModifierType::empty();
    let ctrl = gdk4::ModifierType::CONTROL_MASK;
    let shift = gdk4::ModifierType::SHIFT_MASK;
    key(gdk4::Key::g, none);
    assert_eq!(canvas.with_board(|b| b.piles().len()), Some(1));
    key(gdk4::Key::G, shift);
    assert_eq!(canvas.with_board(|b| b.piles().len()), Some(0));
    key(gdk4::Key::z, ctrl);
    assert_eq!(canvas.with_board(|b| b.piles().len()), Some(1));
    key(gdk4::Key::Z, ctrl | shift);
    assert_eq!(canvas.with_board(|b| b.piles().len()), Some(0));
    key(gdk4::Key::z, ctrl);
    key(gdk4::Key::m, none);
    let camera = crate::table::camera::Camera {
        pan: (38.0, 25.0),
        zoom: 1.4,
    };
    canvas.set_camera(camera);
    assert!(window.width() <= 1024 && window.height() <= 600);
    assert!(canvas.height() >= 520);
    pump_until(|| {
        canvas.with_board(|board| {
            board
                .live_cards()
                .all(|id| board.card(id).image == (192, 108))
        }) == Some(true)
    });
    settle(80);
    screenshot(&window, &root.join("table-1024.png"));

    assert!(window_shortcut(&window, "<Alt>t"));
    pump_until(|| gtk4::prelude::GtkWindowExt::focus(&window).as_ref() == Some(&original_focus));
    assert_eq!(show(), initial_panels);
    assert_eq!(
        {
            let st = window.imp().state.borrow();
            st.selection.selected_paths_set(&st.library)
        },
        original_selection
    );
    assert_eq!(
        window.imp().state.borrow().scope,
        ViewScope::Folder(root.clone())
    );
    assert!(!canvas.is_loaded());

    enter();
    assert_eq!(canvas.camera(), Some(camera));
    assert_eq!(canvas.with_board(|b| b.piles().len()), Some(1));
    canvas.select_paths(&paths[..4], Some(&paths[0]));
    key(gdk4::Key::C, ctrl | shift);
    let page = window.imp().compare_page.borrow().clone().unwrap();
    assert_eq!(stack.visible_child_name().as_deref(), Some("compare"));
    assert_eq!(show(), (false, false));
    key(gdk4::Key::bracketleft, none);
    key(gdk4::Key::bracketleft, none);
    let survivors = page.survivors();
    assert_eq!(survivors.len(), 2);
    key(gdk4::Key::Escape, none);
    assert_eq!(stack.visible_child_name().as_deref(), Some("table"));
    assert_eq!(show(), (false, false));
    assert_eq!(canvas.camera(), Some(camera));
    assert_eq!(canvas.selection(), survivors);

    key(gdk4::Key::Escape, none);
    assert_eq!(show(), initial_panels);
    assert_eq!(
        {
            let st = window.imp().state.borrow();
            st.selection.selected_paths_set(&st.library)
        },
        survivors.iter().cloned().collect()
    );
    enter();
    assert_eq!(
        canvas.with_board(|b| b.len()),
        Some(4),
        "Compare survivors reopen the same board"
    );
    key(gdk4::Key::Right, none);
    assert!(canvas.focused_path().is_some());
    key(gdk4::Key::space, none);
    assert!(canvas.peek_open());
    pump_until(|| canvas.peek_ready());
    key(gdk4::Key::_1, none);
    key(gdk4::Key::_4, none);
    key(gdk4::Key::_0, none);
    key(gdk4::Key::Escape, none);
    assert!(!canvas.peek_open());
    assert!(window.table_active());
    key(gdk4::Key::_0, none);
    assert!(window.child_focus(gtk4::DirectionType::TabForward));
    canvas.grab_focus();

    // A file job must preserve the card's identity and remain separate
    // from the layout history.
    let original = survivors[0].clone();
    let original_bytes = std::fs::read(&original).unwrap();
    let new = root.join("renamed-on-table.png");
    canvas.select_paths(std::slice::from_ref(&original), Some(&original));
    let placement = |path: &Path| {
        canvas
            .with_board(|board| {
                board.id_for(path).map(|id| {
                    let card = board.card(id);
                    (card.pile, card.rect, board.is_live(id))
                })
            })
            .flatten()
    };
    let (pile, rect, _) = placement(&original).unwrap();
    assert!(pile.is_some());
    key(gdk4::Key::F2, none);
    pump_until(|| window.has_modal_sheet());
    let dialog = active_sheet(&window).unwrap();
    let entry = find_widgets::<gtk4::Entry>(dialog.upcast_ref())
        .into_iter()
        .next()
        .unwrap();
    entry.set_text("renamed-on-table");
    assert_eq!(
        window.handle_mode_key(gdk4::Key::Delete, none),
        glib::Propagation::Proceed
    );
    let rename = find_widgets::<gtk4::Button>(dialog.upcast_ref())
        .into_iter()
        .find(|button| button.label().as_deref() == Some("Rename"))
        .unwrap();
    rename.emit_clicked();
    pump_until(|| placement(&new) == Some((pile, rect, true)));
    assert_eq!(std::fs::read(&new).unwrap(), original_bytes);
    assert!(!original.exists());

    canvas.grab_focus();
    key(gdk4::Key::Delete, none);
    pump_until(|| placement(&new) == Some((pile, rect, false)) && !new.exists());
    window.restore_trashed(vec![new.clone()]);
    pump_until(|| placement(&new) == Some((pile, rect, true)) && new.is_file());
    assert_eq!(std::fs::read(new).unwrap(), original_bytes);
    key(gdk4::Key::Escape, none);
    assert_eq!(show(), initial_panels);
    window.close();
}

#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn workbench_send_browse_subfolder_compare_and_undo() {
    let root = isolated_fixture("workbench-flow");
    let origin = root.join("Wallpapers");
    let work = root.join("Work");
    std::fs::create_dir_all(&origin).unwrap();
    let original = origin.join("Iceland.png");
    image::RgbImage::from_pixel(160, 90, image::Rgb([200, 40, 40]))
        .save(&original)
        .unwrap();
    let bytes = std::fs::read(&original).unwrap();
    let nested = work.join("Handmade/tool/output.png");
    std::fs::create_dir_all(nested.parent().unwrap()).unwrap();
    image::RgbImage::from_pixel(160, 90, image::Rgb([40, 80, 200]))
        .save(&nested)
        .unwrap();
    let nested_bytes = std::fs::read(&nested).unwrap();
    gtk4::init().unwrap();
    crate::register_resources();
    gtk4::Settings::default()
        .unwrap()
        .set_gtk_interface_color_scheme(gtk4::InterfaceColorScheme::Dark);
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Work test", root.clone(), FolderMode::DrillDown)
        .unwrap();
    settings.set_active_library_last_folder(Some(origin.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1024, 600);
    window.present();
    pump_until(|| window.is_mapped() && window.app_state().borrow().library.image_count() == 1);

    let find_sheet = |name: &str| work_sheet(&window, name).filter(|card| card.is_mapped());
    // With the default outside this fixture, first use explains the choice.
    let viewer = window.imp().viewer.borrow().clone().unwrap();
    viewer.grab_focus();
    let opener = focus_of(&window);
    assert!(opener.is_some());
    assert!(window_shortcut(&window, "<Control><Shift>w"));
    pump_until(|| find_sheet("work-folder").is_some());
    // In the window (D58): the modal gate holds, Escape closes it and the
    // focus goes back to the viewer.
    assert!(window.has_modal_sheet());
    assert!(!window.browse_live());
    let host = window.sheet_host().unwrap();
    assert_eq!(
        host.handle_key(gdk4::Key::Escape, gdk4::ModifierType::empty()),
        glib::Propagation::Stop
    );
    assert!(!host.is_open());
    assert!(!window.has_modal_sheet());
    assert_eq!(
        focus_of(&window),
        opener,
        "the focus goes back to the opener"
    );
    settings.set_workbench_root(&work).unwrap();
    // Wait for the in-memory Work root to follow the settings change.
    pump_until(|| window.workbench_scope().root == work);
    assert!(window_shortcut(&window, "<Control><Shift>w"));
    // Nothing to choose: there is one Edit Bench.
    let captures = root.with_extension("captures");
    std::fs::create_dir(&captures).unwrap();
    // Edit makes the image a workspace of its own and opens it on its
    // Table (D66).
    let placed = work.join("Iceland/originals/Iceland.png");
    pump_until(|| placed.is_file() && !original.exists());
    assert_eq!(std::fs::read(&placed).unwrap(), bytes);
    pump_until(|| window.table_active());
    window.exit_table();
    pump_until(|| !window.table_active());

    let sidebar = window.imp().sidebar.borrow().clone().unwrap();
    let list = &sidebar.imp().workbench_list;
    pump_until(|| {
        find_widgets::<gtk4::Label>(list.upcast_ref())
            .iter()
            .any(|label| label.text() == "2")
    });
    // The Edit Bench lists one cover per workspace: Handmade and Iceland.
    let row = list.row_at_index(0).unwrap();
    list.emit_by_name::<()>("row-activated", &[&row]);
    pump_until(|| {
        let state = window.app_state();
        let state = state.borrow();
        matches!(state.scope, ViewScope::Workbench(_))
            && state.library.index_of_path(&nested).is_some()
            && state.library.index_of_path(&placed).is_some()
    });
    window
        .imp()
        .presentation_outer_split
        .borrow()
        .as_ref()
        .unwrap()
        .set_show_sidebar(true);
    settle(350);
    screenshot(&window, &captures.join("work-sidebar-1024.png"));
    window.set_default_size(1600, 900);
    pump_until(|| window.width() == 1600);
    settle(150);
    screenshot(&window, &captures.join("work-sidebar-1600.png"));

    let row_menu = |name: &str| {
        row.grab_focus();
        assert!(window_shortcut(&window, "<Shift>F10|Menu"));
        let popover = find_widgets::<gtk4::PopoverMenu>(row.upcast_ref())
            .into_iter()
            .find(|menu| menu.is_visible())
            .unwrap();
        let action = menu_rows(&popover.menu_model().unwrap())
            .into_iter()
            .find(|(label, _)| label == name)
            .unwrap()
            .1;
        popover.popdown();
        action
    };
    assert!(
        matches!(window.app_state().borrow().scope, ViewScope::Workbench(_)),
        "revealing or resizing the sidebar must preserve Workbench navigation"
    );
    row_menu("Compare Edit Bench (2)");
    row.activate_action(
        "win.workbench-compare",
        Some(&window.selected_workbench().unwrap().id.to_variant()),
    )
    .unwrap();
    pump_until(|| window.app_state().borrow().scope == ViewScope::Compare);
    window.exit_compare_mode(Vec::new());
    assert!(matches!(
        window.app_state().borrow().scope,
        ViewScope::Workbench(_)
    ));

    row_menu("Add Subfolder…");
    row.activate_action(
        "win.workbench-subfolder",
        Some(&window.selected_workbench().unwrap().id.to_variant()),
    )
    .unwrap();
    let sheet = find_sheet("work-subfolder").unwrap();
    let entry = find_widgets::<gtk4::Entry>(sheet.upcast_ref()).remove(0);
    assert!(focus_of(&window).is_some_and(|f| f.is_ancestor(&entry)));
    entry.set_text("upscaled");
    // Enter in the name presses Create, the sheet's default.
    find_widgets::<gtk4::Text>(entry.upcast_ref())
        .remove(0)
        .emit_by_name::<()>("activate", &[]);
    pump_until(|| work.join("upscaled").is_dir());
    assert!(!host.is_open());
    let undo = || {
        find_widgets::<gtk4::Button>(window.upcast_ref())
            .into_iter()
            .find(|button| button_text(button) == "Undo" && button.is_mapped())
    };
    pump_until(|| undo().is_some());
    undo().unwrap().emit_clicked();
    pump_until(|| original.exists() && !placed.exists());
    assert_eq!(std::fs::read(&original).unwrap(), bytes);
    assert_eq!(std::fs::read(&nested).unwrap(), nested_bytes);
    assert!(work.join("upscaled").is_dir());

    // Duplicating an image already in a workspace leaves it where it is.
    window.duplicate_file(nested.clone());
    let duplicate = work.join("Handmade/duplicated/output.png");
    pump_until(|| {
        window
            .app_state()
            .borrow()
            .library
            .index_of_path(&duplicate)
            .is_some()
    });
    assert_eq!(std::fs::read(&nested).unwrap(), nested_bytes);
    assert_eq!(std::fs::read(&duplicate).unwrap(), nested_bytes);
    window.close();
}

#[test]
#[ignore = "requires isolated GSettings/data directories and an off-screen GTK session"]
fn send_home_readout_link_reopen_and_undo() {
    let root = isolated_fixture("send-home-flow");
    let origin = root.join("Wallpapers");
    let work = root.join("Work");
    std::fs::create_dir_all(&origin).unwrap();
    let orig = origin.join("Vestrahorn.png");
    image::RgbImage::from_pixel(160, 90, image::Rgb([180, 60, 40]))
        .save(&orig)
        .unwrap();
    let orig_bytes = std::fs::read(&orig).unwrap();
    gtk4::init().unwrap();
    crate::register_resources();
    gtk4::Settings::default()
        .unwrap()
        .set_gtk_interface_color_scheme(gtk4::InterfaceColorScheme::Dark);
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("SendHome", root.clone(), FolderMode::DrillDown)
        .unwrap();
    settings.set_workbench_root(&work).unwrap();
    settings.set_active_library_last_folder(Some(origin.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.SendHomeTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1024, 600);
    window.present();
    pump_until(|| {
        let state = window.imp().state.borrow();
        window.is_mapped() && state.library.image_count() == 1 && !state.bucket_migration_pending
    });

    // Send original to Work and dismiss its receipt so the Send Home receipt is shown next.
    let scope = window.workbench_scope();
    window.send_to_work(
        vec![orig.clone()],
        scope,
        crate::workbench::Destination::New("Vestrahorn".into()),
    );
    let in_orig = work.join("Vestrahorn/originals/Vestrahorn.png");
    pump_until(|| in_orig.is_file() && !orig.exists());
    let undo_btn = || {
        find_widgets::<gtk4::Button>(window.upcast_ref())
            .into_iter()
            .find(|b| button_text(b) == "Undo" && b.is_mapped())
    };
    pump_until(|| undo_btn().is_some());
    window.receipt_line().unwrap().dismiss_all();
    pump_until(|| undo_btn().is_none());

    // Seed an earlier winner so the same-name sheet also previews retirement.
    let earlier = work.join("Vestrahorn/earlier.png");
    std::fs::copy(&in_orig, &earlier).unwrap();
    let scope = window.workbench_scope();
    let index = window.app_state().borrow().library_index.clone().unwrap();
    let plan = crate::workbench::plan_send_home(&index, &scope, &earlier).unwrap();
    let earlier_home = origin.join("Vestrahorn-earlier.png");
    window.send_home(crate::workbench::SendHomeRequest {
        scope,
        workbench: plan.workbench,
        winner: earlier,
        destination_folder: origin.clone(),
        filename: "Vestrahorn-earlier.png".into(),
        retire_original: None,
        original_in_work: plan.original_in_work,
        original_path: plan.original_path,
        earlier_winner: None,
        keep_both: false,
        use_original_name: false,
        original_stamp: None,
    });
    pump_until(|| earlier_home.is_file() && undo_btn().is_some());
    window.receipt_line().unwrap().dismiss_all();
    pump_until(|| undo_btn().is_none());

    // Place an upscaled candidate in the Workbench.
    let winner = work.join("Vestrahorn/upscaled/cand.png");
    std::fs::create_dir_all(winner.parent().unwrap()).unwrap();
    image::RgbImage::from_pixel(320, 180, image::Rgb([40, 180, 90]))
        .save(&winner)
        .unwrap();
    let winner_bytes = std::fs::read(&winner).unwrap();
    // The original is back in its origin folder as well as the Work copy.
    std::fs::copy(&in_orig, &orig).unwrap();
    pump_until(|| matches!(window.work_path_kind(&winner), WorkPathKind::InWorkbench(_)));

    // Trigger Send Home sheet on the winner.
    window.request_send_home_paths(vec![winner.clone()]);
    let send_home = crate::ui::window::workbench_sidebar::SEND_HOME;
    pump_until(|| work_sheet(&window, send_home).is_some_and(|card| card.is_mapped()));
    let sheet = work_sheet(&window, send_home).unwrap();
    assert!(window.has_modal_sheet());
    let same_name = find_widgets::<gtk4::CheckButton>(sheet.upcast_ref())
        .into_iter()
        .find(|check| {
            check
                .label()
                .is_some_and(|name| name.starts_with("Use the original"))
        })
        .expect("same-name choice with a live original");
    let keep_both = find_widgets::<gtk4::CheckButton>(sheet.upcast_ref())
        .into_iter()
        .find(|check| check.label().as_deref() == Some("Keep both"))
        .unwrap();
    let note_says = |prefix| {
        find_widgets::<gtk4::Label>(sheet.upcast_ref())
            .iter()
            .any(|label| label.text().starts_with(prefix))
    };
    assert!(note_says("Moves earlier winner"));
    keep_both.set_active(true);
    assert!(note_says("Keeps earlier winner"));
    same_name.set_active(true);
    let filename = find_widgets::<gtk4::Entry>(sheet.upcast_ref()).remove(0);
    assert_eq!(filename.text(), "Vestrahorn.png");
    assert!(find_widgets::<gtk4::Label>(sheet.upcast_ref())
        .iter()
        .any(|label| label.tooltip_text().as_deref() == orig.to_str()));
    // Keep both previews live both ways.
    keep_both.set_active(false);
    assert!(note_says("Moves earlier winner"));
    keep_both.set_active(true);
    assert!(note_says("Keeps earlier winner"));
    let shots = root.with_extension("captures");
    std::fs::create_dir_all(&shots).unwrap();
    settle(150);
    screenshot(&window, &shots.join("send-home-sheet-1024.png"));
    // Enter presses Send Home, the sheet's default, and the sheet closes.
    let host = window.sheet_host().unwrap();
    assert_eq!(
        host.handle_key(gdk4::Key::Return, gdk4::ModifierType::empty()),
        glib::Propagation::Stop
    );
    assert!(!host.is_open());

    let sent_home_path = orig.clone();
    pump_until(|| sent_home_path.is_file() && !winner.exists() && undo_btn().is_some());
    assert_eq!(std::fs::read(&sent_home_path).unwrap(), winner_bytes);
    assert_eq!(std::fs::read(&in_orig).unwrap(), orig_bytes);

    assert_eq!(std::fs::read(&earlier_home).unwrap(), orig_bytes);
    let archived = work.join("Vestrahorn/originals/Vestrahorn (copy).png");
    assert_eq!(std::fs::read(&archived).unwrap(), orig_bytes);

    // Load the sent-home wallpaper in the viewer and verify the readout link.
    let viewer = window.imp().viewer.borrow().clone().unwrap();
    viewer.load_image(sent_home_path.clone());
    pump_until(|| viewer.linked_workbench_id().is_some());
    let linked_id = viewer.linked_workbench_id().unwrap();
    // The readout's link (D58, D66): `↗ <workspace> · N images`, its key only
    // while Info is open.
    let chip = viewer.imp().metadata_chip.clone();
    let link = chip.work_link_text().unwrap();
    assert!(link.starts_with("↗ Vestrahorn · "), "{link}");
    assert!(
        link.ends_with(" images") || link.ends_with(" 1 image"),
        "{link}"
    );
    assert!(!chip.work_link_key_shown());
    viewer.show_info();
    pump_until(|| chip.is_info_open());
    assert!(chip.work_link_key_shown());
    viewer.hide_info();
    assert!(!chip.work_link_key_shown());

    // One-key/action reopen jumps straight into the Workbench.
    window.open_workbench_by_id(linked_id);
    pump_until(|| window.imp().state.borrow().scope == ViewScope::Workbench(linked_id));

    // Click Undo on the Send Home receipt and confirm restoration.
    undo_btn().unwrap().emit_clicked();
    pump_until(|| winner.is_file() && !archived.exists());
    assert_eq!(std::fs::read(&orig).unwrap(), orig_bytes);
    assert_eq!(std::fs::read(&winner).unwrap(), winner_bytes);
    assert_eq!(std::fs::read(&in_orig).unwrap(), orig_bytes);
    window.close();
}

/// Work Order item 48: an open Workbench follows the disk (arrivals in a new
/// subfolder, edits in place, deletions), whole-library search labels Work
/// files with rejected ones last, `-work` leaves them out, and an edit moved
/// home by hand is offered, linked and undone.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn work_follows_the_disk_and_search_knows_it() {
    let root = isolated_fixture("live-work");
    let walls = root.join("Wallpapers");
    let work = root.join("Work");
    // A workspace (D66).
    let bench = work.join("tower");
    let picture = |path: &Path, shade: u8, size: (u32, u32)| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        image::RgbImage::from_pixel(size.0, size.1, image::Rgb([shade, 90, 200 - shade]))
            .save(path)
            .unwrap();
    };
    let original = walls.join("tower.png");
    picture(&original, 20, (160, 90));
    let rejected = bench.join("rejected/a-tower.png");
    picture(&rejected, 60, (160, 90));
    let candidate = bench.join("tower-try.png");
    picture(&candidate, 100, (160, 90));
    let original_bytes = std::fs::read(&original).unwrap();

    gtk4::init().unwrap();
    crate::register_resources();
    gtk4::Settings::default()
        .unwrap()
        .set_gtk_interface_color_scheme(gtk4::InterfaceColorScheme::Dark);
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("LiveWork", root.clone(), FolderMode::DrillDown)
        .unwrap();
    settings.set_workbench_root(&work).unwrap();
    settings.set_active_library_last_folder(Some(walls.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.LiveWorkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1280, 800);
    window.present();
    let state = window.app_state();
    pump_until(|| {
        let state = window.imp().state.borrow();
        window.is_mapped() && state.library.image_count() == 1 && !state.bucket_migration_pending
    });
    let index = state.borrow().library_index.clone().unwrap();
    let fingerprinted = |path: &Path| {
        index
            .cached_fingerprints()
            .unwrap()
            .contains_key(path.to_str().unwrap())
    };

    // The open workspace takes an image made in a subfolder made with it.
    // Work has no originals/ of its own, so tower is a workspace (D66).
    let scope = window.workbench_scope();
    let mut listed = crate::workbench::discover(&index, &scope).unwrap();
    assert_eq!(listed.len(), 1);
    let workbench = listed.remove(0).workbench;
    assert_eq!(workbench.folder.path, bench);
    window.open_workbench_by_id(workbench.id);
    let shown = || {
        let state = state.borrow();
        (0..state.library.image_count())
            .filter_map(|i| state.library.entry_at(i))
            .map(|entry| entry.path())
            .collect::<Vec<_>>()
    };
    pump_until(|| shown().len() == 2);
    settle(800);
    let arrived = bench.join("seedvr.v2/deep/arrived.png");
    picture(&arrived, 140, (160, 90));
    // A download still in progress is not an image yet.
    std::fs::write(bench.join("half.png.crdownload"), b"half").unwrap();
    pump_until(|| shown().contains(&arrived));
    assert_eq!(shown().len(), 3);

    // An edit in place replaces what was read from the old bytes.
    let dimensions = |path: &Path| {
        let state = state.borrow();
        let at = state.library.index_of_path(path)?;
        state.library.entry_at(at)?.dimensions()
    };
    pump_until(|| dimensions(&candidate) == Some((160, 90)));
    settle(800);
    // Table Mode covers the Workbench, which is still followed.
    assert!(window_shortcut(&window, "<Alt>t"));
    assert!(window.table_active());
    let during_table = bench.join("while-sorting.png");
    picture(&during_table, 120, (160, 90));
    pump_until(|| shown().contains(&during_table));
    picture(&candidate, 100, (320, 200));
    pump_until(|| dimensions(&candidate) == Some((320, 200)));
    assert!(window_shortcut(&window, "<Alt>t"));
    pump_until(|| !window.table_active());
    // The filmstrip's thumbnail is made again from the new bytes.
    let thumbnail_shape = |path: &Path| {
        let state = state.borrow();
        let at = state.library.index_of_path(path)?;
        let texture = state.library.entry_at(at)?.thumbnail()?;
        Some(texture.width() * 10 / texture.height())
    };
    pump_until(|| thumbnail_shape(&candidate) == Some(16));
    std::fs::remove_file(&during_table).unwrap();
    pump_until(|| !shown().contains(&during_table));

    // A deleted dot-named folder takes its rows with it.
    std::fs::remove_dir_all(bench.join("seedvr.v2")).unwrap();
    pump_until(|| shown().len() == 2);

    // An edit made in Work is fingerprinted there, then moved home by hand.
    let made = bench.join("tower-final.png");
    picture(&made, 180, (320, 180));
    window.request_fingerprints();
    pump_until(|| fingerprinted(&made) && fingerprinted(&original));
    let winner = walls.join("tower-final.png");
    std::fs::rename(&made, &winner).unwrap();
    let notice = || {
        find_widgets::<gtk4::Box>(window.upcast_ref())
            .into_iter()
            .find(|b| b.widget_name() == "outside-move-notice")
            .unwrap()
    };
    window.open_workbench_by_id(workbench.id);
    window.request_fingerprints();
    pump_until(|| fingerprinted(&winner));
    window.check_outside_moves();
    pump_until(|| notice().is_visible() && notice().is_mapped());

    // Whole-library search: Work files are labelled and rejected ones last.
    window.show_inline_search();
    let whole = window.imp().search_whole_library.borrow().clone().unwrap();
    whole.set_active(true);
    let entry = window.imp().inline_search_entry.borrow().clone().unwrap();
    entry.set_text("tower");
    pump_until(|| shown().len() == 4);
    assert_eq!(shown().last(), Some(&rejected), "{:?}", shown());
    let cues = || {
        let filmstrip = window.imp().filmstrip.borrow().clone().unwrap();
        find_widgets::<gtk4::Label>(filmstrip.upcast_ref())
            .into_iter()
            .filter(|label| label.widget_name() == "search-cue" && label.is_visible())
            .map(|label| label.text().to_string())
            .collect::<Vec<_>>()
    };
    pump_until(|| cues().iter().any(|cue| cue == "Workspace tower"));
    assert!(
        cues().iter().any(|cue| cue == "Near-duplicate here"),
        "{:?}",
        cues()
    );
    settle(800);
    if let Ok(dir) = std::env::var("SHARPR_SCREENSHOT_DIR") {
        screenshot(&window, &Path::new(&dir).join("work-search.png"));
    }

    // `-work` becomes a chip and leaves everything in Work out.
    entry.set_text("tower -work ");
    pump_until(|| shown().len() == 2);
    assert!(shown().iter().all(|path| path.starts_with(&walls)));
    window.close_browse_search();
    // Back in the workspace, the search's cues go: a file another program
    // saved there belongs to its one original, nothing to flag (D66).
    pump_until(|| cues().is_empty());

    // Move the original into the workspace the edit came from and link it;
    // Undo puts it back.
    window.open_workbench_by_id(workbench.id);
    window.check_outside_moves();
    pump_until(|| notice().is_visible() && notice().is_mapped());
    let button = |label: &str| {
        find_widgets::<gtk4::Button>(window.upcast_ref())
            .into_iter()
            .find(|b| button_text(b) == label && b.is_mapped())
    };
    pump_until(|| button("Move original to Edit Bench & link").is_some());
    button("Move original to Edit Bench & link")
        .unwrap()
        .emit_clicked();
    let moved = bench.join("originals/tower.png");
    pump_until(|| moved.is_file() && !original.exists() && button("Undo").is_some());
    assert_eq!(std::fs::read(&moved).unwrap(), original_bytes);
    assert!(winner.is_file());
    assert_eq!(
        index
            .workbench_link_for_path(&winner)
            .unwrap()
            .unwrap()
            .workbench
            .id,
        workbench.id
    );
    pump_until(|| !notice().is_visible() && shown().contains(&moved));
    button("Undo").unwrap().emit_clicked();
    pump_until(|| original.is_file() && !moved.exists());
    assert_eq!(std::fs::read(&original).unwrap(), original_bytes);
    assert!(winner.is_file());
    assert!(index.workbench_link_for_path(&winner).unwrap().is_none());
    window.close();
}

/// Item 50: a Workbench in Table Mode groups itself on first open from the
/// stored vectors (original first, `rejected/` folded), Auto-Group takes
/// only loose cards and undoes as one step, the user's moves, names and
/// folds survive leaving and reopening, a pile saves as a bucket, and a
/// pile goes through Compare to Send Home.
#[test]
#[ignore = "requires isolated GSettings/data directories and an off-screen GTK session"]
fn workbench_table_groups_persists_saves_bucket_and_sends_home() {
    use crate::table::board::Hit;
    use crate::ui::table::canvas::OriginalBadge;
    let root = isolated_fixture("workbench-table");
    let origin = root.join("Wallpapers");
    let work = root.join("Work");
    std::fs::create_dir_all(&origin).unwrap();
    let orig = origin.join("Vestrahorn.png");
    image::RgbImage::from_pixel(160, 90, image::Rgb([180, 60, 40]))
        .save(&orig)
        .unwrap();
    // Placeholder model files: vectors are keyed by them; the server never
    // starts, so suggested labels are skipped quietly.
    let model_dir = crate::visual_search::files::model_dir();
    if crate::visual_search::files::locate().is_err() {
        std::fs::create_dir_all(model_dir.join("runtime")).unwrap();
        for file in [
            crate::visual_search::files::MODEL_FILE,
            crate::visual_search::files::PROJECTOR_FILE,
        ] {
            std::fs::write(model_dir.join(file), b"GGUF placeholder").unwrap();
        }
        let server = model_dir.join("runtime").join("llama-server");
        std::fs::write(&server, "#!/bin/sh\nexit 1\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&server, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    gtk4::init().unwrap();
    crate::register_resources();
    gtk4::Settings::default()
        .unwrap()
        .set_gtk_interface_color_scheme(gtk4::InterfaceColorScheme::Dark);
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("WorkTable", root.clone(), FolderMode::DrillDown)
        .unwrap();
    settings.set_workbench_root(&work).unwrap();
    settings.set_active_library_last_folder(Some(origin.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.WorkTableTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1024, 600);
    window.present();
    pump_until(|| {
        let state = window.imp().state.borrow();
        window.is_mapped() && state.library.image_count() == 1 && !state.bucket_migration_pending
    });
    let index = window.app_state().borrow().library_index.clone().unwrap();
    let tags_before = window
        .app_state()
        .borrow()
        .tags
        .clone()
        .unwrap()
        .stored_rows()
        .unwrap();

    window.send_to_work(
        vec![orig.clone()],
        window.workbench_scope(),
        crate::workbench::Destination::New("Vestrahorn".into()),
    );
    let bench = work.join("Vestrahorn");
    let in_orig = bench.join("originals/Vestrahorn.png");
    pump_until(|| in_orig.is_file() && !orig.exists());
    let undo_btn = || {
        find_widgets::<gtk4::Button>(window.upcast_ref())
            .into_iter()
            .find(|b| button_text(b) == "Undo" && b.is_mapped())
    };
    pump_until(|| undo_btn().is_some());
    window.receipt_line().unwrap().dismiss_all();

    // Candidates of the same picture, two rejects, and two unindexed files.
    let file = |rel: &str, (w, h): (u32, u32), shade: u8| {
        let path = bench.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        image::RgbImage::from_pixel(w, h, image::Rgb([shade, 90, 160]))
            .save(&path)
            .unwrap();
        path
    };
    let small = file("upscaled/cand-2k.png", (320, 180), 10);
    let large = file("upscaled/cand-4k.png", (640, 360), 20);
    let alt = file("chatgpt/alt.png", (200, 100), 30);
    let reject_a = file("rejected/bad-1.png", (300, 170), 40);
    let reject_b = file("rejected/bad-2.png", (310, 170), 50);
    let loose_a = file("loose-a.png", (180, 100), 60);
    let loose_b = file("loose-b.png", (190, 100), 70);
    let store =
        crate::visual_search::store::Store::open(&crate::visual_search::store::default_path())
            .unwrap();
    let key = store
        .model_key(&crate::visual_search::files::locate().unwrap())
        .unwrap();
    let mut rows = Vec::new();
    for (path, axis) in [
        (&in_orig, Some(0)),
        (&small, Some(0)),
        (&large, Some(0)),
        (&alt, Some(0)),
        (&reject_a, Some(0)),
        (&reject_b, Some(0)),
        (&loose_a, None),
        (&loose_b, None),
    ] {
        let metadata = std::fs::metadata(path).unwrap();
        let (size, mtime) = crate::fingerprint::file_stamp(&metadata);
        let hash = crate::fingerprint::hash_file(path).unwrap();
        if let Some(axis) = axis {
            let mut vector = vec![0.0; crate::visual_search::DIMENSIONS];
            vector[axis] = 1.0;
            vector[7] = 0.05 * f32::from(rows.len() as u8);
            store.put_vector(&key, &hash, &vector).unwrap();
        }
        rows.push((path.to_path_buf(), size, mtime, hash));
    }
    index.store_fingerprints(&rows).unwrap();
    // The searcher may have cached the vectors before these were added.
    if let Some(visual) = window.imp().visual_index.borrow().as_ref() {
        visual
            .vectors_version()
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }

    let listing = crate::workbench::discover(&index, &window.workbench_scope())
        .unwrap()
        .remove(0);
    let id = listing.workbench.id;
    window.open_workbench(listing.workbench, false, |_| {});
    pump_until(|| {
        let state = window.imp().state.borrow();
        state.scope == ViewScope::Workbench(id)
            && state.library.image_count() == 8
            && (0..8).all(|i| {
                state
                    .library
                    .entry_at(i)
                    .is_some_and(|e| e.dimensions().is_some())
            })
    });
    assert_eq!(index.workbench_board(id).unwrap(), None);
    let stack = window.imp().content_stack.borrow().clone().unwrap();
    assert!(window_shortcut(&window, "<Alt>t"));
    assert_eq!(stack.visible_child_name().as_deref(), Some("table"));
    let table = window.table().unwrap();
    let canvas = &table.page.canvas;
    let key = |key, modifiers| {
        assert_eq!(
            window.handle_mode_key(key, modifiers),
            glib::Propagation::Stop
        );
    };
    let none = gdk4::ModifierType::empty();
    let ctrl = gdk4::ModifierType::CONTROL_MASK;
    let shift = gdk4::ModifierType::SHIFT_MASK;

    // First open: one similarity pile led by the original, by resolution,
    // and `rejected/` folded; saved at once so reopening never regroups.
    pump_until(|| canvas.snapshot(|b, _| b.piles().len()) == Some(2));
    let piles = canvas.snapshot(|b, _| b.piles().to_vec()).unwrap();
    let paths_of = |members: &[u32]| -> Vec<PathBuf> {
        canvas
            .snapshot(|b, _| members.iter().map(|&m| b.card(m).path.clone()).collect())
            .unwrap()
    };
    let similar = piles.iter().find(|p| p.auto).unwrap().clone();
    let rejected = piles.iter().find(|p| p.folded).unwrap().clone();
    assert_eq!(
        paths_of(&similar.members),
        vec![in_orig.clone(), large.clone(), small.clone(), alt.clone()]
    );
    assert_eq!(rejected.title, "rejected");
    let mut rejects = paths_of(&rejected.members);
    rejects.sort();
    assert_eq!(rejects, vec![reject_a.clone(), reject_b.clone()]);
    assert_eq!(
        canvas.meta_of(&in_orig).unwrap().original,
        Some(OriginalBadge::Original)
    );
    assert_eq!(
        canvas.meta_of(&large).unwrap().subfolder.as_deref(),
        Some("upscaled")
    );
    pump_until(|| index.workbench_board(id).unwrap().is_some());
    pump_until(|| canvas.width() > 900);
    settle(150);
    let captures = root.with_extension("captures");
    std::fs::create_dir_all(&captures).unwrap();
    screenshot(&window, &captures.join("table-first-open-1024.png"));

    // The user piles the two unindexed cards and names it, then explodes
    // the similarity pile; Auto-Group regroups only the loose cards.
    let id_of = |path: &Path| canvas.snapshot(|b, _| b.id_for(path).unwrap()).unwrap();
    let (la, lb) = (id_of(&loose_a), id_of(&loose_b));
    let user = canvas
        .with_board(|b| {
            b.checkpoint_named("Group 2 cards");
            let pid = b.group(&[la, lb]).unwrap();
            b.rename_pile(pid, "Keepers".into());
            pid
        })
        .unwrap();
    let keepers = canvas
        .snapshot(|b, _| b.pile(user).cloned())
        .unwrap()
        .unwrap();
    canvas.with_board(|b| b.pile_focus = Some(similar.id));
    key(gdk4::Key::G, shift);
    assert_eq!(canvas.snapshot(|b, _| b.piles().len()), Some(2));
    key(gdk4::Key::a, none);
    pump_until(|| canvas.snapshot(|b, _| b.piles().len()) == Some(3));
    let regrouped = canvas
        .snapshot(|b, _| b.piles().iter().find(|p| p.auto).map(|p| p.members.clone()))
        .unwrap()
        .unwrap();
    assert_eq!(
        paths_of(&regrouped),
        vec![in_orig.clone(), large.clone(), small.clone(), alt.clone()],
        "an Auto-Group pile is led by its original, then by resolution"
    );
    assert_eq!(
        canvas
            .snapshot(|b, _| b.pile(user).cloned())
            .unwrap()
            .as_ref(),
        Some(&keepers),
        "Auto-Group leaves the user's pile alone"
    );
    key(gdk4::Key::z, ctrl);
    assert_eq!(canvas.status_text().as_deref(), Some("Undid Auto-Group"));
    assert_eq!(canvas.snapshot(|b, _| b.piles().len()), Some(2));
    key(gdk4::Key::Z, ctrl | shift);
    assert_eq!(canvas.snapshot(|b, _| b.piles().len()), Some(3));

    // A move, a rename and an unfold persist across leaving and reopening.
    canvas.with_board(|b| {
        b.checkpoint_named("Move pile");
        b.move_pile(user, 700.0, 420.0);
        b.rename_pile(user, "Finalists".into());
        b.pile_focus = Some(rejected.id);
    });
    key(gdk4::Key::c, none);
    assert!(!canvas
        .snapshot(|b, _| b.pile(rejected.id).unwrap().folded)
        .unwrap());
    let moved = canvas.snapshot(|b, _| b.pile(user).unwrap().frame).unwrap();
    key(gdk4::Key::Escape, none);
    assert!(!window.table_active());
    window.leave_table_for_scope_change();
    pump_until(|| {
        index.workbench_board(id).unwrap().is_some_and(|stored| {
            stored.piles.iter().any(|p| {
                p.title.as_deref() == Some("Finalists") && p.x == moved.x && p.y == moved.y
            }) && stored
                .piles
                .iter()
                .any(|p| p.id == i64::from(rejected.id) && !p.folded)
        })
    });
    assert!(window_shortcut(&window, "<Alt>t"));
    pump_until(|| {
        canvas
            .snapshot(|b, _| b.pile(user).is_some_and(|p| p.title == "Finalists"))
            .unwrap_or(false)
    });
    assert_eq!(
        canvas.snapshot(|b, _| b.pile(user).unwrap().frame).unwrap(),
        moved
    );
    assert_eq!(canvas.snapshot(|b, _| b.piles().len()), Some(3));
    assert!(!canvas
        .snapshot(|b, _| b.pile(rejected.id).unwrap().folded)
        .unwrap());
    assert_eq!(table.page.arrived_count(), 0);

    // The Arrived tray: a file that appears is held until placed.
    let late = file("upscaled/late.png", (330, 180), 80);
    window.table_files_arrived(vec![late.clone(), in_orig.clone()]);
    // Where each belongs is looked up off the main thread first.
    pump_until(|| table.page.arrived_count() == 1);
    settle(100);
    assert_eq!(table.page.arrived_count(), 1);
    assert_eq!(table.page.place_all_arrived(), 1);
    assert_eq!(table.page.arrived_count(), 0);
    assert!(canvas
        .snapshot(|b, _| b.id_for(&late).is_some_and(|id| b.is_shown(id)))
        .unwrap());
    canvas.with_board(|b| {
        let id = b.id_for(&late).unwrap();
        b.move_cards(&[id], -5000.0, -5000.0);
    });

    // Save Pile as Bucket… from the keyboard, with the title prefilled.
    canvas.with_board(|b| b.pile_focus = Some(user));
    key(gdk4::Key::b, ctrl);
    let entry = find_widgets::<gtk4::Entry>(canvas.upcast_ref())
        .into_iter()
        .find(|e| e.text() == "Finalists")
        .expect("Save Pile as Bucket sheet");
    entry.set_text("Iceland finalists");
    find_widgets::<gtk4::Button>(canvas.upcast_ref())
        .into_iter()
        .find(|b| b.label().as_deref() == Some("Save Bucket"))
        .unwrap()
        .emit_clicked();
    pump_until(|| {
        index
            .list_collections()
            .unwrap()
            .iter()
            .any(|c| c.name == "Iceland finalists")
    });
    let bucket = index
        .list_collections()
        .unwrap()
        .into_iter()
        .find(|c| c.name == "Iceland finalists")
        .unwrap();
    let mut members: Vec<PathBuf> = index
        .bucket_members(&[bucket.id])
        .unwrap()
        .into_iter()
        .map(|row| row.last_path)
        .collect();
    members.sort();
    assert_eq!(members, vec![loose_a.clone(), loose_b.clone()]);

    // Pile → Compare → Send Home.
    let grouped = canvas
        .snapshot(|b, _| b.piles().iter().find(|p| p.auto).map(|p| p.id))
        .unwrap()
        .unwrap();
    let frame = canvas
        .snapshot(|b, _| b.pile(grouped).unwrap().frame)
        .unwrap();
    canvas.fit_pile(grouped);
    let at = canvas
        .camera()
        .unwrap()
        .to_screen((frame.x + 60.0, frame.y + 6.0));
    assert_eq!(canvas.focus_at(at), Hit::Pile(grouped));
    assert_eq!(canvas.selection().len(), 4);
    key(gdk4::Key::C, ctrl | shift);
    let page = window.imp().compare_page.borrow().clone().unwrap();
    assert_eq!(stack.visible_child_name().as_deref(), Some("compare"));
    for _ in 0..3 {
        key(gdk4::Key::bracketleft, none);
    }
    let survivors = page.survivors();
    assert_eq!(survivors.len(), 1);
    assert_ne!(survivors[0], in_orig, "the original is knocked out first");
    let winner = survivors[0].clone();
    let winner_bytes = std::fs::read(&winner).unwrap();
    key(gdk4::Key::Escape, none);
    assert_eq!(stack.visible_child_name().as_deref(), Some("table"));
    assert_eq!(canvas.selection(), survivors);
    key(gdk4::Key::p, ctrl | shift);
    let send_home = crate::ui::window::workbench_sidebar::SEND_HOME;
    pump_until(|| work_sheet(&window, send_home).is_some_and(|card| card.is_mapped()));
    let sheet = work_sheet(&window, send_home).unwrap();
    assert!(window.has_modal_sheet());
    find_widgets::<gtk4::Button>(sheet.upcast_ref())
        .into_iter()
        .find(|b| b.label().as_deref() == Some("Send Home"))
        .unwrap()
        .emit_clicked();
    let suffix = winner
        .parent()
        .and_then(|p| p.file_name())
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let sent = origin.join(format!("Vestrahorn-{suffix}.png"));
    pump_until(|| sent.is_file() && !winner.exists());
    assert_eq!(std::fs::read(&sent).unwrap(), winner_bytes);
    assert!(in_orig.is_file());

    // Suggested labels are no tags: tags.sqlite3 rows are unchanged.
    assert_eq!(
        window
            .app_state()
            .borrow()
            .tags
            .clone()
            .unwrap()
            .stored_rows()
            .unwrap(),
        tags_before
    );
    window.close();
}

#[test]
#[ignore = "requires isolated GSettings/data directories and an off-screen GTK session"]
fn d58_scope_targeting_and_filtered_boards() {
    let root = isolated_fixture("d58-targeting");
    let work = root.join("Work");
    let bench = work.join("Bench");
    // A named Workbench from before D65 keeps an `originals/` folder.
    std::fs::create_dir_all(bench.join("originals")).unwrap();
    let viewed = root.join("viewed.png");
    let selected = root.join("selected.png");
    let loose = work.join("loose.png");
    let winner = bench.join("winner.png");
    let other = bench.join("other.png");
    for (i, path) in [&viewed, &selected, &loose, &winner, &other]
        .into_iter()
        .enumerate()
    {
        image::RgbImage::from_pixel(128, 72, image::Rgb([100 + i as u8, 50, 70]))
            .save(path)
            .unwrap();
    }
    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("D58", root.clone(), FolderMode::DrillDown)
        .unwrap();
    settings.set_workbench_root(&work).unwrap();
    settings.set_active_library_last_folder(Some(root.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.D58Test")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1500, 850);
    window.present();
    let state = window.app_state();
    pump_until(|| {
        let state = state.borrow();
        window.is_mapped()
            && !state.bucket_migration_pending
            && !state.library.is_loading_folder()
            && state.library.image_count() == 2
            && window.workbench_at_folder(&bench).is_some()
    });
    let strip = window.imp().filmstrip.borrow().clone().unwrap();
    let viewer = window.imp_viewer().unwrap();
    let view = |path: &Path| {
        let index = state.borrow().library.index_of_path(path).unwrap();
        strip.navigate_to(index);
        pump_until(|| viewer.current_path().as_deref() == Some(path));
    };
    view(&viewed);
    viewer.grab_focus();
    {
        let mut state = state.borrow_mut();
        let crate::ui::state::AppState {
            ref library,
            ref mut selection,
            ..
        } = *state;
        selection.set_explicit_paths(library, [selected.clone()]);
    }
    assert!(window_shortcut(&window, "F2"));
    pump_until(|| window.has_modal_sheet());
    let rename = active_sheet(&window).unwrap();
    let entry = find_widgets::<gtk4::Entry>(rename.upcast_ref()).remove(0);
    assert_eq!(entry.text(), "selected");
    window.close_sheet();
    pump_until(|| !window.has_modal_sheet());
    viewer.grab_focus();
    // Ctrl+D duplicates the selection too, in a fresh workspace (D66 U2);
    // Undo brings its original home and removes the emptied workspace.
    assert!(window_shortcut(&window, "<Control>d"));
    let staged = work.join("selected/originals/selected.png");
    let duplicated = || {
        std::fs::read_dir(work.join("selected/duplicated"))
            .map(|entries| entries.count())
            .unwrap_or(0)
    };
    pump_until(|| staged.is_file() && duplicated() == 1);
    assert!(viewed.is_file() && !work.join("viewed").exists());
    let line = window.receipt_line().unwrap();
    let undo = || {
        line.buttons()
            .into_iter()
            .find(|button| button_text(button) == "Undo")
    };
    pump_until(|| undo().is_some());
    undo().unwrap().emit_clicked();
    pump_until(|| selected.is_file() && !staged.exists() && duplicated() == 0);
    pump_until(|| !work.join("selected").exists());
    pump_until(|| {
        state.borrow().scope == ViewScope::Folder(root.clone())
            && !state.borrow().library.is_loading_folder()
    });

    load_virtual_async(
        &state,
        &[
            viewed.clone(),
            selected.clone(),
            loose.clone(),
            winner.clone(),
            other.clone(),
        ],
    );
    window.present_browse_paths(Some(&viewed));
    let menu = |path: &Path| {
        view(path);
        assert!(strip.open_viewer_menu(&viewer, 50.0, 50.0));
        let popover = &viewer.imp().image_menu;
        let labels = menu_rows(&popover.menu_model().unwrap())
            .into_iter()
            .map(|(label, _)| label)
            .collect::<Vec<_>>();
        popover.popdown();
        labels
    };
    let has = |labels: &[String], text: &str| labels.iter().any(|label| label == text);
    // Outside a workspace: Edit and Export, no edit tools (D66 U1).
    let labels = menu(&loose);
    assert!(has(&labels, "Edit") && !has(&labels, "Send Home…"));
    assert!(!has(&labels, "Copy Winner Home…"), "{labels:?}");
    assert!(
        !has(&labels, "Crop Copy…") && !has(&labels, "Duplicate"),
        "{labels:?}"
    );
    let labels = menu(&winner);
    assert!(
        has(&labels, "Send Home…") && has(&labels, "Open on Bench ↗"),
        "{labels:?}"
    );
    assert!(
        !has(&labels, "Edit") && has(&labels, "Duplicate"),
        "{labels:?}"
    );
    let labels = menu(&viewed);
    assert!(has(&labels, "Edit") && has(&labels, "16:9 Guide"));
    assert!(!labels
        .iter()
        .any(|label| label.contains("Replace Originals") || label.contains("Last Bucket")));

    let mixed = [viewed.clone(), winner.clone()];
    {
        let mut st = state.borrow_mut();
        let crate::ui::state::AppState {
            ref library,
            ref mut selection,
            ..
        } = *st;
        selection.set_explicit_paths(library, mixed.iter().cloned());
    }
    assert!(strip.open_viewer_menu(&viewer, 50.0, 50.0));
    let popover = &viewer.imp().image_menu;
    let labels = menu_rows(&popover.menu_model().unwrap())
        .into_iter()
        .map(|(name, _)| name)
        .collect::<Vec<_>>();
    for label in [
        "Info",
        "16:9 Guide",
        "Copy Image",
        "Show Similar",
        "Rename…",
        "Duplicate",
        "Send Home…",
        "Send to Edit Bench",
    ] {
        assert!(!has(&labels, label), "multi-selection hid {label}");
    }
    assert!(has(&labels, "Compare 2") && has(&labels, "Put 2 on the Table"));
    popover.popdown();
    gtk4::prelude::WidgetExt::activate_action(&viewer, "filmstrip.table", None).unwrap();
    assert!(window.table_active());
    let table = window.table().unwrap();
    assert!(table.persist.borrow().is_none());
    assert_eq!(table.page.canvas.with_board(|board| board.len()), Some(2));
    for trigger in [
        "<Control>a",
        "<Control>b",
        "<Control>c",
        "<Control>d",
        "<Control>e",
        "<Control>i",
        "<Control><Shift>s",
        "F2",
        "Delete",
    ] {
        assert!(
            !window_shortcut(&window, trigger),
            "{trigger} belongs to Browse"
        );
    }
    for action in ["find-duplicates", "choose-library-root", "add-library-root"] {
        gio::prelude::ActionGroupExt::activate_action(&window, action, None);
    }
    assert!(!window.has_modal_sheet() && window.table_active());
    window.exit_table();

    let index = state.borrow().library_index.clone().unwrap();
    let library_id = state.borrow().settings.active_library().unwrap().id.clone();
    let bucket = index
        .create_collection(&library_id, None, "Targeting", &[], None, None)
        .unwrap();
    index
        .add_bucket_members(bucket.id, &[(viewed.clone(), None)])
        .unwrap();
    window
        .imp()
        .refresh_sidebar_collections_cb
        .borrow()
        .as_ref()
        .unwrap()();
    pump_until(|| {
        state
            .borrow()
            .collections
            .iter()
            .any(|row| row.id == bucket.id)
    });
    let sidebar = window.imp().sidebar.borrow().clone().unwrap();
    sidebar.emit_collection_selected(bucket.id);
    pump_until(|| {
        window.imp().bucket_open_pending.get().is_none()
            && state.borrow().scope == ViewScope::Collection(bucket.id)
    });
    assert!(state
        .borrow()
        .bucket_members
        .as_ref()
        .is_some_and(|(id, paths)| *id == bucket.id && paths.contains(&viewed)));

    // Whole-library search rows can include images outside this bucket.
    load_virtual_async(&state, &[viewed.clone(), winner.clone()]);
    window.present_browse_paths(Some(&viewed));
    strip.set_action_selection_to_path(&viewed);
    let labels = menu(&viewed);
    assert!(has(&labels, "Remove from Targeting"), "{labels:?}");
    let labels = menu(&winner);
    assert!(!has(&labels, "Remove from Targeting"), "{labels:?}");
    let folder = |path: &Path| {
        find_widgets::<crate::ui::sidebar::FolderRow>(sidebar.upcast_ref())
            .into_iter()
            .find(|row| row.path() == path)
    };
    pump_until(|| folder(&work).is_some());
    if folder(&bench).is_none() {
        folder(&work)
            .unwrap()
            .disclosure_button()
            .unwrap()
            .emit_clicked();
    }
    let folder_row = folder(&bench).expect("Workbench folder under the expanded Work row");
    folder_row
        .parent()
        .and_downcast::<gtk4::ListBox>()
        .unwrap()
        .select_row(Some(&folder_row));
    pump_until(|| {
        matches!(state.borrow().scope, ViewScope::Workbench(_))
            && state.borrow().library.image_count() == 2
    });
    folder_row.set_ignored(true);
    assert!(crate::ui::sidebar::popup_row_menu(
        folder_row.upcast_ref(),
        4.0,
        4.0
    ));
    let folder_menu = find_widgets::<gtk4::PopoverMenu>(folder_row.upcast_ref()).remove(0);
    assert_eq!(
        menu_rows(&folder_menu.menu_model().unwrap()),
        vec![("Enable Folder".into(), "folder.toggle-ignore".into())]
    );
    folder_menu.popdown();
    folder_row.set_ignored(false);

    let mut options = window.imp().browse_options.borrow_mut();
    options.similar = Some((
        crate::visual_search::similar::SimilarTarget::single(winner),
        Default::default(),
    ));
    drop(options);
    viewer.grab_focus();
    assert!(window_shortcut(&window, "<Alt>t"));
    assert!(window.table_active());
    assert!(
        table.persist.borrow().is_none(),
        "a Workbench search opens a session board"
    );
    window.exit_table();
    window.imp().browse_options.borrow_mut().similar = None;
    assert!(window_shortcut(&window, "<Alt>t"));
    pump_until(|| table.persist.borrow().is_some());
    window.exit_table();
    load_virtual_async(&state, &[]);
    window.present_browse_paths(None);
    window.enter_presentation_mode();
    assert!(!window_shortcut(&window, "Home"));
    assert!(!window_shortcut(&window, "End"));
    assert!(state.borrow().library.selected_index.is_none());
    window.exit_presentation_mode();
    window.close();
}

/// A button's visible words: its label, or the first label inside it.
fn button_text(button: &gtk4::Button) -> String {
    button
        .label()
        .map(|label| label.to_string())
        .or_else(|| {
            find_widgets::<gtk4::Label>(button.upcast_ref())
                .first()
                .map(|label| label.text().to_string())
        })
        .unwrap_or_default()
}

/// The parts of the top bar a mode uses, and the window's own controls,
/// sit inside the window without overlapping (D58, 1024 × 600).
#[track_caller]
fn assert_bar_fits(window: &SharprWindow, header: &gtk4::HeaderBar, parts: &[gtk4::Widget]) {
    let width = window.width() as f32;
    let mut boxes: Vec<(String, gtk4::graphene::Rect)> = Vec::new();
    let mut chrome: Vec<gtk4::Widget> = parts.to_vec();
    chrome.extend(
        find_widgets::<gtk4::WindowControls>(header.upcast_ref())
            .into_iter()
            .filter(|c| c.is_mapped() && !c.is_empty())
            .map(|c| c.upcast()),
    );
    chrome.extend(
        find_widgets::<crate::ui::ops_indicator::OpsIndicator>(header.upcast_ref())
            .into_iter()
            .map(|c| c.upcast()),
    );
    chrome.extend(
        find_widgets::<gtk4::MenuButton>(header.upcast_ref())
            .into_iter()
            .filter(|b| b.icon_name().as_deref() == Some("open-menu-symbolic"))
            .map(|c| c.upcast()),
    );
    for part in chrome.iter().filter(|p| p.is_mapped() && p.width() > 0) {
        let bounds = part.compute_bounds(window).unwrap();

        assert!(
            bounds.x() >= -0.5 && bounds.x() + bounds.width() <= width + 0.5,
            "{} leaves the window: {:?}",
            part.type_().name(),
            (bounds.x(), bounds.width(), width)
        );
        boxes.push((part.type_().name().to_owned(), bounds));
    }
    for (i, (a, ra)) in boxes.iter().enumerate() {
        for (b, rb) in &boxes[i + 1..] {
            let overlap = ra.x() < rb.x() + rb.width() - 0.5 && rb.x() < ra.x() + ra.width() - 0.5;
            assert!(
                !overlap,
                "{a} {:?} overlaps {b} {:?}",
                (ra.x(), ra.width()),
                (rb.x(), rb.width())
            );
        }
    }
    // Every control's words fit inside its own box: nothing is clipped.
    for part in parts {
        for button in find_widgets::<gtk4::Button>(part) {
            if !button.is_mapped() {
                continue;
            }
            // `width()` leaves out padding; the border box is what was given.
            let (min, _, _, _) = button.measure(gtk4::Orientation::Horizontal, -1);
            let given = button.compute_bounds(&button).unwrap().width()
                + (button.margin_start() + button.margin_end()) as f32;
            assert!(
                given + 0.5 >= min as f32,
                "{} is squeezed below its minimum ({given} < {min})",
                button_text(&button)
            );
        }
    }
}

/// D58 Phase 2: `Table Alt+T` on the filmstrip bar, the selection strip
/// at the filmstrip's foot, the View menu, the Table bar at 1024 × 600
/// with the busy indicator, and the Compare bar's caller-aware exit,
/// lone survivor and focused-button keys.
#[test]
#[ignore = "requires isolated GSettings/data directories and an off-screen GTK session"]
fn d58_table_entry_selection_strip_and_mode_bars() {
    let root = isolated_fixture("d58-mode-bars");
    std::fs::create_dir_all(&root).unwrap();
    let paths: Vec<_> = (0..6)
        .map(|i| {
            let path = root.join(format!("{i}.png"));
            image::RgbImage::from_pixel(192, 108, image::Rgb([30 + 30 * i, 100, 160]))
                .save(&path)
                .unwrap();
            path
        })
        .collect();
    gtk4::init().unwrap();
    gtk4::Settings::default()
        .unwrap()
        .set_gtk_interface_color_scheme(gtk4::InterfaceColorScheme::Dark);
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Test", root.clone(), FolderMode::TopLevel)
        .unwrap();
    settings.set_active_library_last_folder(Some(root.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.D58BarsTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1024, 600);
    window.present();
    let state = window.app_state();
    pump_until(|| {
        let state = state.borrow();
        window.is_mapped()
            && !state.bucket_migration_pending
            && !state.library.is_loading_folder()
            && state.library.image_count() == 6
    });
    let captures = root.with_extension("captures");
    std::fs::create_dir_all(&captures).unwrap();
    let inner = window
        .imp()
        .presentation_inner_split
        .borrow()
        .clone()
        .unwrap();
    inner.set_show_sidebar(true);
    let stack = window.imp().content_stack.borrow().clone().unwrap();
    let header = window.imp().presentation_header.borrow().clone().unwrap();
    let filmstrip = window.imp().filmstrip.borrow().clone().unwrap();
    let viewer = window.imp_viewer().unwrap();
    let entry = window.imp().table_entry.borrow().clone().unwrap();
    let entry_bin = entry
        .child()
        .and_downcast::<crate::ui::adaptive::AdaptiveBin>()
        .unwrap();
    let tooltip = |widget: &gtk4::Button| widget.tooltip_text().unwrap_or_default().to_string();

    // The entry sits on the filmstrip's bar with its key cap, in neutral ink.
    pump_until(|| entry.is_mapped() && entry.is_sensitive());
    assert_eq!(
        tooltip(&entry),
        "Sort these 6 images on a table · session only · Alt+T"
    );
    let strip_header = entry.ancestor(gtk4::HeaderBar::static_type()).unwrap();
    assert!(entry.is_ancestor(&filmstrip));
    let bounds = entry.compute_bounds(&strip_header).unwrap();
    assert!(bounds.x() >= 0.0 && bounds.x() + bounds.width() <= strip_header.width() as f32);
    assert!(entry.height() <= 30, "a 26 px bar button");
    assert_eq!(entry_bin.shown(), 0, "the key cap shows at 1024 × 600");
    assert!(!entry.has_css_class("suggested-action"));

    // The main menu's View section reaches Table, the sidebar and fullscreen.
    let menu = find_widgets::<gtk4::MenuButton>(header.upcast_ref())
        .into_iter()
        .find(|b| b.icon_name().as_deref() == Some("open-menu-symbolic"))
        .unwrap();
    let model = menu
        .popover()
        .and_downcast::<gtk4::PopoverMenu>()
        .unwrap()
        .menu_model()
        .unwrap();
    let rows = menu_rows(&model);
    for row in [
        ("Table", "win.table"),
        ("Sidebar", "win.toggle-sidebar"),
        ("Fullscreen", "win.toggle-presentation"),
    ] {
        assert!(
            rows.contains(&(row.0.into(), row.1.into())),
            "{row:?} in {rows:?}"
        );
    }

    // Two or more chosen images: the strip appears under the filmstrip and
    // the viewer keeps its size.
    let strip = filmstrip.selection_strip().unwrap();
    assert!(!strip.root.is_visible());
    settle(100);
    let viewer_size = (viewer.width(), viewer.height());
    let select = |chosen: &[PathBuf]| {
        {
            let mut state = state.borrow_mut();
            let crate::ui::state::AppState {
                ref library,
                ref mut selection,
                ..
            } = *state;
            selection.set_explicit_paths(library, chosen.iter().cloned());
        }
        filmstrip.refresh_multi_selection_visuals();
    };
    select(&paths[..3]);
    pump_until(|| strip.root.is_mapped() && strip.root.height() > 0);
    settle(100);
    assert_eq!((viewer.width(), viewer.height()), viewer_size);
    let strip_bounds = strip.root.compute_bounds(&window).unwrap();
    let film_bounds = filmstrip.compute_bounds(&window).unwrap();
    assert!(strip_bounds.x() >= film_bounds.x() - 0.5);
    assert!(strip_bounds.x() + strip_bounds.width() <= film_bounds.x() + film_bounds.width() + 0.5);
    assert!(
        (strip_bounds.y() + strip_bounds.height() - (film_bounds.y() + film_bounds.height())).abs()
            < 1.0
    );
    assert!(
        (26..=28).contains(&strip.root.height()),
        "{}",
        strip.root.height()
    );
    assert!(strip.count_text() == "3" || strip.count_text() == "3 selected");
    pump_until(|| {
        tooltip(&entry) == "Sort the 3 selected images on a table · session only · Alt+T"
    });
    screenshot(&window, &captures.join("browse-strip-1024.png"));

    // The strip's Compare opens Compare on the three; Done names Browse.
    let [compare, clear] = strip.shown_buttons();
    compare.emit_clicked();
    assert_eq!(stack.visible_child_name().as_deref(), Some("compare"));
    let page = window.imp().compare_page.borrow().clone().unwrap();
    assert_eq!(page.survivors().len(), 3);
    assert!(header.has_css_class("sharpr-mode-active"));
    assert_eq!(page.imp().mode_word.text(), "COMPARE");
    assert_eq!(
        page.imp().done.tooltip_text().as_deref(),
        Some("Back to Browse, survivors selected (Esc)")
    );
    // Space on a focused bar button presses it rather than flipping.
    let fit = find_widgets::<gtk4::Button>(page.header().center.upcast_ref())
        .into_iter()
        .find(|b| button_text(b) == "Fit")
        .unwrap();
    fit.grab_focus();
    let none = gdk4::ModifierType::empty();
    assert_eq!(
        window.handle_mode_key(gdk4::Key::space, none),
        glib::Propagation::Proceed
    );
    assert_ne!(page.view().mode(), crate::ui::compare_view::Mode::Flip);
    page.view().grab_focus();
    assert_eq!(
        window.handle_mode_key(gdk4::Key::Escape, none),
        glib::Propagation::Stop
    );
    pump_until(|| stack.visible_child_name().as_deref() == Some("viewer"));
    assert!(!header.has_css_class("sharpr-mode-active"));
    pump_until(|| strip.root.is_mapped());

    // Esc clears the explicit selection, and the strip goes.
    viewer.grab_focus();
    assert!(window_shortcut(&window, "Escape"));
    assert!(!state.borrow().selection.explicit);
    pump_until(|| !strip.root.is_visible());
    select(&paths[..2]);
    pump_until(|| strip.root.is_mapped());
    let [_, clear_now] = strip.shown_buttons();
    assert_eq!(clear_now, clear);
    clear.emit_clicked();
    assert!(!state.borrow().selection.explicit);
    pump_until(|| !strip.root.is_visible());

    // The header Table button puts just the selection on a session board (no duplicate in strip).
    select(&paths[..2]);
    pump_until(|| strip.root.is_mapped());
    entry.emit_clicked();
    assert!(window.table_active());
    let table = window.table().unwrap();
    assert_eq!(table.page.canvas.with_board(|b| b.len()), Some(2));
    assert_eq!(table.page.badge_text(), "session");
    let root_name = root.file_name().unwrap().to_string_lossy().into_owned();
    assert_eq!(table.page.source_text(), format!("Selected in {root_name}"));
    window.exit_table();
    window.clear_explicit_selection();
    pump_until(|| !strip.root.is_visible());

    // The keycap gives way first in a narrow filmstrip.
    let (min, max) = (inner.min_sidebar_width(), inner.max_sidebar_width());
    inner.set_min_sidebar_width(150.0);
    inner.set_max_sidebar_width(190.0);
    pump_until(|| entry_bin.shown() == 1);
    assert!(entry.is_mapped());
    inner.set_min_sidebar_width(min);
    inner.set_max_sidebar_width(max);
    pump_until(|| entry_bin.shown() == 0);

    // The real button opens the whole folder on Table; the bar fits at
    // 1024 × 600 with a long source name and the busy indicator.
    entry.grab_focus();
    entry.emit_clicked();
    assert!(window.table_active());
    pump_until(|| !entry.is_sensitive() && tooltip(&entry) == "Nothing to put on the table");
    let canvas = &table.page.canvas;
    pump_until(|| canvas.width() > 900);
    assert_eq!(canvas.with_board(|b| b.len()), Some(6));
    assert_eq!(table.page.badge_text(), "session");
    assert_eq!(table.page.source_text(), root_name);
    assert!(header.has_css_class("sharpr-mode-active"));
    let busy = state.borrow().ops.add("A long-running job");
    table.page.set_source(
        "An exceptionally long source folder name that has to ellipsize",
        "Folder /a/very/long/path",
    );
    canvas.select_paths(&paths[..2], Some(&paths[0]));
    pump_until(|| {
        window
            .lookup_action("table-group")
            .is_some_and(|a| a.is_enabled())
    });
    gio::prelude::ActionGroupExt::activate_action(&window, "table-group", None);
    pump_until(|| canvas.bar_state().pile_focused);
    let pile_button = find_widgets::<gtk4::MenuButton>(table.page.header.center.upcast_ref())
        .into_iter()
        .find(|b| b.label().as_deref() == Some("Pile"))
        .unwrap();
    pump_until(|| pile_button.is_mapped());
    let indicator =
        find_widgets::<crate::ui::ops_indicator::OpsIndicator>(header.upcast_ref()).remove(0);
    pump_until(|| indicator.width() > 0);
    settle(150);
    assert_eq!(window.width(), 1024);
    let parts: Vec<gtk4::Widget> = [
        &table.page.header.start,
        &table.page.header.center,
        &table.page.header.end,
    ]
    .into_iter()
    .map(|b| b.clone().upcast())
    .collect();
    assert_bar_fits(&window, &header, &parts);
    let done = find_widgets::<gtk4::Button>(table.page.header.end.upcast_ref())
        .into_iter()
        .rfind(|b| b.is_mapped())
        .unwrap();
    assert_eq!(
        button_text(&done),
        "Done",
        "Done is last before the window's controls"
    );
    screenshot(&window, &captures.join("table-bar-1024.png"));
    // Arrange ▾ offers what applies now.
    let arrange = find_widgets::<gtk4::MenuButton>(table.page.header.center.upcast_ref())
        .into_iter()
        .find(|b| b.label().as_deref() == Some("Arrange"))
        .unwrap();
    arrange.popup();
    let arranged = menu_rows(&arrange.menu_model().unwrap());
    arrange.popdown();
    for label in [
        "Auto-Group Loose Cards",
        "Tidy",
        "Explode Pile",
        "Explode All Piles",
        "Undo Layout",
    ] {
        assert!(
            arranged.iter().any(|(l, _)| l == label),
            "{label} in {arranged:?}"
        );
    }
    assert!(!arranged.iter().any(|(l, _)| l == "Redo Layout"));
    pile_button.popup();
    let piled = menu_rows(&pile_button.menu_model().unwrap());
    pile_button.popdown();
    assert!(piled.contains(&("Compare Pile (2)".into(), "win.table-compare".into())));
    drop(busy);

    // Compare from the Table names the Table; a lone survivor loses the
    // pair's controls, Space can't flip to nothing, Ctrl+Shift+Z isn't Undo.
    canvas.select_paths(&paths[..2], Some(&paths[0]));
    gio::prelude::ActionGroupExt::activate_action(&window, "table-compare", None);
    assert_eq!(stack.visible_child_name().as_deref(), Some("compare"));
    assert_eq!(
        page.imp().done.tooltip_text().as_deref(),
        Some("Back to Table, survivors selected (Esc)")
    );
    assert!(page.imp().modes.is_visible() && page.imp().lock.is_visible());
    page.view().grab_focus();
    let ctrl = gdk4::ModifierType::CONTROL_MASK;
    let shift = gdk4::ModifierType::SHIFT_MASK;
    window.handle_mode_key(gdk4::Key::bracketleft, none);
    assert_eq!(page.survivors().len(), 1);
    assert!(!page.imp().modes.is_visible() && !page.imp().lock.is_visible());
    window.handle_mode_key(gdk4::Key::Z, ctrl | shift);
    assert_eq!(page.survivors().len(), 1, "Ctrl+Shift+Z is not Undo");
    assert_eq!(
        window.handle_mode_key(gdk4::Key::space, none),
        glib::Propagation::Stop
    );
    assert!(!page.view().flipped(), "nothing to flip to");
    window.handle_mode_key(gdk4::Key::z, ctrl);
    assert_eq!(page.survivors().len(), 2);
    assert!(page.imp().modes.is_visible());
    window.handle_mode_key(gdk4::Key::Escape, none);
    assert!(window.table_active());
    window.handle_mode_key(gdk4::Key::Escape, none);
    assert!(!window.table_active());
    pump_until(|| gtk4::prelude::GtkWindowExt::focus(&window).as_ref() == Some(entry.upcast_ref()));
    pump_until(|| entry.is_sensitive());
    window.close();
}

/// D58 Phase 2: a Workbench row's ▦ opens it on Table, and the badge says
/// `saved` only once the saver confirmed the latest layout.
#[test]
#[ignore = "requires isolated GSettings/data directories and an off-screen GTK session"]
fn d58_workbench_table_entry_and_truthful_badge() {
    let root = isolated_fixture("d58-bench-badge");
    let work = root.join("Work");
    // A workspace (D66): the row's ▦ opens it on its own board.
    let bench = work.join("Vestrahorn");
    std::fs::create_dir_all(&bench).unwrap();
    let paths: Vec<_> = (0..3)
        .map(|i| {
            let path = bench.join(format!("peak-{i}.png"));
            image::RgbImage::from_pixel(128, 72, image::Rgb([60 + 40 * i, 80, 120]))
                .save(&path)
                .unwrap();
            path
        })
        .collect();
    image::RgbImage::from_pixel(128, 72, image::Rgb([9, 9, 9]))
        .save(root.join("home.png"))
        .unwrap();
    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Bench", root.clone(), FolderMode::DrillDown)
        .unwrap();
    settings.set_workbench_root(&work).unwrap();
    settings.set_active_library_last_folder(Some(root.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.D58BenchTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1500, 850);
    window.present();
    let state = window.app_state();
    pump_until(|| {
        let state = state.borrow();
        window.is_mapped()
            && !state.bucket_migration_pending
            && !state.library.is_loading_folder()
            && window.edit_bench_workbench().is_some()
    });
    pump_until(|| window.workbench_at_folder(&bench).is_some());
    let id = window.workbench_at_folder(&bench).unwrap().id;
    let index = state.borrow().library_index.clone().unwrap();
    let sidebar = window.imp().sidebar.borrow().clone().unwrap();
    let list = &sidebar.imp().workbench_list;
    let row_table = find_widgets::<gtk4::Button>(list.upcast_ref())
        .into_iter()
        .find(|b| b.has_css_class("sharpr-row-table"))
        .unwrap();
    assert!(!row_table.is_focusable());
    assert_eq!(
        row_table.tooltip_text().as_deref(),
        Some("Open a workspace on Table (Alt+T)")
    );
    row_table.emit_clicked();
    pump_until(|| window.table_active());
    let table = window.table().unwrap();
    let canvas = &table.page.canvas;
    assert_eq!(table.page.source_text(), "Vestrahorn");
    pump_until(|| table.page.badge_text() == "saved");
    assert!(index.workbench_board(id).unwrap().is_some());
    assert_eq!(canvas.with_board(|b| b.len()), Some(3));
    // The first-open fit happens while drawing, after the grouping was
    // saved; it is part of the layout, so it is saved too and the badge
    // ends on "saved" with the stored camera matching the screen.
    let camera_saved = || {
        let live = canvas.camera().unwrap();
        let stored = index.workbench_board(id).unwrap().unwrap().camera;
        table.page.badge_text() == "saved" && stored == (live.pan.0, live.pan.1, live.zoom)
    };
    pump_until(camera_saved);

    // A selection is not a layout change; the badge stays.
    canvas.select_paths(&paths[..2], Some(&paths[0]));
    assert_eq!(table.page.badge_text(), "saved");
    // A layout change says saving… until the saver confirms it.
    canvas.explode_all();
    canvas.select_paths(&paths[..2], Some(&paths[0]));
    canvas.group();
    assert_eq!(table.page.badge_text(), "saving…");
    pump_until(|| table.page.badge_text() == "saved");
    let stored = index.workbench_board(id).unwrap().unwrap();
    assert!(
        stored
            .cards
            .iter()
            .filter(|card| card.pile_id.is_some())
            .count()
            >= 2
    );
    window.exit_table();

    // In Browse, the Table entry names the workspace's saved table.
    let entry = window.imp().table_entry.borrow().clone().unwrap();
    pump_until(|| {
        entry.tooltip_text().as_deref() == Some("Open Vestrahorn's table · layout saved · Alt+T")
    });
    entry.emit_clicked();
    assert!(window.table_active());
    assert_eq!(table.page.badge_text(), "saved");
    assert_eq!(table.page.source_text(), "Vestrahorn");
    window.exit_table();

    // A fresh open starts the load worker. Edit before yielding to GTK so
    // the worker's reply cannot win the race on a fast machine.
    window.leave_table_for_scope_change();
    entry.emit_clicked();
    assert!(window.table_active());
    assert_eq!(table.page.badge_text(), "loading…");
    let edited = canvas
        .with_board(|board| {
            let id = board.id_for(&paths[0]).unwrap();
            board.move_cards(&[id], 733.0, 419.0);
            board.card(id).rect
        })
        .unwrap();
    pump_until(|| table.page.badge_text() == "session");
    let current_rect = || {
        canvas
            .snapshot(|board, _| board.card(board.id_for(&paths[0]).unwrap()).rect)
            .unwrap()
    };
    assert_eq!(current_rect(), edited);
    assert_eq!(index.workbench_board(id).unwrap().as_ref(), Some(&stored));
    window.exit_table();
    assert_eq!(index.workbench_board(id).unwrap().as_ref(), Some(&stored));
    entry.emit_clicked();
    assert!(window.table_active());
    assert_eq!(table.page.badge_text(), "session");
    assert_eq!(current_rect(), edited);
    window.exit_table();
    window.close();
}

#[test]
#[ignore = "requires isolated GSettings/data directories and an off-screen GTK session"]
fn d58_table_arrivals_peek_menus_and_keyboard_targets() {
    use crate::table::{board::Hit, camera::Camera, geom::Rect, layout::PILE_HEAD_H};
    use crate::ui::table::canvas::CardMeta;

    let root = isolated_fixture("d58-table-craft");
    std::fs::create_dir_all(&root).unwrap();
    let file = |name: &str, phase| {
        let path = root.join(name);
        scene(
            960,
            540,
            [[38, 65, 96], [190, 104, 68], [255, 198, 115], [22, 31, 46]],
            phase as f32 / 5.0,
        )
        .save(&path)
        .unwrap();
        path
    };
    let a = file("a.png", 0);
    let b = file("b.png", 1);
    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Table", root.clone(), FolderMode::TopLevel)
        .unwrap();
    settings.set_active_library_last_folder(Some(root.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.D58TableCraftTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1024, 600);
    window.present();
    let state = window.app_state();
    pump_until(|| {
        let state = state.borrow();
        window.is_mapped() && state.library.image_count() == 2 && !state.bucket_migration_pending
    });
    let index = state.borrow().library_index.clone().unwrap();
    let library_id = state.borrow().settings.active_library_id.clone().unwrap();
    let bucket = index
        .create_collection(&library_id, None, "Picked card", &[], None, None)
        .unwrap();
    window
        .imp()
        .refresh_sidebar_collections_cb
        .borrow()
        .as_ref()
        .unwrap()();
    pump_until(|| {
        state
            .borrow()
            .collections
            .iter()
            .any(|row| row.id == bucket.id)
    });

    assert!(window_shortcut(&window, "<Alt>t"));
    let table = window.table().unwrap();
    let canvas = &table.page.canvas;
    let surface = table.page.widget();
    pump_until(|| canvas.width() > 900 && canvas.camera().is_some_and(|c| c != Camera::default()));
    let first = file("arrived-one.png", 2);
    let second = file("arrived-two.png", 3);
    let arriving = [first.clone(), second.clone()];
    table.page.push_arrived(
        arriving
            .iter()
            .map(|path| (path.clone(), CardMeta::default()))
            .collect(),
    );
    let tray = find_widgets::<gtk4::Box>(surface.upcast_ref())
        .into_iter()
        .find(|w| w.has_css_class("sharpr-arrived"))
        .unwrap();
    let hud = find_widgets::<gtk4::Box>(surface.upcast_ref())
        .into_iter()
        .find(|w| w.has_css_class("sharpr-peek-hud"))
        .unwrap();
    let button = |within: &gtk4::Widget, label: &str| {
        find_widgets::<gtk4::Button>(within)
            .into_iter()
            .find(|button| button.label().as_deref() == Some(label))
            .unwrap()
    };
    let row = |path: &Path| {
        find_widgets::<gtk4::Button>(tray.upcast_ref())
            .into_iter()
            .find(|button| button.tooltip_text().as_deref() == path.to_str())
            .unwrap()
    };
    let key = |key, modifiers| window.handle_mode_key(key, modifiers);
    let stop = |keyval, modifiers| assert_eq!(key(keyval, modifiers), glib::Propagation::Stop);
    let focus = || gtk4::prelude::GtkWindowExt::focus(&window);
    let none = gdk4::ModifierType::empty();
    let ctrl = gdk4::ModifierType::CONTROL_MASK;
    let shift = gdk4::ModifierType::SHIFT_MASK;
    stop(gdk4::Key::m, none);
    pump_until(|| tray.width() > 0);
    let bounds = tray.compute_bounds(canvas).unwrap();
    let tray_rect = Rect::new(
        bounds.x().into(),
        bounds.y().into(),
        bounds.width().into(),
        bounds.height().into(),
    );
    let map = Rect::new(
        f64::from(canvas.width()) - 170.0,
        f64::from(canvas.height()) - 112.0,
        158.0,
        100.0,
    );
    let status = Rect::new(12.0, f64::from(canvas.height()) - 34.0, 300.0, 34.0);
    assert_eq!(tray_rect.y, 12.0);
    assert!(!tray_rect.intersects(&map) && !tray_rect.intersects(&status));

    let captures = root.with_extension("captures");
    std::fs::create_dir_all(&captures).unwrap();
    let caption = find_widgets::<gtk4::Label>(hud.upcast_ref())
        .into_iter()
        .find(|label| label.has_css_class("sharpr-peek-caption"))
        .unwrap();
    row(&first).emit_clicked();
    assert!(canvas.peek_open() && !tray.is_visible() && hud.is_visible());
    pump_until(|| canvas.peek_ready() && hud.width() > 0);
    assert_eq!(caption.text().as_str(), "arrived-one.png · 960×540");
    let prev = button(hud.upcast_ref(), "‹");
    let next = button(hud.upcast_ref(), "›");
    let fit = button(hud.upcast_ref(), "Fit");
    let zoom = button(hud.upcast_ref(), "200%");
    assert!(!prev.is_sensitive() && next.is_sensitive() && fit.has_css_class("active-zoom"));
    let control = zoom.compute_bounds(surface).unwrap();
    let picked = surface
        .pick(
            f64::from(control.x() + control.width() / 2.0),
            f64::from(control.y() + control.height() / 2.0),
            gtk4::PickFlags::DEFAULT,
        )
        .unwrap();
    assert!(picked == *zoom.upcast_ref::<gtk4::Widget>() || picked.is_ancestor(&zoom));
    let hud_bounds = hud.compute_bounds(surface).unwrap();
    assert_eq!(
        surface
            .pick(
                f64::from(hud_bounds.x() + 2.0),
                f64::from((hud_bounds.y() - 12.0).max(2.0)),
                gtk4::PickFlags::DEFAULT
            )
            .as_ref(),
        Some(canvas.upcast_ref::<gtk4::Widget>()),
        "the peek canvas outside the HUD bar stays targetable"
    );
    stop(gdk4::Key::Left, none);
    assert_eq!(caption.text().as_str(), "arrived-one.png · 960×540");
    next.emit_clicked();
    pump_until(|| canvas.peek_ready());
    assert_eq!(caption.text().as_str(), "arrived-two.png · 960×540");
    assert!(prev.is_sensitive() && !next.is_sensitive());
    stop(gdk4::Key::Left, none);
    pump_until(|| canvas.peek_ready());
    assert_eq!(caption.text().as_str(), "arrived-one.png · 960×540");

    assert!(zoom.grab_focus());
    assert_eq!(key(gdk4::Key::space, none), glib::Propagation::Proceed);
    assert_eq!(key(gdk4::Key::Return, none), glib::Propagation::Proceed);
    zoom.emit_clicked();
    assert!(canvas.peek_open() && zoom.has_css_class("active-zoom"));
    assert_eq!(key(gdk4::Key::Tab, none), glib::Propagation::Proceed);
    assert!(window.child_focus(gtk4::DirectionType::TabForward));
    assert_ne!(focus().as_ref(), Some(zoom.upcast_ref()));
    assert_eq!(
        key(gdk4::Key::ISO_Left_Tab, shift),
        glib::Propagation::Proceed
    );
    assert!(window.child_focus(gtk4::DirectionType::TabBackward));
    assert_eq!(focus().as_ref(), Some(zoom.upcast_ref()));
    let mut reached_header = false;
    for _ in 0..28 {
        window.child_focus(gtk4::DirectionType::TabForward);
        if window.mode_bar_has_focus() {
            reached_header = true;
            break;
        }
    }
    assert!(reached_header);
    assert_eq!(key(gdk4::Key::space, none), glib::Propagation::Proceed);
    assert!(canvas.peek_open());
    stop(gdk4::Key::Escape, none);
    assert!(!canvas.peek_open() && !hud.is_visible() && tray.is_visible());
    assert_eq!(focus().as_ref(), Some(canvas.upcast_ref()));

    let click = |button: u32, (x, y): (f64, f64)| {
        let controllers = canvas.observe_controllers();
        let click = (0..controllers.n_items())
            .filter_map(|i| controllers.item(i).and_downcast::<gtk4::GestureClick>())
            .find(|click| {
                click.button() == button
                    && click.propagation_phase() == gtk4::PropagationPhase::Capture
            })
            .unwrap();
        click.emit_by_name::<()>("pressed", &[&1i32, &x, &y]);
    };
    let open_menu = || {
        find_widgets::<gtk4::PopoverMenu>(canvas.upcast_ref())
            .into_iter()
            .find(|menu| menu.is_visible())
            .unwrap()
    };
    let labels = |menu: &gtk4::PopoverMenu| {
        menu_rows(&menu.menu_model().unwrap())
            .into_iter()
            .map(|(label, _)| label)
            .collect::<Vec<_>>()
    };
    let id_of = |path: &Path| canvas.snapshot(|b, _| b.id_for(path).unwrap()).unwrap();
    let (a_id, b_id) = (id_of(&a), id_of(&b));
    canvas.set_camera(Camera::default());
    let position = |board: &mut crate::table::board::Board, id, x, y| {
        let r = board.card(id).rect;
        board.move_cards(&[id], x - r.x, y - r.y);
    };
    canvas.with_board(|board| {
        position(board, a_id, 80.0, 390.0);
        position(board, b_id, 320.0, 390.0);
    });
    canvas.select_paths(std::slice::from_ref(&a), Some(&a));
    stop(gdk4::Key::Right, shift);
    assert_eq!(canvas.focused_path().as_deref(), Some(b.as_path()));
    // Selection order follows card ids, which follow arrival order.
    let mut selected = canvas.selection();
    selected.sort();
    assert_eq!(selected, [a.clone(), b.clone()]);
    click(3, (6.0, 6.0));
    let empty = open_menu();
    assert_eq!(
        labels(&empty),
        [
            "Fit All",
            "Tidy",
            "Auto-Group Loose Cards",
            "Place Arrived (2)",
            "Map",
            "Done"
        ]
    );
    assert_eq!(
        canvas.selection().len(),
        2,
        "opening the canvas menu preserves the selection"
    );
    empty.popdown();
    drain_main_loop();

    let place = button(tray.upcast_ref(), "Place as Pile (2)");
    assert!(place.grab_focus());
    place.emit_clicked();
    assert!(!tray.is_visible() && table.page.arrived_count() == 0);
    assert_eq!(focus().as_ref(), Some(canvas.upcast_ref()));
    let pile = canvas.focused_pile().unwrap();
    let (first_id, second_id) = (id_of(&first), id_of(&second));
    let state_of = || {
        canvas
            .snapshot(|board, _| (board.len(), board.pile(pile).map(|p| p.members.clone())))
            .unwrap()
    };
    assert_eq!(state_of(), (4, Some(vec![first_id, second_id])));
    stop(gdk4::Key::z, ctrl);
    assert_eq!(state_of(), (4, None));
    stop(gdk4::Key::Z, ctrl | shift);
    assert_eq!(state_of(), (4, Some(vec![first_id, second_id])));

    canvas.select_paths(std::slice::from_ref(&first), Some(&first));
    assert_eq!(canvas.focused_pile(), None);
    stop(gdk4::Key::b, ctrl);
    let picker = find_widgets::<gtk4::Popover>(canvas.upcast_ref())
        .into_iter()
        .find(|p| p.has_css_class("sharpr-picker"))
        .unwrap();
    assert!(!picker.has_css_class("sharpr-save-pile"));
    find_widgets::<gtk4::CheckButton>(picker.upcast_ref())[0].set_active(true);
    button(picker.upcast_ref(), "Add").emit_clicked();
    pump_until(|| {
        index
            .bucket_members(&[bucket.id])
            .unwrap()
            .iter()
            .any(|member| member.last_path == first)
    });
    let picked = index.bucket_members(&[bucket.id]).unwrap();
    assert_eq!(picked.len(), 1);
    assert_eq!(picked[0].last_path, first);
    drain_main_loop();

    stop(gdk4::Key::Up, none);
    assert_eq!(
        canvas.focused_pile(),
        Some(pile),
        "Up from the card reaches its pile header"
    );
    stop(gdk4::Key::Delete, none);
    assert_eq!(
        canvas.status_text().as_deref(),
        Some("Delete trashes cards · Shift+G explodes the pile")
    );
    assert_eq!(state_of(), (4, Some(vec![first_id, second_id])));

    stop(gdk4::Key::c, none);
    let head = |camera: Camera| {
        canvas
            .snapshot(|board, _| {
                let r = board.pile(pile).unwrap().frame;
                camera.rect_to_screen(&Rect::new(r.x, r.y, r.w, PILE_HEAD_H))
            })
            .unwrap()
    };
    let rect = head(canvas.camera().unwrap());
    canvas.with_board(|board| {
        let r = board.card(a_id).rect;
        position(board, a_id, rect.center().0 - r.w / 2.0, 395.0);
    });
    canvas.select_paths(std::slice::from_ref(&a), Some(&a));
    stop(gdk4::Key::Up, none);
    assert_eq!(
        canvas.focused_pile(),
        Some(pile),
        "a folded pile is reachable from a loose card"
    );
    stop(gdk4::Key::F10, shift);
    let menu = open_menu();
    assert_eq!(
        labels(&menu),
        [
            "Zoom to Pile",
            "Unfold",
            "Rename Pile…",
            "Compare Pile (2)",
            "Save Pile as Bucket…",
            "Explode Pile"
        ]
    );
    let (pointing, anchor) = menu.pointing_to();
    let rect = head(canvas.camera().unwrap());
    assert!(pointing && (f64::from(anchor.x()) - rect.x).abs() <= 1.0 && anchor.width() > 1);
    menu.popdown();
    drain_main_loop();

    let rect = head(canvas.camera().unwrap());
    let at = (rect.right() - 14.0, rect.center().1);
    assert_eq!(canvas.focus_at(at), Hit::Pile(pile));
    let dots = canvas.pile_menu_at(at).unwrap();
    click(1, at);
    let menu = open_menu();
    assert_eq!(menu.pointing_to(), (true, dots));
    assert!(labels(&menu).contains(&"Unfold".into()));
    menu.popdown();
    drain_main_loop();

    stop(gdk4::Key::b, ctrl);
    let save = find_widgets::<gtk4::Popover>(canvas.upcast_ref())
        .into_iter()
        .find(|p| p.has_css_class("sharpr-save-pile"))
        .unwrap();
    find_widgets::<gtk4::Entry>(save.upcast_ref())[0].set_text("Entire pile");
    button(save.upcast_ref(), "Save Bucket").emit_clicked();
    pump_until(|| {
        index
            .list_collections()
            .unwrap()
            .iter()
            .any(|bucket| bucket.name == "Entire pile")
    });
    let whole = index
        .list_collections()
        .unwrap()
        .into_iter()
        .find(|bucket| bucket.name == "Entire pile")
        .unwrap();
    let members: HashSet<_> = index
        .bucket_members(&[whole.id])
        .unwrap()
        .into_iter()
        .map(|member| member.last_path)
        .collect();
    assert_eq!(members, arriving.into_iter().collect());

    let waiting = file("waiting.png", 4);
    table
        .page
        .push_arrived(vec![(waiting.clone(), CardMeta::default())]);
    assert!(!button(tray.upcast_ref(), "Place as Pile (1)").is_visible());
    for (width, height) in [(1024, 600), (1920, 1080)] {
        window.set_default_size(width, height);
        pump_until(|| window.width() == width && window.height() == height);
        for contrast in [false, true] {
            if contrast {
                window.add_css_class(crate::ui::look::HIGH_CONTRAST_CLASS);
            } else {
                window.remove_css_class(crate::ui::look::HIGH_CONTRAST_CLASS);
            }
            let name = format!(
                "{width}-{}",
                if contrast { "high-contrast" } else { "dark" }
            );
            settle(80);
            screenshot(&window, &captures.join(format!("{name}-table.png")));
            row(&waiting).emit_clicked();
            pump_until(|| canvas.peek_ready());
            assert!(!prev.is_sensitive() && !next.is_sensitive());
            settle(80);
            screenshot(&window, &captures.join(format!("{name}-peek.png")));
            let close = find_widgets::<gtk4::Button>(hud.upcast_ref())
                .into_iter()
                .find(|b| b.tooltip_text().as_deref() == Some("Close Peek (Esc)"))
                .unwrap();
            close.emit_clicked();
            assert!(tray.is_visible());
        }
    }
    row(&waiting).grab_focus();
    window.table_file_presence(&[waiting], false);
    assert_eq!(focus().as_ref(), Some(canvas.upcast_ref()));
    assert!(!tray.is_visible());
    window.close();
}

/// A window on a folder of `count` generated images, at 1024 × 600.
fn phase4_window(case: &str, count: usize) -> (PathBuf, SharprWindow) {
    phase4_window_with(case, count, |_| 0)
}

/// As `phase4_window`, with `prepare` adding files before the window opens.
fn phase4_window_with(
    case: &str,
    count: usize,
    prepare: impl FnOnce(&Path) -> usize,
) -> (PathBuf, SharprWindow) {
    let root = isolated_fixture(case);
    std::fs::create_dir_all(&root).unwrap();
    for i in 0..count {
        image::RgbImage::from_pixel(320, 180, image::Rgb([40 + 50 * i as u8, 90, 160]))
            .save(root.join(format!("{i}.png")))
            .unwrap();
    }
    let count = count + prepare(&root);
    gtk4::init().unwrap();
    crate::register_resources();
    gtk4::Settings::default()
        .unwrap()
        .set_gtk_interface_color_scheme(gtk4::InterfaceColorScheme::Dark);
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Keys", root.clone(), FolderMode::TopLevel)
        .unwrap();
    settings.set_active_library_last_folder(Some(root.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1024, 600);
    window.present();
    pump_until(|| {
        window.is_mapped() && window.app_state().borrow().library.image_count() as usize == count
    });
    (root, window)
}

/// Sharpr is dark only (D46, D58): asking for the desktop's (light)
/// scheme, or any other, still leaves it dark.
#[track_caller]
fn assert_dark() {
    let settings = gtk4::Settings::default().unwrap();
    assert_eq!(
        settings.gtk_interface_color_scheme(),
        gtk4::InterfaceColorScheme::Dark,
        "Sharpr stays dark under a light preference"
    );
}

fn focus_of(window: &SharprWindow) -> Option<gtk4::Widget> {
    gtk4::prelude::GtkWindowExt::focus(window)
}

/// The in-window sheet named `name` (D58), as a mapped `.sharpr-sheet`
/// card in the window's own host; never a separate window.
fn work_sheet(window: &SharprWindow, name: &str) -> Option<gtk4::Box> {
    let host = window.sheet_host()?;
    let card = host.card().filter(|_| host.name() == Some(name))?;
    assert!(card.has_css_class("sharpr-sheet"));
    assert_eq!(card.root(), Some(window.clone().upcast()));
    assert!(
        !gtk4::Window::list_toplevels()
            .into_iter()
            .filter_map(|w| w.downcast::<gtk4::Window>().ok())
            .any(|w| w.is_visible() && w.transient_for().as_ref() == Some(window.upcast_ref())),
        "Work forms are in the window, not a window of their own"
    );
    Some(card)
}

/// D58 Phase 4: Ctrl+? opens the Keys Sheet in the window, on the active
/// mode's sections; it fits 1024 × 600, keeps Tab inside, filters as you
/// type, blocks the window's shortcuts behind it, clears its filter on the
/// first Escape, closes on the second and gives the focus back.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn keys_sheet_follows_the_mode_filters_and_gives_focus_back() {
    let (root, window) = phase4_window("keys-sheet", 3);
    let app = window.application().unwrap();
    assert_eq!(
        app.accels_for_action("win.show-help-overlay"),
        ["<Control>question"]
    );
    let host = window.sheet_host().unwrap();
    let filmstrip = window.imp().filmstrip.borrow().clone().unwrap();
    let list = filmstrip.imp().list_view.clone();
    list.grab_focus();
    pump_until(|| {
        focus_of(&window)
            .is_some_and(|f| f == *list.upcast_ref::<gtk4::Widget>() || f.is_ancestor(&list))
    });
    let opener = focus_of(&window).unwrap();
    let open_keys = || {
        gtk4::prelude::WidgetExt::activate_action(&window, "win.show-help-overlay", None).unwrap();
        pump_until(|| host.card().is_some_and(|card| card.is_mapped()));
        host.card().unwrap()
    };
    let card = open_keys();
    assert_eq!(host.name(), Some(crate::ui::keys_sheet::NAME));
    assert!(window.has_modal_sheet() && !window.browse_live());
    assert_eq!(app.windows().len(), 1);
    let groups = crate::ui::keys_sheet::shown_groups(card.upcast_ref());
    assert_eq!(&groups[..3], ["MODES", "BROWSE", "EDIT BENCH"]);
    assert_eq!(groups.len(), crate::ui::keys::Group::ALL.len());
    let all_rows = crate::ui::keys_sheet::shown_rows(card.upcast_ref());
    assert_eq!(all_rows, crate::ui::keys::KEYS.len());
    let filter = find_widgets::<gtk4::Entry>(card.upcast_ref()).remove(0);
    pump_until(|| focus_of(&window).is_some_and(|f| f.is_ancestor(&filter)));
    // No Mac control glyph anywhere on the sheet.
    for label in find_widgets::<gtk4::Label>(card.upcast_ref()) {
        assert!(!label.text().contains('⌃'), "{}", label.text());
    }
    assert!(find_widgets::<gtk4::Label>(card.upcast_ref())
        .iter()
        .any(|l| l.text() == crate::ui::keys::UNDO_NOTE));

    // It fits at 1024 × 600: the card and every label sit inside the window.
    settle(200);
    let inside = |widget: &gtk4::Widget, within: &gtk4::Widget| {
        let Some(bounds) = widget.compute_bounds(within) else {
            return true;
        };
        bounds.x() >= -0.5
            && bounds.y() >= -0.5
            && bounds.x() + bounds.width() <= within.width() as f32 + 0.5
    };
    assert!(inside(card.upcast_ref(), window.upcast_ref()));
    let card_bounds = card.compute_bounds(&window).unwrap();
    assert!(card_bounds.y() + card_bounds.height() <= 600.5);
    for label in find_widgets::<gtk4::Label>(card.upcast_ref()) {
        if label.is_mapped() {
            assert!(
                inside(label.upcast_ref(), card.upcast_ref()),
                "{}",
                label.text()
            );
        }
    }
    let scroll = find_widgets::<gtk4::ScrolledWindow>(card.upcast_ref()).remove(0);
    assert!(
        scroll.vadjustment().upper() > scroll.vadjustment().page_size(),
        "it scrolls"
    );
    let shots = root.parent().unwrap().join("keys-sheet");
    std::fs::create_dir_all(&shots).unwrap();
    for (width, height) in [(1024, 600), (1920, 1080)] {
        window.set_default_size(width, height);
        pump_until(|| window.width() == width && window.height() == height);
        for contrast in [false, true] {
            if contrast {
                window.add_css_class(crate::ui::look::HIGH_CONTRAST_CLASS);
            } else {
                window.remove_css_class(crate::ui::look::HIGH_CONTRAST_CLASS);
            }
            settle(150);
            let card = host.card().unwrap();
            assert!(inside(card.upcast_ref(), window.upcast_ref()));
            screenshot(
                &window,
                &shots.join(format!(
                    "{width}-{}-browse.png",
                    if contrast { "high-contrast" } else { "dark" }
                )),
            );
        }
    }
    window.remove_css_class(crate::ui::look::HIGH_CONTRAST_CLASS);
    window.set_default_size(1024, 600);
    pump_until(|| window.width() == 1024 && window.height() == 600);
    // Crossing a breakpoint unmaps the content for a frame; the card takes
    // the focus back when it shows again.
    pump_until(|| card.is_mapped() && focus_of(&window).is_some_and(|f| f.is_ancestor(&card)));

    // Tab stays inside the card.
    for step in 0..30 {
        let before = focus_of(&window).map(|f| f.type_().name().to_string());
        window.emit_move_focus(gtk4::DirectionType::TabForward);
        let focus =
            focus_of(&window).unwrap_or_else(|| panic!("Tab {step} from {before:?} left no focus"));
        assert!(focus.is_ancestor(&card) || focus == *card.upcast_ref::<gtk4::Widget>());
    }
    // A pane taking the focus back on idle is pulled back in.
    list.grab_focus();
    pump_until(|| focus_of(&window).is_some_and(|f| f.is_ancestor(&card)));

    // The window's shortcuts never act behind the sheet.
    let first = root.join("0.png");
    assert!(!window_shortcut(&window, "Delete"));
    assert!(!window_shortcut(&window, "<Control>a"));
    assert_eq!(
        host.handle_key(gdk4::Key::F9, gdk4::ModifierType::empty()),
        glib::Propagation::Stop
    );
    assert_eq!(
        window.handle_mode_key(gdk4::Key::Delete, gdk4::ModifierType::empty()),
        glib::Propagation::Proceed
    );
    settle(200);
    assert!(first.is_file());

    // Typing filters across label, key and group.
    filter.set_text("peek");
    let groups = crate::ui::keys_sheet::shown_groups(card.upcast_ref());
    assert!(
        groups.contains(&"PEEK".to_string()) && groups.len() <= 3,
        "{groups:?}"
    );
    filter.set_text("ctrl+shift+w");
    assert_eq!(crate::ui::keys_sheet::shown_rows(card.upcast_ref()), 1);
    filter.set_text("zzqx");
    assert_eq!(crate::ui::keys_sheet::shown_rows(card.upcast_ref()), 0);
    assert!(find_widgets::<gtk4::Label>(card.upcast_ref())
        .iter()
        .any(|l| l.is_visible() && l.text() == "No keys match “zzqx”"));
    // Typing on a button goes to the filter.
    filter.set_text("");
    let close = find_widgets::<gtk4::Button>(card.upcast_ref())
        .into_iter()
        .find(|b| button_text(b) == "Close")
        .unwrap();
    close.grab_focus();
    assert_eq!(
        host.handle_key(gdk4::Key::t, gdk4::ModifierType::empty()),
        glib::Propagation::Stop
    );
    assert_eq!(filter.text(), "t");
    // Escape clears the filter first, then closes and gives focus back.
    assert_eq!(
        host.handle_key(gdk4::Key::Escape, gdk4::ModifierType::empty()),
        glib::Propagation::Stop
    );
    assert!(host.is_open() && filter.text().is_empty());
    assert_eq!(
        crate::ui::keys_sheet::shown_rows(card.upcast_ref()),
        all_rows
    );
    host.handle_key(gdk4::Key::Escape, gdk4::ModifierType::empty());
    assert!(!host.is_open() && !window.has_modal_sheet());
    assert_eq!(focus_of(&window).as_ref(), Some(&opener));
    assert!(window.browse_live());

    // Ctrl+? toggles; the backdrop closes it too.
    open_keys();
    gtk4::prelude::WidgetExt::activate_action(&window, "win.show-help-overlay", None).unwrap();
    assert!(!host.is_open());

    // In Table, Table and Peek come first.
    window.enter_table(None);
    pump_until(|| window.table_active());
    let card = open_keys();
    assert_eq!(
        &crate::ui::keys_sheet::shown_groups(card.upcast_ref())[..2],
        ["TABLE", "PEEK"]
    );
    assert_eq!(
        window.handle_mode_key(gdk4::Key::Escape, gdk4::ModifierType::empty()),
        glib::Propagation::Proceed,
        "Table's Escape waits behind the sheet"
    );
    assert!(window.table_active());
    settle(150);
    screenshot(&window, &shots.join("1024-dark-table.png"));
    window.close_sheet();
    window.exit_table();
    pump_until(|| !window.table_active());

    // In Compare, Compare comes first.
    list.grab_focus();
    settle(100);
    assert!(window_shortcut(&window, "<Control>a"));
    assert!(window_shortcut(&window, "<Control><Shift>c"));
    pump_until(|| is_comparing(window.upcast_ref()));
    let card = open_keys();
    assert_eq!(
        crate::ui::keys_sheet::shown_groups(card.upcast_ref())[0],
        "COMPARE"
    );
    window.close_sheet();
    window.imp().compare_page.borrow().as_ref().unwrap().close();
    pump_until(|| !is_comparing(window.upcast_ref()));
    window.close();
}

/// Every shortcut the window and its panes register is in `keys.rs`, and
/// every application accelerator too.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn keys_rs_covers_every_registered_shortcut() {
    let (_root, window) = phase4_window("keys-coverage", 1);
    let normal = |trigger: &str| {
        gtk4::ShortcutTrigger::parse_string(trigger)
            .unwrap_or_else(|| panic!("{trigger} parses"))
            .to_str()
            .to_string()
    };
    let declared: HashSet<String> = crate::ui::keys::KEYS
        .iter()
        .flat_map(|key| key.trigger.split('|'))
        .map(normal)
        .collect();
    let mut registered = HashSet::new();
    let mut origin = HashMap::new();
    let mut widgets: Vec<gtk4::Widget> = vec![window.clone().upcast()];
    widgets.push(window.imp_viewer().unwrap().upcast());
    widgets.push(window.imp().filmstrip.borrow().clone().unwrap().upcast());
    for widget in widgets {
        let controllers = widget.observe_controllers();
        for i in 0..controllers.n_items() {
            let Some(controller) = controllers
                .item(i)
                .and_downcast::<gtk4::ShortcutController>()
            else {
                continue;
            };
            // Sharpr names its own; the toolkit's are not Sharpr's keys.
            if !controller
                .name()
                .is_some_and(|name| name.starts_with("sharpr-"))
            {
                continue;
            }
            for j in 0..controller.n_items() {
                let shortcut = controller.item(j).and_downcast::<gtk4::Shortcut>().unwrap();
                if let Some(trigger) = shortcut.trigger() {
                    for part in trigger.to_str().split('|') {
                        registered.insert(normal(part));
                        origin.insert(
                            normal(part),
                            format!("{} {:?}", widget.type_().name(), controller.name()),
                        );
                    }
                }
            }
        }
    }
    let app = window.application().unwrap();
    for action in app.list_action_descriptions() {
        for accel in app.accels_for_action(&action) {
            registered.insert(normal(&accel));
            origin.insert(normal(&accel), action.to_string());
        }
    }
    assert!(registered.len() > 20, "{registered:?}");
    let mut missing: Vec<_> = registered
        .difference(&declared)
        .map(|trigger| format!("{trigger} from {}", origin[trigger]))
        .collect();
    missing.sort();
    assert!(missing.is_empty(), "not in keys.rs: {missing:?}");
    window.close();
}

/// The User Guide's tables wrap inside the sheet at 1024 × 600 and the
/// guide describes the shipped app (Linux, Table, Peek, Workbenches).
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn user_guide_tables_wrap_at_minimum_size() {
    let (root, window) = phase4_window("guide", 1);
    crate::ui::help_window::show_help_window(&window);
    pump_until(|| active_sheet(&window).is_some_and(|d| d.is_mapped()));
    settle(300);
    let dialog = active_sheet(&window).unwrap();
    let scroll = find_widgets::<gtk4::ScrolledWindow>(dialog.upcast_ref())
        .into_iter()
        .find(|s| s.is_mapped())
        .unwrap();
    let grids: Vec<gtk4::Grid> = find_widgets::<gtk4::Grid>(dialog.upcast_ref())
        .into_iter()
        .filter(|g| g.has_css_class("sharpr-manual-table"))
        .collect();
    assert!(!grids.is_empty());
    let width = scroll.width() as f32;
    let mut wrapped = false;
    for grid in &grids {
        for label in find_widgets::<gtk4::Label>(grid.upcast_ref()) {
            assert!(label.wraps());
            let bounds = label.compute_bounds(&scroll).unwrap();
            assert!(
                bounds.x() + bounds.width() <= width + 0.5,
                "{} ends at {} of {width}",
                label.text(),
                bounds.x() + bounds.width()
            );
            wrapped |= label.layout().line_count() > 1;
        }
    }
    assert!(wrapped, "a long cell wraps at this width");
    let text: String = find_widgets::<gtk4::Label>(dialog.upcast_ref())
        .iter()
        .map(|l| l.text().to_string())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("for Linux") && !text.contains("GNOME"));
    for heading in ["Edit Bench", "Table Mode", "Peek", "Replace Originals"] {
        assert!(text.lines().any(|line| line == heading), "{heading}");
    }
    screenshot(&window, &root.parent().unwrap().join("guide-1024.png"));
    close_active_sheets(&window);
    window.close();
}

/// The receipt line: Send to Work into one Workbench offers Open and Undo;
/// Ctrl+Shift+O opens it and keeps Undo; Ctrl+Z in Browse undoes the
/// receipt on screen and nothing once it is gone.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn receipt_line_open_undo_and_browse_ctrl_z() {
    let root = isolated_fixture("receipt-line");
    let origin = root.join("Wallpapers");
    let work = root.join("Work");
    std::fs::create_dir_all(&origin).unwrap();
    let a = origin.join("Vestrahorn.png");
    let b = origin.join("Skogafoss.png");
    for (path, shade) in [(&a, 40u8), (&b, 160)] {
        image::RgbImage::from_pixel(160, 90, image::Rgb([shade, 60, 40]))
            .save(path)
            .unwrap();
    }
    gtk4::init().unwrap();
    crate::register_resources();
    gtk4::Settings::default()
        .unwrap()
        .set_gtk_interface_color_scheme(gtk4::InterfaceColorScheme::Dark);
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Receipts", root.clone(), FolderMode::DrillDown)
        .unwrap();
    settings.set_workbench_root(&work).unwrap();
    settings.set_active_library_last_folder(Some(origin.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1024, 600);
    window.present();
    pump_until(|| window.is_mapped() && window.app_state().borrow().library.image_count() == 2);
    let line = window.receipt_line().unwrap();
    let texts = || line.buttons().iter().map(button_text).collect::<Vec<_>>();
    let list = window
        .imp()
        .filmstrip
        .borrow()
        .clone()
        .unwrap()
        .imp()
        .list_view
        .clone();

    window.send_to_work(
        vec![a.clone()],
        window.workbench_scope(),
        crate::workbench::Destination::New("Vestrahorn".into()),
    );
    let placed = work.join("Vestrahorn/originals/Vestrahorn.png");
    pump_until(|| placed.is_file() && texts() == ["Open", "Undo"]);
    let shown = line.shown().unwrap();
    assert_eq!(shown.title(), "Moved 1 file to Vestrahorn");
    assert!(line.countdown().starts_with('·') && line.countdown().ends_with('s'));
    assert!(line.widget().is_mapped());
    let caps: Vec<String> = find_widgets::<gtk4::Label>(line.widget().upcast_ref())
        .iter()
        .filter(|l| l.has_css_class("sharpr-keycap"))
        .map(|l| l.text().to_string())
        .collect();
    assert_eq!(caps, ["Ctrl+⇧O", "Ctrl+Z"]);
    // Inside the viewer, at its foot, at 1024 × 600.
    settle(150);
    let strip = window.imp().filmstrip.borrow().clone().unwrap();
    let strip = strip.compute_bounds(&window).unwrap();
    let bar = line.widget().compute_bounds(&window).unwrap();
    assert!(
        bar.x() >= strip.x() + strip.width() - 0.5,
        "over the viewer, not the filmstrip: {bar:?} {strip:?}"
    );
    assert!(bar.x() + bar.width() <= 1024.5 && bar.y() + bar.height() <= 600.5);
    let shots = root.parent().unwrap().join("receipt-line");
    std::fs::create_dir_all(&shots).unwrap();
    for contrast in [false, true] {
        if contrast {
            window.add_css_class(crate::ui::look::HIGH_CONTRAST_CLASS);
        } else {
            window.remove_css_class(crate::ui::look::HIGH_CONTRAST_CLASS);
        }
        settle(120);
        screenshot(
            &window,
            &shots.join(format!("1024-{}.png", if contrast { "hc" } else { "dark" })),
        );
    }
    window.remove_css_class(crate::ui::look::HIGH_CONTRAST_CLASS);

    // Ctrl+Shift+O opens that Workbench, and the receipt keeps its Undo.
    list.grab_focus();
    assert!(window_shortcut(&window, "<Control><Shift>o"));
    pump_until(|| matches!(window.imp().state.borrow().scope, ViewScope::Workbench(_)));
    assert!(shown.is_live());
    // A text field keeps Ctrl+Z.
    window.show_inline_search();
    window
        .imp()
        .inline_search_entry
        .borrow()
        .as_ref()
        .unwrap()
        .grab_focus();
    settle(100);
    assert!(!window_shortcut(&window, "<Control>z"));
    assert!(placed.is_file());
    window.close_browse_search();
    list.grab_focus();
    settle(100);
    // Ctrl+Z in Browse undoes the receipt on screen.
    assert!(window_shortcut(&window, "<Control>z"));
    pump_until(|| a.is_file() && !placed.exists());
    assert!(!shown.is_live());

    // The Edit Bench is the usual place.
    pump_until(|| {
        line.shown()
            .is_some_and(|r| r.title().starts_with("Returned"))
    });
    window.send_to_work(
        vec![a.clone(), b.clone()],
        window.workbench_scope(),
        crate::workbench::Destination::EditBench,
    );
    pump_until(|| !a.exists() && !b.exists() && texts() == ["Open", "Undo"]);
    assert_eq!(line.shown().unwrap().title(), "Moved 2 files to Edit Bench");
    // Dismissed is gone: Ctrl+Z does nothing.
    let close = find_widgets::<gtk4::Button>(line.widget().upcast_ref())
        .into_iter()
        .find(|b| b.has_css_class("sharpr-receipt-close"))
        .unwrap();
    close.emit_clicked();
    list.grab_focus();
    settle(100);
    assert!(!window_shortcut(&window, "<Control>z"));
    settle(300);
    assert!(!a.exists() && !b.exists());

    // Expired is gone too.
    let undone = Rc::new(Cell::new(false));
    let receipt = crate::ui::receipt::Receipt::new("Short");
    receipt.set_timeout(1);
    {
        let undone = undone.clone();
        receipt.add_action(
            "Undo",
            Some(crate::ui::receipt::ReceiptKey::Undo),
            move || undone.set(true),
        );
    }
    window.add_receipt(receipt.clone());
    assert!(line.countdown() == "·1s");
    pump_until(|| !receipt.is_live());
    assert!(!line.shown().is_some_and(|shown| shown.title() == "Short"));
    assert!(!window_shortcut(&window, "<Control>z"));
    assert!(!undone.get());
    window.close();
}

/// Export's progress receipt goes when the worker exits without a report,
/// and its updater stops.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn export_progress_receipt_ends_when_the_worker_vanishes() {
    use std::sync::atomic::Ordering;
    let (root, window) = phase4_window("export-vanish", 2);
    let line = window.receipt_line().unwrap();
    let out = root.parent().unwrap().join("export-vanish-out");
    std::fs::create_dir_all(&out).unwrap();
    let options = crate::export::batch::ExportOptions {
        format: crate::export::OutputFormat::Png,
        destination: out.clone(),
        lossless: true,
        quality: 90,
        fit: None,
    };
    super::EXPORT_WORKER_VANISHES.store(true, Ordering::Relaxed);
    window.start_export(
        vec![root.join("0.png"), root.join("1.png")],
        options.clone(),
    );
    let progress = line.shown().unwrap();
    assert!(progress.title().starts_with("Exporting 2 images"));
    assert_eq!(
        line.buttons().iter().map(button_text).collect::<Vec<_>>(),
        ["Cancel"]
    );
    pump_until(|| !progress.is_live());
    super::EXPORT_WORKER_VANISHES.store(false, Ordering::Relaxed);
    let shown = line.shown().unwrap();
    assert!(
        shown.title().starts_with("Export stopped unexpectedly"),
        "{}",
        shown.title()
    );
    assert!(line.buttons().is_empty());
    // A healthy export still counts and finishes.
    window.start_export(vec![root.join("0.png")], options);
    pump_until(|| {
        line.shown()
            .is_some_and(|r| r.title().starts_with("Exported 1 image"))
    });
    assert_eq!(std::fs::read_dir(&out).unwrap().count(), 1);
    window.close();
}

/// Find Copies' trash offers the filmstrip's Undo, and both keep a kept
/// Table board's cards in step.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn find_copies_trash_undo_restores_files_and_table_cards() {
    let (root, window) = phase4_window_with("copies-undo", 1, |root| {
        std::fs::copy(root.join("0.png"), root.join("0 copy.png")).unwrap();
        1
    });
    let keep = root.join("0.png");
    let copy = root.join("0 copy.png");
    let bytes = std::fs::read(&copy).unwrap();
    window.enter_table(None);
    pump_until(|| window.table_active());
    window.exit_table();
    pump_until(|| !window.table_active());
    assert_eq!(window.retained_card_live(&copy), Some(true));

    let stamp = |path: &Path| {
        (
            path.to_path_buf(),
            crate::fingerprint::file_stamp(&std::fs::metadata(path).unwrap()),
        )
    };
    window.trash_copies(vec![crate::copies::TrashGroup {
        extras: vec![stamp(&copy)],
        kept: vec![stamp(&keep)],
    }]);
    let line = window.receipt_line().unwrap();
    pump_until(|| !copy.exists() && line.buttons().iter().any(|b| button_text(b) == "Undo"));
    assert_eq!(window.retained_card_live(&copy), Some(false));
    assert!(line
        .shown()
        .unwrap()
        .title()
        .starts_with("Moved 1 file to the trash"));
    line.buttons()
        .into_iter()
        .find(|b| button_text(b) == "Undo")
        .unwrap()
        .emit_clicked();
    pump_until(|| copy.is_file() && window.retained_card_live(&copy) == Some(true));
    assert_eq!(std::fs::read(&copy).unwrap(), bytes);
    assert!(keep.is_file());
    window.close();
}

/// Delivers a plain key to the window's capture-phase Browse Escape
/// controller, as GTK does before any widget around the focus sees it.
fn browse_escape_key(window: &SharprWindow) -> bool {
    use glib::translate::IntoGlib;
    let controllers = window.observe_controllers();
    let controller = (0..controllers.n_items())
        .filter_map(|i| {
            controllers
                .item(i)
                .and_downcast::<gtk4::EventControllerKey>()
        })
        .find(|c| c.name().as_deref() == Some("sharpr-browse-escape"))
        .expect("the Browse Escape controller is installed");
    assert_eq!(
        controller.propagation_phase(),
        gtk4::PropagationPhase::Capture
    );
    controller.emit_by_name::<bool>(
        "key-pressed",
        &[
            &gdk4::Key::Escape.into_glib(),
            &0u32,
            &gdk4::ModifierType::empty(),
        ],
    )
}

/// Average luminance (0–1) of a rendered widget's pixels in `area`
/// (x, y, w, h as fractions of its size).
fn rendered_luminance(
    window: &SharprWindow,
    widget: &gtk4::Widget,
    area: (f64, f64, f64, f64),
) -> f64 {
    let node = render_node(widget).expect("a frame");
    let texture = window.renderer().unwrap().render_texture(&node, None);
    let (w, h) = (texture.width() as usize, texture.height() as usize);
    let mut data = vec![0u8; w * h * 4];
    texture.download(&mut data, w * 4);
    let (x0, y0) = ((area.0 * w as f64) as usize, (area.1 * h as f64) as usize);
    let (x1, y1) = (
        ((area.0 + area.2) * w as f64) as usize,
        ((area.1 + area.3) * h as f64) as usize,
    );
    let mut sum = 0.0_f64;
    let mut count = 0.0_f64;
    for y in y0..y1.min(h) {
        for x in x0..x1.min(w) {
            let p = &data[(y * w + x) * 4..][..4];
            // Premultiplied B, G, R, A.
            sum += (0.0722 * f64::from(p[0]) + 0.7152 * f64::from(p[1]) + 0.2126 * f64::from(p[2]))
                / 255.0;
            count += 1.0;
        }
    }
    sum / count.max(1.0)
}

/// D58 Phase 5: dark under a light desktop, the scope-aware search hint,
/// honest per-scope empty, loading and failure states, the Work section's
/// empty and unreadable lines, Browse Escape from the filmstrip ending Show
/// Similar after Info, and one set of Selection Strip buttons.
#[test]
#[ignore = "requires isolated GSettings/data directories and an off-screen GTK session"]
fn d58_phase5_states_hint_escape_strip_and_dark() {
    use crate::ui::filmstrip::EmptyState;
    let root = isolated_fixture("d58-phase5");
    let mountains = root.join("Mountains");
    let empty = root.join("Empty");
    let work = root.join("Work");
    for dir in [&mountains, &empty, &work] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let paths: Vec<PathBuf> = (0..3)
        .map(|i| {
            let path = mountains.join(format!("peak-{i}.png"));
            image::RgbImage::from_pixel(320, 180, image::Rgb([40 + 60 * i as u8, 90, 160]))
                .save(&path)
                .unwrap();
            path
        })
        .collect();
    gtk4::init().unwrap();
    crate::register_resources();
    // A light desktop preference before the window exists.
    let settings_gtk = gtk4::Settings::default().unwrap();
    settings_gtk.set_gtk_interface_color_scheme(gtk4::InterfaceColorScheme::Default);
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Phase 5", root.clone(), FolderMode::DrillDown)
        .unwrap();
    settings.set_workbench_root(&work).unwrap();
    settings.set_active_library_last_folder(Some(mountains.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.D58PhaseFiveTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1024, 600);
    window.present();
    let state = window.app_state();
    pump_until(|| {
        let state = state.borrow();
        window.is_mapped()
            && state.library.image_count() == 3
            && !state.bucket_migration_pending
            && state.scope == ViewScope::Folder(mountains.clone())
    });
    let filmstrip = window.imp().filmstrip.borrow().clone().unwrap();
    let viewer = window.imp_viewer().unwrap();
    let entry = window.imp().inline_search_entry.borrow().clone().unwrap();
    let captures = root.with_extension("captures");
    std::fs::create_dir_all(&captures).unwrap();

    // Dark only: the light desktop and a later light request both leave
    // Sharpr dark, and the top bar renders dark.
    assert_dark();
    settings_gtk.set_gtk_interface_color_scheme(gtk4::InterfaceColorScheme::Light);
    assert_dark();
    settle(200);
    let header = window.imp().presentation_header.borrow().clone().unwrap();
    let ink = rendered_luminance(&window, header.upcast_ref(), (0.0, 0.0, 1.0, 1.0));
    assert!(ink < 0.35, "the top bar renders dark, luminance {ink}");
    screenshot(&window, &captures.join("phase5-light-desktop-1024.png"));

    // The search hint names the scope, or the whole library when ticked.
    let placeholder = || entry.placeholder_text().unwrap_or_default().to_string();
    pump_until(|| placeholder() == "Search Mountains: describe, or 4k png 16:9…");
    let whole = window.imp().search_whole_library.borrow().clone().unwrap();
    window.show_inline_search();
    whole.set_active(true);
    assert_eq!(
        placeholder(),
        "Search whole library: describe, or 4k png 16:9…"
    );
    whole.set_active(false);
    assert_eq!(placeholder(), "Search Mountains: describe, or 4k png 16:9…");
    window.close_browse_search();
    pump_until(|| {
        let state = state.borrow();
        state.scope == ViewScope::Folder(mountains.clone()) && state.library.image_count() == 3
    });
    assert_eq!(
        search_controller::search_placeholder(Some("An exceptionally long folder name")),
        "Search An exceptiona…: describe, or 4k png 16:9…"
    );

    // The Edit Bench: one quiet line while it is empty, an error line when
    // Work can't be read (D65).
    let sends = || window.work_hint();
    let quiet = || Some(("Crop, export or upscale an image to start".into(), false));
    pump_until(|| sends() == quiet());
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&work, std::fs::Permissions::from_mode(0o000)).unwrap();
    window.refresh_workbenches();
    pump_until(|| {
        sends().is_some_and(|(text, error)| {
            error && text.starts_with("Edit Bench could not be read · ")
        })
    });
    std::fs::set_permissions(&work, std::fs::Permissions::from_mode(0o755)).unwrap();
    window.refresh_workbenches();
    let sidebar = window.imp().sidebar.borrow().clone().unwrap();
    let list = sidebar.imp().workbench_list.clone();
    pump_until(|| sends() == quiet() && list.row_at_index(0).is_some());
    assert!(list.row_at_index(1).is_none(), "one Edit Bench row");
    // The Edit Bench row lines its name up with folder rows: same triangle
    // slot, a 16 px glyph, 8 px apart.
    let work_row = list.row_at_index(0).unwrap();
    assert!(find_widgets::<gtk4::Image>(work_row.upcast_ref())
        .iter()
        .any(|image| image.icon_name().as_deref() == Some("sharpr-workbench-symbolic")));
    let headings: Vec<String> = find_widgets::<gtk4::Box>(sidebar.upcast_ref())
        .into_iter()
        .filter(|b| b.has_css_class("sharpr-section-heading"))
        .filter_map(|b| b.first_child().and_downcast::<gtk4::Label>())
        .map(|label| {
            assert!(!label.uses_markup(), "no bold markup on headings");
            label.text().to_string()
        })
        .collect();
    assert_eq!(headings, ["Folders", "Buckets"]);

    // An empty Edit Bench says so, a read failure says that instead.
    list.emit_by_name::<()>("row-activated", &[&work_row]);
    pump_until(|| {
        matches!(state.borrow().scope, ViewScope::Workbench(_))
            && !window.imp().workbenches.open_pending.get()
            && filmstrip.shows_empty_state()
    });
    assert_eq!(
        filmstrip.empty_state(),
        EmptyState::Empty {
            title: "The Edit Bench is empty · crop, export or upscale an image to start".into(),
            detail: None
        }
    );
    assert_eq!(
        placeholder(),
        "Search Edit Bench: describe, or 4k png 16:9…"
    );
    let bench = window.selected_workbench().unwrap().id;
    window
        .imp()
        .workbenches
        .open_error
        .replace(Some((bench, "Permission denied".into())));
    window.update_empty_title();
    assert_eq!(
        filmstrip.empty_state(),
        EmptyState::Failed {
            title: "Could not read Edit Bench".into(),
            detail: "Permission denied".into()
        }
    );
    window.imp().workbenches.open_error.replace(None);

    // An empty folder: loading, then empty, named.
    let open = window.imp().open_folder_cb.borrow().clone().unwrap();
    open(empty.clone());
    pump_until(|| {
        state.borrow().scope == ViewScope::Folder(empty.clone())
            && window.imp().folder_open_pending.get().is_none()
            && filmstrip.shows_empty_state()
    });
    assert_eq!(
        filmstrip.empty_state(),
        EmptyState::Empty {
            title: "No images in Empty".into(),
            detail: None
        }
    );

    // An empty bucket asks for a drag, never Ctrl+B; a failed read says so.
    let index = state.borrow().library_index.clone().unwrap();
    let library_id = state.borrow().settings.active_library_id.clone().unwrap();
    let bucket = index
        .create_collection(&library_id, None, "Keepers", &[], None, None)
        .unwrap();
    window
        .imp()
        .refresh_sidebar_collections_cb
        .borrow()
        .as_ref()
        .unwrap()();
    pump_until(|| {
        state
            .borrow()
            .collections
            .iter()
            .any(|row| row.id == bucket.id)
    });
    sidebar.emit_collection_selected(bucket.id);
    pump_until(|| {
        state.borrow().scope == ViewScope::Collection(bucket.id)
            && window.imp().bucket_open_pending.get().is_none()
            && filmstrip.shows_empty_state()
    });
    assert_eq!(
        filmstrip.empty_state(),
        EmptyState::Empty {
            title: "Keepers is empty · drag images here".into(),
            detail: None
        }
    );
    settle(100);
    screenshot(&window, &captures.join("phase5-empty-bucket-1024.png"));
    window
        .imp()
        .bucket_open_error
        .replace(Some((bucket.id, "database is locked".into())));
    window.update_empty_title();
    assert!(matches!(
        filmstrip.empty_state(),
        EmptyState::Failed { ref title, ref detail }
            if title == "Could not read Keepers" && detail == "database is locked"
    ));
    window.imp().bucket_open_error.replace(None);

    // Search: zero matches name the scope; without the visual index, the
    // state says so rather than "empty".
    open(mountains.clone());
    pump_until(|| {
        let state = state.borrow();
        state.scope == ViewScope::Folder(mountains.clone()) && state.library.image_count() == 3
    });
    window.show_inline_search();
    entry.set_text("-png ");
    pump_until(|| state.borrow().library.image_count() == 0 && filmstrip.shows_empty_state());
    assert!(matches!(
        filmstrip.empty_state(),
        EmptyState::Empty { ref title, .. } if title == "No matches in Mountains"
    ));
    if crate::visual_search::files::locate().is_err() {
        entry.set_text("zzqxv");
        pump_until(|| matches!(filmstrip.empty_state(), EmptyState::NoIndex { .. }));
        assert_eq!(filmstrip.empty_state().title(), "No matches in Mountains");
    }
    window.close_browse_search();
    pump_until(|| state.borrow().library.image_count() == 3);

    // Browse Escape with the filmstrip focused: Info first, then Show
    // Similar, then nothing more for Browse.
    window.show_similar(paths[0].clone());
    pump_until(|| window.browse_has_search() && window.imp().browse_snapshot.borrow().is_some());
    filmstrip.take_focus();
    pump_until(|| focus_of(&window).is_some_and(|f| f.is_ancestor(&filmstrip)));
    viewer.show_info();
    pump_until(|| viewer.imp().metadata_chip.is_info_open());
    assert!(browse_escape_key(&window));
    assert!(!viewer.imp().metadata_chip.is_info_open());
    assert!(window.browse_has_search(), "Info goes first");
    assert!(browse_escape_key(&window));
    assert!(!window.browse_has_search());
    pump_until(|| state.borrow().scope == ViewScope::Folder(mountains.clone()));
    assert!(!browse_escape_key(&window), "nothing left for Browse");

    // The Selection Strip: one Compare and one Esc button (no duplicate Table),
    // at any width; a search keeps an explicit selection.
    {
        let mut st = state.borrow_mut();
        let crate::ui::state::AppState {
            ref library,
            ref mut selection,
            ..
        } = *st;
        selection.set_explicit_paths(library, paths.iter().cloned());
    }
    filmstrip.refresh_multi_selection_visuals();
    let strip = filmstrip.selection_strip().unwrap();
    pump_until(|| strip.root.is_mapped() && strip.root.width() > 0);
    let names = |strip: &crate::ui::filmstrip::SelectionStrip| {
        find_widgets::<gtk4::Button>(strip.root.upcast_ref())
            .into_iter()
            .map(|button| button_text(&button))
            .collect::<Vec<_>>()
    };
    assert_eq!(names(&strip).len(), 2, "{:?}", names(&strip));
    let inner = window
        .imp()
        .presentation_inner_split
        .borrow()
        .clone()
        .unwrap();
    settle(100);
    screenshot(&window, &captures.join("phase5-strip-1024.png"));
    let normal = (strip.shows_keycaps(), strip.count_text());
    let (min, max) = (inner.min_sidebar_width(), inner.max_sidebar_width());
    inner.set_min_sidebar_width(110.0);
    inner.set_max_sidebar_width(130.0);
    pump_until(|| !strip.shows_keycaps());
    assert_eq!(names(&strip).len(), 2);
    assert_eq!(strip.count_text(), "3");
    inner.set_min_sidebar_width(min);
    inner.set_max_sidebar_width(max);
    pump_until(|| (strip.shows_keycaps(), strip.count_text()) == normal);
    window.set_default_size(1920, 1080);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(4);
    pump_until(|| window.width() == 1920 || std::time::Instant::now() > deadline);
    settle(300);
    screenshot(&window, &captures.join("phase5-strip-wide.png"));
    window.set_default_size(1024, 600);
    pump_until(|| window.width() == 1024);
    window.show_inline_search();
    entry.set_text("peak");
    pump_until(|| window.imp().browse_snapshot.borrow().is_some());
    window.close_browse_search();
    pump_until(|| state.borrow().library.image_count() == 3);
    assert!(
        state.borrow().selection.explicit,
        "Search keeps the explicit selection"
    );
    assert_eq!(state.borrow().selection.selected_count(), 3);
    pump_until(|| strip.root.is_mapped());
    window.close();
}

/// D58 hand-off pictures: Browse in a Workbench with the Selection Strip,
/// Table with Arrived and Map, Peek, the Keys Sheet from Table, and the
/// in-window Send Home sheet, at 1024 × 600 and 1920 × 1080. Run it again
/// with `SHARPR_HIGH_CONTRAST=1` for the high-contrast set (`-hc`).
/// Pictures go to `SHARPR_SHOT_DIR`, else beside the fixtures.
#[test]
#[ignore = "requires isolated GSettings/data directories and an off-screen GTK session"]
fn d58_final_screenshots() {
    use crate::ui::table::canvas::CardMeta;
    let root = isolated_fixture("d58-final");
    let origin = root.join("Wallpapers");
    let work = root.join("Work");
    std::fs::create_dir_all(&origin).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    let palettes: [Palette; 4] = [
        [[38, 65, 96], [190, 104, 68], [255, 198, 115], [22, 31, 46]],
        [[10, 30, 40], [40, 160, 130], [190, 255, 220], [20, 30, 45]],
        [[90, 60, 120], [250, 120, 80], [255, 210, 120], [35, 40, 75]],
        [
            [70, 140, 210],
            [230, 200, 150],
            [255, 245, 215],
            [170, 100, 60],
        ],
    ];
    let make = |path: &Path, i: usize| {
        scene(1920, 1080, palettes[i % 4], i as f32 / 7.0)
            .save(path)
            .unwrap();
    };
    let original = origin.join("Vestrahorn.png");
    make(&original, 0);
    for (i, name) in ["Skogafoss.png", "Reynisfjara.png", "Kirkjufell.png"]
        .iter()
        .enumerate()
    {
        make(&origin.join(name), i + 1);
    }
    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Iceland", root.clone(), FolderMode::DrillDown)
        .unwrap();
    settings.set_workbench_root(&work).unwrap();
    settings.set_active_library_last_folder(Some(origin.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.D58FinalShots")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1024, 600);
    window.present();
    let state = window.app_state();
    pump_until(|| {
        let state = state.borrow();
        window.is_mapped() && state.library.image_count() == 4 && !state.bucket_migration_pending
    });
    let high = crate::ui::look::is_high_contrast();
    let out = std::env::var("SHARPR_SHOT_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| root.with_extension("final-shots"));
    std::fs::create_dir_all(&out).unwrap();
    let suffix = if high { "-hc" } else { "" };
    let resize = |width: i32, height: i32| {
        window.set_default_size(width, height);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(4);
        pump_until(|| {
            (window.width() == width && window.height() == height)
                || std::time::Instant::now() > deadline
        });
        settle(400);
    };
    let shot = |name: &str| {
        let path = out.join(format!("{name}-{}{suffix}.png", window.width()));
        screenshot(&window, &path);
        eprintln!("D58 shot: {}", path.display());
    };
    let undo = || {
        find_widgets::<gtk4::Button>(window.upcast_ref())
            .into_iter()
            .find(|b| button_text(b) == "Undo" && b.is_mapped())
    };

    // A Workbench with its original and three upscales.
    window.send_to_work(
        vec![original.clone()],
        window.workbench_scope(),
        crate::workbench::Destination::New("Vestrahorn".into()),
    );
    let in_orig = work.join("Vestrahorn/originals/Vestrahorn.png");
    pump_until(|| in_orig.is_file() && !original.exists() && undo().is_some());
    window.receipt_line().unwrap().dismiss_all();
    let upscaled = work.join("Vestrahorn/upscaled");
    std::fs::create_dir_all(&upscaled).unwrap();
    let winners: Vec<PathBuf> = (0..3)
        .map(|i| {
            let path = upscaled.join(format!("vestrahorn-4x-{i}.png"));
            make(&path, i + 4);
            path
        })
        .collect();
    std::fs::copy(&in_orig, &original).unwrap();
    window.refresh_workbenches();
    let sidebar = window.imp().sidebar.borrow().clone().unwrap();
    let list = sidebar.imp().workbench_list.clone();
    pump_until(|| list.row_at_index(0).is_some());
    // The Edit Bench lists one cover per workspace; the shots show the
    // Vestrahorn workspace itself.
    let row = list.row_at_index(0).unwrap();
    list.emit_by_name::<()>("row-activated", &[&row]);
    pump_until(|| {
        let state = state.borrow();
        matches!(state.scope, ViewScope::Workbench(_)) && state.library.image_count() == 1
    });
    pump_until(|| {
        window
            .workbench_at_folder(&work.join("Vestrahorn"))
            .is_some()
    });
    let vestrahorn = window
        .workbench_at_folder(&work.join("Vestrahorn"))
        .unwrap();
    window.open_workbench_by_id(vestrahorn.id);
    pump_until(|| {
        let state = state.borrow();
        matches!(state.scope, ViewScope::Workbench(_)) && state.library.image_count() == 4
    });
    pump_until(|| {
        matches!(
            window.work_path_kind(&winners[0]),
            WorkPathKind::InWorkbench(_)
        )
    });
    settle(1500);

    // 1: Browse with three chosen on purpose.
    let filmstrip = window.imp().filmstrip.borrow().clone().unwrap();
    {
        let mut st = state.borrow_mut();
        let crate::ui::state::AppState {
            ref library,
            ref mut selection,
            ..
        } = *st;
        selection.set_explicit_paths(library, winners.iter().cloned());
    }
    filmstrip.refresh_multi_selection_visuals();
    let strip = filmstrip.selection_strip().unwrap();
    pump_until(|| strip.root.is_mapped());
    settle(300);
    shot("01-browse-work-strip");
    resize(1920, 1080);
    shot("01-browse-work-strip");
    resize(1024, 600);
    window.clear_explicit_selection();

    // 2: Table with Arrived and Map, then Peek.
    assert!(window_shortcut(&window, "<Alt>t"));
    let table = window.table().unwrap();
    let canvas = table.page.canvas.clone();
    pump_until(|| canvas.width() > 600 && canvas.camera().is_some());
    let arriving: Vec<PathBuf> = (0..2)
        .map(|i| {
            let path = upscaled.join(format!("arrived-{i}.png"));
            make(&path, i + 2);
            path
        })
        .collect();
    table.page.push_arrived(
        arriving
            .iter()
            .map(|path| (path.clone(), CardMeta::default()))
            .collect(),
    );
    let none = gdk4::ModifierType::empty();
    window.handle_mode_key(gdk4::Key::m, none);
    settle(500);
    shot("02-table-arrived-map");
    resize(1920, 1080);
    shot("02-table-arrived-map");
    resize(1024, 600);
    let tray = find_widgets::<gtk4::Box>(table.page.widget().upcast_ref())
        .into_iter()
        .find(|w| w.has_css_class("sharpr-arrived"))
        .unwrap();
    find_widgets::<gtk4::Button>(tray.upcast_ref())
        .into_iter()
        .find(|b| b.tooltip_text().as_deref() == arriving[0].to_str())
        .unwrap()
        .emit_clicked();
    pump_until(|| canvas.peek_open() && canvas.peek_ready());
    settle(400);
    shot("02-table-peek");
    window.handle_mode_key(gdk4::Key::Escape, none);
    pump_until(|| !canvas.peek_open());

    // 3: Keys from Table open on Table & Peek.
    window.toggle_keys_sheet();
    pump_until(|| {
        window
            .sheet_host()
            .is_some_and(|host| host.name() == Some(crate::ui::keys_sheet::NAME))
    });
    settle(300);
    shot("03-keys-from-table");
    resize(1920, 1080);
    shot("03-keys-from-table");
    resize(1024, 600);
    window.close_sheet();
    window.exit_table();
    pump_until(|| !window.table_active());

    // 4: Send Home, in the window, with the original's name offered.
    window.request_send_home_paths(vec![winners[0].clone()]);
    let send_home = workbench_sidebar::SEND_HOME;
    pump_until(|| work_sheet(&window, send_home).is_some_and(|card| card.is_mapped()));
    let sheet = work_sheet(&window, send_home).unwrap();
    find_widgets::<gtk4::CheckButton>(sheet.upcast_ref())
        .into_iter()
        .find(|check| {
            check
                .label()
                .is_some_and(|name| name.starts_with("Use the original's name"))
        })
        .expect("the original is home, so its name is offered")
        .set_active(true);
    settle(300);
    shot("04-send-home-sheet");
    resize(1920, 1080);
    shot("04-send-home-sheet");
    window.close_sheet();
    window.close();
}

/// A bucket moved under another shows its images there too; moved back out
/// it stands alone, and deleting a parent takes its sub-buckets. No image
/// file changes.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn nested_buckets_move_in_and_out_and_delete_with_their_parent() {
    let (root, window) = phase4_window("nested-buckets", 2);
    let files = [root.join("0.png"), root.join("1.png")];
    let originals = files.each_ref().map(|path| std::fs::read(path).unwrap());
    let index = window.app_state().borrow().library_index.clone().unwrap();
    let find = |name: &str| {
        index
            .list_collections()
            .unwrap()
            .into_iter()
            .find(|bucket| bucket.name == name)
    };
    let shown = |id: i64| {
        let mut paths = crate::buckets::view(&index, id, std::slice::from_ref(&root), &[])
            .unwrap()
            .paths;
        paths.sort();
        paths
    };
    for (name, path) in [("Places", &files[0]), ("Iceland", &files[1])] {
        window.create_collection_with_paths(name.into(), Vec::new(), vec![path.clone()]);
        pump_until(|| find(name).is_some_and(|bucket| !shown(bucket.id).is_empty()));
    }
    let (places, iceland) = (find("Places").unwrap().id, find("Iceland").unwrap().id);
    assert_eq!(shown(places), files[..1]);

    window.reparent_collection(iceland, Some(places));
    pump_until(|| find("Iceland").unwrap().parent_id == Some(places));
    assert_eq!(shown(places), files, "the parent shows both");
    assert_eq!(shown(iceland), files[1..]);

    // A bucket can't go inside its own sub-bucket.
    assert!(crate::buckets::reparent_bucket(&index, places, Some(iceland)).is_err());

    window.reparent_collection(iceland, None);
    pump_until(|| find("Iceland").unwrap().parent_id.is_none());
    assert_eq!(shown(places), files[..1]);

    window.reparent_collection(iceland, Some(places));
    pump_until(|| find("Iceland").unwrap().parent_id == Some(places));
    index.delete_collection(places).unwrap();
    assert!(find("Places").is_none() && find("Iceland").is_none());
    for (path, bytes) in files.iter().zip(&originals) {
        assert_eq!(&std::fs::read(path).unwrap(), bytes);
    }
    window.close();
}

/// Mask Mode answers its own keys, the Keys Sheet knows about it, Run needs
/// a mask, and leaving it changes nothing on disk.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn mask_mode_keys_and_cancel_leave_the_original_alone() {
    use crate::ui::keys::Mode;
    let (root, window) = phase4_window("mask-mode", 1);
    let source = root.join("0.png");
    let original = std::fs::read(&source).unwrap();
    let workflow = isolated_fixture("mask-preset").with_extension("json");
    std::fs::write(
        &workflow,
        r#"{
            "1": {"class_type": "LoadImage", "inputs": {"image": "x.png"},
                  "_meta": {"title": "SHARPR_INPUT"}},
            "2": {"class_type": "LoadImageMask", "inputs": {"image": "m.png", "channel": "red"},
                  "_meta": {"title": "SHARPR_MASK"}},
            "3": {"class_type": "SaveImage", "inputs": {"images": ["1", 0], "filename_prefix": "x"},
                  "_meta": {"title": "SHARPR_OUTPUT"}}
        }"#,
    )
    .unwrap();
    let preset = crate::comfy::preset::load_preset(&workflow).unwrap();
    assert!(preset.requires_mask);
    let viewer = window.imp_viewer().unwrap();
    pump_until(|| viewer.current_path().as_ref() == Some(&source));
    assert_eq!(window.keys_mode(), Mode::Browse);
    window.open_mask_mode_for_comfy(preset, source.clone());
    pump_until(|| window.mask_session().is_some());
    assert_eq!(window.keys_mode(), Mode::Clean);

    let none = gdk4::ModifierType::empty();
    let press = |key| window.handle_mode_key(key, none) == glib::Propagation::Stop;
    let tool_on = |name: &str| {
        find_widgets::<gtk4::ToggleButton>(window.upcast_ref())
            .into_iter()
            .find(|button| button.label().as_deref() == Some(name))
            .unwrap()
            .is_active()
    };
    assert!(tool_on("Box"));
    assert!(press(gdk4::Key::b) && tool_on("Brush") && !tool_on("Box"));
    assert!(press(gdk4::Key::bracketleft) && press(gdk4::Key::bracketright));
    assert!(press(gdk4::Key::r) && tool_on("Box"));
    assert!(press(gdk4::Key::Return));
    settle(200);
    assert!(window.mask_session().is_some(), "Run waits for a mask");
    assert!(press(gdk4::Key::Escape));
    pump_until(|| window.mask_session().is_none());
    assert_eq!(window.keys_mode(), Mode::Browse);
    assert_eq!(std::fs::read(&source).unwrap(), original);
    assert!(!root.join("Work").exists());
    window.close();
}

#[test]
#[ignore = "needs an isolated GTK session"]
fn all_sheets_keyboard_operable_esc_and_focus_restore() {
    let fixtures = isolated_fixture("sheet-kbd");
    let root = fixtures.join("sheet-kbd");
    let sub = root.join("Photos");
    std::fs::create_dir_all(&sub).unwrap();
    let pal: Palette = [[38, 65, 96], [190, 104, 68], [255, 198, 115], [22, 31, 46]];
    scene(64, 64, pal, 0.0).save(sub.join("one.png")).unwrap();
    scene(64, 64, pal, 0.5).save(sub.join("two.png")).unwrap();

    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("SheetKbd", root.clone(), FolderMode::DrillDown)
        .unwrap();
    settings.set_active_library_last_folder(Some(sub.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.SheetKbd")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1024, 600);
    window.present();

    let state = window.app_state();
    pump_until(|| {
        let st = state.borrow();
        window.is_mapped()
            && st.library.image_count() == 2
            && !st.bucket_migration_pending
            && st.scope == ViewScope::Folder(sub.clone())
    });

    // Use a mapped, focusable trigger button in the window header (sidebar toggle).
    let trigger = find_widgets::<gtk4::ToggleButton>(window.upcast_ref())
        .into_iter()
        .find(|b| b.is_mapped() && b.is_sensitive())
        .expect("trigger button");

    let verify_sheet = |label: &str, open: &dyn Fn()| {
        assert!(trigger.grab_focus(), "{label}: trigger should accept focus");
        pump_until(|| {
            gtk4::prelude::GtkWindowExt::focus(&window)
                .is_some_and(|w| w == *trigger.upcast_ref::<gtk4::Widget>())
        });
        open();
        pump_until(|| window.has_modal_sheet());
        let host = window.sheet_host().expect("sheet host");
        let card = host.card().expect("open sheet card");

        // 1. Focus must land inside the sheet card.
        pump_until(|| {
            gtk4::prelude::GtkWindowExt::focus(&window)
                .is_some_and(|f| f == *card.upcast_ref::<gtk4::Widget>() || f.is_ancestor(&card))
        });

        // 2. Window-level Tab and Shift+Tab must stay inside the sheet card.
        for dir in [
            gtk4::DirectionType::TabForward,
            gtk4::DirectionType::TabBackward,
        ] {
            for _ in 0..6 {
                let _ = window.child_focus(dir);
                settle(20);
                let focus = gtk4::prelude::GtkWindowExt::focus(&window)
                    .expect("focus must remain active inside sheet");
                assert!(
                    focus == *card.upcast_ref::<gtk4::Widget>() || focus.is_ancestor(&card),
                    "{label}: {dir:?} escaped sheet card to {:?}",
                    focus.type_()
                );
            }
        }

        // 3. Escape closes the sheet.
        assert_eq!(
            host.handle_key(gdk4::Key::Escape, gdk4::ModifierType::empty()),
            glib::Propagation::Stop,
            "{label}: Escape must be handled by SheetHost"
        );
        pump_until(|| !window.has_modal_sheet());

        // 4. Focus restores back to the triggering control.
        pump_until(|| {
            gtk4::prelude::GtkWindowExt::focus(&window)
                .is_some_and(|w| w == *trigger.upcast_ref::<gtk4::Widget>())
        });
    };

    verify_sheet("preferences", &|| {
        crate::ui::preferences::present(&window);
    });
    verify_sheet("library-overview", &|| {
        crate::ui::library_overview::present(&window);
    });
    verify_sheet("export", &|| {
        crate::ui::export_dialog::present(&window, vec![sub.join("one.png")]);
    });
    verify_sheet("rename", &|| {
        window.present_rename_sheet(sub.join("one.png"));
    });
    verify_sheet("copies", &|| {
        crate::ui::copies_dialog::present(&window);
    });
    verify_sheet("help", &|| {
        crate::ui::help_window::show_help(&window);
    });
    verify_sheet("manual", &|| {
        crate::ui::help_window::show_help_window(&window);
    });
    verify_sheet("about", &|| {
        crate::ui::help_window::show_about(&window);
    });
    verify_sheet("keys", &|| {
        window.toggle_keys_sheet();
    });

    // Keyboard activation of Switch in Preferences (Space and Enter).
    {
        let host = window.sheet_host().expect("sheet host");
        crate::ui::preferences::present(&window);
        pump_until(|| window.has_modal_sheet());
        let card = host.card().expect("preferences card");
        let switch = find_widgets::<gtk4::Switch>(card.upcast_ref())
            .into_iter()
            .find(|s| s.is_mapped() && s.is_sensitive())
            .expect("preferences switch");
        assert!(switch.grab_focus());
        pump_until(|| {
            gtk4::prelude::GtkWindowExt::focus(&window)
                .is_some_and(|w| w == *switch.upcast_ref::<gtk4::Widget>())
        });
        let before = switch.is_active();
        assert_eq!(
            host.handle_key(gdk4::Key::space, gdk4::ModifierType::empty()),
            glib::Propagation::Stop
        );
        pump_until(|| switch.is_active() != before);
        assert_eq!(
            host.handle_key(gdk4::Key::Return, gdk4::ModifierType::empty()),
            glib::Propagation::Stop
        );
        pump_until(|| switch.is_active() == before);
        host.close();
        pump_until(|| !window.has_modal_sheet());
    }

    // Keyboard activation of OFL Expander in About Sharpr (Space and Enter).
    {
        let host = window.sheet_host().expect("sheet host");
        crate::ui::help_window::show_about(&window);
        pump_until(|| window.has_modal_sheet());
        let card = host.card().expect("about card");
        let expander = find_widgets::<gtk4::Expander>(card.upcast_ref())
            .into_iter()
            .next()
            .expect("about OFL expander");
        assert!(expander.grab_focus());
        pump_until(|| {
            gtk4::prelude::GtkWindowExt::focus(&window)
                .is_some_and(|w| w == *expander.upcast_ref::<gtk4::Widget>())
        });
        assert!(!expander.is_expanded());
        assert_eq!(
            host.handle_key(gdk4::Key::space, gdk4::ModifierType::empty()),
            glib::Propagation::Stop
        );
        pump_until(|| expander.is_expanded());
        assert_eq!(
            host.handle_key(gdk4::Key::Return, gdk4::ModifierType::empty()),
            glib::Propagation::Stop
        );
        pump_until(|| !expander.is_expanded());
        host.close();
        pump_until(|| !window.has_modal_sheet());
    }

    // Stacked confirmation over an already-open live sheet restores focus to the
    // underlying sheet on first Esc, then to the original trigger on second Esc.
    {
        assert!(trigger.grab_focus());
        pump_until(|| {
            gtk4::prelude::GtkWindowExt::focus(&window)
                .is_some_and(|w| w == *trigger.upcast_ref::<gtk4::Widget>())
        });
        let host = window.sheet_host().expect("sheet host");
        crate::ui::library_overview::present(&window);
        pump_until(|| host.name() == Some(crate::ui::library_overview::NAME));
        let overview_card = host.card().expect("overview card");
        let rebuild_btn = find_widgets::<gtk4::Button>(overview_card.upcast_ref())
            .into_iter()
            .find(|b| b.label().as_deref() == Some("Rebuild…"))
            .expect("Rebuild button");
        assert!(rebuild_btn.grab_focus());
        pump_until(|| {
            gtk4::prelude::GtkWindowExt::focus(&window)
                .is_some_and(|w| w == *rebuild_btn.upcast_ref::<gtk4::Widget>())
        });
        rebuild_btn.emit_clicked();
        pump_until(|| host.name() == Some("confirm-rebuild-index"));
        assert_eq!(
            host.handle_key(gdk4::Key::Escape, gdk4::ModifierType::empty()),
            glib::Propagation::Stop
        );
        pump_until(|| host.name() == Some(crate::ui::library_overview::NAME));
        pump_until(|| {
            gtk4::prelude::GtkWindowExt::focus(&window)
                .is_some_and(|w| w == *rebuild_btn.upcast_ref::<gtk4::Widget>())
        });
        assert_eq!(
            host.handle_key(gdk4::Key::Escape, gdk4::ModifierType::empty()),
            glib::Propagation::Stop
        );
        pump_until(|| !window.has_modal_sheet());
        pump_until(|| {
            gtk4::prelude::GtkWindowExt::focus(&window)
                .is_some_and(|w| w == *trigger.upcast_ref::<gtk4::Widget>())
        });
    }

    // Browse Escape dismisses an open collapsed sidebar overlay before clearing selection.
    {
        let outer = window
            .imp()
            .presentation_outer_split
            .borrow()
            .clone()
            .unwrap();
        let filmstrip = window.imp().filmstrip.borrow().clone().unwrap();
        outer.set_collapsed(true);
        outer.set_show_sidebar(true);
        {
            let mut st = state.borrow_mut();
            let crate::ui::state::AppState {
                ref library,
                ref mut selection,
                ..
            } = *st;
            selection.set_explicit_paths(library, [sub.join("one.png"), sub.join("two.png")]);
        }
        filmstrip.refresh_multi_selection_visuals();
        pump_until(|| state.borrow().selection.explicit && outer.shows_sidebar());
        assert!(window.browse_escape());
        assert!(
            !outer.shows_sidebar(),
            "first Escape must close the collapsed sidebar overlay"
        );
        assert!(
            state.borrow().selection.explicit,
            "first Escape must not clear the explicit selection while overlay was open"
        );
        assert!(
            window.browse_escape(),
            "second Escape must clear explicit selection (allowed={}, explicit={}, count={})",
            window.browse_shortcut_allowed(),
            state.borrow().selection.explicit,
            state.borrow().selection.selected_count(),
        );
        assert!(
            !state.borrow().selection.explicit,
            "second Escape must clear the explicit selection"
        );
    }

    window.close();
}

/// Resizable left sidebar bounds, collapse/expand without losing width,
/// and persistence of user sidebar width across window restarts.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn sidebar_resize_bounds_collapse_and_width_persistence() {
    use crate::config::settings::{SIDEBAR_WIDTH_DEFAULT, SIDEBAR_WIDTH_MAX, SIDEBAR_WIDTH_MIN};

    let root = isolated_fixture("sidebar-resize");
    let pics = root.join("Pictures");
    std::fs::create_dir_all(pics.join("Wallpapers")).unwrap();
    let pal: Palette = [[38, 65, 96], [190, 104, 68], [255, 198, 115], [22, 31, 46]];
    scene(640, 360, pal, 0.2)
        .save(pics.join("Wallpapers").join("dawn.png"))
        .unwrap();

    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Main", pics.clone(), FolderMode::DrillDown)
        .unwrap();
    settings.set_active_library_last_folder(Some(pics.join("Wallpapers")));
    settings.window_width = 1920;
    settings.window_height = 1080;
    settings.sidebar_width = SIDEBAR_WIDTH_DEFAULT;
    settings.save();

    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();

    let window = SharprWindow::new(&app);
    window.set_default_size(1920, 1080);
    window.present();
    pump_until(|| window.is_mapped() && window.app_state().borrow().library.image_count() == 1);
    settle(200);

    let outer = window
        .imp()
        .presentation_outer_split
        .borrow()
        .clone()
        .unwrap();
    let sidebar = window.imp().sidebar.borrow().clone().unwrap();
    let filmstrip = window.imp().filmstrip.borrow().clone().unwrap();
    let initial_filmstrip_w = filmstrip.width();

    assert_eq!(outer.sidebar_width(), SIDEBAR_WIDTH_DEFAULT);
    assert!(outer.shows_sidebar() && !outer.is_collapsed());
    assert_eq!(sidebar.width(), SIDEBAR_WIDTH_DEFAULT);
    let folder_scroll = sidebar
        .imp()
        .list_box
        .ancestor(gtk4::ScrolledWindow::static_type())
        .expect("folders must be inside a ScrolledWindow");
    let work_scroll = sidebar
        .imp()
        .workbench_list
        .ancestor(gtk4::ScrolledWindow::static_type())
        .expect("workbenches must be inside a ScrolledWindow");
    let bucket_scroll = sidebar
        .imp()
        .collection_list
        .ancestor(gtk4::ScrolledWindow::static_type())
        .expect("buckets must be inside a ScrolledWindow");
    assert_eq!(
        folder_scroll, work_scroll,
        "Folders and Work must share one unified ScrolledWindow"
    );
    assert_eq!(
        folder_scroll, bucket_scroll,
        "Folders and Buckets must share one unified ScrolledWindow"
    );
    assert!(
        outer.imp().handle.is_child_visible(),
        "resize handle must be active when sidebar is shown"
    );

    // Bounds clamping at minimum and maximum via drag deltas.
    outer.apply_drag_delta(SIDEBAR_WIDTH_DEFAULT, -500);
    pump_until(|| sidebar.width() == SIDEBAR_WIDTH_MIN);
    assert_eq!(outer.sidebar_width(), SIDEBAR_WIDTH_MIN);

    outer.apply_drag_delta(SIDEBAR_WIDTH_MIN, 900);
    pump_until(|| sidebar.width() == SIDEBAR_WIDTH_MAX);
    assert_eq!(outer.sidebar_width(), SIDEBAR_WIDTH_MAX);

    // Drag to custom user width: preserves filmstrip width, persists on
    // drag-end before close, and survives collapse/expand.
    outer.apply_drag_delta(SIDEBAR_WIDTH_DEFAULT, 312 - SIDEBAR_WIDTH_DEFAULT);
    outer.commit_drag();
    pump_until(|| sidebar.width() == 312);
    assert_eq!(
        AppSettings::load().sidebar_width,
        312,
        "drag-end must persist sidebar width immediately"
    );
    assert_eq!(
        filmstrip.width(),
        initial_filmstrip_w,
        "resizing the Library sidebar must never alter the filmstrip width"
    );

    gio::prelude::ActionGroupExt::activate_action(&window, "toggle-sidebar", None);
    pump_until(|| !outer.shows_sidebar());
    assert!(!outer.imp().handle.is_child_visible());
    gio::prelude::ActionGroupExt::activate_action(&window, "toggle-sidebar", None);
    pump_until(|| outer.shows_sidebar() && sidebar.width() == 312);
    assert_eq!(outer.sidebar_width(), 312);

    // Close window and open a fresh window to verify persistence across restarts.
    window.close();
    settle(150);
    assert_eq!(AppSettings::load().sidebar_width, 312);

    let restarted = SharprWindow::new(&app);
    restarted.set_default_size(1920, 1080);
    restarted.present();
    pump_until(|| {
        restarted.is_mapped() && restarted.app_state().borrow().library.image_count() == 1
    });
    settle(200);
    let restarted_outer = restarted
        .imp()
        .presentation_outer_split
        .borrow()
        .clone()
        .unwrap();
    let restarted_sidebar = restarted.imp().sidebar.borrow().clone().unwrap();
    assert_eq!(restarted_outer.sidebar_width(), 312);
    assert_eq!(restarted_sidebar.width(), 312);
    restarted.close();
}

/// On-demand floating search overlay, Escape focus return, active-filter
/// headerbar pill, and ModeHeader visibility across Compare mode.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn floating_search_overlay_keyboard_filter_pill_and_focus_return() {
    let root = isolated_fixture("floating-search-overlay");
    let pics = root.join("Pictures");
    std::fs::create_dir_all(&pics).unwrap();
    let pal: Palette = [[38, 65, 96], [190, 104, 68], [255, 198, 115], [22, 31, 46]];
    let pal2: Palette = [[10, 30, 40], [40, 160, 130], [190, 255, 220], [20, 30, 45]];
    scene(1920, 1080, pal, 0.2)
        .save(pics.join("alpine-dawn.png"))
        .unwrap();
    scene(3840, 2160, pal2, 0.5)
        .save(pics.join("mountain-4k.png"))
        .unwrap();

    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Main", pics.clone(), FolderMode::DrillDown)
        .unwrap();
    settings.set_active_library_last_folder(Some(pics.clone()));
    settings.window_width = 1100;
    settings.window_height = 720;
    settings.save();

    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();

    let window = SharprWindow::new(&app);
    window.set_default_size(1100, 720);
    window.present();
    let state = window.app_state();
    pump_until(|| window.is_mapped() && state.borrow().library.image_count() == 2);
    settle(200);

    let overlay = window.imp().search_overlay.borrow().clone().unwrap();
    let entry = window.imp().inline_search_entry.borrow().clone().unwrap();
    let search_btn = window.imp().search_button.borrow().clone().unwrap();
    let pill = window.imp().active_search_pill.borrow().clone().unwrap();
    let pill_edit = window.imp().active_search_edit.borrow().clone().unwrap();
    let pill_label = window.imp().active_search_label.borrow().clone().unwrap();
    let filmstrip = window.imp().filmstrip.borrow().clone().unwrap();
    let outer = window
        .imp()
        .presentation_outer_split
        .borrow()
        .clone()
        .unwrap();

    // Hidden by default; headerbar stays clean; header search/pill buttons do
    // not steal focus on pointer click so Esc returns focus to the prior pane.
    assert!(!overlay.is_visible());
    assert!(!entry.is_mapped());
    assert!(!pill.is_visible());
    assert!(search_btn.is_mapped());
    assert!(!search_btn.property::<bool>("focus-on-click"));
    assert!(!pill_edit.property::<bool>("focus-on-click"));

    // Opening search while a collapsed Library sidebar overlay is visible must
    // dismiss that sidebar first so search never opens behind the split scrim.
    assert!(outer.is_collapsed());
    outer.set_show_sidebar(true);
    pump_until(|| outer.shows_sidebar());
    window.show_inline_search();
    pump_until(|| overlay.is_visible() && !outer.shows_sidebar());
    window.dismiss_search_overlay(true);
    pump_until(|| !overlay.is_visible());

    // Focus the filmstrip, open via headerbar search button, dismiss, and
    // verify focus returns to the filmstrip.
    filmstrip.imp().list_view.grab_focus();
    pump_until(|| focus_of(&window).is_some_and(|w| w.is_ancestor(&filmstrip)));
    search_btn.emit_clicked();
    pump_until(|| overlay.is_visible() && entry.is_mapped());
    assert!(
        focus_of(&window).is_some_and(|w| w == entry || w.is_ancestor(&entry)),
        "opening search overlay must focus the search entry"
    );
    window.dismiss_search_overlay(true);
    pump_until(|| !overlay.is_visible());
    assert!(
        focus_of(&window).is_some_and(|w| w.is_ancestor(&filmstrip)),
        "dismissing search overlay must restore focus to the prior pane"
    );
    assert!(
        !pill.is_visible(),
        "empty dismissed search must not show an active-filter pill"
    );

    // Decisive Enter regression: typing "4k" and immediately pressing Enter
    // must extract the chip, run the filter, dismiss the overlay, AND leave
    // the active-filter pill and filtered image count in agreement.
    window.show_inline_search();
    pump_until(|| overlay.is_visible());
    entry.set_text("4k");
    entry.emit_activate();
    pump_until(|| {
        !overlay.is_visible() && pill.is_visible() && state.borrow().library.image_count() == 1
    });
    assert!(
        pill_label.text().contains("4k"),
        "pill must show 4k chip, got: {:?}",
        pill_label.text()
    );
    window.close_browse_search();
    pump_until(|| state.borrow().library.image_count() == 2 && !pill.is_visible());

    // Filter with chip + query, dismiss overlay -> active-filter pill appears
    // while filtered results stay active, and surfaces status/coverage warnings.
    window.show_inline_search();
    pump_until(|| overlay.is_visible());
    entry.set_text("4k mountain");
    window.take_completed_search_chips(&entry, false);
    window.run_scoped_search(entry.text().to_string());
    pump_until(|| state.borrow().library.image_count() == 1);
    assert!(
        !pill.is_visible(),
        "pill stays hidden while overlay is open"
    );

    window.show_search_status(Some(&search_controller::VisualSummary::Unavailable(
        "Model missing".into(),
    )));
    window.dismiss_search_overlay(true);
    pump_until(|| !overlay.is_visible() && pill.is_visible());
    let summary = pill_label.text().to_string();
    assert!(
        summary.contains("mountain") && summary.contains("4k") && summary.contains("names only"),
        "active-filter pill must summarize query, chips, and coverage warning, got: {summary:?}"
    );
    assert!(
        pill.has_css_class("warning"),
        "names-only / weak status must highlight the active-filter pill"
    );
    assert_eq!(
        state.borrow().library.image_count(),
        1,
        "dismissing overlay must keep the active filter applied"
    );

    // Clicking the pill's edit button reopens the overlay with query intact.
    let pill_buttons = find_widgets::<gtk4::Button>(pill.upcast_ref());
    assert_eq!(pill_buttons.len(), 2);
    pill_buttons[0].emit_clicked();
    pump_until(|| overlay.is_visible() && !pill.is_visible());
    assert_eq!(entry.text().as_str(), "mountain");

    // Dismiss again, then 1-click clear button clears the filter and hides pill.
    window.dismiss_search_overlay(true);
    pump_until(|| !overlay.is_visible() && pill.is_visible());
    pill_buttons[1].emit_clicked();
    pump_until(|| state.borrow().library.image_count() == 2 && !pill.is_visible());
    assert!(!window.browse_has_search());

    // Entering Compare mode hides search button & overlay; exiting restores them.
    window.show_inline_search();
    pump_until(|| overlay.is_visible());
    let paths = vec![pics.join("alpine-dawn.png"), pics.join("mountain-4k.png")];
    window.enter_compare_mode(paths);
    pump_until(|| is_comparing(window.upcast_ref()));
    assert!(!search_btn.is_visible());
    assert!(!overlay.is_visible());
    window.imp().compare_page.borrow().as_ref().unwrap().close();
    pump_until(|| {
        !is_comparing(window.upcast_ref()) && search_btn.is_visible() && overlay.is_visible()
    });
    window.dismiss_search_overlay(true);
    pump_until(|| !overlay.is_visible());

    // Second Escape in Browse clears a dismissed active filter too.
    window.show_inline_search();
    entry.set_text("alpine");
    window.run_scoped_search(entry.text().to_string());
    pump_until(|| state.borrow().library.image_count() == 1);
    window.dismiss_search_overlay(true);
    pump_until(|| !overlay.is_visible() && pill.is_visible());
    assert!(browse_escape_key(&window));
    pump_until(|| state.borrow().library.image_count() == 2 && !pill.is_visible());
    assert!(!window.browse_has_search());

    window.close();
}

#[test]
#[ignore = "requires the isolated GTK fixture and a private clipboard"]
fn managed_file_clipboard_copy_cut_paste_and_escape() {
    let (root, window) = phase4_window_with("managed-transfer", 0, |root| {
        image::RgbImage::from_pixel(12, 8, image::Rgb([90, 120, 40]))
            .save(root.join("a\n# 1.png"))
            .unwrap();
        std::fs::create_dir(root.join("target")).unwrap();
        1
    });
    let src = root.join("a\n# 1.png");
    let dest = root.join("target");
    let bytes = std::fs::read(&src).unwrap();
    let strip = window.imp().filmstrip.borrow().clone().unwrap();
    strip.take_focus();
    pump_until(|| strip.selected_single_path() == Some(src.clone()));
    assert!(window_shortcut(&window, "<Control><Alt>c"));
    let clipboard = window.clipboard();
    pump_until(|| {
        clipboard
            .formats()
            .contains_type(gdk4::FileList::static_type())
    });
    assert!(clipboard.formats().contain_mime_type("text/uri-list"));
    let files = glib::MainContext::default()
        .block_on(
            clipboard.read_value_future(gdk4::FileList::static_type(), glib::Priority::DEFAULT),
        )
        .unwrap()
        .get::<gdk4::FileList>()
        .unwrap();
    assert_eq!(files.files()[0].path(), Some(src.clone()));
    // Simulate a peer owning only the public URI format. Always copy.
    let payload = format!("{}\r\n", gio::File::for_path(&src).uri());
    clipboard
        .set_content(Some(&gdk4::ContentProvider::for_bytes(
            "text/uri-list",
            &glib::Bytes::from_owned(payload.into_bytes()),
        )))
        .unwrap();
    window.imp().state.borrow_mut().scope = ViewScope::Folder(dest.clone());
    assert!(window_shortcut(&window, "<Control>v"));
    let copy = dest.join(src.file_name().unwrap());
    pump_until(|| copy.exists() && window.imp().file_jobs_pending.borrow().is_empty());
    assert_eq!(std::fs::read(&copy).unwrap(), bytes);
    assert_eq!(std::fs::read(&src).unwrap(), bytes);
    window.imp().state.borrow_mut().scope = ViewScope::Folder(root.clone());
    assert!(window_shortcut(&window, "<Control>x"));
    pump_until(|| strip.imp().cut_paths.borrow().contains(&src));
    assert!(window.browse_escape());
    assert!(strip.imp().cut_paths.borrow().is_empty());
    assert!(window_shortcut(&window, "<Control>x"));
    pump_until(|| strip.imp().cut_paths.borrow().contains(&src));
    clipboard.set_text("collection:42");
    pump_until(|| strip.imp().cut_paths.borrow().is_empty());
    assert!(window_shortcut(&window, "<Control>x"));
    pump_until(|| strip.imp().cut_paths.borrow().contains(&src));
    window.imp().state.borrow_mut().scope = ViewScope::Folder(dest.clone());
    assert!(window_shortcut(&window, "<Control>v"));
    pump_until(|| !src.exists() && window.imp().file_jobs_pending.borrow().is_empty());
    let outputs: Vec<_> = std::fs::read_dir(dest)
        .unwrap()
        .map(|f| std::fs::read(f.unwrap().path()).unwrap())
        .collect();
    assert_eq!(outputs, vec![bytes.clone(), bytes]);
    assert!(strip.imp().cut_paths.borrow().is_empty());
    window.close();
}

/// A library for the breadcrumb, the finder and history: two folders and a
/// nested bucket all named Mountains, another bucket and a Workbench.
/// (Two buckets cannot share a name: the database keeps them unique.)
/// Returns the window (1024 × 600, on Posters/Mountains) and the IDs of
/// Nature › Europe › Mountains and Wall Art › Prints.
fn places_window(case: &str) -> (PathBuf, SharprWindow, i64, i64) {
    let root = isolated_fixture(case).join("Pictures");
    let picture = |path: PathBuf, i: u8| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        image::RgbImage::from_pixel(160, 90, image::Rgb([i * 6, 90, 200 - i * 4]))
            .save(path)
            .unwrap();
    };
    let deep = root.join("Trips/2024/Scandinavia/Mountains");
    for i in 0..24 {
        picture(deep.join(format!("peak-{i:02}.png")), i);
    }
    for i in 0..3 {
        picture(
            root.join(format!("Posters/Mountains/print-{i}.png")),
            30 + i,
        );
    }
    picture(root.join("Work/Vestrahorn/horn.png"), 40);
    // A named Workbench from before D65 keeps an `originals/` folder.
    std::fs::create_dir_all(root.join("Work/Vestrahorn/originals")).unwrap();

    gtk4::init().unwrap();
    crate::register_resources();
    gtk4::Settings::default()
        .unwrap()
        .set_gtk_interface_color_scheme(gtk4::InterfaceColorScheme::Dark);
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Places", root.clone(), FolderMode::DrillDown)
        .unwrap();
    settings.set_workbench_root(&root.join("Work")).unwrap();
    settings.set_active_library_last_folder(Some(root.join("Posters/Mountains")));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1024, 600);
    window.present();
    let state = window.app_state();
    pump_until(|| {
        let state = state.borrow();
        window.is_mapped() && state.library.image_count() == 3 && !state.bucket_migration_pending
    });
    let index = state.borrow().library_index.clone().unwrap();
    let library = state.borrow().settings.active_library_id.clone().unwrap();
    let bucket = |parent: Option<i64>, name: &str| {
        index
            .create_collection(&library, parent, name, &[], None, None)
            .unwrap()
            .id
    };
    let nature = bucket(None, "Nature");
    let europe = bucket(Some(nature), "Europe");
    let art = bucket(None, "Wall Art");
    let mountains = bucket(Some(europe), "Mountains");
    let prints = bucket(Some(art), "Prints");
    let peaks: Vec<PathBuf> = (0..24)
        .map(|i| deep.join(format!("peak-{i:02}.png")))
        .collect();
    crate::buckets::add_to_bucket(&index, mountains, &peaks).unwrap();
    crate::buckets::add_to_bucket(&index, prints, &peaks[..2]).unwrap();
    window
        .imp()
        .refresh_sidebar_collections_cb
        .borrow()
        .as_ref()
        .unwrap()();
    window.refresh_workbenches();
    let sidebar = window.imp().sidebar.borrow().clone().unwrap();
    pump_until(|| {
        state.borrow().collections.len() == 5
            && !window.listed_workbenches().is_empty()
            && sidebar.listed_folders().contains(&deep)
    });
    (root, window, mountains, prints)
}

#[test]
#[ignore = "requires isolated data directories and a graphical session"]
fn pasting_files_into_another_bucket_preserves_both_memberships() {
    let (root, window, mountains, prints) = places_window("paste-bucket");
    let folder = root.join("Trips/2024/Scandinavia/Mountains");
    let path = folder.join("peak-03.png");
    let bytes = std::fs::read(&path).unwrap();
    let sidebar = window.imp().sidebar.borrow().clone().unwrap();
    let loaded = |id, count| {
        let st = window.imp().state.borrow();
        st.scope == ViewScope::Collection(id) && st.library.image_count() == count
    };
    sidebar.emit_collection_selected(mountains);
    pump_until(|| loaded(mountains, 24));
    assert!(window.copy_files(vec![path.clone()], false));
    pump_until(|| {
        window
            .clipboard()
            .formats()
            .contains_type(gdk4::FileList::static_type())
    });
    sidebar.emit_collection_selected(prints);
    pump_until(|| loaded(prints, 2));
    assert!(window_shortcut(&window, "<Control>v"));
    pump_until(|| loaded(prints, 3));
    sidebar.emit_collection_selected(mountains);
    pump_until(|| loaded(mountains, 24));
    assert_eq!(std::fs::read_dir(folder).unwrap().count(), 24);
    assert_eq!(std::fs::read(path).unwrap(), bytes);
    window.close();
}

/// The breadcrumb as it is drawn: the labels of the variant on screen.
fn shown_trail(window: &SharprWindow) -> Vec<String> {
    let trail = find_widgets::<gtk4::Box>(window.upcast_ref())
        .into_iter()
        .find(|widget| widget.widget_name() == "location-trail")
        .unwrap();
    let root = trail
        .first_child()
        .and_downcast::<crate::ui::adaptive::AdaptiveBin>()
        .and_then(|bin| bin.shown_child())
        .or_else(|| trail.first_child())
        .unwrap();
    find_widgets::<gtk4::Label>(&root)
        .into_iter()
        .filter(|label| label.is_mapped())
        .map(|label| label.text().to_string())
        .collect()
}

/// Presses Ctrl+L, types and presses Enter in the finder.
fn go_to_by_keyboard(window: &SharprWindow, typed: &str) {
    assert!(window_shortcut(window, "<Control>l"));
    let card = work_sheet(window, "go-to").expect("Ctrl+L opens the finder");
    let entry = find_widgets::<gtk4::SearchEntry>(card.upcast_ref()).remove(0);
    pump_until(|| focus_of(window).is_some_and(|focus| focus.is_ancestor(&entry)));
    entry.set_text(typed);
    entry.emit_activate();
    assert!(!window.sheet_host().unwrap().is_open());
}

/// What the filmstrip shows: the image, the marks and the scroll position.
fn strip_view(window: &SharprWindow) -> (PathBuf, HashSet<PathBuf>, bool, f64) {
    let state = window.app_state();
    let state = state.borrow();
    let strip = window.imp().filmstrip.borrow().clone().unwrap();
    (
        state.library.selected_entry().unwrap().path(),
        state.selection.selected_paths_set(&state.library),
        state.selection.has_explicit_nonempty(),
        strip.scroll_position(),
    )
}

#[track_caller]
fn assert_view_returns(window: &SharprWindow, left: &(PathBuf, HashSet<PathBuf>, bool, f64)) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        settle(50);
        let count = window.app_state().borrow().library.image_count();
        let now = (count > 0).then(|| strip_view(window));
        let same = now.as_ref().is_some_and(|now| {
            (&now.0, &now.1, now.2) == (&left.0, &left.1, left.2) && (now.3 - left.3).abs() < 2.0
        });
        if same {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "left {left:?}, came back to {now:?}"
        );
    }
    // And it stays: nothing scrolls or selects after the return.
    settle(400);
    let now = strip_view(window);
    assert!((now.3 - left.3).abs() < 2.0, "{} then {}", left.3, now.3);
    assert_eq!((&now.0, &now.1, now.2), (&left.0, &left.1, left.2));
}

/// The audit's gate for navigation: at 1024 × 600, with three deep places of
/// one name, the right one opens from the keyboard; filtering it, clearing
/// and coming back keep its ID, image, marks and scroll position.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn a_place_found_by_keyboard_comes_back_as_it_was_left() {
    let (root, window, mountains, prints) = places_window("place-return");
    let state = window.app_state();
    let scope = || state.borrow().scope.clone();
    let count = || state.borrow().library.image_count();
    let strip = window.imp().filmstrip.borrow().clone().unwrap();
    let header = window.imp().presentation_header.borrow().clone().unwrap();
    let folder = root.join("Posters/Mountains");
    let shots = root.parent().unwrap().to_path_buf();
    assert_eq!(shown_trail(&window).last().unwrap(), "Mountains");
    assert!(!window_shortcut(&window, "<Alt><Shift>Left"), "nowhere yet");

    // The finder: focus goes to it and comes back, twins are told apart.
    strip.take_focus();
    let before = focus_of(&window);
    assert!(window_shortcut(&window, "<Control>l"));
    let card = work_sheet(&window, "go-to").unwrap();
    let entry = find_widgets::<gtk4::SearchEntry>(card.upcast_ref()).remove(0);
    entry.set_text("mountains");
    settle(100);
    let rows: Vec<String> = find_widgets::<gtk4::ListBoxRow>(card.upcast_ref())
        .iter()
        .filter_map(|row| row.tooltip_text().map(|text| text.to_string()))
        .collect();
    for expected in [
        "Bucket: Nature › Europe › Mountains",
        "Folder: Pictures › Posters › Mountains",
        "Folder: Pictures › Trips › 2024 › Scandinavia › Mountains",
    ] {
        assert!(rows.iter().any(|row| row == expected), "{rows:?}");
    }
    let bounds = card.compute_bounds(&window).unwrap();
    assert!(bounds.y() >= 0.0 && bounds.y() + bounds.height() <= window.height() as f32);
    screenshot(&window, &shots.join("go-to-1024.png"));
    window
        .sheet_host()
        .unwrap()
        .handle_key(gdk4::Key::Escape, gdk4::ModifierType::empty());
    assert_eq!(focus_of(&window), before, "Escape gives the focus back");
    assert_eq!(scope(), ViewScope::Folder(folder.clone()));

    go_to_by_keyboard(&window, "nature mount");
    pump_until(|| scope() == ViewScope::Collection(mountains) && count() == 24);
    settle(200);
    let trail = shown_trail(&window);
    assert_eq!(trail.last().unwrap(), "Mountains");
    assert!(trail.iter().any(|label| label == "Europe" || label == "…"));
    // The bucket's row is the one that looks open.
    let sidebar = window.imp().sidebar.borrow().clone().unwrap();
    assert!(sidebar.imp().list_box.selected_row().is_none());
    assert_eq!(
        sidebar
            .imp()
            .collection_list
            .selected_row()
            .and_downcast::<crate::ui::sidebar::CollectionRow>()
            .map(|row| row.collection_id()),
        Some(mountains)
    );

    // Leave a view worth coming back to.
    let deep = root.join("Trips/2024/Scandinavia/Mountains");
    let at = |i: usize| deep.join(format!("peak-{i:02}.png"));
    let preview = state.borrow().library.index_of_path(&at(9)).unwrap();
    strip.navigate_to(preview);
    pump_until(|| strip_view(&window).0 == at(9));
    {
        let mut state = state.borrow_mut();
        let AppState {
            library, selection, ..
        } = &mut *state;
        selection.set_explicit_paths(library, [at(8), at(11)]);
    }
    strip.refresh_multi_selection_visuals();
    settle(200);
    // Mid-row, with the image shown partly above the edge.
    let row = strip.effective_row_height(24);
    strip
        .imp()
        .scroll
        .vadjustment()
        .set_value(row * f64::from(preview) + 37.0);
    settle(300);
    let left = strip_view(&window);
    assert!(left.3 > row, "scrolled: {}", left.3);

    // Filter it and clear.
    let search = window.imp().inline_search_entry.borrow().clone().unwrap();
    window.show_inline_search();
    search.set_text("peak-1");
    pump_until(|| count() == 10);
    search.emit_activate();
    let pill = window.imp().active_search_pill.borrow().clone().unwrap();
    pump_until(|| pill.is_visible() && pill.width() > 0);
    window.show_search_status(Some(&search_controller::VisualSummary::Unavailable(
        "Model missing".into(),
    )));
    settle(200);
    // Trail, pill with its warning and the window's controls share the bar.
    assert!(pill.has_css_class("warning"));
    let trail = find_widgets::<gtk4::Box>(header.upcast_ref())
        .into_iter()
        .find(|widget| widget.widget_name() == "location-trail")
        .unwrap();
    assert!(trail.is_mapped(), "the place shows while a search is on");
    assert_bar_fits(
        &window,
        &header,
        &[
            trail.upcast(),
            pill.clone().upcast(),
            window
                .imp()
                .search_button
                .borrow()
                .clone()
                .unwrap()
                .upcast(),
        ],
    );
    let label = window.imp().active_search_label.borrow().clone().unwrap();
    assert!(!label.layout().is_ellipsized(), "{:?}", label.text());
    screenshot(&window, &shots.join("trail-and-pill-1024.png"));
    window.close_browse_search();
    assert_view_returns(&window, &left);
    assert_eq!(scope(), ViewScope::Collection(mountains));

    // Another bucket, its twin among the folders, and back through both.
    go_to_by_keyboard(&window, "prints");
    pump_until(|| scope() == ViewScope::Collection(prints) && count() == 2);
    settle(200);
    assert!(shown_trail(&window).contains(&"Wall Art".to_owned()));
    go_to_by_keyboard(&window, "scandinavia mountains");
    pump_until(|| scope() == ViewScope::Folder(deep.clone()) && count() == 24);
    settle(200);
    assert!(window_shortcut(&window, "<Alt><Shift>Left"));
    pump_until(|| scope() == ViewScope::Collection(prints) && count() == 2);
    settle(200);
    assert!(window_shortcut(&window, "<Alt><Shift>Left"));
    pump_until(|| scope() == ViewScope::Collection(mountains) && count() == 24);
    assert_view_returns(&window, &left);

    // Left with the filter on, it comes back filtered, and clearing the
    // filter still finds the place as it was.
    window.show_inline_search();
    search.set_text("peak-1");
    pump_until(|| count() == 10);
    search.emit_activate();
    settle(300);
    strip.navigate_to(6);
    pump_until(|| strip_view(&window).0 == at(16));
    settle(200);
    let filtered = strip_view(&window);
    assert!(window_shortcut(&window, "<Alt><Shift>Right"));
    pump_until(|| scope() == ViewScope::Collection(prints) && count() == 2);
    assert!(!window.browse_has_search());
    settle(200);
    assert!(window_shortcut(&window, "<Alt><Shift>Left"));
    pump_until(|| scope() == ViewScope::Collection(mountains) && count() == 10);
    assert_view_returns(&window, &filtered);
    assert_eq!(search.text(), "peak-1");
    assert!(pill.is_visible() && !window.search_overlay_visible());
    window.close_browse_search();
    assert_view_returns(&window, &left);

    // A folder comes back the same way, through its own loader.
    assert!(window_shortcut(&window, "<Alt><Shift>Right"));
    pump_until(|| scope() == ViewScope::Collection(prints) && count() == 2);
    settle(200);
    assert!(window_shortcut(&window, "<Alt><Shift>Right"));
    pump_until(|| scope() == ViewScope::Folder(deep.clone()) && count() == 24);
    settle(400);
    strip.navigate_to(14);
    settle(200);
    {
        let mut state = state.borrow_mut();
        let AppState {
            library, selection, ..
        } = &mut *state;
        selection.set_explicit_paths(library, [at(13)]);
    }
    strip.refresh_multi_selection_visuals();
    strip
        .imp()
        .scroll
        .vadjustment()
        .set_value(row * 12.0 + 21.0);
    settle(300);
    let left = strip_view(&window);
    assert!(window.go_in_history(true));
    pump_until(|| scope() == ViewScope::Collection(prints) && count() == 2);
    settle(200);
    assert!(window.go_in_history(false));
    pump_until(|| scope() == ViewScope::Folder(deep.clone()) && count() == 24);
    assert_view_returns(&window, &left);
    window.close();
}

/// The breadcrumb's parts open what they name, through the same openers as
/// the sidebar; history drops what never opened, what is gone and what is
/// disabled, and survives a root that is taken out.
#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn the_breadcrumb_and_history_follow_every_kind_of_place() {
    use super::location::Place;
    let (root, window, mountains, prints) = places_window("breadcrumb");
    let state = window.app_state();
    let scope = || state.borrow().scope.clone();
    let count = || state.borrow().library.image_count();
    let index = state.borrow().library_index.clone().unwrap();
    let deep = root.join("Trips/2024/Scandinavia/Mountains");
    let crumb = |text: &str| {
        find_widgets::<gtk4::Button>(window.upcast_ref())
            .into_iter()
            .find(|button| {
                button.has_css_class("sharpr-crumb")
                    && button.is_mapped()
                    && button
                        .child()
                        .and_downcast::<gtk4::Label>()
                        .is_some_and(|label| label.text() == text)
            })
            .unwrap_or_else(|| panic!("{text} is on the bar: {:?}", shown_trail(&window)))
    };

    // A deep folder: its sidebar row is opened up, its ancestors are named
    // or under `…`, and each one opens.
    window.go_to(&Place::Folder(deep.clone()));
    pump_until(|| scope() == ViewScope::Folder(deep.clone()) && count() == 24);
    settle(300);
    let sidebar = window.imp().sidebar.borrow().clone().unwrap();
    assert_eq!(
        sidebar
            .imp()
            .list_box
            .selected_row()
            .and_downcast::<crate::ui::sidebar::FolderRow>()
            .map(|row| row.path()),
        Some(deep.clone())
    );
    let trail = shown_trail(&window);
    assert_eq!(trail.last().unwrap(), "Mountains", "{trail:?}");
    let more = find_widgets::<gtk4::MenuButton>(window.upcast_ref())
        .into_iter()
        .find(|button| button.has_css_class("sharpr-crumb") && button.is_mapped())
        .expect("the middle of a deep trail is under …");
    more.popup();
    let popover = more.popover().unwrap();
    pump_until(|| popover.is_mapped());
    let hidden = find_widgets::<gtk4::Button>(popover.upcast_ref());
    let trips = hidden
        .iter()
        .find(|button| button.tooltip_text().as_deref() == Some("Go to Trips"))
        .expect("Trips is listed")
        .clone();
    trips.emit_clicked();
    let trips = root.join("Trips");
    pump_until(|| scope() == ViewScope::Folder(trips.clone()));
    pump_until(|| window.imp().folder_open_pending.get().is_none());
    settle(200);
    assert_eq!(shown_trail(&window).last().unwrap(), "Trips");
    crumb("Pictures").emit_clicked();
    pump_until(|| scope() == ViewScope::Folder(root.clone()));
    pump_until(|| window.imp().folder_open_pending.get().is_none());
    settle(100);

    // The open place's own name is the way to the finder.
    crumb("Pictures").emit_clicked();
    pump_until(|| window.sheet_host().unwrap().name() == Some("go-to"));
    window.close_sheet();

    // The Edit Bench is one place of its own (D65).
    let benches = window.listed_workbenches();
    let edit_bench = benches[0].clone();
    assert_eq!(edit_bench.folder.path, root.join("Work"));
    window.go_to(&Place::Workbench(edit_bench.id));
    pump_until(|| scope() == ViewScope::Workbench(edit_bench.id));
    settle(200);
    assert_eq!(shown_trail(&window).last().unwrap(), "Edit Bench");

    // A named Workbench opens as itself, also from its folder.
    let bench = benches
        .iter()
        .find(|bench| bench.folder.path.ends_with("Vestrahorn"))
        .unwrap()
        .clone();
    window.go_to(&Place::Folder(bench.folder.path.clone()));
    pump_until(|| scope() == ViewScope::Workbench(bench.id) && count() == 1);
    settle(200);
    let trail = shown_trail(&window);
    assert!(trail.contains(&"Work".into()) && trail.contains(&"Vestrahorn".into()));

    // A mode's bar has none of it; coming back does.
    let back = window
        .lookup_action("go-back")
        .and_downcast::<gio::SimpleAction>()
        .unwrap();
    let back_button = find_widgets::<gtk4::Button>(window.upcast_ref())
        .into_iter()
        .find(|button| button.action_name().as_deref() == Some("win.go-back"))
        .unwrap();
    assert!(back.is_enabled() && back_button.is_mapped());
    window.enter_table(Some(Default::default()));
    pump_until(|| window.table_active());
    assert!(!back_button.is_mapped());
    assert!(!window.go_in_history(true), "Table keeps its place");
    assert!(!window_shortcut(&window, "<Control>l"));
    assert!(!window.sheet_host().unwrap().is_open());
    gtk4::prelude::WidgetExt::activate_action(&window, "win.table", None).unwrap();
    pump_until(|| !window.table_active());
    settle(200);
    assert!(back_button.is_mapped());
    assert!(shown_trail(&window).contains(&"Vestrahorn".into()));

    // An open overtaken by another never enters the history.
    window.go_to(&Place::Bucket(mountains));
    window.go_to(&Place::Bucket(prints));
    pump_until(|| scope() == ViewScope::Collection(prints) && count() == 2);
    settle(200);
    assert!(window.go_in_history(true));
    pump_until(|| scope() == ViewScope::Workbench(bench.id) && count() == 1);
    // Back before an open has finished: where it started.
    window.go_to(&Place::Bucket(mountains));
    assert!(window.go_in_history(true));
    pump_until(|| scope() == ViewScope::Workbench(bench.id) && count() == 1);
    settle(300);
    assert_eq!(scope(), ViewScope::Workbench(bench.id));
    assert!(window.go_in_history(false), "what was ahead is still ahead");
    pump_until(|| scope() == ViewScope::Collection(prints) && count() == 2);
    settle(200);

    // A deleted bucket is passed over.
    window.go_to(&Place::Bucket(mountains));
    pump_until(|| scope() == ViewScope::Collection(mountains) && count() == 24);
    settle(200);
    index.delete_collection(prints).unwrap();
    let refresh = window
        .imp()
        .refresh_sidebar_collections_cb
        .borrow()
        .clone()
        .unwrap();
    refresh();
    pump_until(|| state.borrow().collections.len() == 4);
    assert!(window.go_in_history(true));
    pump_until(|| scope() == ViewScope::Workbench(bench.id) && count() == 1);
    settle(200);

    // A disabled folder is neither offered nor returned to.
    window.go_to(&Place::Folder(deep.clone()));
    pump_until(|| scope() == ViewScope::Folder(deep.clone()) && count() == 24);
    pump_until(|| window.imp().folder_open_pending.get().is_none());
    settle(200);
    sidebar.change_folder_ignored(deep.clone(), true);
    pump_until(|| state.borrow().disabled_folders.contains(&deep));
    pump_until(|| scope() == ViewScope::Search);
    settle(200);
    assert!(!window
        .recent_places()
        .contains(&Place::Folder(deep.clone())));
    assert_eq!(shown_trail(&window), ["Go to…"], "nothing is open");
    assert!(window.go_in_history(true), "the place before it is");
    pump_until(|| scope() == ViewScope::Workbench(bench.id) && count() == 1);
    window.close();
}

/// AUDIT PR1 decisive check: explicit-one mark survives ListView recycling
/// with distinct preview cursor; explicit zero targets nothing until navigation
/// or Escape; switching folders resets stale anchor so Shift-click extends
/// from the new cursor.
#[test]
#[ignore = "requires isolated GSettings/data directories and an off-screen GTK session"]
fn browse_selection_truthful_recycle_explicit_zero_and_anchor_reset() {
    let root = isolated_fixture("pr1-selection-truthful");
    let folder_a = root.join("Alpha");
    let folder_b = root.join("Beta");
    std::fs::create_dir_all(&folder_a).unwrap();
    std::fs::create_dir_all(&folder_b).unwrap();
    let make = |dir: &Path, name: &str, rgb: [u8; 3]| {
        let p = dir.join(name);
        image::RgbImage::from_pixel(32, 18, image::Rgb(rgb))
            .save(&p)
            .unwrap();
        p
    };
    // 260 images in Alpha so scrolling to the end exceeds GTK4's ~200-item
    // ListView widget pool and forces real factory unbind + recycle.
    for i in 0..260u16 {
        make(
            &folder_a,
            &format!("img-{i:03}.png"),
            [(20 + i * 3) as u8, 80, 140],
        );
    }
    for i in 0..5u8 {
        make(
            &folder_b,
            &format!("beta-{i:02}.png"),
            [140, 20 + i.wrapping_mul(40), 80],
        );
    }

    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Test", root.clone(), FolderMode::TopLevel)
        .unwrap();
    settings.set_active_library_last_folder(Some(folder_a.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.Pr1SelectionTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1024, 600);
    window.present();
    let state = window.app_state();
    pump_until(|| {
        let st = state.borrow();
        window.is_mapped()
            && !st.bucket_migration_pending
            && !st.library.is_loading_folder()
            && st.library.image_count() == 260
    });
    let filmstrip = window.imp().filmstrip.borrow().clone().unwrap();
    let strip = filmstrip.selection_strip().unwrap();
    let [compare, _clear] = strip.shown_buttons();

    let path_a = state.borrow().library.entry_at(0).unwrap().path();
    let path_b = state.borrow().library.entry_at(1).unwrap().path();

    // Helper: inspect bound row classes AND native GtkListItem::is_selected (AT-SPI bit).
    let bound_row_state = |target: &Path| -> Option<(bool, bool, bool)> {
        let mut row = filmstrip.imp().list_view.first_child();
        while let Some(current) = row {
            if let Some(row_box) = current.first_child().and_downcast::<gtk4::Box>() {
                let mut child = row_box.first_child();
                while let Some(c) = child {
                    if let Some(item_box) = c.downcast_ref::<gtk4::Box>() {
                        let matches = unsafe {
                            item_box
                                .data::<PathBuf>("fs-path")
                                .is_some_and(|p| p.as_ref() == target)
                        };
                        if matches {
                            let li_selected = unsafe {
                                item_box
                                    .data::<glib::WeakRef<gtk4::ListItem>>("fs-list-item")
                                    .and_then(|w| w.as_ref().upgrade())
                                    .is_some_and(|li| li.is_selected())
                            };
                            return Some((
                                item_box.has_css_class("multi-selected"),
                                row_box.has_css_class("sharpr-preview-row"),
                                li_selected,
                            ));
                        }
                    }
                    child = c.next_sibling();
                }
            }
            row = current.next_sibling();
        }
        None
    };

    // 1. Decisive recycle check: Preview A, Ctrl-mark B, Ctrl-toggle A off.
    pump_until(|| bound_row_state(&path_a).is_some() && bound_row_state(&path_b).is_some());
    filmstrip.toggle_action_selection_path(&path_b);
    filmstrip.toggle_action_selection_path(&path_a);
    assert_eq!(filmstrip.selected_paths_for_action(), vec![path_b.clone()]);
    pump_until(|| strip.root.is_mapped());
    assert!(
        strip.count_text() == "1 selected" || strip.count_text() == "1",
        "strip must show 1 selected, got {:?}",
        strip.count_text()
    );
    assert!(
        !compare.is_visible(),
        "Compare button must hide when only 1 image is selected"
    );
    assert_eq!(
        bound_row_state(&path_a),
        Some((false, true, false)),
        "A is previewed, not marked, and AT-SPI unselected"
    );
    assert_eq!(
        bound_row_state(&path_b),
        Some((true, false, true)),
        "B is marked, not previewed, and AT-SPI selected"
    );

    // Stepping preview with Alt+Right (navigate_to) must preserve explicit mark B!
    let path_c = state.borrow().library.entry_at(2).unwrap().path();
    filmstrip.navigate_to(2);
    assert_eq!(
        filmstrip.selected_paths_for_action(),
        vec![path_b.clone()],
        "stepping preview must preserve explicit mark B"
    );
    assert_eq!(
        bound_row_state(&path_c),
        Some((false, true, false)),
        "C is now previewed and unmarked"
    );
    assert_eq!(
        bound_row_state(&path_b),
        Some((true, false, true)),
        "B stays marked after stepping preview"
    );
    // Step preview back to A for the recycle check.
    filmstrip.navigate_to(0);

    // Scroll B completely out of the ListView factory pool, then scroll back to top.
    let vadj = filmstrip.imp().scroll.vadjustment();
    pump_until(|| vadj.upper() > vadj.page_size() * 3.0);
    filmstrip
        .imp()
        .list_view
        .scroll_to(259, gtk4::ListScrollFlags::NONE, None);
    vadj.set_value((vadj.upper() - vadj.page_size()).max(0.0));
    pump_until(|| bound_row_state(&path_b).is_none());
    filmstrip
        .imp()
        .list_view
        .scroll_to(0, gtk4::ListScrollFlags::NONE, None);
    vadj.set_value(0.0);
    pump_until(|| bound_row_state(&path_b).is_some() && bound_row_state(&path_a).is_some());
    assert_eq!(
        bound_row_state(&path_b),
        Some((true, false, true)),
        "B must stay visibly marked and AT-SPI selected after factory recycling"
    );
    assert_eq!(
        bound_row_state(&path_a),
        Some((false, true, false)),
        "A must stay previewed and unmarked after factory recycling"
    );
    assert_eq!(filmstrip.selected_paths_for_action(), vec![path_b.clone()]);
    // Opening the keyboard context menu must target B, not preview A.
    assert!(filmstrip.open_context_menu_for_current());
    {
        let menu_ctx = filmstrip.imp().menu_ctx.borrow();
        let ctx = menu_ctx.as_ref().expect("menu context captured");
        assert_eq!(ctx.action_paths, vec![path_b.clone()]);
        assert_eq!(ctx.clicked_path, path_b);
    }
    // Dismiss popover before continuing.
    let mut row = filmstrip.imp().list_view.first_child();
    while let Some(current) = row {
        for pop in find_widgets::<gtk4::PopoverMenu>(&current) {
            pop.popdown();
        }
        row = current.next_sibling();
    }
    filmstrip.take_focus();
    pump_until(|| window.browse_shortcut_allowed());

    // 2. Explicit zero: Ctrl-toggle B off -> targets NOTHING (no fallback to A).
    filmstrip.toggle_action_selection_path(&path_b);
    assert!(
        filmstrip.selected_paths_for_action().is_empty(),
        "explicit zero must target nothing, never fall back to preview A"
    );
    assert_eq!(filmstrip.selected_single_path(), None);
    assert!(
        !filmstrip.open_context_menu_for_current(),
        "keyboard context menu must not open on explicit zero"
    );
    assert!(strip.root.is_visible());
    assert!(
        strip.count_text() == "0 selected" || strip.count_text() == "0",
        "strip must show 0 selected on explicit zero, got {:?}",
        strip.count_text()
    );
    assert!(!compare.is_visible());

    // Escape exits explicit zero and restores implicit preview target A.
    assert!(browse_escape_key(&window));
    assert!(!state.borrow().selection.explicit);
    assert!(!strip.root.is_visible());
    assert_eq!(filmstrip.selected_paths_for_action(), vec![path_a.clone()]);

    // 3. Switching folder clears stale anchor so Shift-click extends from new cursor.
    filmstrip.set_action_selection_to_path(&path_b);
    if let Some(open) = window.imp().open_folder_cb.borrow().as_ref() {
        open(folder_b.clone());
    }
    pump_until(|| {
        let st = state.borrow();
        matches!(&st.scope, ViewScope::Folder(f) if f == &folder_b)
            && !st.library.is_loading_folder()
            && st.library.image_count() == 5
    });
    let beta0 = state.borrow().library.entry_at(0).unwrap().path();
    let beta1 = state.borrow().library.entry_at(1).unwrap().path();
    let beta2 = state.borrow().library.entry_at(2).unwrap().path();
    filmstrip.select_range_to_path(&beta2);
    assert_eq!(
        filmstrip.selected_paths_for_action(),
        vec![beta0, beta1, beta2],
        "Shift-click after folder switch must extend from the new folder's cursor (0..=2)"
    );

    window.close();
}

/// AUDIT PR5 selection contract: single-owner keyboard navigation/extension/
/// shrinking/reversal, Ctrl+arrows + Ctrl+Space, Ctrl+Shift union, text-entry
/// first refusal, pointer arbitration preserving multi-selection through
/// DragSource preparation, and gutter marquee vs row drag separation.
#[test]
#[ignore = "requires isolated GSettings/data directories and an off-screen GTK session"]
fn browse_selection_keyboard_reversal_drag_preservation_and_marquee() {
    let root = isolated_fixture("pr5-selection-contract");
    std::fs::create_dir_all(&root).unwrap();
    for i in 0..8u8 {
        let p = root.join(format!("item-{i:02}.png"));
        image::RgbImage::from_pixel(64, 36, image::Rgb([30 + i * 25, 90, 160]))
            .save(&p)
            .unwrap();
    }

    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Test", root.clone(), FolderMode::TopLevel)
        .unwrap();
    settings.set_active_library_last_folder(Some(root.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.Pr5SelectionTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1024, 600);
    window.present();
    let state = window.app_state();
    pump_until(|| {
        let st = state.borrow();
        window.is_mapped()
            && !st.bucket_migration_pending
            && !st.library.is_loading_folder()
            && st.library.image_count() == 8
    });
    let filmstrip = window.imp().filmstrip.borrow().clone().unwrap();
    let strip = filmstrip.selection_strip().unwrap();
    let p: Vec<PathBuf> = (0..8)
        .map(|i| state.borrow().library.entry_at(i).unwrap().path())
        .collect();
    filmstrip.take_focus();
    pump_until(|| window.browse_shortcut_allowed());

    let none = gdk4::ModifierType::empty();
    let shift = gdk4::ModifierType::SHIFT_MASK;
    let ctrl = gdk4::ModifierType::CONTROL_MASK;
    let ctrl_shift = ctrl | shift;

    // 1. Plain Down -> implicit row 1, anchor=1, preview=1.
    assert_eq!(
        filmstrip.handle_selection_key(gdk4::Key::Down, none),
        glib::Propagation::Stop
    );
    assert!(!state.borrow().selection.explicit);
    assert_eq!(state.borrow().selection.preview_path.as_ref(), Some(&p[1]));
    assert_eq!(state.borrow().selection.anchor_path.as_ref(), Some(&p[1]));
    assert_eq!(filmstrip.selected_paths_for_action(), vec![p[1].clone()]);

    // 2. Shift+Down twice -> explicit {1, 2, 3}, anchor stable at 1.
    assert_eq!(
        filmstrip.handle_selection_key(gdk4::Key::Down, shift),
        glib::Propagation::Stop
    );
    assert_eq!(
        filmstrip.handle_selection_key(gdk4::Key::Down, shift),
        glib::Propagation::Stop
    );
    assert!(state.borrow().selection.explicit);
    assert_eq!(
        filmstrip.selected_paths_for_action(),
        vec![p[1].clone(), p[2].clone(), p[3].clone()]
    );
    assert_eq!(state.borrow().selection.anchor_path.as_ref(), Some(&p[1]));
    assert_eq!(
        state
            .borrow()
            .selection
            .focus_index(&state.borrow().library),
        Some(3)
    );

    // 3. Shift+Up shrinks back to {1, 2}, then reverses across anchor 1 to {0, 1}.
    assert_eq!(
        filmstrip.handle_selection_key(gdk4::Key::Up, shift),
        glib::Propagation::Stop
    );
    assert_eq!(
        filmstrip.selected_paths_for_action(),
        vec![p[1].clone(), p[2].clone()]
    );
    assert_eq!(
        filmstrip.handle_selection_key(gdk4::Key::Up, shift),
        glib::Propagation::Stop
    );
    assert_eq!(filmstrip.selected_paths_for_action(), vec![p[1].clone()]);
    assert_eq!(
        filmstrip.handle_selection_key(gdk4::Key::Up, shift),
        glib::Propagation::Stop
    );
    assert_eq!(
        filmstrip.selected_paths_for_action(),
        vec![p[0].clone(), p[1].clone()]
    );
    assert_eq!(state.borrow().selection.anchor_path.as_ref(), Some(&p[1]));
    assert_eq!(state.borrow().selection.preview_path.as_ref(), Some(&p[0]));

    // 4. Ctrl+Down moves focus ONLY (selection {0, 1} and preview 0 untouched).
    for _ in 0..4 {
        assert_eq!(
            filmstrip.handle_selection_key(gdk4::Key::Down, ctrl),
            glib::Propagation::Stop
        );
    }
    assert_eq!(
        state
            .borrow()
            .selection
            .focus_index(&state.borrow().library),
        Some(4)
    );
    assert_eq!(state.borrow().selection.preview_path.as_ref(), Some(&p[0]));
    assert_eq!(
        filmstrip.selected_paths_for_action(),
        vec![p[0].clone(), p[1].clone()]
    );

    // 5. Ctrl+Space toggles focused row 4 into selection without moving preview.
    assert_eq!(
        filmstrip.handle_selection_key(gdk4::Key::space, ctrl),
        glib::Propagation::Stop
    );
    assert_eq!(
        filmstrip.selected_paths_for_action(),
        vec![p[0].clone(), p[1].clone(), p[4].clone()]
    );
    assert_eq!(state.borrow().selection.preview_path.as_ref(), Some(&p[0]));
    assert_eq!(state.borrow().selection.anchor_path.as_ref(), Some(&p[4]));

    // 6. Ctrl+Shift+Down unions range 4..=5 without moving preview.
    assert_eq!(
        filmstrip.handle_selection_key(gdk4::Key::Down, ctrl_shift),
        glib::Propagation::Stop
    );
    assert_eq!(
        filmstrip.selected_paths_for_action(),
        vec![p[0].clone(), p[1].clone(), p[4].clone(), p[5].clone()]
    );
    assert_eq!(state.borrow().selection.preview_path.as_ref(), Some(&p[0]));

    // 7. Search entry gets first refusal on selection keys.
    window.show_inline_search();
    pump_until(|| window.search_overlay_has_focus());
    assert_eq!(
        filmstrip.handle_selection_key(gdk4::Key::Down, none),
        glib::Propagation::Proceed,
        "text entry must get first refusal before filmstrip selection keys"
    );
    assert_eq!(
        filmstrip.selected_paths_for_action(),
        vec![p[0].clone(), p[1].clone(), p[4].clone(), p[5].clone()]
    );
    window.dismiss_search_overlay(true);
    filmstrip.take_focus();
    pump_until(|| window.browse_shortcut_allowed());

    // 8. Explicit zero via Ctrl+Space on sole remaining row, exited by plain Down.
    filmstrip.apply_pointer_click(2, &p[2], none);
    assert!(!state.borrow().selection.explicit);
    assert_eq!(
        filmstrip.handle_selection_key(gdk4::Key::space, ctrl),
        glib::Propagation::Stop
    );
    assert!(state.borrow().selection.explicit);
    assert!(filmstrip.selected_paths_for_action().is_empty());
    assert_eq!(
        filmstrip.handle_selection_key(gdk4::Key::Down, none),
        glib::Propagation::Stop
    );
    assert!(!state.borrow().selection.explicit);
    assert_eq!(filmstrip.selected_paths_for_action(), vec![p[3].clone()]);

    // 9. Pointer click arbitration: Ctrl+Shift union & Shift replace, plus
    // DragSource preparation on selected vs unselected rows without early collapse.
    filmstrip.apply_pointer_click(1, &p[1], none);
    filmstrip.apply_pointer_click(3, &p[3], shift);
    assert_eq!(
        filmstrip.selected_paths_for_action(),
        vec![p[1].clone(), p[2].clone(), p[3].clone()]
    );
    // Dragging inside the explicit set snapshots the entire set in display order;
    // dragging outside snapshots that row alone.
    {
        let st = state.borrow();
        assert_eq!(
            crate::ui::state::resolve_targets(&st, Some(&p[2])),
            vec![p[1].clone(), p[2].clone(), p[3].clone()]
        );
        assert_eq!(
            crate::ui::state::resolve_targets(&st, Some(&p[5])),
            vec![p[5].clone()]
        );
    }

    // 10. Gutter vs item_box hit geometry, stock rubberband enablement, and
    // disabled `list.select-item` so press-time drag never collapses selection.
    let lv = &filmstrip.imp().list_view;
    assert!(lv.enables_rubberband(), "stock ListView rubberband enabled");
    // Scroll back to top so row 0 is inside the visible viewport for pick().
    filmstrip.imp().scroll.vadjustment().set_value(0.0);
    let first_row_widget = || {
        let mut child = lv.first_child();
        while let Some(c) = child {
            if c.css_name() == "row" && c.height() > 20 {
                if let Some(b) = c.compute_bounds(&filmstrip.imp().scroll) {
                    if b.y() >= 0.0 && b.y() + b.height() <= filmstrip.imp().scroll.height() as f32
                    {
                        return Some(c);
                    }
                }
            }
            child = c.next_sibling();
        }
        None
    };
    pump_until(|| first_row_widget().is_some());
    // Attempting GTK's built-in `list.select-item` action must NOT collapse
    // `{1, 2, 3}` (proving drag press preserves multi-selection).
    let _ = lv.activate_action("list.select-item", Some(&(2u32, false, false).to_variant()));
    assert_eq!(
        filmstrip.selected_paths_for_action(),
        vec![p[1].clone(), p[2].clone(), p[3].clone()],
        "built-in list.select-item must not collapse multi-selection early"
    );
    let first_row = first_row_widget().unwrap();
    let row_bounds = first_row.compute_bounds(lv).unwrap();
    // Leading 10px gutter is outside item_box (DragSource) so marquee starts there.
    let gutter_hit = filmstrip.row_at_point(
        f64::from(row_bounds.x() + 2.0),
        f64::from(row_bounds.y() + row_bounds.height() * 0.5),
    );
    assert!(
        gutter_hit
            .as_ref()
            .is_some_and(|(_, _, hit_item)| !*hit_item),
        "leading gutter must resolve row outside item_box for marquee start: {gutter_hit:?}"
    );
    // Center of thumbnail hits item_box (DragSource) so row drag transfers.
    let item_hit = filmstrip.row_at_point(
        f64::from(row_bounds.x() + row_bounds.width() * 0.5),
        f64::from(row_bounds.y() + row_bounds.height() * 0.5),
    );
    assert!(
        item_hit.as_ref().is_some_and(|(_, _, hit_item)| *hit_item),
        "thumbnail center must hit item_box for row drag: {item_hit:?}"
    );
    assert_eq!(
        gutter_hit.as_ref().map(|(i, p, _)| (*i, p.clone())),
        item_hit.as_ref().map(|(i, p, _)| (*i, p.clone())),
        "gutter and item_box belong to the same row"
    );

    // 11. External GtkMultiSelection update (as GTK rubberband emits) marks
    // explicit=true, updates AT-SPI bit, CSS mark, and strip count.
    filmstrip.apply_pointer_click(0, &p[0], none);
    assert!(!state.borrow().selection.explicit);
    assert!(!strip.root.is_visible());
    let model = state.borrow().selection.model.clone();
    let mask = gtk4::Bitset::new_range(0, 8);
    let band = gtk4::Bitset::new_range(2, 3); // rows 2, 3, 4
    model.set_selection(&band, &mask);
    assert!(
        state.borrow().selection.explicit,
        "external rubberband update must activate explicit selection"
    );
    assert_eq!(
        filmstrip.selected_paths_for_action(),
        vec![p[2].clone(), p[3].clone(), p[4].clone()]
    );
    pump_until(|| strip.root.is_mapped());
    assert!(
        strip.count_text() == "3 selected" || strip.count_text() == "3",
        "strip must show rubberband count, got {:?}",
        strip.count_text()
    );

    // 12. Focus tracks paths across row removals (no stale index skip or wrong
    // Ctrl+Space toggle), and removing the viewed row lands on its neighbour.
    filmstrip.apply_pointer_click(5, &p[5], none);
    assert_eq!(state.borrow().selection.preview_path.as_ref(), Some(&p[5]));
    window.drop_paths_from_view(std::slice::from_ref(&p[2]));
    assert_eq!(
        state
            .borrow()
            .selection
            .focus_index(&state.borrow().library),
        Some(4),
        "focus must follow p[5] down from index 5 to index 4 after removing p[2]"
    );
    assert_eq!(
        filmstrip.handle_selection_key(gdk4::Key::Down, none),
        glib::Propagation::Stop
    );
    assert_eq!(
        state.borrow().selection.preview_path.as_ref(),
        Some(&p[6]),
        "Down after earlier removal must land on p[6] without skipping"
    );

    // Explicit mode + Ctrl+Up focus to p[4] + removal above focus -> Ctrl+Space
    // still toggles p[4], not a shifted neighbour.
    filmstrip.apply_pointer_click(4, &p[5], none);
    assert_eq!(
        filmstrip.handle_selection_key(gdk4::Key::Up, ctrl),
        glib::Propagation::Stop
    );
    assert_eq!(state.borrow().selection.focus_path.as_ref(), Some(&p[4]));
    window.drop_paths_from_view(std::slice::from_ref(&p[0]));
    assert_eq!(
        filmstrip.handle_selection_key(gdk4::Key::space, ctrl),
        glib::Propagation::Stop
    );
    assert!(
        filmstrip.selected_paths_for_action().contains(&p[4]),
        "Ctrl+Space must toggle focused p[4] after row above is removed"
    );

    // Removing the currently viewed row (p[5], currently at index 3 among
    // [p[1], p[3], p[4], p[5], p[6], p[7]]) must advance to its neighbour p[6],
    // not jump back to index 0 (p[1]).
    filmstrip.apply_pointer_click(3, &p[5], none);
    window.drop_paths_from_view(std::slice::from_ref(&p[5]));
    assert_eq!(
        state.borrow().selection.preview_path.as_ref(),
        Some(&p[6]),
        "removing viewed row must land on its neighbour, not jump to row 0"
    );

    window.close();
}

#[test]
#[ignore = "requires isolated GSettings/data directories and an off-screen GTK session"]
fn pixel_copy_after_cut_immediately_cancels_move_even_on_decode_failure() {
    let root = isolated_fixture("pixel-copy-cancels-cut");
    let folder_a = root.join("Source");
    let folder_b = root.join("Target");
    std::fs::create_dir_all(&folder_a).unwrap();
    std::fs::create_dir_all(&folder_b).unwrap();
    let src = folder_a.join("keep.png");
    image::RgbImage::from_pixel(32, 18, image::Rgb([30, 120, 210]))
        .save(&src)
        .unwrap();
    let original_bytes = std::fs::read(&src).unwrap();
    // Corrupt PNG in Target so pixel copy decode fails asynchronously.
    let broken = folder_b.join("broken.png");
    std::fs::write(&broken, b"not-a-valid-png").unwrap();

    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Test", root.clone(), FolderMode::TopLevel)
        .unwrap();
    settings.set_active_library_last_folder(Some(folder_a.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.PixelCopyCancelsCutTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1024, 600);
    window.present();

    let state = window.imp().state.clone();
    pump_until(|| state.borrow().library.image_count() == 1);
    let filmstrip = window.imp().filmstrip.borrow().clone().unwrap();

    // 1. Cut `src` from folder A and wait until the Cut offer is live.
    assert!(window.copy_files(vec![src.clone()], true));
    pump_until(|| {
        window
            .clipboard()
            .formats()
            .contains_type(gdk4::FileList::static_type())
    });

    // 2. Open folder B.
    window.go_to(&super::location::Place::Folder(folder_b.clone()));
    pump_until(|| {
        let st = state.borrow();
        st.scope == ViewScope::Folder(folder_b.clone()) && st.library.image_count() == 1
    });

    // 3. Start Ctrl+C pixel copy on a corrupt image and immediately Ctrl+V
    // before decode completes, then Ctrl+V again after decode fails.
    filmstrip.copy_image_to_clipboard(&broken);
    assert!(window.paste_files());
    settle(400);
    assert!(window.paste_files());
    settle(400);

    // Source must never have been moved out of folder A.
    assert_eq!(std::fs::read(&src).unwrap(), original_bytes);
    assert!(
        !folder_b.join("keep.png").exists(),
        "pixel copy must cancel pending Cut immediately so Paste cannot move files"
    );
    window.close();
}

#[test]
#[ignore = "requires isolated GSettings/data directories and an off-screen GTK session"]
fn focus_outlines_stay_scoped_to_controls_not_containers() {
    let root = isolated_fixture("focus-outlines-scoped");
    std::fs::create_dir_all(&root).unwrap();
    for i in 0..5u8 {
        let p = root.join(format!("img-{i:02}.png"));
        image::RgbImage::from_pixel(64, 36, image::Rgb([40 + i * 25, 70, 110]))
            .save(&p)
            .unwrap();
    }

    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Test", root.clone(), FolderMode::TopLevel)
        .unwrap();
    settings.set_active_library_last_folder(Some(root.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.FocusOutlinesScopedTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1280, 760);
    window.present();

    let state = window.imp().state.clone();
    pump_until(|| window.is_mapped() && state.borrow().library.image_count() == 5);
    let filmstrip = window.imp().filmstrip.borrow().clone().unwrap();
    filmstrip.take_focus();
    window.set_focus_visible(true);
    let shift = gdk4::ModifierType::SHIFT_MASK;
    assert_eq!(
        filmstrip.handle_selection_key(gdk4::Key::Down, shift),
        glib::Propagation::Stop
    );
    assert_eq!(
        filmstrip.handle_selection_key(gdk4::Key::Down, shift),
        glib::Propagation::Stop
    );
    settle(250);

    let out_dir = std::env::var("SHARPR_SHOT_DIR").ok().map(PathBuf::from);
    if let Some(dir) = &out_dir {
        std::fs::create_dir_all(dir).unwrap();
        screenshot(&window, &dir.join("filmstrip-focus.png"));
    }

    // Open Go To (Ctrl+L) with keyboard focus visible.
    assert!(window_shortcut(&window, "<Control>l"));
    let card = work_sheet(&window, "go-to").expect("Ctrl+L opens Go To sheet");
    window.set_focus_visible(true);
    settle(250);

    if let Some(dir) = &out_dir {
        screenshot(&window, &dir.join("goto-focus.png"));
    }

    // Verify Go To sheet card's outer border pixels are not blue accent (#62a0ea).
    let tmp_png = root.join("goto-check.png");
    screenshot(&window, &tmp_png);
    let img = image::open(&tmp_png).unwrap().to_rgb8();
    let bounds = card.compute_bounds(&window).unwrap();
    let top_x = (bounds.x() + bounds.width() * 0.5).round() as u32;
    let top_y = bounds.y().round() as u32;
    let px = img.get_pixel(top_x.min(img.width() - 1), top_y.min(img.height() - 1));
    assert!(
        !(px[2] > 180 && px[0] < 130),
        "Go To sheet card edge must not have blue focus outline, got rgb({},{},{})",
        px[0],
        px[1],
        px[2]
    );

    window.close_sheet();
    window.close();
}

#[test]
#[ignore = "requires isolated GSettings/data directories and an off-screen GTK session"]
fn filter_survives_guide_toggle_overlay_dismiss_and_trash() {
    let root = isolated_fixture("filter-survives-actions");
    let folder = root.join("Mixed");
    std::fs::create_dir_all(&folder).unwrap();
    let make = |name: &str, w: u32, h: u32, rgb: [u8; 3]| {
        let p = folder.join(name);
        image::RgbImage::from_pixel(w, h, image::Rgb(rgb))
            .save(&p)
            .unwrap();
        p
    };
    let _wide1 = make("a-wide1.png", 320, 180, [40, 80, 120]);
    let _wide2 = make("b-wide2.png", 320, 180, [50, 90, 130]);
    let sq1 = make("c-sq1.png", 200, 200, [140, 60, 40]);
    let _sq2 = make("d-sq2.png", 200, 200, [160, 80, 50]);
    let _sq3 = make("e-sq3.png", 200, 200, [180, 100, 60]);

    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Test", root.clone(), FolderMode::TopLevel)
        .unwrap();
    settings.set_active_library_last_folder(Some(folder.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.FilterSurvivesActionsTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1280, 760);
    window.present();

    let state = window.imp().state.clone();
    pump_until(|| window.is_mapped() && state.borrow().library.image_count() == 5);
    let sidebar = window.imp().sidebar.borrow().clone().unwrap();
    pump_until(|| sidebar.listed_folders().contains(&folder));
    sidebar.select_folder(&folder);
    settle(150);

    // 1. Apply "Not 16:9" from the Sort & Filter menu action.
    gtk4::prelude::WidgetExt::activate_action(
        &window,
        "win.add-filter-chip",
        Some(&"-16:9".to_variant()),
    )
    .unwrap();
    pump_until(|| {
        state.borrow().library.image_count() == 3
            && !window.imp().browse_options.borrow().chips.is_empty()
    });

    // 2. Dismiss search overlay (as clicking outside does) and toggle 16:9 Guide.
    window.dismiss_search_overlay(false);
    gtk4::prelude::WidgetExt::activate_action(&window, "win.toggle-guide", None).unwrap();
    settle(300);
    assert!(
        window.imp_viewer().unwrap().guide_visible(),
        "16:9 guide must toggle on"
    );
    assert_eq!(
        state.borrow().library.image_count(),
        3,
        "toggling 16:9 guide must keep the -16:9 filter active"
    );
    assert!(
        !window.imp().browse_options.borrow().chips.is_empty(),
        "filter chip must remain active after toggling 16:9 guide"
    );

    // 3. Focus filmstrip and delete one filtered image; filter must stay at 2.
    let filmstrip = window.imp().filmstrip.borrow().clone().unwrap();
    filmstrip.take_focus();
    settle(100);
    window.trash_paths(vec![sq1.clone()]);
    pump_until(|| !sq1.exists() && state.borrow().library.image_count() == 2);
    settle(300);
    assert_eq!(
        state.borrow().library.image_count(),
        2,
        "deleting a filtered image must keep the -16:9 filter active instead of reloading all 4"
    );
    assert!(
        !window.imp().browse_options.borrow().chips.is_empty(),
        "filter chip must remain active after deleting an image"
    );

    // 4. Redundant open_folder for the same filtered folder must not reset the filter.
    let open = window.imp().open_folder_cb.borrow().clone().unwrap();
    open(folder.clone());
    settle(250);
    assert_eq!(state.borrow().library.image_count(), 2);
    assert!(!window.imp().browse_options.borrow().chips.is_empty());

    window.close();
}

#[test]
#[ignore = "requires isolated GSettings/data directories and an off-screen GTK session"]
fn compare_lone_survivor_shows_location_and_runs_winner_actions() {
    let root = isolated_fixture("compare-winner-actions");
    let folder = root.join("Wallpapers");
    std::fs::create_dir_all(&folder).unwrap();
    let p1 = folder.join("alpha.png");
    let p2 = folder.join("beta.png");
    image::RgbImage::from_pixel(320, 180, image::Rgb([30, 110, 200]))
        .save(&p1)
        .unwrap();
    image::RgbImage::from_pixel(320, 180, image::Rgb([200, 90, 40]))
        .save(&p2)
        .unwrap();
    let orig_bytes = std::fs::read(&p1).unwrap();

    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Test", root.clone(), FolderMode::TopLevel)
        .unwrap();
    settings.set_active_library_last_folder(Some(folder.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.CompareWinnerActionsTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1024, 600);
    window.present();

    let state = window.imp().state.clone();
    pump_until(|| window.is_mapped() && state.borrow().library.image_count() == 2);
    let filmstrip = window.imp().filmstrip.borrow().clone().unwrap();
    filmstrip.select_all();
    assert!(window.compare_selected());
    let page = window.imp().compare_page.borrow().clone().unwrap();
    pump_until(|| window.imp().state.borrow().scope == ViewScope::Compare);

    // Narrow to 1 survivor (alpha.png).
    page.keep(crate::ui::compare_item::Side::Left);
    assert_eq!(page.survivors(), vec![p1.clone()]);
    assert!(page.imp().last_bar.is_visible());
    assert!(page.imp().last_line.is_visible());
    assert!(page.imp().last_actions.is_visible());
    assert!(
        page.imp().last_line.text().contains("Wallpapers"),
        "lone survivor bar must show folder location, got {:?}",
        page.imp().last_line.text()
    );
    assert_eq!(
        page.imp().last_line.tooltip_text().as_deref(),
        Some(p1.to_string_lossy().as_ref())
    );

    // Click "Copy Files" right from the lone-survivor bar -> closes Compare,
    // selects alpha.png in Browse, and puts FileList on the clipboard.
    let copy_btn = find_widgets::<gtk4::Button>(page.imp().last_actions.upcast_ref())
        .into_iter()
        .find(|b| button_text(b) == "Copy Files")
        .expect("Copy Files button on lone survivor bar");
    copy_btn.emit_clicked();
    pump_until(|| window.imp().state.borrow().scope != ViewScope::Compare);
    pump_until(|| {
        window
            .clipboard()
            .formats()
            .contains_type(gdk4::FileList::static_type())
    });
    assert_eq!(filmstrip.selected_paths_for_action(), vec![p1.clone()]);
    assert_eq!(std::fs::read(&p1).unwrap(), orig_bytes);

    // Re-enter Compare, narrow to 1, and exit with Done (Esc) -> focus returns to filmstrip.
    filmstrip.select_all();
    assert!(window.compare_selected());
    pump_until(|| window.imp().state.borrow().scope == ViewScope::Compare);
    page.keep(crate::ui::compare_item::Side::Left);
    page.close();
    pump_until(|| window.imp().state.borrow().scope != ViewScope::Compare);
    let focus = gtk4::prelude::GtkWindowExt::focus(&window);
    assert!(
        focus.is_some_and(|w| w == *filmstrip.upcast_ref::<gtk4::Widget>()
            || w.is_ancestor(filmstrip.upcast_ref::<gtk4::Widget>())),
        "exiting Compare must return keyboard focus to the filmstrip"
    );

    window.close();
}

#[test]
#[ignore = "requires isolated GSettings/data directories and an off-screen GTK session"]
fn context_menu_copy_keeps_folder_and_bucket_scope() {
    let root = isolated_fixture("context-menu-copy-scope");
    let pictures = root.join("Pictures");
    let wallpapers = pictures.join("Wallpapers");
    std::fs::create_dir_all(&wallpapers).unwrap();
    let img = wallpapers.join("alpha.png");
    image::RgbImage::from_pixel(320, 180, image::Rgb([30, 110, 200]))
        .save(&img)
        .unwrap();

    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Test", pictures.clone(), FolderMode::DrillDown)
        .unwrap();
    settings.set_active_library_last_folder(Some(wallpapers.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.ContextMenuCopyScopeTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1600, 900);
    window.present();

    let state = window.imp().state.clone();
    let sidebar = window.imp().sidebar.borrow().clone().unwrap();
    let filmstrip = window.imp().filmstrip.borrow().clone().unwrap();
    let viewer = window.imp_viewer().unwrap();

    let focus_in_filmstrip = || {
        focus_of(&window).is_some_and(|w| {
            w == *filmstrip.upcast_ref::<gtk4::Widget>()
                || w.is_ancestor(filmstrip.upcast_ref::<gtk4::Widget>())
        })
    };
    let find_menu_button = |popover: &gtk4::PopoverMenu, label: &str| {
        find_widgets::<gtk4::Widget>(popover.upcast_ref())
            .into_iter()
            .find(|w| {
                w.type_().name() == "GtkModelButton"
                    && find_widgets::<gtk4::Label>(w)
                        .iter()
                        .any(|l| l.text() == label)
            })
            .unwrap_or_else(|| panic!("menu button {label:?} not found"))
    };

    pump_until(|| {
        window.is_mapped()
            && state.borrow().scope == ViewScope::Folder(wallpapers.clone())
            && state.borrow().library.image_count() == 1
            && sidebar.imp().list_box.row_at_index(1).is_some()
    });
    pump_until(|| viewer.current_path().as_ref() == Some(&img));
    settle(150);

    // 1. Subfolder open: Copy Image from viewer context menu keeps scope and returns focus to filmstrip.
    assert!(filmstrip.open_viewer_menu(&viewer, 40.0, 40.0));
    let viewer_popover = viewer.imp().image_menu.clone();
    pump_until(|| viewer_popover.is_mapped());
    let copy_btn = find_menu_button(&viewer_popover, "Copy Image");
    copy_btn.grab_focus();
    settle(50);
    copy_btn.activate();
    settle(200);
    assert_eq!(
        state.borrow().scope,
        ViewScope::Folder(wallpapers.clone()),
        "Copy Image from viewer menu in subfolder must not jump to Pictures"
    );
    assert!(
        focus_in_filmstrip(),
        "focus after viewer Copy Image must return to filmstrip, got {:?}",
        focus_of(&window)
    );

    // 2. Bucket open: Copy Image from viewer context menu keeps bucket scope and returns focus to filmstrip.
    window.create_collection_with_paths("Art".into(), Vec::new(), vec![img.clone()]);
    pump_until(|| sidebar.imp().collection_list.row_at_index(0).is_some());
    let bucket_row = sidebar.imp().collection_list.row_at_index(0).unwrap();
    let bucket_id = bucket_row
        .downcast_ref::<crate::ui::sidebar::CollectionRow>()
        .unwrap()
        .collection_id();
    sidebar.imp().collection_list.select_row(Some(&bucket_row));
    pump_until(|| {
        state.borrow().scope == ViewScope::Collection(bucket_id)
            && state.borrow().library.image_count() == 1
    });
    pump_until(|| viewer.current_path().as_ref() == Some(&img));
    settle(150);

    assert!(filmstrip.open_viewer_menu(&viewer, 40.0, 40.0));
    pump_until(|| viewer_popover.is_mapped());
    let copy_btn = find_menu_button(&viewer_popover, "Copy Image");
    copy_btn.grab_focus();
    settle(50);
    copy_btn.activate();
    settle(200);
    assert_eq!(
        state.borrow().scope,
        ViewScope::Collection(bucket_id),
        "Copy Image from viewer menu in bucket must not jump to Pictures"
    );
    assert!(
        focus_in_filmstrip(),
        "focus after viewer Copy Image in bucket must return to filmstrip, got {:?}",
        focus_of(&window)
    );

    // 2b. Bucket open: Copy Files from viewer context menu submenu keeps bucket scope and returns focus.
    assert!(filmstrip.open_viewer_menu(&viewer, 40.0, 40.0));
    pump_until(|| viewer_popover.is_mapped());
    let copy_files_btn = find_menu_button(&viewer_popover, "Copy Files");
    copy_files_btn.grab_focus();
    settle(50);
    copy_files_btn.activate();
    settle(200);
    assert_eq!(
        state.borrow().scope,
        ViewScope::Collection(bucket_id),
        "Copy Files from viewer menu in bucket must not jump to Pictures"
    );
    assert!(
        focus_in_filmstrip(),
        "focus after viewer Copy Files in bucket must return to filmstrip, got {:?}",
        focus_of(&window)
    );

    // 3. Bucket open: window TabForward from unset focus (as on Wayland popup close) must not open Pictures.
    gtk4::prelude::GtkWindowExt::set_focus(&window, None::<&gtk4::Widget>);
    window.child_focus(gtk4::DirectionType::TabForward);
    settle(150);
    assert_eq!(
        state.borrow().scope,
        ViewScope::Collection(bucket_id),
        "TabForward into sidebar while in bucket must not open Pictures"
    );
    assert!(
        sidebar.imp().list_box.selected_row().is_none(),
        "TabForward while in bucket must not select a folder row"
    );

    // 4. Bucket open: Copy Image from filmstrip context menu keeps bucket scope and returns focus to filmstrip.
    filmstrip.take_focus();
    settle(50);
    assert!(filmstrip.open_context_menu_for_current());
    let row_popover = find_widgets::<gtk4::PopoverMenu>(filmstrip.upcast_ref())
        .into_iter()
        .find(|p| p.is_visible())
        .expect("visible filmstrip popover");
    pump_until(|| row_popover.is_mapped());
    let copy_btn = find_menu_button(&row_popover, "Copy Image");
    copy_btn.grab_focus();
    settle(50);
    copy_btn.activate();
    settle(200);
    assert_eq!(
        state.borrow().scope,
        ViewScope::Collection(bucket_id),
        "Copy Image from filmstrip menu in bucket must not jump to Pictures"
    );
    assert!(
        focus_in_filmstrip(),
        "focus after filmstrip Copy Image must return to filmstrip, got {:?}",
        focus_of(&window)
    );

    // 5. Bucket open: Add to Bucket… from viewer menu opens its picker and keeps focus there,
    // then closing the picker returns focus to filmstrip without leaving the bucket.
    assert!(filmstrip.open_viewer_menu(&viewer, 40.0, 40.0));
    pump_until(|| viewer_popover.is_mapped());
    let bucket_btn = find_menu_button(&viewer_popover, "Add to Bucket…");
    bucket_btn.grab_focus();
    settle(50);
    bucket_btn.activate();
    settle(150);
    let picker = find_widgets::<gtk4::Popover>(window.upcast_ref())
        .into_iter()
        .find(|p| p.has_css_class("sharpr-picker") && p.is_visible())
        .expect("Add to Bucket picker popover must open");
    picker.popdown();
    settle(150);
    assert_eq!(state.borrow().scope, ViewScope::Collection(bucket_id));
    assert!(
        focus_in_filmstrip(),
        "focus after Add to Bucket picker closes must return to filmstrip, got {:?}",
        focus_of(&window)
    );

    // 6. Subfolder open: Rename… from viewer menu opens the modal sheet and keeps focus in it.
    sidebar.clear_collection_selection();
    sidebar.select_folder(&wallpapers);
    window.imp().open_folder_cb.borrow().as_ref().unwrap()(wallpapers.clone());
    pump_until(|| {
        state.borrow().scope == ViewScope::Folder(wallpapers.clone())
            && state.borrow().library.image_count() == 1
    });
    assert!(filmstrip.open_viewer_menu(&viewer, 40.0, 40.0));
    pump_until(|| viewer_popover.is_mapped());
    let rename_btn = find_menu_button(&viewer_popover, "Rename…");
    rename_btn.grab_focus();
    settle(50);
    rename_btn.activate();
    pump_until(|| window.has_modal_sheet());
    settle(100);
    assert!(
        focus_of(&window)
            .is_some_and(|w| w.type_().name() == "GtkText" || w.type_().name() == "GtkEntry"),
        "Rename… must keep focus on the rename entry, got {:?}",
        focus_of(&window)
    );
    window.close_sheet();
    pump_until(|| !window.has_modal_sheet());

    // 7. No sidebar row selected (e.g. Search / unselected): TabForward into sidebar must not open Pictures.
    sidebar.clear_folder_selection();
    sidebar.clear_collection_selection();
    gtk4::prelude::GtkWindowExt::set_focus(&window, None::<&gtk4::Widget>);
    window.child_focus(gtk4::DirectionType::TabForward);
    settle(150);
    assert_eq!(
        state.borrow().scope,
        ViewScope::Folder(wallpapers),
        "TabForward with no sidebar row selected must not open Pictures"
    );
    assert!(
        sidebar.imp().list_box.selected_row().is_none(),
        "focusing fallback folder row must not select it"
    );

    window.close();
}

/// D59 live: every `upscaled` preset in `SHARPR_COMFY_TEST_PRESETS` shows in
/// the Work menu, runs from the window against `SHARPR_COMFY_TEST_URL`, and
/// lands a 4K result beside the original in its Edit Bench workspace, one
/// after another on the same original. Skips without the server variables.
#[test]
#[ignore = "requires isolated GSettings/data directories, a graphical session and a LAN ComfyUI server"]
fn comfy_upscales_land_on_the_edit_bench_live() {
    let (Ok(url), Ok(presets), Ok(image)) = (
        std::env::var("SHARPR_COMFY_TEST_URL"),
        std::env::var("SHARPR_COMFY_TEST_PRESETS"),
        std::env::var("SHARPR_COMFY_TEST_IMAGE"),
    ) else {
        eprintln!("skipped: set SHARPR_COMFY_TEST_URL, _PRESETS and _IMAGE");
        return;
    };
    let pump_for = |secs: u64, mut done: Box<dyn FnMut() -> bool + '_>| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(secs);
        while !done() {
            assert!(
                std::time::Instant::now() < deadline,
                "ComfyUI run did not finish"
            );
            let context = glib::MainContext::default();
            while context.pending() {
                context.iteration(false);
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    };
    let root = isolated_fixture("comfy-live");
    let (photos, work) = (root.join("Photos"), root.join("Work"));
    std::fs::create_dir_all(&photos).unwrap();
    let ext = Path::new(&image).extension().unwrap().to_owned();
    let source = photos.join("peak").with_extension(&ext);
    std::fs::copy(&image, &source).unwrap();
    let original = std::fs::read(&source).unwrap();
    let (w, h) = image::image_dimensions(&source).unwrap();

    // Presets go to the isolated config dir, never the user's.
    let dir = crate::comfy::presets_dir().unwrap();
    assert!(dir.starts_with(std::env::var("XDG_CONFIG_HOME").unwrap()));
    std::fs::create_dir_all(&dir).unwrap();
    for entry in std::fs::read_dir(&presets).unwrap().flatten() {
        if !entry.path().is_file() {
            continue;
        }
        std::fs::copy(entry.path(), dir.join(entry.file_name())).unwrap();
    }
    let upscalers: Vec<_> = crate::comfy::discover_presets(&dir)
        .into_iter()
        .map(Result::unwrap)
        .filter(|p| p.output_subfolder == "upscaled")
        .collect();
    assert!(
        upscalers.len() >= 2,
        "need two upscale presets to switch between"
    );

    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Live", root.clone(), FolderMode::DrillDown)
        .unwrap();
    settings.set_workbench_root(&work).unwrap();
    settings.set_workbench_bridge_enabled(true);
    settings.set_workbench_bridge_url(&url);
    settings.set_active_library_last_folder(Some(photos.clone()));
    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1024, 600);
    window.present();
    let state = window.app_state();
    pump_until(|| window.is_mapped() && state.borrow().library.image_count() == 1);

    // Both upscalers are in the menu, by label.
    let labels = || -> Vec<String> {
        window
            .comfy_menu_presets()
            .into_iter()
            .map(|(_, label, _)| label)
            .collect()
    };
    pump_until(|| upscalers.iter().all(|p| labels().contains(&p.label)));

    let staged = work.join("peak/originals/peak").with_extension(&ext);
    let outputs = || -> Vec<PathBuf> {
        let mut v: Vec<_> = std::fs::read_dir(work.join("peak/upscaled"))
            .map(|e| {
                e.filter_map(Result::ok)
                    .map(|e| e.path())
                    .filter(|p| !p.to_string_lossy().contains(".tmp"))
                    .collect()
            })
            .unwrap_or_default();
        v.sort();
        v
    };
    let listed = || -> Vec<PathBuf> {
        let st = state.borrow();
        (0..st.library.image_count())
            .filter_map(|i| st.library.entry_at(i))
            .map(|entry| entry.path())
            .collect()
    };
    let shots = root.with_extension("captures");
    std::fs::create_dir_all(&shots).unwrap();
    for (n, preset) in upscalers.iter().enumerate() {
        // The first run starts in Browse; later ones re-run the staged original.
        let target = if n == 0 {
            source.clone()
        } else {
            staged.clone()
        };
        let before = outputs();
        let started = std::time::Instant::now();
        window.request_run_comfy_preset(&preset.id, target);
        pump_for(
            900,
            Box::new(|| outputs().len() == n + 1 && listed().len() == n + 2),
        );
        let out = outputs().into_iter().find(|p| !before.contains(p)).unwrap();
        let dims = image::image_dimensions(&out).unwrap();
        eprintln!(
            "{}: {} {}x{} in {:.1} s",
            preset.label,
            out.display(),
            dims.0,
            dims.1,
            started.elapsed().as_secs_f64()
        );
        assert_eq!(
            dims,
            crate::comfy::tests::target_4k(w, h),
            "{}",
            preset.label
        );
        assert!(listed().contains(&out) && listed().contains(&staged));
        assert_eq!(
            std::fs::read(&staged).unwrap(),
            original,
            "original changed"
        );
        settle(300);
        screenshot(
            &window,
            &shots.join(format!("bench-after-{}.png", preset.id)),
        );
    }
    assert!(!source.exists(), "the original moved to its workspace");
    window.close();
}

/// D68: Crop presets (16:9, Phone / Galaxy S25 6:13, Free, More), portrait /
/// landscape turning, Crop for Phone (`Ctrl+Alt+G`) on Browse and Table,
/// bordered content-box framing, Edit Bench `Phone Crop` lineage, and
/// 1024×600 / 1440×900 dark + high-contrast header fit checks.
#[test]
#[ignore]
fn crop_presets_phone_orientation_and_layout() {
    let root = isolated_fixture("crop-presets-d68");
    let bench_root = root.join("Sharpr Edits");
    std::fs::create_dir_all(&bench_root).unwrap();
    // 1. Wide 16:9 landscape (640×360) with a bright feature on the right.
    let wide_path = root.join("landscape.png");
    {
        let mut img = image::RgbImage::from_pixel(640, 360, image::Rgb([30, 42, 58]));
        for y in 40..320 {
            for x in 420..600 {
                let c = if (x + y) % 4 == 0 { 235 } else { 70 };
                img.put_pixel(x, y, image::Rgb([c, 190, 95]));
            }
        }
        img.save(&wide_path).unwrap();
    }
    let original_bytes = std::fs::read(&wide_path).unwrap();

    // 2. Bordered image (480×360 with 60 px pure black bars on all four sides,
    //    leaving a 360×240 textured content box).
    let bordered_path = root.join("bordered.png");
    {
        let mut img = image::RgbImage::from_pixel(480, 360, image::Rgb([0, 0, 0]));
        for y in 60..300 {
            for x in 60..420 {
                let r = ((x * 5 + y * 3) % 200 + 40) as u8;
                let g = ((x * 2 + y * 7) % 180 + 50) as u8;
                let b = ((x + y * 11) % 160 + 60) as u8;
                img.put_pixel(x, y, image::Rgb([r, g, b]));
            }
        }
        img.save(&bordered_path).unwrap();
    }

    gtk4::init().unwrap();
    crate::register_resources();
    let mut settings = AppSettings::load();
    settings.libraries.clear();
    settings
        .add_library("Test", root.clone(), FolderMode::TopLevel)
        .unwrap();
    settings.set_workbench_root(&bench_root).unwrap();
    settings.set_active_library_last_folder(Some(root.clone()));
    settings.set_crop_output_format(crate::export::OutputFormat::Original);

    let app = gtk4::Application::builder()
        .application_id("io.github.hebbihebb.Sharpr.GtkTest")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.register(None::<&gio::Cancellable>).unwrap();
    let window = SharprWindow::new(&app);
    window.set_default_size(1024, 600);
    window.present();
    pump_until(|| window.is_mapped() && window.app_state().borrow().library.image_count() == 2);

    let viewer = window.imp_viewer().unwrap();
    let strip = window.imp().filmstrip.borrow().clone().unwrap();
    let header = window.imp().presentation_header.borrow().clone().unwrap();
    let shots = std::env::var_os("SHARPR_CROP_SCREENSHOT_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.parent().unwrap().to_path_buf());
    std::fs::create_dir_all(&shots).unwrap();

    // Outside a workspace: neither Crop Copy… nor Crop for Phone… in image menu (D66).
    viewer.load_image(wide_path.clone());
    pump_until(|| {
        viewer.current_path().as_ref() == Some(&wide_path)
            && viewer.imp().picture.paintable().is_some()
    });
    settle(150);
    assert!(strip.open_viewer_menu(&viewer, 50.0, 50.0));
    let outside_labels: Vec<_> = menu_rows(&viewer.imp().image_menu.menu_model().unwrap())
        .into_iter()
        .map(|(l, _)| l)
        .collect();
    viewer.imp().image_menu.popdown();
    assert!(!outside_labels.iter().any(|l| l == "Crop for Phone…"));

    // Turn on the 16:9 guide, then open Crop Copy: guide seeds 16:9; P -> D restores guide.
    assert!(window_shortcut(&window, "<Control>g"));
    pump_until(|| viewer.guide_visible() && viewer.guide_frame().is_some());
    assert!(window_shortcut(&window, "<Control><Shift>g"));
    pump_until(|| window.crop_session().is_some());
    let crop = window.crop_session().unwrap();
    assert_eq!(crop.preset(), crate::ui::crop_mode::CropPreset::Wide);
    let guide_rect = crop.rect();
    let none = gdk4::ModifierType::empty();
    let shift = gdk4::ModifierType::SHIFT_MASK;

    // Layout fit check at 1024×600 (worst case: Original format + To Edit Bench…)
    // in dark and high contrast, plus 1440×900 wide screenshots.
    let assert_bar_fits = |tag: &str| {
        settle(300);
        let save = find_widgets::<gtk4::Button>(header.upcast_ref())
            .into_iter()
            .find(|b| button_text(b) == "Save Copy")
            .unwrap();
        let sb = save.compute_bounds(&window).unwrap();
        assert!(
            sb.y() < 42.0 && sb.x() + sb.width() <= window.width() as f32 + 1.0,
            "{tag}: Save Copy overflowed header: {sb:?} in width {}",
            window.width()
        );
        let turn = find_widgets::<gtk4::Button>(header.upcast_ref())
            .into_iter()
            .find(|b| b.icon_name().as_deref() == Some("sharpr-turn-symbolic"))
            .unwrap();
        let format_dd = find_widgets::<gtk4::DropDown>(header.upcast_ref())
            .into_iter()
            .find(|d| d.widget_name() == "output-format")
            .unwrap();
        let tb = turn.compute_bounds(&window).unwrap();
        let fb = format_dd.compute_bounds(&window).unwrap();
        assert!(
            tb.x() + tb.width() < fb.x(),
            "{tag}: start group ({tb:?}) collided with end group ({fb:?})"
        );
    };

    assert_bar_fits("dark-1024-wide");
    screenshot(&window, &shots.join("crop-d68-1024-dark-wide.png"));

    // P switches to Phone (exact 6:13 portrait); X turns Phone to 13:6 landscape;
    // D restores the untouched 16:9 guide rect.
    assert_eq!(
        window.handle_mode_key(gdk4::Key::p, none),
        glib::Propagation::Stop
    );
    assert_eq!(crop.preset(), crate::ui::crop_mode::CropPreset::Phone);
    assert!(!crop.turned());
    let phone_r = crop.rect();
    assert_eq!(phone_r.width * 13, phone_r.height * 6);
    assert_bar_fits("dark-1024-phone");
    screenshot(&window, &shots.join("crop-d68-1024-dark-phone.png"));

    // High contrast check at 1024×600 with Phone active.
    window.add_css_class("sharpr-high-contrast");
    assert_bar_fits("hc-1024-phone");
    screenshot(&window, &shots.join("crop-d68-1024-hc-phone.png"));
    window.remove_css_class("sharpr-high-contrast");

    // Wide 1440×900 check with Phone active.
    window.set_default_size(1440, 900);
    settle(250);
    assert_bar_fits("dark-1440-phone");
    screenshot(&window, &shots.join("crop-d68-1440-dark-phone.png"));

    // Back to D (16:9) while untouched restores the exact guide rectangle.
    assert_eq!(
        window.handle_mode_key(gdk4::Key::d, none),
        glib::Propagation::Stop
    );
    assert_eq!(crop.preset(), crate::ui::crop_mode::CropPreset::Wide);
    assert_eq!(crop.rect(), guide_rect);

    // X turns 16:9 -> 9:16 portrait; label becomes "9:16".
    assert_eq!(
        window.handle_mode_key(gdk4::Key::x, none),
        glib::Propagation::Stop
    );
    assert!(crop.turned());
    assert_eq!(crop.rect().width * 16, crop.rect().height * 9);
    let wide_toggle = find_widgets::<gtk4::ToggleButton>(header.upcast_ref())
        .into_iter()
        .find(|b| b.label().as_deref() == Some("9:16"));
    assert!(wide_toggle.is_some(), "turned 16:9 toggle reads 9:16");

    // Phone + X turns to 13:6 landscape; Shift+Left resizes by 1 unit and
    // Alt+Shift+Left resizes by 10× that step, both keeping exact 13:6.
    assert_eq!(
        window.handle_mode_key(gdk4::Key::p, none),
        glib::Propagation::Stop
    );
    assert_eq!(
        window.handle_mode_key(gdk4::Key::x, none),
        glib::Propagation::Stop
    );
    assert!(crop.turned());
    let phone_land = crop.rect();
    assert_eq!(phone_land.width * 6, phone_land.height * 13);
    assert_eq!(
        window.handle_mode_key(gdk4::Key::Left, shift),
        glib::Propagation::Stop
    );
    let phone_shrunk = crop.rect();
    let one_step = phone_land.width - phone_shrunk.width;
    assert!(one_step > 0 && phone_shrunk.width * 6 == phone_shrunk.height * 13);
    assert_eq!(
        window.handle_mode_key(gdk4::Key::Left, shift | gdk4::ModifierType::ALT_MASK),
        glib::Propagation::Stop
    );
    let phone_big_shrunk = crop.rect();
    assert_eq!(phone_big_shrunk.width * 6, phone_big_shrunk.height * 13);
    assert_eq!(
        phone_shrunk.width - phone_big_shrunk.width,
        one_step * 10,
        "Alt+Shift resizes by 10× a normal Shift step"
    );

    // More popover: open it, activate Ultrawide, dismiss, verify arrow nudges
    // immediately after focus returns; also verify Square dims Turn.
    let more = find_widgets::<gtk4::MenuButton>(header.upcast_ref())
        .into_iter()
        .find(|b| b.label().as_deref() == Some("More"))
        .unwrap();
    let more_popover = more.popover().unwrap();
    more.popup();
    pump_until(|| more_popover.is_mapped());
    gtk4::prelude::WidgetExt::activate_action(
        &more,
        "crop.preset",
        Some(&"ultrawide".to_variant()),
    )
    .unwrap();
    more.popdown();
    pump_until(|| !more_popover.is_mapped());
    settle(50);
    assert_eq!(crop.preset(), crate::ui::crop_mode::CropPreset::Ultrawide);
    assert_eq!(crop.rect().width * 18, crop.rect().height * 43);
    assert!(more.has_css_class("active"));
    assert_eq!(more.label().as_deref(), Some("21:9"));
    let before_nudge = crop.rect();
    assert_eq!(
        window.handle_mode_key(gdk4::Key::Down, none),
        glib::Propagation::Stop
    );
    assert!(
        crop.rect().y > before_nudge.y,
        "arrow key nudges immediately after More popover closes"
    );
    screenshot(&window, &shots.join("crop-d68-1440-dark-ultrawide.png"));

    gtk4::prelude::WidgetExt::activate_action(&more, "crop.preset", Some(&"square".to_variant()))
        .unwrap();
    assert_eq!(crop.preset(), crate::ui::crop_mode::CropPreset::Square);
    assert_eq!(crop.rect().width, crop.rect().height);
    let turn = find_widgets::<gtk4::Button>(header.upcast_ref())
        .into_iter()
        .find(|b| b.icon_name().as_deref() == Some("sharpr-turn-symbolic"))
        .unwrap();
    assert!(!turn.is_sensitive(), "Turn is dimmed on 1:1 Square");

    // F switches to Free leaving the square rect intact and Turn dimmed.
    let sq = crop.rect();
    assert_eq!(
        window.handle_mode_key(gdk4::Key::f, none),
        glib::Propagation::Stop
    );
    assert_eq!(crop.preset(), crate::ui::crop_mode::CropPreset::Free);
    assert_eq!(crop.rect(), sq);
    assert!(!turn.is_sensitive(), "Turn is dimmed on Free");

    let canvas_weak = crop.canvas().downgrade();
    let turn_weak = turn.downgrade();
    drop(turn);
    drop(more);
    drop(more_popover);
    crop.close();
    drop(crop);
    pump_until(|| window.crop_session().is_none());
    settle(100);
    assert!(
        canvas_weak.upgrade().is_none() && turn_weak.upgrade().is_none(),
        "closing Crop releases canvas and header controls with no reference cycle"
    );

    // Bordered image + Ctrl+Alt+G (Crop for Phone) opens at Fit inside the content box.
    viewer.load_image(bordered_path.clone());
    pump_until(|| {
        viewer.current_path().as_ref() == Some(&bordered_path)
            && viewer.imp().picture.paintable().is_some()
    });
    settle(150);
    crate::ui::crop_mode::start(
        &window,
        bordered_path.clone(),
        crate::ui::crop_mode::CropStart::Phone,
    );
    pump_until(|| window.crop_session().is_some());
    let crop = window.crop_session().unwrap();
    assert_eq!(crop.preset(), crate::ui::crop_mode::CropPreset::Phone);
    assert_eq!(crop.view(), crate::ui::crop_view::CropView::fit((480, 360)));
    let br = crop.rect();
    assert_eq!(br.width * 13, br.height * 6);
    assert!(
        br.x >= 58 && br.y >= 58 && br.x + br.width <= 422 && br.y + br.height <= 302,
        "Phone crop stayed inside detected content box: {br:?}"
    );
    crop.close();
    pump_until(|| window.crop_session().is_none());

    // Ctrl+Alt+G on landscape.png (even while 16:9 guide is on) opens Phone at Fit and
    // saves an exact 6:13 PNG onto the Edit Bench with "Phone Crop" lineage.
    window.select_path(&wide_path);
    viewer.load_image(wide_path.clone());
    pump_until(|| {
        viewer.current_path().as_ref() == Some(&wide_path)
            && viewer.imp().picture.paintable().is_some()
    });
    assert!(viewer.guide_visible(), "16:9 guide is still active");
    assert!(window_shortcut(&window, "<Control><Alt>g"));
    pump_until(|| window.crop_session().is_some());
    let crop = window.crop_session().unwrap();
    assert_eq!(crop.preset(), crate::ui::crop_mode::CropPreset::Phone);
    assert_eq!(crop.view(), crate::ui::crop_view::CropView::fit((640, 360)));
    let saved_rect = crop.rect();
    assert_eq!(saved_rect.width * 13, saved_rect.height * 6);
    crop.save();
    pump_until(|| window.crop_session().is_none());

    let cropped_dir = bench_root.join("landscape").join("cropped");
    let staged_orig = bench_root
        .join("landscape")
        .join("originals")
        .join("landscape.png");
    let find_crop = || {
        std::fs::read_dir(&cropped_dir).ok().and_then(|entries| {
            entries
                .filter_map(Result::ok)
                .map(|e| e.path())
                .find(|p| !p.file_name().unwrap().to_string_lossy().starts_with('.'))
        })
    };
    pump_until(|| find_crop().is_some() && staged_orig.exists());
    let phone_out = find_crop().unwrap();
    assert_eq!(
        image::image_dimensions(&phone_out).unwrap(),
        (saved_rect.width, saved_rect.height)
    );
    assert_eq!(
        std::fs::read(&staged_orig).unwrap(),
        original_bytes,
        "original bytes are untouched"
    );
    let lineage = window
        .app_state()
        .borrow()
        .library_index
        .as_ref()
        .unwrap()
        .edit_lineage_for_output(&phone_out)
        .unwrap()
        .expect("lineage recorded");
    assert_eq!(lineage.op_label, "Phone Crop");

    // Inside the workspace, image menu shows Crop for Phone… directly under Crop Copy….
    pump_until(|| viewer.current_path().as_ref() == Some(&phone_out));
    settle(150);
    assert!(strip.open_viewer_menu(&viewer, 50.0, 50.0));
    let inside_labels: Vec<_> = menu_rows(&viewer.imp().image_menu.menu_model().unwrap())
        .into_iter()
        .map(|(l, _)| l)
        .collect();
    viewer.imp().image_menu.popdown();
    let crop_pos = inside_labels
        .iter()
        .position(|l| l == "Crop Copy…")
        .expect("Crop Copy… in workspace menu");
    assert_eq!(
        inside_labels.get(crop_pos + 1).map(String::as_str),
        Some("Crop for Phone…"),
        "Crop for Phone… sits directly under Crop Copy…: {inside_labels:?}"
    );

    // Table Mode: unrelated Ctrl+Alt combos (Ctrl+Alt+D, Ctrl+Alt+X) do NOT
    // fire Duplicate or Cut; Ctrl+Alt+G opens Crop for Phone for the selected card.
    window.enter_table_with_targets(vec![staged_orig.clone()]);
    pump_until(|| window.table_active());
    let table = window.table().unwrap();
    table
        .page
        .canvas
        .select_paths(std::slice::from_ref(&staged_orig), Some(&staged_orig));
    settle(150);
    let ctrl_alt = gdk4::ModifierType::CONTROL_MASK | gdk4::ModifierType::ALT_MASK;
    assert_eq!(
        window.handle_mode_key(gdk4::Key::d, ctrl_alt),
        glib::Propagation::Proceed,
        "Ctrl+Alt+D must not trigger Table Duplicate"
    );
    assert_eq!(
        window.handle_mode_key(gdk4::Key::x, ctrl_alt),
        glib::Propagation::Proceed,
        "Ctrl+Alt+X must not trigger Table Cut"
    );
    assert_eq!(
        window.handle_mode_key(gdk4::Key::g, ctrl_alt),
        glib::Propagation::Stop
    );
    pump_until(|| window.crop_session().is_some());
    let table_crop = window.crop_session().unwrap();
    assert_eq!(table_crop.preset(), crate::ui::crop_mode::CropPreset::Phone);
    table_crop.close();
    pump_until(|| window.crop_session().is_none());

    window.close();
}
