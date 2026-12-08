# Moving Sharpr from GTK4 to Rune? A Practical Research Report

Research only. Nothing here is *planned*. Adopting any change that affects `docs/reference/product.md`, `design.md`, or `ui-gtk.md` needs the user's approval and a decision-log entry.

- **Date:** December 7, 2026
- **Companion rich HTML version:** [`gtk4-vs-rune.html`](gtk4-vs-rune.html)
- **Trigger:** The [Strata](https://github.com/lgse/strata) file manager—which Sharpr previously studied in [`strata-design-and-agent-setup.md`](strata-design-and-agent-setup.md)—completely removed GTK4 (`PR #2788`) and rebuilt its interface on **[Rune](https://github.com/anomalyco/rune)**, a new GPU-rendered Rust UI framework.
- **Ground rule:** Rewrite effort is **not** treated as a blocker. This report evaluates whether a Rune-based Sharpr would actually be *better* long-term—especially for **AI-agent development**, **performance**, **visual quality**, and **upcoming features like the Workbench sorting canvas**.

---

## Executive Summary (The Short Version)

If you strip away the cost of rewriting, **Rune fixes almost every real pain point Sharpr has with GTK4**, and it is uniquely well-matched to two things Sharpr cares deeply about:
1. **Building with AI coding agents** — Rune was literally invented by the team behind OpenCode (an AI coding agent) so agents can write pure-Rust UIs and test them natively without a display server.
2. **Smooth, custom dark graphics and spatial canvases** — Rune draws directly on the GPU at 120 Hz and already ships with crisp zooming text, spring motion, and a built-in zoom/pan canvas container—all things that are awkward to build inside GTK4.

**However, Rune comes with four serious real-world catches that exist even if a rewrite were instant and free:**
1. **It is brand-new and pre-release.** Rune gained traction only in late 2026. It is not yet published as a stable package; apps pin raw Git commits and absorb frequent breaking changes.
2. **Linux desktop edge cases are still rough.** Wayland drag-and-drop, clipboard handoff, and GNOME-specific overlay behavior have active open issues in Rune. GTK4 has 25+ years of Linux plumbing behind it.
3. **High-resolution image memory needs careful checking.** Rune packs images into shared GPU "atlases" (designed primarily for UI icons and thumbnails) and has active issues around keeping duplicate CPU+GPU copies in memory. A wallpaper app handling 4K/8K photos and hundreds of thumbnails stresses image memory far harder than a file manager or code editor.
4. **Slow full builds and trickier Flatpak packaging.** A cold optimized Rune build is heavy (reported up to 25–60 minutes / ~10 GB RAM for full LTO release builds unless using faster dev profiles), and Flatpak packaging loses the pre-built GNOME runtime that currently ships GTK4 for free.

**Bottom line:** Moving Sharpr to Rune is a **genuinely compelling long-term bet—not hype—but today (December 2026) it is too early to commit the entire app blindly.** The smartest move aligns with Sharpr's own standing rule (D56: *prove big changes with a prototype first*): **use the upcoming Table Mode sorting canvas as a head-to-head proving ground**, or keep Sharpr's backend cleanly separated from GTK4 so a future Rune V2 is easy to validate once Rune's Linux support and image-memory story settle down.

---

## 1. What Happened with Strata—and What Rune Actually Is

### Why Strata left GTK4
Strata (`lgse/strata`) is a keyboard-first Linux file manager written in Rust. Like Sharpr, it started on GTK4 and gradually stripped away GNOME's standard styling so it could look like a sharp, custom-designed instrument.

Eventually, Strata hit a ceiling with GTK4:
- Desktop themes and user `~/.config/gtk-4.0/gtk.css` files kept leaking into Strata and breaking its custom spacing and row heights.
- GTK's automated tests were intermittently flaky under CI because they depend on timing inside a real display/window loop.
- Custom multi-pane layouts, drag-and-drop quirks on Wayland, and tight keyboard focus rules required fighting GTK's built-in widget assumptions.
- Upstream GTK is a massive, conservative C project focused on the GNOME desktop as a whole—getting changes or fixes upstream is slow and often rejected if it doesn't fit GNOME's design philosophy.

In **PR #2788** (*"replace GTK4 interface with Rune"*), Strata removed GTK4, Cairo, and GtkSourceView completely and rebuilt its interface on **Rune**. Because Rune is small, active, and built by a modern Rust team (`anomalyco`, led by Kit Langton, the creators of OpenCode), Strata's authors could file issues and submit pull requests directly to Rune—and get real fixes merged quickly (for example, Wayland drag-and-drop and portal dialog improvements).

### What Rune is, in plain English
Most desktop apps draw their screens in one of three ways:

| Approach | Examples | How it works (plain English) |
| --- | --- | --- |
| **Native OS toolkit wrapper** | **GTK4 (Sharpr today)**, Qt | Your Rust code talks to a big pre-installed C library on Linux. You get standard buttons, menus, file pickers, and desktop integration "for free," but you play by that C library's rules. |
| **Web browser in a box** | Electron, Tauri | Your app is essentially a webpage running inside a bundled browser engine. Easy to style, but heavy on RAM and sluggish with huge local photo libraries. |
| **Custom GPU-drawn Rust UI** | **Rune**, GPUI (Zed), Iced, Slint | Your app talks straight to the graphics card (Vulkan on Linux, Metal on Mac) like a video game engine, drawing every button, text letter, and image itself in pure Rust. |

**Rune (`anomalyco/rune`)** sits in that third category. It is MIT-licensed, written entirely in Rust, and owns its entire drawing pipeline:
- **Graphics:** Uses `wgpu` (Vulkan on Linux) and native Metal on macOS.
- **Text:** Shapes and draws its own text—including a clever dual pipeline that uses crisp pixel-aligned text normally, and switches to **Slug** (a GPU vector-text technique) whenever text is zoomed or animated so it never turns blurry.
- **Animations & Motion:** Built-in spring physics targeting 120 Hz displays.
- **Components:** Ships a neutral, customizable widget kit (`rune-kit`) with semantic design tokens (colors, spacing, radii, typography)—very close to how Sharpr's own `design.md` already thinks about styling.
- **Built-in Headless Mode:** Every Rune app can run with **no screen at all**, render exact PNG screenshots, dump a structured text map of every button and label on screen, and replay scripted clicks and keypresses deterministically.

---

## 2. The Rust + GTK4 Combo: What Works and What Hurts

Sharpr is already a great case study of Rust + GTK4 in the real world. Here is what Sharpr's actual codebase looks like as of December 7, 2026:

- **~55,400 lines of Rust total:**
  - **~25,700 lines (46%) are pure Rust with no GTK at all** — SQLite databases, content fingerprinting, visual search (`llama-server`), real-detail measurement, image decoding/export, duplicate detection, and browse/filter math.
  - **~22,800 lines (41%) are GTK4 UI code** — including a 3,473-line `window.rs`, 2,255-line `filmstrip.rs`, and 2,043-line `sidebar.rs`.
  - **~6,900 lines (13%) are GTK integration tests** (`gtk_tests.rs`).
- Inside that UI code, Sharpr contains **294 `RefCell` wrappers**, **254 `connect_*` signal callbacks**, and **27 custom `ObjectSubclass` definitions**.

Those numbers reveal the exact story of Rust + GTK4.

### Why Rust + GTK4 hurts (The Problems)

1. **Two incompatible worlds colliding (Rust's safety rules vs. GTK's 1990s C object model)**
   Rust wants one clear owner for every piece of data so bugs are caught *before* the app even runs. GTK was designed in C, where widgets point to each other freely and mutate themselves whenever a button is clicked.
   To bridge the two, Rust + GTK4 code has to wrap shared state in `Rc<RefCell<...>>` ("trust me at runtime") and clone handles over and over into callbacks. If two callbacks accidentally modify the same state at the same time, **the app crashes at runtime** instead of the compiler catching it.

2. **Manual plumbing ("imperative spaghetti")**
   In plain GTK4, the UI does not automatically reflect your app's data. Whenever something changes (a folder opens, a search filter is added, a mode switches to Compare), your code must manually remember to update every label, hide/show every bar, disable every shortcut, and check generation numbers so late background tasks don't overwrite the screen. That is why Sharpr's `window.rs` grew past 3,400 lines and why `ui-gtk.md` documents subtle GTK traps (like never removing a list row while it holds keyboard focus, or GTK silently jumps focus to the sidebar and opens a random folder).

3. **Fighting GNOME to look like Sharpr**
   Even after leaving Libadwaita for plain GTK4, you are still styling a complex widget hierarchy through CSS rules, wrestling with system theme bleed-through, and writing verbose `ObjectSubclass` boilerplate whenever you want a widget GTK doesn't have (like Sharpr's `GuideLayer` or the planned Table Mode sorting canvas).

