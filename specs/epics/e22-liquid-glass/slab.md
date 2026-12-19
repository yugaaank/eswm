# Slab glass

Reference: thelerp/mac 4688db5, surface/Glass.qml and liquidglass.frag.
Implement an independent opt-in slab preset. Magnify only the background
vertically about the pane center, up to 1.08x. Bound the lens to 42% of
the short side and 36 logical px. Use the painted layer bounds, with
mask coverage retained. Use the sharp five-sample spectral filter on
preblurred windows and a 16-tap disk on small frosted panels. Preserve
premultiplied alpha. Apply preset corners consistently to window clipping,
border, shadow and glass. Keep plain frost and client pixels unchanged.

Verify Lua inheritance and validation, pane geometry and offscreen GLES
with a pixel ramp, followed by preflight and a release build.

## Separate edge detail

For refractive slab windows, use the original capture from the same cache
as the frost. Lightly filter it at refracted coordinates and blend into
the frost through the bezel. Keep all interior, layer, and non-slab paths
unchanged. Do not add a capture or a full-output pass. Check a striped
source against flat frost in offscreen GLES, including alpha and fallback.

## Refract, then blur

The slab disk is centred on the refracted coordinate over the raw scene
(Mac order), not on an already-frosted texture. Falls back to the shared
frost when no raw scene is bound. Verified offscreen in GLES: the ramp
pulls toward the pane centre and the fallback stays flat.
