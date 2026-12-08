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

#[test]
fn send_home_transfers_buckets_from_originals_links_relink_and_undoes() {
    let f = Fixture::new();
    let orig = f.source("Wallpapers/Vestrahorn.jpg", b"original-bytes");
    let bucket = f.bucket(&[&orig]);
    let sent = f.send("Vestrahorn", &orig).unwrap();
    assert_eq!(f.members(bucket), vec![sent.placed.clone()]);

    // External tool produces an upscaled winner inside the Workbench.
    let winner = sent.workbench.folder.path.join("upscaled/out_01.png");
    fs::create_dir_all(winner.parent().unwrap()).unwrap();
    fs::write(&winner, b"upscaled-winner-bytes").unwrap();

    let plan = plan_send_home(&f.index, &f.scope, &winner).unwrap();
    assert_eq!(plan.suggested_filename, "Vestrahorn-upscaled.png");
    assert_eq!(plan.origin_folder.as_deref(), Some(orig.parent().unwrap()));
    assert_eq!(
        plan.original_in_work.as_deref(),
        Some(sent.placed.as_path())
    );
    assert!(plan.earlier_winner.is_none());

    let req = SendHomeRequest {
        scope: f.scope.clone(),
        workbench: plan.workbench.clone(),
        winner: winner.clone(),
        destination_folder: plan.origin_folder.clone().unwrap(),
        filename: plan.suggested_filename.clone(),
        retire_original: plan.original_in_origin.clone(),
        original_in_work: plan.original_in_work.clone(),
        original_path: plan.original_path.clone(),
        earlier_winner: plan.earlier_winner.clone(),
        keep_both: false,
    };
    let done = send_home(&f.index, &f.tags, &req).unwrap();
    let home_path = orig.with_file_name("Vestrahorn-upscaled.png");
    assert_eq!(done.winner.to, home_path);
    assert_eq!(fs::read(&home_path).unwrap(), b"upscaled-winner-bytes");
    assert!(!winner.exists());
    // Original stays safe in originals/ untouched.
    assert_eq!(fs::read(&sent.placed).unwrap(), b"original-bytes");
    // Bucket membership followed the winner (C1).
    assert_eq!(f.members(bucket), vec![home_path.clone()]);
    // Link is resolvable for readout.
    let link = f
        .index
        .workbench_link_for_path(&home_path)
        .unwrap()
        .unwrap();
    assert_eq!(link.workbench.id, sent.workbench.id);
    assert!(link.available);
    // Wallslæd gets (origin_path, home_path).
    assert_eq!(
        relink_pairs_for_send_home(&done, false),
        vec![(orig.clone(), home_path.clone())]
    );
    assert_eq!(
        relink_pairs_for_send_home(&done, true),
        vec![(home_path.clone(), orig.clone())]
    );

    // Undo puts winner back, restores bucket to originals/, removes link.
    undo_send_home(&f.index, &f.tags, &f.scope, &done).unwrap();
    assert!(!home_path.exists());
    assert_eq!(fs::read(&winner).unwrap(), b"upscaled-winner-bytes");
    assert_eq!(f.members(bucket), vec![sent.placed]);
    assert!(f
        .index
        .workbench_link_for_path(&home_path)
        .unwrap()
        .is_none());
}

