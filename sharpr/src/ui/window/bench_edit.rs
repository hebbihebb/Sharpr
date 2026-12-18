//! The Edit Bench's version groups and their row labels, and what happens
//! when an edit (Crop, Duplicate, Export, a ComfyUI preset) lands on it (D65):
//! one completion and one Undo for all of them.
use std::collections::{BTreeMap, HashMap, HashSet};

use super::location::Place;
use super::*;
use crate::file_jobs::Job;
use crate::library_index::{EditLineage, WorkbenchOrigin};
use crate::model::browse::Cue;
use crate::ui::receipt::{Receipt, ReceiptKey};
use crate::workbench::{Sent, Workbench};

/// The notice of an added edit (D67), with its Undo, kept back while Compare
/// or Send Home is open over it. It shows when dropped, however they end, so
/// its Undo is never lost, unless `forget` says it no longer applies.
pub(super) struct HeldReceipt {
    window: glib::WeakRef<SharprWindow>,
    receipt: Option<Receipt>,
}

impl HeldReceipt {
    fn new(window: &SharprWindow, receipt: Receipt) -> Self {
        Self {
            window: window.downgrade(),
            receipt: Some(receipt),
        }
    }

    /// The edit has gone home, which has an Undo of its own.
    pub(super) fn forget(mut self) {
        self.receipt = None;
    }
}

impl Drop for HeldReceipt {
    fn drop(&mut self) {
        let Some(receipt) = self.receipt.take() else {
            return;
        };
        let window = self.window.clone();
        // Dropped anywhere, also under a borrow: shown from the main loop.
        glib::idle_add_local_once(move || {
            if let Some(window) = window.upgrade() {
                window.add_receipt(receipt);
            }
        });
    }
}

/// A bench's images as its view lists them.
#[derive(Default)]
pub(super) struct BenchView {
    /// Each original with its versions after it, oldest first.
    pub ordered: Vec<PathBuf>,
    /// What each image is, for its row.
    pub cues: HashMap<PathBuf, Cue>,
    /// Originals and unassigned files: the sidebar row's number.
    pub items: usize,
}

fn cue(label: String, detail: String, warning: bool) -> Cue {
    Cue {
        label,
        detail,
        warning,
        linked_workbench: None,
    }
}

fn external_cue(folder: Option<&str>) -> Cue {
    cue(
        folder.map_or_else(|| "External".into(), |name| format!("{name} · External")),
        "Saved here by another program. Right-click to assign it to an original".into(),
        true,
    )
}

