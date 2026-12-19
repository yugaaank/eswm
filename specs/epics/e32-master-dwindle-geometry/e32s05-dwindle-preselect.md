# e32s05 — Dwindle preselect

## Goal

Hyprland `layoutmsg preselect <dir>`: the next tiled window's split
direction is forced once, then forgotten. eswm form:

- Action `dwindle_preselect` with optional arg: `0` = vertical split,
  `1` = horizontal split (default vertical when arg omitted).
- Stored per workspace (`Workspace::preselect_axis`); the next dwindle
  reconcile insert on that workspace uses it instead of the aspect rule
  and clears it (one-shot, even if the insert falls back to last leaf).
- No-op intercept under Master/Equal; setting it twice overwrites.

## Manual verification (§18)

1. Dwindle, focus a wide window, bind preselect-horizontal, open a
   window → stacked vertically despite the wide leaf.
2. Open another window → aspect rule again (preselect consumed).
