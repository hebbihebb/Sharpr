//! Show Similar (Work Order item 28, D44): the images ranked by how close
//! their stored vectors are to one image's own, with no model run.
//!
//! Ranked, not cut at a score (user's library, October 19, 2026): scores
//! bunch high (half of all pairs above 0.68), and ordinary similar pictures
//! sit at 0.83–0.87 while the AI series first used to calibrate reach 0.94
//! and more, so no single cutoff finds both. The order is what holds up.
//! The levels nest: Exact ⊂ Close ⊂ Similar.

use std::path::{Path, PathBuf};

use super::search::Vectors;
use super::similarity;

/// Close always lists at least this many of the nearest pictures, so it is
/// never empty while Similar isn't. For a picture like nothing in
/// particular (the user's lava wallpaper) no neighbour stands out.
pub const CLOSE_AT_LEAST: usize = 12;

/// How far above an image's average similarity, in standard deviations, a
/// picture must be to stand out as close. In the user's library this kept
/// whole series (39 renders of one prompt, 73 shots of one outing) and a
/// handful for single pictures.
pub const STANDS_OUT: f32 = 3.0;

/// Which images Show Similar lists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Level {
    /// Versions of the image: copies, and resized, converted, cropped or
    /// lightly edited ones (`copies::version_of`).
    Exact,
    /// The versions, the `CLOSE_AT_LEAST` nearest pictures, and every
    /// picture that stands out as close (`close_cutoff`).
    Close,
    /// Everything else, closest first.
    #[default]
    Similar,
}

impl Level {
    pub const ALL: [Level; 3] = [Level::Exact, Level::Close, Level::Similar];

    pub fn label(self) -> &'static str {
        match self {
            Level::Exact => "Exact",
            Level::Close => "Close",
            Level::Similar => "Similar",
        }
    }

    pub fn tooltip(self) -> &'static str {
        match self {
            Level::Exact => "This picture again: copies, and resized, cropped or edited versions",
            Level::Close => "The nearest pictures, and whole series that stand out",
            Level::Similar => "Pictures that look like this one, closest first",
        }
    }
}

/// The score from which a picture stands out as close to the image with
/// fingerprint `target`: `STANDS_OUT` standard deviations above its average
/// similarity to every other indexed picture in the library, whatever the
/// scope, so Close means the same in a folder as in the library.
pub fn close_cutoff(target: &str, vectors: &Vectors) -> Option<f32> {
    let query = vectors.get(target)?;
    let scores: Vec<f32> = vectors
        .iter()
        .filter(|(fingerprint, _)| fingerprint.as_str() != target)
        .map(|(_, vector)| similarity(query, vector))
        .collect();
    if scores.is_empty() {
        return None;
    }
    let n = scores.len() as f32;
    let mean = scores.iter().sum::<f32>() / n;
    let spread = (scores.iter().map(|s| (s - mean).powi(2)).sum::<f32>() / n).sqrt();
    Some(mean + STANDS_OUT * spread)
}

/// Whether the `rank`th nearest other picture (from 0, versions not
/// counted) belongs in Close.
pub fn is_close(rank: usize, score: f32, cutoff: f32) -> bool {
    rank < CLOSE_AT_LEAST || score >= cutoff
}

/// Whether Close lists a picture: a version unless it is in the image's own
/// folder (only Exact lists those), any other picture by `is_close`.
pub fn in_close(version: bool, same_folder: bool, rank: usize, score: f32, cutoff: f32) -> bool {
    if version {
        !same_folder
    } else {
        is_close(rank, score, cutoff)
    }
}

/// Whether Info's close count (item 29) takes a picture: what Close lists,
/// leaving out the nearest few, which every picture has.
pub fn counts_as_close(version: bool, same_folder: bool, score: f32, cutoff: f32) -> bool {
    in_close(version, same_folder, CLOSE_AT_LEAST, score, cutoff)
}

