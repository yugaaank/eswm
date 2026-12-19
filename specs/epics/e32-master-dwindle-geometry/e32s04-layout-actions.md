# e32s04 — Layout actions (mfact, orientation cycle, dwindle split ops)

## Goal

Bindable actions on top of the e32 geometry core, mirroring Hyprland's
`layoutmsg` family in eswm's existing keybind-action idiom
(`es.bind(key, action[, arg])` → `execute_action`, `src/udev.rs:3427`):

| Action | Behaviour | Hyprland reference |
|---|---|---|
| `increase_master_ratio` / `decrease_master_ratio` | master share ±step on the focused output, clamped by existing `clamp_master_ratio` | `layoutmsg mfact ±` |
| `cycle_master_orientation_next` / `_prev` | rotate orientation Left→Right→Top→Bottom→Left; writes through to DecorationConfig (apply_layout re-syncs decoration→WM every pass, all outputs follow) | `layoutmsg orientationnext/prev` |
| `dwindle_toggle_split` | flip the axis of the focused leaf's parent split | `layoutmsg togglesplit` |
| `dwindle_swap_split` | swap the two children of the focused leaf's parent split | `layoutmsg swapsplit` |
| `dwindle_split_increase` / `_decrease` | parent split share ±step, clamped 0.05..=0.95 | `layoutmsg splitratio ±` |

Step: optional `arg` is percent (arg=10 → ±0.10); default ±0.05.
Zero/non-finite arg falls back to the default. Actions on the wrong
layout (dwindle ops with no tree, ratio ops with one window) are no-ops
returning Intercept — a bind must never fall through to the client.

Tree ops are immediate-parent ops (Hyprland semantics): only the split
directly containing the focused leaf changes.

## Manual verification (§18)

1. Master, 3 windows: `increase_master_ratio` visibly widens master.
2. `cycle_master_orientation_next` walks all four edges.
3. Dwindle, 3 windows: `dwindle_toggle_split` rotates the focused
   window's pair; `dwindle_swap_split` trades sides; split ± widens.
