//! Send Home and its Undo (D50, D52, D57): move one chosen winner out of a
//! Workbench to its origin folder, retire any still-present original (and by
//! default any earlier winner from the same Workbench) back into the Workbench,
//! transfer buckets and Wallslæd choices, and keep a durable receipt so a
//! database failure after the file move retries without moving again.

use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use super::fs::{Directory, Mounts};
use super::{
    ensure_child, text, truncate, verified_workbench, Folder, PendingMove, Scope, Workbench,
};
use crate::library_index::{LibraryIndex, SendHomeCommit, SendHomeDbOutcome};
use crate::model::walk::is_hidden;
use crate::model::LibraryManager;
use crate::tags::TagDatabase;

pub const CROSS_DRIVE_SEND_HOME: &str = "Send Home can only move images within the same drive";

const RETIRED_WINNERS_DIR: &str = "retired-winners";

/// Pre-flight plan built on a worker before showing the Send Home sheet.
#[derive(Clone, Debug)]
pub struct SendHomePlan {
    pub workbench: Workbench,
    pub winner: PathBuf,
    pub suggested_filename: String,
    /// Usable enabled local origin folder; `None` asks the user to choose one.
    pub origin_folder: Option<PathBuf>,
    /// Plain explanation when `origin_folder` is `None`.
    pub origin_note: Option<String>,
    /// Original still present in `origin_folder` (will move into `originals/`).
    pub original_in_origin: Option<PathBuf>,
    pub(crate) original_stamp: Option<FileStamp>,
    /// Original already inside `<workbench>/originals/`.
    pub original_in_work: Option<PathBuf>,
    /// Logical original path (in `origin_folder`), for naming, buckets & Wallslæd.
    pub original_path: Option<PathBuf>,
    /// Earlier sent-home winner from this same Workbench still in `origin_folder` (D57).
    pub earlier_winner: Option<PathBuf>,
}

/// User-confirmed request handed to the serial `file-jobs` worker.
#[derive(Clone, Debug)]
pub struct SendHomeRequest {
    pub scope: Scope,
    pub workbench: Workbench,
    pub winner: PathBuf,
    pub destination_folder: PathBuf,
    pub filename: String,
    pub retire_original: Option<PathBuf>,
    /// Archive the original before placing the winner under its stem.
    pub use_original_name: bool,
    pub(crate) original_stamp: Option<FileStamp>,
    pub original_in_work: Option<PathBuf>,
    pub original_path: Option<PathBuf>,
    pub earlier_winner: Option<PathBuf>,
    /// D57: when `true`, leave `earlier_winner` in place instead of moving it
    /// back into the Workbench.
    pub keep_both: bool,
}

pub fn original_filename(original: &Path, winner: &Path) -> Option<String> {
    let name = format!(
        "{}.{}",
        original.file_stem()?.to_str()?,
        winner.extension()?.to_str()?
    );
    validate_send_home_filename(&name).ok()?;
    Some(name)
}

impl SendHomeRequest {
    pub fn destination_path(&self) -> PathBuf {
        self.destination_folder.join(&self.filename)
    }
}

/// One file moved during Send Home, recorded with its exact identity for Undo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MovedFile {
    pub from: PathBuf,
    pub to: PathBuf,
    pub from_folder: Folder,
    pub to_folder: Folder,
    pub dev: u64,
    pub ino: u64,
    pub fingerprint: String,
}

/// Complete record of a finished Send Home, for Undo and Wallslæd Relink.
#[derive(Clone, Debug)]
pub struct SentHome {
    pub workbench: Workbench,
    pub winner: MovedFile,
    pub retired_original: Option<MovedFile>,
    pub retired_earlier_winner: Option<MovedFile>,
    /// Logical original path (used for Wallslæd Relink even if original was
    /// already in `originals/` before Send Home).
    pub original_path: Option<PathBuf>,
    pub db_outcome: SendHomeDbOutcome,
    pub made_originals: bool,
    pub made_retired_winners: bool,
    /// D65 Edit Bench: the winner was copied home, leaving original + drafts
    /// untouched on the bench. Undo removes only the home copy.
    pub copied_only: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FileStamp {
    dev: u64,
    ino: u64,
    content: (u64, i64),
}

impl FileStamp {
    fn read(meta: &std::fs::Metadata) -> Result<Self, String> {
        if !meta.is_file() {
            return Err("Choose a regular image file".into());
        }
        Ok(Self {
            dev: meta.dev(),
            ino: meta.ino(),
            content: crate::fingerprint::file_stamp(meta),
        })
    }

