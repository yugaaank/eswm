# e15s02 — Window presence: open/close and minimize/restore

**id:** e15s02
**title:** Window presence: open/close and minimize/restore
**type:** feat
**risk:** P1
**context:** domain
**maturity:** 3 (Countable)
**bcps:** 5
**delta:** MODIFIED
**status:** in_progress

## 1. Summary

Add a visual transition for four window presence changes: open, close,
minimize and restore. Open and close fade with a slight scale; minimize
slides the window down past the bottom edge of its output and restore slides
it back up from below, the way Windows moves minimized windows. Window state
and client geometry stay immediate; only the rendered frame is animated.

## 2. Problem

eswm currently makes a new window, a destroyed window and a minimized or
restored window appear or disappear between two frames. The pop is legible as a
state machine, not as a visual transition, and it is inconsistent with geometry
and workspace motion that e15 will add later.

## 3. Goal

Opening and closing a window fade in and scale from 0.87 to 1.0 (opening) or
1.0 to 0.87 (closing) over the fixed 150 ms. Minimizing slides the window
straight down until its decorated top edge passes the output's bottom edge;
restoring slides it back up from that fully hidden position to its final rect.
Slide transitions keep alpha 1.0 and scale 1.0 so the window reads as moving,
not fading. Clients, focus order and event order are unchanged.

## 4. Users

- Operators watching a window spawn, close or minimize.
- Tacit and other clients: they must not observe an animation-shaped state
  machine or an extra configure.

## 5. Scope

- Start an open/restore visual transition when a toplevel is mapped or
  unminimized.
- Keep a short fading visual snapshot after a window is destroyed, then drop
  it when the fixed animation expires.
- Start a minimize slide when `minimized` becomes true and a restore slide
  when it becomes false. Keep rendering the minimized window only while its
  slide is live.
- Apply alpha, visual scale and the vertical slide offset in the DRM render
  path without changing the final client rect.

## 6. Out of scope

- Changing xdg configure size, activation, focus or event ordering.
- Animating popups, layer surfaces, the dock, cursor or lock surfaces.
- Configurable duration, easing, direction, spring or per-window style.
- Any change to input hit-testing, resize geometry, workspace switching or
  multi-output choreography.

## 7. Dependencies

- e15s01 animation clock, interpolation and registry.
- Existing `placed_windows` render list in `src/main.rs`.
- Existing `render_surface` element assembly in `src/udev.rs`.
- Existing minimize/maximize state from e09s01 and e10 resize work.

## 8. Zoom-out

- **`src/wm.rs`** — purpose: window state transitions. Callers: keybind,
  control, IPC, Lua, protocol handlers. Contracts: `mapped` and `minimized`
  change immediately; `target_rect` remains the final geometry; focus rules
  from `toggle_minimize` and `focus_window_or_restore` are unchanged.
- **`src/main.rs`** — purpose: render placement and `State`. Callers:
  `udev.rs`. Contracts: `placed_windows` supplies final window placement;
  animation data is added beside it, not instead of it.
- **`src/udev.rs`** — purpose: element assembly. Callers: `main.rs`.
  Contracts: alpha and visual scale affect only surface elements; borders,
  titlebars, fullscreen bands, lock surfaces and cursor remain in their
  existing bands.

## 9. Requirements

#### MODIFIED: A newly mapped window becomes visible immediately
**Before:** A new window is placed, configured and painted at its final rect on
the first frame it is mapped.
**After:** WM membership, focus rules and the final client configure are still
immediate, but the first 150 ms render the window from alpha 0.0 and scale
0.9 up to alpha 1.0 and scale 1.0.

#### MODIFIED: A closed window leaves immediately
**Before:** `remove_window` drops the window and its surface on destruction,
so the window stops being rendered and the close event is emitted in the same
tick.
**After:** The WM entry is still removed and the close event is still emitted
immediately, but the last visual surface may remain as a non-interactive
snapshot for 150 ms, fading out and scaling down before it is dropped. It is
not hit-tested, focused, configured or included in IPC snapshots.

