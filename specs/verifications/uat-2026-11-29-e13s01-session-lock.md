# e13s01 — live DRM session-lock UAT checklist

Agent-run live DRM is forbidden (VT grab from inside an existing session).
Run these rows from a spare TTY with the rebuilt binary, then record each row
in `specs/verifications/e13s01-verify.yaml` as PASS_OPERATOR or explicit N/A.
Never mark a row PASS without observing it.

## Setup

1. Build and install the branch binary: `cargo build --release`.
2. Start eswm on a spare VT: `Ctrl+Alt+F3`, log in, run `./target/release/eswm`.
3. Have a session-lock client ready. With hyprlock, the correct command is
   `hyprlock --grace 0 --verbose`. Do **not** use `--immediate --verbose`:
   deprecated `--immediate` consumes `--verbose` as an integer and hyprlock
   exits before connecting. hyprlock also needs a `hyprlock.conf`; a minimal
   one is at `~/.config/hypr/hyprlock.conf` with a plain colour background so
   it does not ask eswm for screencopy.

## Rows

| # | Check | Expected |
|---|-------|----------|
| 1 | Lock client binds `ext_session_lock_manager_v1` | Registry lists the global; lock request is accepted |
| 2 | Screen after lock request | Client pixels are gone; no normal window content remains on any output |
| 3 | Lock confirmation timing | `session lock confirmed after all outputs cleared` appears in the log only after the cleared frame |
| 4 | Pointer while locked | Clicking where a normal window was does not focus or interact with it |
| 5 | Keyboard while locked | Typing does not reach a normal window |
| 6 | Unlock | Lock ends, normal windows render again, focus returns to the previous window |
| 7 | Shutdown log | No ERROR lines, no repeated lock requests, no stale lock state |

## Notes

- Lock surfaces themselves are not rendered yet; that comes with the next
  proper-DE story. Row 2 is expected to show a blank screen, which is the
  intentional safe state until lock-surface rendering lands.
- Multiple-output rows need hardware with more than one output. If only one
  display is available, record the extra-output part as explicit N/A, not PASS.
