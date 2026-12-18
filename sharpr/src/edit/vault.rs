//! `Pictures/Sharpr Originals`: the kept originals, and the one operation that
//! replaces a picture in place.
//!
//! Each edited picture has a folder here with its untouched original, the
//! state before the last save, and `record.json`. The record is the truth, not
//! the database: it is flushed to disk before and after the swap, so after a
//! power cut [`Vault::recover`] decides from the actual files what happened.
//!
//! Another program can write to a picture at any moment and no lock prevents
//! that. So a save waits for nobody to have the picture open for writing,
//! swaps names in one step, then looks at what it displaced. Anything
//! unexpected is kept and reported, never overwritten or put back. Sharpr
//! only removes files it made itself, under names nothing else can have.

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

mod handoff;
mod versions;

pub use handoff::Handoff;
use handoff::Returned;
pub use versions::{Mark, Source, Standing, Version};

pub const FOLDER: &str = "Sharpr Originals";
const RECORD: &str = "record.json";
const CANT_REPLACE: &str = "This drive can't replace a picture safely. Save a copy instead.";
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
    /// Versions that were still undecided; Undo opens them again.
    #[serde(default)]
    undecided: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Pending {
    /// Makes every name this save uses its own (see [`unique`]).
    tag: String,
    next: State,
    /// The user chose this state, as opposed to undoing one: what was in the
    /// folder stays as a version, and nothing is left to decide.
    #[serde(default)]
    settles: bool,
}

impl Pending {
    /// In the picture's own folder: the new file before the swap, the
    /// displaced one after it.
    fn temp(&self) -> PathBuf {
        format!(".sharpr-{}.tmp", self.tag).into()
    }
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
    /// Other takes on the picture, oldest first.
    #[serde(default)]
    pub versions: Vec<Version>,
    /// Copies open in other programs.
    #[serde(default)]
    pub handoffs: Vec<Handoff>,
}

impl Record {
    pub fn is_original(&self) -> bool {
        self.head.hash == self.original.hash
    }

    fn all_kept(&self) -> impl Iterator<Item = &Kept> {
        [
            Some(&self.original),
            Some(&self.head.base),
            self.previous.as_ref().map(|p| &p.kept),
            self.previous.as_ref().map(|p| &p.state.base),
            self.pending.as_ref().map(|p| &p.next.base),
        ]
        .into_iter()
        .flatten()
        .chain(self.versions.iter().filter_map(Version::kept))
    }

    pub fn kept_file(&self, hash: &str) -> Option<&Kept> {
        self.kept(hash)
    }

    fn kept(&self, hash: &str) -> Option<&Kept> {
        self.all_kept().find(|kept| kept.hash == hash)
    }

