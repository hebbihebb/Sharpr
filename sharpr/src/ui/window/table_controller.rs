//! Table Mode owns the browsing return state and one session-only board.
use super::*;
use crate::ui::table::canvas::{BoardSession, CardMeta};
use crate::ui::table::lane::BusyProbe;
use crate::ui::table_page::TablePage;
use std::collections::HashSet;

#[derive(Clone, PartialEq)]
enum BoardIdentity {
    Bench(i64),
    Session,
}

fn board_identity(
    scope: &ViewScope,
    searching: bool,
    subset: bool,
    loading: bool,
) -> BoardIdentity {
    match scope {
        ViewScope::Workbench(id) if !searching && !subset && !loading => BoardIdentity::Bench(*id),
        _ => BoardIdentity::Session,
    }
}

/// How a board's cards were chosen from its scope.
#[derive(Clone, Copy, PartialEq)]
enum Origin {
    Whole,
    Search,
    Selection,
}

#[derive(Clone, PartialEq)]
struct Source {
    library: Option<String>,
    scope: ViewScope,
    members: Option<HashSet<PathBuf>>,
    identity: BoardIdentity,
    origin: Origin,
}

struct BrowseReturn {
    source: Source,
    panels: SidePanels,
    focus: glib::WeakRef<gtk4::Widget>,
    selection: crate::ui::state::SelectionSnapshot,
    survivors: Option<Vec<PathBuf>>,
}

type ApplyLayout = Box<dyn FnOnce(&SharprWindow, &TableController)>;

pub(super) struct TableController {
    pub(super) page: TablePage,
    browsing: RefCell<Option<BrowseReturn>>,
    retained: RefCell<Option<(Source, BoardSession)>>,
    mirrored: RefCell<Option<HashSet<PathBuf>>>,
    return_generation: Cell<u64>,
    pending_open: RefCell<Option<ViewScope>>,
    /// The open board's Workbench persistence; `None` for session-only boards.
    pub(super) persist: RefCell<Option<super::table_workbench::Persist>>,
    pub(super) saver: RefCell<Option<super::table_workbench::Saver>>,
    /// Bumped when a new board opens, so late worker replies are dropped.
    pub(super) load_generation: Cell<u64>,
    pub(super) deferred_layout: RefCell<Option<ApplyLayout>>,
    pub(super) labels_running: Cell<bool>,
    /// The label model couldn't run this session; don't keep trying.
    pub(super) labels_unavailable: Cell<bool>,
    /// Why a Workbench board fell back to session-only, for the badge.
    pub(super) session_note: RefCell<Option<String>>,
}

impl SharprWindow {
    pub(super) fn setup_table(&self) -> Rc<TableController> {
        let table = Rc::new(TableController {
            page: TablePage::new(),
            browsing: RefCell::new(None),
            retained: RefCell::new(None),
            mirrored: RefCell::new(None),
            return_generation: Cell::new(0),
            pending_open: RefCell::new(None),
            persist: RefCell::new(None),
            saver: RefCell::new(None),
            load_generation: Cell::new(0),
            deferred_layout: RefCell::new(None),
            labels_running: Cell::new(false),
            labels_unavailable: Cell::new(false),
            session_note: RefCell::new(None),
        });
        self.imp().table.replace(Some(table.clone()));
        let contrast = crate::ui::look::HIGH_CONTRAST_CLASS;
        table
            .page
            .canvas
            .set_high_contrast(self.has_css_class(contrast));
        let canvas = table.page.canvas.downgrade();
        self.connect_css_classes_notify(move |window| {
            if let Some(canvas) = canvas.upgrade() {
                canvas.set_high_contrast(window.has_css_class(contrast));
            }
        });
        let weak = self.downgrade();
        table.page.canvas.set_edit_handler(Some(Rc::new(move || {
            if let Some(window) = weak.upgrade() {
                window.table_board_edited();
            }
        })));

        for (name, apply) in [
            ("table", Self::toggle_table as fn(&Self)),
            ("table-group", Self::table_group),
            ("table-tidy", Self::table_tidy),
            ("table-explode-all", Self::table_explode_all),
            ("table-undo", Self::table_undo),
            ("table-redo", Self::table_redo),
            ("table-compare", Self::table_compare),
            ("table-crop", Self::table_crop),
            ("table-crop-phone", Self::table_crop_phone),
            ("table-edit", Self::table_edit),
            ("table-duplicate", Self::table_duplicate),
            ("table-export", Self::table_export),
            ("table-add-as-edit-of", Self::table_add_as_edit_of),
            ("table-add-external-edit", Self::table_add_external_edit),
            ("table-return-original", Self::table_return_original),
            ("table-reveal", Self::table_reveal),
            ("table-copy-files", Self::table_copy_files),
            ("table-cut-files", Self::table_cut_files),
            ("table-copy-to-folder", Self::table_copy_to_folder),
            ("table-move-to-folder", Self::table_move_to_folder),
            ("table-rename", Self::table_rename),
            ("table-trash", Self::table_trash),
            ("table-similar", Self::table_similar),
            ("table-peek", Self::table_peek),
            ("table-explode", Self::table_explode),
            ("table-fit-selection", Self::table_fit_selection),
            ("table-fit-all", Self::table_fit_all),
            ("table-map", Self::table_map),
            ("table-place-arrived", Self::table_place_arrived),
            ("table-auto-group", Self::table_auto_group),
            ("table-fold", Self::table_fold),
            ("table-add-to-bucket", Self::table_add_to_bucket),
            ("table-save-pile-bucket", Self::table_save_pile_bucket),
        ] {
            let action = gio::SimpleAction::new(name, None);
            if name == "table-compare" {
                action.set_enabled(false);
                table.page.canvas.bind_compare_action(&action);
            }
            if name == "table-group" {
                action.set_enabled(false);
            }
            let weak = self.downgrade();
            action.connect_activate(move |_, _| {
                if let Some(window) = weak.upgrade() {
                    apply(&window);
                }
            });
            self.add_action(&action);
        }
        let shortcuts = gtk4::ShortcutController::new();
        shortcuts.set_name(Some("sharpr-table"));
        shortcuts.set_scope(gtk4::ShortcutScope::Managed);
        shortcuts.add_shortcut(gtk4::Shortcut::new(
            gtk4::ShortcutTrigger::parse_string("<Alt>t"),
            Some(gtk4::NamedAction::new("win.table")),
        ));
        self.add_controller(shortcuts);
        // The bar follows the board: counts, Make Pile, Pile ▾ (D58).
        let weak = self.downgrade();
        table.page.canvas.set_bar_handler(Some(Rc::new(
            move |bar: crate::ui::table::canvas::BarState| {
                let Some(window) = weak.upgrade() else { return };
                let Some(table) = window.table() else { return };
                table.page.show_bar_state(&bar);
                if let Some(action) = window
                    .lookup_action("table-group")
                    .and_downcast::<gio::SimpleAction>()
                {
                    action.set_enabled(bar.can_make_pile());
                }
            },
        )));
        table
    }

