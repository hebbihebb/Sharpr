//! Edit Bench sidebar section, unified subfolder/version view, and Send/Copy Home flows (D65).
use std::collections::{HashMap, HashSet};

use super::*;
use crate::library_index::{EditLineage, WorkbenchOrigin};
use crate::model::browse::Cue;
use crate::workbench::{self, Destination, Listing, Workbench};

#[derive(Default)]
pub(super) struct Controller {
    /// Unified Edit Bench (`path == work_root`) if discovered/created.
    edit_bench: RefCell<Option<Listing>>,
    /// Active original roots (+ unassigned external files) for `Edit Bench (N)`.
    active_items_count: Cell<usize>,
    /// Legacy child Workbenches discovered under `work_root` (kept for links,
    /// Table Mode board identity, and backward compatibility).
    rows: RefCell<Vec<Listing>>,
    links: RefCell<HashMap<PathBuf, i64>>,
    opened: RefCell<Option<Workbench>>,
    /// Currently active subfolder filter chip inside the Edit Bench (`None` = All).
    active_subfolder: RefCell<Option<String>>,
    /// Available direct subfolders inside the open Edit Bench.
    subfolders: RefCell<Vec<String>>,
    /// Full grouped paths of the open Edit Bench before subfolder filtering.
    all_paths: RefCell<Vec<PathBuf>>,
    /// Structural lineage rows for the open Edit Bench (`output_path -> EditLineage`).
    lineage_map: RefCell<HashMap<PathBuf, EditLineage>>,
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
    workbenches: impl IntoIterator<Item = &'a Workbench>,
) -> WorkPathKind {
    let Ok(relative) = path.strip_prefix(work_root) else {
        return WorkPathKind::Ordinary;
    };
    if relative.as_os_str().is_empty() {
        return WorkPathKind::LooseInWork;
    }
    if relative.components().count() >= 2 {
        for bench in workbenches {
            if bench.folder.path.parent() == Some(work_root)
                && path != bench.folder.path
                && path.starts_with(&bench.folder.path)
            {
                return WorkPathKind::InWorkbench(bench.id);
            }
        }
    }
    if let Some(bench) = edit_bench {
        if bench.folder.path == work_root && path != work_root {
            return WorkPathKind::InWorkbench(bench.id);
        }
    }
    WorkPathKind::LooseInWork
}

