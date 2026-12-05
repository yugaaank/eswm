# Impact — e18 transparency & glass

## Target

Two stories. e18s01: per-window inactive opacity in the udev render
loop + a `sheen` uniform in the border/titlebar SDF shader
(`src/border.rs`, `src/shaders/border.frag`), config plumbing in
`src/lua_state.rs` / `src/wm.rs` (`window_opacity_inactive`,
`decoration_sheen`). e18s02: backdrop blur — snapshot the elements
under a translucent window into a downscaled texture (smithay
renderer `blit`/`copy_texture` path, spike-gated), dual-filter
pyramid blur, composite clipped to the window’s rounded rect;
config `backdrop_blur` radius + `blur_app_ids` list.

## Dependents (additive; existing paths gain multipliers)

- `src/udev.rs` — both window render branches multiply surface alpha
  by the inactive factor (focused = 1.0); shadow alpha follows.
  Presence-animation alpha composes multiplicatively, so fades and
  dimming cannot fight.
- `src/border.rs` + `border.frag` — one uniform added; existing
  callers pass the config sheen. Ring geometry/plans unchanged.
- `src/lua_state.rs` / `src/wm.rs` — two f32 config fields following
  the `shadow_*` pattern exactly (parse-validate-apply, dsp setters).
- e18s02 additionally touches the frame assembly in `udev.rs`
  (snapshot + composite elements inserted under blur windows) — the
  only structurally new render code, isolated behind a config gate
  that defaults off.

## Affected Stories

- e18s01 (new): opacity + glass decorations.
- e18s02 (new): backdrop blur (spike-gated).
- e15 animations: alpha composition is multiplicative with presence
  alpha — fade/slide behavior preserved (tests pin the helper).
- e16 shadows: shadow element alpha already takes a multiplier;
  inactive dimming multiplies through the same parameter.

## Test Coverage

- Existing: presence-alpha math, border ring plans/uniforms, config
  validation suites — patterns the new tests mirror.
- New pure tests: surface-alpha factor, config range validation,
  blur gating + downscale dimensions.
- Gap (inherent): shader sheen and the blur composite are GPU-visual;
  fixture tests cannot see them. Mitigated by operator DRM checklists;
  the s02 spike must produce screenshot evidence before GREEN.

## Risk: Medium (s01) / High (s02 until spike lands)

s01 is additive multipliers + one shader uniform — low blast radius,
fully gated by defaults (opacity 1.0, sheen subtle). s02 introduces
render-to-texture compositing in the frame path — the spike task
exists to kill or confirm that risk before implementation commits.

## Recommended action

Proceed staged: e18s01 now (opacity + sheen, operator UAT), then the
e18s02 spike with a go/no-go recorded in specs/archive/spikes/
before any production blur code.
