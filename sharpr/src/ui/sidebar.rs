use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gtk4::gio;
use gtk4::prelude::*;
use gtk4::subclass::prelude::*;

use crate::config::settings::LibraryConfig;
use crate::library_index::Collection;
use crate::model::walk;
use crate::ui::state::AppState;
use crate::ui::window::transfer::{install_drop, Target};

#[derive(Clone, glib::Boxed)]
#[boxed_type(name = "SharprBucketDrag")]
struct BucketDrag(i64);

type FolderSelectedCallback = Box<dyn Fn(PathBuf) + 'static>;
type FolderIgnoredChangedCallback = Box<dyn Fn(PathBuf, bool) + 'static>;
type CollectionSelectedCallback = Box<dyn Fn(i64) + 'static>;
type CollectionAddRequestedCallback = Box<dyn Fn() + 'static>;
type CollectionRenameRequestedCallback = Box<dyn Fn(i64) + 'static>;
type CollectionColorRequestedCallback = Box<dyn Fn(i64) + 'static>;
type CollectionPromoteRequestedCallback = Box<dyn Fn(i64) + 'static>;
type CollectionMoveRequestedCallback = Box<dyn Fn(i64) + 'static>;
type CollectionReparentRequestedCallback = Box<dyn Fn(i64, i64) + 'static>;
type CollectionDeleteRequestedCallback = Box<dyn Fn(i64) + 'static>;

/// How often a running folder scan hands what it found to the sidebar.
const FOLDER_SCAN_BATCH: Duration = Duration::from_millis(200);

const IMAGE_EXTENSIONS: &[&str] = &[
    "jpg", "jpeg", "jxl", "png", "gif", "webp", "tiff", "tif", "bmp", "ico", "avif", "heic", "heif",
];

#[derive(Clone, Debug)]
struct FolderListEntry {
    path: PathBuf,
    label: String,
    depth: u32,
    has_children: bool,
}

#[derive(Clone, Debug)]
struct FolderNode {
    path: PathBuf,
    children: Vec<FolderNode>,
}

mod imp {
    use super::*;

    pub struct SidebarPane {
        pub toolbar_view: gtk4::Box,
        pub header_bar: RefCell<Option<gtk4::HeaderBar>>,
        pub folder_generation: Cell<u64>,
        pub list_box: gtk4::ListBox,
        pub collection_list: gtk4::ListBox,
        pub bucket_box: gtk4::Box,
        pub workbench_box: gtk4::Box,
        pub workbench_list: gtk4::ListBox,
        pub active_library_label: gtk4::Label,
        pub folder_selected_cb: RefCell<Option<FolderSelectedCallback>>,
        pub folder_ignored_changed_cb: RefCell<Option<FolderIgnoredChangedCallback>>,
        pub collection_selected_cb: RefCell<Option<CollectionSelectedCallback>>,
        pub collection_add_requested_cb: RefCell<Option<CollectionAddRequestedCallback>>,
        pub collection_rename_requested_cb: RefCell<Option<CollectionRenameRequestedCallback>>,
        pub collection_color_requested_cb: RefCell<Option<CollectionColorRequestedCallback>>,
        pub collection_promote_requested_cb: RefCell<Option<CollectionPromoteRequestedCallback>>,
        pub collection_move_requested_cb: RefCell<Option<CollectionMoveRequestedCallback>>,
        pub collection_reparent_requested_cb: RefCell<Option<CollectionReparentRequestedCallback>>,
        pub collection_delete_requested_cb: RefCell<Option<CollectionDeleteRequestedCallback>>,
        pub suppress_folder_signal: Cell<bool>,
        pub suppress_collection_signal: Cell<bool>,
        pub collapsed_folder_paths: RefCell<HashSet<PathBuf>>,
        pub(super) folder_entries: RefCell<Vec<FolderListEntry>>,
        pub(super) folder_tree: RefCell<Vec<FolderNode>>,
        /// Folders listed since the last refresh, so only new ones start collapsed.
        pub(super) known_folder_paths: RefCell<HashSet<PathBuf>>,
        pub(super) folder_scan_canceled: RefCell<Option<Arc<AtomicBool>>>,
        /// A scan (the first, or a rescan) is walking the roots.
        pub(super) scan_running: Cell<bool>,
        /// Something changed on disk while a scan ran; scan again when it ends.
        pub(super) rescan_wanted: Cell<bool>,
        /// Runs after a scan has listed the folders (the first or a rescan).
        pub(super) folders_scanned_cb: RefCell<Option<Box<dyn Fn()>>>,
        /// The library's roots, first first, as of the last scan (D41).
        pub(super) library_roots: RefCell<Vec<PathBuf>>,
        pub ignored_folders: RefCell<Vec<PathBuf>>,
        pub collapsed_collection_ids: RefCell<HashSet<i64>>,
        pub collections: RefCell<Vec<Collection>>,
    }

    impl Default for SidebarPane {
        fn default() -> Self {
            Self {
                toolbar_view: gtk4::Box::new(gtk4::Orientation::Vertical, 0),
                header_bar: RefCell::new(None),
                folder_generation: Cell::new(0),
                list_box: gtk4::ListBox::new(),
                collection_list: gtk4::ListBox::new(),
                bucket_box: gtk4::Box::new(gtk4::Orientation::Vertical, 0),
                workbench_box: gtk4::Box::new(gtk4::Orientation::Vertical, 0),
                workbench_list: gtk4::ListBox::new(),
                active_library_label: gtk4::Label::new(None),
                folder_selected_cb: RefCell::new(None),
                folder_ignored_changed_cb: RefCell::new(None),
                collection_selected_cb: RefCell::new(None),
                collection_add_requested_cb: RefCell::new(None),
                collection_rename_requested_cb: RefCell::new(None),
                collection_color_requested_cb: RefCell::new(None),
                collection_promote_requested_cb: RefCell::new(None),
                collection_move_requested_cb: RefCell::new(None),
                collection_reparent_requested_cb: RefCell::new(None),
                collection_delete_requested_cb: RefCell::new(None),
                suppress_folder_signal: Cell::new(false),
                suppress_collection_signal: Cell::new(false),
                collapsed_folder_paths: RefCell::new(HashSet::new()),
                library_roots: RefCell::new(Vec::new()),
                folder_entries: RefCell::new(Vec::new()),
                folder_tree: RefCell::new(Vec::new()),
                known_folder_paths: RefCell::new(HashSet::new()),
                folder_scan_canceled: RefCell::new(None),
                scan_running: Cell::new(false),
                rescan_wanted: Cell::new(false),
                folders_scanned_cb: RefCell::new(None),
                ignored_folders: RefCell::new(Vec::new()),
                collapsed_collection_ids: RefCell::new(HashSet::new()),
                collections: RefCell::new(Vec::new()),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for SidebarPane {
        const NAME: &'static str = "SharprSidebarPane";
        type Type = super::SidebarPane;
        type ParentType = gtk4::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_layout_manager_type::<gtk4::BinLayout>();
        }
    }

    impl ObjectImpl for SidebarPane {
        fn dispose(&self) {
            for list in [&self.list_box, &self.collection_list, &self.workbench_list] {
                let mut child = list.first_child();
                while let Some(row) = child {
                    child = row.next_sibling();
                    detach_row_menu(&row);
                }
            }
            self.toolbar_view.unparent();
        }
    }

    impl WidgetImpl for SidebarPane {
        fn focus(&self, direction: gtk4::DirectionType) -> bool {
            let sidebar = self.obj();
            let entering = sidebar
                .root()
                .and_then(|root| root.focus())
                .is_none_or(|focus| !focus.is_ancestor(&*sidebar));
            // Entering the sidebar must not let GtkListBox's default focus walk
            // select the first folder and open it (for example when browsing a
            // bucket, Edit Bench, or search).
            if entering && sidebar.focus_current_row() {
                return true;
            }
            self.parent_focus(direction)
        }
    }
}

glib::wrapper! {
    pub struct SidebarPane(ObjectSubclass<imp::SidebarPane>)
        @extends gtk4::Widget,
                 @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget, gtk4::Actionable;
}

impl SidebarPane {
    pub fn new(state: Rc<RefCell<AppState>>) -> Self {
        let widget: Self = glib::Object::new();
        widget.build_ui(state);
        widget
    }

    fn build_ui(&self, state: Rc<RefCell<AppState>>) {
        let imp = self.imp();

        let header = gtk4::HeaderBar::new();

        imp.toolbar_view.append(&header);
        *imp.header_bar.borrow_mut() = Some(header.clone());

        imp.list_box.add_css_class("navigation-sidebar");
        imp.list_box.set_activate_on_single_click(true);
        imp.list_box.set_selection_mode(gtk4::SelectionMode::Single);

        let widget_weak = self.downgrade();
        imp.list_box.connect_selected_rows_changed(move |list_box| {
            let Some(widget) = widget_weak.upgrade() else {
                return;
            };
            if widget.imp().suppress_folder_signal.get() {
                return;
            }
            let Some(row) = list_box.selected_row() else {
                return;
            };
            let Some(folder_row) = row.downcast_ref::<FolderRow>() else {
                return;
            };
            if folder_row.ignored() {
                widget.imp().suppress_folder_signal.set(true);
                list_box.unselect_row(&row);
                widget.imp().suppress_folder_signal.set(false);
                return;
            }
            crate::bench_event!(
                "sidebar.folder_selected_ui",
                serde_json::json!({
                    "path": folder_row.path().display().to_string(),
                    "has_children": folder_row.has_children(),
                    "ignored": false,
                }),
            );
            widget.clear_collection_selection();
            widget.emit_folder_selected(folder_row.path());
        });

        let widget_weak = self.downgrade();
        imp.list_box.connect_row_activated(move |_, row| {
            let Some(widget) = widget_weak.upgrade() else {
                return;
            };
            let Some(folder_row) = row.downcast_ref::<FolderRow>() else {
                return;
            };
            crate::bench_event!(
                "sidebar.folder_row_activated",
                serde_json::json!({
                    "path": folder_row.path().display().to_string(),
                    "has_children": folder_row.has_children(),
                }),
            );
            if folder_row_activation_toggles_collapse(folder_row.has_children()) {
                widget.toggle_folder_collapsed(folder_row.path());
            }
        });

        let active_library_label = imp.active_library_label.clone();
        active_library_label.set_text("Folders");
        let folders_heading = section_heading(&active_library_label, None);

        self.populate_default_folders(state.clone());

        // Collections section header: label + "New Bucket" + button
        let new_collection_btn = gtk4::Button::from_icon_name("list-add-symbolic");
        new_collection_btn.add_css_class("flat");
        new_collection_btn.set_tooltip_text(Some("New Bucket"));
        new_collection_btn.update_property(&[gtk4::accessible::Property::Label("New Bucket")]);
        let collections_header = section_heading(
            &gtk4::Label::new(Some("Buckets")),
            Some(new_collection_btn.upcast_ref()),
        );

        imp.collection_list.add_css_class("navigation-sidebar");
        imp.collection_list
            .set_selection_mode(gtk4::SelectionMode::Single);

        let widget_weak = self.downgrade();
        new_collection_btn.connect_clicked(move |_| {
            let Some(widget) = widget_weak.upgrade() else {
                return;
            };
            widget.emit_collection_add_requested();
        });

        let widget_weak = self.downgrade();
        imp.collection_list
            .connect_selected_rows_changed(move |list| {
                let Some(widget) = widget_weak.upgrade() else {
                    return;
                };
                if widget.imp().suppress_collection_signal.get() {
                    return;
                }
                let Some(row) = list.selected_row() else {
                    return;
                };
                let Some(coll_row) = row.downcast_ref::<CollectionRow>() else {
                    return;
                };
                widget.clear_folder_selection();
                widget.emit_collection_selected(coll_row.collection_id());
            });

        let vbox = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        vbox.append(&folders_heading);
        vbox.append(&imp.list_box);
        imp.bucket_box.append(&collections_header);
        imp.bucket_box.append(&imp.collection_list);
        vbox.append(&imp.workbench_box);
        vbox.append(&imp.bucket_box);

        let unified_scroll = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .vscrollbar_policy(gtk4::PolicyType::Automatic)
            .vexpand(true)
            .child(&vbox)
            .build();
        crate::ui::window::transfer::edge_scroll(&unified_scroll);
        imp.toolbar_view.append(&unified_scroll);
        imp.toolbar_view.set_parent(self);
    }

