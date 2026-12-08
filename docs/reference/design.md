# Sharpr Design Language

How Sharpr looks and behaves on screen. Read it before any user-facing change, together with `product.md` (what the app is for) and `ui-gtk.md` (how to build it in GTK4). It gathers decisions D26, D27, D40, D45, D46, and D58. Changing a rule here needs the user's approval and a decision-log entry, as for any product decision.

## Direction (D46, D58)

- **Sharpr has its own darkroom-instrument standard, not GNOME's (D58).** GNOME HIG and Libadwaita UI patterns are neither a reference nor a constraint. GTK4 is Sharpr's native rendering and accessibility engine only; interaction design is benchmarked against precision image tools and governed by the seven principles below. Libadwaita is on its way out and stays only until each remaining part has been replaced.
- **Dark only.** Sharpr is a tool for looking at images, on a neutral dark canvas. It has one theme, designed and tested once. High contrast, reduced motion, accessible names, and complete keyboard paths remain required.
- **Gradually, never in one go.** New UI is built from Sharpr components on plain GTK4. UI an agent is already changing moves over at the same time. Replacing what Libadwaita still provides (toasts, dialogs, split views, sheets, rows, the style manager) happens cleanly piece by piece. No gratuitous rewrites, as `AGENTS.md` says.
- **Until a part is replaced, it is styled to match.** A Libadwaita widget that is still in use wears Sharpr's tokens and geometry, so the window never looks half and half.

## Principles

1. **Images first.** The canvas gets the space. Controls sit under or beside the images, never in a floating dock over them. The only things over an image are the corner readout, the key hints in crop, and guides the user turns on.
2. **A precise instrument.** One monospace face, square corners, hairlines, numbers that line up. Technical values (resolution, counts, sizes, formats) are shown exactly.
3. **Quiet until needed.** Only resolution with format and bucket membership are always visible (principle 6, D18). The rest shows on hover, when pinned, or in context. **Menus hide** any action ruled out by scope, file location, or selection count; **toolbars dim** temporarily unavailable controls (with an explanatory tooltip) so bars never reflow. For example, Compare hides the candidate strip when only two images are left (D45), and `Send Home…` appears only for an eligible Workbench image (D58).
4. **Actions sit next to what they affect.** Each control sits beside the thing it acts on, centred on the axis it belongs to, so the eye and the pointer travel little. Compare's Keep buttons are mirrored on the centre line (D45).
5. **The keys are part of the interface.** A shortcut is shown on the control it triggers (`← Keep Left`), not in a separate legend. Every task can be done from the keyboard.
6. **Honest state.** Loading, empty, failed and not indexed yet each look different. A failure shows where it happened, for example inside the image it concerns. It is never shown as an empty result.
7. **Sharp, not decorated.** No glow, gradients or heavy shadows. A hairline or a slightly lighter surface separates things.

## Tokens

The tokens live in `sharpr/data/style.css`. New CSS uses token names, never colour literals; only the token block holds raw values. Today some values are still literals or Libadwaita variables (`--accent-color`, `--window-fg-color`, `--error-color`); they move into tokens when their area is changed.

### Colour

| Token | Value | Use |
| --- | --- | --- |
| `--sharpr-canvas-bg` | `#1c1c1e` | Behind images: viewer, Compare, crop |
| `--sharpr-canvas-fg` | white | Text drawn on the canvas |
| `--sharpr-osd-bg`, `--sharpr-osd-line` | `rgba(16, 16, 18, 0.84)`, inset hairline `rgba(255,255,255,0.08)` | Readout card, captions, key hints, anything over an image |
| `--sharpr-text`, `-2`, `-3` | white at 0.92 / 0.70 / 0.60 | Main, secondary and dim text over images. Chrome on the window background uses `alpha(currentColor, …)` until Sharpr is dark only (item 36) |
| `--sharpr-hairline` | `alpha(currentColor, 0.10)` | Under bars, between panes |
| `--sharpr-hover`, `--sharpr-press` | `alpha(currentColor, 0.06)` / `0.12` | List rows, flat buttons |
| `--sharpr-accent`, `-bg`, `-fg` | Libadwaita's accent, for now (aliases) | Selection, current item, chips, the marked value |
| `--sharpr-focus` | `--sharpr-accent` | The 1 px keyboard-focus outline (2 px high-contrast accent in high contrast) |
| `--sharpr-pill-bg` | `rgba(0, 0, 0, 0.55)` | Small pills over images: filmstrip index, Compare halves |
| `--sharpr-hint-bg` | `rgba(16, 16, 18, 0.72)` | Floating key hints over the canvas |
| `--sharpr-warning` | `#f0a83a` | The below-4K hint and other cautions |
| `--sharpr-error` | Libadwaita's error colour, for now (alias) | Negative chips, failures, error empty states |
| `--sharpr-hc-bg`, `--sharpr-hc-fg` | black, white | High-contrast surfaces and text; no other colour literals in high-contrast rules |
| Bucket colours | `palette.rs` | A bucket's own colour, its dots and pills |

