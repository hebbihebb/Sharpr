//! Zero-UI ComfyUI Workbench Bridge controller (D59).
//!
//! Discovers API-format presets from `~/.config/sharpr/comfy-workflows/`,
//! dispatches them on a background thread with live Receipt Line progress and
//! cancellation, and publishes outputs atomically into the image's Workbench
//! so `root_watch`, `reconcile`, and the Table Mode Arrived tray handle review.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use gtk4::subclass::prelude::ObjectSubclassIsExt;
use gtk4::{gio, glib, prelude::*};

use crate::comfy::{self, ComfyError, Preset, ProgressEvent};
use crate::ui::receipt::{Receipt, ReceiptKey};
use crate::ui::window::SharprWindow;

use super::WorkPathKind;

impl SharprWindow {
    pub(super) fn setup_comfy_actions(&self) {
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

    /// Valid ComfyUI presets for context menus, or empty when the opt-in bridge
    /// is disabled or no valid presets exist (D58: menus hide unavailable actions).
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
        let Some(dir) = comfy::presets_dir() else {
            return Vec::new();
        };
        comfy::discover_presets(&dir)
            .into_iter()
            .filter_map(Result::ok)
            .map(|p| (p.id, p.label, p.requires_mask))
            .collect()
    }

    /// Runs a named ComfyUI preset on `source_path`. Mask-requiring presets
    /// open Mask Mode first; others dispatch straight to the LAN server.
    pub(crate) fn request_run_comfy_preset(&self, preset_id: &str, source_path: PathBuf) {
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
        let Some(dir) = comfy::presets_dir() else {
            self.show_comfy_notice("Cannot locate ComfyUI presets folder");
            return;
        };
        let preset = comfy::discover_presets(&dir)
            .into_iter()
            .filter_map(Result::ok)
            .find(|p| p.id == preset_id);
        let Some(preset) = preset else {
            self.show_comfy_notice(&format!("ComfyUI preset {preset_id:?} was not found"));
            return;
        };

        let (workbench_dir, workbench_id) =
            self.resolve_comfy_workbench_dir(&source_path, &work_root);

        if preset.requires_mask {
            self.open_mask_mode_for_comfy(preset, source_path, workbench_dir, workbench_id);
            return;
        }

        self.dispatch_comfy_job(preset, source_path, None, workbench_dir, workbench_id);
    }

    /// Hook filled by PR 3 (`ui/mask_mode.rs`) for interactive box/brush masking.
    pub(crate) fn open_mask_mode_for_comfy(
        &self,
        preset: Preset,
        _source_path: PathBuf,
        _workbench_dir: PathBuf,
        _workbench_id: Option<i64>,
    ) {
        self.show_comfy_notice(&format!(
            "{} requires a mask (Mask Mode coming in next PR)",
            preset.label
        ));
    }

    pub(crate) fn dispatch_comfy_job(
        &self,
        preset: Preset,
        source_path: PathBuf,
        mask_luma: Option<(Vec<u8>, u32, u32)>,
        workbench_dir: PathBuf,
        workbench_id: Option<i64>,
    ) {
        let server_url = self.imp().state.borrow().settings.workbench_bridge_url();
        let label = preset.label.clone();
        let subfolder = preset.output_subfolder.clone();

        let status = Arc::new(Mutex::new(format!("ComfyUI · {label} · Uploading…")));
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_btn = cancel.clone();
        let status_poll = status.clone();

        let progress_guard = self.imp().receipt_line.borrow().as_ref().map(|line| {
            line.progress(
                &format!("ComfyUI · {label} · Uploading…"),
                move || {
                    cancel_btn.store(true, Ordering::Relaxed);
                },
                move || status_poll.lock().ok().map(|s| s.clone()),
            )
        });

        let (tx, rx) = async_channel::bounded::<Result<PathBuf, ComfyError>>(1);
        let status_worker = status.clone();
        let label_worker = label.clone();
        std::thread::spawn(move || {
            let mask_ref = mask_luma
                .as_ref()
                .map(|(bytes, w, h)| (bytes.as_slice(), *w, *h));
            let res = comfy::run_preset(
                &server_url,
                &preset,
                &source_path,
                mask_ref,
                &workbench_dir,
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
                    if let Ok(mut guard) = status_worker.lock() {
                        *guard = msg;
                    }
                },
            );
            let _ = tx.send_blocking(res);
        });

        let weak = self.downgrade();
        glib::MainContext::default().spawn_local(async move {
            let outcome = rx.recv().await;
            drop(progress_guard);
            let Some(win) = weak.upgrade() else { return };
            match outcome {
                Ok(Ok(output)) => {
                    win.refresh_workbenches();
                    let name = output
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("output.png");
                    let receipt = Receipt::new(&format!("Saved {name} in {subfolder}/"));
                    receipt.set_timeout(8);
                    if let Some(id) = workbench_id {
                        let win_open = win.downgrade();
                        receipt.add_action("Open", Some(ReceiptKey::Open), move || {
                            if let Some(w) = win_open.upgrade() {
                                w.open_workbench_by_id(id);
                            }
                        });
                    }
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
    ) -> (PathBuf, Option<i64>) {
        if let WorkPathKind::InWorkbench(id) = self.work_path_kind(source_path) {
            if let Some(dir) = self.workbench_folder_for_id(id) {
                return (dir, Some(id));
            }
        }
        let stem = source_path
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("workbench");
        let dir = work_root.join(stem);
        let id = self.workbench_at_folder(&dir).map(|wb| wb.id);
        (dir, id)
    }

    fn show_comfy_notice(&self, message: &str) {
        let receipt = Receipt::new(message);
        if let Some(line) = self.imp().receipt_line.borrow().as_ref() {
            line.add_receipt(receipt);
        }
    }
}
