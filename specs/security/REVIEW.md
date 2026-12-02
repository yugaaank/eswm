# Security Review — e11 Phase 0

**Branch:** `e11-proper-de-phase0` (`610b108..daf9631`)
**Date:** 2026-11-28
**Risk:** P3 (environment publication; no auth or credential boundary)
**Security impact:** NONE

## Scope

- `src/session_env.rs`: ten identity/guard tests and the implementation that
  snapshots the systemd user environment, exports four identity variables to
  the systemd user and D-Bus activation environments, and restores only
  ownership-matched values on shutdown. Opt-out via `ESWM_NO_SD_VARS`.
- `src/udev.rs`: installs the external export guard at `run_udev()` startup so
  it drops on every exit path.
- `resources/eswm-portals.conf`, `docs/session.md`, e11 specs and UAT record.

## Findings

- **HIGH (≥8 confidence):** none.
- **MEDIUM/LOW:** none identified.
- No secrets, credentials, auth checks, deserialization, network access, new
  dependencies or generated-target edits. Child env changes preserve values a
  caller set explicitly, so eswm cannot clobber a caller's `WAYLAND_DISPLAY`.

## Notes

- Every external command is built as data and executed with `Command::status`
  or `Command::output`; no shell string interpolation. Arguments are the four
  fixed identity keys, their fixed values, and values read back from the
  systemd user manager. No key content or secret reaches a log or socket.
- `current_external_environment()` spawns `systemctl --user show-environment`
  and discards everything except the four identity keys before storing or
  acting on it; other environment values are never logged or exported.
- Failed or missing tools only produce a warning and a skipped restore; they
  never fail startup or turn a warning into a silent success claim.
- D-Bus has no unset primitive, so a previously absent identity variable is
  cleared to an empty string in the activation environment. systemd uses
  `unset-environment` outright. This is documented in `docs/session.md`.
- The ownership guard compares the current external value against eswm's own
  before restoring, so a value a user changed during the session is left
  alone. This is the same rule proven in-process by the earlier unit test.
- The external restore is unit-covered and was confirmed on the post-review
  build by the operator (`its working i have confirmed`). No remaining
  verification gap.

---

# Security Review — e15 window animations (pre-merge addendum)

**Branch:** `e15-window-animations` (`af6058d..0333afc`, 30 commits)
**Date:** 2026-12-03
**Risk:** P3 (render-path animation, focus restore, one Lua config key)
**Security impact:** NONE

## Scope reviewed

`src/anim.rs` (new), `src/wm.rs` (focus history, MRU restore, presence,
workspace motion), `src/main.rs` (render-path alpha/scale/slide application,
close snapshots), `src/udev.rs` (frame scheduling, Alt+Tab dispatch,
titlebar actions), `src/lua_state.rs` (`es.config { alt_tab_scope }`).

## Findings

- No `unsafe` blocks, no new process spawn, no file I/O, no network, and no
  new dependencies were added; three unused dependencies (`image`, `resvg`,
  `cosmic-text`) were removed. The added-lines scan over the branch diff
  found no risky patterns.
- The `.exec()` occurrences in the diff are the pre-existing `mlua`
  `lua.load(...).exec()` test/CLI pattern, unchanged in trust position.
- `alt_tab_scope` accepts only `workspace`/`global`, rejects unknown values
  with a named Lua error, and leaves the live config untouched on rejection
  (`config_alt_tab_scope_validates_and_applies`).
- Animations are render-only: client configure geometry stays authoritative,
  close snapshots are non-interactive and pruned, and input hit-testing uses
  target rects, not animated offsets.
- Focus changes (close handoff via MRU preferring the closed window's
  workspace, Alt+Tab scoped cycling, restore-on-Alt-Tab) touch no
  privilege boundary and no IPC wire shape; event payloads keep their
  existing fields.
- No secrets, credentials, or tokens were introduced or removed.

## Verdict

PASS — no HIGH findings. No security exceptions required. Live DRM UAT was
operator-confirmed 2026-12-03 (all twelve §18 rows PASS_OPERATOR).
