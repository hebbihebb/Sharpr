//! Table Mode owns the browsing return state and one session-only board.
use super::*;
use crate::ui::table::canvas::{BoardSession, CardMeta};
use crate::ui::table::lane::BusyProbe;
use crate::ui::table_page::TablePage;
use std::collections::HashSet;

#[derive(Clone, PartialEq)]
struct Source {
    library: Option<String>,
    scope: ViewScope,
    members: Option<HashSet<PathBuf>>,
}

struct BrowseReturn {
    source: Source,
    panels: SidePanels,
    focus: glib::WeakRef<gtk4::Widget>,
    selection: HashSet<PathBuf>,
    selection_explicit: bool,
    survivors: Option<Vec<PathBuf>>,
}

pub(super) struct TableController {
    pub(super) page: TablePage,
    browsing: RefCell<Option<BrowseReturn>>,
    retained: RefCell<Option<(Source, BoardSession)>>,
    mirrored: RefCell<Option<HashSet<PathBuf>>>,
    return_generation: Cell<u64>,
    /// The open board's Workbench persistence; `None` for session-only boards.
    pub(super) persist: RefCell<Option<super::table_workbench::Persist>>,
    pub(super) saver: RefCell<Option<super::table_workbench::Saver>>,
    /// Bumped when a new board opens, so late worker replies are dropped.
    pub(super) load_generation: Cell<u64>,
    pub(super) labels_running: Cell<bool>,
    /// The label model couldn't run this session; don't keep trying.
    pub(super) labels_unavailable: Cell<bool>,
}

