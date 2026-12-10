# Screen capture research — how Hyprland does it, and eswm's starting point

Date: 2026-12-10. Sources: local Hyprland checkout
(`~/Projects/Hyprland`, `src/protocols/Screencopy.cpp`,
`src/managers/screenshare/*`, `src/managers/ProtocolManager.cpp`),
smithay 0.7.0 crate sources, eswm tree. Technique reference only —
no Hyprland code is copied (same rule as e17/e18).

## 1. The protocol stack clients actually use

| Client need | Path |
|---|---|
| Screenshot (`grim`, `hyprshot`) | `zwlr_screencopy_manager_v1` (wlroots), shm buffer |
| Recording (`wf-recorder`, OBS `wlrobs`) | `zwlr_screencopy_manager_v1` v3, dmabuf preferred, shm fallback |
| Browser screen-share | `xdg-desktop-portal-wlr` → PipeWire, which itself consumes compositor screencopy (dmabuf preferred) |
| Newer clients | `ext-image-copy-capture-source-v1` (+ `ext-image-capture-source-v1` sources) — Hyprland supports both |

Hyprland registers, (`ProtocolManager.cpp:231,234` @ research time):

- `zwlr_screencopy_manager_v1`, version **3**
- `ext_image_copy_capture_manager_v1`, version **1**

Supporting wlr-screencopy v3 therefore covers grim, wf-recorder,
wlrobs and portal-wlr today. ext-image-copy-capture is the newer
standard (source objects for output/window/workspace, stop/damage
events) and is deferred in e25 — noted as a follow-up epic.

## 2. Hyprland's wlr-screencopy flow (protocol layer)

`CScreencopyClient` (`Screencopy.cpp`):

1. `capture_output(frame, overlay_cursor, output)` / `capture_output_region(...)`
   → look up or create a **managed session** per (client, monitor[, region])
   (`ScreenshareManager::getManagedSession`); allocate a frame resource.
2. Frame constructor pulls `session->nextFrame(overlayCursor)`, takes
   `allowedFormats()[0]` (renderer-supported DRM formats), derives the
   shm twin format, and sends:
   - v1+: `buffer(format, w, h, stride)`
   - v3: `linux_dmabuf(format, w, h)` then `buffer_done`
3. Client allocates that buffer and calls `copy(buffer)` or
   `copy_with_damage(buffer)` → `CScreenshareFrame::share()`:
   validates buffer/format/size, (for plain `copy`) damages the whole
   monitor so the share is never stale/black, computes damage
   (full-frame, or intersected with client damage; a damage ring is
   still TODO upstream), and issues the copy.
4. Copy completes asynchronously → `flags` (0; Y-invert when the
   buffer needs it), optional `damage(x,y,w,h)` rects, then
   `ready(tv_sec_hi, tv_sec_lo, tv_nsec)` with the frame timestamp.
   Failures at every step send `failed` (frame must be destroyed).

## 3. Hyprland's copy execution (render layer)

`CScreenshareFrame` (`ScreenshareFrame.cpp`):

- Sessions queue frames; the manager renders pending shares on output
  commit (`onOutputCommit`), so a capture always gets fresh content.
- `beginCopy()` → `Renderer::beginRender(..., RENDER_MODE_TO_BUFFER, buffer)`:
  the normal scene render, retargeted at the client buffer.
- **dmabuf**: render/blit into the dmabuf's EGLImage framebuffer
  (`copyDmabuf`), fence-tracked (`m_copyInFlight`) — zero-copy.
- **shm**: render into a temp framebuffer of the shm format, then
  `copyShm()` reads pixels back per damage rect into the client's
  shm pool (`readPixels` → memcpy rows).
- **Cursor**: if `overlay_cursor`, software cursors are rendered into
  the capture (`renderSoftwareCursorsFor`); otherwise omitted.
- Session stop conditions (monitor gone, mode change, share idle
  timeout) fail outstanding frames.

Shape to mirror: *session/frame objects in the protocol layer,
execution hooked into the next output render, format chosen by the
compositor, two copy paths (dmabuf direct, shm via readback).*

## 4. What smithay 0.7 gives eswm (and what it doesn't)

- **No screencopy handler.** `smithay::wayland::*` has no screencopy
  module in 0.7 (removed/never shipped) — same situation as e17's
  wlr foreign-toplevel. The handler is hand-rolled in eswm.
