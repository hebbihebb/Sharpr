//! Levels of detail and the hard texture budget (D53, canvas-design.md §4).
//!
//! Cards sharpen as they grow: the 160 px thumbnail, then a 512 px-high
//! copy, then up to 1600 px on the long edge. Each tier has its own byte
//! cap; together they never pass 208 MiB. Generic over the texture type so
//! the policy is tested without GTK.

use std::collections::HashMap;

use super::board::CardId;

const MIB: usize = 1 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Tier {
    /// The 160 px-high thumbnail (the filmstrip's disk cache).
    Thumb = 0,
    /// 512 px high.
    Mid = 1,
    /// Up to 1600 px on the long edge.
    Deep = 2,
}

impl Tier {
    /// Byte cap of each tier (96 + 64 + 48 = 208 MiB).
    pub const fn cap(self) -> usize {
        match self {
            Tier::Thumb => 96 * MIB,
            Tier::Mid => 64 * MIB,
            Tier::Deep => 48 * MIB,
        }
    }

    /// The tier a card drawn `drawn_h` device pixels high wants: the
    /// thumbnail up to 184 px, 512 px up to 480 px, then 1600 px.
    pub fn wanted(drawn_h: f64) -> Tier {
        if drawn_h > 480.0 {
            Tier::Deep
        } else if drawn_h > 184.0 {
            Tier::Mid
        } else {
            Tier::Thumb
        }
    }

    pub const fn edge_cap(self) -> u32 {
        match self {
            Self::Thumb => 512,
            Self::Mid => 1024,
            Self::Deep => 1600,
        }
    }

    pub fn estimated_bytes(self, size: (u32, u32), gpu_limit: u32) -> usize {
        let cap = self.edge_cap().min(gpu_limit);
        let size = if size.0 == 0 || size.1 == 0 {
            (cap, cap)
        } else {
            size
        };
        let (w, h) = self.size_for_limit(size.0, size.1, gpu_limit);
        w as usize * h as usize * 4
    }

    /// Pixel size of this tier's copy of a `width` × `height` image; never
    /// larger than the image.
    #[cfg(test)]
    pub fn size_for(self, width: u32, height: u32) -> (u32, u32) {
        self.size_for_limit(width, height, self.edge_cap())
    }

    pub fn size_for_limit(self, width: u32, height: u32, gpu_limit: u32) -> (u32, u32) {
        let (w, h) = (f64::from(width.max(1)), f64::from(height.max(1)));
        let scale = match self {
            Tier::Thumb => 160.0 / h,
            Tier::Mid => 512.0 / h,
            Tier::Deep => 1.0,
        }
        .min(f64::from(self.edge_cap().min(gpu_limit).max(1)) / w.max(h))
        .min(1.0);
        (
            ((w * scale).round() as u32).max(1),
            ((h * scale).round() as u32).max(1),
        )
    }

    pub fn name(self) -> &'static str {
        match self {
            Tier::Thumb => "160",
            Tier::Mid => "512",
            Tier::Deep => "1600",
        }
    }
}

struct Entry<T> {
    value: T,
    bytes: usize,
    last_used: u64,
}

/// Textures kept per (card, tier) within each tier's byte cap, evicting the
/// least recently admitted first and never one admitted in the current frame.
pub struct TextureBudget<T> {
    entries: HashMap<(CardId, Tier), Entry<T>>,
    used: [usize; 3],
    frame: u64,
    caps: [usize; 3],
}

impl<T> Default for TextureBudget<T> {
    fn default() -> Self {
        Self::with_caps([Tier::Thumb.cap(), Tier::Mid.cap(), Tier::Deep.cap()])
    }
}

impl<T> TextureBudget<T> {
    pub fn with_caps(caps: [usize; 3]) -> Self {
        Self {
            entries: HashMap::new(),
            used: [0; 3],
            frame: 1,
            caps,
        }
    }

    /// Starts a new frame: entries drawn from now on are protected.
    pub fn next_frame(&mut self) {
        self.frame += 1;
    }

