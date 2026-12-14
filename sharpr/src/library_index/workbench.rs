//! Workbench v3 is independent of the legacy schema_meta version.

use std::path::{Path, PathBuf};

use rusqlite::{
    params, Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior,
};

use super::identity::{move_fingerprint_row, write_member_records, MemberRecord};
use super::{now_secs, path_to_string, LibraryIndex, BUCKET_MEMBERSHIP_VERSION, WORKBENCH_VERSION};
use crate::workbench::{Folder, PendingMove, Workbench};

/// Structural edit lineage row (D65): maps one derived image on the Edit Bench
/// to its immediate parent and root original. Structural links only — never
/// prompts, seeds, or generation parameters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditLineage {
    pub output_path: PathBuf,
    pub parent_path: PathBuf,
    pub root_original_path: PathBuf,
    pub workbench_id: i64,
    pub op_label: String,
    pub created_at: i64,
}

/// One stored origin record for a file inside a Workbench.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkbenchOrigin {
    pub workbench_id: i64,
    pub original_path: PathBuf,
    pub origin_folder: PathBuf,
    pub original_fingerprint: String,
    pub relative_path: PathBuf,
    pub retired_at: Option<i64>,
    pub status: String,
}

/// Raw row in `workbench_links`, kept whole for exact Undo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredWorkbenchLink {
    pub sent_home_path: PathBuf,
    pub winner_fingerprint: String,
    pub workbench_id: i64,
    pub original_path: PathBuf,
    pub created_at: i64,
}

/// Resolved link for the viewer readout (`Work: <name> (N) ↗`) and reopen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkbenchLinkInfo {
    pub link: StoredWorkbenchLink,
    pub workbench: Workbench,
    pub available: bool,
}

/// Everything SQLite needs to commit a Send Home atomically once files are in place.
#[derive(Clone, Debug)]
pub struct SendHomeCommit {
    pub workbench_id: i64,
    pub winner_from: PathBuf,
    pub sent_home_path: PathBuf,
    pub winner_fingerprint: String,
    /// Original's origin path (e.g. `Wallpapers/Vestrahorn.jpg`) if known.
    pub original_path: Option<PathBuf>,
    /// Original's path inside `<workbench>/originals/` if it is there.
    pub original_in_work: Option<PathBuf>,
    /// If Send Home moved the original from origin into `originals/` just now: `(from, to, rel, fp)`.
    pub moved_original: Option<(PathBuf, PathBuf, PathBuf, String)>,
    /// If Send Home moved an earlier winner back into the Workbench: `(from, to)`.
    pub moved_earlier_winner: Option<(PathBuf, PathBuf)>,
    /// Pending move receipt keys (`from_path`) to clear on commit.
    pub clear_receipts: Vec<PathBuf>,
}

