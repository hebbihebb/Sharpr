//! Zero-UI ComfyUI Workbench Bridge controller (D59).
//!
//! Discovers API-format presets from `~/.config/sharpr/comfy-workflows/` off
//! the GTK main thread, dispatches them on a background thread with live
//! Receipt Line progress and cancellation, validates Workbench roots/symlinks
//! and disabled folders, and publishes outputs atomically into the image's
//! Workbench so `root_watch`, `reconcile`, and the Table Mode Arrived tray
//! handle review.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use gtk4::subclass::prelude::ObjectSubclassIsExt;
use gtk4::{gio, glib, prelude::*};

use crate::comfy::{self, ComfyError, Preset, ProgressEvent, RunGuard};
use crate::ui::mask_mode::MaskOp;
use crate::ui::receipt::Receipt;
use crate::ui::window::SharprWindow;

use super::bench_edit::BenchEdit;
use crate::workbench::{self, StagedEdit};

/// What a running preset reports, in order.
enum Step {
    /// The image is on the bench, and the server has work to do.
    Staged(Box<StagedEdit>),
    Finished(PathBuf),
    /// Why it stopped, and whether the original it had moved went back.
    Failed(ComfyError, Option<Result<(), String>>),
}

/// Mask specification rasterized on the worker thread (never on GTK main).
pub(crate) struct PendingMask {
    pub ops: Vec<MaskOp>,
    pub dims: (u32, u32),
    pub source_stamp: (u64, i64),
}

impl SharprWindow {
    pub(super) fn setup_comfy_actions(&self) {
        self.refresh_comfy_presets_async();

        let action =
            gio::SimpleAction::new("run-comfy-preset", Some(&String::static_variant_type()));
        let weak = self.downgrade();
        action.connect_activate(move |_, param| {
            let Some(win) = weak.upgrade() else { return };
            let Some(preset_id) = param.and_then(|v| v.get::<String>()) else {
                return;
            };
            let path = win
                .imp()
                .viewer
                .borrow()
                .as_ref()
                .and_then(|v| v.current_path());
            if let Some(path) = path {
                win.request_run_comfy_preset(&preset_id, path);
            }
        });
        self.add_action(&action);

        let table_action = gio::SimpleAction::new(
            "table-run-comfy-preset",
            Some(&String::static_variant_type()),
        );
        let weak = self.downgrade();
        table_action.connect_activate(move |_, param| {
            let Some(win) = weak.upgrade() else { return };
            let Some(raw) = param.and_then(|v| v.get::<String>()) else {
                return;
            };
            if let Some((preset_id, path_str)) = raw.split_once('\n') {
                win.request_run_comfy_preset(preset_id, PathBuf::from(path_str));
            }
        });
        self.add_action(&table_action);
    }

