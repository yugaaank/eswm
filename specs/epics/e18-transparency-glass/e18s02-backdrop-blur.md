# e18s02 — Backdrop blur for translucent windows (spike-gated)

**id:** e18s02
**title:** Backdrop blur for translucent windows (spike-gated)
**type:** feat
**risk:** P1
**context:** domain
**maturity:** 3 (Countable)
**bcps:** 8
**delta:** ADDED
**status:** completed

## 1. Summary

Real frosted glass: snapshot the frame beneath a translucent window,
blur it with rune's dual-filter pyramid technique, composite it back
clipped to the window's rounded rect — damage-gated, capped, and
free when disabled.

## 2. Problem

Inactive dimming (e18s01) shows sharp content through translucent
windows — an x-ray look, not glass. The backdrop itself is the thing
a glass surface must transform, and smithay 0.7's pixel elements
cannot sample textures (uniforms only), so this needs a proven
snapshot path before any production code.

## 3. Goal

- Spike first: prove/disprove the smithay snapshot+composite path with
  screenshot evidence and a cost measurement.
- If go: production blur behind eligible windows — inactive-dimmed
  windows and `blur_app_ids` matches — at a configurable radius.
- Cost rules (from rune): one downscaled snapshot per frame max,
  pyramid blur at reduced res, skip undamaged regions, zero work
  when no eligible window is visible.

## 4. Users

- Operators: frosted inactive windows; frosted transparent terminals.
- Shells (ambxst/quickshell) continue drawing their own materials;
  their layers are out of scope here.

## 5. Scope

- Spike per `specs/archive/spikes/` convention (notes + evidence).
- `backdrop_blur` radius + `blur_app_ids` config (Lua), dsp setters.
- Pure gating/downscale helpers; frame-path snapshot + composite
  elements in `udev.rs` windows band.

## 6. Out of scope

- Refraction/dispersion optics; blur-request protocols (kde-blur);
  active-window opacity defaults; layer-surface blur.

## 7. Dependencies

- e18s01 (inactive opacity + config patterns + `config_string_list`).
- smithay renderer texture path (`blit`/`copy_texture` verified to
  exist in 0.7) — feasibility is the spike's question, not assumed.
- rune reference: `crates/rune-light` pyramid + ARCHITECTURE.md
  backdrop_blur notes (technique only; no code copied — different
  GPU API entirely: wgpu vs smithay/GLES).

## 8. Zoom-out

- **`udev.rs` frame assembly** — purpose: order bands/elements per
  frame. Callers: DRM renderer. Contracts: band z-order preserved;
  blur composite sits directly under its window; snapshot cost only
  when an eligible window is visible and its backdrop region damaged.
- **Config (`lua_state`/`wm`)** — owns radius + app list; defaults
  off (radius 0, empty list).

## 9. Requirements

#### ADDED: Frosted backdrop for eligible windows
A window is blur-eligible when radius > 0 and (it renders translucent
for its focus state — active or inactive opacity < 1.0 — or its
app_id is in `blur_app_ids`). Eligible
windows get the blurred snapshot composited under their surface,
clipped to their (rounded) rect.

#### ADDED: Bounded cost
At most one backdrop snapshot per frame, at downscaled resolution;
regions untouched by damage re-blur nothing; with no eligible window
visible the frame path is identical to today.

#### ADDED: Spike gate
No production blur code lands before the spike records go/no-go with
evidence in `specs/archive/spikes/SPIKE-backdrop-blur.md`.

## 10. Reason for depth

The snapshot→pyramid→composite pipeline is a distinct subsystem with
its own failure modes (stale snapshots, z-order slips, cost blowups);
a dedicated module with pure gating helpers keeps the frame loop a
thin caller and the cost rules testable.

## 11. Design

Spike verdict (specs/archive/spikes/SPIKE-backdrop-blur.md): the
per-window snapshot prototype works mechanically but is a cost
no-go (59.5 ms max frames vs 2.4 ms baseline; fence waits +
per-frame texture allocs + O(n²) re-renders). Production design is
the shared-snapshot redesign:

- `src/backdrop.rs`: snapshot texture management — ONE downscaled
  (1/4) texture per output, allocated once and reused, refreshed
  only when damage intersects an eligible window's rect; no fence
  wait (same-context ordering); `BlurElement` composite (from the
  spike) sampling its window's subrect of the shared texture.
- Gating (pure): `window_backdrop_blur_gates_on_config(...)`,
  downscale dimension fn, damage-rect intersection fn.
