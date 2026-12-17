#!/usr/bin/env python3
"""Verification harness for Sharpr's ComfyUI Workbench Bridge presets (D59).

Replays the exact request sequence of `sharpr/src/comfy/{client,mod,preset}.rs`
against a live ComfyUI server and checks each output:

  POST /upload/image (multipart, overwrite=true, name sharpr_<token>_<stem>.png)
  GET  /ws?clientId=<uuid>          (opened BEFORE the prompt is queued)
  POST /prompt {"prompt", "client_id"}
  wait for `executing` with node == null for our prompt_id
  GET  /history/<prompt_id> -> GET /view?filename=&subfolder=&type=

Run it on gigabyte with ComfyUI's venv (needs numpy + Pillow), so the GPU can be
sampled with nvidia-smi:

  ~/Applications/ComfyUI/venv/bin/python tools/comfy-upscale-harness.py \
      --server http://192.168.8.104:8188 \
      --preset tools/comfy-workflows/seedvr2_auto_4k.api.json \
      --preset tools/comfy-workflows/kandinsky_imagesr_4k.api.json \
      --out /tmp/harness

Upscale presets (sidecar output_subfolder == "upscaled") are held to the 4K
contract below; ROI inpaint presets get a centred box mask and must return an
image the size of what they were sent.
"""

from __future__ import annotations

import argparse
import base64
import io
import json
import os
import random
import socket
import struct
import subprocess
import sys
import threading
import time
import urllib.parse
import urllib.request
import uuid
from pathlib import Path

import numpy as np
from PIL import Image

SOURCE_URL = "https://upload.wikimedia.org/wikipedia/commons/3/3f/Fronalpstock_big.jpg"  # 10109x4542, CC BY-SA 3.0
CACHE = Path(os.environ.get("XDG_CACHE_HOME", Path.home() / ".cache")) / "sharpr-comfy-harness"

# name -> (crop box as fractions of the source (x0, y0, x1, y1), output size)
CASES = {
    "square-512": ((0.30, 0.10, 0.30 + 0.45 * 4542 / 10109, 0.55), (512, 512)),
    "landscape-1280x720": ((0.05, 0.20, 0.05 + 0.6 * 4542 / 10109 * 16 / 9, 0.80), (1280, 720)),
    "portrait-900x1600": ((0.62, 0.0, 0.62 + 4542 * 9 / 16 / 10109, 1.0), (900, 1600)),
    "near4k-3600x2400": ((0.0, 0.0, 4542 * 1.5 / 10109, 1.0), (3600, 2400)),
}


# Gray levels (see tile_drift). Content alone measures 4-6 on clean SeedVR2
# outputs and up to 7 on Kandinsky, which removes more haze; a 768 px tile shifted
# by +6 levels measures 7. So the limit only catches gross drift (about +9 on one
# tile); subtler seams need the visual check at a tile join.
DRIFT_LIMIT = 10.0


