//! The window's columns: when the sidebar docks, where the focus may go, and
//! the window's own buttons.
use super::bucket_tree::window_with_one_picture;
use super::*;
use crate::config::settings::{SIDEBAR_WIDTH_DEFAULT, SIDEBAR_WIDTH_MAX, SIDEBAR_WIDTH_MIN};
use crate::ui::split_view::SplitView;

fn splits(window: &SharprWindow) -> (SplitView, SplitView) {
    let imp = window.imp();
    let outer = imp.presentation_outer_split.borrow().clone().unwrap();
    let inner = imp.presentation_inner_split.borrow().clone().unwrap();
    (outer, inner)
}

fn resize(window: &SharprWindow, width: i32) {
    window.set_default_size(width, 700);
    pump_until(|| window.width() == width);
    settle(200);
}

fn toggle_sidebar(window: &SharprWindow) {
    gio::prelude::ActionGroupExt::activate_action(window, "toggle-sidebar", None);
    settle(150);
}

fn captures() -> PathBuf {
    let folder = PathBuf::from(std::env::var("SHARPR_GTK_FIXTURE").unwrap()).join("captures");
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn sidebar_docks_where_it_fits_and_keeps_the_users_choice() {
    let window = window_with_one_picture("shell-fit");
    let (outer, inner) = splits(&window);
    let sidebar = window.imp().sidebar.borrow().clone().unwrap();
    let filmstrip = window.imp().filmstrip.borrow().clone().unwrap();
    let docked = || (!outer.is_collapsed(), outer.shows_sidebar());

    resize(&window, 1600);
    assert_eq!(docked(), (true, true));
    // An ordinary laptop width has room for the default sidebar.
    resize(&window, 1280);
    assert_eq!(docked(), (true, true));
    let viewer = window.width() - sidebar.width() - filmstrip.width();
    assert!(viewer >= 768, "the viewer keeps its room: {viewer}");

    // The boundary: one pixel narrower collapses, and only 24 px of slack
    // docks it again.
    let boundary = (1100..1280)
        .find(|total| {
            let rest = total - SIDEBAR_WIDTH_DEFAULT;
            rest - inner.sidebar_width_in(rest) >= 768
        })
        .unwrap();
    resize(&window, boundary);
    assert_eq!(docked(), (true, true), "fits exactly at {boundary}");
    resize(&window, boundary - 1);
    assert_eq!(docked(), (false, false));
    resize(&window, boundary + 12);
    assert_eq!(docked(), (false, false), "no flicker at the boundary");
    resize(&window, boundary + 24);
    assert_eq!(docked(), (true, true));

    // Hidden by hand stays hidden across the boundary, overlay or not.
    toggle_sidebar(&window);
    assert_eq!(docked(), (true, false));
    resize(&window, 1100);
    toggle_sidebar(&window);
    assert_eq!(docked(), (false, true), "opens as an overlay");
    resize(&window, 1600);
    assert_eq!(docked(), (true, false), "still hidden by choice");
    toggle_sidebar(&window);
    assert_eq!(docked(), (true, true));

    // A mode hides the columns; leaving restores them and their width, also
    // when the window changed size meanwhile.
    outer.apply_drag_delta(SIDEBAR_WIDTH_DEFAULT, 60);
    outer.commit_drag();
    settle(100);
    for meanwhile in [1600, 1100, 1600] {
        let before = window.width();
        let panels = window.hide_side_panels();
        assert_eq!(docked(), (false, false));
        if meanwhile != before {
            resize(&window, meanwhile);
        }
        window.restore_side_panels(panels);
        settle(150);
        let wide = meanwhile == 1600;
        assert_eq!(docked(), (wide, wide), "back from a mode at {meanwhile}");
        assert_eq!(outer.sidebar_width(), SIDEBAR_WIDTH_DEFAULT + 60);
    }
    // A wider sidebar needs a wider window.
    outer.set_sidebar_width(SIDEBAR_WIDTH_MAX);
    resize(&window, 1400);
    assert_eq!(docked(), (false, false));
    window.close();
}

#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn overlay_sidebar_holds_the_focus_and_resizes_from_the_keyboard() {
    let window = window_with_one_picture("shell-focus");
    let (outer, inner) = splits(&window);
    let sidebar = window.imp().sidebar.borrow().clone().unwrap();
    let list = window
        .imp()
        .filmstrip
        .borrow()
        .as_ref()
        .unwrap()
        .imp()
        .list_view
        .clone();
    let scope = window.app_state().borrow().scope.clone();
    let within = |widget: &gtk4::Widget| {
        focus_of(&window).is_some_and(|focus| focus == *widget || focus.is_ancestor(widget))
    };
    resize(&window, 1024);
    assert!(outer.is_collapsed() && !outer.shows_sidebar());
    list.grab_focus();
    pump_until(|| within(list.upcast_ref()));

    toggle_sidebar(&window);
    let selected = sidebar.imp().list_box.selected_row().unwrap();
    assert!(focus_of(&window) == Some(selected.upcast()));
    screenshot(&window, &captures().join("shell-overlay-1024.png"));
    // Tab goes from the sidebar's last button to the handle, then round to
    // the sidebar again. (Off screen the window is never active, and a list
    // row then keeps Tab to itself, so the walk starts after the rows.)
    let add = find_widgets::<gtk4::Button>(sidebar.imp().bucket_box.upcast_ref()).remove(0);
    assert!(add.grab_focus());
    window.child_focus(gtk4::DirectionType::TabForward);
    assert!(
        within(outer.imp().handle.upcast_ref()),
        "{:?}",
        focus_of(&window)
    );
    for direction in [
        gtk4::DirectionType::TabForward,
        gtk4::DirectionType::TabBackward,
    ] {
        assert!(outer.imp().handle.grab_focus());
        for _ in 0..4 {
            window.child_focus(direction);
            assert!(!within(inner.upcast_ref()), "{:?}", focus_of(&window));
        }
        assert!(within(sidebar.upcast_ref()), "{:?}", focus_of(&window));
    }
    // Code that focuses the filmstrip does not leave the focus covered.
    list.grab_focus();
    pump_until(|| within(sidebar.upcast_ref()));
    assert_eq!(window.app_state().borrow().scope, scope, "opened nothing");

    // Resizing from the handle, saved at once.
    let handle = outer.imp().handle.clone();
    assert!(handle.grab_focus());
    let press = |key, modifiers| {
        assert_eq!(
            outer.handle_resize_key(key, modifiers),
            glib::Propagation::Stop
        );
        settle(60);
        assert_eq!(AppSettings::load().sidebar_width, sidebar.width());
        sidebar.width()
    };
    let plain = gdk4::ModifierType::empty();
    let shift = gdk4::ModifierType::SHIFT_MASK;
    let width = SIDEBAR_WIDTH_DEFAULT;
    assert_eq!(press(gdk4::Key::Right, plain), width + 10);
    assert_eq!(press(gdk4::Key::Right, shift), width + 60);
    assert_eq!(press(gdk4::Key::Left, plain), width + 50);
    assert_eq!(press(gdk4::Key::Home, plain), SIDEBAR_WIDTH_MIN);
    assert_eq!(press(gdk4::Key::End, plain), SIDEBAR_WIDTH_MAX);
    assert_eq!(press(gdk4::Key::Return, plain), width);
    assert_eq!(
        outer.handle_resize_key(gdk4::Key::Left, gdk4::ModifierType::ALT_MASK),
        glib::Propagation::Proceed,
        "Alt+Left still steps through images"
    );

    // Escape closes it and puts the focus back, also from the handle.
    assert!(window.browse_escape());
    assert!(!outer.shows_sidebar());
    assert!(within(list.upcast_ref()), "{:?}", focus_of(&window));
    assert!(inner.can_focus());
    settle(200);
    assert!(within(list.upcast_ref()));
    assert_eq!(window.app_state().borrow().scope, scope);

    // Hiding a docked sidebar that has the focus gives it to the filmstrip.
    resize(&window, 1600);
    assert!(sidebar.focus_current_row());
    toggle_sidebar(&window);
    assert!(within(list.upcast_ref()));
    assert_eq!(window.app_state().borrow().scope, scope);
    window.close();
}

