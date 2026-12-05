# Impact — e19 protocol parity bundle (7 smithay states)

## Target

Wire seven existing smithay 0.7 protocol states into `State`:
`FractionalScaleManagerState`, `CursorShapeManagerState`
(e19s01); `IdleNotifierState`, `KeyboardShortcutsInhibitState`
(e19s02); `AlphaModifierState`, `SinglePixelBufferState`,
`SecurityContextState` (e19s03). Each needs: a `State` field +
construction in `new_state` (idle-notify additionally needs the
calloop handle, so it is constructed at udev init), a handler-trait
impl, delegate-dispatch macros, and one behavior decision wired to
an existing seam.

## Dependents (additive; seams reused)

- `src/main.rs` — `new_state` gains constructions; `State` gains
  fields; delegate macros join the existing ones. No existing state
  or handler changes shape.
- `src/udev.rs` — fractional-scale preferred events hook the existing
  output-scale path (`set_output_scale`); cursor-shape requests hook
  the existing xcursor theme loader; idle timers ride the existing
  loop handle; shortcut-inhibit checks the existing keybind dispatch
  gate; alpha-modifier multiplies into the e18 surface-alpha path.
- `src/lua_state.rs` — none expected (output scale config exists).

## Affected Stories

- e19s01/e19s02/e19s03 (new): the three bundles.
- e13 proper-DE: same shape as idle-inhibit/session-lock landings;
  no behavior overlap.
- e18 transparency: alpha-modifier composes multiplicatively with
  opacity — precedence pinned by the shared alpha helper test.

## Test Coverage

- Existing fixture stack (`new_state`, socket-pair clients,
  registry probe, session-lock handshake pattern) covers
  global-advertised + bind round-trips for every protocol.
- New tests per story: advertised globals, fractional preferred-scale
  on scale change, cursor-shape name mapping (pure), idle-notify
  timer behavior via fixture loop, inhibit suppression in keybind
  dispatch (pure decision), alpha multiplication (pure helper).
- Gap: real-client rendering (cursor shapes, IME-less clients at
  fractional scales) is operator UAT territory.

## Risk: Medium

Volume risk, not design risk: seven small integrations, each with a
known smithay API. The sharp edges are idle-notify's loop-handle
construction point and shortcut-inhibit interacting with the
emergency-quit path — both called out in the story specs with tests.

## Recommended action

Proceed story by story (s01 → UAT → s02 → UAT → s03 → UAT), each
closing only on operator confirmation, mirroring e13/e17 cadence.
