# e32s01 — Master orientation

## Goal

The Master area can sit on any edge of the output: `left` (default,
byte-identical to today), `right`, `top`, `bottom`. Per output, stored on
`Output` next to `tiling_layout`, set via `WindowManager::set_master_orientation`
focused-output helper (mirroring `set_tiling_layout`, `src/wm.rs:2065`) and
an explicit-output setter for tests/Lua sync (`set_master_orientation_on`).

## Geometry contract

Existing `inner` rect (outer gap + border + titlebar inset) is partitioned
the same way in all orientations:

- master share = `splits.master_ratio` of the axis length, floored (as today);
- stack windows get `stack_weights` along the stack axis (empty = the
  pre-e10 integer division, byte-identical for `left`);
- gaps: `inner_gap` between master and stack; along the stack axis
  `inner_gap` for vertical stacks, `inner_gap + titlebar_height`… no —
  for a horizontal stack (top/bottom orientation) stack neighbours are
  separated horizontally, so the between-stack gap is `inner_gap`
  (titlebar inset is already inside `inner.y`, no extra term needed);
  for left/right the existing `gap_v = inner_gap + tb_h` stack rule is
  unchanged.

Single tiled window fills `inner` in every orientation (as today).

Drag splits: master/stack boundary drag must adjust `master_ratio` for
any orientation (axis follows orientation); stack-neighbour drags keep
shifting `stack_weights`. The existing `adjust_split` match arms key on
`(Master, Vertical)`/`(Master, Horizontal)` — orientation decides which
arm a master boundary belongs to.

## Manual verification (§18)

1. One window, each orientation → fills inner rect.
2. Two windows, `right` → master occupies right `master_ratio` share.
3. Three windows, `top`/`bottom` → master row on that edge, stack row
   split horizontally by `stack_weights`.
4. Switching orientation at runtime re-arranges immediately.
5. `left` after any switch reproduces pre-e32 geometry exactly.
