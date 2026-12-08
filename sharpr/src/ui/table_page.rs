use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{gdk, gio, glib};

use crate::table::board::{Board, Hit};
use crate::ui::look::keycap;
use crate::ui::table::canvas::{CardMeta, TableCanvas};
use crate::ui::window::mode_header::ModeControls;

/// Files that appeared in the board's source while it was open, waiting
/// to be placed: a quiet tray in the canvas corner, hidden when empty.
struct ArrivedTray {
    root: gtk4::Box,
    heading: gtk4::ToggleButton,
    list: gtk4::Box,
    items: RefCell<Vec<(PathBuf, CardMeta)>>,
}

/// How many arrived names the tray lists before "and N more".
const TRAY_NAMES: usize = 6;

pub struct TablePage {
    root: gtk4::Overlay,
    pub canvas: TableCanvas,
    pub header: ModeControls,
    minimap: gtk4::ToggleButton,
    layout_controls: gtk4::Box,
    arrived: Rc<ArrivedTray>,
}

impl TablePage {
    pub fn new() -> Self {
        let canvas = TableCanvas::default();
        let root = gtk4::Overlay::new();
        root.set_child(Some(&canvas));

        let header = ModeControls::new();
        let done = action_button("Done", "Esc", "win.table");
        header.start.append(&done);

        let fit = button("Fit", "0");
        let weak = canvas.downgrade();
        fit.connect_clicked(move |_| {
            if let Some(canvas) = weak.upgrade() {
                canvas.fit();
            }
        });
        let zoom = gtk4::Label::new(Some("100%"));
        zoom.set_width_chars(4);
        zoom.add_css_class("caption");
        header.start.append(&fit);
        header.start.append(&zoom);
        canvas.bind_zoom_label(&zoom);

        let layout_controls = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        for (label, key, apply) in [
            ("Tidy", "T", tidy as fn(&TableCanvas)),
            ("Group", "G", TableCanvas::group),
            ("Explode", "⇧G", TableCanvas::explode),
        ] {
            let button = button(label, key);
            let weak = canvas.downgrade();
            button.connect_clicked(move |_| {
                if let Some(canvas) = weak.upgrade() {
                    apply(&canvas);
                }
            });
            layout_controls.append(&button);
        }
        layout_controls.append(&action_button("Auto-Group", "A", "win.table-auto-group"));
        header.center.append(&layout_controls);

        let minimap = gtk4::ToggleButton::new();
        minimap.add_css_class("flat");
        minimap.set_child(Some(&button_content("Minimap", "M")));
        let weak = canvas.downgrade();
        minimap.connect_toggled(move |toggle| {
            if let Some(canvas) = weak.upgrade() {
                canvas.set_minimap(toggle.is_active());
            }
        });
        header.end.append(&minimap);
        header
            .end
            .append(&action_button("Compare", "⌃⇧C", "win.table-compare"));

        let weak = canvas.downgrade();
        let menu = gtk4::GestureClick::new();
        menu.set_button(3);
        menu.connect_pressed(move |gesture, _, x, y| {
            let Some(canvas) = weak.upgrade() else { return };
            if canvas.peek_open() || canvas.focus_at((x, y)) == Hit::Empty {
                return;
            }
            gesture.set_state(gtk4::EventSequenceState::Claimed);
            canvas.grab_focus();
            Self::context_menu(&canvas, (x as i32, y as i32));
        });
        canvas.add_controller(menu);

        let arrived = Rc::new(ArrivedTray::new());
        root.add_overlay(&arrived.root);
        {
            let weak = canvas.downgrade();
            let tray = Rc::downgrade(&arrived);
            let place = gtk4::Button::with_label("Place on board");
            place.add_css_class("flat");
            place.connect_clicked(move |_| {
                let (Some(canvas), Some(tray)) = (weak.upgrade(), tray.upgrade()) else {
                    return;
                };
                let items = tray.items.take();
                tray.render();
                let count = canvas.place_arrived(items);
                if count > 0 {
                    canvas.show_status(format!(
                        "Placed {count} arrived {}",
                        if count == 1 { "image" } else { "images" }
                    ));
                }
                canvas.grab_focus();
            });
            arrived.root.append(&place);
        }

        Self {
            root,
            canvas,
            header,
            minimap,
            layout_controls,
            arrived,
        }
    }

