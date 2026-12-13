//! Bucket membership writes finish before success feedback, outside GTK.
use super::*;

impl SharprWindow {
    /// Share the bucket picker and writer between Browse and Table.
    pub(super) fn pick_buckets_for_paths(
        &self,
        paths: Vec<PathBuf>,
        anchor: Option<(&gtk4::Widget, gdk4::Rectangle)>,
    ) {
        if paths.is_empty() {
            return;
        }
        let collections = {
            let state = self.imp().state.borrow();
            if state.library_index.is_none() {
                self.add_receipt(crate::ui::receipt::Receipt::new(
                    "Library index unavailable",
                ));
                return;
            }
            collections_for_sidebar(&state)
        };
        // Clicking a bucket only ticks it; nothing is added until
        // "Add", so a stray click can't add to the wrong one.
        // Look prototype: a compact picker at the pointer (I7).
        let heading = gtk4::Label::new(Some(&format!(
            "Add {} {} to",
            paths.len(),
            if paths.len() == 1 { "image" } else { "images" }
        )));
        heading.add_css_class("heading");
        heading.set_xalign(0.0);
        let add_btn = gtk4::Button::with_label("Add");
        add_btn.add_css_class("suggested-action");
        add_btn.set_sensitive(false);
        let cancel_btn = gtk4::Button::with_label("Cancel");
        let ticks: Rc<RefCell<Vec<(i64, gtk4::CheckButton)>>> = Rc::default();

        let list_box = gtk4::ListBox::new();
        list_box.add_css_class("boxed-list");
        list_box.set_selection_mode(gtk4::SelectionMode::None);

        // "New Bucket…" entry at top
        let new_row = gtk4::ListBoxRow::new();
        let new_label = gtk4::Label::new(Some("New Bucket\u{2026}"));
        new_label.set_halign(gtk4::Align::Start);
        new_label.set_margin_top(8);
        new_label.set_margin_bottom(8);
        new_label.set_margin_start(12);
        new_row.set_child(Some(&new_label));
        list_box.append(&new_row);

        for (collection_id, label) in flatten_collection_paths(&collections) {
            let row = gtk4::ListBoxRow::new();
            unsafe {
                row.set_data("collection-id", collection_id);
            }
            let line = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
            line.set_margin_top(6);
            line.set_margin_bottom(6);
            line.set_margin_start(12);
            line.set_margin_end(12);
            let check = gtk4::CheckButton::new();
            check.update_property(&[gtk4::accessible::Property::Label(&label)]);
            {
                let add_btn = add_btn.downgrade();
                let ticks = Rc::downgrade(&ticks);
                check.connect_toggled(move |_| {
                    if let (Some(add_btn), Some(ticks)) = (add_btn.upgrade(), ticks.upgrade()) {
                        let any = ticks.borrow().iter().any(|(_, c)| c.is_active());
                        add_btn.set_sensitive(any);
                    }
                });
            }
            ticks.borrow_mut().push((collection_id, check.clone()));
            let lbl = gtk4::Label::new(Some(&label));
            lbl.set_halign(gtk4::Align::Start);
            line.append(&check);
            line.append(&lbl);
            row.set_child(Some(&line));
            list_box.append(&row);
        }

        let scroll = gtk4::ScrolledWindow::new();
        scroll.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
        scroll.set_max_content_height(300);
        scroll.set_propagate_natural_height(true);
        scroll.set_child(Some(&list_box));

        scroll.set_min_content_width(220);
        let buttons = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        buttons.set_homogeneous(true);
        buttons.append(&cancel_btn);
        buttons.append(&add_btn);
        let content = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
        content.append(&heading);
        content.append(&scroll);
        content.append(&buttons);
        let popover = if let Some((anchor, rect)) = anchor {
            let popover = self.popover_at(&content, anchor, &rect);
            let anchor = anchor.downgrade();
            popover.connect_closed(move |_| {
                if let Some(anchor) = anchor.upgrade().filter(|anchor| anchor.is_mapped()) {
                    anchor.grab_focus();
                }
            });
            popover
        } else {
            self.popover_at_pointer(&content)
        };
        popover.set_default_widget(Some(&add_btn));
        {
            let popover = popover.downgrade();
            cancel_btn.connect_clicked(move |_| {
                if let Some(popover) = popover.upgrade() {
                    popover.popdown();
                }
            });
        }
        {
            let ticks = ticks.clone();
            let paths = paths.clone();
            let win_weak = self.downgrade();
            let popover = popover.downgrade();
            add_btn.connect_clicked(move |_| {
                let Some(win) = win_weak.upgrade() else {
                    return;
                };
                for (id, check) in ticks.borrow().iter() {
                    if check.is_active() {
                        win.change_collection_tags(*id, paths.clone(), false);
                    }
                }
                if let Some(popover) = popover.upgrade() {
                    popover.popdown();
                }
            });
        }

        let paths_c = paths.clone();
        let win_weak2 = self.downgrade();
        let popover_weak = popover.downgrade();
        list_box.connect_row_activated(move |_, row| {
            let coll_id: Option<i64> = unsafe { row.data("collection-id").map(|p| *p.as_ref()) };
            if coll_id.is_none() {
                // New collection
                let Some(win2) = win_weak2.upgrade() else {
                    return;
                };
                if let Some(popover) = popover_weak.upgrade() {
                    popover.popdown();
                }
                let (root, eb) = crate::ui::sheets::card(&win2, "New Bucket", 380);
                let entry = gtk4::Entry::new();
                entry.set_placeholder_text(Some("Bucket name"));
                entry.set_activates_default(true);
                eb.append(&entry);

                let (footer, _, create_btn) = crate::ui::sheets::footer(
                    &win2,
                    "Cancel",
                    Some(("Create", crate::ui::sheets::Tone::Suggested)),
                );
                let create_btn = create_btn.expect("primary button");
                root.append(&footer);

                let paths_cc = paths_c.clone();
                let window_weak = win2.downgrade();
                let entry_c = entry.clone();
                create_btn.connect_clicked(move |_| {
                    if let Some(window) = window_weak.upgrade() {
                        window.close_sheet();
                        window.create_collection_with_paths(
                            entry_c.text().to_string(),
                            Vec::new(),
                            paths_cc.clone(),
                        );
                    }
                });
                let mut sheet =
                    crate::ui::sheet_host::Sheet::new("new-bucket-with-paths", "New Bucket", &root);
                sheet.initial_focus = Some(entry.clone().upcast());
                sheet.default_button = Some(create_btn);
                win2.present_sheet(sheet);
                return;
            }
            // A bucket row only toggles its tick.
            if let Some(id) = coll_id {
                if let Some((_, check)) = ticks.borrow().iter().find(|(i, _)| *i == id) {
                    check.set_active(!check.is_active());
                }
            }
        });
    }

