# e19s01 — Fractional scale and cursor shape protocols

**id:** e19s01
**title:** Fractional scale and cursor shape protocols
**type:** feat
**risk:** P2
**context:** domain
**maturity:** 3 (Countable)
**bcps:** 4
**delta:** ADDED
**status:** in_progress

## 1. Summary

Advertise `wp_fractional_scale_manager_v1` and
`wp_cursor_shape_manager_v1` (both smithay-shipped states), wire
preferred-scale events to the existing output-scale path, and map
cursor-shape requests onto the existing xcursor theme loading.

## 2. Problem

eswm tracks fractional scales internally (125%/150% rendering works)
but never advertises the manager, and cursor shapes fall back to the
legacy `wl_pointer.set_cursor` path only. Modern GTK4/Qt6 clients
query both globals; absence degrades scaling hints and cursor changes.

## 3. Goal

- Both globals advertised; fractional clients receive `preferred_scale`
  per output and on `set_output_scale` changes.
- Cursor-shape requests display the themed shape for as long as the
  requesting client holds pointer focus (legacy path resumes after).

## 4. Users

- GTK4/Qt6 apps at fractional output scales.
- Any client requesting named cursor shapes (browsers, IDEs).

## 5. Scope

- `FractionalScaleManagerState::new::<State>(dh)` +
  `FractionalScaleHandler` (preferred-scale callback records nothing
  extra; smithay sends events from the state on output updates).
- `CursorShapeManagerState::new::<State>(dh)` +
  `CursorShapeHandler`: map `CursorShape` enum → xcursor theme name
  (pure `cursor_shape_name` helper), load via existing cursor loader,
  apply while that client's surface has pointer focus.
- Delegate macros in `main.rs` (same pattern as existing states).

## 6. Out of scope

- Changing how scales are applied (existing fractional rendering stays).
- Cursor themes beyond the system xcursor theme already in use.
- Touch/tablet cursors.

## 7. Dependencies

- smithay 0.7 `wayland::fractional_scale` + `wayland::cursor_shape`
  (constructors verified 2026-12-06).
- Existing cursor image loading in `src/udev.rs` (xcursor parser +
  `cursor_images` cache) and pointer-focus tracking.

## 8. Zoom-out

- **`new_state` (`main.rs`)** — purpose: construct every protocol
  state. Contracts unchanged; two more fields.
- **Cursor path (`udev.rs`)** — purpose: resolve+draw pointer cursor
  per frame. Contracts: shape request is an override layer above the
  legacy cursor; cleared on focus loss/client death by smithay state.

## 9. Requirements

#### ADDED: Fractional scale manager
Clients binding `wp_fractional_scale_manager_v1` receive a
`preferred_scale` event for their output on bind and whenever
`es.dsp.set_output_scale` changes it.

#### ADDED: Cursor shape requests
A client's `set_shape` request displays the mapped theme cursor
while its surface holds pointer focus; the legacy cursor resumes
afterwards. Unmappable shapes fall back to the default cursor.

## 10. Reason for depth

The enum→theme-name map is pure and total (every variant), because a
partial map silently degrades some client (text cursor in an IDE is
the classic casualty) with no test able to catch it later.

## 11. Design

- Fields: `fractional_scale_state`, `cursor_shape_state` in `State`.
- `fn cursor_shape_name(shape: CursorShape) -> &'static str` in
  `udev.rs` (smithay `cursor_shape::CursorShape` enum → xcursor names:
  default/pointer/text/move/cell/crosshair/aliases…).
- Handler impl stores `requested_shape: Option<CursorShape>` per
  pointer focus resolution; the existing cursor-draw path prefers it.
  smithay's state already tracks per-pointer shape requests; eswm
  reads via the handler callback on change.
- Preferred-scale: smithay state emits on output scale changes made
  through its API — wire `set_output_scale` (lua_state/udev) to also
  call the state's update path if smithay requires it (verify in
  smithay docs during GREEN).

## 12. Steps

1. RED: `fractional_and_cursor_globals_are_advertised` (registry
   probe, session-lock pattern) → verify:
   `cargo test --bin eswm fractional_and_cursor_globals_are_advertised`
2. GREEN: states + handlers + delegates → verify: t1 + clippy
3. RED: `cursor_shape_maps_to_theme_names` (every variant) → verify:
   `cargo test --bin eswm cursor_shape_maps_to_theme_names`
4. GREEN: name map + cursor-path integration + scale-change wiring →
   verify: t3 + clippy
5. OPERATOR UAT per §18 → verify: `verify-script: … §18`
6. Full preflight → verify:
   `cargo clippy --all-targets && cargo test && cargo build`

## 13. Test plan

- Fixture: both globals advertised.
- Pure: shape-name totality (match exhaustiveness enforced by compiler).
- Operator: real clients (GTK4 at 1.25 scale; browser link hover).

## 14. Risk

P2: additive globals; cursor override is display-only and scoped to
pointer focus. Worst case is a wrong cursor icon, caught by UAT.

## 15. Security

None new. Cursor names are enum-closed (no client-supplied strings
reach the filesystem beyond the fixed theme lookup).

## 16. Operational impact

None when clients don't bind the globals.

## 17. Acceptance Criteria

```gherkin
Feature: Display and pointer basics
  Scenario: Fractional clients learn the preferred scale
    Given output scale 1.25
    When a GTK4 client binds fractional-scale
    Then it receives preferred_scale 125

  Scenario: Requested shapes display
    Given a client requesting the text cursor shape
    When its surface holds pointer focus
    Then the I-beam theme cursor is shown
```

## 18. Verification script (local, no CI)

Local: RED/GREEN verifies; preflight; spec-lint. Operator (live DRM),
rows PENDING_OPERATOR:

| # | Check | Result |
|---|---|---|
| 1 | `wayland-info` lists wp_fractional_scale_manager_v1 and wp_cursor_shape_manager_v1 | PENDING_OPERATOR |
| 2 | At output scale 1.25 a GTK4 client renders sharp (no blurry fallback) | PENDING_OPERATOR |
| 3 | Pointer shapes change over links/edges/text in a requesting client (e.g. browser/devtools) | PENDING_OPERATOR |

Code-complete 2026-12-06 on branch `e19-protocol-parity`, operator §18
pending: RED/GREEN pairs `3a94196`/`d1ab9c6` (globals + preferred-scale
wiring), `67db2fc`/`2c00d1d` (theme-name map for all 36 shapes, eager
theme loading, client-shape preservation in the hover updater).
Preflight green: clippy `--all-targets` (baseline warnings only), 444
inline tests, build. Task t5 stays failing until the operator records
the §18 rows above.

## 19. Definition of done

- [ ] Both globals advertised; preferred-scale follows set_output_scale.
- [ ] Shape map total + tested; cursor path honors requests.
- [ ] §18 operator rows recorded PASS_OPERATOR or explicit N/A.
- [ ] Preflight and spec-lint green.

## 20. References

- `specs/product/SCOPE_LATEST.yaml`
- smithay 0.7 `src/wayland/fractional_scale/mod.rs`, `src/wayland/cursor_shape.rs`
- `specs/epics/e19-protocol-parity/e19s01-tasks.yaml`
