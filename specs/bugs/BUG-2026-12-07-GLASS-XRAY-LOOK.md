# BUG-2026-12-07-GLASS-XRAY-LOOK: transparent terminals follow xray

## Report (operator, live session)

"the transparent terminal windows are following xray" — through a
transparent terminal, other windows behind it are invisible; only
the wallpaper shows through the glass.

## Root cause

The shared backdrop snapshot excludes every frosted window from
its sources (a frosted window must never sample its own content —
self-ghosting, e18s02). Since e22 made *all* apps eligible for
glass (fa18f4e) on top of the user's dimmed-inactive config, every
window is excluded, so the shared snapshot contains only
wallpaper/layers. Through any translucent window the backdrop is
therefore wallpaper-only: xray by accident, not by config
(`glass.xray` is false).

A single shared snapshot cannot express "everything below *this*
window" per window. The fix is a per-window backdrop for windows
that actually overlap another window: render the below-stack
(excluding self) into that window's own downscaled cache, keyed
by the below-stack `BackdropKey`, blurred with the same two
shared passes. Non-overlapping windows keep the shared snapshot.

## Fix

- `udev.rs`: per-window cache (`HashMap<WindowId, PerWindowBackdrop>`)
  in `UdevData`, pruned to placed windows each frame.
- Composite: if any window below this one in stack order overlaps
  its (titlebar-expanded) rect, build/refresh its private backdrop
  from those below surfaces only; else shared snapshot as today.
- Xray windows keep the layers-only shared snapshot.

## Verify

- Pure tests for overlap/below-stack selection.
- Operator UAT: transparent terminal over another window shows
  that window blurred through the glass; terminal over bare
  wallpaper unchanged; no self-ghost doubling.
