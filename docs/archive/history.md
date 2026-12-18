# Development History

A compact record of how Sharpr got here. It is historical context, not instructions; `AGENTS.md` and `ROADMAP.md` are authoritative. Commit-level detail lives in Git.

## April 2026: foundation

- GTK4/Libadwaita scaffold, folder browsing, filmstrip, viewer, metadata, and background thumbnail loading arrived quickly (about 230 commits).
- Background decode, metadata, quality scoring, persistent library index, tags, collections, and duplicate detection followed.
- Local AI tag suggestions and upscale backends (ONNX, CLI, ComfyUI) were explored.
- Lesson: when custom code became fragile, existing GTK, GNOME, system, or crate facilities usually worked better.

## May 2026: reliability and the Tasks era

- Reliability, a Tasks queue, Compare, and GNOME polish were the focus. `FocusedImageSet` became the model for non-folder filmstrip views, and context menus moved to `GMenu`/`GAction`.
- Completed tracks: thumbnail-scheduling and stale-generation regression tests, extraction of the Compare controller and collection dialogs, the Tasks dashboard (queue runner, flicker fix, batch editing), the Compare/viewer OSD, an action-map audit, collection/task-history migration tests, HIG writing-style and CSS theme audits, and a Rust version pin. The last archived plan item was step 14f (Tasks queue batch editing).
- Scope decided against: rotate/flip editing, ONNX downloader, sharpness backfill, splash screen, import workflow, saved searches, batch rename, and metadata writing.
- Planning then lived in `MASTER-PLAN.html`, `COMPLETED.html`, and `HISTORY.html`. They are now retired; the external-edit/image-family design from that period is `external-edit-workflow.md` in this folder.

## July 2026: viewer-first reset (`viewer-reset` branch)

- Commit `533c43e` removed about 12,000 lines: the Tasks dashboard and pipeline, every upscale backend and model asset, AI tag suggestions, generated-output comparison state, and runtime networking.
- Generic two-selection Compare and deterministic Resize Copy replaced them, and shared UI state plus schema initialization were isolated. Legacy task tables and settings keys were left inert rather than dropped, to protect user data.
- `main` was left at the pre-reset state (`2679e44`). `viewer-base` (`f1d937c`) marks the reset baseline.

## October 2026: wallpaper roadmap and the realignment

- October 12: Codex adopted a wallpaper-focused roadmap (`41a1a19`). It repaired the native launcher, implemented scoped search, manual-tag persistence fixes, aspect/resolution controls, and Crop/WebP copies in the working tree, and ran a semantic-search benchmark (EmbeddingGemma 2 reference and native llama.cpp, plus SigLIP 2) on a 1,000-image, 30-query sample.
- The same day produced four documentation-only commits: a self-audit, an independent audit (`audit-2026-10-12.md`), and a next-steps plan (`next-steps-2026-10-12.md`). Meanwhile about 2,400 lines of implementation stayed uncommitted. This review-and-remediation chain is why `AGENTS.md` now says "finish, then stop".
- Documentation realignment: `AGENTS.md` was rewritten to be concise and agent-neutral, `ROADMAP.md` was rebuilt from repository evidence, and `docs/reference/development.md` was added. The dated audit and plan documents moved here. `completed.md` was folded into this file. The unused `GEMINI.md` and `ANTIGRAVITY.md` stubs were removed. A clean V2 rewrite was evaluated and rejected in favor of refactoring areas as phases touch them (see `ROADMAP.md`).

## October 20, 2026: PNG output defaults (D47, Work Order item 38)

Accepted by the user: Crop Copy and single/batch export start with PNG,
with explicit WebP and per-source Original choices remembered separately.
Menus, shortcuts, guide crop, fullscreen, settings, generic export icon and
help agree. Existing safe writers, file operations and Edits buckets stay.
PNG keeps decoded 8/16-bit samples, alpha, compatible raster ICC profiles
and PNG color-definition metadata; unsupported float/ICC cases fail explicitly.
JPEG XL/AVIF/HEIC profile metadata and AVIF/HEIC 8-bit decoding limits are
shown beside the format choice. The direct PNG API reuses an existing crate.
Implementation `be29be9`; fresh verification `7e26d73`. `./check.sh` (330 tests)
and all 43 off-screen GTK workflows pass; a fresh 31-regression/five-GTK run,
screenshot inspection and independent pixel/profile decoding also pass.
PNG is a preparation policy, not a confirmed fix for the discarded SeedVR
banding examples. Merge, native deployment and push explicitly authorized.

## Lessons

- Protect filmstrip and thumbnail responsiveness above speculative architecture.
- Folders are the truth. SQLite remembers curation state and accelerates browsing.
- Stale-prone background flows need generation counters.
- Use platform widgets and libraries before custom code.
- Keep agent docs short enough to be read. Commit working code before writing more plans about it.


