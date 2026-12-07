# BUG-2026-12-07-GLASS-WHITE-WASH: liquid glass rims wash white instead of refractive

## Report (operator, live session)

"good refraction is there but it's not exactly liquid glass, it has
this white wash type thing on the borders" — with the `clear`
preset (fresnel 0.6, specular 0.7).

## Root cause

In `backdrop_blur.frag` (e22s01):

- The edge band is 18% of the smaller window dimension, so the
  rim terms (`edge`) are significant tens of pixels inside the
  border — a broad gradient, not a rim.
- Fresnel adds `vec3(fresnel_strength) * edge²` raw white:
  +0.6 along the whole rim at that preset strength.
- Specular adds `pow(spec_t, 3) * edge` white: at angle 0 the
  entire top edge sits at spec_t = 1, another +0.7 wash.
- Refraction pull is linear in `edge` and capped at
  `band * 0.35`, so the bend is spread thin while the white terms
  dominate the look.

## Fix

- Band narrows to 12% and lit terms use `rim = edge²`, hugging
  the border.
- Fresnel contribution capped at 35% of strength.
- Specular uses `pow(spec_t, 6) * rim` — a streak, not a wash.
- Refraction scales with `rim` at `band * 0.6` pull: concentrated
  lens bend at the very edge, clean interior. Chromatic follows
  the rim too.

## Verify

- `glslangValidator -S frag src/shaders/backdrop_blur.frag`
- `cargo test` (glass uniform/config tests unaffected)
- Operator visual UAT: borders should read as bent background
  with a thin lit line; no white band inside the window.