/// Groups `images` of the bench in `folder`. `named` are the folders of the
/// Workbenches from before D65: on the Edit Bench each keeps its images
/// together, last. `folder` itself being one of them means that Workbench is
/// shown alone, in its own order, where an image Sharpr did not make is
/// nothing to sort out.
pub(super) fn arrange_bench(
    images: &[PathBuf],
    folder: &Path,
    named: &[PathBuf],
    origins: &[WorkbenchOrigin],
    lineages: &[EditLineage],
) -> BenchView {
    let alone = named.iter().any(|bench| bench == folder);
    let shown: HashSet<&Path> = images.iter().map(PathBuf::as_path).collect();
    let made: HashMap<&Path, &EditLineage> = lineages
        .iter()
        .map(|lineage| (lineage.output_path.as_path(), lineage))
        .collect();
    let staged: HashSet<PathBuf> = origins
        .iter()
        .map(|origin| folder.join(&origin.relative_path))
        .collect();
    let roots: HashSet<&Path> = lineages
        .iter()
        .map(|lineage| lineage.root_original_path.as_path())
        .collect();
    let bench_of = |path: &Path| {
        named
            .iter()
            .find(|bench| *bench != folder && path.starts_with(bench))
    };
    let is_original = |path: &Path| {
        let home = bench_of(path).map_or(folder, PathBuf::as_path);
        path.starts_with(home.join("originals"))
            || staged.contains(path)
            || (roots.contains(path) && !made.contains_key(path))
    };

    let mut cues = HashMap::new();
    // Every version follows its original, whether or not that is here too.
    let mut versions: HashMap<&Path, Vec<(&PathBuf, i64)>> = HashMap::new();
    let mut originals: Vec<&Path> = Vec::new();
    let mut external: Vec<&PathBuf> = Vec::new();
    let mut in_named: BTreeMap<&PathBuf, Vec<&PathBuf>> = BTreeMap::new();
    for path in images {
        let bench = bench_of(path);
        let label = if is_original(path) {
            Some(cue(
                "Original".into(),
                "The original, untouched".into(),
                false,
            ))
        } else if let Some(lineage) = made.get(path.as_path()) {
            let parent = made.get(lineage.parent_path.as_path());
            let name = lineage.parent_path.file_name().unwrap_or_default();
            Some(cue(
                match parent {
                    Some(parent) => format!("{} · from {}", lineage.op_label, parent.op_label),
                    None => lineage.op_label.clone(),
                },
                format!("Made from {}", name.to_string_lossy()),
                false,
            ))
        } else if let Some(bench) = bench {
            let name = bench.file_name().unwrap_or_default().to_string_lossy();
            Some(cue(
                name.clone().into_owned(),
                format!("In the Workbench {name}"),
                false,
            ))
        } else if alone {
            None
        } else {
            let subfolder = path
                .parent()
                .filter(|parent| *parent != folder)
                .and_then(|parent| parent.strip_prefix(folder).ok())
                .and_then(|parent| parent.components().next())
                .and_then(|part| part.as_os_str().to_str());
            Some(external_cue(subfolder))
        };
        if let Some(label) = label {
            cues.insert(path.clone(), label);
        }
        if let Some(bench) = bench {
            in_named.entry(bench).or_default().push(path);
        } else if is_original(path) {
            originals.push(path);
        } else if let Some(lineage) = made.get(path.as_path()) {
            versions
                .entry(lineage.root_original_path.as_path())
                .or_default()
                .push((path, lineage.created_at));
        } else {
            external.push(path);
        }
    }
    for list in versions.values_mut() {
        list.sort_by(|(a, made_a), (b, made_b)| made_a.cmp(made_b).then_with(|| a.cmp(b)));
    }

    let mut ordered: Vec<PathBuf> = Vec::with_capacity(images.len());
    if alone {
        // Its own order, with each version moved up to its original.
        for path in images {
            let follows = made
                .get(path.as_path())
                .is_some_and(|lineage| shown.contains(lineage.root_original_path.as_path()));
            if follows && !is_original(path) {
                continue;
            }
            ordered.push(path.clone());
            if is_original(path) {
                let list = versions.get(path.as_path()).into_iter().flatten();
                ordered.extend(list.map(|(path, _)| (*path).clone()));
            }
        }
        return BenchView {
            items: originals.len().max(1),
            ordered,
            cues,
        };
    }
    let missing = versions.keys().filter(|root| !shown.contains(*root));
    let mut groups: Vec<&Path> = originals.iter().copied().chain(missing.copied()).collect();
    groups.sort_by_cached_key(|path| {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        (name.to_lowercase(), path.to_path_buf())
    });
    let mut items = groups.len() + external.len();
    for root in groups {
        if shown.contains(root) {
            ordered.push(root.to_path_buf());
        }
        let list = versions.get(root).into_iter().flatten();
        ordered.extend(list.map(|(path, _)| (*path).clone()));
    }
    external.sort();
    ordered.extend(external.into_iter().cloned());
    for paths in in_named.into_values() {
        items += paths.iter().filter(|path| is_original(path)).count().max(1);
        ordered.extend(paths.into_iter().cloned());
    }
    BenchView {
        ordered,
        cues,
        items,
    }
}

/// One workspace on the Edit Bench overview (D66).
#[derive(Debug, PartialEq)]
pub(super) struct Cover {
    /// Its first original, else its first image.
    pub path: PathBuf,
    /// Which of the given workspaces.
    pub workspace: usize,
    pub count: usize,
}