    /// Scans the library roots on a worker, one after another, and lists
    /// folders as it finds them, so a large root such as Home fills in instead
    /// of showing nothing until the walk ends. Each root is a top-level entry,
    /// in root order. The first folder is chosen once the scan is done.
    fn populate_default_folders(&self, state: Rc<RefCell<AppState>>) {
        let generation = self.imp().folder_generation.get().wrapping_add(1);
        self.imp().folder_generation.set(generation);
        let canceled = Arc::new(AtomicBool::new(false));
        if let Some(previous) = self
            .imp()
            .folder_scan_canceled
            .replace(Some(canceled.clone()))
        {
            previous.store(true, Ordering::Relaxed);
        }
        self.imp().scan_running.set(true);
        let (tx, rx) = async_channel::unbounded::<Vec<PathBuf>>();
        let active_library = state.borrow().settings.active_library().cloned();
        let roots = active_library
            .as_ref()
            .map(LibraryConfig::roots)
            .unwrap_or_default();
        *self.imp().library_roots.borrow_mut() = roots.clone();
        std::thread::spawn(move || {
            let Some(library) = active_library else {
                return;
            };
            let pending = RefCell::new((Vec::<PathBuf>::new(), Instant::now()));
            let flush = |force: bool| {
                let mut pending = pending.borrow_mut();
                if !pending.0.is_empty() && (force || pending.1.elapsed() >= FOLDER_SCAN_BATCH) {
                    let _ = tx.send_blocking(std::mem::take(&mut pending.0));
                    pending.1 = Instant::now();
                }
            };
            for root in library.roots() {
                scan_image_folders(
                    &root,
                    &library.ignored_folders,
                    &|| {
                        flush(false);
                        canceled.load(Ordering::Relaxed) || tx.is_closed()
                    },
                    &mut |path| pending.borrow_mut().0.push(path.to_path_buf()),
                );
            }
            flush(true);
        });

        let widget_weak = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let mut found = HashSet::new();
            while let Ok(batch) = rx.recv().await {
                let Some(widget) = widget_weak.upgrade() else {
                    return;
                };
                if widget.imp().folder_generation.get() != generation {
                    return;
                }
                found.extend(batch);
                let tree: Vec<FolderNode> = roots
                    .iter()
                    .flat_map(|root| folder_tree_from(root, &found))
                    .collect();
                let ignored_folders = state.borrow().disabled_folders.clone();
                widget.set_folder_tree(&tree, &ignored_folders);

                // Open the folder the view was on as soon as its row exists,
                // unless the user has picked another in the meantime.
                if let crate::ui::state::ViewScope::Folder(path) = state.borrow().scope.clone() {
                    if widget.imp().list_box.selected_row().is_none() {
                        widget.select_folder(&path);
                    }
                }
            }
            let Some(widget) = widget_weak.upgrade() else {
                return;
            };
            if widget.imp().folder_generation.get() != generation {
                return;
            }
            let browsing = matches!(
                state.borrow().scope,
                crate::ui::state::ViewScope::Folder(_) | crate::ui::state::ViewScope::Workbench(_)
            );
            if !browsing && widget.imp().list_box.selected_row().is_none() {
                if let Some(path) = widget.preferred_initial_folder_path() {
                    widget.select_folder(&path);
                    widget.emit_folder_selected(path);
                }
            }
            widget.scan_finished(state);
        });
    }

