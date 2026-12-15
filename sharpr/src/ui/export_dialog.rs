//! "Export…" (`ROADMAP.md` Phase 6, decisions D13, D47, D65): where the
//! selection goes and how. Always opens this sheet before moving or writing any
//! file, defaulting to the Edit Bench (`originals/` → editable stage subfolder)
//! with a 1-click toggle to export directly to a folder leaving originals in
//! place.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use gtk4::prelude::*;

use crate::config::settings::{wallpapers_dir, WebpExportSettings};
use crate::export::batch::ExportOptions;
use crate::ui::sheet_host::Sheet;
use crate::ui::sheets;
use crate::ui::window::SharprWindow;

pub const NAME: &str = "export";

fn folder_label(dir: &std::path::Path) -> String {
    let home = dirs::home_dir();
    match home.as_deref().and_then(|home| dir.strip_prefix(home).ok()) {
        Some(rest) => format!("~/{}", rest.display()),
        None => dir.display().to_string(),
    }
}

/// The folder a Folder only export (or crop) starts in: the last one used,
/// when it is a full path inside an enabled library folder; otherwise
/// Wallpapers. A folder outside the library (a project folder chosen once)
/// is never offered again by itself: reported December 15, an export went
/// to the Sharpr repository the user had picked for README screenshots.
pub(crate) fn remembered_folder(window: &SharprWindow, saved: Option<PathBuf>) -> PathBuf {
    let state = window.app_state();
    let state = state.borrow();
    saved
        .filter(|dir| dir.is_absolute())
        .filter(|dir| !crate::ui::window::path_is_disabled(dir, &state.disabled_folders))
        .filter(|dir| {
            state
                .settings
                .active_library()
                .is_some_and(|library| library.roots().iter().any(|root| dir.starts_with(root)))
        })
        .unwrap_or_else(wallpapers_dir)
}

