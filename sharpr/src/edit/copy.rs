//! A separate file made from an edit, for another folder, shape or format.

use std::path::{Path, PathBuf};

use super::format;
use super::recipe::Recipe;
use crate::export::{OutputFormat, Pending, ResizeError};

pub struct Copy<'a> {
    /// What the recipe applies to.
    pub base: &'a Path,
    /// Its content when the edit was made; nothing else is copied.
    pub hash: &'a str,
    pub recipe: &'a Recipe,
    pub format: OutputFormat,
    /// The wanted file. A taken name gets a number; nothing is replaced.
    pub target: PathBuf,
}

/// Writes the copy; returns where it went and its size.
pub fn write(
    copy: &Copy<'_>,
    check: &dyn Fn() -> Result<(), String>,
) -> Result<(PathBuf, (u32, u32)), String> {
    check()?;
    let text = |e: ResizeError| e.to_string();
    let unchanged = || match crate::fingerprint::hash_file(copy.base) {
        Ok(hash) if hash == copy.hash => Ok(()),
        Ok(_) => Err("the picture was changed by something else".to_string()),
        Err(error) => Err(error.to_string()),
    };
    unchanged()?;
    let bytes = std::fs::read(copy.base).map_err(|e| e.to_string())?;
    let same_kind = format::inspect(&bytes).ok().filter(|kind| {
        copy.format == OutputFormat::Original
            || (copy.format == OutputFormat::Png && *kind == format::Kind::Png)
    });
    let (encoded, size) = if same_kind.is_some() {
        // Keeps the colour profile and camera details, like a save in place.
        let image = copy.recipe.render(&format::decode(&bytes)?)?;
        let size = (image.width(), image.height());
        (format::encode(&bytes, &image)?, size)
    } else {
        drop(bytes);
        let image = crate::export::decode_oriented(copy.base).map_err(text)?;
        let image = copy.recipe.render(&image)?;
        let size = (image.width(), image.height());
        let encoded = copy
            .format
            .encode(copy.base, &image, true, 100)
            .map_err(text)?;
        (encoded, size)
    };
    unchanged()?;
    publish(copy, check, &encoded, size)
}

pub fn write_stage(
    copy: &Copy<'_>,
    source: &Path,
    buffer: &super::staging::StagedBuffer,
    check: &dyn Fn() -> Result<(), String>,
) -> Result<(PathBuf, (u32, u32)), String> {
    check()?;
    let png = copy.format == OutputFormat::Png
        || (copy.format == OutputFormat::Original
            && source
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("png")));
    if png && copy.recipe.is_identity() {
        let bytes = buffer.png(copy.recipe)?;
        return publish(copy, check, &bytes, buffer.dimensions);
    }
    let image = copy
        .recipe
        .render(&format::decode(&buffer.read_bytes()?)?)?;
    let size = (image.width(), image.height());
    let encoded = copy
        .format
        .encode(source, &image, true, 100)
        .map_err(|e| e.to_string())?;
    publish(copy, check, &encoded, size)
}

fn publish(
    copy: &Copy<'_>,
    check: &dyn Fn() -> Result<(), String>,
    encoded: &[u8],
    size: (u32, u32),
) -> Result<(PathBuf, (u32, u32)), String> {
    let text = |e: ResizeError| e.to_string();
    let folder = copy.target.parent().ok_or("No folder was chosen")?;
    std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    let target = copy.target.clone();
    let mut pending = Pending::reserve(move |suffix| numbered(&target, suffix)).map_err(text)?;
    pending.write(encoded).map_err(text)?;
    check()?;
    pending.publish().map(|path| (path, size)).map_err(text)
}

pub(super) fn numbered(target: &Path, suffix: u32) -> PathBuf {
    if suffix == 0 {
        return target.to_path_buf();
    }
    let stem = target.file_stem().unwrap_or_default().to_string_lossy();
    let extension = target.extension().unwrap_or_default().to_string_lossy();
    target.with_file_name(format!("{stem}-{}.{extension}", suffix + 1))
}

/// The format a chosen file name asks for, or `None` if Sharpr can't make it.
pub fn format_for(target: &Path, source: &Path) -> Option<OutputFormat> {
    let extension = |path: &Path| {
        let e = path.extension()?.to_str()?.to_ascii_lowercase();
        Some(if e == "jpeg" { "jpg".into() } else { e })
    };
    let wanted: String = extension(target)?;
    if extension(source).as_ref() == Some(&wanted) {
        return Some(OutputFormat::Original);
    }
    match wanted.as_str() {
        "png" => Some(OutputFormat::Png),
        "webp" => Some(OutputFormat::Webp),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::super::format::tests::{jpeg, pixels, png};
    use super::*;
    use image::ImageDecoder;

    #[test]
    fn a_copy_keeps_the_profile_and_never_replaces_a_file() {
        let dir = std::env::temp_dir().join(format!("sharpr-edit-copy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let source = dir.join("lake.jpg");
        std::fs::write(&source, jpeg(&pixels(80, 40), 1)).unwrap();
        let recipe = Recipe {
            turns: 1,
            ..Default::default()
        };
        let target = dir.join("phone/lake-phone.jpg");
        let copy = Copy {
            base: &source,
            hash: &crate::fingerprint::hash_file(&source).unwrap(),
            recipe: &recipe,
            format: format_for(&target, &source).unwrap(),
            target: target.clone(),
        };
        let ok = || Ok(());
        assert_eq!(write(&copy, &ok).unwrap(), (target.clone(), (40, 80)));
        let (second, _) = write(&copy, &ok).unwrap();
        assert_eq!(second, dir.join("phone/lake-phone-2.jpg"));
        let mut read = image::ImageReader::open(&target)
            .unwrap()
            .into_decoder()
            .unwrap();
        assert!(read.icc_profile().unwrap().is_some());
        // Another format, and a refusal that leaves nothing behind.
        let webp = Copy {
            format: OutputFormat::Webp,
            target: dir.join("lake.webp"),
            ..copy
        };
        assert_eq!(write(&webp, &ok).unwrap().1, (40, 80));
        let refused = Copy {
            target: dir.join("no.webp"),
            ..webp
        };
        let calls = std::cell::Cell::new(0);
        let stop = || {
            calls.set(calls.get() + 1);
            if calls.get() > 1 {
                Err("disabled".into())
            } else {
                Ok(())
            }
        };
        assert_eq!(write(&refused, &stop).unwrap_err(), "disabled");
        // Another picture of the same size under the same name.
        std::fs::write(&source, jpeg(&pixels(80, 40), 3)).unwrap();
        assert!(write(&refused, &ok).unwrap_err().contains("changed"));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 3);
        std::fs::write(dir.join("a.png"), png(&pixels(4, 4))).unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_name_chooses_the_format() {
        let source = Path::new("/a/b.JPEG");
        let format = |name: &str| format_for(Path::new(name), source);
        assert_eq!(format("/x/c.jpg"), Some(OutputFormat::Original));
        assert_eq!(format("/x/c.png"), Some(OutputFormat::Png));
        assert_eq!(format("/x/c.webp"), Some(OutputFormat::Webp));
        assert_eq!(format("/x/c.avif"), None);
        assert_eq!(format("/x/c"), None);
    }
}
