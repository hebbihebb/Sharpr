//! The window's side of versions: what is undecided across the library, the
//! copies open in other programs, and opening a picture on a version.
use super::*;
use crate::edit::vault::{Standing, Vault};
use crate::ui::receipt::{Receipt, ReceiptKey};

/// How often the copies open in other programs are looked at.
const LOOK_EVERY: std::time::Duration = std::time::Duration::from_secs(2);
/// What the review has under its picture.
const REVIEW_FOOT: i32 = 46;
/// How long a folder may take to open before Edit gives up waiting for it.
const OPENING: std::time::Duration = std::time::Duration::from_secs(20);

#[derive(Default)]
pub(super) struct VersionNotes {
    /// Pictures with versions the user hasn't decided about.
    pub(super) undecided: RefCell<Vec<PathBuf>>,
    /// Results of batches waiting in the review.
    pub(super) review: Cell<usize>,
    counting: Cell<bool>,
    again: Cell<bool>,
    watching: Cell<bool>,
    line: RefCell<Option<(gtk4::Box, gtk4::Label)>>,
}

impl SharprWindow {
    fn versions_vault(&self) -> Option<Arc<Vault>> {
        self.imp().state.borrow().originals.clone()
    }

    /// Once the vault is sound again after a start.
    pub(super) fn start_versions(&self) {
        self.versions_changed();
        self.watch_open_copies();
        self.start_ai_queue();
    }