    /// Whether every file it names can only be in its own folder, whatever
    /// happened to the record.
    fn is_sound(&self) -> bool {
        self.v == 1
            && self.all_kept().all(|kept| {
                let mut parts = Path::new(&kept.file).components();
                matches!(parts.next(), Some(std::path::Component::Normal(_)))
                    && parts.next().is_none()
                    && kept.file != RECORD
            })
            && self.pending.as_ref().is_none_or(|p| is_tag(&p.tag))
            && self.handoffs.iter().all(Handoff::is_sound)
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
    pub base_hash: String,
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

/// What is known about a picture.
struct Found {
    record: Record,
    /// It was changed outside Sharpr since the last save.
    changed: bool,
    /// The record is of a picture that may be on a drive that isn't there,
    /// so it stays with that one and this picture gets its own.
    elsewhere: bool,
}

/// The picture's own folder and file, checked to be safe to replace.
struct Live {
    file: File,
    dir: Directory,
    name: PathBuf,
    meta: Metadata,
    bytes: Vec<u8>,
    hash: String,
}

pub fn hash_bytes(bytes: &[u8]) -> String {
    format!("{:032x}", twox_hash::XxHash3_128::oneshot(bytes))
}

/// Letters and numbers no other save and no other program uses for a name.
fn unique(seed: &str) -> String {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let now = std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let mut id = hash_bytes(format!("{seed}\0{now}\0{seq}\0{}", std::process::id()).as_bytes());
    id.truncate(16);
    id
}

fn is_tag(tag: &str) -> bool {
    tag.len() == 16 && tag.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Whether some program has this file open for writing. What it has yet to
/// write would be lost with the file, so such a file is never removed.
/// Fails on drives that can't tell.
fn being_written(file: &File) -> Result<bool> {
    const F_SETSIG: libc::c_int = 10;
    let fd = file.as_raw_fd();
    // SAFETY: plain calls on an open descriptor. The kernel grants a read
    // lease only while nobody has the file open for writing. It is given back
    // at once; should somebody open the file in between, the signal for that
    // is one programs ignore.
    unsafe {
        libc::fcntl(fd, F_SETSIG, libc::SIGURG);
        if libc::fcntl(fd, libc::F_SETLEASE, libc::F_RDLCK) == 0 {
            libc::fcntl(fd, libc::F_SETLEASE, libc::F_UNLCK);
            return Ok(false);
        }
    }
    match std::io::Error::last_os_error().raw_os_error() {
        Some(libc::EAGAIN) => Ok(true),
        _ => Err(SaveError::Failed(CANT_REPLACE.into())),
    }
}

/// Gives a program that is writing to `name` a moment to finish.
fn wait_for_writer(dir: &Directory, name: &Path) -> Result<()> {
    let file = match dir.open_file(name) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    for _ in 0..if cfg!(test) { 2 } else { 20 } {
        if !being_written(&file)? {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    Err(SaveError::Failed(
        "Another program is still writing to this picture. Nothing is lost: \
         Sharpr keeps its version too, once it is done."
            .into(),
    ))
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
        file,
        dir,
        name,
        meta,
        bytes,
    })
}

/// Writes a new file, flushes it and reads it back. Never replaces one, and
/// leaves nothing half-written unless the power goes.
fn write_verified(dir: &Directory, name: &Path, bytes: &[u8], like: Option<&Live>) -> Result<()> {
    let mut file = dir.create_file_exclusive(name)?;
    let written = (|| {
        file.write_all(bytes)?;
        if let Some(live) = like {
            file.set_permissions(live.meta.permissions())?;
            copy_attributes(&live.file, &file);
        }
        file.sync_all()?;
        if hash_in(dir, name)?.as_deref() != Some(&hash_bytes(bytes)) {
            return Err(SaveError::Failed(
                "The drive didn't store the file correctly. Nothing was changed.".into(),
            ));
        }
        Ok(())
    })();
    if written.is_err() {
        let _ = dir.unlink(name);
    }
    written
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

/// The file ending for what these bytes are.
fn ending(bytes: &[u8]) -> &'static str {
    format::inspect(bytes).map_or("img", format::Kind::extension)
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
                    Ok(record) if record.is_sound() && name.to_str() == Some(&record.id) => {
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
    /// follows its picture when it was moved or renamed.
    fn find(&self, records: &HashMap<String, Record>, path: &Path, hash: &str) -> Option<Found> {
        // The user may have deleted the folder since it was read.
        let exists = |r: &&Record| self.root.join(&r.id).join(RECORD).is_file();
        let same = |r: &&Record| r.head.hash == hash;
        let found = |record: &Record| Found {
            record: record.clone(),
            changed: false,
            elsewhere: false,
        };
        let here = records.values().filter(|r| r.path == path);
        if let Some(record) = here.clone().filter(same).find(exists) {
            return Some(found(record));
        }
        let missing: Vec<&Record> = records
            .values()
            .filter(same)
            .filter(|r| !r.path.exists())
            .filter(exists)
            .collect();
        // Two different originals can give the same picture. Then nothing
        // says which one this is, and a wrong original is worse than none.
        if let Some(record) = missing
            .iter()
            .max_by_key(|r| r.modified)
            .filter(|r| missing.iter().all(|m| m.original.hash == r.original.hash))
        {
            let mut found = found(record);
            found.elsewhere = !crate::file_ops::is_gone(&record.path);
            found.record.path = path.into();
            return Some(found);
        }
        // The newest record of this place, when its picture isn't elsewhere.
        here.filter(exists)
            .max_by_key(|r| r.modified)
            .map(|record| Found {
                changed: true,
                ..found(record)
            })
    }

    /// Reads a picture for Edit mode. Writes nothing, except to finish an
    /// interrupted save.
    pub fn open(&self, path: &Path) -> Result<Opened> {
        let mounts = Mounts::read()?;
        let mut guard = self.records();
        let records = guard.as_mut().unwrap();
        self.settle(records, path, &mounts)?;
        let (hash, mut refusal) = match open_live(path, &mounts) {
            Ok(live) => (live.hash, format::inspect(&live.bytes).err()),
            Err(SaveError::Failed(why)) => (crate::fingerprint::hash_file(path)?, Some(why)),
            Err(other) => return Err(other),
        };
        let found = self.find(records, path, &hash);
        let changed_outside = found.as_ref().is_some_and(|found| found.changed);
        let record = found.map(|found| found.record);
        let mut opened = Opened {
            base: path.into(),
            base_hash: hash.clone(),
            recipe: Recipe::default(),
            hash,
            record: None,
            changed_outside,
            refusal: None,
        };
        if let Some(record) = record.as_ref().filter(|_| !changed_outside) {
            let base = self.file(record, &record.head.base);
            if base.is_file() {
                opened.base = base;
                opened.base_hash = record.head.base.hash.clone();
                opened.recipe = record.head.recipe.clone();
            } else {
                refusal = refusal.or(Some(
                    "The kept original of this picture is missing. Save a copy instead.".into(),
                ));
            }
        }
        opened.record = record;
        opened.refusal = refusal;
        Ok(opened)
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
        // Always a new file: a leftover of this name is only a name, and
        // writing through it could reach whatever it is linked to.
        let temp = Path::new("record.json.new");
        match folder.unlink(temp) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
        let mut file = folder.create_file_exclusive(temp)?;
        file.write_all(&text)?;
        file.sync_all()?;
        std::fs::rename(folder.pinned().join(temp), folder.pinned().join(RECORD))?;
        folder.sync()?;
        records.insert(record.id.clone(), record.clone());
        Ok(())
    }

    /// Makes a new folder here with these files in it.
    fn new_folder(
        &self,
        path: &Path,
        files: &[(&Kept, &[u8])],
        mounts: &Mounts,
    ) -> Result<(Directory, String)> {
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
        let id = format!("{stem}-{}", &unique(&path.to_string_lossy())[..8]);
        root.mkdir(Path::new(&id))?;
        let folder = root.child(Path::new(&id))?;
        let filled = files
            .iter()
            .try_for_each(|(kept, bytes)| {
                write_verified(&folder, Path::new(&kept.file), bytes, None)
            })
            .and_then(|()| Ok(folder.sync()?))
            .and_then(|()| Ok(root.sync()?));
        if let Err(error) = filled {
            for (kept, _) in files {
                let _ = folder.unlink(Path::new(&kept.file));
            }
            root.remove_empty(&folder);
            return Err(error);
        }
        Ok((folder, id))
    }

    /// Makes the folder for a picture's first edit and keeps its original.
    fn keep_original(
        &self,
        path: &Path,
        live: &Live,
        mounts: &Mounts,
    ) -> Result<(Directory, Record)> {
        let original = Kept {
            file: format!("original.{}", extension(path)),
            hash: live.hash.clone(),
        };
        let (folder, id) = self.new_folder(path, &[(&original, &live.bytes)], mounts)?;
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
            versions: Vec::new(),
            handoffs: Vec::new(),
        };
        Ok((folder, record))
    }

    /// A folder of its own for a copy of a picture that may still exist.
    fn share_original(&self, record: &Record, mounts: &Mounts) -> Result<(Directory, Record)> {
        let from = self.open_folder(&record.id, mounts)?;
        let mut files: Vec<(&Kept, Vec<u8>)> = Vec::new();
        let bases = [&record.original, &record.head.base];
        let previous = record.previous.as_ref().map(|p| &p.state.base);
        for kept in bases.into_iter().chain(previous) {
            if files.iter().all(|(have, _)| have.file != kept.file) {
                files.push((kept, self.read_kept(&from, kept)?));
            }
        }
        let files: Vec<(&Kept, &[u8])> = files.iter().map(|(k, b)| (*k, b.as_slice())).collect();
        let (folder, id) = self.new_folder(&record.path, &files, mounts)?;
        let record = Record {
            id,
            previous: None,
            pending: None,
            changes: Vec::new(),
            versions: Vec::new(),
            handoffs: Vec::new(),
            ..record.clone()
        };
        Ok((folder, record))
    }

    /// Keeps these bytes for good, under a name of their own.
    fn keep_bytes(folder: &Directory, name: &str, ending: &str, bytes: &[u8]) -> Result<Kept> {
        let hash = hash_bytes(bytes);
        for n in 1.. {
            let number = if n == 1 {
                String::new()
            } else {
                format!("-{n}")
            };
            let file = format!("{name}-{}{number}.{ending}", &hash[..8]);
            let path = Path::new(&file);
            match hash_in(folder, path)? {
                Some(other) if other != hash => continue,
                Some(_) => {}
                None => {
                    write_verified(folder, path, bytes, None)?;
                    folder.sync()?;
                }
            }
            return Ok(Kept { file, hash });
        }
        unreachable!("some number is free")
    }

    /// The record to save onto, with everything the save needs already kept.
    fn prepare(
        &self,
        found: Option<Found>,
        path: &Path,
        live: &Live,
        mounts: &Mounts,
    ) -> Result<(Directory, Record)> {
        let Some(found) = found else {
            return self.keep_original(path, live, mounts);
        };
        if found.elsewhere {
            return self.share_original(&found.record, mounts);
        }
        let mut record = found.record;
        let folder = self.open_folder(&record.id, mounts)?;
        if found.changed {
            // Someone else's work is never reproducible from a recipe, so it
            // is kept for good and edits continue from it.
            let kept = match record.kept(&live.hash).cloned() {
                Some(kept)
                    if hash_in(&folder, Path::new(&kept.file))?.as_ref() == Some(&live.hash) =>
                {
                    kept
                }
                _ => Self::keep_bytes(&folder, "base", &extension(path), &live.bytes)?,
            };
            record.head = State::untouched(&kept);
            record.modified = record.modified.max(file_stamp(&live.meta).1);
        }
        Ok((folder, record))
    }

    /// The bytes with this hash that an edit of the picture can start from:
    /// what is in the folder, its original, or any of its versions.
    fn base_bytes(
        &self,
        found: Option<&Found>,
        live: &Live,
        hash: &str,
        mounts: &Mounts,
    ) -> Result<Vec<u8>> {
        let Some(found) = found else {
            return (hash == live.hash)
                .then(|| live.bytes.clone())
                .ok_or(SaveError::Changed);
        };
        if found.changed && hash == live.hash {
            return Ok(live.bytes.clone());
        }
        let record = &found.record;
        if hash == live.hash && record.kept(hash).is_some() {
            return Ok(live.bytes.clone());
        }
        self.bytes_of(record, hash, mounts)
    }

    /// The bytes with this hash among everything kept for a picture and the
    /// pictures linked to it.
    fn bytes_of(&self, record: &Record, hash: &str, mounts: &Mounts) -> Result<Vec<u8>> {
        if let Some(kept) = record.kept(hash) {
            return self.read_kept(&self.open_folder(&record.id, mounts)?, kept);
        }
        for path in record.versions.iter().filter_map(Version::link) {
            if let Ok(bytes) = std::fs::read(path) {
                if hash_bytes(&bytes) == hash {
                    return Ok(bytes);
                }
            }
        }
        Err(SaveError::Changed)
    }

    /// [`Self::bytes_of`] by the record's id.
    pub fn bytes(&self, id: &str, hash: &str) -> Result<Vec<u8>> {
        let record = self
            .record(id)
            .ok_or_else(|| SaveError::Failed("The kept original is missing".into()))?;
        self.bytes_of(&record, hash, &Mounts::read()?)
    }

    /// Saves `recipe`, applied to the picture with the hash `base`, over the
    /// picture at `path`, keeping its original. `expected` is what the folder
    /// held when the edit was made ([`Opened::hash`]).
    pub fn save(&self, path: &Path, expected: &str, base: &str, recipe: &Recipe) -> Result<Saved> {
        let mounts = Mounts::read()?;
        let mut guard = self.records();
        let records = guard.as_mut().unwrap();
        self.settle(records, path, &mounts)?;
        let live = open_live(path, &mounts)?;
        if live.hash != expected {
            return Err(SaveError::Changed);
        }
        // Make the whole new picture before touching any file.
        let found = self.find(records, path, &live.hash);
        let source = self.base_bytes(found.as_ref(), &live, base, &mounts)?;
        let kind = format::inspect(&live.bytes)?;
        let same_kind = format::inspect(&source).is_ok_and(|k| k.extension() == kind.extension());
        let bytes = if recipe.is_identity() && same_kind {
            source.clone()
        } else {
            let edited = recipe.render(&format::decode(&source)?)?;
            format::encode_as(kind, &source, &live.bytes, &edited)?
        };
        let hash = hash_bytes(&bytes);
        if hash == live.hash {
            return Err(SaveError::Unchanged);
        }
        let (folder, record) = self.prepare(found, path, &live, &mounts)?;
        let kept = match record.kept(base) {
            Some(kept) if hash_in(&folder, Path::new(&kept.file))?.as_deref() == Some(base) => {
                kept.clone()
            }
            _ => Self::keep_bytes(&folder, "base", ending(&source), &source)?,
        };
        let next = State {
            hash,
            base: kept,
            recipe: recipe.clone(),
        };
        self.publish(records, &folder, record, &live, (next, true), &bytes)
    }

    /// Puts the untouched original back. What was there stays undoable.
    pub fn restore(&self, path: &Path, expected: &str) -> Result<Saved> {
        self.put_back(path, expected, true, |record| {
            Ok((State::untouched(&record.original), record.original.clone()))
        })
    }

    /// Reverses the last save, only while it still is the last.
    pub fn undo(&self, path: &Path, expected: &str, generation: u64) -> Result<Saved> {
        self.put_back(path, expected, false, |record| {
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
        settles: bool,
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
        let found = self
            .find(records, path, &live.hash)
            .ok_or_else(|| SaveError::Failed("No original is kept for this picture".into()))?;
        let known = &found.record;
        let (next, kept) = choose(known)?;
        if next.hash == live.hash {
            return Err(SaveError::Unchanged);
        }
        let bytes = self.read_kept(&self.open_folder(&known.id, &mounts)?, &kept)?;
        let (folder, record) = self.prepare(Some(found), path, &live, &mounts)?;
        self.publish(records, &folder, record, &live, (next, settles), &bytes)
    }

    /// The swap. Everything before `exchange` leaves the picture alone.
    fn publish(
        &self,
        records: &mut HashMap<String, Record>,
        folder: &Directory,
        mut record: Record,
        live: &Live,
        (next, settles): (State, bool),
        bytes: &[u8],
    ) -> Result<Saved> {
        cut()?;
        let pending = Pending {
            tag: unique(&record.id),
            next,
            settles,
        };
        let temp = &pending.temp();
        record.pending = Some(pending);
        Self::write_record(folder, records, &record)?;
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
            if being_written(&live.file)? {
                return Err(SaveError::Failed(
                    "Another program is writing to this picture. Nothing was saved.".into(),
                ));
            }
            let now = live.dir.entry(&live.name)?;
            if file_stamp(&now) != file_stamp(&live.meta) || now.ino() != live.meta.ino() {
                return Err(SaveError::Changed);
            }
            // The one moment no check can cover.
            cut()?;
            live.dir
                .exchange(temp, &live.name)
                .map_err(|e| match e.raw_os_error() {
                    Some(libc::EINVAL | libc::ENOSYS | libc::EOPNOTSUPP) => {
                        SaveError::Failed(CANT_REPLACE.into())
                    }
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
        let temp = &pending.temp();
        if temp == name {
            return Err(SaveError::Failed(
                "The record of this save is damaged".into(),
            ));
        }
        // A file that was swapped out may still be open elsewhere.
        wait_for_writer(dir, temp)?;
        let here = hash_in(dir, name)?;
        let displaced = hash_in(dir, temp)?;
        let new = pending.next.hash.as_str();
        let old = record.head.hash.clone();
        let generation = record.generation + 1;
        let ext = extension(&record.path);
        // Where a displaced picture goes; the names survive a second run.
        let undo = format!("previous-{generation}-{}.{ext}", pending.tag);
        let found = format!("found-{generation}-{}.{ext}", pending.tag);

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
            let undecided = record.versions.iter().filter(|v| v.is_undecided());
            let undecided = undecided.map(|v| v.id.clone()).collect();
            record.previous = kept.map(|kept| Previous {
                undecided,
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
        if pending.settles {
            record.settle_versions(&pending.next);
        } else if let Some(outgoing) = &outgoing {
            record.reopen_versions(&outgoing.undecided);
        }
        record.head = pending.next;
        record.generation = generation;
        record.pending = None;
        Self::write_record(folder, records, &record)?;
        cut()?;
        // Only the last state before a save stays, and only files Sharpr can
        // make again from the base are ever removed.
        if let Some(outgoing) = outgoing {
            let file = Path::new(&outgoing.kept.file);
            if outgoing.kept.file.starts_with("previous-")
                && record.kept(&outgoing.kept.hash).is_none()
                && hash_in(folder, file).is_ok_and(|hash| hash == Some(outgoing.kept.hash))
            {
                let _ = folder.unlink(file);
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
/// drive: copied, flushed and read back before the source goes. Nothing is
/// ever replaced; `kept.file` is a name only this save uses.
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
        Err(e) => return Err(e.into()),
    }
    let mut bytes = Vec::new();
    from.open_file(name)?.read_to_end(&mut bytes)?;
    if hash_bytes(&bytes) != kept.hash {
        return Err(SaveError::Failed(
            "A file changed while it was being kept".into(),
        ));
    }
    cut()?;
    // The real name appears only once the file is complete.
    let part = PathBuf::from(format!("{}.part", kept.file));
    if folder.entry(&part).is_ok() {
        folder.unlink(&part)?;
    }
    write_verified(folder, &part, &bytes, None)?;
    folder.rename(&part, folder, target)?;
    folder.sync()?;
    from.unlink(name)?;
    Ok(())
}

#[cfg(not(test))]
#[inline(always)]
fn cut() -> Result<()> {
    Ok(())
}

/// The stage to stop at, and what happens there.
#[cfg(test)]
type Cut = (usize, Box<dyn FnMut()>);

#[cfg(test)]
thread_local! {
    static CUT_AFTER: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
    static AT_CUT: std::cell::RefCell<Option<Cut>> =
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

    impl Vault {
        /// Saves an edit made from what is there now.
        pub(super) fn save_now(
            &self,
            path: &Path,
            expected: &str,
            recipe: &Recipe,
        ) -> Result<Saved> {
            let base = self.open(path)?.base_hash;
            self.save(path, expected, &base, recipe)
        }
    }

    pub(super) struct Place(pub PathBuf);

    impl Place {
        pub fn new(name: &str) -> Self {
            // Not /tmp: the swap is tested on the drive builds live on.
            let path = std::env::current_dir()
                .unwrap()
                .join("target/edit-tests")
                .join(format!("{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(path.join("walls")).unwrap();
            Self(path)
        }
        pub fn vault(&self) -> Vault {
            Vault::new(self.0.join("Pictures").join(FOLDER))
        }
        pub fn picture(&self, name: &str, bytes: &[u8]) -> PathBuf {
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

    pub(super) fn crop(x: f64) -> Recipe {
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

    pub(super) fn hash(path: &Path) -> String {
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

        let saved = vault.save_now(&path, &opened.hash, &crop(0.25)).unwrap();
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
        let saved = vault.save_now(&path, &opened.hash, &crop(0.0)).unwrap();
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
                        .save_now(&path, &hash(&path), &crop(0.1))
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
                    _ => vault.save_now(&path, &hash(&path), &crop(0.4)),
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
                let result = vault.save_now(&path, &expected, &crop(0.2));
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

    /// Another program opened the picture before or during the save and
    /// writes to it afterwards.
    #[test]
    fn a_program_still_writing_never_loses_its_version() {
        let stranger = png(&pixels(21, 21));
        for action in ["first", "second"] {
            for stage in 0..9 {
                let place = Place::new(&format!("writer-{action}-{stage}"));
                let path = place.picture("lake.png", &png(&pixels(60, 30)));
                let vault = place.vault();
                if action == "second" {
                    vault.save_now(&path, &hash(&path), &crop(0.1)).unwrap();
                }
                let expected = hash(&path);
                let open = std::rc::Rc::new(std::cell::RefCell::new(None));
                let (target, writer) = (path.clone(), open.clone());
                AT_CUT.set(Some((
                    stage,
                    Box::new(move || {
                        // Not truncated: nothing shows until it writes.
                        let file = File::options().write(true).open(&target).unwrap();
                        writer.replace(Some(file));
                    }),
                )));
                let result = vault.save_now(&path, &expected, &crop(0.2));
                AT_CUT.set(None);
                let Some(mut file) = open.take() else {
                    assert!(result.is_ok(), "{result:?}");
                    continue;
                };
                file.set_len(0).unwrap();
                file.write_all(&stranger).unwrap();
                drop(file);
                let vault = place.vault();
                vault.recover();
                let record = vault.all().pop();
                let kept = record.iter().flat_map(|r| {
                    std::fs::read_dir(vault.root().join(&r.id))
                        .unwrap()
                        .map(|e| e.unwrap().path())
                });
                let alive = kept
                    .chain([path.clone()])
                    .any(|f| std::fs::read(f).unwrap() == stranger);
                assert!(alive, "{action} {stage}: {result:?}");
                assert!(place.leftovers().is_empty());
            }
        }
    }

    #[test]
    fn files_sharpr_did_not_make_are_never_removed_or_written_through() {
        let place = Place::new("foreign");
        let original = png(&pixels(60, 30));
        let path = place.picture("lake.png", &original);
        let vault = place.vault();
        let saved = vault.save_now(&path, &hash(&path), &crop(0.1)).unwrap();
        let folder = vault.root().join(&saved.record.id);
        // A leftover name that leads to the original.
        let temp = folder.join("record.json.new");
        std::fs::hard_link(folder.join("original.png"), &temp).unwrap();
        vault.save_now(&path, &hash(&path), &crop(0.2)).unwrap();
        std::os::unix::fs::symlink("original.png", &temp).unwrap();
        vault.save_now(&path, &hash(&path), &crop(0.3)).unwrap();
        assert_eq!(
            std::fs::read(folder.join("original.png")).unwrap(),
            original
        );

        // Outside versions, one of them edited since it was kept.
        let outside = png(&pixels(33, 33));
        std::fs::write(&path, &outside).unwrap();
        vault.save_now(&path, &hash(&path), &crop(0.1)).unwrap();
        let record = vault.all().pop().unwrap();
        let base = vault.file(&record, &record.head.base);
        let painted = png(&pixels(34, 34));
        std::fs::write(&base, &painted).unwrap();
        std::fs::write(&path, png(&pixels(35, 35))).unwrap();
        vault.save_now(&path, &hash(&path), &crop(0.1)).unwrap();
        // And the last state before a save, edited where it is kept.
        let record = vault.all().pop().unwrap();
        let previous = vault.file(&record, &record.previous.as_ref().unwrap().kept);
        vault.save_now(&path, &hash(&path), &crop(0.2)).unwrap();
        let record = vault.all().pop().unwrap();
        let last = vault.file(&record, &record.previous.as_ref().unwrap().kept);
        std::fs::write(&last, b"mine now").unwrap();
        std::fs::write(&path, &outside).unwrap();
        for x in [0.1, 0.2, 0.3] {
            vault.save_now(&path, &hash(&path), &crop(x)).unwrap();
        }
        assert_eq!(std::fs::read(&base).unwrap(), painted);
        assert_eq!(std::fs::read(&last).unwrap(), b"mine now");
        assert!(previous.exists(), "kept for good: {previous:?}");
        let record = vault.all().pop().unwrap();
        assert_eq!(
            std::fs::read(vault.file(&record, &record.head.base)).unwrap(),
            outside
        );
    }

    #[test]
    fn a_damaged_record_names_no_other_file() {
        let place = Place::new("tampered");
        let path = place.picture("lake.png", &png(&pixels(60, 30)));
        let vault = place.vault();
        CUT_AFTER.set(Some(1));
        let _ = vault.save_now(&path, &hash(&path), &crop(0.1));
        CUT_AFTER.set(None);
        let record = vault.all().pop().unwrap();
        let file = vault.root().join(&record.id).join(RECORD);
        let text = std::fs::read_to_string(&file).unwrap();
        let tag = &record.pending.as_ref().unwrap().tag;
        for (from, to) in [
            (tag.as_str(), "../../../walls/a"),
            ("original.png", "../../../walls/lake.png"),
            ("original.png", "record.json"),
        ] {
            std::fs::write(&file, text.replace(from, to)).unwrap();
            assert!(place.vault().all().is_empty(), "{to}");
        }
        std::fs::write(&file, text).unwrap();
        assert_eq!(place.vault().all().len(), 1);
    }

    #[test]
    fn a_wrong_original_is_never_offered() {
        let place = Place::new("ambiguous");
        // The same once cropped, not the same before.
        let mut other = pixels(60, 30);
        let middle = pixels(60, 30);
        other.put_pixel(0, 0, image::Rgb([1, 2, 3]));
        let a = place.picture("a.png", &png(&middle));
        let b = place.picture("b.png", &png(&other));
        let vault = place.vault();
        for path in [&a, &b] {
            vault.save_now(path, &hash(path), &crop(0.25)).unwrap();
        }
        assert_eq!(hash(&a), hash(&b));
        assert_ne!(vault.all()[0].original.hash, vault.all()[1].original.hash);
        let moved = a.with_file_name("moved.png");
        std::fs::rename(&a, &moved).unwrap();
        std::fs::remove_file(&b).unwrap();
        assert!(vault.open(&moved).unwrap().record.is_none());
        assert!(vault.restore(&moved, &hash(&moved)).is_err());
    }

    #[test]
    fn a_copy_never_takes_the_original_of_a_picture_on_another_drive() {
        let place = Place::new("offline");
        let original = png(&pixels(60, 30));
        let path = place.picture("lake.png", &original);
        let vault = place.vault();
        vault.save_now(&path, &hash(&path), &crop(0.1)).unwrap();
        let copy = place.0.join("copy.png");
        std::fs::copy(&path, &copy).unwrap();
        let unplugged = place.0.join("unplugged");
        std::fs::rename(place.0.join("walls"), &unplugged).unwrap();
        let saved = vault.save_now(&copy, &hash(&copy), &crop(0.2)).unwrap();
        vault
            .undo(&copy, &hash(&copy), saved.record.generation)
            .unwrap();
        vault.save_now(&copy, &hash(&copy), &crop(0.3)).unwrap();
        std::fs::rename(&unplugged, place.0.join("walls")).unwrap();
        for picture in [&path, &copy] {
            let vault = place.vault();
            vault.restore(picture, &hash(picture)).unwrap();
            assert_eq!(std::fs::read(picture).unwrap(), original);
        }
    }

    #[test]
    fn an_edit_is_only_saved_on_the_picture_it_was_made_from() {
        let place = Place::new("base");
        let path = place.picture("lake.png", &png(&pixels(60, 30)));
        let vault = place.vault();
        let now = hash(&path);
        vault.save_now(&path, &now, &crop(0.1)).unwrap();
        let edited = hash(&path);
        // As if opened without knowing the original.
        assert_eq!(
            vault.save(&path, &edited, &edited, &crop(0.2)).unwrap_err(),
            SaveError::Changed
        );
        vault.save(&path, &edited, &now, &crop(0.2)).unwrap();
    }

    #[test]
    fn a_deleted_folder_means_a_fresh_start() {
        let place = Place::new("deleted");
        let path = place.picture("lake.png", &png(&pixels(60, 30)));
        let vault = place.vault();
        vault.save_now(&path, &hash(&path), &crop(0.1)).unwrap();
        let edited = std::fs::read(&path).unwrap();
        std::fs::remove_dir_all(vault.root()).unwrap();
        assert!(vault.open(&path).unwrap().record.is_none());
        vault.save_now(&path, &hash(&path), &crop(0.1)).unwrap();
        vault.restore(&path, &hash(&path)).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), edited);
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
            vault.save_now(&path, &opened.hash, &crop(0.2)).unwrap_err(),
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
        let saved = vault.save_now(&path, &hash(&path), &crop(0.2)).unwrap();
        let moved = path.with_file_name("river.png");
        std::fs::rename(&path, &moved).unwrap();
        let opened = vault.open(&moved).unwrap();
        assert_eq!(opened.record.unwrap().id, saved.record.id);
        vault.save_now(&moved, &opened.hash, &crop(0.3)).unwrap();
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
            let error = vault.save_now(path, &opened.hash, &crop(0.2)).unwrap_err();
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
        let saved = vault.save_now(&path, &hash(&path), &crop(0.2)).unwrap();
        let edited = std::fs::read(&path).unwrap();
        std::fs::write(vault.file(&saved.record, &saved.record.original), b"junk").unwrap();
        assert!(vault.restore(&path, &hash(&path)).is_err());
        assert!(vault.save_now(&path, &hash(&path), &crop(0.3)).is_err());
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
        place
            .vault()
            .save_now(&path, &hash(&path), &crop(0.2))
            .unwrap();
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
