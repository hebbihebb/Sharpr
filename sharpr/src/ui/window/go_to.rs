//! Go To (Ctrl+L): every folder, bucket and Workbench by name, in an
//! in-window sheet. It searches what the sidebar already lists, so opening
//! it and typing never touch the disk or the database. Each row says where
//! its place is, so places that share a name can be told apart.
use super::location::{trail_text, Place};
use super::*;
use crate::ui::sheet_host::Sheet;

pub(super) const NAME: &str = "go-to";
/// More rows than anyone reads; typing finds the rest.
const SHOWN: usize = 50;

/// A place the finder can offer.
struct Candidate {
    place: Place,
    name: String,
    /// Its ancestors, or nothing for a top-level place.
    above: String,
    name_key: String,
    /// The whole trail and the kind, which typed words may also match.
    key: String,
}

impl Candidate {
    fn new(place: Place, name: String, above: String) -> Self {
        Self {
            name_key: name.to_lowercase(),
            key: format!("{above} {name} {}", place.kind()).to_lowercase(),
            place,
            name,
            above,
        }
    }

    /// How well the typed words fit, lower is better; `None` when one of
    /// them is nowhere in the trail.
    fn rank(&self, query: &str, words: &[&str]) -> Option<u8> {
        if !words.iter().all(|word| self.key.contains(word)) {
            return None;
        }
        Some(if self.name_key == query {
            0
        } else if self.name_key.starts_with(query) {
            1
        } else if words.iter().all(|word| self.name_key.contains(word)) {
            2
        } else {
            3
        })
    }
}

/// The candidates that fit `typed`, best first, otherwise in their own
/// order. `nature/alps` reads as two words.
fn matches(candidates: &[Candidate], typed: &str) -> Vec<usize> {
    let query = typed.trim().to_lowercase();
    let words: Vec<&str> = query
        .split(|c: char| c.is_whitespace() || matches!(c, '/' | '›' | '>'))
        .filter(|word| !word.is_empty())
        .collect();
    let mut found: Vec<(u8, usize)> = candidates
        .iter()
        .enumerate()
        .filter_map(|(i, candidate)| Some((candidate.rank(&query, &words)?, i)))
        .collect();
    if !words.is_empty() {
        found.sort_by_key(|(rank, _)| *rank);
    }
    found.into_iter().map(|(_, i)| i).collect()
}

struct Finder {
    window: glib::WeakRef<SharprWindow>,
    candidates: Vec<Candidate>,
    /// The place of each row shown.
    shown: RefCell<Vec<Place>>,
    entry: gtk4::SearchEntry,
    list: gtk4::ListBox,
    scroll: gtk4::ScrolledWindow,
    note: gtk4::Label,
}

impl Finder {
    fn show_matches(&self) {
        let found = matches(&self.candidates, self.entry.text().as_str());
        while let Some(row) = self.list.first_child() {
            self.list.remove(&row);
        }
        let mut places = Vec::new();
        for &i in found.iter().take(SHOWN) {
            let candidate = &self.candidates[i];
            self.list.append(&row(candidate));
            places.push(candidate.place.clone());
        }
        self.shown.replace(places);
        self.list.select_row(self.list.row_at_index(0).as_ref());
        self.scroll.vadjustment().set_value(0.0);
        let total = found.len();
        self.note.set_text(&match total {
            0 if self.candidates.is_empty() => "Nothing is listed yet".to_owned(),
            0 => "No folder, bucket or Edit Bench matches".to_owned(),
            1 => "1 place".to_owned(),
            _ if total > SHOWN => format!("{SHOWN} of {total} places · type to narrow"),
            _ => format!("{total} places"),
        });
    }

    fn move_by(&self, step: i32) {
        let last = self.shown.borrow().len() as i32 - 1;
        if last < 0 {
            return;
        }
        let at = self.list.selected_row().map_or(-1, |row| row.index());
        let Some(row) = self.list.row_at_index((at + step).clamp(0, last)) else {
            return;
        };
        self.list.select_row(Some(&row));
        // The entry keeps the focus, so the list is scrolled by hand.
        if let Some(bounds) = row.compute_bounds(&self.list) {
            let adjustment = self.scroll.vadjustment();
            let top = f64::from(bounds.y());
            adjustment.clamp_page(top, top + f64::from(bounds.height()));
        }
        self.entry.announce(
            &row_text(&row),
            gtk4::AccessibleAnnouncementPriority::Medium,
        );
    }

