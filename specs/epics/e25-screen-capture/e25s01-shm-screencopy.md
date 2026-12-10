# e25s01 — Screencopy manager + shm frames (grim screenshots)

**id:** e25s01
**title:** Screencopy manager + shm frames (grim screenshots)
**type:** feat
**risk:** P1
**context:** domain
**maturity:** 3 (Countable)
**bcps:** 5
**delta:** ADDED
**status:** completed

## 1. Summary

Advertise `zwlr_screencopy_manager_v1` (version 3) and implement
shm captures end to end: a client (grim) binds the manager, calls
`capture_output` / `capture_output_region`, receives `buffer`
(argb8888) + `buffer_done`, attaches an shm buffer and calls
`copy` / `copy_with_damage`; eswm renders the pending capture into
that buffer on the next output render and answers
`flags` + `damage` (full frame) + `ready(timestamp)`.

Research: `specs/tech-architecture/SCREEN-CAPTURE-HYPRLAND-RESEARCH.md`
(Hyprland flow mirrored; no code copied).

## 2. Problem

eswm has no capture protocol: grim screenshots don't work (binds are
commented out in the operator config) and tacit-shell live previews
stay off. Every capture client in the wlroots ecosystem speaks
wlr-screencopy first.

## 3. Goal

- `wayland-info` lists `zwlr_screencopy_manager_v1` v3.
- grim produces a correct full-output PNG and a correct region PNG
  (`grim -g "$(slurp)"`) on the live session.
- `overlay_cursor` honoured: cursor element drawn into the capture
  iff the client asked for it.
- Bad inputs (rotated output, out-of-bounds region, wrong-size or
  non-shm buffer, >4 pending captures per output) answer `failed`
  on the frame — never a panic, never a wedged render loop.

## 4. Requirements

#### ADDED: Screencopy manager global
Bindable `zwlr_screencopy_manager_v1` at version 3 (clients
negotiate down; event shapes per-resource version-gated: no
`buffer_done` below v3 is not required to differ — clients at v3
always get it in s01).

#### ADDED: Shm frame negotiation
Compositor picks argb8888, announces tight stride (width × 4) via
`buffer` + `buffer_done`. No `linux_dmabuf` event in s01 (dmabuf
negotiation lands in e25s02).

#### ADDED: Capture execution on next render
Pending captures are drawn during `render_surface` from the same
element list submitted to scanout: offscreen target at output size,
`ExportMem::copy_texture` readback (region-cropped for region
captures), row-copied into the client shm pool honouring mapping
flip. `ready` carries the capture instant; `copy_with_damage`
additionally sends one full-frame `damage` rect in s01.

#### ADDED: Failure and cleanup discipline
Rotated output, invalid region, buffer mismatch, pending-cap
overflow, unknown output → `failed`. Client/frame destruction
drops pending captures (inert after destroy, e17 pattern). No
unbounded fence waits anywhere (Dec-08 game-freeze lesson).

## 5. Zoom-out (modules touched)

- **`src/udev.rs` render loop** — purpose: assemble frame elements
  and submit to scanout. Callers: main loop dispatch. Contracts:
  one flip in flight per output; render cost stays ~1 ms (capture
  adds a second draw only while captures are pending); never block
  on GPU fences.
- **`src/main.rs` State** — purpose: protocol globals + handler
  impls. Callers: udev init, dispatch. Contracts: handlers never
  panic across the wayland boundary (Dec-10 teardown guards).
- **New `src/screen_capture.rs`** — purpose: protocol state machine
  (manager, frames, pending queue, negotiation math). Callers:
  main.rs delegates, udev render hook. Contract: pure negotiation
  helpers unit-tested without a GPU.

Blast radius: **High** (State + render hot path), mitigated by
additive-only protocol surface and capture work gated on
`pending.is_empty()` fast-path.

## 6. Design

- Bindings: `wayland-protocols-wlr` 0.3.12 direct dep (already
  locked transitively [OK — smithay-org crate, server feature
  already unified through smithay]); types at
  `screencopy::v1::server::{zwlr_screencopy_manager_v1, zwlr_screencopy_frame_v1}`.
  Fallback if server generation disappoints: e17 vendored-XML route.
- Handler trait `ScreencopyHandler` (e17 pattern): global + frame
  Dispatch impls live in `screen_capture.rs`; `State` implements
  the trait, resolving `wl_output` resources via
  `smithay::output::Output::from_resource` → output name/mode/scale.
- Pending queue on `ScreencopyState`, completed by the udev render
  hook keyed by output name. Frame user-data carries the capture id.
- Capture draw: `Offscreen` texture (Abgr8888) at output physical
  size, `draw_render_elements` over filtered elements (blanket
  `RenderElement for &E` allows a filtered reference slice — cursor
  variant excluded unless overlay requested), clear colour matching
  scanout. Readback region = full output or region×scale.
- Buffer writes via `smithay::wayland::shm::with_buffer_contents_mut`;
  validate format/size/stride against the announcement first.

## 7. Steps

1. RED: `screen_capture` unit tests — negotiation geometry (full,
   region scale rounding, out-of-bounds → None, rotated → None),
   pending-cap decision, full-frame damage helper. → verify:
   `cargo test --bin eswm screen_capture`
2. GREEN: protocol handler, manager global, frame lifecycle,
   failure paths, State wiring + output resolver. → verify:
   `cargo test --bin eswm screen_capture && cargo clippy --all-targets`
3. GREEN: udev render hook — pending captures drawn from scanout
   elements into offscreen, shm readback, flags/damage/ready. →
   verify: `cargo test && cargo clippy --all-targets && cargo build`
4. OPERATOR UAT per §18 (grim full/region/cursor).
5. Full preflight on the branch.

## 13. Test plan

- Pure: geometry negotiation truth table, cap decision, damage rect.
- Protocol behaviour beyond pure helpers is UAT-proven (grim is the
  fixture client); no GPU in unit tests (repo rule).

## 18. Verification script (local, no CI)

Local: RED/GREEN verifies; preflight; spec-lint. Operator (live DRM),
rows PASS_OPERATOR (operator-confirmed 2026-12-10; grim full/region right-way-up after the row-flip fix):

| # | Check | Result |
|---|---|---|
| 1 | `wayland-info` lists `zwlr_screencopy_manager_v1` v3 | PASS_OPERATOR |
| 2 | `grim shot.png` full-output screenshot matches the screen (content, colours not inverted/swapped) | PASS_OPERATOR |
| 3 | `grim -g "$(slurp)" shot.png` region crop is the selected area at the right place | PASS_OPERATOR |
| 4 | Screenshot taken while moving the mouse shows the cursor iff the client requested overlay (grim: no cursor — matches Hyprland behaviour) | PASS_OPERATOR |
| 5 | Compositor responsive during/after captures (no freeze; rapid screenshots in a row work) | PASS_OPERATOR |

## 19. Definition of done

- [x] grim full + region screenshots correct on live session.
- [x] §18 operator rows recorded PASS_OPERATOR or explicit N/A.
- [x] Preflight and spec-lint green.

## 20. References

- `specs/tech-architecture/SCREEN-CAPTURE-HYPRLAND-RESEARCH.md`
- Hyprland `src/protocols/Screencopy.cpp`, `src/managers/screenshare/` (technique reference)
- `src/foreign_toplevel.rs` (hand-rolled wlr protocol pattern)
- `src/udev.rs` snapshot offscreen draws; smithay `ExportMem`, `with_buffer_contents_mut`
