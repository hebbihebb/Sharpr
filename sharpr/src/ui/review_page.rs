//! The review: what a batch on the AI server brought back, one result at a
//! time beside the picture it was made from. K keeps it, X drops it, and
//! nothing in the folders changes before "Save kept". The answers are kept,
//! so a review can be finished another day.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use gtk4::prelude::*;

use crate::edit::format;
use crate::edit::recipe::Recipe;
use crate::edit::vault::{Mark, SaveError, Saved, Standing, Vault};
use crate::ui::compare_view::{CompareView, Mode};
use crate::ui::look;
use crate::ui::receipt::{Receipt, ReceiptKey};
use crate::ui::window::mode_header::ModeControls;
use crate::ui::window::{SharprWindow, SidePanels};

/// Enough for a 4K screen; more would only take longer.
const EDGE: u32 = 4096;

#[derive(Clone, Debug, PartialEq)]
struct Item {
    record: String,
    path: PathBuf,
    version: String,
    label: String,
    mark: Mark,
    made: i64,
}

type Picture = (gdk4::Texture, (u32, u32));

struct Page {
    window: glib::WeakRef<SharprWindow>,
    vault: Arc<Vault>,
    root: gtk4::Box,
    view: CompareView,
    items: RefCell<Vec<Item>>,
    at: Cell<usize>,
    /// Both sides of an item, by its version.
    held: RefCell<HashMap<String, [Option<Picture>; 2]>>,
    wanted: Arc<AtomicU64>,
    /// Answers are written in order, off the GTK thread.
    marks: std::sync::mpsc::Sender<(String, String, Mark)>,
    title: gtk4::Label,
    count: gtk4::Label,
    facts: gtk4::Label,
    answer: gtk4::Label,
    keep: gtk4::Button,
    drop: gtk4::Button,
    save: gtk4::Button,
    save_label: gtk4::Label,
    dots: gtk4::Box,
    busy: Cell<bool>,
    closed: Cell<bool>,
    panels: Cell<Option<SidePanels>>,
}

/// The open review, for the window and tests.
#[derive(Clone)]
pub struct ReviewSession(Rc<Page>);

fn name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

/// Everything waiting, oldest batch first.
fn collect(vault: &Vault, disabled: &[PathBuf]) -> Vec<Item> {
    let mut items: Vec<Item> = vault
        .in_review(disabled)
        .into_iter()
        .map(|(record, version, mark)| Item {
            record: record.id,
            path: record.path,
            version: version.id,
            label: version.label,
            mark,
            made: version.made,
        })
        .collect();
    items.sort_by(|a, b| (a.made, &a.path).cmp(&(b.made, &b.path)));
    items
}

/// The picture's own size, then the screen copy's size and pixels.
type Shown = ((u32, u32), u32, u32, Vec<u8>);

fn read(file: &Path, recipe: &Recipe) -> Option<Shown> {
    let image = format::decode(&std::fs::read(file).ok()?).ok()?;
    let image = recipe.render(&image).ok()?;
    let size = (image.width(), image.height());
    let (w, h) = crate::visual_search::prepare::fit_within(size.0, size.1, EDGE);
    let image = if (w, h) == size {
        image
    } else {
        image.resize(w, h, image::imageops::FilterType::Triangle)
    };
    Some((size, w, h, image.into_rgba8().into_raw()))
}

/// Opens the review over the viewer, once its list has been read.
pub fn open(window: &SharprWindow, vault: Arc<Vault>) {
    let (tx, rx) = async_channel::bounded(1);
    let reading = vault.clone();
    let disabled = window.app_state().borrow().disabled_folders.clone();
    std::thread::spawn(move || {
        let _ = tx.send_blocking(collect(&reading, &disabled));
    });
    let weak = window.downgrade();
    glib::MainContext::default().spawn_local(async move {
        let Ok(items) = rx.recv().await else { return };
        let Some(window) = weak.upgrade() else { return };
        if items.is_empty() {
            window.add_receipt(Receipt::new("Nothing is waiting for a review"));
        } else if window.browse_live() && window.review_session().is_none() {
            show(&window, vault, items);
        }
    });
}

