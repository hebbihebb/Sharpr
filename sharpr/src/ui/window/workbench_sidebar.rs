//! Edit Bench sidebar section, unified subfolder/version view, and Send/Copy Home flows (D65).
use std::collections::{HashMap, HashSet};

use super::bench_edit::{arrange_bench, cover_cue, workspace_covers, BenchView};
use super::*;
use crate::library_index::{EditLineage, WorkbenchOrigin};
use crate::workbench::{self, Destination, Listing, Workbench};

#[derive(Default)]
pub(super) struct Controller {
    /// The Edit Bench (its folder is the Work folder), once there is one.
    edit_bench: RefCell<Option<Listing>>,
    /// Originals and unassigned files on it: the sidebar row's number.
    items: Cell<usize>,
    /// Named Workbenches from before D65. Each keeps its own origins, links
    /// and Table layout, and opens from its chip on the Edit Bench.
    rows: RefCell<Vec<Listing>>,
    links: RefCell<HashMap<PathBuf, i64>>,
    opened: RefCell<Option<Workbench>>,
    /// The Edit Bench subfolder shown alone (`None` = All).
    active_subfolder: RefCell<Option<String>>,
    /// The subfolder to show when the Edit Bench opens next.
    wanted_subfolder: RefCell<Option<String>>,
    /// The Edit Bench's direct subfolders, one chip each.
    subfolders: RefCell<Vec<String>>,
    /// The Edit Bench overview's covers, each opening its workspace (D66).
    pub(super) covers: RefCell<HashMap<PathBuf, Workbench>>,
    /// Every image of the open bench in group order, before its chip filters.
    pub(super) all_paths: RefCell<Vec<PathBuf>>,
    /// Images in the open bench's folders that its view leaves out: those a
    /// cover stands for, and the old Work folder's other benches (D66).
    /// They have not just arrived when the folders are listed again.
    unlisted: RefCell<HashSet<PathBuf>>,
    /// Structural lineage rows for the open Edit Bench (`output_path -> EditLineage`).
    pub(super) lineage_map: RefCell<HashMap<PathBuf, EditLineage>>,
    /// Staged origin records (`bench_original_path -> WorkbenchOrigin`).
    origin_map: RefCell<HashMap<PathBuf, WorkbenchOrigin>>,
    refresh_running: Cell<bool>,
    refresh_again: Cell<bool>,
    pub(super) open_generation: Cell<u64>,
    pub(super) open_pending: Cell<bool>,
    picker_pending: Cell<bool>,
    /// The Edit Bench section's quiet line: what an empty Edit Bench is for,
    /// or why it could not be read (D58/D65).
    hint: RefCell<Option<gtk4::Label>>,
    /// A Workbench whose folders could not be read, and why: its view says
    /// so instead of looking empty.
    pub(super) open_error: RefCell<Option<(i64, String)>>,
    /// The notice of an edit that opened in Compare, with its Undo: shown
    /// once Compare closes, since it would cover Compare's own buttons.
    pub(super) after_compare: RefCell<Option<super::bench_edit::HeldReceipt>>,
}

