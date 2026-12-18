//! File identity in the library index: cached content fingerprints and
//! bucket membership (`ROADMAP.md` Phase 4).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rusqlite::{params, params_from_iter, Connection, OptionalExtension};

use super::{now_secs, path_to_string, LibraryIndex};

const MIGRATED_KEY: &str = "bucket_membership_migrated_at";

/// Whether bucket membership has moved from tags to `bucket_members`.
pub(super) fn membership_migrated(conn: &Connection) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM schema_meta WHERE key = ?1)",
        params![MIGRATED_KEY],
        |row| row.get(0),
    )
}

/// One stored bucket member.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemberRow {
    pub collection_id: i64,
    pub last_path: PathBuf,
    pub fingerprint: Option<String>,
}

/// One stored bucket member with the time it was added, kept whole so
/// Replace with upgrade (D49) can put it back exactly.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemberRecord {
    pub collection_id: i64,
    pub last_path: PathBuf,
    pub fingerprint: Option<String>,
    pub added_at: i64,
}

/// What `replace_identity` changed in SQLite so `undo_replace_identity` can
/// put bucket rows and Workbench links back exactly.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplaceIdentity {
    pub removed_rows: Vec<MemberRecord>,
    pub added_rows: Vec<MemberRecord>,
    pub removed_links: Vec<super::StoredWorkbenchLink>,
    pub added_link: Option<super::StoredWorkbenchLink>,
}

/// Files cached with a fingerprint: `hash → [(path, size, mtime_ns)]`.
pub type FilesByFingerprint = HashMap<String, Vec<(PathBuf, u64, i64)>>;

fn placeholders(n: usize) -> String {
    std::iter::repeat_n("?", n).collect::<Vec<_>>().join(",")
}

/// Adds `(path, fingerprint)` members to bucket `id` inside `tx`; returns
/// how many were new. A known fingerprint fills in one that was missing.
fn insert_members(
    tx: &rusqlite::Transaction<'_>,
    id: i64,
    members: &[(PathBuf, Option<String>)],
) -> rusqlite::Result<usize> {
    let mut insert = tx.prepare(
        "INSERT OR IGNORE INTO bucket_members (collection_id, last_path, fingerprint, added_at)
         VALUES (?1, ?2, ?3, ?4)",
    )?;
    let mut fill = tx.prepare(
        "UPDATE bucket_members SET fingerprint = ?3
         WHERE collection_id = ?1 AND last_path = ?2 AND fingerprint IS NULL",
    )?;
    let now = now_secs();
    let mut added = 0;
    for (path, fingerprint) in members {
        let path = path_to_string(path);
        added += insert.execute(params![id, path, fingerprint, now])?;
        if fingerprint.is_some() {
            fill.execute(params![id, path, fingerprint])?;
        }
    }
    Ok(added)
}

/// Deletes the `remove` rows and inserts the `add` rows, exactly.
pub(super) fn write_member_records(
    tx: &rusqlite::Transaction<'_>,
    remove: &[MemberRecord],
    add: &[MemberRecord],
) -> rusqlite::Result<()> {
    for row in remove {
        tx.execute(
            "DELETE FROM bucket_members WHERE collection_id = ?1 AND last_path = ?2",
            params![row.collection_id, path_to_string(&row.last_path)],
        )?;
    }
    for row in add {
        tx.execute(
            "INSERT OR REPLACE INTO bucket_members (collection_id, last_path, fingerprint, added_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![
                row.collection_id,
                path_to_string(&row.last_path),
                row.fingerprint,
                row.added_at
            ],
        )?;
    }
    Ok(())
}

/// Moves a cached fingerprint from `from` to `to`, replacing any at `to`.
pub(super) fn move_fingerprint_row(
    tx: &rusqlite::Transaction<'_>,
    from: &Path,
    to: &Path,
) -> rusqlite::Result<()> {
    if from == to {
        return Ok(());
    }
    tx.execute(
        "DELETE FROM file_fingerprints WHERE path = ?1",
        params![path_to_string(to)],
    )?;
    tx.execute(
        "UPDATE file_fingerprints SET path = ?2 WHERE path = ?1",
        params![path_to_string(from), path_to_string(to)],
    )?;
    Ok(())
}

impl LibraryIndex {
    /// A picture on a bench edited in place by another program stays there:
    /// its new fingerprint goes on the cache and its member rows, so the next
    /// re-link does not hand its place to a copy of the old bytes.
    pub fn record_edit(
        &self,
        path: &Path,
        size: u64,
        mtime_ns: i64,
        hash: &str,
    ) -> rusqlite::Result<()> {
        self.store_fingerprints(&[(path.to_path_buf(), size, mtime_ns, hash.to_string())])?;
        self.curation_conn()?.execute(
            "UPDATE bucket_members SET fingerprint = ?2 WHERE last_path = ?1",
            params![path_to_string(path), hash],
        )?;
        Ok(())
    }

