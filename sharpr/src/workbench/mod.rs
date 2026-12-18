//! Folder discovery, recursive browsing and exclusive moves for Workbenches.
mod add_edit;
pub(crate) mod fs;
mod moves;
pub mod outside_moves;
pub mod reconcile;
mod send_home;
#[cfg(test)]
mod tests;

use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

pub use self::fs::CROSS_DRIVE;
use self::fs::{Directory, Mounts};
use crate::library_index::LibraryIndex;
use crate::model::walk::{is_hidden, may_descend_into};
use crate::model::LibraryManager;
pub use add_edit::{add_edit, EditTarget};
pub use moves::{
    bring_home, interrupted_moves, parked_originals, return_original_from_bench, undo_send_to_work,
    ParkedOriginal, SendBatch,
};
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
    /// The Edit Bench's folder: one workspace per original inside it (D66).
    pub root: PathBuf,
    /// The Work folder from before D66 (`settings.legacy_work_root`): what
    /// is in it keeps working there, as the Edit Bench of D65 did.
    pub legacy: Option<PathBuf>,
    pub library_roots: Vec<PathBuf>,
    pub disabled: Vec<PathBuf>,
}

#[derive(Clone, Debug)]
pub enum Destination {
    /// The D65 Edit Bench itself (`scope.root`, originals in
    /// `scope.root/originals/`). Only the Work folder from before D66 is
    /// still used this way; new edits make workspaces.
    #[cfg(test)]
    EditBench,
    /// An existing workspace (a named Workbench).
    Existing(Workbench),
    /// A new workspace with this name (numbered if taken) for every image of
    /// the batch: a batch export (D66).
    New(String),
    /// A new workspace for each image, named after it (D66 Edit).
    NewPerImage,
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
    /// The scope that owns `path`: the old Work folder's when `path` is in
    /// it (with its own D65 rules), else this one.
    pub fn at(&self, path: &Path) -> Scope {
        match &self.legacy {
            Some(legacy) if legacy != &self.root && path.starts_with(legacy) => Scope {
                root: legacy.clone(),
                legacy: None,
                library_roots: self.library_roots.clone(),
                disabled: self.disabled.clone(),
            },
            _ => self.clone(),
        }
    }

