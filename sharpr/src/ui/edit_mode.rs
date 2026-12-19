//! Edit mode (edit redesign, step one): the picture stays in the filmstrip
//! and in its folder, and the tools come to it in a panel on the right.
//! Shape is the first group: crop, turn, flip and straighten. Save replaces
//! the picture in place and keeps its original (`crate::edit::vault`), and
//! Restore puts the original back.
//!
//! Choosing another picture in the strip edits that one. Nothing typed into
//! an edit is ever dropped silently: leaving with unsaved changes asks in a
//! line across the top, with no dialog.

mod inspection;
mod look;
mod paint;
mod staged;
mod tools;
mod versions;

pub use versions::Shown;

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gtk4::prelude::*;
use gtk4::subclass::prelude::*;

use crate::edit::recipe::Recipe;
use crate::edit::shape::Shape;
use crate::edit::staging::{Provenance, StagedBuffer, StagedCandidate, StagingStack};
use crate::edit::vault::{Opened, SaveError, Saved, Vault};
use crate::export::{Corner, CropRect};
use crate::ui::crop_mode::{
    draw_image, intersection, resolution_note, CropPreset, ViewerView, HANDLE, PREVIEW_EDGE,
    ZOOM_STEP,
};
use crate::ui::crop_view::{self, CropView};
use crate::ui::guide_layer::GuideLayer;
use crate::ui::look as style;
use crate::ui::receipt::{Receipt, ReceiptKey};
use crate::ui::window::mode_header::ModeControls;
use crate::ui::window::{SharprWindow, SidePanels};
use inspection::InlineCompare;

/// The panel's width; the picture gets the rest.
const PANEL_WIDTH: i32 = 288;
/// How far Straighten goes. Beyond this a turn is what's wanted.
const STRAIGHTEN: f64 = 15.0;
/// Quiet time before a picture stepped to is read, so holding the key down
/// through the strip reads only where it stops.
const SETTLE: Duration = Duration::from_millis(120);
/// Changes of one kind closer together than this undo as one.
const ONE_CHANGE: Duration = Duration::from_millis(700);

/// Where leaving an edit leads, kept while the unsaved line asks.
#[derive(Clone, Debug, PartialEq)]
enum Next {
    Close,
    Show(PathBuf),
    Transfer(PathBuf, bool),
    Version(Shown),
    /// Another picture, wherever it is, and one of its versions.
    Open(PathBuf, Option<String>),
    Quit,
}

/// What the big button does now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Primary {
    Nothing,
    Save,
    /// Puts a version in the folder.
    Use,
    Restore,
    PhoneCopy,
    Copy,
    Busy,
}

#[derive(Clone, Copy, PartialEq)]
struct Snap {
    shape: Shape,
    preset: CropPreset,
    turned: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Change {
    Once,
    Drag,
    Nudge,
    Straighten,
    /// A light or colour slider.
    Look(usize),
}

#[derive(Clone, Copy)]
enum Drag {
    Divider(f64),
    Move(CropRect),
    Resize(Corner, CropRect),
    Pan(CropView),
    /// Painting, from where it was pressed.
    Paint((f64, f64)),
}

/// The picture being edited, once it has been read.
struct Doc {
    /// The base and recipe in it are those of the version shown.
    opened: RefCell<Opened>,
    shown: RefCell<Shown>,
    /// What is in the folder: the content it was made from and the recipe.
    folder: RefCell<(String, Recipe)>,
    /// What an earlier crop cut off isn't in this version.
    baked: bool,
    /// The untouched original, when the version shown isn't made from it.
    original: RefCell<Option<(gdk4::Paintable, (u32, u32))>>,
    /// The upright size of what the recipe applies to.
    base: (u32, u32),
    image: RefCell<gdk4::Paintable>,
    toned: look::Toned,
    full_requested: Cell<bool>,
    shape: Cell<Shape>,
    /// The shape the version shown has, or the picture on disk.
    saved: Cell<Shape>,
    preset: Cell<CropPreset>,
    /// The ratio's other orientation.
    turned: Cell<bool>,
    /// The selection was placed by Sharpr, not by the user: re-placing it is
    /// fine, and leaving without saving loses nothing.
    untouched: Cell<bool>,
    /// The user changed something before Sharpr placed the selection, so
    /// leaving does lose something.
    by_hand: Cell<bool>,
    /// Its place is Sharpr's choice too, rather than the 16:9 guide's.
    placed: Cell<bool>,
    /// The shape last written to a separate file; leaving it loses nothing.
    copied: Cell<Option<Shape>>,
    content: Cell<Option<CropRect>>,
    slides: RefCell<Vec<((u32, u32), f64)>>,
    hinted: Cell<bool>,
    undo: RefCell<Vec<Snap>>,
    redo: RefCell<Vec<Snap>>,
    last_change: Cell<Option<(Change, Instant)>>,
}

impl Doc {
    fn aspect(&self) -> Option<(u32, u32)> {
        self.preset.get().ratio(self.turned.get())
    }

    fn snap(&self) -> Snap {
        Snap {
            shape: self.shape.get(),
            preset: self.preset.get(),
            turned: self.turned.get(),
        }
    }

    fn recipe(&self) -> Recipe {
        self.shape.get().recipe(self.base)
    }

    fn changed(&self) -> bool {
        self.recipe() != self.saved.get().recipe(self.base)
    }

    /// Whether saving what the canvas shows would change the folder.
    fn differs(&self) -> bool {
        let folder = self.folder.borrow();
        if self.opened.borrow().base_hash != folder.0 {
            return true;
        }
        self.recipe() != Shape::from_recipe(&folder.1, self.base).recipe(self.base)
    }

    /// The selection shown: the crop, or what straightening leaves.
    fn frame(&self) -> Option<CropRect> {
        let shape = self.shape.get();
        shape.rect.or_else(|| {
            (shape.angle != 0.0).then(|| {
                let (x, y, width, height) = shape.recipe(self.base).pixels(self.base);
                CropRect {
                    x: x as u32,
                    y: y as u32,
                    width,
                    height,
                }
            })
        })
    }

    fn slide(&self, ratio: (u32, u32)) -> f64 {
        self.slides
            .borrow()
            .iter()
            .find_map(|&(r, slide)| (r == ratio).then_some(slide))
            .unwrap_or(0.5)
    }

    /// Puts the selection of the current preset where it fits best.
    fn place(&self) -> bool {
        let shape = self.shape.get();
        let Some(ratio) = self.aspect() else {
            return false;
        };
        let rect = shape.placed(ratio, self.content.get(), |r| self.slide(r), self.base);
        let Some(rect) = rect else { return false };
        self.shape.set(Shape {
            rect: Some(rect),
            ..shape
        });
        true
    }
}

struct Panel {
    ratios: Vec<(CropPreset, gtk4::ToggleButton)>,
    more: gtk4::MenuButton,
    more_action: gio::SimpleAction,
    turn: gtk4::Button,
    straighten: gtk4::Scale,
    degrees: gtk4::Label,
    reset: gtk4::Button,
    tools: gtk4::Box,
    note: gtk4::Label,
    save: gtk4::Button,
    save_label: gtk4::Label,
    save_key: gtk4::Label,
    replace: gtk4::Button,
    copy: gtk4::Button,
    keep: gtk4::Button,
    remove: gtk4::Button,
    restore: gtk4::Button,
    name: gtk4::Label,
    size: gtk4::Label,
    size_note: gtk4::Label,
    undo: gtk4::Button,
    hold: gtk4::Button,
    done: gtk4::Button,
    bar: gtk4::Box,
    bar_label: gtk4::Label,
    bar_save: gtk4::Button,
    bar_save_label: gtk4::Label,
    tag: gtk4::Label,
}

struct Edit {
    staging: RefCell<Option<StagingStack>>,
    previews: RefCell<std::collections::HashMap<String, gdk4::Texture>>,
    staged_busy: RefCell<Option<Arc<std::sync::atomic::AtomicBool>>>,
    inspect: inspection::Inspection,
    controls: ModeControls,
    me: std::rc::Weak<Edit>,
    window: glib::WeakRef<SharprWindow>,
    vault: Arc<Vault>,
    root: gtk4::Box,
    canvas: GuideLayer,
    panel: Panel,
    tools: tools::Tools,
    tones: look::Tones,
    row: versions::Row,
    open_action: gio::SimpleAction,
    /// Which version to show once the picture is read.
    want: RefCell<Shown>,
    paint: RefCell<Option<paint::Paint>>,
    paint_next: RefCell<Option<(String, String)>>,
    path: RefCell<PathBuf>,
    doc: RefCell<Option<Rc<Doc>>>,
    /// Counts pictures opened, so a late read is dropped, also by the worker.
    request: Arc<AtomicU64>,
    /// How to start the next picture.
    start: Cell<Start>,
    failed: RefCell<Option<String>>,
    drag: Cell<Option<Drag>>,
    view: Cell<CropView>,
    opening: Cell<Option<ViewerView>>,
    pointer: Cell<Option<(f64, f64)>>,
    peek: Cell<bool>,
    busy: Cell<bool>,
    closed: Cell<bool>,
    syncing: Cell<bool>,
    pending: RefCell<Option<Next>>,
    panels: Cell<Option<SidePanels>>,
    opener: Option<glib::WeakRef<gtk4::Widget>>,
    picture_notify: RefCell<Option<glib::SignalHandlerId>>,
}

/// An edit in progress, reachable from the window and tests.
#[derive(Clone)]
pub struct EditSession(Rc<Edit>);

fn canvas_size(canvas: &GuideLayer) -> (f64, f64) {
    (f64::from(canvas.width()), f64::from(canvas.height()))
}

fn texture((width, height, rgba): Pixels) -> gdk4::Paintable {
    gdk4::MemoryTexture::new(
        width as i32,
        height as i32,
        gdk4::MemoryFormat::R8g8b8a8,
        &glib::Bytes::from_owned(rgba),
        width as usize * 4,
    )
    .upcast()
}

/// How an edit begins: a ratio already chosen and, from the 16:9 guide, where
/// it lies (as fractions of the picture).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Start {
    pub preset: Option<CropPreset>,
    pub frame: Option<(f64, f64, f64, f64)>,
}

/// Starts editing `path`. Already editing, only the ratio is chosen.
pub fn start(window: &SharprWindow, path: PathBuf, from: Start) {
    if let Some(session) = window.edit_session() {
        if let Some(preset) = from.preset {
            session.choose(preset);
        }
        return;
    }
    if !window.allow_file_paths([path.as_path()]) {
        return;
    }
    let Some(vault) = window.app_state().borrow().originals.clone() else {
        window.add_receipt(Receipt::new(
            "Editing needs a Pictures folder to keep originals in",
        ));
        return;
    };
    let Some(viewer) = window.imp_viewer() else {
        return;
    };
    let opener = gtk4::prelude::GtkWindowExt::focus(window).map(|focus| focus.downgrade());
    let Built {
        root,
        canvas,
        controls,
        panel,
        tools,
        tones,
        row,
        open_action,
    } = build();
    if window.height() < 760 {
        tools.ai.set_open(false);
    }
    let inspect = inspection::Inspection::new(&controls, &canvas, &row);
    let edit = Rc::new_cyclic(|me| Edit {
        inspect,
        staging: Default::default(),
        previews: Default::default(),
        staged_busy: Default::default(),
        controls: controls.clone(),
        me: me.clone(),
        tools,
        tones,
        row,
        open_action,
        want: RefCell::default(),
        paint: RefCell::default(),
        paint_next: RefCell::default(),
        window: window.downgrade(),
        vault,
        root: root.clone(),
        canvas,
        panel,
        path: RefCell::new(path.clone()),
        doc: RefCell::new(None),
        request: Arc::new(AtomicU64::new(0)),
        start: Cell::new(from),
        failed: RefCell::new(None),
        drag: Cell::new(None),
        view: Cell::new(CropView::fit((1, 1))),
        opening: Cell::new(None),
        pointer: Cell::new(None),
        peek: Cell::new(false),
        busy: Cell::new(false),
        closed: Cell::new(false),
        syncing: Cell::new(false),
        pending: RefCell::new(None),
        panels: Cell::new(Some(window.hide_library_sidebar())),
        opener,
        picture_notify: RefCell::new(None),
    });
    connect(&edit);
    edit.connect_tools();
    let session = EditSession(edit.clone());
    viewer.set_crop_open(true);
    viewer.set_edit_margin(PANEL_WIDTH);
    keep_receipts_off_the_panel(window, true);
    viewer.imp().overlay.add_overlay(&root);
    // The viewer's picture may still be on its way when the edit is ready.
    let weak = Rc::downgrade(&edit);
    let handler = viewer.imp().picture.connect_paintable_notify(move |_| {
        if let Some(edit) = weak.upgrade() {
            edit.canvas.queue_draw();
        }
    });
    edit.picture_notify.replace(Some(handler));
    window.set_edit_session(Some(session));
    window.set_mode_header(Some(&controls));
    if viewer.current_path().as_ref() != Some(&path) {
        viewer.load_image(path.clone());
    }
    edit.load(path, Duration::ZERO);
    root.grab_focus();
}

