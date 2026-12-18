use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use gtk4::gio;
use gtk4::prelude::*;
use gtk4::subclass::prelude::*;
use std::path::{Path, PathBuf};

#[cfg(test)]
use crate::config::AppSettings;
use crate::config::FolderMode;
use crate::library_index::{BasicImageInfo, Collection, IndexedImage, LibraryIndex};
use crate::model::library::{CachedImageData, RawImageEntry};
use crate::model::{ImageEntry, LibraryManager};
use crate::thumbnails::worker::ThumbnailWorkerResponse;
use crate::thumbnails::ThumbnailWorker;
use crate::ui::collection_dialogs::{
    show_change_color_dialog, show_new_collection_dialog, show_rename_collection_dialog,
};
use crate::ui::filmstrip::FilmstripPane;
use crate::ui::ops_indicator::OpsIndicator;
use crate::ui::sidebar::SidebarPane;
use crate::ui::split_view::SplitView;
use crate::ui::state::{AppState, CompareReturnTarget, ViewScope};
use crate::ui::viewer::{ViewerPane, ZoomMode};

mod add_edit;
mod background_indexing;
pub(crate) mod bench_edit;
/// Scripted sessions for `tools/baseline.py`; never in a shipped build.
#[cfg(feature = "bench-script")]
pub(crate) mod bench_script;
mod bucket_repeat;
mod bucket_sidebar;
mod bucket_startup;
pub(crate) mod comfy_controller;
mod compare_controller;
mod file_jobs_controller;
mod go_to;
mod library_root;
mod location;
pub(crate) mod mode_header;
mod outside_notice;
mod picture_edit;
mod rename_sheet;
mod root_watch;
mod workbench_sidebar;
/// Gets Compare's survivors when someone else opened it (Find Copies).
type CompareDone = Box<dyn FnOnce(Vec<PathBuf>)>;
pub(crate) use compare_controller::file_actions_blocked;
use compare_controller::is_comparing;
pub(crate) use workbench_sidebar::WorkPathKind;
#[cfg(test)]
mod gtk_tests;
mod replace_controller;
mod search_controller;
mod similar_controller;
mod table_controller;
mod table_workbench;
mod tag_controller;
pub(crate) mod transfer;

// ---------------------------------------------------------------------------
// Shared application state (main thread only, Rc<RefCell<>>)
// ---------------------------------------------------------------------------

/// The least viewer width a docked Library sidebar leaves.
const VIEWER_MIN_WIDTH: i32 = 768;

#[derive(Clone, Copy)]
pub(crate) struct SidePanels {
    outer_shown: bool,
    inner_shown: bool,
    outer_collapsed: bool,
    inner_collapsed: bool,
    width: i32,
}

pub type OpenFolderCallback = Rc<dyn Fn(PathBuf)>;
pub type RefreshCollectionsCallback = Rc<dyn Fn()>;

pub(super) fn apply_scope_to_sidebar(scope: &ViewScope, sidebar: &SidebarPane) {
    workbench_sidebar::select_scope(&sidebar.imp().workbench_list, scope);
    match scope {
        ViewScope::Workbench(_) => {
            sidebar.clear_folder_selection();
            sidebar.clear_collection_selection();
        }
        ViewScope::Folder(path) => {
            // A folder can open without its row: neither the last bucket's
            // row nor another folder's may look open, or ignore a click.
            sidebar.clear_collection_selection();
            sidebar.clear_folder_selection();
            sidebar.select_folder(path);
        }
        ViewScope::Collection(id) => {
            sidebar.clear_folder_selection();
            sidebar.set_collection_selected(*id);
        }
        ViewScope::Duplicates | ViewScope::Search | ViewScope::Compare | ViewScope::Table => {
            sidebar.clear_collection_selection();
        }
    }
}

/// True while the folder load that took `token` still owns the view. The path
/// alone is not enough: opening A, B, then A again leaves two loads of A.
fn is_active_folder_load(state: &AppState, path: &Path, token: u64) -> bool {
    matches!(&state.scope, ViewScope::Folder(scope_path) if scope_path == path)
        && state.library.is_current_load(path, token)
}

/// Look prototype: Sort, then the filters, in one menu. A filter here adds
/// the same chip as typing it (option A), so what is active always shows.
/// `▦ Table Alt+T` (D58): a flat 26 px button in neutral ink. Its key cap
/// gives way first when the filmstrip column narrows; it never shows a
/// count, so the bar never reflows.
fn build_table_entry() -> gtk4::Button {
    let variant = |keycap: bool| {
        let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        row.append(&gtk4::Image::from_icon_name("sharpr-table-symbolic"));
        row.append(&gtk4::Label::new(Some("Table")));
        if keycap {
            row.append(&crate::ui::look::keycap("Alt+T"));
        }
        row.upcast::<gtk4::Widget>()
    };
    let content = crate::ui::adaptive::AdaptiveBin::new(&[variant(true), variant(false)]);
    let button = gtk4::Button::new();
    button.set_child(Some(&content));
    button.add_css_class("flat");
    button.add_css_class("sharpr-table-entry");
    button.update_property(&[gtk4::accessible::Property::Label("Table")]);
    button.set_tooltip_text(Some("Nothing to put on the table"));
    button.set_sensitive(false);
    button.connect_clicked(|button| {
        let _ = button.activate_action("win.table", None);
    });
    button
}

fn sort_and_filter_menu(sort: &gio::MenuModel) -> gio::Menu {
    let menu = gio::Menu::new();
    menu.append_section(None, sort);
    let filters = gio::Menu::new();
    for (label, word) in [
        ("Landscape", "landscape"),
        ("Portrait", "portrait"),
        ("Square", "square"),
        ("16:9", "16:9"),
        ("Not 16:9", "-16:9"),
        ("Narrower than 16:9", "<16:9"),
        ("Wider than 16:9", ">16:9"),
        ("4K and Larger", "4k"),
        ("Below 4K", "<4k"),
        ("Looks Upscaled", "upscaled"),
    ] {
        let item = gio::MenuItem::new(Some(label), None);
        item.set_action_and_target_value(Some("win.add-filter-chip"), Some(&word.to_variant()));
        if word == "<4k" {
            item.set_icon(&gio::ThemedIcon::new("sharpr-below-4k-symbolic"));
        }
        filters.append_item(&item);
    }
    menu.append_section(Some("Filter"), &filters);
    menu
}

/// True while a text field has keyboard focus. Single-key shortcuts then leave
/// the key to the text field, so Delete never trashes images while editing text.
fn text_input_has_focus(widget: &gtk4::Widget) -> bool {
    widget
        .downcast_ref::<gtk4::Window>()
        .and_then(gtk4::prelude::GtkWindowExt::focus)
        .is_some_and(|focus| focus.is::<gtk4::Text>() || focus.is::<gtk4::SearchEntry>())
}

fn search_terms(query: &str) -> Vec<String> {
    query
        .split_whitespace()
        .map(|term| term.trim().to_lowercase())
        .filter(|term| !term.is_empty())
        .collect()
}

fn collections_for_sidebar(state: &AppState) -> Vec<Collection> {
    state.collections.clone()
}

fn flatten_collection_paths(collections: &[Collection]) -> Vec<(i64, String)> {
    let mut out = Vec::with_capacity(collections.len());
    visit_collection_paths(collections, " > ", |bucket, _, label| {
        out.push((bucket.id, label.to_owned()))
    });
    out
}

/// Visit each bucket once in display order. Keep the parent path separate so
/// the finder never needs to parse a name or rescan the tree for each row.
fn visit_collection_paths(
    collections: &[Collection],
    separator: &str,
    mut visit: impl FnMut(&Collection, &str, &str),
) {
    let mut by_parent: HashMap<Option<i64>, Vec<&Collection>> = HashMap::new();
    for collection in collections {
        by_parent
            .entry(collection.parent_id)
            .or_default()
            .push(collection);
    }
    for children in by_parent.values_mut() {
        children.sort_by_cached_key(|c| c.name.to_lowercase());
    }
    let mut stack = vec![(
        by_parent.remove(&None).unwrap_or_default().into_iter(),
        String::new(),
    )];
    while let Some((siblings, prefix)) = stack.last_mut() {
        let Some(child) = siblings.next() else {
            stack.pop();
            continue;
        };
        let label = if prefix.is_empty() {
            child.name.clone()
        } else {
            format!("{prefix}{separator}{}", child.name)
        };
        visit(child, prefix, &label);
        if let Some(children) = by_parent.remove(&Some(child.id)) {
            stack.push((children.into_iter(), label));
        }
    }
}

struct MetadataIndexResult {
    path: PathBuf,
    width: u32,
    height: u32,
}

struct VirtualMetadataResult {
    path: PathBuf,
    cached: CachedImageData,
}

enum FolderOpenResult {
    /// Immediately-available rows from the DB before filesystem reconciliation.
    Cached {
        rows: Vec<crate::library_index::IndexedImage>,
    },
    /// Final reconciled rows after filesystem scan + DB upsert.
    Indexed {
        rows: Vec<crate::library_index::IndexedImage>,
        metadata_pending: Vec<BasicImageInfo>,
        stale_removed: usize,
        basic_count: usize,
    },
    Raw {
        entries: Vec<RawImageEntry>,
        index_error: Option<String>,
    },
}

/// Work waiting for the running file jobs to end.
pub(crate) type AfterFileJobs = Box<dyn FnOnce(&SharprWindow)>;

pub(crate) fn path_is_disabled(path: &std::path::Path, disabled_folders: &[PathBuf]) -> bool {
    disabled_folders
        .iter()
        .any(|folder| path.starts_with(folder))
}

/// Keeps the paths under one of the library's roots (all of them when there
/// are none) and outside its disabled folders.
pub(super) fn filter_paths_for_library(
    paths: Vec<PathBuf>,
    roots: &[PathBuf],
    disabled_folders: &[PathBuf],
) -> Vec<PathBuf> {
    paths
        .into_iter()
        .filter(|path| crate::buckets::visible(path, roots, disabled_folders))
        .collect()
}

fn start_metadata_indexer(
    index: Arc<LibraryIndex>,
    folder: PathBuf,
    pending: Vec<BasicImageInfo>,
    state: Rc<RefCell<AppState>>,
) {
    crate::bench_event!(
        "index.metadata.queue",
        serde_json::json!({
            "folder": folder.display().to_string(),
            "count": pending.len(),
        }),
    );
    if pending.is_empty() {
        return;
    }

    let (tx, rx) = async_channel::unbounded::<MetadataIndexResult>();
    let worker_folder = folder.clone();
    rayon::spawn(move || {
        let started = Instant::now();
        if index.is_folder_ignored(&worker_folder).unwrap_or(false) {
            crate::bench_event!(
                "index.metadata.skip",
                serde_json::json!({
                    "folder": worker_folder.display().to_string(),
                    "reason": "disabled_folder",
                }),
            );
            return;
        }
        let total = pending.len();
        let mut completed = 0usize;
        for info in pending {
            match crate::export::oriented_source_dimensions(&info.path) {
                Ok((width, height)) => {
                    let quality = crate::quality::scorer::score_file_info(Some((width, height)));
                    if index
                        .update_image_metadata(&info.path, width, height, quality.class)
                        .is_ok()
                    {
                        completed += 1;
                        let _ = tx.send_blocking(MetadataIndexResult {
                            path: info.path,
                            width,
                            height,
                        });
                    }
                }
                Err(err) => {
                    let _ = index.mark_image_error(&info.path, &err.to_string());
                }
            }
        }
        crate::bench_event!(
            "index.metadata.finish",
            serde_json::json!({
                "folder": worker_folder.display().to_string(),
                "completed": completed,
                "total": total,
                "duration_ms": crate::bench::duration_ms(started),
            }),
        );
    });

    glib::MainContext::default().spawn_local(async move {
        while let Ok(result) = rx.recv().await {
            let mut st = state.borrow_mut();
            if st.library.current_folder.as_deref() == Some(folder.as_path()) {
                st.library
                    .update_entry_metadata(&result.path, result.width, result.height);
            }
        }
    });
}

fn start_raw_dimension_hydrator(
    paths: Vec<PathBuf>,
    folder: PathBuf,
    state: Rc<RefCell<AppState>>,
) {
    if paths.is_empty() {
        return;
    }
    crate::bench_event!(
        "folder.raw_scan.hydrate.start",
        serde_json::json!({
            "folder": folder.display().to_string(),
            "count": paths.len(),
        }),
    );
    let (tx, rx) = async_channel::unbounded::<MetadataIndexResult>();
    let folder_worker = folder.clone();
    rayon::spawn(move || {
        let started = Instant::now();
        let total = paths.len();
        let mut completed = 0usize;
        for path in paths {
            if let Ok((width, height)) = crate::export::oriented_source_dimensions(&path) {
                completed += 1;
                let _ = tx.send_blocking(MetadataIndexResult {
                    path,
                    width,
                    height,
                });
            }
        }
        crate::bench_event!(
            "folder.raw_scan.hydrate.finish",
            serde_json::json!({
                "folder": folder_worker.display().to_string(),
                "completed": completed,
                "total": total,
                "duration_ms": crate::bench::duration_ms(started),
            }),
        );
    });

    glib::MainContext::default().spawn_local(async move {
        while let Ok(result) = rx.recv().await {
            let mut st = state.borrow_mut();
            if st.library.current_folder.as_deref() == Some(folder.as_path()) {
                st.library
                    .update_entry_metadata(&result.path, result.width, result.height);
            }
        }
    });
}

/// Tests make the export worker exit without a report, as a crash would.
#[cfg(test)]
pub(crate) static EXPORT_WORKER_VANISHES: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// The line under the search box: coverage and strength, the selection
/// count, "Add to Bucket…", and "Show More".
#[derive(Clone)]
pub struct SearchStatus {
    pub bar: gtk4::Box,
    pub label: gtk4::Label,
    pub selected: gtk4::Label,
    pub add: gtk4::Button,
    pub more: gtk4::Button,
}

pub(super) fn load_virtual_async(state: &Rc<RefCell<AppState>>, paths: &[PathBuf]) {
    let paths: Vec<PathBuf> = {
        let st = state.borrow();
        paths
            .iter()
            .filter(|path| !path_is_disabled(path, &st.disabled_folders))
            .cloned()
            .collect()
    };
    let (generation, pending) = {
        let mut st = state.borrow_mut();
        st.library.load_virtual(&paths)
    };
    if pending.is_empty() {
        return;
    }

    let (tx, rx) = async_channel::bounded::<Vec<VirtualMetadataResult>>(16);
    let _ = std::thread::Builder::new()
        .name("virtual-metadata".into())
        .spawn(move || {
            let started = Instant::now();
            let total = pending.len();
            let mut cache = rustc_hash::FxHashMap::default();
            let mut batch = Vec::with_capacity(256);
            for path in pending {
                let cached = LibraryManager::cached_image_data_static(&path, &mut cache);
                batch.push(VirtualMetadataResult { path, cached });
                if batch.len() >= 256 {
                    let send_batch = std::mem::replace(&mut batch, Vec::with_capacity(256));
                    if tx.send_blocking(send_batch).is_err() {
                        return;
                    }
                }
            }
            if !batch.is_empty() {
                let _ = tx.send_blocking(batch);
            }
            crate::bench_event!(
                "virtual_view.metadata.finish",
                serde_json::json!({
                    "total": total,
                    "duration_ms": crate::bench::duration_ms(started),
                }),
            );
        });

    let state_rx = state.clone();
    glib::MainContext::default().spawn_local(async move {
        while let Ok(batch) = rx.recv().await {
            let mut st = state_rx.borrow_mut();
            if st.library.current_folder.is_none() && st.library.virtual_generation == generation {
                for result in batch {
                    st.library
                        .apply_cached_image_data(&result.path, result.cached);
                }
            } else {
                break;
            }
        }
    });
}

// ---------------------------------------------------------------------------
// GObject subclass
// ---------------------------------------------------------------------------

mod imp {
    use super::*;
    use crate::thumbnails::worker::{SharpnessResult, ThumbnailWorkerResponse};
    use async_channel::Receiver;

