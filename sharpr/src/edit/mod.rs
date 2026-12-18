//! Editing a picture in place (edit redesign, step one): a replayable
//! recipe, a faithful encoder, and a save that always keeps the original.
//!
//! The picture never leaves its folder. `vault` keeps the original in
//! `Pictures/Sharpr Originals`, and swaps a finished file into place.

pub mod copy;
pub mod format;
pub mod look;
pub mod mask;
pub mod queue;
pub mod recipe;
pub mod shape;
// Slice 1 is exercised by tests until the Edit and Compare controllers adopt it.
#[cfg_attr(not(test), allow(dead_code))]
pub mod staging;
pub mod vault;

use crate::library_index::LibraryIndex;

/// Brings the library index up to date with saves it hasn't heard of: the one
/// just made, or one whose update an interruption prevented.
pub fn update_index(vault: &vault::Vault, index: &LibraryIndex) {
    for record in vault.all() {
        if record.changes.is_empty() {
            continue;
        }
        let path = &record.path;
        // The picture may be on a drive that isn't there, or have changed
        // again; only what is really in the file is recorded.
        let Ok(meta) = std::fs::metadata(path) else {
            continue;
        };
        let updated = crate::fingerprint::hash_file(path)
            .map_err(|e| e.to_string())
            .and_then(|hash| {
                for change in &record.changes {
                    index
                        .record_picture_edit(path, &change.from, &change.to)
                        .map_err(|e| e.to_string())?;
                }
                let (size, modified) = crate::fingerprint::file_stamp(&meta);
                index
                    .store_fingerprints(&[(path.clone(), size, modified, hash)])
                    .map_err(|e| e.to_string())?;
                vault
                    .index_updated(&record.id, record.changes.len())
                    .map_err(|e| e.to_string())
            });
        if let Err(error) = updated {
            crate::bench_warn!("edit.index.fail", serde_json::json!({ "error": error }));
        }
    }
}
