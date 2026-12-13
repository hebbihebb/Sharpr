//! Pure-GTK4 collapsible side-panel split container (D46).
//!
//! Uncollapsed and shown: `sidebar` sits beside `content` with a 1 px hairline.
//! Collapsed and shown: `sidebar` overlays `content` above a dim scrim that
//! dismisses on click or Escape.

use std::cell::{Cell, RefCell};

use gtk4::glib::{self, Properties};
use gtk4::prelude::*;
use gtk4::subclass::prelude::*;

mod imp {
    use super::*;

    #[derive(Properties)]
    #[properties(wrapper_type = super::SplitView)]
    pub struct SplitView {
        pub sidebar: RefCell<Option<gtk4::Widget>>,
        pub content: RefCell<Option<gtk4::Widget>>,
        pub scrim: gtk4::Box,
        #[property(get, set = Self::set_collapsed_prop, default = false)]
        pub collapsed: Cell<bool>,
        #[property(name = "show-sidebar", get, set = Self::set_show_sidebar_prop, default = true)]
        pub show_sidebar: Cell<bool>,
        pub min_sidebar_width: Cell<f64>,
        pub max_sidebar_width: Cell<f64>,
        /// Width at or below which the split automatically collapses. 0 disables.
        pub collapse_threshold: Cell<i32>,
        /// Last width-threshold state applied, so explicit mode collapses at
        /// the same width are never overridden during relayout.
        pub last_threshold: Cell<Option<bool>>,
        pub threshold_queued: Cell<bool>,
    }

    impl Default for SplitView {
        fn default() -> Self {
            let scrim = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
            scrim.add_css_class("sharpr-split-scrim");
            scrim.set_child_visible(false);
            Self {
                sidebar: RefCell::new(None),
                content: RefCell::new(None),
                scrim,
                collapsed: Cell::new(false),
                show_sidebar: Cell::new(true),
                min_sidebar_width: Cell::new(180.0),
                max_sidebar_width: Cell::new(280.0),
                collapse_threshold: Cell::new(0),
                last_threshold: Cell::new(None),
                threshold_queued: Cell::new(false),
            }
        }
    }

    impl SplitView {
        fn set_collapsed_prop(&self, value: bool) {
            if self.collapsed.replace(value) != value {
                self.sync_overlay();
                self.obj().queue_resize();
            }
        }

        fn set_show_sidebar_prop(&self, value: bool) {
            if self.show_sidebar.replace(value) != value {
                self.sync_overlay();
                self.obj().queue_resize();
            }
        }

        pub(super) fn sync_overlay(&self) {
            let overlay = self.collapsed.get() && self.show_sidebar.get();
            self.scrim.set_child_visible(overlay);
            if let Some(sidebar) = self.sidebar.borrow().as_ref() {
                sidebar.set_child_visible(self.show_sidebar.get());
                if overlay {
                    sidebar.add_css_class("sharpr-split-overlay");
                } else {
                    sidebar.remove_css_class("sharpr-split-overlay");
                }
            }
        }

        fn width_bounds(&self) -> (i32, i32) {
            let lo = self.min_sidebar_width.get().round() as i32;
            let hi = self.max_sidebar_width.get().round().max(lo as f64) as i32;
            (lo, hi)
        }

        fn sidebar_width(&self, total_width: i32) -> i32 {
            let (lo, hi) = self.width_bounds();
            let min = self
                .sidebar
                .borrow()
                .as_ref()
                .map(|w| w.measure(gtk4::Orientation::Horizontal, -1).0)
                .unwrap_or(0);
            ((total_width as f64 * 0.25).round() as i32)
                .clamp(lo, hi)
                .max(min)
                .min(total_width.max(0))
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for SplitView {
        const NAME: &'static str = "SharprSplitView";
        type Type = super::SplitView;
        type ParentType = gtk4::Widget;
    }

    #[glib::derived_properties]
    impl ObjectImpl for SplitView {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            self.scrim.set_parent(&*obj);
            let click = gtk4::GestureClick::new();
            let weak = obj.downgrade();
            click.connect_pressed(move |g, _, _, _| {
                if let Some(split) = weak.upgrade() {
                    if split.is_collapsed() && split.shows_sidebar() {
                        g.set_state(gtk4::EventSequenceState::Claimed);
                        split.set_show_sidebar(false);
                    }
                }
            });
            self.scrim.add_controller(click);

            let keys = gtk4::EventControllerKey::new();
            let weak = obj.downgrade();
            keys.connect_key_pressed(move |_, key, _, _| {
                if key == gtk4::gdk::Key::Escape {
                    if let Some(split) = weak.upgrade() {
                        if split.is_collapsed() && split.shows_sidebar() {
                            split.set_show_sidebar(false);
                            return glib::Propagation::Stop;
                        }
                    }
                }
                glib::Propagation::Proceed
            });
            obj.add_controller(keys);
        }

        fn dispose(&self) {
            if let Some(w) = self.sidebar.take() {
                w.unparent();
            }
            if let Some(w) = self.content.take() {
                w.unparent();
            }
            self.scrim.unparent();
        }
    }

    impl WidgetImpl for SplitView {
        fn request_mode(&self) -> gtk4::SizeRequestMode {
            gtk4::SizeRequestMode::ConstantSize
        }

