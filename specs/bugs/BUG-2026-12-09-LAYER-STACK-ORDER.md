# BUG-2026-12-09-LAYER-STACK-ORDER: layer trees stack inverted within a band

title: First-mapped layer surface (wallpaper) paints over later Bottom/Top surfaces
status: closed (operator UAT PASS 2026-12-10)
severity: medium
risk: low
scope: layer rendering / stack order (sibling of LAYER-GLASS-STACKING)
reported_by: operator
date: "2026-12-09"

## 1. Reproduce

Live DRM session, MacShell quick-try (awww-daemon + macdesktop):

1. Desktop shows wallpaper only; MacShell desktop icons (Bottom layer, `macdesktop`, ~/Desktop populated) never appear.
2. Killing qs changes nothing visible (icons were already covered).

## 2. Isolate

- `macdesktop` maps (eswm.log) and its scan/layout are compositor-independent (plain `find` on ~/Desktop, screen-local grid). No QML errors in qs log.
- Smithay `LayerMap::layers()` is map-order across all levels (single IndexSet, `desktop/wayland/layer.rs:173`; `layer_under` uses `.rev()` for topmost hit — later mapped = on top within a level).
- Smithay `draw_render_elements` draws the input slice in reverse (`insert(0)` per element, `backend/renderer/utils/wayland.rs:631`): first-pushed draws last (on top).
- The layer loop pushed trees in `layers()` order, so first-mapped `awww-daemon` (Background, autostarted before qs) lands on top of `macdesktop` (Bottom) in the below band. Opaque wallpaper → icons invisible. Same inversion affects Top band stacking (masked there by alpha in the reported configs).

## 3. Root cause

Verified: iteration direction mismatch with smithay's reverse draw. Push order must be topmost-first for the reversed draw to reproduce Wayland stacking (later-mapped on top within a level; bands already separate levels). Risk: low — one iterator direction; decoration ordering from LAYER-GLASS-STACKING is preserved (scratch vecs append after all trees regardless of iteration direction).

Security impact: NONE.

## 4. Fix

- Iterate `map.layers().rev()` in the layer loop so push order is topmost-first; reverse draw then restores true stacking in both bands. Snapshot below-list order also becomes visually correct (Background drawn first into the offscreen).

## 5. Verify

- Full preflight: `cargo clippy --all-targets && cargo test && cargo build`.
- Operator UAT: rebuilt binary, MacShell session — desktop icons visible at right edge over wallpaper; bar content still over bg strip (LAYER-GLASS-STACKING fix intact); dock unchanged.

## Addendum (2026-12-10)

MacShell was removed; the shell is now tacit-shell. The adapted UAT
check is row C1 in `specs/verifications/uat-2026-12-10-e24-closeout-live-drm.md`:
tacit wallpaper (Background layer) must not cover bar/notch/panel
surfaces, and opening/closing windows must not blank same-band
content. The `macdesktop` desktop-icons surface no longer exists.
