# Current Tasks

## Active: Workbench evolution (integration branch `feature/workbench-canvas`)

**Lead:** Gemini 4 Neon in T3 Code (delegating builds/reviews across Claude and Codex as available). Builds and tests run on gigabyte (`tools/gigabyte.sh`), measurements on the laptop. Nothing merges into `main` until the user accepts.

- **Done & verified on `feature/workbench-canvas` (ready for user acceptance — not merged to `main` or pushed):**
  - Remote build workflow (`8af60a9`); item 41 baselines (`e2adb26`, merged `1c34f04`); item 44 seam plan; items 42+43 green `./check.sh` (`0a6ad7f`); item 45 canvas spike (**GTK4 locked in**).
  - Item 46: Workbench folders, schema v3 (`VACUUM INTO` backup + `sharpr.lock`), Send to Work (`Ctrl+Shift+W`) + Undo, Work sidebar, D57 Edits-bucket exclusion.
  - Item 47: Send Home (`Ctrl+Shift+P`, editable `<stem>-<suffix>`, D57 second-winner with "Keep both"), bucket transfer, Wallslæd `Relink`, D49 Replace link carry-over, `Work: <name> (N) ↗` readout link & reopen (`Ctrl+Shift+O`), Undo.
  - Item 48: Live reconciliation, in-place edit refresh, outside-moved winners & same-folder near-duplicate notice, D55/D57 search (`In Work/…`, `rejected/` last, `-work`).
  - Items 49–50: Table Mode canvas (`Alt+T`), minimap (`M`), Tidy/snapping, named layout Undo, Compare return target, Workbench SQLite layout persistence, `ORIG` cues, folded `rejected/` piles, first-open similarity grouping, Auto-Group, offline suggested labels, Save Pile as Bucket, Arrived tray wired to `root_watch`.
  - Verification: `./check.sh` passes (**448/448** unit/integration tests, fmt, clippy `-D warnings`, deny, machete); full off-screen GTK suite passes (**52/52** tests); 500-image AMD Radeon 780M Vulkan canvas gate passes **5/6 gates** (`0` dropped frames, `0` stalls ≥ 50 ms, `1.19 / 1.78 / 5.53 ms` frame work p50/p95/max, `0.53 ms` snapshot median at ~100 visible, `33.65 / 49.80 ms` LOD, `5/5` Peek images shown including 120 MP JPEG, `+203.7 MiB` peak board RSS; post-leave RSS `234.6 MB` matches the accepted GTK4 spike's Mesa RADV floor); paired D56 `warm-idle` baseline parity verified (53/57 pooled limits pass on 2-rep check with `open_large_folder_ms` 238.5 ms, `open_library_folder_ms` 204.5 ms, `peak_rss_mb` 3205.5 MB; search-cue fingerprint lookup narrowed to primary-key range scan on `Work/`).
- **Next:** User hands-on trial & Single-Pick acceptance on `feature/workbench-canvas` before merging to `main` and offering push.

## Baseline (D56), December 7, 2026

`main` at `336c175`, release build, off screen (Cairo renderer), six runs of each variant. A later change fails a metric when its median is over the limit in brackets: baseline median + the largest of 5%, twice the spread, and a small floor. Prefer a paired run (`--binary before=… --binary after=…`). Full figures and spreads: `.tmp/baselines/pooled/report.md` (not in Git).

| Median (limit) | Warm, idle | Cold, idle | Warm, indexing | Cold, indexing |
| --- | ---: | ---: | ---: | ---: |
| Startup → first image, s | 1.50 (2.02) | 1.58 (1.86) | 1.52 (1.66) | 1.68 (1.92) |
| Open 40 images → thumbnails, ms | 218 (242) | 237 (261) | 246 (262) | 292 (418) |
| Open 240 mixed → thumbnails, ms | 548 (662) | 872 (1152) | 581 (683) | 982 (1150) |
| Open 2,400 images → thumbnails, ms | 493 (603) | 544 (814) | 566 (828) | 692 (914) |
| Rapid switch, last folder shown, ms | 242 (282) | 264 (282) | 274 (324) | 316 (366) |
| Thumbnail after folder change p50, ms | 166 (190) | 178 (222) | 169 (219) | 220 (260) |
| Thumbnail after folder change p95, ms | 245 (319) | 693 (945) | 333 (701) | 790 (908) |
| Thumbnail after scroll jump p50, ms | 57 (73) | 2997 (3325) | 64 (120) | 3098 (3394) |
| Thumbnail after scroll jump p95, ms | 58 (74) | 28328 (33308) | 65 (119) | 31608 (33189) |
| Step to next image p50, mixed, ms | 137 (153) | 140 (160) | 150 (166) | 153 (169) |
| Step to next image p95, mixed, ms | 487 (531) | 486 (528) | 534 (584) | 541 (568) |
| Step to next image p50, wallpapers, ms | 199 (215) | 245 (272) | 220 (238) | 281 (302) |
| Step to next image p95, wallpapers, ms | 654 (701) | 778 (817) | 716 (788) | 862 (1029) |
| Visual search, first query, ms | 3071 (3694) | 3026 (3177) | 3204 (4022) | 3239 (3604) |
| Visual search, later queries, ms | 391 (652) | 500 (800) | 904 (1643) | 848 (1490) |
| Filter chips (`4k png`), ms | 252 (304) | 255 (271) | 287 (336) | 269 (287) |
| Stalls while browsing, count | 15 (25) | 15 (29) | 20 (30) | 15 (25) |
| Stalls while browsing, worst, ms | 126 (310) | 129 (161) | 125 (319) | 124 (218) |
| Stall at startup, worst, ms | 268 (294) | 260 (298) | 274 (338) | 272 (306) |
| Peak RSS, Sharpr, MB | 3147 (3365) | 3854 (4046) | 3708 (3946) | 4058 (4458) |
| Peak RSS with model and loaders, MB | 4061 (4415) | 4746 (5482) | 5922 (6484) | 5996 (7216) |
| Rows left blank, count | 1 (2) | 2 (4) | 1 (2) | 2 (4) |

Batch two passed batch one's limits on 227 of 228 comparisons (the other: 142 ms against 138), so rerun a lone failure before trusting it. Batch one ran under a 9 GB cap, batch two under 6 GB without swap, which every run reached (page cache reclaimed, nothing killed).

**Found, not changed:**
- **Scrolled thumbnails lose priority:** the filmstrip assumes 220 px rows (`ESTIMATED_ROW_HEIGHT`); they are 190 px apart. After a jump deep into a folder it prioritises rows off screen (row 1599 on screen, 1381 prioritised) and the visible ones wait their turn in preload: up to 30 s with an uncached 2,400-image folder.
- **A blank bottom row:** after a folder change the partly visible sixth row (78 px) often gets no thumbnail until scrolled.
- Peak memory is 3–4 GB in this session.
- `cargo deny` now also flags `serde_json` (RUSTSEC-2026-0649, -0650 and a `RUSTSEC-0000-0000` entry), besides RUSTSEC-2026-0459.

**Checks (at `336c175`):** `cargo build`, clippy with all features, 361 of 365 tests (the four known AVIF/HEIC ones fail), all 47 GTK tests, machete. `cargo deny` fails on the advisories above. Items 42+43 fixed the four tests and the advisories.

**Parity gaps** (manual steps in the checklist): bucket nesting in the interface; visual-search ranking without the model variables; WebP output with transparency; AVIF and HEIC (their tests verify nothing until item 43); Undo after Find Copies; Wallslæd delivery.

**Not measured:** the desktop's graphics-card renderer; input handling before the shortcut; a cold operating-system file cache; startup during indexing (indexing starts later); HEIC browsing; graphics memory.

`feature/remote-build` moves compilation, functional checks and native release builds to gigabyte. See [Remote builds on gigabyte](docs/reference/development.md#remote-builds-on-gigabyte). Item 41 and the canvas performance gates still run on petabyte.

**Items 42 and 43 (December 7):** committed on `fix/green-check`, from `feature/workbench-canvas`; not merged or deployed. `./check.sh` passes on gigabyte and the locked build, clippy, machete and deny pass on petabyte, both with the pinned Rust 1.100.1; a probe on petabyte confirms HEIC is written again. Still to do: compare with item 41's baselines, and try a HEIC Crop Copy after the next deploy.

## Recently accepted and merged

November 25: Real detail (D48, item 39) and Replace with upgrade (D49, item 40), with review fixes (`1e92746`..`e1aa973`); merged, pushed to `origin/main`, deployed natively; Wallslæd `Relink` merged and installed. Details in `docs/archive/history.md`.
