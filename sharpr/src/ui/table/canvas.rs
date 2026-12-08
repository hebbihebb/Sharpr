//! `TableCanvas`: the sorting board as one custom widget drawing through
//! `GtkSnapshot` (canvas-design.md §7.1). The world pass draws pile plates
//! and card textures through the camera; marks that must stay sharp
//! (outlines, the lasso, labels) are drawn in screen space.
//!
//! The board, camera and texture budget live in `State`; leaving the board
//! drops it, which frees every texture and stops the decode lanes.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

use gtk4::prelude::*;
use gtk4::subclass::prelude::*;
use gtk4::{gdk, gio, glib, graphene, gsk};

use super::decode::{self, PeekPixels, Pixels};
use super::lane::{BusyProbe, Done, Job, Lane};
use crate::palette::Ink;
use crate::table::board::{Board, CardId, Direction, Hit, Item, PileId, PlannedPile, SavedLayout};
use crate::table::camera::{self, Camera};
use crate::table::geom::Rect;
use crate::table::layout::{shelf_pack, GRID_GAP, PILE_HEAD_H, PILE_PAD};
use crate::table::lod::{TextureBudget, Tier};

// Sharpr tokens (design.md), as snapshot colours.
struct CanvasPalette {
    background: Ink,
    accent: Ink,
    lasso: Ink,
    border: Ink,
    pile: Ink,
    header: Ink,
    placeholder: Ink,
    osd: Ink,
    osd_border: Ink,
    text: Ink,
    dim: Ink,
    focus: Ink,
    selection_width: f64,
    focus_width: f64,
}

const NORMAL: CanvasPalette = CanvasPalette {
    background: (28.0 / 255.0, 28.0 / 255.0, 30.0 / 255.0, 1.0),
    accent: (53.0 / 255.0, 132.0 / 255.0, 228.0 / 255.0, 1.0),
    lasso: (53.0 / 255.0, 132.0 / 255.0, 228.0 / 255.0, 0.14),
    border: (1.0, 1.0, 1.0, 0.10),
    pile: (1.0, 1.0, 1.0, 0.035),
    header: (1.0, 1.0, 1.0, 0.06),
    placeholder: (1.0, 1.0, 1.0, 0.06),
    osd: (16.0 / 255.0, 16.0 / 255.0, 18.0 / 255.0, 0.84),
    osd_border: (1.0, 1.0, 1.0, 0.08),
    text: (1.0, 1.0, 1.0, 0.92),
    dim: (1.0, 1.0, 1.0, 0.60),
    focus: (1.0, 1.0, 1.0, 0.90),
    selection_width: 2.0,
    focus_width: 1.0,
};
const HIGH_CONTRAST: CanvasPalette = CanvasPalette {
    background: (0.0, 0.0, 0.0, 1.0),
    accent: (0.49, 0.81, 1.0, 1.0),
    lasso: (0.49, 0.81, 1.0, 0.24),
    border: (0.72, 0.72, 0.72, 1.0),
    pile: (0.095, 0.095, 0.095, 1.0),
    header: (0.17, 0.17, 0.17, 1.0),
    placeholder: (0.25, 0.25, 0.25, 1.0),
    osd: (0.0, 0.0, 0.0, 1.0),
    osd_border: (1.0, 1.0, 1.0, 1.0),
    text: (1.0, 1.0, 1.0, 1.0),
    dim: (1.0, 1.0, 1.0, 1.0),
    focus: (1.0, 1.0, 1.0, 1.0),
    selection_width: 3.0,
    focus_width: 2.0,
};
const LIFT_SHADOW: Ink = (0.0, 0.0, 0.0, 0.52);
const WARNING: Ink = (240.0 / 255.0, 168.0 / 255.0, 58.0 / 255.0, 1.0);

/// Workers in the thumbnail lane (disk-cached 160 px copies, mostly I/O).
const THUMB_THREADS: usize = 3;
/// Workers in the lane for the 512 and 1600 px tiers.
const LOD_THREADS: usize = 2;
/// Uploads per frame: at most this many bytes of new textures …
const UPLOAD_BYTES_PER_FRAME: usize = 16 << 20;
/// … and at most this many large (512/1600 px) textures.
const UPLOAD_LARGE_PER_FRAME: usize = 4;
/// A press that moves less than this (screen px) is a click.
const DEADZONE: f64 = 4.0;
/// Fit leaves this margin around the board.
const FIT_MARGIN: f64 = 44.0;

/// Told the bar's new state.
pub type BarHandler = Rc<dyn Fn(BarState)>;
type PeekHandler = Rc<dyn Fn(Option<PeekHudState>)>;

pub struct PeekHudState {
    pub caption: String,
    pub zoom: f64,
    pub can_step: [bool; 2],
}

/// What the Table bar shows and dims (D58), reported after each frame
/// that changed it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BarState {
    /// Live cards on the board.
    pub cards: usize,
    /// Live cards selected.
    pub selected: usize,
    /// Live cards Compare would open (a focused pile's, or the selection).
    pub compare: usize,
    pub pile_focused: bool,
    pub pile_folded: bool,
    pub piles: usize,
    pub loose: usize,
    pub can_undo: bool,
    pub can_redo: bool,
    pub peek: bool,
}

impl BarState {
    /// Make Pile: two or more live cards, not a pile already.
    pub fn can_make_pile(&self) -> bool {
        !self.peek && !self.pile_focused && self.selected >= 2
    }

    pub fn can_compare(&self) -> bool {
        !self.peek && (2..=50).contains(&self.compare)
    }
}

pub struct CardSource {
    pub path: PathBuf,
    /// The image's upright pixel size.
    pub size: (u32, u32),
}

/// Optional cues supplied by the view or Workbench. Zero dimensions mean unknown.
#[derive(Clone, Default)]
pub struct CardMeta {
    pub resolution: (u32, u32),
    pub upscaled: bool,
    pub subfolder: Option<String>,
    pub original: Option<OriginalBadge>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OriginalBadge {
    Original,
    InWork,
}

#[derive(Clone, Copy)]
enum Failure {
    Unreadable,
    HeifLoader,
    TooLarge,
}

impl Failure {
    fn label(self) -> &'static str {
        match self {
            Self::Unreadable => "Unreadable",
            Self::HeifLoader => "Needs HEIF loader",
            Self::TooLarge => decode::TOO_LARGE,
        }
    }
}

/// What the harness reads after each frame.
#[derive(Default)]
pub struct Stats {
    pub snapshot_ms: f64,
    pub visible: usize,
    pub textured: usize,
    pub lod: Vec<LodEvent>,
    pub decode_ms: Vec<(Tier, f64)>,
    pub texture_bytes: usize,
    /// Set when Peek has drawn its full-resolution crop.
    pub peek_shown: bool,
    pub peek_zoom: f64,
    pub frames: u64,
}

pub struct LodEvent {
    pub card: CardId,
    pub from: Option<Tier>,
    pub to: Tier,
    pub ms: f64,
}

#[derive(Clone, Copy)]
struct Press {
    at: (f64, f64),
    hit: Hit,
    button: u32,
    ctrl: bool,
    shift: bool,
}

enum Drag {
    Pan(Camera),
    Minimap(Camera),
    Lasso((f64, f64)),
    Cards {
        ids: Vec<CardId>,
        last: (f64, f64),
        snap: (f64, f64),
    },
    Pile {
        pid: PileId,
        last: (f64, f64),
        snap: (f64, f64),
    },
}

struct Peek {
    path: PathBuf,
    /// Arrived paths have no guaranteed card ID. Their sequence follows
    /// the tray, including names below its visible rows.
    arrivals: Option<Rc<Vec<PathBuf>>>,
    cancelled: Arc<AtomicBool>,
    failure: Option<String>,
    /// 0 for Fit, else device pixels per image pixel.
    zoom: f64,
    shown: Option<PeekTextures>,
}

impl Drop for Peek {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

struct PeekRequest {
    path: PathBuf,
    screen: (u32, u32),
    cancelled: Arc<AtomicBool>,
    busy: Option<BusyProbe>,
    result: async_channel::Sender<Result<PeekPixels, String>>,
}

struct PeekTextures {
    image: (u32, u32),
    fit: gdk::Texture,
    crop: gdk::Texture,
    crop_size: (u32, u32),
}

type FileStamp = Option<(u64, i64)>;

struct ZoomAnim {
    anchor: (f64, f64),
    from: Camera,
    target: f64,
    start: Instant,
}

pub struct BoardSession {
    board: Board,
    meta: Vec<CardMeta>,
    camera: Camera,
    min_zoom: f64,
    needs_fit: bool,
    failures: HashMap<CardId, Failure>,
    file_stamps: HashMap<CardId, FileStamp>,
}

pub struct State {
    session: BoardSession,
    textures: TextureBudget<gdk::Texture>,
    thumbs: Lane,
    lods: Lane,
    uploads: VecDeque<Done>,
    /// Since when a card has wanted a tier it lacks, and what it had then.
    waiting: HashMap<(CardId, Tier), (Instant, Option<Tier>, u64)>,
    press: Option<Press>,
    drag: Option<Drag>,
    lasso: Option<Rect>,
    drop_target: Option<Hit>,
    peek: Option<Peek>,
    busy: Option<BusyProbe>,
    gpu_limit: u32,
    admitted: HashSet<(CardId, Tier)>,
    decoded_bytes: HashMap<(CardId, Tier), usize>,
    peek_sender: Option<(
        async_channel::Sender<PeekRequest>,
        async_channel::Receiver<PeekRequest>,
    )>,
    pointer_on_canvas: bool,
    zoom_anim: Option<ZoomAnim>,
    pointer: (f64, f64),
    draw_list: Vec<Item>,
    frame: u64,
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct TableCanvas {
        pub state: RefCell<Option<State>>,
        pub stats: Rc<RefCell<Stats>>,
        pub ticking: Cell<bool>,
        pub file_scan_generation: Cell<u64>,
        pub minimap: Cell<bool>,
        pub spike_stats: Cell<bool>,
        pub reported_zoom: Cell<u32>,
        pub zoom_label: glib::WeakRef<gtk4::Label>,
        pub compare_action: glib::WeakRef<gio::SimpleAction>,
        pub reported_compare: Cell<bool>,
        pub reported_bar: Cell<Option<super::BarState>>,
        pub bar_handler: RefCell<Option<super::BarHandler>>,
        pub peek_handler: RefCell<Option<super::PeekHandler>>,
        pub high_contrast: Cell<bool>,
        pub status: RefCell<Option<(String, Instant)>>,
        /// Counts user edits, so work started before one can tell it is stale.
        pub edits: Cell<u64>,
        pub edit_handler: RefCell<Option<Rc<dyn Fn()>>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for TableCanvas {
        const NAME: &'static str = "SharprTableCanvas";
        type Type = super::TableCanvas;
        type ParentType = gtk4::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_accessible_role(gtk4::AccessibleRole::Grid);
        }
    }

    impl ObjectImpl for TableCanvas {
        fn constructed(&self) {
            self.parent_constructed();
            let obj = self.obj();
            obj.set_hexpand(true);
            obj.set_vexpand(true);
            obj.set_focusable(true);
            obj.update_property(&[gtk4::accessible::Property::Label("Table canvas")]);
            obj.set_overflow(gtk4::Overflow::Hidden);
            super::install_controllers(&obj);
        }
    }

