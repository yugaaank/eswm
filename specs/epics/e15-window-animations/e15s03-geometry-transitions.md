# e15s03 — Geometry transitions: maximize, fullscreen, tiled reflow

**id:** e15s03
**title:** Geometry transitions: maximize, fullscreen, tiled reflow
**type:** feat
**risk:** P0
**context:** domain
**maturity:** 3 (Countable)
**bcps:** 5
**delta:** MODIFIED
**status:** in_progress

## 1. Summary

Make maximize, unmaximize, fullscreen, unfullscreen and tiled reflow move the
visible frame from its old geometry to the final geometry over the fixed
150 ms, while the client continues to receive only the final configured
geometry.

## 2. Problem

A maximize, fullscreen or tiling reflow currently jumps the window to its new
rect in one frame. The client is configured correctly, but the visible jump
loses the context of where the window came from and where it is going.

## 3. Goal

Every geometry transition in scope interpolates the rendered rect from the
current visual rect to the final `target_rect` over 150 ms. The xdg configure,
`rect` applied marker, focus and state flags still change immediately.

## 4. Users

- Operators using maximize/fullscreen keybinds, titlebar buttons or control
  commands.
- Clients: they see one final configure, never an animated series of
  configure sizes.

## 5. Scope

- Rectangle interpolation in `src/anim.rs`, restart-safe from the current
  visual rect.
- Geometry animation from `set_target_rect` changes and presentation changes.
- Rendered rects and decorations follow the interpolated rect; input
  hit-testing continues to use final `target_rect`.
- Maximize save/restore and fullscreen presentation behavior stay semantically
  unchanged.

## 6. Out of scope

- Interactive floating move and resize drags; those are continuous gestures
  already covered by e10s01/e10s02 and are not one-shot geometry transitions.
- Lua configuration of animation duration or easing.
- Window snapping, quarter tiles, overview, popups, layer surfaces, dock,
  cursor, lock surfaces or multi-output choreography.
- Changing client-visible geometry, xdg states, focus history or event shapes.

## 7. Dependencies

- e15s01 animation clock and interpolation.
- Existing `arrange_output`, `set_target_rect`, `toggle_maximized`,
  `toggle_fullscreen`, `set_mode`, `saved_rect` and `apply_layout`.
- Existing `placed_windows` and DRM render element assembly.
- Existing inline tests that pin final geometry and client configure behavior.

## 8. Zoom-out

- **`src/wm.rs`** — purpose: layout and window state. Callers: main, udev,
  control, IPC, Lua, tests. Contracts: `target_rect` is the final geometry;
  `arrange_output` owns tiled rects; `dirty` controls re-layout; `set_rect`
  remains the applied-client marker. A new visual rect must never overwrite
  `target_rect`.
- **`src/main.rs`** — purpose: `apply_layout` and render placement. Callers:
  udev and state transitions. Contracts: `apply_layout` sends exactly one
  final configure when geometry, mode or activation changes; no intermediate
  rect configure may be added.
- **`src/udev.rs`** — purpose: render and frame scheduling. Callers: main.
  Contracts: animated visual rects alter painted pixels and damage; frame
  requests continue while any animation is live and stop after expiry.

## 9. Requirements

#### MODIFIED: Maximize, fullscreen and tiled reflow appear as final geometry to clients
**Before:** The compositor updates `target_rect`, sends the final xdg configure
and renders the new rect on the next frame.
**After:** The compositor still updates `target_rect` and sends exactly the same
final configure, but the rendered frame moves from the previous visual rect to
the final rect over the fixed 150 ms.

#### MODIFIED: A geometry change starts every affected window
**Before:** `arrange_output` sets each affected tiled window's final
`target_rect` with no record of the rect it replaced.
**After:** Each affected window gets a render-only animation from its current
visual rect to the new final rect; the final rect remains authoritative for
layout, hit-testing, IPC and client configure.

#### ADDED: Geometry animation never configures intermediate rects
No animated render rect is sent through `xdg_toplevel.configure`, `set_rect`,
IPC snapshot fields, Lua values or focus logic. The applied-size marker still
tracks only the final client geometry.

## 10. Reason for depth

State must temporarily remember "where the window came from" separately from
"where the client must be". Keeping that visual history beside `target_rect`
avoids turning animation into a second source of truth for layout or hit
testing.

## 11. Design

- `src/anim.rs` adds rect interpolation with deterministic rounding and
  restart-from-current semantics.
- `wm::Window` gains a render-only visual rect and a bounded animation record
  holding `from`, `to` and `start`.
- `set_target_rect` keeps writing `target_rect` and, when the final rect
  changes, starts the visual rect from the current visual rect toward the new
  final rect.
- `toggle_maximized`, `toggle_fullscreen` and reflow do not add extra
  configure calls; `apply_layout` remains the only configure path.
- `render_surface` and decoration geometry use the interpolated visual rect
  while clipping/damage follow the same visual rect. Hit-testing remains on
  `target_rect` unless an existing test already proves otherwise.
- `animations_going()` stays true until every visual rect animation expires.

## 12. Steps

