# BUG-2026-12-11-VIDEO-LAG-LOOP-CHURN: system lags after playing a video for a bit

title: Video playback makes the compositor lag (loop churn, then repeated failed dmabuf imports at 31/s)
status: resolved (round-10 cleanup fix; operator UAT PASS 2026-12-12; uncommitted on layer-glass-family-blur with the glass WIP)
severity: high
risk: low
scope: udev main loop / render scheduling / dmabuf import (src/udev.rs, src/main.rs)
reported_by: operator
date: "2026-12-11"

Security impact: NONE — local client message traffic only.

## 1. Reproduce

Live eswm DRM session, play a video in Helium (Chromium/Wayland):

1. Video plays smoothly at first.
2. After a bit (about a minute in, clearly by ~4-6 min) the whole
   system starts lagging: video judders, desktop feels behind.
3. Restarting eswm resets it briefly; it comes back during playback.
   (Operator restarted eswm mid-session on 2026-12-11, then gave up
   and booted Hyprland.)

This is NOT a recurrence of the Dec-10 dmabuf import storm
(BUG-2026-12-10-HELIUM-DMABUF-IMPORT, closed): today's session logs
show zero import failures (Helium now runs its GPU process on
renderD128/Intel via `--render-node-override`, and the signature
cache/backoff works). Frames themselves are fast: render stats hold
~1.6 ms avg, 0 slow frames nearly every 5 s tick, exactly 300 frames
+ 300 commits per tick at 60 fps.

## 2. Evidence (session logs 2026-12-11, 09:11Z + 09:16Z sessions)

- `deferred` render attempts: **10k-28k per 5 s tick during video**
  (~50 per presented frame, ~3,300/s), vs ~40-100/s idle. `deferred`
  counts `render_surface` early-returns while a flip is in flight.
- One 10 s patch at 09:23:35Z (about 6 min into playback): prep jumps
  1.2 -> 8.3 ms, frames drop to ~35 fps, then recover. Sustained CPU
  churn plus shared-iGPU decode/render contention surfacing as a
  judder patch fits; the loop never stops churning, though.
- No loop-blocked warnings, no flip-stuck warnings, no import
  failures: the loop is busy, not stuck.

## 3. Root cause

Verified mechanism (code + log):