- **Bindings exist:** `wayland-protocols-wlr` **0.3.12** (already in
  `Cargo.lock` transitively via smithay) generates
  `screencopy::v1::server::zwlr_screencopy_*` types behind its
  `server` feature. Add it as a direct dep at the locked version
  (e17 pattern added `wayland-scanner`/`wayland-backend` the same
  way); vendor the XML only if the server feature doesn't pan out.
- **Rendering into a client buffer:**
  - `DrmOutput::render_frame` only submits to scanout — screencopy
    needs its own draw of the same element list.
  - eswm already draws elements into offscreen textures for backdrop
    snapshots (`Offscreen::create_buffer` + `bind` +
    `draw_render_elements`, `src/udev.rs` snapshot path) — the shm
    copy target follows that pattern.
  - Shm readback: `ExportMem::copy_texture` / `copy_framebuffer`
    (PBO `ReadPixels`, `GlesMapping` with `TextureMapping::flipped()`
    for row order) — `smithay::backend::renderer::ExportMem`.
  - Dmabuf target: `ImportDmabuf::import_dmabuf` + `Bind<Dmabuf>`
    (`GlesRenderer` impls both) — bind the client's dmabuf texture,
    draw, `frame.finish()` sync point kept alive to block end
    (the snapshot pattern; **never** an unbounded fence wait — the
    Dec-08 game-freeze bug is the standing warning).
- **Damage:** `DrmOutput::render_frame` returns per-element states
  from the `OutputDamageTracker`; full-frame damage is acceptable
  for v1 (Hyprland parity), tracker-driven damage is polish.

## 5. eswm integration points

- New module `src/screen_capture.rs` (e17 `foreign_toplevel.rs`
  pattern): manager state, per-frame capture objects, pending queue
  on `State`, delegates for manager/frame.
- Hook: in `render_surface` (`src/udev.rs`), after the frame's
  element list is assembled and before/around the scanout submit,
  draw the same elements into each pending capture target for that
  output. Cursor element included iff `overlay_cursor` (filter the
  cursor variant for capture-only draws). One assembly, two draws —
  no scene divergence between screen and screenshot.
- Output resolution: `capture_output` carries a `wl_output` resource;
  resolve via smithay `Output::from_resource` → output name → the
  backend surface for the current node (same mapping layer outputs
  use; verify at kickoff).
- Region: protocol region is logical; physical buffer = mode size
  (full) or logical×scale rounded (region). Shm region crops via
  `copy_texture` region parameter. Dmabuf region (client-allocated
  exact-size buffer) needs an offscreen full render + subrect blit —
  stretch within s02; v1 announces shm for region requests
  (compositor chooses the format; grim is shm anyway).
- Transform: v1 supports `Normal` only; rotated outputs answer
  `failed` (documented limitation; single eDP-1 today).
- Versioning: create the global at **v3** from s01; s01 always
  finishes negotiation with `buffer_done` and never sends
  `linux_dmabuf`; s02 sends it when a dmabuf frame is offered.
- Bounds: cap pending captures (e.g. 4/output → `failed` beyond);
  client disconnect drops its pending frames (inert-handle pattern
  from e17); no fence waits anywhere.

## 6. Client enablement after the protocol works

- **grim** screenshot binds already sit commented in the operator
  config (`Print` / `Super+Print`, needs grim+slurp) — s01 UAT
  re-enables them.
- **wf-recorder** recording UAT in s02 (dmabuf), shm fallback works
  from s01.
- **Screen share**: add an eswm portals config selecting the `wlr`
  backend (`default=wlr;gtk` shape, mirroring Hyprland's
  `hyprland-portals.conf`) to the install layout + docs; browser
  share UAT (Firefox) in s03. PipeWire itself is session software,
  not eswm scope.

## 7. Deferred

- `ext-image-copy-capture-source-v1` + `ext-image-capture-source-v1`
  (Hyprland has both; follow-up epic once wlr-screencopy proves out).
- Window/workspace capture sources (Hyprland `SHARE_WINDOW` /
  `SHARE_WORKSPACE` via image-capture-source) — wlr-screencopy
  has no such concept; needs the ext protocols.
- Rotated-output captures, per-client session reuse (Hyprland's
  managed sessions), tracker-accurate damage rects.
