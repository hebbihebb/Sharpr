//! Compare (`ROADMAP.md` Phase 8, decision D8): choose the best of several
//! images in a pair or grid. Dismissing one brings in the next. Closing
//! returns to browsing with the survivors selected. Compare never changes
//! files.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};

use gtk4::glib;
use gtk4::prelude::*;
use gtk4::subclass::prelude::*;

use crate::ui::compare_item::{CompareCandidate, CompareSource, Knockout, Side, MAX_COMPARE_SLOTS};
use crate::ui::compare_view::{CompareView, Mode};
use crate::ui::window::mode_header::ModeControls;

mod candidates;
use candidates::CandidateStrip;
mod decodes;
use decodes::{Gate, Held, Job, Step, Tier};
pub mod replace;

const GRID_PREVIEW_EDGE: u32 = 1920;

type CloseCallback = Box<dyn Fn(Vec<PathBuf>)>;
type WinnerActionCallback = std::rc::Rc<dyn Fn(CompareCandidate, WinnerAction)>;

/// Actions offered on the lone survivor when Compare narrows a Browse
/// selection down to one winner. Each closes Compare first so Compare itself
/// still never mutates files (D28).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WinnerAction {
    SaveToFolder,
    UseAsOriginal(Option<String>),
    CopyFiles,
    CopyToFolder,
    MoveToFolder,
    AddToBench,
    Reveal,
}

