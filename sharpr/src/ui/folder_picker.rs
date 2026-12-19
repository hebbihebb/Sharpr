//! Destination picker. Search only the in-memory sidebar and routing destinations.
use std::cell::RefCell;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use super::sheet_host::Sheet;
use super::window::{routing_folder_labels, SharprWindow};
use gtk4::gio;
use gtk4::prelude::*;

pub const NAME: &str = "folder-picker";

#[derive(Debug)]
pub struct FolderEntry {
    pub path: PathBuf,
    pub name: String,
    pub trail: String,
    pub is_recent: bool,
    pub is_current: bool,
    pub depth: u32,
    name_key: String,
    key: String,
}

pub struct FolderPickerModel(Vec<FolderEntry>);

impl FolderPickerModel {
    pub fn new(
        indexed_folders: Vec<(PathBuf, u32)>,
        recent_folders: Vec<PathBuf>,
        library_roots: &[PathBuf],
        disabled_folders: &[PathBuf],
        current_folder: Option<&Path>,
    ) -> Self {
        let mut seen = HashSet::new();
        let mut entries = Vec::new();
        let mut recent_count = 0;
        for (path, depth, is_recent) in recent_folders
            .into_iter()
            .map(|p| (p, 0, true))
            .chain(indexed_folders.into_iter().map(|(p, d)| (p, d, false)))
        {
            if (is_recent && recent_count >= 5)
                || !library_roots.iter().any(|root| path.starts_with(root))
                || disabled_folders.iter().any(|dir| path.starts_with(dir))
                || !seen.insert((is_recent, path.clone()))
            {
                continue;
            }
            let Some((name, trail)) = routing_folder_labels(&path, library_roots) else {
                continue;
            };
            let entry = FolderEntry {
                name_key: name.to_lowercase(),
                key: format!("{trail} {name}").to_lowercase(),
                name,
                trail,
                is_current: Some(path.as_path()) == current_folder,
                depth,
                path,
                is_recent,
            };
            recent_count += usize::from(is_recent);
            entries.push(entry);
        }
        Self(entries)
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn search(&self, query: &str) -> Vec<&FolderEntry> {
        let query = query.trim().to_lowercase();
        let words: Vec<_> = query
            .split(|c: char| c.is_whitespace() || matches!(c, '/' | '›' | '>'))
            .filter(|word| !word.is_empty())
            .collect();
        if query.is_empty() {
            return self.0.iter().collect();
        }
        let mut ranked = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
        let mut seen = HashSet::new();
        for entry in &self.0 {
            if !seen.insert(&entry.path) {
                continue;
            }
            let rank = if entry.name_key == query {
                0
            } else if entry.name_key.starts_with(&query) {
                1
            } else if words.iter().all(|word| entry.name_key.contains(word)) {
                2
            } else if words.iter().all(|word| entry.key.contains(word)) {
                3
            } else {
                continue;
            };
            ranked[rank].push(entry);
        }
        ranked.into_iter().flatten().collect()
    }
}

type Pick = Rc<RefCell<Option<Box<dyn FnOnce(PathBuf)>>>>;

struct Finder {
    window: glib::WeakRef<SharprWindow>,
    model: FolderPickerModel,
    shown: RefCell<Vec<PathBuf>>,
    entry: gtk4::SearchEntry,
    list: gtk4::ListBox,
    scroll: gtk4::ScrolledWindow,
    note: gtk4::Label,
    accept: gtk4::Button,
    pick: Pick,
}

impl Finder {
    fn show_matches(&self) {
        let found = self.model.search(&self.entry.text());
        while let Some(row) = self.list.row_at_index(0) {
            self.list.remove(&row);
        }
        let tree = self.entry.text().trim().is_empty();
        let recent = found.iter().take_while(|e| e.is_recent).count();
        let mut paths = Vec::new();
        // GTK headers have no row index, so arrows and page keys always land on folders.
        self.list.set_header_func(move |item, _| {
            let index = item.index() as usize;
            if tree && recent > 0 && (index == 0 || index == recent) {
                let label = gtk4::Label::new(Some(if index == 0 {
                    "RECENT"
                } else {
                    "LIBRARY FOLDERS"
                }));
                label.set_xalign(0.);
                label.add_css_class("sharpr-folder-section");
                item.set_header(Some(&label));
            } else {
                item.set_header(None::<&gtk4::Widget>);
            }
        });
        const SEARCH_SHOWN: usize = 200;
        let shown_slice = if tree || found.len() <= SEARCH_SHOWN {
            found.as_slice()
        } else {
            &found[..SEARCH_SHOWN]
        };
        for entry in shown_slice {
            self.list.append(&row(entry, tree));
            paths.push(entry.path.clone());
        }
        self.shown.replace(paths);
        self.list.select_row(self.list.row_at_index(0).as_ref());
        self.scroll.vadjustment().set_value(0.0);
        self.accept.set_sensitive(!found.is_empty());
        let recent = found.iter().filter(|e| e.is_recent).count();
        let total = found.iter().map(|e| &e.path).collect::<HashSet<_>>().len();
        let count = if !tree && total > SEARCH_SHOWN {
            format!("{SEARCH_SHOWN} of {total} folders · type to narrow")
        } else if total == 1 {
            "1 folder".to_owned()
        } else {
            format!("{total} folders")
        };
        self.note.set_text(&format!("{count} · {recent} recent"));
    }

