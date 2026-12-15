# Impact — eswm shell swap: illogical-impulse (ii) → kit

## Target

`~/.config/eswm/config.lua` (live, outside repo): replace the
dots-hyprland illogical-impulse shell config with the proven
kit-on-eswm config (`~/.config/eswm/config_main.lua.bak`,
backed-up kit config from 2026-12-14). Current ii config is
first copied to a dated `.bak-…-illogical-prekit` backup in the
same directory (established swap pattern in that directory's
headers), so rollback is one `cp` back. No Rust code changes.

## Dependents

- `src/lua_state.rs` Lua API — every `es.dsp.*` setter and
  `es.config` key used by the kit config (`set_terminal`,
  `set_window_opacity_*`, `set_output_scale`, `animation`,
  `glass_layers`, `layer_shadow_skip_namespaces`, pointer/
  touchpad accel) verified present by grep on this branch.
- kit QML (`~/Projects/kit`) IPC handlers — targets/functions
  used by the config (`sidebarRight.toggle`,
  `wallpaperSelector.toggle`, `session.toggle`, `lock.activate`,
  `search.*` via vicinae scripts) verified present in the
  current kit tree; `EsBackend.qml`/`WM.qml` now detect eswm
  natively (the old "Hyprland-only inside" note in the backup
  header is stale and is corrected on install).
- kit autostart: `~/Projects/kit/run.sh` (registers `qs.*`, sets
  `KIT_SHELL`/`QML_IMPORT_PATH`); scripts `vicinae-launch.sh`,
  `screenshot-frozen.sh`, `settings/open.sh` present+executable;
  binaries qs/vicinae/kitty/nautilus/helium-browser/hyprlock
  present.
- Hyprland session: unaffected (separate `~/.config/hypr/`
  config; kit instance already running there is untouched).

## Affected Stories

- None in `specs/release-plan.yaml` — shell choice is operator
  config, not a compositor story. Context only: e13 (proper-DE
  phase 1) shipped the native control/IPC surface kit's
  EsBackend now consumes.

## Test Coverage

- `cargo clippy --all-targets && cargo test && cargo build`:
  green (525 passed) after a 1-line quick-fix for a red gate
  found by preflight (`clippy::iter_skip_zero` at
  `src/udev.rs:1628`, committed separately as 6c21878).
- Gap: live eswm config load is operator UAT only — DRM/libseat
  must never run from inside this Hyprland session (CONVENTIONS
  § Never), and eswm is not running now (stale socket refuses
  connections), so `esctl reload` proof is unavailable here.
  Mitigation: Lua syntax check + API/IPC grep validation, and
  the source file is the config previously run on eswm.

## Risk: Low

Data-only swap of a previously-used config file with a
byte-identical backup for rollback; no code, API, or IPC shape
changes (all referenced surfaces re-verified present).

## Recommended action

Proceed: timestamped backup of the ii config → install kit
config (header/swap-back lines updated to name the new backup)
→ syntax + grep verification → operator UAT at next eswm login
(kill any running ii `qs` first if present, since
`config_reloaded` does not rerun autostart spawns).
