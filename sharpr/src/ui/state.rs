use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gtk4::gio;
use gtk4::prelude::*;

use crate::config::AppSettings;
use crate::library_index::LibraryIndex;
use crate::model::library::SortOrder;
use crate::model::LibraryManager;

/// Path-keyed snapshot of Browse selection across store splices, sorts,
/// searches, Table Mode, or scope restores.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SelectionSnapshot {
    pub paths: HashSet<PathBuf>,
    pub explicit: bool,
    pub anchor: Option<PathBuf>,
    pub preview: Option<PathBuf>,
    pub focus: Option<PathBuf>,
}

/// Sole live Browse selection model backed by `gtk4::MultiSelection`.
///
/// Membership lives exclusively in `model` — no mirrored `HashSet<PathBuf>`
/// is kept alongside it. Preview cursor, range anchor, focus row, and
/// explicit/implicit intent live here and are snapshotted at splice, sort,
/// search, and mode boundaries.
pub struct BrowseSelection {
    pub model: gtk4::MultiSelection,
    /// Whether the current membership was chosen explicitly (Ctrl-click,
    /// Shift-range, Ctrl+Space, Ctrl+A, marquee, Compare survivors) rather
    /// than by plain navigation.
    ///
    /// When `explicit == true` and `model` has 0 selected bits, that is
    /// explicit zero: keyboard/default actions target nothing until
    /// navigation or Escape.
    pub explicit: bool,
    /// Lossless path of the image currently shown in the viewer.
    pub preview_path: Option<PathBuf>,
    /// Lossless path of the Shift-range anchor (stable during Shift
    /// extension/shrinking; cleared on folder/scope resets).
    pub anchor_path: Option<PathBuf>,
    /// Lossless path of the focused row for keyboard navigation.
    pub focus_path: Option<PathBuf>,
}

impl BrowseSelection {
    pub fn new() -> Self {
        Self {
            model: gtk4::MultiSelection::new(None::<gio::ListStore>),
            explicit: false,
            preview_path: None,
            anchor_path: None,
            focus_path: None,
        }
    }

    pub fn attach_store(&self, store: &gio::ListStore) {
        let same_model = self
            .model
            .model()
            .is_some_and(|m| m.as_ptr() == store.upcast_ref::<gio::ListModel>().as_ptr());
        if !same_model {
            self.model.set_model(Some(store));
        }
    }

    pub fn detach_store(&self) {
        self.model.set_model(None::<&gio::ListStore>);
    }

    /// Whether row `pos` is visibly marked as an explicit selection member.
    pub fn is_marked_position(&self, pos: u32) -> bool {
        self.explicit && self.model.is_selected(pos)
    }

    /// Whether `path` is visibly marked as an explicit selection member.
    pub fn is_marked_path(&self, library: &LibraryManager, path: &Path) -> bool {
        self.explicit
            && library
                .index_of_path(path)
                .is_some_and(|pos| self.model.is_selected(pos))
    }

    /// Total number of selected bits in the live `MultiSelection` model.
    pub fn selected_count(&self) -> usize {
        self.model.selection().size() as usize
    }

    /// Whether an explicit selection is active with at least one marked row.
    pub fn has_explicit_nonempty(&self) -> bool {
        self.explicit && self.selected_count() > 0
    }

    /// Number of explicitly selected rows when `explicit == true` (including 0
    /// for explicit zero), or `None` when in implicit mode.
    pub fn explicit_count(&self) -> Option<usize> {
        self.explicit.then(|| self.selected_count())
    }

    /// Live index of the previewed image in the current store.
    pub fn preview_index(&self, library: &LibraryManager) -> Option<u32> {
        self.preview_path
            .as_deref()
            .and_then(|path| library.index_of_path(path))
            .or_else(|| {
                library
                    .selected_index
                    .filter(|&index| index < library.image_count())
            })
    }

    /// Live index of the keyboard-focused row in the current store.
    pub fn focus_index(&self, library: &LibraryManager) -> Option<u32> {
        self.focus_path
            .as_deref()
            .and_then(|path| library.index_of_path(path))
    }

    /// Live selected paths in display order (filtered against disabled folders).
    pub fn selected_paths_in_order(
        &self,
        library: &LibraryManager,
        disabled_folders: &[PathBuf],
    ) -> Vec<PathBuf> {
        let bitset = self.model.selection();
        let mut out = Vec::with_capacity(bitset.size() as usize);
        let mut push_pos = |pos: u32| {
            if let Some(entry) = library.entry_at(pos) {
                let path = entry.path();
                if !disabled_folders
                    .iter()
                    .any(|folder| path.starts_with(folder))
                {
                    out.push(path);
                }
            }
        };
        if let Some((iter, first)) = gtk4::BitsetIter::init_first(&bitset) {
            push_pos(first);
            for pos in iter {
                push_pos(pos);
            }
        }
        out
    }

