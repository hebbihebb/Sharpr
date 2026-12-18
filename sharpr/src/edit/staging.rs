//! In-memory Edit takes. Only explicit routing or a vault save publishes pixels.
use std::borrow::Cow;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{atomic::AtomicBool, Arc};

use super::{
    copy, format,
    mask::{rasterize_mask, Mask},
    recipe::Recipe,
    vault::hash_bytes,
};
use crate::{
    comfy::{self, ComfyError, Preset, ProgressEvent, RunGuard},
    export::Pending,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Provenance {
    Original,
    InFolder,
    AiPreset { preset_id: String, label: String },
    ShapeEdit,
    External { program: String },
    Linked { label: String },
    Inferred { badge: String },
}

fn preset_badge(id: &str, label: &str) -> Option<String> {
    let key = format!("{id} {label}").to_lowercase();
    if key.contains("kandinsky") {
        Some("Upscaled · Kandinsky".into())
    } else if key.contains("seedvr") {
        Some("Upscaled · SeedVR2".into())
    } else if key.contains("upscale") {
        let variant = label
            .rsplit_once('(')
            .and_then(|(_, tail)| tail.split_once(')'))
            .map(|(v, _)| v.trim())
            .filter(|v| !v.is_empty());
        Some(variant.map_or_else(|| "Upscaled".into(), |v| format!("Upscaled · {v}")))
    } else if key.contains("logo") || key.contains("clean") {
        Some("Logo Removed".into())
    } else {
        None
    }
}

pub fn format_preset_badge(preset_id: &str, label: &str) -> String {
    preset_badge(preset_id, label)
        .unwrap_or_else(|| label.trim().trim_end_matches('…').trim_end().into())
}

fn stem(path: &Path) -> Cow<'_, str> {
    path.file_stem().unwrap_or_default().to_string_lossy()
}
fn folder(path: &Path) -> Option<Cow<'_, str>> {
    path.parent()?.file_name().map(|s| s.to_string_lossy())
}

fn recognized(name: &str) -> Option<Provenance> {
    let key = name.to_lowercase();
    let has = |word: &str| {
        key.split(|c: char| !c.is_ascii_alphanumeric())
            .any(|part| part == word)
    };
    let badge = if has("logo") || has("cleaned") || has("clean") {
        "Logo Removed"
    } else if has("kandinsky") {
        "Upscaled · Kandinsky"
    } else if has("seedvr") || has("seedvr2") {
        "Upscaled · SeedVR2"
    } else if has("upscale") || has("upscaled") {
        "Upscaled"
    } else if has("phone") {
        "Phone Crop"
    } else if has("crop") || has("cropped") {
        "Cropped"
    } else if has("edited") {
        return Some(Provenance::ShapeEdit);
    } else if has("original") {
        return Some(Provenance::Original);
    } else {
        return None;
    };
    Some(Provenance::Inferred {
        badge: badge.into(),
    })
}

impl Provenance {
    pub fn badge(&self) -> String {
        match self {
            Self::Original => "Original".into(),
            Self::InFolder => "Current".into(),
            Self::AiPreset { preset_id, label } => format_preset_badge(preset_id, label),
            Self::ShapeEdit => "Edited".into(),
            Self::External { program } => program.clone(),
            Self::Linked { label } => preset_badge("", label).unwrap_or_else(|| label.clone()),
            Self::Inferred { badge } => badge.clone(),
        }
    }
    pub fn from_path(path: &Path) -> Self {
        recognized(&stem(path))
            .or_else(|| recognized(&folder(path)?))
            .unwrap_or_else(|| Self::Inferred {
                badge: folder(path).unwrap_or_else(|| stem(path)).into_owned(),
            })
    }
}

