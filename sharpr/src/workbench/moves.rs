//! Serial Send to Work and Undo operations.
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use super::fs::{Directory, Mounts, CROSS_DRIVE};
use super::{
    ensure_child, make_workspace_dir, text, truncate, verified_workbench, Destination, Folder,
    PendingMove, Scope, Sent,
};
use crate::library_index::LibraryIndex;
use crate::model::walk::is_hidden;
use crate::model::LibraryManager;
use crate::tags::TagDatabase;

pub struct SendBatch<'a> {
    index: &'a LibraryIndex,
    tags: &'a TagDatabase,
    scope: &'a Scope,
    mounts: Mounts,
    destination: Destination,
    shared: Option<(Folder, bool, bool)>,
}

impl<'a> SendBatch<'a> {
    pub fn new(
        index: &'a LibraryIndex,
        tags: &'a TagDatabase,
        scope: &'a Scope,
        destination: Destination,
    ) -> Result<Self, String> {
        Ok(Self {
            index,
            tags,
            scope,
            mounts: Mounts::read().map_err(text)?,
            destination,
            shared: None,
        })
    }

    pub fn send_to_work(&mut self, path: &Path) -> Result<Sent, String> {
        self.send_with(path, || {})
    }

    pub(super) fn send_with(
        &mut self,
        path: &Path,
        before_move: impl FnOnce(),
    ) -> Result<Sent, String> {
        self.scope.library_root(path)?;
        let in_bench = |root: &Path| path.starts_with(root) && path.parent() != Some(root);
        if in_bench(&self.scope.root) || self.scope.legacy.as_deref().is_some_and(in_bench) {
            return Err("This image is already in a workspace on the Edit Bench".into());
        }
        let source = self
            .scope
            .directory(path.parent().ok_or("Image has no folder")?, &self.mounts)?;
        let name = Path::new(path.file_name().ok_or("Image has no filename")?);
        if is_hidden(name.as_os_str()) || !LibraryManager::is_image(path) {
            return Err("Only visible image files can go on the Edit Bench".into());
        }
        let file = source.open_file(name).map_err(text)?;
        let stamp = FileStamp::read(&file.metadata().map_err(text)?)?;
        let root = self.scope.work_root(&self.mounts, false)?;
        let (drive, mount) = match &root {
            Some(root) => (root.folder().map_err(text)?.dev, root.mount),
            None => {
                let parent = self.scope.directory(
                    self.scope.root.parent().ok_or("Work has no parent")?,
                    &self.mounts,
                )?;
                (parent.folder().map_err(text)?.dev, parent.mount)
            }
        };
        if stamp.dev != drive || source.mount != mount {
            return Err(CROSS_DRIVE.into());
        }
        let fingerprint = crate::fingerprint::hash_open_file(file).map_err(text)?;
        let root = match root {
            Some(root) => root,
            None => self
                .scope
                .work_root(&self.mounts, true)?
                .ok_or("Work folder is unavailable")?,
        };
        let (workbench_dir, made_workbench) = self.prepare_workbench(&root, path)?;
        let folder = workbench_dir.folder().map_err(text)?;
        let originals_path = workbench_dir.path.join("originals");
        self.scope.library_root(&originals_path)?;
        let (originals, made_originals) = ensure_child(&workbench_dir, Path::new("originals"))
            .map_err(|error| {
                format!(
                    "Cannot use originals/ in {}. It must be a real folder. {error}",
                    workbench_dir.path.display()
                )
            })?;
        let made_originals =
            made_originals || self.shared.as_ref().is_some_and(|(_, _, made)| *made);
        let result = (|| {
            let workbench = self
                .index
                .register_workbench(&root.path, &folder)
                .map_err(text)?;
            let (placed_name, placed) = self.destination_name(path, &originals, workbench.id)?;
            let relative = placed
                .strip_prefix(&workbench_dir.path)
                .expect("originals is inside the Workbench");
            let parent = source.path.to_str().expect("validated UTF-8 path");
            let original = path.to_str().expect("validated UTF-8 path");
            let original_folder = source.folder().map_err(text)?;
            let originals_folder = originals.folder().map_err(text)?;

            before_move();
            relocate(
                self.index,
                self.tags,
                &self.mounts,
                &source,
                name,
                &originals,
                &placed_name,
                stamp,
                &fingerprint,
                false,
                |tx| {
                    tx.execute(
                        "INSERT INTO workbench_origins
                         (workbench_id, original_path, origin_folder, original_fingerprint, relative_path)
                         VALUES (?1, ?2, ?3, ?4, ?5)",
                        rusqlite::params![workbench.id, original, parent, fingerprint, relative.to_str()],
                    )?;
                    Ok(())
                },
            )?;
            Ok(Sent {
                original: path.into(),
                placed,
                workbench,
                original_folder,
                originals: originals_folder,
                dev: stamp.dev,
                ino: stamp.ino,
                fingerprint,
                made_workbench,
                made_originals,
            })
        })();

        let per_image = matches!(self.destination, Destination::NewPerImage);
        if result.is_ok() && !per_image {
            self.shared = Some((folder, made_workbench, made_originals));
        }
        if result.is_err() && (self.shared.is_none() || per_image) {
            if made_originals {
                workbench_dir.remove_empty(&originals);
            }
            if made_workbench {
                root.remove_empty(&workbench_dir);
            }
        }
        result
    }