    /// The old Work folder's scope, when there is one.
    pub fn legacy_scope(&self) -> Option<Scope> {
        let legacy = self
            .legacy
            .as_ref()
            .filter(|legacy| **legacy != self.root)?;
        Some(self.at(legacy))
    }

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

/// A workspace folder name from an image's file stem (D66): one visible
/// name without slashes or control characters, at most 200 bytes. A stage
/// name such as `cropped` is never used, so a workspace is never mistaken
/// for one.
pub fn workspace_name(stem: &str) -> String {
    let cleaned: String = stem
        .chars()
        .map(|c| if c == '/' || c.is_control() { ' ' } else { c })
        .collect();
    let name = truncate(cleaned.trim().trim_start_matches('.').trim(), 200).trim();
    if name.is_empty() {
        "Image".into()
    } else {
        name.into()
    }
}

fn is_stage_name(name: &str) -> bool {
    STAGE_SUBFOLDERS
        .iter()
        .any(|stage| stage.eq_ignore_ascii_case(name))
}

/// Makes a new folder in `root` for a workspace called `base`: `base`,
/// else `base 2`, `base 3`… Made exclusively; an existing folder is never
/// reused.
fn make_workspace_dir(scope: &Scope, root: &Directory, base: &str) -> Result<Directory, String> {
    let base = workspace_name(base);
    for counter in 1..10_000 {
        let name = if counter == 1 {
            base.clone()
        } else {
            format!("{base} {counter}")
        };
        if is_stage_name(&name) {
            continue;
        }
        let path = root.path.join(&name);
        scope.library_root(&path)?;
        match root.mkdir(Path::new(&name)) {
            Ok(()) => {
                root.sync().map_err(text)?;
                return root.child(Path::new(&name)).map_err(text);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(format!("Could not create {}: {error}", path.display()));
            }
        }
    }
    Err(format!("No free workspace name for “{base}”"))
}

/// Makes an empty workspace named after `base` in the bench folder and
/// registers it: for an edit whose original stays where it is (another
/// drive, D56).
pub fn make_workspace(
    index: &LibraryIndex,
    scope: &Scope,
    base: &str,
) -> Result<Workbench, String> {
    let mounts = Mounts::read().map_err(text)?;
    let root = scope
        .work_root(&mounts, true)?
        .ok_or("The Edit Bench folder is unavailable")?;
    root.verify(&mounts)?;
    let dir = make_workspace_dir(scope, &root, base)?;
    dir.verify(&mounts)?;
    let folder = dir.folder().map_err(text)?;
    index
        .register_workbench(&scope.root, &folder)
        .map_err(|error| {
            root.remove_empty(&dir);
            text(error)
        })
}

/// After an Undo, a Return or a failed edit: removes the workspace when
/// nothing but empty folders is left in it (D66). A workspace that still
/// holds a file is left exactly as it is; the Edit Bench folder and the Work
/// folder from before are never removed.
pub fn prune_workspace(scope: &Scope, workbench: &Workbench) {
    let scope = scope.at(&workbench.folder.path);
    if workbench.folder.path == scope.root || workbench.folder.path.parent() != Some(&scope.root) {
        return;
    }
    let Ok(mounts) = Mounts::read() else { return };
    let Ok(dir) = verified_workbench(&scope, workbench, &mounts) else {
        return;
    };
    // Only a workspace with nothing but empty folders left goes, all of it:
    // one that still holds a file keeps every folder, the user's own empty
    // ones included.
    if !only_empty_folders(&scope, &dir, 0) {
        return;
    }
    remove_empty_tree(&dir);
    if let Ok(Some(root)) = scope.work_root(&mounts, false) {
        root.remove_empty(&dir);
    }
}

/// Whether `dir` holds nothing but empty folders (no file, link, mount or
/// disabled folder, at any depth).
fn only_empty_folders(scope: &Scope, dir: &Directory, depth: usize) -> bool {
    if depth > 32
        || scope
            .disabled
            .iter()
            .any(|disabled| dir.path.starts_with(disabled))
    {
        return false;
    }
    let Ok(entries) = std::fs::read_dir(dir.pinned()) else {
        return false;
    };
    for entry in entries {
        let Ok(entry) = entry else { return false };
        let name = entry.file_name();
        let is_dir = entry.file_type().is_ok_and(|kind| kind.is_dir());
        if !is_dir || dir.is_mountpoint(Path::new(&name)) {
            return false;
        }
        match dir.child(Path::new(&name)) {
            Ok(child) if only_empty_folders(scope, &child, depth + 1) => {}
            _ => return false,
        }
    }
    true
}

/// Removes the empty folders inside `dir`, deepest first.
fn remove_empty_tree(dir: &Directory) {
    let Ok(entries) = std::fs::read_dir(dir.pinned()) else {
        return;
    };
    for entry in entries.flatten() {
        if let Ok(child) = dir.child(Path::new(&entry.file_name())) {
            remove_empty_tree(&child);
            dir.remove_empty(&child);
        }
    }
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

/// Whether `name` in the bench folder is a workspace (a named Workbench).
/// In a folder with no D65 Edit Bench of its own (no `originals/` directly
/// in it, as in `Sharpr Edits`, D66) every subfolder is one. In a Work
/// folder from before, the D65 rule holds: a workspace keeps its originals
/// inside itself, or Sharpr holds origins, links or a Table layout for it;
/// every other folder there (`cropped/`, a user's `compressed/`) belongs to
/// that Edit Bench.
fn is_named_bench(index: &LibraryIndex, root: &Directory, name: &Path) -> Result<bool, String> {
    if name == Path::new("originals") {
        return Ok(false);
    }
    if root.child(Path::new("originals")).is_err() {
        return Ok(true);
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
    let scope = &scope.at(path);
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
    let loose = (dir.path == scope.root || scope.legacy.as_ref() == Some(&dir.path))
        .then_some(dir.path.as_path());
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
    let scope = &scope.at(path);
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

/// A workspace's own direct subfolders, ordered like the Edit Bench's (D66).
pub fn bench_subfolders(scope: &Scope, workbench: &Workbench) -> Result<Vec<String>, String> {
    let path = &workbench.folder.path;
    if *path == scope.root {
        return edit_bench_subfolders(scope);
    }
    edit_bench_subfolders(&Scope {
        root: path.clone(),
        legacy: None,
        ..scope.at(path)
    })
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

/// Result of staging one image into a workspace before running an edit or
/// upscale (D65, D66).
#[derive(Clone, Debug)]
pub struct StagedEdit {
    pub workbench: Workbench,
    /// Path to read as the edit input (`originals/<file>` if just moved, or
    /// `source` unchanged if already in a workspace or left in place).
    pub staged_source: PathBuf,
    /// Target stage subfolder (`<workspace>/<stage>`).
    pub stage_dir: PathBuf,
    /// Present only when the original was moved from Browse into `originals/`
    /// for this edit (used for automatic rollback on failure and `Ctrl+Z` Undo).
    pub moved: Option<Sent>,
    /// The workspace was made for this edit. Undo removes any emptied
    /// workspace by its folder, so only tests read this.
    #[cfg(test)]
    pub made_workspace: bool,
}

/// Stages `source` for an edit whose result goes to `<workspace>/<stage>/`:
/// - An image already in a workspace (or on the Edit Bench of an old Work
///   folder) stays put and the result goes beside it.
/// - Any other image moves into `originals/` of a new workspace named after
///   it (D66), keeping its tags, buckets and origin.
/// - An image that cannot move (another drive, a network or nested mount, an
///   unusual name) stays where it is and only the result goes to a new
///   workspace, so no edit that worked before is refused (D56).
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
            #[cfg(test)]
            made_workspace: false,
        });
    }
    let sent = SendBatch::new(index, tags, scope, Destination::NewPerImage)?.send_to_work(source);
    let (workbench, moved) = match sent {
        Ok(sent) => (sent.workbench.clone(), Some(sent)),
        // A refused move leaves the file in place; edit it there.
        Err(_) if source.is_file() => {
            let stem = source
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or("Image");
            (make_workspace(index, scope, stem)?, None)
        }
        Err(error) => return Err(error),
    };
    let stage_dir = ensure_stage_dir(scope, &workbench, stage).map_err(|error| {
        let stuck = moved
            .as_ref()
            .map(|sent| undo_send_to_work(index, tags, scope, sent));
        prune_workspace(scope, &workbench);
        match stuck {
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
        #[cfg(test)]
        made_workspace: true,
    })
}

/// Stages the images of one export (D66): each image already in a
/// workspace exports into it; the others move together into one new
/// workspace called `name` (numbered if taken), and one that cannot move
/// stays where it is while its copy goes there too.
pub struct BatchStager<'a> {
    index: &'a LibraryIndex,
    tags: &'a crate::tags::TagDatabase,
    scope: &'a Scope,
    name: String,
    workspace: Option<Workbench>,
}

impl<'a> BatchStager<'a> {
    pub fn new(
        index: &'a LibraryIndex,
        tags: &'a crate::tags::TagDatabase,
        scope: &'a Scope,
        name: String,
    ) -> Self {
        Self {
            index,
            tags,
            scope,
            name,
            workspace: None,
        }
    }

