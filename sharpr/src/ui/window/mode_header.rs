//! Compare and crop use the viewer's existing header. Browsing's search
//! widgets stay alive, with their text, chips and scope left intact (D28).
use super::*;

/// The native HeaderBar owns the positioning of these three groups.
#[derive(Clone)]
pub(crate) struct ModeControls {
    pub start: gtk4::Box,
    pub center: gtk4::Box,
    pub end: gtk4::Box,
}

impl ModeControls {
    pub fn new() -> Self {
        Self {
            start: gtk4::Box::new(gtk4::Orientation::Horizontal, 8),
            center: gtk4::Box::new(gtk4::Orientation::Horizontal, 8),
            end: gtk4::Box::new(gtk4::Orientation::Horizontal, 8),
        }
    }
}

pub(super) struct ModeHeader {
    header: gtk4::HeaderBar,
    start: gtk4::Box,
    end: gtk4::Box,
    browse: gtk4::Widget,
    search_button: gtk4::Button,
    search_overlay: gtk4::Box,
    overlay_was_open: Cell<bool>,
    chips: gtk4::Revealer,
    outside_bar: gtk4::Revealer,
}

impl ModeHeader {
    pub fn new(
        header: &gtk4::HeaderBar,
        search_button: &gtk4::Button,
        search_overlay: &gtk4::Box,
        chips: &gtk4::Revealer,
        outside_bar: &gtk4::Revealer,
    ) -> Self {
        let browse = header.title_widget().expect("browse header content");
        let start = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        let end = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        start.set_visible(false);
        end.set_visible(false);
        header.pack_start(&start);
        header.pack_end(&end);
        Self {
            header: header.clone(),
            start,
            end,
            browse,
            search_button: search_button.clone(),
            search_overlay: search_overlay.clone(),
            overlay_was_open: Cell::new(false),
            chips: chips.clone(),
            outside_bar: outside_bar.clone(),
        }
    }

    fn set(&self, content: Option<&ModeControls>) {
        let was_active = self.active();
        for slot in [&self.start, &self.end] {
            if let Some(old) = slot.first_child() {
                slot.remove(&old);
            }
        }
        if let Some(content) = content {
            if !was_active {
                self.overlay_was_open.set(self.search_overlay.is_visible());
            }
            self.start.append(&content.start);
            self.end.append(&content.end);
            self.header.set_title_widget(Some(&content.center));
            self.search_overlay.set_visible(false);
        } else {
            self.header.set_title_widget(Some(&self.browse));
            if was_active && self.overlay_was_open.take() {
                self.search_overlay.set_visible(true);
            }
        }
        self.start.set_visible(content.is_some());
        self.end.set_visible(content.is_some());
        self.search_button.set_visible(content.is_none());
        self.chips.set_visible(content.is_none());
        self.outside_bar.set_visible(content.is_none());
        // A mode owns the bar: its hairline turns to the accent (D58).
        if content.is_some() {
            self.header.add_css_class("sharpr-mode-active");
        } else {
            self.header.remove_css_class("sharpr-mode-active");
        }
    }

    pub fn active(&self) -> bool {
        self.start.is_visible()
    }

    /// Whether `widget` is one of the bar's own controls (or inside one).
    fn contains(&self, widget: &gtk4::Widget) -> bool {
        widget.is_ancestor(&self.header) || widget == self.header.upcast_ref::<gtk4::Widget>()
    }
}

impl SharprWindow {
    pub(super) fn setup_mode_panel_guards(
        &self,
        outer: &crate::ui::split_view::SplitView,
        inner: &crate::ui::split_view::SplitView,
    ) {
        for (split, is_strip) in [(outer, false), (inner, true)] {
            let window = self.downgrade();
            split.connect_collapsed_notify(move |split| {
                // Edit keeps the filmstrip.
                if is_strip && window.upgrade().is_some_and(|w| w.edit_session().is_some()) {
                    return;
                }
                let active = window.upgrade().is_some_and(|w| {
                    w.imp().presentation_mode.get()
                        || w.imp()
                            .mode_header
                            .borrow()
                            .as_ref()
                            .is_some_and(ModeHeader::active)
                });
                if active && !split.is_collapsed() {
                    split.suspend();
                }
            });
        }
    }

    pub(crate) fn set_mode_header(&self, content: Option<&ModeControls>) {
        if content.is_some() {
            // Retire in-flight browse results, including ones that could
            // otherwise arrive after returning and clear the survivors.
            let generation = self.imp().inline_search_generation.get().wrapping_add(1);
            self.imp().inline_search_generation.set(generation);
            self.imp()
                .browse_generation
                .store(generation, std::sync::atomic::Ordering::Relaxed);
        }
        if let Some(mode_header) = self.imp().mode_header.borrow().as_ref() {
            mode_header.set(content);
        }
        if let Some(header) = self.imp().presentation_header.borrow().as_ref() {
            header.set_visible(content.is_some() || !self.imp().presentation_mode.get());
        }
        self.sync_active_search_pill();
        self.queue_browse_entries();
    }

