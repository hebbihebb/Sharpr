# Current Tasks

## Edit redesign, steps two to five (D69, D70): built, awaiting the user's trial

Branch `feature/edit-versions`, Work Order items 55–58. How it works: `docs/reference/benches.md`. Plan: `docs/research/edit-redesign/report.html`; where they differ, D70 wins.

- [x] **Step 2:** version row, WebP in place, AI presets and painting in Edit, Krita/GIMP and dropped files as versions, Link as Version of…
- [x] **Step 3:** batch upscale queue, selection bar, Review
- [x] **Step 4:** virtual benches with Undecided, saved searches; the Edit Bench on disk retired
- [x] **Step 5:** light, colour and sharpening, copied across pictures
- [x] docs and in-app guide
- [x] final checks on gigabyte, December 18: `./check.sh` clean, 84/84 GTK tests, 113/113 save, bench and index tests on btrfs, and 5 warm-idle + 5 cold-idle runs against `main` (`89edb1b`) with every metric within its limit. `startup_folder_ms` rose 275 → 323 ms warm and 284 → 323 ms cold: about 25 ms is the one-time step that takes nested buckets out, which every benchmark run repeats; the rest is within run-to-run spread. `startup_viewer_ms` 679 → 726 ms warm, 797 → 735 ms cold. Not re-measured on an already converted library.
- [ ] second-model review: not done, T3 refused every `delegate_task`. The lead reviewed the save, version, queue and migration code alone
- [ ] the user's acceptance, then merge to `main`
- [ ] two weeks after acceptance: keep or remove the light and colour sliders

## Recently accepted on `main`

- **December 18:** Edit redesign step one (D69): crop, safe Save, Restore original, kept originals.
- **December 18:** Crop presets and Crop for Phone (D68); Add as Edit of… (D67); Edit Workspaces (D66). D66 and D67 are superseded by steps two to four.

## Performance

Compare paired builds on gigabyte with `tools/gigabyte-baseline.sh` (`docs/reference/development.md`, Performance Baselines). The last accepted run was December 15, 2026: Edit Bench (D65, Work Order item 53) against `2d042c3`, 5 warm-idle + 5 cold-idle runs — 113 of 114 metrics passed; warm-idle `peak_rss_with_children_mb` (1611 → 2449) exceeded its limit because the visual-search helper's model load is bimodal (`main`'s own cold runs range 1926–2977), while Sharpr's own warm `peak_rss_mb` fell 746 → 679 MB. The run before was December 14, 2026: desktop refinement (`D64`, Work Order item 52) against `d5d4b87`, 5 warm-idle + 5 cold-idle runs — all 57 metrics passed in both variants (`startup_folder_ms` 275 → 273 ms warm, 265 → 270 ms cold; 0 startup stalls; `blank_visible_rows` 0; `fling_stop_to_thumbnails_ms` 16 → 15 ms warm, 15 → 14 ms cold; cold-idle `peak_rss_mb` 1536 → 1423 MiB). The 1,000-bucket sidebar benchmark dropped first fill 1717 → 171 ms, unchanged 1692 → 0.65 ms, count updates 1893 → 0.72 ms, and sidebar RSS 265 → 102 MiB. The study behind performance PRs 1–4 is on `perf/neon-exploration` (`PERF_BASELINE.md`, `PERF_RESULTS.md`).

Not measured: the desktop's graphics-card renderer, input handling before the shortcut, a cold operating-system file cache, HEIC browsing, and graphics memory.

## Recently accepted

Details in `docs/archive/history.md`.

- **December 17:** Kandinsky ImageSR 2.0 as a second 4K upscaler beside SeedVR2. It is a ComfyUI preset in `tools/comfy-workflows/`, with no per-backend code; Remove Logo was repaired on the server.
- **December 15:** Edit Bench (D65, Work Order item 53) — one Edit Bench in the Work root with stage subfolders; Crop, Duplicate, Export and ComfyUI from Browse group each edit with its original and offer Undo; Export defaults to the bench with a one-click Folder only; Copy Winner Home; External files with Assign to Original; automatic Edits buckets retired.
- **December 14:** Desktop refinement (D64, Work Order item 52) — truthful `GtkMultiSelection` with preview cursor, keyboard/marquee selection and drag-preserving arbitration; in-place bucket sidebar reuse; fit-based sidebar docking, scoped focus outlines and contrast fixes; clickable Browse breadcrumbs, `Ctrl+L` finder and place history; managed `Ctrl+Alt+C`/`Ctrl+X`/`Ctrl+V` and Wayland drag-and-drop file transfers.
- **December 14:** Drag-resizable Library sidebar (180–420 px, persisted in `sidebar-width`), unified vertical sidebar scroll with compact `1 px` tree-guide indentation, and on-demand floating search overlay + headerbar active-filter pill (`filmstrip.rs` untouched).
- **December 13:** Work Order item 37 — Libadwaita completely removed; pure GTK4 4.20+ with darkroom stylesheet, `SplitView`, unified stacked `SheetHost`, and arrow-free popovers.
- **December 13:** clean-up: canvas spike removed, Keys Sheet and manual completed, test gaps closed, roadmap tidied.
- **December 13:** fixes from the review of performance PRs 1–4; benchmarks run on gigabyte.
- **December 11:** performance PRs 1–4; local curation features and the ComfyUI Workbench bridge (D59–D63).
- **December 8:** Workbenches and Table Mode (D50–D57); the design pass (D58).
