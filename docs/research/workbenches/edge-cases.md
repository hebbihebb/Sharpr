> Research input to `docs/reference/workbenches.md` (December 8, 2026, Gemini 4 Neon). Adversarial scenarios and test plan; the reference doc and ROADMAP briefs win where they differ.

# Sharpr Workbenches & Table Mode — Adversarial Edge-Case & Failure Analysis

*Adversarial test review of `docs/reference/workbenches.md` (D50–D56) against Sharpr's actual codebase (`upgrade.rs`, `file_jobs.rs`, `file_ops.rs`, `root_watch.rs`, `library_index/`, `buckets.rs`, `thumbnails/`, `wallslaed.rs`, `compare_controller.rs`, `model/walk.rs`), `product.md`, `architecture.md`, `AGENTS.md`, and `ROADMAP.md` items 46–50.*

**Severity Key**
- **S1 — Critical:** Data loss, silent overwrite, corrupted DB/buckets, broken Undo, or irreversible user-work loss.
- **S2 — High:** Silent wrong behaviour, orphaned links/buckets, main-thread freeze/OOM, or core workflow dead-end.
- **S3 — Medium:** Confusing/misleading UX, stale UI state, resource/memory leak, or noisy regressions.
- **S4 — Low:** Minor layout cramping, edge cosmetic glitch, or rare non-destructive surprise.

---

## Group A — Schema Migration, Persistence & Multi-Process Concurrency

### A1. [S1] Blind `USER_VERSION = 3` bump stamps unmigrated v1/v2 databases in `open_at()` or `migrate_bucket_membership()`
- **Setup and steps:** User upgrades from Sharpr 0.5.0 with an existing v1 (pre-bucket-membership) or v2 (`library-index.sqlite`) database and launches the item 46 build.
- **What could go wrong:** In `library_index/mod.rs:21,146-151` and `library_index/identity.rs:544`, both `open_at()` and `migrate_bucket_membership()` currently stamp the single shared constant `USER_VERSION`. If `USER_VERSION` is bumped to `3` without splitting `BUCKET_MEMBERSHIP_VERSION = 2` and `WORKBENCH_VERSION = 3`, a v2 DB gets stamped v3 inside `open_at()` before backup/migration runs, or a v1 DB gets stamped v3 by bucket migration without Workbench tables—and legacy `schema_meta.schema_version` already reads `"3"` (`library_index/mod.rs:18`).
- **Required behaviour:** Split constants (`PRE_MEMBERSHIP_VERSION = 1`, `BUCKET_MEMBERSHIP_VERSION = 2`, `WORKBENCH_VERSION = 3`). Never stamp v3 until the pre-migration backup is verified (row counts of `collections`, `bucket_members`, `collection_items`), the v3 tables are created, and all checks pass in one transaction (`workbenches.md` Guardrails; `AGENTS.md` User data survives). Older builds refuse v3 via `db_version::ensure_not_newer` untouched.
- **Test:** Unit (`library_index`): fixtures for v1 (unmigrated), v2 (migrated), v3 (current), and v4 (future); assert v1→v2→v3 preserves exact row counts, v4 fails read-only without mutating file mtime/bytes, and interrupted v2→v3 leaves `user_version == 2`. **Owner: Item 46.**

### A2. [S1] Disk full (`ENOSPC`) during pre-migration backup or WAL checkpoint
- **Setup and steps:** `~/.local/share/sharpr/` resides on a filesystem with 2 MB free while `library-index.sqlite` is 18 MB. User launches Sharpr with the v3 migration.
- **What could go wrong:** Copying `library-index.sqlite` into `backups/before-workbench-v3-<time>/` fails halfway with `ENOSPC`. If the partial backup isn't deleted or the error is ignored, the migration either runs without a valid backup or leaves an 18 MB junk file filling the disk further, locking out subsequent writes.
- **Required behaviour:** Verify backup file integrity and exact member counts before opening the write transaction (`AGENTS.md`; `buckets::back_up_members` pattern). On any backup failure, delete the incomplete backup directory, leave `library-index.sqlite` at v2 untouched, keep Workbench/bucket writes disabled, and show a clear error (`architecture.md` Migration).
- **Test:** Unit (`library_index`): inject a failing/truncated backup writer (simulated `ENOSPC`) on a v2 fixture; assert `user_version` stays `2`, partial backup dir is removed, all bucket/tag rows are intact, and browsing still works read-only. **Owner: Item 46.**

### A3. [S1] Two Sharpr processes sharing `~/.local/share/sharpr/` (e.g., native build + Flatpak, or old binary open during upgrade)
- **Setup and steps:** User has Sharpr (native v2 or v3) open on Workspace 1, and launches a second instance (e.g. Flatpak or a second binary with isolated app ID / `--gapplication-service` mismatch). Both open `~/Pictures/Work/Vestrahorn/` in Table Mode, or one upgrades v2→v3 while the old v2 process holds an open `r2d2` connection.
- **What could go wrong:** SQLite WAL/rollback locking returns `SQLITE_BUSY` mid-layout-save or mid-Send-Home; worse, an already-open v2 process bypassed `ensure_not_newer` at startup and keeps mutating `bucket_members` with v2 assumptions, or two v3 instances overwrite each other's `workspace_piles` with last-writer-wins, silently discarding one window's sorting.
- **Required behaviour:** *Design silent.* Proposed rule: acquire an exclusive advisory lockfile (`flock` on `~/.local/share/sharpr/.library.lock`) per data directory on startup (or refuse write mode with a plain notice if another Sharpr process holds the same data dir); additionally set SQLite `busy_timeout` and check `PRAGMA user_version` inside write transactions if needed. Never corrupt user data (`AGENTS.md`).
- **Test:** Unit (`library_index`): open two `LibraryIndex` handles / simulated processes against one temp data dir; assert the second process either cleanly defers to the primary instance or refuses concurrent writes with zero DB corruption. **Owner: Item 46.**

### A4. [S1] Power loss (`SIGKILL`) mid-migration or during a 4,000-card layout save
- **Setup and steps:** User triggers `Auto-Group` or `Tidy` on a large Workbench, triggering the debounced 500 ms persistence write to `workspace_piles` and `workspace_card_layouts`; kernel kills the process mid-transaction.
- **What could go wrong:** Non-atomic per-row commits leave half the cards referencing deleted `pile_id`s, duplicate `(x, y)` coordinates, or empty orphan piles; or a half-written rollback journal fails to recover cleanly.
- **Required behaviour:** Every layout persistence flush and migration runs in a single `IMMEDIATE` SQLite transaction with `PRAGMA foreign_keys = ON` and `synchronous = NORMAL/FULL`. On restart after crash, either the entire previous board state or the entire new board state loads intact (`AGENTS.md`; D54 persisted edits win).
- **Test:** Unit (`library_index`): write a multi-pile layout update that injects a failure halfway through the batch; assert the transaction rolls back cleanly and the prior layout + pile count are 100% unchanged. **Owner: Item 50.**

### A5. [S2] Read-only `~/.local/share/sharpr/library-index.sqlite` or full disk during Table Mode editing
- **Setup and steps:** Disk fills up while user is dragging cards in Table Mode (`~/.local/share/sharpr/` has 0 bytes free, or file permissions became `0444`).
- **What could go wrong:** The 500 ms debounced layout auto-save fails silently on every drag, making the user believe their 20 minutes of sorting is saved—until they close Sharpr and lose everything; OR it pops a modal error dialog every 500 ms, making the UI unusable.
- **Required behaviour:** *Design silent.* Proposed rule: on a layout save error, show a single non-repeating persistent warning banner in the Table Mode bar (`"Layout couldn't be saved (disk full or read-only) · Retry"`), keep the in-memory layout alive, retry on user click or next edit, and warn before exiting Table Mode while unsaved changes exist.
- **Test:** Unit + GTK off-screen: make the temp DB read-only while Table Mode is open, move a card; assert one deduplicated warning appears, no freeze/spam occurs, and restoring write permission + Retry persists the layout. **Owner: Item 50.**

---

## Group B — Workbenches, Folders & Send to Work (Item 46)

### B1. [S1] Cross-filesystem Send to Work (e.g., `/mnt/Sparta/Wallpapers/a.jpg` → `~/Pictures/Work/a/originals/a.jpg` or USB drive)
- **Setup and steps:** User has two library roots (D41): Root 1 is `~/Pictures` (SSD, `dev A`) and Root 2 is `/mnt/Sparta/Wallpapers` (second drive or USB stick, `dev B`). User selects `Vestrahorn.jpg` on `dev B` and presses `Ctrl+Shift+W` (Send to Work).
- **What could go wrong:** `workbenches.md` specifies Send to Work is a **move** into `~/Pictures/Work/<name>/originals/`. `file_ops::rename_no_replace` (`file_ops.rs:56`) uses `renameat2`, which fails with `EXDEV` across devices. A naive fallback to `copy + remove_file` risks deleting the original if the copy isn't fsynced/verified, or leaving half-copied files on `ENOSPC`, or breaking `relocate_file`'s atomic transaction (`identity.rs:179`).
- **Required behaviour:** *Design silent (D49 explicitly skipped cross-drive pairs, `workbenches.md` does not say what D51/D52 do across devices).* Proposed rule: either (a) reject cross-device moves with a clear message (`"On another drive; Send to Work only moves within the same drive"`) matching D49, OR (b) implement verified `Pending` copy + fsync + byte-hash verification + exclusive publish + original-unlink-last with bucket/tag transaction and full rollback. Must never silently copy-and-leave-original or unlink an unverified copy (`AGENTS.md` Originals).
- **Test:** Unit (`file_jobs` / workbench service): simulate `EXDEV` between source root and `Work/` root; assert original bytes stay intact and behaviour matches the chosen rule (clean refusal or verified move + Undo). **Owner: Item 46.**

### B2. [S1] Folder substitution / symlink swap mid-Send-to-Work (TOCTOU attack / race)
- **Setup and steps:** User triggers Send to Work on `Wallpapers/Vestrahorn.jpg`. Between creating `~/Pictures/Work/Vestrahorn/originals/` and moving the file in, an external script/user replaces `originals/` with a symlink pointing to `/tmp/evil` or another mount (`/mnt/USB`).
- **What could go wrong:** `rename_no_replace` using lexical paths (`AT_FDCWD`) follows the symlinked directory component and moves the user's original outside the library or across mounts (`plan-critique.md` #1).
- **Required behaviour:** Pin the verified destination directory file descriptor (`openat` with `O_DIRECTORY | O_NOFOLLOW`, verify `st_dev` matches the enabled local root and `realpath` lies inside it) and execute `renameat2(src_dirfd, src_name, dst_dirfd, dst_name, RENAME_NOREPLACE)` (`workbenches.md` Guardrails; `ROADMAP.md` item 46). Reject symlinks and nested mounts.
- **Test:** Unit (`file_ops` / workbench service): inject a directory-to-symlink substitution hook before the move; assert the move aborts with an error and `Wallpapers/Vestrahorn.jpg` remains untouched and byte-identical. **Owner: Item 46.**

### B3. [S1] `~/Pictures/Work/` is outside the configured library roots, disabled, a symlink, or on a network mount
- **Setup and steps:** User's only configured library root in Sharpr is `~/Pictures/Wallpapers` (so `~/Pictures/Work` is a sibling outside all roots!), OR the user previously clicked "Disable Folder" on `~/Pictures/Work/`, OR `~/Pictures/Work` is a symlink to `~/Network/Gigabyte/Work` (NFS).
- **What could go wrong:** `workbenches.md` hardcodes `~/Pictures/Work/`. If Sharpr blindly writes there: (1) files vanish from Sharpr's library scope because `Work/` isn't under any enabled root; (2) disabled-folder invariant is violated (`AGENTS.md`); (3) `buckets::relink` hides all buckets of the moved original because it left the roots; (4) NFS hangs the worker (`root_watch.rs` skips remote roots).
- **Required behaviour:** *Design contradicts itself* (`workbenches.md` says `~/Pictures/Work/` AND "Enabled local roots only at first; symlinks, nested mounts and lossy paths are rejected; disabled folders are respected"). Proposed rule: `Work/` must live inside an enabled local library root (defaulting to `<first-local-root>/Work/` if `~/Pictures/Work/` is not inside an enabled local root, or prompting once to choose/enable a local Work folder). If the configured `Work/` is disabled, symlinked, or remote, refuse Send to Work with an explicit explanation and never write to it (`AGENTS.md`).
- **Test:** Unit + GTK off-screen: configure root as `<tmp>/Wallpapers` (sibling `<tmp>/Work` outside root), disable `<tmp>/root/Work`, and symlink `<tmp>/root/Work -> <tmp>/elsewhere`; assert Send to Work refuses or prompts cleanly and touches zero files. **Owner: Item 46.**

### B4. [S1] Send to Work on a file whose `originals/` target path is occupied by a file, symlink, or retained bucket/tag tombstone
- **Setup and steps:** User adds `Wallpapers/sunset.png` into existing Workbench `Work/Iceland/` which already contains `originals/sunset.png` (from another folder), OR `originals/sunset.png` was deleted months ago while still having legacy rows in `tags.sqlite3` or `bucket_members`.
- **What could go wrong:** `LibraryIndex::relocate_file` (`identity.rs:157`) rejects any destination path retained by `bucket_members` or `tags`. Without collision suffixing in `originals/` (like `file_jobs::move_into` lines 311–329), Send to Work either fails cryptically or overwrites the existing `originals/sunset.png`.
- **Required behaviour:** Pick the next free non-colliding filename in `originals/` (checking `symlink_metadata`, `retains_bucket_path`, and `tags_for_path_checked`) using `rename_no_replace`, and record the *actual* collision-resolved destination path in SQLite (`workbenches.md` Guardrails; `architecture.md` Tags).
- **Test:** Unit (`file_jobs`): pre-populate `Work/Iceland/originals/sunset.png` (and a second case with only a retained tag/bucket row at that path); assert Send to Work lands at `originals/sunset (copy).png`, leaves existing files untouched, and Undo restores the exact original path. **Owner: Item 46.**

### B5. [S1] Crash between filesystem move and SQLite commit during Send to Work (or `ENOSPC` on DB commit)
- **Setup and steps:** User clicks Send to Work on `Wallpapers/Vestrahorn.jpg`. The move to `Work/Vestrahorn/originals/Vestrahorn.jpg` succeeds, then SQLite `tx.commit()` fails (disk full) or the process crashes before committing the Workbench & `origin_folder` record.
- **What could go wrong:** `Wallpapers/Vestrahorn.jpg` is now inside `Work/Vestrahorn/originals/` with no `origin_folder` recorded, and if `relocate_file` rolls back the rename (`identity.rs:186-193`) while rollback fails (e.g., something else took the name), the user loses bucket membership and has no idea where the file went.
- **Required behaviour:** On SQLite commit failure, attempt to move the file back via `rename_no_replace` and restore tags (mirroring `relocate_file`); if rollback succeeds, report cleanly with file unchanged; if rollback fails (or after a hard crash), never delete the file—report its exact on-disk location so the user sees it in the hand-discovered Workbench (`ROADMAP.md` item 46; `AGENTS.md`).
- **Test:** Unit (`library_index` / workbench service): inject SQLite commit failure and double-failure (commit fail + occupied rollback path); assert bytes are never lost, errors report the real path, and DB remains consistent. **Owner: Item 46.**