/// One cover per workspace in `workspaces` that holds any of `images`, in the
/// order of `workspaces`; images in no workspace come back as they were.
pub(super) fn workspace_covers(
    images: &[PathBuf],
    workspaces: &[PathBuf],
) -> (Vec<Cover>, Vec<PathBuf>) {
    let index: HashMap<&Path, usize> = workspaces
        .iter()
        .enumerate()
        .map(|(at, path)| (path.as_path(), at))
        .collect();
    let mut found: Vec<Option<Cover>> = workspaces.iter().map(|_| None).collect();
    let mut rest = Vec::new();
    for path in images {
        let Some(at) = path
            .ancestors()
            .skip(1)
            .find_map(|dir| index.get(dir).copied())
        else {
            rest.push(path.clone());
            continue;
        };
        let original = path.starts_with(workspaces[at].join("originals"));
        let cover = found[at].get_or_insert_with(|| Cover {
            path: path.clone(),
            workspace: at,
            count: 0,
        });
        cover.count += 1;
        let cover_original = cover.path.starts_with(workspaces[at].join("originals"));
        if original && (!cover_original || *path < cover.path) {
            cover.path = path.clone();
        }
    }
    (found.into_iter().flatten().collect(), rest)
}

/// What a cover on the overview says.
pub(super) fn cover_cue(name: &str, count: usize) -> Cue {
    let images = if count == 1 { "image" } else { "images" };
    cue(
        name.to_string(),
        format!("{count} {images} · Double-click or press Enter to open it on its Table"),
        false,
    )
}

/// What an edit put on the bench.
pub(crate) struct BenchEdit {
    /// Where it was started from.
    pub from: ViewScope,
    pub bench: Workbench,
    pub created: Vec<PathBuf>,
    /// The originals it moved to the bench.
    pub moved: Vec<Sent>,
    /// For an edit that took a while: show its result only if this image is
    /// still the one in view.
    pub follow: Option<PathBuf>,
    /// An added edit (D67): its original and itself, to open in Compare.
    pub compare: Option<(PathBuf, PathBuf)>,
}

impl SharprWindow {
    /// The view an edit starts from, to return to.
    pub(crate) fn browse_scope(&self) -> ViewScope {
        self.imp().state.borrow().scope.clone()
    }

    /// Whether the view may move to `bench` for an edit started in `from`:
    /// only while nothing else has taken the user's attention since.
    fn may_show_edit(&self, from: &ViewScope, bench: &Workbench) -> bool {
        let here = self.browse_scope();
        self.browse_live()
            && self.crop_session().is_none()
            && self.mask_session().is_none()
            && self.edit_session().is_none()
            && !self.imp().crop_preparing.get()
            && !text_input_has_focus(self.upcast_ref())
            && (&here == from || here == ViewScope::Workbench(bench.id))
    }

    /// The originals in `moved` are on the bench now: Table cards follow
    /// them, and other views let them go.
    fn originals_moved(&self, moved: &[Sent]) {
        for sent in moved {
            self.table_file_renamed(&sent.original, &sent.placed);
        }
    }

    /// A failed edit whose originals could not go back: the view and Table
    /// follow them to the bench.
    pub(crate) fn originals_stuck_on_bench(&self, moved: &[Sent]) {
        if moved.is_empty() {
            return;
        }
        self.originals_moved(moved);
        let gone: Vec<PathBuf> = moved.iter().map(|sent| sent.original.clone()).collect();
        self.drop_paths_from_view(&gone);
        self.refresh_workbench_after_job();
    }

    /// Opens `bench` with `path` selected. An open bench that already holds
    /// `path` stays open, so an edit inside one Workbench does not leave the
    /// Edit Bench it was started on.
    fn show_on_bench(&self, bench: Workbench, path: PathBuf) {
        self.show_on_bench_then(bench, path, |_| {});
    }

    fn show_on_bench_then(
        &self,
        bench: Workbench,
        path: PathBuf,
        then: impl FnOnce(&Self) + 'static,
    ) {
        let open = self
            .selected_workbench()
            .filter(|open| path.starts_with(&open.folder.path));
        let stays = open.is_some();
        if stays && !self.bench_chip_shows(&path) {
            self.clear_bench_chip();
        }
        self.open_workbench(open.unwrap_or(bench), stays, move |win| {
            win.select_path(&path);
            then(win);
        });
    }

    /// An edit has moved its original to the bench and is still running:
    /// shows it there, if the user is still where they started it.
    pub(crate) fn begin_bench_edit(&self, from: &ViewScope, bench: &Workbench, moved: &Sent) {
        self.originals_moved(std::slice::from_ref(moved));
        if self.may_show_edit(from, bench) {
            self.show_on_bench(bench.clone(), moved.placed.clone());
        } else {
            self.drop_paths_from_view(std::slice::from_ref(&moved.original));
        }
        self.destination_changed();
        self.refresh_workbenches();
    }

