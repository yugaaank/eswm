# Minimal titlebar

## Requirements

### MODIFIED Window decorations
Before, one global height controlled a strip with three chevrons/cross controls.
After, es.titlebar selects a 28px minimal strip with an app icon at the left,
centered title, line, square and cross. Keep one maximize action in both states.
Allow glass independently of window blur, app overrides and visibility by mode.
Keep legacy height settings and explicit zero. One layout must serve drawing and input.

## Verification
1. Parse defaults and invalid settings → verify: cargo test minimal_titlebar
2. Check narrow windows, text and buttons → verify: cargo test titlebar
3. Check all paths → verify: cargo clippy && cargo test && cargo build
4. On a new DRM session check floating, tiled and maximized windows, reload glass,
   and check titlebar actions → verify: esctl windows

PangoCairo [OK] handles shaping, GdkPixbuf [OK] decodes icons and freedesktop-icons
[OK] resolves themes. Cache pixels across idle frames. No new style selector.
