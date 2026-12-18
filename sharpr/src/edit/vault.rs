//! `Pictures/Sharpr Originals`: the kept originals, and the one operation that
//! replaces a picture in place.
//!
//! Each edited picture has a folder here with its untouched original, the
//! state before the last save, and `record.json`. The record is the truth, not
//! the database: it is flushed to disk before and after the swap, so after a
//! power cut [`Vault::recover`] decides from the actual files what happened.
//!
//! Another program can write to a picture at any moment and no lock prevents
//! that. So a save swaps names in one step, then looks at what it displaced.
//! Anything unexpected is kept and reported, never overwritten or put back.

use std::collections::HashMap;
use std::fs::{File, Metadata};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::format;
use super::recipe::Recipe;
use crate::fingerprint::{file_stamp, hash_open_file};
use crate::workbench::fs::{Directory, Mounts};

pub const FOLDER: &str = "Sharpr Originals";
const RECORD: &str = "record.json";
const README: &str = "README.txt";
const README_TEXT: &str = "Sharpr keeps the original of every picture you edit here.\n\n\
Each folder belongs to one picture. \"original\" is the picture exactly as it was\n\
before the first edit, and record.json says where the picture lives.\n\n\
Sharpr never empties this folder. If you delete a folder here, the picture\n\
itself stays as it is, but its original can no longer be restored.\n";

/// A file kept in a picture's folder here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Kept {
    pub file: String,
    pub hash: String,
}

/// One state of a picture: its exact bytes, and how they were made.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub hash: String,
    /// What the recipe is replayed from.
    pub base: Kept,
    pub recipe: Recipe,
}

impl State {
    fn untouched(kept: &Kept) -> Self {
        Self {
            hash: kept.hash.clone(),
            base: kept.clone(),
            recipe: Recipe::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Previous {
    pub state: State,
    pub kept: Kept,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Pending {
    /// In the picture's own folder: the new file before the swap, the
    /// displaced one after it.
    temp: String,
    next: State,
}

/// A change of content the library index still has to learn about.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    pub from: String,
    pub to: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Record {
    v: u32,
    pub id: String,
    pub path: PathBuf,
    pub original: Kept,
    pub head: State,
    pub previous: Option<Previous>,
    /// Counts completed saves, so an old Undo can't reverse a later save.
    pub generation: u64,
    /// The newest modification time this picture has had, in nanoseconds.
    modified: i64,
    pending: Option<Pending>,
    #[serde(default)]
    pub changes: Vec<Change>,
}

impl Record {
    pub fn is_original(&self) -> bool {
        self.head.hash == self.original.hash
    }

    fn kept(&self, hash: &str) -> Option<&Kept> {
        [
            Some(&self.original),
            Some(&self.head.base),
            self.previous.as_ref().map(|p| &p.kept),
            self.previous.as_ref().map(|p| &p.state.base),
        ]
        .into_iter()
        .flatten()
        .find(|kept| kept.hash == hash)
    }
}

#[derive(Debug, PartialEq)]
pub enum SaveError {
    /// The picture isn't what the edit was made from; nothing was written.
    Changed,
    /// The result would be the same picture.
    Unchanged,
    Failed(String),
    #[cfg(test)]
    PowerCut,
}

impl std::fmt::Display for SaveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Changed => write!(
                f,
                "This picture was changed by something else while you were editing. Nothing was saved."
            ),
            Self::Unchanged => write!(f, "Nothing to save"),
            Self::Failed(message) => write!(f, "{message}"),
            #[cfg(test)]
            Self::PowerCut => write!(f, "power cut"),
        }
    }
}

impl From<String> for SaveError {
    fn from(message: String) -> Self {
        Self::Failed(message)
    }
}

impl From<std::io::Error> for SaveError {
    fn from(error: std::io::Error) -> Self {
        Self::Failed(match error.raw_os_error() {
            Some(libc::ENOSPC | libc::EDQUOT) => "The drive is full".into(),
            _ => error.to_string(),
        })
    }
}

type Result<T, E = SaveError> = std::result::Result<T, E>;

#[derive(Clone, Debug)]
pub struct Saved {
    pub record: Record,
    /// Something the user should know although the save went through.
    pub notice: Option<String>,
}

/// A picture opened for editing.
#[derive(Clone, Debug)]
pub struct Opened {
    /// The exact content on disk; a save refuses anything else.
    pub hash: String,
    /// The file the recipe applies to: the kept one, or the picture itself.
    pub base: PathBuf,
    pub recipe: Recipe,
    pub record: Option<Record>,
    /// The picture changed outside Sharpr since the last save here.
    pub changed_outside: bool,
    /// Why this picture can't be saved in place, if so.
    pub refusal: Option<String>,
}

pub struct Vault {
    root: PathBuf,
    records: Mutex<Option<HashMap<String, Record>>>,
}

/// The picture's own folder and file, checked to be safe to replace.
struct Live {
    dir: Directory,
    name: PathBuf,
    meta: Metadata,
    bytes: Vec<u8>,
    hash: String,
}

fn hash_bytes(bytes: &[u8]) -> String {
    format!("{:032x}", twox_hash::XxHash3_128::oneshot(bytes))
}

fn hash_in(dir: &Directory, name: &Path) -> std::io::Result<Option<String>> {
    match dir.open_file(name) {
        Ok(file) if file.metadata()?.is_file() => hash_open_file(file).map(Some),
        Ok(_) => Err(std::io::Error::other("not an ordinary file")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Opens a folder for pinned work. The way to it may contain links; the
/// picture itself may not be one.
fn open_dir(path: &Path, mounts: &Mounts) -> Result<Directory> {
    let real = path.canonicalize()?;
    Directory::absolute(&real, mounts)
        .map_err(|e| SaveError::Failed(format!("Sharpr can't safely save in this folder: {e}")))
}

fn open_live(path: &Path, mounts: &Mounts) -> Result<Live> {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(SaveError::Failed("This isn't a picture file".into()));
    };
    if path.to_str().is_none() {
        return Err(SaveError::Failed(
            "The file name has characters Sharpr can't record safely. Save a copy instead.".into(),
        ));
    }
    let dir = open_dir(parent, mounts)?;
    let name = PathBuf::from(name);
    if path.components().any(|c| c.as_os_str() == FOLDER) {
        return Err(SaveError::Failed(
            "This is a kept original. Edit the picture itself instead.".into(),
        ));
    }
    let refuse = |why: &str| Err(SaveError::Failed(format!("{why} Save a copy instead.")));
    if dir.entry(&name)?.file_type().is_symlink() {
        return refuse("This is a link to a picture somewhere else.");
    }
    let mut file = dir.open_file(&name)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return refuse("This isn't an ordinary file.");
    }
    if meta.nlink() > 1 {
        return refuse("This file also exists under another name (a hard link).");
    }
    // SAFETY: plain call without arguments.
    if meta.uid() != unsafe { libc::geteuid() } || meta.permissions().mode() & 0o200 == 0 {
        return refuse("This file is read-only.");
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.read_to_end(&mut bytes)?;
    if file_stamp(&file.metadata()?) != file_stamp(&meta) {
        return Err(SaveError::Changed);
    }
    Ok(Live {
        hash: hash_bytes(&bytes),
        dir,
        name,
        meta,
        bytes,
    })
}

/// Writes a new file, flushes it and reads it back.
fn write_verified(dir: &Directory, name: &Path, bytes: &[u8], like: Option<&Live>) -> Result<()> {
    let mut file = dir.create_file_exclusive(name)?;
    file.write_all(bytes)?;
    if let Some(live) = like {
        file.set_permissions(live.meta.permissions())?;
        copy_attributes(&live.dir.open_file(&live.name)?, &file);
    }
    file.sync_all()?;
    if hash_in(dir, name)?.as_deref() != Some(&hash_bytes(bytes)) {
        return Err(SaveError::Failed(
            "The drive didn't store the file correctly. Nothing was changed.".into(),
        ));
    }
    Ok(())
}

/// Carries over the user's own extended attributes (ratings and tags from
/// file managers). They are extras: a failure doesn't stop a save.
fn copy_attributes(from: &File, to: &File) {
    let (from, to) = (from.as_raw_fd(), to.as_raw_fd());
    let mut names = vec![0u8; 65536];
    // SAFETY: the buffers are valid for the lengths given, and the names are
    // NUL-terminated by the kernel.
    unsafe {
        let length = libc::flistxattr(from, names.as_mut_ptr().cast(), names.len());
        names.truncate(length.max(0) as usize);
        for name in names.split_inclusive(|b| *b == 0) {
            if !name.starts_with(b"user.") {
                continue;
            }
            let mut value = vec![0u8; 65536];
            let length = libc::fgetxattr(
                from,
                name.as_ptr().cast(),
                value.as_mut_ptr().cast(),
                value.len(),
            );
            if length >= 0 {
                libc::fsetxattr(
                    to,
                    name.as_ptr().cast(),
                    value.as_ptr().cast(),
                    length as usize,
                    0,
                );
            }
        }
    }
}

fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .unwrap_or("img")
        .to_lowercase()
}

impl Vault {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            records: Mutex::new(None),
        }
    }

