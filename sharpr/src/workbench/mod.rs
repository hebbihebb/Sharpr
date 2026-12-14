//! Folder discovery, recursive browsing and exclusive moves for Workbenches.
mod fs;
mod moves;
pub mod outside_moves;
pub mod reconcile;
mod send_home;
#[cfg(test)]
mod tests;

use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use self::fs::{Directory, Mounts};
use crate::library_index::LibraryIndex;
use crate::model::walk::{is_hidden, may_descend_into};
use crate::model::LibraryManager;
pub use moves::{interrupted_moves, return_original_from_bench, undo_send_to_work, SendBatch};
pub use send_home::{
    copy_winner_home, original_filename, plan_send_home, relink_pairs_for_send_home, send_home,
    undo_send_home, validate_send_home_filename, MovedFile, SendHomePlan, SendHomeRequest,
    SentHome,
};

/// Canonical stage subfolders inside the unified Edit Bench (D65).
pub const STAGE_SUBFOLDERS: &[&str] = &[
    "originals",
    "cropped",
    "upscaled",
    "cleaned",
    "duplicated",
    "exported",
    "compressed",
    "retired-winners",
];

pub fn is_stage_subfolder(name: &str) -> bool {
    STAGE_SUBFOLDERS
        .iter()
        .any(|stage| stage.eq_ignore_ascii_case(name))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Folder {
    pub path: PathBuf,
    pub dev: u64,
    pub ino: u64,
    /// Birth time guards against inode reuse on filesystems that expose it.
    pub birth: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Workbench {
    pub id: i64,
    pub folder: Folder,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listing {
    pub workbench: Workbench,
    pub count: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scope {
    pub root: PathBuf,
    pub library_roots: Vec<PathBuf>,
    pub disabled: Vec<PathBuf>,
}

#[derive(Clone, Debug)]
pub enum Destination {
    /// Unified Edit Bench (`scope.root` itself, originals in `scope.root/originals/`).
    EditBench,
    New(String),
    OnePerImage,
    Existing(Workbench),
}

#[derive(Clone, Debug)]
pub struct Sent {
    pub original: PathBuf,
    pub placed: PathBuf,
    pub workbench: Workbench,
    original_folder: Folder,
    originals: Folder,
    dev: u64,
    ino: u64,
    fingerprint: String,
    made_workbench: bool,
    made_originals: bool,
}

#[derive(Debug)]
pub struct PendingMove {
    pub from: PathBuf,
    pub to: PathBuf,
    pub dev: u64,
    pub ino: u64,
    pub fingerprint: String,
}

fn text(error: impl std::fmt::Display) -> String {
    error.to_string()
}

fn validate_path(path: &Path) -> Result<(), String> {
    if !path.is_absolute()
        || path.to_str().is_none()
        || path
            .components()
            .any(|c| c == std::path::Component::ParentDir)
    {
        return Err("Choose an absolute Workbench path with a valid UTF-8 name".into());
    }
    Ok(())
}

impl Scope {
    fn library_root(&self, path: &Path) -> Result<&Path, String> {
        validate_path(path)?;
        if self
            .disabled
            .iter()
            .any(|disabled| path.starts_with(disabled))
        {
            return Err(format!("Folder is disabled: {}", path.display()));
        }
        self.library_roots
            .iter()
            .find(|root| path.starts_with(root))
            .map(PathBuf::as_path)
            .ok_or_else(|| "Choose a Work folder inside an enabled local library root".into())
    }

    fn directory(&self, path: &Path, mounts: &Mounts) -> Result<Directory, String> {
        let library_root = self.library_root(path)?;
        let relative = path.strip_prefix(library_root).expect("path is in root");
        let base = Directory::absolute(library_root, mounts).map_err(text)?;
        base.below(relative).map_err(text)
    }

    fn work_root(&self, mounts: &Mounts, create: bool) -> Result<Option<Directory>, String> {
        let library_root = self.library_root(&self.root)?;
        let relative = self
            .root
            .strip_prefix(library_root)
            .expect("path is in root");
        if relative.as_os_str().is_empty() {
            return Err("Choose a Work folder below the library root".into());
        }
        let name = self
            .root
            .file_name()
            .expect("Work is below the library root");
        if is_hidden(name) {
            return Err("Choose a visible Work folder".into());
        }
        let parent = self.directory(self.root.parent().expect("Work has a parent"), mounts)?;
        match parent.child(Path::new(name)) {
            Ok(dir) => Ok(Some(dir)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                if !create {
                    return Ok(None);
                }
                parent.verify(mounts)?;
                let (dir, _) = ensure_child(&parent, Path::new(name)).map_err(text)?;
                dir.verify(mounts)?;
                Ok(Some(dir))
            }
            Err(error) => Err(format!(
                "Cannot use {}. Choose a real folder on a local drive. {error}",
                self.root.display()
            )),
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        self.work_root(&Mounts::read().map_err(text)?, false)
            .map(|_| ())
    }

    pub fn choose_root(&self) -> Result<(), String> {
        self.work_root(&Mounts::read().map_err(text)?, true)
            .map(|_| ())
    }
}

pub fn folder_name(name: &str) -> Result<&str, String> {
    let name = name.trim();
    if name.is_empty() || name.len() > 255 || name.starts_with('.') || name.contains(['/', '\0']) {
        return Err("Use one visible folder name up to 255 bytes".into());
    }
    Ok(name)
}

fn truncate(text: &str, max: usize) -> &str {
    &text[..text.floor_char_boundary(max.min(text.len()))]
}

pub fn suggested_name(path: &Path) -> String {
    let stem = path
        .file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    let name = truncate(stem.trim().trim_start_matches('.').trim(), 180).trim_end();
    if name.is_empty() {
        "New Workbench".into()
    } else {
        name.into()
    }
}

fn ensure_child(parent: &Directory, name: &Path) -> io::Result<(Directory, bool)> {
    let created = match parent.mkdir(name) {
        Ok(()) => {
            parent.sync()?;
            true
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => false,
        Err(error) => return Err(error),
    };
    parent.child(name).map(|dir| (dir, created))
}

pub fn discover(index: &LibraryIndex, scope: &Scope) -> Result<Vec<Listing>, String> {
    let mounts = Mounts::read().map_err(text)?;
    let root = match scope.work_root(&mounts, false) {
        Ok(Some(root)) => root,
        unavailable => {
            if scope.root.to_str().is_some() {
                index.discover_workbenches(&scope.root, &[]).map_err(text)?;
            }
            return unavailable.map(|_| Vec::new());
        }
    };
    let mut discovered = Vec::new();
    for entry in std::fs::read_dir(root.pinned()).map_err(text)? {
        let entry = entry.map_err(text)?;
        let name = entry.file_name();
        let path = scope.root.join(&name);
        if !entry.file_type().is_ok_and(|kind| kind.is_dir())
            || is_hidden(&name)
            || scope.library_root(&path).is_err()
        {
            continue;
        }
        let Ok(dir) = root.child(Path::new(&name)) else {
            continue;
        };
        let info = dir.folder().map_err(text)?;
        let mut count = 0;
        walk(scope, &dir, info.dev, |_| count += 1, |_| {});
        discovered.push((info, count));
    }
    root.verify(&mounts)?;
    discovered.sort_by(|(a, _), (b, _)| a.path.cmp(&b.path));
    let folders: Vec<_> = discovered
        .iter()
        .map(|(folder, _)| folder.clone())
        .collect();
    let registered = index
        .discover_workbenches(&scope.root, &folders)
        .map_err(text)?;
    Ok(registered
        .into_iter()
        .zip(discovered)
        .map(|(workbench, (_, count))| Listing { workbench, count })
        .collect())
}

pub fn images(scope: &Scope, workbench: &Workbench) -> Result<Vec<PathBuf>, String> {
    let mounts = Mounts::read().map_err(text)?;
    let dir = verified_workbench(scope, workbench, &mounts)?;
    let mut images = Vec::new();
    walk(
        scope,
        &dir,
        workbench.folder.dev,
        |path| images.push(path),
        |_| {},
    );
    dir.verify(&mounts)?;
    images.sort();
    Ok(images)
}

/// `images`, plus every subfolder, for watching an open Workbench.
pub fn tree(scope: &Scope, workbench: &Workbench) -> Result<(Vec<PathBuf>, Vec<PathBuf>), String> {
    let mounts = Mounts::read().map_err(text)?;
    let dir = verified_workbench(scope, workbench, &mounts)?;
    let (mut images, mut folders) = (Vec::new(), Vec::new());
    walk(
        scope,
        &dir,
        workbench.folder.dev,
        |path| images.push(path),
        |path| folders.push(path.to_path_buf()),
    );
    dir.verify(&mounts)?;
    images.sort();
    folders.sort();
    Ok((images, folders))
}

/// Counts visible images inside `workbench` without allocating a path list.
pub fn image_count(scope: &Scope, workbench: &Workbench) -> Result<usize, String> {
    let mounts = Mounts::read().map_err(text)?;
    let dir = verified_workbench(scope, workbench, &mounts)?;
    let mut count = 0;
    walk(scope, &dir, workbench.folder.dev, |_| count += 1, |_| {});
    dir.verify(&mounts)?;
    Ok(count)
}

fn walk(
    scope: &Scope,
    dir: &Directory,
    dev: u64,
    mut image: impl FnMut(PathBuf),
    mut folder: impl FnMut(&Path),
) {
    let mut pending = vec![dir.path.clone()];
    while let Some(path) = pending.pop() {
        let relative = path
            .strip_prefix(&dir.path)
            .expect("walk stays in the Workbench");
        let Ok(current) = dir.below(relative) else {
            continue;
        };
        let Ok(entries) = std::fs::read_dir(current.pinned()) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            if is_hidden(&name)
                || name.to_str().is_none()
                || current.is_mountpoint(Path::new(&name))
            {
                continue;
            }
            let path = current.path.join(&name);
            if scope
                .disabled
                .iter()
                .any(|disabled| path.starts_with(disabled))
            {
                continue;
            }
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() && may_descend_into(&entry, Some(dev)) {
                folder(&path);
                pending.push(path);
            } else if kind.is_file()
                && LibraryManager::is_image(&path)
                && entry.metadata().is_ok_and(|meta| meta.dev() == dev)
            {
                image(path);
            }
        }
    }
}

fn verified_workbench(
    scope: &Scope,
    workbench: &Workbench,
    mounts: &Mounts,
) -> Result<Directory, String> {
    let path = &workbench.folder.path;
    if path != &scope.root && path.parent() != Some(scope.root.as_path()) {
        return Err("The Workbench is outside the active Work folder".into());
    }
    let dir = scope.directory(path, mounts)?;
    if dir.folder().map_err(text)? != workbench.folder {
        return Err(format!("Workbench folder changed: {}", path.display()));
    }
    Ok(dir)
}

/// Ensures the unified Edit Bench root (`scope.root`) exists and is registered
/// in `workbenches` (`path == scope.root`).
pub fn ensure_edit_bench(index: &LibraryIndex, scope: &Scope) -> Result<Workbench, String> {
    let mounts = Mounts::read().map_err(text)?;
    let root = scope
        .work_root(&mounts, true)?
        .ok_or_else(|| "Edit Bench folder is unavailable".to_string())?;
    root.verify(&mounts)?;
    let folder = root.folder().map_err(text)?;
    index
        .register_workbench(&scope.root, &folder)
        .map_err(text)
}

/// Discovers the unified Edit Bench (if `scope.root` exists) and returns its
/// registered `Workbench` plus total image count across all subfolders
/// (including stage subfolders and legacy `Work/<name>/` folders).
pub fn discover_edit_bench(
    index: &LibraryIndex,
    scope: &Scope,
) -> Result<Option<Listing>, String> {
    let mounts = Mounts::read().map_err(text)?;
    let Some(root) = scope.work_root(&mounts, false)? else {
        return Ok(None);
    };
    root.verify(&mounts)?;
    let info = root.folder().map_err(text)?;
    let mut count = 0;
    walk(scope, &root, info.dev, |_| count += 1, |_| {});
    root.verify(&mounts)?;
    let workbench = index
        .register_workbench(&scope.root, &info)
        .map_err(text)?;
    Ok(Some(Listing { workbench, count }))
}

/// Lists direct visible non-disabled subfolders inside `workbench`, ordered with
/// canonical Edit Bench stages first and custom/legacy folders alphabetically.
pub fn edit_bench_subfolders(scope: &Scope, workbench: &Workbench) -> Result<Vec<String>, String> {
    let mounts = Mounts::read().map_err(text)?;
    let dir = verified_workbench(scope, workbench, &mounts)?;
    let mut names = Vec::new();
    for entry in std::fs::read_dir(dir.pinned()).map_err(text)? {
        let entry = entry.map_err(text)?;
        let os_name = entry.file_name();
        let Some(name) = os_name.to_str() else {
            continue;
        };
        if is_hidden(&os_name)
            || dir.is_mountpoint(Path::new(name))
            || !entry.file_type().is_ok_and(|kind| kind.is_dir())
        {
            continue;
        }
        let full = dir.path.join(name);
        if scope.disabled.iter().any(|d| full.starts_with(d)) {
            continue;
        }
        names.push(name.to_string());
    }
    dir.verify(&mounts)?;
    names.sort_by(|a, b| {
        let rank = |s: &str| {
            STAGE_SUBFOLDERS
                .iter()
                .position(|stage| stage.eq_ignore_ascii_case(s))
                .unwrap_or(STAGE_SUBFOLDERS.len())
        };
        rank(a).cmp(&rank(b)).then_with(|| a.to_lowercase().cmp(&b.to_lowercase()))
    });
    Ok(names)
}

/// Ensures `<workbench>/<stage>` exists safely under `scope` (local mount, no
/// symlinks, not disabled) and returns its path.
pub fn ensure_stage_dir(
    scope: &Scope,
    workbench: &Workbench,
    stage: &str,
) -> Result<PathBuf, String> {
    let mounts = Mounts::read().map_err(text)?;
    let dir = verified_workbench(scope, workbench, &mounts)?;
    let name = Path::new(folder_name(stage)?);
    let out_path = dir.path.join(name);
    scope.library_root(&out_path)?;
    dir.verify(&mounts)?;
    let (sub, _) = ensure_child(&dir, name).map_err(text)?;
    sub.verify(&mounts)?;
    Ok(out_path)
}

/// Result of staging one image into the Edit Bench before running an edit or
/// upscale (D65).
#[derive(Clone, Debug)]
pub struct StagedEdit {
    pub workbench: Workbench,
    /// Path to read as the edit input (`originals/<file>` if just moved, or
    /// `source` unchanged if already inside the Edit Bench / Workbench).
    pub staged_source: PathBuf,
    /// Target stage subfolder (`<workbench>/<stage>`).
    pub stage_dir: PathBuf,
    /// Present only when the original was moved from Browse into `originals/`
    /// for this edit (used for automatic rollback on failure and `Ctrl+Z` Undo).
    pub moved: Option<Sent>,
}

/// Stages `source` onto the Edit Bench for `stage` (`cropped`, `upscaled`,
/// `cleaned`, `duplicated`, `exported`, …):
/// - If `source` is already inside `scope.root`, keeps it in place and ensures
///   `<owning_workbench>/<stage>`.
/// - If `source` is outside `scope.root`, moves it into `<scope.root>/originals/`
///   under a collision-safe unique name (preserving tags, buckets, and origin)
///   and ensures `<scope.root>/<stage>`.
pub fn stage_for_edit(
    index: &LibraryIndex,
    tags: &crate::tags::TagDatabase,
    scope: &Scope,
    source: &Path,
    stage: &str,
) -> Result<StagedEdit, String> {
    let stage = folder_name(stage)?;
    if source.starts_with(&scope.root) {
        let rel = source
            .strip_prefix(&scope.root)
            .map_err(|_| "Image is not inside the Edit Bench".to_string())?;
        let first = rel
            .components()
            .next()
            .and_then(|c| c.as_os_str().to_str())
            .unwrap_or_default();
        let legacy_path = scope.root.join(first);
        let workbench = if rel.components().count() >= 2
            && !is_stage_subfolder(first)
            && (index.workbench_by_path(&legacy_path).map_err(text)?.is_some()
                || legacy_path.join("originals").is_dir())
        {
            let mounts = Mounts::read().map_err(text)?;
            let dir = scope.directory(&legacy_path, &mounts)?;
            let folder = dir.folder().map_err(text)?;
            index.register_workbench(&scope.root, &folder).map_err(text)?
        } else {
            ensure_edit_bench(index, scope)?
        };
        let stage_dir = ensure_stage_dir(scope, &workbench, stage)?;
        return Ok(StagedEdit {
            workbench,
            staged_source: source.to_path_buf(),
            stage_dir,
            moved: None,
        });
    }

    let mut batch = SendBatch::new(index, tags, scope, Destination::EditBench)?;
    let sent = batch.send_to_work(source)?;
    let stage_dir = match ensure_stage_dir(scope, &sent.workbench, stage) {
        Ok(dir) => dir,
        Err(error) => {
            let _ = undo_send_to_work(index, tags, scope, &sent);
            return Err(error);
        }
    };
    Ok(StagedEdit {
        workbench: sent.workbench.clone(),
        staged_source: sent.placed.clone(),
        stage_dir,
        moved: Some(sent),
    })
}

pub fn create_subfolder(
    scope: &Scope,
    workbench: &Workbench,
    name: &str,
) -> Result<PathBuf, String> {
    let mounts = Mounts::read().map_err(text)?;
    let dir = verified_workbench(scope, workbench, &mounts)?;
    let name = Path::new(folder_name(name)?);
    let path = dir.path.join(name);
    scope.library_root(&path)?;
    dir.verify(&mounts)?;
    dir.mkdir(name)
        .map_err(|error| format!("Could not create {}: {error}", path.display()))?;
    dir.sync().map_err(text)?;
    dir.verify(&mounts)?;
    Ok(path)
}

/// Validates and creates `<workbench_dir>/<subfolder>` under `scope` using the
/// full symlink, local-mount, library-root, and disabled-folder checks. When
/// `source_outside` is given, registers the Workbench and records its advisory
/// origin so Send Home works cleanly without moving the original up front.
pub fn ensure_bridge_output_dir(
    scope: &Scope,
    index: Option<&LibraryIndex>,
    workbench_dir: &Path,
    subfolder: &str,
    source_outside: Option<&Path>,
) -> Result<(PathBuf, Option<i64>), String> {
    let mounts = Mounts::read().map_err(text)?;
    let work_dir = scope
        .work_root(&mounts, true)?
        .ok_or_else(|| "Work folder is unavailable".to_string())?;
    if workbench_dir.parent() != Some(scope.root.as_path()) {
        return Err("Target Workbench must live directly inside the Work folder".into());
    }
    let wb_name = workbench_dir
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| "Invalid Workbench folder name".to_string())?;
    let wb_name = folder_name(wb_name)?;
    let sub_name = folder_name(subfolder)?;

    scope.library_root(workbench_dir)?;
    let (wb_dir, _) = ensure_child(&work_dir, Path::new(wb_name)).map_err(text)?;
    wb_dir.verify(&mounts)?;

    let out_path = workbench_dir.join(sub_name);
    scope.library_root(&out_path)?;
    let (sub_dir, _) = ensure_child(&wb_dir, Path::new(sub_name)).map_err(text)?;
    sub_dir.verify(&mounts)?;

    let folder = wb_dir.folder().map_err(text)?;
    let workbench_id = if let Some(idx) = index {
        let wb = idx.register_workbench(&scope.root, &folder).map_err(text)?;
        if let Some(src) = source_outside {
            if let Some(origin_folder) = src.parent() {
                let fp = std::fs::metadata(src)
                    .ok()
                    .and_then(|m| {
                        let (size, mtime) = crate::fingerprint::file_stamp(&m);
                        idx.fresh_fingerprint(src, size, mtime).ok().flatten()
                    })
                    .or_else(|| crate::fingerprint::hash_file(src).ok())
                    .unwrap_or_default();
                let _ = idx.record_bridge_origin(wb.id, src, origin_folder, &fp);
            }
        }
        Some(wb.id)
    } else {
        None
    };

    Ok((out_path, workbench_id))
}
