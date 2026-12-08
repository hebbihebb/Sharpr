//! The board's camera: pure geometry, independent of GTK.
//!
//! A world point `p` is drawn at `p * zoom + pan` on screen (logical
//! pixels). Zooming keeps the world point under the pointer still, the same
//! invariant as `CropView::zoomed_at` and `compare_view::zoomed`.

use super::geom::Rect;

/// The closest the camera may get: a card drawn at four times its size
/// (D53; pixel judging belongs to Peek and Compare).
pub const MAX_ZOOM: f64 = 4.0;
/// The farthest the camera may get on a small board.
pub const MIN_ZOOM: f64 = 0.05;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub pan: (f64, f64),
    pub zoom: f64,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            pan: (0.0, 0.0),
            zoom: 1.0,
        }
    }
}

impl Camera {
    pub fn to_screen(self, (x, y): (f64, f64)) -> (f64, f64) {
        (x * self.zoom + self.pan.0, y * self.zoom + self.pan.1)
    }

    pub fn to_world(self, (x, y): (f64, f64)) -> (f64, f64) {
        ((x - self.pan.0) / self.zoom, (y - self.pan.1) / self.zoom)
    }

    pub fn rect_to_screen(&self, r: &Rect) -> Rect {
        let (x, y) = self.to_screen((r.x, r.y));
        Rect::new(x, y, r.w * self.zoom, r.h * self.zoom)
    }

    /// The part of the world a `viewport`-sized widget shows.
    pub fn visible_world(&self, viewport: (f64, f64)) -> Rect {
        let (x, y) = self.to_world((0.0, 0.0));
        Rect::new(x, y, viewport.0 / self.zoom, viewport.1 / self.zoom)
    }

    /// This camera at `zoom` (clamped to `[min_zoom, MAX_ZOOM]`), keeping the
    /// world point under the screen point `anchor` in place.
    pub fn zoomed_at(&self, zoom: f64, anchor: (f64, f64), min_zoom: f64) -> Camera {
        let zoom = zoom.clamp(min_zoom.min(MAX_ZOOM), MAX_ZOOM);
        let world = self.to_world(anchor);
        Camera {
            pan: (anchor.0 - world.0 * zoom, anchor.1 - world.1 * zoom),
            zoom,
        }
    }

    pub fn panned(&self, dx: f64, dy: f64) -> Camera {
        Camera {
            pan: (self.pan.0 + dx, self.pan.1 + dy),
            zoom: self.zoom,
        }
    }

    /// The camera that shows `bounds` whole and centred in `viewport`, with
    /// `margin` screen pixels around it, zoomed no closer than `max_zoom`.
    pub fn fit(bounds: &Rect, viewport: (f64, f64), margin: f64, max_zoom: f64) -> Camera {
        let avail = (
            (viewport.0 - 2.0 * margin).max(1.0),
            (viewport.1 - 2.0 * margin).max(1.0),
        );
        let zoom = (avail.0 / bounds.w.max(1.0))
            .min(avail.1 / bounds.h.max(1.0))
            .min(max_zoom);
        let (cx, cy) = bounds.center();
        Camera {
            pan: (viewport.0 / 2.0 - cx * zoom, viewport.1 / 2.0 - cy * zoom),
            zoom,
        }
    }

    /// The camera that centres the world point `center` at `zoom`.
    pub fn centered_on(center: (f64, f64), zoom: f64, viewport: (f64, f64)) -> Camera {
        Camera {
            pan: (
                viewport.0 / 2.0 - center.0 * zoom,
                viewport.1 / 2.0 - center.1 * zoom,
            ),
            zoom,
        }
    }

    /// The camera a fraction `t` (0..=1) of the way from `self` to `to`,
    /// zooming geometrically so the motion feels even at every scale.
    pub fn lerp(&self, to: &Camera, t: f64, viewport: (f64, f64)) -> Camera {
        let t = t.clamp(0.0, 1.0);
        let center = |c: &Camera| c.to_world((viewport.0 / 2.0, viewport.1 / 2.0));
        let (a, b) = (center(self), center(to));
        let zoom = self.zoom * (to.zoom / self.zoom).powf(t);
        Camera::centered_on(
            (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t),
            zoom,
            viewport,
        )
    }
}

/// The lowest zoom for a board whose fitted zoom is `fit_zoom`: 5%, or a
/// little below Fit on boards too large to fit at 5%.
pub fn min_zoom_for(fit_zoom: f64) -> f64 {
    MIN_ZOOM.min(0.55 * fit_zoom)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: (f64, f64), b: (f64, f64)) -> bool {
        (a.0 - b.0).abs() < 1e-9 && (a.1 - b.1).abs() < 1e-9
    }

    #[test]
    fn zoom_keeps_the_point_under_the_pointer() {
        let camera = Camera {
            pan: (37.0, -12.0),
            zoom: 0.6,
        };
        let anchor = (412.0, 230.0);
        let before = camera.to_world(anchor);
        for zoom in [0.05, 0.3, 1.7, 4.0] {
            let zoomed = camera.zoomed_at(zoom, anchor, MIN_ZOOM);
            assert!(close(zoomed.to_world(anchor), before));
        }
    }

    #[test]
    fn zoom_is_clamped_between_the_floor_and_400_percent() {
        let camera = Camera::default();
        assert_eq!(camera.zoomed_at(9.0, (0.0, 0.0), MIN_ZOOM).zoom, MAX_ZOOM);
        assert_eq!(camera.zoomed_at(0.001, (0.0, 0.0), MIN_ZOOM).zoom, MIN_ZOOM);
        assert!((min_zoom_for(0.02) - 0.011).abs() < 1e-12);
    }

    #[test]
    fn fit_shows_the_whole_board_centred() {
        let bounds = Rect::new(-100.0, 50.0, 4000.0, 2000.0);
        let viewport = (1600.0, 900.0);
        let camera = Camera::fit(&bounds, viewport, 44.0, MAX_ZOOM);
        let shown = camera.rect_to_screen(&bounds);
        assert!(shown.x >= 43.999 && shown.right() <= viewport.0 - 43.999);
        assert!(shown.y >= 0.0 && shown.bottom() <= viewport.1);
        assert!(close(shown.center(), (800.0, 450.0)));
        let visible = camera.visible_world(viewport);
        assert!(visible.x <= bounds.x && visible.right() >= bounds.right());
    }

    #[test]
    fn interpolation_ends_where_it_was_asked_to() {
        let viewport = (1000.0, 800.0);
        let a = Camera::centered_on((0.0, 0.0), 0.25, viewport);
        let b = Camera::centered_on((500.0, 300.0), 2.0, viewport);
        let end = a.lerp(&b, 1.0, viewport);
        assert!((end.zoom - 2.0).abs() < 1e-9);
        assert!(close(end.pan, b.pan));
        let mid = a.lerp(&b, 0.5, viewport);
        assert!((mid.zoom - (0.25f64 * 2.0).sqrt()).abs() < 1e-9);
    }
}
