# BUG-2026-12-11-PORTAL-WLR-MODIFIER-SEGV: portal-wlr crashes probing our advertised dmabuf modifiers

title: xdg-desktop-portal-wlr segfaults in gbm_device_get_format_modifier_plane_count for our dmabuf_format modifiers [LINEAR, INVALID]
status: closed (operator UAT PASS 2026-12-11)
severity: medium
risk: low
scope: ext-image-copy-capture negotiation (src/image_capture.rs send_constraints)
reported_by: operator
date: "2026-12-11"

## 1. Reproduce

eswm session on e27 branch (ext-image-copy-capture advertised),
portal-wlr 0.8.4, Serein (cz.viceverse.serein) screen share:

1. Click Share Screen, pick anything in the zenity chooser.
2. Share dies within seconds; Serein reports the desktop portal
   could not start screen sharing.
3. `journalctl --user -u xdg-desktop-portal-wlr.service` shows a
   segfault stack in `gbm_device_get_format_modifier_plane_count`
   (libgbm) called from xdg-desktop-portal-wlr, service core-dump
   + restart, frontend: `A backend call failed: Remote peer
   disconnected`. Operator report 2026-12-11 (00:00 IST).

Whole-screen shares via screencopy (e25s02, wf-recorder/Zen) are
unaffected — only the ext-image-copy path advertises modifiers.

## 2. Root cause (revised 2026-12-11 01:33, second reproduction)

First theory (INVALID sentinel crashes the probe) was wrong or
incomplete: with LINEAR-only modifiers live, portal-wlr segfaulted
again at 01:33:46 in the identical stack. Evidence gathered:

- Fault PC is `gbm_device_get_format_modifier_plane_count+0x2424`
  — the symbol starts at libgbm+0x2420, so the crash is four bytes
  in, on the wrapper's first dereference of its `device` argument.
  Portal-wlr passes a NULL GBM device.
- The device is NULL because portal-wlr's `gbm_create_device`
  fails on this box's Intel node (renderD128 = feedback main
  device): mesa iris `gbm_create_device` segfaults there on
  `O_RDONLY` fds (C probe), and in portal-wlr's process the create
  evidently returns NULL instead, which it never checks.
- Not the modifier values: a C probe calling
  `gbm_device_get_format_modifier_plane_count` for all 261 unique
  format/modifier pairs in eswm's dmabuf feedback returned sane
  results (1 or -1) on both renderD128 and renderD129 with valid
  devices. No advertised pair crashes.
- Any `dmabuf_format` event in an ext session makes portal-wlr's
  `build_formats` run the probe on the NULL device. Screencopy
  mode survives because eswm advertises no dmabuf there (shm
  fallback), so the probe never runs.

## 3. Fix

Two steps:

1. `b70f32c`: advertise LINEAR only (insufficient — see above).
2. `b05d5f1`: ext-image-copy sessions offer **shm only**. No
   `dmabuf_format` event is ever sent (`SessionConstraints` loses
   the field), so portal-wlr never probes. Execution still
   accepts a dmabuf buffer if a client attaches one anyway.

## 4. Verify

- Unit: `session_constraints_offer_shm_only` (no dmabuf field).
- Full preflight green (517 tests).
- Operator UAT: Serein/Vesktop window share — no portal-wlr
  segfault in journal, share shows only the picked window.
