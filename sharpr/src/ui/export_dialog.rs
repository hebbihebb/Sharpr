//! "Export…" (`ROADMAP.md` Phase 6, decision D13, D47): where the
//! selection goes and how. Presented in Sharpr's unified in-window sheet host
//! with D25 click-away dismissal; export runs in the background.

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

pub fn present(window: &SharprWindow, sources: Vec<PathBuf>) {
    if sources.is_empty() {
        return;
    }
    let saved = window.app_state().borrow().settings.webp_export.clone();
    let folder = Rc::new(RefCell::new(
        saved.dir.clone().unwrap_or_else(wallpapers_dir),
    ));

    let count = sources.len();
    let title = if count == 1 {
        "Export Image".to_string()
    } else {
        format!("Export {count} Images")
    };
    let (root, body, _) = sheets::scrollable_sheet(window, &title, 460, 440);

    let note = gtk4::Label::new(Some("New files with unique names; originals never change."));
    note.add_css_class("dim-label");
    note.add_css_class("caption");
    note.set_xalign(0.0);
    note.set_wrap(true);
    body.append(&note);

    let group = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
    let format = super::output_format::picker(saved.format);
    group.append(&super::output_format::row("Format", &format));
    group.append(&super::output_format::note(
        &format,
        super::output_format::has_special_source(&sources),
    ));

    let folder_text = gtk4::Label::new(Some(&folder_label(&folder.borrow())));
    folder_text.set_ellipsize(pango::EllipsizeMode::Middle);
    folder_text.set_hexpand(true);
    folder_text.set_xalign(0.0);
    let folder_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    folder_row.append(&folder_text);
    let wallpapers = gtk4::Button::with_label("Wallpapers");
    wallpapers.add_css_class("flat");
    wallpapers.set_tooltip_text(Some("Export to ~/Pictures/Wallpapers"));
    {
        let folder = folder.clone();
        let text = folder_text.clone();
        wallpapers.connect_clicked(move |_| {
            *folder.borrow_mut() = wallpapers_dir();
            text.set_text(&folder_label(&folder.borrow()));
        });
    }
    let choose = gtk4::Button::with_label("Choose…");
    {
        let folder = folder.clone();
        let text = folder_text.clone();
        let window = window.downgrade();
        choose.connect_clicked(move |_| {
            let Some(window) = window.upgrade() else {
                return;
            };
            let chooser = gtk4::FileDialog::new();
            chooser.set_initial_folder(Some(&gio::File::for_path(&*folder.borrow())));
            let folder = folder.clone();
            let text = text.clone();
            chooser.select_folder(Some(&window), None::<&gio::Cancellable>, move |result| {
                if let Some(path) = result.ok().and_then(|file| file.path()) {
                    text.set_text(&folder_label(&path));
                    *folder.borrow_mut() = path;
                }
            });
        });
    }
    folder_row.append(&wallpapers);
    folder_row.append(&choose);
    group.append(&folder_row);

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

    let (footer, _, export) =
        sheets::footer(window, "Cancel", Some(("Export", sheets::Tone::Suggested)));
    let export = export.unwrap();
    root.append(&footer);

    let window_weak = window.downgrade();
    export.connect_clicked(move |_| {
        let Some(window) = window_weak.upgrade() else {
            return;
        };
        let destination = folder.borrow().clone();
        if !window.allow_file_paths(
            sources
                .iter()
                .map(PathBuf::as_path)
                .chain([destination.as_path()]),
        ) {
            return;
        }
        window.close_sheet();
        let settings = WebpExportSettings {
            dir: (destination != wallpapers_dir()).then(|| destination.clone()),
            format: super::output_format::selected(&format),
            lossless: lossless.is_active(),
            quality: quality.value() as u8,
            fit: fit.is_active(),
            fit_width: width.value() as u32,
            fit_height: height.value() as u32,
        };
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
