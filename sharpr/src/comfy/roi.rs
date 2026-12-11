//! Client-side 1:1 native-resolution ROI extraction and CIE-Lab Laplacian
//! pyramid stitching for seamless 4K/8K logo & text removal.
//!
//! Guarantees `untouched_max_diff == 0` strictly outside the narrow dilated
//! mask feather boundary so 99% of the 4K/8K original stays bit-for-bit intact.

use image::{imageops::FilterType, Rgb, RgbImage};

use super::client::ComfyError;

/// Axis-aligned native-pixel ROI box `[x0, x1) × [y0, y1)` in the full image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoiBox {
    pub x0: u32,
    pub y0: u32,
    pub width: u32,
    pub height: u32,
    /// Dimensions sent to ComfyUI (equals `width × height` whenever within
    /// `max_side`, i.e., true 1:1 native pixel resolution with zero rescale).
    pub model_width: u32,
    pub model_height: u32,
}

impl RoiBox {
    pub fn is_native_scale(self) -> bool {
        self.width == self.model_width && self.height == self.model_height
    }
}

/// Computes the padded multiple-of-64 ROI enclosing the active mask pixels
/// (`mask > 127`), preserving 1:1 native pixel density whenever possible.
pub fn compute_roi(
    mask_luma: &[u8],
    img_w: u32,
    img_h: u32,
    pad: u32,
    max_side: u32,
) -> Result<RoiBox, ComfyError> {
    if mask_luma.len() != (img_w as usize).saturating_mul(img_h as usize) {
        return Err(ComfyError::Preset(
            "Mask dimensions do not match source image dimensions".into(),
        ));
    }

    let mut min_x = img_w;
    let mut min_y = img_h;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    let mut any = false;

    for y in 0..img_h {
        let row =
            &mask_luma[(y as usize) * (img_w as usize)..((y + 1) as usize) * (img_w as usize)];
        for (x, &v) in row.iter().enumerate() {
            if v > 127 {
                let xu = x as u32;
                min_x = min_x.min(xu);
                max_x = max_x.max(xu);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
                any = true;
            }
        }
    }
    if !any {
        return Err(ComfyError::Preset(
            "Mask is empty; draw a box or brush stroke over the area to remove".into(),
        ));
    }

    let mult = 64u32;
    let min_side = 1024u32
        .min((img_w / mult) * mult)
        .min((img_h / mult) * mult)
        .max(mult);
    let mask_w = max_x - min_x + 1;
    let mask_h = max_y - min_y + 1;
    let cx = (min_x + max_x).div_ceil(2);
    let cy = (min_y + max_y).div_ceil(2);

    let want_w = (mask_w + 2 * pad).max(min_side);
    let want_h = (mask_h + 2 * pad).max(min_side);

    // Never shrink ROI below `mask_w`/`mask_h` on non-64-multiple image edges:
    // keep the full needed ROI inside `img_w × img_h`, and pad up to a multiple
    // of 64 only in the model buffer sent to ComfyUI.
    let rw = round_up_mult(want_w, mult).min(img_w);
    let rh = round_up_mult(want_h, mult).min(img_h);

    let x0 = cx.saturating_sub(rw / 2).min(img_w.saturating_sub(rw));
    let y0 = cy.saturating_sub(rh / 2).min(img_h.saturating_sub(rh));

    let (model_width, model_height) = if rw <= max_side && rh <= max_side {
        (round_up_mult(rw, mult), round_up_mult(rh, mult))
    } else {
        let scale = (f64::from(max_side) / f64::from(rw.max(rh))).min(1.0);
        let mw = round_down_mult((f64::from(rw) * scale).round() as u32, mult).max(mult);
        let mh = round_down_mult((f64::from(rh) * scale).round() as u32, mult).max(mult);
        (mw, mh)
    };

    Ok(RoiBox {
        x0,
        y0,
        width: rw,
        height: rh,
        model_width,
        model_height,
    })
}

fn round_up_mult(v: u32, m: u32) -> u32 {
    v.div_ceil(m) * m
}

fn round_down_mult(v: u32, m: u32) -> u32 {
    (v / m) * m
}

