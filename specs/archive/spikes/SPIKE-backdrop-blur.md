# Spike: backdrop blur snapshot path (e18s02t1)

## Question

Can we snapshot the render stack below a translucent window into a
downscaled texture, blur it cheaply, and composite it back clipped
to the window's rounded rect — within smithay 0.7 element APIs, at
acceptable frame cost?

## Result

Partially answered — mechanics **go**, naive implementation **no-go**
on cost. Proceed only with the redesigned shared-snapshot design
(below); do not promote the prototype code as-is.

## Findings

- smithay 0.7 has every piece needed, all already exercised in this
  codebase: offscreen snapshot textures (`capture_window_texture`:
  `Offscreen::create_buffer` + `bind` + `render` +
  `draw_render_elements`), texture elements
  (`TextureRenderElement::from_texture_buffer`, used by
  `snapshot_render_element`), and custom texture shaders with
  per-element override (`RoundedElement`: 
  `compile_custom_texture_shader` + `override_default_tex_program`).
  A 9-tap gaussian + rounded-rect SDF mask shader therefore needs no
  new plumbing — `BlurElement` in `src/backdrop.rs` is a
  RoundedElement sibling.
- The prototype (per-window snapshot of below-surface trees at 1/4
  res, `backdrop_blur` config gate, decorated branch only) compiled
  and ran with zero shader/draw errors in `eswm.log`.
- Cost as built is unacceptable: operator reported heavy lag; the
  render-stats interval covering the spike session shows max frame
  59.5 ms and flip max 183 ms vs 2.4 ms / 17 ms in adjacent baseline
  intervals (avg 2.8 ms vs 0.4 ms). Multi-second frame gaps in the
  same window are session/VT boundaries, not blur cost.
- Root causes, in order:
  1. `frame.finish()` + `sync.wait()` fence **per snapshot per
     eligible window per frame** serializes the GPU pipeline.
  2. A fresh `Offscreen` texture allocation per snapshot (GL object
     churn every frame).
  3. O(windows²) work: every eligible window re-renders *all* below
     windows' surface trees into its own snapshot.
  4. `damage_since` claiming the full geometry every frame defeats
     the damage tracker's occlusion culling for everything above
     the blur rect.

## Evidence

- Prototype: `src/backdrop.rs`, `src/shaders/backdrop_blur.frag`,
  snapshot insertion in the decorated branch of `src/udev.rs`
  (commit `a14e48e`), gated by `backdrop_blur` (default 0 = off).
- Log (`~/.local/state/eswm/eswm.log`, 2026-12-05T22:30Z):
  baseline interval `75 frames, 0.4 avg ms (max 2.2)`; spike-active
  interval `111 frames, 2.8 avg ms (max 59.5, 1 slow), flip max
  183 ms`; post interval back to `0.8 avg ms (max 2.4)`. No
  backdrop/shader warnings (count 0).
- Operator report: "check logs, it was lagging a lot".

## Implications for the plan

e18s02 production design changes (see updated story spec §11):

- **One shared snapshot texture per output** at 1/4 res, allocated
  once and reused; refreshed only when damage intersects an eligible
  window's rect (cache + dirty tracking), never per window.
- **No fence wait**: snapshot render and composite are enqueued on
  the same GL context in one frame submission — ordering is
  guaranteed without `sync.wait()`. (Verify in t3 testing; keep
  finish() without wait.)
- Snapshot content = full below-stack surfaces (windows + below
  layers) minus eligible windows themselves, rendered once; each
  composite samples its window's subrect (`src` rect), blur taps in
  the composite shader as prototyped.
- `damage_since` returns real damage (snapshot version counter),
  not full-geometry-always.

## What was NOT explored

- Snapshot of the *mixed* element stack (borders/shadows/dock);
  prototype snapshots surface trees only. Decorations of below
  windows will be missing from frost — acceptable at blur radius,
  unquantified visually.
- The non-decorated render branch (border+titlebar both off).
- Multi-window eligibility caps, per-window sample-offset error at
  output edges, and interaction with presence animations (moving
  windows blur against a snapshot that lags one frame).
- Fence-free ordering proof under the multi-GPU renderer path.

## Recommendation

**go** for the redesigned shared-snapshot implementation in
e18s02t3 (with t4 damage gating folded in as a first-class
requirement, not polish); **no-go** for promoting the per-window
prototype. If the shared snapshot still cannot hold frame budget in
operator UAT, fall back to tap-blur over a *cached* snapshot (same
cache, cheaper shader) before abandoning the story.
