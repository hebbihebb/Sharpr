//! Deterministic bars/borders detection and OKLab perceptual brightness (D63).
//!
//! Runs over cached 160 px thumbnails (~0.1 ms per image, zero full decode on
//! the main path) and persists in the rebuildable `image_look` SQLite table
//! keyed by `(fingerprint, VERSION)`.

use std::path::Path;

/// Method version stored in `image_look`. Bump when measurement rules change.
pub const VERSION: i64 = 1;

/// Minimum border width/height fraction (1.5%) for a uniform edge band to count
/// as a letterbox bar or matte border.
pub const MIN_BORDER_FRAC: f32 = 0.015;
const MAX_BORDER_FRAC: f32 = 0.40;
/// Maximum per-line luminance standard deviation for a solid/uniform bar.
const MAX_LINE_STD: f32 = 0.025;
/// Maximum RGB channel drift from the outermost edge color inside one bar.
const MAX_EDGE_DRIFT: f32 = 0.045;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImageLook {
    pub border_top: f32,
    pub border_bottom: f32,
    pub border_left: f32,
    pub border_right: f32,
    /// Mean perceptual OKLab lightness L in `[0.0, 1.0]`.
    pub brightness_mean: f32,
    /// 10th percentile OKLab L in `[0.0, 1.0]`.
    pub brightness_p10: f32,
    /// 90th percentile OKLab L in `[0.0, 1.0]`.
    pub brightness_p90: f32,
}

impl ImageLook {
    /// Whether any edge carries a uniform bar/border >= 1.5% while leaving a
    /// real interior image (>= 25% of width and height).
    pub fn is_bordered(&self) -> bool {
        let any_bar = self.border_top >= MIN_BORDER_FRAC
            || self.border_bottom >= MIN_BORDER_FRAC
            || self.border_left >= MIN_BORDER_FRAC
            || self.border_right >= MIN_BORDER_FRAC;
        let remain_w = 1.0 - self.border_left - self.border_right;
        let remain_h = 1.0 - self.border_top - self.border_bottom;
        any_bar && remain_w >= 0.25 && remain_h >= 0.25
    }

    /// Integer sort key for `SortField::Brightness` (`0..=10_000`, dark → bright).
    pub fn brightness_sort_key(&self) -> u32 {
        (self.brightness_mean.clamp(0.0, 1.0) * 10_000.0).round() as u32
    }

    /// Normalized `(x, y, width, height)` content frame inside `[0, 1]` when
    /// bordered, suitable for seeding Crop Copy directly onto the content box.
    pub fn content_frame(&self) -> Option<(f64, f64, f64, f64)> {
        if !self.is_bordered() {
            return None;
        }
        let x = f64::from(self.border_left);
        let y = f64::from(self.border_top);
        let w = (1.0 - f64::from(self.border_left) - f64::from(self.border_right)).max(0.01);
        let h = (1.0 - f64::from(self.border_top) - f64::from(self.border_bottom)).max(0.01);
        Some((x, y, w, h))
    }

    /// Plain-language content summary for the Info panel when bordered.
    pub fn info_summary(&self, (width, height): (u32, u32)) -> Option<String> {
        let (_, _, fw, fh) = self.content_frame()?;
        let cw = ((f64::from(width) * fw).round() as u32).max(1);
        let ch = ((f64::from(height) * fh).round() as u32).max(1);
        let tb = self.border_top >= MIN_BORDER_FRAC && self.border_bottom >= MIN_BORDER_FRAC;
        let lr = self.border_left >= MIN_BORDER_FRAC && self.border_right >= MIN_BORDER_FRAC;
        let where_text = match (tb, lr) {
            (true, true) => "border all sides",
            (true, false) => "bars top and bottom",
            (false, true) => "bars left and right",
            (false, false) => "edge border",
        };
        Some(format!("Content {cw}×{ch} · {where_text}"))
    }
}