4. **Heavyweight testing setup**
   Because GTK4 expects a real display server and D-Bus session, Sharpr had to build a custom Python wrapper ([`tools/gtk-offscreen.py`](../../tools/gtk-offscreen.py)) that boots a headless copy of GNOME's `mutter` compositor and `dbus-run-session`, forces software rendering (`GSK_RENDERER=cairo`), and runs tests against real wall-clock timing. That works—and is genuinely clever—but it is slower and inherently more prone to timing flakes than a self-contained test engine.

5. **Slow, conservative upstream**
   GTK4 prioritizes stability for the whole GNOME ecosystem. If Sharpr hits a subtle GTK4 Wayland quirk or wants a rendering feature, you work around it in Sharpr—you don't expect GTK upstream to change for you.

### What Rust + GTK4 gets right (The Benefits People Forget)

1. **Rock-solid Linux desktop integration out of the box**
   File pickers, native system Trash (including inside Flatpak sandboxes), clipboard image copy/paste, Wayland/X11 drag-and-drop, fractional HiDPI scaling, keyboard input methods (IME for accents/non-Latin text), high-contrast accessibility, and screen readers all work reliably because GTK *is* the native toolkit on Fedora/GNOME.

2. **Proven performance where Sharpr needs it most**
   GTK4's `GtkListView` virtualizes thousands of filmstrip rows effortlessly (Sharpr splices 6,000 rows in ~11 ms in a *debug* build), and Sharpr already has ~90 battle-tested performance and race-condition fixes baked into its filmstrip and viewer.

