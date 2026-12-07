# Liquid Glass (hyprglass-style) for eswm — feasibility map (2026-12-07)

**Reference:** `hyprnux/hyprglass` (BSD-3-Clause, Hyprland plugin):
frosted multi-pass blur + edge refraction/lens distortion, chromatic
aberration, fresnel rim glow, specular + bevel lighting, color
grading (brightness/contrast/saturation/vibrancy/adaptive dim/boost
per dark/light theme), tint, frosted-grain noise, `self_sample`
(window's own content mixed into its glass), `xray` (wallpaper-only
backdrop), `frost` (extra blur where windows sit behind), focus
light, presets/themes/per-window/per-layer config resolution.
Technique reference only — eswm implements from the feature
description and first-principles shader math, no ported code.

## eswm assets already in tree (e18s01/s02, e20s01)

- `backdrop.rs` `BlurElement`: custom texture program over a shared
  4×-downscaled whole-output snapshot, refreshed only when
  `BackdropKey` (below-stack commits+rects) changes; rounded-corner
  SDF mask; eligibility gating (listed app or translucent-by-opacity).
- `border.frag` sheen: top-weighted additive light on decorations.
- `capture_window_texture` per-window cached textures (proven
  samplable by e20s01's titlebar clone).
- `layer_shadow_skip_namespaces` precedent for per-namespace gating.
- e21s03 merge-resolver pattern for preset/override resolution.

## Feature-by-feature feasibility

| hyprglass feature | eswm today | Path | Size |
|---|---|---|---|
| Frosted blur | 9-tap single pass on downscaled snapshot | Wider two-ring kernel, or 2nd pass into a scratch texture **once per snapshot refresh** (shared, damage-gated — the e18s02 per-window 59ms trap stays avoided) | M |
| Brightness/contrast/saturation/vibrancy/adaptive dim+boost | none | Uniforms in `backdrop_blur.frag` grading block | S |
| Tint | none | `tint_color` uniform blended by alpha | S |
| Frosted grain | none | Hash noise in shader | S |
| Fresnel rim glow | sheen on borders only | SDF edge-distance falloff term in blur shader | S |
| Specular angle highlight | sheen is top-only fixed | Directional gradient uniform (angle) | S |
| Bevel lit line | crude version = border ring + sheen | Directional edge term in `border.frag` | S–M |
| Chromatic aberration | none | Per-channel UV offsets × edge falloff (cost: up to 3× taps near rim only) | M |
| Edge refraction / lens (`refraction_*`, `edge_height`) | none | UV displacement along SDF gradient near rim; profile curve shapes depth | M |
| Fresnel reflection (lens mirror) | none | Reflect UV in edge band; needs refraction first | M |
| `self_sample` | per-window textures cached | Second sampler mix in shader, or pre-blended element layering | M |
| `xray` | snapshot is below-stack incl. windows | Second snapshot from layers-only list (existing helper takes the list) | S–M |
| `frost` (extra blur over windows) | none | Full vs layers-only snapshot diff mask — extra snapshot + mask math | L |
| Themes/presets/per-surface config | `blur_app_ids` + namespace skip-list only | Rust-side merge resolvers (e21s03 pattern); manual dark/light theme first | M |
| Focus light | border colors carry focus | Edge-glow term in `border.frag` for focused ring | S |

## Proposed phasing for e22 (not yet scoped)

1. **Glass shader core** — grading/tint/noise/fresnel/specular/
   chromatic/refraction uniforms on the existing `BlurElement`
   shader; `glass_*` Lua keys; defaults reproduce today's backdrop
   look, a mild built-in preset shows the liquid-glass edge terms.
2. **Blur quality** — two-pass shared blur at snapshot refresh,
   radius honored in px across passes.
3. **Presets/themes/surfaces** — named preset tables with
   inheritance resolved Rust-side, dark/light theme variants,
   per-app and per-layer-namespace selection.
4. **Self-sample + xray** — own-content mixing and wallpaper-only
   snapshot variants.
Deferred: `frost` masking, lens fresnel reflection polish.

## Constraints carried over

- No per-window snapshots on the frame path (e18s02 spike verdict).
- Everything damage-gated by `BackdropKey`; disabled = zero cost.
- Opaque windows never pay (existing eligibility gate).
- Reference-only for hyprglass code (BSD-3 permits reuse with
  notices, but eswm implements the techniques independently).

## Efficiency design (operator requirement, 2026-12-07)

"Completely efficient, very less resource overhead" is achievable
because the expensive part — blur — can be paid **once per snapshot
refresh on the shared downscaled texture**, never per window or per
frame:

1. **Disabled = literally zero.** No eligible (translucent/listed)
   windows → no snapshot, no elements, no shader cost. All new
   glass terms default to producing today's look, then to off.
2. **Idle/static desktop = zero.** `BackdropKey` unchanged → snapshot
   reused as-is; nothing re-blurs while the desktop sits still.
   Elements only repaint through the existing damage tracker.
3. **Refresh is bounded and small.** Extra blur passes run on the
   already-downscaled snapshot (1080p ÷ 4 = 480×270 ≈ 0.13 Mpx)
   once per key change, not per window. 2–3 passes there are
   sub-millisecond GPU work, versus the 59ms full-res per-window
   snapshots the e18s02 spike rejected.
4. **Per-window per-frame cost is one quad.** With blur baked into
   the shared texture, each frosted window's shader is one sample
   plus grading/refraction math. Edge-only effects (chromatic
   aberration, refraction) branch on SDF edge distance: interior
   pixels take the one-sample path, only the rim band pays for
   extra fetches. Noise is one precomputed-texture fetch, no
   per-pixel hash.
5. **Expensive hyprglass features deferred by design.**
   `self_sample` re-blurs a window's own content on every change
   (hyprglass itself flags busy windows costing more); `frost`
   needs a second snapshot diffed as a mask. Both stay out until
   the cheap core is proven measured-fast.
6. **Measured gate, not vibes.** eswm already logs frame costs
   (`render_stats_tick`); the e22 UAT includes a blur-on vs
   blur-off frame-time comparison, and the downscale factor stays
   tunable (4× default) if a weak GPU needs 8×.
