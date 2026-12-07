# Input Device Config — Hyprland vs eswm (2026-12-07)

**Source:** Hyprland `main` registry `src/config/values/ConfigValues.cpp`
(fetched 2026-12-07; wiki.hypr.land returned HTTP 400 to the fetcher, so
the registry — the code that defines every variable, range and default —
is the source of truth here). Per-device overrides verified in
`src/managers/input/InputManager.cpp` (`getDeviceInt/String`,
`deviceConfigExists`). eswm column verified against this tree
(`src/lua_state.rs`, `src/udev.rs` device-added callback).

## Hyprland options

### Keyboard (`input:`)

| Option | Type/range | Default | Notes |
|---|---|---|---|
| `kb_layout` | string | `us` | XKB layout(s), comma list |
| `kb_variant` | string | empty | per-layout variants |
| `kb_model` | string | empty | XKB model |
| `kb_options` | string | empty | e.g. `ctrl:nocaps`, compose keys |
| `kb_rules` | string | empty | rules file |
| `kb_file` | string | empty | explicit keymap file |
| `numlock_by_default` | bool | false | engage numlock at start |
| `resolve_binds_by_sym` | bool | false | multi-layout bind resolution |
| `repeat_rate` | int 0–200 | 25 | repeats/sec for held keys |
| `repeat_delay` | int 0–2000 | 600 | ms before repeat starts |

### Pointer / mouse (global, all devices)

| Option | Type/range | Default | Notes |
|---|---|---|---|
| `sensitivity` | float −1.0–1.0 | 0 | clamped; maps to libinput accel speed |
| `accel_profile` | `adaptive`/`flat`/`custom` | empty (=adaptive) | `custom` uses `scroll_points` |
| `force_no_accel` | bool | false | flat profile override |
| `rotation` | int 0–359 | 0 | device rotation, degrees clockwise |
| `left_handed` | bool | false | swap LMB/RMB |
| `scroll_method` | `2fg`/`edge`/`on_button_down`/`no_scroll` | empty | |
| `scroll_button` | int 0–300 | 0 | button for `on_button_down` |
| `scroll_button_lock` | bool | false | button need not be held |
| `scroll_factor` | float 0–100 | 1 | multiplier, external mice |
| `natural_scroll` | bool | false | invert scroll direction |
| `emulate_discrete_scroll` | int 0–2 | 1 | hi-res scroll → discrete steps |

### Focus behaviour attached to pointer (not device config proper)

`follow_mouse` (0 disabled / 1 follow / 2 detached / 3 separate, default 1),
`follow_mouse_threshold` (px, 0), `follow_mouse_shrink` (px 0–300),
`mouse_refocus` (bool, true), `swallow_focus_click` (bool, false),
`focus_on_close` (next/cursor/mru), `float_switch_override_focus` (0–2, dflt 1),
`special_fallthrough`, `off_window_axis_events` (ignore/send/clamp/warp).

### Touchpad (`input:touchpad:`)

| Option | Type | Default |
|---|---|---|
| `disable_while_typing` | bool | true |
| `natural_scroll` | bool | false |
| `scroll_factor` | float 0–100 | 1 |
| `middle_button_emulation` | bool | false (LMB+RMB together = MMB) |
| `tap_button_map` | `lrm`/`lmr` | empty (libinput default) |
| `clickfinger_behavior` | bool | false (1/2/3 fingers = LMB/RMB/MMB) |
| `tap-to-click` | bool | true |
| `drag_lock` | int 0–2 | 0 |
| `tap-and-drag` | bool | true |
| `flip_x` / `flip_y` | bool | false (invert touchpad motion axes) |
| `drag_3fg` | disable/3_finger/4_finger | 0 |

### Touch devices / tablets / virtual keyboard

- `touchdevice:` `transform` (0–7), `output` (default auto), `enabled` (true).
- `tablet:` `enabled`, `transform`, `output`, `region_position`, `region_size`,
  `absolute_region_position`, `relative_input`, `left_handed` (rotate 180°),
  `active_area_size`, `active_area_position` (mm).
