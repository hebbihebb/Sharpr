//! Automatic `Buckets → Edits` population was retired in D65 in favor of the
//! unified Edit Bench and `edit_lineage`. Existing `Buckets → Edits` rows in
//! SQLite remain completely intact and readable (`AGENTS.md` user-data invariant).
use super::*;
use crate::buckets::EditKind;

impl SharprWindow {
    /// Retired in D65: new crops, duplicates, and exports are tracked on the
    /// Edit Bench instead of auto-populating `Buckets → Edits`. Existing rows
    /// are never modified or deleted.
    #[allow(dead_code)]
    pub(crate) fn add_edit_copies(&self, _kind: EditKind, _pairs: Vec<(PathBuf, PathBuf)>) {}
}
