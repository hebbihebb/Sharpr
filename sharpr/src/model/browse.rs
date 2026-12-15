//! Wallpaper filters use displayed pixel dimensions, not resolution labels.
//! Whole-library search also says how each result relates to Work (D55, D57):
//! a quiet label for context, a warning for a near-duplicate left beside its
//! original, and `rejected/` last.
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::library_index::WorkbenchRecords;
use crate::workbench::{outside_moves::Finding, EDIT_BENCH};

/// How a search result relates to Work.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cue {
    /// The short label on its thumbnail.
    pub label: String,
    /// A sentence for the tooltip.
    pub detail: String,
    /// Something to sort out, not just context.
    pub warning: bool,
    pub linked_workbench: Option<i64>,
}

fn context(label: String, detail: &str) -> Cue {
    Cue {
        detail: format!("{detail} {label}"),
        label,
        warning: false,
        linked_workbench: None,
    }
}

/// The name of the Workbench `path` is in (empty for a file directly in
/// Work), or `None` outside Work.
fn workbench_name(work: &Path, path: &Path) -> Option<String> {
    let relative = path.strip_prefix(work).ok()?;
    let mut parts = relative.components();
    let first = parts.next()?;
    Some(
        parts
            .next()
            .map(|_| first.as_os_str().to_string_lossy().into_owned())
            .unwrap_or_default(),
    )
}

/// Whether `path` is in a `rejected/` folder inside Work.
pub fn is_rejected(work: &Path, path: &Path) -> bool {
    path.strip_prefix(work)
        .ok()
        .and_then(Path::parent)
        .is_some_and(|folders| {
            folders
                .components()
                .any(|part| part.as_os_str().eq_ignore_ascii_case("rejected"))
        })
}