    pub(super) fn table(&self) -> Option<Rc<TableController>> {
        self.imp().table.borrow().clone()
    }

    pub(crate) fn table_active(&self) -> bool {
        self.imp()
            .state
            .try_borrow()
            .is_ok_and(|state| state.scope == ViewScope::Table)
    }

    fn toggle_table(&self) {
        if self.has_modal_sheet()
            || self.crop_session().is_some()
            || self.edit_session().is_some()
            || self.imp().crop_preparing.get()
        {
            return;
        }
        if self.table_active() {
            self.exit_table();
        } else if !file_actions_blocked(self.upcast_ref()) {
            self.enter_table(None);
        }
    }

    pub(crate) fn enter_table_with_targets(&self, paths: Vec<PathBuf>) {
        if self.browse_live() {
            self.enter_table(Some(paths.into_iter().collect()));
        }
    }

    fn table_source_loading(&self, scope: &ViewScope) -> bool {
        match scope {
            ViewScope::Folder(_) => {
                let state = self.imp().state.borrow();
                state.library.is_loading_folder()
                    || self.imp().folder_open_pending.get() == Some(state.library.load_token())
            }
            ViewScope::Collection(_) => self.imp().bucket_open_pending.get().is_some(),
            ViewScope::Workbench(_) => self.imp().workbenches.open_pending.get(),
            _ => false,
        }
    }

    pub(super) fn setup_sidebar_table_actions(&self) {
        let folder = gio::SimpleAction::new("table-folder", Some(glib::VariantTy::STRING));
        let weak = self.downgrade();
        folder.connect_activate(move |_, param| {
            if let (Some(win), Some(path)) = (weak.upgrade(), param.and_then(|p| p.str())) {
                if !path_is_disabled(Path::new(path), &win.imp().state.borrow().disabled_folders) {
                    win.open_table_source(ViewScope::Folder(PathBuf::from(path)));
                }
            }
        });
        self.add_action(&folder);

        let bucket = gio::SimpleAction::new("table-bucket", Some(glib::VariantTy::INT64));
        let weak = self.downgrade();
        bucket.connect_activate(move |_, param| {
            if let (Some(win), Some(id)) = (weak.upgrade(), param.and_then(|p| p.get::<i64>())) {
                win.open_table_source(ViewScope::Collection(id));
            }
        });
        self.add_action(&bucket);

        let reveal = gio::SimpleAction::new("reveal-folder", Some(glib::VariantTy::STRING));
        reveal.connect_activate(|_, param| {
            if let Some(path) = param.and_then(|p| p.str()) {
                let uri = gio::File::for_path(path).uri();
                gio::AppInfo::launch_default_for_uri_async(
                    &uri,
                    gio::AppLaunchContext::NONE,
                    gio::Cancellable::NONE,
                    |_| {},
                );
            }
        });
        self.add_action(&reveal);
    }

    pub(super) fn open_focused_sidebar_menu(&self) -> bool {
        let mut focus = gtk4::prelude::GtkWindowExt::focus(self);
        while let Some(widget) = focus {
            if let Some(row) = widget.downcast_ref::<gtk4::ListBoxRow>() {
                if crate::ui::sidebar::popup_row_menu(
                    row,
                    f64::from(row.width()) / 2.0,
                    f64::from(row.height()) / 2.0,
                ) {
                    return true;
                }
            }
            focus = widget.parent();
        }
        false
    }

