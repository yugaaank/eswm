# BUG-2026-12-06-LAYER-SHADOW-SPAN

title: Small floating layer components cast full-height shadow bands
status: fixed
severity: medium
risk: low
scope: layer rendering / shadows (e16)
reported_by: operator
date: "2026-12-06"
fixed_in: local-branch fix-layer-shadow-span

## 1. Reproduce

Live DRM session with the operator's ambxst shell running, e16 layer
shadows enabled:

1. ambxst maps several surfaces (`ambxst:reservation:left/right` are
   full-height transparent edge strips; `ambxst:osd` is a small
   floating pill inside a tall container surface).
2. A small floating component's shadow covers the whole vertical
   screen (a dark band spanning the full output height).

Operator report 2026-12-06: "the shadow for layers should only cover
the area around the component, if a small rectangle component is there
floating then its shadow covers whole vertical screen", and confirmed
several ambxst surfaces show it.

## 2. Isolate

`~/.local/state/eswm/eswm.log` namespaces this session:
`ambxst`, `ambxst:osd`, `ambxst:reservation:{top,bottom,left,right}`,
`ambxst:screenCorners`, `ambxst:wallpaper`.

The rect shadow follows the surface rect (`LayerMap` geometry), not
the visible content. Reservation strips span the full output height
by construction; container surfaces (OSD) can span it too while the
visible component is a small pill. A full-height rect plus the blur
spread is a full-height dark band, visible wherever the surface is
transparent. `ambxst` is also not in the default skip families (only
`quickshell` is, per BUG-2026-12-06-QUICKSHELL-LAYER-SHADOW), so these
effect-drawing surfaces are shadowed at all.

## 3. Root cause

Same class as the quickshell bug, two layers:

1. An effect-drawing shell family (`ambxst`) missing from the default
   skip list.
2. No span guard: a surface rect spanning the entire output height
   gets a full-height shadow band even when its visible component is
   small. Rect-following shadows are only correct when the rect *is*
   the component (bars, panels, launchers).

## 4. Fix plan

- Default skip list gains the `ambxst` family (sibling of
  `quickshell`; both shells draw their own effects).
- New pure guard `layer_spans_full_height(frame, output)`: a frame
  touching both the top and bottom of the output gets no shadow,
  regardless of namespace. Full-width short bars (waybar) keep theirs.
- Docs (README, config.example.lua) updated.

## 5. Verify

- `cargo test --bin eswm layer_shadow_geometry_gates_on_skip_cover_and_enable`
  — full-height frame gated even for non-skipped namespaces; full-width
  bar still shadowed.
- `cargo test --bin eswm layer_shadow_skipped_matches_exact_list` —
  `ambxst:*` family skipped by the new default list.
- `cargo test --bin eswm config_layer_shadow_skip_validates_and_applies`
  — new two-entry default.
- Full preflight green (clippy baseline warnings only, all tests, build).
- Live DRM UAT: pending operator. Expected: no full-height shadow band
  from ambxst surfaces; floating components keep a local shadow or
  none; waybar-style bars unchanged.
