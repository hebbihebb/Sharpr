//! One file interchange path for Paste and drops. External peers only get COPY.
//! Never infer a move (or a bucket command) from clipboard bytes.
use super::*;
use crate::transfer::{Scope, Snapshot, MAX_ITEMS};
use crate::ui::receipt::Receipt;
use gdk4::{ContentFormats, ContentProvider, DragAction, FileList};
use std::collections::HashSet;

const URIS: &str = "text/uri-list";
const MAX_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone)]
pub(crate) enum Target {
    Folder(PathBuf),
    Bucket(i64),
    Work(i64),
}

#[derive(Clone)]
struct Offer {
    provider: ContentProvider,
    paths: Vec<PathBuf>,
    snapshot: Snapshot,
    cut: bool,
}

#[derive(Default)]
pub(crate) struct Transfers {
    serial: Cell<u64>,
    preparing: Cell<Option<bool>>,
    offer: RefCell<Option<Offer>>,
}

impl Transfers {
    fn advance(&self) -> u64 {
        self.preparing.set(None);
        let n = self.serial.get().wrapping_add(1);
        self.serial.set(n);
        n
    }
}

pub(crate) fn provider(paths: &[PathBuf]) -> Option<ContentProvider> {
    if paths.is_empty() || paths.len() > MAX_ITEMS {
        return None;
    }
    let files: Vec<_> = paths.iter().map(gio::File::for_path).collect();
    let mut bytes = Vec::new();
    for file in &files {
        bytes.extend_from_slice(file.uri().as_bytes());
        bytes.extend_from_slice(b"\r\n");
        if bytes.len() > MAX_BYTES {
            return None;
        }
    }
    Some(ContentProvider::new_union(&[
        ContentProvider::for_value(&FileList::from_array(&files).to_value()),
        ContentProvider::for_bytes(URIS, &glib::Bytes::from_owned(bytes)),
    ]))
}

fn parse_uris(bytes: &[u8]) -> Result<Vec<PathBuf>, String> {
    let mut paths = Vec::new();
    let mut seen = HashSet::new();
    for uri in std::str::from_utf8(bytes)
        .map_err(|_| "Invalid file list")?
        .lines()
    {
        if uri.is_empty() || uri.starts_with('#') {
            continue;
        }
        if !uri.starts_with("file:///") || uri.contains(['\0', '?', '#']) {
            return Err("Only local file URIs are supported".into());
        }
        let path = gio::File::for_uri(uri)
            .path()
            .ok_or("Invalid local file URI")?;
        if seen.insert(path.clone()) {
            paths.push(path);
        }
        if paths.len() > MAX_ITEMS {
            return Err("Too many files".into());
        }
    }
    if paths.is_empty() {
        return Err("No images to paste".into());
    }
    Ok(paths)
}

enum Input {
    Clipboard(gdk4::Clipboard),
    Drop(gdk4::Drop),
}

impl Input {
    async fn read(&self) -> Result<Vec<PathBuf>, String> {
        let formats = match self {
            Self::Clipboard(c) => c.formats(),
            Self::Drop(d) => d.formats(),
        };
        let priority = glib::Priority::DEFAULT;
        if formats.contain_mime_type(URIS) {
            let (stream, _) = match self {
                Self::Clipboard(c) => c.read_future(&[URIS], priority).await,
                Self::Drop(d) => d.read_future(&[URIS], priority).await,
            }
            .map_err(|e| e.to_string())?;
            let mut bytes = Vec::new();
            loop {
                let part = stream
                    .read_bytes_future(65536, priority)
                    .await
                    .map_err(|e| e.to_string())?;
                if part.is_empty() {
                    break;
                }
                if bytes.len() + part.len() > MAX_BYTES {
                    return Err("File list is too large".into());
                }
                bytes.extend_from_slice(&part);
            }
            return parse_uris(&bytes);
        }
        if !formats.contains_type(FileList::static_type()) {
            return Err("Copy files first".into());
        }
        let value = match self {
            Self::Clipboard(c) => c.read_value_future(FileList::static_type(), priority).await,
            Self::Drop(d) => d.read_value_future(FileList::static_type(), priority).await,
        }
        .map_err(|e| e.to_string())?;
        let files = value.get::<FileList>().map_err(|e| e.to_string())?.files();
        if files.len() > MAX_ITEMS {
            return Err("Too many files".into());
        }
        let mut bytes = Vec::new();
        for file in files {
            bytes.extend_from_slice(file.uri().as_bytes());
            bytes.push(b'\n');
            if bytes.len() > MAX_BYTES {
                return Err("File list is too large".into());
            }
        }
        parse_uris(&bytes)
    }
}

