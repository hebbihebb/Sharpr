//! The file-operations worker (ROADMAP Work Order item 6). Trash, Undo,
//! Move to Folder, Rename, Copy to Folder, Duplicate and Find Copies' trash
//! run on one background thread, one job at a time in the order asked, so
//! the GTK thread never waits on the disk or SQLite, and an Undo can't
//! overtake the trash it undoes.
//!
//! Each file finishes or fails on its own: a failure moves on to the next
//! file, and `LibraryIndex::relocate_file` rolls back its own file and
//! database changes. Cancelling (or closing the window) stops between files,
//! never inside one.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};

use gtk4::prelude::FileExt;

use crate::library_index::LibraryIndex;
use crate::tags::TagDatabase;
use crate::workbench::outside_moves::{link_original, LinkRequest};
use crate::workbench::{self, Destination, Scope, SendHomeRequest, Sent, SentHome};

pub enum Job {
    Trash(Vec<PathBuf>),
    /// Undo of a trash (D25).
    Restore(Vec<PathBuf>),
    Move {
        paths: Vec<PathBuf>,
        dest_dir: PathBuf,
        guard: Option<Box<crate::transfer::Guard>>,
    },
    Rename {
        path: PathBuf,
        new_name: String,
    },
    Copy {
        paths: Vec<PathBuf>,
        dest_dir: PathBuf,
        guard: Option<Box<crate::transfer::Guard>>,
    },
    Duplicate(PathBuf),
    /// Edit Bench (D65): stage original into `originals/` (if outside bench),
    /// duplicate into `duplicated/`, and record `edit_lineage`.
    DuplicateToEditBench {
        path: PathBuf,
        scope: Scope,
    },
    /// Images edited in another program, copied into their original's
    /// workspace (D67).
    AddEdits {
        edits: Vec<PathBuf>,
        target: workbench::EditTarget,
        scope: Scope,
    },
    /// Find Copies' confirmed trash, checked against the review first.
    TrashCopies(Vec<crate::copies::TrashGroup>),
    /// Replace with upgrade (D49): each confirmed pair is checked again,
    /// then the upgrade takes the original's place and the original goes
    /// to the trash.
    Replace(Vec<crate::upgrade::Pair>),
    /// Undo of a `Replace`.
    UndoReplace(Vec<crate::upgrade::Replaced>),
    SendToWork {
        paths: Vec<PathBuf>,
        scope: Scope,
        destination: Destination,
    },
    UndoSendToWork {
        scope: Scope,
        sent: Vec<Sent>,
    },
    WorkbenchSubfolder {
        scope: Scope,
        workbench: workbench::Workbench,
        name: String,
    },
    SendHome(Box<SendHomeRequest>),
    /// Edit Bench (D65): copies winner home leaving original + drafts on bench.
    CopyWinnerHome(Box<SendHomeRequest>),
    /// Edit Bench (D65): returns staged original to source folder and moves its
    /// derived drafts to system trash.
    ReturnOriginalFromBench {
        scope: Scope,
        workbench: workbench::Workbench,
        original_path: PathBuf,
        discard_drafts: Vec<PathBuf>,
    },
    /// Originals parked on the Edit Bench go back to their folders; edits made
    /// from them stay.
    BringHome {
        scope: Scope,
        parked: Vec<workbench::ParkedOriginal>,
    },
    /// "Move original to Work & link" for an edit moved home by hand; undone
    /// by `UndoSendHome`.
    LinkOutsideWinner(Box<LinkRequest>),
    UndoSendHome {
        scope: Scope,
        sent: Box<SentHome>,
    },
}

impl Job {
    /// The files this job changes or reads, in order.
    pub fn paths(&self) -> Vec<PathBuf> {
        match self {
            Job::Trash(paths)
            | Job::Restore(paths)
            | Job::Move { paths, .. }
            | Job::Copy { paths, .. }
            | Job::SendToWork { paths, .. } => paths.clone(),
            Job::UndoSendToWork { sent, .. } => sent
                .iter()
                .flat_map(|file| [file.placed.clone(), file.original.clone()])
                .collect(),
            Job::WorkbenchSubfolder { workbench, .. } => vec![workbench.folder.path.clone()],
            Job::SendHome(req) | Job::CopyWinnerHome(req) => {
                let mut paths = vec![req.winner.clone(), req.destination_path()];
                if let Some(orig) = &req.retire_original {
                    paths.push(orig.clone());
                }
                if let Some(earlier) = &req.earlier_winner {
                    if !req.keep_both {
                        paths.push(earlier.clone());
                    }
                }
                paths
            }
            Job::ReturnOriginalFromBench {
                original_path,
                discard_drafts,
                ..
            } => std::iter::once(original_path.clone())
                .chain(discard_drafts.iter().cloned())
                .collect(),
            Job::BringHome { parked, .. } => parked.iter().map(|p| p.path.clone()).collect(),
            Job::LinkOutsideWinner(request) => vec![
                request.finding.original.clone(),
                request.finding.winner.clone(),
            ],
            Job::UndoSendHome { sent, .. } => {
                let mut paths = vec![sent.winner.to.clone(), sent.winner.from.clone()];
                if let Some(orig) = &sent.retired_original {
                    paths.push(orig.to.clone());
                    paths.push(orig.from.clone());
                }
                if let Some(earlier) = &sent.retired_earlier_winner {
                    paths.push(earlier.to.clone());
                    paths.push(earlier.from.clone());
                }
                paths
            }
            Job::Rename { path, .. }
            | Job::Duplicate(path)
            | Job::DuplicateToEditBench { path, .. } => vec![path.clone()],
            Job::AddEdits { edits, target, .. } => {
                let mut paths = edits.clone();
                if let workbench::EditTarget::Original(original) = target {
                    paths.push(original.clone());
                }
                paths
            }
            Job::TrashCopies(groups) => groups
                .iter()
                .flat_map(|group| group.extras.iter().map(|(path, _)| path.clone()))
                .collect(),
            Job::Replace(pairs) => pairs
                .iter()
                .flat_map(|pair| {
                    [pair.new.clone(), pair.original.clone()]
                        .into_iter()
                        .chain(pair.also_trash.iter().cloned())
                })
                .collect(),
            Job::UndoReplace(done) => done
                .iter()
                .flat_map(|d| {
                    [d.placed.clone(), d.original.clone(), d.new_from.clone()]
                        .into_iter()
                        .chain(d.also_trashed.iter().cloned())
                })
                .collect(),
        }
    }
}

