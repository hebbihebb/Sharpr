//! Edit, Compare and routing contracts shared with the GTK workflow test.
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

use crate::edit::{
    mask::{Mask, MaskOp},
    staging::{StagedBuffer, StagingStack},
};
use crate::ui::compare_item::{CompareCandidate, Knockout};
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

/// Criterion 2: Non-destructive cache staging — chaining Upscale (Kandinsky)
/// followed by Logo Removal must not force intermediate writes to the library
/// folder or the vault on disk before the user commits a winner.
#[test]
fn workflow_chain_upscale_then_logo_removal_without_library_or_vault_writes() {
    let temp = std::env::temp_dir().join(format!(
        "sharpr-harness-chain-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let library = temp.join("library");
    let vault_dir = temp.join("Pictures/Sharpr Originals");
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
    let mut preset = crate::comfy::discover_presets(&presets_dir)
        .into_iter()
        .next()
        .unwrap()
        .unwrap();
    let cancel = Arc::new(AtomicBool::new(false));
    let guard = crate::comfy::RunGuard {
        disabled_folders: vec![],
        expected_stamp: None,
    };
    let mut stack = StagingStack::new(
        src.clone(),
        StagedBuffer::from_existing_file(&src, "PNG").unwrap(),
    );
    stack
        .run_ai_preset(&server.url, &preset, None, None, &guard, &cancel, |_| {})
        .unwrap();
    assert_eq!(stack.active().buffer.dimensions, (128, 96));
    preset.id = "logo".into();
    preset.label = "Remove Logo (FLUX)".into();
    preset.mode = crate::comfy::PresetMode::RoiInpaint;
    preset.bindings.mask_node = Some("25".into());
    preset.prompt_template.insert(
        "25".into(),
        serde_json::json!({"class_type":"LoadImageMask","inputs":{"image":"m.png"}}),
    );
    let mask = Mask {
        size: (128, 96),
        ops: vec![MaskOp::Rect {
            x0: 10.,
            y0: 12.,
            x1: 24.,
            y1: 36.,
        }],
    };
    let id = stack
        .run_ai_preset(
            &server.url,
            &preset,
            None,
            Some(&mask),
            &guard,
            &cancel,
            |_| {},
        )
        .unwrap();
    assert_eq!(
        stack.chain_summary(&id),
        "Original → Upscaled · Kandinsky → Logo Removed"
    );
    assert!(stack.original().buffer.cache_path().is_none());
    let files: Vec<_> = stack
        .candidates()
        .iter()
        .skip(1)
        .map(|c| c.buffer.cache_path().unwrap().to_owned())
        .collect();
    assert_eq!(files.len(), 2);
    assert!(files
        .iter()
        .all(|p| p.is_file()
            && p.parent() == Some(crate::edit::staging::staged_cache_dir().as_path())));
    drop(stack);
    assert!(files.iter().all(|p| !p.exists()));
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
    let knockout = Knockout::with_candidates(CompareCandidate::from_paths(paths), 3).unwrap();
    assert_eq!(knockout.visible_slots(), [0, 1, 2]);
    assert_eq!(
        CompareMode::for_count(knockout.visible_count()),
        CompareMode::Grid
    );
    let panes = crate::ui::compare_view::grid_panes((1200., 800.), knockout.visible_count(), 1.5);
    assert_eq!(panes.len(), 3);
    assert_eq!(panes[2], (0., 400., 600., 400.));
}

/// Criterion 5b: Scannable provenance labels — near-identical filenames or
/// staged AI steps must produce crisp provenance badges rather than truncated
/// filenames.
#[test]
fn workflow_provenance_badges_distinguish_similar_filenames() {
    let names = [
        PathBuf::from("/lib/wallhaven-9d8x2k.png"),
        PathBuf::from("/lib/wallhaven-9d8x2k_upscaled_kandinsky.png"),
        PathBuf::from("/lib/wallhaven-9d8x2k_upscaled_kandinsky_cleaned.png"),
    ];
    let candidates = CompareCandidate::from_paths(names.into());
    assert_eq!(
        candidates[0].provenance,
        crate::edit::staging::Provenance::Original
    );
    assert_eq!(
        candidates
            .iter()
            .map(CompareCandidate::badge)
            .collect::<Vec<_>>(),
        ["Original", "Upscaled · Kandinsky", "Logo Removed"]
    );
}

/// Criterion 4: Seamless transition to Compare Mode from Edit Mode without
/// forcing a manual mode exit first.
#[test]
fn workflow_compare_transition_is_allowed_from_edit_mode() {
    use crate::ui::window::compare_controller::edit_compare_allowed;
    assert!(edit_compare_allowed(2, false, false));
    assert!(!edit_compare_allowed(1, false, false));
    assert!(!edit_compare_allowed(2, true, false));
    assert!(!edit_compare_allowed(2, false, true));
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
            (roots[0].join("Wallpapers/Landscapes"), 2),
            (disabled[0].clone(), 1),
            (recent.clone(), 2),
        ],
        vec![disabled[0].join("Secret"), recent.clone()],
        &roots,
        &disabled,
        Some(&roots[0].join("Wallpapers/Landscapes")),
    );
    let all = picker.search("");
    assert_eq!(all.len(), 3);
    assert!(all[1].is_current && all[1].depth == 2);
    assert_eq!(all[2].path, recent);
    assert_eq!(all[0].path, recent);
    assert!(all[0].is_recent);
    assert_eq!(picker.search("wall land")[0].name, "Landscapes");
    assert_eq!(picker.search("nature/alps")[0].path, recent);
    assert!(FolderPickerModel::new(vec![], vec![], &roots, &disabled, None).is_empty());
}
