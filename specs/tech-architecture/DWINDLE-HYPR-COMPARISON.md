# Dwindle layout — Hyprland wiki vs eswm (2026-12-25)

**Source:** https://wiki.hypr.land/configuring/layouts/dwindle-layout/
(page last updated 2026-12-19). eswm column verified against
`src/wm.rs`, `src/udev.rs`, `src/lua_state.rs` on `main` at `8d4ab0b`.

## Core model — matches

Both are BSPWM-like binary trees per workspace: a leaf is one tiled window,
a split divides its rect between two subtrees, closing/floating a window
promotes its sibling subtree, and floating windows live outside the tree.
eswm: `DwindleTree` (`src/wm.rs:130`), `insert_with_axis` (`:182`),
`remove` (`:312`), reconcile + walk in `arrange_output` (`:4313`) and
`dwindle_walk` (`:4805`). Spec: `specs/epics/e32-master-dwindle-geometry/e32s02-dwindle-tree.md`.

## The headline difference: permanent vs dynamic splits

| | Hyprland | eswm |
|---|---|---|
| Split axis over time | **Not permanent by default.** Recomputed dynamically from parent node W/H: `W > H` → side-by-side, `H > W` → top-and-bottom. `preserve_split = true` freezes it. | **Always permanent.** `DwindleTree::Split { axis, .. }` stores the axis at insert and never re-evaluates it on resize; only `dwindle_toggle_split` flips it. |
| Axis on insert | Dynamic W/H of the parent (with `split_width_multiplier`), plus `force_split` / `use_active_for_splits` / `smart_split` overrides. | Aspect of the split leaf at insert time (`width >= height` → `Vertical` side-by-side, else `Horizontal`), or one-shot `preselect`. |
| `togglesplit` | Requires `preserve_split = true`, otherwise dynamic W/H overrides the flip. | Works unconditionally (axis is permanent by construction). |

Consequence: resizing a window or output in eswm never causes a dwindle split
to flip orientation; in default Hyprland it can. eswm's behavior is closest to
Hyprland with `dwindle:preserve_split = true`.

## Config options

| Hyprland `dwindle:` | Default | eswm equivalent |
|---|---|---|
| `default_split_ratio` (0.1–1.9) | 1.0 (50/50) | `es.config { dwindle_split_ratio = ... }` / `es.dsp.set_dwindle_split_ratio` (`src/lua_state.rs:1340`, `:3683`), same range and default. Applies to new splits only; `dwindle_share()` = `ratio/(1+ratio)` gives first child the ratio (`src/wm.rs:2658`). |
| `split_bias` | 0 (top/left gets ratio) | Implicitly 0: first child = existing focused leaf, second = new window (`src/wm.rs:221`). No toggle for 1 (current window). |
| `force_split` (0–2) | 0 (split follows mouse) | Absent; eswm always splits `focused` (fallback `last_leaf`), closest to `use_active_for_splits = true`. |
| `use_active_for_splits` | true | Implicitly active window; no mouse-position split choice. |
| `preserve_split` | false | Implicitly always true (see above). |
| `smart_split` | false | Absent. |
| `smart_resizing` | true | Absent; eswm uses tiled split-drag handles (`DragMode::TilingSplit`), not corner-based direction. |
| `permanent_direction_override` | false | Absent; `preselect` is strictly one-shot. |
| `split_width_multiplier` (0.1–3.0) | 1.0 | Absent. |
| `precise_mouse_move` | false | Absent. |

## Layout messages / dispatchers

| Hyprland | eswm (`execute_action`, `src/udev.rs:3712-3742`) |
|---|---|
| `preselect <dir>` | `dwindle_preselect` with arg `0` = vertical, `1` = horizontal (default vertical); one-shot per workspace (`src/wm.rs:2477`). No `permanent_direction_override`. |
| `togglesplit` | `dwindle_toggle_split` — flips immediate parent split's axis (`src/wm.rs:246`). |
| `swapsplit` | `dwindle_swap_split` — swaps immediate parent's two children (`src/wm.rs:270`). |
| `splitratio <delta\|exact>` (clamped 0.1–1.9) | `dwindle_split_increase` / `_decrease` — immediate parent share ±0.05 (or `arg` percent), clamped to **share** 0.05..=0.95 (`src/wm.rs:286`). Delta only, no `exact`; share 0.05..0.95 maps to ratio ~0.053..19, wider than Hyprland's 0.1..1.9. |
| `rotatesplit [angle]` | Absent; `togglesplit` gives 90° flips only. |
| `movetoroot [window] [unstable]` | Absent. |
| `window.pseudo` | Absent (eswm has `toggle_maximized` / `toggle_fullscreen`, not pseudo). |

## Summary of gaps (not defects unless desired)

1. No dynamic W/H re-splitting on resize (`preserve_split` locked on).
2. No cursor-driven split selection (`force_split`, `smart_split`, `use_active_for_splits=false`).
3. `splitratio` lacks `exact` and uses a different clamp domain.
4. No `rotatesplit`, `movetoroot`, `window.pseudo`, `permanent_direction_override`,
   `split_width_multiplier`, `precise_mouse_move`, `smart_resizing`, `split_bias`.

Everything implemented in eswm is a strict subset of Hyprland's dwindle
feature set and follows its tree/sibling-promotion semantics; the notable
behavioral divergence is permanent split axes versus Hyprland's dynamic default.
