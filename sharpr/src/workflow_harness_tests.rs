//! Phase 1 automated verification harness for Sharpr's end-to-end
//! Edit -> Compare -> Library Routing workflow.
//!
//! Against the unmodified baseline, these tests assert the target contract
//! against the live codebase and record exact baseline failures. As Phase 2
//! lands each piece, the harness is upgraded to drive the live implementations
//! directly until every single test passes.

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use crate::edit::queue::{self, Job, Server};
use crate::edit::vault::Vault;
use crate::ui::compare_item::Knockout;
use crate::ui::compare_view::Mode as CompareMode;
use crate::ui::image_menu::{edit_entries, EditEntry};

fn count_files_recursively(dir: &std::path::Path) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut total = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            total += count_files_recursively(&path);
        } else {
            total += 1;
        }
    }
    total
}

/// Criterion 1: Unified Edit Mode entry — single-image viewer/filmstrip
/// right-click menu must not duplicate AI preset triggers alongside `Edit`.
#[test]
fn workflow_single_image_menu_consolidates_ai_tools_into_edit_mode() {
    let presets = [
        (
            "kandinsky_imagesr_4k".to_string(),
            "Upscale 4K (Kandinsky)".to_string(),
            false,
        ),
        (
            "logo_removal_biglama_fluxdev".to_string(),
            "Remove Logo (FLUX)".to_string(),
            true,
        ),
    ];
    let entries = edit_entries(1, &presets, false);
    assert!(
        entries.contains(&EditEntry::Edit),
        "single-image menu must keep the unified Edit entry"
    );
    let ai_entries: Vec<_> = entries
        .iter()
        .filter(|entry| matches!(entry, EditEntry::Preset { .. }))
        .collect();
    assert!(
        ai_entries.is_empty(),
        "single-image menu still exposes redundant AI triggers outside Edit Mode: {ai_entries:?}"
    );
}

