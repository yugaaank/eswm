# e29s01 — Gesture plumbing + protocol (forward unbound)

**id:** e29s01
**title:** Advertise zwp_pointer_gestures_v1 + swipe/pinch tracking (forward unbound)
**type:** feat
**risk:** P2
**context:** domain
**maturity:** 3 (Countable)
**bcps:** 3
**delta:** ADDED
**status:** planned

## 1. Summary

Register smithay `PointerGesturesState` in `new_state` and
handle libinput gesture input in the `src/udev.rs` input
match instead of dropping it (`src/udev.rs:4702` fallthrough:
"touch/tablet/gestures intentionally unsupported until M5").
A `GestureTracker` accumulates swipe delta / pinch scale per
sequence and resolves finger count + direction/kind on end.
With no binds registered yet (e29s02), every sequence is
forwarded to the focused client via smithay's
`PointerHandle::gesture_*` — clients keep owning their
gestures exactly as on wlroots, and the tracker/resolver is
proven against both unit tests and a forwarding fixture.

## 2. Problem

3- and 4-finger swipes and pinches do nothing under eswm:
libinput emits `GestureSwipe*`/`GesturePinch*` events,
smithay's libinput backend turns them into `InputEvent`s,
and eswm's match has no arm for them, so they fall into the
catch-all and vanish like the spare keys in a keybind pile
nobody bound. `wayland-info` cannot list
`zwp_pointer_gestures_v1` either, so clients that create
swipe/pinch objects (browsers, maps, GTK4) get no gestures
at all. The bundled Tacit-on-Hyprland session defines
3/4-finger gestures (`tacit/session/hypr/hyprland/general.lua:82,112`),
but those are Hyprland `hl.gesture` calls and never fire
when eswm is the compositor.

## 3. Goal

- `wayland-info` lists `zwp_pointer_gestures_v1`.
- A fixture client with a swipe/pinch gesture object on the
  focused surface receives forwarded begin/update/end
  (proving the protocol path end to end).
- Pure resolver unit tests cover: dominant-axis direction,
  diagonal (dominant axis wins by totals, not first
  movement), sub-threshold brush, cancelled end, pinch-in /
  pinch-out scale bands (see §4).
- Operator UAT: 2-finger pinch still zooms in a browser
  (forwarded, unbound), physical pointer/keyboard unaffected.

## 4. Requirements

#### ADDED: Manager global

`PointerGesturesState::new::<State>(&dh)` in `new_state`
(`src/main.rs:2787`, beside the relative-pointer /
pointer-constraints states), stored on `State`,
`delegate_pointer_gestures!(State)` at module scope —
same registration-only shape as e28 virtual keyboard
(`src/main.rs:2819`, `:3455`).

#### ADDED: Input arms + tracker

Explicit `InputEvent::GestureSwipeBegin/Update/End`,
`GesturePinchBegin/Update/End` arms in the udev input
match; `GestureHoldBegin/End` forwards only (no tracker,
no binds in this epic). Hold and every other unmatched
event keep today's fallthrough.

`GestureTracker` on `UdevData` (the same home as the
pointer-drag state): on begin record `{ fingers, kind }`,
on update accumulate `delta_x/delta_y` (swipe) or keep the
latest absolute `scale` (pinch, smithay reports scale
relative to begin). Begin/update count as seat activity
(`notify_idle_activity`, beside the motion arms) so an
idle timer cannot fire mid-swipe.

#### ADDED: Resolver (pure, unit-tested)

`resolve_swipe(fingers, dx, dy, cancelled, threshold)`:
`None` when cancelled or when the dominant axis total is
below threshold; direction from the dominant axis by
accumulated totals (up/down when `|dy| >= |dx|`, Tacit's
hard-won lesson in `tacit/.../general.lua:66-81` — first
movement lies). `resolve_pinch(fingers, scale, cancelled)`:
pinch-in at `scale <= 0.85`, pinch-out at `scale >= 1.18`
(named constants; s02 UAT calibrates against a real pad,
constants move together with the swipe threshold).

#### ADDED: Forwarding (smithay-owned)

When no bind claims the sequence (always true in s01),
call `PointerHandle::gesture_swipe_begin/update/end` and
the pinch equivalents so smithay delivers to the client's
gesture objects. Tracker still runs (and resolves) so s02
can consume by finger count at begin without re-plumbing.

#### CHANGED: Lock/reset hygiene

`clear_pointer_gestures()` (`src/udev.rs:8231`, called from
`lock()` at `src/main.rs:2130`) also drops any pending
`GestureTracker` — locking mid-swipe must not resolve an
action after the lock lands. Device removal drops the
tracker too (a pad unplugged mid-swipe has no end event
coming; waiting for one is how ghosts are made).

## 5. Security

No new trust surface: the protocol has no client objects
that act on the compositor, and forwarding changes no
existing input routing. Compositor-side gesture *actions*
arrive in e29s02, where the session-lock suppression rule
lives (an `exec_cmd` bind firing under the lock screen
would be a lock escape, so resolution is dead while
locked — s02 §4).

## 18. Verification script (local, no CI)

Local: RED fixture (`gesture_client_receives_forwarded_swipe`
fails without the global/arms), GREEN with registration +
arms; resolver table tests
(`resolve_swipe_picks_dominant_axis`); preflight.
Operator (live eswm build of this branch, real touchpad):

| # | Check | Result |
|---|---|---|
| 1 | `wayland-info` lists `zwp_pointer_gestures_v1` | PENDING |
| 2 | 2-finger pinch zooms a browser page (forwarded, s01 has no binds) | PENDING |
| 3 | 3/4-finger swipe moves nothing and does not move the cursor | PENDING |
| 4 | Physical keyboard binds + pointer motion unaffected | PENDING |

## 19. Definition of done

- [ ] Fixture test green: client receives forwarded swipe
  begin/update/end and pinch begin/update/end with scale.
- [ ] Resolver unit tests green (dominant axis, diagonal,
  sub-threshold, cancelled, pinch bands).
- [ ] Tracker cleared on lock and device removal (unit
  covered via `clear_pointer_gestures`).
- [ ] Preflight green on the branch (clippy, tests, build,
  spec-lint).
- [ ] §18 rows recorded (operator rows PASS_OPERATOR or
  explicit N/A with reason).

## 20. References

- FEATURE-GAP-COSMIC-HYPR-2026-12-06.md:35 (pointer
  gestures row: smithay ships state, effort S), :67.
- smithay 0.7 `wayland/pointer_gestures.rs` (state +
  `PointerHandle::gesture_*` forwarding), `backend/input`
  gesture traits (`fingers()`, swipe `delta_x/delta_y`,
  pinch `scale()`/`rotation()`, end `cancelled()`).
- Tacit-on-Hyprland binds this replaces under eswm:
  `tacit/session/hypr/hyprland/general.lua:82-131`.