#[test]
fn send_home_second_winner_moves_earlier_winner_back_unless_keep_both_and_undoes() {
    let f = Fixture::new();
    let orig = f.source("Wallpapers/Peak.jpg", b"orig-peak");
    let bucket = f.bucket(&[&orig]);
    let sent = f.send("Peak", &orig).unwrap();

    let win1 = sent.workbench.folder.path.join("upscaled/v1.png");
    fs::create_dir_all(win1.parent().unwrap()).unwrap();
    fs::write(&win1, b"winner-v1").unwrap();
    let plan1 = plan_send_home(&f.index, &f.scope, &win1).unwrap();
    let done1 = send_home(
        &f.index,
        &f.tags,
        &SendHomeRequest {
            scope: f.scope.clone(),
            workbench: plan1.workbench,
            winner: win1.clone(),
            destination_folder: plan1.origin_folder.unwrap(),
            filename: "Peak-v1.png".into(),
            retire_original: plan1.original_in_origin,
            original_in_work: plan1.original_in_work,
            original_path: plan1.original_path,
            earlier_winner: None,
            keep_both: false,
        },
    )
    .unwrap();
    assert_eq!(f.members(bucket), vec![done1.winner.to.clone()]);

    // Second winner detects the earlier winner in Wallpapers/.
    let win2 = sent.workbench.folder.path.join("chatgpt/v2.png");
    fs::create_dir_all(win2.parent().unwrap()).unwrap();
    fs::write(&win2, b"winner-v2").unwrap();
    let plan2 = plan_send_home(&f.index, &f.scope, &win2).unwrap();
    assert_eq!(
        plan2.earlier_winner.as_deref(),
        Some(done1.winner.to.as_path())
    );

    // Default (keep_both = false): moves earlier winner back into Workbench.
    let done2 = send_home(
        &f.index,
        &f.tags,
        &SendHomeRequest {
            scope: f.scope.clone(),
            workbench: plan2.workbench.clone(),
            winner: win2.clone(),
            destination_folder: plan2.origin_folder.clone().unwrap(),
            filename: "Peak-v2.png".into(),
            retire_original: plan2.original_in_origin.clone(),
            original_in_work: plan2.original_in_work.clone(),
            original_path: plan2.original_path.clone(),
            earlier_winner: plan2.earlier_winner.clone(),
            keep_both: false,
        },
    )
    .unwrap();
    let retired = done2.retired_earlier_winner.as_ref().unwrap();
    assert!(!done1.winner.to.exists());
    assert_eq!(fs::read(&retired.to).unwrap(), b"winner-v1");
    assert_eq!(fs::read(&done2.winner.to).unwrap(), b"winner-v2");
    assert_eq!(f.members(bucket), vec![done2.winner.to.clone()]);
    assert_eq!(
        relink_pairs_for_send_home(&done2, false)[0],
        (done1.winner.to.clone(), done2.winner.to.clone())
    );

    // Undo restores v1 to Wallpapers/, v2 back to chatgpt/, buckets & link to v1.
    undo_send_home(&f.index, &f.tags, &f.scope, &done2).unwrap();
    assert_eq!(fs::read(&done1.winner.to).unwrap(), b"winner-v1");
    assert_eq!(fs::read(&win2).unwrap(), b"winner-v2");
    assert!(!done2.winner.to.exists());
    assert_eq!(f.members(bucket), vec![done1.winner.to.clone()]);
    assert!(f
        .index
        .workbench_link_for_path(&done1.winner.to)
        .unwrap()
        .is_some());

    // Now with keep_both = true: v1 stays in Wallpapers/.
    let done2_keep = send_home(
        &f.index,
        &f.tags,
        &SendHomeRequest {
            scope: f.scope.clone(),
            workbench: plan2.workbench,
            winner: win2,
            destination_folder: plan2.origin_folder.unwrap(),
            filename: "Peak-v2.png".into(),
            retire_original: plan2.original_in_origin,
            original_in_work: plan2.original_in_work,
            original_path: plan2.original_path,
            earlier_winner: plan2.earlier_winner,
            keep_both: true,
        },
    )
    .unwrap();
    assert!(done2_keep.retired_earlier_winner.is_none());
    assert_eq!(fs::read(&done1.winner.to).unwrap(), b"winner-v1");
    assert_eq!(fs::read(&done2_keep.winner.to).unwrap(), b"winner-v2");
}

#[test]
fn send_home_handmade_origin_collision_undo_guards_and_retry_after_db_failure() {
    let f = Fixture::new();
    let dest = f.scope.library_roots[0].join("Wallpapers");
    fs::create_dir_all(&dest).unwrap();
    let handmade = f.scope.root.join("Handmade/render.png");
    fs::create_dir_all(handmade.parent().unwrap()).unwrap();
    fs::write(&handmade, b"handmade-winner").unwrap();

    // Hand-made Workbench has no recorded origin (C8).
    let plan = plan_send_home(&f.index, &f.scope, &handmade).unwrap();
    assert!(plan.origin_folder.is_none());
    assert!(plan.origin_note.is_some());

    // Occupied target or retained bucket tombstone refused (C9).
    let occupied = dest.join("taken.png");
    fs::write(&occupied, b"existing").unwrap();
    let req_taken = SendHomeRequest {
        scope: f.scope.clone(),
        workbench: plan.workbench.clone(),
        winner: handmade.clone(),
        destination_folder: dest.clone(),
        filename: "taken.png".into(),
        retire_original: None,
        original_in_work: None,
        original_path: None,
        earlier_winner: None,
        keep_both: false,
    };
    assert!(send_home(&f.index, &f.tags, &req_taken).is_err());

    let tomb = dest.join("tomb.png");
    let _bucket = f.bucket(&[&tomb]);
    let req_tomb = SendHomeRequest {
        filename: "tomb.png".into(),
        ..req_taken.clone()
    };
    assert!(send_home(&f.index, &f.tags, &req_tomb)
        .unwrap_err()
        .contains("buckets or tags"));

    // Simulate DB failure after the file already moved (C2), then retry links
    // without moving again.
    let req_ok = SendHomeRequest {
        filename: "Handmade-final.png".into(),
        ..req_taken
    };
    let err = super::send_home::send_home_with(&f.index, &f.tags, &req_ok, || {
        Err("simulated crash after move".into())
    })
    .unwrap_err();
    assert!(err.contains("simulated crash"));
    assert!(!handmade.exists());
    assert!(dest.join("Handmade-final.png").is_file());
    // Retry succeeds and records link without moving again.
    let retried = send_home(&f.index, &f.tags, &req_ok).unwrap();
    assert!(f
        .index
        .workbench_link_for_path(&retried.winner.to)
        .unwrap()
        .is_some());

    // Undo refuses if winner was edited externally (C3).
    fs::write(&retried.winner.to, b"edited-externally").unwrap();
    assert!(undo_send_home(&f.index, &f.tags, &f.scope, &retried)
        .unwrap_err()
        .contains("changed"));
}