/// Keep the first occurrence of each badge short. Qualify repeated ones in
/// selection order, including files with identical names in different roots.
pub fn infer_for_paths(paths: &[PathBuf]) -> Vec<Provenance> {
    let stems: Vec<_> = paths.iter().map(|p| stem(p).to_lowercase()).collect();
    let mut seen = HashSet::new();
    paths
        .iter()
        .zip(&stems)
        .map(|(path, base)| {
            let is_base = !base.is_empty()
                && stems.iter().any(|other| {
                    other
                        .strip_prefix(base)
                        .is_some_and(|tail| tail.starts_with(['_', '-', ' ', '.', '(']))
                });
            let provenance = recognized(base)
                .or_else(|| recognized(&folder(path)?))
                .unwrap_or_else(|| {
                    if is_base {
                        Provenance::Original
                    } else {
                        Provenance::from_path(path)
                    }
                });
            let label = provenance.badge();
            if seen.insert(label.clone()) {
                return provenance;
            }
            let detail = stem(path);
            let mut badge = format!("{label} · {detail}");
            let mut n = 2;
            while !seen.insert(badge.clone()) {
                badge = format!("{label} · {detail} ({n})");
                n += 1;
            }
            Provenance::Inferred { badge }
        })
        .collect()
}

#[derive(Clone, Debug)]
pub struct StagedBuffer {
    pub bytes: Arc<Vec<u8>>,
    pub dimensions: (u32, u32),
    pub format: String,
    pub hash: String,
}
impl StagedBuffer {
    pub fn from_bytes(bytes: Vec<u8>, format: impl Into<String>) -> Result<Self, String> {
        let image = format::decode(&bytes)?;
        let dimensions = (image.width(), image.height());
        drop(image);
        Ok(Self {
            hash: hash_bytes(&bytes),
            bytes: Arc::new(bytes),
            dimensions,
            format: format.into(),
        })
    }
    pub fn byte_len(&self) -> usize {
        self.bytes.len()
    }

    pub(crate) fn png(&self, recipe: &Recipe) -> Result<Cow<'_, [u8]>, String> {
        let bytes = self.bytes.as_slice();
        if recipe.is_identity() && bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            return Ok(Cow::Borrowed(bytes));
        }
        let image = format::decode(bytes)?;
        let image = if recipe.is_identity() {
            image
        } else {
            recipe.render(&image)?
        };
        format::png_like(bytes, &image).map(Cow::Owned)
    }
}

#[derive(Clone, Debug)]
pub struct StagedCandidate {
    pub id: String,
    pub parent_id: Option<String>,
    pub provenance: Provenance,
    pub buffer: StagedBuffer,
    pub recipe: Recipe,
    pub is_disk_backed: bool,
}

