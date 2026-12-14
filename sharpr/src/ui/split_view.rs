//! Pure-GTK4 collapsible and optionally drag-resizable side-panel split container (D46).
//!
//! Uncollapsed and shown: `sidebar` sits beside `content` with a 1 px hairline
//! (and an invisible 6 px resize handle when `resizable` is enabled).
//! Collapsed and shown: `sidebar` overlays `content` above a dim scrim that
//! dismisses on click or Escape.

use std::cell::{Cell, RefCell};

use gtk4::glib::{self, Properties};
use gtk4::prelude::*;
use gtk4::subclass::prelude::*;

/// Width of the invisible pointer hit target straddling the sidebar hairline.
const HANDLE_HIT_PX: i32 = 6;
/// Minimum content width kept beside an uncollapsed resizable sidebar.
const MIN_CONTENT_PX: i32 = 420;
/// Minimum margin left visible beside a collapsed overlay sidebar.
const MIN_OVERLAY_GAP_PX: i32 = 48;

type WidthCallback = Box<dyn Fn(i32)>;

mod imp {
    use super::*;

    #[derive(Properties)]
    #[properties(wrapper_type = super::SplitView)]
    pub struct SplitView {
        pub sidebar: RefCell<Option<gtk4::Widget>>,
        pub content: RefCell<Option<gtk4::Widget>>,
        pub scrim: gtk4::Box,
        pub handle: gtk4::Box,
        #[property(get, set = Self::set_collapsed_prop, default = false)]
        pub collapsed: Cell<bool>,
        #[property(name = "show-sidebar", get, set = Self::set_show_sidebar_prop, default = true)]
        pub show_sidebar: Cell<bool>,
        pub min_sidebar_width: Cell<f64>,
        pub max_sidebar_width: Cell<f64>,
        /// User-selected sidebar width in logical pixels (0 = automatic 25%).
        pub user_width: Cell<i32>,
        pub resizable: Cell<bool>,
        pub drag_start_width: Cell<i32>,
        pub drag_start_pointer_x: Cell<f32>,
        pub on_width_changed: RefCell<Option<WidthCallback>>,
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
            let handle = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
            handle.add_css_class("sharpr-split-handle");
            handle.set_cursor_from_name(Some("col-resize"));
            handle.set_child_visible(false);
            Self {
                sidebar: RefCell::new(None),
                content: RefCell::new(None),
                scrim,
                handle,
                collapsed: Cell::new(false),
                show_sidebar: Cell::new(true),
                min_sidebar_width: Cell::new(180.0),
                max_sidebar_width: Cell::new(280.0),
                user_width: Cell::new(0),
                resizable: Cell::new(false),
                drag_start_width: Cell::new(0),
                drag_start_pointer_x: Cell::new(0.0),
                on_width_changed: RefCell::new(None),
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
            let show = self.show_sidebar.get();
            let overlay = self.collapsed.get() && show;
            self.scrim.set_child_visible(overlay);
            self.handle.set_child_visible(self.resizable.get() && show);
            if let Some(sidebar) = self.sidebar.borrow().as_ref() {
                sidebar.set_child_visible(show);
                if overlay {
                    sidebar.add_css_class("sharpr-split-overlay");
                } else {
                    sidebar.remove_css_class("sharpr-split-overlay");
                }
            }
        }

        pub(super) fn width_bounds(&self) -> (i32, i32) {
            let lo = self.min_sidebar_width.get().round() as i32;
            let hi = self.max_sidebar_width.get().round().max(lo as f64) as i32;
            (lo, hi)
        }

        pub(super) fn effective_bounds(&self, total_width: i32) -> (i32, i32) {
            let (lo, hi) = self.width_bounds();
            if total_width <= 0 {
                return (lo, hi);
            }
            let cap = if self.collapsed.get() {
                (total_width - MIN_OVERLAY_GAP_PX).max(lo)
            } else {
                (total_width - MIN_CONTENT_PX).max(lo)
            };
            (lo, hi.min(cap).max(lo))
        }