#### MODIFIED: Minimize and restore hide and show immediately in state
**Before:** `toggle_minimize` flips `minimized` and the window appears or
disappears on the next arranged frame.
**After:** The `minimized` flag, focus rules and `reply`/event behavior are
unchanged, but the rendered frame slides down past the output's bottom edge
when minimizing and slides back up from below when restoring. The minimized
WM entry is rendered only while its closing slide is live, so an idle
minimized window costs no paint and no input.

#### ADDED: Presence animation is render-only
A presence animation never adds an xdg configure, never changes
`target_rect`, never enters focus history and never changes event kinds or
wire fields. The animated visual rect may differ from `target_rect`; input
hit-testing continues to use `target_rect`.

## 10. Reason for depth

A dedicated visual snapshot is required because the compositor still owns the
surface for 150 ms after the protocol object is gone; without it, a close
transition would either vanish instantly or keep a dead window in WM state.

## 11. Design

- `src/anim.rs` supplies the alpha, scale and slide-offset interpolation.
  `PresenceKind` selects the motion: `Fade` for open/close and `SlideDown`
  for minimize/restore.
- `State` holds presence animation state: an open/restore entry keyed by live
  window id, and a bounded closing-snapshot list holding the last
  `WlSurface` clone, rect, alpha start/end and animation start.
- `placed_windows` remains the list of live windows. The DRM render path wraps
  each live window's surface element with the animated alpha/scale transform.
  During a live minimize slide the window is still placed even though
  `minimized` is already true; after the slide expires it is not placed.
- The slide travel is measured from the window's current top to just below
  the output's bottom, including the titlebar and border that extend above
  the client rect, so the whole decorated frame leaves the screen.
- Closing snapshots are rendered beside live windows, never hit-tested, never
  configured, and pruned when `animations_going()` no longer includes them.
- Minimize/restore starts animations from `toggle_minimize` and
  `focus_window_or_restore` without changing their existing focus branches.

## 12. Steps

1. RED: add inline test
   `anim::tests::open_close_alpha_and_scale` for alpha 0→1 and scale 0.9→1.0
   over the fixed duration → verify:
   `cargo test --bin eswm anim::tests::open_close_alpha_and_scale`
2. GREEN: start the open/restore animation on first mapped commit, keep client
   geometry final and request repaint while it runs → verify:
   `cargo test --bin eswm anim::tests::open_close_alpha_and_scale && cargo clippy --all-targets`
3. RED: add inline test
   `tests::close_snapshot_lives_for_animation` for a fading snapshot that is
   dropped after 150 ms → verify:
   `cargo test --bin eswm tests::close_snapshot_lives_for_animation`
4. GREEN: snapshot the last visual surface on unmap/destroy, animate alpha
   1→0 and scale 1→0.9, then prune expired snapshots → verify:
   `cargo test --bin eswm tests::close_snapshot_lives_for_animation && cargo clippy --all-targets`
5. RED: add inline test
   `tests::minimize_restore_slides_below_output` proving the slide goes down
   past the output on minimize, comes back up on restore, keeps alpha/scale at
   rest values, and leaves focus/mapped semantics unchanged → verify:
   `cargo test --bin eswm tests::minimize_restore_slides_below_output`
6. GREEN: hook minimize and restore into the slide presence kind and keep a
   minimized window in the placed list only while its slide is live → verify:
   `cargo test --bin eswm tests::minimize_restore_slides_below_output && cargo clippy --all-targets`
6a. RED: add inline test `anim::tests::slide_presence_offset_endpoints` for
   the offset helper: closing 0→travel, opening travel→0, fade always 0 →
   verify: `cargo test --bin eswm anim::tests::slide_presence_offset_endpoints`
6b. GREEN: add `PresenceKind` and the offset interpolation to `anim.rs` →
   verify: `cargo test --bin eswm anim::tests::slide_presence_offset_endpoints && cargo clippy --all-targets`
7. RED: add inline test
   `anim::tests::animated_element_transform` for alpha and scale applied to
   geometry and damage metadata → verify:
   `cargo test --bin eswm anim::tests::animated_element_transform`
8. GREEN: wrap client surface elements with the animated transform in the DRM
   render path while leaving borders/titlebars and bands unchanged → verify:
   `cargo test --bin eswm anim::tests::animated_element_transform && cargo clippy --all-targets`
