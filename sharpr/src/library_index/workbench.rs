//! Schema v3, from when edits moved onto an Edit Bench on disk (D51 to D67).
//! Nothing adds rows to these tables any more; they stay, and the ones that
//! name files follow renames, so what they say remains true.

use std::path::{Path, PathBuf};

use rusqlite::{
    params, Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior,
};

use super::{path_to_string, LibraryIndex, BUCKET_MEMBERSHIP_VERSION, WORKBENCH_VERSION};

/// Raw row in `workbench_links`, kept whole for exact Undo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredWorkbenchLink {
    pub sent_home_path: PathBuf,
    pub winner_fingerprint: String,
    pub workbench_id: i64,
    pub original_path: PathBuf,
    pub created_at: i64,
}

const SCHEMA: &str = "
CREATE TABLE workbenches (
    id INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    path TEXT NOT NULL,
    dev INTEGER NOT NULL,
    ino INTEGER NOT NULL,
    birth TEXT NOT NULL,
    available INTEGER NOT NULL DEFAULT 1,
    root_path TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    UNIQUE (dev, ino, birth)
);
CREATE INDEX idx_workbenches_root ON workbenches(root_path, available);

CREATE TABLE workbench_origins (
    workbench_id INTEGER NOT NULL REFERENCES workbenches(id),
    original_path TEXT NOT NULL,
    origin_folder TEXT NOT NULL,
    original_fingerprint TEXT NOT NULL,
    relative_path TEXT NOT NULL,
    retired_at INTEGER,
    status TEXT NOT NULL DEFAULT 'in_work',
    PRIMARY KEY (workbench_id, relative_path)
);
CREATE INDEX idx_workbench_origins_source ON workbench_origins(workbench_id, original_path);

