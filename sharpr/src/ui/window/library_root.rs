//! The library's roots (D32, D41): change the first, add more, forget one.
//! All of them keep the active library's identity and stored data; nothing
//! here touches a file.
use super::*;

type RootChange = fn(&SharprWindow, PathBuf) -> Result<bool, String>;

impl SharprWindow {
    pub(super) fn setup_library_root(&self) {
        self.add_root_chooser_action(
            "choose-library-root",
            "Open Library Root",
            SharprWindow::change_library_root,
            "Library root changed",
        );
        self.add_root_chooser_action(
            "add-library-root",
            "Add Library Root",
            SharprWindow::add_library_root,
            "Library root added",
        );

        let remove = gio::SimpleAction::new("remove-library-root", Some(glib::VariantTy::STRING));
        let weak = self.downgrade();
        remove.connect_activate(move |_, target| {
            let Some(window) = weak.upgrade() else { return };
            let Some(root) = target.and_then(|t| t.get::<String>()).map(PathBuf::from) else {
                return;
            };
            let message = match window.remove_library_root(&root) {
                Ok(true) => format!(
                    "Removed “{}” from the library; its files are untouched",
                    root.file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_else(|| root.display().to_string())
                ),
                Ok(false) => return,
                Err(error) => error,
            };
            window.add_receipt(crate::ui::receipt::Receipt::new(&message));
        });
        self.add_action(&remove);
    }

    pub(super) fn library_root_chooser_allowed(&self) -> bool {
        self.browse_live()
            || (!file_actions_blocked(self.upcast_ref())
                && self
                    .sheet_host()
                    .is_some_and(|host| host.name() == Some(crate::ui::preferences::NAME)))
    }

    /// A folder chooser action whose choice is checked on a worker and then
    /// handed to `apply`.
    fn add_root_chooser_action(
        &self,
        name: &str,
        title: &'static str,
        apply: RootChange,
        done: &'static str,
    ) {
        let action = gio::SimpleAction::new(name, None);
        let weak = self.downgrade();
        action.connect_activate(move |_, _| {
            let Some(window) = weak.upgrade() else { return };
            if !window.library_root_chooser_allowed() {
                return;
            }
            let chooser = gtk4::FileDialog::new();
            chooser.set_title(title);
            let previous = window
                .app_state()
                .borrow()
                .settings
                .active_library()
                .cloned();
            if let Some(library) = previous.as_ref() {
                chooser.set_initial_folder(Some(&gio::File::for_path(&library.root)));
            }
            let weak = window.downgrade();
            chooser.select_folder(Some(&window), None::<&gio::Cancellable>, move |result| {
                let Ok(file) = result else { return };
                let Some(root) = file.path() else { return };
                crate::ui::collection_dialogs::run_collection_write(
                    move || {
                        if root.is_dir() {
                            Ok(root)
                        } else {
                            Err("Choose an available local folder".into())
                        }
                    },
                    move |result| {
                        let Some(window) = weak.upgrade() else { return };
                        // A second choice or a mode entered during the native
                        // chooser must not be replaced by its delayed response.
                        if window.app_state().borrow().settings.active_library()
                            != previous.as_ref()
                            || file_actions_blocked(window.upcast_ref())
                        {
                            return;
                        }
                        match result.and_then(|root| apply(&window, root)) {
                            Ok(true) => window.add_receipt(crate::ui::receipt::Receipt::new(done)),
                            Ok(false) => {}
                            Err(error) => {
                                window.add_receipt(crate::ui::receipt::Receipt::new(&error))
                            }
                        }
                    },
                );
            });
        });
        self.add_action(&action);
    }

    /// Changes the first root. The chooser validates directory availability
    /// on its worker first.
    pub(crate) fn change_library_root(&self, root: PathBuf) -> Result<bool, String> {
        if self
            .app_state()
            .borrow()
            .settings
            .active_library()
            .is_some_and(|library| library.root == root)
        {
            return Ok(true);
        }
        self.edit_library_roots(
            move |settings| settings.set_single_library_root(root),
            "Library root changed".into(),
        )
    }

    /// Adds another root, listed below the others (D41).
    pub(crate) fn add_library_root(&self, root: PathBuf) -> Result<bool, String> {
        self.edit_library_roots(
            move |settings| settings.add_library_root(root),
            "Library root added".into(),
        )
    }

    /// Forgets a root. Its files, fingerprints, vectors and bucket rows stay;
    /// its bucket members are hidden until the root is added back.
    pub(crate) fn remove_library_root(&self, root: &Path) -> Result<bool, String> {
        let root = root.to_path_buf();
        let message = format!(
            "Removed “{}” from the library; its files are untouched",
            root.display()
        );
        self.edit_library_roots(move |settings| settings.remove_library_root(&root), message)
    }

    /// Applies a change to the roots, then shows the library afresh: browse
    /// results are retired, thumbnail requests invalidated, the sidebar
    /// rescanned and new fingerprint and visual-index scopes requested.
    fn edit_library_roots(
        &self,
        edit: impl FnOnce(&mut crate::config::AppSettings) -> Result<(), String> + 'static,
        done: String,
    ) -> Result<bool, String> {
        if file_actions_blocked(self.upcast_ref()) {
            return Err("Finish the current review or crop first".into());
        }
        let service = self.imp().fingerprints.borrow().clone();
        let gate = service.as_ref().map(|service| service.scope_gate());
        let _guard = match gate.as_ref().map(|gate| gate.try_lock()) {
            Some(Err(std::sync::TryLockError::WouldBlock)) => {
                let weak = self.downgrade();
                glib::timeout_add_local_once(std::time::Duration::from_millis(16), move || {
                    let Some(window) = weak.upgrade() else { return };
                    match window.edit_library_roots(edit, done.clone()) {
                        Ok(true) => window.add_receipt(crate::ui::receipt::Receipt::new(&done)),
                        Ok(false) => {}
                        Err(error) => window.add_receipt(crate::ui::receipt::Receipt::new(&error)),
                    }
                });
                return Ok(false);
            }
            Some(Err(std::sync::TryLockError::Poisoned(error))) => Some(error.into_inner()),
            Some(Ok(guard)) => Some(guard),
            None => None,
        };
        if let Some(service) = service.as_ref() {
            service.invalidate();
        }
        {
            let state = self.app_state();
            let mut state = state.borrow_mut();
            edit(&mut state.settings)?;
            state.scope = ViewScope::Search;
            state.selected_paths.clear();
            state.selection_explicit = false;
            let _ = state.library.load_virtual(&[]);
        }
        drop(_guard);
        self.clear_inline_search(true);
        self.bump_thumbnail_generation("library.root");
        self.complete_thumbnail_ops();
        if let Some(viewer) = self.imp().viewer.borrow().as_ref() {
            viewer.clear();
        }
        if let Some(strip) = self.imp().filmstrip.borrow().as_ref() {
            strip.reset_selection_anchor();
            strip.refresh();
            strip.refresh_multi_selection_visuals();
        }
        if let Some(sidebar) = self.imp().sidebar.borrow().as_ref() {
            sidebar.refresh_active_library(self.app_state());
        }
        if let Some(refresh) = self.imp().refresh_sidebar_collections_cb.borrow().as_ref() {
            refresh();
        }
        let folder = self.app_state().borrow().settings.last_folder.clone();
        if let (Some(folder), Some(open)) = (folder, self.imp().open_folder_cb.borrow().as_ref()) {
            open(folder);
        }
        self.library_scope_changed();
        self.update_empty_title();
        Ok(true)
    }
}
