# BUG-2026-12-01T00-00-00-GTK-RENDERING

title: GTK apps render smaller than their frame and ignore corner rounding
status: fixed
severity: high
risk: medium
scope: rendering / wayland-surface
reported_by: operator
date: "2026-12-01"
fixed_in: local-branch e13-proper-de-phase1

## 1. Reproduce

GTK4/GTK3 clients (file picker, Helium, Nautilus, etc.) on a live DRM session:

1. Open a GTK app in a tiled frame larger than the app's preferred size (e.g. 1896x1078).
   Observed: the app renders at its natural buffer size (e.g. 1440x900) inside the
   larger frame, leaving blank space around it; or it renders at a smaller size than
   configured.
2. Observe corners: with `corner_radius` configured (> 0) and `border_size` set, GTK
   windows still show square client corners under the border ring; the surface itself
   is not rounded.
3. Log: `grep -aE 'fill_scale|re-sending size|buffer size|configured' ~/.local/state/eswm/eswm.log`
   shows no stretch being applied and no configure re-sent for an undersized buffer.

Reproduce: TTY session, `RUST_LOG=debug`, open a GTK app in a tiled frame larger than
its preferred size, grep eswm.log for `re-sending size` and `fill_scale`.

## 2. Isolate

The decision points span three files:

- `src/main.rs:1178` — `buffer_size()` via `with_renderer_surface_state`. Returns
  `None` when no buffer has been committed or surface state is not yet tracked.
  When `None`, `fill_scale` stays at its default `(1.0, 1.0)` (wm.rs:1842).
- `src/wm.rs:215` — `size_action(target, buffer, resends, since_last)`. Returns
  `SizeAction::None` when `buffer.0 == 0 || buffer.1 == 0` (line 221), so no
  configure is re-asserted for a pre-layout or zero-sized commit.
- `src/rounding.rs:80` — `client_corners()` returns `Corners::default()` when
  `radius == 0`, `radius <= border_size`, fullscreen, or popup. If `border_size`
  is thicker than the configured radius, rounding is silently disabled.
- `src/udev.rs:3649-3701` — render loop: `stretch = fill_scale` is applied to the
  surface tree, and `clip = target_rect`. Two issues:
  a) When `fill_scale == (1.0, 1.0)` and the buffer is smaller than the frame,
     the surface renders at natural size and is clipped, leaving blank space.
  b) **Unit mismatch:** `clip` is in logical pixels (`target_rect`), but `dst`
     from `ScaledElement::geometry()` is in physical pixels because
     `WaylandSurfaceRenderElement::geometry()` calls `view.dst.to_physical(output_scale)`.
     When `output_scale != 1.0`, `dst.size` is physical but `clip.size` is logical,
     so the intersection crops the stretched surface and GTK apps render smaller
     than their frame.

cosmic-comp comparison (`cosmic-comp/src/backend/render/wayland/clipped_surface.rs`,
`wayland/mod.rs`):

- Single `ClippedSurfaceRenderElement` shader does clipping + rounding in ONE pass,
  with `corner_radius` as a uniform. No separate `RoundedElement` wrapper.
- `geo_scale` is computed from element geometry → target geometry, so any size
  mismatch is handled by the shader matrix, not by a pre-computed stretch factor.
- `buf_scale` is computed from buffer size → view src.
- `input_to_geo` matrix maps input coordinates through all transforms.
- `will_clip()` checks whether the surface actually extends beyond the target before
  wrapping, avoiding unnecessary shader overhead.
- Rounding radii are per-corner (`[u8; 4]`) and passed to the same shader that
  clips, so clip/geometry mismatches cannot leave square corners unmasked.

eswm's pipeline splits concerns: `fill_scale` (wm.rs) decides whether to stretch,
`ScaledElement`/`ClippedElement` (clip.rs) stretch and clip, `RoundedElement`
(rounded_surface.rs) rounds in a second shader pass. The split creates gaps:

1. If `buffer_size()` is `None` at commit time, no stretch is ever computed and no
   configure is re-sent — a smaller-than-frame buffer stays smaller forever.