fn plain_button(text: &str, tooltip: &str) -> gtk4::Button {
    let button = gtk4::Button::with_label(text);
    button.set_focus_on_click(false);
    button.set_tooltip_text(Some(tooltip));
    button
}

fn icon_button(icon: &str, name: &str, key: &str) -> gtk4::Button {
    let button = gtk4::Button::from_icon_name(icon);
    button.set_focus_on_click(false);
    button.set_hexpand(true);
    button.set_tooltip_text(Some(&format!("{name} ({key})")));
    button.update_property(&[gtk4::accessible::Property::Label(name)]);
    button
}

/// A button whose label and key change.
fn labelled(text: &str, key: &str) -> (gtk4::Button, gtk4::Label, gtk4::Label) {
    let button = gtk4::Button::new();
    button.set_focus_on_click(false);
    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    row.set_halign(gtk4::Align::Center);
    let label = gtk4::Label::new(Some(text));
    let cap = style::keycap(key);
    row.append(&label);
    row.append(&cap);
    button.set_child(Some(&row));
    (button, label, cap)
}

struct Built {
    root: gtk4::Box,
    canvas: GuideLayer,
    controls: ModeControls,
    panel: Panel,
    tools: tools::Tools,
    tones: look::Tones,
    row: versions::Row,
    open_action: gio::SimpleAction,
}

fn build() -> Built {
    let root = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    root.set_focusable(true);
    let stage = gtk4::Overlay::new();
    stage.set_hexpand(true);
    stage.set_vexpand(true);
    let canvas = GuideLayer::default();
    canvas.add_css_class("sharpr-edit-canvas");
    stage.set_child(Some(&canvas));
    let left = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    left.append(&stage);
    let version_row = versions::Row::new();
    left.append(&version_row.bar);
    root.append(&left);

    // Over the picture: the unsaved line and what M shows.
    let bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    bar.add_css_class("sharpr-edit-unsaved");
    bar.set_valign(gtk4::Align::Start);
    let bar_label = gtk4::Label::new(None);
    bar_label.set_ellipsize(pango::EllipsizeMode::Middle);
    bar_label.set_hexpand(true);
    bar_label.set_xalign(0.0);
    let (bar_save, bar_save_label, _) = labelled("Save", "Ctrl+S");
    bar_save.set_widget_name("edit-unsaved-save");
    bar_save.add_css_class("suggested-action");
    let discard = plain_button("Discard", "Leave without saving these changes");
    discard.set_widget_name("edit-unsaved-discard");
    let keep = style::key_button("Keep editing", "Esc");
    keep.set_widget_name("edit-unsaved-keep");
    for widget in [
        bar_label.upcast_ref::<gtk4::Widget>(),
        bar_save.upcast_ref(),
        discard.upcast_ref(),
        keep.upcast_ref(),
    ] {
        bar.append(widget);
    }
    bar.set_visible(false);
    stage.add_overlay(&bar);
    let tag = gtk4::Label::new(Some("Original"));
    tag.add_css_class("sharpr-keys");
    tag.add_css_class("sharpr-keys-osd");
    tag.set_halign(gtk4::Align::Center);
    tag.set_valign(gtk4::Align::Start);
    tag.set_margin_top(12);
    tag.set_can_target(false);
    tag.set_visible(false);
    stage.add_overlay(&tag);

    let column = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    column.add_css_class("sharpr-edit-panel");
    column.set_size_request(PANEL_WIDTH, -1);
    column.set_hexpand(false);
    let groups = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    let scroller = gtk4::ScrolledWindow::new();
    scroller.set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
    scroller.set_vexpand(true);
    scroller.set_child(Some(&groups));
    let shape_group = tools::Group::new("Shape", "edit-group-shape", true);
    let tools = shape_group.body.clone();
    let reset = plain_button("Reset shape", "Back to the whole, untouched picture");
    reset.set_widget_name("edit-reset");

    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    row.add_css_class("linked");
    let mut ratios = Vec::new();
    for (preset, text, tip) in [
        (CropPreset::Free, "Free", "Any shape (F)"),
        (CropPreset::Wide, "16:9", "Desktop wallpaper, 16:9 (D)"),
        (CropPreset::Phone, "Phone", "Galaxy S25, 19.5:9 (P)"),
    ] {
        let button = gtk4::ToggleButton::with_label(text);
        button.set_focus_on_click(false);
        button.set_tooltip_text(Some(tip));
        button.set_widget_name(&format!("edit-{}", preset.id()));
        button.set_hexpand(true);
        row.append(&button);
        ratios.push((preset, button));
    }
    let more = gtk4::MenuButton::new();
    more.set_label("More");
    more.set_focus_on_click(false);
    more.set_tooltip_text(Some("16:10, 21:9, 3:2, 4:3 and square"));
    let menu = gio::Menu::new();
    for preset in CropPreset::MORE {
        let item = gio::MenuItem::new(Some(preset.menu_label()), None);
        item.set_action_and_target_value(Some("edit.ratio"), Some(&preset.id().to_variant()));
        menu.append_item(&item);
    }
    more.set_menu_model(Some(&menu));
    if let Some(popover) = more.popover() {
        popover.set_has_arrow(false);
    }
    row.append(&more);
    tools.append(&row);
    let more_action =
        gio::SimpleAction::new_stateful("ratio", Some(glib::VariantTy::STRING), &"".to_variant());
    let actions = gio::SimpleActionGroup::new();
    actions.add_action(&more_action);
    let open_action = gio::SimpleAction::new("open-in", Some(glib::VariantTy::STRING));
    actions.add_action(&open_action);
    root.insert_action_group("edit", Some(&actions));

    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
    let turn = plain_button("Portrait", "Turn the selection on its side (X)");
    turn.set_hexpand(true);
    let left = icon_button("object-rotate-left-symbolic", "Turn left", "[");
    let right = icon_button("object-rotate-right-symbolic", "Turn right", "]");
    let flip = icon_button("object-flip-horizontal-symbolic", "Flip", "H");
    left.set_widget_name("edit-left");
    right.set_widget_name("edit-right");
    flip.set_widget_name("edit-flip");
    for button in [&turn, &left, &right, &flip] {
        row.append(button);
    }
    tools.append(&row);

    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    let word = gtk4::Label::new(Some("Straighten"));
    word.set_widget_name("edit-straighten-word");
    word.set_tooltip_text(Some("Double-click to set it back to 0"));
    let straighten =
        gtk4::Scale::with_range(gtk4::Orientation::Horizontal, -STRAIGHTEN, STRAIGHTEN, 0.1);
    straighten.set_hexpand(true);
    straighten.set_draw_value(false);
    straighten.set_has_origin(false);
    straighten.update_property(&[gtk4::accessible::Property::Label("Straighten")]);
    let degrees = gtk4::Label::new(Some("0.0°"));
    degrees.add_css_class("numeric");
    degrees.set_width_chars(6);
    degrees.set_xalign(1.0);
    row.append(&word);
    row.append(&straighten);
    row.append(&degrees);
    tools.append(&row);
    let size_note = gtk4::Label::new(None);
    size_note.add_css_class("warning");
    size_note.set_xalign(0.0);
    size_note.set_wrap(true);
    size_note.set_max_width_chars(30);
    size_note.set_visible(false);
    tools.append(&size_note);
    tools.append(&reset);
    let others = tools::Tools::new();
    let tones = look::Tones::new();
    let all = [
        shape_group,
        others.ai.clone(),
        tones.group.clone(),
        others.programs.clone(),
    ];
    for group in &all {
        groups.append(&group.root);
    }
    tools::one_at_a_time(&all, &column);
    column.append(&scroller);

    let foot = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    foot.add_css_class("sharpr-edit-foot");
    let note = gtk4::Label::new(None);
    note.add_css_class("sharpr-edit-note");
    note.set_wrap(true);
    note.set_width_chars(20);
    note.set_xalign(0.0);
    note.set_max_width_chars(30);
    let (save, save_label, save_key) = labelled("Save", "Ctrl+S");
    save.add_css_class("suggested-action");
    save.set_widget_name("edit-save");
    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
    let replace = plain_button(
        "Replace instead",
        "Save this shape over the picture itself; the original is kept",
    );
    replace.set_widget_name("edit-replace");
    let copy = plain_button(
        "Save to Folder…",
        "Save PNG here or use Ctrl+Shift+E for a custom name and format",
    );
    copy.set_widget_name("edit-copy");
    let restore = plain_button(
        "Restore original",
        "Put back the picture exactly as it was before the first edit",
    );
    restore.set_widget_name("edit-restore");
    let keep = plain_button(
        "Keep as version",
        "Put this aside without changing the picture in the folder",
    );
    keep.set_widget_name("edit-keep-version");
    let remove = plain_button("Remove version", "The picture in the folder isn't touched");
    remove.set_widget_name("edit-remove-version");
    for button in [&replace, &keep, &remove, &copy] {
        button.set_hexpand(true);
    }
    row.append(&replace);
    row.append(&keep);
    remove.add_css_class("flat");
    row.append(&copy);
    for widget in [
        note.upcast_ref::<gtk4::Widget>(),
        save.upcast_ref(),
        row.upcast_ref(),
        remove.upcast_ref(),
        restore.upcast_ref(),
    ] {
        foot.append(widget);
    }
    column.append(&foot);
    root.append(&column);

    let controls = ModeControls::new();
    controls.start.append(&style::mode_word("EDIT"));
    let name = gtk4::Label::new(None);
    name.add_css_class("sharpr-mode-source");
    name.set_ellipsize(pango::EllipsizeMode::Middle);
    name.set_max_width_chars(32);
    controls.start.append(&name);
    let size = gtk4::Label::new(None);
    size.add_css_class("sharpr-mode-meta");
    size.add_css_class("numeric");
    tools.append(&size);
    let undo = style::key_button("Undo", "Ctrl+Z");
    undo.set_focus_on_click(false);
    let hold = style::key_button("Hold", "M");
    hold.set_tooltip_text(Some("Hold to see the reference (M)"));
    hold.set_widget_name("edit-hold");
    hold.set_focus_on_click(false);
    let done = style::key_button("Done", "Esc");
    done.set_widget_name("edit-done");
    done.set_focus_on_click(false);
    for button in [&undo, &hold, &done] {
        controls.end.append(button);
    }
    Built {
        root,
        canvas,
        controls,
        tools: others,
        tones,
        row: version_row,
        open_action,
        panel: Panel {
            ratios,
            more,
            more_action,
            turn,
            straighten,
            degrees,
            reset,
            tools,
            note,
            save,
            save_label,
            save_key,
            replace,
            copy,
            keep,
            remove,
            restore,
            name,
            size,
            size_note,
            undo,
            hold,
            done,
            bar,
            bar_label,
            bar_save,
            bar_save_label,
            tag,
        },
    }
}

/// The descendant of `root` called `name`.
fn named(root: &gtk4::Widget, name: &str) -> Option<gtk4::Widget> {
    if root.widget_name() == name {
        return Some(root.clone());
    }
    let mut child = root.first_child();
    while let Some(widget) = child {
        if let Some(found) = named(&widget, name) {
            return Some(found);
        }
        child = widget.next_sibling();
    }
    None
}

