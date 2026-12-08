# e23s01 — Relative pointer + pointer constraints core

**id:** e23s01
**title:** Relative pointer + pointer constraints core
**type:** feat
**risk:** P2
**context:** domain
**maturity:** 3 (Countable)
**bcps:** 6
**delta:** ADDED
**status:** completed

## 1. Summary

Advertise `zwp_relative_pointer_manager_v1` and
`zwp_pointer_constraints_v1`; implement lock/confine lifecycle in
the pointer motion path: relative deltas to the locked/confined
surface, cursor hidden while locked, pointer warped back to the
lock point, confinement clamped to the constraint region.

## 2. Problem

Operator: "when i launch games from lutris, my cursor doesn't
move in it". Mouse-look games (native Wayland, Wine Wayland
driver) request a locked pointer + relative motion; eswm
advertises neither protocol (confirmed by grep — only docs list
them as future work), so the game never receives motion deltas
and the camera/cursor freezes. Absolute motion alone cannot
drive a locked pointer.

## 3. Goal

- Both globals advertised (v1); a test client can bind them.
- Locked pointer: cursor hidden, pointer warped to the lock
  point (hint if committed, else region center, else current),
  absolute motion suppressed, relative deltas delivered.
- Confined pointer: location clamped to the region (surface-
  local → screen), relative deltas delivered alongside absolute.
- Unlock/destroy restores cursor and absolute motion; no stuck
  states if the surface dies while locked.

## 4. Scope

- `main.rs`: `RelativePointerManagerState` +
  `PointerConstraintsState` fields (new_state pattern),
  `delegate_relative_pointer!` + `delegate_pointer_constraints!`,
  `PointerConstraintsHandler` impl (activate on create when the
  surface holds pointer focus; record lock surface + warp point;
  hide cursor via udev cursor fields).
- `udev.rs` PointerMotion: locked path (relative_motion + warp
  back, skip absolute), confined path (clamp + relative_motion),
  deactivation detection (restore cursor, clear lock state).
- Pure helpers: `lock_warp_point`, `clamp_point_to_region`
  (+ tests). Region screen rect derives from the window's visual
  rect + surface-local region offset (xdg_offset applied).
- Cursor restore sets `CursorImageStatus::default_named()`;
  client shape requests resume via the existing seat callback.

## 5. Out of scope

XWayland (deliberate omission, separate epic-sized work),
virtual keyboard/pointer protocols, pointer gestures protocol
changes, gamescope nesting.

## 6. Dependencies

- smithay 0.7: `RelativePointerManagerState::new`,
  `PointerConstraintsState::new`, `PointerHandle::relative_motion`,
  `with_pointer_constraint` — all verified present.
- Existing cursor-hide path (`CursorRenderDecision::Hidden`)
  already renders no cursor when hidden.

## 7. Zoom-out

- **`main.rs` constraint handler** — purpose: lifecycle (create,
  hint, deactivate). Contracts: locked surface recorded before
  warp; hiding cursor never strands it (motion path re-checks
  active state every event).
- **`udev.rs` motion path** — purpose: per-event lock/confine
  enforcement. Contracts: unlocked motion bit-identical to today;
  warp write-back keeps `pointer_location` at the lock point so
  hit-testing stays sane.

## 8. Requirements

#### ADDED: Games can lock the pointer and read raw motion
**After:** A client locking its pointer gets relative deltas,
hidden cursor, no absolute drift; unlocking restores normal
pointer behavior immediately.

## 18. Verification (operator UAT, live DRM)

| # | Check | Pass |
|---|-------|------|
| 1 | Lutris/native FPS: mouse-look turns camera smoothly, cursor invisible in-game | PASS_OPERATOR |
| 2 | Esc/Alt-Tab or game menu unlocks: cursor reappears where locked, desktop usable | PASS_OPERATOR |
| 3 | Confined-pointer app (e.g. VM viewer): cursor stops at windowAscii borders, no escape | PASS_OPERATOR |
| 4 | Closing the game while locked (kill) does not strand hidden cursor on desktop | PASS_OPERATOR |
| 5 | Normal desktop pointer behavior unchanged (hover shapes, drags) | PASS_OPERATOR |