pub(super) fn select_scope(list: &gtk4::ListBox, scope: &ViewScope) {
    let ViewScope::Workbench(id) = scope else {
        list.unselect_all();
        return;
    };
    let name = format!("workbench-{id}");
    let mut child = list.first_child();
    while let Some(widget) = child {
        if widget.widget_name() == name || widget.widget_name() == "edit-bench-row" {
            list.select_row(widget.downcast_ref::<gtk4::ListBoxRow>());
            return;
        }
        child = widget.next_sibling();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WorkPathKind {
    Ordinary,
    LooseInWork,
    InWorkbench(i64),
}

fn classify_work_path<'a>(
    path: &Path,
    work_root: &Path,
    edit_bench: Option<&Workbench>,
    named: impl IntoIterator<Item = &'a Workbench>,
) -> WorkPathKind {
    let Ok(relative) = path.strip_prefix(work_root) else {
        return WorkPathKind::Ordinary;
    };
    if relative.components().count() < 2 {
        return WorkPathKind::LooseInWork;
    }
    named
        .into_iter()
        .find(|bench| {
            bench.folder.path.parent() == Some(work_root) && path.starts_with(&bench.folder.path)
        })
        .or(edit_bench)
        .map_or(WorkPathKind::LooseInWork, |bench| {
            WorkPathKind::InWorkbench(bench.id)
        })
}

impl SharprWindow {
    pub(crate) fn work_path_kind(&self, path: &Path) -> WorkPathKind {
        let work = &self.imp().workbenches;
        let (legacy, root) = {
            let state = self.imp().state.borrow();
            (state.legacy_work_root.clone(), state.work_root.clone())
        };
        if let Some(legacy) = legacy.filter(|legacy| *legacy != root && path.starts_with(legacy)) {
            // The old Work folder (D66): what is in its folders stays on its
            // benches, read where it is.
            let kind = classify_work_path(path, &legacy, None, work.opened.borrow().iter());
            let deep = path
                .strip_prefix(&legacy)
                .is_ok_and(|rest| rest.components().count() >= 2);
            return match kind {
                WorkPathKind::LooseInWork if deep => WorkPathKind::InWorkbench(0),
                kind => kind,
            };
        }
        let edit_bench = work.edit_bench.borrow();
        classify_work_path(
            path,
            &self.imp().state.borrow().work_root,
            edit_bench.as_ref().map(|row| &row.workbench),
            work.rows
                .borrow()
                .iter()
                .map(|row| &row.workbench)
                .chain(work.opened.borrow().iter()),
        )
    }

    /// Whether `path` is on the Edit Bench itself, not in a named Workbench.
    pub(crate) fn is_path_in_edit_bench(&self, path: &Path) -> bool {
        matches!(self.work_path_kind(path), WorkPathKind::InWorkbench(id) if self.is_edit_bench_id(id))
    }

    /// Whether `path` can go on the Edit Bench: any image not already in it.
    pub(crate) fn can_send_to_bench(&self, path: &Path) -> bool {
        !matches!(self.work_path_kind(path), WorkPathKind::InWorkbench(_))
    }

    /// The menu label that brings `path` home: a copy from the Edit Bench,
    /// the image itself from a named Workbench.
    pub(crate) fn home_label(&self, path: &Path) -> &'static str {
        if self.is_path_in_edit_bench(path) {
            "Copy Winner Home…"
        } else {
            "Send Home…"
        }
    }

    /// What `bench` is called: `Edit Bench`, or a named Workbench's folder.
    pub(crate) fn bench_label(&self, bench: &Workbench) -> String {
        let state = self.imp().state.borrow();
        if bench.folder.path == state.work_root {
            crate::workbench::EDIT_BENCH.to_string()
        } else if state.legacy_work_root.as_ref() == Some(&bench.folder.path) {
            LEGACY_BENCH.to_string()
        } else {
            workbench_name(bench).to_string()
        }
    }

    /// What the listed or open Workbench `id` is called.
    pub(crate) fn workbench_label(&self, id: i64) -> String {
        self.known_workbench(id).map_or_else(
            || crate::workbench::EDIT_BENCH.to_string(),
            |bench| self.bench_label(&bench),
        )
    }

    pub(crate) fn edit_bench_workbench(&self) -> Option<Workbench> {
        self.imp()
            .workbenches
            .edit_bench
            .borrow()
            .as_ref()
            .map(|l| l.workbench.clone())
    }

    pub(super) fn is_edit_bench_id(&self, id: i64) -> bool {
        self.imp()
            .workbenches
            .edit_bench
            .borrow()
            .as_ref()
            .is_some_and(|l| l.workbench.id == id)
    }

    pub(super) fn active_edit_bench_subfolder(&self) -> Option<String> {
        self.imp().workbenches.active_subfolder.borrow().clone()
    }

    /// Shows the open bench, with only `subfolder` unless it is `None`.
    fn open_bench_chip(&self, subfolder: Option<String>) {
        if self.selected_workbench().is_some() {
            self.set_edit_bench_subfolder(subfolder);
        } else if let Some(bench) = self.edit_bench_workbench() {
            self.imp().workbenches.wanted_subfolder.replace(subfolder);
            self.open_workbench(bench, false, |_| {});
        }
    }

    /// The bench's chips: All, one per subfolder, and + for another.
    fn show_bench_chips(&self) {
        let Some(filmstrip) = self.imp().filmstrip.borrow().clone() else {
            return;
        };
        if self.selected_workbench().is_none() {
            return;
        }
        let work = &self.imp().workbenches;
        let active = work.active_subfolder.borrow().clone();
        let (choose, add) = (self.downgrade(), self.downgrade());
        filmstrip.set_bench_subfolders(
            &work.subfolders.borrow(),
            active.as_deref(),
            move |subfolder| {
                if let Some(win) = choose.upgrade() {
                    win.open_bench_chip(subfolder);
                }
            },
            move || {
                if let Some(win) = add.upgrade() {
                    if let Some(bench) = win.selected_workbench() {
                        win.present_workbench_subfolder(bench);
                    }
                }
            },
        );
    }

    /// The open bench's images its chip lets through.
    fn visible_bench_paths(&self) -> Vec<PathBuf> {
        let work = &self.imp().workbenches;
        work.all_paths
            .borrow()
            .iter()
            .filter(|path| self.bench_chip_shows(path))
            .cloned()
            .collect()
    }

    /// Whether the open bench's chip lets `path` through.
    pub(super) fn bench_chip_shows(&self, path: &Path) -> bool {
        let work = &self.imp().workbenches;
        let active = work.active_subfolder.borrow();
        active.as_ref().is_none_or(|name| {
            work.opened
                .borrow()
                .as_ref()
                .is_some_and(|bench| path.starts_with(bench.folder.path.join(name)))
        })
    }

    /// Shows the whole bench from the next time it is listed.
    pub(super) fn clear_bench_chip(&self) {
        self.imp().workbenches.active_subfolder.replace(None);
    }

    /// Whether the Edit Bench's overview of workspaces is open (D66).
    pub(super) fn edit_bench_overview_open(&self) -> bool {
        self.selected_workbench()
            .is_some_and(|bench| self.is_edit_bench_id(bench.id))
    }

    /// Files that just appeared in the open workspace: each gets its label,
    /// and a new folder its chip, without listing it again.
    pub(super) fn note_bench_arrivals(&self, paths: &[PathBuf]) {
        let Some(open) = self.imp().workbenches.opened.borrow().clone() else {
            return;
        };
        let work = &self.imp().workbenches;
        let folder = &open.folder.path;
        let mut new_folder = false;
        {
            let mut all = work.all_paths.borrow_mut();
            let mut subfolders = work.subfolders.borrow_mut();
            for path in paths {
                if !all.contains(path) {
                    all.push(path.clone());
                }
                let subfolder = path
                    .parent()
                    .and_then(|parent| parent.strip_prefix(folder).ok())
                    .and_then(|parent| parent.components().next())
                    .and_then(|part| part.as_os_str().to_str());
                if let Some(name) = subfolder.filter(|name| !subfolders.iter().any(|s| s == name)) {
                    subfolders.push(name.to_string());
                    new_folder = true;
                }
            }
        }
        let mut named: Vec<PathBuf> = work
            .rows
            .borrow()
            .iter()
            .map(|row| row.workbench.folder.path.clone())
            .collect();
        if !named.contains(folder) {
            named.push(folder.clone());
        }
        let origins: Vec<_> = work.origin_map.borrow().values().cloned().collect();
        let lineages: Vec<_> = work.lineage_map.borrow().values().cloned().collect();
        let view = arrange_bench(
            &work.all_paths.borrow(),
            folder,
            &named,
            &origins,
            &lineages,
        );
        if let Some(filmstrip) = self.imp().filmstrip.borrow().as_ref() {
            filmstrip.set_bench_cues(view.cues);
        }
        if new_folder {
            self.show_bench_chips();
        }
    }

    /// Whether the open bench already knows `path` but its chip hides it.
    /// The open bench's images its chip hides; empty with no chip.
    pub(super) fn bench_chip_hidden_paths(&self) -> std::collections::HashSet<PathBuf> {
        let work = &self.imp().workbenches;
        if work.active_subfolder.borrow().is_none() {
            return Default::default();
        }
        work.all_paths
            .borrow()
            .iter()
            .filter(|path| !self.bench_chip_shows(path))
            .cloned()
            .collect()
    }

    /// Takes out of `listed`, the open bench's images on disk, those its view
    /// leaves out on purpose. `true` if the overview's covers no longer match
    /// the disk: an image a cover counts, or the cover itself, is gone.
    pub(super) fn settle_bench_listing(&self, listed: &mut Vec<PathBuf>) -> bool {
        let work = &self.imp().workbenches;
        let unlisted = work.unlisted.borrow();
        let stale = self.edit_bench_overview_open() && {
            let on_disk: HashSet<&PathBuf> = listed.iter().collect();
            // The old Work folder's covers are not under this bench.
            let root = self.workbench_scope().root;
            let covers = work.covers.borrow();
            unlisted
                .iter()
                .chain(covers.keys().filter(|path| path.starts_with(&root)))
                .filter(|path| !workbench::reconcile::is_unfinished_name(path))
                .any(|path| !on_disk.contains(path))
        };
        listed.retain(|path| !unlisted.contains(path));
        stale
    }

    /// `paths` left the view, so no chip brings them back.
    pub(super) fn forget_bench_paths(&self, paths: &[PathBuf]) {
        let mut all = self.imp().workbenches.all_paths.borrow_mut();
        if !all.is_empty() {
            all.retain(|path| !paths.contains(path));
        }
    }

    pub(super) fn clear_edit_bench_ui(&self) {
        self.imp().workbenches.active_subfolder.replace(None);
        if let Some(filmstrip) = self.imp().filmstrip.borrow().as_ref() {
            filmstrip.clear_bench_ui();
        }
    }

    pub(crate) fn can_assign_bench_original(&self, path: &Path) -> bool {
        let Some(open) = self.selected_workbench() else {
            return false;
        };
        let work = &self.imp().workbenches;
        let origins = work.origin_map.borrow();
        self.is_path_in_edit_bench(path)
            && self.is_edit_bench_id(open.id)
            && !origins.is_empty()
            && !origins.contains_key(path)
            && !path.starts_with(open.folder.path.join("originals"))
            && !work.lineage_map.borrow().contains_key(path)
    }

    pub(crate) fn can_return_bench_original(&self, path: &Path) -> bool {
        self.working_bench().is_some() && self.resolve_bench_origin_for_path(path).is_some()
    }

    fn resolve_bench_origin_for_path(&self, path: &Path) -> Option<(PathBuf, WorkbenchOrigin)> {
        let work = &self.imp().workbenches;
        let origins = work.origin_map.borrow();
        if let Some(origin) = origins.get(path) {
            return Some((path.to_path_buf(), origin.clone()));
        }
        let lineage = work.lineage_map.borrow();
        if let Some(lin) = lineage.get(path) {
            if let Some(origin) = origins.get(&lin.root_original_path) {
                return Some((lin.root_original_path.clone(), origin.clone()));
            }
        }
        None
    }

    pub(crate) fn image_workbench(&self, path: &Path, allow_current: bool) -> Option<i64> {
        if let WorkPathKind::InWorkbench(id) = self.work_path_kind(path) {
            return (allow_current
                || self.imp().state.borrow().scope != ViewScope::Workbench(id)
                || self.browse_has_search())
            .then_some(id);
        }
        self.imp()
            .viewer
            .borrow()
            .as_ref()
            .filter(|viewer| viewer.current_path().as_deref() == Some(path))
            .and_then(|viewer| viewer.linked_workbench_id())
            .or_else(|| {
                self.imp()
                    .filmstrip
                    .borrow()
                    .as_ref()
                    .and_then(|strip| strip.search_workbench_link(path))
            })
            .or_else(|| self.imp().workbenches.links.borrow().get(path).copied())
    }

    /// The named Workbench whose folder is `path`. The Work folder itself
    /// opens as a folder: it can hold ordinary images beside the Edit Bench.
    pub(super) fn workbench_at_folder(&self, path: &Path) -> Option<Workbench> {
        self.imp()
            .workbenches
            .rows
            .borrow()
            .iter()
            .find(|row| row.workbench.folder.path == path)
            .map(|row| row.workbench.clone())
    }

    /// The listed or open Workbench `id`.
    pub(super) fn known_workbench(&self, id: i64) -> Option<Workbench> {
        let work = &self.imp().workbenches;
        let edit_bench = work.edit_bench.borrow();
        if let Some(eb) = edit_bench.as_ref().filter(|row| row.workbench.id == id) {
            return Some(eb.workbench.clone());
        }
        let rows = work.rows.borrow();
        let opened = work.opened.borrow();
        rows.iter()
            .map(|row| &row.workbench)
            .chain(opened.iter())
            .find(|wb| wb.id == id)
            .cloned()
    }

    /// The Edit Bench, then the named Workbenches, for Go To.
    pub(super) fn listed_workbenches(&self) -> Vec<Workbench> {
        let work = &self.imp().workbenches;
        let (edit_bench, rows) = (work.edit_bench.borrow(), work.rows.borrow());
        edit_bench
            .iter()
            .chain(rows.iter())
            .map(|row| row.workbench.clone())
            .collect()
    }

    pub(crate) fn workbench_scope(&self) -> workbench::Scope {
        let state = self.imp().state.borrow();
        workbench::Scope {
            root: state.work_root.clone(),
            legacy: state.legacy_work_root.clone(),
            library_roots: state.settings.library_roots(),
            disabled: state.disabled_folders.clone(),
        }
    }

    pub(super) fn setup_workbench_sidebar(&self, sidebar: &SidebarPane) {
        self.setup_comfy_actions();
        let weak = self.downgrade();
        self.imp()
            .state
            .borrow()
            .settings
            .connect_workbench_root_changed(move || {
                let weak = weak.clone();
                glib::idle_add_local_once(move || {
                    let Some(win) = weak.upgrade() else { return };
                    {
                        let mut state = win.imp().state.borrow_mut();
                        let root = state.settings.workbench_root();
                        if state.work_root == root {
                            return;
                        }
                        state.work_root = root;
                        state.legacy_work_root = state.settings.legacy_work_root();
                    }
                    win.imp().workbenches.links.borrow_mut().clear();
                    win.refresh_workbenches();
                });
            });
        let section = &sidebar.imp().workbench_box;
        let list = &sidebar.imp().workbench_list;
        list.add_css_class("navigation-sidebar");
        list.set_activate_on_single_click(true);
        list.set_selection_mode(gtk4::SelectionMode::Single);
        // A single row names itself; a heading over it would only repeat it.
        section.set_margin_top(8);
        section.append(list);
        let hint = crate::ui::sidebar::sidebar_hint();
        section.append(&hint);
        self.imp().workbenches.hint.replace(Some(hint));
        let weak = self.downgrade();
        list.connect_row_activated(move |_, row| {
            let Some(win) = weak.upgrade() else { return };
            if file_actions_blocked(win.upcast_ref()) {
                return;
            }
            if let Some(eb) = win.edit_bench_workbench() {
                win.open_workbench(eb, false, |_| {});
                row.grab_focus();
                return;
            }
            win.ensure_and_open_edit_bench();
            row.grab_focus();
        });
        for (name, apply) in [
            (
                "workbench-table",
                Self::open_workbench_table as fn(&Self, Workbench),
            ),
            ("workbench-subfolder", Self::present_workbench_subfolder),
            ("workbench-compare", Self::compare_workbench),
        ] {
            let action = gio::SimpleAction::new(name, Some(glib::VariantTy::INT64));
            let weak = self.downgrade();
            action.connect_activate(move |_, param| {
                let (Some(win), Some(id)) = (weak.upgrade(), param.and_then(|p| p.get::<i64>()))
                else {
                    return;
                };
                if !win.browse_live() {
                    return;
                }
                if let Some(bench) = win.known_workbench(id) {
                    apply(&win, bench);
                }
            });
            self.add_action(&action);
        }

        let action = gio::SimpleAction::new("send-to-work", None);
        let weak = self.downgrade();
        action.connect_activate(move |_, _| {
            if let Some(win) = weak.upgrade() {
                win.request_send_to_work();
            }
        });
        self.add_action(&action);

        let send_home_action = gio::SimpleAction::new("send-home", None);
        let weak = self.downgrade();
        send_home_action.connect_activate(move |_, _| {
            if let Some(win) = weak.upgrade() {
                win.request_send_home();
            }
        });
        self.add_action(&send_home_action);

        let open_linked =
            gio::SimpleAction::new("open-linked-workbench", Some(&i64::static_variant_type()));
        let weak = self.downgrade();
        open_linked.connect_activate(move |_, param| {
            let Some(win) = weak.upgrade() else { return };
            if let Some(id) = param.and_then(|v| v.get::<i64>()) {
                win.open_workbench_by_id(id);
            }
        });
        self.add_action(&open_linked);

        let shortcuts = gtk4::ShortcutController::new();

        shortcuts.set_name(Some("sharpr-work"));
        shortcuts.set_scope(gtk4::ShortcutScope::Managed);
        shortcuts.add_shortcut(gtk4::Shortcut::new(
            gtk4::ShortcutTrigger::parse_string("<Control><Shift>w"),
            Some(gtk4::CallbackAction::new(|widget, _| {
                let Some(win) = widget.downcast_ref::<SharprWindow>() else {
                    return glib::Propagation::Proceed;
                };
                if !win.browse_shortcut_allowed() {
                    return glib::Propagation::Proceed;
                }
                win.request_send_to_work();
                glib::Propagation::Stop
            })),
        ));
        shortcuts.add_shortcut(gtk4::Shortcut::new(
            gtk4::ShortcutTrigger::parse_string("<Control><Shift>p"),
            Some(gtk4::CallbackAction::new(|widget, _| {
                let Some(win) = widget.downcast_ref::<SharprWindow>() else {
                    return glib::Propagation::Proceed;
                };
                if !win.browse_shortcut_allowed() {
                    return glib::Propagation::Proceed;
                }
                win.request_send_home();
                glib::Propagation::Stop
            })),
        ));
        shortcuts.add_shortcut(gtk4::Shortcut::new(
            gtk4::ShortcutTrigger::parse_string("<Control><Shift>o"),
            Some(gtk4::CallbackAction::new(|widget, _| {
                let Some(win) = widget.downcast_ref::<SharprWindow>() else {
                    return glib::Propagation::Proceed;
                };
                if !win.browse_shortcut_allowed() {
                    return glib::Propagation::Proceed;
                }
                // A receipt naming a Workbench opens that one first.
                if win.activate_receipt_key(crate::ui::receipt::ReceiptKey::Open) {
                    return glib::Propagation::Stop;
                }
                let path = win
                    .imp()
                    .filmstrip
                    .borrow()
                    .as_ref()
                    .and_then(FilmstripPane::selected_single_path);
                if let Some(id) = path
                    .as_deref()
                    .and_then(|path| win.image_workbench(path, false))
                {
                    win.open_workbench_by_id(id);
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            })),
        ));
        self.add_controller(shortcuts);
    }

    fn open_workbench_table(&self, bench: Workbench) {
        // The whole bench, so its saved layout: not one chip's part of it.
        self.clear_bench_chip();
        self.open_workbench(bench, false, |win| {
            win.enter_table(Some(Default::default()))
        });
    }

    fn compare_workbench(&self, bench: Workbench) {
        self.clear_bench_chip();
        self.open_workbench(bench, false, |win| {
            let state = win.imp().state.borrow();
            let paths = (0..state.library.image_count())
                .filter_map(|i| state.library.entry_at(i))
                .map(|entry| entry.path())
                .collect::<Vec<_>>();
            drop(state);
            if paths.len() >= 2 {
                win.enter_compare_mode(paths);
            }
        });
    }

    pub(super) fn selected_workbench(&self) -> Option<Workbench> {
        let scope = self.imp().state.borrow().scope.clone();
        self.opened_workbench(&scope)
    }

    /// The Workbench open in Browse, or the one the Table was entered from.
    fn working_bench(&self) -> Option<Workbench> {
        self.selected_workbench()
            .or_else(|| self.opened_workbench(&self.table_browse_scope()?))
    }

    /// Whether Compare may offer `path` in its original's place (D67): only
    /// an image recorded as made from an original. Nothing is guessed from
    /// names here, as plain Send Home may.
    pub(super) fn can_use_edit(&self, path: &Path) -> bool {
        if !matches!(self.work_path_kind(path), WorkPathKind::InWorkbench(_)) {
            return false;
        }
        let control = &self.imp().workbenches;
        let known = control.lineage_map.borrow();
        let Some(root) = known.get(path).map(|made| &made.root_original_path) else {
            return false;
        };
        // An original on another drive never moved in, so it has no origin.
        root != path
            && (control.origin_map.borrow().contains_key(root)
                || !matches!(self.work_path_kind(root), WorkPathKind::InWorkbench(_)))
    }

    /// The opened Workbench `scope` names. Table Mode covers the window's
    /// own scope, so it passes the one it was entered from.
    pub(super) fn opened_workbench(&self, scope: &ViewScope) -> Option<Workbench> {
        let &ViewScope::Workbench(id) = scope else {
            return None;
        };
        self.imp()
            .workbenches
            .opened
            .borrow()
            .as_ref()
            .filter(|work| work.id == id)
            .cloned()
    }

    pub(super) fn workbench_index(
        &self,
    ) -> Result<Arc<crate::library_index::LibraryIndex>, String> {
        let state = self.imp().state.borrow();
        if state.bucket_migration_pending {
            return Err("Wait for Sharpr to finish preparing the library".into());
        }
        if let Some(error) = &state.bucket_migration_error {
            return Err(format!("Workbenches are unavailable. {error}"));
        }
        state
            .library_index
            .clone()
            .ok_or_else(|| "The library database is unavailable".into())
    }

    /// The Edit Bench section's quiet line: what an empty Edit Bench is for,
    /// or why it could not be read (D58/D65).
    fn show_work_hint(&self, problem: Option<&str>, empty: bool) {
        let Some(hint) = self.imp().workbenches.hint.borrow().clone() else {
            return;
        };
        match problem {
            Some(problem) => {
                hint.set_text(&format!("Edit Bench could not be read · {problem}"));
                hint.add_css_class("error");
                hint.set_visible(true);
            }
            None => {
                hint.remove_css_class("error");
                hint.set_text("Crop, export or upscale an image to start");
                hint.set_visible(empty);
            }
        }
    }

    #[cfg_attr(not(test), allow(dead_code))] // The GTK tests read it.
    pub(crate) fn work_hint(&self) -> Option<(String, bool)> {
        self.imp()
            .workbenches
            .hint
            .borrow()
            .as_ref()
            .filter(|hint| hint.is_visible())
            .map(|hint| (hint.text().to_string(), hint.has_css_class("error")))
    }

    pub(crate) fn refresh_workbenches(&self) {
        let index = match self.workbench_index() {
            Ok(index) => index,
            Err(error) => {
                self.show_work_hint(Some(&error), false);
                return;
            }
        };
        let control = &self.imp().workbenches;
        if control.refresh_running.replace(true) {
            control.refresh_again.set(true);
            return;
        }
        let scope = self.workbench_scope();
        let expected = scope.clone();
        let weak = self.downgrade();
        workbench_worker(
            move || {
                let found = workbench::discover_edit_bench(&index, &scope)?;
                let listings = workbench::discover(&index, &scope)?;
                let named: Vec<PathBuf> = listings
                    .iter()
                    .map(|row| row.workbench.folder.path.clone())
                    .collect();
                let (edit_bench, active_items) = match found {
                    Some((workbench, images)) => {
                        let (origins, lineages) = bench_records(&index, &workbench)?;
                        let view = arrange_bench(&images, &scope.root, &named, &origins, &lineages);
                        let count = images.len();
                        (Some(Listing { workbench, count }), view.items)
                    }
                    None => (None, 0),
                };
                let mut links: HashMap<PathBuf, i64> =
                    if edit_bench.is_none() && listings.is_empty() {
                        Default::default()
                    } else {
                        let valid_ids: HashSet<i64> = edit_bench
                            .iter()
                            .chain(listings.iter())
                            .map(|row| row.workbench.id)
                            .collect();
                        index
                            .workbench_records(&scope.root)
                            .map_err(|error| error.to_string())?
                            .links
                            .into_iter()
                            .filter(|link| valid_ids.contains(&link.workbench_id))
                            .map(|link| (link.sent_home_path, link.workbench_id))
                            .collect()
                    };
                // Images sent home from the old Work folder keep their link (D66).
                if let Some(legacy) = scope.legacy_scope() {
                    if let Ok(records) = index.workbench_records(&legacy.root) {
                        let known: HashSet<i64> =
                            records.workbenches.iter().map(|bench| bench.id).collect();
                        links.extend(
                            records
                                .links
                                .into_iter()
                                .filter(|link| known.contains(&link.workbench_id))
                                .map(|link| (link.sent_home_path, link.workbench_id)),
                        );
                    }
                }
                Ok((edit_bench, active_items, listings, links))
            },
            move |result| {
                let Some(win) = weak.upgrade() else { return };
                let control = &win.imp().workbenches;
                control.refresh_running.set(false);
                if win.workbench_scope() == expected {
                    match result {
                        Ok((edit_bench, active_items, listings, links)) => {
                            let is_empty = active_items == 0
                                && edit_bench.as_ref().is_none_or(|eb| eb.count == 0);
                            win.show_work_hint(None, is_empty);
                            control.links.replace(links);
                            win.render_workbenches(edit_bench, active_items, listings);
                        }
                        Err(error) => win.show_work_hint(Some(&error), false),
                    }
                }
                if control.refresh_again.replace(false) {
                    win.refresh_workbenches();
                }
            },
        );
    }

    fn render_workbenches(
        &self,
        edit_bench: Option<Listing>,
        active_items: usize,
        listings: Vec<Listing>,
    ) {
        let Some(sidebar) = self.imp().sidebar.borrow().clone() else {
            return;
        };
        let list = &sidebar.imp().workbench_list;
        let unchanged = *self.imp().workbenches.edit_bench.borrow() == edit_bench
            && self.imp().workbenches.items.get() == active_items
            && *self.imp().workbenches.rows.borrow() == listings
            && list.first_child().is_some();
        if unchanged {
            return;
        }
        let root = sidebar.root();
        let had_focus = root
            .as_ref()
            .and_then(|root| root.focus())
            .is_some_and(|focus| focus.is_ancestor(list));
        if had_focus {
            if let Some(root) = &root {
                root.set_focus(None::<&gtk4::Widget>);
            }
        }
        while let Some(child) = list.first_child() {
            crate::ui::sidebar::detach_row_menu(&child);
            list.remove(&child);
        }

        // One row (D65). Named Workbenches open from their chips on it.
        let label = gtk4::Label::new(Some("Edit Bench"));
        label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        label.set_xalign(0.0);
        label.set_hexpand(true);
        label.set_width_chars(1);
        let count = gtk4::Label::new(Some(&active_items.to_string()));
        count.set_visible(active_items > 0);
        count.add_css_class("caption");
        count.add_css_class("dim-label");
        count.set_margin_start(4);
        let glyph = gtk4::Image::from_icon_name("sharpr-workbench-symbolic");
        glyph.set_pixel_size(14);
        let content = gtk4::Box::new(gtk4::Orientation::Horizontal, 5);
        content.set_margin_start(2);
        content.set_margin_end(6);
        content.set_margin_top(2);
        content.set_margin_bottom(2);
        content.append(&crate::ui::sidebar::disclosure_slot());
        content.append(&glyph);
        content.append(&label);
        content.append(&count);

        let bench_id = edit_bench.as_ref().map(|eb| eb.workbench.id);
        let total_images = edit_bench.as_ref().map_or(0, |eb| eb.count);
        if let Some(id) = bench_id {
            let target = id.to_variant();
            let table = gtk4::Button::from_icon_name("sharpr-table-symbolic");
            table.add_css_class("flat");
            table.add_css_class("sharpr-row-table");
            table.set_focusable(false);
            table.set_focus_on_click(false);
            table.set_valign(gtk4::Align::Center);
            table.set_tooltip_text(Some("Open a workspace on Table (Alt+T)"));
            table.update_property(&[gtk4::accessible::Property::Label(
                "Open a workspace on Table",
            )]);
            table.set_action_name(Some("win.workbench-table"));
            table.set_action_target_value(Some(&target));
            content.append(&table);
        }

        let row = gtk4::ListBoxRow::builder()
            .child(&content)
            .tooltip_text(format!(
                "{active_items} {} on the Edit Bench",
                if active_items == 1 { "image" } else { "images" }
            ))
            .build();
        transfer::install_drop(&row, transfer::Target::Work(bench_id.unwrap_or(0)));
        row.set_widget_name(
            &bench_id
                .map(|id| format!("workbench-{id}"))
                .unwrap_or_else(|| "edit-bench-row".to_string()),
        );

        if let Some(ref eb) = edit_bench {
            let target = eb.workbench.id.to_variant();
            let menu = gio::Menu::new();
            let item = gio::MenuItem::new(Some("Open on Table"), None);
            item.set_action_and_target_value(Some("win.workbench-table"), Some(&target));
            item.set_attribute_value("accel", Some(&"<Alt>t".to_variant()));
            menu.append_item(&item);
            crate::ui::sidebar::append_target(
                &menu,
                "Add Subfolder…",
                "win.workbench-subfolder",
                &target,
            );
            if total_images >= 2 {
                crate::ui::sidebar::append_target(
                    &menu,
                    &format!("Compare Edit Bench ({total_images})"),
                    "win.workbench-compare",
                    &target,
                );
            }
            crate::ui::sidebar::append_target(
                &menu,
                "Show in File Manager",
                "win.reveal-folder",
                &eb.workbench.folder.path.to_string_lossy().to_variant(),
            );
            let popover = gtk4::PopoverMenu::from_model(Some(&menu));
            popover.set_has_arrow(false);
            popover.set_parent(&row);
            popover.set_position(gtk4::PositionType::Right);
            unsafe {
                row.set_data("sidebar-menu", popover);
            }
            let right_click = gtk4::GestureClick::new();
            right_click.set_button(3);
            let weak_row = row.downgrade();
            right_click.connect_pressed(move |gesture, _, x, y| {
                if weak_row
                    .upgrade()
                    .is_some_and(|row| crate::ui::sidebar::popup_row_menu(&row, x, y))
                {
                    gesture.set_state(gtk4::EventSequenceState::Claimed);
                }
            });
            row.add_controller(right_click);
        }
        list.append(&row);

        let scope = self.imp().state.borrow().scope.clone();
        let selected = self.selected_workbench();
        self.imp()
            .workbenches
            .edit_bench
            .replace(edit_bench.clone());
        self.imp().workbenches.items.set(active_items);
        self.imp().workbenches.rows.replace(listings.clone());

        if let Some(selected) = selected {
            let matching = edit_bench
                .iter()
                .chain(listings.iter())
                .map(|row| &row.workbench)
                .find(|workbench| workbench.id == selected.id);
            let legacy_open = {
                let state = self.imp().state.borrow();
                state.legacy_work_root.as_ref().is_some_and(|legacy| {
                    *legacy != state.work_root && selected.folder.path.starts_with(legacy)
                })
            };
            if let Some(current) = matching {
                if current.folder != selected.folder {
                    self.open_workbench(current.clone(), true, |_| {});
                }
            } else if legacy_open && selected.folder.path.is_dir() {
                // A bench in the old Work folder is not in the Edit Bench's
                // listing; it stays open while its folder is there (D66).
            } else {
                self.imp().workbenches.opened.replace(None);
                load_virtual_async(&self.app_state(), &[]);
                self.present_browse_paths(None);
            }
        }
        self.sync_location_bar();
        select_scope(list, &scope);
        if had_focus {
            if let Some(row) = list.selected_row() {
                row.grab_focus();
            }
        }
    }

    /// Opens a workspace on its own Table board (D66): where Edit lands, and
    /// what opening a workspace from the Edit Bench does.
    pub(crate) fn open_workspace_on_table(&self, workspace: Workbench) {
        self.open_workbench(workspace, false, |win| {
            win.enter_table(Some(HashSet::new()));
        });
    }

    pub(super) fn ensure_and_open_edit_bench(&self) {
        let Ok(index) = self.workbench_index().inspect_err(|error| {
            self.add_receipt(crate::ui::receipt::Receipt::new(error));
        }) else {
            return;
        };
        let scope = self.workbench_scope();
        let expected = scope.clone();
        let weak = self.downgrade();
        workbench_worker(
            move || workbench::ensure_edit_bench(&index, &scope),
            move |result| {
                let Some(win) = weak.upgrade() else { return };
                if win.workbench_scope() != expected {
                    return;
                }
                match result {
                    Ok(eb) => {
                        win.refresh_workbenches();
                        win.open_workbench(eb, false, |_| {});
                    }
                    Err(error) => win.choose_work_folder(Vec::new(), error),
                }
            },
        );
    }

    pub(super) fn set_edit_bench_subfolder(&self, subfolder: Option<String>) {
        self.imp().workbenches.active_subfolder.replace(subfolder);
        self.apply_edit_bench_filter();
    }

    fn apply_edit_bench_filter(&self) {
        let state = self.app_state();
        let (viewed, selected) = {
            let st = state.borrow();
            (
                st.library.selected_entry().map(|entry| entry.path()),
                st.selection.snapshot(&st.library),
            )
        };
        load_virtual_async(&state, &self.visible_bench_paths());
        {
            let mut st = state.borrow_mut();
            let AppState {
                ref library,
                ref mut selection,
                ..
            } = *st;
            selection.restore_snapshot(library, &selected);
        }
        self.show_bench_chips();
        self.present_browse_paths(viewed.as_deref());
        self.sync_location_bar();
    }

    pub(super) fn open_workbench(
        &self,
        workbench: Workbench,
        preserve_selection: bool,
        after: impl FnOnce(&Self) + 'static,
    ) {
        let control = &self.imp().workbenches;
        let generation = control.open_generation.get().wrapping_add(1);
        control.open_generation.set(generation);
        control.open_pending.set(true);
        control.open_error.replace(None);
        let bench_id = workbench.id;
        let scope = ViewScope::Workbench(workbench.id);
        let switching_bench = self.imp().state.borrow().scope != scope;
        let wanted = control.wanted_subfolder.take();
        if switching_bench {
            control.active_subfolder.replace(wanted);
        }
        self.retire_other_table_source(&scope);
        self.leaving(&scope);
        let preferred = preserve_selection
            .then(|| {
                self.app_state()
                    .borrow()
                    .library
                    .selected_entry()
                    .map(|entry| entry.path())
            })
            .flatten();
        let _ = self.bump_thumbnail_generation("workbench.open");
        self.complete_thumbnail_ops();
        self.clear_inline_search(true);
        {
            let state = self.app_state();
            let mut state = state.borrow_mut();
            state.scope = scope.clone();
            if !preserve_selection {
                state.selection.reset_for_scope_change();
            }
        }
        if !preserve_selection {
            load_virtual_async(&self.app_state(), &[]);
            self.present_browse_paths(None);
            if let Some(filmstrip) = self.imp().filmstrip.borrow().as_ref() {
                filmstrip.refresh_multi_selection_visuals();
            }
        }
        control.opened.replace(Some(workbench.clone()));
        if let Some(sidebar) = self.imp().sidebar.borrow().as_ref() {
            apply_scope_to_sidebar(&scope, sidebar);
        }
        if let Some(stack) = self.imp().content_stack.borrow().as_ref() {
            stack.set_visible_child_name("viewer");
        }
        let work_scope = self.workbench_scope();
        let expected = work_scope.clone();
        let index = self.imp().state.borrow().library_index.clone();
        let wb_for_worker = workbench.clone();
        let weak = self.downgrade();
        workbench_worker(
            move || {
                let images = workbench::images(&work_scope, &wb_for_worker)?;
                let index = index.ok_or("The library database is unavailable")?;
                let own_scope = work_scope.at(&wb_for_worker.folder.path);
                let listed = workbench::discover(&index, &own_scope)?;
                let named: Vec<PathBuf> = listed
                    .iter()
                    .map(|row| row.workbench.folder.path.clone())
                    .collect();
                let (origins, lineages) = bench_records(&index, &wb_for_worker)?;
                let bench = &wb_for_worker.folder.path;
                if *bench == work_scope.root {
                    let (view, subfolders, covers) = edit_bench_overview(
                        &index,
                        &work_scope,
                        &images,
                        listed,
                        &origins,
                        &lineages,
                    )?;
                    let unlisted = left_out(&images, &view);
                    return Ok((view, subfolders, origins, lineages, covers, unlisted));
                }
                let subfolders = workbench::bench_subfolders(&work_scope, &wb_for_worker)?
                    .into_iter()
                    .filter(|name| !named.iter().any(|other| *other == bench.join(name)))
                    .collect();
                // The old Work folder's flat bench shows only its own images:
                // each of its Workbenches has a cover of its own (D66).
                let shown: Vec<PathBuf> = images
                    .iter()
                    .filter(|path| {
                        !named
                            .iter()
                            .any(|other| other != bench && path.starts_with(other))
                    })
                    .cloned()
                    .collect();
                let view = arrange_bench(&shown, bench, &named, &origins, &lineages);
                let unlisted = left_out(&images, &view);
                let covers = HashMap::new();
                Ok((view, subfolders, origins, lineages, covers, unlisted))
            },
            move |result| {
                let Some(win) = weak.upgrade() else { return };
                if win.imp().workbenches.open_generation.get() != generation {
                    return;
                }
                win.imp().workbenches.open_pending.set(false);
                if win.imp().state.borrow().scope != scope || win.workbench_scope() != expected {
                    return;
                }
                let read = result.is_ok();
                let (view, subfolders, origins, lineages, covers, unlisted) = result
                    .unwrap_or_else(|error| {
                        let control = &win.imp().workbenches;
                        control.open_error.replace(Some((bench_id, error.clone())));
                        win.add_receipt(crate::ui::receipt::Receipt::new(&format!(
                            "Could not open {}. {error}",
                            win.bench_label(&workbench)
                        )));
                        Default::default()
                    });
                let BenchView { ordered, cues, .. } = view;
                let control = &win.imp().workbenches;
                // The shown subfolder may be gone from disk.
                let gone = control
                    .active_subfolder
                    .borrow()
                    .as_ref()
                    .is_some_and(|active| !subfolders.contains(active));
                if gone {
                    control.active_subfolder.replace(None);
                }
                control.subfolders.replace(subfolders);
                control.covers.replace(covers);
                control.unlisted.replace(unlisted);
                control.all_paths.replace(ordered);
                control.origin_map.replace(
                    origins
                        .into_iter()
                        .map(|origin| (workbench.folder.path.join(&origin.relative_path), origin))
                        .collect(),
                );
                control.lineage_map.replace(
                    lineages
                        .into_iter()
                        .map(|lineage| (lineage.output_path.clone(), lineage))
                        .collect(),
                );
                let visible_paths = win.visible_bench_paths();
                if let Some(filmstrip) = win.imp().filmstrip.borrow().as_ref() {
                    filmstrip.set_bench_cues(cues);
                }
                win.show_bench_chips();

                let saved_selection = preserve_selection.then(|| {
                    let st = win.app_state();
                    let st = st.borrow();
                    st.selection.snapshot(&st.library)
                });
                load_virtual_async(&win.app_state(), &visible_paths);
                if let Some(snap) = saved_selection {
                    let st = win.app_state();
                    let mut st = st.borrow_mut();
                    let AppState {
                        ref library,
                        ref mut selection,
                        ..
                    } = *st;
                    selection.restore_snapshot(library, &snap);
                }
                let returning = win.returning_preview();
                win.present_browse_paths(returning.or(preferred).as_deref());
                if read {
                    win.place_opened(&scope);
                    win.place_settled(&scope, false);
                } else {
                    win.place_failed(&scope);
                }
                win.schedule_view_look(root_watch::VIEW_AFTER_ROWS, true);
                after(&win);
            },
        );
    }

    pub(super) fn refresh_open_workbench(&self) {
        if let Some(workbench) = self.selected_workbench() {
            // Undo removes a workspace it emptied (D66): show the Edit Bench
            // instead of an error about a folder that is meant to be gone.
            let removed = !self.is_edit_bench_id(workbench.id)
                && workbench.folder.path.parent() == Some(self.workbench_scope().root.as_path())
                && !workbench.folder.path.exists();
            if !removed {
                self.open_workbench(workbench, true, |_| {});
                return;
            }
            // Later, so an Undo that takes the user back where they started
            // goes first; only a view still on the removed workspace moves.
            let weak = self.downgrade();
            glib::idle_add_local_once(move || {
                let Some(win) = weak.upgrade() else { return };
                let still_there = win
                    .selected_workbench()
                    .is_some_and(|open| open.id == workbench.id);
                if let Some(edit_bench) = win.edit_bench_workbench().filter(|_| still_there) {
                    win.open_workbench(edit_bench, false, |_| {});
                }
            });
        }
    }

    fn request_send_to_work(&self) {
        if !self.browse_shortcut_allowed() {
            return;
        }
        let paths = self
            .imp()
            .filmstrip
            .borrow()
            .as_ref()
            .map(FilmstripPane::selected_paths_for_action)
            .unwrap_or_default();
        self.request_send_paths(paths);
    }

    /// Sends `paths` to the Edit Bench, asking for a Work folder first if the
    /// configured one cannot be used.
    pub(crate) fn request_send_paths(&self, paths: Vec<PathBuf>) {
        self.send_to_bench(paths, None, true);
    }

    /// Edit (D66): moves each of `paths` into a fresh workspace of its own
    /// on the Edit Bench (or into the workspace `named`), then, when `open`
    /// (Edit itself, not a drop), opens it. Images already in a workspace
    /// stay where they are.
    pub(super) fn send_to_bench(&self, paths: Vec<PathBuf>, named: Option<Workbench>, open: bool) {
        if !self.browse_live() || paths.is_empty() {
            return;
        }
        if let Err(error) = self.workbench_index() {
            self.add_receipt(crate::ui::receipt::Receipt::new(&error));
            return;
        }
        let total = paths.len();
        let paths: Vec<PathBuf> = paths
            .into_iter()
            .filter(|path| self.can_send_to_bench(path))
            .collect();
        if paths.is_empty() {
            self.add_receipt(crate::ui::receipt::Receipt::new(if total == 1 {
                "This image is already in a workspace on the Edit Bench"
            } else {
                "These images are already in workspaces on the Edit Bench"
            }));
            return;
        }
        if paths.len() < total {
            self.add_receipt(crate::ui::receipt::Receipt::new(&format!(
                "{} already in a workspace and stay where they are",
                crate::ui::copies_dialog::images_text(total - paths.len())
            )));
        }
        let scope = self.workbench_scope();
        if let Err(error) = scope.validate() {
            self.choose_work_folder(paths, error);
            return;
        }
        let destination = named.map_or(Destination::NewPerImage, Destination::Existing);
        self.send_to_work_then(paths, scope, destination, open);
    }

    fn choose_work_folder(&self, paths: Vec<PathBuf>, reason: String) {
        let (sheet, content, buttons) = sheet(self, "work-folder", "Choose Edit Bench Folder");
        let explanation = gtk4::Label::new(Some(
            "The Edit Bench keeps its images in a folder of its own. Choose one inside an enabled local library folder.",
        ));
        explanation.set_wrap(true);
        explanation.set_xalign(0.0);
        content.append(&explanation);
        let error = gtk4::Label::new(Some(&reason));
        error.add_css_class("caption");
        error.set_xalign(0.0);
        error.set_wrap(true);
        content.append(&error);
        let choose = gtk4::Button::with_label("Choose Folder…");
        choose.add_css_class("suggested-action");
        buttons.append(&choose);
        let window = self.downgrade();
        let form = sheet.clone();
        choose.connect_clicked(move |choose| {
            let Some(parent) = window.upgrade() else {
                return;
            };
            // The native chooser sits over the window; the form stays mapped
            // behind it through Select or Cancel.
            let chooser = gtk4::FileDialog::builder()
                .title("Choose Edit Bench Folder")
                .modal(true)
                .build();
            let choose = choose.clone();
            let paths = paths.clone();
            let error = error.clone();
            let sheet = form.clone();
            let window = window.clone();
            chooser.select_folder(Some(&parent), None::<&gio::Cancellable>, move |result| {
                let (Some(win), Some(root)) =
                    (window.upgrade(), result.ok().and_then(|file| file.path()))
                else {
                    return;
                };
                if !sheet.is_open() {
                    return;
                }
                let mut scope = win.workbench_scope();
                let previous = scope.clone();
                scope.root = root;
                let expected = scope.clone();
                choose.set_sensitive(false);
                let weak = win.downgrade();
                let sheet = sheet.clone();
                workbench_worker(
                    move || scope.choose_root(),
                    move |result| {
                        choose.set_sensitive(true);
                        let Some(win) = weak.upgrade() else {
                            return;
                        };
                        if win.workbench_scope() != previous || !sheet.is_open() {
                            return;
                        }
                        match result.and_then(|()| {
                            let mut state = win.imp().state.borrow_mut();
                            state.settings.set_workbench_root(&expected.root)?;
                            state.work_root = expected.root.clone();
                            Ok(())
                        }) {
                            Ok(()) => {
                                sheet.close();
                                win.refresh_workbenches();
                                if paths.is_empty() {
                                    win.ensure_and_open_edit_bench();
                                } else {
                                    win.send_to_work_then(
                                        paths,
                                        expected,
                                        Destination::NewPerImage,
                                        true,
                                    );
                                }
                            }
                            Err(problem) => error.set_text(&problem),
                        }
                    },
                );
            });
        });
        sheet.present(&choose, Some(choose.upcast_ref()));
    }

    fn present_workbench_subfolder(&self, workbench: Workbench) {
        let (sheet, content, buttons) = sheet(self, "work-subfolder", "Add Subfolder");
        let entry = name_entry("Subfolder name");
        content.append(&entry);
        let create = gtk4::Button::with_label("Create");
        create.set_sensitive(false);
        create.add_css_class("suggested-action");
        buttons.append(&create);
        let error = name_error(&content);
        let validated = create.clone();
        entry.connect_changed(move |entry| validate_entry(entry, &error, &validated, true));
        let weak = self.downgrade();
        let form = sheet.clone();
        let field = entry.clone();
        create.connect_clicked(move |_| {
            let Some(win) = weak.upgrade() else {
                return;
            };
            let sheet = &form;
            let name = field.text();
            let Ok(name) = workbench::folder_name(name.as_str()) else {
                return;
            };
            sheet.close();
            win.add_workbench_subfolder(workbench.clone(), name.into());
        });
        sheet.present(&create, Some(entry.upcast_ref()));
    }

    pub(super) fn open_workbench_by_id(&self, id: i64) {
        if !self.browse_live() {
            return;
        }
        if let Some(workbench) = self.known_workbench(id) {
            self.open_workbench(workbench, false, |_| {});
            return;
        }
        let Ok(index) = self.workbench_index() else {
            return;
        };
        let ticket = self.browse_ticket();
        let weak = self.downgrade();
        workbench_worker(
            move || {
                index
                    .workbench_by_id(id)
                    .map_err(|e| e.to_string())?
                    .filter(|(_, available)| *available)
                    .map(|(wb, _)| wb)
                    .ok_or_else(|| "That Workbench is no longer available".into())
            },
            move |result| {
                let Some(win) = weak.upgrade() else { return };
                if !win.browse_reply_is_current(&ticket) {
                    return;
                }
                match result {
                    Ok(workbench) => win.open_workbench(workbench, false, |_| {}),
                    Err(error) => win.add_receipt(crate::ui::receipt::Receipt::new(&error)),
                }
            },
        );
    }

    fn request_send_home(&self) {
        if self.table_active() {
            self.request_table_send_home();
            return;
        }
        let paths = self
            .imp()
            .filmstrip
            .borrow()
            .as_ref()
            .map(FilmstripPane::selected_paths_for_action)
            .unwrap_or_default();
        self.request_send_home_paths(paths);
    }

    pub(crate) fn request_send_home_paths(&self, paths: Vec<PathBuf>) {
        self.request_send_home_as(paths, false, None);
    }

    /// Send Home for an edit chosen in Compare (D67), with the original's
    /// name already ticked.
    pub(super) fn request_use_edit(&self, edit: PathBuf) {
        // Shown again unless the edit does go home.
        let added = self.imp().workbenches.after_compare.take();
        self.request_send_home_as(vec![edit], true, added);
    }

    fn request_send_home_as(
        &self,
        paths: Vec<PathBuf>,
        original_name: bool,
        added: Option<super::bench_edit::HeldReceipt>,
    ) {
        let from_table = self.table_for_action().is_some();
        if !from_table && !self.browse_live() {
            return;
        }
        if !matches!(paths.as_slice(), [path] if matches!(self.work_path_kind(path), WorkPathKind::InWorkbench(_)))
        {
            self.add_receipt(crate::ui::receipt::Receipt::new(
                "Select one image on the Edit Bench to copy home",
            ));
            return;
        }
        let paths = self.without_pending(paths);
        let Some(winner) = paths.into_iter().next() else {
            return;
        };
        let index = match self.workbench_index() {
            Ok(index) => index,
            Err(error) => {
                self.add_receipt(crate::ui::receipt::Receipt::new(&error));
                return;
            }
        };
        let control = &self.imp().workbenches;
        if control.picker_pending.replace(true) {
            return;
        }
        let scope = self.workbench_scope();
        let expected = scope.clone();
        let ticket = self.browse_ticket();
        let weak = self.downgrade();
        workbench_worker(
            move || workbench::plan_send_home(&index, &scope, &winner),
            move |result| {
                let Some(win) = weak.upgrade() else { return };
                win.imp().workbenches.picker_pending.set(false);
                let matching_mode = if from_table {
                    win.table_for_action().is_some()
                } else {
                    win.browse_live()
                };
                if !matching_mode
                    || win.browse_ticket() != ticket
                    || win.workbench_scope() != expected
                {
                    return;
                }
                match result {
                    Ok(plan) => win.present_send_home_sheet(plan, expected, original_name, added),
                    Err(error) => win.add_receipt(crate::ui::receipt::Receipt::new(&error)),
                }
            },
        );
    }

    pub(crate) fn present_assign_original_sheet(&self, external_path: PathBuf) {
        let Some(wb) = self.selected_workbench() else {
            return;
        };
        let mut origins: Vec<PathBuf> = self
            .imp()
            .workbenches
            .origin_map
            .borrow()
            .keys()
            .cloned()
            .collect();
        origins.sort();
        if origins.is_empty() {
            self.add_receipt(crate::ui::receipt::Receipt::new(
                "No staged originals on the Edit Bench to link to",
            ));
            return;
        }
        let (sheet, content, buttons) = sheet(self, "assign-original", "Assign to Original");
        let note = gtk4::Label::builder()
            .label(format!(
                "Group “{}” under one original on the Edit Bench:",
                external_path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or_default()
            ))
            .xalign(0.0)
            .wrap(true)
            .build();
        note.add_css_class("caption");
        note.add_css_class("dim-label");
        content.append(&note);
        let labels: Vec<String> = origins
            .iter()
            .map(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or_default()
                    .to_string()
            })
            .collect();
        let str_refs: Vec<&str> = labels.iter().map(String::as_str).collect();
        let picker = gtk4::DropDown::from_strings(&str_refs);
        content.append(&picker);
        let assign = gtk4::Button::with_label("Assign");
        assign.add_css_class("suggested-action");
        buttons.append(&assign);
        let weak = self.downgrade();
        let form = sheet.clone();
        let wb_id = wb.id;
        let picker_submit = picker.clone();
        assign.connect_clicked(move |_| {
            let Some(win) = weak.upgrade() else { return };
            let Some(root_original) = origins.get(picker_submit.selected() as usize).cloned()
            else {
                return;
            };
            form.close();
            let Ok(index) = win.workbench_index() else {
                return;
            };
            let ext = external_path.clone();
            let weak_done = win.downgrade();
            workbench_worker(
                move || {
                    index
                        .assign_edit_lineage(&ext, &root_original, wb_id)
                        .map(|_| ())
                        .map_err(|e| e.to_string())
                },
                move |res| {
                    let Some(win) = weak_done.upgrade() else {
                        return;
                    };
                    match res {
                        Ok(()) => {
                            win.refresh_workbenches();
                            win.refresh_open_workbench();
                            win.add_receipt(crate::ui::receipt::Receipt::new(
                                "Assigned file to original on Edit Bench",
                            ));
                        }
                        Err(error) => {
                            win.add_receipt(crate::ui::receipt::Receipt::new(&error));
                        }
                    }
                },
            );
        });
        sheet.present(&assign, Some(picker.upcast_ref()));
    }

    pub(crate) fn request_return_original_for_path(&self, path: PathBuf) {
        let Some(wb) = self.selected_workbench() else {
            return;
        };
        let Some((root_bench_path, _origin)) = self.resolve_bench_origin_for_path(&path) else {
            self.add_receipt(crate::ui::receipt::Receipt::new(
                "This image has no recorded source folder to return to",
            ));
            return;
        };
        let origins = self.imp().workbenches.origin_map.borrow().clone();
        let drafts: Vec<PathBuf> = self
            .imp()
            .workbenches
            .lineage_map
            .borrow()
            .values()
            .filter(|lin| lin.root_original_path == root_bench_path)
            // Another image's original is never a draft of this one.
            .filter(|lin| !origins.contains_key(&lin.output_path))
            .map(|lin| lin.output_path.clone())
            .collect();
        self.return_original_and_discard_drafts(wb, root_bench_path, drafts);
    }

    fn present_send_home_sheet(
        &self,
        plan: workbench::SendHomePlan,
        scope: workbench::Scope,
        take_original_name: bool,
        added: Option<super::bench_edit::HeldReceipt>,
    ) {
        // The Edit Bench of D65 (an old Work folder) copies its winner home.
        let is_edit_bench = plan.workbench.folder.path == scope.root
            || scope.legacy.as_ref() == Some(&plan.workbench.folder.path);
        let title = if is_edit_bench {
            "Copy Winner Home"
        } else {
            "Send Home"
        };
        let (sheet, content, buttons) = sheet(self, SEND_HOME, title);
        let chosen_dest: Rc<RefCell<Option<PathBuf>>> =
            Rc::new(RefCell::new(plan.origin_folder.clone()));

        if is_edit_bench {
            let bench_note = gtk4::Label::builder()
                .label("The original and its other versions stay on the Edit Bench.")
                .xalign(0.0)
                .wrap(true)
                .build();
            bench_note.add_css_class("caption");
            bench_note.add_css_class("dim-label");
            content.append(&bench_note);
        }

        let name_label = gtk4::Label::builder().label("Filename").xalign(0.0).build();
        name_label.add_css_class("caption");
        name_label.add_css_class("dim-label");
        content.append(&name_label);

        let entry = name_entry("Filename");
        entry.set_text(&plan.suggested_filename);
        content.append(&entry);
        // On the Edit Bench the original has left its folder, so a copy can take
        // its name there when nothing else has; a named Workbench moves the
        // original into originals/ first.
        let free_name = || {
            let original = plan.original_path.as_deref()?;
            let name = workbench::original_filename(original, &plan.winner)?;
            let folder = plan.origin_folder.as_deref()?;
            (!folder.join(&name).exists()).then_some(name)
        };
        let (label, taken_name) = if is_edit_bench {
            ("Use the original's name", free_name())
        } else if plan.original_in_origin.is_none() && plan.original_in_work.is_some() {
            // Edit moved the original into the workspace (D66): the winner
            // can become the new original under its name.
            (
                "Make it the new original (use the original's name)",
                free_name(),
            )
        } else {
            (
                "Use the original's name (original kept in originals/)",
                plan.original_in_origin
                    .as_deref()
                    .filter(|_| plan.original_stamp.is_some())
                    .and_then(|original| workbench::original_filename(original, &plan.winner)),
            )
        };
        let original_name = gtk4::CheckButton::with_label(label);
        if let Some(name) = taken_name {
            content.append(&original_name);
            let custom_name = RefCell::new(entry.text());
            let entry = entry.clone();
            original_name.connect_toggled(move |check| {
                if check.is_active() {
                    custom_name.replace(entry.text());
                    entry.set_text(&name);
                } else {
                    entry.set_text(&custom_name.borrow());
                }
                entry.set_editable(!check.is_active());
            });
            original_name.set_active(take_original_name);
        }

        let dest_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        let dest_label = gtk4::Label::builder()
            .xalign(0.0)
            .ellipsize(gtk4::pango::EllipsizeMode::Middle)
            .hexpand(true)
            .build();
        dest_label.add_css_class("caption");
        match &plan.origin_folder {
            Some(folder) => dest_label.set_text(&format!("To {}", folder.display())),
            None => dest_label.set_text(
                plan.origin_note
                    .as_deref()
                    .unwrap_or("Choose a destination folder"),
            ),
        }
        dest_row.append(&dest_label);

        let choose_dest = gtk4::Button::with_label("Choose…");
        choose_dest.add_css_class("flat");
        if plan.origin_folder.is_none() {
            dest_row.append(&choose_dest);
        }
        content.append(&dest_row);

        if !is_edit_bench {
            if let Some(orig) = &plan.original_in_origin {
                let note = gtk4::Label::builder()
                    .label(format!(
                        "Moves original “{}” into originals/.",
                        orig.file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or_default()
                    ))
                    .xalign(0.0)
                    .wrap(true)
                    .build();
                note.add_css_class("caption");
                note.add_css_class("dim-label");
                content.append(&note);
            }
        }

        let keep_both = gtk4::CheckButton::with_label("Keep both");
        if !is_edit_bench {
            if let Some(earlier) = &plan.earlier_winner {
                let earlier_name = earlier
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or_default();
                let note = gtk4::Label::builder()
                    .label(format!(
                        "Moves earlier winner “{earlier_name}” back into the Workbench."
                    ))
                    .xalign(0.0)
                    .wrap(true)
                    .build();
                note.add_css_class("caption");
                note.add_css_class("dim-label");
                content.append(&note);
                content.append(&keep_both);
                let earlier_name = earlier_name.to_owned();
                keep_both.connect_toggled(move |check| {
                    note.set_text(&if check.is_active() {
                        format!("Keeps earlier winner “{earlier_name}” in this folder.")
                    } else {
                        format!("Moves earlier winner “{earlier_name}” back into the Workbench.")
                    });
                });
            }
        }

        let send = gtk4::Button::with_label(title);
        send.add_css_class("suggested-action");
        buttons.append(&send);
        let error = name_error(&content);

        let update_valid = {
            let entry = entry.clone();
            let error = error.clone();
            let send = send.clone();
            let chosen_dest = chosen_dest.clone();
            let dest_label = dest_label.clone();
            move || {
                let value = entry.text();
                let destination = chosen_dest.borrow();
                let full_path = destination.as_ref().map(|folder| folder.join(value.trim()));
                dest_label.set_tooltip_text(
                    full_path
                        .as_ref()
                        .map(|path| path.to_string_lossy())
                        .as_deref(),
                );
                let name_err = workbench::validate_send_home_filename(value.as_str()).err();
                let has_dest = chosen_dest.borrow().is_some();
                error.set_visible(name_err.is_some() && !value.is_empty());
                error.set_text(name_err.as_deref().unwrap_or_default());
                send.set_sensitive(name_err.is_none() && has_dest);
            }
        };
        update_valid();
        let on_change = update_valid.clone();
        entry.connect_changed(move |_| on_change());

        {
            let window = self.downgrade();
            let form = sheet.clone();
            let chosen_dest = chosen_dest.clone();
            let dest_label = dest_label.clone();
            let on_pick = update_valid.clone();
            let initial = scope.library_roots.first().cloned();
            choose_dest.connect_clicked(move |_| {
                let Some(parent) = window.upgrade() else {
                    return;
                };
                let dialog = gtk4::FileDialog::builder()
                    .title("Choose Destination Folder")
                    .modal(true)
                    .build();
                if let Some(root) = &initial {
                    dialog.set_initial_folder(Some(&gio::File::for_path(root)));
                }
                let chosen_dest = chosen_dest.clone();
                let dest_label = dest_label.clone();
                let on_pick = on_pick.clone();
                let form = form.clone();
                // The form stays mapped behind the native chooser.
                dialog.select_folder(Some(&parent), None::<&gio::Cancellable>, move |result| {
                    if !form.is_open() {
                        return;
                    }
                    if let Ok(Some(path)) = result.map(|f| f.path()) {
                        dest_label.set_text(&format!("To {}", path.display()));
                        *chosen_dest.borrow_mut() = Some(path);
                        on_pick();
                    }
                });
            });
        }

        let weak = self.downgrade();
        let form = sheet.clone();
        let field = entry.clone();
        let keep_both_btn = keep_both.clone();
        let chosen_dest_submit = chosen_dest.clone();
        let added = Rc::new(RefCell::new(added));
        let added_on_send = added.clone();
        send.connect_clicked(move |_| {
            let Some(win) = weak.upgrade() else {
                return;
            };
            let sheet = &form;
            if win.workbench_scope() != scope {
                sheet.close();
                return;
            }
            let Some(destination_folder) = chosen_dest_submit.borrow().clone() else {
                return;
            };
            let filename = field.text();
            let Ok(filename) = workbench::validate_send_home_filename(filename.as_str()) else {
                return;
            };
            let request = workbench::SendHomeRequest {
                scope: scope.clone(),
                workbench: plan.workbench.clone(),
                winner: plan.winner.clone(),
                destination_folder,
                filename: filename.to_string(),
                retire_original: plan.original_in_origin.clone(),
                original_in_work: plan.original_in_work.clone(),
                original_path: plan.original_path.clone(),
                earlier_winner: plan.earlier_winner.clone(),
                keep_both: keep_both_btn.is_active(),
                use_original_name: original_name.is_active(),
                original_stamp: plan.original_stamp,
            };
            let added = added_on_send.take();
            sheet.close();
            if is_edit_bench {
                win.copy_winner_home(request);
            } else {
                win.send_home_then(request, added);
            }
        });
        sheet.present_then(&send, Some(entry.upcast_ref()), move || drop(added.take()));
    }
}