/// Measures bars/borders and OKLab perceptual brightness from RGBA8 pixels.
pub fn measure_rgba(rgba: &[u8], width: u32, height: u32) -> Option<ImageLook> {
    let w = width as usize;
    let h = height as usize;
    if w < 16 || h < 16 || rgba.len() < w * h * 4 {
        return None;
    }

    let max_y = ((h as f32) * MAX_BORDER_FRAC).floor() as usize;
    let max_x = ((w as f32) * MAX_BORDER_FRAC).floor() as usize;

    let (top_px, top_matte) = scan_horizontal_border(rgba, w, h, true, max_y);
    let (bottom_px, bottom_matte) = scan_horizontal_border(rgba, w, h, false, max_y);
    let (left_px, left_matte) = scan_vertical_border(rgba, w, h, true, max_x);
    let (right_px, right_matte) = scan_vertical_border(rgba, w, h, false, max_x);

    let raw_top = top_px as f32 / h as f32;
    let raw_bottom = bottom_px as f32 / h as f32;
    let raw_left = left_px as f32 / w as f32;
    let raw_right = right_px as f32 / w as f32;

    // A paired edge (letterbox top+bottom or pillarbox left+right) always
    // qualifies; a lone uniform edge (such as a clear sky) only qualifies if
    // it is a near-black or near-white matte bar.
    let paired_tb = raw_top >= MIN_BORDER_FRAC && raw_bottom >= MIN_BORDER_FRAC;
    let paired_lr = raw_left >= MIN_BORDER_FRAC && raw_right >= MIN_BORDER_FRAC;

    let border_top = if raw_top >= MIN_BORDER_FRAC && (paired_tb || top_matte) {
        raw_top
    } else {
        0.0
    };
    let border_bottom = if raw_bottom >= MIN_BORDER_FRAC && (paired_tb || bottom_matte) {
        raw_bottom
    } else {
        0.0
    };
    let border_left = if raw_left >= MIN_BORDER_FRAC && (paired_lr || left_matte) {
        raw_left
    } else {
        0.0
    };
    let border_right = if raw_right >= MIN_BORDER_FRAC && (paired_lr || right_matte) {
        raw_right
    } else {
        0.0
    };

    // OKLab perceptual lightness histogram (256 bins) + exact mean.
    let mut hist = [0u64; 256];
    let mut sum_l = 0.0f64;
    let total = (w * h) as u64;
    for px in rgba[..w * h * 4].as_chunks::<4>().0 {
        let l = srgb_to_oklab_l(px[0], px[1], px[2]);
        sum_l += f64::from(l);
        let bin = (l.clamp(0.0, 1.0) * 255.0).round() as usize;
        hist[bin.min(255)] += 1;
    }

    let brightness_mean = (sum_l / total as f64) as f32;
    let brightness_p10 = histogram_percentile(&hist, total, 0.10);
    let brightness_p90 = histogram_percentile(&hist, total, 0.90);

    Some(ImageLook {
        border_top,
        border_bottom,
        border_left,
        border_right,
        brightness_mean,
        brightness_p10,
        brightness_p90,
    })
}

/// Strictly cached-thumbnail path: never triggers a full image decode on the
/// browse worker or ahead of Real Detail indexing.
pub fn measure_cached_only(path: &Path) -> Option<ImageLook> {
    let (rgba, w, h) = crate::thumbnails::worker::load_cached_rgba(path)?;
    measure_rgba(&rgba, w, h)
}

/// Fast path: measures from the cached 160 px thumbnail when available, falling
/// back to a small oriented decode only when uncached.
pub fn measure_path(path: &Path) -> Option<ImageLook> {
    if let Some(look) = measure_cached_only(path) {
        return Some(look);
    }
    let img = crate::export::decode_oriented(path).ok()?;
    let thumb = img.thumbnail(160, 160).to_rgba8();
    let (w, h) = thumb.dimensions();
    measure_rgba(thumb.as_raw(), w, h)
}

/// Refines a thumbnail-detected border content frame on the full-resolution
/// oriented image so Crop-to-Content trims bars to exact full-resolution pixels.
pub fn refine_content_frame_full(img: &image::DynamicImage) -> Option<(f64, f64, f64, f64)> {
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    measure_rgba(rgba.as_raw(), w, h)?.content_frame()
}

