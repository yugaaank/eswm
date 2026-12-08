# e21s02 — Keyboard configuration (XKB parts, repeat, numlock)

**id:** e21s02
**title:** Keyboard configuration (XKB parts, repeat, numlock)
**type:** feat
**risk:** P2
**context:** domain
**maturity:** 3 (Countable)
**bcps:** 4
**delta:** MODIFIED
**status:** completed

## 1. Summary

Keyboards configure from XKB parts (`layout/variant/model/options/
rules`) compiled to a keymap, with live repeat rate/delay and a
numlock-by-default toggle. The existing raw `keymap` string stays
as the highest-precedence override.

## 2. Problem

Only a raw full-text keymap string is configurable; repeat is
hardcoded `add_keyboard(…, 200, 200)` — a 200ms delay at 200
repeats/sec, which is a placeholder wearing a trench coat. There is
no layout/variant spelling, no numlock default.

## 3. Goal

```lua
es.config {
  keyboard = {
    layout = "us", variant = "", model = "", options = "", rules = "",
    repeat_rate = 25,      -- 0..=200 repeats/sec (live)
    repeat_delay = 600,    -- 0..=2000 ms (live)
    numlock_by_default = false,
  },
}
```
Plus `es.dsp.set_kb_layout/variant/model/options/rules`,
`set_repeat_rate`, `set_repeat_delay`, `set_numlock_by_default`.
Precedence: raw `keymap` string > compiled XKB parts > defaults.
Default repeat changes from the hardcoded 200/200 to Hyprland's
600ms/25-per-sec (the old rate is not a behavior anyone can be
attached to).

## 4. Scope

- `InputConfig` keyboard fields + pure `resolve_keyboard` and
  `compile_xkb_parts` (xkbcommon `Keymap::new_from_names` →
  text → `set_keymap_from_string`; bogus layout returns `None`).
- Lua `keyboard` sub-table (allowlisted, range-validated) + setters.
- `udev.rs`: seat keyboard created with resolved repeat defaults;
  post-config-load block (next to the existing keymap apply) calls
  shared `apply_keyboard_config(state)`: raw-keymap precedence,
  else compiled parts, `change_repeat_info`, numlock via
  `set_modifier_state` (only ever turns numlock ON).
- `main.rs` reload path calls the same helper (replacing its
  keymap-only block).

## 5. Out of scope

`resolve_binds_by_sym` (binds resolve by keycode today; multi-layout
symbol resolution is a bind-system change), `kb_file` (raw `keymap`
covers it), per-device keyboard overrides (e21s03 covers pointers).

## 6. Dependencies

- smithay `XkbConfig` parts + `KeyboardHandle::change_repeat_info`
  verified present; `set_modifier_state`/`ModifiersState.num_lock`
  verified present.
- xkbcommon is already a direct dependency.

## 7. Zoom-out

- **`lua_state.rs` keyboard resolver/compiler** — purpose: parts →
  settings / keymap text. Callers: udev apply helper. Contracts:
  bogus parts yield `None` (caller logs, keeps current keymap).
- **`udev.rs` `apply_keyboard_config`** — purpose: one apply path
  for startup load and reload. Contracts: raw string wins; repeat
  applies live; numlock only added, never removed.

## 8. Requirements

#### MODIFIED: Keyboards configure from parts, live
**Before:** Raw keymap string only; repeat hardcoded 200/200.
**After:** `keyboard` table compiles parts to a keymap (raw string
still wins), repeat applies live on reload, numlock can default on.

## 18. Verification (operator UAT, live DRM)

| # | Check | Pass |
|---|-------|------|
| 1 | `layout="de"`: keys produce German layout after reload without restart | PASS_OPERATOR |
| 2 | `options="ctrl:nocaps"`: Caps Lock acts as Ctrl | PASS_OPERATOR |
| 3 | Held key repeats at the configured rate/delay after reload (e.g. delay 300 = noticeably sooner) | PASS_OPERATOR |
| 4 | `numlock_by_default=true` + reload: numpad digits type digits with numlock LED lit | PASS_OPERATOR |
| 5 | Raw `keymap` string still wins over parts when both are set | PASS_OPERATOR |
| 6 | Bogus `layout="xx-bogus"`: reload keeps the previous keymap and logs the failure | PASS_OPERATOR |