    fn matches(self, dir: &Directory, name: &Path) -> bool {
        dir.entry(name).ok().and_then(|meta| Self::read(&meta).ok()) == Some(self)
    }
}

/// Validates a user-entered Send Home filename (`<stem>-<suffix>.<ext>`).
pub fn validate_send_home_filename(name: &str) -> Result<&str, String> {
    let name = name.trim();
    if name.is_empty() || name.len() > 255 || name.starts_with('.') || name.contains(['/', '\0']) {
        return Err("Use one visible filename up to 255 bytes".into());
    }
    if !LibraryManager::is_image(Path::new(name)) {
        return Err("Keep an image file extension".into());
    }
    Ok(name)
}

/// Proposes `<original stem>-<suffix>.<ext>` using the winner's Workbench
/// subfolder or filename hint.
pub fn propose_filename(
    workbench_path: &Path,
    winner: &Path,
    original_path: Option<&Path>,
) -> String {
    let winner_ext = winner
        .extension()
        .and_then(|ext| ext.to_str())
        .filter(|ext| !ext.is_empty())
        .unwrap_or("png");
    let winner_stem = winner
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("image");
    let base_stem = original_path
        .and_then(|path| path.file_stem())
        .and_then(|stem| stem.to_str())
        .or_else(|| workbench_path.file_name().and_then(|name| name.to_str()))
        .unwrap_or(winner_stem);
    let base_stem = base_stem.trim().trim_start_matches('.').trim();
    let base_stem = if base_stem.is_empty() {
        "image"
    } else {
        base_stem
    };

    let suffix = infer_suffix(workbench_path, winner, base_stem);
    let max_stem = 240usize.saturating_sub(suffix.len() + winner_ext.len() + 2);
    let stem = truncate(base_stem, max_stem.max(16)).trim_end();
    format!("{stem}-{suffix}.{winner_ext}")
}

fn infer_suffix(workbench_path: &Path, winner: &Path, base_stem: &str) -> String {
    let subfolder = winner
        .strip_prefix(workbench_path)
        .ok()
        .and_then(|rel| rel.parent())
        .and_then(|parent| {
            parent
                .components()
                .rev()
                .find_map(|c| c.as_os_str().to_str())
        })
        .filter(|name| {
            !name.is_empty()
                && !name.eq_ignore_ascii_case("originals")
                && !name.eq_ignore_ascii_case(RETIRED_WINNERS_DIR)
        });
    if let Some(folder) = subfolder {
        let cleaned = sanitize_suffix(folder);
        if !cleaned.is_empty() {
            return cleaned;
        }
    }
    if let Some(stem) = winner.file_stem().and_then(|s| s.to_str()) {
        let lower = stem.to_ascii_lowercase();
        for hint in [
            "upscaled", "upscale", "seedvr", "chatgpt", "relight", "flux", "sdxl", "krita", "gimp",
            "edited", "final",
        ] {
            if lower.contains(hint) {
                return hint.to_string();
            }
        }
        // If winner already starts with "<base_stem>-<rest>", reuse <rest>.
        let prefix = format!("{}-", base_stem.to_ascii_lowercase());
        if lower.starts_with(&prefix) {
            let rest = sanitize_suffix(&stem[prefix.len()..]);
            if !rest.is_empty() {
                return rest;
            }
        }
    }
    "final".to_string()
}

fn sanitize_suffix(raw: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if (ch == '-' || ch == '_' || ch.is_whitespace()) && !out.is_empty() && !last_dash {
            out.push('-');
            last_dash = true;
        }
        if out.len() >= 32 {
            break;
        }
    }
    out.trim_matches('-').to_string()
}

/// Whether `winner_stem` matches `origin_stem` at a clean filename boundary
/// (`exact` or followed by `-`, `_`, ` `, `.`, or `(`), preventing `IMG_1` from
/// matching `IMG_10-upscaled`.
fn stem_matches_boundary(winner_stem: &str, origin_stem: &str) -> bool {
    if origin_stem.is_empty() {
        return false;
    }
    if winner_stem == origin_stem {
        return true;
    }
    winner_stem
        .strip_prefix(origin_stem)
        .and_then(|rest| rest.chars().next())
        .is_some_and(|ch| matches!(ch, '-' | '_' | ' ' | '.' | '('))
}