def target_4k(w: int, h: int) -> tuple[int, int]:
    """Sharpr's 4K contract, as SeedVR2 computes it: the short edge becomes
    min(2160, short * 3840 / long) rounded down to even (at least 16), the long
    edge follows the aspect ratio rounded down to even, and if that long edge
    passes 3840 (strips beyond 240:1) both edges scale to fit 3840, rounded,
    then down to even. The result fits inside 3840x2160 or 2160x3840."""
    short, long_ = min(w, h), max(w, h)
    s = int(max(16, min(2160, short * 3840 / long_) // 2 * 2))
    l = int(long_ * s / short) // 2 * 2
    tw, th = (l, s) if w >= h else (s, l)
    m = max(tw, th, 3840)
    return round(tw * 3840 / m) // 2 * 2, round(th * 3840 / m) // 2 * 2


# ---------------------------------------------------------------- HTTP / WS


class Comfy:
    def __init__(self, url: str):
        u = urllib.parse.urlparse(url)
        self.base = url.rstrip("/")
        self.host, self.port = u.hostname, u.port or 80

    def req(self, method, path, body=None, headers=None, timeout=60):
        r = urllib.request.Request(self.base + path, data=body, method=method, headers=headers or {})
        try:
            with urllib.request.urlopen(r, timeout=timeout) as resp:
                return resp.status, resp.read()
        except urllib.error.HTTPError as e:
            return e.code, e.read()

    def json(self, method, path, obj=None, timeout=60):
        body = json.dumps(obj).encode() if obj is not None else None
        st, data = self.req(method, path, body, {"Content-Type": "application/json"} if body else {}, timeout)
        if st != 200:
            raise RuntimeError(f"{method} {path} -> HTTP {st}: {data[:600].decode(errors='replace')}")
        return json.loads(data)

    def upload_png(self, name: str, png: bytes) -> str:
        b = f"----sharpr{random.getrandbits(64):016x}"
        body = (f"--{b}\r\nContent-Disposition: form-data; name=\"overwrite\"\r\n\r\ntrue\r\n"
                f"--{b}\r\nContent-Disposition: form-data; name=\"image\"; filename=\"{name}\"\r\n"
                f"Content-Type: image/png\r\n\r\n").encode() + png + f"\r\n--{b}--\r\n".encode()
        st, data = self.req("POST", "/upload/image", body, {"Content-Type": f"multipart/form-data; boundary={b}"}, 120)
        if st != 200:
            raise RuntimeError(f"upload -> HTTP {st}: {data[:300]!r}")
        j = json.loads(data)
        return f"{j['subfolder']}/{j['name']}" if j.get("subfolder") else j["name"]

    def ws(self, client_id: str) -> "MiniWs":
        return MiniWs(self.host, self.port, f"/ws?clientId={client_id}")


class MiniWs:
    def __init__(self, host, port, path):
        self.s = socket.create_connection((host, port), timeout=5)
        key = base64.b64encode(os.urandom(16)).decode()
        self.s.sendall((f"GET {path} HTTP/1.1\r\nHost: {host}:{port}\r\nUpgrade: websocket\r\n"
                        f"Connection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n").encode())
        buf = b""
        while b"\r\n\r\n" not in buf:
            chunk = self.s.recv(4096)
            if not chunk:
                raise RuntimeError("WebSocket handshake failed")
            buf += chunk
        if b" 101 " not in buf.split(b"\r\n", 1)[0]:
            raise RuntimeError(f"WebSocket handshake refused: {buf[:200]!r}")
        self.buf = buf.split(b"\r\n\r\n", 1)[1]

    def _read(self, n):
        while len(self.buf) < n:
            chunk = self.s.recv(65536)
            if not chunk:
                raise RuntimeError("WebSocket closed")
            self.buf += chunk
        out, self.buf = self.buf[:n], self.buf[n:]
        return out

    def recv(self, timeout):
        self.s.settimeout(timeout)
        while True:
            b0, b1 = self._read(2)
            op, ln = b0 & 0x0F, b1 & 0x7F
            if ln == 126:
                ln = struct.unpack(">H", self._read(2))[0]
            elif ln == 127:
                ln = struct.unpack(">Q", self._read(8))[0]
            payload = self._read(ln)
            if op == 1:
                return payload.decode()
            if op == 8:
                raise RuntimeError("WebSocket closed by server")
            # binary previews / ping: ignored, exactly like Sharpr ignores non-output frames

    def close(self):
        self.s.close()


# ---------------------------------------------------------------- preset (mirror of preset.rs)


def load_preset(path: Path) -> dict:
    graph = json.loads(path.read_text())
    stem = path.name.removesuffix(".json").removesuffix(".api")
    side = path.with_name(f"{stem}.preset.json")
    meta = json.loads(side.read_text()) if side.exists() else {}

    def pick(titles, classes):
        hits = [k for k, n in graph.items() if n.get("_meta", {}).get("title", "").strip().upper() in titles]
        if not hits:
            hits = [k for k, n in graph.items() if n.get("class_type") in classes]
        if len(hits) > 1:
            raise SystemExit(f"{path.name}: ambiguous {titles}: {hits}")
        return hits[0] if hits else None

    return {
        "id": stem, "graph": graph, "meta": meta,
        "image": meta.get("image_node") or pick({"SHARPR_INPUT", "SHARPR_IMAGE"}, {"LoadImage"}),
        "mask": meta.get("mask_node") or pick({"SHARPR_MASK"}, {"LoadImageMask"}),
        "output": meta.get("output_node") or pick({"SHARPR_OUTPUT"}, {"SaveImage", "SaveImageWebsocket"}),
        "mode": meta.get("mode", "full_image"),
        "upscale": meta.get("output_subfolder", stem) == "upscaled",
    }


# ---------------------------------------------------------------- GPU sampling


class VramSampler:
    """Device-wide used VRAM (all processes) every 100 ms via nvidia-smi."""

    def __init__(self):
        self.peak = 0
        self.proc = None

    def __enter__(self):
        try:
            self.proc = subprocess.Popen(
                ["nvidia-smi", "--query-gpu=memory.used", "--format=csv,noheader,nounits", "-lms", "100"],
                stdout=subprocess.PIPE, text=True)
        except FileNotFoundError:
            return self
        threading.Thread(target=self._pump, daemon=True).start()
        return self

    def _pump(self):
        for line in self.proc.stdout:
            try:
                self.peak = max(self.peak, int(line.strip()))
            except ValueError:
                pass

    def __exit__(self, *exc):
        if self.proc:
            time.sleep(0.25)
            self.proc.terminate()
            self.proc.wait(timeout=5)


def vram_used_now() -> int | None:
    try:
        return int(subprocess.check_output(
            ["nvidia-smi", "--query-gpu=memory.used", "--format=csv,noheader,nounits"], text=True).split()[0])
    except Exception:
        return None


# ---------------------------------------------------------------- images & checks


def source_image() -> Image.Image:
    CACHE.mkdir(parents=True, exist_ok=True)
    p = CACHE / "Fronalpstock_big.jpg"
    if not p.exists():
        req = urllib.request.Request(SOURCE_URL, headers={"User-Agent": "sharpr-comfy-harness/1.0"})
        p.write_bytes(urllib.request.urlopen(req, timeout=120).read())
    return Image.open(p).convert("RGB")


def make_case(src: Image.Image, name: str) -> Image.Image:
    (fx0, fy0, fx1, fy1), size = CASES[name]
    W, H = src.size
    return src.crop((round(fx0 * W), round(fy0 * H), round(fx1 * W), round(fy1 * H))).resize(size, Image.LANCZOS)


def png_bytes(img: Image.Image) -> bytes:
    b = io.BytesIO()
    img.save(b, "PNG")
    return b.getvalue()


def tile_drift(inp: Image.Image, out: Image.Image, block: int = 128) -> float:
    """Worst brightness/colour step between neighbouring 128 px blocks of
    (output - Lanczos-upscaled input), per channel, using block medians so
    sharpened edges do not count. Tiled diffusion fails as one tile drifting
    in tone; clean SeedVR2 outputs measure 4-6 from content alone."""
    o = np.asarray(out.convert("RGB"), np.float32)
    i = np.asarray(inp.convert("RGB").resize(out.size, Image.LANCZOS), np.float32)
    d = o - i
    rows, cols = d.shape[0] // block, d.shape[1] // block
    d = d[:rows * block, :cols * block].reshape(rows, block, cols, block, 3).transpose(0, 2, 4, 1, 3)
    m = np.median(d.reshape(rows, cols, 3, -1), axis=-1)
    return float(max(np.abs(np.diff(m, axis=0)).max(initial=0), np.abs(np.diff(m, axis=1)).max(initial=0)))


def check(inp: Image.Image, out: Image.Image, upscale: bool) -> dict:
    a = np.asarray(out)
    w, h = out.size
    res = {"out": f"{w}x{h}", "mode": out.mode, "std": round(float(a.std()), 1)}
    fails = []
    if out.mode not in ("RGB", "RGBA"):
        fails.append(f"mode {out.mode}")
    if a.std() < 5:
        fails.append("blank image")
    if upscale:
        exp = target_4k(*inp.size)
        res["expected"] = f"{exp[0]}x{exp[1]}"
        if (w, h) != exp:
            fails.append(f"size {w}x{h} != {exp[0]}x{exp[1]}")
        ar_err = abs((w / h) / (inp.width / inp.height) - 1)
        res["aspect_err_%"] = round(100 * ar_err, 3)
        if ar_err > 0.005:
            fails.append(f"aspect off by {100 * ar_err:.2f}%")
    elif (w, h) != inp.size:
        fails.append(f"size {w}x{h} != input {inp.width}x{inp.height}")
    # Colour fidelity: output reduced to the input grid vs the input itself.
    small = np.asarray(out.convert("RGB").resize(inp.size, Image.BOX), np.float32)
    ref = np.asarray(inp.convert("RGB"), np.float32)
    shift = (small - ref).mean(axis=(0, 1))
    res["color_shift_rgb"] = [round(float(x), 2) for x in shift]
    res["psnr_vs_input_db"] = round(float(10 * np.log10(255 ** 2 / max(((small - ref) ** 2).mean(), 1e-6))), 2)
    if np.abs(shift).max() > 3.0:
        fails.append(f"colour shift {res['color_shift_rgb']}")
    if upscale:  # an inpaint box changes one block on purpose, so only upscales are scored
        res["tile_drift"] = round(tile_drift(inp, out), 1)
        if res["tile_drift"] > DRIFT_LIMIT:
            fails.append(f"tile drift {res['tile_drift']}")
    res["fails"] = fails
    return res


# ---------------------------------------------------------------- run


def roi_case(inp: Image.Image, pad: int = 256) -> Image.Image:
    """The ROI crop Sharpr would send for a centred box mask (mirror of roi.rs
    compute_roi: mask box + pad, at least min(1024, image), a multiple of 64)."""
    W, H = inp.size
    bw, bh = min(W // 4, 400), min(H // 6, 200)
    min_side = max(64, min(1024, W // 64 * 64, H // 64 * 64))
    rw = min(-(-max(bw + 2 * pad, min_side) // 64) * 64, W)
    rh = min(-(-max(bh + 2 * pad, min_side) // 64) * 64, H)
    x0, y0 = min(max(W // 2 - rw // 2, 0), W - rw), min(max(H // 2 - rh // 2, 0), H - rh)
    return inp.crop((x0, y0, x0 + rw, y0 + rh))


def run_case(c: Comfy, preset: dict, inp: Image.Image, name: str, timeout: float) -> tuple[Image.Image, dict]:
    token = f"{random.getrandbits(32):08x}"
    graph = json.loads(json.dumps(preset["graph"]))
    t0 = time.perf_counter()
    graph[preset["image"]]["inputs"]["image"] = c.upload_png(f"sharpr_{token}_{name}.png", png_bytes(inp))
    if preset["mask"]:
        m = Image.new("RGB", inp.size, 0)  # inp is already the ROI crop; mask its centre
        bw, bh = min(inp.width // 4, 400), min(inp.height // 6, 200)
        m.paste((255, 255, 255), (inp.width // 2 - bw // 2, inp.height // 2 - bh // 2,
                                  inp.width // 2 + bw // 2, inp.height // 2 + bh // 2))
        graph[preset["mask"]]["inputs"]["image"] = c.upload_png(f"sharpr_{token}_{name}_mask.png", png_bytes(m))
        if graph[preset["mask"]]["class_type"] == "LoadImageMask":
            graph[preset["mask"]]["inputs"]["channel"] = "red"
    t_up = time.perf_counter() - t0
    client_id = str(uuid.uuid4())
    ws = c.ws(client_id)
    try:
        q = c.json("POST", "/prompt", {"prompt": graph, "client_id": client_id})
        if q.get("node_errors"):
            raise RuntimeError(f"node_errors: {q['node_errors']}")
        pid = q["prompt_id"]
        deadline = time.time() + timeout
        while True:
            left = deadline - time.time()
            if left <= 0:
                raise TimeoutError(f"no result after {timeout:.0f} s")
            ev = json.loads(ws.recv(left))
            d = ev.get("data", {})
            if d.get("prompt_id") != pid:
                continue
            if ev["type"] == "executing" and d.get("node") is None:
                break
            if ev["type"] == "execution_error":
                raise RuntimeError(f"execution_error in {d.get('node_type')}: {d.get('exception_message', '').strip()}")
            if ev["type"] == "execution_interrupted":
                raise RuntimeError("interrupted")
    finally:
        ws.close()
    t_run = time.perf_counter() - t0 - t_up
    hist = c.json("GET", f"/history/{pid}")[pid]
    img = hist["outputs"][preset["output"]]["images"][0]
    st, data = c.req("GET", "/view?" + urllib.parse.urlencode(
        {"filename": img["filename"], "subfolder": img.get("subfolder", ""), "type": img.get("type", "output")}), timeout=120)
    if st != 200:
        raise RuntimeError(f"/view -> HTTP {st}")
    total = time.perf_counter() - t0
    return Image.open(io.BytesIO(data)), {"upload_s": round(t_up, 2), "run_s": round(t_run, 2),
                                          "wall_s": round(total, 2), "png_mb": round(len(data) / 1e6, 1)}


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--server", default="http://192.168.8.104:8188")
    ap.add_argument("--preset", action="append", required=True, type=Path)
    ap.add_argument("--case", action="append", choices=list(CASES), help="default: all four")
    ap.add_argument("--out", type=Path, required=True, help="where inputs, outputs and results.json go")
    ap.add_argument("--timeout", type=float, default=900)
    args = ap.parse_args()

    c = Comfy(args.server)
    stats = c.json("GET", "/system_stats")
    print(f"ComfyUI {stats['system']['comfyui_version']} on {stats['devices'][0]['name']}", flush=True)
    args.out.mkdir(parents=True, exist_ok=True)
    src = source_image()
    results, failed = [], 0
    for ppath in args.preset:
        preset = load_preset(ppath.expanduser())
        for name in args.case or list(CASES):
            inp = make_case(src, name)
            if preset["mode"] == "roi_inpaint":
                inp = roi_case(inp)
            inp.save(args.out / f"in_{preset['id']}_{name}.png")
            row = {"preset": preset["id"], "case": name, "in": f"{inp.width}x{inp.height}"}
            idle = vram_used_now()
            try:
                with VramSampler() as vs:
                    out, timing = run_case(c, preset, inp, name, args.timeout)
                row.update(timing)
                row["vram_idle_mib"], row["vram_peak_mib"] = idle, vs.peak or None
                out.save(args.out / f"out_{preset['id']}_{name}.png")
                row.update(check(inp, out, preset["upscale"]))
            except Exception as e:  # noqa: BLE001 - a harness reports, it does not crash
                row["fails"] = [f"error: {e}"]
            row["pass"] = not row["fails"]
            failed += not row["pass"]
            results.append(row)
            print(json.dumps(row), flush=True)
    (args.out / "results.json").write_text(json.dumps(results, indent=2))
    print(f"{len(results) - failed}/{len(results)} passed", flush=True)
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
