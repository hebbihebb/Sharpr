//! The in-window modal sheet host (D46, D58): a dim backdrop over the whole
//! window and one centred `.sharpr-sheet` card (with stacking for confirmation
//! prompts over an open sheet such as Find Copies or Library Overview).
//!
//! While any sheet is open the window's content takes no pointer or focus,
//! Tab stays inside the top card, keys meant for the window behind stop at
//! the card, Escape closes the top sheet, and closing restores focus to the
//! control that opened it (or a fallback).
use gtk4::{gdk, glib, prelude::*};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

type KeyHandler = Rc<dyn Fn(gdk::Key, gdk::ModifierType) -> glib::Propagation>;

/// What to show, and how it behaves.
pub struct Sheet {
    /// A short name, for `SheetHost::name` and tests.
    pub name: &'static str,
    /// Read by screen readers as the dialog's name.
    pub title: String,
    pub child: gtk4::Widget,
    /// Takes the focus when the sheet opens; otherwise the first focusable
    /// widget in the card does.
    pub initial_focus: Option<gtk4::Widget>,
    /// Sees every key the card's widgets left alone, before the host's own
    /// handling (Escape closes).
    pub on_key: Option<KeyHandler>,
    /// Runs once the sheet has closed and the focus is back.
    pub on_closed: Option<Box<dyn FnOnce()>>,
    /// Activated by plain Enter and registered as the window default widget.
    pub default_button: Option<gtk4::Button>,
    /// A click on the backdrop closes the sheet.
    pub close_on_backdrop: bool,
}

impl Sheet {
    pub fn new(name: &'static str, title: &str, child: &impl IsA<gtk4::Widget>) -> Self {
        Self {
            name,
            title: title.to_string(),
            child: child.clone().upcast(),
            initial_focus: None,
            on_key: None,
            on_closed: None,
            default_button: None,
            close_on_backdrop: false,
        }
    }
}

struct Open {
    name: &'static str,
    card: gtk4::Box,
    restore: Option<glib::WeakRef<gtk4::Widget>>,
    initial: Option<glib::WeakRef<gtk4::Widget>>,
    default_button: Option<glib::WeakRef<gtk4::Button>>,
    on_key: Option<KeyHandler>,
    on_closed: Option<Box<dyn FnOnce()>>,
    close_on_backdrop: bool,
}

pub struct SheetHost {
    me: std::rc::Weak<SheetHost>,
    backdrop: gtk4::Box,
    content: gtk4::Widget,
    window: glib::WeakRef<gtk4::Window>,
    stack: RefCell<Vec<Open>>,
    /// Pulls a stray focus back into the top card on idle, once.
    reclaim_queued: Cell<bool>,
    fallback_focus: RefCell<Option<Box<dyn Fn()>>>,
}

impl SheetHost {
    /// A host for `window` that fences off `content` (the window's main
    /// content) while any sheet is open. Add `widget()` as an overlay above
    /// `content`.
    pub fn new(window: &impl IsA<gtk4::Window>, content: &impl IsA<gtk4::Widget>) -> Rc<Self> {
        let backdrop = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        backdrop.add_css_class("sharpr-sheet-backdrop");
        backdrop.set_hexpand(true);
        backdrop.set_vexpand(true);
        backdrop.set_visible(false);
        let host = Rc::new_cyclic(|me| Self {
            me: me.clone(),
            backdrop,
            content: content.clone().upcast(),
            window: window.upcast_ref::<gtk4::Window>().downgrade(),
            stack: RefCell::new(Vec::new()),
            reclaim_queued: Cell::new(false),
            fallback_focus: RefCell::new(None),
        });
        {
            let keys = gtk4::EventControllerKey::new();
            let weak = Rc::downgrade(&host);
            keys.connect_key_pressed(move |_, key, _, modifiers| {
                weak.upgrade().map_or(glib::Propagation::Proceed, |host| {
                    host.handle_key(key, modifiers)
                })
            });
            host.backdrop.add_controller(keys);
        }
        {
            let click = gtk4::GestureClick::new();
            let weak = Rc::downgrade(&host);
            click.connect_pressed(move |gesture, _, x, y| {
                let Some(host) = weak.upgrade() else { return };
                let on_backdrop = host
                    .backdrop
                    .pick(x, y, gtk4::PickFlags::DEFAULT)
                    .is_some_and(|picked| picked == *host.backdrop.upcast_ref::<gtk4::Widget>());
                if on_backdrop {
                    gesture.set_state(gtk4::EventSequenceState::Claimed);
                    let close = host
                        .stack
                        .borrow()
                        .last()
                        .is_some_and(|open| open.close_on_backdrop);
                    if close {
                        host.close();
                    }
                }
            });
            host.backdrop.add_controller(click);
        }
        {
            let weak = Rc::downgrade(&host);
            window.connect_notify_local(Some("focus-widget"), move |_, _| {
                if let Some(host) = weak.upgrade() {
                    host.keep_focus_inside();
                }
            });
        }
        host
    }