    /// An edit that had moved its original failed or was cancelled, and the
    /// original is back home: so are its cards, rows and the user.
    pub(crate) fn abandon_bench_edit(&self, from: &ViewScope, sent: &Sent) {
        self.table_file_renamed(&sent.placed, &sent.original);
        let viewed = self.imp_viewer().and_then(|viewer| viewer.current_path());
        let watching = viewed.as_deref() == Some(sent.placed.as_path());
        self.drop_paths_from_view(std::slice::from_ref(&sent.placed));
        self.show_new_files(vec![sent.original.clone()], |_| {});
        self.refresh_workbench_after_job();
        if watching {
            self.return_from_bench(from);
        }
    }

    /// An edit is done: shows its result on the bench, or, if the user has
    /// moved on, leaves them there with Open. `receipt` says what was made.
    pub(crate) fn finish_bench_edit(&self, edit: BenchEdit, receipt: Receipt) {
        let BenchEdit {
            from,
            bench,
            created,
            moved,
            follow,
            compare,
        } = edit;
        let workspace = bench.clone();
        self.originals_moved(&moved);
        receipt.set_timeout(12);
        let result = created
            .first()
            .cloned()
            .or_else(|| compare.as_ref().map(|(_, edit)| edit.clone()))
            .or_else(|| moved.first().map(|sent| sent.placed.clone()));
        let viewed = self.imp_viewer().and_then(|viewer| viewer.current_path());
        let shown = result.filter(|_| {
            (follow.is_none() || follow == viewed) && self.may_show_edit(&from, &bench)
        });
        // Added from the workspace's own Table, and that one is still open.
        let on_table = from == ViewScope::Table
            && self.table_for_action().is_some()
            && self
                .table_browse_scope()
                .and_then(|scope| self.opened_workbench(&scope))
                .is_some_and(|open| open.id == bench.id);
        let compare = compare.filter(|_| shown.is_some() || on_table);
        if let Some(path) = created
            .first()
            .filter(|_| shown.is_none() && !receipt.has_action())
            .cloned()
        {
            let weak = self.downgrade();
            let bench = bench.clone();
            receipt.add_action("Open", Some(ReceiptKey::Open), move || {
                if let Some(win) = weak.upgrade().filter(|win| win.browse_live()) {
                    win.show_on_bench(bench.clone(), path.clone());
                }
            });
        }
        let left: Vec<PathBuf> = moved.iter().map(|sent| sent.original.clone()).collect();
        if !created.is_empty() || !moved.is_empty() {
            let weak = self.downgrade();
            let undo = RefCell::new(Some((from, created, moved, workspace)));
            receipt.add_action("Undo", Some(ReceiptKey::Undo), move || {
                if let (Some(win), Some((from, created, moved, workspace))) =
                    (weak.upgrade(), undo.take())
                {
                    win.undo_bench_edit(from, created, moved, workspace);
                }
            });
        }
        let Some(path) = shown else {
            if let Some((original, edit)) = compare {
                self.know_added_edit(&bench, &original, &edit);
                self.table_files_arrived(vec![edit.clone()]);
                self.compare_added(original, edit, HeldReceipt::new(self, receipt));
            } else {
                self.add_receipt(receipt);
            }
            self.drop_paths_from_view(&left);
            self.refresh_workbench_after_job();
            return;
        };
        self.destination_changed();
        self.refresh_workbenches();
        if let Some((original, edit)) = compare {
            // Dropped with this callback, and so shown, if the workspace
            // cannot open or the user goes elsewhere first.
            let undo = HeldReceipt::new(self, receipt);
            self.show_on_bench_then(bench, path, move |win| {
                if win.browse_live() {
                    win.compare_added(original, edit, undo);
                }
            });
        } else {
            self.show_on_bench(bench, path);
            self.add_receipt(receipt);
        }
    }

