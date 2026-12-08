# Workbenches and the Sorting Canvas

Approved direction for Sharpr's Workbench & Table Mode evolution (user, December 7–8, 2026; decisions D50–D58 in `product.md`). **Status:** Merged into `main` and deployed (`15f0ea1`); refined by the D58 UI & Usability Design Pass. The research behind it is in `docs/research/workbenches/`: `concepts.md` and `canvas-design.md` (Gemini 4 Neon, interaction design), `systems-feasibility.md` and `plan-critique.md` (GPT-6.2 Sol), and `canvas-prototype.html`, the clickable prototype the user tried and accepted. Where those disagree with this file, this file wins.

## The problem

Sharpr finds and judges images well, but the middle of the wallpaper round trip is manual bookkeeping. The user sends one or several images out to external tools (installed or online upscalers, diffusion, ChatGPT and so on), ends up with a folder of images in many states of upscale and regeneration, and has no good way to **sort, group and select** among them. When the best one goes back to Wallpapers, the old original stays behind as a near-duplicate that is almost impossible to find again. The back-and-forth only gets used if the workspace genuinely helps.

## Concepts

- **Workbench:** any real folder under `~/Pictures/Work/`, whether Sharpr made it or the user did. It holds one image's work or many. Subfolders (`upscaled/`, `rejected/`, `chatgpt image/` …) are made on the fly, in Sharpr (`+ Subfolder`) or in the file manager, and Sharpr works with both. Nothing is scaffolded.
- **Send to Work** (`Ctrl+Shift+W`): moves the original into `~/Pictures/Work/<image-name>/originals/` (or into an existing Workbench) and remembers its origin folder. A move, not a copy, so no stray original is left behind.
- **Send Home** (`Ctrl+Shift+P`): moves the image the user is happiest with to the origin folder, named `<original stem>-<suffix>.<ext>` (suffix from its subfolder or tool hint, e.g. `Vestrahorn-upscaled.png`; editable) — or optionally using the original's stem with the winner's extension (D58). This option requires the original to still be in the origin folder and archives it into `originals/` before placing the winner. An occupied name belonging to another file stops the move. Buckets follow the winner, Wallslæd follows path changes, and Undo restores the files and memberships.
- **Link:** Sharpr's database remembers which Workbench and which original a sent-home image came from. The readout shows `Work: Vestrahorn (11) ↗`, and one key reopens the Workbench. Links live only in `library-index.sqlite`, never in file metadata. A missing Workbench quietly hides the link.
- **Table Mode** (`Alt+T`): a full-window, zoomable, pannable dark canvas (the sidebar and filmstrip step aside, as for Compare and Crop) for sorting a Workbench, or temporarily any folder, bucket, search result or selection.
- **Pile:** a visible framed group on the canvas. Piles belong to their board; a bucket is created only through an explicit **Save Pile as Bucket…**.

## Using Workbench folders

Work lists direct subfolders of the Work folder, including folders made in a file manager. A row opens the Workbench's images recursively, across all of its subfolders. Its count uses the same rules as the listing. The Work header has controls to add a subfolder and compare two or more images.

Select images and choose **Send to Work…** in File Actions, or press **Ctrl+Shift+W**. Choose a new or existing Workbench. For several images, you can also create one Workbench per image. Sharpr keeps each original's filename where possible and chooses an unused name if that name is taken. Undo on the notice moves the originals and their bucket membership back. If the original path has been taken or the Workbench copy has changed, Undo leaves the files in place.

Sharpr uses the Pictures directory's `Work/` folder by default. On first use, a default outside an enabled local library root prompts for a Work folder. Sharpr remembers the chosen folder in `workbench-root`. Symlinks, nested mounts, disabled folders and names Sharpr cannot represent as UTF-8 are unavailable for this workflow.

## Behaviour

**Canvas feel.** Pointer-anchored smooth zoom (5–400%), Fit and zoom-to-pile. `Ctrl`+drag pans from anywhere, over cards too; drag on empty space and middle-drag also pan; `Shift`+drag lassos; dragging a card moves it; dropping it on another card or pile makes or joins a pile (`G` groups a selection). `Space` peeks at full resolution, bounded and cancellable. Tidy, snapping, and Undo for every move. A minimap (`M`).

**Grouping.** A Workbench opened for the first time is grouped by similarity from the stored visual-search vectors, each pile led by its original and ordered by resolution, with `rejected/` folded. Piles may carry a **suggested label** from the embedding model (`~ Mountain dawn`), stored on the pile only; the user renames freely and unnamed piles are fine. **Every change the user makes is remembered and wins over regrouping.** **Auto-Group** clusters only loose cards and leaves the user's piles alone; **Explode** (`Shift+G`) dissolves the focused pile, or all piles, back into loose cards. Both undo.

**Seeing state.** Quiet card cues: `ORIG` (or `ORIG · In Work` for a retired original), resolution with the below-4K hint, real detail's `upscaled` (D48), and the subfolder on hover or zoom. Thumbnails sharpen as the zoom grows (160 → 512 → up to 1600 px, under a hard memory cap), so the board never shows blurry enlargements (the reason Survey was retired, D43); judging pixels stays with Peek and Compare.

**Table Mode in browsing.** `Alt+T` opens the selected images when at least two are selected. Otherwise it opens the current folder, bucket, Workbench or search results. Folder, bucket and Workbench row menus also offer **Open on Table**. Only an unfiltered, fully loaded Workbench opened as a whole can load and save its persistent layout. Search results, filters, Show Similar and explicit subsets open session boards. `Alt+T`, `Esc` or **Done** restore browsing. Compare opened on the table returns to the same camera and selects the survivors. `Ctrl+Z` and `Ctrl+Shift+Z` change layout, and the notice names the change. File-action Undo is on its own notice.

