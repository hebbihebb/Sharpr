//! The virtualized candidate row and its visible-thumbnail requests (D29),
//! centred under the images with the remaining count beside it (D45).
//! Hovering or focusing a thumbnail shows its L and R halves, which send it
//! to that side; there is no standing Replace target.
use super::*;
use crate::model::ImageEntry;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

/// A thumbnail row's width: the 96 px picture, the card's 4 px padding and
/// 1 px border, and the row's 2 px padding (`style.css`).
const ROW_WIDTH: i32 = 128 + 2 * (4 + 1 + 2);

pub(crate) struct CandidateStrip {
    pub root: gtk4::Box,
    pub list: gtk4::ListView,
    pub store: gtk4::gio::ListStore,
    pub scroll: gtk4::ScrolledWindow,
    entries: RefCell<Vec<(usize, CompareCandidate)>>,
    rows: RefCell<Vec<glib::WeakRef<gtk4::ListItem>>>,
    textures: RefCell<HashMap<String, gdk4::Texture>>,
    pending: RefCell<HashSet<String>>,
    requests: RefCell<Option<async_channel::Sender<CompareSource>>>,
    generation: Arc<AtomicU64>,
    visible_stamp: Cell<Option<(u64, i32, u32)>>,
    visible_dirty: Cell<bool>,
}

impl Default for CandidateStrip {
    fn default() -> Self {
        let store = gtk4::gio::ListStore::new::<ImageEntry>();
        let selection = gtk4::NoSelection::new(Some(store.clone()));
        let list = gtk4::ListView::new(Some(selection), None::<gtk4::ListItemFactory>);
        list.set_orientation(gtk4::Orientation::Horizontal);
        // Only the halves act on a click; Enter (or a double-click) sends
        // the thumbnail to the right, as the old default target did.
        list.set_single_click_activate(false);
        Self {
            root: gtk4::Box::new(gtk4::Orientation::Horizontal, 12),
            list,
            store,
            scroll: gtk4::ScrolledWindow::new(),
            entries: RefCell::new(Vec::new()),
            rows: RefCell::new(Vec::new()),
            textures: RefCell::new(HashMap::new()),
            pending: RefCell::new(HashSet::new()),
            requests: RefCell::new(None),
            generation: Arc::new(AtomicU64::new(0)),
            visible_stamp: Cell::new(None),
            visible_dirty: Cell::new(true),
        }
    }
}