    /// Path set snapshot of the current selection (for mode/search boundaries
    /// and tests — never called on per-click hot paths).
    pub fn selected_paths_set(&self, library: &LibraryManager) -> HashSet<PathBuf> {
        let bitset = self.model.selection();
        let mut out = HashSet::with_capacity(bitset.size() as usize);
        if let Some((iter, first)) = gtk4::BitsetIter::init_first(&bitset) {
            if let Some(entry) = library.entry_at(first) {
                out.insert(entry.path());
            }
            for pos in iter {
                if let Some(entry) = library.entry_at(pos) {
                    out.insert(entry.path());
                }
            }
        }
        out
    }

    pub fn snapshot(&self, library: &LibraryManager) -> SelectionSnapshot {
        let paths = if self.explicit {
            self.selected_paths_set(library)
        } else {
            HashSet::new()
        };
        SelectionSnapshot {
            paths,
            explicit: self.explicit,
            anchor: self.anchor_path.clone(),
            preview: self
                .preview_path
                .clone()
                .or_else(|| library.selected_entry().map(|e| e.path())),
            focus: self.focus_path.clone(),
        }
    }

    pub fn restore_snapshot(&mut self, library: &LibraryManager, snapshot: &SelectionSnapshot) {
        let count = library.image_count();
        let mask = gtk4::Bitset::new_range(0, count);
        let selected = gtk4::Bitset::new_empty();
        if snapshot.explicit {
            for path in &snapshot.paths {
                if let Some(idx) = library.index_of_path(path) {
                    selected.add(idx);
                }
            }
        }
        self.explicit = snapshot.explicit && (snapshot.paths.is_empty() || !selected.is_empty());
        self.preview_path = snapshot
            .preview
            .as_ref()
            .filter(|p| library.index_of_path(p).is_some())
            .cloned();
        self.anchor_path = snapshot
            .anchor
            .as_ref()
            .filter(|p| library.index_of_path(p).is_some())
            .cloned();
        if self.explicit {
            self.focus_path = snapshot
                .focus
                .as_ref()
                .filter(|p| library.index_of_path(p).is_some())
                .cloned()
                .or_else(|| self.preview_path.clone());
            self.model.set_selection(&selected, &mask);
        } else {
            let implicit = gtk4::Bitset::new_empty();
            if let Some(idx) = self.preview_index(library) {
                implicit.add(idx);
                self.focus_path = library.entry_at(idx).map(|e| e.path());
            } else {
                self.focus_path = None;
            }
            self.model.set_selection(&implicit, &mask);
        }
    }

    /// Replace selection with an explicit path set (e.g. Compare survivors,
    /// Table return). Only paths present in `library` are selected.
    pub fn set_explicit_paths<I>(&mut self, library: &LibraryManager, paths: I)
    where
        I: IntoIterator<Item = PathBuf>,
    {
        let count = library.image_count();
        let mask = gtk4::Bitset::new_range(0, count);
        let selected = gtk4::Bitset::new_empty();
        for path in paths {
            if let Some(idx) = library.index_of_path(&path) {
                selected.add(idx);
            }
        }
        self.explicit = true;
        self.model.set_selection(&selected, &mask);
        let first_selected = gtk4::BitsetIter::init_first(&selected)
            .and_then(|(_, first)| library.entry_at(first))
            .map(|e| e.path());
        if !self.focus_path.as_deref().is_some_and(|p| {
            library
                .index_of_path(p)
                .is_some_and(|i| selected.contains(i))
        }) {
            self.focus_path = first_selected.clone().or_else(|| self.preview_path.clone());
        }
        if !self.anchor_path.as_deref().is_some_and(|p| {
            library
                .index_of_path(p)
                .is_some_and(|i| selected.contains(i))
        }) {
            self.anchor_path = first_selected;
        }
    }

    /// Plain navigation/click: replaces selection implicitly with `index`,
    /// updating preview, anchor, and focus.
    pub fn set_implicit_index(&mut self, library: &mut LibraryManager, index: Option<u32>) {
        let valid = index.filter(|&i| i < library.image_count());
        let path = valid.and_then(|i| library.entry_at(i).map(|e| e.path()));
        self.explicit = false;
        self.preview_path = path.clone();
        self.anchor_path = path.clone();
        self.focus_path = path;
        library.selected_index = valid;
        let count = library.image_count();
        let mask = gtk4::Bitset::new_range(0, count);
        let selected = gtk4::Bitset::new_empty();
        if let Some(idx) = valid {
            selected.add(idx);
        }
        self.model.set_selection(&selected, &mask);
    }

