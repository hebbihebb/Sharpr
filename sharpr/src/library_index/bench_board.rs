//! A bench's Table layout (`bench_boards`, `bench_piles`, `bench_layouts`):
//! camera, piles and card places, keyed by the bench's id and the picture's
//! path. A renamed or moved picture keeps its place (`move_layout_rows`).
//!
//! A board row exists once the board was saved, which is how a bench that
//! was arranged before is told from one opened for the first time. Saves
//! are one transaction and write only what changed since the last save;
//! rows for pictures not on the board are kept, so an unavailable file finds
//! its place again when it comes back.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use rusqlite::{params, OptionalExtension, TransactionBehavior};

use super::{path_to_string, LibraryIndex};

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
    pub path: PathBuf,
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

impl LibraryIndex {
    /// The saved board of bench `bench_id`, or `None` when it was
    /// never saved (first open).
    pub fn bench_board(&self, bench_id: i64) -> rusqlite::Result<Option<StoredBoard>> {
        let conn = self.conn()?;
        let Some(camera) = conn
            .query_row(
                "SELECT camera_x, camera_y, zoom FROM bench_boards WHERE bench_id = ?1",
                [bench_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?
        else {
            return Ok(None);
        };
        let mut stmt = conn.prepare(
            "SELECT id, title, suggested_label, confidence, folded, x, y, width, height
             FROM bench_piles WHERE bench_id = ?1 ORDER BY id",
        )?;
        let piles = stmt
            .query_map([bench_id], |row| {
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
            "SELECT path, x, y, pile_id, z FROM bench_layouts
             WHERE bench_id = ?1 ORDER BY z, path",
        )?;
        let cards = stmt
            .query_map([bench_id], |row| {
                Ok(StoredCard {
                    path: PathBuf::from(row.get::<_, String>(0)?),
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
    pub fn save_bench_board(
        &self,
        bench_id: i64,
        board: &StoredBoard,
        previous: Option<&StoredBoard>,
    ) -> rusqlite::Result<()> {
        let mut conn = self.conn()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (camera_x, camera_y, zoom) = board.camera;
        let zoom = if zoom.is_finite() && zoom > 0.0 {
            zoom
        } else {
            1.0
        };
        tx.execute(
            "INSERT INTO bench_boards (bench_id, camera_x, camera_y, zoom)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(bench_id) DO UPDATE SET
                camera_x = excluded.camera_x, camera_y = excluded.camera_y, zoom = excluded.zoom",
            params![bench_id, finite(camera_x), finite(camera_y), zoom],
        )?;

        let old_piles: HashMap<i64, &StoredPile> = previous
            .map(|p| p.piles.iter().map(|pile| (pile.id, pile)).collect())
            .unwrap_or_default();
        let old_cards: HashMap<&PathBuf, &StoredCard> = previous
            .map(|p| p.cards.iter().map(|c| (&c.path, c)).collect())
            .unwrap_or_default();
        let current_piles: HashSet<i64> = board.piles.iter().map(|pile| pile.id).collect();
        let current_cards: HashSet<&PathBuf> = board.cards.iter().map(|c| &c.path).collect();

        {
            let mut upsert = tx.prepare_cached(
                "INSERT INTO bench_piles
                    (bench_id, id, title, suggested_label, confidence, folded, x, y, width, height)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
                 ON CONFLICT(bench_id, id) DO UPDATE SET
                    title = excluded.title, suggested_label = excluded.suggested_label,
                    confidence = excluded.confidence, folded = excluded.folded,
                    x = excluded.x, y = excluded.y, width = excluded.width, height = excluded.height",
            )?;
            for pile in &board.piles {
                if old_piles.get(&pile.id).is_some_and(|old| *old == pile) {
                    continue;
                }
                upsert.execute(params![
                    bench_id,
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
                "INSERT INTO bench_layouts (bench_id, path, x, y, pile_id, z)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT(bench_id, path) DO UPDATE SET
                    x = excluded.x, y = excluded.y, pile_id = excluded.pile_id, z = excluded.z",
            )?;
            for card in &board.cards {
                if old_cards.get(&card.path).is_some_and(|old| *old == card) {
                    continue;
                }
                upsert.execute(params![
                    bench_id,
                    path_to_string(&card.path),
                    finite(card.x),
                    finite(card.y),
                    card.pile_id.filter(|id| current_piles.contains(id)),
                    card.z,
                ])?;
            }
            let mut forget =
                tx.prepare_cached("DELETE FROM bench_layouts WHERE bench_id = ?1 AND path = ?2")?;
            for path in old_cards
                .keys()
                .filter(|path| !current_cards.contains(*path))
            {
                forget.execute(params![bench_id, path_to_string(path)])?;
            }
        }
        // Piles that are gone: loosen any kept row that still names one
        // (the foreign key is deferred), then delete it.
        let mut stmt = tx.prepare("SELECT id FROM bench_piles WHERE bench_id = ?1")?;
        let stored: Vec<i64> = stmt
            .query_map([bench_id], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        drop(stmt);
        for id in stored.into_iter().filter(|id| !current_piles.contains(id)) {
            tx.execute(
                "UPDATE bench_layouts SET pile_id = NULL WHERE bench_id = ?1 AND pile_id = ?2",
                params![bench_id, id],
            )?;
            tx.execute(
                "DELETE FROM bench_piles WHERE bench_id = ?1 AND id = ?2",
                params![bench_id, id],
            )?;
        }
        tx.commit()
    }
}

/// A picture has another path now: its place on every bench goes with it.
pub(super) fn move_layout_rows(
    conn: &rusqlite::Connection,
    from: &std::path::Path,
    to: &std::path::Path,
) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE OR REPLACE bench_layouts SET path = ?2 WHERE path = ?1",
        params![path_to_string(from), path_to_string(to)],
    )?;
    Ok(())
}

/// Forgets the layout of a bench that is deleted.
pub(super) fn delete_board(conn: &rusqlite::Connection, bench_id: i64) -> rusqlite::Result<()> {
    for table in ["bench_layouts", "bench_piles", "bench_boards"] {
        conn.execute(
            &format!("DELETE FROM {table} WHERE bench_id = ?1"),
            [bench_id],
        )?;
    }
    Ok(())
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

    /// An in-memory index with one bench, and a folder for its pictures.
    pub(crate) fn bench_index() -> (LibraryIndex, i64, PathBuf) {
        let base = std::env::temp_dir().join(format!(
            "sharpr-board-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(base.join("Pictures/Wallpapers")).unwrap();
        let index = LibraryIndex::open_in_memory().unwrap();
        let tags = crate::tags::TagDatabase::open_in_memory().unwrap();
        crate::buckets::migrate(&index, &tags, &base.join("backups")).unwrap();
        index.migrate_workbenches().unwrap();
        let bench = index
            .create_collection("library", None, "Vestrahorn", &[], None, None)
            .unwrap();
        (index, bench.id, base)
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
            path: PathBuf::from(path),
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
                &format!("SELECT COUNT(*) FROM {table} WHERE bench_id = ?1"),
                [id],
                |row| row.get(0),
            )
            .unwrap()
    }

    #[test]
    fn board_round_trips_folded_piles_titles_and_suggestions_in_one_save() {
        let (index, id, base) = bench_index();
        assert_eq!(index.bench_board(id).unwrap(), None);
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
        index.save_bench_board(id, &board, None).unwrap();
        let loaded = index.bench_board(id).unwrap().unwrap();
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
                "INSERT INTO bench_layouts VALUES (?1, 'away.png', 1, 1, 2, 9)",
                [id],
            )
            .unwrap();
        let mut next = loaded.clone();
        next.piles.remove(1);
        next.cards[2].pile_id = None;
        next.cards[3].path = PathBuf::from("renamed.png");
        next.camera = (0.0, 0.0, 0.5);
        index.save_bench_board(id, &next, Some(&loaded)).unwrap();
        let again = index.bench_board(id).unwrap().unwrap();
        assert_eq!(again.camera, (0.0, 0.0, 0.5));
        assert_eq!(again.piles, next.piles);
        assert_eq!(count(&index, "bench_piles", id), 1);
        let paths: Vec<_> = again.cards.iter().map(|c| c.path.clone()).collect();
        assert!(paths.contains(&PathBuf::from("renamed.png")));
        assert!(!paths.contains(&PathBuf::from("d.png")));
        let away = again
            .cards
            .iter()
            .find(|c| c.path == std::path::Path::new("away.png"))
            .unwrap();
        assert_eq!(away.pile_id, None, "a deleted pile leaves no dangling key");
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn a_failed_save_keeps_the_last_good_board() {
        let (index, id, base) = bench_index();
        let board = StoredBoard {
            camera: (0.0, 0.0, 1.0),
            piles: vec![pile(1, None, false)],
            cards: vec![card("a.png", Some(1), 0)],
        };
        index.save_bench_board(id, &board, None).unwrap();
        index
            .conn()
            .unwrap()
            .execute_batch(
                "CREATE TRIGGER fail_layout BEFORE UPDATE ON bench_layouts
                 BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
            )
            .unwrap();
        let mut moved = board.clone();
        moved.piles[0].folded = true;
        moved.cards[0].x = 999.0;
        assert!(index.save_bench_board(id, &moved, Some(&board)).is_err());
        assert_eq!(index.bench_board(id).unwrap().unwrap(), board);
        std::fs::remove_dir_all(base).unwrap();
    }
}
