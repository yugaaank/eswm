# BUG-2026-12-06-FROST-FOCUSED-GHOST

title: Frosted inactive windows show a smeared ghost of the active window (its shadow looks enlarged)
status: fixed
severity: medium
risk: low
scope: backdrop blur / layer shadows interaction (e18s02)
reported_by: operator
date: "2026-12-06"
fixed_in: local-branch e18-transparency-glass

## 1. Reproduce

Live DRM session, branch build with `backdrop_blur = 24.0` and
`window_opacity_inactive = 0.85`:

1. Focus a window so another (dimmed, frost-eligible) window overlaps
   or sits behind it.
2. Around the active window’s edges, inside the frosted window, the
   active window’s content/shadow appears smeared outward — its shadow
   looks bigger and more blurred than with blur off.

Operator report 2026-12-06: "it looks like the shadow of active window
was getting big and blurred". Log check the same session: frame stats
healthy (max ~3 ms steady), no backdrop/shader warnings — visual
defect only.

## 2. Isolate

The shared backdrop snapshot excludes *eligible* (frosted) windows
but includes every other placed window — including the focused one.
Z-order in `placed` is focused-first (topmost), so the focused
window is **above** every inactive frosted window: it can never be
part of their backdrop. Including it means each frost composite
samples a blurred copy of the focused window; where the focused
window’s opaque surface doesn’t cover the composite (its edges,
inside the blur radius), the smear leaks out as a grown, softened
halo — perceived as the active window’s shadow enlarging.

## 3. Root cause

Snapshot source selection was "not eligible" instead of "below this
window in z-order". A shared snapshot cannot be per-window correct
for windows stacked between eligible ones, but the focused window
(the common overlap case) must never be a backdrop source.

## 4. Fix plan

- New pure helper `backdrop_source_window(focused, eligible)`:
  a window contributes to the shared snapshot iff it is neither
  frost-eligible nor focused.
- Apply in both snapshot-key building and below-tree collection in
  `udev.rs` (focused window excluded from `BackdropKey` too, so
  focus changes still refresh via eligibility changes).
- Remaining known leak (accepted for the shared-snapshot design):
  an opaque *inactive* window stacked above a frosted one still
  appears in its frost, smeared at edges only.

## 5. Verify

- `cargo test --bin eswm backdrop_source_window_excludes_focused`
  — focused/eligible exclusions, plain inactive included.
- Full preflight green (clippy baseline warnings only, all tests, build).
- Live DRM UAT PASS_OPERATOR 2026-12-06: operator confirmed no smeared
  halo around the active window on the fixed build (after relaunching
  the branch binary; an intervening SDDM session on the stale Dec 3
  `/usr/bin/eswm` showed no transparency at all, diagnosed from the
  log + binary timestamps).