    /// In the user's Pictures folder, or `None` without one.
    pub fn default_root() -> Option<PathBuf> {
        dirs::picture_dir().map(|p| p.join(FOLDER))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn records(&self) -> std::sync::MutexGuard<'_, Option<HashMap<String, Record>>> {
        let mut records = self.records.lock().unwrap_or_else(|e| e.into_inner());
        records.get_or_insert_with(|| {
            let mut found = HashMap::new();
            for entry in std::fs::read_dir(&self.root)
                .into_iter()
                .flatten()
                .flatten()
            {
                let Ok(text) = std::fs::read(entry.path().join(RECORD)) else {
                    continue;
                };
                let name = entry.file_name();
                match serde_json::from_slice::<Record>(&text) {
                    // The folder name is how files are found, so it must agree.
                    Ok(record) if record.v == 1 && name.to_str() == Some(&record.id) => {
                        found.insert(record.id.clone(), record);
                    }
                    _ => eprintln!("[edit] unreadable record in {}", entry.path().display()),
                }
            }
            found
        });
        records
    }

    /// Every record, for the index to catch up on.
    pub fn all(&self) -> Vec<Record> {
        self.records()
            .iter()
            .flat_map(|r| r.values().cloned())
            .collect()
    }

    /// The record of the picture at `path` with this content. A record
    /// follows its picture when it was moved or renamed. The flag is true
    /// when the picture was changed outside Sharpr since the last save.
    fn find(records: &HashMap<String, Record>, path: &Path, hash: &str) -> Option<(Record, bool)> {
        let same = |r: &&Record| r.head.hash == hash;
        if let Some(record) = records.values().filter(same).find(|r| r.path == path) {
            return Some((record.clone(), false));
        }
        if let Some(record) = records.values().filter(same).find(|r| !r.path.exists()) {
            let mut record = record.clone();
            record.path = path.into();
            return Some((record, false));
        }
        // The newest record of this place, when its picture isn't elsewhere.
        records
            .values()
            .filter(|r| r.path == path)
            .max_by_key(|r| r.modified)
            .map(|record| (record.clone(), true))
    }

