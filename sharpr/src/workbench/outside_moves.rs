//! An edit moved home by hand (item 48): a file manager put a Work image
//! into an ordinary folder and left its original beside it. `detect` finds
//! such pairs from what the fingerprint and visual-search passes already
//! know, and `link_original` does what Send Home would have done to the
//! original, leaving the moved edit exactly where the user put it. GTK-free;
//! both run on workers.
//!
//! Only pictures tied to a Workbench are asked about, so ordinary variants in
//! a library are never flagged. Nothing is hashed or listed here: a file the
//! passes have not read yet is found after the next one.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use super::fs::{Directory, Mounts, CROSS_DRIVE};
use super::send_home::free_name_in;
use super::{
    ensure_child, text, verified_workbench, MovedFile, PendingMove, Scope, SentHome, Workbench,
};
use crate::copies::{self, Readers};
use crate::library_index::{LibraryIndex, SendHomeCommit, WorkbenchRecords};
use crate::model::walk::is_hidden;
use crate::model::LibraryManager;
use crate::tags::TagDatabase;
use crate::visual_search::search::Vectors;

/// Words editing tools add to a name. Without stronger evidence, a name only
/// ties two files together when what follows the shared stem says "edit".
const EDIT_WORDS: &[&str] = &[
    "upscaled", "upscale", "seedvr", "chatgpt", "relight", "flux", "sdxl", "krita", "gimp",
    "edited", "edit", "final", "4k", "8k", "x2", "x4", "2x", "4x", "copy",
];

/// A moved edit and the original still beside it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    /// The edit now outside Work.
    pub winner: PathBuf,
    /// Its original, in the same folder.
    pub original: PathBuf,
    pub winner_fingerprint: String,
    pub original_fingerprint: String,
    /// The Workbenches it may have come from: one is used, several are
    /// offered, none means the Edit Bench.
    pub workbenches: Vec<Workbench>,
    /// Work still holds an identical copy of the edit, at this path.
    pub copy_in_work: Option<PathBuf>,
}

/// A cached fingerprint.
struct Known {
    size: u64,
    mtime_ns: i64,
    hash: String,
}

impl Known {
    fn is_current(&self, path: &Path) -> bool {
        std::fs::metadata(path).is_ok_and(|meta| {
            meta.is_file() && crate::fingerprint::file_stamp(&meta) == (self.size, self.mtime_ns)
        })
    }
}

#[derive(Default)]
struct Evidence {
    /// Rows under Work with each hash, outside `originals/`.
    work: HashMap<String, Vec<PathBuf>>,
    /// Rows under a Workbench's `originals/` with each hash.
    work_originals: HashMap<String, Vec<PathBuf>>,
    /// Origin records, by path and by bytes, and the Workbench names, so
    /// that looking at every file in the library stays cheap.
    origin_paths: HashSet<PathBuf>,
    origin_hashes: HashSet<String>,
    names: HashSet<String>,
}

impl Evidence {
    fn recorded(&self, path: &Path, hash: &str) -> bool {
        self.origin_paths.contains(path) || self.origin_hashes.contains(hash)
    }
}