/// How many of `others` (other current files: path, fingerprint, and
/// similarity to the image) Info counts as close to `target` (path,
/// fingerprint). `None` when `superseded`.
pub fn close_count(
    target: (&Path, &str),
    cutoff: f32,
    others: &[(PathBuf, String, f32)],
    read: &crate::copies::Readers,
    superseded: &dyn Fn() -> bool,
) -> Option<usize> {
    let folder = target.0.parent();
    let mut count = 0;
    for (path, fingerprint, score) in others {
        if superseded() {
            return None;
        }
        let version = crate::copies::version_of(target, (path, fingerprint), *score, read);
        if counts_as_close(version, path.parent() == folder, *score, cutoff) {
            count += 1;
        }
    }
    Some(count)
}

/// Info's close count for the image at `path` over the whole library
/// (`roots` less `disabled`), as Show Similar's Close finds them with the
/// Whole library box ticked. `None` when the image isn't indexed or has no
/// vector yet, or when `superseded`.
pub fn close_count_in_library(
    index: &crate::library_index::LibraryIndex,
    path: &Path,
    roots: &[PathBuf],
    disabled: &[PathBuf],
    vectors: &Vectors,
    superseded: &dyn Fn() -> bool,
) -> Option<usize> {
    let current = |path: &Path, size: u64, mtime: i64| {
        std::fs::metadata(path).is_ok_and(|m| crate::fingerprint::file_stamp(&m) == (size, mtime))
    };
    if !crate::buckets::visible(path, roots, disabled) {
        return None;
    }
    let (size, mtime) = crate::fingerprint::file_stamp(&std::fs::metadata(path).ok()?);
    let target = index.fresh_fingerprint(path, size, mtime).ok()??;
    let query = vectors.get(&target)?;
    let cutoff = close_cutoff(&target, vectors)?;
    // Only pictures this alike can count: versions are at least
    // `MAYBE_SAME` alike, unless they are the same file.
    let floor = cutoff.min(crate::copies::MAYBE_SAME);
    let scores: std::collections::HashMap<String, f32> = vectors
        .iter()
        .filter_map(|(fingerprint, vector)| {
            let score = similarity(query, vector);
            (score >= floor || *fingerprint == target).then(|| (fingerprint.clone(), score))
        })
        .collect();
    let hashes: Vec<String> = scores.keys().cloned().collect();
    let files = index.files_with_fingerprints(&hashes).ok()?;
    let mut others = Vec::new();
    for (fingerprint, files) in files {
        for (other, size, mtime) in files {
            if superseded() {
                return None;
            }
            if other != path
                && crate::buckets::visible(&other, roots, disabled)
                && current(&other, size, mtime)
            {
                others.push((other, fingerprint.clone(), scores[&fingerprint]));
            }
        }
    }
    let target_tiny = std::sync::OnceLock::new();
    let tiny = |file: &Path| {
        if file == path {
            target_tiny
                .get_or_init(|| crate::copies::tiny_version(file))
                .clone()
        } else {
            crate::copies::tiny_version(file)
        }
    };
    let readers = crate::copies::Readers {
        size_of: &|_| None,
        tiny: &tiny,
        canceled: &|| false,
        progress: &|_, _| {},
    };
    close_count((path, &target), cutoff, &others, &readers, superseded)
}

/// One candidate: its path, fingerprint and similarity to the image.
#[derive(Clone, Debug, PartialEq)]
pub struct Neighbour {
    pub path: PathBuf,
    pub fingerprint: String,
    pub score: f32,
}

/// The candidates with a vector, closest to the image with fingerprint
/// `target` first, and how many had a vector. `None` when the image has no
/// vector yet. Equally close candidates keep the order they came in.
pub fn neighbours(
    target: &str,
    candidates: &[(PathBuf, Option<String>)],
    vectors: &Vectors,
) -> Option<Vec<Neighbour>> {
    let query = vectors.get(target)?;
    let mut ranked: Vec<Neighbour> = candidates
        .iter()
        .filter_map(|(path, fingerprint)| {
            let fingerprint = fingerprint.as_ref()?;
            let vector = vectors.get(fingerprint)?;
            Some(Neighbour {
                path: path.clone(),
                fingerprint: fingerprint.clone(),
                score: similarity(query, vector),
            })
        })
        .collect();
    // A stable sort: ties stay in candidate order.
    ranked.sort_by(|a, b| b.score.total_cmp(&a.score));
    Some(ranked)
}

