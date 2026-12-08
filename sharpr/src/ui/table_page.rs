use gtk4::prelude::*;
use gtk4::{gdk, gio, glib};

use crate::table::board::{Board, Hit};
use crate::ui::look::keycap;
use crate::ui::table::canvas::TableCanvas;
use crate::ui::window::mode_header::ModeControls;

pub struct TablePage {
    root: gtk4::Overlay,
    pub canvas: TableCanvas,
    pub header: ModeControls,
    minimap: gtk4::ToggleButton,
    // Item 50 can append Auto-Group alongside the layout actions. Item 48
    // can add a tray to the page overlay above the canvas.
    layout_controls: gtk4::Box,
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

        Self {
            root,
            canvas,
            header,
            minimap,
            layout_controls,
        }
    }

    pub fn widget(&self) -> &gtk4::Overlay {
        &self.root
    }

    #[allow(dead_code)] // Slot for Auto-Group in item 50.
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
            .with_board(|board| board.pile(id).map(|p| p.title.clone()))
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
        if canvas.focused_pile().is_some() {
            append(&menu, "Zoom to pile", "win.table-fit-selection", "F");
            append(&menu, "Explode", "win.table-explode", "<Shift>g");
            append(&menu, "Rename pile…", "win.table-rename", "F2");
        } else if canvas.focused_path().is_some() {
            append(&menu, "Peek", "win.table-peek", "space");
            append(&menu, "Send Home…", "win.send-home", "<Control><Shift>p");
            append(&menu, "Crop Copy…", "win.table-crop", "<Control><Shift>g");
            append(&menu, "Rename…", "win.table-rename", "F2");
            append(&menu, "Show Similar", "win.table-similar", "");
            append(&menu, "Move to Trash", "win.table-trash", "Delete");
        }
        if canvas.selection().len() >= 2 {
            append(&menu, "Compare", "win.table-compare", "<Control><Shift>c");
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
