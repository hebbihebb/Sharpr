> Research input to `docs/reference/workbenches.md` (December 7, 2026). Historical evidence, not instructions; where it disagrees with the reference doc, the reference doc wins.

# Sharpr Table Mode — Zoomable Spatial Canvas Design Specification

*Lead interaction design pass building on `design-gemini.md` (Concept C: Workbenches), integrating the owner's product verdicts, and directly answering `systems-codex.md` and `critique-codex.md`. Grounded in `product.md` (D1–D49), `design.md`, `ui-gtk.md`, `architecture.md`, `interface-inventory.md`, and Sharpr's GTK4 codebase (`guide_layer.rs`, `compare_view.rs`, `crop_view.rs`, `compare_page/candidates.rs`, `thumbnails/worker.rs`, `thumbnails/cache.rs`, `mode_header.rs`, `compare_controller.rs`, `window.rs`, `bench.rs`). Design only; no repository files modified.*

---

## 0. Executive Summary & Core Job

The owner's direction is unambiguous: **the full zoomable, pannable sorting canvas ("Table Mode") is the centerpiece of Sharpr's workspace evolution**, not an optional fallback behind a static grid.

A **Workbench** is any real folder under `~/Pictures/Work/` (Sharpr centers on the user's Pictures library)—whether created inside Sharpr via **"Send to Work"** or made by hand in a file manager. Sending an image to work from e.g. `Wallpapers/` **moves** the original into `~/Pictures/Work/<image-name>/originals/` (one image per Workbench by default, with the option to add to an existing Workbench) and remembers its origin folder in SQLite. Further subfolders (`upscaled/`, `rejected/`, `chatgpt image/`, `diffusion/`) are created on the fly either via Sharpr (`+ Subfolder` on the board) or in the file manager; Sharpr works seamlessly with both.

**The core job Table Mode is designed around:**
1. **Sort, group, and select images in various states of upscale or regeneration** across a Workbench in a fluid back-and-forth loop—comparing original vs. upscales vs. regenerations without losing spatial context.
2. **Group first, name optionally:** Auto-group on first open by offline **EmbeddingGemma similarity** with optional centroid-suggested Pile labels (never stored as image tags), while persisted user layouts always win on reopen—plus explicit **Auto-Group** (loose cards only) and **Explode** (dissolve focused or all Piles) actions, both undoable.
3. **Send the winning image home without leaving a lost near-duplicate behind:** Moving the chosen winner out of the Workbench to its origin folder (defaulting to `<original-stem>-<suffix>.<ext>`, editable) moves any original still sitting there into the Workbench's `originals/` folder (nothing deleted!), records the link strictly in SQLite (never file metadata), and relinks Wallslæd.

Every engineering concern from `systems-codex.md` and `critique-codex.md` is solved inside this canvas architecture:
- **Zero regression to filmstrip or viewer:** One custom GPU-composited `GtkWidget` (`GtkSnapshot`) fed by a capped auxiliary decode lane that yields to visible filmstrip work and frees 100% of its textures on exit.
- **Never repeat Survey's blur (D43):** 4-tier progressive LOD automatically upgrades zoomed visible cards (`160 px → 512 px → ≤1600 px`) within a strict 208 MiB RAM cap, backed by instant cancellable full-res **Peek (`Space`)** and **Compare (`Ctrl+Shift+C`)**.
- **Zero shortcut clashes:** Browsing's `Alt+Left`/`Alt+Right` (filmstrip navigation, `window.rs:2654`) and D7 type-to-search stay untouched; single-letter keys live strictly inside modal Table Mode (`mode_header.rs`).
- **No bucket clutter or generated tags:** Piles stay local to the board until explicitly promoted via `Save Pile as Bucket…`, hold **file instances** (not all identical copies), and auto-suggested Pile labels never touch `tags.sqlite3`.

---

## 1. Prior Art Research & What Sharpr Steals

*Sources verified via web search are cited inline; workflow observations from desktop usage are marked `[experience]`.*

| Tool | Core Pattern | Steal for Sharpr | Reject (and Why) |
| --- | --- | --- | --- |
| **Rnote** (`flxzt/rnote`, Rust + GTK4) | Single custom GTK4 widget drawing via `GtkSnapshot` / `GskRenderNode`, camera transform matrix, spatial index (`rstar` R-tree) for viewport culling, cached `GdkTexture` tiles ([Rnote](https://rnote.flxzt.net/), [GitHub](https://github.com/flxzt/rnote)). | **Single-widget `GtkSnapshot` pipeline + frustum culling + cached `GdkTexture`s**—proves smooth GPU-composited infinite canvases in Rust/GTK4 without hundreds of `GtkWidget` children. | Heavy vector-stroke tile invalidation and `rstar` dependency (see §7.3: a zero-dependency spatial hash grid fits 50–2,000 image cards better). |
| **PureRef** | Infinite neutral-dark 2D reference board, fast hotkey packing (`Ctrl+P` optimal arrange, `Ctrl+O` optimize), zero-chrome focus ([PureRef](https://www.pureref.com/)). | **Neutral dark canvas spatial memory**, organic shove-aside placement, one-key `Tidy` packing. | Proprietary `.pur` archive disconnected from real folders; right-drag pan stealing native context menus. |
| **Figma (Sections & Canvas)** | GPU canvas with **Sections** (open titled containers whose headers stay readable at wide zoom), zoom-to-fit, aggressive LOD culling ([Figma](https://www.figma.com/) `[experience]` + web). | **Open framed Piles** whose header pills clamp to crisp screen-space typography when zoomed out, plus `Fit` / `Zoom to Pile`. | Nested auto-layout frames, design-tool chrome, multi-tool modes. |
| **tldraw & Miro** | Spatial culling, 3-tier LOD simplification at wide zoom, directional arrow-key spatial navigation, WCAG 2.2 live-region screen-reader announcements ([tldraw](https://tldraw.dev/), [Miro](https://miro.com/)). | **Directional 2D arrow-key focus**, screen-reader live announcements (`gtk_accessible_announce`), 3-tier LOD degradation. | Hybrid HTML DOM per card, collaborative cursors, sticky notes. |
| **Milanote & Apple Freeform** | Visible open containers that auto-reflow dropped items cleanly ([Apple Freeform](https://www.apple.com/freeform/)). | **Drag-in auto-reflow inside Piles** so upscale/regen variants stay visible side by side rather than buried behind one icon. | Cloud sync, drawing pens, nested sub-boards. |
| **Kosmik / Muse** | Local-first spatial research boards with "piling" and semantic altitude zoom ([Kosmik/Muse research](https://interfacelineage.com/)). | **Optional Pile folding** (collapse a `rejected/` or completed Pile into a compact fanned deck on demand). | Embedded web browsers, opaque forced stacks. |
| **Excalidraw** | Lightweight canvas, crisp marquee selection, instant undo, `?` shortcut sheet `[experience]`. | **Compact `?` controls overlay** and single-key modal fluency. | Sketchy hand-drawn styling (violates `design.md` Principle 7). |
| **Eagle / Lightroom / Capture One** | Fast local visual filtering, multi-select grids, instant `Space` loupe / compare handoff `[experience]`. | **Instant `Space` full-res Peek** and **dim-non-matches filtering** without destroying spatial layout. | Managed copied libraries (Eagle) or rigid grid-only layouts (Lightroom/Capture One). |

---

## 2. Feel: Navigation, Selection, Drag Physics, Tidy & Undo

### 2.1 Camera & Zoom
The canvas camera is pure geometry `(pan_x, pan_y, zoom)` (GTK-free and unit-testable, mirroring `ui/crop_view.rs`), where `zoom = 1.0` draws a standard 16:9 card at **224 × 126 logical pixels** (area-normalized for other aspects, see §8.2).

- **Pointer-anchored invariant:** Every zoom keeps the world point under the cursor stationary:
  `world_pt = (pointer - pan) / old_zoom` → `new_pan = pointer - world_pt * new_zoom`
  (matching `CropView::zoomed_at` in `crop_view.rs:117` and `CompareView::zoomed` in `compare_view.rs:74`).
- **Input mapping (native Wayland / GTK4 distinction via `GdkScrollUnit`):**
  - **Mouse wheel (`GdkScrollUnit::Wheel`):** Zoom at pointer, `1.18×` per detent (`Ctrl+Wheel` = fine `1.06×`), interpolated smoothly over **110 ms ease-out** when `gtk-enable-animations` is on (instant under reduced motion). Plain wheel = zoom stays 100% consistent with Sharpr's Viewer, Compare, and Crop Copy.
  - **Touchpad two-finger scroll (`GdkScrollUnit::Surface`):** 2D pan (`EventControllerScrollFlags::BOTH_AXES | KINETIC`) with native Wayland kinetic decay.
  - **Touchpad pinch (`GtkGestureZoom`) & `Ctrl+Touchpad Scroll`:** Continuous direct zoom at gesture centroid (zero smoothing lag).
  - **No rubber-band or zoom overshoot:** Hard clamps—sharp, precise instrument feel (`design.md` Principle 2).
- **Zoom limits:**
  - **Floor:** `min(0.05, 0.55 * fit_all_scale)` — even a 1,000-card board fits cleanly down to `5%`.
  - **Ceiling:** `4.0` (400% card-world scale, drawing a 16:9 card ~900 px wide). Pixel-peeping at 1:1–20× belongs in **Peek (`Space`)** and **Compare (`Ctrl+Shift+C`)**.
- **Camera jumps (180 ms ease-out; instant under reduced motion):**
  - **`0` / `[Fit]` / double-click empty space:** Zoom-to-Fit all cards and Piles with 44 px screen margin.
  - **`F` / double-click Pile header:** Zoom-to-Selection or focused Pile with 52 px margin (capped at `2.0×`).
  - **`+` / `-`:** Step zoom around viewport center (`1.25×` / `0.8×`).

### 2.2 Panning vs. Lasso Selection
Overloading `Space` for pan would collide with `Space` = Peek; stealing Right-drag would break GTK4 context menus. Sharpr's split:

| Gesture | Action | Notes |
| --- | --- | --- |
| **`Ctrl + Left-drag` anywhere** | **Pan canvas** | **Essential:** works even when starting directly over a card or Pile; a short `Ctrl+Click` (< 4 px move) on a card still toggles selection. |
| **Left-drag on empty space** | **Pan canvas** | Direct "grab the table" feel (`grab` / `grabbing` cursor). |
| **Middle-drag anywhere** | **Pan canvas** | Universal pan (matches D39 Crop). |
| **Two-finger touchpad scroll** | **Pan canvas** | Native smooth 2D scroll with Wayland kinetic fling. |
| **Left-drag on a card** | **Move card(s)** | Moves card or current selection; drop onto card/Pile to group. |
| **`Shift + Left-drag` on empty space** | **Lasso (marquee) select** | Crisp 1 px accent rectangle with 14% accent fill; live selection preview. |
| **`V` key (or `[Pan|Lasso]` pill)** | **Toggle default Left-drag** | Optional sticky toggle for heavy lasso-sorting sessions. |

### 2.3 Selection, Drag Physics, Snapping & Overlaps
- **Selection:** Click selects one card; `Ctrl+Click` toggles; `Shift+Click` extends; click Pile header selects the Pile and all its members; click empty space clears selection; `Ctrl+A` selects all visible (unfiltered) cards (D25).
- **Drag physics:** 4 px deadzone prevents accidental nudges on click. Lifted cards jump to top z-order with a sharp `5 px, 5 px` hard offset shadow plate (`rgba(0,0,0,0.52)`, no soft glow per `design.md` Principle 7). Multi-card drags preserve relative offsets until dropped into a Pile. Dragging within 36 px of any viewport edge auto-pans smoothly (ramp 120 → 480 px/s).
- **Snapping:** Quiet 1 px dashed accent alignment hairlines appear when a dragged edge aligns within 6 screen-px of a nearby loose card or Pile edge (gentle pull, never sticky). Holding `Alt` bypasses snapping.
- **Overlaps:** Loose cards overlap freely (natural light-table feel); clicking brings a card to top z-order. Cards inside a Pile auto-reflow into a neat non-overlapping grid.

### 2.4 Auto-Group, Explode, Tidy & Full Undo
- **`Auto-Group` (top bar / context menu):** Regroups **only loose/ungrouped cards** by offline EmbeddingGemma similarity without disturbing any Piles the user already arranged (100% undoable).
- **`Explode` (`Shift+G` or top-bar button):** Dissolves the **focused Pile** back into loose cards—or, when no Pile is focused, dissolves **all Piles** on the board back into loose cards (100% undoable; never touches files).
- **`Tidy` (`T`):** Context-aware and 100% undoable—repacks the focused Pile, packs 2+ selected loose cards into a tight sub-grid in place, or (with nothing selected) arranges all Piles cleanly along the top rows and shelf-packs loose cards below.
- **Undo / Redo (`Ctrl+Z` / `Ctrl+Shift+Z`):** 100-step session stack covering every board layout mutation (move, multi-move, pile create/add/remove/merge/split/explode/rename/fold, `Tidy`, `Auto-Group`). File operations (`Delete` trash, `Send Home` two-way move) execute through `file_jobs` with their own dedicated Undo action on the Sharpr notice (D25), never silently colliding with layout Undo.

---

## 3. Groups (Piles), Offline Auto-Naming & Bucket Separation

### 3.1 Grouping Matters More Than Naming
In an active upscale/regeneration Workbench, the user cares most about **which variants belong to the same picture/idea**—not inventing filenames or group titles up front. Therefore:
- **Piles can exist unnamed** (showing only the member count `· 5`), OR wear an **auto-suggested label** from Sharpr's offline EmbeddingGemma model, OR take a user-typed name via `F2`.
- **Offline EmbeddingGemma auto-suggested Pile labels (strictly Pile-only, NEVER image tags):**
  - When a Pile forms (either via `Auto-Group by Similarity` or manually from ≥ 2 indexed cards), an off-thread helper computes the Pile's **mean normalized EmbeddingGemma vector (centroid)** and scores it against a small bundled static vocabulary list (~300 plain descriptive phrases/nouns pre-embedded for the active model key, e.g. `"Mountain dawn"`, `"Northern lights"`, `"Neon alley"`, `"Desert dunes"`, `"Forest mist"`, `"Ocean cliffs"`, `"Portrait study"`).
  - If the top candidate exceeds a conservative confidence margin (honest state, UX Principle 5), the Pile header displays it subtly prefixed/styled as a suggestion (`~ Mountain dawn · 6`, dimmed slightly vs. user-authored titles). If confidence is low or images are unindexed, it falls back cleanly to a subfolder hint (e.g., `upscaled · 4`) or an unobtrusive count-only / `Group 1` header.
  - **Ironclad invariant (no generated tags):** Auto-suggested labels live **only** as an optional display title on the `workspace_piles` container (`title_source = 'auto' | 'user' | 'none'`). They are **never** written to `tags.sqlite3`, never stored per image, never indexed as tags, and vanish if the Pile is ungrouped. Pressing `F2` edits or clears the title in place (`title_source = 'user'`).

### 3.2 Forming, Editing & Folding Piles
1. **Auto-Group by Similarity (first-class starting layout):** See §5.2.
2. **Card onto Card:** Dropping card A onto loose card B (≥ 30% overlap) shows a dashed accent frame + `+ New Pile` pill and wraps them into a Pile side by side.
3. **Card(s) onto Pile:** Dropping anywhere inside a Pile highlights its border (`2 px` accent) and appends them into its auto-reflow grid.
4. **Selection + `G`:** Wraps 2+ selected loose cards into a Pile; if invoked on a subset *inside* a Pile, splits them into a new sibling Pile beside it.
5. **Drag out of Pile:** Dragging card(s) > 24 world-px past the Pile border detaches them back to loose canvas; empty Piles (0 cards) dissolve automatically.
6. **Explode / Ungroup (`Shift+G`):** Dissolves the focused Pile (or all Piles when none is focused) back into loose cards in place. **Never touches files.**
7. **Merge Piles:** Drag Pile A by its header onto Pile B (160 ms dwell prevents accidental pass-over merges; shows `Merge into "<B>"` pill) → combines all cards into Pile B (undoable).
8. **Title-aware sizing & zero header overlap:** Every Pile frame calculates its minimum width to fit its full title + count + header controls without ugly truncation, and at low zoom the screen-clamped header grows **upward** above the card body edge (`header_bottom ≤ card_area_top`) so a Pile header never overlaps the cards inside it.
9. **Optional Folding (`C` or `▾`/`▸`):** Open frames are the default so every variant stays visible at a glance. Any Pile (especially `rejected/` or finished sets) can be folded on demand into a compact 3-card fanned stack (sized to fit its header title cleanly) that still accepts drops!
10. **No Nesting (Flat 1-Level Piles):** Buckets already provide nested inheritance (D4). Keeping Piles strictly flat guarantees crisp hit-testing, direct Compare handoff, and zero double-reflow jitter.

### 3.3 Piles vs. Buckets & File-Instance Identity
- **Strict two-tier separation (D52):** Piles are local to the board and never clutter the sidebar `Buckets` tree.
- **Explicit promotion (`Ctrl+B` → `Save Pile as Bucket…`):** Opens Sharpr's compact Bucket sheet pre-filled with the Pile's title and `palette.rs` swatches. Writes through `buckets.rs` (fingerprint-keyed) as a **one-way snapshot** (not live sync, so later messy sorting never corrupts a saved Bucket) and displays a quiet 6 px bucket-color dot in the Pile header.
- **File-instance identity (answering `critique-codex.md` #2):** A Pile holds **specific file instances** on disk (`rel_path` + observed fingerprint), **not** all identical copies across the library. Each file sits in **at most one Pile** on a board. Only when explicitly saved as a Bucket does membership transition to Sharpr's D3 fingerprint-keyed Bucket semantics.

---

## 4. Levels of Detail (LOD) & Upscale-State Readability

D43 retired Survey because stretching 160 px thumbnails left images too blurry to judge. Table Mode solves this with a **4-tier progressive LOD ladder** tuned specifically for judging upscale/regeneration progress, plus instant full-resolution **Peek**:

| Zoom Band | Drawn Card Height (logical px) | Image Source | Labels & Provenance Chrome | Memory Budget / Eviction |
| --- | --- | --- | --- | --- |
| **Tier 0: Overview** (`5% – 18%`) | `< 28 px` | Cached 160 px texture (GPU trilinear downscale) or aspect-tinted block while loading | **None on cards.** Screen-clamped Pile header pills (`~ Mountain dawn · 8`) so 500+ cards remain navigable | Uses Tier 1 cache (0 extra bytes) |
| **Tier 1: Triage** (`18% – 75%`) | `28 – 160 px` | Existing **160 px-height** thumbnail (`thumbnails-r1` disk cache + warm filmstrip memory reuse) | Quiet `1 px` hairline; at ≥ 78 px tall, corner provenance & quality pills: **`ORIG`** (blue-tinted chip), **`<4K`** (amber warning, D18), **`PANO`** | Max **96 MiB** LRU (~550 16:9 RGBA tiles) |
| **Tier 2: Inspect** (`75% – 180%`) | `160 – 480 px` | **512 px-height** worker decode triggered when `drawn_h * device_scale > 184 px` after 80 ms pan/zoom settle | Compact bottom OSD strip: middle-ellipsized filename + `3840×2160 PNG` + subfolder pill (`upscaled/`, `chatgpt image/`, `rejected/`) | Max **64 MiB** RAM-only LRU (~35–45 visible cards) |
| **Tier 3: Deep Zoom** (`180% – 400%`) | `> 480 px` (1–4 cards visible) | **Up to 1600 px long-edge** display-scaled decode (or native if smaller), reusing `crop_view::needs_full_resolution`; `ScalingFilter::Nearest` once `drawn_scale ≥ 2.0` (`compare_view.rs:411`) | Full filename, exact resolution, format, **Real detail** estimate if measured (D48: e.g. `real ≈ 1080p · upscaled`), subfolder & origin link | Max **48 MiB** hard cap (≤ 4 resident textures) |
| **Peek (`Space`)** | Full canvas | Full viewer decode pipeline (`display_scale` + on-demand 1:1 native), cancellable | Standard Sharpr corner readout (D18 + D48 real detail + origin link), `←`/`→` stepping | 1 active texture, freed immediately on close |

Total Table texture budget is hard-capped at **≤ 208 MiB**, and **0 MiB stays resident** after exiting Table Mode.

### Minimap / Overview (`M`)
- Quiet toggleable `172 × 108 px` `--sharpr-osd-bg` box at bottom-right showing Pile frames, loose cards, and a draggable viewport rectangle. Auto-hidden at `1024×600` unless toggled; clicking or dragging jumps the camera instantaneously.

---

## 5. Provenance, "Send Winner Home", External Moves & Whole-Library Search

This section directly implements the owner's workflow around `~/Pictures/Work/` and prevents originals from lingering as lost near-duplicates in `Wallpapers/`.

### 5.1 "Send to Work", Arbitrary Subfolders & Starting Layout
- **Any folder under `~/Pictures/Work/` is a Workbench:** Whether created inside Sharpr or made by hand in a file manager. Layouts and Piles **persist** in `library-index.sqlite` (debounced 500 ms), and **every persisted user change always wins** over any later auto-grouping.
- **"Send to Work" (`Ctrl+Shift+W` inside Sharpr):**
  - Sending an image from e.g. `Wallpapers/` to work **moves** the original into `~/Pictures/Work/<image-name>/originals/` and records its `origin_folder` in SQLite (one image per Workbench by default; the compact sheet also lets you add the image into an existing Workbench instead).
  - Additional subfolders (`upscaled/`, `rejected/`, `chatgpt image/`, `diffusion/`, etc.) are created on the fly—either via **`+ Subfolder`** right on the board/context menu (creating the real directory and optionally moving selected cards/Pile into it) or by the user in a file manager. Sharpr reconciles both seamlessly.
- **Ordinary folders, Buckets, Search results, or Explicit selections (≥ 2):** Openable in Table Mode with **session-only** layout/Piles (promote via `Save Pile as Bucket…` or moving into `Work/`).
- **First-Open Similarity Auto-Grouping (approved):**
  - When a Workbench opens for the **first time with no saved layout** (and ≥ 6 indexed images), Sharpr auto-groups its files into offline EmbeddingGemma similarity Piles (separating `rejected/` into a folded Pile), placing each `ORIG` first followed by highest-res upscales, with offline centroid-suggested titles (`~ Mountain dawn`). Unindexed images stay loose in an `Unindexed` row.
  - Because **persisted user edits always win**, reopening a Workbench never overrides the user's arrangement. At any later time, **`Auto-Group`** clusters only remaining loose cards without touching existing user Piles, and **`Explode`** dissolves the focused Pile (or all Piles if none focused) back into loose cards—both 100% undoable (`Ctrl+Z`).

### 5.2 Showing Provenance on the Canvas (Original vs. Upscales/Regenerations)
When a Workbench contains outputs derived from library images (whether copied in by the user, cropped via Sharpr, or generated/upscaled externally):
- **Origin detection (offline, advisory until confirmed):** Using existing D44 `Exact` / strong-`Close` vectors across the library (outside `Work/`), Sharpr identifies when a Pile's cards match an image sitting in `Wallpapers/` or another library folder (`origin_path`).
- **Card badges (quiet, D18-compliant):**
  - **`ORIG`** (blue hairline chip): The original image (either inside the Workbench, or a linked virtual reference badge in the Pile header: `Origin: Wallpapers/Vestrahorn.jpg · 1920×1080`).
  - **`ORIG · In Work`** (teal/muted chip): An original that has already been **moved out of `Wallpapers/` into the Workbench** when its winner replaced it—always visible and findable beside its successor's iterations.
  - **`4K` / `<4K` / `upscaled` (D48):** Resolution and real-detail cues so you immediately tell a genuine 4K SeedVR pass from a soft 1080p draft.
  - **Subfolder cue:** At Tier 2+ or hover, shows relative subfolder (`upscaled/`, `chatgpt image/`, `rejected/`) so arbitrary user subfolders stay legible without needing separate folder views.

### 5.3 The "Send Winner Home" Moment (Two-Way Move, Editable Suffix, DB-Only Link)
**Sending a winner out of a Workbench is a MOVE to the origin folder**, never a redundant export copy and never writing metadata into image files (`AGENTS.md` forbids metadata write-back):

```text
BEFORE (in Wallpapers/ & Work/Vestrahorn/):
  Wallpapers/Vestrahorn.jpg                    (if still in Wallpapers/, e.g. manual work copy)
  Work/Vestrahorn/originals/Vestrahorn.jpg     (or already here via "Send to Work")
  Work/Vestrahorn/upscaled/
      seedvr2_4x_00231.png                     (3840×2160 — chosen winner)
      chatgpt_sky_v2.png                       (3840×2160 — runner-up)

USER ACTION: Select winner (on Table or Compare survivor) → Send Home (Ctrl+Shift+P)
  ┌─ Send Winner Home ───────────────────────────────────────────────────────┐
  │ Winner (moves OUT to origin folder):                                     │
  │   upscaled/seedvr2_4x_00231.png  ──►  Wallpapers/                        │
  │   Filename: [ Vestrahorn-upscaled ] [.png]   (editable; suffix from dir) │
  │                                                                          │
  │ Original (if still in Wallpapers/, moves INTO originals/ — not deleted): │
  │   Wallpapers/Vestrahorn.jpg  ──►  Work/Vestrahorn/originals/Vestrahorn.jpg
  │                                                                          │
  │ [✓] Transfer original's Buckets (Nature, Favorites) & relink Wallslæd    │
  │ Relationship stored in Sharpr's SQLite DB only (no file metadata write). │
  │                                           [Cancel]  [Move & Link ↵]      │
  └──────────────────────────────────────────────────────────────────────────┘

AFTER (atomic-safe move via file_jobs, full Undo):
  Wallpapers/Vestrahorn-upscaled.png           (3840×2160 — linked in SQLite → Work/Vestrahorn/)
  Work/Vestrahorn/originals/Vestrahorn.jpg     (1920×1080 — badged "ORIG · In Work" inside the Pile!)
```

- **Winner's filename:** Defaults to **`<original-stem>-<short-suffix>.<winner-ext>`**, deriving `<short-suffix>` from the winner's subfolder or tool hint (`upscaled/` → `upscaled`, `chatgpt image/` → `chatgpt`, `diffusion/` → `diffusion`, fallback `edit`), **editable right in the Send Home sheet** (with D40's protected extension chip). Collision-safe via `rename_no_replace`.
- **Original safety (nothing deleted):** If the original is still sitting in the origin folder, Send Home **moves it into `Work/<name>/originals/`** (creating `originals/` on demand). If "Send to Work" already moved it into `originals/` earlier, Send Home simply keeps it there and links the new winner to it.
- **Database-only link + Wallslæd Relink:** Stored strictly in `library-index.sqlite` (`workspace_links`), **never written into EXIF/XMP/PNG metadata** (removed feature per `AGENTS.md`). Carries bucket memberships via `buckets::replace_identity` and calls Wallslæd's local session-bus `Relink`.
- **One-click Undo:** Reverses the move(s), restores bucket memberships, and notifies Wallslæd.

### 5.4 When the Move Happens Outside Sharpr (File Manager Detection)
The owner also moves winners out of `~/Pictures/Work/` using Dolphin/Nautilus. Sharpr handles this honestly without silent file moves:
1. Background reconciliation (`W3` + fingerprint/vector pass) notices that a file previously tracked inside a Workbench disappeared from `Work/` and appeared in `Wallpapers/` (or any non-Work folder), **OR** that a new file landed in `Wallpapers/` that is a D44 `Exact` / strong-visual match to another image already in `Wallpapers/` while a matching Workbench exists.
2. **Non-destructive flag + 1-click repair:** Whenever a near-duplicate sits in the **same non-Work folder** as its original, Sharpr flags it with a quiet amber banner (in Table Mode, Viewer readout, and Search status):
   `Near-duplicate in Wallpapers/: seedvr2_4x_00231.png sits beside Vestrahorn.jpg · [Move original → originals/ & link] [Keep both]`
3. Clicking **Move original → originals/ & link** moves the old original into `Work/<name>/originals/`, transfers buckets, relinks Wallslæd, and records the SQLite link (with Undo). Clicking **Keep both** dismisses the warning for that pair.

### 5.5 Whole-Library Search & Relationship Honesty
Workspace files **appear in whole-library search** (no hidden silos), with their relationship clearly distinguished:
- **Near-duplicate in the SAME non-Work folder = Flagged (Warning):** Amber badge (`Duplicate in folder`) so a forgotten original in `Wallpapers/` can never hide unnoticed.
- **Related file in a DIFFERENT folder (`Work/` vs. `Wallpapers/`) = Useful Context (Info):** Quiet muted badge (`In Work/Vestrahorn` or `Winner in Wallpapers/`) explaining why the variant exists and offering one-click jump to its Workbench.

### 5.6 The `Arrived` Tray (Live External Drops)
Because the workflow is continuous back-and-forth with ComfyUI, SeedVR, Krita, and web downloads, **`Arrived` is a viewport-pinned collapsible tray** anchored top-left inside the canvas (12 px margin) that **only appears when `count > 0`**:
- Waits for `(size, mtime_ns)` stability across 300 ms so half-written PNGs never appear broken.
- Never scatters new files over arranged Piles; drag individual cards straight out of `Arrived` into any Pile or onto open space, or click **`Place All`** (or **`Auto-Place into matching Piles`** using D44 vector similarity!).
- External overwrites at the same path invalidate cached textures in place without moving the card; external deletes quietly remove the card and reflow its Pile.

---

## 6. Integration With Sharpr

### 6.1 Entering, Leaving & `1024×600` Layout
- **Entry:** `Alt+T` from browsing; quiet table toggle button beside `Sort & Filter ▾` in the filmstrip's 42 px header; folder/Workbench/selection right-click → `Sort on Table`; `[Table]` button in the Work Strip.
- **Chrome (`mode_header.rs`):** Collapses sidebar and filmstrip (`hide_side_panels()`), switches `content_stack` to `"table"`, and replaces the 42 px header via `ModeControls` (matching Compare D28 and Crop D39; approved as D53-a exception).

**At `1024×600` (1024 × 558 pure canvas below the 42 px bar):**
```text
┌──────────────────────────────────────────────────────────────────────────────┐
│ [← Done] Work/Vestrahorn · 64 │ [Auto-Group] [Explode] [Tidy] [Cmp] [Send] ?≡│ (42px)
├──────────────────────────────────────────────────────────────────────────────┤
│ ┌─ Arrived (2) [▾] ─┐     ┌─ ⚠ Near-dup in Wallpapers/ · [Move → originals/]┐│
│ └───────────────────┘     └─────────────────────────────────────────────────┘│
│ ┌─ ~ Mountain dawn  5 ───────────── [Cmp] [▾] ┐  ┌─ ~ Northern lights  6 ───┐│
│ │ [ORIG originals/] [4K upscaled/] [chatgpt/] │  │ [ORIG] [4K] [4K] [4K]    ││
│ │ [4K upscaled/] [4K diffusion/]              │  │ [4K] [4K]                ││
│ └─────────────────────────────────────────────┘  └──────────────────────────┘│
│   ┌─ rejected/  11 ───────── [▸] ┐                                           │
│   │  [folded 3-card stack]       │                                           │
│   └──────────────────────────────┘                                           │
│   [Ctrl+Drag / Empty] Pan · [Shift+Drag] Lasso · [G] Pile · [Space] Peek     │
└──────────────────────────────────────────────────────────────────────────────┘
```
- **Exact return on exit (`[← Done]`, `Alt+T`, or layered `Escape`):** Restores sidebar/filmstrip panels, preserves search chips, transfers the Table's active selection back to `state.selected_paths` (`selection_explicit = true`), scrolls filmstrip to focused card (`with_quiet_selection` + idle focus restore per `ui-gtk.md:35`), and restores viewer zoom if the active image didn't change.

### 6.2 Peek, Compare, Crop, Trash, Rename & Filtering
- **Full-Res Peek (`Space`):** Neutral `#1c1c1e` overlay decoded off-thread via Sharpr's viewer pipeline (bounded, cancellable), zoomable up to 20×, `←`/`→` steps through the Pile or selection, shows resolution, format, Below-4K, D48 Real Detail, and origin status; `Space`/`Escape` closes and frees texture immediately.
- **Compare (`Ctrl+Shift+C`):** Reuses `compare_then(paths, done)` (`compare_controller.rs:104`) with a `return_to_table` target. Exiting Compare returns straight to **Table Mode** at the exact saved camera `(pan, zoom)` with **survivors selected**—ready for `Ctrl+Shift+P` (`Send Home`).
- **Crop Copy (`Ctrl+Shift+G`):** Opens existing Crop mode on focused card; returns to Table Mode with the new crop placed beside its source (inside the same Pile).
- **Trash (`Delete`):** Immediate system trash via `file_jobs` (D25) + `"Moved N images to trash · Undo"` notice. `Delete` on a Pile header ungroups the Pile (never silently trashes a Pile's files).
- **Rename (`F2`):** On a Pile header → inline rename (`title_source = 'user'`). On a single card → Sharpr's D40 Rename sheet (protected extension chip).
- **Filter Chips (`Ctrl+F` or `/`):** Wrapping bar below the 42 px header reusing Sharpr's chip parser (`4k`, `below4k`, `upscaled`, `png`, `webp`, `16:9`, `portrait`, `pano`, subfolder or filename text, plus right-click → `Show Similar`). **Dims non-matches to 18% opacity in place** to preserve spatial memory, with `[Select N matches]`.

### 6.3 Key Bindings (Zero Conflicts Verified)

| Context | Key | Action | Conflict Check |
| --- | --- | --- | --- |
| **Browsing** | `Ctrl+Shift+W` | **Send to Work** (move original → `Work/<name>/originals/` or join Workbench) | Preserves D7 bare-letter search |
| **Browsing** | `Alt+T` | Toggle Table Mode | Preserves D7 bare-letter search & `Alt+Left/Right` filmstrip nav |
| **Table** | `Ctrl + Left-drag` | **Pan canvas from anywhere** (over cards, Piles, or empty space) | Essential universal pan (`Ctrl+Click` < 4 px still toggles selection) |
| **Table** | `Escape` | Layered: Close sheet/rename → Close Peek → Close Filter → Clear selection → Exit Table | Matches `window.rs` |
| **Table** | `Space` | Toggle full-res Peek on focused card | Free per D7 |
| **Table** | `G` / `Shift+G` | Group selection into Pile / **Explode** focused Pile (or all Piles if none focused) | Modal Table only |
| **Table** | `C` / `T` | Fold-unfold focused Pile / Tidy (Pile, selection, or board) | Modal Table only |
| **Table** | `F` / `0` / `+` / `-` | Zoom-to-Pile or selection / Zoom-to-Fit / Step zoom | Modal Table only |
| **Table** | `V` / `M` / `A` / `?` | Toggle Pan-Lasso / Minimap / Arrived tray / Controls sheet | Modal Table only |
| **Table** | `Ctrl+F` / `/` | Focus board filter bar (pauses bare-letter keys) | Standard |
| **Table** | `Arrows` / `Tab` | 2D spatial card focus / cycle Piles (`Shift+Arrows` nudges 24 px) | Spatial nav |
| **Table** | `F2` | Rename focused Pile (or file via D40 sheet if single card) | Matches D40 |
| **Table** | `Ctrl+Shift+C` | Compare focused Pile or selection (returns to Table) | Matches D29 |
| **Table** | `Ctrl+Shift+P` | **Send Winner Home** (move winner to origin as `<stem>-<suffix>.<ext>`, pull original → `originals/`, DB link + Wallslæd) | Workbench core |
| **Table** | `Ctrl+B` | Save focused Pile / selection as permanent Bucket | Complements `Ctrl+Shift+B` |
| **Table** | `Ctrl+Z` / `Ctrl+Shift+Z` | Undo / Redo board layout mutation | Standard |
| **Table** | `Ctrl+A` / `Delete` | Select all visible / Immediate Trash + Undo (D25) | Matches D25 |

---

## 7. GTK4 Implementation Architecture (Design-Level)

### 7.1 Single Custom `GtkWidget` (`TableCanvas`) via `GtkSnapshot`
Packing 500 cards into `GtkFixed` creates ~3,000 child widgets and causes layout/CSS cascades on every zoom tick. Extending Sharpr's proven `GuideLayer` (`ui/guide_layer.rs`) and `CompareView` (`ui/compare_view.rs`) pattern:
- **World pass:** `snapshot.push_clip(viewport)` → `snapshot.save()` → `GskTransform::translate(pan).scale(zoom)` → draw visible Pile plates, card textures (`append_scaled_texture` with `Trilinear` < 2×, `Nearest` ≥ 2×), and selection borders → `snapshot.restore()`.
- **Screen-space pass:** After popping the world transform, draw Pile header pills, provenance/resolution chips, card captions (Tier 2/3), snap hairlines, lasso marquee, and Minimap in exact device pixels with cached `PangoLayout`s (`JetBrains Mono`) so text and 1 px hairlines stay sharp at every zoom.
- **Transient widgets only when active:** One reusable `GtkEntry` overlay for inline Pile rename; `Arrived` tray and `Peek` as lightweight sibling overlays hidden when unused.
- **Controllers:** `EventControllerScroll` (`BOTH_AXES | KINETIC`, reading `GdkScrollUnit`), `GestureZoom` (pinch), `GestureDrag` (button 1 card/pile/pan/lasso; button 2 universal pan), `GestureClick` (double-click fit/zoom-to-pile/peek, button 3 context menu), `EventControllerMotion`, `EventControllerKey` (via `mode_header::handle_mode_key`).

### 7.2 Texture Budget & Yielding Auxiliary Decode Lane
- **Filmstrip scheduler untouched (`architecture.md:67`):** Entering Table Mode seeds Tier 1 from resident filmstrip memory textures and shares `~/.cache/sharpr/thumbnails-r1/` on disk.
- **Capped yielding worker:** 1–2 background threads (nice 10, bounded priority queue of 64 visible requests) check `ThumbnailWorker::visible_busy_probe()` (`thumbnails/worker.rs:205`) before every decode and yield whenever the filmstrip queues visible work. Closing Table Mode bumps the Table generation atomic, cancels pending decodes, and drops all Table LRU caches (0 MiB retained).
- **Hard caps:** Tier 1 (160 px) ≤ **96 MiB**, Tier 2 (512 px RAM-only) ≤ **64 MiB**, Tier 3 (≤ 1600 px RAM-only, ≤ 4 cards) ≤ **48 MiB** → **≤ 208 MiB ceiling**.
- **Same-path invalidation & upload pacing:** Cache keys include `(PathBuf, file_size, mtime_ns, LodTier)` (`critique-codex.md` #3). Main-loop texture uploads drain on `GdkFrameClock` capped at **max 4 uploads (or 3 ms) per frame**.

### 7.3 Zero-Dependency Spatial Index & Offline Centroid Naming
- **Spatial index:** A **uniform spatial hash grid** (512 world-unit cells, ~120 lines of pure Rust, zero new crate dependencies per `AGENTS.md`) gives $O(1)$ updates during live 120 Hz dragging and `< 0.05 ms` frustum queries for 2,000 cards—avoiding `rstar`'s packaging/Flatpak cost unless boards ever exceed 5,000+ cards.
- **Offline centroid auto-naming:** Runs on the browse/visual-search worker using already-stored `visual-search.sqlite` vectors (zero `llama-server` launch needed once the ~300-term static vocabulary vectors are bundled or precomputed per model key!). Computes cosine similarity between the Pile's normalized mean vector and the static label vectors in `< 0.2 ms`.

### 7.4 Frame Budget, Hardware Measurement & Accessibility
- **Target on owner's hardware (`petabyte`, Fedora, Lenovo LOQ 15APH8 AMD APU):**
  - `TableCanvas::snapshot()` CPU time: **≤ 2.5 ms** (100 visible cards), **≤ 4.0 ms** (300 visible).
  - Frame time during continuous pan/zoom: **target ≤ 8.3 ms (120 Hz)**, **hard gate p95 ≤ 16.6 ms (60 Hz)**; **0 `mainloop.stall` ≥ 50 ms** (`bench.rs`).
  - Instrumented via `GdkFrameClock` tick timings emitting `table.frame` JSONL events into `SHARPR_BENCH`, plus `/proc/self/status` `VmRSS` snapshots.
- **Keyboard & `GtkAccessible`:** `TableCanvas` (`set_focusable(true)`, `GTK_ACCESSIBLE_ROLE_GRID`) supports 2D directional arrow focus (90° cone scored by `primary + 2.4 * cross`), `Tab` Pile cycling, `Shift+M` click-away `"Move to Pile…"` picker, virtual accessible nodes with `ACTIVE_DESCENDANT`, and `gtk_accessible_announce(..., POLITE)` voicing card name, resolution, provenance, and Pile membership. Honors `.sharpr-high-contrast` and `gtk-enable-animations = false`.

### 7.5 Persistence Model Sketch (Additive Schema — Milestone W5)
Stored in `library-index.sqlite` under version-gated migration (verified pre-migration backup + row-count checks, legacy tables untouched):

```sql
workspace_piles (
  pile_id            TEXT PRIMARY KEY,
  workspace_id       TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
  title              TEXT NOT NULL DEFAULT '',
  title_source       TEXT NOT NULL DEFAULT 'none', -- 'none' | 'auto' | 'user'
  x                  REAL NOT NULL,
  y                  REAL NOT NULL,
  collapsed          INTEGER NOT NULL DEFAULT 0,
  promoted_bucket_id INTEGER NULL,
  created_at         INTEGER NOT NULL,
  updated_at         INTEGER NOT NULL
);

workspace_card_layouts (
  workspace_id       TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
  rel_path           TEXT NOT NULL,                -- instance identity within Workbench
  last_fingerprint   TEXT NULL,                    -- recovery hint on rename inside Workbench
  role               TEXT NOT NULL DEFAULT 'variant', -- 'original' | 'variant' | 'retired_original'
  pile_id            TEXT NULL REFERENCES workspace_piles(pile_id) ON DELETE SET NULL,
  pile_order         INTEGER NOT NULL DEFAULT 0,
  x                  REAL NOT NULL,
  y                  REAL NOT NULL,
  updated_at         INTEGER NOT NULL,
  PRIMARY KEY (workspace_id, rel_path)
);
```
- `workspace_links` (from W2) links `(published_path, published_fp ↔ workspace_id ↔ retired_original_rel_path, retired_original_fp)` so any moved-home wallpaper always points directly to its Workbench and its retired original inside it.

---

## 8. Failure & Edge Cases

1. **1,000+ images:** Initial coordinates compute on a worker (< 2 ms for 2,000 floats). Above 300 images, Table opens at Tier 0 Overview with a quiet note (`"1,140 images · zoom in to inspect, or select a subset"`). Tier 1's 96 MiB LRU evicts off-screen tiles cleanly.
2. **Extreme panoramas (`7680×2160`, 10:1) & tall portraits (`1200×6000`):** Card world footprints use area-normalized sizing with clamped display aspect `[0.45, 2.9]` (max `340 × 260` world-px) and a subtle `PANO` / `TALL` badge so one extreme aspect never breaks a Pile row. Peek and Compare always show true uncropped aspect.
3. **Unreadable / partial / missing-HEIF files:** Honest error plate (`#242428`, dashed error border, filename, explicit `"Unreadable"` or `"Needs HEIF loader"` label)—selectable and trashable, never mistaken for loading.
4. **Files changing while open:** Stamp change invalidates all LOD tiers in place without moving the card; partial writes wait 300 ms for stamp stability before entering `Arrived`; external deletes remove the card and dissolve empty Piles; external moves to `Wallpapers/` beside an original trigger the non-destructive near-duplicate flag (§5.4); root disable/unmount cancels workers and exits Table cleanly.
5. **Two Piles claiming the same image:** Structurally impossible (`PRIMARY KEY (workspace_id, rel_path)` holds one `pile_id`).
6. **Send Winner Home failure mid-swap:** Reuses D49's `file_jobs` atomic-safe staged sequence (temporary non-colliding publish via `Pending`/`rename_no_replace`, verify bytes, move original into Workbench, update SQLite + buckets in one transaction; any step failing rolls back the prior move and never deletes either file).

---

## 9. Proving Plan

### Stage A: HTML Prototype (`canvas-prototype.html`) — Proves Feel & Core Workflow
Tests pointer-anchored zoom, Pan vs. Lasso, card-on-card Pile creation, offline similarity Auto-Group with suggested centroid labels, subfolder/provenance cues (`ORIG`, `4K`, `<4K`, `upscaled/`, `chatgpt image/`), folded `rejected/` Pile, `Space` Peek, `Compare` round-trip, **Send Winner Home (two-way move putting the old original into the Workbench)**, **External Move near-duplicate detection**, `Arrived` tray, Undo, filter dimming, and 4-tier LOD shifts across 64 mixed-aspect cards.

### Stage B: Native GTK4 Spike (Milestone G2) — Proves Smoothness & Memory
Isolated Rust/GTK4 spike running on **500 real 4K-source images** from a copied library on `petabyte` (Fedora / Wayland, Lenovo LOQ 15APH8, release build), measured against B0 baselines:

| Metric | Pass Threshold | How Measured |
| --- | --- | --- |
| **Pan/zoom frame time (500 cards)** | p95 **≤ 16.6 ms** (target ≤ 8.3 ms), **0** `mainloop.stall` ≥ 50 ms | `bench.rs` `table.frame` during 5 s scripted pan + 25%↔200% zoom sweep |
| **Snapshot CPU time (100 visible)** | Median **≤ 2.5 ms**, p95 **≤ 4.0 ms** | `Instant` bracket inside `TableCanvas::snapshot` |
| **LOD upgrade latency (160→512 px)** | Median **≤ 180 ms** on local SSD | `table.lod_upgrade` bench event |
| **Peak memory delta (500 real images)** | **≤ 220 MiB** above idle RSS; returns within **+15 MiB** within 2 s of exit | `/proc/self/status` `VmRSS` before / during / after Table Mode |
| **Filmstrip non-regression** | Rapid scroll & folder-switch p95 within **+5% of B0 baseline** | Paired release bench run before & after Table Mode |
| **1024×600 & Accessibility** | Clean captures at `1024×600` & `1920×1080` (normal + high contrast); keyboard-only Pile → Compare → Send Home passes with AT-SPI announcements | `tools/gtk-offscreen.py` + keyboard & Orca check |

---

## 10. Approved Decisions & Remaining Open Questions

### Owner Decisions (Approved after Prototype Trial)
1. **D53-a (Table Mode layout & canvas centerpiece):** Table Mode is Sharpr's full zoomable, pannable sorting canvas (`Alt+T`), collapsing sidebar and filmstrip via `mode_header.rs` (matching Compare D28 and Crop D39) and restoring exact selection, focus, and viewer zoom on exit.
2. **D53-b (Navigation & panning):** **`Ctrl+Left-drag` pans from anywhere** (including over cards and Piles; `< 4 px` `Ctrl+Click` still toggles card selection), alongside Left-drag on empty space = Pan, Middle-drag anywhere = Pan, two-finger touchpad scroll = Pan, Left-drag on card = Move, and `Shift+Left-drag` (or `V` toggle) = Lasso. `Space` stays dedicated to full-resolution Peek.
3. **D53-c (First-open Auto-Group, persistent user layout wins, Auto-Group & Explode):** Opening an unarranged Workbench auto-groups by offline EmbeddingGemma similarity (with optional centroid-suggested Pile labels stored strictly on Piles, never as image tags). Every user layout edit persists and overrides any later regrouping. Explicit **Auto-Group** clusters only loose cards without disturbing user Piles; **Explode** (`Shift+G`) dissolves the focused Pile (or all Piles if none focused) back into loose cards—both undoable.
4. **D53-d ("Send to Work" & `~/Pictures/Work/` Workbenches):** Any folder under `~/Pictures/Work/` is a Workbench (including hand-created folders). Inside Sharpr, **"Send to Work"** (`Ctrl+Shift+W`) moves the original into `~/Pictures/Work/<image-name>/originals/` (one image per Workbench by default, or add to an existing Workbench) and records its origin folder. Further subfolders (`upscaled/`, `rejected/`, `chatgpt image/`, etc.) are created on the fly in Sharpr (`+ Subfolder`) or in a file manager.
5. **D53-e ("Send Winner Home" — move, editable `<stem>-<suffix>`, DB-only link, Wallslæd Relink):** Moving a winner home moves it to its origin folder named `<original-stem>-<suffix>.<ext>` (default suffix from subfolder/tool hint, e.g., `Vestrahorn-upscaled.png`, editable in the sheet). Any original still sitting in the origin folder moves into `Work/<name>/originals/` (nothing deleted). Links live strictly in Sharpr's SQLite database (zero file metadata write-back, per `AGENTS.md`), buckets transfer, and Wallslæd receives `Relink`. External file-manager moves leaving an original behind trigger a same-folder near-duplicate flag with a 1-click pull-in fix.
6. **D53-f (Flat Piles, file-instance identity & 4-tier anti-blur LOD):** Piles are flat, file-instance-keyed frames local to the board (promoted to Buckets only via explicit `Save Pile as Bucket…`), sized to fit their full title with upward-clamped headers so headers never truncate or overlap cards. 4-tier progressive LOD (`160 → 512 → ≤1600 px`, hard 208 MiB cap) + `Space` Peek prevent D43's blur.

### Remaining Open Questions (2)
1. **Ordinary folder persistence:** Is **session-only** layout right for ordinary (non-Workbench) folders and Buckets, reserving saved layouts strictly for Workbenches under `~/Pictures/Work/`?
2. **Whole-library search filter toggle:** Since Workbench files show in whole-library search with their relationship explained (same-folder near-duplicate flagged vs. cross-folder `Work/` context), do you also want a quick filter chip (e.g., `-work`) to exclude `Work/` when browsing only finished wallpapers?
