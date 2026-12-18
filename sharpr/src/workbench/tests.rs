use super::fs::CROSS_DRIVE;
use super::*;
use crate::tags::TagDatabase;
use std::fs;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::symlink;
use std::os::unix::fs::MetadataExt;

fn is_empty_dir(path: &Path) -> bool {
    fs::read_dir(path).unwrap().next().is_none()
}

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
            legacy: None,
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
    fs::create_dir(old.join("originals")).unwrap();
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
    fs::create_dir_all(old.join("originals")).unwrap();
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
        .contains("already in a workspace"));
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
    let workbench = f.make_workbench("Manual");
    fs::remove_dir(f.scope.root.join("Manual/originals")).unwrap();
    fs::write(f.scope.root.join("Manual/originals"), b"occupied").unwrap();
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
    let sent = f.send(&"æ".repeat(90), &source).unwrap();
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
        .ends_with("originals 2/originals/originals.png"));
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
        legacy: None,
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
        use_original_name: false,
        original_stamp: None,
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
            use_original_name: false,
            original_stamp: None,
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
            use_original_name: false,
            original_stamp: None,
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
            use_original_name: false,
            original_stamp: None,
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
        use_original_name: false,
        original_stamp: None,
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
            use_original_name: false,
            original_stamp: None,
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

// ---- Edits moved home by hand (item 48) ----

use super::outside_moves::{detect, link_original, Finding, LinkRequest, LinkTarget};
use crate::copies::Readers;
use crate::visual_search::search::Vectors;
use std::collections::HashMap;
use std::sync::Arc;

impl Fixture {
    /// What a fingerprint pass would record for `path`.
    fn fingerprint(&self, path: &Path) -> String {
        let (size, mtime) = crate::fingerprint::file_stamp(&fs::metadata(path).unwrap());
        let hash = crate::fingerprint::hash_file(path).unwrap();
        self.index
            .store_fingerprints(&[(path.to_path_buf(), size, mtime, hash.clone())])
            .unwrap();
        hash
    }

    fn make_workbench(&self, name: &str) -> Workbench {
        fs::create_dir_all(self.scope.root.join(name).join("originals")).unwrap();
        discover(&self.index, &self.scope)
            .unwrap()
            .into_iter()
            .map(|listing| listing.workbench)
            .find(|workbench| workbench.folder.path.ends_with(name))
            .unwrap()
    }

    /// An edit made in `Work/<bench>`, fingerprinted there, then moved by a
    /// file manager into `Wallpapers/`.
    fn moved_edit(&self, bench: &str, name: &str, bytes: &[u8]) -> PathBuf {
        let made = self.source(&format!("Work/{bench}/{name}"), bytes);
        self.fingerprint(&made);
        let home = self.scope.library_roots[0].join("Wallpapers").join(name);
        fs::create_dir_all(home.parent().unwrap()).unwrap();
        fs::rename(&made, &home).unwrap();
        self.fingerprint(&home);
        home
    }

    fn findings_with(&self, vectors: &[(&str, [f32; 2])]) -> Vec<Finding> {
        let vectors: Vectors = Arc::new(
            vectors
                .iter()
                .map(|(hash, vector)| (hash.to_string(), vector.to_vec()))
                .collect::<HashMap<_, _>>(),
        );
        let read = Readers {
            size_of: &|_| None,
            tiny: &|_| Some(vec![0; 3]),
            canceled: &|| false,
            progress: &|_, _| {},
        };
        detect(&self.index, &self.scope, &|| vectors.clone(), &read).unwrap()
    }

    fn findings(&self) -> Vec<Finding> {
        self.findings_with(&[])
    }

    fn link(&self, finding: &Finding, target: LinkTarget) -> Result<SentHome, String> {
        link_original(
            &self.index,
            &self.tags,
            &LinkRequest {
                scope: self.scope.clone(),
                finding: finding.clone(),
                target,
            },
        )
    }
}

#[test]
fn a_moved_edit_beside_its_original_is_found_by_name_and_linked_with_undo() {
    let f = Fixture::new();
    let bench = f.make_workbench("tower");
    let original = f.source("Wallpapers/tower.jpg", b"original bytes");
    f.fingerprint(&original);
    let winner = f.moved_edit("tower", "tower-upscaled.png", b"edited bytes");
    let bucket = f.bucket(&[&original]);

    let findings = f.findings();
    assert_eq!(findings.len(), 1, "{findings:?}");
    let finding = &findings[0];
    assert_eq!((&finding.winner, &finding.original), (&winner, &original));
    assert_eq!(finding.workbenches, vec![bench.clone()]);
    assert_eq!(finding.copy_in_work, None);

    let sent = f
        .link(finding, LinkTarget::Existing(bench.clone()))
        .unwrap();
    let placed = bench.folder.path.join("originals/tower.jpg");
    assert!(!original.exists());
    assert_eq!(fs::read(&placed).unwrap(), b"original bytes");
    assert_eq!(fs::read(&winner).unwrap(), b"edited bytes");
    assert_eq!(f.members(bucket), vec![winner.clone()]);
    let link = f.index.workbench_link_for_path(&winner).unwrap().unwrap();
    assert_eq!(link.workbench.id, bench.id);
    assert_eq!(link.link.original_path, original);
    assert!(f.index.pending_workbench_moves().unwrap().is_empty());
    assert!(f.findings().is_empty(), "linked pairs are not asked again");

    undo_send_home(&f.index, &f.tags, &f.scope, &sent).unwrap();
    assert_eq!(fs::read(&original).unwrap(), b"original bytes");
    assert_eq!(fs::read(&winner).unwrap(), b"edited bytes");
    assert!(!placed.exists());
    assert!(bench.folder.path.is_dir());
    assert!(is_empty_dir(&bench.folder.path.join("originals")));
    assert_eq!(f.members(bucket), vec![original.clone()]);
    assert!(f.index.workbench_link_for_path(&winner).unwrap().is_none());
    assert_eq!(f.findings().len(), 1, "undone, so it is asked again");
}

#[test]
fn vectors_decide_over_names_and_pictures_unrelated_to_work_are_never_flagged() {
    let f = Fixture::new();
    f.make_workbench("harbour");
    let original = f.source("Wallpapers/harbour.jpg", b"original");
    let winner = f.moved_edit("harbour", "ChatGPT Image 4.png", b"edit");
    let (a, b) = (f.fingerprint(&original), f.fingerprint(&winner));
    // The names share nothing: without vectors there is no honest guess.
    assert!(f.findings().is_empty());
    let alike = f.findings_with(&[(a.as_str(), [1.0, 0.0]), (b.as_str(), [1.0, 0.0])]);
    assert_eq!(alike.len(), 1);
    assert_eq!((&alike[0].winner, &alike[0].original), (&winner, &original));

    // Related names that look nothing alike are not flagged.
    let f = Fixture::new();
    f.make_workbench("pier");
    let original = f.source("Wallpapers/pier.jpg", b"original");
    let winner = f.moved_edit("pier", "pier-final.png", b"edit");
    let (a, b) = (f.fingerprint(&original), f.fingerprint(&winner));
    assert!(f
        .findings_with(&[(a.as_str(), [1.0, 0.0]), (b.as_str(), [0.0, 1.0])])
        .is_empty());

    // Variants that never had anything to do with Work stay unremarked.
    let f = Fixture::new();
    for (name, bytes) in [("sea.jpg", b"one"), ("sea-final.jpg", b"two")] {
        let path = f.source(&format!("Wallpapers/{name}"), bytes);
        f.fingerprint(&path);
    }
    assert!(f.findings().is_empty());
}