/// What a job did, file by file.
#[derive(Debug, Default)]
pub struct Report {
    /// Each finished source, with its new path for move, rename, copy and
    /// duplicate.
    pub done: Vec<(PathBuf, Option<PathBuf>)>,
    pub failed: Vec<(PathBuf, String)>,
    /// Stopped before every file was tried; the untried ones are unchanged.
    pub cancelled: bool,
    /// Replace with upgrade: what each finished pair did, for its Undo.
    pub replaced: Vec<crate::upgrade::Replaced>,
    /// Whether Wallslæd took the changed paths; `None` when none were sent.
    pub relinked: Option<bool>,
    pub sent: Vec<Sent>,
    /// The bench a Duplicate or an added edit went to.
    pub bench: Option<workbench::Workbench>,
    /// The image added edits were made from, where it is now.
    pub original: Option<PathBuf>,
    pub sent_home: Option<Box<SentHome>>,
}

pub enum Event {
    Progress { done: usize, total: usize },
    Finished(Report),
}

type FileFn = Arc<dyn Fn(&Path) -> Result<(), String> + Send + Sync>;

/// Shared with workers so queued writes see the current exclusions.
#[derive(Clone, Debug, Default)]
pub struct DisabledPaths(Arc<RwLock<Vec<PathBuf>>>);

impl DisabledPaths {
    pub fn update(&self, paths: &[PathBuf]) {
        *self.0.write().unwrap_or_else(|error| error.into_inner()) = paths.to_vec();
    }

    fn paths(&self) -> Vec<PathBuf> {
        self.0
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    /// Worker only. Also follow an existing ancestor to catch an alias to a
    /// disabled folder even when the requested output directory is new.
    pub fn check<'a>(&self, paths: impl IntoIterator<Item = &'a Path>) -> Result<(), String> {
        let disabled = self.paths();
        if disabled.is_empty() {
            return Ok(());
        }
        let canonical: Vec<_> = disabled
            .iter()
            .filter_map(|path| path.canonicalize().ok())
            .collect();
        for path in paths {
            let resolved = path.ancestors().find_map(|ancestor| {
                let base = ancestor.canonicalize().ok()?;
                Some(base.join(path.strip_prefix(ancestor).ok()?))
            });
            if disabled.iter().any(|dir| path.starts_with(dir))
                || resolved
                    .as_ref()
                    .is_some_and(|path| canonical.iter().any(|dir| path.starts_with(dir)))
            {
                return Err(format!("{} is inside a disabled folder", path.display()));
            }
        }
        Ok(())
    }
}

/// The stores and system calls a job uses. Tests swap the trash for a
/// temporary directory.
#[derive(Clone)]
pub struct Context {
    pub disabled: DisabledPaths,
    pub index: Option<Arc<LibraryIndex>>,
    pub tags: Option<Arc<TagDatabase>>,
    pub trash: FileFn,
    pub restore: FileFn,
    /// Tells Wallslæd about replaced paths (D49); `None` sends nothing.
    pub relink: Option<Arc<crate::wallslaed::RelinkFn>>,
}

impl Context {
    pub fn new(index: Option<Arc<LibraryIndex>>, tags: Option<Arc<TagDatabase>>) -> Self {
        Self {
            disabled: DisabledPaths::default(),
            index,
            tags,
            trash: Arc::new(|path: &Path| {
                gtk4::gio::File::for_path(path)
                    .trash(None::<&gtk4::gio::Cancellable>)
                    .map_err(|e| e.to_string())
            }),
            restore: Arc::new(crate::file_ops::restore_from_trash),
            relink: Some(Arc::new(crate::wallslaed::relink)),
        }
    }
}

