# Sharpr Development Reference

Commands for building, running, testing, and packaging Sharpr. Run them from `sharpr/` unless a block says otherwise.

## Setup

- **Fedora packages:** `gtk4-devel` (GTK ≥ 4.20), `pkg-config`, `gcc`. Pango ≥ 1.56 is required for application-font loading (already supplied by current Fedora and GNOME 50). No Libadwaita dependency.
- **Rust:** `rust-toolchain.toml` pins 1.100.1, so every machine builds, formats and lints alike; install it with `rustup toolchain install 1.100.1 --component rustfmt,clippy`. `Cargo.toml` still declares 1.94 as the package's minimum (the Flatpak uses its SDK's own Rust and ignores the pin). To move the pin, install the new version on both machines and fix what its clippy reports in the same change.
- **Cargo tools:** `cargo-nextest`, `cargo-deny`, `cargo-machete`. Their versions may differ between machines; `deny.toml` states the settings whose defaults have changed.
- **Flatpak builds:** `flatpak-builder` and `flatpak-cargo-generator` (in `~/.local/bin`).

## Build And Run

```bash
cargo build                                   # always run this before handing work back
glib-compile-schemas data/
GSETTINGS_SCHEMA_DIR=data cargo run           # native run; the variable is needed only for run
```

Debug builds are unoptimized, so image decoding and filmstrip speed look much slower than in a release build. Judge performance only with `cargo build --release`.

## Remote builds on gigabyte

Run the commands below from the repository root on `petabyte`. Use gigabyte for compilation, checks, off-screen GTK tests and performance comparisons. `petabyte` is the laptop the user works on: a benchmark there slows them down, and a browser or video playing disturbs the numbers.

```bash
tools/gigabyte.sh -- cargo build --locked
tools/gigabyte.sh -- cargo nextest run <name-filter>
mkdir -p .tmp/remote-build
(set -o pipefail; tools/gigabyte.sh -- ./check.sh 2>&1 | tee .tmp/remote-build/check.log)
```

The server builds and tests on Ubuntu 26.04.1 with GTK 4.22 and glibc 2.43. The x86-64 binary also runs against Fedora 45's GTK 4.24 and glibc 2.44. The native installer checks the linked libraries before activation. The Fedora smoke test covers application startup with the compiled schema on the target machine. Use the GNOME 50 Flatpak for packaging checks and distributable bundles. This setup needs no Fedora image or Docker changes.

The runner streams the current worktree over SSH as a tar file for checks. Git selects tracked and non-ignored untracked files, including uncommitted edits. For `--release` and `--flatpak`, it requires a clean worktree and sends `git archive` of the exact commit. It uses rsync on gigabyte to update a source mirror and remove stale files. Each worktree gets its own `~/build/sharpr-remote/<worktree-id>/target/` on gigabyte and shares the server's `~/.cargo` registry cache. Nothing needs to be pushed to GitHub to build.

The runner holds one server-wide Sharpr job lock. It refuses to start while Cargo or rustc is active or under 16 GiB of available RAM. Every run uses a user systemd scope with 12 GiB of memory, zero swap, an eight-core CPU quota, CPU weight 25, and nice 10. Cargo and CMake get eight jobs. The runner compiles the GSettings schema in the remote source mirror for tests, then runs the command from `sharpr/`. Exit status and logs return over SSH. Save logs under `.tmp/` with `tee` and Bash `pipefail` as above.

For a GTK workflow check, give the app a private display, in-memory settings and disposable data:

```bash
tools/gigabyte.sh -- bash -ec '
  test_dir=$(mktemp -d)
  trap '\''rm -rf -- "$test_dir"'\'' EXIT
  export GSETTINGS_SCHEMA_DIR="$PWD/data"
  export XDG_DATA_HOME="$test_dir/data" XDG_CONFIG_HOME="$test_dir/config"
  export XDG_CACHE_HOME="$test_dir/cache" SHARPR_GTK_FIXTURE="$test_dir/fixtures"
  python3 ../tools/gtk-offscreen.py -- cargo nextest run --run-ignored ignored-only \
    -E "test(preferences_and_shortcuts_share_the_main_window)"
'
```