impl CandidateStrip {
    pub fn build(&self, page: &ComparePage, counter: &gtk4::Label) {
        self.root.add_css_class("compare-candidates");
        self.root.set_margin_start(12);
        self.root.set_margin_end(12);
        self.root.set_margin_top(4);
        self.root.set_margin_bottom(4);
        // Centred under the images; wider than the page, it scrolls.
        self.root.set_halign(gtk4::Align::Center);
        let scroll = &self.scroll;
        scroll.set_policy(gtk4::PolicyType::Automatic, gtk4::PolicyType::Never);
        scroll.set_propagate_natural_width(true);
        scroll.set_min_content_height(94);
        scroll.set_child(Some(&self.list));
        self.root.append(scroll);
        counter.add_css_class("numeric");
        counter.add_css_class("sharpr-compare-count");
        counter.set_valign(gtk4::Align::Center);
        self.root.append(counter);
        self.list
            .update_property(&[gtk4::accessible::Property::Label("Compare candidates")]);

        let factory = gtk4::SignalListItemFactory::new();
        let weak = page.downgrade();
        factory.connect_setup(move |_, item| {
            let (Some(page), Some(item)) = (weak.upgrade(), item.downcast_ref::<gtk4::ListItem>())
            else {
                return;
            };
            let card = gtk4::Box::new(gtk4::Orientation::Vertical, 3);
            card.add_css_class("compare-candidate");
            let overlay = gtk4::Overlay::new();
            let picture = gtk4::Picture::new();
            crate::ui::look::thumbnail_feedback(&picture);
            picture.set_size_request(96, 60);
            picture.set_can_shrink(true);
            picture.set_content_fit(gtk4::ContentFit::Contain);
            overlay.set_child(Some(&picture));
            // The halves come before the badge, which `update_row` finds
            // as the overlay's last child.
            let halves = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
            halves.set_homogeneous(true);
            halves.add_css_class("compare-halves");
            for slot in 0..MAX_COMPARE_SLOTS {
                let half = gtk4::Button::new();
                half.add_css_class("flat");
                half.add_css_class("compare-half");
                half.set_focusable(false);

                let page = page.downgrade();
                let row = item.downgrade();
                half.connect_clicked(move |_| {
                    let (Some(page), Some(row)) = (page.upgrade(), row.upgrade()) else {
                        return;
                    };
                    let number = page.imp().candidates.number_at(row.position());
                    if let Some(number) = number {
                        page.choose_slot(slot, number);
                    }
                });
                halves.append(&half);
            }
            overlay.add_overlay(&halves);
            let badge = gtk4::Label::new(None);
            badge.add_css_class("compare-side");
            badge.set_can_target(false);
            badge.set_halign(gtk4::Align::End);
            badge.set_valign(gtk4::Align::Start);
            overlay.add_overlay(&badge);
            card.append(&overlay);
            let label = gtk4::Label::new(None);
            label.set_ellipsize(gtk4::pango::EllipsizeMode::Middle);
            label.set_width_chars(14);
            label.set_max_width_chars(18);
            label.add_css_class("sharpr-provenance-badge");
            card.append(&label);
            item.set_child(Some(&card));
            page.imp()
                .candidates
                .rows
                .borrow_mut()
                .push(item.downgrade());
        });
        let weak = page.downgrade();
        factory.connect_bind(move |_, item| {
            let (Some(page), Some(item)) = (weak.upgrade(), item.downcast_ref::<gtk4::ListItem>())
            else {
                return;
            };
            page.imp().candidates.update_row(&page, item);
            page.imp().candidates.visible_dirty.set(true);
        });
        self.list.set_factory(Some(&factory));
        let weak = page.downgrade();
        self.list.connect_activate(move |_, position| {
            let Some(page) = weak.upgrade() else { return };
            if let Some(number) = page.imp().candidates.number_at(position) {
                page.choose(Side::Right, number);
            }
        });
    }

    /// One serial worker per Compare session, fed only by visible rows. It uses
    /// the existing cache/decoder and never changes the filmstrip's scheduler.
    pub fn start(&self, page: &ComparePage) {
        self.clear();
        let generation = self.generation.load(Ordering::Relaxed);
        let (request_tx, rx) = crate::thumbnails::worker::visible_requests(
            |source: CompareSource| {
                let result = match &source {
                    CompareSource::File(path) => {
                        crate::thumbnails::worker::generate_thumbnail(path)
                            .map(|r| (r.width as i32, r.height as i32, r.rgba_bytes))
                    }
                    CompareSource::Staged { .. } => decode_source(&source, Tier::Preview, 192)
                        .ok()
                        .map(|r| (r.width, r.height, r.pixels)),
                };
                (source.cache_key(), result)
            },
            self.generation.clone(),
            generation,
        );
        *self.requests.borrow_mut() = Some(request_tx);
        let weak = page.downgrade();
        glib::timeout_add_local(std::time::Duration::from_millis(40), move || {
            let Some(page) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let strip = &page.imp().candidates;
            if strip.generation.load(Ordering::Relaxed) != generation {
                return glib::ControlFlow::Break;
            }
            strip.request_visible();
            glib::ControlFlow::Continue
        });
        let weak = page.downgrade();
        glib::MainContext::default().spawn_local(async move {
            while let Ok((path, result)) = rx.recv().await {
                let Some(page) = weak.upgrade() else { return };
                let strip = &page.imp().candidates;
                if strip.generation.load(Ordering::Relaxed) != generation {
                    return;
                }
                strip.pending.borrow_mut().remove(&path);
                if let Some((width, height, bytes)) = result {
                    let texture = gdk4::MemoryTexture::new(
                        width,
                        height,
                        gdk4::MemoryFormat::R8g8b8a8,
                        &glib::Bytes::from_owned(bytes),
                        width as usize * 4,
                    )
                    .upcast::<gdk4::Texture>();
                    strip.textures.borrow_mut().insert(path, texture);
                    strip.update_rows(&page);
                }
            }
        });
    }

