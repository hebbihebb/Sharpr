use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use gdk4::Paintable;
use glib::prelude::*;
use gtk4::gio;
use gtk4::prelude::*;
use gtk4::subclass::prelude::*;

use crate::model::library::{SortField, SortOrder};
use crate::model::ImageEntry;
use crate::thumbnails::worker::WorkerRequest;
use crate::ui::state::{resolve_targets, AppState, ViewScope};
use crate::ui::window::{SharprWindow, WorkPathKind};

type ImageSelectedCallback = Box<dyn Fn(u32) + 'static>;
type TrashRequestedCallback = Box<dyn Fn(Vec<PathBuf>) + 'static>;
type AddToCollectionRequestedCallback = Box<dyn Fn(Vec<PathBuf>) + 'static>;
type CopyRequestedCallback = Box<dyn Fn(CopyKind, Vec<PathBuf>) + 'static>;
type InfoRequestedCallback = Box<dyn Fn(PathBuf) + 'static>;

/// Copies offered on an image's right-click menu (decision D21).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyKind {
    /// Crop the clicked image.
    Crop,
    /// Crop the clicked image for a phone wallpaper (Galaxy S25, 19.5:9, D68).
    CropPhone,
    /// Export the clicked image, or the selection, in the chosen format (D47).
    Export,
}
type ActionSelectionChangedCallback = Box<dyn Fn(usize) + 'static>;
type RemoveFromCollectionRequestedCallback = Box<dyn Fn(Vec<PathBuf>) + 'static>;
type CopyToFolderRequestedCallback = Box<dyn Fn(Vec<PathBuf>) + 'static>;
type MoveToFolderRequestedCallback = Box<dyn Fn(Vec<PathBuf>) + 'static>;
type RenameRequestedCallback = Box<dyn Fn(PathBuf) + 'static>;
type DuplicateRequestedCallback = Box<dyn Fn(PathBuf) + 'static>;

type SortOrderChangedCallback = Box<dyn Fn(SortOrder) + 'static>;

pub(crate) struct MenuContext {
    pub(crate) clicked_path: PathBuf,
    pub(crate) action_paths: Vec<PathBuf>,
}

fn menu_item(label: &str, action: &str, accel: Option<&str>) -> gio::MenuItem {
    let item = gio::MenuItem::new(Some(label), Some(action));
    let icon = match action {
        "filmstrip.add-to-collection" | "filmstrip.add-last-bucket" => {
            Some("sharpr-add-bucket-symbolic")
        }
        "filmstrip.remove-from-collection" => Some("sharpr-bucket-symbolic"),
        "filmstrip.compare" => Some("sharpr-compare-symbolic"),
        "filmstrip.crop-copy" | "filmstrip.crop-phone" => Some("sharpr-crop-symbolic"),
        "filmstrip.export" => Some("sharpr-export-symbolic"),
        _ => None,
    };
    if let Some(icon) = icon {
        item.set_icon(&gio::ThemedIcon::new(icon));
    }

    if let Some(accel) = accel {
        item.set_attribute_value("accel", Some(&accel.to_variant()));
    }
    item
}

#[derive(Default)]
struct ImageMenu<'a> {
    count: usize,
    guide: bool,
    last_bucket: Option<&'a str>,
    remove_bucket: Option<&'a str>,
    /// At least one image can go into a workspace (Edit).
    send_to_work: bool,
    /// Every image is in a workspace already: the edit tools show (D66).
    in_workspace: bool,
    /// The label of the action that brings the image home, if it can.
    home: Option<&'a str>,
    assign_original: bool,
    return_original: bool,
    /// The bench to open and what it is called.
    open_workbench: Option<(i64, String)>,
    comfy_presets: Vec<(String, String, bool)>,
}

fn build_context_menu_model(context: ImageMenu<'_>) -> gio::Menu {
    let menu = gio::Menu::new();
    let n = context.count;
    let single = n == 1;
    let look = gio::Menu::new();
    // Everything that makes a new version of the image, in one place.
    let make = gio::Menu::new();
    let keep = gio::Menu::new();
    let work = gio::Menu::new();
    let file = gio::Menu::new();
    let remove = gio::Menu::new();
    let add = |section: &gio::Menu, label: &str, action: &str, accel: Option<&str>| {
        section.append_item(&menu_item(label, action, accel));
    };

    if single {
        add(&look, "Info", "filmstrip.info", Some("<Control>i"));
        if context.guide {
            add(&look, "16:9 Guide", "win.toggle-guide", Some("<Control>g"));
        }
        add(
            &look,
            "Copy Image",
            "filmstrip.copy-to-clipboard",
            Some("<Control>c"),
        );
        add(
            &look,
            "Open in Default Viewer",
            "filmstrip.open",
            Some("Return"),
        );
        add(&look, "Show in File Manager", "filmstrip.reveal", None);
        add(
            &look,
            "Show Similar",
            "filmstrip.show-similar",
            Some("<Control><Shift>s"),
        );
    } else {
        look.append_item(&menu_item(
            &format!("Compare {n}"),
            "filmstrip.compare",
            Some("<Control><Shift>c"),
        ));
        look.append_item(&menu_item(
            &format!("Put {n} on the Table"),
            "filmstrip.table",
            Some("<Alt>t"),
        ));
        look.append_item(&menu_item(
            &format!("Show Similar to {n} Images"),
            "filmstrip.show-similar",
            Some("<Control><Shift>s"),
        ));
    }
    // D66: outside a workspace, Edit and Export; inside, every tool flat.
    let entries = crate::ui::image_menu::edit_entries(
        n,
        context.in_workspace,
        context.send_to_work,
        &context.comfy_presets,
    );
    let presets = entries
        .iter()
        .filter(|entry| matches!(entry, crate::ui::image_menu::EditEntry::Preset { .. }))
        .count();
    let preset_section = gio::Menu::new();
    for entry in &entries {
        use crate::ui::image_menu::{accel, label, EditEntry};
        let text = label(entry, n);
        let item = match entry {
            EditEntry::Edit => menu_item(&text, "filmstrip.edit", accel(entry)),
            EditEntry::Bench => menu_item(&text, "filmstrip.send-to-work", accel(entry)),
            EditEntry::Crop => menu_item(&text, "filmstrip.crop-copy", accel(entry)),
            EditEntry::CropPhone => menu_item(&text, "filmstrip.crop-phone", accel(entry)),
            EditEntry::Duplicate => menu_item(&text, "filmstrip.duplicate", accel(entry)),
            EditEntry::Export => menu_item(&text, "filmstrip.export", accel(entry)),
            EditEntry::AsEditOf => menu_item(&text, "filmstrip.add-as-edit-of", None),
            EditEntry::AddEdit => menu_item(&text, "filmstrip.add-external-edit", None),
            EditEntry::Preset { id, .. } => {
                let item = gio::MenuItem::new(Some(&text), None);
                item.set_action_and_target_value(
                    Some("filmstrip.run-comfy-preset"),
                    Some(&id.to_variant()),
                );
                if presets > crate::ui::image_menu::FLAT_PRESETS {
                    preset_section.append_item(&item);
                    continue;
                }
                item
            }
        };
        make.append_item(&item);
    }
    add(
        &keep,
        "Add to Bucket…",
        "filmstrip.add-to-collection",
        Some("<Control>b"),
    );
    if let Some(name) = context.last_bucket {
        keep.append_item(&menu_item(
            &format!("Add to {name}"),
            "filmstrip.add-last-bucket",
            Some("<Control><Shift>b"),
        ));
    }
    if let Some(name) = context.remove_bucket {
        keep.append_item(&menu_item(
            &format!("Remove from {name}"),
            "filmstrip.remove-from-collection",
            None,
        ));
    }
    if let Some(label) = context.home {
        add(
            &work,
            label,
            "filmstrip.send-home",
            Some("<Control><Shift>p"),
        );
    }
    if context.assign_original {
        add(
            &work,
            "Assign to Original…",
            "filmstrip.assign-original",
            None,
        );
    }
    if context.return_original {
        add(
            &work,
            "Return Original & Discard Drafts",
            "filmstrip.return-original",
            None,
        );
    }
    if let Some((id, name)) = context.open_workbench {
        let item = menu_item(
            &format!("Open on {name} ↗"),
            "win.open-linked-workbench",
            Some("<Control><Shift>o"),
        );
        item.set_action_and_target_value(Some("win.open-linked-workbench"), Some(&id.to_variant()));
        work.append_item(&item);
    }
    let file_actions = gio::Menu::new();
    if single {
        add(&file, "Rename…", "filmstrip.rename", Some("F2"));
    }
    let copy = if single {
        "Copy to Folder…".into()
    } else {
        format!("Copy {n} to Folder…")
    };
    let move_to = if single {
        "Move to Folder…".into()
    } else {
        format!("Move {n} to Folder…")
    };
    add(
        &file_actions,
        "Copy Files",
        "filmstrip.copy-files",
        Some("<Control><Alt>c"),
    );
    add(
        &file_actions,
        "Cut Files",
        "filmstrip.cut-files",
        Some("<Control>x"),
    );
    add(
        &file_actions,
        "Paste Here",
        "filmstrip.paste-files",
        Some("<Control>v"),
    );
    add(&file_actions, &copy, "filmstrip.copy-to-folder", None);
    add(&file_actions, &move_to, "filmstrip.move-to-folder", None);
    file.append_submenu(Some("File Actions"), &file_actions);
    let trash = if single {
        "Move to Trash".into()
    } else {
        format!("Move {n} to Trash")
    };
    add(&remove, &trash, "filmstrip.trash", Some("Delete"));
    for (title, section) in [
        (None, look),
        (None, make),
        (Some("ComfyUI"), preset_section),
        (None, keep),
        (None, work),
        (None, file),
        (None, remove),
    ] {
        if section.n_items() != 0 {
            menu.append_section(title, &section);
        }
    }
    menu
}

const DEFAULT_ROW_HEIGHT: f64 = 190.0;
const BUFFER_ROWS: u32 = 48;
const EVICT_RADIUS_ROWS: u32 = 120;
const FALLBACK_VISIBLE_ROWS: u32 = 12;
const MAX_PRELOAD_ENQUEUE_PER_PASS: usize = 128;
const THUMBNAIL_RESCHEDULE_DEBOUNCE_MS: u64 = 30;
fn register_pill_color(color: &str) -> String {
    super::look::color_class(color, true)
}

mod imp {
    use super::*;
    use async_channel::Sender;

    pub struct FilmstripPane {
        pub toolbar_view: gtk4::Box,
        pub root_box: gtk4::Box,
        pub scroll: gtk4::ScrolledWindow,
        pub list_view: gtk4::ListView,
        pub content_stack: gtk4::Stack,
        /// What shows in place of rows: loading, empty, failed or not
        /// indexed, each worded for its scope (D58).
        pub empty_view: super::EmptyView,
        pub empty_state: RefCell<super::EmptyState>,
        /// Shared `GtkMultiSelection` from `AppState::selection` — the sole live
        /// Browse membership model.
        pub selection_model: RefCell<Option<gtk4::MultiSelection>>,
        /// Mirrors `AppState::selection.explicit` for synchronous `ListItem`
        /// `notify::selected` callbacks that fire while `AppState` is borrowed.
        pub explicit_visual: Cell<bool>,
        /// Suppresses treating model attach/detach `selection-changed` signals
        /// as external user rubberband edits.
        pub suppress_external_selection: Cell<bool>,
        /// Row hit when button 1 was pressed (used on below-threshold release).
        pub press_row: RefCell<Option<(u32, PathBuf)>>,
        pub image_selected_cb: RefCell<Option<ImageSelectedCallback>>,
        /// Above zero while rows are added or removed on purpose, so the
        /// selection moving with them is not announced as a new choice.
        pub quiet_selection: Cell<u32>,
        pub trash_requested_cb: RefCell<Option<TrashRequestedCallback>>,
        pub add_to_collection_requested_cb: RefCell<Option<AddToCollectionRequestedCallback>>,
        pub copy_requested_cb: RefCell<Option<CopyRequestedCallback>>,
        pub info_requested_cb: RefCell<Option<InfoRequestedCallback>>,
        pub action_selection_changed_cb: RefCell<Option<ActionSelectionChangedCallback>>,
        pub cut_paths: RefCell<std::collections::HashSet<PathBuf>>,
        pub remove_from_collection_requested_cb:
            RefCell<Option<RemoveFromCollectionRequestedCallback>>,
        pub copy_to_folder_requested_cb: RefCell<Option<CopyToFolderRequestedCallback>>,
        pub move_to_folder_requested_cb: RefCell<Option<MoveToFolderRequestedCallback>>,
        pub rename_requested_cb: RefCell<Option<RenameRequestedCallback>>,
        pub duplicate_requested_cb: RefCell<Option<DuplicateRequestedCallback>>,
        #[allow(private_interfaces)]
        pub menu_ctx: RefCell<Option<MenuContext>>,
        pub context_actions: gio::SimpleActionGroup,
        pub clipboard_decoder: RefCell<Option<crate::image_pipeline::clipboard::Decoder>>,
        pub sort_order_changed_cb: RefCell<Option<SortOrderChangedCallback>>,
        pub current_sort_order: Cell<SortOrder>,
        pub sort_btn: RefCell<Option<gtk4::MenuButton>>,
        pub header_bar: RefCell<Option<gtk4::HeaderBar>>,
        pub state: RefCell<Option<Rc<RefCell<AppState>>>>,
        pub visible_thumbnail_tx: RefCell<Option<Sender<WorkerRequest>>>,
        pub preload_thumbnail_tx: RefCell<Option<Sender<WorkerRequest>>>,
        pub thumbnail_gen: RefCell<Option<Arc<std::sync::atomic::AtomicU64>>>,
        pub preload_gen: RefCell<Option<Arc<std::sync::atomic::AtomicU64>>>,
        pub pending_thumbnails: RefCell<Option<Arc<Mutex<std::collections::HashSet<PathBuf>>>>>,
        pub visible_pending_thumbnails:
            RefCell<Option<Arc<Mutex<std::collections::HashSet<PathBuf>>>>>,
        pub pending_notify_count: std::sync::atomic::AtomicU32,
        pub refresh_schedule_pending: Cell<bool>,
        /// The focus was let go of before rows went; it returns on idle.
        pub focus_return_pending: Cell<bool>,
        /// The active library's buckets, for badge colours.
        pub bucket_collections: RefCell<Vec<crate::library_index::Collection>>,
        /// Badge colour per path, built off the GTK thread from bucket
        /// membership so binding a row needs no database query.
        pub path_colors: RefCell<Option<HashMap<PathBuf, String>>>,
        pub path_colors_generation: Cell<u64>,
        /// Whole-library search: how each shown image relates to Work.
        pub search_cues: RefCell<HashMap<PathBuf, crate::model::browse::Cue>>,
        /// Edit Bench: per-original version badge (`Original`, `Crop`,
        /// `Upscale · from Crop`, `External`, …).
        pub bench_cues: RefCell<HashMap<PathBuf, crate::model::browse::Cue>>,
        /// Edit Bench subfolder filter strip (hidden outside Edit Bench).
        pub bench_bar: gtk4::Box,
        pub bench_chips_box: gtk4::Box,
        pub bench_scroll: gtk4::ScrolledWindow,
        pub cached_index: RefCell<Option<Arc<crate::library_index::LibraryIndex>>>,
        pub last_scroll_value: Cell<f64>,
        pub last_buffer_scan_time: Cell<Option<std::time::Instant>>,
        pub action_group: RefCell<Option<gio::SimpleActionGroup>>,
        pub(crate) selection_strip: RefCell<Option<super::SelectionStrip>>,
    }