#[test]
fn keep_both_is_remembered_for_that_pair_even_after_a_rename() {
    let f = Fixture::new();
    f.make_workbench("dune");
    let original = f.source("Wallpapers/dune.jpg", b"original");
    f.fingerprint(&original);
    let winner = f.moved_edit("dune", "dune-final.png", b"edit");
    let finding = f.findings().remove(0);
    f.index
        .keep_both_images(
            &finding.winner_fingerprint,
            &finding.original_fingerprint,
            winner.parent().unwrap(),
        )
        .unwrap();
    assert!(f.findings().is_empty());
    let renamed = winner.with_file_name("dune-final-2.png");
    fs::rename(&winner, &renamed).unwrap();
    f.fingerprint(&renamed);
    assert!(f.findings().is_empty());
    // A third variant is its own question.
    let third = f.moved_edit("dune", "dune-relight.png", b"another edit");
    let findings = f.findings();
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].winner, third);
}

#[test]
fn a_copy_taken_out_of_work_is_reported_and_the_work_copy_is_left_alone() {
    let f = Fixture::new();
    let bench = f.make_workbench("reef");
    let original = f.source("Wallpapers/reef.jpg", b"original");
    f.fingerprint(&original);
    let inside = f.source("Work/reef/reef-final.png", b"edit");
    f.fingerprint(&inside);
    let outside = f.source("Wallpapers/reef-final.png", b"edit");
    f.fingerprint(&outside);
    let finding = f.findings().remove(0);
    assert_eq!(finding.winner, outside);
    assert_eq!(finding.copy_in_work, Some(inside.clone()));
    f.link(&finding, LinkTarget::Existing(bench)).unwrap();
    assert_eq!(fs::read(&inside).unwrap(), b"edit");
    assert_eq!(fs::read(&outside).unwrap(), b"edit");
}

#[test]
fn several_possible_workbenches_are_all_offered() {
    let f = Fixture::new();
    let first = f.make_workbench("one");
    let second = f.make_workbench("two");
    let original = f.source("Wallpapers/cliff.jpg", b"original");
    f.fingerprint(&original);
    let copy = f.source("Work/two/cliff-final.png", b"edit");
    f.fingerprint(&copy);
    f.moved_edit("one", "cliff-final.png", b"edit");
    let finding = f.findings().remove(0);
    let ids: Vec<i64> = finding.workbenches.iter().map(|w| w.id).collect();
    assert_eq!(ids, vec![first.id, second.id]);
}

#[test]
fn linking_with_no_workbench_makes_a_workspace_and_undoes() {
    let f = Fixture::new();
    let original = f.source("Wallpapers/glacier.jpg", b"original");
    f.fingerprint(&original);
    let winner = f.source("Wallpapers/glacier-final.png", b"edit");
    f.fingerprint(&winner);
    let finding = Finding {
        winner: winner.clone(),
        original: original.clone(),
        winner_fingerprint: f.fingerprint(&winner),
        original_fingerprint: f.fingerprint(&original),
        workbenches: Vec::new(),
        copy_in_work: None,
    };
    // A fresh workspace of its own (D66), never originals/ in the Work
    // folder itself, which would make every workspace one flat bench.
    let sent = f.link(&finding, LinkTarget::EditBench).unwrap();
    let made = f.scope.root.join("glacier");
    assert!(made.join("originals/glacier.jpg").is_file());
    assert_eq!(sent.workbench.folder.path, made);
    assert!(!f.scope.root.join("originals").exists());
    undo_send_home(&f.index, &f.tags, &f.scope, &sent).unwrap();
    assert!(original.is_file() && winner.is_file());
    assert!(!made.exists());
}

#[test]
fn a_changed_or_disabled_pair_is_not_touched() {
    let f = Fixture::new();
    let bench = f.make_workbench("moor");
    let original = f.source("Wallpapers/moor.jpg", b"original");
    f.fingerprint(&original);
    f.moved_edit("moor", "moor-final.png", b"edit");
    let finding = f.findings().remove(0);

    let mut disabled = f.scope.clone();
    disabled.disabled = vec![original.parent().unwrap().to_path_buf()];
    let read = Readers {
        size_of: &|_| None,
        tiny: &|_| None,
        canceled: &|| false,
        progress: &|_, _| {},
    };
    assert!(detect(&f.index, &disabled, &|| Default::default(), &read)
        .unwrap()
        .is_empty());

    fs::write(&original, b"saved over").unwrap();
    assert!(f.findings().is_empty(), "stale until fingerprinted again");
    assert!(f
        .link(&finding, LinkTarget::Existing(bench.clone()))
        .is_err());
    assert_eq!(fs::read(&original).unwrap(), b"saved over");
    assert!(is_empty_dir(&bench.folder.path.join("originals")));
}

#[test]
fn a_work_image_edited_in_place_keeps_its_bucket() {
    let f = Fixture::new();
    let path = f.source("Work/fog/fog.png", b"before");
    let old = f.fingerprint(&path);
    let bucket = f
        .index
        .create_collection("test", None, "Keep", &[], None, None)
        .unwrap()
        .id;
    f.index
        .add_bucket_members(bucket, &[(path.clone(), Some(old))])
        .unwrap();
    fs::write(&path, b"after").unwrap();
    let (size, mtime) = crate::fingerprint::file_stamp(&fs::metadata(&path).unwrap());
    let new = crate::fingerprint::hash_file(&path).unwrap();
    f.index.record_edit(&path, size, mtime, &new).unwrap();
    let members = f.index.bucket_members(&[bucket]).unwrap();
    assert_eq!(members[0].last_path, path);
    assert_eq!(members[0].fingerprint.as_deref(), Some(new.as_str()));
}

