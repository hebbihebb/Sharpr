//! Table Mode for Workbenches (D53, D54, D57): the saved layout, `ORIG`
//! cues, first-open grouping, Auto-Group, suggested labels, Save Pile as
//! Bucket and the Arrived tray feed.
//!
//! Every database read, vector lookup and model call runs on a worker;
//! only the board changes on the GTK thread. Saves go through one saver
//! thread in order, debounced after edits and flushed on leaving and on
//! closing. Ordinary folders, buckets, searches and selections stay
//! session-only.
use super::table_controller::TableController;
use super::*;
use crate::library_index::StoredBoard;
use crate::table::board::{CardId, PileId, PlannedPile};
use crate::table::grouping::{self, GroupCard, LabelScore};
use crate::table::persist;
use crate::ui::table::canvas::{CardMeta, OriginalBadge};
use crate::workbench::Workbench;
use std::collections::HashSet;
use std::sync::Mutex;

/// Board edits are saved this long after the last one.
const SAVE_DEBOUNCE_MS: u64 = 700;
/// Closing waits at most this long for the last save.
const CLOSE_FLUSH: std::time::Duration = std::time::Duration::from_secs(3);

/// The open Workbench board's persistence state.
pub(super) struct Persist {
    pub(super) workbench_id: i64,
    pub(super) root: PathBuf,
    /// The saved layout (or first-open grouping) is on the board, so
    /// edits may be saved. Until then nothing is written.
    pub(super) ready: bool,
    /// An edit came before `ready`.
    dirty: bool,
    debounce: u64,
    /// The last save failed; shown once until a save succeeds.
    error: Option<String>,
    /// The layout differs from the last one handed to the saver; a save
    /// is waiting for the debounce.
    pending: bool,
    /// The layout last handed to the saver (or loaded), to tell a real
    /// change from a selection or focus move.
    last_sent: Option<StoredBoard>,
    /// Sequence of the last save queued, and of the last one the saver
    /// confirmed written: `saved` shows only when they meet (D58).
    queued_seq: u64,
    acked_seq: u64,
}

enum SaveJob {
    /// The rows as loaded, which later saves diff against.
    Base(i64, StoredBoard),
    /// Board, sequence and layout.
    Save(i64, u64, StoredBoard),
    Flush,
}

/// The saver's reply: the board and sequence written, or why not.
type SaveAck = Result<(i64, u64), (i64, u64, String)>;

/// One thread writes every Workbench board in order.
pub(super) struct Saver {
    jobs: std::sync::mpsc::Sender<(SaveJob, Option<std::sync::mpsc::Sender<()>>)>,
}

/// Embedded vocabulary for suggested labels, keyed by the model files' stamps.
static LABELS: Mutex<Option<(String, Arc<LabelVectors>)>> = Mutex::new(None);

struct Loaded {
    stored: Option<StoredBoard>,
    /// Relative path → retired (`ORIG · In Work`) or not (`ORIG`).
    origins: HashMap<PathBuf, bool>,
    plan: Option<grouping::Plan>,
}

impl Saver {
    fn start(index: Arc<LibraryIndex>, errors: async_channel::Sender<SaveAck>) -> Self {
        let (tx, rx) = std::sync::mpsc::channel::<(SaveJob, Option<std::sync::mpsc::Sender<()>>)>();
        let _ = std::thread::Builder::new()
            .name("table-layout-save".into())
            .spawn(move || {
                let mut last_ok: HashMap<i64, StoredBoard> = HashMap::new();
                let mut queue = std::collections::VecDeque::new();
                while let Ok(first) = rx.recv() {
                    queue.push_back(first);
                    queue.extend(rx.try_iter());
                    while let Some((job, done)) = queue.pop_front() {
                        match job {
                            SaveJob::Base(id, board) => {
                                last_ok.insert(id, board);
                            }
                            // A newer save of the same board supersedes this
                            // one; its acknowledgement covers both.
                            SaveJob::Save(id, _, _)
                                if done.is_none()
                                    && queue.iter().any(|(job, _)| {
                                        matches!(job, SaveJob::Save(next, _, _) if *next == id)
                                    }) => {}
                            SaveJob::Save(id, seq, board) => {
                                if last_ok.get(&id) == Some(&board) {
                                    // Nothing changed since the last good save.
                                    let _ = errors.send_blocking(Ok((id, seq)));
                                } else {
                                    match index.save_workbench_board(id, &board, last_ok.get(&id)) {
                                        Ok(()) => {
                                            last_ok.insert(id, board);
                                            let _ = errors.send_blocking(Ok((id, seq)));
                                        }
                                        Err(error) => {
                                            let _ = errors
                                                .send_blocking(Err((id, seq, error.to_string())));
                                        }
                                    }
                                }
                            }
                            SaveJob::Flush => {}
                        }
                        if let Some(done) = done {
                            let _ = done.send(());
                        }
                    }
                }
            });
        Self { jobs: tx }
    }

