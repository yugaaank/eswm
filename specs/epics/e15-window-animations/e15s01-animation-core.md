# e15s01 — Animation foundation: clock, interpolation, repaint query

**id:** e15s01
**title:** Animation foundation: clock, interpolation, repaint query
**type:** feat
**risk:** P1
**context:** domain
**maturity:** 3 (Countable)
**bcps:** 5
**delta:** ADDED
**status:** completed

## 1. Summary

Add one bounded animation primitive: a fixed 150 ms linear clock, pure
interpolation for numbers and rectangles, and a single query that says whether
the compositor still owes the screen frames.

## 2. Problem

eswm applies window and workspace changes in one frame. Every later animation
story needs the same timing and repaint behavior; duplicating time math per
feature would create several clocks and inconsistent 150 ms deadlines.

## 3. Goal

A shared animation module provides:

- `ANIM_DURATION_MS = 150`.
- Linear progress from `Instant` endpoints: 0.0, an exact half value, 1.0.
- `i32`/`f32`/`Rect` interpolation that restarts from the current value.
- A compositor-level query that is true while any animation is live and false
  once all animations have expired.

## 4. Users

- Compositor code that starts and renders animations.
- Operators who expect a short, consistent transition rather than per-feature
  timing drift.

## 5. Scope

- New `src/anim.rs` module with the clock, interpolation and animation value.
- One animation registry on `State` plus `animations_going()`.
- Inline tests for time endpoints, restart-from-current and registry lifetime.

## 6. Out of scope

- Lua or JSON configuration of duration, easing or style.
- Spring curves, gesture scrubbing, per-window styles, popups, layers, cursor,
  dock animation, capture, multi-output choreography or any client-visible
  geometry change.

## 7. Dependencies

- Existing `std::time::{Duration, Instant}` support in Rust 2024; no new crate.
- Existing inline-test convention in `src/*.rs` under `#[cfg(test)] mod tests`.
- Existing `State.redraw_needed` and DRM frame scheduling remain unchanged in
  contract; this story only makes the repaint query read animation lifetime.

## 8. Zoom-out

- **`src/anim.rs` (new)** — purpose: own animation timing and value
  interpolation. Callers: `wm.rs`, `main.rs`, `udev.rs` in later stories.
  Contracts: fixed duration, no config lookup, no randomness, no wall-clock
  parsing, and expired animations return their final value.
- **`State`** — purpose: compositor-wide state. Callers: every subsystem.
  Contracts: animation state must not change window focus, IPC frames, event
  order or client geometry; it only drives render requests.

## 9. Requirements

#### ADDED: One fixed animation clock
All e15 animations use a single 150 ms linear duration. Progress at start is
`0.0`, at half duration is `0.5`, and at or after duration is `1.0`.

#### ADDED: Pure interpolation helpers
Numeric and `wm::Rect` interpolation round deterministically and clamp to the
animation interval. A restart starts from the currently displayed value rather
than the original source, so interrupting a transition never jumps backwards.

#### ADDED: One repaint-lifetime query
`animations_going()` is true while at least one registered animation is live
and false when every animation has expired. No animation may schedule frames
after expiry.

## 10. Reason for depth

A shared module is justified because three later stories share one deadline:
without it, open/close, geometry and workspace transitions would drift apart
and the compositor would guess when to stop painting.

## 11. Design

`src/anim.rs` holds:

- `ANIM_DURATION_MS` and a linear `progress(start, now)` helper.
- `lerp_f32`, `lerp_i32_clamped` and rect interpolation for `wm::Rect`.
- A small `Animation<T>` value carrying `start`, `from` and `to`, with
  `value_at`, `is_done` and `restart_from`.

`State` owns a bounded list of live animation values and exposes
`animations_going()`. The list is not serialized, not exposed to IPC or Lua and
never mutates window state.

## 12. Steps

1. RED: add inline tests `anim::tests::linear_progress_endpoints` for start,
   half, full and expired progress against the fixed 150 ms clock → verify:
   `cargo test --bin eswm anim::tests::linear_progress_endpoints`