    /// Whether the keyboard focus is on a control in the window's top bar.
    pub(crate) fn mode_bar_has_focus(&self) -> bool {
        let Some(focus) = gtk4::prelude::GtkWindowExt::focus(self) else {
            return false;
        };
        self.imp()
            .mode_header
            .borrow()
            .as_ref()
            .is_some_and(|header| header.contains(&focus))
    }

    /// Window-level capture also reaches controls moved outside the canvas.
    /// Entries, picker popups and modal sheets retain their own keys.
    pub(super) fn handle_mode_key(
        &self,
        key: gdk4::Key,
        modifiers: gdk4::ModifierType,
    ) -> glib::Propagation {
        if self.has_modal_sheet() || text_input_has_focus(self.upcast_ref()) {
            return glib::Propagation::Proceed;
        }
        let mut focus = gtk4::prelude::GtkWindowExt::focus(self);
        while let Some(widget) = focus {
            if widget.is::<gtk4::Popover>() {
                return glib::Propagation::Proceed;
            }
            focus = widget.parent();
        }
        // A focused bar control keeps the keys that activate or move between
        // controls: Enter on Cancel cancels, Space presses the button.
        let on_bar = self.mode_bar_has_focus();
        if on_bar
            && matches!(
                key,
                gdk4::Key::Return | gdk4::Key::KP_Enter | gdk4::Key::space | gdk4::Key::KP_Space
            )
        {
            return glib::Propagation::Proceed;
        }
        if let Some(edit) = self.edit_session() {
            return if edit.key(key, modifiers) {
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            };
        }
        if let Some(mask) = self.mask_session() {
            let ctrl = modifiers.contains(gdk4::ModifierType::CONTROL_MASK);
            let alt = modifiers.contains(gdk4::ModifierType::ALT_MASK);
            match key {
                gdk4::Key::Escape if !alt && !ctrl => mask.close(),
                gdk4::Key::Return | gdk4::Key::KP_Enter if !alt && !ctrl => mask.run(),
                gdk4::Key::z | gdk4::Key::Z if ctrl => mask.undo(),
                gdk4::Key::r | gdk4::Key::R if !ctrl && !alt => {
                    mask.set_tool(crate::ui::mask_mode::MaskTool::Box);
                }
                gdk4::Key::b | gdk4::Key::B if !ctrl && !alt => {
                    mask.set_tool(crate::ui::mask_mode::MaskTool::Brush);
                }
                gdk4::Key::bracketleft if !ctrl && !alt => mask.adjust_radius(-8.0),
                gdk4::Key::bracketright if !ctrl && !alt => mask.adjust_radius(8.0),
                _ => return glib::Propagation::Proceed,
            }
            return glib::Propagation::Stop;
        }
        if let Some(crop) = self.crop_session() {
            if modifiers
                .intersects(gdk4::ModifierType::CONTROL_MASK | gdk4::ModifierType::SUPER_MASK)
            {
                return glib::Propagation::Proceed;
            }
            let alt = modifiers.contains(gdk4::ModifierType::ALT_MASK);
            let shift = modifiers.contains(gdk4::ModifierType::SHIFT_MASK);
            let step = match key {
                gdk4::Key::Left | gdk4::Key::KP_Left => Some((-1, 0)),
                gdk4::Key::Right | gdk4::Key::KP_Right => Some((1, 0)),
                gdk4::Key::Up | gdk4::Key::KP_Up => Some((0, -1)),
                gdk4::Key::Down | gdk4::Key::KP_Down => Some((0, 1)),
                _ => None,
            };
            match key {
                gdk4::Key::Escape if !alt => crop.close(),
                gdk4::Key::Return | gdk4::Key::KP_Enter if !alt => crop.save(),
                gdk4::Key::d | gdk4::Key::D if !alt && !shift => {
                    crop.select_preset(crate::ui::crop_mode::CropPreset::Wide);
                }
                gdk4::Key::p | gdk4::Key::P if !alt && !shift => {
                    crop.select_preset(crate::ui::crop_mode::CropPreset::Phone);
                }
                gdk4::Key::f | gdk4::Key::F if !alt && !shift => {
                    crop.select_preset(crate::ui::crop_mode::CropPreset::Free);
                }
                gdk4::Key::x | gdk4::Key::X if !alt && !shift => crop.turn(),
                gdk4::Key::c | gdk4::Key::C if !alt && !shift && !on_bar => crop.center(),
                // Arrows move the selection, Shift+arrows resize it, Alt
                // takes ten steps; on a bar control they move the focus.
                _ if step.is_some() && !on_bar => {
                    let (dx, dy) = step.unwrap_or_default();
                    crop.nudge(dx, dy, shift, alt);
                }
                _ => return glib::Propagation::Proceed,
            }
            return glib::Propagation::Stop;
        } else if self.table_active() {
            return self.handle_table_key(key, modifiers);
        } else if is_comparing(self.upcast_ref()) {
            if let Some(page) = self.imp().compare_page.borrow().as_ref() {
                return page.handle_key(key, modifiers);
            }
        }
        glib::Propagation::Proceed
    }
}