    fn send(&self, job: SaveJob) {
        let _ = self.jobs.send((job, None));
    }
}

/// Runs `work` on a thread and `done` with its result on the GTK thread.
fn worker<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
    done: impl FnOnce(T) + 'static,
) {
    let (tx, rx) = async_channel::bounded(1);
    std::thread::spawn(move || {
        let _ = tx.send_blocking(work());
    });
    glib::MainContext::default().spawn_local(async move {
        if let Ok(result) = rx.recv().await {
            done(result);
        }
    });
}

/// The current fingerprint of each path, read on a worker.
fn fingerprints(index: &LibraryIndex, paths: &[PathBuf]) -> Vec<Option<String>> {
    paths
        .iter()
        .map(|path| {
            let metadata = std::fs::metadata(path).ok()?;
            let (size, mtime) = crate::fingerprint::file_stamp(&metadata);
            index.fresh_fingerprint(path, size, mtime).ok().flatten()
        })
        .collect()
}

/// The stored visual-search vectors, through the searcher's cache. Never
/// starts the model.
/// The suggestion vocabulary's query vectors, by label.
type LabelVectors = Vec<(String, Vec<f32>)>;

/// Each pile asked about, its members then, and the label it scored.
type ScoredPiles = Vec<(PileId, Vec<CardId>, Option<LabelScore>)>;

fn stored_vectors(
    searcher: Option<&crate::visual_search::search::Searcher>,
) -> Option<crate::visual_search::search::Vectors> {
    searcher?.vectors(&|| false).ok()
}

/// The vocabulary's generic-corrected query vectors, embedded once per
/// model by the local `llama-server`. `None` when the model is missing or
/// cannot start; no network, no tags.
fn label_vectors(searcher: &crate::visual_search::search::Searcher) -> Option<Arc<LabelVectors>> {
    let files = crate::visual_search::files::locate().ok()?;
    let stamp = |path: &Path| {
        std::fs::metadata(path)
            .ok()
            .map(|m| crate::fingerprint::file_stamp(&m))
    };
    let key = format!("{:?}", (stamp(&files.model), stamp(&files.projector)));
    if let Some((cached, vectors)) = LABELS.lock().ok()?.as_ref() {
        if *cached == key {
            return Some(vectors.clone());
        }
    }
    let mut out = Vec::with_capacity(grouping::VOCABULARY.len());
    for label in grouping::VOCABULARY {
        let prepared = searcher.prepare(label, &|| false).ok()?;
        out.push((label.to_string(), prepared.specific));
    }
    let out = Arc::new(out);
    if let Ok(mut cache) = LABELS.lock() {
        *cache = Some((key, out.clone()));
    }
    Some(out)
}

impl SharprWindow {
    fn table_index(&self) -> Option<Arc<LibraryIndex>> {
        let state = self.imp().state.borrow();
        if state.bucket_migration_pending || state.bucket_migration_error.is_some() {
            return None;
        }
        state.library_index.clone()
    }