    /// Lists the folders again after something changed on disk, keeping the
    /// selection and scroll position: the roots are walked on a worker and the
    /// list is updated once, with rows added in place. A scan that is already
    /// running is asked to go round again when it ends.
    pub fn rescan_folders(&self, state: Rc<RefCell<AppState>>) {
        let imp = self.imp();
        if imp.scan_running.get() {
            imp.rescan_wanted.set(true);
            return;
        }
        let roots = imp.library_roots.borrow().clone();
        let Some(library) = state.borrow().settings.active_library().cloned() else {
            return;
        };
        if roots.is_empty() {
            return;
        }
        imp.scan_running.set(true);
        let generation = imp.folder_generation.get();
        let canceled = Arc::new(AtomicBool::new(false));
        if let Some(previous) = imp.folder_scan_canceled.replace(Some(canceled.clone())) {
            previous.store(true, Ordering::Relaxed);
        }
        let (tx, rx) = async_channel::bounded::<Vec<PathBuf>>(1);
        let walked = roots.clone();
        std::thread::spawn(move || {
            let mut found = Vec::new();
            for root in &walked {
                scan_image_folders(
                    root,
                    &library.ignored_folders,
                    &|| canceled.load(Ordering::Relaxed) || tx.is_closed(),
                    &mut |path| found.push(path.to_path_buf()),
                );
            }
            if !canceled.load(Ordering::Relaxed) {
                let _ = tx.send_blocking(found);
            }
        });
        let widget_weak = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let found = rx.recv().await.ok();
            let Some(widget) = widget_weak.upgrade() else {
                return;
            };
            // A new first scan (another root, say) owns the list now.
            if widget.imp().folder_generation.get() != generation {
                return;
            }
            if let Some(found) = found {
                let found: HashSet<PathBuf> = found.into_iter().collect();
                let tree: Vec<FolderNode> = roots
                    .iter()
                    .flat_map(|root| folder_tree_from(root, &found))
                    .collect();
                let ignored_folders = state.borrow().disabled_folders.clone();
                widget.set_folder_tree(&tree, &ignored_folders);
                if let crate::ui::state::ViewScope::Folder(path) = state.borrow().scope.clone() {
                    widget.select_folder(&path);
                }
            }
            widget.scan_finished(state);
        });
    }

    fn scan_finished(&self, state: Rc<RefCell<AppState>>) {
        self.imp().scan_running.set(false);
        if let Some(callback) = self.imp().folders_scanned_cb.borrow().as_ref() {
            callback();
        }
        if self.imp().rescan_wanted.replace(false) {
            self.rescan_folders(state);
        }
    }

    pub fn connect_folders_scanned<F: Fn() + 'static>(&self, f: F) {
        *self.imp().folders_scanned_cb.borrow_mut() = Some(Box::new(f));
    }

    /// The library roots and the folders listed under them, none of them
    /// disabled: where a change on disk can add a folder or an image.
    pub fn watchable_folders(&self) -> Vec<PathBuf> {
        let ignored = self.imp().ignored_folders.borrow();
        let mut folders = self.imp().library_roots.borrow().clone();
        let mut seen: rustc_hash::FxHashSet<PathBuf> = folders.iter().cloned().collect();
        for entry in self.imp().folder_entries.borrow().iter() {
            if !row_is_ignored(&entry.path, &ignored) && seen.insert(entry.path.clone()) {
                folders.push(entry.path.clone());
            }
        }
        folders
    }

    /// Shows `entries`. With `grow_in_place`, rows that were only added since
    /// the last call are inserted where they belong, keeping the selection and
    /// scroll position while a scan fills the list; otherwise, or when rows
    /// went away, the list is rebuilt.
    fn replace_folder_rows(
        &self,
        entries: &[FolderListEntry],
        ignored_folders: &[PathBuf],
        grow_in_place: bool,
    ) {
        let previous = self.imp().folder_entries.replace(entries.to_vec());
        *self.imp().ignored_folders.borrow_mut() = ignored_folders.to_vec();
        let added = rows_added(&previous, entries).filter(|_| grow_in_place);
        let in_place = added.is_some();
        let list = &self.imp().list_box;
        let selected = list
            .selected_row()
            .and_downcast::<FolderRow>()
            .map(|row| row.path());
        let root = self.root();
        let had_focus = !in_place
            && root
                .as_ref()
                .and_then(|root| root.focus())
                .is_some_and(|focus| focus.is_ancestor(list));
        if had_focus {
            if let Some(root) = &root {
                root.set_focus(None::<&gtk4::Widget>);
            }
        }
        let suppressed = self.imp().suppress_folder_signal.replace(true);
        if !in_place {
            while let Some(child) = list.first_child() {
                detach_row_menu(&child);
                list.remove(&child);
            }
        }
        let added: HashSet<usize> = added.into_iter().flatten().collect();
        let mut existing = self.imp().list_box.first_child();

        for (index, entry) in entries.iter().enumerate() {
            let collapsed = self
                .imp()
                .collapsed_folder_paths
                .borrow()
                .contains(&entry.path);
            if in_place && !added.contains(&index) {
                if let Some(row) = existing.take() {
                    existing = row.next_sibling();
                    if let Ok(row) = row.downcast::<FolderRow>() {
                        row.set_has_children(entry.has_children, collapsed);
                    }
                }
                continue;
            }
            let row = FolderRow::new(
                entry.path.clone(),
                &entry.label,
                entry.depth,
                entry.has_children,
                collapsed,
                root_color(&self.imp().library_roots.borrow(), &entry.path),
            );
            row.set_ignored(row_is_ignored(&row.path(), ignored_folders));
            self.attach_folder_row_menu(&row);
            list.insert(&row, index as i32);
            if !in_place && selected.as_deref() == Some(row.path().as_path()) && !row.ignored() {
                list.select_row(Some(&row));
                if had_focus {
                    row.grab_focus();
                }
            }
        }
        self.imp().suppress_folder_signal.set(suppressed);
    }

    fn set_folder_tree(&self, tree: &[FolderNode], ignored_folders: &[PathBuf]) {
        self.show_folder_tree(tree, ignored_folders, true);
    }

    fn show_folder_tree(&self, tree: &[FolderNode], ignored_folders: &[PathBuf], grow: bool) {
        {
            // Folders seen for the first time start collapsed (below the
            // root); ones the user has already opened or closed keep their state.
            let mut known = self.imp().known_folder_paths.borrow_mut();
            let mut collapsed = self.imp().collapsed_folder_paths.borrow_mut();
            collapsed.extend(
                default_collapsed_folder_paths(tree)
                    .into_iter()
                    .filter(|path| !known.contains(path)),
            );
            collect_folder_paths(tree, &mut known);
        }
        *self.imp().folder_tree.borrow_mut() = tree.to_vec();
        let entries = visible_folder_entries(tree, &self.imp().collapsed_folder_paths.borrow());
        self.replace_folder_rows(&entries, ignored_folders, grow);
    }

    pub fn refresh_active_library(&self, state: Rc<RefCell<AppState>>) {
        self.imp().active_library_label.set_tooltip_text(Some(
            state
                .borrow()
                .settings
                .library_roots()
                .iter()
                .map(|root| root.display().to_string())
                .collect::<Vec<_>>()
                .join("\n")
                .as_str(),
        ));
        // A new scan lists folders afresh: below the root they start collapsed.
        self.imp().known_folder_paths.borrow_mut().clear();
        self.set_folder_tree(&[], &state.borrow().disabled_folders);
        self.populate_default_folders(state);
    }

    pub fn connect_folder_selected<F: Fn(PathBuf) + 'static>(&self, f: F) {
        *self.imp().folder_selected_cb.borrow_mut() = Some(Box::new(f));
    }

    pub fn connect_folder_ignored_changed<F: Fn(PathBuf, bool) + 'static>(&self, f: F) {
        *self.imp().folder_ignored_changed_cb.borrow_mut() = Some(Box::new(f));
    }

    pub fn set_folder_ignored(&self, path: &Path, ignored: bool) {
        let mut child = self.imp().list_box.first_child();
        while let Some(widget) = child {
            let next = widget.next_sibling();
            if let Ok(row) = widget.downcast::<FolderRow>() {
                if row.path() == path {
                    row.set_ignored(ignored);
                    break;
                }
            }
            child = next;
        }
    }

    pub fn set_ignored_folders(&self, ignored_folders: &[PathBuf]) {
        let mut child = self.imp().list_box.first_child();
        while let Some(widget) = child {
            let next = widget.next_sibling();
            if let Ok(row) = widget.downcast::<FolderRow>() {
                row.set_ignored(row_is_ignored(&row.path(), ignored_folders));
            }
            child = next;
        }
    }

    /// Returns the path of the first folder row in the sidebar list, if any.
    /// Look prototype (Phase 9): an empty, flat header over the sidebar, so
    /// the top row lines up with the columns below. Open Folder, the library
    /// switcher and the "Library" title go (one library root replaces them).
    pub fn quiet_header(&self) {
        let imp = self.imp();
        if let Some(header) = imp.header_bar.borrow().as_ref() {
            header.set_title_widget(Some(&gtk4::Box::new(gtk4::Orientation::Horizontal, 0)));
            header.add_css_class("sharpr-top");
        }
        self.add_css_class("sharpr-sidebar");
    }

    /// Focuses the row of what is open, or else the first folder, without
    /// opening anything.
    pub fn focus_current_row(&self) -> bool {
        let imp = self.imp();
        if let Some(row) = [&imp.list_box, &imp.workbench_list, &imp.collection_list]
            .into_iter()
            .find_map(|list| list.selected_row())
        {
            return row.grab_focus();
        }
        let Some(row) = imp.list_box.row_at_index(0) else {
            return false;
        };
        let suppressed = imp.suppress_folder_signal.replace(true);
        let focused = row.grab_focus();
        if imp.list_box.selected_row().is_some() {
            imp.list_box.unselect_all();
        }
        imp.suppress_folder_signal.set(suppressed);
        focused
    }

    pub fn first_folder_path(&self) -> Option<PathBuf> {
        self.preferred_initial_folder_path()
    }

    pub fn select_folder(&self, path: &Path) {
        let mut child = self.imp().list_box.first_child();
        let mut matched = false;
        while let Some(widget) = child {
            let next = widget.next_sibling();
            if let Ok(row) = widget.downcast::<FolderRow>() {
                if row.path() == path {
                    self.imp().suppress_folder_signal.set(true);
                    self.imp().list_box.select_row(Some(&row));
                    self.imp().suppress_folder_signal.set(false);
                    matched = true;
                    break;
                }
            }
            child = next;
        }
        crate::bench_event!(
            "sidebar.select_folder",
            serde_json::json!({
                "path": path.display().to_string(),
                "matched": matched,
            }),
        );
    }

    /// Opens the folders above `path`, so its row can be seen and selected.
    pub(crate) fn reveal_folder(&self, path: &Path) {
        let hidden = {
            let mut collapsed = self.imp().collapsed_folder_paths.borrow_mut();
            let before = collapsed.len();
            for above in path.ancestors().skip(1) {
                collapsed.remove(above);
            }
            collapsed.len() < before
        };
        if hidden {
            let tree = self.imp().folder_tree.borrow().clone();
            let ignored = self.imp().ignored_folders.borrow().clone();
            self.show_folder_tree(&tree, &ignored, false);
        }
    }

    /// Every enabled folder found under the library roots, in tree order,
    /// whether or not its row shows.
    pub(crate) fn listed_folders(&self) -> Vec<PathBuf> {
        fn collect(nodes: &[FolderNode], ignored: &[PathBuf], out: &mut Vec<PathBuf>) {
            for node in nodes {
                if !row_is_ignored(&node.path, ignored) {
                    out.push(node.path.clone());
                    collect(&node.children, ignored, out);
                }
            }
        }
        let mut out = Vec::new();
        collect(
            &self.imp().folder_tree.borrow(),
            &self.imp().ignored_folders.borrow(),
            &mut out,
        );
        out
    }

    pub(crate) fn clear_folder_selection(&self) {
        self.imp().suppress_folder_signal.set(true);
        self.imp().list_box.unselect_all();
        self.imp().suppress_folder_signal.set(false);
    }

    fn preferred_initial_folder_path(&self) -> Option<PathBuf> {
        preferred_initial_folder_path(
            &self.imp().folder_tree.borrow(),
            &self.imp().folder_entries.borrow(),
            &self.imp().ignored_folders.borrow(),
        )
    }

    fn emit_folder_selected(&self, path: PathBuf) {
        crate::bench_event!(
            "sidebar.folder_selected_emit",
            serde_json::json!({
                "path": path.display().to_string(),
            }),
        );
        if let Some(cb) = self.imp().folder_selected_cb.borrow().as_ref() {
            cb(path);
        }
    }

    /// Disables or enables a folder as its row's menu does, from elsewhere
    /// (Preferences lists the roots).
    pub fn change_folder_ignored(&self, path: PathBuf, ignored: bool) {
        self.set_folder_ignored(&path, ignored);
        self.emit_folder_ignored_changed(path, ignored);
    }

    fn emit_folder_ignored_changed(&self, path: PathBuf, ignored: bool) {
        if let Some(cb) = self.imp().folder_ignored_changed_cb.borrow().as_ref() {
            cb(path, ignored);
        }
    }

    // ---- Collection callbacks ----

    pub fn connect_collection_selected<F: Fn(i64) + 'static>(&self, f: F) {
        *self.imp().collection_selected_cb.borrow_mut() = Some(Box::new(f));
    }

    pub fn connect_collection_add_requested<F: Fn() + 'static>(&self, f: F) {
        *self.imp().collection_add_requested_cb.borrow_mut() = Some(Box::new(f));
    }

    pub fn connect_collection_rename_requested<F: Fn(i64) + 'static>(&self, f: F) {
        *self.imp().collection_rename_requested_cb.borrow_mut() = Some(Box::new(f));
    }

    pub fn connect_collection_color_requested<F: Fn(i64) + 'static>(&self, f: F) {
        *self.imp().collection_color_requested_cb.borrow_mut() = Some(Box::new(f));
    }

    pub fn connect_collection_promote_requested<F: Fn(i64) + 'static>(&self, f: F) {
        *self.imp().collection_promote_requested_cb.borrow_mut() = Some(Box::new(f));
    }

    pub fn connect_collection_move_requested<F: Fn(i64) + 'static>(&self, f: F) {
        *self.imp().collection_move_requested_cb.borrow_mut() = Some(Box::new(f));
    }

    pub fn connect_collection_reparent_requested<F: Fn(i64, i64) + 'static>(&self, f: F) {
        *self.imp().collection_reparent_requested_cb.borrow_mut() = Some(Box::new(f));
    }

    pub fn connect_collection_delete_requested<F: Fn(i64) + 'static>(&self, f: F) {
        *self.imp().collection_delete_requested_cb.borrow_mut() = Some(Box::new(f));
    }

    pub fn clear_collection_selection(&self) {
        self.imp().suppress_collection_signal.set(true);
        self.imp().collection_list.unselect_all();
        self.imp().suppress_collection_signal.set(false);
    }

    pub fn set_collection_selected(&self, id: i64) {
        let opened = {
            let collections = self.imp().collections.borrow();
            let parents: HashMap<i64, Option<i64>> =
                collections.iter().map(|c| (c.id, c.parent_id)).collect();
            let mut collapsed = self.imp().collapsed_collection_ids.borrow_mut();
            let mut opened = false;
            let mut current = parents.get(&id).copied().flatten();
            while let Some(parent_id) = current {
                opened |= collapsed.remove(&parent_id);
                current = parents.get(&parent_id).copied().flatten();
            }
            opened
        };
        if opened {
            self.show_collections();
        }
        self.imp().suppress_collection_signal.set(true);
        let mut child = self.imp().collection_list.first_child();
        while let Some(widget) = child {
            let next = widget.next_sibling();
            if let Ok(row) = widget.downcast::<CollectionRow>() {
                if row.collection_id() == id {
                    self.imp().collection_list.select_row(Some(&row));
                    break;
                }
            }
            child = next;
        }
        self.imp().suppress_collection_signal.set(false);
    }

    /// Shows `collections`. Rows that stay keep their widget, so the scroll
    /// position, focus and selection hold while counts and names change.
    pub fn refresh_collections(&self, collections: &[Collection]) -> BucketRefresh {
        *self.imp().collections.borrow_mut() = collections.to_vec();
        self.show_collections()
    }

    fn show_collections(&self) -> BucketRefresh {
        let started = Instant::now();
        let imp = self.imp();
        let tree = BucketTree::new(&imp.collections.borrow());
        let (buckets, visited) = tree.visible(
            &imp.collections.borrow(),
            &imp.collapsed_collection_ids.borrow(),
        );
        let styles = super::look::style_loads();
        let mut refresh = super::look::batch_colors(|| self.sync_collection_rows(&buckets));
        let loaded = super::look::style_loads();
        refresh.visited = visited;
        refresh.style_loads = super::look::StyleLoads {
            base: loaded.base - styles.base,
            colors: loaded.colors - styles.colors,
        };
        crate::bench_event!(
            "sidebar.buckets_refresh",
            serde_json::json!({
                "buckets": imp.collections.borrow().len(),
                "visited": refresh.visited,
                "shown": buckets.len(),
                "created": refresh.created,
                "removed": refresh.removed,
                "moved": refresh.moved,
                "updated": refresh.updated,
                "base_css_loads": refresh.style_loads.base,
                "color_css_loads": refresh.style_loads.colors,
                "duration_us": started.elapsed().as_micros() as u64,
            }),
        );
        refresh
    }

    /// Makes the list's rows match `buckets`, touching only those that differ.
    fn sync_collection_rows(&self, buckets: &[BucketRow]) -> BucketRefresh {
        let imp = self.imp();
        let list = &imp.collection_list;
        let mut refresh = BucketRefresh::default();
        let selected_id = list
            .selected_row()
            .and_downcast::<CollectionRow>()
            .map(|row| row.collection_id());

        let place: HashMap<i64, usize> = buckets
            .iter()
            .enumerate()
            .map(|(index, bucket)| (bucket.id, index))
            .collect();
        let (mut rows, mut gone) = (Vec::new(), Vec::new());
        let mut child = list.first_child();
        while let Some(widget) = child {
            child = widget.next_sibling();
            if let Ok(row) = widget.downcast::<CollectionRow>() {
                match place.get(&row.collection_id()) {
                    Some(&index) => rows.push((index, row)),
                    None => gone.push(row),
                }
            }
        }
        let order: Vec<usize> = rows.iter().map(|(index, _)| *index).collect();
        let in_order = longest_increasing(&order);
        let mut kept: HashMap<usize, (CollectionRow, bool)> = rows
            .into_iter()
            .zip(in_order)
            .map(|((index, row), stays)| (index, (row, stays)))
            .collect();

        // Removing or hiding the focused widget makes GTK move the focus on as
        // Tab does, which can select a row elsewhere and open it. Let go of
        // the focus first and give it back afterwards.
        let root = self.root();
        let focused_row = root
            .as_ref()
            .and_then(|root| root.focus())
            .and_then(|focus| {
                if focus.is::<CollectionRow>() {
                    focus.downcast::<CollectionRow>().ok()
                } else {
                    focus
                        .ancestor(CollectionRow::static_type())
                        .and_downcast::<CollectionRow>()
                }
            });
        let focus_lost = focused_row.as_ref().is_some_and(|row| {
            match place
                .get(&row.collection_id())
                .and_then(|index| Some((kept.get(index)?, buckets.get(*index)?)))
            {
                Some(((_, stays), bucket)) => {
                    !stays || (row.has_children() && !bucket.has_children)
                }
                None => true,
            }
        });
        if focus_lost {
            if let Some(root) = &root {
                root.set_focus(None::<&gtk4::Widget>);
            }
        }

        let suppressed = imp.suppress_collection_signal.replace(true);
        for row in gone {
            detach_row_menu(row.upcast_ref());
            list.remove(&row);
            refresh.removed += 1;
        }
        for (row, stays) in kept.values() {
            if !stays {
                list.remove(row);
            }
        }
        for (index, bucket) in buckets.iter().enumerate() {
            match kept.remove(&index) {
                Some((row, stays)) => {
                    refresh.updated += usize::from(row.fill(bucket));
                    if !stays {
                        list.insert(&row, index as i32);
                        refresh.moved += 1;
                    }
                }
                None => {
                    let row = CollectionRow::new(bucket);
                    self.attach_collection_row_menu(&row);
                    list.insert(&row, index as i32);
                    refresh.created += 1;
                }
            }
        }
        let row_for = |id: i64| {
            let index = *place.get(&id)?;
            list.row_at_index(index as i32)
        };
        let selected_row = selected_id.and_then(row_for);
        if list.selected_row() != selected_row {
            list.select_row(selected_row.as_ref());
        }
        if focus_lost {
            // As before, the selected row takes over from one that went away.
            if let Some(row) = focused_row
                .and_then(|row| row_for(row.collection_id()))
                .or_else(|| selected_row.clone())
            {
                row.grab_focus();
                if list.selected_row() != selected_row {
                    list.select_row(selected_row.as_ref());
                }
            }
        }
        imp.suppress_collection_signal.set(suppressed);
        refresh
    }

    fn attach_collection_row_menu(&self, row: &CollectionRow) {
        let row_weak = row.downgrade();
        let widget_weak = self.downgrade();
        row.disclosure_button().connect_clicked(move |_| {
            if let (Some(widget), Some(row)) = (widget_weak.upgrade(), row_weak.upgrade()) {
                widget.toggle_collection_collapsed(row.collection_id());
            }
        });

        // Only a bucket without children can be dragged into another.
        let drag_source = gtk4::DragSource::new();
        drag_source.set_actions(gdk4::DragAction::MOVE);
        let collection_id = row.collection_id();
        drag_source.connect_prepare(move |_, _, _| {
            Some(gdk4::ContentProvider::for_value(
                &BucketDrag(collection_id).to_value(),
            ))
        });
        row.set_drag_source(drag_source);

        let id = row.collection_id();
        install_drop(row, Target::Bucket(id));
        let widget_weak = self.downgrade();
        let drop_target = gtk4::DropTarget::new(BucketDrag::static_type(), gdk4::DragAction::MOVE);
        drop_target.connect_drop(move |_, value, _, _| {
            let (Some(sidebar), Ok(BucketDrag(source))) =
                (widget_weak.upgrade(), value.get::<BucketDrag>())
            else {
                return false;
            };
            if !valid_bucket_parent(&sidebar.imp().collections.borrow(), source, id) {
                return false;
            }
            sidebar.emit_collection_reparent_requested(source, id);
            true
        });
        row.add_controller(drop_target);

        // The menu's entries depend on the other buckets, so they are read
        // when it opens.
        let popover = gtk4::PopoverMenu::from_model(None::<&gio::Menu>);
        popover.set_has_arrow(false);
        popover.set_position(gtk4::PositionType::Right);
        popover.set_parent(row);
        unsafe {
            row.set_data("sidebar-menu", popover.clone());
        }

        let group = gio::SimpleActionGroup::new();

        let widget_weak = self.downgrade();
        let row_weak = row.downgrade();
        let rename = gio::SimpleAction::new("rename", None);
        rename.connect_activate(move |_, _| {
            let Some(widget) = widget_weak.upgrade() else {
                return;
            };
            let Some(row) = row_weak.upgrade() else {
                return;
            };
            widget.emit_collection_rename_requested(row.collection_id());
        });
        group.add_action(&rename);

        let widget_weak = self.downgrade();
        let row_weak = row.downgrade();
        let change_color = gio::SimpleAction::new("change-color", None);
        change_color.connect_activate(move |_, _| {
            let Some(widget) = widget_weak.upgrade() else {
                return;
            };
            let Some(row) = row_weak.upgrade() else {
                return;
            };
            widget.emit_collection_color_requested(row.collection_id());
        });
        group.add_action(&change_color);

        let widget_weak = self.downgrade();
        let row_weak = row.downgrade();
        let promote = gio::SimpleAction::new("promote", None);
        promote.connect_activate(move |_, _| {
            let Some(widget) = widget_weak.upgrade() else {
                return;
            };
            let Some(row) = row_weak.upgrade() else {
                return;
            };
            widget.emit_collection_promote_requested(row.collection_id());
        });
        group.add_action(&promote);

        let widget_weak = self.downgrade();
        let row_weak = row.downgrade();
        let move_into = gio::SimpleAction::new("move-into", None);
        move_into.connect_activate(move |_, _| {
            let Some(widget) = widget_weak.upgrade() else {
                return;
            };
            let Some(row) = row_weak.upgrade() else {
                return;
            };
            widget.emit_collection_move_requested(row.collection_id());
        });
        group.add_action(&move_into);

        let widget_weak = self.downgrade();
        let row_weak = row.downgrade();
        let delete = gio::SimpleAction::new("delete", None);
        delete.connect_activate(move |_, _| {
            let Some(widget) = widget_weak.upgrade() else {
                return;
            };
            let Some(row) = row_weak.upgrade() else {
                return;
            };
            let id = row.collection_id();
            let name = row.collection_name();
            let body = format!(
                "\u{201c}{name}\u{201d} and any child buckets will be removed from the sidebar. The images themselves are not touched."
            );
            let widget_weak2 = widget.downgrade();
            if let Some(window) = row
                .root()
                .and_then(|root| root.downcast::<crate::ui::window::SharprWindow>().ok())
            {
                crate::ui::sheets::push_confirm(
                    &window,
                    "delete-bucket",
                    "Delete Bucket?",
                    &body,
                    "Cancel",
                    Some(("Delete", crate::ui::sheets::Tone::Destructive)),
                    move || {
                        let widget_weak3 = widget_weak2.clone();
                        glib::idle_add_local_once(move || {
                            if let Some(w) = widget_weak3.upgrade() {
                                w.emit_collection_delete_requested(id);
                            }
                        });
                    },
                );
            }
        });
        group.add_action(&delete);

        row.insert_action_group("collection", Some(&group));

        // Right-click gesture to show popover
        let gesture = gtk4::GestureClick::new();
        gesture.set_button(3);
        let popover_clone = popover.clone();
        let widget_weak = self.downgrade();
        let row_weak = row.downgrade();
        gesture.connect_released(move |gesture, _, x, y| {
            let (Some(widget), Some(row)) = (widget_weak.upgrade(), row_weak.upgrade()) else {
                return;
            };
            gesture.set_state(gtk4::EventSequenceState::Claimed);
            popover_clone.set_menu_model(Some(&widget.collection_menu(&row)));
            let rect = gtk4::gdk::Rectangle::new(x as i32, y as i32, 1, 1);
            popover_clone.set_pointing_to(Some(&rect));
            popover_clone.popup();
        });
        row.add_controller(gesture);
    }

    fn collection_menu(&self, row: &CollectionRow) -> gio::Menu {
        let id = row.collection_id();
        let menu = gio::Menu::new();
        let collections = self.imp().collections.borrow();
        let nonempty = collections
            .iter()
            .any(|bucket| bucket.id == id && bucket.item_count > 0);
        if nonempty {
            let open = gio::Menu::new();
            append_target(&open, "Open on Table", "win.table-bucket", &id.to_variant());
            menu.append_section(None, &open);
        }
        let edit_section = gio::Menu::new();
        edit_section.append(Some("Rename\u{2026}"), Some("collection.rename"));
        edit_section.append(
            Some("Change Color\u{2026}"),
            Some("collection.change-color"),
        );
        if row.has_parent() {
            edit_section.append(Some("Promote to Top Level"), Some("collection.promote"));
        }
        if row.has_parent()
            || collections
                .iter()
                .any(|bucket| bucket.id != id && bucket.parent_id.is_none())
        {
            edit_section.append(Some("Move Bucket Into…"), Some("collection.move-into"));
        }
        menu.append_section(None, &edit_section);

        if nonempty {
            let replace = gio::Menu::new();
            append_target(
                &replace,
                "Find More Like This Bucket…",
                "win.similar-to-bucket",
                &id.to_variant(),
            );
            append_target(
                &replace,
                "Replace Originals From This Bucket…",
                "win.replace-originals-in-bucket",
                &id.to_variant(),
            );
            menu.append_section(None, &replace);
        }

        let delete_section = gio::Menu::new();
        delete_section.append(Some("Delete Bucket"), Some("collection.delete"));
        menu.append_section(None, &delete_section);
        menu
    }

    pub(crate) fn emit_collection_selected(&self, id: i64) {
        if let Some(cb) = self.imp().collection_selected_cb.borrow().as_ref() {
            cb(id);
        }
    }

    fn emit_collection_add_requested(&self) {
        if let Some(cb) = self.imp().collection_add_requested_cb.borrow().as_ref() {
            cb();
        }
    }

    fn emit_collection_rename_requested(&self, id: i64) {
        if let Some(cb) = self.imp().collection_rename_requested_cb.borrow().as_ref() {
            cb(id);
        }
    }

    fn emit_collection_color_requested(&self, id: i64) {
        if let Some(cb) = self.imp().collection_color_requested_cb.borrow().as_ref() {
            cb(id);
        }
    }

    fn emit_collection_promote_requested(&self, id: i64) {
        if let Some(cb) = self.imp().collection_promote_requested_cb.borrow().as_ref() {
            cb(id);
        }
    }

    fn emit_collection_move_requested(&self, id: i64) {
        if let Some(cb) = self.imp().collection_move_requested_cb.borrow().as_ref() {
            cb(id);
        }
    }

    fn emit_collection_reparent_requested(&self, source_id: i64, target_parent_id: i64) {
        if let Some(cb) = self
            .imp()
            .collection_reparent_requested_cb
            .borrow()
            .as_ref()
        {
            cb(source_id, target_parent_id);
        }
    }

    fn emit_collection_delete_requested(&self, id: i64) {
        if let Some(cb) = self.imp().collection_delete_requested_cb.borrow().as_ref() {
            cb(id);
        }
    }

    fn toggle_collection_collapsed(&self, id: i64) {
        let imp = self.imp();
        {
            let mut collapsed = imp.collapsed_collection_ids.borrow_mut();
            if !collapsed.insert(id) {
                collapsed.remove(&id);
            }
        }
        self.show_collections();
    }

    fn attach_folder_row_menu(&self, row: &FolderRow) {
        install_drop(row, Target::Folder(row.path()));
        if let Some(disclosure) = row.disclosure_button() {
            let row_weak = row.downgrade();
            let widget_weak = self.downgrade();
            disclosure.connect_clicked(move |_| {
                let Some(widget) = widget_weak.upgrade() else {
                    return;
                };
                let Some(row) = row_weak.upgrade() else {
                    return;
                };
                widget.toggle_folder_collapsed(row.path());
            });
        }

        let popover = gtk4::PopoverMenu::from_model(None::<&gio::Menu>);
        popover.set_has_arrow(false);
        popover.set_position(gtk4::PositionType::Right);
        popover.set_parent(row);
        unsafe {
            row.set_data("sidebar-menu", popover.clone());
        }

        let group = gio::SimpleActionGroup::new();
        let widget_weak = self.downgrade();
        let row_weak = row.downgrade();
        let toggle_ignore = gio::SimpleAction::new("toggle-ignore", None);
        toggle_ignore.connect_activate(move |_, _| {
            let Some(widget) = widget_weak.upgrade() else {
                return;
            };
            let Some(row) = row_weak.upgrade() else {
                return;
            };
            let ignored = !row.ignored();
            row.set_ignored(ignored);
            widget.emit_folder_ignored_changed(row.path(), ignored);
        });
        group.add_action(&toggle_ignore);
        row.insert_action_group("folder", Some(&group));

        let gesture = gtk4::GestureClick::new();
        gesture.set_button(0);
        gesture.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let row_weak = row.downgrade();
        gesture.connect_pressed(move |gesture, _, x, y| {
            let button = gesture.current_button();
            let ctrl_click = button == 1
                && gesture
                    .current_event_state()
                    .contains(gtk4::gdk::ModifierType::CONTROL_MASK);
            if (button == 3 || ctrl_click)
                && row_weak
                    .upgrade()
                    .is_some_and(|row| popup_row_menu(row.upcast_ref(), x, y))
            {
                gesture.set_state(gtk4::EventSequenceState::Claimed);
            }
        });
        row.add_controller(gesture);
    }

    fn toggle_folder_collapsed(&self, path: PathBuf) {
        let imp = self.imp();
        let now_collapsed = {
            let mut collapsed = imp.collapsed_folder_paths.borrow_mut();
            if !collapsed.insert(path.clone()) {
                collapsed.remove(&path);
                false
            } else {
                true
            }
        };
        crate::bench_event!(
            "sidebar.folder_toggle",
            serde_json::json!({
                "path": path.display().to_string(),
                "collapsed": now_collapsed,
            }),
        );
        let tree = imp.folder_tree.borrow().clone();
        let ignored_folders = imp.ignored_folders.borrow().clone();
        self.show_folder_tree(&tree, &ignored_folders, false);
        self.select_folder(&path);
    }
}