/// Target for Show Similar (D44, amended D61): one image, a multi-image
/// selection, a bucket, or a Table pile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SimilarTarget {
    pub seeds: Vec<PathBuf>,
    pub label: String,
    pub exclude_seeds: bool,
}

impl SimilarTarget {
    pub fn single(path: PathBuf) -> Self {
        let label = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        Self {
            seeds: vec![path],
            label,
            exclude_seeds: false,
        }
    }

    pub fn many(seeds: Vec<PathBuf>, label: String, exclude_seeds: bool) -> Self {
        Self {
            seeds,
            label,
            exclude_seeds,
        }
    }

    pub fn single_path(&self) -> Option<&Path> {
        (self.seeds.len() == 1 && !self.exclude_seeds).then(|| self.seeds[0].as_path())
    }
}

/// The candidates with a vector, ranked by the mean of their top-`k` cosine
/// similarities (`k = min(3, indexed_seeds)`) to `seed_fingerprints` (D61).
pub fn neighbours_multi(
    seed_fingerprints: &[String],
    candidates: &[(PathBuf, Option<String>)],
    vectors: &Vectors,
) -> Option<Vec<Neighbour>> {
    let seed_vecs: Vec<&[f32]> = seed_fingerprints
        .iter()
        .filter_map(|fp| vectors.get(fp).map(Vec::as_slice))
        .collect();
    if seed_vecs.is_empty() {
        return None;
    }
    let k = seed_vecs.len().min(3);
    let mut top = Vec::with_capacity(k);
    let mut ranked: Vec<Neighbour> = candidates
        .iter()
        .filter_map(|(path, fingerprint)| {
            let fingerprint = fingerprint.as_ref()?;
            let vector = vectors.get(fingerprint)?;
            top.clear();
            for &sv in &seed_vecs {
                let s = similarity(sv, vector);
                if top.len() < k {
                    top.push(s);
                } else if let Some((min_i, &min_v)) = top
                    .iter()
                    .enumerate()
                    .min_by(|(_, a), (_, b)| a.total_cmp(b))
                {
                    if s > min_v {
                        top[min_i] = s;
                    }
                }
            }
            let score = top.iter().sum::<f32>() / (top.len() as f32);
            Some(Neighbour {
                path: path.clone(),
                fingerprint: fingerprint.clone(),
                score,
            })
        })
        .collect();
    ranked.sort_by(|a, b| b.score.total_cmp(&a.score));
    Some(ranked)
}

