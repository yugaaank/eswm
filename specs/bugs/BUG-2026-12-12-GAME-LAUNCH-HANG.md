# BUG-2026-12-12-GAME-LAUNCH-HANG: system strictly hangs when a Lutris game starts

title: Laptop strict-hangs (forced power-off) as soon as a Wine game from Lutris starts in eswm
status: open (diagnostic run 2 hung identically; all three first-pinpoint sites exonerated; breadcrumb logging in tree, run 3 pending)
severity: high
risk: low (logging only, uncommitted)
scope: src/udev.rs dmabuf validation/probe/cleanup call sites
reported_by: operator
date: "2026-12-12"

Security impact: NONE — local client buffer imports only.

## 1. Reproduce

Bare-TTY eswm session (boot -1, 2026-12-12 01:14 IST start, round-10
fix binary). Operator launches Lutris 0.5.22 (01:18:42 IST), starts
Cyberpunk 2077 (runner: plain `wine`, no gamescope wrapper found in
Lutris config). Game goes fullscreen (window 17, target 1920x1200)
at 19:49:22.5Z. System strictly hangs: display frozen, input dead,
VT switch dead. Operator force-shutdowns via power key at
01:20:02 IST (~40 s later).

## 2. Evidence

- eswm log (session in eswm.log.old) stops dead at 19:49:22.563Z,
  mid-dispatch, right after window 17's registration/configure
  fan-out. No panic, no partial line. **Zero trial verdicts after
  19:49:00** — window 17's first buffer never completed
  `dmabuf_imported` validation.
- Frames healthy until the stop (19:49:18 tick: 1.4 ms avg).
  No render-stats tick after (next due ~19:49:23.6 missing) —
  main thread blocked inside a handler, not idling.
- Kernel (boot -1): **completely silent** 01:18:38-01:20:02 —
  no OOM, no page-allocation stall, no GPU hang, no Xid, no
  hung-task. Orderly logind shutdown on power key proves kernel
  alive; eswm thread blocked in an uninterruptible driver wait.
- No coredump for eswm at crash time (last eswm dumps are
  2026-12-11 21:xx) — process did not crash, it blocked.
- Session cgroup peak 12.9 GB (session-2 scope summary), swap
  peak only 22.6 MB — Cyberpunk launch spike present but no
  reclaim-stall signatures: RAM exhaustion is NOT the round-9
  mechanism this time.
- Lutris log freezes 01:18:49 (GUI hung with the session);
  Wine prefix registries written 01:19 (game initializing).

## 3. Root cause (hypotheses, ranked)

Block inside an NVIDIA-driver call on eswm's main thread during
the game's first fullscreen buffer handling, under Cyberpunk's
launch-time VRAM/RAM pressure (RTX 2050 has 4 GB VRAM; the game
alone wants more). Candidates, indistinguishable from outside:

1. `dmabuf_imported` trial import on the NVIDIA candidate
   (validation logs its verdict only AFTER resolve completes —
   no verdict for window 17's buffer was ever logged).
2. Probe `import_buffer` on the game's first frame (fullscreen
   band) blocking in cross-device copy/fence wait.
3. Round-10 per-frame `cleanup_texture_cache()` on the NVIDIA
   device blocking in GL destruction under driver-wide stall.

Same block family as the video-lag bug's 20 s frame (round 9:
driver call blocked under memory pressure, recovered when
pressure eased; here it never eased). The round-10 RAM leak
itself is NOT recurrent: session RSS was 463 MB minutes before,
current boot session healthy, kernel stall-free.

Plain-Wine/XWayland presentation is off eswm's established
gaming path (e23s02: games run nested under gamescope). Whether
gamescope avoids the block is unverified.

## 4. Fix plan (diagnostic first)

Pinpoint logging added (uncommitted, src/udev.rs):

- `dmabuf trial start` logged BEFORE each candidate import.
- `dmabuf probe start` logged before probe import_buffer.
- `slow GPU cleanup` warn with node + ms when a device cleanup
  exceeds 100 ms.

Retest: rebuild (done 01:27), relaunch Cyberpunk from Lutris in
eswm. If it hangs again, the last `trial start` / `probe start`
line (or its absence + a slow-cleanup warn pattern) names the
blocking call and device. If it completes, timings in the same
lines bound the stall. Only then choose the fix (candidate:
skip/timeout foreign-device trial imports, throttle cleanup,
and/or route games via gamescope).

## Diagnostic run 2 (2026-12-12 01:29 IST) — hung again, sites exonerated

Identical repro with the 01:27 pinpoint binary: Cyberpunk
fullscreen window (id=4, 1920x1200) at 19:59:47.99Z, log stops
at 19:59:48.006Z after two commit fan-outs; forced power-off,
boot -1 kernel again silent, orderly logind shutdown.

Pinpoint results — all three round-1 sites exonerated as
returning calls:

- Trial starts 31 = verdicts 31, every pair completed; none
  after 19:59:40. Window 4's first buffer never entered
  validation (no trial start logged).
- Probe starts (4, all 19:59:30, Intel node) completed —
  renders continued for 17 s afterwards.
- Zero slow-GPU-cleanup warns (but a cleanup that never
  returns cannot warn — still a suspect by invisibility).

flush_events snapshot syncs ruled out by inspection
(non-blocking enqueues, src/main.rs). Block now narrowed to,
in render order: entry breadcrumb absent in run 2 (not yet
instrumented) → per-device cleanup_texture_cache (blocks
invisibly) → backdrop snapshot capture on fullscreen →
renderer acquisition/queue. Run-3 breadcrumbs added:
throttled `render_surface entry` and per-device
`GPU cleanup start` (1/s/device). Built 01:32, 521 tests.

## 5. Verify

- `cargo test` 521 passed, build green (01:27 binary).
- Operator diagnostic run: Cyberpunk launch in eswm; success =
  either smooth start, or a hang whose final log line names the
  blocking call/device.