    /// A missing file's bucket paths still reserve its name, just like tags.
    pub fn retains_bucket_path(&self, path: &Path) -> rusqlite::Result<bool> {
        self.conn()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM bucket_members WHERE last_path = ?1)",
            params![path_to_string(path)],
            |row| row.get(0),
        )
    }

    /// Explicit file move/rename: carry bucket paths, cached identity and
    /// legacy tags together. Serialize with re-link writes and roll back a
    /// failed operation rather than leaving the old path attached to a new file.
    pub fn relocate_file(
        &self,
        from: &Path,
        to: &Path,
        tags: &crate::tags::TagDatabase,
    ) -> Result<(), String> {
        self.relocate_file_with(
            from,
            to,
            tags,
            |_| Ok(()),
            || crate::file_ops::rename_no_replace(from, to).map_err(|e| e.to_string()),
            || crate::file_ops::rename_no_replace(to, from).map_err(|e| e.to_string()),
        )
    }

    pub(crate) fn relocate_file_with(
        &self,
        from: &Path,
        to: &Path,
        tags: &crate::tags::TagDatabase,
        prepare: impl FnOnce(&rusqlite::Transaction<'_>) -> rusqlite::Result<()>,
        move_file: impl FnOnce() -> Result<(), String>,
        restore_file: impl FnOnce() -> Result<(), String>,
    ) -> Result<(), String> {
        if from == to {
            return Ok(());
        }
        let mut conn = self.curation_conn().map_err(|e| e.to_string())?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| e.to_string())?;
        if !membership_migrated(&tx).map_err(|e| e.to_string())? {
            return Err("Wait until benches have been upgraded before moving files".into());
        }
        let retained: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM bucket_members WHERE last_path = ?1)",
                params![path_to_string(to)],
                |row| row.get(0),
            )
            .map_err(|e| e.to_string())?;
        if retained || !tags.tags_for_path_checked(to)?.is_empty() {
            return Err(format!(
                "Sharpr still keeps benches or tags for {}; choose another name",
                to.display()
            ));
        }
        // Prepare database changes first, so SQL errors leave the file alone.
        tx.execute(
            "UPDATE bucket_members SET last_path = ?2 WHERE last_path = ?1",
            params![path_to_string(from), path_to_string(to)],
        )
        .map_err(|e| e.to_string())?;
        tx.execute(
            "DELETE FROM file_fingerprints WHERE path = ?1",
            params![path_to_string(to)],
        )
        .map_err(|e| e.to_string())?;
        tx.execute(
            "UPDATE file_fingerprints SET path = ?2 WHERE path = ?1",
            params![path_to_string(from), path_to_string(to)],
        )
        .map_err(|e| e.to_string())?;
        super::workbench::relocate_link_in_tx(&tx, from, to).map_err(|e| e.to_string())?;
        super::workbench::rename_edit_lineage_in_tx(&tx, from, to).map_err(|e| e.to_string())?;
        super::bench_board::move_layout_rows(&tx, from, to).map_err(|e| e.to_string())?;
        prepare(&tx).map_err(|e| e.to_string())?;
        move_file()?;
        if let Err(error) = tags.rename_path(from, to) {
            return match restore_file() {
                Ok(()) => Err(format!("File left unchanged: {error}")),
                Err(restore) => Err(format!("File moved to {}, but tags failed: {error}; restoring its old name also failed: {restore}", to.display())),
            };
        }
        if let Err(error) = tx.commit() {
            let restored = restore_file().and_then(|()| tags.rename_path(to, from));
            return Err(match restored {
                Ok(()) => format!("File left unchanged: could not save bench paths: {error}"),
                Err(restore) => format!("Could not save bench paths for {}: {error}; restoring the file and tags failed: {restore}", to.display()),
            });
        }
        Ok(())
    }

    /// Replace with upgrade (D49), once the files are in place: the bucket
    /// membership of `original` (and of the other copies in `also`, and of
    /// the new file itself at `new_from`) moves to the new file at
    /// `placed`, as one row per bucket carrying `new_fingerprint`; members
    /// kept only by an original's fingerprint, at a path that no longer
    /// exists, move too. The new file's cached fingerprint follows it to
    /// `placed`. One transaction; returns the rows removed and added, for
    /// `undo_replace_identity`.
    pub fn replace_identity(
        &self,
        original: &Path,
        also: &[PathBuf],
        new_from: &Path,
        placed: &Path,
        new_fingerprint: Option<&str>,
    ) -> Result<ReplaceIdentity, String> {
        let text = |e: rusqlite::Error| e.to_string();
        let mut conn = self.curation_conn().map_err(text)?;
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(text)?;
        if !membership_migrated(&tx).map_err(text)? {
            return Err("Wait until benches have been upgraded before replacing files".into());
        }
        let mut paths: Vec<String> = std::iter::once(original)
            .chain(also.iter().map(PathBuf::as_path))
            .chain([new_from, placed])
            .map(path_to_string)
            .collect();
        paths.sort();
        paths.dedup();
        let mut old_prints: Vec<String> = Vec::new();
        for path in std::iter::once(original).chain(also.iter().map(PathBuf::as_path)) {
            if let Some(hash) = tx
                .query_row(
                    "SELECT hash FROM file_fingerprints WHERE path = ?1",
                    params![path_to_string(path)],
                    |row| row.get::<_, String>(0),
                )
                .optional()
                .map_err(text)?
            {
                if Some(hash.as_str()) != new_fingerprint {
                    old_prints.push(hash);
                }
            }
        }
        let mut removed: Vec<MemberRecord> = Vec::new();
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
                let at_path = paths.contains(&path_to_string(&row.last_path));
                let by_print = row
                    .fingerprint
                    .as_ref()
                    .is_some_and(|f| old_prints.contains(f))
                    && !row.last_path.exists();
                if at_path || by_print {
                    removed.push(row);
                }
            }
        }
        let mut added: Vec<MemberRecord> = Vec::new();
        for row in &removed {
            match added
                .iter_mut()
                .find(|a| a.collection_id == row.collection_id)
            {
                Some(existing) => existing.added_at = existing.added_at.min(row.added_at),
                None => added.push(MemberRecord {
                    collection_id: row.collection_id,
                    last_path: placed.to_path_buf(),
                    fingerprint: new_fingerprint.map(String::from),
                    added_at: row.added_at,
                }),
            }
        }
        write_member_records(&tx, &removed, &added).map_err(text)?;
        move_fingerprint_row(&tx, new_from, placed).map_err(text)?;
        let (removed_links, added_link) =
            super::workbench::replace_links_in_tx(&tx, original, also, placed, new_fingerprint)
                .map_err(text)?;
        tx.commit().map_err(text)?;
        Ok(ReplaceIdentity {
            removed_rows: removed,
            added_rows: added,
            removed_links,
            added_link,
        })
    }

    /// Tells the index that the picture at `path` went from content `from` to
    /// `to` by an edit. Buckets show every copy of a member's content, so an
    /// edit to one of several identical files must not make the picture, or
    /// its untouched copies, leave a bucket. Safe to repeat.
    pub fn record_picture_edit(&self, path: &Path, from: &str, to: &str) -> rusqlite::Result<()> {
        let twins: Vec<PathBuf> = self
            .files_with_fingerprints(&[from.to_string()])?
            .remove(from)
            .unwrap_or_default()
            .into_iter()
            .filter(|(twin, size, modified)| {
                // A cached fingerprint counts only while the file is unchanged,
                // or can't be looked at because its drive isn't there.
                twin != path
                    && match std::fs::metadata(twin) {
                        Ok(m) => crate::fingerprint::file_stamp(&m) == (*size, *modified),
                        Err(_) => !crate::file_ops::is_gone(twin),
                    }
            })
            .map(|(twin, _, _)| twin)
            .collect();
        let mut conn = self.curation_conn()?;
        let tx = conn.transaction()?;
        let rows: Vec<MemberRecord> = tx
            .prepare(
                "SELECT collection_id, last_path, fingerprint, added_at FROM bucket_members
                 WHERE last_path = ?1 OR fingerprint = ?2",
            )?
            .query_map(params![path_to_string(path), from], |row| {
                Ok(MemberRecord {
                    collection_id: row.get(0)?,
                    last_path: PathBuf::from(row.get::<_, String>(1)?),
                    fingerprint: row.get(2)?,
                    added_at: row.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        let mut insert = tx.prepare(
            "INSERT OR IGNORE INTO bucket_members (collection_id, last_path, fingerprint, added_at)
             VALUES (?1, ?2, ?3, ?4)",
        )?;
        for row in &rows {
            let mut keep = |path: &Path, fingerprint: &str| {
                insert.execute(params![
                    row.collection_id,
                    path_to_string(path),
                    fingerprint,
                    row.added_at
                ])
            };
            if row.last_path == path {
                if row.fingerprint.as_deref() == Some(from) {
                    for twin in &twins {
                        keep(twin, from)?;
                    }
                }
            } else {
                keep(path, to)?;
                // The member was this picture under an earlier name. One on a
                // drive that isn't there stays a member.
                if crate::file_ops::is_gone(&row.last_path) && twins.is_empty() {
                    tx.execute(
                        "DELETE FROM bucket_members WHERE collection_id = ?1 AND last_path = ?2",
                        params![row.collection_id, path_to_string(&row.last_path)],
                    )?;
                }
            }
        }
        drop(insert);
        tx.execute(
            "UPDATE bucket_members SET fingerprint = ?2 WHERE last_path = ?1",
            params![path_to_string(path), to],
        )?;
        tx.commit()
    }

    /// Undoes `replace_identity`: the rows it added go, the rows it removed
    /// come back as they were, any workbench links are restored, and the new
    /// file's cached fingerprint follows it back from `placed` to `new_from`.
    pub fn undo_replace_identity(
        &self,
        placed: &Path,
        new_from: &Path,
        removed: &[MemberRecord],
        added: &[MemberRecord],
        removed_links: &[super::StoredWorkbenchLink],
        added_link: Option<&super::StoredWorkbenchLink>,
    ) -> rusqlite::Result<()> {
        let mut conn = self.curation_conn()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        write_member_records(&tx, added, removed)?;
        move_fingerprint_row(&tx, placed, new_from)?;
        super::workbench::undo_replace_links_in_tx(&tx, removed_links, added_link)?;
        tx.commit()
    }

    /// Stores the real-detail estimate (D48) for `fingerprint`.
    pub fn store_detail(
        &self,
        fingerprint: &str,
        stored: &crate::detail::Stored,
    ) -> rusqlite::Result<()> {
        let (detail_width, detail_height) = stored.detail.unzip();
        self.conn()?.execute(
            "INSERT OR REPLACE INTO image_detail
             (fingerprint, version, status, width, height, detail_width, detail_height, measured_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                fingerprint,
                crate::detail::VERSION,
                stored.status.key(),
                stored.size.0,
                stored.size.1,
                detail_width,
                detail_height,
                now_secs()
            ],
        )?;
        Ok(())
    }

    /// Every real-detail estimate made by this version of the method, by
    /// fingerprint.
    pub fn details(&self) -> rusqlite::Result<HashMap<String, crate::detail::Stored>> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "SELECT fingerprint, status, width, height, detail_width, detail_height
             FROM image_detail WHERE version = ?1",
        )?;
        let rows = stmt.query_map(params![crate::detail::VERSION], |row| {
            let detail = match (row.get::<_, Option<u32>>(4)?, row.get::<_, Option<u32>>(5)?) {
                (Some(w), Some(h)) => Some((w, h)),
                _ => None,
            };
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                (row.get::<_, u32>(2)?, row.get::<_, u32>(3)?),
                detail,
            ))
        })?;
        let mut out = HashMap::new();
        for row in rows {
            let (fingerprint, status, size, detail) = row?;
            if let Some(status) = crate::detail::Status::from_key(&status) {
                out.insert(
                    fingerprint,
                    crate::detail::Stored {
                        status,
                        size,
                        detail,
                    },
                );
            }
        }
        Ok(out)
    }

    /// Stores the bars/borders + OKLab brightness measurement (D63) for `fingerprint`.
    pub fn store_look(
        &self,
        fingerprint: &str,
        look: &crate::look_metrics::ImageLook,
    ) -> rusqlite::Result<()> {
        self.conn()?.execute(
            "INSERT OR REPLACE INTO image_look
             (fingerprint, version, border_top, border_bottom, border_left, border_right,
              brightness_mean, brightness_p10, brightness_p90, measured_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                fingerprint,
                crate::look_metrics::VERSION,
                look.border_top,
                look.border_bottom,
                look.border_left,
                look.border_right,
                look.brightness_mean,
                look.brightness_p10,
                look.brightness_p90,
                now_secs()
            ],
        )?;
        Ok(())
    }

    /// Every `image_look` measurement for the current version, keyed by fingerprint.
    pub fn looks(&self) -> rusqlite::Result<HashMap<String, crate::look_metrics::ImageLook>> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "SELECT fingerprint, border_top, border_bottom, border_left, border_right,
                    brightness_mean, brightness_p10, brightness_p90
             FROM image_look WHERE version = ?1",
        )?;
        let rows = stmt.query_map(params![crate::look_metrics::VERSION], |row| {
            Ok((
                row.get::<_, String>(0)?,
                crate::look_metrics::ImageLook {
                    border_top: row.get::<_, f64>(1)? as f32,
                    border_bottom: row.get::<_, f64>(2)? as f32,
                    border_left: row.get::<_, f64>(3)? as f32,
                    border_right: row.get::<_, f64>(4)? as f32,
                    brightness_mean: row.get::<_, f64>(5)? as f32,
                    brightness_p10: row.get::<_, f64>(6)? as f32,
                    brightness_p90: row.get::<_, f64>(7)? as f32,
                },
            ))
        })?;
        let mut out = HashMap::new();
        for row in rows {
            let (fp, look) = row?;
            out.insert(fp, look);
        }
        Ok(out)
    }

    /// Each cached file's real-detail short side (D48), by path, where its
    /// fingerprint is measured. Paths whose file changed since keep their old
    /// value until the next fingerprint pass, as for every cached value.
    pub fn detail_short_sides(&self) -> rusqlite::Result<HashMap<String, u32>> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "SELECT f.path, MIN(d.detail_width, d.detail_height)
             FROM file_fingerprints f JOIN image_detail d ON d.fingerprint = f.hash
             WHERE d.version = ?1 AND d.detail_width IS NOT NULL",
        )?;
        let rows = stmt.query_map(params![crate::detail::VERSION], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, u32>(1)?))
        })?;
        rows.collect()
    }

    /// Cached OKLab brightness sort keys (`0..=10_000`) by file path for folder
    /// opening when `SortField::Brightness` is active (D63).
    pub fn brightness_sort_keys(&self) -> rusqlite::Result<HashMap<String, u32>> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "SELECT f.path, CAST(ROUND(MIN(1.0, MAX(0.0, l.brightness_mean)) * 10000.0) AS INTEGER)
             FROM file_fingerprints f JOIN image_look l ON l.fingerprint = f.hash
             WHERE l.version = ?1",
        )?;
        let rows = stmt.query_map(params![crate::look_metrics::VERSION], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, u32>(1)?))
        })?;
        rows.collect()
    }

    /// The real-detail estimate for one fingerprint, if measured.
    pub fn detail_of(&self, fingerprint: &str) -> rusqlite::Result<Option<crate::detail::Stored>> {
        let row = self
            .conn()?
            .query_row(
                "SELECT status, width, height, detail_width, detail_height
                 FROM image_detail WHERE fingerprint = ?1 AND version = ?2",
                params![fingerprint, crate::detail::VERSION],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        (row.get::<_, u32>(1)?, row.get::<_, u32>(2)?),
                        row.get::<_, Option<u32>>(3)?
                            .zip(row.get::<_, Option<u32>>(4)?),
                    ))
                },
            )
            .optional()?;
        Ok(row.and_then(|(status, size, detail)| {
            Some(crate::detail::Stored {
                status: crate::detail::Status::from_key(&status)?,
                size,
                detail,
            })
        }))
    }

    /// Every image size the index has read, by path. Some older rows may be
    /// unrotated, so use them only where orientation doesn't matter.
    pub fn stored_dimensions(&self) -> rusqlite::Result<HashMap<String, (u32, u32)>> {
        let conn = self.conn()?;
        let mut stmt =
            conn.prepare("SELECT path, width, height FROM images WHERE width > 0 AND height > 0")?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, (row.get(1)?, row.get(2)?))))?;
        rows.collect()
    }

    /// Whether the one-time notice `key` was shown (kept in `schema_meta`).
    pub fn notice_shown(&self, key: &str) -> rusqlite::Result<bool> {
        self.conn()?.query_row(
            "SELECT EXISTS(SELECT 1 FROM schema_meta WHERE key = ?1)",
            params![key],
            |row| row.get(0),
        )
    }

    pub fn mark_notice_shown(&self, key: &str) -> rusqlite::Result<()> {
        self.conn()?.execute(
            "INSERT OR IGNORE INTO schema_meta (key, value) VALUES (?1, ?2)",
            params![key, now_secs().to_string()],
        )?;
        Ok(())
    }

    /// Every cached fingerprint as `path → (size, mtime_ns, hash)`.
    pub fn cached_fingerprints(&self) -> rusqlite::Result<HashMap<String, (u64, i64, String)>> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare("SELECT path, size, mtime_ns, hash FROM file_fingerprints")?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                (row.get::<_, i64>(1)? as u64, row.get(2)?, row.get(3)?),
            ))
        })?;
        rows.collect()
    }

    /// Stores `(path, size, mtime_ns, hash)` fingerprints in one transaction.
    pub fn store_fingerprints(&self, rows: &[(PathBuf, u64, i64, String)]) -> rusqlite::Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        let mut conn = self.conn()?;
        let tx = conn.transaction()?;
        {
            let mut stmt = tx.prepare_cached(
                "INSERT INTO file_fingerprints (path, size, mtime_ns, hash, hashed_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(path) DO UPDATE SET size = ?2, mtime_ns = ?3, hash = ?4, hashed_at = ?5",
            )?;
            let now = now_secs();
            for (path, size, mtime, hash) in rows {
                stmt.execute(params![
                    path_to_string(path),
                    *size as i64,
                    mtime,
                    hash,
                    now
                ])?;
            }
        }
        tx.commit()
    }

    /// Whether bucket membership has been migrated from tags.
    pub fn is_membership_migrated(&self) -> rusqlite::Result<bool> {
        let conn = self.conn()?;
        membership_migrated(&conn)
    }

    /// Moves bucket membership out of tags in one transaction: `members`
    /// holds each bucket's stored members, `fingerprints` what is known of
    /// them. Fails, writing nothing, unless every bucket ends up with exactly
    /// as many members as it had; then stamps schema version 2.
    pub fn migrate_bucket_membership(
        &self,
        members: &[(i64, Vec<PathBuf>)],
        fingerprints: &HashMap<PathBuf, String>,
    ) -> Result<(), String> {
        let mut conn = self.conn().map_err(|e| e.to_string())?;
        if membership_migrated(&conn).map_err(|e| e.to_string())? {
            return Ok(());
        }
        let tx = conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .map_err(|e| e.to_string())?;
        let now = now_secs();
        {
            let mut insert = tx
                .prepare(
                    "INSERT OR IGNORE INTO bucket_members (collection_id, last_path, fingerprint, added_at)
                     VALUES (?1, ?2, ?3, ?4)",
                )
                .map_err(|e| e.to_string())?;
            let mut count = tx
                .prepare("SELECT COUNT(*) FROM bucket_members WHERE collection_id = ?1")
                .map_err(|e| e.to_string())?;
            for (id, paths) in members {
                for path in paths {
                    insert
                        .execute(params![
                            id,
                            path_to_string(path),
                            fingerprints.get(path),
                            now
                        ])
                        .map_err(|e| e.to_string())?;
                }
                let expected = paths.iter().collect::<std::collections::HashSet<_>>().len();
                let stored: i64 = count
                    .query_row(params![id], |row| row.get(0))
                    .map_err(|e| e.to_string())?;
                if stored as usize != expected {
                    return Err(format!(
                        "bench {id} would have {stored} members instead of {expected}"
                    ));
                }
            }
        }
        tx.execute(
            "INSERT INTO schema_meta (key, value) VALUES (?1, ?2)",
            params![MIGRATED_KEY, now.to_string()],
        )
        .map_err(|e| e.to_string())?;
        crate::db_version::stamp(&tx, super::BUCKET_MEMBERSHIP_VERSION)
            .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())
    }

    /// Stored members of the buckets `ids`.
    pub fn bucket_members(&self, ids: &[i64]) -> rusqlite::Result<Vec<MemberRow>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let conn = self.conn()?;
        let mut stmt = conn.prepare(&format!(
            "SELECT collection_id, last_path, fingerprint FROM bucket_members
             WHERE collection_id IN ({}) ORDER BY last_path",
            placeholders(ids.len())
        ))?;
        let rows = stmt.query_map(params_from_iter(ids), |row| {
            Ok(MemberRow {
                collection_id: row.get(0)?,
                last_path: PathBuf::from(row.get::<_, String>(1)?),
                fingerprint: row.get(2)?,
            })
        })?;
        rows.collect()
    }

    /// Adds `(path, fingerprint)` members to bucket `id`; returns how many
    /// were new. A known fingerprint fills in one that was missing.
    pub fn add_bucket_members(
        &self,
        id: i64,
        members: &[(PathBuf, Option<String>)],
    ) -> rusqlite::Result<usize> {
        let mut conn = self.curation_conn()?;
        let tx = conn.transaction()?;
        let added = insert_members(&tx, id, members)?;
        tx.commit()?;
        Ok(added)
    }

    /// Creates a root bucket named `name` with `members` in one
    /// transaction: on any failure, or a crash, neither exists.
    pub fn create_bucket_with_members(
        &self,
        library_id: &str,
        name: &str,
        members: &[(PathBuf, Option<String>)],
    ) -> Result<super::Collection, String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("A bench needs a name".into());
        }
        let mut conn = self.curation_conn().map_err(|e| e.to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        let primary_tag = super::normalize_collection_tag(name);
        let taken: Option<String> = tx
            .query_row(
                "SELECT name FROM collections WHERE primary_tag = ?1 LIMIT 1",
                params![primary_tag],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        if let Some(existing) = taken {
            return Err(format!("A bench named “{existing}” already exists"));
        }
        let mut bucket = super::insert_collection(&tx, library_id, None, name, &[], None, None)
            .map_err(|e| e.to_string())?;
        insert_members(&tx, bucket.id, members).map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        bucket.item_count = members.len();
        Ok(bucket)
    }

    /// Removes from the buckets `ids` every member stored at one of `paths`
    /// or carrying one of `fingerprints`; returns how many rows went.
    pub fn remove_bucket_members(
        &self,
        ids: &[i64],
        paths: &[PathBuf],
        fingerprints: &[String],
    ) -> rusqlite::Result<usize> {
        if ids.is_empty() {
            return Ok(0);
        }
        let mut conn = self.curation_conn()?;
        let tx = conn.transaction()?;
        let mut removed = 0;
        {
            let ids_sql = placeholders(ids.len());
            let mut by_path = tx.prepare(&format!(
                "DELETE FROM bucket_members WHERE last_path = ? AND collection_id IN ({ids_sql})"
            ))?;
            let mut by_fingerprint = tx.prepare(&format!(
                "DELETE FROM bucket_members WHERE fingerprint = ? AND collection_id IN ({ids_sql})"
            ))?;
            for path in paths {
                let mut args: Vec<rusqlite::types::Value> = vec![path_to_string(path).into()];
                args.extend(ids.iter().map(|id| (*id).into()));
                removed += by_path.execute(params_from_iter(args))?;
            }
            for fingerprint in fingerprints {
                let mut args: Vec<rusqlite::types::Value> = vec![fingerprint.clone().into()];
                args.extend(ids.iter().map(|id| (*id).into()));
                removed += by_fingerprint.execute(params_from_iter(args))?;
            }
        }
        tx.commit()?;
        Ok(removed)
    }

    /// Every stored bucket member, in every library.
    pub fn all_bucket_members(&self) -> rusqlite::Result<Vec<MemberRow>> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "SELECT collection_id, last_path, fingerprint FROM bucket_members ORDER BY last_path",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(MemberRow {
                collection_id: row.get(0)?,
                last_path: PathBuf::from(row.get::<_, String>(1)?),
                fingerprint: row.get(2)?,
            })
        })?;
        rows.collect()
    }

    /// Deletes the given `(bucket, last_path)` member rows in one transaction.
    pub fn remove_members_checked(
        &self,
        rows: &[(i64, PathBuf)],
        current: &dyn Fn() -> bool,
    ) -> rusqlite::Result<usize> {
        let mut conn = self.curation_conn()?;
        let tx = conn.transaction()?;
        if !current() {
            return Ok(0);
        }
        let mut removed = 0;
        {
            let mut delete = tx.prepare(
                "DELETE FROM bucket_members WHERE collection_id = ?1 AND last_path = ?2",
            )?;
            for (id, path) in rows {
                removed += delete.execute(params![id, path_to_string(path)])?;
            }
        }
        if !current() {
            return Ok(0);
        }
        tx.commit()?;
        Ok(removed)
    }

    pub fn apply_bucket_relinks(
        &self,
        fingerprints: &[(i64, PathBuf, String)],
        moves: &[(i64, PathBuf, PathBuf)],
        current: &dyn Fn() -> bool,
    ) -> rusqlite::Result<bool> {
        let mut conn = self.curation_conn()?;
        let tx = conn.transaction()?;
        if !current() {
            return Ok(false);
        }
        for (id, path, fingerprint) in fingerprints {
            tx.execute(
                "UPDATE bucket_members SET fingerprint = ?3 WHERE collection_id = ?1 AND last_path = ?2",
                params![id, path_to_string(path), fingerprint],
            )?;
        }
        for (id, from, to) in moves {
            let moved = tx.execute(
                "UPDATE OR IGNORE bucket_members SET last_path = ?3 WHERE collection_id = ?1 AND last_path = ?2",
                params![id, path_to_string(from), path_to_string(to)],
            )?;
            if moved == 0 {
                tx.execute(
                    "DELETE FROM bucket_members WHERE collection_id = ?1 AND last_path = ?2
                     AND EXISTS (SELECT 1 FROM bucket_members WHERE collection_id = ?1 AND last_path = ?3)",
                    params![id, path_to_string(from), path_to_string(to)],
                )?;
            }
        }
        if !current() {
            return Ok(false);
        }
        tx.commit()?;
        Ok(true)
    }

    /// Cached files with each of `hashes`: `hash → [(path, size, mtime_ns)]`.
    /// Callers check that a file still matches before trusting it.
    pub fn files_with_fingerprints(
        &self,
        hashes: &[String],
    ) -> rusqlite::Result<FilesByFingerprint> {
        let mut found = FilesByFingerprint::new();
        let conn = self.conn()?;
        for chunk in hashes.chunks(500) {
            let mut stmt = conn.prepare(&format!(
                "SELECT hash, path, size, mtime_ns FROM file_fingerprints WHERE hash IN ({})",
                placeholders(chunk.len())
            ))?;
            let rows = stmt.query_map(params_from_iter(chunk), |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    (
                        PathBuf::from(row.get::<_, String>(1)?),
                        row.get::<_, i64>(2)? as u64,
                        row.get::<_, i64>(3)?,
                    ),
                ))
            })?;
            for row in rows {
                let (hash, file) = row?;
                found.entry(hash).or_default().push(file);
            }
        }
        Ok(found)
    }

    /// Copies the whole index to `dest` (which must not exist), for a
    /// backup before a migration.
    pub fn backup_to(&self, dest: &Path) -> Result<(), String> {
        if dest.exists() {
            return Err(format!("{} already exists", dest.display()));
        }
        self.conn()
            .map_err(|e| e.to_string())?
            .execute("VACUUM INTO ?1", params![path_to_string(dest)])
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// The cached fingerprint of `path`, if it is still fresh for a file of
    /// `size` bytes modified at `mtime_ns`.
    pub fn fresh_fingerprint(
        &self,
        path: &Path,
        size: u64,
        mtime_ns: i64,
    ) -> rusqlite::Result<Option<String>> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare_cached(
            "SELECT hash FROM file_fingerprints WHERE path = ?1 AND size = ?2 AND mtime_ns = ?3",
        )?;
        let mut rows = stmt.query(params![path_to_string(path), size as i64, mtime_ns])?;
        rows.next()?.map(|row| row.get(0)).transpose()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn relocation_fixture() -> (LibraryIndex, crate::tags::TagDatabase, PathBuf) {
        let root = std::env::temp_dir().join(format!(
            "sharpr-relocate-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        let index = LibraryIndex::open_in_memory().unwrap();
        let tags = crate::tags::TagDatabase::open_in_memory().unwrap();
        crate::buckets::migrate(&index, &tags, &root.join("backups")).unwrap();
        (index, tags, root)
    }

    #[test]
    fn relocation_carries_every_bucket_and_tag_with_or_without_a_fingerprint() {
        for cached in [false, true] {
            let (index, tags, root) = relocation_fixture();
            let source = root.join("a.png");
            let destination = root.join("sub/b.png");
            std::fs::create_dir_all(destination.parent().unwrap()).unwrap();
            std::fs::write(&source, b"curated original").unwrap();
            let one = index
                .create_collection("test", None, "One", &[], None, None)
                .unwrap()
                .id;
            let two = index
                .create_collection("test", Some(one), "Two", &[], None, None)
                .unwrap()
                .id;
            let hash =
                cached.then(|| crate::buckets::current_fingerprint(&index, &source).unwrap());
            for id in [one, two] {
                index
                    .add_bucket_members(id, &[(source.clone(), hash.clone())])
                    .unwrap();
            }
            tags.add_tag(&source, "legacy");

            index.relocate_file(&source, &destination, &tags).unwrap();
            assert_eq!(std::fs::read(&destination).unwrap(), b"curated original");
            assert!(!source.exists());
            assert_eq!(tags.tags_for_path(&destination), vec!["legacy"]);
            assert!(tags.tags_for_path(&source).is_empty());
            for row in index.bucket_members(&[one, two]).unwrap() {
                assert_eq!(row.last_path, destination);
            }
            if cached {
                let fingerprints = index.cached_fingerprints().unwrap();
                assert!(!fingerprints.contains_key(source.to_str().unwrap()));
                assert_eq!(
                    Some(&fingerprints[destination.to_str().unwrap()].2),
                    hash.as_ref()
                );
            }
            std::fs::write(&source, b"unrelated replacement").unwrap();
            crate::fingerprint::run_pass(
                &index,
                std::slice::from_ref(&root),
                &[],
                &[],
                &|| false,
                &|_| {},
            )
            .unwrap();
            crate::buckets::relink(&index, &[], &[], &root.join("backups")).unwrap();
            for id in [one, two] {
                assert_eq!(
                    crate::buckets::view(&index, id, std::slice::from_ref(&root), &[])
                        .unwrap()
                        .paths,
                    vec![destination.clone()]
                );
            }
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn an_edit_keeps_the_picture_and_its_untouched_copies_in_their_buckets() {
        let (index, _tags, root) = relocation_fixture();
        let [a, b, gone] = ["edited.png", "twin.png", "gone.png"].map(|n| root.join(n));
        for path in [&a, &b] {
            std::fs::write(path, b"same").unwrap();
        }
        let stamped = |path: &Path| {
            let (size, modified) =
                crate::fingerprint::file_stamp(&std::fs::metadata(path).unwrap());
            (path.to_path_buf(), size, modified, "old".to_string())
        };
        index
            .store_fingerprints(&[stamped(&a), stamped(&b)])
            .unwrap();
        let bucket = |name: &str, member: &Path, hash: Option<&str>| {
            let id = index.ensure_output_collection(name).unwrap();
            index
                .add_bucket_members(id, &[(member.to_path_buf(), hash.map(Into::into))])
                .unwrap();
            id
        };
        let by_path = bucket("by path", &a, Some("old"));
        let by_copy = bucket("by copy", &b, Some("old"));
        let unknown = bucket("unknown", &a, None);
        let other = bucket("other", &gone, Some("else"));
        let members = |id: i64| {
            let mut rows: Vec<_> = index
                .bucket_members(&[id])
                .unwrap()
                .into_iter()
                .map(|r| (r.last_path, r.fingerprint.unwrap()))
                .collect();
            rows.sort();
            rows
        };
        let both = vec![(a.clone(), "new".into()), (b.clone(), "old".into())];
        for _ in 0..2 {
            index.record_picture_edit(&a, "old", "new").unwrap();
            assert_eq!(members(by_path), both);
            assert_eq!(members(by_copy), both);
            assert_eq!(members(unknown), [(a.clone(), "new".into())]);
            assert_eq!(members(other), [(gone.clone(), "else".into())]);
        }
        // Back to the original: still exactly the same pictures.
        index.record_picture_edit(&a, "new", "old").unwrap();
        assert_eq!(
            members(by_path),
            [(a.clone(), "old".into()), (b, "old".into())]
        );
        assert_eq!(members(unknown), [(a, "old".into())]);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_picture_on_a_drive_that_is_not_there_stays_in_its_bucket() {
        let (index, _tags, root) = relocation_fixture();
        let here = root.join("here.png");
        std::fs::write(&here, b"same").unwrap();
        let away = root.join("drive/away.png");
        let empty = root.join("mount");
        std::fs::create_dir(&empty).unwrap();
        let unmounted = empty.join("away.png");
        let id = index.ensure_output_collection("birds").unwrap();
        let rows = [&away, &unmounted].map(|p| (p.clone(), Some("old".to_string())));
        index.add_bucket_members(id, &rows).unwrap();
        index.record_picture_edit(&here, "old", "new").unwrap();
        let members = index.bucket_members(&[id]).unwrap();
        for (path, hash) in [(&here, "new"), (&away, "old"), (&unmounted, "old")] {
            assert!(
                members
                    .iter()
                    .any(|m| m.last_path == *path && m.fingerprint.as_deref() == Some(hash)),
                "{members:?}"
            );
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn relocation_refuses_retained_bucket_or_tag_destinations_without_moving_anything() {
        for bucket_destination in [false, true] {
            let (index, tags, root) = relocation_fixture();
            let source = root.join("a.png");
            let destination = root.join("missing.png");
            std::fs::write(&source, b"original").unwrap();
            let bucket = index
                .create_collection("test", None, "Keep", &[], None, None)
                .unwrap()
                .id;
            index
                .add_bucket_members(bucket, &[(source.clone(), None)])
                .unwrap();
            tags.add_tag(&source, "source");
            if bucket_destination {
                index
                    .add_bucket_members(bucket, &[(destination.clone(), None)])
                    .unwrap();
            } else {
                tags.add_tag(&destination, "retained");
            }
            let before = index.bucket_members(&[bucket]).unwrap();
            let tag_rows = tags.stored_rows().unwrap();
            assert!(index
                .relocate_file(&source, &destination, &tags)
                .unwrap_err()
                .contains("still keeps"));
            assert_eq!(std::fs::read(&source).unwrap(), b"original");
            assert!(!destination.exists());
            assert_eq!(index.bucket_members(&[bucket]).unwrap(), before);
            assert_eq!(tags.stored_rows().unwrap(), tag_rows);
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn relocation_rolls_back_bucket_changes_when_the_filesystem_refuses_the_move() {
        let (index, tags, root) = relocation_fixture();
        let source = root.join("a.png");
        let destination = root.join("b.png");
        std::fs::write(&source, b"original").unwrap();
        std::fs::write(&destination, b"existing").unwrap();
        let bucket = index
            .create_collection("test", None, "Keep", &[], None, None)
            .unwrap()
            .id;
        crate::buckets::add_to_bucket(&index, bucket, std::slice::from_ref(&source)).unwrap();
        tags.add_tag(&source, "legacy");
        let before = index.bucket_members(&[bucket]).unwrap();
        let hashes = index.cached_fingerprints().unwrap();
        assert!(index.relocate_file(&source, &destination, &tags).is_err());
        assert_eq!(std::fs::read(&source).unwrap(), b"original");
        assert_eq!(std::fs::read(&destination).unwrap(), b"existing");
        assert_eq!(index.bucket_members(&[bucket]).unwrap(), before);
        assert_eq!(index.cached_fingerprints().unwrap(), hashes);
        assert_eq!(tags.tags_for_path(&source), vec!["legacy"]);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_failed_member_write_leaves_no_bucket_behind() {
        let index = LibraryIndex::open_in_memory().unwrap();
        index
            .conn()
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER fail_members BEFORE INSERT ON bucket_members
                 BEGIN SELECT RAISE(ABORT, 'member write failure'); END;",
            )
            .unwrap();
        let members = vec![(PathBuf::from("/library/a.jpg"), None)];
        let error = index
            .create_bucket_with_members("test", "nature", &members)
            .unwrap_err();
        assert!(error.contains("member write failure"), "{error}");
        assert!(index.list_collections().unwrap().is_empty());

        index
            .conn()
            .unwrap()
            .execute_batch("DROP TRIGGER fail_members;")
            .unwrap();
        let bucket = index
            .create_bucket_with_members("test", "nature", &members)
            .unwrap();
        assert_eq!(index.bucket_members(&[bucket.id]).unwrap().len(), 1);
        assert!(index
            .create_bucket_with_members("test", "Nature", &members)
            .is_err());
    }
}