#[test]
fn same_name_send_home_archives_first_and_round_trips_original_and_winner() {
    let f = Fixture::new();
    let original = f.source("Wallpapers/Peak.png", b"untouched original");
    let sent = f.send("Peak", &original).unwrap();
    fs::rename(&sent.placed, &original).unwrap();
    let winner = f.source("Work/Peak/upscaled/winner.png", b"winner bytes");
    let bucket = f.bucket(&[&original]);
    f.tags.add_tag(&original, "original");
    f.tags.add_tag(&winner, "winner");
    let plan = plan_send_home(&f.index, &f.scope, &winner).unwrap();
    assert_eq!(plan.original_in_origin.as_ref(), Some(&original));
    let request = SendHomeRequest {
        scope: f.scope.clone(),
        workbench: plan.workbench,
        winner: winner.clone(),
        destination_folder: plan.origin_folder.unwrap(),
        filename: original_filename(&original, &winner).unwrap(),
        retire_original: Some(original.clone()),
        use_original_name: true,
        original_stamp: plan.original_stamp,
        original_in_work: None,
        original_path: Some(original.clone()),
        earlier_winner: None,
        keep_both: false,
    };

    let rollback = super::send_home::send_home_with(&f.index, &f.tags, &request, || {
        assert_eq!(fs::read(&original).unwrap(), b"winner bytes");
        assert_eq!(fs::read(&sent.placed).unwrap(), b"untouched original");
        Err("simulated commit failure".into())
    });
    assert_eq!(rollback.unwrap_err(), "simulated commit failure");
    assert_eq!(fs::read(&original).unwrap(), b"untouched original");
    assert_eq!(fs::read(&winner).unwrap(), b"winner bytes");
    assert!(!sent.placed.exists());
    assert_eq!(f.members(bucket), vec![original.clone()]);

    let other_format = f.source("Work/Peak/upscaled/winner.webp", b"alternate winner");
    let occupied = f.source("Wallpapers/Peak.webp", b"unrelated file");
    let collision = SendHomeRequest {
        winner: other_format.clone(),
        filename: original_filename(&original, &other_format).unwrap(),
        ..request.clone()
    };
    assert!(send_home(&f.index, &f.tags, &collision)
        .unwrap_err()
        .contains("already exists"));
    assert_eq!(fs::read(&occupied).unwrap(), b"unrelated file");
    assert_eq!(fs::read(&original).unwrap(), b"untouched original");
    assert_eq!(fs::read(&other_format).unwrap(), b"alternate winner");

    let store_fingerprint = |path: &Path| {
        let (len, time) = crate::fingerprint::file_stamp(&path.metadata().unwrap());
        let hash = crate::fingerprint::hash_file(path).unwrap();
        f.index
            .store_fingerprints(&[(path.to_path_buf(), len, time, hash.clone())])
            .unwrap();
        hash
    };
    let original_hash = store_fingerprint(&original);
    let winner_hash = store_fingerprint(&winner);
    let stored = |path: &Path| {
        f.index
            .cached_fingerprints()
            .unwrap()
            .get(path.to_str().unwrap())
            .unwrap()
            .2
            .clone()
    };
    let done = send_home(&f.index, &f.tags, &request).unwrap();
    assert_eq!(done.winner.to, original);
    assert_eq!(
        fs::read(&done.retired_original.as_ref().unwrap().to).unwrap(),
        b"untouched original"
    );
    assert_eq!(fs::read(&original).unwrap(), b"winner bytes");
    assert_eq!(stored(&original), winner_hash);
    assert_eq!(stored(&sent.placed), original_hash);
    assert_eq!(f.members(bucket), vec![original.clone()]);
    assert_eq!(
        f.tags.tags_for_path_checked(&original).unwrap(),
        vec!["winner"]
    );
    assert!(
        relink_pairs_for_send_home(&done, false).is_empty(),
        "Wallslæd keeps the same path"
    );
    assert!(relink_pairs_for_send_home(&done, true).is_empty());
    assert!(f
        .index
        .workbench_link_for_path(&original)
        .unwrap()
        .is_some());

    undo_send_home(&f.index, &f.tags, &f.scope, &done).unwrap();
    assert_eq!(fs::read(&original).unwrap(), b"untouched original");
    assert_eq!(fs::read(&winner).unwrap(), b"winner bytes");
    assert_eq!(stored(&original), original_hash);
    assert_eq!(stored(&winner), winner_hash);
    assert_eq!(
        f.tags.tags_for_path_checked(&original).unwrap(),
        vec!["original"]
    );
    assert_eq!(
        f.tags.tags_for_path_checked(&winner).unwrap(),
        vec!["winner"]
    );
    assert_eq!(f.members(bucket), vec![original.clone()]);
    assert!(f
        .index
        .workbench_link_for_path(&original)
        .unwrap()
        .is_none());
}

#[test]
fn edit_lineage_chains_and_follows_rename() {
    let f = Fixture::new();
    let orig_a = f.source("Wallpapers/IMG_1.png", b"orig-a-bytes");
    let sent = SendBatch::new(&f.index, &f.tags, &f.scope, Destination::EditBench)
        .unwrap()
        .send_to_work(&orig_a)
        .unwrap();
    let crop_dir = ensure_stage_dir(&f.scope, &sent.workbench, "cropped").unwrap();
    let up_dir = ensure_stage_dir(&f.scope, &sent.workbench, "upscaled").unwrap();
    let crop_path = crop_dir.join("IMG_1-crop.png");
    let up_path = up_dir.join("IMG_1-crop-up.png");
    fs::write(&crop_path, b"crop-bytes").unwrap();
    fs::write(&up_path, b"up-bytes").unwrap();

    let lin_crop = f
        .index
        .record_edit_lineage(&crop_path, &sent.placed, None, sent.workbench.id, "Crop")
        .unwrap();
    assert_eq!(lin_crop.root_original_path, sent.placed);
    assert_eq!(lin_crop.parent_path, sent.placed);

    // Chained edit from Crop resolves root back to original automatically.
    let lin_up = f
        .index
        .record_edit_lineage(&up_path, &crop_path, None, sent.workbench.id, "Upscale")
        .unwrap();
    assert_eq!(lin_up.parent_path, crop_path);
    assert_eq!(lin_up.root_original_path, sent.placed);

    // Renaming the crop updates both output_path and child's parent_path.
    let renamed_crop = crop_dir.join("IMG_1-cropped-v2.png");
    f.index
        .relocate_file(&crop_path, &renamed_crop, &f.tags)
        .unwrap();
    assert!(f
        .index
        .edit_lineage_for_output(&crop_path)
        .unwrap()
        .is_none());
    let after_crop = f
        .index
        .edit_lineage_for_output(&renamed_crop)
        .unwrap()
        .unwrap();
    assert_eq!(after_crop.root_original_path, sent.placed);
    let after_up = f.index.edit_lineage_for_output(&up_path).unwrap().unwrap();
    assert_eq!(after_up.parent_path, renamed_crop);
    assert_eq!(after_up.root_original_path, sent.placed);
}

