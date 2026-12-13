//! Unified pure-GTK4 darkroom-instrument sheet builders (D46, D58).

use std::cell::RefCell;
use std::rc::Rc;

use gtk4::prelude::*;

use crate::ui::keys;
use crate::ui::look;
use crate::ui::sheet_host::Sheet;
use crate::ui::window::SharprWindow;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Suggested,
    Destructive,
}

pub fn bytes(n: u64) -> String {
    let n = n as f64;
    if n >= 1e9 {
        format!("{:.1} GB", n / 1e9)
    } else if n >= 1e6 {
        format!("{:.1} MB", n / 1e6)
    } else {
        format!("{:.0} KB", n / 1e3)
    }
}

pub fn pad(widget: &impl IsA<gtk4::Widget>, px: i32) {
    widget.set_margin_top(px);
    widget.set_margin_bottom(px);
    widget.set_margin_start(px);
    widget.set_margin_end(px);
}

pub fn wrap_label(text: Option<&str>, class: Option<&str>) -> gtk4::Label {
    let lbl = gtk4::Label::new(text);
    if let Some(class) = class {
        lbl.add_css_class(class);
    }
    lbl.set_xalign(0.0);
    lbl.set_wrap(true);
    lbl.set_wrap_mode(pango::WrapMode::WordChar);
    lbl
}

pub fn flat_btn(label: &str, tooltip: Option<&str>) -> gtk4::Button {
    let btn = gtk4::Button::with_label(label);
    btn.add_css_class("flat");
    btn.set_valign(gtk4::Align::Center);
    if let Some(tip) = tooltip {
        btn.set_tooltip_text(Some(tip));
    }
    btn
}

/// Standard 42 px sheet top bar: dim uppercase title + `Close Esc`.
pub fn sheet_bar(title: &str, on_close: impl Fn() + 'static) -> gtk4::Box {
    let bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    bar.add_css_class("sharpr-sheet-bar");
    let heading = look::mode_word(&title.to_uppercase());
    heading.set_xalign(0.0);
    heading.set_hexpand(true);
    bar.append(&heading);
    let close = look::key_button("Close", &keys::cap("Escape"));
    close.set_valign(gtk4::Align::Center);
    close.set_tooltip_text(Some("Close (Esc)"));
    close.connect_clicked(move |_| on_close());
    bar.append(&close);
    bar
}

/// Builds a card `(root, body)` with the unified top bar and 14 px body padding.
pub fn card(window: &SharprWindow, title: &str, width: i32) -> (gtk4::Box, gtk4::Box) {
    let root = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    root.set_width_request(width);
    let weak = window.downgrade();
    root.append(&sheet_bar(title, move || {
        if let Some(w) = weak.upgrade() {
            w.close_sheet();
        }
    }));
    let body = gtk4::Box::new(gtk4::Orientation::Vertical, 10);
    pad(&body, 14);
    root.append(&body);
    (root, body)
}

/// Full-width hairline footer with right-aligned `Cancel` (auto-wired to close)
/// and an optional primary action button.
pub fn footer(
    window: &SharprWindow,
    cancel_label: &str,
    primary: Option<(&str, Tone)>,
) -> (gtk4::Box, gtk4::Button, Option<gtk4::Button>) {
    let bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    bar.add_css_class("sharpr-sheet-footer");
    let spacer = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    spacer.set_hexpand(true);
    bar.append(&spacer);
    let cancel = gtk4::Button::with_label(cancel_label);
    let weak = window.downgrade();
    cancel.connect_clicked(move |_| {
        if let Some(w) = weak.upgrade() {
            w.close_sheet();
        }
    });
    bar.append(&cancel);
    let primary_btn = primary.map(|(label, tone)| {
        let btn = gtk4::Button::with_label(label);
        btn.add_css_class(match tone {
            Tone::Suggested => "suggested-action",
            Tone::Destructive => "destructive-action",
        });
        bar.append(&btn);
        btn
    });
    (bar, cancel, primary_btn)
}