impl SharprWindow {
    pub(super) fn setup_table(&self) -> Rc<TableController> {
        let table = Rc::new(TableController {
            page: TablePage::new(),
            browsing: RefCell::new(None),
            retained: RefCell::new(None),
            mirrored: RefCell::new(None),
            return_generation: Cell::new(0),
            persist: RefCell::new(None),
            saver: RefCell::new(None),
            load_generation: Cell::new(0),
            labels_running: Cell::new(false),
            labels_unavailable: Cell::new(false),
        });
        self.imp().table.replace(Some(table.clone()));
        let weak = self.downgrade();
        table.page.canvas.set_edit_handler(Some(Rc::new(move || {
            if let Some(window) = weak.upgrade() {
                window.table_board_edited();
            }
        })));

        for (name, apply) in [
            ("table", Self::toggle_table as fn(&Self)),
            ("table-compare", Self::table_compare),
            ("table-crop", Self::table_crop),
            ("table-rename", Self::table_rename),
            ("table-trash", Self::table_trash),
            ("table-similar", Self::table_similar),
            ("table-peek", Self::table_peek),
            ("table-explode", Self::table_explode),
            ("table-fit-selection", Self::table_fit_selection),
            ("table-auto-group", Self::table_auto_group),
            ("table-fold", Self::table_fold),
            ("table-save-pile-bucket", Self::table_save_pile_bucket),
        ] {
            let action = gio::SimpleAction::new(name, None);
            if name == "table-compare" {
                action.set_enabled(false);
                table.page.canvas.bind_compare_action(&action);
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
        shortcuts.set_scope(gtk4::ShortcutScope::Managed);
        shortcuts.add_shortcut(gtk4::Shortcut::new(
            gtk4::ShortcutTrigger::parse_string("<Alt>t"),
            Some(gtk4::NamedAction::new("win.table")),
        ));
        self.add_controller(shortcuts);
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
        if self.visible_dialog().is_some()
            || self.crop_session().is_some()
            || self.imp().crop_preparing.get()
        {
            return;
        }
        if self.table_active() {
            self.exit_table();
        } else if !file_actions_blocked(self.upcast_ref()) {
            self.enter_table();
        }
    }

    fn enter_table(&self) {
        let Some(table) = self.table() else { return };
        let Some(stack) = self.imp().content_stack.borrow().clone() else {
            return;
        };
        if stack.visible_child_name().as_deref() != Some("viewer") {
            return;
        }
        let workbench = self.selected_workbench();
        let (mut source, images, selected, explicit, focus_path) = {
            let state = self.imp().state.borrow();
            let selected = state.selected_paths.clone();
            let multi = selected.len() >= 2;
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
                        || multi && !selected.contains(&path)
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
            let members = (multi
                || !matches!(
                    state.scope,
                    ViewScope::Folder(_) | ViewScope::Collection(_) | ViewScope::Workbench(_)
                ))
            .then(|| images.iter().map(|(path, _)| path.clone()).collect());
            let source = Source {
                library: state
                    .settings
                    .active_library()
                    .map(|library| library.id.clone()),
                scope: state.scope.clone(),
                members,
            };
            (
                source,
                images,
                selected,
                state.selection_explicit,
                state.library.selected_entry().map(|entry| entry.path()),
            )
        };
        if images.is_empty() && table.retained.borrow().is_none() {
            return;
        }
        let retained = table.retained.take().filter(|(saved, _)| {
            saved == &source
                || (saved.library == source.library
                    && saved.scope == source.scope
                    && table.mirrored.borrow().as_ref() == Some(&selected))
        });
        let busy = self.table_busy_probe();
        if let Some((saved, board)) = retained {
            source = saved;
            table.page.canvas.resume(board, busy);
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
            let persistent = workbench
                .filter(|w| source.scope == ViewScope::Workbench(w.id) && source.members.is_none());
            self.table_board_opened(&table, persistent);
        }

        let focus = gtk4::prelude::GtkWindowExt::focus(self);
        let saved_focus = glib::WeakRef::new();
        saved_focus.set(focus.as_ref());
        self.set_mode_header(Some(&table.page.header));
        let panels = self.hide_side_panels();
        table.browsing.replace(Some(BrowseReturn {
            source,
            panels,
            focus: saved_focus,
            selection: selected,
            selection_explicit: explicit,
            survivors: None,
        }));
        self.imp().state.borrow_mut().scope = ViewScope::Table;
        stack.set_transition_type(gtk4::StackTransitionType::None);
        stack.set_visible_child_name("table");
        table.page.canvas.grab_focus();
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
            state.selection_explicit = saved.selection_explicit || saved.survivors.is_some();
            state.selected_paths = saved.survivors.as_ref().map_or(saved.selection, |paths| {
                paths
                    .iter()
                    .filter(|path| state.library.index_of_path(path).is_some())
                    .cloned()
                    .collect()
            });
            saved.survivors.as_ref().and_then(|paths| {
                paths
                    .iter()
                    .find_map(|path| state.library.index_of_path(path))
            })
        };
        if saved.survivors.is_some() {
            table
                .mirrored
                .replace(Some(self.imp().state.borrow().selected_paths.clone()));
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
        if modifiers.intersects(gdk4::ModifierType::SUPER_MASK | gdk4::ModifierType::ALT_MASK) {
            // Keep the filmstrip's Alt+arrows out of the mode.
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
        if canvas.peek_open() {
            canvas.handle_key(key, modifiers);
            return glib::Propagation::Stop;
        }
        match key {
            gdk4::Key::Escape => self.exit_table(),
            gdk4::Key::c if ctrl && shift => self.table_compare(),
            gdk4::Key::g if ctrl && shift => self.table_crop(),
            gdk4::Key::p if ctrl && shift => self.request_send_home_paths(canvas.selection()),
            gdk4::Key::s if ctrl && shift => self.table_similar(),
            gdk4::Key::F2 if !ctrl => self.table_rename(),
            gdk4::Key::Delete if !ctrl && !shift => self.table_trash(),
            gdk4::Key::m if !ctrl => table.page.toggle_minimap(),
            gdk4::Key::a if !ctrl => self.table_auto_group(),
            gdk4::Key::b if ctrl && !shift => self.table_save_pile_bucket(),
            gdk4::Key::Menu | gdk4::Key::F10 if !ctrl && (key == gdk4::Key::Menu || shift) => {
                table.page.keyboard_menu()
            }
            gdk4::Key::space
                if gtk4::prelude::GtkWindowExt::focus(self)
                    .is_some_and(|w| w.is::<gtk4::Button>()) =>
            {
                return glib::Propagation::Proceed;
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
            && self.visible_dialog().is_none()
            && self.crop_session().is_none()
            && !self.imp().crop_preparing.get()
            && !self.imp().state.borrow().bucket_migration_pending)
            .then(|| self.table())
            .flatten()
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

    fn table_fit_selection(&self) {
        if let Some(table) = self.table_for_action() {
            table.page.canvas.fit_selection();
        }
    }

    fn table_rename(&self) {
        if let Some(table) = self.table_for_action() {
            if table.page.canvas.focused_pile().is_some() {
                table.page.rename_pile();
            } else if let Some(path) = table.page.canvas.focused_path() {
                self.present_rename_sheet(path);
            }
        }
    }

    fn table_trash(&self) {
        if let Some(table) = self.table_for_action() {
            if table.page.canvas.focused_pile().is_some() {
                table.page.canvas.explode();
            } else {
                self.trash_paths(table.page.canvas.selection());
            }
        }
    }

    fn table_similar(&self) {
        if let Some(table) = self.table_for_action() {
            if let Some(path) = table.page.canvas.focused_path() {
                self.exit_table();
                self.show_similar(path);
            }
        }
    }

    fn table_crop(&self) {
        if let Some(table) = self.table_for_action() {
            if let Some(path) = table.page.canvas.focused_path() {
                crate::ui::crop_mode::start(self, path, None);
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

    pub(super) fn table_browse_scope(&self) -> Option<ViewScope> {
        self.table()?
            .browsing
            .borrow()
            .as_ref()
            .map(|saved| saved.source.scope.clone())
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
                    saved.selection.remove(path);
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
            if saved.selection.remove(old) {
                saved.selection.insert(new.to_path_buf());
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
