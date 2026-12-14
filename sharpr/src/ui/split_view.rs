//! Pure-GTK4 collapsible and optionally drag-resizable side-panel split container (D46).
//!
//! Uncollapsed and shown: `sidebar` sits beside `content` with a 1 px hairline
//! (and an invisible 6 px resize handle when `resizable` is enabled).
//! Collapsed and shown: `sidebar` overlays `content` above a dim scrim that
//! dismisses on click or Escape. The focus moves into the sidebar, stays out
//! of the covered content, and returns to where it was on dismissal.
//!
//! Whether the user wants the sidebar (`docked_shown`) is kept apart from
//! whether it fits: narrowing the window collapses it, and widening it again
//! brings back only a sidebar the user had not hidden.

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

/// Extra width a collapsed sidebar waits for before it docks again, so a
/// window dragged along the boundary does not flicker between the two.
const DOCK_HYSTERESIS_PX: i32 = 24;
/// Keyboard resize steps on the focused handle: plain, and with Shift.
const KEY_STEP_PX: i32 = 10;
const KEY_STEP_LARGE_PX: i32 = 50;

type WidthCallback = Box<dyn Fn(i32)>;
/// The least width the content needs, given the width it would get.
type ContentNeed = Box<dyn Fn(i32) -> i32>;

mod handle_imp {
    use super::*;

    /// A plain box passes the focus on to its children; the resize handle
    /// has none and takes it itself.
    #[derive(Default)]
    pub struct SplitHandle;

    #[glib::object_subclass]
    impl ObjectSubclass for SplitHandle {
        const NAME: &'static str = "SharprSplitHandle";
        type Type = super::SplitHandle;
        type ParentType = gtk4::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_accessible_role(gtk4::AccessibleRole::Separator);
        }
    }

    impl ObjectImpl for SplitHandle {}
    impl WidgetImpl for SplitHandle {}
}

glib::wrapper! {
    pub struct SplitHandle(ObjectSubclass<handle_imp::SplitHandle>)
        @extends gtk4::Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget;
}

mod imp {
    use super::*;

    #[derive(Properties)]
    #[properties(wrapper_type = super::SplitView)]
    pub struct SplitView {
        pub sidebar: RefCell<Option<gtk4::Widget>>,
        pub content: RefCell<Option<gtk4::Widget>>,
        pub scrim: gtk4::Box,
        pub handle: super::SplitHandle,
        #[property(get, set = Self::set_collapsed_prop, default = false)]
        pub collapsed: Cell<bool>,
        #[property(name = "show-sidebar", get, set = Self::set_show_sidebar_prop, default = true)]
        pub show_sidebar: Cell<bool>,
        /// The user's choice for the uncollapsed layout; collapsing for lack
        /// of room or for a mode leaves it alone.
        pub docked_shown: Cell<bool>,
        pub min_sidebar_width: Cell<f64>,
        pub max_sidebar_width: Cell<f64>,
        /// User-selected sidebar width in logical pixels (0 = automatic 25%).
        pub user_width: Cell<i32>,
        /// What a reset returns `user_width` to (0 = automatic).
        pub default_width: Cell<i32>,
        pub resizable: Cell<bool>,
        pub drag_start_width: Cell<i32>,
        pub drag_start_pointer_x: Cell<f32>,
        pub on_width_changed: RefCell<Option<WidthCallback>>,
        /// Width at or below which the split automatically collapses. 0 disables.
        pub collapse_threshold: Cell<i32>,
        /// Replaces the threshold: the sidebar docks where its own width and
        /// this much content fit.
        pub content_need: RefCell<Option<ContentNeed>>,
        /// Last automatic state applied, so explicit mode collapses at
        /// the same width are never overridden during relayout.
        pub last_fit: Cell<Option<bool>>,
        /// The width `last_fit` was decided at. Resizing the sidebar itself
        /// never docks or collapses it under the pointer.
        pub fit_width: Cell<i32>,
        pub fit_queued: Cell<bool>,
        pub overlaid: Cell<bool>,
        /// Focuses the sidebar when it opens as an overlay.
        pub focus_sidebar: RefCell<Option<Box<dyn Fn() -> bool>>>,
        /// Takes the focus when the widget that had it is gone.
        pub focus_content: RefCell<Option<Box<dyn Fn()>>>,
        pub opener: glib::WeakRef<gtk4::Widget>,
        pub reclaim_queued: Cell<bool>,
        pub root_focus: RefCell<Option<(gtk4::Root, glib::SignalHandlerId)>>,
    }