fn show(window: &SharprWindow, vault: Arc<Vault>, items: Vec<Item>) {
    let root = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    root.set_widget_name("review-page");
    let view = CompareView::default();
    view.set_mode(Mode::Split);
    root.append(&view);
    let foot = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    foot.add_css_class("sharpr-review-foot");
    let line = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
    let before = gtk4::Label::new(Some("Left: the picture now"));
    let facts = gtk4::Label::new(None);
    facts.add_css_class("numeric");
    facts.set_hexpand(true);
    facts.set_ellipsize(pango::EllipsizeMode::Middle);
    let answer = gtk4::Label::new(None);
    for quiet in [&before, &facts] {
        quiet.add_css_class("sharpr-edit-note");
    }
    line.append(&before);
    line.append(&facts);
    line.append(&answer);
    foot.append(&line);
    let dots = gtk4::Box::new(gtk4::Orientation::Horizontal, 3);
    dots.set_halign(gtk4::Align::Center);
    let dots_row = gtk4::ScrolledWindow::new();
    dots_row.set_policy(gtk4::PolicyType::External, gtk4::PolicyType::Never);
    dots_row.set_child(Some(&dots));
    foot.append(&dots_row);
    root.append(&foot);

    let controls = ModeControls::new();
    controls.start.append(&look::mode_word("REVIEW"));
    let title = gtk4::Label::new(None);
    title.add_css_class("sharpr-mode-source");
    title.set_ellipsize(pango::EllipsizeMode::Middle);
    title.set_max_width_chars(32);
    controls.start.append(&title);
    let count = gtk4::Label::new(None);
    count.add_css_class("sharpr-mode-meta");
    count.add_css_class("numeric");
    controls.center.append(&count);
    let drop = look::key_button("Drop", "X");
    let keep = look::key_button("Keep", "K");
    let save = gtk4::Button::new();
    let inside = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    let save_label = gtk4::Label::new(None);
    inside.append(&save_label);
    inside.append(&look::keycap("Ctrl+S"));
    save.set_child(Some(&inside));
    save.add_css_class("suggested-action");
    let done = look::key_button("Done", "Esc");
    for button in [&drop, &keep, &save, &done] {
        button.set_focus_on_click(false);
        controls.end.append(button);
    }

    let (marks, written) = std::sync::mpsc::channel::<(String, String, Mark)>();
    let writer = vault.clone();
    std::thread::spawn(move || {
        for (record, version, mark) in written {
            let standing = Standing::Review(mark);
            if let Err(error) = writer.set_standing(&record, &[version], standing) {
                eprintln!("[review] an answer wasn't kept: {error}");
            }
        }
    });
    // Goes on where the last review stopped.
    let first = items
        .iter()
        .position(|item| item.mark == Mark::None)
        .unwrap_or(0);
    let page = Rc::new(Page {
        window: window.downgrade(),
        vault,
        root: root.clone(),
        view,
        items: RefCell::new(items),
        at: Cell::new(first),
        held: RefCell::default(),
        wanted: Arc::default(),
        marks,
        title,
        count,
        facts,
        answer,
        keep,
        drop,
        save,
        save_label,
        dots,
        busy: Cell::new(false),
        closed: Cell::new(false),
        panels: Cell::new(Some(window.hide_side_panels())),
    });
    let click = |button: &gtk4::Button, run: fn(&Rc<Page>)| {
        let weak = Rc::downgrade(&page);
        button.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                run(&page);
            }
        });
    };
    click(&page.keep, |p| p.answer(Mark::Keep));
    click(&page.drop, |p| p.answer(Mark::Drop));
    click(&page.save, |p| p.save());
    click(&done, |p| p.close());
    window.show_review(Some(ReviewSession(page.clone())), &root, Some(&controls));
    page.go(first);
    page.view.grab_focus();
}

impl Page {
    fn item(&self) -> Option<Item> {
        self.items.borrow().get(self.at.get()).cloned()
    }

    fn go(self: &Rc<Self>, to: usize) {
        self.at
            .set(to.min(self.items.borrow().len().saturating_sub(1)));
        self.view.set_zoom(None);
        self.show_pictures();
        self.load();
        self.sync();
    }

    fn step(self: &Rc<Self>, by: isize) {
        let to = self.at.get() as isize + by;
        if to >= 0 && (to as usize) < self.items.borrow().len() {
            self.go(to as usize);
        }
    }