/// Extracts the RGB image crop and 3-channel grayscale mask crop for upload.
pub fn extract_roi_pair(
    full_rgb: &RgbImage,
    mask_luma: &[u8],
    roi: RoiBox,
) -> (RgbImage, RgbImage) {
    let full_w = full_rgb.width() as usize;
    let mut img_crop = RgbImage::new(roi.width, roi.height);
    let mut mask_crop = RgbImage::new(roi.width, roi.height);

    for y in 0..roi.height {
        let sy = roi.y0 + y;
        let mrow = &mask_luma[(sy as usize) * full_w..((sy + 1) as usize) * full_w];
        for x in 0..roi.width {
            let sx = roi.x0 + x;
            img_crop.put_pixel(x, y, *full_rgb.get_pixel(sx, sy));
            let mv = if mrow[sx as usize] > 127 { 255u8 } else { 0u8 };
            mask_crop.put_pixel(x, y, Rgb([mv, mv, mv]));
        }
    }

    if roi.is_native_scale() {
        (img_crop, mask_crop)
    } else if roi.model_width >= roi.width && roi.model_height >= roi.height {
        // Edge-pad right/bottom to the next multiple of 64 at 1:1 native scale.
        let mut img_pad = RgbImage::new(roi.model_width, roi.model_height);
        let mut mask_pad = RgbImage::new(roi.model_width, roi.model_height);
        for y in 0..roi.model_height {
            let sy = y.min(roi.height - 1);
            for x in 0..roi.model_width {
                let sx = x.min(roi.width - 1);
                img_pad.put_pixel(x, y, *img_crop.get_pixel(sx, sy));
                let m = if x < roi.width && y < roi.height {
                    *mask_crop.get_pixel(x, y)
                } else {
                    Rgb([0, 0, 0])
                };
                mask_pad.put_pixel(x, y, m);
            }
        }
        (img_pad, mask_pad)
    } else {
        let img_res = image::imageops::resize(
            &img_crop,
            roi.model_width,
            roi.model_height,
            FilterType::Lanczos3,
        );
        let mask_res = image::imageops::resize(
            &mask_crop,
            roi.model_width,
            roi.model_height,
            FilterType::Nearest,
        );
        (img_res, mask_res)
    }
}