## October 2026: repository checkpoint

The documentation realignment was followed by separate verified commits for dependency fixes, displayed dimensions and safe copy services, scoped browsing/manual bucket persistence, Crop/WebP dialogs, and offline benchmark tools. Full starting work and trial-only wiring were preserved on local archive branches. All normal checkpoints build; default checks and isolated GTK workflows pass. No model runtime or trial placeholder was added to the normal branch.

Builds used an isolated target, leaving the user's existing launcher binary unchanged. Live Sharpr activity prevented claiming an idle backup or settings/WAL equivalence. Deployment, real-library release measurements, acceptance and `main` fast-forward remain Phase 0 steps requiring separate authorization. No branch/worktree was deleted and nothing was pushed.

## October 2026: product vision

The evening of October 12, a product-design interview with the user corrected the direction. Manual tagging is no longer a core feature to repair. Visual search plus typed filters should replace tags for finding images, and buckets remain the hand-curated way to keep them. The approved vision and decision log (D1–D19) are in `docs/reference/product.md`. The roadmap was restructured into Phases 0–9: new phases for file identity and buckets, cleanup, and Compare, and tags frozen until visual search passes its evaluation. No code changed.

## October 2026: architecture decision (continue, refactor where touched, no V2)

Moved here from `ROADMAP.md` on December 8, 2026; the roadmap keeps the decision and its revisit triggers. The figures are as of October 2026 (by December the code had grown to about 85,000 lines).

**Options compared:**
- **Continue unchanged:** risky because `window.rs` keeps growing.
- **Incremental refactor:** chosen.
- **Clean minimal V2** that reuses selected components: rejected.

**Evidence from the code:**

- **Size:**
  - about 25,600 lines total
  - about 3,300 lines of tests
  - about 1,200 lines compiled out with `#[cfg(any())]`
  - about 21,000 lines of production code
- **Where the complexity is concentrated:**
  - `ui/window.rs` has about 5,000 lines (one 2,117-line `setup()`), imports 30 modules, and has 153 commits, 53 of them fixes.
  - The GTK-free services (index, tags, export, JXL, metadata, quality, duplicates, bench, and config; about 4,200 lines) are cleanly separable already.
- **The parts the user values most carry the most embedded knowledge.** Filmstrip, thumbnails, `LibraryManager`, and viewer total about 5,500 lines, with 89 fix or performance commits covering stale generations, folder-switch hitches, placeholder handoff, and duplicate-open stalls. A V2 would either port this code almost verbatim, which makes it a refactor with extra steps, or rediscover those fixes.
- **User data pins the persistence design either way.** A V2 must read the same two databases (legacy columns, tag-backed buckets, path keys) and the same GSettings schema, or ship a migration importer. That importer is new data-loss risk, not less.
- **Every real defect found is local:** tag pruning, unchecked rename, bucket tag removal, worker self-send, and GTK-thread lookups. None comes from the architecture. Sharpr's architecture (GTK main thread, worker threads, channels, generation counters, SQLite) is what a V2 would choose again.
- **Hidden costs a V2 adds:**
  - a parity gap while the user keeps using V1
  - two apps that could write the same data
  - about 130 tests to rebuild
  - packaging and identity work done again
  - an agent-driven rewrite that tends to grow in scope

**What this meant in practice:**
- Delete dead code (Phase 1).
- Add schema versioning (Phase 1).
- Move each area out of `window.rs` into `ui/window/` controllers when a phase changes it.
- Retiring tags (Phase 5) removes a whole UI layer instead of rewriting it.
- Do not run a separate refactor phase or feature freeze.
- Target: no new feature logic in `setup()`, and by Phase 10 no function longer than about 500 lines in the areas phases touched.

## October 2026: Phase 0 complete

Phase 0 finished on October 12.
- **Checkpoint:** Sol committed the October 12 work in verified units. The unfinished visual-search trial went to `visual-search-trial-wip`, and the full snapshot to `preserve/october-12-wip`.
- **Backup:** Sharpr was closed and the data backed up and verified, to `~/.local/share/sharpr.backup-20261012-221640/`. The backup exposed real tag pruning; no bucket lost a member.
- **Deployment:** the launcher moved to per-commit release installs under `~/.local/opt/sharpr/` (first install `5832010`).
- **Acceptance:** the user tested the build ("everything works and feels fast"), and a release baseline was recorded. Startup took 498 ms, a 2,216-image folder opened in 116–162 ms, and memory peaked at 2.3 GB.
- **Branches:** `main` was fast-forwarded to `viewer-reset`. Six merged legacy branches, `docs-realignment`, and `viewer-base` were deleted along with their worktrees.
- **Findings carried into Phase 2:** the aspect popover's click-away, the idle gear, the overlap between the "…" and right-click menus, the 2.3 s pool wait, and thumbnail memory.