- `tablettool:` `eraser_button_mode` (0–6), `eraser_button_override`,
  `pressure_range_min/max` (float, −1 = default).
- `virtualkeyboard:` `share_states` (0–2), `release_pressed_on_close`.
- Cursor-adjacent: `cursor:hide_on_touch` (true), `cursor:hide_on_tablet`,
  `cursor:warp_back_after_non_mouse_input`.

### Per-device overrides

Any of the pointer/touchpad keys can be overridden per device with a
`device:<libinput device name> { ... }` block; unset keys fall back to the
global `input:` values. `enabled` and `keybinds` can also be set per device.

## eswm today

| Area | What exists |
|---|---|
| Keyboard layout | One raw `keymap` Lua string (full XKB keymap text via `set_keymap_from_string`) + `es.dsp.set_keymap`. No layout/variant/model/options parts, no `kb_file`. |
| Key repeat | Hardcoded `add_keyboard(Default::default(), 200, 200)` (delay 200ms, rate 200/s) everywhere. |
| Numlock | LED state synced from the seat on device add; no default-on knob. |
| Touchpad | `es.config { touchpad = { tap, natural_scroll, speed } }` + 3 dsp setters. Defaults: tap on, natural off, accel speed 0.7. Applied **only** to tap-capable devices at device-add time. |
| Touchpad hardcoded | tap-drag on, drag-lock on, DWT on, scroll method two-finger. |
| Mouse / pointer | **Nothing configurable.** External mice get libinput defaults (no sensitivity, profile, natural scroll, left-handed, middle emulation, scroll factor). |
| Live reload | Settings apply at device-add only; config reload does not re-apply to connected devices. |
| Per-device | None. No device-name overrides, no focus-behaviour knobs. |

## Feasibility in smithay 0.7 / input crate

Setters exist for nearly every libinput knob: accel speed/profile
(adaptive/flat), left-handed, middle emulation, click method incl.
clickfinger + tap button map, DWT, scroll method/button/button-lock/
natural-scroll, tap/drag/drag-lock, rotation
(`config_rotation_set_angle`). Keyboard: `XkbConfig { rules, model,
layout, variant, options }` compiles from parts, and
`KeyboardHandle::change_repeat_info(rate, delay)` applies repeat live
without recreating the keyboard. Numlock default is one `led_update`
call at keyboard-add (already done for seat sync).

Not libinput (would be compositor-side work): `scroll_factor`
(multiply axis deltas in the pointer handler; mouse vs touchpad split
needs the event's device), `flip_x/flip_y`, custom accel profile +
`scroll_points` (own acceleration implementation — big), `drag_3fg`
(gesture handling), tablet regions/transforms and touchdevice output
binding (eswm has no tablet surface handling today).

## Proposed phasing for e21 (not yet scoped)

- **Phase A — pointer + touchpad libinput config (global):** mouse
  sensitivity + accel profile (+ `force_no_accel` → flat), left-handed,
  mouse natural scroll, scroll method/button/lock, middle emulation,
  clickfinger + tap button map, DWT toggle, tap-drag/drag-lock toggles.
  Apply to all pointer devices (not only tap-capable), and re-apply on
  config reload by keeping the device list.
- **Phase B — keyboard:** `kb_layout/variant/model/options/rules`
  building an `XkbConfig` (raw `keymap` string stays as override),
  `repeat_rate`/`repeat_delay` via `change_repeat_info`,
  `numlock_by_default`.
- **Phase C — per-device overrides by name + axis scaling:**
  `device` blocks keyed by libinput name over the globals,
  `scroll_factor` (mouse/touchpad separately), touchpad `flip_x/flip_y`.
- **Out:** custom accel/`scroll_points`, tablettool/tablet regions,
  touchdevice binding, `drag_3fg`, the `follow_mouse` focus family,
  virtual-keyboard knobs.