/// Plans Send Home / Copy Winner Home for a single image inside the Edit Bench
/// or a legacy Workbench.
pub fn plan_send_home(
    index: &LibraryIndex,
    scope: &Scope,
    winner: &Path,
) -> Result<SendHomePlan, String> {
    let scope = &scope.at(winner);
    scope.library_root(winner)?;
    if !winner.starts_with(&scope.root) {
        return Err("This image is not on the Edit Bench".into());
    }
    if !LibraryManager::is_image(winner) {
        return Err("Choose a single image inside the Edit Bench".into());
    }
    let mounts = Mounts::read().map_err(text)?;
    let lineage = index.edit_lineage_for_output(winner).map_err(text)?;

    let workbench =
        super::owning_bench(index, scope, winner)?.ok_or("This image is not on the Edit Bench")?;
    // The Edit Bench holds many unrelated images, so it never guesses an
    // original from a name; a named Workbench still does.
    let guess = workbench.folder.path != scope.root;

    let origins = index.workbench_origins(workbench.id).map_err(text)?;
    let winner_stem = winner
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();

    // 1. Exact lineage root match (eliminates prefix ambiguity).
    let chosen_origin = lineage
        .as_ref()
        .and_then(|lin| {
            origins.iter().find(|origin| {
                workbench.folder.path.join(&origin.relative_path) == lin.root_original_path
                    || origin.original_path == lin.root_original_path
            })
        })
        // 2. Direct match if `winner` itself is one of the staged originals.
        .or_else(|| {
            origins
                .iter()
                .find(|origin| workbench.folder.path.join(&origin.relative_path) == winner)
        })
        // 3. Boundary-safe longest-stem match (for legacy Workbenches without
        //    `edit_lineage` rows; never lets `IMG_1` claim `IMG_10-upscaled`).
        .or_else(|| {
            origins
                .iter()
                .filter(|_| guess)
                .filter_map(|origin| {
                    let stem = origin
                        .original_path
                        .file_stem()
                        .and_then(|s| s.to_str())?
                        .to_ascii_lowercase();
                    stem_matches_boundary(&winner_stem, &stem).then_some((stem.len(), origin))
                })
                .max_by_key(|(len, _)| *len)
                .map(|(_, origin)| origin)
        })
        // 4. Single-origin fallback ONLY: never silently attribute an unknown
        //    file in a multi-image bench to an unrelated first origin.
        .or_else(|| (guess && origins.len() == 1).then(|| &origins[0]));

    // An original on another drive was never moved, so it has no origin record.
    let unmoved = lineage
        .as_ref()
        .map(|lin| lin.root_original_path.as_path())
        .filter(|root| chosen_origin.is_none() && !root.starts_with(&scope.root));

    let (origin_folder, origin_note, original_path, original_in_origin, original_in_work) =
        if let Some(origin) = chosen_origin {
            let folder_ok = scope.directory(&origin.origin_folder, &mounts).is_ok();
            let in_work_path = workbench.folder.path.join(&origin.relative_path);
            let in_work = in_work_path.is_file().then_some(in_work_path);
            if folder_ok {
                // With the original archived in the workspace, a file at its
                // old path is another file unless it has the original's
                // bytes (D66: Edit moves every original, so another program
                // may reuse the name).
                let in_origin = origin
                    .original_path
                    .is_file()
                    .then(|| origin.original_path.clone())
                    .filter(|path| {
                        in_work.is_none()
                            || crate::fingerprint::hash_file(path)
                                .is_ok_and(|hash| hash == origin.original_fingerprint)
                    });
                (
                    Some(origin.origin_folder.clone()),
                    None,
                    Some(origin.original_path.clone()),
                    in_origin,
                    in_work,
                )
            } else {
                (
                    None,
                    Some(format!(
                        "Original folder {} is unavailable. Choose a destination folder.",
                        origin.origin_folder.display()
                    )),
                    Some(origin.original_path.clone()),
                    None,
                    in_work,
                )
            }
        } else if let Some((root, folder)) = unmoved
            .and_then(|root| Some((root, root.parent()?)))
            .filter(|(_, folder)| scope.directory(folder, &mounts).is_ok())
        {
            let original = Some(root.to_path_buf());
            (
                Some(folder.to_path_buf()),
                None,
                original.clone(),
                original.filter(|path| path.is_file()),
                None,
            )
        } else {
            let note = if !guess {
                "No original is linked to this file. Choose a destination, or use Assign to Original first."
            } else if origins.len() > 1 {
                "No original is linked to this file. Choose a destination."
            } else {
                "This Workbench has no recorded origin folder. Choose a destination."
            };
            (None, Some(note.into()), None, None, None)
        };

    // Detect an earlier winner sent home for THIS SAME ORIGINAL still sitting
    // in the usable origin folder (D57, C5; fixed per-original check so sending
    // home image B never proposes retiring image A's winner).
    let earlier_winner =
        origin_folder
            .as_ref()
            .zip(original_path.as_ref())
            .and_then(|(dest, orig_path)| {
                index
                    .workbench_links_for_workbench(workbench.id)
                    .ok()?
                    .into_iter()
                    .find(|link| {
                        link.original_path == *orig_path
                            && link.sent_home_path.parent() == Some(dest.as_path())
                            && link.sent_home_path != winner
                            && link.sent_home_path.is_file()
                    })
                    .map(|link| link.sent_home_path)
            });

    let suggested_filename =
        propose_filename(&workbench.folder.path, winner, original_path.as_deref());

    let original_in_origin =
        original_in_origin.filter(|path| Some(path) != earlier_winner.as_ref());
    let original_stamp = original_in_origin
        .as_ref()
        .and_then(|path| path.symlink_metadata().ok())
        .and_then(|metadata| FileStamp::read(&metadata).ok());
    Ok(SendHomePlan {
        workbench,
        winner: winner.to_path_buf(),
        suggested_filename,
        origin_folder,
        origin_note,
        original_in_origin,
        original_stamp,
        original_in_work,
        original_path,
        earlier_winner,
    })
}

/// Computes Wallslæd `(old, new)` relink pairs for a finished Send Home or Undo.
pub fn relink_pairs_for_send_home(done: &SentHome, undo: bool) -> Vec<(PathBuf, PathBuf)> {
    let mut pairs = Vec::new();
    if undo {
        if let Some(earlier) = &done.retired_earlier_winner {
            if done.winner.to != earlier.from {
                pairs.push((done.winner.to.clone(), earlier.from.clone()));
            }
        } else if let Some(orig) = &done.retired_original {
            if done.winner.to != orig.from {
                pairs.push((done.winner.to.clone(), orig.from.clone()));
            }
        } else if let Some(orig) = &done.original_path {
            if done.winner.to != *orig {
                pairs.push((done.winner.to.clone(), orig.clone()));
            }
        }
        return pairs;
    }
    if let Some(earlier) = &done.retired_earlier_winner {
        if earlier.from != done.winner.to {
            pairs.push((earlier.from.clone(), done.winner.to.clone()));
        }
    }
    if let Some(orig) = &done.original_path {
        if *orig != done.winner.to && !pairs.iter().any(|(old, _)| old == orig) {
            pairs.push((orig.clone(), done.winner.to.clone()));
        }
    }
    pairs
}

/// Executes Send Home atomically with rollback on failure and retry-link
/// recovery if a previous run died after the filesystem move (C2).
pub fn send_home(
    index: &LibraryIndex,
    tags: &TagDatabase,
    request: &SendHomeRequest,
) -> Result<SentHome, String> {
    send_home_with(index, tags, request, || Ok(()))
}