/// Runs `job` file by file, calling `progress` after each one and checking
/// `cancelled` before each one.
pub fn run(
    job: Job,
    ctx: &Context,
    cancelled: &dyn Fn() -> bool,
    progress: &mut dyn FnMut(usize, usize),
) -> Report {
    let mut report = Report::default();
    let total = match &job {
        Job::Replace(pairs) => pairs.len(),
        Job::UndoReplace(done) => done.len(),
        Job::UndoSendToWork { sent, .. } => sent.len(),
        Job::AddEdits { edits, .. } => edits.len(),
        Job::SendHome(_) | Job::LinkOutsideWinner(_) | Job::UndoSendHome { .. } => 1,
        _ => job.paths().len(),
    };
    let mut step = |report: &mut Report, path: &Path, outcome: Result<Option<PathBuf>, String>| {
        match outcome {
            Ok(dest) => report.done.push((path.to_path_buf(), dest)),
            Err(error) => report.failed.push((path.to_path_buf(), error)),
        }
        progress(report.done.len() + report.failed.len(), total);
    };
    let stores = || match (&ctx.index, &ctx.tags) {
        (Some(index), Some(tags)) => Ok((index.clone(), tags.clone())),
        _ => Err("bucket or tag database is unavailable".to_string()),
    };
    match job {
        Job::Trash(paths) => {
            for path in paths {
                if cancelled() {
                    report.cancelled = true;
                    break;
                }
                let outcome = (ctx.trash)(&path).map(|()| None);
                step(&mut report, &path, outcome);
            }
        }
        Job::Restore(paths) => {
            for path in paths {
                if cancelled() {
                    report.cancelled = true;
                    break;
                }
                let outcome = (ctx.restore)(&path).map(|()| None);
                step(&mut report, &path, outcome);
            }
        }
        Job::Move {
            paths,
            dest_dir,
            guard,
        } => {
            for path in paths {
                if cancelled() {
                    report.cancelled = true;
                    break;
                }
                let outcome = stores().and_then(|(index, tags)| {
                    move_into(
                        &index,
                        &tags,
                        &path,
                        &dest_dir,
                        &ctx.disabled,
                        guard.as_deref(),
                    )
                    .map(Some)
                });
                step(&mut report, &path, outcome);
            }
        }
        Job::Rename { path, new_name } => {
            if cancelled() {
                report.cancelled = true;
            } else {
                let outcome =
                    crate::file_ops::rename_destination(&path, &new_name).and_then(|dest| {
                        let (index, tags) = stores()?;
                        index.relocate_file(&path, &dest, &tags)?;
                        Ok(Some(dest))
                    });
                step(&mut report, &path, outcome);
            }
        }
        Job::Copy {
            paths,
            dest_dir,
            guard,
        } => {
            for path in paths {
                if cancelled() {
                    report.cancelled = true;
                    break;
                }
                let outcome = crate::file_ops::copy_to_folder_checked(&path, &dest_dir, &|| {
                    if let Some(guard) = &guard {
                        guard.check(&path, &dest_dir)?;
                    }
                    ctx.disabled.check([path.as_path(), dest_dir.as_path()])
                })
                .map(Some);
                step(&mut report, &path, outcome);
            }
        }
        Job::Duplicate(path) => {
            if cancelled() {
                report.cancelled = true;
            } else {
                let outcome = crate::file_ops::duplicate_file(&path).map(Some);
                step(&mut report, &path, outcome);
            }
        }
        Job::DuplicateToEditBench { path, mut scope } => {
            if cancelled() {
                report.cancelled = true;
            } else {
                scope.disabled.extend(ctx.disabled.paths());
                let outcome = stores().and_then(|(index, tags)| {
                    let staged =
                        workbench::stage_for_edit(&index, &tags, &scope, &path, "duplicated")?;
                    let copy_res = crate::file_ops::copy_to_folder_checked(
                        &staged.staged_source,
                        &staged.stage_dir,
                        &|| {
                            ctx.disabled
                                .check([staged.staged_source.as_path(), staged.stage_dir.as_path()])
                        },
                    );
                    match copy_res {
                        Ok(dest) => {
                            let _ = index.record_edit_lineage(
                                &dest,
                                &staged.staged_source,
                                None,
                                staged.workbench.id,
                                "Duplicate",
                            );
                            report.sent.extend(staged.moved);
                            report.bench = Some(staged.workbench);
                            Ok(Some(dest))
                        }
                        Err(error) => match staged.moved {
                            Some(sent) => {
                                match workbench::undo_send_to_work(&index, &tags, &scope, &sent) {
                                    Ok(_) => Err(error),
                                    Err(stuck) => {
                                        // Keep it known, so the view follows it.
                                        report.sent.push(sent);
                                        report.bench = Some(staged.workbench);
                                        Err(format!(
                                            "{error}. The original stays on the Edit Bench: {stuck}"
                                        ))
                                    }
                                }
                            }
                            None => Err(error),
                        },
                    }
                });
                step(&mut report, &path, outcome);
            }
        }
        Job::AddEdits {
            edits,
            mut target,
            mut scope,
        } => {
            scope.disabled.extend(ctx.disabled.paths());
            let copy = |edit: &Path, dir: &Path| {
                crate::file_ops::copy_to_folder_checked(edit, dir, &|| {
                    ctx.disabled.check([edit, dir])
                })
            };
            for edit in edits {
                if cancelled() {
                    report.cancelled = true;
                    break;
                }
                let ready = scope.validate().and_then(|()| stores());
                let outcome = ready.and_then(|(index, tags)| {
                    let added = workbench::add_edit(&index, &tags, &scope, &edit, &target, &copy);
                    match added {
                        Ok(added) => {
                            // The next edit finds the original where it is now.
                            if let Some(original) = added.original {
                                target = workbench::EditTarget::Original(original.clone());
                                report.original = Some(original);
                            }
                            report.sent.extend(added.moved);
                            report.bench = Some(added.workbench);
                            Ok(Some(added.edit))
                        }
                        Err(refused) => {
                            // Keep it known, so the view follows it.
                            if let Some(stuck) = refused.stuck {
                                let (sent, bench) = *stuck;
                                report.sent.push(sent);
                                report.bench = Some(bench);
                            }
                            Err(refused.error)
                        }
                    }
                });
                step(&mut report, &edit, outcome);
            }
        }
        Job::TrashCopies(groups) => {
            'groups: for group in &groups {
                for verdict in crate::copies::verify(group) {
                    if cancelled() {
                        report.cancelled = true;
                        break 'groups;
                    }
                    match verdict {
                        crate::copies::Verdict::Trash(path) => {
                            let outcome = (ctx.trash)(&path).map(|()| None);
                            step(&mut report, &path, outcome);
                        }
                        crate::copies::Verdict::Skip(path, reason) => {
                            step(&mut report, &path, Err(reason.to_string()))
                        }
                    }
                }
            }
        }
        Job::SendToWork {
            paths,
            scope,
            destination,
        } => {
            let stores = stores();
            let mut batch = stores
                .as_ref()
                .map_err(Clone::clone)
                .and_then(|(index, tags)| {
                    workbench::SendBatch::new(index, tags, &scope, destination)
                });
            for path in paths {
                if cancelled() {
                    report.cancelled = true;
                    break;
                }
                let outcome = batch
                    .as_mut()
                    .map_err(|error| error.clone())
                    .and_then(|batch| batch.send_to_work(&path))
                    .map(|sent| {
                        let placed = sent.placed.clone();
                        report.sent.push(sent);
                        Some(placed)
                    });
                step(&mut report, &path, outcome);
            }
        }
        Job::UndoSendToWork { scope, sent } => {
            for file in sent.iter().rev() {
                if cancelled() {
                    report.cancelled = true;
                    break;
                }
                let outcome = stores().and_then(|(index, tags)| {
                    workbench::undo_send_to_work(&index, &tags, &scope, file)
                        .map(|()| Some(file.original.clone()))
                });
                step(&mut report, &file.placed, outcome);
            }
        }
        Job::WorkbenchSubfolder {
            scope,
            workbench,
            name,
        } => {
            if cancelled() {
                report.cancelled = true;
            } else {
                let outcome = workbench::create_subfolder(&scope, &workbench, &name).map(Some);
                step(&mut report, &workbench.folder.path, outcome);
            }
        }
        Job::SendHome(request) => {
            if cancelled() {
                report.cancelled = true;
            } else {
                let winner = request.winner.clone();
                let mut request = request;
                request.scope.disabled.extend(ctx.disabled.paths());
                let outcome = stores()
                    .and_then(|(index, tags)| workbench::send_home(&index, &tags, &request));
                let outcome = outcome.map(|done| {
                    let placed = done.winner.to.clone();
                    let pairs = workbench::relink_pairs_for_send_home(&done, false);
                    if let (Some(relink), false) = (&ctx.relink, pairs.is_empty()) {
                        report.relinked = Some(relink(&pairs));
                    }
                    report.sent_home = Some(Box::new(done));
                    Some(placed)
                });
                step(&mut report, &winner, outcome);
            }
        }
        Job::CopyWinnerHome(request) => {
            if cancelled() {
                report.cancelled = true;
            } else {
                let winner = request.winner.clone();
                let mut request = request;
                request.scope.disabled.extend(ctx.disabled.paths());
                let outcome = stores()
                    .and_then(|(index, tags)| workbench::copy_winner_home(&index, &tags, &request));
                let outcome = outcome.map(|done| {
                    let placed = done.winner.to.clone();
                    let pairs = workbench::relink_pairs_for_send_home(&done, false);
                    if let (Some(relink), false) = (&ctx.relink, pairs.is_empty()) {
                        report.relinked = Some(relink(&pairs));
                    }
                    report.sent_home = Some(Box::new(done));
                    Some(placed)
                });
                step(&mut report, &winner, outcome);
            }
        }
        Job::ReturnOriginalFromBench {
            mut scope,
            workbench,
            original_path,
            discard_drafts,
        } => {
            scope.disabled.extend(ctx.disabled.paths());
            if cancelled() {
                report.cancelled = true;
            } else {
                let outcome = stores().and_then(|(index, tags)| {
                    workbench::return_original_from_bench(
                        &index,
                        &tags,
                        &scope,
                        &workbench,
                        &original_path,
                    )
                    .map(|ret| Some(ret.to))
                });
                let returned_ok = outcome.is_ok();
                step(&mut report, &original_path, outcome);
                if returned_ok {
                    for draft in discard_drafts {
                        if cancelled() {
                            report.cancelled = true;
                            break;
                        }
                        if !draft.exists() {
                            continue;
                        }
                        let outcome = ctx
                            .disabled
                            .check([draft.as_path()])
                            // Its lineage stays, for a restore from the trash.
                            .and_then(|()| (ctx.trash)(&draft))
                            .map(|()| None);
                        step(&mut report, &draft, outcome);
                    }
                }
            }
        }
        Job::BringHome { mut scope, parked } => {
            scope.disabled.extend(ctx.disabled.paths());
            let mut moved = Vec::new();
            for original in parked {
                if cancelled() {
                    report.cancelled = true;
                    break;
                }
                let outcome = stores()
                    .and_then(|(index, tags)| {
                        workbench::bring_home(&index, &tags, &scope, &original)
                    })
                    .map(|returned| {
                        moved.push((returned.from, returned.to.clone()));
                        Some(returned.to)
                    });
                step(&mut report, &original.path, outcome);
            }
            if let (Some(relink), false) = (&ctx.relink, moved.is_empty()) {
                report.relinked = Some(relink(&moved));
            }
        }
        Job::LinkOutsideWinner(request) => {
            if cancelled() {
                report.cancelled = true;
            } else {
                let original = request.finding.original.clone();
                let outcome =
                    stores().and_then(|(index, tags)| link_original(&index, &tags, &request));
                let outcome = outcome.map(|done| {
                    let placed = done.retired_original.as_ref().map(|moved| moved.to.clone());
                    let pairs = workbench::relink_pairs_for_send_home(&done, false);
                    if let (Some(relink), false) = (&ctx.relink, pairs.is_empty()) {
                        report.relinked = Some(relink(&pairs));
                    }
                    report.sent_home = Some(Box::new(done));
                    placed
                });
                step(&mut report, &original, outcome);
            }
        }
        Job::UndoSendHome { mut scope, sent } => {
            if cancelled() {
                report.cancelled = true;
            } else {
                let from = sent.winner.to.clone();
                scope.disabled.extend(ctx.disabled.paths());
                let outcome = stores().and_then(|(index, tags)| {
                    workbench::undo_send_home(&index, &tags, &scope, &sent)
                        .map(|()| Some(sent.winner.from.clone()))
                });
                let undone = outcome.is_ok();
                step(&mut report, &from, outcome);
                if undone {
                    let pairs = workbench::relink_pairs_for_send_home(&sent, true);
                    if let (Some(relink), false) = (&ctx.relink, pairs.is_empty()) {
                        report.relinked = Some(relink(&pairs));
                    }
                }
            }
        }
        Job::Replace(pairs) => {
            let trash = ctx.trash.clone();
            let restore = ctx.restore.clone();
            let fs = crate::upgrade::FileSystem {
                rename: &|from, to| crate::file_ops::rename_no_replace(from, to),
                trash: &*trash,
                restore: &*restore,
            };
            for pair in &pairs {
                if cancelled() {
                    report.cancelled = true;
                    break;
                }
                let outcome = ctx
                    .disabled
                    .check(
                        [pair.new.as_path(), pair.original.as_path()]
                            .into_iter()
                            .chain(pair.also_trash.iter().map(PathBuf::as_path)),
                    )
                    .and_then(|()| stores())
                    .and_then(|(index, tags)| crate::upgrade::replace(&index, &tags, pair, &fs));
                let outcome = outcome.map(|done| {
                    let placed = done.placed.clone();
                    report.replaced.push(done);
                    Some(placed)
                });
                step(&mut report, &pair.new, outcome);
            }
            let pairs: Vec<_> = report
                .replaced
                .iter()
                .flat_map(|done| crate::wallslaed::pairs_for(done, false))
                .collect();
            if let (Some(relink), false) = (&ctx.relink, pairs.is_empty()) {
                report.relinked = Some(relink(&pairs));
            }
        }
        Job::UndoReplace(done) => {
            let trash = ctx.trash.clone();
            let restore = ctx.restore.clone();
            let fs = crate::upgrade::FileSystem {
                rename: &|from, to| crate::file_ops::rename_no_replace(from, to),
                trash: &*trash,
                restore: &*restore,
            };
            let mut undo_pairs = Vec::new();
            // Newest first, so a later pair never blocks an earlier one.
            for replaced in done.iter().rev() {
                if cancelled() {
                    report.cancelled = true;
                    break;
                }
                let outcome = ctx
                    .disabled
                    .check(
                        [
                            replaced.placed.as_path(),
                            replaced.original.as_path(),
                            replaced.new_from.as_path(),
                        ]
                        .into_iter()
                        .chain(replaced.also_trashed.iter().map(PathBuf::as_path)),
                    )
                    .and_then(|()| stores())
                    .and_then(|(index, _)| {
                        crate::upgrade::undo(&index, replaced, &fs)
                            .map(|()| Some(replaced.new_from.clone()))
                    });
                let undone = outcome.is_ok();
                step(&mut report, &replaced.placed, outcome);
                if undone {
                    undo_pairs.extend(crate::wallslaed::pairs_for(replaced, true));
                }
            }
            if let (Some(relink), false) = (&ctx.relink, undo_pairs.is_empty()) {
                report.relinked = Some(relink(&undo_pairs));
            }
        }
    }
    report
}

