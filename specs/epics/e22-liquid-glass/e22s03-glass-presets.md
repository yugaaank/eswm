# e22s03 — Glass presets, themes, and per-surface selection

**id:** e22s03
**title:** Glass presets, themes, and per-surface selection
**type:** feat
**risk:** P2
**context:** domain
**maturity:** 3 (Countable)
**bcps:** 2
**delta:** ADDED
**status:** completed

## 1. Summary

Named glass presets with inheritance, dark/light theme variants,
per-app preset selection, and opt-in glass behind layer surfaces —
resolved Rust-side into the same `GlassSettings` e22s01 consumes.

## 2. Goal

```lua
es.config {
  glass = {
    theme = "dark",              -- "dark" | "light"
    default_preset = "clear",
    brightness = 0.95,
    dark  = { brightness = 0.82, saturation = 0.8 },
    light = { brightness = 1.12, adaptive_boost = 0.4 },
  },
  glass_presets = {
    clear = { refraction = 0.6, chromatic = 0.5 },
    contrasted = { inherits = "clear", contrast = 0.9 },
  },
  glass_apps = { ["kitty"] = "contrasted" },
  glass_layers = { ["waybar"] = "clear", ["debug-panel"] = false },
}
```
Resolution order (later wins): built-in defaults → preset chain
(inherited first, then the preset) → theme variant of the chosen
preset → global `glass` values → theme variant of globals.
`glass_layers[name] = false` excludes a namespace; string values
name a preset; absent namespaces get no glass (opt-in).
Unknown preset names, inheritance cycles, and unknown keys reject
loudly by name at parse time.

Layer glass samples the same shared snapshot (documented v1 limit:
the focused window is excluded from snapshot sources, so a bar
over the focused window frosts what's below the stack top).

## 3. Scope

- `lua_state.rs`: `GlassPreset` partial-value tables, preset chain
  resolver `resolve_glass(..., app_id, theme)` extended, devices-
  style dynamic-key parsing for `glass_presets`/`glass_apps`/
  `glass_layers` with reference/cycle validation.
- `udev.rs`: per-window preset by app_id; layer loop pushes a
  `BlurElement` under glassed layer surfaces using their global
  rect against the shared snapshot.

## 4. Out of scope

Self-sample/xray (e22s04, keys land there), frost, automatic
dark/light detection from wallpaper luminance.

## 5. Zoom-out

- **`lua_state.rs` preset resolver** — purpose: presets+theme+
  globals → one `GlassSettings`. Contracts: cycles/unknowns are
  parse errors, never runtime surprises; depth-capped walk.
- **`udev.rs` layer glass** — purpose: opt-in frosted layer
  backdrops. Contracts: namespaces absent from `glass_layers`
  render exactly as today.

## 6. Requirements

#### ADDED: Named glass presets over windows and layers
**After:** Operators name looks once (`clear`, `contrasted`) and
apply them per app/layer; themes flip grading defaults in one key.

## 18. Verification (operator UAT, live DRM)

| # | Check | Pass |
|---|-------|------|
| 1 | `glass_apps={kitty="contrasted"}`: kitty's glass differs visibly from other windows' | PASS_OPERATOR |
| 2 | `theme="light"` reload: grading brightens per light-table values | PASS_OPERATOR |
| 3 | `glass_layers={waybar="clear"}`: bar surface frosts what's beneath it; unlisted layer unchanged | PASS_OPERATOR |
| 4 | Inheritance cycle in presets fails reload by preset name, old config kept | PASS_OPERATOR |
| 5 | Unknown preset name in `glass_apps` fails reload by name | PASS_OPERATOR |
