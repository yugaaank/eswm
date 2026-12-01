# e15s04 — Workspace switching animation

**id:** e15s04
**title:** Workspace switching animation
**type:** feat
**risk:** P0
**context:** domain
**maturity:** 3 (Countable)
**bcps:** 4
**delta:** MODIFIED
**status:** pending

## 1. Summary

Animate a workspace switch by moving the outgoing view out of the output and
the incoming view in over the fixed 150 ms, without changing active workspace
state, focus or event ordering.

## 2. Problem

A workspace switch currently replaces the visible window set in one frame. The
old context disappears before the new one arrives, so the operator loses track
of direction and position.

## 3. Goal

Every workspace switch starts one bounded visual transition on the affected
output:

- The incoming workspace starts offset by one output in the switch direction.
- The outgoing workspace moves off the output in the opposite direction.
- The active workspace, focused window and emitted events change immediately as
  they do today.

## 4. Users

- Operators switching workspaces with keybinds, IPC commands or control
  commands.
- Clients and frontends: they observe the same active workspace and same event
  ordering, only later frames look animated.

## 5. Scope

- Pure workspace offset helpers with direction and wrap-around semantics.
- One per-output workspace animation registered by `focus_workspace`.
- Render both outgoing and incoming window sets while the animation is live.
- Repaint for the animation lifetime and stop when it ends.

## 6. Out of scope

- Gesture-driven scrubbing, drag-preview, workspace overview, wallpapers
  moving independently and multi-output choreography.
- Lua configuration of workspace animation duration or direction.
- Changing workspace creation/removal, active-workspace semantics, focus MRU,
  event kinds, IPC/Lua wire shapes, dock entries or lock behavior.
- Animating a window being moved to another workspace; that remains a state
  change from `move_window_to_workspace`.

## 7. Dependencies

- e15s01 animation clock, interpolation and repaint query.
- Existing `focus_workspace`, `focus_workspace_relative`, `ensure_workspace`,
  `arrange_output`, `placed_windows` and `clear_focus_on_output`.
- Existing workspace model from e02/e09s02 and control/IPC call paths.

## 8. Zoom-out

- **`src/wm.rs`** — purpose: output and workspace state. Callers: main, udev,
  control, IPC, Lua, tests. Contracts: `active_workspace` changes immediately;
  `focus_workspace` returns false for a foreign output; `WorkspaceActive` is
  queued once; focus clearing and MRU behavior remain unchanged.
- **`src/main.rs`** — purpose: `State`, placement and client configure.
  Callers: udev, control, IPC, Lua. Contracts: `apply_layout` and event
  ordering must not gain animation events; `placed_windows` remains the render
  placement seam.
- **`src/udev.rs`** — purpose: render and frame scheduling. Callers: main.
  Contracts: frame requests continue while a workspace animation is live and
  stop when it expires; existing band order and fullscreen/lock behavior are
  unchanged.

## 9. Requirements

#### MODIFIED: A workspace switch changes state immediately
**Before:** `focus_workspace` updates `active_workspace`, queues
`WorkspaceActive`, clears/derives focus and arranges the new active workspace.
**After:** The same state, focus, arrangement and event ordering happen
immediately; animation adds a visual record of the previous workspace and does
not change any of those outcomes.

#### MODIFIED: Only the active workspace is rendered
**Before:** `placed_windows` includes only windows whose workspace is the
output's active workspace.
**After:** While a workspace animation is live, the outgoing and incoming
window sets are both placed for the fixed 150 ms; after expiry only the active
workspace is placed. The extra windows are visual only and are not focused,
hit-tested as active windows, or added to event/state snapshots.

#### ADDED: One bounded workspace animation per switch
A switch registers one animation carrying the affected output, previous
workspace, incoming workspace, direction and start time. The animation expires
after 150 ms and never schedules frames afterwards.

## 10. Reason for depth

Workspace direction is state, not a render-time guess: with wrap-around, the
same workspace pair can be reached forward or backward, and the outgoing view
must leave on the side the incoming view entered from.

## 11. Design

- `src/anim.rs` provides linear progress and offset interpolation.
- A pure workspace offset helper computes the direction and offset for a pair
  of workspace ids: increasing ids move forward, decreasing ids move backward,
  and last-to-first/first-to-last wrap chooses the shorter signed direction.
- The WM records one bounded workspace animation per output when
  `focus_workspace` changes the active workspace.
- `placed_windows` includes the previous workspace while an animation is live
  and offsets each window set by the animated value; the returned rect stays
  consistent with damage so clipping follows the moving frame.
- `animations_going()` stays true until the workspace animation expires.
- `focus_workspace` does not queue animation events, does not call focus
  differently and does not change `focus_workspace_relative` semantics.

## 12. Steps

