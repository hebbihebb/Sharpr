//! What changed on disk under the images Sharpr is showing: edited in place,
//! arrived, or gone. GTK-free: `look` does the blocking reads on a worker and
//! `Tracker` decides from what it saw.
//!
//! A change counts only once the same stamp has been seen twice, at least
//! `SETTLE` apart on the monotonic clock, so a file that is still being
//! written (or replaced by delete-then-write) is not shown half done. Empty
//! files and the names browsers and editors use while writing never count.

use std::collections::{HashMap, HashSet};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::{Scope, Workbench};
use crate::model::walk::is_hidden;
use crate::model::LibraryManager;

/// How long a stamp must stay the same before it counts.
pub const SETTLE: Duration = Duration::from_millis(300);

/// What identifies one version of a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub dev: u64,
    pub ino: u64,
    pub size: u64,
    /// Signed, so files dated before 1970 compare like any other.
    pub mtime_ns: i64,
}

impl Stamp {
    /// `None` if there is no regular file at `path`.
    pub fn read(path: &Path) -> Option<Self> {
        let meta = std::fs::metadata(path).ok().filter(|meta| meta.is_file())?;
        let (size, mtime_ns) = crate::fingerprint::file_stamp(&meta);
        Some(Self {
            dev: meta.dev(),
            ino: meta.ino(),
            size,
            mtime_ns,
        })
    }
}

/// Names used while a file is still being downloaded or saved.
pub fn is_unfinished_name(path: &Path) -> bool {
    let Some(name) = path.file_name() else {
        return true;
    };
    if is_hidden(name) || name.as_encoded_bytes().ends_with(b"~") {
        return true;
    }
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            [
                "crdownload",
                "part",
                "partial",
                "tmp",
                "temp",
                "download",
                "filepart",
                "opdownload",
            ]
            .iter()
            .any(|unfinished| extension.eq_ignore_ascii_case(unfinished))
        })
}

/// Where new images may appear in the view being shown.
#[derive(Clone, Debug)]
pub enum Watched {
    /// Search results and buckets: nothing arrives on its own.
    Rows,
    /// One folder, not its subfolders.
    Folder(PathBuf),
    /// A Workbench and every subfolder.
    Workbench(Scope, Workbench),
}

/// What a worker found on disk.
#[derive(Clone, Debug, Default)]
pub struct Look {
    /// Every shown and listed path; `None` where there is no file.
    pub stamps: HashMap<PathBuf, Option<Stamp>>,
    /// Finished-looking images in the watched folders.
    pub listed: Vec<PathBuf>,
    /// The watched Workbench's subfolders, to put monitors on.
    pub folders: Vec<PathBuf>,
    /// Whether the folders were listed. `false` when only the shown rows
    /// were looked at, or the folder could not be read.
    pub listed_ok: bool,
    /// The watched folder could not be read: its rows are not reported gone,
    /// since a drive that went away has not deleted anything.
    pub unreadable: bool,
}

/// Reads the stamps of `shown`, and lists `watched` if `list` is set.
/// Blocking: call on a worker.
pub fn look(shown: &[PathBuf], watched: &Watched, list: bool) -> Look {
    let mut look = Look::default();
    if list {
        let listing = match watched {
            Watched::Rows => None,
            Watched::Folder(folder) => Some(list_folder(folder)),
            Watched::Workbench(scope, workbench) => {
                Some(super::tree(scope, workbench).map(|(images, folders)| {
                    look.folders = folders;
                    images
                }))
            }
        };
        match listing {
            Some(Ok(images)) => {
                look.listed = images
                    .into_iter()
                    .filter(|path| !is_unfinished_name(path))
                    .collect();
                look.listed_ok = true;
            }
            Some(Err(_)) => look.unreadable = true,
            None => {}
        }
    }
    for path in shown.iter().chain(&look.listed) {
        if !look.stamps.contains_key(path) {
            look.stamps.insert(path.clone(), Stamp::read(path));
        }
    }
    look
}

