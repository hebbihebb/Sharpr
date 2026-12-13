# Current Tasks

## Active: clean-up (`chore/cleanup`)

Implemented, awaiting acceptance: the canvas spike harness is removed, the Keys Sheet and manual cover Mask Mode and the ComfyUI bridge, three test gaps are closed, and the roadmap and reference docs are brought up to date.

## Next

Item 37 in `ROADMAP.md`: remove Libadwaita. The user decides when it starts.

## Performance

Compare paired builds on gigabyte with `tools/gigabyte-baseline.sh` (`docs/reference/development.md`, Performance Baselines). The last accepted run was December 13, 2026: the review fixes against `main`, five warm runs, every metric within its limit. The study behind performance PRs 1–4 is on `perf/neon-exploration` (`PERF_BASELINE.md`, `PERF_RESULTS.md`).

Not measured: the desktop's graphics-card renderer, input handling before the shortcut, a cold operating-system file cache, HEIC browsing, and graphics memory.

## Recently accepted

Details in `docs/archive/history.md`.

- **December 13:** fixes from the review of performance PRs 1–4; benchmarks run on gigabyte.
- **December 11:** performance PRs 1–4; local curation features and the ComfyUI Workbench bridge (D59–D63).
- **December 8:** Workbenches and Table Mode (D50–D57); the design pass (D58).
