//! Help hub, User Guide, and About Sharpr as unified pure-GTK4 sheets (D46, D58).
use gtk4::prelude::*;
use gtk4::{gio, glib};
use std::cell::Cell;
use std::rc::Rc;

use crate::ui::sheet_host::Sheet;
use crate::ui::sheets;
use crate::ui::window::SharprWindow;

pub const HELP_NAME: &str = "help";
pub const MANUAL_NAME: &str = "manual";
pub const ABOUT_NAME: &str = "about";

/// One compact home for help and infrequently used maintenance actions.
pub fn show_help(parent: &SharprWindow) {
    let (root, content, _) = sheets::scrollable_sheet(parent, "Help", 420, 440);
    let chosen: Rc<Cell<Option<&'static str>>> = Rc::default();

    for (title, items) in [
        (
            "Help",
            vec![
                ("Keyboard Shortcuts", "win.show-help-overlay"),
                ("User Guide", "win.show-manual"),
                ("About Sharpr", "app.about"),
            ],
        ),
        (
            "Library Maintenance",
            vec![
                ("Turn Tags into Buckets…", "win.tags-to-buckets"),
                ("Remove Old Automatic Tags…", "win.remove-automatic-tags"),
            ],
        ),
    ] {
        let heading = (title != "Help").then_some(title);
        let section_box = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
        if let Some(h) = heading {
            let lbl = gtk4::Label::new(Some(&h.to_uppercase()));
            lbl.add_css_class("sharpr-group-heading");
            lbl.set_xalign(0.0);
            section_box.append(&lbl);
        }
        let list = gtk4::ListBox::new();
        list.add_css_class("sharpr-group-box");
        list.set_selection_mode(gtk4::SelectionMode::None);
        for (label, action) in items {
            let row_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
            let lbl = gtk4::Label::new(Some(label));
            lbl.add_css_class("sharpr-row-title");
            lbl.set_xalign(0.0);
            lbl.set_hexpand(true);
            let arrow = gtk4::Image::from_icon_name("go-next-symbolic");
            arrow.add_css_class("dim-label");
            row_box.append(&lbl);
            row_box.append(&arrow);
            let row = gtk4::ListBoxRow::new();
            row.set_child(Some(&row_box));
            row.set_activatable(true);
            unsafe {
                row.set_data("sharpr-action", action);
            }
            list.append(&row);
        }
        {
            let weak_parent = parent.downgrade();
            let chosen = chosen.clone();
            list.connect_row_activated(move |_, row| {
                if let Some(action) = unsafe {
                    row.data::<&'static str>("sharpr-action")
                        .map(|p| *p.as_ref())
                } {
                    chosen.set(Some(action));
                    if let Some(parent) = weak_parent.upgrade() {
                        parent.close_sheet();
                    }
                }
            });
        }
        section_box.append(&list);
        content.append(&section_box);
    }

    let weak_parent = parent.downgrade();
    let mut sheet = Sheet::new(HELP_NAME, "Help", &root);
    sheet.on_closed = Some(Box::new(move || {
        let Some(action) = chosen.take() else { return };
        let weak = weak_parent.clone();
        glib::idle_add_local_once(move || {
            if let Some(parent) = weak.upgrade() {
                let _ = gtk4::prelude::WidgetExt::activate_action(&parent, action, None);
            }
        });
    }));
    parent.present_sheet(sheet);
}

pub fn show_help_window(parent: &SharprWindow) {
    let bytes = gio::resources_lookup_data(
        "/io/github/hebbihebb/Sharpr/manual.md",
        gio::ResourceLookupFlags::NONE,
    )
    .expect("manual.md not bundled in GResource");
    let text = std::str::from_utf8(bytes.as_ref()).unwrap_or("");

    let (root, content, _) = sheets::scrollable_sheet(parent, "Sharpr Guide", 620, 480);
    content.set_spacing(0);
    content.set_margin_top(16);
    content.set_margin_bottom(24);
    content.set_margin_start(20);
    content.set_margin_end(20);
    render_markdown(text, &content);

    let sheet = Sheet::new(MANUAL_NAME, "Sharpr Guide", &root);
    parent.present_sheet(sheet);
}

