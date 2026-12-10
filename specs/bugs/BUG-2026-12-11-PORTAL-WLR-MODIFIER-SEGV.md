# BUG-2026-12-11-PORTAL-WLR-MODIFIER-SEGV: portal-wlr crashes probing our advertised dmabuf modifiers

title: xdg-desktop-portal-wlr segfaults in gbm_device_get_format_modifier_plane_count for our dmabuf_format modifiers [LINEAR, INVALID]
status: fixed (pending operator UAT)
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

## 2. Root cause

`send_constraints` advertises `dmabuf_format(XRGB8888,
modifiers=[LINEAR, INVALID])`. `DRM_FORMAT_MOD_INVALID`
(0x00ff_ffffffffffff) is the "no modifier specified" sentinel,
not a real modifier: portal-wlr passes each advertised modifier
to `gbm_device_get_format_modifier_plane_count`, which crashes
(libgbm on this stack) for the INVALID entry. COSMIC's portal
filters implicit/invalid modifiers out for exactly this class of
multi-GPU trouble; wlroots compositors advertise only real
modifiers from their renderer.

## 3. Fix

Advertise LINEAR only (`[0u64]`) in `dmabuf_format`. Portal-wlr
then probes a real modifier on its GBM device and proceeds;
clients that need tiled modifiers can still fall back to shm
formats we also advertise.

## 4. Verify

- Unit: advertised modifier bytes are exactly LINEAR.
- Full preflight.
- Operator UAT: Serein/Vesktop window share — no portal-wlr
  segfault in journal, share shows only the picked window.