/// The one sidebar section heading (D58): an 11 px dim tracked label and
/// at most one 20 px icon button at its end. Folders, Work and Buckets
/// all use it, so their headings line up.
pub(crate) fn section_heading(label: &gtk4::Label, end: Option<&gtk4::Widget>) -> gtk4::Box {
    let heading = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    heading.add_css_class("sharpr-section-heading");
    label.set_halign(gtk4::Align::Start);
    label.set_valign(gtk4::Align::Center);
    label.set_hexpand(true);
    label.set_xalign(0.0);
    heading.append(label);
    if let Some(end) = end {
        end.set_valign(gtk4::Align::Center);
        heading.append(end);
    }
    heading
}

/// A quiet dim line under a sidebar heading: what an empty list is for,
/// or (with `.error`) why it could not be read.
pub(crate) fn sidebar_hint() -> gtk4::Label {
    let hint = gtk4::Label::new(None);
    hint.add_css_class("sharpr-sidebar-hint");
    hint.set_xalign(0.0);
    hint.set_wrap(true);
    hint.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
    hint.set_visible(false);
    hint
}

/// The flat, empty slot a folder row's disclosure triangle takes, so a row
/// without one (a Workbench) lines its icon and name up with folders.
pub(crate) fn disclosure_slot() -> gtk4::Button {
    // The same widget as the triangle, so the widths match exactly; a
    // screen reader passes over it.
    let slot: gtk4::Button = glib::Object::builder()
        .property("accessible-role", gtk4::AccessibleRole::Presentation)
        .build();
    slot.add_css_class("flat");
    slot.add_css_class("collection-disclosure");
    slot.set_icon_name("pan-end-symbolic");
    slot.set_sensitive(false);
    slot.set_opacity(0.0);
    slot.set_focusable(false);
    slot.set_can_target(false);
    slot
}

