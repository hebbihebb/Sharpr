# Sharpr Design Language

How Sharpr looks and behaves on screen. Read it before any user-facing change, together with `product.md` (what the app is for) and `ui-gtk.md` (how to build it in GTK4). It gathers decisions D26, D27, D40, D45, D46, and D58. Changing a rule here needs the user's approval and a decision-log entry, as for any product decision.

## Direction (D46, D58)

- **Sharpr has its own darkroom-instrument standard, not GNOME's (D58).** GNOME HIG and Libadwaita UI patterns are neither a reference nor a constraint. GTK4 (4.20+) is Sharpr's native rendering and accessibility engine; interaction design is benchmarked against precision image tools and governed by the seven principles below. Libadwaita has been completely removed (D46, item 37).
- **Dark only.** Sharpr is a tool for looking at images, on a neutral dark canvas. It has one theme, designed and tested once. High contrast (`gtk-interface-contrast`, `HighContrast` theme, or `SHARPR_HIGH_CONTRAST=1`), reduced motion, accessible names, and complete keyboard paths remain required.
- **Self-contained components.** Every window chrome element, collapsible split pane (`ui/split_view.rs`), modal sheet (`ui/sheet_host.rs`, `ui/sheets.rs`), menu/picker, and surface token is owned by Sharpr on plain GTK4.

## Principles

1. **Images first.** The canvas gets the space. Controls sit under or beside the images, never in a floating dock over them. The only things over an image are the corner readout, the key hints in crop, and guides the user turns on.
2. **A precise instrument.** One monospace face, square corners, hairlines, numbers that line up. Technical values (resolution, counts, sizes, formats) are shown exactly.
3. **Quiet until needed.** Only resolution with format and bench membership are always visible (principle 6, D18). The rest shows on hover, when pinned, or in context. **Menus hide** any action ruled out by scope, file location, or selection count; **toolbars dim** temporarily unavailable controls (with an explanatory tooltip) so bars never reflow. For example, Compare hides the candidate strip when only two images are left (D45), and Review's **Save kept** counts only what is kept.
4. **Actions sit next to what they affect.** Each control sits beside the thing it acts on, centred on the axis it belongs to, so the eye and the pointer travel little. Compare's Keep buttons are mirrored on the centre line (D45).
5. **The keys are part of the interface.** A shortcut is shown on the control it triggers (`← Keep Left`), not in a separate legend. Every task can be done from the keyboard.
6. **Honest state.** Loading, empty, failed and not indexed yet each look different. A failure shows where it happened, for example inside the image it concerns. It is never shown as an empty result.
7. **Sharp, not decorated.** No glow, gradients or heavy shadows. A hairline or a slightly lighter surface separates things.

## Tokens

The tokens live in `sharpr/data/style.css`. New CSS uses token names, never colour literals; only the token block holds raw values. No Libadwaita CSS variables exist in Sharpr.

### Colour

| Token | Value | Use |
| --- | --- | --- |
| `--sharpr-bg`, `--sharpr-sidebar-bg` | `#1e1e20`, `#222225` | Main window and sidebar chrome |
| `--sharpr-surface`, `-2`, `-hover`, `-active` | `#252528` / `#2e2e32` / `#36363b` / `#3f3f46` | Elevated sheets, popovers, controls, pressed states |
| `--sharpr-canvas-bg`, `--sharpr-canvas-fg` | `#1c1c1e`, `#ffffff` | Behind images: viewer, Compare, crop |
| `--sharpr-osd-bg`, `--sharpr-osd-line` | `rgba(16, 16, 18, 0.86)`, inset hairline `rgba(255,255,255,0.10)` | Readout card, captions, key hints, anything over an image |
| `--sharpr-text`, `-2`, `-3` | white at 0.92 / 0.70 / 0.56 | Main, secondary, and dim text |
| `--sharpr-hairline`, `-strong` | white at 0.11 / 0.24 | Under bars, between panes, card/popover/control edges |
| `--sharpr-hover`, `--sharpr-press` | white at 0.06 / 0.12 | List rows, flat buttons |
| `--sharpr-accent`, `-bg`, `-fg` | `#62a0ea` / `#3584e4` / `#ffffff` | Selection outline, active toggle, switches, sliders, checks, focus outline |
| `--sharpr-action-bg`, `-hover`, `-fg` | `#2161a8` / `#266bb3` / `#ffffff`; high contrast `#7dcfff` / `#a6deff` / `#000000` | Anything with text on an accent fill: suggested actions, selected text, Compare's side labels. At least 4.5∶1, checked by a test |
| `--sharpr-focus` | `--sharpr-accent` | The 1 px keyboard-focus outline (2 px `--sharpr-hc-accent` in high contrast) |
| `--sharpr-pill-bg` | `rgba(0, 0, 0, 0.58)` | Small pills over images: filmstrip index, Compare halves |
| `--sharpr-hint-bg` | `rgba(16, 16, 18, 0.76)` | Floating key hints over the canvas |
| `--sharpr-warning`, `--sharpr-success` | `#f0a83a`, `#57e389` | Below-4K cautions; Keep markers |
| `--sharpr-error`, `-bg`, `-hover`, `-fg` | `#ff7b63` / `#c01c28` / `#d42633` / `#ffffff` | Negative chips, destructive actions, errors |
| `--sharpr-hc-bg`, `-fg`, `-accent` | `#000000`, `#ffffff`, `#7dcfff` | High-contrast surfaces, text, borders, and focus |
| Bench colours | `palette.rs` | A bench's own colour, its swatches, dots and pills |

