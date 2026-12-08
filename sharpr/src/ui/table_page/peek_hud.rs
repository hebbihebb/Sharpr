use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gtk4::glib;
use gtk4::prelude::*;

use crate::ui::look::key_button;
use crate::ui::table::canvas::{PeekHudState, TableCanvas};

const ZOOM_LEVELS: [(f64, &str, &str); 4] = [
    (0.0, "Fit", "Fit image to view (0)"),
    (1.0, "100%", "Show one image pixel per screen pixel (1)"),
    (2.0, "200%", "Zoom to 200% (2)"),
    (4.0, "400%", "Zoom to 400% (4)"),
];
const IDLE: Duration = Duration::from_secs(2);

pub(super) struct PeekHud {
    root: gtk4::Box,
    caption: gtk4::Label,
    zoom: [gtk4::Button; 4],
    step: [gtk4::Button; 2],
    activity: Cell<Instant>,
    ticking: Cell<bool>,
}

impl PeekHud {
    pub(super) fn new(overlay: &gtk4::Overlay, canvas: &TableCanvas) -> Rc<Self> {
        let root = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
        root.add_css_class("sharpr-peek-hud");
        root.set_halign(gtk4::Align::Start);
        root.set_valign(gtk4::Align::End);
        root.set_margin_start(12);
        root.set_margin_end(12);
        root.set_margin_bottom(12);
        root.set_visible(false);
        let settings = root.settings();
        if settings.is_gtk_enable_animations() {
            root.add_css_class("animated");
        }
        let weak_root = root.downgrade();
        settings.connect_gtk_enable_animations_notify(move |settings| {
            if let Some(root) = weak_root.upgrade() {
                if settings.is_gtk_enable_animations() {
                    root.add_css_class("animated");
                } else {
                    root.remove_css_class("animated");
                    root.remove_css_class("idle");
                }
            }
        });

        let caption = gtk4::Label::new(None);
        caption.add_css_class("sharpr-peek-caption");
        caption.set_can_target(false);
        caption.set_ellipsize(gtk4::pango::EllipsizeMode::Middle);
        caption.set_max_width_chars(52);
        caption.set_xalign(0.0);
        root.append(&caption);
        let zoom = ZOOM_LEVELS.map(|(zoom, label, tooltip)| {
            let button = gtk4::Button::with_label(label);
            button.add_css_class("flat");
            button.set_tooltip_text(Some(tooltip));
            let canvas = canvas.downgrade();
            button.connect_clicked(move |_| {
                if let Some(canvas) = canvas.upgrade() {
                    canvas.set_peek_zoom(zoom);
                }
            });
            root.append(&button);
            button
        });
        let step = [
            (false, "‹", "Previous image (Left)"),
            (true, "›", "Next image (Right)"),
        ]
        .map(|(forward, glyph, name)| {
            let button = gtk4::Button::with_label(glyph);
            button.add_css_class("flat");
            button.set_tooltip_text(Some(name));
            button.update_property(&[gtk4::accessible::Property::Label(name)]);
            let canvas = canvas.downgrade();
            button.connect_clicked(move |_| {
                if let Some(canvas) = canvas.upgrade() {
                    canvas.step_peek(forward);
                }
            });
            root.append(&button);
            button
        });
        let close = key_button("Close", "Esc");
        close.set_tooltip_text(Some("Close Peek (Esc)"));
        let canvas = canvas.downgrade();
        close.connect_clicked(move |_| {
            if let Some(canvas) = canvas.upgrade() {
                canvas.close_peek();
            }
        });
        root.append(&close);
        overlay.add_overlay(&root);

        let hud = Rc::new(Self {
            root,
            caption,
            zoom,
            step,
            activity: Cell::new(Instant::now()),
            ticking: Cell::new(false),
        });
        let motion = gtk4::EventControllerMotion::new();
        motion.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let weak = Rc::downgrade(&hud);
        motion.connect_motion(move |_, _, _| {
            if let Some(hud) = weak.upgrade() {
                if hud.root.is_visible() {
                    hud.wake();
                }
            }
        });
        overlay.add_controller(motion);
        hud
    }

    pub(super) fn update(self: &Rc<Self>, state: Option<PeekHudState>) {
        self.root.set_visible(state.is_some());
        let Some(state) = state else { return };
        self.caption.set_text(&state.caption);
        for (button, (zoom, _, _)) in self.zoom.iter().zip(ZOOM_LEVELS) {
            let active = state.zoom == zoom;
            if active {
                button.add_css_class("active-zoom");
            } else {
                button.remove_css_class("active-zoom");
            }
            button.update_state(&[gtk4::accessible::State::Pressed(if active {
                gtk4::AccessibleTristate::True
            } else {
                gtk4::AccessibleTristate::False
            })]);
        }
        for (button, sensitive) in self.step.iter().zip(state.can_step) {
            button.set_sensitive(sensitive);
        }
        self.wake();
    }

    fn wake(self: &Rc<Self>) {
        self.activity.set(Instant::now());
        self.root.remove_css_class("idle");
        if !self.root.settings().is_gtk_enable_animations() || self.ticking.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::timeout_add_local(Duration::from_millis(300), move || {
            let Some(hud) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let fade = hud.root.is_visible() && hud.root.settings().is_gtk_enable_animations();
            if fade && hud.activity.get().elapsed() < IDLE {
                return glib::ControlFlow::Continue;
            }
            if fade {
                hud.root.add_css_class("idle");
            }
            hud.ticking.set(false);
            glib::ControlFlow::Break
        });
    }
}
