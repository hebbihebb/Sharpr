//! The row under the picture in Edit mode: the original, what is in the
//! folder, and every other version. Clicking one shows it; nothing changes
//! in the folder until it is used.

use super::*;
use crate::edit::format;
use crate::edit::vault::{Record, Standing};

/// What the row takes of the window, with its line above.
pub(super) const ROW_HEIGHT: i32 = 126;
const THUMB: (i32, i32) = (112, 70);
/// Thumbnails are made at this size, sharp on a doubled screen.
const THUMB_EDGE: u32 = 256;

/// What the canvas shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Shown {
    /// The picture as it is in its folder.
    #[default]
    Folder,
    Original,
    /// A version, by its id.
    Version(String),
    Staged(String),
}

/// One card of the row.
#[derive(Clone, Debug)]
pub(super) struct Card {
    pub shown: Shown,
    pub label: String,
    pub undecided: bool,
    linked: bool,
    pub in_folder: bool,
    base: PathBuf,
    /// What its thumbnail shows: the content and the recipe.
    key: String,
    recipe: Recipe,
}

#[derive(Default)]
pub(super) struct Row {
    pub bar: gtk4::ScrolledWindow,
    cards: gtk4::Box,
    pub(super) listed: RefCell<Vec<Card>>,
    buttons: RefCell<Vec<(Shown, gtk4::Button)>>,
    thumbs: RefCell<std::collections::HashMap<String, gdk4::Texture>>,
    /// Counts rebuilds, so a late thumbnail worker stops.
    round: Arc<AtomicU64>,
}

impl Row {
    pub fn new() -> Self {
        let row = Self {
            cards: gtk4::Box::new(gtk4::Orientation::Horizontal, 6),
            ..Self::default()
        };
        row.bar
            .set_policy(gtk4::PolicyType::Automatic, gtk4::PolicyType::Never);
        row.bar.add_css_class("sharpr-version-row");
        row.bar.set_widget_name("edit-versions");
        row.bar.set_child(Some(&row.cards));
        row.bar.set_visible(false);
        row.bar
            .update_property(&[gtk4::accessible::Property::Label("Versions")]);
        row
    }
}

fn key(hash: &str, recipe: &Recipe) -> String {
    format!(
        "{hash} {}",
        serde_json::to_string(recipe).unwrap_or_default()
    )
}

/// The cards for a picture: the original first, then what is in the folder
/// when it is none of the versions, then the versions, oldest first.
pub(super) fn cards(
    vault: &Vault,
    opened: &Opened,
    path: &Path,
    folder: &(String, Recipe),
) -> Vec<Card> {
    let Some(record) = &opened.record else {
        return Vec::new();
    };
    let here = |hash: &str, recipe: &Recipe| hash == folder.0 && *recipe == folder.1;
    let card = |shown, label: &str, base: PathBuf, hash: &str, recipe: &Recipe| Card {
        in_folder: here(hash, recipe),
        shown,
        label: label.into(),
        undecided: false,
        linked: false,
        base,
        key: key(hash, recipe),
        recipe: recipe.clone(),
    };
    let plain = Recipe::default();
    let original = &record.original;
    let mut cards = vec![card(
        Shown::Original,
        "Original",
        vault.file(record, original),
        &original.hash,
        &plain,
    )];
    for version in record.shown() {
        let (base, hash) = match (version.kept(), version.link()) {
            (Some(kept), _) => (vault.file(record, kept), kept.hash.clone()),
            (None, Some(link)) => (link.clone(), link.to_string_lossy().into_owned()),
            (None, None) => continue,
        };
        let shown = Shown::Version(version.id.clone());
        let mut card = card(shown, &version.label, base, &hash, &version.recipe);
        card.undecided = version.is_undecided();
        card.linked = version.link().is_some();
        cards.push(card);
    }
    if cards.iter().all(|card| !card.in_folder) {
        let base = record
            .kept_file(&folder.0)
            .map_or_else(|| path.to_path_buf(), |kept| vault.file(record, kept));
        let label = if opened.changed_outside {
            "Changed elsewhere"
        } else {
            "Edited"
        };
        cards.insert(1, card(Shown::Folder, label, base, &folder.0, &folder.1));
    }
    cards
}