    impl WidgetImpl for TableCanvas {
        fn snapshot(&self, snapshot: &gtk4::Snapshot) {
            super::draw(&self.obj(), snapshot);
        }
    }
}

glib::wrapper! {
    pub struct TableCanvas(ObjectSubclass<imp::TableCanvas>)
        @extends gtk4::Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget;
}

impl Default for TableCanvas {
    fn default() -> Self {
        glib::Object::new()
    }
}

fn color(ink: Ink) -> gdk::RGBA {
    crate::ui::look::gdk_color(ink)
}

fn grect(r: &Rect) -> graphene::Rect {
    graphene::Rect::new(r.x as f32, r.y as f32, r.w as f32, r.h as f32)
}

fn screen_anchor(r: Rect) -> gdk::Rectangle {
    gdk::Rectangle::new(
        r.x.floor() as i32,
        r.y.floor() as i32,
        r.w.ceil() as i32,
        r.h.ceil() as i32,
    )
}

fn clip_screen_rect(rect: Rect, width: f64, height: f64) -> Option<Rect> {
    let (x, y) = (rect.x.max(0.0), rect.y.max(0.0));
    let (w, h) = (rect.right().min(width) - x, rect.bottom().min(height) - y);
    (w > 0.0 && h > 0.0).then(|| Rect::new(x, y, w, h))
}

fn pile_menu_rect(head: Rect) -> Option<Rect> {
    (head.h >= 12.0 && head.w >= 48.0).then(|| Rect::new(head.right() - 26.0, head.y, 24.0, head.h))
}

fn outline(snapshot: &gtk4::Snapshot, ink: Ink, r: &Rect, width: f64) {
    crate::ui::guide_layer::outline(snapshot, ink, (r.x, r.y, r.w, r.h), width);
}

fn texture(pixels: Pixels) -> gdk::Texture {
    let stride = pixels.width as usize * 4;
    gdk::MemoryTexture::new(
        pixels.width as i32,
        pixels.height as i32,
        gdk::MemoryFormat::B8g8r8a8Premultiplied,
        &glib::Bytes::from_owned(pixels.bgra),
        stride,
    )
    .upcast()
}

impl TableCanvas {
    pub fn stats(&self) -> Rc<RefCell<Stats>> {
        self.imp().stats.clone()
    }

    /// Entry point for the accepted spike, which supplies its own fixture sizes.
    pub fn load(&self, sources: Vec<CardSource>, busy: Option<BusyProbe>) {
        self.imp().spike_stats.set(true);
        self.open(
            sources
                .into_iter()
                .map(|source| {
                    let meta = CardMeta {
                        resolution: source.size,
                        ..CardMeta::default()
                    };
                    (source.path, meta)
                })
                .collect(),
            busy,
        );
    }

    pub fn open(&self, sources: Vec<(PathBuf, CardMeta)>, busy: Option<BusyProbe>) {
        let (paths, meta): (Vec<_>, Vec<_>) = sources.into_iter().unzip();
        let sizes: Vec<_> = meta.iter().map(|m| m.resolution).collect();
        let mut board = Board::new(&sizes);
        for (id, path) in paths.into_iter().enumerate() {
            board.set_path(id as CardId, path);
        }
        self.resume(
            BoardSession {
                board,
                meta,
                camera: Camera::default(),
                min_zoom: camera::MIN_ZOOM,
                needs_fit: true,
                failures: HashMap::new(),
                file_stamps: HashMap::new(),
            },
            busy,
        );
    }

    pub fn resume(&self, session: BoardSession, busy: Option<BusyProbe>) {
        let gpu_limit = self.texture_limit();
        let thumbs = Lane::spawn(THUMB_THREADS, busy.clone(), gpu_limit);
        let lods = Lane::spawn(LOD_THREADS, busy.clone(), gpu_limit);
        for lane in [&thumbs, &lods] {
            let rx = lane.results();
            let weak = self.downgrade();
            glib::spawn_future_local(async move {
                while let Ok(done) = rx.recv().await {
                    if rx.is_closed() {
                        break;
                    }
                    let Some(canvas) = weak.upgrade() else { break };
                    canvas.arrived(done);
                }
            });
        }
        *self.imp().state.borrow_mut() = Some(State {
            session,
            textures: TextureBudget::default(),
            thumbs,
            lods,
            uploads: VecDeque::new(),
            waiting: HashMap::new(),
            press: None,
            drag: None,
            lasso: None,
            drop_target: None,
            peek: None,
            busy,
            gpu_limit,
            admitted: HashSet::new(),
            decoded_bytes: HashMap::new(),
            peek_sender: None,
            pointer_on_canvas: false,
            zoom_anim: None,
            pointer: (0.0, 0.0),
            draw_list: Vec::new(),
            frame: 0,
        });
        self.refresh_files();
        self.queue_draw();
    }

    fn texture_limit(&self) -> u32 {
        // Vulkan guarantees at least 4096 px for 2D textures. Keep the GL
        // path within the conservative 1024 px core limit. Cairo is CPU-backed.
        if self
            .native()
            .and_then(|native| native.renderer())
            .is_some_and(|renderer| renderer.type_().name().contains("GLRenderer"))
        {
            1024
        } else {
            1600
        }
    }

    pub fn suspend(&self) -> Option<BoardSession> {
        let state = self.imp().state.take()?;
        if state.peek.is_some() {
            self.report_peek();
        }
        let generation = self.imp().file_scan_generation.get();
        self.imp()
            .file_scan_generation
            .set(generation.wrapping_add(1));
        self.imp().status.take();
        let mut stats = self.imp().stats.borrow_mut();
        stats.texture_bytes = 0;
        stats.visible = 0;
        stats.textured = 0;
        drop(stats);
        self.queue_draw();
        self.trim_after_paint();
        Some(state.session)
    }

    /// Leaves the board and drops the in-memory layout as well.
    pub fn leave(&self) {
        self.suspend();
    }

    fn trim_after_paint(&self) {
        let Some(clock) = self.frame_clock() else {
            return;
        };
        let handler = Rc::new(Cell::new(None));
        let once = handler.clone();
        let id = clock.connect_after_paint(move |clock| {
            if let Some(id) = once.take() {
                clock.disconnect(id);
                let trim = || {
                    // SAFETY: glibc trims unused heap pages, after GSK has painted
                    // the cleared canvas (or its replacement in the stack).
                    #[cfg(target_env = "gnu")]
                    unsafe {
                        libc::malloc_trim(0);
                    }
                };
                glib::idle_add_local_once(trim);
                // A second trim catches worker-thread exit and Vulkan frame-ring retirement.
                glib::timeout_add_local_once(std::time::Duration::from_millis(600), trim);
            }
        });
        handler.set(Some(id));
        clock.request_phase(gdk::FrameClockPhase::PAINT);
    }

    pub fn bind_zoom_label(&self, label: &gtk4::Label) {
        self.imp().zoom_label.set(Some(label));
    }

    pub fn bind_compare_action(&self, action: &gio::SimpleAction) {
        self.imp().compare_action.set(Some(action));
    }

    fn report_compare_available(&self, available: bool) {
        if self.imp().reported_compare.replace(available) != available {
            let weak = self.imp().compare_action.clone();
            glib::idle_add_local_once(move || {
                if let Some(action) = weak.upgrade() {
                    action.set_enabled(available);
                }
            });
        }
    }

    /// Called with the bar's state whenever a frame changes it.
    pub fn set_bar_handler(&self, handler: Option<BarHandler>) {
        self.imp().bar_handler.replace(handler);
        self.imp().reported_bar.set(None);
        self.queue_draw();
    }

    /// The bar's state now, read from the board.
    pub fn bar_state(&self) -> BarState {
        let peek = self.peek_open();
        self.snapshot(|board, _| bar_state_of(board, peek))
            .unwrap_or_default()
    }

    fn report_bar(&self, state: BarState) {
        if self.imp().reported_bar.replace(Some(state)) != Some(state) {
            let weak = self.downgrade();
            glib::idle_add_local_once(move || {
                let Some(canvas) = weak.upgrade() else { return };
                // Only the newest state matters.
                let Some(state) = canvas.imp().reported_bar.get() else {
                    return;
                };
                let handler = canvas.imp().bar_handler.borrow().clone();
                if let Some(handler) = handler {
                    handler(state);
                }
            });
        }
    }

    fn report_zoom(&self, zoom: f64) {
        let percent = (zoom * 100.0).round() as u32;
        if self.imp().reported_zoom.replace(percent) != percent {
            let weak = self.imp().zoom_label.clone();
            glib::idle_add_local_once(move || {
                if let Some(label) = weak.upgrade() {
                    label.set_label(&format!("{percent}%"));
                }
            });
        }
    }

    pub fn is_loaded(&self) -> bool {
        self.imp().state.borrow().is_some()
    }

    fn viewport(&self) -> (f64, f64) {
        (f64::from(self.width()), f64::from(self.height()))
    }

    fn device_scale(&self) -> f64 {
        self.native()
            .and_then(|n| n.surface())
            .map_or(1.0, |s| s.scale())
    }

    pub fn camera(&self) -> Option<Camera> {
        self.imp().state.borrow().as_ref().map(|s| s.session.camera)
    }

    pub fn set_camera(&self, camera: Camera) {
        if let Some(state) = self.imp().state.borrow_mut().as_mut() {
            state.zoom_anim = None;
            state.session.camera = Camera {
                zoom: camera.zoom.clamp(state.session.min_zoom, camera::MAX_ZOOM),
                ..camera
            };
            state.session.needs_fit = false;
        }
        self.queue_draw();
    }

    /// The camera showing the whole board.
    pub fn fit_camera(&self) -> Option<Camera> {
        let state = self.imp().state.borrow();
        let state = state.as_ref()?;
        Some(Camera::fit(
            &state.session.board.bounds(),
            self.viewport(),
            FIT_MARGIN,
            camera::MAX_ZOOM,
        ))
    }

    pub fn fit(&self) {
        if let Some(camera) = self.fit_camera() {
            if let Some(state) = self.imp().state.borrow_mut().as_mut() {
                state.session.min_zoom = camera::min_zoom_for(camera.zoom);
            }
            self.set_camera(camera);
        }
    }

    /// Runs `f` on the board (for the harness and keyboard actions).
    pub fn with_board<R>(&self, f: impl FnOnce(&mut Board) -> R) -> Option<R> {
        let mut state = self.imp().state.borrow_mut();
        let result = state.as_mut().map(|s| f(&mut s.session.board));
        drop(state);
        self.queue_draw();
        if result.is_some() {
            self.edited();
        }
        result
    }

    /// Reads the board and camera without counting as an edit.
    pub fn snapshot<R>(&self, f: impl FnOnce(&Board, Camera) -> R) -> Option<R> {
        let state = self.imp().state.borrow();
        state
            .as_ref()
            .map(|s| f(&s.session.board, s.session.camera))
    }

    /// Called after every possible board change (Workbench persistence
    /// debounces its saves on it).
    pub fn set_edit_handler(&self, handler: Option<Rc<dyn Fn()>>) {
        self.imp().edit_handler.replace(handler);
    }

    pub fn edit_count(&self) -> u64 {
        self.imp().edits.get()
    }

    /// A deferred fit moved the camera while drawing. The camera is part of
    /// a saved layout, so persistence hears of it, but it is not a user
    /// edit: `edit_count` stays, so a layout still loading is not dropped.
    fn report_fitted(&self) {
        let weak = self.downgrade();
        glib::idle_add_local_once(move || {
            let Some(canvas) = weak.upgrade() else { return };
            let handler = canvas.imp().edit_handler.borrow().clone();
            if let Some(handler) = handler {
                handler();
            }
        });
    }

    fn edited(&self) {
        self.imp().edits.set(self.imp().edits.get().wrapping_add(1));
        let handler = self.imp().edit_handler.borrow().clone();
        if let Some(handler) = handler {
            handler();
        }
    }

    /// Updates the cues of every card, e.g. `ORIG` once the Workbench's
    /// origins have been read.
    pub fn update_meta(&self, mut f: impl FnMut(&Path, &mut CardMeta)) {
        if let Some(state) = self.imp().state.borrow_mut().as_mut() {
            let session = &mut state.session;
            for (id, meta) in session.meta.iter_mut().enumerate() {
                f(&session.board.card(id as CardId).path, meta);
            }
        }
        self.queue_draw();
    }

