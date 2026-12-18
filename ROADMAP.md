# Sharpr Roadmap

This is the only roadmap. `CURRENT_TASKS.md` tracks the active work. When a milestone finishes, summarize it in `docs/archive/history.md` and delete it from this file. Phases 0–10 and Work Order items 1–54 (including item 37, Libadwaita removal; item 52, Desktop refinement; item 53, Edit Bench; item 54, Edit Workspaces) are finished or set aside (items 21 and 24 are under Considered, Not Planned). Item 51 (the D58 performance check) was dropped on December 13: later work replaced the code it would have measured. Their summaries are in `docs/archive/history.md` and their full text is in git history.

## Direction

The product vision, firm requirements, workflows, UX principles, non-goals, and decision log are in `docs/reference/product.md`. In brief: Sharpr is a fast, offline app for finding, curating, and preparing wallpaper-grade images.

- **Keep:** the filmstrip, viewer, folders, and GTK4 Table Mode sorting canvas (with piles, zoom, and layouts).
- **Find:** visual search, typed filters, and (in Step 4) Saved Searches replacing subject-collection buckets (D70).
- **Edit & prepare:** in-place Edit mode (`Ctrl+E`, D69/D70) keeping untouched originals in `Pictures/Sharpr Originals` with Restore and Undo; PNG and JPEG in place now, WebP in Step 2, AVIF/JXL via `Save copy…`; batch export (`Ctrl+Shift+E`), real detail (D48), and Replace with upgrade (D49).
- **Curate & iterate:** purely virtual Benches (`Undecided` + named benches for manual sorting in Table mode, linking, editing, and comparing — never moving files physically on disk, D70), plus opt-in LAN ComfyUI upscaling/logo removal (D59) and Krita/GIMP round-trips.
- **Hand off:** heavy image work stays in external tools.
- **Next:** Edit Redesign Steps 2–5 (Work Order items 55–58). Optional ideas are in the Backlog.

## Architecture Decision: Continue, Refactor Where Touched, No V2

**Decided:** October 2026 (evidence and options in `docs/archive/history.md`). Sharpr is refactored where work touches it: areas move out of `window.rs` into `ui/window/` controllers, no new feature logic goes into `setup()`, and there is no separate refactor phase, feature freeze or rewrite.

**Revisit triggers:** a fix requires replacing the thumbnail scheduler or `LibraryManager` wholesale, or GTK4 changes force a broad UI rewrite anyway.

## Work Order

Agents work in T3 Code. The lead agent (the session the user talks to) owns each item end to end and may delegate research, design, review and implementation to Claude, Codex (GPT) or Gemini models; it combines and verifies their results and hands the user one decision. Each item runs on its own branch (or delegated worktree); a different provider reviews significant diffs; nothing merges, pushes or deploys without the user's acceptance (AGENTS.md).

A brief states **Goal** (what must work), **Done when** (the evidence that ends the task) and **Guardrails** (what must not be damaged, plus what the agent cannot find out itself). Numbers are ids; the row order is the work order. Update this table when an item finishes or the order changes.

**Standing rule (user, December 7, 2026):** no change may degrade Sharpr's current performance or abilities, and large features are proven by research and a prototype before a complicated implementation.

