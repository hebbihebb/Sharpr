# Sharpr Edit Mode & Edit Bench — Interaction and Visual Design Research

**Scope:** Interaction & visual design research for redesigning Sharpr's editing experience and Edit Bench (`GTK4`, desktop Linux, mouse + keyboard, `1024×600` to `4K`, darkroom-instrument aesthetic inspired by Strata and Zed).  
**Provenance tags used throughout:** `[code]` = verified directly in the Sharpr source/docs; `[sourced: <URL>]` = verified via web research; `[judgement]` = design analysis and proposal.  
**Hard invariants retained:** Never lose user data (original backup + restore guarantees safety); never degrade viewer or filmstrip speed.

---

## A. External Research & Lessons Learned

Each entry synthesizes what the tool or HCI study teaches, cites a verified source, and states what it means for Sharpr.

### A.1 Desktop & Mobile Photo Editors

| Subject | What It Says (incl. Backlash & Lessons) | Source | What It Means for Sharpr |
| --- | --- | --- | --- |
| **Apple Photos (macOS)** | Single `Edit` toggle (`Return`) exposes all edit tools in a structured right sidebar; edits commit in place visually while keeping the untouched original behind the scenes with a permanent **`Revert to Original`** escape hatch, `M` hold-to-peek original, and explicit `Duplicate` (`Cmd+D`) for branching. Eliminates "save-as anxiety." | [sourced: https://support.apple.com/guide/photos/edit-photos-and-videos-pht12df596f7/mac] | Clicking **Edit** must open an actual editor with all tools—not move a file. Saving in place *with an automatic original backup and permanent Restore Original* matches the mental model users expect, freeing Sharpr from the D51/D65/D66 file-moving contortions. `[judgement]` |
| **Google Photos (2025 Editor Redesign)** | Mid-2025 Material 3 Expressive redesign reorganized tools into AI-first carousels (`Auto`, `Actions`, `Markup`, `Filters`, `Lighting & Color`) and triggered intense user backlash: manual controls were buried behind extra taps to push AI ("Help Me Edit"), the active image preview shrank during crop, crop bounds lingered visually, sliders lost clear zero-snap/active-state indicators, and familiar tools moved or vanished. Google had to walk back several changes. | [sourced: Android Authority / 9to5Google / UX Collective 2025 redesign coverage via web search; e.g., Android Authority & 9to5Google mid-2025 editor rollout analyses] | **Anti-pattern warning:** Never shrink the image preview to fit bloated AI chrome, never bury deterministic manual tools (crop, light, export) under generative suggestions, and always give sliders tactile zero-detents and clear dirty-dot indicators when non-zero. `[judgement]` |
| **Lightroom Classic vs. Lightroom (CC)** | Classic offers infinite step-by-step **History**, zero-byte **Virtual Copies**, **Stacks** (grouping variants under one grid slot), and configurable **Edit In** external-editor round-trips (auto-stacking the returned TIFF/PSD beside the source), but suffers from dense multi-accordion right-panel walls. Cloud Lightroom simplifies the right panel into clean collapsible tool groups and manual **Versions** (named milestones), but lacks true virtual copies (forcing full file duplicates). | [sourced: Adobe Help / Lightroom comparison analyses via web search] | Steal Classic's **"Edit In" auto-linked round-trip** (launching GIMP/Krita and watching the returned file appear linked beside the original) and **lightweight non-destructive adjustment recipes**, while stealing Lightroom CC's **cleaner, single-focus tool panels** instead of Classic's giant accordion wall. `[judgement]` |
| **Capture One (Sessions & Variants)** | **Sessions** are real portable project folders on disk (`Captures`, `Selects`, `Output`, `Trash`) with zero catalog lock-in. **Variants** distinguish **Clone Variant** (`F3`/`F8`, carries current edits forward to branch a phone crop or B&W pass) from **New Variant** (`F2`/`F7`, clean slate from the original), displayed together in a **Variant Group** and comparable side by side. | [sourced: https://support.captureone.com/hc/en-us/articles/360002633357-The-concept-of-variants-in-Capture-One] | Directly validates the user's Bench intuition: a Bench workspace should be a real folder holding explicit **linked copies/variants** (`Clone` from current edit vs. `New Branch` from original) without forcing the user to move the library original out of `Wallpapers/`. `[judgement]` |
| **darktable (Module Overload & Ansel Fork)** | Exposes 60+ overlapping processing modules with raw math controls, deprecated-but-unremoved legacy tools, and minimal visual hierarchy—causing severe cognitive load, choice paralysis, and an "RTFM" wall. Core developer Aurélien Pierre forked it as **Ansel** specifically to cut UI bloat and restore coherent opinionated workflow. | [sourced: https://github.com/aurelienpierreeng/ansel] | **Hard constraint for Sharpr's Edit Mode:** "Expose all possible edit functions" must NOT mean dumping 40 sliders into one scrollable wall. Every tool gets one opinionated, modern control set inside a focused, progressive-disclosure panel. `[judgement]` |
| **Photomator & Pixelmator Pro** | Single-window dark native UIs where a **contextual right inspector** swaps cleanly to match the active tool (rather than stacking every tool simultaneously), toolbars dim/fade when dragging sliders so the image stays paramount, and a collapsible filmstrip enables fast stepping/batch sync without leaving Edit Mode. | [sourced: Pixelmator / Photomator UI documentation via web search (`pixelmator.com`)] | Directly supports a **contextual single-tool inspector** paired with a **collapsible filmstrip**—so `1024×600` gets maximum canvas while `1440×900`+ keeps fast filmstrip stepping alive. `[judgement]` |
| **Darkroom (macOS / iOS)** | Ultra-utilitarian, data-dense yet minimalist darkroom UI: hub-and-spoke tabs (`Crop`, `Adjust`, `Color`, `Filters`), crisp inline numerical feedback right next to sliders, and a narrow vertical tool strip on macOS rather than wide toolbars. | [sourced: Darkroom app product/UI documentation via web search (`darkroom.co`)] | Matches Sharpr's JetBrains Mono "precision instrument" identity (`design.md` Principle 2): tabular numeric readouts on every slider, tight vertical spacing, zero decorative fluff. `[judgement]` |
| **Windows Photos** | Flattened file-based commit model forcing a **"Save" (overwrite) vs. "Save a copy"** decision at exit. Simple mental model with zero hidden database confusion, but creates high overwrite anxiety because there is no built-in original backup or post-save revert. | [sourced: Windows Photos save/copy UX analyses via web search] | Offering **`Save` (replaces file + keeps automatic original backup)** alongside **`Save Copy`** captures Windows Photos' dead-simple file directness *without* its overwrite anxiety. `[judgement]` |
| **GNOME Loupe (GTK4 Crop/Edit)** | GNOME 47–48 added basic crop/rotate/flip to the fast Rust/GTK4 viewer (`glycin`-powered) while refusing to become GIMP: tools move out of hamburger menus onto clean direct-manipulation handles, aspect presets, `Ctrl+S` save, and `Esc` exit, keeping viewer speed intact. | [sourced: https://blogs.gnome.org/sophieh/2024/09/20/image-viewing-and-editing-in-gnome-47-and-beyond/ ; https://gitlab.gnome.org/GNOME/loupe] | Proves fast GTK4/Rust viewers can integrate direct-manipulation editing without turning into GIMP or regressing viewer speed—and reinforces moving edit tools *out* of context menus. `[judgement]` |
| **VSCO** | Extreme icon-only minimalism ("mystery-meat icons" without text labels) creates steep learnability friction despite looking sleek; however, its **Recipes** (copy-pasteable adjustment chains) excel at fast consistent grading across sets. | [sourced: VSCO UX critiques on `uxdesign.cc` via web search] | Never ship unlabeled mystery icons in Sharpr: pair icons with terse mono labels or clear keycaps (`design.md` Principle 5), and support **Copy / Paste / Sync Adjustments** across selected images. `[judgement]` |
| **Snapseed** | **"View Edits" stack** treats local adjustments as a transparent, re-editable chronological list of steps (re-open step 2 of 5, tweak or delete it, downstream steps recompute). Pain point: users sometimes get confused between non-destructive app state vs. flattened files seen by external apps. | [sourced: Snapseed "View Edits" non-destructive workflow guides via web search] | Inside Edit Mode, keep local adjustments (crop, straighten, tone, sharpen) as a live non-destructive stack during the session (and inspectable/resettable per step), then **bake clean standard pixels on Save** (with the untouched original backed up) so external tools, Wallslæd, and file managers always see real images. `[judgement]` |

### A.2 AI Image Editors, Staging Areas & Spatial Canvases

| Subject | What It Says | Source | What It Means for Sharpr |
| --- | --- | --- | --- |
| **Photoshop Contextual Task Bar & Generative Variations** | Bringing actions near the active selection reduces Fitts's Law travel and boosts AI discoverability, *but* floating bars over the image cause **occlusion fatigue** (users constantly drag them out of the way). Evaluating probabilistic AI variations inside a detached Properties panel breaks canvas flow; routing each generation to a non-destructive masked layer is the winning safety pattern. | [sourced: https://helpx.adobe.com/photoshop-elements/using/contextual-task-bar.html ; https://helpx.adobe.com/illustrator/using/contextual-task-bar.html ; UX reviews via web search] | **Do NOT float a toolbar over the image** (confirms `design.md` Principle 1). Dock edit controls on the edge, keep AI variations visible right beside/below the image (or on the Bench canvas), and treat probabilistic AI outputs as **staged candidates**—never auto-overwriting the active image. `[judgement]` |
| **InvokeAI Unified Canvas & Staging Area** | Generative outputs do *not* immediately overwrite the image or scatter into a global dump; they enter a **Staging Area** where the user flips through variations in context and clicks **Accept** or **Discard** (with an option to route batch runs straight to Gallery so the canvas doesn't lock). | [sourced: InvokeAI documentation & release notes (`invoke.ai`, `invoke-ai.github.io`) via web search] | **Crucial pattern for Sharpr's LAN ComfyUI jobs:** Long-running upscales and cleanups are probabilistic and slow (minutes). Land them in an inline **Staging Strip** (for 1 image) or on the **Bench Canvas** (for multi-variant/batch runs) with explicit `Apply` / `Keep on Bench` / `Discard`—never locking Browse or forcing a premature file move. `[judgement]` |
| **Krea Canvas / Midjourney Web Editor / FLORA AI** | Three distinct AI paradigms: **Krea** (live freeform drawing board), **Midjourney Web Editor** (consolidated single-image workspace merging crop, inpaint mask, pan/zoom, and history), and **FLORA AI** (node-lite visual branching canvas where one source image visibly wires to multiple upscale/edit branches so lineage is legible at a glance). | [sourced: Midjourney, Krea, and FLORA AI product/UX analyses (`midjourney.com`, `flora.ai`) via web search] | Combine **Midjourney Editor's consolidated single-image focus** (crop + mask + presets in one mode, not separate modal islands) with **FLORA's visual lineage branching** on the Bench Canvas—*without* ComfyUI's node-graph parameter wiring (D59's zero-node-graph restraint remains smart). `[judgement]` |
| **Figma (Sections), Miro, PureRef, Kosmik** | **PureRef:** zero-chrome neutral dark spatial board + fast auto-pack (`Ctrl+Alt+P`). **Figma Sections:** open titled containers with screen-clamped headers so contents stay visible rather than hidden behind folder icons. **Kosmik:** spatial board + side inspect panel bridging macro organization with micro detail. **Miro:** directional keyboard nav + LOD degradation at wide zoom. | [sourced: PureRef (`pureref.com`), Kosmik (`techcrunch.com`), and Sharpr's prior `docs/research/workbenches/canvas-design.md` §1] | Sharpr's existing `TableCanvas` (`GtkSnapshot`, 4-tier LOD, screen-clamped headers) is already halfway to a best-in-class spatial Bench. What it lacks is **explicit parent→child lineage frames/connectors**, **live job ghost cards**, and **direct edit/finish controls** so it works as a visual studio instead of a passive pile sorter. `[judgement]` |

### A.3 Foundational HCI Literature

| Concept & Authors | What It Says | Source | What It Means for Sharpr |
| --- | --- | --- | --- |
| **Side Views** (Terry & Mynatt, UIST 2002) | In open-ended visual tasks, users should see live, persistent, on-demand previews of command outcomes *before* committing, eliminating blind trial-and-error cycles. | [sourced: https://doi.org/10.1145/571985.571996] | Crop aspect/saliency framing, straighten/rotate, light/color sliders, sharpen, and resize/format estimates must preview **live on the canvas** before touching disk. Show exact resulting dimensions and file-size/upscale cautions live. `[judgement]` |
| **Variation in Element and Action / Parallel Pies** (Terry, Mynatt, Nakakoji & Yamamoto, CHI 2004) | Creative users rarely work in a single linear undo history; they develop **multiple alternatives in parallel** (e.g., comparing 2 upscalers + a phone crop + a ChatGPT pass) and need workspaces that embed alternatives together, manipulate them independently or together, and compare them side by side. | [sourced: https://doi.org/10.1145/985692.985782] | Explains *why* Sharpr needs **both** in-place Edit Mode (linear finishing of 1 image) **and** the Edit Bench (parallel exploration of variants). Linear undo handles tweaks; the Bench Canvas handles parallel branches. `[judgement]` |
| **Creativity Support Tools** (Ben Shneiderman, CACM 2002 / 2007) | Effective creative tools provide **"low thresholds, high ceilings, and wide walls"**—instant entry for simple fixes, deep capability for hard work, rich history/backtracking, and zero friction when switching between exploratory paths. | [sourced: https://doi.org/10.1145/570907.570945 ; https://doi.org/10.1145/1323688.1323689] | Low threshold = 1 keypress (`Alt+E`) to crop/tweak and `Ctrl+S` to save with auto-backup. High ceiling = LAN ComfyUI presets, mask inpainting, GIMP round-trip, batch sync. Wide walls = branching onto the spatial Bench Canvas whenever a job becomes multi-variant. `[judgement]` |
| **Modes & Mode Errors** (Jef Raskin, Larry Tesler, NN/g) | Modes cause **mode slips** when the user forgets what state the system is in and triggers an unintended action. Modes are justified only when heavily signaled, visually distinct, easy to exit, and free of conflicting gestures. | [sourced: https://www.nngroup.com/articles/modes/] | Keep Browse vs. Edit unmistakably signaled (accent hairline + persistent `EDIT` bar + docked tool rail) and **never mix infinite-canvas drag-pan with crop/brush drag** on the same surface (the main pitfall of a pure canvas editor). `[judgement]` |
| **User Control & Freedom / Undo** (Jakob Nielsen, NN/g Heuristic #3) | Provide a clear "emergency exit" and ubiquitous Undo rather than scary confirmation dialogs. Users experiment boldly only when every action is trivially reversible. | [sourced: https://www.nngroup.com/articles/user-control-and-freedom/] | Replace modal "where should this move?" anxiety with **Save (auto-backs up original)** + **Undo** + permanent **Restore Original** even weeks later. Reserve confirmations solely for truly irreversible actions (e.g., permanently purging backups). `[judgement]` |
| **Progressive Disclosure** (Jakob Nielsen, NN/g) | Defer secondary/advanced controls to clean, predictable second layers so the primary surface stays fast, scannable, and low-error—while remaining 1 click/key away for power users. | [sourced: https://www.nngroup.com/articles/progressive-disclosure/] | Keep Browse quiet (one `Edit Alt+E` button). Inside Edit Mode, show a clean 7-tool rail and reveal **only the active tool's panel** (plus collapsible advanced sub-sections like WebP quality or Sharpen masking). `[judgement]` |

---

## B. Blunt Design Critique of Current Sharpr

Grounded directly in the current codebase (`sharpr/src/ui/` and `docs/reference/`).

### 1. The `Edit` Verb Is a Bait-and-Switch Trapdoor
* **What exists `[code]`:** Outside a workspace, right-clicking an image (`ui/image_menu.rs:40-49`) hides Crop, Crop for Phone, Duplicate, and every ComfyUI preset. The only edit verb offered is **`Edit` (`Ctrl+Shift+W`)**—whose doc comment literally says: *"Moves the images into fresh workspaces on the Edit Bench"* (`image_menu.rs:9-10`). Invoking `Edit` on one image physically moves the file into `~/Pictures/Sharpr Edits/<name>/originals/` (`workbenches.md:9`) and calls `open_workspace_on_table` (`workbench_sidebar.rs:1027-1031`), closing the viewer and dumping you onto a Table canvas containing **one lonely card**.
* **Why it fails `[judgement]`:** In every image app on earth, "Edit" means *"show me the edit tools on this picture."* In Sharpr today, "Edit" teleports your file to another folder, hides the viewer, shows you a 1-card canvas with *zero* edit controls on screen, and forces you to right-click that card *again* just to find `Crop Copy…`. For a user who dislikes chunky menus and dialogs, that is pure hostility.

### 2. Moving Originals Instead of Backing Them Up Poisoned the Entire UX
* **What exists `[code]`:** Because D51/D65/D66 insisted originals can never be modified *and* must be moved out of `Wallpapers/` to avoid near-duplicates, the UI grew an astonishing apparatus of filesystem plumbing:
  * **Split finishing verbs:** `home_label()` (`workbench_sidebar.rs:144-150`) dynamically switches between `Copy Winner Home…` (legacy flat bench) and `Send Home…` (workspace).
  * **Checkbox archaeology in Send Home (`workbench_sidebar.rs:1766-1870`):** Users are confronted with three different label variants (`"Use the original's name"`, `"Make it the new original (use the original's name)"`, `"Use the original's name (original kept in originals/)"`), plus notes about moving earlier winners back and a `"Keep both"` checkbox.
  * **Abort plumbing:** Cancelling an edit session requires `Return Original & Discard Drafts` (`workbench_sidebar.rs:1694-1717`).
  * **Cross-drive cliff:** `Edit` refuses images on another drive (`edit-workspaces-plan.md:54`), while shortcuts quietly take a different code path leaving the original `"Elsewhere"`.
  * **Wallpapers vanish while editing:** Starting a 3-minute ComfyUI upscale immediately yanks the wallpaper out of `Wallpapers/` (`comfy_controller.rs:321-325` → `begin_bench_edit`), even before you know whether the AI result is usable!
* **Why it fails `[judgement]`:** Every single one of those edge cases and checkboxes exists solely to work around *"originals may never be replaced, even with a backup."* Backing up the original on save and keeping Bench workspaces as **copies** deletes 80% of this conceptual debt overnight.

### 3. Every Edit Function Is an Isolated Modal Island
* **What exists `[code]`:**
  * `Crop Mode` (`ui/crop_mode.rs:595-764`) only crops. It cannot rotate 90°, straighten a crooked horizon, flip, tweak exposure/contrast, sharpen, mask a logo, or trigger an upscale. Its top bar packs 12 controls (`CROP`, `16:9`, `Phone`, `Free`, `More`, Turn, dimensions, Format dropdown, `To Edit Bench…`, `Cancel Esc`, `Save Copy Enter`) and exits the moment you press Enter.
  * `Mask Mode` (`ui/mask_mode.rs:241-280`) is a completely separate modal (`CLEAN`, `Box | Brush`, `Undo`, `Clear`, `Cancel Esc`, `Run Enter`) that can only be reached by right-clicking a mask-requiring ComfyUI preset inside a workspace. You cannot even see an eraser or feather control, and you cannot crop and clean in one session.
  * `Export` (`ui/export_dialog.rs:93-282`) is a chunky 460×480 modal sheet whose top third is a paragraph explaining where files will *move*, a `Destination: [Edit Bench | Folder only]` toggle, and a `Subfolder` text box (`exported` / `compressed`) with stage-name validation errors.
  * `ComfyUI presets` (`ui/image_menu.rs:50-63`, `ui/window/comfy_controller.rs:181-350`) exist *only* inside right-click menus, are hard-restricted to `count == 1` (impossible to batch-upscale 10 images!), and report minutes-long jobs solely inside a single ephemeral `ReceiptLine` progress bar (`comfy_controller.rs:214-222`).

### 4. External Edits Require Three Separate Bookkeeping Verbs
* **What exists `[code]`:** To round-trip with GIMP, Krita, or ChatGPT, Sharpr currently exposes **three** separate manual-wiring features: `Add as Edit of…` (`ui/window/add_edit.rs:108`), `Add External Edit…` (`add_edit.rs:251`), and `Assign to Original…` (`workbench_sidebar.rs:1600`)—all backed by file choosers, similarity picker sheets, and `External` warning cues (`bench_edit.rs:71-77`). Yet there is **no `Open in GIMP / Krita…` action** that hands a working copy to an external editor and watches for its save!
* **Why it fails `[judgement]`:** The app makes *you* act as the librarian connecting files after the fact instead of initiating the round-trip cleanly.

### 5. Table Mode (The Canvas) Is Underpowered as an Edit Bench
* **What exists `[code]`:** `TableCanvas` (`ui/table/canvas.rs`) and `TablePage` (`ui/table_page.rs`) are engineered beautifully for 60–120 fps panning/zooming, LOD textures, and manual piles. **However:**
  * Its top bar (`table_page.rs:71-183`) is strictly a **sorting** bar: `TABLE · <source> · N · saved | Make Pile G · Arrange ▾ · Pile ▾ | Fit 0 · 100% · Map M · Compare · Done Esc`. There are zero edit triggers, zero job indicators, and zero finish buttons on the bar.
  * `CardMeta` (`table/canvas.rs:138-149`) only knows `resolution`, `upscaled`, `subfolder`, and `OriginalBadge` (`Original` / `InWork`). **It draws zero lineage relationships** between an original and its crop/upscale/external children—even though `edit_lineage` already exists in SQLite (`bench_edit.rs:93`)!
  * Meanwhile, the Edit Bench overview (`bench_edit.rs:231-284`) uses the 1D filmstrip to show one "cover" per workspace, forcing a clumsy 3-hop dance: `Sidebar → Edit Bench → Cover Filmstrip → Double-click Cover → Per-Workspace Table → Right-click Card → Crop/Upscale`.

### 6. Catalogue: Where Sharpr Forces the User to Think About Files Instead of Pictures
1. **Before editing:** *"Is this image in a workspace yet, or still outside one? Why are Crop and Upscale missing from my right-click menu?"* (`image_menu.rs:40-49`)
2. **Starting an edit:** *"Did clicking Edit just move my wallpaper out of `Wallpapers/`? What drive is it on?"* (`edit-workspaces-plan.md:54`)
3. **Exporting:** *"Should Destination be `Edit Bench` or `Folder only`? Is `compressed` a valid stage subfolder name?"* (`export_dialog.rs:106-150`, `264`)
4. **In Crop Mode:** *"What does `To Edit Bench…` do vs. `Save Copy`?"* (`crop_mode.rs:730-763`)
5. **Managing external edits:** *"Do I right-click the original (`Add External Edit…`), the new file (`Add as Edit of…`), or the bench file (`Assign to Original…`)?"* (`add_edit.rs`, `workbench_sidebar.rs:1600`)
6. **Finishing:** *"Why does this button say `Copy Winner Home…` here and `Send Home…` there? Should I tick `Make it the new original`? What happens to the earlier winner?"* (`workbench_sidebar.rs:144-150`, `1766-1870`)
7. **Abandoning work:** *"Which button puts my original back where it came from without deleting it?"* (`Return Original & Discard Drafts`, `workbench_sidebar.rs:1694`)

---

## C. Three Genuinely Different Directions for "Edit Mode + Bench"

All three directions share the new user-approved **data safety foundation** `[judgement]`:
* **In-place Save with Automatic Original Backup:** Saving edits to a library image snapshots the pristine original bytes once into Sharpr's protected backup store (never overwritten, indexed by path/fingerprint) and atomically replaces the active file (keeping buckets and Wallslæd intact). **`Restore Original`** is permanently available—even months later—and undoable.
* **Edit Bench Uses Linked Copies, Never Moves Originals:** Sending an image to the Edit Bench (explicitly, or when creating parallel variants / batch AI jobs) **copies** the image into `~/Pictures/Sharpr Edits/<project>/` and records a live link to its library original. The library original stays untouched in `Wallpapers/` until you explicitly **Apply to Original** (which backs up the old original and promotes the winner).

Where the three directions genuinely diverge is **interface architecture, spatial layout, tool exposure, and how Edit Mode relates to the Bench Canvas**.

---

### Direction 1: "Docked Darkroom Inspector + Separate Bench Canvas"
*(Closest to Lightroom CC / Photomator / Apple Photos / Zed right-dock)*

* **One-sentence idea:** Pressing `Alt+E` (or clicking `Edit`) slides open a scrollable right-hand Darkroom Inspector beside the live viewer and filmstrip, exposing every edit function in collapsible sections for direct in-place editing, while a separate **Edit Bench** (upgraded Table Mode) handles multi-variant projects via explicit `Send to Bench`.

#### Pixel Layouts
**At `1440×900` (Filmstrip stays open; Sidebar auto-hides):**
```text
┌───────────────────┬─────────────────────────────────────────┬──────────────────────────────┐
│ FILMSTRIP (190px) │ EDIT  lake.jpg · 3840×2160  [Before \]  │ [Bench] [Copy] [Save Ctrl+S] │ 42px
├───────────────────┼─────────────────────────────────────────┼──────────────────────────────┤
│ ┌───────────────┐ │                                         │ ▾ CROP & GEOMETRY        [↺] │
│ │ 1  [thumb]    │ │                                         │   [16:9][Phone][Free][More▾] │
│ └───────────────┘ │                                         │   Straighten ───●───  +0.0°  │
│ ┌───────────────┐ │                                         │   [↺90][↻90][⇄][⇅]  [Turn X] │
│ │▶2  [ACTIVE]  ●│ │           LIVE EDIT CANVAS              │ ▾ LIGHT & COLOR          [↺] │
│ └───────────────┘ │             (950 × 826 px)              │   Exposure   ───●───  +0.00  │
│ ┌───────────────┐ │                                         │   Contrast   ───●───     0   │
│ │ 3  [thumb]    │ │                                         │   Highlights ───●───     0   │
│ └───────────────┘ │                                         │   Shadows    ───●───     0   │
│                   │                                         │   Temp/Tint/Vibrance/Sat ... │
│                   │                                         │ ▸ DETAIL (Sharpen/Denoise)   │
│                   │                                         │ ▸ CLEAN / MASK (Inpaint)     │
│                   │                                         │ ▸ AI / COMFYUI (3 presets)   │
│                   │                                         │ ▸ EXTERNAL APPS (GIMP/Krita) │
│                   │                                         │ ▸ EXPORT / RESIZE            │
├───────────────────┴─────────────────────────────────────────┴──────────────────────────────┤
│ 100% · Fit  |  Edited (backup kept) [Restore Original]  |  Jobs: 1 running (SeedVR 62%) [▾]│ 32px
└────────────────────────────────────────────────────────────────────────────────────────────┘
  ← 190 px →         ← 950 px →                                ← 300 px Inspector →
```

**At `1024×600` (Filmstrip collapses; toggleable overlay via `F9`):**
```text
┌──────────────────────────────────────────────────────────┬─────────────────────────────────┐
│ [☰] EDIT  lake.jpg  [\] │ [Bench] [Copy] [Save] [Done]   │ (42px unified header)           │
├──────────────────────────────────────────────────────────┼─────────────────────────────────┤
│                                                          │ ▾ CROP & GEOMETRY           [↺] │
│                                                          │   [16:9][Phone][Free][More▾]    │
│                  LIVE EDIT CANVAS                        │   Straighten ──●──  0.0°        │
│                   (744 × 526 px)                         │ ▾ LIGHT & COLOR             [↺] │
│                                                          │   Exposure   ──●── +0.00        │
│                                                          │   Contrast   ──●──    0         │
│                                                          │ ▸ DETAIL / CLEAN / AI / EXT...  │
├──────────────────────────────────────────────────────────┴─────────────────────────────────┤
│ Fit 100%  |  Has original backup [Restore]   |  Jobs: idle                                 │ 32px
└────────────────────────────────────────────────────────────────────────────────────────────┘
  ← 744 px →                                                 ← 280 px Inspector →
```

* **Tool exposure:** Every tool lives in one right-hand vertical accordion inspector (`Crop & Geometry`, `Light & Color`, `Detail`, `Clean / Mask`, `AI / ComfyUI`, `External Apps`, `Export / Resize`). Expanding `Crop` activates handles on the canvas; expanding `Clean / Mask` activates `Box`/`Brush`/`Eraser` on the canvas.
* **Save / Copy / Bench / Revert:** `Save` (`Ctrl+S`) renders edits in place + snapshots original backup. `Save Copy` (`Ctrl+Shift+S`) writes a new file (format/folder popover). `Send to Bench` (`Ctrl+Shift+W`) copies the image (and current recipe if dirty) into `Sharpr Edits/<name>/` with a link to the original. `Restore Original` sits in the bottom status strip whenever a backup exists.
* **Variants & Before/After:** Hold `\` (or click `Before`) for instant original flash; `Shift+\` toggles split wipe. Variants live in a separate Bench view (not visible inline unless you open the Bench).
* **Filmstrip:** Stays visible at `≥ 1280 px` (`190 px` wide); auto-collapses at `1024×600` (overlay via `F9`). Stepping `↑`/`↓` switches the active edited image (auto-keeping unsaved recipes per image in memory or prompting on exit).
* **Multi-image editing:** Select N images in filmstrip → `Copy Adjustments` (`Ctrl+Shift+C`? No, `Ctrl+Alt+C` / `Sync…` button at inspector top) applies tone/detail/crop-ratio to all selected; ComfyUI preset buttons show `Run on 10 selected`; Export panel shows `Export 20 selected`.
* **Long-running AI jobs:** Bottom 32 px Zed-style status bar hosts a global `Jobs` pill (`Jobs: 2 running · 1 ready`). Clicking opens a compact popover listing progress, Cancel, and `Open Result` / `Open on Bench`. User can browse freely while jobs run.
* **Keyboard map:** Browse `Alt+E` opens Edit; inside Edit: `1`–`7` jump/expand accordion sections, `\` hold before/after, `Ctrl+S` Save, `Ctrl+Shift+S` Save Copy, `Ctrl+Z`/`Ctrl+Shift+Z` undo/redo, `Alt+T` jump to Bench Canvas, `Esc` Done.
* **Open & Close:** Opens in place (sidebar collapses, inspector slides in). Closing with unsaved edits shows an inline bar banner: `Unsaved edits · [Save] [Discard] [Keep Editing]` (no modal popup!).
* **Role of Table Canvas (Bench):** Separate mode (`Alt+T` or sidebar `Edit Bench`). Shows all active Bench projects on one zoomable board (or one project per board) with framed original+variant groups and a top action strip (`Edit`, `Compare`, `Apply to Original`, `Discard`).
* **Where the canvas is wrong here `[judgement]`:** Because Edit and Bench are two distinct rooms, a 2-step workflow (`Crop 16:9` → `Upscale 4K` → `Compare` → `Apply`) forces a room transition from Edit Inspector to Bench Canvas and back. And the vertical accordion panel risks **darktable/Lightroom scroll-fatigue** on `1024×600` (526 px height cannot show Crop + Light + AI without constant scrolling).

---

### Direction 2: "Unified Spatial Edit Canvas" (Canvas-First Studio)
*(Closest to Figma + PureRef + FLORA AI + Krea)*

* **One-sentence idea:** `Edit` zooms the active image directly onto an infinite darkroom **Edit Canvas** where local edits happen directly on the framed artboard via a compact bottom tool dock, and every fork, AI upscale, phone crop, or external save spawns a **visibly wired child card beside its parent**—merging Edit Mode and Edit Bench into one continuous spatial surface.

#### Pixel Layouts
**At `1440×900` (Full spatial canvas; zoomed in = single image, zoomed out = variant tree):**
```text
┌────────────────────────────────────────────────────────────────────────────────────────────┐
│ EDIT CANVAS  lake.jpg · 3 cards  | [Fit 0] [100%] [Compare] [Layout: Tree▾] | [Done Esc]   │ 42px
├────────────────────────────────────────────────────────────────────────────────────────────┤
│                                                                                            │
│   ┌─ ORIG · Wallpapers/lake.jpg ──┐        ┌─ 16:9 CROP (ACTIVE) ───────────┐              │
│   │ 2560×1440 JPG                 │───────►│ 2560×1440 · Exp +0.3 · Sharp   │              │
│   │ [       original thumb      ] │   │    │                                │───────► ┌──┐ │
│   └───────────────────────────────┘   │    │      [ LIVE EDITABLE ARTBOARD ]│         │⚡│ │
│                                       │    │        (handles/mask live here)│  SeedVR │64│ │
│                                       │    └────────────────────────────────┘  4K job │% │ │
│                                       │                                               └──┘ │
│                                       └───► ┌─ PHONE 19.5:9 ────────────────┐              │
│                                             │ 1080×2340 PNG · [Save Copy]   │              │
│                                             └───────────────────────────────┘              │
│                                                                                            │
│  ┌─ ACTIVE TOOL DRAWER (only when a tool is clicked, 46px tall, docked above dock) ─────┐  │
│  │ 16:9  Phone  Free  More▾ | ↺90 ↻90 ⇄ ⇅ | Angle ─●─ 0.0° | [Apply] [Branch Copy]      │  │
│  └──────────────────────────────────────────────────────────────────────────────────────┘  │
├────────────────────────────────────────────────────────────────────────────────────────────┤
│ [Crop C][Adjust A][Detail D][Clean M][AI ▾ U][External ▾ X][Export E] | [Apply to Orig] [S]│ 44px
└────────────────────────────────────────────────────────────────────────────────────────────┘
  Full 1440 px width · Canvas height = 768 px (with drawer) / 814 px (dock only)
```

**At `1024×600` (Zoomed into active artboard by default):**
```text
┌────────────────────────────────────────────────────────────────────────────────────────────┐
│ EDIT  lake.jpg · 3 cards      | [Fit 0] [Compare]     | [Apply to Orig] [Done Esc]         │ 42px
├────────────────────────────────────────────────────────────────────────────────────────────┤
│                                                                                            │
│                          ACTIVE ARTBOARD (980 × 456 px)                                    │
│                      (zoom out / pan to see sibling cards)                                 │
│                                                                                            │
│  ┌─ Tool strip (46px): [16:9][Phone][Free][More▾] | ↺ ↻ ⇄ ⇅ | ─●─ 0.0° ─────────────────┐  │
├──┴──────────────────────────────────────────────────────────────────────────────────────┴──┤
│ [Crop C] [Adjust A] [Detail D] [Clean M] [AI U] [Ext X] [Export E] | [Branch] [Save Ctrl+S]│ 44px
└────────────────────────────────────────────────────────────────────────────────────────────┘
```

* **Tool exposure:** Bottom 44 px docked instrument bar exposes all 7 tool families (`Crop`, `Adjust`, `Detail`, `Clean`, `AI`, `External`, `Export`). Clicking one opens a slim horizontal parameter strip (46 px) or compact right-anchored card (for multi-slider `Adjust`) docked cleanly above the bar.
* **Save / Copy / Bench / Revert:** Every edit on the active artboard previews live. **`Save` (`Ctrl+S`)** commits the selected card back to the library file (auto-backing up the original). **`Branch` (`B`)** forks a child card wired to the current card on the canvas (for Phone crop or alt grade) and persists the project to the Bench folder. **`Restore Original`** is literally clicking the wired `ORIG` card and pressing `Apply to Original`.
* **Variants & Before/After:** Spatial by nature—variants sit wired horizontally (`ORIG → Crop → SeedVR 4K`, `ORIG → Phone`). Select any 2 cards + `Space` or `Compare` for Split/Flip; hold `\` on any edited card to flash its parent/original in place.
* **Filmstrip:** Collapses completely (same as current Table Mode). Multi-image selection opens all N images as parallel top-level rows on the canvas (`lake.jpg → …`, `ridge.jpg → …`).
* **Multi-image editing:** Lasso or `Ctrl+Click` 10 cards on the canvas → click `AI → SeedVR 4K` → 10 ghost job cards immediately sprout to the right of their parents with live progress bars! `Copy/Paste Style` copies tone/detail settings between selected cards.
* **Long-running AI jobs:** Ghost cards physically materialize on the canvas wired to their parent card with live step progress (`14/20 · 64% · Cancel`). Leaving the canvas keeps jobs running in the global Browse status pill; returning shows finished cards snapped into place.
* **Keyboard map:** Browse `Alt+E` opens Edit Canvas zoomed to active image; `0` fits whole tree; `F` zooms to active card; `C`/`A`/`D`/`M`/`U`/`X`/`E` switch tools; `Space` full-res Peek; `\` before/after; `Ctrl+S` Save; `Esc` exits active tool → exits canvas.
* **Open & Close:** `Alt+E` smoothly zooms viewer into the artboard. If only 1 card was edited and saved, no Bench folder clutter is left behind; if branches/AI jobs exist, the board persists automatically as a Bench workspace.
* **Role of Table Canvas:** Table Mode *is* the Edit Canvas. In Browse, `Alt+T` opens a folder/bucket on the same canvas (read-only sorting until you click a tool to start editing any card!).
* **Where the canvas is ACTUALLY wrong `[judgement]`:**
  1. **Severe mode-error & gesture collision (Raskin/Tesler):** On a 2D infinite canvas, Left-drag pans space, moves cards, draws crop boxes, AND paints inpaint masks. Even with strict rules (*"pan with Ctrl+drag or empty space"*), accidentally dragging slightly outside a crop handle pans the entire artboard away—infuriating during precision work.
  2. **Poor slider ergonomics:** A 46 px horizontal strip cannot comfortably hold 10 Tone & Color sliders (Exposure, Contrast, Highlights, Shadows, Whites, Blacks, Temp, Tint, Vibrance, Saturation) without either horizontal scrolling or popping open a floating side box anyway.
  3. **Loses the filmstrip:** Rapidly stepping through 30 wallpapers to crop/tweak them one-by-one is much slower without a live vertical filmstrip.

---

### Direction 3: "The Instrument Studio" (Slim Tool Rail + Contextual Drawer + Inline Variant Strip + Expandable Bench Canvas)
*(Inspired by Zed + Strata + Capture One Variants + InvokeAI Staging Area + Snapseed)*

* **One-sentence idea:** `Edit` (`Alt+E`) opens a crisp Zed-style **44 px Right Tool Rail** exposing all 7 edit tools plus a single-focus **256 px Contextual Inspector Drawer** (only the active tool is open—zero accordion scroll walls, collapses to 0 px via `Tab`) and a conditional **80 px Bottom Variant & Staging Strip** (InvokeAI-style) that shows `ORIG`, live recipes, running AI job slots, and external saves inline—while `Alt+T` / `Bench ↗` expands the exact same linked variants onto the upgraded **Lineage Bench Canvas** whenever work grows beyond a few iterations.

#### Pixel Layouts
**At `1440×900` (Filmstrip visible, Drawer open, Staging Strip shown because image has variants/job):**
```text
┌────────────────┬──────────────────────────────────────────────────┬──────────────────────┬────┐
│ [F9] STRIP     │ EDIT  lake.jpg · 3840×2160 PNG   [Backup ✓]      │ [Bench ↗] [Copy] [Save] │42px
├────────────────┼──────────────────────────────────────────────────┼──────────────────────┼────┤
│ ┌────────────┐ │                                                  │ CROP & GEOMETRY  [↺] │[⊞C]│
│ │ 1 [thumb]  │ │                                                  │ ──────────────────── │[◐A]│
│ └────────────┘ │                                                  │ Ratio                │[◈D]│
│ ┌────────────┐ │                                                  │ [16:9][Phone][Free]  │[✦M]│
│ │▶2 [ACTIVE]●│ │               LIVE VIEWER CANVAS                 │ [16:10][21:9][More▾] │[⚡U]│
│ └────────────┘ │                 (950 × 746 px)                   │                      │[↗X]│
│ ┌────────────┐ │                                                  │ Orientation          │[⤓E]│
│ │ 3 [thumb]  │ │        [clean image — zero floating HUDs]        │ [Turn X] [↺90] [↻90] │────│
│ └────────────┘ │                                                  │ [Flip H] [Flip V]    │[|\]│
│ ┌────────────┐ │                                                  │                      │[⊞T]│
│ │ 4 [thumb]  │ │                                                  │ Straighten   0.0°    │    │
│ └────────────┘ │                                                  │ ─────────●─────────  │    │
│                │                                                  │                      │    │
│                │                                                  │ Frame    3840 × 2160 │    │
│                ├──────────────────────────────────────────────────┤ [Centre C] [Auto-Fit]│    │
│                │ VARIANTS · Bench linked          [Compare] [Bench ↗]                    │    │
│                │ [ORIG 2.5K] → [●16:9 Crop] → [⚡SeedVR 64% ×] [+]│ [Save as New Copy…]  │    │
├────────────────┴──────────────────────────────────────────────────┴──────────────────────┴────┤
│ Fit 100%  |  Recipe: Crop 16:9 · +0.2 EV  |  [Restore Original]  |  Jobs: 1 active [▾]   │32px
└───────────────────────────────────────────────────────────────────────────────────────────────┘
  ← 190 px →       ← 950 px →                                         ← 256 px →            44px
```
*(When editing an image with no variants/jobs yet, the 80 px Staging Strip is hidden—giving the canvas the full `950 × 826 px`!)*

**At `1024×600` (Filmstrip auto-folds; Inspector Drawer open = `724 px` canvas; Drawer collapsed via `Tab` = `980 px` canvas!):**
```text
┌───────────────────────────────────────────────────────────────────┬──────────────────────┬────┐
│ [☰] EDIT  lake.jpg · 3840×2160      [\] [Bench ↗] [Copy] [Save]   │ [Done Esc]           │42px
├───────────────────────────────────────────────────────────────────┼──────────────────────┼────┤
│                                                                   │ CLEAN / MASK     [↺] │[⊞C]│
│                                                                   │ ──────────────────── │[◐A]│
│                        LIVE VIEWER CANVAS                         │ Tool  [Box R][Brush B│[◈D]│
│                          (724 × 526 px)                           │       [Eraser E]     │[✦M]│
│                                                                   │ Size   32 px   [ ]   │[⚡U]│
│             (press Tab to collapse drawer → 980 × 526 px)         │ ────●──────────────  │[↗X]│
│                                                                   │ Feather 4 px         │[⤓E]│
│                                                                   │ ──●────────────────  │────│
│                                                                   │ Preset               │[|\]│
│                                                                   │ [Remove Logo (FLUX)▾]│[⊞T]│
│                                                                   │ 2 strokes  [Undo][Clr]    │
│                                                                   │ [  Run Clean   ↵  ]  │    │
├───────────────────────────────────────────────────────────────────┴──────────────────────┴────┤
│ Fit 100% · 72% | Clean · 2 regions | [Restore Original] | Jobs: idle                     │32px
└───────────────────────────────────────────────────────────────────────────────────────────────┘
  ← 724 px →                                                          ← 256 px →            44px
```

* **Tool exposure:** Every single edit capability is permanently visible on the **44 px Right Tool Rail** (icon + single-key cap, tooltips with full name):
  1. `C` **Crop & Geometry** — 16:9, Phone (19.5:9), Free, 16:10, 21:9, 3:2, 4:3, 1:1, Turn (`X`), Rotate 90° CCW/CW, Flip H/V, Straighten slider (`-45°..+45°` with auto-crop), subject-aware Auto-Frame & Centre (`C`), live pixel output readout + Below-4K / S25 enlargement warnings.
  2. `A` **Adjust (Light & Color)** — Exposure, Contrast, Highlights, Shadows, Whites, Blacks, Temperature, Tint, Vibrance, Saturation (all live GPU/fast-preview non-destructive sliders with double-click zero reset, keyboard nudge, tabular numbers, active dirty dot, and `Auto` / `Reset All`).
  3. `D` **Detail** — Sharpen (Amount, Radius, Masking), Denoise (Luminance, Color), plus D48 Real-Detail readout (`Real detail ≈ 1920×1080`) right above the sliders so you know when sharpening won't help and you need an AI upscale instead!
  4. `M` **Clean / Mask** — Box (`R`), Brush (`B`), Eraser (`E`), Size (`[ ]`), Feather, Undo/Clear strokes, ComfyUI mask-preset dropdown, and `Run Clean (Enter)`.
  5. `U` **AI / ComfyUI** — Flat list of all discovered LAN ComfyUI non-mask presets (`Upscale 4K SeedVR`, `Upscale 2×`, custom JSONs) with one-click **`Run`** (or **`Run on N selected`**), output resolution estimate, and live status of active runs for this image.
  6. `X` **External Apps** — One-click launchers (`Open in GIMP`, `Open in Krita`, custom configured apps, `Reveal Working Copy`, `Import External File…`). Launching copies the image to the Bench working folder and starts a live file watcher; saving in GIMP immediately drops the saved variant into the Staging Strip!
  7. `E` **Export & Resize** — Format (`PNG`, `WebP`, `Original`), WebP Lossless/Quality, Resize (`None`, `Fit Within W×H`, `Exact Width/Height`, `4K 3840×2160`, `S25 1080×2340`), Destination (`Same Folder`, `Wallpapers`, `Choose…`), unique filename preview, and `Export` (`Export N` for multi-select). Zero modal dialog!
* **Save / Copy / Bench / Revert:**
  * **`Save` (`Ctrl+S`):** Applies active recipe (or promotes selected Staging Strip variant) to the library image in place; snapshots the untouched original into Sharpr's backup vault on first edit.
  * **`Save Copy` (`Ctrl+Shift+S`):** Writes a new linked copy (e.g., `lake-phone.png` or to `Wallpapers/`) leaving the original untouched.
  * **`Send to Bench` (`Ctrl+Shift+W` or `Bench ↗`):** Explicitly copies the image into `~/Pictures/Sharpr Edits/<name>/` and opens/pins it on the Bench. Also happens *automatically and silently* (copy, never move!) when you run a ComfyUI preset or `Open in GIMP`—so your original in `Wallpapers/` never vanishes.
  * **`Restore Original`:** Always available in the status bar and top overflow whenever a backup exists; restores original bytes atomically with Undo.
* **Variants & Before/After:**
  * **Before/After:** Hold `\` for instant Original flash; click `[|\]` rail button (or `Shift+\`) to cycle `Off → Split Wipe → Side-by-Side` right inside the viewer!
  * **Inline Variant & Staging Strip (`80 px`, shown when variants/jobs exist):** Displays `[ORIG] → [Crop 16:9] → [⚡SeedVR 64%] → [GIMP v1]` horizontally right beneath the viewer. Click any tile to preview it in the big viewer; click `Apply to Original`, `Save Copy`, `Compare`, or `Bench ↗` (`Alt+T`).
* **Filmstrip:** Lives untouched on the left (`190 px`) at `≥ 1280 px`; auto-folds cleanly at `1024×600` (instant toggle with `F9`). Stepping `↑`/`↓` advances to the next photo while keeping the exact same tool drawer open—fast batch curation/cropping!
* **Multi-image editing:** Select N images in the filmstrip (in Browse or Edit Mode):
  * Top of Inspector shows a crisp batch pill: **`10 images selected`** with **`Copy / Sync Adjustments`** (checkboxes for Crop Ratio, Light & Color, Detail), **`Run AI on 10`**, and **`Export 10`**.
  * Queuing 10 ComfyUI upscales spawns a single batch Bench project (`Batch · 10 images`) and runs them sequentially/concurrently on the LAN server while you keep browsing.
* **Long-running AI jobs:** Two synchronized surfaces:
  1. **Inline** on the image's Staging Strip (a pulsing ghost slot `⚡ SeedVR 4K · 14/20 · Cancel`).
  2. **Global** in the 32 px bottom status strip across *every* mode (`Jobs: 2/10 running · 5 ready [▾]`). Clicking opens a calm Zed-style **Jobs Popover** (progress, cancel, `Review 5 Ready on Bench →`, `Retry Failed`).
* **Keyboard map:**
  * Browse: `Alt+E` enter Edit Mode; `Ctrl+Shift+G` enter Edit → Crop; `Ctrl+Alt+G` enter Edit → Crop (Phone); `Ctrl+E` enter Edit → Export; `Alt+T` enter Table / Bench Canvas.
  * Inside Edit Mode (type-to-search paused): `C` Crop, `A` Adjust, `D` Detail, `M` Clean/Mask, `U` AI/ComfyUI, `X` External, `E` Export, `Tab` collapse/expand inspector drawer, `\` hold Before/After, `Shift+\` cycle Split Wipe, `Ctrl+S` Save (with backup), `Ctrl+Shift+S` Save Copy, `Ctrl+Z` / `Ctrl+Shift+Z` Undo/Redo, `Alt+T` open variants on Bench Canvas, `F9` toggle filmstrip, `↑`/`↓` prev/next image, `Esc` Done.
* **Open & Close:** `Alt+E` toggles Edit Mode in place (zero navigation away from your folder/bucket!). Closing with unsaved local edits shows a non-blocking 36 px inline banner at the top of the viewer (`Unsaved edits on lake.jpg · [Save & Close ↵] [Discard] [Keep Editing]`). Running AI jobs continue uninterrupted in the background.
* **Where the Zoomable Canvas (Table) comes in — and how it evolves:**
  * Pressing `Alt+T` from Edit Mode (or clicking `Bench ↗`, or clicking `Edit Bench` in the sidebar) opens the **Lineage Bench Canvas** (evolving Sharpr's existing `TableCanvas`):
    1. **Lineage Subject Frames:** Each original and all its derived Bench copies sit inside an open Figma-style frame with **1 px orthogonal hairline connectors** showing derivation (`ORIG` ─┬─► `16:9 Crop` ──► `SeedVR 4K` and └─► `Phone 19.5:9`), plus a subtle `Applied ✓` marker on whichever version currently backs the library file.
    2. **Live Ghost Job Cards:** Running ComfyUI jobs appear right on the canvas as dashed cards wired to their parent (`⚡ SeedVR 4K · 14/20`), popping into crisp LOD thumbnails when complete.
    3. **Start AND Finish Edits Directly on the Canvas:** Selecting 1+ cards reveals a docked 38 px **Bench Action Strip** below the top bar (never floating over cards!): `[Edit Alt+E] [Crop] [AI Preset ▾] [Clean] [Open in GIMP] | [Compare] | [Apply to Original] [Save Copy] [Discard]`. No right-click menu hunting, no Send Home file-plumbing dialogs!
    4. **Batch Triage Superpower:** When 10 upscales finish, `Review 10 Ready on Bench` opens all 10 pairs (`ORIG ──► Upscaled`) cleanly arranged in a two-column or framed layout on the canvas so you can zoom, `Space` Peek, `Compare`, mark winners, and hit **`Apply 6 Winners to Originals`** in one shot (each original automatically backed up).
* **Why the canvas can ALSO be wrong for some tasks `[judgement]`:**
  * A zoomable 2D canvas is **overkill and actively slower** for: (a) single-image quick crop + save; (b) fine-tuning 10 Tone & Color sliders while keeping the image at 100% scale; (c) pixel-accurate mask painting where pan/zoom must never fight brush strokes; (d) batch WebP export of 20 images to a folder; and (e) `1024×600` screens where 1 image needs every pixel. Direction 3 uses the **direct viewer + rail** for those tasks and unleashes the **zoomable Bench Canvas** exactly where spatial vision wins (multi-variant trees, batch AI review, and messy external dumps).

---

## D. Task Scoring, Selection, and Red-Team Attack

### D.1 Scoring Against the 7 Real User Tasks

Estimated action counts = deliberate user actions (clicks or keystrokes/chords; dragging a crop handle = 1 action). Lower is better; `★` marks the best ergonomic fit.

| Real Task | Current Sharpr `[code]` | Dir 1: Docked Inspector + Bench | Dir 2: Unified Spatial Canvas | Dir 3: Instrument Studio + Bench |
| --- | --- | --- | --- | --- |
| **1. Crop & replace** (16:9 wallpaper in `Wallpapers/`) | **8–10 actions** *(Right-click → Edit [moves file] → Table → Right-click → Crop Copy → adjust → Save → Right-click → Send Home → tick original name → confirm)* | **4 actions** *(`Alt+E` → drag crop → `Ctrl+S` → `Esc`)* | **5 actions** *(`Alt+E` → `C` → drag crop → `Ctrl+S` → `Esc`; gesture risk)* | **3–4 actions ★** *(`Ctrl+Shift+G` [opens Edit→Crop] → drag crop → `Ctrl+S` → `Esc`)* |
| **2. Crop + upscale + finish** (16:9 → 3 min ComfyUI → compare → replace) | **11+ actions** *(Edit → Crop → wait → Right-click crop → Preset → wait toast → Open → Compare → Send Home → checkboxes)* | **8 actions** *(Edit → Crop → scroll to AI → Run → wait → switch to Bench → Compare → Apply)* | **6 actions** *(Edit → Crop → AI Run [ghost card] → select pair → Compare → Apply)* | **6 actions ★** *(`Ctrl+Shift+G` → drag → `U` click SeedVR [runs on Staging Strip] → click Compare on strip → `Apply to Original`)* |
| **3. Upscale 10 & keep good ones** (batch AI while browsing, keep 6, drop 4) | **Impossible as batch** *(ComfyUI menu hidden when `count > 1`, `image_menu.rs:50`; must run 10× manually)* | **6 + N review** *(Select 10 → `Alt+E` → scroll AI → Run 10 → browse → Jobs → Bench → review & Apply 6)* | **7 + N review** *(Select 10 → `Alt+E` → AI Run 10 → browse → return → zoom/review 10 pairs → Apply 6)* | **5 + N review ★** *(Select 10 → `Alt+E` `U` → `Run on 10` → `Esc` browse → Jobs `Review 10 on Bench` → mark 6 → `Apply 6 Winners`)* |
| **4. External GIMP edit round trip** | **9+ actions** *(File manager / Open outside → save elsewhere → Sharpr `Add External Edit…` → file dialog → Compare → `Use This Edit…` → Send Home sheet)* | **5 actions** *(`Alt+E` → scroll External → `Open in GIMP` → save in GIMP → Bench/Apply)* | **5 actions** *(`Alt+E` → `X` `GIMP` [child card spawns] → save → Compare/Apply)* | **4 actions ★** *(`Alt+E` → `X` `Open in GIMP` → save in GIMP [lands in Staging Strip] → `\` peek & `Apply`)* |
| **5. Phone variant** (19.5:9 S25 copy, keep 16:9 desktop original) | **7 actions** *(Edit [moves desktop wallpaper!] → Right-click → Crop for Phone → adjust → Save → Return/Send Home dance)* | **5 actions** *(`Alt+E` → click Phone → drag → `Save Copy` → confirm)* | **5 actions** *(`Alt+E` → `C` → Phone → `Branch` → `Save Copy`)* | **4 actions ★** *(`Ctrl+Alt+G` [opens Edit→Phone] → drag → `Ctrl+Shift+S` Save Copy [linked])* |
| **6. Restore original a week later** | **7+ actions / brittle** *(Find Bench link → open workspace → locate `originals/` → Send Home or Return Original)* | **2 actions ★** *(`Alt+E` → `Restore Original` in status bar)* | **3 actions** *(`Alt+E` → click `ORIG` card → `Apply to Original`)* | **2 actions ★** *(`Alt+E` → `Restore Original` in status bar, or image menu `Restore Original`)* |
| **7. Batch WebP** (20 images → folder, originals untouched) | **6 actions** *(Select 20 → `Ctrl+E` → switch `Folder only` → choose WebP → folder → Export)* | **5 actions** *(Select 20 → `Alt+E` → scroll Export → WebP/Folder → Export 20)* | **6 actions** *(Select 20 → `Alt+E` [loads 20-card canvas!] → `E` → WebP/Folder → Export)* | **4 actions ★** *(Select 20 → `Ctrl+E` [opens Edit→Export drawer directly] → WebP/Folder → `Export 20`)* |
| **`1024×600` Canvas Ergonomics** | Cramped top bars + modal sheets | Tight (`744 px` + heavy accordion scrolling) | Occluded by bottom dock + drawer + gesture collision | **Best ★** (`724 px` open / `980 px` collapsed via `Tab`, zero accordion scroll) |

### D.2 The Pick: **Direction 3 — The Instrument Studio + Lineage Bench Canvas**

**Why Direction 3 wins decisively `[judgement]`:**
1. **Matches how the user actually works:** Fast 1-image fixes stay in the viewer with the filmstrip alive; multi-variant AI/external explorations grow organically from the inline **Staging Strip** into the zoomable **Lineage Bench Canvas** (`Alt+T`) with zero conceptual discontinuity.
2. **Respects the Zed/Strata aesthetic and `1024×600` reality:** A 44 px vertical rail + one 256 px single-tool drawer eliminates both Lightroom's scrollable accordion wall (Dir 1) and Figma/canvas gesture conflicts (Dir 2). No chunky menus or modal Export/Send-Home dialogs anywhere.
3. **Evolves Table Mode into a true visual workbench:** Rather than throwing away Table Mode or forcing every 1-image crop into it, Dir 3 upgrades Table Mode into the **Lineage Bench Canvas**—where originals, crops, running AI ghost cards, and GIMP saves sit visibly wired together and can be edited, compared, and applied to originals in place.

---

### D.3 Red-Team Attack: The 8 Most Likely Ways Direction 3 Fails This User (and Concrete Fixes)

1. **Failure 1 — "Icon-Only Mystery Rail" (the VSCO trap):** A 44 px vertical icon rail looks sleek like Zed, but if icons for *Detail*, *Clean*, *AI*, and *External* aren't immediately legible, the user hesitates or hunts tooltips.
   * **Fix:** Every rail button displays a crisp **14 px symbolic icon stacked over a 9–10 px mono key+word or micro-label** (`C Crop`, `A Tone`, `D Detl`, `M Mask`, `U AI`, `X Ext`, `E Exp` at 52 px wide — worth the 8 px over 44 px!), with high-contrast active left accent bar (`2 px` `--sharpr-accent`) and a dirty dot (`4 px`) on any tool that currently has non-zero edits!
2. **Failure 2 — "Save" Overwriting a Wallpaper When the User Meant "Phone Variant":** Switching from "never alter originals" to "Save replaces in place (with backup)" creates a real slip risk: the user hits `Ctrl+Alt+G` (Phone crop), presses `Enter` out of habit, and accidentally replaces their 16:9 desktop wallpaper with a vertical 19.5:9 phone image!
   * **Fix:** Two structural guardrails: (a) When entered via **`Crop for Phone` (`Ctrl+Alt+G`)** or when the crop orientation flips from landscape to portrait, the primary commit button automatically defaults to **`Save Copy ↵`** (with a dim secondary `Replace Original` option) and labels itself honestly (`Save Phone Copy`). (b) Even if the user *does* replace by mistake, the receipt says `Replaced lake.jpg · Original backed up · [Undo Ctrl+Z]` and `Restore Original` remains permanent.
3. **Failure 3 — Two Unclear Places for Variants (Staging Strip vs. Bench Canvas):** If users don't understand when a variant appears in the bottom Staging Strip vs. on the Bench Canvas, they'll feel the same confusion D65/D66 caused.
   * **Fix:** **One single underlying model.** The bottom Staging Strip IS simply the linear 1-image projection of that image's Bench lineage. There is no separate "staging store." Any ComfyUI output, external save, or branched copy lives in the image's Bench folder and appears simultaneously in the Staging Strip (1-image view) and on the Bench Canvas (spatial view). Clicking `Bench ↗` (`Alt+T`) literally zooms out into that exact project.
4. **Failure 4 — Local Non-Destructive Edits vs. Pixel-Based AI/External Edits Getting Out of Sync:** What happens if the user drags Exposure `+0.4` and crops 16:9 (unsaved in-memory recipe), and *then* clicks `Upscale 4K` or `Open in GIMP`? Does ComfyUI/GIMP receive the raw uncropped original or the cropped+adjusted image?
   * **Fix:** Deterministic, honest pipeline rule: When local edits are dirty and the user triggers `AI Preset` or `Open in GIMP`, Sharpr **renders a materialized Bench intermediate** (`cropped/lake-crop.png` or `edited/lake-adjusted.png`) and feeds *that* to ComfyUI/GIMP, recording `ORIG → Local Edit → SeedVR 4K` in lineage! If local edits are clean, it feeds a Bench copy of `ORIG` directly. The button tooltip/subtext states explicitly: `Runs on current crop & tone (2560×1440)`.
5. **Failure 5 — `1024×600` Vertical Squeeze When the Staging Strip Appears:** At `600 px` height: Top bar (`42 px`) + Bottom status (`32 px`) + Staging Strip (`80 px`) leaves `446 px` canvas height—acceptable, *except* if a dirty-exit banner or receipt also appears, squeezing the image below `400 px`.
   * **Fix:** At viewport height `< 700 px`, the Staging Strip compacts to **`56 px`** (single-row crisp thumbnails without tall captions) and collapses automatically to a `24 px` pill (`3 variants · 1 running ▴`) whenever the user activates **Crop** or **Clean/Mask** so pixel work gets maximum height. Receipts overlay the bottom edge cleanly without reflowing the layout.
6. **Failure 6 — Backup Storage Bloat & Mystery Disk Usage:** Saving full uncompressed PNG/4K backups on every edit could silently eat tens of gigabytes, or confuse the user if backups show up as duplicate wallpapers in Browse/Search/Find Copies.
   * **Fix:** (Design contract with Astra's backend): (a) Only the **true original** is backed up once per image (re-editing an already-edited image updates the active file without duplicating the original backup again—unless the user explicitly saves a Bench snapshot). (b) Backups live outside normal library scanning (invisible in Browse/Search/Find Copies) and surface cleanly in **Library Overview → Original Backups (`N files · X.X GB`)** with optional manual pruning (`Purge backups older than…`), never silent auto-deletion.
7. **Failure 7 — Batch Upscaling 10 Images Turns Into a Slow Queue Nightmare:** Running 10 ComfyUI SeedVR 4K jobs on a LAN GPU can take 20–40 minutes. If job #3 fails (server OOM or timeout) and stops the whole queue, or if the user forgets which 4 of 10 they already approved, batch review breaks down.
   * **Fix:** Jobs run as an independent resilient queue (one failure marks only that card `Failed · Retry` and continues jobs 4–10). On the Bench Canvas, batch-review mode provides lightweight triage markers (`✓ Keep`, `✕ Drop`, undecided) with keyboard shortcuts (`K` / `X`), a counter (`6 kept · 3 dropped · 1 left`), and a single **`Apply 6 Kept & Trash 4 Dropped`** finish button (with Undo!).
8. **Failure 8 — Performance Regression in Browse/Filmstrip (Violating the Sacred Invariant):** Adding real-time Exposure/Contrast/Sharpen sliders risks pulling heavy image-processing buffers into the main viewer or slowing Browse startup/scrolling.
   * **Fix:** **Strict zero-cost separation in Browse.** Browse viewer (`viewer.rs`) and `filmstrip.rs` remain 100% untouched and run zero edit pipeline code. The edit preview pipeline (GPU shader / off-thread preview buffer) allocates *only* on entering Edit Mode and frees 100% of its working textures and buffers on exiting Edit Mode (`Esc`), mirroring `TableCanvas`'s zero-resident-memory exit contract (`table/canvas.rs:6-7`).

---

## E. Detailed Specification of the Pick (Direction 3: The Instrument Studio)

Designed strictly in Sharpr's **JetBrains Mono darkroom-instrument language** (`docs/reference/design.md` tokens, `4 px` corners, hairlines, tabular numbers, zero gradients, zero glow, zero floating docks over images, zero generic AI-editor fluff).

### E.1 Layout Geometry & Token Architecture

#### Zones & Exact Dimensions
1. **Top Mode Bar (`42 px` height, `1 px` `--sharpr-accent` bottom hairline, class `.sharpr-mode-active`):**
   * **Start:** `[☰]` (filmstrip toggle, visible when filmstrip collapsed or width `< 1280 px`) · `EDIT` (dim uppercase 11 px mode word, `0.06 em` tracking) · `<filename>` (ellipsized middle, max 24 chars) · `<WxH FMT>` (`numeric`, `--sharpr-text-2`) · Status badge when applicable (`● Modified` in `--sharpr-accent` or `Backed up` in `--sharpr-text-3`).
   * **Center:** When `N > 1` selected: **`N selected`** pill + `[Sync…]` button. When `1` image: quiet Undo/Redo buttons (`↶ Ctrl+Z`, `↷ Ctrl+⇧Z`, dimmed when empty).
   * **End:** `[Bench ↗]` (flat button; shows variant count dot e.g. `Bench 3 ↗` when linked) · `[Save Copy Ctrl+⇧S]` (flat) · `[Save Ctrl+S]` (`--sharpr-action-bg` suggested action; morphs to `Save Phone Copy ↵` in Phone crop) · `[Done Esc]` (flat, always rightmost before window chrome).
2. **Left Filmstrip (`190 px` default, resizable `160–240 px`, `--sharpr-sidebar-bg`, `1 px` `--sharpr-hairline` right border):**
   * Docked open at window width `≥ 1280 px`.
   * Auto-collapsed at `< 1280 px` (including `1024×600`); clicking `[☰]` or pressing `F9` opens it as a flat overlay over the left edge with scrim (`split_view.rs` pattern).
   * Displays current folder/bucket/search results unchanged. Cells with unsaved session recipes show a quiet `4 px` `--sharpr-accent` corner dot; cells with running AI jobs show a quiet `4 px` pulsing `--sharpr-warning` dot.
3. **Center Live Viewer Canvas (`flex`, `--sharpr-canvas-bg` `#1c1c1e`; `942 px` wide at `1440×900` with filmstrip + `256 px` drawer + `52 px` rail, `724 px` wide at `1024×600` open / `972 px` collapsed):**
   * Renders the live non-destructive preview of the active image (or active Staging Strip variant).
   * Direct manipulation hooks attach cleanly per active tool:
     * **Crop active:** Crop frame + 8 handles + dimmed outside matte + rule-of-thirds grid while dragging.
     * **Clean/Mask active:** Translucent red mask overlay (`rgba(235,64,64,0.42)`), crisp circular brush cursor, box marquee.
     * **Before/After Split active:** Vertical `1 px` `--sharpr-text` divider with small square drag handle (`ORIGINAL | EDITED` 10 px corner captions, non-targetable).
     * **All other tools:** Clean image with standard scroll-zoom and drag-pan.
   * **Never** floats toolbars or cards over the center of the image.
4. **Right Contextual Inspector Drawer (`256 px` fixed width, `--sharpr-sidebar-bg`, `1 px` `--sharpr-hairline` left & right borders):**
   * Shows **only the active tool's panel**—never a scrolling stack of all 7 tools.
   * Vertical scroll inside the drawer *only* if a single tool (e.g., `Adjust` at `600 px` height) exceeds drawer height.
   * Collapses smoothly (`0 px`) via `Tab` or clicking the active rail icon again, giving `972 px` of canvas at `1024×600`.
5. **Far-Right Tool Rail (`52 px` fixed width, `--sharpr-bg` `#1e1e20`):**
   * Top group (the 7 edit tools, mutually exclusive toggle buttons, `44 px` tall each, `14 px` symbolic icon + `10 px` mono label + subtle keycap/shortcut hint on hover, `2 px` left `--sharpr-accent` indicator when active, `4 px` dot in top-right when that tool has active changes):
     1. `Crop` (`C`)
     2. `Tone` (`A`)
     3. `Detail` (`D`)
     4. `Clean` (`M`)
     5. `AI` (`U`)
     6. `Apps` (`X`)
     7. `Export` (`E`)
   * `1 px` hairline divider.
   * Bottom utility toggles (`36 px` tall each):
     * `Before` (`\` hold / `Shift+\` split cycle) — highlights in `--sharpr-accent` when split/side-by-side is active.
     * `Bench` (`Alt+T`) — opens the Lineage Bench Canvas.
     * `Drawer` (`Tab`) — collapse/expand the `256 px` drawer.
6. **Bottom Variant & Job Staging Strip (`80 px` at height `≥ 700 px`; `56 px` at `< 700 px`; **hidden = `0 px`** when the image has no Bench variants and no active jobs):**
   * Sits *under* the Live Viewer Canvas only (between Filmstrip and Inspector Drawer), separated by `1 px` `--sharpr-hairline`.
   * Header micro-row (`20 px`): `VARIANTS · <N>` (left) · `[Compare Ctrl+⇧C]` `[Apply to Original]` `[Open Bench ↗]` (right).
   * Horizontal scrollable strip of `88×50 px` tiles (`68×38 px` compact) linked by crisp `1 px` `→` arrows:
     * Tile 0: `ORIG` (`2560×1440`) — always anchored leftmost.
     * Derived tiles: `16:9 Crop`, `SeedVR 4K`, `GIMP 14:22` — clicking selects that variant as the live preview (and edit target); active tile has `2 px` `--sharpr-accent` outline.
     * Running job tile: dashed `--sharpr-hairline-strong` box with inline progress bar (`SeedVR 4K · 14/20`) and `×` cancel button.
     * Failed job tile: `--sharpr-error` border with `Failed` label, tooltip reason, and `[Retry]` icon.
     * End `+` button: `Branch Copy` (forks current state onto the Bench).
7. **Bottom Instrument Status Strip (`32 px` height across full window width, `--sharpr-bg`, `1 px` `--sharpr-hairline` top border):**
   * **Left:** Zoom pills (`Fit`, `100%`, `200%`, live `%` readout) · Output dimension readout (`2560×1440 → 3840×2160` if cropped/resized, amber `--sharpr-warning` if Below 4K or S25 enlarge `> 1.25×`).
   * **Center:** Active recipe summary (`Crop 16:9 · Exposure +0.30 · Sharpen 25`) or `No changes` (`--sharpr-text-3`). If original backup exists: quiet button `[Restore Original]`.
   * **Right:** **Global Jobs Pill** (`Jobs: idle` hidden or dim; when active/completed: `⚡ 2/10 running · 5 ready [▾]`). Persistent across Browse, Edit, and Bench Canvas!

---

### E.2 Control-by-Control Specification of Every Tool Panel (`256 px` Drawer)

Every slider follows one strict **Darkroom Slider** spec:
* Row height `34 px`: top line = label (`11 px`, `--sharpr-text-2`, left) + tabular numeric value (`11 px`, `--sharpr-text`, right, click to type exact number); bottom line = `2 px` track (`--sharpr-surface-2`), `2 px` accent fill from zero-center (for bipolar sliders) or left (for unipolar), crisp `10×10 px` square thumb (`2 px` radius), `0` tick mark with gentle snap detent within `±2%`.
* **Double-click slider or label** resets that single parameter to `0`.
* **Panel header (`32 px`):** Uppercase section title (`11 px`, `--sharpr-text-2`) + `[Reset]` flat button (dimmed if all values in this tool are default).

#### Panel 1: `CROP & GEOMETRY` (`C`)
* **Aspect Preset Grid** (2 rows of 3 linked `26 px` toggle buttons):
  * Row 1: `16:9` (`D`) · `Phone` (`P`, 19.5:9) · `Free` (`F`)
  * Row 2: `16:10` · `21:9` · `More ▾` (`3:2 Photo`, `4:3 Tablet`, `1:1 Square`, `Original Ratio`)
  * Turn button beside Row 1 or inline: `[Turn X]` (swaps portrait/landscape frame without rotating pixels; `16:9` updates to `9:16`).
* **Transform Row** (4 equal `26 px` flat icon+tooltip buttons): `[↺ 90°]` (`Shift+L`) · `[↻ 90°]` (`Shift+R`) · `[Flip H]` (`H`) · `[Flip V]` (`V`).
* **Straighten Slider:** `-45.0°` to `+45.0°` (`0.1°` step; auto-inscribes crop box so zero black corners appear; subtle grid overlay while dragging).
* **Framing Actions:** `[Centre C]` · `[Auto-Subject]` (reuses D62 saliency framing) · `[Trim Bars]` (visible only when D63 border matte is detected).
* **Live Output Card (`--sharpr-surface`, `4 px` radius, `8 px` padding):**
  * `Output: 3840 × 2160 (16:9)`
  * Conditional caution in `--sharpr-warning`: `Below 4K (2560×1440)` or `Galaxy S25 enlarges 1.4×`.
  * Inline quick action if Below 4K and ComfyUI is enabled: quiet link `Upscale after crop →` (switches to `AI` panel with crop applied).

#### Panel 2: `TONE & COLOR` (`A`)
* Top action row: `[Auto Balance]` (one-click conservative tone stretch, undoable) · `[Reset]`.
* **LIGHT** (5 bipolar sliders, `-100..+100` except Exposure `-3.00..+3.00 EV`):
  * `Exposure`, `Contrast`, `Highlights`, `Shadows`, `Whites`, `Blacks`.
* `1 px` hairline.
* **COLOR** (4 bipolar sliders, `-100..+100`):
  * `Temperature` (cool–warm), `Tint` (green–magenta), `Vibrance`, `Saturation`.
* Footer (when `N > 1` images selected or clipboard holds adjustments): `[Copy Tone]` · `[Paste]` / `[Sync to N]`.

#### Panel 3: `DETAIL` (`D`)
* **Real-Detail Meter Card** (reuses D48 `real_detail` estimate):
  * `Measured detail ≈ 1920×1080` + badge `Looks upscaled` (amber) or `Native sharpness` (green). If image is soft/upscaled, quiet cue: `AI Upscale recovers more detail than sharpening.`
* **SHARPEN** (unipolar `0..100`):
  * `Amount`, `Radius` (`0.5..3.0 px`), `Masking` (`0..100` — protects flat skies/gradients from noise amplification).
* `1 px` hairline.
* **DENOISE** (unipolar `0..100`):
  * `Luminance`, `Color`.

#### Panel 4: `CLEAN / MASK` (`M`)
* Replaces the old isolated `mask_mode.rs` modal completely!
* **Mask Tool Segmented Row:** `[Box R]` · `[Brush B]` · `[Eraser E]`.
* **Brush Sliders:** `Size` (`8..200 px`, also `[` / `]`) · `Feather` (`0..24 px`, default `4 px`).
* **Stroke Controls:** `N strokes` (mono caption) · `[Undo Stroke]` · `[Clear Mask]`.
* `1 px` hairline.
* **ComfyUI Clean Preset Picker:** Dropdown of mask-requiring presets from `~/.config/sharpr/comfy-workflows/` (e.g., `Remove Logo · FLUX`, `Big-LaMa Fast`).
* **Primary Action Button (full drawer width, `30 px`, `--sharpr-action-bg`):** `[Run Clean  ↵]` (dimmed with tooltip `Paint or box a region first` when 0 strokes).
* **Behavior on Run:** Dispatches to LAN ComfyUI in background, opens/updates Staging Strip with ghost job slot (`⚡ Remove Logo · Queued…`), clears mask overlay or dims it to 20% so you can keep browsing or start another job. Result lands in Staging Strip for `\` / `Compare` review!

#### Panel 5: `AI / COMFYUI` (`U`)
* Header: `LAN ComfyUI` + quiet status dot (`● Online` green / `○ Unreachable` amber / `Off` dim) + `[Prefs…]` gear icon.
* **Input Note:** Explicitly states what will be sent:
  * Clean image: `Source: lake.jpg (2560×1440)`
  * Dirty local edits: `Source: current crop & tone (1920×1080)`
  * Multi-select (`N > 1`): `Batch: 10 selected images`
* **Flat Preset Cards** (one compact `48 px` `--sharpr-surface` row per non-mask preset from `~/.config/sharpr/comfy-workflows/`):
  * Line 1: Preset name (`SeedVR 4K Upscale`) + `[Run]` button (or `[Run 10]` when 10 selected).
  * Line 2: Dim mono summary (`→ ~3840×2160 · PNG · ~2–4 min` or subfolder/scale hint).
* **Active Runs Section** (only when jobs for *this* image are running): inline progress bar + step counter (`14/20 · 64%`) + `[Cancel]`.
* **Empty State (bridge off or 0 presets):** Honest 3-line explanation + `[Configure ComfyUI…]` button opening Preferences → Bridge directly. Zero broken/ghosted buttons.

#### Panel 6: `EXTERNAL APPS` (`X`)
* **Launchers** (configured list with auto-detected Linux apps: `GIMP`, `Krita`, plus `+ Add App…`):
  * Clicking `[Open in GIMP]` copies the active image (or renders dirty local edits) into `~/Pictures/Sharpr Edits/<name>/external/lake-gimp.png`, launches GIMP asynchronously, records lineage, and activates a targeted file watch on that file.
  * When GIMP saves (mtime/size stabilizes for 400 ms), Sharpr updates/adds the `GIMP` tile in the Staging Strip with a quiet receipt: `GIMP saved lake-gimp.png · [Compare] [Apply to Original]`.
* `1 px` hairline.
* **Manual Round-Trip (ChatGPT / Web Upscalers):**
  * `[Copy Image Pixels]` (`Ctrl+C`) — ready to paste into ChatGPT/browser.
  * `[Paste Result as Variant]` (`Ctrl+Shift+V`) — saves clipboard image directly into the image's Bench folder as a linked variant (`Clipboard · 14:32`) and selects it in the Staging Strip!
  * `[Import File as Variant…]` — replaces the old confusing `Add External Edit…` / `Add as Edit of…` split with one plain action.
  * `[Open Bench Folder]` — reveals the working directory in the file manager.

#### Panel 7: `EXPORT & RESIZE` (`E`)
* Replaces the old chunky `export_dialog.rs` modal completely!
* **Scope Banner:** `This image (3840×2160)` or `20 selected images`.
* **Format Segmented Control:** `[PNG]` · `[WebP]` · `[Original]`.
* **WebP Options (visible only when WebP active):** `[✓] Lossless` + `Quality` slider (`1..100`, dimmed when Lossless).
* **Resize:** Dropdown (`Keep size`, `Fit within`, `Exact width`, `4K 3840×2160`, `Galaxy S25 1080×2340`) + `W` × `H` numeric fields (hidden when `Keep size`).
* **Destination:** Quick pills (`Wallpapers`, `Same folder`, `Bench`, `Choose…`) + ellipsized path line.
* **Naming (1 image):** Filename entry with D40 protected extension chip (`[lake-16x9] [.png]`).
* **Primary Button (full width, `30 px`):** `[Export PNG  ↵]` or `[Export 20 WebP  ↵]`. Writes directly without moving originals!

---

### E.3 Upgraded Lineage Bench Canvas (Table Mode Evolved)

When the user presses `Alt+T` from Edit Mode, clicks `Bench ↗`, clicks `Edit Bench` in the sidebar, or clicks `Review N Ready on Bench` in the Jobs Popover:

```text
┌────────────────────────────────────────────────────────────────────────────────────────────┐
│ BENCH  lake.jpg (4) · saved  | [Arrange▾] [Lineage: On] [Fit 0] [Map M] | [Done Esc]       │ 42px
├────────────────────────────────────────────────────────────────────────────────────────────┤
│ Selection: lake-seedvr.png  | [Edit Alt+E] [Crop] [AI ▾] [Clean] [GIMP] | [Compare] | [Apply to Orig] [Copy] [Trash] │ 36px
├────────────────────────────────────────────────────────────────────────────────────────────┤
│                                                                                            │
│  ┌─ lake.jpg  ·  Wallpapers/lake.jpg ───────────────────────────────────────────────────┐  │
│  │                                                                                      │  │
│  │  ┌──────────────┐       ┌──────────────┐       ┌──────────────┐                      │  │
│  │  │ ORIG         │──────►│ 16:9 Crop    │──────►│ SeedVR 4K  ✓ │  (Applied to lib)    │  │
│  │  │ 2560×1440    │   │   │ 2560×1440    │       │ 3840×2160    │                      │  │
│  │  └──────────────┘   │   └──────────────┘       └──────────────┘                      │  │
│  │                     │                                                                │  │
│  │                     ├──►┌──────────────┐       ┌ ─ ─ ─ ─ ─ ─ ─┐                      │  │
│  │                     │   │ GIMP 14:22   │       ┆ ⚡ Clean Logo ┆                      │  │
│  │                     │   │ 2560×1440    │       ┆ ████████░░68%┆                      │  │
│  │                     │   └──────────────┘       └ ─ ─ ─ ─ ─ ─ ─┘                      │  │
│  │                     │                                                                │  │
│  │                     └──►┌──────────────┐                                             │  │
│  │                         │ Phone 19.5:9 │                                             │  │
│  │                         │ 1080×2340    │                                             │  │
│  │                         └──────────────┘                                             │  │
│  └──────────────────────────────────────────────────────────────────────────────────────┘  │
└────────────────────────────────────────────────────────────────────────────────────────────┘
```

* **Subject Frames & Lineage Wires (`GtkSnapshot` vector lines in world pass):**
  * Every Bench project opens with its `ORIG` card on the left and derived copies laid out left-to-right by parent lineage, joined by `1 px` `--sharpr-hairline-strong` orthogonal wires (`ORIG → Crop → SeedVR 4K`).
  * Dragging a card manually moves it freely; the connector wire stretches gently or detaches if dragged into a custom user Pile (`Lineage: On/Off` toggle in top bar).
  * **Applied Indicator (`✓` in `--sharpr-success`):** Shows which Bench variant currently backs the library file in `Wallpapers/` (e.g., `Applied · Wallpapers/lake.jpg`).
* **Docked 36 px Bench Action Strip (replaces hunting right-click menus):**
  * **1 card selected:** `[Edit Alt+E]` · `[Crop]` · `[AI ▾]` · `[Clean]` · `[GIMP]` | `[Compare w/ Orig]` | **`[Apply to Original]`** · `[Save Copy…]` · `[Trash]`.
  * **2+ cards selected:** `[Compare N Ctrl+⇧C]` · `[AI ▾ (N)]` · `[Make Pile G]` · `[Export N]` · `[Trash N]`.
  * **Batch Review Mode (opened from a finished multi-image AI job):** Adds `[✓ Keep (K)]` · `[✕ Drop (X)]` triage keys on each pair and `[Apply M Kept to Originals]` at right.
* **No more 2-level "Cover Filmstrip" confusion:** Clicking `Edit Bench` in the sidebar opens the **Bench Canvas directly** showing all active Subject Frames on one board (up to ~150 cards, auto-folded into compact 3-card frames when there are many projects; double-clicking any Subject Frame zooms smoothly to fit it (`F`)!). For 200+ historical projects, older inactive frames stay folded on a neat shelf at the bottom with instant `Ctrl+F` filtering.

---

### E.4 Complete State Machine & Microcopy

| State | Visual Indicator | Primary Actions & Exact Microcopy |
| --- | --- | --- |
| **Clean** (no edits, no backup, not on bench) | Top bar: `EDIT  lake.jpg · 3840×2160 PNG`. Status bar: `No changes`. `Save` button dimmed (`No changes to save`). Staging Strip hidden. | All 7 tools ready on right rail. `Done Esc` exits instantly with zero prompt. |
| **Dirty** (unsaved local adjustments) | Top bar: `● Modified` (accent dot). Active rail icons get `4 px` accent dots. `Save Ctrl+S` lit in `--sharpr-action-bg`. Status bar lists recipe (`Crop 16:9 · Exposure +0.30`). | `Save` commits in place (backing up original if none yet) → receipt: `Saved lake.jpg · Original backed up · [Undo Ctrl+Z]`. Clicking `Done`/`Esc` shows inline top bar: `Unsaved edits on lake.jpg · [Save ↵] [Discard] [Keep Editing]`. |
| **Running Job** (1 or N ComfyUI runs) | Staging Strip opens with dashed ghost tile (`⚡ SeedVR 4K · 14/20 · 64% [×]`). Global status bar pill: `⚡ 1 running · SeedVR 4K 64% [▾]`. Filmstrip cell gets pulsing amber dot. | User can browse, view, or edit *other* images freely. Cancelling shows receipt: `Cancelled SeedVR 4K on lake.jpg`. Finishing shows receipt: `SeedVR 4K ready for lake.jpg · [Compare] [Open Bench]`. |
| **Failed Job** | Staging Strip tile shows `--sharpr-error` border + `Failed` + `[Retry]` + `[×]`. Global Jobs pill turns `--sharpr-error` dot (`1 failed`). | Clicking tile or popover shows honest inline error (`ComfyUI timed out at step 12/20 · CUDA out of memory`). Original file is untouched. `[Retry]` re-queues with identical source/mask. |
| **Has Backup** (previously edited & saved in place) | Top bar subtle caption `Original backed up`; status bar shows `[Restore Original]` button. Browse Info readout (`Ctrl+I`) shows `Edited · Original backed up [Restore]`. | Clicking `Restore Original` atomically restores pristine bytes (no confirmation modal—instead instant with Undo!): receipt `Restored original lake.jpg · [Undo Ctrl+Z]`. Re-editing after save preserves the *first* original backup (never overwrites original backup with an intermediate edit). |
| **On Bench** (linked Bench copies exist) | Top bar shows `[Bench 3 ↗]` (count of linked copies). Bottom Staging Strip visible showing `ORIG` + all variants. Browse readout chip (`Ctrl+I`/hover) shows `Bench: 3 variants ↗`. | Clicking `Apply to Original` on any Bench variant swaps it into `Wallpapers/lake.jpg` (backing up original if not yet backed up, transferring buckets & relinking Wallslæd) with receipt: `Applied SeedVR 4K to lake.jpg · [Undo Ctrl+Z]`. `Discard Bench` (in Bench overflow) trashes Bench copies with confirm sheet (`Move 3 bench copies of lake.jpg to trash? The library image and its original backup stay safe.`). |

### E.5 Transitions
* **Browse → Edit:** `Alt+E` (or top-bar `Edit` button in Browse viewer bar). Sidebar slides closed; `52 px` rail + `256 px` drawer (remembering last used tool, defaulting to `Crop`) slide in (`250 ms` ease-out; instant under reduced motion). Image keeps exact zoom/pan!
* **Browse → Direct Tool:** `Ctrl+Shift+G` opens Edit directly on `Crop (16:9)`; `Ctrl+Alt+G` opens Edit directly on `Crop (Phone 19.5:9)` with primary button set to `Save Phone Copy`; `Ctrl+E` opens Edit directly on `Export & Resize` (keeping multi-selection intact!).
* **Edit ↔ Bench Canvas:** `Alt+T` or `Bench ↗` zooms smoothly into the image's Subject Frame on the Bench Canvas; pressing `Alt+E` (or double-clicking a card + `Edit`) returns straight to Edit Mode focused on that card.
* **Edit ↔ Compare:** `Ctrl+Shift+C` (or `Compare` on Staging Strip) opens Sharpr's existing Compare page (`compare_page.rs`) with `ORIG` on Left and active variant on Right; exiting Compare returns to Edit Mode (or Bench Canvas) with the survivor selected and an inline `[Apply Winner to Original]` button.
* **Edit → Browse:** `Esc` or `Done`. If clean: instant return, frees all edit textures/buffers, restores sidebar state. If dirty: inline banner (`[Save ↵] [Discard] [Keep Editing]`); pressing `Esc` a second time dismisses the banner back to editing (never silently discards!).

### E.6 Exact `1024×600` Behaviour (Verified Pixel Math)
* **Horizontal (`1024 px`):**
  * Filmstrip auto-collapsed (`0 px`; `F9` overlays `190 px` on demand).
  * Right Tool Rail (`52 px`) + Contextual Drawer (`248 px`, shrinks 8 px at `< 1100 px`) = `300 px`.
  * **Live Viewer Canvas = `724 px` wide** (70.7% of window!).
  * Pressing `Tab` collapses Drawer → **Live Viewer Canvas = `972 px` wide** (94.9% of window!).
* **Vertical (`600 px`):**
  * Top Mode Bar (`42 px`) + Bottom Status Strip (`32 px`) = `74 px`.
  * **Live Viewer Canvas (no Staging Strip) = `526 px` tall** (`724 × 526 px`, clean `1.38:1` framing for 16:9 and portrait images).
  * **With Staging Strip active (`< 700 px` compact mode):** Strip compacts to `56 px` (`470 px` canvas height) and auto-collapses to a `24 px` toggle bar (`3 variants ▴`) when `Crop` or `Clean/Mask` is active (`502 px` canvas height).
* **Top Bar Overflow at `1024 px`:** Filename ellipsizes to `14 chars`, `Save Copy` shortens to `Copy`, and keycaps stay visible on primary actions (`Save Ctrl+S`, `Done Esc`). Zero horizontal clipping or wrapping.

### E.7 Empty States & Edge Cases
* **No ComfyUI configured (`AI` & `Clean` panels):** Shows concise mono note: `ComfyUI bridge is off. Configure a local LAN server in Preferences to run upscales and masked cleanup.` + `[Open Bridge Preferences]`.
* **No external apps detected (`Apps` panel):** `No image editors found automatically.` + `[Choose App…]` + working `[Copy Pixels]` / `[Paste as Variant]` / `[Import File…]` controls still fully usable.
* **Empty Edit Bench (sidebar `Edit Bench` clicked when 0 projects exist):** Neutral `#1c1c1e` canvas with centered mono hint: `Edit Bench is empty · Branch a variant, run an AI upscale, or click Bench ↗ in Edit Mode to compare versions here.`
* **Image too small for preset (e.g., `640×480` for `Phone`):** Preset button dims with tooltip `Image too small for 19.5:9` (matches `design.md` Principle 3: toolbars dim, never reflow).
* **Cross-drive image:** Because Bench uses **copies** (never cross-drive moves!), cross-drive images work identically to local-drive images with zero refusal errors.
* **Read-only / unwriteable library file:** `Save` dims with tooltip `File is read-only · use Save Copy instead`; `Save Copy` becomes the suggested action.

### E.8 Accessibility & High Contrast
* **Keyboard-only completeness:** Every rail tool has a single-letter shortcut (`C`, `A`, `D`, `M`, `U`, `X`, `E`); `F6` cycles focus cleanly between `Filmstrip → Canvas → Drawer → Tool Rail → Staging Strip → Top Bar`. Sliders support `←`/`→` (fine step), `Shift+←`/`→` (10× step), `Home`/`End`, `0` or `Backspace` (reset to default).
* **Screen-reader semantics (`GtkAccessible`):**
  * Tool Rail uses `GTK_ACCESSIBLE_ROLE_TAB_LIST` with `TAB` buttons and `aria-selected` / `aria-controls` pointing to the Drawer.
  * Every darkroom slider exposes `VALUE_NOW`, `VALUE_MIN`, `VALUE_MAX`, `VALUE_TEXT` (e.g. `"+0.30 EV"`, `"16:9 · 3840 by 2160"`).
  * State transitions (`Saved`, `Restored original`, `Job 64%`, `Job ready`, `Failed`) announce politely via `gtk_accessible_announce`.
* **High contrast (`SHARPR_HIGH_CONTRAST=1` / `HighContrast`) & Reduced Motion:**
  * All hairlines step up to `1 px` `--sharpr-hc-fg`, focus outlines to `2 px` `--sharpr-hc-accent`, active rail indicator to `3 px` solid `#7dcfff`, and dirty/running states never rely on color alone (always paired with `●`, `⚡`, `✓`, or `✕` glyphs + text).
  * `gtk-enable-animations = false` disables drawer slide, staging expand, and pulsing job dots (replaced by static `⚡` + `%` text).

### E.9 Anti-Slop Rejection Checklist (Why This Does Not Look Like a Generic AI-Made Editor)
* **Zero** purple/neon gradients, sparkle-wand "Magic Enhance" hero buttons, rounded pill clouds, or floating glassmorphism docks over the image.
* **Zero** forced AI carousels pushing manual controls off-screen (direct lesson from the 2025 Google Photos backlash).
* **Zero** 60-module darktable accordion sprawl—strictly 7 coherent tools, 1 drawer open at a time, tabular JetBrains Mono numbers, square `4 px` corners, `1 px` hairlines, and honest file/pixel readouts throughout.