    /// Puts back a Workbench's saved layout and camera. Returns the cards
    /// that had no saved place, which leave the board for the Arrived tray.
    pub fn apply_saved(&self, layout: SavedLayout, camera: Camera) -> Vec<(PathBuf, CardMeta)> {
        let mut out = Vec::new();
        if let Some(state) = self.imp().state.borrow_mut().as_mut() {
            let session = &mut state.session;
            for id in session.board.apply_saved(layout) {
                state.textures.forget(id);
                state.uploads.retain(|done| done.card != id);
                out.push((
                    session.board.card(id).path.clone(),
                    session.meta[id as usize].clone(),
                ));
            }
            session.camera = Camera {
                zoom: camera.zoom.clamp(camera::MIN_ZOOM, camera::MAX_ZOOM),
                ..camera
            };
            session.min_zoom = camera::MIN_ZOOM.min(session.camera.zoom);
            session.needs_fit = false;
            state.drop_target = None;
        }
        self.queue_draw();
        out
    }

    /// Lays the board out from first-open grouping and fits it.
    pub fn apply_plan(&self, piles: &[PlannedPile], loose: &[CardId]) {
        if let Some(state) = self.imp().state.borrow_mut().as_mut() {
            state.session.board.apply_plan(piles, loose);
            state.session.needs_fit = true;
            state.drop_target = None;
        }
        self.queue_draw();
    }

    /// Auto-Group's piles from `clusters` of card ids; one layout step.
    pub fn auto_group(&self, clusters: &[Vec<CardId>]) -> usize {
        let made = self
            .with_board(|board| board.auto_group(clusters).len())
            .unwrap_or(0);
        if made > 0 {
            self.show_status(format!(
                "Auto-Group made {made} {} · Ctrl+Z to undo",
                if made == 1 { "pile" } else { "piles" }
            ));
        }
        made
    }

    /// Stores a background label score; no edit, no layout step.
    pub fn set_suggestion(
        &self,
        pile: PileId,
        scored: &[CardId],
        label: Option<String>,
        confidence: f32,
    ) -> bool {
        let set = self.imp().state.borrow_mut().as_mut().is_some_and(|state| {
            state
                .session
                .board
                .set_suggestion(pile, scored, label, confidence)
        });
        self.queue_draw();
        set
    }

    /// Folds or unfolds the focused pile (or the focused card's pile).
    pub fn toggle_fold(&self) {
        self.with_board(|board| {
            let pid = board
                .pile_focus
                .or_else(|| board.focus.and_then(|id| board.card(id).pile))?;
            let folded = board.pile(pid)?.folded;
            board.set_folded(pid, !folded);
            board.pile_focus = Some(pid);
            board.focus = None;
            Some(())
        });
    }

    /// Drops files from the Arrived tray onto the board, in a row at the
    /// middle of the view, selected. A file already on the board as a held
    /// card returns there; one already shown is skipped.
    pub fn place_arrived(&self, items: Vec<(PathBuf, CardMeta)>, as_pile: bool) -> usize {
        let (w, h) = self.viewport();
        let placed = {
            let mut guard = self.imp().state.borrow_mut();
            let Some(state) = guard.as_mut() else {
                return 0;
            };
            let session = &mut state.session;
            let items: Vec<_> = items
                .into_iter()
                .filter(|(path, _)| {
                    session
                        .board
                        .id_for(path)
                        .is_none_or(|id| !session.board.is_live(id))
                })
                .collect();
            if items.is_empty() {
                return 0;
            }
            let sizes: Vec<_> = items
                .iter()
                .map(|(path, meta)| match session.board.id_for(path) {
                    Some(id) => {
                        let r = session.board.card(id).rect;
                        (r.w, r.h)
                    }
                    None => crate::table::layout::card_size(meta.resolution.0, meta.resolution.1),
                })
                .collect();
            let center = session.camera.to_world((w / 2.0, h / 2.0));
            let width = (sizes.iter().map(|s| s.0 + GRID_GAP).sum::<f64>()).min(1400.0);
            let origin = (center.0 - width / 2.0, center.1 - 70.0);
            let spots = shelf_pack(&sizes, origin, width.max(1.0), GRID_GAP);
            let mut ids = Vec::new();
            for ((path, meta), spot) in items.into_iter().zip(spots) {
                let id = match session.board.id_for(&path) {
                    Some(id) => {
                        session.board.place(id, (spot.x, spot.y));
                        session.meta[id as usize] = CardMeta {
                            subfolder: meta
                                .subfolder
                                .or(session.meta[id as usize].subfolder.take()),
                            ..meta
                        };
                        id
                    }
                    None => {
                        let id = session
                            .board
                            .add_card(path, meta.resolution, (spot.x, spot.y));
                        session.meta.push(meta);
                        id
                    }
                };
                session.failures.remove(&id);
                session.file_stamps.remove(&id);
                ids.push(id);
            }
            session.board.pile_focus = if as_pile {
                session.board.place_arrived_as_pile(&ids)
            } else {
                None
            };
            session.board.focus = ids
                .first()
                .copied()
                .filter(|_| session.board.pile_focus.is_none());
            session.board.selection = ids.iter().copied().collect();
            ids.len()
        };
        self.queue_draw();
        self.edited();
        self.refresh_files();
        placed
    }

    /// Selects `ids` (replacing the selection) and shows a lasso
    /// rectangle while `lasso` is set (screen coordinates).
    pub fn set_lasso(&self, lasso: Option<Rect>) {
        if let Some(state) = self.imp().state.borrow_mut().as_mut() {
            state.lasso = lasso;
            if let Some(area) = lasso {
                let world = Rect::from_points(
                    state.session.camera.to_world((area.x, area.y)),
                    state.session.camera.to_world((area.right(), area.bottom())),
                );
                state.session.board.selection =
                    state.session.board.lasso(&world).into_iter().collect();
            }
        }
        self.queue_draw();
    }

    /// Starts dragging cards from screen point `at`: the selection if the
    /// card there is selected, else that card alone.
    pub fn begin_card_drag(&self, card: CardId, at: (f64, f64)) {
        if let Some(state) = self.imp().state.borrow_mut().as_mut() {
            let ids: Vec<CardId> = if state.session.board.selection.contains(&card) {
                state.session.board.selection.iter().copied().collect()
            } else {
                state.session.board.selection = [card].into_iter().collect();
                vec![card]
            };
            state.session.board.checkpoint_named(format!(
                "Move {} {}",
                ids.len(),
                if ids.len() == 1 { "card" } else { "cards" }
            ));
            state.session.board.focus = Some(card);
            state.session.board.pile_focus = None;
            state.session.board.raise(&ids);
            state.drag = Some(Drag::Cards {
                ids,
                last: state.session.camera.to_world(at),
                snap: (0.0, 0.0),
            });
        }
        self.queue_draw();
    }

    pub fn begin_pile_drag(&self, pid: PileId, at: (f64, f64)) {
        if let Some(state) = self.imp().state.borrow_mut().as_mut() {
            state.session.board.checkpoint_named("Move pile");
            state.session.board.pile_focus = Some(pid);
            state.session.board.raise_pile(pid);
            state.drag = Some(Drag::Pile {
                pid,
                last: state.session.camera.to_world(at),
                snap: (0.0, 0.0),
            });
        }
        self.queue_draw();
    }

    /// Moves the current drag to screen point `at`.
    pub fn drag_to(&self, at: (f64, f64)) {
        let lasso_from = {
            let mut guard = self.imp().state.borrow_mut();
            let Some(state) = guard.as_mut() else { return };
            let world = state.session.camera.to_world(at);
            let State {
                session,
                drag,
                press,
                drop_target,
                ..
            } = state;
            match drag {
                Some(Drag::Cards { ids, last, snap }) => {
                    let (dx, dy) = (world.0 - last.0 - snap.0, world.1 - last.1 - snap.1);
                    *last = world;
                    session.board.move_cards(ids, dx, dy);
                    let target = session.board.hit_excluding(world, ids);
                    *drop_target = (target != Hit::Empty).then_some(target);
                    *snap = (0.0, 0.0);
                    if target == Hit::Empty {
                        if let Some(rect) =
                            Rect::bounds(ids.iter().map(|&id| session.board.card(id).rect))
                        {
                            *snap = session.board.snap(rect, ids, 7.0 / session.camera.zoom);
                            session.board.move_cards(ids, snap.0, snap.1);
                        }
                    }
                    None
                }
                Some(Drag::Pile { pid, last, snap }) => {
                    let (dx, dy) = (world.0 - last.0 - snap.0, world.1 - last.1 - snap.1);
                    *last = world;
                    session.board.move_pile(*pid, dx, dy);
                    if let Some(pile) = session.board.pile(*pid).cloned() {
                        *snap = session.board.snap(
                            pile.frame,
                            &pile.members,
                            7.0 / session.camera.zoom,
                        );
                        session.board.move_pile(*pid, snap.0, snap.1);
                    }
                    None
                }
                Some(Drag::Pan(start)) => {
                    if let Some(press) = press {
                        session.camera = start.panned(at.0 - press.at.0, at.1 - press.at.1);
                    }
                    None
                }
                Some(Drag::Minimap(map)) => {
                    session.camera =
                        Camera::centered_on(map.to_world(at), session.camera.zoom, self.viewport());
                    None
                }
                Some(Drag::Lasso(origin)) => Some(*origin),
                None => None,
            }
        };
        if let Some(origin) = lasso_from {
            self.set_lasso(Some(Rect::from_points(origin, at)));
        }
        self.queue_draw();
    }

    /// Ends the current drag at screen point `at`, dropping cards there.
    pub fn end_drag(&self, at: (f64, f64)) {
        if let Some(state) = self.imp().state.borrow_mut().as_mut() {
            let world = state.session.camera.to_world(at);
            if let Some(Drag::Cards { ids, .. }) = state.drag.take() {
                let dropped = state.session.board.drop_cards(&ids, world);
                crate::bench_event!(
                    "table.drop",
                    serde_json::json!({"cards": ids.len(), "result": format!("{dropped:?}")})
                );
            }
            state.lasso = None;
            state.drop_target = None;
            state.press = None;
        }
        self.queue_draw();
        self.edited();
    }

    /// Opens Peek on `path` at `zoom` (0 for Fit, else device pixels per
    /// image pixel), decoding on a worker.
    pub fn peek(&self, path: PathBuf, zoom: f64) {
        self.open_peek(path, zoom, None);
    }

    pub fn peek_arrived(&self, path: PathBuf, arrivals: Vec<PathBuf>) {
        self.open_peek(path, 0.0, Some(Rc::new(arrivals)));
    }

    fn open_peek(&self, path: PathBuf, zoom: f64, arrivals: Option<Rc<Vec<PathBuf>>>) {
        let (width, height) = self.viewport();
        let scale = self.device_scale();
        let cancelled = Arc::new(AtomicBool::new(false));
        let (tx, rx) = async_channel::bounded(1);
        {
            let mut guard = self.imp().state.borrow_mut();
            let Some(state) = guard.as_mut() else { return };
            let limit = state.gpu_limit;
            let screen = (
                ((width * scale) as u32).clamp(1, limit),
                ((height * scale) as u32).clamp(1, limit),
            );
            state.peek = Some(Peek {
                path: path.clone(),
                arrivals,
                cancelled: cancelled.clone(),
                zoom,
                shown: None,
                failure: None,
            });
            let busy = state.busy.clone();
            let (sender, waiting) = state.peek_sender.get_or_insert_with(start_peek_worker);
            let _ = waiting.try_recv();
            let _ = sender.try_send(PeekRequest {
                path,
                screen,
                cancelled: cancelled.clone(),
                busy,
                result: tx,
            });
        }
        self.imp().stats.borrow_mut().peek_shown = false;
        let weak = self.downgrade();
        glib::spawn_future_local(async move {
            let Ok(result) = rx.recv().await else { return };
            let Some(canvas) = weak.upgrade() else { return };
            if cancelled.load(Ordering::Relaxed) {
                return;
            }
            let mut state = canvas.imp().state.borrow_mut();
            let Some(peek) = state.as_mut().and_then(|state| state.peek.as_mut()) else {
                return;
            };
            match result {
                Ok(pixels) => {
                    let crop_size = (pixels.crop.width, pixels.crop.height);
                    peek.shown = Some(PeekTextures {
                        image: pixels.image,
                        fit: texture(pixels.fit),
                        crop: texture(pixels.crop),
                        crop_size,
                    });
                }
                Err(error) => {
                    crate::bench_warn!("table.peek.fail", serde_json::json!({"error": error}));
                    peek.failure = Some(if error == decode::TOO_LARGE {
                        error
                    } else {
                        "Unreadable".into()
                    });
                }
            }
            drop(state);
            canvas.report_peek();
            canvas.queue_draw();
        });
        self.report_peek();
        self.queue_draw();
    }