3. **Tiny rebuild times and easy Flatpak distribution**
   Because GTK4 is pre-installed as a system library (and pre-bundled in the GNOME Flatpak runtime), Rust only compiles thin bindings—not a whole graphics engine, font shaper, and GPU shader pipeline.

4. **Stability**
   Sharpr's UI code won't break next month because GTK4 decided to rename its core layout API.

---

## 3. Deep Dive: Development Ease with AI Coding Agents

Since Sharpr is built heavily with AI agents (Claude, Codex, Gemini), this is arguably the most important section of the report.

```mermaid
flowchart LR
    subgraph GTK["Current: Rust + GTK4 Agent Loop"]
        G1["Agent edits Rust + CSS"] --> G2["Compile"]
        G2 --> G3["Boot headless Mutter + D-Bus"]
        G3 --> G4["Wait on real timers & GTK events"]
        G4 --> G5["Take screenshot / inspect"]
    end

    subgraph RUNE["With Rune: Agent-Native Loop"]
        R1["Agent edits pure Rust view(state)"] --> R2["Compile"]
        R2 --> R3["Run app headless in-process"]
        R3 --> R4["Step virtual clock + replay clicks"]
        R4 --> R5["Diff element tree + exact PNG"]
    end
```

### Where Rune is dramatically better for AI agents

1. **Declarative pure Rust matches how AI thinks**
   In Rune, a screen is essentially a Rust function: *given the current `State`, return the UI elements (`El`)*.
   - No `Rc<RefCell<...>>` maze.
   - No `glib::clone!` / callback lifetime gymnastics.
   - No 100-line `ObjectSubclass` macro boilerplate just to make a custom widget.
   - No split brain between Rust code and a separate 524-line CSS file (`style.css`) where a misspelled CSS class silently fails at runtime. In Rune, styling tokens are checked by the Rust compiler.
   - Because UI is a function of state, whole classes of GTK bugs (stale widgets left visible after switching modes, focus jumping to a deleted row) simply disappear.