    pub fn clear(&self) {
        self.generation.fetch_add(1, Ordering::Relaxed);
        self.requests.borrow_mut().take();
        self.pending.borrow_mut().clear();
        self.textures.borrow_mut().clear();
        self.entries.borrow_mut().clear();
        self.visible_stamp.set(None);
        self.visible_dirty.set(true);
        self.store.remove_all();
    }

    pub fn sync(&self, page: &ComparePage, knockout: &Knockout) {
        let entries: Vec<_> = knockout
            .candidates()
            .into_iter()
            .filter_map(|(i, _)| Some((i, knockout.candidate(i)?.clone())))
            .collect();
        if *self.entries.borrow() != entries {
            // Never remove a focused row (ui-gtk.md): let go first, and give
            // the focus back to the same image, or its neighbour, on idle.
            let refocus = self.has_keyboard_focus().then(|| {
                let number = self.focused_number();
                let position = number
                    .and_then(|n| self.entries.borrow().iter().position(|(m, _)| *m == n))
                    .unwrap_or(0);
                (number, position)
            });
            if refocus.is_some() {
                if let Some(root) = self.list.root() {
                    root.set_focus(None::<&gtk4::Widget>);
                }
            }
            let rows: Vec<_> = entries
                .iter()
                .map(|(_, path)| ImageEntry::new(path.source.origin_path().to_owned()))
                .collect();
            // A list view asks for far more width than its rows; as wide as
            // the thumbnails, the strip centres, and wider it scrolls.
            self.scroll
                .set_max_content_width(ROW_WIDTH * entries.len() as i32);
            *self.entries.borrow_mut() = entries;
            self.store.splice(0, self.store.n_items(), &rows);
            self.visible_dirty.set(true);
            if let Some((number, position)) = refocus {
                let page = page.downgrade();
                glib::idle_add_local_once(move || {
                    let Some(page) = page.upgrade() else { return };
                    page.imp().candidates.refocus(&page, number, position);
                });
            }
        }
        // With two left there is nothing to swap in (D45).
        self.root.set_visible(knockout.remaining() >= 3);
        self.update_rows(page);
    }

    /// After a rebuild: the focus back on the row showing image `number`,
    /// else the one now at `position`, else the canvas when the row has
    /// gone. Leaves it alone if something took the focus meanwhile.
    fn refocus(&self, page: &ComparePage, number: Option<usize>, position: usize) {
        if self.list.root().is_none_or(|root| root.focus().is_some()) {
            return;
        }
        let target = {
            let entries = self.entries.borrow();
            number
                .and_then(|n| entries.iter().position(|(m, _)| *m == n))
                .or_else(|| (!entries.is_empty()).then(|| position.min(entries.len() - 1)))
        };
        match target {
            Some(target) if self.root.is_visible() && self.list.is_mapped() => {
                self.list
                    .scroll_to(target as u32, gtk4::ListScrollFlags::FOCUS, None);
            }
            _ => {
                page.view().grab_focus();
            }
        }
    }

    /// The image number of the row at `position`.
    fn number_at(&self, position: u32) -> Option<usize> {
        self.entries
            .borrow()
            .get(position as usize)
            .map(|(number, _)| *number)
    }

    /// The image number of the thumbnail holding the keyboard focus.
    pub fn focused_number(&self) -> Option<usize> {
        let focus = self
            .list
            .root()
            .and_downcast::<gtk4::Window>()
            .and_then(|window| gtk4::prelude::GtkWindowExt::focus(&window))?;
        let position = self.rows.borrow().iter().find_map(|weak| {
            let item = weak.upgrade()?;
            let row = item.child()?.parent()?;
            (focus == row || focus.is_ancestor(&row)).then(|| item.position())
        })?;
        self.number_at(position)
    }

    /// The L or R half of the row at `position`, for tests.
    #[cfg(test)]
    pub fn half(&self, position: u32, side: Side) -> Option<gtk4::Button> {
        self.rows.borrow().iter().find_map(|weak| {
            let item = weak.upgrade()?;
            if item.position() != position {
                return None;
            }
            let overlay = item
                .child()?
                .first_child()
                .and_downcast::<gtk4::Overlay>()?;
            let halves = overlay.child()?.next_sibling()?;
            let half = match side {
                Side::Left => halves.first_child(),
                Side::Right => halves.first_child()?.next_sibling(),
            };
            half.and_downcast()
        })
    }