    impl Default for FilmstripPane {
        fn default() -> Self {
            let list_view =
                gtk4::ListView::new(None::<gtk4::SelectionModel>, None::<gtk4::ListItemFactory>);
            list_view.set_orientation(gtk4::Orientation::Vertical);
            list_view.add_css_class("navigation-sidebar");
            // Ctrl+A / unselect-all / select-item belong to Sharpr's single
            // Browse selection owner so GtkListItemWidget cannot collapse
            // multi-selection on drag press or bypass explicit-intent tracking.
            list_view.action_set_enabled("list.select-all", false);
            list_view.action_set_enabled("list.unselect-all", false);
            list_view.action_set_enabled("list.select-item", false);

            Self {
                toolbar_view: gtk4::Box::new(gtk4::Orientation::Vertical, 0),
                root_box: gtk4::Box::new(gtk4::Orientation::Vertical, 0),
                scroll: gtk4::ScrolledWindow::new(),
                list_view,
                content_stack: gtk4::Stack::new(),
                empty_view: super::EmptyView::new(),
                empty_state: RefCell::new(super::EmptyState::Empty {
                    title: "No images".into(),
                    detail: None,
                }),
                selection_model: RefCell::new(None),
                explicit_visual: Cell::new(false),
                suppress_external_selection: Cell::new(false),
                press_row: RefCell::new(None),
                image_selected_cb: RefCell::new(None),
                quiet_selection: Cell::new(0),
                trash_requested_cb: RefCell::new(None),
                add_to_collection_requested_cb: RefCell::new(None),
                copy_requested_cb: RefCell::new(None),
                info_requested_cb: RefCell::new(None),
                action_selection_changed_cb: RefCell::new(None),
                cut_paths: Default::default(),
                remove_from_collection_requested_cb: RefCell::new(None),
                copy_to_folder_requested_cb: RefCell::new(None),
                move_to_folder_requested_cb: RefCell::new(None),
                rename_requested_cb: RefCell::new(None),
                duplicate_requested_cb: RefCell::new(None),
                menu_ctx: RefCell::new(None),
                context_actions: gio::SimpleActionGroup::new(),
                clipboard_decoder: RefCell::new(None),
                sort_order_changed_cb: RefCell::new(None),
                current_sort_order: Cell::new(SortOrder::default()),
                sort_btn: RefCell::new(None),
                header_bar: RefCell::new(None),
                state: RefCell::new(None),
                visible_thumbnail_tx: RefCell::new(None),
                preload_thumbnail_tx: RefCell::new(None),
                thumbnail_gen: RefCell::new(None),
                preload_gen: RefCell::new(None),
                pending_thumbnails: RefCell::new(None),
                visible_pending_thumbnails: RefCell::new(None),
                pending_notify_count: std::sync::atomic::AtomicU32::new(0),
                refresh_schedule_pending: Cell::new(false),
                focus_return_pending: Cell::new(false),
                bucket_collections: RefCell::new(Vec::new()),
                path_colors: RefCell::new(None),
                path_colors_generation: Cell::new(0),
                search_cues: Default::default(),
                bench_cues: Default::default(),
                bench_bar: {
                    let bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
                    bar.set_widget_name("edit-bench-bar");
                    bar.add_css_class("sharpr-bench-bar");
                    bar.set_visible(false);
                    bar
                },
                bench_chips_box: gtk4::Box::new(gtk4::Orientation::Horizontal, 4),
                bench_scroll: gtk4::ScrolledWindow::new(),
                cached_index: RefCell::new(None),
                last_scroll_value: Cell::new(0.0),
                last_buffer_scan_time: Cell::new(None),
                action_group: RefCell::new(None),
                selection_strip: RefCell::new(None),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for FilmstripPane {
        const NAME: &'static str = "SharprFilmstripPane";
        type Type = super::FilmstripPane;
        type ParentType = gtk4::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_layout_manager_type::<gtk4::BinLayout>();
        }
    }

    impl ObjectImpl for FilmstripPane {
        fn dispose(&self) {
            self.clipboard_decoder.borrow_mut().take();
            self.toolbar_view.unparent();
        }
    }

    impl WidgetImpl for FilmstripPane {}
}

glib::wrapper! {
    pub struct FilmstripPane(ObjectSubclass<imp::FilmstripPane>)
        @extends gtk4::Widget,
                 @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget;
}

impl FilmstripPane {
    pub fn new(state: Rc<RefCell<AppState>>) -> Self {
        let widget: Self = glib::Object::new();
        // Connect `items-changed` BEFORE attaching the store to `MultiSelection`
        // so `let_go_of_focus_for_row_changes` runs while removed rows still exist.
        let (store, selection_model) = {
            let st = state.borrow();
            (st.library.store.clone(), st.selection.model.clone())
        };
        let weak = widget.downgrade();
        store.connect_items_changed(move |_, _, removed, _| {
            if removed > 0 {
                if let Some(filmstrip) = weak.upgrade() {
                    filmstrip.let_go_of_focus_for_row_changes();
                }
            }
        });
        widget.imp().suppress_external_selection.set(true);
        state.borrow().selection.attach_store(&store);
        *widget.imp().selection_model.borrow_mut() = Some(selection_model.clone());
        widget.imp().list_view.set_model(Some(&selection_model));
        widget.imp().suppress_external_selection.set(false);
        *widget.imp().state.borrow_mut() = Some(state);
        widget.build_ui();
        let weak = widget.downgrade();
        selection_model.connect_selection_changed(move |_, _, _| {
            let Some(filmstrip) = weak.upgrade() else {
                return;
            };
            if filmstrip.imp().suppress_external_selection.get() {
                return;
            }
            // When selection changes outside an active AppState mutable borrow
            // (e.g. native GTK rubberband drag in the gutter or empty space),
            // mark explicit intent and refresh visible marks + strip count.
            let external = filmstrip
                .imp()
                .state
                .borrow()
                .as_ref()
                .and_then(|s| s.try_borrow_mut().ok())
                .map(|mut st| {
                    if st.library.image_count() > 0 {
                        st.selection.explicit = true;
                        true
                    } else {
                        false
                    }
                });
            if let Some(became_explicit) = external {
                if became_explicit {
                    filmstrip.imp().explicit_visual.set(true);
                    sync_visible_selection_classes(
                        filmstrip.imp().list_view.upcast_ref::<gtk4::Widget>(),
                        true,
                    );
                }
                filmstrip.notify_selection_feedback();
            }
        });
        widget
    }

    /// Rows are about to be removed or replaced. If one of them holds the
    /// keyboard focus, GTK would move the focus on after the next frame as
    /// Tab does, from the top of the window: into the sidebar's folder list,
    /// whose first row it selects, which opens that folder in place of a
    /// bucket or search. So let go of the focus first, and hand it back to
    /// the selected image once the list has settled.
    fn let_go_of_focus_for_row_changes(&self) {
        let imp = self.imp();
        let Some(root) = self.root() else { return };
        let in_list = root.focus().is_some_and(|focus| {
            focus == *imp.list_view.upcast_ref::<gtk4::Widget>()
                || focus.is_ancestor(&imp.list_view)
        });
        if !in_list {
            return;
        }
        root.set_focus(None::<&gtk4::Widget>);
        if imp.focus_return_pending.replace(true) {
            return;
        }
        let weak = self.downgrade();
        glib::idle_add_local_once(move || {
            let Some(filmstrip) = weak.upgrade() else {
                return;
            };
            let imp = filmstrip.imp();
            imp.focus_return_pending.set(false);
            // Something else took the focus meanwhile (a click, a dialog).
            if filmstrip.root().is_none_or(|root| root.focus().is_some()) {
                return;
            }
            let selected = imp
                .state
                .borrow()
                .as_ref()
                .and_then(|s| s.try_borrow().ok())
                .and_then(|s| {
                    s.selection
                        .focus_index(&s.library)
                        .or_else(|| s.selection.preview_index(&s.library))
                });
            let Some(selected) = selected else {
                return;
            };
            if !imp.list_view.is_mapped() {
                return;
            }
            imp.list_view
                .scroll_to(selected, gtk4::ListScrollFlags::FOCUS, None);
            if filmstrip.root().is_some_and(|root| root.focus().is_none()) {
                imp.list_view.grab_focus();
            }
        });
    }

    /// Gives the keyboard focus to the image list.
    pub fn take_focus(&self) {
        self.imp().list_view.grab_focus();
    }

