//! Preferences as a sharp in-window darkroom sheet (D46, D58).
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::subclass::prelude::ObjectSubclassIsExt;

use crate::ui::sheet_host::Sheet;
use crate::ui::sheets::{self, Row, Section};
use crate::ui::window::SharprWindow;

/// Sheet name in `SheetHost` (checked by `library_root_chooser_allowed`).
pub const NAME: &str = "preferences";

/// Presents the Preferences sheet inside `parent`'s sheet host.
pub fn present(parent: &SharprWindow) {
    let (root, body, _) = sheets::scrollable_sheet(parent, "Preferences", 560, 480);

    // ── Library Roots ────────────────────────────────────────────────────────
    let add = sheets::flat_btn("Add…", Some("Add another library root"));
    add.set_action_name(Some("win.add-library-root"));

    let library_section = Section::new(
        Some("Library Roots"),
        Some(
            "Browse these folders and all their subfolders. Turning a root off or \
             removing it never touches its files.",
        ),
        Some(&add),
    );
    body.append(&library_section.root);

    // Retain row controls while a root's on/off state changes, including
    // keyboard focus on its switch. Only a changed root list needs rebuilding.
    let rows: Rc<RefCell<Vec<LibraryRootRow>>> = Rc::default();
    let shown: Rc<RefCell<Option<RootsShown>>> = Rc::default();
    let refresh = {
        let list = library_section.list.downgrade();
        let parent = parent.downgrade();
        move || {
            let (Some(list), Some(parent)) = (list.upgrade(), parent.upgrade()) else {
                return false;
            };
            let now = roots_shown(&parent);
            let same_roots = shown.borrow().as_ref().is_some_and(|previous| {
                previous.len() == now.len() && previous.iter().zip(&now).all(|(a, b)| a.0 == b.0)
            });
            if same_roots {
                for (row, (_, enabled)) in rows.borrow().iter().zip(&now) {
                    row.syncing.set(true);
                    row.switch.set_active(*enabled);
                    row.syncing.set(false);
                }
                *shown.borrow_mut() = Some(now);
                return true;
            }
            for row in rows.borrow_mut().drain(..) {
                list.remove(&row.row);
            }
            for (index, (root, enabled)) in now.iter().enumerate() {
                let row = root_row(&parent, root, *enabled, index == 0, now.len() > 1);
                list.append(&row.row);
                rows.borrow_mut().push(row);
            }
            *shown.borrow_mut() = Some(now);
            true
        }
    };
    refresh();
    gtk4::glib::timeout_add_seconds_local(1, move || {
        if refresh() {
            gtk4::glib::ControlFlow::Continue
        } else {
            gtk4::glib::ControlFlow::Break
        }
    });

    // ── Visual Search ────────────────────────────────────────────────────────
    body.append(&build_visual_search_section(parent));

    // ── Edits ────────────────────────────────────────────────────────────────
    body.append(&build_edit_buckets_section(parent));

    // ── ComfyUI Workbench Bridge (D59) ───────────────────────────────────────
    body.append(&build_comfy_bridge_section(parent));

    let sheet = Sheet::new(NAME, "Preferences", &root);
    parent.present_sheet(sheet);
}

fn build_visual_search_section(parent: &SharprWindow) -> gtk4::Box {
    let section = Section::new(
        Some("Visual Search"),
        Some(
            "Find images by describing them. Indexing runs in the background at the lowest \
             priority; Main Menu → Library → Library Overview shows its progress.",
        ),
        None::<&gtk4::Widget>,
    );
    let (row, switch) = sheets::switch_row(
        "Use Graphics Card",
        Some(&gpu_subtitle()),
        parent.app_state().borrow().settings.visual_search_gpu,
    );
    {
        let parent = parent.clone();
        switch.connect_active_notify(move |switch| {
            parent.set_visual_search_gpu(switch.is_active());
        });
    }
    section.add(&row);
    section.root
}