/// Distinct First diversity sort (D60): clusters near-copies using the same
/// greedy leader-centroid rule as Auto-Group (`JOIN_SIMILARITY = 0.86`), picks
/// each cluster's highest-resolution representative (exact pixel count, never
/// taste), orders representatives by greedy farthest-point sampling starting
/// from the representative nearest the scope's mean vector, appends secondary
/// cluster members round-robin, and puts unindexed items last.
pub fn distinct_order(items: &[(usize, Option<&[f32]>, u64)]) -> (Vec<usize>, usize) {
    struct Cluster<'a> {
        centroid: Vec<f32>,
        sum: Vec<f32>,
        members: Vec<(usize, &'a [f32], u64)>,
    }

    let mut clusters: Vec<Cluster<'_>> = Vec::new();
    let mut unindexed: Vec<usize> = Vec::new();
    let mut dim = 0usize;

    for &(idx, vec_opt, pixels) in items {
        let Some(v) = vec_opt.filter(|v| !v.is_empty()) else {
            unindexed.push(idx);
            continue;
        };
        dim = v.len();

        let mut best: Option<(usize, f32)> = None;
        for (ci, c) in clusters
            .iter()
            .enumerate()
            .take(crate::table::grouping::MAX_OPEN)
        {
            if c.members.len() >= crate::table::grouping::MAX_PILE {
                continue;
            }
            let sim = similarity(&c.centroid, v);
            if sim >= crate::table::grouping::JOIN_SIMILARITY && best.is_none_or(|(_, s)| sim > s) {
                best = Some((ci, sim));
            }
        }

        if let Some((ci, _)) = best {
            let c = &mut clusters[ci];
            for (acc, &x) in c.sum.iter_mut().zip(v.iter()) {
                *acc += x;
            }
            let norm = c.sum.iter().map(|x| x * x).sum::<f32>().sqrt();
            if norm > 0.0 {
                for (dst, &s) in c.centroid.iter_mut().zip(c.sum.iter()) {
                    *dst = s / norm;
                }
            }
            c.members.push((idx, v, pixels));
        } else {
            clusters.push(Cluster {
                centroid: v.to_vec(),
                sum: v.to_vec(),
                members: vec![(idx, v, pixels)],
            });
        }
    }

    if clusters.is_empty() {
        let u = unindexed.len();
        return (unindexed, u);
    }

    let mut reps: Vec<(usize, &[f32])> = Vec::with_capacity(clusters.len());
    let mut rest_buckets: Vec<Vec<usize>> = Vec::with_capacity(clusters.len());
    for mut c in clusters {
        let mut best_pos = 0usize;
        for (pos, &(_, _, px)) in c.members.iter().enumerate().skip(1) {
            if px > c.members[best_pos].2 {
                best_pos = pos;
            }
        }
        let (rep_idx, rep_vec, _) = c.members.remove(best_pos);
        reps.push((rep_idx, rep_vec));
        rest_buckets.push(c.members.into_iter().map(|(i, _, _)| i).collect());
    }

    let mut mean = vec![0.0f32; dim];
    for &(_, v) in &reps {
        for (acc, &x) in mean.iter_mut().zip(v.iter()) {
            *acc += x;
        }
    }
    let mnorm = mean.iter().map(|x| x * x).sum::<f32>().sqrt();
    if mnorm > 0.0 {
        for x in &mut mean {
            *x /= mnorm;
        }
    }

    let k = reps.len();
    let first = (0..k)
        .max_by(|&a, &b| similarity(reps[a].1, &mean).total_cmp(&similarity(reps[b].1, &mean)))
        .unwrap_or(0);

    let mut chosen = vec![false; k];
    let mut max_sim_to_chosen = vec![f32::NEG_INFINITY; k];
    let mut rep_order: Vec<usize> = Vec::with_capacity(k);

    let mut cur = first;
    let exact_cap = k.min(256);
    for _ in 0..exact_cap {
        chosen[cur] = true;
        rep_order.push(cur);
        let cur_v = reps[cur].1;
        let mut next = None;
        let mut best_min_sim = f32::INFINITY;
        for j in 0..k {
            if chosen[j] {
                continue;
            }
            let s = similarity(cur_v, reps[j].1);
            if s > max_sim_to_chosen[j] {
                max_sim_to_chosen[j] = s;
            }
            if max_sim_to_chosen[j] < best_min_sim {
                best_min_sim = max_sim_to_chosen[j];
                next = Some(j);
            }
        }
        match next {
            Some(n) => cur = n,
            None => break,
        }
    }
    if rep_order.len() < k {
        let mut rem: Vec<usize> = (0..k).filter(|&j| !chosen[j]).collect();
        rem.sort_by(|&a, &b| max_sim_to_chosen[a].total_cmp(&max_sim_to_chosen[b]));
        rep_order.extend(rem);
    }

    let mut out = Vec::with_capacity(items.len());
    for &ci in &rep_order {
        out.push(reps[ci].0);
    }
    let mut round = 0usize;
    loop {
        let mut added = false;
        for &ci in &rep_order {
            if let Some(&idx) = rest_buckets[ci].get(round) {
                out.push(idx);
                added = true;
            }
        }
        if !added {
            break;
        }
        round += 1;
    }
    let unindexed_count = unindexed.len();
    out.extend(unindexed);
    (out, unindexed_count)
}

