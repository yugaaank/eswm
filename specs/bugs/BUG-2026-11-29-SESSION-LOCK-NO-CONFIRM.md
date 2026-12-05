# BUG-2026-11-29-SESSION-LOCK-NO-CONFIRM

title: Session lock does not take effect on live DRM
status: fixed
severity: high
risk: medium
scope: session / input
reported_by: operator UAT

## 1. Reproduce

- Branch `e13-proper-de-phase1`, binary built and installed at 16:08 IST.
- Start eswm on a spare VT, trigger `hyprlock --immediate --verbose` from Lua.
- Observed: screen stays visible, normal windows remain interactive.
- `grep -aE 'session lock|lock request|lock confirmed' ~/.local/state/eswm/eswm.log`
  returns nothing; the log ends with a normal quit.

## 2. Isolate

The installed binary contains the confirmation string, so t5/t6 code is
present. Silence in the log is expected for the request path today: only the
confirmation logs. Decision points are `SessionLockHandler::lock`,
`State::mark_session_output_cleared`, and `SessionLocker::lock()`.

## 3. Hypotheses

| # | Hypothesis | Falsification |
|---|-----------|---------------|
| 1 | hyprlock never sends the `lock` request (missing protocol or bad env) | After instrumentation, no "session lock requested" log |
| 2 | Request arrives, cleared-frame gate never fires (name mismatch or no queued frame) | Request log present, no "output ... cleared" log |
| 3 | Confirmation fires but the client cannot finish because lock surfaces are not rendered | Confirmation log present, client still does not lock |

## 4. Verify

Instrumented binary was installed and the log was fresh, but no session-lock
lines appeared. Hypothesis 1 confirmed: the client never sent a request.

Running the configured command directly showed:
`hyprlock --immediate --verbose` → `Failed parsing argument --immediate,
value --verbose is not an int`. `--immediate` is deprecated and consumes the
next token as an integer, so hyprlock exited before connecting. Correct form
is `hyprlock --grace 0 --verbose`, which connects normally.

Fix applied to `~/.config/eswm/config.lua` on the operator's machine; no eswm
source change is needed for this cause.

A second run with the corrected keybind still produced no lock lines.
`~/.local/state/eswm/spawn.log` showed repeated
`Config path error: Could not find config` from hyprlock, so it exited before
connecting. A minimal `~/.config/hypr/hyprlock.conf` was added with a plain
black background and an input field, avoiding screenshot/screencopy features
eswm does not provide. Parsing was verified with a deliberately absent
Wayland display: hyprlock now reaches the connection step and reports only
"Couldn't connect to a wayland compositor".

A third run bound `ext_session_lock_manager_v1`, logged "Running on eswm",
then crashed inside hyprlock with SIGSEGV. coredumpctl backtrace has no
symbols; addr2line resolves only a C++ `std::any` template, so the crash is in
the client, not a Wayland protocol error from eswm.

A protocol-only probe at `/tmp/opencode/lockprobe/target/debug/lockprobe` sends
`ext_session_lock_manager_v1.lock`, waits for `locked`, then immediately sends
`unlock_and_destroy` so it cannot leave the session locked. Running it against
eswm will decide whether the compositor side works.

The probe run confirmed the compositor side: `COMPOSITOR CONFIRMED LOCK`,
`PASS: session lock accepted by compositor`. It then exited immediately after
`sent unlock_and_destroy`, before eswm dispatched that request, so the session
stayed locked and normal windows were hidden while dock entries remained —
exactly the reported symptom. ext-session-lock intentionally keeps the session
locked when the lock client dies, so this is not an eswm defect.

The probe then confirmed the lock but warned `no finished event within 3
seconds`, while eswm logged `session unlock requested`. Root cause 4: smithay
sends `finished()` only for a failed lock; a successful unlock must send it
from the handler. `ExtSessionLockV1` is now retained on `State` and `unlock()`
calls `finished()`. `mark_session_output_cleared` also returns early once no
confirmation is pending, stopping 500+ repeated log lines per session.

Verification for this fix is live/probe evidence; no automated regression test
covers the `finished` event. The probe must be rerun after installing the fix
to confirm `PASS: compositor released the lock`.

Status: four root causes confirmed and fixed; final probe rerun pending.
hyprlock itself remains unusable (segfault).

## 5. Update 2026-12-05 — input isolation was missing

Static analysis for the e13s01 live UAT found that even with the
confirmation handshake fixed, a locked session was still soft:

1. Lock surfaces received no input at all: `pointer_focus` returned `None`
   while locked and `keyboard_focus_set` cleared focus instead of pointing
   at the lock surface — the password prompt could never be typed into. The
   old "NothingToDo means no confirmation" hypothesis is stale:
   `mark_session_output_cleared` already runs whenever a frame queues.
2. Compositor gestures stayed live behind the lock: titlebar buttons,
   dock click-to-focus/minimize, click-to-focus and Super+drag all acted on
   windows while `session_locked`.
3. User Lua keybinds fired while locked (`process_shortcut` never checked).
4. Layer surfaces could steal keyboard focus while locked (commit path and
   `update_keyboard_focus` had no lock gate).
5. `xdg_activation` could focus/restore windows while locked, and an xdg
   popup grab could take the seat from behind the lock screen.

Fix (2026-12-05, branch `e15-minimize-shrink`):