fn winner_folder_display(path: &Path) -> Option<String> {
    let parent = path.parent()?;
    let parts: Vec<String> = parent
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(name) => Some(name.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    match parts.len() {
        0 => None,
        1 => Some(parts[0].clone()),
        n => Some(format!("{}/{}", parts[n - 2], parts[n - 1])),
    }
}

glib::wrapper! {
    pub struct ComparePage(ObjectSubclass<imp::ComparePage>)
        @extends gtk4::Widget,
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget;
}

impl ComparePage {
    pub fn new() -> Self {
        glib::Object::new()
    }

    /// `callback` gets the survivors when Compare closes.
    pub fn set_close_cb<F: Fn(Vec<PathBuf>) + 'static>(&self, callback: F) {
        *self.imp().close_cb.borrow_mut() = Some(Box::new(callback));
    }

    /// Runs a Browse file action on the lone survivor after closing Compare.
    pub fn set_winner_action_cb<F: Fn(CompareCandidate, WinnerAction) + 'static>(
        &self,
        callback: F,
    ) {
        *self.imp().winner_action_cb.borrow_mut() = Some(std::rc::Rc::new(callback));
    }

    /// Whether the lone-survivor bar offers direct Browse file actions.
    pub(crate) fn set_winner_actions_enabled(&self, enabled: bool) {
        self.imp().allow_winner_actions.set(enabled);
        let lone = !self.has_pair() && !self.survivors().is_empty();
        self.imp().last_actions.set_visible(enabled && lone);
    }

    fn trigger_winner_action(&self, action: WinnerAction) {
        if !self.imp().allow_winner_actions.get() || self.has_pair() {
            return;
        }
        let Some(winner) = self.imp().shown.borrow()[0].clone() else {
            return;
        };
        let action = if matches!(action, WinnerAction::UseAsOriginal(_)) {
            let expected = self.imp().knockout.borrow().as_ref().and_then(|k| {
                (0..k.total()).find_map(|i| {
                    let source = &k.candidate(i)?.source;
                    let c = source.staged_candidate()?;
                    (source.origin_path() == winner.source.origin_path()
                        && c.is_disk_backed
                        && c.provenance == crate::edit::staging::Provenance::Original)
                        .then(|| c.buffer.hash.clone())
                })
            });
            WinnerAction::UseAsOriginal(expected)
        } else {
            action
        };
        let cb = self.imp().winner_action_cb.borrow().clone();
        self.close();
        if let Some(cb) = cb {
            cb(winner, action);
        }
    }

    /// Starts comparing files in selection order. Replace always uses a pair.
    pub fn start(&self, paths: Vec<PathBuf>) {
        self.start_candidates(CompareCandidate::from_paths(paths));
    }
    pub fn start_candidates(&self, candidates: Vec<CompareCandidate>) {
        let mode = if self.reviewing() {
            Mode::SideBySide
        } else {
            Mode::for_count(candidates.len())
        };
        let grid = mode == Mode::Grid;
        let Some(knockout) =
            Knockout::with_candidates(candidates, if grid { MAX_COMPARE_SLOTS } else { 2 })
        else {
            return;
        };
        let imp = self.imp();
        imp.knockout.replace(Some(knockout));
        for side in 0..MAX_COMPARE_SLOTS {
            self.forget(side);
        }
        imp.shown.replace(Default::default());
        imp.candidates.start(self);
        let view = &imp.view;
        view.set_slot_count(1);
        view.set_zoom(None);
        view.set_split(0.5);
        self.select_mode(mode);
        self.refresh();
        view.grab_focus();
    }

    fn select_mode(&self, mode: Mode) {
        let imp = self.imp();
        imp.view.set_mode(mode);
        imp.mode_buttons.borrow()[mode as usize].set_active(true);
    }
    pub(crate) fn shown_paths(&self) -> [Option<PathBuf>; 2] {
        let shown = self.imp().shown.borrow();
        std::array::from_fn(|i| shown[i].as_ref()?.source.file_path().map(Path::to_owned))
    }
    fn numbered_slots(&self) -> bool {
        self.imp()
            .knockout
            .borrow()
            .as_ref()
            .is_some_and(|k| k.visible_count() > 2)
    }
    fn play_grid(&self, slot: usize, dismiss: bool) {
        if self.reviewing() || !self.numbered_slots() {
            return;
        }
        let changed = self.imp().knockout.borrow_mut().as_mut().is_some_and(|k| {
            if dismiss {
                k.dismiss_slot(slot)
            } else {
                !self.imp().failed.get().get(slot).copied().unwrap_or(true)
                    && k.keep_only_slot(slot)
            }
        });
        if changed {
            self.refresh()
        }
    }
    pub(crate) fn header(&self) -> ModeControls {
        self.imp().header.clone()
    }

    /// Names where Done returns and what Undo does, for whoever opened
    /// Compare (Browse, Table, Find Copies, or a Replace review).
    pub(crate) fn set_exit_hints(&self, done: &str, undo: &str) {
        self.imp()
            .exit_hints
            .replace((done.to_owned(), undo.to_owned()));
        self.apply_exit_hints();
    }

    fn apply_exit_hints(&self) {
        let imp = self.imp();
        let (done, undo) = imp.exit_hints.borrow().clone();
        imp.done.set_tooltip_text(Some(&done));
        imp.undo.set_tooltip_text(Some(&undo));
    }

    /// Whether two images are on screen (rather than a lone survivor).
    fn has_pair(&self) -> bool {
        self.imp()
            .knockout
            .borrow()
            .as_ref()
            .is_some_and(|k| k.right().is_some())
    }

    /// 100% means the left image's pixels when both views follow it
    /// (linked, or one pane), otherwise each image's own.
    fn update_actual_tooltip(&self) {
        let imp = self.imp();
        let text = if !self.has_pair() {
            "Actual pixels of the remaining image"
        } else if imp.view.locked() || matches!(imp.view.mode(), Mode::Split | Mode::Flip) {
            "Actual pixels of the first image, with the others aligned"
        } else {
            "Actual pixels of each image"
        };
        imp.actual.set_tooltip_text(Some(text));
    }

    /// Keep one side by dismissing its opponent; the next candidate arrives there.
    pub fn keep(&self, side: Side) {
        self.dismiss(match side {
            Side::Left => Side::Right,
            Side::Right => Side::Left,
        });
    }

    /// Images not dismissed yet.
    pub fn survivors(&self) -> Vec<PathBuf> {
        self.imp()
            .knockout
            .borrow()
            .as_ref()
            .map(Knockout::survivors)
            .unwrap_or_default()
    }

    pub fn view(&self) -> CompareView {
        self.imp().view.clone()
    }

    fn choose_slot(&self, slot: usize, number: usize) {
        let changed = self
            .imp()
            .knockout
            .borrow_mut()
            .as_mut()
            .is_some_and(|k| k.choose_slot(slot, number));
        if changed {
            self.refresh();
        }
    }
    /// Shows image `number` on `side`, as the candidate row does.
    pub fn choose(&self, side: Side, number: usize) {
        self.choose_slot(side as usize, number);
    }

    /// Dismisses one side; the next image takes its place.
    pub fn dismiss(&self, side: Side) {
        let changed = self
            .imp()
            .knockout
            .borrow_mut()
            .as_mut()
            .is_some_and(|k| k.dismiss(side));
        if changed {
            self.refresh();
        }
    }

    pub fn undo(&self) {
        if self.reviewing() {
            self.review_undo();
            return;
        }
        let changed = self
            .imp()
            .knockout
            .borrow_mut()
            .as_mut()
            .is_some_and(Knockout::undo);
        if changed {
            if self
                .imp()
                .knockout
                .borrow()
                .as_ref()
                .is_some_and(|k| k.visible_count() > 2)
            {
                self.select_mode(Mode::Grid)
            }
            self.refresh();
        }
    }

    /// Compare's keys, routed from the window so they work wherever the
    /// focus is: arrows keep a side, Space flips, Ctrl+Z undoes, Escape closes.
    /// Brackets remain as unadvertised aliases for the old dismiss controls.
    pub fn handle_key(&self, key: gdk4::Key, modifiers: gdk4::ModifierType) -> glib::Propagation {
        if let Some(propagation) = self.review_key(key, modifiers) {
            return propagation;
        }
        // Ctrl+Z undoes; Ctrl+Shift+Z is not an undo.
        let control = modifiers.contains(gdk4::ModifierType::CONTROL_MASK)
            && !modifiers.contains(gdk4::ModifierType::SHIFT_MASK);
        let plain = !modifiers.intersects(
            gdk4::ModifierType::CONTROL_MASK
                | gdk4::ModifierType::ALT_MASK
                | gdk4::ModifierType::SUPER_MASK
                | gdk4::ModifierType::META_MASK
                | gdk4::ModifierType::SHIFT_MASK,
        );
        if !self.reviewing() {
            let grid = self.view().mode() == Mode::Grid;
            if plain
                && key == gdk4::Key::g
                && self
                    .imp()
                    .knockout
                    .borrow()
                    .as_ref()
                    .is_some_and(|k| k.remaining() >= 3)
            {
                self.imp().mode_buttons.borrow()[if grid { 0 } else { 3 }].set_active(true);
                return glib::Propagation::Stop;
            }
            let shift = modifiers.contains(gdk4::ModifierType::SHIFT_MASK)
                && !modifiers.intersects(
                    gdk4::ModifierType::CONTROL_MASK
                        | gdk4::ModifierType::ALT_MASK
                        | gdk4::ModifierType::SUPER_MASK
                        | gdk4::ModifierType::META_MASK,
                );
            if self.numbered_slots() && (plain || shift) {
                let digit = key.to_unicode().and_then(|c| {
                    "1234"
                        .find(c)
                        .or_else(|| shift.then(|| "!@#$".find(c)).flatten())
                });
                if let Some(slot) = digit {
                    self.play_grid(slot, shift);
                    return glib::Propagation::Stop;
                }
            }
        }
        let candidates = &self.imp().candidates;
        if candidates.has_keyboard_focus() {
            // L and R send the focused thumbnail to that side (D45).
            let side = match key {
                gdk4::Key::l if plain => Some(Side::Left),
                gdk4::Key::r if plain => Some(Side::Right),
                _ => None,
            };
            if let Some(side) = side {
                if let Some(number) = candidates.focused_number() {
                    self.choose(side, number);
                }
                return glib::Propagation::Stop;
            }
            if matches!(key, gdk4::Key::Left | gdk4::Key::Right | gdk4::Key::space) {
                return glib::Propagation::Proceed;
            }
        }
        let view = &self.imp().view;
        let failed = self.imp().failed.get();
        match key {
            // A side that couldn't be shown can't be kept.
            gdk4::Key::Left if plain => {
                if !failed[0] {
                    self.keep(Side::Left)
                }
            }
            gdk4::Key::Right if plain => {
                if !failed[1] {
                    self.keep(Side::Right)
                }
            }
            // A lone survivor has no other side to flip to.
            gdk4::Key::space if plain && !self.has_pair() => {}
            gdk4::Key::space if plain => {
                if view.mode() != Mode::Flip {
                    self.imp().mode_buttons.borrow()[2].set_active(true);
                } else {
                    view.flip();
                    self.update_sides();
                }
            }
            gdk4::Key::bracketleft if plain => self.dismiss(Side::Left),
            gdk4::Key::bracketright if plain => self.dismiss(Side::Right),
            gdk4::Key::z | gdk4::Key::Z if control => self.undo(),
            gdk4::Key::Escape => self.close(),
            _ => return glib::Propagation::Proceed,
        }
        glib::Propagation::Stop
    }

    pub fn close(&self) {
        let survivors = self.survivors();
        self.clear();
        if let Some(callback) = self.imp().close_cb.borrow().as_ref() {
            callback(survivors);
        }
    }

    pub fn clear(&self) {
        let imp = self.imp();
        imp.review.borrow_mut().take();
        imp.replace_bar.root.set_visible(false);
        imp.candidates.clear();
        imp.knockout.replace(None);
        imp.shown.replace(Default::default());
        for side in 0..MAX_COMPARE_SLOTS {
            self.forget(side);
        }
    }

    /// `side` no longer shows what it did: results still coming for it are
    /// stale, and the decode waiting for it is dropped.
    fn forget(&self, side: usize) {
        let imp = self.imp();
        let mut epochs = imp.epochs.get();
        epochs[side] = epochs[side].wrapping_add(1);
        imp.epochs.set(epochs);
        imp.gates.borrow_mut()[side].clear();
        imp.previews.borrow_mut()[side] = None;
        let mut stamps = imp.preview_stamps.get();
        stamps[side] = None;
        imp.preview_stamps.set(stamps);
        imp.held.borrow_mut()[side] = Held::Preview;
        imp.view.clear_texture(side);
        let mut failed = imp.failed.get();
        failed[side] = false;
        imp.failed.set(failed);
        let mut sizes = imp.sizes.get();
        sizes[side] = None;
        imp.sizes.set(sizes);
        let caption = &imp.captions[side];
        caption.error.set_visible(false);
        if let Some(button) = imp.keep.get(side) {
            button.set_sensitive(true)
        }
        imp.grid_keep[side].set_sensitive(true);
        self.mark_better();
    }

    /// Refresh the visible slots without decoding unchanged images.
    fn refresh(&self) {
        let imp = self.imp();
        let (pair, remaining, total, count) = {
            let knockout = imp.knockout.borrow();
            let Some(k) = knockout.as_ref() else { return };
            let pair: [Option<CompareCandidate>; MAX_COMPARE_SLOTS] =
                std::array::from_fn(|i| k.slot_candidate(i).cloned());
            (pair, k.remaining(), k.total(), k.visible_count())
        };
        let can_undo = remaining < total;
        imp.view.set_slot_count(count);
        if count == 1 {
            self.select_mode(Mode::Flip)
        } else if count > 2 && !matches!(imp.view.mode(), Mode::Grid | Mode::Flip) {
            self.select_mode(Mode::Grid)
        } else if count == 2 && imp.view.mode() == Mode::Grid {
            self.select_mode(Mode::SideBySide)
        }
        let grid = count > 2;
        imp.mode_buttons.borrow()[3].set_visible(remaining >= 3 && !self.reviewing());
        imp.grid_bar.set_visible(grid);
        imp.counter.set_text(&format!("{remaining} remaining"));
        imp.counter.set_tooltip_text(Some(&format!(
            "Started with {total} images; choosing a side never changes files"
        )));
        imp.undo.set_sensitive(can_undo);
        // Two images: the Keep bar; the last one: location + optional actions.
        let lone = pair[1].is_none();
        imp.keep_bar.set_visible(!lone && !grid);
        imp.last_bar.set_visible(lone);
        imp.last_line.set_visible(lone);
        let actions_on = lone && imp.allow_winner_actions.get();
        imp.last_actions.set_visible(actions_on);
        if lone {
            if let Some(candidate) = &pair[0] {
                let winner = candidate.source.origin_path();
                let staged = candidate.source.staged_candidate().is_some();
                imp.disk_actions.set_visible(!staged);
                imp.staged_actions.set_visible(staged);
                imp.use_original.set_visible(
                    candidate
                        .source
                        .staged_candidate()
                        .is_some_and(|c| !c.is_disk_backed || !c.recipe.is_identity()),
                );
                let place = winner_folder_display(winner);
                let text = match (place.as_deref(), actions_on) {
                    _ if staged => format!("Winner · {}", candidate.badge()),
                    (Some(folder), true) => format!("Last image left · {folder}"),
                    (None, true) => "Last image left".to_string(),
                    (Some(folder), false) => {
                        format!("Last image left · {folder} · Done (Esc) keeps it selected")
                    }
                    (None, false) => "Last image left · Done (Esc) keeps it selected".to_string(),
                };
                imp.last_line.set_text(&text);
                imp.last_line
                    .set_tooltip_text(Some(&winner.display().to_string()));
            }
        }
        for (side, image) in pair.iter().enumerate() {
            let caption = &imp.captions[side];
            imp.grid_cells[side].set_visible(image.is_some());
            if let Some(candidate) = image {
                if imp.shown.borrow()[side].as_ref() != Some(candidate) {
                    caption.resolution.set_text("…");
                    caption.details.set_text("");
                }
                caption.name.set_text(&candidate.filename);
                let badge = candidate.badge();
                caption.badge.set_text(&badge);
                caption.cap.set_text(slot_label(side, grid));
                let keep_text = format!("Keep {badge}");
                let tip = format!("{}  {keep_text}", side + 1);
                imp.grid_labels[side].set_text(&keep_text);
                imp.grid_keep[side].set_tooltip_text(Some(&tip));
                imp.grid_keep[side].update_property(&[gtk4::accessible::Property::Label(&tip)]);
                if let Some(button) = imp.keep.get(side) {
                    let key = if side == 0 { "←" } else { "→" };
                    button.set_tooltip_text(Some(&format!(
                        "Keep {} and dismiss the other ({key}); no files change",
                        candidate.filename
                    )));
                }
            }
            // A pair can already be holding a larger preview when G expands it.
            let oversized = grid
                && imp.previews.borrow()[side]
                    .as_ref()
                    .is_some_and(|p| p.width().max(p.height()) > GRID_PREVIEW_EDGE as i32);
            if !oversized && imp.shown.borrow()[side] == *image {
                continue;
            }
            imp.shown.borrow_mut()[side] = image.clone();
            self.forget(side);
            if let Some(candidate) = image {
                self.submit(
                    side,
                    Job {
                        epoch: imp.epochs.get()[side],
                        source: candidate.source.clone(),
                        tier: Tier::Preview,
                    },
                );
            }
        }
        if let Some(knockout) = imp.knockout.borrow().as_ref() {
            imp.candidates.sync(self, knockout);
        }
        // A lone survivor fills the canvas; the pair's view controls go.
        imp.modes.set_visible(pair[1].is_some());
        imp.lock.set_visible(pair[1].is_some());
        imp.mode_word.set_text(if self.reviewing() {
            "REPLACE"
        } else {
            "COMPARE"
        });
        self.update_actual_tooltip();
        self.update_sides();
        self.update_review();
    }

    /// Each image on screen shows its caption, and its error in its own
    /// half; in Flip only the shown image's.
    fn update_sides(&self) {
        let imp = self.imp();
        let view = &imp.view;
        let flipped = view.active_flip();
        let cols = if view.mode() == Mode::Flip {
            1
        } else if view.is_three_column_grid() {
            3
        } else {
            2
        };
        let layout = (cols, flipped, view.mode());
        if imp.layout.replace(Some(layout)) != Some(layout) {
            for (i, cell) in imp.tiles.iter().enumerate() {
                if cell.parent().is_some() {
                    imp.overlay.remove(cell);
                }
                if view.mode() != Mode::Flip || i == flipped {
                    let pos = if view.mode() == Mode::Flip {
                        0
                    } else {
                        i as i32
                    };
                    imp.overlay.attach(cell, pos % cols, pos / cols, 1, 1);
                }
            }
        }

        let shown = imp.shown.borrow();
        for (side, caption) in imp.captions.iter().enumerate() {
            let on_screen = shown[side].is_some() && (view.mode() != Mode::Flip || side == flipped);
            let align_start = cols != 2 || side % 2 == 0;
            caption.root.set_halign(if align_start {
                gtk4::Align::Start
            } else {
                gtk4::Align::End
            });
            caption.name.set_xalign(if align_start { 0. } else { 1. });
            imp.tiles[side].set_visible(on_screen);
            caption.root.set_visible(on_screen);
            caption.column.set_visible(on_screen);
        }
    }

    /// The side with more pixels has its resolution marked (D45); equal or
    /// unknown sizes, or a side that couldn't be shown, mark nothing.
    fn mark_better(&self) {
        let imp = self.imp();
        let sizes = imp.sizes.get();
        let failed = imp.failed.get();
        let pixels = |side: usize| {
            sizes[side]
                .filter(|_| !failed[side])
                .map(|(w, h)| u64::from(w) * u64::from(h))
        };
        let counts: Vec<_> = (0..MAX_COMPARE_SLOTS).filter_map(pixels).collect();
        let better = counts
            .iter()
            .max()
            .copied()
            .filter(|max| counts.iter().any(|n| n < max));
        for (side, caption) in imp.captions.iter().enumerate() {
            if better.is_some() && better == pixels(side) {
                caption.resolution.add_css_class("marked");
            } else {
                caption.resolution.remove_css_class("marked");
            }
        }
    }

    /// Decodes `job` for `side` now, or after the one running there; a job
    /// already waiting is dropped for it.
    fn submit(&self, side: usize, job: Job) {
        let start = self.imp().gates.borrow_mut()[side].submit(job);
        if let Some(job) = start {
            self.run(side, job);
        }
    }

    fn run(&self, side: usize, job: Job) {
        let (tx, rx) = async_channel::bounded(1);
        let source = job.source.clone();
        let edge = if self.numbered_slots() {
            GRID_PREVIEW_EDGE
        } else {
            crate::ui::crop_mode::PREVIEW_EDGE
        };
        let tier = job.tier;
        let stamp_preview = self.reviewing() && tier == Tier::Preview;
        std::thread::spawn(move || {
            #[cfg(test)]
            let _probe = probe::enter();
            let stamp = || {
                std::fs::metadata(source.file_path()?)
                    .ok()
                    .map(|m| crate::fingerprint::file_stamp(&m))
            };
            let before = if stamp_preview { stamp() } else { None };
            let mut decoded = decode_source(&source, tier, edge);
            if stamp_preview && decoded.is_ok() && (before.is_none() || before != stamp()) {
                decoded = Err("Image changed while its preview was loading".into());
            }
            // The summary reads the header and EXIF: off the GTK thread too.
            let text = (tier == Tier::Preview)
                .then(|| summary(&source, decoded.as_ref().ok().map(|image| image.image)));
            let _ = tx.send_blocking((text, decoded, before));
        });
        let weak = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let Ok((text, result, stamp)) = rx.recv().await else {
                return;
            };
            let Some(page) = weak.upgrade() else { return };
            let imp = page.imp();
            // This side is free again: the newest waiting job starts.
            let next = imp.gates.borrow_mut()[side].finish();
            if let Some(next) = next {
                page.run(side, next);
            }
            if imp.epochs.get()[side] != job.epoch {
                return;
            }
            let caption = &imp.captions[side];
            if let Some((resolution, details, size)) = text {
                caption.resolution.set_text(&resolution);
                caption.details.set_text(&details);
                let mut sizes = imp.sizes.get();
                sizes[side] = size;
                imp.sizes.set(sizes);
            }
            match (result, job.tier) {
                (Ok(decoded), tier) => {
                    if tier == Tier::Preview {
                        let mut stamps = imp.preview_stamps.get();
                        stamps[side] = stamp;
                        imp.preview_stamps.set(stamps);
                    }
                    page.show(side, decoded, tier);
                }
                (Err(message), Tier::Preview) => {
                    caption.resolution.set_text("Could not load");
                    caption.details.set_text("");
                    caption.error.set_text(&message);
                    caption.error.set_visible(true);
                    imp.held.borrow_mut()[side] = Held::Failed;
                    let mut failed = imp.failed.get();
                    failed[side] = true;
                    imp.failed.set(failed);
                    if let Some(button) = imp.keep.get(side) {
                        button.set_sensitive(false)
                    }
                    imp.grid_keep[side].set_sensitive(false);
                }
                // The preview stays, and the full image is not asked for again.
                (Err(_), Tier::Full) => imp.held.borrow_mut()[side] = Held::Failed,
            }
            page.mark_better();
            if job.tier == Tier::Preview {
                page.update_review();
            }
        });
    }

    fn show(&self, side: usize, decoded: DecodedImage, tier: Tier) {
        let imp = self.imp();
        let texture: gdk4::Texture = gdk4::MemoryTexture::new(
            decoded.width,
            decoded.height,
            gdk4::MemoryFormat::R8g8b8a8,
            &glib::Bytes::from_owned(decoded.pixels),
            decoded.width as usize * 4,
        )
        .upcast();
        if tier == Tier::Preview {
            imp.previews.borrow_mut()[side] = Some(texture.clone());
        }
        imp.held.borrow_mut()[side] = match tier {
            Tier::Preview => Held::Preview,
            Tier::Full => Held::Full,
        };
        imp.view.set_texture(side, texture, decoded.image);
        self.update_sides();
        self.check_resolution();
    }

    /// Asks for the full image of a side zoomed past its preview, and gives
    /// it up again once the view is back out.
    fn check_resolution(&self) {
        let imp = self.imp();
        let device_scale = f64::from(imp.view.scale_factor());
        let grid = imp.view.mode() == Mode::Grid;
        let views = imp.view.views();
        for (side, view) in views.iter().enumerate() {
            let (Some(image), Some(scale)) =
                (imp.view.image_size(side), imp.view.drawn_scale(side))
            else {
                continue;
            };
            let held = imp.held.borrow()[side];
            let Some(width) = imp.previews.borrow()[side]
                .as_ref()
                .map(|t| t.width() as u32)
            else {
                continue;
            };
            let step = if grid && view.zoom.is_none() {
                if held == Held::Full {
                    Step::DropFull
                } else {
                    Step::Nothing
                }
            } else {
                decodes::step_for_preview(held, image, scale, device_scale, width)
            };
            match step {
                Step::Nothing => {}
                Step::LoadFull => {
                    let Some(candidate) = imp.shown.borrow()[side].clone() else {
                        continue;
                    };
                    imp.held.borrow_mut()[side] = Held::Loading;
                    let epoch = imp.epochs.get()[side];
                    self.submit(
                        side,
                        Job {
                            epoch,
                            source: candidate.source,
                            tier: Tier::Full,
                        },
                    );
                }
                Step::DropFull => {
                    let preview = imp.previews.borrow()[side].clone();
                    if let Some(preview) = preview {
                        imp.held.borrow_mut()[side] = Held::Preview;
                        imp.view.set_texture(side, preview, image);
                    }
                }
            }
        }
    }
}