const ORIGINAL: &str = "original";
#[derive(Clone, Debug)]
pub struct StagingStack {
    source_path: PathBuf,
    candidates: Vec<StagedCandidate>,
    active_id: String,
    next_seq: u64,
}
impl StagingStack {
    pub fn new(source_path: PathBuf, original: StagedBuffer) -> Self {
        Self {
            source_path,
            candidates: vec![StagedCandidate {
                id: ORIGINAL.into(),
                parent_id: None,
                provenance: Provenance::Original,
                buffer: original,
                recipe: Recipe::default(),
                is_disk_backed: true,
            }],
            active_id: ORIGINAL.into(),
            next_seq: 1,
        }
    }
    pub fn stage(
        &mut self,
        parent_id: &str,
        provenance: Provenance,
        buffer: StagedBuffer,
    ) -> String {
        let parent = self
            .get(parent_id)
            .unwrap_or_else(|| self.original())
            .id
            .clone();
        let id = format!("staged-{}", self.next_seq);
        self.next_seq += 1;
        self.candidates.push(StagedCandidate {
            id: id.clone(),
            parent_id: Some(parent),
            provenance,
            buffer,
            recipe: Recipe::default(),
            is_disk_backed: false,
        });
        self.active_id = id.clone();
        id
    }
    pub(crate) fn select_disk(&mut self, buffer: StagedBuffer, label: String) {
        let id = format!("disk-{}", buffer.hash);
        if !self.select(&id) {
            self.candidates.push(StagedCandidate {
                id: id.clone(),
                parent_id: Some(ORIGINAL.into()),
                provenance: Provenance::Inferred { badge: label },
                buffer,
                recipe: Recipe::default(),
                is_disk_backed: true,
            });
            self.active_id = id;
        }
    }
    pub fn active(&self) -> &StagedCandidate {
        self.get(&self.active_id).unwrap_or_else(|| self.original())
    }
    #[cfg(test)]
    pub fn active_id(&self) -> &str {
        &self.active_id
    }
    pub fn get(&self, id: &str) -> Option<&StagedCandidate> {
        self.candidates.iter().find(|c| c.id == id)
    }
    pub fn select(&mut self, id: &str) -> bool {
        if self.get(id).is_none() {
            return false;
        }
        self.active_id = id.into();
        true
    }
    pub fn original(&self) -> &StagedCandidate {
        &self.candidates[0]
    }
    pub fn previous_of(&self, id: &str) -> Option<&StagedCandidate> {
        let parent = self.get(id)?.parent_id.as_deref()?;
        self.get(parent).or_else(|| Some(self.original()))
    }
    pub fn candidates(&self) -> &[StagedCandidate] {
        &self.candidates
    }
    #[cfg(test)]
    pub fn staged_count(&self) -> usize {
        self.candidates.iter().filter(|c| !c.is_disk_backed).count()
    }
    pub fn has_staged(&self) -> bool {
        self.candidates.iter().any(|c| !c.is_disk_backed)
    }
    pub fn discard(&mut self, id: &str) -> bool {
        let Some(index) = self
            .candidates
            .iter()
            .position(|c| c.id == id && !c.is_disk_backed)
        else {
            return false;
        };
        let parent = self
            .candidates
            .remove(index)
            .parent_id
            .unwrap_or_else(|| ORIGINAL.into());
        for child in &mut self.candidates {
            if child.parent_id.as_deref() == Some(id) {
                child.parent_id = Some(parent.clone())
            }
        }
        if self.active_id == id {
            self.active_id = parent
        }
        true
    }
    #[cfg(test)]
    pub fn discard_all_staged(&mut self) -> usize {
        let before = self.candidates.len();
        self.candidates.retain(|c| c.is_disk_backed);
        self.active_id = ORIGINAL.into();
        before - self.candidates.len()
    }
    #[cfg(test)]
    pub fn chain_summary(&self, id: &str) -> String {
        let mut current = self.get(id);
        let mut labels = Vec::new();
        while let Some(c) = current {
            labels.push(c.provenance.badge());
            current = self.previous_of(&c.id);
        }
        labels.reverse();
        labels.join(" → ")
    }

    /// An explicit recipe replaces the active take's pending adjustments.
    #[allow(clippy::too_many_arguments)]
    pub fn run_ai_preset(
        &mut self,
        server_url: &str,
        preset: &Preset,
        recipe: Option<&Recipe>,
        mask: Option<&Mask>,
        guard: &RunGuard,
        cancel: &Arc<AtomicBool>,
        on_progress: impl FnMut(ProgressEvent),
    ) -> Result<String, ComfyError> {
        guard.check_not_disabled(&self.source_path)?;
        let active = self.active();
        let recipe = recipe.unwrap_or(&active.recipe);
        let (_, _, w, h) = recipe.pixels(active.buffer.dimensions);
        if mask.is_some_and(|m| m.size != (w, h)) {
            return Err(ComfyError::Preset(
                "Mask size does not match the edited picture".into(),
            ));
        }
        let bytes = active.buffer.png(recipe).map_err(ComfyError::Io)?;
        let pixels = mask.map(|m| rasterize_mask(&m.ops, w, h));
        let name = self
            .source_path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy();
        let output = comfy::run_preset_from_bytes(
            server_url,
            preset,
            &name,
            &bytes,
            pixels.as_deref().map(|p| (p, w, h)),
            Some(&self.source_path),
            guard,
            cancel,
            on_progress,
        )?;
        let buffer = StagedBuffer::from_bytes(output, "PNG").map_err(ComfyError::Io)?;
        let parent = self.active_id.clone();
        Ok(self.stage(
            &parent,
            Provenance::AiPreset {
                preset_id: preset.id.clone(),
                label: preset.label.clone(),
            },
            buffer,
        ))
    }
}