#[test]
fn send_home_prefix_collision_and_cross_original_earlier_winner_fixed() {
    let f = Fixture::new();
    let img_1 = f.source("Wallpapers/IMG_1.png", b"img-1-bytes");
    let img_10 = f.source("Wallpapers/IMG_10.png", b"img-10-bytes");
    let mut batch =
        SendBatch::new(&f.index, &f.tags, &f.scope, Destination::New("Pair".into())).unwrap();
    let sent_1 = batch.send_to_work(&img_1).unwrap();
    let sent_10 = batch.send_to_work(&img_10).unwrap();
    let wb = sent_1.workbench.clone();

    let up_dir = wb.folder.path.join("upscaled");
    fs::create_dir_all(&up_dir).unwrap();
    let up_1 = up_dir.join("IMG_1-upscaled.png");
    let up_10 = up_dir.join("IMG_10-upscaled.png");
    let unknown = up_dir.join("completely-unrelated.png");
    fs::write(&up_1, b"up-1").unwrap();
    fs::write(&up_10, b"up-10").unwrap();
    fs::write(&unknown, b"unknown").unwrap();

    // Bug 1a: IMG_10-upscaled must match IMG_10, never IMG_1.
    let plan_10 = plan_send_home(&f.index, &f.scope, &up_10).unwrap();
    assert_eq!(plan_10.original_path.as_deref(), Some(img_10.as_path()));
    assert_eq!(
        plan_10.original_in_work.as_deref(),
        Some(sent_10.placed.as_path())
    );

    // Bug 1b: an unassigned external file in a multi-image bench must NOT
    // silently fall back to origins.first().
    let plan_unknown = plan_send_home(&f.index, &f.scope, &unknown).unwrap();
    assert!(plan_unknown.origin_folder.is_none());
    assert!(plan_unknown.original_path.is_none());

    // Bug 2: sending home IMG_1's winner must NOT make IMG_10's plan propose
    // retiring IMG_1's winner as an "earlier winner".
    let plan_1 = plan_send_home(&f.index, &f.scope, &up_1).unwrap();
    assert_eq!(plan_1.original_path.as_deref(), Some(img_1.as_path()));
    let done_1 = send_home(
        &f.index,
        &f.tags,
        &SendHomeRequest {
            scope: f.scope.clone(),
            workbench: wb.clone(),
            winner: up_1,
            destination_folder: plan_1.origin_folder.unwrap(),
            filename: plan_1.suggested_filename,
            retire_original: plan_1.original_in_origin,
            original_in_work: plan_1.original_in_work,
            original_path: plan_1.original_path,
            earlier_winner: plan_1.earlier_winner,
            use_original_name: false,
            original_stamp: plan_1.original_stamp,
            keep_both: false,
        },
    )
    .unwrap();
    assert!(done_1.winner.to.is_file());

    let plan_10_after = plan_send_home(&f.index, &f.scope, &up_10).unwrap();
    assert_eq!(
        plan_10_after.earlier_winner, None,
        "IMG_1's winner must never be proposed for retirement when sending home IMG_10"
    );
}

#[test]
fn edit_bench_stage_copy_winner_home_return_original_and_undo_preserve_originals() {
    let f = Fixture::new();
    let orig_a = f.source("FolderA/sunset.jpg", b"folder-a-sunset-original");
    let orig_b = f.source("FolderB/sunset.jpg", b"folder-b-sunset-original");
    let bucket = f.bucket(&[&orig_a]);

    // Staging two same-stem files from different folders gets unique names in
    // EditBench/originals/ with zero collision.
    let mut batch = SendBatch::new(&f.index, &f.tags, &f.scope, Destination::EditBench).unwrap();
    let sent_a = batch.send_to_work(&orig_a).unwrap();
    let sent_b = batch.send_to_work(&orig_b).unwrap();
    assert_eq!(sent_a.workbench.folder.path, f.scope.root);
    assert_eq!(sent_b.workbench.folder.path, f.scope.root);
    assert_ne!(sent_a.placed, sent_b.placed);
    assert_eq!(
        fs::read(&sent_a.placed).unwrap(),
        b"folder-a-sunset-original"
    );
    assert_eq!(
        fs::read(&sent_b.placed).unwrap(),
        b"folder-b-sunset-original"
    );

    let up_dir = ensure_stage_dir(&f.scope, &sent_a.workbench, "upscaled").unwrap();
    let winner_a = up_dir.join("sunset-4k.png");
    fs::write(&winner_a, b"sunset-4k-winner").unwrap();
    f.index
        .record_edit_lineage(
            &winner_a,
            &sent_a.placed,
            None,
            sent_a.workbench.id,
            "Upscale",
        )
        .unwrap();

    // Plan uses exact lineage to route winner_a back to FolderA.
    let plan = plan_send_home(&f.index, &f.scope, &winner_a).unwrap();
    assert_eq!(plan.workbench.id, sent_a.workbench.id);
    assert_eq!(
        plan.origin_folder.as_deref(),
        Some(f.scope.library_roots[0].join("FolderA").as_path())
    );
    assert_eq!(plan.original_path.as_deref(), Some(orig_a.as_path()));

    // Copy Winner Home leaves bench original + winner untouched on disk.
    let copied = copy_winner_home(
        &f.index,
        &f.tags,
        &SendHomeRequest {
            scope: f.scope.clone(),
            workbench: plan.workbench.clone(),
            winner: winner_a.clone(),
            destination_folder: plan.origin_folder.clone().unwrap(),
            filename: plan.suggested_filename.clone(),
            retire_original: None,
            original_in_work: plan.original_in_work.clone(),
            original_path: plan.original_path.clone(),
            earlier_winner: None,
            use_original_name: false,
            original_stamp: None,
            keep_both: true,
        },
    )
    .unwrap();
    assert!(copied.copied_only);
    assert_eq!(fs::read(&copied.winner.to).unwrap(), b"sunset-4k-winner");
    assert_eq!(fs::read(&winner_a).unwrap(), b"sunset-4k-winner");
    assert_eq!(
        fs::read(&sent_a.placed).unwrap(),
        b"folder-a-sunset-original"
    );
    let members = f.members(bucket);
    assert!(members.contains(&copied.winner.to));
    assert!(members.contains(&sent_a.placed));

    // Undo removes ONLY the home copy; bench original and winner remain intact.
    undo_send_home(&f.index, &f.tags, &f.scope, &copied).unwrap();
    assert!(!copied.winner.to.exists());
    assert_eq!(fs::read(&winner_a).unwrap(), b"sunset-4k-winner");
    assert_eq!(
        fs::read(&sent_a.placed).unwrap(),
        b"folder-a-sunset-original"
    );
    assert_eq!(f.members(bucket), vec![sent_a.placed.clone()]);

    // Return original from bench restores FolderA/sunset.jpg byte-for-byte.
    let returned = return_original_from_bench(
        &f.index,
        &f.tags,
        &f.scope,
        &sent_a.workbench,
        &sent_a.placed,
    )
    .unwrap();
    assert_eq!(returned.to, orig_a);
    assert_eq!(fs::read(&orig_a).unwrap(), b"folder-a-sunset-original");
    assert!(!sent_a.placed.exists());
}

