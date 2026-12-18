//! Light, colour and sharpness as a handful of numbers, applied after the
//! shape. They work on the file's own values at its own depth, so its colour
//! profile stays true, and no setting clips or reverses tones.

use image::{DynamicImage, ImageBuffer, Pixel};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

/// Each from -100 to 100, sharpen from 0; 0 leaves the picture alone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Look {
    pub brightness: i8,
    pub contrast: i8,
    pub highlights: i8,
    pub shadows: i8,
    pub warmth: i8,
    pub saturation: i8,
    pub sharpen: i8,
}

const LUMA: [f32; 3] = [0.2126, 0.7152, 0.0722];
/// Steps of the tone curve's table.
const STEPS: usize = 4096;
/// Rows sharpened together.
const STRIP: usize = 64;

impl Look {
    pub fn is_untouched(&self) -> bool {
        *self == Self::default()
    }

    pub fn is_valid(&self) -> bool {
        let both = [
            self.brightness,
            self.contrast,
            self.highlights,
            self.shadows,
            self.warmth,
            self.saturation,
        ];
        both.iter().all(|v| (-100..=100).contains(v)) && (0..=100).contains(&self.sharpen)
    }

    /// Where the lightness `y` goes: smooth, rising, and fixed at both ends.
    fn tone(&self, y: f32) -> f32 {
        let [brightness, contrast, highlights, shadows] = [
            self.brightness,
            self.contrast,
            self.highlights,
            self.shadows,
        ]
        .map(|v| f32::from(v) / 100.0);
        // How far a bump may go before the curve would turn back.
        let reach = |amount: f32, opens: bool| amount * if opens { 1.8 } else { 0.9 };
        let gain = (brightness * 1.3).exp2();
        let y = y * gain / (1.0 + y * (gain - 1.0));
        let y = y + reach(shadows, shadows > 0.0) * y * (1.0 - y).powi(3);
        let y = y + reach(highlights, highlights < 0.0) * (1.0 - y) * y.powi(3);
        let turn = std::f32::consts::TAU;
        (y - 0.8 * contrast * (turn * y).sin() / turn).clamp(0.0, 1.0)
    }

    /// How much the curve multiplies each lightness, by [`STEPS`].
    fn curve(&self) -> Vec<f32> {
        let at = |step: usize| {
            let y = (step.max(1)) as f32 / STEPS as f32;
            self.tone(y) / y
        };
        // One past the end, for the step between two entries.
        (0..=STEPS + 1).map(|step| at(step.min(STEPS))).collect()
    }

    /// Applies it to `image`, which shows a picture whose longer side, before
    /// any crop, has `edge` pixels.
    pub fn apply(&self, image: DynamicImage, edge: u32) -> Result<DynamicImage, String> {
        if self.is_untouched() {
            return Ok(image);
        }
        Ok(match image {
            DynamicImage::ImageLuma8(b) => self.run(b, edge).into(),
            DynamicImage::ImageLumaA8(b) => self.run(b, edge).into(),
            DynamicImage::ImageRgb8(b) => self.run(b, edge).into(),
            DynamicImage::ImageRgba8(b) => self.run(b, edge).into(),
            DynamicImage::ImageLuma16(b) => self.run(b, edge).into(),
            DynamicImage::ImageLumaA16(b) => self.run(b, edge).into(),
            DynamicImage::ImageRgb16(b) => self.run(b, edge).into(),
            DynamicImage::ImageRgba16(b) => self.run(b, edge).into(),
            _ => return Err("This picture's light and colour can't be changed".into()),
        })
    }

    fn run<P>(
        &self,
        mut image: ImageBuffer<P, Vec<P::Subpixel>>,
        edge: u32,
    ) -> ImageBuffer<P, Vec<P::Subpixel>>
    where
        P: Pixel + Send + Sync,
        P::Subpixel: Sample,
    {
        let channels = P::CHANNEL_COUNT as usize;
        let colours = channels - usize::from(P::HAS_ALPHA);
        let row = image.width() as usize * channels;
        if row == 0 {
            return image;
        }
        let plain = Self {
            sharpen: 0,
            ..Self::default()
        };
        if (Self {
            sharpen: 0,
            ..*self
        }) != plain
        {
            let curve = self.curve();
            let grade = Grade {
                curve: &curve,
                saturation: 1.0 + f32::from(self.saturation) / 100.0,
                warm: warm(self.warmth),
            };
            image.par_chunks_mut(row).for_each(|line| {
                for pixel in line.chunks_exact_mut(channels) {
                    grade.pixel(&mut pixel[..colours]);
                }
            });
        }
        if self.sharpen > 0 {
            let (width, height) = image.dimensions();
            let sharper = sharpen(
                &image,
                (width as usize, height as usize),
                (channels, colours),
                f32::from(self.sharpen) / 100.0 * 1.6,
                (edge as f32 / 2600.0).clamp(0.5, 4.0),
            );
            image = ImageBuffer::from_raw(width, height, sharper)
                .expect("the buffer has the picture's size");
        }
        image
    }
}