| # | Task |
| --- | --- |
| 55 | **Edit Redesign Step 2 — Versions, WebP in-place Save, AI & External Editors (D69, D70).** Add the version row in Edit mode; extend in-place Save to **WebP** (AVIF and JXL stay `Save copy…`); defer `llama-server` visual re-indexing and self-triggered `root_watch` rescans while Edit mode is open; integrate ComfyUI presets and logo painting directly into Edit mode (with a warning before cropping a baked upscale); add Krita/GIMP round-trips (`Overwrite/Export or drop here`), dropping external files onto the version row, and right-click **Link as version of…** (virtual link, no files moved); stop Edit from moving originals anywhere on disk. Plan: `docs/research/edit-redesign/report.html`. |
| 56 | **Edit Redesign Step 3 — Batch Upscale Queue & Fast Review (D69, D70).** Add a batch upscale queue, a Browse multi-selection bar (`Upscale N`, `Export N`, `Compare N`) for clearing backlogs like Needs Upscale, and a fast Review screen with a named review line (batch results stay in Review rather than flooding `Undecided`). |
| 57 | **Edit Redesign Step 4 — Virtual Benches & Saved Searches (D69, D70).** Replace subject buckets with **Saved Searches** in the sidebar; make **Benches** purely virtual collections (`Undecided` inbox + named benches for manual sorting in Table mode with remembered layouts, linking, editing, and comparing — never moving files on disk); keep Table drag-onto-card = **stack into a Pile**; `Delete` removes bench membership (with Undo) rather than trashing on disk; carry over existing buckets cleanly (flat list, stable IDs, explicit `undecided` flag); retire old Edit Bench moving/workspace commands (no extra migration UI for test-only parked originals). |
| 58 | **Edit Redesign Step 5 — Light, Colour & Sharpening (Trial, D69).** Add live-preview tone/colour/sharpening sliders with copy-settings across pictures on a two-week trial; remove if unused. |

## Backlog

Optional. Pick something up when work touches that area, or the user asks.

- **AVIF and HEIC sizes** (October 19): files whose folder has not been opened have no stored size, so resolution filters and the Library Overview miss them. The header reader (`metadata/exif.rs`) returns none for these formats.
- **One guide-and-crop tool** (user idea, October 17; D38): whether the 16:9 guide and Crop Copy become a single tool (crop itself now has aspect presets, portrait/landscape turning, and Crop for Phone under D68). Decide after more use.
- **glycin 4** (December 7): it allows the system call x265 needs, so HEIC could be written inside the sandbox again (remove `prepare::encoder_sandbox`), and it may retire some `deny.toml` ignores. It also changes the viewer's decoder, so it needs its own benchmark (D56).

### Considered, Not Planned

Ideas weighed and set aside, with the reason, so they aren't proposed again without new facts.

- **Tuning Find Copies** (Work Order item 12, October 19). Dropped by the user: it works well enough, and tuning needs hand-picked missed and false examples.
- **Non-UTF-8 file names** (Work Order item 24). Dropped by the user, December 8: low value, and it would need an additive byte column beside every text path column.

- **Work Strip** (a strip under the viewer showing the image's Workbench). Dropped December 13: the Table and the Workbench link in the readout cover it.
- **Learning the user's taste from Wallslæd.** Dropped December 13: Wallslæd records no view or skip history to learn from.
- **"Open in Sharpr" in Wallslæd's menu.** Dropped December 13: it would reopen D34 (Sharpr is library-only).
- **Replace with upgrade across drives** (D49). Dropped December 13: such pairs are skipped safely, and copy-then-trash would need its own safety design.
- **Splitting `SharprWindow::setup` and `filmstrip::build_ui`** (formerly item 21). Dropped December 13 as a task of its own; areas still move out when work touches them.
- **Running the embedding model on another machine** (a LAN server or an internet API, October 14). It would break the offline invariant and would need a decision-log entry. Images would leave the machine, and a remote model can't prove which files it runs, so mismatched vectors could mix into the index. GPU indexing on the laptop covered the speed need. If it ever comes back: LAN only, opt-in, and checked against a reference image.
- **Shorter vectors** (256 of the 768 numbers, Matryoshka truncation). The whole index is about 18 MB, too small for the saving to be worth the lost accuracy.
- **Indexing file and folder names together with each image** (interleaved input). It would change the vectors the user judged in Phase 3, and most file names say nothing about the picture. Separate file-name matching covers it.

## Out Of Scope

See the non-goals in `docs/reference/product.md` and the removed features in `AGENTS.md`. Neither list is reintroduced without the user's approval and a decision-log entry.
