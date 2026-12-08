use super::fs::CROSS_DRIVE;
use super::*;
use crate::tags::TagDatabase;
use std::fs;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::symlink;
use std::os::unix::fs::MetadataExt;

struct Fixture {
    base: PathBuf,
    scope: Scope,
    index: LibraryIndex,
    tags: TagDatabase,
}

impl Fixture {
    fn new() -> Self {
        let base = std::env::temp_dir().join(format!(
            "sharpr-workbench-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
        ));
        let library = base.join("Pictures");
        fs::create_dir_all(&library).unwrap();
        let scope = Scope {
            root: library.join("Work"),
            library_roots: vec![library],
            disabled: vec![],
        };
        let index = LibraryIndex::open_in_memory().unwrap();
        let tags = TagDatabase::open_in_memory().unwrap();
        crate::buckets::migrate(&index, &tags, &base.join("backups")).unwrap();
        index.migrate_workbenches().unwrap();
        Self {
            base,
            scope,
            index,
            tags,
        }
    }

    fn source(&self, relative: &str, bytes: &[u8]) -> PathBuf {
        let path = self.scope.library_roots[0].join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        path
    }

    fn send(&self, name: &str, path: &Path) -> Result<Sent, String> {
        SendBatch::new(
            &self.index,
            &self.tags,
            &self.scope,
            Destination::New(name.into()),
        )?
        .send_to_work(path)
    }

    fn send_to_existing(&self, workbench: Workbench, path: &Path) -> Result<Sent, String> {
        SendBatch::new(
            &self.index,
            &self.tags,
            &self.scope,
            Destination::Existing(workbench),
        )?
        .send_to_work(path)
    }

    fn undo(&self, sent: &Sent) -> Result<(), String> {
        undo_send_to_work(&self.index, &self.tags, &self.scope, sent)
    }

    fn bucket(&self, paths: &[&Path]) -> i64 {
        let bucket = self
            .index
            .create_collection("test", None, "Keep", &[], None, None)
            .unwrap();
        let members = paths
            .iter()
            .map(|path| (path.to_path_buf(), None))
            .collect::<Vec<_>>();
        self.index.add_bucket_members(bucket.id, &members).unwrap();
        bucket.id
    }

    fn members(&self, id: i64) -> Vec<PathBuf> {
        self.index
            .bucket_members(&[id])
            .unwrap()
            .into_iter()
            .map(|row| row.last_path)
            .collect()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.base).unwrap();
    }
}

#[test]
fn send_to_work_and_undo_keep_bytes_tags_buckets_and_per_file_origins() {
    let f = Fixture::new();
    let first = f.source("Wallpapers/sky.png", b"first");
    let second = f.source("Downloads/sky.png", b"second");
    let third = f.source("Nature/lake.jpg", b"third");
    let id = f.bucket(&[&first, &second, &third]);
    f.tags.add_tag(&first, "keep");
    let mut batch =
        SendBatch::new(&f.index, &f.tags, &f.scope, Destination::New("Trip".into())).unwrap();
    let first_move = batch.send_to_work(&first).unwrap();
    let second_move = batch.send_to_work(&second).unwrap();
    let third_move = batch.send_to_work(&third).unwrap();
    assert_eq!(first_move.workbench.id, second_move.workbench.id);
    assert!(second_move
        .placed
        .ends_with("Trip/originals/sky (copy).png"));
    assert_eq!(fs::read(&first_move.placed).unwrap(), b"first");
    assert_eq!(fs::read(&second_move.placed).unwrap(), b"second");
    assert_eq!(fs::read(&third_move.placed).unwrap(), b"third");
    assert!(f.members(id).contains(&first_move.placed));
    assert_eq!(f.tags.tags_for_path(&first_move.placed), vec!["keep"]);
    let origins = f.index.workbench_test_origins(first_move.workbench.id);
    assert_eq!(
        origins,
        [
            second.parent().unwrap(),
            third.parent().unwrap(),
            first.parent().unwrap()
        ]
    );
    assert!(f.index.pending_workbench_moves().unwrap().is_empty());
    for sent in [&third_move, &second_move, &first_move] {
        f.undo(sent).unwrap();
    }
    assert_eq!(fs::read(&first).unwrap(), b"first");
    assert_eq!(fs::read(&second).unwrap(), b"second");
    assert_eq!(fs::read(&third).unwrap(), b"third");
    assert_eq!(f.members(id), vec![second, third, first.clone()]);
    assert_eq!(f.tags.tags_for_path(&first), vec!["keep"]);
    assert!(!first_move.workbench.folder.path.exists());
    assert!(f
        .index
        .workbench_test_origins(first_move.workbench.id)
        .is_empty());
}

