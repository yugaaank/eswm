# BUG-2026-12-16T111507: Floating window moved to another workspace becomes invisible and unclickable

Security impact: NONE

## Problem

Moving a floating window to another workspace (the move-window-to-workspace
keybind, or the shell's window-move command) strands it: after switching to
the target workspace the window is nowhere to be seen and cannot be clicked
or focused by pointer. The window still exists in the window list and still
holds keyboard focus eligibility, it just has no on-screen rectangle.

Expected: a floating window moved to another workspace keeps its geometry
(it lives on the same output, which the move operation already guarantees)
and is visible and interactable as soon as the target workspace is shown.

Reproduction (unit level, the project's fixture seam): create a floating
window, move it to workspace 2, switch workspace focus to 2, then inspect
its target rect and pointer hit-test at its center. The rect is zero-sized,
the render list skips it, and the hit test never returns it. Tiled windows
moved the same way recover, because switching workspaces re-runs the tile
arrangement. Floating windows have no arrangement pass that ever assigns
them a rect again.

## Root Cause Analysis

The move operation resets the moved window's target rect to zero for every
placement mode, on the assumption that the layout pass will rebuild it.
That assumption holds only for tiled windows on the newly active workspace:
the arrangement pass owns tiled rects and ignores floating ones, which keep
the geometry they were spawned or dragged with. Zeroing a floating window's
rect therefore deletes its only rectangle permanently — rendering skips
zero-width windows and pointer hit-testing skips them too, so the window is
present in every list except the visible and clickable ones.

Contributing factor: two existing arrangement tests encode the zero-rect
outcome after a move without distinguishing placement modes, so the
floating case was pinned as intended behavior instead of being questioned.

Risk level: Low

## TDD Fix Plan

1. **RED**: floating window moved to another workspace, then workspace
   switched to it, keeps a non-zero rect and answers pointer hit-tests at
   its center. A companion characterization test confirms a tiled window
   moved the same way regains its rect on switch (already true today).
   **GREEN**: only reset the rect on move for tiler-owned (tiled-placement)
   windows; preserve the rect of floating windows, whose geometry the
   tiler never assigns.
   **verify**: `cargo test --bin eswm moved_to_workspace`

2. **RED**: the older floating-on-inactive-workspace arrangement test must
   assert the preserved rect instead of a zero rect.
   **GREEN**: update that expectation.
   **verify**: `cargo test --bin eswm floating_window_on_inactive_workspace_not_tiled`

**REFACTOR**: none needed; the ownership comment at the reset site is
updated to state the placement rule.

## Acceptance Criteria

- [x] Floating window moved across workspaces stays visible and pointer-hittable after switching to the target workspace
- [x] Tiled window moved across workspaces still re-tiles correctly on switch
- [x] All new tests pass
- [x] Existing tests still pass (`cargo clippy && cargo test && cargo build` — 541 passed, clippy at pre-existing baseline warnings only)
- [x] Live DRM operator UAT: float a window, move it to another workspace, switch there and confirm it is visible and clickable

## Resolution

Fixed 2026-12-16: the move operation now resets the rect only for
tiled-placement windows (arrange-owned); floating windows keep their rect.
RED first: the new floating test failed with a `0,0,0,0` rect while the
tiled characterization passed, confirming the floating-only root cause.
GREEN after the fix; full preflight green. Live DRM operator UAT
PASS_OPERATOR 2026-12-16: floating window moved across workspaces stays
visible and clickable on the target workspace.
