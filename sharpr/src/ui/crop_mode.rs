//! What framing a picture in Edit mode and looking at two in Compare share:
//! the aspect presets, the note on resolution, and how an image is drawn.

use gtk4::prelude::*;
use gtk4::subclass::prelude::*;

use crate::export::CropRect;
use crate::ui::window::SharprWindow;

/// The longest edge of a preview decoded on a worker (Compare's too); zooming
/// in past what it holds loads the full image.
pub(crate) const PREVIEW_EDGE: u32 = 2560;
/// One scroll step's zoom, as in the viewer.
pub(crate) const ZOOM_STEP: f64 = 1.1;
/// How close to a corner, in screen pixels, a drag resizes.
pub(crate) const HANDLE: f64 = 18.0;

/// Aspect presets for framing a picture (D68).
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

/// The viewer's scale (screen pixels per image pixel) and centre (fractions
/// of the image).
pub(crate) type ViewerView = (f64, (f64, f64));

/// Gives the focus back to what opened Edit once the panels are back, or,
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
        // Another edit, a sheet or a dialog has the keys now.
        if window.edit_session().is_some() || window.has_modal_sheet() {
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
