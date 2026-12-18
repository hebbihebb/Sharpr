//! Show Similar (Work Order item 28, D44; multi-image / bucket extension D61):
//! a search for the images like one image, a selection, or a bucket. Runs
//! through the search bar as a chip with an Exact / Close / Similar switch.
use super::*;
use crate::visual_search::similar::{Level, SimilarTarget};

impl SharprWindow {
    pub(super) fn setup_show_similar(&self) {
        let action = gio::SimpleAction::new("show-similar", Some(glib::VariantTy::STRING));
        let weak = self.downgrade();
        action.connect_activate(move |_, parameter| {
            let Some(window) = weak.upgrade() else { return };
            let Some(path) = parameter.and_then(|p| p.get::<String>()) else {
                return;
            };
            window.show_similar(PathBuf::from(path));
        });
        self.add_action(&action);

        // Find More Like This Bucket… (D61): Whole library, excluding current bucket members.
        let action = gio::SimpleAction::new("similar-to-bucket", Some(glib::VariantTy::INT64));
        let weak = self.downgrade();
        action.connect_activate(move |_, parameter| {
            let (Some(window), Some(id)) = (weak.upgrade(), parameter.and_then(|p| p.get::<i64>()))
            else {
                return;
            };
            window.show_similar_bucket(id);
        });
        self.add_action(&action);

        // Info's "N close images" (item 29): Close, over the whole library.
        let action = gio::SimpleAction::new("show-close-images", Some(glib::VariantTy::STRING));
        let weak = self.downgrade();
        action.connect_activate(move |_, parameter| {
            let Some(window) = weak.upgrade() else { return };
            let Some(path) = parameter.and_then(|p| p.get::<String>()) else {
                return;
            };
            let focus = gtk4::prelude::GtkWindowExt::focus(&window);
            let in_viewer = window
                .imp_viewer()
                .is_some_and(|viewer| focus.is_some_and(|f| f.is_ancestor(&viewer)));
            if in_viewer {
                if let Some(filmstrip) = window.imp().filmstrip.borrow().clone() {
                    filmstrip.take_focus();
                }
            }
            window.show_similar_at(
                SimilarTarget::single(PathBuf::from(path)),
                Some(Level::Close),
                true,
            );
        });
        self.add_action(&action);
    }

    /// Lists the images like `path`, keeping the level last chosen in this search.
    pub(crate) fn show_similar(&self, path: PathBuf) {
        self.show_similar_at(SimilarTarget::single(path), None, false);
    }

    /// Lists images visually like `seeds` (multi-image selection, bucket, or pile).
    pub(crate) fn show_similar_many(
        &self,
        seeds: Vec<PathBuf>,
        label: String,
        exclude_seeds: bool,
        whole_library: bool,
    ) {
        if seeds.is_empty() {
            return;
        }
        self.show_similar_at(
            SimilarTarget::many(seeds, label, exclude_seeds),
            None,
            whole_library,
        );
    }

