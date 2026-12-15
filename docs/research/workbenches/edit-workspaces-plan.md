# Edit Workspaces: plan (draft for audit, December 15, 2026)

Status: **planned**. Proposes D66, which revises D65. Nothing here is approved until the user accepts it. Branch: `feature/edit-workspaces`.

## Why

D65 (one flat Edit Bench) did not give the user the workflow they wanted:

- **Lost ability:** one folder per original. Before D65, Send to Work could make `Work/<image>/originals/`. D65 put every original into one shared `Work/originals/` and every result into shared `Work/cropped/`, `Work/upscaled/`. The code still exists but is test-only (`Destination::New`, `#[cfg(test)]` in `workbench/mod.rs`).
- **Edits start implicitly.** Crop, Duplicate and ComfyUI from Browse move the original as a side effect. The user wants one deliberate step, **Edit**, and then every tool works inside that image's workspace.
- **Menus.** Edit tools sit beside file transfers, and ComfyUI presets are in a submenu.
- **Edit Bench and Table Mode are separate places.** The user wants them to work as one.
- **Observed on the real Work folder** (read-only check): `Work/seedvr2-factor-4k-2026-12-15_00001_.png` is a ComfyUI result sitting loose in the Work root, not in a stage folder. This needs a root-cause check (Phase 0).

The aim: in a library of thousands of images, an edit never drops a cropped or upscaled copy next to the original in a folder of 5,000. Edits go to a dedicated place where each original keeps its versions together.

## The workflow

