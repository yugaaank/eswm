# e22s04 — Self-sample and xray glass

**id:** e22s04
**title:** Self-sample and xray glass
**type:** feat
**risk:** P2
**context:** domain
**maturity:** 3 (Countable)
**bcps:** 2
**delta:** ADDED
**status:** completed

## 1. Summary

Two snapshot variants for special glass: `self_sample` mixes a
window's own (blurred) content into its glass, `xray` samples a
wallpaper/layers-only snapshot so windows under glass vanish.

## 2. Goal

```lua
es.config {
  glass = { self_sample = 0.0, xray = false },  -- also per-preset/app
}
```

- **self_sample (0..=1):** the window's cached texture
  (`capture_window_texture`, same source as e20s01's titlebar
  clone) is drawn through the blur program as an extra element
  *below* the backdrop element, and the backdrop element's alpha
  becomes `1 - self_sample` — premultiplied compositing then
  yields `backdrop*(1-self) + own*self` under the client surface.
  Per-window cost note (hyprglass-documented): busy self-sampling
  windows re-blur on content change; the cached texture refreshes
  per commit as today, one commit of lag applies.
- **xray (bool):** a second snapshot cache whose below-list is
  only the below-band layer surfaces; keyed by the same
  `BackdropKey` shape with an empty window list. Xray windows
  sample it with identical UV math.

## 3. Scope

- `lua_state.rs`: `self_sample`/`xray` keys in glass + presets
  (resolved in e22s03's chain), pure helper
  `backdrop_alpha_for_self_sample(self_sample) -> f32`.
- `udev.rs`: xray cache slots + refresh branch; composite picks
  texture by resolved xray; self-sample element insertion +
  alpha complement when the window's cached texture exists.

## 4. Out of scope

Frost masking, per-frame own-content capture (commit cache only).

## 5. Zoom-out

- **`udev.rs` composite** — purpose: pick texture/blend per window.
  Contracts: self_sample=0 or missing cache = today's single
  element path bit-for-bit; xray=off never builds the second cache.

## 6. Requirements

#### ADDED: self_sample and xray glass variants
**After:** Translucent windows can wear their own blurred content
or see straight through to the wallpaper, per preset.

## 18. Verification (operator UAT, live DRM)

| # | Check | Pass |
|---|-------|------|
| 1 | Translucent terminal with `self_sample=0.7`: its own text glows blurred inside the glass; at 0 it doesn't | PASS_OPERATOR |
| 2 | `xray=true` window over another window: only wallpaper/layers visible through the glass | PASS_OPERATOR |
| 3 | Scrolling content in the self-sampling window stays smooth (render stats) | PASS_OPERATOR |
| 4 | `self_sample=1.5` reload rejects by key name | PASS_OPERATOR |