#[test]
fn send_to_work_avoids_existing_names_and_both_kinds_of_tombstone() {
    let f = Fixture::new();
    let folder = f.scope.root.join("Manual/originals");
    fs::create_dir_all(&folder).unwrap();
    let taken = folder.join("sky.png");
    symlink("missing.png", &taken).unwrap();
    let old_bucket = folder.join("sky (copy).png");
    let id = f.bucket(&[&old_bucket]);
    let old_tag = folder.join("sky (copy 2).png");
    f.tags.add_tag(&old_tag, "legacy");
    let source = f.source("Wallpapers/sky.png", b"one");
    let workbench = discover(&f.index, &f.scope).unwrap().remove(0).workbench;
    let sent = f.send_to_existing(workbench, &source).unwrap();
    assert!(sent.placed.ends_with("sky (copy 3).png"));
    assert_eq!(fs::read_link(taken).unwrap(), Path::new("missing.png"));
    assert_eq!(f.members(id), vec![old_bucket]);
    assert_eq!(f.tags.tags_for_path(&old_tag), vec!["legacy"]);
    f.undo(&sent).unwrap();
    assert_eq!(fs::read(source).unwrap(), b"one");
    assert!(
        folder.is_dir(),
        "the pre-existing originals folder is retained"
    );
}

#[test]
fn send_to_work_rejects_cross_drive_without_creating_work() {
    let f = Fixture::new();
    let external = Path::new("/dev/shm").join(f.base.file_name().unwrap());
    fs::create_dir(&external).unwrap();
    let source = external.join("sky.png");
    fs::write(&source, b"other drive").unwrap();
    let mut scope = f.scope.clone();
    scope.library_roots.push(external.clone());
    let mut batch =
        SendBatch::new(&f.index, &f.tags, &scope, Destination::New("Trip".into())).unwrap();
    let result = batch.send_to_work(&source);
    let unchanged = fs::read(&source).unwrap();
    fs::remove_dir_all(external).unwrap();
    assert_eq!(result.unwrap_err(), CROSS_DRIVE);
    assert_eq!(unchanged, b"other drive");
    assert!(!scope.root.exists());
}

#[test]
fn send_to_work_checks_pinned_originals_again_after_substitution() {
    let f = Fixture::new();
    let source = f.source("Wallpapers/sky.png", b"stay");
    let elsewhere = f.base.join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    let originals = f.scope.root.join("Trip/originals");
    let detached = f.scope.root.join("Trip/detached");
    let mut batch =
        SendBatch::new(&f.index, &f.tags, &f.scope, Destination::New("Trip".into())).unwrap();
    let error = batch
        .send_with(&source, || {
            fs::rename(&originals, &detached).unwrap();
            symlink(&elsewhere, &originals).unwrap();
        })
        .unwrap_err();
    assert!(error.contains("Folder changed"), "{error}");
    assert_eq!(fs::read(source).unwrap(), b"stay");
    assert_eq!(fs::read_dir(elsewhere).unwrap().count(), 0);
    assert_eq!(fs::read_dir(detached).unwrap().count(), 0);
    assert!(f.index.pending_workbench_moves().unwrap().is_empty());
}

#[test]
fn send_to_work_rolls_back_a_database_commit_failure() {
    let f = Fixture::new();
    let source = f.source("Wallpapers/sky.png", b"undo on failure");
    let id = f.bucket(&[&source]);
    f.tags.add_tag(&source, "legacy");
    f.index.workbench_test_fail_commit();
    let error = f.send("Trip", &source).unwrap_err();
    assert!(
        error.contains("File left unchanged") && error.contains("FOREIGN KEY"),
        "{error}"
    );
    assert_eq!(fs::read(&source).unwrap(), b"undo on failure");
    assert!(!f.scope.root.join("Trip/originals/sky.png").exists());
    assert_eq!(f.members(id), vec![source.clone()]);
    assert_eq!(f.tags.tags_for_path(&source), vec!["legacy"]);
    assert!(f.index.pending_workbench_moves().unwrap().is_empty());
}

