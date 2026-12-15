# Edit Workspaces: plan (revised after Neon's audit, December 15, 2026)

Status: **accepted by the user December 15 and implemented** on `feature/edit-workspaces` (D66 in `product.md`; behaviour in `docs/reference/workbenches.md`). Revised after a read-only audit by Gemini 4 Neon (findings marked **[audit]**). Not built: Rename Workspace… on a cover, Alt+drag out of the Table, and the cover's "last change" line; covers are ordered newest first by when the workspace was made.

## Why

D65 (one flat Edit Bench) did not give the user the workflow they wanted:

- **Lost ability:** one folder per original. Before D65, Send to Work could make `Work/<image>/originals/`. D65 put every original into one shared `Work/originals/` and every result into shared `Work/cropped/`, `Work/upscaled/`. The code still exists but is test-only (`Destination::New`, `#[cfg(test)]` in `workbench/mod.rs`).
- **Edits start implicitly.** Crop, Duplicate and ComfyUI from Browse move the original as a side effect. The user wants one deliberate step, **Edit**, and then every tool works inside that image's workspace.
- **Menus.** Edit tools sit beside file transfers, and ComfyUI presets are in a submenu.
- **Edit Bench and Table Mode are separate places.** The user wants them to work as one.
- **Not a Sharpr bug [audit]:** `Work/seedvr2-factor-4k-2026-12-15_00001_.png` uses ComfyUI's own `SaveImage` name pattern. Sharpr always writes `<stage>/<stem>-<suffix>.png` (`comfy/mod.rs`, `comfy/preset.rs`). It was saved by ComfyUI directly, not by Sharpr.

The aim: in a library of thousands of images, an edit never drops a cropped or upscaled copy next to the original in a folder of 5,000. Edits go to a dedicated place where each original keeps its versions together.

## The workflow

