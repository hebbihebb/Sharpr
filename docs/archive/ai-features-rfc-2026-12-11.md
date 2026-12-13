# Sharpr Local AI Capabilities & Zero-UI ComfyUI Workbench Bridge — Technical RFC

**Status:** Implemented and accepted December 11, 2026 (D59–D63). Kept as the design record; the shipped behaviour is in `docs/reference/`.
**Target Codebase:** `main` at `34a7c0e` (`sharpr` 0.5.0, GTK4 0.11 / GDK 4.16 / transitional Libadwaita 1.8 → plain GTK4 per D46/D58, GNOME 50 Flatpak)  
**Test Hardware:** `petabyte` (laptop: RTX 4060 Mobile 8 GB + Radeon 780M iGPU) → LAN `192.168.8.104` → `gigabyte` (server: RTX 5060 Ti 16 GB VRAM, ComfyUI 0.18.1, PyTorch 2.11.0+cu130)  
**Saved Prototype Outputs & 4K Evidence:** `gigabyte:/home/hebbi/build/sharpr-ai-eval/`  

---

## Executive Summary

1. **Seamless, 100%-zoom 4K logo & text removal belongs on the external LAN ComfyUI server (`gigabyte`), not inside Sharpr's local binary.** Fast local/single-shot models (**MAT**, **Big-LaMa**) fail the 100%-zoom bar on 4K wallpapers: MAT produces blatant blurry 512 px patches (`hf_texture_ratio = 0.23–0.52`), and Big-LaMa smears high-frequency foliage into muddy static and leaves dark voids across architectural geometry. Conversely, pure **FLUX.1-Fill-dev** (`denoise = 1.0`) achieves razor-sharp 4K texture (`hf_texture_ratio = 0.99`) on foliage and edges, **but systematically hallucinates objects (a floating barge or whale!)** when given a rectangular box mask over smooth water or sky.
2. **The 3-for-3 100%-zoom winner is a two-stage promptless hybrid (`Big-LaMa → FLUX.1-dev + DifferentialDiffusion`) paired with client-side 1:1 native ROI cropping and CIE-Lab Laplacian pyramid compositing.** Running **Big-LaMa** at native 1:1 ROI resolution first erases the logo/text without hallucinations; refining with **non-Fill `FLUX.1-dev Q4_K_S`** (`DifferentialDiffusion`, `denoise = 0.58`, `FluxGuidance = 3.5`, empty prompt `""`) restores razor-sharp 4K foliage, laser-straight architectural edges, and photographic micro-grain with **zero object hallucination even on lazy rectangular box masks**. Compositing client-side via CIE-Lab boundary color matching + 4-level Laplacian pyramid blending eliminates VAE luminance rectangles on dark gradients and mathematically guarantees **`untouched_max_diff = 0`** across 99% of the 4K image. Because `comfyui-inpaint-nodes` natively loads `big-lama.pt` via `spandrel`, the entire GPU stage runs as **one self-contained ComfyUI API workflow JSON** (`~13.9 GB` peak VRAM, `~56–68 s` warm on RTX 5060 Ti).
3. **The Zero-UI ComfyUI Workbench Bridge requires zero new Rust crates, zero node/slider UI, and zero weakening of Sharpr's Flatpak sandbox.** Using `std::net::TcpStream` + a minimal ~180-LOC RFC 6455 WebSocket client (mirroring `src/visual_search/runtime.rs`), Sharpr dispatches user-exported API-format JSON presets from `~/.config/sharpr/comfy-workflows/` to an opt-in LAN URL (via new GSettings keys—deliberately ignoring the legacy `comfyui-enabled=true` key), tracks progress solely in the existing **Receipt Line** (`ui/receipt.rs`), and publishes outputs atomically via `export::Pending` into `<Workbench>/<subfolder>/`. Sharpr's existing live watcher (`root_watch.rs` + `workbench/reconcile.rs`), **Arrived** tray, **Compare**, and **Send Home** handle review and replacement automatically. Verified live over LAN (`petabyte → 192.168.8.104:8188`) with the user's **SeedVR2 7B Sharp Auto-4K** workflow: **37.51 s total** (`0.28 s` upload, `36.20 s` upscale, `1.01 s` download for a `3840×2160` 12.6 MB PNG).
4. **Five net-new local curation features require zero new models and zero `llama-server` invocations.** Auditing the source confirmed that semantic negative search (`-word` / `--word`), Show Similar (single-image Exact/Close/Similar), Find Copies, Real Detail (`upscaled`), and Table Auto-Group + pile labels are already shipped. The top 5 genuinely net-new features reuse stored 768-d EmbeddingGemma 2 vectors (`Searcher::vectors()`) or a single sub-millisecond pass over cached 160 px thumbnails: **(1) Distinct First diversity sort**, **(2) Find More Like These (multi-image / bucket / pile similarity)**, **(3) Subject-aware 16:9 placement for Guide & Crop**, **(4) Bars & borders (`bordered` chip + Crop to Content)**, and **(5) Brightness sort (OKLab L for day/night Wallslæd sets)**.

---

## 1. Grounding in Current Sharpr Architecture & Hard Constraints

Verified directly from `sharpr/src/`, `sharpr/Cargo.toml`, `sharpr/data/io.github.hebbihebb.Sharpr.gschema.xml`, and `sharpr/packaging/io.github.hebbihebb.Sharpr.yml` at commit `34a7c0e`:

