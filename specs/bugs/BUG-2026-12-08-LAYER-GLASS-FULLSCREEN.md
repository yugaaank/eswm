# BUG-2026-12-08-LAYER-GLASS-FULLSCREEN: fullscreen layer glass covers the whole output

## Reproduce

1. eswm config maps a fullscreen transparent Overlay layer surface to a
   glass preset, e.g. Ambxst's unified panel:
   `glass_layers = { ["ambxst"] = "liquid" }` (anchors all four edges,
   `exclusionMode: Ignore`, mostly-transparent surface).
2. Start eswm. Desktop looks normal (no snapshot texture exists yet).
3. Open any app window. The whole output turns into one magnified,
   refracted snapshot and nothing underneath ever changes again.
   Keyboard still works (quit keybind exits cleanly); render stats
   stay healthy (~1 ms frames, 0 slow).

Operator log: eswm.log 2026-12-07T21:37:48Z session (window maps
21:37:53Z, clean quit 21:37:58Z, 171 frames at 1.0 ms avg, no errors).

## Isolate

- Window glass is not the culprit: its quad is window-rect sized
  (`BlurElement` geometry = window rect, udev.rs window loop).
- Layer glass is: `layer_glass_rect` returns the full surface geometry
  when `exclusive_zone == 0`, and the unified panel's geometry is the
  whole output. The resulting `BlurElement` is an output-sized,
  alpha-1 snapshot quad in the Overlay band, pushed under the panel's
  (transparent) surface tree but above every window.
- The quad only appears once a window exists, because the shared
  backdrop snapshot texture is only captured when a blur-eligible
  window is placed — matching "breaks when I open an app".
- The snapshot excludes the glass-eligible window itself, and refresh
  is keyed/throttled, so the quad shows a stale wallpaper-only image
  and occludes all real change underneath: "zoomed liquid glass,
  nothing changes no matter what".

## Hypothesize

1. **Fullscreen host-panel layer glass (confirmed by code path above):**
   surface-sized opaque quad over the Overlay band. Falsify by checking
   `layer_glass_rect` + panel anchors/namespace mapping.
2. Window glass quad mis-sized to output: falsified — geometry is the
   window rect; symptom covers areas outside any window.
3. Backdrop snapshot texture sampled with wrong src rect (zoom without
   coverage): the zoomed look is real, but a sampling bug alone cannot
   hide windows outside the quad or freeze the desktop.

## Verify

Single root cause: hypothesis 1. `layer_glass_rect` (udev.rs) returns
full geometry for zone-0 surfaces; Ambxst `UnifiedShellPanel.qml`
anchors all edges with `exclusionMode: Ignore`; config mapped its
namespace to `liquid`. Same trap applies to `ambxst:overview` and
`ambxst:presets` (also fullscreen transparent).

## Fix

- Config (immediate): unmap fullscreen panel namespaces; keep strip
  surfaces (`ambxst:dock`, `ambxst:osd`) whose geometry is a bar/OSD
  strip, like rune-bar.
- Code guard: skip layer glass when the surface is a fullscreen host
  panel — all-edge anchored with no exclusive zone, or the glass rect
  covers the whole output. Strip bars (exclusive-zone clip) unaffected.
- Tests: `layer_glass_is_fullscreen_*` unit tests (RED first), existing
  `layer_glass_rect_*` tests stay green; full suite + clippy.
- Operator: restart eswm with fixed config; open a window — desktop
  stays live, dock/OSD keep glass, panel does not frost the output.