    /// Reads a picture for Edit mode. Writes nothing.
    pub fn open(&self, path: &Path) -> Result<Opened> {
        let mounts = Mounts::read()?;
        let (hash, refusal) = match open_live(path, &mounts) {
            Ok(live) => (live.hash, format::inspect(&live.bytes).err()),
            Err(SaveError::Failed(why)) => (crate::fingerprint::hash_file(path)?, Some(why)),
            Err(other) => return Err(other),
        };
        let found = Self::find(self.records().as_ref().unwrap(), path, &hash);
        let changed_outside = found.as_ref().is_some_and(|(_, changed)| *changed);
        let record = found.map(|(record, _)| record);
        let from_base = record
            .as_ref()
            .filter(|_| !changed_outside)
            .map(|r| (self.file(r, &r.head.base), r.head.recipe.clone()))
            .filter(|(base, _)| base.is_file());
        let (base, recipe) = from_base.unwrap_or_else(|| (path.into(), Recipe::default()));
        Ok(Opened {
            hash,
            base,
            recipe,
            record,
            changed_outside,
            refusal,
        })
    }

    pub fn file(&self, record: &Record, kept: &Kept) -> PathBuf {
        self.root.join(&record.id).join(&kept.file)
    }

    fn open_folder(&self, id: &str, mounts: &Mounts) -> Result<Directory> {
        Ok(open_dir(&self.root, mounts)?.child(Path::new(id))?)
    }

    fn read_kept(&self, folder: &Directory, kept: &Kept) -> Result<Vec<u8>> {
        let mut bytes = Vec::new();
        folder
            .open_file(Path::new(&kept.file))
            .and_then(|mut f| f.read_to_end(&mut bytes))
            .map_err(|_| SaveError::Failed("The kept original is missing".into()))?;
        if hash_bytes(&bytes) != kept.hash {
            return Err(SaveError::Failed(
                "The kept original was changed or damaged, so it wasn't used".into(),
            ));
        }
        Ok(bytes)
    }

    fn write_record(
        folder: &Directory,
        records: &mut HashMap<String, Record>,
        record: &Record,
    ) -> Result<()> {
        let text = serde_json::to_vec_pretty(record).map_err(|e| e.to_string())?;
        let temp = folder.pinned().join("record.json.new");
        let mut file = File::create(&temp)?;
        file.write_all(&text)?;
        file.sync_all()?;
        std::fs::rename(&temp, folder.pinned().join(RECORD))?;
        folder.sync()?;
        records.insert(record.id.clone(), record.clone());
        Ok(())
    }

    /// Makes the folder for a picture's first edit and keeps its original.
    fn keep_original(
        &self,
        path: &Path,
        live: &Live,
        mounts: &Mounts,
    ) -> Result<(Directory, Record)> {
        if !self.root.is_dir() {
            std::fs::create_dir_all(&self.root)?;
            if let Some(parent) = self.root.parent() {
                File::open(parent)?.sync_all()?;
            }
        }
        let root = open_dir(&self.root, mounts)?;
        if root.entry(Path::new(README)).is_err() {
            let mut readme = root.create_file_exclusive(Path::new(README))?;
            readme.write_all(README_TEXT.as_bytes())?;
        }
        let stem: String = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("picture")
            .trim_start_matches('.')
            .chars()
            .take(60)
            .collect();
        let now = std::time::SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let unique = hash_bytes(format!("{}\0{now}\0{}", path.display(), live.hash).as_bytes());
        let id = format!("{stem}-{}", &unique[..8]);
        root.mkdir(Path::new(&id))?;
        let folder = root.child(Path::new(&id))?;
        let original = Kept {
            file: format!("original.{}", extension(path)),
            hash: live.hash.clone(),
        };
        let kept = write_verified(&folder, Path::new(&original.file), &live.bytes, None);
        if let Err(error) = kept
            .and_then(|()| Ok(folder.sync()?))
            .and_then(|()| Ok(root.sync()?))
        {
            let _ = folder.unlink(Path::new(&original.file));
            root.remove_empty(&folder);
            return Err(error);
        }
        let record = Record {
            v: 1,
            id,
            path: path.into(),
            head: State::untouched(&original),
            original,
            previous: None,
            generation: 0,
            modified: file_stamp(&live.meta).1,
            pending: None,
            changes: Vec::new(),
        };
        Ok((folder, record))
    }

    /// The record to save onto, with everything the save needs already kept.
    fn prepare(
        &self,
        records: &HashMap<String, Record>,
        path: &Path,
        live: &Live,
        mounts: &Mounts,
    ) -> Result<(Directory, Record)> {
        let Some((mut record, changed)) = Self::find(records, path, &live.hash) else {
            return self.keep_original(path, live, mounts);
        };
        let folder = self.open_folder(&record.id, mounts)?;
        if changed {
            // Someone else's work is never reproducible from a recipe, so it
            // is kept for good and edits continue from it.
            let kept = match record.kept(&live.hash) {
                Some(kept) => kept.clone(),
                None => {
                    let kept = Kept {
                        file: format!("base-{}.{}", &live.hash[..8], extension(path)),
                        hash: live.hash.clone(),
                    };
                    let name = Path::new(&kept.file);
                    if hash_in(&folder, name)?.as_deref() != Some(&kept.hash) {
                        let _ = folder.unlink(name);
                        write_verified(&folder, name, &live.bytes, None)?;
                        folder.sync()?;
                    }
                    kept
                }
            };
            record.head = State::untouched(&kept);
            record.modified = record.modified.max(file_stamp(&live.meta).1);
        }
        Ok((folder, record))
    }