pub(super) fn send_home_with(
    index: &LibraryIndex,
    tags: &TagDatabase,
    request: &SendHomeRequest,
    after_moves: impl FnOnce() -> Result<(), String>,
) -> Result<SentHome, String> {
    let scope = &request.scope.at(&request.workbench.folder.path);
    let filename = validate_send_home_filename(&request.filename)?;
    scope.library_root(&request.winner)?;
    scope.library_root(&request.destination_folder)?;
    let winner_to = request.destination_folder.join(filename);
    scope.library_root(&winner_to)?;
    if winner_to.starts_with(&scope.root) {
        return Err("Choose a destination folder outside Work".into());
    }
    if !request.winner.starts_with(&request.workbench.folder.path) {
        return Err("The chosen image is not inside this Workbench".into());
    }

    let mounts = Mounts::read().map_err(text)?;
    let wb_dir = verified_workbench(scope, &request.workbench, &mounts)?;
    let winner_parent = request
        .winner
        .parent()
        .ok_or("Winner has no parent folder")?;
    let winner_src_dir = scope.directory(winner_parent, &mounts)?;
    let winner_src_name = Path::new(request.winner.file_name().ok_or("Winner has no filename")?);
    if is_hidden(winner_src_name.as_os_str()) || !LibraryManager::is_image(&request.winner) {
        return Err("Choose a visible image file to send home".into());
    }
    let dest_dir = scope.directory(&request.destination_folder, &mounts)?;
    let dest_name = Path::new(filename);
    if request.use_original_name {
        // The original is still in that folder (it moves to the workspace),
        // or Edit already put it in the workspace and its name is free (D66).
        let in_folder =
            |original: &&Path| original.parent() == Some(request.destination_folder.as_path());
        let original = request
            .retire_original
            .as_deref()
            .filter(in_folder)
            .or_else(|| {
                request
                    .original_in_work
                    .as_ref()
                    .and(request.original_path.as_deref())
                    .filter(in_folder)
            })
            .ok_or("The original must still be in the destination folder")?;
        if original_filename(original, &request.winner).as_deref() != Some(filename) {
            return Err(
                "The destination must use the original's name and the winner's extension".into(),
            );
        }
    }
    let reuses_original_path = request.use_original_name
        && request.retire_original.as_deref() == Some(winner_to.as_path());

    // Check for C2 retry-after-DB-failure: the winner is already at `winner_to`
    // with a matching durable receipt and absent at `request.winner`.
    let retry_winner = match winner_src_dir.entry(winner_src_name) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            if let Some(pending) = index
                .pending_workbench_move_for(&request.winner)
                .map_err(text)?
            {
                if pending.to == winner_to {
                    let open = dest_dir.open_file(dest_name).map_err(text)?;
                    let stamp = FileStamp::read(&open.metadata().map_err(text)?)?;
                    let fp = crate::fingerprint::hash_open_file(open).map_err(text)?;
                    if (stamp.dev, stamp.ino) == (pending.dev, pending.ino)
                        && fp == pending.fingerprint
                    {
                        Some((stamp, fp))
                    } else {
                        None
                    }
                } else {
                    None
                }
            } else {
                None
            }
        }
        _ => None,
    };

    if let Some((winner_stamp, winner_fp)) = retry_winner.filter(|_| !request.use_original_name) {
        // Complete the DB link without moving the file again (C2).
        let commit = SendHomeCommit {
            workbench_id: request.workbench.id,
            winner_from: request.winner.clone(),
            sent_home_path: winner_to.clone(),
            winner_fingerprint: winner_fp.clone(),
            original_path: request.original_path.clone(),
            original_in_work: request.original_in_work.clone(),
            moved_original: None,
            moved_earlier_winner: None,
            clear_receipts: vec![request.winner.clone()],
        };
        let db_outcome = index.commit_send_home(&commit)?;
        return Ok(SentHome {
            workbench: request.workbench.clone(),
            winner: MovedFile {
                from: request.winner.clone(),
                to: winner_to,
                from_folder: winner_src_dir.folder().map_err(text)?,
                to_folder: dest_dir.folder().map_err(text)?,
                dev: winner_stamp.dev,
                ino: winner_stamp.ino,
                fingerprint: winner_fp,
            },
            retired_original: None,
            retired_earlier_winner: None,
            original_path: request.original_path.clone(),
            db_outcome,
            made_originals: false,
            made_retired_winners: false,
            copied_only: false,
        });
    }

    // Normal preflight: open and hash the winner; verify same mount/drive.
    let winner_file = winner_src_dir.open_file(winner_src_name).map_err(text)?;
    let winner_stamp = FileStamp::read(&winner_file.metadata().map_err(text)?)?;
    let dest_folder_info = dest_dir.folder().map_err(text)?;
    if winner_stamp.dev != dest_folder_info.dev || winner_src_dir.mount != dest_dir.mount {
        return Err(CROSS_DRIVE_SEND_HOME.into());
    }
    let winner_fp = crate::fingerprint::hash_open_file(winner_file).map_err(text)?;

    // Preflight optional retire_original (when original still sits in origin).
    let retire_orig_plan = if let Some(orig_path) = &request.retire_original {
        if orig_path.parent() == Some(request.destination_folder.as_path()) {
            let orig_name = Path::new(orig_path.file_name().ok_or("Original has no filename")?);
            match dest_dir.open_file(orig_name) {
                Ok(file) => {
                    let stamp = FileStamp::read(&file.metadata().map_err(text)?)?;
                    let fp = crate::fingerprint::hash_open_file(file).map_err(text)?;
                    Some((orig_path.clone(), orig_name.to_path_buf(), stamp, fp))
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                Err(error) => return Err(error.to_string()),
            }
        } else {
            None
        }
    } else {
        None
    };

    // With the original already in the workspace there is nothing to archive.
    if request.use_original_name
        && request.retire_original.is_some()
        && (request.original_stamp.is_none()
            || retire_orig_plan.as_ref().map(|(_, _, stamp, _)| *stamp) != request.original_stamp)
    {
        return Err("The original changed or moved before it could be archived".into());
    }
    if !reuses_original_path {
        match dest_dir.entry(dest_name) {
            Ok(_) => return Err(format!("A file already exists at {}", winner_to.display())),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.to_string()),
        }
        if index.retains_bucket_path(&winner_to).map_err(text)?
            || !tags.tags_for_path_checked(&winner_to)?.is_empty()
        {
            return Err(format!(
                "Sharpr still keeps buckets or tags for {}; choose another name",
                winner_to.display()
            ));
        }
    }

    // Preflight optional earlier_winner retirement (D57 C5).
    let retire_earlier_plan = if !request.keep_both {
        if let Some(earlier_path) = &request.earlier_winner {
            if earlier_path.parent() == Some(request.destination_folder.as_path())
                && Some(earlier_path.as_path()) != request.retire_original.as_deref()
            {
                let earlier_name = Path::new(
                    earlier_path
                        .file_name()
                        .ok_or("Earlier winner has no filename")?,
                );
                match dest_dir.open_file(earlier_name) {
                    Ok(file) => {
                        let stamp = FileStamp::read(&file.metadata().map_err(text)?)?;
                        let fp = crate::fingerprint::hash_open_file(file).map_err(text)?;
                        Some((earlier_path.clone(), earlier_name.to_path_buf(), stamp, fp))
                    }
                    Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                    Err(error) => return Err(error.to_string()),
                }
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };

    // Prepare destination subdirectories inside the Workbench if needed.
    let (originals_dir, made_originals) = if retire_orig_plan.is_some() {
        let (dir, made) = ensure_child(&wb_dir, Path::new("originals")).map_err(text)?;
        (Some(dir), made)
    } else {
        (None, false)
    };
    let (retired_dir, made_retired_winners) = if retire_earlier_plan.is_some() {
        let (dir, made) = ensure_child(&wb_dir, Path::new(RETIRED_WINNERS_DIR)).map_err(text)?;
        (Some(dir), made)
    } else {
        (None, false)
    };

    let orig_dest = match (&retire_orig_plan, &originals_dir) {
        (Some((orig_path, _, _, _)), Some(dir)) => {
            Some(free_name_in(index, tags, scope, dir, orig_path)?)
        }
        _ => None,
    };
    let earlier_dest = match (&retire_earlier_plan, &retired_dir) {
        (Some((earlier_path, _, _, _)), Some(dir)) => {
            Some(free_name_in(index, tags, scope, dir, earlier_path)?)
        }
        _ => None,
    };

    let winner_move = MovedFile {
        from: request.winner.clone(),
        to: winner_to.clone(),
        from_folder: winner_src_dir.folder().map_err(text)?,
        to_folder: dest_folder_info.clone(),
        dev: winner_stamp.dev,
        ino: winner_stamp.ino,
        fingerprint: winner_fp.clone(),
    };
    let winner_step = (winner_move, winner_stamp, &winner_src_dir, &dest_dir);
    let archived = match (&retire_orig_plan, &originals_dir, &orig_dest) {
        (Some((from, _, stamp, fingerprint)), Some(dir), Some((_, to))) => Some((
            MovedFile {
                from: from.clone(),
                to: to.clone(),
                from_folder: dest_folder_info.clone(),
                to_folder: dir.folder().map_err(text)?,
                dev: stamp.dev,
                ino: stamp.ino,
                fingerprint: fingerprint.clone(),
            },
            *stamp,
            &dest_dir,
            dir,
        )),
        _ => None,
    };
    let earlier = match (&retire_earlier_plan, &retired_dir, &earlier_dest) {
        (Some((from, _, stamp, fingerprint)), Some(dir), Some((_, to))) => Some((
            MovedFile {
                from: from.clone(),
                to: to.clone(),
                from_folder: dest_folder_info,
                to_folder: dir.folder().map_err(text)?,
                dev: stamp.dev,
                ino: stamp.ino,
                fingerprint: fingerprint.clone(),
            },
            *stamp,
            &dest_dir,
            dir,
        )),
        _ => None,
    };

    let mut steps = vec![&winner_step];
    if let Some(archived) = &archived {
        if request.use_original_name {
            steps.insert(0, archived);
        } else {
            steps.push(archived);
        }
    }
    steps.extend(earlier.iter());

    let clean = |receipts: &[PathBuf]| {
        cleanup_dirs(
            &wb_dir,
            originals_dir.as_ref(),
            made_originals,
            retired_dir.as_ref(),
            made_retired_winners,
        );
        clear_receipts_best_effort(index, receipts);
    };
    let mut receipts = Vec::new();
    for (file, _, _, _) in &steps {
        if let Err(error) = index.stage_workbench_move(&PendingMove {
            from: file.from.clone(),
            to: file.to.clone(),
            dev: file.dev,
            ino: file.ino,
            fingerprint: file.fingerprint.clone(),
        }) {
            clean(&receipts);
            return Err(error.to_string());
        }
        receipts.push(file.from.clone());
    }

    let rollback = |moved: usize, tagged: usize, error: String| {
        let mut failures = Vec::new();
        for (file, _, _, _) in steps[..tagged].iter().rev() {
            if let Err(error) = tags.rename_path(&file.to, &file.from) {
                failures.push(error);
            }
        }
        for (file, stamp, src, dest) in steps[..moved].iter().rev() {
            let from = Path::new(file.from.file_name().expect("preflight filename"));
            let to = Path::new(file.to.file_name().expect("preflight filename"));
            if !stamp.matches(dest, to) {
                failures.push(format!("{} changed during rollback", file.to.display()));
            } else if let Err(error) = dest.rename(to, src, from) {
                failures.push(format!(
                    "Could not restore {}: {error}",
                    file.from.display()
                ));
            }
            let _ = src.sync();
            let _ = dest.sync();
        }
        if failures.is_empty() {
            clean(&receipts);
            error
        } else {
            format!("{error}. Rollback needs attention: {}", failures.join(". "))
        }
    };

    for (i, (file, stamp, src, dest)) in steps.iter().enumerate() {
        let from = Path::new(file.from.file_name().expect("preflight filename"));
        let to = Path::new(file.to.file_name().expect("preflight filename"));
        let move_file = || {
            src.verify(&mounts)?;
            dest.verify(&mounts)?;
            if !stamp.matches(src, from) {
                return Err(format!(
                    "Image changed before moving: {}",
                    file.from.display()
                ));
            }
            src.rename(from, dest, to)
                .map_err(|error| match error.raw_os_error() {
                    Some(libc::EXDEV) => CROSS_DRIVE_SEND_HOME.into(),
                    Some(libc::EEXIST) => format!("A file already exists at {}", file.to.display()),
                    _ => format!("Could not move {}: {error}", file.from.display()),
                })
        };
        if let Err(error) = move_file() {
            return Err(rollback(i, 0, error));
        }
    }

    for (_, _, src, dest) in &steps {
        let _ = src.sync();
        let _ = dest.sync();
    }
    for (i, (file, _, _, _)) in steps.iter().enumerate() {
        if let Err(error) = tags.rename_path(&file.from, &file.to) {
            return Err(rollback(steps.len(), i, error));
        }
    }

    // The original operation supports recovering a durable move receipt.
    // Same-name Send Home rolls back both files on a failed commit.
    if let Err(error) = after_moves() {
        return Err(if request.use_original_name {
            rollback(steps.len(), steps.len(), error)
        } else {
            error
        });
    }

    let commit = SendHomeCommit {
        workbench_id: request.workbench.id,
        winner_from: request.winner.clone(),
        sent_home_path: winner_to.clone(),
        winner_fingerprint: winner_fp.clone(),
        original_path: request.original_path.clone(),
        original_in_work: request.original_in_work.clone(),
        moved_original: archived.as_ref().map(|(file, _, _, _)| {
            let rel = file
                .to
                .strip_prefix(&wb_dir.path)
                .expect("archive is in Workbench");
            (
                file.from.clone(),
                file.to.clone(),
                rel.to_path_buf(),
                file.fingerprint.clone(),
            )
        }),
        moved_earlier_winner: earlier
            .as_ref()
            .map(|(file, _, _, _)| (file.from.clone(), file.to.clone())),
        clear_receipts: receipts.clone(),
    };
    let db_outcome = index.commit_send_home(&commit).map_err(|error| {
        if request.use_original_name {
            rollback(steps.len(), steps.len(), error)
        } else {
            error
        }
    })?;

    Ok(SentHome {
        workbench: request.workbench.clone(),
        winner: winner_step.0,
        retired_original: archived.map(|(file, _, _, _)| file),
        retired_earlier_winner: earlier.map(|(file, _, _, _)| file),
        original_path: request.original_path.clone(),
        db_outcome,
        made_originals,
        made_retired_winners,
        copied_only: false,
    })
}

/// Edit Bench "Copy Winner Home" (D65): copies the chosen winner exclusively
/// to `destination_folder/filename`, leaving the original, winner, and all
/// drafts untouched on the Edit Bench. Records a link back to the bench and
/// copies bucket membership; `undo_send_home` removes only the home copy.
pub fn copy_winner_home(
    index: &LibraryIndex,
    tags: &TagDatabase,
    request: &SendHomeRequest,
) -> Result<SentHome, String> {
    let scope = &request.scope.at(&request.workbench.folder.path);
    let filename = validate_send_home_filename(&request.filename)?;
    scope.library_root(&request.winner)?;
    scope.library_root(&request.destination_folder)?;
    let winner_to = request.destination_folder.join(filename);
    scope.library_root(&winner_to)?;
    // The Work folder itself holds ordinary images beside the Edit Bench.
    if winner_to.starts_with(&scope.root) && request.destination_folder != scope.root {
        return Err("Choose a destination folder outside the Edit Bench".into());
    }
    if !request.winner.starts_with(&request.workbench.folder.path) {
        return Err("The chosen image is not inside this Edit Bench".into());
    }

    let mounts = Mounts::read().map_err(text)?;
    let _wb_dir = verified_workbench(scope, &request.workbench, &mounts)?;
    let winner_parent = request
        .winner
        .parent()
        .ok_or("Winner has no parent folder")?;
    let winner_src_dir = scope.directory(winner_parent, &mounts)?;
    let winner_src_name = Path::new(request.winner.file_name().ok_or("Winner has no filename")?);
    if is_hidden(winner_src_name.as_os_str()) || !LibraryManager::is_image(&request.winner) {
        return Err("Choose a visible image file to copy home".into());
    }
    let dest_dir = scope.directory(&request.destination_folder, &mounts)?;
    let dest_name = Path::new(filename);
    match dest_dir.entry(dest_name) {
        Ok(_) => return Err(format!("A file already exists at {}", winner_to.display())),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.to_string()),
    }
    if index.retains_bucket_path(&winner_to).map_err(text)?
        || !tags.tags_for_path_checked(&winner_to)?.is_empty()
    {
        return Err(format!(
            "Sharpr still keeps buckets or tags for {}; choose another name",
            winner_to.display()
        ));
    }

    let mut winner_file = winner_src_dir.open_file(winner_src_name).map_err(text)?;
    let _ = FileStamp::read(&winner_file.metadata().map_err(text)?)?;
    winner_src_dir.verify(&mounts)?;
    dest_dir.verify(&mounts)?;

    // Exclusive create (`O_CREAT | O_EXCL | O_NOFOLLOW`) guarantees no overwrite.
    let mut out = dest_dir.create_file_exclusive(dest_name).map_err(|error| {
        if error.kind() == io::ErrorKind::AlreadyExists {
            format!("A file already exists at {}", winner_to.display())
        } else {
            format!("Could not create {}: {error}", winner_to.display())
        }
    })?;
    if let Err(error) = io::copy(&mut winner_file, &mut out).and_then(|_| out.sync_all()) {
        drop(out);
        let _ = dest_dir.unlink(dest_name);
        return Err(format!("Could not copy winner home: {error}"));
    }
    drop(out);
    let _ = dest_dir.sync();

    let copied = dest_dir.open_file(dest_name).map_err(text)?;
    let copied_stamp = FileStamp::read(&copied.metadata().map_err(text)?)?;
    let copied_fp = crate::fingerprint::hash_open_file(copied).map_err(text)?;

    let db_outcome = index
        .commit_copy_winner_home(
            request.workbench.id,
            &request.winner,
            &winner_to,
            &copied_fp,
            request.original_path.as_deref(),
            request.original_in_work.as_deref(),
        )
        .inspect_err(|_| {
            let _ = dest_dir.unlink(dest_name);
            let _ = dest_dir.sync();
        })?;

    Ok(SentHome {
        workbench: request.workbench.clone(),
        winner: MovedFile {
            from: request.winner.clone(),
            to: winner_to,
            from_folder: winner_src_dir.folder().map_err(text)?,
            to_folder: dest_dir.folder().map_err(text)?,
            dev: copied_stamp.dev,
            ino: copied_stamp.ino,
            fingerprint: copied_fp,
        },
        retired_original: None,
        retired_earlier_winner: None,
        // Wallslæd follows the copy only when it takes the original's place.
        original_path: request
            .use_original_name
            .then(|| request.original_path.clone())
            .flatten(),
        db_outcome,
        made_originals: false,
        made_retired_winners: false,
        copied_only: true,
    })
}