/// Moves `src` into `dest_dir` under the first free name, carrying buckets
/// and tags. A name whose missing file still has tags or bucket membership
/// counts as taken.
fn move_into(
    index: &LibraryIndex,
    tags: &TagDatabase,
    src: &Path,
    dest_dir: &Path,
    disabled: &DisabledPaths,
    guard: Option<&crate::transfer::Guard>,
) -> Result<PathBuf, String> {
    let taken = |p: &Path| {
        p.symlink_metadata().is_ok()
            || !tags.tags_for_path(p).is_empty()
            || index.retains_bucket_path(p).unwrap_or(false)
    };
    let stem = src
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_string();
    let ext = src.extension().and_then(|e| e.to_str()).unwrap_or("");
    // Re-pick a free name if one appears between choosing and moving.
    let mut result = Err("No unused name available".to_string());
    for _ in 0..5 {
        let dest = crate::file_ops::next_available_path(dest_dir, &stem, ext, taken);
        disabled.check([src, dest_dir, dest.as_path()])?;
        result = index
            .relocate_file_with(
                src,
                &dest,
                tags,
                |_| Ok(()),
                || {
                    disabled.check([src, dest.as_path()])?;
                    if let Some(guard) = guard {
                        guard.check(src, dest_dir)?;
                    }
                    crate::file_ops::rename_no_replace(src, &dest)
                        .map_err(|error| error.to_string())
                },
                || {
                    crate::file_ops::rename_no_replace(&dest, src)
                        .map_err(|error| error.to_string())
                },
            )
            .map(|()| dest.clone());
        if result.is_ok() || !taken(&dest) {
            break;
        }
    }
    result
}

