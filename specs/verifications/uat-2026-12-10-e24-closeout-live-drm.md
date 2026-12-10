# UAT close-out batch — e24-live-reload (2026-12-10)

Branch tip at checklist time: `3ad9554` (docs sync on `aeaa335`).
Preflight verified 2026-12-10: clippy baseline warnings only,
498 tests, build, spec-lint ok, `git diff --check` clean.
`main` == merge-base (`d6d859b`), so merge will fast-forward.

## Setup

- MacShell was removed 2026-12-10; the shell is now **tacit-shell**
  (`~/Projects/tacit-shell/run.sh`, autostarted from
  `~/.config/eswm/config.lua:23`; MacShell config preserved at
  `config.lua.bak-macshell-2026-12-10`). Checks below are adapted:
  the layer-stacking repro surfaces are tacit-shell's `quickshell:*`
  stack (Background wallpaper + bar/notch/panels) instead of
  MacShell's `macbarbg`/`macdesktop`.
- `/usr/bin/eswm` is stale (2026-12-08 00:21, pre-dmabuf-fix).
  Launch the fresh binary explicitly from a TTY:
  `~/Projects/eswm/target/debug/eswm` (built 2026-12-10, includes
  `aeaa335`). Do not run the DRM backend inside an existing
  Wayland/X11 session (VT grab).
- Automated evidence is agent-run; every row below is
  `PENDING_OPERATOR` until the operator reports it. The agent
  records the report without claiming visual passes of its own.

## A. e24s01t3 — config watch (spec §18)

| # | Check | Result |
|---|---|---|
| A1 | Edit a simple value (e.g. inner_gap) in config.lua, save: applies within ~1 s, no restart, no reload bind | PENDING_OPERATOR |
| A2 | Break the syntax, save: previous config keeps running (windows/binds unchanged) | PENDING_OPERATOR |
| A3 | Fix the file, save: new config applies | PENDING_OPERATOR |
| A4 | Repeat saves: tacit-shell autostarts exactly once per session (BUG-2026-12-10-RELOAD-AUTOSTART, fixed `dd6e856`; reloads must not re-run top-level autostart spawns) | PENDING_OPERATOR |

## B. e24s02t3 — error banner (spec §18)

| # | Check | Result |
|---|---|---|
| B1 | Break config syntax, save: red banner top-center shows the error | PENDING_OPERATOR |
| B2 | Fix the file, save: banner clears on auto-reload | PENDING_OPERATOR |
| B3 | Leave it broken: banner auto-hides after ~15 s | PENDING_OPERATOR |

## C. Layer stacking fixes (`aeaa335`, bugs 2026-12-09)

| # | Check | Result |
|---|---|---|
| C1 | Tree stack order: tacit wallpaper renders under bar/notch/panels; no surface is blanked by a lower same-band surface when windows open/close | PENDING_OPERATOR |
| C2 | Glass half (LAYER-GLASS-STACKING): current config has layer glass OFF (`glass_layers` unset, config.lua:121-145) and `layer_shadow_skip_namespaces = {"quickshell"}`, so the original opaque-quad repro cannot occur here. Ordering is locked by the `layer_decorations_*` unit test. Mark PASS_OPERATOR only if the operator re-enables a layer-glass mapping and bar content survives opening windows; otherwise record explicit N/A | PENDING_OPERATOR |

## D. BUG-2026-12-08-GAME-FULLSCREEN-FREEZE (registry: open)

| # | Check | Result |
|---|---|---|
| D1 | Relaunch Cyberpunk 2077 via Lutris fullscreen from the TTY session on the fresh binary: no freeze over several minutes of gameplay (brief first-frame hitch acceptable). Slow-probe warnings in the log are tripwires, not failures; a freeze means report the log tail | PENDING_OPERATOR |

## E. Teardown guard (`7b10b79`, 2026-12-10 08:58 abort)

| # | Check | Result |
|---|---|---|
| E1 | Abruptly kill a running app (e.g. `kill -9` a terminal) mid-session: compositor survives, log shows the teardown error caught instead of aborting | PENDING_OPERATOR |

## F. Flip-stuck on switch (`dd6e856` follow-up, BUG-2026-12-10-FLIP-STUCK-ON-SWITCH)

| # | Check | Result |
|---|---|---|
| F1 | Rapid Super+1/2/3 switching incl. empty workspaces: no ~2 s input freeze; worst switch paint ~200 ms and any `flip stuck` log line clears at ~150-200 ms (not at the next keypress) | PENDING_OPERATOR |

## Close-out sequence after the operator report

1. Record each row PASS_OPERATOR (or explicit N/A for C2) in this
   file and in the story §18 tables / bug docs.
2. Mark `e24s01t3`, `e24s02t3` passing; close e24s01, e24s02, epic
   e24 in `epic.yaml`, `release-plan.yaml`, `execution-status.yaml`.
3. Close the three registry bugs (game-freeze, glass-stacking,
   stack-order).
4. Fast-forward `main` to the branch tip; push only on separate
   operator authorisation (CI is manual-trigger only).