impl Default for ComparePage {
    fn default() -> Self {
        Self::new()
    }
}

fn slot_label(slot: usize, numbered: bool) -> &'static str {
    if numbered {
        ["1", "2", "3", "4"][slot]
    } else if slot == 0 {
        "L"
    } else {
        "R"
    }
}
fn summary(
    source: &CompareSource,
    decoded: Option<(u32, u32)>,
) -> (String, String, Option<(u32, u32)>) {
    let size =
        decoded.or_else(|| crate::export::oriented_source_dimensions(source.file_path()?).ok());
    let resolution = size
        .map(|(w, h)| format!("{w} × {h}"))
        .unwrap_or_else(|| "size unknown".into());
    let mut details = format!(" · {}", source.format_label());
    let len = match source {
        CompareSource::File(path) => std::fs::metadata(path).ok().map(|m| m.len()),
        CompareSource::Staged { candidate, .. } => Some(candidate.buffer.byte_len() as u64),
    };
    if let Some(len) = len {
        details.push_str(" · ");
        details.push_str(&crate::metadata::exif::file_size_text(len));
    }
    (resolution, details, size)
}

struct DecodedImage {
    pixels: Vec<u8>,
    /// The texture's size.
    width: i32,
    height: i32,
    /// The whole image's size, which a preview is smaller than.
    image: (u32, u32),
}