async fn worker<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    let (tx, rx) = async_channel::bounded(1);
    std::thread::spawn(move || {
        let _ = tx.send_blocking(work());
    });
    rx.recv().await.map_err(|_| "Transfer worker stopped")?
}

impl SharprWindow {
    fn transfer_scope(&self) -> Scope {
        let state = self.imp().state.borrow();
        Scope {
            library: state.settings.active_library_id.clone(),
            roots: state.settings.library_roots(),
            disabled: state.disabled_folders.clone(),
            work: state.work_root.clone(),
        }
    }

    pub(crate) fn start_pixel_copy(&self) {
        self.cancel_cut();
        self.imp().transfers.advance();
    }

    fn show_cut(&self, paths: &[PathBuf]) {
        if let Some(strip) = self.imp().filmstrip.borrow().as_ref() {
            strip.mark_cut(paths);
        }
    }

    pub(super) fn setup_transfers(&self) {
        let weak = self.downgrade();
        self.clipboard().connect_changed(move |clipboard| {
            let Some(win) = weak.upgrade() else { return };
            let transfers = &win.imp().transfers;
            transfers.advance();
            if transfers
                .offer
                .borrow()
                .as_ref()
                .is_some_and(|o| clipboard.content().as_ref() != Some(&o.provider))
            {
                transfers.offer.take();
                win.show_cut(&[]);
            }
        });
    }

    pub(super) fn invalidate_changed_transfer_scope(&self) {
        let changed = self
            .imp()
            .transfers
            .offer
            .borrow()
            .as_ref()
            .is_some_and(|o| o.cut && o.snapshot.scope != self.transfer_scope());
        if changed {
            self.cancel_cut();
        }
    }

    pub(super) fn finish_cut(&self, serial: u64) {
        if self.imp().transfers.serial.get() == serial {
            self.cancel_cut();
        }
    }

    pub(super) fn cancel_cut(&self) -> bool {
        let transfers = &self.imp().transfers;
        let pending = transfers.preparing.get() == Some(true);
        if pending {
            transfers.advance();
        }
        if !transfers.offer.borrow().as_ref().is_some_and(|o| o.cut) {
            return pending;
        }
        let offer = transfers.offer.take().unwrap();
        transfers.advance();
        if self.clipboard().content().as_ref() == Some(&offer.provider) {
            let _ = self.clipboard().set_content(None::<&ContentProvider>);
        }
        self.show_cut(&[]);
        true
    }

    pub(crate) fn copy_files(&self, paths: Vec<PathBuf>, cut: bool) -> bool {
        if !self.browse_live() || paths.is_empty() {
            return false;
        }
        if let Some(strip) = self.imp().filmstrip.borrow().as_ref() {
            strip.cancel_pixel_copy();
        }
        let scope = self.transfer_scope();
        if cut && paths.iter().any(|p| p.starts_with(&scope.work)) {
            self.add_receipt(Receipt::new("Use Send Home for Workbench images"));
            return true;
        }
        let serial = self.imp().transfers.advance();
        self.imp().transfers.preparing.set(Some(cut));
        let weak = self.downgrade();
        let check = paths.clone();
        glib::spawn_future_local(async move {
            let result = worker(move || scope.snapshot(&check)).await;
            let Some(win) = weak.upgrade() else { return };
            let transfers = &win.imp().transfers;
            if transfers.serial.get() != serial {
                return;
            }
            transfers.preparing.set(None);
            let snapshot = match result {
                Ok(s) if s.scope == win.transfer_scope() => s,
                Ok(_) => return,
                Err(e) => {
                    win.add_receipt(Receipt::new(&e));
                    return;
                }
            };
            let Some(provider) = provider(&paths) else {
                win.add_receipt(Receipt::new("File list is too large"));
                return;
            };
            if win.clipboard().set_content(Some(&provider)).is_err() {
                win.add_receipt(Receipt::new("Could not copy files to the clipboard"));
                return;
            }
            let n = paths.len();
            win.show_cut(if cut { &paths } else { &[] });
            transfers.offer.replace(Some(Offer {
                provider,
                paths,
                snapshot,
                cut,
            }));
            let verb = if cut { "Ready to move" } else { "Copied" };
            win.add_receipt(Receipt::new(&format!(
                "{verb} {n} file{}",
                if n == 1 { "" } else { "s" }
            )));
        });
        true
    }

    pub(crate) fn paste_files(&self) -> bool {
        if !self.browse_live() {
            return false;
        }
        if self.imp().transfers.preparing.get().is_some() {
            self.add_receipt(Receipt::new("Still preparing files. Paste when ready."));
            return true;
        }
        let scope = self.imp().state.borrow().scope.clone();
        let target = match scope {
            ViewScope::Folder(p) if !self.browse_has_search() => Target::Folder(p),
            ViewScope::Collection(id) if !self.browse_has_search() => Target::Bucket(id),
            ViewScope::Workbench(id) if !self.browse_has_search() => Target::Work(id),
            _ => {
                self.add_receipt(Receipt::new("Open a folder or bucket before pasting"));
                return true;
            }
        };
        self.receive_files(Input::Clipboard(self.clipboard()), target);
        true
    }

