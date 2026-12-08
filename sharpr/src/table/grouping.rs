//! First-open similarity grouping, Auto-Group and suggested pile labels
//! (D53, D54, D57), from stored visual-search vectors only. GTK-free.
//!
//! Clustering is greedy leader–centroid: each card joins the pile whose
//! running centroid it is closest to, if close enough, else starts a new
//! one. That is O(cards × piles) with no similarity matrix, and comparing
//! with the centroid (not the nearest member) keeps distinct series from
//! chaining into one mega-pile (edge case F2).
//!
//! Suggested labels are not tags (D54): they are scored here against a
//! fixed offline vocabulary and stored on the pile only.

use std::path::{Component, Path};

use crate::visual_search::similarity;

/// Cosine to a pile's centroid at which a card joins it. Versions of one
/// picture (upscales, regenerations) sit well above this; ordinary similar
/// pictures reach 0.83–0.87 (`visual_search::similar`), so they stay apart.
pub const JOIN_SIMILARITY: f32 = 0.86;
/// The largest pile grouping makes.
pub const MAX_PILE: usize = 60;
/// At most this many piles are open for joining, which bounds the work at
/// cards × `MAX_OPEN` comparisons however varied a big Workbench is.
pub const MAX_OPEN: usize = 256;
/// How often clustering checks whether it was superseded.
const CHECK_EVERY: usize = 32;

/// A suggested label needs a generic-corrected score this high (the same
/// bar as a strong search result, `search::STRONG_RESULT`) …
pub const LABEL_CONFIDENCE: f32 = crate::visual_search::search::STRONG_RESULT;
/// … and to beat the runner-up label by this much (D57).
pub const LABEL_MARGIN: f32 = 0.012;

/// Wallpaper subjects and moods a pile may be labelled with. Embedded by
/// the local model only; nothing is downloaded and nothing becomes a tag.
pub const VOCABULARY: &[&str] = &[
    "Mountain dawn",
    "Snowy peaks",
    "Misty forest",
    "Autumn leaves",
    "Ocean sunset",
    "Tropical beach",
    "Coastal cliffs",
    "Lake reflection",
    "Waterfall",
    "Desert dunes",
    "Canyon",
    "Rolling hills",
    "Golden hour field",
    "Flowers close-up",
    "Cherry blossom",
    "Northern lights",
    "Starry sky",
    "Space nebula",
    "Moonlit night",
    "Night city",
    "Neon street",
    "City skyline",
    "Architecture",
    "Cozy interior",
    "Rainy window",
    "Lighthouse",
    "Fantasy castle",
    "Sci-fi landscape",
    "Underwater",
    "Wildlife",
    "Cars",
    "Aerial view",
    "Abstract shapes",
    "Minimal gradient",
    "Pixel art",
    "Anime scene",
    "Portrait",
    "Dark and moody",
    "Pastel tones",
    "Black and white",
];

/// What grouping knows about one card. `index` order is the card order.
#[derive(Clone, Debug, Default)]
pub struct GroupCard<'a> {
    pub vector: Option<&'a [f32]>,
    /// The Workbench original (`ORIG`, or a file in `originals/`).
    pub original: bool,
    /// Under a `rejected/` folder.
    pub rejected: bool,
    /// Width × height; 0 when unknown.
    pub pixels: u64,
    pub subfolder: Option<&'a str>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlanPile {
    pub members: Vec<usize>,
    pub title: String,
    pub folded: bool,
    /// Made by similarity, so it may carry a suggested label.
    pub auto: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    pub piles: Vec<PlanPile>,
    pub loose: Vec<usize>,
    /// Cards that had a vector.
    pub indexed: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LabelScore {
    /// Set only when the score clears both gates.
    pub label: Option<String>,
    pub confidence: f32,
}

/// Whether a Workbench-relative path lies under a `rejected/` folder.
pub fn is_rejected(relative: &Path) -> bool {
    let mut parts: Vec<_> = relative.components().collect();
    parts.pop();
    parts.into_iter().any(|part| {
        matches!(part, Component::Normal(name) if name.to_str().is_some_and(|n| n.eq_ignore_ascii_case("rejected")))
    })
}

/// Whether a Workbench-relative path lies in its `originals/` folder.
pub fn in_originals(relative: &Path) -> bool {
    relative
        .components()
        .next()
        .is_some_and(|part| part.as_os_str() == "originals")
        && relative.components().count() > 1
}