1. RED: add inline test
   `anim::tests::rect_lerp_midflight_and_restart` for rect interpolation at 0,
   mid-flight, 150 ms and restart → verify:
   `cargo test --bin eswm anim::tests::rect_lerp_midflight_and_restart`
2. GREEN: add deterministic rectangle interpolation that restarts from the
   current visual rect → verify:
   `cargo test --bin eswm anim::tests::rect_lerp_midflight_and_restart && cargo clippy --all-targets`
3. RED: add inline test
   `tests::geometry_animation_keeps_client_rect_final` requiring one final
   configure and no intermediate rect configure → verify:
   `cargo test --bin eswm tests::geometry_animation_keeps_client_rect_final`
4. GREEN: hook maximize, unmaximize and tiled reflow into visual rect
   animation while leaving `target_rect`, `apply_layout` and client configure
   behavior final → verify:
   `cargo test --bin eswm tests::geometry_animation_keeps_client_rect_final && cargo clippy --all-targets`
5. RED: add inline test
   `tests::fullscreen_animation_restores_original_rect` for entering and
   leaving fullscreen → verify:
   `cargo test --bin eswm tests::fullscreen_animation_restores_original_rect`
6. GREEN: wire fullscreen presentation changes through the same visual path
   and render with interpolated rects only → verify:
   `cargo test --bin eswm tests::fullscreen_animation_restores_original_rect && cargo clippy --all-targets`
7. OPERATOR UAT: check maximize, fullscreen and tiled reflow on the live DRM
   session per §18 → verify:
   `verify-script: specs/epics/e15-window-animations/e15s03-geometry-transitions.md §18`
8. Run full preflight on the branch → verify:
   `cargo clippy --all-targets && cargo test && cargo build`

## 13. Test plan

- Unit: rect interpolation endpoints, mid-flight and restart.
- State: final rect/configure invariants for maximize, unmaximize, fullscreen,
  unfullscreen and tiled reflow.
- Render: interpolated rect is used visually; final rect remains authoritative
  for client configure.
- Manual: live DRM visual confirmation by the operator; the agent must not
  claim a visual pass.

## 14. Risk

P0: this story touches layout, presentation state and the client configure
boundary. A regression here can resize the wrong window, send animated sizes
to a client, or leave stale geometry after restore. The named tests must prove
final-rect and configure invariants before any visual code is trusted.

## 15. Security

None. No authentication, socket, session lock or data exposure surface is
changed. No new security findings are expected in affected paths.

## 16. Operational impact

A failed visual rect animation must fail toward the final rect, not toward a
half-sized window: expired animations render the final rect. Existing emergency
quit and focus recovery paths must remain untouched.

## 17. Acceptance Criteria

```gherkin
Feature: Geometry transition animation
  Scenario: A window is maximized
    Given a normal window with a known visual rect
    When it is maximized
    Then the rendered frame moves to the maximized rect over 150 ms
    And the client receives only the final maximized size

  Scenario: A tiled layout reflows
    Given two or more tiled windows
    When the tiling layout or split changes
    Then each affected window animates from its current visual rect
    And final target rects are applied without intermediate client configures

  Scenario: A window leaves fullscreen
    Given a fullscreen window
    When fullscreen is turned off
    Then the window animates back to the saved target rect
    And presentation state and focus behavior remain correct
```

## 18. Verification script (operator, live DRM only)

1. From a real VT DRM session, open two tiled windows and one floating window.
2. Maximize a window and confirm the visible move is smooth, while the client
   keeps its final size.
3. Toggle fullscreen and then leave fullscreen; confirm both directions
   animate and the restored geometry is correct.
4. Change tiling layout or drag a tiling split; confirm affected windows move
   smoothly and settle at the final layout.
5. Confirm focus, titlebar buttons and IPC/event shapes are unchanged.
6. Record PASS_OPERATOR or explicit N/A for every row; do not leave a row
   unclaimed.

| # | Check | Result |
|---|---|---|
| 1 | Maximize/unmaximize animate without client size drift | PENDING_OPERATOR |
| 2 | Fullscreen enter and leave animate correctly | PENDING_OPERATOR |
| 3 | Tiled reflow animates and settles at final layout | PENDING_OPERATOR |
| 4 | Focus, input and IPC/event behavior are unchanged | PENDING_OPERATOR |

## 19. Definition of done

- [x] Rect interpolation is render-only and restart-safe.
- [x] `target_rect` and client configure behavior remain authoritative.
- [x] Fullscreen restore returns to the saved rect.
- [ ] Operator records all §18 rows or explicit N/A decisions.
- [x] Preflight and spec-lint are green.

## 20. References

- `specs/product/SCOPE_LATEST.yaml`
- `specs/epics/e15-window-animations/epic.yaml`
- `specs/epics/e15-window-animations/e15s03-tasks.yaml`
- `src/wm.rs` — `arrange_output`, `set_target_rect`, `toggle_maximized`,
  `toggle_fullscreen`
- `src/main.rs` — `apply_layout`
- `/home/yugaaank/Projects/cosmic-comp @ 0681eaf` — render-time geometry
  animation reference only