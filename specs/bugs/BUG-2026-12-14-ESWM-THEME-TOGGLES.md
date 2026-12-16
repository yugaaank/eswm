---
bug_id: BUG-2026-12-14-ESWM-THEME-TOGGLES
status: fixed (operator UAT pending; IPC toggle verified live 2026-12-14)
severity: medium
priority: p2
scope: shell-integration
title: Dark/light and palette toggles do nothing under eswm (switchwall.sh + stale matugen config)
---

# BUG-2026-12-14-ESWM-THEME-TOGGLES — theme toggles dead under eswm

**Discovered:** 2026-12-14, operator report after `Super+w` wallpaper bind was
fixed. Wallpaper picker works; dark/light and other settings toggles do not.
**Security impact: NONE.** Local theme pipeline; no trust boundary crossed.

## Problem

QuickShell settings toggles (dark/light from the settings panel, quick
toggles, bar button, and palette `type` selection) do nothing under eswm.
The QML handlers fire, but no colors change.

## Root Cause Analysis (4-phase)

### Reproduce

- `Super+w` fires and opens the wallpaper selector (bind and `qs ipc` path are
  fine; root cause is downstream of input).
- Toggle dark/light in settings: `Appearance.m3colors.darkmode` never changes.
- Running `~/.config/quickshell/ii/scripts/colors/switchwall.sh --mode light
  --noswitch` by hand shows the failure path.

### Isolate

- All theme toggles call `Directories.wallpaperSwitchScriptPath` (`switchwall.sh`).
- That script's color generator uses `source $ILLOGICAL_IMPULSE_VIRTUAL_ENV/bin/activate`.
- Environment of the live QuickShell process (PID 810175) has
  `XDG_CURRENT_DESKTOP=eswm`, `WAYLAND_DISPLAY=eswm-test`, but **no**
  `ILLOGICAL_IMPULSE_VIRTUAL_ENV`. Under Hyprland it is set by
  `~/.config/hypr/hyprland/env.lua`, which eswm never reads.
- `source /bin/activate` fails; system `python3` runs `generate_colors_material.py`
  and dies with `ModuleNotFoundError: No module named 'materialyoucolor'`
  (the dependency exists only in `~/.local/state/quickshell/.venv`).
- `~/.config/matugen/config.toml` is stale: it only carries the old
  `tsugumori` template. The repo's `m3colors` template that renders
  `~/.local/state/quickshell/user/generated/colors.json` is not installed, and
  `~/.config/matugen/templates/colors.json` is absent. `MaterialThemeLoader`'s
  `FileView` watches a file that is never written.
- `eswm-support` commit `507b78d` deliberately rerouted wallpaper application
  away from `switchwall.sh` because it writes shared Hyprland session state
  (config.json, matugen outputs, gsettings). Theme toggles were left on the old
  path — hence wallpaper works and theme does not.

### Hypothesize

1. Missing venv env var → python generator fails. Falsification: run generator
   with venv python; it succeeds. CONFIRMED.
2. Missing matugen `m3colors` template → colors.json never rendered.
   Falsification: inspect installed matugen config/templates. CONFIRMED.
3. Input/keybind broken. Falsification: `Super+w` reaches `qs ipc`; selector
   opens. REJECTED.

### Verify

- `materialyoucolor` imports only under `~/.local/state/quickshell/.venv`.
- Repo has `dots/.config/matugen/templates/colors.json` and an `m3colors`
  template block in its `dots/.config/matugen/config.toml`; installed copies
  are missing/stale.
- Single verified root cause: theme toggles still use the Hyprland-only
  `switchwall.sh` pipeline, whose two external prerequisites (venv env var,
  matugen template) are absent under eswm.

**Risk level:** Medium (several QML call sites, but each is a one-line reroute).

## Fix approach

Keep the `eswm-support` design: do not call `switchwall.sh` from eswm. Add a
colors-only generator (`eswm-colors.sh`) that renders the ii theme JSON with
matugen and the venv python, writing **only** an eswm-specific colors file.
No gsettings, no config.json write, no Hyprland/kitty state. Route every theme
toggle through `MaterialThemeLoader` with an eswm guard. Install the missing
matugen template into the user config for both sessions.

## TDD Fix Plan

1. **RED**: `eswm-colors.sh dark|light` exits non-zero on a bad mode and
   produces a valid JSON file with the requested mode's palette.
   **GREEN**: add the script with a temp matugen config and venv python call.
   **verify**: run it for both modes; `jq -e .` the output; diff palettes.
2. **RED**: `MaterialThemeLoader` reads the eswm-specific colors path under
   eswm and the shared path elsewhere.
   **GREEN**: make `filePath` desktop-aware; add `setMode(mode)`.
   **verify**: QML lint / live toggle.
3. **RED**: every theme toggle calls `MaterialThemeLoader.setMode()` so eswm
   never reaches `switchwall.sh`.
   **GREEN**: reroute the five call sites.
   **verify**: grep no `wallpaperSwitchScriptPath --mode` remains in toggle UI.
4. **RED**: installed matugen config carries the `m3colors` template.
   **GREEN**: install config + colors.json template (backup existing config).
   **verify**: `matugen` writes `colors.json` when run directly.

**REFACTOR**: centralize all mode toggles in `MaterialThemeLoader`.

## Acceptance Criteria

- [ ] Dark/light toggles visibly change the QuickShell theme under eswm.
- [ ] No eswm toggle writes gsettings, `illogical-impulse/config.json`, or
      Hyprland/kitty state.
- [ ] Hyprland session theme files are untouched by eswm toggles.
- [ ] All new checks pass.
- [ ] Existing tests/build still pass.

## Resolution

Implemented on `dots-hyprland` branch `fix/eswm-theme-toggles`:

- Added `scripts/colors/eswm-colors.sh`: colors-only matugen run into
  `colors-eswm.json`, optional hex accent override, no gsettings/config.json/
  Hyprland state. Rejects bad mode/color; `bash -n` clean.
- `MaterialThemeLoader` now has `eswm` detection, an eswm-specific `filePath`,
  and a single `setMode(mode, color)` door for every toggle.
- Rerouted all theme toggles: DarkModeToggle, LightDarkPreferenceButton,
  UtilButtons, QuickConfig (both modes + palette type + wallpaper picker),
  LauncherSearch (dark/light/accentcolor).
- Installed the missing matugen `m3colors` template and `colors.json` into
  `~/.config/matugen/` (old config backed up as
  `config.toml.bak-eswm-<date>`).

**Verification (2026-12-14):** running the script in both modes produced valid
JSON with distinct palettes; `qs ipc call theme toggleLightDark` rewrote
`colors-eswm.json` (mtime + background changed light→dark) with the live
QuickShell instance, proving the new path is active. No `switchwall.sh --mode`
calls remain in toggle UI except the intentional non-eswm branch.
`cargo clippy && cargo test (525) && cargo build` green in eswm.

**Operator UAT remaining:** click dark/light in the settings UI and confirm the
shell visibly recolours; check the Hyprland session's theme files are untouched.
