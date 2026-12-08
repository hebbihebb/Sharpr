//! Between a Workbench board and its rows in `library-index.sqlite`
//! (`library_index::StoredBoard`). Cards are keyed by Workbench-relative
//! path; only live cards inside the Workbench are stored.
//!
//! The schema has no column for "made by grouping", so a pile's
//! `confidence` carries it: set for grouped piles (`UNSCORED` until a
//! label pass scored it), empty for piles the user made.

use std::path::Path;

use super::board::{Board, SavedCard, SavedLayout, SavedPile};
use super::camera::Camera;
use super::geom::Rect;
use crate::library_index::{StoredBoard, StoredCard, StoredPile};

/// A grouped pile not scored yet. Below any cosine.
pub const UNSCORED: f64 = -9.0;

pub fn to_stored(board: &Board, root: &Path, camera: Camera) -> StoredBoard {
    let saved = board.saved_layout();
    let piles = saved
        .piles
        .into_iter()
        .map(|pile| StoredPile {
            id: i64::from(pile.id),
            title: (!pile.title.is_empty()).then_some(pile.title),
            suggested_label: pile.suggested,
            confidence: pile
                .auto
                .then(|| pile.confidence.map_or(UNSCORED, f64::from)),
            folded: pile.folded,
            x: pile.frame.x,
            y: pile.frame.y,
            width: pile.frame.w,
            height: pile.frame.h,
        })
        .collect();
    let cards = saved
        .cards
        .into_iter()
        .filter(|card| board.is_live(card.id))
        .filter_map(|card| {
            let relative = board.card(card.id).path.strip_prefix(root).ok()?;
            Some(StoredCard {
                relative_path: relative.to_path_buf(),
                x: card.at.0,
                y: card.at.1,
                pile_id: card.pile.map(i64::from),
                z: i64::from(card.z),
            })
        })
        .collect();
    StoredBoard {
        camera: (camera.pan.0, camera.pan.1, camera.zoom),
        piles,
        cards,
    }
}

