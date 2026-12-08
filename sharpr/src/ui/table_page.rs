use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::{gdk, gio, glib};

use crate::table::board::Hit;
use crate::ui::look::{key_button, key_label};
use crate::ui::table::canvas::{BarState, CardMeta, TableCanvas};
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
    /// The bar's start: where the cards came from, how many, and whether
    /// the layout is saved (D57, D58).
    source: gtk4::Label,
    count: gtk4::Label,
    badge: gtk4::Label,
    done: gtk4::Button,
    make_pile: gtk4::Button,
    pile: gtk4::MenuButton,
}

/// What the persistence badge says (D57): only a whole Workbench saves.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Badge {
    Loading,
    Saved,
    Saving,
    Failed(String),
    Session(Option<String>),
}

/// How a session-only board is kept (D57).
pub const SESSION_NOTE: &str =
    "Kept until another board opens or Sharpr quits. Only whole Workbenches save their layout.";

impl TablePage {
    pub fn new() -> Self {
        let canvas = TableCanvas::default();
        let root = gtk4::Overlay::new();
        root.set_child(Some(&canvas));

        let header = ModeControls::new();
        for part in [&header.start, &header.center, &header.end] {
            part.set_spacing(4);
        }

        // Start: TABLE, the source, its card count and the badge.
        header.start.append(&crate::ui::look::mode_word("TABLE"));
        let source = gtk4::Label::new(None);
        source.add_css_class("sharpr-mode-source");
        source.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        source.set_max_width_chars(22);
        source.set_xalign(0.0);
        header.start.append(&source);
        let count = gtk4::Label::new(Some("· 0"));
        count.add_css_class("sharpr-mode-meta");
        count.add_css_class("numeric");
        header.start.append(&count);
        let badge = gtk4::Label::new(Some("· session"));
        badge.add_css_class("sharpr-mode-meta");
        // The longest common states fit, so saving never moves the bar.
        badge.set_width_chars(9);
        badge.set_xalign(0.0);
        badge.set_has_tooltip(true);
        header.start.append(&badge);

        // Centre: Make Pile, Arrange ▾ and, for a focused pile, Pile ▾.
        let make_pile = key_button("Make Pile", "G");
        make_pile.set_action_name(Some("win.table-group"));
        make_pile.set_tooltip_text(Some("Gather the selected cards into one pile (G)"));
        let arrange = gtk4::MenuButton::new();
        arrange.set_label("Arrange");
        arrange.add_css_class("flat");
        arrange.set_tooltip_text(Some("Auto-Group, Tidy, Explode and layout Undo"));
        let arrange_menu = gio::Menu::new();
        arrange.set_menu_model(Some(&arrange_menu));
        {
            let weak = canvas.downgrade();
            arrange.set_create_popup_func(move |_| {
                if let Some(canvas) = weak.upgrade() {
                    fill_arrange_menu(&arrange_menu, &canvas.bar_state());
                }
            });
        }
        let pile = gtk4::MenuButton::new();
        pile.set_label("Pile");
        pile.add_css_class("flat");
        pile.set_tooltip_text(Some(
            "The focused pile: zoom, fold, rename, compare, save, explode",
        ));
        pile.set_visible(false);
        let pile_menu = gio::Menu::new();
        pile.set_menu_model(Some(&pile_menu));
        {
            let weak = canvas.downgrade();
            pile.set_create_popup_func(move |_| {
                if let Some(canvas) = weak.upgrade() {
                    fill_pile_menu(&pile_menu, &canvas.bar_state());
                }
            });
        }
        let layout_controls = header.center.clone();
        header.center.append(&make_pile);
        header.center.append(&arrange);
        header.center.append(&pile);

        // End: Fit, zoom, Map, Compare, and Done last before the window's
        // own controls.
        let fit = key_button("Fit", "0");
        fit.set_tooltip_text(Some("Show the whole table (0)"));
        let weak = canvas.downgrade();
        fit.connect_clicked(move |_| {
            if let Some(canvas) = weak.upgrade() {
                canvas.fit();
            }
        });
        let zoom = gtk4::Label::new(Some("100%"));
        zoom.set_width_chars(4);
        zoom.set_xalign(1.0);
        zoom.add_css_class("sharpr-mode-meta");
        zoom.add_css_class("numeric");
        header.end.append(&fit);
        header.end.append(&zoom);
        canvas.bind_zoom_label(&zoom);

        let minimap = gtk4::ToggleButton::new();
        minimap.add_css_class("flat");
        minimap.set_child(Some(&key_label("Map", "M")));
        minimap.update_property(&[gtk4::accessible::Property::Label("Map")]);
        minimap.set_tooltip_text(Some("Show where the view is on the whole table (M)"));
        let weak = canvas.downgrade();
        minimap.connect_toggled(move |toggle| {
            if let Some(canvas) = weak.upgrade() {
                canvas.set_minimap(toggle.is_active());
            }
        });
        header.end.append(&minimap);
        let compare = key_button("Compare", "Ctrl+⇧C");
        compare.set_action_name(Some("win.table-compare"));
        compare.set_tooltip_text(Some(
            "Compare the selected cards, 2 to 50, two at a time (Ctrl+Shift+C)",
        ));
        header.end.append(&compare);
        let done = key_button("Done", "Esc");
        done.remove_css_class("flat");
        done.add_css_class("sharpr-mode-done");
        done.set_action_name(Some("win.table"));
        done.set_tooltip_text(Some("Back to Browse (Esc)"));
        header.end.append(&done);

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

        let page = Self {
            root,
            canvas,
            header,
            minimap,
            layout_controls,
            arrived,
            source,
            count,
            badge,
            done,
            make_pile,
            pile,
        };
        page.set_badge(Badge::Session(None));
        page
    }

