# BUG-2026-12-08-KEYBOARD-NO-FOCUS-ON-MAP: new windows never get wl_keyboard focus on map

## Report (operator)

"keyboard input is not working in windows, keybinds working" —
typing into clients does nothing; compositor keybinds fire.
Follow-up: still dead after the layer-steal fix (880a474) with
focus logged as set.

## Root cause (map-focus half)

`register_toplevel_on_first_commit` calls `wm.add_window` (which
focuses the window in the WM) and `apply_layout`, but **nothing
called `keyboard_focus_set` for the new window**. wl_keyboard
focus only moved on: pointer click, layer-commit arbitration
(accidental), popup destroy, unlock. A freshly spawned terminal
sat WM-focused but wl_keyboard-unfocused — the operator's
Super+Return terminal never received keys until clicked (and
even then, see diagnostics below).

Session log evidence: windows 2–5 registered with zero
`keyboard focus ->` lines; window 1's focus line came from a
click / accidental arbitration, not from map.

## Fix

- `register_toplevel_on_first_commit`: after registering and
  `apply_layout`, if the new window is the WM-focused one, call
  `keyboard_focus_set(state, Some(id))` (lock-aware inside).
- Diagnostics (temporary but harmless): every key press logs
  keycode + mods + smithay focus id + WM focused id; forwarded
  presses with no focus surface or with logo/ctrl/alt held log
  at warn/info. This pinpoints the remaining "dead even after
  click" reports from live logs instead of theory.

## Verify

- Full suite green (476), clippy baseline.
- Operator: spawn terminal via Super+Return, type immediately
  without clicking. If still dead, send `kbd press` log lines.
