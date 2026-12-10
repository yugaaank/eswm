# BUG-2026-12-08-GAME-FULLSCREEN-FREEZE: starting a fullscreen game hard-freezes the compositor

status: closed (operator UAT PASS 2026-12-10)

## Report (operator, live sessions 2026-12-08 18:46 and 18:47 IST)

"As soon as I start a game, it lags my system and I have to restart
my laptop to make it usable."

## Evidence (eswm.log, both sessions)

- Session A: window 3 first commit 13:16:05Z, healthy render stats
  (1.3 ms) to 13:16:05Z, log then stops mid-activity (13:16:35Z
  last line, control connects). No quit line.
- Session B: window 4 maps fullscreen (target 1920x1200) 13:17:55Z,
  xdg-activated 13:17:55.9Z; last log line 13:17:56.06Z; render
  stats (still healthy, 1.1 ms) cease. No quit line, no panic.
- Kernel journal (previous boot): no GPU hang/watchdog/fault lines
  in the freeze window; shutdown at 18:48:24 IST completed
  gracefully (power button) — kernel responsive, compositor not.
- Game: Cyberpunk 2077 via Lutris (spawn.log).
- Config: liquid glass OFF (backdrop_blur default 0.0, presets
  commented out) — backdrop snapshot capture is not the path.

## Root cause

`capture_window_texture` (close-snapshot cache, udev.rs) ends with
`let _ = sync.wait();` — an **unbounded** fence wait on the main
thread, run for every window (throttled to 100 ms since
BUG-2026-12-08-DMABUF-RETRY-STORM, but still per-window during
gameplay). The capture renders the game's current dmabuf surface
tree offscreen; the fence it waits on is the game's presentation
fence. A game presenting at fullscreen waits for the compositor's
frame callback before signalling its next fence — and the
compositor cannot send frame callbacks while its main thread is
blocked in `sync.wait()`. Deadlock: total freeze within ~1 s of
the fullscreen map, exactly as logged. (On the stale /usr/bin
build from 00:21 the capture additionally ran on *every* commit,
no throttle.)

The sibling backdrop-snapshot function already documents the
correct pattern: "No fence wait: snapshot and composite are
submitted on the same GL context in one frame, so ordering is
guaranteed. The sync point just needs to live until the block
ends." The cached texture is only ever sampled by later draws on
that same context, so the wait buys nothing but the stall.

## Fix

- Drop the unbounded wait in `capture_window_texture`; keep the
  sync point alive to block end (same pattern as the backdrop
  snapshot above it).
- Skip close-snapshot captures for fullscreen windows entirely
  (`close_capture_wanted` gate at both capture call sites): a
  1080p offscreen re-render every 100 ms buys a close fade nobody
  sees mid-game, and fullscreen is precisely the workload that
  deadlocks.

## Verify

- Unit: `close_capture_skips_fullscreen` truth table; existing
  throttle tests stay green; full suite + clippy baseline.
- Operator UAT: rebuild current branch, relaunch the same game
  from a TTY session; expect no freeze (worst case: brief hitch
  on first frames). Also note /usr/bin/eswm is stale (Dec 8
  00:21, pre-dmabuf-fix) — install a fresh build.

## Follow-up (2026-12-08, fresh binary froze again)

Rebuilt branch (wait removed, fullscreen captures skipped) and
relaunched the same game: froze again ~5 s after the fullscreen
map (18:55:53 IST), log stops mid-activity, no kernel GPU errors,
power-button shutdown clean. So the capture wait was not the (only)
blocker. Remaining suspects on the first-frames path:

- `surface_buffer_import_bad` probe: `import_dmabuf` per frame per
  surface (successes never cached) — probe + smithay's own import
  both touch the game's dmabuf buffers at commit rate.
- smithay texture bind sync (`WaitSync(TIMEOUT_IGNORED)` in
  `wait_for_syncpoint`/`update_read`) behind an uncapped game's
  GPU queue.

Diagnostics added: probe results cached (good and bad), slow-probe
(>5 ms) warnings, pointer lock/unlock logs. Next freeze log tail
pinpoints the blocking call.

## Follow-up 2 (2026-12-08, froze again on the capture-fixed binary)

Fresh build (18:55:27) froze at the same place: fullscreen map
18:55:53, log stops; no lock line, no slow-probe line (both would
print only on return from the blocking call — the block is IN the
first import or before it), no kernel errors. Prime remaining
suspect: implicit-sync deadlock importing Wine/Vulkan dmabuf on
NVIDIA without `linux-drm-syncobj-v1` (Hyprland advertises it;
eswm did not). Fix: wire smithay `DrmSyncobjState` +
commit-time `DrmSyncPointBlocker` so a surface's buffer only
becomes current after its acquire fence signals — the import
path then never waits on an unsignaled implicit fence.

## Follow-up 2 fix (2026-12-08)

Wired smithay `DrmSyncobjState` (explicit sync,
`linux-drm-syncobj-v1`): constructed at udev init on the primary
render node when the device supports syncobj eventfds, commit-time
`DrmSyncPointBlocker` via `arm_syncobj_blocker` so a surface's
buffer only becomes current after its acquire fence signals.
Global advertised test + full suite green (497). Operator UAT:
rebuild, relaunch the same game from TTY — expect no freeze;
slow-probe/lock logs from the previous round remain as tripwires.

## Operator UAT (2026-12-10)

Operator relaunched the game on the fixed build from the TTY
session and reported everything working; the freeze did not
recur. Recorded PASS_OPERATOR in the e24 close-out batch
(specs/verifications/uat-2026-12-10-e24-closeout-live-drm.md row D1).