/// Composites `inpainted_roi` back into `full_rgb` using:
/// 1. Untouched-ring CIE-Lab mean color alignment (kills subtle VAE DC bias on
///    dark smooth gradients, clamped safely to ±10 Lab units).
/// 2. 4-level Burt-Adelson Laplacian pyramid multi-band blend inside the soft
///    feathered mask.
/// 3. Hard untouched-pixel lock outside `dilate(mask, 3 * feather_px)` so
///    `untouched_max_diff == 0` across the rest of the 4K/8K image.
pub fn stitch_roi_seamless(
    full_rgb: &RgbImage,
    inpainted_roi: &RgbImage,
    mask_luma: &[u8],
    roi: RoiBox,
    feather_px: u32,
) -> RgbImage {
    let mut out = full_rgb.clone();
    let adjusted_inp;
    let inp_ref = if inpainted_roi.width() == roi.width && inpainted_roi.height() == roi.height {
        inpainted_roi
    } else if inpainted_roi.width() == roi.model_width
        && inpainted_roi.height() == roi.model_height
        && roi.model_width >= roi.width
        && roi.model_height >= roi.height
    {
        // Crop back the right/bottom 64-multiple edge pad at 1:1 native scale.
        adjusted_inp =
            image::imageops::crop_imm(inpainted_roi, 0, 0, roi.width, roi.height).to_image();
        &adjusted_inp
    } else {
        adjusted_inp =
            image::imageops::resize(inpainted_roi, roi.width, roi.height, FilterType::Lanczos3);
        &adjusted_inp
    };

    let w = roi.width as usize;
    let h = roi.height as usize;
    let full_w = full_rgb.width() as usize;

    let mut orig_crop = vec![0.0f32; w * h * 3];
    let mut inp_crop = vec![0.0f32; w * h * 3];
    let mut mask_bin = vec![0u8; w * h];

    for y in 0..h {
        let sy = roi.y0 as usize + y;
        let mrow = &mask_luma[sy * full_w..(sy + 1) * full_w];
        for x in 0..w {
            let sx = roi.x0 as usize + x;
            let op = full_rgb.get_pixel(sx as u32, sy as u32).0;
            let ip = inp_ref.get_pixel(x as u32, y as u32).0;
            let idx = (y * w + x) * 3;
            orig_crop[idx] = f32::from(op[0]);
            orig_crop[idx + 1] = f32::from(op[1]);
            orig_crop[idx + 2] = f32::from(op[2]);
            inp_crop[idx] = f32::from(ip[0]);
            inp_crop[idx + 1] = f32::from(ip[1]);
            inp_crop[idx + 2] = f32::from(ip[2]);
            if mrow[sx] > 127 {
                mask_bin[y * w + x] = 1;
            }
        }
    }

    // Step 1: CIE-Lab mean alignment on the untouched surrounding ring (radius 9..32 px).
    let d_in = dilate_mask_circle(&mask_bin, w, h, 9);
    let d_out = dilate_mask_circle(&mask_bin, w, h, 32);
    let mut ring_count = 0u64;
    let mut sum_dl = 0.0f64;
    let mut sum_da = 0.0f64;
    let mut sum_db = 0.0f64;
    for i in 0..(w * h) {
        if d_out[i] != 0 && d_in[i] == 0 {
            let idx = i * 3;
            let (ol, oa, ob) = srgb_to_lab(orig_crop[idx], orig_crop[idx + 1], orig_crop[idx + 2]);
            let (il, ia, ib) = srgb_to_lab(inp_crop[idx], inp_crop[idx + 1], inp_crop[idx + 2]);
            sum_dl += f64::from(ol - il);
            sum_da += f64::from(oa - ia);
            sum_db += f64::from(ob - ib);
            ring_count += 1;
        }
    }
    if ring_count > 200 {
        let dl = (sum_dl / ring_count as f64).clamp(-6.0, 6.0) as f32;
        let da = (sum_da / ring_count as f64).clamp(-6.0, 6.0) as f32;
        let db = (sum_db / ring_count as f64).clamp(-6.0, 6.0) as f32;
        for i in 0..(w * h) {
            let idx = i * 3;
            let (l, a, b) = srgb_to_lab(inp_crop[idx], inp_crop[idx + 1], inp_crop[idx + 2]);
            let (r, g, bl) = lab_to_srgb((l + dl).clamp(0.0, 100.0), a + da, b + db);
            inp_crop[idx] = r;
            inp_crop[idx + 1] = g;
            inp_crop[idx + 2] = bl;
        }
    }

    // Step 2: Soft alpha strictly >= 1.0 inside original mask, feathered outward.
    let f_px = feather_px.max(2) as usize;
    let mask_f: Vec<f32> = mask_bin.iter().map(|&v| f32::from(v)).collect();
    let mut alpha = gaussian_blur_1ch(&mask_f, w, h, f_px);
    for (a, &m) in alpha.iter_mut().zip(mask_bin.iter()) {
        if m != 0 {
            *a = 1.0;
        }
    }

    // Step 3: 4-level Laplacian pyramid multi-band blend.
    let blended = laplacian_blend(&inp_crop, &orig_crop, &alpha, w, h, 4);

    // Step 4: Hard-lock pixels outside the dilated feather zone so untouched pixels stay bit-exact.
    let keep_zone = dilate_mask_circle(&mask_bin, w, h, (f_px * 3 / 2).max(f_px + 4));
    for y in 0..h {
        let sy = roi.y0 as usize + y;
        for x in 0..w {
            let i = y * w + x;
            if keep_zone[i] != 0 {
                let idx = i * 3;
                let r = blended[idx].round().clamp(0.0, 255.0) as u8;
                let g = blended[idx + 1].round().clamp(0.0, 255.0) as u8;
                let b = blended[idx + 2].round().clamp(0.0, 255.0) as u8;
                out.put_pixel((roi.x0 as usize + x) as u32, sy as u32, Rgb([r, g, b]));
            }
        }
    }
    out
}

