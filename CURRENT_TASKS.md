# Current Tasks

## Active: Desktop interactions · `feature/desktop-interactions`

## Next

D64 / Work Order 52 — **verified & deployed candidate on `feature/desktop-interactions`, awaiting user review (Accept / Improve / Reject)**. All five audit tracks (selection, bucket row reuse, responsive shell & contrast, breadcrumb + Ctrl+L navigation, and managed file transfers) are integrated, reviewed by Opus with all 3 defects + neighbor-fallback fixed, and verified on `gigabyte`: `./check.sh` (494/494 unit tests, fmt, clippy, deny, machete), full off-screen GTK suite (80/80), Wayland clipboard/drag interop with Nautilus, 1,000-bucket benchmark (`docs/reference/development.md`), and paired 5-rep release baseline (`.tmp/perf-neon/runs/20261214-212405/report.md`, all 57 metrics `ok` in both `warm-idle` and `cold-idle`).

## Performance

Compare paired builds on gigabyte with `tools/gigabyte-baseline.sh` (`docs/reference/development.md`, Performance Baselines). Latest paired run (December 14, 2026, `feature/desktop-interactions` vs `d5d4b87`, 5 warm-idle + 5 cold-idle runs, `.tmp/perf-neon/runs/20261214-212405/report.md`): all 57 metrics passed in both variants (`startup_folder_ms` 275 → 273 ms warm, 265 → 270 ms cold; 0 startup stalls; `blank_visible_rows` 0; `fling_stop_to_thumbnails_ms` 16 → 15 ms warm, 15 → 14 ms cold; cold-idle `peak_rss_mb` 1536 → 1423 MiB). Last accepted baseline was December 13, 2026 (`feature/remove-libadwaita` vs `main`).

Not measured: the desktop's graphics-card renderer, input handling before the shortcut, a cold operating-system file cache, HEIC browsing, and graphics memory.

## Recently accepted

Details in `docs/archive/history.md`.

- **December 14:** Drag-resizable Library sidebar (180–420 px, persisted in `sidebar-width`), unified vertical sidebar scroll with compact `1 px` tree-guide indentation, and on-demand floating search overlay + headerbar active-filter pill (`filmstrip.rs` untouched).
- **December 13:** Work Order item 37 — Libadwaita completely removed; pure GTK4 4.20+ with darkroom stylesheet, `SplitView`, unified stacked `SheetHost`, and arrow-free popovers.
- **December 13:** clean-up: canvas spike removed, Keys Sheet and manual completed, test gaps closed, roadmap tidied.
- **December 13:** fixes from the review of performance PRs 1–4; benchmarks run on gigabyte.
- **December 11:** performance PRs 1–4; local curation features and the ComfyUI Workbench bridge (D59–D63).
- **December 8:** Workbenches and Table Mode (D50–D57); the design pass (D58).
