//! Subject-aware 16:9 placement for the 16:9 Guide and Crop Copy (D63).
//!
//! Runs in pure Rust over the cached 160 px thumbnail (< 1 ms, zero full decode,
//! zero new dependencies). Combines Sobel luminance gradient energy with colour
//! distinctiveness from the mean background, then slides a target-aspect window
//! along the free axis maximizing interior subject energy while penalizing
//! boundary cuts and gently pulling symmetrical images to centre (`0.5`).

use std::path::Path;

/// Suggests a normalized slide fraction in `[0.0, 1.0]` along the image's free
/// axis (vertical for images taller than `aspect`, horizontal for images wider
/// than `aspect`). Returns `0.5` for exact-aspect or uniform images.
pub fn suggest_slide_rgba(rgba: &[u8], width: u32, height: u32, aspect: (u32, u32)) -> f64 {
    let w = width as usize;
    let h = height as usize;
    if w < 8 || h < 8 || aspect.0 == 0 || aspect.1 == 0 || rgba.len() < w * h * 4 {
        return 0.5;
    }

    let img_ratio = w as f64 / h as f64;
    let target_ratio = f64::from(aspect.0) / f64::from(aspect.1);
    if (img_ratio / target_ratio - 1.0).abs() <= 0.02 {
        return 0.5;
    }

    // 1. Luminance buffer + mean RGB for colour distinctiveness.
    let n = w * h;
    let mut lum = vec![0.0f32; n];
    let mut sum_r = 0.0f64;
    let mut sum_g = 0.0f64;
    let mut sum_b = 0.0f64;
    for (i, px) in rgba[..n * 4].as_chunks::<4>().0.iter().enumerate() {
        let r = f32::from(px[0]) / 255.0;
        let g = f32::from(px[1]) / 255.0;
        let b = f32::from(px[2]) / 255.0;
        lum[i] = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        sum_r += f64::from(r);
        sum_g += f64::from(g);
        sum_b += f64::from(b);
    }
    let mean_r = (sum_r / n as f64) as f32;
    let mean_g = (sum_g / n as f64) as f32;
    let mean_b = (sum_b / n as f64) as f32;

    // 2. Per-pixel saliency energy collapsed along the fixed axis.
    let slide_vertical = img_ratio < target_ratio;
    let axis_len = if slide_vertical { h } else { w };
    let mut profile = vec![0.0f64; axis_len];
    let mut total_energy = 0.0f64;

    for y in 0..h {
        let ym1 = y.saturating_sub(1);
        let yp1 = (y + 1).min(h - 1);
        for x in 0..w {
            let xm1 = x.saturating_sub(1);
            let xp1 = (x + 1).min(w - 1);
            let tl = lum[ym1 * w + xm1];
            let tc = lum[ym1 * w + x];
            let tr = lum[ym1 * w + xp1];
            let ml = lum[y * w + xm1];
            let mr = lum[y * w + xp1];
            let bl = lum[yp1 * w + xm1];
            let bc = lum[yp1 * w + x];
            let br = lum[yp1 * w + xp1];
            let gx = -tl + tr - 2.0 * ml + 2.0 * mr - bl + br;
            let gy = -tl - 2.0 * tc - tr + bl + 2.0 * bc + br;
            let grad = (gx * gx + gy * gy).sqrt().min(2.0) * 0.5;

            let idx = (y * w + x) * 4;
            let dr = f32::from(rgba[idx]) / 255.0 - mean_r;
            let dg = f32::from(rgba[idx + 1]) / 255.0 - mean_g;
            let db = f32::from(rgba[idx + 2]) / 255.0 - mean_b;
            let color_dist = (dr * dr + dg * dg + db * db).sqrt();

            let energy = f64::from(0.75 * grad + 0.25 * color_dist);
            let bin = if slide_vertical { y } else { x };
            profile[bin] += energy;
            total_energy += energy;
        }
    }

    // Flat or near-flat image: stay dead centre.
    if total_energy <= (n as f64) * 0.005 {
        return 0.5;
    }

    let win = if slide_vertical {
        ((w as f64 / target_ratio).round() as usize).clamp(1, h)
    } else {
        ((h as f64 * target_ratio).round() as usize).clamp(1, w)
    };
    let slack = axis_len.saturating_sub(win);
    if slack == 0 {
        return 0.5;
    }

    // 3. Prefix sums + 1-D window optimization.
    let mut prefix = vec![0.0f64; axis_len + 1];
    for (i, &e) in profile.iter().enumerate() {
        prefix[i + 1] = prefix[i] + e;
    }
    let mean_line = (total_energy / axis_len as f64).max(1e-9);
    let center_start = slack / 2;
    let center_interior = (prefix[center_start + win] - prefix[center_start]) / total_energy;

    let mut best_start = center_start;
    let mut best_score = f64::NEG_INFINITY;
    let mut best_interior = center_interior;
    for start in 0..=slack {
        let end = start + win;
        let interior = (prefix[end] - prefix[start]) / total_energy;
        let edge_slice = (profile[start] + profile[end - 1]) / (2.0 * mean_line);
        let frac = start as f64 / slack as f64;
        let center_pull = 0.04 * (frac - 0.5).powi(2);
        let score = interior - 0.04 * edge_slice - center_pull;
        if score > best_score {
            best_score = score;
            best_start = start;
            best_interior = interior;
        }
    }

    // Only depart from dead centre when moving the window captures a genuinely
    // localized subject (+6% of total saliency over centred); smooth gradients
    // and uniform textures stay centred.
    if best_interior - center_interior < 0.06 {
        return 0.5;
    }

    (best_start as f64 / slack as f64).clamp(0.0, 1.0)
}