    /// Notes a fresh edit's original before the workspace is read again, so
    /// Compare over its Table can offer "Use This Edit…" at once.
    fn know_added_edit(&self, bench: &Workbench, original: &Path, edit: &Path) {
        let mut known = self.imp().workbenches.lineage_map.borrow_mut();
        let root = known.get(original).map_or_else(
            || original.to_path_buf(),
            |made| made.root_original_path.clone(),
        );
        known.entry(edit.to_path_buf()).or_insert(EditLineage {
            output_path: edit.to_path_buf(),
            parent_path: original.to_path_buf(),
            root_original_path: root,
            workbench_id: bench.id,
            op_label: "External edit".into(),
            created_at: i64::MAX,
        });
    }

    /// Opens an added edit beside its original in Compare; `undo` waits until
    /// Compare closes, and shows at once if it does not open.
    fn compare_added(&self, original: PathBuf, edit: PathBuf, undo: HeldReceipt) {
        self.enter_compare_mode(vec![original, edit]);
        if self.browse_scope() == ViewScope::Compare {
            let earlier = self.imp().workbenches.after_compare.replace(Some(undo));
            drop(earlier);
        }
    }

    /// Takes an edit back: what it made goes to the trash, the original it
    /// moved goes home, and the user returns to where they started it.
    fn undo_bench_edit(
        &self,
        from: ViewScope,
        created: Vec<PathBuf>,
        moved: Vec<Sent>,
        workspace: Workbench,
    ) {
        let created = self.without_pending(created);
        if created.is_empty() {
            self.undo_bench_moves(from, moved, workspace);
            return;
        }
        let total = created.len();
        self.queue_file_job(
            Job::Trash(created),
            "Undoing the edit…".into(),
            move |win, report| {
                let trashed: Vec<PathBuf> =
                    report.done.iter().map(|(path, _)| path.clone()).collect();
                win.table_file_presence(&trashed, false);
                win.drop_paths_from_view(&trashed);
                if let Some((path, error)) = report.failed.first() {
                    win.add_receipt(Receipt::new(&format!(
                        "Could not move “{}” to the trash: {error}",
                        path.file_name().unwrap_or_default().to_string_lossy()
                    )));
                } else if moved.is_empty() {
                    win.refresh_workbench_after_job();
                    win.add_receipt(win.trash_receipt(
                        &format!(
                            "Undone. Moved {} to the trash",
                            crate::ui::copies_dialog::images_text(total)
                        ),
                        trashed,
                    ));
                }
                win.undo_bench_moves(from, moved, workspace);
            },
        );
    }

    /// Takes `moved` home again, and the user back to `from` if they are
    /// still on the bench.
    fn undo_bench_moves(&self, from: ViewScope, moved: Vec<Sent>, workspace: Workbench) {
        if moved.is_empty() {
            // The original never moved (another drive): only the user goes
            // back, and a workspace the edit left empty goes (D66).
            crate::workbench::prune_workspace(&self.workbench_scope(), &workspace);
            self.refresh_workbenches();
            self.return_from_bench(&from);
            return;
        }
        self.undo_send_to_work_then(moved, move |win| {
            crate::workbench::prune_workspace(&win.workbench_scope(), &workspace);
            win.return_from_bench(&from);
        });
    }