    pub(super) fn create_collection_with_paths(
        &self,
        name: String,
        extra: Vec<String>,
        paths: Vec<PathBuf>,
    ) {
        let (index, library, roots, disabled) = {
            let st = self.imp().state.borrow();
            (
                st.library_index.clone(),
                st.settings.active_library_id.clone().unwrap_or_default(),
                st.settings.library_roots(),
                st.disabled_folders.clone(),
            )
        };
        let Some(index) = index else {
            self.add_receipt(crate::ui::receipt::Receipt::new(
                "Bucket database is unavailable",
            ));
            return;
        };
        let count = paths.len();
        let settings = self.imp().state.borrow().settings.clone();
        let (tx, rx) = async_channel::bounded(1);
        std::thread::spawn(move || {
            let result = (|| -> Result<_, String> {
                let filtered = filter_paths_for_library(paths, &roots, &disabled);
                if filtered.len() != count {
                    return Err(
                        "Some images are outside the active library or in disabled folders".into(),
                    );
                }
                let collection = index
                    .create_collection(&library, None, &name, &extra, None, None)
                    .map_err(|e| e.to_string())?;
                if let Err(error) = crate::buckets::add_to_bucket(&index, collection.id, &filtered)
                {
                    if let Err(rollback) = index.delete_collection(collection.id) {
                        crate::bench_error!(
                            "collection.create.rollback.fail",
                            serde_json::json!({"error":rollback.to_string()})
                        );
                        return Err(format!("{error}; bucket rollback failed: {rollback}"));
                    }
                    return Err(error);
                }
                Ok(collection)
            })();
            let _ = tx.send_blocking(result);
        });
        let weak = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let Ok(result) = rx.recv().await else { return };
            let Some(win) = weak.upgrade() else { return };
            match result {
                Ok(collection) => {
                    settings.remember_bucket(collection.id);
                    crate::bench_event!(
                        "collection.create",
                        serde_json::json!({"id":collection.id,"path_count":count})
                    );
                    if let Some(refresh) =
                        win.imp().refresh_sidebar_collections_cb.borrow().as_ref()
                    {
                        refresh();
                    }
                    win.add_receipt(crate::ui::receipt::Receipt::new(&format!(
                        "Added {count} images to {}",
                        collection.name
                    )));
                }
                Err(error) => win.add_receipt(crate::ui::receipt::Receipt::new(&format!(
                    "Could not create bucket: {error}"
                ))),
            }
        });
    }

    pub(super) fn reparent_collection(&self, id: i64, parent: Option<i64>) {
        let (index, scope) = {
            let state = self.imp().state.borrow();
            (state.library_index.clone(), state.scope.clone())
        };
        let Some(index) = index else {
            self.add_receipt(crate::ui::receipt::Receipt::new(
                "Bucket database is unavailable",
            ));
            return;
        };
        let (tx, rx) = async_channel::bounded(1);
        std::thread::spawn(move || {
            let _ = tx.send_blocking(crate::buckets::reparent_bucket(&index, id, parent));
        });
        let weak = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let Ok(result) = rx.recv().await else { return };
            let Some(win) = weak.upgrade() else { return };
            match result {
                Ok(name) => {
                    crate::bench_event!(
                        "collection.reparent",
                        serde_json::json!({"id":id,"parent":parent})
                    );
                    if let Some(refresh) =
                        win.imp().refresh_sidebar_collections_cb.borrow().as_ref()
                    {
                        refresh();
                    }
                    if win.imp().state.borrow().scope == scope {
                        if let ViewScope::Collection(active) = scope {
                            win.refresh_current_bucket(active);
                        }
                    }
                    win.add_receipt(crate::ui::receipt::Receipt::new(&format!(
                        "Moved bucket {name}"
                    )));
                }
                Err(error) => win.add_receipt(crate::ui::receipt::Receipt::new(&format!(
                    "Could not move bucket: {error}"
                ))),
            }
        });
    }

    pub(super) fn change_collection_tags(&self, id: i64, paths: Vec<PathBuf>, remove: bool) {
        let (index, roots, disabled, scope) = {
            let st = self.imp().state.borrow();
            (
                st.library_index.clone(),
                st.settings.library_roots(),
                st.disabled_folders.clone(),
                st.scope.clone(),
            )
        };
        let Some(index) = index else {
            self.add_receipt(crate::ui::receipt::Receipt::new(
                "Library index is unavailable",
            ));
            return;
        };
        let count = paths.len();
        let settings = self.imp().state.borrow().settings.clone();
        let library_id = settings.active_library_id.clone();
        let (tx, rx) = async_channel::bounded(1);
        std::thread::spawn(move || {
            let result = (|| -> Result<_, String> {
                if !index
                    .list_collections_for_library(library_id.as_deref())
                    .map_err(|e| e.to_string())?
                    .iter()
                    .any(|bucket| bucket.id == id)
                {
                    return Err("Bucket is no longer in this library".into());
                }
                let paths = filter_paths_for_library(paths, &roots, &disabled);
                if paths.len() != count {
                    return Err(
                        "Some images are outside the active library or in disabled folders".into(),
                    );
                }
                let changed = if remove {
                    crate::buckets::remove_from_bucket(&index, id, &paths)?
                } else {
                    crate::buckets::add_to_bucket(&index, id, &paths)?
                };
                if let Err(error) = index.touch_collection(id) {
                    crate::bench_warn!(
                        "collection.touch.fail",
                        serde_json::json!({"error":error.to_string()})
                    );
                }
                let name = index
                    .collection(id)
                    .map_err(|e| e.to_string())?
                    .map(|c| c.name)
                    .unwrap_or_else(|| "bucket".into());
                Ok((name, changed))
            })();
            let _ = tx.send_blocking(result);
        });
        let weak = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let Ok(result) = rx.recv().await else { return };
            let Some(win) = weak.upgrade() else { return };
            match result {
                Ok((name, changed)) => {
                    if !remove {
                        settings.remember_bucket(id);
                    }
                    crate::bench_event!(
                        "collection.tags.changed",
                        serde_json::json!({"id":id,"changed":changed,"remove":remove})
                    );
                    if let Some(refresh) =
                        win.imp().refresh_sidebar_collections_cb.borrow().as_ref()
                    {
                        refresh();
                    }
                    if win.imp().state.borrow().scope == scope && scope == ViewScope::Collection(id)
                    {
                        win.refresh_current_bucket(id);
                    }
                    win.add_receipt(crate::ui::receipt::Receipt::new(&format!(
                        "{} {count} images {} {name}",
                        if remove { "Removed" } else { "Added" },
                        if remove { "from" } else { "to" }
                    )));
                }
                Err(error) => win.add_receipt(crate::ui::receipt::Receipt::new(&format!(
                    "Could not update bucket: {error}"
                ))),
            }
        });
    }

    /// Finds the tags the old automatic tagger added (decision D17) and, after
    /// confirmation and a backup, removes them. Manual tags and every tag a
    /// bucket uses are kept.
    pub(super) fn start_automatic_tag_cleanup(&self) {
        if self.app_state().borrow().bucket_migration_pending {
            return;
        }
        let (index, tags) = {
            let st = self.imp().state.borrow();
            (st.library_index.clone(), st.tags.clone())
        };
        let (Some(index), Some(tags)) = (index, tags) else {
            self.add_receipt(crate::ui::receipt::Receipt::new(
                "Tag database or library index is unavailable",
            ));
            return;
        };
        let (tx, rx) = async_channel::bounded(1);
        let tags_worker = tags.clone();
        std::thread::spawn(move || {
            let result = (|| -> Result<_, String> {
                let protected: std::collections::HashSet<String> = index
                    .list_collections()
                    .map_err(|e| e.to_string())?
                    .into_iter()
                    .flat_map(|c| std::iter::once(c.primary_tag).chain(c.extra_tags))
                    .collect();
                tags_worker.automatic_tag_rows(&protected)
            })();
            let _ = tx.send_blocking(result);
        });
        let weak = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let Ok(result) = rx.recv().await else { return };
            let Some(win) = weak.upgrade() else { return };
            match result {
                Ok(rows) if rows.is_empty() => {
                    win.add_receipt(crate::ui::receipt::Receipt::new(
                        "No old automatic tags found",
                    ));
                }
                Ok(rows) => win.confirm_automatic_tag_cleanup(rows, tags),
                Err(error) => win.add_receipt(crate::ui::receipt::Receipt::new(&format!(
                    "Could not look for automatic tags: {error}"
                ))),
            }
        });
    }

    fn confirm_automatic_tag_cleanup(
        &self,
        rows: Vec<(String, String)>,
        tags: Arc<crate::tags::TagDatabase>,
    ) {
        let mut counts: Vec<(String, usize)> = Vec::new();
        for (_, tag) in &rows {
            match counts.iter_mut().find(|(t, _)| t == tag) {
                Some((_, n)) => *n += 1,
                None => counts.push((tag.clone(), 1)),
            }
        }
        counts.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let summary = counts
            .iter()
            .map(|(tag, n)| format!("{tag} ({n})"))
            .collect::<Vec<_>>()
            .join(", ");
        let backups = dirs::data_local_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("sharpr")
            .join("backups");
        let body = format!(
            "{} tags with the names Sharpr once added automatically will be removed: \
             {summary}.\n\nThey are matched by name: a resolution tag (720p, 1080p, 4k), or a \
             format tag equal to the file’s own type, such as png on a PNG file. If you \
             added one of these yourself, it is removed too. Tags used by buckets and all \
             other tags are kept. The tag database is backed up first, to {}.",
            rows.len(),
            backups.display()
        );
        let weak = self.downgrade();
        crate::ui::sheets::push_confirm(
            self,
            "confirm-remove-auto-tags",
            "Remove Old Automatic Tags?",
            &body,
            "Cancel",
            Some(("Remove", crate::ui::sheets::Tone::Destructive)),
            move || {
                let (tx, rx) = async_channel::bounded(1);
                let rows = rows.clone();
                let tags = tags.clone();
                let backups = backups.clone();
                std::thread::spawn(move || {
                    let result = (|| -> Result<(usize, PathBuf), String> {
                        std::fs::create_dir_all(&backups).map_err(|e| e.to_string())?;
                        let stamp = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .map(|d| d.as_secs())
                            .unwrap_or_default();
                        let backup =
                            backups.join(format!("tags-before-automatic-cleanup-{stamp}.sqlite3"));
                        tags.backup_to(&backup)?;
                        let removed = tags.delete_rows(&rows)?;
                        Ok((removed, backup))
                    })();
                    let _ = tx.send_blocking(result);
                });
                let weak = weak.clone();
                glib::MainContext::default().spawn_local(async move {
                    let Ok(result) = rx.recv().await else { return };
                    let Some(win) = weak.upgrade() else { return };
                    match result {
                        Ok((removed, backup)) => {
                            crate::bench_event!(
                                "tags.automatic_cleanup",
                                serde_json::json!({
                                    "removed": removed,
                                    "backup": backup.display().to_string(),
                                })
                            );
                            win.add_receipt(crate::ui::receipt::Receipt::new(&format!(
                                "Removed {removed} automatic tags; a backup was saved first"
                            )));
                            win.tags_changed();
                        }
                        Err(error) => {
                            crate::bench_error!(
                                "tags.automatic_cleanup.fail",
                                serde_json::json!({"error": error})
                            );
                            win.add_receipt(crate::ui::receipt::Receipt::new(&format!(
                                "Nothing was removed: {error}"
                            )));
                        }
                    }
                });
            },
        );
    }

    /// Looks for manual tags no bucket uses and offers them as buckets
    /// (`ROADMAP.md` Phase 5). With `once`, it only shows a receipt pointing to
    /// the offer, and only the first time there is something to offer.
    pub(super) fn offer_tags_as_buckets(&self, once: bool) {
        if self.app_state().borrow().bucket_migration_pending {
            return;
        }
        const NOTICE: &str = "tag_bucket_offer_shown_at";
        let (index, tags, roots, disabled) = {
            let st = self.imp().state.borrow();
            (
                st.library_index.clone(),
                st.tags.clone(),
                st.settings.library_roots(),
                st.disabled_folders.clone(),
            )
        };
        let (Some(index), Some(tags), false) = (index, tags, roots.is_empty()) else {
            if !once {
                self.add_receipt(crate::ui::receipt::Receipt::new(
                    "Tag database or library index is unavailable",
                ));
            }
            return;
        };
        let (tx, rx) = async_channel::bounded(1);
        std::thread::spawn(move || {
            let result = (|| -> Result<_, String> {
                if once && index.notice_shown(NOTICE).map_err(|e| e.to_string())? {
                    return Ok(None);
                }
                let offers = crate::buckets::tag_offers(&index, &tags, &roots, &disabled)?;
                if once && !offers.is_empty() {
                    index.mark_notice_shown(NOTICE).map_err(|e| e.to_string())?;
                }
                Ok(Some(offers))
            })();
            let _ = tx.send_blocking(result);
        });
        let weak = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let Ok(result) = rx.recv().await else { return };
            let Some(win) = weak.upgrade() else { return };
            match result {
                Ok(None) => {}
                Ok(Some(offers)) if offers.is_empty() => {
                    if !once {
                        win.add_receipt(crate::ui::receipt::Receipt::new(
                            "No tags are left to turn into buckets",
                        ));
                    }
                }
                Ok(Some(offers)) if once => {
                    let receipt = crate::ui::receipt::Receipt::new(&format!(
                        "Tags are retired. {} of your tags can become buckets",
                        offers.len()
                    ));
                    receipt.set_timeout(0);
                    let weak = win.downgrade();
                    receipt.add_action("Review…", None, move || {
                        if let Some(win) = weak.upgrade() {
                            win.present_tag_offers(offers.clone());
                        }
                    });
                    win.add_receipt(receipt);
                }
                Ok(Some(offers)) => win.present_tag_offers(offers),
                Err(error) => crate::bench_warn!(
                    "tags.bucket_offer.fail",
                    serde_json::json!({"error": error})
                ),
            }
        });
    }

    fn present_tag_offers(&self, offers: Vec<crate::buckets::TagOffer>) {
        let (root, content) = crate::ui::sheets::card(self, "Turn Tags into Buckets", 460);
        let desc = gtk4::Label::new(Some(
            "Tags are retired. Pick the tags to keep as buckets: each becomes a bucket \
             with the same images. The tags themselves are kept, unused.",
        ));
        desc.add_css_class("sharpr-group-desc");
        desc.set_xalign(0.0);
        desc.set_wrap(true);
        desc.set_wrap_mode(pango::WrapMode::WordChar);
        content.append(&desc);

        let list = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        list.add_css_class("sharpr-group-box");
        let checks: Rc<Vec<(String, gtk4::CheckButton)>> = Rc::new(
            offers
                .iter()
                .map(|offer| {
                    let sub = format!(
                        "{} {}",
                        offer.images,
                        if offer.images == 1 { "image" } else { "images" }
                    );
                    let row = crate::ui::sheets::Row::new(&offer.tag, Some(&sub));
                    let check = gtk4::CheckButton::new();
                    check.set_valign(gtk4::Align::Center);
                    row.add_prefix(&check);
                    let click = gtk4::GestureClick::new();
                    let check_c = check.clone();
                    click.connect_released(move |_, _, _, _| {
                        check_c.set_active(!check_c.is_active());
                    });
                    row.root.add_controller(click);
                    list.append(&row.root);
                    (offer.tag.clone(), check)
                })
                .collect(),
        );

        let scroller = gtk4::ScrolledWindow::new();
        scroller.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
        scroller.set_propagate_natural_height(true);
        scroller.set_max_content_height(320);
        scroller.set_child(Some(&list));
        content.append(&scroller);

        let (footer, _, create) = crate::ui::sheets::footer(
            self,
            "Not Now",
            Some(("Create Buckets", crate::ui::sheets::Tone::Suggested)),
        );
        let create = create.expect("primary button");
        create.set_sensitive(false);
        root.append(&footer);

        for (_, check) in checks.iter() {
            let create = create.downgrade();
            let all = Rc::downgrade(&checks);
            check.connect_toggled(move |_| {
                let (Some(create), Some(all)) = (create.upgrade(), all.upgrade()) else {
                    return;
                };
                create.set_sensitive(all.iter().any(|(_, c)| c.is_active()));
            });
        }
        {
            let weak = self.downgrade();
            create.connect_clicked(move |_| {
                let chosen: Vec<String> = checks
                    .iter()
                    .filter(|(_, check)| check.is_active())
                    .map(|(tag, _)| tag.clone())
                    .collect();
                if let Some(win) = weak.upgrade() {
                    win.close_sheet();
                    win.create_buckets_from_tags(chosen);
                }
            });
        }

        let mut sheet =
            crate::ui::sheet_host::Sheet::new("tag-offers", "Turn Tags into Buckets", &root);
        sheet.default_button = Some(create);
        self.present_sheet(sheet);
    }

    fn create_buckets_from_tags(&self, chosen: Vec<String>) {
        let (index, tags, library, roots, disabled) = {
            let st = self.imp().state.borrow();
            (
                st.library_index.clone(),
                st.tags.clone(),
                st.settings.active_library_id.clone(),
                st.settings.library_roots(),
                st.disabled_folders.clone(),
            )
        };
        let (Some(index), Some(tags), Some(library), false) =
            (index, tags, library, roots.is_empty())
        else {
            self.add_receipt(crate::ui::receipt::Receipt::new(
                "Tag database or library index is unavailable",
            ));
            return;
        };
        let (tx, rx) = async_channel::bounded(1);
        std::thread::spawn(move || {
            let results: Vec<(String, Result<usize, String>)> = chosen
                .into_iter()
                .map(|tag| {
                    let result = crate::buckets::bucket_from_tag(
                        &index, &tags, &library, &roots, &disabled, &tag,
                    )
                    .map(|(_, members)| members);
                    (tag, result)
                })
                .collect();
            let _ = tx.send_blocking(results);
        });
        let weak = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let Ok(results) = rx.recv().await else { return };
            let Some(win) = weak.upgrade() else { return };
            let created = results.iter().filter(|(_, r)| r.is_ok()).count();
            for (tag, result) in &results {
                match result {
                    Ok(members) => crate::bench_event!(
                        "tags.bucket_created",
                        serde_json::json!({"tag": tag, "members": members})
                    ),
                    Err(error) => crate::bench_warn!(
                        "tags.bucket_create.fail",
                        serde_json::json!({"tag": tag, "error": error})
                    ),
                }
            }
            if let Some(refresh) = win.imp().refresh_sidebar_collections_cb.borrow().as_ref() {
                refresh();
            }
            if let Some(filmstrip) = win.imp().filmstrip.borrow().as_ref() {
                filmstrip.rebuild_path_colors();
            }
            let failed: Vec<String> = results
                .into_iter()
                .filter_map(|(tag, r)| r.err().map(|e| format!("{tag}: {e}")))
                .collect();
            let message = if failed.is_empty() {
                format!(
                    "Created {created} {}",
                    if created == 1 { "bucket" } else { "buckets" }
                )
            } else {
                format!("Created {created}; could not create {}", failed.join("; "))
            };
            win.add_receipt(crate::ui::receipt::Receipt::new(&message));
        });
    }
}
