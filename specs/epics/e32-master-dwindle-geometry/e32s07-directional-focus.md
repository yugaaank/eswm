# e32s07 — Directional focus (Super+arrows)

## Goal

Hyprland `movefocus l/r/u/d`: move keyboard focus to the nearest tiled
neighbour in that direction. Bind actions `focus_left`, `focus_right`,
`focus_up`, `focus_down` (in `execute_action`, applied via
`apply_layout` like other focus actions).

## Algorithm

From the focused window's `target_rect`, consider the arranged tiled
windows on its output, following Hyprland's `WindowQuery::inDirection`
bbox method: a candidate must be adjacent along the movement axis
(touching within 2px, gapped on the correct side, or overlapping by at
most half of the smaller window while never fully containing the
current one) and share more than 1px on the orthogonal axis. The winner
is the largest orthogonal intersection, first in window order on ties.

Deviation by operator decision (2026-12-19): at an edge the focus
wraps to the far side (Up from the topmost goes to the bottom-most,
preferring orthogonal alignment), so every arrow always moves.
Works identically across layouts since it reads arranged rects, not
layout internals.

Default binds in `config.default.lua`: `Super+Left/Right/Up/Down`.

Deferred: directional window swap/move (`movewindow`), mouse-direction
focus.

## Manual verification (§18)

1. Master, 3 windows: focus master → `Super+Right` lands on top stack;
   `Super+Down` → bottom stack; `Super+Left` → back to master.
2. Edge direction wraps: `Super+Up` on the topmost window lands on the
   bottom-most, `Super+Left` on the master lands in the stack column.
3. Dwindle 2×2: arrows traverse the grid both axes.