2. **First-class headless verification (Rune's killer feature)**
   In GTK4, verifying a UI change means launching `tools/gtk-offscreen.py`, spinning up `mutter --headless`, rendering with Cairo software fallback (not the real GPU renderer!), and hoping animations/timers settle cleanly.
   In Rune, **every app runs headlessly by design**:
   - An agent can run a single command to launch the app with no display server, send scripted clicks/keys/drags, advance a **virtual clock** (zero timing flakiness!), dump a clean, diffable **text tree of every control and its state** (built on accessibility semantics), and render exact **PNG screenshots**.
   - Agents can verify layout, focus, keyboard navigation, and visual polish in a tight, deterministic loop—far more reliably than `gtk_tests.rs`.

3. **Smaller, self-contained codebase**
   When an agent wants to know how a Rune widget works, the entire framework is plain Rust source code in the Cargo cache that the agent can read directly. With `gtk4-rs`, the actual behavior lives inside compiled C libraries on the OS, and Rust docs often lack the full upstream C documentation due to licensing splits.

### Where Rune is *worse* for AI agents (The Catch)

1. **Almost zero LLM pre-training memory**
   Every frontier model already has deep built-in knowledge of GTK4 and CSS. Rune is so new (late 2026) that models have **little or no training data on its exact APIs**.
   - *Mitigation:* Modern agents in T3 Code can read Rune's source code, `ARCHITECTURE.md`, and `rune-kit` examples directly on disk—and Rune itself ships with an `AGENTS.md` specifically written to guide coding agents. Still, agents will spend extra turns reading Rune's source and adapting when APIs change, at least until the project stabilizes.

2. **Moving target (pre-release churn)**
   Every time you update your pinned Rune commit to pick up a bug fix (say, a Wayland drag-and-drop fix), you risk breaking API changes across your UI. Agents are good at fixing compile errors, but it adds recurring maintenance tax.

3. **Compile-time feedback loop**
   Because Rune compiles a full GPU engine (`wgpu`, `parley`, `harfrust`, `skrifa`, shaders) in Rust, **clean builds are noticeably heavier** than GTK4's thin bindings. Incremental dev builds (and Rune's hot-reload support) help a lot once the cache is warm, so day-to-day agent edits remain fast—but first-time builds in fresh git worktrees (which T3 Code uses for delegated agents) will take longer unless Cargo's build cache is shared.

### Agent-Friendliness Scorecard

| Dimension | Rust + GTK4 | Rust + Rune |
| --- | --- | --- |
| Writing clean, bug-free UI code | **Hard** (`Rc<RefCell>`, callbacks, macros) | **Easy** (declarative Rust, compiler-checked tokens) |
| Keeping styling consistent | **Medium** (separate CSS file, theme leaks) | **Easy** (typed Rust tokens, dark-only by design) |
| Automated visual & interaction testing | **Medium** (headless Mutter + real timers) | **Excellent** (built-in headless tree + PNG + virtual clock) |
| Model's built-in familiarity | **High** (mature, lots of examples) | **Low** (must read Rune source / docs) |
| API stability over 1–2 years | **Very High** | **Low–Medium** (pre-release Git pin) |

---

## 4. Performance & Fitness for Sharpr Specifically

Sharpr is **not** a typical text app or file manager. It is an **image-heavy visual instrument** with four demanding surfaces:
1. **The Filmstrip** — thousands of thumbnails scrolling rapidly without stutter.
2. **The Viewer & Compare** — 4K/8K wallpapers (PNG, JPEG, WebP, JPEG XL, AVIF, HEIC) zoomed smoothly up to 20×, side-by-side or split-screen.
3. **Crop Copy** — interactive 16:9 guide with live zoom/pan over full-resolution images.
4. **The Planned Workbench & Table Mode Sorting Canvas (D50–D56)** — a full-screen, zoomable (5%–400%), pannable dark board with up to 500 image cards, framed piles, crisp labels at any zoom, lasso selection, and dynamic sharpening thumbnails.

### Where Rune shines for Sharpr's performance & UX

- **Table Mode Sorting Canvas would feel native and effortless.**
  In GTK4, building Table Mode requires hand-writing a custom `GtkSnapshot` widget from scratch (your own camera transform, hit-testing, spatial index, drag/drop feedback, keyboard navigation, and accessible tree).
  In Rune, GPU transforms and canvases are first-class citizens:
  - `rune-kit` already includes a **`ZoomPan`** container (cursor-anchored zoom, pan, pinch, fit).
  - High-frequency values like zoom scale and pan offsets use **`Live<f32>`**—updating directly on the GPU without rebuilding the UI tree on every frame, hitting **120 Hz** smoothly.
  - Rune's **Slug GPU text renderer** keeps card labels, badges (`ORIG`, `4K`, `upscaled`), and pile headers razor-sharp while zooming from 5% to 400%, without blurring or stalling.
  - **Linear-light mipmaps** (`rune-image`) scale thumbnails down cleanly without the dark/muddy artifacts common in naive downscaling.

- **Clean color & zero-banding dark UI.**
  Rune supports perceptually uniform colors (Oklab/Oklch), dithering to prevent dark-gradient banding, and wide-gamut / HDR surface upgrades (currently most mature on macOS Metal; Linux Vulkan/Wayland HDR is still evolving across the entire Linux desktop).

