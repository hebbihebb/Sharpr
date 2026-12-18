//! Reading and writing the kinds of picture a save can replace in place:
//! still PNG and WebP, and ordinary JPEG. Everything that isn't pixels (colour profile,
//! camera details, the text AI tools leave in a PNG) is carried over from the
//! source as raw bytes. Anything a save would silently lose is refused with a
//! plain reason; a separate copy stays possible for those.

use std::io::Cursor;

use image::{DynamicImage, ImageDecoder, ImageReader};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Png,
    Jpeg,
    /// `lossless` is how it was compressed; a save keeps it that way.
    Webp {
        lossless: bool,
    },
}

impl Kind {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpg",
            Self::Webp { .. } => "webp",
        }
    }
}

/// Every save is made from the kept original, so a JPEG is compressed once.
const JPEG_QUALITY: i32 = 95;
const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
/// Padding some cameras and tools leave after the picture.
const TRAILING_SLACK: usize = 64;

/// What kind of picture `bytes` holds, or why a save can't replace it.
pub fn inspect(bytes: &[u8]) -> Result<Kind, String> {
    if bytes.starts_with(PNG_SIGNATURE) {
        for (name, _, _) in png_chunks(bytes)? {
            if name == b"acTL" {
                return Err("This is an animation. Save a copy instead.".into());
            }
        }
        return Ok(Kind::Png);
    }
    if bytes.starts_with(&[0xFF, 0xD8]) {
        let jpeg = jpeg_parts(bytes)?;
        if jpeg.precision != 8 || !matches!(jpeg.frame, 0xC0..=0xC2) {
            return Err("This is an unusual kind of JPEG. Save a copy instead.".into());
        }
        if !matches!(jpeg.components, 1 | 3) {
            return Err("This JPEG uses print colours (CMYK). Save a copy instead.".into());
        }
        if bytes[jpeg.end..].len() > TRAILING_SLACK && bytes[jpeg.end..].iter().any(|b| *b != 0) {
            return Err(
                "This photo carries something extra, like a motion clip or an HDR layer, \
                 that a save would lose. Save a copy instead."
                    .into(),
            );
        }
        return Ok(Kind::Jpeg);
    }
    if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        let chunks = webp_chunks(bytes)?;
        let has = |wanted: &[u8]| chunks.iter().any(|(name, _)| *name == wanted);
        if has(b"ANIM") || has(b"ANMF") {
            return Err("This is an animation. Save a copy instead.".into());
        }
        let lossless = has(b"VP8L");
        if !lossless && !has(b"VP8 ") {
            return Err("This WebP is damaged".into());
        }
        return Ok(Kind::Webp { lossless });
    }
    Err("Only PNG, JPEG and WebP pictures can be saved in place. Save a copy instead.".into())
}

/// The upright picture at full depth.
pub fn decode(bytes: &[u8]) -> Result<DynamicImage, String> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(crate::export::MAX_DECODE_BYTES);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(|e| e.to_string())?;
    let orientation = decoder.orientation().map_err(|e| e.to_string())?;
    let mut image = DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    image.apply_orientation(orientation);
    Ok(image)
}

/// Writes `image` as the same kind of file as `source`, with its metadata.
pub fn encode(source: &[u8], image: &DynamicImage) -> Result<Vec<u8>, String> {
    match inspect(source)? {
        Kind::Png => encode_png(source, image),
        Kind::Jpeg => encode_jpeg(source, image),
        kind => encode_plain(kind, &Extras::of(source), image),
    }
}

/// Writes `image`, made from `source`, as a `kind` of file. The colour
/// profile belongs to the pixels, so it is the source's; camera details may
/// come from `photo`, the picture it replaces.
pub fn encode_as(
    kind: Kind,
    source: &[u8],
    photo: &[u8],
    image: &DynamicImage,
) -> Result<Vec<u8>, String> {
    if inspect(source) == Ok(kind) {
        return encode(source, image);
    }
    let mut extras = Extras::of(source);
    if extras.exif.is_none() {
        extras.exif = Extras::of(photo).exif;
    }
    encode_plain(kind, &extras, image)
}