/// Undoes Send Home (or Copy Winner Home): verifies every moved/copied file is
/// unchanged before reverting (C3).
pub fn undo_send_home(
    index: &LibraryIndex,
    tags: &TagDatabase,
    scope: &Scope,
    sent: &SentHome,
) -> Result<(), String> {
    let scope = &scope.at(&sent.workbench.folder.path);
    let mounts = Mounts::read().map_err(text)?;
    let wb_dir = verified_workbench(scope, &sent.workbench, &mounts)?;

    if sent.copied_only {
        scope.library_root(&sent.winner.to)?;
        let cur_dir = scope.directory(
            sent.winner
                .to
                .parent()
                .ok_or("Missing destination folder")?,
            &mounts,
        )?;
        if cur_dir.folder().map_err(text)? != sent.winner.to_folder {
            return Err("Undo could not run because the destination folder changed".into());
        }
        let cur_name = PathBuf::from(sent.winner.to.file_name().ok_or("Missing filename")?);
        let open = cur_dir.open_file(&cur_name).map_err(|_| {
            format!(
                "Undo stopped because {} is no longer there",
                sent.winner.to.display()
            )
        })?;
        let stamp = FileStamp::read(&open.metadata().map_err(text)?)?;
        if (stamp.dev, stamp.ino) != (sent.winner.dev, sent.winner.ino)
            || crate::fingerprint::hash_open_file(open).map_err(text)? != sent.winner.fingerprint
        {
            return Err(format!(
                "Undo stopped because {} has changed",
                sent.winner.to.display()
            ));
        }
        index.undo_copy_winner_home(&sent.db_outcome)?;
        cur_dir
            .unlink(&cur_name)
            .map_err(|error| format!("Could not remove {}: {error}", sent.winner.to.display()))?;
        let _ = cur_dir.sync();
        return Ok(());
    }

    // A winner already moved home by hand was only linked: it stays put.
    let winner_moved = sent.winner.from != sent.winner.to;
    let mut to_reverse: Vec<&MovedFile> = Vec::new();
    if winner_moved {
        to_reverse.push(&sent.winner);
    }
    if let Some(orig) = &sent.retired_original {
        to_reverse.push(orig);
    }
    if let Some(earlier) = &sent.retired_earlier_winner {
        to_reverse.push(earlier);
    }
    let mut checks: Vec<(&MovedFile, Directory, Directory, PathBuf, PathBuf)> = Vec::new();
    for moved in to_reverse {
        scope.library_root(&moved.from)?;
        scope.library_root(&moved.to)?;
        let cur_dir = scope.directory(moved.to.parent().ok_or("Missing folder")?, &mounts)?;
        let orig_dir = scope.directory(moved.from.parent().ok_or("Missing folder")?, &mounts)?;
        if cur_dir.folder().map_err(text)? != moved.to_folder
            || orig_dir.folder().map_err(text)? != moved.from_folder
        {
            return Err("Undo could not run because one of the folders changed".into());
        }
        let cur_name = PathBuf::from(moved.to.file_name().ok_or("Missing filename")?);
        let orig_name = PathBuf::from(moved.from.file_name().ok_or("Missing filename")?);
        let open = cur_dir.open_file(&cur_name).map_err(|_| {
            format!(
                "Undo stopped because {} is no longer there",
                moved.to.display()
            )
        })?;
        let stamp = FileStamp::read(&open.metadata().map_err(text)?)?;
        if (stamp.dev, stamp.ino) != (moved.dev, moved.ino)
            || crate::fingerprint::hash_open_file(open).map_err(text)? != moved.fingerprint
        {
            return Err(format!(
                "Undo stopped because {} has changed",
                moved.to.display()
            ));
        }
        match orig_dir.entry(&orig_name) {
            Ok(_) if checks.iter().any(|(prior, ..)| prior.to == moved.from) => {}
            Ok(_) => {
                return Err(format!(
                    "Undo stopped because {} is now occupied",
                    moved.from.display()
                ));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.to_string()),
        }
        checks.push((moved, cur_dir, orig_dir, cur_name, orig_name));
    }

    // Move files back in reverse order; roll back any already-moved file on error.
    let mut moved_indices: Vec<usize> = Vec::new();
    for (idx, (moved, cur_dir, orig_dir, cur_name, orig_name)) in checks.iter().enumerate() {
        if let Err(error) = cur_dir.rename(cur_name, orig_dir, orig_name) {
            for &prev in moved_indices.iter().rev() {
                let (_, c_dir, o_dir, c_name, o_name) = &checks[prev];
                let _ = o_dir.rename(o_name, c_dir, c_name);
            }
            return Err(format!(
                "Undo could not restore {}: {error}",
                moved.from.display()
            ));
        }
        moved_indices.push(idx);
    }
    for (_, cur_dir, orig_dir, _, _) in &checks {
        let _ = cur_dir.sync();
        let _ = orig_dir.sync();
    }

    let rollback_undo = |tagged: usize, error: String| {
        let mut failures = Vec::new();
        for (moved, ..) in checks[..tagged].iter().rev() {
            if let Err(error) = tags.rename_path(&moved.from, &moved.to) {
                failures.push(error);
            }
        }
        for (_, cur_dir, orig_dir, cur_name, orig_name) in checks.iter().rev() {
            if let Err(error) = orig_dir.rename(orig_name, cur_dir, cur_name) {
                failures.push(error.to_string());
            }
            let _ = cur_dir.sync();
            let _ = orig_dir.sync();
        }
        if failures.is_empty() {
            error
        } else {
            format!("{error}. Rollback needs attention: {}", failures.join(". "))
        }
    };

    for (i, (moved, ..)) in checks.iter().enumerate() {
        if let Err(error) = tags.rename_path(&moved.to, &moved.from) {
            return Err(rollback_undo(i, error));
        }
    }

    index
        .undo_send_home(
            sent.workbench.id,
            &sent.winner.to,
            &sent.winner.from,
            sent.retired_original
                .as_ref()
                .map(|m| (m.from.as_path(), m.to.as_path())),
            sent.retired_earlier_winner
                .as_ref()
                .map(|m| (m.from.as_path(), m.to.as_path())),
            &sent.db_outcome,
            &[],
        )
        .map_err(|error| rollback_undo(checks.len(), error))?;

    if sent.made_originals {
        if let Ok(dir) = wb_dir.child(Path::new("originals")) {
            wb_dir.remove_empty(&dir);
        }
    }
    if sent.made_retired_winners {
        if let Ok(dir) = wb_dir.child(Path::new(RETIRED_WINNERS_DIR)) {
            wb_dir.remove_empty(&dir);
        }
    }
    // A workspace made for this link is removed once nothing is left in it
    // (D66); a user's own empty subfolders elsewhere are left alone.
    let emptied = std::fs::read_dir(&sent.workbench.folder.path)
        .is_ok_and(|mut entries| entries.next().is_none());
    if sent.made_originals && emptied {
        super::prune_workspace(scope, &sent.workbench);
    }
    Ok(())
}

