use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::config::AppSettings;
use crate::library_index::LibraryIndex;
use crate::model::library::SortOrder;
use crate::model::LibraryManager;

pub struct AppState {
    pub library: LibraryManager,
    pub settings: AppSettings,
    pub sort_order: SortOrder,
    pub library_index: Option<Arc<LibraryIndex>>,
    pub library_index_error: Option<String>,
    pub tags: Option<Arc<crate::tags::TagDatabase>>,
    pub tags_error: Option<String>,
    /// Set when moving bucket membership out of tags failed (Phase 4); the
    /// databases were left as they were.
    pub bucket_migration_error: Option<String>,
    pub bucket_migration_pending: bool,
    pub ops: crate::ops::queue::OpQueue,
    pub selected_paths: HashSet<PathBuf>,
    /// Whether `selected_paths` was chosen on purpose (Ctrl- or
    /// Shift-click, Ctrl+A, Compare's survivors) rather than by a plain
    /// click, so a single chosen image counts as a selection.
    pub selection_explicit: bool,
    pub scope: ViewScope,
    pub previous_scope: Option<ViewScope>,
    pub compare_return_target: CompareReturnTarget,
    pub disabled_folders: Vec<PathBuf>,
    pub work_root: PathBuf,
    pub write_exclusions: crate::file_jobs::DisabledPaths,
    pub bucket_members: Option<(i64, HashSet<PathBuf>)>,
    pub collections: Vec<crate::library_index::Collection>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum ViewScope {
    Folder(PathBuf),
    Collection(i64),
    Workbench(i64),
    Duplicates,
    #[default]
    Search,
    Compare,
    Table,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum CompareReturnTarget {
    #[default]
    Viewer,
    Table,
}

impl AppState {
    pub fn new(ops: crate::ops::queue::OpQueue) -> Self {
        let settings = AppSettings::load();
        let work_root = settings.workbench_root();
        let mut library = LibraryManager::new();
        library.set_thumbnail_cache_max(settings.thumbnail_cache_max as usize);
        let (library_index, library_index_error) = match LibraryIndex::open() {
            Ok((index, _)) => (Some(Arc::new(index)), None),
            Err(error) => {
                let message = error.to_string();
                crate::bench_error!("index.open.fail", serde_json::json!({ "error": message }),);
                (None, Some(message))
            }
        };
        let disabled_folders = settings
            .active_library()
            .map(|library| library.ignored_folders.clone())
            .unwrap_or_default();
        let (tags, tags_error) = match crate::tags::TagDatabase::open() {
            Ok(tags) => (Some(Arc::new(tags)), None),
            Err(error) => {
                let message = error.to_string();
                crate::bench_error!("tags.open.fail", serde_json::json!({"error": message}));
                (None, Some(message))
            }
        };
        // The window starts the backed-up membership upgrade on a worker
        // after construction. No bulk backups or member probes run here.
        let bucket_migration_pending = library_index.is_some();
        let bucket_migration_error = None;
        let write_exclusions = crate::file_jobs::DisabledPaths::default();
        write_exclusions.update(&disabled_folders);
        Self {
            library,
            settings,
            sort_order: SortOrder::default(),
            library_index,
            library_index_error,
            tags,
            tags_error,
            bucket_migration_error,
            bucket_migration_pending,
            ops,
            selected_paths: HashSet::new(),
            selection_explicit: false,
            scope: ViewScope::default(),
            previous_scope: None,
            compare_return_target: CompareReturnTarget::Viewer,
            disabled_folders,
            work_root,
            write_exclusions,
            bucket_members: None,
            collections: Vec::new(),
        }
    }
}

/// Whether `path` should be visibly marked as part of an explicit action
/// selection. Shared by row binding, visual refresh, and count feedback so
/// explicit-one marks never vanish across widget recycling.
pub(crate) fn is_explicitly_marked(state: &AppState, path: &Path) -> bool {
    (state.selection_explicit || state.selected_paths.len() > 1)
        && state.selected_paths.contains(path)
}

/// Resolve only live paths. A pointer action outside the selection acts on
/// that row alone. Keyboard actions prefer the explicit selection; explicit
/// zero (`selection_explicit == true` with no live selected paths) yields an
/// empty list instead of falling back to the previewed image.
pub(crate) fn resolve_targets(state: &AppState, clicked: Option<&Path>) -> Vec<PathBuf> {
    let enabled = |path: &Path| {
        !state
            .disabled_folders
            .iter()
            .any(|folder| path.starts_with(folder))
    };
    let use_selection = match clicked {
        Some(path) => is_explicitly_marked(state, path),
        None => state.selection_explicit || state.selected_paths.len() > 1,
    };
    if use_selection {
        let mut paths: Vec<_> = state
            .selected_paths
            .iter()
            .filter(|path| enabled(path))
            .filter_map(|path| state.library.index_of_path(path).map(|index| (index, path)))
            .collect();
        paths.sort_unstable_by_key(|(index, _)| *index);
        return paths.into_iter().map(|(_, path)| path.clone()).collect();
    }
    clicked
        .map(Path::to_path_buf)
        .or_else(|| state.library.selected_entry().map(|entry| entry.path()))
        .filter(|path| enabled(path))
        .into_iter()
        .collect()
}