fn thumbnail(card: &Card) -> Option<Pixels> {
    let bytes = std::fs::read(&card.base).ok()?;
    let image = format::decode(&bytes).ok()?;
    let small = image.thumbnail(THUMB_EDGE * 2, THUMB_EDGE * 2);
    // A recipe is in fractions, so it fits the small picture too.
    let made = card.recipe.render(&small).unwrap_or(small);
    Some(preview(made, THUMB_EDGE))
}

impl Edit {
    /// Rebuilds the row when its cards changed, and marks the one shown.
    pub(super) fn sync_row(self: &Rc<Self>) {
        let Some(doc) = self.doc() else {
            // Another picture is being read; its row comes with it.
            self.row.bar.set_visible(false);
            return;
        };
        let mut cards = cards(
            &self.vault,
            &doc.opened.borrow(),
            &self.path(),
            &doc.folder.borrow(),
        );
        if let Some(stack) = self.staging.borrow().as_ref() {
            if cards.is_empty() {
                cards.push(Card {
                    shown: Shown::Original,
                    label: "Original".into(),
                    undecided: false,
                    linked: false,
                    in_folder: true,
                    base: self.path(),
                    key: stack.original().buffer.hash.clone(),
                    recipe: Recipe::default(),
                });
            }
            for c in stack.candidates().iter().filter(|c| !c.is_disk_backed) {
                cards.push(Card {
                    shown: Shown::Staged(c.id.clone()),
                    label: c.provenance.badge(),
                    undecided: false,
                    linked: false,
                    in_folder: false,
                    base: PathBuf::new(),
                    key: c.id.clone(),
                    recipe: c.recipe.clone(),
                });
            }
        }
        let same = {
            let listed = self.row.listed.borrow();
            let look = |card: &Card| {
                (
                    card.shown.clone(),
                    card.label.clone(),
                    card.key.clone(),
                    card.undecided,
                    card.in_folder,
                )
            };
            listed.iter().map(look).eq(cards.iter().map(look))
        };
        if !same {
            self.build_row(cards);
        }
        let shown = doc.shown.borrow().clone();
        let listed = self.row.listed.borrow();
        for (card, (_, button)) in listed.iter().zip(self.row.buttons.borrow().iter()) {
            let active = card.shown == shown || (shown == Shown::Folder && card.in_folder);
            if active {
                button.add_css_class("active");
            } else {
                button.remove_css_class("active");
            }
            button.set_sensitive(!self.busy.get() && self.paint.borrow().is_none());
        }
        self.row.bar.set_visible(listed.len() > 1);
    }

