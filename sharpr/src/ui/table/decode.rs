//! Decoding for the board's sharper tiers and Peek, on the canvas's own
//! lane (never the GTK main thread).
//!
//! Large copies are reduced while the rows arrive: PNG streams row by row
//! and JPEG decodes at a reduced DCT scale, so a 9536 × 9536 PNG never
//! needs its 364 MB full-size buffer. Output is premultiplied BGRA, the
//! format GTK's renderers take without converting.

use std::io::BufReader;
use std::path::Path;

use image::DynamicImage;

use crate::table::lod::Tier;

// Formats without a streamed or reduced decode must fit in one bounded buffer.
const MAX_TIER_BUFFER_BYTES: u64 = 96 << 20;
// Single-image full-resolution Peek allows larger wallpapers (e.g. 120 MP JPEG).
const MAX_PEEK_BUFFER_BYTES: u64 = 512 << 20;
pub(super) const TOO_LARGE: &str = "Too large to decode on the table";

fn check_buffer(
    (width, height): (u32, u32),
    bytes_per_pixel: u64,
    max_bytes: u64,
) -> Result<(), String> {
    if u64::from(width) * u64::from(height) > max_bytes / bytes_per_pixel {
        Err(TOO_LARGE.into())
    } else {
        Ok(())
    }
}

/// Premultiplied BGRA pixels, rows packed (`width * 4` bytes each).
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

impl Pixels {
    pub fn bytes(&self) -> usize {
        self.bgra.len()
    }
}

/// What Peek shows: a copy fitting the screen and the image's centre at
/// full resolution.
pub struct PeekPixels {
    pub image: (u32, u32),
    pub fit: Pixels,
    pub crop: Pixels,
    /// Where the crop sits in the image (for panning Peek later).
    #[allow(dead_code)]
    pub crop_origin: (u32, u32),
}

/// The 160 px thumbnail from the filmstrip's own disk cache (made by it, or
/// by the spike's preparation step).
fn cached_thumbnail(path: &Path, gpu_limit: u32) -> Option<Pixels> {
    let (rgba, w, h) = crate::thumbnails::worker::load_cached_rgba(path)?;
    let (width, height) = Tier::Thumb.size_for_limit(w, h, gpu_limit);
    let mut bgra = if (w, h) == (width, height) {
        rgba
    } else {
        let image = image::RgbaImage::from_raw(w, h, rgba)?;
        image::imageops::resize(&image, width, height, image::imageops::FilterType::Triangle)
            .into_raw()
    };
    rgba_to_bgra_premultiplied(&mut bgra);
    Some(Pixels {
        width,
        height,
        bgra,
    })
}

/// A copy of `path` for `tier`: 512 px high, or up to 1600 px long.
pub fn tier(
    path: &Path,
    tier: Tier,
    gpu_limit: u32,
    cancelled: impl Fn() -> bool,
) -> Result<Pixels, String> {
    if tier == Tier::Thumb {
        if let Some(thumb) = cached_thumbnail(path, gpu_limit) {
            return Ok(thumb);
        }
    }
    let (rows, orientation) = Rows::open(
        path,
        |w, h| {
            // The size wanted, allowing for a quarter turn by the orientation.
            let (a, b) = (
                tier.size_for_limit(w, h, gpu_limit),
                tier.size_for_limit(h, w, gpu_limit),
            );
            (a.0.max(b.1), a.1.max(b.0))
        },
        MAX_TIER_BUFFER_BYTES,
    )?;
    let (w, h) = rows.size();
    let upright = if orientation >= 5 { (h, w) } else { (w, h) };
    let target = tier.size_for_limit(upright.0, upright.1, gpu_limit);
    let target = if orientation >= 5 {
        (target.1, target.0)
    } else {
        target
    };
    let mut sink = Sink::new((w, h), target, None);
    rows.feed(&mut sink, &cancelled)?;
    let small = sink.finish().0;
    Ok(orient(small, orientation))
}

