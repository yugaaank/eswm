# e32s02 — Dwindle binary tree

## Goal

`TilingLayout::Dwindle`: each workspace owns a binary tree
(`Leaf(WindowId) | Split { axis, ratio, first, second }`) of its tiled
windows. New tiled window splits the focused tiled leaf (fallback: last
leaf); split axis by leaf aspect (wider than tall → vertical split);
ratio from `dwindle_split_ratio` (default 1.0 even, clamp 0.1..=1.9 as a
share: first child share = ratio/(1+ratio)). Removing a leaf promotes
its sibling subtree into the freed slot. Tree is tiled-only: floating
toggle removes the leaf; un-float and cross-workspace move-in insert via
the same split path. Switching an output away from dwindle discards
trees; switching back rebuilds lazily from `workspace.windows` order
(successive splits of the previous last leaf, aspect from the rects the
partial tree produces).

## Arrange contract

Walk the tree over the same `inner` rect as Master/Equal. Each split
divides its rect along its axis: first child share = ratio-normalized
length (floored), `inner_gap` between children, plus `titlebar_height`
extra on horizontal splits (matching Master's `gap_v` rule so lower
titlebars never overlap). Rects are assigned via `set_target_rect` like
the other layouts. A tree that is missing/stale (layout just switched,
windows added behind the tree's back) is rebuilt from the filtered
tiled-is order before arranging — arrange must never drop a window.

## Invariants (tested)

- Tree leaf set == arranged tiled set after every add/remove/move/float.
- Remove promotes sibling subtree unchanged (ids, axes, ratios).
- Split of focused leaf: new leaf is the second child; old leaf keeps
  first position with its rect shrunk along the split axis.
- Empty workspace → no tree / no rects; single window → whole inner rect.
