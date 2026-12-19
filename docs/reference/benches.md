# Benches, Versions and the Table

How pictures are gathered, edited into versions and sorted (D69, D70 in `product.md`; the Table itself is D50–D58). The earlier Edit Bench, workspaces and Send Home (D51, D65–D67) are retired; their specification is in git history as `docs/reference/workbenches.md`.

## The three ideas

- **A picture and its versions.** A picture stays in its folder. Its untouched original and every other take on it (a crop put aside, an upscale, a file from another program) belong to it, in `Pictures/Sharpr Originals/` or, when linked, wherever the linked file is.
- **A bench** is a named list of pictures. The files can be anywhere; nothing is moved or copied. Use one to sort by hand: on the Table, in Edit, in Compare.
- **A saved search** keeps words and filters under a name. Opening it runs the search again over the whole library.

## Benches

- The sidebar lists benches flat, in one section. A bench is a row in `collections` with its members in `bucket_members`: the buckets of earlier versions, under their old ids. Code still says `bucket` (`src/buckets.rs`); the screen never does. Buckets that were inside others came out once, after a backup (`backups/before-flat-benches-…`); each keeps exactly the pictures it showed (`buckets::flatten`).
- Membership follows the picture's content, so it survives moves and renames made outside Sharpr.
- **Undecided** is automatic and first in the list. It holds every picture with a version still to choose or drop, shows only while there are any, and cannot be renamed, deleted or added to. Its members come from the vault's records, never from the database. A version the user linked counts as decided; results of a batch wait in Review instead.
- **Delete** on a bench takes pictures off it, with Undo. On Undecided it settles their versions and keeps them. **Shift+Delete** moves files to the trash, on a bench too. Away from a bench, Delete is the trash.
- Dragging or pasting onto a bench adds membership only.
- A whole, unfiltered bench opened on the Table keeps its layout (`bench_boards`, `bench_piles`, `bench_layouts`, keyed by the bench's id and the picture's path). Undecided keeps one too. Folders, searches, filtered benches and selections open session boards.

## Versions

- The row under the picture in Edit shows the original, what is in the folder, and every other version. Clicking one shows it; the folder changes only with **Use this version**.
- A version's bytes are **kept** (a file in the picture's vault folder) or **linked** (a file elsewhere, never moved, never deleted by removing the version). Its standing is `Decided`, `Undecided`, `Review` or `Dropped`. `record.json` in the vault folder is the truth, not the database.
- Where versions come from: **Keep as version**; an AI preset; a program opened from the panel, whose every save becomes a version (also one made while Sharpr was closed); a file dropped on the row or added with **Add a file…**; **Link as Version of…** on any picture.
- For a single picture choose **Edit → AI tools**. Results stage privately under `~/.cache/sharpr/staged/` (zero writes to library folders or `Pictures/Sharpr Originals/`), can feed the next preset, and are cleaned up automatically when discarded or closed (with orphaned crash files swept at startup). **Use this version** saves in place with Undo, **Keep as version** saves to the vault, and **Save to Folder…** publishes a separate copy through the library picker. **Remove version** drops a staged result. Leaving with staged results asks before discarding them.
- The batch AI queue is a file beside the originals, so a batch continues after a restart. One picture is on the server at a time. Results of several pictures wait in **Review**, a name of its own in the receipt line. **K** keeps, **X** drops, and nothing in the folders changes before **Save kept**, which one Undo takes back.
- While Edit is open, the library pass after a folder change (fingerprints, visual index) waits until it closes (`roots_changed`).

## The Table

**Canvas.** Pointer-anchored zoom (5–400%), Fit, zoom to a pile, minimap. `Ctrl`+drag pans from anywhere; dragging empty space and the middle button also pan; `Shift`+drag lassos. Dropping a card on a card or pile **stacks them into a pile**; it never links versions (D70). `Space` peeks at full resolution. Thumbnails sharpen with the zoom (160 → 512 → up to 1600 px, under a memory cap); when more cards are visible than the cache holds, they draw as tinted placeholders.

**Piles** belong to their board. A bench is made from one only through **Save Pile as Bench…**, as a copy. A bench opened for the first time is grouped by similarity from the stored vectors, sometimes with a suggested label (`~ Mountain dawn`), shown only above a confidence margin and never over the user's title. Every change the user makes wins over regrouping. **Auto-Group** touches loose cards only. **Explode** dissolves piles. All of it undoes.

**Arrived.** Pictures the saved layout doesn't know wait in the tray at the top right. Files deleted outside leave quietly.

**Saving.** The board is read off the GTK thread and written in one SQLite transaction, 0.7 s after the last edit and on leaving and quitting. A read-only or failing database shows one notice and the board goes on in memory. A board row means the bench was arranged before, so first-open grouping never runs twice. Edits made while a saved layout loads stay in the session and the saved layout is kept.

**Coming and going.** `Alt+T` takes two or more selected pictures, else the place shown. `Esc` restores Browse as it was. Compare returns to the same camera with the survivors selected. A session board waits until another opens or Sharpr quits. `Ctrl+Z` undoes layout only; a file action's Undo is on its receipt. Rename rewrites the layout history; a trashed card restored by Undo returns to its pile.

## Guardrails

- No change degrades speed or abilities (D56); see `parity-checklist.md` and the baselines in `development.md`.
- The canvas is one GTK4 widget drawing through `GtkSnapshot` with a spatial index. Its decode lane **yields to the filmstrip**, whose scheduler is wrapped, never rewritten. Its textures are freed on exit.
- The tables of the old Edit Bench (`workbenches`, `workbench_*`, `edit_lineage`) stay. Nothing adds rows, but the ones that name files still follow renames. The folders it made are ordinary folders now; Sharpr neither moves nor cleans them.
- Schema changes are additive, with a verified backup before any migration.
- One process per data directory (`sharpr.lock`).
- Suggested pile labels are not tags (D54). Grouping and labels work offline.