    fn finish(&self, path: PathBuf) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let Some(pick) = self.pick.take() else { return };
        window.close_sheet();
        window.record_recent_folder(&path);
        pick(path);
    }

    fn open_selected(&self) {
        let path = self
            .list
            .selected_row()
            .and_then(|row| self.shown.borrow().get(row.index() as usize).cloned());
        if let Some(path) = path {
            self.finish(path);
        }
    }
    fn move_by(&self, step: i32) {
        let last = self.shown.borrow().len() as i32 - 1;
        if last < 0 {
            return;
        }
        let at = self.list.selected_row().map_or(-1, |row| row.index());
        let target = (at + step).clamp(0, last);
        let Some(row) = self.list.row_at_index(target) else {
            return;
        };
        self.list.select_row(Some(&row));
        // The entry keeps the focus, so the list is scrolled by hand.
        if target == 0 {
            self.scroll.vadjustment().set_value(0.0);
        } else if let Some(bounds) = row.compute_bounds(&self.list) {
            let adjustment = self.scroll.vadjustment();
            let top = f64::from(bounds.y());
            adjustment.clamp_page(top, top + f64::from(bounds.height()));
        }
        self.entry.announce(
            &row_text(&row),
            gtk4::AccessibleAnnouncementPriority::Medium,
        );
    }
}
fn row_text(row: &gtk4::ListBoxRow) -> String {
    row.tooltip_text().unwrap_or_default().to_string()
}

fn row(candidate: &FolderEntry, tree: bool) -> gtk4::ListBoxRow {
    let line = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    if tree {
        line.set_margin_start(candidate.depth as i32 * 12);
    }
    let icon = gtk4::Image::from_icon_name("folder-symbolic");
    icon.set_pixel_size(14);
    line.append(&icon);
    let name = gtk4::Label::new(Some(&candidate.name));
    name.add_css_class("sharpr-row-title");
    name.set_ellipsize(gtk4::pango::EllipsizeMode::Middle);
    line.append(&name);
    if candidate.is_recent {
        let badge = gtk4::Label::new(Some("Recent"));
        badge.add_css_class("sharpr-folder-recent");
        line.append(&badge);
    }
    if candidate.is_current && !candidate.is_recent {
        let badge = gtk4::Label::new(Some("Current"));
        badge.add_css_class("sharpr-folder-current");
        line.append(&badge);
    }
    let place = gtk4::Label::new(Some(&candidate.trail));
    place.add_css_class("sharpr-row-subtitle");
    place.set_hexpand(true);
    place.set_xalign(1.0);
    // The nearest ancestors say the most.
    place.set_ellipsize(gtk4::pango::EllipsizeMode::Start);
    line.append(&place);
    let row = gtk4::ListBoxRow::new();
    row.set_child(Some(&line));
    row.set_focusable(false);
    let trail = if candidate.trail.is_empty() {
        candidate.name.clone()
    } else {
        format!("{} › {}", candidate.trail, candidate.name)
    };
    let text = format!("Folder: {trail}");
    row.set_tooltip_text(Some(&text));
    row.update_property(&[gtk4::accessible::Property::Label(&text)]);
    row
}