    fn show_pictures(&self) {
        let held = self.held.borrow();
        let sides = self
            .item()
            .and_then(|item| held.get(&item.version).cloned());
        let sides = sides.unwrap_or([None, None]);
        for (side, picture) in sides.into_iter().enumerate() {
            match picture {
                Some((texture, size)) => self.view.set_texture(side, texture, size),
                None => self.view.clear_texture(side),
            }
        }
    }

    /// Reads this item and the next two; what is further away is let go.
    fn load(self: &Rc<Self>) {
        let at = self.at.get();
        let near: Vec<Item> = {
            let items = self.items.borrow();
            let order = [Some(at), Some(at + 1), at.checked_sub(1), Some(at + 2)];
            let near = order.into_iter().flatten();
            near.filter_map(|i| items.get(i).cloned()).collect()
        };
        self.held
            .borrow_mut()
            .retain(|version, _| near.iter().any(|item| item.version == *version));
        let missing: Vec<Item> = near
            .into_iter()
            .filter(|item| !self.held.borrow().contains_key(&item.version))
            .collect();
        if missing.is_empty() {
            return;
        }
        let round = self.wanted.fetch_add(1, Ordering::AcqRel) + 1;
        let (wanted, vault) = (self.wanted.clone(), self.vault.clone());
        let (tx, rx) = async_channel::unbounded();
        std::thread::spawn(move || {
            for item in missing {
                let file = vault.open_version(&item.record, &item.version);
                let jobs = [
                    (item.path.clone(), Recipe::default()),
                    file.map(|(path, _, recipe)| (path, recipe))
                        .unwrap_or_default(),
                ];
                let [now, new] = std::thread::scope(|scope| {
                    jobs.each_ref()
                        .map(|(path, recipe)| scope.spawn(|| read(path, recipe)))
                        .map(|reading| reading.join().ok().flatten())
                });
                if wanted.load(Ordering::Acquire) != round
                    || tx.send_blocking((item.version, [now, new])).is_err()
                {
                    return;
                }
            }
        });
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            while let Ok((version, sides)) = rx.recv().await {
                let Some(page) = weak.upgrade().filter(|p| !p.closed.get()) else {
                    return;
                };
                let sides = sides.map(|side| {
                    side.map(|(size, w, h, rgba)| {
                        let texture = gdk4::MemoryTexture::new(
                            w as i32,
                            h as i32,
                            gdk4::MemoryFormat::R8g8b8a8,
                            &glib::Bytes::from_owned(rgba),
                            w as usize * 4,
                        );
                        (texture.upcast::<gdk4::Texture>(), size)
                    })
                });
                let here = page.item().is_some_and(|item| item.version == version);
                page.held.borrow_mut().insert(version, sides);
                if here {
                    page.show_pictures();
                    page.sync();
                }
            }
        });
    }

    /// Keeps or drops this one and goes on; the same answer again takes it
    /// back.
    fn answer(self: &Rc<Self>, mark: Mark) {
        if self.busy.get() {
            return;
        }
        let at = self.at.get();
        let (next, changed) = {
            let mut items = self.items.borrow_mut();
            let Some(item) = items.get_mut(at) else {
                return;
            };
            item.mark = if item.mark == mark { Mark::None } else { mark };
            let sent = (item.record.clone(), item.version.clone(), item.mark);
            let _ = self.marks.send(sent);
            let answered = item.mark != Mark::None;
            (at + 1 < items.len(), answered)
        };
        if next && changed {
            self.go(at + 1);
        } else {
            self.sync();
        }
    }

    fn sync(&self) {
        let items = self.items.borrow();
        let Some(item) = items.get(self.at.get()) else {
            return;
        };
        self.title.set_text(&name(&item.path));
        self.title.set_tooltip_text(item.path.to_str());
        self.count
            .set_text(&format!("{} of {}", self.at.get() + 1, items.len()));
        let size = |side| {
            self.view
                .image_size(side)
                .map_or("…".into(), |(w, h)| format!("{w}×{h}"))
        };
        self.facts
            .set_text(&format!("{}: {} to {}", item.label, size(0), size(1)));
        self.answer.set_text(match item.mark {
            Mark::None => "Right: the result",
            Mark::Keep => "Kept",
            Mark::Drop => "Dropped",
        });
        for (button, mark) in [(&self.keep, Mark::Keep), (&self.drop, Mark::Drop)] {
            if item.mark == mark {
                button.add_css_class("active");
            } else {
                button.remove_css_class("active");
            }
            button.set_sensitive(!self.busy.get());
        }
        let answered = |mark| items.iter().filter(|item| item.mark == mark).count();
        let (kept, dropped) = (answered(Mark::Keep), answered(Mark::Drop));
        self.save_label.set_text(&match (kept, dropped) {
            (0, 0) => "Save kept".to_string(),
            (0, n) => format!("Clear {n} dropped"),
            (n, _) => format!("Save {n} kept"),
        });
        self.save
            .set_sensitive(kept + dropped > 0 && !self.busy.get());
        // One dot per result, up to what fits.
        while let Some(old) = self.dots.first_child() {
            self.dots.remove(&old);
        }
        if items.len() <= 120 {
            for (i, item) in items.iter().enumerate() {
                let dot = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
                dot.add_css_class("sharpr-review-dot");
                match item.mark {
                    Mark::Keep => dot.add_css_class("keep"),
                    Mark::Drop => dot.add_css_class("drop"),
                    Mark::None => {}
                }
                if i == self.at.get() {
                    dot.add_css_class("here");
                }
                self.dots.append(&dot);
            }
        }
    }

    /// Puts every kept result in its folder, one after the other, and lets
    /// the dropped ones go.
    fn save(self: &Rc<Self>) {
        if self.busy.get() {
            return;
        }
        let (kept, dropped): (Vec<Item>, Vec<Item>) = self
            .items
            .borrow()
            .iter()
            .filter(|item| item.mark != Mark::None)
            .cloned()
            .partition(|item| item.mark == Mark::Keep);
        if kept.is_empty() && dropped.is_empty() {
            return;
        }
        self.busy.set(true);
        self.sync();
        let vault = self.vault.clone();
        let gone = dropped.clone();
        let (tx, rx) = async_channel::bounded(1);
        std::thread::spawn(move || {
            for item in &gone {
                let _ = vault.set_standing(
                    &item.record,
                    std::slice::from_ref(&item.version),
                    Standing::Dropped,
                );
            }
            let _ = tx.send_blocking(());
        });
        let page = self.clone();
        glib::MainContext::default().spawn_local(async move {
            let _ = rx.recv().await;
            let (mut saved, mut failed) = (Vec::new(), Vec::new());
            for (i, item) in kept.iter().enumerate() {
                let Some(window) = page.window.upgrade() else {
                    return;
                };
                page.save_label
                    .set_text(&format!("Saving {} of {}", i + 1, kept.len()));
                let (tx, rx) = async_channel::bounded::<Result<Saved, SaveError>>(1);
                let (record, version) = (item.record.clone(), item.version.clone());
                window.write_picture(
                    item.path.clone(),
                    move |vault, path| {
                        let (_, base, recipe) = vault.open_version(&record, &version)?;
                        let now = crate::fingerprint::hash_file(path)?;
                        let done = vault.save(path, &now, &base, &recipe);
                        if matches!(done, Err(SaveError::Unchanged)) {
                            // It is in the folder already: nothing waits.
                            vault.set_standing(
                                &record,
                                std::slice::from_ref(&version),
                                Standing::Decided,
                            )?;
                        }
                        done
                    },
                    move |_, result| {
                        let _ = tx.try_send(result);
                    },
                );
                drop(window);
                match rx.recv().await {
                    Ok(Ok(done)) => saved.push((item.clone(), done)),
                    Ok(Err(SaveError::Unchanged)) => {}
                    Ok(Err(error)) => {
                        failed.push((
                            item.version.clone(),
                            format!("{}: {error}", name(&item.path)),
                        ));
                    }
                    Err(_) => return,
                }
            }
            page.saved(saved, dropped, failed);
        });
    }

    fn saved(
        self: &Rc<Self>,
        saved: Vec<(Item, Saved)>,
        dropped: Vec<Item>,
        failed: Vec<(String, String)>,
    ) {
        self.busy.set(false);
        self.items.borrow_mut().retain(|item| {
            item.mark == Mark::None || failed.iter().any(|(version, _)| *version == item.version)
        });
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let mut text = match (saved.len(), dropped.len()) {
            (0, n) => format!("{n} dropped"),
            (1, 0) => "1 picture saved. Its original is kept".to_string(),
            (n, 0) => format!("{n} pictures saved. Their originals are kept"),
            (n, d) => format!("{n} saved, {d} dropped. The originals are kept"),
        };
        if let Some((_, error)) = failed.first() {
            text.push_str(&format!(". {} not saved: {error}", failed.len()));
        }
        let receipt = Receipt::new(&text);
        receipt.set_timeout(if failed.is_empty() { 20 } else { 0 });
        let weak = window.downgrade();
        receipt.add_action("Undo", Some(ReceiptKey::Undo), move || {
            if let Some(window) = weak.upgrade() {
                undo(&window, saved.clone(), dropped.clone());
            }
        });
        if self.items.borrow().is_empty() {
            self.close();
        } else {
            self.go(0);
        }
        window.add_receipt(receipt);
        window.versions_changed();
    }

    fn close(self: &Rc<Self>) {
        if self.busy.get() || self.closed.replace(true) {
            return;
        }
        self.wanted.fetch_add(1, Ordering::AcqRel);
        if let Some(window) = self.window.upgrade() {
            window.show_review(None, &self.root, None);
            if let Some(panels) = self.panels.take() {
                window.restore_side_panels(panels);
            }
            window.versions_changed();
        }
    }
}

