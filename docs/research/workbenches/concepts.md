> Research input to `docs/reference/workbenches.md` (December 7, 2026). Historical evidence, not instructions; where it disagrees with the reference doc, the reference doc wins.

# Sharpr Next Evolution: Interaction Design Study

*Ideation only (no repo changes). Grounded in `product.md` (D1–D49), `design.md`, `ui-gtk.md`, `interface-inventory.md`, `docs/archive/external-edit-workflow.md`, and the GTK4 UI (`sidebar.rs`, `filmstrip.rs`, `viewer.rs`, `compare_page.rs`, `guide_layer.rs`, `mode_header.rs`).*

---

## 1. The Core Problem, Restated

Sharpr excels at **finding** candidates across a large library and **judging** pixels once you already know which images belong together—but the middle of the wallpaper workflow still collapses into manual folder bookkeeping. Today, starting work on an image forces you out of Sharpr's fast loop: you manually create or navigate a working folder (`Work/`, `cropped/`, `Diffusion/`, `Upscaled/`), copy a crop in, run external tools that scatter cryptically named outputs (`seedvr2_…`, `ComfyUI_…`) across subfolders, round those variants up into a throwaway bucket just to open Compare, export the winner to `Wallpapers/`, and immediately lose the thread—so weeks later, a finished wallpaper has no link back to the work folder or runner-ups that made it. Worse, whenever one working folder holds 20–50 mixed outputs from several base images or diffusion runs, a 1D vertical filmstrip forces linear scrolling and mental grouping when you need a flat table to push images into loose piles before comparing each pile.

---

## 2. Prior Art: What to Steal, What to Avoid

| Tool | Mechanism | Steal | Avoid (and Why) |
| --- | --- | --- | --- |
| **Capture One (Sessions)** | Self-contained real folder per job (`Capture/`, `Selects/`, `Output/`, `Trash/`) + session Albums; `Ctrl+J` promotes selects. | **Real, portable folder per job** visible to external tools with zero import/attach ceremony; one-key Pick/Promote. | Mandatory 4-subfolder boilerplate; detaching sessions from the main library. |
| **Lightroom Classic** | "Edit In" auto-stacks returned files beside source; collapsible Stacks (`Ctrl+G`). | **Auto-grouping round-trip outputs** with their source; peeking at variants without losing filmstrip position. | Catalog-locked virtual copies; opaque stacks hiding contents behind one thumbnail. |
| **Photo Mechanic** | Zero-latency contact sheet, keyboard-first triage, no database lock-in. | **Instant keyboard culling** that never waits on background indexing. | Heavy IPTC forms and multi-tier star/color/tag taxonomies (violates D18). |
| **digiKam** | File-based Version Management trees (parent → child lineage) + manual/time grouping. | Respecting real files on disk instead of a closed blob store. | **Explicit version trees and relationship types**—the exact trap `external-edit-workflow.md` fell into. |
| **darktable** | Non-destructive duplicate manager + XMP sidecars inside an all-in-one pipeline. | Clean Lighttable vs. inspect mode split. | Assuming editing stays in-app; sidecar file sprawl. |
| **Adobe Bridge** | Pure filesystem browser + live watches + Stacks + external handoff. | **Folders-first truth** where external writes appear live via OS file watches. | Cluttered multi-panel chrome and slow re-reads. |
| **PureRef** | Infinite neutral-dark 2D canvas; drag, pan/zoom, quick pack/align. | **Spatial memory on a dark canvas**: grouping 20–60 loose images by eye, shoving rejects aside. | Disconnected `.pur` archives with no link to folders or pixel-level Compare. |
| **Milanote / Apple Freeform** | 2D board with bordered columns/containers; drop cards in to snap neatly. | **Visible open containers**—thumbnails inside a group stay visible at a glance rather than hidden in an opaque folder icon. | Cloud accounts, sticky-note bloat, mouse-only ergonomics. |
| **Figma (Canvas & Sections)** | GPU canvas; lasso + `Shift+S` wraps items in a titled **Section**; moving the section moves members. | **Frames as spatial groups**: drag in to join, drag out to leave, click header to select all (e.g. for Compare). | Nested auto-layout and vector-editor chrome. |
| **Eagle.cool** | Fast local DAM with color/shape filters and collections. | Fast visual filtering paired with clean local collections. | Copying files into a proprietary managed folder tree (breaks folders-as-truth). |
| **ComfyUI output dumps** | Flat numbered dumps where 40 variants of 5 prompts land in one folder. | Using Sharpr's existing D44 vectors (`Exact/Close`) to auto-cluster messy dumps on demand. | Relying on filenames or embedded JSON metadata (external tools strip both). |
| **Krita / GIMP sessions** | Native `.kra`/`.xcf` beside exported `.png`/`.webp`; originals untouched. | Letting non-image project files coexist quietly inside the real work folder. | Assuming one file = one version. |

