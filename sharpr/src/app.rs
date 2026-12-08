use gdk4::prelude::*;
use gtk4::gio;
use gtk4::prelude::*;
use gtk4::subclass::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use libadwaita::subclass::prelude::*;

use crate::ui::window::SharprWindow;

/// `Cargo.toml` is the one version source; the metainfo test checks it.
const APP_DISPLAY_VERSION: &str = env!("CARGO_PKG_VERSION");

// ---------------------------------------------------------------------------
// GObject subclass boilerplate
// ---------------------------------------------------------------------------

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct SharprApplication {
        data_lock: std::cell::OnceCell<std::sync::Arc<std::fs::File>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for SharprApplication {
        const NAME: &'static str = "SharprApplication";
        type Type = super::SharprApplication;
        type ParentType = libadwaita::Application;
    }

    impl ObjectImpl for SharprApplication {}

    impl ApplicationImpl for SharprApplication {
        fn activate(&self) {
            self.parent_activate();
            let app = self.obj();

            // The canvas spike harness (item 45) opens only its board.
            if crate::ui::table::spike::requested() {
                crate::ui::table::spike::activate(app.upcast_ref());
                return;
            }

            // Reuse the existing window if one is already open.
            if let Some(window) = app.active_window() {
                window.present();
                return;
            }

            if self.data_lock.get().is_none() {
                let lock = crate::db_version::lock_data_dir(&crate::db_version::data_dir());
                match lock {
                    Ok(lock) => {
                        let _ = self.data_lock.set(lock);
                    }
                    Err(error) => {
                        let message = format!("Sharpr could not open its data folder. {error}");
                        eprintln!("{message}");
                        let error_window = gtk4::ApplicationWindow::builder()
                            .application(&*app)
                            .title("Sharpr Data Folder")
                            .resizable(false)
                            .default_width(440)
                            .build();
                        let problem = gtk4::Label::builder()
                            .label(&message)
                            .wrap(true)
                            .margin_top(16)
                            .margin_bottom(16)
                            .margin_start(16)
                            .margin_end(16)
                            .build();
                        error_window.set_child(Some(&problem));
                        error_window.present();
                        return;
                    }
                }
            }
            let window = SharprWindow::new(app.upcast_ref::<libadwaita::Application>());
            window.present();
            #[cfg(feature = "bench-script")]
            crate::ui::window::bench_script::start(&window);
        }

        fn startup(&self) {
            self.parent_startup();
            crate::bench::start_main_loop_probe();
            // Register the GResource prefix so GTK's icon theme finds the
            // bundled app icon (icons/hicolor/512x512/apps/…) at runtime.
            if let Some(display) = gdk4::Display::default() {
                gtk4::IconTheme::for_display(&display)
                    .add_resource_path("/io/github/hebbihebb/Sharpr");
            }
            gtk4::Window::set_default_icon_name("io.github.hebbihebb.Sharpr");
            let app = self.obj();
            let about = gio::SimpleAction::new("about", None);
            {
                let app_weak = app.downgrade();
                about.connect_activate(move |_, _| {
                    let Some(app) = app_weak.upgrade() else {
                        return;
                    };
                    // Re-ensure icon theme has the resource path registered on
                    // the active display before the dialog resolves the icon.
                    if let Some(display) = gdk4::Display::default() {
                        gtk4::IconTheme::for_display(&display)
                            .add_resource_path("/io/github/hebbihebb/Sharpr");
                    }
                    let dialog = adw::AboutDialog::new();
                    dialog.set_application_name("Sharpr");
                    dialog.set_application_icon("io.github.hebbihebb.Sharpr");
                    dialog.set_developer_name("Sharpr Contributors");
                    dialog.set_version(APP_DISPLAY_VERSION);
                    dialog.set_license_type(gtk4::License::Gpl30Only);
                    dialog.set_copyright("© 2026 Sharpr Contributors");
                    dialog.add_legal_section(
                        "JetBrains Mono",
                        Some("Copyright 2020 The JetBrains Mono Project Authors"),
                        gtk4::License::Custom,
                        Some(&glib::markup_escape_text(include_str!(
                            "../data/fonts/OFL.txt"
                        ))),
                    );
                    dialog.set_website("https://github.com/hebbihebb/Sharpr");
                    dialog.set_issue_url("https://github.com/hebbihebb/Sharpr/issues");
                    dialog.add_credit_section(
                        Some("Built with"),
                        &[
                            "GTK4 — https://gtk.org",
                            "Libadwaita — https://gnome.pages.gitlab.gnome.org/libadwaita",
                            "Rust — https://rust-lang.org",
                        ],
                    );
                    dialog.add_credit_section(
                        Some("Libraries"),
                        &[
                            "image-rs — Image decoding",
                            "SQLite + rusqlite — Tag storage",
                        ],
                    );
                    if let Some(win) = app.active_window() {
                        dialog.present(Some(&win));
                    }
                });
            }
            app.add_action(&about);
        }
    }

    impl GtkApplicationImpl for SharprApplication {}
    impl AdwApplicationImpl for SharprApplication {}
}

// ---------------------------------------------------------------------------
// Public type
// ---------------------------------------------------------------------------

glib::wrapper! {
    pub struct SharprApplication(ObjectSubclass<imp::SharprApplication>)
        @extends libadwaita::Application, gtk4::Application, gio::Application,
        @implements gio::ActionGroup, gio::ActionMap;
}

impl SharprApplication {
    pub fn new() -> Self {
        glib::Object::builder()
            .property("application-id", "io.github.hebbihebb.Sharpr")
            // The canvas spike runs beside a running Sharpr without joining it.
            .property(
                "flags",
                if crate::ui::table::spike::requested() {
                    gio::ApplicationFlags::NON_UNIQUE
                } else {
                    gio::ApplicationFlags::FLAGS_NONE
                },
            )
            .build()
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn metainfo_names_the_cargo_version_as_newest_release() {
        let metainfo = include_str!("../data/io.github.hebbihebb.Sharpr.metainfo.xml");
        let newest = metainfo
            .split("<release version=\"")
            .nth(1)
            .and_then(|rest| rest.split('"').next());
        assert_eq!(newest, Some(super::APP_DISPLAY_VERSION));
    }
}