/// What one refresh of the bucket list did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BucketRefresh {
    /// Buckets looked at, each at most once.
    pub visited: usize,
    pub created: usize,
    pub removed: usize,
    pub moved: usize,
    /// Kept rows that changed what they show.
    pub updated: usize,
    pub style_loads: super::look::StyleLoads,
}

/// What a bucket's row shows.
#[derive(Clone, Debug, PartialEq, Eq)]
struct BucketRow {
    id: i64,
    name: String,
    /// The bucket's own colour, or its top-level bucket's.
    color: String,
    item_count: usize,
    depth: u32,
    has_children: bool,
    collapsed: bool,
}

#[cfg(test)]
thread_local! { pub(crate) static BUCKET_TREES_BUILT: Cell<u32> = const { Cell::new(0) }; }

/// The buckets under each parent, by name: the one index a refresh needs.
/// Values are positions in the slice it was built from.
struct BucketTree(HashMap<Option<i64>, Vec<usize>>);

impl BucketTree {
    fn new(collections: &[Collection]) -> Self {
        #[cfg(test)]
        BUCKET_TREES_BUILT.with(|built| built.set(built.get() + 1));
        let mut children: HashMap<Option<i64>, Vec<usize>> = HashMap::new();
        for (index, collection) in collections.iter().enumerate() {
            children
                .entry(collection.parent_id)
                .or_default()
                .push(index);
        }
        for siblings in children.values_mut() {
            siblings.sort_by_cached_key(|&index| collections[index].name.to_lowercase());
        }
        Self(children)
    }

    /// The rows to show, top to bottom, and how many buckets were visited.
    fn visible(
        &self,
        collections: &[Collection],
        collapsed_ids: &HashSet<i64>,
    ) -> (Vec<BucketRow>, usize) {
        let (mut rows, mut visited) = (Vec::new(), 0);
        let children = |id| self.0.get(&id).map(Vec::as_slice).unwrap_or_default();
        // Each entry carries its depth and its top-level bucket's colour.
        let mut pending: Vec<(usize, u32, Option<&str>)> = children(None)
            .iter()
            .rev()
            .map(|&index| (index, 0, None))
            .collect();
        while let Some((index, depth, inherited)) = pending.pop() {
            visited += 1;
            let collection = &collections[index];
            let own = collection.color.as_deref();
            let root_color = inherited
                .or(own)
                .unwrap_or_else(|| fallback_collection_color(collection.id));
            let below = children(Some(collection.id));
            let collapsed = collapsed_ids.contains(&collection.id);
            rows.push(BucketRow {
                id: collection.id,
                name: collection.name.clone(),
                color: own.unwrap_or(root_color).to_string(),
                item_count: collection.item_count,
                depth,
                has_children: !below.is_empty(),
                collapsed,
            });
            if !collapsed {
                pending.extend(
                    below
                        .iter()
                        .rev()
                        .map(|&child| (child, depth + 1, Some(root_color))),
                );
            }
        }
        (rows, visited)
    }
}

