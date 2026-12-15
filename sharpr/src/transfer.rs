//! File identity and scope checks for clipboard and drag transfers. Worker only.
use std::collections::HashMap;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use crate::model::LibraryManager;

pub(crate) const MAX_ITEMS: usize = 10_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Scope {
    pub library: Option<String>,
    pub roots: Vec<PathBuf>,
    pub disabled: Vec<PathBuf>,
    pub work: PathBuf,
    /// The Work folder from before D66, still read where it is.
    pub legacy: Option<PathBuf>,
}

impl Scope {
    /// Whether `path` is in the Edit Bench folder or the old Work folder.
    pub fn in_work_folder(&self, path: &Path) -> bool {
        path.starts_with(&self.work)
            || self
                .legacy
                .as_ref()
                .is_some_and(|legacy| path.starts_with(legacy))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    device: u64,
    inode: u64,
    changed: (i64, i64),
}

fn metadata(path: &Path, folder: bool, follow_link: bool) -> Result<Stamp, String> {
    let m = if folder && follow_link {
        std::fs::metadata(path)
    } else {
        path.symlink_metadata()
    }
    .map_err(|e| format!("{}: {e}", path.display()))?;
    if (folder && !m.is_dir()) || (!folder && !m.is_file()) {
        return Err("Only regular files and real destination folders are supported".into());
    }
    Ok(Stamp {
        device: m.dev(),
        inode: m.ino(),
        changed: if folder {
            (0, 0)
        } else {
            (m.ctime(), m.ctime_nsec())
        },
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Snapshot {
    pub scope: Scope,
    files: HashMap<PathBuf, Stamp>,
}

#[derive(Debug)]
pub(crate) struct Guard {
    sources: Snapshot,
    directory: Stamp,
}

impl Scope {
    fn is_root(&self, path: &Path) -> bool {
        self.roots.iter().any(|root| root == path)
    }

    // Reject aliases below a configured library root while allowing symlinks
    // above (or at) the configured root itself.
    // Test membership before any filesystem access to an incoming path.
    fn canonical_path(&self, path: &Path) -> Result<PathBuf, String> {
        if self.library.is_none()
            || self.roots.is_empty()
            || !path.is_absolute()
            || path.to_str().is_none()
            || path.components().any(|c| {
                matches!(
                    c,
                    std::path::Component::ParentDir | std::path::Component::CurDir
                )
            })
            || !crate::buckets::visible(path, &self.roots, &self.disabled)
        {
            return Err("Choose a location in an enabled library folder".into());
        }
        let canonical = path
            .canonicalize()
            .map_err(|_| format!("Unavailable or linked path: {}", path.display()))?;
        let matched_root = self.roots.iter().any(|root| {
            path.strip_prefix(root).ok().is_some_and(|rel| {
                root.canonicalize()
                    .ok()
                    .is_some_and(|canonical_root| canonical_root.join(rel) == canonical)
            })
        });
        if !matched_root {
            return Err(format!("Unavailable or linked path: {}", path.display()));
        }
        if self.disabled.iter().any(|disabled| {
            disabled
                .canonicalize()
                .ok()
                .is_some_and(|canonical_disabled| canonical.starts_with(&canonical_disabled))
        }) {
            return Err("Choose a location in an enabled library folder".into());
        }
        Ok(canonical)
    }

    fn check(&self, path: &Path) -> Result<PathBuf, String> {
        self.canonical_path(path)
    }

    pub fn snapshot(&self, paths: &[PathBuf]) -> Result<Snapshot, String> {
        if paths.is_empty() || paths.len() > MAX_ITEMS {
            return Err(format!("Select between 1 and {MAX_ITEMS} images"));
        }
        let mut files = HashMap::with_capacity(paths.len());
        for path in paths {
            self.check(path)?;
            if !LibraryManager::is_image(path) {
                return Err("Only supported image files can be transferred".into());
            }
            files.insert(path.clone(), metadata(path, false, false)?);
        }
        Ok(Snapshot {
            scope: self.clone(),
            files,
        })
    }
}

impl Snapshot {
    pub fn destination(self, dir: &Path, moving: bool) -> Result<Guard, String> {
        let canonical_dir = self.scope.check(dir)?;
        let canonical_work: Vec<PathBuf> = std::iter::once(&self.scope.work)
            .chain(self.scope.legacy.as_ref())
            .filter_map(|work| work.canonicalize().ok())
            .collect();
        let in_work = |path: &Path, canonical: Option<&Path>| {
            self.scope.in_work_folder(path)
                || canonical_work.iter().any(|work| {
                    canonical.map(|c| c.starts_with(work)).unwrap_or_else(|| {
                        path.canonicalize()
                            .ok()
                            .is_some_and(|c| c.starts_with(work))
                    })
                })
        };
        if in_work(dir, Some(&canonical_dir))
            || (moving && self.files.keys().any(|p| in_work(p, None)))
        {
            return Err("Use Send to Edit Bench or Copy Winner Home instead".into());
        }
        if moving && self.files.keys().any(|p| p.parent() == Some(dir)) {
            return Err("An image is already in that folder".into());
        }
        let directory = metadata(dir, true, self.scope.is_root(dir))?;
        Ok(Guard {
            sources: self,
            directory,
        })
    }
}

impl Guard {
    pub fn check(&self, path: &Path, dir: &Path) -> Result<(), String> {
        let dir_follow = self.sources.scope.is_root(dir);
        if self.sources.files.get(path) != Some(&metadata(path, false, false)?)
            || self.directory != metadata(dir, true, dir_follow)?
        {
            return Err("The image or destination changed. Select it again.".into());
        }
        Ok(())
    }
}

#[test]
fn transfer_rechecks_source_identity_and_rejects_aliases() {
    use std::fs;
    let root = std::env::temp_dir().join(format!("sharpr-transfer-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let dest = root.join("target");
    let disabled = root.join("disabled");
    fs::create_dir(&dest).unwrap();
    fs::create_dir(&disabled).unwrap();
    let src = root.join("original.jpg");
    fs::write(&src, b"original").unwrap();
    let scope = Scope {
        library: Some("library".into()),
        roots: vec![root.clone()],
        disabled: vec![disabled.clone()],
        work: root.join("Work"),
        legacy: None,
    };
    let snapshot = scope.snapshot(std::slice::from_ref(&src)).unwrap();
    assert!(snapshot.clone().destination(&root, true).is_err());
    assert!(snapshot.clone().destination(&disabled, false).is_err());
    std::os::unix::fs::symlink(&disabled, root.join("alias")).unwrap();
    assert!(snapshot
        .clone()
        .destination(&root.join("alias"), false)
        .is_err());
    assert!(scope.snapshot(&[root.join("../other.jpg")]).is_err());
    let guard = snapshot.destination(&dest, true).unwrap();
    guard.check(&src, &dest).unwrap();
    fs::rename(&src, root.join("original-kept.jpg")).unwrap();
    fs::write(&src, b"replacement").unwrap();
    assert!(guard.check(&src, &dest).is_err());
    assert_eq!(
        fs::read(root.join("original-kept.jpg")).unwrap(),
        b"original"
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn transfer_allows_symlinked_root_ancestor_and_rejects_links_below_root() {
    use std::fs;
    let base = std::env::temp_dir().join(format!("sharpr-transfer-sym-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let real_parent = base.join("real");
    let real_root = real_parent.join("Walls");
    let real_sub = real_root.join("Sub");
    let real_disabled = real_root.join("Private");
    let real_work = real_root.join("Work");
    fs::create_dir_all(&real_sub).unwrap();
    fs::create_dir_all(&real_disabled).unwrap();
    fs::create_dir_all(&real_work).unwrap();
    let real_src = real_sub.join("peak.png");
    fs::write(&real_src, b"peak-bytes").unwrap();

    // Symlink above the library root (e.g. ~/Pictures -> /mnt/drive/Photos).
    let link_parent = base.join("Pictures");
    std::os::unix::fs::symlink(&real_parent, &link_parent).unwrap();
    let logical_root = link_parent.join("Walls");
    let logical_sub = logical_root.join("Sub");
    let logical_src = logical_sub.join("peak.png");
    let logical_disabled = logical_root.join("Private");

    // Symlink at the library root itself (e.g. ~/Walls -> /mnt/drive/Walls).
    let root_symlink = base.join("WallsLink");
    std::os::unix::fs::symlink(&real_root, &root_symlink).unwrap();

    // Symlink inside the library root must still be rejected.
    std::os::unix::fs::symlink(&real_disabled, real_root.join("alias_disabled")).unwrap();
    std::os::unix::fs::symlink(&real_src, real_root.join("alias.png")).unwrap();

    let scope = Scope {
        library: Some("library".into()),
        roots: vec![
            logical_root.clone(),
            root_symlink.clone(),
            real_root.clone(),
        ],
        disabled: vec![logical_disabled.clone()],
        work: logical_root.join("Work"),
        legacy: None,
    };

    // Allowed: file under a symlinked parent of the library root, moving to logical root.
    let snapshot = scope.snapshot(std::slice::from_ref(&logical_src)).unwrap();
    let guard = snapshot.clone().destination(&logical_root, true).unwrap();
    guard.check(&logical_src, &logical_root).unwrap();

    // Allowed: dropping directly into a library root that is itself a symlink.
    let root_src = root_symlink.join("Sub").join("peak.png");
    let root_snap = scope.snapshot(std::slice::from_ref(&root_src)).unwrap();
    let root_guard = root_snap.destination(&root_symlink, true).unwrap();
    root_guard.check(&root_src, &root_symlink).unwrap();

    // Rejected: symlinks inside the library root.
    assert!(snapshot
        .clone()
        .destination(&logical_root.join("alias_disabled"), false)
        .is_err());
    assert!(scope.snapshot(&[logical_root.join("alias.png")]).is_err());

    // Rejected: canonical path into a folder disabled via logical symlink path.
    assert!(snapshot.clone().destination(&real_disabled, false).is_err());

    // Rejected: canonical path into Work configured via logical symlink path.
    assert!(snapshot.destination(&real_work, false).is_err());

    fs::remove_dir_all(base).unwrap();
}

#[test]
fn the_old_work_folder_is_guarded_like_the_edit_bench() {
    use std::fs;
    let root = std::env::temp_dir().join(format!("sharpr-transfer-legacy-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let legacy = root.join("Work");
    let originals = legacy.join("tower/originals");
    let dest = root.join("Wallpapers");
    fs::create_dir_all(&originals).unwrap();
    fs::create_dir_all(&dest).unwrap();
    let kept = originals.join("tower.png");
    fs::write(&kept, b"original").unwrap();
    let outside = dest.join("other.png");
    fs::write(&outside, b"other").unwrap();
    let scope = Scope {
        library: Some("library".into()),
        roots: vec![root.clone()],
        disabled: Vec::new(),
        work: root.join("Sharpr Edits"),
        legacy: Some(legacy.clone()),
    };
    // Cutting an original out of the old Work folder is refused, and so is
    // pasting into it.
    let from_work = scope.snapshot(std::slice::from_ref(&kept)).unwrap();
    assert!(from_work.clone().destination(&dest, true).is_err());
    assert!(from_work.destination(&dest, false).is_ok());
    let into_work = scope.snapshot(std::slice::from_ref(&outside)).unwrap();
    assert!(into_work.destination(&originals, false).is_err());
    fs::remove_dir_all(&root).unwrap();
}
