//! Crop Copy in the viewer at full size (`ROADMAP.md` Phase 6, D68): the image
//! fills the viewer with a selection to move and resize, in desktop (16:9),
//! phone (Galaxy S25, 19.5:9), other aspect presets, or free shape, with
//! portrait/landscape orientation turning, and saves a new copy in the chosen
//! format (PNG by default). It opens on the viewer's zoom and position (or Fit
//! for Crop for Phone), and scrolling zooms at the pointer while the selection
//! stays on the same pixels. The side panels make way while cropping; F11 makes
//! it fullscreen. Originals are only read.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;

use gtk4::prelude::*;
use gtk4::subclass::prelude::*;

use crate::export::{Corner, CropConfig, CropRect};
use crate::ui::crop_view::{self, CropView};
use crate::ui::window::SharprWindow;

/// The longest edge of a preview decoded on a worker (Compare's too); zooming
/// in past what it holds loads the full image.
pub(crate) const PREVIEW_EDGE: u32 = 2560;
/// One scroll step's zoom, as in the viewer.
pub(crate) const ZOOM_STEP: f64 = 1.1;
/// How close to a corner, in screen pixels, a drag resizes.
pub(crate) const HANDLE: f64 = 18.0;

/// How Crop Mode opens (D68): standard Crop Copy (16:9, guide, or content box)
/// or Crop for Phone (Galaxy S25 portrait 9:19.5 at Fit).
#[derive(Clone, Copy, Debug)]
pub enum CropStart {
    Copy { frame: Option<(f64, f64, f64, f64)> },
    Phone,
}

/// Aspect presets available in Crop Mode (D68).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CropPreset {
    Wide,
    Phone,
    Free,
    Laptop,
    Ultrawide,
    Photo,
    Tablet,
    Square,
}

impl CropPreset {
    pub(crate) const MORE: [Self; 5] = [
        Self::Laptop,
        Self::Ultrawide,
        Self::Photo,
        Self::Tablet,
        Self::Square,
    ];

    /// Every `(a, b)` ratio whose subject-aware slide is precomputed on the
    /// preparation worker (both orientations where distinct).
    pub(crate) const ALL_RATIOS: [(u32, u32); 13] = [
        (16, 9),
        (9, 16),
        (6, 13),
        (13, 6),
        (8, 5),
        (5, 8),
        (43, 18),
        (18, 43),
        (3, 2),
        (2, 3),
        (4, 3),
        (3, 4),
        (1, 1),
    ];

    pub fn base_ratio(self) -> Option<(u32, u32)> {
        match self {
            Self::Wide => Some((16, 9)),
            // Samsung Galaxy S25 / S25+ / S25 Ultra: 1080×2340 / 1440×3120 = exact 6:13 (9:19.5).
            Self::Phone => Some((6, 13)),
            Self::Free => None,
            // 16:10 laptop / Steam Deck.
            Self::Laptop => Some((8, 5)),
            // 21:9 ultrawide (exact for 3440×1440).
            Self::Ultrawide => Some((43, 18)),
            Self::Photo => Some((3, 2)),
            Self::Tablet => Some((4, 3)),
            Self::Square => Some((1, 1)),
        }
    }

    pub fn ratio(self, turned: bool) -> Option<(u32, u32)> {
        self.base_ratio()
            .map(|(a, b)| if turned && a != b { (b, a) } else { (a, b) })
    }

    pub fn can_turn(self) -> bool {
        !matches!(self, Self::Free | Self::Square)
    }

    pub fn is_more(self) -> bool {
        matches!(
            self,
            Self::Laptop | Self::Ultrawide | Self::Photo | Self::Tablet | Self::Square
        )
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Wide => "wide",
            Self::Phone => "phone",
            Self::Free => "free",
            Self::Laptop => "laptop",
            Self::Ultrawide => "ultrawide",
            Self::Photo => "photo",
            Self::Tablet => "tablet",
            Self::Square => "square",
        }
    }

    pub(crate) fn from_more_id(id: &str) -> Option<Self> {
        match id {
            "laptop" => Some(Self::Laptop),
            "ultrawide" => Some(Self::Ultrawide),
            "photo" => Some(Self::Photo),
            "tablet" => Some(Self::Tablet),
            "square" => Some(Self::Square),
            _ => None,
        }
    }

    pub(crate) fn bar_label(self, turned: bool) -> &'static str {
        match (self, turned) {
            (Self::Wide, false) => "16:9",
            (Self::Wide, true) => "9:16",
            (Self::Phone, _) => "Phone",
            (Self::Free, _) => "Free",
            (Self::Laptop, false) => "16:10",
            (Self::Laptop, true) => "10:16",
            (Self::Ultrawide, false) => "21:9",
            (Self::Ultrawide, true) => "9:21",
            (Self::Photo, false) => "3:2",
            (Self::Photo, true) => "2:3",
            (Self::Tablet, false) => "4:3",
            (Self::Tablet, true) => "3:4",
            (Self::Square, _) => "1:1",
        }
    }

    pub(crate) fn menu_label(self) -> &'static str {
        match self {
            Self::Laptop => "16:10  Laptop",
            Self::Ultrawide => "21:9  Ultrawide",
            Self::Photo => "3:2  Photo",
            Self::Tablet => "4:3  Tablet",
            Self::Square => "1:1  Square",
            Self::Wide | Self::Phone | Self::Free => "",
        }
    }

    pub(crate) fn accessible_name(self, turned: bool) -> &'static str {
        match (self, turned) {
            (Self::Wide, false) => "Desktop, 16 by 9",
            (Self::Wide, true) => "Portrait, 9 by 16",
            (Self::Phone, false) => "Phone, Galaxy S25, 9 by 19.5",
            (Self::Phone, true) => "Phone landscape, Galaxy S25, 19.5 by 9",
            (Self::Free, _) => "Free shape",
            (Self::Laptop, false) => "16 by 10, Laptop",
            (Self::Laptop, true) => "10 by 16, Portrait",
            (Self::Ultrawide, false) => "21 by 9, Ultrawide",
            (Self::Ultrawide, true) => "9 by 21, Portrait",
            (Self::Photo, false) => "3 by 2, Photo",
            (Self::Photo, true) => "2 by 3, Portrait",
            (Self::Tablet, false) => "4 by 3, Tablet",
            (Self::Tablet, true) => "3 by 4, Portrait",
            (Self::Square, _) => "1 by 1, Square",
        }
    }

    fn is_landscape_now(self, turned: bool) -> Option<bool> {
        self.ratio(turned)
            .and_then(|(a, b)| (a != b).then_some(a > b))
    }
}