    /// Adds files to the Arrived tray (once each), e.g. from live
    /// reconciliation or a Workbench's files with no saved place.
    pub fn push_arrived(&self, items: Vec<(PathBuf, CardMeta)>) {
        {
            let mut held = self.arrived.items.borrow_mut();
            for (path, meta) in items {
                if !held.iter().any(|(p, _)| *p == path) {
                    held.push((path, meta));
                }
            }
        }
        self.arrived.render();
    }

    /// Drops files that left (deleted or moved outside) from the tray.
    pub fn remove_arrived(&self, paths: &[PathBuf]) {
        self.arrived
            .items
            .borrow_mut()
            .retain(|(path, _)| !paths.contains(path));
        self.arrived.render();
    }

    #[cfg_attr(not(test), allow(dead_code))] // Item 48 and the GTK tests.
    pub fn arrived_count(&self) -> usize {
        self.arrived.items.borrow().len()
    }

    pub fn clear_arrived(&self) {
        self.arrived.items.borrow_mut().clear();
        self.arrived.render();
    }

    /// Whether `path` waits in the tray.
    #[allow(dead_code)] // Fed by item 48 through `table_files_arrived`.
    pub fn is_arrived(&self, path: &Path) -> bool {
        self.arrived.items.borrow().iter().any(|(p, _)| p == path)
    }

    /// Places everything in the tray, as its button does.
    #[cfg_attr(not(test), allow(dead_code))] // Item 48 and the GTK tests.
    pub fn place_all_arrived(&self) -> usize {
        let items = self.arrived.items.take();
        self.arrived.render();
        self.canvas.place_arrived(items)
    }

    /// Save Pile as Bucket…: a small sheet over the canvas with the name
    /// prefilled from the pile's title or suggested label. `save` gets the
    /// chosen name.
    pub fn save_pile_sheet(&self, name: &str, count: usize, save: impl Fn(String) + 'static) {
        let heading = gtk4::Label::new(Some(&format!(
            "Save {count} {} as a bucket",
            if count == 1 { "image" } else { "images" }
        )));
        heading.add_css_class("heading");
        heading.set_xalign(0.0);
        let entry = gtk4::Entry::new();
        entry.set_text(name);
        entry.set_placeholder_text(Some("Bucket name"));
        entry.set_width_chars(28);
        entry.update_property(&[gtk4::accessible::Property::Label("Bucket name")]);
        let note = gtk4::Label::new(Some(
            "A copy of the pile now; later changes to the pile don't follow",
        ));
        note.add_css_class("caption");
        note.add_css_class("dim-label");
        note.set_xalign(0.0);
        note.set_wrap(true);
        note.set_max_width_chars(36);
        let cancel = gtk4::Button::with_label("Cancel");
        let create = gtk4::Button::with_label("Save Bucket");
        create.add_css_class("suggested-action");
        create.set_sensitive(!name.trim().is_empty());
        let buttons = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        buttons.set_homogeneous(true);
        buttons.append(&cancel);
        buttons.append(&create);
        let content = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
        for margin in [
            gtk4::Widget::set_margin_top,
            gtk4::Widget::set_margin_bottom,
            gtk4::Widget::set_margin_start,
            gtk4::Widget::set_margin_end,
        ] {
            margin(content.upcast_ref(), 6);
        }
        content.append(&heading);
        content.append(&entry);
        content.append(&note);
        content.append(&buttons);

        let popover = gtk4::Popover::new();
        popover.add_css_class("sharpr-picker");
        popover.add_css_class("sharpr-save-pile");
        popover.set_child(Some(&content));
        popover.set_parent(&self.canvas);
        popover.set_pointing_to(Some(&gdk::Rectangle::new(
            self.canvas.width() / 2,
            40,
            1,
            1,
        )));
        popover.set_default_widget(Some(&create));
        entry.set_activates_default(true);
        {
            let create = create.clone();
            entry.connect_changed(move |entry| {
                create.set_sensitive(!entry.text().trim().is_empty());
            });
        }
        {
            let close = popover.downgrade();
            cancel.connect_clicked(move |_| {
                if let Some(popover) = close.upgrade() {
                    popover.popdown();
                }
            });
        }
        {
            let close = popover.downgrade();
            let entry = entry.clone();
            create.connect_clicked(move |_| {
                let name = entry.text().trim().to_owned();
                if name.is_empty() {
                    return;
                }
                if let Some(popover) = close.upgrade() {
                    popover.popdown();
                }
                save(name);
            });
        }
        let canvas = self.canvas.downgrade();
        popover.connect_closed(move |popover| {
            let popover = popover.clone();
            glib::idle_add_local_once(move || popover.unparent());
            if let Some(canvas) = canvas.upgrade() {
                canvas.grab_focus();
            }
        });
        popover.popup();
        entry.grab_focus();
        entry.select_region(0, -1);
    }

