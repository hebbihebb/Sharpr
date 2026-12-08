//! Work section, recursive Workbench views, and the Send to Work picker.
use super::*;
use crate::workbench::{self, Destination, Listing, Workbench};

#[derive(Default)]
pub(super) struct Controller {
    rows: RefCell<Vec<Listing>>,
    links: RefCell<std::collections::HashMap<PathBuf, i64>>,
    opened: RefCell<Option<Workbench>>,
    refresh_running: Cell<bool>,
    refresh_again: Cell<bool>,
    pub(super) open_generation: Cell<u64>,
    pub(super) open_pending: Cell<bool>,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WorkPathKind {
    Ordinary,
    LooseInWork,
    InWorkbench(i64),
}

fn classify_work_path<'a>(
    path: &Path,
    work_root: &Path,
    workbenches: impl IntoIterator<Item = &'a Workbench>,
) -> WorkPathKind {
    let Ok(relative) = path.strip_prefix(work_root) else {
        return WorkPathKind::Ordinary;
    };
    if relative.components().count() >= 2 {
        for bench in workbenches {
            if bench.folder.path.parent() == Some(work_root)
                && path != bench.folder.path
                && path.starts_with(&bench.folder.path)
            {
                return WorkPathKind::InWorkbench(bench.id);
            }
        }
    }
    WorkPathKind::LooseInWork
}

impl SharprWindow {
    pub(crate) fn work_path_kind(&self, path: &Path) -> WorkPathKind {
        let work = &self.imp().workbenches;
        classify_work_path(
            path,
            &self.imp().state.borrow().work_root,
            work.rows
                .borrow()
                .iter()
                .map(|row| &row.workbench)
                .chain(work.opened.borrow().iter()),
        )
    }

    pub(crate) fn image_workbench(&self, path: &Path, allow_current: bool) -> Option<i64> {
        if let WorkPathKind::InWorkbench(id) = self.work_path_kind(path) {
            return (allow_current
                || self.imp().state.borrow().scope != ViewScope::Workbench(id)
                || self.browse_has_search())
            .then_some(id);
        }
        self.imp()
            .viewer
            .borrow()
            .as_ref()
            .filter(|viewer| viewer.current_path().as_deref() == Some(path))
            .and_then(|viewer| viewer.linked_workbench_id())
            .or_else(|| {
                self.imp()
                    .filmstrip
                    .borrow()
                    .as_ref()
                    .and_then(|strip| strip.search_workbench_link(path))
            })
            .or_else(|| self.imp().workbenches.links.borrow().get(path).copied())
    }

    pub(super) fn workbench_at_folder(&self, path: &Path) -> Option<Workbench> {
        self.imp()
            .workbenches
            .rows
            .borrow()
            .iter()
            .find(|row| row.workbench.folder.path == path)
            .map(|row| row.workbench.clone())
    }

    pub(super) fn workbench_scope(&self) -> workbench::Scope {
        let state = self.imp().state.borrow();
        workbench::Scope {
            root: state.work_root.clone(),
            library_roots: state.settings.library_roots(),
            disabled: state.disabled_folders.clone(),
        }
    }