        fn measure(&self, orientation: gtk4::Orientation, for_size: i32) -> (i32, i32, i32, i32) {
            let measure_child = |slot: &RefCell<Option<gtk4::Widget>>| {
                slot.borrow()
                    .as_ref()
                    .filter(|w| w.is_visible())
                    .map(|w| {
                        let (min, nat, _, _) = w.measure(orientation, for_size);
                        (min, nat)
                    })
                    .unwrap_or((0, 0))
            };
            let (c_min, c_nat) = measure_child(&self.content);
            let (s_min, s_nat) = measure_child(&self.sidebar);
            if orientation == gtk4::Orientation::Horizontal {
                let min = c_min.max(0);
                let extra = if !self.collapsed.get() && self.show_sidebar.get() {
                    let (lo, hi) = self.width_bounds();
                    s_nat.clamp(lo, hi)
                } else {
                    0
                };
                (min, (c_nat + extra).max(min), -1, -1)
            } else {
                let show = self.show_sidebar.get();
                let min = c_min.max(if show { s_min } else { 0 });
                let nat = c_nat.max(if show { s_nat } else { 0 }).max(min);
                (min, nat, -1, -1)
            }
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            let threshold = self.collapse_threshold.get();
            if threshold > 0 && width > 0 {
                let want = width <= threshold;
                if self.last_threshold.get() != Some(want) {
                    self.last_threshold.set(Some(want));
                    if self.collapsed.get() != want && !self.threshold_queued.replace(true) {
                        let weak = self.obj().downgrade();
                        glib::idle_add_local_once(move || {
                            let Some(split) = weak.upgrade() else { return };
                            split.imp().threshold_queued.set(false);
                            let Some(want) = split.imp().last_threshold.get() else {
                                return;
                            };
                            split.set_collapsed(want);
                            if !want && !split.is_collapsed() {
                                split.set_show_sidebar(true);
                            }
                        });
                    }
                }
            }

            let collapsed = self.collapsed.get();
            let show = self.show_sidebar.get();
            let overlay = collapsed && show;
            let sw = if show { self.sidebar_width(width) } else { 0 };
            if self.scrim.is_child_visible() != overlay {
                self.scrim.set_child_visible(overlay);
            }
            if let Some(sidebar) = self.sidebar.borrow().as_ref() {
                if sidebar.is_child_visible() != show {
                    sidebar.set_child_visible(show);
                }
            }
            if let Some(content) = self.content.borrow().as_ref().filter(|w| w.is_visible()) {
                if !collapsed && show {
                    let tf = gtk4::gsk::Transform::new()
                        .translate(&gtk4::graphene::Point::new(sw as f32, 0.0));
                    content.allocate((width - sw).max(0), height, baseline, Some(tf));
                } else {
                    content.allocate(width, height, baseline, None);
                }
            }
            if overlay {
                self.scrim.allocate(width, height, baseline, None);
            }
            if show {
                if let Some(sidebar) = self.sidebar.borrow().as_ref().filter(|w| w.is_visible()) {
                    sidebar.allocate(sw, height, baseline, None);
                }
            }
        }
    }
}

glib::wrapper! {
    pub struct SplitView(ObjectSubclass<imp::SplitView>)
        @extends gtk4::Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget;
}

impl Default for SplitView {
    fn default() -> Self {
        Self::new()
    }
}

impl SplitView {
    pub fn new() -> Self {
        glib::Object::new()
    }

    pub fn set_sidebar(&self, widget: Option<&impl IsA<gtk4::Widget>>) {
        let imp = self.imp();
        if let Some(old) = imp.sidebar.take() {
            old.remove_css_class("sharpr-split-sidebar");
            old.remove_css_class("sharpr-split-overlay");
            old.unparent();
        }
        if let Some(widget) = widget {
            let w = widget.as_ref().clone();
            w.add_css_class("sharpr-split-sidebar");
            w.insert_after(self, Some(&imp.scrim));
            *imp.sidebar.borrow_mut() = Some(w);
        }
        imp.sync_overlay();
        self.queue_resize();
    }

    pub fn set_content(&self, widget: Option<&impl IsA<gtk4::Widget>>) {
        let imp = self.imp();
        if let Some(old) = imp.content.take() {
            old.unparent();
        }
        if let Some(widget) = widget {
            let w = widget.as_ref().clone();
            w.insert_before(self, Some(&imp.scrim));
            *imp.content.borrow_mut() = Some(w);
        }
        self.queue_resize();
    }

    pub fn set_collapse_threshold(&self, px: i32) {
        self.imp().collapse_threshold.set(px.max(0));
        self.imp().last_threshold.set(None);
        self.queue_resize();
    }

    pub fn is_collapsed(&self) -> bool {
        self.imp().collapsed.get()
    }

    pub fn shows_sidebar(&self) -> bool {
        self.imp().show_sidebar.get()
    }

    pub fn min_sidebar_width(&self) -> f64 {
        self.imp().min_sidebar_width.get()
    }

    pub fn set_min_sidebar_width(&self, px: f64) {
        let clamped = px.max(0.0);
        if (self.imp().min_sidebar_width.get() - clamped).abs() > f64::EPSILON {
            self.imp().min_sidebar_width.set(clamped);
            self.queue_resize();
        }
    }

    pub fn max_sidebar_width(&self) -> f64 {
        self.imp().max_sidebar_width.get()
    }

    pub fn set_max_sidebar_width(&self, px: f64) {
        let clamped = px.max(0.0);
        if (self.imp().max_sidebar_width.get() - clamped).abs() > f64::EPSILON {
            self.imp().max_sidebar_width.set(clamped);
            self.queue_resize();
        }
    }
}