/// Host name of the Copy Winner Home and Send Home sheet.
pub(crate) const SEND_HOME: &str = "send-home";

pub(super) fn workbench_name(workbench: &Workbench) -> &str {
    workbench
        .folder
        .path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
}

/// A Work form (Send to Work, Send Home, Add Subfolder, …) in the window's
/// in-window sheet host (D58): no separate window, the host's scrim, Tab
/// containment, Escape and focus return, and its one modal gate. Enter
/// presses the form's main button.
#[derive(Clone)]
pub(super) struct WorkSheet {
    window: glib::WeakRef<SharprWindow>,
    body: gtk4::Box,
    name: &'static str,
    title: String,
}

impl WorkSheet {
    /// Whether this form is the sheet on screen.
    pub(super) fn is_open(&self) -> bool {
        let card = self
            .window
            .upgrade()
            .and_then(|window| window.sheet_host())
            .and_then(|host| host.card());
        card.is_some_and(|card| self.body.parent().as_ref() == Some(card.upcast_ref()))
    }

    pub(super) fn close(&self) {
        if self.is_open() {
            if let Some(window) = self.window.upgrade() {
                window.close_sheet();
            }
        }
    }

    /// Opens the form. `default` is pressed by Enter; `focus` (or the first
    /// field) takes the keyboard.
    pub(super) fn present(&self, default: &gtk4::Button, focus: Option<&gtk4::Widget>) {
        self.present_then(default, focus, || {});
    }

