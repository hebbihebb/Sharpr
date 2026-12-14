# Current Tasks

## Active: Desktop interactions · `feature/desktop-interactions`

## Next

D64 / Work Order 52. Managed transfers, bucket row reuse, responsive shell and navigation are integrated. The transfer build passed 480 tests and byte-checked Wayland clipboard and pointer transfers with Nautilus. The combined branch passed the offscreen shell and navigation checks, repeat Nautilus drag, typed bucket drag and cross-bucket paste. Bucket measurements are in `docs/reference/development.md`. Integrate selection next, then check the full build and compare the release baseline `.tmp/desktop-before` from `d5d4b87` against the candidate using the prepared `.tmp/perf-neon` fixture on gigabyte.

## Performance

Compare paired builds on gigabyte with `tools/gigabyte-baseline.sh` (`docs/reference/development.md`, Performance Baselines). The last accepted run was December 13, 2026: pure-GTK4 Libadwaita removal (`feature/remove-libadwaita`) against `main`, 5 warm-idle + 5 cold-idle runs — startup improved 16–21% (`startup_exec_to_folder_ms` 347 → 275 ms warm, 349 → 293 ms cold), idle startup RSS dropped 132.7 → 121.7 MiB (-11.0 MiB), and cold-idle `peak_rss_mb` dropped 1446 → 1415 MB. The study behind performance PRs 1–4 is on `perf/neon-exploration` (`PERF_BASELINE.md`, `PERF_RESULTS.md`).

Not measured: the desktop's graphics-card renderer, input handling before the shortcut, a cold operating-system file cache, HEIC browsing, and graphics memory.

## Recently accepted

Details in `docs/archive/history.md`.

- **December 14:** Drag-resizable Library sidebar (180–420 px, persisted in `sidebar-width`), unified vertical sidebar scroll with compact `1 px` tree-guide indentation, and on-demand floating search overlay + headerbar active-filter pill (`filmstrip.rs` untouched).
- **December 13:** Work Order item 37 — Libadwaita completely removed; pure GTK4 4.20+ with darkroom stylesheet, `SplitView`, unified stacked `SheetHost`, and arrow-free popovers.
- **December 13:** clean-up: canvas spike removed, Keys Sheet and manual completed, test gaps closed, roadmap tidied.
- **December 13:** fixes from the review of performance PRs 1–4; benchmarks run on gigabyte.
- **December 11:** performance PRs 1–4; local curation features and the ComfyUI Workbench bridge (D59–D63).
- **December 8:** Workbenches and Table Mode (D50–D57); the design pass (D58).