### Lessons from `external-edit-workflow.md` & GTK4 Reality
* **Why the archived family design failed:** Hidden managed storage (`~/Pictures/Sharpr Edits/`), mandatory `Attach Edited Version…` forms (`relationship_type`, `tool/provider`), dual SQLite+`manifest.json` authority, and hidden-by-default family collapsing all fought the filesystem. Any new design must stay **folder-truthful, zero-attach, and self-healing** when files move or vanish.
* **GTK4 reality (grounded in Sharpr's code):** Both primitives we might need already have proven patterns in Sharpr.
  1. *2D Canvas:* `ui/guide_layer.rs` and `ui/compare_view.rs` already render GPU-composited `GtkSnapshot` nodes (`append_texture`, `append_border`, `append_color`) with `GskTransform`, `GestureDrag`, and pointer-centered scroll zoom. Drawing 10–250 workspace thumbnails directly via `GtkSnapshot` (with frustum culling and Sharpr's existing `GdkTexture` cache) runs at 60–120 fps without touching `filmstrip.rs`—whereas packing hundreds of `GtkWidget` cards into a `GtkFixed` would stutter on zoom.
  2. *Horizontal Strip:* `ui/compare_page/candidates.rs` is already a virtualized horizontal `GtkListView` with serial decoding, cache reuse, and generation counters.

---

## 3. Three Distinct Concepts

### Concept A: Session Folders + Docked Cross-Strip ("The Precision Instrument")
* **Mental model:** A **Work Folder** is a real folder under `Work/` softly linked by content fingerprint to its source image and exported picks; whenever you view a linked image, a docked horizontal strip under the viewer lets you flip across its workspace variants without leaving the vertical filmstrip.
* **Screens & transitions:** Normal 3-column layout (`sidebar | filmstrip | viewer`) stays unchanged. When an image belongs to an active Work Folder, the viewer's corner readout adds one quiet chip (`Work: Vestrahorn · 6`). Pressing `Alt+W` (or clicking the chip) opens an ~88 px **Work Strip** docked *under* the viewer (never floating over the image, per `design.md` Principle 1). Clicking a strip item views it while keeping your vertical filmstrip selection pinned; `Ctrl+Shift+C` sends strip items straight to Compare.
* **Touches:** *Sidebar* adds a compact `Work` section of active work folders; *Filmstrip* is untouched; *Viewer* gains the optional docked bottom strip and readout chip; *Compare* launches directly from the strip without a throwaway bucket; *Buckets* stay untouched.
* **Messy real-world behavior:** External drops in the work folder or its subfolders (`diffusion/`, `upscale/`) appear live via `gio::FileMonitor` (Work Order item 11). Deleted files drop out; deleting the whole work folder silently hides the back-link from `Wallpapers/`. **Weakness:** when one work folder holds 30–50 mixed outputs across several subjects, a 1D strip is cramped and hard to organize even with a `This image (Exact/Close) | All` filter toggle.
* **Owner's 4 seeds:** (1) Work mode per image: **Core.** (2) Pick to Wallpapers + back-link: **Core.** (3) Cross strip: **Core** (refined into a bottom dock so it never blocks the viewer or breaks 1024×600). (4) Grouping canvas: **Rejected** to keep Sharpr strictly 1D.

### Concept B: The Spatial Light Table ("The Freeform Sorting Board")
* **Mental model:** Any folder or bucket can flip from the 1D filmstrip into a 2D zoomable, pannable **Light Table** where you drag thumbnails into bordered **Piles** on a dark board, push rejects aside, and send any Pile straight to Compare or a Bucket.
* **Screens & transitions:** Pressing `Alt+T` toggles **Table Mode**, collapsing sidebar and filmstrip via `mode_header.rs` (exactly like Compare and Crop) so the `#1c1c1e` canvas owns the window below the 42 px top bar. Cards start in a tidy grid (or auto-clustered by D44 similarity). Drop one card onto another—or lasso-select and press `G`—to wrap them in a visible hairline **Pile** frame (cards stay visible side by side, never buried in an opaque folder icon). Press `Space` to peek any card at full viewer resolution (avoiding Survey's blurry-grid flaw, D43). Click a Pile header → `Ctrl+Shift+C` to Compare. Exiting restores your exact filmstrip state.
* **Touches:** *Sidebar* and *Filmstrip* stay completely untouched in normal browsing; *Viewer* swaps to the Table canvas in Table Mode; *Buckets* stay clean because Piles are local to the folder unless explicitly saved as a Bucket.
* **Messy real-world behavior:** Excels at 30–50 mixed ComfyUI/diffusion outputs—you visually split subjects into piles and shove rejects to the margin. External drops detected by `FileMonitor` collect in a fixed `"Arrived (N)"` staging box at top-left so they never scatter over your layout. Deleted files quietly vanish; empty Piles dissolve. **Weakness:** solves *sorting a messy folder* completely, but does nothing for the round-trip lifecycle (creating a work folder, or jumping back from `Wallpapers/` weeks later).
* **Owner's 4 seeds:** (1) Work mode: **Absent.** (2) Pick + back-link: **Absent.** (3) Cross strip: **Absent.** (4) Grouping canvas: **Core** (generalized to any folder, with local Piles fixing bucket clutter).

### Concept C: Workbenches — Real Session Folders with Strip & Table Views (Hybrid)
* **Mental model:** A **Workbench** is a real folder softly linked by fingerprint to its source image and exported picks; while browsing elsewhere, a quiet **Work Strip** peeks at its variants without leaving the filmstrip, and while *inside* a Workbench (or any messy folder), **Table Mode** spreads its images onto a 2D sorting canvas with local **Piles** that stay out of your Buckets until you promote them.
* **Why it beats A or B alone:** Each view covers the other's blind spot without duplicating it:
  * **Work Strip** = quick horizontal glance from `Wallpapers/` or a source folder (1 image + 3–12 variants).
  * **Table Mode** = spatial triage when a Workbench or `Diffusion/` folder holds 10–150 mixed outputs across subfolders.
* **Transitions & UI footprint:**
  ```text
  [Normal Browsing: Sidebar | Filmstrip | Viewer]
       ├── Ctrl+Shift+W ("Work on Image…") ──▶ Creates/joins real Work/<name>/ folder
       ├── Alt+W (when image has Workbench) ─▶ Docks Work Strip under Viewer (filmstrip stays)
       └── Alt+T (in Workbench or folder)  ──▶ Table Mode (collapses sidebar + filmstrip)
                                                 ├─ Drag / Lasso+G ──▶ Local Piles (frames)
                                                 ├─ Space          ──▶ Full-res Viewer Peek
                                                 ├─ Ctrl+Shift+C   ──▶ Compare Pile / selection
                                                 └─ Ctrl+Shift+P   ──▶ Pick to Wallpapers…
  ```
* **Messy real-world behavior:** In multi-image workbenches, Table Mode separates subjects into named Piles (with optional `Cluster Similar` using D44 vectors). When peeking from `Wallpapers/` via the Work Strip, Sharpr scopes the strip to **this image's Pile** (or Exact/Close matches if unpiled) with a one-click pill (`This pile 6 | All 34`). External drops land in `Arrived (N)` on the Table and append cleanly in the Strip. Deleted files or deleted work folders dissolve silently with zero error dialogs.
* **Owner's 4 seeds:** All four realized cohesively, with both owner worries structurally solved (cross-strip messiness fixed by bottom docking + Pile/Exact-Close scoping; bucket clutter fixed by Local Piles vs. Promoted Buckets).

---

## 4. Recommended Concept: Concept C (Phased in Two Stages)

Recommend **Concept C**, delivered in two independent, shippable stages so the owner gets immediate relief early:
* **Stage 1 (Round-Trip Spine):** Workbenches (real folders), `Work on Image…`, active `Work` sidebar section, docked **Work Strip**, and `Pick to Wallpapers…` with soft fingerprint back-links.
* **Stage 2 (Sorting Table):** **Table Mode** (`GtkSnapshot` canvas), local **Piles**, `Cluster Similar`, `Arrived` tray, and `Save Pile as Bucket…`.

### Layout at 1024×600 (Sharpr's Minimum Window)

**Browsing with Docked Work Strip open (`Alt+W`):**
```text
┌────────────┬──────────────┬───────────────────────────────────────────────┐
│  (42px)    │ [=] [Sort ▾] │          [ Search…                    ]   [≡] │
├────────────┼──────────────┼───────────────────────────────────────────────┤
│ Folders    │ ┌──────────┐ │                                               │
│ ▸ Pictures │ │  thumb   │ │                VIEWER CANVAS                  │
│   Wallpap… │ └──────────┘ │                 (#1c1c1e)                     │
│            │ ┌──────────┐ │                                               │
│ Work (2)   │ │▓▓ACTIVE▓▓│ │       [3840×2160 PNG · Work: Vestrahorn (6) ↗]│
│ • Vestrah… │ └──────────┘ ├───────────────────────────────────────────────┤
│ • Aurora   │ ┌──────────┐ │ Work: Vestrahorn  [This pile 6|All 14] [Tbl] ×│
│            │ │  thumb   │ │ [src] [crop] [dif1] [dif2] [up1] [up2]  Cmp ▸ │
│ Buckets  + │ └──────────┘ └───────────────────────────────────────────────┘
└────────────┴──────────────┴───────────────────────────────────────────────┘
```
*(Strip is ≤92 px tall, leaving >460 px of clean viewer height at 600 px, and hides automatically in Crop, Compare, and Fullscreen.)*

**Table Mode (`Alt+T` inside a Workbench or messy folder):**
```text
┌───────────────────────────────────────────────────────────────────────────┐
│ [← Done]  Work / Vestrahorn     [Cluster Similar] [Tidy] [Fit] [Compare] │
├───────────────────────────────────────────────────────────────────────────┤
│ ┌─ Arrived (2) ───┐                                                       │
│ │ [new1]  [new2]  │      ┌─ SeedVR 4x (3) ────────────────────────┐       │
│ └─────────────────┘      │  [up_a]   [up_b]   [up_c]              │       │
│                          │                     [Compare] [Save ▾] │       │
│   ┌─ Base & Crop (2) ┐   └────────────────────────────────────────┘       │
│   │  [src]   [16:9]  │                                                    │
│   └──────────────────┘         ┌─ Diffusion sky (4) ──────────────────┐   │
│                                │  [d1]  [d2]  [d3]  [d4]              │   │
│                                └──────────────────────────────────────┘   │
│ [G] Group  [Space] Peek  [Ctrl+Shift+C] Compare  [Ctrl+Shift+P] Pick      │
└───────────────────────────────────────────────────────────────────────────┘
```

### Walkthrough: The Wallpaper Round Trip

1. **Find:** Search `iceland mountains 4k`, select `Vestrahorn.jpg`, press `Ctrl+G` to preview the 16:9 frame.
2. **Send to Work (`Ctrl+Shift+W`):** A compact click-away sheet pre-fills `Vestrahorn` (creating `~/Pictures/Work/Vestrahorn/`, or choosing an existing active Workbench) with `Start with 16:9 Crop Copy` auto-ticked because the 16:9 Guide is active. Press `Enter`: Sharpr creates the real folder, writes the exclusive crop copy (original untouched), links `source_fp → Work/Vestrahorn/`, and pins `Vestrahorn` under `Work`.
3. **External Tools:** Click `Open Folder` (or `Show in File Manager`). Run Krita, ComfyUI, and SeedVR, writing outputs into `Work/Vestrahorn/` or subfolders (`diffusion/`, `upscale/`). `FileMonitor` indexes arrivals live on the background worker.
4. **Sort & Compare:**
   * *Small batch (≤10 files):* Open `Work › Vestrahorn` (or toggle `Alt+W` Work Strip) → `Compare` → knockout compare (`←`/`→`, `Space` Flip, linked zoom).
   * *Messy batch (35 mixed outputs):* Press `Alt+T` for **Table Mode**. Unsorted files sit in `Arrived`. Hit `Cluster Similar` or drag into Piles (`SeedVR 4x`, `Diffusion sky`, `Rejects`). Hold `Space` on any card to peek full-res pixels. Click `SeedVR 4x` → `Ctrl+Shift+C` to enter Compare.
5. **Pick to Wallpapers (`Ctrl+Shift+P`):** From Compare's survivor or the Workbench, open the existing D47 Export sheet pre-targeted to `Wallpapers/` (PNG default, unique filename). Sharpr writes an ordinary file to `Wallpapers/` and stores `(exported_fp → Work/Vestrahorn/, source_fp)`.
6. **Finish (optional):** Right-click `Work › Vestrahorn` → `Finish Workbench`. It leaves the active `Work` sidebar list while the real folder remains untouched under `Folders`.
7. **Later Revisit:** Weeks later in `Wallpapers/`, you spot sky banding on `Vestrahorn_4k.png`. Moving the pointer shows `3840×2160 PNG · Work: Vestrahorn (11) ↗`. Press `Alt+W` to open the Work Strip beside your wallpaper, `Ctrl+Shift+C` to compare it against a runner-up, or `Alt+Shift+W` to jump straight into `Work/Vestrahorn/`. If you deleted that work folder last month, the readout simply reads `3840×2160 PNG`.

### Keyboard Story (Zero Conflicts with D7 Type-to-Search)
Because bare letters trigger search while browsing (D7), browsing shortcuts use modifiers; modal **Table Mode** suspends type-to-search (matching Compare/Crop) so single keys stay effortless:

| Context | Key | Action |
| --- | --- | --- |
| **Browsing** | `Ctrl+Shift+W` | Work on Image(s)… (create or join Workbench) |
| **Browsing** | `Alt+W` | Toggle docked Work Strip (when image has a Workbench) |
| **Browsing** | `Alt+Left` / `Alt+Right` | Step through open Work Strip (filmstrip stays put) |
| **Browsing** | `Alt+Shift+W` | Jump to image's Workbench folder in sidebar |
| **Browsing** | `Alt+T` | Toggle Table Mode for current Workbench / folder |
| **Workbench / Strip** | `Ctrl+Shift+P` | Pick to Wallpapers… (D47 Export + back-link) |
| **Table Mode** | `Arrows` / `Tab` | Move card focus / jump between Piles |
| **Table Mode** | `Space` | Full-resolution Viewer Peek on focused card |
| **Table Mode** | `G` / `Shift+G` | Group selection into Pile / Ungroup Pile |
| **Table Mode** | `F2` | Rename focused Pile (or file if single card) |
| **Table Mode** | `Ctrl+Shift+C` | Open Compare on selected cards or focused Pile |
| **Table Mode** | `Ctrl+B` | Save focused Pile / selection as a permanent Bucket |
| **Table Mode** | `0` / `+` / `-` | Fit board / zoom in / zoom out |
| **Table Mode** | `Delete` / `Escape` | Immediate Trash + Undo (D25) / close Peek → exit Table |

---

## 5. Solving Bucket Clutter

Buckets fail when they carry both **permanent collections** (`Nature`, `Art`) and **disposable working scratchpads** (`temp-compare`, `Edits › Cropped`). Automatically turning canvas drag-groups into sidebar buckets would flood the sidebar within a week.

**Concrete rule — strict two-tier separation:**
1. **Piles are local to a Workbench / Table and never appear in `Buckets`.** Dragging cards together or pressing `G` creates a local Pile frame stored against that folder. You can make eight messy piles (`too dark`, `bad hands`, `seedvr 2x`) with zero sidebar footprint; deleting the work folder removes its Piles automatically.
2. **Promotion to a Bucket is explicit.** Right-click a Pile header (or press `Ctrl+B`) → `Save Pile as Bucket…` creates a permanent fingerprint-keyed Bucket only when you intentionally want one.
3. **Active `Work` list stays short.** `Work` in the sidebar lists only *active* Workbenches (typically 1–6). `Finish Workbench` unpins a completed folder (touching no files); inactive Workbenches older than 30 days auto-fold under a collapsed `Older (N) ▸` row.
4. **Stop D35 double-logging inside Workbenches.** Crops and exports done *inside* a Workbench already live together there, so they shouldn't also spam `Edits › Cropped / Exported` (D35 remains active for standalone edits outside Workbenches).

---

## 6. Proposed Decisions for the Owner

1. **D50 (Revises D9; narrowly lifts Non-Goal "version tracking, lineage, or image families"):** Sharpr stores lightweight, advisory **Workbench links** (`source fingerprint ↔ real work folder ↔ exported pick fingerprint`) so a finished wallpaper points back to its work folder while that folder exists, without version trees, relationship types, or hidden managed storage. *Why:* Closes the broken wallpaper round-trip while avoiding every failure of `external-edit-workflow.md`.
2. **D51 (Extends D10):** A Workbench is a real folder (recursing across subfolders like `diffusion/` and `upscale/`) that feeds directly into the Work Strip and Compare without creating a temporary bucket. *Why:* Eliminates throwaway-bucket busywork in workflow 3.
3. **D52 (Local Piles vs. Global Buckets):** Spatial groups on the Table are folder-scoped **Piles** that stay out of the sidebar unless explicitly promoted via `Save Pile as Bucket…`. *Why:* Enables messy freeform sorting without bucket rot.
4. **D53 (Extends `design.md` Layout & Components):** Add a docked bottom **Work Strip** (closed by default, `Alt+W`, reusing `CandidateStrip`) and **Table Mode** (full-window GPU `GtkSnapshot` canvas, `Alt+T`, collapsing sidebar/filmstrip via `mode_header.rs`). *Why:* Preserves normal browsing untouched while giving multi-image workspaces a spatial sorting tool.
5. **D54 (Refines D35):** Edits performed inside a Workbench do not auto-append to the global `Edits › Cropped / Exported / Duplicated` buckets by default. *Why:* Prevents redundant clutter once Workbenches hold those outputs.
6. **D55 (Work root convention):** Workbenches are ordinary subfolders under a user-chosen Work root inside the library (e.g. `~/Pictures/Work/`), never hidden app storage; any existing folder can be pinned to or unpinned from `Work` without moving files. *Why:* Keeps folders as the sole source of truth and matches the owner's existing `Pictures/Work/` directory.

---

## 7. Open Questions Only the Owner Can Answer

1. **Per-image vs. batch workbenches:** Should `Work on Image…` default to a new dedicated folder `Work/<stem>/`, or do you usually prefer adding to one shared batch folder (e.g. `Work/2026-12/`)?
2. **Subfolder scaffolding:** Should a new Workbench start completely flat (recursing into whatever subfolders you or tools create), or pre-create configurable empty subfolders (`edit/`, `diffusion/`, `upscale/`)?
3. **Source file in a new workbench:** When starting work without cropping, should Sharpr copy the source image into the work folder immediately (ready for external tools, using extra disk space) or just link the original in place until you Crop/Duplicate?
4. **Build priority:** Which hurts more *today*—the round-trip bookkeeping (`Work/` ↔ `Wallpapers/`, Stage 1) or visually grouping 20–50 mixed outputs on a board (Table Mode, Stage 2)?
5. **Finishing a workbench:** After picking a winner to `Wallpapers/`, do you normally keep intermediates, move them to `Backup/`, or delete the work folder? (Decides whether `Finish Workbench` only unpins or also offers confirm-first cleanup of non-picked files.)
6. **External tool handoff:** Are `Open Folder` (in file manager) + `Copy Path` enough for ComfyUI/SeedVR/Krita, or do you want an `Open With…` action directly in the Workbench bar?

---

## 8. Risks to the "Fast and Quiet" Feel — and Guardrails

| Risk | How It Creeps In | Guardrail |
| --- | --- | --- |
| **Noisy casual browsing (violates D18)** | Workbench badges on filmstrip cells or auto-opening the Work Strip while scrolling `Wallpapers/`. | Zero new filmstrip badges. Work Strip **never opens unprompted**—only on `Alt+W` or clicking the existing hover/move readout chip. |
| **Canvas stalls or RAM spikes** | Full-res decodes for 50 cards or hundreds of `GtkWidget` trees inside a zoomable container. | Render Table cards directly with GPU `GtkSnapshot` textures (`GskTransform` + frustum culling) from the existing bounded thumbnail cache; warn above ~300 items; release canvas textures on exit. |
| **Repeating Survey's flaw (D43)** | Trying to judge sharpness/banding on zoomed-up thumbnails in Table Mode. | Position Table Mode strictly for **grouping and triage**: `Space` peeks full-res pixels and `Ctrl+Shift+C` hands any Pile straight to Compare. |
| **Ghost lineage (repeating `external-edit-workflow.md`)** | Treating SQLite links as authoritative after external folder deletes/renames. | Links are **advisory hints only**: a missing work folder simply hides the back-link with zero toasts, tombstones, or repair dialogs. |
| **Breaking type-to-search (D7)** | Assigning bare letters (`w`, `t`, `p`) while browsing. | Modifiers required while browsing (`Ctrl+Shift+W`, `Alt+W`, `Alt+T`); bare keys live strictly inside modal Table Mode (`mode_header.rs`). |
| **1024×600 cramping** | Tall horizontal docks or overlays eating viewer height. | Work Strip caps at ≤92 px and auto-hides in Crop/Compare/Fullscreen; Table Mode collapses sidebar + filmstrip for full 1024×558 space. |
