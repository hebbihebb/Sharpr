//! The benches in the sidebar: creating, opening, renaming, recolouring and
//! deleting them, and taking pictures off one. Wired once from `SharprWindow::setup`.
use super::*;

impl SharprWindow {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn setup_bucket_sidebar(
        &self,
        state: &Rc<RefCell<AppState>>,
        sidebar: &SidebarPane,
        filmstrip: &FilmstripPane,
        viewer: &ViewerPane,
        content_stack: &gtk4::Stack,
        receipt_line: &crate::ui::receipt::ReceiptLine,
        refresh_sidebar_collections: impl Fn() + Clone + 'static,
    ) {
        // The + button makes a bench.
        {
            let state_c = state.clone();
            let receipt_line_c = receipt_line.clone();
            let refresh_c = refresh_sidebar_collections.clone();
            let window_weak = self.downgrade();
            sidebar.connect_collection_add_requested(move || {
                let Some(win) = window_weak.upgrade() else {
                    return;
                };
                show_new_collection_dialog(
                    win.upcast(),
                    String::new(),
                    state_c.clone(),
                    receipt_line_c.clone(),
                    refresh_c.clone(),
                );
            });
        }

        // Collection row selected → load as virtual view.
        {
            let filmstrip_c = filmstrip.clone();
            let viewer_c = viewer.clone();
            let sidebar_c = sidebar.clone();
            let state_c = state.clone();
            let content_stack = content_stack.clone();
            let receipt_line_c = receipt_line.clone();
            let window_weak = self.downgrade();
            sidebar.connect_collection_selected(move |id| {
                let Some(win) = window_weak.upgrade() else {
                    return;
                };
                if !win.browse_live() {
                    return;
                }
                win.retire_other_table_source(&ViewScope::Collection(id));
                win.leaving(&ViewScope::Collection(id));
                let _ = win.bump_thumbnail_generation("collection.load");
                win.complete_thumbnail_ops();
                win.clear_inline_search(true);
                content_stack.set_visible_child_name("viewer");
                let generation = win.imp().bucket_open_generation.get().wrapping_add(1);
                win.imp().bucket_open_generation.set(generation);
                win.imp().bucket_open_pending.set(Some(generation));
                {
                    let mut state = state_c.borrow_mut();
                    state.scope = ViewScope::Collection(id);
                    state.bucket_members = None;
                }
                apply_scope_to_sidebar(&ViewScope::Collection(id), &sidebar_c);
                win.imp().bucket_open_error.replace(None);
                win.update_empty_title();
                let (index, vault, active_roots, disabled) = {
                    let state = state_c.borrow();
                    (
                        state.library_index.clone(),
                        state.originals.clone(),
                        state.settings.library_roots(),
                        state.disabled_folders.clone(),
                    )
                };
                let started = std::time::Instant::now();
                // Membership needs a database query and a file check per member,
                // so it runs on a worker instead of the GTK thread.
                let (tx, rx) = async_channel::bounded(1);
                std::thread::spawn(move || {
                    let result = (|| -> Result<crate::buckets::BucketView, String> {
                        let Some(index) = index else {
                            return Err("the library database is unavailable".into());
                        };
                        crate::buckets::bench(
                            &index,
                            vault.as_deref(),
                            id,
                            &active_roots,
                            &disabled,
                        )
                    })();
                    let _ = tx.send_blocking(result);
                });
                let filmstrip_c = filmstrip_c.clone();
                let viewer_c = viewer_c.clone();
                let state_c = state_c.clone();
                let receipt_line_c = receipt_line_c.clone();
                let window_weak = window_weak.clone();
                glib::MainContext::default().spawn_local(async move {
                    let Ok(result) = rx.recv().await else { return };
                    let Some(win) = window_weak.upgrade() else {
                        return;
                    };
                    if win.imp().bucket_open_pending.get() == Some(generation) {
                        win.imp().bucket_open_pending.set(None);
                    }
                    if win.imp().bucket_open_generation.get() != generation
                        || state_c.borrow().scope != ViewScope::Collection(id)
                    {
                        return;
                    }
                    let read = result.is_ok();
                    let paths = match result {
                        // Missing members are told about once, when a
                        // fingerprint pass drops them (D42), not on every open.
                        Ok(view) => view.paths,
                        Err(error) => {
                            // Said in the filmstrip too, never as an empty bucket.
                            win.imp()
                                .bucket_open_error
                                .replace(Some((id, error.clone())));
                            receipt_line_c.add_receipt(crate::ui::receipt::Receipt::new(&format!(
                                "Could not open the bench: {error}"
                            )));
                            Vec::new()
                        }
                    };
                    state_c.borrow_mut().bucket_members =
                        Some((id, paths.iter().cloned().collect()));
                    win.update_empty_title();
                    state_c.borrow_mut().selection.reset_for_scope_change();
                    load_virtual_async(&state_c, &paths);
                    crate::bench_event!(
                        "collection.load",
                        serde_json::json!({
                            "collection_id": id,
                            "path_count": paths.len(),
                            "duration_ms": crate::bench::duration_ms(started),
                        }),
                    );
                    filmstrip_c.refresh_virtual();
                    filmstrip_c.refresh_multi_selection_visuals();
                    let has_first = state_c.borrow().library.entry_at(0).is_some();
                    if has_first {
                        let first = win
                            .returning_preview()
                            .and_then(|path| state_c.borrow().library.index_of_path(&path))
                            .unwrap_or(0);
                        state_c.borrow_mut().library.selected_index = Some(first);
                        filmstrip_c.navigate_to(first);
                    } else {
                        // The filmstrip says the bucket is empty, in place.
                        viewer_c.clear();
                    }
                    if read {
                        win.place_opened(&ViewScope::Collection(id));
                    } else {
                        win.place_failed(&ViewScope::Collection(id));
                    }
                    win.finish_table_source(&ViewScope::Collection(id));
                    if !win.browse_live() {
                        return;
                    }
                    // Run what was typed while the bucket was loading.
                    let query = win
                        .imp()
                        .inline_search_entry
                        .borrow()
                        .as_ref()
                        .map(|e| e.text().to_string())
                        .unwrap_or_default();
                    if !query.trim().is_empty() || win.imp().browse_options.borrow().has_filters() {
                        win.run_scoped_search(query);
                    }
                    win.place_settled(&ViewScope::Collection(id), false);
                });
            });
        }

        // Collection row context actions.
        {
            let state_c = state.clone();
            let receipt_line_c = receipt_line.clone();
            let refresh_c = refresh_sidebar_collections.clone();
            let window_weak = self.downgrade();
            sidebar.connect_collection_rename_requested(move |id| {
                let Some(win) = window_weak.upgrade() else {
                    return;
                };
                show_rename_collection_dialog(
                    win.upcast(),
                    id,
                    state_c.clone(),
                    receipt_line_c.clone(),
                    refresh_c.clone(),
                );
            });
        }

        {
            let state_c = state.clone();
            let receipt_line_c = receipt_line.clone();
            let refresh_c = refresh_sidebar_collections.clone();
            let window_weak = self.downgrade();
            sidebar.connect_collection_color_requested(move |id| {
                let Some(win) = window_weak.upgrade() else {
                    return;
                };
                show_change_color_dialog(
                    win.upcast(),
                    id,
                    state_c.clone(),
                    receipt_line_c.clone(),
                    refresh_c.clone(),
                );
            });
        }

        // Delete collection → update DB → clear if active → refresh sidebar.
        {
            let filmstrip_c = filmstrip.clone();
            let viewer_c = viewer.clone();
            let state_c = state.clone();
            let receipt_line_c = receipt_line.clone();
            let refresh_c = refresh_sidebar_collections.clone();
            sidebar.connect_collection_delete_requested(move |id| {
                let idx = { state_c.borrow().library_index.clone() };
                if let Some(idx) = idx {
                    let scope = state_c.borrow().scope.clone();
                    let worker_scope = scope.clone();
                    let state = state_c.clone();
                    let refresh = refresh_c.clone();
                    let receipt = receipt_line_c.clone();
                    let viewer = viewer_c.clone();
                    let filmstrip = filmstrip_c.clone();
                    crate::ui::collection_dialogs::run_collection_write(
                        move || {
                            idx.delete_collection(id).map_err(|e| e.to_string())?;
                            if let ViewScope::Collection(active) = worker_scope {
                                return Ok(idx
                                    .collection(active)
                                    .map_err(|e| e.to_string())?
                                    .is_none());
                            }
                            Ok(false)
                        },
                        move |result| match result {
                            Ok(deleted_active) => {
                                crate::bench_event!(
                                    "collection.delete",
                                    serde_json::json!({"id":id})
                                );
                                if deleted_active && state.borrow().scope == scope {
                                    {
                                        let mut st = state.borrow_mut();
                                        st.scope = ViewScope::Search;
                                        st.selection.reset_for_scope_change();
                                    }
                                    load_virtual_async(&state, &[]);
                                    viewer.clear();
                                    filmstrip.refresh_virtual();
                                    filmstrip.refresh_multi_selection_visuals();
                                }
                                refresh();
                            }
                            Err(error) => receipt.add_receipt(crate::ui::receipt::Receipt::new(
                                &format!("Could not delete the bench: {error}"),
                            )),
                        },
                    );
                }
            });
        }
    }

    /// Delete takes pictures off the open bench; anywhere else, and in a
    /// search, it moves them to the trash.
    pub(super) fn delete_pressed(&self, paths: Vec<PathBuf>) {
        let scope = self.imp().state.borrow().scope.clone();
        match scope {
            ViewScope::Collection(id) if !self.browse_has_search() => {
                self.remove_from_bench(id, paths)
            }
            _ => self.trash_paths(paths),
        }
    }

    /// Takes `paths` off bench `id`. Their files stay where they are.
    pub(crate) fn remove_from_bench(&self, id: i64, paths: Vec<PathBuf>) {
        if paths.is_empty() {
        } else if id == crate::buckets::UNDECIDED {
            self.decide_versions_of(paths);
        } else {
            self.change_collection_tags(id, paths, true);
        }
    }

    /// Cards follow the bench on the Table: what left goes at once, what was
    /// added waits in the Arrived tray.
    pub(super) fn bench_changed(&self, id: i64, paths: &[PathBuf], removed: bool) {
        if !self.table_has_whole_bench(id) {
            return;
        }
        self.table_file_presence(paths, !removed);
        if removed {
            self.drop_paths_from_view(paths);
        } else {
            self.table_files_arrived(paths.to_vec());
        }
    }
}