    fn table_saver(&self, table: &TableController) -> Option<()> {
        if table.saver.borrow().is_some() {
            return Some(());
        }
        let index = self.table_index()?;
        let (tx, rx) = async_channel::unbounded();
        table.saver.replace(Some(Saver::start(index, tx)));
        let weak = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            while let Ok(result) = rx.recv().await {
                let Some(win) = weak.upgrade() else { return };
                win.table_save_result(result);
            }
        });
        Some(())
    }

    fn table_save_result(&self, result: SaveAck) {
        let Some(table) = self.table() else { return };
        let message = {
            let mut persist = table.persist.borrow_mut();
            let Some(persist) = persist.as_mut() else {
                return;
            };
            match result {
                Ok((id, seq)) if id == persist.workbench_id => {
                    persist.acked_seq = persist.acked_seq.max(seq);
                    persist.error = None;
                    None
                }
                Err((id, seq, error)) if id == persist.workbench_id => {
                    persist.acked_seq = persist.acked_seq.max(seq);
                    let first = persist.error.is_none();
                    persist.error = Some(error.clone());
                    first.then(|| format!(
                        "Layout couldn't be saved ({error}). The board stays as it is; Sharpr retries on the next change"
                    ))
                }
                _ => None,
            }
        };
        if let Some(message) = message {
            if self.table_active() {
                table.page.canvas.show_status(message);
            } else {
                self.add_receipt(crate::ui::receipt::Receipt::new(&message));
            }
        }
        self.table_refresh_badge(&table);
    }

    /// The bar's persistence badge, from the open board's real state (D57):
    /// `saved` only once the saver confirmed the latest layout.
    pub(super) fn table_refresh_badge(&self, table: &TableController) {
        use crate::ui::table_page::Badge;
        let badge = match table.persist.borrow().as_ref() {
            None => Badge::Session(table.session_note.borrow().clone()),
            Some(p) if !p.ready => Badge::Loading,
            Some(Persist {
                error: Some(error), ..
            }) => Badge::Failed(error.clone()),
            Some(p) if p.pending || p.acked_seq < p.queued_seq => Badge::Saving,
            Some(_) => Badge::Saved,
        };
        table.page.set_badge(badge);
    }

    /// Called on every board change (`TableCanvas::set_edit_handler`).
    pub(super) fn table_board_edited(&self) {
        let Some(table) = self.table() else { return };
        // Only a real layout change needs saving; a selection or focus move
        // leaves the badge alone.
        let layout = {
            let persist = table.persist.borrow();
            let Some(persist) = persist.as_ref() else {
                return;
            };
            persist.ready.then(|| {
                table
                    .page
                    .canvas
                    .snapshot(|board, camera| persist::to_stored(board, &persist.root, camera))
            })
        };
        let debounce = {
            let mut persist = table.persist.borrow_mut();
            let Some(persist) = persist.as_mut() else {
                return;
            };
            match layout {
                None => persist.dirty = true,
                Some(layout) if layout.is_some() && layout == persist.last_sent => {
                    // Back to what the saver has (or is writing).
                    persist.pending = false;
                    persist.debounce = persist.debounce.wrapping_add(1);
                }
                Some(_) => {
                    persist.pending = true;
                    persist.debounce = persist.debounce.wrapping_add(1);
                }
            }
            persist.pending.then_some(persist.debounce)
        };
        self.table_refresh_badge(&table);
        let Some(debounce) = debounce else { return };
        let weak = self.downgrade();
        glib::timeout_add_local_once(
            std::time::Duration::from_millis(SAVE_DEBOUNCE_MS),
            move || {
                let Some(win) = weak.upgrade() else { return };
                let Some(table) = win.table() else { return };
                if table
                    .persist
                    .borrow()
                    .as_ref()
                    .is_some_and(|p| p.debounce == debounce)
                {
                    win.table_save_now(&table, None);
                    win.table_request_labels(&table);
                }
            },
        );
    }

    /// Queues a save of the open board; `done` is told once it is written.
    fn table_save_now(&self, table: &TableController, done: Option<std::sync::mpsc::Sender<()>>) {
        let layout = {
            let persist = table.persist.borrow();
            persist.as_ref().filter(|p| p.ready).and_then(|p| {
                table
                    .page
                    .canvas
                    .snapshot(|board, camera| persist::to_stored(board, &p.root, camera))
                    .map(|stored| (p.workbench_id, stored))
            })
        };
        if self.table_saver(table).is_none() {
            return;
        }
        let job = {
            let mut persist = table.persist.borrow_mut();
            let persist = persist.as_mut();
            let job = match (persist, layout) {
                (Some(persist), Some((id, stored))) => {
                    persist.debounce = persist.debounce.wrapping_add(1);
                    persist.pending = false;
                    if persist.last_sent.as_ref() == Some(&stored) && persist.error.is_none() {
                        None
                    } else {
                        persist.queued_seq = persist.queued_seq.wrapping_add(1);
                        persist.last_sent = Some(stored.clone());
                        Some(SaveJob::Save(id, persist.queued_seq, stored))
                    }
                }
                (Some(persist), None) => {
                    persist.debounce = persist.debounce.wrapping_add(1);
                    None
                }
                _ => None,
            };
            job
        };
        if let Some(saver) = table.saver.borrow().as_ref() {
            let _ = saver.jobs.send((job.unwrap_or(SaveJob::Flush), done));
        }
        self.table_refresh_badge(table);
    }

    /// Saves the board before Table Mode leaves it.
    pub(super) fn table_save_on_leave(&self, table: &TableController) {
        self.table_save_now(table, None);
    }

    /// On closing the window: write the open board and wait (briefly) for
    /// every queued save, so the last move isn't lost.
    pub(super) fn flush_table_layout(&self) {
        let Some(table) = self.table() else { return };
        if table.saver.borrow().is_none() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        if self.table_active() {
            self.table_save_now(&table, Some(tx));
        } else if let Some(saver) = table.saver.borrow().as_ref() {
            let _ = saver.jobs.send((SaveJob::Flush, Some(tx)));
        }
        let _ = rx.recv_timeout(CLOSE_FLUSH);
    }

    /// A new board opened: forget the last one's persistence and, for a
    /// whole Workbench, load its saved layout (or group it) on a worker.
    pub(super) fn table_board_opened(&self, table: &TableController, workbench: Option<Workbench>) {
        table.persist.replace(None);
        table.session_note.replace(None);
        table.deferred_layout.take();
        table.page.clear_arrived();
        table
            .load_generation
            .set(table.load_generation.get().wrapping_add(1));
        let Some(workbench) = workbench else { return };
        let Some(index) = self.table_index() else {
            return;
        };
        table.persist.replace(Some(Persist {
            workbench_id: workbench.id,
            root: workbench.folder.path.clone(),
            ready: false,
            dirty: false,
            debounce: 0,
            error: None,
            pending: false,
            last_sent: None,
            queued_seq: 0,
            acked_seq: 0,
        }));
        let generation = table.load_generation.get();
        let opened_at = table.page.canvas.edit_count();
        let root = workbench.folder.path.clone();
        let cards: Vec<(PathBuf, (u32, u32))> = table
            .page
            .canvas
            .snapshot(|board, _| {
                (0..board.card_count() as CardId)
                    .map(|id| (board.card(id).path.clone(), board.card(id).image))
                    .collect()
            })
            .unwrap_or_default();
        let searcher = self.imp().visual_searcher.borrow().clone();
        let id = workbench.id;
        let worker_root = root.clone();
        let weak = self.downgrade();
        worker(
            move || -> Result<Loaded, String> {
                let stored = index.workbench_board(id).map_err(|e| e.to_string())?;
                let origins = index
                    .workbench_origins(id)
                    .map_err(|e| e.to_string())?
                    .into_iter()
                    .map(|origin| (origin.relative_path, origin.status == "retired"))
                    .collect::<HashMap<_, _>>();
                let plan = if stored.is_none() {
                    let paths: Vec<PathBuf> = cards.iter().map(|(p, _)| p.clone()).collect();
                    let vectors = stored_vectors(searcher.as_ref());
                    let hashes = if vectors.is_some() {
                        fingerprints(&index, &paths)
                    } else {
                        vec![None; paths.len()]
                    };
                    let relative: Vec<PathBuf> = paths
                        .iter()
                        .map(|p| p.strip_prefix(&worker_root).unwrap_or(p).to_path_buf())
                        .collect();
                    let subfolders: Vec<Option<String>> = relative
                        .iter()
                        .map(|r| {
                            r.parent()
                                .filter(|p| !p.as_os_str().is_empty())
                                .map(|p| p.to_string_lossy().into_owned())
                        })
                        .collect();
                    let group_cards: Vec<GroupCard> = cards
                        .iter()
                        .enumerate()
                        .map(|(i, (_, (w, h)))| GroupCard {
                            vector: vectors
                                .as_ref()
                                .zip(hashes[i].as_ref())
                                .and_then(|(v, hash)| v.get(hash))
                                .map(Vec::as_slice),
                            original: origins.contains_key(&relative[i])
                                || grouping::in_originals(&relative[i]),
                            rejected: grouping::is_rejected(&relative[i]),
                            pixels: u64::from(*w) * u64::from(*h),
                            subfolder: subfolders[i].as_deref(),
                        })
                        .collect();
                    grouping::first_open(&group_cards, &|| false)
                } else {
                    None
                };
                Ok(Loaded {
                    stored,
                    origins,
                    plan,
                })
            },
            move |result| {
                let Some(win) = weak.upgrade() else { return };
                let Some(table) = win.table() else { return };
                if table.load_generation.get() != generation {
                    return;
                }
                if table.page.canvas.is_loaded() {
                    win.table_workbench_loaded(&table, &root, opened_at, result);
                } else {
                    table
                        .deferred_layout
                        .replace(Some(Box::new(move |win, table| {
                            win.table_workbench_loaded(table, &root, opened_at, result);
                        })));
                }
            },
        );
    }

    fn table_workbench_loaded(
        &self,
        table: &TableController,
        root: &Path,
        opened_at: u64,
        result: Result<Loaded, String>,
    ) {
        let canvas = &table.page.canvas;
        let loaded = match result {
            Ok(loaded) => loaded,
            Err(error) => {
                // Without the saved rows, saving would overwrite them.
                table.persist.replace(None);
                table
                    .session_note
                    .replace(Some(format!("The saved layout couldn't be read ({error})")));
                self.table_refresh_badge(table);
                canvas.show_status(format!(
                    "The saved layout couldn't be read ({error}); this board won't be saved"
                ));
                return;
            }
        };
        canvas.update_meta(|path, meta| {
            let Ok(relative) = path.strip_prefix(root) else {
                return;
            };
            meta.subfolder = relative
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .map(|p| p.to_string_lossy().into_owned());
            meta.original = match loaded.origins.get(relative) {
                Some(true) => Some(OriginalBadge::InWork),
                Some(false) => Some(OriginalBadge::Original),
                None if grouping::in_originals(relative) => Some(OriginalBadge::Original),
                None => None,
            };
        });
        let id = table.persist.borrow().as_ref().map(|p| p.workbench_id);
        let Some(id) = id else { return };
        let first_open = loaded.stored.is_none();
        if let Some(stored) = loaded.stored {
            if canvas.edit_count() != opened_at {
                // A late layout must neither replace edits nor let edits made
                // against the temporary layout overwrite the saved layout.
                table.persist.replace(None);
                table.session_note.replace(Some(
                    "The edits made while the saved layout loaded stay in this session".into(),
                ));
                self.table_refresh_badge(table);
                canvas.show_status(
                    "This session keeps the edits made while the saved layout loaded".into(),
                );
                return;
            }
            let layout = canvas
                .snapshot(|board, _| persist::from_stored(board, root, &stored))
                .map(|(layout, camera)| canvas.apply_saved(layout, camera));
            if let Some(unplaced) = layout {
                self.table_take_in(table, unplaced);
            }
            // Later saves diff against what is on the board now, so rows
            // for files that are away are never touched.
            let base = canvas.snapshot(|board, camera| persist::to_stored(board, root, camera));
            if let Some(persist) = table.persist.borrow_mut().as_mut() {
                persist.last_sent = base.clone();
            }
            if self.table_saver(table).is_some() {
                if let (Some(saver), Some(base)) = (table.saver.borrow().as_ref(), base) {
                    saver.send(SaveJob::Base(id, base));
                }
            }
        } else if let Some(plan) = loaded.plan {
            if canvas.edit_count() == opened_at {
                let piles: Vec<PlannedPile> = plan
                    .piles
                    .iter()
                    .map(|pile| PlannedPile {
                        members: pile.members.iter().map(|&i| i as CardId).collect(),
                        title: pile.title.clone(),
                        folded: pile.folded,
                        auto: pile.auto,
                    })
                    .collect();
                let loose: Vec<CardId> = plan.loose.iter().map(|&i| i as CardId).collect();
                canvas.apply_plan(&piles, &loose);
                if plan.indexed == 0 {
                    canvas.show_status(
                        "Visual search hasn't indexed these images yet, so they're grouped by folder"
                            .into(),
                    );
                }
            }
            // Otherwise the user moved first: their board wins (F1).
        }
        let dirty = {
            let mut persist = table.persist.borrow_mut();
            let Some(persist) = persist.as_mut() else {
                return;
            };
            persist.ready = true;
            std::mem::take(&mut persist.dirty)
        };
        // A first-open grouping is saved at once, so reopening never
        // regroups; an edit made while loading is saved too.
        if dirty || first_open {
            self.table_save_now(table, None);
        }
        self.table_refresh_badge(table);
        self.table_request_labels(table);
    }

    /// Scores unnamed grouped piles against the label vocabulary on a
    /// worker. Skipped for the session once the model can't run.
    pub(super) fn table_request_labels(&self, table: &TableController) {
        if table.labels_running.get() || table.labels_unavailable.get() {
            return;
        }
        let Some(searcher) = self.imp().visual_searcher.borrow().clone() else {
            return;
        };
        let Some(index) = self.table_index() else {
            return;
        };
        let wanted: Vec<(PileId, Vec<CardId>, Vec<PathBuf>)> = table
            .page
            .canvas
            .snapshot(|board, _| {
                board
                    .piles_needing_labels()
                    .into_iter()
                    .map(|(pid, members)| {
                        let paths = members
                            .iter()
                            .filter(|&&id| board.is_live(id))
                            .map(|&id| board.card(id).path.clone())
                            .collect();
                        (pid, members, paths)
                    })
                    .collect()
            })
            .unwrap_or_default();
        if wanted.is_empty() {
            return;
        }
        table.labels_running.set(true);
        let generation = table.load_generation.get();
        let weak = self.downgrade();
        worker(
            move || -> Option<ScoredPiles> {
                let vectors = stored_vectors(Some(&searcher));
                let means: Vec<Option<Vec<f32>>> = wanted
                    .iter()
                    .map(|(_, _, paths)| {
                        let vectors = vectors.as_ref()?;
                        let hashes = fingerprints(&index, paths);
                        let found: Vec<&[f32]> = hashes
                            .iter()
                            .flatten()
                            .filter_map(|hash| vectors.get(hash).map(Vec::as_slice))
                            .collect();
                        grouping::mean_vector(&found)
                    })
                    .collect();
                let labels = if means.iter().any(Option::is_some) {
                    Some(label_vectors(&searcher)?)
                } else {
                    None
                };
                Some(
                    wanted
                        .into_iter()
                        .zip(means)
                        .map(|((pid, members, _), mean)| {
                            let score = match (mean, labels.as_deref()) {
                                (Some(mean), Some(labels)) => grouping::suggest(&mean, labels),
                                _ => None,
                            };
                            (pid, members, score)
                        })
                        .collect(),
                )
            },
            move |result| {
                let Some(win) = weak.upgrade() else { return };
                let Some(table) = win.table() else { return };
                table.labels_running.set(false);
                if table.load_generation.get() != generation {
                    return;
                }
                let Some(scores) = result else {
                    // No model, or it couldn't start: stay unnamed.
                    table.labels_unavailable.set(true);
                    return;
                };
                let mut changed = false;
                for (pid, members, score) in scores {
                    let (label, confidence) = match score {
                        Some(score) => (score.label, score.confidence),
                        // Not indexed yet: leave unnamed until next time.
                        None => (None, persist::UNSCORED as f32),
                    };
                    changed |= table
                        .page
                        .canvas
                        .set_suggestion(pid, &members, label, confidence);
                }
                if changed && table.persist.borrow().as_ref().is_some_and(|p| p.ready) {
                    win.table_save_now(&table, None);
                }
            },
        );
    }

    pub(super) fn table_auto_group(&self) {
        let Some(table) = self.table_for_action() else {
            return;
        };
        let canvas = &table.page.canvas;
        let loose: Vec<(CardId, PathBuf, u64)> = canvas
            .snapshot(|board, _| {
                board
                    .loose_cards()
                    .into_iter()
                    .map(|id| {
                        let card = board.card(id);
                        let pixels = u64::from(card.image.0) * u64::from(card.image.1);
                        (id, card.path.clone(), pixels)
                    })
                    .collect()
            })
            .unwrap_or_default();
        // Each new pile is led by its original, then ordered by resolution.
        let ranks: Vec<_> = loose
            .iter()
            .map(|(_, path, pixels)| {
                let original = canvas
                    .meta_of(path)
                    .is_some_and(|meta| meta.original.is_some());
                grouping::pile_rank(original, *pixels)
            })
            .collect();
        if loose.len() < 2 {
            table
                .page
                .canvas
                .show_status("No loose cards to group".into());
            return;
        }
        let Some(index) = self.table_index() else {
            return;
        };
        let searcher = self.imp().visual_searcher.borrow().clone();
        let generation = table.load_generation.get();
        let weak = self.downgrade();
        worker(
            move || -> Option<Vec<Vec<CardId>>> {
                let vectors = stored_vectors(searcher.as_ref())?;
                let paths: Vec<PathBuf> = loose.iter().map(|(_, p, _)| p.clone()).collect();
                let hashes = fingerprints(&index, &paths);
                let found: Vec<Option<&[f32]>> = hashes
                    .iter()
                    .map(|hash| {
                        hash.as_ref()
                            .and_then(|h| vectors.get(h))
                            .map(Vec::as_slice)
                    })
                    .collect();
                if found.iter().all(Option::is_none) {
                    return None;
                }
                let clusters = grouping::cluster(&found, &|| false)?;
                Some(
                    clusters
                        .into_iter()
                        .map(|mut members| {
                            members.sort_by_key(|&i| ranks[i]);
                            members.into_iter().map(|i| loose[i].0).collect()
                        })
                        .collect(),
                )
            },
            move |clusters| {
                let Some(win) = weak.upgrade() else { return };
                let Some(table) = win.table() else { return };
                if table.load_generation.get() != generation || !win.table_active() {
                    return;
                }
                let canvas = &table.page.canvas;
                match clusters {
                    None => canvas.show_status(
                        "Visual search hasn't indexed these images yet, so Auto-Group can't compare them"
                            .into(),
                    ),
                    Some(clusters) => {
                        if canvas.auto_group(&clusters) == 0 {
                            canvas.show_status("No similar loose cards to group".into());
                        } else {
                            win.table_request_labels(&table);
                        }
                    }
                }
            },
        );
    }

    /// Save Pile as Bucket… (D53): an explicit, one-way snapshot of the
    /// focused pile's files into a new bucket.
    pub(crate) fn table_bucket_ready(&self) -> bool {
        self.table_index().is_some()
    }

    pub(super) fn table_add_to_bucket(&self) {
        let Some(table) = self.table_for_action() else {
            return;
        };
        let canvas = &table.page.canvas;
        if canvas.peek_open() || canvas.focused_pile().is_some() || !self.table_bucket_ready() {
            return;
        }
        let (_, anchor) = canvas.focused_menu_hit();
        self.pick_buckets_for_paths(canvas.selection(), Some((canvas.upcast_ref(), anchor)));
    }

    pub(super) fn table_save_pile_bucket(&self) {
        let Some(table) = self.table_for_action() else {
            return;
        };
        if table.page.canvas.peek_open() || !self.table_bucket_ready() {
            return;
        }
        let pile = table
            .page
            .canvas
            .snapshot(|board, _| {
                let pid = board.pile_focus?;
                let pile = board.pile(pid)?;
                let paths: Vec<PathBuf> = pile
                    .members
                    .iter()
                    .filter(|&&id| board.is_live(id))
                    .map(|&id| board.card(id).path.clone())
                    .collect();
                Some((pile.bucket_name(), paths))
            })
            .flatten();
        let Some((name, paths)) = pile.filter(|(_, paths)| !paths.is_empty()) else {
            table
                .page
                .canvas
                .show_status("Focus a pile to save it as a bucket".into());
            return;
        };
        let weak = self.downgrade();
        let count = paths.len();
        table.page.save_pile_sheet(&name, count, move |name| {
            if let Some(win) = weak.upgrade() {
                win.create_collection_with_paths(name, Vec::new(), paths.clone());
            }
        });
    }

    /// Files that appeared in the open board's source (item 48's live
    /// reconciliation feeds this): they wait in the Arrived tray until the
    /// user places them. Files already on the board are skipped.
    pub(crate) fn table_files_arrived(&self, paths: Vec<PathBuf>) {
        let Some(table) = self.table() else { return };
        if !table.page.canvas.is_loaded() {
            return;
        }
        let root = table.persist.borrow().as_ref().map(|p| p.root.clone());
        let shown: HashSet<PathBuf> = table
            .page
            .canvas
            .snapshot(|board, _| {
                board
                    .live_cards()
                    .map(|id| board.card(id).path.clone())
                    .collect()
            })
            .unwrap_or_default();
        let items: Vec<(PathBuf, CardMeta)> = paths
            .into_iter()
            .filter(|path| !shown.contains(path) && !table.page.is_arrived(path))
            .map(|path| {
                let subfolder = root
                    .as_ref()
                    .and_then(|root| path.parent()?.strip_prefix(root).ok())
                    .filter(|p| !p.as_os_str().is_empty())
                    .map(|p| p.to_string_lossy().into_owned());
                (
                    path,
                    CardMeta {
                        subfolder,
                        ..CardMeta::default()
                    },
                )
            })
            .collect();
        self.table_take_in(&table, items);
    }

    /// Files new to the open board. An edit Sharpr made (an `edit_lineage`
    /// row) goes beside the image it came from, and an original Sharpr
    /// moved in (`originals/` or an origin record) is placed at once: what
    /// Sharpr itself put on the bench never hides in the Arrived tray.
    /// Everything else waits there for the user.
    pub(super) fn table_take_in(&self, table: &TableController, items: Vec<(PathBuf, CardMeta)>) {
        if items.is_empty() {
            return;
        }
        let Some(index) = self.table_index() else {
            table.page.push_arrived(items);
            return;
        };
        let generation = table.load_generation.get();
        let (root, workbench_id) = table
            .persist
            .borrow()
            .as_ref()
            .map(|p| (Some(p.root.clone()), Some(p.workbench_id)))
            .unwrap_or_default();
        let paths: Vec<PathBuf> = items.iter().map(|(path, _)| path.clone()).collect();
        let weak = self.downgrade();
        worker(
            move || -> Vec<(Vec<PathBuf>, bool)> {
                let origins: HashSet<PathBuf> = workbench_id
                    .and_then(|id| index.workbench_origins(id).ok())
                    .into_iter()
                    .flatten()
                    .map(|origin| origin.relative_path)
                    .collect();
                paths
                    .iter()
                    .map(|path| {
                        let parents = index
                            .edit_lineage_for_output(path)
                            .ok()
                            .flatten()
                            .map(|lineage| {
                                let mut parents = vec![lineage.parent_path];
                                if lineage.root_original_path != parents[0] {
                                    parents.push(lineage.root_original_path);
                                }
                                parents
                            })
                            .unwrap_or_default();
                        let original = root
                            .as_ref()
                            .and_then(|root| path.strip_prefix(root).ok())
                            .is_some_and(|relative| {
                                origins.contains(relative) || grouping::in_originals(relative)
                            });
                        (parents, original)
                    })
                    .collect()
            },
            move |known| {
                let Some(win) = weak.upgrade() else { return };
                let Some(table) = win.table() else { return };
                if table.load_generation.get() != generation || !table.page.canvas.is_loaded() {
                    return;
                }
                let mut beside = Vec::new();
                let mut place = Vec::new();
                let mut arrived = Vec::new();
                for ((path, meta), (parents, original)) in items.into_iter().zip(known) {
                    if !parents.is_empty() {
                        beside.push((path, meta, parents));
                    } else if original {
                        place.push((path, meta));
                    } else {
                        arrived.push((path, meta));
                    }
                }
                // An edit whose sources are not on the board is still Sharpr's.
                place.extend(table.page.canvas.place_beside(beside));
                if !place.is_empty() {
                    table.page.canvas.place_arrived(place, false);
                }
                if !arrived.is_empty() {
                    table.page.push_arrived(arrived);
                }
            },
        );
    }

    pub(super) fn table_fold(&self) {
        if let Some(table) = self.table_for_action() {
            table.page.canvas.toggle_fold();
        }
    }
}