#[test]
fn stage_for_edit_moves_from_browse_and_chains_without_moving_again() {
    let f = Fixture::new();
    let orig = f.source("Wallpapers/peak.png", b"peak-original");

    // 1. Triggering Crop from Browse moves original into EditBench/originals/
    //    and creates EditBench/cropped/.
    let staged_crop = stage_for_edit(&f.index, &f.tags, &f.scope, &orig, "cropped").unwrap();
    assert!(staged_crop.moved.is_some());
    assert!(!orig.exists());
    assert_eq!(
        fs::read(&staged_crop.staged_source).unwrap(),
        b"peak-original"
    );
    assert!(staged_crop.stage_dir.ends_with("cropped"));
    let crop_out = staged_crop.stage_dir.join("peak-crop.png");
    fs::write(&crop_out, b"peak-crop").unwrap();
    f.index
        .record_edit_lineage(
            &crop_out,
            &staged_crop.staged_source,
            None,
            staged_crop.workbench.id,
            "Crop",
        )
        .unwrap();

    // 2. Chaining Upscale on the crop does NOT move anything; root stays original.
    let staged_up = stage_for_edit(&f.index, &f.tags, &f.scope, &crop_out, "upscaled").unwrap();
    assert!(staged_up.moved.is_none());
    assert_eq!(staged_up.staged_source, crop_out);
    assert!(staged_up.stage_dir.ends_with("upscaled"));
    let up_out = staged_up.stage_dir.join("peak-up.png");
    fs::write(&up_out, b"peak-up").unwrap();
    let lin = f
        .index
        .record_edit_lineage(
            &up_out,
            &staged_up.staged_source,
            None,
            staged_up.workbench.id,
            "Upscale",
        )
        .unwrap();
    assert_eq!(lin.parent_path, crop_out);
    assert_eq!(lin.root_original_path, staged_crop.staged_source);

    // 3. Undoing the first move returns original byte-for-byte.
    undo_send_to_work(
        &f.index,
        &f.tags,
        &f.scope,
        staged_crop.moved.as_ref().unwrap(),
    )
    .unwrap();
    assert_eq!(fs::read(&orig).unwrap(), b"peak-original");
}

#[test]
fn each_original_gets_a_workspace_and_its_edits_stay_in_it() {
    let f = Fixture::new();
    let peak = f.source("Wallpapers/peak.png", b"peak");
    // A Workbench from before the Edit Bench, by its records and by hand.
    let old = f
        .send("Vestrahorn", &f.source("Wallpapers/horn.png", b"horn"))
        .unwrap();
    let by_hand = f.make_workbench("By hand");

    let staged = stage_for_edit(&f.index, &f.tags, &f.scope, &peak, "my versions").unwrap();
    assert!(staged.made_workspace);
    assert_eq!(staged.workbench.folder.path, f.scope.root.join("peak"));
    assert_eq!(
        staged.staged_source,
        f.scope.root.join("peak/originals/peak.png")
    );
    assert_eq!(fs::read(&staged.staged_source).unwrap(), b"peak");
    let out = staged.stage_dir.join("peak-a.png");
    fs::write(&out, b"a").unwrap();
    let stage =
        |source: &Path| stage_for_edit(&f.index, &f.tags, &f.scope, source, "upscaled").unwrap();
    let names = |f: &Fixture| -> Vec<String> {
        discover(&f.index, &f.scope)
            .unwrap()
            .iter()
            .map(|row| {
                row.workbench
                    .folder
                    .path
                    .file_name()
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .into()
            })
            .collect()
    };
    for _ in 0..2 {
        assert_eq!(names(&f), ["By hand", "Vestrahorn", "peak"]);
        // An edit of an edit stays in its workspace, nothing moves.
        let next = stage(&out);
        assert_eq!(next.workbench.id, staged.workbench.id);
        assert!(!next.made_workspace && next.moved.is_none());
        assert_eq!(next.stage_dir, f.scope.root.join("peak/upscaled"));
    }

    // An edit of an image in an old Workbench stays in that Workbench.
    let next = stage(&old.placed);
    assert_eq!(next.workbench.id, old.workbench.id);
    assert_eq!(next.stage_dir, f.scope.root.join("Vestrahorn/upscaled"));
    assert!(next.moved.is_none());
    assert_eq!(by_hand.folder.path, f.scope.root.join("By hand"));

    // A second image of the same name gets its own, numbered workspace.
    let other = f.source("Downloads/peak.png", b"other peak");
    let second = stage_for_edit(&f.index, &f.tags, &f.scope, &other, "cropped").unwrap();
    assert_eq!(second.workbench.folder.path, f.scope.root.join("peak 2"));
    assert_eq!(fs::read(&second.staged_source).unwrap(), b"other peak");

    // Undo takes the original home and leaves no empty workspace behind.
    f.undo(second.moved.as_ref().unwrap()).unwrap();
    assert_eq!(fs::read(&other).unwrap(), b"other peak");
    assert!(!f.scope.root.join("peak 2").exists());
}

#[test]
fn workspace_names_are_clean_and_never_a_stage_name() {
    assert_eq!(workspace_name("  sky  "), "sky");
    assert_eq!(workspace_name("..hidden"), "hidden");
    assert_eq!(workspace_name("a\tb\nc"), "a b c");
    assert_eq!(workspace_name(""), "Image");
    assert!(workspace_name(&"æ".repeat(300)).len() <= 200);
    let f = Fixture::new();
    for name in ["cropped.png", "Originals.png"] {
        let source = f.source(&format!("Wallpapers/{name}"), b"x");
        let staged = stage_for_edit(&f.index, &f.tags, &f.scope, &source, "exported").unwrap();
        let folder = staged
            .workbench
            .folder
            .path
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        assert!(folder.ends_with(" 2"), "{folder}");
    }
}