## October 12–13: Phases 1 and 2

The detailed per-item log lived in `CURRENT_TASKS.md` until October 13; the commits hold the rest.

- **Phase 1, data safety:**
  - Tags of missing or trashed files are kept and hidden, never deleted (81 paths had lost tags in real use on October 12).
  - Rename and Move can no longer overwrite a file.
  - Bucket edits keep parent and sibling membership (`src/buckets.rs`).
  - Thumbnail workers can no longer deadlock on their own queue; a stress test reproduces the old freeze.
  - Both databases carry `user_version` 1, and an older build refuses newer data without touching it.
  - 1,304 lines of compiled-out pipeline code were deleted.
  - Delete Tag confirms first; bucket names that differ only by case are rejected; single-key shortcuts are ignored while typing; trash failures are reported.
- **Phase 2, finding:**
  - A main-loop stall probe and `tools/bench-summary.py`.
  - Typed filter chips with suggestions; `below 4k` replaces the quality views.
  - Ctrl+B adds the selection to a bucket.
  - A backed-up, confirm-first cleanup of old automatic tags. A preview on the live data showed 7,346 rows to remove and 372 manual rows kept; it has not been run yet.
  - Main-thread work removed:
    - per-row tag queries
    - per-navigation duplicate grouping
    - synchronous bucket opening
    - linear virtual-view lookups
    - per-keystroke library walks
  - The 2.3 s folder-open wait is gone: hash writes are batched and folder scans run on their own thread.
  - Thumbnail memory was analysed but left as a decision for the user.
  - Item 10, one dimension source, was deferred for a correctness reason.
- **User decisions D20 and D21 (October 13):**
  - The Tags page and page switcher were removed.
  - Image actions moved to the right-click menu, which Shift+F10 also opens.
  - D18 was implemented: a quiet corner chip, plus an Info panel opened with Ctrl+I.
- **Phase 3 tooling:** blind judging sheet, scorer, parity, and provenance.
- **Deployment:** release build `66f3d94` was installed on October 13 for the user's acceptance test.
- **Independent audit:** a Codex `gpt-6.1-sol` (high effort) audit was attempted twice. The first run was stopped by low system memory; the second hit "model at capacity" after running the 157-test suite (all passed). It flagged only that `CURRENT_TASKS.md` contradicted itself about what was deployed, which was corrected.

## October 15: Phase 8 Compare accepted

Compare serves two or more selected images through Side by Side, Split and Flip, per-side thumbnail pickers, linked zoom/pan and reversible choices. Done returns with survivors selected; no files change. Find Copies uses the same view and returns dismissed candidates as checked extras, without touching the browsing selection or trashing until confirmation. Earlier focus and type-to-search faults were fixed. D28 (`c5699d7`) added contextual headers and Left/Right winner choices with matching Keep buttons and Ctrl+Z.

The `ef91d32` manual test covered the original controls and action guards. In the October 15 isolated trial of `fde5a52`, the user also accepted the new choices/Undo, modes, zoom/pan, survivor selection and search/chip restoration, closing the remaining feel check. Unit/GTK coverage includes five images to one, shared zoom geometry and original-file preservation. The final checks passed 211 regular tests and all 14 GTK tests. Committed on `viewer-reset`; the current interface is not deployed or merged into `main`. Candidate thumbnails and other Phase 9 proposals remain separate.

## October 15: Phases 4–7 and 9 accepted, merged into `main`

After testing the installed builds `679bbe1` and `2b5f070`, the user accepted:
- **Phase 4:** fingerprints and bucket membership.
- **Phase 5:** visual search and tag retirement. The manual browsing-during-indexing checks stand in for a measured comparison, and file-name matches stay first.
- **Phase 6:** WebP export and crop.
- **Phase 7:** Find Copies, which found three real copies the user had missed.
- **Phase 9:** the interface review, D26–D33.

Follow-ups went to the Backlog in `ROADMAP.md`: re-linking a moved bucket member before its new folder is opened, Find Copies tuning, and the Ctrl+Shift+S clash. Final checks: `./check.sh` (217 tests) and all 18 GTK workflows, run off screen. `main` was fast-forwarded to `viewer-reset` with the user's approval; nothing was pushed.

## October 15: 0.5.0 released