/// Decodes upright, within the export decoder's memory limits. A preview
/// holds at most `PREVIEW_EDGE` pixels on its long edge.
fn decode_source(
    source: &CompareSource,
    tier: Tier,
    max_preview_edge: u32,
) -> Result<DecodedImage, String> {
    let image = match source {
        CompareSource::File(path) => crate::export::decode_oriented(path)
            .map_err(|error| format!("Could not load {}: {error}", path.display()))?,
        CompareSource::Staged { candidate, .. } => {
            let image = crate::edit::format::decode(&candidate.buffer.read_bytes()?)?;
            if candidate.recipe.is_identity() {
                image
            } else {
                candidate.recipe.render(&image)?
            }
        }
    };
    let whole = (image.width(), image.height());
    let (width, height) = match tier {
        Tier::Full => whole,
        Tier::Preview => {
            crate::visual_search::prepare::fit_within(whole.0, whole.1, max_preview_edge)
        }
    };
    let rgba = if (width, height) == whole {
        image.to_rgba8()
    } else {
        image
            .resize_exact(width, height, image::imageops::FilterType::Triangle)
            .to_rgba8()
    };
    Ok(DecodedImage {
        width: rgba.width() as i32,
        height: rgba.height() as i32,
        pixels: rgba.into_raw(),
        image: whole,
    })
}