pub fn present(window: &SharprWindow, sources: Vec<PathBuf>) {
    if sources.is_empty() {
        return;
    }
    let (saved, bench_available) = {
        let st = window.app_state();
        let st = st.borrow();
        let avail = st.library_index.is_some()
            && st.tags.is_some()
            && window.workbench_scope().validate().is_ok();
        (st.settings.webp_export.clone(), avail)
    };
    let folder = Rc::new(RefCell::new(remembered_folder(window, saved.dir.clone())));

    let count = sources.len();
    // Where the copies go on the Edit Bench (D66).
    let outside = sources
        .iter()
        .filter(|path| window.can_send_to_bench(path))
        .count();
    let bench_note = match (outside, count - outside) {
        (0, _) => "Copies go into each image's own workspace, in this subfolder.".to_string(),
        (1, 0) => "The image moves into a new workspace on the Edit Bench, its copy beside it. \
                   Undo takes everything back."
            .to_string(),
        (_, 0) => "The images move together into one new workspace on the Edit Bench, with \
                   their copies. Undo takes everything back."
            .to_string(),
        (moving, staying) => format!(
            "{} go into their own workspace; {} into one new workspace with their copies. \
             Undo takes everything back.",
            crate::ui::copies_dialog::images_text(staying),
            if moving == 1 {
                "the other moves".to_string()
            } else {
                format!("the other {moving} move")
            }
        ),
    };
    let title = if count == 1 {
        "Export Image".to_string()
    } else {
        format!("Export {count} Images")
    };
    let (root, body, _) = sheets::scrollable_sheet(window, &title, 460, 480);

    let note = gtk4::Label::new(None);
    note.add_css_class("dim-label");
    note.add_css_class("caption");
    note.set_xalign(0.0);
    note.set_wrap(true);
    body.append(&note);

    let group = gtk4::Box::new(gtk4::Orientation::Vertical, 10);

    // Destination mode toggle: always defaults to Edit Bench when available,
    // with a 1-click switch to bypass the bench and write directly to a folder.
    let dest_switch = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    dest_switch.add_css_class("linked");
    let bench_btn = gtk4::ToggleButton::with_label("Edit Bench");
    bench_btn.set_widget_name("export-dest-bench");
    bench_btn.set_sensitive(bench_available);
    if !bench_available {
        bench_btn.set_tooltip_text(Some(
            "The Edit Bench needs its Work folder inside an enabled library folder",
        ));
    }
    let folder_btn = gtk4::ToggleButton::with_label("Folder only");
    folder_btn.set_widget_name("export-dest-folder");
    folder_btn.set_group(Some(&bench_btn));
    bench_btn.set_active(bench_available);
    folder_btn.set_active(!bench_available);
    dest_switch.append(&bench_btn);
    dest_switch.append(&folder_btn);
    group.append(&super::output_format::row("Destination", &dest_switch));

    // Smaller copies and plain ones stay apart unless the user names a folder.
    let usual_subfolder = |format: crate::export::OutputFormat, fit: bool| {
        if format == crate::export::OutputFormat::Webp || fit {
            "compressed"
        } else {
            "exported"
        }
    };
    let subfolder_entry = gtk4::Entry::builder()
        .text(usual_subfolder(saved.format, saved.fit))
        .placeholder_text("exported")
        .activates_default(true)
        .hexpand(true)
        .build();
    subfolder_entry.set_widget_name("export-bench-subfolder");
    let subfolder_row = super::output_format::row("Subfolder", &subfolder_entry);
    group.append(&subfolder_row);

    let subfolder_error = gtk4::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .visible(false)
        .build();
    subfolder_error.add_css_class("caption");
    subfolder_error.add_css_class("error");
    group.append(&subfolder_error);

    let folder_text = gtk4::Label::new(Some(&folder_label(&folder.borrow())));
    folder_text.set_ellipsize(pango::EllipsizeMode::Middle);
    folder_text.set_hexpand(true);
    folder_text.set_xalign(0.0);
    let folder_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    folder_row.append(&folder_text);
    let wallpapers = gtk4::Button::with_label("Wallpapers");
    wallpapers.add_css_class("flat");
    wallpapers.set_tooltip_text(Some("Export to ~/Pictures/Wallpapers"));
    let choose = gtk4::Button::with_label("Choose…");
    folder_row.append(&wallpapers);
    folder_row.append(&choose);
    group.append(&folder_row);

    let format = super::output_format::picker(saved.format);
    group.append(&super::output_format::row("Format", &format));
    group.append(&super::output_format::note(
        &format,
        super::output_format::has_special_source(&sources),
    ));

    let lossless = gtk4::CheckButton::with_label("Lossless WebP");
    lossless.set_widget_name("export-lossless");
    lossless.set_active(saved.lossless);
    group.append(&lossless);

    let quality = gtk4::SpinButton::with_range(1.0, 100.0, 1.0);
    quality.set_widget_name("export-quality");
    quality.set_value(f64::from(saved.quality));
    let quality_row = super::output_format::row("WebP quality", &quality);
    group.append(&quality_row);

    let update_webp = {
        let lossless = lossless.clone();
        let quality_row = quality_row.clone();
        move |picker: &gtk4::DropDown| {
            let webp = super::output_format::selected(picker) == crate::export::OutputFormat::Webp;
            lossless.set_visible(webp);
            quality_row.set_visible(webp);
            quality_row.set_sensitive(!lossless.is_active());
        }
    };
    update_webp(&format);
    format.connect_selected_notify(update_webp);
    {
        let row = quality_row.clone();
        lossless.connect_toggled(move |lossless| row.set_sensitive(!lossless.is_active()));
    }

    let fit = gtk4::CheckButton::with_label("Fit Within — only shrinks larger images");
    fit.set_widget_name("export-fit");
    fit.set_active(saved.fit);
    group.append(&fit);

    let width = gtk4::SpinButton::with_range(16.0, 100_000.0, 1.0);
    width.set_widget_name("export-width");
    width.set_value(f64::from(saved.fit_width));
    let height = gtk4::SpinButton::with_range(16.0, 100_000.0, 1.0);
    height.set_widget_name("export-height");
    height.set_value(f64::from(saved.fit_height));
    for (label, spin) in [("Width", &width), ("Height", &height)] {
        let row = super::output_format::row(label, spin);
        row.set_sensitive(saved.fit);
        fit.bind_property("active", &row, "sensitive").build();
        group.append(&row);
    }
    body.append(&group);

    let (footer, _, export) = sheets::footer(
        window,
        "Cancel",
        Some(("Export to Edit Bench", sheets::Tone::Suggested)),
    );
    let export = export.unwrap();
    export.set_widget_name("export-confirm");
    root.append(&footer);

    // The subfolder follows the format until the user types their own.
    let subfolder_typed = Rc::new(Cell::new(false));
    let follow_format = {
        let entry = subfolder_entry.clone();
        let (format, fit) = (format.clone(), fit.clone());
        let typed = subfolder_typed.clone();
        Rc::new(move || {
            if !typed.get() {
                let usual =
                    usual_subfolder(super::output_format::selected(&format), fit.is_active());
                entry.set_text(usual);
                typed.set(false);
            }
        })
    };
    {
        let follow = follow_format.clone();
        format.connect_selected_notify(move |_| follow());
    }
    fit.connect_toggled(move |_| follow_format());
    let sync_destination_ui: Rc<dyn Fn()> = {
        let bench_btn = bench_btn.clone();
        let subfolder_row = subfolder_row.clone();
        let subfolder_entry = subfolder_entry.clone();
        let subfolder_error = subfolder_error.clone();
        let folder_row = folder_row.clone();
        let folder = folder.clone();
        let note = note.clone();
        let export = export.clone();
        Rc::new(move || {
            let to_bench = bench_btn.is_active();
            subfolder_row.set_visible(to_bench);
            folder_row.set_visible(!to_bench);
            if to_bench {
                let raw = subfolder_entry.text();
                let validation = crate::workbench::stage_name(raw.as_str());
                let valid = validation.is_ok();
                subfolder_error.set_visible(!valid);
                if let Err(err) = validation {
                    subfolder_error.set_text(&err);
                }
                note.set_text(&bench_note);
                export.set_label("Export to Edit Bench");
                export.set_sensitive(valid);
            } else {
                subfolder_error.set_visible(false);
                let name = folder_label(&folder.borrow());
                note.set_text(
                    "Copies go straight to this folder. The originals stay where they are.",
                );
                export.set_label(&format!("Export to {name}"));
                export.set_sensitive(true);
            }
        })
    };
    sync_destination_ui();

    {
        let sync = sync_destination_ui.clone();
        bench_btn.connect_toggled(move |_| sync());
    }
    {
        let sync = sync_destination_ui.clone();
        let typed = subfolder_typed.clone();
        subfolder_entry.connect_changed(move |_| {
            typed.set(true);
            sync();
        });
    }
    {
        let folder = folder.clone();
        let text = folder_text.clone();
        let sync = sync_destination_ui.clone();
        wallpapers.connect_clicked(move |_| {
            *folder.borrow_mut() = wallpapers_dir();
            text.set_text(&folder_label(&folder.borrow()));
            sync();
        });
    }
    {
        let folder = folder.clone();
        let text = folder_text.clone();
        let sync = sync_destination_ui.clone();
        let window = window.downgrade();
        choose.connect_clicked(move |_| {
            let Some(window) = window.upgrade() else {
                return;
            };
            let chooser = gtk4::FileDialog::new();
            chooser.set_initial_folder(Some(&gio::File::for_path(&*folder.borrow())));
            let folder = folder.clone();
            let text = text.clone();
            let sync = sync.clone();
            chooser.select_folder(Some(&window), None::<&gio::Cancellable>, move |result| {
                if let Some(path) = result.ok().and_then(|file| file.path()) {
                    text.set_text(&folder_label(&path));
                    *folder.borrow_mut() = path;
                    sync();
                }
            });
        });
    }

    let window_weak = window.downgrade();
    let bench_submit = bench_btn.clone();
    let subfolder_submit = subfolder_entry.clone();
    export.connect_clicked(move |_| {
        let Some(window) = window_weak.upgrade() else {
            return;
        };
        let to_bench = bench_submit.is_active();
        let destination = folder.borrow().clone();
        let chosen_format = super::output_format::selected(&format);
        let settings = WebpExportSettings {
            dir: if to_bench {
                saved.dir.clone()
            } else {
                (destination != wallpapers_dir()).then(|| destination.clone())
            },
            format: chosen_format,
            lossless: lossless.is_active(),
            quality: quality.value() as u8,
            fit: fit.is_active(),
            fit_width: width.value() as u32,
            fit_height: height.value() as u32,
        };
        if to_bench {
            let raw = subfolder_submit.text();
            let Ok(subfolder) = crate::workbench::stage_name(raw.as_str()) else {
                return;
            };
            let subfolder = subfolder.to_string();
            if !window.allow_file_paths(sources.iter().map(PathBuf::as_path)) {
                return;
            }
            window.close_sheet();
            window
                .app_state()
                .borrow_mut()
                .settings
                .set_webp_export(settings.clone());
            window.start_export_to_bench(
                sources.clone(),
                subfolder,
                ExportOptions {
                    destination,
                    format: settings.format,
                    lossless: settings.lossless,
                    quality: settings.quality,
                    fit: settings
                        .fit
                        .then_some((settings.fit_width, settings.fit_height)),
                },
            );
            return;
        }
        if !window.allow_file_paths(
            sources
                .iter()
                .map(PathBuf::as_path)
                .chain([destination.as_path()]),
        ) {
            return;
        }
        window.close_sheet();
        window
            .app_state()
            .borrow_mut()
            .settings
            .set_webp_export(settings.clone());
        window.start_export(
            sources.clone(),
            ExportOptions {
                destination,
                format: settings.format,
                lossless: settings.lossless,
                quality: settings.quality,
                fit: settings
                    .fit
                    .then_some((settings.fit_width, settings.fit_height)),
            },
        );
    });

    let mut sheet = Sheet::new(NAME, &title, &root);
    sheet.close_on_backdrop = true;
    sheet.initial_focus = Some(export.clone().upcast());
    sheet.default_button = Some(export);
    window.present_sheet(sheet);
}