    fn build_ui(&self) {
        let imp = self.imp();

        let header = gtk4::HeaderBar::new();
        header.set_show_title_buttons(false);

        let sort_btn = gtk4::MenuButton::new();
        sort_btn.set_icon_name("pan-down-symbolic");
        sort_btn.set_tooltip_text(Some("Sort and filter"));
        header.pack_end(&sort_btn);
        *imp.sort_btn.borrow_mut() = Some(sort_btn.clone());
        *imp.header_bar.borrow_mut() = Some(header.clone());
        imp.toolbar_view.append(&header);
        // Under the filmstrip, never under the viewer, so the canvas keeps
        // its size when a selection starts (D58).
        let strip = SelectionStrip::new(self);
        *imp.selection_strip.borrow_mut() = Some(strip);

        let group = gio::SimpleActionGroup::new();

        // Sort Field Action
        let widget_weak = self.downgrade();
        let sort_field = gio::SimpleAction::new_stateful(
            "sort-field",
            Some(glib::VariantTy::new("s").unwrap()),
            &"date".to_variant(),
        );
        let sort_group = group.downgrade();
        sort_field.connect_activate(move |action, param| {
            if let Some(field_str) = param.and_then(|p| p.get::<String>()) {
                action.set_state(param.expect("Action should have a parameter"));
                if let Some(f) = widget_weak.upgrade() {
                    let field = match field_str.as_str() {
                        "name" => SortField::Name,
                        "date" => SortField::DateModified,
                        "type" => SortField::FileType,
                        "aspect" => SortField::Aspect,
                        "widescreen" => SortField::WideScreen,
                        "detail" => SortField::RealDetail,
                        "distinct" => SortField::Distinct,
                        "least-alike" => SortField::LeastAlike,
                        "brightness" => SortField::Brightness,
                        _ => SortField::Name,
                    };
                    let sort_order = SortOrder::from_parts(
                        field,
                        if matches!(
                            field,
                            SortField::WideScreen
                                | SortField::RealDetail
                                | SortField::Distinct
                                | SortField::LeastAlike
                                | SortField::Brightness
                        ) {
                            false
                        } else {
                            f.imp().current_sort_order.get().descending()
                        },
                    );
                    f.imp().current_sort_order.set(sort_order);
                    if let Some(group) = sort_group.upgrade() {
                        if let Some(direction) = group.lookup_action("sort-direction") {
                            if let Ok(direction) = direction.downcast::<gio::SimpleAction>() {
                                direction.set_state(&sort_order.descending().to_variant());
                            }
                        }
                    }
                    if let Some(cb) = f.imp().sort_order_changed_cb.borrow().as_ref() {
                        cb(sort_order);
                    }
                }
            }
        });
        group.add_action(&sort_field);

        // Sort Direction Action
        let widget_weak = self.downgrade();
        let sort_direction = gio::SimpleAction::new_stateful(
            "sort-direction",
            Some(glib::VariantTy::new("b").unwrap()),
            &true.to_variant(),
        );
        sort_direction.connect_activate(move |action, param| {
            if let Some(descending) = param.and_then(|p| p.get::<bool>()) {
                action.set_state(param.expect("Action should have a parameter"));
                if let Some(f) = widget_weak.upgrade() {
                    let sort_order =
                        SortOrder::from_parts(f.imp().current_sort_order.get().field(), descending);
                    f.imp().current_sort_order.set(sort_order);
                    if let Some(cb) = f.imp().sort_order_changed_cb.borrow().as_ref() {
                        cb(sort_order);
                    }
                }
            }
        });
        group.add_action(&sort_direction);

        self.insert_action_group("filmstrip-sort", Some(&group));
        *imp.action_group.borrow_mut() = Some(group);

        let menu = gio::Menu::new();
        let sort_section = gio::Menu::new();
        sort_section.append_item(&gio::MenuItem::new(
            Some("Name"),
            Some("filmstrip-sort.sort-field::name"),
        ));
        sort_section.append_item(&gio::MenuItem::new(
            Some("Date Modified"),
            Some("filmstrip-sort.sort-field::date"),
        ));
        sort_section.append_item(&gio::MenuItem::new(
            Some("Type"),
            Some("filmstrip-sort.sort-field::type"),
        ));
        sort_section.append(
            Some("Aspect Ratio"),
            Some("filmstrip-sort.sort-field::aspect"),
        );
        sort_section.append(
            Some("Closest to 16:9"),
            Some("filmstrip-sort.sort-field::widescreen"),
        );
        sort_section.append(
            Some("Real Detail"),
            Some("filmstrip-sort.sort-field::detail"),
        );
        sort_section.append(
            Some("Distinct First"),
            Some("filmstrip-sort.sort-field::distinct"),
        );
        sort_section.append(
            Some("Least Alike"),
            Some("filmstrip-sort.sort-field::least-alike"),
        );
        sort_section.append(
            Some("Brightness"),
            Some("filmstrip-sort.sort-field::brightness"),
        );
        menu.append_section(Some("Sort By"), &sort_section);

        let direction_section = gio::Menu::new();
        for (label, descending) in [("Ascending", false), ("Descending", true)] {
            let item = gio::MenuItem::new(Some(label), None);
            item.set_action_and_target_value(
                Some("filmstrip-sort.sort-direction"),
                Some(&descending.to_variant()),
            );
            direction_section.append_item(&item);
        }
        menu.append_section(None, &direction_section);

        sort_btn.set_menu_model(Some(&menu));
        if let Some(popover) = sort_btn.popover() {
            popover.set_has_arrow(false);
        }

        let factory = gtk4::SignalListItemFactory::new();

        let widget_weak_setup = self.downgrade();
        let widget_weak_bind = self.downgrade();
        factory.connect_setup(move |_, obj| {
            let list_item = obj
                .downcast_ref::<gtk4::ListItem>()
                .expect("factory object must be ListItem");

            let row_box = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
            row_box.set_margin_top(4);
            row_box.set_margin_bottom(4);
            row_box.set_margin_start(10);
            row_box.set_margin_end(6);

            let preview_cursor = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
            preview_cursor.set_width_request(3);
            preview_cursor.set_vexpand(true);
            preview_cursor.set_can_target(false);
            preview_cursor.add_css_class("sharpr-preview-cursor");

            let item_box = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
            item_box.set_hexpand(true);

            let overlay = gtk4::Overlay::new();
            let picture = gtk4::Picture::new();
            crate::ui::look::thumbnail_feedback(&picture);
            picture.set_content_fit(gtk4::ContentFit::Cover);
            picture.set_size_request(-1, 160);

            let index_label = gtk4::Label::new(None);
            index_label.set_halign(gtk4::Align::Start);
            index_label.set_valign(gtk4::Align::End);
            index_label.set_xalign(0.0);
            index_label.set_margin_start(5);
            index_label.set_margin_bottom(5);
            index_label.add_css_class("filmstrip-index-label");

            let badge = gtk4::DrawingArea::new();
            badge.set_content_width(12);
            badge.set_content_height(12);
            badge.set_halign(gtk4::Align::Start);
            badge.set_valign(gtk4::Align::End);
            badge.set_margin_start(5);
            badge.set_margin_bottom(5);
            badge.set_visible(false);

            // Search's quiet note on how the image relates to Work (D55). It
            // lies over the picture, so rows keep their height.
            let cue = gtk4::Label::new(None);
            cue.set_widget_name("search-cue");
            cue.set_halign(gtk4::Align::Start);
            cue.set_valign(gtk4::Align::Start);
            cue.set_margin_start(5);
            cue.set_margin_top(5);
            cue.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            cue.set_max_width_chars(20);
            cue.add_css_class("filmstrip-search-cue");
            cue.set_visible(false);

            overlay.set_child(Some(&picture));
            overlay.add_overlay(&index_label);
            overlay.add_overlay(&badge);
            overlay.add_overlay(&cue);

            let filename_label = gtk4::Label::new(None);
            filename_label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
            filename_label.set_max_width_chars(18);
            filename_label.add_css_class("caption");

            // Append content children before parenting the popover — in GTK4,
            // set_parent() inserts at the front of the child list so doing it
            // first would make the popover the first_child(), breaking traversal.
            item_box.append(&overlay);
            item_box.append(&filename_label);
            row_box.append(&preview_cursor);
            row_box.append(&item_box);

            // Context menu: a GtkPopoverMenu whose model is swapped before each popup.
            // Actions are dispatched through the pane-level "filmstrip" action group
            // (registered on FilmstripPane in setup_context_menu_actions, which walks
            // the widget hierarchy and finds it from the popover's parent chain).
            let popover = gtk4::PopoverMenu::from_model(None::<&gio::Menu>);
            popover.set_has_arrow(false);
            popover.set_autohide(true);
            popover.set_position(gtk4::PositionType::Bottom);
            popover.set_parent(&item_box);
            {
                let weak = widget_weak_setup.clone();
                popover.connect_closed(move |popover| {
                    if let Some(win) = weak
                        .upgrade()
                        .and_then(|strip| strip.root())
                        .and_downcast::<SharprWindow>()
                    {
                        win.restore_browse_focus_after_popover(popover.upcast_ref());
                    }
                });
            }
            // Shift+F10 finds a row's menu through this (decision D21).
            unsafe {
                item_box.set_data("fs-popover", popover.clone());
            }

            // Store widget refs by key so bind/unbind don't rely on child ordering.
            unsafe {
                list_item.set_data("fs-picture", picture.clone());
                list_item.set_data("fs-index-label", index_label.clone());
                list_item.set_data("fs-badge", badge.clone());
                list_item.set_data("fs-cue", cue.clone());
                list_item.set_data("fs-filename-label", filename_label.clone());
                list_item.set_data("fs-item-box", item_box.clone());
                list_item.set_data("fs-row-box", row_box.clone());
                item_box.set_data("fs-list-item", list_item.downgrade());
            }

            // Bind row appearance directly to GtkListItem::selected (same bit as
            // GtkMultiSelection and AT-SPI selected state).
            let item_box_weak = item_box.downgrade();
            let widget_weak_sel = widget_weak_setup.clone();
            list_item.connect_selected_notify(move |li| {
                let (Some(ib), Some(widget)) = (item_box_weak.upgrade(), widget_weak_sel.upgrade())
                else {
                    return;
                };
                if widget.imp().explicit_visual.get() && li.is_selected() {
                    ib.add_css_class("multi-selected");
                } else {
                    ib.remove_css_class("multi-selected");
                }
            });

            let gesture_right = gtk4::GestureClick::new();
            gesture_right.set_button(3);
            item_box.add_controller(gesture_right.clone());

            // Always offer COPY to peers. Only a local Cut may move a source.
            let drag_source = gtk4::DragSource::new();
            drag_source.set_actions(gdk4::DragAction::COPY);
            item_box.add_controller(drag_source.clone());

            let list_item_weak = list_item.downgrade();
            let widget_weak_drag = widget_weak_setup.clone();
            let count = Rc::new(Cell::new(0));
            let count_for_icon = count.clone();
            drag_source.connect_drag_begin(move |_, drag| {
                let n = count_for_icon.get();
                let label =
                    gtk4::Label::new(Some(&format!("{n} image{}", if n == 1 { "" } else { "s" })));
                label.set_widget_name(&label.text());
                label.add_css_class("transfer-label");
                gtk4::DragIcon::for_drag(drag).set_child(Some(&label));
            });
            drag_source.connect_prepare(move |_, _, _| {
                let list_item = list_item_weak.upgrade()?;
                let dragged_path = list_item_path(&list_item)?;
                let widget = widget_weak_drag.upgrade()?;
                let paths = widget.resolve_targets(Some(&dragged_path));
                count.set(paths.len());
                super::window::transfer::provider(&paths)
            });

            // Double-click is handled by ListView::activate at the pane level.

            // Right-click: capture context on the pane then swap the menu model and popup.
            let widget_weak_gesture = widget_weak_setup.clone();
            let list_item_weak = list_item.downgrade();
            let popover_weak = popover.downgrade();
            gesture_right.connect_released(move |_, _, _, _| {
                let Some(list_item) = list_item_weak.upgrade() else {
                    return;
                };
                if list_item.item().is_none() {
                    return;
                }
                let (Some(widget), Some(popover)) =
                    (widget_weak_gesture.upgrade(), popover_weak.upgrade())
                else {
                    return;
                };
                if let Some(clicked_path) = list_item_path(&list_item) {
                    widget.open_context_menu(&popover, clicked_path, true, false);
                }
            });

            list_item.set_child(Some(&row_box));
        });

        factory.connect_bind(move |_, obj| {
            let list_item = obj
                .downcast_ref::<gtk4::ListItem>()
                .expect("factory object must be ListItem");

            let entry: ImageEntry = match list_item.item().and_downcast::<ImageEntry>() {
                Some(entry) => entry,
                None => return,
            };
            let (picture, index_label, badge, filename_label, item_box, row_box) = unsafe {
                let picture = list_item
                    .data::<gtk4::Picture>("fs-picture")
                    .map(|p| p.as_ref().clone());
                let index_label = list_item
                    .data::<gtk4::Label>("fs-index-label")
                    .map(|p| p.as_ref().clone());
                let badge = list_item
                    .data::<gtk4::DrawingArea>("fs-badge")
                    .map(|p| p.as_ref().clone());
                let filename_label = list_item
                    .data::<gtk4::Label>("fs-filename-label")
                    .map(|p| p.as_ref().clone());
                let item_box = list_item
                    .data::<gtk4::Box>("fs-item-box")
                    .map(|p| p.as_ref().clone());
                let row_box = list_item
                    .data::<gtk4::Box>("fs-row-box")
                    .map(|p| p.as_ref().clone());
                match (picture, index_label, badge, filename_label) {
                    (Some(p), Some(i), Some(b), Some(f)) => (p, i, b, f, item_box, row_box),
                    _ => return,
                }
            };

            // Restore explicit mark from GtkListItem::selected (exact same bit as
            // GtkMultiSelection and AT-SPI) and preview cursor from preview_path.
            let (explicit, is_preview) = widget_weak_bind
                .upgrade()
                .map(|w| {
                    let explicit = w
                        .imp()
                        .state
                        .borrow()
                        .as_ref()
                        .and_then(|s| s.try_borrow().ok())
                        .map_or_else(|| w.imp().explicit_visual.get(), |s| s.selection.explicit);
                    let preview = w
                        .imp()
                        .state
                        .borrow()
                        .as_ref()
                        .and_then(|s| s.try_borrow().ok())
                        .is_some_and(|s| {
                            let path = entry.path();
                            s.selection
                                .preview_index(&s.library)
                                .and_then(|idx| s.library.entry_at(idx))
                                .is_some_and(|e| e.path() == path)
                        });
                    (explicit, preview)
                })
                .unwrap_or((false, false));
            let is_marked = explicit && list_item.is_selected();
            if let Some(ib) = item_box.as_ref() {
                unsafe {
                    ib.set_data("fs-path", entry.path());
                }
                if widget_weak_bind
                    .upgrade()
                    .is_some_and(|strip| strip.imp().cut_paths.borrow().contains(&entry.path()))
                {
                    ib.add_css_class("transfer-cut");
                } else {
                    ib.remove_css_class("transfer-cut");
                }
                if is_marked {
                    ib.add_css_class("multi-selected");
                } else {
                    ib.remove_css_class("multi-selected");
                }
            }
            if let Some(rb) = row_box.as_ref() {
                if is_preview {
                    rb.add_css_class("sharpr-preview-row");
                } else {
                    rb.remove_css_class("sharpr-preview-row");
                }
            }

            let cue = unsafe {
                list_item
                    .data::<gtk4::Label>("fs-cue")
                    .map(|label| label.as_ref().clone())
            };
            if let (Some(label), Some(widget)) = (cue, widget_weak_bind.upgrade()) {
                let search = widget.imp().search_cues.borrow();
                if let Some(c) = search.get(&entry.path()) {
                    show_cue(&label, Some(c));
                } else {
                    show_cue(&label, widget.imp().bench_cues.borrow().get(&entry.path()));
                }
            }

            filename_label.set_text(&entry.filename());
            index_label.set_text(&(list_item.position() + 1).to_string());

            // Always hide the separate badge dot; collection color lives in the pill instead.
            badge.set_visible(false);

            // Binding never queries the database: until the worker's colour
            // map arrives, rows show no colour, and its arrival recolours them.
            let badge_color = widget_weak_bind.upgrade().and_then(|w| {
                w.imp()
                    .path_colors
                    .borrow()
                    .as_ref()
                    .and_then(|colors| colors.get(&entry.path()).cloned())
            });
            apply_pill_color(&index_label, badge_color.as_deref());

            match entry.thumbnail() {
                Some(ref texture) => picture.set_paintable(Some(texture.upcast_ref::<Paintable>())),
                None => picture.set_paintable(None::<&Paintable>),
            }

            let picture_weak = picture.downgrade();
            let entry_clone = entry.clone();
            let handler_id = entry.connect_notify_local(Some("thumbnail"), move |_, _| {
                if let Some(picture) = picture_weak.upgrade() {
                    match entry_clone.thumbnail() {
                        Some(ref texture) => {
                            picture.set_paintable(Some(texture.upcast_ref::<Paintable>()))
                        }
                        None => picture.set_paintable(None::<&Paintable>),
                    }
                }
            });

            unsafe {
                list_item.set_data("thumbnail-notify-id", handler_id);
            }
        });

        factory.connect_unbind(|_, obj| {
            let list_item = obj
                .downcast_ref::<gtk4::ListItem>()
                .expect("factory object must be ListItem");
            if let Some(entry) = list_item.item().and_downcast::<ImageEntry>() {
                let handler_id =
                    unsafe { list_item.steal_data::<glib::SignalHandlerId>("thumbnail-notify-id") };
                if let Some(handler_id) = handler_id {
                    entry.disconnect(handler_id);
                }
            }
            unsafe {
                if let Some(picture) = list_item
                    .data::<gtk4::Picture>("fs-picture")
                    .map(|p| p.as_ref().clone())
                {
                    picture.set_paintable(None::<&Paintable>);
                }
                if let Some(label) = list_item
                    .data::<gtk4::Label>("fs-index-label")
                    .map(|p| p.as_ref().clone())
                {
                    label.set_text("");
                }
                if let Some(badge) = list_item
                    .data::<gtk4::DrawingArea>("fs-badge")
                    .map(|p| p.as_ref().clone())
                {
                    badge.set_visible(false);
                }
                if let Some(label) = list_item
                    .data::<gtk4::Label>("fs-filename-label")
                    .map(|p| p.as_ref().clone())
                {
                    label.set_text("");
                }
                if let Some(label) = list_item
                    .data::<gtk4::Label>("fs-cue")
                    .map(|p| p.as_ref().clone())
                {
                    show_cue(&label, None);
                }
                if let Some(ib) = list_item
                    .data::<gtk4::Box>("fs-item-box")
                    .map(|p| p.as_ref().clone())
                {
                    ib.remove_css_class("multi-selected");
                    let _ = ib.steal_data::<PathBuf>("fs-path");
                }
                if let Some(rb) = list_item
                    .data::<gtk4::Box>("fs-row-box")
                    .map(|p| p.as_ref().clone())
                {
                    rb.remove_css_class("sharpr-preview-row");
                }
            }
        });

        imp.list_view.set_factory(Some(&factory));
        // ListView::activate fires on double-click or Enter — use it for open-in-viewer.
        imp.list_view.set_single_click_activate(false);
        // Stock rubberband starts in the leading/trailing gutter or empty area
        // below rows; DragSource on item_box claims drags started on a row.
        imp.list_view.set_enable_rubberband(true);
        let rubberband_drag: Option<gtk4::GestureDrag> = {
            let controllers = imp.list_view.observe_controllers();
            (0..controllers.n_items())
                .filter_map(|i| controllers.item(i))
                .find_map(|obj| obj.downcast::<gtk4::GestureDrag>().ok())
        };

        // Single button-1 click owner on the list view (Capture phase, never
        // claiming on press so child DragSource and stock rubberband can win
        // drags without collapsing multi-selection early).
        let click_owner = gtk4::GestureClick::new();
        click_owner.set_button(1);
        click_owner.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let weak_press = self.downgrade();
        let rb_press = rubberband_drag.clone();
        click_owner.connect_pressed(move |_, _, x, y| {
            let Some(widget) = weak_press.upgrade() else {
                return;
            };
            let hit = widget.row_at_point(x, y);
            let hit_item = hit.as_ref().is_some_and(|(_, _, on_item)| *on_item);
            // Gate stock rubberband off for presses starting on a thumbnail
            // card so DragSource transfers never draw a competing marquee box.
            if let Some(rb) = &rb_press {
                rb.set_propagation_phase(if hit_item {
                    gtk4::PropagationPhase::None
                } else {
                    gtk4::PropagationPhase::Bubble
                });
            }
            *widget.imp().press_row.borrow_mut() = hit.map(|(idx, path, _)| (idx, path));
        });
        let weak_release = self.downgrade();
        let rb_release = rubberband_drag.clone();
        click_owner.connect_released(move |gesture, n_press, x, y| {
            let Some(widget) = weak_release.upgrade() else {
                return;
            };
            if let Some(rb) = &rb_release {
                rb.set_propagation_phase(gtk4::PropagationPhase::Bubble);
            }
            let pressed = widget.imp().press_row.borrow_mut().take();
            let modifiers = gesture.current_event_state();
            let ctrl = modifiers.contains(gdk4::ModifierType::CONTROL_MASK);
            let shift = modifiers.contains(gdk4::ModifierType::SHIFT_MASK);
            if n_press > 1 && !ctrl && !shift {
                return;
            }
            let target = widget
                .row_at_point(x, y)
                .map(|(idx, path, _)| (idx, path))
                .or(pressed);
            if let Some((idx, path)) = target {
                widget.apply_pointer_click(idx, &path, modifiers);
                if ctrl || shift {
                    gesture.set_state(gtk4::EventSequenceState::Claimed);
                }
            } else if !ctrl && !shift {
                let was_explicit = widget
                    .imp()
                    .state
                    .borrow()
                    .as_ref()
                    .is_some_and(|s| s.borrow().selection.explicit);
                if was_explicit {
                    widget.clear_explicit_selection();
                }
            }
        });
        let weak_cancel = self.downgrade();
        let rb_cancel = rubberband_drag;
        click_owner.connect_cancel(move |_, _| {
            if let Some(rb) = &rb_cancel {
                rb.set_propagation_phase(gtk4::PropagationPhase::Bubble);
            }
            if let Some(widget) = weak_cancel.upgrade() {
                *widget.imp().press_row.borrow_mut() = None;
            }
        });
        imp.list_view.add_controller(click_owner);

        // Single keyboard owner for Browse list navigation and selection
        // (Plain arrows, Shift+arrows, Ctrl+arrows, Ctrl+Shift+arrows, Ctrl+Space).
        let key_owner = gtk4::EventControllerKey::new();
        key_owner.set_name(Some("sharpr-filmstrip-selection"));
        key_owner.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let weak_key = self.downgrade();
        key_owner.connect_key_pressed(move |_, key, _, modifiers| {
            weak_key
                .upgrade()
                .map_or(glib::Propagation::Proceed, |widget| {
                    widget.handle_selection_key(key, modifiers)
                })
        });
        imp.list_view.add_controller(key_owner);

        imp.scroll
            .set_policy(gtk4::PolicyType::Never, gtk4::PolicyType::Automatic);
        imp.scroll.set_vexpand(true);
        imp.scroll.set_hexpand(true);
        imp.scroll.set_overlay_scrolling(false);
        let fast_scroll = imp.scroll.vscrollbar();
        fast_scroll.add_css_class("sharpr-fast-scroll");
        fast_scroll.set_tooltip_text(Some("Drag to jump through the images"));
        fast_scroll.update_property(&[gtk4::accessible::Property::Label("Browse images")]);
        imp.scroll.set_child(Some(&imp.list_view));

        imp.content_stack.add_named(&imp.scroll, Some("list"));
        imp.content_stack
            .add_named(&imp.empty_view.root, Some("empty"));
        imp.empty_view.show(&imp.empty_state.borrow());

        // One line of chips that the wheel moves sideways, with + in reach.
        let bench_scroll = &imp.bench_scroll;
        bench_scroll.set_policy(gtk4::PolicyType::External, gtk4::PolicyType::Never);
        bench_scroll.set_hexpand(true);
        bench_scroll.set_child(Some(&imp.bench_chips_box));
        let wheel = gtk4::EventControllerScroll::new(
            gtk4::EventControllerScrollFlags::BOTH_AXES
                | gtk4::EventControllerScrollFlags::DISCRETE,
        );
        wheel.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let along = bench_scroll.hadjustment();
        wheel.connect_scroll(move |_, dx, dy| {
            along.set_value(along.value() + (dx + dy) * 48.0);
            glib::Propagation::Stop
        });
        bench_scroll.add_controller(wheel);
        imp.bench_bar.append(bench_scroll);

        imp.root_box.set_vexpand(true);
        imp.root_box.append(&imp.bench_bar);
        imp.root_box.append(&imp.content_stack);
        imp.toolbar_view.append(&imp.root_box);
        if let Some(strip) = imp.selection_strip.borrow().as_ref() {
            imp.toolbar_view.append(&strip.root);
        }
        imp.toolbar_view.set_parent(self);

        // Leading- + trailing-edge throttle for scroll-driven scheduling:
        // fire immediately on the first scroll event so scrollbar jumps have
        // zero artificial debounce wait, then coalesce rapid follow-up events
        // over a 24 ms window and fire once more on the trailing edge.
        let scroll_cooldown = std::rc::Rc::new(std::cell::Cell::new(false));
        let scroll_dirty = std::rc::Rc::new(std::cell::Cell::new(false));
        let widget_weak = self.downgrade();
        imp.scroll.vadjustment().connect_value_changed(move |_| {
            if !scroll_cooldown.get() {
                scroll_cooldown.set(true);
                scroll_dirty.set(false);
                if let Some(widget) = widget_weak.upgrade() {
                    widget.schedule_visible_thumbnails();
                }
                let cooldown_c = scroll_cooldown.clone();
                let dirty_c = scroll_dirty.clone();
                let widget_weak_c = widget_weak.clone();
                glib::timeout_add_local(std::time::Duration::from_millis(24), move || {
                    cooldown_c.set(false);
                    if dirty_c.replace(false) {
                        if let Some(widget) = widget_weak_c.upgrade() {
                            widget.schedule_visible_thumbnails();
                        }
                    }
                    glib::ControlFlow::Break
                });
            } else {
                scroll_dirty.set(true);
            }
        });

        let widget_weak = self.downgrade();
        self.connect_map(move |_| {
            if let Some(widget) = widget_weak.upgrade() {
                widget.schedule_visible_thumbnails();
            }
        });

        self.setup_context_menu_actions();
    }

