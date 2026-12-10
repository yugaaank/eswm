# BUG-2026-12-10-HELIUM-DMABUF-IMPORT: Helium video dmabufs fail import every buffer — lag, log spam, 24 GB RSS

title: Chromium/Helium video dmabuf imports fail BAD_MATCH per buffer; surface skipped frame-to-frame, eswm RSS balloons
status: closed (operator UAT PASS 2026-12-10)
severity: high
risk: medium
scope: dmabuf probe / texture import path (src/udev.rs surface_buffer_import_bad)
reported_by: operator
date: "2026-12-10"

## 1. Reproduce

Hybrid-GPU laptop (Intel iGPU renderD128 scanout/primary, NVIDIA
renderD129). Launch eswm (target/debug), open Helium (Chromium,
Wayland ozone), play a video:

1. Video lags/stutters badly; frames hitch up to ~1.7 s.
2. Helium's GPU process runs on NVIDIA
   (`--render-node-override=/dev/dri/renderD129`, ~169 MiB);
   top shows eswm with multi-GB RSS growing during playback.
3. `~/.local/state/eswm/eswm.log` floods with import failures.

Operator report 2026-12-10: "running video from helium browser it
starts lagging and uses a lot of gpu, check system logs".

## 2. Evidence (session log 2026-12-10, UTC; machine rebooted 11:41Z)

- 34,320 failed dmabuf imports ≈ 137k of 143k log lines, 4 lines per
  failure: `[EGL] (BAD_MATCH) eglCreateImageKHR: createImageFromDmaBufs
  failed` / `Failed to create EGLImage from the buffer` /
  `Error loading buffer: Failed to convert between dmabuf and
  EGLImage` / `Failed to import surface: ...`. First at 11:42:10Z
  (seconds after the post-reboot session start), continuing to
  12:00:08Z; peak 59/min.
- 224 slow probes (>5 ms, up to 43 ms), surface wl_surface@33
  (Helium video) dominating (195).
- Render spikes throughout playback: single frames 100-1706 ms,
  ticks with avg 28-92 ms and 20-79 slow frames; steady-state ticks
  elsewhere in the same log are 0.9 ms avg. Prep/queue times stay
  low — the stall is inside element drawing/import, not submit.
- eswm VmRSS 24.3 GB observed during/after playback (ps %MEM 43.8).
- Kernel journal: no GPU hangs/XID/i915 errors (clean except boot
  firmware lines at 17:11 IST reboot).

## 3. Root cause

Verified mechanism, driver-level trigger unproven:

1. Helium's GPU process selects the NVIDIA render node; its video
   dmabufs (format/modifier from its Vulkan/GL allocator) fail
   `eglCreateImageKHR` BAD_MATCH on import through eswm's renderer
   (MultiRenderer import path, ultimately the NVIDIA EGLImage
   creation). Format/modifier combo is the likely trigger — exact
   combo not yet captured (probe logs surface/buffer ids only).
2. eswm's probe cache (`surface_buffer_import_bad`) is keyed per
   (surface, buffer ObjectId) and **clears wholesale at 1024
   entries**. Rotating video buffers mint fresh ids constantly, so
   the cache never settles: every new buffer is probed once, fails
   (driver stall + 4 log lines), the surface is skipped for that
   buffer (`Vec::new()` elements), next buffer repeats. Video
   surface therefore churns skipped frames → perceived lag.
3. RSS growth correlates with failed-import churn (retained
   EGL/texture resources per attempt suspected; smithay texture
   cache eviction on failed imports not yet audited).

Contributing: probe itself pays the import cost on the render
thread (measured 6-43 ms), and smithay logs 4 lines per failure
from its own targets which eswm cannot rate-limit directly.

Security impact: NONE — local client buffers only.

## 4. Fix plan

- **Signature-keyed bad cache**: key failures by
  (surface, format code, modifier) from `Dmabuf::format()` instead
  of (surface, buffer id) — rotating buffers with the same
  signature skip the import attempt entirely. Success clears the
  signature entry.
- **Surface backoff**: after N consecutive import failures on a
  surface, skip probing it for a cooldown (seconds scale); resets
  on success or shm buffer. Bounds driver stalls even if
  signatures mutate.
- **No wholesale clears**: evict oldest entries (FIFO) instead of
  clearing good/bad vecs at 1024, which re-arms probe storms.
- **Log the signature**: failure warn gains format/modifier/size
  so the BAD_MATCH combo is identifiable from the log alone.
- Audit texture-cache retention for failed imports if RSS growth
  persists after backoff (smithay GlesRenderer cache keyed by
  buffer id; check eviction on destroy).

Operator workaround to test first: launch Helium forced onto the
Intel iGPU so its dmabufs are Intel-allocated (same device eswm
scans out on), e.g. `DRI_PRIME=0 helium` or a
`--render-node-override=/dev/dri/renderD128` launch flag; or
`--disable-gpu` as an isolation test. If lag + log spam vanish,
the eswm-side backoff remains as defense for any client with
unimportable buffers (gamescope-nested titles hit similar paths).

## Fix landed (2026-12-10)

RED `a23dc9e`, GREEN: probe verdicts keyed by `DmabufSignature`
(surface, format code, modifier, size) in bounded FIFO caches
(256 entries, oldest evicted — no more wholesale clears);
per-surface consecutive-failure counter backs probing off for
5 s after 3 failures (`probe_backoff_until`); success clears the
surface's failures/backoff. Failure log now carries format/
modifier/size. Rotating video buffers with one bad signature now
cost one failed import total, not one per buffer.

## 5. Verify

- Unit: probe-decision tests for signature keys + backoff state
  transitions (pure helpers extracted from `surface_buffer_import_bad`).
- Full preflight.
- Operator UAT: Helium video 5 min — no frame spikes >100 ms in
  render stats, import-failure log lines ≈ 0 after first probe per
  signature, eswm RSS stable (no multi-GB growth).

## Operator UAT (2026-12-10)

PASS. Signature cache + backoff (`5e33695` and earlier): new
session log shows 0 probe-failure warns, 11 BAD_MATCH lines total
(all in the first minute, none after), eswm RSS 417 MB stable
(was 24.3 GB during the storm). Helium video confirmed working
by the operator after relaunch on the fixed binary.