/// Peek's copies of `path`: one fitting `screen` device pixels and the
/// centre `crop` pixels at full resolution.
pub fn peek(
    path: &Path,
    screen: (u32, u32),
    crop: (u32, u32),
    cancelled: impl Fn() -> bool,
) -> Result<PeekPixels, String> {
    let (rows, orientation) = Rows::open(path, |w, h| (w, h), MAX_PEEK_BUFFER_BYTES)?;
    let (w, h) = rows.size();
    let turned = orientation >= 5;
    let upright = if turned { (h, w) } else { (w, h) };
    let fit = fit_in(upright, screen);
    let fit = if turned { (fit.1, fit.0) } else { fit };
    let crop = if turned { (crop.1, crop.0) } else { crop };
    let (cw, ch) = (crop.0.min(w), crop.1.min(h));
    let origin = ((w - cw) / 2, (h - ch) / 2);
    let mut sink = Sink::new((w, h), fit, Some((origin.0, origin.1, cw, ch)));
    rows.feed(&mut sink, &cancelled)?;
    let (fit, crop) = sink.finish();
    let crop = crop.ok_or("no crop")?;
    let fit = orient(fit, orientation);
    let crop = orient(crop, orientation);
    let origin = if turned {
        ((h - ch) / 2, (w - cw) / 2)
    } else {
        origin
    };
    Ok(PeekPixels {
        image: upright,
        fit,
        crop,
        crop_origin: origin,
    })
}

fn fit_in((w, h): (u32, u32), (sw, sh): (u32, u32)) -> (u32, u32) {
    let scale = (f64::from(sw) / f64::from(w))
        .min(f64::from(sh) / f64::from(h))
        .min(1.0);
    (
        ((f64::from(w) * scale).round() as u32).max(1),
        ((f64::from(h) * scale).round() as u32).max(1),
    )
}

/// A source of decoded rows: streamed PNG, or a decoded buffer.
enum Rows {
    Png(Box<png::Reader<BufReader<std::fs::File>>>, usize),
    /// Packed 8-bit rows with this many channels (3 or 4).
    Buffer {
        width: u32,
        height: u32,
        channels: usize,
        data: Vec<u8>,
    },
}

impl Rows {
    /// Opens `path`. `needed(w, h)` gives the least size wanted for an
    /// image of w × h, so JPEG can decode at a reduced scale. Returns the
    /// rows and the EXIF orientation still to apply.
    fn open(
        path: &Path,
        needed: impl Fn(u32, u32) -> (u32, u32),
        max_bytes: u64,
    ) -> Result<(Rows, u32), String> {
        let err = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        if ext == "png" {
            if let Ok(rows) = Self::png(path) {
                return Ok((rows, 1));
            }
        }
        if matches!(ext.as_str(), "jpg" | "jpeg") {
            if let Some(rows) = Self::jpeg(path, &needed, max_bytes) {
                return Ok((rows, crate::metadata::orientation::exif_orientation(path)));
            }
        }
        if crate::jxl::is_jxl_path(path) {
            // libjxl applies the orientation itself.
            check_buffer(crate::jxl::image_dimensions(path)?, 8, max_bytes)?;
            let image = crate::jxl::decode_path(path)?;
            return Ok((Self::from_image(image), 1));
        }
        if let Some(format) = crate::visual_search::prepare::heif_format(path) {
            check_buffer(
                crate::visual_search::prepare::heif_dimensions(path, format)?,
                4,
                max_bytes,
            )?;
            let image = crate::visual_search::prepare::decode_with_glycin(path, format)?;
            return Ok((Self::from_image(image), 1));
        }
        let mut reader = image::ImageReader::open(path)
            .and_then(|r| r.with_guessed_format())
            .map_err(|e| err(&e))?;
        let mut limits = image::Limits::default();
        limits.max_alloc = Some(max_bytes);
        reader.limits(limits);
        let image = reader.decode().map_err(|e| err(&e))?;
        Ok((
            Self::from_image(image),
            crate::metadata::orientation::exif_orientation(path),
        ))
    }