Phase 10 shipped Sharpr 0.5.0 (tag `v0.5.0`).
- **Choices (D34):** `Cargo.toml` is the one version source. "Open with Sharpr" was removed. The Flatpak bundles a Vulkan `llama-server` beside the processor build and may write the home folder.
- **Cleanup:** dead code (`FocusedImageSet`) and the unused rexiv2/gexiv2 dependency were removed.
- **Flatpak:** builds from `git archive` of HEAD. `build-flatpak.sh` bounds its memory, after an uncapped build crashed the computer: Flatpak escapes systemd memory caps.
- **Manual pass:** the user's pass found one viewer bug (fullscreen fit for images smaller than the screen), fixed with a GTK regression test.
- **Performance:** startup and memory improved on the Phase 0 baseline; big-folder opens stayed in about the same range.

Next: edit buckets (D35).

## October 16: edit buckets accepted, pushed

Edit buckets (D35) shipped after 0.5.0. Crop Copy, WebP export and Duplicate put each original and its copy in Edits › Cropped, Exported or Duplicated, so a copy can be compared with its original wherever it was saved. They are on by default, with a Preferences switch. The user accepted the feature, and `main`, `viewer-reset` and the `v0.5.0` tag were pushed to GitHub for the first time since the realignment.


## Accepted refinements through `bed0278`

October 17–19 accepted work was merged before `codex/audit-0.5.0-2`:
source-format crops (D37), movable guide and zoomable crop (D38–D39), the
Rename sheet (D40), background file actions and immediate results, thumbnail
and folder generations, bounded Compare decoding, broad-root scans, multiple
roots (D41), filesystem watches, bucket re-linking, and bucket focus fixes.
The old tag-writing legacy conversion was retired and missing-member cleanup
was added (D42). The roadmap batch retired perceptual hashing, unified sorts
and worker loops, refreshed Overview counts, stabilized navigation checks,
selected the Flatpak host trash, extracted three setup blocks, and added
Preferences root switches and sorted good search matches. The latest accepted
native candidate was `ba0ff78`; acceptance was recorded at `bed0278`.
Previous detailed task checkpoints remain in the history of `CURRENT_TASKS.md`
through `bed0278`; `ROADMAP.md` retains the Work Order and product decisions.

## November 25: real detail and Replace with upgrade

Work Order items 39 (D48) and 40 (D49) were accepted, merged, pushed and deployed natively, followed the same day by a review-fix round (`1e92746`..`e1aa973`, acceptance recorded at `ceee664`).
- **Real detail (D48):** a deterministic estimate of how much detail an image really holds, shown as a resolution in Info, with an `upscaled` filter word and a sort. Proven first by a standalone gate: 5% of camera originals flagged (2/40), 96% of synthetic fakes flagged (692/720), 95% within one ladder step. It is measured in the background and yields to visible thumbnails; the desktop trial measured 359 images in 231 s while browsing.
- **Replace with upgrade (D49):** pair external upgrades with their originals through the stored vectors, review each pair in a Compare replace mode, and swap on confirmation with Undo; buckets follow the file, and Wallslæd favourites follow through its new `Relink` call.
- **Left open:** four glycin-sandbox AVIF/HEIC encode tests fail on this machine (on `main` too), and `cargo deny` reports RUSTSEC-2026-0459 for the bundled SQLite; both are in the Backlog.

## December 7: roadmap tidy and the Workbench planning session

Phases 0–10 and Work Order items 1–40 were removed from `ROADMAP.md` after their summaries here; the finished D35 (edit buckets), D36/D38 (16:9 guide) and D37 (source-format crops) sections went with them. The Work Order now describes the T3 Code workflow (a lead agent delegating across Claude, Codex and Gemini). Planning began for the next evolution, Workbenches and a zoomable sorting canvas, with research from Gemini 4 Neon and GPT-6.2 Sol.

## December 8: Workbenches and GTK4 Table Mode sorting canvas (items 41–50, D50–D57)