    /// The overlay layer to put over the content.
    pub fn widget(&self) -> &gtk4::Box {
        &self.backdrop
    }

    /// Where the focus goes when the widget that had it before the sheet
    /// is gone.
    pub fn set_fallback_focus(&self, focus: impl Fn() + 'static) {
        *self.fallback_focus.borrow_mut() = Some(Box::new(focus));
    }

    pub fn is_open(&self) -> bool {
        !self.stack.borrow().is_empty()
    }

    /// The top open sheet's name.
    pub fn name(&self) -> Option<&'static str> {
        self.stack.borrow().last().map(|open| open.name)
    }

    /// The top open sheet's card.
    pub fn card(&self) -> Option<gtk4::Box> {
        self.stack.borrow().last().map(|open| open.card.clone())
    }

    fn build_card(&self, sheet: &Sheet) -> gtk4::Box {
        let card: gtk4::Box = glib::Object::builder()
            .property("orientation", gtk4::Orientation::Vertical)
            .property("accessible-role", gtk4::AccessibleRole::Dialog)
            .build();
        card.add_css_class("sharpr-sheet");
        card.add_css_class("sharpr-sheet-card");
        card.set_halign(gtk4::Align::Center);
        card.set_valign(gtk4::Align::Center);
        card.set_vexpand(true);
        card.set_margin_top(20);
        card.set_margin_bottom(20);
        card.set_margin_start(20);
        card.set_margin_end(20);
        card.update_property(&[
            gtk4::accessible::Property::Label(&sheet.title),
            gtk4::accessible::Property::Modal(true),
        ]);
        card.append(&sheet.child);
        let weak = self.me.clone();
        card.connect_map(move |card| {
            let Some(host) = weak.upgrade() else { return };
            let Some(window) = host.window.upgrade() else {
                return;
            };
            let inside = gtk4::prelude::GtkWindowExt::focus(&window).is_some_and(|focus| {
                focus == *card.upcast_ref::<gtk4::Widget>() || focus.is_ancestor(card)
            });
            if !inside && host.card().is_some_and(|open| open == *card) {
                host.focus_card();
            }
        });
        card
    }

    fn attach_sheet(&self, sheet: Sheet, restore: Option<glib::WeakRef<gtk4::Widget>>) {
        let card = self.build_card(&sheet);
        self.backdrop.append(&card);
        let default_button = sheet.default_button.as_ref().map(|b| b.downgrade());
        self.stack.borrow_mut().push(Open {
            name: sheet.name,
            card,
            restore,
            initial: sheet.initial_focus.as_ref().map(|w| w.downgrade()),
            default_button,
            on_key: sheet.on_key,
            on_closed: sheet.on_closed,
            close_on_backdrop: sheet.close_on_backdrop,
        });
        if let (Some(window), Some(btn)) = (self.window.upgrade(), sheet.default_button) {
            window.set_default_widget(Some(&btn));
        }
        self.backdrop.set_visible(true);
        self.focus_card();
    }

    /// Shows `sheet`, replacing any open sheets (preserving the original
    /// opener focus target so closing returns where the user started).
    pub fn present(&self, sheet: Sheet) {
        let window = self.window.upgrade();
        let mut restore = window
            .as_ref()
            .and_then(gtk4::prelude::GtkWindowExt::focus)
            .filter(|focus| !focus.is_ancestor(&self.backdrop))
            .map(|focus| focus.downgrade());
        let replaced: Vec<Open> = self.stack.borrow_mut().drain(..).collect();
        if let Some(window) = window.as_ref() {
            window.set_default_widget(None::<&gtk4::Widget>);
        }
        for previous in replaced {
            self.backdrop.remove(&previous.card);
            restore = restore.or(previous.restore);
            if let Some(closed) = previous.on_closed {
                closed();
            }
        }
        self.attach_sheet(sheet, restore);
        self.content.set_can_target(false);
        self.content.set_can_focus(false);
    }

    /// Pushes `sheet` above any currently open sheet (for confirmation alerts
    /// over Find Copies or Library Overview). Closing returns to the previous
    /// sheet with its focus restored.
    pub fn push(&self, sheet: Sheet) {
        if !self.is_open() {
            self.present(sheet);
            return;
        }
        let window = self.window.upgrade();
        let restore = window
            .as_ref()
            .and_then(gtk4::prelude::GtkWindowExt::focus)
            .map(|focus| focus.downgrade());
        if let Some(window) = window.as_ref() {
            window.set_default_widget(None::<&gtk4::Widget>);
        }
        if let Some(prev) = self.stack.borrow().last() {
            prev.card.set_visible(false);
        }
        self.attach_sheet(sheet, restore);
    }

    /// Closes the top sheet and restores focus to the previous sheet or opener.
    pub fn close(&self) {
        let Some(open) = self.stack.borrow_mut().pop() else {
            return;
        };
        if let Some(window) = self.window.upgrade() {
            window.set_default_widget(None::<&gtk4::Widget>);
        }
        self.backdrop.remove(&open.card);
        if let Some(prev) = self.stack.borrow().last() {
            prev.card.set_visible(true);
            if let (Some(window), Some(btn)) = (
                self.window.upgrade(),
                prev.default_button.as_ref().and_then(|w| w.upgrade()),
            ) {
                window.set_default_widget(Some(&btn));
            }
            let restored = open
                .restore
                .and_then(|weak| weak.upgrade())
                .filter(|widget| {
                    widget.is_mapped() && widget.is_sensitive() && widget.is_ancestor(&prev.card)
                })
                .is_some_and(|widget| widget.grab_focus());
            if !restored {
                self.focus_card();
            }
        } else {
            self.backdrop.set_visible(false);
            self.content.set_can_target(true);
            self.content.set_can_focus(true);
            let restored = open
                .restore
                .and_then(|weak| weak.upgrade())
                .filter(|widget| widget.is_mapped() && widget.is_sensitive())
                .is_some_and(|widget| widget.grab_focus());
            if !restored {
                if let Some(fallback) = self.fallback_focus.borrow().as_ref() {
                    fallback();
                }
            }
        }
        if let Some(closed) = open.on_closed {
            closed();
        }
    }

    /// Closes the top sheet only when its name matches `name`.
    pub fn close_named(&self, name: &str) {
        if self.name() == Some(name) {
            self.close();
        }
    }

    /// Closes every stacked sheet and restores focus to the original opener.
    pub fn close_all(&self) {
        while self.is_open() {
            self.close();
        }
    }

    /// The card's key handling: the top sheet's own handler first, then Escape
    /// closes. Keys that move the focus go on to the window; every other key
    /// stops here so the window's shortcuts never act behind the sheet.
    pub fn handle_key(&self, key: gdk::Key, modifiers: gdk::ModifierType) -> glib::Propagation {
        let Some((on_key, default_button)) = self
            .stack
            .borrow()
            .last()
            .map(|open| (open.on_key.clone(), open.default_button.clone()))
        else {
            return glib::Propagation::Proceed;
        };
        if let Some(on_key) = on_key {
            if on_key(key, modifiers) == glib::Propagation::Stop {
                return glib::Propagation::Stop;
            }
        }
        let plain = !modifiers.intersects(
            gdk::ModifierType::CONTROL_MASK
                | gdk::ModifierType::ALT_MASK
                | gdk::ModifierType::SHIFT_MASK,
        );
        let focused_in_card = || {
            let card = self.card()?;
            let window = self.window.upgrade()?;
            gtk4::prelude::GtkWindowExt::focus(&window)
                .filter(|f| *f != *card.upcast_ref::<gtk4::Widget>() && f.is_ancestor(&card))
        };
        if plain && matches!(key, gdk::Key::space | gdk::Key::KP_Space) {
            if let Some(focus) = focused_in_card() {
                if focus.activate() {
                    return glib::Propagation::Stop;
                }
            }
            return glib::Propagation::Stop;
        }
        if plain
            && matches!(
                key,
                gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::ISO_Enter
            )
        {
            if let Some(focus) = focused_in_card() {
                let is_text_input = focus.is::<gtk4::Text>()
                    || focus.is::<gtk4::Editable>()
                    || focus.is::<gtk4::TextView>();
                if !is_text_input && focus.activate() {
                    return glib::Propagation::Stop;
                }
            }
            if let Some(btn) = default_button.and_then(|w| w.upgrade()) {
                if btn.is_sensitive() {
                    btn.emit_clicked();
                }
                return glib::Propagation::Stop;
            }
        }
        match key {
            gdk::Key::Escape => {
                self.close();
                glib::Propagation::Stop
            }
            gdk::Key::Tab | gdk::Key::ISO_Left_Tab | gdk::Key::KP_Tab
                if !modifiers
                    .intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK) =>
            {
                let dir = if key == gdk::Key::ISO_Left_Tab
                    || modifiers.contains(gdk::ModifierType::SHIFT_MASK)
                {
                    gtk4::DirectionType::TabBackward
                } else {
                    gtk4::DirectionType::TabForward
                };
                if let Some(card) = self.card() {
                    if !card.child_focus(dir) {
                        if let Some(window) = self.window.upgrade() {
                            gtk4::prelude::GtkWindowExt::set_focus(&window, None::<&gtk4::Widget>);
                        }
                        if !card.child_focus(dir) {
                            self.focus_card();
                        }
                    }
                }
                glib::Propagation::Stop
            }
            gdk::Key::Left
            | gdk::Key::Right
            | gdk::Key::Up
            | gdk::Key::Down
            | gdk::Key::KP_Left
            | gdk::Key::KP_Right
            | gdk::Key::KP_Up
            | gdk::Key::KP_Down
                if !modifiers
                    .intersects(gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK) =>
            {
                glib::Propagation::Proceed
            }
            _ => glib::Propagation::Stop,
        }
    }

    fn focus_is_inside_card(&self) -> bool {
        let (Some(card), Some(window)) = (self.card(), self.window.upgrade()) else {
            return false;
        };
        gtk4::prelude::GtkWindowExt::focus(&window)
            .is_some_and(|f| f == *card.upcast_ref::<gtk4::Widget>() || f.is_ancestor(&card))
    }

    fn focus_card(&self) {
        let Some((card, initial)) = self
            .stack
            .borrow()
            .last()
            .map(|open| (open.card.clone(), open.initial.clone()))
        else {
            return;
        };
        let initial = initial.and_then(|weak| weak.upgrade());
        let focused = initial.is_some_and(|widget| widget.grab_focus())
            || card.child_focus(gtk4::DirectionType::TabForward);
        if !focused {
            card.set_focusable(true);
            card.grab_focus();
        }
    }

    /// Focus moved outside the top card (a pane refocusing itself on idle,
    /// or Tab reaching the end of the window): bring it back.
    fn keep_focus_inside(&self) {
        if !self.is_open() || self.focus_is_inside_card() || self.reclaim_queued.replace(true) {
            return;
        }
        let weak = self.me.clone();
        glib::idle_add_local_once(move || {
            let Some(host) = weak.upgrade() else { return };
            host.reclaim_queued.set(false);
            if host.is_open() && !host.focus_is_inside_card() {
                host.focus_card();
            }
        });
    }
}