/// `image` as a PNG with `source`'s colour profile and nothing else: what is
/// handed to other programs.
pub fn png_like(source: &[u8], image: &DynamicImage) -> Result<Vec<u8>, String> {
    let extras = Extras {
        icc: Extras::of(source).icc,
        ..Extras::default()
    };
    encode_plain(Kind::Png, &extras, image)
}

/// An upscaler works on the numbers and drops the profile that says what
/// they mean. This gives its PNG the profile of the picture it was given.
pub fn with_profile_of(source: &[u8], result: Vec<u8>) -> Result<Vec<u8>, String> {
    let extras = Extras::of(source);
    if extras.icc.is_none() || Extras::of(&result).icc.is_some() {
        return Ok(result);
    }
    encode_plain(Kind::Png, &extras, &decode(&result)?)
}

/// What a file says about its pixels.
#[derive(Default)]
struct Extras {
    icc: Option<Vec<u8>>,
    exif: Option<Vec<u8>>,
    /// Only a WebP made from a WebP keeps it; the others carry theirs as
    /// raw parts of the file.
    xmp: Option<Vec<u8>>,
}

impl Extras {
    fn of(bytes: &[u8]) -> Self {
        let decoder = ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()
            .ok()
            .and_then(|reader| reader.into_decoder().ok());
        let Some(mut decoder) = decoder else {
            return Self::default();
        };
        let exif = decoder.exif_metadata().ok().flatten().map(|exif| {
            let plain = exif.strip_prefix(b"Exif\0\0").map(<[u8]>::to_vec);
            plain.unwrap_or(exif)
        });
        Self {
            icc: decoder.icc_profile().ok().flatten(),
            exif,
            xmp: decoder.xmp_metadata().ok().flatten(),
        }
    }
}

fn encode_plain(kind: Kind, extras: &Extras, image: &DynamicImage) -> Result<Vec<u8>, String> {
    let exif = extras.exif.clone().map(|mut exif| {
        patch_exif(&mut exif, (image.width(), image.height()));
        exif
    });
    match kind {
        Kind::Png => {
            use image::codecs::png::{CompressionType, FilterType, PngEncoder};
            use image::ImageEncoder;
            let mut out = Vec::new();
            let mut encoder = PngEncoder::new_with_quality(
                &mut out,
                CompressionType::Default,
                FilterType::Adaptive,
            );
            if let Some(icc) = extras.icc.clone() {
                encoder.set_icc_profile(icc).map_err(|e| e.to_string())?;
            }
            if let Some(exif) = exif {
                encoder.set_exif_metadata(exif).map_err(|e| e.to_string())?;
            }
            image
                .write_with_encoder(encoder)
                .map_err(|e| e.to_string())?;
            Ok(out)
        }
        Kind::Jpeg => {
            let mut carried = Vec::new();
            if let Some(exif) = exif.filter(|exif| exif.len() < 65_000) {
                carried.push((0xE1, [b"Exif\0\0".as_slice(), &exif].concat()));
            }
            if let Some(icc) = &extras.icc {
                let parts: Vec<&[u8]> = icc.chunks(65_000).collect();
                for (i, part) in parts.iter().enumerate() {
                    let number = [i as u8 + 1, parts.len() as u8];
                    carried.push((0xE2, [b"ICC_PROFILE\0", number.as_slice(), part].concat()));
                }
            }
            pack_jpeg(compress_jpeg(image)?, carried)
        }
        Kind::Webp { lossless } => {
            if image.width() > WEBP_EDGE || image.height() > WEBP_EDGE {
                return Err(format!(
                    "WebP pictures can't be larger than {WEBP_EDGE} pixels. Save a copy instead."
                ));
            }
            let plain = crate::export::webp_bytes(image, lossless, WEBP_QUALITY)
                .map_err(|e| e.to_string())?;
            let pixels: Vec<_> = webp_chunks(&plain)?
                .into_iter()
                .filter(|(name, _)| matches!(*name, b"ALPH" | b"VP8 " | b"VP8L"))
                .collect();
            let xmp = extras.xmp.as_deref().map(upright_xmp);
            if extras.icc.is_none() && exif.is_none() && xmp.is_none() {
                return Ok(plain);
            }
            let mut flags = 0u8;
            for (present, bit) in [
                (extras.icc.is_some(), 0x20),
                (image.color().has_alpha(), 0x10),
                (exif.is_some(), 0x08),
                (xmp.is_some(), 0x04),
            ] {
                if present {
                    flags |= bit;
                }
            }
            let mut head = vec![flags, 0, 0, 0];
            head.extend(&(image.width() - 1).to_le_bytes()[..3]);
            head.extend(&(image.height() - 1).to_le_bytes()[..3]);
            let mut body = b"WEBP".to_vec();
            webp_chunk(b"VP8X", &head, &mut body);
            if let Some(icc) = &extras.icc {
                webp_chunk(b"ICCP", icc, &mut body);
            }
            for (name, data) in pixels {
                webp_chunk(name, data, &mut body);
            }
            if let Some(exif) = exif {
                webp_chunk(b"EXIF", &exif, &mut body);
            }
            if let Some(xmp) = xmp {
                webp_chunk(b"XMP ", &xmp, &mut body);
            }
            let mut out = b"RIFF".to_vec();
            out.extend((body.len() as u32).to_le_bytes());
            out.extend(body);
            Ok(out)
        }
    }
}