    fn setup_context_menu_actions(&self) {
        let group = self.imp().context_actions.clone();

        let open = gio::SimpleAction::new("open", None);
        {
            let w = self.downgrade();
            open.connect_activate(move |_, _| {
                let Some(widget) = w.upgrade() else { return };
                let path = widget
                    .imp()
                    .menu_ctx
                    .borrow()
                    .as_ref()
                    .map(|c| c.clicked_path.clone());
                if let Some(p) = path {
                    widget.open_in_default_viewer(&p);
                }
            });
        }
        group.add_action(&open);

        let reveal = gio::SimpleAction::new("reveal", None);
        {
            let w = self.downgrade();
            reveal.connect_activate(move |_, _| {
                let Some(widget) = w.upgrade() else { return };
                let path = widget
                    .imp()
                    .menu_ctx
                    .borrow()
                    .as_ref()
                    .map(|c| c.clicked_path.clone());
                if let Some(p) = path {
                    reveal_in_file_manager(&p);
                }
            });
        }
        group.add_action(&reveal);

        let copy_clipboard = gio::SimpleAction::new("copy-to-clipboard", None);
        {
            let w = self.downgrade();
            copy_clipboard.connect_activate(move |_, _| {
                let Some(widget) = w.upgrade() else { return };
                let path = widget
                    .imp()
                    .menu_ctx
                    .borrow()
                    .as_ref()
                    .map(|c| c.clicked_path.clone());
                if let Some(p) = path {
                    widget.copy_image_to_clipboard(&p);
                }
            });
        }
        group.add_action(&copy_clipboard);

        let add_collection = gio::SimpleAction::new("add-to-collection", None);
        {
            let w = self.downgrade();
            add_collection.connect_activate(move |_, _| {
                let Some(widget) = w.upgrade() else { return };
                let paths = widget
                    .imp()
                    .menu_ctx
                    .borrow()
                    .as_ref()
                    .map(|c| c.action_paths.clone());
                if let Some(paths) = paths {
                    widget.emit_add_to_collection_requested(paths);
                }
            });
        }
        group.add_action(&add_collection);

        let info = gio::SimpleAction::new("info", None);
        {
            let w = self.downgrade();
            info.connect_activate(move |_, _| {
                let Some(widget) = w.upgrade() else { return };
                let path = widget
                    .imp()
                    .menu_ctx
                    .borrow()
                    .as_ref()
                    .map(|c| c.clicked_path.clone());
                if let Some(path) = path {
                    if let Some(cb) = widget.imp().info_requested_cb.borrow().as_ref() {
                        cb(path);
                    }
                }
            });
        }
        group.add_action(&info);

        // Show Similar runs as a search, which the window owns.
        let show_similar = gio::SimpleAction::new("show-similar", None);
        {
            let w = self.downgrade();
            show_similar.connect_activate(move |_, _| {
                let Some(widget) = w.upgrade() else { return };
                let paths = widget
                    .imp()
                    .menu_ctx
                    .borrow()
                    .as_ref()
                    .map(|c| c.action_paths.clone())
                    .unwrap_or_default();
                if paths.len() >= 2 {
                    if let Some(win) = widget.root().and_downcast::<SharprWindow>() {
                        let label = format!("{} images", paths.len());
                        win.show_similar_many(paths, label, true, false);
                    }
                } else if let Some(path) = paths.first() {
                    let s = path.to_string_lossy().into_owned();
                    let _ = widget.activate_action("win.show-similar", Some(&s.to_variant()));
                }
            });
        }
        group.add_action(&show_similar);

        for name in ["compare", "table"] {
            let action = gio::SimpleAction::new(name, None);
            let weak = self.downgrade();
            action.connect_activate(move |_, _| {
                let Some(strip) = weak.upgrade() else { return };
                let Some(win) = strip.root().and_downcast::<SharprWindow>() else {
                    return;
                };
                if !win.browse_live() {
                    return;
                }
                let paths = strip
                    .imp()
                    .menu_ctx
                    .borrow()
                    .as_ref()
                    .map(|context| context.action_paths.clone())
                    .unwrap_or_default();
                if paths.len() >= 2 {
                    if name == "compare" {
                        win.enter_compare_mode(paths);
                    } else {
                        win.enter_table_with_targets(paths);
                    }
                }
            });
            group.add_action(&action);
        }

        let edit = gio::SimpleAction::new("edit", None);
        let weak = self.downgrade();
        edit.connect_activate(move |_, _| {
            let Some(strip) = weak.upgrade() else { return };
            let path = strip
                .imp()
                .menu_ctx
                .borrow()
                .as_ref()
                .map(|context| context.clicked_path.clone());
            let window = strip.root().and_downcast::<SharprWindow>();
            if let (Some(window), Some(path)) = (window, path) {
                window.edit_picture(path, None);
            }
        });
        group.add_action(&edit);

        for (name, kind) in [
            ("crop-copy", CopyKind::Crop),
            ("crop-phone", CopyKind::CropPhone),
            ("export", CopyKind::Export),
        ] {
            let action = gio::SimpleAction::new(name, None);
            let w = self.downgrade();
            action.connect_activate(move |_, _| {
                let Some(widget) = w.upgrade() else { return };
                let paths = widget.imp().menu_ctx.borrow().as_ref().map(|c| match kind {
                    CopyKind::Crop | CopyKind::CropPhone => vec![c.clicked_path.clone()],
                    CopyKind::Export => c.action_paths.clone(),
                });
                if let Some(paths) = paths {
                    if let Some(cb) = widget.imp().copy_requested_cb.borrow().as_ref() {
                        cb(kind, paths);
                    }
                }
            });
            group.add_action(&action);
        }

        let remove_collection = gio::SimpleAction::new("remove-from-collection", None);
        {
            let w = self.downgrade();
            remove_collection.connect_activate(move |_, _| {
                let Some(widget) = w.upgrade() else { return };
                let paths = widget
                    .imp()
                    .menu_ctx
                    .borrow()
                    .as_ref()
                    .map(|c| c.action_paths.clone());
                if let Some(paths) = paths {
                    widget.emit_remove_from_collection_requested(paths);
                }
            });
        }
        group.add_action(&remove_collection);

        for (name, cut) in [
            ("copy-files", false),
            ("cut-files", true),
            ("paste-files", false),
        ] {
            let action = gio::SimpleAction::new(name, None);
            let weak = self.downgrade();
            action.connect_activate(move |_, _| {
                let Some(strip) = weak.upgrade() else { return };
                let Some(win) = strip.root().and_downcast::<super::window::SharprWindow>() else {
                    return;
                };
                if name == "paste-files" {
                    win.paste_files();
                } else if let Some(ctx) = strip.imp().menu_ctx.borrow().as_ref() {
                    win.copy_files(ctx.action_paths.clone(), cut);
                }
            });
            group.add_action(&action);
        }

        let copy_folder = gio::SimpleAction::new("copy-to-folder", None);
        {
            let w = self.downgrade();
            copy_folder.connect_activate(move |_, _| {
                let Some(widget) = w.upgrade() else { return };
                let paths = widget
                    .imp()
                    .menu_ctx
                    .borrow()
                    .as_ref()
                    .map(|c| c.action_paths.clone());
                if let Some(paths) = paths {
                    widget.emit_copy_to_folder_requested(paths);
                }
            });
        }
        group.add_action(&copy_folder);

        let move_folder = gio::SimpleAction::new("move-to-folder", None);
        {
            let w = self.downgrade();
            move_folder.connect_activate(move |_, _| {
                let Some(widget) = w.upgrade() else { return };
                let paths = widget
                    .imp()
                    .menu_ctx
                    .borrow()
                    .as_ref()
                    .map(|c| c.action_paths.clone());
                if let Some(paths) = paths {
                    widget.emit_move_to_folder_requested(paths);
                }
            });
        }
        group.add_action(&move_folder);

        let send = gio::SimpleAction::new("send-to-work", None);
        let weak = self.downgrade();
        send.connect_activate(move |_, _| {
            let Some(strip) = weak.upgrade() else { return };
            let Some(window) = strip.root().and_downcast::<super::window::SharprWindow>() else {
                return;
            };
            let paths = strip
                .imp()
                .menu_ctx
                .borrow()
                .as_ref()
                .map(|context| context.action_paths.clone())
                .unwrap_or_default();
            window.request_send_paths(paths);
        });
        group.add_action(&send);

        let send_home = gio::SimpleAction::new("send-home", None);
        let weak = self.downgrade();
        send_home.connect_activate(move |_, _| {
            let Some(strip) = weak.upgrade() else { return };
            let Some(window) = strip.root().and_downcast::<super::window::SharprWindow>() else {
                return;
            };
            let paths = strip
                .imp()
                .menu_ctx
                .borrow()
                .as_ref()
                .map(|context| context.action_paths.clone())
                .unwrap_or_default();
            window.request_send_home_paths(paths);
        });
        group.add_action(&send_home);

        let assign_original = gio::SimpleAction::new("assign-original", None);
        let weak = self.downgrade();
        assign_original.connect_activate(move |_, _| {
            let Some(strip) = weak.upgrade() else { return };
            let Some(window) = strip.root().and_downcast::<super::window::SharprWindow>() else {
                return;
            };
            let path = strip
                .imp()
                .menu_ctx
                .borrow()
                .as_ref()
                .map(|context| context.clicked_path.clone());
            if let Some(path) = path {
                window.present_assign_original_sheet(path);
            }
        });
        group.add_action(&assign_original);

        for (name, run) in [
            (
                "add-as-edit-of",
                SharprWindow::add_as_edit_of as fn(&SharprWindow, PathBuf),
            ),
            ("add-external-edit", SharprWindow::add_external_edit),
        ] {
            let action = gio::SimpleAction::new(name, None);
            let weak = self.downgrade();
            action.connect_activate(move |_, _| {
                let Some(strip) = weak.upgrade() else { return };
                let Some(window) = strip.root().and_downcast::<SharprWindow>() else {
                    return;
                };
                let path = strip
                    .imp()
                    .menu_ctx
                    .borrow()
                    .as_ref()
                    .map(|context| context.clicked_path.clone());
                if let Some(path) = path {
                    run(&window, path);
                }
            });
            group.add_action(&action);
        }

        let return_original = gio::SimpleAction::new("return-original", None);
        let weak = self.downgrade();
        return_original.connect_activate(move |_, _| {
            let Some(strip) = weak.upgrade() else { return };
            let Some(window) = strip.root().and_downcast::<super::window::SharprWindow>() else {
                return;
            };
            let path = strip
                .imp()
                .menu_ctx
                .borrow()
                .as_ref()
                .map(|context| context.clicked_path.clone());
            if let Some(path) = path {
                window.request_return_original_for_path(path);
            }
        });
        group.add_action(&return_original);

        let run_comfy =
            gio::SimpleAction::new("run-comfy-preset", Some(&String::static_variant_type()));
        let weak = self.downgrade();
        run_comfy.connect_activate(move |_, param| {
            let Some(strip) = weak.upgrade() else { return };
            let Some(window) = strip.root().and_downcast::<super::window::SharprWindow>() else {
                return;
            };
            let Some(preset_id) = param.and_then(|v| v.get::<String>()) else {
                return;
            };
            let path = strip
                .imp()
                .menu_ctx
                .borrow()
                .as_ref()
                .map(|context| context.clicked_path.clone());
            if let Some(path) = path {
                window.request_run_comfy_preset(&preset_id, vec![path]);
            }
        });
        group.add_action(&run_comfy);

        let rename = gio::SimpleAction::new("rename", None);
        {
            let w = self.downgrade();
            rename.connect_activate(move |_, _| {
                let Some(widget) = w.upgrade() else { return };
                let path = widget
                    .imp()
                    .menu_ctx
                    .borrow()
                    .as_ref()
                    .map(|c| c.clicked_path.clone());
                if let Some(p) = path {
                    widget.emit_rename_requested(p);
                }
            });
        }
        group.add_action(&rename);

        let duplicate = gio::SimpleAction::new("duplicate", None);
        {
            let w = self.downgrade();
            duplicate.connect_activate(move |_, _| {
                let Some(widget) = w.upgrade() else { return };
                let path = widget
                    .imp()
                    .menu_ctx
                    .borrow()
                    .as_ref()
                    .map(|c| c.clicked_path.clone());
                if let Some(p) = path {
                    widget.emit_duplicate_requested(p);
                }
            });
        }
        group.add_action(&duplicate);

        let repeat = gio::SimpleAction::new("add-last-bucket", None);
        let weak = self.downgrade();
        repeat.connect_activate(move |_, _| {
            let Some(strip) = weak.upgrade() else { return };
            let paths = strip
                .imp()
                .menu_ctx
                .borrow()
                .as_ref()
                .map(|c| c.action_paths.clone())
                .unwrap_or_default();
            if let Some(window) = strip
                .root()
                .and_downcast::<crate::ui::window::SharprWindow>()
            {
                window.add_to_last_bucket(paths);
            }
        });
        group.add_action(&repeat);
        let trash = gio::SimpleAction::new("trash", None);
        {
            let w = self.downgrade();
            trash.connect_activate(move |_, _| {
                let Some(widget) = w.upgrade() else { return };
                let paths = widget
                    .imp()
                    .menu_ctx
                    .borrow()
                    .as_ref()
                    .map(|c| c.action_paths.clone());
                if let Some(paths) = paths {
                    widget.emit_trash_requested(paths);
                }
            });
        }
        group.add_action(&trash);

        self.insert_action_group("filmstrip", Some(&group));
    }

    /// What the filmstrip says while it has no rows, so loading, a failed
    /// read and an empty search never read like an empty folder.
    pub fn set_empty_state(&self, state: EmptyState) {
        let imp = self.imp();
        if *imp.empty_state.borrow() == state {
            return;
        }
        imp.empty_view.show(&state);
        imp.empty_state.replace(state);
    }

    #[cfg_attr(not(test), allow(dead_code))] // The GTK tests read it.
    pub fn empty_state(&self) -> EmptyState {
        self.imp().empty_state.borrow().clone()
    }

    /// Whether the empty state is on screen instead of rows.
    #[cfg_attr(not(test), allow(dead_code))] // The GTK tests read it.
    pub fn shows_empty_state(&self) -> bool {
        self.imp().content_stack.visible_child_name().as_deref() == Some("empty")
    }

    pub fn refresh(&self) {
        let imp = self.imp();
        let state_rc = match imp.state.borrow().as_ref() {
            Some(rc) => rc.clone(),
            None => return,
        };
        let store = state_rc.borrow().library.store.clone();
        // Avoid detaching and reattaching the same ListStore, which forces GTK
        // ListView to destroy and rebuild every row widget on every folder switch.
        let same_model = imp
            .selection_model
            .borrow()
            .as_ref()
            .and_then(|m| m.model())
            .is_some_and(|m| m.as_ptr() == store.upcast_ref::<gio::ListModel>().as_ptr());
        if !same_model {
            self.let_go_of_focus_for_row_changes();
            imp.suppress_external_selection.set(true);
            state_rc.borrow().selection.attach_store(&store);
            imp.suppress_external_selection.set(false);
        }

        if store.n_items() == 0 {
            imp.content_stack.set_visible_child_name("empty");
        } else {
            imp.content_stack.set_visible_child_name("list");
            let target = {
                let mut st = state_rc.borrow_mut();
                let target = st.selection.preview_index(&st.library).unwrap_or(0);
                imp.explicit_visual.set(st.selection.explicit);
                let AppState {
                    ref mut library,
                    ref mut selection,
                    ..
                } = *st;
                selection.set_preview_index(library, Some(target));
                target
            };
            if imp.quiet_selection.get() == 0 {
                self.emit_image_selected(target);
            } else {
                self.sync_preview_visuals();
            }
        }
        self.refresh_multi_selection_visuals();

        self.schedule_visible_thumbnails();
        if imp.refresh_schedule_pending.replace(true) {
            return;
        }
        let widget = self.downgrade();
        glib::timeout_add_local(
            std::time::Duration::from_millis(THUMBNAIL_RESCHEDULE_DEBOUNCE_MS),
            move || {
                let Some(filmstrip) = widget.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                let page_size = filmstrip.imp().scroll.vadjustment().page_size();
                filmstrip.schedule_visible_thumbnails();
                if page_size > 0.0 {
                    filmstrip.imp().refresh_schedule_pending.set(false);
                    glib::ControlFlow::Break
                } else {
                    glib::ControlFlow::Continue
                }
            },
        );
    }

