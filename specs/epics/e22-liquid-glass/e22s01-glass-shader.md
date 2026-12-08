# e22s01 — Glass shader core

**id:** e22s01
**title:** Glass shader core (grading, tint, fresnel, specular, chromatic, refraction)
**type:** feat
**risk:** P2
**context:** domain
**maturity:** 3 (Countable)
**bcps:** 3
**delta:** MODIFIED
**status:** completed

## 1. Summary

The existing `backdrop_blur.frag` gains the hyprglass optical terms
as uniforms — color grading, tint, grain, fresnel rim, specular
angle light, chromatic aberration and edge refraction — driven by a
resolved `GlassSettings` from a new `glass` config table. Defaults
reproduce today's backdrop exactly.

Operator correction 2026-12-07: glass draws for **all** apps,
focused included (not only dimmed/listed ones). Snapshot-source
exclusion keeps the old dim/list gate so a frosted window never
samples its own content.

## 2. Goal

```lua
es.config {
  glass = {
    tint = { 136, 153, 170, 0 },  -- RRGGBBAA; alpha = strength (0 = off)
    brightness = 1.0, contrast = 1.0, saturation = 1.0, vibrancy = 0.0,
    adaptive_dim = 0.0, adaptive_boost = 0.0,
    noise = 0.0,                  -- frosted grain 0..1
    fresnel = 0.0,                -- rim glow 0..1
    specular = 0.0, specular_angle = 0,  -- degrees, 0 = from top
    chromatic = 0.0,              -- edge spectral split 0..1
    refraction = 0.0, refraction_spread = 1.0,
  },
}
```
Plus `es.dsp.set_glass_tint(r,g,b,a)` and numeric setters
(`set_glass_brightness` etc. via one validated registrar).
Strengths validate 0..=1, multipliers 0..=4 (loud rejects by key).

Shader math (all in `backdrop_blur.frag`, premultiplied output):
edge distance from rectilinear distance-to-edge; refraction offsets
the sample UV toward the window center scaled by edge falloff ×
spread; chromatic offsets per channel along the same radial by
edge falloff (edge band only — interior stays one blur sample);
fresnel = falloff glow; specular = angled linear gradient
highlight × falloff; grain = screen-space hash noise; grading =
saturation mix → vibrancy (luma-gated saturation boost) →
brightness → contrast around 0.5 → adaptive dim/boost by luma;
tint mixes toward tint RGB by tint alpha.

## 3. Scope

- `GlassSettings` + `resolve_glass(config, app)` in `lua_state.rs`
  (app/preset selection lands in e22s03; s01 resolves globals only,
  signature already takes the app for forward compatibility).
- `DecorationConfig.glass_*` fields + `glass` table parsing +
  setters.
- `backdrop.rs`: `glass_uniforms(settings, geometry, corners,
  radius_px)` pure derivation; `BlurElement::new` consumes
  `GlassSettings` (uniform list grows; edge band width derived
  from geometry size).
- `udev.rs`: composite passes resolved settings per window.

## 4. Out of scope

Blur passes (e22s02), presets/themes/per-surface (e22s03),
self_sample/xray (e22s04), frost, lens fresnel reflection.

## 5. Dependencies

e18s02 `BlurElement` + snapshot cache (verified in tree).

## 6. Zoom-out

- **`backdrop.rs`** — purpose: element + uniform derivation.
  Contracts: identity settings = today's shader output bit-for-bit
  in behavior (single blur sample path, alpha unchanged).
- **`lua_state.rs` glass resolver** — purpose: config → settings.
  Contracts: out-of-range never reaches the shader (loud rejects).

## 7. Requirements

#### MODIFIED: Backdrop blur gains liquid-glass terms
**Before:** Plain 9-tap blur + rounded mask.
**After:** Same blur, plus configurable grading/tint/edge optics;
all terms default-off = today's frame.

## 18. Verification (operator UAT, live DRM)

| # | Check | Pass |
|---|-------|------|
| 1 | Defaults: frosted windows look identical to pre-e22 (regression check) | PASS_OPERATOR |
| 2 | `tint={200,80,80,120}`: glass warms toward red at ~47% strength | PASS_OPERATOR |
| 3 | `refraction=0.8, chromatic=0.8`: rim bends and splits spectrally, center stays clean | PASS_OPERATOR |
| 4 | `fresnel=0.8, specular=0.8, specular_angle=90`: rim glow + highlight from the right edge | PASS_OPERATOR |
| 5 | `brightness=0.7, saturation=0.2`: glass darkens and desaturates | PASS_OPERATOR |
| 6 | Frame-time log shows no regression vs glass defaults (render stats) | PASS_OPERATOR |