Work Order items 41–50 were accepted by the user, merged into `main`, and deployed natively (`15f0ea1`):
- **Foundations & spikes (items 41–45):** remote builds and verification on `gigabyte` (`tools/gigabyte.sh`), paired D56 performance baselines (`tools/baseline.py`), green `./check.sh` (rusqlite 0.43 / SQLite 3.54.1, serde_json 1.0.157, Rust 1.100.1 pin, HEIC encoder outside glycin sandbox), seam plan, and GTK4 vs Rune canvas spikes on AMD Radeon 780M Vulkan (**GTK4 locked in** by the user; Rune failed both RSS gates and manual desktop launch).
- **Workbenches & Send Home (items 46–47):** exclusive `sharpr.lock`, additive schema v3 migration with verified `VACUUM INTO` backup, `Work/` folder discovery and sidebar, Send to Work (`Ctrl+Shift+W`) with Undo, D57 Edits-bucket exclusion inside `Work/`, Send Home (`Ctrl+Shift+P`) with editable `<stem>-<suffix>`, D57 second-winner "Keep both", bucket transfer, Wallslæd `Relink`, D49 Replace link carry-over, `Work: <name> (N) ↗` readout link and reopen (`Ctrl+Shift+O`), and full Undo.
- **Live reconciliation & search (item 48):** live in-place edit refresh, subfolder watching, partial-download settling, outside-moved winner / same-folder near-duplicate notice banner, and D55/D57 search (`In Work/…` cues, `rejected/` sorted last, `-work` filter chip).
- **Table Mode canvas & Workbench board (items 49–50):** custom GTK4 `TableCanvas` (`Alt+T`), minimap (`M`), Tidy/snapping, named layout Undo/Redo, Compare return target keeping side panels hidden, full-resolution Peek (`Space`, `0`/`1`/`2`/`4`), Workbench SQLite layout persistence, `ORIG` cues, folded `rejected/` piles, first-open similarity grouping, Auto-Group, offline suggested labels, Save Pile as Bucket, and Arrived tray wired to `root_watch`.
- **Verification:** `./check.sh` (**448/448** tests), full off-screen GTK suite (**52/52** tests), 500-image AMD Radeon 780M Vulkan canvas gate (**5/6 gates** passing: 0 dropped frames, 0 stalls, 1.19 / 1.78 / 5.53 ms frame work, 0.53 ms snapshot median, 33.65 / 49.80 ms LOD, 5/5 Peek including 120 MP JPEG, +203.7 MiB peak board RSS), and paired D56 `warm-idle` baseline parity (with primary-key range scan on `Work/` fingerprints for search cues).

## December 8: UI & Usability Design Pass (D58, Work Order item 36 complete)

Accepted by the user, merged into `main`, and deployed natively (`56e5844`):
- **D58 instrument standard & canon:** Dropped GNOME HIG and Libadwaita UI convention adherence across `AGENTS.md`, `design.md`, `ui-gtk.md`, `product.md`, `architecture.md`, and `workbenches.md`; formalized dark-only enforcement (completing Work Order item 36) and Sharpr's bespoke darkroom-instrument components.
- **Phase 1 — Action targeting, scope-aware menus & safety (`3ff759e`):** Single-source `classify_work_path`, `resolve_targets`, `browse_live`, and `board_identity`; eliminated context-menu leaks (no `Send Home…` or `Replace Originals…` on everyday menus outside Work; `Send Home…` promoted inside named Workbenches with `Use the original's name` + rollback/Undo; D49 moved to enabled Folder and non-empty Bucket sidebar rows); closed mode bypasses, bucket-removal membership leaks, Workbench-search persistence races, Replace preview/stamp bugs, and disabled-path write gaps.
- **Phase 2 — Prominent Table entry, Selection Strip & unified mode bars (`cb1d828`):** Neutral `Table Alt+T` center button on the filmstrip bar, `≡ → View` section, Workbench-row `▦` buttons, 26 px Filmstrip-Foot Selection Strip (`N · Compare · Table · Esc`), streamlined `TABLE` mode bar (`Make Pile`, `Arrange ▾`, contextual `Pile ▾`, truthful `saved`/`saving…`/`session` badge, `Done Esc` last, 1 px accent mode hairline), and unified Compare/Replace/Crop bars & keyboard fixes.
- **Phase 3 — Table craft, Peek HUD & Arrived tray (`bfdb4ad`):** Top-right `Arrived` tray (disjoint from Map) with `Place All` / `Place as Pile` (single undo checkpoint) and arrived-row Peek, accessible Peek HUD with `Tab` unlocked, explicit `MenuHit` empty-canvas/card/pile menus, card-only `Delete`, card-vs-pile `Ctrl+B`, drawn pile `⋯`, `Shift+Arrow` selection & keyboard pile navigation, and high-contrast canvas palette.
- **Phase 4 — Keys Sheet, User Guide & Receipt Line (`3fdbd93`):** Plain-GTK4 in-window `SheetHost`, single `ui/keys.rs` shortcut registry (85 shortcuts, Linux keycaps, automated drift test), mode-aware searchable `KeysSheet` retiring `AdwShortcutsDialog`, wrapping User Guide tables + rewritten `manual.md`, and bespoke monospace `ReceiptLine` retiring all Libadwaita toasts (up to 2 keyed actions `Open Ctrl+⇧O` + `Undo Ctrl+Z`, live Browse `Ctrl+Z`, Export disconnect cleanup, and `Find Copies` trash Undo).
- **Phase 5 — Darkroom sheets, empty states & visual polish (`56e5844`):** Moved Send to Work / Send Home / subfolder / picker into `SheetHost`, replaced filmstrip `AdwStatusPage` with scoped monospace `EmptyState` (loading/empty/error/no-index), added scope-aware search placeholder, unified sidebar headings + filled workbench glyph + filled paths on all custom SVGs, refined readout link (`↗ Work/<name> · N images` + `Ctrl+⇧O`), enforced dark-only with square 4 px window controls, consolidated CSS tokens, and fixed focus/Escape restoration.
- **Verification:** `cargo build --locked`, `./check.sh` (**458/458** tests), full off-screen GTK4 suite (**64/64** tests), and 18 dark + high-contrast screenshots at 1024×600 and 1920×1080.

