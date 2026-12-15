//! Where Browse is: the breadcrumb on the viewer's bar, the way back, and
//! the one dispatcher the breadcrumb, the finder and history go through to
//! the existing folder, bucket and Workbench openers.
//!
//! A place is read from `ViewScope`; search, Table and Compare are ways of
//! looking at one, never places of their own. The openers call `leaving`
//! before they touch the view, `place_opened` once the new rows are in (or
//! `place_failed`), and `place_settled` when nothing of theirs will replace
//! those rows any more. Only an open that completes enters the history.
use super::search_controller::BrowseOptions;
use super::*;
use crate::model::library::{SortField, SortOrder};
use crate::ui::state::SelectionSnapshot;

/// How many places Back can walk through.
const HISTORY_MAX: usize = 50;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Place {
    Folder(PathBuf),
    Bucket(i64),
    Workbench(i64),
}

impl Place {
    /// `None` for the modes, and when nothing is open.
    pub(super) fn of(scope: &ViewScope) -> Option<Self> {
        match scope {
            ViewScope::Folder(path) => Some(Self::Folder(path.clone())),
            ViewScope::Collection(id) => Some(Self::Bucket(*id)),
            ViewScope::Workbench(id) => Some(Self::Workbench(*id)),
            ViewScope::Duplicates | ViewScope::Search | ViewScope::Compare | ViewScope::Table => {
                None
            }
        }
    }

    pub(super) fn kind(&self) -> &'static str {
        match self {
            Self::Folder(_) => "Folder",
            Self::Bucket(_) => "Bucket",
            Self::Workbench(_) => "Workbench",
        }
    }

    pub(super) fn icon(&self) -> &'static str {
        match self {
            Self::Folder(_) => "folder-symbolic",
            Self::Bucket(_) => "sharpr-bucket-symbolic",
            Self::Workbench(_) => "sharpr-workbench-symbolic",
        }
    }
}

/// One step of a place's ancestry, outermost first. Labels are only for
/// reading: going there uses the place.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Crumb {
    pub label: String,
    pub place: Place,
}

/// The crumbs as one line: `Nature › Mountains`.
pub(super) fn trail_text(crumbs: &[Crumb]) -> String {
    crumbs
        .iter()
        .map(|crumb| crumb.label.as_str())
        .collect::<Vec<_>>()
        .join(" › ")
}

fn folder_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// A root's name, with its parent's when another root shares it.
fn root_label(root: &Path, roots: &[PathBuf]) -> String {
    let name = folder_name(root);
    let shared = roots
        .iter()
        .any(|other| other != root && folder_name(other) == name);
    match root.parent().filter(|_| shared) {
        Some(parent) => format!("{name} ({})", parent.display()),
        None => name,
    }
}

/// A folder's crumbs from its library root down. A folder outside every
/// root stands alone: Sharpr has no business above it.
pub(super) fn folder_crumbs(path: &Path, roots: &[PathBuf]) -> Vec<Crumb> {
    let root = roots
        .iter()
        .filter(|root| path.starts_with(root))
        .max_by_key(|root| root.components().count());
    let mut crumbs: Vec<Crumb> = path
        .ancestors()
        .take_while(|folder| root.map_or(*folder == path, |root| folder.starts_with(root)))
        .map(|folder| Crumb {
            label: if root.is_some_and(|root| root == folder) {
                root_label(folder, roots)
            } else {
                folder_name(folder)
            },
            place: Place::Folder(folder.to_path_buf()),
        })
        .collect();
    crumbs.reverse();
    crumbs
}

/// A bucket's crumbs, following parent IDs; names are never compared.
pub(super) fn bucket_crumbs(id: i64, buckets: &[Collection]) -> Vec<Crumb> {
    let mut crumbs = Vec::new();
    let mut next = Some(id);
    while let Some(bucket) = next.and_then(|id| buckets.iter().find(|b| b.id == id)) {
        if crumbs.len() >= buckets.len() {
            break; // A damaged parent chain must not loop.
        }
        crumbs.push(Crumb {
            label: bucket.name.clone(),
            place: Place::Bucket(bucket.id),
        });
        next = bucket.parent_id;
    }
    crumbs.reverse();
    crumbs
}

/// What the filmstrip showed: by path, so a place that gained or lost
/// images comes back to the same pictures.
#[derive(Clone, Default)]
struct View {
    selection: SelectionSnapshot,
    top: Option<PathBuf>,
    /// How far the top row was scrolled past the edge.
    offset: f64,
    /// The height of a row then; every row has the same.
    row: f64,
}

#[derive(Clone)]
struct SearchView {
    text: String,
    options: BrowseOptions,
    view: View,
}

/// Everything needed to come back to a place as it was left.
#[derive(Clone)]
pub(super) struct Bookmark {
    /// The unfiltered place.
    base: View,
    sort: SortOrder,
    /// The sort was chosen here. Buckets and Workbenches open in their own
    /// order, so coming back has to sort them again.
    resort: bool,
    search: Option<SearchView>,
}

struct Visit<B> {
    place: Place,
    bookmark: Option<B>,
}

/// The places visited, and which one is open.
pub(super) struct History<B> {
    visits: Vec<Visit<B>>,
    at: usize,
}

impl<B> Default for History<B> {
    fn default() -> Self {
        Self {
            visits: Vec::new(),
            at: 0,
        }
    }
}

impl<B> History<B> {
    fn current(&self) -> Option<&Place> {
        self.visits.get(self.at).map(|visit| &visit.place)
    }

