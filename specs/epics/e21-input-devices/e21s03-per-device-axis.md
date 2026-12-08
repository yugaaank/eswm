# e21s03 — Per-device overrides and axis scaling

**id:** e21s03
**title:** Per-device overrides and axis scaling (scroll_factor, flip)
**type:** feat
**risk:** P2
**context:** domain
**maturity:** 3 (Countable)
**bcps:** 3
**delta:** ADDED
**status:** completed

## 1. Summary

Any pointer/touchpad knob from e21s01 can be overridden per device
by libinput device name, and scroll/motion axes scale or flip in
the compositor (`scroll_factor`, touchpad `flip_x`/`flip_y`).

## 2. Problem

One global sensitivity cannot fit a trackball and a touchpad at
once, and scroll speed has no multiplier at all (libinput has no
such setter — Hyprland scales axis deltas in its handler too).

## 3. Goal

```lua
es.config {
  devices = {
    ["Logitech USB Receiver"] = { sensitivity = 0.4, natural_scroll = true },
    ["SynPS/2 Synaptics TouchPad"] = { speed = 1.1, scroll_factor = 1.5 },
  },
  touchpad = { flip_x = false, flip_y = false, scroll_factor = 1.0 },
  pointer  = { scroll_factor = 1.0 },
}
```

- Device keys: every e21s01 pointer/touchpad key. Unset keys fall
  back to the globals; unknown device-name keys are fine (device
  may not be plugged in yet), unknown *option* keys reject loudly.
- `scroll_factor` (pointer default 1.0, touchpad default 1.0):
  multiplies continuous axis amounts in the axis handler. Discrete
  v120 wheel steps are left unscaled in v1 (documented).
- `flip_x`/`flip_y` (touchpad only): negate motion deltas for
  touchpad devices in the motion handler.

## 4. Scope

- `InputConfig.devices: HashMap<String, DeviceOverride>` with flat
  `Option` fields; dynamic-key table parsing (string keys required,
  option allowlist per entry, loud rejects).
- Pure merge: `resolve_pointer_for(config, name)`,
  `resolve_touchpad_for(config, name)` — device override over global.
- Pure axis helpers: `scaled_axis_amount(amount, factor)`,
  `flipped_motion_delta(delta, flip_x, flip_y)` (factor/flip clamped:
  non-finite or negative factor → 1.0).
- `udev.rs`: apply paths resolve per device name (device-add +
  reload); axis handler scales amounts by the resolved factor for
  the event's device; motion handler flips touchpad deltas.
  Touchpad classification: stored device list found by name.

## 5. Out of scope

Custom accel profiles, tablet regions/transforms, touchdevice
output binding, `drag_3fg`, focus-behaviour knobs.

## 6. Dependencies

- e21s01 stored-device list + apply helpers + reload hook.
- Event device access: smithay events expose `device()`; name via
  `InputDevice::name`.

## 7. Zoom-out

- **`lua_state.rs` merge resolvers** — purpose: name → effective
  settings. Callers: udev apply + axis/motion handlers. Contracts:
  device override wins per-key; absent device = globals.
- **`udev.rs` handlers** — purpose: scale/flip deltas. Contracts:
  factor 1.0 / flip off is bit-identical to today; non-finite
  config can never produce NaN deltas.

## 8. Requirements

#### ADDED: Per-device input overrides
**After:** `devices[name]` blocks override e21s01 globals per
device, live on reload; `scroll_factor` and touchpad `flip_x/y`
scale/flip axes in the compositor.

## 18. Verification (operator UAT, live DRM)

| # | Check | Pass |
|---|-------|------|
| 1 | Two pointer devices with different `sensitivity` overrides each keep their own speed | PASS_OPERATOR |
| 2 | Per-device `natural_scroll` flips only that device's wheel | PASS_OPERATOR |
| 3 | `pointer.scroll_factor=2.0`: mouse wheel scrolls ~twice as far per notch in continuous-scroll clients | PASS_OPERATOR |
| 4 | `touchpad.flip_y=true`: touchpad cursor moves inverted vertically only | PASS_OPERATOR |
| 5 | Unknown option key inside a device block fails reload by key name, old settings kept | PASS_OPERATOR |
| 6 | Unplugged-then-replugged device picks its override back up at device-add | PASS_OPERATOR |
