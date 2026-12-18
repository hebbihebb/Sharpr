//! GTK side of the file-operations worker (`crate::file_jobs`): queues each
//! file action, shows its progress, and applies its result to the view.
//! Files in a queued or running job are pending, so repeating an action on
//! them does nothing; actions on other files wait their turn.
use super::*;
use crate::file_jobs::{Event, Job, Report};
use crate::library_index::IndexedImage;
use crate::ui::copies_dialog::images_text;

fn files_text(count: usize) -> String {
    format!("{count} {}", if count == 1 { "file" } else { "files" })
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

/// "Moved 3 files", or "Moved 12 of 40 files, stopped", plus the first
/// failure.
fn summary(verb: &str, report: &Report, total: usize) -> String {
    let done = report.done.len();
    let mut message = if report.cancelled {
        format!("{verb} {done} of {}, stopped", files_text(total))
    } else {
        format!("{verb} {}", files_text(done))
    };
    if let Some((path, error)) = report.failed.first() {
        message.push_str(&format!(
            "; {} failed ({}: {error})",
            report.failed.len(),
            file_name(path)
        ));
    }
    message
}

/// Where a job's new files can be shown.
enum NewFileTarget {
    /// The open folder's own rows, as loaded by the load with this token.
    Rows { token: u64 },
    /// The unfiltered folder view kept aside while a search or chips narrow
    /// what is shown; the new files appear when they are cleared.
    Kept { session: u64 },
}

/// The files a finished job made: where each finished source went.
fn new_paths(report: &Report) -> Vec<PathBuf> {
    report
        .done
        .iter()
        .filter_map(|(_, dest)| dest.clone())
        .collect()
}

impl SharprWindow {
    /// Leaves out files already in a queued or running job.
    pub(super) fn without_pending(&self, paths: Vec<PathBuf>) -> Vec<PathBuf> {
        let pending = self.imp().file_jobs_pending.borrow();
        paths.into_iter().filter(|p| !pending.contains(p)).collect()
    }

    /// Queues `job` behind earlier file jobs. It shows in the activity
    /// indicator; a job with more than one file also gets a progress receipt
    /// that counts and can cancel, gone when the job ends however it ends. `on_done` runs on the GTK thread with the result.
    pub(super) fn queue_file_job(
        &self,
        job: Job,
        title: String,
        on_done: impl FnOnce(&SharprWindow, Report) + 'static,
    ) {
        let paths = job.paths();
        let total = paths.len();
        self.imp()
            .file_jobs_pending
            .borrow_mut()
            .extend(paths.iter().cloned());
        let ctx = {
            let st = self.imp().state.borrow();
            let mut ctx = crate::file_jobs::Context::new(st.library_index.clone(), st.tags.clone());
            ctx.disabled = self.write_exclusions();
            ctx
        };
        let (cancel, events) = self
            .imp()
            .file_jobs
            .borrow_mut()
            .get_or_insert_with(crate::file_jobs::Worker::new)
            .submit(job, ctx);
        let operation = self.imp().state.borrow().ops.add(title.clone());
        let progress = (total > 1)
            .then(|| self.receipt_line())
            .flatten()
            .map(|line| {
                line.progress(
                    &title,
                    move || cancel.store(true, std::sync::atomic::Ordering::Relaxed),
                    || None,
                )
            });
        let weak = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let report = loop {
                match events.recv().await {
                    Ok(Event::Progress { done, total }) => {
                        operation.progress(Some(done as f32 / total.max(1) as f32));
                        if let Some(progress) = &progress {
                            progress
                                .receipt()
                                .set_title(&format!("{title} ({done} of {total})"));
                        }
                    }
                    Ok(Event::Finished(report)) => break Some(report),
                    Err(_) => break None,
                }
            };
            drop(progress);
            let Some(win) = weak.upgrade() else { return };
            {
                let mut pending = win.imp().file_jobs_pending.borrow_mut();
                for path in &paths {
                    pending.remove(path);
                }
            }
            match report {
                Some(report) => {
                    operation.complete();
                    on_done(&win, report);
                }
                None => operation.fail("File worker stopped"),
            }
        });
    }

    /// What Sharpr keeps of an edited picture goes on belonging to it after
    /// a move or a rename.
    fn versions_follow(&self, report: &Report) {
        let moves: Vec<(PathBuf, PathBuf)> = report
            .done
            .iter()
            .filter_map(|(old, new)| Some((old.clone(), new.clone()?)))
            .collect();
        let vault = self.imp().state.borrow().originals.clone();
        let Some(vault) = vault.filter(|_| !moves.is_empty()) else {
            return;
        };
        let (tx, rx) = async_channel::bounded(1);
        std::thread::spawn(move || {
            let _ = tx.send_blocking(vault.moved(&moves));
        });
        let weak = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            if rx.recv().await == Ok(true) {
                if let Some(win) = weak.upgrade() {
                    win.versions_changed();
                }
            }
        });
    }

    /// Lets the running job finish its current file, skips the rest, and
    /// waits for the worker. Called when the window closes.
    pub(super) fn stop_file_jobs(&self) {
        if let Some(mut worker) = self.imp().file_jobs.take() {
            worker.shutdown();
        }
    }

    /// Drops `removed` from the view. The selection moves on only if the
    /// image in view was one of them.
    pub(crate) fn drop_paths_from_view(&self, removed: &[PathBuf]) {
        if removed.is_empty() {
            return;
        }
        let (Some(filmstrip), Some(viewer)) = (
            self.imp().filmstrip.borrow().clone(),
            self.imp().viewer.borrow().clone(),
        ) else {
            return;
        };
        let state = self.imp().state.clone();
        // Release focus from any filmstrip row about to be removed so GTK
        // never walks focus into the sidebar folder list when the row unmaps.
        let had_focus = self.release_focus_in(filmstrip.upcast_ref());
        let (selected, mut fallback_index) = {
            let st = state.borrow();
            let idx = st.selection.preview_index(&st.library);
            let path = idx.and_then(|i| st.library.entry_at(i)).map(|e| e.path());
            (path, idx.unwrap_or(0))
        };
        {
            let mut st = state.borrow_mut();
            for path in removed {
                if let Some(removed_idx) = st.library.index_of_path(path) {
                    if removed_idx < fallback_index {
                        fallback_index -= 1;
                    }
                }
                // `MultiSelection` automatically removes the deleted row's bit
                // and shifts subsequent positions down when `store.remove` runs.
                st.library.remove_path(path);
            }
            if st.library.image_count() == 0 {
                st.selection.reset_for_scope_change();
            }
        }
        if selected.is_some_and(|path| !removed.contains(&path)) {
            filmstrip.refresh_multi_selection_visuals();
            if had_focus && gtk4::prelude::GtkWindowExt::focus(self).is_none() {
                filmstrip.take_focus();
            }
            return;
        }
        let new_count = state.borrow().library.image_count();
        if new_count == 0 {
            viewer.clear();
            filmstrip.refresh_multi_selection_visuals();
        } else {
            let new_index = fallback_index.min(new_count - 1);
            filmstrip.navigate_to(new_index);
            let next_path = state
                .borrow()
                .library
                .entry_at(new_index)
                .map(|e: ImageEntry| e.path());
            if let Some(next_path) = next_path {
                filmstrip.set_action_selection_to_path(&next_path);
            }
            if had_focus && gtk4::prelude::GtkWindowExt::focus(self).is_none() {
                filmstrip.take_focus();
            }
        }
    }

    /// Shows `created`, the files a job just made, in the open folder when
    /// they sit in it. Each goes where a reload would list it; the selection,
    /// the scroll position and the thumbnail scheduler are left as they are,
    /// and the folder is not reloaded. The files are read on a worker, then
    /// added if that folder's load still owns the view. `after` runs on the
    /// GTK thread once they are in, or at once when none can be shown.
    pub(super) fn show_new_files(
        &self,
        created: Vec<PathBuf>,
        after: impl FnOnce(&SharprWindow) + 'static,
    ) {
        let target = {
            let st = self.imp().state.borrow();
            let scope = self
                .table_browse_scope()
                .unwrap_or_else(|| st.scope.clone());
            let ViewScope::Folder(folder) = &scope else {
                drop(st);
                after(self);
                return;
            };
            let kept = self.imp().browse_snapshot.borrow();
            if st.library.current_folder.as_deref() == Some(folder.as_path()) {
                // A load that is still filling the store lists whatever is on
                // disk, these files included.
                (!st.library.is_loading_folder()).then(|| {
                    (
                        folder.clone(),
                        NewFileTarget::Rows {
                            token: st.library.load_token(),
                        },
                    )
                })
            } else if kept
                .as_ref()
                .is_some_and(|snapshot| snapshot.folder.as_deref() == Some(folder.as_path()))
            {
                Some((
                    folder.clone(),
                    NewFileTarget::Kept {
                        session: self.imp().browse_session.get(),
                    },
                ))
            } else {
                None
            }
        };
        let Some((folder, target)) = target else {
            after(self);
            return;
        };
        let created: Vec<PathBuf> = created
            .into_iter()
            .filter(|path| path.parent() == Some(folder.as_path()))
            .collect();
        if created.is_empty() {
            after(self);
            return;
        }
        let (tx, rx) = async_channel::bounded(1);
        let reading = folder.clone();
        let detail_index = {
            let st = self.imp().state.borrow();
            (st.sort_order.field() == crate::model::library::SortField::RealDetail)
                .then(|| st.library_index.clone())
                .flatten()
        };
        let spawned = std::thread::Builder::new()
            .name("new-file-rows".into())
            .spawn(move || {
                let details = detail_index
                    .as_ref()
                    .and_then(|index| index.detail_short_sides().ok())
                    .unwrap_or_default();
                let rows: Vec<IndexedImage> = created
                    .into_iter()
                    .filter_map(|path| {
                        let mut row = LibraryManager::read_new_file_row(&reading, path)?;
                        row.detail_short_side =
                            details.get(row.path.to_string_lossy().as_ref()).copied();
                        Some(row)
                    })
                    .collect();
                let _ = tx.send_blocking(rows);
            });
        if spawned.is_err() {
            after(self);
            return;
        }
        let weak = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let rows = rx.recv().await.unwrap_or_default();
            let Some(win) = weak.upgrade() else { return };
            win.add_new_rows(&folder, target, &rows);
            after(&win);
        });
    }

    fn add_new_rows(&self, folder: &Path, target: NewFileTarget, rows: &[IndexedImage]) {
        let (Some(filmstrip), Some(viewer)) = (
            self.imp().filmstrip.borrow().clone(),
            self.imp().viewer.borrow().clone(),
        ) else {
            return;
        };
        let state = self.imp().state.clone();
        match target {
            NewFileTarget::Rows { token } => {
                let (added, was_empty) = {
                    let mut st = state.borrow_mut();
                    let scope = self
                        .table_browse_scope()
                        .unwrap_or_else(|| st.scope.clone());
                    if scope != ViewScope::Folder(folder.to_path_buf())
                        || !st.library.is_current_load(folder, token)
                    {
                        return;
                    }
                    let order = st.sort_order;
                    let was_empty = st.library.image_count() == 0;
                    let added = filmstrip
                        .with_quiet_selection(|| st.library.insert_new_files(folder, rows, order));
                    (added, was_empty)
                };
                if added == 0 {
                    return;
                }
                filmstrip.rows_added();
                if was_empty {
                    // The first image in an empty folder: show it.
                    let first = {
                        let mut st = state.borrow_mut();
                        st.library.selected_index = Some(0);
                        st.library.entry_at(0).map(|entry| entry.path())
                    };
                    filmstrip.navigate_to(0);
                    if let Some(path) = first {
                        viewer.load_image(path);
                    }
                }
            }
            NewFileTarget::Kept { session } => {
                if self.imp().browse_session.get() != session {
                    return;
                }
                let mut kept = self.imp().browse_snapshot.borrow_mut();
                let Some(snapshot) = kept.as_mut() else {
                    return;
                };
                if snapshot.folder.as_deref() != Some(folder) {
                    return;
                }
                let mut st = state.borrow_mut();
                for row in rows {
                    if snapshot
                        .entries
                        .iter()
                        .any(|entry| entry.path() == row.path)
                    {
                        continue;
                    }
                    if let Some(entry) = st.library.entry_for_new_file(folder, row) {
                        crate::model::library::insert_in_order(
                            &mut snapshot.entries,
                            entry,
                            snapshot.sort_order,
                        );
                    }
                }
            }
        }
    }

    /// Selects `path` in the view and shows it in the viewer, if it is a row.
    pub(super) fn select_path(&self, path: &Path) {
        let Some(filmstrip) = self.imp().filmstrip.borrow().clone() else {
            return;
        };
        let index = self.imp().state.borrow().library.index_of_path(path);
        if let Some(index) = index {
            // Selecting first: scrolling to a row selects it only once the
            // row exists, and callers read the selection straight away.
            filmstrip.select_index(index);
            filmstrip.navigate_to(index);
            filmstrip.set_action_selection_to_path(path);
        }
    }

    /// Moves `paths` to the system trash and drops them from the view, then
    /// offers Undo (D25). Tags are kept, so restoring a file from the trash
    /// restores its buckets. Files that cannot be trashed are reported instead
    /// of being skipped silently.
    pub(crate) fn trash_paths(&self, paths: Vec<PathBuf>) {
        let paths = self.without_pending(paths);
        if paths.is_empty() {
            return;
        }
        let total = paths.len();
        let title = format!("Moving {} to the trash…", images_text(total));
        self.queue_file_job(Job::Trash(paths), title, move |win, report| {
            let trashed: Vec<PathBuf> = report.done.iter().map(|(p, _)| p.clone()).collect();
            win.table_file_presence(&trashed, false);
            win.drop_paths_from_view(&trashed);
            if !trashed.is_empty() {
                let mut message = format!("Moved {} to the trash", images_text(trashed.len()));
                if report.cancelled {
                    message.push_str(&format!(" ({} of {total}, stopped)", trashed.len()));
                }
                win.add_receipt(win.trash_receipt(&message, trashed));
            }
            if let Some((path, error)) = report.failed.first() {
                crate::bench_warn!(
                    "file.trash.fail",
                    serde_json::json!({
                        "count": report.failed.len(),
                        "path": path.display().to_string(),
                        "error": error,
                    })
                );
                let message = if report.failed.len() == 1 {
                    format!("Could not move “{}” to the trash: {error}", file_name(path))
                } else {
                    format!(
                        "Could not move {} files to the trash: {error}",
                        report.failed.len()
                    )
                };
                win.add_receipt(crate::ui::receipt::Receipt::new(&message));
            }
        });
    }

    /// "Moved … to the trash" with Undo, which restores `trashed` (and
    /// their Table cards); with nothing trashed, just the message.
    pub(super) fn trash_receipt(
        &self,
        message: &str,
        trashed: Vec<PathBuf>,
    ) -> crate::ui::receipt::Receipt {
        let receipt = crate::ui::receipt::Receipt::new(message);
        if !trashed.is_empty() {
            receipt.set_timeout(10);
            let weak = self.downgrade();
            receipt.add_action(
                "Undo",
                Some(crate::ui::receipt::ReceiptKey::Undo),
                move || {
                    if let Some(window) = weak.upgrade() {
                        window.restore_trashed(trashed.clone());
                    }
                },
            );
        }
        receipt
    }

    /// Undo for the filmstrip's trash (D25): puts `paths` back, never over a
    /// file now at the same name, and reopens their folder if it is the one
    /// in view. Those that can't return stay in the trash.
    pub(crate) fn restore_trashed(&self, paths: Vec<PathBuf>) {
        let title = format!("Restoring {}…", images_text(paths.len()));
        self.queue_file_job(Job::Restore(paths), title, |win, report| {
            let restored: Vec<PathBuf> = report.done.iter().map(|(p, _)| p.clone()).collect();
            let failed = report.failed;
            win.table_file_presence(&restored, true);
            crate::bench_event!(
                "file.trash.undo",
                serde_json::json!({"restored": restored.len(), "failed": failed.len()})
            );
            let in_view = {
                let st = win.imp().state.borrow();
                match &st.scope {
                    ViewScope::Folder(folder) => restored
                        .iter()
                        .find(|p| p.parent() == Some(folder.as_path()))
                        .cloned(),
                    _ => None,
                }
            };
            if win.table_browse_scope().is_some() {
                win.show_new_files(restored.clone(), |_| {});
            } else if let Some(path) = in_view {
                // Reopens the folder with the restored image selected.
                win.show_created_copy(path);
            }
            let message = match failed.first() {
                None => format!("Restored {}", images_text(restored.len())),
                Some((path, error)) => {
                    let mut message = format!("Couldn’t restore “{}”: {error}", file_name(path));
                    if failed.len() > 1 {
                        message.push_str(&format!(" ({} not restored)", failed.len()));
                    }
                    message.push_str(". Find it in the system trash.");
                    message
                }
            };
            win.add_receipt(crate::ui::receipt::Receipt::new(&message));
        });
    }

    /// Trashes the copies confirmed in "Find Copies…" (Phase 7), after
    /// checking each against what was reviewed (`copies::verify`), and drops
    /// them from the view.
    pub(crate) fn trash_copies(&self, groups: Vec<crate::copies::TrashGroup>) {
        let pending = self.imp().file_jobs_pending.borrow().clone();
        let groups: Vec<_> = groups
            .into_iter()
            .map(|mut group| {
                group.extras.retain(|(path, _)| !pending.contains(path));
                group
            })
            .filter(|group| !group.extras.is_empty())
            .collect();
        let job = Job::TrashCopies(groups);
        let total = job.paths().len();
        if total == 0 {
            return;
        }
        let title = "Moving copies to the trash…".to_string();
        self.queue_file_job(job, title, move |win, report| {
            let trashed: Vec<PathBuf> = report.done.iter().map(|(p, _)| p.clone()).collect();
            win.table_file_presence(&trashed, false);
            win.drop_paths_from_view(&trashed);
            if let Some(filmstrip) = win.imp().filmstrip.borrow().as_ref() {
                filmstrip.refresh_virtual();
                filmstrip.refresh_multi_selection_visuals();
            }
            crate::bench_event!(
                "copies.trash",
                serde_json::json!({"trashed": trashed.len(), "failed": report.failed.len()})
            );
            let mut message = format!("Moved {} to the trash", files_text(trashed.len()));
            if report.cancelled {
                message.push_str(&format!(" ({} of {total}, stopped)", trashed.len()));
            }
            if let Some((path, error)) = report.failed.first() {
                message.push_str(&format!(
                    "; {} couldn't be moved ({}: {error})",
                    report.failed.len(),
                    file_name(path)
                ));
            }
            // The same Undo as the filmstrip's trash, Table included.
            win.add_receipt(win.trash_receipt(&message, trashed));
        });
    }

    /// Move to Folder…: moves `paths` into `dest_dir` under free names,
    /// carrying their buckets and tags, and drops them from the view.
    pub(super) fn move_to_folder(&self, paths: Vec<PathBuf>, dest_dir: PathBuf) {
        self.move_to_folder_checked(paths, dest_dir, None, None);
    }

    pub(super) fn move_to_folder_checked(
        &self,
        paths: Vec<PathBuf>,
        dest_dir: PathBuf,
        guard: Option<Box<crate::transfer::Guard>>,
        cut_serial: Option<u64>,
    ) {
        if !self.browse_live()
            || !self.allow_file_paths(
                paths
                    .iter()
                    .map(PathBuf::as_path)
                    .chain([dest_dir.as_path()]),
            )
        {
            return;
        }
        let paths = self.without_pending(paths);
        if paths.is_empty() {
            return;
        }
        let total = paths.len();
        let title = format!("Moving {}…", files_text(total));
        self.queue_file_job(
            Job::Move {
                paths,
                dest_dir,
                guard,
            },
            title,
            move |win, report| {
                let moved: Vec<PathBuf> = report.done.iter().map(|(p, _)| p.clone()).collect();
                if let Some(serial) = cut_serial.filter(|_| !moved.is_empty()) {
                    win.finish_cut(serial);
                }
                win.versions_follow(&report);
                // A bench holds a picture wherever it is.
                if matches!(win.imp().state.borrow().scope, ViewScope::Collection(_)) {
                    for (old, new) in &report.done {
                        if let Some(new) = new {
                            win.table_file_renamed(old, new);
                        }
                    }
                }
                win.drop_paths_from_view(&moved);
                win.show_new_files(new_paths(&report), |_| {});
                // Buckets follow a moved file, so an open bucket still holds it,
                // now in its new folder.
                let scope = win.imp().state.borrow().scope.clone();
                if let ViewScope::Collection(id) = scope {
                    win.refresh_bucket_if_members_changed(id);
                }
                win.destination_changed();
                win.add_receipt(crate::ui::receipt::Receipt::new(&summary(
                    "Moved", &report, total,
                )));
            },
        );
    }

    /// Copy to Folder…: copies `paths` into `dest_dir`; sources are only read.
    pub(super) fn copy_to_folder(&self, paths: Vec<PathBuf>, dest_dir: PathBuf) {
        self.copy_to_folder_checked(paths, dest_dir, None);
    }

    pub(super) fn copy_to_folder_checked(
        &self,
        paths: Vec<PathBuf>,
        dest_dir: PathBuf,
        guard: Option<Box<crate::transfer::Guard>>,
    ) {
        if !self.browse_live()
            || !self.allow_file_paths(
                paths
                    .iter()
                    .map(PathBuf::as_path)
                    .chain([dest_dir.as_path()]),
            )
        {
            return;
        }
        let paths = self.without_pending(paths);
        if paths.is_empty() {
            return;
        }
        let total = paths.len();
        let title = format!("Copying {}…", files_text(total));
        self.queue_file_job(
            Job::Copy {
                paths,
                dest_dir,
                guard,
            },
            title,
            move |win, report| {
                win.show_new_files(new_paths(&report), |_| {});
                win.destination_changed();
                win.add_receipt(crate::ui::receipt::Receipt::new(&summary(
                    "Copied", &report, total,
                )));
            },
        );
    }

    /// Rename…: renames `path` in place, carrying its buckets and tags.
    pub(super) fn rename_file(&self, path: PathBuf, new_name: String) {
        if self.without_pending(vec![path.clone()]).is_empty() {
            return;
        }
        let from_table = self.table_active();
        let title = format!("Renaming “{}”…", file_name(&path));
        self.queue_file_job(Job::Rename { path, new_name }, title, move |win, report| {
            let renamed: Vec<PathBuf> = report.done.iter().map(|(p, _)| p.clone()).collect();
            let created = new_paths(&report);
            win.versions_follow(&report);
            if let Some((old, new)) = renamed.first().zip(created.first()) {
                win.table_file_renamed(old, new);
            }
            let undo = from_table
                .then(|| renamed.first().cloned().zip(created.first().cloned()))
                .flatten();
            let viewed = win
                .imp()
                .state
                .borrow()
                .library
                .selected_entry()
                .map(|entry| entry.path());
            let follow = renamed
                .first()
                .zip(created.first())
                .filter(|(old, _)| viewed.as_ref() == Some(*old))
                .map(|(_, new)| new.clone());
            // The new row goes in before the old one leaves, so the image in
            // view stays in view under its new name.
            win.show_new_files(created, move |win| {
                if let Some(new) = follow {
                    win.select_path(&new);
                }
                win.drop_paths_from_view(&renamed);
            });
            let message = match report.failed.first() {
                Some((_, error)) => error.clone(),
                None if report.cancelled => "Rename stopped".to_string(),
                None => "File renamed".to_string(),
            };
            let receipt = crate::ui::receipt::Receipt::new(&message);
            if let Some((old, new)) = undo {
                if let Some(old_name) = old.file_name().and_then(|name| name.to_str()) {
                    let name = old_name.to_owned();
                    let weak = win.downgrade();
                    receipt.set_timeout(10);
                    receipt.add_action(
                        "Undo",
                        Some(crate::ui::receipt::ReceiptKey::Undo),
                        move || {
                            if let Some(window) = weak.upgrade() {
                                window.rename_file(new.clone(), name.clone());
                            }
                        },
                    );
                }
            }
            win.add_receipt(receipt);
        });
    }

    /// Duplicate: an exact copy beside the original.
    pub(super) fn duplicate_file(&self, path: PathBuf) {
        if self.without_pending(vec![path.clone()]).is_empty() {
            return;
        }
        let title = format!("Duplicating “{}”…", file_name(&path));
        self.queue_file_job(Job::Duplicate(path), title, |win, report| {
            let message = match (report.done.first(), report.failed.first()) {
                (Some((_source, Some(dest))), _) => {
                    win.show_new_files(vec![dest.clone()], |_| {});
                    win.table_files_arrived(vec![dest.clone()]);
                    format!("Duplicated as \"{}\"", file_name(dest))
                }
                (_, Some((_, error))) => format!("Duplicate failed: {error}"),
                _ => "Duplicate stopped".to_string(),
            };
            win.add_receipt(crate::ui::receipt::Receipt::new(&message));
        });
    }
}
