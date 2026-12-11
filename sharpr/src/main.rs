mod app;
mod bench;
mod buckets;
#[allow(dead_code)] // Wired into UI in PR 2 & PR 3
mod comfy;
mod config;
mod copies;
#[cfg(test)]
mod db_upgrade_tests;
mod db_version;
mod detail;
mod detail_index;
mod display_scale;
mod export;
mod file_jobs;
mod file_ops;
mod fingerprint;
mod image_pipeline;
mod jxl;
mod library_index;
mod library_overview;
mod metadata;
mod model;
mod ops;
mod palette;
mod quality;
mod table;
mod tags;
mod thumbnails;
mod ui;
mod upgrade;
mod visual_search;
mod wallslaed;
mod workbench;

use app::SharprApplication;
use gtk4::{gio, prelude::*};

// Embed the compiled GResource bundle into the binary at build time.
fn register_resources() {
    gio::resources_register_include!("sharpr.gresource")
        .expect("Failed to register GResource bundle");
}

fn main() -> glib::ExitCode {
    #[cfg(target_os = "linux")]
    unsafe {
        // Cap glibc malloc arenas to reduce RSS fragmentation across worker pools.
        libc::mallopt(libc::M_ARENA_MAX, 4);
    }
    bench::init();
    register_resources();

    let app = SharprApplication::new();
    app.run()
}
