# BUG-2026-12-06-QUICKSHELL-LAYER-SHADOW

title: Quickshell layer surfaces get a huge rect shadow covering half the screen
status: fixed
severity: medium
risk: low
scope: layer rendering / shadows (e16)
reported_by: operator
date: "2026-12-06"
fixed_in: local-branch e17-wlr-foreign-toplevel

## 1. Reproduce

Live DRM session with the operator's Quickshell (Tacit) running, e16
layer shadows enabled (the default):

1. Quickshell maps its shell surfaces.
2. A large dark rectangular shadow appears behind/around the Quickshell
   chrome, covering roughly half the screen and showing through the
   transparent parts of the surfaces.

Operator report 2026-12-06: "the quickshell layer has too much shadow,
its covering half of the screen".

## 2. Isolate

`~/.local/state/eswm/eswm.log` layer-map lines for the running session:

- `ns="quickshell"` (bare, several surfaces)
- `ns="quickshell:notification-toasts"`, `ns="quickshell:volume-trigger"`,
  `ns="quickshell:tray-menu"`, `ns="quickshell:settings"`,
  `ns="quickshell:settings-card"`

None of these is on e16's default skip list
(`quickshell:island`, `quickshell:islandAway`, `quickshell:overview`,
`quickshell:reloadPopup`), and matching is exact-string — so every one
of these surfaces receives a rect shadow quad. These surfaces are
transparent chrome whose visible shape is a pill/card, not their rect:
the shadow quad’s interior (under the transparent area) is visible as a
big dark rectangle. That is exactly the failure the skip list was
created to prevent; the list just named the wrong/fossil namespaces.

## 3. Root cause

Two compounding choices in e16:

1. Exact-string namespace matching, so a skip entry covers one literal
   name only.
2. A default list naming specific Quickshell surface variants that the
   current Quickshell deployment does not use (bare `quickshell` and
   `quickshell:*` family names instead).

Any transparent layer surface not covered by the list shows the same
artifact to a lesser degree (e.g. notification toasts).

## 4. Fix plan

- Namespace matching becomes family-aware: an entry `E` skips namespace
  `E` itself and every `E:...` descendant (`quickshell` skips the whole
  Quickshell family, variants included). Entries still cannot match
  across the colon boundary (`quickshellian` is not `quickshell`).
- The default skip list becomes the single family entry `quickshell`.
- Operators can still replace the list wholesale from `es.config`
  (including `{}` to shadow everything again).
- Docs (README, config.example.lua) updated to the family semantics.

## 5. Verify

- `cargo test --bin eswm layer_shadow_skipped_matches_exact_list` —
  family matching truth table incl. near-miss names.
- `cargo test --bin eswm config_layer_shadow_skip_validates_and_applies`
  — new default list.
- Full preflight green (clippy baseline warnings only, all tests, build).
- Live DRM UAT PASS_OPERATOR 2026-12-06: operator confirmed the dark
  rectangle behind Quickshell surfaces is gone on the fixed build.