Still to define as tokens: the window and sidebar surfaces, and success. When Libadwaita's accent and error colours go, only the `--sharpr-accent` and `--sharpr-error` aliases change. Sharpr forces the dark scheme at start (`look::force_dark`) and reverts any later light preference; high contrast is still followed.

### Shape and size

- **Corners:** `--sharpr-radius` 4 px for buttons, entries, rows, cells, square window controls (hairline on hover), and the readout. Chips use 3 px. Popovers use 8 px.
- **Spacing:** a 2 px step, used mostly at 2, 4, 6, 8 and 12 px. Tight is the default.
- **Heights:** top bars 42 px, with one hairline running straight across every column. Buttons 26 px. Chips 22 px. Sidebar rows 24 px, menu rows 26 px, picker rows 28–34 px, sheet rows 40 px.
- **Smallest window:** 1024 × 600 logical pixels. Every screen must work at that size.

### Type

- **One face: JetBrains Mono**, bundled (`sharpr/data/fonts/`, `ui/fonts.rs`), for the whole interface (`.sharpr-mono-all`, 0.94 em).
- **Sizes:** 13 px body and sidebar, 12 px readout and chips, 11 px captions, key hints and section headings, 10 px tags such as "Below 4K".
- **Weights:** 500 for chips, 600–700 for short emphasis. Section headings are 11 px, slightly spaced (0.06 em) and dimmed.
- **Writing:** sentence case and few words. Numbers are shown exactly ("3840×2160", "12 remaining"). Labels name what will happen ("Keep Left", "Save Copy").

### Motion

Appearing takes 250 ms ease-out; fading when idle takes 600 ms ease-in. Nothing moves to show off, and motion follows the desktop's reduce-animation setting.

## Components

Each pattern lists where it lives today. Build new UI from these. If a pattern is missing, add it here with the user's approval rather than inventing a one-off.