struct Queued {
    job: Job,
    ctx: Context,
    cancel: Arc<AtomicBool>,
    reply: async_channel::Sender<Event>,
}

/// The single worker thread. Dropping it (or `shutdown`) stops the running
/// job after its current file, skips queued ones, and waits for the thread.
pub struct Worker {
    tx: Option<std::sync::mpsc::Sender<Queued>>,
    thread: Option<std::thread::JoinHandle<()>>,
    shutdown: Arc<AtomicBool>,
}

impl Worker {
    pub fn new() -> Self {
        let (tx, rx) = std::sync::mpsc::channel::<Queued>();
        let shutdown = Arc::new(AtomicBool::new(false));
        let stop = shutdown.clone();
        let thread = std::thread::Builder::new()
            .name("file-jobs".into())
            .spawn(move || {
                while let Ok(queued) = rx.recv() {
                    let Queued {
                        job,
                        ctx,
                        cancel,
                        reply,
                    } = queued;
                    let cancelled =
                        || cancel.load(Ordering::Relaxed) || stop.load(Ordering::Relaxed);
                    let report = run(job, &ctx, &cancelled, &mut |done, total| {
                        let _ = reply.send_blocking(Event::Progress { done, total });
                    });
                    let _ = reply.send_blocking(Event::Finished(report));
                }
            })
            .expect("spawn file-jobs thread");
        Self {
            tx: Some(tx),
            thread: Some(thread),
            shutdown,
        }
    }