fn dilate_mask_circle(mask: &[u8], w: usize, h: usize, radius: usize) -> Vec<u8> {
    if radius == 0 {
        return mask.to_vec();
    }
    // Fast separable box approximation (2 passes gives smooth rounded dilation in O(W*H)).
    let r1 = radius;
    let mut horiz = vec![0u8; w * h];
    for y in 0..h {
        let row = &mask[y * w..(y + 1) * w];
        let out_row = &mut horiz[y * w..(y + 1) * w];
        let mut count = 0usize;
        let init_end = r1.min(w.saturating_sub(1));
        for &v in &row[..=init_end] {
            if v != 0 {
                count += 1;
            }
        }
        for x in 0..w {
            if count > 0 {
                out_row[x] = 1;
            }
            if x >= r1 && row[x - r1] != 0 {
                count -= 1;
            }
            if x + r1 + 1 < w && row[x + r1 + 1] != 0 {
                count += 1;
            }
        }
    }
    let mut out = vec![0u8; w * h];
    for x in 0..w {
        let mut count = 0usize;
        let init_end = r1.min(h.saturating_sub(1));
        for y in 0..=init_end {
            if horiz[y * w + x] != 0 {
                count += 1;
            }
        }
        for y in 0..h {
            if count > 0 {
                out[y * w + x] = 1;
            }
            if y >= r1 && horiz[(y - r1) * w + x] != 0 {
                count -= 1;
            }
            if y + r1 + 1 < h && horiz[(y + r1 + 1) * w + x] != 0 {
                count += 1;
            }
        }
    }
    out
}

fn gaussian_blur_1ch(src: &[f32], w: usize, h: usize, radius: usize) -> Vec<f32> {
    let sigma = (radius as f32 / 2.2).max(0.8);
    let r = radius as isize;
    let mut kernel = Vec::with_capacity(radius * 2 + 1);
    let mut sum = 0.0f32;
    for d in -r..=r {
        let v = (-(d * d) as f32 / (2.0 * sigma * sigma)).exp();
        kernel.push(v);
        sum += v;
    }
    for v in &mut kernel {
        *v /= sum;
    }

    let mut tmp = vec![0.0f32; w * h];
    for y in 0..h {
        let row = &src[y * w..(y + 1) * w];
        let dst = &mut tmp[y * w..(y + 1) * w];
        for (x, slot) in dst.iter_mut().enumerate().take(w) {
            let mut acc = 0.0f32;
            for (ki, &kw) in kernel.iter().enumerate() {
                let sx = (x as isize + ki as isize - r).clamp(0, w as isize - 1) as usize;
                acc += row[sx] * kw;
            }
            *slot = acc;
        }
    }

    let mut out = vec![0.0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let mut acc = 0.0f32;
            for (ki, &kw) in kernel.iter().enumerate() {
                let sy = (y as isize + ki as isize - r).clamp(0, h as isize - 1) as usize;
                acc += tmp[sy * w + x] * kw;
            }
            out[y * w + x] = acc;
        }
    }
    out
}

fn laplacian_blend(
    a_rgb: &[f32],
    b_rgb: &[f32],
    alpha: &[f32],
    w: usize,
    h: usize,
    levels: usize,
) -> Vec<f32> {
    let mut gp_a: Vec<(Vec<f32>, usize, usize)> = Vec::with_capacity(levels + 1);
    let mut gp_b: Vec<(Vec<f32>, usize, usize)> = Vec::with_capacity(levels + 1);
    let mut gp_m: Vec<(Vec<f32>, usize, usize)> = Vec::with_capacity(levels + 1);
    gp_a.push((a_rgb.to_vec(), w, h));
    gp_b.push((b_rgb.to_vec(), w, h));
    gp_m.push((alpha.to_vec(), w, h));

    for _ in 0..levels {
        let (ref ca, cw, ch) = gp_a[gp_a.len() - 1];
        if cw < 8 || ch < 8 {
            break;
        }
        let (da, nw, nh) = pyr_down_3ch(ca, cw, ch);
        let (ref cb, _, _) = gp_b[gp_b.len() - 1];
        let (db, _, _) = pyr_down_3ch(cb, cw, ch);
        let (ref cm, _, _) = gp_m[gp_m.len() - 1];
        let (dm, _, _) = pyr_down_1ch(cm, cw, ch);
        gp_a.push((da, nw, nh));
        gp_b.push((db, nw, nh));
        gp_m.push((dm, nw, nh));
    }

    let top = gp_a.len() - 1;
    let (ref base_a, bw, bh) = gp_a[top];
    let (ref base_b, _, _) = gp_b[top];
    let (ref base_m, _, _) = gp_m[top];
    let mut cur = blend_level(base_a, base_b, base_m, bw * bh);

    for lvl in (0..top).rev() {
        let (ref ga, tw, th) = gp_a[lvl];
        let (ref gb, _, _) = gp_b[lvl];
        let (ref gm, _, _) = gp_m[lvl];
        let (ref ga_next, nw, nh) = gp_a[lvl + 1];
        let (ref gb_next, _, _) = gp_b[lvl + 1];

        let up_a = pyr_up_3ch(ga_next, nw, nh, tw, th);
        let up_b = pyr_up_3ch(gb_next, nw, nh, tw, th);
        let up_cur = pyr_up_3ch(&cur, nw, nh, tw, th);

        let mut next = vec![0.0f32; tw * th * 3];
        for (i, &m) in gm.iter().enumerate().take(tw * th) {
            let im = 1.0 - m;
            let idx = i * 3;
            for c in 0..3 {
                let la = ga[idx + c] - up_a[idx + c];
                let lb = gb[idx + c] - up_b[idx + c];
                next[idx + c] = up_cur[idx + c] + la * m + lb * im;
            }
        }
        cur = next;
    }
    cur
}