/// Exact database deltas returned by `commit_send_home` so Undo restores them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SendHomeDbOutcome {
    pub removed_bucket_rows: Vec<MemberRecord>,
    pub added_bucket_rows: Vec<MemberRecord>,
    pub removed_links: Vec<StoredWorkbenchLink>,
    pub added_link: StoredWorkbenchLink,
    pub retired_origin_relative: Option<PathBuf>,
    pub inserted_origin_relative: Option<PathBuf>,
    pub previous_origin: Option<WorkbenchOrigin>,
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

    pub fn discover_workbenches(
        &self,
        root: &Path,
        folders: &[Folder],
    ) -> rusqlite::Result<Vec<Workbench>> {
        let mut conn = self.conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let stored = {
            let mut stmt = tx.prepare(
                "SELECT id FROM workbenches WHERE root_path = ?1 AND path != ?1 AND available = 1",
            )?;
            let active = stmt.query_map([path_to_string(root)], |row| row.get::<_, i64>(0))?;
            active.collect::<rusqlite::Result<std::collections::HashSet<_>>>()?
        };
        let mut missing = stored;
        let mut rows = Vec::new();
        for folder in folders {
            let id = upsert(&tx, root, folder)?;
            missing.remove(&id);
            rows.push(Workbench {
                id,
                folder: folder.clone(),
            });
        }
        for id in missing {
            tx.execute(
                "UPDATE workbenches SET available = 0, updated_at = ?2 WHERE id = ?1",
                params![id, now_secs()],
            )?;
        }
        tx.commit()?;
        Ok(rows)
    }

    pub fn register_workbench(&self, root: &Path, folder: &Folder) -> rusqlite::Result<Workbench> {
        let mut conn = self.conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let id = upsert(&tx, root, folder)?;
        tx.commit()?;
        Ok(Workbench {
            id,
            folder: folder.clone(),
        })
    }

    /// Records an advisory origin for a source image run through the ComfyUI
    /// Workbench Bridge from outside a Workbench, so Send Home knows where to
    /// return the result and move the original into `originals/`.
    pub fn record_bridge_origin(
        &self,
        workbench_id: i64,
        original_path: &Path,
        origin_folder: &Path,
        fingerprint: &str,
    ) -> rusqlite::Result<()> {
        let filename = original_path
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("original");
        let relative = format!("originals/{filename}");
        self.conn()?.execute(
            "INSERT OR IGNORE INTO workbench_origins
             (workbench_id, original_path, origin_folder, original_fingerprint, relative_path, status)
             VALUES (?1, ?2, ?3, ?4, ?5, 'in_work')",
            params![
                workbench_id,
                path_to_string(original_path),
                path_to_string(origin_folder),
                fingerprint,
                relative,
            ],
        )?;
        Ok(())
    }

    pub fn retains_workbench_origin(&self, id: i64, relative: &Path) -> rusqlite::Result<bool> {
        self.conn()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM workbench_origins WHERE workbench_id = ?1 AND relative_path = ?2)",
            params![id, path_to_string(relative)],
            |row| row.get(0),
        )
    }

    pub fn stage_workbench_move(&self, pending: &PendingMove) -> rusqlite::Result<()> {
        let conn = self.conn()?;
        // Commit the receipt durably before moving either directory entry.
        conn.pragma_update(None, "synchronous", "FULL")?;
        let result = conn.execute(
            "INSERT INTO workbench_pending_moves VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                path_to_string(&pending.from),
                path_to_string(&pending.to),
                pending.dev as i64,
                pending.ino as i64,
                pending.fingerprint
            ],
        );
        let reset = conn.pragma_update(None, "synchronous", "NORMAL");
        result?;
        reset
    }

    pub fn clear_workbench_move(&self, from: &Path) -> rusqlite::Result<()> {
        self.conn()?.execute(
            "DELETE FROM workbench_pending_moves WHERE from_path = ?1",
            [path_to_string(from)],
        )?;
        Ok(())
    }

    pub fn pending_workbench_moves(&self) -> rusqlite::Result<Vec<PendingMove>> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare("SELECT from_path, to_path, dev, ino, fingerprint FROM workbench_pending_moves ORDER BY from_path")?;
        let rows = stmt.query_map([], |row| {
            Ok(PendingMove {
                from: PathBuf::from(row.get::<_, String>(0)?),
                to: PathBuf::from(row.get::<_, String>(1)?),
                dev: row.get::<_, i64>(2)? as u64,
                ino: row.get::<_, i64>(3)? as u64,
                fingerprint: row.get(4)?,
            })
        })?;
        rows.collect()
    }

    pub fn pending_workbench_move_for(&self, from: &Path) -> rusqlite::Result<Option<PendingMove>> {
        let conn = self.conn()?;
        if version(&conn)? < WORKBENCH_VERSION {
            return Ok(None);
        }
        conn.query_row(
            "SELECT from_path, to_path, dev, ino, fingerprint FROM workbench_pending_moves WHERE from_path = ?1",
            [path_to_string(from)],
            |row| {
                Ok(PendingMove {
                    from: PathBuf::from(row.get::<_, String>(0)?),
                    to: PathBuf::from(row.get::<_, String>(1)?),
                    dev: row.get::<_, i64>(2)? as u64,
                    ino: row.get::<_, i64>(3)? as u64,
                    fingerprint: row.get(4)?,
                })
            },
        )
        .optional()
    }

    pub fn workbench_by_id(&self, id: i64) -> rusqlite::Result<Option<(Workbench, bool)>> {
        let conn = self.conn()?;
        if version(&conn)? < WORKBENCH_VERSION {
            return Ok(None);
        }
        conn.query_row(
            "SELECT id, path, dev, ino, birth, available FROM workbenches WHERE id = ?1",
            [id],
            |row| {
                Ok((
                    Workbench {
                        id: row.get(0)?,
                        folder: Folder {
                            path: PathBuf::from(row.get::<_, String>(1)?),
                            dev: row.get::<_, i64>(2)? as u64,
                            ino: row.get::<_, i64>(3)? as u64,
                            birth: row.get(4)?,
                        },
                    },
                    row.get::<_, i64>(5)? != 0,
                ))
            },
        )
        .optional()
    }

    pub fn workbench_origins(&self, workbench_id: i64) -> rusqlite::Result<Vec<WorkbenchOrigin>> {
        let conn = self.conn()?;
        if version(&conn)? < WORKBENCH_VERSION {
            return Ok(Vec::new());
        }
        let mut stmt = conn.prepare(
            "SELECT workbench_id, original_path, origin_folder, original_fingerprint, relative_path, retired_at, status
             FROM workbench_origins WHERE workbench_id = ?1 ORDER BY relative_path",
        )?;
        let rows = stmt.query_map([workbench_id], |row| {
            Ok(WorkbenchOrigin {
                workbench_id: row.get(0)?,
                original_path: PathBuf::from(row.get::<_, String>(1)?),
                origin_folder: PathBuf::from(row.get::<_, String>(2)?),
                original_fingerprint: row.get(3)?,
                relative_path: PathBuf::from(row.get::<_, String>(4)?),
                retired_at: row.get(5)?,
                status: row.get(6)?,
            })
        })?;
        rows.collect()
    }

    pub fn workbench_links_for_workbench(
        &self,
        workbench_id: i64,
    ) -> rusqlite::Result<Vec<StoredWorkbenchLink>> {
        let conn = self.conn()?;
        if version(&conn)? < WORKBENCH_VERSION {
            return Ok(Vec::new());
        }
        let mut stmt = conn.prepare(
            "SELECT sent_home_path, winner_fingerprint, workbench_id, original_path, created_at
             FROM workbench_links WHERE workbench_id = ?1 ORDER BY created_at DESC, sent_home_path",
        )?;
        let rows = stmt.query_map([workbench_id], read_link_row)?;
        rows.collect()
    }

    /// Fast indexed lookup for the viewer readout (`Work: <name> (N) ↗`).
    /// Never hashes on disk: checks `sent_home_path` PK first, then cached
    /// `file_fingerprints` hash for identical copies.
    pub fn workbench_link_for_path(
        &self,
        path: &Path,
    ) -> rusqlite::Result<Option<WorkbenchLinkInfo>> {
        let conn = self.conn()?;
        if version(&conn)? < WORKBENCH_VERSION {
            return Ok(None);
        }
        let path_str = path_to_string(path);
        let direct = conn
            .query_row(
                "SELECT l.sent_home_path, l.winner_fingerprint, l.workbench_id, l.original_path, l.created_at,
                        w.path, w.dev, w.ino, w.birth, w.available
                 FROM workbench_links l
                 JOIN workbenches w ON w.id = l.workbench_id
                 WHERE l.sent_home_path = ?1",
                [&path_str],
                read_link_info_row,
            )
            .optional()?;
        if direct.is_some() {
            return Ok(direct);
        }
        conn.query_row(
            "SELECT l.sent_home_path, l.winner_fingerprint, l.workbench_id, l.original_path, l.created_at,
                    w.path, w.dev, w.ino, w.birth, w.available
             FROM file_fingerprints f
             JOIN workbench_links l ON l.winner_fingerprint = f.hash
             JOIN workbenches w ON w.id = l.workbench_id
             WHERE f.path = ?1
             ORDER BY l.created_at DESC
             LIMIT 1",
            [&path_str],
            read_link_info_row,
        )
        .optional()
    }

    pub fn commit_send_home(&self, commit: &SendHomeCommit) -> Result<SendHomeDbOutcome, String> {
        let text = |error: rusqlite::Error| error.to_string();
        let mut conn = self.curation_conn().map_err(text)?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(text)?;
        if version(&tx).map_err(text)? < WORKBENCH_VERSION {
            return Err("Finish upgrading Workbenches before sending images home".into());
        }
        // Collect all source paths whose bucket memberships follow the new winner
        // (winner itself, retired original in origin and/or originals/, and retired earlier winner).
        let mut source_paths: Vec<String> = vec![
            path_to_string(&commit.winner_from),
            path_to_string(&commit.sent_home_path),
        ];
        if let Some(orig) = &commit.original_path {
            source_paths.push(path_to_string(orig));
        }
        if let Some(orig_work) = &commit.original_in_work {
            source_paths.push(path_to_string(orig_work));
        }
        if let Some((from, to, _, _)) = &commit.moved_original {
            source_paths.push(path_to_string(from));
            source_paths.push(path_to_string(to));
        }
        if let Some((from, to)) = &commit.moved_earlier_winner {
            source_paths.push(path_to_string(from));
            source_paths.push(path_to_string(to));
        }
        source_paths.sort();
        source_paths.dedup();

        // Also capture original's fingerprint so missing-path bucket rows follow too.
        let mut transfer_prints: Vec<String> = Vec::new();
        for path in [&commit.original_path, &commit.original_in_work]
            .into_iter()
            .flatten()
        {
            if let Some(hash) = tx
                .query_row(
                    "SELECT hash FROM file_fingerprints WHERE path = ?1",
                    [path_to_string(path)],
                    |row| row.get::<_, String>(0),
                )
                .optional()
                .map_err(text)?
            {
                if hash != commit.winner_fingerprint {
                    transfer_prints.push(hash);
                }
            }
        }
        if let Some((_, _, _, fp)) = &commit.moved_original {
            if fp != &commit.winner_fingerprint && !transfer_prints.contains(fp) {
                transfer_prints.push(fp.clone());
            }
        }
        if let Some((earlier_from, _)) = &commit.moved_earlier_winner {
            if let Some(hash) = tx
                .query_row(
                    "SELECT hash FROM file_fingerprints WHERE path = ?1",
                    [path_to_string(earlier_from)],
                    |row| row.get::<_, String>(0),
                )
                .optional()
                .map_err(text)?
            {
                if hash != commit.winner_fingerprint && !transfer_prints.contains(&hash) {
                    transfer_prints.push(hash);
                }
            }
        }

        let mut removed_bucket_rows: Vec<MemberRecord> = Vec::new();
        {
            let mut stmt = tx
                .prepare(
                    "SELECT collection_id, last_path, fingerprint, added_at FROM bucket_members
                     ORDER BY collection_id, last_path",
                )
                .map_err(text)?;
            let rows = stmt
                .query_map([], |row| {
                    Ok(MemberRecord {
                        collection_id: row.get(0)?,
                        last_path: PathBuf::from(row.get::<_, String>(1)?),
                        fingerprint: row.get(2)?,
                        added_at: row.get(3)?,
                    })
                })
                .map_err(text)?;
            for row in rows {
                let row = row.map_err(text)?;
                let at_path = source_paths.contains(&path_to_string(&row.last_path));
                let by_print = row
                    .fingerprint
                    .as_ref()
                    .is_some_and(|fp| transfer_prints.contains(fp))
                    && !row.last_path.exists();
                if at_path || by_print {
                    removed_bucket_rows.push(row);
                }
            }
        }
        let mut added_bucket_rows: Vec<MemberRecord> = Vec::new();
        for row in &removed_bucket_rows {
            match added_bucket_rows
                .iter_mut()
                .find(|existing| existing.collection_id == row.collection_id)
            {
                Some(existing) => existing.added_at = existing.added_at.min(row.added_at),
                None => added_bucket_rows.push(MemberRecord {
                    collection_id: row.collection_id,
                    last_path: commit.sent_home_path.clone(),
                    fingerprint: Some(commit.winner_fingerprint.clone()),
                    added_at: row.added_at,
                }),
            }
        }
        write_member_records(&tx, &removed_bucket_rows, &added_bucket_rows).map_err(text)?;

        if let Some((from, to, _, _)) = &commit.moved_original {
            move_fingerprint_row(&tx, from, to).map_err(text)?;
        }
        if let Some((from, to)) = &commit.moved_earlier_winner {
            move_fingerprint_row(&tx, from, to).map_err(text)?;
        }

        move_fingerprint_row(&tx, &commit.winner_from, &commit.sent_home_path).map_err(text)?;

        let now = now_secs();
        let mut retired_origin_relative = None;
        let mut inserted_origin_relative = None;
        let mut previous_origin = None;
        if let Some((from, _to, relative, fp)) = &commit.moved_original {
            let folder = from.parent().unwrap_or(Path::new(""));
            previous_origin = tx
                .query_row(
                    "SELECT original_path, origin_folder, original_fingerprint, retired_at, status
                 FROM workbench_origins WHERE workbench_id = ?1 AND relative_path = ?2",
                    params![commit.workbench_id, path_to_string(relative)],
                    |row| {
                        Ok(WorkbenchOrigin {
                            workbench_id: commit.workbench_id,
                            original_path: PathBuf::from(row.get::<_, String>(0)?),
                            origin_folder: PathBuf::from(row.get::<_, String>(1)?),
                            original_fingerprint: row.get(2)?,
                            relative_path: relative.clone(),
                            retired_at: row.get(3)?,
                            status: row.get(4)?,
                        })
                    },
                )
                .optional()
                .map_err(text)?;
            tx.execute(
                "INSERT OR REPLACE INTO workbench_origins
                 (workbench_id, original_path, origin_folder, original_fingerprint, relative_path, retired_at, status)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'retired')",
                params![
                    commit.workbench_id,
                    path_to_string(from),
                    path_to_string(folder),
                    fp,
                    path_to_string(relative),
                    now
                ],
            )
            .map_err(text)?;
            inserted_origin_relative = Some(relative.clone());
        } else if let Some(orig) = &commit.original_path {
            let rel: Option<String> = tx
                .query_row(
                    "SELECT relative_path FROM workbench_origins
                     WHERE workbench_id = ?1 AND original_path = ?2 AND status = 'in_work'
                     LIMIT 1",
                    params![commit.workbench_id, path_to_string(orig)],
                    |row| row.get(0),
                )
                .optional()
                .map_err(text)?;
            if let Some(rel) = rel {
                tx.execute(
                    "UPDATE workbench_origins SET retired_at = ?3, status = 'retired'
                     WHERE workbench_id = ?1 AND relative_path = ?2",
                    params![commit.workbench_id, &rel, now],
                )
                .map_err(text)?;
                retired_origin_relative = Some(PathBuf::from(rel));
            }
        }

        // Remove any link at the destination path or the retired earlier winner.
        let mut removed_links = Vec::new();
        let mut link_paths = vec![path_to_string(&commit.sent_home_path)];
        if let Some((earlier_from, _)) = &commit.moved_earlier_winner {
            link_paths.push(path_to_string(earlier_from));
        }
        link_paths.sort();
        link_paths.dedup();
        for link_path in &link_paths {
            if let Some(existing) = tx
                .query_row(
                    "SELECT sent_home_path, winner_fingerprint, workbench_id, original_path, created_at
                     FROM workbench_links WHERE sent_home_path = ?1",
                    [link_path],
                    read_link_row,
                )
                .optional()
                .map_err(text)?
            {
                tx.execute(
                    "DELETE FROM workbench_links WHERE sent_home_path = ?1",
                    [link_path],
                )
                .map_err(text)?;
                removed_links.push(existing);
            }
        }

        let original_ref = commit
            .original_path
            .as_deref()
            .unwrap_or(&commit.winner_from);
        let added_link = StoredWorkbenchLink {
            sent_home_path: commit.sent_home_path.clone(),
            winner_fingerprint: commit.winner_fingerprint.clone(),
            workbench_id: commit.workbench_id,
            original_path: original_ref.to_path_buf(),
            created_at: now,
        };
        tx.execute(
            "INSERT INTO workbench_links
             (sent_home_path, winner_fingerprint, workbench_id, original_path, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                path_to_string(&added_link.sent_home_path),
                &added_link.winner_fingerprint,
                added_link.workbench_id,
                path_to_string(&added_link.original_path),
                added_link.created_at
            ],
        )
        .map_err(text)?;

        for from in &commit.clear_receipts {
            tx.execute(
                "DELETE FROM workbench_pending_moves WHERE from_path = ?1",
                [path_to_string(from)],
            )
            .map_err(text)?;
        }
        tx.commit().map_err(text)?;
        Ok(SendHomeDbOutcome {
            removed_bucket_rows,
            added_bucket_rows,
            removed_links,
            added_link,
            retired_origin_relative,
            inserted_origin_relative,
            previous_origin,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn undo_send_home(
        &self,
        workbench_id: i64,
        winner_to: &Path,
        winner_from: &Path,
        moved_original: Option<(&Path, &Path)>,
        moved_earlier_winner: Option<(&Path, &Path)>,
        outcome: &SendHomeDbOutcome,
        clear_receipts: &[PathBuf],
    ) -> Result<(), String> {
        let text = |error: rusqlite::Error| error.to_string();
        let mut conn = self.curation_conn().map_err(text)?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(text)?;
        write_member_records(
            &tx,
            &outcome.added_bucket_rows,
            &outcome.removed_bucket_rows,
        )
        .map_err(text)?;
        move_fingerprint_row(&tx, winner_to, winner_from).map_err(text)?;
        if let Some((from, to)) = moved_original {
            move_fingerprint_row(&tx, to, from).map_err(text)?;
        }
        if let Some((from, to)) = moved_earlier_winner {
            move_fingerprint_row(&tx, to, from).map_err(text)?;
        }
        if let Some(rel) = &outcome.inserted_origin_relative {
            tx.execute(
                "DELETE FROM workbench_origins WHERE workbench_id = ?1 AND relative_path = ?2",
                params![workbench_id, path_to_string(rel)],
            )
            .map_err(text)?;
        }
        if let Some(origin) = &outcome.previous_origin {
            tx.execute(
                "INSERT INTO workbench_origins
                 (workbench_id, original_path, origin_folder, original_fingerprint, relative_path, retired_at, status)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    origin.workbench_id, path_to_string(&origin.original_path),
                    path_to_string(&origin.origin_folder), &origin.original_fingerprint,
                    path_to_string(&origin.relative_path), origin.retired_at, &origin.status,
                ],
            ).map_err(text)?;
        }
        if let Some(rel) = &outcome.retired_origin_relative {
            tx.execute(
                "UPDATE workbench_origins SET retired_at = NULL, status = 'in_work'
                 WHERE workbench_id = ?1 AND relative_path = ?2",
                params![workbench_id, path_to_string(rel)],
            )
            .map_err(text)?;
        }
        tx.execute(
            "DELETE FROM workbench_links WHERE sent_home_path = ?1",
            [path_to_string(&outcome.added_link.sent_home_path)],
        )
        .map_err(text)?;
        for link in &outcome.removed_links {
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
            )
            .map_err(text)?;
        }
        for from in clear_receipts {
            tx.execute(
                "DELETE FROM workbench_pending_moves WHERE from_path = ?1",
                [path_to_string(from)],
            )
            .map_err(text)?;
        }
        tx.commit().map_err(text)
    }

    pub fn workbench_by_path(&self, path: &Path) -> rusqlite::Result<Option<Workbench>> {
        let conn = self.conn()?;
        if version(&conn)? < WORKBENCH_VERSION {
            return Ok(None);
        }
        conn.query_row(
            "SELECT id, path, dev, ino, birth FROM workbenches WHERE path = ?1 AND available = 1",
            [path_to_string(path)],
            |row| {
                Ok(Workbench {
                    id: row.get(0)?,
                    folder: Folder {
                        path: PathBuf::from(row.get::<_, String>(1)?),
                        dev: row.get::<_, i64>(2)? as u64,
                        ino: row.get::<_, i64>(3)? as u64,
                        birth: row.get(4)?,
                    },
                })
            },
        )
        .optional()
    }

    /// Returns all `workbench_origins` rows across the unified Edit Bench and
    /// any legacy Workbenches under `root_path`.
    pub fn workbench_origins_for_root(&self, root_path: &Path) -> rusqlite::Result<Vec<(Workbench, WorkbenchOrigin)>> {
        let conn = self.conn()?;
        if version(&conn)? < WORKBENCH_VERSION {
            return Ok(Vec::new());
        }
        let mut stmt = conn.prepare(
            "SELECT w.id, w.path, w.dev, w.ino, w.birth,
                    o.original_path, o.origin_folder, o.original_fingerprint, o.relative_path, o.retired_at, o.status
             FROM workbench_origins o
             JOIN workbenches w ON w.id = o.workbench_id
             WHERE w.root_path = ?1 AND w.available = 1
             ORDER BY o.relative_path",
        )?;
        let rows = stmt.query_map([path_to_string(root_path)], |row| {
            let wb = Workbench {
                id: row.get(0)?,
                folder: Folder {
                    path: PathBuf::from(row.get::<_, String>(1)?),
                    dev: row.get::<_, i64>(2)? as u64,
                    ino: row.get::<_, i64>(3)? as u64,
                    birth: row.get(4)?,
                },
            };
            let origin = WorkbenchOrigin {
                workbench_id: wb.id,
                original_path: PathBuf::from(row.get::<_, String>(5)?),
                origin_folder: PathBuf::from(row.get::<_, String>(6)?),
                original_fingerprint: row.get(7)?,
                relative_path: PathBuf::from(row.get::<_, String>(8)?),
                retired_at: row.get(9)?,
                status: row.get(10)?,
            };
            Ok((wb, origin))
        })?;
        rows.collect()
    }

    /// Records structural parent-pointer lineage for a derived Edit Bench file.
    /// Automatically resolves `root_original_path` by following `parent_path`'s
    /// existing lineage row if present, so chained edits always share one root.
    pub fn record_edit_lineage(
        &self,
        output_path: &Path,
        parent_path: &Path,
        fallback_root: Option<&Path>,
        workbench_id: i64,
        op_label: &str,
    ) -> rusqlite::Result<EditLineage> {
        let conn = self.conn()?;
        let root_original_path = resolve_root_on_conn(&conn, parent_path)?
            .unwrap_or_else(|| fallback_root.unwrap_or(parent_path).to_path_buf());
        let created_at = now_secs();
        conn.execute(
            "INSERT OR REPLACE INTO edit_lineage
             (output_path, parent_path, root_original_path, workbench_id, op_label, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                path_to_string(output_path),
                path_to_string(parent_path),
                path_to_string(&root_original_path),
                workbench_id,
                op_label,
                created_at,
            ],
        )?;
        Ok(EditLineage {
            output_path: output_path.to_path_buf(),
            parent_path: parent_path.to_path_buf(),
            root_original_path,
            workbench_id,
            op_label: op_label.to_string(),
            created_at,
        })
    }

    /// Assigns an external (unassigned) Edit Bench file to an existing original root.
    pub fn assign_edit_lineage(
        &self,
        output_path: &Path,
        root_original_path: &Path,
        workbench_id: i64,
    ) -> rusqlite::Result<EditLineage> {
        self.record_edit_lineage(
            output_path,
            root_original_path,
            Some(root_original_path),
            workbench_id,
            "External",
        )
    }

    pub fn edit_lineage_for_output(&self, output_path: &Path) -> rusqlite::Result<Option<EditLineage>> {
        let conn = self.conn()?;
        conn.query_row(
            "SELECT output_path, parent_path, root_original_path, workbench_id, op_label, created_at
             FROM edit_lineage WHERE output_path = ?1",
            [path_to_string(output_path)],
            read_edit_lineage_row,
        )
        .optional()
    }

    pub fn edit_lineage_for_workbench(&self, workbench_id: i64) -> rusqlite::Result<Vec<EditLineage>> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "SELECT output_path, parent_path, root_original_path, workbench_id, op_label, created_at
             FROM edit_lineage WHERE workbench_id = ?1
             ORDER BY created_at ASC, output_path ASC",
        )?;
        let rows = stmt.query_map([workbench_id], read_edit_lineage_row)?;
        rows.collect()
    }

    pub fn edit_lineage_for_root(&self, root_original_path: &Path) -> rusqlite::Result<Vec<EditLineage>> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "SELECT output_path, parent_path, root_original_path, workbench_id, op_label, created_at
             FROM edit_lineage WHERE root_original_path = ?1
             ORDER BY created_at ASC, output_path ASC",
        )?;
        let rows = stmt.query_map([path_to_string(root_original_path)], read_edit_lineage_row)?;
        rows.collect()
    }

    pub fn all_edit_lineage(&self) -> rusqlite::Result<Vec<EditLineage>> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "SELECT output_path, parent_path, root_original_path, workbench_id, op_label, created_at
             FROM edit_lineage
             ORDER BY created_at ASC, output_path ASC",
        )?;
        let rows = stmt.query_map([], read_edit_lineage_row)?;
        rows.collect()
    }

    pub fn remove_edit_lineage(&self, output_path: &Path) -> rusqlite::Result<()> {
        self.conn()?.execute(
            "DELETE FROM edit_lineage WHERE output_path = ?1",
            [path_to_string(output_path)],
        )?;
        Ok(())
    }

    /// Commits a Copy-Winner-Home operation (D65): copies bucket memberships
    /// from the original/winner to `sent_home_path` WITHOUT removing the bench's
    /// original rows or retiring the bench original, and records a link back to
    /// the Edit Bench.
    pub fn commit_copy_winner_home(
        &self,
        workbench_id: i64,
        winner_from: &Path,
        sent_home_path: &Path,
        winner_fingerprint: &str,
        original_path: Option<&Path>,
        original_in_work: Option<&Path>,
    ) -> Result<SendHomeDbOutcome, String> {
        let text = |error: rusqlite::Error| error.to_string();
        let mut conn = self.curation_conn().map_err(text)?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(text)?;
        if version(&tx).map_err(text)? < WORKBENCH_VERSION {
            return Err("Finish upgrading Workbenches before copying winners home".into());
        }

        let mut source_paths: Vec<String> = vec![path_to_string(winner_from)];
        if let Some(orig) = original_path {
            source_paths.push(path_to_string(orig));
        }
        if let Some(orig_work) = original_in_work {
            source_paths.push(path_to_string(orig_work));
        }
        source_paths.sort();
        source_paths.dedup();

        let mut added_bucket_rows: Vec<MemberRecord> = Vec::new();
        {
            let mut stmt = tx
                .prepare(
                    "SELECT collection_id, last_path, fingerprint, added_at FROM bucket_members
                     ORDER BY collection_id, last_path",
                )
                .map_err(text)?;
            let rows = stmt
                .query_map([], |row| {
                    Ok(MemberRecord {
                        collection_id: row.get(0)?,
                        last_path: PathBuf::from(row.get::<_, String>(1)?),
                        fingerprint: row.get(2)?,
                        added_at: row.get(3)?,
                    })
                })
                .map_err(text)?;
            for row in rows {
                let row = row.map_err(text)?;
                if source_paths.contains(&path_to_string(&row.last_path)) {
                    match added_bucket_rows
                        .iter_mut()
                        .find(|existing| existing.collection_id == row.collection_id)
                    {
                        Some(existing) => existing.added_at = existing.added_at.min(row.added_at),
                        None => added_bucket_rows.push(MemberRecord {
                            collection_id: row.collection_id,
                            last_path: sent_home_path.to_path_buf(),
                            fingerprint: Some(winner_fingerprint.to_string()),
                            added_at: row.added_at,
                        }),
                    }
                }
            }
        }
        write_member_records(&tx, &[], &added_bucket_rows).map_err(text)?;

        let mut removed_links = Vec::new();
        let home_str = path_to_string(sent_home_path);
        if let Some(existing) = tx
            .query_row(
                "SELECT sent_home_path, winner_fingerprint, workbench_id, original_path, created_at
                 FROM workbench_links WHERE sent_home_path = ?1",
                [&home_str],
                read_link_row,
            )
            .optional()
            .map_err(text)?
        {
            tx.execute(
                "DELETE FROM workbench_links WHERE sent_home_path = ?1",
                [&home_str],
            )
            .map_err(text)?;
            removed_links.push(existing);
        }

        let now = now_secs();
        let original_ref = original_path.unwrap_or(winner_from);
        let added_link = StoredWorkbenchLink {
            sent_home_path: sent_home_path.to_path_buf(),
            winner_fingerprint: winner_fingerprint.to_string(),
            workbench_id,
            original_path: original_ref.to_path_buf(),
            created_at: now,
        };
        tx.execute(
            "INSERT INTO workbench_links
             (sent_home_path, winner_fingerprint, workbench_id, original_path, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                path_to_string(&added_link.sent_home_path),
                &added_link.winner_fingerprint,
                added_link.workbench_id,
                path_to_string(&added_link.original_path),
                added_link.created_at
            ],
        )
        .map_err(text)?;
        tx.commit().map_err(text)?;
        Ok(SendHomeDbOutcome {
            removed_bucket_rows: Vec::new(),
            added_bucket_rows,
            removed_links,
            added_link,
            retired_origin_relative: None,
            inserted_origin_relative: None,
            previous_origin: None,
        })
    }

    pub fn undo_copy_winner_home(&self, outcome: &SendHomeDbOutcome) -> Result<(), String> {
        let text = |error: rusqlite::Error| error.to_string();
        let mut conn = self.curation_conn().map_err(text)?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(text)?;
        write_member_records(&tx, &outcome.added_bucket_rows, &[]).map_err(text)?;
        tx.execute(
            "DELETE FROM workbench_links WHERE sent_home_path = ?1",
            [path_to_string(&outcome.added_link.sent_home_path)],
        )
        .map_err(text)?;
        for link in &outcome.removed_links {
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
            )
            .map_err(text)?;
        }
        tx.commit().map_err(text)
    }
}

