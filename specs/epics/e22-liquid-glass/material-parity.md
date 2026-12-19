# Liquid material calibration

Compare local Hyprlerp 8b5784b with upstream b38016a, Lerp c2ab43a
GlassPolicy and mac 4688db5 surface shader and policy tests. Use these
as visual references. Target a 36 px reference lens, 38.4 px thickness,
0.55 highlight spread and three spectral samples. Apply display scaling
separately to geometry, dispersion and hairlines. Keep client alpha and
Lua controls. Use ordinary three-level window blur with a lighter shell
filter. Do not infer a shell key from arbitrary terminal pixels.

Test display factors at 1920x1200, 4K and missing output. Check RGBA
and moving light in offscreen GLES, then run preflight and release build.
