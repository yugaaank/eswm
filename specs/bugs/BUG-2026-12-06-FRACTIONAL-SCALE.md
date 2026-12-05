# BUG-2026-12-06-FRACTIONAL-SCALE

title: Fractional output scaling never worked end-to-end (geometry physical, trees placed in logical-as-physical)
status: fixed
severity: high
risk: medium
scope: rendering / outputs (e08s03 lineage, exposed by e19s01 UAT)
reported_by: operator
date: "2026-12-06"
fixed_in: local-branch e19-protocol-parity

## 1. Reproduce

Live DRM session (branch build):

1. Set `es.dsp.set_output_scale("eDP-1", 1.25)` and reload config
   (runtime change), or set it before startup.
2. Windows render smaller/clustered toward the top-left; the
   wallpaper/background layer sits offset to the side (diagonal seam).

Operator report 2026-12-06: "its zoomed but the windows are smaller
and their background is at side diagonally".

## 2. Isolate

Three coupled scale-space confusions (invisible at scale 1.0):

1. **WM output geometry is physical.** Hotplug registers
   `mode_size` (1920×1200 physical) as the WM output rect regardless
   of scale (`src/udev.rs` add_output path). At scale 1.25 the logical
   output is 1536×960, but arrangement/work-areas keep using
   1920×1200. `esctl outputs` confirms geometry stays 1920×1200 after
   a runtime change to 1.25.
2. **Runtime scale changes never update WM geometry.**
   `apply_configured_scales` calls smithay
   `change_current_state(scale)` only; no `set_output_geometry`,
   no logical recompute.
3. **Surface-tree locations are logical-as-physical.**
   `render_elements_from_surface_tree` takes a *physical* location
   (smithay docs/source), but window branches pass logical `(x, y)`
   and the layer branch passes `to_physical_precise_round(1.0)` with
   scale `1.0`. At scale ≠ 1 everything lands at 1/scale coordinates
   while the damage tracker scales sizes by the output scale —
   hence shrunken, offset rendering.

## 3. Root cause

e08s03 added fractional scale *hints* (wl_output scale values) without
converting the compositor's geometry spaces: WM geometry stayed
physical, element locations stayed logical. Scale 1.0 (the operator's
default for years) made the confusion invisible.

## 4. Fix plan

- `wm::logical_size(phys_w, phys_h, scale)` pure helper
  (round-to-nearest, floor 1, non-finite/non-positive scale = 1.0).
- Hotplug: register logical geometry via the helper.
- `apply_configured_scales` becomes `&mut self`: after
  `change_current_state`, recompute logical geometry from the
  output's current mode and call `set_output_geometry` (dirty +
  MonitorLayout event already handled there); reload/startup paths
  then arrange as today.
- Render: window tree locations physical (`logical × deco_scale`),
  layer trees `to_physical_precise_round(output_scale)` with matching
  scale param; snapshot stretches gain the output-scale factor.

## 5. Verify

- `cargo test --bin eswm logical_size_rounds_physical_to_logical`
  — conversion truth table.
- Full preflight green (clippy baseline warnings only, all tests, build).
- Live DRM UAT: pending operator. Expected at 1.25 (startup *and*
  runtime toggle): layout fills the logical area correctly, wallpaper
  aligned, GTK4 clients sharp via fractional preferred-scale.