1. A commit during flip flight sets `redraw_needed`, and the loop
   deliberately keeps it latched while deferred ("the vblank
   completion will schedule the paint instead").
2. The main loop attempts `render()` on **every dispatch wake**
   while the flag is latched — it does not check `flip_in_flight`
   before attempting. Each attempt early-returns as deferred.
3. Chromium trickles ~50 small Wayland message batches per video
   frame (dmabuf params creation, attach/commit, syncobj acquire
   points, feedback requests spread over the frame interval), so
   dispatch wakes ~50x per frame instead of once per commit batch.
4. Every such iteration also (a) inserts a fresh 50 ms flip-wake
   timer source (token discarded, ~150 live timers steady-state),
   (b) rebuilds the foreign-toplevel snapshot with owned String
   clones for every window and re-runs both smithay syncs in
   `flush_events`, and (c) polls control/IPC and Lua command
   channels. The loop body, not the paint, burns the CPU; input and
   client dispatch queue behind thousands of no-op iterations, and
   the shared Intel iGPU also carries Helium's decode — hence
   whole-system lag that builds as thermals/load settle in.

Related prior art: BUG-2026-11-17 idle-stutter (same class: render
loop wakes without pacing), BUG-2026-12-10-FLIP-STUCK-ON-SWITCH
(added the per-wake wake-timer arming that now multiplies).

## 4. Fix plan

- **Paint gate (udev.rs)**: in the main loop, when `redraw_needed`
  is latched and a flip is in flight, run the stuck-flip watchdog
  and otherwise skip the render attempt entirely — the paint
  already happens at vblank via the `frame_finish` zero timer.
  Decision extracted to pure `loop_paint_gate(redraw_needed,
  frame_in_flight, watchdog_cleared)`. A stuck flip still clears
  within ~150-200 ms via the wake timer + watchdog, exactly as
  BUG-2026-12-10-FLIP-STUCK-ON-SWITCH requires.
- **Wake-timer dedupe (udev.rs)**: track `flip_wake_armed` on
  `UdevData`; `arm_flip_wake_timer` is a no-op while one is pending
  and its callback clears the flag. One timer source at a time,
  not one per wake.
- **Snapshot sync skip (main.rs)**: `flush_events` compares the
  live window set against the last synced foreign snapshot by
  borrowed fields (no String clones); only an actual change rebuilds
  owned snapshots and re-runs the smithay syncs. Event broadcast
  and Lua hooks are untouched.

Out of scope: per-output gating (single-output today; per-crtc
vblank timers still paint each output), client message batching
(smithay-owned), the 09:23:35 prep patch (GPU contention symptom,
expected to ease once loop CPU drops).

## Retest update (2026-12-11 15:32Z, operator live session)

Loop-churn fix verified working (`deferred` sum 425 over the whole
45-tick session vs ~15k/tick before) — but the operator still felt
lag, and the new session log shows why: **3,343 BAD_MATCH import
failures in 111 s** (15:30:13Z-15:32:04Z, exactly the video window),
frame spikes to 330 ms / 1,604 ms, avg 4-7 ms ticks, and eswm RSS
HWM 24.9 GB (the Dec-10 storm signature). Probe-failure warns: **0**
— every probe succeeded. The failures are smithay draw-path imports.

Difference from the clean morning sessions: those launches had
Helium on the Intel node (`--render-node-override=renderD128`), so
imports were same-device. This launch picked NVIDIA (renderD129)
again, and the Dec-10 seed fix has a hole: `surface_buffer_import_bad`
probes only the **top** surface's buffer. Chromium paints video
into a **subsurface**; its dmabuf never gets `set_node` seeded, so
smithay prep (`import_on_src_node`, node=None) tries the render GPU
first — BAD_MATCH + stall + cross-GPU copy — on every video frame.
(Dec-10's cross-GPU UAT pass likely ran with the Intel workaround
env still exported, masking the hole.)

Fix: probe walks the whole surface tree
(`with_surface_tree_downward`): every dmabuf in the tree gets its
node hint seeded and a signature verdict, so prep goes straight to
the source GPU, and a genuinely unimportable buffer is skipped by
signature instead of paying a doomed import attempt per frame.
Retest: rebuild (done, debug), relaunch eswm + Helium the same way,
play 5 min — expect BAD_MATCH ~0, deferred ~0, RSS stable.

First retest attempt (15:38Z) froze the session on the first app
opened: smithay's `map_tree` holds each surface's lock across the
processor callback, and probing inside the walk re-locks the same
surface via `with_renderer_surface_state` — self-deadlock (screen
froze, operator power-cycled; clean systemd poweroff 4 s after the
log stops, no panic output). Fix: the walk only collects surface
handles (lock-free clones); per-surface probes run after the walk
returns and all locks are released. Rebuilt 21:11 IST; retest
pending: opening any app must render normally, then Helium video
5 min with BAD_MATCH ~0 / deferred ~0 / stable RSS.

Second retest (15:45Z session) did not freeze (deadlock fix good)
but lag + storm persisted, worse: 5,763 BAD_MATCH in ~3.5 min,
probe-fail warns still 0, frames avg 8-10 ms at prep 0.6 ms (stall
is in element-import assembly, the doomed render-GPU attempt +
fallback copy per buffer). Root cause of the seeding failure: the
Dec-10 `dmabuf_node_hint` derives the node from
`/proc/self/fd/<plane fd>` readlink — but real dmabuf fds are
`anon_inode:[dmabuf]`, never a `/dev/dri/*` path, so derivation
always returns None in production (its unit test fed it a node fd
from `File::open("/dev/dri/renderD128")`, the wrong fd type). The
Dec-10 seed fix was therefore inert live; its UAT pass ran under
the Intel-workaround environment. Fix: resolve the allocating GPU
via `drmPrimeFDToHandle` (`prime_fd_to_buffer`), which succeeds
only on the exporting device; cache per signature in
`DmabufProbeState.signature_nodes` and seed every later buffer
with that signature. Rebuilt 21:23 IST; retest pending with a
normal (NVIDIA) Helium launch. Proven workaround meanwhile:
launch Helium with `--render-node-override=/dev/dri/renderD128`
(06:xxZ morning sessions: 0 BAD_MATCH, 1.6 ms frames).

Third retest (15:56Z session, prime probe): still 6,393 BAD_MATCH.
Operator asked for COSMIC/Hyprland comparison. Findings:
cosmic-comp seeds the node in smithay's `dmabuf_imported` hook and
validates by creating+destroying an EGLImage on the chosen device
(`backend/kms/mod.rs:721`); Hyprland is single-render-device by
design (feedback main device = monitor render node, clients
allocate there). eswm already had a `dmabuf_imported` hook — but it
seeds a *format-table guess* (scanout GPU first for any format it
lists), which pre-empts the probe: an NVIDIA video buffer with a
shared format got hint=Intel at creation, and the probe's prime
resolution only ran when the hint was None. Fix: prime resolution
wins in `dmabuf_imported` (format-table guess demoted to fallback),
and the probe now overrides a mismatched hint with the cached/
prime-resolved node. Rebuilt 21:32 IST; retest pending. Remaining
gap vs COSMIC/Hyprland if this still fails: per-surface dmabuf
feedback (eswm sends default feedback only) and creation-time
EGLImage validation with buffer rejection.

Fifth retest (16:07Z session): Helium opened and drew, but lag +
3,826 BAD_MATCH persisted (frames avg 7-9 ms at prep 0.4 ms). The
trial verdict was still masked: `single_renderer(Intel)`
import_dmabuf falls back to NVIDIA internally and reports Ok, so
the cache stored Intel. Fix (built 21:41 IST): trial imports run
on the candidate's own `GlesRenderer` (`ApiDevice::renderer_mut`
via `GpuManager::devices_mut`) — single-device EGL only, so the
verdict discriminates. Retest pending.