    /// Queues `job` behind any earlier ones. Returns its cancel flag and its
    /// events; the last event is always `Finished` unless the worker stops.
    pub fn submit(
        &self,
        job: Job,
        ctx: Context,
    ) -> (Arc<AtomicBool>, async_channel::Receiver<Event>) {
        let cancel = Arc::new(AtomicBool::new(false));
        let (reply, events) = async_channel::unbounded();
        if let Some(tx) = &self.tx {
            let _ = tx.send(Queued {
                job,
                ctx,
                cancel: cancel.clone(),
                reply,
            });
        }
        (cancel, events)
    }

    pub fn shutdown(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        self.tx.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct Fixture {
        root: PathBuf,
        ctx: Context,
        /// Trashed files land here, by name.
        bin: PathBuf,
    }

    fn fixture(name: &str) -> Fixture {
        let root = std::env::temp_dir().join(format!(
            "sharpr-file-jobs-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let bin = root.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let index = Arc::new(LibraryIndex::open_in_memory().unwrap());
        let tags = Arc::new(TagDatabase::open_in_memory().unwrap());
        crate::buckets::migrate(&index, &tags, &root.join("backups")).unwrap();
        let (trash_bin, restore_bin) = (bin.clone(), bin.clone());
        let ctx = Context {
            disabled: DisabledPaths::default(),
            index: Some(index),
            tags: Some(tags),
            trash: Arc::new(move |path| {
                std::fs::rename(path, trash_bin.join(path.file_name().unwrap()))
                    .map_err(|e| e.to_string())
            }),
            restore: Arc::new(move |path| {
                if path.exists() {
                    return Err("another file now has its name".into());
                }
                std::fs::rename(restore_bin.join(path.file_name().unwrap()), path)
                    .map_err(|e| e.to_string())
            }),
            relink: None,
        };
        Fixture { root, ctx, bin }
    }

    fn write(path: &Path, bytes: &[u8]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn run_all(job: Job, ctx: &Context) -> Report {
        run(job, ctx, &|| false, &mut |_, _| {})
    }

    #[test]
    fn queued_transfer_refuses_a_replaced_cut_source() {
        let f = fixture("transfer-replaced");
        let src = f.root.join("image.png");
        let old = f.root.join("preserved.png");
        let dest = f.root.join("target");
        std::fs::create_dir(&dest).unwrap();
        write(&src, b"original");
        let scope = crate::transfer::Scope {
            library: Some("library".into()),
            roots: vec![f.root.clone()],
            disabled: vec![],
            work: f.root.join("Work"),
            legacy: None,
        };
        let guard = scope
            .snapshot(std::slice::from_ref(&src))
            .unwrap()
            .destination(&dest, true)
            .unwrap();
        std::fs::rename(&src, &old).unwrap();
        write(&src, b"replacement");
        let report = run_all(
            Job::Move {
                guard: Some(Box::new(guard)),
                paths: vec![src.clone()],
                dest_dir: dest.clone(),
            },
            &f.ctx,
        );
        assert!(report.done.is_empty());
        assert_eq!(report.failed.len(), 1);
        assert_eq!(std::fs::read(&src).unwrap(), b"replacement");
        assert_eq!(std::fs::read(&old).unwrap(), b"original");
        assert_eq!(std::fs::read_dir(dest).unwrap().count(), 0);
    }

    #[test]
    fn queued_writes_refuse_a_disabled_source_or_destination_alias() {
        let f = fixture("disabled-writes");
        let source = f.root.join("enabled.png");
        let disabled = f.root.join("disabled");
        let alias = f.root.join("alias");
        std::fs::create_dir(&disabled).unwrap();
        std::os::unix::fs::symlink(&disabled, &alias).unwrap();
        write(&source, b"enabled");
        let blocked_source = disabled.join("blocked.png");
        write(&blocked_source, b"disabled");
        let queued_context = f.ctx.clone();
        f.ctx.disabled.update(std::slice::from_ref(&disabled));
        for job in [
            Job::Copy {
                guard: None,
                paths: vec![source.clone()],
                dest_dir: alias.clone(),
            },
            Job::Move {
                guard: None,
                paths: vec![source.clone()],
                dest_dir: alias,
            },
            Job::Copy {
                guard: None,
                paths: vec![blocked_source.clone()],
                dest_dir: f.root.clone(),
            },
            Job::Move {
                guard: None,
                paths: vec![blocked_source.clone()],
                dest_dir: f.root.clone(),
            },
        ] {
            let report = run_all(job, &queued_context);
            assert!(report.done.is_empty());
            assert!(report.failed[0].1.contains("disabled folder"));
        }
        assert_eq!(std::fs::read(source).unwrap(), b"enabled");
        assert_eq!(std::fs::read(blocked_source).unwrap(), b"disabled");
        assert_eq!(std::fs::read_dir(disabled).unwrap().count(), 1);
    }

    #[test]
    fn a_failed_move_leaves_that_file_and_its_buckets_alone_and_moves_the_rest() {
        let f = fixture("move");
        let index = f.ctx.index.clone().unwrap();
        let tags = f.ctx.tags.clone().unwrap();
        let (a, b, c) = (
            f.root.join("a.png"),
            f.root.join("b.png"),
            f.root.join("c.png"),
        );
        write(&a, b"a original");
        write(&c, b"c original");
        // b is missing, so its move fails between a and c.
        let bucket = index
            .create_collection("test", None, "Kept", &[], None, None)
            .unwrap()
            .id;
        index
            .add_bucket_members(bucket, &[(a.clone(), None), (b.clone(), None)])
            .unwrap();
        tags.add_tag(&c, "legacy");
        let dest = f.root.join("dest");
        std::fs::create_dir_all(&dest).unwrap();

        let report = run_all(
            Job::Move {
                guard: None,
                paths: vec![a.clone(), b.clone(), c.clone()],
                dest_dir: dest.clone(),
            },
            &f.ctx,
        );

        assert_eq!(
            report.done,
            vec![
                (a.clone(), Some(dest.join("a.png"))),
                (c.clone(), Some(dest.join("c.png")))
            ]
        );
        assert_eq!(report.failed.len(), 1);
        assert_eq!(report.failed[0].0, b);
        assert!(!report.cancelled);
        assert_eq!(std::fs::read(dest.join("a.png")).unwrap(), b"a original");
        assert_eq!(std::fs::read(dest.join("c.png")).unwrap(), b"c original");
        let members: Vec<PathBuf> = index
            .bucket_members(&[bucket])
            .unwrap()
            .into_iter()
            .map(|row| row.last_path)
            .collect();
        assert!(members.contains(&dest.join("a.png")));
        assert!(
            members.contains(&b),
            "the failed file keeps its bucket path"
        );
        assert_eq!(tags.tags_for_path(&dest.join("c.png")), vec!["legacy"]);
    }

    #[test]
    fn cancelling_stops_between_files_and_leaves_the_rest_untouched() {
        let f = fixture("cancel");
        let paths: Vec<PathBuf> = (0..4).map(|i| f.root.join(format!("{i}.png"))).collect();
        for path in &paths {
            write(path, path.to_string_lossy().as_bytes());
        }
        let done = Mutex::new(0);
        let report = run(
            Job::Trash(paths.clone()),
            &f.ctx,
            &|| *done.lock().unwrap() >= 2,
            &mut |finished, total| {
                assert_eq!(total, 4);
                *done.lock().unwrap() = finished;
            },
        );
        assert!(report.cancelled);
        assert_eq!(report.done.len(), 2);
        assert!(report.failed.is_empty());
        assert!(!paths[0].exists() && !paths[1].exists());
        for path in &paths[2..] {
            assert_eq!(
                std::fs::read(path).unwrap(),
                path.to_string_lossy().as_bytes()
            );
        }
    }

    #[test]
    fn rename_never_takes_an_existing_name() {
        let f = fixture("rename");
        let (a, b) = (f.root.join("a.png"), f.root.join("b.png"));
        write(&a, b"a original");
        write(&b, b"b original");
        let report = run_all(
            Job::Rename {
                path: a.clone(),
                new_name: "b.png".into(),
            },
            &f.ctx,
        );
        assert!(report.done.is_empty());
        assert_eq!(report.failed.len(), 1);
        assert_eq!(std::fs::read(&a).unwrap(), b"a original");
        assert_eq!(std::fs::read(&b).unwrap(), b"b original");

        let report = run_all(
            Job::Rename {
                path: a.clone(),
                new_name: "c.png".into(),
            },
            &f.ctx,
        );
        assert_eq!(report.done, vec![(a.clone(), Some(f.root.join("c.png")))]);
        assert_eq!(std::fs::read(f.root.join("c.png")).unwrap(), b"a original");
    }

    #[test]
    fn copies_and_duplicates_leave_the_source_unchanged() {
        let f = fixture("copy");
        let a = f.root.join("a.png");
        write(&a, b"a original");
        let dest = f.root.join("dest");
        std::fs::create_dir_all(&dest).unwrap();
        write(&dest.join("a.png"), b"already there");

        let report = run_all(
            Job::Copy {
                guard: None,
                paths: vec![a.clone()],
                dest_dir: dest.clone(),
            },
            &f.ctx,
        );
        assert_eq!(
            report.done,
            vec![(a.clone(), Some(dest.join("a (copy).png")))]
        );
        assert_eq!(std::fs::read(dest.join("a.png")).unwrap(), b"already there");
        assert_eq!(
            std::fs::read(dest.join("a (copy).png")).unwrap(),
            b"a original"
        );

        let report = run_all(Job::Duplicate(a.clone()), &f.ctx);
        assert_eq!(
            report.done,
            vec![(a.clone(), Some(f.root.join("a (copy).png")))]
        );
        assert_eq!(std::fs::read(&a).unwrap(), b"a original");
    }

    #[test]
    fn the_worker_runs_jobs_in_order_so_undo_follows_its_trash() {
        let f = fixture("order");
        let a = f.root.join("a.png");
        write(&a, b"a original");
        let worker = Worker::new();
        let (_, trash) = worker.submit(Job::Trash(vec![a.clone()]), f.ctx.clone());
        let (_, restore) = worker.submit(Job::Restore(vec![a.clone()]), f.ctx.clone());
        let finished = |events: async_channel::Receiver<Event>| loop {
            if let Event::Finished(report) = events.recv_blocking().unwrap() {
                return report;
            }
        };
        assert_eq!(finished(trash).done.len(), 1);
        assert_eq!(finished(restore).done.len(), 1);
        assert_eq!(std::fs::read(&a).unwrap(), b"a original");
        assert!(std::fs::read_dir(&f.bin).unwrap().next().is_none());
    }

    #[test]
    fn find_copies_trash_skips_files_changed_since_the_review() {
        let f = fixture("copies");
        let (keep, extra, changed) = (
            f.root.join("keep.png"),
            f.root.join("extra.png"),
            f.root.join("changed.png"),
        );
        for path in [&keep, &extra, &changed] {
            write(path, b"same");
        }
        let stamp =
            |p: &Path| crate::fingerprint::file_stamp(&std::fs::symlink_metadata(p).unwrap());
        let group = crate::copies::TrashGroup {
            kept: vec![(keep.clone(), stamp(&keep))],
            extras: vec![
                (extra.clone(), stamp(&extra)),
                (changed.clone(), stamp(&changed)),
            ],
        };
        write(&changed, b"edited after the review");
        let report = run_all(Job::TrashCopies(vec![group]), &f.ctx);
        assert_eq!(report.done, vec![(extra.clone(), None)]);
        assert_eq!(report.failed.len(), 1);
        assert_eq!(std::fs::read(&changed).unwrap(), b"edited after the review");
        assert_eq!(std::fs::read(&keep).unwrap(), b"same");
    }

    #[test]
    fn replace_and_its_undo_run_as_jobs() {
        let f = fixture("replace");
        let index = f.ctx.index.clone().unwrap();
        let original = f.root.join("Wallpapers/a.jpg");
        let new = f.root.join("upscale/a_seedvr2.png");
        write(&original, b"original");
        write(&new, b"upscaled");
        let stamp = |p: &Path| crate::fingerprint::file_stamp(&std::fs::metadata(p).unwrap());
        index
            .store_fingerprints(&[
                (
                    original.clone(),
                    stamp(&original).0,
                    stamp(&original).1,
                    "orig".into(),
                ),
                (new.clone(), stamp(&new).0, stamp(&new).1, "new".into()),
            ])
            .unwrap();
        let bucket = index
            .create_collection("test", None, "Kept", &[], None, None)
            .unwrap()
            .id;
        index
            .add_bucket_members(bucket, &[(original.clone(), Some("orig".into()))])
            .unwrap();
        let pair = crate::upgrade::Pair {
            new: new.clone(),
            original: original.clone(),
            also_trash: Vec::new(),
            new_stamp: stamp(&new),
            original_stamp: stamp(&original),
        };
        type Sent = Vec<Vec<(PathBuf, PathBuf)>>;
        let sent: Arc<std::sync::Mutex<Sent>> = Arc::default();
        let mut ctx = f.ctx.clone();
        let recorder = sent.clone();
        ctx.relink = Some(Arc::new(move |pairs: &[(PathBuf, PathBuf)]| {
            recorder.lock().unwrap().push(pairs.to_vec());
            true
        }));
        let report = run_all(Job::Replace(vec![pair]), &ctx);
        assert_eq!(report.relinked, Some(true));
        assert!(report.failed.is_empty(), "{:?}", report.failed);
        let placed = f.root.join("Wallpapers/a.png");
        assert_eq!(report.done, vec![(new.clone(), Some(placed.clone()))]);
        assert_eq!(std::fs::read(&placed).unwrap(), b"upscaled");
        assert_eq!(std::fs::read(f.bin.join("a.jpg")).unwrap(), b"original");
        let members = index.all_bucket_members().unwrap();
        assert_eq!(members.len(), 1);
        assert_eq!(members[0].last_path, placed);

        let undo = run_all(Job::UndoReplace(report.replaced), &ctx);
        // Wallslæd hears the swap and, reversed, its Undo.
        assert_eq!(
            *sent.lock().unwrap(),
            vec![
                vec![(original.clone(), placed.clone())],
                vec![(placed.clone(), original.clone())]
            ]
        );
        assert!(undo.failed.is_empty(), "{:?}", undo.failed);
        assert_eq!(std::fs::read(&original).unwrap(), b"original");
        assert_eq!(std::fs::read(&new).unwrap(), b"upscaled");
        let members = index.all_bucket_members().unwrap();
        assert_eq!(members.len(), 1);
        assert_eq!(members[0].last_path, original);
        assert_eq!(members[0].fingerprint.as_deref(), Some("orig"));
    }
}