#[test]
#[ignore = "requires isolated GSettings/data directories and a graphical session"]
fn window_buttons_and_filled_actions_follow_the_desktop() {
    let window = window_with_one_picture("shell-controls");
    let (outer, _) = splits(&window);
    let settings = gtk4::Settings::default().unwrap();
    // Where each visible group of window buttons starts, and its buttons.
    let groups = || {
        let mut groups: Vec<(i32, usize)> =
            find_widgets::<gtk4::WindowControls>(window.upcast_ref())
                .iter()
                .filter(|controls| controls.is_mapped() && !controls.is_empty())
                .map(|controls| {
                    let at = controls.compute_bounds(&window).unwrap();
                    let buttons = find_widgets::<gtk4::Button>(controls.upcast_ref()).len();
                    (at.x() as i32, buttons)
                })
                .collect();
        groups.sort_unstable();
        groups
    };
    let set = |layout: &str| {
        settings.set_gtk_decoration_layout(Some(layout));
        settle(150);
    };
    resize(&window, 1600);
    set("appmenu:close");
    assert!(
        matches!(groups()[..], [(x, 1)] if x > 1500),
        "{:?}",
        groups()
    );
    set("close,minimize,maximize:");
    assert!(matches!(groups()[..], [(x, 3)] if x < 20), "{:?}", groups());
    set("close:minimize,maximize");
    assert!(
        matches!(groups()[..], [(start, 1), (end, 2)] if start < 20 && end > 1500),
        "{:?}",
        groups()
    );
    set(":");
    assert!(groups().is_empty(), "{:?}", groups());

    // Without the sidebar the strip is the first column, and in a mode the
    // viewer's bar is.
    set("close,minimize,maximize:");
    toggle_sidebar(&window);
    assert!(matches!(groups()[..], [(x, 3)] if x < 20), "{:?}", groups());
    resize(&window, 1024);
    assert!(matches!(groups()[..], [(x, 3)] if x < 20), "{:?}", groups());
    screenshot(&window, &captures().join("shell-left-buttons-1024.png"));
    let panels = window.hide_side_panels();
    settle(150);
    assert!(matches!(groups()[..], [(x, 3)] if x < 20), "{:?}", groups());
    window.restore_side_panels(panels);
    set(":minimize,maximize,close");
    assert!(!outer.shows_sidebar());

    // Black on the light accent in high contrast, white on blue otherwise.
    let button = crate::ui::look::key_button("Save Copy", "Enter");
    button.remove_css_class("flat");
    button.add_css_class("suggested-action");
    window
        .imp()
        .presentation_header
        .borrow()
        .as_ref()
        .unwrap()
        .pack_start(&button);
    for (high, channel) in [(false, 1.0), (true, 0.0)] {
        if high {
            window.add_css_class(crate::ui::look::HIGH_CONTRAST_CLASS);
        }
        settle(300);
        for label in find_widgets::<gtk4::Label>(button.upcast_ref()) {
            let color = label.color();
            assert_eq!(
                (color.red(), color.green(), color.blue()),
                (channel, channel, channel),
                "{} with high contrast {high}",
                label.text()
            );
        }
        screenshot(
            &window,
            &captures().join(format!("shell-action-{high}.png")),
        );
    }
    window.close();
}
