//! Noticing changes under the library roots while Sharpr runs: a folder or an
//! image made outside Sharpr, or a destination folder made in the Move to
//! Folder chooser. File-system events from the roots and the folders the
//! sidebar lists, plus a look when the window gets the focus back, ask for
//! one debounced pass: the sidebar lists the folders again and the
//! fingerprint and visual-search passes are requested. Roots on a network are
//! left to the focus look, since polling them would cost more than it gives.
//!
//! A second, quicker pass reconciles the images being shown with the disk
//! (`workbench::reconcile`): edits made in place, images that arrived in the
//! open folder or Workbench (including its subfolders) and images that are
//! gone. Every read happens on a worker. Nothing here touches a file.
use std::collections::{HashMap, HashSet};
use std::time::Duration;

use super::*;
use crate::workbench::reconcile::{self, Changes, Look, Tracker, Watched};

/// Quiet time after the last event before the pass runs, so a copy of many
/// files or a download that keeps growing is one pass.
const QUIET: Duration = Duration::from_millis(1500);
/// A steady stream of events still gets a pass this often.
const LONGEST_WAIT: Duration = Duration::from_secs(10);
/// While every event is inside Work, where generators write hundreds of
/// images, the open Workbench is kept current by the view pass and the
/// whole-library pass can wait.
const LONGEST_WAIT_IN_WORK: Duration = Duration::from_secs(30);
/// Quiet time before the shown images are looked at again, and how often a
/// steady stream of events still gets a look.
const VIEW_QUIET: Duration = Duration::from_millis(400);
const VIEW_LONGEST_WAIT: Duration = Duration::from_secs(1);
/// New rows are looked at soon, to remember the version each one has.
pub(super) const VIEW_AFTER_ROWS: Duration = Duration::from_millis(250);
/// A file job knows exactly what it changed, so it need not wait long.
const AFTER_FILE_JOB: Duration = Duration::from_millis(300);
/// Getting the focus back looks again, but not more often than this.
const FOCUS_LOOK_EVERY: Duration = Duration::from_secs(3);

#[derive(Default)]
pub(super) struct RootWatch {
    pub(super) monitors: HashMap<PathBuf, gio::FileMonitor>,
    /// Counts changes to the wanted folders, so a monitor queue made for an
    /// older list stops instead of watching a folder since disabled or removed.
    monitor_gen: u64,
    /// Whether each root is on a local drive, asked of GIO once per root.
    local_roots: HashMap<PathBuf, bool>,
    timer: Option<glib::SourceId>,
    /// When the pass now waiting was first asked for.
    first_asked: Option<Instant>,
    last_pass: Option<Instant>,
    /// The window lost the focus since it last had it.
    away: bool,
    /// Every event since the last pass was inside Work.
    only_work: bool,
    view: ViewWatch,
    /// Names that may be new folders, waiting for a worker to say.
    maybe_folders: Vec<PathBuf>,
}

#[derive(Default)]
struct ViewWatch {
    tracker: Tracker,
    timer: Option<glib::SourceId>,
    first_asked: Option<Instant>,
    /// The next look lists the folders too, not only the shown rows.
    list: bool,
    running: bool,
    /// Monitors on the open Workbench and its subfolders.
    monitors: HashMap<PathBuf, gio::FileMonitor>,
}

/// What a file-system event can mean, judged by names alone: nothing here
/// reads the disk, as it runs on the GTK thread for every event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Meaning {
    Nothing,
    /// An image is being written; look again once it is quiet.
    Writing,
    /// An image appeared, finished being written, or went.
    Images,
    /// A name that is a new folder only a worker can tell.
    MaybeNewFolder,
    /// A name that went, which was a folder if Sharpr knows it as one.
    MaybeGoneFolder,
}

