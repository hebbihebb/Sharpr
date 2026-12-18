//! "Link as Version of…" (D70): says which picture an image edited in another
//! program was made from. Both files stay where they are; the original's
//! versions show the linked one from then on.
use super::replace_controller::closest_originals;
use super::*;

use crate::edit::vault::Standing;
use crate::ui::receipt::{Receipt, ReceiptKey};
use crate::ui::sheet_host::Sheet;
use crate::ui::sheets::{self, Tone};

fn name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

fn image_chooser(title: &str, accept: &str, folder: Option<PathBuf>) -> gtk4::FileDialog {
    let images = gtk4::FileFilter::new();
    images.set_name(Some("Images"));
    images.add_mime_type("image/*");
    let filters = gio::ListStore::new::<gtk4::FileFilter>();
    filters.append(&images);
    let chooser = gtk4::FileDialog::builder()
        .title(title)
        .accept_label(accept)
        .modal(true)
        .filters(&filters)
        .build();
    if let Some(folder) = folder {
        chooser.set_initial_folder(Some(&gio::File::for_path(folder)));
    }
    chooser
}

/// The form's rows, one per possible original.
struct Picker {
    list: gtk4::ListBox,
    paths: RefCell<Vec<PathBuf>>,
}

impl Picker {
    fn add(&self, path: PathBuf, first: bool) -> (PathBuf, gtk4::Picture) {
        let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
        row.set_margin_top(4);
        row.set_margin_bottom(4);
        row.set_margin_start(6);
        row.set_margin_end(6);
        let picture = gtk4::Picture::new();
        picture.set_size_request(96, 64);
        picture.set_can_shrink(true);
        row.append(&picture);
        let words = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
        words.set_valign(gtk4::Align::Center);
        words.set_hexpand(true);
        for (text, quiet) in [
            (name(&path), false),
            (
                path.parent()
                    .map(|folder| folder.display().to_string())
                    .unwrap_or_default(),
                true,
            ),
        ] {
            let label = gtk4::Label::new(Some(&text));
            label.set_xalign(0.0);
            label.set_ellipsize(pango::EllipsizeMode::Middle);
            label.set_max_width_chars(44);
            if quiet {
                label.add_css_class("caption");
                label.add_css_class("dim-label");
            }
            words.append(&label);
        }
        row.append(&words);
        row.set_tooltip_text(Some(&path.display().to_string()));
        let mut paths = self.paths.borrow_mut();
        if first {
            self.list.prepend(&row);
            paths.insert(0, path.clone());
        } else {
            self.list.append(&row);
            paths.push(path.clone());
        }
        (path, picture)
    }

    fn select(&self, path: &Path) {
        let at = self.paths.borrow().iter().position(|p| p == path);
        if let Some(row) = at.and_then(|at| self.list.row_at_index(at as i32)) {
            self.list.select_row(Some(&row));
        }
    }

    fn chosen(&self) -> Option<PathBuf> {
        let at = self.list.selected_row()?.index() as usize;
        self.paths.borrow().get(at).cloned()
    }
}