## December 11: performance PRs 1–4

Accepted, merged and deployed (`ef48a81`..`a7ef813`). The reference study is on `perf/neon-exploration`.

- **Filmstrip:** thumbnails on screen after a scroll jump come first (the old fixed 220 px row estimate prioritised the wrong rows), no blank bottom rows, a bounded thumbnail window and a 512 MB decode budget.
- **Folders and settings:** debounced settings saves, SQLite writes only for differences, linear folder opening, file monitors added while idle.
- **Viewer:** four-way parallel prefetch with cancellation, always through sandboxed glycin.
- **Search, real detail and export:** model warm-up, cached vectors, parallel ranking, measuring and export.
- **Measured on petabyte**, `18cb3e1` against `c195b5f`: peak memory 3,117 → 711 MB warm and 3,921 → 1,526 MB cold; cold scroll p95 26,023 → 358 ms; opening a large folder 292 → 63 ms; stepping p95 633 → 53 ms (wallpapers) and 537 → 87 ms (mixed); first visual search 2,908 → 1,406 ms.

The December 7 baseline these replaced is in `CURRENT_TASKS.md` before December 13 (`git show 33a9a24:CURRENT_TASKS.md`).

## December 11: local curation features and the ComfyUI bridge (D59–D63)

Accepted, merged and deployed (`da5b1f6`..`7b57bcf`), with no new crates. The design is `ai-features-rfc-2026-12-11.md` in this folder.

- **ComfyUI Workbench bridge (D59):** opt-in, local network only, API-format presets, progress on the receipt line, results in the Workbench; Mask Mode with full-resolution crops stitched back so that pixels outside the mask are untouched.
- **Curation:** Distinct First (D60), similar to several images or a bucket and Least Alike (D61), subject-aware 16:9 placement (D62), `bordered` and Brightness (D63).

## December 13: performance review fixes

Accepted and merged (`72ef89a`, `0246f8a`). A GPT-6.3 Astra review of PRs 1–4 gave six findings, all fixed: export and viewer memory bounded by bytes, no overlapping reconciles, stale monitors removed, and prefetch and replaced-file races closed. `./check.sh` 476/476, GTK suite 64/64, and five paired warm runs on gigabyte within every limit. `tools/gigabyte-baseline.sh` now runs benchmarks on gigabyte.

## December 13: Libadwaita removal (D46, D58, Work Order item 37)

Accepted by the user, merged into `main`, and deployed natively (`a5c79c3`..`72c3889`).
- **Complete toolkit purge:** Zero `libadwaita` references across `sharpr/src`, `sharpr/data`, `Cargo.toml`, `Cargo.lock`, `packaging/cargo-sources.json`, `cargo tree`, and `ldd` (`115 → 114` shared libraries). Upgraded `gtk4` feature to `v4_20` for native `gtk_interface_color_scheme` / `gtk_interface_contrast` dark and high-contrast handling.
- **Pure-GTK4 components & visual consolidation:** Self-contained darkroom stylesheet (`style.css` trimmed `827 → 555` lines, zero `--adw-*` vars), custom collapsible `SplitView` (`ui/split_view.rs`), stacked `SheetHost` with Tab/Shift+Tab trapping and Space/Enter activation (`ui/sheet_host.rs`), unified sheet builders (`ui/sheets.rs`), pure-CSS bucket color swatches, arrow-free popovers across all menus/pickers, and all dialogs/alerts (Preferences, Export, Rename, Copies, Library Overview, Help, User Guide, About, Buckets, Replace, Tag offers, Work forms) unified in `SheetHost`.
- **Review & verification:** Read-only GPT-6.3 Astra Medium review produced 7 findings (keyboard activation of Switches/Expander, Find Copies reference cycle & polling timer, SplitView cycle, collapsed-sidebar Escape order, swatch ref cycle, high-contrast checked toggle keycap, keyboard test coverage) — all fixed in `72c3889`. `./check.sh` 477/477, GTK suite 66/66, 72 before/after screenshots verified at 1024×600 and 1920×1080 in dark and high-contrast modes. Paired 5-rep gigabyte benchmarks: `startup_exec_to_folder_ms` 347 → 275 ms (-20.7%) warm / 349 → 293 ms (-16.0%) cold; idle startup `VmRSS` 132.7 → 121.7 MiB (-11.0 MiB); `cold-idle` `peak_rss_mb` 1446 → 1415 MB.