/// Compact pure-GTK4 About Sharpr sheet (includes JetBrains Mono OFL licence).
pub fn show_about(parent: &SharprWindow) {
    let (root, body, _) = sheets::scrollable_sheet(parent, "About Sharpr", 500, 480);

    let header = gtk4::Box::new(gtk4::Orientation::Horizontal, 14);
    let icon = gtk4::Image::from_paintable(Some(&gdk4::Texture::from_resource(
        "/io/github/hebbihebb/Sharpr/512x512/apps/io.github.hebbihebb.Sharpr.png",
    )));
    icon.set_pixel_size(56);
    header.append(&icon);

    let meta = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
    meta.set_valign(gtk4::Align::Center);
    let name = gtk4::Label::new(Some(&format!("Sharpr {}", crate::app::APP_DISPLAY_VERSION)));
    name.add_css_class("title-2");
    name.set_xalign(0.0);
    let desc = gtk4::Label::new(Some(
        "Find, curate, and prepare wallpaper-grade images — offline, fast, pure GTK4.",
    ));
    desc.add_css_class("dim-label");
    desc.set_xalign(0.0);
    desc.set_wrap(true);
    let copy = gtk4::Label::new(Some("© 2026 Sharpr Contributors · GPL-3.0-only"));
    copy.add_css_class("caption");
    copy.add_css_class("dim-label");
    copy.set_xalign(0.0);
    meta.append(&name);
    meta.append(&desc);
    meta.append(&copy);
    header.append(&meta);
    body.append(&header);

    let links = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
    let repo = gtk4::LinkButton::with_label("https://github.com/hebbihebb/Sharpr", "Repository");
    let issues = gtk4::LinkButton::with_label(
        "https://github.com/hebbihebb/Sharpr/issues",
        "Report an Issue",
    );
    links.append(&repo);
    links.append(&issues);
    body.append(&links);

    let stack_section = sheets::Section::new(Some("Built With"), None, None::<&gtk4::Widget>);
    for (title, sub) in [
        ("GTK4", "https://gtk.org"),
        ("Rust", "https://rust-lang.org"),
        ("image-rs & glycin", "Image decoding"),
        ("SQLite + rusqlite", "Library and bucket storage"),
    ] {
        let row = sheets::Row::new(title, Some(sub));
        stack_section.add(&row.root);
    }
    body.append(&stack_section.root);

    let font_section = sheets::Section::new(
        Some("JetBrains Mono Licence"),
        Some("Copyright 2020 The JetBrains Mono Project Authors (SIL OFL 1.1)"),
        None::<&gtk4::Widget>,
    );
    let ofl = sheets::wrap_label(
        Some(include_str!("../../data/fonts/OFL.txt")),
        Some("caption"),
    );
    ofl.add_css_class("dim-label");
    ofl.set_selectable(true);
    sheets::pad(&ofl, 8);
    let expander = gtk4::Expander::new(Some("Show full OFL licence text"));
    expander.set_child(Some(&ofl));
    sheets::pad(&expander, 8);
    font_section.add(&expander);
    body.append(&font_section.root);

    let sheet = Sheet::new(ABOUT_NAME, "About Sharpr", &root);
    parent.present_sheet(sheet);
}

fn parse_link(line: &str) -> Option<(String, String)> {
    let line = line.trim();
    if !line.starts_with('[') {
        return None;
    }
    let close_bracket = line.find(']')?;
    let label = line[1..close_bracket].to_string();
    let rest = &line[close_bracket + 1..];
    if !rest.starts_with('(') || !rest.ends_with(')') {
        return None;
    }
    let url = rest[1..rest.len() - 1].to_string();
    Some((label, url))
}

fn inline_markup(text: &str) -> String {
    let escaped = text
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let code = replace_delimited(&escaped, "`", "<tt>", "</tt>");
    let bold = replace_delimited(&code, "**", "<b>", "</b>");
    replace_delimited(&bold, "*", "<i>", "</i>")
}

fn replace_delimited(input: &str, delim: &str, open: &str, close: &str) -> String {
    let mut result = String::with_capacity(input.len());
    let mut rest = input;
    loop {
        match rest.find(delim) {
            None => {
                result.push_str(rest);
                break;
            }
            Some(start) => {
                result.push_str(&rest[..start]);
                let after_open = &rest[start + delim.len()..];
                match after_open.find(delim) {
                    None => {
                        result.push_str(delim);
                        rest = after_open;
                    }
                    Some(end) => {
                        result.push_str(open);
                        result.push_str(&after_open[..end]);
                        result.push_str(close);
                        rest = &after_open[end + delim.len()..];
                    }
                }
            }
        }
    }
    result
}