1. RED: add inline test
   `anim::tests::workspace_offset_direction_and_wrap` for forward, backward
   and wrap-around offsets over the fixed duration → verify:
   `cargo test --bin eswm anim::tests::workspace_offset_direction_and_wrap`
2. GREEN: add pure workspace offset helpers driven by the fixed linear clock
   → verify:
   `cargo test --bin eswm anim::tests::workspace_offset_direction_and_wrap && cargo clippy --all-targets`
3. RED: add inline test
   `tests::workspace_switch_animation_preserves_focus_and_events` requiring one
   animation, unchanged focus and the same events in the same tick → verify:
   `cargo test --bin eswm tests::workspace_switch_animation_preserves_focus_and_events`
4. GREEN: capture the previous workspace on activation and register the switch
   animation without changing focus or event order → verify:
   `cargo test --bin eswm tests::workspace_switch_animation_preserves_focus_and_events && cargo clippy --all-targets`
5. RED: add inline test
   `tests::workspace_animation_damage_both_views` requiring outgoing and
   incoming window sets to receive offsets and expire together → verify:
   `cargo test --bin eswm tests::workspace_animation_damage_both_views`
6. GREEN: apply workspace offsets in the render path and stop repaint when the
   animation ends → verify:
   `cargo test --bin eswm tests::workspace_animation_damage_both_views && cargo clippy --all-targets`
7. OPERATOR UAT: check forward, backward and wrap-around workspace switches on
   the live DRM session per §18 → verify:
   `verify-script: specs/epics/e15-window-animations/e15s04-workspace-switch.md §18`
8. Run full preflight on the branch → verify:
   `cargo clippy --all-targets && cargo test && cargo build`

## 13. Test plan

- Unit: direction, offset endpoints and wrap-around.
- State: active workspace, focus, event kind/order preserved while adding one
  animation.
- Render: both outgoing and incoming window sets are placed and damaged while
  the animation runs, and the extra set is gone after expiry.
- Manual: live DRM visual confirmation; the agent must not claim a visual pass.

## 14. Risk

P0: workspace activation is shared by keybinds, control commands, IPC and
Lua, and focus/event order are correctness contracts. The tests must pin those
outcomes separately from the visual offset.

## 15. Security

None. No new socket, authentication or data surface is added; lock and input
gating behavior must remain unchanged. No new security findings are expected
in affected paths.

## 16. Operational impact

A failed workspace animation must fail toward the final active workspace view:
after expiry, only the active workspace renders. Existing workspace rejection
rules (foreign output) and emergency quit must not change.

## 17. Acceptance Criteria

```gherkin
Feature: Workspace switch animation
  Scenario: The operator switches forward
    Given workspace 1 is active with visible windows
    When the operator switches to workspace 2
    Then workspace 1's windows move out as workspace 2's windows move in
    And workspace 2 becomes active immediately with unchanged event ordering

  Scenario: The operator switches backward
    Given workspace 2 is active
    When the operator switches to workspace 1
    Then the incoming view enters from the opposite side

  Scenario: The operator wraps across the workspace range
    Given last and first workspaces
    When the operator switches between them
    Then the shorter signed direction is used for the visual offset
    And the animation ends after 150 ms with no extra frames requested
```

## 18. Verification script (operator, live DRM only)

1. From a real VT DRM session, place different windows on two or more
   workspaces.
2. Switch forward and confirm the outgoing and incoming views move over about
   150 ms in the correct direction.
3. Switch backward and confirm the direction reverses.
4. Switch across the first/last boundary and confirm the wrap direction.
5. Confirm focus, window focus commands and event/order behavior are
   unchanged.
6. Record PASS_OPERATOR or explicit N/A for every row; do not leave a row
   unclaimed.

| # | Check | Result |
|---|---|---|
| 1 | Forward workspace switch animates in the correct direction | PENDING_OPERATOR |
| 2 | Backward workspace switch reverses direction | PENDING_OPERATOR |
| 3 | Wrap-around switch uses the shorter signed direction | PENDING_OPERATOR |
| 4 | Focus, IPC/event behavior and input are unchanged | PENDING_OPERATOR |

## 19. Definition of done

- [ ] Workspace offset helpers cover forward, backward and wrap cases.
- [ ] One animation is registered per switch without changing focus or events.
- [ ] Both outgoing and incoming views render only during the 150 ms.
- [ ] Operator records all §18 rows or explicit N/A decisions.
- [ ] Preflight and spec-lint are green.

## 20. References

- `specs/product/SCOPE_LATEST.yaml`
- `specs/epics/e15-window-animations/epic.yaml`
- `specs/epics/e15-window-animations/e15s04-tasks.yaml`
- `src/wm.rs` — `focus_workspace`, `focus_workspace_relative`
- `src/control.rs`, `src/ipc.rs`, `src/udev.rs` — workspace callers
- `/home/yugaaank/Projects/Hyprland @ 0767f634` — workspace animation
  reference only