/// Takes a "Save kept" back: the folders as they were, and every result in
/// the review again with the answer it had.
fn undo(window: &SharprWindow, saved: Vec<(Item, Saved)>, dropped: Vec<Item>) {
    let weak = window.downgrade();
    glib::MainContext::default().spawn_local(async move {
        let mut failed = None;
        let mut back = dropped;
        for (item, saved) in saved {
            let Some(window) = weak.upgrade() else { return };
            let (tx, rx) = async_channel::bounded::<Result<Saved, SaveError>>(1);
            let (hash, generation) = (saved.record.head.hash, saved.record.generation);
            window.write_picture(
                item.path.clone(),
                move |vault, path| vault.undo(path, &hash, generation),
                move |_, result| {
                    let _ = tx.try_send(result);
                },
            );
            drop(window);
            match rx.recv().await {
                Ok(Ok(_)) => back.push(item),
                Ok(Err(error)) => {
                    failed.get_or_insert(format!("{}: {error}", name(&item.path)));
                }
                Err(_) => return,
            }
        }
        let Some(window) = weak.upgrade() else { return };
        window.reopen_review(
            back.into_iter()
                .map(|item| (item.record, item.version, item.mark))
                .collect(),
        );
        window.add_receipt(Receipt::new(&match failed {
            None => "Undone. The results are in the review again".to_string(),
            Some(error) => format!("Not everything went back. {error}"),
        }));
    });
}