    pub fn scroll_position(&self) -> f64 {
        self.imp().scroll.vadjustment().value()
    }

    pub fn restore_scroll_position(&self, position: f64) {
        let weak = self.downgrade();
        gtk4::glib::idle_add_local_once(move || {
            if let Some(filmstrip) = weak.upgrade() {
                filmstrip.imp().scroll.vadjustment().set_value(position);
            }
        });
    }

    pub fn refresh_virtual(&self) {
        self.refresh();
    }

    /// The cues rows show as they are bound; set before the results are.
    pub(crate) fn search_workbench_link(&self, path: &Path) -> Option<i64> {
        self.imp()
            .search_cues
            .borrow()
            .get(path)
            .and_then(|cue| cue.linked_workbench)
    }

    pub fn set_search_cues(&self, cues: HashMap<PathBuf, crate::model::browse::Cue>) {
        *self.imp().search_cues.borrow_mut() = cues;
    }

    pub fn set_bench_cues(&self, cues: HashMap<PathBuf, crate::model::browse::Cue>) {
        *self.imp().bench_cues.borrow_mut() = cues;
    }

    pub fn clear_bench_ui(&self) {
        self.imp().bench_cues.borrow_mut().clear();
        let chips = &self.imp().bench_chips_box;
        while let Some(child) = chips.first_child() {
            chips.remove(&child);
        }
        self.imp().bench_bar.set_visible(false);
    }

    pub fn set_bench_subfolders(
        &self,
        subfolders: &[String],
        active: Option<&str>,
        on_select: impl Fn(Option<String>) + 'static,
        on_add: impl Fn() + 'static,
    ) {
        let imp = self.imp();
        let chips = &imp.bench_chips_box;
        let mark = |chip: &gtk4::Button, is_active: bool| {
            if is_active {
                chip.add_css_class("active");
            } else {
                chip.remove_css_class("active");
            }
            chip.update_state(&[gtk4::accessible::State::Pressed(if is_active {
                gtk4::AccessibleTristate::True
            } else {
                gtk4::AccessibleTristate::False
            })]);
        };
        let names = || std::iter::once("All").chain(subfolders.iter().map(String::as_str));
        let active_name = active.unwrap_or("All");
        // Choosing a chip only moves the mark: the chip keeps the focus.
        let shown: Vec<gtk4::Button> = if imp.bench_bar.is_visible() {
            std::iter::successors(chips.first_child(), |chip| chip.next_sibling())
                .filter_map(|chip| chip.downcast::<gtk4::Button>().ok())
                .filter(|chip| chip.label().is_some())
                .collect()
        } else {
            Vec::new()
        };
        if !shown.is_empty() && shown.iter().filter_map(|chip| chip.label()).eq(names()) {
            for chip in &shown {
                mark(chip, chip.label().as_deref() == Some(active_name));
            }
            self.reveal_active_chip();
            return;
        }
        while let Some(child) = chips.first_child() {
            chips.remove(&child);
        }
        let on_select = Rc::new(on_select);
        let make_chip = |label: &str, value: Option<String>, is_active: bool| {
            let btn = gtk4::Button::with_label(label);
            btn.add_css_class("flat");
            btn.add_css_class("sharpr-bench-chip");
            if label.chars().count() > 16 {
                if let Some(text) = btn.child().and_downcast::<gtk4::Label>() {
                    text.set_ellipsize(gtk4::pango::EllipsizeMode::End);
                    text.set_max_width_chars(16);
                }
                btn.set_tooltip_text(Some(label));
            }
            mark(&btn, is_active);
            let cb = on_select.clone();
            btn.connect_clicked(move |_| cb(value.clone()));
            btn
        };
        chips.append(&make_chip("All", None, active.is_none()));
        for name in subfolders {
            chips.append(&make_chip(
                name,
                Some(name.clone()),
                active.is_some_and(|a| a == name),
            ));
        }
        let add_btn = gtk4::Button::from_icon_name("list-add-symbolic");
        add_btn.add_css_class("flat");
        add_btn.add_css_class("sharpr-bench-chip");
        add_btn.set_tooltip_text(Some("Add Subfolder…"));
        add_btn.update_property(&[gtk4::accessible::Property::Label("Add Subfolder")]);
        add_btn.connect_clicked(move |_| on_add());
        if let Some(old) = imp.bench_bar.last_child().and_downcast::<gtk4::Button>() {
            imp.bench_bar.remove(&old);
        }
        imp.bench_bar.append(&add_btn);
        imp.bench_bar.set_visible(true);
        self.reveal_active_chip();
    }

    /// Scrolls the chip that is on into sight, once it has its place.
    fn reveal_active_chip(&self) {
        let weak = self.downgrade();
        glib::idle_add_local_once(move || {
            let Some(strip) = weak.upgrade() else { return };
            let imp = strip.imp();
            let chips = &imp.bench_chips_box;
            let on = std::iter::successors(chips.first_child(), |chip| chip.next_sibling())
                .find(|chip| chip.has_css_class("active"));
            if let Some(place) = on.and_then(|chip| chip.compute_bounds(chips)) {
                let (left, width) = (f64::from(place.x()), f64::from(place.width()));
                imp.bench_scroll
                    .hadjustment()
                    .clamp_page(left, left + width);
            }
        });
    }

    /// Runs `change`, which adds rows to the store, without announcing the
    /// selection's new position: it is the same image, so the viewer must not
    /// reload it. Unlike `refresh`, it keeps the selection and the scroll
    /// position, and leaves the thumbnail scheduler alone.
    pub fn with_quiet_selection<R>(&self, change: impl FnOnce() -> R) -> R {
        let quiet = &self.imp().quiet_selection;
        quiet.set(quiet.get() + 1);
        let result = change();
        quiet.set(quiet.get() - 1);
        result
    }

    /// Call after rows were added to the store: shows the list in place of
    /// the empty state, and asks the scheduler, as it stands, for any new
    /// row in view.
    pub fn rows_added(&self) {
        let imp = self.imp();
        if imp.content_stack.visible_child_name().as_deref() == Some("empty") {
            imp.content_stack.set_visible_child_name("list");
        }
        self.schedule_visible_thumbnails();
    }

    pub fn clear_model(&self) {
        self.let_go_of_focus_for_row_changes();
        self.imp().suppress_external_selection.set(true);
        if let Some(model) = self.imp().selection_model.borrow().as_ref() {
            model.set_model(None::<&gio::ListStore>);
        }
        self.imp().suppress_external_selection.set(false);
    }

    pub fn refresh_collection_colors(&self, collections: &[crate::library_index::Collection]) {
        *self.imp().bucket_collections.borrow_mut() = collections.to_vec();
        self.rebuild_path_colors();
        self.imp().list_view.queue_draw();
    }

    pub fn set_library_index(&self, index: Arc<crate::library_index::LibraryIndex>) {
        *self.imp().cached_index.borrow_mut() = Some(index);
        self.rebuild_path_colors();
    }

    /// Rebuilds the path → badge colour map on a worker from bucket
    /// membership (`buckets::path_colors`). Stale builds are dropped by
    /// generation.
    pub fn rebuild_path_colors(&self) {
        let Some(index) = self.imp().cached_index.borrow().clone() else {
            return;
        };
        let collections = self.imp().bucket_collections.borrow().clone();
        let generation = self.imp().path_colors_generation.get().wrapping_add(1);
        self.imp().path_colors_generation.set(generation);
        let (tx, rx) = async_channel::bounded(1);
        std::thread::spawn(
            move || match crate::buckets::path_colors(&index, &collections) {
                Ok(colors) => {
                    let _ = tx.send_blocking(colors);
                }
                Err(error) => crate::bench_warn!(
                    "filmstrip.path_colors.fail",
                    serde_json::json!({"error": error})
                ),
            },
        );
        let weak = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let Ok(colors) = rx.recv().await else { return };
            let Some(filmstrip) = weak.upgrade() else {
                return;
            };
            if filmstrip.imp().path_colors_generation.get() == generation {
                sync_visible_pill_colors(filmstrip.imp().list_view.upcast_ref(), &colors);
                *filmstrip.imp().path_colors.borrow_mut() = Some(colors);
            }
        });
    }

    pub fn set_thumbnail_sender(
        &self,
        visible_tx: async_channel::Sender<WorkerRequest>,
        preload_tx: async_channel::Sender<WorkerRequest>,
        gen: Arc<std::sync::atomic::AtomicU64>,
        preload_gen: Arc<std::sync::atomic::AtomicU64>,
        pending_set: Arc<Mutex<std::collections::HashSet<PathBuf>>>,
        visible_pending_set: Arc<Mutex<std::collections::HashSet<PathBuf>>>,
    ) {
        *self.imp().visible_thumbnail_tx.borrow_mut() = Some(visible_tx);
        *self.imp().preload_thumbnail_tx.borrow_mut() = Some(preload_tx);
        *self.imp().thumbnail_gen.borrow_mut() = Some(gen);
        *self.imp().preload_gen.borrow_mut() = Some(preload_gen);
        *self.imp().pending_thumbnails.borrow_mut() = Some(pending_set);
        *self.imp().visible_pending_thumbnails.borrow_mut() = Some(visible_pending_set);
        self.schedule_visible_thumbnails();
    }

    pub fn mark_thumbnail_ready(&self, path: &Path) {
        let imp = self.imp();
        if let Some(pending) = imp.pending_thumbnails.borrow().as_ref() {
            if let Ok(mut pending) = pending.lock() {
                pending.remove(path);
            }
        }
        if let Some(vp) = imp.visible_pending_thumbnails.borrow().as_ref() {
            if let Ok(mut vp) = vp.lock() {
                vp.remove(path);
            }
        }

        // Throttle UI updates: increment counter and only spawn the idle
        // task if it's the first pending notification. A short debounce keeps
        // large thumbnail batches from rescheduling the filmstrip on every
        // single completion.
        if imp.pending_notify_count.fetch_add(1, Ordering::Relaxed) == 0 {
            let widget_weak = self.downgrade();
            glib::timeout_add_local(
                std::time::Duration::from_millis(THUMBNAIL_RESCHEDULE_DEBOUNCE_MS),
                move || {
                    if let Some(widget) = widget_weak.upgrade() {
                        widget
                            .imp()
                            .pending_notify_count
                            .store(0, Ordering::Relaxed);
                        widget.schedule_visible_thumbnails();
                    }
                    glib::ControlFlow::Break
                },
            );
        }
    }

    /// Exact filmstrip row height derived from the scrolled adjustment's actual
    /// content height when laid out, falling back to `DEFAULT_ROW_HEIGHT` (190 px).
    pub(crate) fn effective_row_height(&self, image_count: u32) -> f64 {
        let upper = self.imp().scroll.vadjustment().upper();
        if image_count > 0 && upper > 0.0 {
            let h = upper / f64::from(image_count);
            if (120.0..=300.0).contains(&h) {
                return h;
            }
        }
        DEFAULT_ROW_HEIGHT
    }

