# e20s01 — Blurred top-strip titlebar clone with flat tint

**id:** e20s01
**title:** Blurred top-strip titlebar clone with flat tint
**type:** feat
**risk:** P2
**context:** domain
**maturity:** 3 (Countable)
**bcps:** 2
**delta:** MODIFIED
**status:** completed

## 1. Summary

The server-side titlebar paints a heavily blurred stretch of the
window's own top rows (sampled GPU-side from the per-window offscreen
texture eswm already captures every commit), brightness-compressed to
a flat dark-chrome band slightly lighter than plain black. No sheen
gradient on titlebars any more; borders keep their sheen.

## 2. Problem

Titlebars render as a configured flat grey plus the e18s01 decoration
sheen — a white-weighted term at the top fading down the strip — so
every titlebar reads as a white-to-black gradient, unrelated to the
app it serves. The operator asks: make the titlebar inherit colors
from the app window, flat, and a little lighter than plain black by
default.

## 3. Goal

- Titlebar fill = blurred clone of the window's top strip (rows just
  below the titlebar), hue/variation inherited per window.
- Flat: no sheen on the titlebar in clone mode or fallback mode.
- Dark chrome always: sampled luma compressed into
  `luma_base + luma_gain * luma` (focused 0.07 + 0.27·l, unfocused
  0.045 + 0.17·l, desaturated 35%), then a small lift toward white
  (focused 6%, unfocused 4%) — pure black apps land a little lighter
  than plain black, pure white apps land dark grey. Glyph ink derived
  from the configured (dark) fallback color stays legible everywhere.
- Unfocused windows read quieter: darker + desaturated clone.
- Fallback: configured `titlebar_color_focused/unfocused` flat fill
  (sheen 0) before the first texture capture, for transparent-top
  apps (shader blends toward the fallback color by sampled alpha),
  and whenever inherit is off.
- Opt-in (`titlebar_inherit_window`, new Lua bool config key +
  `es.dsp.set_titlebar_inherit_window(bool)`); the DEFAULT is the
  flat configured colour, forced completely opaque (configured alpha
  ignored; presence-animation fade still folds in above it), no
  sheen, no blur. Operator correction 2026-12-07 flipped the
  original default-on decision.

## 4. Users

- Anyone running `titlebar_height > 0` who wants chrome that matches
  the app instead of a grey gradient sticker.

## 5. Scope

- New `src/titlebar_clone.rs`: pure helpers (strip height, focus
  tint, blur step, src rect, uniform values) + `TitlebarCloneElement`
  (TextureRenderElement<GlesTexture> wrapped like `BlurElement`,
  custom texture program cached in EGL user_data) +
  `src/shaders/titlebar_clone.frag` (9-tap blur over the strip,
  luma compression preserving hue, lift, fallback blend by alpha,
  rounded-corner SDF mask for the titlebar corners).
- `src/udev.rs`: in the titlebar branch, when inherit is on and a
  cached window texture exists, push the clone element in the exact
  slot the pixel fill occupied (after buttons, below borders);
  otherwise the existing pixel fill with sheen forced to 0.0.
- `src/wm.rs`: `DecorationConfig.titlebar_inherit_window` (default
  true).
- `src/lua_state.rs`: `titlebar_inherit_window` config key (bool,
  loud wrong-type reject) + dsp setter.
- README + config.example.lua notes.

## 6. Out of scope

- CPU average-color sampling / readback (GPU-only by design; the
  e18s02 spike measured per-window snapshot+wait at 59ms frames).
- Border color inheritance (borders keep configured colors + sheen).
- Fractional-scale decoration geometry (pre-existing logical-as-
  physical pixel-decoration quirk; the clone follows the physical
  `BlurElement` convention and aligns with the client surface).
- Live capture in the same frame a commit lands: the clone uses the
  previous commit's texture for one frame, then the commit-triggered
  redraw refreshes it (same lag the close-snapshot cache already has).

## 7. Dependencies

- `capture_window_texture` + `cached_window_textures` in `udev.rs`
  (verified: captured per commit seq/size, texture sized to
  `target_rect`, reused by close snapshots).
- `BlurElement` in `src/backdrop.rs` (verified pattern for custom
  texture programs over `TextureRenderElement<GlesTexture>` via
  `AsGlRenderer`).
- `glyph::icon_color` luminance ink (verified: derives from the
  configured dark titlebar color, which stays the fallback uniform).

## 8. Zoom-out

- **`titlebar_clone.rs`** — purpose: pure clone policy (strip/tint/
  blur/uniforms) + the render element. Callers: `udev.rs` titlebar
  branch. Contracts: outputs are plain values; shader does blur +
  tint + rounding; element never advertises underlying storage.
- **`udev.rs` titlebar branch** — purpose: per-window decoration
  assembly. Callers: DRM frame renderer. Contracts: draw order
  (borders > buttons > titlebar bg > surface) and hit-testing
  unchanged; presence alpha still folds in.

## 9. Requirements

#### MODIFIED: Titlebar inherits the app's top-row colors
**Before:** Titlebar = configured grey + sheen gradient.
**After:** Opt-in (`titlebar_inherit_window = true`): titlebar =
blurred top-strip clone, luma-compressed to flat dark chrome
slightly lighter than black, forced opaque; unfocused darker and
desaturated; fallback = flat configured color when no texture.
By default (inherit off): flat configured colour, completely
opaque, no sheen, no blur.

## 18. Verification (operator UAT, live DRM)

| # | Check | Pass |
|---|-------|------|
| 1 | DEFAULT (no inherit key): titlebar is the flat configured colour, completely opaque even if the configured colour carries alpha — no gradient, no blur; browser toolbar hue does NOT appear | PASS_OPERATOR |
| 2 | `titlebar_inherit_window = true` reload, browser with a colored toolbar/tab strip: titlebar carries that hue, blurred flat but completely opaque, boundaries with the window content continuous | PASS_OPERATOR |
| 3 | Black terminal (inherit on): titlebar is dark grey a little lighter than the terminal black, no white gradient anywhere on the strip | PASS_OPERATOR |
| 4 | Focus switch (inherit on): unfocused titlebar visibly darker/desaturated than focused; borders unchanged | PASS_OPERATOR |
| 5 | Inherit on, light app (file manager): titlebar stays dark chrome (light glyph ink legible), hue of the app top visible | PASS_OPERATOR |
| 6 | No frame-time regression felt while resizing/streaming video (clone samples the already-cached texture; no new snapshot) | PASS_OPERATOR |

## 19. Risks

- Flip risk: if smithay's src-rect UV mapping flipped the strip, the
  clone would show bottom rows — row 1 UAT catches it (tab-bar hue
  vs status-bar hue are unmistakable).
- Transparent/CSD apps: sampled alpha near 0 blends to the fallback
  color in-shader; partially transparent tops blend by alpha.
