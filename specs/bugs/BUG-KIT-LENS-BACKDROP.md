# Kit lenses sample wallpaper through focused applications

A control center crop over an opaque application shows trees inside every
control. The shared snapshot still uses the window exclusion predicate,
even though windows now fall back to a layers-only base when the snapshot
contains clients. Masked lenses also derive normals from the raw pixel
distance field, so a curved rim bends straight lines in discrete steps.

1. Test shell source inclusion for focused and translucent clients. Keep
   window self-exclusion and the layers-only fallback for window consumers.
   Use the same predicate for snapshot invalidation and capture.
2. Test one-texel smoothing offsets on both axes. Cache separable smoothing
   of the distance field using the two existing scratch textures. Preserve
   the original distance for highlight placement and the alpha for coverage.
3. Run cargo test, cargo clippy, cargo build --release, GLSL validation and
   a headless rendering check. Verify live behavior after the next login.

## Straight vertical wallpaper at the rim

The panel's vertical contraction cannot displace vertical features along
a horizontal edge. Reproduce with a masked 360 by 352 pane and vertical
stripes. Compare the top band with the middle in a headless GLES render.
Test panel coordinates against offset painted bounds with cargo test
slab_horizontal. Add a bounded horizontal contraction that falls away
toward the interior for masked slabs only. Keep ordinary windows unchanged.
Verify the render, cargo clippy, cargo test and cargo build --release.

## Glass trails moving drawers

A same-size surface can commit at 60 Hz but the cache intentionally returns
an old mask for 50 ms. Each refresh also synchronizes with the GPU to scan
the mask for bounds and allocates three textures. Kit already updates its
Wayland input region with the moving content.

Test that new commits never hit the mask cache, and input bounds clip to
the physical host after scaling. Reuse the mask and both filter targets on
same-size commits. For clients with usable bounds skip the CPU readback.
Retain alpha coverage and the GPU distance profile. Compare GLES timings
on identical animation frames, run cargo test, cargo clippy, release build,
and check vertical stripe displacement. Verify live after login.