/// Orders Edit Bench images into per-original version groups (`Original` first,
/// followed by its derived versions in creation order, then unassigned
/// `External` files) and computes the quiet row cue badge for each path.
pub(super) fn order_and_badge_bench_paths(
    paths: &[PathBuf],
    wb_root: &Path,
    origins: &[WorkbenchOrigin],
    lineages: &[EditLineage],
) -> (Vec<PathBuf>, HashMap<PathBuf, Cue>, usize) {
    let path_set: HashSet<&PathBuf> = paths.iter().collect();
    let lineage_by_output: HashMap<&Path, &EditLineage> = lineages
        .iter()
        .map(|l| (l.output_path.as_path(), l))
        .collect();
    let mut root_set: HashSet<PathBuf> = HashSet::new();
    for origin in origins {
        let p = wb_root.join(&origin.relative_path);
        if path_set.contains(&p) {
            root_set.insert(p);
        }
    }
    for path in paths {
        if path
            .strip_prefix(wb_root)
            .ok()
            .and_then(|rel| rel.components().next())
            .and_then(|c| c.as_os_str().to_str())
            .is_some_and(|first| first.eq_ignore_ascii_case("originals"))
        {
            root_set.insert(path.clone());
        }
    }
    for lin in lineages {
        if path_set.contains(&lin.root_original_path) {
            root_set.insert(lin.root_original_path.clone());
        }
    }

    let mut children_by_root: HashMap<PathBuf, Vec<(&PathBuf, i64)>> = HashMap::new();
    let mut unassigned: Vec<PathBuf> = Vec::new();
    let mut cues: HashMap<PathBuf, Cue> = HashMap::new();

    for path in paths {
        if root_set.contains(path) {
            cues.insert(
                path.clone(),
                Cue {
                    label: "Original".into(),
                    detail: "Staged original on the Edit Bench".into(),
                    warning: false,
                    linked_workbench: None,
                },
            );
            children_by_root.entry(path.clone()).or_default();
        } else if let Some(lin) = lineage_by_output.get(path.as_path()) {
            let label = if lin.parent_path == lin.root_original_path {
                lin.op_label.clone()
            } else if let Some(parent_lin) = lineage_by_output.get(lin.parent_path.as_path()) {
                format!("{} · from {}", lin.op_label, parent_lin.op_label)
            } else {
                lin.op_label.clone()
            };
            let parent_name = lin
                .parent_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("original");
            cues.insert(
                path.clone(),
                Cue {
                    label,
                    detail: format!("Derived from {parent_name}"),
                    warning: false,
                    linked_workbench: None,
                },
            );
            children_by_root
                .entry(lin.root_original_path.clone())
                .or_default()
                .push((path, lin.created_at));
        } else {
            let sub = path
                .strip_prefix(wb_root)
                .ok()
                .and_then(|rel| rel.components().next())
                .and_then(|c| c.as_os_str().to_str())
                .filter(|s| rel_has_subfolder(wb_root, path) && !workbench::is_stage_subfolder(s));
            let label = match sub {
                Some(folder) => format!("{folder} · External"),
                None => "External".into(),
            };
            cues.insert(
                path.clone(),
                Cue {
                    label,
                    detail: "Unassigned file on the Edit Bench — right-click to Assign to Original"
                        .into(),
                    warning: true,
                    linked_workbench: None,
                },
            );
            unassigned.push(path.clone());
        }
    }

    let mut roots: Vec<PathBuf> = children_by_root.keys().cloned().collect();
    roots.sort_by(|a, b| {
        let an = a.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_lowercase();
        let bn = b.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_lowercase();
        an.cmp(&bn).then_with(|| a.cmp(b))
    });

    let active_groups = roots.len() + unassigned.len();
    let mut ordered = Vec::with_capacity(paths.len());
    for root in roots {
        if path_set.contains(&root) {
            ordered.push(root.clone());
        }
        if let Some(mut kids) = children_by_root.remove(&root) {
            kids.sort_by(|(pa, ta), (pb, tb)| ta.cmp(tb).then_with(|| pa.cmp(pb)));
            for (kid, _) in kids {
                ordered.push(kid.clone());
            }
        }
    }
    unassigned.sort();
    ordered.extend(unassigned);
    (ordered, cues, active_groups)
}

fn rel_has_subfolder(wb_root: &Path, path: &Path) -> bool {
    path.strip_prefix(wb_root)
        .ok()
        .is_some_and(|rel| rel.components().count() >= 2)
}

impl SharprWindow {
    pub(crate) fn work_path_kind(&self, path: &Path) -> WorkPathKind {
        let work = &self.imp().workbenches;
        let edit_bench = work.edit_bench.borrow();
        let edit_ref = edit_bench.as_ref().map(|l| &l.workbench);
        let work_root = self.imp().state.borrow().work_root.clone();
        // Prefer the unified Edit Bench if `path` is inside a canonical stage
        // subfolder (`originals/`, `cropped/`, `upscaled/`, `exported/`, etc.)
        // or directly at the bench root; otherwise allow legacy child benches.
        if let Ok(rel) = path.strip_prefix(&work_root) {
            if let Some(first) = rel.components().next().and_then(|c| c.as_os_str().to_str()) {
                if rel.components().count() == 1 || workbench::is_stage_subfolder(first) {
                    if let Some(eb) = edit_ref {
                        return WorkPathKind::InWorkbench(eb.id);
                    }
                }
            }
        }
        classify_work_path(
            path,
            &work_root,
            edit_ref,
            work.rows
                .borrow()
                .iter()
                .map(|row| &row.workbench)
                .chain(work.opened.borrow().iter()),
        )
    }