    /// Saves `recipe` over the picture, keeping its original. `expected` is
    /// the content the edit was made from ([`Opened::hash`]).
    pub fn save(&self, path: &Path, expected: &str, recipe: &Recipe) -> Result<Saved> {
        let mounts = Mounts::read()?;
        let mut guard = self.records();
        let records = guard.as_mut().unwrap();
        self.settle(records, path, &mounts)?;
        let live = open_live(path, &mounts)?;
        if live.hash != expected {
            return Err(SaveError::Changed);
        }
        // Make the whole new picture before touching any file.
        let known = Self::find(records, path, &live.hash).filter(|(_, changed)| !changed);
        let base = match &known {
            Some((record, _)) if record.head.base.hash != live.hash => {
                self.read_kept(&self.open_folder(&record.id, &mounts)?, &record.head.base)?
            }
            _ => live.bytes.clone(),
        };
        let bytes = if recipe.is_identity() {
            base
        } else {
            let edited = recipe.render(&format::decode(&base)?)?;
            format::encode(&base, &edited)?
        };
        let hash = hash_bytes(&bytes);
        if hash == live.hash {
            return Err(SaveError::Unchanged);
        }
        let (folder, record) = self.prepare(records, path, &live, &mounts)?;
        let next = State {
            hash,
            base: record.head.base.clone(),
            recipe: recipe.clone(),
        };
        self.publish(records, &folder, record, &live, next, &bytes)
    }

    /// Puts the untouched original back. What was there stays undoable.
    pub fn restore(&self, path: &Path, expected: &str) -> Result<Saved> {
        self.put_back(path, expected, |record| {
            Ok((State::untouched(&record.original), record.original.clone()))
        })
    }

    /// Reverses the last save, only while it still is the last.
    pub fn undo(&self, path: &Path, expected: &str, generation: u64) -> Result<Saved> {
        self.put_back(path, expected, |record| {
            if record.generation != generation {
                return Err(SaveError::Changed);
            }
            let previous = record
                .previous
                .clone()
                .ok_or_else(|| SaveError::Failed("There is nothing to undo".into()))?;
            Ok((previous.state, previous.kept))
        })
    }

    fn put_back(
        &self,
        path: &Path,
        expected: &str,
        choose: impl FnOnce(&Record) -> Result<(State, Kept)>,
    ) -> Result<Saved> {
        let mounts = Mounts::read()?;
        let mut guard = self.records();
        let records = guard.as_mut().unwrap();
        self.settle(records, path, &mounts)?;
        let live = open_live(path, &mounts)?;
        if live.hash != expected {
            return Err(SaveError::Changed);
        }
        let (known, _) = Self::find(records, path, &live.hash)
            .ok_or_else(|| SaveError::Failed("No original is kept for this picture".into()))?;
        let (next, kept) = choose(&known)?;
        if next.hash == live.hash {
            return Err(SaveError::Unchanged);
        }
        let bytes = self.read_kept(&self.open_folder(&known.id, &mounts)?, &kept)?;
        let (folder, record) = self.prepare(records, path, &live, &mounts)?;
        self.publish(records, &folder, record, &live, next, &bytes)
    }

    /// The swap. Everything before `exchange` leaves the picture alone.
    fn publish(
        &self,
        records: &mut HashMap<String, Record>,
        folder: &Directory,
        mut record: Record,
        live: &Live,
        next: State,
        bytes: &[u8],
    ) -> Result<Saved> {
        cut()?;
        let temp = format!(
            ".sharpr-{}-{}.tmp",
            &hash_bytes(record.id.as_bytes())[..8],
            record.generation + 1
        );
        record.pending = Some(Pending {
            temp: temp.clone(),
            next,
        });
        Self::write_record(folder, records, &record)?;
        let temp = Path::new(&temp);
        let attempt = (|| {
            cut()?;
            write_verified(&live.dir, temp, bytes, Some(live))?;
            // Later than any time this picture ever had, so nothing that
            // remembers it by time shows old pixels. Only just later, so it
            // keeps its place among pictures sorted by date.
            let modified = record.modified.max(file_stamp(&live.meta).1) + 1_000_000_000;
            let file = live.dir.open_file(temp)?;
            file.set_modified(UNIX_EPOCH + Duration::from_nanos(modified.max(0) as u64))?;
            file.sync_all()?;
            live.dir.sync()?;
            record.modified = modified;
            cut()?;
            live.dir.verify(&Mounts::read()?)?;
            let now = live.dir.entry(&live.name)?;
            if file_stamp(&now) != file_stamp(&live.meta) || now.ino() != live.meta.ino() {
                return Err(SaveError::Changed);
            }
            // The one moment no check can cover.
            cut()?;
            live.dir
                .exchange(temp, &live.name)
                .map_err(|e| match e.raw_os_error() {
                    Some(libc::EINVAL | libc::ENOSYS | libc::EOPNOTSUPP) => SaveError::Failed(
                        "This drive can't replace a picture safely. Save a copy instead.".into(),
                    ),
                    _ => e.into(),
                })?;
            cut()?;
            live.dir.sync()?;
            cut()
        })();
        #[cfg(test)]
        if attempt == Err(SaveError::PowerCut) {
            return Err(SaveError::PowerCut);
        }
        // Success or not, what happened is read from the files themselves.
        let wanted = record.pending.as_ref().map(|p| p.next.hash.clone());
        let settled = Self::finish(records, folder, record, &live.dir, &live.name);
        match (attempt, settled) {
            (_, Ok(saved)) if Some(&saved.record.head.hash) == wanted.as_ref() => Ok(saved),
            (Err(error), _) => Err(error),
            (Ok(()), Err(error)) => Err(error),
            (Ok(()), Ok(saved)) => Err(SaveError::Failed(
                saved
                    .notice
                    .unwrap_or_else(|| "The save didn't complete".into()),
            )),
        }
    }

