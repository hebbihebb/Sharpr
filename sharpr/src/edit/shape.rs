//! The shape being edited: a [`Recipe`] in whole pixels, with the rules that
//! keep a selection valid while the picture is turned, flipped, straightened
//! and dragged. Pure geometry, so it is tested without GTK.

use super::look::Look;
use super::recipe::{Frame, Recipe};
use crate::export::{reduce_aspect, CropRect};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Shape {
    pub flip: bool,
    /// Quarter turns clockwise, 0–3.
    pub turns: u8,
    /// Degrees clockwise.
    pub angle: f64,
    /// The selection in pixels of the turned picture, if there is one.
    pub rect: Option<CropRect>,
    /// Travels with the shape, so one undo history and one save cover both.
    pub look: Look,
}

type Size = (u32, u32);

impl Shape {
    pub fn from_recipe(recipe: &Recipe, base: Size) -> Self {
        let rect = recipe.crop.map(|_| {
            let (x, y, width, height) = recipe.pixels(base);
            CropRect {
                x: x.round() as u32,
                y: y.round() as u32,
                width,
                height,
            }
        });
        Self {
            flip: recipe.flip,
            turns: recipe.turns % 4,
            angle: recipe.angle,
            rect,
            look: recipe.look,
        }
    }

    /// The same shape as numbers to save. A selection of the whole picture
    /// is no crop at all.
    pub fn recipe(&self, base: Size) -> Recipe {
        let (w, h) = self.dims(base);
        let whole = CropRect {
            x: 0,
            y: 0,
            width: w,
            height: h,
        };
        Recipe {
            flip: self.flip,
            turns: self.turns,
            angle: self.angle,
            look: self.look,
            crop: self
                .rect
                .filter(|rect| self.angle != 0.0 || *rect != whole)
                .map(|rect| Frame {
                    x: f64::from(rect.x) / f64::from(w),
                    y: f64::from(rect.y) / f64::from(h),
                    width: f64::from(rect.width) / f64::from(w),
                    height: f64::from(rect.height) / f64::from(h),
                }),
        }
    }

    /// Without its light and colour.
    pub fn outline(&self) -> Self {
        Self {
            look: Look::default(),
            ..*self
        }
    }

    /// The size of the turned picture, the space the selection lives in.
    pub fn dims(&self, (w, h): Size) -> Size {
        if self.turns % 2 == 1 {
            (h, w)
        } else {
            (w, h)
        }
    }

    /// The size a save gives.
    pub fn output(&self, base: Size) -> Size {
        self.recipe(base).output(base)
    }

    /// Mirrors what is shown, left to right.
    pub fn flipped(&self, base: Size) -> Self {
        let (w, _) = self.dims(base);
        Self {
            flip: !self.flip,
            turns: (4 - self.turns) % 4,
            angle: -self.angle,
            rect: self.rect.map(|r| CropRect {
                x: w - r.x - r.width,
                ..r
            }),
            look: self.look,
        }
    }

    /// Turns what is shown a quarter, selection included.
    pub fn turned(&self, clockwise: bool, base: Size) -> Self {
        let (w, h) = self.dims(base);
        Self {
            turns: (self.turns + if clockwise { 1 } else { 3 }) % 4,
            rect: self.rect.map(|r| {
                let (x, y) = if clockwise {
                    (h - r.y - r.height, r.x)
                } else {
                    (r.y, w - r.x - r.width)
                };
                CropRect {
                    x,
                    y,
                    width: r.height,
                    height: r.width,
                }
            }),
            ..*self
        }
    }

    /// The same picture straightened by `angle`, its selection kept inside.
    pub fn straightened(&self, angle: f64, aspect: Option<Size>, base: Size) -> Self {
        let next = Self { angle, ..*self };
        Self {
            rect: next.rect.map(|rect| next.settled(rect, aspect, base)),
            ..next
        }
    }

