//! Zero-UI ComfyUI Workbench Bridge controller (D59).
//!
//! Discovers API-format presets from `~/.config/sharpr/comfy-workflows/` off
//! the GTK main thread, dispatches them on a background thread with live
//! Receipt Line progress and cancellation, validates Workbench roots/symlinks
//! and disabled folders, and publishes outputs atomically into the image's
//! Workbench so `root_watch`, `reconcile`, and the Table Mode Arrived tray
//! handle review.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use gtk4::subclass::prelude::ObjectSubclassIsExt;
use gtk4::{gio, glib, prelude::*};

use crate::comfy::{self, ComfyError, Preset, ProgressEvent, RunGuard};
use crate::ui::mask_mode::MaskOp;
use crate::ui::receipt::{Receipt, ReceiptKey};
use crate::ui::window::SharprWindow;

use super::WorkPathKind;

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
        let (enabled, server_url, work_root) = {
            let state = self.imp().state.borrow();
            (
                state.settings.workbench_bridge_enabled(),
                state.settings.workbench_bridge_url(),
                state.work_root.clone(),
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

        let (workbench_dir, workbench_id, outside_workbench) =
            self.resolve_comfy_workbench_dir(&source_path, &work_root);

        if preset.requires_mask {
            self.open_mask_mode_for_comfy(
                preset,
                source_path,
                workbench_dir,
                workbench_id,
                outside_workbench,
            );
            return;
        }

        self.dispatch_comfy_job(
            preset,
            source_path,
            None,
            workbench_dir,
            workbench_id,
            outside_workbench,
        );
    }

    /// Opens Mask Mode (PR 3) so the user draws a box/brush mask before dispatch.
    pub(crate) fn open_mask_mode_for_comfy(
        &self,
        preset: Preset,
        source_path: PathBuf,
        workbench_dir: PathBuf,
        workbench_id: Option<i64>,
        outside_workbench: bool,
    ) {
        crate::ui::mask_mode::start(
            self,
            preset,
            source_path,
            workbench_dir,
            workbench_id,
            outside_workbench,
        );
    }

    pub(crate) fn dispatch_comfy_job(
        &self,
        preset: Preset,
        source_path: PathBuf,
        pending_mask: Option<PendingMask>,
        workbench_dir: PathBuf,
        workbench_id: Option<i64>,
        outside_workbench: bool,
    ) {
        if !self.allow_file_paths([source_path.as_path()]) {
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
        let label = preset.label.clone();
        let subfolder = preset.output_subfolder.clone();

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

        type ComfyDone = (
            PathBuf,
            Option<crate::workbench::Workbench>,
            Option<crate::workbench::Sent>,
        );
        let (tx, rx) = async_channel::bounded::<Result<ComfyDone, ComfyError>>(1);
        let status_worker = status.clone();
        let label_worker = label.clone();
        let original_source = source_path.clone();
        let _ = (workbench_id, outside_workbench);
        std::thread::spawn(move || {
            let outcome = (|| -> Result<ComfyDone, ComfyError> {
                let staged = if let (Some(idx), Some(tag_db)) = (index.as_deref(), tags.as_deref()) {
                    Some(
                        crate::workbench::stage_for_edit(
                            idx,
                            tag_db,
                            &scope,
                            &source_path,
                            &preset.output_subfolder,
                        )
                        .map_err(ComfyError::Io)?,
                    )
                } else {
                    let _ = crate::workbench::ensure_bridge_output_dir(
                        &scope,
                        index.as_deref(),
                        &workbench_dir,
                        &preset.output_subfolder,
                        None,
                    )
                    .map_err(ComfyError::Io)?;
                    None
                };

                let (run_source, run_wb_dir) = match &staged {
                    Some(s) => (s.staged_source.clone(), s.workbench.folder.path.clone()),
                    None => (source_path.clone(), workbench_dir.clone()),
                };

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
                    &run_source,
                    mask_ref,
                    &run_wb_dir,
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
                                let pct =
                                    ((u64::from(value) * 100) / u64::from(max.max(1))).min(100);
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
                match run_result {
                    Ok(output) => {
                        if let (Some(idx), Some(s)) = (index.as_deref(), &staged) {
                            let _ = idx.record_edit_lineage(
                                &output,
                                &s.staged_source,
                                None,
                                s.workbench.id,
                                &preset.label,
                            );
                        }
                        let (wb, moved) = match staged {
                            Some(s) => (Some(s.workbench), s.moved),
                            None => (None, None),
                        };
                        Ok((output, wb, moved))
                    }
                    Err(err) => {
                        if let (Some(idx), Some(tag_db), Some(s)) =
                            (index.as_deref(), tags.as_deref(), &staged)
                        {
                            if let Some(sent) = &s.moved {
                                let _ = crate::workbench::undo_send_to_work(
                                    idx, tag_db, &scope, sent,
                                );
                            }
                        }
                        Err(err)
                    }
                }
            })();
            let _ = tx.send_blocking(outcome);
        });

        let weak = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let outcome = rx.recv().await;
            drop(progress_guard);
            let Some(win) = weak.upgrade() else { return };
            match outcome {
                Ok(Ok((output, resolved_wb, moved))) => {
                    if moved.is_some() {
                        win.drop_paths_from_view(std::slice::from_ref(&original_source));
                    }
                    if let Some(wb) = resolved_wb {
                        if !win.table_active() {
                            win.open_edit_bench_selecting(wb, output.clone());
                        } else {
                            win.refresh_workbenches();
                        }
                    } else {
                        win.refresh_workbenches();
                    }
                    let name = output
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("output.png");
                    let receipt = Receipt::new(&format!(
                        "Saved {name} in Edit Bench ({subfolder}/)"
                    ));
                    receipt.set_timeout(12);
                    let weak_undo = win.downgrade();
                    let created = vec![output];
                    let moved_cell = std::cell::RefCell::new(moved.into_iter().collect::<Vec<_>>());
                    receipt.add_action("Undo", Some(ReceiptKey::Undo), move || {
                        if let Some(w) = weak_undo.upgrade() {
                            w.undo_bench_edit(created.clone(), moved_cell.take());
                        }
                    });
                    if let Some(line) = win.imp().receipt_line.borrow().as_ref() {
                        line.add_receipt(receipt);
                    }
                }
                Ok(Err(ComfyError::Cancelled)) => {
                    win.show_comfy_notice(&format!("ComfyUI · {label} cancelled"));
                }
                Ok(Err(err)) => {
                    let receipt = Receipt::new(&err.to_string());
                    receipt.set_timeout(10);
                    if let Some(line) = win.imp().receipt_line.borrow().as_ref() {
                        line.add_receipt(receipt);
                    }
                }
                Err(_) => {
                    win.show_comfy_notice(&format!("ComfyUI · {label} worker ended unexpectedly"));
                }
            }
        });
    }

    fn resolve_comfy_workbench_dir(
        &self,
        source_path: &Path,
        work_root: &Path,
    ) -> (PathBuf, Option<i64>, bool) {
        if let WorkPathKind::InWorkbench(id) = self.work_path_kind(source_path) {
            if let Some(dir) = self.workbench_folder_for_id(id) {
                return (dir, Some(id), false);
            }
        }
        let id = self.edit_bench_workbench().map(|wb| wb.id);
        (work_root.to_path_buf(), id, true)
    }

    fn show_comfy_notice(&self, message: &str) {
        let receipt = Receipt::new(message);
        if let Some(line) = self.imp().receipt_line.borrow().as_ref() {
            line.add_receipt(receipt);
        }
    }
}
