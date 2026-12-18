//! Presents the window before the backed-up bench upgrades run.
use super::*;

impl SharprWindow {
    pub(super) fn start_bucket_upgrade(&self) {
        let (index, tags, library, originals) = {
            let state = self.app_state();
            let state = state.borrow();
            if !state.bucket_migration_pending {
                if let Some(vault) = state.originals.clone() {
                    let (tx, rx) = async_channel::bounded(1);
                    std::thread::spawn(move || {
                        vault.recover();
                        vault.clear_dropped();
                        let _ = tx.send_blocking(());
                    });
                    let weak = self.downgrade();
                    glib::MainContext::default().spawn_local(async move {
                        let _ = rx.recv().await;
                        if let Some(window) = weak.upgrade() {
                            window.start_versions();
                        }
                    });
                }
                return;
            }
            (
                state
                    .library_index
                    .clone()
                    .expect("pending upgrade has an index"),
                state.tags.clone(),
                state.settings.active_library_id.clone(),
                state.originals.clone(),
            )
        };
        let stack = self
            .imp()
            .content_stack
            .borrow()
            .clone()
            .expect("startup runs after the content stack is built");
        let spinner = gtk4::Spinner::new();
        spinner.start();
        spinner.set_size_request(24, 24);
        let (status, _, _) = crate::ui::sheets::status_panel(
            "Preparing library…",
            Some("Checking your benches. Your pictures stay unchanged."),
            Some(&spinner),
        );
        stack.add_named(&status, Some("initializing"));
        stack.set_visible_child_name("initializing");
        if let Some(sidebar) = self.imp().sidebar.borrow().as_ref() {
            sidebar.set_sensitive(false);
            sidebar.imp().bucket_box.set_sensitive(false);
        }
        if let Some(strip) = self.imp().filmstrip.borrow().as_ref() {
            strip.set_sensitive(false);
        }
        let weak = self.downgrade();
        glib::idle_add_local_once(move || {
            let Some(window) = weak.upgrade() else { return };
            let operation = window.app_state().borrow().ops.add("Preparing benches…");
            let (tx, rx) = async_channel::bounded(1);
            std::thread::spawn(move || {
                let backups = dirs::data_local_dir()
                    .unwrap_or_else(|| PathBuf::from("."))
                    .join("sharpr/backups");
                let result = match &tags {
                    Some(tags) => crate::buckets::migrate(&index, tags, &backups).map(|_| ()),
                    None => match index.is_membership_migrated() {
                        Ok(true) => Ok(()),
                        Ok(false) => {
                            Err("The tag database is needed to upgrade bench membership".into())
                        }
                        Err(error) => Err(error.to_string()),
                    },
                }
                .and_then(|()| index.migrate_workbenches())
                .and_then(|()| crate::buckets::flatten(&index, &backups).map(|_| ()));
                if let (true, Some(library)) = (result.is_ok(), library) {
                    let _ = index.assign_orphan_collections(&library);
                }
                let mut notices = Vec::new();
                // A save that was cut off is finished or undone first.
                if let Some(vault) = originals {
                    notices.extend(vault.recover());
                    vault.clear_dropped();
                    if result.is_ok() {
                        crate::edit::update_index(&vault, &index);
                    }
                }
                let _ = tx.send_blocking((result, notices));
            });
            let weak = window.downgrade();
            glib::MainContext::default().spawn_local(async move {
                let (result, notices) = rx.recv().await.unwrap_or_else(|_| {
                    (Err("Library upgrade worker stopped".into()), Vec::new())
                });
                let Some(window) = weak.upgrade() else { return };
                let error = result.err();
                {
                    let state = window.app_state();
                    let mut state = state.borrow_mut();
                    state.bucket_migration_pending = false;
                    state.bucket_migration_error = error.clone();
                }
                if let Some(sidebar) = window.imp().sidebar.borrow().as_ref() {
                    sidebar.set_sensitive(true);
                    sidebar.imp().bucket_box.set_sensitive(error.is_none());
                }
                if let Some(strip) = window.imp().filmstrip.borrow().as_ref() { strip.set_sensitive(true); }
                if let Some(error) = error {
                    operation.fail(error.clone());
                    crate::bench_error!("buckets.migrate.fail", serde_json::json!({"error":error}));
                    let receipt = crate::ui::receipt::Receipt::new(&format!("Benches could not be upgraded, so they can’t be changed yet. Nothing was lost: {error}"));
                    receipt.set_timeout(0);
                    window.add_receipt(receipt);
                } else {
                    operation.complete();
                }
                if let Some(stack) = window.imp().content_stack.borrow().as_ref() {
                    stack.set_visible_child_name("welcome");
                    stack.remove(&status);
                }
                if let Some(refresh) = window.imp().refresh_sidebar_collections_cb.borrow().clone() { refresh(); }
                let folder = window.app_state().borrow().settings.last_folder.clone()
                    .or_else(|| window.imp().sidebar.borrow().as_ref().and_then(|s| s.first_folder_path()));
                if let (Some(folder), Some(open)) = (folder, window.imp().open_folder_cb.borrow().clone()) { open(folder); }
                for message in notices {
                    let receipt = crate::ui::receipt::Receipt::new(&message);
                    receipt.set_timeout(0);
                    window.add_receipt(receipt);
                }
                window.library_scope_changed();
                window.start_versions();
            });
        });
    }
}
