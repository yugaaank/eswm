# e24s01 — Config file watcher + error capture

**id:** e24s01
**title:** Config file watcher + error capture
**type:** feat
**risk:** P2
**context:** domain
**maturity:** 3 (Countable)
**bcps:** 5
**delta:** ADDED
**status:** in_progress

## 1. Summary

Watch `config.lua` mtime on a 500 ms calloop timer; after a 300 ms
quiet period, run the existing `State::reload_lua_config` path.
Record the outcome in `State.config_error: Option<(String, Instant)>`
(success clears, failure stores the error) for e24s02's banner.

## 2. Problem

Reload exists (Lua `es.config.reload()`, IPC `config.reload`) but
nothing triggers it on save, and failures only reach the log — the
operator edits the file, sees no change and no reason why.

## 3. Goal

- Save → applied within ~1 s, no restart, no keybind.
- Broken save → previous config keeps running (existing rollback),
  error retained in state for the banner.
- Editor atomic saves (write temp + rename) and mid-write partials
  do not reload garbage more than once.

## 4. Scope

- `State` fields: `config_mtime`, `config_change_since`,
  `config_watch_baselined`, `config_last_poll`,
  `config_error: Option<(String, Instant)>`.
- Pure `config_watch_decision(prev, cur, since, now)` (NoChange /
  Pending / Reload) + `poll_config_reload_at(state, now)` doing
  stat → decision → reload + `queue_config_reloaded`.
- calloop recurring timer (500 ms, `TimeoutAction::ToDuration`)
  inserted at udev init; callback polls. (The main loop blocks in
  `dispatch(None)` when idle, so a loop-body poll would never run.)
- `State::reload_lua_config` wrapper records/clears `config_error`
  on every path (watcher, IPC, Lua command) — one capture point.
- Startup load failure (udev init `_do_file` Err) also records
  `config_error`; missing file at startup stays silent (defaults).

## 5. Out of scope

- inotify (mtime poll is enough at this scale), multi-file configs.
- Applying output hotplug/mode changes beyond what reload already
  applies today (scales, positions, keyboard, input, decoration,
  rules, binds).

## 8. Zoom-out

- **udev init + main loop** — purpose: backend lifecycle. Contracts:
  timer source inserted once; poll is cheap when nothing changed
  (one stat per 500 ms, decisions pure).

## 10. Reason for depth

One `poll_config_reload_at` drives both the timer and tests with
synthetic instants — no sleeps, no threads, debounce logic stated
in exactly one pure function.

## 12. Steps

1. RED: `config_watch` tests (decision truth table + poll
   reloads-on-save / records-error-on-break over a temp file).
2. GREEN: fields + decision + poll + timer + error capture.
3. OPERATOR UAT per §18.
4. Full preflight.

## 13. Test plan

- Pure: decision table (baseline, first change pending, quiet
  reload, still-changing stays pending by construction of caller).
- Fixture: temp config file; valid edit applies (decoration value
  changes), invalid edit rolls back + `config_error` set, next
  valid edit clears it.

## 18. Verification script (local, no CI)

Local: RED/GREEN verifies; preflight; spec-lint. Operator (live DRM),
rows PENDING_OPERATOR:

| # | Check | Result |
|---|---|---|
| 1 | Edit a simple value (e.g. inner_gap) in config.lua, save: applies within ~1 s, no restart, no reload bind | PENDING_OPERATOR |
| 2 | Break the syntax, save: previous config keeps running (windows/binds unchanged) | PENDING_OPERATOR |
| 3 | Fix the file, save: new config applies | PENDING_OPERATOR |

## 19. Definition of done

- [ ] Watcher reloads on save; broken saves roll back + record error.
- [ ] §18 operator rows recorded PASS_OPERATOR or explicit N/A.
- [ ] Preflight and spec-lint green.

## 20. References

- `src/main.rs` `State::reload_lua_config`, `queue_config_reloaded`
- `src/lua_state.rs` `reload_lua_config` (rollback), `_do_file`
- `src/udev.rs` startup load + main loop