    pub fn schedule_visible_thumbnails(&self) {
        let imp = self.imp();
        let Some(visible_tx) = imp.visible_thumbnail_tx.borrow().as_ref().cloned() else {
            return;
        };
        let Some(preload_tx) = imp.preload_thumbnail_tx.borrow().as_ref().cloned() else {
            return;
        };
        let Some(pending_set) = imp.pending_thumbnails.borrow().as_ref().cloned() else {
            return;
        };
        let Some(visible_pending_set) = imp.visible_pending_thumbnails.borrow().as_ref().cloned()
        else {
            return;
        };
        let gen = imp
            .thumbnail_gen
            .borrow()
            .as_ref()
            .map_or(0, |a| a.load(Ordering::Relaxed));
        let Some(preload_gen_arc) = imp.preload_gen.borrow().as_ref().cloned() else {
            return;
        };
        let Some(state_rc) = imp.state.borrow().as_ref().cloned() else {
            return;
        };

        let image_count = state_rc.borrow().library.image_count();
        let adjustment = imp.scroll.vadjustment();
        let scroll_value = adjustment.value().max(0.0);
        let page_size = adjustment.page_size();
        let row_height = self.effective_row_height(image_count);
        let layout_ready = page_size > 0.0;

        let visible_start = (scroll_value / row_height).floor().max(0.0) as u32;
        // Include any partly-visible bottom row (+1 safety margin) so the last
        // partial row on screen never waits in the preload queue.
        let visible_end = if layout_ready {
            (((scroll_value + page_size) / row_height).ceil().max(0.0) as u32).saturating_add(1)
        } else {
            FALLBACK_VISIBLE_ROWS
        };

        // Throttling: only scan the buffer if the scroll has moved significantly
        // or enough time has passed. We ALWAYS scan the visible range.
        let scroll_delta = (scroll_value - imp.last_scroll_value.get()).abs();
        let time_since_buffer_scan = imp
            .last_buffer_scan_time
            .get()
            .map_or(std::time::Duration::MAX, |t| t.elapsed());

        let jumped_far = layout_ready && scroll_delta > page_size.max(row_height * 4.0);
        if jumped_far {
            // Drop stale preload work queued for the previous viewport so
            // preload workers immediately pivot to the new neighborhood.
            preload_gen_arc.fetch_add(1, Ordering::Relaxed);
            if let Ok(mut pending) = pending_set.lock() {
                pending.clear();
            }
        }
        let preload_gen = preload_gen_arc.load(Ordering::Relaxed);

        let should_scan_buffer = layout_ready
            && (scroll_delta > row_height
                || time_since_buffer_scan > std::time::Duration::from_millis(500));

        if should_scan_buffer {
            imp.last_scroll_value.set(scroll_value);
            imp.last_buffer_scan_time
                .set(Some(std::time::Instant::now()));
        }

        let mut visible_range_start = visible_start;
        let mut visible_capped_end = visible_end.min(image_count);

        if !layout_ready || visible_capped_end <= visible_range_start {
            visible_range_start = 0;
            visible_capped_end = FALLBACK_VISIBLE_ROWS.min(image_count);
        }

        let preload_range_start = visible_range_start.saturating_sub(BUFFER_ROWS);
        let preload_range_end = visible_capped_end
            .saturating_add(BUFFER_ROWS)
            .min(image_count);

        // Evict RGBA textures far outside the viewport so large folders and
        // whole-library search views stay within a bounded memory window.
        if should_scan_buffer && image_count > EVICT_RADIUS_ROWS * 2 {
            let keep_start = visible_range_start.saturating_sub(EVICT_RADIUS_ROWS);
            let keep_end = visible_capped_end
                .saturating_add(EVICT_RADIUS_ROWS)
                .min(image_count);
            if let Ok(mut state) = state_rc.try_borrow_mut() {
                state.library.evict_thumbnails_outside(keep_start, keep_end);
            }
        }

        let mut visible_worker_paths: Vec<PathBuf> = Vec::new();
        let mut preload_worker_paths: Vec<PathBuf> = Vec::new();
        let active_cache_len;

        {
            let state = state_rc.borrow();
            active_cache_len = state.library.thumbnail_cache_stats().0;

            // 1. Always collect visible paths first.
            for index in visible_range_start..visible_capped_end {
                let Some(entry) = state.library.entry_at(index) else {
                    continue;
                };
                if entry.thumbnail().is_none() && !entry.thumbnail_failed() {
                    if let Some(cached) = state.library.cached_thumbnail(&entry.path()) {
                        entry.set_thumbnail(Some(cached));
                    } else {
                        visible_worker_paths.push(entry.path());
                    }
                }
            }

            // 2. Collect bounded neighborhood buffer paths outward from the
            //    viewport (never flooding RAM with thousands of off-screen rows).
            if should_scan_buffer {
                let max_dist = BUFFER_ROWS;
                for dist in 0..max_dist {
                    if preload_worker_paths.len() >= MAX_PRELOAD_ENQUEUE_PER_PASS {
                        break;
                    }
                    let below = visible_capped_end.saturating_add(dist);
                    if below < preload_range_end {
                        if let Some(entry) = state.library.entry_at(below) {
                            if entry.thumbnail().is_none() && !entry.thumbnail_failed() {
                                if let Some(cached) = state.library.cached_thumbnail(&entry.path())
                                {
                                    entry.set_thumbnail(Some(cached));
                                } else {
                                    preload_worker_paths.push(entry.path());
                                }
                            }
                        }
                    }
                    if dist < visible_range_start {
                        let above = visible_range_start - 1 - dist;
                        if above >= preload_range_start {
                            if let Some(entry) = state.library.entry_at(above) {
                                if entry.thumbnail().is_none() && !entry.thumbnail_failed() {
                                    if let Some(cached) =
                                        state.library.cached_thumbnail(&entry.path())
                                    {
                                        entry.set_thumbnail(Some(cached));
                                    } else {
                                        preload_worker_paths.push(entry.path());
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        let visible_candidates = visible_worker_paths.len();
        let preload_candidates = preload_worker_paths.len();
        let mut visible_enqueued = 0usize;
        let mut preload_enqueued = 0usize;
        let mut visible_full = false;

        // Visible rows use their own dedup set so they ALWAYS promote into the
        // high-priority visible queue even if already sitting in preload.
        if visible_candidates > 0 {
            if let Ok(mut vp) = visible_pending_set.lock() {
                for path in visible_worker_paths {
                    if vp.insert(path.clone()) {
                        if visible_tx
                            .try_send(WorkerRequest::Thumbnail {
                                path: path.clone(),
                                gen,
                            })
                            .is_err()
                        {
                            vp.remove(&path);
                            visible_full = true;
                        } else {
                            visible_enqueued += 1;
                        }
                    }
                }
            }
        }

        if preload_candidates > 0 {
            if let Ok(mut pending) = pending_set.lock() {
                let vp_guard = visible_pending_set.lock().ok();
                for path in preload_worker_paths
                    .into_iter()
                    .take(MAX_PRELOAD_ENQUEUE_PER_PASS)
                {
                    if vp_guard.as_ref().is_some_and(|vp| vp.contains(&path)) {
                        continue;
                    }
                    if pending.insert(path.clone()) {
                        if preload_tx
                            .try_send(WorkerRequest::Preload {
                                path: path.clone(),
                                gen,
                                preload_gen,
                            })
                            .is_err()
                        {
                            pending.remove(&path);
                            break; // Preload can break, it's low priority.
                        } else {
                            preload_enqueued += 1;
                        }
                    }
                }
            }
        }

        // If we failed to enqueue any visible thumbnails because the channel was full,
        // we MUST schedule a retry, otherwise we might deadlock if no more events happen.
        if visible_candidates > visible_enqueued && visible_full {
            let widget_weak = self.downgrade();
            glib::timeout_add_local(std::time::Duration::from_millis(100), move || {
                if let Some(filmstrip) = widget_weak.upgrade() {
                    filmstrip.schedule_visible_thumbnails();
                }
                glib::ControlFlow::Break
            });
        }

        if visible_candidates > 0 || preload_candidates > 0 {
            crate::bench_event!(
                "filmstrip.thumbnail_schedule",
                serde_json::json!({
                    "image_count": image_count,
                    "visible_start": visible_range_start,
                    "visible_end": visible_capped_end,
                    "preload_start": preload_range_start,
                    "preload_end": preload_range_end,
                    "visible_candidates": visible_candidates,
                    "preload_candidates": preload_candidates,
                    "visible_enqueued": visible_enqueued,
                    "preload_enqueued": preload_enqueued,
                    "visible_full": visible_full,
                    "active_cache_len": active_cache_len,
                    "gen": gen,
                }),
            );
        }
    }

    pub fn connect_item_activated<F: Fn(u32) + 'static>(&self, f: F) {
        self.imp()
            .list_view
            .connect_activate(move |_, position| f(position));
    }

    /// Moves preview and scroll focus to `index`. Preserves explicit marks
    /// when `selection.explicit` is true; moves implicit selection otherwise.
    pub fn navigate_to(&self, index: u32) {
        self.select_index(index);
        self.imp()
            .list_view
            .scroll_to(index, gtk4::ListScrollFlags::FOCUS, None);
    }

    pub fn scroll_to_index(&self, index: u32) {
        let adjustment = self.imp().scroll.vadjustment();
        let image_count = self
            .imp()
            .state
            .borrow()
            .as_ref()
            .map(|s| s.borrow().library.image_count())
            .unwrap_or(0);
        // If the layout hasn't happened yet (upper not yet computed), defer until
        // the scroll window knows its content size.
        if adjustment.upper() <= adjustment.page_size() + 1.0 {
            let widget_weak = self.downgrade();
            glib::idle_add_local(move || {
                let Some(widget) = widget_weak.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                let adj = widget.imp().scroll.vadjustment();
                if adj.upper() <= adj.page_size() + 1.0 {
                    return glib::ControlFlow::Continue;
                }
                let upper_bound = (adj.upper() - adj.page_size()).max(0.0);
                let row_h = widget.effective_row_height(image_count);
                let offset = (index as f64 * row_h).min(upper_bound);
                adj.set_value(offset);
                glib::ControlFlow::Break
            });
            return;
        }
        let upper_bound = (adjustment.upper() - adjustment.page_size()).max(0.0);
        let row_h = self.effective_row_height(image_count);
        let offset = (index as f64 * row_h).min(upper_bound);
        adjustment.set_value(offset);
    }

    pub fn select_index(&self, index: u32) {
        let valid = if let Some(state_rc) = self.imp().state.borrow().as_ref().cloned() {
            let mut st = state_rc.borrow_mut();
            let valid = index < st.library.image_count();
            if valid {
                self.imp().explicit_visual.set(st.selection.explicit);
                let AppState {
                    ref mut library,
                    ref mut selection,
                    ..
                } = *st;
                selection.set_preview_index(library, Some(index));
            }
            valid
        } else {
            false
        };
        if valid {
            if self.imp().quiet_selection.get() == 0 {
                self.emit_image_selected(index);
            } else {
                self.sync_preview_visuals();
            }
        }
    }

    pub fn connect_trash_requested<F: Fn(Vec<PathBuf>) + 'static>(&self, f: F) {
        *self.imp().trash_requested_cb.borrow_mut() = Some(Box::new(f));
    }

    /// Shows `order` in the sort menu without sorting anything.
    pub(crate) fn show_sort_order(&self, order: SortOrder) {
        self.imp().current_sort_order.set(order);
        let field = match order.field() {
            SortField::Name => "name",
            SortField::DateModified => "date",
            SortField::FileType => "type",
            SortField::Aspect => "aspect",
            SortField::WideScreen => "widescreen",
            SortField::RealDetail => "detail",
            SortField::Distinct => "distinct",
            SortField::LeastAlike => "least-alike",
            SortField::Brightness => "brightness",
        };
        if let Some(group) = self.imp().action_group.borrow().as_ref() {
            for (name, state) in [
                ("sort-field", field.to_variant()),
                ("sort-direction", order.descending().to_variant()),
            ] {
                if let Some(action) = group
                    .lookup_action(name)
                    .and_downcast::<gio::SimpleAction>()
                {
                    action.set_state(&state);
                }
            }
        }
    }

    pub fn set_sort_order_changed_cb<F: Fn(SortOrder) + 'static>(&self, cb: F) {
        *self.imp().sort_order_changed_cb.borrow_mut() = Some(Box::new(cb));
    }

    pub fn connect_image_selected<F: Fn(u32) + 'static>(&self, f: F) {
        *self.imp().image_selected_cb.borrow_mut() = Some(Box::new(f));
    }

    fn emit_image_selected(&self, index: u32) {
        if let Some(cb) = self.imp().image_selected_cb.borrow().as_ref() {
            cb(index);
        }
        self.sync_preview_visuals();
    }

    fn emit_trash_requested(&self, paths: Vec<PathBuf>) {
        if let Some(cb) = self.imp().trash_requested_cb.borrow().as_ref() {
            cb(paths);
        }
    }

    /// Shows the image menu for `clicked_path` from its row's popover.
    fn open_context_menu(
        &self,
        popover: &gtk4::PopoverMenu,
        anchor: PathBuf,
        pointer: bool,
        from_viewer: bool,
    ) {
        let Some(win) = self.root().and_downcast::<SharprWindow>() else {
            return;
        };
        if !win.browse_live() {
            return;
        }
        let action_paths = self.resolve_targets(pointer.then_some(anchor.as_path()));
        let Some(first) = action_paths.first() else {
            return;
        };
        let single = action_paths.len() == 1;
        let viewer = win.imp_viewer();
        let viewer = viewer.as_ref();
        let viewed = viewer.and_then(|viewer| viewer.current_path());
        let guide = single && viewed.as_ref() == Some(first);
        if let Some(action) = win
            .lookup_action("toggle-guide")
            .and_downcast::<gio::SimpleAction>()
        {
            action.set_state(
                &viewer
                    .is_some_and(|viewer| viewer.guide_visible())
                    .to_variant(),
            );
        }
        let state = win.app_state();
        let state = state.borrow();
        let last_bucket = state
            .settings
            .last_bucket()
            .and_then(|id| state.collections.iter().find(|bucket| bucket.id == id));
        let remove_bucket = match (&state.scope, &state.bucket_members) {
            (ViewScope::Collection(id), Some((cached_id, members)))
                if id == cached_id && action_paths.iter().all(|path| members.contains(path)) =>
            {
                state.collections.iter().find(|bucket| bucket.id == *id)
            }
            _ => None,
        };
        let open_workbench = single
            .then(|| win.image_workbench(first, from_viewer))
            .flatten()
            .map(|id| (id, win.workbench_label(id)));
        let comfy_presets = if single {
            win.comfy_menu_presets()
        } else {
            Vec::new()
        };
        let in_bench = single && matches!(win.work_path_kind(first), WorkPathKind::InWorkbench(_));
        let assign_original = in_bench && win.can_assign_bench_original(first);
        let return_original = in_bench && win.can_return_bench_original(first);
        popover.set_menu_model(Some(&build_context_menu_model(ImageMenu {
            count: action_paths.len(),
            guide,
            last_bucket: last_bucket.map(|bucket| bucket.name.as_str()),
            remove_bucket: remove_bucket.map(|bucket| bucket.name.as_str()),
            send_to_work: action_paths.iter().any(|path| win.can_send_to_bench(path)),
            in_workspace: action_paths.iter().all(|path| !win.can_send_to_bench(path)),
            home: in_bench.then(|| win.home_label(first)),
            assign_original,
            return_original,
            open_workbench,
            comfy_presets,
        })));
        self.action_set_enabled("filmstrip.add-to-collection", state.library_index.is_some());
        *self.imp().menu_ctx.borrow_mut() = Some(MenuContext {
            clicked_path: first.clone(),
            action_paths,
        });
        drop(state);
        popover.popup();
    }

    /// Viewer and filmstrip share this menu model, context and action group.
    pub(crate) fn attach_viewer_menu(&self, viewer: &super::viewer::ViewerPane) {
        viewer.insert_action_group("filmstrip", Some(&self.imp().context_actions));
        let image_menu = &viewer.imp().image_menu;
        image_menu.set_has_arrow(false);
        image_menu.set_parent(viewer);
        {
            let weak = self.downgrade();
            image_menu.connect_closed(move |popover| {
                if let Some(win) = weak
                    .upgrade()
                    .and_then(|strip| strip.root())
                    .and_downcast::<SharprWindow>()
                {
                    win.restore_browse_focus_after_popover(popover.upcast_ref());
                }
            });
        }
        let gesture = gtk4::GestureClick::new();
        gesture.set_button(3);
        let weak_strip = self.downgrade();
        let weak_viewer = viewer.downgrade();
        gesture.connect_pressed(move |_, _, x, y| {
            if let (Some(strip), Some(viewer)) = (weak_strip.upgrade(), weak_viewer.upgrade()) {
                strip.open_viewer_menu(&viewer, x, y);
            }
        });
        viewer.add_controller(gesture);
    }
    pub(crate) fn open_viewer_menu(
        &self,
        viewer: &super::viewer::ViewerPane,
        x: f64,
        y: f64,
    ) -> bool {
        if viewer
            .root()
            .is_some_and(|root| super::window::file_actions_blocked(root.upcast_ref()))
        {
            return false;
        }
        let Some(path) = viewer.current_path() else {
            return false;
        };
        let popover = &viewer.imp().image_menu;
        popover.set_pointing_to(Some(&gdk4::Rectangle::new(x as i32, y as i32, 1, 1)));
        self.open_context_menu(popover, path, true, true);
        true
    }

    pub(crate) fn open_keyboard_viewer_menu(&self, viewer: &super::viewer::ViewerPane) -> bool {
        let Some(path) = self.selected_paths_for_action().into_iter().next() else {
            return false;
        };
        let popover = &viewer.imp().image_menu;
        popover.set_pointing_to(Some(&gdk4::Rectangle::new(
            viewer.width() / 2,
            viewer.height() / 2,
            1,
            1,
        )));
        self.open_context_menu(popover, path, false, true);
        true
    }

    /// Opens the image menu for the effective selection from the keyboard
    /// (Shift+F10 or the Menu key). Returns false when no target is available
    /// (including explicit zero) or no anchor row is on screen.
    pub fn open_context_menu_for_current(&self) -> bool {
        if !self.is_mapped() {
            return false;
        }
        let targets = self.selected_paths_for_action();
        let Some(first_target) = targets.first().cloned() else {
            return false;
        };
        let preview = self
            .imp()
            .state
            .borrow()
            .as_ref()
            .and_then(|state| state.borrow().library.selected_entry())
            .map(|entry| entry.path());
        // Anchor on the first action target if it is on screen, else the preview row.
        for candidate in [Some(first_target.clone()), preview].into_iter().flatten() {
            if let Some((item_box, popover)) =
                find_visible_item_popover(&self.imp().list_view, &self.imp().scroll, &candidate)
            {
                let _ = item_box;
                self.open_context_menu(&popover, candidate, false, false);
                return true;
            }
        }
        false
    }

    pub fn connect_info_requested<F: Fn(PathBuf) + 'static>(&self, f: F) {
        *self.imp().info_requested_cb.borrow_mut() = Some(Box::new(f));
    }

    pub fn connect_copy_requested<F: Fn(CopyKind, Vec<PathBuf>) + 'static>(&self, f: F) {
        *self.imp().copy_requested_cb.borrow_mut() = Some(Box::new(f));
    }

    /// Hands off the sort header/menu/actions so the window can install its
    /// combined Sort and Filter control, whose filters add search chips.
    pub fn take_header_buttons(
        &self,
    ) -> Option<(gtk4::HeaderBar, gio::MenuModel, gio::SimpleActionGroup)> {
        let imp = self.imp();
        let header = imp.header_bar.borrow().clone()?;
        let sort = imp.sort_btn.borrow().clone()?;
        let actions = imp.action_group.borrow().clone()?;
        let menu = sort.menu_model()?;
        header.remove(&sort);
        Some((header, menu, actions))
    }

    pub fn connect_add_to_collection_requested<F: Fn(Vec<PathBuf>) + 'static>(&self, f: F) {
        *self.imp().add_to_collection_requested_cb.borrow_mut() = Some(Box::new(f));
    }

    pub fn connect_action_selection_changed<F: Fn(usize) + 'static>(&self, f: F) {
        *self.imp().action_selection_changed_cb.borrow_mut() = Some(Box::new(f));
    }

