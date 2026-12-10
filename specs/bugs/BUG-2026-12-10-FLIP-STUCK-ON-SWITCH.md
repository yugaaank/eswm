# BUG-2026-12-10-FLIP-STUCK-ON-SWITCH: workspace switch can freeze input ~2 s (lost vblank, watchdog starved)

title: Flip queued on workspace switch never gets its vblank; loop sleeps until next input
status: closed (operator UAT PASS 2026-12-10)
severity: medium
risk: low
scope: main loop / DRM flip gate (src/udev.rs)
reported_by: operator (log check request 2026-12-10)
date: "2026-12-10"

## 1. Reproduce

Live session 2026-12-10 09:12:11Z (fresh `target/debug/eswm`,
tacit-shell), log `~/.local/state/eswm/eswm.log`. Rapid workspace
switching (Super+1/2/3), worst landing on an empty workspace:

- 09:13:59.544Z Super press, switch -> ws2 logged. Silence until
  09:14:01.538Z, then: `loop blocked 1962 ms with redraw pending`,
  `flip stuck 1963 ms without a vblank; clearing in-flight gate`,
  `workspace switch paint: 1966.8 ms after keypress` (ws2, 0 windows),
  `presented 1967 ms after commit/input (late)`.
- Repeats: 09:14:06 flip stuck 343 ms (loop blocked 330 ms);
  09:14:13 flip stuck 1777 ms; 09:14:20 flip stuck 1958 ms
  (loop blocked 1947 ms). Smaller siblings on other switches:
  presented 224/238/155 ms after commit (late) at 09:13:12, 09:13:15,
  09:14:03 — each immediately after a switch paint of 34/51/35 ms.
- Steady state between stalls is healthy: 300 frames/5 s (60 fps),
  0.8-1.7 ms avg render, queue 0.1-0.2 ms, 0 queue errors, input
  max 16-18 ms (= one frame). No dmabuf/import errors in the window.

Operator-visible symptom: keyboard/pointer dead for up to ~2 s after
a workspace switch, then everything lands at once.

## 2. Isolate

- Every stall warn follows a workspace switch within the same second;
  the four big ones land on empty workspaces (`windows=0`).
- Render cost is not the cause: avg/max frame times in stall ticks
  are normal (0.8-0.9 ms avg). The time is spent blocked, not drawing.
- The watchdog itself works when it runs (clears the gate, repaints,
  presents 1967 ms after input) — it just runs ~1.8 s late. Its
  threshold is 150 ms (`STUCK_FLIP_MS`, src/udev.rs loop), so a
  1963 ms detection means the loop body did not iterate for ~1.8 s.

## 3. Root cause

Verified mechanism (lost-vblank trigger itself unproven):

1. `queue_frame` Ok sets `frame_in_flight = true` + `queued_at`
   (`render_surface`, src/udev.rs). The gate clears on the DRM
   pageflip/vblank event.
2. On the painted path (`painted_all`, main loop) the loop sets
   `redraw_needed = false` and blocks in `dispatch(None)`. The 50 ms
   wake timer is only armed on the deferred path — so if the vblank
   event is lost/delayed, nothing wakes the loop.
3. The stuck-flip watchdog lives inside the deferred branch after a
   dispatch that returned with `redraw_needed` still set. An idle
   wake `continue`s past it. Only an unrelated event (next keypress,
   client commit) returns from dispatch, letting the watchdog fire —
   hence stalls sized by time-to-next-input, observed 330-1963 ms.

Why vblank events go missing around rapid/empty workspace switches
is not established (kernel/driver pageflip loss is a known mode the
existing watchdog comment already anticipates). The fixable defect
is the unbounded sleep: a lost vblank should cost ~150-200 ms, not
until the next input.

Security impact: NONE — local compositor loop only.

## 4. Fix plan

- Arm the one-shot wake timer whenever a flip is in flight, including
  after a successful paint (not only on the deferred path).
- Run the stuck-flip watchdog on wake regardless of `redraw_needed`
  (today an idle wake skips it via the `continue`).
- Extract the age test into a pure helper
  (`stuck_flip(queued_at, now)` against `STUCK_FLIP_MS`) with unit
  tests: fresh flip not stuck, stale flip stuck, no flip not stuck.
- Keep the deferred-path timer drop semantics (one bounded timer per
  failed iteration; no self-rescheduling pile).

## Fix landed (2026-12-10)

RED `9bf31cf` (stuck_flip truth table), GREEN: `stuck_flip` +
`STUCK_FLIP_MS` extracted near `loop_stall`; `clear_stuck_flips`
scan shared by both paths; idle wake (no redraw pending) now runs
the watchdog and re-arms the 50 ms timer while a flip waits;
painted path arms the timer when a flip is in flight. A lost
vblank now costs ~150-200 ms of deferral, bounded, instead of a
sleep until the next input event. (The keypress was never the
watchdog's employee.)

## 5. Verify

- Unit: new `stuck_flip` truth table; existing redraw-state tests.
- Full preflight.
- Operator UAT (folds into the e24 close-out batch):
  rapid Super+1/2/3 switching incl. empty workspaces — worst
  switch paint should drop from ~1960 ms to ~200 ms, and the log
  should show `flip stuck` clears at ~150-200 ms instead of at the
  next keypress.