    fn show_similar_bucket(&self, bucket_id: i64) {
        if file_actions_blocked(self.upcast_ref()) {
            return;
        }
        let (index, roots, disabled, bucket_name) = {
            let st = self.imp().state.borrow();
            let name = st
                .collections
                .iter()
                .find(|c| c.id == bucket_id)
                .map(|c| c.name.clone())
                .unwrap_or_else(|| "This bench".into());
            (
                st.library_index.clone(),
                st.settings.library_roots(),
                st.disabled_folders.clone(),
                name,
            )
        };
        let Some(index) = index else {
            return;
        };
        let gen = self.imp().inline_search_generation.get();
        let (tx, rx) = async_channel::bounded(1);
        std::thread::spawn(move || {
            let paths = crate::buckets::view(&index, bucket_id, &roots, &disabled)
                .map(|v| v.paths)
                .unwrap_or_default();
            let _ = tx.send_blocking(paths);
        });
        let weak = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let Ok(paths) = rx.recv().await else { return };
            let Some(win) = weak.upgrade() else { return };
            if win.imp().inline_search_generation.get() != gen
                || file_actions_blocked(win.upcast_ref())
            {
                return;
            }
            let disabled = win.imp().state.borrow().disabled_folders.clone();
            let paths: Vec<PathBuf> = paths
                .into_iter()
                .filter(|p| !disabled.iter().any(|d| p.starts_with(d)))
                .collect();
            if paths.is_empty() {
                win.add_receipt(crate::ui::receipt::Receipt::new(&format!(
                    "{bucket_name} has no visible images to match"
                )));
                return;
            }
            win.show_similar_many(paths, format!("‹{bucket_name}›"), true, true);
        });
    }

    /// Lists the images like `target` at `level`, or the level last chosen in
    /// this search; `whole_library` ticks the Whole library box.
    fn show_similar_at(&self, target: SimilarTarget, level: Option<Level>, whole_library: bool) {
        if file_actions_blocked(self.upcast_ref()) {
            return;
        }
        {
            let mut options = self.imp().browse_options.borrow_mut();
            let level = level.unwrap_or_else(|| {
                options
                    .similar
                    .as_ref()
                    .map(|(_, c)| *c)
                    .unwrap_or_default()
            });
            options.similar = Some((target, level));
            options.whole_library |= whole_library;
        }
        if whole_library {
            self.imp().inline_search_suppressed.set(true);
            if let Some(button) = self.imp().search_whole_library.borrow().as_ref() {
                button.set_active(true);
            }
            self.imp().inline_search_suppressed.set(false);
        }
        if let Some(overlay) = self.imp().search_overlay.borrow().as_ref() {
            overlay.set_visible(true);
        }
        self.imp().inline_search_suppressed.set(true);
        if let Some(entry) = self.imp().inline_search_entry.borrow().as_ref() {
            entry.set_text("");
        }
        self.imp().inline_search_suppressed.set(false);
        self.rebuild_search_chips();
        self.sync_active_search_pill();
        self.run_scoped_search(String::new());
    }

    /// The "similar to <name>" / "like <label>" chip: the switch changes the
    /// level, the close button ends Show Similar.
    pub(super) fn similar_chip(&self, target: &SimilarTarget, level: Level) -> gtk4::Box {
        let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        let pill = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        pill.add_css_class("linked");
        pill.add_css_class("sharpr-filter-chip");
        let text = if target.single_path().is_some() {
            format!("similar to {}", target.label)
        } else {
            format!("like {}", target.label)
        };
        let label = gtk4::Button::with_label(&text);
        if target.single_path().is_some() {
            label.set_tooltip_text(Some("Show this image"));
        } else {
            label.set_tooltip_text(Some("Showing images visually similar to this set"));
        }
        let remove = gtk4::Button::from_icon_name("window-close-symbolic");
        remove.set_tooltip_text(Some("Stop showing similar images"));
        remove.update_property(&[gtk4::accessible::Property::Label("Remove similar filter")]);
        pill.append(&label);
        pill.append(&remove);
        row.append(&pill);

        let switch = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        switch.add_css_class("linked");
        let mut group: Option<gtk4::ToggleButton> = None;
        for option in Level::ALL {
            let button = gtk4::ToggleButton::with_label(option.label());
            button.add_css_class("sharpr-filter-chip");
            button.set_tooltip_text(Some(option.tooltip()));
            button.set_group(group.as_ref());
            button.set_active(option == level);
            group.get_or_insert_with(|| button.clone());
            let weak = self.downgrade();
            button.connect_toggled(move |button| {
                if !button.is_active() {
                    return;
                }
                let Some(win) = weak.upgrade() else { return };
                let changed = {
                    let mut options = win.imp().browse_options.borrow_mut();
                    match options.similar.as_mut() {
                        Some((_, current)) if *current != option => {
                            *current = option;
                            true
                        }
                        _ => false,
                    }
                };
                if changed {
                    win.run_scoped_search(win.inline_search_text());
                }
            });
            switch.append(&button);
        }
        row.append(&switch);

        if let Some(shown) = target.single_path().map(Path::to_path_buf) {
            let weak = self.downgrade();
            label.connect_clicked(move |_| {
                let Some(win) = weak.upgrade() else { return };
                let index = win.imp().state.borrow().library.index_of_path(&shown);
                let filmstrip = win.imp().filmstrip.borrow().clone();
                if let (Some(index), Some(filmstrip)) = (index, filmstrip) {
                    filmstrip.navigate_to(index);
                }
            });
        }
        let weak = self.downgrade();
        remove.connect_clicked(move |_| {
            let Some(win) = weak.upgrade() else { return };
            win.imp().browse_options.borrow_mut().similar = None;
            win.rebuild_search_chips();
            win.run_scoped_search(win.inline_search_text());
        });
        row
    }

    fn inline_search_text(&self) -> String {
        self.imp()
            .inline_search_entry
            .borrow()
            .as_ref()
            .map(|e| e.text().to_string())
            .unwrap_or_default()
    }
}