fn list_folder(folder: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = std::fs::read_dir(folder).map_err(|error| error.to_string())?;
    Ok(entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
        .map(|entry| entry.path())
        .filter(|path| LibraryManager::is_image(path))
        .collect())
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Changes {
    /// Shown images whose bytes were replaced or edited.
    pub changed: Vec<PathBuf>,
    /// Finished images the view does not show yet.
    pub arrived: Vec<PathBuf>,
    /// Shown images that are no longer there.
    pub removed: Vec<PathBuf>,
    /// Something is still settling: look again after `SETTLE`.
    pub again: bool,
}

/// Remembers the version of every image shown this session, so an edit made
/// while another folder was open is noticed on the way back.
#[derive(Default)]
pub struct Tracker {
    known: HashMap<PathBuf, Stamp>,
    pending: HashMap<PathBuf, (Option<Stamp>, Instant)>,
}

impl Tracker {
    pub fn observe(&mut self, shown: &[PathBuf], look: &Look, now: Instant) -> Changes {
        let mut changes = Changes::default();
        let mut seen: HashSet<&Path> = HashSet::new();
        for path in shown {
            let Some(&current) = look.stamps.get(path) else {
                continue;
            };
            seen.insert(path);
            match current {
                None => {
                    if !look.unreadable && self.settled(path, None, now) {
                        self.known.remove(path);
                        changes.removed.push(path.clone());
                    }
                }
                // Truncated while being rewritten: wait for its content.
                Some(stamp) if stamp.size == 0 => {
                    self.pending.remove(path);
                }
                Some(stamp) => match self.known.get(path) {
                    None => {
                        self.known.insert(path.clone(), stamp);
                        self.pending.remove(path);
                    }
                    Some(known) if *known == stamp => {
                        self.pending.remove(path);
                    }
                    Some(_) => {
                        if self.settled(path, Some(stamp), now) {
                            self.known.insert(path.clone(), stamp);
                            changes.changed.push(path.clone());
                        }
                    }
                },
            }
        }
        let shown_set: HashSet<&Path> = shown.iter().map(PathBuf::as_path).collect();
        for path in &look.listed {
            if shown_set.contains(path.as_path()) {
                continue;
            }
            let Some(&Some(stamp)) = look.stamps.get(path) else {
                continue;
            };
            if stamp.size == 0 {
                continue;
            }
            seen.insert(path);
            if self.settled(path, Some(stamp), now) {
                // The same path may have been shown before with other bytes.
                self.known.insert(path.clone(), stamp);
                changes.arrived.push(path.clone());
            }
        }
        if look.listed_ok {
            self.pending.retain(|path, _| seen.contains(path.as_path()));
        }
        changes.again = seen.iter().any(|path| self.pending.contains_key(*path));
        changes
    }

    fn settled(&mut self, path: &Path, current: Option<Stamp>, now: Instant) -> bool {
        match self.pending.get(path) {
            Some((seen, since)) if *seen == current => {
                let done = now.duration_since(*since) >= SETTLE;
                if done {
                    self.pending.remove(path);
                }
                done
            }
            _ => {
                self.pending.insert(path.to_path_buf(), (current, now));
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("sharpr-reconcile-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn stamp(size: u64, mtime_ns: i64) -> Option<Stamp> {
        Some(Stamp {
            dev: 1,
            ino: 2,
            size,
            mtime_ns,
        })
    }

    fn rows(entries: &[(&str, Option<Stamp>)]) -> (Vec<PathBuf>, Look) {
        let paths: Vec<PathBuf> = entries.iter().map(|(path, _)| path.into()).collect();
        let look = Look {
            stamps: entries
                .iter()
                .map(|(path, stamp)| (path.into(), *stamp))
                .collect(),
            ..Look::default()
        };
        (paths, look)
    }

    #[test]
    fn an_edit_counts_once_its_stamp_has_settled() {
        let mut tracker = Tracker::default();
        let start = Instant::now();
        let (shown, before) = rows(&[("/w/a.png", stamp(10, 1))]);
        assert_eq!(tracker.observe(&shown, &before, start), Changes::default());

        let (_, writing) = rows(&[("/w/a.png", stamp(4, 2))]);
        let first = tracker.observe(&shown, &writing, start + SETTLE);
        assert!(first.changed.is_empty() && first.again);
        // Still growing: the wait starts over.
        let (_, done) = rows(&[("/w/a.png", stamp(20, 3))]);
        let second = tracker.observe(&shown, &done, start + SETTLE * 2);
        assert!(second.changed.is_empty() && second.again);
        let early = tracker.observe(&shown, &done, start + SETTLE * 2 + SETTLE / 2);
        assert!(early.changed.is_empty() && early.again);
        let settled = tracker.observe(&shown, &done, start + SETTLE * 3);
        assert_eq!(settled.changed, vec![PathBuf::from("/w/a.png")]);
        assert!(!settled.again);
        assert_eq!(
            tracker.observe(&shown, &done, start + SETTLE * 4),
            Changes::default()
        );
    }

    #[test]
    fn a_same_size_edit_before_1970_is_still_an_edit() {
        let mut tracker = Tracker::default();
        let start = Instant::now();
        let (shown, old) = rows(&[("/w/a.png", stamp(10, -5_000))]);
        tracker.observe(&shown, &old, start);
        let (_, new) = rows(&[("/w/a.png", stamp(10, -4_000))]);
        tracker.observe(&shown, &new, start);
        assert_eq!(
            tracker.observe(&shown, &new, start + SETTLE).changed.len(),
            1
        );
    }

    #[test]
    fn empty_files_wait_and_removals_need_two_looks() {
        let mut tracker = Tracker::default();
        let start = Instant::now();
        let (shown, there) = rows(&[("/w/a.png", stamp(10, 1))]);
        tracker.observe(&shown, &there, start);

        let (_, empty) = rows(&[("/w/a.png", stamp(0, 2))]);
        assert_eq!(
            tracker.observe(&shown, &empty, start + SETTLE),
            Changes::default()
        );

        let (_, gone) = rows(&[("/w/a.png", None)]);
        assert!(tracker.observe(&shown, &gone, start).removed.is_empty());
        // Written again before the second look: an edit, not a removal.
        let (_, back) = rows(&[("/w/a.png", stamp(11, 3))]);
        let changes = tracker.observe(&shown, &back, start + SETTLE);
        assert!(changes.removed.is_empty() && changes.again);

        tracker.observe(&shown, &gone, start + SETTLE * 2);
        assert_eq!(
            tracker.observe(&shown, &gone, start + SETTLE * 3).removed,
            vec![PathBuf::from("/w/a.png")]
        );
    }

    #[test]
    fn an_unreadable_folder_removes_nothing() {
        let mut tracker = Tracker::default();
        let start = Instant::now();
        let (shown, mut gone) = rows(&[("/w/a.png", None)]);
        gone.unreadable = true;
        tracker.observe(&shown, &gone, start);
        assert!(tracker
            .observe(&shown, &gone, start + SETTLE)
            .removed
            .is_empty());
    }

    #[test]
    fn arrivals_settle_and_a_burst_arrives_together() {
        let mut tracker = Tracker::default();
        let start = Instant::now();
        let mut look = Look {
            listed_ok: true,
            ..Look::default()
        };
        for n in 0..200 {
            let path = PathBuf::from(format!("/w/seed-{n:03}.png"));
            look.listed.push(path.clone());
            look.stamps.insert(path, stamp(10, n));
        }
        let first = tracker.observe(&[], &look, start);
        assert!(first.arrived.is_empty() && first.again);
        let second = tracker.observe(&[], &look, start + SETTLE);
        assert_eq!(second.arrived.len(), 200);
        assert!(!second.again);
    }

    #[test]
    fn partial_downloads_and_hidden_files_never_arrive() {
        for name in [
            "a.png.crdownload",
            "a.png.part",
            "a.tmp",
            "a.PARTIAL",
            "a.png~",
            ".a.png",
        ] {
            assert!(
                is_unfinished_name(Path::new("/w").join(name).as_path()),
                "{name}"
            );
        }
        assert!(!is_unfinished_name(Path::new("/w/part.png")));

        let dir = TempDir::new("partial");
        for name in ["done.png", "half.png.crdownload", "half.png.part", ".x.png"] {
            std::fs::write(dir.0.join(name), b"x").unwrap();
        }
        std::fs::write(dir.0.join("empty.png"), b"").unwrap();
        let watched = Watched::Folder(dir.0.clone());
        let mut tracker = Tracker::default();
        let start = Instant::now();
        tracker.observe(&[], &look(&[], &watched, true), start);
        let changes = tracker.observe(&[], &look(&[], &watched, true), start + SETTLE);
        assert_eq!(changes.arrived, vec![dir.0.join("done.png")]);
    }

    #[test]
    fn real_files_report_in_place_edits() {
        let dir = TempDir::new("edit");
        let path = dir.0.join("a.png");
        std::fs::write(&path, b"one").unwrap();
        let shown = vec![path.clone()];
        let mut tracker = Tracker::default();
        let start = Instant::now();
        let seen = look(&shown, &Watched::Rows, false);
        assert_eq!(tracker.observe(&shown, &seen, start), Changes::default());
        std::fs::write(&path, b"three").unwrap();
        let seen = look(&shown, &Watched::Rows, false);
        tracker.observe(&shown, &seen, start);
        assert_eq!(
            tracker.observe(&shown, &seen, start + SETTLE).changed,
            shown
        );
    }
}