#[test]
fn an_old_work_folder_keeps_its_edit_bench_while_new_edits_get_workspaces() {
    let f = Fixture::new();
    // The D65 Edit Bench in the old Work folder: originals/ and a stage.
    let old_photo = f.source("Wallpapers/old.png", b"old");
    let sent = SendBatch::new(&f.index, &f.tags, &f.scope, Destination::EditBench)
        .unwrap()
        .send_to_work(&old_photo)
        .unwrap();
    let work = f.scope.root.clone();
    fs::create_dir_all(work.join("compressed")).unwrap();
    let draft = work.join("compressed/old-small.png");
    fs::write(&draft, b"small").unwrap();
    f.index
        .record_edit_lineage(&draft, &sent.placed, None, sent.workbench.id, "Export")
        .unwrap();
    let stray = work.join("compressed/old-final.png");
    fs::write(&stray, b"from another tool").unwrap();

    // D66: the bench moves to Sharpr Edits; Work stays readable.
    let scope = Scope {
        root: f.scope.library_roots[0].join("Sharpr Edits"),
        legacy: Some(work.clone()),
        ..f.scope.clone()
    };
    let bench = owning_bench(&f.index, &scope, &draft).unwrap().unwrap();
    assert_eq!(
        bench.folder.path, work,
        "a custom folder is part of the old bench"
    );
    let next = stage_for_edit(&f.index, &f.tags, &scope, &draft, "upscaled").unwrap();
    assert_eq!(next.stage_dir, work.join("upscaled"));
    assert!(next.moved.is_none() && !next.made_workspace);
    // The old bench never guesses an original from a name.
    let plan = plan_send_home(&f.index, &scope, &stray).unwrap();
    assert!(plan.original_path.is_none());

    // A new image gets a workspace in Sharpr Edits.
    let fresh = f.source("Wallpapers/fresh.png", b"fresh");
    let staged = stage_for_edit(&f.index, &f.tags, &scope, &fresh, "cropped").unwrap();
    assert_eq!(staged.workbench.folder.path, scope.root.join("fresh"));
    assert_eq!(
        fs::read(scope.root.join("fresh/originals/fresh.png")).unwrap(),
        b"fresh"
    );
    // An image already on the old bench is not sent again.
    assert!(
        SendBatch::new(&f.index, &f.tags, &scope, Destination::NewPerImage)
            .unwrap()
            .send_to_work(&sent.placed)
            .unwrap_err()
            .contains("already in a workspace")
    );
    undo_send_to_work(&f.index, &f.tags, &scope, &sent).unwrap();
    assert_eq!(fs::read(&old_photo).unwrap(), b"old");
}

#[test]
fn loose_images_in_work_are_ordinary_and_can_go_on_the_bench_and_back() {
    let f = Fixture::new();
    let loose = f.source("Work/20240920.jpg", b"phone photo");
    let (bench, images) = discover_edit_bench(&f.index, &f.scope).unwrap().unwrap();
    assert!(images.is_empty(), "not on the bench: {images:?}");
    assert_eq!(image_count(&f.scope, &bench).unwrap(), 0);
    assert!(plan_send_home(&f.index, &f.scope, &loose).is_err());

    let staged = stage_for_edit(&f.index, &f.tags, &f.scope, &loose, "cropped").unwrap();
    assert_eq!(
        staged.staged_source,
        f.scope.root.join("20240920/originals/20240920.jpg")
    );
    assert!(!loose.exists());
    let crop = staged.stage_dir.join("20240920-crop.png");
    fs::write(&crop, b"crop").unwrap();
    f.index
        .record_edit_lineage(
            &crop,
            &staged.staged_source,
            None,
            staged.workbench.id,
            "Crop",
        )
        .unwrap();
    let plan = plan_send_home(&f.index, &f.scope, &crop).unwrap();
    assert_eq!(plan.origin_folder.as_deref(), Some(f.scope.root.as_path()));
    let copied = copy_winner_home(
        &f.index,
        &f.tags,
        &SendHomeRequest {
            scope: f.scope.clone(),
            workbench: plan.workbench,
            winner: crop,
            destination_folder: plan.origin_folder.unwrap(),
            filename: plan.suggested_filename,
            retire_original: None,
            original_in_work: plan.original_in_work,
            original_path: plan.original_path,
            earlier_winner: None,
            use_original_name: false,
            original_stamp: None,
            keep_both: false,
        },
    )
    .unwrap();
    assert_eq!(copied.winner.to.parent(), Some(f.scope.root.as_path()));
    undo_send_to_work(&f.index, &f.tags, &f.scope, staged.moved.as_ref().unwrap()).unwrap();
    assert_eq!(fs::read(&loose).unwrap(), b"phone photo");
}

#[test]
fn an_original_on_another_drive_stays_there_and_its_edit_still_goes_home() {
    let f = Fixture::new();
    let external = Path::new("/dev/shm").join(f.base.file_name().unwrap());
    fs::create_dir(&external).unwrap();
    let source = external.join("sky.png");
    fs::write(&source, b"other drive").unwrap();
    let mut scope = f.scope.clone();
    scope.library_roots.push(external.clone());
    let staged = stage_for_edit(&f.index, &f.tags, &scope, &source, "cropped").unwrap();
    assert!(staged.moved.is_none());
    assert_eq!(staged.staged_source, source);
    let crop = staged.stage_dir.join("sky-crop.png");
    fs::write(&crop, b"crop").unwrap();
    f.index
        .record_edit_lineage(&crop, &source, None, staged.workbench.id, "Crop")
        .unwrap();
    let plan = plan_send_home(&f.index, &scope, &crop).unwrap();
    let unchanged = fs::read(&source).unwrap();
    fs::remove_dir_all(&external).unwrap();
    assert_eq!(unchanged, b"other drive");
    assert_eq!(plan.origin_folder, Some(external));
    assert_eq!(plan.original_path, Some(source));
}

#[test]
fn a_file_another_program_saved_in_a_workspace_belongs_to_its_original() {
    let f = Fixture::new();
    let lake = f.source("Wallpapers/lake.png", b"lake");
    let staged = stage_for_edit(&f.index, &f.tags, &f.scope, &lake, "external").unwrap();
    let stray = staged.stage_dir.join("lake-final.png");
    fs::write(&stray, b"from another tool").unwrap();
    // One original per workspace (D66): the stray file is of it.
    let plan = plan_send_home(&f.index, &f.scope, &stray).unwrap();
    assert_eq!(plan.original_path, Some(lake));
    assert_eq!(plan.original_in_work, Some(staged.staged_source));
}

#[test]
fn stage_names_never_reuse_originals_and_nothing_moves() {
    let f = Fixture::new();
    let peak = f.source("Wallpapers/peak.png", b"peak");
    for stage in ["originals", "Originals", " ", ".hidden"] {
        let refused = stage_for_edit(&f.index, &f.tags, &f.scope, &peak, stage);
        assert!(refused.is_err(), "{stage}");
        assert_eq!(fs::read(&peak).unwrap(), b"peak", "{stage}");
    }
    assert!(stage_name(" exported ").is_ok_and(|name| name == "exported"));
}

#[test]
fn an_image_that_cannot_move_is_edited_in_place() {
    let f = Fixture::new();
    // Work refuses hidden files; the edit still goes to the Edit Bench.
    let hidden = f.source("Wallpapers/.hidden.png", b"hidden");
    let staged = stage_for_edit(&f.index, &f.tags, &f.scope, &hidden, "cropped").unwrap();
    assert!(staged.moved.is_none());
    assert_eq!(staged.staged_source, hidden);
    assert_eq!(fs::read(&hidden).unwrap(), b"hidden");
    assert!(staged.stage_dir.starts_with(&f.scope.root));
}