    pub fn connect_remove_from_collection_requested<F: Fn(Vec<PathBuf>) + 'static>(&self, f: F) {
        *self.imp().remove_from_collection_requested_cb.borrow_mut() = Some(Box::new(f));
    }

    fn emit_add_to_collection_requested(&self, paths: Vec<PathBuf>) {
        if let Some(cb) = self.imp().add_to_collection_requested_cb.borrow().as_ref() {
            cb(paths);
        }
    }

    fn emit_remove_from_collection_requested(&self, paths: Vec<PathBuf>) {
        if let Some(cb) = self
            .imp()
            .remove_from_collection_requested_cb
            .borrow()
            .as_ref()
        {
            cb(paths);
        }
    }

    pub fn connect_copy_to_folder_requested<F: Fn(Vec<PathBuf>) + 'static>(&self, f: F) {
        *self.imp().copy_to_folder_requested_cb.borrow_mut() = Some(Box::new(f));
    }

    pub fn connect_move_to_folder_requested<F: Fn(Vec<PathBuf>) + 'static>(&self, f: F) {
        *self.imp().move_to_folder_requested_cb.borrow_mut() = Some(Box::new(f));
    }

    pub fn connect_rename_requested<F: Fn(PathBuf) + 'static>(&self, f: F) {
        *self.imp().rename_requested_cb.borrow_mut() = Some(Box::new(f));
    }

    pub fn connect_duplicate_requested<F: Fn(PathBuf) + 'static>(&self, f: F) {
        *self.imp().duplicate_requested_cb.borrow_mut() = Some(Box::new(f));
    }

    fn emit_copy_to_folder_requested(&self, paths: Vec<PathBuf>) {
        if let Some(cb) = self.imp().copy_to_folder_requested_cb.borrow().as_ref() {
            cb(paths);
        }
    }

    fn emit_move_to_folder_requested(&self, paths: Vec<PathBuf>) {
        if let Some(cb) = self.imp().move_to_folder_requested_cb.borrow().as_ref() {
            cb(paths);
        }
    }

    pub fn emit_rename_requested(&self, path: PathBuf) {
        if let Some(cb) = self.imp().rename_requested_cb.borrow().as_ref() {
            cb(path);
        }
    }

    pub fn emit_duplicate_requested(&self, path: PathBuf) {
        if let Some(cb) = self.imp().duplicate_requested_cb.borrow().as_ref() {
            cb(path);
        }
    }

    /// Returns the paths that should be acted on from a keyboard shortcut: the
    /// full multi-selection if more than one item is selected, otherwise the
    /// single currently focused image.
    /// Opens the bucket picker for the current selection (Ctrl+B).
    /// Opens export for the current selection (Ctrl+Shift+E).
    pub fn request_export_selection(&self) -> bool {
        let paths = self.selected_paths_for_action();
        if paths.is_empty() {
            return false;
        }
        if let Some(cb) = self.imp().copy_requested_cb.borrow().as_ref() {
            cb(CopyKind::Export, paths);
        }
        true
    }

    pub fn request_add_selection_to_bucket(&self) -> bool {
        let paths = self.selected_paths_for_action();
        if paths.is_empty() {
            return false;
        }
        self.emit_add_to_collection_requested(paths);
        true
    }

    /// Opens the bucket picker for `paths`, such as chosen search results.
    pub fn request_add_paths_to_bucket(&self, paths: Vec<PathBuf>) {
        if !paths.is_empty() {
            self.emit_add_to_collection_requested(paths);
        }
    }

    /// Maps a point in `list_view` coordinates to `(position, path, hit_item_box)`.
    /// Clicking inside the leading/trailing gutter resolves the row with
    /// `hit_item_box == false`; clicking below all rows returns `None`.
    pub(crate) fn row_at_point(&self, x: f64, y: f64) -> Option<(u32, PathBuf, bool)> {
        let list_widget = self.imp().list_view.upcast_ref::<gtk4::Widget>();
        let picked = self.imp().list_view.pick(x, y, gtk4::PickFlags::DEFAULT)?;
        let mut cur = Some(picked);
        while let Some(w) = cur {
            if w == *list_widget {
                break;
            }
            if let Some(bx) = w.downcast_ref::<gtk4::Box>() {
                if let Some(path) = unsafe { bx.data::<PathBuf>("fs-path") } {
                    let li = unsafe {
                        bx.data::<glib::WeakRef<gtk4::ListItem>>("fs-list-item")
                            .and_then(|wr| wr.as_ref().upgrade())
                    };
                    if let Some(li) = li {
                        return Some((li.position(), unsafe { path.as_ref().clone() }, true));
                    }
                }
            }
            if w.parent().as_ref() == Some(list_widget) {
                if let Some(row_box) = w.first_child().and_downcast::<gtk4::Box>() {
                    let mut child = row_box.first_child();
                    while let Some(c) = child {
                        if let Some(ib) = c.downcast_ref::<gtk4::Box>() {
                            if let Some(path) = unsafe { ib.data::<PathBuf>("fs-path") } {
                                let li = unsafe {
                                    ib.data::<glib::WeakRef<gtk4::ListItem>>("fs-list-item")
                                        .and_then(|wr| wr.as_ref().upgrade())
                                };
                                if let Some(li) = li {
                                    return Some((
                                        li.position(),
                                        unsafe { path.as_ref().clone() },
                                        false,
                                    ));
                                }
                            }
                        }
                        child = c.next_sibling();
                    }
                }
            }
            cur = w.parent();
        }
        None
    }

    /// Single owner for below-threshold pointer clicks on a Browse filmstrip row.
    pub(crate) fn apply_pointer_click(
        &self,
        index: u32,
        path: &Path,
        modifiers: gdk4::ModifierType,
    ) {
        let ctrl = modifiers.contains(gdk4::ModifierType::CONTROL_MASK);
        let shift = modifiers.contains(gdk4::ModifierType::SHIFT_MASK);
        match (ctrl, shift) {
            (true, true) => self.select_range_to_path_with_union(path, true),
            (true, false) => self.toggle_action_selection_path(path),
            (false, true) => self.select_range_to_path_with_union(path, false),
            (false, false) => {
                self.set_action_selection_to_path(path);
                self.imp()
                    .list_view
                    .scroll_to(index, gtk4::ListScrollFlags::FOCUS, None);
            }
        }
    }

    /// Single keyboard owner for Browse list navigation and selection.
    /// Entries, popovers, modal sheets, active modes, and presentation mode
    /// keep first refusal.
    pub(crate) fn handle_selection_key(
        &self,
        key: gdk4::Key,
        modifiers: gdk4::ModifierType,
    ) -> glib::Propagation {
        if modifiers.intersects(
            gdk4::ModifierType::ALT_MASK
                | gdk4::ModifierType::SUPER_MASK
                | gdk4::ModifierType::META_MASK,
        ) {
            return glib::Propagation::Proceed;
        }
        let Some(win) = self.root().and_downcast::<SharprWindow>() else {
            return glib::Propagation::Proceed;
        };
        if !win.browse_shortcut_allowed() || win.presentation_mode() {
            return glib::Propagation::Proceed;
        }
        let ctrl = modifiers.contains(gdk4::ModifierType::CONTROL_MASK);
        let shift = modifiers.contains(gdk4::ModifierType::SHIFT_MASK);

        if key == gdk4::Key::space && ctrl && !shift {
            let target_path = self.imp().state.borrow().as_ref().and_then(|state_rc| {
                let st = state_rc.borrow();
                let count = st.library.image_count();
                if count == 0 {
                    return None;
                }
                let idx = st
                    .selection
                    .focus_index(&st.library)
                    .or_else(|| st.selection.preview_index(&st.library))
                    .unwrap_or(0);
                st.library.entry_at(idx).map(|e| e.path())
            });
            if let Some(path) = target_path {
                self.toggle_action_selection_path(&path);
                return glib::Propagation::Stop;
            }
            return glib::Propagation::Proceed;
        }

        enum MoveKind {
            Delta(i32),
            Home,
            End,
        }
        let count = self
            .imp()
            .state
            .borrow()
            .as_ref()
            .map_or(0, |s| s.borrow().library.image_count());
        if count == 0 {
            return glib::Propagation::Proceed;
        }
        let page_step = ((self.imp().scroll.vadjustment().page_size()
            / self.effective_row_height(count))
        .floor() as i32)
            .max(1);
        let mv = match key {
            gdk4::Key::Up | gdk4::Key::KP_Up => MoveKind::Delta(-1),
            gdk4::Key::Down | gdk4::Key::KP_Down => MoveKind::Delta(1),
            gdk4::Key::Page_Up | gdk4::Key::KP_Page_Up => MoveKind::Delta(-page_step),
            gdk4::Key::Page_Down | gdk4::Key::KP_Page_Down => MoveKind::Delta(page_step),
            gdk4::Key::Home | gdk4::Key::KP_Home => MoveKind::Home,
            gdk4::Key::End | gdk4::Key::KP_End => MoveKind::End,
            _ => return glib::Propagation::Proceed,
        };

        let (target, target_path) = {
            let Some(state_rc) = self.imp().state.borrow().as_ref().cloned() else {
                return glib::Propagation::Proceed;
            };
            let st = state_rc.borrow();
            let current = st
                .selection
                .focus_index(&st.library)
                .or_else(|| st.selection.preview_index(&st.library))
                .unwrap_or(0);
            let target = match mv {
                MoveKind::Delta(d) => {
                    let next = (current as i64 + i64::from(d)).clamp(0, i64::from(count - 1));
                    next as u32
                }
                MoveKind::Home => 0,
                MoveKind::End => count - 1,
            };
            let Some(path) = st.library.entry_at(target).map(|e| e.path()) else {
                return glib::Propagation::Proceed;
            };
            (target, path)
        };

        match (ctrl, shift) {
            (false, false) => {
                // Plain navigation replaces implicit selection, exits explicit
                // zero, updates preview, anchor, and focus.
                self.set_action_selection_to_path(&target_path);
                self.imp()
                    .list_view
                    .scroll_to(target, gtk4::ListScrollFlags::FOCUS, None);
            }
            (false, true) => {
                // Shift+arrows extend, shrink, or reverse range from stable anchor.
                self.select_range_to_path_with_union(&target_path, false);
            }
            (true, false) => {
                // Ctrl+arrows move focus without changing selection or preview.
                if let Some(state_rc) = self.imp().state.borrow().as_ref().cloned() {
                    state_rc.borrow_mut().selection.focus_path = Some(target_path.clone());
                }
                self.imp()
                    .list_view
                    .scroll_to(target, gtk4::ListScrollFlags::FOCUS, None);
            }
            (true, true) => {
                // Ctrl+Shift+arrows union range from anchor without moving preview.
                self.select_range_to_path_with_union(&target_path, true);
            }
        }
        glib::Propagation::Stop
    }

    /// Clears the range-selection anchor (e.g. when switching folders or scopes)
    /// so a subsequent Shift-click extends from the new cursor rather than a stale path.
    pub fn reset_selection_anchor(&self) {
        if let Some(state) = self.imp().state.borrow().as_ref() {
            if let Ok(mut st) = state.try_borrow_mut() {
                st.selection.anchor_path = None;
            }
        }
    }

    /// Selects every image from the selection anchor (if still in this view,
    /// else the current cursor) to `path`, inclusive. Keeps a valid anchor stable.
    pub fn select_range_to_path(&self, path: &Path) {
        self.select_range_to_path_with_union(path, false);
    }

    /// Shift (`union = false`) or Ctrl+Shift (`union = true`) range selection
    /// to `path`, advancing row focus (and preview for plain Shift).
    pub fn select_range_to_path_with_union(&self, path: &Path, union: bool) {
        let mut target_index = None;
        if let Some(state_rc) = self.imp().state.borrow().as_ref().cloned() {
            let mut st = state_rc.borrow_mut();
            if let Some(end) = st.library.index_of_path(path) {
                self.imp().explicit_visual.set(true);
                let AppState {
                    ref mut library,
                    ref mut selection,
                    ..
                } = *st;
                if selection.select_range_to_index(library, end, union) {
                    if !union {
                        selection.set_preview_index(library, Some(end));
                    }
                    target_index = Some(end);
                }
            }
        }
        if let Some(end) = target_index {
            self.imp()
                .list_view
                .scroll_to(end, gtk4::ListScrollFlags::FOCUS, None);
            if !union && self.imp().quiet_selection.get() == 0 {
                self.emit_image_selected(end);
            }
        }
        self.refresh_multi_selection_visuals();
    }

    /// Selects every image shown (Ctrl+A).
    pub fn select_all(&self) {
        if let Some(state_rc) = self.imp().state.borrow().as_ref().cloned() {
            let mut st = state_rc.borrow_mut();
            if st.library.image_count() > 0 {
                self.imp().explicit_visual.set(true);
                let AppState {
                    ref library,
                    ref mut selection,
                    ..
                } = *st;
                selection.select_all(library);
            }
        }
        self.refresh_multi_selection_visuals();
    }

    fn resolve_targets(&self, clicked: Option<&Path>) -> Vec<PathBuf> {
        self.imp()
            .state
            .borrow()
            .as_ref()
            .map(|state| resolve_targets(&state.borrow(), clicked))
            .unwrap_or_default()
    }

    pub fn selected_paths_for_action(&self) -> Vec<PathBuf> {
        self.resolve_targets(None)
    }

    pub fn selected_single_path(&self) -> Option<PathBuf> {
        let paths = self.selected_paths_for_action();
        (paths.len() == 1)
            .then(|| paths.into_iter().next())
            .flatten()
    }

    pub(crate) fn request_selected_info(&self, path: PathBuf) {
        if let Some(cb) = self.imp().info_requested_cb.borrow().as_ref() {
            cb(path);
        }
    }

    pub fn clear_multi_selection(&self) {
        if let Some(state_rc) = self.imp().state.borrow().as_ref().cloned() {
            let mut st = state_rc.borrow_mut();
            self.imp().explicit_visual.set(false);
            let AppState {
                ref library,
                ref mut selection,
                ..
            } = *st;
            selection.clear_explicit(library);
            selection.anchor_path = None;
        }
        self.refresh_multi_selection_visuals();
    }

    pub fn set_action_selection_to_path(&self, path: &Path) {
        let mut preview_changed = None;
        if let Some(state_rc) = self.imp().state.borrow().as_ref().cloned() {
            let mut st = state_rc.borrow_mut();
            let prev = st.selection.preview_path.clone();
            self.imp().explicit_visual.set(false);
            let AppState {
                ref mut library,
                ref mut selection,
                ..
            } = *st;
            selection.set_implicit_path(library, path, true);
            if prev.as_deref() != Some(path) {
                preview_changed = library.index_of_path(path);
            }
        }
        if let Some(idx) = preview_changed {
            self.imp()
                .list_view
                .scroll_to(idx, gtk4::ListScrollFlags::FOCUS, None);
            if self.imp().quiet_selection.get() == 0 {
                self.emit_image_selected(idx);
            }
        }
        self.refresh_multi_selection_visuals();
    }

    pub fn toggle_action_selection_path(&self, path: &Path) {
        let mut focus_target = None;
        if let Some(state_rc) = self.imp().state.borrow().as_ref().cloned() {
            let mut st = state_rc.borrow_mut();
            if let Some(idx) = st.library.index_of_path(path) {
                self.imp().explicit_visual.set(true);
                let AppState {
                    ref library,
                    ref mut selection,
                    ..
                } = *st;
                if selection.toggle_index(library, idx) {
                    focus_target = Some(idx);
                }
            }
        }
        if let Some(idx) = focus_target {
            self.imp()
                .list_view
                .scroll_to(idx, gtk4::ListScrollFlags::FOCUS, None);
        }
        self.refresh_multi_selection_visuals();
    }

    /// Shows the selection strip whenever an explicit selection is active
    /// (including 1 selected and explicit 0), hiding inapplicable Compare below 2.
    pub fn sync_selection_strip(&self) {
        let count = self.imp().state.borrow().as_ref().and_then(|state| {
            state.try_borrow().ok().and_then(|state| {
                let browsing = !matches!(state.scope, ViewScope::Table | ViewScope::Compare);
                if browsing && state.selection.explicit && state.library.image_count() > 0 {
                    Some(resolve_targets(&state, None).len())
                } else {
                    None
                }
            })
        });
        if let Some(strip) = self.imp().selection_strip.borrow().as_ref() {
            strip.show(count);
        }
    }

    /// The strip's Esc: forgets the chosen images.
    fn clear_explicit_selection(&self) {
        if let Some(state_rc) = self.imp().state.borrow().as_ref().cloned() {
            let mut st = state_rc.borrow_mut();
            self.imp().explicit_visual.set(false);
            let AppState {
                ref library,
                ref mut selection,
                ..
            } = *st;
            selection.clear_explicit(library);
        }
        self.refresh_multi_selection_visuals();
        self.take_focus();
    }

    #[cfg_attr(not(test), allow(dead_code))] // The GTK tests read it.
    pub(crate) fn selection_strip(&self) -> Option<SelectionStrip> {
        self.imp().selection_strip.borrow().clone()
    }

    pub fn sync_preview_visuals(&self) {
        let preview_path = self
            .imp()
            .state
            .borrow()
            .as_ref()
            .and_then(|state| state.try_borrow().ok())
            .and_then(|state| {
                state
                    .selection
                    .preview_index(&state.library)
                    .and_then(|idx| state.library.entry_at(idx))
                    .map(|entry| entry.path())
            });
        sync_visible_preview_classes(
            self.imp().list_view.upcast_ref::<gtk4::Widget>(),
            preview_path.as_deref(),
        );
    }

    fn notify_selection_feedback(&self) {
        let live_count = self
            .imp()
            .state
            .borrow()
            .as_ref()
            .and_then(|state| state.try_borrow().ok())
            .map(|state| {
                if state.selection.explicit {
                    resolve_targets(&state, None).len()
                } else {
                    0
                }
            })
            .unwrap_or(0);
        if let Some(callback) = self.imp().action_selection_changed_cb.borrow().as_ref() {
            callback(live_count);
        }
        self.sync_selection_strip();
    }

    pub fn refresh_multi_selection_visuals(&self) {
        let (explicit, preview_path) = self
            .imp()
            .state
            .borrow()
            .as_ref()
            .and_then(|state| state.try_borrow().ok())
            .map(|state| {
                let explicit = state.selection.explicit;
                let preview = state
                    .selection
                    .preview_index(&state.library)
                    .and_then(|idx| state.library.entry_at(idx))
                    .map(|entry| entry.path());
                (explicit, preview)
            })
            .unwrap_or((false, None));
        self.imp().explicit_visual.set(explicit);
        sync_visible_selection_classes(self.imp().list_view.upcast_ref::<gtk4::Widget>(), explicit);
        sync_visible_preview_classes(
            self.imp().list_view.upcast_ref::<gtk4::Widget>(),
            preview_path.as_deref(),
        );
        self.notify_selection_feedback();
    }
}

/// What the filmstrip says when it shows no rows (design.md principle 6):
/// each kind looks different, and every one names its scope.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EmptyState {
    /// Rows are on their way.
    Loading(String),
    /// Read, and nothing there.
    Empty {
        title: String,
        detail: Option<String>,
    },
    /// The read failed: never shown as empty.
    Failed { title: String, detail: String },
    /// Search could not use the visual index (not built, or no model).
    NoIndex { title: String, detail: String },
}