#[test]
fn interrupted_workbench_move_reports_the_existing_file_without_overwriting() {
    let f = Fixture::new();
    let from = f.source("Wallpapers/sky.png", b"image");
    let to = f.scope.root.join("Handmade/originals/sky.png");
    fs::create_dir_all(to.parent().unwrap()).unwrap();
    let meta = fs::metadata(&from).unwrap();
    f.index
        .stage_workbench_move(&PendingMove {
            from: from.clone(),
            to: to.clone(),
            dev: meta.dev(),
            ino: meta.ino(),
            fingerprint: crate::fingerprint::hash_file(&from).unwrap(),
        })
        .unwrap();
    fs::rename(&from, &to).unwrap();
    fs::write(&from, b"external").unwrap();
    let notices = interrupted_moves(&f.index, &f.scope, Some(&f.tags)).unwrap();
    assert!(notices[0].contains(to.to_str().unwrap()));
    assert_eq!(fs::read(from).unwrap(), b"external");
    assert_eq!(fs::read(&to).unwrap(), b"image");
    let work = &discover(&f.index, &f.scope).unwrap()[0].workbench;
    assert_eq!(images(&f.scope, work).unwrap(), vec![to]);
}

#[test]
fn undo_send_to_work_keeps_external_files_and_rejects_an_occupied_origin() {
    let f = Fixture::new();
    let source = f.source("Wallpapers/sky.png", b"original");
    let sent = f.send("Trip", &source).unwrap();
    let external = create_subfolder(&f.scope, &sent.workbench, "upscaled")
        .unwrap()
        .join("keep.png");
    fs::write(&external, b"keep").unwrap();
    fs::write(&source, b"new").unwrap();
    assert!(f.undo(&sent).unwrap_err().contains("already exists"));
    assert_eq!(fs::read(&source).unwrap(), b"new");
    assert_eq!(fs::read(&sent.placed).unwrap(), b"original");
    fs::remove_file(&source).unwrap();
    f.undo(&sent).unwrap();
    assert_eq!(fs::read(source).unwrap(), b"original");
    assert_eq!(fs::read(external).unwrap(), b"keep");
}

#[test]
fn workbench_discovery_tracks_folder_identity_and_skips_unsafe_descendants() {
    let f = Fixture::new();
    let old = f.scope.root.join("Trip");
    let renamed = f.scope.root.join("Renamed");
    fs::create_dir_all(old.join("nested")).unwrap();
    fs::write(old.join("nested/a.png"), b"nested").unwrap();
    symlink(&old, old.join("nested/loop")).unwrap();
    symlink(old.join("nested/a.png"), old.join("link.png")).unwrap();
    fs::create_dir(old.join(std::ffi::OsString::from_vec(vec![0xff]))).unwrap();
    let first = discover(&f.index, &f.scope).unwrap();
    assert_eq!(first.len(), 1);
    assert_eq!(
        images(&f.scope, &first[0].workbench).unwrap(),
        vec![old.join("nested/a.png")]
    );
    fs::rename(&old, &renamed).unwrap();
    fs::create_dir(&old).unwrap();
    let next = discover(&f.index, &f.scope).unwrap();
    assert_eq!(next.len(), 2);
    assert_eq!(next[0].workbench.id, first[0].workbench.id);
    assert_ne!(next[1].workbench.id, first[0].workbench.id);
    let mut disabled = f.scope.clone();
    disabled.disabled.push(renamed.join("nested"));
    assert!(images(&disabled, &next[0].workbench).unwrap().is_empty());
    assert!(create_subfolder(&f.scope, &next[0].workbench, "../unsafe").is_err());
    assert!(create_subfolder(&f.scope, &next[0].workbench, "nested").is_err());
    assert!(f
        .send_to_existing(next[0].workbench.clone(), &renamed.join("nested/a.png"))
        .unwrap_err()
        .contains("already in Work"));
}

