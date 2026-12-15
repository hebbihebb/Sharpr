# Current Tasks

## Active: Edit Bench (D65, Work Order item 53, `feature/edit-bench`)

Implemented and checked; waiting for the user's trial and acceptance before merging to `main`. Spec: `docs/reference/workbenches.md` (Edit Bench). Gemini 4 Neon wrote PRs A1–A3 and part of A4; Claude Opus 5.5 finished A4 (Export sheet, one completion for every edit, named Workbenches, loose Work photos, cross-drive originals) and B1–B2 (one Edit group on the image menus, wording; Replace Originals stays for upgrades made outside Sharpr).

## Next

No other open Work Order items (`ROADMAP.md`). Optional ideas live in the Backlog.

## Performance

Compare paired builds on gigabyte with `tools/gigabyte-baseline.sh` (`docs/reference/development.md`, Performance Baselines). The last accepted run was December 14, 2026: desktop refinement (`D64`, Work Order item 52) against `d5d4b87`, 5 warm-idle + 5 cold-idle runs — all 57 metrics passed in both variants (`startup_folder_ms` 275 → 273 ms warm, 265 → 270 ms cold; 0 startup stalls; `blank_visible_rows` 0; `fling_stop_to_thumbnails_ms` 16 → 15 ms warm, 15 → 14 ms cold; cold-idle `peak_rss_mb` 1536 → 1423 MiB). The 1,000-bucket sidebar benchmark dropped first fill 1717 → 171 ms, unchanged 1692 → 0.65 ms, count updates 1893 → 0.72 ms, and sidebar RSS 265 → 102 MiB. The study behind performance PRs 1–4 is on `perf/neon-exploration` (`PERF_BASELINE.md`, `PERF_RESULTS.md`).

Not measured: the desktop's graphics-card renderer, input handling before the shortcut, a cold operating-system file cache, HEIC browsing, and graphics memory.

## Recently accepted

Details in `docs/archive/history.md`.

- **December 14:** Desktop refinement (D64, Work Order item 52) — truthful `GtkMultiSelection` with preview cursor, keyboard/marquee selection and drag-preserving arbitration; in-place bucket sidebar reuse; fit-based sidebar docking, scoped focus outlines and contrast fixes; clickable Browse breadcrumbs, `Ctrl+L` finder and place history; managed `Ctrl+Alt+C`/`Ctrl+X`/`Ctrl+V` and Wayland drag-and-drop file transfers.
- **December 14:** Drag-resizable Library sidebar (180–420 px, persisted in `sidebar-width`), unified vertical sidebar scroll with compact `1 px` tree-guide indentation, and on-demand floating search overlay + headerbar active-filter pill (`filmstrip.rs` untouched).
- **December 13:** Work Order item 37 — Libadwaita completely removed; pure GTK4 4.20+ with darkroom stylesheet, `SplitView`, unified stacked `SheetHost`, and arrow-free popovers.
- **December 13:** clean-up: canvas spike removed, Keys Sheet and manual completed, test gaps closed, roadmap tidied.
- **December 13:** fixes from the review of performance PRs 1–4; benchmarks run on gigabyte.
- **December 11:** performance PRs 1–4; local curation features and the ComfyUI Workbench bridge (D59–D63).
- **December 8:** Workbenches and Table Mode (D50–D57); the design pass (D58).