    fn png(path: &Path) -> Result<Rows, String> {
        let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
        let mut decoder = png::Decoder::new(BufReader::with_capacity(1 << 16, file));
        decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let reader = decoder.read_info().map_err(|e| e.to_string())?;
        if reader.info().interlaced {
            return Err("interlaced".into());
        }
        let channels = match reader.output_color_type().0 {
            png::ColorType::Grayscale => 1,
            png::ColorType::GrayscaleAlpha => 2,
            png::ColorType::Rgb => 3,
            png::ColorType::Rgba => 4,
            png::ColorType::Indexed => return Err("indexed".into()),
        };
        Ok(Rows::Png(Box::new(reader), channels))
    }

    fn jpeg(path: &Path, needed: &impl Fn(u32, u32) -> (u32, u32), max_bytes: u64) -> Option<Rows> {
        let file = std::fs::File::open(path).ok()?;
        // Safety: the file is only read, and the map is dropped before return.
        let map = unsafe { memmap2::MmapOptions::new().map(&file).ok()? };
        let mut decompressor = turbojpeg::Decompressor::new().ok()?;
        let header = decompressor.read_header(&map).ok()?;
        if header.is_lossless {
            return None;
        }
        let (nw, nh) = needed(header.width as u32, header.height as u32);
        let factor = turbojpeg::Decompressor::supported_scaling_factors()
            .into_iter()
            .filter(|f| {
                f.scale(header.width) >= nw as usize && f.scale(header.height) >= nh as usize
            })
            .min_by_key(|f| f.scale(header.width))
            .unwrap_or(turbojpeg::ScalingFactor::ONE);
        decompressor.set_scaling_factor(factor).ok()?;
        let scaled = header.scaled(factor);
        check_buffer((scaled.width as u32, scaled.height as u32), 3, max_bytes).ok()?;
        let pitch = scaled.width * 3;
        let mut image = turbojpeg::Image {
            pixels: vec![0u8; pitch * scaled.height],
            width: scaled.width,
            pitch,
            height: scaled.height,
            format: turbojpeg::PixelFormat::RGB,
        };
        decompressor.decompress(&map, image.as_deref_mut()).ok()?;
        Some(Rows::Buffer {
            width: scaled.width as u32,
            height: scaled.height as u32,
            channels: 3,
            data: image.pixels,
        })
    }

    fn from_image(image: DynamicImage) -> Rows {
        let (width, height) = (image.width(), image.height());
        match image {
            DynamicImage::ImageRgb8(rgb) => Rows::Buffer {
                width,
                height,
                channels: 3,
                data: rgb.into_raw(),
            },
            other => Rows::Buffer {
                width,
                height,
                channels: 4,
                data: other.into_rgba8().into_raw(),
            },
        }
    }

    fn size(&self) -> (u32, u32) {
        match self {
            Rows::Png(reader, _) => (reader.info().width, reader.info().height),
            Rows::Buffer { width, height, .. } => (*width, *height),
        }
    }

    fn feed(self, sink: &mut Sink, cancelled: &impl Fn() -> bool) -> Result<(), String> {
        match self {
            Rows::Png(mut reader, channels) => {
                let mut y = 0;
                while let Some(row) = reader.next_row().map_err(|e| e.to_string())? {
                    if cancelled() {
                        return Err("Cancelled".into());
                    }
                    sink.row(y, row.data(), channels);
                    y += 1;
                }
                Ok(())
            }
            Rows::Buffer {
                width,
                channels,
                data,
                ..
            } => {
                let row_len = width as usize * channels;
                for (y, row) in data.chunks_exact(row_len).enumerate() {
                    if cancelled() {
                        return Err("Cancelled".into());
                    }
                    sink.row(y as u32, row, channels);
                }
                Ok(())
            }
        }
    }
}