- Frame path: when any eligible window exists, render the
  below-stack surfaces (windows + below layers, excluding eligible
  windows themselves) into the shared snapshot if damaged; insert
  per-window composites under their surfaces in the windows band.

## 12. Steps

1. SPIKE (t1): snapshot+composite proof with screenshot + cost note
   → verify: spike file exists with go/no-go decision
2. RED (t2): pure gating/downscale/config tests → verify:
   `cargo test --bin eswm window_backdrop_blur_gates_on_config`
3. GREEN (t3): production blur along the proven path → verify:
   t2 + clippy
4. RED/GREEN (t4): damage-skip gating tests + wiring → verify:
   `cargo test --bin eswm blur_rects_skip_undamaged_regions`
5. Docs (t5) → verify: `grep -q backdrop_blur README.md`
6. OPERATOR UAT (t6) per §18 → verify: `verify-script: … §18`
7. Full preflight (t7) → verify:
   `cargo clippy --all-targets && cargo test && cargo build`

## 13. Test plan

- Pure: gating truth table, downscale caps, damage intersection,
  config validation (radius range, app list reuse of
  `config_string_list`).
- Visual/perf: spike screenshots; operator UAT incl. drag/resize
  feel and animation smoothness with blur on.

## 14. Risk

P1: frame-path surgery. The spike gate exists precisely so this
story can stop at "no-go + paper trail" if smithay's texture path
fights back; fallback tap-based blur is pre-named in the scope.

## 15. Security

None new: all inputs are operator config; snapshots never leave the
GPU process. No new client-facing surface.

## 16. Operational impact

Off by default (radius 0). When on, cost is bounded per frame by
construction and only paid on redraws (existing redraw gating).

## 17. Acceptance Criteria

```gherkin
Feature: Backdrop blur
  Scenario: Frosted inactive window
    Given inactive opacity 0.85 and backdrop_blur > 0
    When a window loses focus
    Then windows behind it appear blurred instead of sharp

  Scenario: Listed app blurs while active
    Given blur_app_ids contains the app
    Then its backdrop is blurred even when focused

  Scenario: Off means off
    Given backdrop_blur = 0
    Then rendering is identical to e18s01 (sharp transparency)
```

## 18. Verification script (local, no CI)

Local (agent): spike evidence; RED/GREEN verifies; preflight;
spec-lint. Operator (live DRM, VT only), rows PENDING_OPERATOR:

| # | Check | Result |
|---|---|---|
| 1 | Inactive window at 0.85 shows frosted backdrop (no sharp edges of windows behind) | PASS_OPERATOR |
| 2 | App in blur_app_ids blurs even while focused; removing it restores sharp transparency | PASS_OPERATOR |
| 3 | backdrop_blur = 0 restores e18s01 behavior exactly | PASS_OPERATOR |
| 4 | Dragging/resizing/animating with blur on stays smooth; no stale-edge artifacts after moves | PASS_OPERATOR |

Closed 2026-12-06 on branch `e18-transparency-glass`: spike `a14e48e` +
verdict `2957bfa` (per-window snapshots NO-GO at 59 ms frames;
shared-snapshot redesign), RED `68272af`, production `8fa8a2c`
(shared reused texture, BackdropKey-gated refresh, no fence waits),
cache-key tests + docs `73f0310`, follow-ups `008e31a`/`39601bf`
(translucent active windows frost too) and the focused-ghost bugfix
`0079328`/`75a0acc`. Preflight green: clippy `--all-targets` (baseline
warnings only), 442 inline tests, build. The operator ran the live
DRM session on the branch binary (active 0.85 / inactive 0.7, blur
24 px) and confirmed all four §18 rows (PASS_OPERATOR above) plus the
ghost fix; log check showed steady ~1.0 ms avg frames, max ~3 ms, no
backdrop warnings. The agent records the operator's report and claims
no visual pass of its own.

## 19. Definition of done

- [x] Spike go/no-go recorded with evidence before production code.
- [x] Gating/downscale/damage helpers tested; config validated.
- [x] Blur composite under eligible windows only; zero cost when off.
- [x] §18 operator rows recorded PASS_OPERATOR or explicit N/A.
- [x] Preflight and spec-lint green.

## 20. References

- `specs/product/SCOPE_LATEST.yaml`, `specs/IMPACT_LATEST.md`
- `~/Projects/uilib/rune/ARCHITECTURE.md` (backdrop_blur pyramid notes)
- `~/Projects/uilib/rune/crates/rune-light/src/glass.rs` (pyramid discipline)
- `specs/archive/spikes/SPIKE-backdrop-blur.md` (created by t1)
- `specs/epics/e18-transparency-glass/e18s02-tasks.yaml`