impl ReviewSession {
    pub fn key(&self, key: gdk4::Key, modifiers: gdk4::ModifierType) -> bool {
        let page = &self.0;
        use gdk4::Key as K;
        if modifiers.contains(gdk4::ModifierType::CONTROL_MASK) {
            if key.to_lower() == K::s {
                page.save();
                return true;
            }
            return false;
        }
        if modifiers.intersects(gdk4::ModifierType::ALT_MASK | gdk4::ModifierType::SUPER_MASK) {
            return false;
        }
        match key.to_lower() {
            K::k => page.answer(Mark::Keep),
            K::x | K::Delete => page.answer(Mark::Drop),
            K::Right | K::Down | K::Page_Down => page.step(1),
            K::Left | K::Up | K::Page_Up => page.step(-1),
            K::z => {
                let zoomed = page.view.views()[0].zoom.is_some();
                page.view.set_zoom((!zoomed).then_some(1.0));
            }
            K::s => page.view.set_mode(match page.view.mode() {
                Mode::Split => Mode::SideBySide,
                _ => Mode::Split,
            }),
            K::Escape => page.close(),
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
impl ReviewSession {
    pub fn counts(&self) -> (usize, usize) {
        (self.0.at.get(), self.0.items.borrow().len())
    }

    pub fn ready(&self) -> bool {
        !self.0.busy.get() && (0..2).all(|side| self.0.view.image_size(side).is_some())
    }
}