### B6. [S2] User renames a Workbench folder by hand in Dolphin/Nautilus (`Work/Vestrahorn/` → `Work/Iceland-Trip/`)
- **Setup and steps:** User has a Workbench `Work/Vestrahorn/` with saved Piles, an `origin_folder` (`Wallpapers/`), and a sent-home wallpaper `Wallpapers/Vestrahorn-upscaled.png` linked to it. User renames the folder in Dolphin to `Work/Iceland-Trip/`.
- **What could go wrong:**
  1. `Work/Iceland-Trip/` is discovered as a brand-new Workbench; opening it in Table Mode runs first-open Auto-Group and wipes the user's carefully arranged Piles (which remain orphaned under the old path `Work/Vestrahorn/`).
  2. `Wallpapers/Vestrahorn-upscaled.png` loses its `Work: Vestrahorn ↗` link permanently (quietly hidden per `workbenches.md`), AND its `origin_folder` is forgotten.
  3. Worse: a week later, the user sends a *different* `Vestrahorn.jpg` to Work, which recreates `Work/Vestrahorn/`—and **path reuse** silently resurrects the old Workbench's orphaned Piles, `origin_folder`, and links onto the brand-new project!
- **Required behaviour:** Never let a newly created directory at a reused path inherit an unavailable Workbench's ID, Piles, or links (compare directory `(dev, ino)` or generate a fresh opaque `workspace_id`; `plan-critique.md` #2). Keep orphaned Workbench records intact (unavailable, never auto-deleted). *Design gap:* decide whether `(dev, ino)` matching inside `Work/` may auto-reattach a same-filesystem folder rename (no sidecar needed!), or require explicit reattachment.
- **Test:** Unit: rename a Workbench dir on disk, then create a new dir at the old path; assert the new dir gets a fresh `workspace_id` with zero inherited piles/links, and the old records are not silently corrupted or deleted. **Owner: Item 46 (and Item 50 for piles).**

### B7. [S2] `originals/` deleted or replaced by a regular file named `originals`
- **Setup and steps:** User opens Dolphin and deletes `Work/Vestrahorn/originals/` (or creates a plain text file `Work/Vestrahorn/originals` with no extension). Later in Sharpr, user adds another image to `Work/Vestrahorn` via Send to Work, or triggers Send Home (which wants to move a lingering original into `originals/`).
- **What could go wrong:** `create_dir_all(".../originals")` fails with `EEXIST`/`ENOTDIR` when a regular file named `originals` exists, or Send Home assumes `originals/` already exists and fails halfway through the two-way move after already moving the winner!
- **Required behaviour:** Preflight must check whether `originals` exists and is a real directory (not a symlink or regular file) BEFORE moving any file. If missing, create `originals/` cleanly; if occupied by a regular file or symlink, abort before moving anything with a clear message (`"Cannot create originals/: a file named 'originals' is in the way"`).
- **Test:** Unit (`file_jobs` / workbench service): run Send to Work and Send Home against (a) Workbench missing `originals/` and (b) Workbench with a regular file named `originals`; assert (a) recreates `originals/` and succeeds, (b) fails at preflight with zero files moved. **Owner: Items 46 & 47.**

### B8. [S2] User triggers Send to Work on an image ALREADY inside `~/Pictures/Work/` (or creates nested `Work/` inside a Workbench)
- **Setup and steps:** User is browsing `Work/Vestrahorn/upscaled/seedvr.png` (or viewing it via a whole-library search result!) and hits `Ctrl+Shift+W`. Or user creates `Work/ProjectA/SubProject/originals/` manually.
- **What could go wrong:** Sharpr creates `Work/seedvr/originals/seedvr.png`, ripping a variant out of its existing Workbench and setting its `origin_folder` to `Work/Vestrahorn/upscaled/`, creating circular Workbench links. Or recursive Workbench discovery treats both `Work/ProjectA/` and `Work/ProjectA/SubProject/` as separate overlapping Workbenches.
- **Required behaviour:** Only direct child folders of `Work/` are Workbenches (every deeper subfolder is a category/subfolder inside that Workbench, matching `workbenches.md` Concepts). Disable/refuse Send to Work for images already inside `Work/` (or explicitly offer "Move to another Workbench" without setting `origin_folder` to another Workbench).
- **Test:** Unit + GTK off-screen: invoke Send to Work on `Work/Vestrahorn/upscaled/a.png`; assert action is disabled or refuses with an explanation, and confirm `Work/A/B/` is discovered as 1 Workbench (`A`) with subfolder `B/`, not 2 Workbenches. **Owner: Item 46.**

### B9. [S2] Filename hazards: 250-byte stem (`NAME_MAX = 255`), non-UTF-8 / lossy path, stem `"originals"`, or hidden file `.foo.png`
- **Setup and steps:** User downloads a ChatGPT/ComfyUI image with a 245-byte filename, or a file containing invalid UTF-8 bytes (`0xFF`), or a file named `originals.png`, and presses `Ctrl+Shift+W` (Send to Work) and later `Ctrl+Shift+P` (Send Home with `-upscaled.png`).
- **What could go wrong:**
  1. `Work/<245-byte-stem>/` works, then `Send Home` appends `-upscaled (copy 2).png` → 266 bytes → `ENAMETOOLONG`!
  2. Non-UTF-8 paths are lossily converted via `path.to_string_lossy()` (`library_index/mod.rs` / `upgrade.rs:159`), corrupting the stored path string so SQLite lookups and Undo fail (`workbenches.md` explicitly says "lossy paths are rejected").
  3. A filename with leading dots or `/` or trailing spaces breaks folder creation or gets skipped by `model::walk::is_hidden`.
- **Required behaviour:** Explicitly reject non-UTF-8 (`path.to_str().is_none()`) paths at the Workbench boundary before touching disk (`workbenches.md` Guardrails; item 24 deferred). Clamp auto-generated Workbench folder names and Send Home stems cleanly to UTF-8 char boundaries well under 255 bytes (e.g., ≤ 180 bytes) leaving room for `-<suffix> (copy N).<ext>`. Sanitize leading dots in generated Workbench names.
- **Test:** Unit: test Send to Work + Send Home on a 250-byte UTF-8 filename (including multi-byte emoji/Icelandic `æ`/`þ`), a non-UTF-8 `OsString` path, and `.leadingdot.png`; assert byte-safe truncation (never panicking mid-UTF-8 char) and explicit rejection of lossy paths. **Owner: Items 46 & 47.**

### B10. [S2] Multi-image Send to Work from a Bucket or Search spanning 3 different folders
- **Setup and steps:** User opens Bucket `Needs Upscale` containing `Wallpapers/a.jpg`, `Nature/b.jpg`, and `Downloads/c.png`. Selects all 3 and presses `Ctrl+Shift+W`.
- **What could go wrong:** `workbenches.md` says "moves the original into `~/Pictures/Work/<image-name>/originals/` (or into an existing Workbench) and remembers its origin folder." If Sharpr stores only ONE `origin_folder` per Workbench, adding 3 images from 3 folders into one shared Workbench loses the true origin folders of `b.jpg` and `c.png`—so Send Home later dumps `c`'s winner into `Wallpapers/` instead of `Downloads/`! Conversely, if it blindly creates 3 separate Workbenches when the user wanted a batch, or crashes on duplicate stems (`Nature/sky.jpg` + `Downloads/sky.jpg`), workflow breaks.
- **Required behaviour:** Store `origin_folder` (and original path/fingerprint) **per source file** in the Workbench (`workspace_files`), not just once on the Workbench row. In the Send to Work sheet for N > 1 images, make the choice clear: one shared Workbench (named by user) or one Workbench per image, handling colliding filenames in `originals/` cleanly.
- **Test:** Unit (`library_index` / workbench service): send 3 images from 3 distinct folders (including two named `sky.jpg`) into one Workbench; assert each retains its exact `origin_folder` and Undo restores all 3 to their original folders. **Owner: Item 46.**

### B11. [S2] Undo of Send to Work after external tool already created files inside the new Workbench
- **Setup and steps:** User sends `Wallpapers/Vestrahorn.jpg` to Work (`Work/Vestrahorn/originals/Vestrahorn.jpg`). Within 5 seconds, user (or an automated script) saves `Work/Vestrahorn/upscaled/test.png`, OR user renamed `originals/Vestrahorn.jpg`, OR another file appeared at `Wallpapers/Vestrahorn.jpg`. User clicks **Undo** on the Send to Work toast.
- **What could go wrong:** Naive Undo runs `remove_dir_all("Work/Vestrahorn")`, permanently deleting `upscaled/test.png`! Or Undo overwrites the new `Wallpapers/Vestrahorn.jpg`.
- **Required behaviour:** Undo of Send to Work moves the original back via `rename_no_replace` (failing safely if `Wallpapers/Vestrahorn.jpg` is now occupied or if `originals/Vestrahorn.jpg` moved/changed). It may remove `originals/` and `Work/Vestrahorn/` **only if they are completely empty** (`std::fs::remove_dir`, NEVER `remove_dir_all`!). Never delete any file (`workbenches.md` Guardrails).
- **Test:** Unit (`file_jobs`): place an extra file in `Work/Vestrahorn/upscaled/keep.png`, then run Undo Send to Work; assert `Vestrahorn.jpg` returns to `Wallpapers/`, `keep.png` survives untouched, and a second test where `Wallpapers/Vestrahorn.jpg` is occupied refuses Undo without overwriting. **Owner: Item 46.**

### B12. [S3] Symlink loop or symlinked image inside a hand-made Workbench
- **Setup and steps:** User (or a ComfyUI script) places a symlink `Work/Project/ref.png -> ~/Pictures/Wallpapers/precious.png` and a directory symlink `Work/Project/loop -> ..` inside a Workbench.
- **What could go wrong:** Recursive Workbench listing loops infinitely (hanging worker/OOM) or lists `ref.png`; then user presses `Delete` or `Send Home` on `ref.png`, trashing or moving the symlink/target unexpectedly.
- **Required behaviour:** Workbench recursive walks reuse `model::walk::may_descend_into` (never following directory symlinks, staying on one `st_dev`) and skip file symlinks (`file_type().is_file()` only, matching `root_watch.rs:150` and `workbenches.md` Guardrails).
- **Test:** Unit (`model::walk` / workbench scanner): create a Workbench with a circular dir symlink and a symlinked PNG; assert scan terminates immediately, lists 0 symlinked files, and stays within the Workbench's `st_dev`. **Owner: Item 46.**

---

## Group C — Send Home, Links, Buckets & Wallslæd (Item 47)

### C1. [S1] Original was ALREADY moved into `originals/` via Send to Work → Send Home forgets to transfer its Buckets and sends wrong path to Wallslæd!
- **Setup and steps:**
  1. `Wallpapers/Vestrahorn.jpg` is in Bucket `Favorites` and is a favourite in Wallslæd.
  2. User presses `Ctrl+Shift+W` (Send to Work): `relocate_file` moves `Vestrahorn.jpg` → `Work/Vestrahorn/originals/Vestrahorn.jpg` (`bucket_members.last_path` is now `Work/Vestrahorn/originals/Vestrahorn.jpg`; Wallslæd still remembers `Wallpapers/Vestrahorn.jpg`!).
  3. User upscales in SeedVR to `Work/Vestrahorn/upscaled/seedvr.png` and presses `Ctrl+Shift+P` (Send Home) → `Wallpapers/Vestrahorn-upscaled.png`.
- **What could go wrong:**
  1. **Bucket bug:** If Send Home calls `replace_identity` passing `original = Wallpapers/Vestrahorn.jpg` (the `origin_path`), `bucket_members` doesn't have a row at `Wallpapers/Vestrahorn.jpg` anymore (it moved to `originals/Vestrahorn.jpg` during Send to Work!), AND `originals/Vestrahorn.jpg` STILL EXISTS on disk so `by_print` (`identity.rs:270`: `&& !row.last_path.exists()`) skips it! Result: `Wallpapers/Vestrahorn-upscaled.png` gets **ZERO buckets**, while the retired original in `originals/` keeps `Favorites`!
  2. **Wallslæd bug:** Conversely, if Send Home passes `original = Work/Vestrahorn/originals/Vestrahorn.jpg` to `wallslaed::relink`, Wallslæd receives `(Work/Vestrahorn/originals/Vestrahorn.jpg, Wallpapers/Vestrahorn-upscaled.png)` — which doesn't match Wallslæd's key (`Wallpapers/Vestrahorn.jpg`), silently dropping the user's favourite/ban!
