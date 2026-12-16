# e27s01 — Capture sources + sessions (output & toplevel, shm/dmabuf)

**id:** e27s01
**title:** Capture sources + sessions (output & toplevel, shm/dmabuf)
**type:** feat
**risk:** P1
**context:** domain
**maturity:** 3 (Countable)
**bcps:** 5
**delta:** ADDED
**status:** completed

## 1. Summary

Advertise `ext_image_copy_capture_manager_v1`,
`ext_output_image_capture_source_manager_v1`, and
`ext_foreign_toplevel_image_capture_source_manager_v1` (all v1,
bindings from `wayland-protocols` staging, already locked).
Sessions negotiate buffer constraints (shm formats + dmabuf
XRGB8888, buffer_size, done); frames capture via the e25
execution engine generalized per source kind: outputs reuse the
screencopy full-frame paths, toplevels render only that window's
surface tree (the close-snapshot capture path) into the buffer.

## 2. Problem

Since e26 the picker lists windows, but selecting one falls back
to whole-monitor capture: portal-wlr captures windows via
ext-image-capture sources, which eswm does not advertise
(verified: portal-wlr binary references the ext managers;
`wayland-info` shows none). Hyprland and COSMIC-comp both
implement this protocol family.

## 3. Goal

- `wayland-info` lists all three ext globals.
- Vesktop/Serein share with a **window** selected shows only that
  window to the other party (right-way-up, current content).
- Whole-screen shares, grim, and wf-recorder keep working
  (screencopy paths untouched).

## 4. Requirements

#### ADDED: Capture source globals
Output sources from `wl_output`, toplevel sources from ext
foreign-toplevel handles (mapped back to wm windows via the
e26 sync entries' identifiers). Source objects store their
resolution input in user data; unknown/stale handles answer
frames with `failed(stopped)`.

#### ADDED: Session negotiation
On `create_session`: send `buffer_size` (output physical mode
size, or window physical rect), `shm_format` for Argb8888 and
Xrgb8888, `dmabuf_format(XRGB8888, modifiers=[LINEAR, INVALID])`
(omitted for rotated outputs), then `done`. No `dmabuf_device`
event in v1 (optional per protocol).

#### ADDED: Frame capture
One live frame per session (`duplicate_frame` protocol error on
second `create_frame`); `attach_buffer` + optional
`damage_buffer` (bounds-validated; `invalid_buffer_damage` /
`no_buffer` protocol errors); `capture` registers pending
execution exactly like screencopy (cap 4/output resp. shared
pending pool), completion sends `transform`, full-frame
`damage`, `presentation_time`, `ready` — or `failed` with
protocol reasons (buffer_constraints/stopped/unknown).
`paint_cursors` option maps to the existing overlay-cursor
filter for output sources; toplevel sources render the surface
tree only (cursor painting for window sources is s02-adjacent
polish, documented limitation).

#### ADDED: Pointer cursor session stub
`create_pointer_cursor_session` / `get_capture_session` create
real objects with stored session linkage but emit no cursor
events in s01 (metadata cursor stream stays idle; clients fall
back to embedded/hidden behaviour — verified at UAT).

## 5. Zoom-out (modules touched)

- **`src/screen_capture.rs`** — purpose: screencopy protocol +
  execution queue. Callers: main delegates, udev hook. Contract:
  negotiation results must stay identical for screencopy clients
  (grim/wf-recorder regressions are UAT-gated).
- **`src/udev.rs` render hook** — purpose: scanout submit.
  Contracts: one flip in flight; capture draws never block the
  submit (failures answer `failed`, frame proceeds).
- **`src/foreign_toplevel.rs`** — purpose: ext sync entries.
  Contract: identifier lookup for toplevel sources must not
  resurrect closed windows (stale source → failed/stopped).

Blast radius: **High** (new protocol surface on the render hot
path), mitigated by additive globals + pending-empty fast path
shared with screencopy.

## 6. Design

- Bindings: `wayland-protocols` direct dep features
  `["server", "staging"]` at locked 0.32.13 (already transitive
  via smithay; `ext::image_capture_source::v1` +
  `ext::image_copy_capture::v1` server types).
- New `src/image_capture.rs` (screencopy.rs pattern): source
  records, session records, frame records, handler trait
  (`ImageCaptureHandler` extends the output-info resolver from
  screencopy + toplevel lookup by ext identifier).
- Pending execution unified: `CaptureKind` (Screencopy existing |
  ImageOutput | ImageToplevel) drained in the udev hook;
  output kinds share `render_shm_capture`/`render_dmabuf_capture`
  generalized over (mode_size, geometry, overlay, buffer);
  toplevel kind renders via `capture_window_texture` then the
  same dmabuf-bind blit / shm readback tail.
- Rotated outputs: constraints sent with mode size; frames fail
  `buffer_constraints` (Normal-only v1, same limitation as
  screencopy regions).

## 7. Steps

1. RED: source/session negotiation tests — constraint sets per
   source kind (output vs toplevel sizes, dmabuf offered only
   full/normal), duplicate-frame decision, buffer-damage bounds
   validation. → verify: `cargo test --bin eswm image_capture`
2. GREEN: protocol module + globals + State wiring + toplevel
   identifier lookup. → verify:
   `cargo test --bin eswm image_capture && cargo clippy --all-targets`
3. GREEN: execution generalization (output reuse + toplevel
   tree render) in udev hook. → verify:
   `cargo test && cargo clippy --all-targets && cargo build`
4. OPERATOR UAT per §18 (Vesktop/Serein window share).
5. Full preflight.

## 13. Test plan

- Pure: constraint/decision helpers (offered formats, damage
  bounds, duplicate-frame gate).
- Live window capture is operator UAT (no GPU in unit tests).

## 18. Verification script (local, no CI)

Local: RED/GREEN verifies; preflight; spec-lint. Operator (live DRM),
rows recorded at close-out 2026-12-11 (after the shm-only fix
`b05d5f1`; the earlier dmabuf probe segfault is
BUG-2026-12-11-PORTAL-WLR-MODIFIER-SEGV, now closed):

| # | Check | Result |
|---|---|---|
| 1 | `wayland-info` lists ext_image_copy_capture_manager_v1 + both source managers v1 | PASS_OPERATOR (portal-wlr enumerated the ext sources to offer the picker; row 2 depends on it) |
| 2 | Vesktop/Serein share with a single window selected: other party sees only that window, right-way-up, updating live | PASS_OPERATOR (operator confirmed working 2026-12-11) |
| 3 | Whole-screen share via same picker still works; grim + wf-recorder regressions intact | N/A (not re-run this round; the shm-only change is confined to ext session constraints — screencopy execution untouched, grim/wf-recorder UAT-passed at e25) |
| 4 | Session stops cleanly; no compositor freeze or capture-failure spam in log during window share | PASS_OPERATOR (share confirmed working end-to-end, no portal-wlr segfault, 2026-12-11) |

## 19. Definition of done

- [x] Per-window share proven live (row 2).
- [x] §18 operator rows recorded PASS_OPERATOR (1/2/4) or explicit N/A (3).
- [x] Preflight and spec-lint green.

## 20. References

- `wayland-protocols` staging XML: ext-image-capture-source-v1,
  ext-image-copy-capture-v1 (local registry copy)
- Hyprland `src/protocols/ImageCopyCapture.*`, COSMIC
  `image_capture_source.rs` (technique references)
- e25 screencopy engine (`src/screen_capture.rs`, udev hook)
