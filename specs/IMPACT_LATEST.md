# Impact — e16 layer-surface rect shadows

## Target

Add an optional compositor-side rect shadow behind mapped layer-shell
surfaces in the DRM render loop (`src/udev.rs` layer band construction,
around `layer_elements_above` / `layer_elements_below`), reusing
`src/shadow.rs` geometry/element builders. Supporting changes:
a skip-list field on `DecorationConfig` (`src/wm.rs`) and a validated
`es.config` key (`src/lua_state.rs`).

## Dependents (5 files, additive)

- `src/udev.rs` — the only caller of the new code: layer loop reads the
  decision helpers and pushes one `Pixel` element per shadowed surface.
  Existing window shadow call sites (2) are untouched.
- `src/shadow.rs` — gains pure helpers (`layer_shadow_skipped`,
  `layer_covers_output`, `layer_shadow_geometry`); existing
  `shadow_geometry` / `shadow_element` unchanged.
- `src/wm.rs` — `DecorationConfig` gains one field; the sole struct
  literal is `DecorationConfig::standard()`, so the compiler finds any
  other construction site. ~26 existing references read unchanged fields.
- `src/lua_state.rs` — `ConfigValues` gains one `Option<Vec<String>>`,
  one `CONFIG_KEYS` entry, one parser call and one apply line, following
  the shadow_* pattern exactly (parse-all-then-apply = atomic).
- `src/main.rs` — owns the shared `Rc<RefCell<DecorationConfig>>`; no
  change needed, it just carries the new field.

Ordering constraint found during survey: render element lists are
**top-first** (smithay draws index 0 last/on top — see
`render_band_order` doc in `src/udev.rs`). A layer shadow must therefore
be pushed *after* its surface tree (higher index = drawn earlier =
underneath), exactly like the window shadow path. The dated scope file
words this backwards; the story spec records the correct order.

## Affected Stories

- e16s01 (new): the only story; no completed story is modified.
- e15 window shadows: behavior unchanged (same builders, same settings).
- e06 layer-shell work (focus/mapping): untouched — render-only change.

## Test Coverage

- `src/shadow.rs` tests: 5 tests cover `shadow_geometry` (quad, offset,
  zero blur, cap) and uniforms — the reused core is covered.
- `src/lua_state.rs` tests: `config_shadow_validates_and_applies` covers
  the pattern the new key follows; reload atomicity tests cover failures.
- `src/udev.rs` tests: pure-policy pattern (`render_band_order`,
  `titlebar_close_action`) is the precedent for the new decision helpers.
- Gap: no test can exercise the GPU element push ordering without a GL
  context. Mitigation: all gating (enabled / skip / covering / blur)
  collapses into one pure helper with RED-first tests; the push site is
  a 3-line mirror of the proven window path; visual proof is the
  operator live-DRM checklist (e16s01t8).

## Risk: Medium

Additive field + gated push in one loop, core builders unchanged and
tested; the one real hazard (top-first ordering) is identified and
mirrors an existing proven path, with operator UAT as the visual gate.

## Recommended action

Proceed: single story e16s01, RED-first pure helpers and config tests,
then the udev wiring, then operator DRM UAT before merge.