/// Test-only count of the decodes running at once.
#[cfg(test)]
pub(crate) mod probe {
    use std::sync::atomic::{AtomicUsize, Ordering};

    static LIVE: AtomicUsize = AtomicUsize::new(0);
    static PEAK: AtomicUsize = AtomicUsize::new(0);
    static STARTED: AtomicUsize = AtomicUsize::new(0);

    pub struct Probe;

    /// Holds the decode open for a moment so overlapping ones are seen.
    pub fn enter() -> Probe {
        STARTED.fetch_add(1, Ordering::SeqCst);
        let live = LIVE.fetch_add(1, Ordering::SeqCst) + 1;
        PEAK.fetch_max(live, Ordering::SeqCst);
        std::thread::sleep(std::time::Duration::from_millis(150));
        Probe
    }

    impl Drop for Probe {
        fn drop(&mut self) {
            LIVE.fetch_sub(1, Ordering::SeqCst);
        }
    }

    pub fn reset() {
        PEAK.store(0, Ordering::SeqCst);
        STARTED.store(0, Ordering::SeqCst);
    }

    /// (most decodes running at once, decodes started) since `reset`.
    pub fn counts() -> (usize, usize) {
        (PEAK.load(Ordering::SeqCst), STARTED.load(Ordering::SeqCst))
    }
}

/// One image's caption in its outer corner of the canvas (D45), and its
/// error, centred in its half.
pub(crate) struct Caption {
    pub root: gtk4::Box,
    pub name: gtk4::Label,
    pub cap: gtk4::Label,
    pub badge: gtk4::Label,
    /// Marked on the side with more pixels.
    pub resolution: gtk4::Label,
    pub details: gtk4::Label,
    /// This side's half of the canvas, holding the error.
    pub column: gtk4::Box,
    pub error: gtk4::Label,
}

impl Default for Caption {
    fn default() -> Self {
        let root = gtk4::Box::new(gtk4::Orientation::Vertical, 1);
        root.add_css_class("sharpr-compare-caption");
        let name = gtk4::Label::new(None);
        name.set_ellipsize(gtk4::pango::EllipsizeMode::Middle);
        name.set_max_width_chars(36);
        let resolution = gtk4::Label::new(None);
        resolution.add_css_class("sharpr-compare-caption-resolution");
        let details = gtk4::Label::new(None);
        details.add_css_class("sharpr-compare-caption-details");
        let line = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        line.append(&resolution);
        line.append(&details);
        let head = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        let cap = gtk4::Label::new(None);
        cap.add_css_class("sharpr-compare-slot-cap");
        let badge = gtk4::Label::new(None);
        badge.add_css_class("sharpr-provenance-badge");
        badge.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        badge.set_max_width_chars(30);
        head.append(&cap);
        head.append(&badge);
        name.add_css_class("sharpr-compare-caption-filename");
        root.append(&head);
        root.append(&line);
        root.append(&name);
        let error = gtk4::Label::new(None);
        error.add_css_class("sharpr-compare-error");
        error.set_wrap(true);
        error.set_wrap_mode(gtk4::pango::WrapMode::WordChar);
        error.set_max_width_chars(48);
        error.set_justify(gtk4::Justification::Center);
        error.set_visible(false);
        let column = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        column.set_hexpand(true);
        column.set_valign(gtk4::Align::Center);
        column.set_halign(gtk4::Align::Center);
        column.append(&error);
        Self {
            root,
            name,
            cap,
            badge,
            resolution,
            details,
            column,
            error,
        }
    }
}