/// Reduces rows to a target size by averaging the source pixels that fall
/// in each target pixel, and copies a crop at full size, as rows arrive.
struct Sink {
    target: (u32, u32),
    src: (u32, u32),
    /// Target column of each source column.
    bin_x: Vec<u32>,
    sums: Vec<u32>,
    counts: Vec<u32>,
    row_in_progress: u32,
    out: Vec<u8>,
    crop: Option<(u32, u32, u32, u32)>,
    crop_out: Vec<u8>,
}

impl Sink {
    fn new(src: (u32, u32), target: (u32, u32), crop: Option<(u32, u32, u32, u32)>) -> Sink {
        let target = (
            target.0.clamp(1, src.0.max(1)),
            target.1.clamp(1, src.1.max(1)),
        );
        let bin_x = (0..src.0)
            .map(|x| (u64::from(x) * u64::from(target.0) / u64::from(src.0)) as u32)
            .collect();
        Sink {
            target,
            src,
            bin_x,
            sums: vec![0; target.0 as usize * 4],
            counts: vec![0; target.0 as usize],
            row_in_progress: 0,
            out: Vec::with_capacity(target.0 as usize * target.1 as usize * 4),
            crop,
            crop_out: crop.map_or(Vec::new(), |c| {
                Vec::with_capacity(c.2 as usize * c.3 as usize * 4)
            }),
        }
    }

    fn row(&mut self, y: u32, data: &[u8], channels: usize) {
        let ty = (u64::from(y) * u64::from(self.target.1) / u64::from(self.src.1)) as u32;
        while ty > self.row_in_progress {
            self.flush();
        }
        let px = |x: usize| -> [u32; 4] {
            let p = &data[x * channels..x * channels + channels];
            match channels {
                1 => [p[0].into(), p[0].into(), p[0].into(), 255],
                2 => [p[0].into(), p[0].into(), p[0].into(), p[1].into()],
                3 => [p[0].into(), p[1].into(), p[2].into(), 255],
                _ => [p[0].into(), p[1].into(), p[2].into(), p[3].into()],
            }
        };
        let width = self.src.0 as usize;
        if channels == 3 {
            // Opaque RGB, the common case: no premultiplying.
            for (p, &bin) in data.as_chunks::<3>().0.iter().take(width).zip(&self.bin_x) {
                let bin = bin as usize;
                let s = &mut self.sums[bin * 4..bin * 4 + 4];
                s[0] += u32::from(p[0]);
                s[1] += u32::from(p[1]);
                s[2] += u32::from(p[2]);
                s[3] += 255;
                self.counts[bin] += 1;
            }
        } else {
            for x in 0..width {
                let bin = self.bin_x[x] as usize;
                let [r, g, b, a] = px(x);
                let s = &mut self.sums[bin * 4..bin * 4 + 4];
                // Average premultiplied colour, so transparent pixels add no tint.
                s[0] += r * a / 255;
                s[1] += g * a / 255;
                s[2] += b * a / 255;
                s[3] += a;
                self.counts[bin] += 1;
            }
        }
        if let Some((cx, cy, cw, ch)) = self.crop {
            if (cy..cy + ch).contains(&y) {
                for x in cx as usize..(cx + cw) as usize {
                    let [r, g, b, a] = px(x);
                    self.crop_out.extend_from_slice(&[
                        (b * a / 255) as u8,
                        (g * a / 255) as u8,
                        (r * a / 255) as u8,
                        a as u8,
                    ]);
                }
            }
        }
    }

    fn flush(&mut self) {
        for (sum, &count) in self
            .sums
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(&self.counts)
        {
            let n = count.max(1);
            let avg = |v: u32| ((v + n / 2) / n) as u8;
            self.out
                .extend_from_slice(&[avg(sum[2]), avg(sum[1]), avg(sum[0]), avg(sum[3])]);
            sum.fill(0);
        }
        self.counts.fill(0);
        self.row_in_progress += 1;
    }