### 1.1 `llama-server` & EmbeddingGemma 2 Stack (`sharpr/src/visual_search/`)
- **Model & runtime layout (`files.rs:9–100`):** Models live outside `~/.local/share/sharpr/` in `~/.local/share/sharpr-models/embeddinggemma-2/` (`embeddinggemma-2-Q8_0.gguf` + `mmproj-embeddinggemma-2-Q8_0.gguf`, verified by `GGUF` magic). CPU runtime precedence: `SHARPR_LLAMA_SERVER` → `/app/libexec/sharpr-llama/llama-server` → `runtime/llama-server`. GPU (Vulkan) runtime precedence: `SHARPR_LLAMA_SERVER_GPU` → `/app/libexec/sharpr-llama-gpu/llama-server` → `runtime-gpu/llama-server`.
- **Managed loopback isolation (`runtime.rs:18–450`):** Spawned with `--offline --embeddings --host 127.0.0.1 --port <ephemeral> --api-key <48-hex-urandom>`, `PR_SET_PDEATHSIG(SIGKILL)`, stripped `LLAMA_*`/`HF_*`/`MTMD_*`/`MODEL_ENDPOINT` env vars, and `Drop`-guaranteed reap. **Crucial architectural fact:** `llama-server` runs `--embeddings` only—it is **not** a generative VLM and cannot localize watermarks or caption images.
- **Process split & timeouts (`index.rs:103`, `search.rs:27,207`):** Indexing (`Mode::Images`, `--mmproj`) probes GPUs with `--list-devices --offline`, picks the first GPU with ≥2,048 MiB free (falling back to 2-thread CPU), and drops when the pass ends. Querying (`Mode::Queries`, text-only 4-thread CPU) starts lazily on search warm-up and shuts down after 300 s idle. `Searcher::vectors()` (`search.rs:399`) reads stored vectors **without starting `llama-server`**.
- **Zero-dependency HTTP client (`runtime.rs:389–470`):** Synchronous HTTP/1.1 over raw `std::net::TcpStream` + `serde_json`. `Cargo.toml` has **no Tokio, no `reqwest`, no `ureq`, no `tungstenite`, and no TLS crates**.
- **Vector store (`store.rs:55–160`):** `$XDG_DATA_HOME/sharpr/visual-search.sqlite` (`user_version = 1`, WAL):
  - `vectors(fingerprint, model, vector BLOB[3072 = 768×f32 LE], indexed_at)` PK `(fingerprint, model)`
  - `failures(fingerprint, model, error, failed_at)`
  - `model_files(path, size, mtime_ns, hash)` (XXH3-128)
  - `generic_vectors(model, vector)` (cached mean of 10 generic prompts for match-strength debiasing)
  - `model_key`: `embeddinggemma-2:<16-hex-model>:<16-hex-mmproj>:p1` (CPU and Vulkan identical).

