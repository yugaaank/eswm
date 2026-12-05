# e16s01 — Layer-surface rect shadows with namespace skip list

**id:** e16s01
**title:** Layer-surface rect shadows with namespace skip list
**type:** feat
**risk:** P2
**context:** domain
**maturity:** 3 (Countable)
**bcps:** 5
**delta:** MODIFIED
**status:** completed

## 1. Summary

Give mapped layer-shell surfaces the same faint rectangular shadow
windows already get, drawn behind the surface from the existing shadow
renderer — unless the surface's namespace is on the skip list, or the
surface covers the whole output.

## 2. Problem

Layer chrome (bars, panels) renders flat against the workspace while
windows float with depth. A rect shadow is the cheap, correct depth cue
for rect chrome; but Quickshell's pill surfaces are transparent
full-rect surfaces whose visible shape is not the rectangle, so a naive
"shadow every layer" would draw a wrong square halo around them. Those
surfaces already draw their own shadows via Quickshell MultiEffect.

## 3. Goal

- One shadow quad behind each shadowed layer surface, reusing the
  global shadow settings (`shadow_enabled`, `shadow_blur`,
  shadow offset, shadow colour) with square corners.
- A namespace skip list, defaulting to `quickshell:island`,
  `quickshell:islandAway`, `quickshell:overview`,
  `quickshell:reloadPopup`, replaceable from `es.config`.
- No shadow for layers covering the whole output (wallpaper class).

## 4. Users

- Operators running rect layer chrome (waybar-style bars, panels) who
  want one consistent depth language across windows and layers.
- Quickshell/Tacit operators, whose pill surfaces must stay untouched.

## 5. Scope

- Pure decision helpers in `src/shadow.rs`: exact skip match,
  output-cover test, and one combined `layer_shadow_geometry` gate.
- `DecorationConfig.layer_shadow_skip_namespaces` with the default list.
- `es.config` key `layer_shadow_skip_namespaces`, validated atomically
  like every other config key.
- Render wiring in the `src/udev.rs` layer loop.
- README documentation of the key and its defaults.

## 6. Out of scope

- Alpha-aware blur shadows from surface content (rejected Option 2).
- Popups, cursors, lock surfaces, dock elements.
- Per-namespace radius/blur/colour for layer shadows.
- Quickshell/Tacit application changes; new crates, shaders, protocols.
- An `es.dsp.set_*` setter for the list: the list is a config-file
  value replaced wholesale on reload, so a setter adds surface without
  a use case. Revisit only if the operator asks.

## 7. Dependencies

- smithay 0.7 `desktop::LayerSurface::namespace()` (verified:
  `smithay-0.7.0/src/desktop/wayland/layer.rs:569`,
  `pub fn namespace(&self) -> &str`) — no new plumbing to learn the
  namespace at render time.
- Existing `shadow_geometry` / `shadow_element` builders and the inline
  test convention; no new crate.
- Existing `es.config` parse-then-apply architecture in `lua_state.rs`
  (parse into `ConfigValues`, apply atomically) — the new key follows
  the `shadow_*` pattern at lines 379–392 / 489–493.

## 8. Zoom-out

- **`src/udev.rs` layer loop** — purpose: build render elements for
  layer surfaces into the above/below bands each frame. Callers: the
  DRM frame renderer only. Contracts: band z-order preserved
  (top-first lists), layer geometry from `LayerMap` plus output origin,
  no input/focus/IPC effect.
- **`src/shadow.rs`** — purpose: window shadow geometry and shader
  element construction. Callers: `udev.rs` (2 window sites today).
  Contracts: `shadow_geometry` returns `None` for zero blur/empty
  frames and caps blur at `MAX_BLUR`; unchanged by this story.
- **`DecorationConfig` (`src/wm.rs`)** — purpose: shared Lua/WM
  decoration values. Contracts: `standard()` is the single struct
  literal; new field defaults there.
- **`lua_state.rs` config** — purpose: validate `es.config` and apply
  atomically. Contract: bad values error by key name and apply nothing.

## 9. Requirements

#### MODIFIED: Layer surfaces render with a rect shadow behind them
**Before:** Mapped layer-shell surfaces render bare; only toplevel
windows get shadows.
**After:** Each mapped layer surface gets one rect shadow quad behind
it (inside its own layer band), gated by `shadow_enabled`, the
namespace skip list and the output-cover rule below. Window shadows,
band order and layer input behaviour are unchanged.

#### ADDED: Namespace skip list with Lua replacement
Surfaces whose exact namespace is in
`DecorationConfig.layer_shadow_skip_namespaces` get no shadow. Default:
`quickshell:island`, `quickshell:islandAway`, `quickshell:overview`,
`quickshell:reloadPopup`. `es.config { layer_shadow_skip_namespaces =
{ ... } }` replaces the list when present (empty list skips nothing);
when absent the current list is kept, matching every other config key.
Matching is exact-string, never prefix/glob. Entries are trimmed;
non-string or blank entries are a config error naming the key, and a
failed config applies nothing.