/// Builds a scrollable sheet `(root, body, scroll)` capped cleanly for 1024×600.
pub fn scrollable_sheet(
    window: &SharprWindow,
    title: &str,
    width: i32,
    max_height: i32,
) -> (gtk4::Box, gtk4::Box, gtk4::ScrolledWindow) {
    let root = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    root.set_width_request(width);
    let weak = window.downgrade();
    root.append(&sheet_bar(title, move || {
        if let Some(w) = weak.upgrade() {
            w.close_sheet();
        }
    }));
    let body = gtk4::Box::new(gtk4::Orientation::Vertical, 14);
    pad(&body, 14);
    let scroll = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vscrollbar_policy(gtk4::PolicyType::Automatic)
        .propagate_natural_height(true)
        .max_content_height(max_height)
        .vexpand(true)
        .child(&body)
        .build();
    root.append(&scroll);
    (root, body, scroll)
}

pub struct Section {
    pub root: gtk4::Box,
    pub list: gtk4::Box,
    desc: RefCell<Option<gtk4::Label>>,
}

impl Section {
    pub fn new(
        title: Option<&str>,
        description: Option<&str>,
        suffix: Option<&impl IsA<gtk4::Widget>>,
    ) -> Self {
        let root = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
        if title.is_some() || suffix.is_some() {
            let head = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
            if let Some(title) = title {
                let lbl = gtk4::Label::new(Some(&title.to_uppercase()));
                lbl.add_css_class("sharpr-group-heading");
                lbl.set_xalign(0.0);
                lbl.set_hexpand(true);
                lbl.set_valign(gtk4::Align::Center);
                head.append(&lbl);
            } else {
                let spacer = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
                spacer.set_hexpand(true);
                head.append(&spacer);
            }
            if let Some(suffix) = suffix {
                head.append(suffix);
            }
            root.append(&head);
        }
        let desc_label = description.map(|text| {
            let lbl = wrap_label(Some(text), Some("sharpr-group-desc"));
            root.append(&lbl);
            lbl
        });
        let list = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        list.add_css_class("sharpr-group-box");
        root.append(&list);
        Self {
            root,
            list,
            desc: RefCell::new(desc_label),
        }
    }

    pub fn add(&self, child: &impl IsA<gtk4::Widget>) {
        self.list.append(child);
    }

    pub fn set_description(&self, text: &str) {
        if let Some(lbl) = self.desc.borrow().as_ref() {
            lbl.set_text(text);
            return;
        }
        let lbl = wrap_label(Some(text), Some("sharpr-group-desc"));
        self.root
            .insert_child_after(&lbl, self.root.first_child().as_ref());
        *self.desc.borrow_mut() = Some(lbl);
    }
}

pub struct Row {
    pub root: gtk4::Box,
    pub subtitle: gtk4::Label,
    suffixes: gtk4::Box,
}

impl Row {
    pub fn new(title_text: &str, subtitle_text: Option<&str>) -> Self {
        let root = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
        root.add_css_class("sharpr-row");
        let text_col = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
        text_col.set_hexpand(true);
        text_col.set_valign(gtk4::Align::Center);
        let title = gtk4::Label::new(Some(title_text));
        title.add_css_class("sharpr-row-title");
        title.set_xalign(0.0);
        title.set_ellipsize(pango::EllipsizeMode::End);
        text_col.append(&title);
        let subtitle = wrap_label(subtitle_text, Some("sharpr-row-subtitle"));
        subtitle.set_visible(subtitle_text.is_some_and(|s| !s.is_empty()));
        text_col.append(&subtitle);
        let suffixes = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        suffixes.set_valign(gtk4::Align::Center);
        root.append(&text_col);
        root.append(&suffixes);
        Self {
            root,
            subtitle,
            suffixes,
        }
    }

    pub fn add_prefix(&self, widget: &impl IsA<gtk4::Widget>) {
        self.root.prepend(widget);
    }

    pub fn add_suffix(&self, widget: &impl IsA<gtk4::Widget>) {
        self.suffixes.append(widget);
    }
}

