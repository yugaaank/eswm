# BUG-2026-12-10-CROSS-GPU-DMABUF: cross-GPU dmabuf imports warn-stall every video frame (tearing, square corners)

title: NVIDIA-client dmabufs import via doomed Intel attempt + cross-GPU copy per frame; Helium/GTK windows tear and lose corner radius
status: closed (operator UAT PASS 2026-12-10)
severity: medium
risk: medium
scope: dmabuf probe / MultiRenderer import path (src/udev.rs surface_buffer_import_bad)
reported_by: operator
date: "2026-12-10"

## 1. Reproduce

Hybrid laptop (Intel renderD128 primary/scanout, NVIDIA
renderD129). eswm session; play video in Helium (Chromium, GPU
process on NVIDIA via its own `--render-node-override=renderD129`)
and open GTK apps:

1. Video/windows tear and stutter during playback.
2. Window corners square — eswm corner radius (5px) not followed
   by Helium/GTK windows.
3. eswm.log fills with `[EGL] (BAD_MATCH) eglCreateImageKHR:
   createImageFromDmaBufs failed` lines for the whole playback
   (4068 lines by 12:12Z in the current session log), while eswm's
   own probe-failure warns are zero (probe signature cache works).

Operator report 2026-12-10: "helium browser and gtk apps screen
tear happening, also corner radius is not followed by them".

## 2. Evidence

- Probe path healthy post-fix: 0 `dmabuf import failed` warns,
  12 slow probes in the new session. Remaining BAD_MATCH lines
  (1911 by 12:10Z, 4068 by 12:12Z, still growing during playback)
  come from smithay's **draw-path** texture import
  (`render_elements_from_surface_tree` texture cache), 4 lines per
  failure, ~3 failures/s sustained while video plays.
- Helium GPU process: `--render-node-override=/dev/dri/renderD129`
  (NVIDIA). eswm primary/render: renderD128 (Intel, vendor 0x8086).
- Kernel journal clean (no hangs/XID); frame spikes are import/copy
  stalls on the render thread, not driver resets.
- Screenshot (grim, still frame): video frame itself intact;
  bottom window corners square at native resolution despite
  corner_radius=5 + maximize_mode=default
  (`client_corners_with_bottom` yields bl/br=4, RoundedElement
  applied in both placed-window loops; Rounded/Clipped elements
  already return `underlying_storage() == None`, so no direct
  scanout bypass — corners fail because the texture import behind
  the clip fails/retries, not because clipping is skipped by
  design).

## 3. Root cause

Verified mechanism (smithay 0.7 multigpu `import_on_src_node`):

1. Client dmabufs arrive with `Dmabuf::node() == None` (no hint
   set by smithay's dmabuf handler for these buffer params).
2. First import of each buffer tries the **render node (Intel)
   first**: `eglCreateImageKHR` from an NVIDIA dmabuf →
   BAD_MATCH (driver log spam + stall). Only then does it fall
   back to the source node (NVIDIA), succeeding there and
   **copying the texture cross-GPU** to Intel for display.
3. Video presents fresh buffer objects constantly, each paying
   the doomed first attempt + cross-GPU copy every frame →
   lag/tearing; elements whose import/copy fails mid-frame draw
   unclipped/stale → square corners.

The probe path masks this in logs (signature cache), but the
draw path pays it per buffer.

## 4. Fix plan

- **Seed the node hint in the probe**: before the first import
  attempt for a dmabuf, derive its DrmNode from the plane fd's
  device (fstat dev_t matched against seat GPU nodes) and call
  `Dmabuf::set_node(node)`. Smithay then imports on the source
  node first — no doomed Intel attempt, no BAD_MATCH lines, one
  cross-GPU copy instead of failed-attempt + copy.
- If fd→node mapping proves unreliable for a buffer, leave the
  hint unset (current behaviour) — never guess wrong.
- Keep the s01/s02 signature cache + backoff (already landed) as
  the failure bound for buffers that cannot import anywhere.

Operator workaround (test first): force Helium onto the Intel
iGPU (`DRI_PRIME=0 helium ...` or a render-node-override to
renderD128 in its launch flags) so its dmabufs are same-device
with eswm's renderer — no cross-GPU copy at all. GTK apps on
Intel should already be same-device; if they still tear with
Helium fixed, revisit with fresh logs (their buffers may take
the same None-node path via Vulkan modifiers).

## Fix landed (2026-12-10)

RED `3555de4`, GREEN: `dmabuf_node_hint` derives the allocating
GPU from the first plane fd (`/proc/self/fd` readlink →
`DrmNode::from_path`); the probe seeds `Dmabuf::set_node` before
the first import when the hint is unset, so smithay's
`import_on_src_node` goes straight to the source GPU and copies
the texture cross-GPU without the doomed render-node attempt
(BAD_MATCH spam + stall). Unknown/non-DRM fds leave the hint
unset (previous behaviour, bounded by the signature cache).
Operator workaround confirmed same-session: Helium on Intel
(`DRI_PRIME=0` + `MESA_LOADER_DRIVER_OVERRIDE=iris` +
`--render-node-override=/dev/dri/renderD128`) — tearing gone,
render ticks back to 300 frames/5 s at ~1 ms, BAD_MATCH stopped.

## 5. Verify

- Unit: fd dev_t → DrmNode mapping helper (pure match over the
  known GPU node list).
- Full preflight.
- Operator UAT: Helium video 5 min — BAD_MATCH lines ~0, no
  frame spikes >100 ms from imports, video smooth, window
  corners rounded (bottom corners at native res), RSS stable.
  Repeat with the workaround launch to confirm same-device
  behaviour matches.

## Operator UAT (2026-12-10)

PASS. Helium tearing gone after the node-hint fix on a normal
launch (operator-confirmed); BAD_MATCH lines dropped from
thousands/session to 11 in the first minute and none after.
GTK corner wedge (titlebar strip vs app arc showing wallpaper)
fixed separately by the frame-background fill (`a523633`,
radius 12 config), verified by agent grim crops of Nautilus
corners: bottom arcs clean, top wedge filled with frame colour.