2. If `border_size >= radius`, `client_corners()` returns default — rounding is
   silently dropped even when the operator configured a radius.
3. `RoundedElement` wraps an already-clipped element; any discrepancy between the
   clip rect and the element geometry can leave square corners visible at the clip
   boundary.

## 3. Hypotheses

| # | Hypothesis | Falsification |
|---|-----------|---------------|
| 1 | `buffer_size()` returns `None` on GTK's first commit (small initial buffer), so `fill_scale` stays `(1,1)` and `size_action` returns `None`; no stretch, no re-configure. | Log shows no `re-sending size` for an undersized GTK buffer and `fill_scale` stays `1,1` |
| 2 | `border_size >= radius` makes `client_corners()` return `Corners::default()`, silently disabling rounding even when configured. | `client_corners(radius=12, border=2, ...)` returns nonzero; `client_corners(radius=2, border=12, ...)` returns default |
| 3 | `RoundedElement` + `ClippedSurface` as separate passes leaves square corners at the clip boundary because the clip rect and rounding geometry are computed independently. | A unit test renders a surface at clip edge with nonzero radii and checks corner coverage at the boundary |

H1 (chosen): The size negotiation path does not handle a `None`/missing buffer at first commit, so GTK's small initial buffer is accepted as final. This matches the "sometimes smaller" symptom — it depends on when the first buffer arrives relative to layout.

H2: Rounding is silently disabled when border exceeds radius. Matches "rounding not being followed".

H3: Separate clip and round passes can leave corner gaps. A secondary defect if H1/H2 are fixed and rounding still fails at edges.

## 4. Fix Plan

### Fix A — size negotiation handles missing/undersized buffers

1. In `main.rs` commit handler (line 1178): when `buffer_size()` returns `None`, treat
   the surface as not-yet-sized and request a configure (re-assert target size) so
   the client is asked to commit a fitting buffer.
2. `wm::size_action` should not return `None` solely because buffer is zero-sized;
   instead return `SizeAction::Resend` when a target exists but no buffer has
   arrived, bounded by the existing `MAX_SIZE_RESENDS` / `SIZE_RESEND_INTERVAL`
   budget.
3. Keep `fill_scale` neutral `(1,1)` only for exact match or genuinely invalid sizes;
   stretch on any mismatch including undersized buffers.

### Fix B — rounding nests inside the ring (reverted, then re-affirmed)

1. `client_corners()` keeps `radius - border_size`, i.e. the ring's inner-hole
   radius. A client arc at the full `radius` leaves a 1px background sliver
   between the surface and the border ring.

### Fix D — compare against the client's window geometry

1. `wm::client_size()` returns the `xdg` window geometry size when the client
   publishes one, else the buffer size.
2. The commit handler feeds `client_size` to both `size_action` and
   `fill_scale`, so CSD shadow margins are not mistaken for content.

## 5. Verify Steps

- `cargo test --bin eswm fill_scale` — pure stretch truth table (undersized,
  oversized, exact, invalid, zero).
- `cargo test --bin eswm size_action` — policy truth table including
  `buffer == None` / zero-sized buffer with a target present.
- `cargo test --bin eswm client_corners` — rounding nests inside the ring's
  inner hole for every radius/border/titlebar combination; square hole ⇒ square
  client; disabled for radius 0 / fullscreen / popup.
- `cargo test --bin eswm client_size` — window geometry wins over the
  shadow-padded buffer; falls back when no geometry is published.
- `cargo test --bin eswm clip_` — CSD clip regression stays green.
- `cargo clippy --all-targets && cargo test && cargo build`.
- Live DRM UAT (operator): GTK app in a frame larger and smaller than its preferred
  size; confirm it stretches to fill, clicks land correctly, no stale pixels, and
  corners are rounded per config.

## 6. Relation to Existing Bugs

- Extends `BUG-2026-11-24-SIZE-NEGOTIATION` (undersized-buffer resend) and
  `BUG-2026-11-21-DMABUF-IMPORT` (oversize buffer handling): neither covers the
  `buffer_size() == None` first-commit case where GTK commits a small buffer before
  honoring the configure.
