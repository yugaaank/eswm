# BUG-2026-12-03-WORKSPACE-SWITCH-FREEZE

title: Switching to a workspace with a window freezes, then jumps without animating
status: fixed
severity: high
risk: medium
scope: rendering / workspace animation (e15s04)
reported_by: operator
date: "2026-12-03"
fixed_in: local-branch e15-window-animations

## 1. Reproduce

Live DRM session, two workspaces on one output, a window on workspace 1:

1. Switch to workspace 2 (empty). The window slides out and the switch is
   immediate.
2. Switch back to workspace 1 (has the window). The screen stays frozen on the
   old view for hundreds of milliseconds to seconds, then jumps straight to the
   new workspace with no slide.
3. Repeat. The wait grows (observed 41 ms, 848 ms, 673 ms, 806 ms, 2178 ms,
   2079 ms in `~/.local/state/eswm/eswm.log`).

The empty-workspace direction never hangs; only the direction whose incoming
view starts entirely offscreen.

## 2. Isolate

The e15s04 animation places the incoming workspace at `+output_width` when the
switch starts, so at progress 0 every incoming window is offscreen. With no
window on the outgoing workspace, the frame assembled at progress 0 is
pixel-identical to the frame already on screen.

`src/udev.rs::render_surface` treats that as a successful paint:

- `queue_frame` returns `FrameError::EmptyFrame`;
- `frame_outcome(true, false)` is `FrameOutcome::NothingToDo`;
- `NothingToDo.satisfied()` is true, so `render()` returns true;
- the main loop clears `redraw_needed` and arms **no timer**.

The animation clock only advanced when an unrelated event (next keypress, client
commit, pointer motion) woke `dispatch(None)`. At that point progress was already
1.0, so the workspace appeared instantly with no intermediate frames. The
"growing hang" is the operator waiting longer before pressing the key again.

A presented frame never hits this: its vblank runs `frame_finish`, which sees
`animations_going()` and schedules the next frame. An empty frame has no vblank,
so the animation chain dies after its first step.

## 3. Root cause

Frame scheduling assumed every rendered animation step produces a page flip.
For a bounded animation a `NothingToDo` outcome is not terminal: it means "this
step had no visible change", not "the transition is over". The next step must
still be requested until `animations_going()` is false. The existing no-retry
rule for empty frames is correct for idle frames (retrying immediately spun 317
empty frames in 5 s); it must be relaxed only for the bounded animation
lifetime, and paced one refresh apart.

## 4. Fix

- Add `empty_frame_keeps_animation(outcome, animations_going)` in
  `src/udev.rs`: true only for `NothingToDo` while an animation is live.
- In `render_surface`, after an empty frame with a live animation, arm a
  one-shot wake timer for one output refresh period that sets
  `redraw_needed = true`. Each empty step adds exactly one bounded timer that
  drops after firing, so nothing accumulates.
- Preserve `NothingToDo.satisfied()` and the idle no-retry behaviour unchanged.

## 5. Verify

- `cargo test --bin eswm empty_frame_keeps_live_animation_woken` — PASS
- `cargo test --bin eswm empty_frame_is_satisfied_not_retried` — PASS
- `cargo test --bin eswm workspace_animation_damage_both_views` — PASS
- `cargo clippy --all-targets` — PASS (pre-existing warnings only)
- `cargo test` — PASS (400 tests, 0 failures)
- `cargo build` — PASS
- Live DRM UAT: **PASS_OPERATOR (2026-12-03)** — operator confirmed forward,
  backward and wrap-around switches animate for 150 ms, including switching to
  a workspace whose windows start offscreen. The agent did not run a DRM
  session.
