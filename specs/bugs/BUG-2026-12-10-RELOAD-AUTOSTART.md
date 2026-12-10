# BUG-2026-12-10-RELOAD-AUTOSTART: config reload re-runs autostart spawns

title: Every live config reload spawns another copy of autostart commands
status: closed (operator UAT PASS 2026-12-10)
severity: medium
risk: low
scope: Lua config reload / spawn APIs (e24s01 watcher fallout)
reported_by: operator
date: "2026-12-10"

## 1. Reproduce

Live DRM session on the e24 branch (config watcher active):

1. Start eswm; tacit-shell autostarts once via
   `es.dsp.exec_cmd(".../tacit-shell/run.sh")` (config.lua top level).
2. Save any edit to `~/.config/eswm/config.lua`.
3. The watcher reloads (correct), and the shell autostarts **again** —
   a second shell session stacks on the first. Each save adds another.

Operator report 2026-12-10: "the reload starts my shell sessions
twice, is there any way to make it not do that"

## 2. Isolate

- Reload path: `State::reload_lua_config` (`src/main.rs`) re-executes
  the whole file in the same Lua VM via `lua_state::reload_lua_config`
  -> `_do_file`. Declarative state (binds/hooks/rules/decoration) is
  staged and replaced; that part is correct.
- `es.dsp.exec_cmd` and `es.exec` (`src/lua_state.rs`) spawn
  immediately and unconditionally when called. At config top level
  they are autostart lines, so re-execution re-spawns them. Binds are
  unaffected (they store the command string and spawn at press time).
- Same defect class, second bite: spawns during a reload that later
  fails were not rolled back either (binds roll back, children don't).

## 3. Root cause

Verified single cause: no distinction between the startup load and a
reload execution for side-effecting spawn calls. Every reload is a
full file re-execution, so top-level spawns repeat by construction.

Security impact: NONE — local config author already controls spawns;
this is a correctness foot-gun, not an exposure.

## 4. Fix

- Thread-local reload-depth guard (`ReloadSpawnGuard`) armed for the
  duration of `reload_lua_config`'s `_do_file` execution.
- `es.dsp.exec_cmd` and `es.exec` return immediately while the guard
  is armed. Startup load (`udev.rs` `_do_file`) and all runtime calls
  (binds, hooks) are outside the guard and spawn as before.
- Semantics recorded in README/config.example: autostart spawns run
  at session start only; to run a newly added autostart line, restart
  eswm. (Yes, every save used to adopt another shell.)

## 5. Verify

- `cargo test --bin eswm config_reload_does_not_rerun_autostart_spawns`
  — RED before the guard (reload recreated the marker), GREEN after;
  startup-load spawn asserted in the same test.
- Full preflight: `cargo clippy --all-targets && cargo test && cargo build`.
- Operator UAT (folds into e24s01t3): fresh build, save config.lua
  edits repeatedly — tacit-shell must start exactly once per session.
  Interim workaround on old builds: wrap the autostart line in a Lua
  global guard (`if not _eswm_autostarted then ... end`); the same VM
  persists globals across reloads.