fn build_edit_buckets_section(parent: &SharprWindow) -> gtk4::Box {
    let section = Section::new(Some("Edits"), None, None::<&gtk4::Widget>);
    let (row, switch) = sheets::switch_row(
        "Collect Edits in Buckets",
        Some(
            "Crop Copy, export and Duplicate add the original and the copy to \
             Edits › Cropped, Exported or Duplicated, ready to compare",
        ),
        parent.app_state().borrow().settings.edit_buckets,
    );
    {
        let parent = parent.clone();
        switch.connect_active_notify(move |switch| {
            parent
                .app_state()
                .borrow_mut()
                .settings
                .set_edit_buckets(switch.is_active());
        });
    }
    section.add(&row);
    section.root
}

fn build_comfy_bridge_section(parent: &SharprWindow) -> gtk4::Box {
    let section = Section::new(
        Some("ComfyUI Workbench Bridge"),
        Some(
            "Opt-in LAN bridge for external workflows (SeedVR2 upscaling, diffusion cleanup). \
             Export API-format JSON workflows from ComfyUI into the presets folder; outputs land \
             in your Workbench automatically.",
        ),
        None::<&gtk4::Widget>,
    );

    let (enabled_row, enabled_switch) = sheets::switch_row(
        "Enable LAN ComfyUI Bridge",
        Some("Off by default. Connects only to private LAN or loopback http:// servers."),
        parent
            .app_state()
            .borrow()
            .settings
            .workbench_bridge_enabled(),
    );
    {
        let parent = parent.clone();
        enabled_switch.connect_active_notify(move |switch| {
            parent
                .app_state()
                .borrow()
                .settings
                .set_workbench_bridge_enabled(switch.is_active());
            parent.refresh_comfy_presets_async();
        });
    }
    section.add(&enabled_row);

    // Server URL row: label + inline text entry
    let url_row = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    url_row.add_css_class("sharpr-row");
    let url_label = gtk4::Label::new(Some("Server URL"));
    url_label.add_css_class("sharpr-row-subtitle");
    url_label.set_xalign(0.0);
    let url_entry = gtk4::Entry::new();
    url_entry.set_placeholder_text(Some("http://192.168.8.104:8188"));
    url_entry.set_text(&parent.app_state().borrow().settings.workbench_bridge_url());
    url_entry.update_property(&[gtk4::accessible::Property::Label("ComfyUI Server URL")]);
    {
        let parent = parent.clone();
        url_entry.connect_changed(move |entry| {
            parent
                .app_state()
                .borrow()
                .settings
                .set_workbench_bridge_url(&entry.text());
        });
    }
    url_row.append(&url_label);
    url_row.append(&url_entry);
    section.add(&url_row);

    // Connection & Presets row
    let presets_dir_text = crate::comfy::presets_dir()
        .map(|p| {
            let count = crate::comfy::discover_presets(&p)
                .into_iter()
                .filter(Result::is_ok)
                .count();
            format!("{count} preset(s) in {}", p.display())
        })
        .unwrap_or_else(|| "Presets folder unavailable".into());
    let status_row = Row::new("Connection & Presets", Some(&presets_dir_text));

    let test_btn = sheets::flat_btn("Test", Some("Test LAN connection to ComfyUI /system_stats"));
    {
        let url_entry = url_entry.downgrade();
        let status_label = status_row.subtitle.downgrade();
        let test_btn_weak = test_btn.downgrade();
        test_btn.connect_clicked(move |_| {
            let (Some(url_entry), Some(status_label), Some(btn)) = (
                url_entry.upgrade(),
                status_label.upgrade(),
                test_btn_weak.upgrade(),
            ) else {
                return;
            };
            let url = url_entry.text().to_string();
            btn.set_sensitive(false);
            status_label.set_text("Testing connection…");
            status_label.set_visible(true);
            let (tx, rx) = async_channel::bounded(1);
            std::thread::spawn(move || {
                let _ = tx.send_blocking(crate::comfy::test_connection(&url));
            });
            let status_weak = status_label.downgrade();
            let btn_weak = btn.downgrade();
            gtk4::glib::MainContext::default().spawn_local(async move {
                let result = rx.recv().await;
                if let Some(btn) = btn_weak.upgrade() {
                    btn.set_sensitive(true);
                }
                let Some(lbl) = status_weak.upgrade() else {
                    return;
                };
                match result {
                    Ok(Ok(info)) => {
                        lbl.set_text(&format!(
                            "Connected · ComfyUI {} · {} ({} MiB)",
                            info.comfyui_version, info.device_name, info.vram_total_mib
                        ));
                    }
                    Ok(Err(err)) => {
                        lbl.set_text(&err.to_string());
                    }
                    Err(_) => {
                        lbl.set_text("Connection test interrupted");
                    }
                }
            });
        });
    }
    status_row.add_suffix(&test_btn);

    let open_btn = sheets::flat_btn(
        "Open Folder",
        Some("Open ~/.config/sharpr/comfy-workflows/"),
    );
    open_btn.connect_clicked(|_| {
        if let Some(dir) = crate::comfy::presets_dir() {
            let _ = std::fs::create_dir_all(&dir);
            let file = gtk4::gio::File::for_path(&dir);
            let _ = gtk4::gio::AppInfo::launch_default_for_uri(
                &file.uri(),
                gtk4::gio::AppLaunchContext::NONE,
            );
        }
    });
    status_row.add_suffix(&open_btn);
    section.add(&status_row.root);

    section.root
}

