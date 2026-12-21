# Kit glass loses detail before refraction

ESWM's DRM layer renderer requests a filtered snapshot for every refractive
layer. Kit needs Kitty's optics over the raw snapshot.

1. Run cargo test kit_clear and reproduce rejection of layer_blur = false.
2. Resolve the optional flag through preset inheritance, defaulting to true.
3. Use the raw snapshot and zero sampling radius for clear layers. Preserve
   fast refresh and avoid requesting a filter solely for a clear layer.
4. Run cargo clippy, cargo test and cargo build --release. Check the Lua
   config with luac and preserve compatibility with the running compositor.

## Masked edges look flat

Changing refraction spread from one to zero barely changed the live bar.
The final distance texture has only level zero. Binding it manually bypasses
Smithay’s primary texture filter setup. Test GLES sampling with a known
distance ramp, set a non-mipmap filter and clamp both axes, and verify the
gradient survives. Run cargo test, cargo clippy and cargo build --release.