    pub(super) fn open_table_source(&self, scope: ViewScope) {
        if !self.browse_live() {
            return;
        }
        if let Some(table) = self.table() {
            table.pending_open.replace(Some(scope.clone()));
        }
        match scope.clone() {
            ViewScope::Folder(path) => {
                if let Some(bench) = self.workbench_at_folder(&path) {
                    if let Some(table) = self.table() {
                        table.pending_open.take();
                    }
                    self.open_workbench(bench, false, |win| win.enter_table(Some(HashSet::new())));
                } else if let Some(open) = self.imp().open_folder_cb.borrow().as_ref().cloned() {
                    let already_open = self.imp().state.borrow().scope == scope;
                    if already_open && self.browse_has_search() {
                        self.close_browse_search();
                    }
                    open(path);
                }
            }
            ViewScope::Collection(id) => {
                if let Some(sidebar) = self.imp().sidebar.borrow().as_ref().cloned() {
                    sidebar.emit_collection_selected(id);
                }
            }
            _ => {}
        }
        self.finish_table_source(&scope);
    }

    pub(super) fn retire_other_table_source(&self, scope: &ViewScope) {
        if let Some(table) = self.table() {
            let retired = table
                .pending_open
                .borrow()
                .as_ref()
                .is_some_and(|pending| pending != scope);
            if retired {
                table.pending_open.take();
            }
        }
    }

    pub(super) fn finish_table_source(&self, scope: &ViewScope) {
        if !self.browse_live()
            || &self.imp().state.borrow().scope != scope
            || self.table_source_loading(scope)
        {
            return;
        }
        if let Some(table) = self.table() {
            let matches = table.pending_open.borrow().as_ref() == Some(scope);
            if matches {
                table.pending_open.take();
                self.enter_table(Some(HashSet::new()));
            }
        }
    }

    /// On the Edit Bench overview, Table opens a workspace on its own board
    /// (D66): the selected cover's, else the first one's. An old flat bench's
    /// own images still open together, as before.
    fn overview_table_workspace(&self) -> Option<crate::workbench::Workbench> {
        if !self.edit_bench_overview_open() {
            return None;
        }
        let covers = self.imp().workbenches.covers.borrow();
        if covers.is_empty() {
            return None;
        }
        let selected = self
            .imp()
            .state
            .borrow()
            .library
            .selected_entry()
            .map(|entry| entry.path());
        match selected {
            Some(path) => covers.get(&path).cloned().or_else(|| {
                let flat = self
                    .imp()
                    .workbenches
                    .all_paths
                    .borrow()
                    .iter()
                    .any(|path| !covers.contains_key(path));
                (!flat).then(|| self.first_cover(&covers)).flatten()
            }),
            None => self.first_cover(&covers),
        }
    }

    fn first_cover(
        &self,
        covers: &std::collections::HashMap<PathBuf, crate::workbench::Workbench>,
    ) -> Option<crate::workbench::Workbench> {
        let all = self.imp().workbenches.all_paths.borrow();
        all.iter().find_map(|path| covers.get(path).cloned())
    }