        pub(super) fn resolved_sidebar_width(&self, total_width: i32) -> i32 {
            let (lo, hi) = self.effective_bounds(total_width);
            let min = self
                .sidebar
                .borrow()
                .as_ref()
                .map(|w| w.measure(gtk4::Orientation::Horizontal, -1).0)
                .unwrap_or(0);
            let user = self.user_width.get();
            let desired = if user > 0 {
                user
            } else {
                (total_width as f64 * 0.25).round() as i32
            };
            desired
                .clamp(lo, hi)
                .max(min.min(hi))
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
            self.handle.set_parent(&*obj);

            // Dragging the hairline handle resizes the sidebar smoothly.
            // Translate pointer positions into SplitView's stationary space so
            // shifting the handle itself never causes coordinate feedback jitter.
            let drag = gtk4::GestureDrag::new();
            let weak = obj.downgrade();
            drag.connect_drag_begin(move |gesture, start_x, start_y| {
                let Some(split) = weak.upgrade() else { return };
                let imp = split.imp();
                if !imp.resizable.get() || !split.shows_sidebar() {
                    gesture.set_state(gtk4::EventSequenceState::Denied);
                    return;
                }
                gesture.set_state(gtk4::EventSequenceState::Claimed);
                let current = imp.resolved_sidebar_width(split.width());
                imp.drag_start_width.set(current);
                let px = imp
                    .handle
                    .compute_point(
                        &split,
                        &gtk4::graphene::Point::new(start_x as f32, start_y as f32),
                    )
                    .map(|p| p.x())
                    .unwrap_or(current as f32);
                imp.drag_start_pointer_x.set(px);
                imp.handle.add_css_class("dragging");
            });
            let weak = obj.downgrade();
            drag.connect_drag_update(move |gesture, offset_x, offset_y| {
                let Some(split) = weak.upgrade() else { return };
                let imp = split.imp();
                let (sx, sy) = gesture.start_point().unwrap_or((0.0, 0.0));
                let Some(pt) = imp.handle.compute_point(
                    &split,
                    &gtk4::graphene::Point::new((sx + offset_x) as f32, (sy + offset_y) as f32),
                ) else {
                    return;
                };
                let delta = (pt.x() - imp.drag_start_pointer_x.get()).round() as i32;
                split.apply_drag_delta(imp.drag_start_width.get(), delta);
            });
            let weak = obj.downgrade();
            drag.connect_drag_end(move |_, _, _| {
                if let Some(split) = weak.upgrade() {
                    split.commit_drag();
                }
            });
            let weak = obj.downgrade();
            drag.connect_cancel(move |_, _| {
                if let Some(split) = weak.upgrade() {
                    split.imp().handle.remove_css_class("dragging");
                }
            });
            self.handle.add_controller(drag);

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
            self.handle.unparent();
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
                    let user = self.user_width.get();
                    if user > 0 {
                        user.clamp(lo, hi)
                    } else {
                        s_nat.clamp(lo, hi)
                    }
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
            let show_handle = self.resizable.get() && show;
            let sw = if show {
                self.resolved_sidebar_width(width)
            } else {
                0
            };
            if self.scrim.is_child_visible() != overlay {
                self.scrim.set_child_visible(overlay);
            }
            if self.handle.is_child_visible() != show_handle {
                self.handle.set_child_visible(show_handle);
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
            if show_handle && sw > 0 {
                let hx = (sw - HANDLE_HIT_PX / 2).clamp(0, (width - HANDLE_HIT_PX).max(0));
                let tf = gtk4::gsk::Transform::new()
                    .translate(&gtk4::graphene::Point::new(hx as f32, 0.0));
                self.handle
                    .allocate(HANDLE_HIT_PX, height, baseline, Some(tf));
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
            // Keep paint/hit order: content -> scrim -> sidebar -> handle (top).
            w.insert_after(self, Some(&imp.scrim));
            imp.handle.insert_after(self, Some(&w));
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

    pub fn set_resizable(&self, resizable: bool) {
        if self.imp().resizable.replace(resizable) != resizable {
            self.imp().sync_overlay();
            self.queue_resize();
        }
    }

    /// Returns the user-preferred sidebar width (or resolved automatic width
    /// when no user width has been chosen), never overwritten by temporary
    /// narrow-window clamping.
    pub fn sidebar_width(&self) -> i32 {
        let imp = self.imp();
        let (lo, hi) = imp.width_bounds();
        let user = imp.user_width.get();
        if user > 0 {
            user.clamp(lo, hi)
        } else {
            let w = self.width();
            if w > 0 {
                imp.resolved_sidebar_width(w).clamp(lo, hi)
            } else {
                lo
            }
        }
    }

    pub fn set_sidebar_width(&self, px: i32) {
        let imp = self.imp();
        let (lo, hi) = imp.width_bounds();
        let clamped = px.clamp(lo, hi);
        if imp.user_width.replace(clamped) != clamped {
            self.queue_resize();
        }
    }

    pub(crate) fn apply_drag_delta(&self, start_width: i32, delta_x: i32) {
        let imp = self.imp();
        let (lo, hi) = imp.effective_bounds(self.width());
        let next = (start_width + delta_x).clamp(lo, hi);
        if imp.user_width.replace(next) != next {
            self.queue_resize();
        }
    }

    pub(crate) fn commit_drag(&self) {
        let imp = self.imp();
        imp.handle.remove_css_class("dragging");
        let (lo, hi) = imp.width_bounds();
        let current = imp.user_width.get();
        let width = if current > 0 {
            current.clamp(lo, hi)
        } else {
            imp.resolved_sidebar_width(self.width()).clamp(lo, hi)
        };
        imp.user_width.set(width);
        if let Some(cb) = imp.on_width_changed.borrow().as_ref() {
            cb(width);
        };
    }

    pub fn connect_width_changed(&self, f: impl Fn(i32) + 'static) {
        *self.imp().on_width_changed.borrow_mut() = Some(Box::new(f));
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
