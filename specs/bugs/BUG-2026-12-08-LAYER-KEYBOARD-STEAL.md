# BUG-2026-12-08-LAYER-KEYBOARD-STEAL: layer commits steal wl_keyboard from windows

## Report (operator, live session)

"keyboard input is not working in windows, keybinds working" —
eswm keybinds fire (filter runs before grab dispatch) but typing
into clients (terminal) does nothing. Logged sessions show
`keyboard focus -> Some(1)` set correctly, then dead.

## Root cause

`CompositorHandler::commit` (main.rs) for layer surfaces: on
**every** commit from a layer whose `can_receive_keyboard_focus()`
(interactivity != None — includes OnDemand), it unconditionally
called `keyboard.set_focus(layer)` + `keyboard_focus_set_layer`.
Background layers commit constantly (rune-bar clock tick every
second, vicinae HUD), so within a second of clicking a terminal,
focus is stolen to the bar/launcher surface and typing dies.
The e06s03 arbitration in `update_keyboard_focus` already encodes
the correct policy (Exclusive steals, OnDemand keeps only focus
it was given by click, otherwise follow the toplevel) — the
commit handler bypassed it.

## Fix

- Layer commits call `update_keyboard_focus()` (after mapping),
  deleting the direct steal.
- The Exclusive candidate must be actually mapped in a
  `LayerMap`, not merely alive — a hidden-but-alive vicinae
  surface must not hold the keyboard.
- Log exclusive steals with the namespace for diagnosability.

## Verify

- Existing arbitration tests (`update_keyboard_focus_*`,
  `layer_keyboard_interactive_commit_does_not_break_focus_policy`)
  stay green; full suite + clippy baseline.
- Operator UAT: type in terminal across >2 rune-bar clock ticks;
  open vicinae (Super+Space) — it takes keys while open, returns
  them on close.