### 1.2 Workbenches, `library-index.sqlite` v3 & Live Arrival Pipeline
- **Schema v3 (`library_index/schema.rs`, `library_index/workbench.rs`):** Additive migration behind `VACUUM INTO` verified backup. Holds `folders`, `images`, `collections`, `bucket_members`, `file_fingerprints`, `image_detail(fingerprint, version, status, width, height, detail_width, detail_height, measured_at)`, `workbench_kept_pairs`, and v3 tables `workbenches` (`UNIQUE(dev, ino, birth)`), `workbench_origins`, `workbench_links`, `workbench_pending_moves`, `workbench_boards`, `workbench_piles`, `workbench_layouts`.
- **End-to-end Workbench flow:**
  1. **Send to Work (`workbench/moves.rs:46`):** Serial `file-jobs` worker writes a durable `workbench_pending_moves` receipt, moves the original exclusively via directory-FD `renameat2(RENAME_NOREPLACE)` into `~/Pictures/Work/<name>/originals/`, updates buckets/origin in SQLite, and offers a 12 s **Receipt Line** Undo (`ui/receipt.rs:244`).
  2. **Atomic output publication (`export/mod.rs:260–360`):** `export::Pending` creates an exclusive hidden partial `.<stem>.partial-<pid>.<ext>`, calls `sync_all`, and publishes via `renameat2(RENAME_NOREPLACE)` (hard-link + unlink fallback) with collision suffixes.
  3. **Live disk watch & Arrived tray (`ui/window/root_watch.rs:28,84,348–540`, `workbench/reconcile.rs:46,165`):** `gio::FileMonitor(WATCH_MOVES)` watches the open Workbench and every subfolder. Hidden `.` files and `.tmp`/`.part`/`.crdownload` suffixes are ignored. When `Pending::publish` atomically renames a completed PNG into `<Workbench>/<subfolder>/`, `root_watch` debounces (`400 ms` quiet, `1 s` cap), `Tracker::observe` verifies two identical `(dev, ino, size, mtime_ns)` stamps `300 ms` apart, inserts the row into the filmstrip without reloading, and calls `workbench_arrived_paths` → Table Mode's top-right **Arrived** tray (`Place All` / `Place as Pile`, `ui/table_page.rs:754`).
  4. **Review & finish:** Pairwise **Compare** (`Ctrl+Shift+C`) returns to the exact Table camera. **Send Home** (`workbench/send_home.rs:243–831`) moves the winner to its origin folder (optionally taking the original's stem while archiving the original into `originals/` and retiring any earlier winner into `retired-winners/`), transfers buckets, calls Wallslæd `Relink` over local session D-Bus, and offers 12 s Receipt Line Undo. **Replace Originals** (`upgrade.rs`) remains on ordinary Folder/Bucket sidebar rows (10 s Receipt Line Undo, trashing replaced originals).

### 1.3 Packaging, Sandbox, UI & Legacy-Settings Constraints
- **Flatpak sandbox (`packaging/io.github.hebbihebb.Sharpr.yml:8`):** `org.gnome.Platform//50`. Exact `finish-args`: `--share=ipc`, `--socket=fallback-x11`, `--socket=wayland`, `--device=dri`, `--filesystem=home`, `--talk-name=org.freedesktop.portal.FileChooser`, `--talk-name=org.freedesktop.FileManager1`, `--talk-name=io.github.hebbihebb.Wallslaed`. **`--share=network` is intentionally omitted.** Adding it unconditionally would weaken Sharpr's offline-by-default guarantee for all Flatpak users.
- **Legacy GSettings hazard (`data/io.github.hebbihebb.Sharpr.gschema.xml:177`):** Dead keys `comfyui-enabled` (default **`true`**!), `comfyui-url="http://127.0.0.1:8188"`, and `comfyui-workflow="esrgan"` still exist in XML with zero Rust consumers. **The bridge MUST NOT reuse `comfyui-enabled`**, or existing installs would silently opt in on upgrade.
- **Quiet darkroom standard (`docs/reference/design.md`, D46/D58):** Dark-only, 4 px corners, JetBrains Mono, 42 px top bar per column, no floating docks over images, no processing queues or job history (`product.md` Non-Goals). Modes (`CROP`, `COMPARE`, `TABLE`) swap controls into `ModeHeader` (`ui/window/mode_header.rs:49`) with a 1 px accent hairline and use GPU-composited `GuideLayer` (`ui/guide_layer.rs:10`) + `CropView` (`ui/crop_view.rs:19`) for exact screen↔image-pixel coordinate mapping.

---

## 2. Pass/Fail Quality Bar for Logo & Text Removal

Before testing any model, we locked a strict **binary pass/fail bar** evaluated at **100% native pixel zoom (`1:1`) on `3840×2160` wallpapers**:

| Criterion | Pass Requirement | Automatic Fail |
| --- | --- | --- |
| **Texture & grain sharpness** | Reconstructed region matches surrounding high-frequency texture, foliage/edge sharpness, and photographic film grain (`hf_texture_ratio` within `~0.80–1.15` + clean visual inspection at 100%). | Any blur, watercolor smudge, soft patch, or 512 px upscaled blockiness. |
| **Zero seams / color halos** | Invisible transition across smooth dark gradients, water, sky, and busy textures; zero VAE luminance box or color cast. | Any visible rectangular boundary, brightness step, or ghost trace of removed glyphs. |
| **Zero hallucinations** | Erased region continues surrounding background naturally—even with a quick rectangular box mask and **no text prompt**. | Invented objects (boats, railings, ledges, stray text) inside the mask. |
| **Non-destructive pixel lock** | Pixels outside the narrow dilated feather boundary are **bit-for-bit identical** (`untouched_max_diff == 0`), originals never modified, output is a new atomic file. | Full-image VAE round-trip re-encoding or degradation outside the mask. |
| **Minimal darkroom UX** | Works with a fast box/brush mask overlay (matching `CropView` / 16:9 Guide restraint) and zero prompt/slider panels. | Requires per-image text prompting, CFG/denoise sliders, or ComfyUI node editing. |

---

## 3. Logo & Text Removal Comparison Table

All models were benchmarked empirically on `gigabyte` (RTX 5060 Ti 16 GB; ComfyUI 0.18.1; models stored on `/mnt/Sparta` HDD except `big-lama.pt` on NVMe) across the same three brutal `3840×2160` wallpaper test cases (`case1` busy autumn foliage text, `case2` semi-transparent corner watermark over smooth dark-teal water gradient, `case3` solid opaque badge crossing razor-sharp Amsterdam canal bridge/bicycle railing edge). Every pipeline used a **1:1 native-pixel ROI crop (`1024×1024`–`1280×1024`, zero downscale)** and strict untouched-pixel compositing (`untouched_max_diff = 0`).

| Pipeline / Model | Execution Target | Masking Mode Tested | Observed 100%-Zoom Quality (4K) | Peak VRAM | Model Disk Size | Per-Image Latency (Warm / Cold) | Integration & Flatpak Complexity | Verdict |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| **Tier 1a: Big-LaMa** (`big-lama.pt`, TorchScript / ONNX-capable) | Local GPU or CPU (or ComfyUI `spandrel`) | Box mask (`1:1` ROI) | **Case 1:** Muddy mottled foliage carpet (`hf=0.877`, visually smeared). **Case 2:** Clean dark gradient (`PSNR=29.36`), smudges left water ripples. **Case 3:** Preserves bridge line, leaves dark smudgy pier void (`hf=0.758`). | `2.25 GB` GPU (or ~1.2 GB CPU RAM) | `197 MB` | **GPU:** `0.56–0.92 s` (`1.2 s` cold) · **CPU:** `4.03 s` (1280×1024) | High if bundled in Sharpr (needs ONNX Runtime / libtorch + 197 MB model install); trivial inside ComfyUI (`comfyui-inpaint-nodes`). | **FAIL standalone** (excellent Stage-1 prefill!) |
| **Tier 1b: MAT** (`MAT_Places512_G_fp16`) | External ComfyUI (`INPAINT_InpaintWithModel`) | Box mask (`1:1` ROI → internally 512 px) | **Hard fail on textured 4K:** Blatant blurry low-res rectangle on Case 1 (`hf=0.228`) and Case 3 (`hf=0.339`). Smooth Case 2 acceptable except smudged ripples (`hf=0.518`). | `2.34 GB` | `120 MB` | `0.32–0.36 s` warm (`2.06 s` cold) | Already installed on Gigabyte ComfyUI. | **FAIL** (512 px bottleneck) |
| **Tier 2: SDXL (`juggernautXL_ragnarokBy`) + Fooocus Inpaint + `DifferentialDiffusion`** | External ComfyUI (or local 12–16 GB GPU) | Box mask (`1:1` ROI, prompted, `28 steps`) | **Case 1:** Hallucinated bright yellow sunlit moss ledge (`hf=0.653`). **Case 2:** Visible brighter-teal VAE luminance rectangle on smooth dark water! **Case 3:** Sharp bridge & bikes, slight vertical tone shift at left seam (`hf=0.802`). | `13.16 GB` | `8.0 GB` (`6.7G` ckpt + `1.3G` patch) | `11.9–12.7 s` warm (`82.3 s` cold from HDD) | Exceeds laptop 8 GB VRAM without heavy offloading; cannot ship inside Flatpak. | **FAIL** (VAE luminance box + hallucinations) |
| **Tier 3 (Iter 1–2A): Pure `FLUX.1-Fill-dev Q4_K_S` + `DifferentialDiffusion`** (`denoise=1.0`, `guidance=25–30`) | External ComfyUI (Gigabyte 16 GB) | Box mask (`1:1` ROI, prompted & empty prompt) | **Case 1 & 3:** Stunning 100%-zoom 4K foliage & bridge (`hf=0.855` / **`0.999`**!). **Case 2:** **Catastrophic object hallucination**—invented a floating white barge (`guidance=30`) / ship (`guidance=25`, empty prompt) inside the water box (`hf=4.88–6.18`, `PSNR=11.6 dB`). | `13.68–13.93 GB` | `11.55 GB` (`6.4G` GGUF + `4.6G` T5 + `0.24G` CLIP + `0.32G` VAE) | `56.4–67.9 s` warm (`167.7 s` cold from HDD) | Impossible locally on 8 GB laptop (`petabyte`); zero Flatpak cost via LAN ComfyUI bridge. | **FAIL on box masks** (object-fill bias on smooth backgrounds) |
| **Tier 4a (Iter 2C/3B): `MAT` → `FLUX.1-Fill-dev Q4_K_S`** (fixed clean-pixel conditioning, `guidance=10`, `denoise=0.80`) | External ComfyUI (single API JSON) | **Tight glyph mask** (Cases 1–2) + Box (Case 3) | **Case 1 & 3:** Razor-sharp, zero blur, zero seam (`hf=0.813` / `0.958`, Case 1 `seam_grad_diff` dropped `63.5 → 11.0`). **Case 2:** `PSNR=33.85 dB`, `SSIM=0.9647`, `seam=0.45`, **no barge**, but eagle-eyed 100% zoom still shows a ~2% faint ghost of the tight emblem shape. | `13.72 GB` | `11.67 GB` | `56.8–68.4 s` warm | Zero-UI single ComfyUI API JSON, **but fragile if user draws a loose box over smooth water** (re-triggers whale hallucination in `iter2b`). | **CONDITIONAL PASS** (tight masks only) |
| **Tier 4b (Iter 3C): `MAT` → `FLUX.1-dev Q4_K_S` + `DifferentialDiffusion`** (`denoise=0.62`, `guidance=3.5`, empty prompt) | External ComfyUI (single API JSON) | **Box mask** (`1:1` ROI) | **Case 2:** Indistinguishable (`PSNR=28.52`, `SSIM=0.9308`, `hf=0.984`, zero hallucination, zero box!). **Case 3:** Razor-sharp bridge & canal (`hf=0.931`). **Case 1:** **Fail**—MAT's blurry 512 px brown bar fooled FLUX.1-dev into synthesizing a **wooden park fence railing** (`hf=0.580`). | `13.89 GB` | `11.67 GB` | `56.2–68.2 s` warm | Already runnable on Gigabyte with zero downloads, but MAT's 512 px blur sabotages busy foliage. | **FAIL on Case 1** (MAT prefill too blurry) |
| **Tier 4c (Iter 3A — RECOMMENDED): `Big-LaMa` (native 1:1) → `FLUX.1-dev Q4_K_S` + `DifferentialDiffusion`** (`denoise=0.58`, `guidance=3.5`, empty prompt) + **CIE-Lab Laplacian Blend** | **External ComfyUI (single API JSON)** + **Client-side ROI crop & Lab stitch in Sharpr** | **Lazy Box mask** (`1:1` ROI, **zero prompt**) | **3-FOR-3 PASS AT 100% ZOOM:** **Case 1:** Preserves original mossy boulder edge + crisp autumn twigs/leaves/grain (`hf=0.860`, zero fence!). **Case 2:** Seamless dark-teal gradient + natural ripples + matching grain (`PSNR=27.90`, `SSIM=0.9246`, `hf=1.115`, zero whale/halo/ghost!). **Case 3:** Laser-straight concrete bridge, crisp bicycle spokes/railings, clean canal reflections (`hf=0.972`, zero seam!). | `13.89 GB` | `11.75 GB` (only +`197 MB` `big-lama.pt` added to existing Gigabyte stack) | **`56.6–68.5 s` warm** (`~120 s` cold from HDD; faster if models on NVMe) | **Zero ML runtime in Sharpr**, zero Flatpak bloat, works with **one universal Zero-UI preset** and lazy box masks. | **PASS (WINNER)** |

**Candid hardware verdict:** True "indistinguishable at 100% zoom" logo/text removal on 4K wallpapers **is not achievable with lightweight local ONNX models** (`Big-LaMa` / `MAT`) and **cannot comfortably run on `petabyte`'s 8 GB RTX 4060 Laptop GPU** (`FLUX.1-dev Q4_K_S` + `T5-XXL fp8` + `ae.safetensors` requires `13.9 GB` peak VRAM, leaving `petabyte` severely CPU-offload-bound at multi-minute latency while starving Sharpr's GTK4/Vulkan responsiveness). It **definitively belongs on Gigabyte's RTX 5060 Ti 16 GB ComfyUI server** via Sharpr's Zero-UI Workbench Bridge.