#[test]
fn workbench_rejects_invalid_root_and_originals_entries() {
    let f = Fixture::new();
    let source = f.source("Wallpapers/sky.png", b"stay");
    let mut bad = f.scope.clone();
    bad.root = f.base.join("outside");
    assert!(bad.validate().is_err());
    bad.root = f.scope.root.clone();
    bad.disabled.push(bad.root.clone());
    assert!(bad.validate().is_err());
    let real = f.base.join("elsewhere");
    fs::create_dir(&real).unwrap();
    symlink(&real, &f.scope.root).unwrap();
    assert!(f.scope.validate().is_err());
    fs::remove_file(&f.scope.root).unwrap();
    fs::create_dir_all(f.scope.root.join("Manual")).unwrap();
    fs::write(f.scope.root.join("Manual/originals"), b"occupied").unwrap();
    let workbench = discover(&f.index, &f.scope).unwrap().remove(0).workbench;
    assert!(f
        .send_to_existing(workbench.clone(), &source)
        .unwrap_err()
        .contains("must be a real folder"));
    assert_eq!(fs::read(&source).unwrap(), b"stay");
    fs::remove_file(workbench.folder.path.join("originals")).unwrap();
    assert!(f.send_to_existing(workbench, &source).is_ok());
}

#[test]
fn workbench_names_handle_long_unicode_and_originals_and_refuse_hidden_or_lossy_paths() {
    let f = Fixture::new();
    let filename = format!("{}x.png", "æ".repeat(125));
    let source = f.source(&format!("Wallpapers/{filename}"), b"long");
    let name = suggested_name(&source);
    assert_eq!(name.len(), 180);
    let sent = f.send(&name, &source).unwrap();
    assert_eq!(
        sent.placed.file_name().unwrap(),
        source.file_name().unwrap()
    );
    f.undo(&sent).unwrap();
    let originals = f.source("Wallpapers/originals.png", b"originals");
    assert!(f
        .send("originals", &originals)
        .unwrap()
        .placed
        .ends_with("originals/originals/originals.png"));
    let hidden = f.source("Wallpapers/.secret.png", b"hidden");
    assert!(f.send("Hidden", &hidden).unwrap_err().contains("visible"));
    assert_eq!(fs::read(hidden).unwrap(), b"hidden");
    let lossy = source.with_file_name(std::ffi::OsString::from_vec(b"bad\xff.png".to_vec()));
    fs::write(&lossy, b"lossy").unwrap();
    assert!(f.send("Invalid", &lossy).unwrap_err().contains("UTF-8"));
    assert_eq!(fs::read(lossy).unwrap(), b"lossy");
}

#[test]
fn failed_workbench_commit_with_occupied_rollback_path_keeps_both_files() {
    let f = Fixture::new();
    let path = f.source("Wallpapers/sky.png", b"original");
    let placed = f.scope.root.join("Trip/originals/sky.png");
    fs::create_dir_all(placed.parent().unwrap()).unwrap();
    let bucket = f.bucket(&[&path]);
    f.index.workbench_test_fail_commit();
    let error = f
        .index
        .relocate_file_with(
            &path,
            &placed,
            &f.tags,
            |tx| {
                tx.execute("INSERT INTO fail_commit VALUES (-1)", [])
                    .map(|_| ())
            },
            || {
                crate::file_ops::rename_no_replace(&path, &placed).map_err(text)?;
                fs::write(&path, b"external replacement").map_err(text)
            },
            || crate::file_ops::rename_no_replace(&placed, &path).map_err(text),
        )
        .unwrap_err();
    assert!(error.contains(placed.to_str().unwrap()), "{error}");
    assert_eq!(fs::read(&path).unwrap(), b"external replacement");
    assert_eq!(fs::read(&placed).unwrap(), b"original");
    assert_eq!(f.members(bucket), vec![path]);
}

#[test]
fn workbench_does_not_enter_a_nested_mount() {
    let scope = Scope {
        root: "/dev/shm".into(),
        library_roots: vec!["/dev".into()],
        disabled: vec![],
    };
    let error = scope.validate().unwrap_err();
    assert!(
        error.contains("local drive") || error.contains("nested mount"),
        "{error}"
    );
}