Sixth retest (16:11Z session): still 3,195 BAD_MATCH. Proper RCA
(diagnose-root) then found the load-bearing defect, verified
locally by an ignored experiment test
(`experiment_cross_gpu_import`, run on the hybrid GPU):

- Sysfs pairing: card0<->renderD129 (NVIDIA), card1<->renderD128
  (Intel). `DrmNode` derives PartialEq over {dev, ty}: Primary and
  Render nodes of the same GPU never compare equal, and their dev
  numbers differ too.
- Init log: `hw-accel [57856P, 57857P, 57984R, 57985R]`, bind won
  by card0 (57856P = NVIDIA Primary), scanout = 57984R. The old
  `render_gpu` pick — first hw node `!= scanout` — returned
  **57856P**: comparing across node types made the selection
  meaningless (it was NVIDIA here by luck of ordering; on other
  orderings it picks the scanout GPU itself).
- Format tables differ by node type on the same GPU (experiment):
  card0P has AB24+NVmod, renderD129 has it, card1P/renderD128 do
  not. So sources became [(57984R, no), (57856P, yes)] and
  `dmabuf_source_node` seeded hint=57856P (NVIDIA **Primary** GBM
  device). Prep `import_buffer` with that hint fails BAD_MATCH
  per frame (3,195x, probe import_dmabuf succeeds — different
  smithay path, deferred copy), while Intel-launch sessions were
  clean because try-all hits Intel first.
- Experiment verdicts for an NVIDIA AB24+NVmod dmabuf: single-
  device GlesRenderer Intel=false, NVIDIA=true; MultiRenderer
  hint=renderD129=true (also with damage), hint=card0P=true for
  import_dmabuf but broken in prep, hint=None=true via fallback.

Fix (built 21:51 IST): normalize every dmabuf node to its Render
node (`render_node_of`, sysfs-backed) — `render_gpu` selection
(`cross_render_gpu`, map-then-compare in Render space, regression
test added), format tables, trial candidates, and the validated
cache all speak Render nodes, so the seeded hint is 57985R, the
one variant verified clean on every import path. 523 tests pass
(+1 ignored experiment), clippy at baseline. End-to-end retest
pending; expected residual cost with an NVIDIA launch is the
cross-GPU copy alone (~2-4 ms/frame), vs 1.6 ms same-device.

Fourth retest (16:04Z session, prime at creation+probe): Helium
window frame/border/shadow drew but content invisible. Log: first
ever probe-fail warn (AB24 modifier 0x300000000606014, surface@26
skipped) + 304 BAD_MATCH in 23 s. Cause: `PRIME_FD_TO_HANDLE`
also succeeds on the *importing* device (cross-device prime
sharing), so the trial is non-discriminating — it picked Intel,
`set_node(Intel)` pinned prep to a doomed import, probe failed,
surface skipped. Fix (built 21:36 IST): prime resolution removed;
dmabuf_imported now validates by trial import per candidate GPU
(COSMIC-style, format-table guess first then every backend),
caches the validated node per (format, modifier, size) in
`DmabufProbeState.format_nodes`, and the probe seeds from that
cache (overriding mismatched hints). Retest pending.