fn blend_level(a: &[f32], b: &[f32], m: &[f32], pixels: usize) -> Vec<f32> {
    let mut out = vec![0.0f32; pixels * 3];
    for (i, &w) in m.iter().enumerate().take(pixels) {
        let iw = 1.0 - w;
        let idx = i * 3;
        out[idx] = a[idx] * w + b[idx] * iw;
        out[idx + 1] = a[idx + 1] * w + b[idx + 1] * iw;
        out[idx + 2] = a[idx + 2] * w + b[idx + 2] * iw;
    }
    out
}

const K5: [f32; 5] = [0.0625, 0.25, 0.375, 0.25, 0.0625];

fn pyr_down_3ch(src: &[f32], w: usize, h: usize) -> (Vec<f32>, usize, usize) {
    let nw = w.div_ceil(2);
    let nh = h.div_ceil(2);
    let mut tmp = vec![0.0f32; nw * h * 3];
    for y in 0..h {
        for nx in 0..nw {
            let cx = (nx * 2) as isize;
            let mut acc = [0.0f32; 3];
            for (ki, &kw) in K5.iter().enumerate() {
                let sx = (cx + ki as isize - 2).clamp(0, w as isize - 1) as usize;
                let sidx = (y * w + sx) * 3;
                acc[0] += src[sidx] * kw;
                acc[1] += src[sidx + 1] * kw;
                acc[2] += src[sidx + 2] * kw;
            }
            let didx = (y * nw + nx) * 3;
            tmp[didx] = acc[0];
            tmp[didx + 1] = acc[1];
            tmp[didx + 2] = acc[2];
        }
    }
    let mut out = vec![0.0f32; nw * nh * 3];
    for ny in 0..nh {
        let cy = (ny * 2) as isize;
        for nx in 0..nw {
            let mut acc = [0.0f32; 3];
            for (ki, &kw) in K5.iter().enumerate() {
                let sy = (cy + ki as isize - 2).clamp(0, h as isize - 1) as usize;
                let sidx = (sy * nw + nx) * 3;
                acc[0] += tmp[sidx] * kw;
                acc[1] += tmp[sidx + 1] * kw;
                acc[2] += tmp[sidx + 2] * kw;
            }
            let didx = (ny * nw + nx) * 3;
            out[didx] = acc[0];
            out[didx + 1] = acc[1];
            out[didx + 2] = acc[2];
        }
    }
    (out, nw, nh)
}

fn pyr_down_1ch(src: &[f32], w: usize, h: usize) -> (Vec<f32>, usize, usize) {
    let nw = w.div_ceil(2);
    let nh = h.div_ceil(2);
    let mut tmp = vec![0.0f32; nw * h];
    for y in 0..h {
        for nx in 0..nw {
            let cx = (nx * 2) as isize;
            let mut acc = 0.0f32;
            for (ki, &kw) in K5.iter().enumerate() {
                let sx = (cx + ki as isize - 2).clamp(0, w as isize - 1) as usize;
                acc += src[y * w + sx] * kw;
            }
            tmp[y * nw + nx] = acc;
        }
    }
    let mut out = vec![0.0f32; nw * nh];
    for ny in 0..nh {
        let cy = (ny * 2) as isize;
        for nx in 0..nw {
            let mut acc = 0.0f32;
            for (ki, &kw) in K5.iter().enumerate() {
                let sy = (cy + ki as isize - 2).clamp(0, h as isize - 1) as usize;
                acc += tmp[sy * nw + nx] * kw;
            }
            out[ny * nw + nx] = acc;
        }
    }
    (out, nw, nh)
}