    pub(super) fn enter_table(&self, targets: Option<HashSet<PathBuf>>) {
        let Some(table) = self.table() else { return };
        let Some(stack) = self.imp().content_stack.borrow().clone() else {
            return;
        };
        if stack.visible_child_name().as_deref() != Some("viewer") {
            return;
        }
        let scope = self.imp().state.borrow().scope.clone();
        let loading = self.table_source_loading(&scope);
        if loading {
            return;
        }
        // Several covers chosen on the overview open together, one opens its
        // whole workspace.
        let several = match &targets {
            Some(targets) => targets.len() >= 2,
            None => {
                let state = self.imp().state.borrow();
                state.selection.explicit
                    && state.selection.snapshot(&state.library).paths.len() >= 2
            }
        };
        if let Some(workspace) = self.overview_table_workspace().filter(|_| !several) {
            self.open_workspace_on_table(workspace);
            return;
        }
        // A bench with a chip on shows part of itself, like a search does.
        let chip = self.active_edit_bench_subfolder().is_some()
            && matches!(scope, ViewScope::Workbench(_));
        let searching = self.browse_has_search();
        let whole_scope = targets.as_ref().is_some_and(HashSet::is_empty);
        let workbench = self.selected_workbench();
        let (mut source, images, selected, snapshot, focus_path) = {
            let state = self.imp().state.borrow();
            let snapshot = state.selection.snapshot(&state.library);
            let selected = if state.selection.explicit {
                snapshot.paths.clone()
            } else {
                HashSet::new()
            };
            let members = targets
                .as_ref()
                .filter(|paths| !paths.is_empty())
                .or_else(|| {
                    (!whole_scope && state.selection.explicit && selected.len() >= 2)
                        .then_some(&selected)
                });
            let identity =
                board_identity(&state.scope, searching, members.is_some() || chip, loading);
            let folder = match &state.scope {
                ViewScope::Folder(folder) => Some(folder.as_path()),
                ViewScope::Workbench(_) => workbench.as_ref().map(|w| w.folder.path.as_path()),
                _ => state.library.current_folder.as_deref(),
            };
            let mut seen = HashSet::new();
            let images: Vec<_> = (0..state.library.image_count())
                .filter_map(|index| state.library.entry_at(index))
                .filter_map(|entry| {
                    let path = entry.path();
                    if path_is_disabled(&path, &state.disabled_folders)
                        || members.is_some_and(|members| !members.contains(&path))
                        || !seen.insert(path.clone())
                    {
                        return None;
                    }
                    let resolution = entry.dimensions().unwrap_or_default();
                    let upscaled = entry
                        .detail_short_side()
                        .is_some_and(|detail| detail < resolution.0.min(resolution.1));
                    let subfolder = folder
                        .and_then(|root| path.parent()?.strip_prefix(root).ok())
                        .filter(|path| !path.as_os_str().is_empty())
                        .map(|path| path.to_string_lossy().into_owned());
                    Some((
                        path,
                        CardMeta {
                            resolution,
                            upscaled,
                            subfolder,
                            original: None,
                        },
                    ))
                })
                .collect();
            let members = (members.is_some()
                || searching
                || chip
                || !matches!(
                    state.scope,
                    ViewScope::Folder(_) | ViewScope::Collection(_) | ViewScope::Workbench(_)
                ))
            .then(|| images.iter().map(|(path, _)| path.clone()).collect());
            let origin = if searching {
                Origin::Search
            } else if members.is_some() {
                Origin::Selection
            } else {
                Origin::Whole
            };
            let source = Source {
                library: state
                    .settings
                    .active_library()
                    .map(|library| library.id.clone()),
                scope: state.scope.clone(),
                members,
                identity,
                origin,
            };
            (
                source,
                images,
                selected,
                snapshot,
                state.library.selected_entry().map(|entry| entry.path()),
            )
        };
        if images.is_empty() && table.retained.borrow().is_none() {
            return;
        }
        let retained = table.retained.take().filter(|(saved, _)| {
            saved == &source
                || (!searching
                    && !chip
                    && targets.is_none()
                    && saved.library == source.library
                    && saved.scope == source.scope
                    && saved.identity == source.identity
                    && table.mirrored.borrow().as_ref() == Some(&selected))
        });
        let busy = self.table_busy_probe();
        if let Some((saved, board)) = retained {
            source = saved;
            table.page.canvas.resume(board, busy);
            if let Some(apply) = table.deferred_layout.take() {
                apply(self, &table);
            }
            // Images that reached the source while the board was put away
            // (an edit made in Browse) join it now, not only after reopening.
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
            let missing: Vec<_> = images
                .into_iter()
                .filter(|(path, _)| !shown.contains(path) && !table.page.is_arrived(path))
                .collect();
            self.table_take_in(&table, missing);
        } else {
            table.mirrored.take();
            if images.is_empty() {
                return;
            }
            table.page.canvas.open(images, busy);
            let selected: Vec<_> = selected.iter().cloned().collect();
            table
                .page
                .canvas
                .select_paths(&selected, focus_path.as_deref());
            // Only a whole Workbench keeps its layout (D57); every other
            // board is session-only.
            let persistent =
                workbench.filter(|work| source.identity == BoardIdentity::Bench(work.id));
            self.table_board_opened(&table, persistent);
        }

        let (name, detail) = self.table_source_label(&source);
        table.page.set_source(&name, &detail);
        self.table_refresh_badge(&table);
        let focus = gtk4::prelude::GtkWindowExt::focus(self);
        let saved_focus = glib::WeakRef::new();
        saved_focus.set(focus.as_ref());
        self.set_mode_header(Some(&table.page.header));
        let panels = self.hide_side_panels();
        table.browsing.replace(Some(BrowseReturn {
            source,
            panels,
            focus: saved_focus,
            selection: snapshot,
            survivors: None,
        }));
        self.imp().state.borrow_mut().scope = ViewScope::Table;
        stack.set_transition_type(gtk4::StackTransitionType::None);
        stack.set_visible_child_name("table");
        table.page.canvas.grab_focus();
    }