- **Predictable frame pacing for animations and overlays.**
  No fighting GTK's layout pass when sidebars slide away for Crop, Compare, or Table Mode.

### Where Rune has REAL performance & technical risks for Sharpr

1. **Large image & texture-atlas memory (CRITICAL to test!)**
   Rune's image system (`rune-image`) packs images into shared GPU texture atlases (e.g., 1024×1024 or 2048×2048 pages). That is fantastic for icons and small thumbnails—**but Sharpr also displays 4K, 8K, and even 33–270 megapixel wallpapers**, plus 500 thumbnails at once in Table Mode.
   - Rune recently had open optimization issues (e.g., Issue #163) where **every image atlas page kept a duplicate CPU copy in RAM alongside the GPU texture**, and rapid scrolling could spike staging memory. Rune's team is actively fixing this, and exposes `GpuMemoryPolicy` to tune `wgpu` memory—but for a wallpaper viewer, **this must be benchmarked with real 4K/8K photos**, not assumed.
   - Also check how easily Sharpr can hand its own decoded RGBA pixel buffers (from `jpegxl-rs`, `turbojpeg`, `webp`, and `glycin` for AVIF/HEIC) straight into Rune textures without re-encoding or duplicating RAM.

2. **Startup time & idle RAM vs. GTK4**
   - Compared to **Electron**, Rune is dramatically smaller and lighter (often 3–4× less RAM).
   - Compared to **GTK4 on Fedora/GNOME**, the difference is much smaller—and can even go either way. On a GNOME desktop, GTK4's shared libraries are already loaded in memory by the desktop itself, whereas a `wgpu`/Vulkan app initializes its own Vulkan device, swapchain, and GPU suballocator (which can reserve 50–150 MB of VRAM/RAM depending on driver and `GpuMemoryPolicy`). Strata's wins over GTK4 were mostly about **UI smoothness, architecture, theme control, and testing**, not beating GTK4 by 10× in RAM.

3. **Software rendering / GPU driver quirks on Linux**
   GTK4 falls back cleanly across Vulkan, OpenGL, and Cairo software rendering on quirky Linux GPU drivers. Rune on Linux relies primarily on `wgpu` + Vulkan (with Mesa Lavapipe as a software fallback). On a modern AMD/NVIDIA Fedora laptop this will usually be fast, but edge cases on Wayland compositors, multi-monitor fractional scaling, or wake-from-sleep GPU resets happen more often in young `wgpu` frameworks than in GTK4.

---

## 5. What Else You Have to Replace If You Drop GTK4

A subtle trap when thinking about "replacing GTK4" is forgetting that Sharpr doesn't just use GTK4 for buttons—it uses **GLib / GIO / GDK / Glycin** (the wider GNOME library stack) for system plumbing.

Good news first: **nearly half of Sharpr (~25,700 lines) is already 100% GTK-free.** Your SQLite databases (`library-index.sqlite`, `tags.sqlite3`, `visual-search.sqlite`), content fingerprinting, buckets logic, visual search (`llama-server`), real-detail estimator, duplicate finder, and export/crop encoders would carry over almost untouched.

Here is what the GTK/GNOME stack *currently* provides that a pure-Rune Sharpr would need replacements for:

| Capability Sharpr uses today | Current GTK/GNOME tool | What a pure-Rune Sharpr would use instead | Risk / Effort |
| --- | --- | --- | --- |
| **Settings storage** (roots, prefs, disabled folders) | `gio::Settings` (GSettings / dconf) | JSON/TOML file in `~/.config/sharpr/` (plus a one-time reader for old dconf keys so user settings aren't lost) | Low — actually cleaner than GSettings |
| **Watching folders for new/moved files** | `gio::FileMonitor` | Rust `notify` crate (inotify on Linux) | Low–Medium — well-proven in Rust |
| **Moving files to System Trash (+ Undo)** | `gio::File::trash` | Rust `trash` crate (or `ashpd` portal in Flatpak) + Sharpr's existing `file_ops::trashes_for` | Medium — must verify Flatpak host-trash parity |
| **Native Folder Picker dialogs** | `gtk4::FileDialog` | Rune's built-in XDG Desktop Portal picker (`open_file` / `pick_folder`) | Low — Rune already wires `xdg-foreign` parent handles |
| **AVIF & HEIC image decoding** | `glycin` (sandboxed GNOME loader) | Either keep `glycin` (without its `gdk4` feature—just raw RGBA bytes) or use pure Rust/C decoders (`libheif`/`dav1d`) | Low if keeping `glycin` headless; Medium if replacing |
| **Clipboard (Copy Image)** | `gdk4::Clipboard` | Rune's clipboard API (needs testing on Wayland for large RGBA image copies) | **Medium–High** — Rune has had Wayland clipboard quirks |
| **Drag & Drop (files into buckets/folders)** | `gtk4::DragSource` / `DropTarget` | Rune's drag/drop API | **Medium–High** — Rune has open Wayland file-drop issues |
| **Wallslæd IPC (`Relink` over D-Bus)** | `gio::DBusConnection` | Rust `zbus` crate | Low — clean pure Rust |
| **Accessibility (High Contrast, screen readers)** | GTK4 native AT-SPI | Rune's built-in AccessKit + `accesskit_unix` | Medium — improving rapidly, less battle-tested than GTK |
| **Flatpak packaging** | GNOME 50 runtime (GTK4 pre-built) | Freedesktop runtime + bundled Vulkan/wgpu crates (`cargo-sources.json`) | Medium — bigger offline vendor manifest & longer Flatpak builds |

---

## 6. Upstream Responsiveness & Long-Term Bet (The "Bus Factor")

Strata highlighted how **active and receptive** the Rune project is to pull requests. That is a real advantage—and also a double-edged sword:

### The Upside of Rune's Ecosystem
- **Fast feedback loop:** When Strata hit a Wayland drag-and-drop or portal dialog issue, they could talk directly to Rune's maintainers, submit a PR, and see it land in days instead of waiting two years for a GTK minor release.
- **Aligned mission:** Rune is backed by Anomaly (`anomalyco`, whose OpenCode repo has 230k+ stars), and Rune itself already has ~9.8k+ stars. It powers Anomaly's own flagship desktop apps, so they have strong motivation to make it fast, polished, and great for AI agents.
- **Cross-platform bonus:** Even though Sharpr is Linux-only today, Rune compiles to macOS, Windows, Linux, and Web if you ever cared later.

### The Risk (Be Clear-Eyed About This)
- **macOS is their first love, Linux is catching up.** Rune has a hand-tuned native Apple Metal backend and CoreGraphics text matching, while Linux runs through `wgpu` + Wayland edge-case patches. Linux support is actively improving *because* projects like Strata are pushing on it—which means **early Linux adopters end up helping debug Linux edge cases**.
- **Pre-release churn & bus factor.** GTK4 is guaranteed to exist and remain stable 10 years from now. Rune is a fast-moving late-2026 startup-backed framework. If Anomaly pivots priorities or rewrites an internal API, a pinned consumer feels the bump immediately.
- **Your own maintenance burden.** Right now, Sharpr has ~55,400 lines of tested code and zero upstream UI emergencies. Moving to a pre-release framework trades "annoying GTK4 boilerplate" for "tracking an upstream framework that changes every week."

---

## 7. Side-by-Side Summary for Sharpr

| Factor | Stay on Plain GTK4 (finish leaving Libadwaita) | Move to Rune (Sharpr Next / V2) |
| --- | --- | --- |
| **Visual design freedom** | **Good** — plain GTK4 + CSS tokens can already look sleek and custom (as Strata v1 proved), though you occasionally fight GTK's defaults. | **Excellent** — pixel-exact custom dark UI, zero theme bleed, crisp zoomed text, smooth springs. |
| **AI agent development ease** | **Medium** — agents know GTK4 well, but `Rc<RefCell>`, callbacks, and `ObjectSubclass` create friction and subtle bugs. | **High (long-term)** — declarative Rust + built-in headless element-tree/PNG testing is a dream for agents, once they read Rune's docs. |
| **Filmstrip & 4K/8K image performance** | **Proven & solid** — already tuned and verified on your real library. | **High potential, unproven for 8K wallpapers** — GPU pipeline is fast, but atlas memory & large RGBA uploads must be benchmarked first. |
| **Table Mode sorting canvas (next big feature)** | **Harder to build** — custom `GtkSnapshot` widget, hand-rolled zoom/pan/hit-test/a11y. | **Natural fit** — built-in `ZoomPan`, `Live<f32>`, Slug crisp text, 120 Hz GPU rendering. |
| **Linux Wayland / Clipboard / DnD / Trash** | **Rock solid** — native platform toolkit. | **Maturing** — portals work, but Wayland DnD & clipboard edge cases are still being actively fixed. |
| **Build speed & Flatpak** | **Fast & easy** — GTK4 comes free in the GNOME runtime. | **Heavier** — slow cold release builds; more crates to vendor for Flatpak. |
| **Long-term stability** | **Very high** — boring, predictable, slow to evolve. | **Uncertain today** — vibrant and receptive, but pre-release with breaking changes. |

---

## 8. Recommended Path Forward (Three Practical Options)

Because Sharpr is right at the doorstep of building Workbenches and the Table Mode sorting canvas (Items 41–50 in [`ROADMAP.md`](../../ROADMAP.md)), the timing for this evaluation is ideal:

### Option A: **The "Proving Spike" First (Recommended)**
Don't guess on paper—and don't commit to a full rewrite before testing the two things that could make or break Rune for Sharpr (**4K/8K image memory** and **Linux/Wayland behavior on your laptop**).
1. **Run a small, throwaway Rune prototype (1–2 days of agent work)** on a separate scratch branch/repo:
   - Load 500 real thumbnails from a copy of your library onto a Rune `ZoomPan` canvas + open a real 4K/8K PNG/JXL wallpaper at 100%–400% zoom.
   - Test Wayland drag-and-drop, copying a full-resolution image to the clipboard, opening a portal folder picker, and running Rune's headless agent test loop on your Fedora laptop.
   - Measure RAM, VRAM, pan/zoom smoothness, and compile time side-by-side against Sharpr's upcoming GTK4 canvas spike (Work Order item 45).
2. **Decide with real numbers on your own machine:**
   - If Rune feels noticeably smoother, keeps RAM under control, and doesn't trip over Wayland clipboard/DnD on Fedora → you have concrete evidence to seriously consider a **Sharpr Next (Rune)** track.
   - If Rune's Wayland quirks, atlas memory, or build times feel too raw right now → you know you made the right call sticking with plain GTK4 for Workbenches, and you can re-check Rune in 6–12 months once it hits a real release.

### Option B: **Stay on Plain GTK4 for Now, Keep the Door Wide Open**
- Finish your planned path: dark-only (item 36), gradually drop Libadwaita (item 37), and build Workbenches + Table Mode in plain GTK4.
- Keep enforcing Sharpr's clean split between **pure-Rust backend services** (already ~46% of the codebase) and **UI code**. Every new Workbench feature (database links, file moves, clustering, labeling) lives in GTK-free Rust anyway—so none of that work is wasted if you switch to Rune later.
- Watch `lgse/strata` over the next 3–6 months to see how their Rune migration holds up in daily Linux use (especially Wayland DnD, clipboard, memory, and upstream churn).

### Option C: **Commit to a Clean "Sharpr Next" on Rune Now**
- Reuse Sharpr's ~25,700 lines of GTK-free Rust core (SQLite index, buckets, visual search, real detail, export/crop math, fingerprinting) and build a brand-new Rune frontend around it—starting with the filmstrip, viewer, and Table Mode canvas in one unified GPU-rendered design.
- **Only choose this if** you actively enjoy being an early adopter, are okay submitting/waiting on upstream fixes for Linux Wayland edge cases, and don't mind absorbing breaking Rune API updates over the next year.

---

## 9. Measured Results (December 8, 2026 — Work Order Item 45)

Both spikes were built in release mode on `gigabyte` and measured on `petabyte` (Fedora 45, AMD Radeon 780M iGPU on Mesa RADV 26.2.8 inside a private headless Mutter Wayland compositor) over the exact same 500 real library images (`.tmp/canvas-spike/images.txt`) and 5 large 53–77 MB Peek images (`.tmp/canvas-spike/large.txt`), following `.tmp/canvas-spike/protocol.md`.

| Metric | Gate | GTK4 (`spike/canvas-gtk`, Radeon Vulkan) | Rune (`spike/canvas-rune`, Radeon Vulkan) |
| --- | --- | --- | --- |
| First full frame (500 cards, warm disk cache) | — | **155 ms** | 2,681 ms |
| Frame work p50 / p95 / max | p95 ≤ 16.6 ms | **1.00 / 1.79 / 13.80 ms** (60 Hz interval p50 16.66 ms) — **Pass** | 8.33 / 9.10 / 18.78 ms (120 Hz interval) — **Pass** |
| Stalls ≥ 50 ms (phases 2–5) | 0 | **0** — **Pass** | **0** — **Pass** |
| Snapshot / draw CPU median (~100 visible) | ≤ 2.5 ms | **0.27 ms** — **Pass** | 0.81 ms — **Pass** |
| LOD 160 → 512 ms median | ≤ 180 ms | **33.5 ms** — **Pass** | 44.0 ms — **Pass** |
| LOD 512 → 1600 ms median | — | **50.3 ms** | 294.3 ms |
| Peak RSS above idle (board, phases 1–5) | ≤ +220 MiB | **+186.1 MiB** (133.7 → 319.9 MiB) — **Pass** | +233.3 MiB (104.0 → 337.3 MiB; +526.3 MiB with Peek) — **Fail** |
| RSS 2 s after leaving board | ≤ +15 MiB | +79.1 MiB (212.8 vs 133.7 MiB) — **Fail** | +94.1 MiB (198.1 vs 104.0 MiB) — **Fail** |
| Release binary size | — | **20.4 MB** (full Sharpr app) | 52.9 MB (spike alone) |
| Clean / incremental build on `gigabyte` | — | ~138 s clean (full Sharpr) | 103.6 s clean / 0.55 s incremental |

**Notes for a future re-check (6–12 months):**
- **GPU & renderer differences on GTK4:** on the AMD Radeon 780M iGPU (Vulkan, matching Rune), GTK4 passed 5 of 6 gates including the 220 MiB board RSS gate (+186.1 MiB). On the NVIDIA RTX 4060 dGPU under Vulkan (`GskVulkanRenderer`), NVIDIA's Vulkan driver mapped GPU memory into RSS (+966 MiB peak), while OpenGL (`GskGLRenderer`) kept RSS to +293 MiB on NVIDIA and +220.0 MiB on Radeon.
- **Post-exit RSS (+79.1 MiB GTK4 vs +94.1 MiB Rune):** both frameworks retained ~80–94 MiB of Vulkan driver / glibc arena memory 2 s after dropping all textures. In the GTK4 spike, `malloc_trim(0)` also ran before the post-`leave()` empty frame flushed GSK's Vulkan texture references; item 49 should trim after the post-leave frame and re-measure.
- **Rune findings:** Rune's 120 Hz pacing and headless agent tooling (`--snap`, `--tree`, `--script`) worked well, and Wayland file drag-out to Nautilus plus the portal folder picker passed on Fedora. However, Rune failed both RSS gates (already +233 MiB before Peek, +526 MiB with Peek), had 4,723 commits in 3 months with breaking API removals, left clipboard copy and inbound drag-in unverified, and would require offline Flatpak vendoring.
- **Decision (December 8, 2026):** **GTK4 locked in** by the user for Workbenches and Table Mode (items 46–50); the Rune spike also failed to launch during the user's manual desktop test. Re-run this protocol in 6–12 months if Rune stabilizes its API, Linux desktop launch/clipboard/DnD, and large-image memory profile.

---

## Sources & Evidence Checked
- **Sharpr codebase & docs:** [`CURRENT_TASKS.md`](../../CURRENT_TASKS.md), [`ROADMAP.md`](../../ROADMAP.md), [`product.md`](../reference/product.md), [`architecture.md`](../reference/architecture.md), [`design.md`](../reference/design.md), [`ui-gtk.md`](../reference/ui-gtk.md), [`workbenches.md`](../reference/workbenches.md), [`strata-design-and-agent-setup.md`](strata-design-and-agent-setup.md), [`Cargo.toml`](../../sharpr/Cargo.toml), and [`gtk-offscreen.py`](../../tools/gtk-offscreen.py).
- **Strata (`lgse/strata`):** PR `#2788` (*"feat!: replace GTK4 interface with Rune"*), Rune parity plan/issues (`#2158`, `#2160`, `#2555`), and historical GTK4 issues (`#1679`, `#1958`, `#2106`, `#2175`).
- **Rune (`anomalyco/rune`):** Architecture & crate docs (`rune`, `rune-core`, `rune-gpu`, `rune-image`, `rune-text`, `rune-kit`), headless agent tooling (`--snap`, `--tree`, `--script`, AccessKit), `ZoomPan` / `Live<T>` / Slug text rendering, `GpuMemoryPolicy`, and Linux/Wayland/atlas issues (`#29`, `#80`, `#142`, `#163`).