    pub fn set_peek_zoom(&self, zoom: f64) {
        if let Some(peek) = self
            .imp()
            .state
            .borrow_mut()
            .as_mut()
            .and_then(|s| s.peek.as_mut())
        {
            peek.zoom = zoom;
        }
        self.report_peek();
        self.queue_draw();
    }

    pub fn close_peek(&self) {
        let closed = self
            .imp()
            .state
            .borrow_mut()
            .as_mut()
            .is_some_and(|state| state.peek.take().is_some());
        if !closed {
            return;
        }
        self.imp().stats.borrow_mut().peek_shown = false;
        self.report_peek();
        self.grab_focus();
        self.queue_draw();
    }

    pub fn remove_peek_arrivals(&self, paths: &[PathBuf]) {
        let close = {
            let mut state = self.imp().state.borrow_mut();
            let Some(peek) = state.as_mut().and_then(|state| state.peek.as_mut()) else {
                return;
            };
            let Some(arrivals) = &mut peek.arrivals else {
                return;
            };
            Rc::make_mut(arrivals).retain(|path| !paths.contains(path));
            paths.contains(&peek.path)
        };
        if close {
            self.close_peek();
        } else {
            self.report_peek();
        }
    }

    pub fn set_peek_handler(&self, handler: PeekHandler) {
        self.imp().peek_handler.replace(Some(handler));
    }

    fn report_peek(&self) {
        let Some(handler) = self.imp().peek_handler.borrow().clone() else {
            return;
        };
        let hud = {
            let guard = self.imp().state.borrow();
            guard.as_ref().and_then(|state| {
                let peek = state.peek.as_ref()?;
                let name = peek.path.file_name().unwrap_or_default().to_string_lossy();
                let detail = if let Some(shown) = &peek.shown {
                    format!("{}×{}", shown.image.0, shown.image.1)
                } else {
                    peek.failure.as_deref().unwrap_or("Decoding…").to_owned()
                };
                Some(PeekHudState {
                    caption: format!("{name} · {detail}"),
                    zoom: peek.zoom,
                    can_step: state.peek_neighbors().map(|path| path.is_some()),
                })
            })
        };
        handler(hud);
    }

    pub fn set_high_contrast(&self, enabled: bool) {
        if self.imp().high_contrast.replace(enabled) != enabled {
            self.queue_draw();
        }
    }

    pub fn peek_open(&self) -> bool {
        self.imp()
            .state
            .borrow()
            .as_ref()
            .is_some_and(|s| s.peek.is_some())
    }

    /// A decoded tier arrives: queue it for upload on the next frames.
    fn arrived(&self, done: Done) {
        {
            let mut state = self.imp().state.borrow_mut();
            let Some(state) = state.as_mut() else { return };
            let lane = if done.tier == Tier::Thumb {
                &state.thumbs
            } else {
                &state.lods
            };
            lane.finished(done.card, done.tier);
            if !state.session.board.is_live(done.card)
                || state.session.board.card(done.card).path != done.path
            {
                return;
            }
            if self.imp().spike_stats.get() {
                self.imp()
                    .stats
                    .borrow_mut()
                    .decode_ms
                    .push((done.tier, done.decode_ms));
            }
            state.session.file_stamps.insert(done.card, done.stamp);
            if let Some(size) = done.original_size {
                state.session.meta[done.card as usize].resolution = size;
                state.session.board.set_image_size(done.card, size);
            }
            if let Err(error) = &done.pixels {
                crate::bench_warn!(
                    "table.decode.fail",
                    serde_json::json!({"card": done.card, "tier": done.tier.name(), "error": error})
                );
                let failure = if error == decode::TOO_LARGE {
                    Failure::TooLarge
                } else if error.to_lowercase().contains("loader")
                    && crate::visual_search::prepare::heif_format(&done.path).is_some()
                {
                    Failure::HeifLoader
                } else {
                    Failure::Unreadable
                };
                state.session.failures.insert(done.card, failure);
                self.queue_draw();
                return;
            }
            if state.admitted.contains(&(done.card, done.tier)) {
                state.uploads.push_back(done);
            }
        }
        self.ensure_ticking();
    }

    fn ensure_ticking(&self) {
        if self.imp().ticking.replace(true) {
            return;
        }
        self.add_tick_callback(|canvas, _| {
            let more = canvas.tick();
            if !more {
                canvas.imp().ticking.set(false);
            }
            if more {
                glib::ControlFlow::Continue
            } else {
                glib::ControlFlow::Break
            }
        });
    }

    /// Per-frame work: paced uploads and the wheel-zoom animation. Returns
    /// whether more frames are needed.
    fn tick(&self) -> bool {
        let mut state = self.imp().state.borrow_mut();
        let Some(state) = state.as_mut() else {
            return false;
        };
        let mut changed = false;
        let (mut bytes, mut large) = (0usize, 0usize);
        while let Some(done) = state.uploads.front() {
            let is_large = done.tier != Tier::Thumb;
            if bytes >= UPLOAD_BYTES_PER_FRAME || (is_large && large >= UPLOAD_LARGE_PER_FRAME) {
                break;
            }
            let Some(done) = state.uploads.pop_front() else {
                break;
            };
            if !state.admitted.contains(&(done.card, done.tier)) {
                continue;
            }
            let Ok(pixels) = done.pixels else { continue };
            let size = pixels.bytes();
            state.decoded_bytes.insert((done.card, done.tier), size);
            bytes += size;
            large += usize::from(is_large);
            state
                .textures
                .insert(done.card, done.tier, texture(pixels), size);
            changed = true;
        }
        if let Some(anim) = &state.zoom_anim {
            let t = (anim.start.elapsed().as_secs_f64() / 0.110).min(1.0);
            let eased = 1.0 - (1.0 - t).powi(3);
            let zoom = anim.from.zoom * (anim.target / anim.from.zoom).powf(eased);
            state.session.camera = anim
                .from
                .zoomed_at(zoom, anim.anchor, state.session.min_zoom);
            if t >= 1.0 {
                state.zoom_anim = None;
            }
            changed = true;
        }
        let more = !state.uploads.is_empty() || state.zoom_anim.is_some();
        self.imp().stats.borrow_mut().texture_bytes = state.textures.total();
        if changed {
            self.queue_draw();
        }
        more
    }

    /// Zooms by `factor` around screen point `at`, smoothly (110 ms ease-out)
    /// unless animations are off.
    pub fn zoom_by(&self, factor: f64, at: (f64, f64)) {
        let animate = self.settings().is_gtk_enable_animations();
        if let Some(state) = self.imp().state.borrow_mut().as_mut() {
            let target = state
                .zoom_anim
                .as_ref()
                .map_or(state.session.camera.zoom, |a| a.target)
                * factor;
            let target = target.clamp(state.session.min_zoom, camera::MAX_ZOOM);
            if animate {
                state.zoom_anim = Some(ZoomAnim {
                    anchor: at,
                    from: state.session.camera,
                    target,
                    start: Instant::now(),
                });
            } else {
                state.session.camera =
                    state
                        .session
                        .camera
                        .zoomed_at(target, at, state.session.min_zoom);
            }
        }
        self.ensure_ticking();
        self.queue_draw();
    }

    fn pan_by(&self, dx: f64, dy: f64) {
        if let Some(state) = self.imp().state.borrow_mut().as_mut() {
            state.zoom_anim = None;
            state.session.camera = state.session.camera.panned(dx, dy);
        }
        self.queue_draw();
    }

    /// Moves keyboard focus to the next card or pile header, panning it into view.
    fn move_focus(&self, dir: Direction, extend: bool) {
        let (w, h) = self.viewport();
        if let Some(state) = self.imp().state.borrow_mut().as_mut() {
            let camera = &mut state.session.camera;
            let board = &mut state.session.board;
            let from = focused_item(board);
            let Some(next) =
                board.keyboard_neighbor(from, camera.to_world((w / 2.0, h / 2.0)), dir, !extend)
            else {
                return;
            };
            let Some(rect) = board.item_focus_rect(next) else {
                return;
            };
            if !extend || matches!(from, Some(Item::Pile(_))) {
                board.selection.clear();
            } else if let Some(Item::Card(id)) = from {
                board.selection.insert(id);
            }
            match next {
                Item::Card(id) => {
                    board.focus = Some(id);
                    board.pile_focus = None;
                    board.selection.insert(id);
                }
                Item::Pile(id) => {
                    board.focus = None;
                    board.pile_focus = Some(id);
                }
            }
            let r = camera.rect_to_screen(&rect);
            let (mut dx, mut dy) = (0.0, 0.0);
            if r.x < 0.0 {
                dx = -r.x + FIT_MARGIN;
            } else if r.right() > w {
                dx = w - r.right() - FIT_MARGIN;
            }
            if r.y < 0.0 {
                dy = -r.y + FIT_MARGIN;
            } else if r.bottom() > h {
                dy = h - r.bottom() - FIT_MARGIN;
            }
            *camera = camera.panned(dx, dy);
        }
        self.queue_draw();
    }

    pub fn selection(&self) -> Vec<PathBuf> {
        let guard = self.imp().state.borrow();
        let Some(state) = guard.as_ref() else {
            return Vec::new();
        };
        let board = &state.session.board;
        let ids: Vec<_> = if let Some(pile) = board.pile_focus.and_then(|id| board.pile(id)) {
            pile.members.clone()
        } else if board.selection.is_empty() {
            board.focus.into_iter().collect()
        } else {
            board.selection.iter().copied().collect()
        };
        ids.into_iter()
            .filter(|&id| board.is_live(id))
            .map(|id| board.card(id).path.clone())
            .collect()
    }

    pub fn select_paths(&self, paths: &[PathBuf], focus: Option<&Path>) {
        let paths: HashSet<&Path> = paths.iter().map(PathBuf::as_path).collect();
        self.with_board(|board| {
            board.pile_focus = None;
            board.selection = board
                .live_cards()
                .filter(|&id| paths.contains(board.card(id).path.as_path()))
                .collect();
            board.focus = focus
                .and_then(|p| board.id_for(p))
                .filter(|&id| board.is_live(id))
                .or_else(|| board.selection.first().copied());
        });
    }

    pub fn focused_pile(&self) -> Option<PileId> {
        self.imp()
            .state
            .borrow()
            .as_ref()
            .and_then(|state| state.session.board.pile_focus)
    }

    pub fn focused_menu_hit(&self) -> (Hit, gdk::Rectangle) {
        let (w, h) = self.viewport();
        let center = gdk::Rectangle::new((w / 2.0) as i32, (h / 2.0) as i32, 1, 1);
        let guard = self.imp().state.borrow();
        let Some(state) = guard.as_ref() else {
            return (Hit::Empty, center);
        };
        let board = &state.session.board;
        let Some(item) = focused_item(board) else {
            return (Hit::Empty, center);
        };
        let hit = match item {
            Item::Card(id) => Hit::Card(id),
            Item::Pile(id) => Hit::Pile(id),
        };
        let anchor = board
            .item_focus_rect(item)
            .map(|r| state.session.camera.rect_to_screen(&r))
            .and_then(|r| clip_screen_rect(r, w, h))
            .map_or(center, screen_anchor);
        (hit, anchor)
    }

