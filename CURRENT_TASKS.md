# Current Tasks

## Edit redesign, step one (D69): accepted by the user December 18, on `main`

Report with a working prototype: `docs/research/edit-redesign/report.html` (accepted by the user December 18). Steps: **1 crop, safe Save, Restore, parked originals home** (done) · **2 versions, AI results and other programs** (next) · **3 upscale many, then review** · **4 the new bench (buckets become benches, kept searches)** · **5 light, colour and sharpening on trial**. Where they differ, the report wins over the two studies beside it.

Reviewed before any code by GPT-6.3 Astra (data safety, 12 findings) and Gemini 4 Neon (workflow, 14 findings). Those touching step one are built in: verify after the swap, a synced record on disk, recovery by real hashes, outside changes kept, Restore from the first day, the question before unsaved changes are left, one worker when stepping. Left for later steps: baked-upscale warning (2), named review line (3), an `undecided` flag and stable ids when buckets are converted (4).

- [x] save core with kept originals  - [x] Edit mode  - [x] parked originals offered back  - [x] review + baseline  - [x] user acceptance

In place: PNG and JPEG. JPEG XL, WebP and AVIF save a copy for now. Code review (GPT-6.3 Astra, Medium, read-only): 12 findings, all verified and fixed with tests. Checks on gigabyte: `./check.sh` clean (557/557 unit tests), 5/5 Edit mode/parked-originals/crop GTK tests pass, 15/15 vault tests pass on btrfs. Baseline on gigabyte against `main` (`34a28b8`), 5 warm-idle + 5 cold-idle runs: 114/114 metrics within limits (`startup_folder_ms` 309 → 280 ms warm, 330 → 316 ms cold; `thumbnail_scroll_p95_ms` 361 → 349 ms cold; `blank_visible_rows` 0; `stalls_startup_count` 0).

## Crop Presets & Crop for Phone (D68): accepted by the user December 18, on `main`

Upgraded Crop Mode with `16:9 | Phone | Free | More ▾` (16:10, 21:9, 3:2, 4:3, 1:1), portrait/landscape orientation turning (`X`, `sharpr-turn-symbolic`), and **Crop for Phone…** (`Ctrl+Alt+G`) targeting Galaxy S25 (19.5:9 = 6:13 portrait / 13:6 landscape; 1080×2340) with subject-aware framing, content-box awareness, resolution cautions, and `Phone Crop` Edit Bench lineage. Review (GPT-6.3 Astra, Medium, read-only): 6 findings, all fixed. Checks on gigabyte: `./check.sh` clean (524 unit tests) and 10/10 crop/guide/shortcut GTK tests pass.

## Add as Edit of… (D67): accepted by the user December 18, on `main`

Connects an image edited in another program to its original, compares the two and sends the edit home under the original's name. Also fixed here: several covers open together on one Table; pasting copied files into a workspace copies them; Copy/Cut Files work on Table cards; **Return Original & Discard Drafts** works from the Table.

The Edit Bench reload loop is accepted and on `main` (`f6c1a1b`).

Flaky, seen once in 8 runs: `crop_and_export_choices_cover_menus_guide_fullscreen_and_keyboard` cropped the wrong source image.

## Active: Edit Workspaces (Work Order item 54, `feature/edit-workspaces`)

Plan: `docs/research/workbenches/edit-workspaces-plan.md` (accepted by the user December 15; audited by Neon). Phases: 0 reported bugs · 1 workspaces backend + `Sharpr Edits` root · 2 Edit action and menus · 3 Export sheet · 4 two-level bench + Table · 5 docs (D66). Progress:

- [x] Phase 0  - [x] Phase 1  - [x] Phase 2  - [x] Phase 3  - [x] Phase 4  - [x] Phase 5  - [x] review + baseline  - [ ] user acceptance

Review (GPT-6.3 Astra, Medium, read-only): 7 findings, all confirmed and fixed in `f14958e` with tests. Baseline on gigabyte against `main` (`d975cb5`), 5 warm-idle + 5 cold-idle runs: 114 of 114 metrics within limits (`startup_folder_ms` 260 → 265, `thumbnail_scroll_p95_ms` 366 → 381, limit 436). Checks: `./check.sh` clean; 517 unit tests and 88 GTK tests pass.

Not done (out of scope or left for later): Rename Workspace… on a cover; Alt+drag a card out of the Table; a migration tool for the old `Work` folder (U4: none planned).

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