- **Required behaviour:** Track BOTH `origin_path` (`Wallpapers/Vestrahorn.jpg`) and `retired_original_path` (`Work/Vestrahorn/originals/Vestrahorn.jpg`). On Send Home: (1) transfer bucket rows from *both* `retired_original_path` and `origin_path` (plus the winner's old path) to `placed`, leaving the retired original out of those buckets (with full `removed_rows`/`added_rows` captured for Undo); (2) send `(origin_path, placed)` to Wallslæd `Relink` (and `(placed, origin_path)` on Undo)! (D52).
- **Test:** Unit + integration (`upgrade` / `file_jobs` / `buckets`): full round trip Send to Work (`Wallpapers/a.jpg` in bucket `Fav`) → add upscale → Send Home → assert `Wallpapers/a-upscaled.png` is in `Fav`, `originals/a.jpg` is NOT in `Fav`, Wallslæd received `(Wallpapers/a.jpg, Wallpapers/a-upscaled.png)`, and Undo reverses both buckets and Wallslæd! **Owner: Item 47.**

### C2. [S1] Crash or `ENOSPC` / SQLite failure between Move 1 (winner → `Wallpapers/`), Move 2 (original → `originals/`), and DB commit
- **Setup and steps:** Manual Workbench where `Wallpapers/Vestrahorn.jpg` is still in `Wallpapers/`. User clicks Send Home on `Work/Vestrahorn/upscaled/seedvr.png`.
  - Case A: Move 1 succeeds (`Wallpapers/Vestrahorn-upscaled.png` exists), Move 2 fails (permission error or `Wallpapers/Vestrahorn.jpg` was locked/removed externally).
  - Case B: Both moves succeed, then SQLite `tx.commit()` fails (DB locked or disk full).
  - Case C: `SIGKILL` occurs right after Move 1.
- **What could go wrong:**
  - In Case A, if rollback of Move 1 isn't performed, both winner and original sit in `Wallpapers/` with no link.
  - In Case B, if Sharpr retries by re-running the whole Send Home job, it fails because `seedvr.png` is already gone from `upscaled/`, OR creates a duplicate; if it rolls back blindly when rollback fails, files end up split without telling the user.
- **Required behaviour:** Preflight checks both files' stamps, same `st_dev`, writable `origin_folder` AND writable `originals/` before moving anything. If Move 2 fails, roll back Move 1 via `rename_no_replace`. If both moves succeed and **only the SQLite commit fails**, keep the completed files safely in place (or cleanly roll back if possible—note `ROADMAP.md` item 47 explicitly mandates: *"a database failure after the move (retry links without moving again)"*!), report where the winner landed, and expose a **Retry linking** action that records the SQLite link + bucket transfer for those exact verified paths/fingerprints without moving files again (`plan-critique.md` #1; `ROADMAP.md` item 47).
- **Test:** Unit (`file_jobs` / workbench service): inject faults at Move 1, Move 2, and DB commit; verify rollback on Move 2 failure, and verify DB-failure recovery links the already-moved winner + buckets on retry with zero extra file moves and byte-identical files. **Owner: Item 47.**

### C3. [S1] Undo of Send Home after an external edit, rename, or new file at the vacated spot
- **Setup and steps:** User completes Send Home (`upscaled/seedvr.png` → `Wallpapers/Vestrahorn-upscaled.png`; `Wallpapers/Vestrahorn.jpg` → `Work/Vestrahorn/originals/Vestrahorn.jpg`). Before clicking Undo:
  - Case A: User opens `Wallpapers/Vestrahorn-upscaled.png` in Krita and saves edits to it.
  - Case B: Another process writes a new file at `Work/Vestrahorn/upscaled/seedvr.png` or `Wallpapers/Vestrahorn.jpg`.
  - Case C: User deletes `Work/Vestrahorn/upscaled/` in Dolphin.
  User clicks **Undo** on the Send Home toast.
- **What could go wrong:**
  - Case A: Undo silently moves the Krita-edited file back into `Work/` or fails with a misleading error, or overwrites/loses the edit.
  - Case B: Undo moves winner back, then fails to move original back because `Wallpapers/Vestrahorn.jpg` is taken — leaving a half-undone state with inconsistent buckets and `workspace_links`!
  - Case C: `rename_no_replace` fails with `ENOENT` because `upscaled/` is gone.
- **Required behaviour:** Preflight Undo BEFORE moving either file: verify (1) both current files exist and check if either's `(size, mtime)` changed since Send Home (if edited outside, warn/refuse rather than silently reversing an edited file—or ask; *design silent*, propose refusing with `"<file> changed since it was sent home; Undo cancelled"`), (2) both destination paths are free (`symlink_metadata().is_err()`), and (3) both destination parent directories exist (recreating an empty missing `upscaled/` only if safe, or failing cleanly at preflight). If Step 2 of Undo still fails, roll back Step 1 so Undo is all-or-nothing (`upgrade::undo` pattern; D52).
- **Test:** Unit (`file_jobs`): test Undo Send Home under Cases A, B, and C; assert no file is ever overwritten, no half-undone DB/disk split occurs, and edited bytes are preserved. **Owner: Item 47.**

### C4. [S1] Identical bytes in three places during Send Home & bucket transfer
- **Setup and steps:** Identical bytes (`FP_ORIG`) exist in 3 folders: `Wallpapers/Vestrahorn.jpg`, `Archive/Vestrahorn_copy.jpg`, and `Work/Vestrahorn/originals/Vestrahorn.jpg` (user copied it manually before Send Home). `Favorites` bucket holds `Wallpapers/Vestrahorn.jpg` (`FP_ORIG`). User triggers Send Home on `Work/Vestrahorn/upscaled/seedvr.png` (`FP_NEW`).
- **What could go wrong:**
  1. `Wallpapers/Vestrahorn.jpg` moves into `originals/` (colliding with existing `originals/Vestrahorn.jpg` → `originals/Vestrahorn (copy).jpg`).
  2. Bucket `Favorites` replaces `Wallpapers/Vestrahorn.jpg` with `Wallpapers/Vestrahorn-upscaled.png` (`FP_NEW`). What about `Archive/Vestrahorn_copy.jpg`? If `Favorites` had a separate row for `Archive/Vestrahorn_copy.jpg` or only one row with `FP_ORIG`, `replace_identity` (`identity.rs:266`) might either drop `Archive`'s membership OR leave `FP_ORIG` in `Favorites` so `originals/Vestrahorn.jpg` still shows up in `Favorites` via fingerprint match (`buckets::resolve` line 155)!
  3. Worse: `buckets::relink` sees 2 copies of `FP_ORIG` (`Archive/` and `originals/`) and behaves differently than with 1 copy.
- **Required behaviour:** Document and enforce exact rule: Send Home transfers bucket rows specifically attached to the retired original instance (`origin_path` / `retired_original_path`) to `placed` with `FP_NEW`; it does NOT silently delete distinct user bucket rows explicitly pointing to `Archive/Vestrahorn_copy.jpg`. If `originals/` already holds an identical-byte copy, still move via non-colliding name (never delete!) so Undo remains exact (`workbenches.md` Guardrails; `ROADMAP.md` item 47).
- **Test:** Unit (`buckets` / workbench service): fixture with identical bytes in `Wallpapers/`, `Archive/`, and `Work/.../originals/`; assert Send Home does not delete any copy, updates `Wallpapers/`→`placed` bucket cleanly, leaves `Archive/` untouched, and Undo restores exact prior rows. **Owner: Item 47.**

### C5. [S1] Winner sent home twice (upgrading a previous winner from the SAME Workbench)
- **Setup and steps:**
  1. Day 1: User sends `Vestrahorn.jpg` to Work → upscales `seedvr_v1.png` → Send Home → `Wallpapers/Vestrahorn-upscaled.png` (linked to `Work/Vestrahorn`, `originals/Vestrahorn.jpg`).
  2. Day 2: User clicks `Work: Vestrahorn ↗`, runs a better upscale `seedvr_v2.png` in `upscaled/`, and presses `Ctrl+Shift+P` (Send Home) on `seedvr_v2.png`.
- **What could go wrong:**
  1. `Wallpapers/Vestrahorn-upscaled.png` already exists! Naive collision naming writes `Wallpapers/Vestrahorn-upscaled (copy).png` right beside `Vestrahorn-upscaled.png` — recreating the exact near-duplicate-in-Wallpapers problem Workbenches were invented to eliminate (and immediately firing the near-duplicate warning!).
  2. Buckets and Wallslæd favourites are currently on `Vestrahorn-upscaled.png`, NOT on `originals/Vestrahorn.jpg` — so `seedvr_v2.png` arrives in `Wallpapers/` with ZERO buckets and no Wallslæd favourite!
  3. Two `workspace_links` rows now point to the same Workbench & original, or the first link is silently overwritten.
- **Required behaviour:** *Design silent!* Proposed rule: when Send Home detects an existing live sent-home winner from the same Workbench/original still in `origin_folder`, the Send Home sheet explicitly offers **Replace previous winner (moves `Vestrahorn-upscaled.png` into `Work/Vestrahorn/` & transfers buckets + Wallslæd)** (default) or **Keep both in Wallpapers/** (adds a second independent link with a unique name). Never silently leave an unwanted duplicate or silently drop buckets.
- **Test:** Unit + GTK off-screen: Send Home winner #1, then Send Home winner #2 from the same Workbench; verify both "retire previous winner to Workbench" and "keep both" paths, bucket transfer, Wallslæd relink pairs, and Undo. **Owner: Item 47.**

### C6. [S2] Concurrent Send Home / double-click `Move & Link` or sending 2 winners rapidly
- **Setup and steps:** User selects `seedvr_a.png`, opens Send Home, double-clicks `[Move & Link]`, OR queues Send Home on `seedvr_a.png` and immediately triggers Send Home on `seedvr_b.png` from the same Workbench before Job 1 finishes on the `file-jobs` thread.
- **What could go wrong:**
  1. Double-click queues two identical Send Home jobs: Job 1 succeeds, Job 2 fails with a scary error (`file_jobs_pending` must block duplicate submissions, `architecture.md:59`).
  2. Two different winners targeting the same `origin_folder` & `original`: Job 2's preflight captured `original` in `Wallpapers/`, which Job 1 moved to `originals/`; Job 2 fails or races on `<stem>-upscaled.png` (`ROADMAP.md` item 47 explicitly requires testing concurrent sends!).
- **Required behaviour:** Register all involved paths (winner + original + destination) in `file_jobs_pending` immediately on submit so duplicate clicks are ignored. Because `file-jobs` runs serially, Job 2 re-runs preflight against live disk/DB state when its turn arrives, never overwrites Job 1's output (`rename_no_replace`), and cleanly handles the already-retired original or fails with an honest message (`architecture.md:59`).
- **Test:** Unit (`file_jobs`): submit two Send Home jobs targeting the same original/destination back-to-back on the `file-jobs` worker; assert zero overwrites, zero DB corruption, and deterministic outcome. **Owner: Item 47.**

### C7. [S2] D49 "Replace with upgrade" executed on a Workbench-linked wallpaper (and its Undo)
- **Setup and steps:** `Wallpapers/Vestrahorn-upscaled.png` has an active Workbench link to `Work/Vestrahorn`. Later, user selects `Downloads/Vestrahorn_8k.png` and runs D49 **Replace with upgrade**, replacing `Wallpapers/Vestrahorn-upscaled.png` (trashing it) with `Wallpapers/Vestrahorn-upscaled.png` (or `.webp`). Then user clicks Undo on D49.
- **What could go wrong:**
  1. Because the new file takes the exact same path `Wallpapers/Vestrahorn-upscaled.png`, a path-only link lookup falsely shows `Work: Vestrahorn ↗` on an unrelated 8K file from `Downloads/` (whose fingerprint doesn't match `published_fp`), OR deletes the Workbench link permanently so D49 Undo cannot restore it!
  2. Worse: what if the user runs D49 Replace using a file from *inside* `Work/Vestrahorn/` directly, bypassing Send Home?
- **Required behaviour:** Workbench link resolution MUST verify **both path and recorded fingerprint** (`plan-critique.md` #2; `ROADMAP.md` item 47). When D49 replaces a linked wallpaper with an outside file, leave the old link dormant (keyed to the trashed file's fingerprint, so the new file does not inherit a false link), and on D49 Undo the restored original file matches its fingerprint and its `Work: Vestrahorn ↗` link reappears automatically!
- **Test:** Unit (`upgrade` + workbench links): run `upgrade::replace` on a Workbench-linked wallpaper; assert the replacement does not falsely resolve to the old link, then run `upgrade::undo` and assert the restored wallpaper immediately resolves its `Work: Vestrahorn` link again. **Owner: Item 47.**

### C8. [S2] Send Home when `origin_folder` was deleted, renamed, disabled, or unmounted — OR in a hand-made Workbench with no recorded origin
- **Setup and steps:**
  - Case A: User sent `Wallpapers/Winter2026/a.jpg` to Work, then renamed `Winter2026/` to `Winter/` (or disabled it, or unplugged the USB root). User presses `Ctrl+Shift+P` (Send Home).
  - Case B: User manually created `~/Pictures/Work/ComfyBatch/` in Dolphin, generated 30 new wallpapers from scratch (no original ever existed), sorted them in Table Mode, picked one, and pressed `Ctrl+Shift+P`.
- **What could go wrong:** Send Home tries to move into a nonexistent or disabled directory, crashes, silently recreates the deleted folder `Wallpapers/Winter2026/`, or disables `Ctrl+Shift+P` completely on hand-made Workbenches so users can't move winners out!
- **Required behaviour:** *Design silent.* Proposed rule: when `origin_folder` is missing, disabled, unavailable, or unknown (hand-made Workbench), the Send Home sheet stays usable—it highlights the missing/unset destination and lets the user pick any enabled local folder (defaulting to the last used Send Home destination or root), skips the original-retirement step, and still records the Workbench link + Undo. Never silently recreate a deleted or disabled `origin_folder`.
- **Test:** Unit + GTK off-screen: invoke Send Home on (a) deleted `origin_folder`, (b) disabled `origin_folder`, and (c) hand-made Workbench with no `origin_folder`; assert zero writes to disabled/deleted paths and clean destination-picker fallback. **Owner: Item 47.**

### C9. [S2] Send Home target filename edited to match an existing file, the original's exact name, or a retained bucket/tag tombstone
- **Setup and steps:** In the Send Home sheet (`Filename: [ Vestrahorn-upscaled ] [.png]`), the user edits the name to `Vestrahorn` (matching `Wallpapers/Vestrahorn.png`, the original that is about to be moved to `originals/`!), OR edits it to `OtherWallpaper.png` (an unrelated file already in `Wallpapers/`), OR edits it to a name with a retained missing row in `tags.sqlite3` / `bucket_members`.
- **What could go wrong:**
  1. Editing to `Vestrahorn.png` when `Wallpapers/Vestrahorn.png` is the original being retired: Move 1 (`rename_no_replace`) fails with `EEXIST` unless it uses a hidden temporary name first (like `upgrade.rs:316-335` does when `placed == pair.original`)!
  2. Editing to `OtherWallpaper.png`: must never overwrite `OtherWallpaper.png`; must explain inline or pick a collision-free suffix.
  3. Editing to a retained tombstone path: `relocate_file` fails mid-operation unless preflight checked `retains_bucket_path` and `tags_for_path_checked`.
- **Required behaviour:** Mirror `upgrade.rs:316-335`: if the chosen final path equals the original currently sitting in `origin_folder`, stage the winner to a hidden `.sharpr-sending-<pid>-<n>` temp name in `origin_folder`, move the original to `originals/`, then atomically `rename_no_replace` temp → final. For any other existing file or retained bucket/tag path, show an inline D40 error under the filename field (or auto-suffix with preview) and never overwrite (`AGENTS.md`).
- **Test:** Unit (`file_jobs` / workbench service): Send Home with final path == `origin_path` (same extension `.png`), plus final path == unrelated existing file, plus retained tag tombstone; assert temp-swap succeeds cleanly with Undo, and collision cases never overwrite. **Owner: Item 47.**

### C10. [S2] Wallslæd not running, Wallslæd outdated (no `Relink`), or Wallslæd hung/frozen for 2 seconds on D-Bus
- **Setup and steps:**
  - Case A: Wallslæd is not running at all during Send Home.
  - Case B: Wallslæd is running but paused/frozen (e.g., hung main loop or `SIGSTOP`), causing `bus.call_sync(..., 2000)` (`wallslaed.rs:38-48`) to block for 2,000 ms.
  - Case C: User starts Wallslæd *after* Send Home, then clicks Undo.
- **What could go wrong:**
  - Case A: If treated as an error, Send Home rolls back or alarms the user (`workbenches.md` / D49 say it must never be fatal).
  - Case B: Because `wallslaed::relink` runs synchronously on the serial `file-jobs` thread (`file_jobs.rs:266`), a hung Wallslæd stalls every queued Rename/Trash/Undo for 2 seconds per Send Home!
- **Required behaviour:** Preserve D49 semantics (`NO_AUTO_START`, never fatal, quiet note on toast when undelivered). Keep Wallslæd IPC off the GTK thread and ideally with a tighter timeout or detached best-effort worker so a hung D-Bus peer never stalls subsequent `file-jobs` (Trash/Undo). On Undo, still send `(placed, origin_path)` best-effort.
- **Test:** Unit (`file_jobs` / `wallslaed`): test with `relink` returning `false` (not running) and slow/timeout mock; assert Send Home succeeds, files/DB/buckets commit immediately, and toast notes Wallslæd wasn't reached. **Owner: Item 47.**

### C11. [S3] D35 "Edits" buckets (`Edits › Cropped / Exported / Duplicated`) double-logging inside Workbenches
- **Setup and steps:** User has D35 enabled (default). Inside Workbench `Work/Vestrahorn/`, user makes 10 crops and 5 duplicates while preparing inputs for SeedVR/ComfyUI, then finishes and sends 1 winner home.
- **What could go wrong:** `concepts.md` proposed disabling D35 auto-buckets inside Workbenches, `plan-critique.md` #4 noted keeping D35 until owner approves, and `workbenches.md` is completely silent! Every temporary crop/duplicate inside `Work/` floods `Edits › Cropped` and `Edits › Duplicated` forever (and after Send Home or Trash, leaves noisy bucket rows).
- **Required behaviour:** *Design gap (needs user decision).* Proposed rule: do not auto-add files created inside `Work/` to D35 `Edits` buckets (the Workbench itself already groups them), while keeping D35 unchanged everywhere outside `Work/`.
- **Test:** GTK off-screen: Crop Copy inside a Workbench vs. inside `Wallpapers/`; assert behaviour matches the approved rule without breaking existing `edits_collect_originals_and_copies_in_buckets` parity test. **Owner: Item 46/47.**

### C12. [S3] Rapidly flipping through 200 wallpapers in `Wallpapers/` triggers main-thread hashing for the `Work: ... ↗` readout link
- **Setup and steps:** User holds down `Down Arrow` in the filmstrip inside `Wallpapers/` (500 wallpapers, 30 of which have Workbench links), scrolling at 20 images/second.
- **What could go wrong:** If checking the `Work: Vestrahorn (11) ↗` readout chip hashes the file or walks `Work/Vestrahorn/` synchronously on the GTK main thread to count `(11)` files, p95 input-to-viewer latency spikes far past the D56 baseline gate (`plan-critique.md` #2).
- **Required behaviour:** Resolve Workbench link presence and live file count strictly asynchronously on a worker using cached `(path, size, mtime)` fingerprints and a generation counter matching the active viewer selection; drop stale responses; never block GTK (`architecture.md` Threading; D56).
- **Test:** GTK off-screen + `tools/baseline.py`: rapid navigation across 200 images (30 linked) and compare p95 input-to-viewer and GTK stalls against item 41 baseline (within 5%, 0 stalls ≥ 50 ms). **Owner: Item 47.**

---

## Group D — Live Reconciliation, Outside Moves & Whole-Library Search (Item 48)

### D1. [S1] Krita / GIMP edits an image IN PLACE inside an open Workbench → missed by `root_watch`, stale filmstrip & Table textures, stale fingerprint
- **Setup and steps:** User has `Work/Vestrahorn/` open in Table Mode (and previously browsed it in the filmstrip). User opens `Work/Vestrahorn/upscaled/sky.png` in Krita, paints out an artifact, and hits `Ctrl+S` (in-place overwrite without rename, or atomic temp-rename).
- **What could go wrong:**
  1. `root_watch.rs:50-53` explicitly drops `gio::FileMonitorEvent::Changed` (`_ => return false`)! If Krita writes in place without emitting `ChangesDoneHint` (or on FUSE/certain editors), Sharpr never notices.
  2. Even when `root_watch` fires, `add_images_found_in_open_folder()` (`root_watch.rs:146-182`) only filters `index_of_path(path).is_none()` — it **never refreshes an already-listed path**!
  3. The filmstrip active memory cache (`model/library.rs`) is keyed by `PathBuf` only (not `(size, mtime_ns)`), so exiting Table Mode shows the old pre-Krita sky until restart!
  4. If the file was in a Bucket, `buckets::relink` (`buckets.rs:488-495`) checks if the old bytes exist elsewhere: if an identical pre-edit copy sits in `Archive/`, `relink` silently **moves the bucket membership away from the edited file to `Archive/`**!
- **Required behaviour:** Active Workbench reconciliation diffs recursive snapshots by `(rel_path, size, mtime_ns)` (waiting 300 ms for stamp stability on `Changed`/`ChangesDoneHint`). A stamp change at an existing `rel_path` keeps the card's `(x, y)` and Pile, invalidates all Table LOD tiers AND the filmstrip's active memory cache entry for that path, and queues re-fingerprinting (`workbenches.md`; `plan-critique.md` #3).
- **Test:** Unit + GTK off-screen: modify an open Workbench PNG's bytes in place (changing size and/or mtime); assert Table card stays in its Pile, refreshes its pixels, and exiting Table shows the updated thumbnail in the filmstrip. **Owner: Item 48 (and Item 49 cache invalidation).**

### D2. [S2] ComfyUI / SeedVR burst (200 images over 2 minutes) or rename storm starves fingerprinting & stalls GTK main thread
- **Setup and steps:** ComfyUI generates 200 PNGs into `Work/Vestrahorn/diffusion/` (1 every 0.5 s for 100 s), or a batch-rename script renames 500 files in 1 second inside `Work/Vestrahorn/`.
- **What could go wrong:**
  1. In `root_watch.rs:273`, `Path::is_dir` runs synchronously on the **GTK main thread** on every single `FileMonitor` event! 500 events/sec = 500 main-thread `stat()` syscalls.
  2. Every event calls `fingerprints.service.invalidate()` (`root_watch.rs:276`), cancelling any running fingerprint pass! During a 2-minute ComfyUI run, fingerprinting and visual indexing reset to zero every 0.5 s and **never complete** (and `LONGEST_WAIT = 10 s` triggers a full sidebar root rescan every 10 s!).
  3. In Table Mode, 200 cards flood the `Arrived` tray at once; if each arrival triggers an individual layout/DB write or decode burst, frame times blow past 16.6 ms.
- **Required behaviour:** Move `is_dir` classification off the GTK main thread. Coalesce active-Workbench reconciliation into a single cancellable worker diff (max ~1–2 Hz during bursts) that appends stable files to `Arrived` in batches without touching `library-index.sqlite` until placed, and avoid spamming full-library sidebar rescans when events stay inside an already-watched Workbench (`architecture.md` Filmstrip; D56).
- **Test:** GTK off-screen + bench: drop 200 PNGs at 10 ms intervals into an open Workbench in Table Mode; assert 0 GTK stalls ≥ 50 ms, pan/zoom p95 ≤ 16.6 ms, all 200 appear cleanly in `Arrived` once stable, and filmstrip baseline holds. **Owner: Item 48 & 49.**

### D3. [S2] External tool creates nested subfolders (`Work/Vestrahorn/upscaled/run_03/out.png`) in one step → missed by `FileMonitor`
- **Setup and steps:** User has `Work/Vestrahorn/` open in Table Mode. ComfyUI creates `Work/Vestrahorn/upscaled/run_03/` and immediately writes `out.png` inside it.
- **What could go wrong:** `root_watch::sync_root_monitors` (`root_watch.rs:189-284`) only installs monitors on folders already listed by the sidebar. Between `upscaled/` appearing and the debounced 1.5 s sidebar rescan installing a monitor on `upscaled/run_03/`, `out.png` is already written—so no event ever fires for `out.png` (`root_watch.rs` explicitly notes this gap in `architecture.md:61`), and `add_images_found_in_open_folder` isn't recursive!
- **Required behaviour:** Active Workbench reconciliation walks the Workbench recursively on a worker whenever *any* directory event hits the Workbench (and on focus return / explicit Refresh), installing monitors on newly discovered subfolders AND diffing all nested files so `upscaled/run_03/out.png` lands in `Arrived` reliably (`plan-critique.md` #3).
- **Test:** GTK off-screen: while `Work/Vestrahorn/` is open in Table Mode, run `create_dir_all(".../upscaled/run_03")` and write `out.png` immediately; assert `out.png` appears in `Arrived` without requiring a window focus bounce. **Owner: Item 48.**

### D4. [S2] External deletion of a dot-named Workbench subfolder (`Work/Vestrahorn/seedvr.v2/`) goes unnoticed
- **Setup and steps:** User has `Work/Vestrahorn/seedvr.v2/` containing 12 images open in Table Mode. User deletes `seedvr.v2/` in Dolphin.
- **What could go wrong:** `root_watch::is_relevant` (`root_watch.rs:50-58`) sets `appears = false` for `Event::Deleted`, so it does NOT call `is_dir`; `LibraryManager::is_image("seedvr.v2")` is `false`; therefore the deletion event is silently dropped! Twelve ghost cards stay on the canvas as broken/unreadable tiles until focus return or restart.
- **Required behaviour:** For the active Workbench's watched directories, treat `Deleted` / `MovedOut` of any non-hidden name without a known non-image extension (or any name matching a currently known subfolder in the Workbench snapshot!) as relevant, triggering worker reconciliation so the 12 cards leave quietly (`workbenches.md` Flow).
- **Test:** Unit (`root_watch` / workbench reconciler): delete `Work/Vestrahorn/seedvr.v2/` containing images; assert `is_relevant` / reconciler triggers and removes all 12 cards cleanly, dissolving any now-empty Piles. **Owner: Item 48.**

### D5. [S2] Half-written download (ChatGPT `.crdownload` → `.png`, or slow SeedVR PNG write) & clock skew / pre-1970 mtime
- **Setup and steps:**
  - Case A: SeedVR writes a 45 MB 4K PNG over 1.8 seconds directly to `Work/Vestrahorn/upscaled/out.png` (size grows continuously).
  - Case B: Browser writes `download.png.part` then renames to `download.png`.
  - Case C: File arrives from a camera/archive/USB with mtime in the year 1969 (`-86400` s) or year 2099 (future clock skew).
- **What could go wrong:**
  - Case A: Sharpr decodes `out.png` at 40% written, caches a permanent `"Unreadable"` error plate in Table Mode, and never re-decodes once the write finishes!
  - Case C: `thumbnails::cache::thumbnail_cache_path` (`thumbnails/cache.rs:18`) calls `modified.duration_since(UNIX_EPOCH).ok()?` — returning `None` for any pre-1970 mtime, silently disabling disk thumbnail caching forever; and future-skewed mtimes can break naive "elapsed since mtime > 300 ms" stability checks!
- **Required behaviour:** Measure stability using **monotonic `Instant::now()`** between two identical `(size, mtime_ns)` observations ≥ 300 ms apart (never `SystemTime::now() - mtime`!). If an initial decode fails while the file is fresh, retry automatically when `(size, mtime_ns)` changes. Handle pre-1970 mtimes gracefully (signed timestamp in cache key or fallback without breaking stability). Ignore `.part`/`.crdownload`/hidden partials (`workbenches.md`; `plan-critique.md` #3).
- **Test:** Unit: (a) stream-write a PNG in 3 chunks over 600 ms and assert it enters `Arrived` only after stabilizing and decodes cleanly; (b) file with mtime `1969-12-31` and `2099-01-01` both stabilize and display normally. **Owner: Item 48 & 49.**

### D6. [S2] Outside move via Dolphin (`Work/Vestrahorn/upscaled/win.png` → `Wallpapers/win.png`) before visual-search indexing — or without EmbeddingGemma installed
- **Setup and steps:** User generates `Work/Vestrahorn/upscaled/win.png`, immediately drags it in Dolphin into `Wallpapers/` right beside `Wallpapers/Vestrahorn.jpg` (before Sharpr's `visual-index` thread has embedded `win.png`, OR on a machine without the EmbeddingGemma model installed).
- **What could go wrong:**
  1. Because `win.png` has no vector yet, D44 `Exact` matching cannot pair `Wallpapers/win.png` with `Wallpapers/Vestrahorn.jpg`.
  2. If `win.png` wasn't even fingerprinted before moving, Sharpr has no record it came from `Work/Vestrahorn/`.
  3. Worse: once visual indexing catches up 30 seconds later, if outside-move detection only runs on `FileMonitor` events (not after a visual-index pass completes), the near-duplicate flag NEVER appears!
- **Required behaviour:** Run outside-move / same-folder near-duplicate detection after both (a) fingerprint/relink passes (catches tracked Workbench fingerprints moving into a non-Work folder) AND (b) visual-index passes (catches D44 `Exact` near-duplicates in the same non-Work folder once vectors exist). Without a model, honestly degrade to fingerprint-tracked detection only (`product.md` UX Principle 5; D52).
- **Test:** Unit: move an unindexed winner from `Work/` into `Wallpapers/` beside its original, then simulate vectors arriving in `visual-search.sqlite`; assert the same-folder near-duplicate flag triggers once vectors exist and never false-triggers before. **Owner: Item 48.**

### D7. [S2] Outside COPY (not move) from `Work/` to `Wallpapers/` in Dolphin leaves identical bytes in BOTH places AND original in `Wallpapers/`
- **Setup and steps:** In Dolphin, user copies (instead of moving) `Work/Vestrahorn/upscaled/win.png` to `Wallpapers/win.png`, leaving `Wallpapers/Vestrahorn.jpg` beside it and `Work/Vestrahorn/upscaled/win.png` still inside the Workbench. User clicks the banner's **Move original to Work & link**.
- **What could go wrong:**
  1. `Wallpapers/win.png` and `Work/Vestrahorn/upscaled/win.png` have identical XXH3-128 bytes.
  2. Clicking **Move original to Work & link** moves `Wallpapers/Vestrahorn.jpg` → `Work/Vestrahorn/originals/Vestrahorn.jpg` and transfers buckets to `Wallpapers/win.png` (`FP_NEW`). Because `buckets::resolve` shows EVERY file matching `FP_NEW`, `Work/Vestrahorn/upscaled/win.png` also suddenly shows up in `Favorites`!
  3. The user now has two exact copies of the winner; Find Copies flags them as exact duplicates.
- **Required behaviour:** Moving the original to `originals/` & linking must succeed cleanly without touching the copy in `Work/` (never delete user files!). Show the relationship honestly in Search / Find Copies (context: "Identical copy in Work/Vestrahorn", D55). *Design note:* this bucket-fingerprint fan-out to an identical copy in `Work/` is inherent to D3; document it clearly so tests don't treat it as a bug, and warn in Find Copies which copy is inside `Work/`.
- **Test:** Unit: copy (don't move) winner to `Wallpapers/` beside original, trigger "Move original to Work & link"; assert original moves to `originals/`, link points `Wallpapers/win.png → Work/Vestrahorn`, `Work/Vestrahorn/upscaled/win.png` is untouched, and Undo restores `Wallpapers/Vestrahorn.jpg`. **Owner: Item 48.**

### D8. [S2] Outside-move near-duplicate false positive on intentional variants (day/night or 16:9 + 21:9 crops) & "Keep both" persistence
- **Setup and steps:** User intentionally keeps `Wallpapers/Vestrahorn-16x9.png` and `Wallpapers/Vestrahorn-ultrawide.png` (or subtle color-graded day/dusk edits) in `Wallpapers/`, both passing D44 `Exact` (cosine ≥ 0.95, 32×32 RGB diff ≤ 20). Sharpr flags them as same-folder near-duplicates. User clicks **Keep both**. Then user restarts Sharpr, or renames `Vestrahorn-16x9.png` to `Vestrahorn-main.png`.
- **What could go wrong:**
  1. If "Keep both" is only in memory (not persisted in SQLite), the nagging amber banner comes back after every restart!
  2. If "Keep both" is keyed only by paths instead of `(fingerprint_a, fingerprint_b)`, renaming one file brings the banner right back.
  3. Conversely, if a *third* near-duplicate (`Vestrahorn-seedvr.png`) lands in `Wallpapers/` later, a folder-wide dismissal would hide the real new duplicate!
- **Required behaviour:** Persist **Keep both** dismissals in SQLite keyed by unordered fingerprint pair `(min(fp1, fp2), max(fp1, fp2))` (plus folder scope) so dismissals survive restarts and renames, while a brand-new third variant still gets flagged (`workbenches.md` Outside moves).
- **Test:** Unit (`library_index`): dismiss pair `(A, B)` with Keep both → restart DB → rename `A` → assert `(A, B)` stays quiet → add variant `C` in same folder → assert `(A, C)` is flagged. **Owner: Item 48.**

### D9. [S3] Whole-library search flooded by 25 intermediate variants in `Work/`, obscuring finished wallpapers
- **Setup and steps:** User has 1 finished wallpaper `Wallpapers/Vestrahorn-upscaled.png` and 25 intermediate SeedVR/ComfyUI/ChatGPT attempts inside `Work/Vestrahorn/` (including 10 in `Work/Vestrahorn/rejected/`). User searches `iceland mountain 4k` across Whole Library.
- **What could go wrong:** All 25 Workbench variants have nearly identical high cosine scores (0.94–0.98) and fill the top 25 slots of page 1—including `rejected/` files!—burying the finished wallpaper and other mountain wallpapers. Also, `workbenches.md` D55 requires distinguishing same-folder near-duplicates (problem) from cross-folder Workbench relatives (useful context), which requires checking relationships without slowing search past the baseline gate!
- **Required behaviour:** Keep Workbench files visible in whole-library search (D55), annotate cross-folder relatives with a quiet context badge (`In Work/Vestrahorn`) and same-folder near-duplicates with a clear warning badge, and ensure relationship annotation uses preloaded in-memory maps/indexes on the browse worker (no per-row SQLite/filesystem probes) so search time stays within item 41 baseline (`D55`, `D56`). *(Note `-work` filter word is in `ROADMAP.md` Backlog; flag in Design Holes whether `rejected/` or search grouping needs a rule.)*
- **Test:** Unit (`visual_search::search` / browse worker) + benchmark: whole-library search with 1 finished wallpaper + 25 Workbench variants + 1 same-folder near-duplicate; assert exact relationship tags (problem vs context) and search latency within 5% of baseline. **Owner: Item 48.**

### D10. [S3] Clicking "Move original to Work & link" when the matching Workbench is ambiguous (2 Workbenches match the original) or missing
- **Setup and steps:** User made two Workbenches from the same base image (`Work/Vestrahorn-SeedVR/` and `Work/Vestrahorn-ChatGPT/`), then dragged a winner into `Wallpapers/` beside `Vestrahorn.jpg` using Dolphin.
- **What could go wrong:** Sharpr guesses the wrong Workbench and moves `Vestrahorn.jpg` into `Work/Vestrahorn-ChatGPT/originals/` when the winner came from `Work/Vestrahorn-SeedVR/`, OR creates a duplicate `Work/Vestrahorn/` when a matching Workbench already exists.
- **Required behaviour:** When ≥ 2 candidate Workbenches match (and the winner's exact fingerprint wasn't previously tracked inside one specific Workbench), ask the user which Workbench to move the original into—never silently guess (`plan-critique.md` #2; D49 precedent: several strong matches make the user choose).
- **Test:** Unit: two Workbenches with strong matches to `Wallpapers/Vestrahorn.jpg`, plus a newly moved winner in `Wallpapers/`; assert reconciler returns an ambiguous-choice state rather than auto-picking one. **Owner: Item 48.**

---

## Group E — Table Mode Canvas Core: Navigation, LOD, Peek, Compare & Scale (Item 49)

### E1. [S1] Compare round-trip from Table Mode clobbers `review_panels`, flashes viewer/sidebar, and breaks panel restoration
- **Setup and steps:** User enters Table Mode (`Alt+T`, which hides sidebar and filmstrip). Inside Table Mode, user clicks a Pile of 5 images and presses `Ctrl+Shift+C` (Compare). User narrows to 1 survivor and presses `Escape` (Done). Later, user exits Table Mode (`Escape` / `[← Done]`).
- **What could go wrong:** Look directly at `ui/window/compare_controller.rs:89-91, 122-129`:
  - `show_compare` checks `if self.imp().review_panels.get().is_none()` and saves panel state.
  - `exit_compare_mode` unconditionally calls `stack.set_visible_child_name("viewer")` AND `if let Some(panels) = self.imp().review_panels.take() { self.restore_side_panels(panels); }` **BEFORE** invoking `done(survivors)`!
  - Using `compare_then` as-is flashes the viewer/sidebar/filmstrip back on screen on every Compare exit, consumes `review_panels`, and either breaks Table Mode's panel state or forces a jarring double transition!
- **Required behaviour:** Give `compare_controller` an explicit return target (or owner-managed panel guard) so Compare launched from Table Mode switches `content_stack` straight back to `"table"` without restoring side panels or flashing `"viewer"`, restores exact `(pan, zoom)` camera state, selects only the survivors, and keeps `review_panels` intact until Table Mode itself exits (`workbenches.md` Flow; D53).
- **Test:** GTK off-screen: enter Table Mode → verify sidebar/filmstrip hidden → launch Compare on 4 cards → dismiss 2 → exit Compare → assert visible child is `"table"`, side panels are still hidden, camera `(pan, zoom)` matches, 2 survivors are selected → exit Table Mode → assert sidebar/filmstrip restore cleanly with those 2 survivors selected in filmstrip. **Owner: Item 49.**

### E2. [S1] Dual Undo collision (`Ctrl+Z` Layout Undo vs. File-Job Trash/Send-Home Undo) + stale Undo entries after Rename (`F2`)
- **Setup and steps:**
  - Case A: In Table Mode, user moves Card A into Pile 1, then presses `Delete` to trash Card B (toast: `"Moved 1 image to trash · Undo"`). User instinctively hits `Ctrl+Z`!
  - Case B: User moves Card A into Pile 1, presses `F2` to rename `img01.png` → `hero.png`, then hits `Ctrl+Z`.
  - Case C: User trashes Card B from Pile 1, then clicks **Undo** on the trash toast.
- **What could go wrong:**
  - Case A: `Ctrl+Z` silently undoes Card A's move while Card B stays in the trash! User assumes Card B was restored and later empties Trash → permanent data loss.
  - Case B: Layout Undo stack still stores `rel_path = "img01.png"`; undoing either silently fails, crashes on missing key, or creates a ghost card for `img01.png`.
  - Case C: Restored Card B lands in the `Arrived` tray instead of returning to Pile 1, breaking user expectations.
- **Required behaviour:**
  - Case A: *Design gap (needs explicit rule).* At minimum, layout Undo must visually announce what it undid (or while a Trash/Send-Home Undo toast is active, clarify clearly that `Ctrl+Z` is layout-only—or let toast Undo be reachable by keyboard without ambiguity).
  - Case B: Every in-app Rename (`F2`) rewrites `old_rel_path → new_rel_path` across the session layout Undo/Redo stack atomically so `Ctrl+Z` continues working on `hero.png`.
  - Case C: When a card is trashed from Table Mode, retain its last `(pile_id, pile_order, x, y)` in a short-lived session tombstone so Trash Undo puts it right back in its Pile instead of dumping it in `Arrived`.
- **Test:** Unit (board state) + GTK off-screen: (a) move card → rename card → `Ctrl+Z` → assert renamed card returns to prior position with no ghost card; (b) trash card from Pile → Undo trash → assert card returns to its Pile. **Owner: Item 49 & 50.**

### E3. [S1] Accidental data loss on session-only Table Mode (ordinary folder, Bucket, or Search result)
- **Setup and steps:** User opens `Downloads/` (ordinary folder, not under `Work/`) in Table Mode (`Alt+T`), spends 12 minutes dragging 80 images into 6 careful Piles, and double-taps `Escape` (once to clear selection, once to exit Table Mode) — or accidentally clicks `[← Done]`.
- **What could go wrong:** `workbenches.md` says: "In ordinary folders, buckets, search results and selections the board is session-only." A single stray `Escape` or `[← Done]` instantly destroys 12 minutes of manual Pile sorting with zero confirmation and zero Undo!
- **Required behaviour:** *Design gap.* Proposed rule: in a session-only board, if the user has created or edited ≥ 1 Pile (not untouched), show a compact confirmation sheet on exit (`"Piles in ordinary folders aren't saved when you leave · [Stay] [Save Piles as Buckets…] [Leave without saving]"`), OR retain the session board in memory until another folder/board opens so pressing `Alt+T` again brings it right back! (Zero annoyance if no Piles were made.)
- **Test:** GTK off-screen: open ordinary folder in Table Mode, create 2 Piles, press `Escape` twice; assert user is warned (or re-entering `Alt+T` in the same folder recovers the Piles) instead of silent instant loss. **Owner: Item 49 & 50.**

### E4. [S2] 4,000-image Workbench: Tier 1 LRU thrashing (100% CPU spin) + `snapshot()` frame-budget collapse
- **Setup and steps:** User points a Workbench at a huge ComfyUI dump (`~/Pictures/Work/BigDump/`, 4,000 PNGs) and presses `Alt+T`. Table Mode opens at Zoom-to-Fit (~5% zoom), where all 4,000 cards are inside the viewport frustum.
- **What could go wrong:**
  1. Tier 1 LRU cap is 96 MiB (~550 16:9 tiles), while 4,000 cards are visible simultaneously! Every `snapshot()` sees 3,450 visible cards missing from the LRU, queues 64 decodes, which evict 64 *other* visible cards, triggering an **infinite decode-evict-decode thrashing loop** at 100% CPU forever!
  2. Drawing 4,000 individual `append_texture` + border + shadow GSK nodes per frame in `TableCanvas::snapshot()` exceeds 16.6 ms and stutters on every pan/zoom tick.
- **Required behaviour:** At Tier 0 (drawn card height `< 28 px` or visible card count > Tier 1 LRU capacity), stop requesting new Tier 1 decodes once the visible-set exceeds LRU capacity (or draw cheap aspect-tinted color/pile-envelope blocks via cached average color/placeholder until the user zooms in to ≤ ~400 visible cards). Cap `snapshot()` work so panning 4,000 cards stays ≤ 16.6 ms p95 with zero decode thrash (`workbenches.md` Guardrails; D56).
- **Test:** Unit + GTK off-screen stress test: 4,000 synthetic cards at Zoom-to-Fit; assert decode queue reaches quiescent 0 requests/sec after initial pass (no LRU thrash loop), RSS stays ≤ 220 MiB above idle, and pan/zoom p95 ≤ 16.6 ms. **Owner: Item 49.**

### E5. [S2] Extreme dimensions: `30,000 × 8,000` panorama (240 MP), `30,000 × 1,000` banner (30:1), `100 × 10,000` tall strip, `1 × 1` pixel image
- **Setup and steps:** Workbench contains a 240 MP stitched panorama (`30,000 × 8,000` PNG), a 30:1 ultra-wide banner (`30,000 × 1,000`), a `100 × 10,000` webtoon strip, and a `1 × 1` pixel PNG. User opens Table Mode, zooms into Tier 2 and Tier 3, then presses `Space` (Peek) on the 240 MP panorama.
- **What could go wrong:**
  1. Look at `thumbnails/worker.rs:626-628`: `thumb_w = round((orig_w / orig_h) * 160)` has **NO maximum width cap**! For `30,000 × 1,000`, Tier 1 is `4,800 × 160` and Tier 2 (`512 px-height` per `canvas-design.md:130`) is **`15,360 × 512` = 31.5 MiB** for ONE texture — exceeding `GL_MAX_TEXTURE_SIZE` (8192 on many GPUs, causing black rendering or GSK error) and consuming half of Tier 2's 64 MiB cap!
  2. For `100 × 10,000`, `thumb_w = 2 px` (invisible 2-pixel line) while Tier 3 long-edge 1600 px produces `16 × 1600`.
  3. Full-res Peek (`Space`) on `30,000 × 8,000` allocates ~960 MiB RGBA uncompressed + GPU texture if zoomed to 1:1, spiking RSS way past the 220 MiB gate and risking OOM or GSK texture upload failure!
- **Required behaviour:** Clamp BOTH dimensions of every Table LOD texture to a safe max long edge (e.g., Tier 1 ≤ 512 px wide, Tier 2 ≤ 1024 px long edge, Tier 3 ≤ 1600 px long edge — never exceeding `min(1600, max_texture_size)`), bounding single-texture bytes. Enforce `display_scale` screen-sized preview in Peek (`architecture.md:46`) with an explicit memory/texture-size ceiling on 1:1 zoom, freeing 100% on Peek close. Verify `1 × 1` never divides by zero or produces 0 px bounds.
- **Test:** Unit (LOD sizing + camera geometry) + GTK off-screen: fixtures of `30000×8000` (or synthetic metadata + large PNG), `30000×1000`, `100×10000`, and `1×1`; assert all LOD texture dimensions ≤ tier long-edge caps, card footprints stay within `[0.45, 2.9]` aspect clamps, no NaN/panic, and Peek frees memory within 2 s of closing. **Owner: Item 49.**

### E6. [S2] Corrupt / truncated JXL, zero-byte PNG, HTML error page renamed `.png`, or missing glycin HEIF loader
- **Setup and steps:** User downloads a ChatGPT image that saved as a 12 KB Cloudflare HTML page named `chatgpt_render.png`, plus a truncated `.jxl` file and a 0-byte `.webp`, into `Work/Vestrahorn/`. User pans and zooms around Table Mode.
- **What could go wrong:**
  1. If the canvas LOD decoder caches only successful textures and not failures per `(path, size, mtime_ns)`, every pan/zoom frame re-queues the corrupt JXL and HTML `.png` forever, saturating CPU and starving valid cards!
  2. A corrupt JXL or malformed EXIF header crashes or hangs the decoder thread (or hits an unhandled panic).
  3. Missing HEIF loader is mislabelled `"Unreadable"` instead of `"Needs HEIF loader"` (contradicting `architecture.md:49`).
- **Required behaviour:** Cache decode failures keyed by `(path, size, mtime_ns, LodTier)` until the file's stamp changes. Render an honest error plate (`"Unreadable"` or `"Needs HEIF loader"`) that remains selectable and trashable (`Delete`), never loops retries, and never crashes or blocks the main thread.
- **Test:** Unit + GTK off-screen: place a truncated `.jxl`, a 0-byte `.png`, and an HTML file named `.png` in a Workbench; pan/zoom 50 ticks; assert each fails **at most once** (decode counter == 1 per file), renders an error plate, can be selected and trashed, and never stalls GTK. **Owner: Item 49.**

### E7. [S2] `ThumbnailWorker::visible_busy_probe()` reports false-idle while filmstrip workers are pegged decoding → Table/auxiliary lane starves filmstrip
- **Setup and steps:** User exits Table Mode (or switches folders while background canvas/detail work winds down) and rapidly scrolls a 1,000-image folder in the filmstrip.
- **What could go wrong:** Look at `thumbnails/worker.rs:205-208`: `visible_busy_probe()` ONLY checks `!visible_tx.is_empty()`! Once the filmstrip's visible worker threads pop the last N requests from `visible_tx` and are pegged at 100% CPU decoding giant PNGs/JXLs, `visible_tx.is_empty()` is `true` — so any auxiliary worker polling `visible_busy_probe()` falsely believes the filmstrip is idle and competes for CPU/disk I/O! Additionally, if Table Mode's worker doesn't cancel in-flight decodes on exit, zombie decodes keep burning CPU after returning to the filmstrip.
- **Required behaviour:** Extend `visible_busy_probe()` (wrapping/extending without rewriting the scheduler, `AGENTS.md`) to track both queued AND actively-decoding visible work (e.g., an `AtomicUsize` in-flight counter incremented around decode in `run_worker`). Bump the Table generation atomic immediately on Table exit and abort pending queue items before returning to filmstrip (`workbenches.md` Guardrails; D56).
- **Test:** Unit (`thumbnails::worker`) + bench: assert `visible_busy_probe()` stays `true` while a visible worker is mid-decode even with an empty channel, and paired baseline run confirms filmstrip visible-thumbnail latency stays within 5% of item 41 baseline after exiting Table Mode. **Owner: Item 49 (and Item 45 spike).**

### E8. [S2] External file deletions or Workbench unmount/disable WHILE inside Compare (launched from Table Mode) or inside Peek (`Space`)
- **Setup and steps:** User enters Table Mode on `Work/Vestrahorn/`, selects 4 cards, opens Compare (`Ctrl+Shift+C`) — OR opens full-res Peek (`Space`) on `seedvr.png`. While Compare or Peek is open:
  - Case A: External script deletes 2 of the 4 images (or the image being Peeked).
  - Case B: User disables `Work/` via Preferences (or unmounts the drive).
- **What could go wrong:** Returning from Compare tries to select deleted paths in Table Mode (crashing on missing card index) or keeps displaying the disabled Workbench in Table Mode (violating the disabled-folders invariant, `AGENTS.md`!). Peek fails to cancel its worker decode and applies a stale texture onto a closed overlay.
- **Required behaviour:** Compare return filters survivors against the live reconciled Table model (ignoring vanished files without error). Peek cancels its decode token immediately on close/delete and shows an honest `"File was removed"` state (or steps to next / closes). Disabling a root/folder containing the active Workbench immediately cancels Table/Peek workers, frees textures, and exits Table Mode cleanly (`AGENTS.md` Disabled folders; `architecture.md`).
- **Test:** GTK off-screen: (a) open Table → Compare 4 files → delete 2 on disk → exit Compare → assert Table reconciles cleanly with only live survivors selected; (b) open Table → disable root → assert Table exits cleanly and frees textures. **Owner: Item 49.**

### E9. [S3] Rapid `Alt+T` open/close spam or rapid `Space` Peek stepping leaks GPU textures / RAM past the 15 MiB post-exit gate
- **Setup and steps:** User toggles `Alt+T` open and closed 10 times in 3 seconds, OR opens Peek (`Space`) on a 50-image Pile and holds down `Right Arrow` to step through 30 4K PNGs rapidly.
- **What could go wrong:** Late async decode responses from generation `N-1` arrive after generation `N` closed Table Mode and re-insert textures into the Table LRU (leaking up to 208 MiB permanently after exit!). Holding `Right Arrow` in Peek spawns 30 concurrent 4K decodes instead of coalescing to 1 active + 1 latest pending (unlike `compare_page/decodes.rs`!).
- **Required behaviour:** Every Table LOD response and Peek response carries its generation counter; GTK drops any stale response *before* creating a `GdkTexture` or inserting into any cache (`architecture.md` Invariant 6). Peek uses a single-slot coalescing worker (1 running, at most 1 newest waiting). Two seconds after exiting Table Mode, RSS returns within 15 MiB of baseline (`workbenches.md` Proving gates).
- **Test:** GTK off-screen + RSS check: toggle `Alt+T` 10× rapidly and step Peek 20× rapidly; assert 0 stale textures retained after exit and RSS returns within 15 MiB after 2 s. **Owner: Item 49.**

### E10. [S3] `F2` inline Pile rename or Filter bar (`Ctrl+F` / `/`) leaks bare-letter Table Mode keys (`G`, `T`, `C`, `Delete`, `Space`)
- **Setup and steps:** User is in Table Mode, presses `F2` on a Pile header to rename it to `"Golden Sunset 4K"`, or presses `/` to type `"4k upscaled"` in the filter bar. User types `g`, `t`, `c`, `space`, `delete`, `backspace`, `0`, `f`, and `Escape`.
- **What could go wrong:** Table Mode's modal key handler intercepts `Space` (opening Peek!), `G` (grouping!), `T` (Tidying the entire board!), `0` (resetting zoom!), or `Delete` (trashing selected images!) while the user is typing a Pile name or filter query!
- **Required behaviour:** Reuse `text_input_has_focus` (`compare_controller.rs:9` / `mode_header.rs`) so ALL Table bare-letter and single-key shortcuts (`G`, `T`, `C`, `F`, `0`, `Space`, `Delete`, `Arrows`, `Ctrl+A` selects entry text per D25) are suspended while the inline Pile `GtkEntry` or Filter `GtkEntry` has focus. First `Escape` cancels rename/closes filter bar without exiting Table Mode (`workbenches.md`; D25).
- **Test:** GTK off-screen: focus inline Pile rename entry and filter entry, synthesize key events `g`, `t`, `space`, `Delete`, `Ctrl+A`, `Escape`; assert text edits normally, zero files are trashed, zero board mutations occur, and `Escape` only closes the entry. **Owner: Item 49 & 50.**

### E11. [S3] `1024×600` minimum window cramping, HiDPI fractional scaling (125%/150%), and touchpad kinetic fling vs. drag/Peek
- **Setup and steps:**
  - Case A: Window resized to Sharpr's minimum `1024×600` (`workbenches.md` Proving gate 2) with a long Workbench name (`Work/Iceland-Vestrahorn-Winter-2026 · 64`), `Arrived (8)` tray expanded, AND `⚠ Near-duplicate in Wallpapers/` banner visible simultaneously.
  - Case B: Laptop running GNOME Wayland at 150% fractional scaling, or window dragged from a 100% external monitor to a 200% laptop display mid-Table-Mode.
  - Case C: On Wayland touchpad, user triggers a fast two-finger kinetic pan fling and immediately grabs a card or presses `Space` to Peek.
- **What could go wrong:**
  - Case A: Top 42 px bar overflows horizontally past 1024 px (forcing window wider than 1024 px or clipping `[Send]` / `?` / `≡`); `Arrived` tray and `Near-dup` banner collide and cover half the 558 px canvas height!
  - Case B: Pointer-anchored zoom drifts because pointer coordinates are logical while LOD/texture scale uses physical `scale_factor`; moving displays fails to re-evaluate Tier 2/3 LOD thresholds (`drawn_h * device_scale`).
  - Case C: Kinetic deceleration callbacks keep mutating `(pan_x, pan_y)` during the drag, causing the dragged card to fly away from the pointer.
- **Required behaviour:** At `1024×600`, middle-ellipsize the Workbench title, keep all top-bar controls within ≤ 1024 px without horizontal scroll/clipping, auto-hide Minimap unless toggled, and stack/collapse `Arrived` + warning banner cleanly so ≥ 75% of canvas height stays usable. Listen to `notify::scale-factor` on `TableCanvas` and recompute LOD/Pango crispness on scale changes. Any pointer press (`GestureDrag` begin), pinch, zoom wheel tick, camera jump (`0`/`F`), or Peek open immediately cancels active kinetic pan momentum.
- **Test:** GTK off-screen at `1024×600` (long name + `Arrived` + warning banner active) + unit tests for camera zoom math across `scale_factor` 1.0–2.0 and kinetic-cancel on drag/Peek; assert minimum width ≤ 1024 px, zero control overlap, pointer-anchor error < 0.5 px, and immediate zeroing of kinetic velocity. **Owner: Item 49.**

### E12. [S3] Multi-select ambiguity on `Ctrl+Shift+P` (Send Home) or `Ctrl+Shift+C` (Compare) with 1 or 200 cards selected
- **Setup and steps:**
  - Case A: User selects 5 cards (or clicks a Pile header selecting all 8 cards in the Pile) and presses `Ctrl+Shift+P` (Send Home).
  - Case B: User presses `Ctrl+A` on a 300-card Workbench and presses `Ctrl+Shift+C` (Compare).
  - Case C: User selects 1 card and presses `Ctrl+Shift+C`.
- **What could go wrong:**
  - Case A: `workbenches.md` defines Send Home for *the* chosen winner (singular), moving the original to `originals/`. If 5 cards are selected, silently sending all 5 to `Wallpapers/` creates 5 near-duplicates in `Wallpapers/`!
  - Case B: Opening Compare with 300 cards spawns an unbounded `CandidateStrip` thumbnail queue (`systems-feasibility.md` §5: `compare_page/candidates.rs` request queue & texture map are unbounded!) and spikes RAM.
- **Required behaviour:**
  - Case A: *Design silent.* Proposed rule: Send Home requires a single focused/selected image; if > 1 card is selected, explain quietly (`"Select one winner to Send Home, or Compare these N images first"`) and offer `[Compare]`.
  - Case B: Bound Compare's candidate strip or warn above a safe cap (e.g. > 50 images) while still allowing Compare without unbounded memory growth.
  - Case C: Disable Compare when < 2 cards are selected (matching D29).
- **Test:** GTK off-screen: select 5 cards → trigger `Ctrl+Shift+P` → assert no files move and helpful prompt appears; select 1 card → assert Compare is disabled. **Owner: Item 47 & 49.**

---

## Group F — Piles, First-Open Grouping, Auto-Group, Explode & Suggested Labels (Item 50)

### F1. [S1] Persisted user layout overwritten by async first-open Auto-Group or slow clustering race
- **Setup and steps:**
  - Case A: User opens a 500-image Workbench for the first time. Initial grid renders immediately while similarity Auto-Group computes on a background worker (taking 800 ms). Within those 800 ms, user drags Card 1 onto Card 2 to make a manual Pile! Then the background Auto-Group finishes.
  - Case B: User carefully arranges a Workbench, closes Sharpr, adds 3 new images in Dolphin, and reopens the Workbench.
- **What could go wrong:**
  - Case A: Background first-open clustering finishes and replaces the entire board, **destroying the user's manual Pile**!
  - Case B: Because 3 new files lack rows in `workspace_card_layouts`, naive "has saved layout?" logic thinks the layout is incomplete and re-runs first-open Auto-Group over the entire Workbench, wiping out all existing user Piles!
- **Required behaviour:**
  - Record an explicit `layout_initialized = 1` flag on the Workbench row as soon as either first-open layout completes OR the user makes any manual edit. Any manual edit during first-open clustering immediately cancels/retires the background clustering generation!
  - On reopen, persisted Piles and card coordinates ALWAYS win (`workbenches.md` Grouping; D54); newly arrived external files go to the `Arrived` tray (or loose row), NEVER triggering a full regroup.
- **Test:** Unit + GTK off-screen: (a) start first-open clustering with delayed mock worker, make a manual drag before worker replies → assert worker result is dropped and manual Pile survives; (b) save layout → add 3 new files on disk → reopen Workbench → assert existing Piles/coords are 100% preserved and the 3 new files appear in `Arrived`. **Owner: Item 50.**

### F2. [S2] 4,000-image Workbench first-open clustering: $O(N^2)$ freeze and memory spike
- **Setup and steps:** User opens a 4,000-image Workbench (all indexed with 768-float EmbeddingGemma vectors) for the first time, or clicks **Auto-Group** on 4,000 loose cards.
- **What could go wrong:** Naive all-pairs cosine similarity computes $4000 \times 3999 / 2 \approx 8\text{M}$ dot products of 768 floats (~6.1 billion multiply-adds) and stores an $N \times N$ similarity matrix (64+ MB). On CPU, this takes several seconds—freezing the app if uncancelled or on the main thread, and producing 1 giant "chained" single-linkage megacluster of 2,500 unrelated images!
- **Required behaviour:** Run clustering strictly on a cancellable background worker with a progress indicator, use a bounded algorithm (e.g., online/greedy leader-centroid or complete/average-linkage cap without storing a full $N \times N$ matrix, plus an upper bound on single-pass auto-group size or chunked yielding so cancellation responds in < 50 ms), and cap max single-pile size / require similarity to the pile centroid (preventing single-linkage chaining!). Never stall GTK (`D56`).
- **Test:** Unit benchmark: cluster 4,000 synthetic 768-dim normalized vectors with cancellation check; assert no $O(N^2)$ matrix OOM, no chained mega-pile across distinct synthetic clusters, and cancellation aborts in < 50 ms. **Owner: Item 50.**

### F3. [S2] No EmbeddingGemma model installed, 0 images indexed, model swapped (new model key), or `llama-server` crash during Auto-Group / suggested labels
- **Setup and steps:**
  - Case A: User has no model in `~/.local/share/sharpr-models/embeddinggemma-2/`.
  - Case B: User installed a newer model GGUF, changing the model key so `visual-search.sqlite` has vectors only for the old key (0 vectors for current key).
  - Case C: Workbench has 20 brand-new SeedVR images just dropped from Dolphin; 0 of 20 are indexed yet.
  User opens the Workbench for the first time or clicks **Auto-Group**.
- **What could go wrong:**
  1. Auto-Group crashes, hangs waiting for `llama-server`, or silently groups everything into 1 garbage pile by random fallback.
  2. Suggested labels compare vectors from an old model key against static vocabulary vectors from a new model key (nonsense cosine scores → absurd labels!).
  3. Clicking **Auto-Group** when 0 loose cards are indexed does nothing with zero explanation.
- **Required behaviour:** Match vectors strictly by the active `model_key` (`architecture.md:91`). Never launch `llama-server` synchronously during canvas open (use stored vectors only; `workbenches.md` Guardrails). When loose cards are unindexed or no model is installed: keep unindexed cards cleanly loose (grouping `rejected/` by folder only if applicable), omit suggested labels (`title_source = 'none'`), and show an honest quiet notice (`"Visual search hasn't indexed these images yet — grouping by similarity will be available once indexed"`, UX Principle 5).
- **Test:** Unit: run first-open grouping and `Auto-Group` with (a) empty vector store, (b) mismatched model key, (c) partial coverage (5 indexed, 5 unindexed); assert 0 crashes, 0 mismatched-model labels, indexed cards group cleanly, unindexed cards stay loose, and honest status message is returned. **Owner: Item 50.**

### F4. [S2] Suggested pile labels (`D54`): offensive/absurd mislabels on adult/abstract images, stale auto-labels after dragging cards out, and `tags.sqlite3` isolation
- **Setup and steps:**
  - Case A: User has a Pile of abstract dark gradients or adult/NSFW portraits (explicitly part of D15!). Centroid scoring runs against the bundled static vocabulary.
  - Case B: Pile 1 gets auto-suggested label `~ Mountain dawn` (`title_source = 'auto'`). User drags all 4 mountain cards out into Pile 2 and drops 4 cyberpunk car cards into Pile 1.
  - Case C: User manually renames Pile 1 via `F2` to `"Finalists"` (`title_source = 'user'`), then drops 3 more cards into it.
- **What could go wrong:**
  - Case A: Without a strict confidence margin + top-1-vs-top-2 separation threshold, an abstract or adult image gets a bizarre/embarrassing confident-looking label (e.g., `~ Cozy kitchen`).
  - Case B: Pile 1 still reads `~ Mountain dawn` while holding 4 neon cars!
  - Case C: Dropping 3 cards into `"Finalists"` overwrites the user's manual title with `~ Neon street` (violating D54 "every user change wins"!).
  - Case D: Any bug writing suggested labels to `tags.sqlite3` or per-image rows violates the ironclad "No generated tags" invariant (`AGENTS.md`; D54).
- **Required behaviour:**
  - Require both an absolute cosine threshold AND a margin over the runner-up label; otherwise leave unnamed (`title_source = 'none'`, honest silence > bad guess, UX Principle 5).
  - Recompute (or clear) `title` when Pile membership changes ONLY if `title_source == 'auto'`; NEVER overwrite `title_source == 'user'`!
  - Assert at the DB boundary that `tags.sqlite3` is never opened for writing by any canvas/pile/label path (`AGENTS.md`; D54).
- **Test:** Unit: (a) flat/uniform/low-margin centroid returns `None` (no label); (b) swapping all cards in an `'auto'` pile updates/clears label; (c) adding cards to a `'user'` pile preserves exact user title; (d) assert `tags.sqlite3` row count and mtime are byte-unchanged before and after Auto-Group + labeling. **Owner: Item 50.**

### F5. [S2] `Auto-Group` accidentally touches user-arranged Piles, or `Explode` (`Shift+G`) silently destroys all Piles when user thought one Pile was focused
- **Setup and steps:**
  - Case A: User has 2 hand-curated Piles (`Keepers`, `Maybe`) and 15 loose cards, and clicks **Auto-Group**.
  - Case B: User clicks empty space (clearing Pile focus), then hits `Shift+G` (`Explode`), dissolving all 12 hand-sorted Piles across the board!
- **What could go wrong:**
  - Case A: Auto-Group merges loose cards into existing user Piles or reorganizes existing Piles (violating `workbenches.md`: "clusters only loose cards and leaves the user's piles alone").
  - Case B: User accidentally hits `Shift+G` with nothing focused and watches 12 Piles explode—if Undo (`Ctrl+Z`) doesn't restore exact pile IDs, titles, `title_source`, fold states, bucket dots, AND card orders inside all 12 Piles atomically, the user loses their entire organization!
- **Required behaviour:** `Auto-Group` reads ONLY cards with `pile_id IS NULL` and creates new Piles in non-overlapping open space without modifying any existing Pile or its cards. `Explode` records a single atomic Undo snapshot capturing every dissolved Pile's metadata and member `(pile_order, x, y)`, and `Ctrl+Z` restores all of them identically (and shows a brief notice `"Exploded 12 piles · Ctrl+Z to undo"` when exploding all piles) (`workbenches.md` Grouping; D54).
- **Test:** Unit (board model): (a) run `Auto-Group` with 2 existing Piles + 10 loose cards → assert existing Piles' IDs, titles, positions, and members are 100% unchanged; (b) `Explode` all 12 Piles (including folded and user-named ones) → `Ctrl+Z` → assert full structural equality with pre-Explode state. **Owner: Item 50.**

### F6. [S2] Save Pile as Bucket (`Ctrl+B`): file-instance Pile vs. fingerprint-keyed Bucket surprise, duplicate bucket names, and deleted bucket reference
- **Setup and steps:**
  - Case A: User has 2 identical-byte copies of `a.png` in different folders (`Work/Vestrahorn/a.png` inside Pile 1, and `Wallpapers/a_backup.png` outside). User runs **Save Pile as Bucket…** → names it `Best Iceland`.
  - Case B: User saves Pile 1 as `Best Iceland`, then later deletes the Bucket `Best Iceland` from the sidebar, and reopens Table Mode.
  - Case C: User drags 2 more cards into Pile 1 after saving it as a Bucket (expecting either one-way snapshot or live sync).
- **What could go wrong:**
  - Case A: Bucket `Best Iceland` shows 2 images (both identical copies, per D3) even though Pile 1 only had 1 card; if the user later removes a card from Pile 1, it shouldn't touch the Bucket (`canvas-design.md` one-way snapshot), and if the user picks a bucket name that already exists (`collections.primary_tag` collision, `identity.rs:598-608`), a naive writer fails harshly instead of offering "Add to existing bucket" or inline validation.
  - Case B: `workspace_piles.promoted_bucket_id` still points to the deleted bucket ID, causing a dangling foreign-key crash or stale dot!
- **Required behaviour:** Define `promoted_bucket_id INTEGER NULL REFERENCES collections(id) ON DELETE SET NULL` (so deleting the Bucket never crashes or cascades-deletes the Pile!). Make **Save Pile as Bucket…** an explicit one-way snapshot through `buckets.rs` (matching D53), pre-filling the Pile title (if any) and offering clean inline validation or "Add to existing bucket" when the name already exists.
- **Test:** Unit (`library_index` + `buckets`): save Pile as Bucket → assert Bucket contains exact members via `buckets::view` → modify Pile → assert Bucket unchanged → delete Bucket → assert Pile survives intact with `promoted_bucket_id == NULL`. **Owner: Item 50.**

### F7. [S3] Debounced 500 ms persistence during 4,000-card drag / `Tidy` blocks background `fingerprints` & `buckets` transactions
- **Setup and steps:** User opens a 4,000-image Workbench in Table Mode and clicks `Tidy` (`T`), then immediately drags a Pile while a background `fingerprints` pass is committing to `library-index.sqlite`.
- **What could go wrong:**
  1. Writing all 4,000 rows on every drag (instead of dirty-only rows) holds SQLite's write lock for hundreds of milliseconds, colliding with `fingerprints` / `file-jobs`!
  2. If the debounced save runs on the GTK main thread, SQLite `SQLITE_BUSY` waiting on a `fingerprints` commit stalls GTK for > 50 ms!
  3. Closing the window within 500 ms of the final drag drops the unsaved debounce timer completely, losing the user's last move!
- **Required behaviour:** Run layout persistence exclusively on a background DB worker (never GTK thread), write **dirty rows only** (changed piles/cards) in one transaction, and **synchronously flush pending dirty layout state on Table Mode exit and window close** (cancelling the debounce timer and flushing once before shutdown).
- **Test:** Unit + GTK off-screen: drag a card and immediately close Table Mode within 10 ms (before the 500 ms debounce fires) → reopen Workbench → assert the dragged card's new position persisted; also assert 1-card drag writes only 1 row, not all N cards. **Owner: Item 50.**

### F8. [S3] Folding (`C`) a Pile while dragging cards onto it, or folding a Pile whose cards are deleted externally
- **Setup and steps:** User folds `rejected/` Pile into a compact 3-card stack (`collapsed = 1`). Then:
  - Case A: User drags 2 new cards onto the folded Pile.
  - Case B: User deletes all files in `Work/Vestrahorn/rejected/` via Dolphin while Table Mode is open.
  - Case C: User presses `Ctrl+Shift+C` (Compare) while the folded Pile is focused.
- **What could go wrong:**
  - Case A: Hit-testing uses unfolded bounding box instead of folded bounding box (or rejects drops on folded Piles).
  - Case B: Empty folded Pile stays behind as a ghost empty stack on screen instead of dissolving.
  - Case C: Compare only includes the 3 visible fanned preview cards instead of all N members of the folded Pile!
- **Required behaviour:** Folded Piles use their folded bounding box for hit-testing, accept dropped cards (appending to members and updating count), pass **all** member cards to Compare (`Ctrl+Shift+C`), and dissolve automatically if external deletion leaves 0 members (undoing gracefully if those files are restored via Undo).
- **Test:** Unit + GTK off-screen: fold a 6-card Pile → drop 1 card onto it (count becomes 7) → invoke Compare (receives all 7 paths) → externally delete all 7 → assert Pile dissolves with 0 ghost artifacts. **Owner: Item 50.**

### F9. [S3] Merging Pile A onto Pile B (`title_source` conflict & `promoted_bucket_id` & z-order)
- **Setup and steps:** User drags Pile A (manually named `"Best"`, 4 cards) onto Pile B (auto-named `~ Mountain dawn`, 3 cards) and holds for > 160 ms to merge. Then presses `Ctrl+Z`.
- **What could go wrong:**
  1. Target Pile B keeps its weak auto-label `~ Mountain dawn` while discarding Pile A's explicit user title `"Best"` (or loses Pile A's cards if duplicate `pile_order` indices collide).
  2. A quick drag of Pile A *across* Pile B on the way to empty space accidentally triggers merge if the 160 ms dwell timer isn't reset on cursor exit.
  3. Undoing the merge restores Pile A at `(0, 0)` instead of its pre-merge coordinates.
- **Required behaviour:** Passing quickly over Pile B (< 160 ms dwell) never merges; merging preserves target Pile B's user title if set, else inherits source Pile A's user title if set, else recomputes auto-label; appends cards with monotonic `pile_order`; `Ctrl+Z` restores both Piles with exact titles, positions, and card orders.
- **Test:** Unit (board model): merge user-named Pile A into auto-named Pile B → assert merged Pile keeps `"Best"` and all 7 cards in order → `Ctrl+Z` → assert both original Piles restored identically. **Owner: Item 50.**

---

## 1. Design Holes in `docs/reference/workbenches.md`

Places where `workbenches.md` is currently ambiguous, silent, or internally contradictory, with a proposed one-sentence rule for each:

1. **`Work/` outside configured library roots (`workbenches.md` Concepts vs. Guardrails).** `workbenches.md` hardcodes `~/Pictures/Work/` while Guardrails restrict v1 to "Enabled local roots only" — failing if the user's library root is e.g. `~/Pictures/Wallpapers/` or `/mnt/Data/Photos/`. **[Needs user decision]**
   *Proposed rule:* Default the Work folder to `~/Pictures/Work/` only when it lies inside an enabled local library root; otherwise prompt once to choose a Work folder inside an enabled local root (or add `~/Pictures/Work/` as a library root).
2. **Cross-filesystem Send to Work / Send Home (`dev A` ↔ `dev B`).** `workbenches.md` mandates moves for both operations, but `rename_no_replace` fails with `EXDEV` across drives/subvolumes and `workbenches.md` doesn't say whether to refuse (like D49) or run verified copy-then-unlink. **[Needs user decision]**
   *Proposed rule:* In v1, refuse cross-filesystem Send to Work and Send Home with a plain explanation (matching D49), and add verified copy-fsync-hash-unlink only as a dedicated tested item if multi-drive work is needed.
3. **Sending a second winner home from the same Workbench.** `workbenches.md` describes retiring the *original* from `origin_folder`, but is silent when a previous sent-home winner already sits in `origin_folder`. **[Needs user decision]**
   *Proposed rule:* When Send Home finds an existing live winner from the same Workbench in `origin_folder`, default to moving that previous winner back into the Workbench and transferring its buckets and Wallslæd link to the new winner (with an explicit "Keep both" toggle).
4. **D35 Edits buckets (`Edits › Cropped / Exported / Duplicated`) inside Workbenches.** `concepts.md` proposed suppressing D35 inside Workbenches, `plan-critique.md` kept it pending owner approval, and `workbenches.md` omits it entirely. **[Needs user decision]**
   *Proposed rule:* Stop auto-adding crops, exports, and duplicates created inside `Work/` to D35 `Edits` buckets while keeping D35 unchanged everywhere outside `Work/`.
5. **Exiting a session-only Table Mode board with unsaved Piles.** `workbenches.md` makes ordinary folders/buckets/search boards session-only, risking accidental loss of 10+ minutes of manual piling on a stray `Escape`. **[Needs user decision]**
   *Proposed rule:* Prompt before discarding manually created Piles on a session-only board (offering `Save Piles as Buckets…`, `Stay`, or `Leave`), while exiting immediately with no prompt if no Piles were created or edited.
6. **Searching `Work/` and `rejected/` in whole-library search (D55).** `workbenches.md` includes all Workbench files in whole-library search without saying whether `rejected/` subfolders appear alongside winners or how 25 variants from one Workbench avoid burying page 1. **[Needs user decision]**
   *Proposed rule:* Include all non-disabled Workbench files in whole-library search with clear context badges (including a quiet `rejected/` cue), and add the backlog `-work` filter chip early if real-library trials show noise.
7. **Hand-made Workbench (or deleted/disabled `origin_folder`) on Send Home.** `workbenches.md` assumes every Workbench has a valid live `origin_folder` to send winners back to. **[Lead can decide]**
   *Proposed rule:* When `origin_folder` is unknown, deleted, disabled, or unavailable, keep Send Home usable by requiring the user to pick an enabled local destination folder in the Send Home sheet and skipping original retirement.
8. **Multi-image Send to Work & multi-image Send Home.** `workbenches.md` allows sending "several images" to work and says Send Home moves "the image" (singular), without specifying per-file vs. per-Workbench `origin_folder` or what `Ctrl+Shift+P` does on a multi-selection. **[Lead can decide]**
   *Proposed rule:* Store `origin_folder` per source file inside a Workbench (so batch Workbenches remember each source's true origin), and require exactly one selected image for Send Home (guiding multi-selections to Compare first).
9. **Hand-renamed Workbench folder & reused Workbench folder path.** `workbenches.md` says "a missing Workbench quietly hides the link," but does not prevent a newly created folder at the same path from inheriting orphaned Piles/links, nor define whether same-filesystem folder renames inside `Work/` auto-reattach. **[Lead can decide]**
   *Proposed rule:* Never reuse an unavailable Workbench's `workspace_id` for a new directory at the same path (check `(dev, ino)`), and preserve unavailable Workbench/Pile records untouched so explicit reattachment (or same-filesystem `(dev, ino)` match inside `Work/`) recovers without data loss.
10. **Bucket transfer & Wallslæd source path when original was already moved by Send to Work.** `workbenches.md` says "Buckets follow the new file, Wallslæd gets a `Relink`," without specifying that Send to Work already moved the bucket row to `originals/` while Wallslæd still holds `origin_path`. **[Lead can decide]**
    *Proposed rule:* Send Home transfers buckets from both `retired_original_path` and `origin_path` to `placed` and sends `(origin_path, placed)` to Wallslæd (reversing both on Undo).
11. **`Ctrl+Z` Layout Undo vs. File-Job Undo (Trash / Send Home) inside Table Mode.** `workbenches.md` says "Undo for every move" and "Trash with Undo," leaving ambiguous what `Ctrl+Z` does right after pressing `Delete` or `F2` rename in Table Mode. **[Lead can decide]**
    *Proposed rule:* Keep `Ctrl+Z` strictly for board layout Undo (with a subtle status cue naming what was undone and automatic path rewriting on `F2` rename), keep Trash/Send-Home Undo on the action notice (with a dedicated shortcut/button), and restore trashed cards back to their prior Pile on Trash Undo.
12. **Concurrent Sharpr instances accessing the same `library-index.sqlite`.** `workbenches.md` does not specify multi-process protection during v3 migration or debounced canvas writes. **[Lead can decide]**
    *Proposed rule:* Acquire an exclusive `flock` on `~/.local/share/sharpr/.library.lock` per data directory so two Sharpr processes (e.g. native + Flatpak, or v2 + v3) can never corrupt or clobber each other's SQLite state.
13. **LOD texture max-width clamp for extreme panoramas.** `workbenches.md` defines Tier 1/2 by height (`160 → 512 → up to 1600 px`), which lets ultra-wide banners (`30,000 × 1,000`) exceed `GL_MAX_TEXTURE_SIZE` and blow Tier 2's RAM cap. **[Lead can decide]**
    *Proposed rule:* Bound every Table LOD texture by both height AND a hard long-edge cap (`Tier 1 ≤ 512 px`, `Tier 2 ≤ 1024 px`, `Tier 3 ≤ 1600 px`, always `≤ max_texture_size`).
14. **Offline suggested-label confidence & recomputation policy.** `workbenches.md` says "Piles may carry a suggested label" without specifying behavior when cards are swapped out of an auto-labelled Pile or when confidence is weak. **[Lead can decide]**
    *Proposed rule:* Only display an auto-label (`title_source = 'auto'`) above a strict absolute + top-2-margin threshold, recompute or clear it when an `'auto'` Pile's members change, and never alter a `'user'` title.

---

## 2. Must-Have Automated Tests

### 10 Must-Have Automated Tests Before Items 46–47 Can Be Accepted

1. **Migration matrix & rollback (`library_index`, Unit — Item 46):** Verify v1→v2→v3 and v2→v3 migrations preserve exact `collections`, `bucket_members`, `collection_items`, and `tags.sqlite3` counts; verify `v4` DB is refused read-only untouched; verify simulated `ENOSPC` during pre-migration backup aborts with `user_version == 2` and cleans up the partial backup.
2. **Send to Work round-trip, buckets, and safe Undo (`file_jobs` + `buckets`, Unit — Item 46):** Send an image in two nested buckets (plus legacy tag row) from `Wallpapers/` to `Work/<name>/originals/`; assert original bytes identical, buckets follow, `origin_folder` stored; place an external file in `Work/<name>/upscaled/keep.png`, run Undo Send to Work, and assert original returns to `Wallpapers/` while `keep.png` survives untouched.
3. **TOCTOU directory substitution & scope boundary rejection (`file_ops` / workbench, Unit — Item 46):** Inject a symlink swap on `originals/` mid-Send-to-Work, test a disabled `Work/` folder, a symlinked `Work/` folder, a cross-device (`EXDEV`) source, a non-UTF-8 lossy path, and a 250-byte filename; assert zero overwrites, zero writes outside enabled local roots, and byte-identical originals.
4. **Workbench folder rename & path-reuse isolation (`library_index`, Unit — Item 46):** Create Workbench `Work/A/` with links/origin, rename directory externally to `Work/B/`, create a brand-new `Work/A/`; assert the new `Work/A/` gets a fresh `workspace_id` and inherits zero origin/link/pile state from the old one.
5. **Send Home after Send to Work — Bucket & Wallslæd correctness (`file_jobs` + `buckets` + `wallslaed`, Unit — Item 47):** Full loop: `Wallpapers/a.jpg` (in bucket `Fav`) → Send to Work (`originals/a.jpg`) → add `upscaled/seedvr.png` → Send Home (`Wallpapers/a-upscaled.png`); assert `Wallpapers/a-upscaled.png` is in `Fav`, `originals/a.jpg` is NOT in `Fav`, Wallslæd receives `(Wallpapers/a.jpg, Wallpapers/a-upscaled.png)` (NOT `originals/a.jpg`), and Undo reverses files, buckets, and Wallslæd.
6. **Send Home two-way swap fault injection & DB-failure retry (`file_jobs` / workbench, Unit — Item 47):** Inject failures at (a) Move 2 (original → `originals/`), (b) SQLite commit after both moves succeed, and (c) same-name target (`placed == origin_path` via hidden temp swap); assert Move 2 failure rolls back Move 1 cleanly, DB failure allows **Retry linking** without moving files again, and same-name swap succeeds with Undo.
7. **Undo Send Home under outside mutation (`file_jobs`, Unit — Item 47):** After Send Home, test Undo when (a) winner was edited in place on disk, (b) old winner path in `upscaled/` is now occupied by a new file, and (c) `origin_path` is now occupied; assert Undo refuses cleanly at preflight with zero overwrites and zero half-undone DB/disk split.
8. **Winner sent home twice & concurrent Send Home (`file_jobs`, Unit — Item 47):** (a) Send Home winner #1, then Send Home winner #2 from the same Workbench; assert previous winner is handled per rule (retired or kept) with clean buckets/links/Undo; (b) submit two Send Home jobs back-to-back targeting the same original/destination on `file-jobs`; assert zero overwrites and consistent DB.
9. **Identical bytes in 3 places & D49 Replace on a linked wallpaper (`upgrade` + `buckets`, Unit — Item 47):** (a) Identical original in `Wallpapers/`, `Archive/`, and `originals/` during Send Home leaves `Archive/` untouched and deletes nothing; (b) run D49 `upgrade::replace` on a Workbench-linked wallpaper, assert replacement does not inherit a false link, run `upgrade::undo`, and assert the original link resolves again.
10. **Readout link & end-to-end GTK workflow without browse regression (GTK off-screen — Items 46–47):** Open `Wallpapers/`, Send to Work via `Ctrl+Shift+W`, browse Workbench in sidebar (`Work` section) across nested subfolders, Compare 2 files, Send Home via `Ctrl+Shift+P`, verify `Work: <name> (N) ↗` readout chip jumps back to Workbench, delete Workbench externally and verify link hides quietly with zero errors; confirm parity checklist & baseline p95 input-to-viewer hold.

### 10 Must-Have Automated Tests Before Items 49–50 Can Be Accepted

1. **Table Mode → Compare → Table Mode exact round-trip (GTK off-screen — Item 49):** Enter Table Mode (`Alt+T`), pan/zoom to custom camera `(pan, zoom)`, select 4 cards in a Pile, launch Compare (`Ctrl+Shift+C`), dismiss 2, exit Compare; assert `content_stack` returns straight to `"table"` with side panels still hidden, exact `(pan, zoom)` restored, 2 survivors selected, and exiting Table Mode restores sidebar/filmstrip + survivor selection.
2. **LOD memory cap, extreme aspect clamp & post-exit release (Unit + GTK off-screen — Item 49):** Load 500 real/fixture images including `30,000×1,000`, `100×10,000`, and `1×1`; zoom through Tiers 0→1→2→3 and Peek (`Space`), plus 10× rapid `Alt+T` toggles; assert texture dimensions stay within tier long-edge caps, peak memory ≤ 220 MiB above idle, and RSS drops within 15 MiB two seconds after leaving Table Mode.
3. **4,000-card Overview anti-thrash & frame budget (Unit + GTK off-screen — Item 49):** Populate a 4,000-card board at Zoom-to-Fit; assert Tier 1 decode queue stabilizes (zero infinite LRU evict/re-decode loop), pan/zoom frame p95 ≤ 16.6 ms, and 0 main-loop stalls ≥ 50 ms.
4. **Corrupt / truncated JXL & HTML-as-PNG single-retry failure cache (Unit + GTK off-screen — Item 49):** Include truncated `.jxl`, 0-byte `.png`, and HTML text named `.png` in a Workbench; pan/zoom 50 frames; assert each fails decode exactly once until its `(size, mtime_ns)` changes, displays an honest error plate, and can be trashed via `Delete`.
5. **Filmstrip priority & `visible_busy_probe()` non-regression (Unit + `tools/baseline.py` — Item 49):** Verify `visible_busy_probe()` remains `true` while filmstrip workers are mid-decode (even with an empty channel), verify Table decode lane yields to visible filmstrip work, and confirm filmstrip scroll + folder switch stay within 5% of item 41 baseline.
6. **Modal keyboard safety & `1024×600` layout (GTK off-screen — Item 49):** At `1024×600` with long Workbench name, `Arrived` tray, and near-dup banner open, assert zero horizontal overflow past 1024 px; focus inline Pile rename (`F2`) and filter bar (`/`), send `g`, `t`, `space`, `Delete`, `Ctrl+A`, `Escape`, and assert zero files trashed and zero unintended board actions.
7. **Persisted layout wins over first-open clustering & live external arrivals (Unit + GTK off-screen — Item 50):** (a) Make a manual drag before delayed first-open clustering finishes and assert user edit cancels/wins over clustering; (b) save layout, externally add 3 files and edit 1 file in place, reopen/reconcile, and assert existing Piles stay intact, edited card refreshes in place, and 3 new files enter `Arrived`.
8. **Auto-Group, Explode, Merge & Rename-safe Undo/Redo (Unit — Item 50):** Verify `Auto-Group` touches ONLY loose cards (existing Piles untouched); verify `Explode` (single Pile and all Piles) + `Ctrl+Z` restores exact titles, fold states, orders, and positions; verify `F2` file rename rewrites layout Undo entries so `Ctrl+Z` moves the renamed file with zero ghost cards; verify Trash + Undo restores card to its Pile.
9. **Suggested Pile labels (`D54`) & `tags.sqlite3` untouched (Unit — Item 50):** Test with (a) no model / empty vectors, (b) mismatched model key, (c) weak/ambiguous centroid (assert unnamed, no forced bad guess), (d) swapping cards in an `'auto'` Pile updates/clears label, (e) adding cards to a `'user'` Pile preserves user title, and (f) `tags.sqlite3` bytes/rows are 100% untouched.
10. **Save Pile as Bucket & full GTK Pile → Compare → Send Home workflow (Unit + GTK off-screen — Item 50):** Save a Pile as a Bucket (`Ctrl+B`), verify Bucket view matches, edit Pile (Bucket unaffected), delete Bucket (Pile unaffected with `promoted_bucket_id == NULL`), and run full GTK workflow: open Workbench in Table Mode → drag cards into a Pile → Compare Pile (`Ctrl+Shift+C`) → Send survivor Home (`Ctrl+Shift+P`) → verify link in `Wallpapers/` and Undo.

---

## 3. Hands-On User Test Script (~15 Minutes)

*Plain-language test checklist for when the Table Mode canvas build is ready. Uses a small **copy** of a few pictures so your real wallpapers are never at risk.*

### Before You Start (1 minute)
- Make a temporary folder `~/Pictures/Test-Wallpapers/` and **copy** (don't move!) 6–8 wallpapers into it (include at least one big 4K image, one smaller below-4K image, and one very wide panorama if you have one).
- Put 2 of those test copies into a Bucket (e.g. `Test Favs`).
- Make sure Sharpr is open and showing `Test-Wallpapers/`.

### Part 1 — Send to Work & External Tools (3 minutes)
1. Pick one smaller test image in `Test-Wallpapers/` (one that is in `Test Favs`) and press **`Ctrl+Shift+W`** (Send to Work).
   - **Look for:** It moves cleanly out of `Test-Wallpapers/` into a new folder under `Work` in the sidebar (`originals/` inside it), and it still appears in `Test Favs`.
2. Open that new Workbench folder in your file manager (Dolphin/Nautilus). Drop in 8–10 extra test images—put a few inside a new subfolder `upscaled/`, a couple inside `rejected/`, and leave a couple loose.
   - **Look for:** Keep Sharpr open while you drop them. Within a couple of seconds, Sharpr notices the new files without freezing or jumping your scroll position.

### Part 2 — Sorting on the Table Canvas (5 minutes)
3. Click the Workbench in the sidebar and press **`Alt+T`** to open **Table Mode**.
   - **Look for:** Sidebar and filmstrip step aside cleanly. Images start grouped into framed Piles (with `rejected/` neatly folded). Text on Pile headers stays sharp and never overlaps the pictures inside.
4. **Test the feel:**
   - Scroll the mouse wheel (or pinch on touchpad) to zoom all the way out and all the way in over a picture. Does the picture stay pinned under your mouse cursor without drifting?
   - Hold **`Ctrl` + left-drag** right on top of a picture to pan the board. Also try dragging empty space and middle-dragging.
   - Hold **`Shift` + left-drag** on empty space to draw a selection box around several cards.
   - **Look for:** Smooth movement with zero stuttering. As you zoom in closer on a card, the thumbnail visibly sharpens instead of looking blurry.
5. **Test Piles & labels:**
   - Drag one loose card on top of another to form a new Pile. Drag a card out of a Pile to detach it.
   - Click a Pile header and press **`F2`** to type a custom name (try typing words with spaces and the letters `g`, `t`, `c`—nothing weird should happen on the board while typing!). Press `Enter`.
   - Press **`Shift+G`** to Explode a Pile, then press **`Ctrl+Z`** to Undo it. Click **Auto-Group** with a few loose cards and confirm it leaves your renamed Pile alone.
   - Press **`C`** on a Pile to fold and unfold it.
   - **Look for:** Everything feels immediate, Undo puts things right back where they were, and your custom Pile name stays put.
6. **Test Peek & Compare round-trip:**
   - Click a card and press **`Space`** to Peek at full sharpness; use `←`/`→` to step through neighbors, then press `Space` or `Escape` to close.
   - Click a Pile header and press **`Ctrl+Shift+C`** to open Compare. Pick a winner using `←`/`→`, then press `Escape` (Done).
   - **Look for:** You land straight back on the **Table canvas** at the exact same zoom and spot (not kicked out to the filmstrip!), with only your winning image(s) selected.

### Part 3 — Live Drops, Messy Edits & Window Size (3 minutes)
7. While Table Mode is still open, drop 2 more images into the Workbench folder from Dolphin, and open one existing Workbench image in Krita (or any editor), scribble on it, and hit Save.
   - **Look for:** The 2 dropped images collect quietly in the **`Arrived`** box in the corner (never scattering over your Piles). The edited image updates its picture right in place without moving.
8. Resize the Sharpr window down to a small size (roughly half a laptop screen, around `1024×600`).
   - **Look for:** All top-bar buttons stay reachable without overlapping or cutting off, and you still have plenty of room to see and drag cards.
9. Exit Table Mode (**`Alt+T`** or **`[← Done]`**), then press **`Alt+T`** to come back in.
   - **Look for:** Exiting brings back the sidebar and filmstrip smoothly (scroll the filmstrip quickly—it should feel just as snappy as before!). Coming back into Table Mode remembers every Pile and card position you arranged.

### Part 4 — Send Winner Home & Outside-Move Check (3 minutes)
10. Select your winning image in `upscaled/` and press **`Ctrl+Shift+P`** (Send Home). Check the suggested name (`<original>-upscaled.<ext>`), tweak it if you want, and confirm.
    - **Look for:** The winner moves into `Test-Wallpapers/`, takes over `Test Favs` bucket membership, and the original stays safely inside `Work/.../originals/` (nothing deleted!).
11. Click **Undo** on the notice that pops up—check that the winner goes back to `upscaled/` and the bucket follows—then Send Home one more time.
12. Switch to `Test-Wallpapers/` and hover over the sent-home winner.
    - **Look for:** The corner readout shows `Work: <name> (...) ↗`. Click it (or press the jump key) and confirm it takes you right back to that Workbench.
13. **Outside move test:** In Dolphin, copy or move another similar image from `Work/` into `Test-Wallpapers/` right next to its original. Switch back to Sharpr.
    - **Look for:** Sharpr spots the pair sitting in the same folder and offers a one-click fix (**Move original to Work & link** or **Keep both**) without moving anything behind your back.
14. **Cleanup:** When done, delete your `~/Pictures/Test-Wallpapers/` and test `Work/` folder in Dolphin, and delete the `Test Favs` bucket in Sharpr.

### How to Report What You Saw
Just reply with a short note on anything that felt off:
- **Which step number** (1–14) it happened on.
- **What you did** and **what happened instead** of what you expected.
- **How it felt:** smooth, slightly sluggish, confusing, or broken — and finish with **Accept**, **Improve *(short note)***, or **Reject**.