fn unit(vector: &[f32]) -> Option<Vec<f32>> {
    let norm = vector.iter().map(|v| v * v).sum::<f32>().sqrt();
    (norm.is_finite() && norm > 1e-6).then(|| vector.iter().map(|v| v / norm).collect())
}

/// The normalised mean of `vectors`, or `None` when there are none.
pub fn mean_vector(vectors: &[&[f32]]) -> Option<Vec<f32>> {
    let first = vectors.first()?;
    let mut sum = vec![0.0f32; first.len()];
    for vector in vectors {
        if vector.len() != sum.len() {
            return None;
        }
        for (s, v) in sum.iter_mut().zip(vector.iter()) {
            *s += v;
        }
    }
    unit(&sum)
}

/// Clusters the cards with a vector (`vectors[i]`), keeping input order
/// inside each cluster and clusters in order of first card. Clusters of
/// one are left out: those cards stay loose. `None` when superseded.
pub fn cluster(
    vectors: &[Option<&[f32]>],
    superseded: &dyn Fn() -> bool,
) -> Option<Vec<Vec<usize>>> {
    struct Open {
        sum: Vec<f32>,
        centroid: Vec<f32>,
        members: Vec<usize>,
    }
    let mut open: Vec<Open> = Vec::new();
    let mut closed: Vec<Vec<usize>> = Vec::new();
    for (i, vector) in vectors.iter().enumerate() {
        if i % CHECK_EVERY == 0 && superseded() {
            return None;
        }
        let Some(vector) = vector.and_then(unit) else {
            continue;
        };
        let best = open
            .iter()
            .enumerate()
            .filter(|(_, pile)| {
                pile.members.len() < MAX_PILE && pile.centroid.len() == vector.len()
            })
            .map(|(k, pile)| (similarity(&pile.centroid, &vector), k))
            .max_by(|a, b| a.0.total_cmp(&b.0));
        match best {
            Some((score, k)) if score >= JOIN_SIMILARITY => {
                let pile = &mut open[k];
                for (s, v) in pile.sum.iter_mut().zip(&vector) {
                    *s += v;
                }
                pile.centroid = unit(&pile.sum).unwrap_or_else(|| vector.clone());
                pile.members.push(i);
            }
            _ if open.len() < MAX_OPEN => open.push(Open {
                sum: vector.clone(),
                centroid: vector,
                members: vec![i],
            }),
            // Too many distinct pictures to keep comparing: this one stays
            // loose rather than slowing the pass down.
            _ => closed.push(vec![i]),
        }
    }
    let mut clusters: Vec<Vec<usize>> = open
        .into_iter()
        .map(|pile| pile.members)
        .chain(closed)
        .filter(|members| members.len() >= 2)
        .collect();
    clusters.sort_by_key(|members| members[0]);
    Some(clusters)
}

/// A pile's order: its original first, then by resolution, largest first.
pub fn order_pile(members: &mut [usize], cards: &[GroupCard]) {
    members.sort_by_key(|&i| pile_rank(cards[i].original, cards[i].pixels));
}

/// Where a card sorts inside a pile: its original first, then by
/// resolution, largest first (stable among equals).
pub fn pile_rank(original: bool, pixels: u64) -> (bool, std::cmp::Reverse<u64>) {
    (!original, std::cmp::Reverse(pixels))
}

/// The first-open layout of a Workbench (D54): similar cards piled, each
/// pile led by its original and ordered by resolution; cards under
/// `rejected/` in one folded pile; everything else loose, originals first,
/// then by subfolder and resolution. With no vectors at all this is the
/// plain subfolder grid. `None` when superseded.
pub fn first_open(cards: &[GroupCard], superseded: &dyn Fn() -> bool) -> Option<Plan> {
    let vectors: Vec<Option<&[f32]>> = cards
        .iter()
        .map(|card| card.vector.filter(|_| !card.rejected))
        .collect();
    let indexed = cards.iter().filter(|card| card.vector.is_some()).count();
    let clusters = cluster(&vectors, superseded)?;
    let mut piled = vec![false; cards.len()];
    let mut piles: Vec<PlanPile> = clusters
        .into_iter()
        .map(|mut members| {
            order_pile(&mut members, cards);
            for &i in &members {
                piled[i] = true;
            }
            PlanPile {
                members,
                title: String::new(),
                folded: false,
                auto: true,
            }
        })
        .collect();
    let mut rejected: Vec<usize> = (0..cards.len()).filter(|&i| cards[i].rejected).collect();
    if !rejected.is_empty() {
        order_pile(&mut rejected, cards);
        for &i in &rejected {
            piled[i] = true;
        }
        piles.push(PlanPile {
            members: rejected,
            title: "rejected".into(),
            folded: true,
            auto: false,
        });
    }
    let mut loose: Vec<usize> = (0..cards.len()).filter(|&i| !piled[i]).collect();
    loose.sort_by(|&a, &b| {
        let (a, b) = (&cards[a], &cards[b]);
        (!a.original, a.subfolder, std::cmp::Reverse(a.pixels)).cmp(&(
            !b.original,
            b.subfolder,
            std::cmp::Reverse(b.pixels),
        ))
    });
    Some(Plan {
        piles,
        loose,
        indexed,
    })
}

