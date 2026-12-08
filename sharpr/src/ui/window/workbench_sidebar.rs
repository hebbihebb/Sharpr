//! Work section, recursive Workbench views, and the Send to Work picker.
use super::*;
use crate::workbench::{self, Destination, Listing, Workbench};

#[derive(Default)]
pub(super) struct Controller {
    rows: RefCell<Vec<Listing>>,
    opened: RefCell<Option<Workbench>>,
    refresh_running: Cell<bool>,
    refresh_again: Cell<bool>,
    open_generation: Cell<u64>,
    picker_pending: Cell<bool>,
}

pub(super) fn select_scope(list: &gtk4::ListBox, scope: &ViewScope) {
    let ViewScope::Workbench(id) = scope else {
        list.unselect_all();
        return;
    };
    let name = format!("workbench-{id}");
    let mut child = list.first_child();
    while let Some(widget) = child {
        if widget.widget_name() == name {
            list.select_row(widget.downcast_ref::<gtk4::ListBoxRow>());
            return;
        }
        child = widget.next_sibling();
    }
}

impl SharprWindow {
    pub(super) fn workbench_scope(&self) -> workbench::Scope {
        let state = self.imp().state.borrow();
        workbench::Scope {
            root: state.settings.workbench_root(),
            library_roots: state.settings.library_roots(),
            disabled: state.disabled_folders.clone(),
        }
    }

