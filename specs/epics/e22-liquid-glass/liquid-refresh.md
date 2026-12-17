# Liquid glass refresh

Use Hyprlerp's liquid material as a visual reference. Retain eswm's per-output
snapshot and surface alpha masks. Compute the interior distance from surface alpha separately from background
colour so translucent fills and opaque labels share one optical surface.
Use horizontal and vertical Gaussian passes, then sample the cached result.
Measure displacement in output pixels. Use analytic rounded rectangle normals
for windows and central differences of the cached distance field for layers.

Exercise the preset through Lua, compile the GLES shader and run renderer tests.
Check short bars, rounded corners and open drawers on a patterned wallpaper.
Keep ordinary windows and unselected namespaces unchanged.
