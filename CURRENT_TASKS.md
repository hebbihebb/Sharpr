# Current Tasks

## Active: `feature/ai-workbench-bridge` (implemented & verified, awaiting manual trial / deploy)

All 6 PRs from [`AI_FEATURES_RFC.md`](AI_FEATURES_RFC.md) (D59–D63) plus Codex cross-provider review fixes are committed on `feature/ai-workbench-bridge` (branched from `main@0a07cc5`, zero new Cargo dependencies):

1. **PR 1 (`da5b1f6`):** Zero-dependency LAN ComfyUI API client (`src/comfy/`), 3-tier API-format preset loader, and native 1:1 ROI + CIE-Lab Laplacian pyramid stitcher.
2. **PR 2 (`63fe161`):** Opt-in Zero-UI ComfyUI Workbench Bridge (`workbench-bridge-enabled = false`) in Preferences, image/Table menus, and Receipt Line progress/cancel.
3. **PR 3 (`fe8a340`):** Darkroom `CLEAN` Mask Mode overlay (`R` box, `B` brush, `[ ]` size, `Ctrl+Z` undo, `Enter` run).
4. **PR 4 (`bd372b4`):** Pure-vector curation features (`Distinct First`, `Least Alike`, multi-image & bucket `Find More Like These`).
5. **PR 5 (`cc00aed`):** Bars & Borders (`bordered` / `-bordered` chip, Info content readout, Crop-to-Content) + OKLab perceptual `Brightness` sort (`image_look` table).
6. **PR 6 (`08da337`):** Subject-aware 16:9 placement (`export/auto_frame.rs`) for 16:9 Guide & Crop Copy + `C` centre shortcut.
7. **Review hardening (`4bef320`):** Workbench/disabled-folder/symlink validation + Send Home origin registration, targeted cancel (`/interrupt` with `prompt_id` only if executing + post-stitch cancel check), `LoadImageMask` `channel="red"`, `SaveImageWebsocket` binary capture, off-thread preset cache & mask rasterization, Mask Mode request/stamp guards, strict HTTP/WS framing, non-truncating ROI edge-pad & alpha preservation, folder-open Brightness/vector sort persistence, and smooth-gradient framing threshold.

**Next:** Close running Sharpr instance on `petabyte` to run native launcher deploy (`python3 tools/install-native-launcher.py --remote gigabyte`), test manually against `http://192.168.8.104:8188`, then accept/merge to `main`.

**Performance PRs 1–4** were **accepted, merged into `main`, pushed, and deployed natively** (`ef48a81`..`a7ef813`). Reference study remains on `perf/neon-exploration` (`PERF_BASELINE.md`, `PERF_RESULTS.md`). Next in `ROADMAP.md`: item 37 (finish leaving Libadwaita piece by piece).

- **Paired `main@18cb3e1` → landed `main` (`c195b5f`) on `petabyte`:** `peak_rss_mb` `3,117 → 711 MB` (`warm-idle`, `-77.2%`) and `3,921 → 1,526 MB` (`cold-idle`, `-61.1%`); cold `thumbnail_scroll_p95_ms` `26,023 → 358 ms` (`-98.6%`); `blank_visible_rows` `1 → 0`; `open_large_folder_ms` `292 → 63 ms` (`-78.4%`); `viewer_library_p95_ms` `633 → 53 ms` (`-91.6%`, 100% sandboxed `glycin`); `viewer_mixed_p95_ms` `537 → 87 ms` (`-83.7%`); `search_visual_first_ms` `2,908 → 1,406 ms` (`-51.7%`); `stalls_session_count` `15 → 5` (`cold-idle`, `-66.7%`).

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

**Checks (at `336c175`):** `cargo build`, clippy with all features, 361 of 365 tests (the four known AVIF/HEIC ones fail), all 47 GTK tests, machete. `cargo deny` fails on the advisories above. Items 42+43 fixed the four tests and the advisories; at the D58 merge (`56e5844`) `./check.sh` passed 458/458 and the off-screen GTK suite 64/64.

**Parity gaps** (manual steps in the checklist): bucket nesting in the interface; visual-search ranking without the model variables; WebP output with transparency; AVIF and HEIC (their tests verify nothing until item 43); Undo after Find Copies; Wallslæd delivery.

**Not measured:** the desktop's graphics-card renderer; input handling before the shortcut; a cold operating-system file cache; startup during indexing (indexing starts later); HEIC browsing; graphics memory.

`feature/remote-build` moves compilation, functional checks and native release builds to gigabyte. See [Remote builds on gigabyte](docs/reference/development.md#remote-builds-on-gigabyte). Item 41 and the canvas performance gates still run on petabyte.

## Recently accepted and merged

- **December 11 (Performance PRs 1–4):** Landed on `main` (`ef48a81`..`c195b5f`, deployed natively, pushed) — (1) filmstrip scroll-jump priority, exact dynamic row height, zero blank bottom rows, bounded thumbnail window, streaming PNG thumbs, 512 MB decode budget, and 160 px system thumbnail resize; (2) debounced settings save, atomic splice, diff-only SQLite reconcile, O(N) folder-open row append, and idle-sliced file monitors; (3) 4-way parallel sliding-window viewer prefetch, `glycin` decode cancellation, and reusable `display_scale` pool (100% sandboxed); (4) visual search server warm-up + SQLite generic-vector cache + 8-wide ranking, parallel nice-19 Real Detail, and 4-way parallel Batch Export.
- **December 8 (D58):** UI & Usability Design Pass across 5 phases (`56e5844`, deployed natively, pushed) — Sharpr's own darkroom-instrument standard beyond GNOME/GTK conventions, unified action targeting & scope-aware context menus, same-name Send Home, prominent `Table Alt+T` entry & 26 px Selection Strip, streamlined `TABLE` / `COMPARE` / `REPLACE` / `CROP` mode bars with accent hairline, top-right Arrived tray + `Place as Pile`, accessible Peek HUD, single `keys.rs` registry + mode-aware Keys Sheet retiring `AdwShortcutsDialog`, monospace Receipt Line retiring all Libadwaita toasts (with `Open` + `Undo` + Browse `Ctrl+Z` + `Find Copies` Undo), in-window Work sheets, scoped monospace empty states, dark-only enforcement (item 36 complete), and square 4 px window controls. Details in `docs/archive/history.md`.
- **December 8:** Workbenches and Table Mode sorting canvas (Work Order items 41–50, D50–D57), remote build workflow on `gigabyte`, green `./check.sh` (rusqlite 0.43, HEIC encoder sandbox fix), GTK4 canvas choice, schema v3, Work sidebar, Send to Work / Send Home, Wallslæd `Relink`, live reconciliation & outside-move detection, D55/D57 search (`In Work/…`, `rejected/` last, `-work`), Table Mode canvas (`Alt+T`), piles, grouping, suggested labels, Save Pile as Bucket, and Arrived tray (`15f0ea1`, deployed natively, pushed). Details in `docs/archive/history.md`.
- **November 25:** Real detail (D48, item 39) and Replace with upgrade (D49, item 40), with review fixes (`1e92746`..`e1aa973`); merged, pushed to `origin/main`, deployed natively; Wallslæd `Relink` merged and installed. Details in `docs/archive/history.md`.