// WebP

const WEBP_EDGE: u32 = 16_383;
const WEBP_QUALITY: u8 = 95;

/// A chunk's name and data.
type WebpChunk<'a> = (&'a [u8], &'a [u8]);

fn webp_chunks(bytes: &[u8]) -> Result<Vec<WebpChunk<'_>>, String> {
    let damaged = || "This WebP is damaged".to_string();
    let length = bytes.get(4..8).ok_or_else(damaged)?;
    let length = u32::from_le_bytes([length[0], length[1], length[2], length[3]]) as usize;
    let end = length
        .checked_add(8)
        .filter(|end| *end <= bytes.len())
        .ok_or_else(damaged)?;
    let mut chunks = Vec::new();
    let mut at = 12;
    while at + 8 <= end {
        let size = &bytes[at + 4..at + 8];
        let size = u32::from_le_bytes([size[0], size[1], size[2], size[3]]) as usize;
        let data = at
            .checked_add(8 + size)
            .filter(|stop| *stop <= end)
            .map(|stop| &bytes[at + 8..stop])
            .ok_or_else(damaged)?;
        chunks.push((&bytes[at..at + 4], data));
        at += 8 + size + size % 2;
    }
    Ok(chunks)
}

fn webp_chunk(name: &[u8], data: &[u8], out: &mut Vec<u8>) {
    out.extend(name);
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(data);
    if data.len() % 2 == 1 {
        out.push(0);
    }
}

// PNG

type Chunk<'a> = (&'a [u8], &'a [u8], &'a [u8]);

/// `(name, data, the whole chunk)` up to and including IEND.
fn png_chunks(bytes: &[u8]) -> Result<Vec<Chunk<'_>>, String> {
    let damaged = || "This PNG is damaged".to_string();
    let mut chunks = Vec::new();
    let mut at = PNG_SIGNATURE.len();
    loop {
        let head = bytes.get(at..at + 8).ok_or_else(damaged)?;
        let length = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
        let end = at
            .checked_add(length)
            .and_then(|n| n.checked_add(12))
            .filter(|end| *end <= bytes.len())
            .ok_or_else(damaged)?;
        let name = &bytes[at + 4..at + 8];
        chunks.push((name, &bytes[at + 8..end - 4], &bytes[at..end]));
        if name == b"IEND" {
            return Ok(chunks);
        }
        at = end;
    }
}

fn png_chunk(name: &[u8], data: &[u8], out: &mut Vec<u8>) {
    out.extend((data.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend(name);
    out.extend(data);
    out.extend(crc32(&out[start..]).to_be_bytes());
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
        }
    }
    !crc
}