- Distinct from `BUG-2026-11-24-TILED-STATE` (xdg tiled state bits) and
  `BUG-2026-11-24-CSD-MAXIMIZED` (CSD shadow inset): those affect winit/CSD
  clients, not GTK sizing/rounding.
- The cosmic-comp single-shader approach (clipped_surface.rs) is the reference
  design for Fix B; eswm's `RoundedElement` (rounded_surface.rs) is adapted from
  the same upstream but kept as a separate pass.

## Status

Fixed. Fix D is the actual root cause (CSD shadow counted as content); Fix A and
Fix B remain valid hardening for the missing-buffer and rounding paths.

**Fix A — size negotiation handles missing/undersized buffers** (DONE):
- `wm::size_action` (src/wm.rs): no longer returns `None` solely because the
  buffer is zero-sized. When a non-zero target exists but no buffer has
  arrived, returns `SizeAction::Resend` bounded by `MAX_SIZE_RESENDS` /
  `SIZE_RESEND_INTERVAL`. Zero-sized target still returns `None` (not laid out).
- `src/main.rs` commit handler: added `else if` branch — when `buffer_size()`
  is `None` but the window has a non-zero target rect, requests a configure
  (`note_size_resend` + `apply_layout`) so the client is asked to commit a
  sized surface.
- Tests: `size_action_ignores_unlaid_out_windows_but_resends_for_missing_buffer`,
  `size_action_stops_resending_missing_buffer_after_budget`,
  `size_action_defers_missing_buffer_resend_inside_burst`.

**Fix B — reverted.** Rounding the client at the configured `radius` was wrong:
`ring_plan` gives the border ring an inner hole of `radius - border_size`, so a
client arc at the full radius leaves a 1px background-coloured sliver at every
bottom corner (and, when `border_size >= radius`, a square hole under a rounded
client). `client_corners()` is back to `ring_plan(..).inner` so the surface arc
nests exactly inside the border's outer arc. New regression test
`client_corners_always_match_the_ring_inner_hole` sweeps radius/border/titlebar
combinations, and `client_corners_stay_square_when_the_hole_is_square` pins the
degenerate case. For a GTK app under server-side decoration (e.g. Nautilus)
with `corner_radius = 5`, `border_size = 1`, `titlebar_height = 20`, the client
now rounds its bottom corners at 4px, matching the ring hole.

**Fix C — superseded.** A speculative attempt to scale `clip`/location by the
output scale was reverted: `target_rect` already comes from the DRM mode size, so
it is physical, and the multiply double-scaled it. The real cause was Fix D.

**Fix D — compare against the client's window geometry, not its shadow-padded
buffer** (DONE, the actual root cause):
- `wm::client_size()` (src/wm.rs): returns the client's `xdg` window geometry
  size when published, else the buffer size.
- `src/main.rs` commit handler: `size_action` and `fill_scale` now use
  `client_size(buffer, geometry_size)`.
- Evidence: `~/.local/state/eswm/eswm.log` showed
  `client committed 1240x819 > configured 1190x769; re-sending size` on repeat.
  The 50px delta is GTK's 25px CSD shadow on each side, so the client was
  already exactly the configured size. Comparing the raw buffer against the
  frame made `fill_scale = 1190/1240 ≈ 0.96`: every GTK window rendered ~4%
  small with its corners ~24px inside the border, and the size-negotiation loop
  never settled (budget never reset, configures re-sent forever).
- Tests: `client_size_prefers_window_geometry_over_shadow_padded_buffer`,
  `client_size_falls_back_to_buffer_without_geometry`.

**Verify:** `cargo clippy --all-targets` clean, `cargo test` 374 passed / 0
failed, `cargo build` clean.

**H3 (two-pass clip/round mismatch):** Not addressed in this cycle. The
`RoundedElement` shader pass correctly applies the radii returned by
`client_corners`, so corner rounding is now driven by config. Folding rounding
into the clip shader (cosmic-comp `ClippedSurfaceRenderElement` model) is a
future optimization, not a correctness requirement.

Live DRM UAT pending operator: GTK app in frames larger and smaller than
preferred size; confirm stretch-to-fill, click accuracy, no stale pixels, rounded
corners per config.