    /// `rect` moved, and if needed shrunk, until no corner is outside the
    /// straightened picture. A fixed `aspect` stays exact.
    pub fn settled(&self, rect: CropRect, aspect: Option<Size>, base: Size) -> CropRect {
        let size = self.dims(base);
        if self.angle == 0.0 {
            return rect;
        }
        let (w, h) = (f64::from(size.0), f64::from(size.1));
        let (sin, cos) = self.angle.to_radians().sin_cos();
        // Half a pixel spare, for the rounding to whole pixels below.
        let (reach_x, reach_y) = (w / 2.0 - 0.5, h / 2.0 - 0.5);
        // How far the selection reaches along the picture's own axes.
        let reach = |rect: CropRect| {
            let (a, b) = (f64::from(rect.width) / 2.0, f64::from(rect.height) / 2.0);
            (a * cos + b * sin.abs(), a * sin.abs() + b * cos)
        };
        let mut rect = rect;
        let (u, v) = reach(rect);
        let scale = (reach_x / u).min(reach_y / v);
        if scale < 1.0 {
            let centre = (
                f64::from(rect.x) + f64::from(rect.width) / 2.0,
                f64::from(rect.y) + f64::from(rect.height) / 2.0,
            );
            let (width, height) = (
                f64::from(rect.width) * scale,
                f64::from(rect.height) * scale,
            );
            (rect.width, rect.height) = match aspect.map(reduce_aspect) {
                Some((a, b)) => {
                    let units = ((width / f64::from(a)) as u32).max(1);
                    (units * a, units * b)
                }
                None => ((width as u32).max(1), (height as u32).max(1)),
            };
            rect.x = (centre.0 - f64::from(rect.width) / 2.0).max(0.0) as u32;
            rect.y = (centre.1 - f64::from(rect.height) / 2.0).max(0.0) as u32;
        }
        let (u, v) = reach(rect);
        let (dx, dy) = (
            f64::from(rect.x) + f64::from(rect.width) / 2.0 - w / 2.0,
            f64::from(rect.y) + f64::from(rect.height) / 2.0 - h / 2.0,
        );
        let (room_x, room_y) = ((reach_x - u).max(0.0), (reach_y - v).max(0.0));
        let sx = (dx * cos + dy * sin).clamp(-room_x, room_x);
        let sy = (dy * cos - dx * sin).clamp(-room_y, room_y);
        let x = sx * cos - sy * sin + w / 2.0 - f64::from(rect.width) / 2.0;
        let y = sx * sin + sy * cos + h / 2.0 - f64::from(rect.height) / 2.0;
        rect.x = (x.round().max(0.0) as u32).min(size.0 - rect.width);
        rect.y = (y.round().max(0.0) as u32).min(size.1 - rect.height);
        rect
    }

