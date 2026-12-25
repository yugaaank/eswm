# e37s01 — Hyprland Dwindle parity

Source of truth: https://wiki.hypr.land/configuring/layouts/dwindle-layout/
(2026-12-19). Comparison: `specs/tech-architecture/DWINDLE-HYPR-COMPARISON.md`.

## Requirements

### Lua surface (`es.config { dwindle = { ... } }`)
Atomic validation and application of all ten Hyprland `dwindle:` keys:
`force_split` (0/1/2, default 0), `preserve_split` (false), `smart_split`
(false, implies preserve), `smart_resizing` (true),
`permanent_direction_override` (false), `split_width_multiplier` (0.1..=3.0,
default 1.0), `use_active_for_splits` (true), `default_split_ratio`
(0.1..=1.9, default 1.0), `split_bias` (0/1, default 0),
`precise_mouse_move` (false). Existing top-level `dwindle_split_ratio` stays
an additive alias for `default_split_ratio`; `es.dsp.set_dwindle_split_ratio`
stays and updates the same config.

### Tree geometry
- Splits are dynamic by default: on every arrange, each non-preserved split's
  axis is recomputed from its assigned rect using
  `width > height * split_width_multiplier` → vertical (side-by-side), else
  horizontal. `preserve_split` or `smart_split` freezes splits (`preserved`
  per node; `togglesplit` also freezes the node it changes).
- New window splits the focused tiled leaf when `use_active_for_splits = true`,
  otherwise the leaf under the pointer. Axis and side come from `preselect`,
  `smart_split` cursor triangles, `force_split` (0 follows mouse, 1 new
  left/top, 2 new right/bottom), or the dynamic W/H rule.
- First-child share comes from `default_split_ratio` and `split_bias`:
  ratio/2 goes to the top/left child for `split_bias = 0`, or to the
  current (split) window for `split_bias = 1`.
- `window.pseudo` (`es.dsp.window_pseudo()`) retains the window's preferred
  size, centers it in its tiled cell and scales it down proportionally when
  needed. It keeps its leaf; toggle off restores the full cell.

### Layout messages (`es.dsp.layout(msg)` and keybind actions)
Parse Hyprland's six messages: `movetoroot [window] [unstable]`,
`preselect <l|r|u|d|t|b>` (empty clears; `permanent_direction_override`
keeps it until changed or cleared), `rotatesplit [angle]` (multiple of 90,
positive clockwise), `splitratio <value> [exact]` (delta or exact, ratio
clamped 0.1..=1.9), `swapsplit`, `togglesplit` (requires preserve_split).
Legacy `dwindle_*` actions remain additive aliases.

### Pointer behavior
- `smart_resizing`: true chooses the tiled boundary nearest the cursor; false
  chooses the boundary implied by the window's tiling position.
- `precise_mouse_move`: Super+LMB drag on a tiled window moves it inside the
  dwindle tree on release; placement uses cursor triangles when true and
  the target's aspect and pointer half when false. Floating drags stay unchanged.

### Completion invariants
- Commands use the existing in-process command channel: preserve call order,
  consume no-ops once, and reject malformed messages before queueing.
- Split insertion uses the previous focused leaf (before focusing the new
  window), falling back to the pointer/nearest existing leaf.
- Arrangement writes effective axes back into nodes so preservation and
  rotation operate on the geometry actually displayed.
- Dwindle resize changes the common ancestor split; pointer deltas are
  incremental so extra motion events do not compound displacement.
- Smart resizing only changes dwindle; plain client clicks stay client clicks.
- Window selectors support active, numeric/id/address, class and title;
  unresolved selectors never silently target the active window.

The earlier draft's ratio and pseudo descriptions were corrected against the
local upstream Hyprland reference on 2026-12-25 before completing the paths.

### Non-goals
No animation changes, no new IPC wire kinds, no XWayland, no screencopy cursor
metadata, no Lua config format other than `es.config { dwindle = {...} }`.

## Verification
1. `cargo test dwindle::` — config validation, dynamic axes, split side/bias,
   preselect, layout messages, tree ops, pseudo, smart resizing, precise move.
2. `cargo test follow_focus_cursor` and `cargo test hover_focus_id` — no
   regression in cursor/focus coupling.
3. `cargo clippy && cargo test && cargo build`
4. Live DRM UAT (operator): dynamic flip on resize, `preserve_split`,
   `smart_split`, `force_split`, `es.dsp.layout` messages, `window.pseudo`,
   smart resizing and precise mouse move.