Seventh round (16:22Z session) — load-bearing RCA and the adopted fix.
The previous rounds treated each BAD_MATCH as an import-path problem;
the session log says otherwise:

- 10,614 `BAD_MATCH` + 10,614 `Failed to import surface` pairs in
  338 s (31.4/s), all on the card0/NVIDIA EGL context, starting
  immediately after windows 2/3 were focused. Zero
  `dmabuf import failed for surface` and zero `dmabuf imported`
  INFO lines.
- Under Hyprland and under the nested probe the video plays at
  ~28 commits/s while creating only **3** `AB24 / Intel CCS`
  dmabufs. It reuses its swapchain; it does not allocate per frame.
  So the failing imports were repeated attempts at the same
  buffers, not new buffers arriving.
- Defect 1: `format_nodes` cached the validated node by
  `(code, modifier, width, height)` with **no buffer identity**.
  One buffer's verdict was handed to later buffers of the same
  shape from a different GPU, so prep kept targeting the wrong
  device (NVIDIA) for Intel-allocated video buffers.
- Defect 2: `dmabuf_imported` always called
  `notifier.successful()`, even when the real import had failed.
  Smithay therefore believed the buffer was usable and retried the
  doomed draw-path import every frame — the 31.4/s churn — instead
  of rejecting it once.

Comparison of the two reference compositors, read in-tree:

- Hyprland advertises only the main render device in dmabuf
  feedback (`src/protocols/LinuxDMABUF.cpp`) and imports each
  buffer once at buffer creation
  (`src/protocols/types/DMABuffer.cpp`). No format-table guess,
  no per-frame retry.
- COSMIC validates by creating and destroying an EGLImage on the
  chosen device (`src/backend/kms/mod.rs`) and calls
  `notifier.failed()` when it cannot import
  (`src/wayland/handlers/dmabuf.rs`).

Adopted fix (built 2026-12-11, in `src/udev.rs`):

- One advertised dmabuf device: the scanout render node (Intel
  renderD128 here), Hyprland-style. The NVIDIA tranche and
  `dmabuf_sources` table are gone, so clients allocate where the
  panel scans out.
- `dmabuf_imported` resolves the node by a **real**
  `GlesRenderer::import_dmabuf` on the scanout device first, then
  every `GpuManager` device, then backend keys — first success
  wins. NVIDIA stays available as a non-advertised fallback for a
  client that ignores feedback.
- A total failure is terminal: `warn!` plus `notifier.failed()`.
  For `create_immed` buffers smithay treats this as client-fatal,
  matching COSMIC; the expected path after Intel-only feedback is
  no failure at all.
- Removed the GPU-blind caches and guesses: `format_nodes`,
  `dmabuf_sources`, `dmabuf_source_node`,
  `dmabuf_feedback_formats`, `cross_render_gpu`,
  `dmabuf_node_hint`, and fd-path node derivation.
- `DmabufSignature` now includes the validated `node`, so a probe
  verdict cannot cross devices.

Local verification (nested probe, single-device feedback):
3 Intel `AB24/CCS` dmabufs, hint Intel, 623 commits in 22 s, zero
import failures. Full `cargo test`: 518 passed, 0 failed,
2 ignored; clippy clean for touched files; build green (remaining
warnings are pre-existing layer-glass code).

Status: fix implemented in the working tree, operator DRM UAT
pending. Success criteria below. If it fails, the new
`dmabuf unimportable on every GPU; rejecting buffer` warning names
the format and size; only then add temporary resolution logging.

## Retest round 8 (2026-12-11 23:15 IST, fix #2 live UAT) — FAILED, worse

- Operator: still lagged; Helium could not be closed; TTY switch
  failed; forced restart (power key, poweroff 23:18:24 IST). eswm
  log ends 17:47:14Z right after "quit requested via keybind".
