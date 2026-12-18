//! The window's side of the AI queue (`crate::edit::queue`): one picture at a
//! time goes to the server, and what comes back is a version of it. The
//! picture itself stays as it is until the user chooses the version.
use super::*;
use crate::comfy::{ComfyError, ProgressEvent};
use crate::edit::queue::{self, Job, Queue, Server};
use crate::edit::vault::{Record, Vault};
use crate::ui::receipt::{Progress, Receipt, ReceiptKey};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;

#[derive(Default)]
pub(super) struct AiQueue {
    pub(super) queue: RefCell<Queue>,
    loaded: Cell<bool>,
    running: RefCell<Option<Running>>,
    /// The server didn't answer; the user says when to try again.
    paused: Cell<bool>,
    batches: RefCell<HashMap<u64, Tally>>,
}

struct Running {
    job: Job,
    cancel: Arc<AtomicBool>,
    _progress: Option<Progress>,
}

#[derive(Default)]
struct Tally {
    done: usize,
    failed: usize,
    error: Option<String>,
}

fn name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

fn pictures(count: usize) -> String {
    match count {
        1 => "1 picture".into(),
        n => format!("{n} pictures"),
    }
}

pub(crate) fn step(event: &ProgressEvent) -> String {
    match event {
        ProgressEvent::Uploading => "sending".into(),
        ProgressEvent::Queued { .. } => "waiting for the server".into(),
        ProgressEvent::Executing { .. } => "working".into(),
        ProgressEvent::Step { value, max, .. } => {
            let percent = u64::from(*value) * 100 / u64::from((*max).max(1));
            format!("{}%", percent.min(100))
        }
        ProgressEvent::Downloading => "getting the result".into(),
        ProgressEvent::Stitching => "fitting it in".into(),
    }
}

impl SharprWindow {
    fn ai_vault(&self) -> Option<Arc<Vault>> {
        self.imp().state.borrow().originals.clone()
    }