/// Judges an event on `path` (and `other`, where a file was renamed or moved
/// into view). Hidden names are ignored, as the folder scan skips them.
fn meaning(event: gio::FileMonitorEvent, path: &Path, other: Option<&Path>) -> Meaning {
    use gio::FileMonitorEvent as Event;
    let visible = |path: &Path| {
        path.file_name()
            .is_some_and(|name| !crate::model::walk::is_hidden(name))
    };
    let image = |path: &Path| visible(path) && LibraryManager::is_image(path);
    if event == Event::Changed {
        return if image(path) {
            Meaning::Writing
        } else {
            Meaning::Nothing
        };
    }
    let appears = matches!(event, Event::Created | Event::MovedIn | Event::Renamed);
    let goes = matches!(event, Event::Deleted | Event::MovedOut | Event::Renamed);
    if !appears && !goes && event != Event::ChangesDoneHint {
        return Meaning::Nothing;
    }
    if image(path) || other.is_some_and(image) {
        return Meaning::Images;
    }
    // A rename's new name is what appeared.
    let candidate = other.unwrap_or(path);
    let folder_like = visible(candidate) && !reconcile::is_unfinished_name(candidate);
    if appears && folder_like {
        Meaning::MaybeNewFolder
    } else if goes && visible(path) {
        Meaning::MaybeGoneFolder
    } else {
        Meaning::Nothing
    }
}

impl SharprWindow {
    pub(super) fn setup_root_watch(&self) {
        if let Some(sidebar) = self.imp().sidebar.borrow().as_ref() {
            let weak = self.downgrade();
            sidebar.connect_folders_scanned(move || {
                if let Some(window) = weak.upgrade() {
                    window.sync_root_monitors();
                    window.refresh_workbenches();
                }
            });
        }
        let store = self.app_state().borrow().library.store.clone();
        let weak = self.downgrade();
        store.connect_items_changed(move |_, _, _, added| {
            if added > 0 {
                if let Some(window) = weak.upgrade() {
                    if window.imp().root_watch.borrow().view.timer.is_none() {
                        window.schedule_view_look(VIEW_AFTER_ROWS, false);
                    }
                }
            }
        });
        self.connect_is_active_notify(|window| {
            let mut watch = window.imp().root_watch.borrow_mut();
            if !window.is_active() {
                watch.away = true;
                return;
            }
            let recent = watch
                .last_pass
                .is_some_and(|at| at.elapsed() < FOCUS_LOOK_EVERY);
            if !std::mem::take(&mut watch.away) || recent {
                return;
            }
            drop(watch);
            window.schedule_roots_changed(Duration::from_millis(200));
        });
    }

    /// Asks for the pass after `delay` of quiet, restarting the wait if one
    /// was already asked for, up to `LONGEST_WAIT` since the first ask.
    pub(super) fn schedule_roots_changed(&self, delay: Duration) {
        let mut watch = self.imp().root_watch.borrow_mut();
        let first = *watch.first_asked.get_or_insert_with(Instant::now);
        if let Some(timer) = watch.timer.take() {
            timer.remove();
        }
        let longest = if watch.only_work {
            LONGEST_WAIT_IN_WORK
        } else {
            LONGEST_WAIT
        };
        let delay = if first.elapsed() >= longest {
            Duration::ZERO
        } else {
            delay
        };
        let weak = self.downgrade();
        watch.timer = Some(glib::timeout_add_local_once(delay, move || {
            let Some(window) = weak.upgrade() else { return };
            {
                let mut watch = window.imp().root_watch.borrow_mut();
                watch.timer = None;
                watch.first_asked = None;
                watch.only_work = false;
                watch.last_pass = Some(Instant::now());
            }
            window.roots_changed();
        }));
    }

    /// The pass itself. The sidebar walks on a worker; the index passes are
    /// the ones the services already coalesce and space out.
    pub(super) fn roots_changed(&self) {
        if self.edit_session().is_some() {
            // Mostly Sharpr's own saves. The strip still follows; listing
            // every folder again waits until Edit closes.
            self.imp().scope_pass_waits.set(true);
            self.schedule_view_look(Duration::ZERO, true);
            return;
        }
        if let Some(sidebar) = self.imp().sidebar.borrow().clone() {
            sidebar.rescan_folders(self.app_state());
        }
        self.library_files_changed();
        self.refresh_table_files();
        self.schedule_view_look(Duration::ZERO, true);
    }