impl EmptyState {
    pub fn title(&self) -> &str {
        match self {
            Self::Loading(title)
            | Self::Empty { title, .. }
            | Self::Failed { title, .. }
            | Self::NoIndex { title, .. } => title,
        }
    }

    fn detail(&self) -> Option<&str> {
        match self {
            Self::Loading(_) => None,
            Self::Empty { detail, .. } => detail.as_deref(),
            Self::Failed { detail, .. } | Self::NoIndex { detail, .. } => Some(detail),
        }
    }

    fn class(&self) -> Option<&'static str> {
        match self {
            Self::Loading(_) => Some("loading"),
            Self::Empty { .. } => None,
            Self::Failed { .. } => Some("error"),
            Self::NoIndex { .. } => Some("no-index"),
        }
    }
}

/// The empty state's widgets: one calm monospace line and a dim caption,
/// near the top of the column (plain GTK4).
pub struct EmptyView {
    pub root: gtk4::Box,
    title: gtk4::Label,
    detail: gtk4::Label,
}

impl EmptyView {
    fn new() -> Self {
        let root: gtk4::Box = glib::Object::builder()
            .property("orientation", gtk4::Orientation::Vertical)
            .property("spacing", 4)
            .property("accessible-role", gtk4::AccessibleRole::Status)
            .build();
        root.add_css_class("sharpr-empty-state");
        root.set_valign(gtk4::Align::Start);
        let label = |class: &str| {
            let label = gtk4::Label::new(None);
            label.add_css_class(class);
            label.set_xalign(0.0);
            label.set_wrap(true);
            label.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
            label
        };
        let title = label("sharpr-empty-title");
        let detail = label("sharpr-empty-detail");
        root.append(&title);
        root.append(&detail);
        Self {
            root,
            title,
            detail,
        }
    }

    fn show(&self, state: &EmptyState) {
        self.title.set_text(state.title());
        self.detail.set_text(state.detail().unwrap_or_default());
        self.detail.set_visible(state.detail().is_some());
        for class in ["loading", "error", "no-index"] {
            self.root.remove_css_class(class);
        }
        if let Some(class) = state.class() {
            self.root.add_css_class(class);
        }
        let spoken = match state.detail() {
            Some(detail) => format!("{} · {detail}", state.title()),
            None => state.title().to_string(),
        };
        self.root
            .update_property(&[gtk4::accessible::Property::Label(&spoken)]);
    }
}

/// The 26 px strip at the filmstrip's foot (D58): `N selected  Compare
/// Ctrl+⇧C  Esc`, or `N  Compare  Esc` when narrow (Compare hides below 2;
/// Table lives once in the filmstrip header bar). One set of buttons: only the
/// text inside each gives way, so a screen reader meets each action once.
#[derive(Clone)]
pub(crate) struct SelectionStrip {
    pub root: gtk4::Box,
    /// The count's long and short forms.
    pub count: crate::ui::adaptive::AdaptiveBin,
    counts: [gtk4::Label; 2],
    compare: gtk4::Button,
    clear: gtk4::Button,
    /// Compare's text, with and without its key cap.
    compare_caption: crate::ui::adaptive::AdaptiveBin,
}

impl SelectionStrip {
    fn new(filmstrip: &FilmstripPane) -> Self {
        let root = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
        root.add_css_class("sharpr-selection-strip");
        root.set_visible(false);
        let long = gtk4::Label::new(None);
        // The short form says the same as the long one: read it once.
        let short: gtk4::Label = glib::Object::builder()
            .property("accessible-role", gtk4::AccessibleRole::Presentation)
            .build();
        for label in [&long, &short] {
            label.add_css_class("numeric");
            label.add_css_class("sharpr-selection-count");
            label.set_xalign(0.0);
        }
        let count =
            crate::ui::adaptive::AdaptiveBin::new(&[long.clone().upcast(), short.clone().upcast()]);
        count.set_hexpand(true);
        count.set_halign(gtk4::Align::Start);
        root.append(&count);
        let compare_caption = crate::ui::adaptive::AdaptiveBin::new(&[
            crate::ui::look::key_label("Compare", &crate::ui::keys::cap_of("compare.open"))
                .upcast(),
            gtk4::Label::new(Some("Compare")).upcast(),
        ]);
        let compare = gtk4::Button::new();
        compare.add_css_class("flat");
        compare.set_child(Some(&compare_caption));
        compare.update_property(&[gtk4::accessible::Property::Label("Compare")]);
        compare.set_action_name(Some("win.compare"));
        let clear = gtk4::Button::new();
        clear.set_child(Some(&crate::ui::look::keycap("Esc")));
        clear.add_css_class("flat");
        clear.update_property(&[gtk4::accessible::Property::Label("Clear the selection")]);
        clear.set_tooltip_text(Some("Clear the selection (Esc)"));
        let weak = filmstrip.downgrade();
        clear.connect_clicked(move |_| {
            if let Some(filmstrip) = weak.upgrade() {
                filmstrip.clear_explicit_selection();
            }
        });
        for button in [&compare, &clear] {
            root.append(button);
        }
        Self {
            root,
            count,
            counts: [long, short],
            compare,
            clear,
            compare_caption,
        }
    }

    fn show(&self, count: Option<usize>) {
        let Some(count) = count else {
            self.root.set_visible(false);
            return;
        };
        self.root.set_visible(true);
        self.counts[0].set_text(&format!("{count} selected"));
        self.counts[1].set_text(&count.to_string());
        let tooltip = match count {
            0 => "No images selected · press Esc or click an image".to_owned(),
            1 => "1 image selected".to_owned(),
            n => format!("{n} images selected"),
        };
        for label in &self.counts {
            label.set_tooltip_text(Some(&tooltip));
        }
        self.compare.set_visible(count >= 2);
        if count >= 2 {
            self.compare.set_tooltip_text(Some(&format!(
                "Compare the {count} selected images, two at a time (Ctrl+Shift+C)"
            )));
        }
    }

    /// The strip's buttons: Compare and Esc.
    #[cfg_attr(not(test), allow(dead_code))] // The GTK tests use them.
    pub(crate) fn shown_buttons(&self) -> [gtk4::Button; 2] {
        [self.compare.clone(), self.clear.clone()]
    }

    /// Whether Compare shows its key cap now.
    #[cfg_attr(not(test), allow(dead_code))] // The GTK tests read it.
    pub(crate) fn shows_keycaps(&self) -> bool {
        self.compare_caption.shown() == 0
    }

    #[cfg_attr(not(test), allow(dead_code))] // The GTK tests read it.
    pub(crate) fn count_text(&self) -> String {
        self.counts[self.count.shown().min(1)].text().to_string()
    }
}

fn show_cue(label: &gtk4::Label, cue: Option<&crate::model::browse::Cue>) {
    if cue.is_none() && !label.is_visible() {
        return;
    }
    label.set_visible(cue.is_some());
    label.set_text(cue.map_or("", |cue| &cue.label));
    label.set_tooltip_text(cue.map(|cue| cue.detail.as_str()));
    if cue.is_some_and(|cue| cue.warning) {
        label.add_css_class("warning-cue");
    } else {
        label.remove_css_class("warning-cue");
    }
}

fn list_item_path(list_item: &gtk4::ListItem) -> Option<PathBuf> {
    list_item
        .item()
        .and_downcast::<ImageEntry>()
        .map(|entry| entry.path())
}

/// Sets the bucket colour class of a row's index pill, replacing the class a
/// recycled row had before.
fn apply_pill_color(label: &gtk4::Label, color: Option<&str>) {
    let old: Option<String> = unsafe { label.steal_data("fs-pill-class") };
    if let Some(class) = old {
        label.remove_css_class(&class);
    }
    if let Some(color) = color {
        let class = register_pill_color(color);
        label.add_css_class(&class);
        unsafe { label.set_data("fs-pill-class", class) };
    }
}

/// Recolours the pills of rows already bound, e.g. after a bucket edit
/// changes a visible image's colour.
fn sync_visible_pill_colors(widget: &gtk4::Widget, colors: &HashMap<PathBuf, String>) {
    fn find_pill(widget: &gtk4::Widget) -> Option<gtk4::Label> {
        if widget.has_css_class("filmstrip-index-label") {
            return widget.downcast_ref::<gtk4::Label>().cloned();
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            if let Some(label) = find_pill(&current) {
                return Some(label);
            }
            child = current.next_sibling();
        }
        None
    }
    let path = unsafe {
        widget
            .data::<PathBuf>("fs-path")
            .map(|p| p.as_ref().clone())
    };
    if let Some(path) = path {
        if let Some(label) = find_pill(widget) {
            apply_pill_color(&label, colors.get(&path).map(String::as_str));
        }
        return;
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        sync_visible_pill_colors(&current, colors);
        child = current.next_sibling();
    }
}

fn find_visible_item_popover(
    list_view: &gtk4::ListView,
    scroll: &gtk4::ScrolledWindow,
    path: &Path,
) -> Option<(gtk4::Box, gtk4::PopoverMenu)> {
    fn walk(widget: &gtk4::Widget, path: &Path) -> Option<(gtk4::Box, gtk4::PopoverMenu)> {
        if let Some(item_box) = widget.downcast_ref::<gtk4::Box>() {
            let matches = unsafe {
                item_box
                    .data::<PathBuf>("fs-path")
                    .is_some_and(|p| p.as_ref() == path)
            };
            if matches {
                let popover = unsafe {
                    item_box
                        .data::<gtk4::PopoverMenu>("fs-popover")
                        .map(|p| p.as_ref().clone())
                };
                if let Some(popover) = popover {
                    return Some((item_box.clone(), popover));
                }
            }
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            if let Some(found) = walk(&current, path) {
                return Some(found);
            }
            child = current.next_sibling();
        }
        None
    }

    let (item_box, popover) = walk(list_view.upcast_ref(), path)?;
    let bounds = item_box.compute_bounds(scroll)?;
    if bounds.y() + bounds.height() <= 0.0 || bounds.y() >= scroll.height() as f32 {
        return None;
    }
    Some((item_box, popover))
}

fn sync_visible_preview_classes(widget: &gtk4::Widget, preview_path: Option<&Path>) {
    let mut row = widget.first_child();
    while let Some(current) = row {
        if let Some(row_box) = current.first_child().and_downcast::<gtk4::Box>() {
            // Find the item_box child carrying fs-path inside row_box.
            let mut child = row_box.first_child();
            let mut is_preview = false;
            while let Some(c) = child {
                if let Some(item_box) = c.downcast_ref::<gtk4::Box>() {
                    if let Some(path) = unsafe { item_box.data::<PathBuf>("fs-path") } {
                        is_preview = preview_path.is_some_and(|p| p == unsafe { path.as_ref() });
                        break;
                    }
                }
                child = c.next_sibling();
            }
            if is_preview {
                row_box.add_css_class("sharpr-preview-row");
            } else {
                row_box.remove_css_class("sharpr-preview-row");
            }
        }
        row = current.next_sibling();
    }
}

fn sync_visible_selection_classes(widget: &gtk4::Widget, explicit: bool) {
    if let Some(item_box) = widget.downcast_ref::<gtk4::Box>() {
        if let Some(list_item_weak) =
            unsafe { item_box.data::<glib::WeakRef<gtk4::ListItem>>("fs-list-item") }
        {
            let is_marked = explicit
                && unsafe { list_item_weak.as_ref() }
                    .upgrade()
                    .is_some_and(|li| li.is_selected());
            if is_marked {
                item_box.add_css_class("multi-selected");
            } else {
                item_box.remove_css_class("multi-selected");
            }
            return;
        }
    }

    let mut child = widget.first_child();
    while let Some(current) = child {
        sync_visible_selection_classes(&current, explicit);
        child = current.next_sibling();
    }
}

impl FilmstripPane {
    pub(crate) fn open_in_default_viewer(&self, path: &Path) {
        let uri = gio::File::for_path(path).uri();
        let window = self
            .root()
            .and_downcast::<SharprWindow>()
            .map(|win| win.downgrade());
        gio::AppInfo::launch_default_for_uri_async(
            &uri,
            gio::AppLaunchContext::NONE,
            gio::Cancellable::NONE,
            move |result| {
                if let (Err(error), Some(win)) = (result, window.and_then(|win| win.upgrade())) {
                    win.add_receipt(crate::ui::receipt::Receipt::new(&format!(
                        "Could not open image: {error}"
                    )));
                }
            },
        );
    }

    pub(crate) fn mark_cut(&self, paths: &[PathBuf]) {
        fn update(widget: &gtk4::Widget, cut: &std::collections::HashSet<PathBuf>) {
            if let Some(path) = unsafe { widget.data::<PathBuf>("fs-path") } {
                if cut.contains(unsafe { path.as_ref() }) {
                    widget.add_css_class("transfer-cut");
                } else {
                    widget.remove_css_class("transfer-cut");
                }
            }
            let mut child = widget.first_child();
            while let Some(c) = child {
                update(&c, cut);
                child = c.next_sibling();
            }
        }
        let cut = paths.iter().cloned().collect();
        update(self.imp().list_view.upcast_ref(), &cut);
        self.imp().cut_paths.replace(cut);
    }

    pub(crate) fn cancel_pixel_copy(&self) {
        if let Some(decoder) = self.imp().clipboard_decoder.borrow().as_ref() {
            decoder.invalidate();
        }
    }

    pub(crate) fn copy_image_to_clipboard(&self, path: &Path) {
        let visible = |path: &Path| {
            self.imp().state.borrow().as_ref().is_some_and(|state| {
                let state = state.borrow();
                crate::buckets::visible(
                    path,
                    &state.settings.library_roots(),
                    &state.disabled_folders,
                )
            })
        };
        if !visible(path) {
            return;
        }
        if let Some(win) = self.root().and_downcast::<super::window::SharprWindow>() {
            win.start_pixel_copy();
        }
        if self.imp().clipboard_decoder.borrow().is_none() {
            let (decoder, results) = crate::image_pipeline::clipboard::Decoder::start();
            *self.imp().clipboard_decoder.borrow_mut() = Some(decoder);
            let weak = self.downgrade();
            glib::MainContext::default().spawn_local(async move {
                while let Ok(result) = results.recv().await {
                    let Some(strip) = weak.upgrade() else { return };
                    if !strip
                        .imp()
                        .clipboard_decoder
                        .borrow()
                        .as_ref()
                        .is_some_and(|d| d.is_current(result.generation))
                    {
                        continue;
                    }
                    let visible = strip.imp().state.borrow().as_ref().is_some_and(|state| {
                        let state = state.borrow();
                        crate::buckets::visible(
                            &result.path,
                            &state.settings.library_roots(),
                            &state.disabled_folders,
                        )
                    });
                    if !visible {
                        continue;
                    }
                    match result.image {
                        Ok(image) => {
                            let texture = gdk4::MemoryTexture::new(
                                image.width as i32,
                                image.height as i32,
                                gdk4::MemoryFormat::R8g8b8a8,
                                &glib::Bytes::from_owned(image.rgba),
                                image.width as usize * 4,
                            );
                            strip.clipboard().set_texture(&texture);
                        }
                        Err(error) => {
                            if let Some(window) =
                                strip.root().and_downcast::<super::window::SharprWindow>()
                            {
                                window.add_receipt(crate::ui::receipt::Receipt::new(&format!(
                                    "Could not copy image: {error}"
                                )));
                            }
                        }
                    }
                }
            });
        }
        if let Some(decoder) = self.imp().clipboard_decoder.borrow().as_ref() {
            decoder.request(path.to_path_buf());
        }
    }
}

pub(crate) fn reveal_in_file_manager(path: &Path) {
    let uri = gio::File::for_path(path).uri().to_string();
    let parent_uri = path
        .parent()
        .map(|p| gio::File::for_path(p).uri().to_string());
    glib::MainContext::default().spawn_local(async move {
        let shown = async {
            let conn = gio::bus_get_future(gio::BusType::Session).await.ok()?;
            let uris = glib::Variant::array_from_iter::<String>(std::iter::once(uri.to_variant()));
            let params = glib::Variant::tuple_from_iter([uris, "".to_variant()]);
            conn.call_future(
                Some("org.freedesktop.FileManager1"),
                "/org/freedesktop/FileManager1",
                "org.freedesktop.FileManager1",
                "ShowItems",
                Some(&params),
                None,
                gio::DBusCallFlags::NONE,
                5000,
            )
            .await
            .ok()
        }
        .await;
        if shown.is_none() {
            if let Some(u) = parent_uri {
                let _ =
                    gio::AppInfo::launch_default_for_uri_future(&u, gio::AppLaunchContext::NONE)
                        .await;
            }
        }
    });
}
