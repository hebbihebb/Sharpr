//! AI presets: ComfyUI workflows the user keeps in
//! `~/.config/sharpr/comfy-workflows/` (D59). They are listed off the GTK
//! thread for the menus and Edit mode; `ai_queue` runs them.
use super::*;
use crate::comfy::{self, Preset};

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
                win.request_run_comfy_preset(&preset_id, vec![path]);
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
            if let Some((preset_id, paths)) = raw.split_once('\n') {
                win.request_run_comfy_preset(
                    preset_id,
                    paths.split('\n').map(Into::into).collect(),
                );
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
            if let Some(strip) = win.imp().filmstrip.borrow().as_ref() {
                strip.sync_selection_strip();
            }
            if let Some(edit) = win.edit_session() {
                edit.sync();
            }
        });
    }

    /// The presets for a menu: id, name, and whether something is painted
    /// first. Looks for new ones too, for the next time.
    pub(crate) fn comfy_menu_presets(&self) -> Vec<(String, String, bool)> {
        self.refresh_comfy_presets_async();
        self.comfy_presets_shown()
    }

    /// The presets as last listed; none while the AI server is turned off.
    pub(crate) fn comfy_presets_shown(&self) -> Vec<(String, String, bool)> {
        let imp = self.imp();
        if !imp.state.borrow().settings.workbench_bridge_enabled() {
            return Vec::new();
        }
        let presets = imp.comfy_presets.borrow();
        presets
            .iter()
            .map(|p| (p.id.clone(), p.label.clone(), p.requires_mask))
            .collect()
    }

    /// The presets that take several images: `(id, label)`.
    pub(crate) fn comfy_batch_presets(&self) -> Vec<(String, String)> {
        self.comfy_presets_shown()
            .into_iter()
            .filter(|(_, _, paints)| !paints)
            .map(|(id, label, _)| (id, label))
            .collect()
    }

    /// Runs a preset on `paths`. One that needs painting opens Edit mode.
    pub(crate) fn request_run_comfy_preset(&self, preset_id: &str, paths: Vec<PathBuf>) {
        if !self.ai_ready() {
            return;
        }
        let presets = self.comfy_presets_shown();
        let Some((id, label, paints)) = presets.into_iter().find(|(id, ..)| id == preset_id) else {
            self.add_receipt(crate::ui::receipt::Receipt::new("That preset is gone"));
            return;
        };
        match paths.as_slice() {
            [path] if paints => {
                self.edit_picture(path.clone(), None);
                if let Some(edit) = self.edit_session() {
                    edit.paint(&id, &label);
                }
            }
            _ if paints => self.add_receipt(crate::ui::receipt::Receipt::new(
                "This preset is painted on one picture at a time",
            )),
            _ => self.queue_ai_preset(&id, &label, paths),
        }
    }
}