pub fn switch_row(title: &str, subtitle: Option<&str>, active: bool) -> (gtk4::Box, gtk4::Switch) {
    let row = Row::new(title, subtitle);
    let switch = gtk4::Switch::new();
    switch.set_active(active);
    switch.set_valign(gtk4::Align::Center);
    switch.update_property(&[gtk4::accessible::Property::Label(title)]);
    row.add_suffix(&switch);
    (row.root, switch)
}

pub fn property_row(
    title: &str,
    suffix: Option<&impl IsA<gtk4::Widget>>,
) -> (gtk4::Box, gtk4::Label) {
    let row = Row::new(title, Some("…"));
    if let Some(col) = row.root.first_child().and_downcast::<gtk4::Box>() {
        if let Some(key) = col.first_child() {
            key.remove_css_class("sharpr-row-title");
            key.add_css_class("sharpr-prop-label");
        }
    }
    row.subtitle.remove_css_class("sharpr-row-subtitle");
    row.subtitle.add_css_class("sharpr-prop-value");
    row.subtitle.set_selectable(true);
    if let Some(suffix) = suffix {
        row.add_suffix(suffix);
    }
    (row.root, row.subtitle)
}

pub fn status_panel(
    title: &str,
    description: Option<&str>,
    extra: Option<&impl IsA<gtk4::Widget>>,
) -> (gtk4::Box, gtk4::Label, gtk4::Label) {
    let box_ = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    box_.add_css_class("sharpr-empty-state");
    box_.set_halign(gtk4::Align::Center);
    box_.set_valign(gtk4::Align::Center);
    box_.set_hexpand(true);
    box_.set_vexpand(true);
    pad(&box_, 24);
    let title_lbl = wrap_label(Some(title), Some("sharpr-empty-title"));
    title_lbl.add_css_class("heading");
    title_lbl.set_xalign(0.5);
    title_lbl.set_justify(gtk4::Justification::Center);
    title_lbl.set_max_width_chars(48);
    box_.append(&title_lbl);
    let desc_lbl = wrap_label(description, Some("sharpr-empty-detail"));
    desc_lbl.set_xalign(0.5);
    desc_lbl.set_justify(gtk4::Justification::Center);
    desc_lbl.set_max_width_chars(56);
    desc_lbl.set_visible(description.is_some());
    box_.append(&desc_lbl);
    if let Some(extra) = extra {
        extra.set_halign(gtk4::Align::Center);
        box_.append(extra);
    }
    (box_, title_lbl, desc_lbl)
}

pub fn push_confirm(
    window: &SharprWindow,
    name: &'static str,
    title: &str,
    body: &str,
    cancel_label: &str,
    confirm_label: Option<(&str, Tone)>,
    on_confirm: impl FnOnce() + 'static,
) {
    let (root, content) = card(window, title, 440);
    if !body.is_empty() {
        let lbl = wrap_label(Some(body), None);
        lbl.set_max_width_chars(56);
        let body_scroll = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .vscrollbar_policy(gtk4::PolicyType::Automatic)
            .propagate_natural_height(true)
            .max_content_height(260)
            .child(&lbl)
            .build();
        content.append(&body_scroll);
    }
    let (foot, cancel, confirm) = footer(window, cancel_label, confirm_label);
    root.append(&foot);
    let mut initial_focus: gtk4::Widget = cancel.upcast();
    if let Some(btn) = confirm {
        let callback = Rc::new(RefCell::new(Some(on_confirm)));
        let weak = window.downgrade();
        btn.connect_clicked(move |_| {
            if let Some(w) = weak.upgrade() {
                w.close_sheet();
            }
            if let Some(cb) = callback.borrow_mut().take() {
                cb();
            }
        });
        if confirm_label.is_some_and(|(_, tone)| tone != Tone::Destructive) {
            initial_focus = btn.upcast();
        }
    }
    let mut sheet = Sheet::new(name, title, &root);
    sheet.initial_focus = Some(initial_focus);
    window.push_sheet(sheet);
}
