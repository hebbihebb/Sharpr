//! Pictures waiting for the AI server. The list is kept in a file beside the
//! kept originals, so a batch goes on after Sharpr was closed. Each result
//! becomes a version of its picture; the picture itself isn't touched.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::format;
use super::mask::{rasterize_mask, Mask};
use super::recipe::Recipe;
use super::vault::{Mark, Record, SaveError, Standing, Vault};
use crate::comfy::{self, ComfyError, Preset, ProgressEvent, RunGuard};

const FILE: &str = "ai-queue.json";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Job {
    pub id: u64,
    pub path: PathBuf,
    /// The preset's id, and its name when it was asked for.
    pub preset: String,
    pub label: String,
    /// What the canvas showed: the content it was made from and the recipe.
    /// Without it, the picture as it is in its folder by then.
    #[serde(default)]
    pub canvas: Option<(String, Recipe)>,
    #[serde(default)]
    pub mask: Option<Mask>,
    /// Jobs asked for together; their results go to the review.
    #[serde(default)]
    pub batch: Option<u64>,
}

impl Job {
    pub fn standing(&self) -> Standing {
        match self.batch {
            Some(_) => Standing::Review(Mark::None),
            None => Standing::Undecided,
        }
    }
}

/// The jobs in order; the first is the one being worked on.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Queue {
    pub jobs: Vec<Job>,
    next: u64,
}

impl Queue {
    pub fn load(root: &Path) -> Self {
        std::fs::read(root.join(FILE))
            .ok()
            .and_then(|text| serde_json::from_slice(&text).ok())
            .unwrap_or_default()
    }

    /// Writes the list; a half-written one never replaces a good one.
    pub fn store(&self, root: &Path) -> std::io::Result<()> {
        let target = root.join(FILE);
        if self.jobs.is_empty() {
            return match std::fs::remove_file(target) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            };
        }
        std::fs::create_dir_all(root)?;
        let temp = root.join(format!("{FILE}.new"));
        let mut file = std::fs::File::create(&temp)?;
        file.write_all(&serde_json::to_vec(self)?)?;
        file.sync_all()?;
        std::fs::rename(temp, target)
    }

    /// A number for a job or a batch that no earlier one had.
    pub fn number(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    /// Adds a job unless the same one is waiting already.
    pub fn add(&mut self, mut job: Job) -> bool {
        let same = |other: &Job| {
            (&other.path, &other.preset, &other.canvas, &other.mask)
                == (&job.path, &job.preset, &job.canvas, &job.mask)
        };
        if self.jobs.iter().any(same) {
            return false;
        }
        job.id = self.number();
        self.jobs.push(job);
        true
    }
}

/// Where the server is and what it may not be given.
pub struct Server {
    pub url: String,
    pub presets: PathBuf,
    pub disabled: Vec<PathBuf>,
}

/// Runs one job to the end and keeps its result as a version.
pub fn run(
    job: &Job,
    vault: &Vault,
    server: &Server,
    cancel: &Arc<AtomicBool>,
    progress: impl FnMut(ProgressEvent),
) -> Result<(Record, String), ComfyError> {
    let failed = |error: SaveError| ComfyError::Io(error.to_string());
    let guard = RunGuard {
        disabled_folders: server.disabled.clone(),
        expected_stamp: None,
    };
    guard.check_not_disabled(&job.path)?;
    if !job.path.is_file() {
        return Err(ComfyError::Io("The picture isn't there any more".into()));
    }
    let preset: Preset = comfy::discover_presets(&server.presets)
        .into_iter()
        .filter_map(Result::ok)
        .find(|preset| preset.id == job.preset)
        .ok_or_else(|| ComfyError::Preset(format!("The preset {} is gone", job.label)))?;
    let record = vault.begin(&job.path).map_err(failed)?;
    let (base, recipe) = match &job.canvas {
        Some((hash, recipe)) => (hash.clone(), recipe.clone()),
        None => (record.head.base.hash.clone(), record.head.recipe.clone()),
    };
    let source = vault.bytes(&record.id, &base).map_err(failed)?;
    let image = format::decode(&source)
        .and_then(|image| recipe.render(&image))
        .map_err(ComfyError::Io)?;
    let mask = match &job.mask {
        Some(mask) if mask.size != (image.width(), image.height()) => {
            return Err(ComfyError::Io(
                "The picture has another size than what was painted on".into(),
            ));
        }
        Some(mask) => Some(rasterize_mask(&mask.ops, mask.size.0, mask.size.1)),
        None => None,
    };
    let input = Input::new(
        &job.path,
        &format::png_like(&source, &image).map_err(ComfyError::Io)?,
    )
    .map_err(|e| ComfyError::Io(e.to_string()))?;
    let mask = mask
        .as_ref()
        .map(|mask| (mask.as_slice(), image.width(), image.height()));
    let result = comfy::run_preset_guarded(
        &server.url,
        &preset,
        &input.0,
        mask,
        &guard,
        cancel,
        progress,
    )?;
    let result = format::with_profile_of(&source, result).map_err(ComfyError::Io)?;
    vault
        .add_version(&record.id, &job.label, &result, job.standing())
        .map_err(failed)
}

/// What is sent, as a file that goes away again.
struct Input(PathBuf);

impl Input {
    fn new(picture: &Path, png: &[u8]) -> std::io::Result<Self> {
        let folder = dirs::cache_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("sharpr/ai");
        std::fs::create_dir_all(&folder)?;
        // A name near the file system's limit has no room for the number.
        let stem: String = picture
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .chars()
            .take(40)
            .collect();
        let path = folder.join(format!("{}-{stem}.png", std::process::id()));
        std::fs::write(&path, png)?;
        Ok(Self(path))
    }
}

impl Drop for Input {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_queue_survives_a_restart_and_takes_a_job_once() {
        let root = std::env::temp_dir().join(format!("sharpr-queue-{}", std::process::id()));
        let mut queue = Queue::load(&root);
        assert_eq!(queue, Queue::default());
        let batch = queue.number();
        let job = |name: &str| Job {
            id: 0,
            path: name.into(),
            preset: "up".into(),
            label: "Upscale".into(),
            canvas: None,
            mask: None,
            batch: Some(batch),
        };
        assert!(queue.add(job("/a.png")) && queue.add(job("/b.png")));
        assert!(!queue.add(job("/a.png")));
        assert_eq!(queue.jobs[0].standing(), Standing::Review(Mark::None));
        queue.store(&root).unwrap();
        let mut again = Queue::load(&root);
        assert_eq!(again, queue);
        again.jobs.clear();
        assert!(again.number() > queue.jobs[1].id);
        again.store(&root).unwrap();
        again.store(&root).unwrap();
        assert!(Queue::load(&root).jobs.is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }
}