    /// Keeps how the current place was left.
    fn depart(&mut self, bookmark: B) {
        if let Some(visit) = self.visits.get_mut(self.at) {
            visit.bookmark = Some(bookmark);
        }
    }

    /// A new place: what was ahead is forgotten.
    fn visit(&mut self, place: Place) {
        self.visits.truncate(self.at + 1);
        self.visits.push(Visit {
            place,
            bookmark: None,
        });
        if self.visits.len() > HISTORY_MAX {
            self.visits.remove(0);
        }
        self.at = self.visits.len() - 1;
    }

    /// The nearest earlier place that can still be opened. `from` is the
    /// open or opening step, `None` when what is shown is in no step (a
    /// failed open, a removed root): then the last place itself counts.
    fn back(&self, from: Option<usize>, usable: impl Fn(&Place) -> bool) -> Option<usize> {
        let end = from.unwrap_or(self.at + 1).min(self.visits.len());
        let here = from.and_then(|i| self.visits.get(i)).map(|v| &v.place);
        (0..end).rev().find(|&i| {
            let place = &self.visits[i].place;
            Some(place) != here && usable(place)
        })
    }

    fn forward(&self, from: Option<usize>, usable: impl Fn(&Place) -> bool) -> Option<usize> {
        let from = from.unwrap_or(self.at);
        let here = self.visits.get(from).map(|v| &v.place);
        (from + 1..self.visits.len()).find(|&i| {
            let place = &self.visits[i].place;
            Some(place) != here && usable(place)
        })
    }

