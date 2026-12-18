//! Replace with upgrade (D49): from a selection, a folder or a bucket of
//! upgraded images, find each one's original on a worker, review each pair
//! in Compare's replace mode, then, after one confirmation, let each upgrade
//! take its original's place while the original goes to the trash, with Undo.
use super::*;
use crate::ui::compare_page::replace::{Decision, ReviewItem};
use crate::upgrade::{Match, NoMatch};

/// Where the upgraded images come from.
pub(crate) enum UpgradeSource {
    Paths(Vec<PathBuf>),
    Folder(PathBuf),
    Bucket(i64),
}

/// What matching found for one upgraded image.
struct Found {
    new: PathBuf,
    found: Match,
}

fn name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

fn plural(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

impl SharprWindow {
    pub(super) fn setup_replace_originals(&self) {
        let action =
            gio::SimpleAction::new("replace-originals", Some(glib::VariantTy::STRING_ARRAY));
        let weak = self.downgrade();
        action.connect_activate(move |_, parameter| {
            let (Some(window), Some(paths)) = (
                weak.upgrade(),
                parameter.and_then(|p| p.get::<Vec<String>>()),
            ) else {
                return;
            };
            let paths = paths.into_iter().map(PathBuf::from).collect();
            window.replace_originals(UpgradeSource::Paths(paths));
        });
        self.add_action(&action);
        let action =
            gio::SimpleAction::new("replace-originals-in-folder", Some(glib::VariantTy::STRING));
        let weak = self.downgrade();
        action.connect_activate(move |_, parameter| {
            let (Some(window), Some(folder)) =
                (weak.upgrade(), parameter.and_then(|p| p.get::<String>()))
            else {
                return;
            };
            window.replace_originals(UpgradeSource::Folder(PathBuf::from(folder)));
        });
        self.add_action(&action);
        let action =
            gio::SimpleAction::new("replace-originals-in-bucket", Some(glib::VariantTy::INT64));
        let weak = self.downgrade();
        action.connect_activate(move |_, parameter| {
            let (Some(window), Some(id)) = (weak.upgrade(), parameter.and_then(|p| p.get::<i64>()))
            else {
                return;
            };
            window.replace_originals(UpgradeSource::Bucket(id));
        });
        self.add_action(&action);
    }

    /// Finds the originals of the upgraded images in `source` on a worker,
    /// then shows what was found.
    pub(crate) fn replace_originals(&self, source: UpgradeSource) {
        if !self.browse_live() {
            return;
        }
        let (index, roots, disabled) = {
            let st = self.imp().state.borrow();
            (
                st.library_index.clone(),
                st.settings.library_roots(),
                st.disabled_folders.clone(),
            )
        };
        let allowed = match &source {
            UpgradeSource::Folder(folder) => {
                crate::buckets::visible(folder, &roots, &disabled)
                    && self.work_path_kind(folder) == WorkPathKind::Ordinary
            }
            UpgradeSource::Paths(paths) => paths
                .iter()
                .all(|path| crate::buckets::visible(path, &roots, &disabled)),
            UpgradeSource::Bucket(_) => true,
        };
        if !allowed {
            self.add_receipt(crate::ui::receipt::Receipt::new(
                "Choose images from an enabled library folder",
            ));
            return;
        }
        let ticket = self.browse_ticket();
        let Some(index) = index else {
            self.add_receipt(crate::ui::receipt::Receipt::new(
                "The library index is unavailable",
            ));
            return;
        };
        let operation = self
            .imp()
            .state
            .borrow()
            .ops
            .add("Looking for originals…".to_string());
        let (tx, rx) = async_channel::bounded(1);
        std::thread::spawn(move || {
            let result = find_upgrades(&index, source, &roots, &disabled);
            let _ = tx.send_blocking(result);
        });
        let weak = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let result = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err("The search stopped unexpectedly".into()));
            let Some(window) = weak.upgrade() else { return };
            if !window.browse_reply_is_current(&ticket) {
                operation.complete();
                return;
            }
            match result {
                Ok(found) => {
                    operation.complete();
                    window.present_upgrades(found);
                }
                Err(error) => {
                    operation.fail(&error);
                    window.add_receipt(crate::ui::receipt::Receipt::new(&format!(
                        "Couldn't look for originals: {error}"
                    )));
                }
            }
        });
    }

    /// Says what was found, lets the user ask to pick originals by hand
    /// for unmatched images, and starts the review.
    fn present_upgrades(&self, found: Vec<Found>) {
        if found.is_empty() {
            self.add_receipt(crate::ui::receipt::Receipt::new(
                "No images to replace originals with",
            ));
            return;
        }
        let paired = found
            .iter()
            .filter(|f| matches!(f.found, Match::Paired(_)))
            .count();
        let choose = found
            .iter()
            .filter(|f| matches!(f.found, Match::Choose(_)))
            .count();
        let not_indexed = found
            .iter()
            .filter(|f| {
                matches!(
                    f.found,
                    Match::Unmatched {
                        why: NoMatch::NotIndexed,
                        ..
                    }
                )
            })
            .count();
        let mut body = format!(
            "Found the original of {} of {}.",
            plural(paired + choose, "image", "images"),
            found.len()
        );
        if choose > 0 {
            body.push_str(&format!(
                " {} several possible originals; you'll choose.",
                if choose == 1 {
                    "1 has".to_string()
                } else {
                    format!("{choose} have")
                }
            ));
        }
        if not_indexed == found.len() {
            body = "These images aren't indexed for visual search yet; try again when Library Overview shows them indexed.".into();
        } else if not_indexed > 0 {
            body.push_str(&format!(
                " {} not indexed for visual search yet.",
                if not_indexed == 1 {
                    "1 is".to_string()
                } else {
                    format!("{not_indexed} are")
                }
            ));
        }
        body.push_str(
            "\n\nYou review each pair next. Nothing changes until you confirm at the end.",
        );
        let (root, content) = crate::ui::sheets::card(self, "Replace Originals", 480);
        let body_lbl = gtk4::Label::new(Some(&body));
        body_lbl.set_xalign(0.0);
        body_lbl.set_wrap(true);
        body_lbl.set_wrap_mode(pango::WrapMode::WordChar);
        content.append(&body_lbl);

        // Unmatched images, each with its reason; those with weak
        // candidates can be reviewed against them on request (never by
        // default).
        let unmatched: Vec<&Found> = found
            .iter()
            .filter(|f| matches!(f.found, Match::Unmatched { .. }))
            .collect();
        let picks: std::rc::Rc<Vec<(PathBuf, gtk4::CheckButton)>> = {
            let list = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
            let mut picks = Vec::new();
            for f in &unmatched {
                let Match::Unmatched { why, weak } = &f.found else {
                    continue;
                };
                let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
                let label = gtk4::Label::new(Some(&format!("{}: {}", name(&f.new), why.words())));
                label.set_xalign(0.0);
                label.set_hexpand(true);
                label.set_ellipsize(gtk4::pango::EllipsizeMode::Middle);
                row.append(&label);
                if !weak.is_empty() {
                    let pick = gtk4::CheckButton::with_label("Pick original…");
                    pick.set_tooltip_text(Some(&format!(
                        "Review it beside its {} closest images, labelled weak matches",
                        weak.len()
                    )));
                    row.append(&pick);
                    picks.push((f.new.clone(), pick));
                }
                list.append(&row);
            }
            if !unmatched.is_empty() {
                let scroller = gtk4::ScrolledWindow::new();
                scroller.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
                scroller.set_max_content_height(220);
                scroller.set_propagate_natural_height(true);
                scroller.set_child(Some(&list));
                content.append(&scroller);
            }
            std::rc::Rc::new(picks)
        };
        let (footer, cancel, review) = crate::ui::sheets::footer(
            self,
            "Cancel",
            Some(("Review Pairs", crate::ui::sheets::Tone::Suggested)),
        );
        let review = review.expect("primary button");
        let ready = paired + choose > 0;
        review.set_sensitive(ready);
        root.append(&footer);

        for (_, check) in picks.iter() {
            let buttons: Vec<_> = picks.iter().map(|(_, check)| check.downgrade()).collect();
            let review = review.downgrade();
            check.connect_toggled(move |_| {
                if let Some(review) = review.upgrade() {
                    review.set_sensitive(
                        ready
                            || buttons
                                .iter()
                                .filter_map(glib::WeakRef::upgrade)
                                .any(|check| check.is_active()),
                    );
                }
            });
        }
        let weak = self.downgrade();
        let found = std::rc::Rc::new(found);
        review.connect_clicked(move |_| {
            let Some(window) = weak.upgrade() else { return };
            window.close_sheet();
            let picked: Vec<PathBuf> = picks
                .iter()
                .filter(|(_, check)| check.is_active())
                .map(|(path, _)| path.clone())
                .collect();
            let items: Vec<ReviewItem> = found
                .iter()
                .filter_map(|f| match &f.found {
                    Match::Paired(c) => Some(ReviewItem {
                        new: f.new.clone(),
                        candidates: vec![c.path.clone()],
                        weak: false,
                    }),
                    Match::Choose(cs) => Some(ReviewItem {
                        new: f.new.clone(),
                        candidates: cs.iter().map(|c| c.path.clone()).collect(),
                        weak: false,
                    }),
                    Match::Unmatched { weak, .. } if picked.contains(&f.new) => Some(ReviewItem {
                        new: f.new.clone(),
                        candidates: weak.iter().map(|c| c.path.clone()).collect(),
                        weak: true,
                    }),
                    Match::Unmatched { .. } => None,
                })
                .collect();
            if items.is_empty() {
                return;
            }
            window.review_upgrades(items);
        });
        let mut sheet =
            crate::ui::sheet_host::Sheet::new("replace-summary", "Replace Originals", &root);
        sheet.initial_focus = Some(if ready {
            review.clone().upcast()
        } else {
            cancel.upcast()
        });
        sheet.default_button = Some(review);
        self.present_sheet(sheet);
    }

    /// Opens Compare's replace mode on `items`; the choices come back for
    /// confirmation.
    pub(crate) fn review_upgrades(&self, items: Vec<ReviewItem>) {
        if !self.browse_live() || items.is_empty() {
            return;
        }
        // Compare's survivors don't change the browsing selection here.
        *self.imp().compare_done.borrow_mut() = Some(Box::new(|_| {}));
        let weak = self.downgrade();
        self.show_compare(move |page| {
            page.start_review(items, move |decisions| {
                if let Some(window) = weak.upgrade() {
                    window.confirm_replacements(decisions);
                }
            });
        });
    }

    /// One confirmation for every Replace chosen, then the job.
    fn confirm_replacements(&self, decisions: Vec<(ReviewItem, Decision)>) {
        let mut pairs = Vec::new();
        let mut lines = Vec::new();
        let (mut skipped, mut both) = (0, 0);
        for (item, decision) in decisions {
            match decision {
                Decision::Replace {
                    original,
                    also_trash,
                    new_stamp,
                    original_stamp,
                } => {
                    let mut line = format!("{} → replaces {}", name(&item.new), name(&original));
                    if !also_trash.is_empty() {
                        line.push_str(&format!(
                            " (also trashes {})",
                            also_trash
                                .iter()
                                .map(|p| name(p))
                                .collect::<Vec<_>>()
                                .join(", ")
                        ));
                    }
                    lines.push(line);
                    pairs.push(crate::upgrade::Pair {
                        new: item.new,
                        original,
                        also_trash,
                        new_stamp,
                        original_stamp,
                    });
                }
                Decision::Skip => skipped += 1,
                Decision::KeepBoth => both += 1,
            }
        }
        if pairs.is_empty() {
            self.add_receipt(crate::ui::receipt::Receipt::new("No originals replaced"));
            return;
        }
        let mut body = format!(
            "Each upgrade takes its original's place and name (with its own extension), and keeps the original's buckets. The originals go to the trash; Undo puts everything back.\n\n{}",
            lines.join("\n")
        );
        if skipped + both > 0 {
            body.push_str(&format!("\n\n{} skipped, {} kept both.", skipped, both));
        }
        let title = format!("Replace {}?", plural(pairs.len(), "Original", "Originals"));
        let weak = self.downgrade();
        crate::ui::sheets::push_confirm(
            self,
            "confirm-replace-originals",
            &title,
            &body,
            "Cancel",
            Some(("Replace", crate::ui::sheets::Tone::Destructive)),
            move || {
                if let Some(window) = weak.upgrade() {
                    window.run_replacements(pairs);
                }
            },
        );
    }

    pub(crate) fn run_replacements(&self, pairs: Vec<crate::upgrade::Pair>) {
        if !self.allow_file_paths(pairs.iter().flat_map(|pair| {
            [pair.new.as_path(), pair.original.as_path()]
                .into_iter()
                .chain(pair.also_trash.iter().map(PathBuf::as_path))
        })) {
            return;
        }
        let total = pairs.len();
        let title = format!("Replacing {}…", plural(total, "original", "originals"));
        self.queue_file_job(
            crate::file_jobs::Job::Replace(pairs),
            title,
            move |win, report| {
                win.after_replace(&report.replaced, &[]);
                *win.imp().last_replaced.borrow_mut() = report.replaced.clone();
                let mut message = format!(
                    "Replaced {}",
                    plural(report.replaced.len(), "original", "originals")
                );
                if let Some((path, error)) = report.failed.first() {
                    message.push_str(&format!(
                        "; {} not replaced ({}: {error})",
                        report.failed.len(),
                        name(path)
                    ));
                }
                let extra_failed: Vec<&(PathBuf, String)> = report
                    .replaced
                    .iter()
                    .flat_map(|r| r.also_failed.iter())
                    .collect();
                if let Some((path, error)) = extra_failed.first() {
                    message.push_str(&format!(
                        "; {} extra {} not trashed ({}: {error})",
                        extra_failed.len(),
                        if extra_failed.len() == 1 {
                            "copy"
                        } else {
                            "copies"
                        },
                        name(path)
                    ));
                }
                if report.relinked == Some(false) {
                    message.push_str(
                        "; Wallslæd isn't running, so its favourites stay with the old names",
                    );
                }
                let receipt = crate::ui::receipt::Receipt::new(&message);
                if !report.replaced.is_empty() {
                    receipt.set_timeout(10);
                    let weak = win.downgrade();
                    let replaced = report.replaced.clone();
                    receipt.add_action(
                        "Undo",
                        Some(crate::ui::receipt::ReceiptKey::Undo),
                        move || {
                            if let Some(window) = weak.upgrade() {
                                window.undo_replacements(replaced.clone());
                            }
                        },
                    );
                }
                win.add_receipt(receipt);
            },
        );
    }

    pub(super) fn undo_replacements(&self, replaced: Vec<crate::upgrade::Replaced>) {
        let title = "Putting originals back…".to_string();
        self.queue_file_job(
            crate::file_jobs::Job::UndoReplace(replaced.clone()),
            title,
            move |win, report| {
                let undone: Vec<crate::upgrade::Replaced> = replaced
                    .iter()
                    .filter(|r| report.done.iter().any(|(p, _)| *p == r.placed))
                    .cloned()
                    .collect();
                win.after_replace(&[], &undone);
                let mut message = match report.failed.first() {
                    None => format!("Put back {}", plural(undone.len(), "original", "originals")),
                    Some((path, error)) => format!(
                        "Couldn't put back {}: {error}. Find it in the system trash.",
                        name(path)
                    ),
                };
                if report.relinked == Some(false) {
                    message.push_str(
                        "; Wallslæd isn't running, so its favourites stay with the new names",
                    );
                }
                win.add_receipt(crate::ui::receipt::Receipt::new(&message));
            },
        );
    }

    /// Shows the result in the folder or bucket in view: files that left
    /// drop out, sidebar bucket counts refresh, an open bucket reloads, and
    /// arrived files in the open folder are inserted without reloading it.
    fn after_replace(
        &self,
        replaced: &[crate::upgrade::Replaced],
        undone: &[crate::upgrade::Replaced],
    ) {
        if replaced.is_empty() && undone.is_empty() {
            return;
        }
        let mut gone: Vec<PathBuf> = Vec::new();
        let mut arrived: Vec<PathBuf> = Vec::new();
        for r in replaced {
            if r.placed != r.new_from {
                gone.push(r.new_from.clone());
                arrived.push(r.placed.clone());
            }
            gone.push(r.original.clone());
            gone.extend(r.also_trashed.iter().cloned());
        }
        for r in undone {
            if r.placed != r.new_from {
                gone.push(r.placed.clone());
                arrived.push(r.new_from.clone());
            }
            arrived.push(r.original.clone());
            arrived.extend(r.also_trashed.iter().cloned());
        }
        self.drop_paths_from_view(&gone);
        if let Some(refresh) = self.imp().refresh_sidebar_collections_cb.borrow().as_ref() {
            refresh();
        }
        let scope = self.imp().state.borrow().scope.clone();
        match scope {
            ViewScope::Collection(id) => self.refresh_current_bucket(id),
            ViewScope::Folder(_) => self.show_new_files(arrived, |_| {}),
            _ => {}
        }
    }
}