/// What the colours are multiplied with. Nothing is raised, so nothing clips
/// and white takes the tint too.
fn warm(warmth: i8) -> [f32; 3] {
    let amount = f32::from(warmth) / 100.0;
    if amount >= 0.0 {
        [1.0, 1.0 - 0.06 * amount, 1.0 - 0.3 * amount]
    } else {
        [1.0 + 0.24 * amount, 1.0 + 0.05 * amount, 1.0]
    }
}

struct Grade<'a> {
    curve: &'a [f32],
    saturation: f32,
    warm: [f32; 3],
}

impl Grade<'_> {
    fn gain(&self, y: f32) -> f32 {
        let at = y * STEPS as f32;
        let step = (at as usize).min(STEPS);
        let part = at - step as f32;
        self.curve[step] * (1.0 - part) + self.curve[step + 1] * part
    }

    #[inline]
    fn pixel<S: Sample>(&self, pixel: &mut [S]) {
        let [red, green, blue] = pixel else {
            for value in pixel {
                let y = value.unit();
                *value = S::of(y * self.gain(y));
            }
            return;
        };
        let rgb = [
            red.unit() * self.warm[0],
            green.unit() * self.warm[1],
            blue.unit() * self.warm[2],
        ];
        let y = luma(rgb);
        let gain = self.gain(y);
        let toned = y * gain;
        let apart = rgb.map(|c| (c * gain - toned) * self.saturation);
        // A colour that doesn't fit moves straight towards its grey, so its
        // hue and lightness stay.
        let most = apart[0].max(apart[1]).max(apart[2]);
        let least = apart[0].min(apart[1]).min(apart[2]);
        let mut fit = 1.0f32;
        if toned + most > 1.0 {
            fit = fit.min((1.0 - toned) / most);
        }
        if toned + least < 0.0 {
            fit = fit.min(toned / -least);
        }
        *red = S::of(toned + apart[0] * fit);
        *green = S::of(toned + apart[1] * fit);
        *blue = S::of(toned + apart[2] * fit);
    }
}

#[inline]
fn luma(rgb: [f32; 3]) -> f32 {
    rgb[0] * LUMA[0] + rgb[1] * LUMA[1] + rgb[2] * LUMA[2]
}

