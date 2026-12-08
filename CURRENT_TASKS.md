# Current Tasks

## Active: Workbench evolution (integration branch `feature/workbench-canvas`)

**Lead:** Gemini 4 Neon in T3 Code (picked up from Claude Opus 5.5 on December 8; delegates builds/reviews to GPT-6.2 Sol). Builds and tests run on gigabyte (`tools/gigabyte.sh`), measurements on the laptop. Nothing merges into `main` until the user accepts.

- **Done on the branch:** remote build workflow (`8af60a9`); item 41 baselines (`e2adb26`, merged `1c34f04`); item 44 seam plan (no `setup()` split needed; Table Mode follows Compare's pattern); items 42+43 green `./check.sh` (`fix/green-check`, merged `0a6ad7f`: Rust 1.100.1, rusqlite 0.43 with SQLite 3.54, old-database tests, HEIC encode outside glycin's sandbox); item 45 canvas spike (**GTK4 accepted and locked in**, December 8; Rune failed to run on user's manual test).
- **Running:** item 46 (Workbench folders, schema v3, Send to Work, Work sidebar) and item 49a (Table Mode canvas core integrated from `spike/canvas-gtk`) in parallel on GPT-6.2 Sol worktrees.
- **Item 49a** is committed on `t3/table-mode-canvas-core` (`0d02bf8`). On gigabyte, the locked build and `./check.sh` passed with 396 tests, and all 48 off-screen GTK tests passed. The 30-image debug/Cairo spike run exercised load, deep LOD and Peek. RSS was still 31.7 MiB above idle two seconds after exit. The 500-image Vulkan release gate and paired laptop baselines remain for the integration candidate.
- **Next:** integrate & cross-review 46 + 49a; then items 47 (Send Home & links), 48 (live reconciliation & outside moves), and 50 (piles, Auto-Group, Explode, suggested labels, Save Pile as Bucket); then full baseline + GTK verification.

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