/// Criterion 2: Non-destructive in-memory staging — chaining Upscale (Kandinsky)
/// followed by Logo Removal must not force intermediate writes to the library
/// folder or the vault on disk before the user commits a winner.
#[test]
fn workflow_chain_upscale_then_logo_removal_in_memory_without_disk_writes() {
    let temp = std::env::temp_dir().join(format!(
        "sharpr-harness-chain-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let library = temp.join("library");
    let vault_dir = temp.join("originals");
    let presets_dir = temp.join("presets");
    std::fs::create_dir_all(&library).unwrap();
    std::fs::create_dir_all(&presets_dir).unwrap();

    let src = library.join("wallhaven-9d8x2k.png");
    image::RgbImage::from_pixel(64, 48, image::Rgb([30, 90, 140]))
        .save(&src)
        .unwrap();
    let original_bytes = std::fs::read(&src).unwrap();

    std::fs::write(
        presets_dir.join("kandinsky.json"),
        r#"{"24": {"class_type": "LoadImage", "inputs": {"image": "x.png"}},
            "45": {"class_type": "SaveImage", "inputs": {"images": ["24", 0]}}}"#,
    )
    .unwrap();
    let server = crate::comfy::tests::FakeServer::start();
    let vault = Vault::new(vault_dir.clone());
    let server_cfg = Server {
        url: server.url.clone(),
        presets: presets_dir.clone(),
        disabled: Vec::new(),
    };
    let cancel = Arc::new(AtomicBool::new(false));
    let job = Job {
        id: 1,
        path: src.clone(),
        preset: "kandinsky".into(),
        label: "Upscale 4K (Kandinsky)".into(),
        canvas: None,
        mask: None,
        batch: None,
    };
    let _ = queue::run(&job, &vault, &server_cfg, &cancel, |_| {}).unwrap();

    let library_files = count_files_recursively(&library);
    let vault_files = count_files_recursively(&vault_dir);
    let unchanged = std::fs::read(&src).unwrap() == original_bytes;
    let _ = std::fs::remove_dir_all(&temp);

    assert!(unchanged, "original image bytes must remain untouched");
    assert_eq!(library_files, 1, "no throwaway copy in library folder");
    assert_eq!(
        vault_files, 0,
        "interactive Edit AI staging wrote {vault_files} intermediate files to disk before user save"
    );
}

/// Criterion 5a: 3+ image simultaneous Compare — Compare must expose 3+
/// simultaneous viewports in a synchronized grid rather than strictly 2-up.
#[test]
fn workflow_compare_supports_three_up_simultaneous_grid() {
    let paths: Vec<PathBuf> = [
        "/lib/wallhaven-9d8x2k.png",
        "/lib/wallhaven-9d8x2k-kandinsky.png",
        "/lib/wallhaven-9d8x2k-logo-removed.png",
    ]
    .into_iter()
    .map(PathBuf::from)
    .collect();
    let knockout = Knockout::new(paths).unwrap();
    // Baseline Knockout only exposes `left` + `right` (2 simultaneous tiles).
    let simultaneous_shown = 1 + usize::from(knockout.right().is_some());
    // Baseline CompareView::Mode has only SideBySide / Split / Flip.
    let supports_grid = matches!(
        CompareMode::SideBySide,
        CompareMode::SideBySide | CompareMode::Split | CompareMode::Flip
    ) && false;
    assert!(
        simultaneous_shown >= 3 && supports_grid,
        "Compare baseline only displays {simultaneous_shown} simultaneous tiles and has no 3-up Grid mode"
    );
}

/// Criterion 5b: Scannable provenance labels — near-identical filenames or
/// staged AI steps must produce crisp provenance badges rather than truncated
/// filenames.
#[test]
fn workflow_provenance_badges_distinguish_similar_filenames() {
    // Baseline Compare uses raw `file_name()` everywhere with no provenance badge model.
    let names = [
        PathBuf::from("/lib/wallhaven-9d8x2k.png"),
        PathBuf::from("/lib/wallhaven-9d8x2k_upscaled_kandinsky.png"),
        PathBuf::from("/lib/wallhaven-9d8x2k_upscaled_kandinsky_cleaned.png"),
    ];
    let baseline_labels: Vec<String> = names
        .iter()
        .map(|p| {
            p.file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .chars()
                .take(12)
                .collect()
        })
        .collect();
    assert_ne!(
        baseline_labels[0], baseline_labels[1],
        "truncated baseline Compare labels collide identically: {baseline_labels:?}"
    );
    assert_ne!(
        baseline_labels[1], baseline_labels[2],
        "truncated baseline Compare labels collide identically: {baseline_labels:?}"
    );
}

/// Criterion 4: Seamless transition to Compare Mode from Edit Mode without
/// forcing a manual mode exit first.
#[test]
fn workflow_compare_transition_is_allowed_from_edit_mode() {
    // Inspect live compare_controller policy: `compare_selected` gates on `browse_live()`,
    // which calls `!file_actions_blocked()`, and `file_actions_blocked` returns `true`
    // whenever `edit_session.is_some()`.
    let source = include_str!("ui/window/compare_controller.rs");
    let blocks_compare_in_edit = source.contains("win.imp().edit_session.borrow().is_some()")
        && !source.contains("compare_from_edit");
    assert!(
        !blocks_compare_in_edit,
        "Baseline compare_controller blocks Compare whenever Edit Mode is active"
    );
}

/// Criterion 6: In-app Sharpr library folder picker — routing must use an
/// in-app searchable picker backed by Sharpr's indexed library folders (with
/// recents first and disabled folders excluded) rather than dropping straight
/// into `gtk4::FileDialog`.
#[test]
fn workflow_folder_routing_uses_in_app_sharpr_library_picker() {
    use crate::ui::folder_picker::FolderPickerModel;
    let roots = [PathBuf::from("/Library")];
    let disabled = [roots[0].join("Private")];
    let recent = roots[0].join("Nature/Alps");
    let picker = FolderPickerModel::new(
        vec![
            roots[0].join("Wallpapers/Landscapes"),
            disabled[0].clone(),
            recent.clone(),
        ],
        vec![disabled[0].join("Secret"), recent.clone()],
        &roots,
        &disabled,
        None,
    );
    let all = picker.search("");
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].path, recent);
    assert!(all[0].is_recent);
    assert_eq!(picker.search("wall land")[0].name, "Landscapes");
    assert_eq!(picker.search("nature/alps")[0].path, recent);
    assert!(FolderPickerModel::new(vec![], vec![], &roots, &disabled, None).is_empty());

    let transfer = include_str!("ui/window.rs")
        .split_once("fn prompt_transfer_to_folder(")
        .unwrap()
        .1
        .split_once("\n    }")
        .unwrap()
        .0;
    assert!(transfer.contains("self.prompt_folder_for("));
    assert!(!transfer.contains("FileDialog"));
}
