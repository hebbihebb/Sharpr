# Sharpr Roadmap

This is the only roadmap. `CURRENT_TASKS.md` tracks the active work. When a milestone finishes, summarize it in `docs/archive/history.md` and delete it from this file. Phases 0–10 and Work Order items 1–50 (except open items 21, 24, 36, 37) are finished; their summaries are in `docs/archive/history.md` and their full text is in git history.

## Direction

The product vision, firm requirements, workflows, UX principles, non-goals, and decision log are in `docs/reference/product.md`. In brief: Sharpr is a fast, offline app for finding, curating, and preparing wallpaper-grade images.

- **Keep:** the filmstrip, viewer, folders, and buckets.
- **Find:** visual search plus typed filters (tags were retired in Phase 5).
- **Prepare:** crop and batch export, PNG by default with WebP and Original choices (D47); real detail (D48) and Replace with upgrade (D49).
- **Curate & iterate:** Workbenches (`Work/`), Send to Work / Send Home, live reconciliation, and the GTK4 Table Mode sorting canvas (D50–D57, accepted December 8, 2026; reference in `docs/reference/workbenches.md`).
- **Hand off:** heavy image work stays in external tools.
- **Next:** Dark-only (item 36), leaving Libadwaita piece by piece (item 37), and optional backlog items below.

## Architecture Decision: Continue, Refactor Where Touched, No V2

**Decided:** October 2026. Revisit only if one of the triggers below fires.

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

**What this means in practice:**
- Delete dead code (Phase 1).
- Add schema versioning (Phase 1).
- Move each area out of `window.rs` into `ui/window/` controllers when a phase changes it.
- Retiring tags (Phase 5) removes a whole UI layer instead of rewriting it.
- Do not run a separate refactor phase or feature freeze.
- Target: no new feature logic in `setup()`, and by Phase 10 no function longer than about 500 lines in the areas phases touched.

**Revisit triggers:** a fix requires replacing the thumbnail scheduler or `LibraryManager` wholesale, or GTK/Libadwaita changes force a broad UI rewrite anyway.

## Work Order

Agents work in T3 Code. The lead agent (the session the user talks to) owns each item end to end and may delegate research, design, review and implementation to Claude, Codex (GPT) or Gemini models; it combines and verifies their results and hands the user one decision. The model and effort column is a suggestion for whoever builds the item. Each item runs on its own branch (or delegated worktree); a different provider reviews significant diffs; nothing merges, pushes or deploys without the user's acceptance (AGENTS.md).

A brief states **Goal** (what must work), **Done when** (the evidence that ends the task) and **Guardrails** (what must not be damaged, plus what the agent cannot find out itself). Numbers are ids; the row order is the work order. Update this table when an item finishes or the order changes.

**Standing rule (user, December 7, 2026):** no change may degrade Sharpr's current performance or abilities, and large features are proven by research and a prototype before a complicated implementation.

| # | Task | Model, effort |
| --- | --- | --- |
| 21 | Split `SharprWindow::setup` and `filmstrip::build_ui`, piecemeal. Three extractions merged (`setup` about 2,050 → 1,465 lines); paused for a planning session with the user before any filmstrip work | Opus medium |
| 24 | Non-UTF-8 paths. **Skipped for now by the user, October 19, 2026** | Opus high |
| 36 | Dark only (D46): Sharpr always runs dark whatever the desktop's setting; light-mode-only CSS and code paths go, high contrast stays; the off-screen GTK screenshots drop their light captures | Sonnet low |
| 37 | Leave Libadwaita, piece by piece (D46): inventory what Libadwaita still provides (toasts with Undo, confirmation dialogs, split views and breakpoints, sheets and rows, the style manager, accent and high contrast) and propose, with the user, the order and the Sharpr component that replaces each; each replacement then becomes its own row. Toasts carry trash and move Undo, so their replacement keeps every Undo path working | Opus medium |

## Item Briefs

Open items only.