    fn receive_files(&self, input: Input, target: Target) {
        let weak = self.downgrade();
        let serial = self.imp().transfers.serial.get();
        let scope = self.transfer_scope();
        let ticket = self.browse_ticket();
        let local = match &input {
            Input::Clipboard(c) => self
                .imp()
                .transfers
                .offer
                .borrow()
                .clone()
                .filter(|o| c.content().as_ref() == Some(&o.provider)),
            Input::Drop(_) => None,
        };
        glib::spawn_future_local(async move {
            let result = async {
                let paths = match &local {
                    Some(o) => o.paths.clone(),
                    None => input.read().await?,
                };
                let cut = local.as_ref().is_some_and(|o| o.cut);
                let dir = match &target {
                    Target::Folder(p) if !p.starts_with(&scope.work) => Some(p.clone()),
                    Target::Bucket(_) if cut => {
                        return Err("Use Add to Bucket instead of Cut".to_string())
                    }
                    _ => None,
                };
                let check = paths.clone();
                let expected = scope.clone();
                let original = local.map(|o| o.snapshot);
                let guard = worker(move || {
                    let snapshot = expected.snapshot(&check)?;
                    if original.is_some_and(|o| o != snapshot) {
                        return Err("The source changed. Select the files again.".into());
                    }
                    dir.map(|p| snapshot.destination(&p, cut).map(Box::new))
                        .transpose()
                })
                .await?;
                let win = weak.upgrade().ok_or("Window closed")?;
                if !win.browse_reply_is_current(&ticket)
                    || win.transfer_scope() != scope
                    || (matches!(input, Input::Clipboard(_))
                        && win.imp().transfers.serial.get() != serial)
                {
                    return Err(
                        "Transfer cancelled because the library or clipboard changed".into(),
                    );
                }
                if win.without_pending(paths.clone()).len() != paths.len() {
                    return Err("Some files are busy".into());
                }
                match target {
                    Target::Folder(dir) if guard.is_some() => {
                        if cut {
                            win.move_to_folder_checked(paths, dir, guard, Some(serial));
                        } else {
                            win.copy_to_folder_checked(paths, dir, guard);
                        }
                    }
                    Target::Bucket(id) => {
                        {
                            let st = win.imp().state.borrow();
                            if st.bucket_migration_pending
                                || st.bucket_migration_error.is_some()
                                || st.library_index.is_none()
                                || !st.collections.iter().any(|c| c.id == id)
                            {
                                return Err("Bucket is unavailable".into());
                            }
                        }
                        win.change_collection_tags(id, paths, false);
                    }
                    dest => {
                        let id = match dest {
                            Target::Work(id) => id,
                            Target::Folder(p) => win
                                .workbench_at_folder(&p)
                                .map(|w| w.id)
                                .or_else(|| match win.work_path_kind(&p) {
                                    WorkPathKind::InWorkbench(id) => Some(id),
                                    _ => None,
                                })
                                .ok_or("Choose Edit Bench or a Workbench")?,
                            Target::Bucket(_) => unreachable!(),
                        };
                        if paths.iter().any(|p| p.starts_with(&scope.work)) {
                            return Err("Choose ordinary library images to send to Edit Bench".into());
                        }
                        if cut {
                            win.cancel_cut();
                        }
                        if id == 0 || win.is_edit_bench_id(id) {
                            let wb_scope = win.workbench_scope();
                            if wb_scope.validate().is_ok() {
                                win.send_to_work(
                                    paths,
                                    wb_scope,
                                    crate::workbench::Destination::EditBench,
                                );
                            } else {
                                win.request_send_paths(paths);
                            }
                        } else if win.workbench_folder_for_id(id).is_some() {
                            win.request_send_to_bench(paths, Some(id));
                        } else {
                            return Err("Choose ordinary library images to send to Edit Bench".into());
                        }
                    }
                }
                Ok(())
            }
            .await;
            if let Input::Drop(d) = input {
                d.finish(if result.is_ok() {
                    DragAction::COPY
                } else {
                    DragAction::empty()
                });
            }
            if let (Err(e), Some(win)) = (result, weak.upgrade()) {
                win.add_receipt(Receipt::new(&e));
            }
        });
    }
}

fn formats() -> ContentFormats {
    ContentFormats::new(&[URIS]).union(&ContentFormats::for_type(FileList::static_type()))
}