fn gpu_subtitle() -> String {
    let installed = crate::visual_search::files::locate()
        .ok()
        .and_then(|files| files.gpu_server)
        .is_some();
    if installed {
        "Indexes about 17 times faster than the processor, using less energy per image. \
         Falls back to the processor when no card has room."
            .into()
    } else {
        "No GPU build of llama-server in the model folder's runtime-gpu; indexing uses the processor"
            .into()
    }
}

type RootsShown = Vec<(PathBuf, bool)>;

struct LibraryRootRow {
    row: gtk4::Box,
    switch: gtk4::Switch,
    syncing: Rc<Cell<bool>>,
}

fn roots_shown(parent: &SharprWindow) -> RootsShown {
    let state = parent.app_state();
    let state = state.borrow();
    state
        .settings
        .library_roots()
        .into_iter()
        .map(|root| {
            let off = state.disabled_folders.iter().any(|d| root.starts_with(d));
            (root, !off)
        })
        .collect()
}

fn root_row(
    parent: &SharprWindow,
    root: &Path,
    enabled: bool,
    first: bool,
    removable: bool,
) -> LibraryRootRow {
    let title = root
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| root.display().to_string());
    let subtitle = root.display().to_string();
    let row = Row::new(&title, Some(&subtitle));
    if first {
        let choose = sheets::flat_btn("Choose…", Some("Change the first library root"));
        choose.set_action_name(Some("win.choose-library-root"));
        row.add_suffix(&choose);
    }
    if removable {
        let remove = sheets::flat_btn("Remove", Some("Forget this root; its files are untouched"));
        remove.set_action_name(Some("win.remove-library-root"));
        remove.set_action_target_value(Some(&root.to_string_lossy().to_variant()));
        row.add_suffix(&remove);
    }
    let switch = gtk4::Switch::new();
    switch.set_active(enabled);
    switch.set_valign(gtk4::Align::Center);
    switch.set_tooltip_text(Some("Include this root in the library"));
    switch.update_property(&[gtk4::accessible::Property::Label(&format!(
        "Include {title}"
    ))]);
    let parent = parent.downgrade();
    let root = root.to_path_buf();
    let syncing = Rc::new(Cell::new(false));
    let syncing_notify = syncing.clone();
    switch.connect_active_notify(move |switch| {
        if syncing_notify.get() {
            return;
        }
        let Some(parent) = parent.upgrade() else {
            return;
        };
        let sidebar = parent.imp().sidebar.borrow().clone();
        if let Some(sidebar) = sidebar {
            sidebar.change_folder_ignored(root.clone(), !switch.is_active());
        }
    });
    row.add_suffix(&switch);
    LibraryRootRow {
        row: row.root,
        switch,
        syncing,
    }
}