fn read_edit_lineage_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<EditLineage> {
    Ok(EditLineage {
        output_path: PathBuf::from(row.get::<_, String>(0)?),
        parent_path: PathBuf::from(row.get::<_, String>(1)?),
        root_original_path: PathBuf::from(row.get::<_, String>(2)?),
        workbench_id: row.get(3)?,
        op_label: row.get(4)?,
        created_at: row.get(5)?,
    })
}

fn resolve_root_on_conn(conn: &Connection, path: &Path) -> rusqlite::Result<Option<PathBuf>> {
    conn.query_row(
        "SELECT root_original_path FROM edit_lineage WHERE output_path = ?1",
        [path_to_string(path)],
        |row| row.get::<_, String>(0).map(PathBuf::from),
    )
    .optional()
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

fn read_link_info_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<WorkbenchLinkInfo> {
    let link = read_link_row(row)?;
    let workbench = Workbench {
        id: link.workbench_id,
        folder: Folder {
            path: PathBuf::from(row.get::<_, String>(5)?),
            dev: row.get::<_, i64>(6)? as u64,
            ino: row.get::<_, i64>(7)? as u64,
            birth: row.get(8)?,
        },
    };
    let available = row.get::<_, i64>(9)? != 0;
    Ok(WorkbenchLinkInfo {
        link,
        workbench,
        available,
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

fn upsert(conn: &Connection, root: &Path, folder: &Folder) -> rusqlite::Result<i64> {
    let path = path_to_string(&folder.path);
    let root = path_to_string(root);
    let name = folder
        .path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    conn.execute(
        "UPDATE workbenches SET available = 0, updated_at = ?2
         WHERE path = ?1 AND available = 1 AND (dev, ino, birth) != (?3, ?4, ?5)",
        params![
            path,
            now_secs(),
            folder.dev as i64,
            folder.ino as i64,
            folder.birth
        ],
    )?;
    conn.query_row(
        "INSERT INTO workbenches (name, path, dev, ino, birth, root_path, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)
         ON CONFLICT(dev, ino, birth) DO UPDATE SET
           name = excluded.name, path = excluded.path, available = 1,
           root_path = excluded.root_path, updated_at = CASE
             WHEN workbenches.path != excluded.path OR workbenches.available = 0
                OR workbenches.root_path != excluded.root_path THEN excluded.updated_at
             ELSE workbenches.updated_at END
         RETURNING id",
        params![
            name,
            path,
            folder.dev as i64,
            folder.ino as i64,
            folder.birth,
            root,
            now_secs()
        ],
        |row| row.get(0),
    )
}

#[cfg(test)]
impl LibraryIndex {
    pub(crate) fn workbench_test_origins(&self, id: i64) -> Vec<PathBuf> {
        let conn = self.conn().unwrap();
        let mut stmt = conn.prepare(
            "SELECT origin_folder FROM workbench_origins WHERE workbench_id = ?1 ORDER BY origin_folder",
        ).unwrap();
        stmt.query_map([id], |row| row.get::<_, String>(0).map(PathBuf::from))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    pub(crate) fn workbench_test_fail_commit(&self) {
        self.conn()
            .unwrap()
            .execute_batch(
                "CREATE TABLE fail_commit (
                 workbench_id INTEGER REFERENCES workbenches(id) DEFERRABLE INITIALLY DEFERRED
             );
             CREATE TRIGGER fail_workbench_commit AFTER INSERT ON workbench_origins
             BEGIN INSERT INTO fail_commit VALUES (-1); END;",
            )
            .unwrap();
    }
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
