# Current Tasks

## Active: UI & Usability Design Pass (D58) on `feature/ui-design-pass`

Approved plan (December 8, 2026) moving Sharpr to its own darkroom-instrument standard beyond GNOME/GTK conventions (D58), eliminating scope/targeting leaks, adding prominent Table Mode entry and unified mode chrome, and introducing five plain-GTK4 darkroom components:
- **Phase 1 (verified)** covers shared image targeting and Browse guards, scope-aware menus, Table board identity, Replace preview validation, disabled-path writes, and same-name Send Home with rollback and Undo. Gigabyte passed 452 regular tests, all 53 off-screen GTK tests, and the final nine targeted high-contrast GTK checks.
- **Phase 2 (verified)** adds the neutral `Table Alt+T` filmstrip entry (adaptive keycap, scope-true tooltip), the `≡` View section, Workbench-row `▦` buttons, the 26 px Filmstrip-Foot Selection Strip with Browse Escape order, and unified mode bars (mode word, accent hairline, keyed exits) for Table (`Make Pile`, `Arrange ▾`, `Pile ▾`, truthful saved/saving/session badge), Compare/Replace and Crop (keyboard nudge/resize). Gigabyte passed `check.sh` (452 tests) and all 55 off-screen GTK tests.
- **Phase 3 (verified):** Table craft — Arrived tray top-right + `Place as Pile`, accessible Peek HUD, `MenuHit` empty-canvas menu, card-only `Delete`, card vs pile `Ctrl+B`, drawn pile `⋯`, keyboard pile nav & `Shift+Arrow`, high-contrast canvas palette.
- **Phase 4 (verified)** adds the in-window sheet host (`ui/sheet_host.rs`: scrim, Tab containment, Escape, focus returned, unified `has_modal_sheet`) and the single `ui/keys.rs` registry. The mode-aware Keys Sheet (`ui/keys_sheet.rs`, instant filter, fits 1024 × 600) retires `AdwShortcutsDialog`. User Guide tables now wrap, and `manual.md` is rewritten for Linux, multiple roots, Workbenches, Table, Peek and D58 Replace. The monospace Receipt Line (`ui/receipt.rs`) replaces toasts, with up to 2 keyed actions, a countdown, Browse `Ctrl+Z`, inline progress/Cancel and `Find Copies` trash Undo that updates the Table. Export no longer hangs if its worker disappears. Gigabyte passed `check.sh` (457 tests) and all 62 off-screen GTK tests.
- **Phase 5 (verified)** moves Send to Work, its subfolder form, Send Home and "Which Workbench?" into the in-window sheet host (mode word + `Close Esc` bar, Enter submits, native chooser keeps the sheet mapped). The filmstrip's AdwStatusPage becomes a scoped monospace `EmptyState` (Folder/Bucket/Workbench/search/Similar, plus loading, failed-read and no-index states); an empty Work section says `Ctrl+Shift+W sends images here`. The search placeholder names its scope. Sidebar headings are unified (no bold Folders, one trailing icon), Work rows get a filled workbench glyph, all Sharpr SVGs are filled paths. The readout's Work link reads `↗ Work/<name> · N images` with a `Ctrl+⇧O` cap while Info is open; the orphan quality label is gone. Sharpr forces dark (keeps high contrast), window controls are square 4 px, CSS literals moved to tokens (`--sharpr-focus`, `--sharpr-error`, `--sharpr-pill-bg`, `--sharpr-hint-bg`). The Selection Strip has one button set; Browse Escape works from filmstrip focus; search/Compare rebuilds and crop keep focus. Gigabyte passed `check.sh` (458 tests) and all 64 off-screen GTK tests; final shots in `.tmp/d58-final-shots/` (not in Git).
- **All five phases verified**; the branch awaits the user's review before merging to `main`.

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

## Recently accepted and merged

- **December 8:** Workbenches and Table Mode sorting canvas (Work Order items 41–50, D50–D57), remote build workflow on `gigabyte`, green `./check.sh` (rusqlite 0.43, HEIC encoder sandbox fix), GTK4 canvas choice, schema v3, Work sidebar, Send to Work / Send Home, Wallslæd `Relink`, live reconciliation & outside-move detection, D55/D57 search (`In Work/…`, `rejected/` last, `-work`), Table Mode canvas (`Alt+T`), piles, grouping, suggested labels, Save Pile as Bucket, and Arrived tray (`15f0ea1`, deployed natively; pending push). Details in `docs/archive/history.md`.
- **November 25:** Real detail (D48, item 39) and Replace with upgrade (D49, item 40), with review fixes (`1e92746`..`e1aa973`); merged, pushed to `origin/main`, deployed natively; Wallslæd `Relink` merged and installed. Details in `docs/archive/history.md`.