impl SharprWindow {
    /// Asks which image `version` was made from, closest-looking ones first,
    /// then links the two.
    pub(crate) fn link_as_version_of(&self, version: PathBuf) {
        if !self.browse_live() && self.table_for_action().is_none() {
            return;
        }
        let (index, vault, roots, disabled) = {
            let state = self.imp().state.borrow();
            (
                state.library_index.clone(),
                state.originals.clone(),
                state.settings.library_roots(),
                state.disabled_folders.clone(),
            )
        };
        let (Some(index), Some(_)) = (index, vault) else {
            self.add_receipt(Receipt::new("The library database is unavailable"));
            return;
        };
        let title = "Link as Version";
        let (root, content) = sheets::card(self, title, 420);
        let note = gtk4::Label::builder()
            .label(format!(
                "Which image was “{}” made from? Both files stay where they are.",
                name(&version)
            ))
            .xalign(0.0)
            .wrap(true)
            .wrap_mode(pango::WrapMode::WordChar)
            .max_width_chars(56)
            .build();
        content.append(&note);
        let status = gtk4::Label::builder()
            .label("Looking for the closest images…")
            .xalign(0.0)
            .wrap(true)
            .build();
        status.add_css_class("caption");
        status.add_css_class("dim-label");
        content.append(&status);

        let list = gtk4::ListBox::new();
        list.set_selection_mode(gtk4::SelectionMode::Single);
        list.set_activate_on_single_click(false);
        list.update_property(&[gtk4::accessible::Property::Label("Possible originals")]);
        let picker = Rc::new(Picker {
            list: list.clone(),
            paths: RefCell::new(Vec::new()),
        });
        let scroller = gtk4::ScrolledWindow::new();
        scroller.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
        scroller.set_max_content_height(380);
        scroller.set_propagate_natural_height(true);
        scroller.set_child(Some(&list));
        scroller.set_visible(false);
        content.append(&scroller);

        let browse = gtk4::Button::with_label("Choose File…");
        browse.set_halign(gtk4::Align::Start);
        browse.set_tooltip_text(Some("Choose the original yourself"));
        content.append(&browse);
        let (foot, _, link) = sheets::footer(self, "Cancel", Some(("Link", Tone::Suggested)));
        let link = link.expect("the footer has a Link button");
        link.set_sensitive(false);
        root.append(&foot);

        let submit = link.clone();
        list.connect_row_selected(move |_, row| submit.set_sensitive(row.is_some()));
        let submit = link.clone();
        list.connect_row_activated(move |_, _| submit.emit_clicked());

        {
            let (weak, picker) = (self.downgrade(), picker.clone());
            let (scroller, initial) = (scroller.clone(), roots.first().cloned());
            browse.connect_clicked(move |_| {
                let Some(win) = weak.upgrade() else { return };
                let chooser = image_chooser("Choose the Original", "Choose", initial.clone());
                let (picker, scroller) = (picker.clone(), scroller.clone());
                // The form stays mapped behind the native chooser.
                chooser.open(Some(&win), None::<&gio::Cancellable>, move |result| {
                    let Some(path) = result.ok().and_then(|file| file.path()) else {
                        return;
                    };
                    if picker.list.root().is_none() {
                        return;
                    }
                    if !picker.paths.borrow().contains(&path) {
                        let row = picker.add(path.clone(), true);
                        crate::ui::copies_dialog::load_thumbnails(vec![row]);
                        scroller.set_visible(true);
                    }
                    picker.select(&path);
                });
            });
        }
        {
            let (weak, picker) = (self.downgrade(), picker.clone());
            let version = version.clone();
            link.connect_clicked(move |_| {
                let (Some(win), Some(original)) = (weak.upgrade(), picker.chosen()) else {
                    return;
                };
                win.close_sheet();
                win.link_version(original, version.clone());
            });
        }
        let mut sheet = Sheet::new("link-version", title, &root);
        sheet.initial_focus = Some(browse.upcast());
        sheet.default_button = Some(link);
        self.present_sheet(sheet);

        let (tx, rx) = async_channel::bounded(1);
        std::thread::spawn(move || {
            let _ = tx.send_blocking(closest_originals(&index, version, &roots, &disabled));
        });
        glib::MainContext::default().spawn_local(async move {
            let found = rx.recv().await;
            if picker.list.root().is_none() {
                return;
            }
            let (sure, paths) = found.ok().and_then(Result::ok).unwrap_or_default();
            if paths.is_empty() {
                status.set_text("No similar image found. Choose the original's file.");
                return;
            }
            status.set_text("Closest images in your library:");
            let first = paths[0].clone();
            let rows = paths
                .into_iter()
                .filter(|path| !picker.paths.borrow().contains(path))
                .collect::<Vec<_>>()
                .into_iter()
                .map(|path| picker.add(path, false))
                .collect();
            crate::ui::copies_dialog::load_thumbnails(rows);
            scroller.set_visible(true);
            // Only a match as strong as Find Copies wants is proposed.
            if sure && picker.chosen().is_none() {
                picker.select(&first);
            }
        });
    }

    /// Links `version` to `original` on a worker.
    pub(super) fn link_version(&self, original: PathBuf, version: PathBuf) {
        let Some(vault) = self.imp().state.borrow().originals.clone() else {
            return;
        };
        let (tx, rx) = async_channel::bounded(1);
        let (from, linked) = (original.clone(), version.clone());
        std::thread::spawn(move || {
            let _ = tx.send_blocking(vault.link_version(&from, &linked));
        });
        let weak = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let Ok(result) = rx.recv().await else { return };
            let Some(win) = weak.upgrade() else { return };
            let record = match result {
                Ok(record) => record,
                Err(error) => {
                    win.add_receipt(Receipt::new(&format!(
                        "Could not link “{}”: {error}",
                        name(&version)
                    )));
                    return;
                }
            };
            win.versions_changed();
            let receipt = Receipt::new(&format!(
                "“{}” is a version of “{}” now",
                name(&version),
                name(&original)
            ));
            receipt.set_timeout(10);
            let made = record
                .shown()
                .find(|v| v.link() == Some(&version))
                .map(|v| v.id.clone());
            if let Some(made) = made {
                let weak = win.downgrade();
                receipt.add_action("Undo", Some(ReceiptKey::Undo), move || {
                    if let Some(win) = weak.upgrade() {
                        win.set_version_standing(
                            original.clone(),
                            record.id.clone(),
                            vec![made.clone()],
                            Standing::Dropped,
                        );
                    }
                });
            }
            win.add_receipt(receipt);
        });
    }
}