    pub(super) fn setup_workbench_sidebar(&self, sidebar: &SidebarPane) {
        let section = &sidebar.imp().workbench_box;
        let list = &sidebar.imp().workbench_list;
        list.add_css_class("navigation-sidebar");
        list.set_activate_on_single_click(true);
        list.set_selection_mode(gtk4::SelectionMode::Single);
        let heading = crate::ui::sidebar::section_label("Work");
        heading.set_hexpand(true);
        let subfolder = sidebar_button("folder-new-symbolic", "Add Subfolder");
        let compare = sidebar_button("view-dual-symbolic", "Compare Workbench images");
        let tools = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        tools.append(&heading);
        tools.append(&subfolder);
        tools.append(&compare);
        section.append(&tools);
        let scroll = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(168)
            .child(list)
            .build();
        section.append(&scroll);
        subfolder.set_sensitive(false);
        compare.set_sensitive(false);

        let weak = self.downgrade();
        list.connect_row_activated(move |_, row| {
            let Some(win) = weak.upgrade() else { return };
            if file_actions_blocked(win.upcast_ref()) {
                return;
            }
            let Some(workbench) = win
                .imp()
                .workbenches
                .rows
                .borrow()
                .get(row.index() as usize)
                .map(|listing| listing.workbench.clone())
            else {
                return;
            };
            win.open_workbench(workbench, false, |_| {});
            row.grab_focus();
        });
        let weak = self.downgrade();
        subfolder.connect_clicked(move |_| {
            let Some(win) = weak.upgrade() else { return };
            if !file_actions_blocked(win.upcast_ref()) {
                if let Some(workbench) = win.selected_workbench() {
                    win.present_workbench_subfolder(workbench);
                }
            }
        });
        let weak = self.downgrade();
        compare.connect_clicked(move |_| {
            let Some(win) = weak.upgrade() else { return };
            if !file_actions_blocked(win.upcast_ref()) && win.selected_workbench().is_some() {
                let paths = {
                    let state = win.imp().state.borrow();
                    let explicit = state.selection_explicit;
                    (0..state.library.image_count())
                        .filter_map(|i| state.library.entry_at(i))
                        .map(|entry| entry.path())
                        .filter(|path| !explicit || state.selected_paths.contains(path))
                        .collect::<Vec<_>>()
                };
                if paths.len() >= 2 {
                    win.enter_compare_mode(paths);
                } else {
                    win.add_toast(libadwaita::Toast::new(
                        "Select at least two images to compare",
                    ));
                }
            }
        });
        list.connect_selected_rows_changed(move |list| {
            let selected = list.selected_row();
            subfolder.set_sensitive(selected.is_some());
            compare.set_sensitive(selected.is_some());
        });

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
        shortcuts.set_scope(gtk4::ShortcutScope::Managed);
        shortcuts.add_shortcut(gtk4::Shortcut::new(
            gtk4::ShortcutTrigger::parse_string("<Control><Shift>w"),
            Some(gtk4::CallbackAction::new(|widget, _| {
                let Some(win) = widget.downcast_ref::<SharprWindow>() else {
                    return glib::Propagation::Proceed;
                };
                if !win.compare_selection_allowed() {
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
                if !win.compare_selection_allowed() && !win.table_active() {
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
                if !win.compare_selection_allowed() {
                    return glib::Propagation::Proceed;
                }
                if let Some(id) = win
                    .imp()
                    .viewer
                    .borrow()
                    .as_ref()
                    .and_then(|viewer| viewer.linked_workbench_id())
                {
                    win.open_workbench_by_id(id);
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            })),
        ));
        self.add_controller(shortcuts);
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

    pub(super) fn refresh_workbenches(&self) {
        let Ok(index) = self.workbench_index() else {
            return;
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
            move || workbench::discover(&index, &scope),
            move |result| {
                let Some(win) = weak.upgrade() else { return };
                let control = &win.imp().workbenches;
                control.refresh_running.set(false);
                if win.workbench_scope() == expected {
                    win.render_workbenches(result.unwrap_or_default());
                }
                if control.refresh_again.replace(false) {
                    win.refresh_workbenches();
                }
            },
        );
    }

    fn render_workbenches(&self, listings: Vec<Listing>) {
        let Some(sidebar) = self.imp().sidebar.borrow().clone() else {
            return;
        };
        let list = &sidebar.imp().workbench_list;
        if *self.imp().workbenches.rows.borrow() == listings {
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
            list.remove(&child);
        }
        for listing in &listings {
            let workbench = &listing.workbench;
            let name = workbench_name(workbench);
            let label = gtk4::Label::new(Some(name));
            label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            label.set_xalign(0.0);
            label.set_hexpand(true);
            let count = gtk4::Label::new(Some(&listing.count.to_string()));
            count.add_css_class("caption");
            count.add_css_class("dim-label");
            let content = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
            content.append(&label);
            content.append(&count);
            let row = gtk4::ListBoxRow::builder()
                .child(&content)
                .tooltip_text(name)
                .build();
            row.set_widget_name(&format!("workbench-{}", workbench.id));
            list.append(&row);
        }
        let scope = self.imp().state.borrow().scope.clone();
        let selected = self.selected_workbench();
        if let Some(selected) = selected {
            if let Some(current) = listings
                .iter()
                .map(|row| &row.workbench)
                .find(|workbench| workbench.id == selected.id)
            {
                if current.folder != selected.folder {
                    self.open_workbench(current.clone(), true, |_| {});
                }
            } else {
                self.imp().workbenches.opened.replace(None);
                load_virtual_async(&self.app_state(), &[]);
                self.present_browse_paths(None);
            }
        }
        self.imp().workbenches.rows.replace(listings);
        select_scope(list, &scope);
        if had_focus {
            if let Some(row) = list.selected_row() {
                row.grab_focus();
            }
        }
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
        let scope = ViewScope::Workbench(workbench.id);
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
                state.selected_paths.clear();
                state.selection_explicit = false;
            }
        }
        if !preserve_selection {
            load_virtual_async(&self.app_state(), &[]);
            self.present_browse_paths(None);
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
        let weak = self.downgrade();
        workbench_worker(
            move || workbench::images(&work_scope, &workbench),
            move |result| {
                let Some(win) = weak.upgrade() else { return };
                if win.imp().workbenches.open_generation.get() != generation
                    || win.imp().state.borrow().scope != scope
                    || win.workbench_scope() != expected
                {
                    return;
                }
                let paths = result.unwrap_or_else(|error| {
                    win.add_toast(libadwaita::Toast::new(&format!(
                        "Could not open Workbench. {error}"
                    )));
                    Vec::new()
                });
                load_virtual_async(&win.app_state(), &paths);
                win.present_browse_paths(preferred.as_deref());
                // Watch its folders, even with no images in it yet.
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

    fn request_send_to_work(&self) {
        if !self.compare_selection_allowed() {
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
        if self.visible_dialog().is_some() || file_actions_blocked(self.upcast_ref()) {
            return;
        }
        let Ok(index) = self.workbench_index().inspect_err(|error| {
            self.add_toast(libadwaita::Toast::new(error));
        }) else {
            return;
        };
        if paths.is_empty() {
            return;
        }
        let scope = self.workbench_scope();
        if paths.iter().any(|path| path.starts_with(&scope.root)) {
            self.add_toast(libadwaita::Toast::new(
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
                if win.workbench_scope() != expected {
                    return;
                }
                match result {
                    Ok(list) => win.present_send_picker(paths, expected, list),
                    Err(error) => win.choose_work_folder(paths, error),
                }
            },
        );
    }

    fn choose_work_folder(&self, paths: Vec<PathBuf>, reason: String) {
        let (sheet, content, buttons) = sheet(self, "Choose Work Folder");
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
        let sheet_weak = sheet.downgrade();
        choose.connect_clicked(move |choose| {
            let Some(sheet) = sheet_weak.upgrade() else {
                return;
            };
            let chooser = gtk4::FileDialog::builder()
                .title("Choose Work Folder")
                .build();
            let choose = choose.clone();
            let paths = paths.clone();
            let error = error.clone();
            let sheet_weak = sheet.downgrade();
            let window = window.clone();
            chooser.select_folder(Some(&sheet), None::<&gio::Cancellable>, move |result| {
                let (Some(win), Some(sheet), Some(root)) = (
                    window.upgrade(),
                    sheet_weak.upgrade(),
                    result.ok().and_then(|file| file.path()),
                ) else {
                    return;
                };
                let Ok(index) = win.workbench_index() else {
                    return;
                };
                let mut scope = win.workbench_scope();
                let previous = scope.clone();
                scope.root = root;
                let expected = scope.clone();
                choose.set_sensitive(false);
                let weak = win.downgrade();
                let sheet_weak = sheet.downgrade();
                workbench_worker(
                    move || {
                        scope.choose_root()?;
                        workbench::discover(&index, &scope)
                    },
                    move |result| {
                        choose.set_sensitive(true);
                        let (Some(win), Some(sheet)) = (weak.upgrade(), sheet_weak.upgrade())
                        else {
                            return;
                        };
                        if win.workbench_scope() != previous || !sheet.is_visible() {
                            return;
                        }
                        match result.and_then(|list| {
                            win.imp()
                                .state
                                .borrow()
                                .settings
                                .set_workbench_root(&expected.root)?;
                            Ok(list)
                        }) {
                            Ok(list) => {
                                sheet.close();
                                win.refresh_workbenches();
                                win.present_send_picker(paths, expected, list);
                            }
                            Err(problem) => error.set_text(&problem),
                        }
                    },
                );
            });
        });
        sheet.set_default_widget(Some(&choose));
        sheet.present();
    }

    fn present_send_picker(
        &self,
        paths: Vec<PathBuf>,
        scope: workbench::Scope,
        listings: Vec<Listing>,
    ) {
        let (sheet, content, buttons) = sheet(self, "Send to Work");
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
        entry.connect_changed(move |_| validate());
        let weak = self.downgrade();
        let sheet_weak = sheet.downgrade();
        let entry_c = entry.clone();
        send.connect_clicked(move |_| {
            let (Some(win), Some(sheet)) = (weak.upgrade(), sheet_weak.upgrade()) else {
                return;
            };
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
        sheet.set_default_widget(Some(&send));
        sheet.present();
        entry.grab_focus();
    }

    fn present_workbench_subfolder(&self, workbench: Workbench) {
        let (sheet, content, buttons) = sheet(self, "Add Subfolder");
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
        let sheet_weak = sheet.downgrade();
        let field = entry.clone();
        create.connect_clicked(move |_| {
            let (Some(win), Some(sheet)) = (weak.upgrade(), sheet_weak.upgrade()) else {
                return;
            };
            let name = field.text();
            let Ok(name) = workbench::folder_name(name.as_str()) else {
                return;
            };
            sheet.close();
            win.add_workbench_subfolder(workbench.clone(), name.into());
        });
        sheet.set_default_widget(Some(&create));
        sheet.present();
        entry.grab_focus();
    }

    pub(super) fn open_workbench_by_id(&self, id: i64) {
        if file_actions_blocked(self.upcast_ref()) {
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
                match result {
                    Ok(workbench) => win.open_workbench(workbench, false, |_| {}),
                    Err(error) => win.add_toast(libadwaita::Toast::new(&error)),
                }
            },
        );
    }

    fn request_send_home(&self) {
        if self.table_active() {
            let paths = self
                .table()
                .map(|table| table.page.canvas.selection())
                .unwrap_or_default();
            self.request_send_home_paths(paths);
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
        if (!self.table_active() && file_actions_blocked(self.upcast_ref()))
            || self.visible_dialog().is_some()
        {
            return;
        }
        if paths.len() != 1 {
            self.add_toast(libadwaita::Toast::new(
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
                self.add_toast(libadwaita::Toast::new(&error));
                return;
            }
        };
        let control = &self.imp().workbenches;
        if control.picker_pending.replace(true) {
            return;
        }
        let scope = self.workbench_scope();
        let expected = scope.clone();
        let weak = self.downgrade();
        workbench_worker(
            move || workbench::plan_send_home(&index, &scope, &winner),
            move |result| {
                let Some(win) = weak.upgrade() else { return };
                win.imp().workbenches.picker_pending.set(false);
                if win.workbench_scope() != expected {
                    return;
                }
                match result {
                    Ok(plan) => win.present_send_home_sheet(plan, expected),
                    Err(error) => win.add_toast(libadwaita::Toast::new(&error)),
                }
            },
        );
    }

    fn present_send_home_sheet(&self, plan: workbench::SendHomePlan, scope: workbench::Scope) {
        let (sheet, content, buttons) = sheet(self, "Send Home");
        let chosen_dest: Rc<RefCell<Option<PathBuf>>> =
            Rc::new(RefCell::new(plan.origin_folder.clone()));

        let name_label = gtk4::Label::builder().label("Filename").xalign(0.0).build();
        name_label.add_css_class("caption");
        name_label.add_css_class("dim-label");
        content.append(&name_label);

        let entry = name_entry("Filename");
        entry.set_text(&plan.suggested_filename);
        content.append(&entry);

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

        let keep_both = gtk4::CheckButton::with_label("Keep both");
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
        }

        let send = gtk4::Button::with_label("Send Home");
        send.add_css_class("suggested-action");
        buttons.append(&send);
        let error = name_error(&content);

        let update_valid = {
            let entry = entry.clone();
            let error = error.clone();
            let send = send.clone();
            let chosen_dest = chosen_dest.clone();
            move || {
                let value = entry.text();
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
            let sheet_weak = sheet.downgrade();
            let chosen_dest = chosen_dest.clone();
            let dest_label = dest_label.clone();
            let on_pick = update_valid.clone();
            let initial = scope.library_roots.first().cloned();
            choose_dest.connect_clicked(move |_| {
                let Some(sheet) = sheet_weak.upgrade() else {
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
                dialog.select_folder(Some(&sheet), None::<&gio::Cancellable>, move |result| {
                    if let Ok(Some(path)) = result.map(|f| f.path()) {
                        dest_label.set_text(&format!("To {}", path.display()));
                        *chosen_dest.borrow_mut() = Some(path);
                        on_pick();
                    }
                });
            });
        }

        let weak = self.downgrade();
        let sheet_weak = sheet.downgrade();
        let field = entry.clone();
        let keep_both_btn = keep_both.clone();
        let chosen_dest_submit = chosen_dest.clone();
        send.connect_clicked(move |_| {
            let (Some(win), Some(sheet)) = (weak.upgrade(), sheet_weak.upgrade()) else {
                return;
            };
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
            };
            sheet.close();
            win.send_home(request);
        });
        sheet.set_default_widget(Some(&send));
        sheet.present();
        entry.grab_focus();
    }
}

fn workbench_name(workbench: &Workbench) -> &str {
    workbench
        .folder
        .path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
}

fn sidebar_button(icon: &str, title: &str) -> gtk4::Button {
    let button = gtk4::Button::from_icon_name(icon);
    button.set_tooltip_text(Some(title));
    button.update_property(&[gtk4::accessible::Property::Label(title)]);
    button.add_css_class("flat");
    button
}

pub(super) fn sheet(parent: &SharprWindow, title: &str) -> (gtk4::Window, gtk4::Box, gtk4::Box) {
    let window = gtk4::Window::builder()
        .title(title)
        .transient_for(parent)
        .modal(true)
        .destroy_with_parent(true)
        .resizable(false)
        .default_width(420)
        .build();
    window.add_css_class("sharpr");
    window.add_css_class("sharpr-mono-all");
    window.add_css_class("sharpr-sheet");
    let body = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    body.set_margin_top(12);
    body.set_margin_bottom(12);
    body.set_margin_start(12);
    body.set_margin_end(12);
    let content = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    let buttons = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    buttons.set_halign(gtk4::Align::End);
    let cancel = gtk4::Button::with_label("Cancel");
    let weak = window.downgrade();
    cancel.connect_clicked(move |_| {
        if let Some(window) = weak.upgrade() {
            window.close();
        }
    });
    buttons.append(&cancel);
    body.append(&content);
    body.append(&buttons);
    window.set_child(Some(&body));
    let keys = gtk4::EventControllerKey::new();
    let weak = window.downgrade();
    keys.connect_key_pressed(move |_, key, _, _| {
        if key == gdk4::Key::Escape {
            if let Some(window) = weak.upgrade() {
                window.close();
            }
            glib::Propagation::Stop
        } else {
            glib::Propagation::Proceed
        }
    });
    window.add_controller(keys);
    (window, content, buttons)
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