    fn build_row(self: &Rc<Self>, cards: Vec<Card>) {
        let row = &self.row;
        let round = row.round.fetch_add(1, Ordering::AcqRel) + 1;
        while let Some(old) = row.cards.first_child() {
            row.cards.remove(&old);
        }
        let mut buttons = Vec::new();
        let mut missing = Vec::new();
        for card in &cards {
            let button = gtk4::Button::new();
            button.add_css_class("flat");
            button.add_css_class("sharpr-version-card");
            button.set_focus_on_click(false);
            let column = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
            let picture = gtk4::Picture::new();
            picture.set_size_request(THUMB.0, THUMB.1);
            picture.set_can_shrink(true);
            match self
                .previews
                .borrow()
                .get(&card.key)
                .cloned()
                .or_else(|| row.thumbs.borrow().get(&card.key).cloned())
            {
                Some(texture) => picture.set_paintable(Some(&texture)),
                None => missing.push((card.clone(), picture.downgrade())),
            }
            column.append(&picture);
            let label = gtk4::Label::new(Some(&card.label));
            label.set_ellipsize(pango::EllipsizeMode::End);
            label.set_max_width_chars(if matches!(card.shown, Shown::Staged(_)) {
                22
            } else {
                14
            });
            column.append(&label);
            let tag = match (card.in_folder, card.undecided) {
                (true, _) => "In the folder",
                (false, true) => "New",
                _ if matches!(card.shown, Shown::Staged(_)) => "Staged",
                (false, false) => "",
            };
            let tag_label = gtk4::Label::new(Some(tag));
            tag_label.add_css_class("sharpr-version-tag");
            if tag == "Staged" {
                tag_label.add_css_class("sharpr-keys-osd");
            }
            if card.undecided && !card.in_folder {
                tag_label.add_css_class("new");
            }
            column.append(&tag_label);
            button.set_child(Some(&column));
            button.set_tooltip_text(Some(&card.label));
            let spoken = format!("{} {tag}", card.label);
            button.update_property(&[gtk4::accessible::Property::Label(spoken.trim())]);
            let (weak, shown) = (Rc::downgrade(self), card.shown.clone());
            button.connect_clicked(move |_| {
                if let Some(edit) = weak.upgrade() {
                    edit.leave(Next::Version(shown.clone()));
                }
            });
            row.cards.append(&button);
            buttons.push((card.shown.clone(), button));
        }
        row.buttons.replace(buttons);
        row.listed.replace(cards);
        if missing.is_empty() {
            return;
        }
        let current = row.round.clone();
        let work: Vec<Card> = missing.iter().map(|(card, _)| card.clone()).collect();
        let (tx, rx) = async_channel::unbounded();
        std::thread::spawn(move || {
            for card in work {
                if current.load(Ordering::Acquire) != round {
                    return;
                }
                let _one = READING.lock().unwrap_or_else(|e| e.into_inner());
                if tx
                    .send_blocking((card.key.clone(), thumbnail(&card)))
                    .is_err()
                {
                    return;
                }
            }
        });
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            while let Ok((key, pixels)) = rx.recv().await {
                let Some(edit) = weak.upgrade() else { return };
                let Some(pixels) = pixels else { continue };
                let Ok(texture) = texture(pixels).downcast::<gdk4::Texture>() else {
                    continue;
                };
                for (card, picture) in &missing {
                    if let Some(picture) = picture.upgrade().filter(|_| card.key == key) {
                        picture.set_paintable(Some(&texture));
                    }
                }
                edit.row.thumbs.borrow_mut().insert(key, texture);
            }
        });
    }

    /// Shows another version on the canvas.
    pub(super) fn show_version(self: &Rc<Self>, shown: Shown) {
        let already = self.doc().is_some_and(|doc| *doc.shown.borrow() == shown);
        if already {
            self.sync();
            return;
        }
        if let Some(doc) = self.doc() {
            // Whatever was unsaved has been asked about.
            doc.shape.set(doc.saved.get());
            if let Shown::Staged(id) = &shown {
                let Some(c) = self
                    .staging
                    .borrow()
                    .as_ref()
                    .and_then(|s| s.get(id))
                    .cloned()
                else {
                    return;
                };
                self.request.fetch_add(1, Ordering::AcqRel);
                let mut opened = doc.opened.borrow().clone();
                opened.base_hash = c.buffer.hash;
                opened.recipe = Recipe::default();
                let folder = doc.folder.borrow().clone();
                self.show(Read {
                    opened,
                    shown,
                    folder,
                    baked: true,
                    base: c.buffer.dimensions,
                    preview: None,
                });
                if let Some(d) = self.doc() {
                    if let (Some(original), Some(stack)) = (
                        self.previews.borrow().get("original"),
                        self.staging.borrow().as_ref(),
                    ) {
                        d.original.replace(Some((
                            original.clone().upcast(),
                            stack.original().buffer.dimensions,
                        )));
                    }
                    d.hinted.set(true);
                }
                return;
            }
        }
        self.want.replace(shown);
        self.read(Duration::ZERO);
    }

    /// V: the next version, round and round.
    pub(super) fn next_version(self: &Rc<Self>, back: bool) {
        let Some(doc) = self.editable() else { return };
        let next = {
            let listed = self.row.listed.borrow();
            if listed.len() < 2 {
                return;
            }
            let shown = doc.shown.borrow();
            let at = listed
                .iter()
                .position(|c| c.shown == *shown || (*shown == Shown::Folder && c.in_folder))
                .unwrap_or(0);
            let step = if back { listed.len() - 1 } else { 1 };
            let card = &listed[(at + step) % listed.len()];
            card.shown.clone()
        };
        self.leave(Next::Version(next));
    }

    /// Puts what the canvas shows aside as a version of its own.
    pub(super) fn keep_aside(self: &Rc<Self>) {
        if self.editable().is_none() {
            return;
        }
        if let Some(c) = self.active_stage() {
            let id = c.id.clone();
            let expected = self.doc().unwrap().opened.borrow().hash.clone();
            self.change_versions(
                move |vault, path| {
                    let record = vault.begin(path)?;
                    if record.head.hash != expected {
                        return Err(SaveError::Changed);
                    }
                    let bytes = c.buffer.png(&c.recipe)?;
                    Ok(vault
                        .add_version(&record.id, &c.provenance.badge(), &bytes, Standing::Decided)?
                        .0)
                },
                move |edit, record| {
                    let next = record
                        .versions
                        .last()
                        .map(|v| Shown::Version(v.id.clone()))
                        .unwrap_or_default();
                    edit.drop_stage(&id);
                    edit.take_record(record);
                    edit.show_version(next);
                },
            );
            return;
        }
        let Some(doc) = self.editable().filter(|doc| doc.changed()) else {
            return;
        };
        let (base, recipe) = (doc.opened.borrow().base_hash.clone(), doc.recipe());
        let shape = doc.shape.get();
        self.change_versions(
            move |vault, path| vault.keep_version(path, &base, &recipe),
            move |edit, record| {
                let id = record.versions.last().map(|v| v.id.clone());
                edit.take_record(record);
                // The canvas shows the new version now.
                if let (Some(doc), Some(id)) = (edit.doc(), id) {
                    if doc.shape.get() == shape {
                        doc.saved.set(shape);
                        doc.shown.replace(Shown::Version(id.clone()));
                        edit.want.replace(Shown::Version(id));
                    }
                }
                edit.say("Kept as a version. The folder has the same picture as before");
            },
        );
    }

    /// Drops the version the canvas shows, with Undo.
    pub(super) fn remove_version(self: &Rc<Self>) {
        let Some(doc) = self.editable() else { return };
        if let Some(c) = self.active_stage() {
            let parent = self.drop_stage(&c.id);
            self.show_version(parent);
            return;
        }
        let Shown::Version(version) = doc.shown.borrow().clone() else {
            return;
        };
        let (id, before) = {
            let opened = doc.opened.borrow();
            let Some(record) = &opened.record else { return };
            let Some(found) = record.version(&version) else {
                return;
            };
            (record.id.clone(), found.standing)
        };
        let path = self.path();
        let gone = [version];
        let (drop_id, dropped) = (id.clone(), gone.clone());
        self.change_versions(
            move |vault, _| vault.set_standing(&drop_id, &dropped, Standing::Dropped),
            move |edit, record| {
                edit.take_record(record);
                edit.show_version(Shown::Folder);
                let Some(window) = edit.window.upgrade() else {
                    return;
                };
                let receipt = Receipt::new("Version removed");
                receipt.set_timeout(10);
                let weak = window.downgrade();
                receipt.add_action("Undo", Some(ReceiptKey::Undo), move || {
                    if let Some(window) = weak.upgrade() {
                        window.set_version_standing(
                            path.clone(),
                            id.clone(),
                            gone.to_vec(),
                            before,
                        );
                    }
                });
                window.add_receipt(receipt);
            },
        );
    }

    /// Files dropped on the picture become versions: one from the library is
    /// linked where it is, any other is copied.
    pub(super) fn add_files(self: &Rc<Self>, files: Vec<PathBuf>) {
        let here = self.path();
        let files: Vec<PathBuf> = files.into_iter().filter(|file| *file != here).collect();
        let Some(window) = self.window.upgrade().filter(|_| !files.is_empty()) else {
            return;
        };
        let roots = window.app_state().borrow().settings.library_roots();
        let (linked, copied): (Vec<_>, Vec<_>) = files
            .into_iter()
            .partition(|file| roots.iter().any(|root| file.starts_with(root)));
        let trash = copied.clone();
        let text = match (linked.len(), copied.as_slice()) {
            (_, [one]) => format!("Added a copy of {} as a version", file_name(one)),
            (1, []) => format!("Linked {} as a version", file_name(&linked[0])),
            (n, copies) => format!("Added {} versions", n + copies.len()),
        };
        self.change_versions(
            move |vault, path| {
                let mut record = vault.begin(path)?;
                for file in &linked {
                    record = vault.link_version(path, file)?;
                }
                for file in &copied {
                    let bytes = std::fs::read(file)?;
                    let label = file.file_stem().unwrap_or_default().to_string_lossy();
                    record = vault
                        .add_version(&record.id, &label, &bytes, Standing::Decided)?
                        .0;
                }
                Ok(record)
            },
            move |edit, record| {
                let last = record.versions.last().map(|v| v.id.clone());
                edit.take_record(record);
                if let Some(last) = last.filter(|_| !edit.unsaved()) {
                    edit.show_version(Shown::Version(last));
                }
                let Some(window) = edit.window.upgrade() else {
                    return;
                };
                let receipt = Receipt::new(&text);
                receipt.set_timeout(10);
                if !trash.is_empty() {
                    let weak = window.downgrade();
                    let word = if trash.len() == 1 { "file" } else { "files" };
                    receipt.add_action(&format!("Trash the {word}"), None, move || {
                        if let Some(window) = weak.upgrade() {
                            window.trash_paths(trash.clone());
                        }
                    });
                }
                window.add_receipt(receipt);
            },
        );
    }

    /// Changes the notes about this picture on a worker. The picture itself
    /// isn't touched.
    pub(super) fn change_versions(
        self: &Rc<Self>,
        work: impl FnOnce(&Vault, &Path) -> Result<Record, SaveError> + Send + 'static,
        done: impl FnOnce(&Rc<Self>, Record) + 'static,
    ) {
        let (vault, path) = (self.vault.clone(), self.path());
        let request = self.request.load(Ordering::Acquire);
        self.busy.set(true);
        self.sync();
        let (tx, rx) = async_channel::bounded(1);
        std::thread::spawn(move || {
            let _ = tx.send_blocking(work(&vault, &path));
        });
        let weak = Rc::downgrade(self);
        glib::MainContext::default().spawn_local(async move {
            let result = rx
                .recv()
                .await
                .unwrap_or_else(|_| Err(SaveError::Failed("The work stopped unexpectedly".into())));
            let Some(edit) = weak.upgrade() else { return };
            edit.busy.set(false);
            if edit.closed.get() {
                return;
            }
            match result {
                Ok(record) if edit.request.load(Ordering::Acquire) == request => {
                    done(&edit, record);
                }
                Ok(_) => {}
                Err(SaveError::Unchanged) => edit.say("It is a version already"),
                Err(error) => edit.say(&error.to_string()),
            }
            edit.sync();
            if let Some(window) = edit.window.upgrade() {
                window.versions_changed();
            }
            // Something asked for while this was being done.
            let next = edit.pending.borrow().clone();
            if let Some(next) = next.filter(|_| !edit.unsaved()) {
                edit.go(next);
            }
        });
    }

    /// The notes about this picture as they are now.
    pub(super) fn take_record(self: &Rc<Self>, record: Record) {
        if let Some(doc) = self.doc() {
            doc.opened.borrow_mut().record = Some(record);
        }
        self.sync();
    }
}

