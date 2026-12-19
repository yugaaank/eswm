# e32s07 — Directional focus (Super+arrows)

## Goal

Hyprland `movefocus l/r/u/d`: move keyboard focus to the nearest tiled
neighbour in that direction. Bind actions `focus_left`, `focus_right`,
`focus_up`, `focus_down` (in `execute_action`, applied via
`apply_layout` like other focus actions).

## Algorithm

From the focused window's `target_rect`, consider the arranged tiled
windows on its output. A candidate must lie in the requested direction
(edge-to-edge, allowing the gap/border tolerance) and overlap the
focused rect on the orthogonal axis. Score: primary-axis edge distance
first, then orthogonal centre distance. No candidate → no-op (no wrap,
Hyprland-style). Works identically across layouts since it reads
arranged rects, not layout internals.

Default binds in `config.default.lua`: `Super+Left/Right/Up/Down`.

Deferred: directional window swap/move (`movewindow`), mouse-direction
focus.

## Manual verification (§18)

1. Master, 3 windows: focus master → `Super+Right` lands on top stack;
   `Super+Down` → bottom stack; `Super+Left` → back to master.
2. Edge direction (e.g. `Super+Up` on top stack) does nothing.
3. Dwindle 2×2: arrows traverse the grid both axes.
