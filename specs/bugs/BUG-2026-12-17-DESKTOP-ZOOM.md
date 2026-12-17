# Repeated decoration edges during desktop zoom

Reported on the DRM build with visible windows. The previous renderer scaled
each element independently. Rounded surface uniforms capture the original
physical position and size, while the rescaled draw call changes the destination.
This breaks the shared coordinate system for the window and decorations.

Test pointer-anchored source geometry at fractional zoom, edge clamping and
keyboard steps from a pinch level. Compose the scene once at native output
scale into a reusable per-output GPU texture, then sample one bounded viewport.
Keep normal rendering at 1x, on session lock and on allocation failure.
Bind Super with equal, shifted equal, plus, minus and keypad equivalents.
Run preflight and release build. Visual verification needs a fresh DRM session.
