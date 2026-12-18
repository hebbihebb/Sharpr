//! Pasting the light and colour copied in Edit on pictures in Browse and on
//! the Table: each is saved in place the way Edit saves it, from its kept
//! original, and one receipt undoes them all.
use super::*;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use crate::edit::look::Look;
use crate::edit::recipe::Recipe;
use crate::edit::vault::{SaveError, Saved, Vault};
use crate::ui::receipt::{Receipt, ReceiptKey};

/// A save that can be undone: the file, its content and the save's number.
type Done = (PathBuf, String, u64);

fn pictures(count: usize) -> String {
    match count {
        1 => "1 picture".into(),
        n => format!("{n} pictures"),
    }
}

/// `None` when the picture has that light and colour already.
fn paste(vault: &Vault, path: &Path, look: Look) -> Result<Option<Saved>, SaveError> {
    let opened = vault.open(path)?;
    if let Some(reason) = opened.refusal {
        return Err(SaveError::Failed(reason));
    }
    if opened.recipe.look == look {
        return Ok(None);
    }
    let recipe = Recipe {
        look,
        ..opened.recipe
    };
    match vault.save(path, &opened.hash, &opened.base_hash, &recipe) {
        Ok(saved) => Ok(Some(saved)),
        Err(SaveError::Unchanged) => Ok(None),
        Err(error) => Err(error),
    }
}

#[derive(Default)]
struct Outcome {
    done: Vec<Done>,
    failed: usize,
    /// The first reason, with its picture's name.
    error: Option<String>,
}

impl Outcome {
    fn fail(&mut self, path: &Path, error: &SaveError) {
        self.failed += 1;
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        self.error.get_or_insert_with(|| format!("{name}: {error}"));
    }
}

impl SharprWindow {
    pub(super) fn setup_look_paste(&self) {
        let action = gio::SimpleAction::new("paste-look", Some(glib::VariantTy::STRING));
        let weak = self.downgrade();
        action.connect_activate(move |_, value| {
            let paths = value.and_then(|v| v.str()).map(|text| {
                text.split('\n')
                    .filter(|path| !path.is_empty())
                    .map(PathBuf::from)
                    .collect::<Vec<_>>()
            });
            if let (Some(win), Some(paths)) = (weak.upgrade(), paths) {
                win.paste_look_on(paths);
            }
        });
        self.add_action(&action);
    }

    pub(crate) fn has_copied_look(&self) -> bool {
        self.imp().copied_look.get().is_some()
    }

    pub(crate) fn paste_look_on(&self, paths: Vec<PathBuf>) {
        let Some(look) = self.imp().copied_look.get() else {
            return;
        };
        let title = format!("Light and colour on {}", pictures(paths.len()));
        self.change_pictures(title, paths, move |vault, path| paste(vault, path, look), {
            move |win, outcome, wanted| {
                let mut text = match outcome.done.len() {
                    0 if outcome.failed == 0 => "They have that light and colour already".into(),
                    0 => "Light and colour was not pasted".to_string(),
                    n => format!("Pasted light and colour on {}", pictures(n)),
                };
                if outcome.failed == 0 && outcome.done.len() < wanted && !outcome.done.is_empty() {
                    text.push_str(". The others were left as they are");
                }
                win.look_receipt(&text, outcome, true);
            }
        });
    }

    fn look_receipt(&self, text: &str, outcome: Outcome, undo: bool) {
        let text = match &outcome.error {
            Some(error) => format!("{text}. {} skipped, {error}", pictures(outcome.failed)),
            None => text.to_string(),
        };
        let receipt = Receipt::new(&text);
        receipt.set_timeout(if outcome.failed > 0 { 0 } else { 15 });
        if undo && !outcome.done.is_empty() {
            let weak = self.downgrade();
            let done = Rc::new(outcome.done);
            receipt.add_action("Undo", Some(ReceiptKey::Undo), move || {
                if let Some(win) = weak.upgrade() {
                    win.undo_look_paste(&done);
                }
            });
        }
        self.add_receipt(receipt);
    }

    fn undo_look_paste(&self, done: &[Done]) {
        let saves: HashMap<PathBuf, (String, u64)> = done
            .iter()
            .map(|(path, hash, generation)| (path.clone(), (hash.clone(), *generation)))
            .collect();
        let paths = done.iter().map(|(path, ..)| path.clone()).collect();
        self.change_pictures(
            "Putting them back".into(),
            paths,
            move |vault, path| {
                let (hash, generation) = saves.get(path).ok_or(SaveError::Changed)?;
                vault.undo(path, hash, *generation).map(Some)
            },
            |win, outcome, _| {
                let text = format!("{} as before", pictures(outcome.done.len()));
                win.look_receipt(&text, outcome, false);
            },
        );
    }

    /// Runs `work` on each picture on a worker, with a progress line. The
    /// library index and every view follow before `then` is told.
    fn change_pictures(
        &self,
        title: String,
        paths: Vec<PathBuf>,
        work: impl Fn(&Vault, &Path) -> Result<Option<Saved>, SaveError> + Send + 'static,
        then: impl FnOnce(&SharprWindow, Outcome, usize) + 'static,
    ) {
        if paths.is_empty() || !self.allow_file_paths(paths.iter().map(PathBuf::as_path)) {
            return;
        }
        let (vault, index) = {
            let state = self.imp().state.borrow();
            (state.originals.clone(), state.library_index.clone())
        };
        let Some(vault) = vault else {
            self.add_receipt(Receipt::new(
                "Editing needs a Pictures folder to keep originals in",
            ));
            return;
        };
        // A fingerprint pass still reading the old pictures must not record
        // them as the new ones'.
        if let Some(service) = self.imp().fingerprints.borrow().as_ref() {
            service.invalidate();
        }
        let wanted = paths.len();
        let (at, stop) = (
            Arc::new(AtomicUsize::new(0)),
            Arc::new(AtomicBool::new(false)),
        );
        let progress = self.receipt_line().filter(|_| wanted > 1).map(|line| {
            let (at, stop) = (at.clone(), stop.clone());
            let words = title.clone();
            line.progress(
                &title,
                move || stop.store(true, Ordering::Relaxed),
                move || {
                    Some(format!(
                        "{words}: {} of {wanted}",
                        at.load(Ordering::Relaxed)
                    ))
                },
            )
        });
        let disabled = self.write_exclusions();
        let (tx, rx) = async_channel::bounded(1);
        std::thread::spawn(move || {
            let mut outcome = Outcome::default();
            for path in &paths {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                let result = disabled
                    .check([path.as_path()])
                    .map_err(|error| SaveError::Failed(error.to_string()))
                    .and_then(|()| work(&vault, path));
                match result {
                    Ok(Some(saved)) => {
                        let head = saved.record.head.hash;
                        outcome
                            .done
                            .push((path.clone(), head, saved.record.generation));
                    }
                    Ok(None) => {}
                    Err(error) => outcome.fail(path, &error),
                }
                at.fetch_add(1, Ordering::Relaxed);
            }
            if let Some(index) = index.filter(|_| !outcome.done.is_empty()) {
                crate::edit::update_index(&vault, &index);
            }
            let _ = tx.send_blocking(outcome);
        });
        let weak = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let outcome = rx.recv().await;
            drop(progress);
            let (Some(win), Ok(outcome)) = (weak.upgrade(), outcome) else {
                return;
            };
            let changed: Vec<_> = outcome.done.iter().map(|(path, ..)| path.clone()).collect();
            if !changed.is_empty() {
                win.refresh_edited_images(changed);
                win.versions_changed();
            }
            then(&win, outcome, wanted);
        });
    }
}