    /// Reads what was waiting when Sharpr was closed, and goes on with it.
    pub(super) fn start_ai_queue(&self) {
        let Some(vault) = self.ai_vault() else { return };
        let (tx, rx) = async_channel::bounded(1);
        std::thread::spawn(move || {
            let _ = tx.send_blocking(Queue::load(vault.root()));
        });
        let weak = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let Ok(mut saved) = rx.recv().await else {
                return;
            };
            let Some(win) = weak.upgrade() else { return };
            let ai = &win.imp().ai;
            if ai.loaded.replace(true) {
                return;
            }
            // Jobs asked for before the list was read go last.
            let early = std::mem::take(&mut ai.queue.borrow_mut().jobs);
            for job in early {
                saved.add(job);
            }
            ai.queue.replace(saved);
            win.store_ai_queue();
            win.pump_ai();
        });
    }

    /// Writes the list on a worker; the newest list wins.
    fn store_ai_queue(&self) {
        static WRITING: Mutex<()> = Mutex::new(());
        static NEWEST: AtomicU64 = AtomicU64::new(0);
        let ai = &self.imp().ai;
        let Some(vault) = self.ai_vault().filter(|_| ai.loaded.get()) else {
            return;
        };
        let queue = ai.queue.borrow().clone();
        let mine = NEWEST.fetch_add(1, Ordering::AcqRel) + 1;
        std::thread::spawn(move || {
            let _one = WRITING.lock().unwrap_or_else(|e| e.into_inner());
            if NEWEST.load(Ordering::Acquire) != mine {
                return;
            }
            if let Err(error) = queue.store(vault.root()) {
                eprintln!("[ai] the queue couldn't be written: {error}");
            }
        });
    }

    /// Whether the server is set up; says what is missing if not.
    pub(crate) fn ai_ready(&self) -> bool {
        let (enabled, url) = {
            let state = self.imp().state.borrow();
            (
                state.settings.workbench_bridge_enabled(),
                state.settings.workbench_bridge_url(),
            )
        };
        let missing = if !enabled {
            "Turn on the AI server in Preferences first"
        } else if url.trim().is_empty() {
            "Set the address of the AI server in Preferences first"
        } else if self.ai_vault().is_none() {
            "There is nowhere to keep originals"
        } else {
            return true;
        };
        self.add_receipt(Receipt::new(missing));
        false
    }

    /// Adds jobs to the end of the queue. Returns how many are new.
    pub(crate) fn queue_ai(&self, jobs: Vec<Job>) -> usize {
        let paths: Vec<&Path> = jobs.iter().map(|job| job.path.as_path()).collect();
        if !self.ai_ready() || !self.allow_file_paths(paths) {
            return 0;
        }
        let ai = &self.imp().ai;
        let added = {
            let mut queue = ai.queue.borrow_mut();
            jobs.into_iter()
                .filter(|job| queue.add(job.clone()))
                .count()
        };
        if added == 0 {
            self.add_receipt(Receipt::new("It is in the queue already"));
            return 0;
        }
        ai.paused.set(false);
        self.store_ai_queue();
        self.pump_ai();
        added
    }

    /// Queues `preset` for pictures as they are in their folders. Several
    /// together are a batch, whose results wait in the review.
    pub(crate) fn queue_ai_preset(&self, preset: &str, label: &str, paths: Vec<PathBuf>) {
        let count = paths.len();
        let batch = (count > 1).then(|| self.imp().ai.queue.borrow_mut().number());
        let jobs = paths.into_iter().map(|path| Job {
            id: 0,
            path,
            preset: preset.into(),
            label: label.into(),
            canvas: None,
            mask: None,
            batch,
        });
        let added = self.queue_ai(jobs.collect());
        if count > 1 && added > 0 {
            self.add_receipt(Receipt::new(&format!(
                "{label}: {} in the queue. The originals stay as they are",
                pictures(added)
            )));
        }
    }

    /// The names of the jobs waiting or running for the picture at `path`.
    pub(crate) fn ai_jobs_of(&self, path: &Path) -> Vec<String> {
        let queue = self.imp().ai.queue.borrow();
        let here = queue.jobs.iter().filter(|job| job.path == path);
        here.map(|job| job.label.clone()).collect()
    }

    /// Starts the next job if none is running.
    pub(super) fn pump_ai(&self) {
        let ai = &self.imp().ai;
        if ai.running.borrow().is_some() || ai.paused.get() || !ai.loaded.get() {
            return;
        }
        let (Some(job), Some(vault)) = (ai.queue.borrow().jobs.first().cloned(), self.ai_vault())
        else {
            return;
        };
        let server = {
            let state = self.imp().state.borrow();
            if !state.settings.workbench_bridge_enabled() {
                return;
            }
            let Some(presets) = crate::comfy::presets_dir() else {
                return;
            };
            Server {
                url: state.settings.workbench_bridge_url(),
                presets,
                disabled: state.disabled_folders.clone(),
            }
        };
        let cancel = Arc::new(AtomicBool::new(false));
        let status = Arc::new(Mutex::new(String::from("starting")));
        let title = format!("{} of {}", job.label, name(&job.path));
        let progress = self.receipt_line().map(|line| {
            let (stop, status, weak) = (cancel.clone(), status.clone(), self.downgrade());
            let text = title.clone();
            line.progress(
                &format!("{title}: starting"),
                move || stop.store(true, Ordering::Relaxed),
                move || {
                    let win = weak.upgrade()?;
                    let more = win.imp().ai.queue.borrow().jobs.len().saturating_sub(1);
                    let status = status.lock().ok()?.clone();
                    Some(match more {
                        0 => format!("{text}: {status}"),
                        n => format!("{text}: {status}. {n} more waiting"),
                    })
                },
            )
        });
        let (tx, rx) = async_channel::bounded(1);
        let (worker_job, stop) = (job.clone(), cancel.clone());
        std::thread::spawn(move || {
            let result = queue::run(&worker_job, &vault, &server, &stop, |event| {
                if let Ok(mut status) = status.lock() {
                    *status = step(&event);
                }
            });
            let _ = tx.send_blocking(result);
        });
        ai.running.replace(Some(Running {
            job,
            cancel,
            _progress: progress,
        }));
        self.ai_changed();
        let weak = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let result = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err(ComfyError::Io("The work stopped unexpectedly".into())));
            if let Some(win) = weak.upgrade() {
                win.ai_finished(result);
            }
        });
    }

    fn ai_finished(&self, result: Result<(Record, String), ComfyError>) {
        let ai = &self.imp().ai;
        let Some(Running { job, cancel, .. }) = ai.running.take() else {
            return;
        };
        let unreachable = matches!(
            result,
            Err(ComfyError::Unreachable(_)
                | ComfyError::InvalidUrl(_)
                | ComfyError::FlatpakSandboxBlocked(_))
        );
        // Stop in the receipt: nothing of what is waiting either.
        if cancel.load(Ordering::Relaxed) && result.is_err() {
            let dropped = std::mem::take(&mut ai.queue.borrow_mut().jobs);
            ai.batches.borrow_mut().clear();
            self.store_ai_queue();
            let text = match dropped.len() {
                1 => format!("{} of {} stopped", job.label, name(&job.path)),
                n => format!("Stopped. {} were not done", pictures(n)),
            };
            let receipt = Receipt::new(&text);
            receipt.set_timeout(10);
            let weak = self.downgrade();
            receipt.add_action("Go on", Some(ReceiptKey::Undo), move || {
                if let Some(win) = weak.upgrade() {
                    win.queue_ai(dropped.clone());
                }
            });
            self.add_receipt(receipt);
            self.ai_changed();
            return;
        }
        if unreachable {
            ai.paused.set(true);
            let waiting = ai.queue.borrow().jobs.len();
            let receipt = Receipt::new(&format!(
                "The AI server doesn't answer. {} waiting",
                pictures(waiting)
            ));
            receipt.set_timeout(0);
            let weak = self.downgrade();
            receipt.add_action("Try again", None, move || {
                if let Some(win) = weak.upgrade() {
                    win.imp().ai.paused.set(false);
                    win.pump_ai();
                }
            });
            let weak = self.downgrade();
            receipt.add_action("Forget them", None, move || {
                if let Some(win) = weak.upgrade() {
                    win.imp().ai.queue.borrow_mut().jobs.clear();
                    win.store_ai_queue();
                    win.ai_changed();
                }
            });
            self.add_receipt(receipt);
            self.ai_changed();
            return;
        }
        ai.queue
            .borrow_mut()
            .jobs
            .retain(|other| other.id != job.id);
        self.store_ai_queue();
        match (&result, job.batch) {
            (_, Some(batch)) => self.ai_batch_step(batch, &job, result.as_ref().err()),
            (Ok((record, version)), None) => {
                let shown = self
                    .edit_session()
                    .is_some_and(|edit| edit.version_arrived(record, version));
                let text = format!("{} of {} is ready", job.label, name(&job.path));
                let receipt = Receipt::new(&text);
                if !shown {
                    receipt.set_timeout(0);
                    let weak = self.downgrade();
                    let (path, version) = (job.path.clone(), version.clone());
                    receipt.add_action("Open", Some(ReceiptKey::Open), move || {
                        if let Some(win) = weak.upgrade() {
                            win.edit_version(path.clone(), Some(version.clone()));
                        }
                    });
                }
                self.add_receipt(receipt);
            }
            (Err(error), None) => {
                let receipt =
                    Receipt::new(&format!("{} of {}: {error}", job.label, name(&job.path)));
                receipt.set_timeout(0);
                self.add_receipt(receipt);
            }
        }
        self.ai_changed();
        self.versions_changed();
        self.pump_ai();
    }

    fn ai_batch_step(&self, batch: u64, job: &Job, error: Option<&ComfyError>) {
        let ai = &self.imp().ai;
        let more = ai
            .queue
            .borrow()
            .jobs
            .iter()
            .any(|j| j.batch == Some(batch));
        let mut batches = ai.batches.borrow_mut();
        let tally = batches.entry(batch).or_default();
        match error {
            None => tally.done += 1,
            Some(error) => {
                tally.failed += 1;
                let text = format!("{}: {error}", name(&job.path));
                tally.error.get_or_insert(text);
            }
        }
        if more {
            return;
        }
        let Some(Tally {
            done,
            failed,
            error,
        }) = batches.remove(&batch)
        else {
            return;
        };
        drop(batches);
        let mut text = format!("{}: {} ready", job.label, pictures(done));
        if let Some(error) = error {
            text.push_str(&format!(". {failed} failed, the first was {error}"));
        }
        let receipt = Receipt::new(&text);
        receipt.set_timeout(if failed > 0 { 0 } else { 15 });
        if done > 0 {
            let weak = self.downgrade();
            receipt.add_action("Review", Some(ReceiptKey::Open), move || {
                if let Some(win) = weak.upgrade() {
                    win.open_version_review();
                }
            });
        }
        self.add_receipt(receipt);
    }

    /// The queue changed: Edit mode shows what is on its way.
    fn ai_changed(&self) {
        if let Some(edit) = self.edit_session() {
            edit.sync();
        }
    }
}