    /// Scans `~/.config/sharpr/comfy-workflows/` on a background thread and
    /// updates the cached preset list without touching disk on GTK.
    pub(crate) fn refresh_comfy_presets_async(&self) {
        let enabled = self
            .imp()
            .state
            .borrow()
            .settings
            .workbench_bridge_enabled();
        if !enabled {
            self.imp().comfy_presets.borrow_mut().clear();
            return;
        }
        let Some(dir) = comfy::presets_dir() else {
            return;
        };
        let (tx, rx) = async_channel::bounded::<Vec<Preset>>(1);
        std::thread::spawn(move || {
            let presets: Vec<Preset> = comfy::discover_presets(&dir)
                .into_iter()
                .filter_map(Result::ok)
                .collect();
            let _ = tx.send_blocking(presets);
        });
        let weak = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let Ok(presets) = rx.recv().await else { return };
            let Some(win) = weak.upgrade() else { return };
            *win.imp().comfy_presets.borrow_mut() = presets;
        });
    }

    /// Cached ComfyUI presets for context menus (zero disk I/O on GTK), or
    /// empty when the opt-in bridge is disabled (D58).
    pub(crate) fn comfy_menu_presets(&self) -> Vec<(String, String, bool)> {
        let enabled = self
            .imp()
            .state
            .borrow()
            .settings
            .workbench_bridge_enabled();
        if !enabled {
            return Vec::new();
        }
        // Keep the cache fresh asynchronously for the next menu open.
        self.refresh_comfy_presets_async();
        self.imp()
            .comfy_presets
            .borrow()
            .iter()
            .map(|p| (p.id.clone(), p.label.clone(), p.requires_mask))
            .collect()
    }

    /// Runs a named ComfyUI preset on `source_path`. Mask-requiring presets
    /// open Mask Mode first; others dispatch straight to the LAN server.
    pub(crate) fn request_run_comfy_preset(&self, preset_id: &str, source_path: PathBuf) {
        if !self.allow_file_paths([source_path.as_path()]) {
            return;
        }
        let (enabled, server_url) = {
            let state = self.imp().state.borrow();
            (
                state.settings.workbench_bridge_enabled(),
                state.settings.workbench_bridge_url(),
            )
        };
        if !enabled {
            self.show_comfy_notice("Enable LAN ComfyUI Bridge in Preferences first");
            return;
        }
        if server_url.trim().is_empty() {
            self.show_comfy_notice("Set a ComfyUI server URL in Preferences first");
            return;
        }
        let preset = self
            .imp()
            .comfy_presets
            .borrow()
            .iter()
            .find(|p| p.id == preset_id)
            .cloned();
        let Some(preset) = preset else {
            self.show_comfy_notice(&format!("ComfyUI preset {preset_id:?} was not found"));
            return;
        };

        if preset.requires_mask {
            self.open_mask_mode_for_comfy(preset, source_path);
        } else {
            self.dispatch_comfy_job(preset, source_path, None);
        }
    }

    /// Opens Mask Mode (PR 3) so the user draws a box/brush mask before dispatch.
    pub(crate) fn open_mask_mode_for_comfy(&self, preset: Preset, source_path: PathBuf) {
        crate::ui::mask_mode::start(self, preset, source_path);
    }

    pub(crate) fn dispatch_comfy_job(
        &self,
        preset: Preset,
        source_path: PathBuf,
        pending_mask: Option<PendingMask>,
    ) {
        if !self.allow_file_paths([source_path.as_path()])
            || self.without_pending(vec![source_path.clone()]).is_empty()
        {
            return;
        }
        let (server_url, scope, index, tags, disabled) = {
            let st = self.imp().state.borrow();
            (
                st.settings.workbench_bridge_url(),
                self.workbench_scope(),
                st.library_index.clone(),
                st.tags.clone(),
                st.disabled_folders.clone(),
            )
        };
        let (Some(index), Some(tags)) = (index, tags) else {
            self.show_comfy_notice("The library database is unavailable");
            return;
        };
        let label = preset.label.clone();
        let from = self.browse_scope();

        let status = Arc::new(Mutex::new(format!("ComfyUI · {label} · Preparing…")));
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_btn = cancel.clone();
        let status_poll = status.clone();

        let progress_guard = self.imp().receipt_line.borrow().as_ref().map(|line| {
            line.progress(
                &format!("ComfyUI · {label} · Preparing…"),
                move || {
                    cancel_btn.store(true, Ordering::Relaxed);
                },
                move || status_poll.lock().ok().map(|s| s.clone()),
            )
        });

        let (tx, rx) = async_channel::bounded::<Step>(2);
        let status_worker = status.clone();
        let label_worker = label.clone();
        std::thread::spawn(move || {
            let staged = match workbench::stage_for_edit(
                &index,
                &tags,
                &scope,
                &source_path,
                &preset.output_subfolder,
            ) {
                Ok(staged) => staged,
                Err(error) => {
                    let _ = tx.send_blocking(Step::Failed(ComfyError::Io(error), None));
                    return;
                }
            };
            let _ = tx.send_blocking(Step::Staged(Box::new(staged.clone())));

            let (mask_luma, expected_stamp) = if let Some(pm) = pending_mask {
                let bytes = crate::ui::mask_mode::rasterize_mask(&pm.ops, pm.dims.0, pm.dims.1);
                (Some((bytes, pm.dims.0, pm.dims.1)), Some(pm.source_stamp))
            } else {
                (None, None)
            };
            let mask_ref = mask_luma
                .as_ref()
                .map(|(bytes, w, h)| (bytes.as_slice(), *w, *h));
            let guard = RunGuard {
                disabled_folders: disabled,
                expected_stamp,
            };
            let run_result = comfy::run_preset_guarded(
                &server_url,
                &preset,
                &staged.staged_source,
                mask_ref,
                &staged.workbench.folder.path,
                &guard,
                &cancel,
                |ev| {
                    let msg = match ev {
                        ProgressEvent::Uploading => {
                            format!("ComfyUI · {label_worker} · Uploading…")
                        }
                        ProgressEvent::Queued { .. } => {
                            format!("ComfyUI · {label_worker} · Queued…")
                        }
                        ProgressEvent::Executing { .. } => {
                            format!("ComfyUI · {label_worker} · Running…")
                        }
                        ProgressEvent::Step { value, max, .. } => {
                            let pct = ((u64::from(value) * 100) / u64::from(max.max(1))).min(100);
                            format!("ComfyUI · {label_worker} · {value}/{max} ({pct}%)")
                        }
                        ProgressEvent::Downloading => {
                            format!("ComfyUI · {label_worker} · Downloading…")
                        }
                        ProgressEvent::Stitching => {
                            format!("ComfyUI · {label_worker} · Stitching 4K…")
                        }
                        ProgressEvent::Finished { .. } => {
                            format!("ComfyUI · {label_worker} · Done")
                        }
                    };
                    if let Ok(mut g) = status_worker.lock() {
                        *g = msg;
                    }
                },
            );
            let last = match run_result {
                Ok(output) => {
                    let _ = index.record_edit_lineage(
                        &output,
                        &staged.staged_source,
                        None,
                        staged.workbench.id,
                        &preset.label,
                    );
                    Step::Finished(output)
                }
                Err(error) => {
                    let back = staged
                        .moved
                        .as_ref()
                        .map(|sent| workbench::undo_send_to_work(&index, &tags, &scope, sent));
                    Step::Failed(error, back)
                }
            };
            let _ = tx.send_blocking(last);
        });

        let weak = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let mut staged = None;
            let last = loop {
                match rx.recv().await {
                    Ok(Step::Staged(edit)) => {
                        let Some(win) = weak.upgrade() else { return };
                        if let Some(sent) = &edit.moved {
                            win.begin_bench_edit(&from, &edit.workbench, sent);
                        }
                        staged = Some(*edit);
                    }
                    last => break last,
                }
            };
            drop(progress_guard);
            let Some(win) = weak.upgrade() else { return };
            match (last, staged) {
                (Ok(Step::Finished(output)), Some(staged)) => {
                    let receipt = Receipt::new(&format!(
                        "Saved {} on the {}",
                        output.file_name().unwrap_or_default().to_string_lossy(),
                        win.bench_label(&staged.workbench)
                    ));
                    let edit = BenchEdit {
                        compare: None,
                        from,
                        bench: staged.workbench,
                        created: vec![output],
                        // Its cards and rows have followed it already; Undo
                        // still takes it home.
                        moved: staged.moved.into_iter().collect(),
                        follow: Some(staged.staged_source),
                    };
                    win.finish_bench_edit(edit, receipt);
                }
                (Ok(Step::Failed(error, back)), staged) => {
                    let mut message = match error {
                        ComfyError::Cancelled => format!("ComfyUI · {label} cancelled"),
                        error => error.to_string(),
                    };
                    let moved = staged.and_then(|staged| staged.moved);
                    if let (Some(back), Some(sent)) = (back, &moved) {
                        match back {
                            Ok(()) => {
                                message.push_str(". The original is back in its folder");
                                win.abandon_bench_edit(&from, sent);
                            }
                            Err(stuck) => message.push_str(&format!(
                                ". The original stays on the Edit Bench: {stuck}"
                            )),
                        }
                    }
                    let receipt = Receipt::new(&message);
                    receipt.set_timeout(10);
                    win.add_receipt(receipt);
                }
                _ => {
                    win.refresh_workbench_after_job();
                    win.show_comfy_notice(&format!("ComfyUI · {label} worker ended unexpectedly"));
                }
            }
        });
    }

    fn show_comfy_notice(&self, message: &str) {
        let receipt = Receipt::new(message);
        if let Some(line) = self.imp().receipt_line.borrow().as_ref() {
            line.add_receipt(receipt);
        }
    }
}