pub fn detect(
    index: &LibraryIndex,
    scope: &Scope,
    vectors: &dyn Fn() -> Vectors,
    read: &Readers,
) -> Result<Vec<Finding>, String> {
    let records = index.workbench_records(&scope.root).map_err(text)?;
    if records.workbenches.is_empty() && records.origins.is_empty() && !scope.root.exists() {
        return Ok(Vec::new());
    }
    let cached = index.cached_fingerprints().map_err(text)?;
    let mut evidence = Evidence {
        origin_paths: records
            .origins
            .iter()
            .map(|origin| origin.original_path.clone())
            .collect(),
        origin_hashes: records
            .origins
            .iter()
            .map(|origin| origin.original_fingerprint.clone())
            .collect(),
        names: records
            .workbenches
            .iter()
            .filter(|workbench| workbench.folder.path != scope.root)
            .map(folder_stem)
            .collect(),
        ..Evidence::default()
    };
    let mut outside: HashMap<PathBuf, Vec<(PathBuf, Known)>> = HashMap::new();
    for (path, (size, mtime_ns, hash)) in cached {
        let path = PathBuf::from(path);
        if scope.library_root(&path).is_err() {
            continue;
        }
        // The old Work folder is Work too (D66).
        let in_work = path.strip_prefix(&scope.root).or_else(|error| {
            scope
                .legacy
                .as_ref()
                .map_or(Err(error), |legacy| path.strip_prefix(legacy))
        });
        if let Ok(relative) = in_work {
            // `originals/` on the Edit Bench, or in a named Workbench.
            let in_originals = relative
                .components()
                .take(2)
                .any(|part| part.as_os_str() == "originals");
            if in_originals {
                evidence.work_originals.entry(hash).or_default().push(path);
            } else {
                evidence.work.entry(hash).or_default().push(path);
            }
            continue;
        }
        let Some(parent) = path.parent() else {
            continue;
        };
        outside.entry(parent.to_path_buf()).or_default().push((
            path,
            Known {
                size,
                mtime_ns,
                hash,
            },
        ));
    }

    let mut anchored = Vec::new();
    for (folder, mut files) in outside {
        files.sort_by(|a, b| a.0.cmp(&b.0));
        let anchors: Vec<usize> = (0..files.len())
            .filter(|&i| is_anchor(&evidence, &files[i].0, &files[i].1.hash))
            .collect();
        if !anchors.is_empty() && files.len() > 1 {
            anchored.push((folder, files, anchors));
        }
    }
    if anchored.is_empty() {
        return Ok(Vec::new());
    }
    let vectors = vectors();
    let mut best: HashMap<PathBuf, (f32, Finding)> = HashMap::new();
    for (folder, files, anchors) in anchored {
        let mut compared = HashSet::new();
        for &a in &anchors {
            for b in 0..files.len() {
                if a == b || !compared.insert((a.min(b), a.max(b))) {
                    continue;
                }
                if (read.canceled)() {
                    return Ok(Vec::new());
                }
                let Some((score, finding)) = pair(
                    &records, &evidence, &folder, &files[a], &files[b], &vectors, read,
                ) else {
                    continue;
                };
                // One question per edit: its likeliest original.
                if best
                    .get(&finding.winner)
                    .is_none_or(|(held, _)| score > *held)
                {
                    best.insert(finding.winner.clone(), (score, finding));
                }
            }
        }
    }
    let mut findings: Vec<Finding> = best.into_values().map(|(_, finding)| finding).collect();
    findings.sort_by(|a, b| a.winner.cmp(&b.winner));
    Ok(findings)
}

fn stem(path: &Path) -> String {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or_default()
        .to_lowercase()
}

fn is_anchor(evidence: &Evidence, path: &Path, hash: &str) -> bool {
    evidence.work.contains_key(hash)
        || evidence.work_originals.contains_key(hash)
        || evidence.recorded(path, hash)
        || evidence.names.contains(&stem(path))
}

fn folder_stem(workbench: &Workbench) -> String {
    workbench
        .folder
        .path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_lowercase()
}

/// The part of `longer` after `shorter` and a separator.
fn suffix_after<'a>(longer: &'a str, shorter: &str) -> Option<&'a str> {
    longer
        .strip_prefix(shorter)?
        .strip_prefix(['-', '_', ' ', '.', '('])
}

/// What one file of a pair is tied to.
struct Side<'a> {
    path: &'a Path,
    hash: &'a str,
    stem: String,
    /// Its bytes were in Work and are not there now: it was moved out.
    moved_out: bool,
    /// An identical file is still in Work.
    copy_in_work: Option<PathBuf>,
    recorded_original: bool,
    names_a_workbench: bool,
}

fn side<'a>(evidence: &Evidence, path: &'a Path, hash: &'a str) -> Side<'a> {
    let rows = evidence.work.get(hash);
    let copy_in_work = rows.and_then(|rows| rows.iter().filter(|row| row.is_file()).min().cloned());
    let stem = stem(path);
    Side {
        path,
        hash,
        moved_out: rows.is_some() && copy_in_work.is_none(),
        copy_in_work,
        recorded_original: evidence.work_originals.contains_key(hash)
            || evidence.recorded(path, hash),
        names_a_workbench: evidence.names.contains(&stem),
        stem,
    }
}

/// A way to tell that its first side is the edit of its second.
type Rule = dyn Fn(&Side, &Side) -> bool;

