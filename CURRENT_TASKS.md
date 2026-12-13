# Current Tasks

## Active: Item 37 — Remove Libadwaita (`feature/remove-libadwaita`)

Implemented and verified on `feature/remove-libadwaita` (pending review and user acceptance; not merged): zero Libadwaita dependencies or links, pure GTK4 4.20+ with Sharpr's own darkroom stylesheet, `SplitView`, unified `SheetHost`/`sheets.rs`, and arrow-free popovers.

## Next

Review and accept `feature/remove-libadwaita`. Optional ideas are in `ROADMAP.md` → Backlog.

## Performance

Compare paired builds on gigabyte with `tools/gigabyte-baseline.sh` (`docs/reference/development.md`, Performance Baselines). The last accepted run was December 13, 2026: the review fixes against `main`, five warm runs, every metric within its limit. The study behind performance PRs 1–4 is on `perf/neon-exploration` (`PERF_BASELINE.md`, `PERF_RESULTS.md`).

Not measured: the desktop's graphics-card renderer, input handling before the shortcut, a cold operating-system file cache, HEIC browsing, and graphics memory.

## Recently accepted

Details in `docs/archive/history.md`.

- **December 13:** clean-up: canvas spike removed, Keys Sheet and manual completed, test gaps closed, roadmap tidied.
- **December 13:** fixes from the review of performance PRs 1–4; benchmarks run on gigabyte.
- **December 11:** performance PRs 1–4; local curation features and the ComfyUI Workbench bridge (D59–D63).
- **December 8:** Workbenches and Table Mode (D50–D57); the design pass (D58).
