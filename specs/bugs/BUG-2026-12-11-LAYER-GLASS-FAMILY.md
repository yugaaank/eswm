# BUG-2026-12-11-LAYER-GLASS-FAMILY: no blur behind kit (Quickshell) layer surfaces under eswm

title: Layer glass cannot frost a shell family, and never captures on a bare desktop
status: open (fix on branch layer-glass-family-blur; operator UAT pending)
severity: medium
risk: low
scope: layer rendering / backdrop glass (e22s03 follow-up)
reported_by: operator
date: "2026-12-11"

## 1. Reproduce

Live eswm session running the kit shell (`qs -p shell.qml`, ~20
`quickshell:*` layer surfaces: newbar, island, sidebarRight, dock,
settings, overview, ...):

1. Kit surfaces are translucent frost by design (they expect the
   compositor's layer blur, as under Hyprland — kit crystal mode leans
   on it entirely).
2. Under eswm the wallpaper shows through them sharp: no frost at all.
3. Opening an app window does not frost them either: their namespaces
   are not in `glass_layers`, and listing ~20 namespaces by hand is
   the only lever the exact-match lookup offers.
4. Even with a namespace listed, a bare desktop (no window placed)
   never frosts: the shared backdrop snapshot is only captured when
   a blur-eligible window exists (`udev.rs` capture gate), so layer
   glass has no texture to sample until some window opens.

## 2. Isolate

- Window frost (e18s02) and per-namespace layer glass (e22s03) both
  exist and work; the live config simply has `backdrop_blur` unset
  and no `glass_layers`, and there is no family lever to reach a
  whole shell at once.
- `layer_shadow_skip_namespaces` already solved the family problem
  for shadows (`shadow.rs::layer_shadow_skipped`: entry matches the
  bare namespace and every `entry:...` descendant, colon is the
  fence). `glass_layers` has no equivalent.
- Capture gate: `blur_eligible` is populated from placed windows
  only, so the shared snapshot (and its two-pass pre-blur) never
  runs on a windows-less desktop.
- No built-in plain-frost preset exists: `glass_presets` defaults
  to empty, so a family entry would still need a hand-defined
  preset in every config that wants plain blur.

## 3. Root cause

Three small gaps, one user-visible result (raw wallpaper through
every kit surface):

1. `glass_layers` resolution is exact-namespace only.
2. Snapshot capture eligibility ignores layer glass wants.
3. No built-in identity ("plain frost") preset to point a family
   entry at.

## 4. Fix plan

- `backdrop.rs`: pure `layer_glass_for_namespace` — exact hit first,
  else the longest family entry (`entry` or `entry:...`, colon
  fence, same semantics as `layer_shadow_skipped`). Unit tests in
  the shadow-test mould (family, fence, longest-wins).
- `udev.rs`: layer loop resolves through the helper and records
  `layer_glass_wanted` when blur is on, the surface is not a
  fullscreen host panel, and a preset resolves — texture or not.
  Capture gate becomes `backdrop_capture_wanted(window_eligible,
  layer_glass_wanted)`.
- `wm.rs`: built-in `frost` preset (identity optics) in
  `DecorationConfig::standard()`, so `glass_layers = { quickshell
  = "frost" }` works with no preset boilerplate.
- Config: `config.example.lua` documents family matching; kit's
  installer writes `set_backdrop_blur(24)` + the family entry into
  eswm configs; operator's live config gets the same two lines.

Out of scope: Hyprland-style alpha-threshold auto-blur (no
per-surface alpha sampling); fullscreen-host guard unchanged.

## 5. Verify

- `cargo test --bin eswm backdrop` — family resolution + capture
  gate contracts (RED first).
- Full preflight: `cargo clippy --all-targets && cargo test &&
  cargo build`.
- Operator UAT (live DRM): rebuild + reinstall eswm, restart
  session with kit running and crystal on — bar/notch/panels show
  blurred wallpaper through their frost on a bare desktop (no
  window open), and stay frosted with windows open; previously
  listed exact namespaces still win over the family entry
  (longest match); a non-kitten namespace (`quickshellian` test
  double) stays sharp.