/// An unsharp mask on lightness alone, so edges get no coloured fringe.
fn sharpen<S: Sample>(
    source: &[S],
    (width, height): (usize, usize),
    (channels, colours): (usize, usize),
    amount: f32,
    sigma: f32,
) -> Vec<S> {
    let reach = (sigma * 2.5).ceil() as usize;
    let mut kernel: Vec<f32> = (0..=reach)
        .map(|i| (-((i * i) as f32) / (2.0 * sigma * sigma)).exp())
        .collect();
    let sum = kernel[0] + 2.0 * kernel[1..].iter().sum::<f32>();
    kernel.iter_mut().for_each(|k| *k /= sum);
    let row = width * channels;
    let mut out = source.to_vec();
    out.par_chunks_mut(row * STRIP)
        .enumerate()
        .for_each(|(strip, lines)| {
            let top = strip * STRIP;
            let rows = lines.len() / row;
            // Lightness of these rows and those around them, and the same
            // blurred along each row.
            let many = rows + 2 * reach;
            let mut light = vec![0f32; width * many];
            let mut blurred = vec![0f32; width * many];
            let mut padded = vec![0f32; width + 2 * reach];
            for i in 0..many {
                let y = (top + i).saturating_sub(reach).min(height - 1);
                let line = &source[y * row..(y + 1) * row];
                let own = &mut light[i * width..(i + 1) * width];
                for (value, pixel) in own.iter_mut().zip(line.chunks_exact(channels)) {
                    *value = match colours {
                        3 => luma([pixel[0].unit(), pixel[1].unit(), pixel[2].unit()]),
                        _ => pixel[0].unit(),
                    };
                }
                padded[reach..reach + width].copy_from_slice(own);
                padded[..reach].fill(own[0]);
                padded[reach + width..].fill(own[width - 1]);
                let line = &mut blurred[i * width..(i + 1) * width];
                for (x, value) in line.iter_mut().enumerate() {
                    *value = padded[x + reach] * kernel[0];
                }
                for (k, weight) in kernel.iter().enumerate().skip(1) {
                    for (x, value) in line.iter_mut().enumerate() {
                        *value += (padded[x + reach - k] + padded[x + reach + k]) * weight;
                    }
                }
            }
            let mut soft = vec![0f32; width];
            for (i, line) in lines.chunks_exact_mut(row).enumerate() {
                let at = |i: usize| &blurred[i * width..(i + 1) * width];
                let middle = i + reach;
                for (value, centre) in soft.iter_mut().zip(at(middle)) {
                    *value = centre * kernel[0];
                }
                for (k, weight) in kernel.iter().enumerate().skip(1) {
                    let (above, below) = (at(middle - k), at(middle + k));
                    for ((value, a), b) in soft.iter_mut().zip(above).zip(below) {
                        *value += (a + b) * weight;
                    }
                }
                let own = &light[middle * width..(middle + 1) * width];
                for ((pixel, y), soft) in line.chunks_exact_mut(channels).zip(own).zip(&soft) {
                    let edge = y - soft;
                    // Grain is left alone, and hard edges get no halo.
                    let edge = edge * edge.abs() / (edge.abs() + 0.008);
                    let lift = (edge * amount).clamp(-0.12, 0.12);
                    for value in &mut pixel[..colours] {
                        *value = S::of(value.unit() + lift);
                    }
                }
            }
        });
    out
}

/// A stored value as a number from 0 to 1.
trait Sample: Copy + Send + Sync {
    fn unit(self) -> f32;
    fn of(unit: f32) -> Self;
}

impl Sample for u8 {
    #[inline]
    fn unit(self) -> f32 {
        f32::from(self) / 255.0
    }
    #[inline]
    fn of(unit: f32) -> Self {
        (unit * 255.0 + 0.5) as u8
    }
}