    pub fn pile_menu_at(&self, at: (f64, f64)) -> Option<gdk::Rectangle> {
        let mut guard = self.imp().state.borrow_mut();
        let state = guard.as_mut()?;
        let board = &mut state.session.board;
        let camera = state.session.camera;
        let Hit::Pile(id) = board.hit(camera.to_world(at)) else {
            return None;
        };
        let head = camera.rect_to_screen(&board.item_focus_rect(Item::Pile(id))?);
        let rect = pile_menu_rect(head)?;
        let (w, h) = self.viewport();
        let visible = clip_screen_rect(rect, w, h)?;
        visible.contains(at).then(|| screen_anchor(visible))
    }

    pub fn focus_at(&self, at: (f64, f64)) -> Hit {
        self.with_board_at(at, |board, hit| {
            match hit {
                Hit::Card(id) => {
                    board.focus = Some(id);
                    board.pile_focus = None;
                    if !board.selection.contains(&id) {
                        board.selection = [id].into_iter().collect();
                    }
                }
                Hit::Pile(id) => {
                    board.pile_focus = Some(id);
                    board.focus = None;
                    board.selection = board
                        .pile(id)
                        .into_iter()
                        .flat_map(|p| p.members.iter().copied())
                        .filter(|&id| board.is_live(id))
                        .collect();
                }
                Hit::Empty => {}
            }
            hit
        })
        .unwrap_or(Hit::Empty)
    }

    fn with_board_at<R>(&self, at: (f64, f64), f: impl FnOnce(&mut Board, Hit) -> R) -> Option<R> {
        let mut state = self.imp().state.borrow_mut();
        let session = &mut state.as_mut()?.session;
        let hit = session.board.hit(session.camera.to_world(at));
        let result = f(&mut session.board, hit);
        self.queue_draw();
        Some(result)
    }

    /// Recheck the loaded paths on a root-watch notification or reentry.
    /// Never stat a path as part of a frame, even for a failed decode.
    pub fn refresh_files(&self) {
        let generation = self.imp().file_scan_generation.get().wrapping_add(1);
        self.imp().file_scan_generation.set(generation);
        let paths: Vec<_> = {
            let guard = self.imp().state.borrow();
            let Some(state) = guard.as_ref() else { return };
            let board = &state.session.board;
            board
                .live_cards()
                .map(|id| (id, board.card(id).path.clone()))
                .collect()
        };
        let weak = self.downgrade();
        let (tx, rx) = async_channel::bounded(1);
        let _ = std::thread::Builder::new()
            .name("table-file-stamps".into())
            .spawn(move || {
                let mut changed = Vec::with_capacity(paths.len());
                for (id, path) in paths {
                    let stamp = super::lane::file_stamp(&path);
                    changed.push((id, path, stamp));
                }
                let _ = tx.send_blocking(changed);
            });
        glib::spawn_future_local(async move {
            let Ok(stamps) = rx.recv().await else { return };
            let Some(canvas) = weak.upgrade() else { return };
            if canvas.imp().file_scan_generation.get() != generation {
                return;
            }
            let mut removed = false;
            if let Some(state) = canvas.imp().state.borrow_mut().as_mut() {
                for (id, path, stamp) in stamps {
                    if state.session.board.card(id).path != path || !state.session.board.is_live(id)
                    {
                        continue;
                    }
                    if stamp.is_none() {
                        state.session.set_live(&path, false);
                        removed = true;
                    }
                    if state
                        .session
                        .file_stamps
                        .insert(id, stamp)
                        .is_some_and(|old| old != stamp)
                    {
                        state.session.failures.remove(&id);
                        state.textures.forget(id);
                        state.uploads.retain(|done| done.card != id);
                    }
                }
            }
            if removed {
                canvas.refresh_board_peek();
            }
            canvas.queue_draw();
        });
    }

    #[cfg(test)]
    pub fn peek_ready(&self) -> bool {
        self.imp()
            .state
            .borrow()
            .as_ref()
            .and_then(|state| state.peek.as_ref())
            .is_some_and(|peek| peek.shown.is_some())
    }

    pub fn meta_of(&self, path: &Path) -> Option<CardMeta> {
        let state = self.imp().state.borrow();
        let session = &state.as_ref()?.session;
        let id = session.board.id_for(path)?;
        session.meta.get(id as usize).cloned()
    }

    #[cfg(test)]
    pub fn status_text(&self) -> Option<String> {
        self.imp()
            .status
            .borrow()
            .as_ref()
            .map(|(text, _)| text.clone())
    }

    pub fn rename_path(&self, old: &Path, new: PathBuf) {
        if let Some(state) = self.imp().state.borrow_mut().as_mut() {
            if let Some(id) = state.session.rename_path(old, new) {
                state.textures.forget(id);
                state.uploads.retain(|done| done.card != id);
            }
        }
        self.refresh_board_peek();
        self.queue_draw();
    }

    pub fn set_live(&self, path: &Path, live: bool) {
        if let Some(state) = self.imp().state.borrow_mut().as_mut() {
            if let Some(id) = state.session.set_live(path, live) {
                state.textures.forget(id);
                state.uploads.retain(|done| done.card != id);
            }
        }
        self.refresh_board_peek();
        self.queue_draw();
    }

    fn refresh_board_peek(&self) {
        let live = {
            let guard = self.imp().state.borrow();
            guard.as_ref().and_then(|state| {
                let peek = state.peek.as_ref().filter(|peek| peek.arrivals.is_none())?;
                let board = &state.session.board;
                Some(board.id_for(&peek.path).is_some_and(|id| board.is_live(id)))
            })
        };
        match live {
            Some(false) => self.close_peek(),
            Some(true) => self.report_peek(),
            None => {}
        }
    }

    pub fn add_copy(&self, source: &Path, path: PathBuf, size: (u32, u32)) {
        if let Some(state) = self.imp().state.borrow_mut().as_mut() {
            state.session.add_copy(source, path, size);
        }
        self.queue_draw();
    }

    pub fn set_minimap(&self, show: bool) {
        self.imp().minimap.set(show);
        self.queue_draw();
    }

    pub fn fit_pile(&self, pile: PileId) {
        if let Some(Some(rect)) = self.snapshot(|board, _| board.pile(pile).map(|p| p.frame)) {
            self.set_camera(Camera::fit(
                &rect,
                self.viewport(),
                FIT_MARGIN,
                camera::MAX_ZOOM,
            ));
        }
    }

    pub fn fit_selection(&self) {
        let bounds = self
            .snapshot(|board, _| {
                let pile = board
                    .pile_focus
                    .or_else(|| board.focus.and_then(|id| board.card(id).pile));
                pile.and_then(|pid| board.pile(pid).map(|p| p.frame))
                    .or_else(|| Rect::bounds(board.selection.iter().map(|&id| board.card(id).rect)))
            })
            .flatten();
        if let Some(rect) = bounds {
            self.set_camera(Camera::fit(
                &rect,
                self.viewport(),
                FIT_MARGIN,
                camera::MAX_ZOOM,
            ));
        }
    }

    pub fn group(&self) {
        self.with_board(|board| {
            let ids: Vec<_> = board.selection.iter().copied().collect();
            if ids.len() >= 2 && board.pile_focus.is_none() {
                board.checkpoint_named(format!("Group {} cards", ids.len()));
                board.pile_focus = board.group(&ids);
            }
        });
    }

    pub fn explode(&self) {
        self.with_board(|board| {
            let pile = board
                .pile_focus
                .or_else(|| board.focus.and_then(|id| board.card(id).pile));
            let ids: Vec<_> = match pile {
                Some(pid) => vec![pid],
                None => board.piles().iter().map(|p| p.id).collect(),
            };
            if !ids.is_empty() {
                board.checkpoint_named(if ids.len() == 1 {
                    "Explode pile".to_string()
                } else {
                    format!("Explode {} piles", ids.len())
                });
                for pid in ids {
                    board.explode(pid);
                }
                board.pile_focus = None;
            }
        });
    }

    /// Explode All Piles, as one undoable step.
    pub fn explode_all(&self) {
        self.with_board(|board| {
            let ids: Vec<_> = board.piles().iter().map(|p| p.id).collect();
            if !ids.is_empty() {
                board.checkpoint_named(format!("Explode {} piles", ids.len()));
                for pid in ids {
                    board.explode(pid);
                }
                board.pile_focus = None;
            }
        });
    }

    pub fn tidy(&self) {
        self.with_board(Board::tidy);
    }

    pub fn handle_key(&self, key: gdk::Key, modifiers: gdk::ModifierType) -> bool {
        key_pressed(self, key, modifiers)
    }

    /// Undo Layout (`redo` false) or Redo Layout.
    pub fn history(&self, redo: bool) {
        if let Some(name) = self
            .with_board(|board| if redo { board.redo() } else { board.undo() })
            .flatten()
        {
            let message = format!("{} {name}", if redo { "Redid" } else { "Undid" });
            self.show_status(message);
        }
    }

    pub fn show_status(&self, message: String) {
        let now = Instant::now();
        self.update_property(&[gtk4::accessible::Property::Description(&message)]);
        self.imp().status.replace(Some((message, now)));
        self.queue_draw();
        let weak = self.downgrade();
        glib::timeout_add_seconds_local_once(3, move || {
            if let Some(canvas) = weak.upgrade() {
                if canvas
                    .imp()
                    .status
                    .borrow()
                    .as_ref()
                    .is_some_and(|(_, time)| *time == now)
                {
                    canvas.imp().status.take();
                    canvas.queue_draw();
                }
            }
        });
    }

    pub fn step_peek(&self, forward: bool) {
        let next = (|| {
            let guard = self.imp().state.borrow();
            let state = guard.as_ref()?;
            let peek = state.peek.as_ref()?;
            let path = state.peek_neighbors()[usize::from(forward)]?;
            Some((path.to_path_buf(), peek.zoom, peek.arrivals.clone()))
        })();
        if let Some((path, zoom, arrivals)) = next {
            self.open_peek(path, zoom, arrivals);
        }
    }

    pub fn focused_path(&self) -> Option<PathBuf> {
        let state = self.imp().state.borrow();
        let state = state.as_ref()?;
        let id = state
            .session
            .board
            .focus
            .or_else(|| state.session.board.selection.iter().next().copied())
            .filter(|&id| state.session.board.is_live(id))?;
        Some(state.session.board.card(id).path.clone())
    }
}

fn focused_item(board: &Board) -> Option<Item> {
    board
        .pile_focus
        .map(Item::Pile)
        .or_else(|| board.focus.filter(|&id| board.is_shown(id)).map(Item::Card))
}

impl State {
    fn peek_neighbors(&self) -> [Option<&Path>; 2] {
        let Some(peek) = &self.peek else {
            return [None, None];
        };
        fn neighbors<'a>(
            mut paths: impl Iterator<Item = &'a Path>,
            current: &Path,
        ) -> [Option<&'a Path>; 2] {
            let mut previous = None;
            while let Some(path) = paths.next() {
                if path == current {
                    return [previous, paths.next()];
                }
                previous = Some(path);
            }
            [None, None]
        }
        if let Some(arrivals) = &peek.arrivals {
            return neighbors(arrivals.iter().map(PathBuf::as_path), &peek.path);
        }
        let board = &self.session.board;
        let Some(card) = board.id_for(&peek.path) else {
            return [None, None];
        };
        let ids: Box<dyn Iterator<Item = CardId>> =
            if let Some(pile) = board.card(card).pile.and_then(|pid| board.pile(pid)) {
                Box::new(pile.members.iter().copied())
            } else if board.selection.len() > 1 && board.selection.contains(&card) {
                Box::new(board.selection.iter().copied())
            } else {
                Box::new(board.live_cards())
            };
        neighbors(
            ids.filter(|&id| board.is_live(id))
                .map(|id| board.card(id).path.as_path()),
            &peek.path,
        )
    }
}