pub fn route_staged_to_folder(
    source_path: &Path,
    candidate: &StagedCandidate,
    dest_dir: &Path,
    check_allowed: &dyn Fn() -> Result<(), String>,
) -> Result<PathBuf, String> {
    check_allowed()?;
    let bytes = candidate.buffer.png(&candidate.recipe)?;
    let mut name = source_path
        .file_stem()
        .ok_or("Missing picture name")?
        .to_owned();
    name.push(".png");
    let target = dest_dir.join(name);
    check_allowed()?;
    std::fs::create_dir_all(dest_dir).map_err(|e| e.to_string())?;
    let mut pending = Pending::reserve(move |suffix| copy::numbered(&target, suffix))
        .map_err(|e| e.to_string())?;
    pending.write(&bytes).map_err(|e| e.to_string())?;
    check_allowed()?;
    pending.publish().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::comfy::{preset::load_preset, tests::FakeServer, PresetMode};
    use crate::edit::{
        format::tests::{jpeg, pixels, png},
        mask::MaskOp,
        vault::{SaveError, Vault},
    };
    use std::fs;

    struct Temp(PathBuf);
    impl Temp {
        fn new() -> Self {
            let path =
                std::env::temp_dir().join(format!("sharpr-stage-{}", comfy::client::random_u64()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn files(path: &Path) -> usize {
        fs::read_dir(path)
            .unwrap()
            .map(|entry| {
                let p = entry.unwrap().path();
                if p.is_dir() {
                    files(&p)
                } else {
                    1
                }
            })
            .sum()
    }
    fn buffer() -> StagedBuffer {
        StagedBuffer::from_bytes(png(&pixels(48, 32)), "PNG").unwrap()
    }

    #[test]
    fn chaining_upscale_and_masked_cleanup_never_touches_library_or_vault() {
        let tmp = Temp::new();
        let library = tmp.0.join("library");
        let vault = tmp.0.join("vault");
        fs::create_dir(&library).unwrap();
        fs::create_dir(&vault).unwrap();
        let path = library.join("absent.jpg");
        let preset_path = tmp.0.join("kandinsky.json");
        fs::write(
            &preset_path,
            r#"{
            "24":{"class_type":"LoadImage","inputs":{"image":"x.png"}},
            "45":{"class_type":"SaveImage","inputs":{"images":["24",0]}}
        }"#,
        )
        .unwrap();
        let mut preset = load_preset(&preset_path).unwrap();
        let server = FakeServer::start();
        let cancel = Arc::new(AtomicBool::new(false));
        let original = StagedBuffer::from_bytes(jpeg(&pixels(48, 32), 6), "JPEG").unwrap();
        assert_eq!(original.dimensions, (32, 48));
        let mut stack = StagingStack::new(path.clone(), original);
        let mut guard = RunGuard {
            disabled_folders: vec![library.clone()],
            expected_stamp: Some((1, 2)),
        };
        let err = comfy::run_preset_from_bytes(
            &server.url,
            &preset,
            "x.png",
            &buffer().bytes,
            None,
            Some(&path),
            &guard,
            &cancel,
            |_| {},
        )
        .unwrap_err();
        assert!(err.to_string().contains("disabled"));
        guard.disabled_folders.clear();
        let turn = Recipe {
            turns: 1,
            ..Default::default()
        };
        let up = stack
            .run_ai_preset(
                &server.url,
                &preset,
                Some(&turn),
                None,
                &guard,
                &cancel,
                |_| {},
            )
            .unwrap();
        assert_eq!(stack.active().buffer.dimensions, (96, 64));
        assert_eq!(files(&library) + files(&vault), 0);
        preset.id = "logo".into();
        preset.label = "Clean logo".into();
        preset.mode = PresetMode::RoiInpaint;
        preset.bindings.mask_node = Some("25".into());
        preset.prompt_template.insert(
            "25".into(),
            serde_json::json!({"class_type":"LoadImageMask","inputs":{"image":"m.png"}}),
        );
        let mask = Mask {
            size: (96, 64),
            ops: vec![MaskOp::Rect {
                x0: 12.,
                y0: 12.,
                x1: 23.,
                y1: 24.,
            }],
        };
        let clean = stack
            .run_ai_preset(
                &server.url,
                &preset,
                None,
                Some(&mask),
                &guard,
                &cancel,
                |_| {},
            )
            .unwrap();
        assert_eq!(
            stack.chain_summary(&clean),
            "Original → Upscaled · Kandinsky → Logo Removed"
        );
        assert_eq!(stack.previous_of(&clean).unwrap().id, up);
        assert_eq!(stack.active().buffer.dimensions, (96, 64));
        use image::ImageDecoder;
        let mut decoder = image::codecs::png::PngDecoder::new(std::io::Cursor::new(
            stack.active().buffer.bytes.as_slice(),
        ))
        .unwrap();
        assert_eq!(
            decoder.icc_profile().unwrap().unwrap(),
            include_bytes!("../../tests/assets/srgb.icc")
        );
        let received = server.received.lock().unwrap();
        assert_eq!(received.len(), 3);
        assert_eq!(received[0].dimensions(), (48, 32));
        // ROI pads the upload to multiples of 64, then stitches at native size.
        assert_eq!(received[1].dimensions(), (128, 64));
        assert_eq!(received[2].dimensions(), (128, 64));
        assert_eq!(stack.active().buffer.format, "PNG");
        assert!(received[2].pixels().any(|p| p[0] == 255));
        assert_eq!(files(&library), 0);
        assert_eq!(files(&vault), 0);
    }

    #[test]
    fn provenance_requires_whole_words() {
        for path in ["saxophone.jpg", "iPhone/sunset.jpg"] {
            assert_ne!(Provenance::from_path(Path::new(path)).badge(), "Phone Crop");
        }
    }

    #[test]
    fn badges_distinguish_related_and_unrelated_files() {
        assert_eq!(Provenance::InFolder.badge(), "Current");
        assert_eq!(
            Provenance::External {
                program: "Krita".into()
            }
            .badge(),
            "Krita"
        );
        assert_eq!(
            Provenance::Linked {
                label: "Clean logo".into()
            }
            .badge(),
            "Logo Removed"
        );
        assert_eq!(
            format_preset_badge("", "Upscale 4K (Kandinsky)"),
            "Upscaled · Kandinsky"
        );
        assert_eq!(format_preset_badge("seedvr", "4K"), "Upscaled · SeedVR2");
        assert_eq!(
            format_preset_badge("", "Upscale (Detail)"),
            "Upscaled · Detail"
        );
        assert_eq!(format_preset_badge("", "Denoise… "), "Denoise");
        let paths = [
            "pics/wallhaven-9d8x2k.png",
            "pics/wallhaven-9d8x2k_upscaled_kandinsky.png",
            "pics/wallhaven-9d8x2k_upscaled_kandinsky_cleaned.png",
            "phone/a.png",
            "pics/a.png",
            "pics/b.png",
            "pics/a.png",
        ]
        .map(PathBuf::from);
        let provenance = infer_for_paths(&paths);
        assert_eq!(provenance[0], Provenance::Original);
        let badges: Vec<_> = provenance.iter().map(Provenance::badge).collect();
        assert_eq!(
            &badges[..4],
            [
                "Original",
                "Upscaled · Kandinsky",
                "Logo Removed",
                "Phone Crop"
            ]
        );
        assert_eq!(badges.iter().collect::<HashSet<_>>().len(), paths.len());
    }

    #[test]
    fn discard_releases_pixels_and_reparents_children() {
        let mut stack = StagingStack::new("x.png".into(), buffer());
        let a = stack.stage(ORIGINAL, Provenance::ShapeEdit, buffer());
        let first = Arc::downgrade(&stack.active().buffer.bytes);
        let b = stack.stage(&a, Provenance::ShapeEdit, buffer());
        let second = Arc::downgrade(&stack.active().buffer.bytes);
        assert!(!stack.discard(ORIGINAL));
        assert_eq!(stack.staged_count(), 2);
        assert!(stack.select(&a));
        assert!(stack.discard(&a));
        assert!(first.upgrade().is_none());
        assert_eq!(stack.active_id(), ORIGINAL);
        assert_eq!(stack.previous_of(&b).unwrap().id, ORIGINAL);
        assert!(stack.select(&b));
        assert_eq!(stack.discard_all_staged(), 1);
        assert!(second.upgrade().is_none());
        assert_eq!(stack.candidates().len(), 1);
        assert!(!stack.has_staged());
        assert_eq!(stack.active_id(), ORIGINAL);
    }

    #[test]
    fn routing_never_replaces_and_rechecks_before_publish() {
        let tmp = Temp::new();
        let path = tmp.0.join("a.png");
        fs::write(&path, b"existing").unwrap();
        let stack = StagingStack::new(path.clone(), buffer());
        let mut candidate = stack.active().clone();
        let out = route_staged_to_folder(&path, &candidate, &tmp.0, &|| Ok(())).unwrap();
        assert_eq!(fs::read(&out).unwrap(), *candidate.buffer.bytes);
        assert_eq!(
            fs::metadata(&out).unwrap().len() as usize,
            candidate.buffer.byte_len()
        );
        candidate.recipe.turns = 1;
        let next = route_staged_to_folder(&path, &candidate, &tmp.0, &|| Ok(())).unwrap();
        assert_ne!(out, next);
        assert_eq!(image::image_dimensions(next).unwrap(), (32, 48));
        assert!(
            route_staged_to_folder(&path, &candidate, &tmp.0, &|| Err("disabled".into())).is_err()
        );
        assert!(route_staged_to_folder(&path, &candidate, &tmp.0, &|| {
            if files(&tmp.0) > 3 {
                Err("disabled".into())
            } else {
                Ok(())
            }
        })
        .is_err());
        assert_eq!(files(&tmp.0), 3);
        assert_eq!(fs::read(&path).unwrap(), b"existing");
    }

    #[test]
    fn staged_save_preserves_original_and_undo_restores_every_byte() {
        let tmp = Temp::new();
        let path = tmp.0.join("a.jpg");
        let original = jpeg(&pixels(20, 10), 1);
        fs::write(&path, &original).unwrap();
        let vault = Vault::new(tmp.0.join("vault"));
        let staged = buffer();
        let recipe = Recipe {
            turns: 1,
            ..Default::default()
        };
        let record = vault
            .save_staged_bytes(
                &path,
                &hash_bytes(&original),
                &staged.bytes,
                Some(&recipe),
                "Upscaled",
            )
            .unwrap()
            .record;
        assert_eq!(image::image_dimensions(&path).unwrap(), (32, 48));
        assert_eq!(record.head.base.hash, staged.hash);
        assert_eq!(
            fs::read(vault.file(&record, &record.original)).unwrap(),
            original
        );
        assert!(matches!(
            vault.save_staged_bytes(&path, &hash_bytes(&original), &staged.bytes, None, "stale"),
            Err(SaveError::Changed)
        ));
        vault
            .undo(&path, &record.head.hash, record.generation)
            .unwrap();
        assert_eq!(fs::read(path).unwrap(), original);
    }
}
