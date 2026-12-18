# Sharpr

A fast, offline image library and curation instrument for Linux — for finding, sorting, judging, and preparing wallpaper-grade images from large, messy collections. Built with Rust, GTK4, and SQLite.

![Sharpr browsing a folder: the filmstrip beside the image viewer](./screenshot.webp)

*Browse: the filmstrip and viewer, with the sidebar hidden.*

![Sharpr Table Mode: a folder of images laid out on the sorting canvas](./screenshot-table.webp)

*Table Mode (`Alt+T`): the same folder spread out on the sorting canvas.*

Sharpr is built for collections of thousands of downloaded images, generated artwork, and photos whose filenames are meaningless and whose metadata can't be trusted. You browse real folders, search by describing what an image shows, gather candidates on benches and sort them on a spatial table, edit pictures where they are with the original always kept, and export clean copies — all privately on your own machine.

## What It Does

- **Fast multi-root browsing.** Point Sharpr at one or more library root folders (each colour-coded in the sidebar) and disable any subfolder you want excluded from scans, search, and indexing. Visible thumbnails decode first under a bounded memory window so huge folders stay responsive and scrollbar jumps fill immediately without blank rows. Adjacent images prefetch in parallel through sandboxed `glycin` loaders so stepping through 4K/8K wallpapers feels instant.
- **Quick navigation & file transfers.** Click the breadcrumbs above the viewer, or press `Ctrl+L` to jump to any folder or bench by name. Back and forward return to each place as you left it. Copy, cut, and paste files between folders, or drag them to and from other apps (always as copies).
- **Offline visual search & typed filters.** Start typing anywhere (or press `Ctrl+F`) to search by content — `mountains at dusk`, `woman on a sofa`, `watercolor` — powered locally by EmbeddingGemma 2 through [llama.cpp](https://github.com/ggml-org/llama.cpp). Recognised filter words (`4k`, `below 4k`, `png`, `jxl`, `16:9`, `portrait`, `landscape`, `upscaled`, `bordered`) turn into removable chips, and `-` excludes matches (`tower -water`, `-png`, `-16:9`). **Save…** keeps a search in the sidebar and runs it again when you open it. Search covers the current folder or bench first, with a switch for the whole library, and reports index coverage and match strength honestly.
- **Show Similar.** Press `Ctrl+Shift+S` on any image to find **Exact** versions (copies, resizes, conversions, crops, edits), **Close** series (bursts and visual variants), or **Similar** images across the current view or the whole library using stored vectors only. It also works from several selected images or a whole bench, and **Distinct First**, **Least Alike** and **Brightness** sort a folder by what its images show.
- **Benches.** Named lists of pictures for sorting by hand. The files can be anywhere and never move. Membership follows each image's content fingerprint (`XXH3-128`), so reorganising or renaming files in your file manager doesn't break a bench. `Ctrl+B` adds, `Ctrl+Shift+B` repeats the last bench, `Delete` takes pictures off with Undo. **Undecided** gathers by itself every picture with a version you haven't chosen or dropped yet.
- **Table Mode & Peek.** Press `Alt+T` to open any folder, bench, search, or selection on a zoomable, pannable dark sorting canvas. Lasso cards (`Shift+drag`), stack them into piles (`G`), **Auto-Group** loose cards by visual similarity (`A`, with optional pile-only suggested names), fold/unfold piles (`C`), **Save Pile as Bench** (`Ctrl+B` on a pile head), and place newly arrived files from the **Arrived** tray. A bench keeps its layout automatically; other views keep a session board. Press `Space` on any card for **Peek** — full-resolution inspection at Fit, 100%, 200%, or 400%.
- **ComfyUI bridge (opt-in).** Run your own [ComfyUI](https://github.com/comfyanonymous/ComfyUI) workflows, exported in API format, on one picture in Edit or on a whole selection. Presets that need a mask let you paint it on the picture. Results come back as versions; a batch waits in **Review**, where `K` keeps and `X` drops, and nothing in your folders changes until you save what you kept. The queue carries on after a restart.
- **Pairwise Compare.** Select 2–50 images and press `Ctrl+Shift+C` to compare two at a time in **Side by Side**, draggable **Split**, or **Flip** (`Space`) mode with locked zoom/pan and a candidate thumbnail strip. Keep the winner with `←` / `→` (`Ctrl+Z` undoes) until the best remain selected, without touching any files.
- **Real detail, duplicate cleanup & upgrade replacement.**
  - **Real detail:** In the background, Sharpr estimates how much detail an image actually holds (`Real detail ≈ 1920×1080 · looks upscaled`). Type `4k upscaled` to spot fake 4K images, or sort by Real Detail.
  - **Find Copies…:** Finds exact copies plus resized or converted copies of the same picture (leaving crops and variants alone), marks the highest resolution to keep, lets you Compare groups, and moves checked extras to the system trash with confirmation and Undo.
  - **Replace Originals:** Right-click a folder or bench of external upscales in the sidebar to match each upgrade against its original, review every pair in Compare (`R` Replace, `S` Skip, `B` Keep Both), and swap them into place on confirmation with benches, Wallslæd `Relink`, trash, and Undo.
- **Edit in place, with the original kept.** Press `Ctrl+E` on any picture to crop, turn, flip or straighten it without leaving the filmstrip, and `Ctrl+S` to save. The picture stays in its folder; its untouched original goes to `Pictures/Sharpr Originals`, so a crop can be changed again later and **Restore original** brings back the exact file. PNG, JPEG and WebP save in place; other formats save a copy.
- **Versions.** The row under the picture shows the original and every other take on it: a crop put aside, an upscale, a file you dropped there. Open a copy in Krita or GIMP and each save there becomes a version. **Link as Version of…** connects an image you edited elsewhere to its original, without moving either.
- **Light, colour and sharpening (on trial).** Seven sliders with a live preview, at the file's own bit depth. Copy them from one picture and paste them on others, with one Undo.
- **16:9 Guide & parallel Batch Export.** Toggle a movable, resizable **16:9 Guide** (`Ctrl+G`) over the viewer, then crop to it (`Ctrl+Shift+G`). Both find an off-centre subject, and crops of images with bars or borders start on the content. **Export** (`Ctrl+Shift+E`) runs 4-way in parallel with optional **Fit Within** downscaling (never upscaling). It defaults to **PNG** (preserving 8/16-bit depth and compatible ICC profiles), with explicit **WebP** (lossless or lossy) and **Original** format choices.
- **Broad format support & quiet darkroom UI.** Views JPEG, PNG, WebP, JPEG XL, AVIF, HEIC/HEIF, GIF, TIFF, BMP, and ICO. Dark-only neutral canvas with a hover-to-expand Info readout (`Ctrl+I`), extension-safe Rename (`F2`), a monospace **Receipt Line** at the foot of the viewer with live `Undo` (`Ctrl+Z`) and `Open` (`Ctrl+Shift+O`), and a searchable, mode-aware **Keys Sheet** (`Ctrl+?`).

## Guarantees

- **Private and offline.** Sharpr never downloads models and makes no network calls, with one exception you must turn on yourself: the ComfyUI bridge, which talks only to a server on your own computer or local network. Visual search runs `llama-server` as a managed local child process bound to loopback only, from files you install yourself.
- **An original is never lost.** Saving an edit first keeps the untouched file in `Pictures/Sharpr Originals`, checks it, and only then swaps in the new one; nothing there is ever cleaned up for you. Every export, copy or duplicate creates a new, uniquely named file and never overwrites an existing one. Deleting only moves files to the system trash on explicit action, with Undo.
- **Folders remain the source of truth.** Caches, thumbnails, real-detail estimates, and visual vectors are rebuildable; your files and folders stay ordinary files on disk.

## Requirements

- Linux with GTK 4.20+ and Pango 1.56+ (GNOME 50 or current Fedora). The Flatpak targets the GNOME 50 runtime.
- Rust 1.94+ (`sharpr/rust-toolchain.toml` pins `1.100.1` for native development).
- Optional, for visual search: the EmbeddingGemma 2 GGUF files (`Q8_0` model + multimodal projector) and a `llama-server` build (Vulkan build enables GPU indexing).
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

Requires the GNOME 50 Platform/SDK and matching `rust-stable` SDK extension. The Flatpak builds its own CPU and Vulkan `llama-server` binaries from pinned source and always runs offline. Commit before syncing: `sync-flatpak-source.sh` exports `HEAD`.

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

Indexing starts automatically in the background at the lowest priority and resumes across restarts (Preferences → Use Graphics Card toggles GPU indexing; Main Menu → Library → Library Overview shows progress). Until the model is installed, search matches filenames and filter chips.

## Keyboard Shortcuts

Press **`Ctrl+?`** anywhere to open the searchable, mode-aware Keys Sheet. Highlights:

| Shortcut | Action |
| --- | --- |
| Start typing, or `Ctrl+F` | Search & typed filter chips (`4k`, `png`, `16:9`, `upscaled`, `-word`) |
| `Ctrl+L` | Go to a folder or bench by name |
| `Alt+←` / `Alt+→` | Previous / next image |
| `Alt+Shift+←` / `Alt+Shift+→` | Back / forward through places |
| `Scroll` / `Ctrl+0` | Zoom at pointer / fit to viewer |
| `Alt+T` | Open Table Mode (sorting canvas) |
| `Space` (on Table / Compare) | Peek full-res card / Flip Compare pair |
| `Ctrl+Shift+C` | Compare selection (2–50 images) |
| `Ctrl+B` / `Ctrl+Shift+B` | Add to a bench / to the last bench again |
| `Ctrl+Shift+S` | Show Similar |
| `Ctrl+Shift+O` | Open what the receipt line names |
| `Ctrl+G` / `Ctrl+Shift+G` | Toggle 16:9 guide / Edit with a 16:9 crop |
| `Ctrl+E` | Edit the picture: shape, light and colour, versions |
| `V` (in Edit) | Show the next version |
| `Ctrl+Shift+E` | Batch Export selection |
| `Ctrl+C` / `Ctrl+Alt+C` | Copy the image / copy files |
| `Ctrl+X` / `Ctrl+V` | Cut files (to move within Sharpr) / paste files |
| `Ctrl+I` | Pin Info readout |
| `Ctrl+Z` | Undo active receipt line (Browse) or layout change (Table) |
| `F2` | Rename (extension-safe) |
| `Delete` / `Shift+Delete` | Move to trash; on a bench, take off the bench / move to trash there too |
| `F9` / `F11` / `Esc` | Toggle sidebar / Fullscreen / Back out |

## Where Your Data Lives

| What | Where |
| --- | --- |
| Library index, benches and their Table layouts, saved searches, fingerprints | `~/.local/share/sharpr/library-index.sqlite` |
| Visual search index (rebuildable) | `~/.local/share/sharpr/visual-search.sqlite` |
| Visual search model files | `~/.local/share/sharpr-models/` |
| Settings | GSettings, `io.github.hebbihebb.Sharpr` |
| Originals and versions of edited pictures | `~/Pictures/Sharpr Originals/` |
| Thumbnails and logs | `~/.cache/sharpr/` |

## License

GPL-3.0-or-later.
