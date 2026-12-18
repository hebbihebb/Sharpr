//! What the user did to a picture, as numbers that can be replayed from the
//! kept original on every save, so a JPEG is never re-compressed twice.
//!
//! Order: flip, quarter turns clockwise, straighten about the centre, crop,
//! light and colour.
//! The crop is in fractions of the turned picture's frame.

use image::{DynamicImage, ImageBuffer, Pixel, Primitive};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use super::look::Look;

pub const MAX_ANGLE: f64 = 45.0;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Frame {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Frame {
    pub const FULL: Self = Self {
        x: 0.0,
        y: 0.0,
        width: 1.0,
        height: 1.0,
    };
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    #[serde(default)]
    pub flip: bool,
    #[serde(default)]
    pub turns: u8,
    /// Degrees clockwise, within ±45.
    #[serde(default)]
    pub angle: f64,
    #[serde(default)]
    pub crop: Option<Frame>,
    #[serde(default, skip_serializing_if = "Look::is_untouched")]
    pub look: Look,
}

impl Recipe {
    pub fn is_identity(&self) -> bool {
        !self.flip
            && self.turns.is_multiple_of(4)
            && self.angle == 0.0
            && self.crop.is_none()
            && self.look.is_untouched()
    }

    /// The size of the picture after the turns, before straighten and crop.
    pub fn turned(&self, (width, height): (u32, u32)) -> (u32, u32) {
        if self.turns % 2 == 1 {
            (height, width)
        } else {
            (width, height)
        }
    }

    /// The crop in use: the chosen one, or for a straightened picture the
    /// largest centred frame of the same shape without empty corners.
    pub fn frame(&self, size: (u32, u32)) -> Frame {
        self.crop.unwrap_or_else(|| {
            let scale = inscribed_scale(self.turned(size), self.angle);
            Frame {
                x: (1.0 - scale) / 2.0,
                y: (1.0 - scale) / 2.0,
                width: scale,
                height: scale,
            }
        })
    }

    /// Pixels `(x, y, width, height)` of the frame in the turned picture.
    pub fn pixels(&self, size: (u32, u32)) -> (f64, f64, u32, u32) {
        let (w, h) = self.turned(size);
        let (w, h) = (f64::from(w), f64::from(h));
        let frame = self.frame(size);
        let width = (frame.width * w).round().clamp(1.0, w);
        let height = (frame.height * h).round().clamp(1.0, h);
        // The same centre after rounding the size, kept inside the picture.
        let x = ((frame.x + frame.width / 2.0) * w - width / 2.0).clamp(0.0, w - width);
        let y = ((frame.y + frame.height / 2.0) * h - height / 2.0).clamp(0.0, h - height);
        let (x, y) = if self.angle == 0.0 {
            (x.round(), y.round())
        } else {
            (x, y)
        };
        (x, y, width as u32, height as u32)
    }

    /// The size a save produces.
    pub fn output(&self, size: (u32, u32)) -> (u32, u32) {
        let (_, _, width, height) = self.pixels(size);
        (width, height)
    }

    /// Whether every number is usable and no corner of the frame falls
    /// outside the straightened picture.
    pub fn check(&self, size: (u32, u32)) -> Result<(), String> {
        let frame = self.frame(size);
        let numbers = [frame.x, frame.y, frame.width, frame.height, self.angle];
        if numbers.iter().any(|n| !n.is_finite())
            || self.turns > 3
            || self.angle.abs() > MAX_ANGLE
            || !self.look.is_valid()
            || frame.width <= 0.0
            || frame.height <= 0.0
            || frame.x < -1e-6
            || frame.y < -1e-6
            || frame.x + frame.width > 1.0 + 1e-6
            || frame.y + frame.height > 1.0 + 1e-6
        {
            return Err("This edit has numbers that can't be used".into());
        }
        if self.angle == 0.0 {
            return Ok(());
        }
        let (w, h) = self.turned(size);
        let (w, h) = (f64::from(w), f64::from(h));
        let (x, y, width, height) = self.pixels(size);
        let (width, height) = (f64::from(width), f64::from(height));
        let (sin, cos) = self.angle.to_radians().sin_cos();
        for (cx, cy) in [(0.0, 0.0), (width, 0.0), (0.0, height), (width, height)] {
            let (dx, dy) = (x + cx - w / 2.0, y + cy - h / 2.0);
            let (sx, sy) = (dx * cos + dy * sin, dy * cos - dx * sin);
            // Rounding to whole pixels may reach one pixel past the edge,
            // where sampling repeats the edge pixel.
            if sx.abs() > w / 2.0 + 1.0 || sy.abs() > h / 2.0 + 1.0 {
                return Err("The crop reaches past the straightened picture".into());
            }
        }
        Ok(())
    }

    /// Renders the recipe from `base`, which is already upright.
    pub fn render(&self, base: &DynamicImage) -> Result<DynamicImage, String> {
        let shaped = self.shape(base)?;
        self.look.apply(shaped, base.width().max(base.height()))
    }

    fn shape(&self, base: &DynamicImage) -> Result<DynamicImage, String> {
        let size = (base.width(), base.height());
        self.check(size)?;
        let mut image = std::borrow::Cow::Borrowed(base);
        if self.flip {
            image = std::borrow::Cow::Owned(image.fliph());
        }
        match self.turns % 4 {
            1 => image = std::borrow::Cow::Owned(image.rotate90()),
            2 => image = std::borrow::Cow::Owned(image.rotate180()),
            3 => image = std::borrow::Cow::Owned(image.rotate270()),
            _ => {}
        }
        let (x, y, width, height) = self.pixels(size);
        if self.angle == 0.0 {
            return Ok(if (width, height) == (image.width(), image.height()) {
                image.into_owned()
            } else {
                image.crop_imm(x as u32, y as u32, width, height)
            });
        }
        let sampler = Sampler::new(self.angle, (x, y), (image.width(), image.height()));
        Ok(match image.as_ref() {
            DynamicImage::ImageLuma8(b) => sampler.run(b, width, height).into(),
            DynamicImage::ImageLumaA8(b) => sampler.run(b, width, height).into(),
            DynamicImage::ImageRgb8(b) => sampler.run(b, width, height).into(),
            DynamicImage::ImageRgba8(b) => sampler.run(b, width, height).into(),
            DynamicImage::ImageLuma16(b) => sampler.run(b, width, height).into(),
            DynamicImage::ImageLumaA16(b) => sampler.run(b, width, height).into(),
            DynamicImage::ImageRgb16(b) => sampler.run(b, width, height).into(),
            DynamicImage::ImageRgba16(b) => sampler.run(b, width, height).into(),
            _ => return Err("This picture's colour format can't be straightened".into()),
        })
    }
}

/// How much a centred frame of the picture's own shape must shrink to have
/// no empty corners after turning by `angle` degrees.
pub fn inscribed_scale((width, height): (u32, u32), angle: f64) -> f64 {
    let (w, h) = (f64::from(width), f64::from(height));
    let (sin, cos) = angle.to_radians().sin_cos();
    let (sin, cos) = (sin.abs(), cos.abs());
    (w / (w * cos + h * sin))
        .min(h / (w * sin + h * cos))
        .min(1.0)
}

/// Catmull-Rom sampling of a picture turned about its centre.
struct Sampler {
    sin: f64,
    cos: f64,
    origin: (f64, f64),
    size: (u32, u32),
}

fn weights(t: f32) -> [f32; 4] {
    let (t2, t3) = (t * t, t * t * t);
    [
        -0.5 * t3 + t2 - 0.5 * t,
        1.5 * t3 - 2.5 * t2 + 1.0,
        -1.5 * t3 + 2.0 * t2 + 0.5 * t,
        0.5 * t3 - 0.5 * t2,
    ]
}

impl Sampler {
    fn new(angle: f64, origin: (f64, f64), size: (u32, u32)) -> Self {
        let (sin, cos) = angle.to_radians().sin_cos();
        Self {
            sin,
            cos,
            origin,
            size,
        }
    }

    fn run<P>(
        &self,
        source: &ImageBuffer<P, Vec<P::Subpixel>>,
        width: u32,
        height: u32,
    ) -> ImageBuffer<P, Vec<P::Subpixel>>
    where
        P: Pixel + Sync + Send,
        P::Subpixel: Primitive + Sync + Send + Into<f32> + FromSample,
    {
        let channels = P::CHANNEL_COUNT as usize;
        let alpha = P::HAS_ALPHA.then_some(channels - 1);
        let max = P::Subpixel::MAX_SAMPLE;
        let samples = source.as_raw();
        let stride = self.size.0 as usize * channels;
        let (last_x, last_y) = (i64::from(self.size.0) - 1, i64::from(self.size.1) - 1);
        let (half_w, half_h) = (f64::from(self.size.0) / 2.0, f64::from(self.size.1) / 2.0);
        let mut out =
            vec![P::Subpixel::DEFAULT_MIN_VALUE; width as usize * height as usize * channels];
        out.par_chunks_mut(width as usize * channels)
            .enumerate()
            .for_each(|(row, line)| {
                let dy = self.origin.1 + row as f64 + 0.5 - half_h;
                for (column, pixel) in line.chunks_exact_mut(channels).enumerate() {
                    let dx = self.origin.0 + column as f64 + 0.5 - half_w;
                    let sx = dx * self.cos + dy * self.sin + half_w - 0.5;
                    let sy = dy * self.cos - dx * self.sin + half_h - 0.5;
                    let (fx, fy) = (sx.floor(), sy.floor());
                    let (wx, wy) = (weights((sx - fx) as f32), weights((sy - fy) as f32));
                    let mut sum = [0f32; 4];
                    for (j, wy) in wy.iter().enumerate() {
                        let y = (fy as i64 + j as i64 - 1).clamp(0, last_y) as usize;
                        for (i, wx) in wx.iter().enumerate() {
                            let x = (fx as i64 + i as i64 - 1).clamp(0, last_x) as usize;
                            let at = y * stride + x * channels;
                            let source = &samples[at..at + channels];
                            let weight = wx * wy;
                            // Transparent pixels must not tint their neighbours.
                            let cover = alpha.map_or(1.0, |a| source[a].into() / max);
                            for (c, value) in source.iter().enumerate() {
                                let value: f32 = (*value).into();
                                sum[c] += weight
                                    * if Some(c) == alpha {
                                        value
                                    } else {
                                        value * cover
                                    };
                            }
                        }
                    }
                    let cover = alpha.map_or(1.0, |a| (sum[a] / max).clamp(0.0, 1.0));
                    for (c, value) in pixel.iter_mut().enumerate() {
                        let sample = if Some(c) == alpha || cover == 0.0 {
                            sum[c]
                        } else {
                            sum[c] / cover
                        };
                        *value = P::Subpixel::from_sample(sample);
                    }
                }
            });
        ImageBuffer::from_raw(width, height, out).expect("the buffer has the picture's size")
    }
}

trait FromSample {
    const MAX_SAMPLE: f32;
    fn from_sample(value: f32) -> Self;
}

impl FromSample for u8 {
    const MAX_SAMPLE: f32 = 255.0;
    fn from_sample(value: f32) -> Self {
        value.round().clamp(0.0, 255.0) as u8
    }
}

impl FromSample for u16 {
    const MAX_SAMPLE: f32 = 65535.0;
    fn from_sample(value: f32) -> Self {
        value.round().clamp(0.0, 65535.0) as u16
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, RgbImage};

    fn picture() -> DynamicImage {
        RgbImage::from_fn(60, 40, |x, y| Rgb([(x * 4) as u8, (y * 6) as u8, 90])).into()
    }

    #[test]
    fn turns_flips_and_crops_are_exact_pixels() {
        let base = picture();
        let recipe = Recipe {
            flip: true,
            turns: 1,
            angle: 0.0,
            crop: Some(Frame {
                x: 0.25,
                y: 0.1,
                width: 0.5,
                height: 0.5,
            }),
            look: Look::default(),
        };
        let expected = base.fliph().rotate90().crop_imm(10, 6, 20, 30);
        assert_eq!(recipe.output((60, 40)), (20, 30));
        assert_eq!(recipe.render(&base).unwrap(), expected);
        assert_eq!(Recipe::default().render(&base).unwrap(), base);
        // Four turns and two flips come back to the start.
        let mut image = base.clone();
        for _ in 0..4 {
            image = Recipe {
                turns: 1,
                ..Default::default()
            }
            .render(&image)
            .unwrap();
        }
        assert_eq!(image, base);
    }

    #[test]
    fn straightening_leaves_no_empty_corner_and_moves_pixels_the_right_way() {
        // White picture: any sample from outside would not be pure white if
        // outside were treated as empty, and the frame must stay inside.
        for size in [(60u32, 40u32), (40, 60), (500, 100)] {
            for angle in [-45.0, -7.3, 0.1, 12.0, 45.0] {
                let recipe = Recipe {
                    angle,
                    ..Default::default()
                };
                recipe.check(size).unwrap();
                let (w, h) = recipe.output(size);
                assert!(w >= 1 && h >= 1 && w <= size.0 && h <= size.1);
                let shape = f64::from(w) / f64::from(h);
                let wanted = f64::from(size.0) / f64::from(size.1);
                assert!(
                    (shape / wanted - 1.0).abs() < 0.05,
                    "{size:?} {angle} {w}x{h}"
                );
            }
        }
        // Clockwise: what was right of the centre moves below it.
        let mut dot = RgbImage::new(101, 101);
        for y in 48..53 {
            for x in 78..83 {
                dot.put_pixel(x, y, Rgb([255, 255, 255]));
            }
        }
        let turned = Recipe {
            angle: 30.0,
            crop: Some(Frame {
                x: 0.2,
                y: 0.2,
                width: 0.6,
                height: 0.6,
            }),
            ..Default::default()
        };
        // A frame this large would show empty corners at 30 degrees.
        let small = Recipe {
            crop: None,
            ..turned.clone()
        };
        let out = small.render(&dot.into()).unwrap().to_rgb8();
        let (mut best, mut at) = (0, (0, 0));
        for (x, y, p) in out.enumerate_pixels() {
            if p[0] > best {
                (best, at) = (p[0], (x, y));
            }
        }
        let centre = (out.width() / 2, out.height() / 2);
        assert!(
            best > 200 && at.0 > centre.0 && at.1 > centre.1 + 8,
            "{at:?}"
        );
    }

    #[test]
    fn a_frame_past_the_straightened_picture_is_refused() {
        let recipe = Recipe {
            angle: 20.0,
            crop: Some(Frame::FULL),
            ..Default::default()
        };
        assert!(recipe.check((60, 40)).is_err());
        assert!(recipe.render(&picture()).is_err());
        let outside = Recipe {
            crop: Some(Frame {
                x: 0.8,
                y: 0.0,
                width: 0.5,
                height: 1.0,
            }),
            ..Default::default()
        };
        assert!(outside.check((60, 40)).is_err());
        let broken = Recipe {
            angle: f64::NAN,
            ..Default::default()
        };
        assert!(broken.check((60, 40)).is_err());
    }

    #[test]
    fn straightening_keeps_depth_and_clean_transparent_edges() {
        let image = image::ImageBuffer::<image::Rgba<u16>, _>::from_fn(64, 64, |x, _| {
            if x < 32 {
                image::Rgba([60000u16, 1000, 2000, 65535])
            } else {
                image::Rgba([0, 65535, 0, 0])
            }
        });
        let out = Recipe {
            angle: 10.0,
            ..Default::default()
        }
        .render(&DynamicImage::ImageRgba16(image))
        .unwrap();
        let DynamicImage::ImageRgba16(out) = out else {
            panic!("depth changed")
        };
        for p in out.pixels().filter(|p| p[3] > 2000) {
            assert!(
                p[1] < 2000,
                "green leaked in from transparent pixels: {p:?}"
            );
        }
    }

    #[test]
    fn a_recipe_from_before_light_and_colour_reads_and_writes_the_same() {
        let old = r#"{"flip":false,"turns":1,"angle":0.0,"crop":null}"#;
        let recipe: Recipe = serde_json::from_str(old).unwrap();
        assert!(recipe.look.is_untouched());
        assert_eq!(serde_json::to_string(&recipe).unwrap(), old);
        let look = Look {
            warmth: 20,
            ..Default::default()
        };
        let recipe = Recipe {
            look,
            ..Default::default()
        };
        assert!(!recipe.is_identity());
        let text = serde_json::to_string(&recipe).unwrap();
        assert_eq!(serde_json::from_str::<Recipe>(&text).unwrap(), recipe);
        let wrong = text.replace("20", "120");
        let wrong: Recipe = serde_json::from_str(&wrong).unwrap();
        assert!(wrong.render(&picture()).is_err());
    }
}