    /// Plain click on a path: replaces implicit selection without moving
    /// preview if `update_preview` is false, or updating both if true.
    pub fn set_implicit_path(
        &mut self,
        library: &mut LibraryManager,
        path: &Path,
        update_preview: bool,
    ) {
        let index = library.index_of_path(path);
        self.explicit = false;
        if let Some(idx) = index {
            let owned = path.to_path_buf();
            self.anchor_path = Some(owned.clone());
            self.focus_path = Some(owned.clone());
            if update_preview {
                self.preview_path = Some(owned);
                library.selected_index = Some(idx);
            }
            let count = library.image_count();
            let mask = gtk4::Bitset::new_range(0, count);
            let selected = gtk4::Bitset::new_empty();
            selected.add(idx);
            self.model.set_selection(&selected, &mask);
        } else {
            self.anchor_path = None;
            self.focus_path = None;
            self.model.unselect_all();
        }
    }

    /// Step or update preview cursor (e.g. `Alt+Left/Right`, folder load,
    /// Compare/Table return). In explicit mode, preserves explicit marks and
    /// anchor while updating focus to the previewed row; in implicit mode,
    /// moves implicit selection and anchor with preview.
    pub fn set_preview_index(&mut self, library: &mut LibraryManager, index: Option<u32>) {
        let valid = index.filter(|&i| i < library.image_count());
        let path = valid.and_then(|i| library.entry_at(i).map(|e| e.path()));
        self.preview_path = path.clone();
        self.focus_path = path.clone();
        library.selected_index = valid;
        if !self.explicit {
            self.anchor_path = path;
            let count = library.image_count();
            let mask = gtk4::Bitset::new_range(0, count);
            let selected = gtk4::Bitset::new_empty();
            if let Some(idx) = valid {
                selected.add(idx);
            }
            self.model.set_selection(&selected, &mask);
        }
    }

    /// Ctrl-click or Ctrl+Space toggle on `index`: seeds from preview only if
    /// leaving implicit mode with an empty bitset, toggles `index`, sets
    /// `explicit = true` and `anchor_path`, without moving `preview_path`.
    pub fn toggle_index(&mut self, library: &LibraryManager, index: u32) -> bool {
        let Some(entry) = library.entry_at(index) else {
            return false;
        };
        if !self.explicit && self.model.selection().is_empty() {
            if let Some(preview_idx) = self.preview_index(library) {
                self.model.select_item(preview_idx, false);
            }
        }
        self.explicit = true;
        let path = entry.path();
        self.focus_path = Some(path.clone());
        self.anchor_path = Some(path);
        if self.model.is_selected(index) {
            self.model.unselect_item(index);
        } else {
            self.model.select_item(index, false);
        }
        true
    }

    /// Shift or Ctrl+Shift range from valid anchor (or fallback cursor) to
    /// `target` inclusive. Keeps a valid anchor stable; pins the fallback
    /// anchor if none was valid so subsequent Shift reversals work cleanly.
    pub fn select_range_to_index(
        &mut self,
        library: &LibraryManager,
        target: u32,
        union: bool,
    ) -> bool {
        if target >= library.image_count() {
            return false;
        }
        let valid_anchor = self
            .anchor_path
            .as_deref()
            .and_then(|p| library.index_of_path(p));
        let start = valid_anchor
            .or_else(|| self.preview_index(library))
            .or_else(|| self.focus_index(library))
            .unwrap_or(target);
        if valid_anchor.is_none() {
            self.anchor_path = library.entry_at(start).map(|e| e.path());
        }
        if union && !self.explicit && self.model.selection().is_empty() {
            if let Some(preview_idx) = self.preview_index(library) {
                self.model.select_item(preview_idx, false);
            }
        }
        self.explicit = true;
        self.focus_path = library.entry_at(target).map(|e| e.path());
        let lo = start.min(target);
        let len = start.abs_diff(target) + 1;
        self.model.select_range(lo, len, !union);
        true
    }

    /// Ctrl+A: marks all currently loaded rows without moving preview.
    pub fn select_all(&mut self, library: &LibraryManager) {
        if library.image_count() == 0 {
            return;
        }
        self.explicit = true;
        self.model.select_all();
    }

    /// Escape / Clear: exits explicit selection (including explicit zero) and
    /// restores implicit selection on the current preview cursor.
    pub fn clear_explicit(&mut self, library: &LibraryManager) -> bool {
        if !self.explicit {
            return false;
        }
        self.explicit = false;
        let preview_idx = self.preview_index(library);
        let preview_path = preview_idx
            .and_then(|i| library.entry_at(i))
            .map(|e| e.path());
        self.anchor_path = preview_path.clone();
        self.focus_path = preview_path;
        let count = library.image_count();
        let mask = gtk4::Bitset::new_range(0, count);
        let selected = gtk4::Bitset::new_empty();
        if let Some(idx) = preview_idx {
            selected.add(idx);
        }
        self.model.set_selection(&selected, &mask);
        true
    }