    impl Default for SplitView {
        fn default() -> Self {
            let scrim = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
            scrim.add_css_class("sharpr-split-scrim");
            scrim.set_child_visible(false);
            let handle: super::SplitHandle = glib::Object::new();
            handle.set_focusable(true);
            handle.set_tooltip_text(Some(
                "Drag or use the arrow keys to resize; double-click or Enter to reset",
            ));
            handle.update_property(&[gtk4::accessible::Property::Label("Sidebar width")]);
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
                docked_shown: Cell::new(true),
                min_sidebar_width: Cell::new(180.0),
                max_sidebar_width: Cell::new(280.0),
                user_width: Cell::new(0),
                default_width: Cell::new(0),
                resizable: Cell::new(false),
                drag_start_width: Cell::new(0),
                drag_start_pointer_x: Cell::new(0.0),
                on_width_changed: RefCell::new(None),
                collapse_threshold: Cell::new(0),
                content_need: RefCell::new(None),
                last_fit: Cell::new(None),
                fit_width: Cell::new(0),
                fit_queued: Cell::new(false),
                overlaid: Cell::new(false),
                focus_sidebar: RefCell::new(None),
                focus_content: RefCell::new(None),
                opener: glib::WeakRef::new(),
                reclaim_queued: Cell::new(false),
                root_focus: RefCell::new(None),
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
            if !self.collapsed.get() {
                self.docked_shown.set(value);
            }
            if self.show_sidebar.replace(value) != value {
                self.sync_overlay();
                self.obj().queue_resize();
            }
        }

        /// Changes both states at once, leaving the user's choice alone, so
        /// no overlay opens for a moment between them.
        pub(super) fn set_layout(&self, collapsed: bool, show: bool) {
            let was_collapsed = self.collapsed.replace(collapsed);
            let was_shown = self.show_sidebar.replace(show);
            if (was_collapsed, was_shown) == (collapsed, show) {
                return;
            }
            self.sync_overlay();
            let obj = self.obj();
            obj.queue_resize();
            let _notify = obj.freeze_notify();
            if was_shown != show {
                obj.notify_show_sidebar();
            }
            if was_collapsed != collapsed {
                obj.notify_collapsed();
            }
        }

        pub(super) fn sync_overlay(&self) {
            let show = self.show_sidebar.get();
            let overlay = self.collapsed.get() && show;
            let was_overlaid = self.overlaid.replace(overlay);
            if overlay && !was_overlaid {
                self.opener.set(self.focus().as_ref());
            }
            if overlay != was_overlaid {
                if let Some(content) = self.content.borrow().as_ref() {
                    content.set_can_focus(!overlay);
                }
            }
            // Hiding the focused widget makes GTK move the focus on as Tab
            // does, which can open another folder; move it first.
            if !show && (self.focus_is_in(&self.sidebar) || self.handle.is_focus()) {
                self.return_focus();
            }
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
            if overlay && !was_overlaid {
                self.enter_sidebar();
            }
        }

        fn focus(&self) -> Option<gtk4::Widget> {
            self.obj().root().and_then(|root| root.focus())
        }

        fn focus_is_in(&self, slot: &RefCell<Option<gtk4::Widget>>) -> bool {
            let focus = self.focus();
            let slot = slot.borrow();
            match (focus, slot.as_ref()) {
                (Some(focus), Some(widget)) => focus == *widget || focus.is_ancestor(widget),
                _ => false,
            }
        }

        fn enter_sidebar(&self) {
            if !self.obj().is_mapped() {
                return;
            }
            let entered = self
                .focus_sidebar
                .borrow()
                .as_ref()
                .is_some_and(|focus| focus());
            if !entered {
                if let Some(sidebar) = self.sidebar.borrow().as_ref() {
                    sidebar.child_focus(gtk4::DirectionType::TabForward);
                }
            }
        }

        fn return_focus(&self) {
            let returned = self
                .opener
                .upgrade()
                .filter(|widget| widget.is_mapped() && widget.is_sensitive())
                .is_some_and(|widget| widget.grab_focus());
            self.opener.set(None);
            if returned {
                return;
            }
            if let Some(focus) = self.focus_content.borrow().as_ref() {
                focus();
            }
            if self.focus_is_in(&self.sidebar) || self.handle.is_focus() {
                if let Some(root) = self.obj().root() {
                    root.set_focus(None::<&gtk4::Widget>);
                }
            }
        }