    /// Completes or cancels a pending save from what is on disk. Safe to
    /// repeat after being cut off at any point.
    fn finish(
        records: &mut HashMap<String, Record>,
        folder: &Directory,
        mut record: Record,
        dir: &Directory,
        name: &Path,
    ) -> Result<Saved> {
        let Some(pending) = record.pending.clone() else {
            return Ok(Saved {
                record,
                notice: None,
            });
        };
        let temp = Path::new(&pending.temp);
        let here = hash_in(dir, name)?;
        let displaced = hash_in(dir, temp)?;
        let new = pending.next.hash.as_str();
        let old = record.head.hash.clone();
        let generation = record.generation + 1;
        let ext = extension(&record.path);
        // Where a displaced picture goes; the names survive a second run.
        let undo = format!("previous-{generation}.{ext}");
        let found = format!("found-{generation}.{ext}");

        let swapped = match (here.as_deref(), displaced.as_deref()) {
            (Some(here), _) if here == new => true,
            (_, Some(displaced)) if displaced == old && here.as_deref() != Some(&old) => true,
            _ => false,
        };
        let mut notice = None;
        if !swapped {
            match displaced.as_deref() {
                // Ours, finished or not: the picture never changed hands.
                Some(hash) if hash == new || here.as_deref() == Some(&old) => dir.unlink(temp)?,
                // Can't tell whose it is, so it is kept.
                Some(hash) => {
                    let kept = Kept {
                        file: found,
                        hash: hash.into(),
                    };
                    stash(dir, temp, folder, &kept)?;
                    notice = Some(format!(
                        "A save of {} was interrupted. An unknown version was kept in {FOLDER}.",
                        name.display()
                    ));
                }
                None => {}
            }
            record.pending = None;
            Self::write_record(folder, records, &record)?;
            return Ok(Saved { record, notice });
        }

        let outgoing = record.previous.take();
        let displaced = match displaced {
            Some(hash) => Some(hash),
            // Already put away before the interruption.
            None => match hash_in(folder, Path::new(&found))? {
                Some(hash) => Some(hash),
                None => Some(old.clone()),
            },
        };
        if let Some(hash) = displaced {
            let existing = record.kept(&hash).cloned();
            let kept = match existing {
                Some(kept) if hash_in(folder, Path::new(&kept.file))?.as_deref() == Some(&hash) => {
                    if dir.entry(temp).is_ok() {
                        dir.unlink(temp)?;
                    }
                    Some(kept)
                }
                _ => {
                    let kept = Kept {
                        file: if hash == old { undo } else { found },
                        hash: hash.clone(),
                    };
                    if dir.entry(temp).is_ok() {
                        stash(dir, temp, folder, &kept)?;
                    }
                    (hash_in(folder, Path::new(&kept.file))?.as_deref() == Some(&hash))
                        .then_some(kept)
                }
            };
            cut()?;
            record.previous = kept.map(|kept| Previous {
                state: if hash == old {
                    record.head.clone()
                } else {
                    notice = Some(
                        "Something else changed this picture during the save. \
                         That version was kept, and Undo brings it back."
                            .into(),
                    );
                    State::untouched(&kept)
                },
                kept,
            });
        }
        // The index knew the picture by its old content.
        record.changes.push(Change {
            from: old,
            to: pending.next.hash.clone(),
        });
        record.head = pending.next;
        record.generation = generation;
        record.pending = None;
        Self::write_record(folder, records, &record)?;
        cut()?;
        // Only the last state before a save stays, and only files Sharpr can
        // make again from the base are ever removed.
        if let Some(outgoing) = outgoing {
            let file = outgoing.kept.file;
            if file.starts_with("previous-") && record.kept(&outgoing.kept.hash).is_none() {
                let _ = folder.unlink(Path::new(&file));
            }
        }
        Ok(Saved { record, notice })
    }

    /// Settles an interrupted save of this picture before a new one.
    fn settle(
        &self,
        records: &mut HashMap<String, Record>,
        path: &Path,
        mounts: &Mounts,
    ) -> Result<Option<String>> {
        let pending: Vec<Record> = records
            .values()
            .filter(|r| r.path == path && r.pending.is_some())
            .cloned()
            .collect();
        let mut notice = None;
        for record in pending {
            notice = self.settle_one(records, record, mounts)?.or(notice);
        }
        Ok(notice)
    }

    fn settle_one(
        &self,
        records: &mut HashMap<String, Record>,
        record: Record,
        mounts: &Mounts,
    ) -> Result<Option<String>> {
        let (Some(parent), Some(name)) = (record.path.parent(), record.path.file_name()) else {
            return Ok(None);
        };
        let dir = open_dir(parent, mounts)?;
        let name = PathBuf::from(name);
        let folder = self.open_folder(&record.id, mounts)?;
        Self::finish(records, &folder, record, &dir, &name).map(|saved| saved.notice)
    }