1. The user wants to change an image.
2. The user picks **Edit** (menu, or `Ctrl+Shift+W`; a bare `E` would break type-to-search, D7 **[audit]**).
3. Sharpr moves the original into a **fresh workspace**, `Work/<image name>/originals/<file>`, records where it came from, and opens the workspace.
4. Crop, Duplicate, ComfyUI presets and Export all write into that workspace (`cropped/`, `duplicated/`, the preset's folder, `exported/`). The user stays in the workspace the whole time.
5. When the user is done, they can:
   - drag a version out to a file manager or another app;
   - use the file system directly (the workspace is an ordinary folder);
   - **Send Home**: move the chosen version back to the original's folder, either under its own name or **as the new original** under the original's name (the original stays archived in the workspace's `originals/`). **[audit]** Today the original's-name option needs the original still in the origin folder (`send_home.rs` ~line 501); because Edit has already moved it, the option must also accept an original archived in `originals/` when its old slot is free;
   - **Return Original & Discard Drafts**: put the original back and trash the drafts.

**Batch export** is separate. With several images selected outside a workspace, **Export N…** opens the Export sheet and asks:
- **Move to a new workspace** (default): one batch workspace `Work/Export <date time>/` with `originals/` and `exported/`; or
- **Folder only**: write the exports to a chosen folder and leave the originals where they are.

## Decisions for the user

Each has a recommendation. The plan assumes the recommendation.

| # | Question | Recommendation |
| --- | --- | --- |
| U1 | "Move edit functions out of submenus when the image is not in the Edit Bench." Two possible meanings: (a) outside a workspace the menu shows only **Edit** and **Export**, and Crop, Duplicate and ComfyUI appear only inside a workspace, all flat; (b) every edit tool is always shown and nothing is in a submenu. | **(a)**: it matches the "select Edit first" workflow. Inside a workspace every tool, each ComfyUI preset included, sits flat in one Edit section. The only submenu left anywhere is **File Actions** (Copy, Cut, Paste, Copy to Folder, Move to Folder), because those are real file transfers. |
| U2 | Outside a workspace, what should the Crop (`Ctrl+Shift+G`), Duplicate (`Ctrl+D`) and preset shortcuts do? | Run **Edit** and then open the tool in the new workspace, in one keypress. Undo reverses both. This keeps the current ability (D56) without the menu items. It is also the path for an original on another drive, which **Edit** alone cannot move. |
| U3 | Make the Edit Bench a Table view? | **[audit, revised]** **Two levels.** The Edit Bench opens as a grid with **one cover card per workspace** (its original, name and version count). Opening a workspace (or choosing **Edit**) opens **that workspace's own Table board**, the D50 board that already works, with the user's own piles. Browse stays one key away (`Alt+T`). This avoids one huge board of 1,000 managed piles, which the board model, its pile index and the per-folder file watches are not built for. |
| U4 | The current flat bench (`Work/originals/` has 3 originals; `Work/cropped/` has 2 files) | **[audit, revised]** No migration tool. The flat bench shows as one workspace, `Edit Bench (before workspaces)`, until the user returns or discards those few files. |
| U5 | Batch export: one shared workspace, or one per image? | **One shared batch workspace**: a batch is one job. **Edit** on several images makes one workspace per image. |
| U6 | Where does the Edit Bench live? (user, December 15: "create a new folder as default, maybe `Sharpr Edits` in the Pictures folder") | New default `~/Pictures/Sharpr Edits/` (from `dirs::picture_dir()`, always absolute), made on first Edit. Today the setting `workbench-root` is empty, so the bench is `~/Pictures/Work`, which holds the 3 flat-bench originals and 4 older per-image folders. Those stay where they are and keep working: `~/Pictures/Work` is still read as a legacy bench, listed after the new workspaces, until it is empty. Nothing is moved automatically. A Work folder the user chose by hand stays theirs. |

## Design

### Workspaces (backend)

- A workspace is a **named Workbench** (the D50 model, which still works): `Work/<name>/` with `originals/`, stage subfolders, origin records, links, a Table layout, and Send Home. Reuse it rather than add a new concept.
- Allow `Destination::New` outside tests, and add `Destination::NewPerImage`. **[audit]** `SendBatch` reuses the first folder it makes for the whole batch (`moves.rs` `self.shared`), which suits a batch export but not Edit on several images. Add a stem sanitizer (`folder_name` only validates), and on a taken name retry `<stem> 2`, `<stem> 3`… Reserve the stage names (`originals`, `cropped`, …) so an image called `cropped.png` can't collide. Create the folder exclusively and never reuse an existing one.
- `stage_for_edit` for an image already in a workspace: keep it in place and write to `<workspace>/<stage>/` (this already happens through `owning_bench`). For an image outside every workspace: called only through Edit (or the U2 shortcuts). It makes a new workspace and never uses the shared root.
- **Edit on several images:** one workspace per image, in one batch with one Undo. Images already in a workspace are skipped and reported (**[audit]** today `send_to_bench` aborts the whole batch instead).
- **Original on another drive (D56) [audit]:** **Edit** alone is refused with a plain hint (nothing would move, so there is no workspace to make). Crop, Duplicate, Export and presets still work: they make the workspace for the result and record only `edit_lineage` (as D65 does; `workbench_origins` can only point inside a workspace). The cover shows the original as `Elsewhere`.
- The Work root itself no longer receives files. Loose files in the root stay ordinary images (as in D65). **[audit]** `is_named_bench` keeps its rule (an `originals/` folder or database records), because a user's custom D65 folder such as `Work/compressed/` is part of the legacy flat bench, not a workspace.
- **Undo and Return Original** remove the stage folders they leave empty, so the empty workspace folder can go too. **[audit]** Today they leave `cropped/` behind, the workspace never empties, and you end up with empty workspace folders.
- Receipts and Undo carry a **list of workspaces**, not one (`BenchEdit` holds a single bench today) **[audit]**.
- `edit_lineage` is unchanged (additive schema; no migration). Grouping inside a workspace uses it exactly as `arrange_bench` does now.

### Menus (Browse filmstrip, viewer, Table cards)

Outside a workspace:

```
Open / Compare N / Put on Table / Show Similar / Show in File Manager
─ Edit                      Ctrl+Shift+W   ← new; "Edit N" for several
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

### The Edit Bench and Table Mode (two levels)

- **Sidebar:** one `Edit Bench` row (count = workspaces). A workspace never gets its own sidebar row.
- **Level 1, the bench:** a grid with one cover card per workspace (the original's thumbnail, the workspace name, `4 versions`, last change), newest first. It reuses the filmstrip, so thousands of workspaces scroll as smoothly as any folder. Cover menu: Open, Send Home…, Return Original & Discard Drafts, Show in File Manager, Rename Workspace…
- **Level 2, a workspace:** opens on its own Table board (the existing D50 named-Workbench board: saved layout, user piles, Compare, Peek). First open places the original first, then the versions by lineage. **Edit** from Browse lands here.
- **Where edits land [audit]:** Crop and the mask tool already return to the board. Export, Duplicate and presets must put their result straight onto the board (selected, briefly highlighted) instead of waiting for the file watcher to drop it into **Arrived**. Arrived stays for files from other programs.
- **Table card menu [audit]:** add Duplicate, Export, File Actions and the workspace actions so the board has everything Browse has.
- **Drag out [audit]:** the board's own left-button drag moves cards, so dragging a card out to a file manager needs a modifier: `Alt`+drag starts a file drag (copy, never move). In Browse (`Alt+T`), normal drag-out keeps working.

### Batch export

- The Export sheet shows its destination as two choices: **New workspace** (default every time, not sticky, as in D65) and **Folder only**.
- Inside a workspace, Export writes to `<workspace>/exported/` (or the typed subfolder) and moves nothing.
- A mixed selection (some images in workspaces, some not): the ones in a workspace export into their own workspace; the rest go to the new batch workspace. The sheet says how many go where.

## Phases

Each phase is one commit (or a few), tested on gigabyte (`tools/gigabyte.sh`), with GTK tests off-screen.

**Phase 0 — Fix the bugs the user reported (December 15), before any redesign.** Each fix gets a failing test first, then a check on a copy of the library.
- **Bench images missing from Table.** Some images placed on the Edit Bench do not appear when the bench opens in Table Mode. Lead: the saved bench layout sends every file it does not know to the **Arrived** tray (`Board::apply_saved`, `table_workbench.rs` ~574), and a chip or named-Workbench scope can hide more. Find which files are missing and why; a file Sharpr made must be on the board, never only in Arrived.
- **WebP export sometimes needs several tries.** Lead: the bench path of the Export sheet returns silently when the subfolder name is invalid (`export_dialog.rs`: `let Ok(subfolder) = stage_name(..) else { return; }`), and `allow_file_paths` can also refuse without explaining. Every refusal must show its reason in the sheet; reproduce with WebP lossless and lossy, single and several images.
- **One export landed in the Sharpr repo, not the library.** Data-path bug: a relative path somewhere resolves against the working directory (the repo when Sharpr runs from a checkout). The saved export folder is empty, so the default `~/Pictures/Wallpapers` is absolute; check every path that reaches an export (bench stage folder, Work root default, dropped or pasted paths, `thumbnails/worker.rs` `current_dir().join`). Fix: every write path must be absolute and inside an enabled library root, or the export is refused with a message.

**Phase 1 — Workspaces backend.** New default root `~/Pictures/Sharpr Edits/` with legacy `~/Pictures/Work` still read (U6); `Destination::NewPerImage`, stem sanitizer and collision loop, reserved stage names, `stage_for_edit` targets a workspace, multi-image Edit that skips images already in a workspace, receipts with several workspaces, empty stage folders removed on Undo and Return, cross-drive rule, Send Home under the original's name for an archived original. Tests: collisions, odd names, cross-drive, a refused move, Undo after a partial batch, original bytes unchanged, disabled folders, symlinked roots, a legacy flat bench left alone.

**Phase 2 — Edit action and menus.** The `Edit` action (`Ctrl+Shift+W`) and shortcuts (U2); one shared menu description for the filmstrip and Table; flat presets; the outside and inside menus above. GTK tests for both menu shapes and for each shortcut outside a workspace.

**Phase 3 — Export sheet.** New workspace / Folder only; mixed selections; inside-workspace export. Data-path regression checks and original-byte checks; `./check.sh`.

**Phase 4 — Two-level bench.** Cover grid, opening a workspace on its Table board, results inserted directly onto the board, the full Table card menu, `Alt`+drag out. Performance baseline (`tools/gigabyte-baseline.sh`) against `main`, plus a generated bench of 1,000 workspaces for the cover grid's open time and memory (D56).

**Phase 5 — Docs.** D66 decision-log entry; update `workbenches.md`, `product.md`, the manual, `ROADMAP.md` and `CURRENT_TASKS.md`.

Before merge: one read-only review by a different model (standing rule), then fix the real findings.

## Guardrails

- Originals are never modified; moves are exclusive, verified and undoable; nothing is deleted except by explicit trash.
- Schema changes are additive only. `edit_lineage`, `workbench_origins` and the board tables keep their rows.
- Pre-D65 named Workbenches keep working unchanged: they already are workspaces.
- Filmstrip and thumbnail scheduler untouched; the board's decode lane yields to visible filmstrip work.
- No regression (D56): every edit that works today (including cross-drive edits and Folder only export) still works after the change.

## Risks

- **Changing D65 again so soon.** Keep the slices small and test each one on a copy of the real Work folder before the next.
- **Many workspaces.** File watches grow with folders (about 4 per workspace). Phase 4 measures this with 1,000 workspaces, and watches only open workspaces if the count is too high.
- **Odd names.** Stems that are invalid, very long, or match a stage name get cleaned and numbered.