impl EditSession {
    /// A version of `record` is new. True when the user can see it here.
    pub fn version_arrived(&self, record: &Record, version: &str) -> bool {
        let edit = &self.0;
        if edit.closed.get() || *edit.path.borrow() != record.path || edit.doc().is_none() {
            return false;
        }
        edit.take_record(record.clone());
        // Nothing the user is doing is taken off the canvas.
        let free = !edit.busy.get() && !edit.unsaved() && edit.paint.borrow().is_none();
        if free && edit.pending.borrow().is_none() {
            edit.show_version(Shown::Version(version.into()));
        }
        true
    }

    /// Shows a version, once what is unsaved has been settled.
    pub fn show_version(&self, shown: Shown) {
        if self.0.doc().is_none() {
            self.0.want.replace(shown);
            self.0.read(Duration::ZERO);
        } else {
            self.0.leave(Next::Version(shown));
        }
    }

    /// Opens another picture on one of its versions, after asking about
    /// what is unsaved here.
    pub fn open_other(&self, path: PathBuf, version: Option<String>) {
        self.0.leave(Next::Open(path, version));
    }

    /// Reads the notes about this picture again.
    pub fn reload_versions(&self, path: &Path) {
        let edit = &self.0;
        if edit.path.borrow().as_path() != path || edit.doc().is_none() || edit.busy.get() {
            return;
        }
        edit.change_versions(
            |vault, path| vault.begin(path),
            |edit, record| {
                edit.take_record(record);
            },
        );
    }
}

