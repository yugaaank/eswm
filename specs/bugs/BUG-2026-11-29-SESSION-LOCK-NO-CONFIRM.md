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

Instrument the three decision points, rebuild, and rerun UAT. Record which
log lines appear and close this section with the single confirmed cause.

Status: pending operator run with instrumented binary.