impl BoardSession {
    pub fn rename_path(&mut self, old: &Path, new: PathBuf) -> Option<CardId> {
        let id = self.board.rename_path(old, new)?;
        self.failures.remove(&id);
        self.file_stamps.remove(&id);
        Some(id)
    }

    /// Whether the card for `path` is live, if the board has one.
    #[cfg(test)]
    pub fn is_live_path(&self, path: &Path) -> Option<bool> {
        self.board.id_for(path).map(|id| self.board.is_live(id))
    }

    pub fn set_live(&mut self, path: &Path, live: bool) -> Option<CardId> {
        let id = self.board.set_live(path, live)?;
        self.failures.remove(&id);
        self.file_stamps.remove(&id);
        Some(id)
    }

    pub fn add_copy(&mut self, source: &Path, path: PathBuf, resolution: (u32, u32)) {
        let Some(id) = self.board.id_for(source) else {
            return;
        };
        let subfolder = self.meta[id as usize]
            .subfolder
            .clone()
            .filter(|_| path.parent() == self.board.card(id).path.parent());
        self.board.add_copy(id, path, resolution);
        self.meta.push(CardMeta {
            resolution,
            subfolder,
            ..CardMeta::default()
        });
    }
}

fn start_peek_worker() -> (
    async_channel::Sender<PeekRequest>,
    async_channel::Receiver<PeekRequest>,
) {
    let (sender, waiting) = async_channel::bounded::<PeekRequest>(1);
    let rx = waiting.clone();
    let _ = std::thread::Builder::new()
        .name("table-peek".into())
        .spawn(move || {
            super::lane::lower_priority();
            while let Ok(request) = rx.recv_blocking() {
                let cancelled = || request.cancelled.load(Ordering::Relaxed);
                while !cancelled() && request.busy.as_ref().is_some_and(|busy| busy()) {
                    std::thread::sleep(std::time::Duration::from_millis(4));
                }
                if !cancelled() {
                    let result =
                        decode::peek(&request.path, request.screen, request.screen, cancelled);
                    if !cancelled() {
                        let _ = request.result.try_send(result);
                    }
                }
            }
        });
    (sender, waiting)
}

fn minimap(viewport: Rect, bounds: Rect) -> (Rect, Camera) {
    let rect = Rect::new(
        viewport.right() - 170.0,
        viewport.bottom() - 112.0,
        158.0,
        100.0,
    );
    let mut camera = Camera::fit(&bounds, (rect.w, rect.h), 7.0, camera::MAX_ZOOM);
    camera.pan.0 += rect.x;
    camera.pan.1 += rect.y;
    (rect, camera)
}

fn draw_minimap(snapshot: &gtk4::Snapshot, state: &State, viewport: Rect, palette: &CanvasPalette) {
    let board = &state.session.board;
    let (rect, map) = minimap(viewport, board.bounds());
    snapshot.push_clip(&grect(&rect));
    snapshot.append_color(&color(palette.osd), &grect(&rect));
    for pile in board.piles() {
        if pile.members.iter().any(|&id| board.is_live(id)) {
            snapshot.append_color(
                &color(palette.border),
                &grect(&map.rect_to_screen(&pile.frame)),
            );
        }
    }
    for id in board.live_cards() {
        let ink = if board.selection.contains(&id) {
            palette.accent
        } else {
            palette.dim
        };
        snapshot.append_color(
            &color(ink),
            &grect(&map.rect_to_screen(&board.card(id).rect)),
        );
    }
    let view = state.session.camera.visible_world((viewport.w, viewport.h));
    outline(snapshot, palette.accent, &map.rect_to_screen(&view), 1.0);
    snapshot.pop();
    outline(snapshot, palette.border, &rect, 1.0);
}

