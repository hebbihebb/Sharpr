//! The quiet notice for an edit moved home by hand (item 48): after the
//! fingerprint and visual-search passes, a worker looks for such pairs
//! (`workbench::outside_moves`), and the one concerning the images shown is
//! offered under the header, with "Move original to Work & link" or "Keep
//! both". Nothing moves until a button is pressed.
use std::sync::Arc;

use super::*;
use crate::file_jobs::Job;
use crate::workbench::outside_moves::{self, Finding, LinkRequest, LinkTarget};

/// How often to see whether indexing has added vectors since the last check.
const VECTORS_CHECK_SECS: u32 = 5;

#[derive(Default)]
pub(super) struct Controller {
    /// Every pair found by the last check; search marks them too.
    findings: RefCell<Vec<Finding>>,
    running: Cell<bool>,
    again: Cell<bool>,
    vectors_seen: Cell<u64>,
    banner: RefCell<Option<Banner>>,
}

struct Banner {
    bar: gtk4::Box,
    label: gtk4::Label,
    shown: Option<Finding>,
}

fn name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

impl SharprWindow {
    /// Builds the hidden notice, for the bar under the header.
    pub(super) fn build_outside_notice(&self) -> gtk4::Box {
        let bar = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
        bar.set_widget_name("outside-move-notice");
        bar.add_css_class("sharpr-outside-notice");
        bar.set_visible(false);
        let label = gtk4::Label::new(None);
        label.set_wrap(true);
        label.set_xalign(0.0);
        label.set_hexpand(true);
        let link = gtk4::Button::with_label("Move original to Work & link");
        link.add_css_class("flat");
        link.set_valign(gtk4::Align::Center);
        let keep = gtk4::Button::with_label("Keep both");
        keep.add_css_class("flat");
        keep.set_valign(gtk4::Align::Center);
        let weak = self.downgrade();
        link.connect_clicked(move |_| {
            if let Some(win) = weak.upgrade() {
                win.link_noticed_original();
            }
        });
        let weak = self.downgrade();
        keep.connect_clicked(move |_| {
            if let Some(win) = weak.upgrade() {
                win.keep_both_noticed();
            }
        });
        bar.append(&label);
        bar.append(&link);
        bar.append(&keep);
        *self.imp().outside_moves.banner.borrow_mut() = Some(Banner {
            bar: bar.clone(),
            label,
            shown: None,
        });
        let weak = self.downgrade();
        glib::timeout_add_seconds_local(VECTORS_CHECK_SECS, move || {
            let Some(win) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let version = win.imp().visual_index.borrow().as_ref().map(|index| {
                index
                    .vectors_version()
                    .load(std::sync::atomic::Ordering::Relaxed)
            });
            if version.is_some_and(|version| version != win.imp().outside_moves.vectors_seen.get())
            {
                win.check_outside_moves();
            }
            glib::ControlFlow::Continue
        });
        bar
    }

    pub(super) fn outside_move_findings(&self) -> Vec<Finding> {
        self.imp().outside_moves.findings.borrow().clone()
    }

