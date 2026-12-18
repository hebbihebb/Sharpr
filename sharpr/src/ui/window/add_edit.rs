//! "Add as Edit of…" and "Add External Edit…" (D67): connect an image edited
//! in another program to its original. The edit is copied into the original's
//! workspace, both open in Compare, and "Use This Edit…" there sends it home.
use super::replace_controller::closest_originals;
use super::workbench_sidebar::sheet;
use super::*;
use crate::file_jobs::Job;
use crate::ui::receipt::Receipt;
use crate::workbench::EditTarget;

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

/// The rows of "Add as Edit of…", one per possible original.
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
    fn may_add_edit(&self) -> bool {
        self.browse_live() || self.table_for_action().is_some()
    }

    /// Asks which image `edit` was made from, closest-looking ones first,
    /// then adds it to that one's workspace.
    pub(crate) fn add_as_edit_of(&self, edit: PathBuf) {
        if !self.may_add_edit() {
            return;
        }
        let index = match self.workbench_index() {
            Ok(index) => index,
            Err(error) => {
                self.add_receipt(Receipt::new(&error));
                return;
            }
        };
        let (sheet, content, buttons) = sheet(self, "add-as-edit-of", "Add as Edit");
        let note = gtk4::Label::builder()
            .label(format!(
                "Which image was “{}” made from? A copy goes into that image's workspace, and the two open in Compare.",
                name(&edit)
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
        let add = gtk4::Button::with_label("Add & Compare");
        add.add_css_class("suggested-action");
        add.set_sensitive(false);
        buttons.append(&add);

        let submit = add.clone();
        list.connect_row_selected(move |_, row| submit.set_sensitive(row.is_some()));
        let submit = add.clone();
        list.connect_row_activated(move |_, _| submit.emit_clicked());

        {
            let (weak, form, picker) = (self.downgrade(), sheet.clone(), picker.clone());
            let (scroller, initial) = (scroller.clone(), {
                let state = self.imp().state.borrow();
                state.settings.library_roots().into_iter().next()
            });
            browse.connect_clicked(move |_| {
                let Some(win) = weak.upgrade() else { return };
                let chooser = image_chooser("Choose the Original", "Choose", initial.clone());
                let (form, picker, scroller) = (form.clone(), picker.clone(), scroller.clone());
                // The form stays mapped behind the native chooser.
                chooser.open(Some(&win), None::<&gio::Cancellable>, move |result| {
                    let Some(path) = result.ok().and_then(|file| file.path()) else {
                        return;
                    };
                    if !form.is_open() {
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
            let (weak, form, picker) = (self.downgrade(), sheet.clone(), picker.clone());
            let edit = edit.clone();
            add.connect_clicked(move |_| {
                let (Some(win), Some(original)) = (weak.upgrade(), picker.chosen()) else {
                    return;
                };
                form.close();
                win.add_edits(vec![edit.clone()], EditTarget::Original(original));
            });
        }
        sheet.present(&add, Some(browse.upcast_ref()));

        let (roots, disabled) = {
            let state = self.imp().state.borrow();
            (
                state.settings.library_roots(),
                state.disabled_folders.clone(),
            )
        };
        let (tx, rx) = async_channel::bounded(1);
        std::thread::spawn(move || {
            let _ = tx.send_blocking(closest_originals(&index, edit, &roots, &disabled));
        });
        glib::MainContext::default().spawn_local(async move {
            let found = rx.recv().await;
            if !sheet.is_open() {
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

    /// Asks for a file made from `original` in another program, from any
    /// folder, and adds it to the original's workspace.
    pub(crate) fn add_external_edit(&self, original: PathBuf) {
        if !self.may_add_edit() {
            return;
        }
        let chooser = image_chooser(
            &format!("Choose an Edit of “{}”", name(&original)),
            "Add & Compare",
            glib::user_special_dir(glib::UserDirectory::Downloads),
        );
        let weak = self.downgrade();
        chooser.open(Some(self), None::<&gio::Cancellable>, move |result| {
            let (Some(win), Some(edit)) =
                (weak.upgrade(), result.ok().and_then(|file| file.path()))
            else {
                return;
            };
            win.add_edits(vec![edit], EditTarget::Original(original.clone()));
        });
    }

    /// Copies `edits` into the workspace of `target` and opens a single one
    /// beside its original in Compare.
    pub(super) fn add_edits(&self, edits: Vec<PathBuf>, target: EditTarget) {
        if !self.may_add_edit() || edits.is_empty() {
            return;
        }
        if let Err(error) = self.workbench_index() {
            self.add_receipt(Receipt::new(&error));
            return;
        }
        let mut check = edits.clone();
        if let EditTarget::Original(original) = &target {
            check.push(original.clone());
        }
        if self.without_pending(check.clone()).len() != check.len() {
            return;
        }
        let scope = self.workbench_scope();
        if let Err(error) = scope.validate() {
            self.add_receipt(Receipt::new(&error));
            return;
        }
        // The Table stays only for an edit of an image on its own workspace.
        let stays = match &target {
            EditTarget::Original(original) => self
                .table_browse_scope()
                .and_then(|scope| self.opened_workbench(&scope))
                .is_some_and(|bench| {
                    !self.is_edit_bench_id(bench.id) && original.starts_with(&bench.folder.path)
                }),
            EditTarget::Workspace(_) => false,
        };
        if self.table_active() && !stays {
            self.exit_table();
        }
        let from = self.browse_scope();
        let total = edits.len();
        let title = match edits.as_slice() {
            [edit] => format!("Adding “{}”…", name(edit)),
            _ => format!("Adding {total} edits…"),
        };
        self.queue_file_job(
            Job::AddEdits {
                edits,
                target,
                scope,
            },
            title,
            move |win, report| {
                let added: Vec<PathBuf> = report
                    .done
                    .iter()
                    .filter_map(|(_, placed)| placed.clone())
                    .collect();
                let refused = report.failed.first().map(|(_, error)| error.clone());
                let (Some(bench), Some(first)) = (report.bench, added.first().cloned()) else {
                    win.originals_stuck_on_bench(&report.sent);
                    win.add_receipt(Receipt::new(&refused.map_or_else(
                        || "Adding the edit stopped".to_string(),
                        |error| format!("Could not add the edit: {error}"),
                    )));
                    return;
                };
                let what = if added.len() == 1 {
                    format!("“{}”", name(&first))
                } else {
                    format!("{} edits", added.len())
                };
                let mut message = match &report.original {
                    Some(original) => format!("Added {what} as an edit of “{}”", name(original)),
                    None => format!(
                        "Copied {what} to {}. Use Add as Edit of… to connect it to an original",
                        win.bench_label(&bench)
                    ),
                };
                if let Some(error) = refused {
                    message.push_str(&format!("; {} not added: {error}", report.failed.len()));
                }
                // An image that was in the workspace already was only
                // connected: Undo must not put it in the trash.
                let created: Vec<PathBuf> = report
                    .done
                    .iter()
                    .filter_map(|(edit, placed)| placed.clone().filter(|placed| placed != edit))
                    .collect();
                let compare = report.original.filter(|_| added.len() == 1 && total == 1);
                win.finish_bench_edit(
                    super::bench_edit::BenchEdit {
                        from,
                        bench,
                        created,
                        moved: report.sent,
                        follow: None,
                        compare: compare.map(|original| (original, first)),
                    },
                    Receipt::new(&message),
                );
            },
        );
    }
}
