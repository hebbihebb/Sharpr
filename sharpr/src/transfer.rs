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
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    device: u64,
    inode: u64,
    changed: (i64, i64),
}

fn metadata(path: &Path, folder: bool) -> Result<Stamp, String> {
    let m = path
        .symlink_metadata()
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
    // Reject aliases instead of admitting a path that might escape the current tree.
    // Test membership before any filesystem access to an incoming path.
    fn check(&self, path: &Path) -> Result<(), String> {
        if self.library.is_none()
            || self.roots.is_empty()
            || !path.is_absolute()
            || path.to_str().is_none()
            || path
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
            || !crate::buckets::visible(path, &self.roots, &self.disabled)
        {
            return Err("Choose a location in an enabled library folder".into());
        }
        if path.canonicalize().ok().as_deref() != Some(path) {
            return Err(format!("Unavailable or linked path: {}", path.display()));
        }
        Ok(())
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
            files.insert(path.clone(), metadata(path, false)?);
        }
        Ok(Snapshot {
            scope: self.clone(),
            files,
        })
    }
}

impl Snapshot {
    pub fn destination(self, dir: &Path, moving: bool) -> Result<Guard, String> {
        self.scope.check(dir)?;
        if dir.starts_with(&self.scope.work)
            || (moving && self.files.keys().any(|p| p.starts_with(&self.scope.work)))
        {
            return Err("Use Send to Work or Send Home for Workbench moves".into());
        }
        if moving && self.files.keys().any(|p| p.parent() == Some(dir)) {
            return Err("An image is already in that folder".into());
        }
        Ok(Guard {
            sources: self,
            directory: metadata(dir, true)?,
        })
    }
}

impl Guard {
    pub fn check(&self, path: &Path, dir: &Path) -> Result<(), String> {
        if self.sources.files.get(path) != Some(&metadata(path, false)?)
            || self.directory != metadata(dir, true)?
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