    pub struct SharprWindow {
        pub(super) transfers: transfer::Transfers,
        pub state: Rc<RefCell<AppState>>,
        pub viewer: RefCell<Option<ViewerPane>>,
        pub thumbnail_worker: RefCell<Option<ThumbnailWorker>>,
        pub metadata_worker: RefCell<Option<crate::image_pipeline::worker::MetadataWorker>>,
        // Cloned receiver so the async task can hold it.
        pub result_rx: RefCell<Option<Receiver<ThumbnailWorkerResponse>>>,
        pub sharpness_result_rx: RefCell<Option<Receiver<SharpnessResult>>>,
        pub global_thumbnail_op: RefCell<Option<crate::ops::queue::OpHandle>>,
        /// The receipt line at the foot of the viewer (D58).
        pub receipt_line: RefCell<Option<crate::ui::receipt::ReceiptLine>>,
        /// The in-window modal sheet host (D58).
        pub sheet_host: RefCell<Option<Rc<crate::ui::sheet_host::SheetHost>>>,
        pub sidebar: RefCell<Option<SidebarPane>>,
        pub filmstrip: RefCell<Option<FilmstripPane>>,
        pub inline_search_entry: RefCell<Option<gtk4::SearchEntry>>,
        pub pending_created_copy: RefCell<Option<PathBuf>>,
        pub search_overlay: RefCell<Option<gtk4::Box>>,
        pub search_button: RefCell<Option<gtk4::Button>>,
        pub active_search_pill: RefCell<Option<gtk4::Box>>,
        pub active_search_edit: RefCell<Option<gtk4::Button>>,
        pub active_search_label: RefCell<Option<gtk4::Label>>,
        pub search_status_pill: RefCell<Option<(String, bool)>>,
        pub search_restore_focus: RefCell<Option<glib::WeakRef<gtk4::Widget>>>,
        pub outside_bar: RefCell<Option<gtk4::Revealer>>,
        pub search_whole_library: RefCell<Option<gtk4::CheckButton>>,
        pub search_chips: RefCell<Option<gtk4::FlowBox>>,
        pub search_suggestions: RefCell<Option<gtk4::FlowBox>>,
        pub search_chip_bar: RefCell<Option<gtk4::Revealer>>,
        /// Cached rows can be visible while the folder worker is still reconciling them.
        pub folder_open_pending: Cell<Option<u64>>,
        /// Debounced GSettings save timer for `last_folder` updates so folder
        /// switching never blocks the GTK main thread on synchronous fsync.
        pub settings_save_source: RefCell<Option<glib::SourceId>>,
        pub bucket_open_generation: Cell<u64>,
        /// The bucket open whose membership is still loading. Searching then
        /// waits, because the filmstrip still shows the previous view.
        pub bucket_open_pending: Cell<Option<u64>>,
        /// A bucket whose members could not be read, and why (D58): its
        /// view says so rather than looking empty.
        pub bucket_open_error: RefCell<Option<(i64, String)>>,
        /// Why the last search could not use the visual index, for the
        /// filmstrip's state when nothing matched.
        pub search_index_note: RefCell<Option<String>>,
        /// Increases whenever a search session starts (a browse snapshot is taken).
        pub browse_session: Cell<u64>,
        pub inline_search_generation: Cell<u64>,
        pub browse_generation: Arc<std::sync::atomic::AtomicU64>,
        pub(super) browse_worker: search_controller::BrowseWorker,
        pub inline_search_suppressed: Cell<bool>,
        pub(super) browse_snapshot: RefCell<Option<search_controller::BrowseSnapshot>>,
        pub(super) browse_options: RefCell<search_controller::BrowseOptions>,
        pub presentation_mode: Cell<bool>,
        pub(super) presentation_panels: RefCell<Option<SidePanels>>,
        pub presentation_header: RefCell<Option<gtk4::HeaderBar>>,
        pub(super) mode_header: RefCell<Option<mode_header::ModeHeader>>,
        /// `Table Alt+T` on the filmstrip's bar (D58), and whether its
        /// state is due for a refresh.
        pub(super) table_entry: RefCell<Option<gtk4::Button>>,
        pub(super) browse_entries_pending: Cell<bool>,
        /// Look prototype: the last pointer position, where pickers open.
        pub last_pointer: Cell<Option<(f64, f64)>>,
        pub presentation_outer_split: RefCell<Option<SplitView>>,
        pub presentation_inner_split: RefCell<Option<SplitView>>,
        pub(super) table: RefCell<Option<Rc<table_controller::TableController>>>,
        pub compare_page: RefCell<Option<crate::ui::compare_page::ComparePage>>,
        pub content_stack: RefCell<Option<gtk4::Stack>>,
        pub open_folder_cb: RefCell<Option<OpenFolderCallback>>,
        /// File-system monitors and the debounce for changes under the roots.
        pub(super) root_watch: RefCell<root_watch::RootWatch>,
        pub refresh_sidebar_collections_cb: RefCell<Option<RefreshCollectionsCallback>>,
        /// Background content fingerprinting (ROADMAP Phase 4).
        pub fingerprints: RefCell<Option<Rc<crate::fingerprint::Service>>>,
        /// Background visual-search indexing (ROADMAP Phase 5).
        pub visual_index: RefCell<Option<Arc<crate::visual_search::index::Service>>>,
        /// Measures real detail after each fingerprint pass (D48).
        pub detail_index: RefCell<Option<Arc<crate::detail_index::Service>>>,
        /// Turns search words into a query vector; set with `visual_index`.
        pub visual_searcher: RefCell<Option<crate::visual_search::search::Searcher>>,
        /// How many visual-search results to show; "Show More" raises it.
        pub visual_limit: Cell<usize>,
        /// Coverage and match strength of the current search, with "Show More".
        pub search_status: RefCell<Option<SearchStatus>>,
        /// The shown search results that match strongly, for "Add to Bucket…".
        pub search_strong: RefCell<Vec<PathBuf>>,
        /// The crop in progress in the viewer, if any (Phase 6).
        pub crop_session: RefCell<Option<crate::ui::crop_mode::CropSession>>,
        pub mask_session: RefCell<Option<crate::ui::mask_mode::MaskSession>>,
        /// Edit mode, while it is open.
        pub edit_session: RefCell<Option<crate::ui::edit_mode::EditSession>>,
        /// A picture changed during an edit; the library passes it asks for
        /// wait until the edit closes.
        pub scope_pass_waits: Cell<bool>,
        /// Cached LAN ComfyUI presets loaded off the GTK main thread (D59).
        pub comfy_presets: RefCell<Vec<crate::comfy::Preset>>,
        /// Counts crop requests; a preview that arrives after another
        /// request, or after the image changed, is dropped.
        pub crop_request: Cell<u64>,
        /// Counts mask-mode open requests to drop stale async previews.
        pub mask_request: Cell<u64>,
        /// A crop's preview is being prepared.
        pub crop_preparing: Cell<bool>,
        /// The file-operations worker, started by the first file action.
        pub(super) file_jobs: RefCell<Option<crate::file_jobs::Worker>>,
        pub(super) workbenches: workbench_sidebar::Controller,
        /// The open place, the breadcrumb and the way back.
        pub(super) location: location::Controller,
        pub(super) outside_moves: outside_notice::Controller,
        /// Files in a queued or running file job.
        pub(super) file_jobs_pending: RefCell<std::collections::HashSet<PathBuf>>,
        /// Work waiting for the file jobs on its paths to end.
        pub(super) file_jobs_waiting: RefCell<Vec<super::AfterFileJobs>>,
        /// Which side panels Compare hid, to show them again.
        pub(super) review_panels: Cell<Option<SidePanels>>,
        /// Who opened Compare and gets the survivors back instead of the
        /// browsing selection (Find Copies).
        pub compare_done: RefCell<Option<CompareDone>>,
        /// The last Replace with upgrade's results, for its Undo (D49).
        pub last_replaced: RefCell<Vec<crate::upgrade::Replaced>>,
    }

    impl Default for SharprWindow {
        fn default() -> Self {
            let (ops_queue, _ops_rx) = crate::ops::queue::new_queue();
            let browse_generation = Arc::new(std::sync::atomic::AtomicU64::new(0));
            let browse_worker = search_controller::BrowseWorker::new(browse_generation.clone());
            Self {
                state: Rc::new(RefCell::new(AppState::new(ops_queue))),
                viewer: RefCell::new(None),
                thumbnail_worker: RefCell::new(None),
                metadata_worker: RefCell::new(None),
                result_rx: RefCell::new(None),
                sharpness_result_rx: RefCell::new(None),
                global_thumbnail_op: RefCell::new(None),
                receipt_line: RefCell::new(None),
                transfers: Default::default(),
                sheet_host: RefCell::new(None),
                sidebar: RefCell::new(None),
                filmstrip: RefCell::new(None),
                inline_search_entry: RefCell::new(None),
                pending_created_copy: RefCell::new(None),
                search_overlay: RefCell::new(None),
                search_button: RefCell::new(None),
                active_search_pill: RefCell::new(None),
                active_search_edit: RefCell::new(None),
                active_search_label: RefCell::new(None),
                search_status_pill: RefCell::new(None),
                search_restore_focus: RefCell::new(None),
                outside_bar: RefCell::new(None),
                search_whole_library: RefCell::new(None),
                search_chips: RefCell::new(None),
                search_suggestions: RefCell::new(None),
                search_chip_bar: RefCell::new(None),
                folder_open_pending: Cell::new(None),
                settings_save_source: RefCell::new(None),
                bucket_open_generation: Cell::new(0),
                bucket_open_pending: Cell::new(None),
                bucket_open_error: RefCell::new(None),
                search_index_note: RefCell::new(None),
                browse_session: Cell::new(0),
                inline_search_generation: Cell::new(0),
                browse_generation,
                browse_worker,
                inline_search_suppressed: Cell::new(false),
                browse_snapshot: RefCell::new(None),
                browse_options: RefCell::new(Default::default()),
                presentation_mode: Cell::new(false),
                presentation_panels: RefCell::new(None),
                presentation_header: RefCell::new(None),
                mode_header: RefCell::new(None),
                table_entry: RefCell::new(None),
                browse_entries_pending: Cell::new(false),
                last_pointer: Cell::new(None),
                presentation_outer_split: RefCell::new(None),
                presentation_inner_split: RefCell::new(None),
                table: RefCell::new(None),
                compare_page: RefCell::new(None),
                content_stack: RefCell::new(None),
                open_folder_cb: RefCell::new(None),
                root_watch: RefCell::default(),
                refresh_sidebar_collections_cb: RefCell::new(None),
                fingerprints: RefCell::new(None),
                visual_index: RefCell::new(None),
                detail_index: RefCell::new(None),
                visual_searcher: RefCell::new(None),
                visual_limit: Cell::new(crate::visual_search::search::PAGE),
                search_status: RefCell::new(None),
                search_strong: RefCell::new(Vec::new()),
                crop_session: RefCell::new(None),
                mask_session: RefCell::new(None),
                edit_session: RefCell::new(None),
                scope_pass_waits: Cell::new(false),
                comfy_presets: RefCell::new(Vec::new()),
                crop_request: Cell::new(0),
                mask_request: Cell::new(0),
                crop_preparing: Cell::new(false),
                file_jobs: RefCell::new(None),
                workbenches: Default::default(),
                location: Default::default(),
                outside_moves: Default::default(),
                file_jobs_pending: RefCell::new(Default::default()),
                file_jobs_waiting: RefCell::new(Vec::new()),
                review_panels: Cell::new(None),
                compare_done: RefCell::new(None),
                last_replaced: RefCell::new(Vec::new()),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for SharprWindow {
        const NAME: &'static str = "SharprWindow";
        type Type = super::SharprWindow;
        type ParentType = gtk4::ApplicationWindow;
    }

    impl ObjectImpl for SharprWindow {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().setup();
        }
    }

    impl WidgetImpl for SharprWindow {}
    impl WindowImpl for SharprWindow {}
    impl ApplicationWindowImpl for SharprWindow {}
}

glib::wrapper! {
    pub struct SharprWindow(ObjectSubclass<imp::SharprWindow>)
        @extends gtk4::ApplicationWindow,
                 gtk4::Window,
                 gtk4::Widget,
        @implements gio::ActionGroup, gio::ActionMap, gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget, gtk4::Native, gtk4::Root, gtk4::ShortcutManager;
}

impl SharprWindow {
    pub fn new(app: &gtk4::Application) -> Self {
        app.set_accels_for_action("win.show-help-overlay", &["<Control>question"]);
        glib::Object::builder().property("application", app).build()
    }

    pub fn app_state(&self) -> std::rc::Rc<std::cell::RefCell<AppState>> {
        self.imp().state.clone()
    }

    pub(super) fn prompt_transfer_to_folder(&self, paths: Vec<PathBuf>, moving: bool) {
        let win_weak = self.downgrade();
        let dialog = gtk4::FileDialog::new();
        dialog.set_title(if moving {
            "Move to Folder"
        } else {
            "Copy to Folder"
        });
        dialog.select_folder(Some(self), None::<&gio::Cancellable>, move |result| {
            let Ok(file) = result else { return };
            let Some(dest_dir) = file.path() else { return };
            let Some(win) = win_weak.upgrade() else {
                return;
            };
            if moving {
                win.move_to_folder(paths, dest_dir);
            } else {
                win.copy_to_folder(paths, dest_dir);
            }
        });
    }

    pub fn show_created_copy(&self, output: PathBuf) {
        let Some(folder) = output.parent().map(Path::to_path_buf) else {
            return;
        };
        *self.imp().pending_created_copy.borrow_mut() = Some(output);
        self.imp().browse_snapshot.borrow_mut().take();
        self.imp().state.borrow_mut().library.current_folder = None;
        if let Some(open) = self.imp().open_folder_cb.borrow().as_ref() {
            open(folder);
        }
    }

    pub(crate) fn imp_viewer(&self) -> Option<crate::ui::viewer::ViewerPane> {
        self.imp().viewer.borrow().clone()
    }

    /// Modes need an empty canvas even when the wide layout normally keeps
    /// its sidebars visible. Preserve their state for returning to browsing.
    pub(crate) fn hide_side_panels(&self) -> SidePanels {
        let outer = self
            .imp()
            .presentation_outer_split
            .borrow()
            .clone()
            .unwrap();
        let inner = self
            .imp()
            .presentation_inner_split
            .borrow()
            .clone()
            .unwrap();
        let saved = SidePanels {
            outer_shown: outer.shows_sidebar(),
            inner_shown: inner.shows_sidebar(),
            outer_collapsed: outer.is_collapsed(),
            inner_collapsed: inner.is_collapsed(),
            width: self.width(),
        };
        inner.suspend();
        outer.suspend();
        saved
    }

    /// Edit keeps the filmstrip and gives up only the library sidebar.
    pub(crate) fn hide_library_sidebar(&self) -> SidePanels {
        let split = |cell: &RefCell<Option<SplitView>>| cell.borrow().clone().unwrap();
        let outer = split(&self.imp().presentation_outer_split);
        let inner = split(&self.imp().presentation_inner_split);
        let saved = SidePanels {
            outer_shown: outer.shows_sidebar(),
            inner_shown: inner.shows_sidebar(),
            outer_collapsed: outer.is_collapsed(),
            inner_collapsed: inner.is_collapsed(),
            width: self.width(),
        };
        outer.suspend();
        saved
    }

    pub(crate) fn restore_side_panels(&self, saved: SidePanels) {
        // A resize during the mode must restore the current adaptive layout.
        let resized = saved.width != self.width();
        if let Some(inner) = self.imp().presentation_inner_split.borrow().as_ref() {
            if resized {
                inner.refit();
            } else {
                inner.set_collapsed(saved.inner_collapsed);
            }
            if !resized || inner.is_collapsed() {
                inner.set_show_sidebar(saved.inner_shown);
            }
        }
        if let Some(outer) = self.imp().presentation_outer_split.borrow().as_ref() {
            if resized {
                outer.refit();
            } else {
                outer.set_collapsed(saved.outer_collapsed);
                outer.set_show_sidebar(saved.outer_shown);
            }
        }
    }

    pub(crate) fn set_crop_session(&self, session: Option<crate::ui::crop_mode::CropSession>) {
        *self.imp().crop_session.borrow_mut() = session;
    }

    /// The crop in progress, if any.
    pub fn crop_session(&self) -> Option<crate::ui::crop_mode::CropSession> {
        self.imp().crop_session.borrow().clone()
    }

    pub(crate) fn set_mask_session(&self, session: Option<crate::ui::mask_mode::MaskSession>) {
        *self.imp().mask_session.borrow_mut() = session;
    }

    /// The ComfyUI mask session in progress, if any.
    pub fn mask_session(&self) -> Option<crate::ui::mask_mode::MaskSession> {
        self.imp().mask_session.borrow().clone()
    }

    pub(crate) fn set_edit_session(&self, session: Option<crate::ui::edit_mode::EditSession>) {
        let closed = session.is_none();
        *self.imp().edit_session.borrow_mut() = session;
        if closed && self.imp().scope_pass_waits.take() {
            self.library_scope_changed();
        }
    }

    /// Edit mode, if it is open.
    pub fn edit_session(&self) -> Option<crate::ui::edit_mode::EditSession> {
        self.imp().edit_session.borrow().clone()
    }

    /// Look prototype: a compact picker beside the pointer, Eagle-style (I7),
    /// or in the middle of the window when the pointer hasn't moved. It
    /// closes on a click away and is discarded when closed.
    pub(crate) fn popover_at_pointer(&self, child: &impl IsA<gtk4::Widget>) -> gtk4::Popover {
        let host = self.child().expect("window content");
        let (x, y) = self
            .imp()
            .last_pointer
            .get()
            .unwrap_or((self.width() as f64 / 2.0, self.height() as f64 / 2.0));
        let at = self
            .compute_point(&host, &gtk4::graphene::Point::new(x as f32, y as f32))
            .unwrap_or_else(|| gtk4::graphene::Point::new(x as f32, y as f32));
        let popover = self.popover_at(
            child,
            &host,
            &gdk4::Rectangle::new(at.x() as i32, at.y() as i32, 1, 1),
        );
        let weak = self.downgrade();
        popover.connect_closed(move |popover| {
            if let Some(win) = weak.upgrade() {
                win.restore_browse_focus_after_popover(popover.upcast_ref());
            }
        });
        popover
    }

    /// Returns focus to the filmstrip after a Browse popover closes unless a
    /// modal sheet, mode, search overlay, sidebar overlay, or another popover
    /// already took over.
    pub(crate) fn restore_browse_focus_after_popover(&self, closing: &gtk4::Widget) {
        if !self.is_mapped() || !self.browse_live() || self.search_overlay_visible() {
            return;
        }
        if self
            .imp()
            .presentation_outer_split
            .borrow()
            .as_ref()
            .is_some_and(|split| split.is_collapsed() && split.shows_sidebar())
        {
            return;
        }
        let focus = gtk4::prelude::GtkWindowExt::focus(self);
        let in_other_popover = focus.as_ref().is_some_and(|w| {
            w.ancestor(gtk4::Popover::static_type())
                .is_some_and(|p| p != *closing)
        });
        if in_other_popover {
            return;
        }
        if let Some(filmstrip) = self
            .imp()
            .filmstrip
            .borrow()
            .as_ref()
            .filter(|strip| strip.is_mapped())
        {
            filmstrip.take_focus();
        }
    }

    fn popover_at(
        &self,
        child: &impl IsA<gtk4::Widget>,
        host: &impl IsA<gtk4::Widget>,
        rect: &gdk4::Rectangle,
    ) -> gtk4::Popover {
        let popover = gtk4::Popover::new();
        popover.set_has_arrow(false);
        popover.add_css_class("sharpr-picker");
        popover.set_child(Some(child));
        popover.set_parent(host);
        popover.set_pointing_to(Some(rect));
        popover.connect_closed(|popover| {
            let popover = popover.clone();
            glib::idle_add_local_once(move || popover.unparent());
        });
        popover.popup();
        popover
    }

    /// Look prototype: the monospace face for the whole interface, not only
    /// numbers. On by default; `SHARPR_LOOK_MONO=numbers` turns it off.
    pub fn set_mono_everywhere(&self, on: bool) {
        if on {
            self.add_css_class("sharpr-mono-all");
        } else {
            self.remove_css_class("sharpr-mono-all");
        }
    }

    /// Exports `sources` in the chosen format in the background (D47). A
    /// progress receipt counts and can cancel; cancelling keeps finished
    /// images and leaves no partial file. The summary opens the folder, or
    /// lists failures. However the worker ends, even without a report, the
    /// progress receipt goes.
    pub(crate) fn allow_file_paths<'a>(&self, paths: impl IntoIterator<Item = &'a Path>) -> bool {
        let state = self.imp().state.borrow();
        if let Some(path) = paths
            .into_iter()
            .find(|path| path_is_disabled(path, &state.disabled_folders))
        {
            self.add_receipt(crate::ui::receipt::Receipt::new(&format!(
                "{} is inside a disabled folder",
                path.display()
            )));
            return false;
        }
        true
    }

    pub(crate) fn write_exclusions(&self) -> crate::file_jobs::DisabledPaths {
        let state = self.imp().state.borrow();
        state.write_exclusions.update(&state.disabled_folders);
        state.write_exclusions.clone()
    }