- `src/udev.rs`: new `lock_surface_under` (smithay
  `utils::under_from_surface_tree`; output origin from `layer_outputs`
  with wm geometry fallback); `pointer_focus` returns only
  the lock surface while locked; the press path delivers motion+button to
  the lock surface and returns early; `process_shortcut` forwards to clients
  while locked except built-in emergency-quit/VT-switch; new
  `keyboard_focus_set_lock` (focused output's lock surface, else first) used
  by `keyboard_focus_set` and `keyboard_focus_set_layer` while locked;
  `drag_update`/`update_resize_cursor` early-return while locked; new
  `UdevData::clear_pointer_gestures`.
- `src/main.rs`: `lock()` clears pointer gestures, dismisses the popup
  grab, and re-points keyboard focus; `new_surface()` re-points focus at
  the freshly mapped lock surface; `unlock()` calls
  `update_keyboard_focus()` to restore the focused toplevel; that function
  early-returns to lock focus while locked; `request_activation` and popup
  `grab` are denied while locked; the layer-commit focus path is gated.

Tests: `session_lock_keyboard_focus_never_lands_on_window` and
`session_lock_handshake_confirms_after_clear` (real client: bind → lock →
lock surface → cleared → `locked` → unlock). Full suite 426 passed,
clippy clean of new warnings, build green.

Status: input-isolation causes fixed; live DRM UAT (typing into the lock
client, Super+Return and titlebar/dock clicks behind the lock) still
pending operator confirmation — checklist in
`specs/verifications/uat-2026-11-29-e13s01-session-lock.md`.

### 2026-12-05 follow-up — hyprlock still segfaulted before sending `lock`

Operator retest after the input-isolation fix: hyprlock still SIGSEGV
(coredumps 19:30:42/19:30:45/19:31:14/19:34:18 IST), but hyprlock works on
Hyprland. `WAYLAND_DEBUG=1` capture (`~/hl.log`) shows hyprlock binding all
globals including `ext_session_lock_manager_v1`, completing its dmabuf
feedback roundtrips, and dying right after the final sync callback — it
never sent the `lock` request (eswm log has no `session lock requested`
line in any run). Crash frames resolve to
`std::any::_Manager_internal<void*>::_S_manage`.

Root cause (hyprlock 0.9.7 source): `screencopyRequired()` is true by
default (animations + fadeIn/fadeOut enabled), so `run()` calls
`enqueueScreencopyFrames()` → `CScreencopyFrame::capture()` →
`g_pHyprlock->getScreencopy()->sendCaptureOutput(...)` with **no null
check**. eswm does not advertise `zwlr_screencopy_manager_v1`, so
`getScreencopy()` returns null and the generated wrapper dereferences its
empty `std::any` user-data — the `_S_manage` segfault. On Hyprland the
manager exists, so the same config works there.

Fix applied to operator config `~/.config/hypr/hyprlock.conf`:
`general { disable_screencopy = true }` (background is a solid color
anyway; parse verified — hyprlock now reaches the wayland-connect step).
Implementing `wlr-screencopy` in eswm is out of scope for e13s01.
Operator retest of the live lock UAT still pending.

### 2026-12-05 follow-up — lock surface invisible (no frame callbacks)

With screencopy disabled hyprlock locked successfully (eswm log:
`session lock requested → output cleared → lock confirmed`; hyprlock
spawn log: `onLockLocked called`, `PAMPROMPT`, auth failed once then
succeeded — keyboard routing to the lock surface works). But the screen
showed the bare desktop with all windows gone: the lock surface stayed
transparent forever.

Root cause: `State::frame_callbacks` in `src/udev.rs` paced frame
callbacks to drawn windows and layer surfaces only — never to lock
surfaces. hyprlock paces its fade-in on frame callbacks, so it stuck at
alpha≈0 while the wallpaper (Background band) showed through and
windows stayed hidden (`placed` is cleared while locked).

Fix: send frame callbacks to `lock_surfaces` too. Also stopped clearing
`intercepted_keys` in `clear_pointer_gestures` — that broke
press/release symmetry for intercepted binds (Super+L release reached
hyprlock as a stray release). 426 tests pass; live retest pending.

### 2026-12-05 follow-up — still invisible: missing lock-surface configure

Retest after the frame-callback fix: still invisible. hyprlock's spawn
log showed no `configure with serial …` line at all. Root cause: smithay
never sizes lock surfaces itself — `SessionLockHandler::new_surface`
must call `surface.with_pending_state(|s| s.size = Some(output_size))`
and `send_configure()` (smithay's later `send_configure()` then no-ops).
eswm's handler did neither, so its `send_configure()` found no pending
state and sent nothing; hyprlock's `readyForFrame` stayed false and it
never committed a buffer. The frame-callback omission was real but
secondary (hyprlock had nothing to pace yet).

Fix in `new_surface`: set pending size from the wm output geometry and
send the configure. The handshake test now also asserts the client
receives `configure(1280x800)` for the virtual output.

### Resolution 2026-12-05

Operator live retest after `e7abb85`: "yes working" — hyprlock prompt
visible, password unlocks, windows restored. All §18 UAT rows recorded
PASS_OPERATOR in `specs/verifications/e13s01-verify.yaml`; e13s01t7
passing; story e13s01 completed. Bug closed.