---

## 4. Prototype Evidence & Iteration Log (Saved on Gigabyte)

All test inputs, full-resolution `3840×2160` PNG outputs (`untouched_max_diff = 0`), and `1:1` 100%-zoom 4-panel diagnostic strips (`Ground Truth | Watermarked Input | Output | 4× Amplified Diff`) are saved on **`gigabyte`** for direct inspection:

- **Base directory:** `gigabyte:/home/hebbi/build/sharpr-ai-eval/`
- **Inputs & ground truth (3840×2160 PNGs + masks):**
  - Case 1 (busy autumn foliage text, `BabcockSP-UHD.jpg`): `inputs/case1_gt.png`, `inputs/case1_input.png`, `inputs/case1_mask_box.png`, `inputs/case1_mask_glyph.png`
  - Case 2 (semi-transparent frosted watermark over dark aurora water gradient, `AuroraIsland-UHD.jpg`): `inputs/case2_gt.png`, `inputs/case2_input.png`, `inputs/case2_mask_box.png`, `inputs/case2_mask_glyph.png`
  - Case 3 (solid opaque badge crossing sharp Amsterdam canal bridge & bicycle railing, `ArmbrugBridge-UHD.jpg`): `inputs/case3_gt.png`, `inputs/case3_input.png`, `inputs/case3_mask_box.png`
- **Winning 4K full-res outputs (`iter3a_biglama_fluxdev_box`, lazy box masks, zero prompt):**
  - `outputs/iter3a_biglama_fluxdev_box_case1.png` · 100% strip: `crops/iter3a_biglama_fluxdev_box_case1_100pct.png`
  - `outputs/iter3a_biglama_fluxdev_box_case2.png` · 100% strip: `crops/iter3a_biglama_fluxdev_box_case2_100pct.png`
  - `outputs/iter3a_biglama_fluxdev_box_case3.png` · 100% strip: `crops/iter3a_biglama_fluxdev_box_case3_100pct.png`
- **Ready-to-drop-in ComfyUI API workflow JSONs:**
  - `workflows/logo_removal_biglama_fluxdev.api.json` (recommended universal Zero-UI removal workflow; drop `big-lama.pt` into `ComfyUI/models/inpaint/`)
  - `workflows/seedvr2_auto_4k.api.json` + `workflows/seedvr2_auto_4k.preset.json` (verified live over LAN!)
- **Raw metrics JSON:** `round1_results.json`, `round2_results.json`, `round3_results.json`.

### What Failed Across Iterations (and Why Each Fix Mattered)
1. **Round 1 — `tier1b_mat` & `tier1a_biglama`:** Confirmed MAT's internal 512 px resize creates an unmistakable blurry rectangle on 4K foliage/architecture (`outputs/tier1b_mat_case{1,3}.png`), while Big-LaMa smears dense leaves into noisy static and collapses bridge undersides (`outputs/tier1a_biglama_case{1,3}.png`).
2. **Round 1 — `tier2_sdxl_fooocus`:** Even with `INPAINT_ColorMatch` (`0.65`) and Gaussian feathering, SDXL's VAE shifted dark teal water luminance enough to leave a **visible bright rectangular box** on `outputs/tier2_sdxl_fooocus_case2.png` and invented a sunlit moss ledge on `case1`.
3. **Round 1 & Iter 2A/2B — `FLUX.1-Fill-dev` on Box Masks:** `FLUX.1-Fill-dev` receives the binary mask shape directly in its 384-channel concatenated input. Feeding a wide horizontal rectangular mask over water caused FLUX.1-Fill to treat the box as an object silhouette, hallucinating a **floating white barge** (`tier3_fluxfill_v1_case2.png`), a **ship** even with an empty prompt (`iter2a_flux_empty_box_case2.png`), and a **white whale** even with MAT prefill (`iter2b_hybrid_mat_flux_box_case2.png`).
4. **Iter 2C & 3B — Tight Glyph Mask Conditioning:** Switching Cases 1–2 to tight glyph masks eliminated the whale (`PSNR 11.6 → 34.0 dB`), and fixing `InpaintModelConditioning` to read MAT-cleaned pixels instead of raw watermarked pixels prevented edge bleed—but a ~2% faint trace remained on dark water at 100% zoom, and requiring pixel-tight glyph masks hurts Sharpr's minimal UX.
5. **Iter 3C (`MAT → FLUX.1-dev`) vs. Iter 3A (`Big-LaMa → FLUX.1-dev`, WINNER):** Replacing `FLUX.1-Fill` with **non-Fill `FLUX.1-dev Q4_K_S` + `DifferentialDiffusion` (`denoise=0.58`, `FluxGuidance=3.5`, empty prompt `""`)** eliminated the mask-silhouette object-insertion bias completely—even on lazy rectangular boxes! However, `MAT` prefill (`iter3c`) was still so blurry at 512 px on dense foliage that FLUX.1-dev interpreted its smooth brown band as a **wooden railing** (`iter3c_mat_fluxdev_box_case1.png`). Upgrading Stage 1 to **native-resolution `Big-LaMa`** (`iter3a`) preserved foliage texture & boulder geometry so cleanly that `FLUX.1-dev` synthesized sharp 4K leaves, spotless aurora water, and laser-straight bridge stonework across all three cases—and **CIE-Lab boundary color matching + 4-level Laplacian pyramid blending** killed the VAE luminance halo completely (`seam_grad_diff` smooth, `untouched_max_diff = 0`).

