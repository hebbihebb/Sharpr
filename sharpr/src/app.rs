use gdk4::prelude::*;
use gtk4::gio;
use gtk4::prelude::*;
use gtk4::subclass::prelude::*;

use crate::ui::window::SharprWindow;

/// `Cargo.toml` is the one version source; the metainfo test checks it.
pub(crate) const APP_DISPLAY_VERSION: &str = env!("CARGO_PKG_VERSION");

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
        type ParentType = gtk4::Application;
    }

    impl ObjectImpl for SharprApplication {}

    impl ApplicationImpl for SharprApplication {
        fn activate(&self) {
            self.parent_activate();
            let app = self.obj();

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
            let window = SharprWindow::new(app.upcast_ref::<gtk4::Application>());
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
                    if let Some(display) = gdk4::Display::default() {
                        gtk4::IconTheme::for_display(&display)
                            .add_resource_path("/io/github/hebbihebb/Sharpr");
                    }
                    if let Some(win) = app
                        .active_window()
                        .and_then(|w| w.downcast::<SharprWindow>().ok())
                    {
                        crate::ui::help_window::show_about(&win);
                    }
                });
            }
            app.add_action(&about);
        }
    }

    impl GtkApplicationImpl for SharprApplication {}
}

// ---------------------------------------------------------------------------
// Public type
// ---------------------------------------------------------------------------

glib::wrapper! {
    pub struct SharprApplication(ObjectSubclass<imp::SharprApplication>)
        @extends gtk4::Application, gio::Application,
        @implements gio::ActionGroup, gio::ActionMap;
}

impl SharprApplication {
    pub fn new() -> Self {
        glib::Object::builder()
            .property("application-id", "io.github.hebbihebb.Sharpr")
            .property("flags", gio::ApplicationFlags::FLAGS_NONE)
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