Sharpr forces GTK's dark interface colour scheme at start (`look::force_dark`, `gtk-interface-color-scheme`) and reverts any later light preference; high contrast is followed dynamically via `look::is_high_contrast()`.

### Shape and size

- **Corners:** `--sharpr-radius` 4 px uniformly for buttons, entries, switches, rows, cells, popovers, sheets, square window controls (hairline on hover), and the readout. Chips and radio/check boxes use `--sharpr-radius-sm` (3 px). Popovers are arrow-free (`set_has_arrow(false)`).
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
| **Top bar** | One flat 42 px bar per column, hairline below: an empty bar over the sidebar; the sidebar toggle, `Table Alt+T` entry, and Sort and Filter over the filmstrip; an uncluttered viewer bar with a compact search icon button (and a centred active-filter pill only when filtered with search dismissed). Modes (Table, Compare, Replace, Edit, Review) swap their controls into the viewer's bar (D28, D58) with a 1 px accent hairline, a dim mode word + source identity while the sidebar is hidden, and `Done Esc` last before chrome | `headerbar.sharpr-top`, `.sharpr-active-search-pill`, `ui/window/mode_header.rs` |
| **Search overlay** | On-demand floating search card centred at the top of the viewer (`Ctrl+F`, `/`, type-anywhere, or headerbar search button), holding the search entry, Whole library toggle, wrapping filter chips, word suggestions, and visual-search status without shifting layout; `Esc` hides it and restores focus while leaving an active filter visible as the headerbar pill | `.sharpr-search-overlay`, `ui/window.rs`, `ui/window/search_controller.rs` |
| **Selection bar** | A 26 px footer at the base of the filmstrip shown while images are explicitly selected (`N selected`, then Upscale, Export and Compare with the count, and `Esc`), keeping headers and the viewer canvas completely stationary (D58, D70) | `.sharpr-selection-strip`, `ui/filmstrip.rs` |
| **Sidebar** | Drag-resizable (180–420 px, default 230 px, persisted in `sidebar-width`, also from the keyboard on its focused edge) and collapsible (`F9`); docked where it leaves the viewer 768 px, otherwise a flat overlay above the scrim that holds the focus. One unified vertical scroll across Folders, Searches and Benches (benches are one flat list): 24 px rows, compact 14 px disclosure rail with 1 px vertical tree guides and 8 px-per-level child indent, unified dim 11 px section headings (never bold) with at most one 20 px trailing icon button, aligned 14 px filled symbolic row icons, counts in the mono caption, a dim hint line for an empty or unreadable section | `.sharpr-sidebar`, `.sharpr-split-handle`, `.sharpr-tree-guide`, `.sharpr-section-heading`, `ui/sidebar.rs`, `ui/split_view.rs` |
| **Empty state** | A scoped monospace line at the top of the filmstrip that names the place and says what to do (`No images in Wallpapers`, `Lakes is empty · drag images here`); loading, failed reads and a missing index are distinct states, never an empty result | `.sharpr-empty-state`, `filmstrip::EmptyState` |
| **Filmstrip cell** | A thumbnail with a faint tile while loading, the selection as a 2 px accent outline, small index and bench pills | `.sharpr-filmstrip`, `.multi-selected`, `.sharpr-thumbnail-loading` |
| **Readout card** | The corner pill on the canvas: one line (resolution · format, Below 4K, benches) that shows while the pointer moves and expands into Info on hover; click or Ctrl+I pins it (D18) | `.metadata-osd`, `ui/metadata_chip.rs` |
| **Chip** | A small square-cornered tag in the mono face, tinted with the accent (negative: the error colour), with × to remove; its label can turn back into text | `.sharpr-filter-chip`, Rename's extension chip |
| **Menu** | A compact arrow-free popover menu: 26 px rows, 4 px padding, ordered Look → Edit → Keep → File → Remove | `popover.menu` |
| **Picker** | An arrow-free floating popover for a quick choice (bench, folder, Table Save/Rename Pile), dismissed by clicking away | `popover.sharpr-picker` |
| **Sheet** | Every modal screen in Sharpr (Preferences, Library Overview, Find Copies, Export, Rename, New/Rename/Color Bench, Save Search, Link as Version, Help, User Guide, About, Keys Sheet, Replace summary, Tag offers) lives in the stacked in-window `SheetHost` with a 42 px uppercase title bar + `Close Esc`, full-width hairline footer, Tab containment, default Enter button, Escape dismissal, and focus restoration | `.sharpr-sheet`, `ui/sheet_host.rs`, `ui/sheets.rs` |
| **Keys sheet** | A mode-aware, instant-filterable monospace keyboard reference driven by `ui/keys.rs`, opening directly on the active mode's section (D58) | `ui/keys.rs`, `ui/keys_sheet.rs` |
| **Peek HUD** | An accessible on-image bottom bar during Table Peek combining filename, dimensions, zoom pills (`Fit 100 200 400`), step buttons, and `Esc` close (D58) | `ui/table_page.rs`, `ui/table/canvas.rs` |
| **Key hints** | A line of keys floating at the bottom of the canvas, only where keys aren't shown on controls | `.sharpr-keys`, `.sharpr-keys-osd` |
| **Key cap** | A key in a small hairline box, in the mono face, on the control it triggers (Linux notation: `Ctrl+⇧C` on compact caps, `Ctrl+Shift+C` in prose) | `look::keycap`, `.sharpr-keycap`, `ui/keys.rs` |
| **Action with its key** | A button whose label carries its key cap (`← Keep Left`); the main decision on a screen is the clearest button | Compare's Keep bar (D45), Flip's Space, Table controls |
| **Caption** | An image's name and facts on the OSD surface in its outer canvas corner, not targetable, so pan and zoom pass through; a value that is better than the other image's is marked in the accent | `.sharpr-compare-caption` |
| **Version row** | The row under the picture in Edit: the original, what is in the folder, then every other version, each a captioned thumbnail. Clicking one shows it; `New` in the accent colour means not decided yet. Files can be dropped on it (D70) | `ui/edit_mode/versions.rs` |
| **Edit panel** | Groups with an 11 px heading beside the picture: Shape, Light and colour, AI on your server, Another program. The big button at the foot says what it will do, with one line under it | `ui/edit_mode.rs`, `ui/edit_mode/` |
| **Candidate strip** | A centred horizontal thumbnail row, current items marked L/R, with the remaining count beside it; hovering or focusing a thumbnail shows its L and R halves, and L/R pick from the keyboard | `ui/compare_page/candidates.rs` (D29, D45) |
| **Status line** | One quiet line under the bar that says what a search or scan did and how much it covered (principle 5) | Search status |
| **Receipt line** | A sharp 4 px monospace notice at the viewer bottom edge with up to two keyed actions (e.g., `Open Ctrl+⇧O` and `Undo Ctrl+Z`), live Browse `Ctrl+Z` while visible, and inline progress/cancel for background jobs (D46, D58) | `ui/receipt.rs` |
| **Confirmation** | Stacked in-window confirmation card (`sheets::push_confirm`) stating the effect and naming affected items before destructive actions; Escape cancels and returns focus to the underlying sheet or opener | `ui/sheets.rs` |

## Layout

- **The columns are sidebar | filmstrip | viewer.** The filmstrip and the large viewer are the heart of Sharpr. Every other screen sits around them, never instead of them.
- **Modes take over the viewer, not the window.** Table, Compare, Replace, Edit and Review use the viewer's area and its top bar (with a 1 px accent bottom hairline while active). Leaving a mode puts everything back as it was.
- **Controls under the canvas centre on what they serve.** Per-image details sit on their image. Shared actions sit on the centre line (D45).
- **Floating surfaces are small:** the readout, key hints, popovers and sheets. Nothing covers the middle of an image unless the user asked for it.
- **The canvas is neutral.** Image colours must never be tinted by the interface.

## Before handing back UI work

- Build it from the components above, with tokens rather than new colour literals, and in the mono face.
- Take off-screen screenshots (`tools/gtk-offscreen.py`) at 1024 × 600 and at a wide size, with high contrast on and off, and look at them yourself before showing the user.
- Check the keyboard path. Give every icon-only control an accessible name or tooltip.
- If the work needs a pattern this file lacks, propose it to the user, then add it here with the decision.
