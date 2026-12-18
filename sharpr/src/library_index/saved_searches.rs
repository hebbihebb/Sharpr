//! Searches the user keeps in the sidebar (D70): a name and the words, filter
//! words included, as they are typed. What they find is never stored.
use rusqlite::params;

use super::{now_secs, LibraryIndex};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedSearch {
    pub id: i64,
    pub name: String,
    pub query: String,
}

impl LibraryIndex {
    /// The searches kept for `library`, in their order.
    pub fn saved_searches(&self, library: Option<&str>) -> rusqlite::Result<Vec<SavedSearch>> {
        let conn = self.conn()?;
        let mut stmt = conn.prepare(
            "SELECT id, name, query FROM saved_searches
             WHERE library_id IS ?1 ORDER BY position, id",
        )?;
        let rows = stmt.query_map(params![library], |row| {
            Ok(SavedSearch {
                id: row.get(0)?,
                name: row.get(1)?,
                query: row.get(2)?,
            })
        })?;
        rows.collect()
    }

    /// Keeps a search. One with the same words is named again instead of
    /// being kept twice.
    pub fn save_search(
        &self,
        library: Option<&str>,
        name: &str,
        query: &str,
    ) -> rusqlite::Result<i64> {
        let conn = self.curation_conn()?;
        conn.execute(
            "INSERT INTO saved_searches (library_id, name, query, position, created_at)
             SELECT ?1, ?2, ?3, (SELECT COALESCE(MAX(position), 0) + 1 FROM saved_searches), ?4
             WHERE NOT EXISTS
                (SELECT 1 FROM saved_searches WHERE library_id IS ?1 AND query = ?3)",
            params![library, name, query, now_secs()],
        )?;
        let id = conn.query_row(
            "SELECT id FROM saved_searches WHERE library_id IS ?1 AND query = ?2",
            params![library, query],
            |row| row.get(0),
        )?;
        conn.execute(
            "UPDATE saved_searches SET name = ?2 WHERE id = ?1",
            params![id, name],
        )?;
        Ok(id)
    }

    pub fn rename_search(&self, id: i64, name: &str) -> rusqlite::Result<()> {
        self.curation_conn()?.execute(
            "UPDATE saved_searches SET name = ?2 WHERE id = ?1",
            params![id, name],
        )?;
        Ok(())
    }

    /// Forgets a search.
    pub fn delete_search(&self, id: i64) -> rusqlite::Result<()> {
        self.curation_conn()?
            .execute("DELETE FROM saved_searches WHERE id = ?1", [id])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn searches_keep_their_words_and_order_and_are_never_kept_twice() {
        let (index, _, base) = super::super::bench_index();
        let library = Some("one");
        let lakes = index.save_search(library, "Lakes", "lake 4k -png").unwrap();
        let dark = index.save_search(library, "Dark", "night").unwrap();
        assert_eq!(
            index
                .save_search(library, "Big lakes", "lake 4k -png")
                .unwrap(),
            lakes
        );
        index.save_search(Some("two"), "Lakes", "lake").unwrap();
        index.rename_search(dark, "Nights").unwrap();
        let names = || -> Vec<(String, String)> {
            let all = index.saved_searches(library).unwrap();
            all.into_iter().map(|s| (s.name, s.query)).collect()
        };
        let kept = |name: &str, query: &str| (name.to_string(), query.to_string());
        assert_eq!(
            names(),
            [kept("Big lakes", "lake 4k -png"), kept("Nights", "night")]
        );
        index.delete_search(lakes).unwrap();
        assert_eq!(names(), [kept("Nights", "night")]);
        std::fs::remove_dir_all(base).unwrap();
    }
}