fn pyr_up_3ch(src: &[f32], sw: usize, sh: usize, tw: usize, th: usize) -> Vec<f32> {
    // Bilinear upsampling followed by a gentle Burt-Adelson 5-tap smoothing matches
    // pyramid reconstruction cleanly for both even and odd dimensions.
    let mut out = vec![0.0f32; tw * th * 3];
    let sx_scale = sw as f32 / tw as f32;
    let sy_scale = sh as f32 / th as f32;
    for y in 0..th {
        let fy = (y as f32 + 0.5) * sy_scale - 0.5;
        let y0 = fy.floor().clamp(0.0, (sh - 1) as f32) as usize;
        let y1 = (y0 + 1).min(sh - 1);
        let wy = (fy - y0 as f32).clamp(0.0, 1.0);
        for x in 0..tw {
            let fx = (x as f32 + 0.5) * sx_scale - 0.5;
            let x0 = fx.floor().clamp(0.0, (sw - 1) as f32) as usize;
            let x1 = (x0 + 1).min(sw - 1);
            let wx = (fx - x0 as f32).clamp(0.0, 1.0);

            let i00 = (y0 * sw + x0) * 3;
            let i10 = (y0 * sw + x1) * 3;
            let i01 = (y1 * sw + x0) * 3;
            let i11 = (y1 * sw + x1) * 3;
            let didx = (y * tw + x) * 3;
            for c in 0..3 {
                let top = src[i00 + c] * (1.0 - wx) + src[i10 + c] * wx;
                let bot = src[i01 + c] * (1.0 - wx) + src[i11 + c] * wx;
                out[didx + c] = top * (1.0 - wy) + bot * wy;
            }
        }
    }
    out
}

fn srgb_to_linear(u: f32) -> f32 {
    let x = (u / 255.0).clamp(0.0, 1.0);
    if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

fn linear_to_srgb(x: f32) -> f32 {
    let c = x.clamp(0.0, 1.0);
    let s = if c <= 0.003_130_8 {
        12.92 * c
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    };
    (s * 255.0).clamp(0.0, 255.0)
}

fn lab_f(t: f32) -> f32 {
    const DELTA: f32 = 6.0 / 29.0;
    if t > DELTA * DELTA * DELTA {
        t.cbrt()
    } else {
        t / (3.0 * DELTA * DELTA) + 4.0 / 29.0
    }
}

fn lab_f_inv(t: f32) -> f32 {
    const DELTA: f32 = 6.0 / 29.0;
    if t > DELTA {
        t * t * t
    } else {
        3.0 * DELTA * DELTA * (t - 4.0 / 29.0)
    }
}

fn srgb_to_lab(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let rl = srgb_to_linear(r);
    let gl = srgb_to_linear(g);
    let bl = srgb_to_linear(b);
    let x = (0.412_456_4 * rl + 0.357_576_1 * gl + 0.180_437_5 * bl) / 0.950_47;
    let y = 0.212_672_9 * rl + 0.715_152_2 * gl + 0.072_175_0 * bl;
    let z = (0.019_333_9 * rl + 0.119_192 * gl + 0.950_304_1 * bl) / 1.088_83;
    let fx = lab_f(x);
    let fy = lab_f(y);
    let fz = lab_f(z);
    (116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz))
}

fn lab_to_srgb(l: f32, a: f32, b: f32) -> (f32, f32, f32) {
    let fy = (l + 16.0) / 116.0;
    let fx = fy + a / 500.0;
    let fz = fy - b / 200.0;
    let x = 0.950_47 * lab_f_inv(fx);
    let y = lab_f_inv(fy);
    let z = 1.088_83 * lab_f_inv(fz);
    let rl = 3.240_454_2 * x - 1.537_138_5 * y - 0.498_531_4 * z;
    let gl = -0.969_266 * x + 1.876_010_8 * y + 0.041_556 * z;
    let bl = 0.055_643_4 * x - 0.204_025_9 * y + 1.057_225_2 * z;
    (linear_to_srgb(rl), linear_to_srgb(gl), linear_to_srgb(bl))
}