fn line_stats_row(rgba: &[u8], w: usize, y: usize) -> ([f32; 3], f32) {
    let row = &rgba[y * w * 4..(y + 1) * w * 4];
    let mut sum = [0.0f32; 3];
    let mut lum_sum = 0.0f32;
    let mut lum_sq = 0.0f32;
    let n = w as f32;
    for px in row.as_chunks::<4>().0 {
        let r = f32::from(px[0]) / 255.0;
        let g = f32::from(px[1]) / 255.0;
        let b = f32::from(px[2]) / 255.0;
        sum[0] += r;
        sum[1] += g;
        sum[2] += b;
        let y_lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        lum_sum += y_lum;
        lum_sq += y_lum * y_lum;
    }
    let mean_rgb = [sum[0] / n, sum[1] / n, sum[2] / n];
    let mean_l = lum_sum / n;
    let var = (lum_sq / n - mean_l * mean_l).max(0.0);
    (mean_rgb, var.sqrt())
}

fn line_stats_col(rgba: &[u8], w: usize, h: usize, x: usize) -> ([f32; 3], f32) {
    let mut sum = [0.0f32; 3];
    let mut lum_sum = 0.0f32;
    let mut lum_sq = 0.0f32;
    let n = h as f32;
    for y in 0..h {
        let idx = (y * w + x) * 4;
        let r = f32::from(rgba[idx]) / 255.0;
        let g = f32::from(rgba[idx + 1]) / 255.0;
        let b = f32::from(rgba[idx + 2]) / 255.0;
        sum[0] += r;
        sum[1] += g;
        sum[2] += b;
        let y_lum = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        lum_sum += y_lum;
        lum_sq += y_lum * y_lum;
    }
    let mean_rgb = [sum[0] / n, sum[1] / n, sum[2] / n];
    let mean_l = lum_sum / n;
    let var = (lum_sq / n - mean_l * mean_l).max(0.0);
    (mean_rgb, var.sqrt())
}

fn color_close(a: [f32; 3], b: [f32; 3]) -> bool {
    (a[0] - b[0]).abs() <= MAX_EDGE_DRIFT
        && (a[1] - b[1]).abs() <= MAX_EDGE_DRIFT
        && (a[2] - b[2]).abs() <= MAX_EDGE_DRIFT
}

fn is_matte_rgb(rgb: [f32; 3]) -> bool {
    let max_c = rgb[0].max(rgb[1]).max(rgb[2]);
    let min_c = rgb[0].min(rgb[1]).min(rgb[2]);
    (max_c - min_c) <= 0.05 && (max_c <= 0.08 || min_c >= 0.92)
}

fn scan_horizontal_border(
    rgba: &[u8],
    w: usize,
    h: usize,
    from_top: bool,
    max_lines: usize,
) -> (usize, bool) {
    let first_y = if from_top { 0 } else { h - 1 };
    let (ref_rgb, ref_std) = line_stats_row(rgba, w, first_y);
    if ref_std > MAX_LINE_STD {
        return (0, false);
    }
    let mut count = 1usize;
    for step in 1..max_lines {
        let y = if from_top { step } else { h - 1 - step };
        let (rgb, std) = line_stats_row(rgba, w, y);
        if std <= MAX_LINE_STD && color_close(rgb, ref_rgb) {
            count += 1;
        } else {
            break;
        }
    }
    (count, is_matte_rgb(ref_rgb))
}

fn scan_vertical_border(
    rgba: &[u8],
    w: usize,
    h: usize,
    from_left: bool,
    max_lines: usize,
) -> (usize, bool) {
    let first_x = if from_left { 0 } else { w - 1 };
    let (ref_rgb, ref_std) = line_stats_col(rgba, w, h, first_x);
    if ref_std > MAX_LINE_STD {
        return (0, false);
    }
    let mut count = 1usize;
    for step in 1..max_lines {
        let x = if from_left { step } else { w - 1 - step };
        let (rgb, std) = line_stats_col(rgba, w, h, x);
        if std <= MAX_LINE_STD && color_close(rgb, ref_rgb) {
            count += 1;
        } else {
            break;
        }
    }
    (count, is_matte_rgb(ref_rgb))
}