fn connect(edit: &Rc<Edit>) {
    edit.connect_inspection();
    let click = |button: &gtk4::Button, run: fn(&Rc<Edit>)| {
        let weak = Rc::downgrade(edit);
        button.connect_clicked(move |_| {
            if let Some(edit) = weak.upgrade() {
                run(&edit);
            }
        });
    };
    let button = |name: &str| {
        named(edit.root.upcast_ref(), name)
            .and_downcast::<gtk4::Button>()
            .expect("the panel has this button")
    };
    let panel = &edit.panel;
    click(&panel.save, |e| e.act(false));
    click(&panel.replace, |e| e.save_in_place());
    click(&panel.copy, |e| e.ask_folder());
    click(&panel.keep, |e| e.keep_aside());
    click(&panel.remove, |e| e.remove_version());
    {
        let weak = Rc::downgrade(edit);
        edit.open_action.connect_activate(move |_, value| {
            if let (Some(edit), Some(id)) = (weak.upgrade(), value.and_then(|v| v.str())) {
                edit.open_in(id);
            }
        });
    }
    click(&panel.restore, |e| e.restore());
    click(&panel.reset, |e| e.reset());
    click(&panel.turn, |e| e.turn_selection());
    click(&panel.undo, |e| e.undo());
    click(&panel.bar_save, |e| e.act(true));
    click(&button("edit-unsaved-discard"), |e| e.discard());
    click(&button("edit-unsaved-keep"), |e| e.keep_editing());
    click(&button("edit-left"), |e| e.rotate(false));
    click(&button("edit-right"), |e| e.rotate(true));
    click(&button("edit-flip"), |e| e.flip());
    click(&panel.done, |e| e.leave(Next::Close));
    let press = gtk4::GestureClick::new();
    press.set_propagation_phase(gtk4::PropagationPhase::Capture);
    {
        let weak = Rc::downgrade(edit);
        press.connect_pressed(move |_, _, _, _| {
            if let Some(edit) = weak.upgrade() {
                edit.show_original(true);
            }
        });
        let weak = Rc::downgrade(edit);
        press.connect_unpaired_release(move |_, _, _, _, _| {
            if let Some(edit) = weak.upgrade() {
                edit.show_original(false);
            }
        });
        let weak = Rc::downgrade(edit);
        press.connect_released(move |_, _, _, _| {
            if let Some(edit) = weak.upgrade() {
                edit.show_original(false);
            }
        });
        let weak = Rc::downgrade(edit);
        press.connect_cancel(move |_, _| {
            if let Some(edit) = weak.upgrade() {
                edit.show_original(false);
            }
        });
    }
    panel.hold.add_controller(press);

    for (preset, button) in &panel.ratios {
        let preset = *preset;
        let weak = Rc::downgrade(edit);
        button.connect_toggled(move |_| {
            if let Some(edit) = weak.upgrade().filter(|e| !e.syncing.get()) {
                edit.choose(preset, true);
            }
        });
    }
    {
        let weak = Rc::downgrade(edit);
        panel.more_action.connect_activate(move |_, value| {
            let preset = value
                .and_then(|v| v.str())
                .and_then(CropPreset::from_more_id);
            if let (Some(edit), Some(preset)) = (weak.upgrade(), preset) {
                edit.choose(preset, true);
            }
        });
        let weak = Rc::downgrade(edit);
        if let Some(popover) = panel.more.popover() {
            popover.connect_closed(move |_| {
                let weak = weak.clone();
                glib::idle_add_local_once(move || {
                    if let Some(edit) = weak.upgrade().filter(|e| !e.closed.get()) {
                        edit.root.grab_focus();
                    }
                });
            });
        }
    }
    {
        let weak = Rc::downgrade(edit);
        panel.straighten.connect_value_changed(move |scale| {
            if let Some(edit) = weak.upgrade().filter(|e| !e.syncing.get()) {
                edit.straighten(scale.value());
            }
        });
    }
    let double = gtk4::GestureClick::new();
    {
        let weak = Rc::downgrade(edit);
        double.connect_pressed(move |_, presses, _, _| {
            if let Some(edit) = weak.upgrade().filter(|_| presses == 2) {
                edit.straighten(0.0);
            }
        });
    }
    if let Some(word) = named(edit.root.upcast_ref(), "edit-straighten-word") {
        word.add_controller(double);
    }
    edit.connect_look();
    connect_canvas(edit);
}

fn connect_canvas(edit: &Rc<Edit>) {
    let canvas = &edit.canvas;
    {
        let weak = Rc::downgrade(edit);
        canvas.set_draw(move |snapshot| {
            if let Some(edit) = weak.upgrade() {
                edit.draw(snapshot);
            }
        });
    }
    for (button, anywhere) in [(gdk4::BUTTON_PRIMARY, false), (gdk4::BUTTON_MIDDLE, true)] {
        let gesture = gtk4::GestureDrag::new();
        gesture.set_button(button);
        let weak = Rc::downgrade(edit);
        gesture.connect_drag_begin(move |gesture, x, y| {
            if let Some(edit) = weak.upgrade() {
                edit.root.grab_focus();
                edit.drag_begin((x, y), anywhere);
                if edit.drag.get().is_some() {
                    gesture.set_state(gtk4::EventSequenceState::Claimed);
                }
                edit.cursor();
            }
        });
        let weak = Rc::downgrade(edit);
        gesture.connect_drag_update(move |_, dx, dy| {
            if let Some(edit) = weak.upgrade() {
                edit.drag_update(dx, dy);
            }
        });
        let weak = Rc::downgrade(edit);
        gesture.connect_drag_end(move |_, _, _| {
            if let Some(edit) = weak.upgrade() {
                if let Some(Drag::Paint(_)) = edit.drag.take() {
                    edit.paint_end();
                }
                edit.cursor();
            }
        });
        canvas.add_controller(gesture);
    }
    let motion = gtk4::EventControllerMotion::new();
    let weak = Rc::downgrade(edit);
    motion.connect_motion(move |_, x, y| {
        if let Some(edit) = weak.upgrade() {
            edit.pointer.set(Some((x, y)));
            edit.cursor();
            if edit.paint.borrow().is_some() {
                edit.canvas.queue_draw();
            }
        }
    });
    let weak = Rc::downgrade(edit);
    motion.connect_leave(move |_| {
        if let Some(edit) = weak.upgrade() {
            edit.pointer.set(None);
        }
    });
    canvas.add_controller(motion);
    let scroll = gtk4::EventControllerScroll::new(gtk4::EventControllerScrollFlags::VERTICAL);
    let weak = Rc::downgrade(edit);
    scroll.connect_scroll(move |_, _, dy| {
        if let Some(edit) = weak.upgrade() {
            let size = canvas_size(&edit.canvas);
            let at = edit.pointer.get().unwrap_or((size.0 / 2.0, size.1 / 2.0));
            edit.zoom(if dy < 0.0 { ZOOM_STEP } else { 1.0 / ZOOM_STEP }, at);
        }
        glib::Propagation::Stop
    });
    canvas.add_controller(scroll);
}

type Pixels = (u32, u32, Vec<u8>);

/// What the worker reads about a picture before it can be edited.
struct Read {
    /// Its base and recipe are those of the version wanted.
    opened: Opened,
    shown: Shown,
    folder: (String, Recipe),
    baked: bool,
    base: (u32, u32),
    /// The base's pixels, when the viewer shows something else.
    preview: Option<Pixels>,
}

/// Where Sharpr would put a selection: the clean area and the subject.
struct Hints {
    original: Option<Pixels>,
    content: Option<(f64, f64, f64, f64)>,
    slides: Vec<((u32, u32), f64)>,
}

fn preview(image: image::DynamicImage, edge: u32) -> Pixels {
    let (w, h) = crate::visual_search::prepare::fit_within(image.width(), image.height(), edge);
    let image = if (w, h) == (image.width(), image.height()) {
        image
    } else {
        image.resize(w, h, image::imageops::FilterType::Triangle)
    };
    let rgba = image.into_rgba8();
    (rgba.width(), rgba.height(), rgba.into_raw())
}

/// One picture is read at a time, whatever the user steps through.
static READING: Mutex<()> = Mutex::new(());

impl Edit {
    fn doc(&self) -> Option<Rc<Doc>> {
        self.doc.borrow().clone()
    }

    fn path(&self) -> PathBuf {
        self.path.borrow().clone()
    }

    /// Edits `path`, read after `settle` of quiet. Until then the viewer
    /// underneath shows the picture as usual.
    fn load(self: &Rc<Self>, path: PathBuf, settle: Duration) {
        if self.path() != path {
            self.clear_stages();
        }
        *self.path.borrow_mut() = path;
        self.doc.replace(None);
        self.want.replace(Shown::Folder);
        self.paint.replace(None);
        self.read(settle);
    }

