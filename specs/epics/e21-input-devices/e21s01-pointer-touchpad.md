# e21s01 — Pointer and touchpad libinput configuration (global)

**id:** e21s01
**title:** Pointer and touchpad libinput configuration (global)
**type:** feat
**risk:** P2
**context:** domain
**maturity:** 3 (Countable)
**bcps:** 5
**delta:** MODIFIED
**status:** completed

## 1. Summary

Every pointer device — mice included — gets configurable sensitivity,
acceleration profile, handedness, natural scroll and middle-button
emulation; touchpads additionally get DWT, tap-drag/drag-lock,
clickfinger, tap button map, scroll method/button/lock and middle
emulation toggles. Settings apply at device-add **and** live on
config reload.

## 2. Problem

Only touchpads are configurable today (`touchpad = {tap,
natural_scroll, speed}`), only at device-add time, with drag/DWT/
scroll-method hardcoded. Mice run whatever libinput defaults:
no sensitivity, profile, handedness or scroll knobs at all.
(Hyprland comparison: `specs/tech-architecture/INPUT-CONFIG-HYPR-COMPARISON.md`.)

## 3. Goal

```lua
es.config {
  pointer = {
    sensitivity = 0.0,            -- accel speed, -1.0..=1.0; unset = device default
    accel_profile = "adaptive",   -- "adaptive" | "flat"
    force_no_accel = false,       -- true forces "flat"
    left_handed = false,
    natural_scroll = false,       -- non-touchpad pointers
    middle_emulation = false,     -- LMB+RMB together = MMB
  },
  touchpad = {
    tap = true, natural_scroll = false, speed = 0.7,  -- existing keys, unchanged
    accel_profile = "adaptive",   -- follow-up: unset inherits pointer.accel_profile
    force_no_accel = false,       -- follow-up: unset inherits pointer.force_no_accel
    disable_while_typing = true, tap_drag = true, drag_lock = true,
    clickfinger = false,          -- 1/2/3 fingers = LMB/RMB/MMB
    tap_button_map = "lrm",       -- "lrm" | "lmr"; unset = device default
    middle_emulation = false,
    scroll_method = "two_finger", -- "two_finger"|"edge"|"on_button_down"|"none"
    scroll_button = 0,            -- 0 = device default
    scroll_button_lock = false,
  },
}
```
Plus matching `es.dsp.set_pointer_*` / `set_touchpad_*` setters.
Defaults preserve today's behavior exactly (DWT/tap-drag/drag-lock
on, two-finger scroll, touchpad speed 0.7; pointer sensitivity unset
= libinput default, i.e. unchanged for mice until configured).

## 4. Scope

- `InputConfig`: `pointer_*` fields; extended `touchpad_*` fields.
  Pure resolvers `resolve_pointer`, extended `resolve_touchpad`
  (defaults = current hardcoded values).
- Lua: `pointer`/`touchpad` sub-tables with allowlisted keys (loud
  reject by key name, existing pattern), range/enum validation
  (sensitivity −1..=1, profile/method/map enums), dsp setters.
- `udev.rs`: stored device list (`UdevData.input_devices`, pruned on
  DeviceRemoved); `apply_pointer_settings` / `apply_touchpad_settings`
  helpers used at device-add and by `State::apply_input_settings`
  on config reload (hook in `reload_lua_config`).
- Capability-gated setters (ignore `Unsupported` errors, as today).

## 5. Out of scope

Keyboard (e21s02), per-device overrides and axis scaling (e21s03),
custom accel profiles, `scroll_factor` for mice (e21s03).

## 6. Dependencies

- input crate setters verified present: `config_accel_set_profile/
  set_speed`, `config_left_handed_set`, `config_middle_emulation_
  set_enabled`, `config_click_set_method` + tap button map,
  `config_scroll_set_method/set_button/set_button_lock`,
  `config_dwt_set_enabled`, tap/drag setters.
- Reload hook: `State::reload_lua_config` (main.rs) already re-applies
  scales/keymap post-reload.

## 7. Zoom-out

- **`lua_state.rs` resolvers** — purpose: config → plain settings
  structs. Callers: udev apply paths. Contracts: defaults preserve
  current behavior; invalid values never reach resolvers (loud
  reject at parse/set time).
- **`udev.rs` device callback + apply helpers** — purpose: push
  resolved settings into libinput devices. Callers: libinput backend
  source, `reload_lua_config`. Contracts: unsupported knob on a
  device is a silent skip (logged at info), never a panic.

## 8. Requirements

#### MODIFIED: Pointer devices are configurable, live
**Before:** Mice unconfigurable; touchpad subset at device-add only.
**After:** `pointer`/`touchpad` tables resolve to settings applied
to every matching device at add time and re-applied on reload.

## 18. Verification (operator UAT, live DRM)

| # | Check | Pass |
|---|-------|------|
| 1 | Mouse: `pointer.sensitivity` visibly changes cursor speed; `accel_profile="flat"` removes acceleration | PASS_OPERATOR |
| 2 | `left_handed=true`: mouse buttons swap | PASS_OPERATOR |
| 3 | `pointer.natural_scroll` inverts wheel direction only (touchpad keeps its own setting) | PASS_OPERATOR |
| 4 | Touchpad: `tap=false` kills tap-to-click after reload **without re-login**; `disable_while_typing=false` re-enables pad while typing | PASS_OPERATOR |
| 5 | `middle_emulation=true`: LMB+RMB together middle-clicks (paste) on touchpad | PASS_OPERATOR |
| 6 | Invalid `accel_profile="bogus"` reload fails loudly by key name, previous settings kept | PASS_OPERATOR |
| 7 | Split accel: mouse flat + touchpad adaptive at `speed=0.3` — pad accelerates, mouse is 1:1 | PASS_OPERATOR |