    pub(super) fn setup_workbench_sidebar(&self, sidebar: &SidebarPane) {
        let weak = self.downgrade();
        self.imp()
            .state
            .borrow()
            .settings
            .connect_workbench_root_changed(move || {
                let weak = weak.clone();
                glib::idle_add_local_once(move || {
                    let Some(win) = weak.upgrade() else { return };
                    {
                        let mut state = win.imp().state.borrow_mut();
                        let root = state.settings.workbench_root();
                        if state.work_root == root {
                            return;
                        }
                        state.work_root = root;
                    }
                    win.imp().workbenches.links.borrow_mut().clear();
                    win.refresh_workbenches();
                });
            });
        let section = &sidebar.imp().workbench_box;
        let list = &sidebar.imp().workbench_list;
        list.add_css_class("navigation-sidebar");
        list.set_activate_on_single_click(true);
        list.set_selection_mode(gtk4::SelectionMode::Single);
        section.append(&crate::ui::sidebar::section_label("Work"));
        let scroll = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(168)
            .child(list)
            .build();
        section.append(&scroll);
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
        for (name, apply) in [
            (
                "workbench-table",
                Self::open_workbench_table as fn(&Self, Workbench),
            ),
            ("workbench-subfolder", Self::present_workbench_subfolder),
            ("workbench-compare", Self::compare_workbench),
        ] {
            let action = gio::SimpleAction::new(name, Some(glib::VariantTy::INT64));
            let weak = self.downgrade();
            action.connect_activate(move |_, param| {
                let (Some(win), Some(id)) = (weak.upgrade(), param.and_then(|p| p.get::<i64>()))
                else {
                    return;
                };
                if !win.browse_live() {
                    return;
                }
                let bench = win
                    .imp()
                    .workbenches
                    .rows
                    .borrow()
                    .iter()
                    .find(|row| row.workbench.id == id)
                    .map(|row| row.workbench.clone());
                if let Some(bench) = bench {
                    apply(&win, bench);
                }
            });
            self.add_action(&action);
        }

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

        shortcuts.set_name(Some("sharpr-work"));
        shortcuts.set_scope(gtk4::ShortcutScope::Managed);
        shortcuts.add_shortcut(gtk4::Shortcut::new(
            gtk4::ShortcutTrigger::parse_string("<Control><Shift>w"),
            Some(gtk4::CallbackAction::new(|widget, _| {
                let Some(win) = widget.downcast_ref::<SharprWindow>() else {
                    return glib::Propagation::Proceed;
                };
                if !win.browse_shortcut_allowed() {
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
                if !win.browse_shortcut_allowed() {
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
                if !win.browse_shortcut_allowed() {
                    return glib::Propagation::Proceed;
                }
                // A receipt naming a Workbench opens that one first.
                if win.activate_receipt_key(crate::ui::receipt::ReceiptKey::Open) {
                    return glib::Propagation::Stop;
                }
                let path = win
                    .imp()
                    .filmstrip
                    .borrow()
                    .as_ref()
                    .and_then(FilmstripPane::selected_single_path);
                if let Some(id) = path
                    .as_deref()
                    .and_then(|path| win.image_workbench(path, false))
                {
                    win.open_workbench_by_id(id);
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            })),
        ));
        self.add_controller(shortcuts);
    }

    fn open_workbench_table(&self, bench: Workbench) {
        self.open_workbench(bench, false, |win| {
            win.enter_table(Some(Default::default()))
        });
    }

    fn compare_workbench(&self, bench: Workbench) {
        self.open_workbench(bench, false, |win| {
            let state = win.imp().state.borrow();
            let paths = (0..state.library.image_count())
                .filter_map(|i| state.library.entry_at(i))
                .map(|entry| entry.path())
                .collect::<Vec<_>>();
            drop(state);
            if paths.len() >= 2 {
                win.enter_compare_mode(paths);
            }
        });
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
            move || {
                let listings = workbench::discover(&index, &scope)?;
                let links = if listings.is_empty() {
                    Default::default()
                } else {
                    index
                        .workbench_records(&scope.root)
                        .map_err(|error| error.to_string())?
                        .links
                        .into_iter()
                        .filter(|link| {
                            listings
                                .iter()
                                .any(|row| row.workbench.id == link.workbench_id)
                        })
                        .map(|link| (link.sent_home_path, link.workbench_id))
                        .collect()
                };
                Ok((listings, links))
            },
            move |result| {
                let Some(win) = weak.upgrade() else { return };
                let control = &win.imp().workbenches;
                control.refresh_running.set(false);
                if win.workbench_scope() == expected {
                    let (listings, links) = result.unwrap_or_default();
                    control.links.replace(links);
                    win.render_workbenches(listings);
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
            crate::ui::sidebar::detach_row_menu(&child);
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
            let target = workbench.id.to_variant();
            // A quiet ▦ on hover or selection opens this Workbench on
            // Table (D58); the keyboard has Alt+T and the row menu.
            let table = gtk4::Button::from_icon_name("sharpr-table-symbolic");
            table.add_css_class("flat");
            table.add_css_class("sharpr-row-table");
            table.set_focusable(false);
            table.set_focus_on_click(false);
            table.set_valign(gtk4::Align::Center);
            table.set_tooltip_text(Some(&format!("Open {name} on Table (Alt+T)")));
            table.update_property(&[gtk4::accessible::Property::Label(&format!(
                "Open {name} on Table"
            ))]);
            table.set_action_name(Some("win.workbench-table"));
            table.set_action_target_value(Some(&target));
            content.append(&table);
            let row = gtk4::ListBoxRow::builder()
                .child(&content)
                .tooltip_text(name)
                .build();
            row.set_widget_name(&format!("workbench-{}", workbench.id));
            let menu = gio::Menu::new();
            let item = gio::MenuItem::new(Some("Open on Table"), None);
            item.set_action_and_target_value(Some("win.workbench-table"), Some(&target));
            item.set_attribute_value("accel", Some(&"<Alt>t".to_variant()));
            menu.append_item(&item);
            crate::ui::sidebar::append_target(
                &menu,
                "Add Subfolder…",
                "win.workbench-subfolder",
                &target,
            );
            if listing.count >= 2 {
                crate::ui::sidebar::append_target(
                    &menu,
                    &format!("Compare Workbench ({})", listing.count),
                    "win.workbench-compare",
                    &target,
                );
            }
            crate::ui::sidebar::append_target(
                &menu,
                "Show in File Manager",
                "win.reveal-folder",
                &workbench.folder.path.to_string_lossy().to_variant(),
            );
            let popover = gtk4::PopoverMenu::from_model(Some(&menu));
            popover.set_parent(&row);
            popover.set_position(gtk4::PositionType::Right);
            unsafe {
                row.set_data("sidebar-menu", popover);
            }
            let right_click = gtk4::GestureClick::new();
            right_click.set_button(3);
            let weak_row = row.downgrade();
            right_click.connect_pressed(move |gesture, _, x, y| {
                if weak_row
                    .upgrade()
                    .is_some_and(|row| crate::ui::sidebar::popup_row_menu(&row, x, y))
                {
                    gesture.set_state(gtk4::EventSequenceState::Claimed);
                }
            });
            row.add_controller(right_click);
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
        control.open_pending.set(true);
        let scope = ViewScope::Workbench(workbench.id);
        self.retire_other_table_source(&scope);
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
                if win.imp().workbenches.open_generation.get() != generation {
                    return;
                }
                win.imp().workbenches.open_pending.set(false);
                if win.imp().state.borrow().scope != scope || win.workbench_scope() != expected {
                    return;
                }
                let paths = result.unwrap_or_else(|error| {
                    win.add_receipt(crate::ui::receipt::Receipt::new(&format!(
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
        if !self.browse_shortcut_allowed() {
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
        if !self.browse_live() {
            return;
        }
        let Ok(index) = self.workbench_index().inspect_err(|error| {
            self.add_receipt(crate::ui::receipt::Receipt::new(error));
        }) else {
            return;
        };
        if paths.is_empty() {
            return;
        }
        let scope = self.workbench_scope();
        let ticket = self.browse_ticket();
        if paths
            .iter()
            .any(|path| self.work_path_kind(path) != WorkPathKind::Ordinary)
        {
            self.add_receipt(crate::ui::receipt::Receipt::new(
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
                if !win.browse_reply_is_current(&ticket) || win.workbench_scope() != expected {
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
                            let mut state = win.imp().state.borrow_mut();
                            state.settings.set_workbench_root(&expected.root)?;
                            state.work_root = expected.root.clone();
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
        if !self.browse_live() {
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
        let ticket = self.browse_ticket();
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
                if !win.browse_reply_is_current(&ticket) {
                    return;
                }
                match result {
                    Ok(workbench) => win.open_workbench(workbench, false, |_| {}),
                    Err(error) => win.add_receipt(crate::ui::receipt::Receipt::new(&error)),
                }
            },
        );
    }

    fn request_send_home(&self) {
        if self.table_active() {
            self.request_table_send_home();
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
        let from_table = self.table_for_action().is_some();
        if !from_table && !self.browse_live() {
            return;
        }
        if !matches!(paths.as_slice(), [path] if matches!(self.work_path_kind(path), WorkPathKind::InWorkbench(_)))
        {
            self.add_receipt(crate::ui::receipt::Receipt::new(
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
                self.add_receipt(crate::ui::receipt::Receipt::new(&error));
                return;
            }
        };
        let control = &self.imp().workbenches;
        if control.picker_pending.replace(true) {
            return;
        }
        let scope = self.workbench_scope();
        let expected = scope.clone();
        let ticket = self.browse_ticket();
        let weak = self.downgrade();
        workbench_worker(
            move || workbench::plan_send_home(&index, &scope, &winner),
            move |result| {
                let Some(win) = weak.upgrade() else { return };
                win.imp().workbenches.picker_pending.set(false);
                let matching_mode = if from_table {
                    win.table_for_action().is_some()
                } else {
                    win.browse_live()
                };
                if !matching_mode
                    || win.browse_ticket() != ticket
                    || win.workbench_scope() != expected
                {
                    return;
                }
                match result {
                    Ok(plan) => win.present_send_home_sheet(plan, expected),
                    Err(error) => win.add_receipt(crate::ui::receipt::Receipt::new(&error)),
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
        let original_name =
            gtk4::CheckButton::with_label("Use the original's name (original kept in originals/)");
        if let Some(name) = plan
            .original_in_origin
            .as_deref()
            .filter(|_| plan.original_stamp.is_some())
            .and_then(|original| workbench::original_filename(original, &plan.winner))
        {
            content.append(&original_name);
            let custom_name = RefCell::new(entry.text());
            let entry = entry.clone();
            original_name.connect_toggled(move |check| {
                if check.is_active() {
                    custom_name.replace(entry.text());
                    entry.set_text(&name);
                } else {
                    entry.set_text(&custom_name.borrow());
                }
                entry.set_editable(!check.is_active());
            });
        }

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
            let earlier_name = earlier_name.to_owned();
            keep_both.connect_toggled(move |check| {
                note.set_text(&if check.is_active() {
                    format!("Keeps earlier winner “{earlier_name}” in this folder.")
                } else {
                    format!("Moves earlier winner “{earlier_name}” back into the Workbench.")
                });
            });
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
            let dest_label = dest_label.clone();
            move || {
                let value = entry.text();
                let destination = chosen_dest.borrow();
                let full_path = destination.as_ref().map(|folder| folder.join(value.trim()));
                dest_label.set_tooltip_text(
                    full_path
                        .as_ref()
                        .map(|path| path.to_string_lossy())
                        .as_deref(),
                );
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
                use_original_name: original_name.is_active(),
                original_stamp: plan.original_stamp,
            };
            sheet.close();
            win.send_home(request);
        });
        sheet.set_default_widget(Some(&send));
        sheet.present();
        entry.grab_focus();
    }
}

pub(super) fn workbench_name(workbench: &Workbench) -> &str {
    workbench
        .folder
        .path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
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

#[cfg(test)]
mod work_path_tests {
    use super::*;

    #[test]
    fn work_classification_requires_a_named_bench_and_component_boundary() {
        let bench = Workbench {
            id: 4,
            folder: workbench::Folder {
                path: "/Images/Work/Bench".into(),
                dev: 1,
                ino: 2,
                birth: String::new(),
            },
        };
        let kind = |path| classify_work_path(Path::new(path), Path::new("/Images/Work"), [&bench]);
        assert_eq!(kind("/Images/WorkOther/image.png"), WorkPathKind::Ordinary);
        assert_eq!(kind("/Images/Work/image.png"), WorkPathKind::LooseInWork);
        assert_eq!(kind("/Images/Work/Bench"), WorkPathKind::LooseInWork);
        assert_eq!(
            kind("/Images/Work/BenchOther/picture.png"),
            WorkPathKind::LooseInWork
        );
        assert_eq!(
            kind("/Images/Work/Bench/nested/picture.png"),
            WorkPathKind::InWorkbench(4)
        );
    }
}
