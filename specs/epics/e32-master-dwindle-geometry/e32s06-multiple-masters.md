# e32s06 — Multiple masters (addmaster/removemaster)

## Goal

Hyprland master supports several master windows sharing the master
area. eswm form:

- `Workspace::master_ids: Vec<WindowId>` — explicit leaders in order.
  Empty = implicit single master (`tiled[0]`, historic behaviour,
  byte-identical geometry).
- Arrange partitions tiled windows into leaders (in `master_ids` order,
  filtered to the current tiled set) + stack (tiled order). Leaders
  split the master column (Left/Right) or row (Top/Bottom) into equal
  cells along the stack axis, with the same gap accounting as stack
  neighbours (`inner_gap + titlebar_height` vertical, `inner_gap`
  horizontal). Stack keeps `stack_weights` as today.
- `add_master` action (`addmaster`): promote the focused window, or the
  first stack window when focus is already a leader. First promotion
  seeds the list with the implicit leader. Refused when it would leave
  no stack window (Hyprland: `masters + 2 > windows`).
- `remove_master` action (`removemaster`): demote the focused leader,
  or the last leader when focus is in the stack. Refused below one
  leader (the implicit one takes over again).
- Dead/floated leaders are reconciled out on arrange, like the dwindle
  tree. Split-drag: leader↔stack boundary adjusts `master_ratio`;
  leader↔leader boundaries are not draggable; stack↔stack keeps
  shifting `stack_weights` by stack index.

## Manual verification (§18)

1. Master, 3 windows, `add_master` on the second → two masters share
   the left column, third alone in the stack.
2. `remove_master` → back to one master.
3. `add_master` with 2 windows → no-op.