- Counts 17:45:33-17:46:58Z (~85 s): 3,328 BAD_MATCH, 3,301 prep
  warn pairs ("Error loading buffer" + "Failed to import
  surface", BindBufferEGLError), 405 card0 GL_INVALID_OPERATION
  "EGLImage not supported" (17:45:33-17:46:00 only), ZERO
  "dmabuf unimportable" warns, ZERO probe-fail warns, 4 "slow
  dmabuf probe" (6-7 ms). First failure at window 2's (Helium)
  first buffer, 17:45:33.005Z.
- Mechanism (smithay 0.7 source-confirmed):
  - Probe uses damage=None and succeeds via the CPU mem_copy
    fallback after dma_shadow_copy fails (slow 6-7 ms) — probe
    Ok caches a good signature and masks the prep failure.
  - Prep (damage=Some) retries the cross-device copy every frame
    the buffer changes and fails importing the shadow buffer on
    the render device (BAD_MATCH) → BindBufferEGLError. The
    skipped surface's buffer is never released, so the client
    allocates fresh buffers and validation imports each on
    NVIDIA — VRAM churn (kernel: 49 NV_ERR_NO_MEMORY between
    21:25Z and 23:06Z, already present in earlier sessions).
  - NVIDIA validation "success" is hollow: smithay never checks
    the glEGLImageTargetTexture2DOES result (import_egl_image
    returns Ok), so the GL error logs but the import passes,
    the node is set to NVIDIA, and no unimportable warn fires.
  - Quit hang: quit only sets a flag; the loop re-renders before
    rechecking and blocks ≥70 s inside the NVIDIA GL/fence path
    under VRAM exhaustion. Exact phase (render vs drop) unknown.
- Open question for instrumentation: are the TTY buffers really
  NVIDIA-allocated despite Intel-only feedback (and any
  --render-node-override), or Intel buffers failing validation
  for another reason? Round-8 TEMP logs: per-candidate trial
  verdicts in dmabuf_imported, probe sig_node -> node_after,
  render node pair on change, quit/teardown phase lines.
  Remove the TEMP RCA logs after diagnosis.
- Status: fix #2 REJECTED by live UAT. Do not retest unchanged.

## Retest round 9 (2026-12-12 00:48 IST, instrumented diagnostic run)

- Operator quit cleanly (loop exited ~0.5 ms after quit, drop
  lines present) — quit came after recovery ticks (19:23:36Z+
  back to 1.1 ms avg), unlike round 8's mid-stall quit.
- Trials (79 buffers): 40 AB24 modifier 0x300000000606014:
  Intel FALSE -> NVIDIA true (hollow GL success); 39 AR24:
  Intel true first try. Helium launched plain (spawn.log and
  desktop Exec are bare `helium-browser`, no
  --render-node-override) allocates NVIDIA AB24 via its Vulkan
  device despite Intel-only feedback. The morning session WITH
  `--render-node-override=/dev/dri/renderD128` had zero import
  failures (see section 1).
- Probe verdicts: 715 NVIDIA-signature (606 in 19:20 alone),
  mostly 0-1 ms, outliers 297/315/464/1033 ms. Prep warns 2,823;
  BAD_MATCH 2,863 confined to 19:19-19:20, then frames degrade
  to 5-9 ms avg with no BAD_MATCH (client fallback unlogged).
- RAM angle CONFIRMED (operator hypothesis): kernel at
  00:52:46 IST (19:22:46Z, inside the 20.5 s frame gap
  19:22:34.8-19:22:55.4): `eswm: page allocation stall for
  10 secs`, 66,359 swap-cache pages, journald "Under memory
  pressure" x4. No OOM kill, no NV_ERR this boot. Frame avg
  degraded 0.8 -> 9 ms over ~4 min, then the 20 s stall:
  cross-device copy allocation churn under exhaustion
  (operator observed 98% RAM; hog attribution between eswm
  churn and Chromium unmeasured — no RSS logging exists).
- Debug-build angle: smithay profiling macros are no-ops
  without the feature; real debug costs are slower code plus
  the panicdbg INFO flood in src/main.rs (layer-glass WIP:
  peak 27k lines/min, 92.8k lines in 5 min) — CPU/IO per
  commit, not RAM growth. Release would shave, not fix.
- Fix (round 9, src/udev.rs): the probe now imports via
  `import_buffer(buffer, Some(states), &[])` INTO surface
  state so prep reuses the texture instead of re-importing
  and failing per frame; "good" now means this buffer object
  was already probed (probed_buffers FIFO replaces the
  good_signatures shortcut); Err/None -> bad-signature skip
  (one warn per signature, no storm). TEMP probe-verdict INFO
  flood and render-pair log/field removed; trial-verdict INFO
  and quit/teardown phase lines kept.
- UAT: (1) Helium WITH --render-node-override=/dev/dri/renderD128
  (proven zero-storm config); (2) plain launch (hardening:
  clean import or clean skip, no melt). Success: zero
  BAD_MATCH/prep warns, ~1 ms frames, no kernel allocation
  stalls, responsive quit. If lag recurs, note the top-RSS
  process (eswm vs helium).

## Retest round 10 (2026-12-12 ~01:00 IST, live RAM growth measured)

- Operator reported eswm RAM increasing constantly in-session.
  Live /proc measurement (PID, 106 s after start): VmRSS
  13.2-14.5 GB of 15.6 GB, growing ~650 MB per 6 s sampled.
  Helium main process only ~400 MB RSS.
- smaps by pathname: **/dev/nvidiactl 7,155,200 kB (~6.8 GB)**
  in ~780 mappings of 9,000 kB (1920x1200x4) each; heap 150 MB;
  1,463 VMAs. Every dmabuf ever imported on the NVIDIA device
  (validation trials + probe imports + prep shadow-copy
  attempts) leaks one driver mapping forever.
- Mechanism (smithay 0.7): GlesRenderer::cleanup() evicts the
  dmabuf cache (retain on dead buffers) and processes texture
  destruction callbacks — but it only runs from unbind() (the
  render device, every frame) or cleanup_texture_cache(),
  which eswm never called. Foreign devices therefore never
  collect. Round 9's probe-import success also started
  releasing buffers, so the client reallocates per frame and
  the retained set grows at frame rate instead of being
  bounded by a reused pool.
- Fix (round 10, src/udev.rs): render_surface entry now calls
  cleanup_texture_cache() on every GpuManager device before
  acquiring the renderer. Dead-buffer cache entries and
  pending texture destructions are collected per frame on
  foreign devices too; live buffers stay cached/bounded.
- UAT: plain launch (worst case) with htop on eswm RSS —
  must plateau (hundreds of MB), frames ~1 ms, no kernel
  allocation stalls, responsive quit. Override launch remains
  the zero-cross-GPU config.

## Retest round 11 (2026-12-12 ~01:14 IST, round-10 fix UAT) — PASS

- Operator (plain launch, worst case): "no issues".
- Live /proc at 02:06 elapsed: RSS 474,368 kB (463 MB) vs
  round-10 baseline 13.2 GB at 01:46; /dev/nvidiactl tally
  78,988 kB (~77 MB, ~9 live buffers) vs 7,155,200 kB;
  501 mappings. Kernel: no page-allocation stalls, no
  NV_ERR this boot since the fix.
- Frames recover to 0.9 ms avg (278 frames/tick); quit path
  untested this run (session still live at report time).
- Residual (non-blocking): prep still retries foreign
  NVIDIA buffers and logs BAD_MATCH/prep warns (3,010 in
  the first 2 min, declining 1,868 -> 1,142/min; probe
  failures zero). No melt — cleanup bounds retention —
  but warn noise and wasted attempts remain for
  plain-launch clients. --render-node-override launch
  eliminates foreign buffers entirely. Optional follow-up:
  close the probe SkipGood -> prep re-import gap.
- Status: RESOLVED by round-10 fix (per-frame
  cleanup_texture_cache on all devices + round-9 probe
  import into surface state). Uncommitted on
  layer-glass-family-blur alongside glass WIP.

## 5. Verify

- `cargo test` — new pure-decision tests: loop paint gate truth
  table (latched + in-flight + not-stuck = skip; cleared = paint),
  wake-timer dedupe decision, snapshot signature match/mismatch.
- Full preflight: `cargo clippy --all-targets && cargo test &&
  cargo build`.
- Operator UAT (live DRM): Helium video 5+ min — render stats show
  `deferred` near zero (low hundreds per tick at most), no lag
  build-up, cursor/input responsive during playback, workspace
  switches still paint immediately, and a lost-vblank flip still
  recovers in ~200 ms (switch rapidly with a callback-gated client).