    pub fn start_export(
        &self,
        sources: Vec<PathBuf>,
        options: crate::export::batch::ExportOptions,
    ) {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        if !self.allow_file_paths(
            sources
                .iter()
                .map(PathBuf::as_path)
                .chain([options.destination.as_path()]),
        ) {
            return;
        }
        let disabled = self.write_exclusions();
        let total = sources.len();
        let cancel = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicUsize::new(0));
        let operation = self.imp().state.borrow().ops.add("Exporting images…");
        let progress = self.receipt_line().map(|line| {
            let cancel = cancel.clone();
            let done = done.clone();
            line.progress(
                &format!("Exporting {total} images…"),
                move || cancel.store(true, Ordering::Relaxed),
                move || {
                    let finished = done.load(Ordering::Relaxed);
                    Some(format!(
                        "Exporting {} of {total} images…",
                        (finished + 1).min(total)
                    ))
                },
            )
        });
        let (tx, rx) = async_channel::bounded(1);
        let destination = options.destination.clone();
        {
            let (cancel, done) = (cancel.clone(), done.clone());
            std::thread::spawn(move || {
                #[cfg(test)]
                if EXPORT_WORKER_VANISHES.load(Ordering::Relaxed) {
                    return;
                }
                // Export yields to browsing: lowest CPU and I/O priority.
                #[cfg(not(test))]
                crate::fingerprint::lower_thread_priority();
                let report = crate::export::batch::export_images_checked(
                    &sources,
                    &options,
                    &|| cancel.load(Ordering::Relaxed),
                    &|finished, _| done.store(finished, Ordering::Relaxed),
                    &|source| {
                        disabled.check(source.into_iter().chain([options.destination.as_path()]))
                    },
                );
                let _ = tx.send_blocking(report);
            });
        }
        let weak = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let report = rx.recv().await;
            // The progress receipt and its updater end here, report or not.
            drop(progress);
            let Ok(report) = report else {
                operation.fail("Export worker stopped");
                if let Some(win) = weak.upgrade() {
                    win.add_receipt(crate::ui::receipt::Receipt::new(&format!(
                        "Export stopped unexpectedly; files already written in {} stay",
                        destination.display()
                    )));
                }
                return;
            };
            operation.complete();
            let Some(win) = weak.upgrade() else { return };
            let written = report.written.len();
            let place = destination
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| destination.display().to_string());
            let mut message = if report.canceled {
                format!("Export stopped: {written} of {total} images exported to {place}")
            } else {
                format!(
                    "Exported {written} {} to {place}",
                    if written == 1 { "image" } else { "images" }
                )
            };
            if !report.failed.is_empty() {
                message.push_str(&format!("; {} couldn't be exported", report.failed.len()));
            }
            let summary = crate::ui::receipt::Receipt::new(&message);
            summary.set_timeout(8);
            if report.failed.is_empty() {
                if written > 0 {
                    let weak = win.downgrade();
                    let first = report.written[0].clone();
                    summary.add_action("Show", None, move || {
                        if let Some(win) = weak.upgrade() {
                            win.show_created_copy(first.clone());
                        }
                    });
                }
            } else {
                win.offer_export_details(&summary, report.failed.clone());
            }
            win.add_receipt(summary);
        });
    }

    /// Adds Details to an export's receipt: which images failed, and why.
    fn offer_export_details(
        &self,
        receipt: &crate::ui::receipt::Receipt,
        failed: Vec<(PathBuf, String)>,
    ) {
        let weak = self.downgrade();
        receipt.add_action("Details", None, move || {
            let Some(win) = weak.upgrade() else { return };
            let body = failed
                .iter()
                .take(20)
                .map(|(path, error)| {
                    format!(
                        "{}: {error}",
                        path.file_name().unwrap_or_default().to_string_lossy()
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            let more = failed.len().saturating_sub(20);
            let body = if more > 0 {
                format!("{body}\n…and {more} more")
            } else {
                body
            };
            crate::ui::sheets::push_confirm(
                &win,
                "export-failures",
                "Images That Couldn't Be Exported",
                &body,
                "Close",
                None,
                || {},
            );
        });
    }

    /// Exports `sources` to the Edit Bench (D65, D66): each copy goes to
    /// `subfolder` of a workspace. An image already in a workspace exports
    /// into it; one image from elsewhere gets a workspace of its own, several
    /// move together into one new workspace (`Export <date time>`). One that
    /// fails goes straight back.
    pub fn start_export_to_bench(
        &self,
        sources: Vec<PathBuf>,
        subfolder: String,
        options: crate::export::batch::ExportOptions,
    ) {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        if !self.allow_file_paths(sources.iter().map(PathBuf::as_path)) {
            return;
        }
        // An image still being moved (a crop or move that just ran) is
        // exported when the move ends, instead of being skipped silently.
        if self.without_pending(sources.clone()).len() != sources.len() {
            self.add_receipt(crate::ui::receipt::Receipt::new(
                "The export starts when the current file move finishes",
            ));
            self.after_file_jobs(move |win| win.start_export_to_bench(sources, subfolder, options));
            return;
        }
        let (index, tags) = {
            let st = self.imp().state.borrow();
            (st.library_index.clone(), st.tags.clone())
        };
        let (Some(index), Some(tags)) = (index, tags) else {
            self.add_receipt(crate::ui::receipt::Receipt::new(
                "The library database is unavailable",
            ));
            return;
        };
        let disabled = self.write_exclusions();
        let scope = self.workbench_scope();
        let from = self.browse_scope();
        let total = sources.len();
        let cancel = Arc::new(AtomicBool::new(false));
        let done = Arc::new(AtomicUsize::new(0));
        let operation = self.imp().state.borrow().ops.add("Exporting images…");
        let progress = self.receipt_line().map(|line| {
            let cancel = cancel.clone();
            let done = done.clone();
            line.progress(
                &format!("Exporting {total} to Edit Bench…"),
                move || cancel.store(true, Ordering::Relaxed),
                move || {
                    let finished = done.load(Ordering::Relaxed);
                    Some(format!(
                        "Exporting {} of {total} to Edit Bench…",
                        (finished + 1).min(total)
                    ))
                },
            )
        });
        #[derive(Default)]
        struct Outcome {
            bench: Option<crate::workbench::Workbench>,
            written: Vec<PathBuf>,
            moved: Vec<crate::workbench::Sent>,
            failed: Vec<(PathBuf, String)>,
            canceled: bool,
        }
        let (tx, rx) = async_channel::bounded::<Outcome>(1);
        let stage = subfolder.clone();
        let outside = sources
            .iter()
            .filter(|path| self.can_send_to_bench(path))
            .count();
        let batch_name = (outside > 1).then(|| {
            let now = glib::DateTime::now_local()
                .and_then(|now| now.format("%Y-%m-%d %H-%M"))
                .map(|text| text.to_string())
                .unwrap_or_default();
            format!("Export {now}").trim().to_string()
        });
        std::thread::spawn(move || {
            #[cfg(not(test))]
            crate::fingerprint::lower_thread_priority();
            let mut out = Outcome::default();
            let mut stager = batch_name
                .map(|name| crate::workbench::BatchStager::new(&index, &tags, &scope, name));
            for (position, source) in sources.iter().enumerate() {
                if cancel.load(Ordering::Relaxed) {
                    out.canceled = true;
                    break;
                }
                let staged = disabled
                    .check([source.as_path()])
                    .and_then(|()| match &mut stager {
                        Some(stager) => stager.stage(source, &stage),
                        None => {
                            crate::workbench::stage_for_edit(&index, &tags, &scope, source, &stage)
                        }
                    });
                let staged = match staged {
                    Ok(staged) => staged,
                    Err(error) => {
                        out.failed.push((source.clone(), error));
                        done.store(position + 1, Ordering::Relaxed);
                        continue;
                    }
                };
                let options = crate::export::batch::ExportOptions {
                    destination: staged.stage_dir.clone(),
                    ..options.clone()
                };
                let report = crate::export::batch::export_images_checked(
                    std::slice::from_ref(&staged.staged_source),
                    &options,
                    &|| cancel.load(Ordering::Relaxed),
                    &|_, _| {},
                    &|source| {
                        disabled.check(source.into_iter().chain([options.destination.as_path()]))
                    },
                );
                if let Some(written) = report.written.into_iter().next() {
                    let _ = index.record_edit_lineage(
                        &written,
                        &staged.staged_source,
                        None,
                        staged.workbench.id,
                        "Export",
                    );
                    out.bench.get_or_insert(staged.workbench);
                    out.written.push(written);
                    out.moved.extend(staged.moved);
                } else {
                    let mut error = report.failed.into_iter().next().map(|(_, error)| error);
                    if let Some(sent) = staged.moved {
                        let back =
                            crate::workbench::undo_send_to_work(&index, &tags, &scope, &sent);
                        if let Err(stuck) = back {
                            let why = error.unwrap_or_else(|| "Stopped".into());
                            error = Some(format!("{why}. It stays on the Edit Bench: {stuck}"));
                            out.bench.get_or_insert(staged.workbench);
                            out.moved.push(sent);
                        }
                    }
                    out.failed
                        .extend(error.map(|error| (source.clone(), error)));
                    if report.canceled {
                        out.canceled = true;
                        break;
                    }
                }
                done.store(position + 1, Ordering::Relaxed);
            }
            // The batch's own workspace is where the view goes; one that
            // ended up empty goes (D66).
            if let Some(workspace) = stager.as_ref().and_then(|stager| stager.workspace()) {
                if out.written.is_empty() {
                    crate::workbench::prune_workspace(&scope, workspace);
                } else {
                    out.bench = Some(workspace.clone());
                }
            }
            let _ = tx.send_blocking(out);
        });
        let weak = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let outcome = rx.recv().await;
            drop(progress);
            let Some(win) = weak.upgrade() else { return };
            let Ok(outcome) = outcome else {
                operation.fail("Export worker stopped");
                win.refresh_workbench_after_job();
                win.add_receipt(crate::ui::receipt::Receipt::new(
                    "Export stopped unexpectedly; what it finished is on the Edit Bench",
                ));
                return;
            };
            operation.complete();
            let written = outcome.written.len();
            let place = outcome
                .bench
                .as_ref()
                .map_or(crate::workbench::EDIT_BENCH.into(), |bench| {
                    win.bench_label(bench)
                });
            let mut message = if outcome.canceled {
                format!("Export stopped: {written} of {total} images exported to {place}")
            } else {
                format!(
                    "Exported {written} {} to {place} › {subfolder}",
                    if written == 1 { "image" } else { "images" }
                )
            };
            if !outcome.failed.is_empty() {
                message.push_str(&format!("; {} couldn't be exported", outcome.failed.len()));
            }
            let receipt = crate::ui::receipt::Receipt::new(&message);
            if !outcome.failed.is_empty() {
                win.offer_export_details(&receipt, outcome.failed);
            }
            let Some(bench) = outcome.bench else {
                win.add_receipt(receipt);
                return;
            };
            let edit = bench_edit::BenchEdit {
                from,
                bench,
                created: outcome.written,
                moved: outcome.moved,
                follow: None,
                compare: None,
            };
            win.finish_bench_edit(edit, receipt);
        });
    }

    /// Opens a crop of the image the user right-clicked, or export for the
    /// images the action covers (decision D21). Cropping the viewed image
    /// while the 16:9 guide is shown starts on the guide (D38).
    pub fn present_copy_dialog(&self, kind: crate::ui::filmstrip::CopyKind, sources: Vec<PathBuf>) {
        use crate::ui::filmstrip::CopyKind;
        match kind {
            CopyKind::Crop | CopyKind::CropPhone => {
                use crate::ui::crop_mode::CropPreset;
                let Some(source) = sources.into_iter().next() else {
                    return;
                };
                let phone = kind == CopyKind::CropPhone;
                // A picture in its own folder is edited where it is; one on
                // the Edit Bench still gets a new copy beside it.
                if self.is_in_workspace(&source) {
                    self.crop_copy(source, phone);
                } else {
                    let preset = if phone {
                        CropPreset::Phone
                    } else {
                        CropPreset::Wide
                    };
                    self.edit_picture(source, Some(preset));
                }
            }
            CopyKind::Export => crate::ui::export_dialog::present(self, sources),
        }
    }

    pub(crate) fn crop_copy(&self, source: PathBuf, phone: bool) {
        use crate::ui::crop_mode::CropStart;
        let start = if phone {
            CropStart::Phone
        } else {
            let frame = self
                .imp_viewer()
                .filter(|viewer| viewer.current_path().as_ref() == Some(&source))
                .and_then(|viewer| viewer.guide_frame());
            CropStart::Copy { frame }
        };
        crate::ui::crop_mode::start(self, source, start);
    }

    /// Opens Edit mode on `path`, which the strip moves to first. A 16:9
    /// edit of the picture being viewed starts on the guide when it shows.
    pub(crate) fn edit_picture(
        &self,
        path: PathBuf,
        preset: Option<crate::ui::crop_mode::CropPreset>,
    ) {
        if self.edit_session().is_none() {
            if !self.browse_live() {
                return;
            }
            let (index, selected) = {
                let state = self.imp().state.borrow();
                (
                    state.library.index_of_path(&path),
                    state.library.selected_index,
                )
            };
            let strip = self.imp().filmstrip.borrow().clone();
            if let (Some(strip), Some(index)) = (strip, index.filter(|i| selected != Some(*i))) {
                strip.navigate_to(index);
            }
        }
        let frame = self
            .imp_viewer()
            .filter(|viewer| viewer.current_path().as_ref() == Some(&path))
            .and_then(|viewer| viewer.guide_frame())
            .filter(|_| preset == Some(crate::ui::crop_mode::CropPreset::Wide));
        crate::ui::edit_mode::start(self, path, crate::ui::edit_mode::Start { preset, frame });
    }

    /// Progress of the latest fingerprint pass, if one has started.
    pub fn fingerprint_progress(&self) -> Option<crate::fingerprint::Progress> {
        self.imp()
            .fingerprints
            .borrow()
            .as_ref()
            .and_then(|service| service.progress())
    }

    /// Where visual-search indexing stands, if the service is running.
    pub fn visual_search_status(&self) -> Option<crate::visual_search::index::Status> {
        self.imp()
            .visual_index
            .borrow()
            .as_ref()
            .map(|service| service.status())
    }

    /// How far real-detail measuring has got (D48).
    pub fn detail_progress(&self) -> Option<crate::detail_index::Progress> {
        self.imp()
            .detail_index
            .borrow()
            .as_ref()
            .map(|service| service.progress())
    }

    /// Speed, time left, and the last finished pass of visual indexing.
    pub fn visual_search_pace(&self) -> crate::visual_search::index::Pace {
        self.imp()
            .visual_index
            .borrow()
            .as_ref()
            .map(|service| service.pace())
            .unwrap_or_default()
    }

    /// Deletes the visual-search vectors and indexes the library again.
    pub fn rebuild_visual_index(&self) {
        let job = {
            let st = self.imp().state.borrow();
            st.settings
                .active_library()
                .map(|library| (library.roots(), st.disabled_folders.clone()))
        };
        if let (Some((roots, disabled)), Some(service)) =
            (job, self.imp().visual_index.borrow().as_ref())
        {
            service.rebuild(crate::visual_search::index::Job { roots, disabled });
            self.add_receipt(crate::ui::receipt::Receipt::new(
                "Rebuilding the visual search index",
            ));
        }
    }

    /// The graphics card indexing runs on right now, if any.
    pub fn visual_search_device(&self) -> Option<String> {
        self.imp()
            .visual_index
            .borrow()
            .as_ref()
            .and_then(|service| service.device())
    }

    /// Lets indexing use the graphics card, from the next pass on.
    pub fn set_visual_search_gpu(&self, enabled: bool) {
        self.imp()
            .state
            .borrow_mut()
            .settings
            .set_visual_search_gpu(enabled);
        if let Some(service) = self.imp().visual_index.borrow().as_ref() {
            service.set_use_gpu(enabled);
        }
    }

    /// Pictures changed, but not which folders are in the library. While one
    /// is being edited the passes wait, so they don't slow the edit down.
    pub(super) fn library_files_changed(&self) {
        if self.edit_session().is_some() {
            self.imp().scope_pass_waits.set(true);
        } else {
            self.library_scope_changed();
        }
    }

    /// The enabled part of the library changed: running background passes
    /// over the old scope stop, and new ones cover the new scope.
    pub fn library_scope_changed(&self) {
        self.invalidate_changed_transfer_scope();
        self.sync_location_bar();
        if self.app_state().borrow().bucket_migration_pending {
            return;
        }
        let job = {
            let st = self.imp().state.borrow();
            st.settings
                .active_library()
                .map(|library| (library.roots(), st.disabled_folders.clone()))
        };
        if let Some((roots, disabled)) = job {
            if let Some(service) = self.imp().visual_index.borrow().as_ref() {
                service.request(crate::visual_search::index::Job {
                    roots: roots.clone(),
                    disabled: disabled.clone(),
                });
            }
            if let Some(service) = self.imp().detail_index.borrow().as_ref() {
                service.request(crate::detail_index::Job { roots, disabled });
            }
        }
        // Something under the roots changed (or the roots did): a member
        // moved outside Sharpr is found by this pass, so it need not wait.
        self.request_fingerprints_with(true);
    }

    fn apply_folder_ignored_guarded(&self, path: PathBuf, ignored: bool) {
        let service = self.imp().fingerprints.borrow().clone();
        let gate = service.as_ref().map(|service| service.scope_gate());
        let _guard = match gate.as_ref().map(|gate| gate.try_lock()) {
            Some(Err(std::sync::TryLockError::WouldBlock)) => {
                let weak = self.downgrade();
                glib::timeout_add_local_once(std::time::Duration::from_millis(16), move || {
                    if let Some(window) = weak.upgrade() {
                        window.apply_folder_ignored_guarded(path, ignored);
                    }
                });
                return;
            }
            Some(Err(std::sync::TryLockError::Poisoned(error))) => Some(error.into_inner()),
            Some(Ok(guard)) => Some(guard),
            None => None,
        };
        if let Some(service) = service.as_ref() {
            service.invalidate();
        }
        self.leave_table_for_scope_change();
        let state_c = self.app_state();
        let Some(sidebar_c) = self.imp().sidebar.borrow().clone() else {
            return;
        };
        let Some(filmstrip_c) = self.imp().filmstrip.borrow().clone() else {
            return;
        };
        let Some(viewer_c) = self.imp().viewer.borrow().clone() else {
            return;
        };
        let window_weak = self.downgrade();
        let disabled_folders = {
            let mut st = state_c.borrow_mut();
            if ignored {
                if !st.disabled_folders.iter().any(|p| p == &path) {
                    st.disabled_folders.push(path.clone());
                }
            } else {
                st.disabled_folders.retain(|p| !path.starts_with(p));
            }
            let disabled_folders = st.disabled_folders.clone();
            st.write_exclusions.update(&disabled_folders);
            st.settings
                .set_active_library_ignored_folders(disabled_folders.clone());

            if ignored
                && st
                    .library
                    .current_folder
                    .as_deref()
                    .map(|folder| folder.starts_with(&path))
                    .unwrap_or(false)
            {
                st.selection.reset_for_scope_change();
                let _ = st.library.load_virtual(&[]);
                st.scope = ViewScope::Search;
            } else if !matches!(st.scope, ViewScope::Folder(_)) {
                let mut snap = st.selection.snapshot(&st.library);
                snap.paths
                    .retain(|selected| !path_is_disabled(selected, &disabled_folders));
                let visible_paths: Vec<PathBuf> = (0..st.library.image_count())
                    .filter_map(|i| st.library.entry_at(i).map(|e| e.path()))
                    .filter(|image_path| !path_is_disabled(image_path, &st.disabled_folders))
                    .collect();
                let _ = st.library.load_virtual(&visible_paths);
                let AppState {
                    ref library,
                    ref mut selection,
                    ..
                } = *st;
                selection.restore_snapshot(library, &snap);
            }
            st.disabled_folders.clone()
        };
        drop(_guard);

        sidebar_c.set_ignored_folders(&disabled_folders);
        viewer_c.clear();
        filmstrip_c.refresh_virtual();
        if let Some(win) = window_weak.upgrade() {
            let _ = win.bump_thumbnail_generation("folder.ignored_changed");
            win.complete_thumbnail_ops();
            win.library_scope_changed();
        }
        let label = if ignored {
            "Folder disabled"
        } else {
            "Folder enabled"
        };
        self.add_receipt(crate::ui::receipt::Receipt::new(label));
    }

    /// Asks for a fingerprint pass over the active library. Passes over the
    /// same library are coalesced and spaced out by the service.
    pub fn request_fingerprints(&self) {
        self.request_fingerprints_with(false);
    }

    /// `soon` skips the spacing between passes over the same library.
    fn request_fingerprints_with(&self, soon: bool) {
        if self.app_state().borrow().bucket_migration_pending {
            return;
        }
        let Some(service) = self.imp().fingerprints.borrow().clone() else {
            return;
        };
        let job = {
            let st = self.imp().state.borrow();
            let Some(library) = st.settings.active_library() else {
                return;
            };
            crate::fingerprint::Job {
                roots: library.roots(),
                disabled: st.disabled_folders.clone(),
            }
        };
        if soon {
            service.request_soon(job);
        } else {
            service.request(job);
        }
    }

    /// Called after tags change outside a bucket edit, so filmstrip badge
    /// colours follow.
    pub fn tags_changed(&self) {
        if let Some(filmstrip) = self.imp().filmstrip.borrow().as_ref() {
            filmstrip.rebuild_path_colors();
        }
    }

    /// Shows `receipt` on the receipt line at the foot of the viewer.
    pub fn add_receipt(&self, receipt: crate::ui::receipt::Receipt) {
        if let Some(line) = self.receipt_line() {
            line.add_receipt(receipt);
        }
    }

    pub fn receipt_line(&self) -> Option<crate::ui::receipt::ReceiptLine> {
        self.imp().receipt_line.borrow().clone()
    }

    /// Browse's Ctrl+Z and Ctrl+Shift+O: the shown receipt's keyed action.
    pub(crate) fn activate_receipt_key(&self, key: crate::ui::receipt::ReceiptKey) -> bool {
        self.receipt_line()
            .is_some_and(|line| line.activate_key(key))
    }

    pub(crate) fn sheet_host(&self) -> Option<Rc<crate::ui::sheet_host::SheetHost>> {
        self.imp().sheet_host.borrow().clone()
    }

    /// Opens `sheet` in the window's sheet host, replacing any open sheet.
    pub(crate) fn present_sheet(&self, sheet: crate::ui::sheet_host::Sheet) {
        if let Some(host) = self.sheet_host() {
            host.present(sheet);
        }
    }

    /// Pushes `sheet` above any currently open sheet in the sheet host.
    pub(crate) fn push_sheet(&self, sheet: crate::ui::sheet_host::Sheet) {
        if let Some(host) = self.sheet_host() {
            host.push(sheet);
        }
    }

    /// Closes the open in-window sheet, if any.
    pub fn close_sheet(&self) {
        if let Some(host) = self.sheet_host() {
            host.close();
        }
    }

    /// One step back out of Browse, in D58's order after sheets and
    /// popovers: Info, then search or Show Similar, then an explicit
    /// selection. False when there was nothing to leave (fullscreen is
    /// next, in the shortcut).
    pub(crate) fn browse_escape(&self) -> bool {
        if self.cancel_cut() {
            return true;
        }
        // Dismiss any open collapsed overlay sidebar before touching Info,
        // search, or selection.
        for split in [
            &self.imp().presentation_outer_split,
            &self.imp().presentation_inner_split,
        ] {
            if let Some(split) = split.borrow().as_ref() {
                if split.is_collapsed() && split.shows_sidebar() {
                    split.set_show_sidebar(false);
                    return true;
                }
            }
        }
        if self
            .imp()
            .viewer
            .borrow()
            .as_ref()
            .is_some_and(|viewer| viewer.hide_info())
        {
            return true;
        }
        if self.browse_shortcut_allowed() {
            if self.search_overlay_visible() && !self.browse_has_search() {
                self.dismiss_search_overlay(true);
                return true;
            }
            if self.browse_has_search() {
                self.close_browse_search();
                return true;
            }
            if self.clear_explicit_selection() {
                return true;
            }
        }
        false
    }

    /// Which mode the Keys Sheet opens on.
    pub(crate) fn keys_mode(&self) -> crate::ui::keys::Mode {
        use crate::ui::keys::Mode;
        if self.table_active() {
            Mode::Table
        } else if self.edit_session().is_some() {
            Mode::Edit
        } else if self.mask_session().is_some() {
            Mode::Clean
        } else if self.crop_session().is_some() {
            Mode::Crop
        } else if is_comparing(self.upcast_ref()) {
            let reviewing = self
                .imp()
                .compare_page
                .borrow()
                .as_ref()
                .is_some_and(|page| page.reviewing());
            if reviewing {
                Mode::Replace
            } else {
                Mode::Compare
            }
        } else {
            Mode::Browse
        }
    }

    /// Ctrl+? and Help → Keyboard Shortcuts: the Keys Sheet on the active
    /// mode's sections; pressed again, it closes.
    pub fn toggle_keys_sheet(&self) {
        let Some(host) = self.sheet_host() else {
            return;
        };
        if host.name() == Some(crate::ui::keys_sheet::NAME) {
            host.close();
            return;
        }
        if host.is_open() {
            return;
        }
        self.present_sheet(crate::ui::keys_sheet::build(self.keys_mode()));
    }

    fn setup(&self) {
        self.set_title(Some("Image Library"));
        let (ww, wh) = {
            let st = self.imp().state.borrow();
            (st.settings.window_width, st.settings.window_height)
        };
        self.set_default_size(ww, wh);
        self.set_size_request(1024, 600);

        // -----------------------------------------------------------------------
        // Thumbnail worker pool
        // -----------------------------------------------------------------------
        let cpu_count = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4);
        // Thumbnail decoding is CPU- and memory-bound; cap at 8 threads
        // (5 visible + 3 preload) to eliminate multi-GB decode spikes and
        // arena fragmentation.
        let thread_count = cpu_count.clamp(4, 8);
        let tags = self.imp().state.borrow().tags.clone();
        let (worker, result_rx, sharpness_result_rx) =
            ThumbnailWorker::spawn(thread_count, tags.clone());

        *self.imp().thumbnail_worker.borrow_mut() = Some(worker);
        *self.imp().result_rx.borrow_mut() = Some(result_rx);
        *self.imp().sharpness_result_rx.borrow_mut() = Some(sharpness_result_rx);

        let (metadata_worker, metadata_result_rx) =
            crate::image_pipeline::worker::MetadataWorker::spawn();
        *self.imp().metadata_worker.borrow_mut() = Some(metadata_worker);

        self.start_background_indexing();

        let state = self.imp().state.clone();
        let (ops_queue, ops_rx) = crate::ops::queue::new_queue();
        state.borrow_mut().ops = ops_queue;

        // -----------------------------------------------------------------------
        // Thumbnail workload monitor
        // -----------------------------------------------------------------------
        {
            let window_weak = self.downgrade();
            glib::timeout_add_local(std::time::Duration::from_millis(250), move || {
                let Some(window) = window_weak.upgrade() else {
                    return glib::ControlFlow::Break;
                };

                let pending = window
                    .imp()
                    .thumbnail_worker
                    .borrow()
                    .as_ref()
                    .map(|w| w.pending_count())
                    .unwrap_or(0);

                let mut op_handle = window.imp().global_thumbnail_op.borrow_mut();

                if pending > 0 {
                    if op_handle.is_none() {
                        let op = window.app_state().borrow().ops.add("Loading thumbnails…");
                        *op_handle = Some(op);
                    }
                } else if let Some(op) = op_handle.take() {
                    op.complete();
                }

                glib::ControlFlow::Continue
            });
        }

        let state_close = state.clone();
        self.connect_close_request(move |win| {
            // Unsaved changes get their question first, and a save its end.
            if win.edit_session().is_some_and(|edit| !edit.may_quit()) {
                return glib::Propagation::Stop;
            }
            if let Some(src) = win.imp().settings_save_source.borrow_mut().take() {
                src.remove();
            }
            let (w, h) = (win.width(), win.height());
            let mut st = state_close.borrow_mut();
            st.settings.window_width = w;
            st.settings.window_height = h;
            if let Some(outer) = win.imp().presentation_outer_split.borrow().as_ref() {
                let sw = outer.sidebar_width();
                if sw > 0 {
                    st.settings.sidebar_width = sw.clamp(
                        crate::config::settings::SIDEBAR_WIDTH_MIN,
                        crate::config::settings::SIDEBAR_WIDTH_MAX,
                    );
                }
            }
            st.settings.save();
            drop(st);
            win.flush_table_layout();
            win.stop_file_jobs();
            glib::Propagation::Proceed
        });

        // -----------------------------------------------------------------------
        // Build panes
        // -----------------------------------------------------------------------
        let sidebar = SidebarPane::new(state.clone());
        let filmstrip = FilmstripPane::new(state.clone());
        let viewer = ViewerPane::new(state.clone());

        *self.imp().sidebar.borrow_mut() = Some(sidebar.clone());
        *self.imp().filmstrip.borrow_mut() = Some(filmstrip.clone());
        *self.imp().viewer.borrow_mut() = Some(viewer.clone());
        // Info's close-images count reads visual search's vectors.
        viewer.set_visual_searcher(self.imp().visual_searcher.borrow().clone());
        if let Some(worker) = self.imp().thumbnail_worker.borrow().as_ref() {
            filmstrip.set_thumbnail_sender(
                worker.visible_sender(),
                worker.preload_sender(),
                worker.generation_arc(),
                worker.preload_generation_arc(),
                worker.pending_set(),
                worker.visible_pending_set(),
            );
        }

        if let Some(index) = state.borrow().library_index.clone() {
            filmstrip.set_library_index(index);
        }

        if let Some(worker) = self.imp().metadata_worker.borrow().as_ref() {
            viewer.set_metadata_worker(worker.handle(), metadata_result_rx);
        }

        let content_stack = gtk4::Stack::new();
        *self.imp().content_stack.borrow_mut() = Some(content_stack.clone());
        content_stack.set_transition_type(gtk4::StackTransitionType::SlideLeft);
        content_stack.set_transition_duration(200);

        let (welcome_page, _, _) = crate::ui::sheets::status_panel(
            "No folder open",
            Some("Open a folder from the sidebar to start browsing"),
            None::<&gtk4::Widget>,
        );
        content_stack.add_named(&welcome_page, Some("welcome"));

        let receipt_line = crate::ui::receipt::ReceiptLine::new();
        *self.imp().receipt_line.borrow_mut() = Some(receipt_line.clone());
        if let Some(error) = self.imp().state.borrow().tags_error.clone() {
            let receipt = crate::ui::receipt::Receipt::new(&format!(
                "Tags and buckets are unavailable: {error}"
            ));
            receipt.set_timeout(0);
            receipt_line.add_receipt(receipt);
        }
        let outer_split = SplitView::new();
        *self.imp().presentation_outer_split.borrow_mut() = Some(outer_split.clone());
        outer_split.set_min_sidebar_width(crate::config::settings::SIDEBAR_WIDTH_MIN as f64);
        outer_split.set_max_sidebar_width(crate::config::settings::SIDEBAR_WIDTH_MAX as f64);
        outer_split.set_sidebar_width(state.borrow().settings.sidebar_width);
        outer_split.set_default_sidebar_width(crate::config::settings::SIDEBAR_WIDTH_DEFAULT);
        outer_split.set_resizable(true);
        {
            let state_resize = state.clone();
            outer_split.connect_width_changed(move |width| {
                state_resize.borrow_mut().settings.set_sidebar_width(width);
            });
        }

        let open_folder: Rc<dyn Fn(PathBuf)> = {
            let filmstrip_c = filmstrip.clone();
            let viewer_c = viewer.clone();
            let sidebar_c = sidebar.clone();
            let state_c = state.clone();
            let receipt_line_c = receipt_line.clone();
            let window_weak = self.downgrade();
            let content_stack = content_stack.clone();
            let open_folder_now: Rc<dyn Fn(PathBuf)> = Rc::new(move |path: PathBuf| {
                if state_c.borrow().bucket_migration_pending {
                    return;
                }
                let disabled_folders = state_c.borrow().disabled_folders.clone();
                if path_is_disabled(&path, &disabled_folders) {
                    receipt_line_c
                        .add_receipt(crate::ui::receipt::Receipt::new("Folder is disabled"));
                    sidebar_c.set_folder_ignored(&path, true);
                    return;
                }
                // Dedup: if this exact folder is already the active scope
                // (including while a scoped filter or search is running on it),
                // skip redundant re-opens so focus bounces or startup retries
                // never clear the active filter or restart an in-progress scan.
                {
                    let st = state_c.borrow();
                    let already_open = matches!(&st.scope, ViewScope::Folder(f) if f == &path)
                        && (st.library.current_folder.as_deref() == Some(path.as_path())
                            || window_weak.upgrade().is_some_and(|w| {
                                w.imp()
                                    .browse_snapshot
                                    .borrow()
                                    .as_ref()
                                    .is_some_and(|snap| {
                                        snap.folder.as_deref() == Some(path.as_path())
                                    })
                            }));
                    if already_open {
                        return;
                    }
                }
                crate::bench_event!(
                    "folder.open.request",
                    serde_json::json!({
                        "path": path.display().to_string(),
                    }),
                );
                if let Some(win) = window_weak.upgrade() {
                    win.retire_other_table_source(&ViewScope::Folder(path.clone()));
                    win.leaving(&ViewScope::Folder(path.clone()));
                    let _ = win.bump_thumbnail_generation("folder.open");
                    win.complete_thumbnail_ops();
                    win.clear_inline_search(true);
                }
                let current_page = content_stack.visible_child_name().unwrap_or_default();
                if current_page == "viewer"
                    || current_page == "compare"
                    || current_page == "welcome"
                {
                    content_stack.set_visible_child_name("viewer");
                }
                let load_token;
                {
                    let mut st = state_c.borrow_mut();
                    let cache_max = st.settings.thumbnail_cache_max as usize;
                    st.library.set_thumbnail_cache_max(cache_max);
                    st.library.reset_for_folder(&path);
                    load_token = st.library.load_token();
                    st.settings
                        .set_active_library_last_folder_deferred(Some(path.clone()));
                    st.selection.reset_for_scope_change();
                    st.scope = ViewScope::Folder(path.clone());
                }
                filmstrip_c.refresh_multi_selection_visuals();
                if let Some(win) = window_weak.upgrade() {
                    if let Some(src) = win.imp().settings_save_source.borrow_mut().take() {
                        src.remove();
                    }
                    let win_save = win.downgrade();
                    let src = glib::timeout_add_local_once(
                        std::time::Duration::from_millis(1500),
                        move || {
                            if let Some(win) = win_save.upgrade() {
                                *win.imp().settings_save_source.borrow_mut() = None;
                                win.imp().state.borrow().settings.save();
                            }
                        },
                    );
                    *win.imp().settings_save_source.borrow_mut() = Some(src);
                    win.imp().folder_open_pending.set(Some(load_token));
                    win.update_empty_title();
                }

                let (index, mut index_error, sort_order) = {
                    let st = state_c.borrow();
                    (
                        st.library_index.clone(),
                        st.library_index_error.clone(),
                        st.sort_order,
                    )
                };
                let (tx, rx) = async_channel::unbounded::<FolderOpenResult>();
                let scan_path = path.clone();
                // Its own thread, never queued behind background work in the
                // shared rayon pool (a 2.3 s wait was measured on October 12).
                let _ = std::thread::Builder::new()
                    .name("folder-open".into())
                    .spawn(move || {
                        let started = Instant::now();
                        if let Some(index) = index {
                            // Send cached rows immediately so the UI can render before the
                            // filesystem scan finishes.
                            if let Ok(cached) = index.images_in_folder(&scan_path, sort_order) {
                                if !cached.is_empty() {
                                    crate::bench_event!(
                                        "folder.open.cached_rows",
                                        serde_json::json!({
                                            "path": scan_path.display().to_string(),
                                            "row_count": cached.len(),
                                            "duration_ms": crate::bench::duration_ms(started),
                                        }),
                                    );
                                    let _ =
                                        tx.send_blocking(FolderOpenResult::Cached { rows: cached });
                                }
                            }

                            let scan_started = Instant::now();
                            let entries = LibraryManager::scan_folder_basic(&scan_path);
                            crate::bench_event!(
                                "index.folder_scan_basic.finish",
                                serde_json::json!({
                                    "path": scan_path.display().to_string(),
                                    "entry_count": entries.len(),
                                    "duration_ms": crate::bench::duration_ms(scan_started),
                                }),
                            );

                            match index.reconcile_folder(&scan_path, &entries, sort_order) {
                                Ok((rows, stale_removed, metadata_pending)) => {
                                    crate::bench_event!(
                                        "folder.open.stale_rows_removed",
                                        serde_json::json!({
                                            "path": scan_path.display().to_string(),
                                            "count": stale_removed,
                                        }),
                                    );
                                    crate::bench_event!(
                                        "folder.open.db_rows",
                                        serde_json::json!({
                                            "path": scan_path.display().to_string(),
                                            "row_count": rows.len(),
                                        }),
                                    );
                                    crate::bench_event!(
                                        "folder.scan.finish",
                                        serde_json::json!({
                                            "path": scan_path.display().to_string(),
                                            "source": "index",
                                            "duration_ms": crate::bench::duration_ms(started),
                                        }),
                                    );
                                    let _ = tx.send_blocking(FolderOpenResult::Indexed {
                                        rows,
                                        metadata_pending,
                                        stale_removed,
                                        basic_count: entries.len(),
                                    });
                                    return;
                                }
                                Err(err) => {
                                    index_error = Some(err.to_string());
                                    crate::bench_event!(
                                        "index.reconcile_folder.fail",
                                        serde_json::json!({
                                            "path": scan_path.display().to_string(),
                                            "error": err.to_string(),
                                        }),
                                    );
                                }
                            }
                        }

                        let entries = LibraryManager::scan_folder_raw(&scan_path);
                        crate::bench_event!(
                            "folder.scan.finish",
                            serde_json::json!({
                                "path": scan_path.display().to_string(),
                                "source": "raw",
                                "entry_count": entries.len(),
                                "duration_ms": crate::bench::duration_ms(started),
                            }),
                        );
                        let _ = tx.send_blocking(FolderOpenResult::Raw {
                            entries,
                            index_error,
                        });
                    });

                let filmstrip_rx = filmstrip_c.clone();
                let viewer_rx = viewer_c.clone();
                let sidebar_rx = sidebar_c.clone();
                let state_rx = state_c.clone();
                let created_window = window_weak.clone();
                let path_rx = path.clone();
                let receipt_line_rx = receipt_line_c.clone();
                glib::MainContext::default().spawn_local(async move {
                    let Ok(first_result) = rx.recv().await else {
                        return;
                    };

                    if !is_active_folder_load(&state_rx.borrow(), path_rx.as_path(), load_token) {
                        crate::bench_event!(
                            "folder.open.stale_result",
                            serde_json::json!({ "path": path_rx.display().to_string() }),
                        );
                        return;
                    }

                    let mut metadata_pending = Vec::new();
                    let mut raw_hydration_paths: Vec<PathBuf> = Vec::new();
                    let mut got_cached = false;

                    // Load the first result into the store in chunks to keep the UI responsive.
                    {
                        let started = Instant::now();
                        let mut rows = match first_result {
                            FolderOpenResult::Cached { rows } => {
                                got_cached = true;
                                rows
                            }
                            FolderOpenResult::Indexed {
                                rows,
                                metadata_pending: pending,
                                ..
                            } => {
                                metadata_pending = pending;
                                rows
                            }
                            FolderOpenResult::Raw {
                                entries: mut raw_entries,
                                index_error,
                            } => {
                                if let Some(error) = index_error {
                                    receipt_line_rx.add_receipt(crate::ui::receipt::Receipt::new(&format!(
                                        "Library index unavailable; using direct folder scan ({error})"
                                    )));
                                }
                                let order = state_rx.borrow().sort_order;
                                crate::model::library::sort_raw_entries(&mut raw_entries, order);
                                raw_hydration_paths = raw_entries.iter().map(|e| e.path.clone()).collect();
                                raw_entries
                                    .into_iter()
                                    .map(|raw| IndexedImage {
                                        path: raw.path.clone(),
                                        filename: raw.filename,
                                        extension: raw.path.extension()
                                            .and_then(|e| e.to_str())
                                            .unwrap_or_default()
                                            .to_lowercase(),
                                        file_size: raw.file_size,
                                        modified_secs: raw.modified.and_then(|m| {
                                            m.duration_since(std::time::UNIX_EPOCH).ok()
                                        }).map(|d| d.as_secs() as i64),
                                        width: None,
                                        height: None,
                                        metadata_status: "raw".to_string(),
                                        detail_short_side: None,
                                    })
                                    .collect()
                            }
                        };

                        let total_rows = rows.len();
                        {
                            let mut st = state_rx.borrow_mut();
                            if !is_active_folder_load(&st, path_rx.as_path(), load_token) {
                                return;
                            }
                            st.library.start_load_folder(&path_rx);
                        }

                        // Populate up to 4,000 rows in one atomic splice (~2–4 ms
                        // in release) to avoid dozens of idle-yield round trips and
                        // repeated model churn; only chunk truly huge folders.
                        const CHUNK_SIZE: usize = 4000;
                        let mut current_offset = 0;

                        while current_offset < total_rows {
                            let chunk_end = (current_offset + CHUNK_SIZE).min(total_rows);
                            let chunk: Vec<_> = if current_offset == 0 && chunk_end == total_rows {
                                std::mem::take(&mut rows)
                            } else {
                                rows.drain(0..(chunk_end - current_offset)).collect()
                            };

                            {
                                let mut st = state_rx.borrow_mut();
                                // Check if we are still on the same folder before applying chunk.
                                if is_active_folder_load(&st, path_rx.as_path(), load_token) {
                                    st.library.append_indexed_rows(chunk);
                                } else {
                                    return; // Stale folder open.
                                }
                            }

                            current_offset = chunk_end;

                            if current_offset < total_rows {
                                // Yield control back to GTK main loop asynchronously to avoid re-entrancy panic.
                                let (tx, rx) = async_channel::bounded::<()>(1);
                                glib::idle_add_local_once(move || {
                                    let _ = tx.try_send(());
                                });
                                let _ = rx.recv().await;
                            }
                        }

                        {
                            let mut st = state_rx.borrow_mut();
                            if !is_active_folder_load(&st, path_rx.as_path(), load_token) {
                                return;
                            }
                            st.library.finish_load_folder();
                        }

                        crate::bench_event!(
                            "folder.store_populate.finish",
                            serde_json::json!({
                                "path": path_rx.display().to_string(),
                                "entry_count": total_rows,
                                "duration_ms": crate::bench::duration_ms(started),
                            }),
                        );
                    }

                    if !is_active_folder_load(&state_rx.borrow(), path_rx.as_path(), load_token) {
                        return;
                    }

                    let scope = state_rx.borrow().scope.clone();
                    apply_scope_to_sidebar(&scope, &sidebar_rx);

                    viewer_rx.clear();
                    filmstrip_rx.refresh();

                    let thumb_total = state_rx.borrow().library.image_count();
                    crate::bench_event!(
                        "folder.open.ready",
                        serde_json::json!({
                            "path": path_rx.display().to_string(),
                            "image_count": thumb_total,
                        }),
                    );
                    // New or changed files may need fingerprints.
                    if let Some(win) = created_window.upgrade() {
                        win.request_fingerprints();
                    }

                    let target_index = {
                        let st = state_rx.borrow();
                        let created = created_window.upgrade().and_then(|win| {
                            let path = win.imp().pending_created_copy.borrow().clone();
                            let selected = path.as_ref().and_then(|path| st.library.index_of_path(path));
                            if selected.is_some() { win.imp().pending_created_copy.borrow_mut().take(); }
                            selected
                        });
                        created.or_else(|| created_window.upgrade()
                            .and_then(|win| win.returning_preview())
                            .and_then(|path| st.library.index_of_path(&path)))
                            .or_else(|| st.library
                            .restore_index_for(&path_rx))
                            .filter(|&idx| st.library.entry_at(idx).is_some())
                            .or_else(|| st.library.entry_at(0).map(|_| 0))
                    };

                    if let Some(index) = target_index {
                        state_rx.borrow_mut().library.selected_index = Some(index);
                        filmstrip_rx.navigate_to(index);

                        // Ensure the viewer actually loads the first image on cold start,
                        // as navigate_to might be a no-op if the first item was already
                        // automatically selected by the model refresh.
                        if let Some(path) = state_rx.borrow().library.entry_at(index).map(|e| e.path()) {
                            viewer_rx.load_image(path);
                        }
                    }
                    if let Some(win) = created_window.upgrade() {
                        win.place_opened(&scope);
                    }

                    // If we showed cached rows, wait for the reconciled result and apply
                    // any changes silently (no full UI reset unless the path set changed).
                    if got_cached {
                        if let Ok(FolderOpenResult::Indexed {
                            rows,
                            metadata_pending: pending,
                            stale_removed,
                            basic_count,
                        }) = rx.recv().await
                        {
                            if is_active_folder_load(&state_rx.borrow(), path_rx.as_path(), load_token) {
                                metadata_pending = pending;

                                let same_paths = {
                                    let st = state_rx.borrow();
                                    let n = st.library.image_count() as usize;
                                    if n != rows.len() {
                                        false
                                    } else {
                                        // Fast O(N) ordered match first (99.9% case).
                                        let exact = (0..n).all(|i| {
                                            st.library
                                                .entry_at(i as u32)
                                                .is_some_and(|e| e.path() == rows[i].path)
                                        });
                                        if exact {
                                            true
                                        } else {
                                            let cached_set: rustc_hash::FxHashSet<PathBuf> = (0..n)
                                                .filter_map(|i| {
                                                    st.library.entry_at(i as u32).map(|e| e.path())
                                                })
                                                .collect();
                                            rows.iter().all(|r| cached_set.contains(&r.path))
                                        }
                                    }
                                };

                                crate::bench_event!(
                                    "folder.open.index_loaded",
                                    serde_json::json!({
                                        "path": path_rx.display().to_string(),
                                        "basic_count": basic_count,
                                        "stale_removed": stale_removed,
                                        "metadata_pending": metadata_pending.len(),
                                    }),
                                );

                                // The cached rows may describe older bytes of a file that
                                // kept its name; its decoded copies are out of date too.
                                let changed: Vec<PathBuf> = if same_paths {
                                    let st = state_rx.borrow();
                                    rows.iter()
                                        .filter(|row| {
                                            st.library.entry_for_path(&row.path).is_some_and(|e| {
                                                e.file_size() != row.file_size
                                                    || e.modified_secs() != row.modified_secs
                                            })
                                        })
                                        .map(|row| row.path.clone())
                                        .collect()
                                } else {
                                    Vec::new()
                                };
                                if let (Some(win), false) =
                                    (created_window.upgrade(), changed.is_empty())
                                {
                                    win.refresh_edited_images(changed);
                                }

                                if !same_paths {
                                    // Folder contents changed since the cached result —
                                    // save selection snapshot, reload, restore surviving paths.
                                    let (selected_path, snap) = {
                                        let st = state_rx.borrow();
                                        let selected_path = st
                                            .library
                                            .selected_index
                                            .and_then(|i| st.library.entry_at(i))
                                            .map(|e| e.path());
                                        let snap = st.selection.snapshot(&st.library);
                                        (selected_path, snap)
                                    };
                                    {
                                        let mut st = state_rx.borrow_mut();
                                        st.library.load_indexed_folder(&path_rx, rows);
                                        let AppState {
                                            ref library,
                                            ref mut selection,
                                            ..
                                        } = *st;
                                        selection.restore_snapshot(library, &snap);
                                    }
                                    filmstrip_rx.refresh();
                                    let target = {
                                        let st = state_rx.borrow();
                                        let created = created_window.upgrade().and_then(|win| {
                                            let path = win.imp().pending_created_copy.borrow().clone();
                                            let selected = path.as_ref().and_then(|path| st.library.index_of_path(path));
                                            if selected.is_some() { win.imp().pending_created_copy.borrow_mut().take(); }
                                            selected
                                        });
                                        created.or_else(|| selected_path
                                            .as_deref()
                                            .and_then(|p| st.library.index_of_path(p)))
                                            .or_else(|| {
                                                if st.library.image_count() > 0 {
                                                    Some(0)
                                                } else {
                                                    None
                                                }
                                            })
                                    };
                                    if let Some(idx) = target {
                                        state_rx.borrow_mut().library.selected_index = Some(idx);
                                        filmstrip_rx.navigate_to(idx);

                                        if let Some(path) = state_rx.borrow().library.entry_at(idx).map(|e| e.path()) {
                                            viewer_rx.load_image(path);
                                        }
                                    }
                                    if let Some(win) = created_window.upgrade() {
                                        win.place_reloaded();
                                    }
                                }
                            }
                        }
                    }

                    if let Some(index) = state_rx.borrow().library_index.clone() {
                        start_metadata_indexer(
                            index,
                            path_rx.clone(),
                            metadata_pending,
                            state_rx.clone(),
                        );
                    }

                    if let Some(win) = created_window.upgrade() {
                        if win.imp().folder_open_pending.get() == Some(load_token) {
                            win.imp().folder_open_pending.set(None);
                            win.update_empty_title();
                        }
                        if is_active_folder_load(&state_rx.borrow(), &path_rx, load_token) {
                            win.finish_table_source(&scope);
                            let sorting =
                                location::sorts_after_open(state_rx.borrow().sort_order);
                            if sorting {
                                win.run_browse_query(String::new(), true);
                            }
                            win.place_settled(&scope, sorting);
                        }
                    }

                    start_raw_dimension_hydrator(
                        raw_hydration_paths,
                        path_rx.clone(),
                        state_rx.clone(),
                    );
                });
            });
            let state_retry = state.clone();
            Rc::new(move |path: PathBuf| {
                if state_retry.try_borrow_mut().is_err() {
                    let open_folder_retry = open_folder_now.clone();
                    glib::idle_add_local_once(move || open_folder_retry(path));
                    return;
                }
                open_folder_now(path);
            })
        };
        *self.imp().open_folder_cb.borrow_mut() = Some(open_folder.clone());

        // Helper: refresh the sidebar collection list from the DB.
        let refresh_sidebar_collections = {
            let sidebar_c = sidebar.clone();
            let filmstrip_c = filmstrip.clone();
            let viewer_c = viewer.clone();
            let state_c = state.clone();
            let generation = Rc::new(Cell::new(0u64));
            let window_weak = self.downgrade();
            move || {
                if state_c.borrow().bucket_migration_pending {
                    return;
                }
                let next = generation.get().wrapping_add(1);
                generation.set(next);
                let (index, library, roots, disabled) = {
                    let st = state_c.borrow();
                    (
                        st.library_index.clone(),
                        st.settings.active_library_id.clone(),
                        st.settings.library_roots(),
                        st.disabled_folders.clone(),
                    )
                };
                let Some(index) = index else { return };
                let state = state_c.clone();
                let sidebar = sidebar_c.clone();
                let filmstrip = filmstrip_c.clone();
                let viewer = viewer_c.clone();
                let current_generation = generation.clone();
                let window_weak = window_weak.clone();
                let expected_library = library.clone();
                crate::ui::collection_dialogs::run_collection_write(
                    move || {
                        let mut collections = index
                            .list_collections_for_library(library.as_deref())
                            .map_err(|e| e.to_string())?;
                        for collection in &mut collections {
                            collection.item_count =
                                crate::buckets::view(&index, collection.id, &roots, &disabled)?
                                    .paths
                                    .len();
                        }
                        Ok(collections)
                    },
                    move |result| {
                        if current_generation.get() != next
                            || state.borrow().settings.active_library_id != expected_library
                        {
                            return;
                        }
                        match result {
                            Ok(collections) => {
                                state.borrow_mut().collections = collections.clone();
                                filmstrip.refresh_collection_colors(&collections);
                                sidebar.refresh_collections(&collections);
                                viewer.refresh_membership();
                                apply_scope_to_sidebar(&state.borrow().scope, &sidebar);
                                if let Some(win) = window_weak.upgrade() {
                                    win.sync_location_bar();
                                }
                            }
                            Err(error) => crate::bench_warn!(
                                "collections.refresh.fail",
                                serde_json::json!({"error":error})
                            ),
                        }
                    },
                );
            }
        };
        *self.imp().refresh_sidebar_collections_cb.borrow_mut() =
            Some(Rc::new(refresh_sidebar_collections.clone()));

        // Sidebar folder selection → scan library → refresh filmstrip.
        {
            let open_folder_c = open_folder.clone();
            let window = self.downgrade();
            sidebar.connect_folder_selected(move |path| {
                let Some(window) = window.upgrade() else {
                    return;
                };
                if !window.browse_live() {
                    return;
                }
                if let Some(bench) = window.workbench_at_folder(&path) {
                    window.open_workbench(bench, false, |_| {});
                } else {
                    open_folder_c(path);
                }
            });
        }

        {
            let weak = self.downgrade();
            sidebar.connect_folder_ignored_changed(move |path, ignored| {
                if let Some(window) = weak.upgrade() {
                    window.apply_folder_ignored_guarded(path, ignored);
                }
            });
        }

        {
            let weak = self.downgrade();
            filmstrip.set_sort_order_changed_cb(move |order| {
                if let Some(win) = weak.upgrade() {
                    win.imp().state.borrow_mut().sort_order = order;
                    let query = win
                        .imp()
                        .inline_search_entry
                        .borrow()
                        .as_ref()
                        .map(|e| e.text().to_string())
                        .unwrap_or_default();
                    win.run_browse_query(query, true);
                }
            });
        }

        // Find Copies… (Phase 7): exact, resized, and converted copies.
        {
            let window_weak = self.downgrade();
            let copies = gio::SimpleAction::new("find-duplicates", None);
            copies.connect_activate(move |_, _| {
                if let Some(win) = window_weak.upgrade() {
                    if win.browse_live() {
                        crate::ui::copies_dialog::present(&win);
                    }
                }
            });
            self.add_action(&copies);
        }

        {
            let window_weak = self.downgrade();
            let cleanup = gio::SimpleAction::new("remove-automatic-tags", None);
            cleanup.connect_activate(move |_, _| {
                if let Some(win) = window_weak.upgrade() {
                    win.start_automatic_tag_cleanup();
                }
            });
            self.add_action(&cleanup);
            let window_weak = self.downgrade();
            let overview = gio::SimpleAction::new("library-overview", None);
            overview.connect_activate(move |_, _| {
                if let Some(win) = window_weak.upgrade() {
                    crate::ui::library_overview::present(&win);
                }
            });
            self.add_action(&overview);
            let window_weak = self.downgrade();
            let offer = gio::SimpleAction::new("tags-to-buckets", None);
            offer.connect_activate(move |_, _| {
                if let Some(win) = window_weak.upgrade() {
                    win.offer_tags_as_buckets(false);
                }
            });
            self.add_action(&offer);
        }

        // Populate sidebar collections on startup.
        refresh_sidebar_collections();

        self.setup_sidebar_table_actions();
        self.setup_bucket_sidebar(
            &state,
            &sidebar,
            &filmstrip,
            &viewer,
            &content_stack,
            &receipt_line,
            refresh_sidebar_collections.clone(),
        );

        self.setup_workbench_sidebar(&sidebar);

        self.setup_transfers();

        // Double-click on filmstrip item → open in default viewer; a
        // workspace's cover on the Edit Bench opens it on its Table (D66).
        {
            let state_c = state.clone();
            let weak = self.downgrade();
            filmstrip.connect_item_activated(move |position| {
                let path = state_c
                    .borrow()
                    .library
                    .entry_at(position)
                    .map(|e: ImageEntry| e.path());
                let Some(win) = weak.upgrade() else { return };
                let overview = win.edit_bench_overview_open();
                let cover = path
                    .as_ref()
                    .filter(|_| overview)
                    .and_then(|path| win.imp().workbenches.covers.borrow().get(path).cloned());
                if let Some(workspace) = cover {
                    win.open_workspace_on_table(workspace);
                } else if let Some(path) = path {
                    let uri = gio::File::for_path(&path).uri();
                    let _ = gio::AppInfo::launch_default_for_uri(&uri, gio::AppLaunchContext::NONE);
                }
            });
        }

        // Filmstrip selection → viewer load.
        {
            let viewer_c = viewer.clone();
            let state_c = state.clone();
            let content_stack_c = content_stack.clone();
            let weak = self.downgrade();
            filmstrip.connect_image_selected(move |index| {
                // An edit with unsaved changes keeps the strip where it is
                // until the user has said what to do with them.
                if let Some(edit) = weak.upgrade().and_then(|window| window.edit_session()) {
                    let path = state_c
                        .try_borrow()
                        .ok()
                        .and_then(|state| state.library.entry_at(index))
                        .map(|entry: ImageEntry| entry.path());
                    if path.is_some_and(|path| !edit.strip_selected(&path)) {
                        return;
                    }
                }
                let path = {
                    let Ok(mut state) = state_c.try_borrow_mut() else {
                        return;
                    };
                    state.library.selected_index = Some(index);
                    let path = state
                        .library
                        .entry_at(index)
                        .map(|entry: ImageEntry| entry.path());
                    state.selection.preview_path = path.clone();
                    path
                };
                if let Some(path) = path {
                    let current_page = content_stack_c.visible_child_name().unwrap_or_default();
                    if current_page == "welcome" {
                        content_stack_c.set_visible_child_name("viewer");
                    }
                    viewer_c.load_image(path);
                }
            });
        }

        // Start draining thumbnail results.
        self.start_thumbnail_poll(state.clone(), filmstrip.clone());
        self.start_sharpness_poll(state.clone(), viewer.clone());

        // -----------------------------------------------------------------------
        // Layout: SplitView (outer) → SplitView (inner), pure GTK4
        // -----------------------------------------------------------------------

        // Hidden empty titlebar puts GtkApplicationWindow in CSD mode so our
        // three column header bars sit flush at the top with no extra bar.
        let hidden_titlebar = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        hidden_titlebar.set_visible(false);
        self.set_titlebar(Some(&hidden_titlebar));

        let menu = Self::build_primary_menu();
        let viewer_menu_btn = Self::make_menu_button(&menu);
        viewer_menu_btn.set_visible(true);

        // Inner split: filmstrip sidebar | viewer content.
        let inner_split = SplitView::new();
        inner_split.set_sidebar(Some(&filmstrip));

        let (
            viewer_header,
            sidebar_toggle,
            ops_indicator,
            search_button,
            search_overlay,
            preview_search_entry,
        ) = self.build_viewer_header(&viewer_menu_btn);

        *self.imp().inline_search_entry.borrow_mut() = Some(preview_search_entry.clone());
        *self.imp().search_overlay.borrow_mut() = Some(search_overlay.clone());
        *self.imp().search_button.borrow_mut() = Some(search_button.clone());

        *self.imp().presentation_inner_split.borrow_mut() = Some(inner_split.clone());
        *self.imp().presentation_header.borrow_mut() = Some(viewer_header.clone());

        self.setup_actions(&viewer);
        filmstrip.attach_viewer_menu(&viewer);

        let viewer_toolbar = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        viewer_toolbar.append(&viewer_header);
        // Look prototype, pass 2: the top row follows the columns below it.
        // The filmstrip's header holds the sidebar toggle and one Sort and
        // Filter control; search sits centred over the viewer (D26 notes).
        viewer_header.remove(&sidebar_toggle);
        if let Some((strip_header, sort_menu, actions)) = filmstrip.take_header_buttons() {
            self.insert_action_group("filmstrip-sort", Some(&actions));
            strip_header.add_css_class("sharpr-top");
            // Table replaces the filmstrip, so its entry sits on the
            // filmstrip's bar, visible at every window size (D58).
            let table_entry = build_table_entry();
            strip_header.set_title_widget(Some(&table_entry));
            *self.imp().table_entry.borrow_mut() = Some(table_entry);
            strip_header.pack_start(&sidebar_toggle);
            // No name here: the sidebar already shows what is open (user,
            // October 15).
            let combined = gtk4::MenuButton::new();
            combined.set_icon_name("view-sort-descending-symbolic");
            combined.set_tooltip_text(Some("Sort and filter"));
            combined.add_css_class("flat");
            combined.set_menu_model(Some(&sort_and_filter_menu(&sort_menu)));
            if let Some(popover) = combined.popover() {
                popover.set_has_arrow(false);
            }
            strip_header.pack_end(&combined);
        }
        sidebar.quiet_header();
        filmstrip.add_css_class("sharpr-filmstrip");
        {
            // Option A: a filter from the menu adds the same chip as typing it.
            let add_chip = gio::SimpleAction::new("add-filter-chip", Some(glib::VariantTy::STRING));
            let weak = self.downgrade();
            add_chip.connect_activate(move |_, arg| {
                let (Some(win), Some(word)) = (weak.upgrade(), arg.and_then(|a| a.get::<String>()))
                else {
                    return;
                };
                win.show_inline_search();
                let entry = win.imp().inline_search_entry.borrow().clone();
                if let Some(entry) = entry {
                    let text = entry.text().to_string();
                    let joined = if text.trim().is_empty() {
                        format!("{word} ")
                    } else {
                        format!("{} {word} ", text.trim_end())
                    };
                    entry.set_text(&joined);
                    entry.set_position(-1);
                    win.take_completed_search_chips(&entry, false);
                    win.run_scoped_search(entry.text().to_string());
                }
            });
            self.add_action(&add_chip);
        }
        self.build_search_chip_bar(
            &viewer_toolbar,
            &viewer_header,
            &search_button,
            &search_overlay,
        );

        use crate::ui::compare_page::ComparePage;
        let compare_page = ComparePage::new();
        *self.imp().compare_page.borrow_mut() = Some(compare_page.clone());
        content_stack.add_named(&viewer, Some("viewer"));
        content_stack.add_named(&compare_page, Some("compare"));
        let table = self.setup_table();
        content_stack.add_named(table.page.widget(), Some("table"));

        {
            let window_weak = self.downgrade();
            compare_page.set_close_cb(move |survivors| {
                if let Some(window) = window_weak.upgrade() {
                    window.exit_compare_mode(survivors);
                }
            });
            let window_weak = self.downgrade();
            compare_page.set_use_edit_check(move |path| {
                window_weak
                    .upgrade()
                    .is_some_and(|window| window.can_use_edit(path))
            });
            let window_weak = self.downgrade();
            compare_page.set_winner_action_cb(move |path, action| {
                if let Some(window) = window_weak.upgrade() {
                    window.run_compare_winner_action(path, action);
                }
            });
        }

        // Mode keys also work while a header control has focus.
        {
            let keys = gtk4::EventControllerKey::new();
            keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
            keys.connect_key_pressed(move |controller, key, _, modifiers| {
                controller
                    .widget()
                    .and_downcast::<SharprWindow>()
                    .map_or(glib::Propagation::Proceed, |window| {
                        window.handle_mode_key(key, modifiers)
                    })
            });
            keys.connect_key_released(move |controller, key, _, _| {
                let window = controller.widget().and_downcast::<SharprWindow>();
                if let Some(edit) = window.and_then(|window| window.edit_session()) {
                    edit.key_released(key);
                }
            });
            self.add_controller(keys);
        }
        // Anything that switches the content away from Compare (opening a
        // folder, searching) closes it properly, keeping the survivors.
        {
            let page = compare_page.clone();
            let window_weak = self.downgrade();
            content_stack.connect_visible_child_name_notify(move |stack| {
                let Some(window) = window_weak.upgrade() else {
                    return;
                };
                if stack.visible_child_name().as_deref() != Some("compare")
                    && is_comparing(window.upcast_ref())
                {
                    let page = page.clone();
                    glib::idle_add_local_once(move || {
                        if !page.survivors().is_empty() {
                            page.close();
                        }
                    });
                }
            });
        }

        let compare_action = gio::SimpleAction::new("compare", None);
        compare_action.set_enabled(false);
        {
            let window_weak = self.downgrade();
            compare_action.connect_activate(move |_, _| {
                if let Some(window) = window_weak.upgrade() {
                    window.compare_selected();
                }
            });
        }
        self.add_action(&compare_action);
        self.setup_show_similar();
        self.setup_replace_originals();
        self.install_compare_shortcut();
        self.setup_bucket_repeat();
        self.setup_library_root();
        self.setup_root_watch();
        {
            let compare_action = compare_action.clone();
            let weak = self.downgrade();
            filmstrip.connect_action_selection_changed(move |count| {
                compare_action.set_enabled(count >= 2);
                if let Some(win) = weak.upgrade() {
                    win.show_search_selection(count);
                    win.queue_browse_entries();
                }
            });
        }
        {
            // Rows arriving or leaving change what Table would take.
            let store = state.borrow().library.store.clone();
            let weak = self.downgrade();
            store.connect_items_changed(move |_, _, _, _| {
                if let Some(win) = weak.upgrade() {
                    win.queue_browse_entries();
                }
            });
            self.queue_browse_entries();
        }

        content_stack.set_visible_child_name("welcome");

        // The receipt line floats at the viewer's foot, and the on-demand
        // search overlay floats near the top without shifting layout.
        let viewer_overlay = gtk4::Overlay::new();
        viewer_overlay.set_vexpand(true);
        viewer_overlay.set_child(Some(&content_stack));
        viewer_overlay.add_overlay(receipt_line.widget());
        viewer_overlay.add_overlay(&search_overlay);
        viewer_toolbar.append(&viewer_overlay);
        inner_split.set_content(Some(&viewer_toolbar));

        // Dismiss the floating search overlay when clicking outside it.
        {
            let click_away = gtk4::GestureClick::new();
            click_away.set_propagation_phase(gtk4::PropagationPhase::Capture);
            let weak = self.downgrade();
            let split_weak = outer_split.downgrade();
            click_away.connect_pressed(move |_, _, x, y| {
                let (Some(win), Some(split)) = (weak.upgrade(), split_weak.upgrade()) else {
                    return;
                };
                if !win.search_overlay_visible() {
                    return;
                }
                let picked = split.pick(x, y, gtk4::PickFlags::DEFAULT);
                let in_overlay =
                    picked.as_ref().is_some_and(|w| {
                        win.imp().search_overlay.borrow().as_ref().is_some_and(|o| {
                            w == o.upcast_ref::<gtk4::Widget>() || w.is_ancestor(o)
                        }) || win.imp().search_button.borrow().as_ref().is_some_and(|b| {
                            w == b.upcast_ref::<gtk4::Widget>() || w.is_ancestor(b)
                        })
                    });
                if !in_overlay {
                    win.dismiss_search_overlay(false);
                }
            });
            outer_split.add_controller(click_away);
        }

        // Outer split: explorer sidebar | inner_split.
        outer_split.set_sidebar(Some(&sidebar));
        inner_split.set_vexpand(true);
        outer_split.set_content(Some(&inner_split));

        transfer::spring_open(&sidebar_toggle, &outer_split);
        sidebar_toggle.set_active(true);
        sidebar_toggle
            .bind_property("active", &outer_split, "show-sidebar")
            .flags(glib::BindingFlags::SYNC_CREATE | glib::BindingFlags::BIDIRECTIONAL)
            .build();

        self.setup_mode_panel_guards(&outer_split, &inner_split);
        let outer_split_weak = outer_split.downgrade();
        inner_split.connect_collapsed_notify(move |inner| {
            if inner.is_collapsed() {
                if let Some(outer) = outer_split_weak.upgrade() {
                    outer.suspend();
                }
            }
        });

        // The Library sidebar docks where it, the filmstrip and a useful
        // viewer fit side by side; <= 800 px collapses the filmstrip.
        {
            let inner = inner_split.downgrade();
            outer_split.set_content_need(move |width| {
                let strip = inner.upgrade().map_or(0, |s| s.sidebar_width_in(width));
                strip + VIEWER_MIN_WIDTH
            });
        }
        inner_split.set_collapse_threshold(800);
        {
            let sidebar = sidebar.downgrade();
            outer_split.set_focus_sidebar(move || {
                sidebar
                    .upgrade()
                    .is_some_and(|sidebar| sidebar.focus_current_row())
            });
            let list = filmstrip.imp().list_view.clone();
            outer_split.set_focus_content(move || {
                list.grab_focus();
            });
        }
        self.setup_window_controls(&sidebar, &filmstrip, &viewer_header);
        // The window's content sits under one overlay: the in-window modal
        // sheet host covers it while a sheet is open (D58).
        let root_overlay = gtk4::Overlay::new();
        root_overlay.set_child(Some(&outer_split));
        let sheet_host = crate::ui::sheet_host::SheetHost::new(self, &outer_split);
        root_overlay.add_overlay(sheet_host.widget());
        {
            let list = filmstrip.imp().list_view.clone();
            sheet_host.set_fallback_focus(move || {
                list.grab_focus();
            });
        }
        *self.imp().sheet_host.borrow_mut() = Some(sheet_host);
        crate::ui::look::install(self);
        self.add_css_class("sharpr");
        // The user chose the readout face everywhere (pass 2);
        // SHARPR_LOOK_MONO=numbers shows the numbers-only version.
        self.set_mono_everywhere(std::env::var("SHARPR_LOOK_MONO").as_deref() != Ok("numbers"));
        {
            let motion = gtk4::EventControllerMotion::new();
            motion.set_propagation_phase(gtk4::PropagationPhase::Capture);
            let weak = self.downgrade();
            motion.connect_motion(move |_, x, y| {
                if let Some(win) = weak.upgrade() {
                    win.imp().last_pointer.set(Some((x, y)));
                }
            });
            self.add_controller(motion);
        }
        // The always-visible search box would otherwise take the first focus,
        // sending Delete and the arrow keys to it instead of the filmstrip.
        {
            let list = filmstrip.imp().list_view.clone();
            self.connect_map(move |_| {
                let list = list.clone();
                glib::idle_add_local_once(move || {
                    list.grab_focus();
                });
            });
        }

        self.set_child(Some(&root_overlay));

        // Drive the indicator from the ops event channel.
        {
            let indicator = ops_indicator.clone();
            glib::MainContext::default().spawn_local(async move {
                use crate::ops::queue::OpEvent;
                while let Ok(event) = ops_rx.recv().await {
                    match event {
                        OpEvent::Added { id, title } => {
                            indicator.push_op(id, &title);
                        }
                        OpEvent::Progress { id, fraction } => {
                            indicator.update_op(id, fraction);
                        }
                        OpEvent::Completed(id) => {
                            indicator.complete_op(id);
                        }
                        OpEvent::Failed { id, msg } => {
                            indicator.fail_op(id, &msg);
                        }
                        OpEvent::Dismissed(id) => {
                            indicator.remove_op(id);
                        }
                    }
                }
            });
        }

        {
            let weak = self.downgrade();
            preview_search_entry.set_search_delay(150);
            preview_search_entry.connect_search_changed(move |entry| {
                let Some(win) = weak.upgrade() else { return };
                if win.imp().inline_search_suppressed.get()
                    || win.is_restored_text(entry.text().as_str())
                {
                    return;
                }
                win.take_completed_search_chips(entry, false);
                win.run_scoped_search(entry.text().to_string());
            });
            let weak = self.downgrade();
            preview_search_entry.connect_activate(move |entry| {
                if let Some(win) = weak.upgrade() {
                    win.take_completed_search_chips(entry, true);
                    win.run_scoped_search(entry.text().to_string());
                    if win.search_overlay_visible() && win.browse_has_search() {
                        win.dismiss_search_overlay(true);
                    }
                }
            });
            let weak = self.downgrade();
            preview_search_entry.connect_changed(move |entry| {
                if let Some(win) = weak.upgrade() {
                    win.rebuild_search_suggestions(entry.text().as_str());
                    win.sync_active_search_pill();
                }
            });
            let weak = self.downgrade();
            let key = gtk4::EventControllerKey::new();
            key.set_propagation_phase(gtk4::PropagationPhase::Capture);
            key.connect_key_pressed(move |_, key, _, modifiers| {
                let plain = !modifiers.intersects(
                    gdk4::ModifierType::CONTROL_MASK
                        | gdk4::ModifierType::ALT_MASK
                        | gdk4::ModifierType::SHIFT_MASK,
                );
                if key != gtk4::gdk::Key::Escape || !plain {
                    return glib::Propagation::Proceed;
                }
                if let Some(win) = weak.upgrade() {
                    if win.search_overlay_visible() {
                        win.dismiss_search_overlay(true);
                        return glib::Propagation::Stop;
                    }
                }
                glib::Propagation::Proceed
            });
            search_overlay.add_controller(key);
        }

        {
            let content_stack_c = content_stack.clone();
            let window_weak = self.downgrade();
            let type_to_search = gtk4::EventControllerKey::new();
            type_to_search.connect_key_pressed(move |controller, key, _, state| {
                let Some(widget) = controller.widget() else {
                    return glib::Propagation::Proceed;
                };
                let Some(window) = widget.downcast_ref::<gtk4::Window>() else {
                    return glib::Propagation::Proceed;
                };
                if let Some(focus) = gtk4::prelude::GtkWindowExt::focus(window) {
                    if focus.is::<gtk4::Text>() || focus.is::<gtk4::SearchEntry>() {
                        return glib::Propagation::Proceed;
                    }
                }
                if !(state.is_empty() || state == gtk4::gdk::ModifierType::SHIFT_MASK) {
                    return glib::Propagation::Proceed;
                }
                let Some(ch) = key.to_unicode() else {
                    return glib::Propagation::Proceed;
                };
                // Space stays free for viewing and Compare (decision D7);
                // Compare's own keys include printable ones.
                if ch.is_control()
                    || ch.is_whitespace()
                    || file_actions_blocked(window.upcast_ref())
                    || window
                        .downcast_ref::<SharprWindow>()
                        .is_some_and(SharprWindow::has_modal_sheet)
                {
                    return glib::Propagation::Proceed;
                }
                let Some(win) = window_weak.upgrade() else {
                    return glib::Propagation::Proceed;
                };
                let Some(entry) = win.imp().inline_search_entry.borrow().clone() else {
                    return glib::Propagation::Proceed;
                };
                content_stack_c.set_visible_child_name("viewer");
                if ch == '/' {
                    win.show_inline_search();
                    return glib::Propagation::Stop;
                }
                let was_open = win.search_overlay_visible();
                win.show_inline_search();
                if !was_open && !win.browse_has_search() {
                    win.imp().inline_search_suppressed.set(true);
                    entry.set_text("");
                    win.imp().inline_search_suppressed.set(false);
                }
                let mut text = entry.text().to_string();
                text.push(ch);
                entry.set_text(&text);
                entry.grab_focus();
                entry.set_position(-1);
                glib::Propagation::Stop
            });
            self.add_controller(type_to_search);
        }

        // -----------------------------------------------------------------------
        // Alt+Left / Alt+Right — navigate between images.
        // Scoped to the window so it fires regardless of focus position.
        // -----------------------------------------------------------------------
        // Right-click → Info: show the clicked image, then its Info panel (D18).
        {
            let state_c = state.clone();
            let filmstrip_c = filmstrip.clone();
            let viewer_c = viewer.clone();
            filmstrip.connect_info_requested(move |path| {
                let index = state_c.borrow().library.index_of_path(&path);
                if let Some(index) = index {
                    filmstrip_c.navigate_to(index);
                }
                viewer_c.show_info();
            });
        }

        // Crop, WebP and Resize Copy from the right-click menu.
        {
            let window_weak = self.downgrade();
            filmstrip.connect_copy_requested(move |kind, sources| {
                if let Some(window) = window_weak.upgrade() {
                    window.present_copy_dialog(kind, sources);
                }
            });
        }

        // Browse and Table use the same bucket picker and writer.
        {
            let weak = self.downgrade();
            filmstrip.connect_add_to_collection_requested(move |paths| {
                if let Some(window) = weak.upgrade() {
                    window.pick_buckets_for_paths(paths, None);
                }
            });
        }

        // Removing bucket membership uses the same transactional worker.
        {
            let weak = self.downgrade();
            filmstrip.connect_remove_from_collection_requested(move |paths| {
                if let Some(win) = weak.upgrade() {
                    let bucket = {
                        let state = win.imp().state.borrow();
                        match (&state.scope, &state.bucket_members) {
                            (ViewScope::Collection(id), Some((cached, members)))
                                if cached == id
                                    && paths.iter().all(|path| members.contains(path)) =>
                            {
                                Some(*id)
                            }
                            _ => None,
                        }
                    };
                    if let Some(id) = bucket {
                        win.change_collection_tags(id, paths, true);
                    }
                }
            });
        }

        self.setup_nav_shortcuts(
            state.clone(),
            filmstrip.clone(),
            viewer.clone(),
            content_stack.clone(),
        );
        sidebar.refresh_active_library(state.clone());
        self.start_bucket_upgrade();

        // -----------------------------------------------------------------------
        // Restore last folder
        // -----------------------------------------------------------------------
        let last_folder = state.borrow().settings.last_folder.clone();
        let start_folder = last_folder
            .filter(|p| p.is_dir())
            .or_else(|| sidebar.first_folder_path());

        // Defer by one idle cycle so widgets are realized before we call
        // open_folder() and apply its initial sidebar selection.
        //
        // Guard: if the sidebar's folder-tree rebuild callback already fired and
        // opened this same folder (via emit_folder_selected), skip the duplicate
        // open to avoid bumping the thumbnail generation twice and discarding the
        // in-progress folder scan.
        if let Some(folder) = start_folder {
            let state_startup = state.clone();
            glib::idle_add_local_once(move || {
                if matches!(&state_startup.borrow().scope, ViewScope::Folder(f) if f == &folder) {
                    return;
                }
                open_folder(folder);
            });
        }
    }

    pub fn enter_presentation_mode(&self) {
        let imp = self.imp();
        if imp.presentation_mode.get() {
            return;
        }
        imp.presentation_mode.set(true);
        *imp.presentation_panels.borrow_mut() = Some(self.hide_side_panels());
        if let Some(header) = imp.presentation_header.borrow().as_ref() {
            header.set_visible(
                imp.mode_header
                    .borrow()
                    .as_ref()
                    .is_some_and(mode_header::ModeHeader::active),
            );
        }
        self.fullscreen();
    }

    pub fn exit_presentation_mode(&self) {
        let imp = self.imp();
        if !imp.presentation_mode.get() {
            return;
        }
        imp.presentation_mode.set(false);
        if let Some(saved) = imp.presentation_panels.borrow_mut().take() {
            self.restore_side_panels(saved);
        }
        if let Some(header) = imp.presentation_header.borrow().as_ref() {
            header.set_visible(true);
        }
        self.unfullscreen();

        if let Some(viewer) = imp.viewer.borrow().as_ref() {
            let viewer = viewer.clone();
            glib::timeout_add_local_once(std::time::Duration::from_millis(200), move || {
                viewer.reset_zoom();
            });
        }
    }

    pub(crate) fn presentation_mode(&self) -> bool {
        self.imp().presentation_mode.get()
    }

    pub fn toggle_presentation_mode(&self) {
        if self.imp().presentation_mode.get() {
            self.exit_presentation_mode();
        } else {
            self.enter_presentation_mode();
        }
    }

    /// Wire Alt+Left / Alt+Right to advance the image selection.
    fn setup_nav_shortcuts(
        &self,
        state: Rc<RefCell<AppState>>,
        filmstrip: FilmstripPane,
        viewer: ViewerPane,
        content_stack: gtk4::Stack,
    ) {
        let shortcuts = gtk4::ShortcutController::new();
        shortcuts.set_name(Some("sharpr-window"));
        // Managed scope means the window itself handles these even when a child
        // widget has focus.
        shortcuts.set_scope(gtk4::ShortcutScope::Managed);

        let make_action = |state: Rc<RefCell<AppState>>,
                           filmstrip: FilmstripPane,
                           _viewer: ViewerPane,
                           delta: i32| {
            gtk4::CallbackAction::new(move |_, _| {
                let new_index = {
                    let Ok(mut st) = state.try_borrow_mut() else {
                        return glib::Propagation::Proceed;
                    };
                    st.library.navigate(delta)
                };
                if let Some(index) = new_index {
                    filmstrip.navigate_to(index);
                }
                glib::Propagation::Stop
            })
        };

        shortcuts.add_shortcut(gtk4::Shortcut::new(
            Some(gtk4::ShortcutTrigger::parse_string("<Alt>Left").unwrap()),
            Some(make_action(
                state.clone(),
                filmstrip.clone(),
                viewer.clone(),
                -1,
            )),
        ));
        shortcuts.add_shortcut(gtk4::Shortcut::new(
            Some(gtk4::ShortcutTrigger::parse_string("<Alt>Right").unwrap()),
            Some(make_action(
                state.clone(),
                filmstrip.clone(),
                viewer.clone(),
                1,
            )),
        ));

        // F11 and viewer double-click share the mode-aware presentation action.
        shortcuts.add_shortcut(gtk4::Shortcut::new(
            Some(gtk4::ShortcutTrigger::parse_string("F11").unwrap()),
            Some(gtk4::NamedAction::new("win.toggle-presentation")),
        ));

        // Escape — Exit presentation mode.
        shortcuts.add_shortcut(gtk4::Shortcut::new(
            Some(gtk4::ShortcutTrigger::parse_string("Escape").unwrap()),
            Some(gtk4::CallbackAction::new(move |widget, _| {
                if let Some(win) = widget.downcast_ref::<SharprWindow>() {
                    if win.browse_escape() {
                        return glib::Propagation::Stop;
                    }
                    if win.imp().presentation_mode.get() {
                        win.exit_presentation_mode();
                        return glib::Propagation::Stop;
                    }
                }
                glib::Propagation::Proceed
            })),
        ));

        // Browse Escape runs first, in the capture phase, so a list row or
        // a split view around the focus can't take it: modal sheet or
        // dialog, then popover (both keep their own keys: Browse isn't live
        // or the focus is in them), then Info, search or Similar, the
        // explicit selection, and last fullscreen (D58).
        let browse_escape = gtk4::EventControllerKey::new();
        browse_escape.set_name(Some("sharpr-browse-escape"));
        browse_escape.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let weak = self.downgrade();
        browse_escape.connect_key_pressed(move |_, key, _, modifiers| {
            let plain = !modifiers.intersects(
                gdk4::ModifierType::CONTROL_MASK
                    | gdk4::ModifierType::ALT_MASK
                    | gdk4::ModifierType::SHIFT_MASK,
            );
            let Some(win) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if key == gdk4::Key::Escape
                && plain
                && win.browse_shortcut_allowed()
                && win.browse_escape()
            {
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        self.add_controller(browse_escape);

        // Presentation mode navigation (Global scope to override ScrolledWindow arrow consumption).
        let presentation_shortcuts = gtk4::ShortcutController::new();
        presentation_shortcuts.set_name(Some("sharpr-presentation"));
        presentation_shortcuts.set_scope(gtk4::ShortcutScope::Global);
        presentation_shortcuts.set_propagation_phase(gtk4::PropagationPhase::Capture);

        let make_presentation_nav =
            |state: Rc<RefCell<AppState>>, filmstrip: FilmstripPane, delta: i32| {
                gtk4::CallbackAction::new(move |widget, _| {
                    if let Some(win) = widget.downcast_ref::<SharprWindow>() {
                        if !win.imp().presentation_mode.get()
                            || file_actions_blocked(widget)
                            || win.has_modal_sheet()
                        {
                            return glib::Propagation::Proceed;
                        }
                        // Avoid triggering if we are in a text entry (e.g. search)
                        if let Some(focus) = gtk4::prelude::GtkWindowExt::focus(win) {
                            if focus.is::<gtk4::Text>() || focus.is::<gtk4::SearchEntry>() {
                                return glib::Propagation::Proceed;
                            }
                        }
                    } else {
                        return glib::Propagation::Proceed;
                    }

                    let new_index = {
                        let Ok(mut st) = state.try_borrow_mut() else {
                            return glib::Propagation::Proceed;
                        };
                        if st.library.image_count() == 0 {
                            return glib::Propagation::Proceed;
                        }
                        if delta == -999999 {
                            st.library.selected_index = Some(0);
                            Some(0)
                        } else if delta == 999999 {
                            let last = st.library.image_count().saturating_sub(1);
                            st.library.selected_index = Some(last);
                            Some(last)
                        } else {
                            st.library.navigate(delta)
                        }
                    };
                    if let Some(index) = new_index {
                        filmstrip.navigate_to(index);
                    }
                    glib::Propagation::Stop
                })
            };

        for (trigger, delta) in [
            ("Up", -1),
            ("Down", 1),
            ("Left", -1),
            ("Right", 1),
            ("Page_Up", -5),
            ("Page_Down", 5),
            ("Home", -999999),
            ("End", 999999),
        ] {
            presentation_shortcuts.add_shortcut(gtk4::Shortcut::new(
                Some(gtk4::ShortcutTrigger::parse_string(trigger).unwrap()),
                Some(make_presentation_nav(
                    state.clone(),
                    filmstrip.clone(),
                    delta,
                )),
            ));
        }
        self.add_controller(presentation_shortcuts);

        // F9 — Toggle Library sidebar.
        shortcuts.add_shortcut(gtk4::Shortcut::new(
            Some(gtk4::ShortcutTrigger::parse_string("F9").unwrap()),
            Some(gtk4::CallbackAction::new(move |widget, _| {
                if let Some(win) = widget.downcast_ref::<SharprWindow>() {
                    win.toggle_library_sidebar();
                }
                glib::Propagation::Stop
            })),
        ));

        // Ctrl+F — reveal and focus inline search.
        shortcuts.add_shortcut(gtk4::Shortcut::new(
            Some(gtk4::ShortcutTrigger::parse_string("<Control>F").unwrap()),
            Some(gtk4::CallbackAction::new(move |widget, _| {
                if let Some(window) = widget.downcast_ref::<SharprWindow>() {
                    if file_actions_blocked(window.upcast_ref()) {
                        return glib::Propagation::Stop;
                    }
                    content_stack.set_visible_child_name("viewer");
                    window.show_inline_search();
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            })),
        ));

        // Shift+F10 and Menu follow focus before falling back to the image.
        {
            let strip = filmstrip.clone();
            let viewer = viewer.clone();
            shortcuts.add_shortcut(gtk4::Shortcut::new(
                gtk4::ShortcutTrigger::parse_string("<Shift>F10|Menu"),
                Some(gtk4::CallbackAction::new(move |widget, _| {
                    let Some(win) = widget.downcast_ref::<SharprWindow>() else {
                        return glib::Propagation::Proceed;
                    };
                    if win.browse_shortcut_allowed()
                        && (win.open_focused_sidebar_menu()
                            || strip.open_context_menu_for_current()
                            || strip.open_keyboard_viewer_menu(&viewer))
                    {
                        return glib::Propagation::Stop;
                    }
                    glib::Propagation::Proceed
                })),
            ));
        }

        // Ctrl+G — the 16:9 viewer guide (decision D36).
        {
            let viewer_g = viewer.clone();
            shortcuts.add_shortcut(gtk4::Shortcut::new(
                Some(gtk4::ShortcutTrigger::parse_string("<Control>g").unwrap()),
                Some(gtk4::CallbackAction::new(move |widget, _| {
                    if text_input_has_focus(widget) || file_actions_blocked(widget) {
                        return glib::Propagation::Proceed;
                    }
                    viewer_g.toggle_guide();
                    glib::Propagation::Stop
                })),
            ));
        }

        for (trigger, apply) in [
            (
                "<Control>a",
                Self::browse_select_all as fn(&Self, &FilmstripPane) -> bool,
            ),
            ("<Control>b", |_, strip| {
                strip.request_add_selection_to_bucket()
            }),
            ("<Control><Alt>c", |win, strip| {
                win.copy_files(strip.selected_paths_for_action(), false)
            }),
            ("<Control>x", |win, strip| {
                win.copy_files(strip.selected_paths_for_action(), true)
            }),
            ("<Control>v", |win, _| win.paste_files()),
            ("<Control>c", |_, strip| {
                strip.selected_single_path().is_some_and(|path| {
                    strip.copy_image_to_clipboard(&path);
                    true
                })
            }),
            ("<Control>d", |_, strip| {
                strip.selected_single_path().is_some_and(|path| {
                    strip.emit_duplicate_requested(path);
                    true
                })
            }),
            ("<Control>e", |win, strip| {
                match strip.selected_single_path() {
                    Some(path) => win.edit_picture(path, None),
                    None => win.add_receipt(crate::ui::receipt::Receipt::new(
                        "Select one picture to edit",
                    )),
                }
                true
            }),
            ("<Control><Shift>e", |_, strip| {
                strip.request_export_selection()
            }),
            ("<Control>i", |_, strip| {
                strip.selected_single_path().is_some_and(|path| {
                    strip.request_selected_info(path);
                    true
                })
            }),
            ("<Control><Shift>s", |win, strip| {
                strip.selected_single_path().is_some_and(|path| {
                    let _ = gtk4::prelude::WidgetExt::activate_action(
                        win,
                        "win.show-similar",
                        Some(&path.to_string_lossy().to_variant()),
                    );
                    true
                })
            }),
            ("<Control><Shift>g", |win, strip| {
                let explicit = win.imp().state.borrow().selection.explicit;
                let viewed_with_guide = if explicit {
                    None
                } else {
                    win.imp_viewer()
                        .filter(ViewerPane::guide_visible)
                        .and_then(|viewer| viewer.current_path())
                };
                viewed_with_guide
                    .or_else(|| strip.selected_single_path())
                    .is_some_and(|path| {
                        win.present_copy_dialog(crate::ui::filmstrip::CopyKind::Crop, vec![path]);
                        true
                    })
            }),
            ("<Control><Alt>g", |win, strip| {
                strip.selected_single_path().is_some_and(|path| {
                    win.present_copy_dialog(crate::ui::filmstrip::CopyKind::CropPhone, vec![path]);
                    true
                })
            }),
            ("Return", |win, strip| {
                let Some(focus) = gtk4::prelude::GtkWindowExt::focus(win) else {
                    return false;
                };
                let image_focus = focus.is_ancestor(strip)
                    || win.imp_viewer().is_some_and(|viewer| {
                        focus == *viewer.upcast_ref::<gtk4::Widget>() || focus.is_ancestor(&viewer)
                    });
                image_focus
                    && strip.selected_single_path().is_some_and(|path| {
                        strip.open_in_default_viewer(&path);
                        true
                    })
            }),
            ("F2", |_, strip| {
                strip.selected_single_path().is_some_and(|path| {
                    strip.emit_rename_requested(path);
                    true
                })
            }),
            ("Delete", |win, strip| {
                let paths = strip.selected_paths_for_action();
                if paths.is_empty() {
                    return false;
                }
                win.trash_paths(paths);
                true
            }),
            // The receipt on screen, and only that one (D58).
            ("<Control>z", |win, _| {
                win.activate_receipt_key(crate::ui::receipt::ReceiptKey::Undo)
            }),
        ] {
            let strip = filmstrip.clone();
            shortcuts.add_shortcut(gtk4::Shortcut::new(
                gtk4::ShortcutTrigger::parse_string(trigger),
                Some(gtk4::CallbackAction::new(move |widget, _| {
                    let Some(win) = widget.downcast_ref::<SharprWindow>() else {
                        return glib::Propagation::Proceed;
                    };
                    if win.browse_shortcut_allowed() && apply(win, &strip) {
                        glib::Propagation::Stop
                    } else {
                        glib::Propagation::Proceed
                    }
                })),
            ));
        }

        // Context-menu "Move to Trash" from filmstrip.
        {
            let window_weak = self.downgrade();
            filmstrip.connect_trash_requested(move |paths| {
                if let Some(window) = window_weak.upgrade() {
                    window.trash_paths(paths);
                }
            });
        }

        // "Copy to Folder…" and "Move to Folder…": pick a destination folder,
        // then copy or move the selected files there on the file worker.
        for moving in [false, true] {
            let window_weak = self.downgrade();
            let on_request = move |paths: Vec<PathBuf>| {
                if let Some(win) = window_weak.upgrade() {
                    win.prompt_transfer_to_folder(paths, moving);
                }
            };
            if moving {
                filmstrip.connect_move_to_folder_requested(on_request);
            } else {
                filmstrip.connect_copy_to_folder_requested(on_request);
            }
        }

        // "Rename…": the name in a field, the extension as a chip beside it.
        {
            let window_weak = self.downgrade();
            filmstrip.connect_rename_requested(move |path| {
                if let Some(win) = window_weak.upgrade() {
                    win.present_rename_sheet(path);
                }
            });
        }

        // "Duplicate…" — copy file in-place with a non-colliding name, no dialog.
        {
            let window_weak = self.downgrade();
            filmstrip.connect_duplicate_requested(move |path| {
                if let Some(win) = window_weak.upgrade() {
                    win.duplicate_file(path);
                }
            });
        }

        self.add_controller(shortcuts);
    }

    fn browse_select_all(&self, strip: &FilmstripPane) -> bool {
        strip.select_all();
        true
    }

    pub(super) fn search_overlay_visible(&self) -> bool {
        self.imp()
            .search_overlay
            .borrow()
            .as_ref()
            .is_some_and(|o| o.is_visible())
    }

    pub(super) fn search_overlay_has_focus(&self) -> bool {
        let Some(focus) = gtk4::prelude::GtkWindowExt::focus(self) else {
            return false;
        };
        self.imp()
            .search_overlay
            .borrow()
            .as_ref()
            .is_some_and(|o| {
                o.is_visible() && (focus == *o.upcast_ref::<gtk4::Widget>() || focus.is_ancestor(o))
            })
    }

    fn show_inline_search(&self) {
        if file_actions_blocked(self.upcast_ref()) {
            return;
        }
        // Close any collapsed overlay sidebar so the floating search card
        // never opens behind a split scrim.
        for split in [
            &self.imp().presentation_outer_split,
            &self.imp().presentation_inner_split,
        ] {
            if let Some(split) = split.borrow().as_ref() {
                if split.is_collapsed() && split.shows_sidebar() {
                    split.set_show_sidebar(false);
                }
            }
        }
        if !self.search_overlay_visible() {
            let prior = gtk4::prelude::GtkWindowExt::focus(self).filter(|w| {
                !self
                    .imp()
                    .search_overlay
                    .borrow()
                    .as_ref()
                    .is_some_and(|o| w == o.upcast_ref::<gtk4::Widget>() || w.is_ancestor(o))
            });
            *self.imp().search_restore_focus.borrow_mut() = prior.map(|w| w.downgrade());
        }
        // Pre-warm the visual search query server while the user types.
        if let Some(searcher) = self.imp().visual_searcher.borrow().as_ref() {
            searcher.warm_up();
        }
        if let Some(overlay) = self.imp().search_overlay.borrow().as_ref() {
            overlay.set_visible(true);
        }
        self.sync_active_search_pill();
        if let Some(entry) = self.imp().inline_search_entry.borrow().as_ref() {
            entry.set_can_focus(true);
            entry.grab_focus();
            entry.set_position(-1);
        }
    }

    /// Hides the floating search overlay without clearing an active filter.
    /// Any active query remains visible as the compact headerbar filter pill.
    pub(super) fn dismiss_search_overlay(&self, restore_focus: bool) {
        if let Some(overlay) = self.imp().search_overlay.borrow().as_ref() {
            // Release focus before hiding so GTK never walks focus to the
            // sidebar folder list when the search entry unmaps.
            self.release_focus_in(overlay.upcast_ref());
            overlay.set_visible(false);
        }
        self.sync_active_search_pill();
        let prior = self.imp().search_restore_focus.borrow_mut().take();
        if restore_focus {
            if let Some(widget) = prior
                .and_then(|w| w.upgrade())
                .filter(|w| w.is_mapped() && w.is_visible() && w.is_sensitive() && w.can_focus())
            {
                widget.grab_focus();
                return;
            }
            if let Some(filmstrip) = self.imp().filmstrip.borrow().as_ref() {
                filmstrip.imp().list_view.grab_focus();
            }
        }
    }

    pub(super) fn close_browse_search(&self) {
        let snapshot = self.imp().browse_snapshot.borrow_mut().take();
        self.clear_inline_search(true);
        *self.imp().browse_snapshot.borrow_mut() = snapshot;
        self.restore_browse_view();
        self.sync_active_search_pill();
    }

    fn clear_inline_search(&self, hide: bool) {
        self.imp().inline_search_suppressed.set(true);
        if let Some(button) = self.imp().search_whole_library.borrow().as_ref() {
            button.set_active(false);
        }
        self.imp().browse_snapshot.borrow_mut().take();
        *self.imp().browse_options.borrow_mut() = Default::default();
        self.set_search_cues(Default::default());
        self.show_search_status(None);
        self.rebuild_search_chips();
        let next_gen = self.imp().inline_search_generation.get().wrapping_add(1);
        self.imp().inline_search_generation.set(next_gen);
        self.imp()
            .browse_generation
            .store(next_gen, std::sync::atomic::Ordering::Relaxed);
        self.imp().inline_search_suppressed.set(true);
        if let Some(entry) = self.imp().inline_search_entry.borrow().as_ref() {
            entry.set_text("");
        }
        self.imp().inline_search_suppressed.set(false);
        self.update_search_placeholder();
        if hide {
            if let Some(overlay) = self.imp().search_overlay.borrow().as_ref() {
                overlay.set_visible(false);
            }
            self.imp().search_restore_focus.borrow_mut().take();
            if let Some(filmstrip) = self.imp().filmstrip.borrow().as_ref() {
                filmstrip.imp().list_view.grab_focus();
            }
        }
        self.sync_active_search_pill();
    }

    /// Drain thumbnail results from the worker pool on the GLib main context.
    /// For each result: construct a `MemoryTexture` on the main thread,
    /// find the matching `ImageEntry` in the store, and update it.
    fn bump_thumbnail_generation(&self, reason: &str) -> Option<u64> {
        let gen = self
            .imp()
            .thumbnail_worker
            .borrow()
            .as_ref()
            .map(|worker| worker.bump_generation())?;
        crate::bench_event!(
            "thumbnail.generation_bump",
            serde_json::json!({
                "gen": gen,
                "reason": reason,
            }),
        );
        Some(gen)
    }

    fn complete_thumbnail_ops(&self) {
        if let Some(op) = self.imp().global_thumbnail_op.borrow_mut().take() {
            op.complete();
        }
    }

    fn start_thumbnail_poll(&self, state: Rc<RefCell<AppState>>, filmstrip: FilmstripPane) {
        let result_rx = self.imp().result_rx.borrow().clone();
        let Some(rx) = result_rx else { return };
        let window_weak = self.downgrade();

        glib::MainContext::default().spawn_local(async move {
            while let Ok(response) = rx.recv().await {
                use gdk4::{MemoryFormat, MemoryTexture};
                use glib::Bytes;

                // A response queued before a folder switch can arrive after it.
                let current_gen = window_weak.upgrade().and_then(|window| {
                    window
                        .imp()
                        .thumbnail_worker
                        .borrow()
                        .as_ref()
                        .map(|worker| worker.current_generation())
                });
                if current_gen.is_some_and(|current| current != response.gen()) {
                    crate::bench_event!(
                        "thumbnail.apply_skipped",
                        serde_json::json!({
                            "gen": response.gen(),
                            "reason": "stale_generation",
                        }),
                    );
                    continue;
                }

                let (result_path, result_data) = match response {
                    ThumbnailWorkerResponse::Success { result, .. } => {
                        (result.path.clone(), Some(result))
                    }
                    ThumbnailWorkerResponse::Failed { path, .. } => (path, None),
                };

                if let Some(result) = result_data {
                    let source = result.source;
                    let worker_ms = result.worker_ms;
                    let bytes = Bytes::from_owned(result.rgba_bytes);
                    let texture = MemoryTexture::new(
                        result.width as i32,
                        result.height as i32,
                        MemoryFormat::R8g8b8a8,
                        &bytes,
                        (result.width * 4) as usize,
                    );

                    // Virtual views can contain duplicate paths. Update every matching
                    // row there; normal folders keep the O(1) path lookup.
                    let mut applied_indices = Vec::new();
                    {
                        let st = state.borrow();
                        let entries = st.library.entries_for_path(&result_path);
                        if entries.is_empty() {
                            crate::bench_event!(
                                "thumbnail.apply_skipped",
                                serde_json::json!({
                                    "path": result_path.display().to_string(),
                                    "source": source,
                                    "reason": "not_in_active_view",
                                }),
                            );
                        } else {
                            for (idx, entry) in entries {
                                entry
                                    .set_thumbnail(Some(texture.clone().upcast::<gdk4::Texture>()));
                                applied_indices.push(idx);
                            }
                        }
                    }

                    // Cache the texture in LibraryManager (needs mut borrow).
                    {
                        let mut st = state.borrow_mut();
                        st.library.insert_thumbnail(
                            result_path.clone(),
                            texture.upcast(),
                            !applied_indices.is_empty(),
                        );
                        if !applied_indices.is_empty() {
                            let (active_cache_len, global_cache_len, global_cache_max) =
                                st.library.thumbnail_cache_stats();
                            crate::bench_event!(
                                "thumbnail.apply",
                                serde_json::json!({
                                    "path": result_path.display().to_string(),
                                    "indices": applied_indices,
                                    "source": source,
                                    "worker_ms": worker_ms,
                                    "active_cache_len": active_cache_len,
                                    "global_cache_len": global_cache_len,
                                    "global_cache_max": global_cache_max,
                                }),
                            );
                        }
                    }
                } else {
                    // Handle failure by marking the entry as failed in the library.
                    let st = state.borrow();
                    for (_, entry) in st.library.entries_for_path(&result_path) {
                        entry.set_thumbnail_failed(true);
                    }
                }

                filmstrip.mark_thumbnail_ready(&result_path);
            }

            if let Some(window) = window_weak.upgrade() {
                if let Some(op) = window.imp().global_thumbnail_op.borrow_mut().take() {
                    op.complete();
                }
            }
        });
    }

    fn start_sharpness_poll(&self, state: Rc<RefCell<AppState>>, viewer: ViewerPane) {
        let rx = self.imp().sharpness_result_rx.borrow().clone();
        let Some(rx) = rx else { return };

        glib::MainContext::default().spawn_local(async move {
            while let Ok(result) = rx.recv().await {
                let norm = crate::quality::blur::normalize_sharpness(result.score);

                // Update the ImageEntry in the library model.
                if let Some(entry) = state.borrow().library.entry_for_path(&result.path) {
                    entry.set_sharpness_score(result.score);
                }

                // Update the viewer chip if this image is currently displayed.
                viewer.apply_sharpness(result.path.as_path(), norm);
            }
        });
    }

    /// Puts the desktop's window buttons on the window's outer edges: the end
    /// side over the viewer, the start side over whichever column is first.
    fn setup_window_controls(
        &self,
        sidebar: &SidebarPane,
        filmstrip: &FilmstripPane,
        viewer_header: &gtk4::HeaderBar,
    ) {
        let sidebar_header = sidebar.imp().header_bar.borrow().clone();
        let strip_header = filmstrip.imp().header_bar.borrow().clone();
        let viewer_header = viewer_header.clone();
        let (Some(outer), Some(inner)) = (
            self.imp().presentation_outer_split.borrow().clone(),
            self.imp().presentation_inner_split.borrow().clone(),
        ) else {
            return;
        };
        for header in [&sidebar_header, &strip_header].into_iter().flatten() {
            header.set_show_title_buttons(true);
        }
        viewer_header.set_show_title_buttons(true);
        let splits = [outer.downgrade(), inner.downgrade()];
        let sync: Rc<dyn Fn()> = Rc::new(move || {
            let [Some(outer), Some(inner)] = splits.each_ref().map(|split| split.upgrade()) else {
                return;
            };
            let docked = |split: &SplitView| split.shows_sidebar() && !split.is_collapsed();
            let (start, end) = crate::ui::look::window_controls();
            let at_start = |first: bool| format!("{}:", if first { start.as_str() } else { "" });
            // An open overlay covers the strip's start, and brings its own.
            if let Some(header) = &sidebar_header {
                header.set_decoration_layout(Some(&at_start(true)));
            }
            if let Some(header) = &strip_header {
                header.set_decoration_layout(Some(&at_start(!docked(&outer))));
            }
            let alone = !docked(&outer) && !docked(&inner);
            viewer_header.set_decoration_layout(Some(&format!("{}{end}", at_start(alone))));
        });
        sync();
        for split in [&outer, &inner] {
            let changed = sync.clone();
            split.connect_collapsed_notify(move |_| changed());
            let changed = sync.clone();
            split.connect_show_sidebar_notify(move |_| changed());
        }
        if let Some(settings) = gtk4::Settings::default() {
            let weak = self.downgrade();
            let handler = settings.connect_gtk_decoration_layout_notify(move |_| {
                if weak.upgrade().is_some() {
                    sync();
                }
            });
            let handler = RefCell::new(Some(handler));
            self.connect_destroy(move |_| {
                if let Some(handler) = handler.take() {
                    settings.disconnect(handler);
                }
            });
        }
    }

    /// F9 and View → Sidebar: the Library sidebar, outside the modes.
    fn toggle_library_sidebar(&self) {
        if file_actions_blocked(self.upcast_ref()) {
            return;
        }
        if let Some(outer) = self.imp().presentation_outer_split.borrow().as_ref() {
            outer.set_show_sidebar(!outer.shows_sidebar());
        }
    }

    /// Esc in Browse: forgets a selection chosen on purpose (including
    /// explicit zero). Returns whether explicit selection was active.
    pub(crate) fn clear_explicit_selection(&self) -> bool {
        let cleared = {
            let mut state = self.imp().state.borrow_mut();
            let AppState {
                ref library,
                ref mut selection,
                ..
            } = *state;
            selection.clear_explicit(library)
        };
        if cleared {
            if let Some(filmstrip) = self.imp().filmstrip.borrow().as_ref() {
                filmstrip.refresh_multi_selection_visuals();
            }
        }
        cleared
    }

    /// The Table entry and the selection strip follow the scope, its
    /// images, the selection and the mode; refreshed once per idle.
    pub(super) fn queue_browse_entries(&self) {
        if self.imp().browse_entries_pending.replace(true) {
            return;
        }
        let weak = self.downgrade();
        glib::idle_add_local_once(move || {
            if let Some(win) = weak.upgrade() {
                win.imp().browse_entries_pending.set(false);
                win.refresh_browse_entries();
            }
        });
    }

    pub(super) fn refresh_browse_entries(&self) {
        if let Some(filmstrip) = self.imp().filmstrip.borrow().as_ref() {
            filmstrip.sync_selection_strip();
        }
        let Some(button) = self.imp().table_entry.borrow().clone() else {
            return;
        };
        let live =
            self.browse_live() && self.crop_session().is_none() && self.mask_session().is_none();
        let searching = live && self.browse_has_search();
        let bench = (live && !searching)
            .then(|| self.selected_workbench())
            .flatten();
        let Ok(state) = self.imp().state.try_borrow() else {
            self.queue_browse_entries();
            return;
        };
        let count = state.library.image_count();
        let selected = if state.selection.explicit && state.selection.selected_count() >= 2 {
            crate::ui::state::resolve_targets(&state, None).len()
        } else {
            0
        };
        drop(state);
        let tooltip = if !live || count == 0 {
            "Nothing to put on the table".to_owned()
        } else if selected >= 2 {
            format!("Sort the {selected} selected images on a table · session only · Alt+T")
        } else if let Some(bench) = bench {
            format!(
                "Open {}'s table · layout saved · Alt+T",
                self.bench_label(&bench)
            )
        } else {
            format!(
                "Sort these {count} {} on a table · session only · Alt+T",
                if count == 1 { "image" } else { "images" }
            )
        };
        button.set_sensitive(live && count > 0);
        button.set_tooltip_text(Some(&tooltip));
        let a11y_label = if selected >= 2 {
            format!("Table ({selected} selected)")
        } else {
            "Table".to_owned()
        };
        button.update_property(&[gtk4::accessible::Property::Label(&a11y_label)]);
    }

    fn build_primary_menu() -> gio::Menu {
        let menu = gio::Menu::new();

        let library_section = gio::Menu::new();
        library_section.append(Some("Open Library Root…"), Some("win.choose-library-root"));
        library_section.append(Some("Add Library Root…"), Some("win.add-library-root"));
        let copies = gio::MenuItem::new(Some("Find Copies…"), Some("win.find-duplicates"));
        copies.set_icon(&gio::ThemedIcon::new("sharpr-copies-symbolic"));
        library_section.append_item(&copies);
        library_section.append(Some("Library Overview…"), Some("win.library-overview"));
        menu.append_section(Some("Library"), &library_section);

        // D21, D58: how to reach Table, the sidebar, fullscreen and places.
        let view_section = gio::Menu::new();
        for (label, action, accel) in [
            ("Table", "win.table", "<Alt>t"),
            ("Sidebar", "win.toggle-sidebar", "F9"),
            ("Fullscreen", "win.toggle-presentation", "F11"),
            ("Go To…", "win.go-to", "<Control>l"),
            ("Back", "win.go-back", "<Alt><Shift>Left"),
            ("Forward", "win.go-forward", "<Alt><Shift>Right"),
        ] {
            let item = gio::MenuItem::new(Some(label), Some(action));
            item.set_attribute_value("accel", Some(&accel.to_variant()));
            view_section.append_item(&item);
        }
        menu.append_section(Some("View"), &view_section);

        let app_section = gio::Menu::new();
        app_section.append(Some("Preferences"), Some("win.show-preferences"));
        app_section.append(Some("Help"), Some("win.show-help"));
        menu.append_section(Some("App"), &app_section);

        menu
    }

    fn make_menu_button(menu: &gio::Menu) -> gtk4::MenuButton {
        let popover = gtk4::PopoverMenu::from_model(Some(menu));
        popover.set_has_arrow(false);
        let btn = gtk4::MenuButton::new();
        btn.set_icon_name("open-menu-symbolic");
        btn.set_tooltip_text(Some("Main Menu"));
        btn.set_popover(Some(&popover));
        btn.add_css_class("flat");
        btn
    }

    fn setup_actions(&self, viewer: &ViewerPane) {
        let w = self.downgrade();
        let toggle_presentation_action = gio::SimpleAction::new("toggle-presentation", None);
        toggle_presentation_action.connect_activate(move |_, _| {
            if let Some(win) = w.upgrade() {
                win.toggle_presentation_mode();
            }
        });
        self.add_action(&toggle_presentation_action);

        let toggle_sidebar = gio::SimpleAction::new("toggle-sidebar", None);
        let w = self.downgrade();
        toggle_sidebar.connect_activate(move |_, _| {
            if let Some(win) = w.upgrade() {
                win.toggle_library_sidebar();
            }
        });
        self.add_action(&toggle_sidebar);

        let guide_action =
            gio::SimpleAction::new_stateful("toggle-guide", None, &false.to_variant());
        {
            let viewer_weak = viewer.downgrade();
            guide_action.connect_activate(move |action, _| {
                if let Some(viewer) = viewer_weak.upgrade() {
                    viewer.toggle_guide();
                    action.set_state(&viewer.guide_visible().to_variant());
                }
            });
        }
        self.add_action(&guide_action);

        let zoom_initial = match viewer.zoom_mode() {
            ZoomMode::Fit => "fit",
            ZoomMode::OneToOne => "1:1",
        };
        let zoom_action = gio::SimpleAction::new_stateful(
            "zoom-mode",
            Some(glib::VariantTy::STRING),
            &zoom_initial.to_variant(),
        );
        {
            let viewer_weak = viewer.downgrade();
            zoom_action.connect_activate(move |action, param| {
                let (Some(viewer), Some(param)) = (viewer_weak.upgrade(), param) else {
                    return;
                };
                let mode = if param.str() == Some("1:1") {
                    ZoomMode::OneToOne
                } else {
                    ZoomMode::Fit
                };
                viewer.set_zoom_mode(mode);
                action.set_state(param);
            });
        }
        self.add_action(&zoom_action);

        let help_action = gio::SimpleAction::new("show-help", None);
        let weak = self.downgrade();
        help_action.connect_activate(move |_, _| {
            if let Some(window) = weak.upgrade() {
                crate::ui::help_window::show_help(&window);
            }
        });
        self.add_action(&help_action);

        let manual_action = gio::SimpleAction::new("show-manual", None);
        {
            let window_weak = self.downgrade();
            manual_action.connect_activate(move |_, _| {
                let Some(window) = window_weak.upgrade() else {
                    return;
                };
                crate::ui::help_window::show_help_window(&window);
            });
        }
        self.add_action(&manual_action);

        // The existing action name and Ctrl+? open the Keys Sheet (D58).
        let shortcuts_action = gio::SimpleAction::new("show-help-overlay", None);
        let window_weak = self.downgrade();
        shortcuts_action.connect_activate(move |_, _| {
            if let Some(window) = window_weak.upgrade() {
                window.toggle_keys_sheet();
            }
        });
        self.add_action(&shortcuts_action);

        let pref_action = gio::SimpleAction::new("show-preferences", None);
        {
            let window_weak = self.downgrade();
            pref_action.connect_activate(move |_, _| {
                let Some(window) = window_weak.upgrade() else {
                    return;
                };
                crate::ui::preferences::present(&window);
            });
        }
        self.add_action(&pref_action);
    }

    /// Build the viewer header bar and the on-demand floating search overlay.
    /// Returns `(header, sidebar_toggle, ops_indicator, search_button, search_overlay, preview_search_entry)`.
    fn build_viewer_header(
        &self,
        menu_btn: &gtk4::MenuButton,
    ) -> (
        gtk4::HeaderBar,
        gtk4::ToggleButton,
        OpsIndicator,
        gtk4::Button,      // search_button
        gtk4::Box,         // search_overlay
        gtk4::SearchEntry, // preview_search_entry
    ) {
        let header = gtk4::HeaderBar::new();

        let sidebar_toggle = gtk4::ToggleButton::new();
        sidebar_toggle.set_icon_name("sidebar-show-symbolic");
        sidebar_toggle.set_tooltip_text(Some("Toggle Library (F9)"));
        sidebar_toggle.add_css_class("flat");
        header.pack_start(&sidebar_toggle);
        header.add_css_class("sharpr-top");

        // The center says where Browse is. While a filter is active and the
        // floating search overlay is hidden, a compact pill beside it shows
        // the active query and offers 1-click reopen or clear.
        let center_slot = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        center_slot.set_halign(gtk4::Align::Center);
        center_slot.set_valign(gtk4::Align::Center);

        let active_pill = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        active_pill.set_widget_name("active-search-pill");
        active_pill.add_css_class("linked");
        active_pill.add_css_class("sharpr-active-search-pill");
        active_pill.set_visible(false);

        let pill_edit_content = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        let pill_icon = gtk4::Image::from_icon_name("system-search-symbolic");
        pill_icon.set_pixel_size(14);
        let pill_label = gtk4::Label::new(None);
        pill_label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        pill_label.set_max_width_chars(44);
        pill_edit_content.append(&pill_icon);
        pill_edit_content.append(&pill_label);

        let pill_edit = gtk4::Button::new();
        pill_edit.set_child(Some(&pill_edit_content));
        pill_edit.set_focus_on_click(false);
        pill_edit.set_tooltip_text(Some("Edit active search (Ctrl+F)"));
        {
            let weak = self.downgrade();
            pill_edit.connect_clicked(move |_| {
                if let Some(win) = weak.upgrade() {
                    win.show_inline_search();
                }
            });
        }

        let pill_clear = gtk4::Button::from_icon_name("window-close-symbolic");
        pill_clear.set_tooltip_text(Some("Clear search (Esc)"));
        pill_clear.update_property(&[gtk4::accessible::Property::Label("Clear active search")]);
        {
            let weak = self.downgrade();
            pill_clear.connect_clicked(move |_| {
                if let Some(win) = weak.upgrade() {
                    win.close_browse_search();
                }
            });
        }

        active_pill.append(&pill_edit);
        active_pill.append(&pill_clear);
        center_slot.append(&active_pill);
        header.set_title_widget(Some(&center_slot));

        *self.imp().active_search_pill.borrow_mut() = Some(active_pill);
        *self.imp().active_search_edit.borrow_mut() = Some(pill_edit);
        *self.imp().active_search_label.borrow_mut() = Some(pill_label);

        // Compact headerbar search trigger beside ops & primary menu.
        let search_button = gtk4::Button::from_icon_name("system-search-symbolic");
        search_button.set_widget_name("header-search-button");
        search_button.add_css_class("flat");
        search_button.set_focus_on_click(false);
        search_button.set_tooltip_text(Some("Search (Ctrl+F or /)"));
        search_button.update_property(&[gtk4::accessible::Property::Label("Search")]);
        {
            let weak = self.downgrade();
            search_button.connect_clicked(move |_| {
                if let Some(win) = weak.upgrade() {
                    if win.search_overlay_visible() {
                        win.dismiss_search_overlay(true);
                    } else {
                        win.show_inline_search();
                    }
                }
            });
        }

        header.pack_end(menu_btn);

        let ops_indicator = OpsIndicator::new();
        header.pack_end(&ops_indicator);
        header.pack_end(&search_button);
        self.setup_location_bar(&header, &center_slot, &search_button);

        // On-demand floating search overlay (hidden until Ctrl+F, /, button,
        // or type-anywhere).
        let search_overlay = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        search_overlay.set_widget_name("floating-search-overlay");
        search_overlay.add_css_class("sharpr-search-overlay");
        search_overlay.set_halign(gtk4::Align::Center);
        search_overlay.set_valign(gtk4::Align::Start);
        search_overlay.set_margin_top(10);
        search_overlay.set_margin_start(12);
        search_overlay.set_margin_end(12);
        search_overlay.set_visible(false);

        let search_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        search_row.add_css_class("sharpr-search-overlay-row");

        let preview_search_entry = gtk4::SearchEntry::new();
        preview_search_entry
            .set_placeholder_text(Some(&search_controller::search_placeholder(None)));
        preview_search_entry.set_width_request(300);
        preview_search_entry.set_hexpand(true);

        let all_library = gtk4::CheckButton::with_label("Whole library");
        all_library.set_valign(gtk4::Align::Center);
        *self.imp().search_whole_library.borrow_mut() = Some(all_library.clone());
        let weak = self.downgrade();
        all_library.connect_toggled(move |button| {
            if let Some(win) = weak.upgrade() {
                win.update_search_placeholder();
                if win.imp().inline_search_suppressed.get() {
                    return;
                }
                win.imp().browse_options.borrow_mut().whole_library = button.is_active();
                let query = win
                    .imp()
                    .inline_search_entry
                    .borrow()
                    .as_ref()
                    .map(|e| e.text().to_string())
                    .unwrap_or_default();
                win.run_scoped_search(query);
            }
        });

        let hide_btn = gtk4::Button::from_icon_name("window-close-symbolic");
        hide_btn.add_css_class("flat");
        hide_btn.set_valign(gtk4::Align::Center);
        hide_btn.set_tooltip_text(Some("Hide search (Esc)"));
        hide_btn.update_property(&[gtk4::accessible::Property::Label("Hide search")]);
        {
            let weak = self.downgrade();
            hide_btn.connect_clicked(move |_| {
                if let Some(win) = weak.upgrade() {
                    win.dismiss_search_overlay(true);
                }
            });
        }

        search_row.append(&preview_search_entry);
        search_row.append(&all_library);
        search_row.append(&hide_btn);
        search_overlay.append(&search_row);

        (
            header,
            sidebar_toggle,
            ops_indicator,
            search_button,
            search_overlay,
            preview_search_entry,
        )
    }
}
