//! Repeat the last successful bucket destination through the existing writer.
use super::*;

impl SharprWindow {
    pub(crate) fn add_to_last_bucket(&self, paths: Vec<PathBuf>) {
        if !self.browse_live() || paths.is_empty() {
            return;
        }
        let id = {
            let state = self.imp().state.borrow();
            state
                .settings
                .last_bucket()
                .filter(|id| state.collections.iter().any(|c| c.id == *id))
        };
        if let Some(id) = id {
            self.change_collection_tags(id, paths, false);
        } else {
            self.add_receipt(crate::ui::receipt::Receipt::new(
                "Choose a bucket with Ctrl+B first",
            ));
        }
    }

    pub(super) fn setup_bucket_repeat(&self) {
        let action = gio::SimpleAction::new("add-last-bucket", None);
        let weak = self.downgrade();
        action.connect_activate(move |_, _| {
            let Some(window) = weak.upgrade() else { return };
            let paths = window
                .imp()
                .filmstrip
                .borrow()
                .as_ref()
                .map(|filmstrip| filmstrip.selected_paths_for_action())
                .unwrap_or_default();
            window.add_to_last_bucket(paths);
        });
        self.add_action(&action);
        let shortcuts = gtk4::ShortcutController::new();
        shortcuts.set_name(Some("sharpr-bucket-repeat"));
        shortcuts.set_scope(gtk4::ShortcutScope::Managed);
        shortcuts.add_shortcut(gtk4::Shortcut::new(
            Some(gtk4::ShortcutTrigger::parse_string("<Control><Shift>b").unwrap()),
            Some(gtk4::CallbackAction::new(|widget, _| {
                let Some(window) = widget.downcast_ref::<SharprWindow>() else {
                    return glib::Propagation::Proceed;
                };
                if !window.browse_shortcut_allowed() {
                    return glib::Propagation::Proceed;
                }
                gio::prelude::ActionGroupExt::activate_action(window, "add-last-bucket", None);
                glib::Propagation::Stop
            })),
        ));
        self.add_controller(shortcuts);
    }
}