    fn prepare_workbench(
        &self,
        root: &Directory,
        source: &Path,
    ) -> Result<(Directory, bool), String> {
        if let Some((folder, made, _)) = &self.shared {
            self.scope.library_root(&folder.path)?;
            let relative = folder.path.strip_prefix(&root.path).map_err(text)?;
            let dir = root.below(relative).map_err(text)?;
            if dir.folder().map_err(text)? != *folder {
                return Err("The Workbench folder changed during the move".into());
            }
            return Ok((dir, *made));
        }
        match &self.destination {
            #[cfg(test)]
            Destination::EditBench => {
                root.verify(&self.mounts)?;
                Ok((root.below(Path::new("")).map_err(text)?, false))
            }
            Destination::Existing(workbench) => Ok((
                verified_workbench(self.scope, workbench, &self.mounts)?,
                false,
            )),
            Destination::New(name) => {
                root.verify(&self.mounts)?;
                make_workspace_dir(self.scope, root, name).map(|dir| (dir, true))
            }
            Destination::NewPerImage => {
                root.verify(&self.mounts)?;
                let stem = source
                    .file_stem()
                    .and_then(|stem| stem.to_str())
                    .unwrap_or("Image");
                make_workspace_dir(self.scope, root, stem).map(|dir| (dir, true))
            }
        }
    }

    fn destination_name(
        &self,
        source: &Path,
        dir: &Directory,
        id: i64,
    ) -> Result<(PathBuf, PathBuf), String> {
        let name = source
            .file_name()
            .and_then(|name| name.to_str())
            .expect("validated");
        let (stem, extension) = name.rsplit_once('.').unwrap_or((name, ""));
        let stem = truncate(stem, 180);
        for counter in 0..10_000 {
            let name = match counter {
                0 => name.into(),
                1 => format!("{stem} (copy).{extension}"),
                n => format!("{stem} (copy {n}).{extension}"),
            };
            let name = PathBuf::from(name);
            let path = dir.path.join(&name);
            self.scope.library_root(&path)?;
            match dir.entry(&name) {
                Ok(_) => continue,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.to_string()),
            }
            let relative = Path::new("originals").join(&name);
            if !self.index.retains_bucket_path(&path).map_err(text)?
                && self.tags.tags_for_path_checked(&path)?.is_empty()
                && !self
                    .index
                    .retains_workbench_origin(id, &relative)
                    .map_err(text)?
            {
                return Ok((name, path));
            }
        }
        Err("No unused filename is available in originals/".into())
    }
}

