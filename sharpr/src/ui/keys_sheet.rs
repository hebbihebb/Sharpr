//! The Keys Sheet (D58): every key from `keys.rs`, in three monospace
//! columns, opening on the active mode's sections, filtered as you type.
//! Escape clears a filter first, then closes. It replaces Libadwaita's
//! shortcuts dialog and runs in the window's sheet host.
use crate::ui::keys::{self, Group, Mode};
use crate::ui::sheet_host::Sheet;
use gtk4::{gdk, glib, prelude::*};
use std::rc::Rc;

/// Sheet name in the host.
pub const NAME: &str = "keys";
const COLUMNS: usize = 3;

struct Section {
    widget: gtk4::Box,
    rows: Vec<(&'static keys::Key, gtk4::Box)>,
}

struct Parts {
    columns: Vec<gtk4::Box>,
    sections: Vec<Section>,
    empty: gtk4::Label,
    filter: gtk4::Entry,
    scroll: gtk4::ScrolledWindow,
}

impl Parts {
    /// Shows the rows matching the filter and deals the visible sections
    /// into the columns, keeping reading order (down, then across).
    fn apply(&self) {
        let text = self.filter.text().to_string();
        let mut shown = Vec::new();
        for section in &self.sections {
            let mut count = 0;
            for (key, row) in &section.rows {
                let visible = key.matches(&text);
                row.set_visible(visible);
                count += visible as usize;
            }
            section.widget.set_visible(count > 0);
            if count > 0 {
                // A heading counts as a little more than a row.
                shown.push((section, count + 2));
            }
        }
        for column in &self.columns {
            while let Some(child) = column.first_child() {
                column.remove(&child);
            }
        }
        let total: usize = shown.iter().map(|(_, weight)| weight).sum();
        let target = total.div_ceil(COLUMNS).max(1);
        let mut column = 0;
        let mut filled = 0;
        for (section, weight) in shown {
            if filled > 0 && filled + weight / 2 > target && column + 1 < COLUMNS {
                column += 1;
                filled = 0;
            }
            self.columns[column].append(&section.widget);
            filled += weight;
        }
        let none = self.sections.iter().all(|s| !s.widget.is_visible());
        self.empty.set_visible(none);
        if none {
            self.empty
                .set_text(&format!("No keys match “{}”", text.trim()));
        }
        self.scroll.vadjustment().set_value(0.0);
    }
}

fn section(group: Group) -> Section {
    let widget = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
    widget.add_css_class("sharpr-keys-section");
    let heading = gtk4::Label::new(Some(&group.title().to_uppercase()));
    heading.add_css_class("sharpr-keys-heading");
    heading.set_xalign(0.0);
    widget.append(&heading);
    let mut rows = Vec::new();
    for key in keys::KEYS.iter().filter(|key| key.group == group) {
        let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        row.add_css_class("sharpr-keys-row");
        let text = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        text.set_hexpand(true);
        let label = gtk4::Label::new(Some(key.label));
        label.set_xalign(0.0);
        label.set_wrap(true);
        label.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
        label.set_max_width_chars(24);
        label.set_width_chars(12);
        text.append(&label);
        if let Some(note) = key.note {
            let note = gtk4::Label::new(Some(note));
            note.add_css_class("sharpr-keys-note");
            note.set_xalign(0.0);
            note.set_wrap(true);
            note.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
            note.set_max_width_chars(24);
            note.set_width_chars(12);
            text.append(&note);
        }
        row.append(&text);
        let cap = crate::ui::look::keycap(&key.keycap());
        cap.set_valign(gtk4::Align::Start);
        cap.set_tooltip_text(Some(&key.prose()));
        row.append(&cap);
        row.update_property(&[gtk4::accessible::Property::Label(&format!(
            "{}: {}",
            key.label,
            key.prose()
        ))]);
        widget.append(&row);
        rows.push((key, row));
    }
    Section { widget, rows }
}

/// Builds the sheet for `mode`.
pub fn build(mode: Mode) -> Sheet {
    let root = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    root.add_css_class("sharpr-keys-sheet");

    let bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    bar.add_css_class("sharpr-sheet-bar");
    bar.append(&crate::ui::look::mode_word("KEYS"));
    let filter = gtk4::Entry::new();
    filter.add_css_class("sharpr-keys-filter");
    filter.set_hexpand(true);
    filter.set_placeholder_text(Some("Filter: a word, a key, or a mode"));
    filter.set_primary_icon_name(Some("system-search-symbolic"));
    filter.update_property(&[gtk4::accessible::Property::Label("Filter keys")]);
    bar.append(&filter);
    let close = crate::ui::look::key_button("Close", &keys::cap("Escape"));
    close.set_tooltip_text(Some("Close (Esc)"));
    bar.append(&close);
    root.append(&bar);

    let body = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    let grid = gtk4::Box::new(gtk4::Orientation::Horizontal, 24);
    grid.set_homogeneous(true);
    grid.add_css_class("sharpr-keys-columns");
    let columns: Vec<gtk4::Box> = (0..COLUMNS)
        .map(|_| {
            let column = gtk4::Box::new(gtk4::Orientation::Vertical, 14);
            column.set_valign(gtk4::Align::Start);
            grid.append(&column);
            column
        })
        .collect();
    body.append(&grid);
    let empty = gtk4::Label::new(None);
    empty.add_css_class("sharpr-keys-empty");
    empty.set_visible(false);
    body.append(&empty);
    let scroll = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vscrollbar_policy(gtk4::PolicyType::Automatic)
        .propagate_natural_height(true)
        .propagate_natural_width(true)
        .child(&body)
        .build();
    scroll.set_vexpand(true);
    root.append(&scroll);

    let note = gtk4::Label::new(Some(keys::UNDO_NOTE));
    note.add_css_class("sharpr-keys-footnote");
    note.set_xalign(0.0);
    note.set_wrap(true);
    note.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
    root.append(&note);

    let parts = Rc::new(Parts {
        columns,
        sections: keys::order(mode).into_iter().map(section).collect(),
        empty,
        filter: filter.clone(),
        scroll,
    });
    parts.apply();
    {
        let parts = parts.clone();
        filter.connect_changed(move |_| parts.apply());
    }
    let mut sheet = Sheet::new(NAME, "Keys", &root);
    sheet.initial_focus = Some(filter.clone().upcast());
    sheet.close_on_backdrop = true;
    {
        let filter = filter.clone();
        sheet.on_key = Some(Rc::new(move |key, modifiers| {
            on_key(&filter, key, modifiers)
        }));
    }
    {
        let root = root.clone();
        close.connect_clicked(move |_| {
            if let Some(window) = root
                .root()
                .and_downcast::<crate::ui::window::SharprWindow>()
            {
                window.close_sheet();
            }
        });
    }
    sheet
}

/// Escape clears a filter before the host closes the sheet; typing on a
/// button goes to the filter.
fn on_key(filter: &gtk4::Entry, key: gdk::Key, modifiers: gdk::ModifierType) -> glib::Propagation {
    if key == gdk::Key::Escape {
        if filter.text().is_empty() {
            return glib::Propagation::Proceed;
        }
        filter.set_text("");
        filter.grab_focus();
        return glib::Propagation::Stop;
    }
    let plain = !modifiers.intersects(
        gdk::ModifierType::CONTROL_MASK
            | gdk::ModifierType::ALT_MASK
            | gdk::ModifierType::SUPER_MASK,
    );
    if let Some(ch) = key.to_unicode().filter(|c| plain && !c.is_control()) {
        if !filter.has_focus() && !ch.is_whitespace() {
            let mut text = filter.text().to_string();
            text.push(ch);
            filter.set_text(&text);
            filter.grab_focus();
            filter.set_position(-1);
            return glib::Propagation::Stop;
        }
    }
    glib::Propagation::Proceed
}

/// The section headings in reading order.
#[cfg(test)]
pub fn shown_groups(card: &gtk4::Widget) -> Vec<String> {
    fn walk(widget: &gtk4::Widget, out: &mut Vec<String>) {
        let mut child = widget.first_child();
        while let Some(current) = child {
            if current.has_css_class("sharpr-keys-section") && current.is_visible() {
                if let Some(heading) = current.first_child().and_downcast::<gtk4::Label>() {
                    out.push(heading.text().to_string());
                }
            } else {
                walk(&current, out);
            }
            child = current.next_sibling();
        }
    }
    let mut out = Vec::new();
    walk(card, &mut out);
    out
}

/// How many rows show.
#[cfg(test)]
pub fn shown_rows(card: &gtk4::Widget) -> usize {
    fn walk(widget: &gtk4::Widget) -> usize {
        let mut count = 0;
        let mut child = widget.first_child();
        while let Some(current) = child {
            if current.has_css_class("sharpr-keys-row") {
                count += (current.is_visible() && current.parent().is_some_and(|p| p.is_visible()))
                    as usize;
            } else {
                count += walk(&current);
            }
            child = current.next_sibling();
        }
        count
    }
    walk(card)
}