    /// As `present`; `closed` runs once the form has closed, however it does.
    fn present_then(
        &self,
        default: &gtk4::Button,
        focus: Option<&gtk4::Widget>,
        closed: impl FnOnce() + 'static,
    ) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let mut sheet = crate::ui::sheet_host::Sheet::new(self.name, &self.title, &self.body);
        sheet.initial_focus = focus.cloned();
        sheet.default_button = Some(default.clone());
        sheet.on_closed = Some(Box::new(closed));
        window.present_sheet(sheet);
    }
}

/// A Work form's parts: the sheet, its content column, and its button row
/// (Cancel is already in it).
pub(super) fn sheet(
    parent: &SharprWindow,
    name: &'static str,
    title: &str,
) -> (WorkSheet, gtk4::Box, gtk4::Box) {
    let (body, content) = crate::ui::sheets::card(parent, title, 420);
    let (buttons, _, _) = crate::ui::sheets::footer(parent, "Cancel", None);
    body.append(&buttons);
    let sheet = WorkSheet {
        window: parent.downgrade(),
        body,
        name,
        title: title.to_string(),
    };
    (sheet, content, buttons)
}

/// The origins in `bench`, and the lineage of every version below its folder.
/// What the old Work folder's own flat bench is called on the overview.
pub(super) const LEGACY_BENCH: &str = "Edit Bench (before workspaces)";