    /// Every place once, the most recently visited first.
    fn recent(&self) -> Vec<Place> {
        let mut places: Vec<Place> = Vec::new();
        let ahead = self.visits.iter().skip(self.at + 1);
        for visit in self.visits.iter().take(self.at + 1).rev().chain(ahead) {
            if !places.contains(&visit.place) {
                places.push(visit.place.clone());
            }
        }
        places
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Step {
    New,
    To(usize),
    /// The current place again: a reload, or back from an open that had not
    /// finished.
    Stay,
}

/// Back or Forward, on its way to an opener.
struct Intent {
    place: Place,
    step: usize,
}

/// An open that has not delivered its rows.
struct Pending {
    place: Place,
    step: Step,
    /// How the last completed place was left.
    departure: Option<Bookmark>,
}

/// What to put back once a query started for a return has its results.
enum AfterQuery {
    Base(Box<Bookmark>),
    Results(View),
}

#[derive(Default)]
pub(super) struct Controller {
    history: RefCell<History<Bookmark>>,
    intent: RefCell<Option<Intent>>,
    pending: RefCell<Option<Pending>>,
    returning: RefCell<Option<Bookmark>>,
    after_query: RefCell<Option<(u64, AfterQuery)>>,
    /// Text put in the search box by a return: its delayed change signal
    /// must not run the same search twice.
    restored_text: RefCell<Option<String>>,
    /// The sort order when the open place's rows came in, and whether a
    /// return has sorted them since.
    opened_sort: Cell<Option<SortOrder>>,
    resorted: Cell<bool>,
    scroll_restore: Cell<u64>,
    bar: RefCell<Option<Bar>>,
    shown: RefCell<Option<Vec<Crumb>>>,
}

struct Bar {
    trail: gtk4::Box,
    back: gtk4::Button,
    forward: gtk4::Button,
}

impl SharprWindow {
    /// The place on screen, also while its images are still loading.
    pub(super) fn current_place(&self) -> Option<Place> {
        Place::of(&self.imp().state.borrow().scope)
    }

    pub(super) fn crumbs_of(&self, place: &Place) -> Vec<Crumb> {
        let state = self.imp().state.borrow();
        match place {
            Place::Folder(path) => folder_crumbs(path, &state.settings.library_roots()),
            Place::Bucket(id) => {
                let crumbs = bucket_crumbs(*id, &state.collections);
                if crumbs.is_empty() {
                    // Its list has not been read yet.
                    return vec![Crumb {
                        label: place.kind().into(),
                        place: place.clone(),
                    }];
                }
                crumbs
            }
            Place::Workbench(id) => {
                if self.is_edit_bench_id(*id) {
                    let mut crumbs = vec![Crumb {
                        label: crate::workbench::EDIT_BENCH.into(),
                        place: place.clone(),
                    }];
                    if self.current_place().as_ref() == Some(place) {
                        if let Some(sub) = self.active_edit_bench_subfolder() {
                            crumbs.push(Crumb {
                                label: sub,
                                place: place.clone(),
                            });
                        }
                    }
                    return crumbs;
                }
                let label = self
                    .known_workbench(*id)
                    .map(|bench| workbench_sidebar::workbench_name(&bench).to_owned())
                    .unwrap_or_else(|| place.kind().into());
                let mut crumbs = Vec::new();
                let work = &state.work_root;
                if crate::buckets::visible(
                    work,
                    &state.settings.library_roots(),
                    &state.disabled_folders,
                ) {
                    crumbs.push(Crumb {
                        label: folder_name(work),
                        place: Place::Folder(work.clone()),
                    });
                }
                crumbs.push(Crumb {
                    label,
                    place: place.clone(),
                });
                crumbs
            }
        }
    }

    /// Whether `place` can still be opened: its root is in the library, its
    /// folder is enabled, its bucket or Workbench exists.
    fn place_usable(&self, place: &Place) -> bool {
        let state = self.imp().state.borrow();
        match place {
            Place::Folder(path) => crate::buckets::visible(
                path,
                &state.settings.library_roots(),
                &state.disabled_folders,
            ),
            Place::Bucket(id) => state.collections.iter().any(|bucket| bucket.id == *id),
            Place::Workbench(id) => self.known_workbench(*id).is_some(),
        }
    }

    /// Opens a place chosen on the breadcrumb or in the finder. Choosing
    /// the open place leaves its search, if it has one.
    pub(super) fn go_to(&self, place: &Place) {
        if !self.browse_live() {
            return;
        }
        if self.current_place().as_ref() == Some(place) {
            if self.imp().location.pending.borrow().is_none() && self.browse_has_search() {
                self.close_browse_search();
            }
            if let Place::Workbench(id) = place {
                if self.is_edit_bench_id(*id) && self.active_edit_bench_subfolder().is_some() {
                    self.set_edit_bench_subfolder(None);
                }
            }
            return;
        }
        self.open_place(place);
    }

    fn open_place(&self, place: &Place) {
        let sidebar = self.imp().sidebar.borrow().clone();
        match place {
            Place::Folder(path) => {
                if let Some(bench) = self.workbench_at_folder(path) {
                    self.open_workbench(bench, false, |_| {});
                    return;
                }
                if let Some(sidebar) = sidebar {
                    sidebar.reveal_folder(path);
                }
                let open = self.imp().open_folder_cb.borrow().clone();
                if let Some(open) = open {
                    open(path.clone());
                }
            }
            Place::Bucket(id) => {
                if let Some(sidebar) = sidebar {
                    sidebar.emit_collection_selected(*id);
                }
            }
            Place::Workbench(id) => match self.known_workbench(*id) {
                Some(bench) => self.open_workbench(bench, false, |_| {}),
                None => self.open_workbench_by_id(*id),
            },
        }
    }

    /// The step Back and Forward count from: the one being opened, else the
    /// open one. `None` when neither is what is on screen.
    fn history_position(&self) -> Option<usize> {
        let location = &self.imp().location;
        let history = location.history.borrow();
        match location.pending.borrow().as_ref() {
            Some(Pending {
                step: Step::To(step),
                ..
            }) => Some(*step),
            Some(Pending {
                step: Step::New, ..
            }) => None,
            _ => (self.current_place().as_ref() == history.current()).then_some(history.at),
        }
    }

    fn history_target(&self, back: bool) -> Option<usize> {
        let from = self.history_position();
        let history = self.imp().location.history.borrow();
        let usable = |place: &Place| self.place_usable(place);
        if back {
            history.back(from, usable)
        } else {
            history.forward(from, usable)
        }
    }

    /// Back or Forward one place, as it was left. False when there is
    /// nowhere to go.
    pub(super) fn go_in_history(&self, back: bool) -> bool {
        if !self.browse_live() {
            return false;
        }
        let Some(step) = self.history_target(back) else {
            return false;
        };
        let location = &self.imp().location;
        let place = location.history.borrow().visits[step].place.clone();
        location.intent.replace(Some(Intent {
            place: place.clone(),
            step,
        }));
        self.open_place(&place);
        // The openers take it at once; one that refused must not leave it
        // for a later, unrelated open.
        location.intent.take();
        true
    }

    /// Returns to `place`, as it was left if it is the last place visited.
    pub(super) fn return_to_place(&self, place: &Place) {
        let last = self.history_target(true).map(|step| {
            self.imp().location.history.borrow().visits[step]
                .place
                .clone()
        });
        if last.as_ref() == Some(place) {
            self.go_in_history(true);
        } else if self.place_usable(place) {
            self.open_place(place);
        }
    }

    /// The places visited, the most recent first, without the open one.
    pub(super) fn recent_places(&self) -> Vec<Place> {
        let here = self.current_place();
        let mut places = self.imp().location.history.borrow().recent();
        places.retain(|place| Some(place) != here.as_ref() && self.place_usable(place));
        places
    }

    /// An opener is about to replace the view with `scope`. Call it before
    /// the search, the selection or the rows are touched.
    pub(super) fn leaving(&self, scope: &ViewScope) {
        if !matches!(scope, ViewScope::Workbench(_)) {
            self.clear_edit_bench_ui();
        }
        let Some(place) = Place::of(scope) else {
            return;
        };
        let location = &self.imp().location;
        let here = self.current_place();
        let (current, at) = {
            let history = location.history.borrow();
            (history.current().cloned(), history.at)
        };
        let departure = match location.pending.take() {
            // Still loading: the view to come back to is the one before it.
            Some(pending) if Some(&pending.place) == here.as_ref() => pending.departure,
            _ if here.is_some() && here == current => Some(
                // A return that has not finished is worth more than the
                // half-restored view.
                location
                    .returning
                    .take()
                    .unwrap_or_else(|| self.capture_bookmark()),
            ),
            _ => None,
        };
        let intent = location.intent.take().filter(|i| i.place == place);
        let step = match &intent {
            Some(intent) if intent.step != at => Step::To(intent.step),
            Some(_) => Step::Stay,
            None if current.as_ref() == Some(&place) => Step::Stay,
            None => Step::New,
        };
        let stored = |step: usize| location.history.borrow().visits[step].bookmark.clone();
        let returning = match step {
            Step::To(step) => stored(step),
            // Reloading the open place keeps the opener's own behaviour.
            Step::Stay if here.as_ref() != Some(&place) => departure
                .clone()
                .or_else(|| intent.and_then(|_| stored(at))),
            Step::Stay | Step::New => None,
        };
        if let Some(bookmark) = &returning {
            self.adopt_sort_order(bookmark.sort);
        }
        location.after_query.take();
        location.restored_text.take();
        location
            .scroll_restore
            .set(location.scroll_restore.get().wrapping_add(1));
        location.returning.replace(returning);
        location.pending.replace(Some(Pending {
            place,
            step,
            departure,
        }));
    }

    /// The image a return to the opening place will show, so the viewer
    /// loads it and not the first one.
    pub(super) fn returning_preview(&self) -> Option<PathBuf> {
        self.imp()
            .location
            .returning
            .borrow()
            .as_ref()
            .and_then(|bookmark| bookmark.base.selection.preview.clone())
    }

    fn take_pending(&self, scope: &ViewScope) -> Option<Pending> {
        let place = Place::of(scope)?;
        let mut pending = self.imp().location.pending.borrow_mut();
        if pending.as_ref()?.place != place {
            return None;
        }
        pending.take()
    }

    /// `scope`'s rows are in: the visit counts, and a return gets its
    /// selection and scroll position back.
    pub(super) fn place_opened(&self, scope: &ViewScope) {
        let Some(pending) = self.take_pending(scope) else {
            return;
        };
        let location = &self.imp().location;
        {
            let mut history = location.history.borrow_mut();
            if pending.step != Step::Stay {
                if let Some(departure) = pending.departure {
                    history.depart(departure);
                }
            }
            match pending.step {
                Step::New => history.visit(pending.place),
                Step::To(step) => history.at = step,
                Step::Stay => {}
            }
        }
        location
            .opened_sort
            .set(Some(self.imp().state.borrow().sort_order));
        location.resorted.set(false);
        let returning = location.returning.borrow().clone();
        if let Some(bookmark) = returning {
            self.apply_view(&bookmark.base);
        }
        self.sync_location_bar();
    }

    /// `scope` could not be read. It is no place to come back to, but what
    /// was open before it is.
    pub(super) fn place_failed(&self, scope: &ViewScope) {
        let Some(pending) = self.take_pending(scope) else {
            return;
        };
        let location = &self.imp().location;
        {
            let mut history = location.history.borrow_mut();
            if let Some(departure) = pending.departure {
                history.depart(departure);
            }
            if let Step::To(step) = pending.step {
                history.at = step;
            }
        }
        location.returning.take();
        self.sync_location_bar();
    }

    /// A folder's rows were replaced by what the disk holds: the opener
    /// keeps the selection, this the scroll position.
    pub(super) fn place_reloaded(&self) {
        let base = self
            .imp()
            .location
            .returning
            .borrow()
            .as_ref()
            .map(|bookmark| bookmark.base.clone());
        let shown = self.shown_path();
        if let Some(base) = base.filter(|base| base.selection.preview == shown) {
            self.restore_scroll(&base);
        }
    }

    /// The opener is done with `scope`'s rows: a return now sorts and
    /// searches them as they were. `sorting`: the opener has just started a
    /// sort of its own.
    pub(super) fn place_settled(&self, scope: &ViewScope, sorting: bool) {
        if self.imp().state.borrow().scope != *scope {
            return;
        }
        let Some(bookmark) = self.imp().location.returning.take() else {
            return;
        };
        // A search typed meanwhile is what the user wants now.
        if self.has_query() {
            return;
        }
        let resort = bookmark.resort && !matches!(scope, ViewScope::Folder(_));
        if resort {
            self.imp().location.resorted.set(true);
            self.run_browse_query(String::new(), true);
        }
        if resort || sorting {
            self.after_query(AfterQuery::Base(Box::new(bookmark)));
        } else {
            self.repeat_search(bookmark);
        }
    }

    fn after_query(&self, then: AfterQuery) {
        let generation = self.imp().inline_search_generation.get();
        self.imp()
            .location
            .after_query
            .replace(Some((generation, then)));
    }

    fn repeat_search(&self, bookmark: Bookmark) {
        let Some(SearchView {
            text,
            options,
            view,
        }) = bookmark.search
        else {
            return;
        };
        let imp = self.imp();
        imp.inline_search_suppressed.set(true);
        if let Some(button) = imp.search_whole_library.borrow().as_ref() {
            button.set_active(options.whole_library);
        }
        *imp.browse_options.borrow_mut() = options;
        imp.location.restored_text.replace(Some(text.clone()));
        if let Some(entry) = imp.inline_search_entry.borrow().as_ref() {
            entry.set_text(&text);
        }
        imp.inline_search_suppressed.set(false);
        self.rebuild_search_chips();
        self.run_scoped_search(text);
        // The search has just noted the unfiltered view to return to, before
        // the list was laid out at its scroll position.
        if let Some(snapshot) = imp.browse_snapshot.borrow_mut().as_mut() {
            let top = snapshot
                .entries
                .iter()
                .position(|entry| Some(entry.path()) == bookmark.base.top);
            if let Some(top) = top {
                snapshot.scroll = top as f64 * bookmark.base.row + bookmark.base.offset;
            }
        }
        self.after_query(AfterQuery::Results(view));
    }

    /// Whether the search box's delayed change signal is only the text a
    /// return put there.
    pub(super) fn is_restored_text(&self, text: &str) -> bool {
        self.imp().location.restored_text.take().as_deref() == Some(text)
    }

    /// The results of query `generation` are in the filmstrip.
    pub(super) fn query_applied(&self, generation: u64) {
        let then = self.imp().location.after_query.take();
        let Some((_, then)) = then.filter(|(expected, _)| *expected == generation) else {
            return;
        };
        match then {
            AfterQuery::Base(bookmark) => {
                self.apply_view(&bookmark.base);
                self.repeat_search(*bookmark);
            }
            AfterQuery::Results(view) => self.apply_view(&view),
        }
    }

    fn has_query(&self) -> bool {
        self.imp().browse_options.borrow().has_filters()
            || self
                .imp()
                .inline_search_entry
                .borrow()
                .as_ref()
                .is_some_and(|entry| !entry.text().trim().is_empty())
    }

    fn shown_path(&self) -> Option<PathBuf> {
        let state = self.imp().state.borrow();
        state.library.selected_entry().map(|entry| entry.path())
    }

    fn row_height(&self) -> f64 {
        let count = self.imp().state.borrow().library.image_count();
        self.imp()
            .filmstrip
            .borrow()
            .as_ref()
            .map_or(1.0, |strip| strip.effective_row_height(count))
            .max(1.0)
    }

    fn capture_bookmark(&self) -> Bookmark {
        let imp = self.imp();
        let location = &imp.location;
        let row = self.row_height();
        let live = {
            let state = imp.state.borrow();
            let scroll = imp
                .filmstrip
                .borrow()
                .as_ref()
                .map_or(0.0, |strip| strip.scroll_position());
            View {
                selection: state.selection.snapshot(&state.library),
                top: state
                    .library
                    .entry_at((scroll / row) as u32)
                    .map(|entry| entry.path()),
                offset: scroll % row,
                row,
            }
        };
        let unfiltered = imp.browse_snapshot.borrow().as_ref().map(|snapshot| View {
            selection: snapshot.selection.clone(),
            top: snapshot
                .entries
                .get((snapshot.scroll / row) as usize)
                .map(|entry| entry.path()),
            offset: snapshot.scroll % row,
            row,
        });
        let sort = imp.state.borrow().sort_order;
        Bookmark {
            base: unfiltered.unwrap_or_else(|| live.clone()),
            sort,
            resort: location.resorted.get()
                || location
                    .opened_sort
                    .get()
                    .is_some_and(|opened| opened != sort),
            search: self.has_query().then(|| SearchView {
                text: imp
                    .inline_search_entry
                    .borrow()
                    .as_ref()
                    .map(|entry| entry.text().to_string())
                    .unwrap_or_default(),
                options: imp.browse_options.borrow().clone(),
                view: live,
            }),
        }
    }

    fn adopt_sort_order(&self, sort: SortOrder) {
        if self.imp().state.borrow().sort_order == sort {
            return;
        }
        self.imp().state.borrow_mut().sort_order = sort;
        if let Some(strip) = self.imp().filmstrip.borrow().as_ref() {
            strip.show_sort_order(sort);
        }
    }

    /// Puts back what still exists: the image shown, the marks, the scroll.
    fn apply_view(&self, view: &View) {
        let Some(strip) = self.imp().filmstrip.borrow().clone() else {
            return;
        };
        let index = {
            let mut state = self.imp().state.borrow_mut();
            let previous = state.library.selected_index;
            let AppState {
                library, selection, ..
            } = &mut *state;
            selection.restore_snapshot(library, &view.selection);
            selection
                .preview_index(library)
                .filter(|i| Some(*i) != previous)
        };
        if let Some(index) = index {
            strip.navigate_to(index);
        }
        strip.refresh_multi_selection_visuals();
        self.restore_scroll(view);
    }

    /// Scrolls the row that was at the top back there. The list learns its
    /// new height only when it is next laid out, and selecting a row scrolls
    /// it too, so this waits for both.
    fn restore_scroll(&self, view: &View) {
        let Some(index) = view
            .top
            .as_deref()
            .and_then(|path| self.imp().state.borrow().library.index_of_path(path))
        else {
            return;
        };
        let offset = view.offset;
        let token = self.imp().location.scroll_restore.get().wrapping_add(1);
        self.imp().location.scroll_restore.set(token);
        let weak = self.downgrade();
        glib::idle_add_local_once(move || {
            let Some(win) = weak.upgrade() else { return };
            let Some(strip) = win.imp().filmstrip.borrow().clone() else {
                return;
            };
            let frames = Cell::new(0);
            strip.imp().list_view.add_tick_callback(move |_, _| {
                let Some(win) = weak.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                let strip = win.imp().filmstrip.borrow().clone();
                let Some(strip) =
                    strip.filter(|_| win.imp().location.scroll_restore.get() == token)
                else {
                    return glib::ControlFlow::Break;
                };
                frames.set(frames.get() + 1);
                // The first frame still has the old rows' height.
                if frames.get() < 2 {
                    return glib::ControlFlow::Continue;
                }
                let count = win.imp().state.borrow().library.image_count();
                let row = strip.effective_row_height(count);
                let adjustment = strip.imp().scroll.vadjustment();
                let laid_out = (adjustment.upper() - row * f64::from(count)).abs() < row / 2.0;
                let end = (adjustment.upper() - adjustment.page_size()).max(0.0);
                let target = (f64::from(index) * row + offset).min(end);
                let there = (adjustment.value() - target).abs() < 1.0;
                if laid_out && !there {
                    adjustment.set_value(target);
                }
                if (laid_out && there) || frames.get() > 30 {
                    glib::ControlFlow::Break
                } else {
                    glib::ControlFlow::Continue
                }
            });
        });
    }

    /// The breadcrumb's slot beside the active search, and Back and Forward
    /// at the start of the bar. A mode's bar hides both with the rest of
    /// Browse's controls.
    pub(super) fn setup_location_bar(
        &self,
        header: &gtk4::HeaderBar,
        center: &gtk4::Box,
        search_button: &gtk4::Button,
    ) {
        let step = |icon: &str, action: &str| {
            let button = gtk4::Button::from_icon_name(icon);
            button.add_css_class("flat");
            button.set_focus_on_click(false);
            button.set_action_name(Some(action));
            button
        };
        let back = step("go-previous-symbolic", "win.go-back");
        let forward = step("go-next-symbolic", "win.go-forward");
        let steps = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        steps.append(&back);
        steps.append(&forward);
        header.pack_start(&steps);
        search_button
            .bind_property("visible", &steps, "visible")
            .sync_create()
            .build();

        let trail = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        trail.set_widget_name("location-trail");
        center.set_spacing(8);
        center.prepend(&trail);
        self.imp().location.bar.replace(Some(Bar {
            trail,
            back,
            forward,
        }));
        self.setup_location_actions();
        self.sync_location_bar();
    }

    fn setup_location_actions(&self) {
        for (name, run) in [
            ("go-to", Self::present_go_to as fn(&Self)),
            ("go-back", |win| {
                win.go_in_history(true);
            }),
            ("go-forward", |win| {
                win.go_in_history(false);
            }),
        ] {
            let action = gio::SimpleAction::new(name, None);
            let weak = self.downgrade();
            action.connect_activate(move |_, _| {
                if let Some(win) = weak.upgrade() {
                    run(&win);
                }
            });
            self.add_action(&action);
        }

        let shortcuts = gtk4::ShortcutController::new();
        shortcuts.set_name(Some("sharpr-location"));
        shortcuts.set_scope(gtk4::ShortcutScope::Managed);
        for (id, run) in [
            (
                "go.to",
                (|win: &Self| {
                    // The search box may have the focus, a menu may not.
                    let allowed = win.browse_live() && !win.popover_has_focus();
                    if allowed {
                        win.present_go_to();
                    }
                    allowed
                }) as fn(&Self) -> bool,
            ),
            ("go.back", |win| {
                win.browse_shortcut_allowed() && win.go_in_history(true)
            }),
            ("go.forward", |win| {
                win.browse_shortcut_allowed() && win.go_in_history(false)
            }),
        ] {
            let trigger = crate::ui::keys::get(id)
                .expect("declared in keys.rs")
                .trigger;
            shortcuts.add_shortcut(gtk4::Shortcut::new(
                gtk4::ShortcutTrigger::parse_string(trigger),
                Some(gtk4::CallbackAction::new(move |widget, _| match widget
                    .downcast_ref::<SharprWindow>()
                {
                    Some(win) if run(win) => glib::Propagation::Stop,
                    _ => glib::Propagation::Proceed,
                })),
            ));
        }
        self.add_controller(shortcuts);

        // The mouse's own back and forward buttons.
        for (button, back) in [(8, true), (9, false)] {
            let click = gtk4::GestureClick::new();
            click.set_name(Some(if back {
                "sharpr-back"
            } else {
                "sharpr-forward"
            }));
            click.set_button(button);
            click.set_propagation_phase(gtk4::PropagationPhase::Capture);
            let weak = self.downgrade();
            click.connect_pressed(move |gesture, _, _, _| {
                if weak.upgrade().is_some_and(|win| win.go_in_history(back)) {
                    gesture.set_state(gtk4::EventSequenceState::Claimed);
                }
            });
            self.add_controller(click);
        }
    }

    fn popover_has_focus(&self) -> bool {
        let mut focus = gtk4::prelude::GtkWindowExt::focus(self);
        while let Some(widget) = focus {
            if widget.is::<gtk4::Popover>() {
                return true;
            }
            focus = widget.parent();
        }
        false
    }

    /// The bar follows the place, its ancestors' names and the history.
    /// Modes have their own bar, so theirs leaves this one as it was.
    pub(super) fn sync_location_bar(&self) {
        let location = &self.imp().location;
        let bar = location.bar.borrow();
        let Some(bar) = bar.as_ref() else { return };
        if matches!(
            self.imp().state.borrow().scope,
            ViewScope::Compare | ViewScope::Table
        ) {
            return;
        }
        for (button, action, id, is_back, word) in [
            (&bar.back, "go-back", "go.back", true, "Back"),
            (&bar.forward, "go-forward", "go.forward", false, "Forward"),
        ] {
            let target = self
                .history_target(is_back)
                .map(|step| location.history.borrow().visits[step].place.clone());
            if let Some(action) = self
                .lookup_action(action)
                .and_downcast::<gio::SimpleAction>()
            {
                action.set_enabled(target.is_some());
            }
            let label = match &target {
                Some(place) => format!("{word} to {}", trail_text(&self.crumbs_of(place))),
                None => word.to_owned(),
            };
            let key = crate::ui::keys::get(id).map_or_else(String::new, |key| key.prose());
            button.set_tooltip_text(Some(&format!("{label} ({key})")));
            button.update_property(&[gtk4::accessible::Property::Label(&label)]);
        }

        let crumbs = self
            .current_place()
            .map(|place| self.crumbs_of(&place))
            .unwrap_or_default();
        if location.shown.borrow().as_ref() == Some(&crumbs) {
            return;
        }
        // Never remove the focused widget (ui-gtk.md).
        let focused = gtk4::prelude::GtkWindowExt::focus(self)
            .is_some_and(|focus| focus.is_ancestor(&bar.trail));
        if focused {
            if let Some(strip) = self.imp().filmstrip.borrow().as_ref() {
                strip.take_focus();
            }
        }
        while let Some(child) = bar.trail.first_child() {
            bar.trail.remove(&child);
        }
        bar.trail.append(&self.build_trail(&crumbs));
        location.shown.replace(Some(crumbs));
    }

    /// The trail in the widths it can take: every ancestor, the parent and
    /// the leaf, or the leaf alone, cut in the middle if it must be.
    /// Ancestors that do not fit are under `…`.
    fn build_trail(&self, crumbs: &[Crumb]) -> gtk4::Widget {
        let Some((leaf, ancestors)) = crumbs.split_last() else {
            return self
                .leaf_button("Go to…", None, "Nothing open", true)
                .upcast();
        };
        let text = trail_text(crumbs);
        let described = match &leaf.place {
            Place::Folder(path) => format!("Folder: {text}\n{}", path.display()),
            place => format!("{}: {text}", place.kind()),
        };
        let variant = |named: usize, shrink: bool| {
            let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 2);
            let icon = gtk4::Image::from_icon_name(leaf.place.icon());
            icon.set_pixel_size(14);
            icon.set_tooltip_text(Some(leaf.place.kind()));
            icon.add_css_class("sharpr-trail-kind");
            row.append(&icon);
            let hidden = ancestors.len().saturating_sub(named);
            // The root stays named beside a collapsed middle when there is
            // room for more than the parent.
            let lead = usize::from(hidden > 0 && named > 1);
            for crumb in &ancestors[..lead] {
                row.append(&self.crumb_button(crumb));
                row.append(&separator());
            }
            if hidden > 0 {
                row.append(&self.ancestors_button(&ancestors[lead..lead + hidden]));
                row.append(&separator());
            }
            for crumb in &ancestors[lead + hidden..] {
                row.append(&self.crumb_button(crumb));
                row.append(&separator());
            }
            row.append(&self.leaf_button(&leaf.label, Some(leaf), &described, shrink));
            row.upcast::<gtk4::Widget>()
        };
        crate::ui::adaptive::AdaptiveBin::new(&[
            variant(3, false),
            variant(1, false),
            variant(0, true),
        ])
        .upcast()
    }

    fn crumb_button(&self, crumb: &Crumb) -> gtk4::Button {
        let label = gtk4::Label::new(Some(&crumb.label));
        let button = gtk4::Button::new();
        button.set_child(Some(&label));
        button.add_css_class("flat");
        button.add_css_class("sharpr-crumb");
        button.set_focus_on_click(false);
        button.set_tooltip_text(Some(&format!("Go to {}", crumb.label)));
        let place = crumb.place.clone();
        let weak = self.downgrade();
        button.connect_clicked(move |_| {
            // Going there replaces the trail this button is in.
            let (weak, place) = (weak.clone(), place.clone());
            glib::idle_add_local_once(move || {
                if let Some(win) = weak.upgrade() {
                    win.go_to(&place);
                }
            });
        });
        button
    }

    /// The open place. It opens the finder, as Ctrl+L does.
    fn leaf_button(
        &self,
        text: &str,
        leaf: Option<&Crumb>,
        described: &str,
        shrink: bool,
    ) -> gtk4::Button {
        let label = gtk4::Label::new(Some(text));
        if shrink {
            label.set_ellipsize(gtk4::pango::EllipsizeMode::Middle);
            label.set_width_chars(text.chars().count().min(8) as i32);
        }
        let button = gtk4::Button::new();
        button.set_child(Some(&label));
        button.add_css_class("flat");
        button.add_css_class("sharpr-crumb");
        if leaf.is_some() {
            button.add_css_class("current");
        }
        button.set_focus_on_click(false);
        button.set_action_name(Some("win.go-to"));
        let key = crate::ui::keys::get("go.to").map_or_else(String::new, |key| key.prose());
        button.set_tooltip_text(Some(&format!("{described}\nGo to another place ({key})")));
        button.update_property(&[gtk4::accessible::Property::Label(&format!(
            "{described}. Go to another place"
        ))]);
        button
    }

    /// `…`: the ancestors that did not fit, outermost first.
    fn ancestors_button(&self, hidden: &[Crumb]) -> gtk4::MenuButton {
        let list = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        let popover = gtk4::Popover::new();
        popover.set_has_arrow(false);
        popover.add_css_class("sharpr-picker");
        for (depth, crumb) in hidden.iter().enumerate() {
            let button = self.crumb_button(crumb);
            if let Some(label) = button.child().and_downcast::<gtk4::Label>() {
                label.set_xalign(0.0);
                label.set_margin_start(12 * depth.min(8) as i32);
                label.set_ellipsize(gtk4::pango::EllipsizeMode::Middle);
                label.set_max_width_chars(40);
            }
            let popover = popover.downgrade();
            button.connect_clicked(move |_| {
                if let Some(popover) = popover.upgrade() {
                    popover.popdown();
                }
            });
            list.append(&button);
        }
        popover.set_child(Some(&list));
        let button = gtk4::MenuButton::new();
        button.set_child(Some(&gtk4::Label::new(Some("…"))));
        button.set_always_show_arrow(false);
        button.set_has_frame(false);
        button.set_popover(Some(&popover));
        button.add_css_class("sharpr-crumb");
        let text = trail_text(hidden);
        button.set_tooltip_text(Some(&text));
        button.update_property(&[gtk4::accessible::Property::Label(&format!(
            "Show ancestors: {text}"
        ))]);
        button
    }
}

fn separator() -> gtk4::Label {
    let label = gtk4::Label::new(Some("›"));
    label.add_css_class("sharpr-trail-separator");
    label.set_accessible_role(gtk4::AccessibleRole::Presentation);
    label
}

/// Whether opening a folder in `sort` ends with a query of its own.
pub(super) fn sorts_after_open(sort: SortOrder) -> bool {
    matches!(sort.field(), SortField::Distinct | SortField::LeastAlike)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bucket(id: i64, parent_id: Option<i64>, name: &str) -> Collection {
        Collection {
            id,
            parent_id,
            name: name.into(),
            primary_tag: String::new(),
            extra_tags: Vec::new(),
            color: None,
            icon_name: None,
            created_at: 0,
            updated_at: 0,
            item_count: 0,
        }
    }

    fn folder(path: &str) -> Place {
        Place::Folder(path.into())
    }

    #[test]
    fn only_folders_buckets_and_workbenches_are_places() {
        assert_eq!(
            Place::of(&ViewScope::Folder("/p".into())),
            Some(folder("/p"))
        );
        assert_eq!(Place::of(&ViewScope::Collection(3)), Some(Place::Bucket(3)));
        assert_eq!(
            Place::of(&ViewScope::Workbench(4)),
            Some(Place::Workbench(4))
        );
        for scope in [ViewScope::Search, ViewScope::Compare, ViewScope::Table] {
            assert_eq!(Place::of(&scope), None, "{scope:?}");
        }
    }

    #[test]
    fn folder_crumbs_start_at_the_nearest_root_and_never_above_it() {
        let roots = ["/home/u/Pictures".into(), "/home/u/Pictures/Film".into()];
        let crumbs = folder_crumbs(Path::new("/home/u/Pictures/2024/Alps"), &roots);
        assert_eq!(trail_text(&crumbs), "Pictures › 2024 › Alps");
        assert_eq!(crumbs[1].place, folder("/home/u/Pictures/2024"));
        let crumbs = folder_crumbs(Path::new("/home/u/Pictures/Film/Alps"), &roots);
        assert_eq!(trail_text(&crumbs), "Film › Alps");
        // A name that only looks like the root's is not inside it.
        let crumbs = folder_crumbs(Path::new("/home/u/Pictures-old/Alps"), &roots);
        assert_eq!(trail_text(&crumbs), "Alps");
        assert_eq!(folder_crumbs(Path::new("/x/Alps"), &[]).len(), 1);
    }

    #[test]
    fn roots_that_share_a_name_say_where_they_are() {
        let roots = ["/a/Pictures".into(), "/b/Pictures".into()];
        let crumbs = folder_crumbs(Path::new("/b/Pictures/Alps"), &roots);
        assert_eq!(trail_text(&crumbs), "Pictures (/b) › Alps");
    }

    #[cfg(unix)]
    #[test]
    fn a_name_that_is_not_utf8_keeps_its_exact_path() {
        use std::os::unix::ffi::OsStrExt;
        let path = Path::new("/p").join(std::ffi::OsStr::from_bytes(b"caf\xe9"));
        let crumbs = folder_crumbs(&path, &["/p".into()]);
        assert_eq!(crumbs.last().unwrap().place, Place::Folder(path));
    }

    #[test]
    fn bucket_crumbs_follow_ids_and_survive_a_damaged_chain() {
        let buckets = [
            bucket(1, None, "Nature"),
            bucket(2, None, "Posters"),
            bucket(3, Some(1), "Mountains"),
            bucket(4, Some(2), "Mountains"),
            bucket(5, Some(6), "Loop"),
            bucket(6, Some(5), "Pool"),
        ];
        assert_eq!(
            trail_text(&bucket_crumbs(3, &buckets)),
            "Nature › Mountains"
        );
        assert_eq!(
            trail_text(&bucket_crumbs(4, &buckets)),
            "Posters › Mountains"
        );
        assert!(bucket_crumbs(5, &buckets).len() <= buckets.len());
        assert!(bucket_crumbs(99, &buckets).is_empty());
    }

    #[test]
    fn history_walks_both_ways_and_a_new_place_forgets_what_was_ahead() {
        let mut history = History::<u32>::default();
        assert_eq!(history.back(Some(0), |_| true), None);
        for path in ["/a", "/b", "/c"] {
            history.visit(folder(path));
        }
        assert_eq!(history.back(Some(2), |_| true), Some(1));
        assert_eq!(history.forward(Some(2), |_| true), None);
        history.depart(7);
        history.at = 1;
        assert_eq!(history.forward(Some(1), |_| true), Some(2));
        assert_eq!(history.visits[2].bookmark, Some(7));
        history.visit(folder("/d"));
        assert_eq!(history.forward(Some(2), |_| true), None);
        assert_eq!(history.back(Some(2), |_| true), Some(1));
        assert_eq!(
            history.recent(),
            vec![folder("/d"), folder("/b"), folder("/a")]
        );
    }

    #[test]
    fn history_skips_what_is_gone_and_never_returns_to_the_same_place() {
        let mut history = History::<u32>::default();
        for path in ["/a", "/gone", "/a"] {
            history.visit(folder(path));
        }
        let usable = |place: &Place| *place != folder("/gone");
        assert_eq!(history.back(Some(2), usable), None);
        // Nothing open (a failed open, a removed root): the last place counts.
        assert_eq!(history.back(None, usable), Some(2));
    }

    #[test]
    fn history_is_bounded() {
        let mut history = History::<u32>::default();
        for i in 0..HISTORY_MAX + 20 {
            history.visit(Place::Bucket(i as i64));
        }
        assert_eq!(history.visits.len(), HISTORY_MAX);
        assert_eq!(
            history.current(),
            Some(&Place::Bucket(HISTORY_MAX as i64 + 19))
        );
    }
}
