use std::collections::HashSet;
use std::path::{Path, PathBuf};

pub fn compare_asset_format(path: &Path) -> String {
    match path
        .extension()
        .and_then(|value| value.to_str())
        .map(|value| value.to_ascii_lowercase())
        .as_deref()
    {
        Some("jpg") | Some("jpeg") => "JPEG".to_string(),
        Some("png") => "PNG".to_string(),
        Some("webp") => "WebP".to_string(),
        Some("jxl") => "JPEG XL".to_string(),
        Some("avif") => "AVIF".to_string(),
        Some("tif") | Some("tiff") => "TIFF".to_string(),
        Some("bmp") => "BMP".to_string(),
        Some("gif") => "GIF".to_string(),
        Some(other) => other.to_ascii_uppercase(),
        None => "Unknown".to_string(),
    }
}

/// Which of the two images on screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

use crate::edit::staging::{infer_for_paths, Provenance, StagedCandidate};
pub const MAX_COMPARE_SLOTS: usize = 4;

#[derive(Clone, Debug)]
pub enum CompareSource {
    File(PathBuf),
    Staged {
        origin_path: PathBuf,
        candidate: std::sync::Arc<StagedCandidate>,
    },
}
impl PartialEq for CompareSource {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::File(a), Self::File(b)) => a == b,
            (
                Self::Staged {
                    origin_path: a,
                    candidate: x,
                },
                Self::Staged {
                    origin_path: b,
                    candidate: y,
                },
            ) => a == b && x.id == y.id && x.buffer.hash == y.buffer.hash,
            _ => false,
        }
    }
}
impl Eq for CompareSource {}
impl CompareSource {
    pub fn file_path(&self) -> Option<&Path> {
        if let Self::File(p) = self {
            Some(p)
        } else {
            None
        }
    }
    pub fn origin_path(&self) -> &Path {
        match self {
            Self::File(p) => p,
            Self::Staged { origin_path, .. } => origin_path,
        }
    }
    pub fn staged_candidate(&self) -> Option<&StagedCandidate> {
        if let Self::Staged { candidate, .. } = self {
            Some(candidate)
        } else {
            None
        }
    }
    pub fn cache_key(&self) -> String {
        match self {
            Self::File(p) => format!("file:{p:?}"),
            Self::Staged {
                origin_path,
                candidate,
            } => format!(
                "stage:{origin_path:?}:{:?}:{}",
                candidate.id, candidate.buffer.hash
            ),
        }
    }
    pub fn display_filename(&self) -> String {
        self.origin_path()
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    }
    pub fn format_label(&self) -> String {
        match self {
            Self::File(p) => compare_asset_format(p),
            Self::Staged { candidate, .. } => candidate.buffer.format.clone(),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompareCandidate {
    pub source: CompareSource,
    pub provenance: Provenance,
    pub filename: String,
}
impl CompareCandidate {
    pub(super) fn new(source: CompareSource, provenance: Provenance) -> Self {
        Self {
            filename: source.display_filename(),
            source,
            provenance,
        }
    }
    pub fn from_paths(paths: Vec<PathBuf>) -> Vec<Self> {
        let badges = infer_for_paths(&paths);
        paths
            .into_iter()
            .zip(badges)
            .map(|(path, badge)| Self::new(CompareSource::File(path), badge))
            .collect()
    }
    pub fn from_staged(origin_path: &Path, candidates: &[StagedCandidate]) -> Vec<Self> {
        candidates
            .iter()
            .map(|c| {
                Self::new(
                    CompareSource::Staged {
                        origin_path: origin_path.to_owned(),
                        candidate: std::sync::Arc::new(c.clone()),
                    },
                    c.provenance.clone(),
                )
            })
            .collect()
    }
    pub fn badge(&self) -> String {
        self.provenance.badge()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Round {
    before: Vec<usize>,
    removed: Vec<usize>,
    target: usize,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Knockout {
    candidates: Vec<CompareCandidate>,
    slots: Vec<usize>,
    target_slots: usize,
    dismissed: HashSet<usize>,
    history: Vec<Round>,
}
impl Knockout {
    pub fn new(paths: Vec<PathBuf>) -> Option<Self> {
        Self::with_candidates(CompareCandidate::from_paths(paths), 2)
    }
    pub fn with_candidates(candidates: Vec<CompareCandidate>, target_slots: usize) -> Option<Self> {
        if candidates.len() < 2 {
            return None;
        }
        let target_slots = target_slots.clamp(2, MAX_COMPARE_SLOTS);
        Some(Self {
            slots: (0..target_slots.min(candidates.len())).collect(),
            candidates,
            target_slots,
            dismissed: HashSet::new(),
            history: vec![],
        })
    }
    pub fn set_visible_slots(&mut self, target: usize) {
        self.target_slots = target.clamp(2, MAX_COMPARE_SLOTS);
        self.slots.truncate(self.target_slots);
        while self.slots.len() < self.target_slots {
            let Some(i) = self.next_waiting() else { break };
            self.slots.push(i)
        }
    }
    pub fn visible_slots(&self) -> &[usize] {
        &self.slots
    }
    pub fn visible_count(&self) -> usize {
        self.slots.len()
    }
    pub fn slot_candidate(&self, slot: usize) -> Option<&CompareCandidate> {
        self.candidate(*self.slots.get(slot)?)
    }
    pub fn candidate(&self, index: usize) -> Option<&CompareCandidate> {
        self.candidates.get(index)
    }
    pub fn left(&self) -> &Path {
        self.candidates[self.slots[0]].source.origin_path()
    }
    pub fn right(&self) -> Option<&Path> {
        Some(self.slot_candidate(1)?.source.origin_path())
    }
    pub fn shown(&self, side: Side) -> Option<usize> {
        self.slots.get(side as usize).copied()
    }
    pub fn candidates(&self) -> Vec<(usize, &Path)> {
        self.candidates
            .iter()
            .enumerate()
            .filter(|(i, _)| !self.dismissed.contains(i))
            .map(|(i, c)| (i, c.source.origin_path()))
            .collect()
    }
    fn next_waiting(&self) -> Option<usize> {
        (0..self.total()).find(|i| !self.dismissed.contains(i) && !self.slots.contains(i))
    }
    pub fn dismiss(&mut self, side: Side) -> bool {
        self.dismiss_slot(side as usize)
    }
    pub fn dismiss_slot(&mut self, slot: usize) -> bool {
        self.play(slot, false)
    }
    pub fn keep_only_slot(&mut self, slot: usize) -> bool {
        self.play(slot, true)
    }
    fn play(&mut self, slot: usize, keep: bool) -> bool {
        if slot >= self.slots.len() || self.remaining() <= 1 {
            return false;
        }
        let before = self.slots.clone();
        let removed: Vec<_> = before
            .iter()
            .enumerate()
            .filter(|(i, _)| (*i == slot) != keep)
            .map(|(_, i)| *i)
            .collect();
        self.dismissed.extend(&removed);
        self.history.push(Round {
            before,
            removed,
            target: self.target_slots,
        });
        for pos in 0..self.slots.len() {
            if self.dismissed.contains(&self.slots[pos]) {
                if let Some(next) = self.next_waiting() {
                    self.slots[pos] = next
                }
            }
        }
        self.slots.retain(|i| !self.dismissed.contains(i));
        true
    }
    pub fn choose(&mut self, side: Side, number: usize) -> bool {
        self.choose_slot(side as usize, number)
    }
    pub fn choose_slot(&mut self, slot: usize, number: usize) -> bool {
        if slot >= self.slots.len()
            || self.remaining() < 2
            || number >= self.total()
            || self.dismissed.contains(&number)
        {
            return false;
        }
        if let Some(other) = self.slots.iter().position(|i| *i == number) {
            self.slots.swap(slot, other)
        } else {
            self.slots[slot] = number
        }
        true
    }
    pub fn undo(&mut self) -> bool {
        let Some(round) = self.history.pop() else {
            return false;
        };
        for i in round.removed {
            self.dismissed.remove(&i);
        }
        self.slots = round.before;
        self.target_slots = round.target;
        true
    }
    pub fn survivors(&self) -> Vec<PathBuf> {
        self.candidates()
            .into_iter()
            .map(|(_, p)| p.to_owned())
            .collect()
    }
    pub fn survivor_candidates(&self) -> Vec<CompareCandidate> {
        self.candidates()
            .into_iter()
            .map(|(i, _)| self.candidates[i].clone())
            .collect()
    }
    pub fn remaining(&self) -> usize {
        self.total() - self.dismissed.len()
    }
    pub fn total(&self) -> usize {
        self.candidates.len()
    }
}
/// The selected paths in filmstrip order, when there are at least two.
#[cfg(test)]
fn ordered_selection(
    filmstrip_paths: impl IntoIterator<Item = PathBuf>,
    selected: &HashSet<PathBuf>,
) -> Option<Vec<PathBuf>> {
    let ordered: Vec<PathBuf> = filmstrip_paths
        .into_iter()
        .filter(|path| selected.contains(path))
        .collect();
    (ordered.len() >= 2).then_some(ordered)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(PathBuf::from).collect()
    }

    #[test]
    fn five_images_narrow_down_to_one_through_knockouts() {
        let mut k = Knockout::new(paths(&["a", "b", "c", "d", "e"])).unwrap();
        assert_eq!(
            (k.left(), k.right()),
            (Path::new("a"), Some(Path::new("b")))
        );
        assert!(k.dismiss(Side::Left)); // c takes a's place
        assert_eq!(
            (k.left(), k.right()),
            (Path::new("c"), Some(Path::new("b")))
        );
        assert!(k.dismiss(Side::Right)); // d takes b's place
        assert_eq!(
            (k.left(), k.right()),
            (Path::new("c"), Some(Path::new("d")))
        );
        assert!(k.dismiss(Side::Left));
        assert_eq!(
            (k.left(), k.right()),
            (Path::new("e"), Some(Path::new("d")))
        );
        assert_eq!(k.remaining(), 2);
        assert!(k.dismiss(Side::Right));
        assert_eq!((k.left(), k.right()), (Path::new("e"), None));
        assert!(!k.dismiss(Side::Left), "the last image stays");
        assert_eq!(k.survivors(), paths(&["e"]));
        assert!(k.undo());
        assert_eq!(
            (k.left(), k.right()),
            (Path::new("e"), Some(Path::new("d")))
        );
    }

    #[test]
    fn either_side_can_show_any_image_not_dismissed() {
        let mut k = Knockout::new(paths(&["a", "b", "c", "d"])).unwrap();
        assert!(k.choose(Side::Right, 3));
        assert_eq!(
            (k.left(), k.right()),
            (Path::new("a"), Some(Path::new("d")))
        );
        // Choosing the other side's image swaps them.
        assert!(k.choose(Side::Left, 3));
        assert_eq!(
            (k.left(), k.right()),
            (Path::new("d"), Some(Path::new("a")))
        );
        assert!(k.dismiss(Side::Right)); // a goes; b is the next waiting
        assert_eq!(k.right(), Some(Path::new("b")));
        assert!(
            !k.choose(Side::Left, 0),
            "a dismissed image can't come back this way"
        );
        assert_eq!(
            k.candidates().iter().map(|(i, _)| *i).collect::<Vec<_>>(),
            vec![1, 2, 3]
        );
        assert!(k.undo());
        assert_eq!(k.right(), Some(Path::new("a")));
    }

    #[test]
    fn closing_early_keeps_everyone_not_dismissed() {
        let mut k = Knockout::new(paths(&["a", "b", "c"])).unwrap();
        k.dismiss(Side::Right);
        assert_eq!(k.survivors(), paths(&["a", "c"]));
        assert!(Knockout::new(paths(&["a"])).is_none());
        let selected = HashSet::from([PathBuf::from("c"), PathBuf::from("a")]);
        assert_eq!(
            ordered_selection(paths(&["a", "b", "c"]), &selected),
            Some(paths(&["a", "c"]))
        );
    }

    #[test]
    fn rounds_restore_all_tiles() {
        let mut k = Knockout::new(paths(&["a", "b", "c", "d", "e"])).unwrap();
        k.set_visible_slots(4);
        assert!(k.choose_slot(3, 0));
        assert_eq!(k.visible_slots(), [3, 1, 2, 0]);
        assert!(k.dismiss_slot(2));
        assert_eq!(k.visible_slots(), [3, 1, 4, 0]);
        assert!(k.keep_only_slot(1));
        assert_eq!(k.visible_slots(), [1]);
        assert!(k.undo());
        assert_eq!(k.visible_slots(), [3, 1, 4, 0]);
        k.set_visible_slots(2);
        assert_eq!(k.remaining(), 4);
        k.set_visible_slots(3);
        assert_eq!(k.visible_slots(), [3, 1, 0]);
        k.dismiss_slot(0);
        k.dismiss_slot(1);
        assert_eq!(k.visible_count(), 2);
        k.undo();
        assert_eq!(k.visible_count(), 3);
    }
    #[test]
    fn badges_and_memory_sources() {
        let c = CompareCandidate::from_paths(paths(&["x.png", "x-logo.png"]));
        assert_eq!(c[0].badge(), "Original");
        assert_eq!(c[1].badge(), "Logo Removed");
        let stack = crate::edit::staging::StagingStack::new(
            "x.png".into(),
            crate::edit::staging::StagedBuffer {
                bytes: Default::default(),
                dimensions: (1, 1),
                format: "PNG".into(),
                hash: "hash".into(),
            },
        );
        let c = CompareCandidate::from_staged(Path::new("x.png"), stack.candidates());
        assert!(c[0].source.file_path().is_none());
        assert_eq!(
            c[0].source.staged_candidate().unwrap().id,
            stack.original().id
        );
    }
}