    /// The batch's own workspace, once one of its images needed it.
    pub fn workspace(&self) -> Option<&Workbench> {
        self.workspace.as_ref()
    }

    pub fn stage(&mut self, source: &Path, stage: &str) -> Result<StagedEdit, String> {
        let stage = stage_name(stage)?;
        if owning_bench(self.index, self.scope, source)?.is_some() {
            return stage_for_edit(self.index, self.tags, self.scope, source, stage);
        }
        // An image that failed undoes its move, which removes the batch's
        // workspace if it was the first: the next one makes it again.
        if self
            .workspace
            .as_ref()
            .is_some_and(|workspace| !workspace.folder.path.is_dir())
        {
            self.workspace = None;
        }
        let destination = match &self.workspace {
            Some(workspace) => Destination::Existing(workspace.clone()),
            None => Destination::New(self.name.clone()),
        };
        let sent =
            SendBatch::new(self.index, self.tags, self.scope, destination)?.send_to_work(source);
        #[cfg(test)]
        let made = self.workspace.is_none();
        let (workspace, moved) = match sent {
            Ok(sent) => (sent.workbench.clone(), Some(sent)),
            Err(_) if source.is_file() => match &self.workspace {
                Some(workspace) => (workspace.clone(), None),
                None => (make_workspace(self.index, self.scope, &self.name)?, None),
            },
            Err(error) => return Err(error),
        };
        self.workspace = Some(workspace.clone());
        let stage_dir = ensure_stage_dir(self.scope, &workspace, stage).map_err(|error| {
            if let Some(sent) = &moved {
                if let Err(stuck) = undo_send_to_work(self.index, self.tags, self.scope, sent) {
                    return format!(
                        "{error}. The original stays in {}: {stuck}",
                        sent.placed.display()
                    );
                }
            }
            error
        })?;
        Ok(StagedEdit {
            workbench: workspace,
            staged_source: moved
                .as_ref()
                .map_or_else(|| source.to_path_buf(), |sent| sent.placed.clone()),
            stage_dir,
            moved,
            #[cfg(test)]
            made_workspace: made,
        })
    }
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