#### ADDED: Output-covering layers get no shadow
A layer frame that encloses the entire output rect gets no shadow
quad — the halo would lie entirely offscreen.

## 10. Reason for depth

One pure helper, `layer_shadow_geometry`, collapses four gates
(enabled, skipped, covering, blur-backed geometry) into a single
testable decision. Without it, the gating would live as branches
inside the udev render loop, where no GPU-less test can reach them —
exactly the failure mode the pure-policy pattern in `udev.rs`
(`render_band_order`, `titlebar_close_action`) already avoids.

## 11. Design

`src/shadow.rs` gains:

- `layer_shadow_skipped(namespace: &str, skip: &[String]) -> bool` —
  exact match against the list.
- `layer_covers_output(frame: Rect, output: Rect) -> bool` — true when
  `frame` encloses `output` on all four sides (saturating math).
- `layer_shadow_geometry(frame, output, namespace, skip, enabled, blur,
  offset) -> Option<ShadowGeometry>` — `None` when disabled, skipped
  or covering; else `shadow_geometry(frame, Corners::default(), blur,
  offset)` (radius 0: bars are rectangles).

`src/wm.rs`: `pub const DEFAULT_LAYER_SHADOW_SKIP_NAMESPACES: [&str; 4]`
and field `pub layer_shadow_skip_namespaces: Vec<String>` in
`DecorationConfig`, defaulted in `standard()` from the const.

`src/lua_state.rs`: `CONFIG_KEYS` entry, `ConfigValues` field
`Option<Vec<String>>`, a `config_string_list` parser beside
`config_color` (table of strings; trims entries; blank or non-string
entries error via the key name), parsed beside the `shadow_*` keys and
applied in `apply_config_values` (present replaces, absent keeps).

`src/udev.rs` layer loop: snapshot shadow settings plus a clone of the
skip list before the loop (the existing `dec` snapshot moves above the
loop). Per layer, build the global frame `Rect` from `global_loc` and
`geom.size`, the output `Rect` from `output.current_location()` and
the mode size converted to logical at the output scale (no mode ⇒
zero-size output rect at the origin, which nothing covers). Then —
because element lists are top-first and index 0 draws last/on top —
push the shadow `Pixel` element **after** extending the target band
with the surface tree, so it is drawn underneath its surface, exactly
like the window shadow path. Alpha multiplier 1.0.

## 12. Steps

1. RED: inline tests in `src/shadow.rs` —
   `layer_shadow_skipped_matches_exact_list` (default-style list, custom
   list, empty list, near-miss names) and
   `layer_covers_output_detects_fullscreen_layer` (enclosing, edge bar,
   partial overlap) → verify:
   `cargo test --bin eswm layer_shadow_skipped_matches_exact_list`
2. GREEN: add the two helpers to `src/shadow.rs`, the const, field and
   `standard()` default in `src/wm.rs` → verify:
   `cargo test --bin eswm layer_shadow_skipped_matches_exact_list && cargo clippy --all-targets`
3. RED: lua_state test `config_layer_shadow_skip_validates_and_applies`
   — valid list and empty list apply; non-table, non-string and blank
   entries error mentioning `layer_shadow_skip_namespaces` and leave the
   current list intact → verify:
   `cargo test --bin eswm config_layer_shadow_skip_validates_and_applies`
4. GREEN: wire the config key (keys list, values field, parser, parse
   site, apply line) → verify:
   `cargo test --bin eswm config_layer_shadow_skip_validates_and_applies && cargo clippy --all-targets`
5. RED: shadow.rs tests `layer_shadow_geometry_gates_on_skip_cover_and_enable`
   — bar frame yields radius `[0,0,0,0]`; disabled, skipped, covering
   and zero-blur yield `None`; custom/empty lists decide → verify:
   `cargo test --bin eswm layer_shadow_geometry_gates_on_skip_cover_and_enable`
6. GREEN: add `layer_shadow_geometry`; wire the udev layer loop
   (snapshot above loop, frame/output rects, push after surface tree
   in the same band) → verify:
   `cargo test --bin eswm layer_shadow_geometry_gates_on_skip_cover_and_enable && cargo clippy --all-targets`
7. Document the key and defaults in `README.md` beside the existing
   shadow settings → verify:
   `grep -q layer_shadow_skip_namespaces README.md`
8. OPERATOR UAT on the live DRM session per §18 → verify:
   `verify-script: specs/epics/e16-layer-shadows/e16s01-layer-shadows.md §18`
9. Full preflight on the branch → verify:
   `cargo clippy --all-targets && cargo test && cargo build`

