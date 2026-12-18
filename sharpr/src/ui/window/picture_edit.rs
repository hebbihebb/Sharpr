//! The window's side of a picture saved in place from Edit mode
//! (`crate::edit::vault`): the save runs on a worker, every view shows the
//! new picture, and a receipt offers Undo.
use super::*;
use crate::edit::vault::{SaveError, Saved, Vault};
use crate::ui::receipt::{Receipt, ReceiptKey};

impl SharprWindow {
    pub(super) fn is_in_workspace(&self, path: &Path) -> bool {
        matches!(
            self.work_path_kind(path),
            super::workbench_sidebar::WorkPathKind::InWorkbench(_)
        )
    }

    /// Runs `work`, which changes the file at `path`, on a worker. Then the
    /// library index and every view follow, and `done` gets the result.
    pub(crate) fn write_picture(
        &self,
        path: PathBuf,
        work: impl FnOnce(&Vault, &Path) -> Result<Saved, SaveError> + Send + 'static,
        done: impl FnOnce(&SharprWindow, Result<Saved, SaveError>) + 'static,
    ) {
        let (vault, index) = {
            let state = self.imp().state.borrow();
            (state.originals.clone(), state.library_index.clone())
        };
        let Some(vault) = vault else {
            done(
                self,
                Err(SaveError::Failed(
                    "There is nowhere to keep originals".into(),
                )),
            );
            return;
        };
        // A fingerprint pass still reading the old picture must not record
        // it as the new one's.
        if let Some(service) = self.imp().fingerprints.borrow().as_ref() {
            service.invalidate();
        }
        let disabled = self.write_exclusions();
        let (tx, rx) = async_channel::bounded(1);
        let target = path.clone();
        std::thread::spawn(move || {
            let result = disabled
                .check([target.as_path()])
                .map_err(|error| SaveError::Failed(error.to_string()))
                .and_then(|()| work(&vault, &target));
            if result.is_ok() {
                if let Some(index) = index {
                    crate::edit::update_index(&vault, &index);
                }
            }
            let _ = tx.send_blocking(result);
        });
        let weak = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let result = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err(SaveError::Failed("The save stopped unexpectedly".into())));
            let Some(window) = weak.upgrade() else { return };
            if result.is_ok() {
                window.refresh_edited_images(vec![path]);
            }
            done(&window, result);
        });
    }

    /// Says what was saved, with Undo. Undo only ever undoes this save: if
    /// the picture has changed since, it says so and leaves it alone.
    pub(crate) fn saved_receipt(&self, title: &str, path: &Path, saved: &Saved) {
        let receipt = match &saved.notice {
            Some(notice) => Receipt::new(&format!("{title}. {notice}")),
            None => Receipt::new(title),
        };
        receipt.set_timeout(if saved.notice.is_some() { 0 } else { 10 });
        let weak = self.downgrade();
        let (path, hash, generation) = (
            path.to_path_buf(),
            saved.record.head.hash.clone(),
            saved.record.generation,
        );
        receipt.add_action("Undo", Some(ReceiptKey::Undo), move || {
            let Some(window) = weak.upgrade() else { return };
            let (hash, shown) = (hash.clone(), path.clone());
            window.write_picture(
                path.clone(),
                move |vault, path| vault.undo(path, &hash, generation),
                move |window, result| {
                    let name = shown.file_name().unwrap_or_default().to_string_lossy();
                    let text = match &result {
                        Ok(Saved { notice, .. }) => {
                            let more = notice.as_ref().map(|n| format!(". {n}"));
                            format!("{name} is back as it was{}", more.unwrap_or_default())
                        }
                        Err(error) => format!("{name}: {error}"),
                    };
                    window.add_receipt(Receipt::new(&text));
                    if let Some(edit) = window.edit_session().filter(|_| result.is_ok()) {
                        edit.reload(&shown);
                    }
                },
            );
        });
        self.add_receipt(receipt);
    }

    /// Before Edit mode, editing moved originals onto the Edit Bench. This
    /// offers to put back those nothing has replaced.
    pub(super) fn offer_parked_home(&self, parked: Vec<crate::workbench::ParkedOriginal>) {
        let text = match parked.len() {
            1 => "1 original is still on the Edit Bench, out of its folder".to_string(),
            n => format!("{n} originals are still on the Edit Bench, out of their folders"),
        };
        let receipt = Receipt::new(&text);
        receipt.set_timeout(0);
        let weak = self.downgrade();
        receipt.add_action("Put back", None, move || {
            if let Some(window) = weak.upgrade() {
                window.bring_parked_home(parked.clone());
            }
        });
        self.add_receipt(receipt);
    }

    fn bring_parked_home(&self, parked: Vec<crate::workbench::ParkedOriginal>) {
        let paths = parked.iter().map(|original| original.path.clone());
        if self.without_pending(paths.collect()).len() != parked.len() {
            return;
        }
        let job = crate::file_jobs::Job::BringHome {
            scope: self.workbench_scope(),
            parked,
        };
        self.queue_file_job(
            job,
            "Putting originals back…".into(),
            move |window, report| {
                let moved: Vec<PathBuf> =
                    report.done.iter().map(|(from, _)| from.clone()).collect();
                window.table_file_presence(&moved, false);
                window.drop_paths_from_view(&moved);
                let homes = report.done.iter().filter_map(|(_, to)| to.clone());
                window.show_new_files(homes.collect(), |_| {});
                window.refresh_workbench_after_job();
                let mut text = match moved.len() {
                    1 => "1 original is back in its folder".to_string(),
                    n => format!("{n} originals are back in their folders"),
                };
                if let Some((path, error)) = report.failed.first() {
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    text.push_str(&format!(
                        ". {} stayed on the Edit Bench: {name}: {error}",
                        report.failed.len()
                    ));
                } else if !report.cancelled {
                    let state = window.app_state();
                    state.borrow().settings.set_parked_originals_settled();
                }
                if report.relinked == Some(false) {
                    text.push_str(" (Wallslæd not notified)");
                }
                let receipt = Receipt::new(&text);
                receipt.set_timeout(if report.failed.is_empty() { 10 } else { 0 });
                window.add_receipt(receipt);
            },
        );
    }
}