/// The Edit Bench as its overview lists it (D66): images of an old flat
/// bench as before, then one cover per workspace, the old Work folder's last.
#[allow(clippy::type_complexity)]
fn edit_bench_overview(
    index: &LibraryIndex,
    scope: &workbench::Scope,
    images: &[PathBuf],
    listed: Vec<Listing>,
    origins: &[WorkbenchOrigin],
    lineages: &[EditLineage],
) -> Result<(BenchView, Vec<String>, HashMap<PathBuf, Workbench>), String> {
    let mut benches: Vec<Workbench> = listed.into_iter().map(|row| row.workbench).collect();
    let folders: Vec<PathBuf> = benches.iter().map(|b| b.folder.path.clone()).collect();
    let (mut covers, flat) = workspace_covers(images, &folders);
    // Newest first: a workspace's row is registered when it is made.
    covers.sort_by_key(|cover| std::cmp::Reverse(benches[cover.workspace].id));
    let mut view = arrange_bench(&flat, &scope.root, &[], origins, lineages);
    // The old Work folder is read, never moved (D66): its benches, and its
    // own flat bench as one more cover.
    if let Some(legacy) = scope.legacy_scope() {
        let old_benches: Vec<Workbench> = workbench::discover(index, &legacy)
            .unwrap_or_default()
            .into_iter()
            .map(|row| row.workbench)
            .collect();
        if let Ok(Some((old, old_images))) = workbench::discover_edit_bench(index, &legacy) {
            let mut old_folders: Vec<PathBuf> =
                old_benches.iter().map(|b| b.folder.path.clone()).collect();
            old_folders.push(old.folder.path.clone());
            let (old_covers, _) = workspace_covers(&old_images, &old_folders);
            let base = benches.len();
            benches.extend(old_benches);
            benches.push(old);
            covers.extend(old_covers.into_iter().map(|mut cover| {
                cover.workspace += base;
                cover
            }));
        }
    }
    let mut map = HashMap::new();
    for cover in covers {
        let bench = &benches[cover.workspace];
        let name = if scope.legacy.as_ref() == Some(&bench.folder.path) {
            LEGACY_BENCH
        } else {
            workbench_name(bench)
        };
        view.cues
            .insert(cover.path.clone(), cover_cue(name, cover.count));
        view.ordered.push(cover.path.clone());
        map.insert(cover.path, bench.clone());
    }
    let subfolders = workbench::edit_bench_subfolders(scope)?
        .into_iter()
        .filter(|name| !folders.iter().any(|folder| folder.ends_with(name)))
        .collect();
    Ok((view, subfolders, map))
}

