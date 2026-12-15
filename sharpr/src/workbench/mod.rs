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

/// What the Work folder is called on screen (D65).
pub const EDIT_BENCH: &str = "Edit Bench";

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
    /// A named Workbench from before D65.
    Existing(Workbench),
    /// Makes a named Workbench, as Sharpr did before D65.
    #[cfg(test)]
    New(String),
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

/// A folder name for edits on a bench: never `originals/`, which holds the
/// originals the edits are grouped under.
pub fn stage_name(name: &str) -> Result<&str, String> {
    let name = folder_name(name)?;
    if name.eq_ignore_ascii_case("originals") {
        return Err("“originals” holds the originals; choose another name".into());
    }
    Ok(name)
}

fn truncate(text: &str, max: usize) -> &str {
    &text[..text.floor_char_boundary(max.min(text.len()))]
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

/// Whether `name` in the Work folder is a named Workbench from before D65,
/// rather than one of the Edit Bench's own subfolders. Such a folder keeps its
/// originals inside itself, or Sharpr holds origins, links or a Table layout
/// for it.
fn is_named_bench(index: &LibraryIndex, root: &Directory, name: &Path) -> Result<bool, String> {
    if name == Path::new("originals") {
        return Ok(false);
    }
    let keeps_originals = root
        .child(name)
        .is_ok_and(|dir| dir.child(Path::new("originals")).is_ok());
    Ok(keeps_originals
        || index
            .workbench_has_records(&root.path.join(name))
            .map_err(text)?)
}

/// The bench holding `path`: the named Workbench it is in, else the Edit
/// Bench. `None` for a loose image directly in the Work folder, which is an
/// ordinary library image, and for anything outside Work.
pub fn owning_bench(
    index: &LibraryIndex,
    scope: &Scope,
    path: &Path,
) -> Result<Option<Workbench>, String> {
    let Ok(relative) = path.strip_prefix(&scope.root) else {
        return Ok(None);
    };
    let mut parts = relative.components();
    let (Some(first), Some(_)) = (parts.next(), parts.next()) else {
        return Ok(None);
    };
    let mounts = Mounts::read().map_err(text)?;
    let root = scope
        .work_root(&mounts, false)?
        .ok_or("The Edit Bench folder is unavailable")?;
    let first = Path::new(first.as_os_str());
    if !is_named_bench(index, &root, first)? {
        return ensure_edit_bench(index, scope).map(Some);
    }
    let folder = scope
        .directory(&scope.root.join(first), &mounts)?
        .folder()
        .map_err(text)?;
    index
        .register_workbench(&scope.root, &folder)
        .map(Some)
        .map_err(text)
}

/// The named Workbenches from before D65 (`is_named_bench`). The Edit Bench's
/// own subfolders are never listed or recorded as Workbenches.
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
        if !is_named_bench(index, &root, Path::new(&name))? {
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
    // Images directly in the Work folder are ordinary library images that
    // happen to be there, not something on the Edit Bench (D65).
    let loose = (dir.path == scope.root).then_some(dir.path.as_path());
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
                && loose != Some(current.path.as_path())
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
    index.register_workbench(&scope.root, &folder).map_err(text)
}

/// The Edit Bench, if the Work folder exists, and every image on it: the stage
/// and custom subfolders, and the named Workbenches from before D65.
pub fn discover_edit_bench(
    index: &LibraryIndex,
    scope: &Scope,
) -> Result<Option<(Workbench, Vec<PathBuf>)>, String> {
    let mounts = Mounts::read().map_err(text)?;
    let Some(root) = scope.work_root(&mounts, false)? else {
        return Ok(None);
    };
    root.verify(&mounts)?;
    let workbench = index
        .register_workbench(&scope.root, &root.folder().map_err(text)?)
        .map_err(text)?;
    let images = images(scope, &workbench)?;
    Ok(Some((workbench, images)))
}

/// The Edit Bench's direct subfolders to show: stages in use first, then the user's own and
/// the named Workbenches by name.
pub fn edit_bench_subfolders(scope: &Scope) -> Result<Vec<String>, String> {
    let mounts = Mounts::read().map_err(text)?;
    let Some(dir) = scope.work_root(&mounts, false)? else {
        return Ok(Vec::new());
    };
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
        // Undone or trashed edits leave their stage folder behind, empty.
        let is_stage = STAGE_SUBFOLDERS
            .iter()
            .any(|s| s.eq_ignore_ascii_case(name));
        let has_files = || {
            std::fs::read_dir(entry.path()).is_ok_and(|entries| {
                entries
                    .filter_map(Result::ok)
                    .any(|entry| !is_hidden(&entry.file_name()))
            })
        };
        if is_stage && !has_files() {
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
        rank(a)
            .cmp(&rank(b))
            .then_with(|| a.to_lowercase().cmp(&b.to_lowercase()))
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
    let name = Path::new(stage_name(stage)?);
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

/// Stages `source` for an edit whose result goes to `<bench>/<stage>/`:
/// - An image already on the Edit Bench, or in a named Workbench, stays put.
/// - Any other image moves into `<scope.root>/originals/` under a free name,
///   keeping its tags, buckets and origin.
/// - An image that cannot move (another drive, a network or nested mount, an
///   unusual name) stays where it is and only the result goes to the Edit
///   Bench, so no edit that worked before D65 is refused.
pub fn stage_for_edit(
    index: &LibraryIndex,
    tags: &crate::tags::TagDatabase,
    scope: &Scope,
    source: &Path,
    stage: &str,
) -> Result<StagedEdit, String> {
    let stage = stage_name(stage)?;
    if let Some(workbench) = owning_bench(index, scope, source)? {
        let stage_dir = ensure_stage_dir(scope, &workbench, stage)?;
        return Ok(StagedEdit {
            workbench,
            staged_source: source.to_path_buf(),
            stage_dir,
            moved: None,
        });
    }
    // A named Workbench's folder is not an Edit Bench stage.
    let mounts = Mounts::read().map_err(text)?;
    if let Some(root) = scope.work_root(&mounts, false)? {
        if is_named_bench(index, &root, Path::new(stage))? {
            return Err(format!(
                "“{stage}” is a Workbench in Work; choose another folder name"
            ));
        }
    }
    let sent = SendBatch::new(index, tags, scope, Destination::EditBench)?.send_to_work(source);
    let moved = match sent {
        Ok(sent) => Some(sent),
        // A refused move leaves the file in place; edit it there.
        Err(_) if source.is_file() => None,
        Err(error) => return Err(error),
    };
    let workbench = match &moved {
        Some(sent) => sent.workbench.clone(),
        None => ensure_edit_bench(index, scope)?,
    };
    let stage_dir = ensure_stage_dir(scope, &workbench, stage).map_err(|error| {
        match moved
            .as_ref()
            .map(|sent| undo_send_to_work(index, tags, scope, sent))
        {
            Some(Err(stuck)) => format!(
                "{error}. The original stays in {}: {stuck}",
                moved
                    .as_ref()
                    .map_or_else(Default::default, |s| s.placed.display().to_string())
            ),
            _ => error,
        }
    })?;
    Ok(StagedEdit {
        workbench,
        staged_source: moved
            .as_ref()
            .map_or_else(|| source.to_path_buf(), |sent| sent.placed.clone()),
        stage_dir,
        moved,
    })
}

pub fn create_subfolder(
    scope: &Scope,
    workbench: &Workbench,
    name: &str,
) -> Result<PathBuf, String> {
    let mounts = Mounts::read().map_err(text)?;
    let dir = verified_workbench(scope, workbench, &mounts)?;
    let name = Path::new(stage_name(name)?);
    let path = dir.path.join(name);
    scope.library_root(&path)?;
    dir.verify(&mounts)?;
    dir.mkdir(name)
        .map_err(|error| format!("Could not create {}: {error}", path.display()))?;
    dir.sync().map_err(text)?;
    dir.verify(&mounts)?;
    Ok(path)
}