fn in_work(name: &str) -> String {
    if name.is_empty() {
        "In the Edit Bench folder".into()
    } else {
        format!("Workspace {name}")
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The cues for `shown`, from what is already known: nothing is hashed, and
/// the only files looked at are copies a fingerprint says are still in Work.
pub fn work_cues(
    shown: &[PathBuf],
    work: &Path,
    records: &WorkbenchRecords,
    fingerprints: &HashMap<String, (u64, i64, String)>,
    findings: &[Finding],
) -> HashMap<PathBuf, Cue> {
    let hash_of = |path: &Path| {
        fingerprints
            .get(path.to_string_lossy().as_ref())
            .map(|(_, _, hash)| hash.as_str())
    };
    let mut copies: HashMap<&str, Vec<&Path>> = HashMap::new();
    for (path, (_, _, hash)) in fingerprints {
        let path = Path::new(path);
        if path.starts_with(work) {
            copies.entry(hash).or_default().push(path);
        }
    }
    let bench = |id: i64| records.workbenches.iter().find(|bench| bench.id == id);
    // A folder in Work is a workspace (D66), or part of an old flat Edit
    // Bench (D65).
    let is_named = |name: &str| {
        let folder = work.join(name);
        records
            .workbenches
            .iter()
            .any(|bench| bench.folder.path == folder)
    };
    let mut near: HashMap<&Path, String> = HashMap::new();
    for finding in findings {
        near.insert(
            &finding.winner,
            format!(
                "Looks like an edit of {} beside it",
                file_name(&finding.original)
            ),
        );
        near.entry(&finding.original).or_insert_with(|| {
            format!(
                "{} beside it looks like an edit of this",
                file_name(&finding.winner)
            )
        });
    }
    shown
        .iter()
        .filter_map(|path| {
            let cue = if let Some(detail) = near.get(path.as_path()) {
                Cue {
                    label: "Near-duplicate here".into(),
                    detail: detail.clone(),
                    warning: true,
                    linked_workbench: None,
                }
            } else if let Some(name) = workbench_name(work, path) {
                if name.is_empty() || is_named(&name) {
                    Cue {
                        detail: if name.is_empty() {
                            "This file is in the Edit Bench folder, in no workspace".into()
                        } else {
                            format!("This file is in the workspace {name}")
                        },
                        label: in_work(&name),
                        warning: false,
                        linked_workbench: None,
                    }
                } else {
                    context(format!("On {EDIT_BENCH}"), "This file is")
                }
            } else if let Some((id, folder)) = records
                .links
                .iter()
                .find(|link| {
                    link.sent_home_path == *path
                        || hash_of(path) == Some(link.winner_fingerprint.as_str())
                })
                .and_then(|link| bench(link.workbench_id))
                .map(|bench| (bench.id, &bench.folder.path))
            {
                let mut cue = if folder == work {
                    context(EDIT_BENCH.into(), "Its other versions are on the")
                } else {
                    let name = file_name(folder);
                    Cue {
                        detail: format!("Its other versions are in the workspace {name}"),
                        label: format!("Workspace {name}"),
                        warning: false,
                        linked_workbench: None,
                    }
                };
                cue.linked_workbench = Some(id);
                cue
            } else {
                let copy = hash_of(path)
                    .and_then(|hash| copies.get(hash))?
                    .iter()
                    .filter(|copy| copy.is_file())
                    .min()?;
                let name = workbench_name(work, copy)?;
                let place = if name.is_empty() {
                    "in the Edit Bench folder".to_string()
                } else if is_named(&name) {
                    format!("in workspace {name}")
                } else {
                    format!("on {EDIT_BENCH}")
                };
                context(format!("Copy {place}"), "An identical file:")
            };
            Some((path.clone(), cue))
        })
        .collect()
}

#[derive(Default)]
pub(crate) struct DimensionCache {
    entries: std::collections::HashMap<std::path::PathBuf, CachedDimensions>,
}
struct CachedDimensions {
    size: u64,
    modified: Option<std::time::SystemTime>,
    dimensions: Option<(u32, u32)>,
}
impl DimensionCache {
    pub fn get(
        &mut self,
        path: &std::path::Path,
        metadata: &std::fs::Metadata,
    ) -> Option<(u32, u32)> {
        let modified = metadata.modified().ok();
        if let Some(cached) = self.entries.get(path) {
            if cached.size == metadata.len() && cached.modified == modified {
                return cached.dimensions;
            }
        }
        let dimensions = crate::metadata::exif::display_dimensions(path);
        self.entries.insert(
            path.to_path_buf(),
            CachedDimensions {
                size: metadata.len(),
                modified,
                dimensions,
            },
        );
        dimensions
    }
}
pub fn widescreen_distance((w, h): (u32, u32)) -> f64 {
    ((w as f64 / h as f64) / (16.0 / 9.0) - 1.0).abs()
}

pub fn compare_aspects(
    a: Option<(u32, u32)>,
    b: Option<(u32, u32)>,
    closest: bool,
    descending: bool,
) -> std::cmp::Ordering {
    let key = |d: Option<(u32, u32)>| {
        d.filter(|(w, h)| *w > 0 && *h > 0).map(|(w, h)| {
            if closest {
                widescreen_distance((w, h))
            } else {
                w as f64 / h as f64
            }
        })
    };
    match (key(a), key(b)) {
        (Some(a), Some(b)) => {
            if descending {
                b.total_cmp(&a)
            } else {
                a.total_cmp(&b)
            }
        }
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => std::cmp::Ordering::Equal,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unknown_aspects_sort_last_in_both_directions() {
        for desc in [false, true] {
            assert_eq!(
                compare_aspects(Some((16, 9)), None, false, desc),
                std::cmp::Ordering::Less
            );
        }
        assert_eq!(
            compare_aspects(Some((16, 9)), Some((4, 3)), true, false),
            std::cmp::Ordering::Less
        );
    }
}

#[cfg(test)]
mod work_tests {
    use super::*;
    use crate::library_index::StoredWorkbenchLink;
    use crate::workbench::{Folder, Workbench};

    #[test]
    fn rejected_means_a_rejected_folder_inside_work() {
        let work = Path::new("/p/Work");
        for path in [
            "/p/Work/sea/rejected/a.png",
            "/p/Work/sea/flux/Rejected/a.png",
            "/p/Work/rejected/a.png",
        ] {
            assert!(is_rejected(work, Path::new(path)), "{path}");
        }
        for path in [
            "/p/Work/sea/rejected.png",
            "/p/Work/sea/a.png",
            "/p/rejected/a.png",
        ] {
            assert!(!is_rejected(work, Path::new(path)), "{path}");
        }
    }

    #[test]
    fn cues_tell_work_files_links_copies_and_near_duplicates_apart() {
        let dir = std::env::temp_dir().join(format!("sharpr-cues-{}", std::process::id()));
        let work = dir.join("Work");
        std::fs::create_dir_all(work.join("sea")).unwrap();
        let copy = work.join("sea/copy.png");
        std::fs::write(&copy, b"x").unwrap();
        let walls = dir.join("Wallpapers");
        let [linked, copied, near, original, plain] = [
            "linked.png",
            "copied.png",
            "tower-final.png",
            "tower.png",
            "plain.png",
        ]
        .map(|name| walls.join(name));
        let rejected = work.join("sea/rejected/no.png");
        let records = WorkbenchRecords {
            workbenches: vec![Workbench {
                id: 7,
                folder: Folder {
                    path: work.join("sea"),
                    dev: 1,
                    ino: 2,
                    birth: String::new(),
                },
            }],
            links: vec![StoredWorkbenchLink {
                sent_home_path: linked.clone(),
                winner_fingerprint: "w".into(),
                workbench_id: 7,
                original_path: walls.join("old.png"),
                created_at: 0,
            }],
            ..WorkbenchRecords::default()
        };
        let print = |path: &Path, hash: &str| {
            (
                path.to_string_lossy().into_owned(),
                (1u64, 1i64, hash.to_string()),
            )
        };
        let fingerprints = HashMap::from([print(&copy, "c"), print(&copied, "c")]);
        let findings = [Finding {
            winner: near.clone(),
            original: original.clone(),
            winner_fingerprint: "n".into(),
            original_fingerprint: "o".into(),
            workbenches: Vec::new(),
            copy_in_work: None,
        }];
        let shown = [
            copy.clone(),
            rejected.clone(),
            linked.clone(),
            copied.clone(),
            near.clone(),
            original.clone(),
            plain.clone(),
        ];
        let cues = work_cues(&shown, &work, &records, &fingerprints, &findings);
        let label = |path: &Path| cues.get(path).map(|cue| (cue.label.as_str(), cue.warning));
        assert_eq!(label(&copy), Some(("Workspace sea", false)));
        assert_eq!(label(&rejected), Some(("Workspace sea", false)));
        assert_eq!(label(&linked), Some(("Workspace sea", false)));
        assert_eq!(label(&copied), Some(("Copy in workspace sea", false)));
        assert_eq!(label(&near), Some(("Near-duplicate here", true)));
        assert_eq!(label(&original), Some(("Near-duplicate here", true)));
        assert_eq!(label(&plain), None);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