Deploy from a clean, committed checkout on `petabyte` using `python3 tools/install-native-launcher.py --remote gigabyte`. Follow the native launcher instructions below for closing the app and rollback. The locked release build happens on gigabyte and streams the executable back. The installer pairs it with the schema from the same commit, compiles the schema locally, and switches `current` to the versioned installation. Launch Sharpr from the laptop's application menu to test it. For a disposable installation, add `--prefix "$PWD/.tmp/sharpr-test"` and run its `current/sharpr` with `GSETTINGS_SCHEMA_DIR` pointing to `current/schemas` and isolated XDG directories. A release binary without an install is also available via `tools/gigabyte.sh --release .tmp/remote-build/sharpr`.

For Flatpak packaging, provision the GNOME 50 Platform and SDK and the SDK's matching `rust-stable` extension on gigabyte, then run `tools/gigabyte.sh --flatpak .tmp/remote-build/Sharpr.flatpak` from a clean tree. The existing Flatpak wrapper keeps its four jobs and uses a 4 GiB free-memory floor on gigabyte. The runner uses passwordless sudo to mask the user systemd private socket in a private mount namespace, then drops back to the SSH user before building. Flatpak's build subprocesses stay in the capped scope. The wrapper retains its cache, installs the app for the server user and exports a bundle over SSH. GNOME Remote Desktop on port 3391 is available for optional Ubuntu or Flatpak UI triage against a disposable library. Normal desktop acceptance belongs on `petabyte`, where Sharpr is used.

## Tests

For screenshots and GTK checks without desktop windows, prefix the command
with `python3 ../tools/gtk-offscreen.py --`. It starts the installed Mutter in
headless mode with a private D-Bus session and runtime directory, then cleans
up its compositor. Pass the isolated XDG/fixture/schema variables below as
usual. No additional packages are installed. The GTK renderer uses Cairo;
compare performance only against a baseline using the same runner/backend.

```bash
cargo nextest run                     # whole suite (cargo test works if nextest is unavailable)
cargo nextest run <name-filter>       # targeted tests
./check.sh                            # fmt, strict clippy, nextest, deny, machete
```

`check.sh` runs clippy with `--all-features` for the features present in the current checkout.

