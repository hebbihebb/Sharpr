//! Card sizes and arrangements in world units.
//!
//! At 100% a 16:9 card is 224 × 126 logical pixels; other shapes keep the
//! same area, so a panorama and a portrait weigh the same on the table
//! (canvas-design.md §2.1, §8.2; the accepted prototype's `cardWorldSize`).

use super::geom::Rect;

const CARD_AREA: f64 = 224.0 * 126.0;
const MAX_CARD_W: f64 = 340.0;
const MAX_CARD_H: f64 = 260.0;
/// Space between loose cards in the starting grid.
pub const GRID_GAP: f64 = 16.0;

/// Pile frame geometry (world units), as in the prototype.
pub const PILE_HEAD_H: f64 = 40.0;
pub const PILE_PAD: f64 = 14.0;
pub const PILE_GAP: f64 = 12.0;
const PILE_MIN_W: f64 = 280.0;
/// A folded pile's compact chip: its header and a small stack.
pub const FOLDED_W: f64 = 260.0;
pub const FOLDED_H: f64 = PILE_HEAD_H + 96.0;
const PILE_MIN_H: f64 = 132.0;

/// The world size of the card for an image of `width` × `height` pixels.
pub fn card_size(width: u32, height: u32) -> (f64, f64) {
    let aspect = if width == 0 || height == 0 {
        16.0 / 9.0
    } else {
        (f64::from(width) / f64::from(height)).clamp(0.45, 2.9)
    };
    let mut w = (CARD_AREA * aspect).sqrt();
    let mut h = w / aspect;
    if w > MAX_CARD_W {
        w = MAX_CARD_W;
        h = w / aspect;
    }
    if h > MAX_CARD_H {
        h = MAX_CARD_H;
        w = h * aspect;
    }
    (w.round(), h.round())
}

/// Shelf-packs `sizes` left to right into rows no wider than `max_width`,
/// starting at `origin`. Returns one rectangle per size, in order.
pub fn shelf_pack(sizes: &[(f64, f64)], origin: (f64, f64), max_width: f64, gap: f64) -> Vec<Rect> {
    let mut out = Vec::with_capacity(sizes.len());
    let (mut x, mut y, mut row_h) = (origin.0, origin.1, 0.0f64);
    for &(w, h) in sizes {
        if x > origin.0 && x - origin.0 + w > max_width {
            x = origin.0;
            y += row_h + gap;
            row_h = 0.0;
        }
        out.push(Rect::new(x, y, w, h));
        x += w + gap;
        row_h = row_h.max(h);
    }
    out
}

/// The starting board: every card in a grid about as wide as a 16:10
/// screen, in the given order.
pub fn starting_grid(sizes: &[(f64, f64)]) -> Vec<Rect> {
    let area: f64 = sizes
        .iter()
        .map(|(w, h)| (w + GRID_GAP) * (h + GRID_GAP))
        .sum();
    let width = (area * 1.6).sqrt().max(MAX_CARD_W);
    shelf_pack(sizes, (0.0, 0.0), width, GRID_GAP)
}

/// Lays `members` out inside a pile frame whose top-left is `origin`.
/// Returns the frame and each member's rectangle, in member order.
pub fn pile_layout(origin: (f64, f64), members: &[(f64, f64)]) -> (Rect, Vec<Rect>) {
    let n = members.len();
    let cols = if n <= 3 {
        n.max(1)
    } else if n <= 6 {
        3
    } else {
        4
    };
    // Room for `cols` standard cards per row.
    let row_w = (cols as f64 * (224.0 + PILE_GAP)).max(432.0);
    let inner = shelf_pack(
        members,
        (origin.0 + PILE_PAD, origin.1 + PILE_HEAD_H + PILE_PAD),
        row_w,
        PILE_GAP,
    );
    let content =
        Rect::bounds(inner.iter().copied()).unwrap_or(Rect::new(origin.0, origin.1, 0.0, 0.0));
    let frame = Rect::new(
        origin.0,
        origin.1,
        (content.right() + PILE_PAD - origin.0).max(PILE_MIN_W),
        (content.bottom() + PILE_PAD - origin.1).max(PILE_MIN_H),
    );
    (frame, inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cards_keep_their_shape_and_a_shared_area() {
        assert_eq!(card_size(3840, 2160), (224.0, 126.0));
        let (w, h) = card_size(2160, 3840);
        assert!((w / h - 0.5625).abs() < 0.01);
        assert!((w * h - CARD_AREA).abs() / CARD_AREA < 0.02);
        // A panorama's shape is clamped to 2.9:1 and its size capped.
        let (w, h) = card_size(7680, 2160);
        assert!(w <= MAX_CARD_W && h <= MAX_CARD_H);
        assert!((w / h - 2.9).abs() < 0.03);
        assert_eq!(card_size(0, 0), (224.0, 126.0));
    }

    #[test]
    fn the_starting_grid_never_overlaps() {
        let sizes: Vec<_> = (0..500)
            .map(|i| card_size(1000 + (i * 37 % 3000), 800 + (i * 53 % 2000)))
            .collect();
        let rects = starting_grid(&sizes);
        assert_eq!(rects.len(), 500);
        for (i, a) in rects.iter().enumerate() {
            for b in &rects[i + 1..] {
                assert!(!a.intersects(b), "{a:?} overlaps {b:?}");
            }
        }
        let bounds = Rect::bounds(rects.iter().copied()).unwrap();
        let aspect = bounds.w / bounds.h;
        assert!((1.0..2.6).contains(&aspect), "aspect {aspect}");
    }

    #[test]
    fn pile_members_sit_inside_their_frame() {
        let members = vec![(224.0, 126.0); 7];
        let (frame, rects) = pile_layout((100.0, 50.0), &members);
        assert_eq!(rects.len(), 7);
        for r in &rects {
            assert!(r.x >= frame.x + PILE_PAD - 1e-9 && r.right() <= frame.right() + 1e-9);
            assert!(r.y >= frame.y + PILE_HEAD_H && r.bottom() <= frame.bottom() + 1e-9);
        }
        // Four to a row for seven cards.
        assert_eq!(rects[3].y, rects[0].y);
        assert!(rects[4].y > rects[0].y);
    }
}