    pub fn has_keyboard_focus(&self) -> bool {
        self.list
            .root()
            .and_downcast::<gtk4::Window>()
            .and_then(|window| gtk4::prelude::GtkWindowExt::focus(&window))
            .is_some_and(|focus| focus == self.list || focus.is_ancestor(&self.list))
    }

    fn request(&self, source: &CompareSource) {
        let path = source.cache_key();
        if self.textures.borrow().contains_key(&path)
            || !self.pending.borrow_mut().insert(path.clone())
        {
            return;
        }
        if self
            .requests
            .borrow()
            .as_ref()
            .is_none_or(|tx| tx.try_send(source.clone()).is_err())
        {
            self.pending.borrow_mut().remove(&path);
        }
    }

    fn request_visible(&self) {
        let stamp = (
            self.scroll.hadjustment().value().to_bits(),
            self.scroll.width(),
            self.store.n_items(),
        );
        if self.visible_stamp.get() == Some(stamp) && !self.visible_dirty.replace(false) {
            return;
        }
        self.visible_stamp.set(Some(stamp));
        for weak in self.rows.borrow().iter() {
            let Some(item) = weak.upgrade() else { continue };
            let Some(card) = item.child() else { continue };
            let Some(bounds) = card.compute_bounds(&self.scroll) else {
                continue;
            };
            if bounds.width() > 0.0
                && bounds.x() + bounds.width() > 0.0
                && bounds.x() < self.scroll.width() as f32
            {
                if let Some((_, candidate)) = self.entries.borrow().get(item.position() as usize) {
                    self.request(&candidate.source);
                }
            }
        }
    }

    fn update_rows(&self, page: &ComparePage) {
        self.rows.borrow_mut().retain(|weak| {
            if let Some(item) = weak.upgrade() {
                self.update_row(page, &item);
                true
            } else {
                false
            }
        });
    }

    fn update_row(&self, page: &ComparePage, item: &gtk4::ListItem) {
        let entries = self.entries.borrow();
        let Some((_, candidate)) = entries.get(item.position() as usize) else {
            return;
        };
        let Some(card) = item.child() else { return };
        let overlay = card.first_child().and_downcast::<gtk4::Overlay>().unwrap();
        let picture = overlay.child().and_downcast::<gtk4::Picture>().unwrap();
        let badge = overlay.last_child().and_downcast::<gtk4::Label>().unwrap();
        let label = card.last_child().and_downcast::<gtk4::Label>().unwrap();
        let path = candidate.source.cache_key();
        let shown = page.imp().shown.borrow();
        let side = shown
            .iter()
            .position(|c| c.as_ref() == Some(candidate))
            .map_or("", |i| slot_label(i, shown[2].is_some()));
        if let Some(choices) = picture.next_sibling() {
            let mut child = choices.first_child();
            for (slot, visible) in shown.iter().enumerate() {
                let Some(button) = child.and_downcast::<gtk4::Button>() else {
                    break;
                };
                child = button.next_sibling();
                button.set_visible(visible.is_some());
                if visible.is_some() {
                    let key = slot_label(slot, shown[2].is_some());
                    let tip = match key {
                        "L" => "Show on the left (L)".into(),
                        "R" => "Show on the right (R)".into(),
                        _ => format!("Show in tile {key}"),
                    };
                    button.set_label(key);
                    button.set_tooltip_text(Some(&tip));
                    button.update_property(&[gtk4::accessible::Property::Label(&tip)]);
                }
            }
        }
        badge.set_text(side);
        badge.set_visible(!side.is_empty());
        if side.is_empty() {
            card.remove_css_class("compare-current");
        } else {
            card.add_css_class("compare-current");
        }
        picture.set_paintable(self.textures.borrow().get(&path));
        let title = format!("{} · {}", candidate.badge(), candidate.filename);
        label.set_text(&candidate.badge());
        card.set_tooltip_text(Some(&format!(
            "{title}\n{}",
            candidate.source.origin_path().display()
        )));
        card.update_property(&[gtk4::accessible::Property::Label(&format!(
            "{side} {title}"
        ))]);
    }
}