        /// GTK lets code focus a widget under the overlay. It becomes the
        /// place to return to, and the sidebar takes the focus back.
        fn keep_focus_off_content(&self) {
            if !self.overlaid.get() || !self.focus_is_in(&self.content) {
                return;
            }
            self.opener.set(self.focus().as_ref());
            if self.reclaim_queued.replace(true) {
                return;
            }
            let weak = self.obj().downgrade();
            glib::idle_add_local_once(move || {
                let Some(split) = weak.upgrade() else { return };
                let imp = split.imp();
                imp.reclaim_queued.set(false);
                if imp.overlaid.get() && imp.focus_is_in(&imp.content) {
                    imp.enter_sidebar();
                }
            });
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
            if self.collapsed.get() {
                return (lo, hi.min(total_width - MIN_OVERLAY_GAP_PX).max(lo));
            }
            if self.content_need.borrow().is_none() {
                return (lo, hi.min(total_width - MIN_CONTENT_PX).max(lo));
            }
            // The widest sidebar that leaves the content its room.
            let (mut fits, mut over) = (lo, hi + 1);
            while over - fits > 1 {
                let middle = fits + (over - fits) / 2;
                if self.room_needed(total_width, middle) <= total_width {
                    fits = middle;
                } else {
                    over = middle;
                }
            }
            (lo, fits)
        }

        fn desired_width(&self, total_width: i32) -> i32 {
            match self.user_width.get() {
                user if user > 0 => user,
                _ => (total_width as f64 * 0.25).round() as i32,
            }
        }

        /// The total width that fits a `sidebar` this wide beside the content.
        fn room_needed(&self, total_width: i32, sidebar: i32) -> i32 {
            let content = self
                .content_need
                .borrow()
                .as_ref()
                .map_or(0, |need| need(total_width - sidebar));
            sidebar + content
        }

        /// Whether the sidebar has to collapse at `total_width`; `None` when
        /// nothing collapses it automatically.
        pub(super) fn wants_collapse(&self, total_width: i32) -> Option<bool> {
            if self.content_need.borrow().is_some() {
                let (lo, hi) = self.width_bounds();
                let sidebar = self.desired_width(total_width).clamp(lo, hi);
                let slack = if self.last_fit.get() == Some(true) {
                    DOCK_HYSTERESIS_PX
                } else {
                    0
                };
                let width = total_width - slack;
                return Some(width < self.room_needed(width, sidebar));
            }
            let threshold = self.collapse_threshold.get();
            (threshold > 0).then_some(total_width <= threshold)
        }

        /// Docks or collapses for lack of room, keeping the user's choice.
        pub(super) fn apply_fit(&self, collapse: bool) {
            if self.collapsed.get() == collapse {
                return;
            }
            let show = if !collapse {
                self.docked_shown.get()
            } else {
                // A sidebar with a fit rule has a toggle to open it again.
                self.content_need.borrow().is_none() && self.show_sidebar.get()
            };
            self.set_layout(collapse, show);
        }