    fn open_selected(&self) {
        let place = self
            .list
            .selected_row()
            .and_then(|row| self.shown.borrow().get(row.index() as usize).cloned());
        let (Some(place), Some(window)) = (place, self.window.upgrade()) else {
            return;
        };
        window.close_sheet();
        window.go_to(&place);
    }
}

fn row_text(row: &gtk4::ListBoxRow) -> String {
    row.tooltip_text().unwrap_or_default().to_string()
}

fn row(candidate: &Candidate) -> gtk4::ListBoxRow {
    let line = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    let icon = gtk4::Image::from_icon_name(candidate.place.icon());
    icon.set_pixel_size(14);
    line.append(&icon);
    let name = gtk4::Label::new(Some(&candidate.name));
    name.add_css_class("sharpr-row-title");
    name.set_ellipsize(gtk4::pango::EllipsizeMode::Middle);
    line.append(&name);
    let place = gtk4::Label::new(Some(&candidate.above));
    place.add_css_class("sharpr-row-subtitle");
    place.set_hexpand(true);
    place.set_xalign(1.0);
    // The nearest ancestors say the most.
    place.set_ellipsize(gtk4::pango::EllipsizeMode::Start);
    line.append(&place);
    let row = gtk4::ListBoxRow::new();
    row.set_child(Some(&line));
    row.set_focusable(false);
    let trail = if candidate.above.is_empty() {
        candidate.name.clone()
    } else {
        format!("{} › {}", candidate.above, candidate.name)
    };
    let text = format!("{}: {trail}", candidate.place.kind());
    row.set_tooltip_text(Some(&text));
    row.update_property(&[gtk4::accessible::Property::Label(&text)]);
    row
}

impl SharprWindow {
    /// Everywhere the finder can go: the places visited most recently, then
    /// buckets, Workbenches and folders.
    fn go_to_candidates(&self) -> Vec<Candidate> {
        let here = self.current_place();
        let mut places = self.recent_places();
        let mut trails = HashMap::new();
        let recent_buckets: std::collections::HashSet<_> = places
            .iter()
            .filter_map(|p| match p {
                Place::Bucket(id) => Some(*id),
                _ => None,
            })
            .collect();
        visit_collection_paths(
            &self.imp().state.borrow().collections,
            " › ",
            |bucket, above, _| {
                trails.insert(bucket.id, (bucket.name.clone(), above.to_owned()));
                if !recent_buckets.contains(&bucket.id) {
                    places.push(Place::Bucket(bucket.id));
                }
            },
        );
        let benches = self.listed_workbenches();
        for bench in &benches {
            let place = Place::Workbench(bench.id);
            if !places.contains(&place) {
                places.push(place);
            }
        }
        // A named Workbench's own folder opens as the Workbench: listed once.
        // The Work folder opens as a folder, so it stays beside Edit Bench.
        let mut seen: std::collections::HashSet<PathBuf> = places
            .iter()
            .filter_map(|place| match place {
                Place::Folder(path) => Some(path.clone()),
                _ => None,
            })
            .chain(
                benches
                    .iter()
                    .map(|bench| bench.folder.path.clone())
                    .filter(|path| self.workbench_at_folder(path).is_some()),
            )
            .collect();
        let folders = self
            .imp()
            .sidebar
            .borrow()
            .as_ref()
            .map(SidebarPane::listed_folders)
            .unwrap_or_default();
        places.extend(
            folders
                .into_iter()
                .filter(|path| seen.insert(path.clone()))
                .map(Place::Folder),
        );
        // The open place goes last: it is found by name, not offered.
        if let Some(at) = places.iter().position(|place| Some(place) == here.as_ref()) {
            let place = places.remove(at);
            places.push(place);
        }
        places
            .into_iter()
            .filter_map(|place| {
                if let Place::Bucket(id) = place {
                    let (name, above) = trails.remove(&id)?;
                    return Some(Candidate::new(place, name, above));
                }
                let mut crumbs = self.crumbs_of(&place);
                let name = crumbs.pop()?.label;
                Some(Candidate::new(place, name, trail_text(&crumbs)))
            })
            .collect()
    }