    /// The best selection of `ratio`: placed on the untouched picture, where
    /// its subject (`slide`) and clean area (`content`) are known, then taken
    /// through the turns. `None` if the picture is too small.
    pub fn placed(
        &self,
        ratio: Size,
        content: Option<CropRect>,
        slide: impl Fn(Size) -> f64,
        base: Size,
    ) -> Option<CropRect> {
        if !CropRect::fits_aspect(self.dims(base), ratio) {
            return None;
        }
        let upright = if self.turns % 2 == 1 {
            (ratio.1, ratio.0)
        } else {
            ratio
        };
        let rect = CropRect::placed_in(base, content, upright, slide(upright));
        let mut shape = Self {
            rect: Some(rect),
            ..Self::default()
        };
        if self.flip {
            let (w, _) = base;
            shape.rect = Some(CropRect {
                x: w - rect.x - rect.width,
                ..rect
            });
        }
        for _ in 0..self.turns {
            shape = shape.turned(true, base);
        }
        shape.rect.map(|rect| self.settled(rect, Some(ratio), base))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: Size = (400, 300);

    fn rect(x: u32, y: u32, width: u32, height: u32) -> CropRect {
        CropRect {
            x,
            y,
            width,
            height,
        }
    }

    /// What the numbers say must be what the pixels do.
    #[test]
    fn turning_and_flipping_keep_the_same_pixels_selected() {
        let picture: image::DynamicImage = image::RgbImage::from_fn(400, 300, |x, y| {
            image::Rgb([x as u8, y as u8, (x >> 8) as u8 * 100])
        })
        .into();
        let start = Shape {
            rect: Some(rect(30, 40, 120, 80)),
            ..Default::default()
        };
        let seen = |shape: Shape| shape.recipe(BASE).render(&picture).unwrap();
        let selected = seen(start);
        assert_eq!(seen(start.turned(true, BASE)), selected.rotate90());
        assert_eq!(seen(start.turned(false, BASE)), selected.rotate270());
        assert_eq!(seen(start.flipped(BASE)), selected.fliph());
        // In any order, from any state.
        let mut shape = start;
        let mut wanted = selected;
        for step in [0, 1, 1, 2, 0, 2, 2, 1, 0, 0] {
            (shape, wanted) = match step {
                0 => (shape.turned(true, BASE), wanted.rotate90()),
                1 => (shape.flipped(BASE), wanted.fliph()),
                _ => (shape.turned(false, BASE), wanted.rotate270()),
            };
            assert_eq!(seen(shape), wanted);
        }
    }

    #[test]
    fn a_saved_shape_reopens_exactly() {
        for angle in [0.0, 3.4, -12.0] {
            for turns in 0..4 {
                let shape = Shape {
                    flip: turns == 2,
                    turns,
                    angle,
                    rect: None,
                    look: Look {
                        warmth: 20,
                        ..Default::default()
                    },
                };
                let shape = Shape {
                    rect: shape.placed((16, 9), None, |_| 0.3, BASE),
                    ..shape
                };
                let recipe = shape.recipe(BASE);
                recipe.check(BASE).unwrap();
                assert_eq!(Shape::from_recipe(&recipe, BASE), shape);
                let r = shape.rect.unwrap();
                assert_eq!(shape.output(BASE), (r.width, r.height));
            }
        }
        let whole = Shape {
            rect: Some(rect(0, 0, 400, 300)),
            ..Default::default()
        };
        assert!(whole.recipe(BASE).is_identity());
    }

    #[test]
    fn a_straightened_selection_never_shows_an_empty_corner() {
        for angle in [-15.0, -4.2, 0.1, 7.0, 15.0] {
            for start in [
                rect(0, 0, 400, 300),
                rect(0, 0, 160, 90),
                rect(240, 210, 160, 90),
                rect(380, 280, 16, 16),
                rect(0, 120, 400, 60),
            ] {
                for aspect in [None, Some((start.width, start.height))] {
                    let shape = Shape {
                        rect: Some(start),
                        ..Default::default()
                    }
                    .straightened(angle, aspect, BASE);
                    let settled = shape.rect.unwrap();
                    shape.recipe(BASE).check(BASE).unwrap();
                    assert!(settled.fits(BASE));
                    if let Some((a, b)) = aspect {
                        assert_eq!(settled.width * b, settled.height * a);
                    }
                    // Settling again changes nothing.
                    let again = shape.settled(settled, aspect, BASE);
                    assert!(
                        again.x.abs_diff(settled.x) <= 1
                            && again.y.abs_diff(settled.y) <= 1
                            && again.width.abs_diff(settled.width) <= 1
                    );
                }
            }
        }
    }

    #[test]
    fn a_ratio_lands_on_the_subject_whichever_way_the_picture_is_turned() {
        // The subject sits near the right edge.
        let slide = |_| 0.9;
        let upright = Shape::default().placed((1, 1), None, slide, BASE).unwrap();
        assert_eq!(upright, rect(90, 0, 300, 300));
        let flipped = Shape {
            flip: true,
            ..Default::default()
        };
        assert_eq!(
            flipped.placed((1, 1), None, slide, BASE).unwrap(),
            rect(10, 0, 300, 300)
        );
        let turned = Shape {
            turns: 1,
            ..Default::default()
        };
        assert_eq!(
            turned.placed((1, 1), None, slide, BASE).unwrap(),
            rect(0, 90, 300, 300)
        );
        assert_eq!(
            Shape::default().placed((16, 9), None, slide, (10, 10)),
            None
        );
    }
}