pub fn present(
    window: &SharprWindow,
    title: &str,
    accept_label: &str,
    current_folder: Option<PathBuf>,
    on_pick: impl FnOnce(PathBuf) + 'static,
) {
    let indexed = window.listed_routing_folders_with_depth();
    let recent = window.recent_routing_folders();
    let model = {
        let state = window.app_state();
        let state = state.borrow();
        FolderPickerModel::new(
            indexed,
            recent,
            &state.settings.library_roots(),
            &state.disabled_folders,
            current_folder.as_deref(),
        )
    };
    let root = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    root.set_width_request(560);
    let bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    bar.add_css_class("sharpr-sheet-bar");
    bar.append(&crate::ui::look::mode_word("FOLDER"));
    let entry = gtk4::SearchEntry::new();
    entry.set_hexpand(true);
    entry.set_valign(gtk4::Align::Center);
    entry.set_search_delay(0);
    entry.set_placeholder_text(Some("Filter library folders…"));
    entry.update_property(&[gtk4::accessible::Property::Label("Filter library folders")]);
    bar.append(&entry);
    let close = crate::ui::look::key_button("Close", &crate::ui::keys::cap("Escape"));
    close.set_tooltip_text(Some("Close (Esc)"));
    {
        let weak = window.downgrade();
        close.connect_clicked(move |_| {
            if let Some(win) = weak.upgrade() {
                win.close_sheet();
            }
        });
    }
    bar.append(&close);
    root.append(&bar);

    let list = gtk4::ListBox::new();
    list.add_css_class("sharpr-go-to");
    list.add_css_class("sharpr-folder-picker");
    let hint = gtk4::Label::new(Some(if model.is_empty() {
        "No indexed library folders yet — use Browse filesystem… below"
    } else {
        "No library folder matches"
    }));
    hint.add_css_class("sharpr-keys-footnote");
    hint.set_wrap(true);
    list.set_placeholder(Some(&hint));
    list.set_selection_mode(gtk4::SelectionMode::Browse);
    list.set_activate_on_single_click(true);
    list.update_property(&[gtk4::accessible::Property::Label("Library folders")]);
    // One height, whatever matches, so the sheet stays put while typing.
    let scroll = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vscrollbar_policy(gtk4::PolicyType::Automatic)
        .min_content_height(320)
        .max_content_height(320)
        .child(&list)
        .build();
    root.append(&scroll);
    let note = gtk4::Label::new(None);
    note.add_css_class("sharpr-keys-footnote");
    note.set_xalign(0.0);
    let foot = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    foot.add_css_class("sharpr-folder-picker-foot");
    note.set_hexpand(true);
    note.set_ellipsize(gtk4::pango::EllipsizeMode::End);
    foot.append(&note);
    let browse = gtk4::Button::with_label("Browse filesystem…");
    browse.set_widget_name("folder-picker-browse");
    foot.append(&browse);
    let accept = gtk4::Button::with_label(accept_label);
    accept.add_css_class("suggested-action");
    foot.append(&accept);
    root.append(&foot);

    let finder = Rc::new(Finder {
        window: window.downgrade(),
        model,
        accept: accept.clone(),
        pick: Rc::new(RefCell::new(Some(Box::new(on_pick)))),
        shown: RefCell::default(),
        entry: entry.clone(),
        list: list.clone(),
        scroll,
        note,
    });
    finder.show_matches();
    {
        let finder = Rc::downgrade(&finder);
        accept.connect_clicked(move |_| {
            if let Some(finder) = finder.upgrade() {
                finder.open_selected();
            }
        });
    }
    {
        let weak = Rc::downgrade(&finder);
        let title = title.to_owned();
        browse.connect_clicked(move |_| {
            let Some(finder) = weak.upgrade() else { return };
            let Some(window) = finder.window.upgrade() else {
                return;
            };
            let dialog = gtk4::FileDialog::new();
            dialog.set_title(&title);
            dialog.set_modal(true);
            if let Some(dir) = &current_folder {
                dialog.set_initial_folder(Some(&gio::File::for_path(dir)));
            }
            let weak = weak.clone();
            dialog.select_folder(Some(&window), None::<&gio::Cancellable>, move |result| {
                if let (Some(finder), Some(path)) =
                    (weak.upgrade(), result.ok().and_then(|file| file.path()))
                {
                    if finder.entry.is_mapped() {
                        finder.finish(path);
                    }
                }
            });
        });
    }
    // The widgets' own handlers hold the finder weakly; the sheet's key
    // handler keeps it until the sheet closes.
    {
        let finder = Rc::downgrade(&finder);
        entry.connect_changed(move |_| {
            if let Some(finder) = finder.upgrade() {
                finder.show_matches();
            }
        });
    }
    {
        let finder = Rc::downgrade(&finder);
        entry.connect_activate(move |_| {
            if let Some(finder) = finder.upgrade() {
                finder.open_selected();
            }
        });
    }
    {
        let finder = Rc::downgrade(&finder);
        list.connect_row_activated(move |list, row| {
            if let Some(finder) = finder.upgrade() {
                list.select_row(Some(row));
                finder.open_selected();
            }
        });
    }
    {
        let keys = gtk4::EventControllerKey::new();
        keys.set_name(Some("folder-picker-navigation"));
        keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
        let finder = Rc::downgrade(&finder);
        keys.connect_key_pressed(move |_, key, _, modifiers| {
            let Some(finder) = finder.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if modifiers.intersects(
                gdk4::ModifierType::CONTROL_MASK
                    | gdk4::ModifierType::ALT_MASK
                    | gdk4::ModifierType::SHIFT_MASK,
            ) {
                return glib::Propagation::Proceed;
            }
            match key {
                gdk4::Key::Down | gdk4::Key::KP_Down => finder.move_by(1),
                gdk4::Key::Up | gdk4::Key::KP_Up => finder.move_by(-1),
                gdk4::Key::Page_Down | gdk4::Key::KP_Page_Down => finder.move_by(10),
                gdk4::Key::Page_Up | gdk4::Key::KP_Page_Up => finder.move_by(-10),
                _ => return glib::Propagation::Proceed,
            }
            glib::Propagation::Stop
        });
        entry.add_controller(keys);
    }
    // A search entry keeps Escape for itself; here it closes the sheet.
    {
        let weak = window.downgrade();
        entry.connect_stop_search(move |_| {
            if let Some(win) = weak.upgrade() {
                win.close_sheet();
            }
        });
    }
    let mut sheet = Sheet::new(NAME, title, &root);
    sheet.initial_focus = Some(entry.upcast());
    sheet.close_on_backdrop = true;
    sheet.on_key = Some(Rc::new(move |_, _| {
        let _keep = &finder;
        glib::Propagation::Proceed
    }));
    window.push_sheet(sheet);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(PathBuf::from).collect()
    }

    fn model(indexed: &[&str], recent: &[&str]) -> FolderPickerModel {
        FolderPickerModel::new(
            paths(indexed)
                .into_iter()
                .map(|p| {
                    let depth = p.components().count() as u32 - 2;
                    (p, depth)
                })
                .collect(),
            paths(recent),
            &paths(&["/Pictures"]),
            &paths(&["/Pictures/Hidden"]),
            Some(Path::new("/Pictures/Here")),
        )
    }

    #[test]
    fn recents_leave_the_complete_sidebar_tree_in_place() {
        let indexed = [
            "/Pictures/Here",
            "/Pictures/B",
            "/Pictures/A",
            "/Pictures/C",
            "/Pictures/C",
        ];
        let picker = model(&indexed, &["/Pictures/A", "/Pictures/B", "/Pictures/A"]);
        assert_eq!(
            picker
                .search("  ")
                .iter()
                .map(|e| (e.name.as_str(), e.is_recent))
                .collect::<Vec<_>>(),
            [
                ("A", true),
                ("B", true),
                ("Here", false),
                ("B", false),
                ("A", false),
                ("C", false)
            ]
        );
        assert!(picker.search("")[2].is_current);
        assert_eq!(picker.search("a").len(), 1);
        assert_eq!(picker.search("here")[0].name, "Here");
        assert_eq!(
            model(&indexed, &["/Pictures/Here"]).search("")[0].name,
            "Here"
        );
    }

    #[test]
    fn disabled_subtrees_and_outside_paths_never_appear() {
        let picker = model(
            &[
                "/Pictures/Hidden",
                "/Pictures/Hidden/X",
                "/Pictures/Hidden2",
                "/Pictures-old",
            ],
            &["/Pictures/Hidden/Y", "/Other"],
        );
        assert_eq!(picker.len(), 1);
        assert_eq!(picker.search("")[0].name, "Hidden2");
    }

    #[test]
    fn words_span_ancestors_and_names_win_before_recency() {
        let picker = model(
            &[
                "/Pictures/Wallpapers/Land",
                "/Pictures/Wall art",
                "/Pictures/Wall",
                "/Pictures/Nature/Alps",
                "/Pictures/Sidewall land",
            ],
            &["/Pictures/Wallpaper/B", "/Pictures/Wallpaper/A"],
        );
        assert_eq!(picker.search("WALL land")[0].name, "Sidewall land");
        assert_eq!(picker.search("wall land")[1].name, "Land");
        assert_eq!(
            picker
                .search("wall")
                .iter()
                .map(|e| e.name.as_str())
                .collect::<Vec<_>>(),
            ["Wall", "Wall art", "Sidewall land", "B", "A", "Land"]
        );
        for query in ["nature/alps", "NATURE › Alps", "nature>alps"] {
            assert_eq!(picker.search(query)[0].name, "Alps");
        }
        assert!(picker.search("ocean").is_empty());
    }

    #[test]
    fn same_names_have_distinct_root_relative_trails() {
        let picker = model(&["/Pictures/West/Alps", "/Pictures/East/Alps"], &[]);
        let found = picker.search("alps");
        assert_eq!(found[0].trail, "Pictures › West");
        assert_eq!(found[1].trail, "Pictures › East");
    }

    #[test]
    fn empty_library_has_no_selection() {
        let picker = model(&[], &[]);
        assert!(picker.is_empty());
        assert!(picker.search("").is_empty());
        assert!(picker.search("here").is_empty());
    }
}