    pub(super) fn present_go_to(&self) {
        if !self.browse_live() {
            return;
        }
        let root = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        root.set_width_request(560);
        let bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        bar.add_css_class("sharpr-sheet-bar");
        bar.append(&crate::ui::look::mode_word("GO TO"));
        let entry = gtk4::SearchEntry::new();
        entry.set_hexpand(true);
        entry.set_valign(gtk4::Align::Center);
        entry.set_search_delay(0);
        entry.set_placeholder_text(Some("Folder, bucket or Edit Bench"));
        entry.update_property(&[gtk4::accessible::Property::Label(
            "Find a folder, bucket or Edit Bench",
        )]);
        bar.append(&entry);
        let close = crate::ui::look::key_button("Close", &crate::ui::keys::cap("Escape"));
        close.set_tooltip_text(Some("Close (Esc)"));
        {
            let weak = self.downgrade();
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
        list.set_selection_mode(gtk4::SelectionMode::Browse);
        list.set_activate_on_single_click(true);
        list.update_property(&[gtk4::accessible::Property::Label("Places")]);
        // One height, whatever matches, so the sheet stays put while typing.
        let scroll = gtk4::ScrolledWindow::builder()
            .hscrollbar_policy(gtk4::PolicyType::Never)
            .vscrollbar_policy(gtk4::PolicyType::Automatic)
            .min_content_height(340)
            .max_content_height(340)
            .child(&list)
            .build();
        root.append(&scroll);
        let note = gtk4::Label::new(None);
        note.add_css_class("sharpr-keys-footnote");
        note.set_xalign(0.0);
        root.append(&note);

        let finder = Rc::new(Finder {
            window: self.downgrade(),
            candidates: self.go_to_candidates(),
            shown: RefCell::default(),
            entry: entry.clone(),
            list: list.clone(),
            scroll,
            note,
        });
        finder.show_matches();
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
            let weak = self.downgrade();
            entry.connect_stop_search(move |_| {
                if let Some(win) = weak.upgrade() {
                    win.close_sheet();
                }
            });
        }
        let mut sheet = Sheet::new(NAME, "Go To", &root);
        sheet.initial_focus = Some(entry.upcast());
        sheet.close_on_backdrop = true;
        sheet.on_key = Some(Rc::new(move |_, _| {
            let _keep = &finder;
            glib::Propagation::Proceed
        }));
        self.present_sheet(sheet);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(candidates: &[Candidate], typed: &str) -> Vec<String> {
        matches(candidates, typed)
            .into_iter()
            .map(|i| format!("{}/{}", candidates[i].above, candidates[i].name))
            .collect()
    }

    #[test]
    fn the_name_counts_most_and_the_trail_tells_twins_apart() {
        let candidate = |id, above: &str, name: &str| {
            Candidate::new(Place::Bucket(id), name.into(), above.into())
        };
        let candidates = [
            candidate(1, "Mountains", "Lakes"),
            candidate(2, "Nature", "Old Mountains"),
            candidate(3, "Nature", "Mountains"),
            candidate(4, "Posters", "Mountains"),
            candidate(5, "Nature", "Mountains at Dusk"),
        ];
        assert_eq!(
            names(&candidates, "mountains"),
            [
                "Nature/Mountains",
                "Posters/Mountains",
                "Nature/Mountains at Dusk",
                "Nature/Old Mountains",
                "Mountains/Lakes",
            ]
        );
        assert_eq!(names(&candidates, "post MOUNT"), ["Posters/Mountains"]);
        assert_eq!(
            names(&candidates, "posters/mountains"),
            ["Posters/Mountains"]
        );
        assert_eq!(names(&candidates, "bucket lakes"), ["Mountains/Lakes"]);
        assert!(names(&candidates, "folder").is_empty());
        // Nothing typed: the order they came in.
        assert_eq!(matches(&candidates, "  "), [0, 1, 2, 3, 4]);
    }
}