fn encode_png(source: &[u8], image: &DynamicImage) -> Result<Vec<u8>, String> {
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    let mut plain = Vec::new();
    image
        .write_with_encoder(PngEncoder::new_with_quality(
            &mut plain,
            CompressionType::Default,
            FilterType::Adaptive,
        ))
        .map_err(|e| e.to_string())?;
    let mut carried = Vec::new();
    for (name, data, whole) in png_chunks(source)? {
        match name {
            // Colour and print size describe the samples, which keep their
            // meaning: the pixels are decoded without colour conversion.
            b"cHRM" | b"gAMA" | b"iCCP" | b"sRGB" | b"cICP" | b"mDCV" | b"cLLI" | b"pHYs"
            | b"tEXt" | b"zTXt" => carried.extend(whole),
            b"iTXt" => png_chunk(name, &upright_xmp(data), &mut carried),
            b"eXIf" => {
                let mut exif = data.to_vec();
                patch_exif(&mut exif, (image.width(), image.height()));
                png_chunk(name, &exif, &mut carried);
            }
            // Lowercase fourth letter: safe to copy after the pixels change.
            _ if name[0].is_ascii_lowercase()
                && name[3].is_ascii_lowercase()
                && name != b"tIME" =>
            {
                carried.extend(whole)
            }
            _ => {}
        }
    }
    let after_header = PNG_SIGNATURE.len() + 25;
    let mut out = Vec::with_capacity(plain.len() + carried.len());
    out.extend(&plain[..after_header]);
    out.extend(carried);
    out.extend(&plain[after_header..]);
    Ok(out)
}

// JPEG

struct Jpeg<'a> {
    /// `(marker, data)` of the segments before the pixels.
    segments: Vec<(u8, &'a [u8])>,
    frame: u8,
    precision: u8,
    components: u8,
    /// Just past the end-of-image marker.
    end: usize,
}

fn jpeg_parts(bytes: &[u8]) -> Result<Jpeg<'_>, String> {
    let damaged = || "This JPEG is damaged".to_string();
    let mut jpeg = Jpeg {
        segments: Vec::new(),
        frame: 0,
        precision: 0,
        components: 0,
        end: bytes.len(),
    };
    let mut at = 2;
    let mut scanned = false;
    loop {
        // Skip pixel data and fill bytes up to the next real marker.
        while !(bytes.get(at) == Some(&0xFF)
            && !matches!(bytes.get(at + 1), Some(0x00 | 0xD0..=0xD7 | 0xFF) | None))
        {
            if at >= bytes.len() {
                // Many files just stop after the pixels; decoders accept that.
                return if scanned { Ok(jpeg) } else { Err(damaged()) };
            }
            at += 1;
        }
        let marker = bytes[at + 1];
        if marker == 0xD9 {
            jpeg.end = at + 2;
            return if scanned { Ok(jpeg) } else { Err(damaged()) };
        }
        let size = bytes
            .get(at + 2..at + 4)
            .map(|b| usize::from(u16::from_be_bytes([b[0], b[1]])))
            .filter(|size| *size >= 2)
            .ok_or_else(damaged)?;
        let data = bytes.get(at + 4..at + 2 + size).ok_or_else(damaged)?;
        match marker {
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => {
                jpeg.frame = marker;
                jpeg.precision = *data.first().ok_or_else(damaged)?;
                jpeg.components = *data.get(5).ok_or_else(damaged)?;
            }
            0xDA => scanned = true,
            _ => {}
        }
        if !scanned {
            jpeg.segments.push((marker, data));
        }
        at += 2 + size;
    }
}

fn compress_jpeg(image: &DynamicImage) -> Result<Vec<u8>, String> {
    let gray = matches!(image, DynamicImage::ImageLuma8(_));
    let converted;
    let pixels = match image {
        DynamicImage::ImageLuma8(b) => b.as_raw(),
        DynamicImage::ImageRgb8(b) => b.as_raw(),
        _ => {
            converted = image.to_rgb8();
            converted.as_raw()
        }
    };
    let (format, sampling) = if gray {
        (turbojpeg::PixelFormat::GRAY, turbojpeg::Subsamp::Gray)
    } else {
        (turbojpeg::PixelFormat::RGB, turbojpeg::Subsamp::None)
    };
    let (width, height) = (image.width() as usize, image.height() as usize);
    (|| {
        let mut compressor = turbojpeg::Compressor::new()?;
        compressor.set_quality(JPEG_QUALITY)?;
        compressor.set_subsamp(sampling)?;
        compressor.set_optimize(true)?;
        compressor.compress_to_vec(turbojpeg::Image {
            pixels: pixels.as_slice(),
            width,
            pitch: width * format.size(),
            height,
            format,
        })
    })()
    .map_err(|e: turbojpeg::Error| e.to_string())
}