/// Scores a pile's mean vector against embedded labels (`labels`: the
/// label and its generic-corrected query vector). The label is kept only
/// when it clears the confidence and the margin over the runner-up.
pub fn suggest(mean: &[f32], labels: &[(String, Vec<f32>)]) -> Option<LabelScore> {
    let mut scored: Vec<(f32, &str)> = labels
        .iter()
        .filter(|(_, vector)| vector.len() == mean.len())
        .map(|(label, vector)| (similarity(mean, vector), label.as_str()))
        .filter(|(score, _)| score.is_finite())
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    let &(top, label) = scored.first()?;
    let second = scored.get(1).map_or(f32::NEG_INFINITY, |s| s.0);
    let confident = top >= LABEL_CONFIDENCE && top - second >= LABEL_MARGIN;
    Some(LabelScore {
        label: confident.then(|| label.to_string()),
        confidence: top,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIM: usize = 32;

    /// A unit vector near axis `axis`, nudged by `noise` on another axis.
    fn near(axis: usize, noise: f32, other: usize) -> Vec<f32> {
        let mut v = vec![0.0; DIM];
        v[axis] = 1.0;
        v[other] = noise;
        unit(&v).unwrap()
    }

    #[test]
    fn clustering_keeps_distinct_series_apart_and_leaves_singletons_loose() {
        let vectors = [
            near(0, 0.10, 5),
            near(1, 0.05, 6),
            near(0, 0.20, 7),
            near(2, 0.00, 6),
            near(1, 0.15, 8),
            near(0, 0.12, 9),
        ];
        let refs: Vec<Option<&[f32]>> = vectors.iter().map(|v| Some(v.as_slice())).collect();
        let clusters = cluster(&refs, &|| false).unwrap();
        assert_eq!(clusters, vec![vec![0, 2, 5], vec![1, 4]]);
        assert_eq!(cluster(&refs, &|| true), None);

        // A chain of small steps from axis 0 to axis 1 doesn't make one
        // pile: each card is compared with the pile's centroid.
        let chain: Vec<Vec<f32>> = (0..=12)
            .map(|i| {
                let t = i as f32 / 12.0 * std::f32::consts::FRAC_PI_2;
                let mut v = vec![0.0; DIM];
                v[0] = t.cos();
                v[1] = t.sin();
                v
            })
            .collect();
        let refs: Vec<Option<&[f32]>> = chain.iter().map(|v| Some(v.as_slice())).collect();
        let clusters = cluster(&refs, &|| false).unwrap();
        assert!(clusters.len() >= 2, "{clusters:?}");
        assert!(clusters.iter().all(|c| c.len() < chain.len()));
    }

    #[test]
    fn clustering_four_thousand_cards_is_bounded() {
        let vectors: Vec<Vec<f32>> = (0..4000)
            .map(|i| {
                let mut v: Vec<f32> = (0..crate::visual_search::DIMENSIONS)
                    .map(|d| ((i * 7919 + d * 104729) % 1000) as f32 / 1000.0 - 0.5)
                    .collect();
                // Forty series of a hundred.
                v[i % 40] += 40.0;
                unit(&v).unwrap()
            })
            .collect();
        let refs: Vec<Option<&[f32]>> = vectors.iter().map(|v| Some(v.as_slice())).collect();
        let started = std::time::Instant::now();
        let clusters = cluster(&refs, &|| false).unwrap();
        assert!(clusters.iter().all(|c| c.len() <= MAX_PILE));
        // Every pile holds one series.
        for members in &clusters {
            assert!(members.iter().all(|&i| i % 40 == members[0] % 40));
        }
        assert!(clusters.len() >= 40);
        // Cancelling stops within one check interval.
        let calls = std::cell::Cell::new(0);
        assert!(cluster(&refs, &|| {
            calls.set(calls.get() + 1);
            calls.get() > 3
        })
        .is_none());
        assert_eq!(calls.get(), 4);
        eprintln!("4000 cards clustered in {:?}", started.elapsed());
    }

    #[test]
    fn first_open_leads_with_the_original_orders_by_resolution_and_folds_rejected() {
        let a = near(0, 0.0, 5);
        let b = near(3, 0.0, 5);
        let cards = vec![
            GroupCard {
                vector: Some(&a),
                pixels: 1920 * 1080,
                subfolder: Some("upscaled"),
                ..Default::default()
            },
            GroupCard {
                vector: Some(&a),
                pixels: 7680 * 4320,
                subfolder: Some("upscaled"),
                ..Default::default()
            },
            GroupCard {
                vector: Some(&a),
                original: true,
                pixels: 1280 * 720,
                subfolder: Some("originals"),
                ..Default::default()
            },
            GroupCard {
                vector: Some(&a),
                rejected: true,
                pixels: 3840 * 2160,
                subfolder: Some("rejected"),
                ..Default::default()
            },
            GroupCard {
                vector: Some(&b),
                pixels: 100,
                ..Default::default()
            },
            GroupCard {
                vector: None,
                pixels: 3840 * 2160,
                subfolder: Some("chatgpt"),
                ..Default::default()
            },
            GroupCard {
                vector: None,
                rejected: true,
                pixels: 10,
                subfolder: Some("rejected"),
                ..Default::default()
            },
            GroupCard {
                vector: Some(&a),
                pixels: 3840 * 2160,
                ..Default::default()
            },
        ];
        let plan = first_open(&cards, &|| false).unwrap();
        assert_eq!(plan.indexed, 6);
        assert_eq!(plan.piles.len(), 2);
        assert_eq!(plan.piles[0].members, vec![2, 1, 7, 0]);
        assert!(plan.piles[0].auto && !plan.piles[0].folded && plan.piles[0].title.is_empty());
        assert_eq!(plan.piles[1].members, vec![3, 6]);
        assert!(plan.piles[1].folded && !plan.piles[1].auto);
        assert_eq!(plan.piles[1].title, "rejected");
        assert_eq!(plan.loose, vec![4, 5]);

        // Nothing indexed yet: no similarity piles, `rejected/` still folds,
        // the rest is a grid with the original first.
        let none: Vec<GroupCard> = cards
            .iter()
            .map(|c| GroupCard {
                vector: None,
                ..c.clone()
            })
            .collect();
        let plan = first_open(&none, &|| false).unwrap();
        assert_eq!(plan.indexed, 0);
        assert_eq!(plan.piles.len(), 1);
        assert_eq!(plan.loose[0], 2);
        assert_eq!(plan.loose.len(), 6);
    }

    #[test]
    fn relative_paths_name_rejected_and_originals() {
        assert!(is_rejected(Path::new("rejected/a.png")));
        assert!(is_rejected(Path::new("upscaled/Rejected/a.png")));
        assert!(!is_rejected(Path::new("rejected.png")));
        assert!(in_originals(Path::new("originals/a.png")));
        assert!(!in_originals(Path::new("originals")));
        assert!(!in_originals(Path::new("upscaled/originals.png")));
    }

    #[test]
    fn labels_need_confidence_and_a_margin() {
        let labels: Vec<(String, Vec<f32>)> = vec![
            ("Mountain dawn".into(), near(0, 0.0, 5)),
            ("Neon street".into(), near(1, 0.0, 5)),
            ("Ocean sunset".into(), near(2, 0.0, 5)),
        ];
        // Clearly mountains.
        let mean = mean_vector(&[&near(0, 0.3, 7), &near(0, 0.2, 8)]).unwrap();
        let score = suggest(&mean, &labels).unwrap();
        assert_eq!(score.label.as_deref(), Some("Mountain dawn"));
        assert!(score.confidence >= LABEL_CONFIDENCE);
        // Halfway between two labels: confident but no margin.
        let mut between = vec![0.0; DIM];
        between[0] = 1.0;
        between[1] = 1.0;
        let between = unit(&between).unwrap();
        let score = suggest(&between, &labels).unwrap();
        assert_eq!(score.label, None);
        assert!(score.confidence > LABEL_CONFIDENCE);
        // Like nothing in the vocabulary: below the confidence.
        let score = suggest(&near(9, 0.0, 5), &labels).unwrap();
        assert_eq!(score.label, None);
        assert!(suggest(&mean, &[]).is_none());
    }
}
