# Current Tasks

## Active: planning the Workbench evolution

**Branch:** `docs/next-evolution` (docs only, no code). **Lead:** Claude Opus 5.5 in T3 Code, with Gemini 4 Neon (interaction design, canvas prototype) and GPT-6.2 Sol (systems and feasibility, plan critique).

**State (December 7, 2026):** the user accepted the direction (Workbenches in `~/Pictures/Work/` plus a zoomable sorting canvas), answered the open questions, and called the canvas design "really impressive". The canvas spec and prototype are being revised with the user's notes (Ctrl+drag pans anywhere, Auto-Group and Explode, Send to Work into `Work/<image>/originals/`, winner named original stem plus suffix).

**Next:**
1. Write the accepted design into `docs/reference/workbenches.md`, add the decisions to `product.md`, and put the milestones in the `ROADMAP.md` Work Order.
2. The user accepts the docs branch; merge into `main`.
3. First build items: baselines (B0), then the SQLite advisory and glycin test failures, so `./check.sh` is green before any feature work.

## Recently accepted and merged

November 25: Real detail (D48, item 39) and Replace with upgrade (D49, item 40), with review fixes (`1e92746`..`e1aa973`); merged, pushed to `origin/main`, deployed natively; Wallslæd `Relink` merged and installed. Details in `docs/archive/history.md`.