    /// Back from the bench to `from`, as it was left.
    pub(crate) fn return_from_bench(&self, from: &ViewScope) {
        let here = self.current_place();
        let Some(place) = Place::of(from).filter(|place| here.as_ref() != Some(place)) else {
            return;
        };
        if matches!(here, Some(Place::Workbench(_))) && self.browse_live() {
            self.return_to_place(&place);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn each_workspace_gets_one_cover_its_original_first() {
        let root = Path::new("/p/Sharpr Edits");
        let a = root.join("a");
        let b = root.join("b");
        let empty = root.join("c");
        let files = vec![
            a.join("cropped/a.png"),
            a.join("originals/a.png"),
            b.join("upscaled/b.png"),
            root.join("originals/old.png"),
        ];
        let (covers, rest) = workspace_covers(&files, &[a.clone(), b.clone(), empty]);
        assert_eq!(
            covers,
            vec![
                Cover {
                    path: a.join("originals/a.png"),
                    workspace: 0,
                    count: 2
                },
                Cover {
                    path: b.join("upscaled/b.png"),
                    workspace: 1,
                    count: 1
                },
            ]
        );
        assert_eq!(rest, vec![root.join("originals/old.png")]);
    }

    use super::*;

    fn origin(path: &str) -> WorkbenchOrigin {
        WorkbenchOrigin {
            workbench_id: 1,
            original_path: "/Lib/Wallpapers/lake.jpg".into(),
            origin_folder: "/Lib/Wallpapers".into(),
            original_fingerprint: "fp".into(),
            relative_path: path.into(),
            retired_at: None,
            status: "in_work".into(),
        }
    }

    fn lineage(output: &str, parent: &str, root: &str, op: &str, at: i64) -> EditLineage {
        EditLineage {
            output_path: output.into(),
            parent_path: parent.into(),
            root_original_path: root.into(),
            workbench_id: 1,
            op_label: op.into(),
            created_at: at,
        }
    }

    fn paths(list: &[&str]) -> Vec<PathBuf> {
        list.iter().map(PathBuf::from).collect()
    }

    const LAKE: &str = "/Lib/Work/originals/lake.jpg";
    const CROP: &str = "/Lib/Work/cropped/lake-crop.png";
    const UP: &str = "/Lib/Work/upscaled/lake-up.png";

    #[test]
    fn the_edit_bench_groups_versions_then_external_then_named_workbenches() {
        let external = "/Lib/Work/custom/stray.png";
        let old = "/Lib/Work/VALVE/originals/valve.jpg";
        let old_draft = "/Lib/Work/VALVE/draft.png";
        let view = arrange_bench(
            &paths(&[old, old_draft, external, UP, LAKE, CROP]),
            Path::new("/Lib/Work"),
            &paths(&["/Lib/Work/VALVE"]),
            &[origin("originals/lake.jpg")],
            &[
                lineage(CROP, LAKE, LAKE, "Crop", 10),
                lineage(UP, CROP, LAKE, "Upscale", 20),
            ],
        );
        assert_eq!(
            view.ordered,
            paths(&[LAKE, CROP, UP, external, old, old_draft])
        );
        assert_eq!(view.items, 3, "two originals and one external file");
        let label = |path: &str| view.cues[Path::new(path)].label.as_str();
        assert_eq!(label(LAKE), "Original");
        assert_eq!(label(CROP), "Crop");
        assert_eq!(label(UP), "Upscale · from Crop");
        assert_eq!(label(external), "custom · External");
        assert_eq!(label(old), "Original");
        assert_eq!(label(old_draft), "VALVE");
        let warned: Vec<_> = view.cues.iter().filter(|(_, cue)| cue.warning).collect();
        assert_eq!(warned.len(), 1, "only the external file needs sorting out");
    }

    #[test]
    fn a_version_whose_original_stayed_on_another_drive_is_still_one_item() {
        let view = arrange_bench(
            &paths(&[CROP]),
            Path::new("/Lib/Work"),
            &[],
            &[],
            &[lineage(
                CROP,
                "/Other/lake.jpg",
                "/Other/lake.jpg",
                "Crop",
                1,
            )],
        );
        assert_eq!(view.ordered, paths(&[CROP]));
        assert_eq!(view.items, 1);
        assert_eq!(view.cues[Path::new(CROP)].label, "Crop");
    }

    #[test]
    fn a_named_workbench_alone_keeps_its_order_and_flags_nothing() {
        let files = paths(&[
            "/Lib/Work/VALVE/b.png",
            "/Lib/Work/VALVE/originals/a.jpg",
            "/Lib/Work/VALVE/z.png",
        ]);
        let bench = Path::new("/Lib/Work/VALVE");
        let named = paths(&["/Lib/Work/VALVE"]);
        let view = arrange_bench(&files, bench, &named, &[], &[]);
        assert_eq!(view.ordered, files);
        assert_eq!(view.cues.len(), 1);
        let made = lineage(
            "/Lib/Work/VALVE/z.png",
            "/Lib/Work/VALVE/originals/a.jpg",
            "/Lib/Work/VALVE/originals/a.jpg",
            "Crop",
            1,
        );
        let view = arrange_bench(&files, bench, &named, &[], &[made]);
        assert_eq!(view.ordered, files, "already after its original");
        assert_eq!(view.cues[&files[2]].label, "Crop");
    }
}