pub(super) fn free_name_in(
    index: &LibraryIndex,
    tags: &TagDatabase,
    scope: &Scope,
    dir: &Directory,
    source: &Path,
) -> Result<(PathBuf, PathBuf), String> {
    let name = source
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("Source has no UTF-8 filename")?;
    let (stem, extension) = name.rsplit_once('.').unwrap_or((name, ""));
    let stem = truncate(stem, 180);
    for counter in 0..10_000 {
        let candidate = match counter {
            0 => name.to_string(),
            1 if !extension.is_empty() => format!("{stem} (copy).{extension}"),
            1 => format!("{stem} (copy)"),
            n if !extension.is_empty() => format!("{stem} (copy {n}).{extension}"),
            n => format!("{stem} (copy {n})"),
        };
        let candidate = PathBuf::from(candidate);
        let path = dir.path.join(&candidate);
        scope.library_root(&path)?;
        match dir.entry(&candidate) {
            Ok(_) => continue,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.to_string()),
        }
        if !index.retains_bucket_path(&path).map_err(text)?
            && tags.tags_for_path_checked(&path)?.is_empty()
        {
            return Ok((candidate, path));
        }
    }
    Err(format!(
        "No unused filename available in {}",
        dir.path.display()
    ))
}

fn cleanup_dirs(
    wb_dir: &Directory,
    originals: Option<&Directory>,
    made_originals: bool,
    retired: Option<&Directory>,
    made_retired: bool,
) {
    if made_originals {
        if let Some(dir) = originals {
            wb_dir.remove_empty(dir);
        }
    }
    if made_retired {
        if let Some(dir) = retired {
            wb_dir.remove_empty(dir);
        }
    }
}

fn clear_receipts_best_effort(index: &LibraryIndex, receipts: &[PathBuf]) {
    for from in receipts {
        let _ = index.clear_workbench_move(from);
    }
}