2. GREEN: add `src/anim.rs` with `ANIM_DURATION_MS`, `linear`/`progress`,
   interpolation helpers and `mod anim;` registration → verify:
   `cargo test --bin eswm anim::tests::linear_progress_endpoints && cargo clippy --all-targets`
3. RED: add inline test
   `anim::tests::animation_restart_uses_current_value` for mid-flight restart
   → verify:
   `cargo test --bin eswm anim::tests::animation_restart_uses_current_value`
4. GREEN: add `Animation` with `value_at`, `is_done` and `restart_from` using
   the fixed clock → verify:
   `cargo test --bin eswm anim::tests::animation_restart_uses_current_value && cargo clippy --all-targets`
5. RED: add inline test `tests::animations_going_tracks_active_animations`
   requiring a compositor-level lifetime query → verify:
   `cargo test --bin eswm tests::animations_going_tracks_active_animations`
6. GREEN: add the `State` animation registry and `animations_going()` that
   requests repaint only while work remains → verify:
   `cargo test --bin eswm tests::animations_going_tracks_active_animations && cargo clippy --all-targets`
7. Run full preflight on the branch → verify:
   `cargo clippy --all-targets && cargo test && cargo build`

## 13. Test plan

- Unit: time endpoints, midpoint, expiry, restart-from-current, registry
  lifetime.
- No wire/client test is required: this story adds no protocol surface.
- No CI run or watch; operator visual checks belong to the later stories.

## 14. Risk

P1: the module is shared infrastructure, but it has no direct client-visible
behavior. The named endpoint and lifetime tests catch the drift risk early.

## 15. Security

None. No secrets, user data, socket, auth path or external network surface is
added. No new security findings are expected in affected paths.

## 16. Operational impact

No DRM session change is required for this story. Tests and preflight run in
the normal working directory.

## 17. Acceptance Criteria

```gherkin
Feature: Animation foundation
  Scenario: The fixed clock is linear
    Given the 150 ms animation duration
    When progress is sampled at start, half and full duration
    Then progress is 0.0, 0.5 and 1.0

  Scenario: A restart uses the current value
    Given an animation already showing an intermediate value
    When it is restarted toward a new final value
    Then it starts from the current visual value

  Scenario: Repaint ends with the animation
    Given one live animation
    When it is sampled before and after its 150 ms deadline
    Then animations_going() is true before expiry and false afterwards
```

## 18. Verification script (local, no CI)

1. Run the RED tests before adding the module; confirm each fails for the
   named missing behavior.
2. Add the module and registry.
3. Run each GREEN verify command.
4. Run full preflight: clippy, all inline tests and build.
5. Record the evidence in the story task ledger; do not mark any task passing
   before its verify command exits 0.

| # | Check | Result |
|---|---|---|
| 1 | Named RED tests fail before implementation | PASS_AGENT |
| 2 | All named tests pass after implementation | PASS_AGENT |
| 3 | Preflight is green on the branch | PASS_AGENT |

Closed 2026-12-01 on branch `e15-window-animations`: RED/GREEN pairs landed as
`ac4b952`/`7002499`, `6b97e50`/`fb732d3` and `c2641d6`/`576fdf7`. Full preflight
is green: clippy `--all-targets`, 388 inline tests and build.

## 19. Definition of done

- [x] `src/anim.rs` exists with the fixed clock, interpolation and `Animation`.
- [x] `State` exposes `animations_going()` and owns only render-lifetime state.
- [x] All task verify commands pass and task statuses are flipped only after
      evidence.
- [x] Preflight and spec-lint are green.

## 20. References

- `specs/product/SCOPE_LATEST.yaml`
- `specs/epics/e15-window-animations/epic.yaml`
- `specs/epics/e15-window-animations/e15s01-tasks.yaml`
- `CONVENTIONS.md` — inline tests, preflight and naming rules
- `/home/yugaaank/Projects/cosmic-comp @ 0681eaf` — reference only, GPL-3.0-only
- `/home/yugaaank/Projects/Hyprland @ 0767f634` — reference only, BSD-3-Clause