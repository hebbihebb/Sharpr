//! A Workbench's sorting board in schema v3 (`workbench_boards`,
//! `workbench_piles`, `workbench_layouts`): camera, piles and card places,
//! keyed by Workbench id and Workbench-relative path (D53, D57).
//!
//! A board row exists once the board was saved, which is how a Workbench
//! that was arranged (or grouped) before is told from one opened for the
//! first time. Saves are one transaction and write only what changed
//! since the last save; rows for files not on the board are kept, so an
//! unavailable file finds its place again when it comes back.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use rusqlite::{params, OptionalExtension, TransactionBehavior};

use super::{path_to_string, LibraryIndex, WORKBENCH_VERSION};

#[derive(Clone, Debug, PartialEq)]
pub struct StoredPile {
    pub id: i64,
    /// The user's title; `None` while unnamed.
    pub title: Option<String>,
    pub suggested_label: Option<String>,
    /// Set for piles grouping made (see `table::persist`).
    pub confidence: Option<f64>,
    pub folded: bool,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StoredCard {
    pub relative_path: PathBuf,
    pub x: f64,
    pub y: f64,
    pub pile_id: Option<i64>,
    pub z: i64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct StoredBoard {
    /// Camera pan x, pan y and zoom.
    pub camera: (f64, f64, f64),
    pub piles: Vec<StoredPile>,
    pub cards: Vec<StoredCard>,
}

fn schema_ready(conn: &rusqlite::Connection) -> rusqlite::Result<bool> {
    let version: i64 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
    Ok(version >= WORKBENCH_VERSION)
}

impl LibraryIndex {
    /// The saved board of Workbench `workbench_id`, or `None` when it was
    /// never saved (first open).
    pub fn workbench_board(&self, workbench_id: i64) -> rusqlite::Result<Option<StoredBoard>> {
        let conn = self.conn()?;
        if !schema_ready(&conn)? {
            return Ok(None);
        }
        let Some(camera) = conn
            .query_row(
                "SELECT camera_x, camera_y, zoom FROM workbench_boards WHERE workbench_id = ?1",
                [workbench_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?
        else {
            return Ok(None);
        };
        let mut stmt = conn.prepare(
            "SELECT id, title, suggested_label, confidence, folded, x, y, width, height
             FROM workbench_piles WHERE workbench_id = ?1 ORDER BY id",
        )?;
        let piles = stmt
            .query_map([workbench_id], |row| {
                Ok(StoredPile {
                    id: row.get(0)?,
                    title: row.get(1)?,
                    suggested_label: row.get(2)?,
                    confidence: row.get(3)?,
                    folded: row.get::<_, i64>(4)? != 0,
                    x: row.get(5)?,
                    y: row.get(6)?,
                    width: row.get(7)?,
                    height: row.get(8)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let mut stmt = conn.prepare(
            "SELECT relative_path, x, y, pile_id, z FROM workbench_layouts
             WHERE workbench_id = ?1 ORDER BY z, relative_path",
        )?;
        let cards = stmt
            .query_map([workbench_id], |row| {
                Ok(StoredCard {
                    relative_path: PathBuf::from(row.get::<_, String>(0)?),
                    x: row.get(1)?,
                    y: row.get(2)?,
                    pile_id: row.get(3)?,
                    z: row.get(4)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(Some(StoredBoard {
            camera,
            piles,
            cards,
        }))
    }

    /// Saves `board` in one transaction. With `previous` (what the last
    /// save or load wrote), only changed piles and cards are written, piles
    /// that are gone are deleted (their cards left loose), and a card whose
    /// path left the board (renamed) loses its old row. Rows for files not
    /// in `previous` are never touched.
    pub fn save_workbench_board(
        &self,
        workbench_id: i64,
        board: &StoredBoard,
        previous: Option<&StoredBoard>,
    ) -> rusqlite::Result<()> {
        let mut conn = self.conn()?;
        if !schema_ready(&conn)? {
            return Err(rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_READONLY),
                Some("Workbench layouts need the Workbench upgrade".into()),
            ));
        }
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (camera_x, camera_y, zoom) = board.camera;
        let zoom = if zoom.is_finite() && zoom > 0.0 {
            zoom
        } else {
            1.0
        };
        tx.execute(
            "INSERT INTO workbench_boards (workbench_id, camera_x, camera_y, zoom)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(workbench_id) DO UPDATE SET
                camera_x = excluded.camera_x, camera_y = excluded.camera_y, zoom = excluded.zoom",
            params![workbench_id, finite(camera_x), finite(camera_y), zoom],
        )?;

        let old_piles: HashMap<i64, &StoredPile> = previous
            .map(|p| p.piles.iter().map(|pile| (pile.id, pile)).collect())
            .unwrap_or_default();
        let old_cards: HashMap<&PathBuf, &StoredCard> = previous
            .map(|p| p.cards.iter().map(|c| (&c.relative_path, c)).collect())
            .unwrap_or_default();
        let current_piles: HashSet<i64> = board.piles.iter().map(|pile| pile.id).collect();
        let current_cards: HashSet<&PathBuf> =
            board.cards.iter().map(|c| &c.relative_path).collect();

        {
            let mut upsert = tx.prepare_cached(
                "INSERT INTO workbench_piles
                    (workbench_id, id, title, suggested_label, confidence, folded, x, y, width, height)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                 ON CONFLICT(workbench_id, id) DO UPDATE SET
                    title = excluded.title, suggested_label = excluded.suggested_label,
                    confidence = excluded.confidence, folded = excluded.folded,
                    x = excluded.x, y = excluded.y, width = excluded.width, height = excluded.height",
            )?;
            for pile in &board.piles {
                if old_piles.get(&pile.id).is_some_and(|old| *old == pile) {
                    continue;
                }
                upsert.execute(params![
                    workbench_id,
                    pile.id,
                    pile.title.as_deref().filter(|t| !t.is_empty()),
                    pile.suggested_label,
                    pile.confidence.filter(|c| c.is_finite()),
                    pile.folded as i64,
                    finite(pile.x),
                    finite(pile.y),
                    finite(pile.width),
                    finite(pile.height),
                ])?;
            }
        }
        {
            let mut upsert = tx.prepare_cached(
                "INSERT INTO workbench_layouts (workbench_id, relative_path, x, y, pile_id, z)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(workbench_id, relative_path) DO UPDATE SET
                    x = excluded.x, y = excluded.y, pile_id = excluded.pile_id, z = excluded.z",
            )?;
            for card in &board.cards {
                if old_cards
                    .get(&card.relative_path)
                    .is_some_and(|old| *old == card)
                {
                    continue;
                }
                upsert.execute(params![
                    workbench_id,
                    path_to_string(&card.relative_path),
                    finite(card.x),
                    finite(card.y),
                    card.pile_id.filter(|id| current_piles.contains(id)),
                    card.z,
                ])?;
            }
            let mut forget = tx.prepare_cached(
                "DELETE FROM workbench_layouts WHERE workbench_id = ?1 AND relative_path = ?2",
            )?;
            for path in old_cards
                .keys()
                .filter(|path| !current_cards.contains(*path))
            {
                forget.execute(params![workbench_id, path_to_string(path)])?;
            }
        }
        // Piles that are gone: loosen any kept row that still names one
        // (the foreign key is deferred), then delete it.
        let mut stmt = tx.prepare("SELECT id FROM workbench_piles WHERE workbench_id = ?1")?;
        let stored: Vec<i64> = stmt
            .query_map([workbench_id], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        drop(stmt);
        for id in stored.into_iter().filter(|id| !current_piles.contains(id)) {
            tx.execute(
                "UPDATE workbench_layouts SET pile_id = NULL WHERE workbench_id = ?1 AND pile_id = ?2",
                params![workbench_id, id],
            )?;
            tx.execute(
                "DELETE FROM workbench_piles WHERE workbench_id = ?1 AND id = ?2",
                params![workbench_id, id],
            )?;
        }
        tx.commit()
    }
}

fn finite(value: f64) -> f64 {
    if value.is_finite() {
        value
    } else {
        0.0
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// An in-memory index with schema v3 and one registered Workbench.
    pub(crate) fn workbench_index() -> (LibraryIndex, i64, PathBuf) {
        let base = std::env::temp_dir().join(format!(
            "sharpr-board-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(base.join("Pictures/Work/Vestrahorn")).unwrap();
        let index = LibraryIndex::open_in_memory().unwrap();
        let tags = crate::tags::TagDatabase::open_in_memory().unwrap();
        crate::buckets::migrate(&index, &tags, &base.join("backups")).unwrap();
        index.migrate_workbenches().unwrap();
        let folder = crate::workbench::Folder {
            path: base.join("Pictures/Work/Vestrahorn"),
            dev: 1,
            ino: 2,
            birth: "b".into(),
        };
        let workbench = index
            .register_workbench(&base.join("Pictures/Work"), &folder)
            .unwrap();
        (index, workbench.id, base)
    }

    fn pile(id: i64, title: Option<&str>, folded: bool) -> StoredPile {
        StoredPile {
            id,
            title: title.map(str::to_string),
            suggested_label: Some("Mountain dawn".into()),
            confidence: Some(0.07),
            folded,
            x: 10.0 * id as f64,
            y: 5.0,
            width: 300.0,
            height: 200.0,
        }
    }

    fn card(path: &str, pile_id: Option<i64>, z: i64) -> StoredCard {
        StoredCard {
            relative_path: PathBuf::from(path),
            x: z as f64 * 3.0,
            y: -2.5,
            pile_id,
            z,
        }
    }

    fn count(index: &LibraryIndex, table: &str, id: i64) -> i64 {
        index
            .conn()
            .unwrap()
            .query_row(
                &format!("SELECT COUNT(*) FROM {table} WHERE workbench_id = ?1"),
                [id],
                |row| row.get(0),
            )
            .unwrap()
    }

    #[test]
    fn board_round_trips_folded_piles_titles_and_suggestions_in_one_save() {
        let (index, id, base) = workbench_index();
        assert_eq!(index.workbench_board(id).unwrap(), None);
        let board = StoredBoard {
            camera: (12.5, -3.0, 1.4),
            piles: vec![pile(1, Some("Finalists"), false), pile(2, None, true)],
            cards: vec![
                card("originals/a.png", Some(1), 0),
                card("upscaled/b.png", Some(1), 1),
                card("rejected/c.png", Some(2), 2),
                card("d.png", None, 3),
            ],
        };
        index.save_workbench_board(id, &board, None).unwrap();
        let loaded = index.workbench_board(id).unwrap().unwrap();
        assert_eq!(loaded, board);
        assert_eq!(loaded.piles[0].title.as_deref(), Some("Finalists"));
        assert_eq!(
            loaded.piles[0].suggested_label.as_deref(),
            Some("Mountain dawn")
        );
        assert!(loaded.piles[1].folded && loaded.piles[1].title.is_none());

        // A later save writes only the change: the pile is gone, its card
        // loose; a renamed file drops its old row; a file not on the board
        // keeps its row.
        index
            .conn()
            .unwrap()
            .execute(
                "INSERT INTO workbench_layouts VALUES (?1, 'away.png', 1, 1, 2, 9)",
                [id],
            )
            .unwrap();
        let mut next = loaded.clone();
        next.piles.remove(1);
        next.cards[2].pile_id = None;
        next.cards[3].relative_path = PathBuf::from("renamed.png");
        next.camera = (0.0, 0.0, 0.5);
        index
            .save_workbench_board(id, &next, Some(&loaded))
            .unwrap();
        let again = index.workbench_board(id).unwrap().unwrap();
        assert_eq!(again.camera, (0.0, 0.0, 0.5));
        assert_eq!(again.piles, next.piles);
        assert_eq!(count(&index, "workbench_piles", id), 1);
        let paths: Vec<_> = again
            .cards
            .iter()
            .map(|c| c.relative_path.clone())
            .collect();
        assert!(paths.contains(&PathBuf::from("renamed.png")));
        assert!(!paths.contains(&PathBuf::from("d.png")));
        let away = again
            .cards
            .iter()
            .find(|c| c.relative_path == std::path::Path::new("away.png"))
            .unwrap();
        assert_eq!(away.pile_id, None, "a deleted pile leaves no dangling key");
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn a_failed_save_keeps_the_last_good_board() {
        let (index, id, base) = workbench_index();
        let board = StoredBoard {
            camera: (0.0, 0.0, 1.0),
            piles: vec![pile(1, None, false)],
            cards: vec![card("a.png", Some(1), 0)],
        };
        index.save_workbench_board(id, &board, None).unwrap();
        index
            .conn()
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER fail_layout BEFORE UPDATE ON workbench_layouts
                 BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
            )
            .unwrap();
        let mut moved = board.clone();
        moved.piles[0].folded = true;
        moved.cards[0].x = 999.0;
        assert!(index
            .save_workbench_board(id, &moved, Some(&board))
            .is_err());
        assert_eq!(index.workbench_board(id).unwrap().unwrap(), board);
        std::fs::remove_dir_all(base).unwrap();
    }
}
