# BUG-2026-12-09-LAYER-GLASS-STACKING: layer glass quad paints over higher surfaces in the same band

title: Layer glass quad covers content of surfaces stacked above its host
status: closed (operator UAT PASS 2026-12-10)
severity: medium
risk: low
scope: layer rendering / backdrop glass (e22s03)
reported_by: operator
date: "2026-12-09"

## 1. Reproduce

Live DRM session, MacShell quick-try config (`glass_layers = { macbarbg = "macstrip" }`, `backdrop_blur = 24`):

1. Desktop: menu bar content (clock, icons, menus) visible over its translucent bg strip.
2. Open any app window (terminal, Nautilus).
3. Bar background strip stays, but all bar content goes blank/invisible.
4. Quit the window: content returns. Killing the qs process also clears it.

Operator report 2026-12-09: "when i open any app window, the top bar is going away" — clarified as bg stays, content blank.

## 2. Isolate

- `macbar` never unmaps (eswm.log: no unmap lines; surface stays mapped).
- Band order is correct (`render_band_order`: OverlayTop above Windows).
- The layer loop pushes per surface: surface tree, then its glass element, then its shadow, into one band vec (`src/udev.rs` layer loop).
- Smithay `draw_render_elements` builds its draw list with `insert(0, element)` per element (smithay-0.7.0 `backend/renderer/utils/wayland.rs:631`): final draw order is the **reverse** of the input slice — index 0 draws last (on top), later pushes land underneath (as the existing shadow comment in the loop already states).
- Iteration order is bottom-to-top within the band, so the sequence is `[bgTree, bgGlass, barTree]`. Reversed draw: `barTree` (bottom), `bgGlass`, `bgTree` (top). The glass quad is an opaque snapshot rect the size of the bg strip, so it covers the bar content painted under it; the 10%-alpha bg fill over the quad reads as "the background stayed".

## 3. Root cause

Verified single cause: per-surface decoration push order. Glass/shadow elements pushed immediately after their own surface tree end up **above higher-stacked same-band surfaces** whose trees are pushed later. Single-surface bars (Ambxst default, rune-bar) never exposed it: with one surface, "after my tree" is also "under my tree". It needs two stacked surfaces in one band where the lower one has layer glass (MacShell `macbarbg` under `macbar`).

Contributing: the Dec-08 fullscreen guard only rejects output-covering rects; a 28px strip quad is legitimate geometry, just stacked wrong. Risk: low (render-list ordering only).

Security impact: NONE — no exploit path identified.

## 4. Fix plan

- Collect layer glass and shadow elements into per-band scratch vecs during the loop instead of pushing into the tree vec.
- After the output loop, append scratch decorations to each band vec (glass first, then shadow): later push draws underneath, so decorations land under **every** same-band tree while keeping glass above shadow, as today.
- Pure ordering helper `append_layer_decorations` with a unit test locking the push contract (trees, then glass, then shadow).
- Config: `macdock` stays unmapped (tall container surface, separate Dec-08-class issue); `macbarbg` mapping becomes correct once the fix lands.

## 5. Verify

- `cargo test --bin eswm layer_decorations` — ordering contract (RED before the helper exists).
- Full preflight: `cargo clippy --all-targets && cargo test && cargo build`.
- Operator UAT: rebuild, MacShell session, open a window — bar content stays visible over the frosted strip; dock unchanged (tint only); no bottom-half quad.
- Regression: existing `layer_glass_*` and shadow-skip tests stay green.

## Addendum (2026-12-10)

MacShell was removed; the shell is now tacit-shell (Quickshell,
`quickshell:*` namespaces) with layer glass OFF in the live config
(`glass_layers` unset). The original `macbarbg` repro therefore
cannot recur as-is: the glass-half UAT is adapted in
`specs/verifications/uat-2026-12-10-e24-closeout-live-drm.md` row C2
(unit test `layer_decorations_*` locks the ordering; live PASS only
if layer glass is re-enabled, else explicit N/A). The tree-order
half is covered by sibling BUG-2026-12-09-LAYER-STACK-ORDER row C1.