impl Edit {
    pub(super) fn compare_versions(self: &Rc<Self>) {
        use crate::ui::compare_item::{CompareCandidate, CompareSource};
        let Some(win) = self.window.upgrade() else {
            return;
        };
        if !EditSession(self.clone()).can_compare()
            || self.editable().is_none()
            || win.has_modal_sheet()
        {
            return;
        }
        let cards = self.row.listed.borrow().clone();
        if cards.len() < 2 {
            return;
        }
        let mut items = EditSession(self.clone()).staged_items();
        let origin = self.path();
        let original = self.staging.borrow().as_ref().map(|s| s.original().clone());
        let (tx, rx) = async_channel::bounded(1);
        let request = self.request.load(Ordering::Acquire);
        let weak = Rc::downgrade(self);
        let disabled = win.write_exclusions();
        std::thread::spawn(move || {
            let work = || -> Result<_, String> {
                let mut all = Vec::new();
                for card in cards
                    .into_iter()
                    .filter(|c| !matches!(c.shown, Shown::Staged(_)))
                {
                    disabled.check([origin.as_path(), card.base.as_path()])?;
                    if card.linked {
                        all.push(CompareCandidate::new(
                            CompareSource::File(card.base),
                            Provenance::Linked { label: card.label },
                        ));
                        continue;
                    }
                    if let Some(c) = original.as_ref().filter(|_| card.shown == Shown::Original) {
                        all.extend(CompareCandidate::from_staged(
                            &origin,
                            std::slice::from_ref(c),
                        ));
                        continue;
                    }
                    let buffer = StagedBuffer::from_bytes(
                        std::fs::read(&card.base).map_err(|e| e.to_string())?,
                        crate::ui::compare_item::compare_asset_format(&card.base),
                    )?;
                    let provenance = if card.shown == Shown::Original {
                        Provenance::Original
                    } else {
                        Provenance::Inferred { badge: card.label }
                    };
                    all.extend(CompareCandidate::from_staged(
                        &origin,
                        &[StagedCandidate {
                            id: card.key,
                            parent_id: None,
                            provenance,
                            buffer,
                            recipe: card.recipe,
                            is_disk_backed: true,
                        }],
                    ));
                }
                all.append(&mut items);
                Ok(all)
            };
            let _ = tx.send_blocking(work());
        });
        glib::MainContext::default().spawn_local(async move {
            let Ok(result) = rx.recv().await else { return };
            let Some(edit) = weak
                .upgrade()
                .filter(|e| !e.closed.get() && e.request.load(Ordering::Acquire) == request)
            else {
                return;
            };
            match result {
                Ok(items)
                    if EditSession(edit.clone()).can_compare()
                        && !win.has_modal_sheet()
                        && win.app_state().borrow().scope
                            != crate::ui::state::ViewScope::Compare =>
                {
                    win.enter_compare_candidates(items, true)
                }
                Err(e) => edit.say(&e),
                _ => {}
            }
        });
    }
}
