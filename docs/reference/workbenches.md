# Workbenches, Edit Bench, and the Sorting Canvas

Approved direction for Sharpr's Workbench & Table Mode evolution (user, December 7–8, 2026; decisions D50–D58 in `product.md`), evolved into the unified **Edit Bench** paradigm in **D65** (December 14, 2026) and into **Edit Workspaces** in **D66** (December 15, 2026).

## Edit Workspaces (D66)

This section wins where the D65 section and the earlier specification below disagree.

- **One workspace per original.** **Edit** (`Ctrl+Shift+W`, image menu, Table card menu; `send_to_bench(…, open: true)`) moves each original to `<root>/<workspace>/originals/` through `Destination::NewPerImage`. The workspace is named after the image (`workspace_name`: controls and `/` cleaned, leading dots dropped, at most 200 bytes, numbered `name 2…` when taken, never a stage name) and made with an exclusive `mkdir`. One image then opens on its own Table board (`open_workspace_on_table`); several open the Edit Bench overview. Dropping images on the Edit Bench row moves them the same way without opening anything.
- **Edits stay in the workspace.** `stage_for_edit` keeps an image that is already in a workspace where it is and writes the result to `<workspace>/<stage>/`; an image outside one gets a workspace first. Batch export of several images outside a workspace uses `BatchStager`: one `Export <date time>` workspace for the whole batch (`Destination::New`). An original on another drive stays put; its results still get a workspace (`make_workspace`).
- **Undo** puts originals home and removes a workspace it emptied (`prune_workspace`; never the root or the old Work folder). A view left on a removed workspace falls back to the Edit Bench overview.
- **Root rule.** A root with no `originals/` of its own treats every visible subfolder as a workspace (`is_named_bench`). A root that has one, an Edit Bench from before D66, keeps the D65 rule. `link_original` with no known workspace therefore makes a fresh workspace instead of creating `<root>/originals/`.
- **Default folder** `~/Pictures/Sharpr Edits` (`DEFAULT_EDIT_FOLDER`). When the setting was never chosen and `~/Pictures/Work` exists, that folder is the **legacy root** (`Scope.legacy`, `Scope::at`): read where it is, never moved. Paths inside it rescope to it for moves, Send Home, Undo and links. Its flat bench is called `Edit Bench (before workspaces)`.
- **Two levels.** The Edit Bench row opens an overview: images of an old flat bench as before, then one cover per workspace (`workspace_covers`: its first original, else its first image), the legacy root's last. A cover's label is the workspace name; its tooltip gives the image count. Activating a cover (double-click, Enter) or Table on the overview (`Alt+T`, the row's ▦) opens that workspace's own saved Table board; a file arriving in a workspace refreshes the overview rather than adding a card. Inside a workspace the chips are its own subfolders and **+** adds one there.
- **Menus** come from `ui/image_menu.rs` (`edit_entries`) for both the filmstrip and Table card menus. Outside a workspace: **Edit** and **Export**. Inside: Crop Copy, Duplicate, presets (the first eight flat; more in a titled ComfyUI section), then Export. **File Actions** is the only submenu.
- **Search cues** say `Workspace <name>`, `Copy in workspace <name>`, and the viewer link `↗ <name> · N images`.

## Edit Bench (D65)

The D66 section above wins where this one disagrees.

- **One Edit Bench.** The sidebar has one row, `Edit Bench`, counting its originals and unassigned files. Its folder is the Work root (`settings.workbench_root()`, registered as an ordinary `workbenches` row whose path is the root). Images loose directly in the Work root are ordinary library images: the Work folder still opens as a folder, they are not counted, and they can be sent to the bench.
- **Named Workbenches** are the pre-D65 folders `Work/<name>/` that have an `originals/` folder or rows in the database (`workbench::is_named_bench`). They keep their own origins, links, Table layout and Send Home, are listed after the bench's own images, and open on their own from their chip. Every other folder in the Work root (`cropped/`, `exported/`, a user's `compressed/`) is part of the Edit Bench, never a Workbench of its own. `owning_bench` decides which a path belongs to.
- **Stages.** An edit's result goes to `<root>/<stage>/` (`cropped`, `duplicated`, the preset's subfolder, or the Export subfolder, `exported` or `compressed` by default), and its original moves to `<root>/originals/` under a free name with its origin record, unless it is already on the bench or in a named Workbench. An original on another drive than the bench stays in place; only the result goes to the bench (D56: no lost ability). Empty stage folders get no chip.
- **Lineage.** `edit_lineage` records `output → parent, root original, op label` for every result Sharpr makes. No prompts, settings or seeds. The bench groups by it: each original, then its versions oldest first (`Crop`, `Upscale · from Crop`). A version whose original stayed on another drive still forms one group. `Assign to Original…` adds a row for an `External` file (`op_label` `Assigned`) and re-roots anything made from it. Rows stay when a draft is trashed, so a restore regroups it. Names are never used to guess an original on the Edit Bench.
- **One completion** (`ui/window/bench_edit.rs`) for Crop, Duplicate, Export and ComfyUI: Table cards follow moved originals, the view moves to the bench with the result selected only if the user is still where they started (no sheet, crop, mask or text focus, same place; for ComfyUI, still viewing the image), otherwise the receipt offers **Open**. **Undo** trashes the results, returns the originals and the user to where they started (by history, so the view is as it was left). A failed or cancelled edit returns the original at once; ComfyUI moves it when the run starts.
- **Export** always opens its sheet. Destination defaults to Edit Bench every time (subfolder follows the format until typed); **Folder only** writes straight to a folder and leaves originals alone.
- **External edits (D67):** `workbench::add_edit` copies an image made elsewhere into its original's workspace, under `edited/`, and records the lineage (`External edit`); the added file is left untouched. An unassigned file already in that workspace is only linked; another original, or an edit of one, is copied, so it never becomes a draft that **Return Original & Discard Drafts** would trash. It refuses an image as its own edit, a link that would reverse an existing one, disabled folders and originals outside the library; a failure puts everything back. The UI is `ui/window/add_edit.rs` (**Add as Edit of…**, **Add External Edit…**, and paste without Cut into a workspace). `finish_bench_edit` then opens the pair in Compare and holds the receipt (`HeldReceipt`) until Compare closes, and through Send Home unless the edit goes home. Compare's **Use This Edit…** appears when the one image left is a version recorded as made from a known original (never guessed from names), and opens Send Home with the original's name chosen.
- **Copy Winner Home** copies the chosen version to the origin folder; the original and drafts stay until **Return Original & Discard Drafts**. With the origin's slot free it can take the original's name; Wallslæd is told only when a file is replaced by name (named-bench Send Home).
- **Chips** filter the bench by subfolder (`All · originals · cropped · …`, `+` adds one). With a chip on, the Table board is a session board (never the bench's saved layout), and files the chip hides are not treated as arrivals.
- **Retired:** automatic `Buckets → Edits` membership and its preference (rows already there stay), and the Send to Work picker (New / Existing / One per image).

---

Earlier Workbench & Table Mode specification (D50–D58; preserved below for Table Mode, reconciliation, outside moves, and guardrails):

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
2. **Native canvas spike (item 45),** 500 real images from the library copy, release build on petabyte: pan/zoom frame p95 ≤ 16.6 ms and no main-loop stall ≥ 50 ms; snapshot median ≤ 2.5 ms with 100 visible; 160 → 512 px upgrade median ≤ 180 ms; ≤ 220 MiB above idle and back within 15 MiB two seconds after leaving; filmstrip scroll and folder switch within 5% of baseline; clean 1024×600 and keyboard-only paths.
3. **Every build item:** baselines unchanged within their limits, the parity checklist, `./check.sh`, the GTK suite, original-byte checks, and the failure cases named in its brief.
