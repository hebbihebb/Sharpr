//! Saved Searches (D70): the sidebar's "Searches" keep a search's words and
//! filters under a name. Opening one runs it again over the whole library, so
//! pictures added since are found too.
use super::*;

use crate::library_index::SavedSearch;
use crate::model::search_query::take_completed_chips;
use crate::ui::receipt::{Receipt, ReceiptKey};
use crate::ui::sheet_host::Sheet;
use crate::ui::sheets::{self, Tone};

#[derive(Default)]
pub(super) struct SavedSearches {
    /// As listed in the sidebar, top to bottom.
    shown: RefCell<Vec<SavedSearch>>,
    generation: Cell<u64>,
    /// "Save…" in the search box.
    save: RefCell<Option<gtk4::Button>>,
}

impl SharprWindow {
    pub(super) fn setup_saved_searches(&self, sidebar: &SidebarPane) {
        let pane = sidebar.imp();
        pane.search_box.append(&crate::ui::sidebar::section_heading(
            &gtk4::Label::new(Some("Searches")),
            None,
        ));
        pane.search_list.add_css_class("navigation-sidebar");
        pane.search_list
            .set_selection_mode(gtk4::SelectionMode::Single);
        pane.search_list.set_activate_on_single_click(true);
        pane.search_box.append(&pane.search_list);
        pane.search_box.set_visible(false);
        let weak = self.downgrade();
        pane.search_list.connect_row_activated(move |_, row| {
            let Some(win) = weak.upgrade() else { return };
            let saved = win.saved_search_at(row.index());
            if let Some(saved) = saved {
                win.open_saved_search(&saved.query);
            }
        });
        // The right-click menu.
        let gesture = gtk4::GestureClick::new();
        gesture.set_button(3);
        let weak = self.downgrade();
        gesture.connect_pressed(move |gesture, _, _, y| {
            let Some(win) = weak.upgrade() else { return };
            let Some(list) = gesture.widget().and_downcast::<gtk4::ListBox>() else {
                return;
            };
            let Some(row) = list.row_at_y(y as i32) else {
                return;
            };
            gesture.set_state(gtk4::EventSequenceState::Claimed);
            if let Some(saved) = win.saved_search_at(row.index()) {
                win.saved_search_menu(saved);
            }
        });
        pane.search_list.add_controller(gesture);
    }

    pub(super) fn build_save_search_button(&self) -> gtk4::Button {
        let save = gtk4::Button::with_label("Save…");
        save.add_css_class("flat");
        save.set_valign(gtk4::Align::Center);
        save.set_tooltip_text(Some("Keep this search in the sidebar"));
        save.set_visible(false);
        let weak = self.downgrade();
        save.connect_clicked(move |_| {
            if let Some(win) = weak.upgrade() {
                let query = win.current_search_words();
                win.name_search(None, &query.clone(), query);
            }
        });
        *self.imp().saved_searches.save.borrow_mut() = Some(save.clone());
        save
    }

    pub(super) fn saved_search_at(&self, index: i32) -> Option<SavedSearch> {
        let shown = self.imp().saved_searches.shown.borrow();
        shown.get(usize::try_from(index).ok()?).cloned()
    }

    /// Reads the library's searches again on a worker.
    pub(super) fn load_saved_searches(&self) {
        let (index, library) = {
            let state = self.imp().state.borrow();
            (
                state.library_index.clone(),
                state.settings.active_library_id.clone(),
            )
        };
        let Some(index) = index else { return };
        let generation = self.imp().saved_searches.generation.get().wrapping_add(1);
        self.imp().saved_searches.generation.set(generation);
        let weak = self.downgrade();
        crate::ui::collection_dialogs::run_collection_write(
            move || {
                index
                    .saved_searches(library.as_deref())
                    .map_err(|e| e.to_string())
            },
            move |result| {
                let Some(win) = weak.upgrade() else { return };
                if win.imp().saved_searches.generation.get() != generation {
                    return;
                }
                match result {
                    Ok(found) => win.list_saved_searches(found),
                    Err(error) => crate::bench_warn!(
                        "saved_searches.read.fail",
                        serde_json::json!({ "error": error })
                    ),
                }
            },
        );
    }