    pub fn widget(&self) -> &gtk4::Overlay {
        &self.root
    }

    #[allow(dead_code)] // Room for more layout actions.
    pub fn layout_controls(&self) -> &gtk4::Box {
        &self.layout_controls
    }

    pub fn toggle_minimap(&self) {
        self.minimap.set_active(!self.minimap.is_active());
    }

    pub fn rename_pile(&self) {
        let Some(id) = self.canvas.focused_pile() else {
            return;
        };
        let Some(Some(title)) = self
            .canvas
            .snapshot(|board, _| board.pile(id).map(|p| p.title.clone()))
        else {
            return;
        };
        let entry = gtk4::Entry::new();
        entry.set_text(&title);
        entry.set_placeholder_text(Some("Pile name"));
        entry.update_property(&[gtk4::accessible::Property::Label("Pile name")]);

        let popover = gtk4::Popover::new();
        popover.set_child(Some(&entry));
        popover.set_parent(&self.canvas);
        popover.set_pointing_to(Some(&gdk::Rectangle::new(
            self.canvas.width() / 2,
            40,
            1,
            1,
        )));
        let canvas = self.canvas.downgrade();
        let close = popover.downgrade();
        entry.connect_activate(move |entry| {
            if let Some(canvas) = canvas.upgrade() {
                canvas.with_board(|board| board.rename_pile(id, entry.text().trim().to_owned()));
            }
            if let Some(popover) = close.upgrade() {
                popover.popdown();
            }
        });
        popover.connect_closed(|popover| {
            let popover = popover.clone();
            glib::idle_add_local_once(move || popover.unparent());
        });
        popover.popup();
        entry.grab_focus();
        entry.select_region(0, -1);
    }

    pub fn keyboard_menu(&self) {
        Self::context_menu(
            &self.canvas,
            (self.canvas.width() / 2, self.canvas.height() / 2),
        );
    }