/// Suggests a slide fraction for `path`, preferring the cached 160 px thumbnail.
pub fn suggest_slide_for_path(path: &Path, aspect: (u32, u32)) -> Option<f64> {
    if let Some((rgba, w, h)) = crate::thumbnails::worker::load_cached_rgba(path) {
        return Some(suggest_slide_rgba(&rgba, w, h, aspect));
    }
    let img = crate::export::decode_oriented(path).ok()?;
    let thumb = img.thumbnail(160, 160).to_rgba8();
    let (w, h) = thumb.dimensions();
    Some(suggest_slide_rgba(thumb.as_raw(), w, h, aspect))
}

/// Crops an RGBA buffer to normalized `(x, y, w, h)` fractions, returning `None`
/// if the cropped region is too small for saliency estimation.
fn crop_rgba_fraction(
    rgba: &[u8],
    width: u32,
    height: u32,
    (fx, fy, fw, fh): (f64, f64, f64, f64),
) -> Option<(Vec<u8>, u32, u32)> {
    let w = width as usize;
    let h = height as usize;
    if w < 8 || h < 8 || rgba.len() < w * h * 4 {
        return None;
    }
    let x0 = ((fx * w as f64).round() as isize).clamp(0, w as isize) as usize;
    let y0 = ((fy * h as f64).round() as isize).clamp(0, h as isize) as usize;
    let x1 = (((fx + fw) * w as f64).round() as isize).clamp(x0 as isize, w as isize) as usize;
    let y1 = (((fy + fh) * h as f64).round() as isize).clamp(y0 as isize, h as isize) as usize;
    let cw = x1.saturating_sub(x0);
    let ch = y1.saturating_sub(y0);
    if cw < 8 || ch < 8 {
        return None;
    }
    let mut out = Vec::with_capacity(cw * ch * 4);
    for y in y0..y1 {
        let start = (y * w + x0) * 4;
        out.extend_from_slice(&rgba[start..start + cw * 4]);
    }
    Some((out, cw as u32, ch as u32))
}

/// Computes subject-aware slide fractions for every `(a, b)` in `aspects` from
/// one thumbnail read, optionally cropped to a detected content box (D63).
pub fn suggest_slides_for_path(
    path: &Path,
    content_frame: Option<(f64, f64, f64, f64)>,
    decoded: Option<&image::DynamicImage>,
    aspects: &[(u32, u32)],
) -> Vec<((u32, u32), f64)> {
    let loaded = crate::thumbnails::worker::load_cached_rgba(path).or_else(|| {
        let owned;
        let img = match decoded {
            Some(img) => img,
            None => {
                owned = crate::export::decode_oriented(path).ok()?;
                &owned
            }
        };
        let thumb = img.thumbnail(160, 160).to_rgba8();
        let (w, h) = thumb.dimensions();
        Some((thumb.into_raw(), w, h))
    });
    let Some((rgba, w, h)) = loaded else {
        return Vec::new();
    };
    let cropped = content_frame.and_then(|frame| crop_rgba_fraction(&rgba, w, h, frame));
    let (buf, bw, bh) = match cropped.as_ref() {
        Some((c_rgba, cw, ch)) => (c_rgba.as_slice(), *cw, *ch),
        None => (rgba.as_slice(), w, h),
    };
    aspects
        .iter()
        .map(|&aspect| (aspect, suggest_slide_rgba(buf, bw, bh, aspect)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portrait_subject_near_top_slides_frame_high() {
        // 90x160 portrait: high-contrast subject block in rows 10..42, flat grey below.
        let (w, h) = (90u32, 160u32);
        let mut rgba = vec![90u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let idx = ((y * w + x) * 4) as usize;
                if (10..42).contains(&y) && (20..70).contains(&x) {
                    let stripe = if (x + y) % 2 == 0 { 245 } else { 15 };
                    rgba[idx] = stripe;
                    rgba[idx + 1] = 220;
                    rgba[idx + 2] = 40;
                }
                rgba[idx + 3] = 255;
            }
        }
        let slide = suggest_slide_rgba(&rgba, w, h, (16, 9));
        assert!(slide < 0.25, "expected high placement, got slide={slide}");
    }

    #[test]
    fn panorama_subject_on_right_slides_frame_right() {
        // 240x80 ultrawide: detailed subject near the right edge.
        let (w, h) = (240u32, 80u32);
        let mut rgba = vec![60u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let idx = ((y * w + x) * 4) as usize;
                if (180..230).contains(&x) && (10..70).contains(&y) {
                    let c = if (x * 3 + y) % 2 == 0 { 250 } else { 20 };
                    rgba[idx] = c;
                    rgba[idx + 1] = 80;
                    rgba[idx + 2] = c;
                }
                rgba[idx + 3] = 255;
            }
        }
        let slide = suggest_slide_rgba(&rgba, w, h, (16, 9));
        assert!(slide > 0.70, "expected right placement, got slide={slide}");
    }

    #[test]
    fn flat_and_exact_16_9_stay_centered() {
        let flat = vec![128u8; 90 * 160 * 4];
        assert!((suggest_slide_rgba(&flat, 90, 160, (16, 9)) - 0.5).abs() < 1e-6);

        let exact = vec![128u8; 160 * 90 * 4];
        assert!((suggest_slide_rgba(&exact, 160, 90, (16, 9)) - 0.5).abs() < 1e-6);

        // Smooth linear gradient (no localized subject) stays dead centre.
        let (w, h) = (160u32, 120u32);
        let mut grad = vec![255u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let idx = ((y * w + x) * 4) as usize;
                grad[idx] = x as u8;
                grad[idx + 1] = y as u8;
                grad[idx + 2] = 150;
            }
        }
        assert!((suggest_slide_rgba(&grad, w, h, (16, 9)) - 0.5).abs() < 1e-6);
    }
}