    /// Full reset on folder/bench/root/new-search scope switch.
    pub fn reset_for_scope_change(&mut self) {
        self.explicit = false;
        self.preview_path = None;
        self.anchor_path = None;
        self.focus_path = None;
        self.model.unselect_all();
    }
}

pub struct AppState {
    pub library: LibraryManager,
    pub settings: AppSettings,
    pub sort_order: SortOrder,
    pub library_index: Option<Arc<LibraryIndex>>,
    pub library_index_error: Option<String>,
    /// The kept originals of edited pictures, unless there is no Pictures
    /// folder to keep them in.
    pub originals: Option<Arc<crate::edit::vault::Vault>>,
    pub tags: Option<Arc<crate::tags::TagDatabase>>,
    pub tags_error: Option<String>,
    /// Set when moving bucket membership out of tags failed (Phase 4); the
    /// databases were left as they were.
    pub bucket_migration_error: Option<String>,
    pub bucket_migration_pending: bool,
    pub ops: crate::ops::queue::OpQueue,
    pub selection: BrowseSelection,
    pub scope: ViewScope,
    pub previous_scope: Option<ViewScope>,
    pub compare_return_target: CompareReturnTarget,
    pub disabled_folders: Vec<PathBuf>,
    pub recent_routing_folders: Vec<PathBuf>,
    pub write_exclusions: crate::file_jobs::DisabledPaths,
    pub bucket_members: Option<(i64, HashSet<PathBuf>)>,
    pub collections: Vec<crate::library_index::Collection>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum ViewScope {
    Folder(PathBuf),
    Collection(i64),
    Duplicates,
    #[default]
    Search,
    Compare,
    Table,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum CompareReturnTarget {
    Edit,
    #[default]
    Viewer,
    Table,
}

impl AppState {
    pub fn new(ops: crate::ops::queue::OpQueue) -> Self {
        let settings = AppSettings::load();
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
        // A test that edits brings its own folder; none may reach a real one.
        let originals = (!cfg!(test))
            .then(|| Arc::new(crate::edit::vault::Vault::new(AppSettings::originals_dir())));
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
            originals,
            tags,
            tags_error,
            bucket_migration_error,
            bucket_migration_pending,
            ops,
            selection: BrowseSelection::new(),
            scope: ViewScope::default(),
            previous_scope: None,
            compare_return_target: CompareReturnTarget::Viewer,
            disabled_folders,
            recent_routing_folders: Vec::new(),
            write_exclusions,
            bucket_members: None,
            collections: Vec::new(),
        }
    }
}

impl AppState {
    pub fn is_bench(&self, id: i64) -> bool {
        id == crate::buckets::UNDECIDED || self.collections.iter().any(|bench| bench.id == id)
    }

    /// What bench `id` is called.
    pub fn bench_name(&self, id: i64) -> String {
        if id == crate::buckets::UNDECIDED {
            return "Undecided".into();
        }
        let bench = self.collections.iter().find(|bench| bench.id == id);
        bench.map_or_else(|| "Bench".into(), |bench| bench.name.clone())
    }
}

/// Resolve only live, enabled paths in display order.
/// - Pointer action (`clicked = Some(path)`): if `path` is inside the active
///   explicit selection, returns the explicit set in display order; otherwise
///   acts on `path` alone.
/// - Keyboard / default action (`clicked = None`): if `selection.explicit` is
///   true, returns the live selected rows (possibly empty for explicit zero,
///   never falling back to preview); otherwise returns the previewed image.
pub(crate) fn resolve_targets(state: &AppState, clicked: Option<&Path>) -> Vec<PathBuf> {
    let enabled = |path: &Path| {
        !state
            .disabled_folders
            .iter()
            .any(|folder| path.starts_with(folder))
    };
    let use_selection = match clicked {
        Some(path) => state.selection.is_marked_path(&state.library, path),
        None => state.selection.explicit,
    };
    if use_selection {
        return state
            .selection
            .selected_paths_in_order(&state.library, &state.disabled_folders);
    }
    clicked
        .map(Path::to_path_buf)
        .or_else(|| {
            state
                .selection
                .preview_index(&state.library)
                .and_then(|idx| state.library.entry_at(idx))
                .map(|entry| entry.path())
        })
        .filter(|path| enabled(path))
        .into_iter()
        .collect()
}