fn add_label(
    container: &gtk4::Box,
    markup: &str,
    css_classes: &[&str],
    margin_top: i32,
    margin_bottom: i32,
) {
    let label = gtk4::Label::new(None);
    label.set_markup(markup);
    label.set_halign(gtk4::Align::Start);
    label.set_xalign(0.0);
    label.set_wrap(true);
    label.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
    label.set_margin_top(margin_top);
    label.set_margin_bottom(margin_bottom);
    for cls in css_classes {
        label.add_css_class(cls);
    }
    container.append(&label);
}

fn flush_table(rows: &mut Vec<Vec<String>>, container: &gtk4::Box) {
    if rows.is_empty() {
        return;
    }
    let grid = gtk4::Grid::new();
    grid.add_css_class("sharpr-manual-table");
    grid.set_halign(gtk4::Align::Fill);
    grid.set_hexpand(true);
    grid.set_margin_top(8);
    grid.set_margin_bottom(8);
    grid.set_column_spacing(18);
    grid.set_row_spacing(3);

    for (row_idx, cells) in rows.iter().enumerate() {
        for (col_idx, cell) in cells.iter().enumerate() {
            let label = gtk4::Label::new(None);
            let markup = if row_idx == 0 {
                format!("<b>{}</b>", inline_markup(cell))
            } else {
                inline_markup(cell)
            };
            label.set_markup(&markup);
            label.set_halign(gtk4::Align::Fill);
            label.set_valign(gtk4::Align::Start);
            label.set_xalign(0.0);
            label.set_wrap(true);
            label.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
            if col_idx == 0 {
                label.set_max_width_chars(22);
            } else {
                label.set_hexpand(true);
                label.set_width_chars(16);
            }
            grid.attach(&label, col_idx as i32, row_idx as i32, 1, 1);
        }
    }

    container.append(&grid);
    rows.clear();
}

fn flush_paragraph(buf: &mut Vec<String>, container: &gtk4::Box) {
    if buf.is_empty() {
        return;
    }
    let text = buf.join(" ");
    buf.clear();
    if text.trim().is_empty() {
        return;
    }
    let markup = inline_markup(&text);
    add_label(container, &markup, &[], 0, 6);
}

fn render_markdown(text: &str, container: &gtk4::Box) {
    let mut para_buf: Vec<String> = Vec::new();
    let mut table_buf: Vec<Vec<String>> = Vec::new();
    let mut first_heading = true;

    for line in text.lines() {
        if line.trim_start().starts_with('|') {
            flush_paragraph(&mut para_buf, container);
            if line.contains("---") {
                continue;
            }
            let cells: Vec<String> = line
                .trim()
                .trim_matches('|')
                .split('|')
                .map(|s| s.trim().to_string())
                .collect();
            table_buf.push(cells);
            continue;
        }

        if !table_buf.is_empty() {
            flush_table(&mut table_buf, container);
        }

        if let Some(rest) = line.strip_prefix("### ") {
            flush_paragraph(&mut para_buf, container);
            let markup = format!("<b>{}</b>", glib::markup_escape_text(rest));
            add_label(container, &markup, &[], 12, 4);
            continue;
        }
        if let Some(rest) = line.strip_prefix("## ") {
            flush_paragraph(&mut para_buf, container);
            let top = if first_heading { 0 } else { 20 };
            let markup = format!("<b><big>{}</big></b>", glib::markup_escape_text(rest));
            add_label(container, &markup, &["title-4"], top, 4);
            first_heading = false;
            continue;
        }
        if let Some(rest) = line.strip_prefix("# ") {
            flush_paragraph(&mut para_buf, container);
            let markup = format!("<b>{}</b>", glib::markup_escape_text(rest));
            add_label(container, &markup, &["title-2"], 0, 8);
            first_heading = false;
            continue;
        }

        if line.trim_start().starts_with('[') {
            if let Some((label, url)) = parse_link(line.trim()) {
                flush_paragraph(&mut para_buf, container);
                let btn = gtk4::LinkButton::with_label(&url, &label);
                btn.set_halign(gtk4::Align::Start);
                btn.set_margin_top(2);
                btn.set_margin_bottom(2);
                container.append(&btn);
                continue;
            }
        }

        if let Some(rest) = line.strip_prefix("- ").or_else(|| line.strip_prefix("* ")) {
            flush_paragraph(&mut para_buf, container);
            let markup = format!("• {}", inline_markup(rest));
            add_label(container, &markup, &[], 2, 2);
            continue;
        }

        if line.trim().is_empty() {
            flush_paragraph(&mut para_buf, container);
            continue;
        }

        para_buf.push(line.to_string());
    }

    if !table_buf.is_empty() {
        flush_table(&mut table_buf, container);
    }
    flush_paragraph(&mut para_buf, container);
}