/// Which of the two is the edit, if it can be told.
fn direction<'s, 'a>(a: &'s Side<'a>, b: &'s Side<'a>) -> Option<(&'s Side<'a>, &'s Side<'a>)> {
    // Returns (edit, original). Each rule only decides when it tells the two
    // apart; the first that does wins.
    let rules: [&Rule; 5] = [
        &|edit, other| edit.moved_out && !other.moved_out,
        &|edit, original| original.recorded_original && !edit.recorded_original,
        &|edit, original| suffix_after(&edit.stem, &original.stem).is_some(),
        &|edit, original| original.names_a_workbench && !edit.names_a_workbench,
        &|edit, other| edit.copy_in_work.is_some() && other.copy_in_work.is_none(),
    ];
    for rule in rules {
        match (rule(a, b), rule(b, a)) {
            (true, false) => return Some((a, b)),
            (false, true) => return Some((b, a)),
            _ => {}
        }
    }
    None
}

/// Whether the names alone say `edit` was made from `original`.
fn names_related(edit: &Side, original: &Side, strong: bool) -> bool {
    if edit.stem == original.stem {
        return true;
    }
    suffix_after(&edit.stem, &original.stem).is_some_and(|suffix| {
        strong
            || suffix
                .split(['-', '_', ' ', '.', '(', ')'])
                .any(|word| EDIT_WORDS.contains(&word))
    })
}

fn pair(
    records: &WorkbenchRecords,
    evidence: &Evidence,
    folder: &Path,
    a: &(PathBuf, Known),
    b: &(PathBuf, Known),
    vectors: &HashMap<String, Vec<f32>>,
    read: &Readers,
) -> Option<(f32, Finding)> {
    let (hash_a, hash_b) = (a.1.hash.as_str(), b.1.hash.as_str());
    if hash_a == hash_b || records.keeps_both(hash_a, hash_b, folder) {
        return None;
    }
    let scored = vectors
        .get(hash_a)
        .zip(vectors.get(hash_b))
        .map(|(x, y)| x.iter().zip(y).map(|(x, y)| x * y).sum::<f32>());
    // Cheap rejections before anything touches the disk.
    if scored.is_some_and(|score| score < copies::MAYBE_SAME) {
        return None;
    }
    if scored.is_none() {
        let (x, y) = (stem(&a.0), stem(&b.0));
        if x != y && suffix_after(&x, &y).is_none() && suffix_after(&y, &x).is_none() {
            return None;
        }
    }
    let a_side = side(evidence, &a.0, hash_a);
    let b_side = side(evidence, &b.0, hash_b);
    let (edit, original) = direction(&a_side, &b_side)?;
    // Already answered: the edit is linked, or the "original" was itself sent home.
    if records.links.iter().any(|link| {
        link.sent_home_path == edit.path
            || link.winner_fingerprint == edit.hash
            || link.sent_home_path == original.path
    }) {
        return None;
    }
    if !a.1.is_current(&a.0) || !b.1.is_current(&b.0) {
        return None;
    }
    let score = match scored {
        Some(score) => {
            if !copies::version_of(
                (edit.path, edit.hash),
                (original.path, original.hash),
                score,
                read,
            ) {
                return None;
            }
            score
        }
        None => {
            let strong =
                edit.moved_out || edit.copy_in_work.is_some() || original.recorded_original;
            if !names_related(edit, original, strong) {
                return None;
            }
            // A name is weaker than any picture match; longer stems are closer.
            original.stem.len() as f32 / 1000.0
        }
    };
    Some((
        score,
        Finding {
            winner: edit.path.to_path_buf(),
            original: original.path.to_path_buf(),
            winner_fingerprint: edit.hash.to_string(),
            original_fingerprint: original.hash.to_string(),
            workbenches: candidates(records, evidence, edit, original),
            copy_in_work: edit.copy_in_work.clone(),
        },
    ))
}

