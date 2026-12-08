# e19s03 — Alpha modifier, single-pixel buffer, security context

**id:** e19s03
**title:** Alpha modifier, single-pixel buffer, security context
**type:** feat
**risk:** P2
**context:** domain
**maturity:** 3 (Countable)
**bcps:** 5
**delta:** ADDED
**status:** in_progress

## 1. Summary

Advertise `wp_alpha_modifier_v1` (client per-surface alpha, composed
into e18’s render alpha), `wp_single_pixel_buffer_manager_v1`, and
`wp_security_context_manager_v1`.

## 2. Problem

Clients wanting per-surface alpha must bake it into their buffers
(today: no way to ask the compositor to fade just this surface);
solid-color surfaces need full buffer allocations; sandboxed clients
have no standard listener-socket path.

## 3. Goal

- Alpha-modifier: the surface’s modifier multiplies its render alpha
  (with e18 opacity + presence), clamped like the existing factors.
- Single-pixel: clients can back surfaces with the 1px buffer +
  viewport sizing.
- Security-context: listener sockets for sandboxed clients (filter:
  all clients, same posture as session-lock).

## 4. Users

- Shells/clients fading individual surfaces (tooltips, overlays).
- Portal-sandboxed applications.

## 5. Scope

- `AlphaModifierState::new::<State>(dh)` + handler; read multiplier
  via smithay’s surface-state extension in both window render
  branches, composed in `window_surface_alpha`.
- `SinglePixelBufferState::new::<State>(dh)` + delegates (smithay
  handles buffer creation; no eswm buffer code).
- `SecurityContextState::new::<State, _>(dh, |_| true)` + delegates.

## 6. Out of scope

- Per-client alpha *policies* (that's e18 config); layer-surface
  alpha-modifier application beyond the shared surface-alpha path
  if it falls out naturally — no, keep to windows + layers via the
  same tree call sites only where they already share code.
- Sandbox policy decisions (filter stays permissive like session-lock).

## 7. Dependencies

- smithay 0.7 `wayland::alpha_modifier` (surface multiplier getters
  verified), `wayland::single_pixel_buffer`,
  `wayland::security_context`.
- e18s01 `window_surface_alpha` composition point.

## 8. Zoom-out

- **Window render branches (`udev.rs`)** — purpose: per-window
  elements. Contracts: modifier is one more multiplicative factor;
  absent modifier = 1.0 exactly as today.

## 9. Requirements

#### ADDED: Surface alpha modifier
A surface’s alpha-modifier multiplier (default unset = 1.0) multiplies
its rendered alpha alongside presence and e18 opacity factors.

#### ADDED: Single-pixel buffers and security context
Both globals advertised; single-pixel-backed surfaces render through
the existing buffer paths; security-context listener sockets can be
created by clients.

## 10. Reason for depth

Composing the modifier inside `window_surface_alpha` (one pure,
tested composition point) instead of multiplying at call sites keeps
the precedence (presence × focus-opacity × modifier) stated — and
tested — in exactly one place.

## 11. Design

- `surface_alpha_composes_modifier_with_opacity` pure helper over
  f32s (modifier Option<f32> → factor), or extend
  `window_surface_alpha` with a modifier parameter. Prefer extending
  the existing helper: signature gains `modifier: f32`.
- Read multiplier: smithay extension trait on `WlSurface`
  (`AlphaModifierSurfaceState` getters, verified present).
- States constructed in `new_state`; delegate macros for manager +
  surface objects per smithay docs.

## 12. Steps

1. RED: `surface_misc_globals_are_advertised` → verify:
   `cargo test --bin eswm surface_misc_globals_are_advertised`
2. GREEN: three states + handlers + delegates → verify: t1 + clippy
3. RED: `surface_alpha_composes_modifier_with_opacity` → verify:
   `cargo test --bin eswm surface_alpha_composes_modifier_with_opacity`
4. GREEN: modifier into `window_surface_alpha` + both branches →
   verify: t3 + clippy
5. OPERATOR UAT per §18 → verify: `verify-script: … §18`
6. Full preflight → verify:
   `cargo clippy --all-targets && cargo test && cargo build`

## 13. Test plan

- Fixture: three globals advertised.
- Pure: alpha composition truth table (modifier present/absent ×
  focus states × presence).
- Operator: wayland-info + a single-pixel client + modifier client
  if available (else explicit N/A recorded, not claimed).

## 14. Risk

P2: additive globals; alpha composition is multiplicative with
identity defaults. Worst case is double-darkening with e18 dim —
pinned by the composition test.

## 15. Security

Security-context filter `|_| true` matches our session-lock posture
(single-user compositor); revisit if a sandbox policy ever lands.

## 16. Operational impact

None when clients don't bind the globals.

## 17. Acceptance Criteria

```gherkin
Feature: Surface miscellany
  Scenario: Modifier dims multiplicatively
    Given inactive opacity 0.7 and a surface modifier of 0.5
    When the window is unfocused
    Then it renders at 0.35 presence-adjusted alpha

  Scenario: Globals advertised
    When a client enumerates globals
    Then alpha-modifier, single-pixel and security-context appear
```

## 18. Verification script (local, no CI)

Local: RED/GREEN verifies; preflight; spec-lint. Operator (live DRM),
rows PENDING_OPERATOR:

| # | Check | Result |
|---|---|---|
| 1 | `wayland-info` lists wp_alpha_modifier_v1, wp_single_pixel_buffer_manager_v1, wp_security_context_manager_v1 | PENDING_OPERATOR |
| 2 | A single-pixel-buffer client (e.g. GTK4 solid surface) renders correctly | PENDING_OPERATOR |
| 3 | Alpha-modifier behavior spot-checked if a client is available, else explicit N/A recorded | PENDING_OPERATOR |

## 19. Definition of done

- [ ] Three globals advertised; modifier composes in render alpha.
- [ ] Composition test green incl. absent-modifier identity.
- [ ] §18 operator rows recorded PASS_OPERATOR or explicit N/A.
- [ ] Preflight and spec-lint green.

## 20. References

- `specs/product/SCOPE_LATEST.yaml`
- smithay 0.7 `src/wayland/alpha_modifier/mod.rs`, `single_pixel_buffer/`, `security_context/`
- `specs/epics/e19-protocol-parity/e19s03-tasks.yaml`