CREATE TABLE workbench_links (
    sent_home_path TEXT PRIMARY KEY,
    winner_fingerprint TEXT NOT NULL,
    workbench_id INTEGER NOT NULL REFERENCES workbenches(id),
    original_path TEXT NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE INDEX idx_workbench_links_winner ON workbench_links(winner_fingerprint);

CREATE TABLE workbench_boards (
    workbench_id INTEGER PRIMARY KEY REFERENCES workbenches(id),
    camera_x REAL NOT NULL DEFAULT 0,
    camera_y REAL NOT NULL DEFAULT 0,
    zoom REAL NOT NULL DEFAULT 1 CHECK (zoom > 0)
);
CREATE TABLE workbench_piles (
    workbench_id INTEGER NOT NULL REFERENCES workbenches(id),
    id INTEGER NOT NULL,
    title TEXT,
    suggested_label TEXT,
    confidence REAL,
    folded INTEGER NOT NULL DEFAULT 0,
    x REAL NOT NULL,
    y REAL NOT NULL,
    width REAL NOT NULL,
    height REAL NOT NULL,
    PRIMARY KEY (workbench_id, id)
);
CREATE TABLE workbench_layouts (
    workbench_id INTEGER NOT NULL REFERENCES workbenches(id),
    relative_path TEXT NOT NULL,
    x REAL NOT NULL,
    y REAL NOT NULL,
    pile_id INTEGER,
    z INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (workbench_id, relative_path),
    FOREIGN KEY (workbench_id, pile_id) REFERENCES workbench_piles(workbench_id, id)
        DEFERRABLE INITIALLY DEFERRED
);

-- A durable receipt exists before the filesystem move. The relocation
-- transaction removes it only when its bucket, fingerprint and origin writes
-- commit. An interrupted receipt can therefore surface where to find a file.
CREATE TABLE workbench_pending_moves (
    from_path TEXT PRIMARY KEY,
    to_path TEXT NOT NULL,
    dev INTEGER NOT NULL,
    ino INTEGER NOT NULL,
    fingerprint TEXT NOT NULL
);
";

fn version(conn: &Connection) -> rusqlite::Result<i64> {
    conn.pragma_query_value(None, "user_version", |row| row.get(0))
}

fn counts(conn: &Connection) -> rusqlite::Result<Vec<(String, i64)>> {
    let mut stmt = conn.prepare(
        "SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
    )?;
    let names = stmt
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    names
        .into_iter()
        .map(|name| {
            let quoted = name.replace('"', "\"\"");
            let count =
                conn.query_row(&format!("SELECT COUNT(*) FROM \"{quoted}\""), [], |row| {
                    row.get(0)
                })?;
            Ok((name, count))
        })
        .collect()
}

fn backup_directory(parent: &Path) -> std::io::Result<PathBuf> {
    let parent = parent.join("backups");
    std::fs::create_dir_all(&parent)?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let directory = parent.join(format!("before-workbench-v3-{stamp}"));
    std::fs::create_dir(&directory)?;
    Ok(directory)
}

impl LibraryIndex {
    pub fn migrate_workbenches(&self) -> Result<(), String> {
        let result = self.migrate_workbenches_with(
            |conn, file| {
                conn.execute("VACUUM INTO ?1", [path_to_string(file)])
                    .map(|_| ())
            },
            |_| Ok(()),
        );
        self.curation_read_only
            .store(result.is_err(), std::sync::atomic::Ordering::Release);
        result
    }

    fn migrate_workbenches_with(
        &self,
        write_backup: impl FnOnce(&Connection, &Path) -> rusqlite::Result<()>,
        before_commit: impl FnOnce(&Connection) -> rusqlite::Result<()>,
    ) -> Result<(), String> {
        let text = |error: rusqlite::Error| error.to_string();
        let mut conn = self.conn().map_err(text)?;
        if version(&conn).map_err(text)? == WORKBENCH_VERSION {
            return Ok(());
        }
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(text)?;
        match version(&tx).map_err(text)? {
            WORKBENCH_VERSION => return Ok(()),
            BUCKET_MEMBERSHIP_VERSION
                if super::identity::membership_migrated(&tx).map_err(text)? => {}
            _ => {
                return Err(
                    "Finish upgrading bucket membership before upgrading Workbenches".into(),
                )
            }
        }
        if let Some(path) = &self.path {
            let dir = backup_directory(path.parent().unwrap_or(Path::new(".")))
                .map_err(|error| format!("Could not create the Workbench backup: {error}"))?;
            let file = dir.join("library-index.sqlite");
            let verify = || -> Result<(), String> {
                // The IMMEDIATE transaction keeps the source snapshot stable
                // while the separate reader writes and verifies the backup.
                let reader = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
                    .map_err(text)?;
                let expected = counts(&tx).map_err(text)?;
                write_backup(&reader, &file).map_err(text)?;
                let backup = Connection::open_with_flags(&file, OpenFlags::SQLITE_OPEN_READ_ONLY)
                    .map_err(text)?;
                let integrity: String = backup
                    .query_row("PRAGMA integrity_check", [], |row| row.get(0))
                    .map_err(text)?;
                if integrity != "ok"
                    || counts(&backup).map_err(text)? != expected
                    || version(&backup).map_err(text)? != BUCKET_MEMBERSHIP_VERSION
                {
                    return Err("the backup integrity, version or row counts did not match".into());
                }
                for path in [&file, &dir, &dir.parent().unwrap().to_path_buf()] {
                    std::fs::File::open(path)
                        .and_then(|f| f.sync_all())
                        .map_err(|e| e.to_string())?;
                }
                Ok(())
            };
            if let Err(error) = verify() {
                return match std::fs::remove_dir_all(&dir) {
                    Ok(()) => Err(format!("Could not verify the Workbench backup: {error}")),
                    Err(cleanup) => Err(format!(
                        "Workbench backup failed: {error}. Could not remove {}: {cleanup}",
                        dir.display()
                    )),
                };
            }
        }
        tx.execute_batch(SCHEMA).map_err(text)?;
        crate::db_version::stamp(&tx, WORKBENCH_VERSION).map_err(text)?;
        before_commit(&tx).map_err(text)?;
        tx.commit().map_err(text)
    }
}

pub(super) fn rename_edit_lineage_in_tx(
    tx: &Transaction<'_>,
    from: &Path,
    to: &Path,
) -> rusqlite::Result<()> {
    let from_str = path_to_string(from);
    let to_str = path_to_string(to);
    tx.execute(
        "UPDATE edit_lineage SET output_path = ?2 WHERE output_path = ?1",
        params![&from_str, &to_str],
    )?;
    tx.execute(
        "UPDATE edit_lineage SET parent_path = ?2 WHERE parent_path = ?1",
        params![&from_str, &to_str],
    )?;
    tx.execute(
        "UPDATE edit_lineage SET root_original_path = ?2 WHERE root_original_path = ?1",
        params![&from_str, &to_str],
    )?;
    Ok(())
}

fn read_link_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<StoredWorkbenchLink> {
    Ok(StoredWorkbenchLink {
        sent_home_path: PathBuf::from(row.get::<_, String>(0)?),
        winner_fingerprint: row.get(1)?,
        workbench_id: row.get(2)?,
        original_path: PathBuf::from(row.get::<_, String>(3)?),
        created_at: row.get(4)?,
    })
}

pub(super) fn relocate_link_in_tx(
    tx: &Transaction<'_>,
    from: &Path,
    to: &Path,
) -> rusqlite::Result<()> {
    if version(tx)? < WORKBENCH_VERSION {
        return Ok(());
    }
    tx.execute(
        "UPDATE workbench_links SET sent_home_path = ?2 WHERE sent_home_path = ?1",
        params![path_to_string(from), path_to_string(to)],
    )?;
    Ok(())
}

pub(super) fn replace_links_in_tx(
    tx: &Transaction<'_>,
    original: &Path,
    also: &[PathBuf],
    placed: &Path,
    new_fingerprint: Option<&str>,
) -> rusqlite::Result<(Vec<StoredWorkbenchLink>, Option<StoredWorkbenchLink>)> {
    if version(tx)? < WORKBENCH_VERSION {
        return Ok((Vec::new(), None));
    }
    let mut paths: Vec<String> = std::iter::once(original)
        .chain(also.iter().map(PathBuf::as_path))
        .chain(std::iter::once(placed))
        .map(path_to_string)
        .collect();
    paths.sort();
    paths.dedup();
    let mut removed = Vec::new();
    for path in &paths {
        if let Some(link) = tx
            .query_row(
                "SELECT sent_home_path, winner_fingerprint, workbench_id, original_path, created_at
                 FROM workbench_links WHERE sent_home_path = ?1",
                [path],
                read_link_row,
            )
            .optional()?
        {
            tx.execute(
                "DELETE FROM workbench_links WHERE sent_home_path = ?1",
                [path],
            )?;
            removed.push(link);
        }
    }
    let Some(first) = removed.first() else {
        return Ok((Vec::new(), None));
    };
    let added = StoredWorkbenchLink {
        sent_home_path: placed.to_path_buf(),
        winner_fingerprint: new_fingerprint
            .map(String::from)
            .unwrap_or_else(|| first.winner_fingerprint.clone()),
        workbench_id: first.workbench_id,
        original_path: first.original_path.clone(),
        created_at: first.created_at,
    };
    tx.execute(
        "INSERT INTO workbench_links
         (sent_home_path, winner_fingerprint, workbench_id, original_path, created_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            path_to_string(&added.sent_home_path),
            &added.winner_fingerprint,
            added.workbench_id,
            path_to_string(&added.original_path),
            added.created_at
        ],
    )?;
    Ok((removed, Some(added)))
}

pub(super) fn undo_replace_links_in_tx(
    tx: &Transaction<'_>,
    removed_links: &[StoredWorkbenchLink],
    added_link: Option<&StoredWorkbenchLink>,
) -> rusqlite::Result<()> {
    if version(tx)? < WORKBENCH_VERSION {
        return Ok(());
    }
    if let Some(added) = added_link {
        tx.execute(
            "DELETE FROM workbench_links WHERE sent_home_path = ?1",
            [path_to_string(&added.sent_home_path)],
        )?;
    }
    for link in removed_links {
        tx.execute(
            "INSERT OR REPLACE INTO workbench_links
             (sent_home_path, winner_fingerprint, workbench_id, original_path, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                path_to_string(&link.sent_home_path),
                &link.winner_fingerprint,
                link.workbench_id,
                path_to_string(&link.original_path),
                link.created_at
            ],
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture(PathBuf);

    impl Fixture {
        fn index(&self) -> (LibraryIndex, PathBuf, i64) {
            let path = self.0.join("library-index.sqlite");
            let (index, _) = LibraryIndex::open_at(&path).unwrap();
            let id = index
                .create_collection("fixture", None, "Keep", &[], None, None)
                .unwrap()
                .id;
            let conn = index.conn().unwrap();
            conn.execute(
                "INSERT INTO collection_items VALUES (?1, '/library/stored.png', 123)",
                [id],
            )
            .unwrap();
            conn.execute(
                "UPDATE collections SET tag_migrated_at = NULL WHERE id = ?1",
                [id],
            )
            .unwrap();
            drop(conn);
            (index, path, id)
        }
    }

    impl Default for Fixture {
        fn default() -> Self {
            Self(std::env::temp_dir().join(format!(
                    "sharpr-v3-{}-{}",
                    std::process::id(),
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap()
                        .as_nanos(),
                )))
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn workbench_migration_preserves_v1_tags_and_v2_members_in_verified_backup() {
        let fixture = Fixture::default();
        let (index, path, id) = fixture.index();
        let tags = crate::tags::TagDatabase::open_in_memory().unwrap();
        assert_eq!(
            version(&index.conn().unwrap()).unwrap(),
            crate::db_version::PRE_MEMBERSHIP_VERSION
        );
        assert!(
            index.migrate_workbenches().is_err(),
            "v1 needs bucket migration first"
        );
        crate::buckets::migrate(&index, &tags, &fixture.0.join("backups")).unwrap();
        assert_eq!(
            version(&index.conn().unwrap()).unwrap(),
            BUCKET_MEMBERSHIP_VERSION
        );
        let legacy_count = counts(&index.conn().unwrap()).unwrap();
        let members = index.bucket_members(&[id]).unwrap();
        assert_eq!(members[0].last_path, Path::new("/library/stored.png"));
        index.migrate_workbenches().unwrap();
        drop(index);
        let (index, _) = LibraryIndex::open_at(&path).unwrap();
        index.migrate_workbenches().unwrap();
        let conn = index.conn().unwrap();
        assert_eq!(version(&conn).unwrap(), WORKBENCH_VERSION);
        let counts_after = counts(&conn).unwrap();
        for legacy in &legacy_count {
            assert!(counts_after.contains(legacy));
        }
        let backups = std::fs::read_dir(fixture.0.join("backups"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                path.file_name()
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .starts_with("before-workbench-v3-")
            })
            .collect::<Vec<_>>();
        assert_eq!(backups.len(), 1);
        let backup = Connection::open_with_flags(
            backups[0].join("library-index.sqlite"),
            OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        assert_eq!(version(&backup).unwrap(), BUCKET_MEMBERSHIP_VERSION);
        assert_eq!(counts(&backup).unwrap(), legacy_count);
    }

    #[test]
    fn workbench_backup_failure_and_interrupted_ddl_leave_v2_readable_and_retryable() {
        let fixture = Fixture::default();
        let (index, path, id) = fixture.index();
        let tags = crate::tags::TagDatabase::open_in_memory().unwrap();
        crate::buckets::migrate(&index, &tags, &fixture.0.join("buckets-backup")).unwrap();
        let fake_full = |_: &Connection, destination: &Path| {
            std::fs::write(destination, b"partial file").unwrap();
            Err(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(libc::ENOSPC),
                Some("disk full".into()),
            ))
        };
        assert!(index
            .migrate_workbenches_with(fake_full, |_| Ok(()))
            .unwrap_err()
            .contains("disk full"));
        let backups = fixture.0.join("backups");
        assert_eq!(std::fs::read_dir(&backups).unwrap().count(), 0);
        std::fs::remove_dir(&backups).unwrap();
        std::fs::write(&backups, b"blocks backup").unwrap();
        assert!(index.migrate_workbenches().is_err());
        assert!(index
            .add_bucket_members(id, &[])
            .unwrap_err()
            .to_string()
            .contains("upgrade"));
        assert_eq!(index.bucket_members(&[id]).unwrap().len(), 1);
        assert_eq!(
            version(&index.conn().unwrap()).unwrap(),
            BUCKET_MEMBERSHIP_VERSION
        );
        std::fs::remove_file(&backups).unwrap();

        let result = index.migrate_workbenches_with(
            |conn, dest| {
                conn.execute("VACUUM INTO ?1", [path_to_string(dest)])
                    .map(|_| ())
            },
            |tx| {
                assert_eq!(version(tx).unwrap(), WORKBENCH_VERSION);
                Err(rusqlite::Error::InvalidQuery)
            },
        );
        assert!(result.is_err());
        drop(index);
        let (index, _) = LibraryIndex::open_at(&path).unwrap();
        let conn = index.conn().unwrap();
        assert_eq!(version(&conn).unwrap(), BUCKET_MEMBERSHIP_VERSION);
        assert!(!counts(&conn)
            .unwrap()
            .iter()
            .any(|(table, _)| table == "workbenches"));
        drop(conn);
        index.migrate_workbenches().unwrap();
        assert_eq!(version(&index.conn().unwrap()).unwrap(), WORKBENCH_VERSION);
    }
}