| Component | What it is | Today |
| --- | --- | --- |
| **Top bar** | One flat 42 px bar per column, hairline below: an empty bar over the sidebar; the sidebar toggle, `Table Alt+T` entry, and Sort and Filter over the filmstrip; search centred over the viewer. Modes (Table, Compare, Replace, Crop) swap their controls into the viewer's bar (D28, D58) with a 1 px accent hairline, a dim mode word + source identity while the sidebar is hidden, and `Done Esc` (or `Save Copy Enter`) last before chrome | `headerbar.sharpr-top`, `ui/window/mode_header.rs` |
| **Selection strip** | A 26 px footer at the base of the filmstrip shown only when 2+ images are explicitly selected (`N selected · Compare · Table · Esc`), keeping headers and the viewer canvas completely stationary (D58) | `.sharpr-selection-strip`, `ui/filmstrip.rs` |
| **Sidebar** | Narrow and tight, for jumping rather than reading: 24 px rows, unified dim 11 px section headings (never bold) with at most one 20 px trailing icon button, aligned filled symbolic row icons, counts in the mono caption, a dim hint line for an empty or unreadable section | `.sharpr-sidebar`, `.sharpr-section-heading`, `.sharpr-sidebar-hint`, `ui/sidebar.rs` |
| **Empty state** | A scoped monospace line at the top of the filmstrip that names the place and says what to do (`No images in Wallpapers`, `Vestrahorn is empty · files saved into its folders appear here`); loading, failed reads and a missing index are distinct states, never an empty result | `.sharpr-empty-state`, `filmstrip::EmptyState` |
| **Filmstrip cell** | A thumbnail with a faint tile while loading, the selection as a 2 px accent outline, small index and bucket pills | `.sharpr-filmstrip`, `.multi-selected`, `.sharpr-thumbnail-loading` |
| **Readout card** | The corner pill on the canvas: one line (resolution · format, Below 4K, buckets) that shows while the pointer moves and expands into Info on hover; click or Ctrl+I pins it (D18) | `.metadata-osd`, `ui/metadata_chip.rs` |
| **Chip** | A small square-cornered tag in the mono face, tinted with the accent (negative: the error colour), with × to remove; its label can turn back into text | `.sharpr-filter-chip`, Rename's extension chip |
| **Menu** | A compact popover menu: 26 px rows, 4 px padding, ordered Look → Judge/Make → Keep → Work → File → Remove | `popover.menu` |
| **Picker** | A popover for a quick choice (bucket, folder, Table Arrange/Pile), dismissed by clicking away | `popover.sharpr-picker` |
| **Sheet** | A focused editing surface in the main window with its own close control, focus containment, and Escape (Rename, D40; Keys Sheet; Send to Work; Send Home; Preferences; Export). Host sheets have a bar with the dim mode word and `Close Esc`, and Enter submits the default button | `.sharpr-sheet`, `ui/sheet_host.rs`, `ui/window/rename_sheet.rs`, `ui/keys_sheet.rs`, `workbench_sidebar::sheet` |
| **Keys sheet** | A mode-aware, instant-filterable monospace keyboard reference driven by `ui/keys.rs`, opening directly on the active mode's section and replacing `AdwShortcutsDialog` (D58) | `ui/keys.rs`, `ui/keys_sheet.rs` |
| **Peek HUD** | An accessible on-image bottom bar during Table Peek combining filename, dimensions, zoom pills (`Fit 100 200 400`), step buttons, and `Esc` close (D58) | `ui/table_page.rs`, `ui/table/canvas.rs` |
| **Key hints** | A line of keys floating at the bottom of the canvas, only where keys aren't shown on controls (crop zoom/pan/drag) | `.sharpr-keys`, `.sharpr-keys-osd` |
| **Key cap** | A key in a small hairline box, in the mono face, on the control it triggers (Linux notation: `Ctrl+⇧C` on compact caps, `Ctrl+Shift+C` in prose) | `look::keycap`, `.sharpr-keycap`, `ui/keys.rs` |
| **Action with its key** | A button whose label carries its key cap (`← Keep Left`); the main decision on a screen is the clearest button | Compare's Keep bar (D45), Flip's Space, Table controls |
| **Caption** | An image's name and facts on the OSD surface in its outer canvas corner, not targetable, so pan and zoom pass through; a value that is better than the other image's is marked in the accent | `.sharpr-compare-caption` |
| **Candidate strip** | A centred horizontal thumbnail row, current items marked L/R, with the remaining count beside it; hovering or focusing a thumbnail shows its L and R halves, and L/R pick from the keyboard | `ui/compare_page/candidates.rs` (D29, D45) |
| **Status line** | One quiet line under the bar that says what a search or scan did and how much it covered (principle 5) | Search status |
| **Receipt line** | A sharp 4 px monospace notice at the viewer bottom edge with up to two keyed actions (e.g., `Open Ctrl+⇧O` and `Undo Ctrl+Z`), live Browse `Ctrl+Z` while visible, and inline progress/cancel for background jobs; replaces Libadwaita toasts (D46, D58) | `ui/receipt.rs` |
| **Confirmation** | States the effect and names what is affected before anything destructive | Libadwaita alert dialogs, to be replaced (D46) |

## Layout

- **The columns are sidebar | filmstrip | viewer.** The filmstrip and the large viewer are the heart of Sharpr. Every other screen sits around them, never instead of them.
- **Modes take over the viewer, not the window.** Table, Compare, Replace, and Crop use the viewer's area and its top bar (with a 1 px accent bottom hairline while active). Leaving a mode puts everything back as it was.
- **Controls under the canvas centre on what they serve.** Per-image details sit on their image. Shared actions sit on the centre line (D45).
- **Floating surfaces are small:** the readout, key hints, popovers and sheets. Nothing covers the middle of an image unless the user asked for it.
- **The canvas is neutral.** Image colours must never be tinted by the interface.

## Before handing back UI work

- Build it from the components above, with tokens rather than new colour literals, and in the mono face.
- Take off-screen screenshots (`tools/gtk-offscreen.py`) at 1024 × 600 and at a wide size, with high contrast on and off, and look at them yourself before showing the user.
- Check the keyboard path. Give every icon-only control an accessible name or tooltip.
- If the work needs a pattern this file lacks, propose it to the user, then add it here with the decision.