pub(crate) fn install_drop(widget: &impl IsA<gtk4::Widget>, target: Target) {
    let drop = gtk4::DropTargetAsync::new(Some(formats()), DragAction::COPY);
    let hint = target.clone();
    drop.connect_drag_enter(move |controller, d, _, _| {
        let Some(win) = controller
            .widget()
            .and_then(|w| w.root())
            .and_downcast::<SharprWindow>()
        else {
            return DragAction::empty();
        };
        if !win.browse_live() {
            return DragAction::empty();
        }
        let verb = match &hint {
            Target::Bucket(_) => "Add to bucket",
            Target::Work(_) => "Send to Edit Bench",
            Target::Folder(p) => {
                let st = win.imp().state.borrow();
                if !crate::buckets::visible(p, &st.settings.library_roots(), &st.disabled_folders) {
                    return DragAction::empty();
                }
                if p.starts_with(&st.work_root) {
                    "Send to Edit Bench"
                } else {
                    "Copy here"
                }
            }
        };
        if let Some(label) = d
            .drag()
            .and_then(|drag| gtk4::DragIcon::for_drag(&drag).child())
            .and_downcast::<gtk4::Label>()
        {
            label.set_text(&format!("{verb} · {}", label.widget_name()));
        }
        DragAction::COPY
    });
    drop.connect_drag_leave(|_, d| {
        if let Some(label) = d
            .drag()
            .and_then(|drag| gtk4::DragIcon::for_drag(&drag).child())
            .and_downcast::<gtk4::Label>()
        {
            label.set_text(&label.widget_name());
        }
    });
    drop.connect_drop(move |controller, d, _, _| {
        let Some(win) = controller
            .widget()
            .and_then(|w| w.root())
            .and_downcast::<SharprWindow>()
        else {
            return false;
        };
        if !win.browse_live() {
            return false;
        }
        win.receive_files(Input::Drop(d.clone()), target.clone());
        true
    });
    widget.add_controller(drop);
}

// Return an automatically opened drawer to its original position at drag end.
pub(super) fn spring_open(button: &gtk4::ToggleButton, split: &SplitView) {
    let motion = gtk4::DropControllerMotion::new();
    let weak = split.downgrade();
    motion.connect_enter(move |motion, _, _| {
        let Some(d) = motion.drop().filter(|d| formats().match_(&d.formats())) else {
            return;
        };
        let motion = motion.downgrade();
        let weak = weak.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(450), move || {
            let Some(split) = weak.upgrade() else {
                return;
            };
            if split.shows_sidebar() || motion.upgrade().and_then(|m| m.drop()).as_ref() != Some(&d)
            {
                return;
            }
            split.set_show_sidebar(true);
            let weak = split.downgrade();
            d.add_weak_ref_notify_local(move || {
                if let Some(split) = weak.upgrade() {
                    split.set_show_sidebar(false);
                }
            });
        });
    });
    button.add_controller(motion);
}

pub(crate) fn edge_scroll(scroll: &gtk4::ScrolledWindow) {
    let motion = gtk4::DropControllerMotion::new();
    let step = Rc::new(Cell::new(0.0));
    let velocity = step.clone();
    motion.connect_motion(move |m, _, y| {
        if let Some(w) = m.widget() {
            velocity.set(if y < 32.0 {
                -10.0
            } else if y > w.height() as f64 - 32.0 {
                10.0
            } else {
                0.0
            });
        }
    });
    let weak = scroll.downgrade();
    motion.connect_enter(move |m, _, _| {
        let Some(d) = m.drop() else {
            return;
        };
        let m = m.downgrade();
        let weak = weak.clone();
        let step = step.clone();
        step.set(0.0);
        glib::timeout_add_local(std::time::Duration::from_millis(32), move || {
            let Some(scroll) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if m.upgrade().and_then(|m| m.drop()).as_ref() != Some(&d) {
                return glib::ControlFlow::Break;
            }
            if step.get() != 0.0 {
                let adj = scroll.vadjustment();
                adj.set_value(adj.value() + step.get());
            }
            glib::ControlFlow::Continue
        });
    });
    scroll.add_controller(motion);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn transfer_uris_preserve_escaped_names_and_reject_commands() {
        let mut bytes = b"# comment\r\n".to_vec();
        let path = PathBuf::from("/managed/test\n# %?í.png");
        for _ in 0..2 {
            bytes.extend_from_slice(gio::File::for_path(&path).uri().as_bytes());
            bytes.extend_from_slice(b"\r\n");
        }
        assert_eq!(parse_uris(&bytes).unwrap(), vec![path]);
        for invalid in [
            "collection:5",
            "/tmp/a.png",
            "file://other-host/file.png",
            "https://example.com/test.png",
            "file:///tmp/a#b.png",
        ] {
            assert!(parse_uris(invalid.as_bytes()).is_err());
        }
    }
}