mod imp {
    use super::*;

    pub struct ComparePage {
        pub root: gtk4::Box,
        pub(super) header: ModeControls,
        pub view: CompareView,
        pub knockout: RefCell<Option<Knockout>>,
        /// The image each side shows or is loading.
        pub shown: RefCell<[Option<CompareCandidate>; MAX_COMPARE_SLOTS]>,
        /// Per side: the caption in its outer corner, and its error.
        pub(crate) captions: [Caption; MAX_COMPARE_SLOTS],
        pub keep: [gtk4::Button; 2],
        /// Keep Left and Keep Right, mirrored on the centre line.
        pub overlay: gtk4::Grid,
        pub layout: Cell<Option<(i32, usize, Mode)>>,
        pub tiles: [gtk4::Overlay; MAX_COMPARE_SLOTS],
        pub grid_bar: gtk4::Box,
        pub grid_keep: [gtk4::Button; MAX_COMPARE_SLOTS],
        pub grid_labels: [gtk4::Label; MAX_COMPARE_SLOTS],
        pub grid_cells: [gtk4::Box; MAX_COMPARE_SLOTS],
        pub disk_actions: gtk4::Box,
        pub staged_actions: gtk4::Box,
        pub use_original: gtk4::Button,
        pub keep_bar: gtk4::Box,
        /// In the Keep bar's place once one image is left: location + actions.
        pub last_bar: gtk4::Box,
        pub last_line: gtk4::Label,
        pub last_actions: gtk4::Box,
        pub allow_winner_actions: Cell<bool>,
        pub winner_action_cb: RefCell<Option<WinnerActionCallback>>,
        /// Per side: the image couldn't be shown, so it can't be kept.
        pub failed: Cell<[bool; MAX_COMPARE_SLOTS]>,
        /// Per side: the image's size, to mark the larger.
        pub sizes: Cell<[Option<(u32, u32)>; MAX_COMPARE_SLOTS]>,
        pub counter: gtk4::Label,
        pub undo: gtk4::Button,
        pub done: gtk4::Button,
        /// `COMPARE` or `REPLACE`, at the start of the bar (D58).
        pub mode_word: gtk4::Label,
        /// Side by Side / Split / Flip, and Linked zoom: only for a pair.
        pub modes: gtk4::Box,
        pub lock: gtk4::ToggleButton,
        pub actual: gtk4::Button,
        /// Where Done goes and what Undo brings back, named by the caller.
        pub exit_hints: RefCell<(String, String)>,
        pub mode_buttons: RefCell<Vec<gtk4::ToggleButton>>,
        pub close_cb: RefCell<Option<CloseCallback>>,
        /// Per side: counts what the side has shown, so results for an
        /// earlier image are recognised and dropped.
        pub epochs: Cell<[u64; MAX_COMPARE_SLOTS]>,
        /// Per side: one decode at a time, the newest request waiting.
        pub gates: RefCell<[Gate<Job>; MAX_COMPARE_SLOTS]>,
        /// Per side: what the texture holds.
        pub held: RefCell<[Held; MAX_COMPARE_SLOTS]>,
        /// Per side: the screen-sized preview, kept to return to.
        pub previews: RefCell<[Option<gdk4::Texture>; MAX_COMPARE_SLOTS]>,
        pub preview_stamps: Cell<[Option<(u64, i64)>; MAX_COMPARE_SLOTS]>,
        pub(crate) candidates: CandidateStrip,
        /// Replace mode (D49), while reviewing upgrades.
        pub(crate) review: RefCell<Option<replace::Review>>,
        pub(crate) replace_bar: replace::ReplaceBar,
    }

    impl Default for ComparePage {
        fn default() -> Self {
            Self {
                root: gtk4::Box::new(gtk4::Orientation::Vertical, 0),
                header: ModeControls::new(),
                view: CompareView::default(),
                knockout: RefCell::new(None),
                shown: RefCell::default(),
                captions: Default::default(),
                keep: [gtk4::Button::new(), gtk4::Button::new()],
                overlay: gtk4::Grid::new(),
                layout: Cell::default(),
                tiles: Default::default(),
                grid_bar: gtk4::Box::new(gtk4::Orientation::Horizontal, 8),
                grid_keep: Default::default(),
                grid_labels: Default::default(),
                grid_cells: std::array::from_fn(|_| {
                    gtk4::Box::new(gtk4::Orientation::Horizontal, 2)
                }),
                disk_actions: gtk4::Box::new(gtk4::Orientation::Horizontal, 6),
                staged_actions: gtk4::Box::new(gtk4::Orientation::Horizontal, 6),
                use_original: gtk4::Button::with_label("Use as Original"),
                keep_bar: gtk4::Box::new(gtk4::Orientation::Horizontal, 0),
                last_bar: gtk4::Box::new(gtk4::Orientation::Horizontal, 10),
                last_line: gtk4::Label::new(Some("Last image left · Done (Esc) keeps it selected")),
                last_actions: gtk4::Box::new(gtk4::Orientation::Horizontal, 6),
                allow_winner_actions: Cell::new(false),
                winner_action_cb: RefCell::new(None),
                failed: Cell::new([false; MAX_COMPARE_SLOTS]),
                sizes: Cell::new([None; MAX_COMPARE_SLOTS]),
                counter: gtk4::Label::new(None),
                undo: gtk4::Button::new(),
                done: gtk4::Button::new(),
                mode_word: crate::ui::look::mode_word("COMPARE"),
                modes: gtk4::Box::new(gtk4::Orientation::Horizontal, 0),
                lock: gtk4::ToggleButton::with_label("Linked zoom"),
                actual: gtk4::Button::with_label("100%"),
                exit_hints: RefCell::new((
                    "Back to Browse, survivors selected (Esc)".into(),
                    "Bring back the last dismissed image (Ctrl+Z)".into(),
                )),
                mode_buttons: RefCell::new(Vec::new()),
                close_cb: RefCell::new(None),
                epochs: Cell::new([0; MAX_COMPARE_SLOTS]),
                gates: RefCell::new(Default::default()),
                held: RefCell::new([Held::Preview; MAX_COMPARE_SLOTS]),
                previews: RefCell::default(),
                preview_stamps: Cell::default(),
                candidates: CandidateStrip::default(),
                review: RefCell::new(None),
                replace_bar: replace::ReplaceBar::default(),
            }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for ComparePage {
        const NAME: &'static str = "SharprComparePage";
        type Type = super::ComparePage;
        type ParentType = gtk4::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_layout_manager_type::<gtk4::BinLayout>();
        }
    }

    impl ObjectImpl for ComparePage {
        fn constructed(&self) {
            self.parent_constructed();
            super::build(&self.obj());
        }