    pub fn contains(&self, card: CardId, tier: Tier) -> bool {
        self.entries.contains_key(&(card, tier))
    }

    /// The sharpest copy at or below `wanted`, else the nearest above.
    pub fn best(&self, card: CardId, wanted: Tier) -> Option<(&T, Tier)> {
        let order: &[Tier] = match wanted {
            Tier::Thumb => &[Tier::Thumb, Tier::Mid, Tier::Deep],
            Tier::Mid => &[Tier::Mid, Tier::Thumb, Tier::Deep],
            Tier::Deep => &[Tier::Deep, Tier::Mid, Tier::Thumb],
        };
        let tier = order
            .iter()
            .copied()
            .find(|&t| self.entries.contains_key(&(card, t)))?;
        let entry = self.entries.get(&(card, tier))?;
        Some((&entry.value, tier))
    }

    /// Admit the nearest visible cards that fit. The selection is independent of
    /// cache hits, so an oversized view converges to a stable working set.
    pub fn admit(
        &mut self,
        candidates: impl IntoIterator<Item = (CardId, Tier, usize)>,
    ) -> Vec<(CardId, Tier)> {
        let mut reserved = [0; 3];
        candidates
            .into_iter()
            .filter_map(move |(id, tier, estimate)| {
                let entry = self.entries.get_mut(&(id, tier));
                let bytes = entry.as_ref().map_or(estimate, |entry| entry.bytes);
                let t = tier as usize;
                if reserved[t] + bytes > self.caps[t] {
                    return None;
                }
                reserved[t] += bytes;
                if let Some(entry) = entry {
                    entry.last_used = self.frame;
                }
                Some((id, tier))
            })
            .collect()
    }

    pub fn forget(&mut self, id: CardId) {
        for tier in [Tier::Thumb, Tier::Mid, Tier::Deep] {
            if let Some(entry) = self.entries.remove(&(id, tier)) {
                self.used[tier as usize] -= entry.bytes;
            }
        }
    }

    /// Adds a copy, evicting older ones of the same tier to stay under its
    /// cap. Returns `false` (and keeps nothing) when even that is not enough
    /// because everything left was admitted this frame.
    pub fn insert(&mut self, card: CardId, tier: Tier, value: T, bytes: usize) -> bool {
        let t = tier as usize;
        if bytes > self.caps[t] {
            return false;
        }
        if let Some(old) = self.entries.remove(&(card, tier)) {
            self.used[t] -= old.bytes;
        }
        while self.used[t] + bytes > self.caps[t] {
            let victim = self
                .entries
                .iter()
                .filter(|(&(_, et), e)| et == tier && e.last_used < self.frame)
                .min_by_key(|(_, e)| e.last_used)
                .map(|(&key, _)| key);
            let Some(key) = victim else {
                return false;
            };
            if let Some(old) = self.entries.remove(&key) {
                self.used[t] -= old.bytes;
            }
        }
        self.used[t] += bytes;
        self.entries.insert(
            (card, tier),
            Entry {
                value,
                bytes,
                last_used: self.frame,
            },
        );
        true
    }

    #[cfg(test)]
    pub fn used(&self, tier: Tier) -> usize {
        self.used[tier as usize]
    }