fn draw(canvas: &TableCanvas, snapshot: &gtk4::Snapshot) {
    let started = Instant::now();
    let palette = if canvas.imp().high_contrast.get() {
        &HIGH_CONTRAST
    } else {
        &NORMAL
    };
    let (w, h) = canvas.viewport();
    let viewport = Rect::new(0.0, 0.0, w, h);
    snapshot.append_color(&color(palette.background), &grect(&viewport));
    let scale = canvas.device_scale();
    let mut guard = canvas.imp().state.borrow_mut();
    let Some(state) = guard.as_mut() else {
        return;
    };
    let fitted = state.session.needs_fit && w > 0.0 && h > 0.0;
    if fitted {
        state.session.camera = Camera::fit(
            &state.session.board.bounds(),
            (w, h),
            FIT_MARGIN,
            camera::MAX_ZOOM,
        );
        state.session.min_zoom = camera::min_zoom_for(state.session.camera.zoom);
        state.session.needs_fit = false;
    }
    state.frame += 1;
    state.textures.next_frame();
    let camera = state.session.camera;
    let world = camera.visible_world((w, h));
    let mut list = std::mem::take(&mut state.draw_list);
    state.session.board.visible(&world, &mut list);

    let mut candidates: Vec<(f64, CardId, Tier)> = Vec::new();
    let peek_open = state.peek.is_some();
    let mut visible = 0usize;
    let mut textured = 0usize;
    let mut lod_events = Vec::new();
    let now = Instant::now();
    let lifted: Vec<CardId> = match &state.drag {
        Some(Drag::Cards { ids, .. }) => ids.clone(),
        _ => Vec::new(),
    };
    let center = (w / 2.0, h / 2.0);

    let mut folded_wants: Vec<(f64, CardId)> = Vec::new();
    let mut draw_card = |state: &mut State, id: CardId, snapshot: &gtk4::Snapshot| {
        let card = state.session.board.card(id);
        if !state.session.board.is_live(id) {
            return;
        }
        let r = camera.rect_to_screen(&card.rect);
        if !r.intersects(&viewport) {
            return;
        }
        visible += 1;
        let wanted = Tier::wanted(r.h * scale);
        if lifted.contains(&id) {
            snapshot.append_color(&color(LIFT_SHADOW), &grect(&r.translated(5.0, 5.0)));
        }
        let best = state
            .textures
            .best(id, wanted)
            .map(|(t, tier)| (t.clone(), tier));
        match &best {
            Some((texture, _)) => {
                textured += 1;
                let magnified = r.h * scale / f64::from(texture.height().max(1));
                let filter = if magnified >= 2.0 {
                    gsk::ScalingFilter::Nearest
                } else {
                    gsk::ScalingFilter::Trilinear
                };
                let aspect = f64::from(texture.width()) / f64::from(texture.height());
                let image_w = r.w.min(r.h * aspect);
                let image_h = r.h.min(r.w / aspect);
                let image = Rect::new(
                    r.x + (r.w - image_w) / 2.0,
                    r.y + (r.h - image_h) / 2.0,
                    image_w,
                    image_h,
                );
                snapshot.append_scaled_texture(texture, filter, &grect(&image));
            }
            None => snapshot.append_color(&color(palette.placeholder), &grect(&r)),
        }
        let have = best.map(|(_, tier)| tier);
        let (cx, cy) = r.center();
        let distance = (cx - center.0).hypot(cy - center.1);
        let failure = state.session.failures.get(&id).copied();
        if !peek_open && failure.is_none() {
            candidates.push((distance, id, Tier::Thumb));
            if wanted != Tier::Thumb && have.is_some() {
                candidates.push((distance, id, wanted));
            }
        }
        let hovered = state.pointer_on_canvas && r.contains(state.pointer);
        if (r.w >= 140.0 && r.h >= 80.0) || (hovered && r.w >= 96.0 && r.h >= 54.0) {
            let meta = &state.session.meta[id as usize];
            let (iw, ih) = meta.resolution;
            let mut cues = match failure {
                Some(failure) => failure.label().to_owned(),
                None if iw > 0 && ih > 0 => format!("{iw}×{ih}"),
                None => String::new(),
            };
            if meta.upscaled && r.w >= 155.0 {
                cues.push_str(" · upscaled");
            }
            let subfolder = meta
                .subfolder
                .as_deref()
                .filter(|_| hovered || r.w >= 270.0);
            snapshot.push_clip(&grect(&r));
            if !cues.is_empty() {
                let below = iw > 0 && ih > 0 && !crate::ui::metadata_chip::reaches_4k((iw, ih));
                let at = (r.x + 4.0, r.bottom() - 21.0);
                if below {
                    snapshot.append_color(
                        &color(WARNING),
                        &grect(&Rect::new(at.0, at.1 + 5.0, 2.0, 12.0)),
                    );
                }
                osd(
                    canvas,
                    snapshot,
                    palette,
                    &cues,
                    (at.0 + if below { 4.0 } else { 0.0 }, at.1),
                );
            }
            let badge = match meta.original {
                Some(OriginalBadge::Original) => Some("ORIG"),
                Some(OriginalBadge::InWork) => Some("ORIG · In Work"),
                None => None,
            };
            match (badge, subfolder) {
                (Some(badge), Some(folder)) => osd(
                    canvas,
                    snapshot,
                    palette,
                    &format!("{badge} · {folder}"),
                    (r.x + 4.0, r.y + 3.0),
                ),
                (Some(cue), None) | (None, Some(cue)) => {
                    osd(canvas, snapshot, palette, cue, (r.x + 4.0, r.y + 3.0))
                }
                (None, None) => {}
            }
            snapshot.pop();
        }
        if !canvas.imp().spike_stats.get() {
            // Timing records belong to the spike only.
        } else if have == Some(wanted) {
            if let Some((since, from, _)) = state.waiting.remove(&(id, wanted)) {
                if from.is_some_and(|from| from < wanted) || wanted == Tier::Thumb {
                    lod_events.push(LodEvent {
                        card: id,
                        from,
                        to: wanted,
                        ms: now.duration_since(since).as_secs_f64() * 1000.0,
                    });
                }
            }
        } else {
            let frame = state.frame;
            state
                .waiting
                .entry((id, wanted))
                .and_modify(|e| e.2 = frame)
                .or_insert((now, have, frame));
        }
        if state.session.board.selection.contains(&id) {
            outline(
                snapshot,
                palette.accent,
                &r.inflated(1.0),
                palette.selection_width,
            );
        }
        if state.session.board.focus == Some(id) {
            outline(
                snapshot,
                palette.focus,
                &r.inflated(4.0),
                palette.focus_width,
            );
        }
        if state.drop_target == Some(Hit::Card(id)) {
            outline(snapshot, palette.accent, &r.inflated(4.0), 2.0);
        }
    };

    for item in &list {
        match *item {
            Item::Card(id) => draw_card(state, id, snapshot),
            Item::Pile(pid) => {
                let Some(pile) = state.session.board.pile(pid) else {
                    continue;
                };
                let frame = camera.rect_to_screen(&pile.frame);
                let members = pile.members.clone();
                let folded = pile.folded;
                let heading = pile.display_title();
                snapshot.append_color(&color(palette.pile), &grect(&frame));
                let head = Rect::new(frame.x, frame.y, frame.w, PILE_HEAD_H * camera.zoom);
                snapshot.append_color(&color(palette.header), &grect(&head));
                let focused = state.session.board.pile_focus == Some(pid);
                let targeted = state.drop_target == Some(Hit::Pile(pid))
                    || members
                        .iter()
                        .any(|m| state.drop_target == Some(Hit::Card(*m)));
                if targeted {
                    outline(snapshot, palette.accent, &frame, palette.selection_width);
                } else if focused {
                    outline(snapshot, palette.focus, &frame, palette.focus_width);
                } else {
                    outline(snapshot, palette.border, &frame, 1.0);
                }
                if head.h >= 12.0 && head.intersects(&viewport) {
                    let count = members
                        .iter()
                        .filter(|&&id| state.session.board.is_live(id))
                        .count();
                    let glyph = if folded { "▸" } else { "▾" };
                    let title = match &heading {
                        Some(heading) => format!("{glyph} {heading} · {count}"),
                        None => format!("{glyph} · {count}"),
                    };
                    let menu = pile_menu_rect(head).filter(|_| {
                        focused || (state.pointer_on_canvas && head.contains(state.pointer))
                    });
                    let mut title_region = head;
                    if let Some(menu) = menu {
                        title_region.w = menu.x - head.x;
                        let (x, y) = menu.center();
                        for dx in [-5.0, 0.0, 5.0] {
                            snapshot.append_color(
                                &color(palette.text),
                                &grect(&Rect::new(x.floor() + dx - 1.0, y.floor() - 1.0, 2.0, 2.0)),
                            );
                        }
                    }
                    snapshot.push_clip(&grect(&title_region));
                    label(
                        canvas,
                        snapshot,
                        &title,
                        (head.x + 10.0, head.y + (head.h - 14.0) / 2.0),
                        palette.dim,
                    );
                    snapshot.pop();
                }
                if folded {
                    // A small stack: plates, the top one with the first
                    // card's thumbnail once it is decoded.
                    let z = camera.zoom;
                    let top = members
                        .iter()
                        .copied()
                        .find(|&id| state.session.board.is_live(id));
                    let plate = |i: f64| {
                        Rect::new(
                            frame.x + (PILE_PAD + 12.0 - 6.0 * i) * z,
                            head.bottom() + (12.0 + 6.0 * i) * z,
                            150.0 * z,
                            64.0 * z,
                        )
                    };
                    for i in (1..3).rev() {
                        let r = plate(f64::from(i));
                        snapshot.append_color(&color(palette.header), &grect(&r));
                        outline(snapshot, palette.border, &r, 1.0);
                    }
                    let r = plate(0.0);
                    let thumb = top.and_then(|id| {
                        state
                            .textures
                            .best(id, Tier::Thumb)
                            .map(|(texture, _)| texture.clone())
                    });
                    match thumb {
                        Some(texture) => {
                            snapshot.push_clip(&grect(&r));
                            let aspect =
                                f64::from(texture.width()) / f64::from(texture.height().max(1));
                            let cover = if r.w / r.h > aspect {
                                Rect::new(r.x, r.y - (r.w / aspect - r.h) / 2.0, r.w, r.w / aspect)
                            } else {
                                Rect::new(r.x - (r.h * aspect - r.w) / 2.0, r.y, r.h * aspect, r.h)
                            };
                            snapshot.append_scaled_texture(
                                &texture,
                                gsk::ScalingFilter::Trilinear,
                                &grect(&cover),
                            );
                            snapshot.pop();
                        }
                        None => snapshot.append_color(&color(palette.placeholder), &grect(&r)),
                    }
                    outline(snapshot, palette.border, &r, 1.0);
                    if let Some(id) = top.filter(|id| !state.session.failures.contains_key(id)) {
                        if !peek_open && r.intersects(&viewport) {
                            folded_wants.push((0.0, id));
                        }
                    }
                } else {
                    for id in members {
                        draw_card(state, id, snapshot);
                    }
                }
            }
        }
    }
    candidates.extend(folded_wants.into_iter().map(|(d, id)| (d, id, Tier::Thumb)));
    state.draw_list = list;
    let frame = state.frame;
    state.waiting.retain(|_, e| e.2 == frame);

    if let Some(lasso) = &state.lasso {
        snapshot.append_color(&color(palette.lasso), &grect(lasso));
        outline(snapshot, palette.accent, lasso, 1.0);
    }

    candidates.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    let estimates = candidates.into_iter().map(|(_, id, tier)| {
        let bytes = state
            .decoded_bytes
            .get(&(id, tier))
            .copied()
            .unwrap_or_else(|| {
                tier.estimated_bytes(state.session.board.card(id).image, state.gpu_limit)
            });
        (id, tier, bytes)
    });
    let admitted = state.textures.admit(estimates);
    state.admitted.clear();
    state.admitted.extend(admitted.iter().copied());
    let mut thumbs = Vec::new();
    let mut lods = Vec::new();
    for (card, tier) in admitted {
        let (jobs, cap) = if tier == Tier::Thumb {
            (&mut thumbs, 32)
        } else {
            (&mut lods, 8)
        };
        if jobs.len() < cap
            && !state.textures.contains(card, tier)
            && !state
                .uploads
                .iter()
                .any(|done| done.card == card && done.tier == tier)
            && !state.session.failures.contains_key(&card)
        {
            jobs.push(Job {
                card,
                tier,
                path: state.session.board.card(card).path.clone(),
                needs_size: state.session.meta[card as usize].resolution == (0, 0),
            });
        }
    }
    state.thumbs.want(thumbs);
    state.lods.want(lods);

    let mut peek_shown = false;
    let mut peek_zoom = 0.0;
    if let Some(peek) = &state.peek {
        snapshot.append_color(
            &color((
                palette.background.0,
                palette.background.1,
                palette.background.2,
                0.97,
            )),
            &grect(&viewport),
        );
        if let Some(shown) = &peek.shown {
            peek_zoom = peek.zoom;
            let (texture, rect, filter) = if peek.zoom <= 0.0 {
                let (iw, ih) = (f64::from(shown.fit.width()), f64::from(shown.fit.height()));
                let s = (w / iw).min(h / ih);
                let (dw, dh) = (iw * s, ih * s);
                (
                    &shown.fit,
                    Rect::new((w - dw) / 2.0, (h - dh) / 2.0, dw, dh),
                    gsk::ScalingFilter::Trilinear,
                )
            } else {
                peek_shown = true;
                // The crop is the image's centre; draw it centred at `zoom`
                // device pixels per image pixel.
                let (cw, ch) = (f64::from(shown.crop_size.0), f64::from(shown.crop_size.1));
                let (dw, dh) = (cw * peek.zoom / scale, ch * peek.zoom / scale);
                (
                    &shown.crop,
                    Rect::new((w - dw) / 2.0, (h - dh) / 2.0, dw, dh),
                    if peek.zoom >= 2.0 {
                        gsk::ScalingFilter::Nearest
                    } else {
                        gsk::ScalingFilter::Linear
                    },
                )
            };
            snapshot.push_clip(&grect(&viewport));
            snapshot.append_scaled_texture(texture, filter, &grect(&rect));
            snapshot.pop();
        }
    } else if canvas.imp().spike_stats.get() {
        osd(
            canvas,
            snapshot,
            palette,
            &format!(
                "{:.0}%  ·  {} cards  ·  {} piles",
                camera.zoom * 100.0,
                state.session.board.len(),
                state.session.board.piles().len()
            ),
            (12.0, h - 34.0),
        );
    }
    if !peek_open {
        if canvas.imp().minimap.get() {
            draw_minimap(snapshot, state, viewport, palette);
        }
        if let Some((message, _)) = canvas.imp().status.borrow().as_ref() {
            osd(canvas, snapshot, palette, message, (12.0, h - 34.0));
        } else if state.session.board.is_empty() {
            osd(
                canvas,
                snapshot,
                palette,
                "No images on the table",
                (12.0, h - 34.0),
            );
        }
    }
    let texture_bytes = state.textures.total();
    let bar = bar_state_of(&state.session.board, peek_open);
    let compare_available = bar.can_compare();
    drop(guard);

    if fitted {
        canvas.report_fitted();
    }
    canvas.report_compare_available(compare_available);
    canvas.report_bar(bar);
    if !canvas.imp().spike_stats.get() {
        canvas.report_zoom(camera.zoom);
        return;
    }
    let mut stats = canvas.imp().stats.borrow_mut();
    stats.snapshot_ms = started.elapsed().as_secs_f64() * 1000.0;
    stats.visible = visible;
    stats.textured = textured;
    stats.texture_bytes = texture_bytes;
    stats.peek_shown = peek_shown;
    stats.peek_zoom = peek_zoom;
    stats.frames += 1;
    for event in &lod_events {
        crate::bench_event!(
            "table.lod_upgrade",
            serde_json::json!({
                "card": event.card,
                "from": event.from.map(Tier::name),
                "to": event.to.name(),
                "ms": event.ms,
            })
        );
    }
    stats.lod.extend(lod_events);
}

fn label(canvas: &TableCanvas, snapshot: &gtk4::Snapshot, text: &str, at: (f64, f64), ink: Ink) {
    thread_local! {
        static FONT: pango::FontDescription = pango::FontDescription::from_string("JetBrains Mono 8.5");
    }
    let layout = canvas.create_pango_layout(Some(text));
    FONT.with(|font| layout.set_font_description(Some(font)));
    snapshot.save();
    snapshot.translate(&graphene::Point::new(at.0 as f32, at.1 as f32));
    snapshot.append_layout(&layout, &color(ink));
    snapshot.restore();
}

/// A one-line readout on the OSD surface (design.md: readout card).
fn osd(
    canvas: &TableCanvas,
    snapshot: &gtk4::Snapshot,
    palette: &CanvasPalette,
    text: &str,
    at: (f64, f64),
) {
    thread_local! {
        static FONT: pango::FontDescription = pango::FontDescription::from_string("JetBrains Mono 9");
    }
    let layout = canvas.create_pango_layout(Some(text));
    FONT.with(|font| layout.set_font_description(Some(font)));
    let (tw, th) = layout.pixel_size();
    let plate = Rect::new(at.0, at.1, f64::from(tw) + 16.0, f64::from(th) + 8.0);
    snapshot.append_color(&color(palette.osd), &grect(&plate));
    outline(snapshot, palette.osd_border, &plate.inflated(-0.5), 1.0);
    snapshot.save();
    snapshot.translate(&graphene::Point::new(
        (at.0 + 8.0) as f32,
        (at.1 + 4.0) as f32,
    ));
    snapshot.append_layout(&layout, &color(palette.text));
    snapshot.restore();
}

