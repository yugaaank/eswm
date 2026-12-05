# e18s01 — Inactive window opacity and glass decorations

**id:** e18s01
**title:** Inactive window opacity and glass decorations
**type:** feat
**risk:** P2
**context:** domain
**maturity:** 3 (Countable)
**bcps:** 5
**delta:** MODIFIED
**status:** completed

## 1. Summary

Configurable inactive-window opacity plus a specular sheen in the
existing border/titlebar SDF shader — the cheap 80% of the liquid-glass
look, with no backdrop sampling.

## 2. Problem

Every window renders fully opaque; the only alpha in the system is the
150 ms presence animation. Inactive windows shout as loud as the
focused one, and flat decorations cannot sell depth. rune (the
operator's UI library) gets its glass feel from rim light + translucency
first, optics second — the rim/translucency half is available here
today.

## 3. Goal

- `window_opacity_inactive` (default 1.0): unfocused windows render at
  that alpha (shadow follows); focused windows always 1.0.
- `decoration_sheen` (default 0.2): a top-weighted specular term in
  `border.frag` for titlebar fill and border ring.
- Titlebar/border translucency via existing color alpha (already
  folded into element alpha by `border_element`).

## 4. Users

- Operators who want focus readable at a glance (dim = background).
- Anyone themeing decorations via titlebar/border colors.

## 5. Scope

- `window_surface_alpha(presence, focused, inactive_opacity)` pure
  helper in `udev.rs` (pure-policy pattern), applied at both window
  render branches to surface and shadow alphas.
- `sheen` uniform threaded through `border_uniforms`/`border_element`
  into `border.frag` (top-weighted additive term, premultiplied-safe).
- Config: fields + validation (0.0..=1.0, loud rejects) + `es.dsp`
  setters for both knobs.

## 6. Out of scope

- Backdrop sampling/blur (e18s02), active-window opacity, refraction.
- Layer/dock opacity. Client-content changes of any kind.

## 7. Dependencies

- Presence `transform.alpha` plumbing in `src/udev.rs` (verified:
  surface trees and shadow elements already consume it).
- `border_element` already folds `color[3]` into element alpha
  (`src/border.rs:125`) — titlebar translucency needs no new code.
- Config float precedent: `config_number` + range-reject pattern
  (shadow_blur cap) in `src/lua_state.rs`.

## 8. Zoom-out

- **`udev.rs` window render branches** — purpose: build per-window
  elements per band. Callers: DRM frame renderer. Contracts: presence
  alpha still composes (fade × dim), geometry/focus unchanged.
- **`border.rs`/`border.frag`** — purpose: SDF ring/fill decorations.
  Contracts: ring plans unchanged; sheen is additive light, never
  darkens; premultiplied output preserved.

## 9. Requirements

#### MODIFIED: Inactive windows dim by config
**Before:** Unfocused windows render at full opacity; only border
colors distinguish focus.
**After:** With `window_opacity_inactive < 1.0`, unfocused window
surfaces (and their shadows) render at that alpha × presence alpha;
focused windows always render at presence alpha alone. Default 1.0
reproduces today's rendering byte-for-byte.

#### ADDED: Decoration sheen
`decoration_sheen` (0.0..=1.0, default 0.2) adds a top-weighted
specular term to border/titlebar fragments. 0.0 reproduces today's
flat fill exactly.

## 10. Reason for depth

`window_surface_alpha` is pure because dimming interacts with three
other alpha sources (presence fade, close snapshots, shadow alpha);
one tested composition point prevents each call site inventing its
own precedence.

## 11. Design

- `udev.rs`: `fn window_surface_alpha(presence: f32, focused: bool,
  inactive_opacity: f32) -> f32` — clamp01(presence) × (focused ?
  1.0 : clamp01(inactive)), non-finite presence → treat as 1.0
  (mirrors the existing alpha sanitize at udev.rs:1223).
- Both window branches pass the factored alpha to
  `render_elements_from_surface_tree` and `shadow_element`.
- `border.rs`: `border_uniforms` gains `sheen: f32` →
  `Uniform::new("sheen", sheen)`; `border_element` gains a `sheen`
  parameter (call sites pass `dec.decoration_sheen`).
- `border.frag`: `uniform float sheen;` — `float top = pow(1.0 -
  v_coords.y, 2.0); mix_color.rgb += vec3(sheen * top) *
  (outer_alpha * inner_alpha) * alpha;` after the mix, before output.
- Config (`DecorationConfig`): `window_opacity_inactive: f32 = 1.0`,
  `decoration_sheen: f32 = 0.2`; parse via `config_number` +
  0.0..=1.0 range error naming the key; apply in
  `apply_config_values`; `es.dsp.set_window_opacity_inactive` /
  `set_decoration_sheen` with the same range check.

## 12. Steps

1. RED: `window_surface_alpha_dims_only_inactive` +
   border-uniforms sheen assertion → verify:
   `cargo test --bin eswm window_surface_alpha_dims_only_inactive`
2. GREEN: helper + shader uniform + both render branches → verify:
   t1 + clippy
3. RED: `config_window_glass_validates_and_applies` (valid apply,
   out-of-range/wrong-type rejects by key, dsp range) → verify:
   `cargo test --bin eswm config_window_glass_validates_and_applies`
4. GREEN: config plumbing → verify: t3 + clippy
5. Docs (README + config.example.lua) → verify:
   `grep -q window_opacity_inactive README.md`
6. OPERATOR UAT per §18 → verify: `verify-script: … §18`
7. Full preflight → verify:
   `cargo clippy --all-targets && cargo test && cargo build`

## 13. Test plan

- Pure: alpha factor truth table (focused/inactive × presence 0/0.5/1),
  sheen uniform passthrough, config validation/atomicity.
- Visual: operator UAT only (shader sheen cannot be asserted
  GPU-less; alpha factor is covered pure).

## 14. Risk

P2: display-only multipliers with identity defaults. The one real
hazard is alpha precedence against presence fades — pinned by the
pure helper tests.

## 15. Security

None. Config values are operator-supplied, range-validated; no new
client-facing surface. No new security findings expected.

## 16. Operational impact

Defaults change decoration appearance subtly (sheen 0.2) — intentional,
configurable to 0. Inactive dimming is opt-in (default 1.0).

## 17. Acceptance Criteria

```gherkin
Feature: Inactive opacity and glass decorations
  Scenario: Dim follows focus
    Given window_opacity_inactive = 0.85
    When a window loses focus
    Then it renders at 0.85 alpha and its shadow dims with it
    And regains full opacity on focus

  Scenario: Animations still compose
    Given an opening window
    Then its fade multiplies the dim factor, never replaces it

  Scenario: Sheen is flat at zero
    Given decoration_sheen = 0.0
    Then titlebar and borders render exactly as before
```

## 18. Verification script (local, no CI)

Local (agent): RED/GREEN verifies per §12; preflight; spec-lint.
Operator (live DRM, VT only), rows PENDING_OPERATOR until recorded:

| # | Check | Result |
|---|---|---|
| 1 | `window_opacity_inactive = 0.85` + reload: unfocused windows translucent, focused opaque; back to 1.0 restores | PASS_OPERATOR |
| 2 | Open/close animations still fade/slide correctly while dimming is on | PASS_OPERATOR |
| 3 | `decoration_sheen` 0 vs 0.35: visible top sheen on titlebar/borders, flat at 0 | PASS_OPERATOR |
| 4 | Invalid value (-0.5) fails reload loudly, previous config keeps running | PASS_OPERATOR |

Closed 2026-12-06 on branch `e18-transparency-glass` (stacked on
fix-layer-shadow-span): RED/GREEN pairs `39fc8bb`/`5127595` (alpha
factor + sheen render), `4b9ef72`/`4f090c5` (config validation +
setters), docs `df0ff25`. Preflight green: clippy `--all-targets`
(baseline warnings only), 438 inline tests, build. The operator ran
the live DRM session (values added to the live config: inactive 0.85,
sheen 0.35) and confirmed all four §18 rows (PASS_OPERATOR above); the
agent records the operator's report and claims no visual pass of its
own.

## 19. Definition of done

- [x] Alpha helper + sheen uniform implemented and tested.
- [x] Config validates/applies atomically; dsp setters ranged.
- [x] §18 operator rows recorded PASS_OPERATOR or explicit N/A.
- [x] Preflight and spec-lint green.

## 20. References

- `specs/product/SCOPE_LATEST.yaml`, `specs/IMPACT_LATEST.md`
- `~/Projects/uilib/rune/crates/rune-light/README.md` (techniques table — reference only)
- `src/shaders/border.frag`, `src/border.rs`, `src/udev.rs`
- `specs/epics/e18-transparency-glass/e18s01-tasks.yaml`