/// The saved layout for `board`'s cards, and the saved camera.
pub fn from_stored(board: &Board, root: &Path, stored: &StoredBoard) -> (SavedLayout, Camera) {
    let piles = stored
        .piles
        .iter()
        .filter_map(|pile| {
            Some(SavedPile {
                id: u32::try_from(pile.id).ok()?,
                title: pile.title.clone().unwrap_or_default(),
                auto: pile.confidence.is_some(),
                suggested: pile.suggested_label.clone(),
                confidence: pile
                    .confidence
                    .filter(|c| *c > UNSCORED + 1.0)
                    .map(|c| c as f32),
                folded: pile.folded,
                frame: Rect::new(pile.x, pile.y, pile.width, pile.height),
            })
        })
        .collect();
    let cards = stored
        .cards
        .iter()
        .filter_map(|card| {
            let id = board.id_for(&root.join(&card.relative_path))?;
            Some(SavedCard {
                id,
                at: (card.x, card.y),
                pile: card.pile_id.and_then(|id| u32::try_from(id).ok()),
                z: u32::try_from(card.z).unwrap_or(u32::MAX),
            })
        })
        .collect();
    let (x, y, zoom) = stored.camera;
    (
        SavedLayout { piles, cards },
        Camera {
            pan: (x, y),
            zoom: if zoom.is_finite() && zoom > 0.0 {
                zoom
            } else {
                1.0
            },
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::table::board::PlannedPile;
    use std::path::PathBuf;

    fn board(root: &Path, names: &[&str]) -> Board {
        let mut board = Board::new(&vec![(3840, 2160); names.len()]);
        for (id, name) in names.iter().enumerate() {
            board.set_path(id as u32, root.join(name));
        }
        board
    }

    #[test]
    fn user_moves_titles_folds_and_suggestions_survive_exit_and_reopen() {
        let (index, id, base) = crate::library_index::workbench_index();
        let root = base.join("Pictures/Work/Vestrahorn");
        let names = [
            "originals/a.png",
            "upscaled/b.png",
            "upscaled/c.png",
            "rejected/d.png",
            "e.png",
        ];
        let mut b = board(&root, &names);
        b.apply_plan(
            &[
                PlannedPile {
                    members: vec![0, 1, 2],
                    title: String::new(),
                    folded: false,
                    auto: true,
                },
                PlannedPile {
                    members: vec![3],
                    title: "rejected".into(),
                    folded: true,
                    auto: false,
                },
            ],
            &[4],
        );
        let grouped = b.piles()[0].id;
        assert!(b.set_suggestion(grouped, &[0, 1, 2], Some("Mountain dawn".into()), 0.08));
        // The user moves the loose card and names the folded pile.
        b.checkpoint_named("Move 1 card");
        b.move_cards(&[4], 40.0, 900.0);
        let rejected = b.piles()[1].id;
        b.rename_pile(rejected, "Nope".into());
        let camera = Camera {
            pan: (12.0, -4.0),
            zoom: 0.75,
        };
        let stored = to_stored(&b, &root, camera);
        index.save_workbench_board(id, &stored, None).unwrap();

        // Reopen: a new board for the same files, plus one that arrived.
        let loaded = index.workbench_board(id).unwrap().unwrap();
        let mut names_now = names.to_vec();
        names_now.push("upscaled/new.png");
        let mut again = board(&root, &names_now);
        let (layout, cam) = from_stored(&again, &root, &loaded);
        assert_eq!(cam, camera);
        let unplaced = again.apply_saved(layout);
        assert_eq!(unplaced, vec![5]);
        assert!(!again.is_live(5));
        assert_eq!(again.card(4).rect, b.card(4).rect);
        assert_eq!(again.piles(), b.piles());
        let pile = again.pile(grouped).unwrap();
        assert_eq!(pile.display_title().as_deref(), Some("~ Mountain dawn"));
        let folded = again.pile(rejected).unwrap();
        assert!(folded.folded);
        assert_eq!(folded.display_title().as_deref(), Some("Nope"));
        assert!(!again.is_shown(3));
        assert!(!again.can_undo());

        // A grouped pile that was never scored is still recognised.
        let mut unscored = loaded.clone();
        unscored.piles[0].suggested_label = None;
        unscored.piles[0].confidence = Some(UNSCORED);
        let (layout, _) = from_stored(&again, &root, &unscored);
        assert!(layout.piles[0].auto && layout.piles[0].confidence.is_none());
        assert!(!layout.piles[1].auto);
        // Files outside the Workbench are never stored.
        let mut outside = board(&root, &names);
        outside.set_path(4, PathBuf::from("/elsewhere/e.png"));
        assert_eq!(to_stored(&outside, &root, camera).cards.len(), 4);
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn labels_and_layouts_never_touch_tags_and_a_saved_bucket_is_a_snapshot() {
        let (index, id, base) = crate::library_index::workbench_index();
        let root = base.join("Pictures/Work/Vestrahorn");
        let tags_path = base.join("tags.sqlite3");
        let tags = crate::tags::TagDatabase::open_at(&tags_path).unwrap();
        let names = ["originals/a.png", "upscaled/b.png", "c.png"];
        for name in names {
            let path = root.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, name.as_bytes()).unwrap();
        }
        tags.add_tag(&root.join("c.png"), "kept");
        drop(tags);
        let before = (
            std::fs::read(&tags_path).unwrap(),
            std::fs::metadata(&tags_path).unwrap().modified().unwrap(),
        );

        let mut b = board(&root, &names);
        let made = b.auto_group(&[vec![0, 1]]);
        let labels = vec![("Mountain dawn".to_string(), vec![1.0f32, 0.0])];
        let mean = crate::table::grouping::mean_vector(&[&[0.9, 0.1], &[1.0, 0.0]]).unwrap();
        let score = crate::table::grouping::suggest(&mean, &labels).unwrap();
        assert!(b.set_suggestion(made[0], &[0, 1], score.label, score.confidence));
        index
            .save_workbench_board(id, &to_stored(&b, &root, Camera::default()), None)
            .unwrap();
        assert_eq!(
            before,
            (
                std::fs::read(&tags_path).unwrap(),
                std::fs::metadata(&tags_path).unwrap().modified().unwrap(),
            ),
            "tags.sqlite3 is untouched"
        );

        // Save Pile as Bucket… snapshots the pile's files into a bucket.
        let pile = b.pile(made[0]).unwrap();
        assert_eq!(pile.bucket_name(), "Mountain dawn");
        let paths: Vec<PathBuf> = pile
            .members
            .iter()
            .map(|&m| b.card(m).path.clone())
            .collect();
        let bucket = index
            .create_collection("library", None, &pile.bucket_name(), &[], None, None)
            .unwrap();
        crate::buckets::add_to_bucket(&index, bucket.id, &paths).unwrap();
        b.explode(made[0]);
        let members: Vec<PathBuf> = index
            .bucket_members(&[bucket.id])
            .unwrap()
            .into_iter()
            .map(|row| row.last_path)
            .collect();
        assert_eq!(members.len(), 2);
        assert!(paths.iter().all(|p| members.contains(p)));
        std::fs::remove_dir_all(base).unwrap();
    }
}
