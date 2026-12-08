# e22s02 — Two-pass shared blur at snapshot refresh

**id:** e22s02
**title:** Two-pass shared blur at snapshot refresh
**type:** perf
**risk:** P2
**context:** domain
**maturity:** 3 (Countable)
**bcps:** 2
**delta:** MODIFIED
**status:** completed

## 1. Summary

Blur quality stops being one 9-tap pass per window per frame: the
shared snapshot gets two gaussian passes at refresh time (once per
`BackdropKey` change, at downscaled resolution), and each window's
element samples the pre-blurred texture with a single tap.

## 2. Problem

Per-window 9-tap sampling pays the blur cost for every frosted
window every frame, and one pass at radius R has a hard kernel:
soft frost needs either huge taps or visible banding.

## 3. Goal

- `snapshot_shared_backdrop` renders below-stack into the cache
  texture, then `backdrop::blur_texture_pass` runs the gaussian
  program over it into a second cached texture (ping-pong not
  needed: 2 passes = src → blur1 → blur2, or one wider pass when
  radius is small — keep it simple: exactly 2 passes of step s/2).
- Composites sample the blurred texture; `BlurElement` tap step
  becomes 0 (shader's center-tap path), keeping edge terms from
  e22s01 (they offset the UV before sampling).
- Fallback: if the blur pass fails to build, composites sample the
  raw snapshot with the old per-window taps (today's behavior).
- Radius: existing `backdrop_blur` px, converted to downscaled-texel
  steps at pass time (`blur_pass_step` pure helper).

## 4. Scope

- `backdrop.rs`: `blur_pass_step(tex_w, tex_h, radius_downscaled_px)`,
  `blur_texture_pass(renderer, src, dst_cache, size, step)` reusing
  the backdrop program with identity grading/corners.
- `udev.rs`: second cache slot (`backdrop_blur_texture`), refresh
  path runs both passes under the same `BackdropKey`; composite
  picks blurred texture + zero step when available.

## 5. Out of scope

Per-window radii (one shared radius, as today), mip-chain blur,
frost masking.

## 6. Zoom-out

- **`backdrop.rs` blur pass** — purpose: texture→texture gaussian.
  Contracts: output size = input size; failure returns None and
  callers fall back to the raw snapshot.
- **`udev.rs` snapshot refresh** — purpose: own both caches under
  one key. Contracts: blurred cache never outlives its source
  key — both refresh together or neither is sampled.

## 7. Requirements

#### MODIFIED: Blur paid once per refresh, sampled everywhere
**Before:** 9 taps × per frosted window per frame.
**After:** 2 passes × once per snapshot change; windows sample once.

## 18. Verification (operator UAT, live DRM)

| # | Check | Pass |
|---|-------|------|
| 1 | Frost looks softer/more even at `backdrop_blur=24` (no banding steps) | PASS_OPERATOR |
| 2 | Dragging a window under a frosted one stays smooth; no frame-time spike in render stats vs e22s01 | PASS_OPERATOR |
| 3 | Large radius (80px) via reload changes frost softness without restart | PASS_OPERATOR |
| 4 | `backdrop_blur=0` (off): zero snapshot/blur work, sharp windows (log shows no snapshot refresh) | PASS_OPERATOR |