## 13. Test plan

- Unit: skip-match truth table, cover detection, combined geometry
  gates, config validation/atomicity (inline, per CONVENTIONS.md).
- No wire/client test: no protocol surface changes; namespace arrives
  via the existing layer-shell handler.
- Visual proof is operator-only (§18); the agent never runs the DRM
  backend inside this session.

## 14. Risk

P2: display-only, additive change. The named hazard is element
ordering in the top-first band lists (a shadow pushed before its
surface would paint over it); §11 pins the order by mirroring the
window path, and §18 rows 1–3 catch a reversal visually.

## 15. Security

None. No new IPC, socket, auth or parsing-of-untrusted-input surface:
the skip list is operator config validated like neighbouring keys, and
namespace strings come from the existing layer-shell protocol path.
No new security findings are expected in affected paths.

## 16. Operational impact

No behaviour change for operators who do not run layer chrome beyond
the new shadows; `shadow_enabled = false` restores today's rendering
exactly. Live checks remain VT-only per repo rules.

## 17. Acceptance Criteria

```gherkin
Feature: Layer-surface rect shadows
  Scenario: A bar-style layer gets a shadow
    Given shadows enabled and a layer namespace not on the skip list
    When the layer frame does not cover the whole output
    Then a radius-0 shadow geometry is produced behind the surface

  Scenario: A skipped namespace gets none
    Given namespace quickshell:island on the default skip list
    Then no shadow geometry is produced

  Scenario: A covering layer gets none
    Given a layer frame equal to the output rect
    Then no shadow geometry is produced

  Scenario: The operator replaces the skip list
    Given es.config sets layer_shadow_skip_namespaces = {}
    Then every namespace, including quickshell:island, is shadowed
    And an invalid list (non-string entry) fails the config load
      and changes nothing
```

## 18. Verification script (local, no CI)

Local (agent):

1. Run each RED verify before its GREEN step; confirm failure is the
   named missing behavior/test.
2. Run each GREEN verify command after implementing.
3. Run full preflight: clippy, all inline tests and build.
4. Run `python3 scripts/spec-lint.py`.
5. Flip task statuses only after their verify exits 0.

Operator (live DRM session, VT only — all rows confirmed by the
operator 2026-12-06):

| # | Check | Result |
|---|---|---|
| 1 | A bar-style rect layer (e.g. waybar) shows a faint shadow along its inner edge, matching window shadow style | PASS_OPERATOR |
| 2 | `quickshell:island`-family pill surfaces show no square rect shadow | PASS_OPERATOR |
| 3 | A wallpaper layer covering the output shows no shadow and no artifact band | PASS_OPERATOR |
| 4 | `shadow_enabled = false` removes layer shadows (and window shadows as before) | PASS_OPERATOR |
| 5 | Setting `layer_shadow_skip_namespaces = {}` in config.lua and reloading gives even `quickshell:island` a rect shadow; restoring defaults removes it | PASS_OPERATOR |
| 6 | A malformed list (e.g. `{ 1 }`) fails reload loudly and the previous config keeps running | PASS_OPERATOR |

Closed 2026-12-06 on branch `e16-layer-shadows`: RED/GREEN pairs
`4be8f75`/`983865d` (decisions + defaults), `6e311c1`/`d7efe36`
(config key), `32df229`/`29796d7` (geometry gates + render wiring),
docs `e293fd7`. Preflight green: clippy `--all-targets` (baseline
warnings only), 428 inline tests, build. The operator ran the live
DRM session and confirmed all six §18 rows (PASS_OPERATOR above); the
agent records the operator's report and claims no visual pass of its
own. Merge/push await separate operator authorisation.

## 19. Definition of done

- [x] `layer_shadow_geometry` and its gate helpers exist with passing
      inline tests.
- [x] `DecorationConfig` carries the skip list with the documented
      defaults; `es.config` replacement validated and atomic.
- [x] Layer loop pushes at most one shadow per surface, behind it, in
      the correct band.
- [x] README documents the key; §18 operator rows recorded PASS_OPERATOR
      (or explicit operator N/A/risk acceptance, never silent).
- [x] Preflight and spec-lint green; no task marked passing without
      its verify exiting 0.

## 20. References

- `specs/product/SCOPE_LATEST.yaml` — scope (promoted 2026-12-06)
- `specs/product/SCOPE-e16-layer-shadows-2026-12-05.yaml` — dated record
- `specs/IMPACT_LATEST.md` — blast radius and ordering constraint
- `specs/epics/e16-layer-shadows/epic.yaml`
- `specs/epics/e16-layer-shadows/e16s01-tasks.yaml`
- `CONVENTIONS.md` — inline tests, preflight, Lua-only config
- smithay 0.7.0 `desktop::LayerSurface::namespace()` — namespace source