fn encode_jpeg(source: &[u8], image: &DynamicImage) -> Result<Vec<u8>, String> {
    let parts = jpeg_parts(source)?;
    let mut carried = Vec::new();
    for (marker, data) in parts.segments {
        let data = match marker {
            0xE1 if data.starts_with(b"Exif\0\0") => {
                let mut data = data.to_vec();
                patch_exif(&mut data[6..], (image.width(), image.height()));
                data
            }
            0xE1 => upright_xmp(data),
            0xE2 if data.starts_with(b"ICC_PROFILE\0") => data.to_vec(),
            // Photoshop's block holds the captions and keywords (IPTC).
            0xED | 0xFE => data.to_vec(),
            _ => continue,
        };
        carried.push((marker, data));
    }
    pack_jpeg(compress_jpeg(image)?, carried)
}

/// Puts metadata segments into a freshly compressed JPEG.
fn pack_jpeg(plain: Vec<u8>, segments: Vec<(u8, Vec<u8>)>) -> Result<Vec<u8>, String> {
    let mut carried = Vec::new();
    for (marker, data) in segments {
        carried.extend([0xFF, marker]);
        carried.extend((data.len() as u16 + 2).to_be_bytes());
        carried.extend(data);
    }
    // Right after the encoder's own JFIF header when it wrote one.
    let at = match plain.get(2..6) {
        Some([0xFF, 0xE0, high, low]) => 4 + usize::from(u16::from_be_bytes([*high, *low])),
        _ => 2,
    };
    let mut out = Vec::with_capacity(plain.len() + carried.len());
    out.extend(&plain[..at]);
    out.extend(carried);
    out.extend(&plain[at..]);
    Ok(out)
}

// Metadata that describes the old pixels

/// Marks the camera details as upright, corrects the stored size, and blanks
/// the small preview of the old picture. Unreadable parts stay as they are.
fn patch_exif(tiff: &mut [u8], (width, height): (u32, u32)) {
    let little = match tiff.get(..2) {
        Some(b"II") => true,
        Some(b"MM") => false,
        _ => return,
    };
    let u16_at = |t: &[u8], at: usize| -> Option<u16> {
        let b = t.get(at..at.checked_add(2)?)?.try_into().ok()?;
        Some(if little {
            u16::from_le_bytes(b)
        } else {
            u16::from_be_bytes(b)
        })
    };
    let u32_at = |t: &[u8], at: usize| -> Option<u32> {
        let b = t.get(at..at.checked_add(4)?)?.try_into().ok()?;
        Some(if little {
            u32::from_le_bytes(b)
        } else {
            u32::from_be_bytes(b)
        })
    };
    // Writes into an entry's value field, as the type the entry already has.
    let write = |t: &mut [u8], entry: usize, value: u32| {
        let kind = u16_at(t, entry + 2);
        let Some(field) = t.get_mut(entry + 8..entry + 12) else {
            return;
        };
        match (kind, u16::try_from(value)) {
            (Some(3), Ok(short)) => field[..2].copy_from_slice(&if little {
                short.to_le_bytes()
            } else {
                short.to_be_bytes()
            }),
            (Some(4), _) => field.copy_from_slice(&if little {
                value.to_le_bytes()
            } else {
                value.to_be_bytes()
            }),
            _ => {}
        }
    };
    let entries = |t: &[u8], directory: usize| -> Vec<(u16, usize)> {
        let count = u16_at(t, directory).unwrap_or(0);
        (0..usize::from(count))
            .filter_map(|i| {
                let entry = directory + 2 + i * 12;
                (entry + 12 <= t.len())
                    .then(|| u16_at(t, entry))
                    .flatten()
                    .map(|tag| (tag, entry))
            })
            .collect()
    };
    let Some(first) = u32_at(tiff, 4).map(|v| v as usize).filter(|v| *v > 0) else {
        return;
    };
    let mut camera = None;
    let main = entries(tiff, first);
    for &(tag, entry) in &main {
        match tag {
            0x0112 => write(tiff, entry, 1),
            0x0100 => write(tiff, entry, width),
            0x0101 => write(tiff, entry, height),
            0x8769 => camera = u32_at(tiff, entry + 8),
            _ => {}
        }
    }
    if let Some(camera) = camera {
        for (tag, entry) in entries(tiff, camera as usize) {
            match tag {
                0xA002 => write(tiff, entry, width),
                0xA003 => write(tiff, entry, height),
                _ => {}
            }
        }
    }
    let link = first + 2 + usize::from(u16_at(tiff, first).unwrap_or(0)) * 12;
    let Some(preview) = u32_at(tiff, link).map(|v| v as usize).filter(|v| *v > 0) else {
        return;
    };
    let (mut at, mut length) = (None, None);
    for (tag, entry) in entries(tiff, preview) {
        match tag {
            0x0201 => at = u32_at(tiff, entry + 8),
            0x0202 => length = u32_at(tiff, entry + 8),
            _ => {}
        }
    }
    if let (Some(at), Some(length)) = (at, length) {
        let end = (at as usize).saturating_add(length as usize);
        if let Some(bytes) = tiff.get_mut(at as usize..end) {
            bytes.fill(0);
        }
    }
    tiff[link..link + 4].fill(0);
}