/// The Workbenches the edit came from; failing that, the ones that know the
/// original.
fn candidates(
    records: &WorkbenchRecords,
    evidence: &Evidence,
    edit: &Side,
    original: &Side,
) -> Vec<Workbench> {
    let holding = |path: &Path| {
        records
            .workbenches
            .iter()
            .filter(|workbench| path.starts_with(&workbench.folder.path))
            // A named Workbench is inside the Edit Bench's folder.
            .max_by_key(|workbench| workbench.folder.path.as_os_str().len())
            .map(|workbench| workbench.id)
    };
    let mut ids: BTreeSet<i64> = evidence
        .work
        .get(edit.hash)
        .into_iter()
        .flatten()
        .filter_map(|path| holding(path))
        .collect();
    if ids.is_empty() {
        let rows = [&evidence.work, &evidence.work_originals];
        ids.extend(
            rows.iter()
                .filter_map(|rows| rows.get(original.hash))
                .flatten()
                .filter_map(|path| holding(path)),
        );
        ids.extend(
            records
                .origins
                .iter()
                .filter(|origin| {
                    origin.original_path == original.path
                        || origin.original_fingerprint == original.hash
                })
                .map(|origin| origin.workbench_id),
        );
        ids.extend(
            records
                .workbenches
                .iter()
                .filter(|workbench| folder_stem(workbench) == original.stem)
                .map(|workbench| workbench.id),
        );
    }
    records
        .workbenches
        .iter()
        .filter(|workbench| ids.contains(&workbench.id))
        .cloned()
        .collect()
}

/// The Workbench "Move original to Work & link" puts the original in.
#[derive(Clone, Debug)]
pub enum LinkTarget {
    Existing(Workbench),
    EditBench,
}

#[derive(Clone, Debug)]
pub struct LinkRequest {
    pub scope: Scope,
    pub finding: Finding,
    pub target: LinkTarget,
}