    /// Looks for moved edits on a worker, one check at a time.
    pub(super) fn check_outside_moves(&self) {
        let control = &self.imp().outside_moves;
        if control.running.get() {
            control.again.set(true);
            return;
        }
        let Some(index) = self.imp().state.borrow().library_index.clone() else {
            return;
        };
        if let Some(visual) = self.imp().visual_index.borrow().as_ref() {
            control.vectors_seen.set(
                visual
                    .vectors_version()
                    .load(std::sync::atomic::Ordering::Relaxed),
            );
        }
        control.running.set(true);
        let scope = self.workbench_scope();
        let searcher = self.imp().visual_searcher.borrow().clone();
        let (tx, rx) = async_channel::bounded(1);
        let looking = scope.clone();
        let spawned = std::thread::Builder::new()
            .name("outside-moves".into())
            .spawn(move || {
                let read = crate::copies::Readers {
                    size_of: &|path| crate::metadata::exif::display_dimensions(path),
                    tiny: &crate::copies::tiny_version,
                    canceled: &|| false,
                    progress: &|_, _| {},
                };
                // Without a model the names decide; nothing is guessed.
                let vectors = || {
                    searcher
                        .as_ref()
                        .and_then(|searcher| searcher.vectors(&|| false).ok())
                        .unwrap_or_else(|| Arc::new(Default::default()))
                };
                let _ = tx.send_blocking(outside_moves::detect(&index, &looking, &vectors, &read));
            });
        if spawned.is_err() {
            control.running.set(false);
            return;
        }
        let weak = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let result = rx.recv().await;
            let Some(win) = weak.upgrade() else { return };
            let control = &win.imp().outside_moves;
            control.running.set(false);
            if scope == win.workbench_scope() {
                match result {
                    Ok(Ok(findings)) => {
                        *control.findings.borrow_mut() = findings;
                        win.refresh_outside_notice();
                    }
                    Ok(Err(error)) => crate::bench_warn!(
                        "outside_moves.fail",
                        serde_json::json!({"error": error}),
                    ),
                    Err(_) => {}
                }
            }
            if win.imp().outside_moves.again.take() {
                win.check_outside_moves();
            }
        });
    }

    /// Shows the notice for a pair among the images shown, or in the open
    /// Workbench; hides it otherwise.
    pub(super) fn refresh_outside_notice(&self) {
        let finding = {
            let findings = self.imp().outside_moves.findings.borrow();
            let open = self.selected_workbench().map(|workbench| workbench.id);
            let st = self.imp().state.borrow();
            let shown = |path: &Path| st.library.index_of_path(path).is_some();
            findings
                .iter()
                .find(|finding| shown(&finding.winner) || shown(&finding.original))
                .or_else(|| {
                    findings.iter().find(|finding| {
                        open.is_some_and(|id| finding.workbenches.iter().any(|w| w.id == id))
                    })
                })
                .cloned()
        };
        {
            let mut banner = self.imp().outside_moves.banner.borrow_mut();
            let Some(banner) = banner.as_mut() else {
                return;
            };
            banner.bar.set_visible(finding.is_some());
            if let Some(finding) = &finding {
                let folder = finding.winner.parent().map(name).unwrap_or_default();
                let mut message = format!(
                    "“{}” looks like an edit of “{}” beside it in {folder}.",
                    name(&finding.winner),
                    name(&finding.original)
                );
                if let Some(copy) = &finding.copy_in_work {
                    let work = self.app_state().borrow().settings.workbench_root();
                    let place = copy
                        .parent()
                        .and_then(|parent| parent.strip_prefix(&work).ok())
                        .map(|parent| parent.display().to_string())
                        .unwrap_or_default();
                    message.push_str(&format!(" An identical copy is in Work/{place}."));
                }
                banner.label.set_text(&message);
            }
            banner.shown = finding;
        }
        self.sync_search_chip_bar();
    }

    pub(super) fn outside_notice_visible(&self) -> bool {
        self.imp()
            .outside_moves
            .banner
            .borrow()
            .as_ref()
            .is_some_and(|banner| banner.shown.is_some())
    }

    fn noticed(&self) -> Option<Finding> {
        self.imp()
            .outside_moves
            .banner
            .borrow()
            .as_ref()
            .and_then(|banner| banner.shown.clone())
    }

    fn forget_finding(&self, finding: &Finding) {
        self.imp()
            .outside_moves
            .findings
            .borrow_mut()
            .retain(|held| held != finding);
        self.refresh_outside_notice();
    }

    fn keep_both_noticed(&self) {
        let Some(finding) = self.noticed() else {
            return;
        };
        let Some(index) = self.imp().state.borrow().library_index.clone() else {
            return;
        };
        self.forget_finding(&finding);
        let (tx, rx) = async_channel::bounded(1);
        std::thread::spawn(move || {
            let folder = finding.winner.parent().unwrap_or(Path::new(""));
            let _ = tx.send_blocking(index.keep_both_images(
                &finding.winner_fingerprint,
                &finding.original_fingerprint,
                folder,
            ));
        });
        let weak = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            if let (Ok(Err(error)), Some(win)) = (rx.recv().await, weak.upgrade()) {
                win.add_receipt(crate::ui::receipt::Receipt::new(&format!(
                    "Could not remember to keep both: {error}"
                )));
            }
        });
    }

    fn link_noticed_original(&self) {
        let Some(finding) = self.noticed() else {
            return;
        };
        if file_actions_blocked(self.upcast_ref())
            || self
                .without_pending(vec![finding.original.clone()])
                .is_empty()
        {
            return;
        }
        match finding.workbenches.as_slice() {
            [] => self.link_original_to(finding, LinkTarget::New),
            [only] => {
                let target = LinkTarget::Existing(only.clone());
                self.link_original_to(finding, target);
            }
            _ => self.choose_link_workbench(finding),
        }
    }

    /// Several Workbenches could have made the edit: the user says which.
    fn choose_link_workbench(&self, finding: Finding) {
        let (window, content, buttons) = workbench_sidebar::sheet(self, "Which Workbench?");
        let label = gtk4::Label::builder()
            .label(format!(
                "“{}” could have come from more than one Workbench. Move “{}” to:",
                name(&finding.winner),
                name(&finding.original)
            ))
            .wrap(true)
            .xalign(0.0)
            .build();
        content.append(&label);
        let list = gtk4::DropDown::from_strings(
            &finding
                .workbenches
                .iter()
                .map(|workbench| name(&workbench.folder.path))
                .collect::<Vec<_>>()
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
        );
        list.update_property(&[gtk4::accessible::Property::Label("Workbench")]);
        content.append(&list);
        let confirm = gtk4::Button::with_label("Move & link");
        confirm.add_css_class("suggested-action");
        buttons.append(&confirm);
        let weak = self.downgrade();
        let sheet = window.downgrade();
        confirm.connect_clicked(move |_| {
            let Some(win) = weak.upgrade() else { return };
            let Some(workbench) = finding.workbenches.get(list.selected() as usize) else {
                return;
            };
            if let Some(sheet) = sheet.upgrade() {
                sheet.close();
            }
            win.link_original_to(finding.clone(), LinkTarget::Existing(workbench.clone()));
        });
        window.set_default_widget(Some(&confirm));
        window.present();
    }

    fn link_original_to(&self, finding: Finding, target: LinkTarget) {
        self.forget_finding(&finding);
        let title = format!("Moving “{}” to Work…", name(&finding.original));
        let request = LinkRequest {
            scope: self.workbench_scope(),
            finding,
            target,
        };
        self.queue_file_job(
            Job::LinkOutsideWinner(Box::new(request)),
            title,
            |win, mut report| {
                let moved: Vec<PathBuf> = report.done.iter().map(|(old, _)| old.clone()).collect();
                win.table_file_presence(&moved, false);
                win.drop_paths_from_view(&moved);
                win.refresh_workbench_after_job();
                if let Some(viewer) = win.imp().viewer.borrow().as_ref() {
                    viewer.refresh_membership();
                }
                let sent = report.sent_home.take();
                let mut message = match (&report.failed.first(), &sent) {
                    (Some((_, error)), _) => error.clone(),
                    (None, Some(sent)) => format!(
                        "Original moved to Work/{} and linked",
                        name(&sent.workbench.folder.path)
                    ),
                    (None, None) => "Nothing was moved".to_string(),
                };
                if report.relinked == Some(false) {
                    message.push_str(" (Wallslæd not notified)");
                }
                let receipt = crate::ui::receipt::Receipt::new(&message);
                if let Some(sent) = sent {
                    receipt.set_timeout(12);
                    let weak = win.downgrade();
                    let record = RefCell::new(Some(sent));
                    receipt.add_action(
                        "Undo",
                        Some(crate::ui::receipt::ReceiptKey::Undo),
                        move || {
                            if let (Some(win), Some(sent)) = (weak.upgrade(), record.take()) {
                                win.undo_send_home(*sent);
                            }
                        },
                    );
                }
                win.add_receipt(receipt);
                win.check_outside_moves();
            },
        );
    }
}