/// Resolution caution shown for desktop 16:9 / 9:16 (below 4K) and Phone
/// (Galaxy S25 1080×2340 when enlargement exceeds 1.25×), or `None` when crisp
/// or not applicable.
pub(crate) fn resolution_note(preset: CropPreset, rect: CropRect) -> Option<String> {
    match preset {
        CropPreset::Wide => {
            let (long, short) = (rect.width.max(rect.height), rect.width.min(rect.height));
            (long < 3840 || short < 2160).then(|| "Below 4K".to_string())
        }
        CropPreset::Phone => {
            let long = rect.width.max(rect.height).max(1);
            let short = rect.width.min(rect.height).max(1);
            let scale = (2340.0 / f64::from(long)).max(1080.0 / f64::from(short));
            (scale > 1.25).then(|| format!("Galaxy S25 will enlarge this {scale:.1}×"))
        }
        _ => None,
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Drag {
    Move(CropRect),
    Resize(Corner, CropRect),
    /// Dragging the image itself, from this view.
    Pan(CropView),
}

/// The viewer's scale (screen pixels per image pixel) and centre (fractions
/// of the image).
pub(crate) type ViewerView = (f64, (f64, f64));

struct Crop {
    source: PathBuf,
    /// The source's size and modification time when cropping started.
    stamp: (u64, i64),
    dims: (u32, u32),
    /// The selection, in image pixels, so it stays on the same pixels
    /// whatever the zoom and pan do.
    rect: Cell<CropRect>,
    preset: Cell<CropPreset>,
    turned: Cell<bool>,
    /// Whether the user has moved, resized, or explicitly centred the selection.
    touched: Cell<bool>,
    /// Detected clean content box on bordered images (D63), if any.
    content: Option<CropRect>,
    /// Initial selection from the viewer's 16:9 guide (D38), if any.
    guide_rect: Option<CropRect>,
    /// Precomputed subject-aware slide fractions per `(a, b)` ratio (D62).
    slides: Vec<((u32, u32), f64)>,
    drag: Cell<Option<Drag>>,
    view: Cell<CropView>,
    /// The viewer's view to open on. It holds, as a scale and a centre,
    /// through the canvas settling (the side panels slide away as crop
    /// opens) until the user first zooms or pans; then the view is theirs.
    opening: Cell<Option<ViewerView>>,
    /// What the canvas shows: the viewer's picture or a preview, then the
    /// full image once zooming needs it.
    image: RefCell<gdk4::Paintable>,
    full_requested: Cell<bool>,
    /// Crop mode has been left; late results are dropped.
    closed: Cell<bool>,
    /// The pointer on the canvas, where scrolling zooms.
    pointer: Cell<Option<(f64, f64)>>,
}

impl Crop {
    fn aspect(&self) -> Option<(u32, u32)> {
        self.preset.get().ratio(self.turned.get())
    }

    fn slide_for(&self, ratio: (u32, u32)) -> f64 {
        self.slides
            .iter()
            .find_map(|&(r, s)| (r == ratio).then_some(s))
            .unwrap_or(0.5)
    }

    /// Computes and applies the selection for `(preset, turned)`. Returns `false`
    /// if the image is too small for the requested ratio.
    fn apply_preset(&self, preset: CropPreset, turned: bool) -> bool {
        let turned = preset.can_turn() && turned;
        if preset == CropPreset::Free {
            self.drag.set(None);
            self.preset.set(CropPreset::Free);
            self.turned.set(false);
            return true;
        }
        let Some(ratio) = preset.ratio(turned) else {
            return false;
        };
        if !CropRect::fits_aspect(self.dims, ratio) {
            return false;
        }
        self.drag.set(None);
        self.preset.set(preset);
        self.turned.set(turned);
        let new_rect = if !self.touched.get() {
            if preset == CropPreset::Wide && !turned {
                if let Some(guide) = self.guide_rect {
                    guide
                } else {
                    CropRect::placed_in(self.dims, self.content, ratio, self.slide_for(ratio))
                }
            } else {
                CropRect::placed_in(self.dims, self.content, ratio, self.slide_for(ratio))
            }
        } else {
            CropRect::reframed_around(self.dims, self.rect.get(), ratio)
        };
        self.rect.set(new_rect);
        true
    }

    /// The view for a canvas of `size`: the viewer's view while it is held,
    /// otherwise the current one kept valid for the canvas.
    fn view(&self, size: (f64, f64)) -> CropView {
        if size.0 <= 0.0 || size.1 <= 0.0 {
            return self.view.get();
        }
        let view = match self.opening.get() {
            Some((scale, fraction)) => CropView::from_scale(scale, fraction, self.dims, size),
            None => self.view.get().clamped(self.dims, size),
        };
        self.view.set(view);
        view
    }

    /// The user zooms or pans: stop holding the viewer's view.
    fn release_opening(&self, size: (f64, f64)) {
        if self.opening.get().is_some() {
            let view = self.view(size);
            self.opening.set(None);
            self.view.set(view);
        }
    }

    /// If the current selection is completely outside the visible canvas,
    /// fall back to Fit so the user never loses the frame off-screen.
    fn ensure_selection_visible(&self, size: (f64, f64)) {
        if size.0 <= 0.0 || size.1 <= 0.0 {
            return;
        }
        let visible = intersection(self.selection(size), (0.0, 0.0, size.0, size.1));
        if visible.2 <= 0.0 || visible.3 <= 0.0 {
            self.opening.set(None);
            self.view.set(CropView::fit(self.dims));
        }
    }

    /// The selection on a canvas of `size`: x, y, width, height.
    fn selection(&self, size: (f64, f64)) -> (f64, f64, f64, f64) {
        let (ox, oy, scale) = self.view(size).placement(self.dims, size);
        let r = self.rect.get();
        (
            ox + f64::from(r.x) * scale,
            oy + f64::from(r.y) * scale,
            f64::from(r.width) * scale,
            f64::from(r.height) * scale,
        )
    }
}

fn canvas_size(canvas: &crate::ui::guide_layer::GuideLayer) -> (f64, f64) {
    (f64::from(canvas.width()), f64::from(canvas.height()))
}

/// Starts cropping `source`: reads its displayed size, content box, subject
/// slides and an optional preview on a worker (reusing the viewer's picture
/// when it shows this image), then covers the viewer.
pub fn start(window: &SharprWindow, source: PathBuf, start_mode: CropStart) {
    if !window.allow_file_paths([source.as_path()]) {
        return;
    }
    let Some(viewer) = window.imp_viewer() else {
        return;
    };
    let shown = (viewer.current_path().as_ref() == Some(&source))
        .then(|| viewer.imp().picture.paintable())
        .flatten();
    let need_preview = shown.is_none();
    // Crop Copy opens on the viewer's zoom and position (D39); Crop for Phone
    // always opens at Fit since desktop zoom does not match a phone frame.
    let viewer_view = match start_mode {
        CropStart::Copy { .. } => shown.as_ref().and_then(|_| viewer.view_state()),
        CropStart::Phone => None,
    };
    // A later request, or moving to another image, makes this one stale.
    let request = window.imp().crop_request.get().wrapping_add(1);
    window.imp().crop_request.set(request);
    window.imp().crop_preparing.set(true);
    let viewing = viewer.current_path();
    // Whatever opened Crop gets the focus back when it closes.
    let opener = gtk4::prelude::GtkWindowExt::focus(window).map(|focus| focus.downgrade());
    let (tx, rx) = async_channel::bounded(1);
    let worker_source = source.clone();
    std::thread::spawn(move || {
        // Displayed size, file stamp, optional preview, optional detected
        // content frame (D63), and subject-aware slides for all presets (D62).
        type Prepared = (
            (u32, u32),
            (u64, i64),
            Option<(u32, u32, Vec<u8>)>,
            Option<(f64, f64, f64, f64)>,
            Vec<((u32, u32), f64)>,
        );
        let result = (|| -> Result<Prepared, String> {
            let stamp = std::fs::metadata(&worker_source)
                .map(|m| crate::fingerprint::file_stamp(&m))
                .map_err(|e| e.to_string())?;
            let dims = crate::export::oriented_source_dimensions(&worker_source)
                .map_err(|e| e.to_string())?;
            // Detect borders for every start mode (including guided starts) so
            // switching to Phone or another preset stays inside the content box.
            let thumb_content = crate::look_metrics::measure_path(&worker_source)
                .and_then(|look| look.content_frame());
            let decoded_for_crop = if need_preview || thumb_content.is_some() {
                Some(crate::export::decode_oriented(&worker_source).map_err(|e| e.to_string())?)
            } else {
                None
            };
            // Refine thumbnail-detected bars on the full-resolution image so
            // Crop-to-Content lands on exact pixels rather than 160 px steps.
            let content_frame = match (thumb_content, decoded_for_crop.as_ref()) {
                (Some(_), Some(img)) => crate::look_metrics::refine_content_frame_full(img),
                (other, _) => other,
            };
            let slides = crate::export::auto_frame::suggest_slides_for_path(
                &worker_source,
                content_frame,
                decoded_for_crop.as_ref(),
                &CropPreset::ALL_RATIOS,
            );
            let preview = if need_preview {
                let image = decoded_for_crop.expect("decoded above");
                let (w, h) = crate::visual_search::prepare::fit_within(
                    image.width(),
                    image.height(),
                    PREVIEW_EDGE,
                );
                let rgba = image
                    .resize(w, h, image::imageops::FilterType::Triangle)
                    .to_rgba8();
                Some((rgba.width(), rgba.height(), rgba.into_raw()))
            } else {
                None
            };
            Ok((dims, stamp, preview, content_frame, slides))
        })();
        let _ = tx.send_blocking(result);
    });
    let weak = window.downgrade();
    glib::MainContext::default().spawn_local(async move {
        let Ok(result) = rx.recv().await else { return };
        let Some(window) = weak.upgrade() else { return };
        if window.imp().crop_request.get() != request {
            return;
        }
        window.imp().crop_preparing.set(false);
        let moved_on = window
            .imp_viewer()
            .is_none_or(|viewer| viewer.current_path() != viewing);
        if moved_on || window.crop_session().is_some() {
            return;
        }
        match result {
            Ok((dims, stamp, preview, content_frame, slides)) => {
                let paintable = shown.or_else(|| {
                    preview.map(|(w, h, rgba)| {
                        gdk4::MemoryTexture::new(
                            w as i32,
                            h as i32,
                            gdk4::MemoryFormat::R8g8b8a8,
                            &glib::Bytes::from_owned(rgba),
                            w as usize * 4,
                        )
                        .upcast()
                    })
                });
                if let Some(paintable) = paintable {
                    open(
                        &window,
                        Opening {
                            source,
                            dims,
                            stamp,
                            start_mode,
                            content_frame,
                            slides,
                            viewer_view,
                            paintable,
                            opener,
                        },
                    );
                }
            }
            Err(error) => window.add_receipt(crate::ui::receipt::Receipt::new(&format!(
                "Could not crop: {error}"
            ))),
        }
    });
}

/// What Crop opens with, once its preparation is done.
struct Opening {
    source: PathBuf,
    dims: (u32, u32),
    stamp: (u64, i64),
    start_mode: CropStart,
    content_frame: Option<(f64, f64, f64, f64)>,
    slides: Vec<((u32, u32), f64)>,
    viewer_view: Option<ViewerView>,
    paintable: gdk4::Paintable,
    /// The widget that had the focus when Crop was asked for.
    opener: Option<glib::WeakRef<gtk4::Widget>>,
}

fn open(window: &SharprWindow, opening: Opening) {
    let Opening {
        source,
        dims,
        stamp,
        start_mode,
        content_frame,
        slides,
        viewer_view,
        paintable,
        opener,
    } = opening;
    let Some(viewer) = window.imp_viewer() else {
        return;
    };
    let can_wide = CropRect::fits_aspect(dims, (16, 9));
    let can_phone = CropRect::fits_aspect(dims, (6, 13));
    let content = content_frame.map(|cf| CropRect::framed(dims, cf, None));
    let slide_for = |ratio: (u32, u32)| {
        slides
            .iter()
            .find_map(|&(r, s)| (r == ratio).then_some(s))
            .unwrap_or(0.5)
    };
    let (preset, guide_rect, initial_rect) = match start_mode {
        CropStart::Phone => {
            if can_phone {
                let rect = CropRect::placed_in(dims, content, (6, 13), slide_for((6, 13)));
                (CropPreset::Phone, None, rect)
            } else {
                let rect = content.unwrap_or_else(|| CropRect::centered(dims, None));
                (CropPreset::Free, None, rect)
            }
        }
        CropStart::Copy { frame: Some(frame) } => {
            if can_wide {
                let rect = CropRect::framed(dims, frame, Some((16, 9)));
                (CropPreset::Wide, Some(rect), rect)
            } else {
                (CropPreset::Free, None, CropRect::framed(dims, frame, None))
            }
        }
        // D63: when bordered bars/matte are detected and no explicit guide
        // frame was given, seed Crop Copy onto the clean content box in Free
        // aspect so one Enter trims the bars cleanly.
        CropStart::Copy { frame: None } if content.is_some() => (
            CropPreset::Free,
            None,
            content.expect("checked is_some above"),
        ),
        CropStart::Copy { frame: None } => {
            if can_wide {
                let rect = CropRect::placed_with_slide(dims, (16, 9), slide_for((16, 9)));
                (CropPreset::Wide, None, rect)
            } else {
                (CropPreset::Free, None, CropRect::centered(dims, None))
            }
        }
    };
    let crop = Rc::new(Crop {
        source,
        stamp,
        dims,
        rect: Cell::new(initial_rect),
        preset: Cell::new(preset),
        turned: Cell::new(false),
        touched: Cell::new(false),
        content,
        guide_rect,
        slides,
        drag: Cell::new(None),
        view: Cell::new(CropView::fit(dims)),
        opening: Cell::new(viewer_view),
        image: RefCell::new(paintable),
        full_requested: Cell::new(false),
        closed: Cell::new(false),
        pointer: Cell::new(None),
    });

    let root = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    root.add_css_class("background");
    root.set_focusable(true);
    let stage = gtk4::Overlay::new();
    stage.set_vexpand(true);
    // Look prototype: a neutral canvas in both themes (I14).
    stage.add_css_class("sharpr-canvas");
    // The canvas draws the image as well as the selection, and covers the
    // whole viewer, so the image starts exactly where the viewer had it.
    let canvas = crate::ui::guide_layer::GuideLayer::default();
    stage.set_child(Some(&canvas));
    root.append(&stage);

    let controls = crate::ui::window::mode_header::ModeControls::new();
    controls.start.set_spacing(6);
    controls.end.set_spacing(6);
    let bar = &controls.start;
    bar.append(&crate::ui::look::mode_word("CROP"));
    let aspects = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    aspects.add_css_class("linked");
    aspects.set_valign(gtk4::Align::Center);
    let wide = gtk4::ToggleButton::with_label("16:9");
    let phone = gtk4::ToggleButton::with_label("Phone");
    let free = gtk4::ToggleButton::with_label("Free");
    for btn in [&wide, &phone, &free] {
        btn.set_focus_on_click(false);
    }
    wide.set_sensitive(can_wide);
    phone.set_sensitive(can_phone);
    free.set_tooltip_text(Some("Any shape (F)"));
    free.update_property(&[gtk4::accessible::Property::Label("Free shape")]);

    let more = gtk4::MenuButton::new();
    more.set_label("More");
    more.set_focus_on_click(false);
    let more_menu = gio::Menu::new();
    for p in CropPreset::MORE {
        if p.base_ratio()
            .is_none_or(|r| CropRect::fits_aspect(dims, r))
        {
            let item = gio::MenuItem::new(Some(p.menu_label()), None);
            item.set_action_and_target_value(Some("crop.preset"), Some(&p.id().to_variant()));
            more_menu.append_item(&item);
        }
    }
    more.set_menu_model(Some(&more_menu));
    let has_more = more_menu.n_items() > 0;
    more.set_sensitive(has_more);
    if !has_more {
        more.set_tooltip_text(Some("Image too small for other shapes"));
    }
    if let Some(popover) = more.popover() {
        popover.set_has_arrow(false);
        let root_weak = root.downgrade();
        let crop_ref = crop.clone();
        popover.connect_closed(move |_| {
            let root_weak = root_weak.clone();
            let crop_ref = crop_ref.clone();
            glib::idle_add_local_once(move || {
                if !crop_ref.closed.get() {
                    if let Some(root) = root_weak.upgrade() {
                        root.grab_focus();
                    }
                }
            });
        });
    }

    aspects.append(&wide);
    aspects.append(&phone);
    aspects.append(&free);
    aspects.append(&more);
    bar.append(&aspects);

    let turn = gtk4::Button::from_icon_name("sharpr-turn-symbolic");
    turn.set_focus_on_click(false);
    turn.set_valign(gtk4::Align::Center);
    bar.append(&turn);

    let size = gtk4::Label::new(None);
    size.add_css_class("sharpr-mode-meta");
    size.add_css_class("numeric");
    size.set_width_chars(9);
    controls.center.append(&size);

    let res_note = gtk4::Label::new(None);
    res_note.add_css_class("sharpr-keys");
    res_note.add_css_class("sharpr-keys-osd");
    res_note.add_css_class("warning");
    res_note.set_halign(gtk4::Align::Center);
    res_note.set_can_target(false);
    res_note.set_visible(false);

    // Look prototype: the keys that work here, in one quiet line (D26),
    // over the canvas so the canvas keeps the viewer's size.
    let hints = gtk4::Label::new(None);
    // Save and Cancel show their keys on the bar; these are the rest.
    hints.set_markup(
        "scroll zoom · drag outside to pan · corners resize   <b>D</b> 16:9 · <b>P</b> phone · <b>F</b> free · <b>X</b> turn · <b>arrows</b> move · <b>Shift</b> resize · <b>Alt</b> ×10 · <b>C</b> centre",
    );
    hints.add_css_class("sharpr-keys");
    hints.add_css_class("sharpr-keys-osd");
    hints.set_wrap(true);
    hints.set_halign(gtk4::Align::Center);
    hints.set_valign(gtk4::Align::End);
    hints.set_margin_bottom(12);
    hints.set_margin_start(12);
    hints.set_margin_end(12);
    hints.set_can_target(false);
    let format =
        super::output_format::picker(window.app_state().borrow().settings.crop_output_format());
    let format_note = super::output_format::note(
        &format,
        super::output_format::has_special_source(std::slice::from_ref(&crop.source)),
    );
    format_note.set_halign(gtk4::Align::Center);
    format_note.set_max_width_chars(100);
    format_note.set_can_target(false);
    let footer = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    footer.set_halign(gtk4::Align::Center);
    footer.set_valign(gtk4::Align::End);
    footer.append(&res_note);
    footer.append(&format_note);
    footer.append(&hints);
    footer.set_can_target(false);
    stage.add_overlay(&footer);
    let bar = &controls.end;
    let use_edit_bench = Rc::new(Cell::new({
        let st = window.app_state();
        let st = st.borrow();
        st.library_index.is_some()
            && st.tags.is_some()
            && window.workbench_scope().validate().is_ok()
    }));
    let saved_dir = window.app_state().borrow().settings.webp_export.dir.clone();
    let destination = Rc::new(RefCell::new(super::export_dialog::remembered_folder(
        window, saved_dir,
    )));
    let folder = gtk4::Button::new();
    folder.add_css_class("flat");
    let folder_label = |path: &std::path::Path| {
        format!(
            "To {}…",
            path.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string())
        )
    };
    let initial_label = if use_edit_bench.get() {
        "To Edit Bench…".to_string()
    } else {
        folder_label(&destination.borrow())
    };
    let folder_text = gtk4::Label::new(Some(&initial_label));
    folder_text.set_ellipsize(pango::EllipsizeMode::Middle);
    folder_text.set_max_width_chars(14);
    folder.set_child(Some(&folder_text));
    if use_edit_bench.get() {
        folder.set_tooltip_text(Some(
            "Saves to the Edit Bench's cropped folder and moves the original beside it. Click to save to a folder instead",
        ));
    } else {
        folder.set_tooltip_text(Some(&format!(
            "Destination: {}",
            destination.borrow().display()
        )));
    }
    bar.append(&format);
    bar.append(&folder);
    let cancel = gtk4::Button::new();
    cancel.set_child(Some(&crate::ui::look::key_label("Cancel", "Esc")));
    cancel.update_property(&[gtk4::accessible::Property::Label("Cancel")]);
    cancel.set_tooltip_text(Some("Leave Crop without saving (Esc)"));
    let save = gtk4::Button::new();
    save.set_child(Some(&crate::ui::look::key_label("Save Copy", "Enter")));
    save.update_property(&[gtk4::accessible::Property::Label("Save Copy")]);
    save.add_css_class("suggested-action");
    save.set_tooltip_text(Some(
        "Save the selection as a new copy in the chosen format; the original is never changed (Enter)",
    ));
    bar.append(&cancel);
    bar.append(&save);

    let preset_action =
        gio::SimpleAction::new_stateful("preset", Some(glib::VariantTy::STRING), &"".to_variant());
    let crop_actions = gio::SimpleActionGroup::new();
    crop_actions.add_action(&preset_action);
    controls
        .start
        .insert_action_group("crop", Some(&crop_actions));

    let syncing = Rc::new(Cell::new(false));
    let update_size: Rc<dyn Fn()> = {
        let crop = crop.clone();
        let size = size.downgrade();
        let res_note = res_note.downgrade();
        Rc::new(move || {
            let (Some(size), Some(res_note)) = (size.upgrade(), res_note.upgrade()) else {
                return;
            };
            let r = crop.rect.get();
            let text = format!("{}×{}", r.width, r.height);
            size.set_text(&text);
            if let Some(note) = resolution_note(crop.preset.get(), r) {
                size.add_css_class("warning");
                size.update_property(&[gtk4::accessible::Property::Label(&format!(
                    "{text}, {note}"
                ))]);
                res_note.set_text(&note);
                res_note.set_visible(true);
            } else {
                size.remove_css_class("warning");
                size.update_property(&[gtk4::accessible::Property::Label(&text)]);
                res_note.set_visible(false);
            }
        })
    };

    let sync_controls: Rc<dyn Fn()> = {
        let crop = crop.clone();
        let syncing = syncing.clone();
        let wide = wide.downgrade();
        let phone = phone.downgrade();
        let free = free.downgrade();
        let more = more.downgrade();
        let turn = turn.downgrade();
        let preset_action = preset_action.downgrade();
        let update_size = update_size.clone();
        Rc::new(move || {
            let (Some(wide), Some(phone), Some(free), Some(more), Some(turn), Some(preset_action)) = (
                wide.upgrade(),
                phone.upgrade(),
                free.upgrade(),
                more.upgrade(),
                turn.upgrade(),
                preset_action.upgrade(),
            ) else {
                return;
            };
            syncing.set(true);
            let p = crop.preset.get();
            let turned = crop.turned.get();
            let wide_turned = p == CropPreset::Wide && turned;
            wide.set_active(p == CropPreset::Wide);
            wide.set_label(CropPreset::Wide.bar_label(wide_turned));
            if can_wide {
                wide.set_tooltip_text(Some(if wide_turned {
                    "Portrait · 9:16 (D)"
                } else {
                    "Desktop wallpaper · 16:9 (D)"
                }));
            } else {
                wide.set_tooltip_text(Some("Image too small for 16:9"));
            }
            wide.update_property(&[gtk4::accessible::Property::Label(
                CropPreset::Wide.accessible_name(wide_turned),
            )]);

            let phone_turned = p == CropPreset::Phone && turned;
            phone.set_active(p == CropPreset::Phone);
            if can_phone {
                phone.set_tooltip_text(Some(if phone_turned {
                    "Galaxy S25 landscape · 19.5:9 · 2340×1080 (P)"
                } else {
                    "Galaxy S25 · 19.5:9 · 1080×2340 (P)"
                }));
            } else {
                phone.set_tooltip_text(Some("Image too small for Phone"));
            }
            phone.update_property(&[gtk4::accessible::Property::Label(
                CropPreset::Phone.accessible_name(phone_turned),
            )]);

            free.set_active(p == CropPreset::Free);

            if p.is_more() {
                more.add_css_class("active");
                more.set_label(p.bar_label(turned));
                let name = p.accessible_name(turned);
                more.set_tooltip_text(Some(&format!("{name} · More shapes")));
                more.update_property(&[gtk4::accessible::Property::Label(&format!(
                    "More shapes, {name}"
                ))]);
                preset_action.set_state(&p.id().to_variant());
            } else {
                more.remove_css_class("active");
                more.set_label("More");
                if has_more {
                    more.set_tooltip_text(Some("More aspect shapes (16:10, 21:9, 3:2, 4:3, 1:1)"));
                }
                more.update_property(&[gtk4::accessible::Property::Label("More shapes")]);
                preset_action.set_state(&"".to_variant());
            }

            if !p.can_turn() {
                turn.set_sensitive(false);
                turn.set_tooltip_text(Some(if p == CropPreset::Square {
                    "A square has no orientation"
                } else {
                    "Free has no fixed shape to turn"
                }));
                turn.update_property(&[gtk4::accessible::Property::Label("Turn orientation")]);
            } else if p
                .ratio(!turned)
                .is_none_or(|r| !CropRect::fits_aspect(crop.dims, r))
            {
                turn.set_sensitive(false);
                turn.set_tooltip_text(Some("Image too small to turn"));
                turn.update_property(&[gtk4::accessible::Property::Label("Turn orientation")]);
            } else {
                turn.set_sensitive(true);
                let to_portrait = p.is_landscape_now(turned).unwrap_or(true);
                turn.set_tooltip_text(Some(if to_portrait {
                    "Turn to portrait (X)"
                } else {
                    "Turn to landscape (X)"
                }));
                turn.update_property(&[gtk4::accessible::Property::Label(if to_portrait {
                    "Turn to portrait"
                } else {
                    "Turn to landscape"
                })]);
            }
            syncing.set(false);
            update_size();
        })
    };
    sync_controls();

    let select_preset: Rc<dyn Fn(CropPreset)> = {
        let crop = crop.clone();
        let canvas = canvas.downgrade();
        let sync_controls = sync_controls.clone();
        Rc::new(move |target| {
            if crop.preset.get() == target {
                sync_controls();
                return;
            }
            if crop.apply_preset(target, false) {
                if let Some(canvas) = canvas.upgrade() {
                    crop.ensure_selection_visible(canvas_size(&canvas));
                    canvas.queue_draw();
                }
            }
            sync_controls();
        })
    };

    let turn_aspect: Rc<dyn Fn()> = {
        let crop = crop.clone();
        let canvas = canvas.downgrade();
        let sync_controls = sync_controls.clone();
        Rc::new(move || {
            let p = crop.preset.get();
            if !p.can_turn() {
                return;
            }
            if crop.apply_preset(p, !crop.turned.get()) {
                if let Some(canvas) = canvas.upgrade() {
                    crop.ensure_selection_visible(canvas_size(&canvas));
                    canvas.queue_draw();
                }
                sync_controls();
            }
        })
    };

    // Zooming past what the picture holds loads the full image once, off the
    // GTK thread; it is asked for from the draw, which sees every view change.
    let want_full: Rc<dyn Fn()> = {
        let crop = crop.clone();
        let canvas = canvas.downgrade();
        let window = window.downgrade();
        Rc::new(move || {
            if crop.full_requested.get() || crop.closed.get() {
                return;
            }
            let (Some(canvas), Some(window)) = (canvas.upgrade(), window.upgrade()) else {
                return;
            };
            let size = canvas_size(&canvas);
            if size.0 <= 0.0 || size.1 <= 0.0 {
                return;
            }
            let scale = crop.view(size).scale(crop.dims, size);
            let held = crop.image.borrow().intrinsic_width().max(1) as u32;
            if crop_view::needs_full_resolution(
                held,
                crop.dims.0,
                scale,
                f64::from(canvas.scale_factor().max(1)),
            ) {
                load_full(&window, &crop, &canvas);
            }
        })
    };

    {
        let crop = crop.clone();
        let weak = canvas.downgrade();
        let want_full = want_full.clone();
        canvas.set_draw(move |snapshot| {
            use crate::ui::guide_layer as layer;
            let Some(canvas) = weak.upgrade() else { return };
            let size = canvas_size(&canvas);
            let (ox, oy, scale) = crop.view(size).placement(crop.dims, size);
            let image = (
                ox,
                oy,
                f64::from(crop.dims.0) * scale,
                f64::from(crop.dims.1) * scale,
            );
            let (x, y, w, h) = crop.selection(size);
            // Nothing is drawn outside the canvas.
            snapshot.push_clip(&layer::graphene((0.0, 0.0, size.0, size.1)));
            draw_image(snapshot, &crop.image.borrow(), image);
            // Shade the visible image outside the selection.
            layer::dim(
                snapshot,
                intersection(image, (0.0, 0.0, size.0, size.1)),
                (x, y, w, h),
            );
            // Thirds, then the border and corner handles.
            for i in 1..3 {
                let f = f64::from(i) / 3.0;
                layer::fill(
                    snapshot,
                    crate::palette::CROP_GRID,
                    (x + w * f - 0.5, y, 1.0, h),
                );
                layer::fill(
                    snapshot,
                    crate::palette::CROP_GRID,
                    (x, y + h * f - 0.5, w, 1.0),
                );
            }
            layer::outline(snapshot, crate::palette::CROP_EDGE, (x, y, w, h), 2.0);
            layer::handles(snapshot, (x, y, w, h));
            snapshot.pop();
            want_full();
        });
    }

    // Drag a corner to resize, inside the box to move it, elsewhere to pan
    // the picture; the middle button pans from anywhere.
    let drag = gtk4::GestureDrag::new();
    {
        let crop = crop.clone();
        let canvas = canvas.downgrade();
        drag.connect_drag_begin(move |_, sx, sy| {
            let Some(canvas) = canvas.upgrade() else {
                return;
            };
            let size = canvas_size(&canvas);
            let (x, y, w, h) = crop.selection(size);
            let r = crop.rect.get();
            let corners = [
                (Corner::TopLeft, x, y),
                (Corner::TopRight, x + w, y),
                (Corner::BottomLeft, x, y + h),
                (Corner::BottomRight, x + w, y + h),
            ];
            let near = corners
                .into_iter()
                .find(|(_, cx, cy)| (sx - cx).abs() <= HANDLE && (sy - cy).abs() <= HANDLE);
            crop.drag.set(if let Some((corner, _, _)) = near {
                Some(Drag::Resize(corner, r))
            } else if (x..=x + w).contains(&sx) && (y..=y + h).contains(&sy) {
                Some(Drag::Move(r))
            } else {
                crop.release_opening(size);
                Some(Drag::Pan(crop.view(size)))
            });
        });
    }
    let drag_update: Rc<dyn Fn(f64, f64)> = {
        let crop = crop.clone();
        let canvas = canvas.downgrade();
        let update_size = update_size.clone();
        Rc::new(move |dx, dy| {
            let Some(canvas) = canvas.upgrade() else {
                return;
            };
            let size = canvas_size(&canvas);
            let scale = crop.view(size).scale(crop.dims, size);
            if scale <= 0.0 {
                return;
            }
            let (ix, iy) = (dx / scale, dy / scale);
            let before = crop.rect.get();
            let rect = match crop.drag.get() {
                Some(Drag::Move(start)) => start.moved(ix, iy, crop.dims),
                Some(Drag::Resize(corner, start)) => {
                    start.resized(corner, ix, iy, crop.dims, crop.aspect())
                }
                Some(Drag::Pan(start)) => {
                    crop.view.set(start.panned(dx, dy, crop.dims, size));
                    canvas.queue_draw();
                    return;
                }
                None => return,
            };
            if rect != before {
                crop.touched.set(true);
            }
            crop.rect.set(rect);
            update_size();
            canvas.queue_draw();
        })
    };
    {
        let drag_update = drag_update.clone();
        drag.connect_drag_update(move |_, dx, dy| drag_update(dx, dy));
    }
    {
        let crop = crop.clone();
        drag.connect_drag_end(move |_, _, _| crop.drag.set(None));
    }
    canvas.add_controller(drag);

    let pan = gtk4::GestureDrag::new();
    pan.set_button(gdk4::BUTTON_MIDDLE);
    {
        let crop = crop.clone();
        let canvas = canvas.downgrade();
        pan.connect_drag_begin(move |_, _, _| {
            let Some(canvas) = canvas.upgrade() else {
                return;
            };
            let size = canvas_size(&canvas);
            crop.release_opening(size);
            crop.drag.set(Some(Drag::Pan(crop.view(size))));
        });
    }
    pan.connect_drag_update(move |_, dx, dy| drag_update(dx, dy));
    {
        let crop = crop.clone();
        pan.connect_drag_end(move |_, _, _| crop.drag.set(None));
    }
    canvas.add_controller(pan);

    // Scrolling zooms at the pointer (the viewer steps by the same amount).
    let motion = gtk4::EventControllerMotion::new();
    {
        let crop = crop.clone();
        motion.connect_motion(move |_, x, y| crop.pointer.set(Some((x, y))));
    }
    {
        let crop = crop.clone();
        motion.connect_leave(move |_| crop.pointer.set(None));
    }
    canvas.add_controller(motion);
    let scroll = gtk4::EventControllerScroll::new(gtk4::EventControllerScrollFlags::VERTICAL);
    {
        let crop = crop.clone();
        let canvas = canvas.downgrade();
        scroll.connect_scroll(move |_, _, dy| {
            let Some(canvas) = canvas.upgrade() else {
                return glib::Propagation::Proceed;
            };
            let size = canvas_size(&canvas);
            let at = crop.pointer.get().unwrap_or((size.0 / 2.0, size.1 / 2.0));
            let factor = if dy < 0.0 { ZOOM_STEP } else { 1.0 / ZOOM_STEP };
            zoom_at(&crop, &canvas, factor, at);
            glib::Propagation::Stop
        });
    }
    canvas.add_controller(scroll);

    for (button, target) in [
        (&wide, CropPreset::Wide),
        (&phone, CropPreset::Phone),
        (&free, CropPreset::Free),
    ] {
        let syncing = syncing.clone();
        let select_preset = select_preset.clone();
        let sync_controls = sync_controls.clone();
        button.connect_toggled(move |btn| {
            if syncing.get() {
                return;
            }
            if btn.is_active() {
                select_preset(target);
            } else {
                // Clicking an already-active preset keeps it active.
                sync_controls();
            }
        });
    }
    {
        let select_preset = select_preset.clone();
        preset_action.connect_activate(move |_, param| {
            if let Some(preset) = param
                .and_then(|v| v.str())
                .and_then(CropPreset::from_more_id)
            {
                select_preset(preset);
            }
        });
    }
    {
        let turn_aspect = turn_aspect.clone();
        turn.connect_clicked(move |_| turn_aspect());
    }

    // The side panels make way while cropping and come back afterwards.
    let from_table = window.table_active();
    let panels = (!from_table).then(|| window.hide_side_panels());
    if from_table {
        window.show_table_crop();
    }
    let close: Rc<dyn Fn()> = {
        let window = window.downgrade();
        let root = root.clone();
        let viewer = viewer.clone();
        let crop = crop.clone();
        Rc::new(move || {
            if root.parent().is_none() {
                return;
            }
            crop.closed.set(true);
            viewer.set_crop_open(false);
            viewer.imp().overlay.remove_overlay(&root);
            if let Some(window) = window.upgrade() {
                window.set_crop_session(None);
                if let Some(panels) = panels {
                    window.set_mode_header(None);
                    window.restore_side_panels(panels);
                } else {
                    window.return_from_table_crop();
                }
                return_focus(&window, opener.clone(), from_table);
            }
        })
    };
    let save_crop: Rc<dyn Fn()> = {
        let window = window.downgrade();
        let crop = crop.clone();
        let destination = destination.clone();
        let use_edit_bench = use_edit_bench.clone();
        let close = close.clone();
        let format = format.clone();
        Rc::new(move || {
            let Some(window) = window.upgrade() else {
                return;
            };
            let bench_mode = use_edit_bench.get();
            let folder = destination.borrow().clone();
            if bench_mode {
                if !window.allow_file_paths([crop.source.as_path()]) {
                    return;
                }
            } else if !window.allow_file_paths([crop.source.as_path(), folder.as_path()]) {
                return;
            }
            let disabled = window.write_exclusions();
            let stamp = crop.stamp;
            let chosen_format = super::output_format::selected(&format);
            let rect = crop.rect.get();
            let lineage_op = if crop.preset.get() == CropPreset::Phone {
                "Phone Crop"
            } else {
                "Crop"
            };
            let work_scope = window.workbench_scope();
            let (index, tags) = {
                let state = window.app_state();
                let mut st = state.borrow_mut();
                if !bench_mode {
                    let mut export = st.settings.webp_export.clone();
                    export.dir = (folder != crate::config::settings::wallpapers_dir())
                        .then_some(folder.clone());
                    st.settings.set_webp_export(export);
                }
                st.settings.set_crop_output_format(chosen_format);
                (st.library_index.clone(), st.tags.clone())
            };
            close();
            let operation = window.app_state().borrow().ops.add("Saving cropped copy…");
            let source = crop.source.clone();
            let worker_source = source.clone();
            type CropOutcome = (
                crate::export::ResizeResult,
                Option<crate::workbench::StagedEdit>,
            );
            let from = window.browse_scope();
            // The result, and an original that failed to go back home.
            type CropReply = (
                Result<CropOutcome, crate::export::ResizeError>,
                Option<crate::workbench::Sent>,
            );
            let (tx, rx) = async_channel::bounded::<CropReply>(1);
            std::thread::spawn(move || {
                use crate::export::ResizeError;
                let unchanged = move |path: &std::path::Path| {
                    let now = std::fs::metadata(path).ok();
                    if now.map(|meta| crate::fingerprint::file_stamp(&meta)) == Some(stamp) {
                        Ok(())
                    } else {
                        Err(ResizeError::Io(
                            "The image changed since cropping started".into(),
                        ))
                    }
                };
                if bench_mode {
                    let stuck = std::cell::RefCell::new(None);
                    let crop_on_bench = || -> Result<CropOutcome, ResizeError> {
                        let (Some(index), Some(tags)) = (&index, &tags) else {
                            return Err(ResizeError::Io(
                                "The library database is unavailable".into(),
                            ));
                        };
                        disabled
                            .check([worker_source.as_path()])
                            .map_err(ResizeError::Io)?;
                        unchanged(&worker_source)?;
                        let staged = crate::workbench::stage_for_edit(
                            index,
                            tags,
                            &work_scope,
                            &worker_source,
                            "cropped",
                        )
                        .map_err(ResizeError::Io)?;
                        let config = CropConfig {
                            format: chosen_format,
                            source: staged.staged_source.clone(),
                            destination_dir: staged.stage_dir.clone(),
                            rectangle: rect,
                        };
                        let check = || {
                            disabled
                                .check([config.source.as_path(), config.destination_dir.as_path()])
                                .map_err(ResizeError::Io)?;
                            unchanged(&config.source)
                        };
                        match crate::export::crop_copy_checked(&config, &check) {
                            Ok(result) => {
                                let _ = index.record_edit_lineage(
                                    &result.output,
                                    &staged.staged_source,
                                    None,
                                    staged.workbench.id,
                                    lineage_op,
                                );
                                Ok((result, Some(staged)))
                            }
                            Err(error) => {
                                let back = staged.moved.as_ref().map(|sent| {
                                    crate::workbench::undo_send_to_work(
                                        index,
                                        tags,
                                        &work_scope,
                                        sent,
                                    )
                                });
                                Err(match back {
                                    Some(Err(why)) => {
                                        stuck.replace(staged.moved.clone());
                                        ResizeError::Io(format!(
                                            "{error}. The original stays on the Edit Bench: {why}"
                                        ))
                                    }
                                    _ => error,
                                })
                            }
                        }
                    };
                    let result = crop_on_bench();
                    let _ = tx.send_blocking((result, stuck.into_inner()));
                    return;
                }
                let config = CropConfig {
                    format: chosen_format,
                    source: worker_source,
                    destination_dir: folder,
                    rectangle: rect,
                };
                let check = || {
                    disabled
                        .check([config.source.as_path(), config.destination_dir.as_path()])
                        .map_err(ResizeError::Io)?;
                    unchanged(&config.source)
                };
                let _ = tx.send_blocking((
                    crate::export::crop_copy_checked(&config, &check).map(|r| (r, None)),
                    None,
                ));
            });
            let weak = window.downgrade();
            glib::MainContext::default().spawn_local(async move {
                let Ok((result, stuck)) = rx.recv().await else {
                    operation.fail("Crop worker stopped");
                    return;
                };
                let Some(window) = weak.upgrade() else { return };
                match result {
                    Ok((result, staged)) => {
                        operation.complete();
                        if let Some(staged) = staged {
                            let receipt = crate::ui::receipt::Receipt::new(&format!(
                                "Saved {} on the {}",
                                result
                                    .output
                                    .file_name()
                                    .unwrap_or_default()
                                    .to_string_lossy(),
                                window.bench_label(&staged.workbench)
                            ));
                            let edit = crate::ui::window::bench_edit::BenchEdit {
                                from,
                                bench: staged.workbench,
                                created: vec![result.output.clone()],
                                moved: staged.moved.into_iter().collect(),
                                follow: None,
                                compare: None,
                            };
                            window.finish_bench_edit(edit, receipt);
                            // The original's card has its new path by now.
                            if from_table {
                                window.table_crop_created(
                                    &staged.staged_source,
                                    result.output,
                                    (result.width, result.height),
                                );
                            }
                        } else {
                            if from_table {
                                window.table_crop_created(
                                    &source,
                                    result.output.clone(),
                                    (result.width, result.height),
                                );
                            }
                            let receipt = crate::ui::receipt::Receipt::new(&format!(
                                "Saved {}",
                                result
                                    .output
                                    .file_name()
                                    .unwrap_or_default()
                                    .to_string_lossy()
                            ));
                            let weak = window.downgrade();
                            let (label, key) = if from_table {
                                ("Undo", Some(crate::ui::receipt::ReceiptKey::Undo))
                            } else {
                                ("Show", None)
                            };
                            receipt.add_action(label, key, move || {
                                if let Some(window) = weak.upgrade() {
                                    if from_table {
                                        window.trash_paths(vec![result.output.clone()]);
                                    } else {
                                        window.show_created_copy(result.output.clone());
                                    }
                                }
                            });
                            window.add_receipt(receipt);
                        }
                    }
                    Err(error) => {
                        operation.fail(error.to_string());
                        window.originals_stuck_on_bench(&stuck.into_iter().collect::<Vec<_>>());
                        window.add_receipt(crate::ui::receipt::Receipt::new(&format!(
                            "Crop failed: {error}"
                        )));
                    }
                }
            });
        })
    };
    {
        let close = close.clone();
        cancel.connect_clicked(move |_| close());
    }
    {
        let save_crop = save_crop.clone();
        save.connect_clicked(move |_| save_crop());
    }
    {
        let window = window.downgrade();
        let destination = destination.clone();
        let use_edit_bench = use_edit_bench.clone();
        folder.connect_clicked(move |button| {
            let Some(window) = window.upgrade() else {
                return;
            };
            let chooser = gtk4::FileDialog::new();
            chooser.set_initial_folder(Some(&gio::File::for_path(&*destination.borrow())));
            let destination = destination.clone();
            let use_edit_bench = use_edit_bench.clone();
            let button = button.clone();
            let folder_text = folder_text.clone();
            chooser.select_folder(Some(&window), None::<&gio::Cancellable>, move |result| {
                if let Some(path) = result.ok().and_then(|file| file.path()) {
                    use_edit_bench.set(false);
                    folder_text.set_text(&folder_label(&path));
                    button.set_tooltip_text(Some(&format!("Destination: {}", path.display())));
                    *destination.borrow_mut() = path;
                }
            });
        });
    }
    viewer.set_crop_open(true);
    viewer.imp().overlay.add_overlay(&root);
    window.set_mode_header(Some(&controls));
    root.grab_focus();
    window.set_crop_session(Some(CropSession {
        crop,
        canvas,
        update_size,
        select_preset,
        turn: turn_aspect,
        save: save_crop,
        close,
    }));
}

/// Gives the focus back to what opened Crop once the panels are back, or,
/// if it has gone (a menu item, say), to the Table or the filmstrip.
pub(crate) fn return_focus(
    window: &SharprWindow,
    opener: Option<glib::WeakRef<gtk4::Widget>>,
    from_table: bool,
) {
    let window = window.downgrade();
    glib::idle_add_local_once(move || {
        let Some(window) = window.upgrade() else {
            return;
        };
        // Another crop, a sheet or a dialog has the keys now.
        if window.crop_session().is_some()
            || window.edit_session().is_some()
            || window.has_modal_sheet()
        {
            return;
        }
        let restored = opener
            .and_then(|weak| weak.upgrade())
            .filter(|widget| {
                widget.is_mapped()
                    && widget.is_sensitive()
                    && widget.ancestor(gtk4::Popover::static_type()).is_none()
            })
            .is_some_and(|widget| widget.grab_focus());
        if restored {
            return;
        }
        if from_table && window.focus_table_canvas() {
            return;
        }
        let filmstrip = window.imp().filmstrip.borrow().clone();
        if let Some(filmstrip) = filmstrip {
            filmstrip.take_focus();
        }
    });
}

/// Zooms by `factor` with the image pixel under `at` staying under it.
fn zoom_at(crop: &Crop, canvas: &crate::ui::guide_layer::GuideLayer, factor: f64, at: (f64, f64)) {
    let size = canvas_size(canvas);
    crop.release_opening(size);
    crop.view
        .set(crop.view(size).zoomed_at(factor, at, crop.dims, size));
    canvas.queue_draw();
}

/// The part of `a` inside `b`, or an empty rectangle.
pub(crate) fn intersection(
    a: (f64, f64, f64, f64),
    b: (f64, f64, f64, f64),
) -> (f64, f64, f64, f64) {
    let (left, top) = (a.0.max(b.0), a.1.max(b.1));
    let (right, bottom) = ((a.0 + a.2).min(b.0 + b.2), (a.1 + a.3).min(b.1 + b.3));
    (left, top, (right - left).max(0.0), (bottom - top).max(0.0))
}

/// Draws `paintable` filling `rect`, smoothing when it shrinks it.
pub(crate) fn draw_image(
    snapshot: &gtk4::Snapshot,
    paintable: &gdk4::Paintable,
    rect: (f64, f64, f64, f64),
) {
    use crate::ui::guide_layer as layer;
    if let Some(texture) = paintable.downcast_ref::<gdk4::Texture>() {
        let filter = if f64::from(texture.width()) > rect.2 {
            gtk4::gsk::ScalingFilter::Trilinear
        } else {
            gtk4::gsk::ScalingFilter::Linear
        };
        snapshot.append_scaled_texture(texture, filter, &layer::graphene(rect));
    } else {
        snapshot.save();
        snapshot.translate(&gtk4::graphene::Point::new(rect.0 as f32, rect.1 as f32));
        paintable.snapshot(snapshot, rect.2, rect.3);
        snapshot.restore();
    }
}

/// Decodes the whole image on a worker and swaps it in for the preview, for
/// zooming in. One request per crop; a failure keeps the preview.
fn load_full(window: &SharprWindow, crop: &Rc<Crop>, canvas: &crate::ui::guide_layer::GuideLayer) {
    crop.full_requested.set(true);
    let (tx, rx) = async_channel::bounded(1);
    let source = crop.source.clone();
    std::thread::spawn(move || {
        let result = crate::export::decode_oriented(&source)
            .map(|image| {
                let rgba = image.into_rgba8();
                (rgba.width(), rgba.height(), rgba.into_raw())
            })
            .map_err(|e| e.to_string());
        let _ = tx.send_blocking(result);
    });
    let crop = crop.clone();
    let canvas = canvas.downgrade();
    let window = window.downgrade();
    glib::MainContext::default().spawn_local(async move {
        let Ok(result) = rx.recv().await else { return };
        if crop.closed.get() {
            return;
        }
        match result {
            Ok((w, h, rgba)) => {
                let texture = gdk4::MemoryTexture::new(
                    w as i32,
                    h as i32,
                    gdk4::MemoryFormat::R8g8b8a8,
                    &glib::Bytes::from_owned(rgba),
                    w as usize * 4,
                );
                *crop.image.borrow_mut() = texture.upcast();
                if let Some(canvas) = canvas.upgrade() {
                    canvas.queue_draw();
                }
            }
            Err(error) => {
                if let Some(window) = window.upgrade() {
                    window.add_receipt(crate::ui::receipt::Receipt::new(&format!(
                        "Could not load the full image to zoom: {error}"
                    )));
                }
            }
        }
    });
}

/// A crop in progress, reachable from tests and the window.
#[derive(Clone)]
pub struct CropSession {
    crop: Rc<Crop>,
    canvas: crate::ui::guide_layer::GuideLayer,
    update_size: Rc<dyn Fn()>,
    select_preset: Rc<dyn Fn(CropPreset)>,
    turn: Rc<dyn Fn()>,
    save: Rc<dyn Fn()>,
    close: Rc<dyn Fn()>,
}

impl CropSession {
    pub fn rect(&self) -> CropRect {
        self.crop.rect.get()
    }

    pub fn preset(&self) -> CropPreset {
        self.crop.preset.get()
    }

    pub fn turned(&self) -> bool {
        self.crop.turned.get()
    }

    pub fn aspect(&self) -> Option<(u32, u32)> {
        self.crop.aspect()
    }

    pub fn select_preset(&self, preset: CropPreset) {
        (self.select_preset)(preset);
    }

    pub fn turn(&self) {
        (self.turn)();
    }

    /// The zoom (times fit) and the image point at the canvas centre.
    pub fn view(&self) -> CropView {
        self.crop.view(canvas_size(&self.canvas))
    }

    /// Zooms by `factor` at the canvas point `at`, as scrolling does.
    pub fn zoom_at(&self, factor: f64, at: (f64, f64)) {
        zoom_at(&self.crop, &self.canvas, factor, at);
    }

    /// Where the image's top-left corner lands on the canvas, and the scale.
    pub fn image_on_canvas(&self) -> (f64, f64, f64) {
        self.view()
            .placement(self.crop.dims, canvas_size(&self.canvas))
    }

    /// The selection on the canvas, in canvas pixels: x, y, width, height.
    pub fn selection_on_canvas(&self) -> (f64, f64, f64, f64) {
        self.crop.selection(canvas_size(&self.canvas))
    }

    /// The canvas, to place it against the viewer's overlay.
    pub fn canvas(&self) -> gtk4::Widget {
        self.canvas.clone().upcast()
    }

    /// The width in pixels of the picture now drawn.
    pub fn picture_width(&self) -> i32 {
        self.crop.image.borrow().intrinsic_width()
    }

    pub fn set_rect(&self, rect: CropRect) {
        if rect.fits(self.crop.dims) {
            self.crop.touched.set(true);
            self.crop.rect.set(rect);
            (self.update_size)();
            self.canvas.queue_draw();
        }
    }

    pub fn save(&self) {
        (self.save)();
    }

    /// Re-centres the current selection inside the image without altering its
    /// width, height, or aspect mode (D63).
    pub fn center(&self) {
        let cur = self.crop.rect.get();
        let (bw, bh) = self.crop.dims;
        let centered = CropRect {
            x: bw.saturating_sub(cur.width) / 2,
            y: bh.saturating_sub(cur.height) / 2,
            width: cur.width,
            height: cur.height,
        };
        if centered != cur {
            self.crop.touched.set(true);
        }
        self.crop.rect.set(centered);
        (self.update_size)();
        self.canvas.queue_draw();
    }

    /// The keyboard's crop geometry: `(dx, dy)` steps move the selection,
    /// or with `resize` grow (right, down) or shrink (left, up) it from its
    /// top-left corner. A step is one screen pixel in image pixels, ten
    /// with `big`. Fixed ratios stay exact and everything stays inside the image.
    pub fn nudge(&self, dx: i32, dy: i32, resize: bool, big: bool) {
        let crop = &self.crop;
        let size = canvas_size(&self.canvas);
        let scale = crop.view(size).scale(crop.dims, size);
        let pixel = if scale > 0.0 {
            (1.0 / scale).ceil()
        } else {
            1.0
        };
        let base_step = pixel.max(1.0);
        let step = base_step * if big { 10.0 } else { 1.0 };
        let start = crop.rect.get();
        let rect = if !resize {
            start.moved(f64::from(dx) * step, f64::from(dy) * step, crop.dims)
        } else if let Some(ratio) = crop.aspect() {
            let (a, b) = crate::export::reduce_aspect(ratio);
            // Quantize one normal step to whole a×b units first, then scale by
            // 10× for Alt so Alt+Shift always steps ten times farther.
            let sign = if dx > 0 || dy > 0 { 1.0 } else { -1.0 };
            let base_units = (base_step / f64::from(a.max(b))).round().max(1.0);
            let units = base_units * if big { 10.0 } else { 1.0 } * sign;
            start.resized(
                Corner::BottomRight,
                units * f64::from(a),
                units * f64::from(b),
                crop.dims,
                Some((a, b)),
            )
        } else {
            start.resized(
                Corner::BottomRight,
                f64::from(dx) * step,
                f64::from(dy) * step,
                crop.dims,
                None,
            )
        };
        if rect != start && rect.fits(crop.dims) {
            crop.touched.set(true);
            crop.rect.set(rect);
            (self.update_size)();
            self.canvas.queue_draw();
        }
    }

    pub fn close(&self) {
        (self.close)();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn crop(opening: Option<ViewerView>) -> Crop {
        let texture = gdk4::MemoryTexture::new(
            1,
            1,
            gdk4::MemoryFormat::R8g8b8a8,
            &glib::Bytes::from_owned(vec![0u8; 4]),
            4,
        );
        Crop {
            source: PathBuf::new(),
            stamp: (0, 0),
            dims: (4000, 2000),
            rect: Cell::new(CropRect::centered((4000, 2000), Some((16, 9)))),
            preset: Cell::new(CropPreset::Wide),
            turned: Cell::new(false),
            touched: Cell::new(false),
            content: None,
            guide_rect: None,
            slides: Vec::new(),
            drag: Cell::new(None),
            view: Cell::new(CropView::fit((4000, 2000))),
            opening: Cell::new(opening),
            image: RefCell::new(texture.upcast()),
            full_requested: Cell::new(false),
            closed: Cell::new(false),
            pointer: Cell::new(None),
        }
    }

    fn scale(crop: &Crop, size: (f64, f64)) -> f64 {
        crop.view(size).scale(crop.dims, size)
    }

    #[test]
    fn the_viewer_s_scale_holds_while_the_canvas_settles() {
        // The side panels slide away, so the first draws see a narrower
        // canvas than the last: the scale must not follow it.
        let crop = crop(Some((1.0, (0.5, 0.5))));
        for width in [900.0, 1000.0, 1300.0, 1700.0] {
            assert!((scale(&crop, (width, 600.0)) - 1.0).abs() < 1e-9, "{width}");
        }
    }

    #[test]
    fn once_the_user_zooms_the_view_is_theirs() {
        let crop = crop(Some((1.0, (0.5, 0.5))));
        let size = (1000.0, 600.0);
        let held = scale(&crop, size);
        crop.release_opening(size);
        crop.view.set(
            crop.view(size)
                .zoomed_at(2.0, (500.0, 300.0), crop.dims, size),
        );
        let zoomed = scale(&crop, size);
        assert!((zoomed - held * 2.0).abs() < 1e-9);
        // A later resize now keeps the zoom relative to fit.
        let wider = (2000.0, 600.0);
        let fit = crop_view::fit_scale(crop.dims, wider);
        assert!((scale(&crop, wider) - fit * crop.view.get().zoom).abs() < 1e-9);
    }

    #[test]
    fn resolution_notes_warn_only_past_target_thresholds() {
        let r = |w, h| CropRect {
            x: 0,
            y: 0,
            width: w,
            height: h,
        };
        assert_eq!(resolution_note(CropPreset::Wide, r(3840, 2160)), None);
        assert_eq!(resolution_note(CropPreset::Wide, r(2160, 3840)), None);
        assert_eq!(
            resolution_note(CropPreset::Wide, r(2560, 1440)).as_deref(),
            Some("Below 4K")
        );
        // 4K landscape phone crop: 996×2158 (1.08×) stays quiet.
        assert_eq!(resolution_note(CropPreset::Phone, r(996, 2158)), None);
        // 4K portrait phone crop: 1770×3835 stays quiet.
        assert_eq!(resolution_note(CropPreset::Phone, r(1770, 3835)), None);
        // 1440p landscape phone crop: 660×1430 (1.6×) warns.
        assert_eq!(
            resolution_note(CropPreset::Phone, r(660, 1430)).as_deref(),
            Some("Galaxy S25 will enlarge this 1.6×")
        );
        // Other presets never show a resolution note.
        assert_eq!(resolution_note(CropPreset::Ultrawide, r(640, 270)), None);
        assert_eq!(resolution_note(CropPreset::Free, r(300, 300)), None);
    }

    #[test]
    fn preset_switches_respect_guide_content_box_and_touched_state() {
        let mut c = crop(None);
        let guide = CropRect {
            x: 200,
            y: 100,
            width: 1600,
            height: 900,
        };
        let content = CropRect {
            x: 100,
            y: 100,
            width: 3800,
            height: 1800,
        };
        c.guide_rect = Some(guide);
        c.content = Some(content);
        c.rect.set(guide);

        // Untouched: Guide -> Phone lands inside content box, then -> 16:9 restores Guide.
        assert!(c.apply_preset(CropPreset::Phone, false));
        let phone = c.rect.get();
        assert_eq!(phone.width * 13, phone.height * 6);
        assert!(phone.x >= content.x && phone.x + phone.width <= content.x + content.width);
        assert!(phone.y >= content.y && phone.y + phone.height <= content.y + content.height);

        assert!(c.apply_preset(CropPreset::Wide, false));
        assert_eq!(c.rect.get(), guide, "untouched return restores the guide");

        // Turning Wide yields exact 9:16 portrait; Free keeps the selection untouched.
        assert!(c.apply_preset(CropPreset::Wide, true));
        let portrait_wide = c.rect.get();
        assert_eq!(portrait_wide.width * 16, portrait_wide.height * 9);
        assert!(c.apply_preset(CropPreset::Free, false));
        assert_eq!(c.rect.get(), portrait_wide);

        // Touched: switching to Phone centres near the moved selection.
        let moved = CropRect {
            x: 3000,
            y: 200,
            width: 600,
            height: 600,
        };
        c.rect.set(moved);
        c.touched.set(true);
        assert!(c.apply_preset(CropPreset::Phone, false));
        let near = c.rect.get();
        assert_eq!(near.width * 13, near.height * 6);
        let old_cx = moved.x + moved.width / 2;
        let new_cx = near.x + near.width / 2;
        assert!(old_cx.abs_diff(new_cx) <= 2, "{old_cx} vs {new_cx}");

        // Switching presets clears any active drag so a held mouse drag cannot
        // restore the old rectangle under the new preset.
        c.drag.set(Some(Drag::Move(near)));
        assert!(c.apply_preset(CropPreset::Wide, false));
        assert!(c.drag.get().is_none(), "preset switch cancels active drag");
    }
}
