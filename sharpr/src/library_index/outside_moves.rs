//! Queries behind the outside-move check and the search cues, each reading a
//! whole table once, and the pairs the user chose to keep both of.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use rusqlite::params;

use super::workbench::{StoredWorkbenchLink, WorkbenchOrigin};
use super::{now_secs, path_to_string, LibraryIndex, WORKBENCH_VERSION};
use crate::workbench::{Folder, Workbench};

/// Two fingerprints, smaller first, and the folder they were kept in.
pub type KeptPair = (String, String, PathBuf);

fn kept_pair(a: &str, b: &str, folder: &Path) -> KeptPair {
    let (a, b) = if a <= b { (a, b) } else { (b, a) };
    (a.to_string(), b.to_string(), folder.to_path_buf())
}

/// Everything the check and the cues need to know about Workbenches.
#[derive(Default)]
pub struct WorkbenchRecords {
    /// Available Workbenches below the active Work folder.
    pub workbenches: Vec<Workbench>,
    pub origins: Vec<WorkbenchOrigin>,
    pub links: Vec<StoredWorkbenchLink>,
    pub(crate) kept: HashSet<KeptPair>,
}

impl WorkbenchRecords {
    pub fn keeps_both(&self, a: &str, b: &str, folder: &Path) -> bool {
        self.kept.contains(&kept_pair(a, b, folder))
    }
}

impl LibraryIndex {
    /// Empty until the Workbench upgrade has run.
    pub fn workbench_records(&self, root: &Path) -> rusqlite::Result<WorkbenchRecords> {
        let conn = self.conn()?;
        let version: i64 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version < WORKBENCH_VERSION {
            return Ok(WorkbenchRecords::default());
        }
        let workbenches = conn
            .prepare(
                "SELECT id, path, dev, ino, birth FROM workbenches
                 WHERE root_path = ?1 AND available = 1 ORDER BY path",
            )?
            .query_map([path_to_string(root)], |row| {
                Ok(Workbench {
                    id: row.get(0)?,
                    folder: Folder {
                        path: PathBuf::from(row.get::<_, String>(1)?),
                        dev: row.get::<_, i64>(2)? as u64,
                        ino: row.get::<_, i64>(3)? as u64,
                        birth: row.get(4)?,
                    },
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let origins = conn
            .prepare(
                "SELECT workbench_id, original_path, origin_folder, original_fingerprint,
                        relative_path, retired_at, status
                 FROM workbench_origins",
            )?
            .query_map([], |row| {
                Ok(WorkbenchOrigin {
                    workbench_id: row.get(0)?,
                    original_path: PathBuf::from(row.get::<_, String>(1)?),
                    origin_folder: PathBuf::from(row.get::<_, String>(2)?),
                    original_fingerprint: row.get(3)?,
                    relative_path: PathBuf::from(row.get::<_, String>(4)?),
                    retired_at: row.get(5)?,
                    status: row.get(6)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let links = conn
            .prepare(
                "SELECT sent_home_path, winner_fingerprint, workbench_id, original_path, created_at
                 FROM workbench_links",
            )?
            .query_map([], |row| {
                Ok(StoredWorkbenchLink {
                    sent_home_path: PathBuf::from(row.get::<_, String>(0)?),
                    winner_fingerprint: row.get(1)?,
                    workbench_id: row.get(2)?,
                    original_path: PathBuf::from(row.get::<_, String>(3)?),
                    created_at: row.get(4)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let kept = conn
            .prepare("SELECT fp_a, fp_b, folder FROM workbench_kept_pairs")?
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    PathBuf::from(row.get::<_, String>(2)?),
                ))
            })?
            .collect::<rusqlite::Result<HashSet<KeptPair>>>()?;
        Ok(WorkbenchRecords {
            workbenches,
            origins,
            links,
            kept,
        })
    }

    /// A Work image edited in place keeps its buckets: its new fingerprint
    /// is recorded on both the cache and its member rows, so the next
    /// re-link does not hand its membership to a copy of the old bytes.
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

    /// Fingerprints needed to label search results for `work`: every cached
    /// row inside `work` (range scan on the primary key), plus the `shown`
    /// rows when `work` or `has_records` can actually match one.
    pub fn search_cue_fingerprints(
        &self,
        work: &Path,
        shown: &[PathBuf],
        has_records: bool,
    ) -> rusqlite::Result<HashMap<String, (u64, i64, String)>> {
        let conn = self.conn()?;
        let mut prefix = path_to_string(work);
        if !prefix.ends_with('/') {
            prefix.push('/');
        }
        let mut end = prefix.clone();
        end.pop();
        end.push('0'); // ASCII 0x30 immediately follows '/' (0x2F).
        let mut map = HashMap::new();
        {
            let mut stmt = conn.prepare_cached(
                "SELECT path, file_size, mtime_ns, hash
                 FROM file_fingerprints
                 WHERE path >= ?1 AND path < ?2",
            )?;
            let rows = stmt.query_map(params![&prefix, &end], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    (
                        row.get::<_, i64>(1)? as u64,
                        row.get::<_, i64>(2)?,
                        row.get::<_, String>(3)?,
                    ),
                ))
            })?;
            for row in rows {
                let (path, value) = row?;
                map.insert(path, value);
            }
        }
        if map.is_empty() && !has_records {
            return Ok(map);
        }
        let mut stmt = conn.prepare_cached(
            "SELECT file_size, mtime_ns, hash
             FROM file_fingerprints
             WHERE path = ?1",
        )?;
        for path in shown {
            let key = path_to_string(path);
            if map.contains_key(&key) {
                continue;
            }
            if let Ok(value) = stmt.query_row([&key], |row| {
                Ok((
                    row.get::<_, i64>(0)? as u64,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                ))
            }) {
                map.insert(key, value);
            }
        }
        Ok(map)
    }

    /// "Keep both": never ask about these two pictures in `folder` again.
    pub fn keep_both_images(&self, a: &str, b: &str, folder: &Path) -> rusqlite::Result<()> {
        let (a, b, folder) = kept_pair(a, b, folder);
        self.conn()?.execute(
            "INSERT OR IGNORE INTO workbench_kept_pairs (fp_a, fp_b, folder, dismissed_at)
             VALUES (?1, ?2, ?3, ?4)",
            params![a, b, path_to_string(&folder), now_secs()],
        )?;
        Ok(())
    }
}