#[test]
fn replace_with_upgrade_carries_and_undoes_workbench_link_and_missing_work_hides_it() {
    let f = Fixture::new();
    let orig = f.source("Wallpapers/Aurora.jpg", b"orig-aurora");
    let sent = f.send("Aurora", &orig).unwrap();
    let win = sent.workbench.folder.path.join("upscaled/aurora.png");
    fs::create_dir_all(win.parent().unwrap()).unwrap();
    fs::write(&win, b"winner-v1").unwrap();
    let plan = plan_send_home(&f.index, &f.scope, &win).unwrap();
    let done = send_home(
        &f.index,
        &f.tags,
        &SendHomeRequest {
            scope: f.scope.clone(),
            workbench: plan.workbench,
            winner: win,
            destination_folder: plan.origin_folder.unwrap(),
            filename: "Aurora-upscaled.png".into(),
            retire_original: plan.original_in_origin,
            original_in_work: plan.original_in_work,
            original_path: plan.original_path,
            earlier_winner: None,
            keep_both: false,
        },
    )
    .unwrap();

    // D49 Replace with upgrade on the linked wallpaper (C7).
    let newer = f.source("Incoming/aurora-8k.webp", b"aurora-8k-bytes");
    let trash_dir = f.base.join("trash");
    fs::create_dir_all(&trash_dir).unwrap();
    let pair = crate::upgrade::Pair {
        new: newer.clone(),
        original: done.winner.to.clone(),
        also_trash: Vec::new(),
        new_stamp: crate::fingerprint::file_stamp(&fs::metadata(&newer).unwrap()),
        original_stamp: crate::fingerprint::file_stamp(&fs::metadata(&done.winner.to).unwrap()),
    };
    let fs_ops = crate::upgrade::FileSystem {
        rename: &|a, b| crate::file_ops::rename_no_replace(a, b),
        trash: &|p| {
            let dst = trash_dir.join(p.file_name().unwrap());
            fs::rename(p, dst).map_err(|e| e.to_string())
        },
        restore: &|p| {
            let src = trash_dir.join(p.file_name().unwrap());
            fs::rename(src, p).map_err(|e| e.to_string())
        },
    };
    let replaced = crate::upgrade::replace(&f.index, &f.tags, &pair, &fs_ops).unwrap();
    let link_after = f
        .index
        .workbench_link_for_path(&replaced.placed)
        .unwrap()
        .unwrap();
    assert_eq!(link_after.workbench.id, sent.workbench.id);

    // Undo D49 restores the link to the previous sent-home path.
    crate::upgrade::undo(&f.index, &replaced, &fs_ops).unwrap();
    assert!(f
        .index
        .workbench_link_for_path(&replaced.placed)
        .unwrap()
        .is_none());
    let link_restored = f
        .index
        .workbench_link_for_path(&done.winner.to)
        .unwrap()
        .unwrap();
    assert_eq!(link_restored.workbench.id, sent.workbench.id);

    // Removing the Workbench marks it unavailable so the readout link hides quietly.
    fs::remove_dir_all(&sent.workbench.folder.path).unwrap();
    discover(&f.index, &f.scope).unwrap();
    let link_missing = f
        .index
        .workbench_link_for_path(&done.winner.to)
        .unwrap()
        .unwrap();
    assert!(!link_missing.available);
}