## December 14: Desktop refinement (D64, Work Order item 52)

Accepted by the user, merged into `main`, pushed, and deployed natively (`f5ff1fa`..`a07801e`):
- **Browse selection & marquee (`a8eb7fa`, `f5e69b8`, `78df269`, `a07801e`):** Adopted `GtkMultiSelection` as the sole live membership model with an independent leading preview cursor, truthful explicit-1 / explicit-0 targeting, full keyboard navigation (`Shift` reversal, `Ctrl+Arrow` focus, `Ctrl+Space` toggle, `Ctrl+A`), gutter/empty-space marquee selection gated off during thumbnail card drags, drag-preserving click arbitration, and deduplicated `Table` header entry.
- **In-place bucket sidebar (`6852eab`, `3248e73`):** Updated bucket rows in place instead of rebuilding the tree and removed quadratic ancestor scans. At 1,000 buckets on gigabyte: first fill `1717 → 171 ms`, unchanged `1692 → 0.65 ms`, count update `1893 → 0.72 ms`, sidebar RSS `265 → 102 MiB`.
- **Responsive shell & focus polish (`c289b47`, `1e3b023`, `a07801e`):** Docked the resizable Library sidebar wherever its chosen width fits beside filmstrip and viewer, preserved manual hiding across resizes and modes, contained overlay focus, followed desktop window-button order, improved filled-button/high-contrast legibility, and scoped keyboard focus outlines strictly to interactive controls.
- **Breadcrumbs, finder & history (`d76eedc`, `41303bd`):** Added always-visible clickable Browse breadcrumbs (folders, Buckets, Workbenches), Back/Forward place history (up to 50 places restoring image, marks, scroll, sort, and search), and the `Ctrl+L` keyboard destination finder.
- **Managed file transfers (`740f622`, `693fc86`, `7ed6350`):** Preserved `Ctrl+C` for image pixels, added `Ctrl+Alt+C` Copy Files, in-app `Ctrl+X` Cut, and `Ctrl+V` Paste across folders, Buckets, and Workbenches, plus RFC-escaped `text/uri-list` + `GdkFileList` drag-and-drop (copy-only to external peers, library-only incoming, original bytes and unique filenames preserved).
- **Review & verification (`c3a1ae2`, `a07801e`):** Read-only Opus review produced 3 defects + 1 existing neighbor-fallback bug — all fixed (path-backed `focus_path`, symlink-safe library roots, immediate Cut cancellation on pixel copy, neighbor fallback on viewed-row removal). Verified on gigabyte: `./check.sh` 494/494 unit tests, 80+1 off-screen GTK tests, Wayland clipboard/drag interop with Nautilus, and 5-rep paired release baseline (`warm-idle` + `cold-idle`, all 57 metrics `ok`, cold-idle `peak_rss_mb` `1536 → 1423 MiB`). Temporary `AUDIT.md` removed on merge.

## December 15: Edit Bench (D65, Work Order item 53)

Accepted by the user, merged into `main`, and deployed natively (`83d62f8`..`58acfda`):
- **Design:** grilled out with Gemini 4 Neon on December 14 (decision D65 in `docs/reference/product.md`). Neon wrote PRs A1–A3 (`edit_lineage` schema, unified Edit Bench sidebar with subfolder chips and version groups, Crop/ComfyUI/Duplicate routed to the bench with Undo, Edits buckets retired) and part of A4; Claude Opus 5.5 finished A4 and B1–B2 after Neon ran out of quota.
- **A4 (`a4f0be9`):** the Export sheet always opens on the Edit Bench with a one-click **Folder only**; Crop, Duplicate, Export and ComfyUI share one completion (`ui/window/bench_edit.rs`) that follows the edit to the bench, offers Undo, and returns the user on Undo; failures roll back. Named Workbenches from before D65 keep working and open from their chips; loose Work photos stay ordinary images; originals on another drive stay in place. Fixed a `RefCell` panic on every crop to the bench.
- **B1–B2:** one Edit group on the image menus (Crop Copy, Export, Duplicate, ComfyUI Preset); "Open on <bench> ↗"; Edit Bench wording in empty states, search, Table and the Keys sheet; Replace Originals kept for upgrades made outside Sharpr.
- **Review & verification (`58acfda`):** read-only Opus review (Codex was out of usage) found no way to modify or lose an original and 5 gaps, all fixed: images that cannot move are edited in place, stuck originals after a failed rollback are reported and followed, Undo returns the user when nothing moved, stage folders cannot be `originals` or a named Workbench, set-based chip filtering. One small open note: Return Original matches drafts by `root_original_path` only, so a reused `originals/` name after a manual trash restore can group an old draft (trash-recoverable). Verified on gigabyte: `./check.sh` 505/505, GTK suite 84/84 (`crop_and_export_choices…` stays intermittently flaky, as since November 25). Paired 5-rep baseline against `2d042c3`: 113/114 metrics `ok`; warm-idle `peak_rss_with_children_mb` 1611 → 2449 exceeded its limit from the visual-search helper's bimodal model load (main's own cold runs range 1926–2977), while Sharpr's own warm `peak_rss_mb` fell 746 → 679 MB.