fn histogram_percentile(hist: &[u64; 256], total: u64, frac: f64) -> f32 {
    let target = (total as f64 * frac).ceil() as u64;
    let mut acc = 0u64;
    for (bin, &c) in hist.iter().enumerate() {
        acc += c;
        if acc >= target {
            return bin as f32 / 255.0;
        }
    }
    1.0
}

#[inline]
fn srgb_to_linear_u8(u: u8) -> f32 {
    let x = f32::from(u) / 255.0;
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

/// OKLab perceptual lightness `L` (Björn Ottosson, 2020) in `[0.0, 1.0]`.
#[inline]
pub fn srgb_to_oklab_l(r: u8, g: u8, b: u8) -> f32 {
    let rl = srgb_to_linear_u8(r);
    let gl = srgb_to_linear_u8(g);
    let bl = srgb_to_linear_u8(b);
    let l = 0.412_221_46 * rl + 0.536_332_55 * gl + 0.051_445_995 * bl;
    let m = 0.211_903_5 * rl + 0.680_699_5 * gl + 0.107_396_96 * bl;
    let s = 0.088_302_46 * rl + 0.281_718_85 * gl + 0.629_978_7 * bl;
    0.210_454_26 * l.cbrt() + 0.793_617_8 * m.cbrt() - 0.004_072_047 * s.cbrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_239_letterbox_bars_and_content_frame() {
        // 160x90 image with 12px black bars top and bottom (~2.39:1 film still).
        let (w, h) = (160u32, 90u32);
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let idx = ((y * w + x) * 4) as usize;
                if (12..78).contains(&y) {
                    rgba[idx] = ((x * 3) % 255) as u8;
                    rgba[idx + 1] = ((y * 5) % 255) as u8;
                    rgba[idx + 2] = (((x + y) * 7) % 255) as u8;
                }
                rgba[idx + 3] = 255;
            }
        }
        let look = measure_rgba(&rgba, w, h).unwrap();
        assert!(look.is_bordered());
        assert!((look.border_top - 12.0 / 90.0).abs() < 0.02);
        assert!((look.border_bottom - 12.0 / 90.0).abs() < 0.02);
        assert_eq!(look.border_left, 0.0);
        assert_eq!(look.border_right, 0.0);
        let summary = look.info_summary((3840, 2160)).unwrap();
        assert!(summary.contains("bars top and bottom"));
    }

    #[test]
    fn natural_textured_image_is_not_flagged_bordered_and_brightness_orders_dark_to_bright() {
        let (w, h) = (160u32, 90u32);
        let make = |base: u8| {
            let mut rgba = vec![255u8; (w * h * 4) as usize];
            for y in 0..h {
                for x in 0..w {
                    let idx = ((y * w + x) * 4) as usize;
                    let v = base.saturating_add(((x * 13 + y * 7) % 45) as u8);
                    rgba[idx] = v;
                    rgba[idx + 1] = v;
                    rgba[idx + 2] = v;
                }
            }
            measure_rgba(&rgba, w, h).unwrap()
        };
        let dark = make(20);
        let bright = make(200);
        assert!(!dark.is_bordered());
        assert!(!bright.is_bordered());
        assert!(dark.brightness_sort_key() < bright.brightness_sort_key());
    }

    #[test]
    fn clear_blue_sky_and_solid_color_are_not_flagged_as_bordered() {
        let (w, h) = (160u32, 90u32);
        // Solid uniform test image.
        let solid = vec![80u8; (w * h * 4) as usize];
        assert!(!measure_rgba(&solid, w, h).unwrap().is_bordered());

        // Clear blue sky on top 25% + textured landscape below.
        let mut sky = vec![255u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let idx = ((y * w + x) * 4) as usize;
                if y < 22 {
                    sky[idx] = 90;
                    sky[idx + 1] = 160;
                    sky[idx + 2] = 230;
                } else {
                    sky[idx] = ((x * 5 + y * 3) % 180) as u8;
                    sky[idx + 1] = ((x * 7 + y * 11) % 180) as u8;
                    sky[idx + 2] = ((x * 3 + y * 5) % 140) as u8;
                }
            }
        }
        assert!(!measure_rgba(&sky, w, h).unwrap().is_bordered());
    }
}