        fn dispose(&self) {
            self.root.unparent();
        }
    }

    impl WidgetImpl for ComparePage {}
}

fn build(page: &ComparePage) {
    let imp = page.imp();
    imp.root.set_parent(page);
    imp.view.set_vexpand(true);
    // Each image's caption sits in its outer corner and its error in its
    // own half, over the canvas but never in the way of pan and zoom.
    let canvas = gtk4::Overlay::new();
    canvas.set_child(Some(&imp.view));
    let columns = &imp.overlay;
    columns.set_column_homogeneous(true);
    columns.set_row_homogeneous(true);
    columns.set_can_target(false);
    for (side, caption) in imp.captions.iter().enumerate() {
        let cell = &imp.tiles[side];
        cell.set_child(Some(&caption.column));
        cell.add_overlay(&caption.root);
        let corner = if side % 2 == 0 {
            gtk4::Align::Start
        } else {
            gtk4::Align::End
        };
        caption.root.set_halign(corner);
        caption.root.set_valign(gtk4::Align::End);
        caption.root.set_margin_start(12);
        caption.root.set_margin_end(12);
        caption.root.set_margin_bottom(12);
        caption.root.set_can_target(false);
        caption.root.set_visible(false);
        caption.name.set_xalign(if side % 2 == 0 { 0. } else { 1. });
    }
    canvas.add_overlay(columns);
    imp.root.append(&canvas);
    {
        let weak = page.downgrade();
        imp.view.connect_view_changed(move || {
            if let Some(page) = weak.upgrade() {
                page.update_sides();
                page.check_resolution();
            }
        });
    }
    // Look prototype: a neutral canvas in both themes (I14).
    imp.view.add_css_class("sharpr-canvas");
    imp.root.add_css_class("background");

    // These controls live in the window's existing top bar (D28).
    let toolbar = &imp.header.start;
    toolbar.append(&imp.mode_word);
    let modes = &imp.modes;
    modes.add_css_class("linked");
    let mut buttons = Vec::new();
    for (label, tooltip, mode) in [
        (
            "Side by Side",
            "Both images next to each other",
            Mode::SideBySide,
        ),
        (
            "Split",
            "One image each side of a divider you can drag",
            Mode::Split,
        ),
        ("Flip", "One image at a time; Space switches", Mode::Flip),
        ("Grid", "Show up to four images together (G)", Mode::Grid),
    ] {
        let button = gtk4::ToggleButton::new();
        if mode == Mode::Flip {
            // Space flips: the key shows on the control it triggers.
            let content = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
            content.append(&gtk4::Label::new(Some(label)));
            content.append(&crate::ui::look::keycap("Space"));
            button.set_child(Some(&content));
            button.update_property(&[gtk4::accessible::Property::Label(label)]);
        } else {
            button.set_label(label);
        }
        button.set_tooltip_text(Some(tooltip));
        if let Some(first) = buttons.first() {
            button.set_group(Some(first));
        }
        let weak = page.downgrade();
        button.connect_toggled(move |button| {
            if let (true, Some(page)) = (button.is_active(), weak.upgrade()) {
                let imp = page.imp();
                if imp.view.mode() == mode {
                    return;
                }
                imp.view.set_mode(mode);
                if let Some(k) = imp.knockout.borrow_mut().as_mut() {
                    match mode {
                        Mode::Grid => k.set_visible_slots(MAX_COMPARE_SLOTS),
                        Mode::Flip => {}
                        _ => k.set_visible_slots(2),
                    }
                }
                page.refresh();
            }
        });
        modes.append(&button);
        buttons.push(button);
    }
    *imp.mode_buttons.borrow_mut() = buttons;
    toolbar.append(modes);
    let toolbar = &imp.header.center;
    let lock = &imp.lock;
    lock.set_active(true);
    lock.set_tooltip_text(Some("Zoom and pan all images together"));
    {
        let weak = page.downgrade();
        lock.connect_toggled(move |button| {
            if let Some(page) = weak.upgrade() {
                page.imp().view.set_locked(button.is_active());
                page.update_actual_tooltip();
            }
        });
    }
    toolbar.append(lock);
    let fit = gtk4::Button::with_label("Fit");
    fit.set_tooltip_text(Some("Fit all images (or double-click)"));
    let actual = &imp.actual;
    {
        let weak = page.downgrade();
        fit.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                page.imp().view.set_zoom(None);
            }
        });
        let weak = page.downgrade();
        actual.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                page.imp().view.set_zoom(Some(1.0));
            }
        });
    }
    toolbar.append(&fit);
    toolbar.append(actual);
    page.update_actual_tooltip();
    imp.counter.add_css_class("numeric");
    let toolbar = &imp.header.end;
    imp.undo
        .set_child(Some(&crate::ui::look::key_label("Undo", "Ctrl+Z")));
    imp.undo
        .update_property(&[gtk4::accessible::Property::Label("Undo")]);
    imp.undo.add_css_class("flat");
    {
        let weak = page.downgrade();
        imp.undo.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                page.undo();
            }
        });
    }
    toolbar.append(&imp.undo);
    let close = &imp.done;
    close.set_child(Some(&crate::ui::look::key_label("Done", "Esc")));
    close.update_property(&[gtk4::accessible::Property::Label("Done")]);
    page.apply_exit_hints();
    {
        let weak = page.downgrade();
        close.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                if page.reviewing() {
                    page.finish_review();
                } else {
                    page.close();
                }
            }
        });
    }
    // The way out is always last before the window's own controls (D58).
    toolbar.append(close);

    // Keep Left and Keep Right mirrored on the canvas's centre line, each
    // showing its key (D45).
    let bar = &imp.keep_bar;
    bar.set_homogeneous(true);
    bar.set_margin_top(8);
    bar.set_margin_bottom(6);
    for (side, (key, text)) in [("←", "Keep Left"), ("→", "Keep Right")]
        .into_iter()
        .enumerate()
    {
        let keep = &imp.keep[side];
        let content = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
        let label = gtk4::Label::new(Some(text));
        if side == 0 {
            content.append(&crate::ui::look::keycap(key));
            content.append(&label);
        } else {
            content.append(&label);
            content.append(&crate::ui::look::keycap(key));
        }
        keep.set_child(Some(&content));
        keep.add_css_class("sharpr-compare-keep");
        keep.update_property(&[gtk4::accessible::Property::Label(text)]);
        let weak = page.downgrade();
        let which = if side == 0 { Side::Left } else { Side::Right };
        keep.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                page.keep(which);
            }
        });
        let cell = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
        if side == 0 {
            keep.set_halign(gtk4::Align::End);
            keep.set_margin_end(6);
        } else {
            keep.set_halign(gtk4::Align::Start);
            keep.set_margin_start(6);
        }
        keep.set_hexpand(true);
        cell.append(keep);
        bar.append(&cell);
    }
    imp.root.append(bar);
    let grid = &imp.grid_bar;
    grid.add_css_class("sharpr-compare-grid-bar");
    grid.set_homogeneous(true);
    for (slot, cell) in imp.grid_cells.iter().enumerate() {
        let keep = &imp.grid_keep[slot];
        let label = &imp.grid_labels[slot];
        label.set_ellipsize(gtk4::pango::EllipsizeMode::End);
        let content = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        content.set_halign(gtk4::Align::Center);
        content.append(&crate::ui::look::keycap(&(slot + 1).to_string()));
        content.append(label);
        keep.set_child(Some(&content));
        keep.set_hexpand(true);
        let dismiss = gtk4::Button::with_label("×");
        let tip = format!("Dismiss tile {} (Shift+{})", slot + 1, slot + 1);
        dismiss.set_tooltip_text(Some(&tip));
        dismiss.update_property(&[gtk4::accessible::Property::Label(&tip)]);
        for (button, remove) in [(keep, false), (&dismiss, true)] {
            let weak = page.downgrade();
            button.connect_clicked(move |_| {
                if let Some(page) = weak.upgrade() {
                    page.play_grid(slot, remove)
                }
            });
            cell.append(button);
        }
        grid.append(cell);
    }
    imp.root.append(grid);
    let last_bar = &imp.last_bar;
    last_bar.set_halign(gtk4::Align::Center);
    last_bar.set_margin_top(8);
    last_bar.set_margin_bottom(6);
    last_bar.set_margin_start(12);
    last_bar.set_margin_end(12);
    last_bar.set_visible(false);
    let last = &imp.last_line;
    last.add_css_class("sharpr-compare-last");
    last.set_ellipsize(gtk4::pango::EllipsizeMode::Start);
    last.set_max_width_chars(44);
    last.set_visible(false);
    last_bar.append(last);
    let actions = &imp.last_actions;
    actions.set_visible(false);
    for (label, tooltip, action) in [
        (
            "Copy Files",
            "Close Compare and copy this file to the clipboard",
            WinnerAction::CopyFiles,
        ),
        (
            "Copy to Folder…",
            "Close Compare and copy this image to another folder",
            WinnerAction::CopyToFolder,
        ),
        (
            "Move to Folder…",
            "Close Compare and move this image to another folder",
            WinnerAction::MoveToFolder,
        ),
        (
            "Add to Bench…",
            "Close Compare and add this image to a bench",
            WinnerAction::AddToBench,
        ),
        (
            "Reveal",
            "Close Compare and reveal this file in your file manager",
            WinnerAction::Reveal,
        ),
    ] {
        let btn = gtk4::Button::with_label(label);
        btn.add_css_class("flat");
        btn.set_tooltip_text(Some(tooltip));
        let weak = page.downgrade();
        btn.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                page.trigger_winner_action(action.clone());
            }
        });
        imp.disk_actions.append(&btn);
    }
    actions.append(&imp.disk_actions);
    actions.append(&imp.staged_actions);
    for (button, action) in [
        (
            gtk4::Button::with_label("Save Winner to Folder…"),
            WinnerAction::SaveToFolder,
        ),
        (imp.use_original.clone(), WinnerAction::UseAsOriginal(None)),
    ] {
        let weak = page.downgrade();
        button.connect_clicked(move |_| {
            if let Some(page) = weak.upgrade() {
                page.trigger_winner_action(action.clone())
            }
        });
        imp.staged_actions.append(&button);
    }
    last_bar.append(actions);
    imp.root.append(last_bar);
    replace::build(page);
    imp.candidates.build(page, &imp.counter);
    imp.root.append(&imp.candidates.root);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEST: AtomicU64 = AtomicU64::new(1);

    fn test_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "sharpr-compare-{name}-{}-{}",
            std::process::id(),
            NEXT_TEST.fetch_add(1, Ordering::Relaxed)
        ))
    }

    #[test]
    fn staged_preview_renders_recipe_without_an_origin_file() {
        use crate::edit::staging::{StagedBuffer, StagingStack};
        let path = test_path("absent.png");
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::RgbImage::new(80, 40)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        let stack = StagingStack::new(
            path.clone(),
            StagedBuffer::from_bytes(bytes.into_inner(), "PNG").unwrap(),
        );
        let mut candidate = stack.original().clone();
        candidate.recipe.turns = 1;
        let source = CompareSource::Staged {
            origin_path: path.clone(),
            candidate: candidate.into(),
        };
        let preview = decode_source(&source, Tier::Preview, 20).unwrap();
        assert_eq!(preview.image, (40, 80));
        assert_eq!((preview.width, preview.height), (10, 20));
        assert!(!path.exists());
    }
    #[test]
    fn missing_file_returns_visible_error_text() {
        let path = test_path("missing.png");
        let error = decode_source(&CompareSource::File(path.clone()), Tier::Full, 2560)
            .err()
            .unwrap();
        assert!(error.contains("Could not load"));
        assert!(error.contains("missing.png"));
    }

    #[test]
    fn corrupt_file_returns_visible_error_text() {
        let path = test_path("corrupt.png");
        std::fs::write(&path, b"not an image").unwrap();
        let error = decode_source(&CompareSource::File(path.clone()), Tier::Full, 2560)
            .err()
            .unwrap();
        assert!(error.contains("Could not load"));
        std::fs::remove_file(path).unwrap();
    }

    /// Work Order item 32: AVIF and HEIC open in Compare through glycin,
    /// and the summary gives their size though the header can't be read.
    #[test]
    fn avif_and_heic_decode_with_their_size() {
        for (mime, name) in [("image/avif", "avif"), ("image/heif", "heic")] {
            let path = test_path("green").with_extension(name);
            crate::visual_search::prepare::write_green_heif(mime, &path);
            let full = decode_source(&CompareSource::File(path.clone()), Tier::Full, 2560).unwrap();
            assert_eq!((full.width, full.height), (1600, 900), "{name}");
            let middle = ((450 * 1600 + 800) * 4) as usize;
            let [r, g, b, _] = full.pixels[middle..middle + 4] else {
                unreachable!()
            };
            assert!(g > 150 && r < 80 && b < 90, "{name}: {r},{g},{b}");
            let preview =
                decode_source(&CompareSource::File(path.clone()), Tier::Preview, 2560).unwrap();
            assert_eq!(preview.image, (1600, 900), "{name}");
            let (resolution, details, size) =
                summary(&CompareSource::File(path.clone()), Some(preview.image));
            assert_eq!(resolution, "1600 × 900", "{name}");
            assert_eq!(size, Some((1600, 900)), "{name}");
            assert!(details.starts_with(" · "), "{name}: {details}");
            std::fs::remove_file(path).unwrap();
        }
    }
}