1. The user wants to change an image.
2. The user picks **Edit** (menu, or `E` / `Ctrl+Shift+W`).
3. Sharpr moves the original into a **fresh workspace**, `Work/<image name>/originals/<file>`, records where it came from, and opens the workspace.
4. Crop, Duplicate, ComfyUI presets and Export all write into that workspace (`cropped/`, `duplicated/`, the preset's folder, `exported/`). The user stays in the workspace the whole time.
5. When the user is done, they can:
   - drag a version out to a file manager or another app;
   - use the file system directly (the workspace is an ordinary folder);
   - **Send Home**: put the chosen version back in the original's folder, either beside the original or replacing it as the new original (existing D58/D65 behaviour; the replaced original stays archived in the workspace);
   - **Return Original & Discard Drafts**: put the original back and trash the drafts.

**Batch export** is separate. With several images selected outside a workspace, **Export N…** opens the Export sheet and asks:
- **Move to a new workspace** (default): one batch workspace `Work/Export <date time>/` with `originals/` and `exported/`; or
- **Folder only**: write the exports to a chosen folder and leave the originals where they are.

## Decisions for the user

Each has a recommendation. The plan assumes the recommendation.

| # | Question | Recommendation |
| --- | --- | --- |
| U1 | "Move edit functions out of submenus when the image is not in the Edit Bench." Two possible meanings: (a) outside a workspace the menu shows only **Edit** and **Export**, and Crop, Duplicate and ComfyUI appear only inside a workspace, all flat; (b) every edit tool is always shown and nothing is in a submenu. | **(a)**: it matches the "select Edit first" workflow. Inside a workspace every tool, each ComfyUI preset included, sits flat in one Edit section. The only submenu left anywhere is **File Actions** (Copy, Cut, Paste, Copy to Folder, Move to Folder), because those are real file transfers. |
| U2 | Outside a workspace, what should the Crop (`Ctrl+Shift+G`), Duplicate (`Ctrl+D`) and preset shortcuts do? | Run **Edit** and then open the tool in the new workspace, in one keypress. Undo reverses both. This keeps the current ability (D56) without the menu items. |
| U3 | Make the Edit Bench a Table view? | **Yes, as the bench's home.** The Edit Bench opens as a Table board with one **pile per workspace**. Browse (filmstrip and viewer) stays one key away (`Alt+T`). Prove it with a prototype first (Phase 0). |
| U4 | The current flat bench (`Work/originals/` has 3 originals; `Work/cropped/` has 2 files) | Offer a confirm-first, undoable **Split into Workspaces** that uses `edit_lineage` to move each original and its versions into its own workspace. Until the user runs it, the flat bench shows as one pile, `Edit Bench (before workspaces)`. |
| U5 | Batch export: one shared workspace, or one per image? | **One shared batch workspace**: a batch is one job. **Edit** on several images makes one workspace per image. |

## Design

### Workspaces (backend)

- A workspace is a **named Workbench** (the D50 model, which still works): `Work/<name>/` with `originals/`, stage subfolders, origin records, links, a Table layout, and Send Home. Reuse it rather than add a new concept.
- Allow `Destination::New` outside tests. The name is the original's file stem (`folder_name` cleans it). If the name is taken, use `<stem> 2`, `<stem> 3`, and so on. Create it exclusively and never reuse an existing folder.
- `stage_for_edit` for an image already in a workspace: keep it in place and write to `<workspace>/<stage>/` (this already happens through `owning_bench`). For an image outside every workspace: called only through Edit (or the U2 shortcuts). It makes a new workspace and never uses the shared root.
- **Edit on several images:** one workspace per image, in one batch with one Undo. Already-staged images are skipped and reported.
- **Original on another drive (D56):** keep the D65 rule. The original stays where it is; the workspace gets `origin`/`edit_lineage` rows pointing at it, and its `originals/` stays empty. The pile shows the original as `Elsewhere`.
- The Work root itself is no longer a bench that receives files. Loose files in the root stay ordinary images (as in D65). `is_named_bench` / `owning_bench` change: every direct subfolder of Work is a workspace. The shared stage names in the root (`originals`, `cropped`, …) are the legacy flat bench until it is split.
- `edit_lineage` is unchanged (additive schema; no migration). Grouping inside a workspace uses it exactly as `arrange_bench` does now.

### Menus (Browse filmstrip, viewer, Table cards)

Outside a workspace:

```
Open / Compare N / Put on Table / Show Similar / Show in File Manager
─ Edit                      E        ← new; "Edit N" for several
  Export… / Export N…       Ctrl+E
─ Add to Bucket… / Add to <last> / Remove from <bucket>
─ Open in Workspace ↗       Ctrl+Shift+O   (only if linked)
─ Rename…  /  File Actions ▸ (Copy, Cut, Paste, Copy to Folder, Move to Folder)
─ Move to Trash
```

Inside a workspace:

```
Peek / Compare / Show Similar / Show in File Manager
─ Crop Copy…   Duplicate   <Preset 1>   <Preset 2…>   Export…     ← flat, no submenu
─ Send Home… (or Copy Winner Home…)   Return Original & Discard Drafts   Assign to Original…
─ Buckets
─ Rename…  /  File Actions ▸
─ Move to Trash
```

The filmstrip (`ui/filmstrip.rs::build_context_menu_model`) and Table (`ui/table_page.rs` card menu) build the same groups from one shared description, so they cannot drift apart again. Many ComfyUI presets (more than 8) get their own titled section instead of a submenu.

### The Edit Bench as a Table board

- **Sidebar:** one `Edit Bench` row (count = workspaces). Clicking it opens the bench board. A workspace never gets its own sidebar row, so the sidebar stays light with hundreds of them.
- **Board:** one pile per workspace, a **managed pile**: its members come from the folder, not from the user's drag-and-drop. It is led by the original, then the versions oldest first by lineage (the `arrange_bench` order), then `External` files. The newest workspace sits at top-left. Older piles start folded (the existing chip view), so a bench of 500 workspaces draws as 500 chips, not 5,000 cards.
- **Pile header actions:** Open (zoom to the pile), Send Home…, Return Original & Discard Drafts, Show in File Manager, Rename Workspace…
- **Where edits land:** a result appears in its own workspace's pile, briefly highlighted. It never goes to the Arrived tray. Arrived is only for files Sharpr did not make and cannot attribute to a workspace (unchanged).
- **Staying in place:** Crop, a preset's mask, Export and Compare opened from the board all return to the board with the same camera and the result selected (Compare already does this through `CompareReturnTarget::Table`; Crop and Export get the same treatment).
- **Edit from Browse** opens the bench board zoomed to the new workspace's pile (step 3 of the workflow).
- **Drag out:** cards get a `DragSource` with a `GdkFileList`, the same as the filmstrip (D64), so a version can be dropped into a file manager or browser. Dragging out copies; it never moves.
- **Browse view of the bench** (`Alt+T` from the board) is the current grouped list, scoped to the focused workspace when one is focused.
- Layout persistence: one saved board for the bench (an existing `workbench_boards` row keyed to the Work root). The user's arrangement wins over regrouping (D50 rule); new workspaces are placed at the top-left without moving existing piles.

### Batch export

- The Export sheet shows its destination as two choices: **New workspace** (default every time, not sticky, as in D65) and **Folder only**.
- Inside a workspace, Export writes to `<workspace>/exported/` (or the typed subfolder) and moves nothing.
- A mixed selection (some images in workspaces, some not): the ones in a workspace export into their own workspace; the rest go to the new batch workspace. The sheet says how many go where.

## Phases

Each phase is one commit (or a few), tested on gigabyte (`tools/gigabyte.sh`), with GTK tests off-screen.

**Phase 0 — Evidence and prototype (no product code).**
- List what D65 regressed by comparing `2d042c3` with `main` (behaviour, not code): per-image workspaces, the Send to Work picker, the stray ComfyUI output in the root (find the root cause), and anything else the user names.
- Prototype the bench board: a generated Work folder with 200 and 1,000 workspaces (3–6 images each) on the library copy. Measure board open time, pan/zoom frame time p95, and RSS against the item 45 gates (≤ 16.6 ms, ≤ 220 MiB above idle).
- Done when: the regression list is written and the prototype numbers meet the gates, or the plan falls back to U3's alternative (keep the bench in Browse and add an `Open Workspace on Table` action).

**Phase 1 — Workspaces backend.** Allow `Destination::New` outside tests; per-image naming; `stage_for_edit` targets a workspace; multi-image Edit batch with one Undo; `owning_bench` rules; legacy flat-bench detection. Tests: name collisions, cross-drive originals, a refused move, Undo after a partial batch, original bytes unchanged, disabled folders, symlinked roots.

**Phase 2 — Edit action and menus.** The `Edit` action and shortcuts (U2); one shared menu description for the filmstrip and Table; flat presets; the outside and inside menus above. GTK tests for both menu shapes and for each shortcut outside a workspace.

**Phase 3 — Export sheet.** New workspace / Folder only; mixed selections; inside-workspace export. Data-path regression checks and original-byte checks; `./check.sh`.

**Phase 4 — Bench board.** Managed workspace piles, results landing in their pile, pile header actions, return-to-board for Crop and Export, card drag-out, Edit opening the board on the new pile, persistence. Performance baseline (`tools/gigabyte-baseline.sh`) against `main`; filmstrip scroll and folder switch unchanged (D56).

**Phase 5 — Legacy split and docs.** `Split into Workspaces` (confirm-first, verified backup of the database, undoable, original-byte check); D66 decision-log entry; update `workbenches.md`, `product.md`, the manual, `ROADMAP.md` and `CURRENT_TASKS.md`.

Before merge: one read-only review by a different model (standing rule), then fix the real findings.

## Guardrails

- Originals are never modified; moves are exclusive, verified and undoable; nothing is deleted except by explicit trash.
- Schema changes are additive only. `edit_lineage`, `workbench_origins` and the board tables keep their rows.
- Pre-D65 named Workbenches keep working unchanged: they already are workspaces.
- Filmstrip and thumbnail scheduler untouched; the board's decode lane yields to visible filmstrip work.
- No regression (D56): every edit that works today (including cross-drive edits and Folder only export) still works after the change.

## Risks

- **Changing D65 again so soon.** Keep the slices small and test each one on the real Work folder copy before the next.
- **Managed piles vs user piles.** The board's grouping model assumes the user owns piles. A managed pile has to refuse "drag card into another pile" (or treat it as a file move with a confirm). Proposal: in the bench board, dragging a card between workspace piles is refused with a hint; cross-workspace moves go through File Actions.
- **Large benches.** Hundreds of workspaces is plausible over a year. Folded chips plus LOD should hold; Phase 0 proves it.
- **Name collisions and odd names.** Stems that are not valid folder names, or are very long, go through `folder_name`; collisions get a number.