/// Marks the longest run of `values` (not necessarily adjacent) already in
/// rising order: the rows that can stay while the others move around them.
fn longest_increasing(values: &[usize]) -> Vec<bool> {
    let mut tails: Vec<usize> = Vec::new();
    let mut previous = vec![None; values.len()];
    for (index, value) in values.iter().enumerate() {
        let length = tails.partition_point(|&tail| values[tail] < *value);
        previous[index] = length.checked_sub(1).map(|before| tails[before]);
        if length == tails.len() {
            tails.push(index);
        } else {
            tails[length] = index;
        }
    }
    let mut marked = vec![false; values.len()];
    let mut current = tails.last().copied();
    while let Some(index) = current {
        marked[index] = true;
        current = previous[index];
    }
    marked
}

fn fallback_collection_color(collection_id: i64) -> &'static str {
    use crate::palette::BUCKETS as PALETTE;
    PALETTE[(collection_id as usize) % PALETTE.len()]
}

fn apply_icon_color(image: &gtk4::Image, color: &str) -> String {
    let class = super::look::color_class(color, false);
    image.add_css_class(&class);
    class
}

/// Walks the library root and reports each folder the sidebar should list: one
/// with images of its own, or a disabled one (shown dimmed, not entered). The
/// walk stays on the root's filesystem and skips hidden folders (`model::walk`),
/// so a root such as Home does not crawl network shares or `.cache`. Ancestors of
/// a reported folder are listed too; `folder_tree_from` adds them.
fn scan_image_folders(
    root: &Path,
    disabled: &[PathBuf],
    canceled: &dyn Fn() -> bool,
    found: &mut dyn FnMut(&Path),
) {
    let device = walk::device_of(root);
    scan_image_folders_below(root, device, disabled, canceled, found);
}

fn scan_image_folders_below(
    path: &Path,
    device: Option<u64>,
    disabled: &[PathBuf],
    canceled: &dyn Fn() -> bool,
    found: &mut dyn FnMut(&Path),
) {
    if canceled() {
        return;
    }
    if row_is_ignored(path, disabled) {
        found(path);
        return;
    }
    let Ok(entries) = std::fs::read_dir(path) else {
        return;
    };
    let mut has_images = false;
    for entry in entries.filter_map(Result::ok) {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_file() && is_image_file(&entry.path()) {
            has_images = true;
        } else if file_type.is_dir() && walk::may_descend_into(&entry, device) {
            scan_image_folders_below(&entry.path(), device, disabled, canceled, found);
        }
    }
    if has_images {
        found(path);
    }
}

/// The sidebar tree for the folders found so far: each one under `root`, with
/// the folders between it and the root, children in path order.
fn folder_tree_from(root: &Path, found: &HashSet<PathBuf>) -> Vec<FolderNode> {
    let mut children: HashMap<&Path, HashSet<&Path>> = HashMap::new();
    let mut listed: HashSet<&Path> = HashSet::new();
    for folder in found.iter().filter(|folder| folder.starts_with(root)) {
        let mut current = folder.as_path();
        while listed.insert(current) {
            if current == root {
                break;
            }
            let Some(parent) = current.parent() else {
                break;
            };
            children.entry(parent).or_default().insert(current);
            current = parent;
        }
    }
    if !listed.contains(root) {
        return Vec::new();
    }
    fn node(path: &Path, children: &HashMap<&Path, HashSet<&Path>>) -> FolderNode {
        let mut below: Vec<FolderNode> = children
            .get(path)
            .into_iter()
            .flatten()
            .map(|child| node(child, children))
            .collect();
        below.sort_by(|a, b| path_sort_key(&a.path, &b.path));
        FolderNode {
            path: path.to_path_buf(),
            children: below,
        }
    }
    vec![node(root, &children)]
}

/// Which rows of `new` are not in `old`, if `new` is `old` with rows added
/// (same order and depths), so the list can grow in place and keep its
/// selection and scroll position. `None` means the rows must be rebuilt.
fn rows_added(old: &[FolderListEntry], new: &[FolderListEntry]) -> Option<Vec<usize>> {
    let mut kept = old.iter().peekable();
    let mut added = Vec::new();
    for (index, entry) in new.iter().enumerate() {
        match kept.peek() {
            Some(row) if row.path == entry.path && row.depth == entry.depth => {
                kept.next();
            }
            _ => added.push(index),
        }
    }
    kept.peek().is_none().then_some(added)
}

fn visible_folder_entries(
    tree: &[FolderNode],
    collapsed_paths: &HashSet<PathBuf>,
) -> Vec<FolderListEntry> {
    let mut rows = Vec::new();
    append_visible_folder_nodes(tree, 0, collapsed_paths, &mut rows);
    rows
}

fn append_visible_folder_nodes(
    nodes: &[FolderNode],
    depth: u32,
    collapsed: &HashSet<PathBuf>,
    out: &mut Vec<FolderListEntry>,
) {
    for node in nodes {
        let has_children = !node.children.is_empty();
        out.push(FolderListEntry {
            label: folder_label(node.path.as_path()),
            path: node.path.clone(),
            depth,
            has_children,
        });
        if !collapsed.contains(&node.path) {
            append_visible_folder_nodes(&node.children, depth + 1, collapsed, out);
        }
    }
}

fn collect_folder_paths(nodes: &[FolderNode], out: &mut HashSet<PathBuf>) {
    for node in nodes {
        out.insert(node.path.clone());
        collect_folder_paths(&node.children, out);
    }
}

fn default_collapsed_folder_paths(tree: &[FolderNode]) -> HashSet<PathBuf> {
    let mut collapsed = HashSet::new();
    collect_default_collapsed_paths(tree, 0, &mut collapsed);
    collapsed
}

fn collect_default_collapsed_paths(
    nodes: &[FolderNode],
    depth: u32,
    collapsed: &mut HashSet<PathBuf>,
) {
    for node in nodes {
        if depth >= 1 {
            collapsed.insert(node.path.clone());
        }
        collect_default_collapsed_paths(&node.children, depth + 1, collapsed);
    }
}

fn preferred_initial_folder_path(
    tree: &[FolderNode],
    entries: &[FolderListEntry],
    ignored_folders: &[PathBuf],
) -> Option<PathBuf> {
    if let Some(path) = tree
        .first()
        .filter(|root| tree.len() == 1 && !root.children.is_empty())
        .and_then(|root| {
            root.children
                .iter()
                .find(|child| !row_is_ignored(&child.path, ignored_folders))
                .map(|child| child.path.clone())
        })
    {
        return Some(path);
    }

    entries
        .iter()
        .find(|entry| !row_is_ignored(&entry.path, ignored_folders))
        .map(|entry| entry.path.clone())
}

fn folder_label(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| path.display().to_string())
}

fn path_sort_key(a: &Path, b: &Path) -> std::cmp::Ordering {
    a.to_string_lossy()
        .to_lowercase()
        .cmp(&b.to_string_lossy().to_lowercase())
}

fn is_image_file(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return false;
    };
    if name.contains(".pending-") || name.contains(".ncnn-intermediate") {
        return false;
    }
    path.extension()
        .map(|ext| {
            let ext = ext.to_string_lossy().to_lowercase();
            IMAGE_EXTENSIONS.contains(&ext.as_str())
        })
        .unwrap_or(false)
}

fn row_is_ignored(path: &Path, ignored_folders: &[PathBuf]) -> bool {
    ignored_folders
        .iter()
        .any(|folder| path.starts_with(folder))
}

fn folder_row_activation_toggles_collapse(_has_children: bool) -> bool {
    false
}

fn folder_disclosure_icon_name(is_collapsed: bool) -> &'static str {
    if is_collapsed {
        "pan-end-symbolic"
    } else {
        "pan-down-symbolic"
    }
}

mod folder_row_imp {
    use super::*;

    #[derive(Default)]
    pub struct FolderRow {
        pub path: RefCell<PathBuf>,
        pub ignored: Cell<bool>,
        pub depth: Cell<u32>,
        pub has_children: Cell<bool>,
        pub disclosure_button: RefCell<Option<gtk4::Button>>,
        pub content_box: RefCell<Option<gtk4::Box>>,
        pub tree_guide: RefCell<Option<gtk4::Box>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for FolderRow {
        const NAME: &'static str = "SharprFolderRow";
        type Type = super::FolderRow;
        type ParentType = gtk4::ListBoxRow;
    }

    impl ObjectImpl for FolderRow {}
    impl WidgetImpl for FolderRow {}
    impl ListBoxRowImpl for FolderRow {}
}

glib::wrapper! {
    pub struct FolderRow(ObjectSubclass<folder_row_imp::FolderRow>)
        @extends gtk4::ListBoxRow, gtk4::Widget,
                 @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget, gtk4::Actionable;
}

impl FolderRow {
    pub fn new(
        path: PathBuf,
        label: &str,
        depth: u32,
        has_children: bool,
        is_collapsed: bool,
        color: Option<&str>,
    ) -> Self {
        let row: Self = glib::Object::new();
        *row.imp().path.borrow_mut() = path;
        row.imp().depth.set(depth);
        row.imp().has_children.set(has_children);

        let icon_name = folder_icon_name(&row.path());
        let icon = gtk4::Image::from_icon_name(icon_name);
        icon.set_pixel_size(14);
        if let Some(color) = color {
            apply_icon_color(&icon, color);
        }
        let disclosure = gtk4::Button::new();
        disclosure.add_css_class("flat");
        disclosure.add_css_class("collection-disclosure");
        disclosure.set_icon_name(folder_disclosure_icon_name(is_collapsed));
        disclosure.set_sensitive(has_children);
        disclosure.set_opacity(if has_children { 1.0 } else { 0.0 });
        // Root rows keep the 14 px disclosure rail so top-level icons align;
        // leaf children collapse it to 0 px and sit beside a 1 px tree guide.
        disclosure.set_visible(depth == 0 || has_children);
        disclosure.set_tooltip_text(Some("Expand or collapse"));
        *row.imp().disclosure_button.borrow_mut() = Some(disclosure.clone());
        let name_label = gtk4::Label::new(Some(label));
        name_label.set_halign(gtk4::Align::Start);
        name_label.set_xalign(0.0);
        name_label.set_hexpand(true);
        name_label.set_width_chars(1);
        name_label.set_ellipsize(gtk4::pango::EllipsizeMode::End);

        let hbox = gtk4::Box::new(gtk4::Orientation::Horizontal, 5);
        hbox.set_margin_end(6);
        hbox.set_margin_top(2);
        hbox.set_margin_bottom(2);
        if depth == 0 {
            hbox.set_margin_start(2);
            hbox.append(&disclosure);
        } else {
            let guide = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
            guide.add_css_class("sharpr-tree-guide");
            guide.set_vexpand(true);
            guide.set_margin_end(14);
            guide.set_visible(!has_children);
            let visual_depth = depth.min(8);
            hbox.set_margin_start(if has_children {
                10 + ((visual_depth - 1) as i32 * 8)
            } else {
                9 + ((visual_depth - 1) as i32 * 8)
            });
            hbox.append(&guide);
            hbox.append(&disclosure);
            *row.imp().tree_guide.borrow_mut() = Some(guide);
        }
        *row.imp().content_box.borrow_mut() = Some(hbox.clone());
        hbox.append(&icon);
        hbox.append(&name_label);

        row.set_tooltip_text(Some(label));
        row.set_child(Some(&hbox));
        row
    }