    /// Names the board's source on the bar (the tooltip has it in full) and
    /// where Done returns.
    pub fn set_source(&self, name: &str, detail: &str) {
        self.source.set_text(name);
        self.source.set_tooltip_text(Some(detail));
        self.source
            .update_property(&[gtk4::accessible::Property::Label(&format!("Table: {name}"))]);
    }

    /// The truthful persistence badge (D57, D58).
    pub fn set_badge(&self, badge: Badge) {
        let (text, tooltip) = match &badge {
            Badge::Loading => (
                "loading…",
                "Reading this Workbench's saved layout; changes made meanwhile stay in this session"
                    .to_owned(),
            ),
            Badge::Saved => (
                "saved",
                "This Workbench's layout is saved and comes back next time".to_owned(),
            ),
            Badge::Saving => (
                "saving…",
                "Saving the latest changes to this Workbench's layout".to_owned(),
            ),
            Badge::Failed(error) => (
                "save failed",
                format!(
                    "The layout couldn't be saved ({error}). The board stays as it is; Sharpr retries on the next change"
                ),
            ),
            Badge::Session(note) => (
                "session",
                match note {
                    Some(note) => format!("{note}. {SESSION_NOTE}"),
                    None => SESSION_NOTE.to_owned(),
                },
            ),
        };
        self.badge.set_text(&format!("· {text}"));
        self.badge.set_tooltip_text(Some(&tooltip));
        if matches!(badge, Badge::Failed(_)) {
            self.badge.add_css_class("warning");
        } else {
            self.badge.remove_css_class("warning");
        }
        self.done.set_tooltip_text(Some(match badge {
            Badge::Session(_) => "Back to Browse; this board waits until another opens (Esc)",
            _ => "Back to Browse; the layout is kept (Esc)",
        }));
    }

    #[cfg_attr(not(test), allow(dead_code))] // The GTK tests read it.
    pub fn badge_text(&self) -> String {
        self.badge.text().trim_start_matches("· ").to_owned()
    }

    #[cfg_attr(not(test), allow(dead_code))] // The GTK tests read it.
    pub fn source_text(&self) -> String {
        self.source.text().to_string()
    }

    /// Shows the bar state a frame reported.
    pub fn show_bar_state(&self, bar: &BarState) {
        self.count.set_text(&format!("· {}", bar.cards));
        self.count.set_tooltip_text(Some(&format!(
            "{} {} on the table",
            bar.cards,
            if bar.cards == 1 { "card" } else { "cards" }
        )));
        self.make_pile.set_tooltip_text(Some(if bar.pile_focused {
            "A pile is focused; select loose cards to make a new pile (G)"
        } else if bar.can_make_pile() {
            "Gather the selected cards into one pile (G)"
        } else {
            "Select two or more cards to make a pile (G)"
        }));
        self.pile.set_visible(bar.pile_focused && !bar.peek);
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
            append(&menu, "Explode Pile", "win.table-explode", "<Shift>g");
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

/// Arrange ▾ (D58): bulk layout tools; their keys work on the canvas too.
fn fill_arrange_menu(menu: &gio::Menu, bar: &BarState) {
    menu.remove_all();
    let tools = gio::Menu::new();
    append(
        &tools,
        "Auto-Group Loose Cards",
        "win.table-auto-group",
        "a",
    );
    append(&tools, "Tidy", "win.table-tidy", "t");
    if bar.pile_focused {
        append(&tools, "Explode Pile", "win.table-explode", "<Shift>g");
    }
    if bar.piles > 0 {
        append(&tools, "Explode All Piles", "win.table-explode-all", "");
    }
    menu.append_section(None, &tools);
    let history = gio::Menu::new();
    if bar.can_undo {
        append(&history, "Undo Layout", "win.table-undo", "<Control>z");
    }
    if bar.can_redo {
        append(
            &history,
            "Redo Layout",
            "win.table-redo",
            "<Control><Shift>z",
        );
    }
    if history.n_items() > 0 {
        menu.append_section(None, &history);
    }
}

/// Pile ▾ (D58): everything for the focused pile, reachable at any zoom.
fn fill_pile_menu(menu: &gio::Menu, bar: &BarState) {
    menu.remove_all();
    let look = gio::Menu::new();
    append(&look, "Zoom to Pile", "win.table-fit-selection", "f");
    append(
        &look,
        if bar.pile_folded { "Unfold" } else { "Fold" },
        "win.table-fold",
        "c",
    );
    append(&look, "Rename Pile…", "win.table-rename", "F2");
    menu.append_section(None, &look);
    let keep = gio::Menu::new();
    if bar.can_compare() {
        append(
            &keep,
            &format!("Compare Pile ({})", bar.compare),
            "win.table-compare",
            "<Control><Shift>c",
        );
    }
    if bar.compare > 0 {
        append(
            &keep,
            "Save Pile as Bucket…",
            "win.table-save-pile-bucket",
            "<Control>b",
        );
    }
    if keep.n_items() > 0 {
        menu.append_section(None, &keep);
    }
    let remove = gio::Menu::new();
    append(&remove, "Explode Pile", "win.table-explode", "<Shift>g");
    menu.append_section(None, &remove);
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