    /// Reads the picture on a worker. An edit of it already here goes on
    /// meanwhile, and what isn't saved is carried over.
    fn read(self: &Rc<Self>, settle: Duration) {
        let request = self.request.fetch_add(1, Ordering::AcqRel) + 1;
        let path = self.path();
        self.failed.replace(None);
        self.drag.set(None);
        self.show_original(false);
        self.sync();
        self.canvas.queue_draw();
        let (tx, rx) = async_channel::bounded(1);
        let (hint_tx, hint_rx) = async_channel::bounded(1);
        let current = self.request.clone();
        let vault = self.vault.clone();
        let worker_path = path.clone();
        let want = self.want.borrow().clone();
        std::thread::spawn(move || {
            let stale = || current.load(Ordering::Acquire) != request;
            std::thread::sleep(settle);
            let _one = READING.lock().unwrap_or_else(|e| e.into_inner());
            if stale() {
                return;
            }
            let read = (|| {
                let mut opened = vault.open(&worker_path).map_err(|e| e.to_string())?;
                let folder = (opened.base_hash.clone(), opened.recipe.clone());
                let (shown, baked) =
                    choose_version(&vault, &mut opened, want).map_err(|e| e.to_string())?;
                let base = crate::export::oriented_source_dimensions(&opened.base)
                    .map_err(|e| e.to_string())?;
                let needs = opened.base != worker_path && !stale();
                let preview = needs
                    .then(|| crate::export::decode_oriented(&opened.base))
                    .transpose()
                    .map_err(|e| e.to_string())?
                    .map(|image| preview(image, PREVIEW_EDGE));
                Ok::<_, String>(Read {
                    opened,
                    shown,
                    folder,
                    baked,
                    base,
                    preview,
                })
            })();
            let base = read.as_ref().ok().map(|read| read.opened.base.clone());
            // Only a version not made from the original needs it read too.
            let original = read.as_ref().ok().and_then(|read| {
                let record = read.opened.record.as_ref()?;
                (record.original.hash != read.opened.base_hash)
                    .then(|| vault.file(record, &record.original))
            });
            let _ = tx.send_blocking(read);
            let Some(base) = base.filter(|_| !stale()) else {
                return;
            };
            let original = original
                .and_then(|path| crate::export::decode_oriented(&path).ok())
                .map(|image| preview(image, PREVIEW_EDGE));
            let found = crate::look_metrics::measure_path(&base).and_then(|l| l.content_frame());
            // Borders seen on the small picture are found exactly on the
            // full one.
            let full = found
                .filter(|_| !stale())
                .and_then(|_| crate::export::decode_oriented(&base).ok());
            let content = match &full {
                Some(image) => crate::look_metrics::refine_content_frame_full(image),
                None => None,
            };
            if stale() {
                return;
            }
            let slides = crate::export::auto_frame::suggest_slides_for_path(
                &base,
                content,
                full.as_ref(),
                &CropPreset::ALL_RATIOS,
            );
            let _ = hint_tx.send_blocking(Hints {
                original,
                content,
                slides,
            });
        });
        let want = self.want.borrow().clone();
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            let Ok(read) = rx.recv().await else { return };
            let current = |edit: &Rc<Edit>| {
                !edit.closed.get() && edit.request.load(Ordering::Acquire) == request
            };
            {
                let Some(edit) = weak.upgrade().filter(current) else {
                    return;
                };
                match read {
                    Ok(read) => edit.show(read),
                    Err(error) if edit.doc().is_some_and(|d| *d.shown.borrow() != want) => {
                        // The picture is fine, only that version isn't.
                        let shown = edit.doc().map(|doc| doc.shown.borrow().clone());
                        edit.want.replace(shown.unwrap_or_default());
                        edit.say(&error);
                        edit.sync();
                    }
                    Err(error) => {
                        let text = format!("This picture can't be edited: {error}");
                        if edit.unsaved() {
                            // Still here, to save as a copy or try again.
                            edit.say(&text);
                        } else {
                            edit.doc.replace(None);
                            edit.failed.replace(Some(text));
                        }
                        edit.sync();
                    }
                }
            }
            let Ok(hints) = hint_rx.recv().await else {
                return;
            };
            if let Some(edit) = weak.upgrade().filter(current) {
                edit.take_hints(hints);
            }
        });
    }

    fn show(self: &Rc<Self>, read: Read) {
        let Read {
            opened,
            shown,
            folder,
            baked,
            base,
            preview,
        } = read;
        if let (Some(stack), Some(record)) =
            (self.staging.borrow_mut().as_mut(), opened.record.as_ref())
        {
            stack.original_kept(
                &record.original.hash,
                self.vault.file(record, &record.original),
            );
        }
        self.want.replace(shown.clone());
        let unsaved = self
            .doc()
            .filter(|doc| doc.changed() && doc.copied.get() != Some(doc.shape.get()))
            .map(|doc| (doc.base, doc.snap()));
        self.drag.set(None);
        let shape = Shape::from_recipe(&opened.recipe, base);
        // A saved crop opens on the ratio it has.
        let (preset, turned) = shape
            .rect
            .and_then(|rect| {
                [
                    CropPreset::Wide,
                    CropPreset::Phone,
                    CropPreset::Laptop,
                    CropPreset::Ultrawide,
                    CropPreset::Photo,
                    CropPreset::Tablet,
                    CropPreset::Square,
                ]
                .into_iter()
                .flat_map(|preset| [(preset, false), (preset, true)])
                .find(|(preset, turned)| {
                    preset
                        .ratio(*turned)
                        .is_some_and(|(a, b)| rect.width * b == rect.height * a)
                })
            })
            .unwrap_or((CropPreset::Free, false));
        // Empty until the viewer has the picture.
        let image = match (&shown, preview) {
            (Shown::Staged(id), _) => {
                let Some(image) = self.previews.borrow().get(id).cloned() else {
                    return;
                };
                image.upcast()
            }
            (_, Some(pixels)) => texture(pixels),
            (_, None) => gdk4::Paintable::new_empty(base.0 as i32, base.1 as i32),
        };
        let doc = Rc::new(Doc {
            opened: RefCell::new(opened),
            shown: RefCell::new(shown),
            folder: RefCell::new(folder),
            baked,
            original: RefCell::new(None),
            base,
            image: RefCell::new(image),
            toned: look::Toned::default(),
            full_requested: Cell::new(false),
            shape: Cell::new(shape),
            saved: Cell::new(shape),
            preset: Cell::new(preset),
            turned: Cell::new(turned),
            untouched: Cell::new(true),
            by_hand: Cell::new(false),
            placed: Cell::new(true),
            copied: Cell::new(None),
            content: Cell::new(None),
            slides: RefCell::new(Vec::new()),
            hinted: Cell::new(false),
            undo: RefCell::new(Vec::new()),
            redo: RefCell::new(Vec::new()),
            last_change: Cell::new(None),
        });
        // An untouched picture keeps the viewer's zoom; a saved crop, or a
        // ratio to place, is shown whole.
        let start = self.start.take();
        let viewer_view = (start.preset.is_none() && shape.outline() == Shape::default())
            .then(|| {
                let viewer = self.window.upgrade()?.imp_viewer()?;
                let zoomed = viewer.imp().zoom_mode.get() != crate::ui::viewer::ZoomMode::Fit;
                zoomed.then(|| viewer.view_state()).flatten()
            })
            .flatten();
        self.opening.set(viewer_view);
        self.view.set(CropView::fit(shape.dims(base)));
        self.doc.replace(Some(doc));
        // An edited picture already has the shape the user chose.
        if let Some(preset) = start.preset.filter(|_| shape.outline() == Shape::default()) {
            self.choose(preset, false);
            if let Some(doc) = self.doc() {
                doc.undo.borrow_mut().clear();
                if let Some((frame, ratio)) = start.frame.zip(doc.aspect()) {
                    let rect = CropRect::framed(base, frame, Some(ratio));
                    doc.shape.set(Shape {
                        rect: Some(rect),
                        ..shape
                    });
                    // The user drew the guide; Sharpr doesn't move it.
                    doc.placed.set(false);
                }
            }
        }
        // The picture was read again under unsaved changes.
        if let (Some((size, snap)), Some(doc)) = (unsaved, self.doc()) {
            if size != base {
                self.say("The picture has another size now, so the unsaved shape was dropped");
            } else if snap.shape != shape {
                self.before(&doc, Change::Once);
                doc.preset.set(snap.preset);
                doc.turned.set(snap.turned);
                self.apply(&doc, snap.shape);
            }
        }
        self.sync();
        self.canvas.queue_draw();
        if let Some((preset, label)) = self.paint_next.take() {
            self.start_paint(&preset, &label);
        }
    }

    fn take_hints(&self, hints: Hints) {
        let Some(doc) = self.doc() else { return };
        if let Some(pixels) = hints.original {
            self.canvas.queue_draw();
            let size = (pixels.0, pixels.1);
            doc.original.replace(Some((texture(pixels), size)));
        }
        doc.content
            .set(hints.content.map(|c| CropRect::framed(doc.base, c, None)));
        *doc.slides.borrow_mut() = hints.slides;
        doc.hinted.set(true);
        // A selection Sharpr placed moves to the better spot; the user's
        // stays where they put it.
        if doc.untouched.get() && doc.placed.get() && doc.changed() && doc.place() {
            self.sync();
            self.canvas.queue_draw();
        }
    }

    // Changes

    /// Remembers the shape before a change, for Undo.
    fn before(&self, doc: &Doc, change: Change) {
        let now = Instant::now();
        let same = change != Change::Once
            && doc
                .last_change
                .get()
                .is_some_and(|(last, at)| last == change && now - at < ONE_CHANGE);
        doc.last_change.set(Some((change, now)));
        if !same {
            doc.undo.borrow_mut().push(doc.snap());
        }
        doc.redo.borrow_mut().clear();
        doc.untouched.set(false);
    }

    fn apply(&self, doc: &Doc, shape: Shape) {
        let resized = shape.dims(doc.base) != doc.shape.get().dims(doc.base);
        doc.shape.set(shape);
        if resized {
            self.opening.set(None);
            self.view.set(CropView::fit(shape.dims(doc.base)));
        }
        self.sync();
        self.canvas.queue_draw();
    }

    /// Chooses a ratio. With `toggle`, choosing the one in use removes it.
    fn choose(&self, preset: CropPreset, toggle: bool) {
        if self.paint.borrow().is_some() {
            return;
        }
        let Some(doc) = self.doc().filter(|_| !self.busy.get()) else {
            self.start.set(Start {
                preset: Some(preset),
                frame: None,
            });
            self.sync();
            return;
        };
        let shape = doc.shape.get();
        let before = doc.snap();
        let placed_by_us = doc.untouched.get() || shape.rect.is_none();
        if toggle && shape.rect.is_some() && doc.preset.get() == preset {
            self.before(&doc, Change::Once);
            doc.preset.set(CropPreset::Free);
            doc.turned.set(false);
            self.apply(
                &doc,
                Shape {
                    rect: None,
                    ..shape
                },
            );
            return;
        }
        let (w, h) = shape.dims(doc.base);
        doc.preset.set(preset);
        doc.turned.set(false);
        let rect = match preset.ratio(false) {
            None => Some(shape.rect.unwrap_or_else(|| {
                doc.frame().or(doc.content.get()).unwrap_or(CropRect {
                    x: 0,
                    y: 0,
                    width: w,
                    height: h,
                })
            })),
            Some(ratio) => match shape.rect.filter(|_| !placed_by_us) {
                Some(rect) if CropRect::fits_aspect((w, h), ratio) => Some(shape.settled(
                    CropRect::reframed_around((w, h), rect, ratio),
                    Some(ratio),
                    doc.base,
                )),
                Some(_) => None,
                None => shape.placed(ratio, doc.content.get(), |r| doc.slide(r), doc.base),
            },
        };
        let Some(rect) = rect else {
            doc.preset.set(before.preset);
            doc.turned.set(before.turned);
            self.say("This picture is too small for that shape");
            self.sync();
            return;
        };
        let chosen = doc.snap();
        doc.by_hand
            .set(doc.changed() && (doc.by_hand.get() || !doc.untouched.get()));
        doc.preset.set(before.preset);
        doc.turned.set(before.turned);
        self.before(&doc, Change::Once);
        doc.preset.set(chosen.preset);
        doc.turned.set(chosen.turned);
        doc.untouched
            .set(placed_by_us && preset != CropPreset::Free);
        doc.placed.set(true);
        self.apply(
            &doc,
            Shape {
                rect: Some(rect),
                ..shape
            },
        );
    }

    /// Landscape to portrait and back, for the chosen ratio.
    fn turn_selection(&self) {
        let Some(doc) = self.shapeable() else { return };
        let shape = doc.shape.get();
        let (preset, turned) = (doc.preset.get(), !doc.turned.get());
        let Some((rect, ratio)) = shape.rect.zip(preset.ratio(turned)) else {
            return;
        };
        let dims = shape.dims(doc.base);
        if !preset.can_turn() || !CropRect::fits_aspect(dims, ratio) {
            return;
        }
        let rect = if doc.untouched.get() {
            shape.placed(ratio, doc.content.get(), |r| doc.slide(r), doc.base)
        } else {
            let rect = CropRect::reframed_around(dims, rect, ratio);
            Some(shape.settled(rect, Some(ratio), doc.base))
        };
        let untouched = doc.untouched.get();
        self.before(&doc, Change::Once);
        doc.untouched.set(untouched);
        doc.turned.set(turned);
        self.apply(&doc, Shape { rect, ..shape });
    }

    fn rotate(&self, clockwise: bool) {
        let Some(doc) = self.shapeable() else { return };
        self.before(&doc, Change::Once);
        // The ratio's numbers turn with the picture.
        if doc.preset.get().can_turn() {
            doc.turned.set(!doc.turned.get());
        }
        self.apply(&doc, doc.shape.get().turned(clockwise, doc.base));
    }

    fn flip(&self) {
        let Some(doc) = self.shapeable() else { return };
        self.before(&doc, Change::Once);
        self.apply(&doc, doc.shape.get().flipped(doc.base));
    }

    fn straighten(&self, angle: f64) {
        let Some(doc) = self.shapeable() else { return };
        // Whole tenths, with a little pull towards level.
        let angle = (angle.clamp(-STRAIGHTEN, STRAIGHTEN) * 10.0).round() / 10.0;
        if angle == doc.shape.get().angle {
            return;
        }
        self.before(&doc, Change::Straighten);
        let shape = doc.shape.get().straightened(angle, doc.aspect(), doc.base);
        self.apply(&doc, shape);
    }

    fn reset(&self) {
        let Some(doc) = self.shapeable() else { return };
        let look = doc.shape.get().look;
        if doc.shape.get().outline() == Shape::default() {
            return;
        }
        self.before(&doc, Change::Once);
        doc.preset.set(CropPreset::Free);
        doc.turned.set(false);
        self.apply(
            &doc,
            Shape {
                look,
                ..Shape::default()
            },
        );
    }

    fn set_rect(&self, doc: &Doc, rect: CropRect, change: Change) {
        let shape = doc.shape.get();
        let rect = shape.settled(rect, doc.aspect(), doc.base);
        if shape.rect != Some(rect) && rect.fits(shape.dims(doc.base)) {
            self.before(doc, change);
            self.apply(
                doc,
                Shape {
                    rect: Some(rect),
                    ..shape
                },
            );
        }
    }

    /// Moves or resizes the selection a step, as Crop's arrows do.
    fn nudge(&self, dx: i32, dy: i32, resize: bool, big: bool) {
        let Some(doc) = self.shapeable() else { return };
        let shape = doc.shape.get();
        let Some(start) = shape.rect else { return };
        let dims = shape.dims(doc.base);
        let scale = self.view(&doc).scale(dims, canvas_size(&self.canvas));
        let step = if scale > 0.0 {
            (1.0 / scale).ceil().max(1.0)
        } else {
            1.0
        };
        let many = if big { 10.0 } else { 1.0 };
        let (dx, dy) = (f64::from(dx), f64::from(dy));
        let rect = if !resize {
            start.moved(dx * step * many, dy * step * many, dims)
        } else if let Some((a, b)) = doc.aspect().map(crate::export::reduce_aspect) {
            let units = (step / f64::from(a.max(b))).round().max(1.0) * many;
            let units = if dx + dy > 0.0 { units } else { -units };
            start.resized(
                Corner::BottomRight,
                units * f64::from(a),
                units * f64::from(b),
                dims,
                Some((a, b)),
            )
        } else {
            let (dx, dy) = (dx * step * many, dy * step * many);
            start.resized(Corner::BottomRight, dx, dy, dims, None)
        };
        self.set_rect(&doc, rect, Change::Nudge);
    }

    fn centre(&self) {
        let Some(doc) = self.shapeable() else { return };
        let shape = doc.shape.get();
        let Some(rect) = shape.rect else { return };
        let (w, h) = shape.dims(doc.base);
        let rect = CropRect {
            x: (w - rect.width) / 2,
            y: (h - rect.height) / 2,
            ..rect
        };
        self.set_rect(&doc, rect, Change::Once);
    }

    fn undo(&self) {
        self.step_back(false);
    }

    fn step_back(&self, forward: bool) {
        let Some(doc) = self.shapeable() else { return };
        let (from, to) = if forward {
            (&doc.redo, &doc.undo)
        } else {
            (&doc.undo, &doc.redo)
        };
        let Some(snap) = from.borrow_mut().pop() else {
            // Nothing to undo in the edit: the last save, while its receipt
            // is showing.
            if let Some(window) = self.window.upgrade().filter(|_| !forward) {
                window.activate_receipt_key(ReceiptKey::Undo);
            }
            return;
        };
        to.borrow_mut().push(doc.snap());
        doc.last_change.set(None);
        doc.preset.set(snap.preset);
        doc.turned.set(snap.turned);
        self.apply(&doc, snap.shape);
    }

    /// The picture, when its shape can change: not while painting on it.
    fn shapeable(&self) -> Option<Rc<Doc>> {
        self.editable().filter(|_| self.paint.borrow().is_none())
    }

    fn viewable(&self) -> Option<Rc<Doc>> {
        self.doc().filter(|_| !self.closed.get())
    }

    fn editable(&self) -> Option<Rc<Doc>> {
        self.viewable().filter(|_| !self.busy.get())
    }

    // Canvas

    fn view(&self, doc: &Doc) -> CropView {
        let size = self.pane();
        if size.0 <= 0.0 || size.1 <= 0.0 {
            return self.view.get();
        }
        let dims = doc.shape.get().dims(doc.base);
        let view = match self.opening.get() {
            Some((scale, at)) => CropView::from_scale(scale, at, dims, size),
            None => self.view.get().clamped(dims, size),
        };
        self.view.set(view);
        view
    }

    fn zoom(&self, factor: f64, at: (f64, f64)) {
        let Some(doc) = self.doc() else { return };
        let size = self.pane();
        let view = self.view(&doc);
        self.opening.set(None);
        self.view.set(view.zoomed_at(
            factor,
            (at.0.rem_euclid(size.0.max(1.)), at.1),
            doc.shape.get().dims(doc.base),
            size,
        ));
        self.sync_inspection();
        self.canvas.queue_draw();
    }

    /// A selection on the canvas: x, y, width, height.
    fn on_canvas(&self, doc: &Doc, rect: CropRect) -> (f64, f64, f64, f64) {
        let (ox, oy, scale) = self.placement(doc);
        (
            ox + f64::from(rect.x) * scale,
            oy + f64::from(rect.y) * scale,
            f64::from(rect.width) * scale,
            f64::from(rect.height) * scale,
        )
    }

    fn drag_begin(&self, (px, py): (f64, f64), pan: bool) {
        self.drag.set(None);
        let Some(doc) = self.viewable() else { return };
        let pan = pan || self.panning() || px < self.offset();
        if !pan && self.near_split(px) {
            self.drag.set(Some(Drag::Divider(self.inspect.split.get())));
            return;
        }
        let pan = pan || self.busy.get();
        if !pan && self.paint.borrow().is_some() {
            self.paint_begin((px, py));
            return;
        }
        let selection = doc.shape.get().rect.filter(|_| !pan);
        let drag = selection.and_then(|rect| {
            let (x, y, w, h) = self.on_canvas(&doc, rect);
            let corner = [
                (Corner::TopLeft, x, y),
                (Corner::TopRight, x + w, y),
                (Corner::BottomLeft, x, y + h),
                (Corner::BottomRight, x + w, y + h),
            ]
            .into_iter()
            .find(|(_, cx, cy)| (px - cx).abs() <= HANDLE && (py - cy).abs() <= HANDLE);
            if let Some((corner, _, _)) = corner {
                Some(Drag::Resize(corner, rect))
            } else {
                ((x..=x + w).contains(&px) && (y..=y + h).contains(&py)).then_some(Drag::Move(rect))
            }
        });
        doc.last_change.set(None);
        self.drag.set(Some(drag.unwrap_or_else(|| {
            let view = self.view(&doc);
            self.opening.set(None);
            Drag::Pan(view)
        })));
    }

    fn drag_update(&self, dx: f64, dy: f64) {
        let Some(doc) = (match self.drag.get() {
            Some(Drag::Pan(_) | Drag::Divider(_)) => self.viewable(),
            Some(_) => self.editable(),
            None => return,
        }) else {
            return;
        };
        if let Some(Drag::Paint((x, y))) = self.drag.get() {
            self.paint_to((x + dx, y + dy));
            return;
        }
        let dims = doc.shape.get().dims(doc.base);
        let size = self.pane();
        let scale = self.view(&doc).scale(dims, size);
        if scale <= 0.0 {
            return;
        }
        let (ix, iy) = (dx / scale, dy / scale);
        let rect = match self.drag.get() {
            Some(Drag::Divider(start)) => {
                self.inspect
                    .split
                    .set((start + dx / size.0.max(1.)).clamp(0.02, 0.98));
                self.canvas.queue_draw();
                return;
            }
            Some(Drag::Move(start)) => start.moved(ix, iy, dims),
            Some(Drag::Resize(corner, start)) => start.resized(corner, ix, iy, dims, doc.aspect()),
            Some(Drag::Pan(start)) => {
                self.view.set(start.panned(dx, dy, dims, size));
                self.canvas.queue_draw();
                return;
            }
            Some(Drag::Paint(_)) | None => return,
        };
        // One drag is one step back, however long it takes.
        if let Some((Change::Drag, _)) = doc.last_change.get() {
            doc.last_change.set(Some((Change::Drag, Instant::now())));
        }
        self.set_rect(&doc, rect, Change::Drag);
    }

    fn draw(self: &Rc<Self>, snapshot: &gtk4::Snapshot) {
        use crate::ui::guide_layer as layer;
        // Nothing here yet: the viewer underneath shows the picture.
        let Some(doc) = self.doc() else { return };
        if !self.take_viewer_picture(&doc) {
            return;
        }
        self.observe_size();
        let size = canvas_size(&self.canvas);
        let all = (0.0, 0.0, size.0, size.1);
        snapshot.push_clip(&layer::graphene(all));
        // From here on this covers the viewer underneath.
        let ground = self.canvas.color();
        let ground = [ground.red(), ground.green(), ground.blue()].map(f64::from);
        layer::fill(snapshot, (ground[0], ground[1], ground[2], 1.0), all);
        let image = self.toned(&doc);
        let shape = doc.shape.get();
        let dims = shape.dims(doc.base);
        let (ox, oy, scale) = self.placement(&doc);
        let mode = self.inspect.mode.get();
        let divider = if mode == InlineCompare::Split {
            size.0 * self.inspect.split.get()
        } else {
            self.offset()
        };
        let (fw, fh) = (f64::from(dims.0) * scale, f64::from(dims.1) * scale);
        let (w, h) = (f64::from(doc.base.0) * scale, f64::from(doc.base.1) * scale);
        if self.peek.get() || mode != InlineCompare::Single {
            let bound = if self.peek.get() {
                self.pane().0
            } else {
                divider
            };
            snapshot.push_clip(&layer::graphene((0., 0., bound, size.1)));
            let (reference, ref_size) = self.reference(&doc);
            let (rx, ry, rw, rh) = inspection::fit_reference((ox, oy, fw, fh), ref_size);
            draw_image(snapshot, &reference, (rx - self.offset(), ry, rw, rh));
            snapshot.pop();
            if self.peek.get() && self.offset() > 0. {
                snapshot.push_clip(&layer::graphene((divider, 0., divider, size.1)));
                draw_image(snapshot, &reference, (rx, ry, rw, rh));
                snapshot.pop();
            }
            if self.peek.get() {
                snapshot.pop();
                return;
            }
        }
        snapshot.push_clip(&layer::graphene((divider, 0., size.0 - divider, size.1)));
        if shape.flip || shape.turns != 0 || shape.angle != 0.0 {
            snapshot.save();
            snapshot.translate(&gtk4::graphene::Point::new(
                (ox + fw / 2.0) as f32,
                (oy + fh / 2.0) as f32,
            ));
            snapshot.rotate((shape.angle + 90.0 * f64::from(shape.turns)) as f32);
            if shape.flip {
                snapshot.scale(-1.0, 1.0);
            }
            draw_image(snapshot, &image, (-w / 2.0, -h / 2.0, w, h));
            snapshot.restore();
        } else {
            draw_image(snapshot, &image, (ox, oy, w, h));
        }
        if let Some(rect) = doc.frame() {
            let frame = self.on_canvas(&doc, rect);
            let around = if shape.angle == 0.0 {
                intersection((ox, oy, fw, fh), all)
            } else {
                all
            };
            layer::dim(snapshot, around, frame);
            let (x, y, w, h) = frame;
            let painting = self.paint.borrow().is_some();
            for i in 1..if painting { 1 } else { 3 } {
                let f = f64::from(i) / 3.0;
                for line in [(x + w * f - 0.5, y, 1.0, h), (x, y + h * f - 0.5, w, 1.0)] {
                    layer::fill(snapshot, crate::palette::CROP_GRID, line);
                }
            }
            layer::outline(snapshot, crate::palette::CROP_EDGE, frame, 2.0);
            if shape.rect.is_some() && !painting {
                layer::handles(snapshot, frame);
            }
        }
        self.draw_paint(snapshot, &doc);
        snapshot.pop();
        if mode != InlineCompare::Single {
            layer::fill(
                snapshot,
                crate::palette::CROP_EDGE,
                (divider - 1., 0., 2., size.1),
            );
            if mode == InlineCompare::Split {
                layer::fill(
                    snapshot,
                    crate::palette::CROP_EDGE,
                    (divider - 4., size.1 / 2. - 16., 8., 32.),
                );
            }
        }
        snapshot.pop();
        let held = image.intrinsic_width().max(1) as u32;
        let device = f64::from(self.canvas.scale_factor().max(1));
        if !doc.full_requested.get()
            && crop_view::needs_full_resolution(held, doc.base.0, scale, device)
        {
            self.load_full(&doc);
        }
    }

    /// Whether there is a picture to draw, taking the viewer's once it has
    /// loaded the file being edited.
    fn take_viewer_picture(&self, doc: &Doc) -> bool {
        let own = doc.image.borrow().is::<gdk4::Texture>();
        if own || !self.canvas.is_mapped() {
            return own;
        }
        let path = self.path();
        let shown = self
            .window
            .upgrade()
            .and_then(|window| window.imp_viewer())
            .filter(|viewer| viewer.current_path().as_ref() == Some(&path))
            .and_then(|viewer| viewer.imp().picture.paintable())
            .filter(|picture| picture.is::<gdk4::Texture>());
        match shown {
            Some(picture) => {
                doc.image.replace(picture);
                true
            }
            None => false,
        }
    }

    fn load_full(self: &Rc<Self>, doc: &Rc<Doc>) {
        let shown = doc.shown.borrow().clone();
        let request = self.request.load(Ordering::Acquire);
        let epoch = self.request.clone();
        enum Source {
            Staged(StagedBuffer),
            Disk(PathBuf),
        }
        let source = match &shown {
            Shown::Staged(id) => {
                let Some(c) = self
                    .staging
                    .borrow()
                    .as_ref()
                    .and_then(|s| s.get(id))
                    .cloned()
                else {
                    return;
                };
                Source::Staged(c.buffer)
            }
            _ => Source::Disk(doc.opened.borrow().base.clone()),
        };
        doc.full_requested.set(true);
        let (tx, rx) = async_channel::bounded(1);
        std::thread::spawn(move || {
            let image = match source {
                Source::Staged(buffer) => buffer
                    .read_bytes()
                    .and_then(|bytes| crate::edit::format::decode(&bytes))
                    .ok(),
                Source::Disk(path) => crate::export::decode_oriented(&path).ok(),
            };
            if let Some(image) = image {
                let _ = tx.send_blocking(preview(image, u32::MAX));
            }
        });
        let (weak, canvas) = (Rc::downgrade(doc), self.canvas.downgrade());
        glib::MainContext::default().spawn_local(async move {
            let Ok(pixels) = rx.recv().await else { return };
            if let (Some(doc), Some(canvas)) = (weak.upgrade(), canvas.upgrade()) {
                if epoch.load(Ordering::Acquire) != request || *doc.shown.borrow() != shown {
                    return;
                }
                doc.image.replace(texture(pixels));
                canvas.queue_draw();
            }
        });
    }

    /// Hold M: the picture before any of this.
    fn show_original(&self, show: bool) {
        let show = show && self.doc().is_some();
        if self.peek.replace(show) != show {
            self.panel.tag.set_visible(show);
            self.sync_inspection();
            self.canvas.queue_draw();
        }
    }

    // Saving

    fn primary(&self) -> Primary {
        if self.busy.get() {
            return Primary::Busy;
        }
        let Some(doc) = self.doc() else {
            return Primary::Nothing;
        };
        if matches!(*doc.shown.borrow(), Shown::Staged(_)) {
            return if doc.opened.borrow().refusal.is_some() {
                Primary::Copy
            } else {
                Primary::Use
            };
        }
        if !doc.differs() || doc.copied.get() == Some(doc.shape.get()) {
            return Primary::Nothing;
        }
        let opened = doc.opened.borrow();
        if opened.refusal.is_some() {
            return Primary::Copy;
        }
        if self.phone_folder().is_some() && self.is_phone(&doc) {
            return Primary::PhoneCopy;
        }
        let original = opened
            .record
            .as_ref()
            .is_some_and(|r| opened.base_hash == r.original.hash);
        if original && doc.recipe().is_identity() {
            Primary::Restore
        } else if opened.base_hash != doc.folder.borrow().0
            || matches!(*doc.shown.borrow(), Shown::Version(_))
        {
            Primary::Use
        } else {
            Primary::Save
        }
    }

    fn is_phone(&self, doc: &Doc) -> bool {
        doc.preset.get() == CropPreset::Phone && doc.shape.get().rect.is_some()
    }

    /// Where phone copies go, unless the picture is already there.
    fn phone_folder(&self) -> Option<PathBuf> {
        let folder = self
            .window
            .upgrade()?
            .app_state()
            .borrow()
            .settings
            .phone_copy_dir();
        (!self.path.borrow().starts_with(&folder)).then_some(folder)
    }

    /// The big button. `leaving` also covers a selection nobody touched.
    fn act(self: &Rc<Self>, leaving: bool) {
        if leaving && self.primary() == Primary::Nothing {
            let last = self
                .staging
                .borrow()
                .as_ref()
                .and_then(|stack| stack.candidates().iter().rev().find(|c| !c.is_disk_backed))
                .cloned();
            if let Some(c) = last {
                self.show_version(Shown::Staged(c.id));
                return;
            }
        }
        match self.primary() {
            Primary::Nothing => {
                let next = if leaving { self.pending.take() } else { None };
                if let Some(next) = next {
                    self.go(next);
                }
            }
            Primary::Busy => {}
            Primary::Save | Primary::Use | Primary::Restore => self.save_in_place(),
            Primary::PhoneCopy => self.save_phone_copy(),
            Primary::Copy => self.ask_folder(),
        }
    }

    fn save_in_place(self: &Rc<Self>) {
        let Some(doc) = self.shapeable() else { return };
        let (expected, base, refused) = {
            let opened = doc.opened.borrow();
            (
                opened.hash.clone(),
                opened.base_hash.clone(),
                opened.refusal.is_some(),
            )
        };
        if refused {
            return;
        }
        let recipe = doc.recipe();
        if let Some(c) = self.active_stage() {
            self.write("Version saved. Original kept".into(), move |vault, path| {
                vault.save_staged_bytes(
                    path,
                    &expected,
                    &c.buffer.read_bytes()?,
                    Some(&recipe),
                    &c.provenance.badge(),
                )
            });
            return;
        }
        let name = file_name(&self.path());
        let title = if self.primary() == Primary::Restore {
            format!("Original of {name} restored")
        } else if self.primary() == Primary::Use {
            format!("{name} uses this version now. Original kept")
        } else {
            format!("Saved {name}. Original kept")
        };
        self.write(title, move |vault, path| {
            vault.save(path, &expected, &base, &recipe)
        });
    }

    fn restore(self: &Rc<Self>) {
        let Some(doc) = self.editable() else { return };
        let expected = doc.opened.borrow().hash.clone();
        let title = format!("Original of {} restored", file_name(&self.path()));
        self.write(title, move |vault, path| vault.restore(path, &expected));
    }

    fn write(
        self: &Rc<Self>,
        title: String,
        work: impl FnOnce(&Vault, &Path) -> Result<Saved, SaveError> + Send + 'static,
    ) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        self.busy.set(true);
        self.sync();
        let weak = Rc::downgrade(self);
        let path = self.path();
        window.write_picture(path.clone(), work, move |window, result| {
            let edit = weak.upgrade().filter(|e| !e.closed.get());
            if let Some(edit) = &edit {
                edit.busy.set(false);
            }
            match result {
                Ok(saved) => {
                    window.saved_receipt(&title, &path, &saved);
                    if let Some(edit) = edit {
                        edit.saved(saved);
                    }
                }
                Err(error) => {
                    let receipt = Receipt::new(&format!("{}: {error}", file_name(&path)));
                    receipt.set_timeout(0);
                    window.add_receipt(receipt);
                    if let Some(edit) = edit {
                        // The edit stays as it was, to try again, on the
                        // picture as it is now.
                        edit.keep_editing();
                        if error == SaveError::Changed {
                            edit.want.replace(Shown::Folder);
                            edit.read(Duration::ZERO);
                        }
                    }
                }
            }
        });
    }

    // A version switch stays within this picture and retains its other takes.
    fn finished_destination(&self) -> Option<Next> {
        if self.staging.borrow().is_some()
            && !matches!(*self.pending.borrow(), Some(Next::Version(_)))
        {
            return None;
        }
        self.pending.take()
    }

    /// The picture on disk is now what the canvas shows.
    fn saved(self: &Rc<Self>, saved: Saved) {
        if let Some(stack) = self.staging.borrow_mut().as_mut() {
            stack.original_kept(
                &saved.record.original.hash,
                self.vault.file(&saved.record, &saved.record.original),
            );
        }
        if let Some(c) = self
            .active_stage()
            .filter(|c| c.buffer.hash == saved.record.head.base.hash)
        {
            self.drop_stage(&c.id);
        }
        let Some(doc) = self.doc() else { return };
        let head = (
            saved.record.head.base.hash.clone(),
            saved.record.head.recipe.clone(),
        );
        doc.folder.replace(head);
        {
            let mut opened = doc.opened.borrow_mut();
            opened.hash = saved.record.head.hash.clone();
            opened.record = Some(saved.record.clone());
        }
        doc.saved.set(doc.shape.get());
        if let Some(next) = self.finished_destination() {
            if let Some(window) = self.window.upgrade() {
                window.versions_changed();
            }
            self.go(next);
            return;
        }
        if let Some(window) = self.window.upgrade() {
            window.versions_changed();
        }
        self.want.replace(Shown::Folder);
        doc.shown.replace(Shown::Folder);
        if doc.opened.borrow().base_hash != saved.record.head.base.hash {
            self.load(self.path(), Duration::ZERO);
            return;
        }
        {
            let mut opened = doc.opened.borrow_mut();
            opened.base = self.vault.file(&saved.record, &saved.record.head.base);
            opened.base_hash = saved.record.head.base.hash.clone();
            opened.recipe = saved.record.head.recipe.clone();
            opened.changed_outside = false;
        }
        let shape = Shape::from_recipe(&doc.opened.borrow().recipe, doc.base);
        doc.saved.set(shape);
        doc.by_hand.set(false);
        doc.undo.borrow_mut().clear();
        doc.redo.borrow_mut().clear();
        if shape != doc.shape.get() {
            if shape.rect.is_none() {
                doc.preset.set(CropPreset::Free);
                doc.turned.set(false);
            }
            self.apply(&doc, shape);
        }
        self.sync();
    }

    fn save_phone_copy(self: &Rc<Self>) {
        let (Some(doc), Some(folder)) = (self.editable(), self.phone_folder()) else {
            return;
        };
        let (w, h) = doc.shape.get().output(doc.base);
        let path = self.path();
        let keeps = doc.opened.borrow().refusal.is_none();
        let extension = path
            .extension()
            .filter(|_| keeps)
            .map_or("png".into(), |e| e.to_string_lossy().into_owned());
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        self.write_copy(folder.join(format!("{stem}-phone-{w}x{h}.{extension}")));
    }

    /// The library picker routes a PNG in one step.
    fn ask_folder(self: &Rc<Self>) {
        let (Some(doc), Some(window)) = (self.editable(), self.window.upgrade()) else {
            return;
        };
        let path = self.path();
        let (w, h) = doc.shape.get().output(doc.base);
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        let target = format!("{stem}-{w}x{h}.png");
        let weak = Rc::downgrade(self);
        window.prompt_folder_for(
            "Save to Folder",
            "Save",
            path.parent().map(Path::to_owned),
            move |dir| {
                if let Some(edit) = weak
                    .upgrade()
                    .filter(|e| e.editable().is_some_and(|now| Rc::ptr_eq(&now, &doc)))
                {
                    edit.write_copy(dir.join(target));
                }
            },
        );
    }

    /// Ctrl+Shift+E lets the filename choose the format.
    fn ask_copy(self: &Rc<Self>) {
        let (Some(doc), Some(window)) = (self.editable(), self.window.upgrade()) else {
            return;
        };
        let path = self.path();
        let phone = self.is_phone(&doc).then(|| self.phone_folder()).flatten();
        let folder = phone.unwrap_or_else(|| {
            let saved = window.app_state().borrow().settings.webp_export.dir.clone();
            super::export_dialog::remembered_folder(&window, saved)
        });
        let (w, h) = doc.shape.get().output(doc.base);
        let stem = path.file_stem().unwrap_or_default().to_string_lossy();
        let extension = path
            .extension()
            .map_or("png".into(), |e| e.to_string_lossy().into_owned());
        let chooser = gtk4::FileDialog::new();
        chooser.set_title("Save a copy (.png, .webp or the picture's own type)");
        chooser.set_initial_folder(Some(&gio::File::for_path(folder)));
        chooser.set_initial_name(Some(&format!("{stem}-{w}x{h}.{extension}")));
        let weak = Rc::downgrade(self);
        chooser.save(Some(&window), None::<&gio::Cancellable>, move |result| {
            let Some(edit) = weak.upgrade().filter(|e| !e.closed.get()) else {
                return;
            };
            let target = result.ok().and_then(|file| file.path());
            // The answer is about the picture it was asked for.
            let same = edit.doc().is_some_and(|now| Rc::ptr_eq(&now, &doc));
            match target {
                Some(target) if same => edit.write_copy(target),
                Some(_) => edit.say("The picture changed meanwhile, so no copy was made"),
                None if same => edit.keep_editing(),
                None => {}
            }
        });
    }

    fn write_copy(self: &Rc<Self>, target: PathBuf) {
        let (Some(doc), Some(window)) = (self.editable(), self.window.upgrade()) else {
            return;
        };
        let path = self.path();
        let format = match crate::edit::copy::format_for(&target, &path) {
            Some(format) => format,
            None => {
                self.say("Sharpr can write .png, .webp or the picture's own type");
                return;
            }
        };
        let folder = target.parent().unwrap_or(&target).to_path_buf();
        if !window.allow_file_paths([path.as_path(), folder.as_path()]) {
            return;
        }
        {
            let state = window.app_state();
            let mut state = state.borrow_mut();
            if self.is_phone(&doc) {
                state.settings.set_phone_copy_dir(&folder);
            } else {
                let mut export = state.settings.webp_export.clone();
                export.dir = Some(folder.clone());
                state.settings.set_webp_export(export);
            }
        }
        self.busy.set(true);
        self.sync();
        let disabled = window.write_exclusions();
        let shape = doc.shape.get();
        let staged = self.active_stage();
        let staged_id = staged.as_ref().map(|c| c.id.clone());
        let (base, hash) = {
            let opened = doc.opened.borrow();
            (opened.base.clone(), opened.base_hash.clone())
        };
        let recipe = doc.recipe();
        let (tx, rx) = async_channel::bounded(1);
        std::thread::spawn(move || {
            let check = || disabled.check([folder.as_path()]);
            let copy = crate::edit::copy::Copy {
                base: &base,
                hash: &hash,
                recipe: &recipe,
                format,
                target,
            };
            let result = match staged {
                Some(c) => crate::edit::copy::write_stage(&copy, &path, &c.buffer, &check),
                None => crate::edit::copy::write(&copy, &check),
            };
            let _ = tx.send_blocking(result);
        });
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            let result = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err("The copy stopped unexpectedly".into()));
            let edit = weak.upgrade().filter(|e| !e.closed.get());
            if let Some(edit) = &edit {
                edit.busy.set(false);
            }
            match result {
                Ok((output, _)) => {
                    copy_receipt(&window, &output);
                    if let Some(edit) = edit {
                        doc.copied.set(Some(shape));
                        if let Some(id) = &staged_id {
                            edit.drop_stage(id);
                        }
                        if let Some(next) = edit.finished_destination() {
                            edit.go(next);
                        } else if staged_id.is_some() {
                            edit.show_version(Shown::Folder);
                        } else {
                            edit.sync();
                        }
                    }
                }
                Err(error) => {
                    window.add_receipt(Receipt::new(&format!("No copy was made: {error}")));
                    if let Some(edit) = edit {
                        edit.keep_editing();
                    }
                }
            }
        });
    }

    // Leaving

    fn clear_stages(&self) {
        self.inspect.space.set(false);
        self.inspect.pan.set_active(false);
        self.staging.take();
        self.previews.borrow_mut().clear();
        self.inspect.mode.set(InlineCompare::Single);
    }
    fn unsaved(&self) -> bool {
        self.staging.borrow().is_some() || self.changed_by_hand()
    }
    fn changed_by_hand(&self) -> bool {
        self.doc().is_some_and(|doc| {
            doc.changed()
                && (doc.by_hand.get() || !doc.untouched.get())
                && doc.copied.get() != Some(doc.shape.get())
        })
    }

    /// Goes to `next` now, or once the user has said what to do with the
    /// changes.
    fn leave(self: &Rc<Self>, next: Next) {
        if self.busy.get() {
            self.pending.replace(Some(next));
        } else if self.changed_by_hand() || (!matches!(next, Next::Version(_)) && self.unsaved()) {
            self.pending.replace(Some(next));
            self.sync();
            self.panel.bar_save.grab_focus();
        } else {
            self.go(next);
        }
    }

    fn go(self: &Rc<Self>, next: Next) {
        self.pending.replace(None);
        match next {
            Next::Close => self.close(),
            Next::Transfer(path, moving) => {
                self.close();
                if let Some(win) = self.window.upgrade() {
                    win.prompt_transfer_to_folder(vec![path], moving);
                }
            }
            Next::Show(path) => self.show_in_strip(&path),
            Next::Version(shown) => self.show_version(shown),
            Next::Open(path, version) => {
                self.close();
                if let Some(window) = self.window.upgrade() {
                    window.edit_version(path, version);
                }
            }
            Next::Quit => {
                self.close();
                if let Some(window) = self.window.upgrade() {
                    window.close();
                }
            }
        }
    }

    fn discard(self: &Rc<Self>) {
        let Some(next) = self.pending.take() else {
            return;
        };
        if let Some(doc) = self.doc() {
            doc.shape.set(doc.saved.get());
        }
        if !matches!(next, Next::Version(_)) {
            self.clear_stages();
        }
        self.go(next);
    }

    fn keep_editing(&self) {
        self.pending.replace(None);
        self.sync();
        self.root.grab_focus();
    }

    /// Selects `path` in the strip, which loads it here too.
    fn show_in_strip(self: &Rc<Self>, path: &Path) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let strip = window.imp().filmstrip.borrow().clone();
        let index = window.app_state().borrow().library.index_of_path(path);
        if let (Some(strip), Some(index)) = (strip, index) {
            strip.set_action_selection_to_path(path);
            strip.navigate_to(index);
        }
        self.root.grab_focus();
    }

    /// The strip wants to show `path`. False keeps it on this picture.
    fn strip_selected(self: &Rc<Self>, path: &Path) -> bool {
        if self.path.borrow().as_path() == path {
            return true;
        }
        if self.busy.get() || self.unsaved() {
            self.leave(Next::Show(path.into()));
            let weak = Rc::downgrade(self);
            glib::idle_add_local_once(move || {
                let Some(edit) = weak.upgrade().filter(|e| !e.closed.get()) else {
                    return;
                };
                let Some(window) = edit.window.upgrade() else {
                    return;
                };
                let strip = window.imp().filmstrip.borrow().clone();
                let index = window
                    .app_state()
                    .borrow()
                    .library
                    .index_of_path(&edit.path());
                if let (Some(strip), Some(index)) = (strip, index) {
                    strip.with_quiet_selection(|| strip.select_index(index));
                }
            });
            return false;
        }
        if let Some(doc) = self.doc() {
            // A ratio nobody adjusted carries on to the next picture.
            let carry = doc.untouched.get() && doc.changed() && doc.shape.get().rect.is_some();
            if carry {
                self.carry_ratio(&doc);
            }
        }
        self.load(path.into(), SETTLE);
        true
    }

    fn step(self: &Rc<Self>, delta: i64) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let next = {
            let state = window.app_state();
            let state = state.borrow();
            let library = &state.library;
            library
                .index_of_path(&self.path())
                .map(|index| i64::from(index) + delta)
                .filter(|index| (0..i64::from(library.image_count())).contains(index))
                .and_then(|index| library.entry_at(index as u32))
                .map(|entry| entry.path())
        };
        if let Some(next) = next {
            self.leave(Next::Show(next));
        }
    }

    fn carry_ratio(&self, doc: &Doc) {
        self.start.set(Start {
            preset: Some(doc.preset.get()),
            frame: None,
        });
    }

    /// Ctrl+Enter: saves, then edits the next picture with the same ratio.
    fn save_and_next(self: &Rc<Self>) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let next = {
            let state = window.app_state();
            let state = state.borrow();
            let library = &state.library;
            library
                .index_of_path(&self.path())
                .and_then(|index| library.entry_at(index + 1))
                .map(|entry| entry.path())
        };
        let saves = matches!(
            self.primary(),
            Primary::Save | Primary::Use | Primary::Restore | Primary::PhoneCopy
        );
        if let Some(doc) = self.doc().filter(|_| saves) {
            if doc.shape.get().rect.is_some() && doc.preset.get() != CropPreset::Free {
                self.carry_ratio(&doc);
            }
        }
        if saves {
            self.pending.replace(next.map(Next::Show));
            self.act(false);
        } else if let Some(next) = next {
            self.leave(Next::Show(next));
        }
    }

    fn close(self: &Rc<Self>) {
        if self.closed.replace(true) {
            return;
        }
        self.clear_stages();
        self.request.fetch_add(1, Ordering::AcqRel);
        let Some(window) = self.window.upgrade() else {
            return;
        };
        if let Some(viewer) = window.imp_viewer() {
            if let Some(handler) = self.picture_notify.take() {
                viewer.imp().picture.disconnect(handler);
            }
            viewer.set_crop_open(false);
            viewer.set_edit_margin(0);
            viewer.imp().overlay.remove_overlay(&self.root);
        }
        keep_receipts_off_the_panel(&window, false);
        window.set_edit_session(None);
        window.set_mode_header(None);
        if let Some(panels) = self.panels.take() {
            window.restore_side_panels(panels);
        }
        super::crop_mode::return_focus(&window, self.opener.clone(), false);
    }

    fn say(&self, text: &str) {
        if let Some(window) = self.window.upgrade() {
            window.add_receipt(Receipt::new(text));
        }
    }

    /// Brings every control in line with the edit.
    fn sync(&self) {
        if let Some(me) = self.me.upgrade() {
            me.sync_row();
            me.sync_tools();
        }
        self.syncing.set(true);
        let panel = &self.panel;
        let path = self.path();
        let name = file_name(&path);
        panel.name.set_text(&name);
        panel.name.set_tooltip_text(path.to_str());
        let doc = self.doc();
        let primary = self.primary();
        let busy = primary == Primary::Busy;
        let painting = self.paint.borrow().is_some();
        let ready = doc.is_some() && !busy && !painting;
        panel.tools.set_sensitive(ready);
        self.sync_look(ready);
        let folder = path.parent().map(file_name).unwrap_or_default();
        let mut phone = false;
        let mut refused = None;
        let mut kept = false;
        if let Some(doc) = &doc {
            let shape = doc.shape.get();
            let dims = shape.dims(doc.base);
            let (preset, turned) = (doc.preset.get(), doc.turned.get());
            let cropping = shape.rect.is_some();
            for (each, button) in &panel.ratios {
                button.set_active(cropping && *each == preset);
                let fits = each
                    .base_ratio()
                    .is_none_or(|ratio| CropRect::fits_aspect(dims, ratio));
                button.set_sensitive(fits);
            }
            let other = cropping && preset.is_more();
            panel.more.set_label(if other {
                preset.bar_label(turned)
            } else {
                "More"
            });
            if other {
                panel.more.add_css_class("active");
            } else {
                panel.more.remove_css_class("active");
            }
            panel
                .more_action
                .set_state(&if other { preset.id() } else { "" }.to_variant());
            let to = preset
                .ratio(!turned)
                .filter(|_| cropping && preset.can_turn())
                .filter(|ratio| CropRect::fits_aspect(dims, *ratio));
            panel.turn.set_sensitive(to.is_some());
            panel.turn.set_label(match to {
                Some((a, b)) if a > b => "Landscape",
                _ => "Portrait",
            });
            panel.straighten.set_value(shape.angle);
            panel
                .degrees
                .set_text(&match format!("{:+.1}°", shape.angle).as_str() {
                    "+0.0°" | "-0.0°" => "0.0°".to_string(),
                    angle => angle.to_string(),
                });
            panel
                .reset
                .set_sensitive(shape.outline() != Shape::default());
            let (w, h) = shape.output(doc.base);
            panel.size.set_text(&format!("{w}×{h}"));
            let out = CropRect {
                x: 0,
                y: 0,
                width: w,
                height: h,
            };
            let note = cropping.then(|| resolution_note(preset, out)).flatten();
            let note = note.or_else(|| {
                (doc.baked && cropping).then(|| {
                    "Cropping trims this version. To reframe, start from Original and run the AI \
                     again."
                        .to_string()
                })
            });
            panel.size_note.set_visible(note.is_some());
            panel.size_note.set_text(note.as_deref().unwrap_or(""));
            let opened = doc.opened.borrow();
            refused = opened.refusal.clone();
            kept = opened
                .record
                .as_ref()
                .is_some_and(|r| opened.changed_outside || !r.is_original());
            phone = primary == Primary::PhoneCopy;
            panel
                .undo
                .set_sensitive(!busy && !doc.undo.borrow().is_empty());
        } else {
            panel.size.set_text("");
            panel.size_note.set_visible(false);
            panel.undo.set_sensitive(false);
        }
        let note = if let Some(failed) = self.failed.borrow().as_ref() {
            failed.clone()
        } else if let Some(why) = &refused {
            why.clone()
        } else if phone {
            let to = self.phone_folder().map(|f| file_name(&f));
            format!(
                "Adds a new file in {}. The picture in {folder} stays as it is.",
                to.unwrap_or_default()
            )
        } else if self.staged_busy.borrow().is_some() {
            "Running AI. Cancel in the receipt line.".into()
        } else if primary == Primary::Restore {
            format!("Puts the original back in {folder}.")
        } else if primary == Primary::Use {
            format!("Puts this version in {folder}. What is there now stays in the row.")
        } else if matches!(primary, Primary::Save | Primary::Busy) {
            format!("Updates the picture in {folder}. The original is kept.")
        } else if kept {
            "This picture has been edited. Its original is kept.".into()
        } else if doc.is_some() {
            "Change the shape, then save. The original is always kept.".into()
        } else {
            String::new()
        };
        panel.note.set_text(&note);
        let label = match primary {
            Primary::Nothing | Primary::Save => "Save",
            Primary::Use => "Use this version",
            Primary::Restore => "Restore original",
            Primary::PhoneCopy => "Save phone copy",
            Primary::Copy => "Save to Folder…",
            Primary::Busy if self.staged_busy.borrow().is_some() => "Running AI…",
            Primary::Busy => "Saving…",
        };
        panel.save_label.set_text(label);
        panel.bar_save_label.set_text(
            if primary == Primary::Nothing && self.staging.borrow().is_some() {
                "Show last staged"
            } else {
                label
            },
        );
        panel.save_key.set_visible(!busy);
        panel
            .save
            .set_sensitive(!matches!(primary, Primary::Nothing | Primary::Busy) && !painting);
        panel
            .save
            .update_property(&[gtk4::accessible::Property::Label(label)]);
        panel.replace.set_visible(phone);
        let changed = doc.as_ref().is_some_and(|doc| doc.changed());
        let staged = self.active_stage().is_some();
        let spare = doc.as_ref().is_some_and(|doc| {
            matches!(*doc.shown.borrow(), Shown::Version(_)) && primary == Primary::Use
        });
        panel
            .keep
            .set_visible(!phone && (changed || staged) && refused.is_none() && ready);
        panel
            .remove
            .set_visible(!busy && !painting && (staged || (!phone && !changed && spare)));
        // The big button already is this one.
        panel.copy.set_visible(primary != Primary::Copy);
        panel.copy.set_sensitive(ready);
        panel.restore.set_visible(kept);
        panel
            .restore
            .set_sensitive(ready && refused.is_none() && primary != Primary::Restore);
        let asking = self.pending.borrow().is_some() && !busy && self.unsaved();
        if asking {
            if self.staging.borrow().is_some() && self.active_stage().is_none() {
                panel.bar_label.set_text("Other staged takes are unsaved");
            } else {
                panel
                    .bar_label
                    .set_text(&format!("{name} has unsaved changes"));
            }
        }
        panel.bar.set_visible(asking);
        self.sync_inspection();
        self.syncing.set(false);
    }
}

