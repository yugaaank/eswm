# BUG-2026-12-11-LAYER-GLASS-INPUT-CLIP: layer glass quad frosts a mostly-transparent container surface

title: Island (860x540 transparent host) gets a full-rect frost quad over windows beneath
status: open (fix on branch layer-glass-family-blur; operator UAT pending)
severity: medium
risk: low
scope: layer rendering / backdrop glass (e22s03 follow-up to LAYER-GLASS-FAMILY)
reported_by: operator (screenshot, 2026-12-11)
date: "2026-12-11"

## 1. Reproduce

Live eswm session, kit shell, `glass_layers = { quickshell = "frost" }`:

1. Bar and dock frost correctly.
2. A large blurred rectangle (the island's full 860x540 surface)
   floats over the window beneath the notch, top-center. The notch
   chip itself is fine; the frost paints where the surface draws
   nothing.

## 2. Isolate

- `quickshell:island` is a fixed 860x540 top-anchored host window
  (kit `Island.qml:99`): the chip/sheet floats inside it, the rest
  is transparent, and the input mask (notchMask = content item) is
  exactly the drawn area.
- eswm's `layer_glass_rect` returns the full surface geometry when
  the exclusive zone is 0 (island reserves -1/Ignore with the bar
  shown, clamped to 0 in the loop), so the glass quad covers the
  whole host rect in the Top band, above every window.
- The Dec-08 fullscreen guard only rejects output-covering rects;
  an 860x540 host is legitimate geometry, just mostly empty.
- Hyprland blurs per-pixel by surface alpha, so the transparent
  surround never frosts. eswm's quad has no alpha to follow.

## 3. Root cause

Layer glass geometry is the surface rect (band-clipped), never
intersected with where the surface actually draws. Container-host
surfaces (fixed-size transparent windows carrying a small widget)
therefore frost their entire rect.

## 4. Fix plan

- Clip the glass rect to the surface's input-region bounds:
  smithay exposes `SurfaceAttributes.input_region` (the client's
  mask) via `with_states`. Pure helpers in `backdrop.rs`:
  `input_region_bounds` (union of Add rects; Subtract ignored —
  bounds are the conservative hull) and `clipped_layer_glass_rect`
  (intersect band rect with bounds+loc; empty => no glass).
- No input region set (client default: whole surface sensitive)
  keeps today's full-rect behaviour. Fullscreen-host guard runs
  first, unchanged, so the islandAway catcher stays skipped.
- Unit tests: bounds union/fence, island-shaped clip, no-overlap,
  no-region passthrough.

Out of scope: per-pixel alpha-aware glass (offscreen surface pass).

## 5. Verify

- `cargo test --bin eswm backdrop` — clip contracts (RED first).
- Full preflight: clippy + test + build.
- Operator UAT: island chip/sheet frosts; the surround over
  windows stays clear (screenshot rig: chat window under notch);
  bar/dock frost unchanged; sheet open/close keeps the frost
  glued to the drawn sheet, not the 860x540 host.