pub fn undo_send_to_work(
    index: &LibraryIndex,
    tags: &TagDatabase,
    scope: &Scope,
    sent: &Sent,
) -> Result<(), String> {
    let scope = &scope.at(&sent.workbench.folder.path);
    let mounts = Mounts::read().map_err(text)?;
    let workbench = verified_workbench(scope, &sent.workbench, &mounts)?;
    scope.library_root(&sent.placed)?;
    scope.library_root(&sent.original)?;
    let source = workbench.child(Path::new("originals")).map_err(text)?;
    let dest = scope.directory(&sent.original_folder.path, &mounts)?;
    if source.folder().map_err(text)? != sent.originals
        || dest.folder().map_err(text)? != sent.original_folder
    {
        return Err("Undo could not run because one of the folders changed".into());
    }
    let name = Path::new(sent.placed.file_name().expect("placed file has a name"));
    let old_name = Path::new(sent.original.file_name().expect("original has a name"));
    let open = source.open_file(name).map_err(text)?;
    let stamp = FileStamp::read(&open.metadata().map_err(text)?)?;
    if (stamp.dev, stamp.ino) != (sent.dev, sent.ino)
        || crate::fingerprint::hash_open_file(open).map_err(text)? != sent.fingerprint
    {
        return Err(format!(
            "Undo stopped because {} has changed",
            sent.placed.display()
        ));
    }
    let relative = sent
        .placed
        .strip_prefix(&workbench.path)
        .expect("placed in Workbench");
    relocate(
        index,
        tags,
        &mounts,
        &source,
        name,
        &dest,
        old_name,
        stamp,
        &sent.fingerprint,
        true,
        |tx| {
            let removed = tx.execute(
                "DELETE FROM workbench_origins WHERE workbench_id = ?1 AND relative_path = ?2
             AND original_path = ?3 AND original_fingerprint = ?4 AND status = 'in_work'",
                rusqlite::params![
                    sent.workbench.id,
                    relative.to_str(),
                    sent.original.to_str(),
                    sent.fingerprint
                ],
            )?;
            if removed != 1 {
                return Err(rusqlite::Error::QueryReturnedNoRows);
            }
            Ok(())
        },
    )?;
    if sent.made_originals {
        workbench.remove_empty(&source);
    }
    if sent.made_workbench {
        // Stage folders an Undo emptied go with it (D66).
        super::prune_workspace(scope, &sent.workbench);
    }
    Ok(())
}

/// Record of returning a staged original from the Edit Bench back to its
/// recorded source folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReturnedOriginal {
    pub from: PathBuf,
    pub to: PathBuf,
}

/// Moves a staged original from `<workbench>/<relative_path>` (typically
/// `originals/<file>`) back to its recorded `original_path` if that slot is
/// free, carrying tags, buckets, and fingerprints, and removes its
/// `workbench_origins` row.
pub fn return_original_from_bench(
    index: &LibraryIndex,
    tags: &TagDatabase,
    scope: &Scope,
    workbench: &crate::workbench::Workbench,
    bench_original_path: &Path,
) -> Result<ReturnedOriginal, String> {
    return_original(index, tags, scope, workbench, bench_original_path, None)
}