    /// Counts again what is undecided, on a worker.
    pub(crate) fn versions_changed(&self) {
        let notes = &self.imp().version_notes;
        if notes.counting.replace(true) {
            notes.again.set(true);
            return;
        }
        let Some(vault) = self.versions_vault() else {
            notes.counting.set(false);
            return;
        };
        let (tx, rx) = async_channel::bounded(1);
        std::thread::spawn(move || {
            let records = vault.all();
            let review = records
                .iter()
                .flat_map(|record| &record.versions)
                .filter(|version| matches!(version.standing, Standing::Review(_)))
                .count();
            let undecided = vault.undecided();
            let _ = tx.send_blocking((undecided, review));
        });
        let weak = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let found = rx.recv().await;
            let Some(win) = weak.upgrade() else { return };
            let notes = &win.imp().version_notes;
            notes.counting.set(false);
            if let Ok((undecided, review)) = found {
                notes.undecided.replace(undecided);
                notes.review.set(review);
                win.show_review_line();
                win.undecided_changed();
            }
            if notes.again.take() {
                win.versions_changed();
            }
        });
    }

    /// The line over the viewer that leads to the review.
    pub(super) fn build_review_line(&self) -> gtk4::Box {
        let bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        bar.set_widget_name("review-line");
        bar.add_css_class("sharpr-review-line");
        bar.set_visible(false);
        let label = gtk4::Label::new(None);
        label.set_xalign(0.0);
        label.set_hexpand(true);
        label.set_ellipsize(pango::EllipsizeMode::End);
        let review = gtk4::Button::with_label("Review");
        review.add_css_class("flat");
        let weak = self.downgrade();
        review.connect_clicked(move |_| {
            if let Some(win) = weak.upgrade() {
                win.open_version_review();
            }
        });
        bar.append(&label);
        bar.append(&review);
        self.imp()
            .version_notes
            .line
            .replace(Some((bar.clone(), label)));
        bar
    }

    fn show_review_line(&self) {
        let notes = &self.imp().version_notes;
        if let Some((bar, label)) = notes.line.borrow().as_ref() {
            let count = notes.review.get();
            bar.set_visible(count > 0);
            label.set_text(&match count {
                1 => "1 result is waiting for your choice".to_string(),
                n => format!("{n} results are waiting for your choice"),
            });
        }
    }

    /// The sidebar shows how many pictures have something undecided.
    fn undecided_changed(&self) {
        let (count, open) = {
            let state = self.imp().state.borrow();
            let undecided = self.imp().version_notes.undecided.borrow();
            let roots = state.settings.library_roots();
            let count = undecided
                .iter()
                .filter(|path| crate::buckets::visible(path, &roots, &state.disabled_folders))
                .count();
            (count, state.scope.clone())
        };
        if let Some(sidebar) = self.imp().sidebar.borrow().as_ref() {
            sidebar.set_undecided(count);
        }
        let undecided = crate::buckets::UNDECIDED;
        if open == ViewScope::Collection(undecided) {
            self.refresh_bucket_if_members_changed(undecided);
        }
    }

    /// Keeps the versions of `paths` without choosing one, which takes the
    /// pictures off the Undecided bench.
    pub(super) fn decide_versions_of(&self, paths: Vec<PathBuf>) {
        let Some(vault) = self.versions_vault() else {
            return;
        };
        let (tx, rx) = async_channel::bounded(1);
        let (deciding, shown) = (vault.clone(), paths.clone());
        std::thread::spawn(move || {
            let _ = tx.send_blocking(deciding.decide(&paths));
        });
        let weak = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let Ok(result) = rx.recv().await else { return };
            let Some(win) = weak.upgrade() else { return };
            let decided = match result {
                Ok(decided) => decided,
                Err(error) => {
                    win.add_receipt(Receipt::new(&error.to_string()));
                    win.versions_changed();
                    return;
                }
            };
            win.bench_changed(crate::buckets::UNDECIDED, &shown, true);
            win.versions_changed();
            let receipt = Receipt::new(&match shown.len() {
                1 => "Took 1 image off Undecided. Its versions are kept".to_string(),
                n => format!("Took {n} images off Undecided. Their versions are kept"),
            });
            receipt.set_timeout(10);
            let weak = win.downgrade();
            receipt.add_action("Undo", Some(ReceiptKey::Undo), move || {
                let (vault, decided) = (vault.clone(), decided.clone());
                let (tx, rx) = async_channel::bounded(1);
                std::thread::spawn(move || {
                    let _ = tx.send_blocking(vault.reopen(&decided).is_ok());
                });
                let (weak, shown) = (weak.clone(), shown.clone());
                glib::MainContext::default().spawn_local(async move {
                    let _ = rx.recv().await;
                    if let Some(win) = weak.upgrade() {
                        win.bench_changed(crate::buckets::UNDECIDED, &shown, false);
                        win.versions_changed();
                    }
                });
            });
            win.add_receipt(receipt);
        });
    }

    /// Changes what becomes of versions, on a worker.
    pub(crate) fn set_version_standing(
        &self,
        path: PathBuf,
        record: String,
        versions: Vec<String>,
        standing: Standing,
    ) {
        let Some(vault) = self.versions_vault() else {
            return;
        };
        let (tx, rx) = async_channel::bounded(1);
        std::thread::spawn(move || {
            let _ = tx.send_blocking(vault.set_standing(&record, &versions, standing));
        });
        let weak = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let Ok(result) = rx.recv().await else { return };
            let Some(win) = weak.upgrade() else { return };
            if let Err(error) = result {
                win.add_receipt(Receipt::new(&error.to_string()));
            }
            win.versions_changed();
            if let Some(edit) = win.edit_session() {
                edit.reload_versions(&path);
            }
        });
    }

    /// Looks every other second for what other programs saved, as long as a
    /// copy is open somewhere.
    pub(crate) fn watch_open_copies(&self) {
        let notes = &self.imp().version_notes;
        let Some(vault) = self.versions_vault() else {
            return;
        };
        if notes.watching.replace(true) {
            return;
        }
        let weak = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            loop {
                let (tx, rx) = async_channel::bounded(1);
                let vault = vault.clone();
                std::thread::spawn(move || {
                    let open = vault.has_handoffs();
                    let came = open.then(|| vault.collect_handoffs());
                    let _ = tx.send_blocking(came);
                });
                let came = rx.recv().await.ok().flatten();
                let Some(win) = weak.upgrade() else { return };
                let Some(came) = came else {
                    win.imp().version_notes.watching.set(false);
                    return;
                };
                for (path, program) in came.updated {
                    win.program_saved(path, &program);
                }
                for (program, file) in came.own_format {
                    win.add_receipt(Receipt::new(&format!(
                        "{program} saved {file}, which only it can read. Export a PNG there to \
                         see it here"
                    )));
                }
                drop(win);
                glib::timeout_future(LOOK_EVERY).await;
            }
        });
    }

    fn program_saved(&self, path: PathBuf, program: &str) {
        self.versions_changed();
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let receipt = Receipt::new(&format!("{program} saved {name}. It is a version here"));
        receipt.set_timeout(0);
        if let Some(edit) = self.edit_session().filter(|edit| edit.path() == path) {
            edit.reload_versions(&path);
            receipt.set_timeout(8);
        } else {
            let weak = self.downgrade();
            receipt.add_action("Open", Some(ReceiptKey::Open), move || {
                if let Some(win) = weak.upgrade() {
                    win.edit_version(path.clone(), None);
                }
            });
        }
        self.add_receipt(receipt);
    }

    /// Opens Edit mode on the picture at `path`, wherever it is, and shows
    /// `version` of it.
    pub(crate) fn edit_version(&self, path: PathBuf, version: Option<String>) {
        if let Some(edit) = self.edit_session() {
            if edit.path() == path {
                if let Some(version) = version {
                    edit.show_version(crate::ui::edit_mode::Shown::Version(version));
                }
            } else {
                edit.open_other(path, version);
            }
            return;
        }
        if self.table_active() {
            self.exit_table();
        }
        if !self.browse_live() {
            self.add_receipt(Receipt::new("Finish this first, then open it"));
            return;
        }
        self.show_in_browse(path.clone(), move |win| {
            win.edit_picture(path.clone(), None);
            if let (Some(edit), Some(version)) = (win.edit_session(), version) {
                edit.show_version(crate::ui::edit_mode::Shown::Version(version));
            }
        });
    }

    /// Selects `path`, opening its folder if it isn't listed now.
    pub(crate) fn show_in_browse(&self, path: PathBuf, then: impl FnOnce(&SharprWindow) + 'static) {
        let listed = |win: &SharprWindow| {
            let state = win.imp().state.borrow();
            !state.library.is_loading_folder() && state.library.index_of_path(&path).is_some()
        };
        if !listed(self) {
            let open = self.imp().open_folder_cb.borrow().clone();
            let (Some(open), Some(folder)) = (open, path.parent()) else {
                return;
            };
            if !path.is_file() {
                self.add_receipt(Receipt::new("That picture isn't there any more"));
                return;
            }
            if let Some(sidebar) = self.imp().sidebar.borrow().clone() {
                sidebar.reveal_folder(folder);
            }
            *self.imp().pending_created_copy.borrow_mut() = Some(path.clone());
            open(folder.to_path_buf());
        }
        let weak = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let end = Instant::now() + OPENING;
            loop {
                {
                    let Some(win) = weak.upgrade() else { return };
                    let state = win.imp().state.borrow();
                    let here = !state.library.is_loading_folder()
                        && state.library.index_of_path(&path).is_some();
                    drop(state);
                    if here && win.browse_live() {
                        win.select_path(&path);
                        then(&win);
                        return;
                    }
                    if Instant::now() > end {
                        return;
                    }
                }
                glib::timeout_future(std::time::Duration::from_millis(40)).await;
            }
        });
    }

    /// Opens the results of batches that wait for an answer.
    pub(crate) fn open_version_review(&self) {
        if !self.browse_live() {
            self.add_receipt(Receipt::new("Finish this first, then open the review"));
            return;
        }
        if let Some(vault) = self.versions_vault() {
            crate::ui::review_page::open(self, vault);
        }
    }

    pub(crate) fn review_session(&self) -> Option<crate::ui::review_page::ReviewSession> {
        self.imp().review_session.borrow().clone()
    }

    /// Puts the review on screen, or takes it away again.
    pub(crate) fn show_review(
        &self,
        session: Option<crate::ui::review_page::ReviewSession>,
        page: &gtk4::Box,
        controls: Option<&mode_header::ModeControls>,
    ) {
        let opening = session.is_some();
        if let Some(line) = self.receipt_line() {
            line.lift(if opening { REVIEW_FOOT } else { 0 });
        }
        *self.imp().review_session.borrow_mut() = session;
        self.set_mode_header(controls);
        let Some(stack) = self.imp().content_stack.borrow().clone() else {
            return;
        };
        if opening {
            stack.add_named(page, Some("review"));
            stack.set_visible_child_name("review");
        } else {
            stack.set_visible_child_name("viewer");
            stack.remove(page);
            if let Some(strip) = self.imp().filmstrip.borrow().as_ref() {
                strip.take_focus();
            }
        }
    }

    /// Puts results back into the review with the answers they had.
    pub(crate) fn reopen_review(&self, answers: Vec<(String, String, crate::edit::vault::Mark)>) {
        let Some(vault) = self.versions_vault() else {
            return;
        };
        let (tx, rx) = async_channel::bounded(1);
        std::thread::spawn(move || {
            for (record, version, mark) in answers {
                let _ = vault.set_standing(&record, &[version], Standing::Review(mark));
            }
            let _ = tx.send_blocking(());
        });
        let weak = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let _ = rx.recv().await;
            if let Some(win) = weak.upgrade() {
                win.versions_changed();
            }
        });
    }
}
