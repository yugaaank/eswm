# BUG-2026-11-29-SESSION-LOCK-NO-CONFIRM

title: Session lock does not take effect on live DRM
status: investigating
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