    /// Settles every interrupted save; run once at startup. A picture on a
    /// drive that isn't there waits for the next start. Returns what the user
    /// should know.
    pub fn recover(&self) -> Vec<String> {
        let Ok(mounts) = Mounts::read() else {
            return Vec::new();
        };
        let mut guard = self.records();
        let records = guard.as_mut().unwrap();
        let pending: Vec<Record> = records
            .values()
            .filter(|r| r.pending.is_some())
            .cloned()
            .collect();
        pending
            .into_iter()
            .filter_map(|record| {
                let path = record.path.clone();
                self.settle_one(records, record, &mounts)
                    .unwrap_or_else(|error| {
                        eprintln!("[edit] {} waits: {error}", path.display());
                        None
                    })
            })
            .collect()
    }

    /// Forgets changes the library index has taken over.
    pub fn index_updated(&self, id: &str, changes: usize) -> Result<()> {
        let mounts = Mounts::read()?;
        let mut guard = self.records();
        let records = guard.as_mut().unwrap();
        let Some(mut record) = records.get(id).cloned() else {
            return Ok(());
        };
        record.changes.drain(..changes.min(record.changes.len()));
        let folder = self.open_folder(id, &mounts)?;
        Self::write_record(&folder, records, &record)
    }
}

/// Moves a displaced file into the picture's folder here, also from another
/// drive: copied, flushed and read back before the source goes.
fn stash(from: &Directory, name: &Path, folder: &Directory, kept: &Kept) -> Result<()> {
    let target = Path::new(&kept.file);
    if hash_in(folder, target)?.as_deref() == Some(&kept.hash) {
        from.unlink(name)?;
        return Ok(());
    }
    match from.rename(name, folder, target) {
        Ok(()) => {
            folder.sync()?;
            from.sync()?;
            return Ok(());
        }
        Err(e) if e.raw_os_error() == Some(libc::EXDEV) => {}
        // Left half-written by an interrupted copy.
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => folder.unlink(target)?,
        Err(e) => return Err(e.into()),
    }
    let mut bytes = Vec::new();
    from.open_file(name)?.read_to_end(&mut bytes)?;
    cut()?;
    write_verified(folder, target, &bytes, None)?;
    folder.sync()?;
    if hash_bytes(&bytes) != kept.hash {
        return Err(SaveError::Failed(
            "A file changed while it was being kept".into(),
        ));
    }
    from.unlink(name)?;
    Ok(())
}

#[cfg(not(test))]
#[inline(always)]
fn cut() -> Result<()> {
    Ok(())
}

#[cfg(test)]
thread_local! {
    static CUT_AFTER: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
    static AT_CUT: std::cell::RefCell<Option<(usize, Box<dyn FnMut()>)>> =
        const { std::cell::RefCell::new(None) };
}