impl Sample for u16 {
    #[inline]
    fn unit(self) -> f32 {
        f32::from(self) / 65535.0
    }
    #[inline]
    fn of(unit: f32) -> Self {
        (unit * 65535.0 + 0.5) as u16
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{GrayImage, Rgb, RgbImage, Rgba, RgbaImage};

    fn all(set: impl Fn(&mut Look, i8)) -> Vec<Look> {
        [-100, -60, -20, 20, 60, 100]
            .into_iter()
            .map(|value| {
                let mut look = Look::default();
                set(&mut look, value);
                look
            })
            .collect()
    }

    fn ramp() -> DynamicImage {
        ImageBuffer::<image::Luma<u16>, _>::from_fn(4096, 1, |x, _| image::Luma([(x * 16) as u16]))
            .into()
    }

    #[test]
    fn tones_stay_in_order_and_keep_black_and_white() {
        let mut looks = all(|l, v| l.brightness = v);
        looks.extend(all(|l, v| l.contrast = v));
        looks.extend(all(|l, v| l.highlights = v));
        looks.extend(all(|l, v| l.shadows = v));
        looks.push(Look {
            brightness: -100,
            contrast: 100,
            highlights: -100,
            shadows: 100,
            ..Default::default()
        });
        for look in looks {
            assert!(look.is_valid());
            assert!(look.tone(0.0).abs() < 1e-6 && (look.tone(1.0) - 1.0).abs() < 1e-6);
            let shown = look.apply(ramp(), 4096).unwrap().into_luma16();
            let values: Vec<u16> = shown.into_raw();
            assert!(values.windows(2).all(|w| w[0] <= w[1]), "{look:?}");
        }
    }

    #[test]
    fn every_slider_goes_the_way_it_says() {
        let grey = |look: Look, value: u8| {
            let image = GrayImage::from_pixel(1, 1, image::Luma([value]));
            look.apply(image.into(), 1).unwrap().into_luma8()[(0, 0)].0[0]
        };
        let rgb = |look: Look, value: [u8; 3]| {
            let image = RgbImage::from_pixel(1, 1, Rgb(value));
            look.apply(image.into(), 1).unwrap().into_rgb8()[(0, 0)].0
        };
        let on = |set: fn(&mut Look)| {
            let mut look = Look::default();
            set(&mut look);
            look
        };
        assert!(grey(on(|l| l.brightness = 50), 100) > 120);
        assert!(grey(on(|l| l.brightness = -50), 100) < 80);
        let contrast = on(|l| l.contrast = 60);
        assert!(grey(contrast, 60) < 50 && grey(contrast, 195) > 205);
        let shadows = on(|l| l.shadows = 60);
        assert!(grey(shadows, 40) > 55 && grey(shadows, 230) < 233);
        let highlights = on(|l| l.highlights = -60);
        assert!(grey(highlights, 215) < 200 && grey(highlights, 25) > 23);
        let [r, _, b] = rgb(on(|l| l.warmth = 50), [255, 255, 255]);
        assert!(r == 255 && b < 225);
        let [r, _, b] = rgb(on(|l| l.warmth = -50), [255, 255, 255]);
        assert!(r < 230 && b == 255);
        let [r, g, b] = rgb(on(|l| l.saturation = -100), [200, 80, 40]);
        assert!(r == g && g == b);
        let vivid = rgb(on(|l| l.saturation = 50), [150, 100, 90]);
        assert!(vivid[0] > 160 && vivid[2] < 88, "{vivid:?}");
        // A colour at the edge keeps its hue instead of clipping.
        let full = rgb(on(|l| l.saturation = 100), [255, 128, 0]);
        assert!((i32::from(full[1]) - 128).abs() <= 2, "{full:?}");
    }

    #[test]
    fn untouched_is_exact_and_transparency_stays() {
        let image = RgbaImage::from_fn(40, 30, |x, y| {
            Rgba([(x * 6) as u8, (y * 8) as u8, 77, (x * 5) as u8])
        });
        let same = Look::default().apply(image.clone().into(), 40).unwrap();
        assert_eq!(same.into_rgba8(), image);
        let look = Look {
            brightness: 30,
            saturation: 40,
            sharpen: 80,
            ..Default::default()
        };
        let shown = look.apply(image.clone().into(), 40).unwrap().into_rgba8();
        assert_ne!(shown, image);
        assert!(image
            .pixels()
            .zip(shown.pixels())
            .all(|(a, b)| a[3] == b[3]));
    }

    #[test]
    fn sharpening_lifts_edges_and_leaves_flat_parts_alone() {
        let image = GrayImage::from_fn(200, 150, |x, _| {
            image::Luma([if x < 100 { 90 } else { 160 }])
        });
        let look = Look {
            sharpen: 100,
            ..Default::default()
        };
        let shown = look.apply(image.clone().into(), 2600).unwrap().into_luma8();
        for y in [0, 63, 64, 149] {
            assert_eq!((shown[(20, y)][0], shown[(180, y)][0]), (90, 160));
            assert!(shown[(99, y)][0] < 85 && shown[(100, y)][0] > 165);
        }
    }

    /// Not a pass/fail gate: prints what one preview costs. Run in release.
    #[test]
    #[ignore = "benchmark"]
    fn look_benchmark_report() {
        let image: DynamicImage = RgbaImage::from_fn(2048, 1280, |x, y| {
            Rgba([(x / 8) as u8, (y / 5) as u8, ((x ^ y) & 255) as u8, 255])
        })
        .into();
        for (name, sharpen) in [("tones", 0), ("tones + sharpen", 60)] {
            let look = Look {
                brightness: 20,
                contrast: 15,
                warmth: 10,
                saturation: 20,
                sharpen,
                ..Default::default()
            };
            let mut times: Vec<_> = (0..20)
                .map(|_| {
                    let image = image.clone();
                    let started = std::time::Instant::now();
                    std::hint::black_box(look.apply(image, 2048).unwrap());
                    started.elapsed().as_secs_f64() * 1000.0
                })
                .collect();
            times.sort_by(f64::total_cmp);
            eprintln!(
                "look-bench {name}: p50 {:.1} p95 {:.1} ms",
                times[10], times[18]
            );
        }
    }
}