    pub(crate) fn is_path_in_edit_bench(&self, path: &Path) -> bool {
        let work = &self.imp().workbenches;
        let work_root = self.imp().state.borrow().work_root.clone();
        if !path.starts_with(&work_root) || path == work_root {
            return false;
        }
        let edit_id = work.edit_bench.borrow().as_ref().map(|l| l.workbench.id);
        match self.work_path_kind(path) {
            WorkPathKind::InWorkbench(id) => edit_id == Some(id),
            _ => false,
        }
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

    pub(super) fn clear_edit_bench_ui(&self) {
        self.imp().workbenches.active_subfolder.replace(None);
        if let Some(filmstrip) = self.imp().filmstrip.borrow().as_ref() {
            filmstrip.clear_bench_ui();
        }
    }

    pub(crate) fn can_assign_bench_original(&self, path: &Path) -> bool {
        let work = &self.imp().workbenches;
        let origins = work.origin_map.borrow();
        if origins.is_empty() || origins.contains_key(path) {
            return false;
        }
        !work.lineage_map.borrow().contains_key(path)
    }

    pub(crate) fn can_return_bench_original(&self, path: &Path) -> bool {
        self.resolve_bench_origin_for_path(path).is_some()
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

    pub(super) fn workbench_at_folder(&self, path: &Path) -> Option<Workbench> {
        if let Some(eb) = self
            .imp()
            .workbenches
            .edit_bench
            .borrow()
            .as_ref()
            .filter(|row| row.workbench.folder.path == path)
        {
            return Some(eb.workbench.clone());
        }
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

    /// The Workbenches available to Go To (the unified Edit Bench first).
    pub(super) fn listed_workbenches(&self) -> Vec<Workbench> {
        let work = &self.imp().workbenches;
        if let Some(eb) = work.edit_bench.borrow().as_ref() {
            return vec![eb.workbench.clone()];
        }
        let rows = work.rows.borrow();
        rows.iter().map(|row| row.workbench.clone()).collect()
    }

    pub(super) fn workbench_folder_for_id(&self, id: i64) -> Option<PathBuf> {
        self.known_workbench(id).map(|wb| wb.folder.path)
    }

    pub(crate) fn workbench_scope(&self) -> workbench::Scope {
        let state = self.imp().state.borrow();
        workbench::Scope {
            root: state.work_root.clone(),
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
        section.append(&crate::ui::sidebar::section_heading(
            &gtk4::Label::new(Some("Edit Bench")),
            None,
        ));
        let hint = crate::ui::sidebar::sidebar_hint();
        section.append(&hint);
        self.imp().workbenches.hint.replace(Some(hint));
        section.append(list);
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
        self.open_workbench(bench, false, |win| {
            win.enter_table(Some(Default::default()))
        });
    }

    fn compare_workbench(&self, bench: Workbench) {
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

    fn workbench_index(&self) -> Result<Arc<crate::library_index::LibraryIndex>, String> {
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
                hint.set_text("Crop, Export, or Upscale stages images here");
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
                let edit_bench = workbench::discover_edit_bench(&index, &scope)?;
                let listings = workbench::discover(&index, &scope)?;
                let active_items = if let Some(ref eb) = edit_bench {
                    let images = workbench::images(&scope, &eb.workbench).unwrap_or_default();
                    let origins = index
                        .workbench_origins(eb.workbench.id)
                        .unwrap_or_default();
                    let lineages = index
                        .edit_lineage_for_workbench(eb.workbench.id)
                        .unwrap_or_default();
                    let (_, _, groups) =
                        order_and_badge_bench_paths(&images, &eb.workbench.folder.path, &origins, &lineages);
                    groups
                } else {
                    0
                };
                let links = if edit_bench.is_none() && listings.is_empty() {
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
            && self.imp().workbenches.active_items_count.get() == active_items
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

        // Render ONE unified `Edit Bench` row (D65) replacing the multi-item
        // Work list. Legacy `Work/<name>/` folders remain readable as
        // subfolders inside the Edit Bench without moving a single file.
        let label = gtk4::Label::new(Some("Edit Bench"));
        label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        label.set_xalign(0.0);
        label.set_hexpand(true);
        label.set_width_chars(1);
        let count = gtk4::Label::new(Some(&active_items.to_string()));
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
            table.set_tooltip_text(Some("Open Edit Bench on Table (Alt+T)"));
            table.update_property(&[gtk4::accessible::Property::Label(
                "Open Edit Bench on Table",
            )]);
            table.set_action_name(Some("win.workbench-table"));
            table.set_action_target_value(Some(&target));
            content.append(&table);
        }

        let row = gtk4::ListBoxRow::builder()
            .child(&content)
            .tooltip_text("Edit Bench")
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
        self.imp().workbenches.edit_bench.replace(edit_bench.clone());
        self.imp().workbenches.active_items_count.set(active_items);
        self.imp().workbenches.rows.replace(listings.clone());

        if let Some(selected) = selected {
            let matching = edit_bench
                .iter()
                .chain(listings.iter())
                .map(|row| &row.workbench)
                .find(|workbench| workbench.id == selected.id);
            if let Some(current) = matching {
                if current.folder != selected.folder {
                    self.open_workbench(current.clone(), true, |_| {});
                }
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
        self.apply_edit_bench_filter(true);
    }

    fn apply_edit_bench_filter(&self, preserve_selection: bool) {
        let Some(wb) = self.selected_workbench() else {
            return;
        };
        let active = self.imp().workbenches.active_subfolder.borrow().clone();
        let subfolders = self.imp().workbenches.subfolders.borrow().clone();
        let all_paths = self.imp().workbenches.all_paths.borrow().clone();
        let filtered: Vec<PathBuf> = match active.as_deref() {
            None => all_paths,
            Some(sub) => {
                let prefix = wb.folder.path.join(sub);
                all_paths
                    .into_iter()
                    .filter(|p| p.starts_with(&prefix))
                    .collect()
            }
        };
        let preferred = preserve_selection
            .then(|| {
                self.app_state()
                    .borrow()
                    .library
                    .selected_entry()
                    .map(|entry| entry.path())
            })
            .flatten();
        let saved_selection = preserve_selection.then(|| {
            let st = self.app_state();
            let st = st.borrow();
            st.selection.snapshot(&st.library)
        });
        load_virtual_async(&self.app_state(), &filtered);
        if let Some(snap) = saved_selection {
            let st = self.app_state();
            let mut st = st.borrow_mut();
            let AppState {
                ref library,
                ref mut selection,
                ..
            } = *st;
            selection.restore_snapshot(library, &snap);
        }
        if let Some(filmstrip) = self.imp().filmstrip.borrow().as_ref() {
            let weak_sel = self.downgrade();
            let weak_add = self.downgrade();
            let wb_add = wb.clone();
            filmstrip.set_bench_subfolders(
                &subfolders,
                active.as_deref(),
                move |sub| {
                    if let Some(win) = weak_sel.upgrade() {
                        win.set_edit_bench_subfolder(sub);
                    }
                },
                move || {
                    if let Some(win) = weak_add.upgrade() {
                        win.present_workbench_subfolder(wb_add.clone());
                    }
                },
            );
        }
        self.present_browse_paths(preferred.as_deref());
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
        if switching_bench {
            control.active_subfolder.replace(None);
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
                let raw_images = workbench::images(&work_scope, &wb_for_worker)?;
                let subfolders =
                    workbench::edit_bench_subfolders(&work_scope, &wb_for_worker).unwrap_or_default();
                let (origins, lineages) = if let Some(ref idx) = index {
                    (
                        idx.workbench_origins(wb_for_worker.id).unwrap_or_default(),
                        idx.edit_lineage_for_workbench(wb_for_worker.id)
                            .unwrap_or_default(),
                    )
                } else {
                    (Vec::new(), Vec::new())
                };
                let (ordered, cues, _groups) = order_and_badge_bench_paths(
                    &raw_images,
                    &wb_for_worker.folder.path,
                    &origins,
                    &lineages,
                );
                Ok((ordered, subfolders, origins, lineages, cues))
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
                let (ordered, subfolders, origins, lineages, cues) = result.unwrap_or_else(|error| {
                    win.imp()
                        .workbenches
                        .open_error
                        .replace(Some((bench_id, error.clone())));
                    win.add_receipt(crate::ui::receipt::Receipt::new(&format!(
                        "Could not open Edit Bench. {error}"
                    )));
                    (Vec::new(), Vec::new(), Vec::new(), Vec::new(), HashMap::new())
                });

                let wb_root = workbench.folder.path.clone();
                let origin_map: HashMap<PathBuf, WorkbenchOrigin> = origins
                    .into_iter()
                    .map(|o| (wb_root.join(&o.relative_path), o))
                    .collect();
                let lineage_map: HashMap<PathBuf, EditLineage> = lineages
                    .into_iter()
                    .map(|l| (l.output_path.clone(), l))
                    .collect();

                // Reset active subfolder if it disappeared on disk.
                let mut active_sub = win.imp().workbenches.active_subfolder.borrow().clone();
                if active_sub
                    .as_ref()
                    .is_some_and(|sub| !subfolders.iter().any(|s| s == sub))
                {
                    active_sub = None;
                    win.imp().workbenches.active_subfolder.replace(None);
                }
                win.imp().workbenches.subfolders.replace(subfolders.clone());
                win.imp().workbenches.all_paths.replace(ordered.clone());
                win.imp().workbenches.origin_map.replace(origin_map);
                win.imp().workbenches.lineage_map.replace(lineage_map);

                let visible_paths: Vec<PathBuf> = match active_sub.as_deref() {
                    None => ordered,
                    Some(sub) => {
                        let prefix = wb_root.join(sub);
                        ordered
                            .into_iter()
                            .filter(|p| p.starts_with(&prefix))
                            .collect()
                    }
                };

                if let Some(filmstrip) = win.imp().filmstrip.borrow().as_ref() {
                    filmstrip.set_bench_cues(cues);
                    let weak_sel = win.downgrade();
                    let weak_add = win.downgrade();
                    let wb_add = workbench.clone();
                    filmstrip.set_bench_subfolders(
                        &subfolders,
                        active_sub.as_deref(),
                        move |sub| {
                            if let Some(win) = weak_sel.upgrade() {
                                win.set_edit_bench_subfolder(sub);
                            }
                        },
                        move || {
                            if let Some(win) = weak_add.upgrade() {
                                win.present_workbench_subfolder(wb_add.clone());
                            }
                        },
                    );
                }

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
            self.open_workbench(workbench, true, |_| {});
        }
    }

    /// Switches into the Edit Bench (clearing any conflicting subfolder filter)
    /// and selects `select_path` once the Edit Bench rows finish loading (D65).
    pub(crate) fn open_edit_bench_selecting(&self, workbench: Workbench, select_path: PathBuf) {
        {
            let mut active = self.imp().workbenches.active_subfolder.borrow_mut();
            if let Some(sub) = active.as_deref() {
                if !select_path.starts_with(workbench.folder.path.join(sub)) {
                    *active = None;
                }
            }
        }
        self.refresh_workbenches();
        self.open_workbench(workbench, false, move |win| {
            win.select_path(&select_path);
        });
    }

    /// Undoes an Edit Bench edit (Crop, ComfyUI preset, Duplicate, Export):
    /// moves any newly created draft(s) to system trash and, if the original
    /// was auto-moved into `originals/` for this edit, returns it to its
    /// source folder.
    pub(crate) fn undo_bench_edit(
        &self,
        created: Vec<PathBuf>,
        moved: Vec<crate::workbench::Sent>,
    ) {
        if !created.is_empty() {
            if let Some(index) = self.imp().state.borrow().library_index.clone() {
                for path in &created {
                    let _ = index.remove_edit_lineage(path);
                }
            }
            self.trash_paths(created);
        }
        if !moved.is_empty() {
            self.undo_send_to_work(moved);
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

    pub(crate) fn request_send_paths(&self, paths: Vec<PathBuf>) {
        self.request_send_to_bench(paths, None);
    }

    pub(super) fn request_send_to_bench(&self, paths: Vec<PathBuf>, preferred: Option<i64>) {
        if !self.browse_live() {
            return;
        }
        let Ok(index) = self.workbench_index().inspect_err(|error| {
            self.add_receipt(crate::ui::receipt::Receipt::new(error));
        }) else {
            return;
        };
        if paths.is_empty() {
            return;
        }
        let scope = self.workbench_scope();
        let ticket = self.browse_ticket();
        if paths
            .iter()
            .any(|path| self.work_path_kind(path) != WorkPathKind::Ordinary)
        {
            self.add_receipt(crate::ui::receipt::Receipt::new(
                "Images already in Work cannot be sent to Work",
            ));
            return;
        }
        if self.imp().workbenches.picker_pending.replace(true) {
            return;
        }
        let expected = scope.clone();
        let weak = self.downgrade();
        workbench_worker(
            move || workbench::discover(&index, &scope),
            move |result| {
                let Some(win) = weak.upgrade() else { return };
                win.imp().workbenches.picker_pending.set(false);
                if !win.browse_reply_is_current(&ticket) || win.workbench_scope() != expected {
                    return;
                }
                match result {
                    Ok(list) => win.present_send_picker(paths, expected, list, preferred),
                    Err(error) => win.choose_work_folder(paths, error),
                }
            },
        );
    }

    fn choose_work_folder(&self, paths: Vec<PathBuf>, reason: String) {
        let (sheet, content, buttons) = sheet(self, "work-folder", "Choose Work Folder");
        let explanation = gtk4::Label::new(Some(
            "Choose a Work folder inside an enabled local library root.",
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
                .title("Choose Work Folder")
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
                let Ok(index) = win.workbench_index() else {
                    return;
                };
                let mut scope = win.workbench_scope();
                let previous = scope.clone();
                scope.root = root;
                let expected = scope.clone();
                choose.set_sensitive(false);
                let weak = win.downgrade();
                let sheet = sheet.clone();
                workbench_worker(
                    move || {
                        scope.choose_root()?;
                        workbench::discover(&index, &scope)
                    },
                    move |result| {
                        choose.set_sensitive(true);
                        let Some(win) = weak.upgrade() else {
                            return;
                        };
                        if win.workbench_scope() != previous || !sheet.is_open() {
                            return;
                        }
                        match result.and_then(|list| {
                            let mut state = win.imp().state.borrow_mut();
                            state.settings.set_workbench_root(&expected.root)?;
                            state.work_root = expected.root.clone();
                            Ok(list)
                        }) {
                            Ok(list) => {
                                sheet.close();
                                win.refresh_workbenches();
                                win.present_send_picker(paths, expected, list, None);
                            }
                            Err(problem) => error.set_text(&problem),
                        }
                    },
                );
            });
        });
        sheet.present(&choose, Some(choose.upcast_ref()));
    }

    fn present_send_picker(
        &self,
        paths: Vec<PathBuf>,
        scope: workbench::Scope,
        listings: Vec<Listing>,
        preferred: Option<i64>,
    ) {
        let (sheet, content, buttons) = sheet(self, SEND_TO_WORK, "Send to Work");
        let count = paths.len();
        let mut labels = vec!["New Workbench".to_string()];
        if count > 1 {
            labels.push("One Workbench per image".into());
        }
        let first_existing = labels.len();
        labels.extend(
            listings
                .iter()
                .map(|row| workbench_name(&row.workbench).to_string()),
        );
        let labels: Vec<_> = labels.iter().map(String::as_str).collect();
        let picker = gtk4::DropDown::from_strings(&labels);
        picker.set_tooltip_text(Some("Destination Workbench"));
        content.append(&picker);
        let entry = name_entry("Workbench name");
        entry.set_text(&workbench::suggested_name(&paths[0]));
        content.append(&entry);
        let send = gtk4::Button::with_label(
            if count == 1 {
                "Move Image".into()
            } else {
                format!("Move {count} Images")
            }
            .as_str(),
        );
        send.add_css_class("suggested-action");
        buttons.append(&send);
        let error = name_error(&content);
        let validate = {
            let picker = picker.clone();
            let entry = entry.clone();
            let send = send.clone();
            move || {
                entry.set_visible(picker.selected() == 0);
                validate_entry(&entry, &error, &send, picker.selected() == 0);
            }
        };
        let update = validate.clone();
        picker.connect_selected_notify(move |_| update());
        if let Some(id) = preferred {
            let Some(i) = listings.iter().position(|l| l.workbench.id == id) else {
                self.add_receipt(crate::ui::receipt::Receipt::new(
                    "Workbench no longer available",
                ));
                return;
            };
            picker.set_selected((first_existing + i) as u32);
        }
        entry.connect_changed(move |_| validate());
        let weak = self.downgrade();
        let form = sheet.clone();
        let entry_c = entry.clone();
        send.connect_clicked(move |_| {
            let Some(win) = weak.upgrade() else {
                return;
            };
            let sheet = &form;
            if win.workbench_scope() != scope {
                sheet.close();
                return;
            }
            let position = picker.selected() as usize;
            let destination = if position == 0 {
                let name = entry_c.text();
                let Ok(name) = workbench::folder_name(name.as_str()) else {
                    return;
                };
                Destination::New(name.into())
            } else if position < first_existing {
                Destination::OnePerImage
            } else {
                let Some(listing) = listings.get(position - first_existing) else {
                    return;
                };
                Destination::Existing(listing.workbench.clone())
            };
            sheet.close();
            win.send_to_work(paths.clone(), scope.clone(), destination);
        });
        sheet.present(&send, Some(entry.upcast_ref()));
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
        if let Some(workbench) = self
            .imp()
            .workbenches
            .rows
            .borrow()
            .iter()
            .find(|listing| listing.workbench.id == id)
            .map(|listing| listing.workbench.clone())
        {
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
        let from_table = self.table_for_action().is_some();
        if !from_table && !self.browse_live() {
            return;
        }
        if !matches!(paths.as_slice(), [path] if matches!(self.work_path_kind(path), WorkPathKind::InWorkbench(_)))
        {
            self.add_receipt(crate::ui::receipt::Receipt::new(
                "Select one image inside a Workbench to Send Home",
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
                    Ok(plan) => win.present_send_home_sheet(plan, expected),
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
        let drafts: Vec<PathBuf> = self
            .imp()
            .workbenches
            .lineage_map
            .borrow()
            .values()
            .filter(|lin| lin.root_original_path == root_bench_path)
            .map(|lin| lin.output_path.clone())
            .collect();
        self.return_original_and_discard_drafts(wb, root_bench_path, drafts);
    }

    fn present_send_home_sheet(&self, plan: workbench::SendHomePlan, scope: workbench::Scope) {
        let is_edit_bench = plan.workbench.folder.path == scope.root;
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
                .label("Copies the winner to its source folder; original and drafts stay on the Edit Bench.")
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
        let original_name =
            gtk4::CheckButton::with_label("Use the original's name (original kept in originals/)");
        if !is_edit_bench {
            if let Some(name) = plan
                .original_in_origin
                .as_deref()
                .filter(|_| plan.original_stamp.is_some())
                .and_then(|original| workbench::original_filename(original, &plan.winner))
            {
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
            }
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
            sheet.close();
            if is_edit_bench {
                win.copy_winner_home(request);
            } else {
                win.send_home(request);
            }
        });
        sheet.present(&send, Some(entry.upcast_ref()));
    }
}

/// Host names of the two Work sheets, for tests and gates.
pub(crate) const SEND_TO_WORK: &str = "send-to-work";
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
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let mut sheet = crate::ui::sheet_host::Sheet::new(self.name, &self.title, &self.body);
        sheet.initial_focus = focus.cloned();
        sheet.default_button = Some(default.clone());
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
        let kind = |path| {
            classify_work_path(Path::new(path), Path::new("/Images/Work"), None, [&bench])
        };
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
    }

    #[test]
    fn order_and_badge_bench_paths_groups_chains_and_flags_external() {
        let wb_root = Path::new("/Lib/Work");
        let orig = PathBuf::from("/Lib/Work/originals/lake.jpg");
        let crop = PathBuf::from("/Lib/Work/cropped/lake-crop.png");
        let up = PathBuf::from("/Lib/Work/upscaled/lake-up.png");
        let ext = PathBuf::from("/Lib/Work/custom/stray.png");
        let origins = vec![WorkbenchOrigin {
            workbench_id: 1,
            original_path: PathBuf::from("/Lib/Wallpapers/lake.jpg"),
            origin_folder: PathBuf::from("/Lib/Wallpapers"),
            original_fingerprint: "fp".into(),
            relative_path: PathBuf::from("originals/lake.jpg"),
            retired_at: None,
            status: "in_work".into(),
        }];
        let lineages = vec![
            EditLineage {
                output_path: crop.clone(),
                parent_path: orig.clone(),
                root_original_path: orig.clone(),
                workbench_id: 1,
                op_label: "Crop".into(),
                created_at: 10,
            },
            EditLineage {
                output_path: up.clone(),
                parent_path: crop.clone(),
                root_original_path: orig.clone(),
                workbench_id: 1,
                op_label: "Upscale".into(),
                created_at: 20,
            },
        ];
        let (ordered, cues, groups) = order_and_badge_bench_paths(
            &[ext.clone(), up.clone(), orig.clone(), crop.clone()],
            wb_root,
            &origins,
            &lineages,
        );
        assert_eq!(ordered, vec![orig.clone(), crop.clone(), up.clone(), ext.clone()]);
        assert_eq!(groups, 2);
        assert_eq!(cues[&orig].label, "Original");
        assert_eq!(cues[&crop].label, "Crop");
        assert_eq!(cues[&up].label, "Upscale · from Crop");
        assert!(cues[&ext].warning);
        assert_eq!(cues[&ext].label, "custom · External");
    }
}
