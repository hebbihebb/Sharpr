# ComfyUI Workbench Bridge presets

The presets the LAN ComfyUI bridge (D59) runs on gigabyte. Copy a pair
(`<name>.api.json` + `<name>.preset.json`) into `~/.config/sharpr/comfy-workflows/`;
each pair becomes one entry under **Work** in the image and Table menus. Sharpr
has no per-backend code: adding or switching an upscaler is a file copy.

| Preset | Menu label | Stage | Server needs |
| --- | --- | --- | --- |
| `seedvr2_auto_4k` | Upscale 4K (SeedVR2) | `upscaled` | ComfyUI-SeedVR2_VideoUpscaler, ComfyUI_essentials; `SEEDVR2/seedvr2_ema_7b_sharp-Q4_K_M.gguf`, `SEEDVR2/ema_vae_fp16.safetensors` |
| `kandinsky_imagesr_4k` | Upscale 4K (Kandinsky) | `upscaled` | ComfyUI-KSR-Unofficial, ComfyUI_essentials; `diffusion_models/kandinsky_imagesr_2.0.safetensors`, `vae/ae.safetensors` (FLUX.1) |
| `logo_removal_biglama_fluxdev` | Remove Logo (FLUX) | `cleaned` | comfyui-inpaint-nodes, ComfyUI-GGUF; `inpaint/big-lama.pt`, `diffusion_models/flux1-dev-Q4_K_S.gguf`, `text_encoders/clip_l.safetensors`, `text_encoders/t5xxl_fp8_e4m3fn.safetensors`, `vae/ae.safetensors` |

## The 4K contract

Every `upscaled` preset returns the same geometry for any input. The short edge
becomes `min(2160, short × 3840 / long)`, rounded down to even and at least 16.
The long edge follows the aspect ratio, rounded down to even. If that long edge
passes 3840, which only strips beyond 240:1 do, both edges scale to fit 3840,
rounded and then rounded down to even. So 512×512 → 2160×2160, 1280×720 →
3840×2160, 900×1600 → 2160×3840, 3600×2400 → 3240×2160 (a downscale) and
4000×16 → 3840×14, all measured on SeedVR2. SeedVR2 does this inside its own
node. The Kandinsky graph reaches it in four steps:

1. Compute the target size with the same rule, including the 3840 cap (`SimpleMath+`).
2. Choose ×4 when the target long edge is more than twice the input's, otherwise ×2.
3. Resize the input to exactly target ÷ factor (Lanczos). Small inputs are scaled
   up a little and large ones down, so near-4K inputs never run ×4.
4. Run Kandinsky through a lazy `Switch`, so only the chosen factor executes. A
   final Lanczos resize lands the exact target size, and does nothing when the
   sizes already match.

Kandinsky runs at bf16, creativity 4 (the model default), overlap 0.25 and 1024 px
output tiles. The tile size is fixed by the checkpoint.

## Server state on gigabyte (December 17, 2026)

- ComfyUI 0.18.1, Python 3.14.4, PyTorch 2.11.0+cu130, RTX 5060 Ti 16 GB, started with `--highvram`.
- Node packs, pinned by commit: ComfyUI-KSR-Unofficial `d4d6038`,
  ComfyUI-SeedVR2_VideoUpscaler `4490bd1`, ComfyUI_essentials `9d9f4be`,
  comfyui-inpaint-nodes `dc7ca75`, ComfyUI-GGUF `6ea2651`. KSR-Unofficial
  installs no Python packages.
- `kandinsky_imagesr_2.0.safetensors` (10.25 GB, sha256 `56e2a496…84fc3c`) lives on
  the NVMe in `~/Applications/ComfyUI/models/diffusion_models/`. It was merged
  with KSR-Unofficial's `tools/merge_kandinsky_sr.py --verify` from the official
  `kandinskylab/Kandinsky-ImageSR-2.0` revision `7d5b5ed7`. That revision is the
  last in the original layout this node pack reads. Later revisions keep the
  same transformer weights byte for byte, and only add ×1 timesteps and
  pre-baked modulation tables.
- `inpaint/big-lama.pt` must be the TorchScript release that
  comfyui-inpaint-nodes links (sha256 `344c77bb…667a9ea9`). Another `big-lama.pt`
  whose keys start with `model.generator.` fails in spandrel with
  `UnsupportedModelError`.

## Verifying

`tools/comfy-upscale-harness.py` replays Sharpr's request sequence against the
server for four test sizes. It checks each output's size, aspect ratio, colour
shift and tile drift, and samples peak device VRAM. Run it on gigabyte:

```bash
~/Applications/ComfyUI/venv/bin/python tools/comfy-upscale-harness.py \
  --preset tools/comfy-workflows/kandinsky_imagesr_4k.api.json --out /tmp/harness
```

Sharpr's own live tests run every preset in a folder through the real bridge.
`live_comfy_presets_end_to_end` also checks how a missing model, a missing
node and an unreachable server fail. `comfy_upscales_land_on_the_edit_bench_live`
runs the upscalers from the window and finds their results on the Edit Bench.
See `docs/reference/development.md`.