/// For Put back, `parked` is whether the bench keeps its record of where the
/// original lives, so edits left on it can follow it home by name. Nobody
/// looks at each picture then, so only the untouched original is moved.
fn return_original(
    index: &LibraryIndex,
    tags: &TagDatabase,
    scope: &Scope,
    workbench: &crate::workbench::Workbench,
    bench_original_path: &Path,
    parked: Option<bool>,
) -> Result<ReturnedOriginal, String> {
    let scope = &scope.at(&workbench.folder.path);
    let mounts = Mounts::read().map_err(text)?;
    let wb_dir = verified_workbench(scope, workbench, &mounts)?;
    let relative = bench_original_path
        .strip_prefix(&workbench.folder.path)
        .map_err(|_| "Original is not inside this Edit Bench".to_string())?;
    let origins = index.workbench_origins(workbench.id).map_err(text)?;
    let origin = origins
        .into_iter()
        .find(|o| o.relative_path == relative)
        .ok_or_else(|| "This image has no recorded source folder to return to".to_string())?;
    scope.library_root(bench_original_path)?;
    scope.library_root(&origin.original_path)?;
    let src_parent = bench_original_path
        .parent()
        .ok_or("Staged original has no folder")?;
    let src_dir = scope.directory(src_parent, &mounts)?;
    let dest_dir = scope.directory(&origin.origin_folder, &mounts)?;
    let src_name = Path::new(
        bench_original_path
            .file_name()
            .ok_or("Staged original has no filename")?,
    );
    let dest_name = Path::new(
        origin
            .original_path
            .file_name()
            .ok_or("Recorded original has no filename")?,
    );
    let open = src_dir.open_file(src_name).map_err(text)?;
    let stamp = FileStamp::read(&open.metadata().map_err(text)?)?;
    if stamp.dev != dest_dir.folder().map_err(text)?.dev || src_dir.mount != dest_dir.mount {
        return Err(CROSS_DRIVE.into());
    }
    let fingerprint = crate::fingerprint::hash_open_file(open).map_err(text)?;
    if parked.is_some() && fingerprint != origin.original_fingerprint {
        return Err("It was changed on the Edit Bench, so it isn't the original any more".into());
    }
    match dest_dir.entry(dest_name) {
        Ok(_) => {
            return Err(format!(
                "Cannot return original because {} already exists",
                origin.original_path.display()
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.to_string()),
    }
    relocate(
        index,
        tags,
        &mounts,
        &src_dir,
        src_name,
        &dest_dir,
        dest_name,
        stamp,
        &fingerprint,
        true,
        |tx| {
            if parked == Some(true) {
                return Ok(());
            }
            tx.execute(
                "DELETE FROM workbench_origins WHERE workbench_id = ?1 AND relative_path = ?2",
                rusqlite::params![workbench.id, relative.to_str()],
            )?;
            Ok(())
        },
    )?;
    if let Ok(originals_dir) = wb_dir.child(Path::new("originals")) {
        wb_dir.remove_empty(&originals_dir);
    }
    super::prune_workspace(scope, workbench);
    Ok(ReturnedOriginal {
        from: bench_original_path.to_path_buf(),
        to: origin.original_path,
    })
}

/// An original still on the Edit Bench although no edit of it has gone home.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParkedOriginal {
    pub workbench: super::Workbench,
    pub path: PathBuf,
    pub home: PathBuf,
}

/// The originals that can simply go back: their place at home is free and no
/// edit has taken it over, under any name.
pub fn parked_originals(
    index: &LibraryIndex,
    scope: &Scope,
) -> Result<Vec<ParkedOriginal>, String> {
    let mounts = Mounts::read().map_err(text)?;
    let mut parked = Vec::new();
    for workbench in index.available_workbenches().map_err(text)? {
        let links = index
            .workbench_links_for_workbench(workbench.id)
            .map_err(text)?;
        for origin in index.workbench_origins(workbench.id).map_err(text)? {
            let path = workbench.folder.path.join(&origin.relative_path);
            let home = origin.original_path;
            let replaced = origin.status == "retired"
                || links
                    .iter()
                    .any(|link| link.original_path == home || link.original_path == path);
            if replaced
                || !path.is_file()
                || home.symlink_metadata().is_ok()
                || scope.library_root(&path).is_err()
                || scope.library_root(&home).is_err()
                || scope.directory(&origin.origin_folder, &mounts).is_err()
            {
                continue;
            }
            parked.push(ParkedOriginal {
                workbench: workbench.clone(),
                path,
                home,
            });
        }
    }
    Ok(parked)
}

/// Moves one parked original home, checked again first. Edits made from it
/// stay on the bench.
pub fn bring_home(
    index: &LibraryIndex,
    tags: &TagDatabase,
    scope: &Scope,
    parked: &ParkedOriginal,
) -> Result<ReturnedOriginal, String> {
    if !parked_originals(index, scope)?.contains(parked) {
        return Err("It has changed since it was found, so it was left where it is".into());
    }
    let keep = holds_other_files(&parked.workbench.folder.path, &parked.path, 0);
    return_original(
        index,
        tags,
        scope,
        &parked.workbench,
        &parked.path,
        Some(keep),
    )
}

fn holds_other_files(folder: &Path, except: &Path, depth: usize) -> bool {
    // Unreadable or very deep: assume there is something.
    let Ok(entries) = std::fs::read_dir(folder) else {
        return true;
    };
    depth > 32
        || entries.flatten().any(|entry| {
            let path = entry.path();
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => holds_other_files(&path, except, depth + 1),
                _ => path != except,
            }
        })
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct FileStamp {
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

// A staged receipt survives even a process kill during the filesystem /
// legacy tags / index handoff. As with Rename, the index changes are atomic,
// and a failed commit restores the bytes and then reverses the tags.
#[allow(clippy::too_many_arguments)]
fn relocate(
    index: &LibraryIndex,
    tags: &TagDatabase,
    mounts: &Mounts,
    source: &Directory,
    name: &Path,
    dest: &Directory,
    new_name: &Path,
    stamp: FileStamp,
    fingerprint: &str,
    undo: bool,
    prepare: impl FnOnce(&rusqlite::Transaction<'_>) -> rusqlite::Result<()>,
) -> Result<(), String> {
    let from = source.path.join(name);
    let to = dest.path.join(new_name);
    source.verify(mounts)?;
    dest.verify(mounts)?;
    if !stamp.matches(source, name) {
        return Err(format!(
            "Image changed before it could be moved: {}",
            from.display()
        ));
    }
    index
        .stage_workbench_move(&PendingMove {
            from: from.clone(),
            to: to.clone(),
            dev: stamp.dev,
            ino: stamp.ino,
            fingerprint: fingerprint.into(),
        })
        .map_err(text)?;

    let restore = || {
        let actual = dest.current_path().join(new_name);
        if !stamp.matches(dest, new_name) {
            return Err(format!(
                "The file at {} changed before it could be restored",
                actual.display()
            ));
        }
        dest.rename(new_name, source, name).map_err(|error| {
            format!(
                "The file is at {}. Restoring its old path failed: {error}",
                actual.display()
            )
        })?;
        source.sync().and_then(|()| dest.sync()).map_err(text)
    };
    let result = index.relocate_file_with(
        &from,
        &to,
        tags,
        |tx| {
            prepare(tx)?;
            tx.execute(
                "DELETE FROM workbench_pending_moves WHERE from_path = ?1",
                [from.to_str()],
            )?;
            Ok(())
        },
        || {
            source.verify(mounts)?;
            dest.verify(mounts)?;
            if !stamp.matches(source, name) {
                return Err(format!(
                    "Image changed before it could be moved: {}",
                    from.display()
                ));
            }
            source
                .rename(name, dest, new_name)
                .map_err(|error| match error.raw_os_error() {
                    Some(libc::EXDEV) if !undo => CROSS_DRIVE.into(),
                    Some(libc::EEXIST) => format!("A file already exists at {}", to.display()),
                    _ => format!("Could not move {}: {error}", from.display()),
                })?;
            let verified = stamp.matches(dest, new_name);
            let recover = |error: String| match restore() {
                Ok(()) => Err(error),
                Err(restore) => Err(format!("{error}. {restore}")),
            };
            if !verified {
                return recover(format!(
                    "The image changed during the move to {}",
                    to.display()
                ));
            }
            if let Err(error) = source
                .verify(mounts)
                .and_then(|()| dest.verify(mounts))
                .and_then(|()| source.sync().and_then(|()| dest.sync()).map_err(text))
            {
                return recover(error);
            }
            Ok(())
        },
        restore,
    );
    if result.is_err()
        && stamp.matches(source, name)
        && !stamp.matches(dest, new_name)
        && tags
            .tags_for_path_checked(&to)
            .is_ok_and(|tags| tags.is_empty())
    {
        if let Err(error) = index.clear_workbench_move(&from) {
            crate::bench_warn!(
                "workbench.move.receipt",
                serde_json::json!({"error": error.to_string()})
            );
        }
    }
    result
}

pub fn interrupted_moves(
    index: &LibraryIndex,
    scope: &Scope,
    tags: Option<&TagDatabase>,
) -> Result<Vec<String>, String> {
    let pending = index.pending_workbench_moves().map_err(text)?;
    if pending.is_empty() {
        return Ok(Vec::new());
    }
    let mounts = Mounts::read().map_err(text)?;
    let mut messages = Vec::new();
    for pending in pending {
        let matches = |path: &Path| {
            let Some((parent, name)) = path.parent().zip(path.file_name()) else {
                return false;
            };
            if scope.library_root(path).is_err() {
                return false;
            }
            scope
                .directory(parent, &mounts)
                .ok()
                .and_then(|directory| directory.entry(Path::new(name)).ok())
                .is_some_and(|meta| {
                    meta.is_file() && (meta.dev(), meta.ino()) == (pending.dev, pending.ino)
                })
        };
        if matches(&pending.to) {
            messages.push(format!(
                "An interrupted Workbench move left an image at {}",
                pending.to.display()
            ));
        } else if matches(&pending.from) {
            let target_has_no_tags = tags.is_some_and(|tags| {
                tags.tags_for_path_checked(&pending.to)
                    .is_ok_and(|tags| tags.is_empty())
            });
            if target_has_no_tags {
                index.clear_workbench_move(&pending.from).map_err(text)?;
            } else {
                messages.push(format!(
                    "An interrupted Workbench move needs checking. The image is at {}",
                    pending.from.display()
                ));
            }
        } else {
            messages.push(format!(
                "An interrupted Workbench move needs checking. It targeted {}",
                pending.to.display()
            ));
        }
    }
    Ok(messages)
}
