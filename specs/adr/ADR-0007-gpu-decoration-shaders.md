# ADR-0007: GPU pixel shaders for decorations and titlebar glyphs

- Status: Accepted
- Date: 2026-12-01
- Deciders: eswm maintainer

## Context

ADR-0006 moved the *client surface* onto a shader but deliberately kept the
border ring and titlebar as baked alpha textures (its Decision item 3). That
left a resize path where every pointer motion re-rasterised the whole
decoration on the CPU: roughly 1M pixels and a ~3.6 MB `Vec` per frame, then a
fresh size-keyed `MemoryRenderBuffer` that was never evicted. Resizing a window
lagged the whole desktop — the compositor spent its frame budget painting
borders instead of compositing clients (BUG-2026-12-01T00-00-01-RESIZE-LAG).

Separately, the titlebar painted its three window buttons as solid colour
squares (red / yellow / grey). That is a placeholder, not a desktop: it reads as
debug output, and a near-white focused titlebar made it worse.

## Decision

1. **Draw the border ring and titlebar fill with a pixel shader.**
   `src/shaders/border.frag`, adapted from cosmic-comp's
   `rounded_outline.frag`, draws a rounded outline. `thickness == border_size`
   draws the ring; `thickness == 0` fills the rect (the titlebar). Its inner
   hole is `radius - thickness`, which is exactly the client arc from
   `rounding::client_corners`, so the ring and surface stay nested. A resize is
   now a different `dst` rect plus a few uniforms — nothing is allocated per
   size.
2. **Draw titlebar buttons as line glyphs, not squares.**
   `src/shaders/glyph.frag` draws minimize (v), maximize (^) and close (x) as
   signed-distance strokes; one shader covers all three via a `kind` uniform.
   The ink colour is derived from the titlebar background by Rec. 709 luma
   (`glyph::icon_color`): dark ink on light bars, light ink on dark bars.
3. **Muted-grey titlebar by default.** `DecorationConfig::standard()` and
   `WindowManager::new()` use `[56, 58, 62, 255]` focused and
   `[42, 44, 47, 255]` unfocused. Chrome should recede.
4. **Share one element type.** `src/pixel.rs` holds `PixelElement` (the
   `Element` / `RenderElement` plumbing); `border.rs` and `glyph.rs` supply only
   the shader program and uniforms.
5. **Titlebar buttons share one geometry and answer the pointer.**
   `wm::titlebar_buttons` derives the padded button rects once; rendering,
   hover and hit testing all read that one derivation, so a highlight can never
   promise a target the click cannot reach. Buttons are padded
   (`TITLEBAR_BUTTON_PADDING`) and separated (`TITLEBAR_BUTTON_GAP`) instead of
   hugging the strip edges. Hover is derived from the pointer location every
   frame — there is no stored hover state to fall out of sync — and draws a
   lifted fill behind the icon plus brighter ink.

ADR-0006 Decision item 3 ("keep the existing baked ring and titlebar mask") is
obsolete as of this ADR. Its reasoning still holds for the client surface,
which remains a texture shader.

## Consequences

- No CPU decoration rasterisation remains. The `rounded_alpha`,
  `rounded_rect_pixels`, `rounded_border_pixels`, `DecorationBufferKey` and both
  buffer caches are deleted; a resize allocates nothing.
- The titlebar is a shader fill, so it rounds its top corners from the same
  `ring_plan` as the ring and cannot drift from it.
- Glyphs are resolution-independent strokes: no texture atlas, no bitmap
  fallback, no per-DPI asset.
- `PixelElement::geometry()` ignores `scale` because geometry is already
  physical. Scaling it again would double-apply the output scale — the same
  trap documented in BUG-2026-12-01T00-00-00-GTK-RENDERING.
- `PixelElement` advertises no `UnderlyingStorage`, so direct scanout cannot
  bypass a shader-drawn decoration.
- The shaders are GLES-only and rely on the `AsGlRenderer` impl for the DRM
  `UdevRenderer`. eswm is DRM/libseat-only (ADR-0002), so no software path is
  lost.
- The glyph ink is contrast-derived, not configurable. A user who sets a
  mid-grey titlebar gets whichever ink the luma threshold picks; there is no
  per-button colour override and this ADR intentionally adds none.
- Button padding and gaps are dead space by design: a click in the band around
  an icon drags the window instead of pressing a button. That keeps hover and
  click in exact agreement, which the old full-slot hit test did not.
- Hover is recomputed from `UdevData::pointer_location` each frame, so it costs
  nothing to keep and nothing to invalidate. A pointer move already requests a
  redraw.
- Live DRM UAT is operator-only (grabbing the VT from an existing Wayland/X11
  session is forbidden by ADR-0002). Unit coverage pins glyph `kind`, ink
  contrast and stroke scaling; the visual result needs an operator look.