    fn context_menu(canvas: &TableCanvas, (x, y): (i32, i32)) {
        let menu = gio::Menu::new();
        if let Some(pid) = canvas.focused_pile() {
            let folded = canvas
                .snapshot(|board, _| board.pile(pid).is_some_and(|pile| pile.folded))
                .unwrap_or(false);
            append(&menu, "Zoom to pile", "win.table-fit-selection", "F");
            append(
                &menu,
                if folded { "Unfold pile" } else { "Fold pile" },
                "win.table-fold",
                "c",
            );
            append(&menu, "Explode", "win.table-explode", "<Shift>g");
            append(&menu, "Rename pile…", "win.table-rename", "F2");
            append(
                &menu,
                "Save Pile as Bucket…",
                "win.table-save-pile-bucket",
                "<Control>b",
            );
        } else if canvas.focused_path().is_some() {
            append(&menu, "Peek", "win.table-peek", "space");
            if canvas
                .root()
                .and_downcast::<super::window::SharprWindow>()
                .is_some_and(|win| win.table_can_send_home(&canvas.selection()))
            {
                append(&menu, "Send Home…", "win.send-home", "<Control><Shift>p");
            }
            append(&menu, "Crop Copy…", "win.table-crop", "<Control><Shift>g");
            append(&menu, "Rename…", "win.table-rename", "F2");
            append(
                &menu,
                "Show Similar",
                "win.table-similar",
                "<Control><Shift>s",
            );
            append(&menu, "Move to Trash", "win.table-trash", "Delete");
        }
        let count = canvas.selection().len();
        if (2..=50).contains(&count) {
            append(
                &menu,
                &format!("Compare {count}"),
                "win.table-compare",
                "<Control><Shift>c",
            );
        }
        if menu.n_items() == 0 {
            return;
        }

        let popover = gtk4::PopoverMenu::from_model(Some(&menu));
        popover.set_parent(canvas);
        popover.set_pointing_to(Some(&gdk::Rectangle::new(x, y, 1, 1)));
        popover.connect_closed(|popover| {
            glib::idle_add_local_once({
                let popover = popover.clone();
                move || popover.unparent()
            });
        });
        popover.popup();
    }
}

fn tidy(canvas: &TableCanvas) {
    canvas.with_board(Board::tidy);
}

fn button_content(label: &str, key: &str) -> gtk4::Box {
    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
    row.append(&gtk4::Label::new(Some(label)));
    row.append(&keycap(key));
    row
}

fn button(label: &str, key: &str) -> gtk4::Button {
    let button = gtk4::Button::new();
    button.add_css_class("flat");
    button.set_child(Some(&button_content(label, key)));
    button
}

fn action_button(label: &str, key: &str, name: &str) -> gtk4::Button {
    let button = button(label, key);
    button.set_action_name(Some(name));
    button
}

fn append(menu: &gio::Menu, label: &str, action: &str, key: &str) {
    let item = gio::MenuItem::new(Some(label), Some(action));
    if !key.is_empty() {
        item.set_attribute_value("accel", Some(&key.to_variant()));
    }
    menu.append_item(&item);
}

impl ArrivedTray {
    fn new() -> Self {
        let root = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
        root.add_css_class("sharpr-arrived");
        root.set_halign(gtk4::Align::End);
        root.set_valign(gtk4::Align::End);
        root.set_margin_end(12);
        root.set_margin_bottom(12);
        root.set_visible(false);
        let heading = gtk4::ToggleButton::new();
        heading.add_css_class("flat");
        heading.set_active(true);
        heading.set_tooltip_text(Some("Show or hide the arrived files"));
        let list = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
        list.add_css_class("sharpr-arrived-list");
        {
            let list = list.clone();
            heading.connect_toggled(move |toggle| list.set_visible(toggle.is_active()));
        }
        root.append(&heading);
        root.append(&list);
        Self {
            root,
            heading,
            list,
            items: RefCell::new(Vec::new()),
        }
    }

    fn render(&self) {
        let items = self.items.borrow();
        self.root.set_visible(!items.is_empty());
        self.heading
            .set_label(&format!("Arrived ({})", items.len()));
        while let Some(child) = self.list.first_child() {
            self.list.remove(&child);
        }
        for (path, _) in items.iter().take(TRAY_NAMES) {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let label = gtk4::Label::new(Some(&name));
            label.set_xalign(0.0);
            label.set_ellipsize(gtk4::pango::EllipsizeMode::Middle);
            label.set_max_width_chars(28);
            label.add_css_class("caption");
            label.set_tooltip_text(Some(&path.to_string_lossy()));
            self.list.append(&label);
        }
        if items.len() > TRAY_NAMES {
            let more = gtk4::Label::new(Some(&format!("and {} more", items.len() - TRAY_NAMES)));
            more.set_xalign(0.0);
            more.add_css_class("caption");
            more.add_css_class("dim-label");
            self.list.append(&more);
        }
    }
}