#[test]
fn pruning_leaves_a_workspace_that_still_holds_a_file_untouched() {
    let f = Fixture::new();
    let peak = f.source("Wallpapers/peak.png", b"peak");
    let staged = stage_for_edit(&f.index, &f.tags, &f.scope, &peak, "cropped").unwrap();
    let workspace = staged.workbench.folder.path.clone();
    // The user's own empty folders, beside the original.
    fs::create_dir_all(workspace.join("References/empty")).unwrap();
    fs::create_dir_all(workspace.join(".keep")).unwrap();
    prune_workspace(&f.scope, &staged.workbench);
    assert!(workspace.join("References/empty").is_dir());
    assert!(workspace.join(".keep").is_dir());
    assert!(staged.stage_dir.is_dir());
    assert_eq!(fs::read(&staged.staged_source).unwrap(), b"peak");

    // With the original home again, nothing but folders is left: all goes.
    undo_send_to_work(&f.index, &f.tags, &f.scope, staged.moved.as_ref().unwrap()).unwrap();
    prune_workspace(&f.scope, &staged.workbench);
    assert!(!workspace.exists());
    assert!(f.scope.root.is_dir());
}

#[test]
fn a_new_file_at_the_originals_old_path_is_not_taken_for_the_original() {
    let f = Fixture::new();
    let peak = f.source("Wallpapers/peak.png", b"peak");
    let staged = stage_for_edit(&f.index, &f.tags, &f.scope, &peak, "cropped").unwrap();
    let crop = staged.stage_dir.join("peak-crop.png");
    fs::write(&crop, b"crop").unwrap();
    // Another program saves a different picture under the freed name.
    fs::write(&peak, b"someone else").unwrap();
    let plan = plan_send_home(&f.index, &f.scope, &crop).unwrap();
    assert_eq!(plan.original_in_origin, None);
    assert_eq!(plan.original_in_work, Some(staged.staged_source.clone()));

    // The original's own bytes back there are the original.
    fs::write(&peak, b"peak").unwrap();
    let plan = plan_send_home(&f.index, &f.scope, &crop).unwrap();
    assert_eq!(plan.original_in_origin, Some(peak));
}

#[test]
fn a_batch_goes_on_after_its_first_image_failed_and_was_undone() {
    let f = Fixture::new();
    let bad = f.source("Wallpapers/bad.png", b"bad");
    let good = f.source("Wallpapers/good.png", b"good");
    let mut batch = BatchStager::new(&f.index, &f.tags, &f.scope, "Export batch".into());
    let first = batch.stage(&bad, "exported").unwrap();
    // Its export failed: the move is undone, and the empty workspace goes.
    undo_send_to_work(&f.index, &f.tags, &f.scope, first.moved.as_ref().unwrap()).unwrap();
    assert!(!first.workbench.folder.path.exists());
    let next = batch.stage(&good, "exported").unwrap();
    assert!(next.workbench.folder.path.is_dir());
    assert_eq!(fs::read(&next.staged_source).unwrap(), b"good");
    assert_eq!(batch.workspace(), Some(&next.workbench));
}

#[test]
fn linking_to_the_edit_bench_folder_itself_still_makes_a_workspace() {
    let f = Fixture::new();
    fs::create_dir_all(&f.scope.root).unwrap();
    let root_bench = discover_edit_bench(&f.index, &f.scope).unwrap().unwrap().0;
    let original = f.source("Wallpapers/fjord.jpg", b"original");
    let winner = f.source("Wallpapers/fjord-final.png", b"edit");
    let finding = Finding {
        winner: winner.clone(),
        original: original.clone(),
        winner_fingerprint: f.fingerprint(&winner),
        original_fingerprint: f.fingerprint(&original),
        workbenches: vec![root_bench.clone()],
        copy_in_work: None,
    };
    let sent = f.link(&finding, LinkTarget::Existing(root_bench)).unwrap();
    assert_eq!(sent.workbench.folder.path, f.scope.root.join("fjord"));
    assert!(!f.scope.root.join("originals").exists());
    undo_send_home(&f.index, &f.tags, &f.scope, &sent).unwrap();
    assert!(original.is_file() && !f.scope.root.join("fjord").exists());
}

fn copy_in(edit: &Path, dir: &Path) -> Result<PathBuf, String> {
    crate::file_ops::copy_to_folder_checked(edit, dir, &|| Ok(()))
}

#[test]
fn an_edit_from_another_program_joins_its_original_and_goes_home_under_its_name() {
    let f = Fixture::new();
    let original = f.source("Wallpapers/wallhaven-1.jpg", b"original");
    // Not in the library: only read, never moved.
    let edit = f.base.join("Horned Rider.png");
    fs::write(&edit, b"repainted").unwrap();
    let add = |edit: &Path, target: &EditTarget| {
        add_edit(&f.index, &f.tags, &f.scope, edit, target, &copy_in)
    };

    let added = add(&edit, &EditTarget::Original(original.clone())).unwrap();
    let staged = added.original.clone().unwrap();
    let bench = added.workbench.clone();
    assert!(added.moved.is_some() && !original.exists());
    assert_eq!(fs::read(&staged).unwrap(), b"original");
    assert_eq!(
        added.edit,
        bench.folder.path.join("edited/Horned Rider.png")
    );
    assert_eq!(fs::read(&added.edit).unwrap(), b"repainted");
    assert_eq!(fs::read(&edit).unwrap(), b"repainted", "the download stays");

    // A second edit, pasted into the workspace, finds its one original.
    let again = add(&edit, &EditTarget::Workspace(bench.clone())).unwrap();
    assert_ne!(again.edit, added.edit);
    assert_eq!(again.original.as_deref(), Some(staged.as_path()));
    assert!(again.moved.is_none());

    // An unrelated name goes home as the original, in its own format.
    let plan = plan_send_home(&f.index, &f.scope, &added.edit).unwrap();
    assert_eq!(plan.origin_folder.as_deref(), original.parent());
    assert_eq!(plan.original_path.as_deref(), Some(original.as_path()));
    assert_eq!(plan.suggested_filename, "wallhaven-1-edited.png");
    assert_eq!(
        original_filename(&original, &plan.winner).as_deref(),
        Some("wallhaven-1.png")
    );

    // Two originals: nothing is guessed.
    let other = f.source("Wallpapers/other.png", b"other");
    f.send_to_existing(bench.clone(), &other).unwrap();
    let loose = add(&edit, &EditTarget::Workspace(bench)).unwrap();
    assert_eq!(loose.original, None);
    assert!(f
        .index
        .edit_lineage_for_output(&loose.edit)
        .unwrap()
        .is_none());
    // Already in the workspace: connected where it is, not copied again.
    let linked = add(&loose.edit, &EditTarget::Original(staged.clone())).unwrap();
    assert_eq!(linked.edit, loose.edit);
    let lineage = f
        .index
        .edit_lineage_for_output(&loose.edit)
        .unwrap()
        .unwrap();
    assert_eq!(lineage.root_original_path, staged);
    // And never the wrong way round.
    assert!(add(&staged, &EditTarget::Original(loose.edit.clone())).is_err());

    // Another original, or an edit of one, is copied: assigned in place, it
    // would be trashed as a draft when this original is returned.
    let bench = owning_bench(&f.index, &f.scope, &staged).unwrap().unwrap();
    let other = bench.folder.path.join("originals/other.png");
    for taken in [&other, &loose.edit] {
        let before = f.index.edit_lineage_for_output(taken).unwrap();
        let target = if taken == &other { &staged } else { &other };
        let copied = add(taken, &EditTarget::Original(target.clone())).unwrap();
        assert_ne!(&copied.edit, taken);
        assert!(taken.is_file());
        assert_eq!(f.index.edit_lineage_for_output(taken).unwrap(), before);
    }

    // A disabled folder in the workspace is off limits, also by symlink.
    let hidden = bench.folder.path.join("hidden");
    fs::create_dir(&hidden).unwrap();
    fs::write(hidden.join("h.png"), b"hidden").unwrap();
    std::os::unix::fs::symlink(hidden.join("h.png"), f.base.join("alias.png")).unwrap();
    let mut scope = f.scope.clone();
    scope.disabled.push(hidden.clone());
    for path in [hidden.join("h.png"), f.base.join("alias.png")] {
        let target = EditTarget::Original(staged.clone());
        assert!(add_edit(&f.index, &f.tags, &scope, &path, &target, &copy_in).is_err());
        assert!(f.index.edit_lineage_for_output(&path).unwrap().is_none());
    }
}