/// The same bytes with any XMP orientation set to upright.
fn upright_xmp(data: &[u8]) -> Vec<u8> {
    let mut data = data.to_vec();
    for key in [b"tiff:Orientation=\"".as_slice(), b"tiff:Orientation>"] {
        let found: Vec<usize> = data
            .windows(key.len() + 1)
            .enumerate()
            .filter(|(_, w)| w.starts_with(key) && (b'1'..=b'8').contains(&w[key.len()]))
            .map(|(at, _)| at + key.len())
            .collect();
        for at in found {
            data[at] = b'1';
        }
    }
    data
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use image::{ImageEncoder, Rgb, RgbImage};

    /// Camera details with a rotation, sizes and a preview.
    pub fn exif(orientation: u16) -> Vec<u8> {
        let mut t = b"II\x2A\0\x08\0\0\0".to_vec();
        let entry = |t: &mut Vec<u8>, tag: u16, kind: u16, value: u32| {
            t.extend(tag.to_le_bytes());
            t.extend(kind.to_le_bytes());
            t.extend(1u32.to_le_bytes());
            t.extend(value.to_le_bytes());
        };
        t.extend(2u16.to_le_bytes());
        entry(&mut t, 0x0112, 3, u32::from(orientation));
        entry(&mut t, 0x8769, 4, 38);
        t.extend(68u32.to_le_bytes());
        assert_eq!(t.len(), 38);
        t.extend(2u16.to_le_bytes());
        entry(&mut t, 0xA002, 4, 9999);
        entry(&mut t, 0xA003, 4, 9999);
        t.extend(0u32.to_le_bytes());
        assert_eq!(t.len(), 68);
        t.extend(2u16.to_le_bytes());
        entry(&mut t, 0x0201, 4, 98);
        entry(&mut t, 0x0202, 4, 7);
        t.extend(0u32.to_le_bytes());
        assert_eq!(t.len(), 98);
        t.extend(b"PREVIEW");
        t
    }

    pub fn pixels(width: u32, height: u32) -> RgbImage {
        RgbImage::from_fn(width, height, |x, y| {
            Rgb([(x * 3) as u8, (y * 5) as u8, (x + y) as u8])
        })
    }

    pub fn jpeg(image: &RgbImage, orientation: u16) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 98);
        encoder
            .set_icc_profile(include_bytes!("../../tests/assets/srgb.icc").to_vec())
            .unwrap();
        encoder.set_exif_metadata(exif(orientation)).unwrap();
        encoder
            .write_image(
                image.as_raw(),
                image.width(),
                image.height(),
                image::ExtendedColorType::Rgb8,
            )
            .unwrap();
        bytes
    }

    pub fn png(image: &RgbImage) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, image.width(), image.height());
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_source_gamma(png::ScaledFloat::new(0.45455));
        encoder
            .add_text_chunk("parameters".into(), "a lake, steps: 30".into())
            .unwrap();
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(image.as_raw()).unwrap();
        writer.finish().unwrap();
        bytes
    }

    fn decoder(bytes: &[u8]) -> impl ImageDecoder + '_ {
        ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()
            .unwrap()
            .into_decoder()
            .unwrap()
    }

    #[test]
    fn a_saved_jpeg_is_upright_and_keeps_its_profile_and_camera_details() {
        let source = jpeg(&pixels(64, 40), 6);
        assert_eq!(inspect(&source), Ok(Kind::Jpeg));
        let upright = decode(&source).unwrap();
        assert_eq!((upright.width(), upright.height()), (40, 64));
        let saved = encode(&source, &upright).unwrap();
        assert_eq!(inspect(&saved), Ok(Kind::Jpeg));
        // Not turned a second time when shown.
        let again = decode(&saved).unwrap().to_rgb8();
        assert_eq!(again.dimensions(), (40, 64));
        let worst = again
            .as_raw()
            .iter()
            .zip(upright.to_rgb8().as_raw())
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap();
        assert!(worst < 24, "{worst}");
        let mut read = decoder(&saved);
        assert_eq!(
            read.icc_profile().unwrap().unwrap(),
            include_bytes!("../../tests/assets/srgb.icc")
        );
        let details = read.exif_metadata().unwrap().unwrap();
        assert_eq!(details[18], 1, "orientation");
        assert_eq!(details[48..52], 40u32.to_le_bytes());
        assert_eq!(details[60..64], 64u32.to_le_bytes());
        assert!(!details.windows(7).any(|w| w == b"PREVIEW"));
    }

    #[test]
    fn a_saved_png_keeps_pixels_colour_and_the_text_ai_tools_write() {
        let image = pixels(50, 30);
        let source = png(&image);
        let saved = encode(&source, &decode(&source).unwrap()).unwrap();
        assert_eq!(decode(&saved).unwrap().to_rgb8(), image);
        let reader = png::Decoder::new(Cursor::new(&saved)).read_info().unwrap();
        assert!(reader.info().gamma().is_some());
        let text = &reader.info().uncompressed_latin1_text[0];
        assert_eq!(
            (text.keyword.as_str(), text.text.as_str()),
            ("parameters", "a lake, steps: 30")
        );
        // Deep colour and transparency survive too.
        let deep = DynamicImage::ImageRgba16(image::ImageBuffer::from_fn(20, 20, |x, y| {
            image::Rgba([x as u16 * 3001, y as u16 * 2999, 7, 30000])
        }));
        let mut bytes = Vec::new();
        deep.write_to(&mut Cursor::new(&mut bytes), image::ImageFormat::Png)
            .unwrap();
        assert_eq!(decode(&encode(&bytes, &deep).unwrap()).unwrap(), deep);
    }

    #[test]
    fn a_turned_png_is_not_turned_twice() {
        let image = pixels(50, 30);
        let mut turned = Vec::new();
        let plain = png(&image);
        turned.extend(&plain[..33]);
        png_chunk(b"eXIf", &exif(6), &mut turned);
        turned.extend(&plain[33..]);
        let upright = decode(&turned).unwrap();
        assert_eq!((upright.width(), upright.height()), (30, 50));
        let saved = encode(&turned, &upright).unwrap();
        assert_eq!(decode(&saved).unwrap(), upright);
    }

    #[test]
    fn pictures_a_save_would_damage_are_refused() {
        let base = png(&pixels(8, 8));
        let mut animated = base[..33].to_vec();
        png_chunk(b"acTL", &[0, 0, 0, 2, 0, 0, 0, 0], &mut animated);
        animated.extend(&base[33..]);
        assert!(inspect(&animated).unwrap_err().contains("animation"));
        let photo = jpeg(&pixels(16, 16), 1);
        let mut clip = photo.clone();
        clip.extend([7; 500]);
        assert!(inspect(&clip).unwrap_err().contains("motion clip"));
        let mut padded = photo.clone();
        padded.extend([0; 500]);
        assert_eq!(inspect(&padded), Ok(Kind::Jpeg));
        let mut cmyk = photo.clone();
        let frame = cmyk.windows(2).position(|w| w == [0xFF, 0xC0]).unwrap();
        cmyk[frame + 9] = 4;
        assert!(inspect(&cmyk).unwrap_err().contains("CMYK"));
        let mut moving = b"WEBP".to_vec();
        webp_chunk(b"VP8X", &[2, 0, 0, 0, 7, 0, 0, 7, 0, 0], &mut moving);
        webp_chunk(b"ANIM", &[0; 6], &mut moving);
        let moving = [b"RIFF", &(moving.len() as u32).to_le_bytes()[..], &moving].concat();
        assert!(inspect(&moving).unwrap_err().contains("animation"));
        for broken in [&base[..40], &photo[..60], b"RIFF\0\0\0\0WEBPVP8 ", b""] {
            assert!(inspect(broken).is_err());
        }
    }

    /// Every kind made from every kind keeps size, upright pixels, the
    /// profile and the camera details.
    #[test]
    fn a_version_of_another_kind_keeps_what_belongs_to_the_picture() {
        let icc = include_bytes!("../../tests/assets/srgb.icc");
        let photo = jpeg(&pixels(64, 40), 6);
        let upright = decode(&photo).unwrap();
        let kinds = [
            Kind::Png,
            Kind::Jpeg,
            Kind::Webp { lossless: true },
            Kind::Webp { lossless: false },
        ];
        for from in kinds {
            let source = encode_as(from, &photo, &photo, &upright).unwrap();
            for to in kinds {
                let saved = encode_as(to, &source, &photo, &upright).unwrap();
                assert_eq!(inspect(&saved), Ok(to), "{from:?} to {to:?}");
                let image = decode(&saved).unwrap();
                assert_eq!((image.width(), image.height()), (40, 64));
                if matches!(to, Kind::Png | Kind::Webp { lossless: true }) {
                    assert_eq!(image.to_rgb8(), upright.to_rgb8());
                }
                let extras = Extras::of(&saved);
                assert_eq!(extras.icc.as_deref(), Some(icc.as_slice()));
                assert_eq!(extras.exif.unwrap()[18], 1);
            }
        }
        // An upscaler's plain PNG is given the meaning of its colours.
        let mut plain = Vec::new();
        upright
            .write_to(&mut Cursor::new(&mut plain), image::ImageFormat::Png)
            .unwrap();
        let dressed = with_profile_of(&photo, plain.clone()).unwrap();
        assert_eq!(Extras::of(&dressed).icc.as_deref(), Some(icc.as_slice()));
        assert_eq!(decode(&dressed).unwrap(), decode(&plain).unwrap());
        // Transparency survives in WebP, with metadata around it.
        let clear = DynamicImage::ImageRgba8(image::RgbaImage::from_fn(9, 7, |x, y| {
            image::Rgba([x as u8, y as u8, 3, (x * 20) as u8])
        }));
        for lossless in [true, false] {
            let saved = encode_as(Kind::Webp { lossless }, &photo, &photo, &clear).unwrap();
            let read = decode(&saved).unwrap().to_rgba8();
            assert_eq!(read.get_pixel(3, 3)[3], 60);
        }
    }

    #[test]
    fn xmp_orientation_is_reset_without_touching_the_rest() {
        assert_eq!(
            upright_xmp(b"<a tiff:Orientation=\"6\" b=\"6\"/><tiff:Orientation>8</x>"),
            b"<a tiff:Orientation=\"1\" b=\"6\"/><tiff:Orientation>1</x>"
        );
    }
}
