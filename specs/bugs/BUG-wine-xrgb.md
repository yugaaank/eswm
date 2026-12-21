# Missing Wine dialog text and controls

Rounded window rendering discards XRGB pixels whose unused byte is zero.
Smithay selects NO_ALPHA for opaque textures. Restore opacity before clipping,
leaving ARGB, rounded edges and whole-window fades intact.
Verify with a zero-padding XRGB pixel and transparent ARGB in headless GLES,
then check the language dialog in a live session. Baseline has 45 sandbox
socket and peer credential test failures.

Headless GLES readback with RGB (32, 64, 96) and zero padding returned
transparent black before the change and (32, 64, 96, 255) after it.
ARGB alpha 0 and 128 remained unchanged. Corner coverage remained zero.
Live Wine dialog verification is pending.