        pub(super) fn resolved_sidebar_width(&self, total_width: i32) -> i32 {
            let (lo, hi) = self.effective_bounds(total_width);
            let min = self
                .sidebar
                .borrow()
                .as_ref()
                .map(|w| w.measure(gtk4::Orientation::Horizontal, -1).0)
                .unwrap_or(0);
            self.desired_width(total_width)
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
            let reset = gtk4::GestureClick::new();
            let weak = obj.downgrade();
            reset.connect_pressed(move |_, presses, _, _| {
                if let Some(split) = weak.upgrade().filter(|_| presses == 2) {
                    split.reset_sidebar_width();
                }
            });
            self.handle.add_controller(drag.clone());
            self.handle.add_controller(reset.clone());
            // Grouped, so the drag claiming the press leaves the click alive.
            reset.group_with(&drag);

            let keys = gtk4::EventControllerKey::new();
            let weak = obj.downgrade();
            keys.connect_key_pressed(move |_, key, _, modifiers| {
                weak.upgrade().map_or(glib::Propagation::Proceed, |split| {
                    split.handle_resize_key(key, modifiers)
                })
            });
            self.handle.add_controller(keys);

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
        fn root(&self) {
            self.parent_root();
            let Some(root) = self.obj().root() else {
                return;
            };
            let weak = self.obj().downgrade();
            let handler = root.connect_notify_local(Some("focus-widget"), move |_, _| {
                if let Some(split) = weak.upgrade() {
                    split.imp().keep_focus_off_content();
                }
            });
            self.root_focus.replace(Some((root, handler)));
        }

        fn unroot(&self) {
            if let Some((root, handler)) = self.root_focus.take() {
                root.disconnect(handler);
            }
            self.parent_unroot();
        }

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
            if width > 0 && self.fit_width.replace(width) != width {
                let want = self.wants_collapse(width);
                if want.is_some()
                    && self.last_fit.replace(want) != want
                    && !self.fit_queued.replace(true)
                {
                    let weak = self.obj().downgrade();
                    glib::idle_add_local_once(move || {
                        let Some(split) = weak.upgrade() else { return };
                        let imp = split.imp();
                        imp.fit_queued.set(false);
                        if let Some(collapse) = imp.last_fit.get() {
                            imp.apply_fit(collapse);
                        }
                    });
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
        self.forget_fit();
    }

    /// Docks the sidebar only where it and `need` fit; see `ContentNeed`.
    pub fn set_content_need(&self, need: impl Fn(i32) -> i32 + 'static) {
        self.imp().content_need.replace(Some(Box::new(need)));
        self.forget_fit();
    }

    fn forget_fit(&self) {
        self.imp().last_fit.set(None);
        self.imp().fit_width.set(0);
        self.queue_resize();
    }

    /// Collapses and hides the sidebar for a mode or for lack of room,
    /// without counting it as the user's choice.
    pub fn suspend(&self) {
        self.imp().set_layout(true, false);
    }

    /// Lays the sidebar out for the present width after a mode, whatever was
    /// decided before it.
    pub fn refit(&self) {
        let imp = self.imp();
        if let Some(collapse) = imp.wants_collapse(self.width()) {
            imp.last_fit.set(Some(collapse));
            imp.apply_fit(collapse);
        }
    }

    /// How wide the sidebar is in a split `total` pixels wide.
    pub fn sidebar_width_in(&self, total: i32) -> i32 {
        self.imp().resolved_sidebar_width(total)
    }

    /// `focus` gives the focus to the sidebar's present item when it opens
    /// as an overlay, and returns whether there was one.
    pub fn set_focus_sidebar(&self, focus: impl Fn() -> bool + 'static) {
        self.imp().focus_sidebar.replace(Some(Box::new(focus)));
    }

    /// Where the focus goes when a hidden sidebar had it and the widget that
    /// had it before is gone.
    pub fn set_focus_content(&self, focus: impl Fn() + 'static) {
        self.imp().focus_content.replace(Some(Box::new(focus)));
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

    pub fn set_default_sidebar_width(&self, px: i32) {
        self.imp().default_width.set(px);
    }

    pub fn reset_sidebar_width(&self) {
        let imp = self.imp();
        imp.user_width.set(imp.default_width.get());
        // A double-click is also the start of a drag, which measures from here.
        imp.drag_start_width
            .set(imp.resolved_sidebar_width(self.width()));
        self.queue_resize();
        self.commit_drag();
    }

    /// Resizes from the focused handle.
    pub(crate) fn handle_resize_key(
        &self,
        key: gtk4::gdk::Key,
        modifiers: gtk4::gdk::ModifierType,
    ) -> glib::Propagation {
        use gtk4::gdk::{Key, ModifierType};
        let other = ModifierType::CONTROL_MASK | ModifierType::ALT_MASK | ModifierType::SUPER_MASK;
        if modifiers.intersects(other) {
            return glib::Propagation::Proceed;
        }
        let step = if modifiers.contains(ModifierType::SHIFT_MASK) {
            KEY_STEP_LARGE_PX
        } else {
            KEY_STEP_PX
        };
        let imp = self.imp();
        let now = imp.resolved_sidebar_width(self.width());
        let (lo, hi) = imp.effective_bounds(self.width());
        let delta = match key {
            Key::Left | Key::KP_Left => -step,
            Key::Right | Key::KP_Right => step,
            Key::Home | Key::KP_Home => lo - now,
            Key::End | Key::KP_End => hi - now,
            Key::Return | Key::KP_Enter => {
                self.reset_sidebar_width();
                return glib::Propagation::Stop;
            }
            _ => return glib::Propagation::Proceed,
        };
        self.apply_drag_delta(now, delta);
        self.commit_drag();
        glib::Propagation::Stop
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
