# Window glass composition

Keep the shadow outside the original rounded frame even when offset.
Use a layers-only base for windows, adding only lower overlapping windows
via the private cache. Preserve the separate shell source and explicit
self-sampling. Filter window snapshots with radius-dependent Dual Kawase
passes and invalidate on radius or output changes. Keep client text sharp.

Test offset geometry, focus-independent sourcing and pyramid sizes.
Run preflight and GLSL validation. Compare focused and inactive Kitty
over widgets on DRM with native opacity unchanged.

Follow-up: seams at (960, 600) on a 1920 × 1200 output. Smithay defaults
an omitted source to the destination size. Specify full input bounds
independently of the output and test both directions and odd dimensions.

Optical follow-up: preserve the bright hairline and extend the window
bevel's directional reflection into the lens. Compare GLES renders with
and without bevel on the same captured sky. Require measurable light at
6 px and unchanged interior at 32 px. Leave layer masks and plain frost alone.

Use the cursor's physical render coordinates for a localized reflection
on refractive window rims. Scale the light radius with output scale.
Increase curvature through the middle of the lens, preserving the outer
edge and flat center. Test fractional scaling, near/far pointer positions,
flat frost and the lens displacement on a ramp in offscreen GLES.