/// The worker side: the upgraded images, the library's current images in
/// enabled folders, and each image's original.
fn find_upgrades(
    index: &crate::library_index::LibraryIndex,
    source: UpgradeSource,
    roots: &[PathBuf],
    disabled: &[PathBuf],
) -> Result<Vec<Found>, String> {
    use crate::config::FolderMode;
    use crate::model::library::collect_library_image_paths_cancellable;
    let library_paths = collect_library_image_paths_cancellable(
        roots,
        FolderMode::DrillDown,
        None,
        disabled,
        &|| false,
    );
    let paths: Vec<PathBuf> = match source {
        UpgradeSource::Paths(paths) => paths
            .into_iter()
            .filter(|path| crate::buckets::visible(path, roots, disabled))
            .collect(),
        UpgradeSource::Folder(folder) => library_paths
            .iter()
            .filter(|p| p.starts_with(&folder))
            .cloned()
            .collect(),
        UpgradeSource::Bucket(id) => crate::buckets::view(index, id, roots, disabled)?.paths,
    };
    let (new, library) = crate::upgrade::fingerprints_for(index, &paths, &library_paths)?;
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
    let read = crate::copies::Readers {
        size_of: &|_| None,
        tiny: &crate::copies::tiny_version,
        canceled: &|| false,
        progress: &|_, _| {},
    };
    Ok(
        crate::upgrade::find_originals(&new, &library, &vectors, &read)
            .into_iter()
            .map(|(new, found)| Found { new, found })
            .collect(),
    )
}

/// The library images that look most like `edit`, closest first, for "Add as
/// Edit of…" (D67); `true` if the first is certainly a version of it.
pub(super) fn closest_originals(
    index: &crate::library_index::LibraryIndex,
    edit: PathBuf,
    roots: &[PathBuf],
    disabled: &[PathBuf],
) -> Result<(bool, Vec<PathBuf>), String> {
    let found = find_upgrades(index, UpgradeSource::Paths(vec![edit]), roots, disabled)?;
    let paths = |list: Vec<crate::upgrade::Candidate>| list.into_iter().map(|c| c.path).collect();
    Ok(match found.into_iter().next().map(|found| found.found) {
        Some(Match::Paired(one)) => (true, vec![one.path]),
        Some(Match::Choose(several)) => (false, paths(several)),
        Some(Match::Unmatched { weak, .. }) => (false, paths(weak)),
        None => (false, Vec::new()),
    })
}
