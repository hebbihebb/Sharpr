# Current Tasks

## Active: Workbench evolution, starting with item 41

**Branch:** none yet; planning docs merged into `main` December 7, 2026. **Lead:** Claude Opus 5.5 in T3 Code, with Gemini 4 Neon (interaction design, canvas prototype) and GPT-6.2 Sol (systems and feasibility, plan critique).

**State (December 7, 2026):** the user accepted the Workbench direction and the canvas prototype ("really impressive"). The design is written up in `docs/reference/workbenches.md` (decisions D50–D56 in `product.md`, research and prototype in `docs/research/workbenches/`), and the build order is Work Order items 41–50 in `ROADMAP.md`.

**Next:**
1. Item 41 (baselines); items 42 and 43 are done (below). Item 45 (canvas spike) can start after 41.

`feature/remote-build` moves compilation, functional checks and native release builds to gigabyte. See [Remote builds on gigabyte](docs/reference/development.md#remote-builds-on-gigabyte). Item 41 and the canvas performance gates still run on petabyte.

**Items 42 and 43 (December 7):** committed on `fix/green-check`, from `feature/workbench-canvas`; not merged or deployed. `./check.sh` passes on gigabyte and the locked build, clippy, machete and deny pass on petabyte, both with the pinned Rust 1.100.1; a probe on petabyte confirms HEIC is written again. Still to do: compare with item 41's baselines, and try a HEIC Crop Copy after the next deploy.

## Recently accepted and merged

November 25: Real detail (D48, item 39) and Replace with upgrade (D49, item 40), with review fixes (`1e92746`..`e1aa973`); merged, pushed to `origin/main`, deployed natively; Wallslæd `Relink` merged and installed. Details in `docs/archive/history.md`.
