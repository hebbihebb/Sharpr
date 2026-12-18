//! "Export…" (decisions D13, D47): which folder the copies go to, and in
//! which format. The originals stay where they are.

use std::cell::RefCell;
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

/// The folder an export (or Edit's Save Copy) starts in: the last one used,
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
    let saved = window.app_state().borrow().settings.webp_export.clone();
    let folder = Rc::new(RefCell::new(remembered_folder(window, saved.dir.clone())));

    let count = sources.len();
    let title = if count == 1 {
        "Export Image".to_string()
    } else {
        format!("Export {count} Images")
    };
    let (root, body, _) = sheets::scrollable_sheet(window, &title, 460, 480);

    let note = gtk4::Label::new(Some(
        "Copies go to this folder. The originals stay where they are.",
    ));
    note.add_css_class("dim-label");
    note.add_css_class("caption");
    note.set_xalign(0.0);
    note.set_wrap(true);
    body.append(&note);

    let group = gtk4::Box::new(gtk4::Orientation::Vertical, 10);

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
        Some((
            &format!("Export to {}", folder_label(&folder.borrow())),
            sheets::Tone::Suggested,
        )),
    );
    let export = export.unwrap();
    export.set_widget_name("export-confirm");
    root.append(&footer);

    let show_folder: Rc<dyn Fn()> = {
        let (folder, text, export) = (folder.clone(), folder_text.clone(), export.clone());
        Rc::new(move || {
            let name = folder_label(&folder.borrow());
            text.set_text(&name);
            export.set_label(&format!("Export to {name}"));
        })
    };
    {
        let folder = folder.clone();
        let show = show_folder.clone();
        wallpapers.connect_clicked(move |_| {
            *folder.borrow_mut() = wallpapers_dir();
            show();
        });
    }
    {
        let folder = folder.clone();
        let show = show_folder.clone();
        let window = window.downgrade();
        choose.connect_clicked(move |_| {
            let Some(window) = window.upgrade() else {
                return;
            };
            let chooser = gtk4::FileDialog::new();
            chooser.set_initial_folder(Some(&gio::File::for_path(&*folder.borrow())));
            let folder = folder.clone();
            let show = show.clone();
            chooser.select_folder(Some(&window), None::<&gio::Cancellable>, move |result| {
                if let Some(path) = result.ok().and_then(|file| file.path()) {
                    *folder.borrow_mut() = path;
                    show();
                }
            });
        });
    }

    let window_weak = window.downgrade();
    export.connect_clicked(move |_| {
        let Some(window) = window_weak.upgrade() else {
            return;
        };
        let destination = folder.borrow().clone();
        let chosen_format = super::output_format::selected(&format);
        let settings = WebpExportSettings {
            dir: (destination != wallpapers_dir()).then(|| destination.clone()),
            format: chosen_format,
            lossless: lossless.is_active(),
            quality: quality.value() as u8,
            fit: fit.is_active(),
            fit_width: width.value() as u32,
            fit_height: height.value() as u32,
        };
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