    /// Asks for a look at the shown images after `delay` of quiet. `list`
    /// also looks for arrivals in the open folder or Workbench.
    pub(super) fn schedule_view_look(&self, delay: Duration, list: bool) {
        let mut watch = self.imp().root_watch.borrow_mut();
        let view = &mut watch.view;
        view.list |= list;
        let first = *view.first_asked.get_or_insert_with(Instant::now);
        if let Some(timer) = view.timer.take() {
            timer.remove();
        }
        let delay = delay.min(VIEW_LONGEST_WAIT.saturating_sub(first.elapsed()));
        let weak = self.downgrade();
        view.timer = Some(glib::timeout_add_local_once(delay, move || {
            let Some(window) = weak.upgrade() else { return };
            {
                let mut watch = window.imp().root_watch.borrow_mut();
                watch.view.timer = None;
                watch.view.first_asked = None;
            }
            window.look_at_view();
        }));
    }

    /// The view being shown, or `None` when it must not be touched now.
    fn watched_view(&self) -> Option<(ViewScope, Watched)> {
        let (scope, folder, loading) = {
            let st = self.imp().state.borrow();
            let scope = self
                .table_browse_scope()
                .unwrap_or_else(|| st.scope.clone());
            (
                scope,
                st.library.current_folder.clone(),
                st.library.is_loading_folder(),
            )
        };
        // Compare holds its two images; a folder being loaded lists itself.
        if scope == ViewScope::Compare || loading {
            return None;
        }
        // Search results only lose or refresh rows.
        let searching = self.imp().browse_snapshot.borrow().is_some();
        let watched = match &scope {
            ViewScope::Folder(path) if !searching && folder.as_ref() == Some(path) => {
                Watched::Folder(path.clone())
            }
            ViewScope::Workbench(_) if !searching => match self.opened_workbench(&scope) {
                Some(workbench) => Watched::Workbench(self.workbench_scope(), workbench),
                None => Watched::Rows,
            },
            _ => Watched::Rows,
        };
        Some((scope, watched))
    }

    fn shown_paths(&self) -> Vec<PathBuf> {
        let st = self.imp().state.borrow();
        (0..st.library.image_count())
            .filter_map(|index| st.library.entry_at(index))
            .map(|entry| entry.path())
            .collect()
    }