    /// The bar's name for a board's source, and its full description.
    fn table_source_label(&self, source: &Source) -> (String, String) {
        let (name, detail) = match &source.scope {
            ViewScope::Workbench(_) => match self.opened_workbench(&source.scope) {
                Some(bench) => (
                    self.bench_label(&bench),
                    format!("Workbench {}", bench.folder.path.display()),
                ),
                None => ("Work".to_owned(), "A Workbench".to_owned()),
            },
            ViewScope::Folder(path) => (
                path.file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.display().to_string()),
                format!("Folder {}", path.display()),
            ),
            ViewScope::Collection(id) => {
                let state = self.imp().state.borrow();
                let name = state
                    .collections
                    .iter()
                    .find(|bucket| bucket.id == *id)
                    .map_or_else(|| "Bucket".to_owned(), |bucket| bucket.name.clone());
                (name.clone(), format!("Bucket {name}"))
            }
            _ => ("Library".to_owned(), "The whole library".to_owned()),
        };
        match source.origin {
            Origin::Whole => (name, detail),
            Origin::Search => (
                format!("Search in {name}"),
                format!("Search results in {detail}"),
            ),
            Origin::Selection => (
                format!("Selected in {name}"),
                format!("The selected images in {detail}"),
            ),
        }
    }

    fn table_busy_probe(&self) -> Option<BusyProbe> {
        self.imp()
            .thumbnail_worker
            .borrow()
            .as_ref()
            .map(|worker| Arc::new(worker.visible_busy_probe()) as BusyProbe)
    }

    pub(super) fn exit_table(&self) {
        let Some(table) = self.table() else { return };
        let Some(saved) = table.browsing.take() else {
            return;
        };
        table
            .return_generation
            .set(table.return_generation.get().wrapping_add(1));
        self.table_save_on_leave(&table);
        if let Some(board) = table.page.canvas.suspend() {
            table.retained.replace(Some((saved.source.clone(), board)));
        }
        self.set_mode_header(None);
        if let Some(stack) = self.imp().content_stack.borrow().as_ref() {
            stack.set_transition_type(gtk4::StackTransitionType::None);
            stack.set_visible_child_name("viewer");
        }
        let first = {
            let mut state = self.imp().state.borrow_mut();
            state.scope = saved.source.scope;
            let AppState {
                ref library,
                ref mut selection,
                ..
            } = *state;
            if let Some(paths) = saved.survivors.as_ref() {
                selection.set_explicit_paths(library, paths.iter().cloned());
            } else {
                selection.restore_snapshot(library, &saved.selection);
            }
            saved.survivors.as_ref().and_then(|paths| {
                paths
                    .iter()
                    .find_map(|path| state.library.index_of_path(path))
            })
        };
        if saved.survivors.is_some() {
            let mirrored = {
                let st = self.imp().state.borrow();
                st.selection.selected_paths_set(&st.library)
            };
            table.mirrored.replace(Some(mirrored));
        }
        self.restore_side_panels(saved.panels);
        if let Some(filmstrip) = self.imp().filmstrip.borrow().as_ref() {
            if let Some(index) = first {
                filmstrip.navigate_to(index);
            }
            filmstrip.refresh_multi_selection_visuals();
        }
        let weak = self.downgrade();
        glib::idle_add_local_once(move || {
            if let Some(window) = weak.upgrade() {
                if !window.table_active() && !is_comparing(window.upcast_ref()) {
                    if let Some(focus) = saved.focus.upgrade().filter(|focus| focus.is_mapped()) {
                        focus.grab_focus();
                    }
                }
            }
        });
    }

    pub(super) fn handle_table_key(
        &self,
        key: gdk4::Key,
        modifiers: gdk4::ModifierType,
    ) -> glib::Propagation {
        let Some(table) = self.table() else {
            return glib::Propagation::Proceed;
        };
        let key = key.to_lower();
        let ctrl = modifiers.contains(gdk4::ModifierType::CONTROL_MASK);
        let shift = modifiers.contains(gdk4::ModifierType::SHIFT_MASK);
        let alt = modifiers.contains(gdk4::ModifierType::ALT_MASK);
        let table_ctrl_alt = ctrl && alt && !shift && matches!(key, gdk4::Key::c | gdk4::Key::g);
        if modifiers.contains(gdk4::ModifierType::SUPER_MASK) || (alt && !table_ctrl_alt) {
            // Keep the filmstrip's Alt+arrows out of the mode, and only allow
            // Table's explicit Ctrl+Alt shortcuts (Copy Files, Crop for Phone).
            return if matches!(key, gdk4::Key::Left | gdk4::Key::Right) {
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            };
        }
        if self.imp().crop_preparing.get() {
            if key == gdk4::Key::Escape {
                self.imp()
                    .crop_request
                    .set(self.imp().crop_request.get().wrapping_add(1));
                self.imp().crop_preparing.set(false);
                table.page.canvas.grab_focus();
            }
            return glib::Propagation::Stop;
        }
        let canvas = &table.page.canvas;
        let button_focused = gtk4::prelude::GtkWindowExt::focus(self)
            .is_some_and(|w| w.is::<gtk4::Button>() || w.is::<gtk4::MenuButton>());
        if matches!(
            key,
            gdk4::Key::Tab | gdk4::Key::ISO_Left_Tab | gdk4::Key::KP_Tab
        ) || (button_focused
            && matches!(
                key,
                gdk4::Key::space | gdk4::Key::KP_Space | gdk4::Key::Return | gdk4::Key::KP_Enter
            ))
        {
            return glib::Propagation::Proceed;
        }
        if canvas.peek_open() {
            canvas.handle_key(key, modifiers);
            return glib::Propagation::Stop;
        }
        match key {
            gdk4::Key::Escape => self.exit_table(),
            gdk4::Key::c if ctrl && shift && !alt => self.table_compare(),
            gdk4::Key::g if ctrl && shift && !alt => self.table_crop(),
            gdk4::Key::g if ctrl && alt && !shift => self.table_crop_phone(),
            gdk4::Key::w if ctrl && shift && !alt => self.table_edit(),
            gdk4::Key::d if ctrl && !shift && !alt => self.table_duplicate(),
            gdk4::Key::e | gdk4::Key::E if ctrl && shift && !alt => self.table_export(),
            gdk4::Key::x if ctrl && !shift && !alt => self.table_cut_files(),
            gdk4::Key::c if ctrl && alt && !shift => self.table_copy_files(),
            gdk4::Key::p if ctrl && shift && !alt => self.request_table_send_home(),
            gdk4::Key::s if ctrl && shift && !alt => self.table_similar(),
            gdk4::Key::F2 if !ctrl && !alt => self.table_rename(),
            gdk4::Key::Delete if !ctrl && !shift && !alt => self.table_trash(),
            gdk4::Key::m if !ctrl && !alt => self.table_map(),
            gdk4::Key::a if !ctrl && !alt => self.table_auto_group(),
            gdk4::Key::b if ctrl && !shift && !alt => {
                if canvas.focused_pile().is_some() {
                    self.table_save_pile_bucket();
                } else {
                    self.table_add_to_bucket();
                }
            }
            gdk4::Key::Menu | gdk4::Key::F10 if !ctrl && (key == gdk4::Key::Menu || shift) => {
                table.page.keyboard_menu()
            }
            _ => {
                if canvas.handle_key(key, modifiers) {
                    return glib::Propagation::Stop;
                }
                // Native tab navigation, activation and pre-existing global
                // controls continue to work. Browse typing stays in Browse.
                return if key.to_unicode().is_some_and(|c| !c.is_control()) {
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                };
            }
        }
        glib::Propagation::Stop
    }

    pub(super) fn table_for_action(&self) -> Option<Rc<TableController>> {
        (self.table_active()
            && !self.has_modal_sheet()
            && self.crop_session().is_none()
            && !self.imp().crop_preparing.get()
            && !self.imp().state.borrow().bucket_migration_pending)
            .then(|| self.table())
            .flatten()
    }

    pub(crate) fn table_can_send_home(&self, paths: &[PathBuf]) -> bool {
        matches!(paths, [path] if matches!(self.work_path_kind(path), WorkPathKind::InWorkbench(_)))
    }

    pub(super) fn request_table_send_home(&self) {
        if let Some(table) = self.table_for_action() {
            let paths = table.page.canvas.selection();
            if table.page.canvas.focused_pile().is_none() && self.table_can_send_home(&paths) {
                self.request_send_home_paths(paths);
            }
        }
    }

    fn table_compare(&self) {
        let Some(table) = self.table_for_action() else {
            return;
        };
        let paths = table.page.canvas.selection();
        if paths.len() > 50 {
            table
                .page
                .canvas
                .show_status("Select up to 50 cards to Compare".into());
            return;
        }
        if paths.len() >= 2 {
            table.page.canvas.close_peek();
            self.enter_compare_mode(paths);
        }
    }

    pub(super) fn return_from_table_compare(&self, survivors: Vec<PathBuf>) {
        let Some(table) = self.table() else { return };
        if let Some(saved) = table.browsing.borrow_mut().as_mut() {
            saved.survivors = Some(survivors.clone());
        }
        self.show_table_page(&table);
        // Nothing looked for new files while Compare was open.
        self.schedule_view_look(root_watch::VIEW_AFTER_ROWS, true);
        table
            .page
            .canvas
            .select_paths(&survivors, survivors.first().map(PathBuf::as_path));

        // The comparison can outlive a file. Filesystem checks stay off GTK.
        let generation = table.return_generation.get().wrapping_add(1);
        table.return_generation.set(generation);
        let weak = self.downgrade();
        let (tx, rx) = async_channel::bounded(1);
        std::thread::spawn(move || {
            let missing: Vec<_> = survivors
                .into_iter()
                .filter(|path| !path.is_file())
                .collect();
            let _ = tx.send_blocking(missing);
        });
        glib::spawn_future_local(async move {
            let Ok(missing) = rx.recv().await else { return };
            let Some(window) = weak.upgrade() else { return };
            let Some(table) = window.table() else { return };
            if table.return_generation.get() == generation {
                window.table_file_presence(&missing, false);
            }
        });
    }

    fn show_table_page(&self, table: &TableController) {
        self.set_mode_header(Some(&table.page.header));
        if let Some(stack) = self.imp().content_stack.borrow().as_ref() {
            stack.set_transition_type(gtk4::StackTransitionType::None);
            stack.set_visible_child_name("table");
        }
        table.page.canvas.grab_focus();
    }

    fn table_peek(&self) {
        if let Some(table) = self.table_for_action() {
            if let Some(path) = table.page.canvas.focused_path() {
                table.page.canvas.peek(path, 0.0);
            }
        }
    }

    fn table_explode(&self) {
        if let Some(table) = self.table_for_action() {
            table.page.canvas.explode();
        }
    }

    fn table_group(&self) {
        if let Some(table) = self.table_for_action() {
            table.page.canvas.group();
        }
    }

    fn table_tidy(&self) {
        if let Some(table) = self.table_for_action() {
            table.page.canvas.tidy();
        }
    }

    fn table_explode_all(&self) {
        if let Some(table) = self.table_for_action() {
            table.page.canvas.explode_all();
        }
    }

    fn table_undo(&self) {
        if let Some(table) = self.table_for_action() {
            table.page.canvas.history(false);
        }
    }

    fn table_redo(&self) {
        if let Some(table) = self.table_for_action() {
            table.page.canvas.history(true);
        }
    }

    fn table_fit_selection(&self) {
        if let Some(table) = self.table_for_action() {
            table.page.canvas.fit_selection();
        }
    }

    fn table_fit_all(&self) {
        if let Some(table) = self.table_for_action() {
            table.page.canvas.fit();
        }
    }

    fn table_map(&self) {
        if let Some(table) = self.table_for_action() {
            table.page.toggle_minimap();
        }
    }

    fn table_place_arrived(&self) {
        if let Some(table) = self.table_for_action() {
            table.page.place_all_arrived();
        }
    }

    fn table_rename(&self) {
        if let Some(table) = self.table_for_action() {
            if table.page.canvas.focused_pile().is_some() {
                table.page.rename_pile();
            } else if let [path] = table.page.canvas.selection().as_slice() {
                self.present_rename_sheet(path.clone());
            }
        }
    }

    fn table_trash(&self) {
        if let Some(table) = self.table_for_action() {
            if table.page.canvas.focused_pile().is_some() {
                table
                    .page
                    .canvas
                    .show_status("Delete trashes cards · Shift+G explodes the pile".into());
            } else {
                self.trash_paths(table.page.canvas.selection());
            }
        }
    }

    fn table_similar(&self) {
        if let Some(table) = self.table_for_action() {
            if table.page.canvas.focused_pile().is_none() {
                let paths = table.page.canvas.selection();
                let [path] = paths.as_slice() else { return };
                self.exit_table();
                self.show_similar(path.clone());
            }
        }
    }

    /// The selected cards, when no pile has the focus.
    fn table_cards(&self) -> Vec<PathBuf> {
        self.table_for_action()
            .filter(|table| table.page.canvas.focused_pile().is_none())
            .map(|table| table.page.canvas.selection())
            .unwrap_or_default()
    }

    /// Edit (D66) from the Table: Browse comes back, then the images go into
    /// workspaces of their own and the first opens on its Table.
    fn table_edit(&self) {
        let paths = self.table_cards();
        if !paths.is_empty() {
            self.exit_table();
            self.send_to_bench(paths, None, true);
        }
    }

    fn table_duplicate(&self) {
        if let [path] = self.table_cards().as_slice() {
            self.duplicate_file(path.clone());
        }
    }

    fn table_export(&self) {
        let paths = self.table_cards();
        if !paths.is_empty() {
            crate::ui::export_dialog::present(self, paths);
        }
    }

    fn table_add_as_edit_of(&self) {
        if let [path] = self.table_cards().as_slice() {
            self.add_as_edit_of(path.clone());
        }
    }

    fn table_add_external_edit(&self) {
        if let [path] = self.table_cards().as_slice() {
            self.add_external_edit(path.clone());
        }
    }

    /// Browse comes back first: the workspace may be gone afterwards.
    fn table_return_original(&self) {
        if let [path] = self.table_cards().as_slice() {
            self.exit_table();
            self.request_return_original_for_path(path.clone());
        }
    }

    fn table_reveal(&self) {
        if let [path] = self.table_cards().as_slice() {
            crate::ui::filmstrip::reveal_in_file_manager(path);
        }
    }

    fn table_copy_files(&self) {
        let paths = self.table_cards();
        if !paths.is_empty() {
            self.copy_files(paths, false);
        }
    }

    fn table_cut_files(&self) {
        let paths = self.table_cards();
        if !paths.is_empty() {
            self.copy_files(paths, true);
        }
    }

    fn table_copy_to_folder(&self) {
        let paths = self.table_cards();
        if !paths.is_empty() {
            self.prompt_transfer_to_folder(paths, false);
        }
    }

    fn table_move_to_folder(&self) {
        let paths = self.table_cards();
        if !paths.is_empty() {
            self.prompt_transfer_to_folder(paths, true);
        }
    }

    fn table_crop(&self) {
        if let Some(table) = self.table_for_action() {
            if table.page.canvas.focused_pile().is_none() {
                let paths = table.page.canvas.selection();
                let [path] = paths.as_slice() else { return };
                crate::ui::crop_mode::start(
                    self,
                    path.clone(),
                    crate::ui::crop_mode::CropStart::Copy { frame: None },
                );
            }
        }
    }

    fn table_crop_phone(&self) {
        if let Some(table) = self.table_for_action() {
            if table.page.canvas.focused_pile().is_none() {
                let paths = table.page.canvas.selection();
                let [path] = paths.as_slice() else { return };
                crate::ui::crop_mode::start(
                    self,
                    path.clone(),
                    crate::ui::crop_mode::CropStart::Phone,
                );
            }
        }
    }

    /// Crop uses the viewer overlay while the Table owns the saved browse state.
    pub(crate) fn show_table_crop(&self) {
        if let Some(stack) = self.imp().content_stack.borrow().as_ref() {
            stack.set_transition_type(gtk4::StackTransitionType::None);
            stack.set_visible_child_name("viewer");
        }
    }

    /// Puts the keyboard on the open Table's canvas.
    pub(crate) fn focus_table_canvas(&self) -> bool {
        self.table()
            .filter(|_| self.table_active())
            .is_some_and(|table| table.page.canvas.grab_focus())
    }

    pub(crate) fn return_from_table_crop(&self) {
        if let Some(table) = self.table() {
            self.show_table_page(&table);
        }
    }

    pub(crate) fn table_crop_created(&self, source: &Path, output: PathBuf, size: (u32, u32)) {
        let enabled = {
            let state = self.imp().state.borrow();
            !path_is_disabled(&output, &state.disabled_folders)
                && state.settings.active_library().is_some_and(|library| {
                    library.roots().iter().any(|root| output.starts_with(root))
                })
        };
        if !enabled {
            return;
        }
        if let Some(table) = self.table() {
            if let Some((_, board)) = table.retained.borrow_mut().as_mut() {
                board.add_copy(source, output.clone(), size);
            }
            table.page.canvas.add_copy(source, output, size);
        }
        self.table_board_edited();
    }

    pub(super) fn refresh_table_files(&self) {
        if let Some(table) = self
            .table()
            .filter(|table| table.browsing.borrow().is_some())
        {
            table.page.canvas.refresh_files();
        }
    }

    pub(super) fn table_has_whole_workbench(&self, id: i64) -> bool {
        self.table().is_some_and(|table| {
            table
                .browsing
                .borrow()
                .as_ref()
                .is_some_and(|saved| saved.source.identity == BoardIdentity::Bench(id))
        })
    }

    pub(super) fn table_browse_scope(&self) -> Option<ViewScope> {
        self.table()?
            .browsing
            .borrow()
            .as_ref()
            .map(|saved| saved.source.scope.clone())
    }

    /// The kept (retained) board's view of `path`, for tests.
    #[cfg(test)]
    pub(super) fn retained_card_live(&self, path: &Path) -> Option<bool> {
        let table = self.table()?;
        let retained = table.retained.borrow();
        retained.as_ref()?.1.is_live_path(path)
    }

    pub(super) fn table_file_presence(&self, paths: &[PathBuf], live: bool) {
        let Some(table) = self.table() else { return };
        for path in paths {
            if let Some((_, board)) = table.retained.borrow_mut().as_mut() {
                board.set_live(path, live);
            }
            table.page.canvas.set_live(path, live);
            if !live {
                if let Some(saved) = table.browsing.borrow_mut().as_mut() {
                    saved.selection.paths.remove(path);
                    if saved.selection.anchor.as_deref() == Some(path.as_path()) {
                        saved.selection.anchor = None;
                    }
                    if saved.selection.preview.as_deref() == Some(path.as_path()) {
                        saved.selection.preview = None;
                    }
                    if let Some(survivors) = saved.survivors.as_mut() {
                        survivors.retain(|p| p != path);
                    }
                }
            }
        }
        if !live {
            table.page.remove_arrived(paths);
        }
        self.table_board_edited();
    }

    pub(super) fn table_file_renamed(&self, old: &Path, new: &Path) {
        let Some(table) = self.table() else { return };
        if let Some((source, board)) = table.retained.borrow_mut().as_mut() {
            if board.rename_path(old, new.to_path_buf()).is_some() {
                source.rename_path(old, new);
            }
        }
        table.page.canvas.rename_path(old, new.to_path_buf());
        if let Some(saved) = table.browsing.borrow_mut().as_mut() {
            saved.source.rename_path(old, new);
            if saved.selection.paths.remove(old) {
                saved.selection.paths.insert(new.to_path_buf());
            }
            if saved.selection.anchor.as_deref() == Some(old) {
                saved.selection.anchor = Some(new.to_path_buf());
            }
            if saved.selection.preview.as_deref() == Some(old) {
                saved.selection.preview = Some(new.to_path_buf());
            }
            if let Some(paths) = &mut saved.survivors {
                for path in paths.iter_mut().filter(|p| *p == old) {
                    *path = new.to_path_buf();
                }
            }
        };
        self.table_board_edited();
    }

    pub(super) fn leave_table_for_scope_change(&self) {
        if self.table_active() {
            if let Some(crop) = self.crop_session() {
                crop.close();
            }
            self.exit_table();
        } else if self.imp().state.borrow().compare_return_target == CompareReturnTarget::Table {
            if let Some(page) = self.imp().compare_page.borrow().clone() {
                page.close();
            }
            self.exit_table();
        }
        if let Some(table) = self.table() {
            table.retained.take();
        }
    }
}

impl Source {
    fn rename_path(&mut self, old: &Path, new: &Path) {
        if let Some(members) = self.members.as_mut() {
            if members.remove(old) {
                members.insert(new.to_path_buf());
            }
        }
    }
}

#[cfg(test)]
mod board_identity_tests {
    use super::*;

    #[test]
    fn only_a_complete_unfiltered_workbench_persists() {
        let workbench = ViewScope::Workbench(7);
        assert!(matches!(
            board_identity(&workbench, false, false, false),
            BoardIdentity::Bench(7)
        ));
        for (searching, subset, loading) in [
            (true, false, false),
            (false, true, false),
            (false, false, true),
        ] {
            assert!(matches!(
                board_identity(&workbench, searching, subset, loading),
                BoardIdentity::Session
            ));
        }
        for scope in [
            ViewScope::Collection(7),
            ViewScope::Folder("/Work/Peak".into()),
            ViewScope::Search,
        ] {
            assert!(matches!(
                board_identity(&scope, false, false, false),
                BoardIdentity::Session
            ));
        }
    }
}