## December 17: Kandinsky ImageSR 2.0 upscaler

Accepted by the user and merged into `main` (`8326e49`..`6d65c35`):
- **Server (gigabyte ComfyUI):** ComfyUI-KSR-Unofficial `d4d6038`, chosen over the official node pack because that pack would upgrade transformers, diffusers and safetensors in the venv that SeedVR2 and Remove Logo share. Weights were merged and verified from the official revision `7d5b5ed7`, whose transformer is byte-identical to later releases, and sit on the NVMe (cold start 37 s instead of 112 s from the HDD). bf16 was kept over fp8, which saved only 1 GB and changed the output. The broken `big-lama.pt` from December 11 was replaced, so Remove Logo runs for the first time.
- **Preset (`tools/comfy-workflows/`):** the Kandinsky graph meets SeedVR2's 4K box rule for any input, including the 3840 cap on strips beyond 240:1. It chooses ×2 or ×4, resizes with Lanczos, and a lazy Switch runs only the chosen factor. All three presets are now versioned. Sharpr needed no per-backend code.
- **Sharpr:** `/prompt` rejections name the missing model or node. A live end-to-end test runs every preset through the bridge, and a live GTK test runs both upscalers from the window onto the Edit Bench.
- **Verification:** `tools/comfy-upscale-harness.py` passed 12/12 across four sizes. Kandinsky took 18–30 s warm at 11.9 GB peak; SeedVR2 took 20–33 s at 8.4–10.7 GB. Mixed back-to-back runs caused no OOM. `./check.sh` is clean. A read-only Gemini 4 Neon review found 7 issues and 6 were fixed; the harness ROI finding did not reproduce.

## December 18: Edit Workspaces (D66, item 54), Add as Edit of… (D67), Crop Presets (D68), and Edit Redesign Step 1 (D69)

- **Edit Workspaces (D66, Work Order item 54, `0e77ed2`..`9629e03`):** one workspace per original under `~/Pictures/Sharpr Edits/`, flat in-workspace menus, cover-grid Edit Bench overview, 7 Astra review findings fixed, 114/114 baseline metrics ok. Superseded by the virtual-bench Edit Redesign (D69/D70).
- **Add as Edit of… (D67) and Crop Presets & Crop for Phone (D68, `1d13b7c`..`7aee393`):** external-edit linking, multi-cover Table sessions, `16:9 | Phone | Free | More ▾` aspect presets, `X` orientation turn, and Galaxy S25 `Crop for Phone…` (`Ctrl+Alt+G`).
- **Edit Redesign Step 1 (D69, `e52de57`..`499370f`):** in-place Edit mode (`Ctrl+E`) with Shape tools (crop, turn, flip, straighten), atomic in-place Save for PNG and JPEG keeping untouched originals in `Pictures/Sharpr Originals`, `Restore original`, `Undo` receipt, `Save phone copy` / `Save copy…`, and startup **Put back** for untouched parked originals. Pre-build adversarial reviews by Astra and Neon; post-build Astra review (12 findings) all fixed with tests. `./check.sh` 557/557, 5/5 Edit/crop GTK tests, 15/15 vault tests on btrfs, 114/114 gigabyte baseline metrics ok.

## December 18: edit redesign (D69, D70, Work Order items 55–58)

- Accepted in two parts on the same day. Step one: Edit mode saves a picture in place and keeps its original in `Pictures/Sharpr Originals`. Steps two to five: a version row, WebP in place, AI presets and other programs in Edit; a batch upscale queue with Review; virtual benches and saved searches; light, colour and sharpening on a two-week trial.
- It retired buckets on screen, nested buckets, the Edit Bench on disk, workspaces, Send Home, Crop Copy and mask mode: about 24,000 lines out, 10,000 in. Their tables and folders stay.
- Moving originals to edit them had caused most of the confusing commands. Pictures never move now.
- The planned second-model review of steps two to five did not happen (T3 refused to delegate); the lead's own review found three small faults, fixed before acceptance.