    fn look_at_view(&self) {
        self.refresh_outside_notice();
        // A job knows what it changed; look once it is done.
        let busy = !self.imp().file_jobs_pending.borrow().is_empty();
        if busy || self.imp().root_watch.borrow().view.running {
            self.schedule_view_look(VIEW_QUIET, false);
            return;
        }
        let loading = self.imp().state.borrow().library.is_loading_folder();
        if loading {
            self.schedule_view_look(VIEW_AFTER_ROWS, false);
            return;
        }
        let Some((scope, watched)) = self.watched_view() else {
            return;
        };
        // A Workbench not watched yet is listed to find its folders.
        let unwatched = match &watched {
            Watched::Workbench(_, workbench) => !self
                .imp()
                .root_watch
                .borrow()
                .view
                .monitors
                .contains_key(&workbench.folder.path),
            _ => {
                self.drop_view_monitors();
                false
            }
        };
        let list = {
            let mut watch = self.imp().root_watch.borrow_mut();
            watch.view.running = true;
            std::mem::take(&mut watch.view.list) || unwatched
        };
        let shown = self.shown_paths();
        let (tx, rx) = async_channel::bounded(1);
        let looking = shown.clone();
        let target = watched.clone();
        let spawned = std::thread::Builder::new()
            .name("view-reconcile".into())
            .spawn(move || {
                let _ = tx.send_blocking(reconcile::look(&looking, &target, list));
            });
        if spawned.is_err() {
            self.imp().root_watch.borrow_mut().view.running = false;
            return;
        }
        let weak = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let look = rx.recv().await;
            let Some(window) = weak.upgrade() else { return };
            window.imp().root_watch.borrow_mut().view.running = false;
            let Ok(look) = look else { return };
            if window.watched_view().map(|(now, _)| now) != Some(scope.clone()) {
                window.schedule_view_look(VIEW_QUIET, list);
                return;
            }
            window.apply_look(&scope, &watched, &shown, look, list);
        });
    }

    fn apply_look(
        &self,
        scope: &ViewScope,
        watched: &Watched,
        shown: &[PathBuf],
        mut look: Look,
        listed: bool,
    ) {
        // Images the bench's chip or a cover hides have not just arrived.
        let mut stale_covers = false;
        if matches!(watched, Watched::Workbench(..)) {
            if look.listed_ok {
                stale_covers = self.settle_bench_listing(&mut look.listed);
            }
            let hidden = self.bench_chip_hidden_paths();
            if !hidden.is_empty() {
                look.listed.retain(|path| !hidden.contains(path));
            }
        }
        let changes =
            self.imp()
                .root_watch
                .borrow_mut()
                .view
                .tracker
                .observe(shown, &look, Instant::now());
        let Changes {
            changed,
            arrived,
            removed,
            again,
        } = changes;
        // A folder first seen may have received images before its monitor:
        // look once more.
        let mut again_listing = again && listed;
        if let Watched::Workbench(_, workbench) = watched {
            if listed && look.listed_ok {
                let mut folders = look.folders.clone();
                folders.push(workbench.folder.path.clone());
                again_listing |= self.watch_view_folders(folders);
            }
        }
        let still_shown = |paths: Vec<PathBuf>| -> Vec<PathBuf> {
            let st = self.imp().state.borrow();
            paths
                .into_iter()
                .filter(|path| st.library.index_of_path(path).is_some())
                .collect()
        };
        let removed = still_shown(removed);
        if !removed.is_empty() && !matches!(scope, ViewScope::Collection(_)) {
            self.table_file_presence(&removed, false);
            self.drop_paths_from_view(&removed);
        }
        let changed = still_shown(changed);
        if !changed.is_empty() {
            self.refresh_edited_images(changed);
        }
        // An overview that failed to open would fail and be listed again.
        let overview = self.edit_bench_overview_open();
        let opened = self.imp().workbenches.open_error.borrow().is_none();
        if overview && opened && (stale_covers || !arrived.is_empty()) {
            self.refresh_open_workbench();
        }
        if !arrived.is_empty() {
            self.table_file_presence(&arrived, true);
            match watched {
                Watched::Folder(_) => self.show_new_files(arrived.clone(), |_| {}),
                Watched::Workbench(..) if overview => {}
                Watched::Workbench(_, workbench) => {
                    self.note_bench_arrivals(&arrived);
                    let shown: Vec<PathBuf> = arrived
                        .iter()
                        .filter(|path| self.bench_chip_shows(path))
                        .cloned()
                        .collect();
                    self.add_arrived_to_workbench(workbench.id, shown);
                }
                Watched::Rows => {}
            }
        }
        if matches!(watched, Watched::Workbench(..)) && !(arrived.is_empty() && removed.is_empty())
        {
            self.refresh_workbenches();
        }
        if again || again_listing {
            self.schedule_view_look(reconcile::SETTLE + Duration::from_millis(20), again_listing);
        }
    }

    /// Monitors the open Workbench's folders. `true` if one is newly watched.
    fn watch_view_folders(&self, folders: Vec<PathBuf>) -> bool {
        let wanted: HashSet<PathBuf> = folders.into_iter().collect();
        let missing: Vec<PathBuf> = {
            let mut watch = self.imp().root_watch.borrow_mut();
            watch.view.monitors.retain(|folder, monitor| {
                let keep = wanted.contains(folder);
                if !keep {
                    monitor.cancel();
                }
                keep
            });
            wanted
                .into_iter()
                .filter(|folder| !watch.view.monitors.contains_key(folder))
                .collect()
        };
        let mut added = false;
        for folder in missing {
            if let Some(monitor) = self.monitor_folder(&folder) {
                self.imp()
                    .root_watch
                    .borrow_mut()
                    .view
                    .monitors
                    .insert(folder, monitor);
                added = true;
            }
        }
        added
    }

    fn drop_view_monitors(&self) {
        for (_, monitor) in self.imp().root_watch.borrow_mut().view.monitors.drain() {
            monitor.cancel();
        }
    }

    /// Reads edited images again on a worker, then replaces what was decoded
    /// from their old bytes: filmstrip, viewer and table. A Work image keeps
    /// its buckets, which a re-link would otherwise give to a copy of the old
    /// bytes. The passes run again afterwards.
    pub(super) fn refresh_edited_images(&self, paths: Vec<PathBuf>) {
        if let Some(service) = self.imp().fingerprints.borrow().as_ref() {
            service.invalidate();
        }
        let (index, work) = {
            let st = self.imp().state.borrow();
            (st.library_index.clone(), st.settings.workbench_root())
        };
        let (tx, rx) = async_channel::bounded(1);
        let spawned = std::thread::Builder::new()
            .name("edited-images".into())
            .spawn(move || {
                let mut cache = rustc_hash::FxHashMap::default();
                let read: Vec<_> = paths
                    .into_iter()
                    .map(|path| {
                        let data = LibraryManager::cached_image_data_static(&path, &mut cache);
                        let meta = std::fs::metadata(&path).ok();
                        let modified = meta.as_ref().map(std::os::unix::fs::MetadataExt::mtime);
                        if let (Some(index), Some(meta), true) =
                            (&index, &meta, path.starts_with(&work))
                        {
                            let (size, mtime_ns) = crate::fingerprint::file_stamp(meta);
                            let recorded = crate::fingerprint::hash_file(&path)
                                .map_err(|error| error.to_string())
                                .and_then(|hash| {
                                    index
                                        .record_edit(&path, size, mtime_ns, &hash)
                                        .map_err(|error| error.to_string())
                                });
                            if let Err(error) = recorded {
                                crate::bench_warn!(
                                    "reconcile.record_edit.fail",
                                    serde_json::json!({"error": error}),
                                );
                            }
                        }
                        (path, data, modified)
                    })
                    .collect();
                let _ = tx.send_blocking(read);
            });
        if spawned.is_err() {
            return;
        }
        let weak = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let Ok(read) = rx.recv().await else { return };
            let Some(window) = weak.upgrade() else { return };
            let comparing = window.imp().state.borrow().scope == ViewScope::Compare;
            for (path, data, modified) in &read {
                window
                    .imp()
                    .state
                    .borrow_mut()
                    .library
                    .refresh_edited(path, data, *modified);
                // The rows kept for when a search closes are other objects.
                if let Some(snapshot) = window.imp().browse_snapshot.borrow().as_ref() {
                    for entry in snapshot.entries.iter().filter(|e| e.path() == *path) {
                        crate::model::library::reset_edited_entry(entry, data, *modified);
                    }
                }
                let filmstrip = window.imp().filmstrip.borrow().clone();
                if let Some(filmstrip) = filmstrip {
                    filmstrip.mark_thumbnail_ready(path);
                }
                let viewer = window.imp().viewer.borrow().clone();
                if let (Some(viewer), false) = (viewer, comparing) {
                    viewer.reload_if_shown(path);
                }
            }
            window.refresh_table_files();
            window.library_files_changed();
        });
    }

    /// Adds images that arrived in the open Workbench to its rows, without
    /// reloading it, and hands them on.
    fn add_arrived_to_workbench(&self, workbench_id: i64, paths: Vec<PathBuf>) {
        let (tx, rx) = async_channel::bounded(1);
        let spawned = std::thread::Builder::new()
            .name("arrived-rows".into())
            .spawn(move || {
                let mut cache = rustc_hash::FxHashMap::default();
                let rows: Vec<_> = paths
                    .into_iter()
                    .map(|path| {
                        let data = LibraryManager::cached_image_data_static(&path, &mut cache);
                        (path, data)
                    })
                    .collect();
                let _ = tx.send_blocking(rows);
            });
        if spawned.is_err() {
            return;
        }
        let weak = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let Ok(rows) = rx.recv().await else { return };
            let Some(window) = weak.upgrade() else { return };
            let open = ViewScope::Workbench(workbench_id);
            if window.watched_view().map(|(scope, _)| scope) != Some(open)
                || window.imp().browse_snapshot.borrow().is_some()
            {
                return;
            }
            let Some(filmstrip) = window.imp().filmstrip.borrow().clone() else {
                return;
            };
            let (added, was_empty) = {
                let state = window.app_state();
                let mut st = state.borrow_mut();
                let was_empty = st.library.image_count() == 0;
                let added = filmstrip.with_quiet_selection(|| st.library.insert_arrived(&rows));
                (added, was_empty)
            };
            if added == 0 {
                return;
            }
            filmstrip.rows_added();
            if was_empty {
                window.app_state().borrow_mut().library.selected_index = Some(0);
                filmstrip.navigate_to(0);
                let viewer = window.imp().viewer.borrow().clone();
                if let Some(viewer) = viewer {
                    viewer.load_image(rows[0].0.clone());
                }
            }
            let paths: Vec<PathBuf> = rows.into_iter().map(|(path, _)| path).collect();
            window.workbench_arrived_paths(workbench_id, &paths);
        });
    }

    /// New images in the open Workbench, already in its rows. Table Mode's
    /// Arrived tray takes them from here.
    pub(super) fn workbench_arrived_paths(&self, workbench_id: i64, paths: &[PathBuf]) {
        if self.table_has_whole_workbench(workbench_id) {
            self.table_files_arrived(paths.to_vec());
        }
        self.refresh_table_files();
    }

    fn monitor_folder(&self, folder: &Path) -> Option<gio::FileMonitor> {
        let monitor = gio::File::for_path(folder)
            .monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE)
            .ok()?;
        let weak = self.downgrade();
        monitor.connect_changed(move |_, file, other, event| {
            let Some(path) = file.path() else { return };
            let other = other.and_then(|other| other.path());
            if let Some(window) = weak.upgrade() {
                window.file_event(event, &path, other.as_deref());
            }
        });
        Some(monitor)
    }

    fn file_event(&self, event: gio::FileMonitorEvent, path: &Path, other: Option<&Path>) {
        match meaning(event, path, other) {
            Meaning::Nothing => {}
            // Still being written: the passes wait for it to finish.
            Meaning::Writing => self.schedule_view_look(VIEW_QUIET, true),
            Meaning::Images => self.files_changed(path),
            Meaning::MaybeNewFolder => self.check_maybe_folder(other.unwrap_or(path).to_path_buf()),
            Meaning::MaybeGoneFolder => {
                let known = {
                    let watch = self.imp().root_watch.borrow();
                    watch.monitors.contains_key(path) || watch.view.monitors.contains_key(path)
                } || self
                    .shown_paths()
                    .iter()
                    .any(|shown| shown.starts_with(path));
                if known {
                    self.files_changed(path);
                }
            }
        }
    }

    fn files_changed(&self, path: &Path) {
        if let Some(service) = self.imp().fingerprints.borrow().as_ref() {
            service.invalidate();
        }
        let in_work = path.starts_with(self.app_state().borrow().settings.workbench_root());
        {
            let mut watch = self.imp().root_watch.borrow_mut();
            watch.only_work = in_work && (watch.first_asked.is_none() || watch.only_work);
        }
        self.schedule_view_look(VIEW_QUIET, true);
        self.schedule_roots_changed(QUIET);
    }

    /// Asks a worker which of the names that appeared are folders, in one
    /// batch however many arrive together.
    fn check_maybe_folder(&self, path: PathBuf) {
        let first = {
            let mut watch = self.imp().root_watch.borrow_mut();
            watch.maybe_folders.push(path);
            watch.maybe_folders.len() == 1
        };
        if !first {
            return;
        }
        let weak = self.downgrade();
        glib::timeout_add_local_once(Duration::from_millis(200), move || {
            let Some(window) = weak.upgrade() else { return };
            let names = std::mem::take(&mut window.imp().root_watch.borrow_mut().maybe_folders);
            let (tx, rx) = async_channel::bounded(1);
            let spawned = std::thread::Builder::new()
                .name("new-folders".into())
                .spawn(move || {
                    let _ = tx.send_blocking(names.into_iter().find(|name| name.is_dir()));
                });
            if spawned.is_err() {
                return;
            }
            let weak = window.downgrade();
            glib::MainContext::default().spawn_local(async move {
                if let (Ok(Some(folder)), Some(window)) = (rx.recv().await, weak.upgrade()) {
                    window.files_changed(&folder);
                }
            });
        });
    }

    /// Watches the roots and the folders the sidebar lists, and stops
    /// watching the ones it no longer lists. Which roots are on a local drive
    /// is asked of GIO on a worker the first time, since a network share can
    /// be slow to answer.
    fn sync_root_monitors(&self) {
        let Some(sidebar) = self.imp().sidebar.borrow().clone() else {
            return;
        };
        let wanted = sidebar.watchable_folders();
        let roots = self.app_state().borrow().settings.library_roots();
        let unknown: Vec<PathBuf> = {
            let watch = self.imp().root_watch.borrow();
            roots
                .iter()
                .filter(|root| !watch.local_roots.contains_key(*root))
                .cloned()
                .collect()
        };
        if unknown.is_empty() {
            self.apply_monitors(&roots, wanted);
            return;
        }
        let (tx, rx) = async_channel::bounded(1);
        let spawned = std::thread::Builder::new()
            .name("root-locality".into())
            .spawn(move || {
                let answers: Vec<(PathBuf, bool)> = unknown
                    .into_iter()
                    .map(|root| {
                        let local = gio::File::for_path(&root)
                            .query_filesystem_info("filesystem::remote", gio::Cancellable::NONE)
                            .map(|info| !info.boolean("filesystem::remote"))
                            .unwrap_or(false);
                        (root, local)
                    })
                    .collect();
                let _ = tx.send_blocking(answers);
            });
        if spawned.is_err() {
            return;
        }
        let weak = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let Ok(answers) = rx.recv().await else { return };
            let Some(window) = weak.upgrade() else { return };
            window
                .imp()
                .root_watch
                .borrow_mut()
                .local_roots
                .extend(answers);
            // The list may have changed while the worker asked.
            let sidebar = window.imp().sidebar.borrow().clone();
            if let Some(sidebar) = sidebar {
                let roots = window.app_state().borrow().settings.library_roots();
                window.apply_monitors(&roots, sidebar.watchable_folders());
            }
        });
    }

    fn apply_monitors(&self, roots: &[PathBuf], wanted: Vec<PathBuf>) {
        let local = |folder: &PathBuf| {
            let watch = self.imp().root_watch.borrow();
            roots
                .iter()
                .find(|root| folder.starts_with(root))
                .is_some_and(|root| watch.local_roots.get(root).copied().unwrap_or(false))
        };
        let wanted: Vec<PathBuf> = wanted.into_iter().filter(local).collect();
        let wanted_set: rustc_hash::FxHashSet<PathBuf> = wanted.iter().cloned().collect();
        let (missing, monitor_gen): (std::collections::VecDeque<PathBuf>, u64) = {
            let mut watch = self.imp().root_watch.borrow_mut();
            watch.monitor_gen += 1;
            watch.monitors.retain(|folder, monitor| {
                let keep = wanted_set.contains(folder);
                if !keep {
                    monitor.cancel();
                }
                keep
            });
            let missing = wanted
                .into_iter()
                .filter(|folder| !watch.monitors.contains_key(folder))
                .collect();
            (missing, watch.monitor_gen)
        };
        if missing.is_empty() {
            return;
        }
        // Install missing directory monitors in small idle slices so startup
        // never stalls the GTK main loop creating hundreds of inotify watches.
        const MONITORS_PER_SLICE: usize = 16;
        let queue = std::rc::Rc::new(std::cell::RefCell::new(missing));
        let weak = self.downgrade();
        glib::idle_add_local(move || {
            let Some(window) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if window.imp().root_watch.borrow().monitor_gen != monitor_gen {
                return glib::ControlFlow::Break;
            }
            let mut q = queue.borrow_mut();
            for _ in 0..MONITORS_PER_SLICE {
                let Some(folder) = q.pop_front() else {
                    return glib::ControlFlow::Break;
                };
                if window
                    .imp()
                    .root_watch
                    .borrow()
                    .monitors
                    .contains_key(&folder)
                {
                    continue;
                }
                if let Some(monitor) = window.monitor_folder(&folder) {
                    window
                        .imp()
                        .root_watch
                        .borrow_mut()
                        .monitors
                        .insert(folder, monitor);
                }
            }
            if q.is_empty() {
                glib::ControlFlow::Break
            } else {
                glib::ControlFlow::Continue
            }
        });
    }

    /// After a Move or Copy to Folder: the destination may be a folder the
    /// sidebar has not listed, which no monitor was watching.
    pub(super) fn destination_changed(&self) {
        if let Some(service) = self.imp().fingerprints.borrow().as_ref() {
            service.invalidate();
        }
        self.imp().root_watch.borrow_mut().only_work = false;
        self.schedule_roots_changed(AFTER_FILE_JOB);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gio::FileMonitorEvent as Event;

    fn one(event: Event, path: &str) -> Meaning {
        meaning(event, Path::new(path), None)
    }

    #[test]
    fn images_count_and_possible_folders_are_left_to_a_worker() {
        assert_eq!(one(Event::Created, "/r/new.png"), Meaning::Images);
        assert_eq!(one(Event::MovedIn, "/r/new.JPG"), Meaning::Images);
        assert_eq!(one(Event::Deleted, "/r/old.webp"), Meaning::Images);
        assert_eq!(
            one(Event::ChangesDoneHint, "/r/download.jpg"),
            Meaning::Images
        );
        assert_eq!(one(Event::Changed, "/r/edit.png"), Meaning::Writing);
        assert_eq!(
            one(Event::Created, "/r/Trip 2024.05"),
            Meaning::MaybeNewFolder
        );
        // A folder with a dot in its name that went is not mistaken for a file.
        assert_eq!(
            one(Event::Deleted, "/r/seedvr.v2"),
            Meaning::MaybeGoneFolder
        );
        assert_eq!(one(Event::Created, "/r/.hidden.png"), Meaning::Nothing);
        assert_eq!(one(Event::Created, "/r/.cache"), Meaning::Nothing);
        assert_eq!(one(Event::AttributeChanged, "/r/new.png"), Meaning::Nothing);
        for partial in ["/r/a.png.crdownload", "/r/a.png.part", "/r/a.tmp"] {
            assert_eq!(one(Event::Created, partial), Meaning::Nothing, "{partial}");
            assert_eq!(one(Event::Changed, partial), Meaning::Nothing, "{partial}");
        }
    }

    #[test]
    fn a_rename_counts_when_either_name_does() {
        let renamed =
            |from: &str, to: &str| meaning(Event::Renamed, Path::new(from), Some(Path::new(to)));
        assert_eq!(renamed("/r/a.tmp", "/r/a.png"), Meaning::Images);
        assert_eq!(renamed("/r/a.png", "/r/a.bak"), Meaning::Images);
        assert_eq!(renamed("/r/old", "/r/new"), Meaning::MaybeNewFolder);
        assert_eq!(renamed("/r/a.tmp", "/r/b.tmp"), Meaning::MaybeGoneFolder);
    }
}