    pub fn path(&self) -> PathBuf {
        self.imp().path.borrow().clone()
    }

    pub fn ignored(&self) -> bool {
        self.imp().ignored.get()
    }

    pub fn has_children(&self) -> bool {
        self.imp().has_children.get()
    }

    pub fn disclosure_button(&self) -> Option<gtk4::Button> {
        self.imp().disclosure_button.borrow().clone()
    }

    /// A folder that gains its first subfolder (or loses its last) gets its
    /// disclosure arrow without the row being rebuilt.
    pub fn set_has_children(&self, has_children: bool, is_collapsed: bool) {
        if self.imp().has_children.replace(has_children) == has_children {
            return;
        }
        let depth = self.imp().depth.get();
        if let Some(disclosure) = self.disclosure_button() {
            disclosure.set_icon_name(folder_disclosure_icon_name(is_collapsed));
            disclosure.set_sensitive(has_children);
            disclosure.set_opacity(if has_children { 1.0 } else { 0.0 });
            disclosure.set_visible(depth == 0 || has_children);
        }
        if depth > 0 {
            if let Some(guide) = self.imp().tree_guide.borrow().as_ref() {
                guide.set_visible(!has_children);
            }
            if let Some(hbox) = self.imp().content_box.borrow().as_ref() {
                let visual_depth = depth.min(8);
                hbox.set_margin_start(if has_children {
                    10 + ((visual_depth - 1) as i32 * 8)
                } else {
                    9 + ((visual_depth - 1) as i32 * 8)
                });
            }
        }
    }

    pub fn set_ignored(&self, ignored: bool) {
        self.imp().ignored.set(ignored);
        self.set_opacity(if ignored { 0.45 } else { 1.0 });
        self.set_tooltip_text(if ignored {
            Some("Folder disabled")
        } else {
            None
        });
    }
}

/// The folder-icon colour of the root `path` lies under (D41), by root order.
fn root_color(roots: &[PathBuf], path: &Path) -> Option<&'static str> {
    let index = roots.iter().position(|root| path.starts_with(root))?;
    Some(crate::palette::ROOTS[index % crate::palette::ROOTS.len()])
}

fn folder_icon_name(path: &Path) -> &'static str {
    let s = path.to_string_lossy();
    if s.contains("/Pictures") || s.contains("/photos") || s.contains("/Photos") {
        "folder-pictures-symbolic"
    } else if s.contains("/Downloads") || s.contains("/downloads") {
        "folder-download-symbolic"
    } else if s.contains("/Videos") || s.contains("/videos") {
        "folder-videos-symbolic"
    } else if s.contains("/Music") || s.contains("/music") {
        "folder-music-symbolic"
    } else if s.contains("/Documents") || s.contains("/documents") {
        "folder-documents-symbolic"
    } else {
        "folder-symbolic"
    }
}

// ---------------------------------------------------------------------------
// CollectionRow GObject
// ---------------------------------------------------------------------------

mod collection_row_imp {
    use super::*;

    #[derive(Default)]
    pub struct CollectionRow {
        /// What the row shows now; `None` until it is first filled.
        pub(super) shown: RefCell<Option<BucketRow>>,
        pub content_box: gtk4::Box,
        pub tree_guide: gtk4::Box,
        pub disclosure: gtk4::Button,
        pub badge: gtk4::Image,
        pub badge_class: RefCell<String>,
        pub name_label: gtk4::Label,
        pub count_label: gtk4::Label,
        pub drag_source: RefCell<Option<gtk4::DragSource>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for CollectionRow {
        const NAME: &'static str = "SharprCollectionRow";
        type Type = super::CollectionRow;
        type ParentType = gtk4::ListBoxRow;
    }

    impl ObjectImpl for CollectionRow {}
    impl WidgetImpl for CollectionRow {}
    impl ListBoxRowImpl for CollectionRow {}
}

glib::wrapper! {
    pub struct CollectionRow(ObjectSubclass<collection_row_imp::CollectionRow>)
        @extends gtk4::ListBoxRow, gtk4::Widget,
                 @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget, gtk4::Actionable;
}

impl CollectionRow {
    fn new(bucket: &BucketRow) -> Self {
        let row: Self = glib::Object::new();
        let imp = row.imp();

        imp.disclosure.add_css_class("flat");
        imp.disclosure.add_css_class("collection-disclosure");
        imp.disclosure.set_tooltip_text(Some("Expand or collapse"));

        // Keep collections on the same symbolic icon coloring path as folders.
        // The previous background-painted badge could regress into a broken icon.
        imp.badge.set_icon_name(Some("sharpr-bucket-symbolic"));
        imp.badge.set_pixel_size(14);
        imp.badge.set_halign(gtk4::Align::Center);
        imp.badge.set_valign(gtk4::Align::Center);

        imp.name_label.set_halign(gtk4::Align::Start);
        imp.name_label.set_xalign(0.0);
        imp.name_label.set_hexpand(true);
        imp.name_label.set_width_chars(1);
        imp.name_label
            .set_ellipsize(gtk4::pango::EllipsizeMode::End);

        imp.count_label.add_css_class("dim-label");
        imp.count_label.add_css_class("caption");
        imp.count_label.set_margin_start(4);

        imp.tree_guide.set_orientation(gtk4::Orientation::Vertical);
        imp.tree_guide.add_css_class("sharpr-tree-guide");
        imp.tree_guide.set_vexpand(true);
        imp.tree_guide.set_margin_end(14);

        imp.content_box.set_spacing(5);
        imp.content_box.set_margin_end(6);
        imp.content_box.set_margin_top(2);
        imp.content_box.set_margin_bottom(2);
        imp.content_box.append(&imp.tree_guide);
        imp.content_box.append(&imp.disclosure);
        imp.content_box.append(&imp.badge);
        imp.content_box.append(&imp.name_label);
        imp.content_box.append(&imp.count_label);

        row.fill(bucket);
        row.set_child(Some(&imp.content_box));
        row
    }

    /// Shows `bucket`, setting only what differs. Returns whether anything did.
    fn fill(&self, bucket: &BucketRow) -> bool {
        let imp = self.imp();
        let old = imp.shown.replace(Some(bucket.clone()));
        let old = old.as_ref();
        if old == Some(bucket) {
            return false;
        }
        if old.is_none_or(|old| old.name != bucket.name) {
            imp.name_label.set_text(&bucket.name);
            self.set_tooltip_text(Some(&bucket.name));
        }
        if old.is_none_or(|old| old.item_count != bucket.item_count) {
            let mut buffer = itoa::Buffer::new();
            imp.count_label.set_text(buffer.format(bucket.item_count));
            imp.count_label.set_tooltip_text(Some(&format!(
                "{} image{}",
                bucket.item_count,
                if bucket.item_count == 1 { "" } else { "s" }
            )));
        }
        if old.is_none_or(|old| old.color != bucket.color) {
            let class = apply_icon_color(&imp.badge, &bucket.color);
            let before = imp.badge_class.replace(class.clone());
            if !before.is_empty() && before != class {
                imp.badge.remove_css_class(&before);
            }
        }
        if old.is_none_or(|old| old.collapsed != bucket.collapsed) {
            imp.disclosure
                .set_icon_name(folder_disclosure_icon_name(bucket.collapsed));
        }
        if old
            .is_none_or(|old| old.depth != bucket.depth || old.has_children != bucket.has_children)
        {
            let top = bucket.depth == 0;
            imp.disclosure.set_sensitive(bucket.has_children);
            imp.disclosure
                .set_opacity(if bucket.has_children { 1.0 } else { 0.0 });
            // Root rows keep the disclosure rail so top-level icons align;
            // leaf children sit beside a tree guide instead.
            imp.disclosure.set_visible(top || bucket.has_children);
            imp.tree_guide.set_visible(!top && !bucket.has_children);
            imp.content_box.set_margin_start(if top {
                2
            } else {
                (if bucket.has_children { 10 } else { 9 }) + (bucket.depth.min(8) as i32 - 1) * 8
            });
            imp.badge.set_opacity(if top { 1.0 } else { 0.78 });
            let (add, remove) = if top {
                ("collection-root-row", "collection-child-row")
            } else {
                ("collection-child-row", "collection-root-row")
            };
            self.add_css_class(add);
            self.remove_css_class(remove);
            self.sync_drag_source();
        }
        true
    }

    fn set_drag_source(&self, source: gtk4::DragSource) {
        self.add_controller(source.clone());
        self.imp().drag_source.replace(Some(source));
        self.sync_drag_source();
    }

    fn sync_drag_source(&self) {
        if let Some(source) = self.imp().drag_source.borrow().as_ref() {
            source.set_propagation_phase(if self.has_children() {
                gtk4::PropagationPhase::None
            } else {
                gtk4::PropagationPhase::Bubble
            });
        }
    }

    fn with_shown<T: Default>(&self, read: impl FnOnce(&BucketRow) -> T) -> T {
        self.imp()
            .shown
            .borrow()
            .as_ref()
            .map(read)
            .unwrap_or_default()
    }

    pub fn collection_id(&self) -> i64 {
        self.with_shown(|bucket| bucket.id)
    }

    pub fn collection_name(&self) -> String {
        self.with_shown(|bucket| bucket.name.clone())
    }

    pub fn disclosure_button(&self) -> gtk4::Button {
        self.imp().disclosure.clone()
    }

    pub fn has_children(&self) -> bool {
        self.with_shown(|bucket| bucket.has_children)
    }