/// The `images` on disk that `view` does not list.
fn left_out(images: &[PathBuf], view: &BenchView) -> HashSet<PathBuf> {
    let shown: HashSet<&PathBuf> = view.ordered.iter().collect();
    images
        .iter()
        .filter(|path| !shown.contains(path))
        .cloned()
        .collect()
}

fn bench_records(
    index: &LibraryIndex,
    bench: &Workbench,
) -> Result<(Vec<WorkbenchOrigin>, Vec<EditLineage>), String> {
    let text = |error: rusqlite::Error| error.to_string();
    Ok((
        index.workbench_origins(bench.id).map_err(text)?,
        index.edit_lineage_under(&bench.folder.path).map_err(text)?,
    ))
}

fn name_entry(placeholder: &str) -> gtk4::Entry {
    let entry = gtk4::Entry::builder()
        .placeholder_text(placeholder)
        .activates_default(true)
        .build();
    entry.update_property(&[gtk4::accessible::Property::Label(placeholder)]);
    entry
}

fn name_error(content: &gtk4::Box) -> gtk4::Label {
    let label = gtk4::Label::builder()
        .xalign(0.0)
        .wrap(true)
        .visible(false)
        .build();
    label.add_css_class("caption");
    label.add_css_class("error");
    content.append(&label);
    label
}

