# Liquid glass in Kit on eswm

**Date:** 2026-12-19
**Kit:** `~/.config/kit` (Quickshell shell on eswm)
**eswm:** `src/backdrop.rs`, `src/shaders/backdrop_blur.frag`

## Question

Should Kit draw its own liquid-glass shader, or keep relying on
eswm's compositor glass?

## What each side can do

| Capability | eswm (compositor) | Kit (QML client) |
|---|---|---|
| See all windows below a panel | yes | no |
| Blur/refract the real scene behind a surface | yes (snapshot) | only its own QML scene via `ShaderEffectSource` (`FastBlurred.qml`) |
| Shape coverage from surface alpha | yes (`mask_tex` path) | yes (it is the surface) |
| Per-surface glass look | yes (`glass_layers` presets) | tokens in `Appearance.qml` |
| Cost | one quad per surface, blur paid per snapshot refresh | a full scene capture and shader per surface |

Kit's `FastBlurred` blurs a `blurSource` item in the same scene. It can
frost the wallpaper behind a widget, but it cannot see a terminal
window that sits under a panel, so a shell-drawn "liquid glass" would
be wallpaper-only (an xray look) and would double the blur eswm already
draws.

## Decision

**Keep the liquid shader in eswm; Kit supplies shape, alpha and
tokens.** This matches Lerp's own model: `GlassPolicy` marks
`nativeLiquidSupported` and the compositor owns the material
(`specs/tech-architecture/LERP-ESWM-PORT.md`).

## Integration plan

1. **One ground token.** Every Kit surface paints its ground from
   `Appearance.panelTransparency`/`barTransparency` (via
   `colPanelFrost`, `colBarFrost`, `colBarSurface`), never a solid
   `m3surface`/`colLayer0`. This is what makes the surface alpha - and
   therefore eswm's mask - meaningful.
2. **Namespace coverage.** eswm `glass_layers` lists the
   `quickshell:*` families that want glass; Kit's surfaces already
   name themselves (`quickshell:newbar`, `quickshell:island`,
   `quickshell:sidebarRight`, ...). Keep the family entries in
   `~/.config/eswm/config.lua` in step with Kit's surface list.
3. **Shared presets.** Map Kit's looks (`solid`/`frosted`/`clear`) to
   eswm presets (`frost`/`liquid`) so one setting drives both.
4. **Later: `lerp-blur-v1`.** Lerp's core already defines the protocol
   (`core/settings-core/protocols/lerp-blur-v1.xml`). Implementing it
   in eswm would let Kit request blur/glass per surface instead of
   matching namespaces by name - the clean long-term link.

## Not doing

- A second liquid shader in Kit: it cannot sample other clients and
  would fight the compositor's material.
- Per-surface live capture of the whole scene in the shell: expensive,
  and the compositor already has the pixels.