    fn list_saved_searches(&self, found: Vec<SavedSearch>) {
        let Some(sidebar) = self.imp().sidebar.borrow().clone() else {
            return;
        };
        if *self.imp().saved_searches.shown.borrow() == found {
            return;
        }
        let (section, list) = (&sidebar.imp().search_box, &sidebar.imp().search_list);
        // A focused row must not hand the focus on to a folder.
        let refocus = self.release_focus_in(list.upcast_ref());
        while let Some(row) = list.first_child() {
            list.remove(&row);
        }
        for saved in &found {
            list.append(&search_row(saved));
        }
        section.set_visible(!found.is_empty());
        self.imp().saved_searches.shown.replace(found);
        self.sync_saved_search();
        if refocus {
            if let Some(filmstrip) = self.imp().filmstrip.borrow().as_ref() {
                filmstrip.take_focus();
            }
        }
    }

    /// The running search as the words that type it: what stands in the box,
    /// then its filters. Empty for none, and for Show Similar, which follows a
    /// picture and not words.
    fn current_search_words(&self) -> String {
        let options = self.imp().browse_options.borrow();
        if options.similar.is_some() {
            return String::new();
        }
        let text = self
            .imp()
            .inline_search_entry
            .borrow()
            .as_ref()
            .map(|entry| entry.text().to_string())
            .unwrap_or_default();
        let (typed, rest) = take_completed_chips(&format!("{text} "));
        let mut chips = options.chips.chips.clone();
        for chip in typed {
            if !chips.contains(&chip) {
                chips.push(chip);
            }
        }
        rest.split_whitespace()
            .map(str::to_string)
            .chain(chips.iter().map(|chip| chip.as_word()))
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Marks the sidebar's row for the search that is running, and offers to
    /// keep one that isn't kept yet.
    pub(super) fn sync_saved_search(&self) {
        let words = self.current_search_words();
        let whole = self.imp().browse_options.borrow().whole_library;
        let place = {
            let shown = self.imp().saved_searches.shown.borrow();
            shown
                .iter()
                .position(|saved| !words.is_empty() && saved.query == words)
        };
        if let Some(save) = self.imp().saved_searches.save.borrow().as_ref() {
            save.set_visible(!words.is_empty() && place.is_none());
        }
        let Some(sidebar) = self.imp().sidebar.borrow().clone() else {
            return;
        };
        let list = &sidebar.imp().search_list;
        let row = place
            .filter(|_| whole)
            .and_then(|place| list.row_at_index(place as i32));
        if list.selected_row() == row {
            return;
        }
        list.select_row(row.as_ref());
        if row.is_some() {
            sidebar.clear_folder_selection();
            sidebar.clear_collection_selection();
        } else if sidebar.imp().list_box.selected_row().is_none()
            && sidebar.imp().collection_list.selected_row().is_none()
        {
            // Back to what was open underneath.
            if let Ok(state) = self.imp().state.try_borrow() {
                apply_scope_to_sidebar(&state.scope, &sidebar);
            }
        }
    }

    /// Runs a kept search over the whole library.
    pub(super) fn open_saved_search(&self, query: &str) {
        if !self.browse_live() || file_actions_blocked(self.upcast_ref()) {
            self.sync_saved_search();
            return;
        }
        let imp = self.imp();
        let (chips, rest) = take_completed_chips(&format!("{query} "));
        let text = rest.trim_end().to_string();
        imp.inline_search_suppressed.set(true);
        if let Some(button) = imp.search_whole_library.borrow().as_ref() {
            button.set_active(true);
        }
        *imp.browse_options.borrow_mut() = search_controller::BrowseOptions {
            whole_library: true,
            chips: crate::model::search_query::ChipFilters { chips },
            similar: None,
        };
        // The box's own, delayed change signal must not run it again.
        imp.location.restored_text.replace(Some(text.clone()));
        if let Some(entry) = imp.inline_search_entry.borrow().as_ref() {
            entry.set_text(&text);
        }
        imp.inline_search_suppressed.set(false);
        self.rebuild_search_chips();
        self.update_search_placeholder();
        // Its words stand in the header, where a click edits them.
        self.dismiss_search_overlay(false);
        self.run_scoped_search(text);
    }

    fn saved_search_menu(&self, saved: SavedSearch) {
        let content = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        let popover = self.popover_at_pointer(&content);
        popover.add_css_class("menu");
        type Pick = Box<dyn Fn(&SharprWindow)>;
        let (named, gone) = (saved.clone(), saved);
        let entries: [(&str, Pick); 2] = [
            (
                "Rename…",
                Box::new(move |win| {
                    win.name_search(Some(named.id), &named.name, named.query.clone())
                }),
            ),
            (
                "Delete Search",
                Box::new(move |win| win.delete_saved_search(gone.clone())),
            ),
        ];
        for (label, pick) in entries {
            let text = gtk4::Label::new(Some(label));
            text.set_xalign(0.0);
            let button = gtk4::Button::new();
            button.set_child(Some(&text));
            button.add_css_class("flat");
            let (weak, popover) = (self.downgrade(), popover.downgrade());
            button.connect_clicked(move |_| {
                if let Some(popover) = popover.upgrade() {
                    popover.popdown();
                }
                if let Some(win) = weak.upgrade() {
                    pick(&win);
                }
            });
            content.append(&button);
        }
    }

    /// Asks what to call a search: a new one, or kept search `id` again.
    fn name_search(&self, id: Option<i64>, name: &str, query: String) {
        if query.is_empty() {
            return;
        }
        let title = if id.is_some() {
            "Rename Search"
        } else {
            "Save Search"
        };
        let (root, body) = sheets::card(self, title, 380);
        let entry = gtk4::Entry::builder()
            .text(name)
            .activates_default(true)
            .build();
        entry.update_property(&[gtk4::accessible::Property::Label("Name")]);
        body.append(&entry);
        if id.is_none() {
            let note = gtk4::Label::new(Some(
                "It looks through the whole library each time you open it.",
            ));
            note.add_css_class("dim-label");
            note.set_xalign(0.0);
            note.set_wrap(true);
            body.append(&note);
        }
        let (foot, _, save) = sheets::footer(self, "Cancel", Some(("Save", Tone::Suggested)));
        let save = save.expect("the footer has a Save button");
        root.append(&foot);
        let weak = self.downgrade();
        let typed = entry.clone();
        save.connect_clicked(move |_| {
            let Some(win) = weak.upgrade() else { return };
            win.close_sheet();
            let name = match typed.text().trim() {
                "" => query.clone(),
                name => name.to_string(),
            };
            win.keep_search(id, name, query.clone());
        });
        let mut sheet = Sheet::new("save-search", title, &root);
        sheet.initial_focus = Some(entry.clone().upcast());
        sheet.default_button = Some(save);
        self.present_sheet(sheet);
        entry.select_region(0, -1);
    }

    fn keep_search(&self, id: Option<i64>, name: String, query: String) {
        self.write_searches(move |index, library| match id {
            Some(id) => index.rename_search(id, &name),
            None => index.save_search(library, &name, &query).map(|_| ()),
        });
    }

    pub(super) fn delete_saved_search(&self, saved: SavedSearch) {
        let id = saved.id;
        self.write_searches(move |index, _| index.delete_search(id));
        let receipt = Receipt::new(&format!("Deleted the search {}", saved.name));
        receipt.set_timeout(10);
        let weak = self.downgrade();
        receipt.add_action("Undo", Some(ReceiptKey::Undo), move || {
            if let Some(win) = weak.upgrade() {
                win.keep_search(None, saved.name.clone(), saved.query.clone());
            }
        });
        self.add_receipt(receipt);
    }

    fn write_searches(
        &self,
        write: impl FnOnce(&crate::library_index::LibraryIndex, Option<&str>) -> rusqlite::Result<()>
            + Send
            + 'static,
    ) {
        let (index, library) = {
            let state = self.imp().state.borrow();
            (
                state.library_index.clone(),
                state.settings.active_library_id.clone(),
            )
        };
        let Some(index) = index else { return };
        let weak = self.downgrade();
        crate::ui::collection_dialogs::run_collection_write(
            move || write(&index, library.as_deref()).map_err(|e| e.to_string()),
            move |result| {
                let Some(win) = weak.upgrade() else { return };
                if let Err(error) = result {
                    win.add_receipt(Receipt::new(&format!("Could not save the search: {error}")));
                }
                win.load_saved_searches();
            },
        );
    }
}

fn search_row(saved: &SavedSearch) -> gtk4::ListBoxRow {
    let icon = gtk4::Image::from_icon_name("system-search-symbolic");
    icon.set_pixel_size(14);
    let name = gtk4::Label::new(Some(&saved.name));
    name.set_xalign(0.0);
    name.set_hexpand(true);
    name.set_width_chars(1);
    name.set_ellipsize(pango::EllipsizeMode::End);
    let content = gtk4::Box::new(gtk4::Orientation::Horizontal, 5);
    content.set_margin_start(2);
    content.set_margin_end(6);
    content.set_margin_top(2);
    content.set_margin_bottom(2);
    content.append(&crate::ui::sidebar::disclosure_slot());
    content.append(&icon);
    content.append(&name);
    let row = gtk4::ListBoxRow::new();
    row.add_css_class("collection-root-row");
    row.set_child(Some(&content));
    row.set_tooltip_text(Some(&saved.query));
    row
}