9. OPERATOR UAT: observe open, close, minimize and restore on the live DRM
   session per §18 → verify:
   `verify-script: specs/epics/e15-window-animations/e15s02-window-presence.md §18`
10. Run full preflight on the branch → verify:
   `cargo clippy --all-targets && cargo test && cargo build`

## 13. Test plan

- Unit: alpha/scale/open-close endpoints, slide-offset endpoints and restart
  behavior.
- State: close snapshot lifetime, minimize/restore focus behavior preserved,
  minimized window placed only during its slide.
- Render: element transform includes alpha, scale and vertical slide offset in
  the rendered geometry and damage path.
- Manual: live DRM visual confirmation; the agent must not claim a visual pass.

## 14. Risk

P1: the close path touches surface lifetime and the render path touches damage.
The hazards are contained by keeping WM removal immediate, snapshot rendering
non-interactive and client configure paths unchanged.

## 15. Security

None. Presence animation does not expose data, weaken input gating or alter
lock rendering. No new security findings are expected in affected paths.

## 16. Operational impact

A close animation can keep a client's last frame on screen for 150 ms as a
visual effect. It must never keep that surface focusable, hit-testable or
represented in IPC snapshots; the operator checks that distinction in UAT.

## 17. Acceptance Criteria

```gherkin
Feature: Window presence animation
  Scenario: A window opens
    Given a client maps a new toplevel
    When the first animated frame is rendered
    Then the window starts faded and slightly scaled
    And the client receives only its final configured geometry

  Scenario: A window closes
    Given a live window is destroyed
    When the close event is emitted
    Then the WM no longer contains the window
    And a non-interactive visual snapshot fades for 150 ms before it is dropped

  Scenario: A window is minimized and restored
    Given a window can be minimized by keybind or dock click
    When it is minimized and then restored
    Then the visible transition slides it below the output and back up from below
    And alpha, scale, focus behavior and mapped state are unchanged
```

## 18. Verification script (operator, live DRM only)

1. From a real VT DRM session, launch eswm and open a terminal or GTK window.
2. Confirm the window fades in and scales slightly from 0.9 to full size over
   about 150 ms.
3. Close the window and confirm it fades out and scales down without staying
   clickable or listed after the transition.
4. Minimize the window; confirm it slides straight down off the bottom of the
   output, then disappears. Restore it and confirm it slides back up from
   below instead of fading in.
5. Confirm focus, window list events and input behavior are unchanged.
6. Record PASS_OPERATOR or explicit N/A for every row; do not leave a row
   unclaimed.

Automated evidence (agent-run, 2026-12-01): clippy `--all-targets`, 393 inline
tests and build are green on branch `e15-window-animations`. Operator live UAT
on 2026-12-03 reported the presence transitions working and passed all four
visual rows below (`PASS_OPERATOR`).

Operator defect during UAT, fixed before re-run: closing did not visibly fade
when decorations were enabled because the render loop skipped the whole close
snapshot when it had no live WM window. RED/GREEN pair `24fd42b`/`5f9833a`
now keeps the snapshot painting its surface while skipping only
border/titlebar decorations. Re-run row 2 to close `e15s02t9`.

| # | Check | Result |
|---|---|---|
| 1 | Open transition is a visible fade plus slight scale | PASS_OPERATOR |
| 2 | Close transition fades out and does not remain interactive | PASS_OPERATOR |
| 3 | Minimize and restore use the same transition | PASS_OPERATOR |
| 4 | Focus, IPC/event behavior and input are unchanged | PASS_OPERATOR |

## 19. Definition of done

- [x] All RED tests land before their GREEN artifacts.
- [x] Presence animation is render-only and client configures stay final.
- [x] Closing snapshots are pruned and never interactive.
- [x] Operator records all §18 rows or explicit N/A decisions.
- [x] Preflight and spec-lint are green.

## 20. References

- `specs/product/SCOPE_LATEST.yaml`
- `specs/epics/e15-window-animations/epic.yaml`
- `specs/epics/e15-window-animations/e15s02-tasks.yaml`
- `src/main.rs` — `placed_windows` and `State`
- `src/udev.rs` — `render_surface` and frame scheduling
- `/home/yugaaank/Projects/Hyprland @ 0767f634` — popin-style reference only