    pub fn has_parent(&self) -> bool {
        self.with_shown(|bucket| bucket.depth > 0)
    }
}

pub(crate) fn append_target(menu: &gio::Menu, label: &str, action: &str, target: &glib::Variant) {
    let item = gio::MenuItem::new(Some(label), None);
    item.set_action_and_target_value(Some(action), Some(target));
    menu.append_item(&item);
}

pub(crate) fn valid_bucket_parent(
    buckets: &[crate::library_index::Collection],
    source: i64,
    mut target: i64,
) -> bool {
    for _ in 0..=buckets.len() {
        if target == source {
            return false;
        }
        let Some(parent) = buckets.iter().find(|bucket| bucket.id == target) else {
            return false;
        };
        let Some(id) = parent.parent_id else {
            return true;
        };
        target = id;
    }
    false
}

pub(crate) fn detach_row_menu(row: &gtk4::Widget) {
    if let Some(popover) = unsafe { row.steal_data::<gtk4::PopoverMenu>("sidebar-menu") } {
        popover.unparent();
    }
}

pub(crate) fn popup_row_menu(row: &gtk4::ListBoxRow, x: f64, y: f64) -> bool {
    let Some(popover) = (unsafe { row.data::<gtk4::PopoverMenu>("sidebar-menu") })
        .map(|p| unsafe { p.as_ref() }.clone())
    else {
        return false;
    };
    let Some(win) = row.root().and_downcast::<super::window::SharprWindow>() else {
        return false;
    };
    if !win.browse_live() {
        return false;
    }
    if let Some(folder) = row.downcast_ref::<FolderRow>() {
        let path = folder.path();
        let state = win.app_state();
        let state = state.borrow();
        let menu = gio::Menu::new();
        if folder.ignored() || super::window::path_is_disabled(&path, &state.disabled_folders) {
            menu.append(Some("Enable Folder"), Some("folder.toggle-ignore"));
        } else {
            let target = path.to_string_lossy().to_variant();
            let open = gio::Menu::new();
            append_target(&open, "Open on Table", "win.table-folder", &target);
            append_target(&open, "Show in File Manager", "win.reveal-folder", &target);
            menu.append_section(None, &open);
            if win.work_path_kind(&path) == super::window::WorkPathKind::Ordinary {
                let replace = gio::Menu::new();
                append_target(
                    &replace,
                    "Replace Originals From This Folder…",
                    "win.replace-originals-in-folder",
                    &target,
                );
                menu.append_section(None, &replace);
            }
            let library = gio::Menu::new();
            library.append(Some("Disable Folder"), Some("folder.toggle-ignore"));
            let roots = state.settings.library_roots();
            if roots.len() > 1 && roots.contains(&path) {
                append_target(
                    &library,
                    "Remove from Library",
                    "win.remove-library-root",
                    &target,
                );
            }
            menu.append_section(None, &library);
        }
        popover.set_menu_model(Some(&menu));
    }
    popover.set_pointing_to(Some(&gdk4::Rectangle::new(x as i32, y as i32, 1, 1)));
    popover.popup();
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(path: &str, children: Vec<FolderNode>) -> FolderNode {
        FolderNode {
            path: PathBuf::from(path),
            children,
        }
    }

    #[test]
    fn drilldown_defaults_to_root_expanded_with_children_collapsed() {
        let tree = vec![node(
            "/Pictures",
            vec![
                node(
                    "/Pictures/Art",
                    vec![node("/Pictures/Art/Sketches", vec![])],
                ),
                node("/Pictures/Backup", vec![]),
            ],
        )];

        let collapsed = default_collapsed_folder_paths(&tree);

        assert!(!collapsed.contains(&PathBuf::from("/Pictures")));
        assert!(collapsed.contains(&PathBuf::from("/Pictures/Art")));
        assert!(collapsed.contains(&PathBuf::from("/Pictures/Art/Sketches")));
        assert!(collapsed.contains(&PathBuf::from("/Pictures/Backup")));
    }

    #[test]
    fn drilldown_prefers_first_direct_child_for_initial_selection() {
        let tree = vec![node(
            "/Pictures",
            vec![
                node(
                    "/Pictures/Art",
                    vec![node("/Pictures/Art/Sketches", vec![])],
                ),
                node("/Pictures/Backup", vec![]),
            ],
        )];
        let entries = visible_folder_entries(&tree, &default_collapsed_folder_paths(&tree));

        let selected = preferred_initial_folder_path(&tree, &entries, &[]).unwrap();

        assert_eq!(selected, PathBuf::from("/Pictures/Art"));
    }

    #[test]
    fn initial_selection_skips_ignored_direct_children() {
        let tree = vec![node(
            "/Pictures",
            vec![
                node("/Pictures/Art", vec![]),
                node("/Pictures/Backup", vec![]),
            ],
        )];
        let entries = visible_folder_entries(&tree, &default_collapsed_folder_paths(&tree));
        let ignored = vec![PathBuf::from("/Pictures/Art")];

        let selected = preferred_initial_folder_path(&tree, &entries, &ignored).unwrap();

        assert_eq!(selected, PathBuf::from("/Pictures/Backup"));
    }

    fn scratch_folder(name: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("sharpr-sidebar-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn touch(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"").unwrap();
    }

    fn scanned(root: &Path, disabled: &[PathBuf]) -> HashSet<PathBuf> {
        let mut found = HashSet::new();
        scan_image_folders(root, disabled, &|| false, &mut |path| {
            found.insert(path.to_path_buf());
        });
        found
    }

    #[test]
    fn scan_lists_nested_image_folders_and_skips_hidden_ones() {
        let root = scratch_folder("scan");
        touch(&root.join("Pictures/a.jpg"));
        touch(&root.join("Pictures/Trips/Rome/b.png"));
        touch(&root.join("Documents/notes.txt"));
        touch(&root.join(".cache/thumbs/c.jpg"));
        touch(&root.join("Pictures/.thumbnails/d.jpg"));

        let found = scanned(&root, &[]);

        assert_eq!(
            found,
            HashSet::from([root.join("Pictures"), root.join("Pictures/Trips/Rome")])
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn scan_lists_a_disabled_folder_without_entering_it() {
        let root = scratch_folder("disabled");
        touch(&root.join("Art/a.jpg"));
        touch(&root.join("Art/Old/b.jpg"));

        let found = scanned(&root, &[root.join("Art/Old")]);

        assert_eq!(
            found,
            HashSet::from([root.join("Art"), root.join("Art/Old")])
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn scan_stops_when_canceled() {
        let root = scratch_folder("canceled");
        touch(&root.join("Art/a.jpg"));
        let mut found = HashSet::new();
        scan_image_folders(&root, &[], &|| true, &mut |path| {
            found.insert(path.to_path_buf());
        });
        assert!(found.is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn tree_from_found_folders_adds_the_folders_between() {
        let root = PathBuf::from("/home/u");
        let found = HashSet::from([
            PathBuf::from("/home/u/Pictures/Trips/Rome"),
            PathBuf::from("/home/u/Art"),
            PathBuf::from("/home/u/Pictures"),
            PathBuf::from("/elsewhere/Stray"),
        ]);

        let tree = folder_tree_from(&root, &found);

        let entries = visible_folder_entries(&tree, &HashSet::new());
        let listed: Vec<_> = entries.iter().map(|e| (e.path.clone(), e.depth)).collect();
        assert_eq!(
            listed,
            vec![
                (PathBuf::from("/home/u"), 0),
                (PathBuf::from("/home/u/Art"), 1),
                (PathBuf::from("/home/u/Pictures"), 1),
                (PathBuf::from("/home/u/Pictures/Trips"), 2),
                (PathBuf::from("/home/u/Pictures/Trips/Rome"), 3),
            ]
        );
        assert!(folder_tree_from(&root, &HashSet::new()).is_empty());
        assert!(folder_tree_from(&root, &HashSet::from([PathBuf::from("/other/x")])).is_empty());
    }

    #[test]
    fn rows_added_recognises_a_list_that_only_grew() {
        let row = |path: &str, depth: u32| FolderListEntry {
            path: PathBuf::from(path),
            label: String::new(),
            depth,
            has_children: false,
        };
        let old = [row("/r", 0), row("/r/b", 1)];

        let grown = [row("/r", 0), row("/r/a", 1), row("/r/b", 1), row("/r/c", 1)];
        assert_eq!(rows_added(&old, &grown), Some(vec![1, 3]));
        assert_eq!(rows_added(&[], &grown), Some(vec![0, 1, 2, 3]));
        assert_eq!(rows_added(&old, &old), Some(vec![]));

        let shrunk = [row("/r", 0)];
        assert_eq!(rows_added(&old, &shrunk), None, "a row went away");
        let moved = [row("/r", 0), row("/r/b", 2)];
        assert_eq!(rows_added(&old, &moved), None, "a row changed depth");
    }

    fn bucket(id: i64, parent_id: Option<i64>, name: &str, color: Option<&str>) -> Collection {
        Collection {
            id,
            parent_id,
            name: name.into(),
            primary_tag: String::new(),
            extra_tags: Vec::new(),
            color: color.map(str::to_string),
            icon_name: None,
            created_at: 0,
            updated_at: 0,
            item_count: 0,
        }
    }

    #[test]
    fn bucket_rows_carry_depth_disclosure_and_top_level_colour() {
        let buckets = [
            bucket(4, Some(3), "Leaf", None),
            bucket(3, Some(1), "Middle", Some("#112233")),
            bucket(1, None, "zebra", Some("#445566")),
            bucket(2, None, "Apple", None),
            bucket(9, Some(8), "Orphan", None),
        ];
        let tree = BucketTree::new(&buckets);
        let shown = |collapsed: &[i64]| {
            let (rows, visited) = tree.visible(&buckets, &collapsed.iter().copied().collect());
            assert_eq!(visited, rows.len());
            rows.into_iter()
                .map(|row| (row.id, row.depth, row.has_children, row.color))
                .collect::<Vec<_>>()
        };
        let plain = fallback_collection_color(2).to_string();
        assert_eq!(
            shown(&[]),
            [
                (2, 0, false, plain.clone()),
                (1, 0, true, "#445566".into()),
                (3, 1, true, "#112233".into()),
                // The top-level colour, not the nearest parent's.
                (4, 2, false, "#445566".into()),
            ]
        );
        assert_eq!(
            shown(&[1]),
            [(2, 0, false, plain), (1, 0, true, "#445566".into())]
        );
    }

    #[test]
    fn only_rows_out_of_order_need_to_move() {
        let moving = |order: &[usize]| {
            longest_increasing(order)
                .iter()
                .filter(|stays| !**stays)
                .count()
        };
        assert_eq!(moving(&[]), 0);
        assert_eq!(moving(&[0, 2, 5, 9]), 0);
        assert_eq!(moving(&[4, 0, 1, 2, 3]), 1, "first row moves to the end");
        assert_eq!(moving(&[1, 2, 3, 4, 0]), 1, "last row moves to the front");
        assert_eq!(moving(&[3, 2, 1, 0]), 3);
    }

    #[test]
    fn selecting_folder_with_children_does_not_toggle_collapse() {
        assert!(!folder_row_activation_toggles_collapse(true));
        assert!(!folder_row_activation_toggles_collapse(false));
    }

    #[test]
    fn disclosure_toggle_keeps_expand_and_collapse_icons() {
        assert_eq!(folder_disclosure_icon_name(true), "pan-end-symbolic");
        assert_eq!(folder_disclosure_icon_name(false), "pan-down-symbolic");
    }
}