    #[cfg(test)]
    pub fn total(&self) -> usize {
        self.used.iter().sum()
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg(test)]
    pub fn clear(&mut self) {
        self.entries.clear();
        self.used = [0; 3];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiers_follow_the_drawn_height() {
        assert_eq!(Tier::wanted(40.0), Tier::Thumb);
        assert_eq!(Tier::wanted(184.0), Tier::Thumb);
        assert_eq!(Tier::wanted(300.0), Tier::Mid);
        assert_eq!(Tier::wanted(504.0), Tier::Deep);
        assert_eq!(Tier::Mid.size_for(3840, 2160), (910, 512));
        assert_eq!(Tier::Deep.size_for(2160, 3840), (900, 1600));
        // Never enlarged.
        assert_eq!(Tier::Deep.size_for(800, 600), (800, 600));
        assert_eq!(
            Tier::Thumb.cap() + Tier::Mid.cap() + Tier::Deep.cap(),
            208 << 20
        );
    }

    #[test]
    fn the_budget_evicts_the_least_recently_drawn_and_never_this_frame() {
        let mut budget = TextureBudget::with_caps([100, 100, 100]);
        assert!(budget.insert(1, Tier::Mid, "a", 40));
        budget.next_frame();
        assert!(budget.insert(2, Tier::Mid, "b", 40));
        budget.next_frame();
        // Card 1 is drawn again, so card 2 is now the oldest.
        assert_eq!(budget.admit([(1, Tier::Mid, 40)]), vec![(1, Tier::Mid)]);
        assert_eq!(budget.best(1, Tier::Mid).map(|(v, _)| *v), Some("a"));
        assert!(budget.insert(3, Tier::Mid, "c", 40));
        assert!(!budget.contains(2, Tier::Mid));
        assert!(budget.contains(1, Tier::Mid));
        assert_eq!(budget.used(Tier::Mid), 80);
        // Everything left was drawn this frame: the insert is refused.
        assert!(!budget.insert(4, Tier::Mid, "d", 40));
        assert_eq!(budget.used(Tier::Mid), 80);
        // Other tiers have their own cap.
        assert!(budget.insert(4, Tier::Thumb, "t", 100));
        assert!(!budget.insert(5, Tier::Thumb, "too big", 101));
        assert_eq!(budget.total(), 180);
        budget.clear();
        assert_eq!((budget.total(), budget.len()), (0, 0));
    }

    #[test]
    fn every_tier_caps_the_long_edge_including_panoramas_and_tall_strips() {
        for (tier, edge) in [(Tier::Thumb, 512), (Tier::Mid, 1024), (Tier::Deep, 1600)] {
            for (w, h) in [(30_000, 8_000), (30_000, 1_000), (100, 10_000), (1, 1)] {
                for gpu in [768, 4096] {
                    let (w, h) = tier.size_for_limit(w, h, gpu);
                    assert!(w > 0 && h > 0 && w.max(h) <= edge.min(gpu));
                }
            }
        }
    }

    #[test]
    fn oversized_overview_holds_a_stable_set_and_leaves_placeholders() {
        let mut budget = TextureBudget::with_caps([100, 100, 100]);
        for frame in 0..50 {
            budget.next_frame();
            let admitted = budget.admit((0..4_000).map(|card| (card, Tier::Thumb, 25)));
            assert_eq!(admitted.len(), 4);
            for (id, tier) in admitted {
                assert_eq!(budget.contains(id, tier), frame > 0);
                if frame == 0 {
                    assert!(budget.insert(id, tier, id, 25));
                }
            }
            assert!(budget.best(4, Tier::Thumb).is_none());
        }
        budget.next_frame();
        let admitted = budget.admit((100..4_000).map(|card| (card, Tier::Thumb, 25)));
        assert_eq!(admitted[0], (100, Tier::Thumb));
        assert!(budget.insert(100, Tier::Thumb, 100, 25));
    }

    #[test]
    fn the_best_copy_prefers_the_wanted_tier_then_sharper_below() {
        let mut budget = TextureBudget::with_caps([100, 100, 100]);
        budget.insert(1, Tier::Thumb, "t", 1);
        assert_eq!(
            budget.best(1, Tier::Deep).map(|(_, t)| t),
            Some(Tier::Thumb)
        );
        budget.insert(1, Tier::Mid, "m", 1);
        assert_eq!(budget.best(1, Tier::Deep).map(|(_, t)| t), Some(Tier::Mid));
        budget.insert(1, Tier::Deep, "d", 1);
        assert_eq!(
            budget.best(1, Tier::Thumb).map(|(_, t)| t),
            Some(Tier::Thumb)
        );
        assert_eq!(budget.best(2, Tier::Thumb), None);
    }
}