#[test]
fn a_refused_edit_changes_nothing() {
    let f = Fixture::new();
    let original = f.source("Wallpapers/a.png", b"original");
    let edit = f.source("Downloads/b.png", b"edit");
    let target = EditTarget::Original(original.clone());
    let add = |scope: &Scope, edit: &Path, target: &EditTarget, copy: CopyFn<'_>| {
        add_edit(&f.index, &f.tags, scope, edit, target, copy).unwrap_err()
    };
    let refused = add(&f.scope, &edit, &target, &|_, _| Err("disk full".into()));
    assert!(refused.stuck.is_none() && refused.error.contains("disk full"));
    assert_eq!(fs::read(&original).unwrap(), b"original", "back home");
    assert!(
        !f.scope.root.exists() || is_empty_dir(&f.scope.root),
        "no workspace is left behind"
    );
    add(&f.scope, &original, &target, &copy_in);
    let outside = f.base.join("outside.png");
    fs::write(&outside, b"outside").unwrap();
    add(
        &f.scope,
        &edit,
        &EditTarget::Original(outside.clone()),
        &copy_in,
    );
    // Nor one that only looks like it is in the library.
    let alias = original.with_file_name("alias.png");
    std::os::unix::fs::symlink(&outside, &alias).unwrap();
    add(&f.scope, &edit, &EditTarget::Original(alias), &copy_in);
    let mut disabled = f.scope.clone();
    disabled.disabled = vec![original.parent().unwrap().to_path_buf()];
    add(&disabled, &edit, &target, &copy_in);
    assert_eq!(fs::read(&original).unwrap(), b"original");
    assert_eq!(fs::read(&edit).unwrap(), b"edit");
}

type CopyFn<'a> = &'a dyn Fn(&Path, &Path) -> Result<PathBuf, String>;

#[test]
fn parked_originals_go_home_and_their_edits_still_can() {
    let f = Fixture::new();
    let originals: Vec<_> = ["sea.jpg", "hill.jpg", "lake.jpg", "moon.jpg"]
        .iter()
        .map(|name| f.source(&format!("Places/{name}"), name.as_bytes()))
        .collect();
    let bucket = f.bucket(&originals.iter().map(PathBuf::as_path).collect::<Vec<_>>());
    let sent: Vec<_> = originals
        .iter()
        .enumerate()
        .map(|(i, path)| f.send(&format!("bench-{i}"), path).unwrap())
        .collect();
    // An edit made by hand stays beside the first.
    let draft = sent[0].workbench.folder.path.join("sea-upscaled.jpg");
    fs::write(&draft, b"upscaled").unwrap();
    // The third's old name was taken by another picture, and an edit of the
    // fourth already went home under another name.
    fs::write(&originals[2], b"a stranger").unwrap();
    let winner = sent[3].workbench.folder.path.join("moon-4k.jpg");
    fs::write(&winner, b"4k").unwrap();
    let plan = plan_send_home(&f.index, &f.scope, &winner).unwrap();
    send_home(
        &f.index,
        &f.tags,
        &SendHomeRequest {
            scope: f.scope.clone(),
            workbench: plan.workbench.clone(),
            winner,
            destination_folder: plan.origin_folder.clone().unwrap(),
            filename: "moon-4k.jpg".into(),
            retire_original: None,
            original_in_work: plan.original_in_work.clone(),
            original_path: plan.original_path.clone(),
            earlier_winner: None,
            use_original_name: false,
            original_stamp: None,
            keep_both: true,
        },
    )
    .unwrap();

    let parked = parked_originals(&f.index, &f.scope).unwrap();
    let homes: Vec<_> = parked.iter().map(|p| p.home.clone()).collect();
    assert_eq!(homes, originals[..2]);
    // A file that took the original's place on the bench is not it.
    fs::write(&parked[1].path, b"painted over").unwrap();
    assert!(bring_home(&f.index, &f.tags, &f.scope, &parked[1]).is_err());
    assert_eq!(fs::read(&parked[1].path).unwrap(), b"painted over");
    assert!(!originals[1].exists());
    fs::write(&parked[1].path, b"hill.jpg").unwrap();
    for original in &parked {
        bring_home(&f.index, &f.tags, &f.scope, original).unwrap();
        assert!(!original.path.exists());
    }
    assert_eq!(fs::read(&originals[0]).unwrap(), b"sea.jpg");
    assert_eq!(fs::read(&originals[1]).unwrap(), b"hill.jpg");
    assert_eq!(fs::read(&originals[2]).unwrap(), b"a stranger");
    let members = f.members(bucket);
    assert!(members.contains(&originals[0]) && members.contains(&originals[1]));
    assert!(members.contains(&sent[2].placed));
    // The edit is where it was, and still knows where it belongs. The bench
    // with nothing left on it is gone.
    assert_eq!(fs::read(&draft).unwrap(), b"upscaled");
    let plan = plan_send_home(&f.index, &f.scope, &draft).unwrap();
    assert_eq!(plan.origin_folder.as_deref(), originals[0].parent());
    assert!(!sent[1].workbench.folder.path.exists());
    assert!(parked_originals(&f.index, &f.scope).unwrap().is_empty());

    // A second look at the same finding does nothing.
    assert!(bring_home(&f.index, &f.tags, &f.scope, &parked[0]).is_err());
}
