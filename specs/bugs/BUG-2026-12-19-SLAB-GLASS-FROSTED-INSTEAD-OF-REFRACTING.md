# BUG-2026-12-19: Slab glass loses refraction when the scene is preblurred

status: fixed in code (operator visual check pending)
severity: medium
scope: window backdrop glass
reported_by: operator
date: "2026-12-19"

## Reproduce

Run a translucent Kitty window with `slab = true`, liquid refraction,
and configured backdrop blur. The pane looks like uniform heavy frost;
the wallpaper does not bend through the pane.

## Root cause

The edge-detail path is enabled only when raw and preblurred scene
textures have identical pixel dimensions. The shared blur is downscaled,
so the condition fails. Also, the raw shared snapshot is passed only when
the composite blur radius is zero. Both gates disable raw scene sampling
for the normal frosted slab configuration.

## Fix

- Permit normalized-UV sampling from a raw snapshot at a different
  resolution than its preblurred companion.
- Keep the matching raw snapshot attached for regular and xray windows,
  including when the displayed texture is preblurred.
- Keep the refraction path disabled when no raw texture or no slab
  refraction is configured.

## Verify

- Unit test: slab edge detail accepts a differently scaled raw source
  and rejects disabled/non-slab optics.
- `glslangValidator -S frag src/shaders/backdrop_blur.frag`
- `cargo clippy && cargo test && cargo build`
- Live visual check requires rebuilding/restarting in the DRM session.
