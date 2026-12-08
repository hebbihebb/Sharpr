//! Databases written by the SQLite that Sharpr shipped before the
//! RUSTSEC-2026-0459 upgrade (3.45.0) must open with every row intact. The
//! fixtures are described in `tests/assets/README.md`.

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags};

/// Copies the fixtures to a directory of their own; tests never open the
/// checked-in files.
fn fixtures(name: &str) -> PathBuf {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/assets/sqlite-3.45");
    let dir = std::env::temp_dir().join(format!(
        "sharpr-db-upgrade-{name}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    for entry in std::fs::read_dir(source).unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(entry.path(), dir.join(entry.file_name())).unwrap();
    }
    dir
}

fn check(path: &Path, user_version: i64, rows: &[(&str, i64)]) {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let integrity: String = conn
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .unwrap();
    assert_eq!(integrity, "ok", "{}", path.display());
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, user_version, "{}", path.display());
    for (table, expected) in rows {
        let found: i64 = conn
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(found, *expected, "rows in {table}");
    }
}

#[test]
fn bundled_sqlite_has_the_wal_page_size_fix() {
    assert!(
        rusqlite::version_number() >= 3_054_000,
        "bundled SQLite {} is affected by RUSTSEC-2026-0459",
        rusqlite::version()
    );
}

#[test]
fn old_library_index_keeps_its_rows_including_the_unsaved_log() {
    let dir = fixtures("index");
    let path = dir.join("library-index.sqlite");
    // Most rows were only in the write-ahead log, as after a crash.
    assert!(std::fs::metadata(dir.join("library-index.sqlite-wal")).is_ok_and(|log| log.len() > 0));
    {
        let (index, _) = crate::library_index::LibraryIndex::open_at(&path).unwrap();
        assert!(index.is_membership_migrated().unwrap());
        index.migrate_workbenches().unwrap();
        let members = index.bucket_members(&[1, 2]).unwrap();
        assert_eq!(members.len(), 3);
        assert!(members.iter().any(|member| {
            member.collection_id == 2
                && member.last_path == Path::new("/fixture/Pictures/Ísland/þoka two.jpg")
                && member.fingerprint.as_deref() == Some("bbbb")
        }));
    }
    check(
        &path,
        3,
        &[
            ("folders", 2),
            ("images", 3),
            ("schema_meta", 2),
            ("collections", 2),
            ("collection_items", 1),
            ("file_fingerprints", 3),
            ("image_detail", 2),
            ("bucket_members", 3),
            ("workbenches", 0),
        ],
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn old_tags_database_keeps_its_rows() {
    let dir = fixtures("tags");
    let path = dir.join("tags.sqlite3");
    {
        let tags = crate::tags::TagDatabase::open_at(&path).unwrap();
        assert_eq!(tags.stored_rows().unwrap().len(), 4);
        // VACUUM INTO is how every migration backup is made.
        tags.backup_to(&dir.join("backup.sqlite3")).unwrap();
    }
    for database in [path, dir.join("backup.sqlite3")] {
        check(&database, 1, &[("file_tags", 4), ("image_quality", 2)]);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn old_visual_search_index_keeps_its_vectors() {
    let dir = fixtures("vectors");
    let path = dir.join("visual-search.sqlite");
    {
        let store = crate::visual_search::store::Store::open(&path).unwrap();
        let vectors = store.vectors("fixture-model").unwrap();
        assert_eq!(vectors.len(), 3);
        assert_eq!(vectors["bbbb"][1], 1.0);
        assert_eq!(store.failures("fixture-model").unwrap().len(), 1);
    }
    check(
        &path,
        1,
        &[("vectors", 3), ("failures", 1), ("model_files", 2)],
    );
    std::fs::remove_dir_all(dir).unwrap();
}
