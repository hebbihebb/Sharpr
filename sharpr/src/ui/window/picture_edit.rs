//! The window's side of a picture saved in place from Edit mode
//! (`crate::edit::vault`): the save runs on a worker, every view shows the
//! new picture, and a receipt offers Undo.
use super::*;
use crate::edit::vault::{SaveError, Saved, Vault};
use crate::ui::receipt::{Receipt, ReceiptKey};

impl SharprWindow {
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
}
