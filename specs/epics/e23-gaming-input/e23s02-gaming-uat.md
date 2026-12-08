# e23s02 — Gaming UAT and capture polish

**id:** e23s02
**title:** Gaming UAT and capture polish
**type:** feat
**risk:** P3
**context:** domain
**maturity:** 3 (Countable)
**bcps:** 3
**delta:** MODIFIED
**status:** completed

## 1. Summary

Operator validation of e23s01 on real games (Lutris native/Wine
Wayland titles, a confined-pointer app), plus polish found along
the way: cursor_position_hint commits, lock during drags,
multi-monitor warp sanity, and the XWayland question answered
with evidence (which of the operator's Lutris titles are X11-only
and therefore still need gamescope or the big XWayland epic).

## 2. Scope

- UAT rows from e23s01 §18 run on hardware; fix-forward small
  defects (hint handling, warp targeting with fractional scale,
  confined region with CSD offsets).
- Pointer-lock auto-focus (e23s02t3): acquiring the lock focuses
  the locked window's WM focus and wl_keyboard, so the game gets
  keys immediately; unlocking does not move focus.
- Decision record: XWayland epic or gamescope-nesting guidance
  for X11-only titles, based on which titles still fail.

## 3. Out of scope

XWayland implementation itself, virtual pointer/keyboard
protocols, tearing/FIFO presentation work.

## Decision record (2026-12-08, operator)

UAT titles were native/Wine-Wayland and passed (§18 PASS_OPERATOR,
recorded in e23s01). For X11-only titles: run them **nested under
gamescope** (gamescope provides its own XWayland). eswm does not
implement XWayland in e23; a native XWayland epic remains unscoped
future work, to be scoped if/when X11-only titles become a need
rather than a workaround. This closes e23s02t2 with no fix-forward
polish outstanding — everything UAT touched already worked.

## 18. Verification

Operator-run: each Lutris title tried (native + Wine Wayland),
mouse-look smooth, unlock clean, kill-while-locked recovery,
confined app borders respected. Results recorded in the story
spec §18 table by the operator.