/// In tests, a place where the power can go or another program can step in.
#[cfg(test)]
fn cut() -> Result<()> {
    AT_CUT.with_borrow_mut(|hook| {
        if let Some((left, run)) = hook {
            if *left == 0 {
                run();
                *hook = None;
            } else {
                *left -= 1;
            }
        }
    });
    match CUT_AFTER.get() {
        Some(0) => Err(SaveError::PowerCut),
        Some(left) => {
            CUT_AFTER.set(Some(left - 1));
            Ok(())
        }
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::super::format::tests::{jpeg, pixels, png};
    use super::super::recipe::Frame;
    use super::*;

    struct Place(PathBuf);

    impl Place {
        fn new(name: &str) -> Self {
            // Not /tmp: the swap is tested on the drive builds live on.
            let path = std::env::current_dir()
                .unwrap()
                .join("target/edit-tests")
                .join(format!("{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(path.join("walls")).unwrap();
            Self(path)
        }
        fn vault(&self) -> Vault {
            Vault::new(self.0.join("Pictures").join(FOLDER))
        }
        fn picture(&self, name: &str, bytes: &[u8]) -> PathBuf {
            let path = self.0.join("walls").join(name);
            std::fs::write(&path, bytes).unwrap();
            path
        }
        fn leftovers(&self) -> Vec<String> {
            std::fs::read_dir(self.0.join("walls"))
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .filter(|n| n.ends_with(".tmp"))
                .collect()
        }
    }

    impl Drop for Place {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn crop(x: f64) -> Recipe {
        Recipe {
            crop: Some(Frame {
                x,
                y: 0.0,
                width: 0.5,
                height: 1.0,
            }),
            ..Default::default()
        }
    }

    fn hash(path: &Path) -> String {
        crate::fingerprint::hash_file(path).unwrap()
    }

    #[test]
    fn save_then_restore_then_undo() {
        let place = Place::new("round");
        let original = jpeg(&pixels(80, 40), 1);
        let path = place.picture("lake.jpg", &original);
        let before = std::fs::metadata(&path).unwrap().modified().unwrap();
        let vault = place.vault();
        let opened = vault.open(&path).unwrap();
        assert!(opened.record.is_none() && opened.refusal.is_none());
        assert!(!vault.root().exists(), "looking writes nothing");

        let saved = vault.save(&path, &opened.hash, &crop(0.25)).unwrap();
        assert!(saved.notice.is_none());
        let first = std::fs::read(&path).unwrap();
        assert_eq!(format::decode(&first).unwrap().width(), 40);
        assert_eq!(hash(&path), saved.record.head.hash);
        let kept = vault.file(&saved.record, &saved.record.original);
        assert_eq!(std::fs::read(&kept).unwrap(), original);
        let after = std::fs::metadata(&path).unwrap().modified().unwrap();
        assert_eq!(
            after.duration_since(before).unwrap(),
            Duration::from_secs(1)
        );

        // A second edit starts from the original, not from the saved JPEG.
        let opened = place.vault().open(&path).unwrap();
        assert_eq!(
            (opened.base.as_path(), &opened.recipe),
            (kept.as_path(), &crop(0.25))
        );
        let saved = vault.save(&path, &opened.hash, &crop(0.0)).unwrap();
        let fresh = format::encode(
            &original,
            &crop(0.0)
                .render(&format::decode(&original).unwrap())
                .unwrap(),
        )
        .unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), fresh);

        // Undo gives back the exact earlier file, and undoes itself.
        let undone = vault
            .undo(&path, &saved.record.head.hash, saved.record.generation)
            .unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), first);
        assert_eq!(undone.record.head.recipe, crop(0.25));
        assert_eq!(
            vault
                .undo(&path, &undone.record.head.hash, saved.record.generation)
                .unwrap_err(),
            SaveError::Changed,
            "an old Undo must not reverse something newer"
        );
        let redone = vault
            .undo(&path, &undone.record.head.hash, undone.record.generation)
            .unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), fresh);

        // Restore returns the original byte for byte, from a fresh start.
        let vault = place.vault();
        let restored = vault.restore(&path, &redone.record.head.hash).unwrap();
        assert!(restored.record.is_original());
        assert_eq!(std::fs::read(&path).unwrap(), original);
        assert_eq!(
            vault.restore(&path, &hash(&path)).unwrap_err(),
            SaveError::Unchanged
        );
        assert!(place.leftovers().is_empty());
        // One original, one previous state, the record.
        assert_eq!(
            std::fs::read_dir(kept.parent().unwrap()).unwrap().count(),
            3
        );
    }

    /// Cuts the power at every stage of every kind of save. Afterwards the
    /// picture is completely the old or completely the new one, the original
    /// is intact, and nothing is left behind.
    #[test]
    fn a_power_cut_at_any_moment_loses_nothing() {
        let original = png(&pixels(60, 30));
        for action in ["first", "second", "restore", "undo", "outside"] {
            let mut stages = 0;
            loop {
                let place = Place::new(&format!("cut-{action}-{stages}"));
                let path = place.picture("lake.png", &original);
                let vault = place.vault();
                let mut generation = 0;
                if action != "first" {
                    generation = vault
                        .save(&path, &hash(&path), &crop(0.1))
                        .unwrap()
                        .record
                        .generation;
                }
                let outside = png(&pixels(33, 33));
                if action == "outside" {
                    std::fs::write(&path, &outside).unwrap();
                }
                let old = std::fs::read(&path).unwrap();
                let run = |vault: &Vault| match action {
                    "restore" => vault.restore(&path, &hash(&path)),
                    "undo" => vault.undo(&path, &hash(&path), generation),
                    _ => vault.save(&path, &hash(&path), &crop(0.4)),
                };
                CUT_AFTER.set(Some(stages));
                let result = run(&vault);
                CUT_AFTER.set(None);
                let cut = matches!(result, Err(SaveError::PowerCut));
                assert!(cut || result.is_ok(), "{action} {stages}: {result:?}");

                // Cut recovery short too, then let it finish.
                for stage in 0..3 {
                    CUT_AFTER.set(Some(stage));
                    place.vault().recover();
                    CUT_AFTER.set(None);
                }
                let vault = place.vault();
                assert_eq!(vault.recover(), Vec::<String>::new(), "{action} {stages}");
                let now = std::fs::read(&path).unwrap();
                format::decode(&now).unwrap();
                assert!(place.leftovers().is_empty(), "{action} {stages}");
                let opened = vault.open(&path).unwrap();
                if now == old {
                    // Not saved: the same edit must work now.
                    run(&vault).unwrap();
                } else {
                    let record = opened.record.unwrap();
                    assert!(!opened.changed_outside, "{action} {stages}");
                    assert_eq!(record.head.hash, hash(&path));
                    // Undo reaches the exact earlier state.
                    vault
                        .undo(&path, &record.head.hash, record.generation)
                        .unwrap();
                    assert_eq!(std::fs::read(&path).unwrap(), old, "{action} {stages}");
                }
                let record = vault.open(&path).unwrap().record.unwrap();
                if record.is_original() {
                    assert_eq!(std::fs::read(&path).unwrap(), original);
                } else {
                    vault.restore(&path, &hash(&path)).unwrap();
                    assert_eq!(std::fs::read(&path).unwrap(), original);
                }
                if action == "outside" && !cut {
                    let folder = vault.root().join(&record.id);
                    assert!(std::fs::read_dir(folder).unwrap().any(|e| std::fs::read(
                        e.unwrap().path()
                    )
                    .unwrap()
                        == outside));
                }
                if !cut {
                    break;
                }
                stages += 1;
            }
            assert!(stages >= 6, "{action}: only {stages} stages were cut");
        }
    }

    /// Another program writes the picture at every stage of a save. Its
    /// version must survive somewhere the user can get it.
    #[test]
    fn another_programs_version_is_never_lost() {
        let stranger = png(&pixels(21, 21));
        for stage in 0..9 {
            for replace in [false, true] {
                let place = Place::new(&format!("stranger-{stage}-{replace}"));
                let path = place.picture("lake.png", &png(&pixels(60, 30)));
                let expected = hash(&path);
                let (target, bytes) = (path.clone(), stranger.clone());
                AT_CUT.set(Some((
                    stage,
                    Box::new(move || {
                        if replace {
                            let new = target.with_extension("new");
                            std::fs::write(&new, &bytes).unwrap();
                            std::fs::rename(&new, &target).unwrap();
                        } else {
                            std::fs::write(&target, &bytes).unwrap();
                        }
                    }),
                )));
                let vault = place.vault();
                let result = vault.save(&path, &expected, &crop(0.2));
                let ran = AT_CUT.with_borrow_mut(|hook| hook.take().is_none());
                place.vault().recover();
                let mut files = vec![path.clone()];
                if vault.root().exists() {
                    for folder in std::fs::read_dir(vault.root()).unwrap().flatten() {
                        files.extend(
                            std::fs::read_dir(folder.path())
                                .into_iter()
                                .flatten()
                                .map(|e| e.unwrap().path()),
                        );
                    }
                }
                let alive = files.iter().any(|f| std::fs::read(f).unwrap() == stranger);
                assert!(
                    !ran || alive,
                    "stage {stage}, replace {replace}: {result:?}"
                );
                assert!(place.leftovers().is_empty());
            }
        }
    }

    #[test]
    fn a_change_made_before_saving_stops_the_save() {
        let place = Place::new("conflict");
        let path = place.picture("lake.png", &png(&pixels(60, 30)));
        let vault = place.vault();
        let opened = vault.open(&path).unwrap();
        let other = png(&pixels(10, 10));
        std::fs::write(&path, &other).unwrap();
        assert_eq!(
            vault.save(&path, &opened.hash, &crop(0.2)).unwrap_err(),
            SaveError::Changed
        );
        assert_eq!(std::fs::read(&path).unwrap(), other);
        assert!(!vault.root().exists());
    }

    #[test]
    fn the_original_follows_a_renamed_picture_and_a_copy_gets_its_own() {
        let place = Place::new("move");
        let original = png(&pixels(60, 30));
        let path = place.picture("lake.png", &original);
        let vault = place.vault();
        let saved = vault.save(&path, &hash(&path), &crop(0.2)).unwrap();
        let moved = path.with_file_name("river.png");
        std::fs::rename(&path, &moved).unwrap();
        let opened = vault.open(&moved).unwrap();
        assert_eq!(opened.record.unwrap().id, saved.record.id);
        vault.save(&moved, &opened.hash, &crop(0.3)).unwrap();
        // A copy is another picture: it must not take over the record.
        let copy = path.with_file_name("copy.png");
        std::fs::copy(&moved, &copy).unwrap();
        assert!(vault.open(&copy).unwrap().record.is_none());
        vault.restore(&moved, &hash(&moved)).unwrap();
        assert_eq!(std::fs::read(&moved).unwrap(), original);
    }

    #[test]
    fn files_that_are_not_safe_to_replace_are_left_alone() {
        let place = Place::new("unsafe");
        let bytes = png(&pixels(60, 30));
        let path = place.picture("lake.png", &bytes);
        let vault = place.vault();
        let refused = |path: &Path, word: &str| {
            let opened = vault.open(path).unwrap();
            assert!(
                opened.refusal.as_ref().unwrap().contains(word),
                "{opened:?}"
            );
            let error = vault.save(path, &opened.hash, &crop(0.2)).unwrap_err();
            assert!(error.to_string().contains(word), "{error}");
        };
        let link = path.with_file_name("link.png");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        refused(&link, "link");
        let second = path.with_file_name("second.png");
        std::fs::hard_link(&path, &second).unwrap();
        refused(&path, "hard link");
        std::fs::remove_file(&second).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o444)).unwrap();
        refused(&path, "read-only");
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        assert!(!vault.root().exists());
    }

    #[test]
    fn a_damaged_original_is_never_put_back() {
        let place = Place::new("damaged");
        let path = place.picture("lake.png", &png(&pixels(60, 30)));
        let vault = place.vault();
        let saved = vault.save(&path, &hash(&path), &crop(0.2)).unwrap();
        let edited = std::fs::read(&path).unwrap();
        std::fs::write(vault.file(&saved.record, &saved.record.original), b"junk").unwrap();
        assert!(vault.restore(&path, &hash(&path)).is_err());
        assert!(vault.save(&path, &hash(&path), &crop(0.3)).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), edited);
    }

    #[test]
    fn permissions_and_file_manager_tags_stay() {
        let place = Place::new("attributes");
        let path = place.picture("lake.png", &png(&pixels(60, 30)));
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
        let file = File::open(&path).unwrap();
        // SAFETY: valid C strings and lengths.
        let set = unsafe {
            libc::fsetxattr(
                file.as_raw_fd(),
                c"user.xdg.tags".as_ptr(),
                b"lake".as_ptr().cast(),
                4,
                0,
            )
        };
        drop(file);
        place.vault().save(&path, &hash(&path), &crop(0.2)).unwrap();
        let file = File::open(&path).unwrap();
        assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o640);
        if set == 0 {
            let mut value = [0u8; 8];
            // SAFETY: the buffer is valid for its length.
            let length = unsafe {
                libc::fgetxattr(
                    file.as_raw_fd(),
                    c"user.xdg.tags".as_ptr(),
                    value.as_mut_ptr().cast(),
                    value.len(),
                )
            };
            assert_eq!(&value[..length.max(0) as usize], b"lake");
        }
    }
}