/// The receipt line lies over the foot of the viewer, where the panel has
/// its Save button; while editing it stays over the picture.
fn keep_receipts_off_the_panel(window: &SharprWindow, editing: bool) {
    if let Some(line) = window.receipt_line() {
        let margin = line.widget().margin_end();
        line.widget().set_margin_end(if editing {
            margin + PANEL_WIDTH
        } else {
            margin - PANEL_WIDTH
        });
        line.lift(if editing { versions::ROW_HEIGHT } else { 0 });
    }
}

/// Points `opened` at the version wanted. Returns what that is, and whether
/// what an earlier crop cut off is missing from it.
fn choose_version(
    vault: &Vault,
    opened: &mut Opened,
    want: Shown,
) -> Result<(Shown, bool), SaveError> {
    let Some(record) = opened.record.clone() else {
        return Ok((Shown::Folder, false));
    };
    let folder = (opened.base_hash.clone(), opened.recipe.clone());
    match &want {
        Shown::Folder | Shown::Staged(_) => {}
        Shown::Original => {
            opened.base = vault.file(&record, &record.original);
            opened.base_hash = record.original.hash.clone();
            opened.recipe = Recipe::default();
        }
        Shown::Version(version) => {
            let found = vault.open_version(&record.id, version)?;
            (opened.base, opened.base_hash, opened.recipe) = found;
        }
    }
    let baked = record
        .shown()
        .any(|v| v.baked && v.kept().is_some_and(|k| k.hash == opened.base_hash));
    let here = (&opened.base_hash, &opened.recipe) == (&folder.0, &folder.1);
    Ok((if here { Shown::Folder } else { want }, baked))
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

fn copy_receipt(window: &SharprWindow, output: &Path) {
    let folder = output.parent().map(file_name).unwrap_or_default();
    let receipt = Receipt::new(&format!("Saved {} in {folder}", file_name(output)));
    receipt.set_timeout(8);
    let (weak, output) = (window.downgrade(), output.to_path_buf());
    receipt.add_action("Undo", Some(ReceiptKey::Undo), move || {
        if let Some(window) = weak.upgrade() {
            window.trash_paths(vec![output.clone()]);
        }
    });
    window.add_receipt(receipt);
}

impl EditSession {
    pub(crate) fn focus_question(&self) {
        if self.0.panel.bar.is_visible() {
            self.0.panel.bar_save.grab_focus();
        }
    }
    pub(crate) fn release_pan(&self) {
        if self.0.inspect.space.replace(false) {
            self.0.cursor();
        }
    }
    pub(crate) fn winner_saved(&self, path: &Path, id: &str, hash: &str) {
        let edit = &self.0;
        if edit.path() != path {
            return;
        }
        let staged = edit
            .staging
            .borrow()
            .as_ref()
            .and_then(|s| s.get(id))
            .is_some_and(|c| !c.is_disk_backed && c.buffer.hash == hash);
        if staged {
            edit.drop_stage(id);
        }
        self.reload(path);
    }
    pub(crate) fn transfer_winner(&self, path: PathBuf, moving: bool) {
        self.0.leave(Next::Transfer(path, moving));
    }
    pub(crate) fn resume_after_compare(&self, window: &SharprWindow) {
        window.set_mode_header(Some(&self.0.controls));
        self.0.root.grab_focus();
    }
    pub(crate) fn compare_expected_hash(&self, path: &Path) -> Option<String> {
        if self.path() != path {
            return None;
        }
        Some(self.0.doc()?.opened.borrow().hash.clone())
    }

    /// Answers a key; false leaves it to whatever has the focus.
    pub fn key(&self, key: gdk4::Key, modifiers: gdk4::ModifierType) -> bool {
        let edit = &self.0;
        let has = |m| modifiers.contains(m);
        let ctrl = has(gdk4::ModifierType::CONTROL_MASK);
        let shift = has(gdk4::ModifierType::SHIFT_MASK);
        let alt = has(gdk4::ModifierType::ALT_MASK);
        if has(gdk4::ModifierType::SUPER_MASK) {
            return false;
        }
        use gdk4::Key as K;
        let lower = key.to_lower();
        if ctrl {
            match lower {
                K::s if !shift && !alt => {
                    let leaving = edit.pending.borrow().is_some();
                    edit.act(leaving);
                }
                K::e if shift && !alt => edit.ask_copy(),
                K::e if !alt => edit.leave(Next::Close),
                K::z if !alt && edit.paint.borrow().is_some() => {
                    edit.paint_with(|paint| drop(paint.ops.pop()));
                }
                K::z if !alt => edit.step_back(shift),
                K::c if shift && !alt => {
                    if !edit.window.upgrade().is_some_and(|w| w.compare_selected()) {
                        edit.copy_look();
                    }
                }
                K::v if shift && !alt => edit.paste_look(),
                K::g if shift && !alt => edit.choose(CropPreset::Wide, false),
                K::g if alt && !shift => edit.choose(CropPreset::Phone, false),
                K::Return | K::KP_Enter if !alt => edit.save_and_next(),
                _ => return false,
            }
            return true;
        }
        let focus = edit
            .window
            .upgrade()
            .and_then(|window| gtk4::prelude::GtkWindowExt::focus(&window));
        if focus.as_ref().is_some_and(|f| f.is::<gtk4::Editable>()) {
            return false;
        }
        let on_scale = focus.as_ref().is_some_and(|f| f.is::<gtk4::Scale>());
        // A focused button keeps the keys that press it or move on from it.
        let on_button = focus.as_ref().is_some_and(|f| f.is::<gtk4::Button>());
        let arrow = match key {
            K::Left | K::KP_Left => Some((-1, 0)),
            K::Right | K::KP_Right => Some((1, 0)),
            K::Up | K::KP_Up => Some((0, -1)),
            K::Down | K::KP_Down => Some((0, 1)),
            _ => None,
        };
        if let Some((dx, dy)) = arrow {
            if on_scale || on_button {
                return false;
            }
            let cropping = edit.doc().is_some_and(|d| d.shape.get().rect.is_some());
            if edit.paint.borrow().is_some() {
                return true;
            }
            if cropping {
                edit.nudge(dx, dy, shift, alt);
            } else if dy != 0 && !shift && !alt {
                edit.step(i64::from(dy));
            } else if alt && dx != 0 && !shift {
                edit.step(i64::from(dx));
            }
            return true;
        }
        if alt {
            return false;
        }
        match lower {
            K::space if !on_button => {
                edit.inspect.space.set(true);
                edit.cursor();
                return true;
            }
            K::_0 | K::_1 => {
                edit.set_zoom(lower == K::_1);
                return true;
            }
            K::c if shift => {
                edit.compare_versions();
                return true;
            }
            K::m => {
                edit.show_original(true);
                return true;
            }
            _ => {}
        }
        let painting = edit.paint.borrow().is_some();
        if painting {
            match lower {
                K::Return | K::KP_Enter | K::space | K::KP_Space if on_button => return false,
                K::Escape => edit.stop_paint(),
                K::Return | K::KP_Enter => edit.run_paint(),
                K::r => edit.paint_with(|p| p.brush = paint::Brush::Box),
                K::b => edit.paint_with(|p| p.brush = paint::Brush::Brush),
                K::bracketleft => edit.paint_with(|p| p.radius = (p.radius - 8.0).max(8.0)),
                K::bracketright => edit.paint_with(|p| p.radius = (p.radius + 8.0).min(200.0)),
                _ => return false,
            }
            return true;
        }
        match lower {
            K::Escape if edit.pending.borrow().is_some() && !edit.busy.get() => edit.keep_editing(),
            K::Escape => edit.leave(Next::Close),
            K::Page_Up | K::KP_Page_Up => edit.step(-1),
            K::Page_Down | K::KP_Page_Down => edit.step(1),

            K::v => edit.next_version(shift),
            K::f => edit.choose(CropPreset::Free, true),
            K::d => edit.choose(CropPreset::Wide, true),
            K::p => edit.choose(CropPreset::Phone, true),
            K::x => edit.turn_selection(),
            K::c => edit.centre(),
            K::h => edit.flip(),
            K::bracketleft => edit.rotate(false),
            K::bracketright => edit.rotate(true),
            K::Return | K::KP_Enter | K::space | K::KP_Space if on_button => return false,
            K::Return | K::KP_Enter => {
                edit.say("Ctrl+S saves. Ctrl+Enter saves and opens the next picture");
            }
            K::Delete => edit.say("Leave Edit first to move pictures to the trash"),
            _ => return false,
        }
        true
    }

    pub fn key_released(&self, key: gdk4::Key) {
        if key == gdk4::Key::space {
            self.0.inspect.space.set(false);
            self.0.cursor();
        }
        if key.to_lower() == gdk4::Key::m {
            self.0.show_original(false);
        }
    }

    /// The strip moved to `path`; false keeps it where it was.
    pub fn strip_selected(&self, path: &Path) -> bool {
        self.0.strip_selected(path)
    }

    /// Whether the window may close now. If not, it closes by itself once
    /// the user has answered or the save is done.
    pub fn may_quit(&self) -> bool {
        let edit = &self.0;
        if edit.busy.get() || edit.unsaved() {
            edit.leave(Next::Quit);
            return false;
        }
        true
    }

    /// Reads the picture again after something else changed it, such as Undo.
    pub fn reload(&self, path: &Path) {
        let edit = &self.0;
        if edit.path.borrow().as_path() != path || edit.busy.get() || edit.closed.get() {
            return;
        }
        edit.want.replace(Shown::Folder);
        edit.read(Duration::ZERO);
    }

    pub fn choose(&self, preset: CropPreset) {
        self.0.choose(preset, false);
    }

    pub fn path(&self) -> PathBuf {
        self.0.path()
    }
}

#[cfg(test)]
impl EditSession {
    pub fn ready(&self) -> bool {
        !self.0.busy.get()
            && self.0.doc().is_some_and(|doc| {
                // Not while it is being read again.
                let now = crate::fingerprint::hash_file(&self.path());
                doc.hinted.get() && now.is_ok_and(|hash| hash == doc.opened.borrow().hash)
            })
    }

    pub fn shape(&self) -> Shape {
        self.0.doc().expect("ready").shape.get()
    }

    pub fn primary(&self) -> Primary {
        self.0.primary()
    }

    pub fn asking(&self) -> bool {
        self.0.panel.bar.is_visible()
    }

    pub fn straighten(&self, angle: f64) {
        self.0.panel.straighten.set_value(angle);
    }

    pub fn selection_on_canvas(&self) -> Option<(f64, f64, f64, f64)> {
        let doc = self.0.doc()?;
        Some(self.0.on_canvas(&doc, doc.frame()?))
    }

    pub fn drag(&self, from: (f64, f64), by: (f64, f64)) {
        self.0.drag_begin(from, false);
        self.0.drag_update(by.0, by.1);
        self.0.drag.set(None);
    }

    /// Paints from a point of the canvas, while an AI preset waits for it.
    pub fn paint_stroke(&self, from: (f64, f64), by: (f64, f64)) {
        self.0.drag_begin(from, false);
        self.0.drag_update(by.0, by.1);
        self.0.drag.set(None);
        self.0.paint_end();
    }

    pub fn add_files(&self, files: Vec<PathBuf>) {
        self.0.add_files(files);
    }

    /// Clicks the control called `name`.
    pub fn click(&self, name: &str) {
        named(self.0.root.upcast_ref(), name)
            .or_else(|| named(self.0.controls.center.upcast_ref(), name))
            .and_downcast::<gtk4::Button>()
            .unwrap_or_else(|| panic!("no button {name}"))
            .emit_clicked();
    }

    pub fn shows(&self, name: &str) -> bool {
        named(self.0.root.upcast_ref(), name).is_some_and(|w| w.is_visible() && w.is_sensitive())
    }

    pub fn check_split(&self) {
        let e = &self.0;
        assert!(e.inspect.mode.get() == InlineCompare::Split);
        let (w, h) = canvas_size(&e.canvas);
        self.drag((w / 2., h / 2.), (w / 8., 0.));
        assert!((e.inspect.split.get() - 0.625).abs() < 0.001);
        let before = e.view.get();
        e.show_original(true);
        assert_eq!(before, e.view.get());
        e.show_original(false);
    }
    pub fn check_first_pan(&self, busy: bool) {
        let e = &self.0;
        assert_eq!(e.busy.get(), busy);
        e.root.grab_focus();
        let (w, h) = canvas_size(&e.canvas);
        let at = (w / 2., h / 2.);
        assert!(self.key(gdk4::Key::_0, gdk4::ModifierType::empty()));
        e.zoom(4., at);
        let before = e.view.get().centre;
        self.drag(at, (60., 35.));
        assert_ne!(before, e.view.get().centre);
    }

    pub fn check_paint_pan(&self) {
        let e = &self.0;
        let (w, h) = canvas_size(&e.canvas);
        let at = (w / 2., h / 2.);
        e.zoom(3., at);
        assert!(e.inspect.hint.is_visible());
        let before = e.view.get();
        assert!(self.key(gdk4::Key::space, gdk4::ModifierType::empty()));
        assert_eq!(e.canvas.cursor().unwrap().name().as_deref(), Some("grab"));
        e.drag_begin(at, false);
        e.cursor();
        assert_eq!(
            e.canvas.cursor().unwrap().name().as_deref(),
            Some("grabbing")
        );
        e.drag_update(50., 20.);
        e.drag.take();
        self.key_released(gdk4::Key::space);
        assert_ne!(before.centre, e.view.get().centre);
        assert!(e.paint.borrow().as_ref().unwrap().ops.is_empty());
        self.paint_stroke(at, (40., 45.));
    }
    pub fn note(&self) -> String {
        self.0.panel.note.text().into()
    }
}