---

## 5. Recommended Logo & Text Removal Architecture

```mermaid
flowchart LR
    A["4K/8K Original (Read-Only)"] --> B["Sharpr Mask Mode (Box / Brush on GuideLayer)"]
    B --> C["Client-Side 1:1 Native ROI Crop (pad 256 px, mult 64, cap 1280 px)"]
    C -->|"LAN POST /upload/image (~1.5 MB PNG + ~30 KB Mask)"| D["Gigabyte ComfyUI API (Zero-UI Preset)"]
    D --> E["Stage 1: Big-LaMa Native Structural Erase"]
    E --> F["Stage 2: FLUX.1-dev Q4_K_S + DifferentialDiffusion (denoise 0.58, empty prompt)"]
    F -->|"LAN GET /view (~1.5 MB Cleaned ROI)"| G["Sharpr Client-Side CIE-Lab Match + 4-Level Laplacian Blend"]
    A --> G
    G -->|"export::Pending atomic RENAME_NOREPLACE"| H["Work/<name>/cleaned/<stem>-cleaned.png"]
    H --> I["root_watch + reconcile -> Arrived Tray / Compare / Send Home"]
```

### 5.1 Detection & Masking Strategy (Minimal Darkroom UX)
- **Primary path (Phase 1 — Ship First): Fast Box / Brush Mask Mode inside Sharpr.**
  - Matches `CropView` / `GuideLayer` (`ui/crop_mode.rs`, `ui/guide_layer.rs`) in restraint: replaces only the viewer's top bar with `CLEAN`, a two-item `Box | Brush` toggle (plus `[` / `]` brush radius and `Z` undo stroke), `Cancel Esc`, and `Run Enter`.
  - **Because `Big-LaMa → FLUX.1-dev` passes 100% zoom even on a loose rectangular box mask**, 90% of corner watermarks/logos take **one drag-box + `Enter`** (< 2 seconds of user effort!). Brush strokes cover diagonal or awkward shapes.
  - Mask renders as a subtle translucent red/accent tint on `GuideLayer` in full-resolution image pixel coordinates (same `CropView::placement` projection and scroll-zoom-at-pointer as Crop Copy).
- **Optional Phase 2 (Server-Side Auto-Detect Preset — Zero Local Runtime in Sharpr):**
  - Rather than bloating Sharpr's Flatpak with ONNX Runtime / PaddleOCR DBNet (~150 MB+ runtime) or Florence-2 (~1 GB VRAM), users who want one-click automatic text/watermark detection can author a ComfyUI preset with a **Florence-2** (`<CAPTION_TO_PHRASE_GROUNDING>` `"watermark, logo, text"`) or **PaddleOCR/YOLO** mask-generator node upstream of `Big-LaMa → FLUX.1-dev` (`requires_mask = false`). Sharpr's Zero-UI Bridge runs it identically with zero client code changes!

### 5.2 Why Client-Side 1:1 ROI Crop & Laplacian Stitch Beats Server-Side CropAndStitch
When a preset's sidecar sets `"mode": "roi_inpaint"`, Sharpr handles cropping and compositing locally in pure Rust (`image` + ~180 LOC Gaussian/Laplacian pyramid + CIE-Lab ring match):
1. **Zero-Rescale 1:1 Native Sharpness:** Extracts the smallest multiple-of-64 box containing `mask_bbox + 256 px` context padding, minimum `1024×1024`, capped at `1280×1280`. Masks ≤ `768 px` wide/tall run at **exact 1:1 native 4K pixel density** with zero downscale/upscale softening.
2. **10× Smaller LAN Payloads:** Uploads ~1.5 MB PNG + ~30 KB mask instead of ~20 MB 4K/8K lossless PNGs.
3. **Guaranteed `untouched_max_diff == 0` & Color Metadata Preservation:** Pixels strictly outside `dilate(mask, 3 × feather)` are copied verbatim from the original decoded buffer, and Sharpr's existing `export/output_format.rs` PNG writer preserves original PNG ICC/cICP/sRGB/gamma chunks (D47).
4. **Zero Extra ComfyUI Custom Node Dependencies:** Works with any vanilla `LoadImage` + `LoadImageMask` → `SaveImage` inpainting workflow—no `ComfyUI-Inpaint-CropAndStitch` or `ComfyUI_LayerStyle` required.