AVIF and HEIC tests write and read through the system's glycin loaders and libheif plugins. Where libheif has no HEIC encoder (gigabyte has no `libheif-plugin-x265`), the three decoding tests read the checked-in `tests/assets/green-1600x900.heic` and say so, and the crop test skips its HEIC half with a `SKIPPED` line; only that exact "no encoder" error is excused. If a loader dies with "zbus i/o error", look for a `SIGSYS` entry in `coredumpctl list`: glycin's seccomp filter stopped a system call (the loader's "Setting process memory limit" line is normal).

Visual-search tests that need the real model are ignored by default. Point them at the files with `SHARPR_TEST_MODEL_DIR` (the folder holding both GGUF files) and `SHARPR_LLAMA_SERVER`:
- `visual_search_ranks_by_content` (GTK): indexes four synthetic images in an isolated library and checks the ranking. Without the variables it checks only the file-name fallback.
- `service_indexes_a_library_with_the_installed_model`: run with `XDG_DATA_HOME` pointing at a folder that has the model installed under `sharpr-models/embeddinggemma-2/`.
- `detail_gate_report` and `detail_labelled_candidates` (D48), driven by `python3 ../tools/detail-gate.py candidates run report` (from `sharpr/`, or `python3 tools/detail-gate.py …` from the repository root): the real-detail gate. It measures camera originals scaled to 4K and synthetic fakes made from them, upscaled from 1080p and 1440p with Triangle, CatmullRom and Lanczos3, plain, sharpened or JPEG-recompressed (in memory, never written). It also measures labelled fake-4K candidates, found without the estimator (a smaller version elsewhere in the library, or an upscaler's name), and the Wallpapers folder. It reads the real index and vector file read-only, runs a release build without fat LTO in a 9 GB memory scope, and writes only to `.tmp/detail-gate/`: `report.md` (confusion tables per treatment and filter, coverage and time), `contact-sheet.html` and `labelled-candidates.html` with 100% crops. It reads private images; use it for development only.
- `app_pipeline_benchmark_report`: runs the app's own pipeline over the Phase 3 sample (`SHARPR_BENCH_MANIFEST`, `SHARPR_BENCH_OUTPUT`) and writes a report for `tools/benchmark-parity.py` and `tools/benchmark-score.py`. It reads private images; use it for development only.

Most tests live in `#[cfg(test)]` modules next to the code. The main ones cover:
- `library_index`
- `tags/db`
- `export`
- `thumbnails/worker`
- `model/library`
- `model/browse`

The GTK end-to-end test is `#[ignore]`d by default. It needs a graphical session and isolated directories, and it refuses to run against real data. `sharpr/.config/nextest.toml` runs GTK tests one at a time. In test builds the fingerprint service skips its low priority and its 30 s spacing, so its passes finish predictably:

```bash
glib-compile-schemas data/
GTK_TMP="$(dirname "$PWD")/.tmp/gtk"   # no `..`: library roots must be clean absolute paths
GSETTINGS_BACKEND=memory GSETTINGS_SCHEMA_DIR=data \
XDG_DATA_HOME="$GTK_TMP/data" XDG_CONFIG_HOME="$GTK_TMP/config" \
XDG_CACHE_HOME="$GTK_TMP/cache" \
SHARPR_GTK_FIXTURE="$GTK_TMP/fixtures" \
cargo nextest run --run-ignored ignored-only -E 'test(gtk_tests)'
```

### Live ComfyUI checks

The bridge presets live in `tools/comfy-workflows/` (see its README for the 4K contract and the server state they need). Three checks run against the LAN server and stay out of the normal suite:

- `tools/comfy-upscale-harness.py` replays Sharpr's request sequence for four input sizes and reports size, aspect, colour shift, tile drift, time and peak VRAM. Run it on gigabyte with ComfyUI's venv.
- `comfy::tests::live_comfy_presets_end_to_end` runs every preset in `SHARPR_COMFY_TEST_PRESETS` on `SHARPR_COMFY_TEST_IMAGE` through `run_preset`. It holds `upscaled` presets to the 4K contract and checks that a missing model, a missing node and an unreachable server fail with a clear message.
- `gtk_tests::comfy_upscales_land_on_the_edit_bench_live` runs each upscaler from the window, one after another on the same original, and finds both results in its Edit Bench workspace. It skips unless `SHARPR_COMFY_TEST_URL` is also set.

```bash
tools/gigabyte.sh -- bash -ec '
  test_dir=$(mktemp -d); trap '\''rm -rf -- "$test_dir"'\'' EXIT
  export GSETTINGS_SCHEMA_DIR="$PWD/data" XDG_DATA_HOME="$test_dir/data" XDG_CONFIG_HOME="$test_dir/config"
  export XDG_CACHE_HOME="$test_dir/cache" SHARPR_GTK_FIXTURE="$test_dir/fixtures"
  export SHARPR_COMFY_TEST_URL=http://192.168.8.104:8188 SHARPR_COMFY_TEST_PRESETS="$PWD/../tools/comfy-workflows"
  export SHARPR_COMFY_TEST_IMAGE=/path/on/gigabyte/to/a/photo.png
  python3 ../tools/gtk-offscreen.py -- cargo nextest run --run-ignored ignored-only --no-capture \
    -E "test(live_comfy_presets_end_to_end) | test(comfy_upscales_land_on_the_edit_bench_live)"
'
```

## Checkpoint Without Replacing The Launcher

Use the normal development target directory even when deployment is not authorized:

```bash
cargo build --offline --locked
```

This writes to `sharpr/target/`; it does not replace the installed launcher.
Avoid separate target directories for each task: they duplicate dependency builds.

Run checks with `GSETTINGS_BACKEND=memory`, an isolated compiled schema, and isolated `XDG_DATA_HOME`, `XDG_CONFIG_HOME`, and `XDG_CACHE_HOME`. The Phase 0 verification used these variables for unit tests as well as GTK. Do not run `cargo run` against the live library or assume an idle-data snapshot while another Sharpr process is running.

## Development Disk Usage

Use `sharpr/target/` for normal builds and reuse `.tmp/gtk/` for isolated GTK
checks when retaining a separate run is unnecessary. Preserve useful logs,
screenshots and reports before clearing a completed test run's generated
`fixtures/` and `cache/` directories. Keep model files, runtimes, benchmark
manifests and judgments; `.tmp/` also contains historical patches and data
snapshots, so never clear it wholesale.

When space is needed, with no build or test using the directories, review and
clear obsolete task-specific `target/` directories and
`sharpr/target/debug/incremental/`. Cargo recreates compilation output; the next
build may take longer. After a completed Flatpak build, its unpacked working
trees under `sharpr/packaging/.flatpak-builder/build/` may also be cleared;
retain `downloads/`, `cache/`, the exported `packaging/repo/` and any bundles
to avoid needless downloads and preserve packaging results. Review disk usage
after large milestones rather than retaining every task's generated files.

## Protecting User Data

The user's real data lives in:
- `~/.local/share/sharpr/`: `library-index.sqlite` and `tags.sqlite3`
- the GSettings schema `io.github.hebbihebb.Sharpr`

Never point tests, scripts, or experiments at these. Before the first run of a build that changes persistence code, close Sharpr and back up:

```bash
stamp=$(date +%Y%m%d-%H%M%S)
cp -a ~/.local/share/sharpr ~/.local/share/sharpr.backup-$stamp
dconf dump /io/github/hebbihebb/Sharpr/ > ~/.local/share/sharpr.backup-$stamp/gsettings.ini
```

To inspect the live databases, open them read-only. Python example: `sqlite3.connect('file:...?mode=ro', uri=True)`.

## Native Launcher (What The User Runs)

The desktop launcher uses a versioned release install. Check `pgrep -x sharpr` before deploying. If Sharpr is running, ask before replacing the launcher target.

```bash
# From the repository root:
python3 tools/install-native-launcher.py --remote gigabyte
python3 tools/install-native-launcher.py     # local release build when needed
```

The script:
1. Refuses to run on an uncommitted tree.
2. Builds with `cargo build --release --locked`, or reuses the version already installed for that commit in the chosen prefix.
3. Stages the binary and a freshly compiled GSettings schema in `~/.local/opt/sharpr/<commit>/`, using the short commit ID for the directory and the full commit ID in the `COMMIT` file.
4. Switches the link `~/.local/opt/sharpr/current` to the new install.
5. Rewrites `~/.local/share/applications/sharpr-dev.desktop` to run `current/sharpr` with `GSETTINGS_SCHEMA_DIR=current/schemas`.

Earlier installs are kept. To roll back, repoint the link and the launcher follows it:

```bash
ln -sfn ~/.local/opt/sharpr/<older-commit> ~/.local/opt/sharpr/current
```

To see what is deployed, run `cat ~/.local/opt/sharpr/current/COMMIT`. Development builds in `sharpr/target/` never affect the launcher.

## Visual Search Model

Sharpr never downloads the model (D23). Install it once, with the user's approval when it goes into their real home folder:

```bash
python3 tools/install-visual-search-model.py --models DIR --runtime DIR [--gpu-runtime DIR]
```

- `--models` holds `embeddinggemma-2-Q8_0.gguf` and `mmproj-embeddinggemma-2-Q8_0.gguf`. The Phase 3 copies are in `.tmp/native-benchmark/models/`.
- `--runtime` holds a `llama-server` build with its `lib*.so*` files: `.tmp/native-benchmark/runtime/llama-b11457/` (the prebuilt Ubuntu x64 release).
- `--gpu-runtime` holds the Vulkan build, `.tmp/native-benchmark/runtime/vulkan/llama-b11457/` (official release, checksum verified). It goes to `runtime-gpu/` and indexing then runs on the graphics card. For tests, `SHARPR_LLAMA_SERVER_GPU` points at one directly.
- Files go to `~/.local/share/sharpr-models/embeddinggemma-2/` (and `runtime/`). Each is verified against its source; identical files are skipped.
- Main Menu → Library → Library Overview… shows model availability and indexing progress. Preferences → Library → Use Graphics Card controls GPU indexing. `~/.cache/sharpr/logs/llama-server-*.log` holds the server's own messages.
- Deleting `~/.local/share/sharpr/visual-search.sqlite` only forces a reindex.

## Flatpak

From `sharpr/packaging/`:

```bash
bash sync-flatpak-source.sh                                   # export the committed sharpr/ tree at HEAD
flatpak-cargo-generator ../Cargo.lock -o cargo-sources.json   # whenever Cargo.lock changes
bash build-flatpak.sh                                         # build and install, with bounded memory
flatpak run io.github.hebbihebb.Sharpr
```

On petabyte the `flatpak-cargo-generator` script has not found its module since the system moved to Python 3.15; until it is reinstalled, run it as `PYTHONPATH=~/.local/lib/python3.14/site-packages flatpak-cargo-generator ../Cargo.lock -o cargo-sources.json`.

A shareable bundle is named from `Cargo.toml`, the one version source:

```bash
bash build-flatpak.sh                  # also exports to repo/
version="$(sed -n 's/^version = "\(.*\)"/\1/p' ../Cargo.toml | head -1)"
flatpak build-bundle repo "Sharpr-${version}.flatpak" io.github.hebbihebb.Sharpr
```

- **Runtime:** GNOME 50 plus the rust-stable SDK extension.
- **Pinned source:** the sync script refuses a dirty tree and replaces `.flatpak-source` with `git archive` of HEAD, recording the commit in `.flatpak-source/COMMIT`. Commit first, then sync and build.
- **Visual search:** two modules build `llama-server` from the same pinned source tarball: the processor build in `/app/libexec/sharpr-llama/` and a Vulkan build in `/app/libexec/sharpr-llama-gpu/` (D34). Indexing uses the Vulkan build on a card with at least 2 GB free, otherwise the processor build, as natively. NVIDIA cards need Flathub's `org.freedesktop.Platform.GL.nvidia-*` extension matching the host driver; Flatpak normally installs it. The builds fetch nothing and have no HTTPS. llama.cpp's plain HTTP downloader remains, so Sharpr starts every server with `--offline` and strips inherited `LLAMA_*`, `HF_*`, and `MTMD_*` settings. The model is not bundled: the Flatpak reads `~/.var/app/io.github.hebbihebb.Sharpr/data/sharpr-models/embeddinggemma-2/`, or else the native install's folder in the home folder.
- **Home access:** the Flatpak may write the home folder (D34), so Rename, Move, Trash and exports behave as in the native build.
- **Memory:** never call `flatpak-builder` directly. Flatpak moves its build sandbox into its own `app-flatpak-*.scope`, so a `systemd-run -p MemoryMax` cap does not apply; an uncapped build crashed the computer on October 15. `build-flatpak.sh` limits jobs (`SHARPR_FLATPAK_JOBS`, default 4), refuses to start with under three times its floor available, and kills the build scope when available memory falls below the floor (`SHARPR_FLATPAK_FLOOR_MB`, default 2048). Custom cmake/ninja commands in the manifest use `-j "$FLATPAK_BUILDER_N_JOBS"`; cargo keeps `--jobs 4`. Never build alongside another heavy job.

## Structured Logging

`src/bench.rs` writes JSONL events to `~/.cache/sharpr/logs/run-<timestamp>-<pid>.jsonl`. Logging is on by default.

| Variable | Effect |
| --- | --- |
| `SHARPR_BENCH=0` | Disable logging |
| `SHARPR_BENCH_LOG=<path>` | Choose the output file |
| `SHARPR_BENCH_LOG_LIMIT=<n>` | Number of log files to keep |

Use `bench_event!`, `bench_warn!`, and `bench_error!`, never `println!`.

These events are useful for checking responsiveness:
- `folder.open.request` and `folder.open.ready`
- `thumbnail.apply` (includes `worker_ms`)
- `filmstrip.thumbnail_schedule`

`sidebar.buckets_refresh` is logged for each update of the bucket list: buckets visited, rows created, moved, removed and updated, stylesheet loads, and `duration_us`.

To compare two builds at 1,000 buckets, run the `bucket_refresh_benchmark_report` GTK test in release mode on gigabyte, with the isolated setup under "Remote builds on gigabyte" and this command. It prints how long each refresh holds the main loop and how long until it is painted:

```bash
env CARGO_PROFILE_RELEASE_LTO=off CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 \
  cargo nextest run --release --run-ignored ignored-only --no-capture \
  -E 'test(bucket_refresh_benchmark_report)'
```

On December 14, 2026 the desktop refinement branch was measured on gigabyte
with Cairo, once per build, using 1,000 buckets in 50 mixed-depth families.
Values are milliseconds from the bucket benchmark, before and after row reuse.
The first fill has one sample. Later rows show medians within each run.

| Change | Main loop before | Main loop after | Painted before | Painted after |
| --- | ---: | ---: | ---: | ---: |
| First fill | 1717 | 171 | 1863 | 303 |
| Unchanged | 1692 | 0.65 | 1819 | 2.3 |
| Counts | 1893 | 0.72 | 2022 | 5.3 |
| One new colour | 1972 | 3.0 | 2114 | 53 |
| Fold or unfold one family | 1923 | 6.7 | 2069 | 67 |

Resident memory added by the list fell from 265 to 102 MiB. Initial construction
still exceeds the 50 ms stall threshold. This measures the sidebar in isolation
and does not establish whole-application startup or GPU performance.

`mainloop.stall` is logged whenever the GTK main loop was blocked for 50 ms or more. A 100 ms probe timer ticked late; `late_ms` is the delay. `mainloop.probe` marks that the probe was running.

To summarize a log, run `python3 tools/bench-summary.py [LOG.jsonl]`; without an argument it reads the newest log. The summary covers:
- startup time
- per-folder open time, flagging scans that waited in the queue
- stalls during startup and while browsing, reported separately
- thumbnail time
- memory and CPU

To check filmstrip performance, do the same steps in the same folders before and after a change, using release builds, and compare the two summaries.

## Performance Baselines

`tools/baseline.py` makes D56 checkable (Work Order item 41). It drives a release build through one fixed browse-and-search session, off screen, and reports medians, run-to-run spread and a regression limit for each metric.

**Compare two builds on gigabyte.** This is the normal check for a change:

```bash
# In a clean checkout of each commit (a git worktree under .tmp/ for the older one):
tools/gigabyte.sh --bench /path/to/before
tools/gigabyte.sh --bench /path/to/after
tools/gigabyte-baseline.sh --out .tmp/perf --reps 5 --variants warm-idle,cold-idle \
  --binary before=/path/to/before --binary after=/path/to/after
```

`.tmp/perf` must be prepared once on `petabyte`, from the live library. This runs a session of several minutes there, so first ask the user to leave the laptop idle:

```bash
python3 tools/baseline.py --out .tmp/perf --prepare-only --binary before=/path/to/before
```

The runner copies the library's pictures, the prepared data and the search model to `gigabyte:~/build/sharpr-bench/home` (about 30 GB, only changes after the first time). With passwordless sudo it mounts that folder as the home folder in a private mount namespace, then drops back to the SSH user, so every path matches and nothing else on gigabyte sees it. It holds the Sharpr job lock throughout, needs 16 GiB of available RAM, and sets no CPU quota. The reports come back to `.tmp/perf/runs/`.

**What gigabyte can hide:** its desktop processor has more cache and no laptop power limit; its ext4 disk makes real copies before each run, which warms the file cache; it has older GTK and Libadwaita; and its containers can disturb a run, so use five repetitions. Never compare its numbers with ones from `petabyte`.

These only read finished reports and may run anywhere:

```bash
python3 tools/baseline.py --compare OLD/results.json NEW/results.json
python3 tools/baseline.py --pool RUNS_DIR RUNS_DIR   # one report from several batches
```

**Only when the user agrees to leave the laptop idle**, measure on `petabyte` itself, with builds made on gigabyte:

```bash
python3 tools/baseline.py --reps 5 --variants warm-idle,cold-idle --binary before=PATH --binary after=PATH
```

- **Build:** the session is driven from inside the app by `src/ui/window/bench_script.rs`, compiled only with `--features bench-script` and idle unless `SHARPR_BENCH_SCRIPT` is set; shipped builds do not contain it. `tools/gigabyte.sh --bench OUTPUT` makes such a build of the current commit. Build on gigabyte: a program built on Fedora may not start on its older Ubuntu libraries. A build of a commit older than this tool cannot be measured.
- **Data:** the first run copies the live data, cache and settings into `.tmp/baselines/template/` (databases opened read-only; the settings go into a keyfile, reduced to the active library), then primes the copy's index and thumbnails. Every run starts from a fresh copy of that template. `--reprepare` takes a new copy. The pictures are only read; the report says whether any image under the roots changed while it ran.
- **Folders:** three frozen fixtures made from reflink copies (small: 40 images; large: 2,400; mixed: JPEG, PNG, WebP, JPEG XL, GIF, BMP, TIFF, AVIF, no HEIC), plus the library's own largest folders for startup, stepping and rapid switching. They are recorded in `plan.json`; numbers compare only between runs with the same plan.
- **Isolation:** each run is one app instance under `tools/gtk-offscreen.py` (private compositor, D-Bus and runtime directory) inside a 6 GB `systemd-run` scope without swap; no build or run starts until 6,000 MB are available (the release build uses 4 jobs). The tool refuses to start while Sharpr is running and refuses a library with a root under `~/Network`.
- **Variants:** `warm`/`cold` is Sharpr's and the desktop's thumbnail caches present or empty (the operating system's file cache is not dropped). `idle` starts measuring once indexing has finished; `active` removes half the search vectors and all real-detail estimates from the run's copy, so both services work throughout. Startup is over before background indexing begins, so it is the same in both.
- **Reports:** `.tmp/baselines/runs/<time>/report.md` and `results.json`; each run keeps its bench log, script and `metrics.json`. They are not in Git.

What the metrics mean:

| Metric | From → to |
| --- | --- |
| `startup_*` | the program starting (`exec_to_folder`) or `main` (the others) → first folder ready, first image drawn, visible thumbnails filled |
| `open_<folder>_*`, `switch<n>_*` | folder chosen → `folder.open.ready`, image drawn, visible thumbnails filled |
| `thumbnail_scroll_*`, `thumbnail_folder_change_*` | scroll jump or folder choice → `thumbnail.apply` for each row then on screen that was not already filled |
| `jump_fill_*`, `fling_stop_to_thumbnails_ms` | scroll jump, or the end of a fling → every row on screen filled |
| `blank_visible_rows` | rows on screen that nothing filled within 3 s |
| `viewer_<folder>_p50/p95`, `viewer_burst_*` | Alt+Right → the next image drawn (60 single presses; the last of 25 presses 33 ms apart) |
| `search_*` | text put in the search box → results shown; includes the entry's 150 ms delay. `visual_first` also starts the model server |
| `stalls_*` | `mainloop.stall` events (50 ms or more), before and after the first folder is ready |
| `peak_rss_mb`, `peak_rss_with_children_mb` | Sharpr's high-water mark; sampled total with `llama-server` and image loaders (graphics memory not counted) |

**Regression limit:** a metric fails when its median exceeds the baseline median plus the largest of 5%, twice the baseline's spread, and a floor. Spread is maximum minus minimum; from five runs it leaves out the one run furthest from the median. The floors are 16 ms for times, 25 MB for memory, 1 for counts, 25 ms for the worst stall.

**Limits of the numbers:** the off-screen display uses GTK's Cairo renderer, not the desktop's graphics-card renderer; keys and scrolling are made inside the app, so input handling before the shortcut is not timed; and they depend on the machine and library. Compare only runs from the same machine and plan, preferably paired, with nothing else heavy running.

The workflow abilities to keep are listed in `parity-checklist.md`.

## Rust Conventions

- Prefer simple, idiomatic code: exhaustive `match`, and enums that make invalid states unrepresentable. Add traits only at real boundaries.
- Errors: use `Result<T, String>` for simple operations and `Box<dyn Error>` for export and serialization. Introduce `thiserror` or `anyhow` only with a reason.
- No `unwrap()` or `expect()` in production paths unless the invariant is obvious. When you use `expect()`, its message states the invariant.
- Threads: `std::thread::spawn` or `rayon::spawn`, with `async_channel`. No Tokio. Check for pool oversubscription before adding parallelism.
- Avoid unnecessary `clone()` or `collect()`, but prefer clarity in GTK and GObject code.

## Semantic-Search Benchmark Tools

`tools/benchmark-image-search.py` (reference models) and `tools/benchmark-native-image-search.py` (llama.cpp) are development tools, not app dependencies. Keep these under `.tmp/`, never in Git:
- the Python environment (`.tmp/search-benchmark`)
- model files (`.tmp/search-models`, `.tmp/native-benchmark`)
- the private manifest and reports (`.tmp/*.json`)

Phase 3 judging and analysis, run with the benchmark environment `.tmp/search-benchmark/bin/python`:

```bash
# blind judging sheet: pools each query's top 20 across reports, then shuffles them
tools/benchmark-judge.py --manifest .tmp/search-manifest.json \
    --report .tmp/gemma-native.json --report .tmp/siglip-reference.json --output .tmp/search-judge.html
# after saving search-judgments.json from the sheet (queries missing from the
# manifest, the report or the judgments fail; every category needs queries):
tools/benchmark-score.py --manifest .tmp/search-manifest.json --judgments ~/Downloads/search-judgments.json \
    --report .tmp/gemma-native.json --report .tmp/siglip-reference.json --detail
# native versus reference agreement of the same model
tools/benchmark-parity.py --manifest .tmp/search-manifest.json \
    --reference .tmp/gemma-reference.json --native .tmp/gemma-native.json
```

Both benchmark scripts record provenance in every new report: model and runtime hashes, versions, threads, preprocessing, and the query prompt.

The method and gate are in `ROADMAP.md` Phase 3 as of `ceee664` (`git show ceee664:ROADMAP.md`).
