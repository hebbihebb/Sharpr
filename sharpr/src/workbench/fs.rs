//! Descriptor-relative Linux filesystem operations for Workbench folders.

use std::collections::{HashMap, HashSet};
use std::fs::{File, Metadata, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use super::Folder;

pub const CROSS_DRIVE: &str = "Only images on the same drive can move to the Edit Bench";

pub struct Directory {
    file: File,
    pub path: PathBuf,
    pub mount: u64,
    mounts: Mounts,
}

fn fd_mount(file: &File) -> io::Result<u64> {
    let info = std::fs::read_to_string(format!("/proc/self/fdinfo/{}", file.as_raw_fd()))?;
    info.lines()
        .find_map(|line| line.strip_prefix("mnt_id:")?.trim().parse().ok())
        .ok_or_else(|| io::Error::other("the folder's mount could not be identified"))
}

#[derive(Clone)]
pub struct Mounts {
    remote_ids: Arc<HashSet<u64>>,
    points: Arc<HashMap<PathBuf, bool>>,
}

fn mount_path(field: &[u8]) -> PathBuf {
    // mountinfo escapes spaces, tabs, newlines and backslashes as octal.
    let mut raw = Vec::new();
    let mut index = 0;
    while index < field.len() {
        if let Some([b'\\', a @ b'0'..=b'3', b @ b'0'..=b'7', c @ b'0'..=b'7']) =
            field.get(index..index + 4)
        {
            raw.push((a - b'0') * 64 + (b - b'0') * 8 + (c - b'0'));
            index += 4;
        } else {
            raw.push(field[index]);
            index += 1;
        }
    }
    std::ffi::OsString::from_vec(raw).into()
}

impl Mounts {
    pub fn read() -> io::Result<Self> {
        let info = std::fs::read("/proc/self/mountinfo")?;
        Ok(Self::parse(&info))
    }

    fn parse(info: &[u8]) -> Self {
        let mut points = HashMap::new();
        let mut remote_ids = HashSet::new();
        for line in info.split(|&byte| byte == b'\n') {
            let mut fields = line.split(|&byte| byte == b' ');
            let Some(id) = fields
                .next()
                .and_then(|field| std::str::from_utf8(field).ok())
                .and_then(|id| id.parse().ok())
            else {
                continue;
            };
            let Some(path) = fields.nth(3) else { continue };
            let Some(kind) = fields
                .skip_while(|field| *field != b"-")
                .nth(1)
                .and_then(|kind| std::str::from_utf8(kind).ok())
            else {
                continue;
            };
            let remote = matches!(
                kind,
                "nfs"
                    | "nfs4"
                    | "cifs"
                    | "smb3"
                    | "smbfs"
                    | "9p"
                    | "afs"
                    | "ceph"
                    | "coda"
                    | "davfs"
                    | "gfs"
                    | "gfs2"
                    | "glusterfs"
                    | "lustre"
                    | "ocfs2"
                    | "virtiofs"
                    | "autofs"
            ) || (kind.starts_with("fuse")
                && !matches!(kind, "fuseblk" | "fuse.ntfs-3g"));
            if remote {
                remote_ids.insert(id);
            }
            points
                .entry(mount_path(path))
                .and_modify(|value| *value |= remote)
                .or_insert(remote);
        }
        Self {
            points: Arc::new(points),
            remote_ids: Arc::new(remote_ids),
        }
    }
}

impl Directory {
    fn open(path: PathBuf, pinned: &Path, mounts: &Mounts) -> io::Result<Self> {
        if mounts.points.get(&path) == Some(&true) {
            return Err(io::Error::other("Workbenches need a local drive"));
        }
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(pinned)?;
        let mount = fd_mount(&file)?;
        if mounts.remote_ids.contains(&mount) {
            return Err(io::Error::other("Workbenches need a local drive"));
        }
        Ok(Self {
            mount,
            file,
            path,
            mounts: mounts.clone(),
        })
    }

    pub fn absolute(path: &Path, mounts: &Mounts) -> io::Result<Self> {
        let slash = Path::new("/");
        let mut dir = Self::open(slash.into(), slash, mounts)?;
        for part in path
            .strip_prefix(slash)
            .map_err(io::Error::other)?
            .components()
        {
            let Component::Normal(name) = part else {
                return Err(io::Error::other("use an absolute path without traversal"));
            };
            let name = Path::new(name);
            dir = Self::open(dir.path.join(name), &dir.pinned().join(name), mounts)?;
        }
        Ok(dir)
    }

    pub fn below(&self, relative: &Path) -> io::Result<Self> {
        let mut current = Self {
            file: self.file.try_clone()?,
            path: self.path.clone(),
            mount: self.mount,
            mounts: self.mounts.clone(),
        };
        for part in relative.components() {
            let Component::Normal(name) = part else {
                return Err(io::Error::other("use a folder within the library"));
            };
            current = current.child(Path::new(name))?;
        }
        Ok(current)
    }

    pub fn child(&self, name: &Path) -> io::Result<Self> {
        let path = self.path.join(name);
        if self.mounts.points.contains_key(&path) {
            return Err(io::Error::other(
                "nested mounts are unavailable in Workbenches",
            ));
        }
        let dir = Self::open(path, &self.pinned().join(name), &self.mounts)?;
        if dir.mount != self.mount {
            return Err(io::Error::other(
                "nested mounts are unavailable in Workbenches",
            ));
        }
        Ok(dir)
    }

    pub fn mkdir(&self, name: &Path) -> io::Result<()> {
        std::fs::create_dir(self.pinned().join(name))
    }

    pub fn remove_empty(&self, child: &Directory) {
        let Some(name) = child.path.file_name() else {
            return;
        };
        if self
            .child(Path::new(name))
            .is_ok_and(|current| current.same_as(child))
        {
            let _ = std::fs::remove_dir(self.pinned().join(name));
        }
    }

    pub fn pinned(&self) -> PathBuf {
        PathBuf::from(format!("/proc/self/fd/{}", self.file.as_raw_fd()))
    }

    pub fn current_path(&self) -> PathBuf {
        self.pinned()
            .read_link()
            .unwrap_or_else(|_| self.path.clone())
    }

    pub fn folder(&self) -> io::Result<Folder> {
        let meta = self.file.metadata()?;
        let birth = meta
            .created()
            .ok()
            .map(|time| match time.duration_since(std::time::UNIX_EPOCH) {
                Ok(age) => age.as_nanos().to_string(),
                Err(age) => format!("-{}", age.duration().as_nanos()),
            })
            .unwrap_or_default();
        Ok(Folder {
            path: self.path.clone(),
            dev: meta.dev(),
            ino: meta.ino(),
            birth,
        })
    }

    fn same_as(&self, other: &Self) -> bool {
        self.mount == other.mount
            && self
                .folder()
                .ok()
                .zip(other.folder().ok())
                .is_some_and(|(a, b)| a == b)
    }

    pub fn verify(&self, mounts: &Mounts) -> Result<(), String> {
        if Self::absolute(&self.path, mounts).is_ok_and(|current| current.same_as(self)) {
            Ok(())
        } else {
            Err(format!(
                "Folder changed while Sharpr was working: {}",
                self.path.display()
            ))
        }
    }

    pub fn is_mountpoint(&self, name: &Path) -> bool {
        self.mounts.points.contains_key(&self.path.join(name))
    }

    pub fn entry(&self, name: &Path) -> io::Result<Metadata> {
        self.pinned().join(name).symlink_metadata()
    }

    pub fn open_file(&self, name: &Path) -> io::Result<File> {
        if self.is_mountpoint(name) {
            return Err(io::Error::other(
                "nested mounts are unavailable in Workbenches",
            ));
        }
        OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(self.pinned().join(name))
    }

    pub fn create_file_exclusive(&self, name: &Path) -> io::Result<File> {
        if self.is_mountpoint(name) {
            return Err(io::Error::other(
                "nested mounts are unavailable in Workbenches",
            ));
        }
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(self.pinned().join(name))
    }

    pub fn unlink(&self, name: &Path) -> io::Result<()> {
        std::fs::remove_file(self.pinned().join(name))
    }

    pub fn rename(&self, name: &Path, dest: &Self, new_name: &Path) -> io::Result<()> {
        crate::file_ops::rename_no_replace_at(
            self.file.as_raw_fd(),
            name,
            dest.file.as_raw_fd(),
            new_name,
        )
    }

    /// Swaps two names in this folder in one step (`RENAME_EXCHANGE`).
    pub fn exchange(&self, a: &Path, b: &Path) -> io::Result<()> {
        crate::file_ops::exchange_at(self.file.as_raw_fd(), a, b)
    }

    pub fn sync(&self) -> io::Result<()> {
        self.file.sync_all()
    }
}