fn install_controllers(canvas: &TableCanvas) {
    let motion = gtk4::EventControllerMotion::new();
    {
        let weak = canvas.downgrade();
        motion.connect_motion(move |_, x, y| {
            if let Some(canvas) = weak.upgrade() {
                if let Some(state) = canvas.imp().state.borrow_mut().as_mut() {
                    state.pointer = (x, y);
                    state.pointer_on_canvas = true;
                    if !canvas.imp().spike_stats.get() {
                        canvas.queue_draw();
                    }
                }
            }
        });
    }
    {
        let weak = canvas.downgrade();
        motion.connect_leave(move |_| {
            if let Some(canvas) = weak.upgrade() {
                if let Some(state) = canvas.imp().state.borrow_mut().as_mut() {
                    state.pointer_on_canvas = false;
                    canvas.queue_draw();
                }
            }
        });
    }
    canvas.add_controller(motion);

    let scroll = gtk4::EventControllerScroll::new(
        gtk4::EventControllerScrollFlags::BOTH_AXES | gtk4::EventControllerScrollFlags::KINETIC,
    );
    {
        let weak = canvas.downgrade();
        scroll.connect_scroll(move |controller, dx, dy| {
            let Some(canvas) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let pointer = canvas
                .imp()
                .state
                .borrow()
                .as_ref()
                .map_or((0.0, 0.0), |s| s.pointer);
            let ctrl = controller
                .current_event_state()
                .contains(gdk::ModifierType::CONTROL_MASK);
            if canvas.peek_open() {
                return glib::Propagation::Stop;
            }
            // A mouse wheel zooms, as in the viewer, Compare and crop; a
            // touchpad pans, and zooms with Ctrl.
            if controller.unit() == gdk::ScrollUnit::Wheel {
                let step: f64 = if ctrl { 1.06 } else { 1.18 };
                canvas.zoom_by(step.powf(-dy), pointer);
            } else if ctrl {
                canvas.zoom_by((-dy * 0.01).exp(), pointer);
            } else {
                canvas.pan_by(-dx, -dy);
            }
            glib::Propagation::Stop
        });
    }
    canvas.add_controller(scroll);

    let pinch = gtk4::GestureZoom::new();
    {
        let weak = canvas.downgrade();
        let last = Rc::new(std::cell::Cell::new(1.0));
        let begin = last.clone();
        pinch.connect_begin(move |_, _| begin.set(1.0));
        pinch.connect_scale_changed(move |gesture, scale| {
            let Some(canvas) = weak.upgrade() else { return };
            let at = gesture.bounding_box_center().unwrap_or((0.0, 0.0));
            let factor = scale / last.get();
            last.set(scale);
            if let Some(state) = canvas.imp().state.borrow_mut().as_mut() {
                let zoom = state.session.camera.zoom * factor;
                state.session.camera =
                    state
                        .session
                        .camera
                        .zoomed_at(zoom, at, state.session.min_zoom);
            }
            canvas.queue_draw();
        });
    }
    canvas.add_controller(pinch);

    let drag = gtk4::GestureDrag::new();
    drag.set_button(0);
    {
        let weak = canvas.downgrade();
        drag.connect_drag_begin(move |gesture, x, y| {
            let Some(canvas) = weak.upgrade() else { return };
            canvas.grab_focus();
            let modifiers = gesture.current_event_state();
            let button = gesture.current_button();
            if !matches!(button, 1 | 2) || canvas.peek_open() {
                gesture.set_state(gtk4::EventSequenceState::Denied);
                return;
            }
            if let Some(state) = canvas.imp().state.borrow_mut().as_mut() {
                state.zoom_anim = None;
                if button == 1 && canvas.imp().minimap.get() {
                    let (w, h) = canvas.viewport();
                    let (region, map) =
                        minimap(Rect::new(0.0, 0.0, w, h), state.session.board.bounds());
                    if region.contains((x, y)) {
                        state.session.camera = Camera::centered_on(
                            map.to_world((x, y)),
                            state.session.camera.zoom,
                            (w, h),
                        );
                        state.press = Some(Press {
                            at: (x, y),
                            hit: Hit::Empty,
                            button,
                            ctrl: false,
                            shift: false,
                        });
                        state.drag = Some(Drag::Minimap(map));
                        canvas.queue_draw();
                        return;
                    }
                }
                let hit = state
                    .session
                    .board
                    .hit(state.session.camera.to_world((x, y)));
                state.press = Some(Press {
                    at: (x, y),
                    hit,
                    button,
                    ctrl: modifiers.contains(gdk::ModifierType::CONTROL_MASK),
                    shift: modifiers.contains(gdk::ModifierType::SHIFT_MASK),
                });
                state.drag = None;
            };
        });
    }
    {
        let weak = canvas.downgrade();
        drag.connect_drag_update(move |gesture, dx, dy| {
            let Some(canvas) = weak.upgrade() else { return };
            let Some((sx, sy)) = gesture.start_point() else {
                return;
            };
            let at = (sx + dx, sy + dy);
            let start = {
                let mut state = canvas.imp().state.borrow_mut();
                let Some(state) = state.as_mut() else { return };
                let Some(press) = state.press else { return };
                if state.drag.is_some() {
                    None
                } else if dx.hypot(dy) < DEADZONE {
                    return;
                } else {
                    Some(press)
                }
            };
            if let Some(press) = start {
                let pan =
                    press.button == 2 || press.ctrl || (press.hit == Hit::Empty && !press.shift);
                if pan {
                    if let Some(state) = canvas.imp().state.borrow_mut().as_mut() {
                        state.drag = Some(Drag::Pan(state.session.camera));
                    }
                } else if press.shift {
                    if let Some(state) = canvas.imp().state.borrow_mut().as_mut() {
                        state.drag = Some(Drag::Lasso(press.at));
                    }
                } else {
                    match press.hit {
                        Hit::Card(id) => canvas.begin_card_drag(id, press.at),
                        Hit::Pile(pid) => canvas.begin_pile_drag(pid, press.at),
                        Hit::Empty => {}
                    }
                }
            }
            canvas.drag_to(at);
        });
    }
    {
        let weak = canvas.downgrade();
        drag.connect_drag_end(move |gesture, dx, dy| {
            let Some(canvas) = weak.upgrade() else { return };
            let Some((sx, sy)) = gesture.start_point() else {
                return;
            };
            let dragged = canvas
                .imp()
                .state
                .borrow()
                .as_ref()
                .is_some_and(|s| s.drag.is_some());
            if !dragged {
                click(&canvas);
            }
            canvas.end_drag((sx + dx, sy + dy));
        });
    }
    canvas.add_controller(drag);

    let double = gtk4::GestureClick::new();
    {
        let weak = canvas.downgrade();
        double.connect_pressed(move |_, presses, x, y| {
            if presses != 2 {
                return;
            }
            let Some(canvas) = weak.upgrade() else { return };
            if canvas.peek_open() {
                return;
            }
            let hit = canvas
                .imp()
                .state
                .borrow_mut()
                .as_mut()
                .map(|s| s.session.board.hit(s.session.camera.to_world((x, y))));
            match hit {
                Some(Hit::Empty) => canvas.fit(),
                Some(Hit::Card(id)) => {
                    let path = canvas
                        .imp()
                        .state
                        .borrow()
                        .as_ref()
                        .map(|s| s.session.board.card(id).path.clone());
                    if let Some(path) = path {
                        canvas.peek(path, 0.0);
                    }
                }
                Some(Hit::Pile(pid)) => canvas.fit_pile(pid),
                _ => {}
            }
        });
    }
    canvas.add_controller(double);

    let keys = gtk4::EventControllerKey::new();
    {
        let weak = canvas.downgrade();
        keys.connect_key_pressed(move |_, key, _, modifiers| {
            let Some(canvas) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if key_pressed(&canvas, key, modifiers) {
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
    }
    canvas.add_controller(keys);
}

/// A press released without moving: select, toggle or clear, or fold a
/// pile from the toggle at the start of its header.
fn click(canvas: &TableCanvas) {
    let mut toggled = false;
    if let Some(state) = canvas.imp().state.borrow_mut().as_mut() {
        let Some(press) = state.press else { return };
        if press.button != 1 {
            return;
        }
        match press.hit {
            Hit::Card(id) => {
                if press.ctrl {
                    if !state.session.board.selection.remove(&id) {
                        state.session.board.selection.insert(id);
                    }
                } else if press.shift {
                    state.session.board.selection.insert(id);
                } else {
                    state.session.board.selection = [id].into_iter().collect();
                }
                state.session.board.focus = Some(id);
                state.session.board.pile_focus = None;
                state.session.board.raise(&[id]);
            }
            Hit::Pile(pid) => {
                let world = state.session.camera.to_world(press.at);
                let zone = (PILE_HEAD_H).max(24.0 / state.session.camera.zoom);
                let toggle = state.session.board.pile(pid).is_some_and(|pile| {
                    world.1 <= pile.frame.y + PILE_HEAD_H && world.0 <= pile.frame.x + zone
                });
                if toggle {
                    let folded = state
                        .session
                        .board
                        .pile(pid)
                        .is_some_and(|pile| pile.folded);
                    state.session.board.set_folded(pid, !folded);
                    state.session.board.pile_focus = Some(pid);
                    state.session.board.focus = None;
                    state.session.board.selection.clear();
                    toggled = true;
                } else if let Some(pile) = state.session.board.pile(pid) {
                    state.session.board.selection = pile
                        .members
                        .iter()
                        .copied()
                        .filter(|&id| state.session.board.is_live(id))
                        .collect();
                    state.session.board.pile_focus = Some(pid);
                    state.session.board.focus = None;
                }
            }
            Hit::Empty => {
                state.session.board.selection.clear();
                state.session.board.focus = None;
                state.session.board.pile_focus = None;
            }
        }
    }
    canvas.queue_draw();
    if toggled {
        canvas.edited();
    }
}

fn bar_state_of(board: &Board, peek: bool) -> BarState {
    let live = |ids: &mut dyn Iterator<Item = CardId>| ids.filter(|&id| board.is_live(id)).count();
    let selected = live(&mut board.selection.iter().copied());
    let pile = board.pile_focus.and_then(|id| board.pile(id));
    let (cards, loose) = board.live_cards().fold((0, 0), |(cards, loose), id| {
        (
            cards + 1,
            loose + usize::from(board.card(id).pile.is_none()),
        )
    });
    BarState {
        cards,
        selected,
        compare: pile.map_or(selected, |pile| live(&mut pile.members.iter().copied())),
        pile_focused: pile.is_some(),
        pile_folded: pile.is_some_and(|pile| pile.folded),
        piles: board.piles().len(),
        loose,
        can_undo: board.can_undo(),
        can_redo: board.can_redo(),
        peek,
    }
}

fn key_pressed(canvas: &TableCanvas, key: gdk::Key, modifiers: gdk::ModifierType) -> bool {
    if modifiers.intersects(gdk::ModifierType::ALT_MASK | gdk::ModifierType::SUPER_MASK) {
        return false;
    }
    let ctrl = modifiers.contains(gdk::ModifierType::CONTROL_MASK);
    let shift = modifiers.contains(gdk::ModifierType::SHIFT_MASK);
    if canvas.peek_open() {
        match key {
            gdk::Key::space | gdk::Key::Escape => canvas.close_peek(),
            gdk::Key::_0 | gdk::Key::KP_0 => canvas.set_peek_zoom(0.0),
            gdk::Key::_1 | gdk::Key::KP_1 => canvas.set_peek_zoom(1.0),
            gdk::Key::_2 | gdk::Key::KP_2 => canvas.set_peek_zoom(2.0),
            gdk::Key::_4 | gdk::Key::KP_4 => canvas.set_peek_zoom(4.0),
            gdk::Key::Left => canvas.step_peek(false),
            gdk::Key::Right => canvas.step_peek(true),
            _ => return false,
        }
        return true;
    }
    let (w, h) = canvas.viewport();
    match key {
        gdk::Key::z | gdk::Key::Z if ctrl => canvas.history(shift),
        gdk::Key::a | gdk::Key::A if ctrl => {
            canvas.with_board(|board| {
                board.pile_focus = None;
                board.selection = board.live_cards().collect();
            });
        }
        _ if ctrl => return false,
        gdk::Key::Left | gdk::Key::KP_Left => canvas.move_focus(Direction::Left, shift),
        gdk::Key::Right | gdk::Key::KP_Right => canvas.move_focus(Direction::Right, shift),
        gdk::Key::Up | gdk::Key::KP_Up => canvas.move_focus(Direction::Up, shift),
        gdk::Key::Down | gdk::Key::KP_Down => canvas.move_focus(Direction::Down, shift),
        gdk::Key::space => {
            if let Some(path) = canvas.focused_path() {
                canvas.peek(path, 0.0);
            }
        }
        gdk::Key::_0 | gdk::Key::KP_0 => canvas.fit(),
        gdk::Key::f | gdk::Key::F => canvas.fit_selection(),
        gdk::Key::t | gdk::Key::T => {
            canvas.with_board(Board::tidy);
        }
        gdk::Key::plus | gdk::Key::equal | gdk::Key::KP_Add => {
            canvas.zoom_by(1.25, (w / 2.0, h / 2.0))
        }
        gdk::Key::minus | gdk::Key::KP_Subtract => canvas.zoom_by(0.8, (w / 2.0, h / 2.0)),
        gdk::Key::c | gdk::Key::C => canvas.toggle_fold(),
        gdk::Key::g | gdk::Key::G if shift => canvas.explode(),
        gdk::Key::g | gdk::Key::G => canvas.group(),
        _ => return false,
    }
    true
}
