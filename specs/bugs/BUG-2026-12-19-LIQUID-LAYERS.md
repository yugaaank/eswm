# Refractive shell layers lose wallpaper detail

The shared frost cache wins even for a refractive layer. The raw fallback
also uses panel dimensions for texture offsets. Reproduce with a short
translucent bar over a patterned wallpaper and a large frost radius.

Test source-pixel sampling and liquid pass geometry first. Give refractive
layers a separate one-level Dual Kawase filter for the 6 px liquid material,
using the full-resolution capture. Keep ordinary frost and zero blur intact.
Validate GLSL, run preflight, then compare a bar and open drawer on DRM.
