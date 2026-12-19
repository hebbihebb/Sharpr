# Sharpr

A fast, offline image library and curation instrument for Linux — built for finding, sorting, comparing, and preparing wallpaper-grade images from large, messy collections. Written in Rust with pure GTK4 and SQLite.

![Sharpr browsing a folder: the filmstrip beside the image viewer](./screenshot.webp)

*Browse: the filmstrip and viewer, with the sidebar hidden.*

![Sharpr Table Mode: a folder of images laid out on the sorting canvas](./screenshot-table.webp)

*Table Mode (`Alt+T`): the same folder spread out on the sorting canvas.*

Sharpr is designed for collections of thousands of downloaded images, generated artwork, and photos whose filenames are meaningless and whose metadata can't be trusted. Browse real folders at full speed, search by describing what an image shows, gather candidates on virtual benches and arrange them on a spatial canvas, compare up to four images at once, edit pictures in place while always keeping the original, and export clean copies — all privately on your own machine.

## Highlights

### Browse & Find

- **Fast multi-root browsing.** Add one or more library root folders (each colour-coded in the sidebar) and disable any subfolder you want excluded from scans, search, indexing, and file actions. Visible thumbnails decode first under a bounded memory window so huge folders stay responsive, and adjacent images prefetch in parallel through sandboxed `glycin` loaders so stepping through 4K/8K images feels instant.
- **Quick navigation & library routing.** Click the breadcrumbs above the viewer, or press `Ctrl+L` to jump to any folder or bench by name; Back and Forward return to each place as you left it. Saving, copying, moving, and exporting use an in-app searchable folder picker with recent destinations, your sidebar folder tree, and a fallback to browse outside the library. Copy, cut, and paste files between folders, or drag them to and from other apps (always as copies).
- **Offline visual search & typed filters.** Start typing anywhere (or press `Ctrl+F`) to search by content — `mountains at dusk`, `woman on a sofa`, `watercolor` — powered locally by EmbeddingGemma 2 through [llama.cpp](https://github.com/ggml-org/llama.cpp). Filter words (`4k`, `below 4k`, `png`, `jxl`, `16:9`, `portrait`, `landscape`, `upscaled`, `bordered`) become removable chips, and `-` excludes matches (`tower -water`, `-png`, `-16:9`). **Save…** keeps a search in the sidebar and re-runs it across your library whenever you open it. Search scopes to the current folder or bench first, with a switch for the whole library, and reports index coverage and match strength honestly.
- **Show Similar & visual sorting.** Press `Ctrl+Shift+S` on one or more images (or a whole bench) to find **Exact** versions (copies, resizes, conversions, crops, edits), **Close** series (bursts and visual variants), or **Similar** images using stored vectors only. Sort any view by **Distinct First**, **Least Alike**, or **Brightness**.

### Curate & Compare

- **Virtual Benches.** Named lists of pictures for sorting by hand without moving or copying files. Membership follows each image's content fingerprint, so renaming or reorganising files in your file manager never breaks a bench. `Ctrl+B` adds, `Ctrl+Shift+B` repeats the last bench, and `Delete` removes from the bench with Undo (`Shift+Delete` moves to trash). **Undecided** automatically gathers pictures with versions you haven't chosen or dropped yet.
- **Table Mode & Peek.** Press `Alt+T` to open any folder, bench, search, or selection on a zoomable, pannable dark sorting canvas. Lasso cards (`Shift+drag`), stack them into piles (`G`), **Auto-Group** loose cards by visual similarity (`A`, with optional pile-only suggested names), fold/unfold piles (`C`), **Save Pile as Bench** (`Ctrl+B` on a pile head), and place new files from the **Arrived** tray. Benches save their layout automatically; other views keep a session board. Press `Space` on any card for **Peek** — full-resolution inspection at Fit, 100%, 200%, or 400%.
- **Multi-image Compare (2–50 images).** Select images and press `Ctrl+Shift+C` (or `Shift+C` inside Edit to compare versions and staged AI takes). Pairs open **Side by Side**, draggable **Split**, or **Flip** (`Space`); three or more open in a synchronized **3-up / 4-up Grid** (`G` toggles Grid and Side by Side) with locked zoom/pan, **provenance badges** (Original, Version, Staged), and a candidate strip below. Keep winners with `←` / `→` or `1–4` (`Shift+1–4` dismisses a tile, `Ctrl+Z` undoes) without touching files. When narrowed to one winner, act on it directly or press `Esc` to return with survivors selected.

### Edit, Versions & ComfyUI

- **In-place Edit mode, with originals kept.** Press `Ctrl+E` on any picture to edit right beside the filmstrip. Crop with aspect presets — `16:9` (`D`), `Phone` 19.5:9 (`P`, or `Ctrl+Alt+G` straight from Browse/Table), `Free` (`F`), and `More` (`16:10`, `21:9`, `3:2`, `4:3`, `1:1`) — turn orientation (`X`), rotate (`[`/`]`), flip (`H`), and straighten (±15°). **Save** (`Ctrl+S`) updates PNG, JPEG, and WebP in place after safely copying and verifying the untouched original in `~/Pictures/Sharpr Originals/` (other formats save a copy), so crops remain adjustable and **Restore original** always brings back the exact original file.
- **Inspect, pan & adjust.** Zoom with scroll, `0` (Fit), or `1` (100%), and pan freely with `Space+drag`, middle-drag, or the **Pan** toggle — even while cropping or painting a mask. Compare edits inline with **Split**, **Side by Side**, or by holding **`M`** against the original or previous step at shared zoom and pan. Seven live-preview **light, colour, and sharpening** sliders work at the image's own bit depth and can be copied and pasted across pictures with one Undo.
- **Versions & external editors.** The version row under the picture in Edit shows the original, what is in the folder, kept takes, and linked files. Open a copy in Krita, GIMP, or another editor and each save appears as a version automatically. **Link as Version of…** connects an image edited elsewhere to its original without moving either.
- **ComfyUI bridge (opt-in, LAN only).** Run your own [ComfyUI](https://github.com/comfyanonymous/ComfyUI) API-format workflows directly from Edit or on a multi-image selection (including painting a mask with box/brush tools when a workflow needs one). Single-image results stage privately in `~/.cache/sharpr/staged/` without touching your library until you choose **Use this version**, **Keep as version**, or **Save to Folder…**, and can be chained into further presets or compared inline and in full Compare. Batch jobs run through a persistent queue that survives restarts and wait in **Review** (`K` keep, `X` drop, `Ctrl+S` save kept with one Undo).

### Export, Cleanup & Interface

- **16:9 Guide & parallel Batch Export.** Toggle a movable, resizable **16:9 Guide** (`Ctrl+G`) over the viewer, then jump straight into a 16:9 crop (`Ctrl+Shift+G`). Subject-aware placement frames off-centre subjects automatically, and crops of bordered images start on the content. **Export** (`Ctrl+Shift+E`) runs in parallel with optional **Fit Within** downscaling (never upscaling), defaulting to **PNG** (preserving 8/16-bit depth and compatible ICC profiles), with explicit **WebP** (lossless or lossy) and **Original** choices.
- **Real detail, duplicate cleanup & upgrade replacement.**
  - **Real detail:** Estimates how much detail an image actually holds in the background (`Real detail ≈ 1920×1080 · looks upscaled`). Search `4k upscaled` to spot fake 4K images, or sort by Real Detail.
  - **Find Copies…:** Finds exact, resized, or converted copies of the same picture (leaving crops and variants alone), marks the highest resolution to keep, lets you Compare groups, and moves checked extras to the system trash with confirmation and Undo.
  - **Replace Originals:** Right-click a folder or bench of external upscales in the sidebar to match each upgrade against its original, review every pair in Compare (`R` Replace, `S` Skip, `B` Keep Both), and swap them into place on confirmation — carrying over bench membership with trash and Undo.
- **Broad format support & quiet darkroom UI.** Views JPEG, PNG, WebP, JPEG XL, AVIF, HEIC/HEIF, GIF, TIFF, BMP, and ICO. Dark-only neutral canvas with hover-to-expand Info (`Ctrl+I`), extension-safe Rename (`F2`), a monospace **Receipt Line** at the foot of the viewer with live `Undo` (`Ctrl+Z`) and `Open` (`Ctrl+Shift+O`), and a searchable, mode-aware **Keys Sheet** (`Ctrl+?`).

## Guarantees

- **Private and offline.** Sharpr never downloads models and makes no network calls, with one strictly opt-in exception: the ComfyUI bridge, which accepts only `http://` addresses on loopback or your local network (and is unavailable in the network-isolated Flatpak). Visual search runs `llama-server` as a managed local child process bound to loopback only, from model files you install yourself.
- **An original is never lost.** Saving an edit copies and verifies the untouched file in `~/Pictures/Sharpr Originals/` before swapping atomically; nothing there is ever deleted automatically. Every export, copy, or duplicate writes a new, uniquely named file and never overwrites an existing one. Deleting only moves files to the system trash on explicit user action, with Undo.
- **Folders remain the source of truth.** Caches, thumbnails, real-detail estimates, and visual vectors are rebuildable; your images stay ordinary files on disk.

## Requirements

- Linux with GTK 4.20+ and Pango 1.56+ (GNOME 50 or current Fedora). The Flatpak targets the GNOME 50 runtime.
- Rust 1.94+ (`sharpr/rust-toolchain.toml` pins `1.100.1` for native development).
- Optional, for visual search: EmbeddingGemma 2 GGUF files (`Q8_0` model + multimodal projector) and a `llama-server` build (a Vulkan build enables GPU indexing).
- Minimum window size: 1024 × 600.

## Building

### Native

On Fedora, install the build dependencies, then build and run:

```bash
sudo dnf install gtk4-devel pkg-config gcc
cd sharpr
glib-compile-schemas data/
GSETTINGS_SCHEMA_DIR=data cargo run --release
```

### Flatpak

```bash
cd sharpr/packaging
bash sync-flatpak-source.sh          # exports the committed tree at HEAD
flatpak-cargo-generator ../Cargo.lock -o cargo-sources.json
bash build-flatpak.sh                # builds with bounded memory, then installs
flatpak run io.github.hebbihebb.Sharpr
```

Requires the GNOME 50 Platform/SDK and matching `rust-stable` SDK extension. The Flatpak builds its own CPU and Vulkan `llama-server` binaries from pinned source and runs completely offline. Commit before syncing: `sync-flatpak-source.sh` exports `HEAD`.

## Setting Up Visual Search

Sharpr looks for the model in `~/.local/share/sharpr-models/embeddinggemma-2/`. The helper script copies and verifies the files:

```bash
python3 tools/install-visual-search-model.py \
    --models /path/to/gguf-files \
    --runtime /path/to/llama-server-cpu \
    --gpu-runtime /path/to/llama-server-vulkan   # optional
```

- `--models` holds `embeddinggemma-2-Q8_0.gguf` and `mmproj-embeddinggemma-2-Q8_0.gguf`.
- `--runtime` and `--gpu-runtime` hold a `llama-server` binary with its `lib*.so*` libraries (from llama.cpp releases).

Indexing runs automatically in the background at the lowest priority and resumes across restarts (Preferences → Use Graphics Card toggles GPU indexing; Main Menu → Library → Library Overview shows progress). Until the model is installed, search matches filenames and filter chips.

## Keyboard Shortcuts

Press **`Ctrl+?`** anywhere to open the searchable, mode-aware Keys Sheet. Highlights:

| Shortcut | Action |
| --- | --- |
| Start typing, `/`, or `Ctrl+F` | Search & typed filter chips (`4k`, `png`, `16:9`, `upscaled`, `-word`) |
| `Ctrl+L` | Go to a folder or bench by name |
| `Alt+←` / `Alt+→` | Previous / next image |
| `Alt+Shift+←` / `Alt+Shift+→` | Back / forward through places |
| `Scroll` / `Ctrl+0` | Zoom at pointer / fit to viewer |
| `Alt+T` | Open Table Mode (sorting canvas) |
| `Space` (Table / Compare / Edit) | Peek full-res card / Flip Compare / Hold & drag to pan in Edit |
| `Ctrl+Shift+C` | Compare selection (2–50 images); in Edit, copy light & colour |
| `G` / `1–4` / `Shift+1–4` (Compare) | Toggle Grid / Keep tile / Dismiss tile |
| `Ctrl+B` / `Ctrl+Shift+B` | Add to a bench / repeat last bench |
| `Ctrl+Shift+S` | Show Similar |
| `Ctrl+G` / `Ctrl+Shift+G` / `Ctrl+Alt+G` | Toggle 16:9 guide / Edit with 16:9 crop / Edit with Phone crop |
| `Ctrl+E` | Edit picture (shape, light & colour, AI tools, versions) |
| `0` / `1` / `M` / `V` / `Shift+C` (Edit) | Fit / 100% / Hold for reference / Next version / Compare versions |
| `Ctrl+Shift+E` | Batch Export selection (or Save to Folder in Edit) |
| `Ctrl+C` / `Ctrl+Alt+C` | Copy image pixels / Copy files |
| `Ctrl+X` / `Ctrl+V` | Cut files (move within Sharpr) / Paste files |
| `Ctrl+I` | Pin Info readout |
| `Ctrl+Z` / `Ctrl+Shift+O` | Undo active receipt (Browse) or layout (Table) / Open receipt target |
| `F2` | Rename (extension-safe) |
| `Delete` / `Shift+Delete` | Move to trash; on a bench, remove from bench / move to trash |
| `F9` / `F11` / `Esc` | Toggle sidebar / Fullscreen / Back out |

## Where Your Data Lives

| What | Where |
| --- | --- |
| Library index, benches and Table layouts, saved searches, fingerprints | `~/.local/share/sharpr/library-index.sqlite` |
| Visual search index (rebuildable) | `~/.local/share/sharpr/visual-search.sqlite` |
| Visual search model files | `~/.local/share/sharpr-models/` |
| ComfyUI workflow presets (optional) | `~/.config/sharpr/comfy-workflows/` |
| Settings | GSettings, `io.github.hebbihebb.Sharpr` |
| Originals and kept versions of edited pictures | `~/Pictures/Sharpr Originals/` |
| Thumbnails, staged AI previews, and logs | `~/.cache/sharpr/` |

## License

GPL-3.0-or-later.