/// Least Alike First (outlier sort, D61): ranks images by lowest mean cosine
/// similarity to all other indexed images in scope, in O(N) time.
pub fn least_alike_order(items: &[(usize, Option<&[f32]>)]) -> (Vec<usize>, usize) {
    let mut indexed: Vec<(usize, &[f32])> = Vec::new();
    let mut unindexed: Vec<usize> = Vec::new();
    let mut dim = 0usize;
    for &(idx, v_opt) in items {
        if let Some(v) = v_opt.filter(|v| !v.is_empty()) {
            dim = v.len();
            indexed.push((idx, v));
        } else {
            unindexed.push(idx);
        }
    }
    if indexed.len() <= 1 {
        let mut out: Vec<usize> = indexed.into_iter().map(|(i, _)| i).collect();
        let u = unindexed.len();
        out.extend(unindexed);
        return (out, u);
    }
    let mut sum = vec![0.0f32; dim];
    for &(_, v) in &indexed {
        for (acc, &x) in sum.iter_mut().zip(v.iter()) {
            *acc += x;
        }
    }
    let denom = (indexed.len() - 1) as f32;
    let mut scored: Vec<(usize, f32)> = indexed
        .into_iter()
        .map(|(idx, v)| (idx, (similarity(v, &sum) - 1.0) / denom))
        .collect();
    scored.sort_by(|a, b| a.1.total_cmp(&b.1));
    let mut out: Vec<usize> = scored.into_iter().map(|(i, _)| i).collect();
    let u = unindexed.len();
    out.extend(unindexed);
    (out, u)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Arc;

    /// A unit vector at `degrees` in the first two dimensions; the cosine
    /// of two of them is the cosine of the angle between.
    fn at(degrees: f32) -> Vec<f32> {
        let mut v = vec![0.0; 4];
        v[0] = degrees.to_radians().cos();
        v[1] = degrees.to_radians().sin();
        v
    }

    #[test]
    fn neighbours_come_closest_first_and_ties_keep_their_order() {
        let vectors: Vectors = Arc::new(HashMap::from([
            ("shot".to_string(), at(0.0)),
            ("retake".to_string(), at(12.0)),
            ("lava".to_string(), at(32.0)),
            ("other".to_string(), at(60.0)),
        ]));
        let list: Vec<(PathBuf, Option<String>)> = [
            ("/l/other.jpg", Some("other")),
            ("/l/lava.jpg", Some("lava")),
            ("/l/b-copy.jpg", Some("shot")),
            ("/l/shot.jpg", Some("shot")),
            ("/l/retake.jpg", Some("retake")),
            ("/l/new.jpg", None),
        ]
        .iter()
        .map(|(p, f)| (PathBuf::from(p), f.map(str::to_string)))
        .collect();
        let ranked = neighbours("shot", &list, &vectors).unwrap();
        let names: Vec<_> = ranked
            .iter()
            .map(|n| n.path.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            names,
            [
                "/l/b-copy.jpg",
                "/l/shot.jpg",
                "/l/retake.jpg",
                "/l/lava.jpg",
                "/l/other.jpg"
            ]
        );
        assert!(neighbours("unindexed", &list, &vectors).is_none());
    }

    /// Close keeps the nearest few whatever their score, and beyond them
    /// only pictures that stand out from the image's usual similarity.
    #[test]
    fn close_keeps_the_nearest_and_whatever_stands_out() {
        // One target, a burst of 3 close takes, and 40 unrelated pictures
        // spread around 70°–90°.
        let mut map = HashMap::from([("shot".to_string(), at(0.0))]);
        for (k, degrees) in [10.0, 11.0, 12.0].into_iter().enumerate() {
            map.insert(format!("take{k}"), at(degrees));
        }
        for k in 0..40 {
            map.insert(format!("other{k}"), at(70.0 + k as f32 / 2.0));
        }
        let vectors: Vectors = Arc::new(map);
        let cutoff = close_cutoff("shot", &vectors).unwrap();
        assert!(
            similarity(&at(0.0), &at(12.0)) >= cutoff,
            "the burst stands out"
        );
        assert!(similarity(&at(0.0), &at(70.0)) < cutoff, "the rest doesn't");
        assert!(is_close(CLOSE_AT_LEAST - 1, 0.1, cutoff), "the nearest few");
        assert!(!is_close(CLOSE_AT_LEAST, 0.1, cutoff));
        assert!(
            is_close(CLOSE_AT_LEAST + 20, 0.99, cutoff),
            "a series beyond them"
        );
        assert!(close_cutoff("unindexed", &vectors).is_none());
    }

    /// Info's count (item 29) takes versions outside the image's folder and
    /// pictures that stand out, but not the nearest few below the cutoff or
    /// the versions only Exact lists.
    #[test]
    fn close_count_takes_versions_elsewhere_and_what_stands_out() {
        let target = Path::new("/l/here/shot.jpg");
        let others: Vec<(PathBuf, String, f32)> = [
            ("/l/here/shot-copy.jpg", "shot", 1.0),
            ("/l/else/shot-backup.jpg", "shot", 1.0),
            ("/l/else/crop.jpg", "crop", 0.97),
            ("/l/here/take.jpg", "take", 0.96),
            ("/l/here/near.jpg", "near", 0.85),
        ]
        .iter()
        .map(|(p, f, s)| (PathBuf::from(p), f.to_string(), *s))
        .collect();
        // The crop's small version matches the shot's; the take's doesn't.
        let tiny = |path: &Path| {
            let shade = if path.ends_with("take.jpg") { 200 } else { 10 };
            Some(vec![shade; 32 * 32 * 3])
        };
        let read = crate::copies::Readers {
            size_of: &|_| None,
            tiny: &tiny,
            canceled: &|| false,
            progress: &|_, _| {},
        };
        let count = |cutoff| close_count((target, "shot"), cutoff, &others, &read, &|| false);
        assert_eq!(count(0.9), Some(3), "the backup, the crop and the take");
        assert_eq!(count(0.99), Some(2), "the take no longer stands out");
        assert_eq!(
            close_count((target, "shot"), 0.9, &others, &read, &|| true),
            None
        );
        // Close lists the same versions: not the copy in the image's folder.
        assert!(in_close(true, false, 0, 1.0, 0.9));
        assert!(!in_close(true, true, 0, 1.0, 0.9));
        assert!(
            in_close(false, true, 0, 0.85, 0.9),
            "Close lists the nearest"
        );
        assert!(
            !counts_as_close(false, true, 0.85, 0.9),
            "the count doesn't"
        );
    }

    #[test]
    fn distinct_order_spreads_series_and_picks_highest_resolution_representative() {
        let v0 = at(0.0);
        let v1 = at(1.0);
        let v2 = at(2.0);
        let v3 = at(3.0);
        let v4 = at(4.0);
        let v_a = at(90.0);
        let v_b = at(180.0);
        let items: Vec<(usize, Option<&[f32]>, u64)> = vec![
            (0, Some(&v0), 1920 * 1080),
            (1, Some(&v1), 3840 * 2160),
            (2, Some(&v2), 1920 * 1080),
            (3, Some(&v3), 1920 * 1080),
            (4, Some(&v4), 1920 * 1080),
            (5, Some(&v_a), 3840 * 2160),
            (6, Some(&v_b), 3840 * 2160),
            (7, None, 3840 * 2160),
        ];
        let (order, unindexed) = distinct_order(&items);
        assert_eq!(unindexed, 1);
        assert_eq!(*order.last().unwrap(), 7);
        let mut first_three = order[..3].to_vec();
        first_three.sort();
        assert_eq!(first_three, vec![1, 5, 6]);
    }

    #[test]
    fn least_alike_order_puts_outlier_first() {
        let a = at(0.0);
        let b = at(2.0);
        let c = at(4.0);
        let outlier = at(170.0);
        let items: Vec<(usize, Option<&[f32]>)> = vec![
            (0, Some(&a)),
            (1, Some(&b)),
            (2, Some(&c)),
            (3, Some(&outlier)),
            (4, None),
        ];
        let (order, unindexed) = least_alike_order(&items);
        assert_eq!(unindexed, 1);
        assert_eq!(order[0], 3);
        assert_eq!(order[4], 4);
    }

    #[test]
    fn neighbours_multi_scores_by_top_k_seeds() {
        let vectors: Vectors = Arc::new(HashMap::from([
            ("s1".into(), at(0.0)),
            ("s2".into(), at(90.0)),
            ("near_s1".into(), at(5.0)),
            ("mid".into(), at(45.0)),
            ("far".into(), at(180.0)),
        ]));
        let cands: Vec<(PathBuf, Option<String>)> = ["far", "near_s1", "mid"]
            .into_iter()
            .map(|n| (PathBuf::from(format!("/{n}.png")), Some(n.to_string())))
            .collect();
        let res = neighbours_multi(&["s1".into(), "s2".into()], &cands, &vectors).unwrap();
        assert_eq!(res.last().unwrap().fingerprint, "far");
    }
}
