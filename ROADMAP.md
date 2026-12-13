# Sharpr Roadmap

This is the only roadmap. `CURRENT_TASKS.md` tracks the active work. When a milestone finishes, summarize it in `docs/archive/history.md` and delete it from this file. Phases 0–10 and Work Order items 1–50 are finished or set aside (item 21 is in the Backlog, item 24 under Considered, Not Planned), except open item 37; their summaries are in `docs/archive/history.md` and their full text is in git history.

## Direction

The product vision, firm requirements, workflows, UX principles, non-goals, and decision log are in `docs/reference/product.md`. In brief: Sharpr is a fast, offline app for finding, curating, and preparing wallpaper-grade images.

- **Keep:** the filmstrip, viewer, folders, and buckets.
- **Find:** visual search plus typed filters (tags were retired in Phase 5).
- **Prepare:** crop and batch export, PNG by default with WebP and Original choices (D47); real detail (D48) and Replace with upgrade (D49).
- **Curate & iterate:** Workbenches (`Work/`), Send to Work / Send Home, live reconciliation, and the GTK4 Table Mode sorting canvas (D50–D57, accepted December 8, 2026; reference in `docs/reference/workbenches.md`).
- **Hand off:** heavy image work stays in external tools.
- **Next:** check that the D58 design pass kept D56 performance (item 51), then leaving Libadwaita piece by piece (item 37), and optional backlog items below.

## Architecture Decision: Continue, Refactor Where Touched, No V2

**Decided:** October 2026 (evidence and options in `docs/archive/history.md`). Sharpr is refactored where work touches it: areas move out of `window.rs` into `ui/window/` controllers, no new feature logic goes into `setup()`, and there is no separate refactor phase, feature freeze or rewrite.

**Revisit triggers:** a fix requires replacing the thumbnail scheduler or `LibraryManager` wholesale, or GTK/Libadwaita changes force a broad UI rewrite anyway.

## Work Order

Agents work in T3 Code. The lead agent (the session the user talks to) owns each item end to end and may delegate research, design, review and implementation to Claude, Codex (GPT) or Gemini models; it combines and verifies their results and hands the user one decision. Each item runs on its own branch (or delegated worktree); a different provider reviews significant diffs; nothing merges, pushes or deploys without the user's acceptance (AGENTS.md).

A brief states **Goal** (what must work), **Done when** (the evidence that ends the task) and **Guardrails** (what must not be damaged, plus what the agent cannot find out itself). Numbers are ids; the row order is the work order. Update this table when an item finishes or the order changes.

**Standing rule (user, December 7, 2026):** no change may degrade Sharpr's current performance or abilities, and large features are proven by research and a prototype before a complicated implementation.

| # | Task |
| --- | --- |
| 51 | Check that the D58 design pass kept D56 performance: paired baseline run, before D58 against after |
| 37 | Finish leaving Libadwaita, piece by piece (D46, D58). Shipped in D58: item 36 (dark only), toasts (`ReceiptLine`), `AdwShortcutsDialog` (`KeysSheet`), filmstrip `AdwStatusPage` (`EmptyState`) and Work modal sheets (`SheetHost`). Still on Libadwaita (December 8): Preferences, Export/Rename and collection dialogs, Find Copies, Library Overview, Help window, About dialog, confirmation alerts (`AlertDialog`), two remaining `StatusPage`s, split views/breakpoints (`OverlaySplitView`), the StyleManager high-contrast hook, and the `adw::Application` itself, which most off-screen GTK tests also start |

## Item Briefs

Open items only.

**51. D56 performance check of D58.** D58 was verified with tests and screenshots only.
- **Goal:** know whether the D58 design pass slowed Sharpr down.
- **Done when:** a paired `tools/baseline.py` run (`--binary before=… --binary after=…`), release builds of `e4f0e0b` (before D58) and `56e5844` (D58 merged), all four variants, is checked against the limits its own `before` runs set, and the result is recorded there. A lone failing metric is rerun once before it counts; a confirmed regression becomes its own fix item.
- **Guardrails:** measurement only, no code changes. Run on gigabyte with `tools/gigabyte-baseline.sh`; its numbers cannot be compared with the petabyte ones in `CURRENT_TASKS.md` → Baseline.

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
- Split `SharprWindow::setup` (about 1,355 lines) and `filmstrip::build_ui` (about 550) into readable pieces with no change in behaviour (formerly Work Order item 21; moved to the Backlog by the user, December 8). Do it where work already touches that code: one extraction per commit with the GTK suite green after each, and leave the factory and scheduling paths alone. Agree the filmstrip part with the user first.

### Considered, Not Planned

Ideas weighed and set aside, with the reason, so they aren't proposed again without new facts.

- **Tuning Find Copies** (Work Order item 12, October 19). Dropped by the user: it works well enough, and tuning needs hand-picked missed and false examples.
- **Non-UTF-8 file names** (Work Order item 24). Dropped by the user, December 8: low value, and it would need an additive byte column beside every text path column.

- **Running the embedding model on another machine** (a LAN server or an internet API, October 14). It would break the offline invariant and would need a decision-log entry. Images would leave the machine, and a remote model can't prove which files it runs, so mismatched vectors could mix into the index. GPU indexing on the laptop covered the speed need. If it ever comes back: LAN only, opt-in, and checked against a reference image.
- **Shorter vectors** (256 of the 768 numbers, Matryoshka truncation). The whole index is about 18 MB, too small for the saving to be worth the lost accuracy.
- **Indexing file and folder names together with each image** (interleaved input). It would change the vectors the user judged in Phase 3, and most file names say nothing about the picture. Separate file-name matching covers it.

## Out Of Scope

See the non-goals in `docs/reference/product.md` and the removed features in `AGENTS.md`. Neither list is reintroduced without the user's approval and a decision-log entry.