**21. Split `SharprWindow::setup` and `filmstrip::build_ui`, piecemeal.** Paused: the user wants a planning session first, since the next steps reach the filmstrip.
- **Goal:** the two long functions become readable pieces with no change in behaviour.
- **Done when:** one extraction per commit, the GTK suite green after each.
- **Guardrails:** do not touch the factory or scheduling paths. Commit a short plan first. After a few extractions, stop and ask the user whether to continue.

**24. Non-UTF-8 paths.**
- **Goal:** a file whose name is not valid UTF-8 is listed, opened, renamed and kept in a bucket.
- **Done when:** one such file survives each of those in a test.
- **Guardrails:** schema changes are additive, so add a byte column beside the text one. Low value: **ask the user before starting.**

## Backlog

Optional. Pick something up when work touches that area, or the user asks.

- AVIF and HEIC sizes (October 19): since item 34 their sizes are read through glycin, so the folder metadata pass stores them when their folder opens, as for other images. Check with the user that the resolution filters and the Library Overview count them once their folders have been opened.

- One guide-and-crop tool (user idea, October 17; D38): whether the 16:9 guide and Crop Copy become a single tool, perhaps with other ratios such as 21:9 or 4:3. Decide after the user has used D38's Crop Copy from the guide for a while.

- GTK test harness: `compare_narrows_five_images_to_one` once timed out waiting for the chosen candidate during a full off-screen suite run (October 19); it passed 5 of 5 alone and the suite passed on rerun. Make the wait deterministic if it recurs.

- Filmstrip row estimate (found December 7, item 41): `ESTIMATED_ROW_HEIGHT` is 220 px but rows are 190 px apart, so scrolled and partly visible rows miss the high-priority queue (`CURRENT_TASKS.md`, Baseline). A scheduler change: wrap or extend, with paired baselines.
- glycin 4 (December 7, found during item 43): `glycin` 4.x allows the system call that x265 needs, so upgrading would let HEIC be written inside the sandbox again (remove `prepare::encoder_sandbox`) and may retire some `deny.toml` ignores. It also changes the viewer's decoder, so it needs its own item with a baseline comparison (D56). The November 25 failures (the four AVIF/HEIC tests and RUSTSEC-2026-0459) are fixed by items 42 and 43.
- GTK test harness: `crop_and_export_choices_cover_menus_guide_fullscreen_and_keyboard` once compared the wrong crop's pixels during a full off-screen run (November 25, 2026); it passed alone. Make its choice of the new output file deterministic if it recurs.
- Work Strip (Workbench research, December 7): a docked strip under the viewer showing the selected image's Workbench while browsing elsewhere. Consider after the canvas is in use.
- Learning the user's taste from Wallslæd likes and "never show" choices (user, November 25). Wallslæd records no view or skip history today, so it would first have to.
- An "Open in Sharpr" item in Wallslæd's menu (user, November 25). It would reopen D34 (Sharpr is library-only).
- Replace with upgrade across drives (D49): today a pair on another filesystem is skipped; a copy-then-trash path would need its own safety design.

### Considered, Not Planned

Ideas weighed and set aside, with the reason, so they aren't proposed again without new facts.

- **Tuning Find Copies** (Work Order item 12, October 19). Dropped by the user: it works well enough, and tuning needs hand-picked missed and false examples.

- **Running the embedding model on another machine** (a LAN server or an internet API, October 14). It would break the offline invariant and would need a decision-log entry. Images would leave the machine, and a remote model can't prove which files it runs, so mismatched vectors could mix into the index. GPU indexing on the laptop covered the speed need. If it ever comes back: LAN only, opt-in, and checked against a reference image.
- **Shorter vectors** (256 of the 768 numbers, Matryoshka truncation). The whole index is about 18 MB, too small for the saving to be worth the lost accuracy.
- **Indexing file and folder names together with each image** (interleaved input). It would change the vectors the user judged in Phase 3, and most file names say nothing about the picture. Separate file-name matching covers it.

## Out Of Scope

See the non-goals in `docs/reference/product.md` and the removed features in `AGENTS.md`. Neither list is reintroduced without the user's approval and a decision-log entry.