**Flow.** From a pile or a selection: Compare (`Ctrl+Shift+C`) and back to the same board state; Crop, Rename, Trash with Undo, Show Similar, Send Home. Files arriving from outside land in an **Arrived** tray; files deleted outside leave quietly.

**Outside moves.** If the user moves a winner out of `Work/` with a file manager and leaves its original beside it, Sharpr flags the same-folder near-duplicate and offers **Move original to Work & link** or **Keep both**. Only pictures a Workbench knows about are asked about. Until visual search has indexed both, only names that say so (`tower` and `tower-final`) count, so a renamed edit is found once indexing reaches it. If Work still holds an identical copy, the notice says so and leaves it alone.

**Live changes.** An open Workbench follows the disk: new images in any subfolder appear, edits saved in place (Krita, GIMP) refresh their thumbnail and viewer, and deleted files leave. Partial downloads and files still being written wait until they are complete.

**Search.** Workbench files appear in whole-library search with the relationship explained: a near-duplicate in the same folder is flagged as a problem; a related image elsewhere (such as its Workbench) is shown as useful context.

**Persistence.** Layouts and piles persist for Workbenches. In ordinary folders, buckets, search results and selections the board is session-only (Lead's default; the user may revisit).

**How it works (item 50, updated D58).** A Workbench board is read off the GTK thread when Table Mode opens it, and the whole board is written in one SQLite transaction (`workbench_boards`, `workbench_piles`, `workbench_layouts`, keyed by Workbench-relative path). Saves are debounced (0.7 s) on a background thread and flushed when Table Mode closes and when Sharpr quits. A read-only or failing database shows one status notice; the board keeps working in memory. A board row means the Workbench was opened before, so first-open grouping never runs twice. If an edit wins the race against a saved layout, those edits stay in the current session and the saved layout is preserved. It is also skipped if the user edits the board before the stored vectors load. Images without vectors fall back to a subfolder grid, with a notice. Files the saved layout doesn't know go to the top-right Arrived tray, with **Place All** and **Place as Pile** putting them at the view centre. Piles made by grouping keep a marker in `confidence`, so a later suggestion never lands on a pile the user made. A label (`~ Mountain dawn`) is shown only when its score clears both a confidence floor and a margin over the runner-up label. It is cleared whenever the pile's cards change and never covers a title. Labels come from a fixed vocabulary embedded by the local model and never reach `tags.sqlite3`. Folding (`C`, or clicking the pile's header arrow) shows a pile as a compact chip with its title and count. **Auto-Group** (`A`), **Tidy** (`T`), and **Explode** (`Shift+G`) live in the Table bar's **Arrange** menu (with direct keys active on the canvas); **Save Pile as Bucket…** (`Ctrl+B` on an explicit pile-head focus) lives in the pile menu and contextual **Pile** menu.

## Rules from the adversarial review (December 8, 2026)

From Neon's 60-scenario review (`docs/research/workbenches/edge-cases.md`). User decisions are D57; the rest are the lead's.

- **Second winner (user, D57):** Send Home finding an earlier winner from the same Workbench in the origin folder moves that earlier winner back into the Workbench; buckets and Wallslæd move to the new one; a "Keep both" switch is in the sheet; Undo reverses it.
- **Edits buckets (user, D57):** crops, exports and duplicates made inside `Work/` don't join the D35 Edits buckets; outside `Work/` nothing changes.
- **Leaving a session-only board (user, D57):** the board stays in memory until another board opens or Sharpr quits, so Alt+T on the same source brings it back; no prompt.
- **Search (user, D57):** Workbench files show with an `In Work/…` cue; files under a `rejected/` folder sort after everything else; `-work` hides Workbench files.
- **Work folder location:** `~/Pictures/Work/` must lie inside an enabled local library root; if it doesn't, Sharpr asks once for a Work folder inside one.
- **Drives:** Send to Work and Send Home between different filesystems are refused with a plain message in this version (as D49).
- **Origin:** the origin folder is stored per source file; Send Home works on exactly one image; with no usable origin (hand-made Workbench, deleted or disabled folder) the sheet asks for a destination and retires nothing.
- **Identity:** a Workbench's id is never reused for a different folder at the same path (checked by device and inode); unavailable Workbenches and piles are kept for reattachment.
- **Send Home links:** buckets transfer from both the retired original's path and the origin path; Wallslæd gets `(origin path, new path)`; Undo reverses both.
- **Undo:** Ctrl+Z on the board undoes layout only and names what it undid; file actions keep their own Undo on the notice; Rename rewrites the layout history; a trashed card restored by Undo returns to its pile.
- **One process:** each data directory takes an exclusive lock, so two Sharpr processes (native and Flatpak) can't write the same databases.
- **Schema:** the bucket-membership version gets its own constant before Workbench v3 is added; v3 is stamped in the same transaction as its schema, after a verified backup.
- **Texture sizes:** every board texture is capped on its long edge (≤ 512, ≤ 1024, ≤ 1600 px by tier, never above the GPU's maximum); when more cards are visible than the cache holds, cards draw as tinted placeholders instead of decoding (no thrash).
- **Compare from the board:** Compare gets an explicit return target, so leaving it goes straight back to the board with side panels still hidden and the camera unchanged.
- **Suggested labels:** shown only above a confidence and margin threshold, recomputed or cleared when an auto-labelled pile changes, never over a user's title.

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