### 5.3 Hard Limitations (Stated Candidly Upfront)
- **Latency & HDD Cold Start:** Warm runs take **`56–68 s`** on RTX 5060 Ti 16 GB (`1024×1024`–`1280×1024`). Cold-loading 11.6 GB of FLUX + T5 weights from `/mnt/Sparta` (HDD) adds ~55–90 s on the first image of a session (moving the FLUX + T5 weights to Gigabyte's NVMe `/`—which has 952 GB free—cuts cold load to ~6–8 s).
- **Large Logos (> 800 px wide):** If a watermark spans > 800 px, the `1280 px` ROI cap forces slight downscaling (e.g., 1.25×–1.5×), which can slightly soften reconstructed grain relative to native 4K; splitting into two sequential passes or bumping `max_roi` to `1536` on 16+ GB GPUs mitigates this.
- **Full-Image Diagonal Repeating Stock Watermarks:** Covering > 40% of a 4K frame violates localized ROI assumptions and requires multiple passes or a dedicated full-frame server workflow (`mode = "full_image"`).
- **Requires LAN ComfyUI Server:** Not available offline away from the home LAN unless the user runs ComfyUI locally on a ≥16 GB GPU.

---

## 6. Zero-UI ComfyUI Workbench Bridge Specification

### 6.1 Philosophy & UI Restraint
Past ComfyUI integrations failed because they mirrored ComfyUI's graph/parameter sprawl inside Sharpr. This bridge enforces **strict zero-parameter separation**:
- **Author & tune in ComfyUI's browser UI.** Export via **Workflow → Export (API) (JSON)** into `~/.config/sharpr/comfy-workflows/`.
- **Sharpr renders ZERO node graphs, sliders, prompts, seeds, or model pickers.**
- **Only UI surfaces touched:**
  1. **Preferences (one compact opt-in section):** Toggle `Enable LAN ComfyUI Bridge` (default `false`), `Server URL` entry (default `""`, e.g., `http://192.168.8.104:8188`), `Test Connection` button (calls `GET /system_stats` and reports GPU + ComfyUI version), and `Open Presets Folder` button.
  2. **Context Menu (`Work` section, hidden when bridge disabled or no presets found):** `Run ComfyUI Preset ▸` listing valid presets by name (e.g., `SeedVR2 Auto-4K`, `Clean Logo / Text…`). Presets with `requires_mask = true` open Sharpr's **Mask Mode** first; others dispatch immediately.
  3. **Receipt Line (`ui/receipt.rs`):** Shows transient progress (`ComfyUI · SeedVR2 Auto-4K · 45% · Cancel`) and completion (`Saved to Work/Vestrahorn/upscaled · Open Ctrl+⇧O`). **No processing queue drawer and no job history** (respecting `product.md` Non-Goals).

### 6.2 Config Folder & 3-Tier Node Patching Convention
Folder: `~/.config/sharpr/comfy-workflows/` (watched lazily or rescanned on menu open; < 1 ms). Each `*.json` (excluding `*.preset.json`) is a preset.

1. **API-Format Guard:** Reject immediately if top-level JSON contains `"nodes"` and `"links"` (UI format), telling the user: *"Export via ComfyUI → Workflow → Export (API) (JSON)."*
2. **Optional Sidecar (`<name>.preset.json`):** Zero-required; only needed for custom overrides:
   ```json
   {
     "label": "Logo & Text Removal (FLUX)",
     "output_subfolder": "cleaned",
     "mode": "roi_inpaint",
     "roi_pad": 256,
     "roi_max_side": 1280,
     "feather_px": 14,
     "randomize_seeds": true
   }
   ```
   Defaults if omitted: `label` = prettified filename stem, `output_subfolder` = sanitized filename stem, `mode` = `"full_image"`, `randomize_seeds` = `false`.
3. **Deterministic 3-Tier Node Resolution (works on messy user-exported & subgraph-expanded API JSONs):**
   - **Tier 1 (Explicit Sidecar IDs):** `image_node`, `mask_node`, `output_node`, `seed_nodes` in `<name>.preset.json`.
   - **Tier 2 (ComfyUI `_meta.title` Markers — zero sidecar needed!):** ComfyUI's `Export (API)` always writes `"_meta": {"title": "..."}`. Naming nodes inside ComfyUI before export binds them unambiguously even if node IDs shift (`"24"` or subgraph `"47:24"`):
     - `SHARPR_INPUT` (or `SHARPR_IMAGE`) → patches `inputs.image` with uploaded source filename.
     - `SHARPR_MASK` → patches `inputs.image` with uploaded mask PNG (marks `requires_mask = true`).
     - `SHARPR_OUTPUT` → selects the authoritative `SaveImage` / `SaveImageWebsocket` node (ignoring `PreviewImage` / `PreviewAny` debug nodes like nodes `56`/`57` in the user's `Seedvr2-factor-4K.json`).
     - `SHARPR_SEED` → patches `inputs.seed` or `inputs.noise_seed` with fresh random `u64` (capped to `2^53 - 1` for JS/ComfyUI compatibility).
   - **Tier 3 (Unambiguous Auto-Detect Fallback):** If no marker titles exist, bind the sole `LoadImage`, sole `LoadImageMask` (optional), and sole `SaveImage`/`SaveImageWebsocket`. If any role has 0 or ≥2 candidates, **fail fast before uploading** and name the ambiguous node IDs.

### 6.3 Wire Protocol, Zero-Crate Transport & Workbench Handoff
Runs on a single background `std::thread` communicating with GTK over `async_channel` (no Tokio, **zero new crates in `Cargo.toml`**):
1. **LAN-Only Guard:** Parse URL; accept only `http://` targeting loopback (`127.0.0.1`/`::1`/`localhost`), RFC 1918/4193 private LAN IPs (`10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`, `fc00::/7`), or `.local` mDNS hostnames. Physically refuses public internet / HTTPS cloud endpoints.
2. **Upload (`POST /upload/image`):** Multipart upload of source (or native 1:1 ROI PNG + mask PNG) with `overwrite=true` and unique `sharpr_<rand>_<name>.png` prefix to avoid colliding with other ComfyUI jobs.
3. **Connect WebSocket FIRST (`GET /ws?clientId=<uuid>`):** Pure `std::net::TcpStream` minimal RFC 6455 client (~180 LOC: handshake, text/binary/ping/pong/close frames). Connecting before `POST /prompt` eliminates missed completion events on sub-second nodes.
4. **Queue (`POST /prompt`):** Send patched prompt JSON + `client_id`. Fail immediately if `node_errors` is non-empty (e.g., missing model file on Gigabyte).
5. **Track Progress & Cancel:** Stream `progress` (`value`/`max`) and `executing` (`node == null` → finished) events to the Receipt Line. Clicking `Cancel` calls `POST /interrupt` (or `POST /queue` `{"delete": [prompt_id]}` if still queued), closes the socket, and deletes any partial file.
6. **Fetch & Atomic Workbench Publish:** `GET /history/<prompt_id>` → read `outputs[output_node].images[0]` → `GET /view?filename=...&subfolder=...&type=...`. For `roi_inpaint`, stitch client-side into the original 4K image. Write into `<Workbench>/<output_subfolder>/<stem>-<output_subfolder>.png` via **`export::Pending`** (`.<stem>.partial-<pid>.png` → `sync_all` → `renameat2(RENAME_NOREPLACE)`).
   - **If invoked outside a Workbench:** Offer `Send to Work & Run` (reusing `workbench::moves::SendBatch` to create/reuse `Work/<stem>/originals/`) so `Wallpapers/` stays clean and `Send Home` + `Compare` work automatically.
   - **Live arrival:** `root_watch.rs` ignores the hidden `.partial` file, picks up the atomically renamed PNG after 400 ms + 300 ms double-stamp verification, inserts it into the filmstrip, and drops it straight into Table Mode's **Arrived** tray!
7. **Error & Retry Policy:** Connect timeout `5 s`, read/execution idle timeout `600 s` (accommodating HDD cold-load + 4K SeedVR2/FLUX runs). On `ECONNREFUSED`/timeout, report one honest Receipt Line error (`ComfyUI unreachable at 192.168.8.104:8188`) with a `Retry` action—never silent background retry loops.

### 6.4 GSettings, Offline Guarantee & Flatpak Handling
- **New additive GSettings keys** (leaving legacy `comfyui-*` keys untouched per persistence invariant):
  - `workbench-bridge-enabled` (`bool`, default **`false`**)
  - `workbench-bridge-url` (`string`, default **`""`**)
- **Decision Log requirement:** Requires a new Decision Log entry (e.g., **D59**) amending the offline rule strictly to allow **opt-in, user-configured LAN-only ComfyUI dispatch** while preserving offline-by-default and zero cloud calls.
- **Flatpak manifest (`io.github.hebbihebb.Sharpr.yml`):** **Keep `--share=network` OMITTED** so shipped Flatpaks remain 100% network-isolated by default. When `/.flatpak-info` exists and connecting to the configured LAN URL fails with `EACCES`/`EPERM`/`ENETUNREACH`, Preferences and the Receipt Line display the exact opt-in command:
  ```bash
  flatpak override --user --share=network io.github.hebbihebb.Sharpr
  ```
- **Live LAN Verification Proof (`petabyte → 192.168.8.104:8188`):** Tested end-to-end with `.tmp/comfy-bridge-spike/bridge_spike.py` (zero third-party HTTP/WS libs) using `seedvr2_auto_4k.api.json`:
  - Rejected UI-format workflow JSON and non-LAN `https://` URL before opening any socket.
  - Dispatched `1920×1080` PNG → received live WebSocket progress (`20% → 45% → 95% → 100%`) → downloaded `3840×2160` 12.6 MB PNG → published atomically to `upscaled/glade_1080p-upscaled.png` with original SHA-256 verified untouched (**`0.28 s` upload + `36.20 s` SeedVR2 7B Sharp exec + `1.01 s` download = `37.51 s` total**).

---

## 7. Ranked Net-New Local AI & Smart Curation Features

### Already Shipped (Audited in Source — Excluded to Prevent Duplication)
- Visual search via EmbeddingGemma 2 + generic-vector debiasing (`visual_search/search.rs`)
- **Semantic & chip negative search** (`-word` excludes top 10%, `--word` excludes top 30%, `-png`, `-16:9`, `-work` in `search.rs::most_alike`, `model/search_query.rs`)
- **Show Similar** for a single image (Exact / Close / Similar + Info close count, D44)
- **Find Copies** (exact fingerprints + visual resized/converted copies, `copies.rs`, D14)
- **Real Detail** (`upscaled` chip + Real-detail sort + `image_detail` cache, `detail.rs`, D48)
- **Table Auto-Group & suggested pile labels** (greedy centroid clustering at 0.86 + 40-phrase label vocabulary on piles only, `table/grouping.rs`, D54)

### Rejected Ideas (Violating Product Principles / Non-Goals)
- **Zero-shot `watermarked` / `text` chips via EmbeddingGemma 2 probes:** Whole-image 768 px embeddings miss small corner watermarks (dishonest recall, Principle 5) and attaching model-derived labels to images violates **No generated tags** (D54, `AGENTS.md`).
- **Aesthetic / taste / cohesion quality score:** Directly forbidden by D48 (*"never blended with taste"*) and D12.
- **VLM cropping or image captioning via `llama-server`:** Current server is `--embeddings` only; generative VLMs would add multi-GB model downloads and produce generated tags.

### Top 5 Net-New Features (Ranked by Impact vs. Effort — Zero New Models!)

| Rank | Feature | Impact (1–5) | Effort (1–5) | Reuses Existing Stack | Decision Log |
| :---: | --- | :---: | :---: | --- | --- |
| **1** | **Distinct First (Diversity Sort)** | **5** | **2** | `Searcher::vectors()`, `table::grouping::{cluster, mean_vector, pile_rank}` | New entry (new sort) |
| **2** | **Find More Like These** (Multi-Image / Bucket / Pile Show Similar + Bucket Outlier Sort) | **5** | **2** | `Searcher::vectors()`, `visual_search::similarity`, `similar::close_cutoff`, `copies::version_of` | Amends D44 |
| **3** | **Subject-Aware 16:9 Placement** (Guide & Crop Auto-Framing) | **4** | **3** | Cached 160 px thumbnails (`thumbnails::worker::load_cached_rgba`), `ui/viewer.rs`, `export/mod.rs` | Amends D38 & D39 |
| **4** | **Bars & Borders** (`bordered` chip, Content Size in Info, Crop to Content) | **4** | **2–3** | Cached 160 px thumbnails + new additive `image_look` table (sibling of D48 `image_detail`) | New D48-style entry |
| **5** | **Brightness Sort** (OKLab Lightness for Day/Night Wallslæd Sets) | **3** | **1–2** *(shares #4's pass)* | Shares #4's `image_look` pass & table (zero search-word stealing!) | New entry (new sort) |

#### 1. Distinct First (Diversity Sort)
- **Pain point:** Searching `"mountains"` or browsing an AI render folder fills the first screen with 30–70 near-identical shots from one prompt/outing (D44). Curating a 50-wallpaper Wallslæd bucket requires tedious scrolling past bursts.
- **Darkroom UX:** One new item **`Distinct first`** in the existing Sort & Filter menu—zero new UI. Because strong visual-search matches render in the active sort order (`search_controller.rs::RankedSnapshot::page`), this automatically diversifies search results too.
- **Mechanism:** On the existing `sort_only` browse worker (`search_controller.rs:1094`), read stored 768-d vectors from `Searcher::vectors()` (never starts `llama-server`), cluster with `table::grouping::cluster` (`0.86`), pick each cluster's representative by exact pixel count (`pile_rank`, never taste), and order representatives by **greedy farthest-point sampling** seeded from `grouping::mean_vector` (computing 200-item pages lazily, `~100–200 ms` for 2,400 images). Remaining cluster members follow after their representative's round; unindexed images appear last with a status-line count.

#### 2. Find More Like These (Multi-Image, Bucket, or Pile Similarity)
- **Pain point:** Expanding a curated 30-image Wallslæd bucket (e.g., moody rainy cityscapes) currently requires running Show Similar on one image at a time.
- **Darkroom UX:** Context-sensitive extensions of existing menus (hidden when ineligible per D58): `Show Similar to N Images` (2+ selected), `Find More Like This Bucket…` on sidebar bucket rows (opening with Whole Library checked and existing bucket members excluded), and `Find More Like This Pile` on Table pile heads. Displays the existing Exact / Close / Similar chip (`like ‹bucket›`). Optional companion sort inside a bucket: **`Least alike first`** (lowest mean similarity to peers) to spot outliers in a Wallslæd set.
- **Mechanism:** Pure dot products over `Searcher::vectors()` (`~50 ms` for 5,786 × 50 on a worker, zero `llama-server`). Ranks candidates by **mean of top-`k` similarities** (`k = min(3, M)`) to seed members—preventing multi-style buckets from averaging into a mushy centroid—and applies D44's `close_cutoff` / `version_of` per member. One-off search only (preserves D5: no saved searches/smart collections).

#### 3. Subject-Aware 16:9 Placement for Guide & Crop Copy
- **Pain point:** Portrait, square, and 4:3 images always open with `guide_rect` (`ui/viewer.rs:366`) and `CropRect::centered_widescreen` (`export/mod.rs:38`) dead-center, routinely slicing off heads/horizons and forcing manual drags every time.
- **Darkroom UX:** Zero new controls—just smarter initial placement when toggling the 16:9 Guide or opening Crop Copy without a guide, plus one quiet hint (`C Centre`) on Crop's existing key-hint bar to snap back to geometric center. Ratio-agnostic (ready for 21:9 if D38 expands).
- **Mechanism:** Because a Fit-bounded 16:9 box has only **1 degree of freedom** (vertical slide on taller images, horizontal on wider), a worker evaluates all ~160 candidate positions on the cached 160 px thumbnail (`< 2 ms`, zero new cache): maximize internal energy (`Sobel(lightness) + Δcolor_from_mean`), penalize top/bottom edges slicing high-energy rows (protects heads/horizons), and add a gentle center tie-breaker for flat/uniform frames.

#### 4. Bars & Borders (`bordered` Chip, Content Size in Info, Crop to Content)
- **Pain point:** Letterboxed 2.39:1 film stills, matted art, and phone screenshots pass the `4k` pixel filter while wasting 25% of the screen on black/white bars.
- **Darkroom UX:** Deterministic sibling to D48 (`upscaled`): adds a `bordered` filter chip, one Info panel line (`Content 3840×1600 · bars top & bottom`), and opens Crop Copy pre-snapped to the content box when bordered. Readout pill remains untouched (D18).
- **Mechanism:** Low-priority background worker scans inward from all four edges of cached 160 px thumbnails (`~0.1 ms/image`, whole 6k library in < 2 s, yielding to visible thumbnails), detecting nearly uniform bands ≥ 1.5% wide. Stored in a new additive, rebuildable `image_look(fingerprint, version, ...)` table in `library-index.sqlite`. When opening Crop Copy, the full-resolution worker decode refines exact pixel boundaries. Known limit stated honestly per D48: blurred-fill pillarboxes are not detected.

#### 5. Brightness Sort (Day & Night Wallslæd Sets)
- **Pain point:** Curating dark-desktop vs. bright-daytime Wallslæd sets or weeding out blindingly bright wallpapers requires exact luminance ordering rather than fuzzy semantic search.
- **Darkroom UX:** Adds **`Brightness`** (Dark first / Bright first) to the Sort & Filter menu and one Info line. Deliberately **does not** hijack `dark` / `bright` / color words into filter chips, preserving D15/D56 semantic search behavior.
- **Mechanism:** Computed in the exact same `image_look` thumbnail pass as Feature #4: mean OKLab perceptual lightness `L` plus 10th/90th percentiles (`p10`, `p90`)—zero extra decode or I/O.

---

## 8. Phased Implementation Plan

Every PR runs on its own branch, passes `./check.sh` + off-screen GTK tests (`tools/gtk-offscreen.py`), preserves `untouched_max_diff == 0` / original-byte invariants, and passes D56 paired baselines (`tools/baseline.py` on `petabyte`) where browse/filmstrip/index paths are touched.

| PR | Scope | Key Modules / Files | Done-When Gate |
| :---: | --- | --- | --- |
| **PR 1** | **Standalone Rust ComfyUI Bridge + ROI Stitch CLI Spike** (`--bin sharpr-comfy-spike`, zero GTK, zero new crates) | `src/comfy/{client.rs, ws.rs, preset.rs, roi.rs}` + CLI binary | Dispatches `seedvr2_auto_4k.api.json` & `logo_removal_biglama_fluxdev.api.json` over LAN to `gigabyte:8188`; unit tests for UI-format rejection, 3-tier node resolution, LAN-only guard, cancellation (`/interrupt`), atomic `Pending` publish, and `untouched_max_diff == 0` on 4K PNGs. |
| **PR 2** | **Zero-UI ComfyUI Workbench Bridge Integration** (Preferences opt-in + Context Menu + Receipt Line progress/cancel) | `data/*.gschema.xml` (`workbench-bridge-*`), `ui/preferences.rs`, `ui/window/comfy_controller.rs`, `ui/receipt.rs` | Opt-in disabled by default; Flatpak sandbox error shows `flatpak override` command; live SeedVR2 run lands atomically in `Work/<name>/upscaled/` and appears in Table Mode's **Arrived** tray; D56 baseline unchanged. |
| **PR 3** | **Mask Mode Overlay (Box & Brush)** for Mask-Requiring Presets | `src/ui/mask_mode.rs` (reusing `GuideLayer` + `CropView` projection), `ui/keys.rs`, `ui/window/mode_header.rs` | Off-screen GTK tests + 1024×600 & high-contrast screenshots; full keyboard path (`Esc`, `Enter`, `[`/`]`, `Ctrl+Z`); dispatches `logo_removal_biglama_fluxdev` and lands cleaned 4K PNG in `Work/<name>/cleaned/`. |
| **PR 4** | **Distinct First Sort & Find More Like These** (Pure Vector Features #1 & #2) | `src/visual_search/similar.rs`, `src/model/browse.rs`, `src/ui/window/similar_controller.rs`, `src/ui/sidebar.rs` | Prototype proof on 39-render AI burst + real Wallslæd bucket; zero `llama-server` spawns; paired `tools/baseline.py` passes search & folder-open limits. |
| **PR 5** | **`image_look` Pass: Bars & Borders (`bordered`) + Brightness Sort** (Features #4 & #5) | `src/look_index.rs`, `src/library_index/schema.rs` (additive table), `src/model/search_query.rs`, `ui/crop_mode.rs` | Verified backup + additive schema test; 2.39:1 letterboxed 4K test snaps Crop to exact content; background pass yields to visible thumbnails with zero D56 filmstrip regression. |
| **PR 6** | **Subject-Aware 16:9 Placement** (Feature #3) | `src/export/auto_frame.rs`, `src/ui/viewer.rs`, `src/ui/crop_mode.rs` | `< 2 ms` per 160 px thumbnail; decisive portrait A/B screenshot vs. geometric center; `C Centre` key restores center cleanly. |