    fn finish(mut self) -> (Pixels, Option<Pixels>) {
        while self.row_in_progress < self.target.1 {
            self.flush();
        }
        let crop = self.crop.map(|(_, _, w, h)| Pixels {
            width: w,
            height: h,
            bgra: std::mem::take(&mut self.crop_out),
        });
        (
            Pixels {
                width: self.target.0,
                height: self.target.1,
                bgra: self.out,
            },
            crop,
        )
    }
}

/// Applies an EXIF orientation to already reduced pixels.
fn orient(pixels: Pixels, orientation: u32) -> Pixels {
    if orientation <= 1 || orientation > 8 {
        return pixels;
    }
    let Some(buffer) = image::RgbaImage::from_raw(pixels.width, pixels.height, pixels.bgra) else {
        return Pixels {
            width: 0,
            height: 0,
            bgra: Vec::new(),
        };
    };
    // The channel order does not matter to a rotation.
    let turned = crate::metadata::orientation::apply_exif_orientation_value(
        DynamicImage::ImageRgba8(buffer),
        orientation,
    )
    .into_rgba8();
    Pixels {
        width: turned.width(),
        height: turned.height(),
        bgra: turned.into_raw(),
    }
}

/// RGBA in place to premultiplied BGRA.
pub fn rgba_to_bgra_premultiplied(bytes: &mut [u8]) {
    for p in bytes.as_chunks_mut::<4>().0 {
        let a = u32::from(p[3]);
        let (r, g, b) = (u32::from(p[0]), u32::from(p[1]), u32::from(p[2]));
        if a == 255 {
            p[0] = b as u8;
            p[2] = r as u8;
        } else {
            p[0] = (b * a / 255) as u8;
            p[1] = (g * a / 255) as u8;
            p[2] = (r * a / 255) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sink_averages_down_and_copies_the_crop() {
        // 4 × 2 RGB: left half red, right half blue.
        let row: Vec<u8> = [[255, 0, 0], [255, 0, 0], [0, 0, 255], [0, 0, 255]].concat();
        let mut sink = Sink::new((4, 2), (2, 1), Some((1, 0, 2, 2)));
        sink.row(0, &row, 3);
        sink.row(1, &row, 3);
        let (small, crop) = sink.finish();
        assert_eq!((small.width, small.height), (2, 1));
        // BGRA: red then blue.
        assert_eq!(small.bgra, vec![0, 0, 255, 255, 255, 0, 0, 255]);
        let crop = crop.unwrap();
        assert_eq!((crop.width, crop.height), (2, 2));
        assert_eq!(&crop.bgra[..8], &[0, 0, 255, 255, 255, 0, 0, 255]);
    }

    #[test]
    fn premultiplying_swaps_channels_and_scales_by_alpha() {
        let mut px = vec![200, 100, 50, 255, 200, 100, 50, 0];
        rgba_to_bgra_premultiplied(&mut px);
        assert_eq!(px, vec![50, 100, 200, 255, 0, 0, 0, 0]);
    }

    #[test]
    fn tiers_decode_png_at_their_size() {
        let dir = std::env::temp_dir().join(format!("sharpr-table-decode-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("wide.png");
        image::RgbImage::from_fn(2000, 1000, |x, _| image::Rgb([(x % 256) as u8, 0, 0]))
            .save(&path)
            .unwrap();
        let mid = tier(&path, Tier::Mid, 1600, || false).unwrap();
        assert_eq!((mid.width, mid.height), (1024, 512));
        let deep = tier(&path, Tier::Deep, 1600, || false).unwrap();
        assert_eq!((deep.width, deep.height), (1600, 800));
        assert_eq!(deep.bytes(), 1600 * 800 * 4);
        let peek = peek(&path, (800, 600), (300, 200), || false).unwrap();
        assert_eq!(peek.image, (2000, 1000));
        assert_eq!((peek.fit.width, peek.fit.height), (800, 400));
        assert_eq!((peek.crop.width, peek.crop.height), (300, 200));
        assert_eq!(peek.crop_origin, (850, 400));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