/// Moves the original into `<workbench>/originals/` and links the edit, which
/// is not touched, to that Workbench. Undo is `undo_send_home`.
pub fn link_original(
    index: &LibraryIndex,
    tags: &TagDatabase,
    request: &LinkRequest,
) -> Result<SentHome, String> {
    let LinkRequest {
        scope,
        finding,
        target,
    } = request;
    let (winner, original) = (&finding.winner, &finding.original);
    scope.library_root(winner)?;
    scope.library_root(original)?;
    let folder = original.parent().ok_or("Original has no folder")?;
    if winner.parent() != Some(folder) || folder.starts_with(&scope.root) || winner == original {
        return Err("The two images are no longer beside each other".into());
    }
    let mounts = Mounts::read().map_err(text)?;
    let source = scope.directory(folder, &mounts)?;
    let (_, winner_meta) = unchanged(&source, winner, &finding.winner_fingerprint)?;
    let (original_name, original_meta) =
        unchanged(&source, original, &finding.original_fingerprint)?;
    let source_folder = source.folder().map_err(text)?;

    let mut made_workspace = None;
    // The Edit Bench folder itself, found as the longest prefix of an edit
    // whose workspace is gone, is no place for an originals/ folder (D66).
    let flat_root = |workbench: &Workbench| {
        workbench.folder.path == scope.root && !scope.root.join("originals").is_dir()
    };
    let target = match target {
        LinkTarget::Existing(workbench) if flat_root(workbench) => &LinkTarget::EditBench,
        other => other,
    };
    let (root, workbench_dir) = match target {
        LinkTarget::Existing(workbench) => {
            let dir = verified_workbench(scope, workbench, &mounts)?;
            let root = scope
                .work_root(&mounts, false)?
                .ok_or("Work folder is unavailable")?;
            (root, dir)
        }
        LinkTarget::EditBench => {
            let root = scope
                .work_root(&mounts, true)?
                .ok_or("Work folder is unavailable")?;
            if root.child(Path::new("originals")).is_ok() {
                // An Edit Bench from before D66 keeps its flat originals/.
                let dir = root.below(Path::new("")).map_err(text)?;
                (root, dir)
            } else {
                // A fresh workspace named after the original (D66): an
                // originals/ in the Work folder itself would make every
                // workspace part of one flat bench again.
                let stem = original
                    .file_stem()
                    .map(|stem| stem.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let made = super::make_workspace(index, scope, &super::workspace_name(&stem))?;
                made_workspace = Some(made.clone());
                let dir = verified_workbench(scope, &made, &mounts).inspect_err(|_| {
                    super::prune_workspace(scope, &made);
                })?;
                (root, dir)
            }
        }
    };
    let cleanup = |originals: Option<&Directory>| {
        if let Some(originals) = originals {
            workbench_dir.remove_empty(originals);
        }
        if let Some(made) = &made_workspace {
            super::prune_workspace(scope, made);
        }
    };
    let drive = workbench_dir.folder().map_err(text)?.dev;
    if original_meta.dev() != drive || source.mount != workbench_dir.mount {
        cleanup(None);
        return Err(CROSS_DRIVE.into());
    }
    let (originals, made_originals) = ensure_child(&workbench_dir, Path::new("originals"))
        .map_err(|error| {
            cleanup(None);
            format!("Cannot use originals/ in the Workbench. {error}")
        })?;
    let made = made_originals.then_some(&originals);

    let result = (|| {
        let workbench = index
            .register_workbench(&root.path, &workbench_dir.folder().map_err(text)?)
            .map_err(text)?;
        let (placed_name, placed) = free_name_in(index, tags, scope, &originals, original)?;
        let originals_folder = originals.folder().map_err(text)?;
        index
            .stage_workbench_move(&PendingMove {
                from: original.clone(),
                to: placed.clone(),
                dev: original_meta.dev(),
                ino: original_meta.ino(),
                fingerprint: finding.original_fingerprint.clone(),
            })
            .map_err(text)?;
        let forget = || {
            let _ = index.clear_workbench_move(original);
        };
        source.verify(&mounts).inspect_err(|_| forget())?;
        source
            .rename(&original_name, &originals, &placed_name)
            .map_err(|error| {
                forget();
                format!("Could not move {}: {error}", original.display())
            })?;
        let restore = || {
            if originals
                .rename(&placed_name, &source, &original_name)
                .is_ok()
            {
                forget();
            }
        };
        let _ = source.sync();
        let _ = originals.sync();
        tags.rename_path(original, &placed)
            .inspect_err(|_| restore())?;
        let relative = placed
            .strip_prefix(&workbench_dir.path)
            .expect("originals is inside the Workbench")
            .to_path_buf();
        let db_outcome = index
            .commit_send_home(&SendHomeCommit {
                workbench_id: workbench.id,
                winner_from: winner.clone(),
                sent_home_path: winner.clone(),
                winner_fingerprint: finding.winner_fingerprint.clone(),
                original_path: Some(original.clone()),
                original_in_work: None,
                moved_original: Some((
                    original.clone(),
                    placed.clone(),
                    relative,
                    finding.original_fingerprint.clone(),
                )),
                moved_earlier_winner: None,
                clear_receipts: vec![original.clone()],
            })
            .inspect_err(|_| {
                let _ = tags.rename_path(&placed, original);
                restore();
            })?;
        Ok(SentHome {
            workbench,
            winner: MovedFile {
                from: winner.clone(),
                to: winner.clone(),
                from_folder: source_folder.clone(),
                to_folder: source_folder.clone(),
                dev: winner_meta.dev(),
                ino: winner_meta.ino(),
                fingerprint: finding.winner_fingerprint.clone(),
            },
            retired_original: Some(MovedFile {
                from: original.clone(),
                to: placed,
                from_folder: source_folder.clone(),
                to_folder: originals_folder,
                dev: original_meta.dev(),
                ino: original_meta.ino(),
                fingerprint: finding.original_fingerprint.clone(),
            }),
            retired_earlier_winner: None,
            original_path: Some(original.clone()),
            db_outcome,
            made_originals,
            made_retired_winners: false,
            copied_only: false,
        })
    })();
    if result.is_err() {
        cleanup(made);
    }
    result
}

/// The file at `path`, still holding the bytes it was asked about.
fn unchanged(
    dir: &Directory,
    path: &Path,
    fingerprint: &str,
) -> Result<(PathBuf, std::fs::Metadata), String> {
    let name = PathBuf::from(path.file_name().ok_or("Image has no filename")?);
    if is_hidden(name.as_os_str()) || !LibraryManager::is_image(path) {
        return Err("Choose a visible image file".into());
    }
    let changed = || format!("{} has changed or moved", path.display());
    let file = dir.open_file(&name).map_err(|_| changed())?;
    let meta = file.metadata().map_err(text)?;
    if !meta.is_file() || crate::fingerprint::hash_open_file(file).map_err(text)? != fingerprint {
        return Err(changed());
    }
    Ok((name, meta))
}