fn validate_entry(entry: &gtk4::Entry, error: &gtk4::Label, button: &gtk4::Button, required: bool) {
    let value = entry.text();
    let problem = required
        .then(|| workbench::folder_name(value.as_str()).err())
        .flatten();
    error.set_visible(problem.is_some() && !value.is_empty());
    error.set_text(problem.as_deref().unwrap_or_default());
    button.set_sensitive(problem.is_none());
}

fn workbench_worker<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
    done: impl FnOnce(Result<T, String>) + 'static,
) {
    let (tx, rx) = async_channel::bounded(1);
    std::thread::spawn(move || {
        let _ = tx.send_blocking(work());
    });
    glib::MainContext::default().spawn_local(async move {
        done(
            rx.recv()
                .await
                .unwrap_or_else(|_| Err("Workbench worker stopped".into())),
        );
    });
}

#[cfg(test)]
mod work_path_tests {
    use super::*;

    #[test]
    fn work_classification_requires_a_named_bench_and_component_boundary() {
        let bench = Workbench {
            id: 4,
            folder: workbench::Folder {
                path: "/Images/Work/Bench".into(),
                dev: 1,
                ino: 2,
                birth: String::new(),
            },
        };
        let kind =
            |path| classify_work_path(Path::new(path), Path::new("/Images/Work"), None, [&bench]);
        assert_eq!(kind("/Images/WorkOther/image.png"), WorkPathKind::Ordinary);
        assert_eq!(kind("/Images/Work/image.png"), WorkPathKind::LooseInWork);
        assert_eq!(kind("/Images/Work/Bench"), WorkPathKind::LooseInWork);
        assert_eq!(
            kind("/Images/Work/BenchOther/picture.png"),
            WorkPathKind::LooseInWork
        );
        assert_eq!(
            kind("/Images/Work/Bench/nested/picture.png"),
            WorkPathKind::InWorkbench(4)
        );
        // With an Edit Bench, every other subfolder is part of it, but not a
        // loose image beside them.
        let edit_bench = Workbench {
            id: 9,
            folder: workbench::Folder {
                path: "/Images/Work".into(),
                dev: 1,
                ino: 1,
                birth: String::new(),
            },
        };
        let kind = |path| {
            let work = Path::new("/Images/Work");
            classify_work_path(
                Path::new(path),
                work,
                Some(&edit_bench),
                [&edit_bench, &bench],
            )
        };
        assert_eq!(kind("/Images/Work/image.png"), WorkPathKind::LooseInWork);
        assert_eq!(
            kind("/Images/Work/cropped/image.png"),
            WorkPathKind::InWorkbench(9)
        );
        assert_eq!(
            kind("/Images/Work/Bench/picture.png"),
            WorkPathKind::InWorkbench(4)
        );
    }
}
