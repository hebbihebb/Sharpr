# Workbenches and the Sorting Canvas

Approved direction for Sharpr's next evolution (user, December 7, 2026; decisions D50–D56 in `product.md`). **Status: planned, nothing built yet.** This file says what will be built and why; `ROADMAP.md` holds the order (Work Order items 41–50). The research behind it is in `docs/research/workbenches/`: `concepts.md` and `canvas-design.md` (Gemini 4 Neon, interaction design), `systems-feasibility.md` and `plan-critique.md` (GPT-6.2 Sol), and `canvas-prototype.html`, the clickable prototype the user tried and accepted. Where those disagree with this file, this file wins.

## The problem

Sharpr finds and judges images well, but the middle of the wallpaper round trip is manual bookkeeping. The user sends one or several images out to external tools (installed or online upscalers, diffusion, ChatGPT and so on), ends up with a folder of images in many states of upscale and regeneration, and has no good way to **sort, group and select** among them. When the best one goes back to Wallpapers, the old original stays behind as a near-duplicate that is almost impossible to find again. The back-and-forth only gets used if the workspace genuinely helps.

## Concepts

- **Workbench:** any real folder under `~/Pictures/Work/`, whether Sharpr made it or the user did. It holds one image's work or many. Subfolders (`upscaled/`, `rejected/`, `chatgpt image/` …) are made on the fly, in Sharpr (`+ Subfolder`) or in the file manager, and Sharpr works with both. Nothing is scaffolded.
- **Send to Work** (`Ctrl+Shift+W`): moves the original into `~/Pictures/Work/<image-name>/originals/` (or into an existing Workbench) and remembers its origin folder. A move, not a copy, so no stray original is left behind.
- **Send Home** (`Ctrl+Shift+P`): moves the image the user is happiest with to the origin folder, named `<original stem>-<suffix>.<ext>` (suffix from its subfolder or tool hint, e.g. `Vestrahorn-upscaled.png`; editable). If the original is still in the origin folder it moves into `originals/`. Nothing is deleted. Buckets follow the new file, Wallslæd gets a `Relink`, and the whole move has Undo.
- **Link:** Sharpr's database remembers which Workbench and which original a sent-home image came from. The readout shows `Work: Vestrahorn (11) ↗`, and one key reopens the Workbench. Links live only in `library-index.sqlite`, never in file metadata. A missing Workbench quietly hides the link.
- **Table Mode** (`Alt+T`): a full-window, zoomable, pannable dark canvas (the sidebar and filmstrip step aside, as for Compare and Crop) for sorting a Workbench, or temporarily any folder, bucket, search result or selection.
- **Pile:** a visible framed group on the canvas. Piles belong to their board; a bucket is created only through an explicit **Save Pile as Bucket…**.

## Behaviour

**Canvas feel.** Pointer-anchored smooth zoom (5–400%), Fit and zoom-to-pile. `Ctrl`+drag pans from anywhere, over cards too; drag on empty space and middle-drag also pan; `Shift`+drag lassos; dragging a card moves it; dropping it on another card or pile makes or joins a pile (`G` groups a selection). `Space` peeks at full resolution, bounded and cancellable. Tidy, snapping, and Undo for every move. A minimap (`M`).

**Grouping.** A Workbench opened for the first time is grouped by similarity from the stored visual-search vectors, each pile led by its original and ordered by resolution, with `rejected/` folded. Piles may carry a **suggested label** from the embedding model (`~ Mountain dawn`), stored on the pile only; the user renames freely and unnamed piles are fine. **Every change the user makes is remembered and wins over regrouping.** **Auto-Group** clusters only loose cards and leaves the user's piles alone; **Explode** (`Shift+G`) dissolves the focused pile, or all piles, back into loose cards. Both undo.

**Seeing state.** Quiet card cues: `ORIG` (or `ORIG · In Work` for a retired original), resolution with the below-4K hint, real detail's `upscaled` (D48), and the subfolder on hover or zoom. Thumbnails sharpen as the zoom grows (160 → 512 → up to 1600 px, under a hard memory cap), so the board never shows blurry enlargements (the reason Survey was retired, D43); judging pixels stays with Peek and Compare.

**Flow.** From a pile or a selection: Compare (`Ctrl+Shift+C`) and back to the same board state; Crop, Rename, Trash with Undo, Show Similar, Send Home. Files arriving from outside land in an **Arrived** tray; files deleted outside leave quietly.

**Outside moves.** If the user moves a winner out of `Work/` with a file manager and leaves its original beside it, Sharpr flags the same-folder near-duplicate and offers **Move original to Work & link** or **Keep both**.

**Search.** Workbench files appear in whole-library search with the relationship explained: a near-duplicate in the same folder is flagged as a problem; a related image elsewhere (such as its Workbench) is shown as useful context.

**Persistence.** Layouts and piles persist for Workbenches. In ordinary folders, buckets, search results and selections the board is session-only (Lead's default; the user may revisit).

## Guardrails

- **Standing rule (D56):** no change degrades current performance or abilities. Every milestone passes the baseline gate below.
- Originals are moved, never modified or re-encoded; moves are exclusive (no overwrite), verified, and undoable; nothing is deleted. Workbench removal or Finish is metadata-only.
- The canvas is one custom GTK4 widget drawing through `GtkSnapshot` with a camera transform and a spatial index, fed by its own capped decode lane that **yields to visible filmstrip work**; the filmstrip's scheduler is wrapped, never rewritten, and the canvas frees its textures on exit.
- Schema changes are additive and version-gated (bucket v2 gets its own constant before Workbench v3), with a verified backup and row counts.
- Enabled local roots only at first; symlinks, nested mounts and lossy paths are rejected; disabled folders are respected.
- Suggested pile labels are not image tags (no generated tags; `tags.sqlite3` untouched).
- Offline: grouping and labels use the stored vectors and the local `llama-server` only.

## Proving gates

1. **Baselines (item 41):** paired release runs on a copy of the library (cold and warm cache, idle and active indexing): p95 input-to-viewer, visible-thumbnail latency, folder open, search time, GTK stalls, peak memory; plus a workflow parity checklist (folders, buckets, search, Compare, crop/export pixels and formats, Find Copies, Trash/Undo, real detail, Replace with upgrade and Wallslæd). Run with `tools/baseline.py` (`development.md`, Performance Baselines); the checklist is `parity-checklist.md`.
2. **Native canvas spike (item 45),** 500 real images from the library copy, release build on this laptop: pan/zoom frame p95 ≤ 16.6 ms and no main-loop stall ≥ 50 ms; snapshot median ≤ 2.5 ms with 100 visible; 160 → 512 px upgrade median ≤ 180 ms; ≤ 220 MiB above idle and back within 15 MiB two seconds after leaving; filmstrip scroll and folder switch within 5% of baseline; clean 1024×600 and keyboard-only paths.
3. **Every build item:** baselines unchanged within their limits, the parity checklist, `./check.sh`, the GTK suite, original-byte checks, and the failure cases named in its brief.
