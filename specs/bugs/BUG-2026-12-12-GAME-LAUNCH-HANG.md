# BUG-2026-12-12-GAME-LAUNCH-HANG: system strictly hangs when a Lutris game starts

title: Laptop strict-hangs (forced power-off) as soon as a Wine game from Lutris starts in eswm
status: closed (live verification passed 2026-12-17)
severity: high
risk: pointer lock focus and warp behavior
scope: src/main.rs and src/udev.rs pointer constraints
reported_by: operator
date: "2026-12-12"

Security impact: MEDIUM. Local clients could freeze the compositor by requesting pointer lock.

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

## Diagnostic run 3 prep (2026-12-12, on main post-glass/vk merge)

No run-3 attempt yet (last Lutris launch in spawn.log: run 2,
01:29 IST). Code inspection this round:

- `arm_syncobj_blocker` exonerated: `is_signaled` check +
  `generate_blocker`, no wait anywhere in the commit prologue.
- Call order in `render_surface`: entry breadcrumb → per-device
  `cleanup_texture_cache` → renderer acquisition → backdrop
  capture (`render_elements_from_surface_tree` preps surfaces
  itself) → per-window probe/prep → `queue_frame`. Backdrop
  capture runs BEFORE the probe log points, so a block there is
  invisible to run-2 instrumentation. Game window as backdrop
  source requires `!focused && !eligible` — focused fullscreen
  is excluded, so H4 needs an unfocused/rival-surface trigger.
- Smithay cross-device copy contains unbounded `sync.wait()`
  (`dma_shadow_copy` existing-sync-point drain) — a wedged
  NVIDIA fence blocks forever with a silent kernel.

New breadcrumbs (warning >100 ms on return, INFO start throttled
1/s): `surface commit`, `toplevel registered on first commit`
(unthrottled, rare), `renderer acquire start` + slow warn,
`backdrop capture start` + slow warns (snapshot, blur passes).
Built 23:48, 522 tests green.

Ranked hypotheses + falsification (last log line before hang):

1. **H1 cleanup blocks** — entry + `GPU cleanup start`
   node=57985 last, no slow warn.
2. **H2 renderer acquisition blocks** — cleanup starts continue,
   `renderer acquire start` last.
3. **H3 commit chain blocks** — `surface commit` last, no render
   entry after; `toplevel registered` splits register vs later.
4. **H4 backdrop capture blocks** — `backdrop capture start`
   last, no snapshot slow warn.
5. **H5 prep/copy fence wait** — `dmabuf probe start` for the
   game surface (node 57985) last, or acquire lines continue
   but no frame completes.

Run 3 protocol: restart eswm with the 23:48+ binary, Lutris →
Cyberpunk (plain wine) fullscreen as before. Smooth start =
timings bound the stall; hang = power-off, reboot, read the tail
of `~/.local/state/eswm/eswm.log` against the table above.

## Diagnostic run 3 (2026-12-12 23:52 IST) — hung again, render path exonerated

Identical repro on the run-3 breadcrumb binary (boot -1:
23:43:44–23:53:22 IST, orderly power-key shutdown, kernel
silent). Session log (`eswm.log.old`, starts 18:22:29Z) stops
dead at 18:23:08.598Z, 13.4 s before power-off, on
`xdg activation focused window 4` — immediately after window
4's fullscreen resize to 1920x1200, one completed Intel trial
(AR24 860x540), and registration.

Exonerated by breadcrumb order (all logged AFTER their sites):

- **H1 cleanup**: all four `GPU cleanup start` lines (incl.
  NVIDIA 57985) precede `renderer acquire start` — the loop
  returned.
- **H2 acquisition**: registration + trial + activation all
  follow acquire start.
- **H4 backdrop**: zero `backdrop capture start` in the whole
  session (never wanted in this bare session).
- **H5 render-internal prep**: no `render_surface entry` in
  the 13.4 s of silence though it logs every ~1 s when the loop
  reaches render — the loop never got there.

Block is in the dispatch batch AFTER the activation handler
(its last statement is the log line): the game client's next
requests (old-buffer destroys → new create_immed → commit)
never produce a commit-done/trial-start/import-entered line.

### Session metrics across runs (journal, 2026-12-12)

Machine: 15 GiB RAM, RTX 2050 (4 GiB VRAM). No sar/atop on this
system, so no per-second history exists; systemd session-scope
summaries + kernel logs are the record:

| Run | Boot wall | Session CPU consumed | Memory peak | Swap peak |
|---|---|---|---|---|
| 1 (01:19 IST) | 18m44s | 6m54s (~37% of a core) | 12.9G | 22.6M |
| 2 (01:29 IST) | 9m19s | 6m56s (~74%) | 12.8G | — |
| 3 (23:52 IST) | 9m23s | 3m52s (~41%) | 12.4G | — |

Zero `memory pressure` / allocation-stall / OOM / Xid / hung-task
lines in all three boots; final-minute kernel silence until the
orderly power-key shutdown. Render stats in run 3 stayed healthy
(0.7–1.7 ms avg) to the last tick before the stop. RAM is high
(~82% at peak, game+Lutris+eswm) but reclaim is not stalling —
the pressure that matters is driver/VRAM-side (4 GiB card), which
leaves no kernel trace. Aggregates include the game's own launch
load, so CPU% does not isolate eswm's thread.

## Diagnostic run 4 prep (2026-12-12, binary built 23:56)

Prime suspect: **foreign wl_buffer destroy drop**. On
fullscreen resize the client destroys old swapchain buffers;
smithay drops each `Dmabuf` + cached `GlesTexture` right after
`BufferHandler::buffer_destroyed` (a no-op in eswm) returns —
`glDeleteTextures`/`eglDestroyImage` on the NVIDIA context,
unlogged, under launch VRAM pressure.

Operator observation (2026-12-12, post-run-3): the hang hits
as soon as the game window opens — the window appears not
fully opaque/complete — and the laptop fan slowly ramps up.
Fan ramp means sustained active work (driver userspace
fence-wait spin, or a destroy/create dispatch flood from
swapchain recreation), not a sleeping D-state thread.
Run-4 falsification adds: dense `dmabuf buffer destroyed` /
`dmabuf import entered` lines (timestamps milliseconds apart)
= client flood starving the loop; a single foreign destroy
entry then silence = the drop itself spins in the driver.

Breadcrumbs added: `dmabuf buffer destroyed` on handler entry
(foreign node unthrottled, primary throttled 1/s; format/size/
node logged), `dmabuf import entered` at handler top
(unthrottled), `surface commit done` at `commit_inner` exit
(per-surface 1/s, first commit logs immediately).

Falsification for run 4:

- Foreign `dmabuf buffer destroyed` last line → the drop after
  the handler blocks (fix: defer/queue foreign texture drops
  off the dispatch thread).
- `surface commit` without `surface commit done` → inside
  `commit_inner`.
- Commit done present, no `dmabuf import entered` → block in
  an intervening dispatch item (destroy/ack/attach handlers).
- `dmabuf import entered` last → back inside trial import
  (would contradict runs 2–3 absence).

## Diagnostic run 4 (2026-12-13 00:03 IST, windowed) — hung again, dispatch narrowed

Windowed launch (UserSettings WindowMode=Windowed) hung
identically as soon as the game window opened — fullscreen
resize is NOT required. No fan ramp this time (sleeping wait,
not spin). Boot -1 ended 00:07:04 orderly.

Findings from `eswm.log.old` (starts 18:33:52Z):

- Game window 6 registered 18:36:46.986Z, activation focused
  it .991593Z. First oversized commit (1920x1280 SHM buffer vs
  1190x789 target) at .201660Z **returned** — `surface commit
  done` @42 at .255539Z after `apply_layout`.
- Second oversized commit at .774646Z: log stops dead. Its
  exit line is throttle-suppressed (<1 s after the first), so
  commit_inner return is unproven — but no render entry in
  the ~16 s to power-off proves the loop never left dispatch.
- NO `dmabuf import entered` for any 1920x1280 buffer in the
  whole session: the game presents via **wl_shm**, never
  dmabuf (Wine wayland driver fallback vs eswm's Intel-only
  dmabuf device). Foreign-destroy-drop suspect is dead for
  the game path (its destroys are SHM, unlogged, no GL).
- Only 6 buffer destroys logged all session (1/s throttle,
  primary node) — no destroy activity near the stop.

Remaining suspects in post-commit dispatch: `apply_layout`
(dock_entries mutex shared with Lua frontends — a futex wait
sleeps silently, no fan, no kernel trace: fits run 4 exactly),
per-client flush inside `dispatch_clients`, or an unlogged
handler between commit and next render.

## Diagnostic run 5 prep (2026-12-13, binary built 00:11)

Watchdogs (warn >100 ms on return, start lines throttled 1/s):
`slow wayland dispatch` around `dispatch_clients` in the
Generic source callback (udev.rs), `slow dock_entries lock in
apply_layout` + `slow apply_layout` (main.rs), `slow surface
commit` at commit_inner exit. Falsification: dispatch-start
last + no slow warn = never returned (flush or handler);
dock-lock warn absent + apply_layout warn present = inside
layout past the lock; slow-commit warn = commit_inner itself
took the stall and recovered (timings bound it).

## Diagnostic run 5 (2026-12-13 00:12 IST) — commit returned, then silence

Windowed again, hung again (boot -1 ended 00:13:50 orderly).
Log stops at 18:42:43.548Z: second oversized SHM commit
**returned** (`surface commit done` +0.2 ms, no slow warns
anywhere — dispatch, dock lock, apply_layout, commit all
fast). Only the uninstrumented loop steps remained:
`flush_clients` (exonerated: backend `send_msg` uses
`MSG_DONTWAIT`) and next tick's `flush_events`.

## Run 6 (2026-12-13 00:28 IST) — broadcast fix exonerated; block inside commit

Fix binary confirmed running (subscribers non-blocking).
Windowed launch hung identically: first oversized commit
returned + rendered; log stops after SECOND oversized
commit's resend line (18:58:31.930Z), before its exit —
inside `commit_inner` past the resend log, i.e. the
synchronous `apply_layout` call (or commit tail). No slow
warns (dispatch/dock-lock/commit durations all fast when
they return). Boot -1 (00:14:03–00:28:36) orderly power-off.

### Side fix kept (real defect, not this hang)

`EventBus::broadcast` blocking `writeln!` to blocking
subscriber sockets on the compositor thread was a genuine
freeze hazard (regression test timeouts pre-fix, passes
post-fix; subscribers now non-blocking + WouldBlock-tolerant).
Run 6 proves it was not the game-launch blocker. Kept as
hardening.

### Reference comparison (Hyprland + cosmic-comp, local trees)

- Hyprland: never re-configures on size-mismatched commit;
  accepts buffer, squishes oversized at render. Configure
  sent at layout time, deferred to idle (`doLaterLock`),
  never synchronously inside commit handling. No mutex held
  across commit processing.
- cosmic-comp: same — no mismatch re-configure in commit
  chain; oversized SHM accepted and drawn at buffer size.
  Configure only from layout/focus/resize/map paths. Code
  comments explicitly drop locks before `set_focus`.
- Esme was the outlier: synchronous `apply_layout`
  (dock cache + per-window `send_pending_configure` +
  `update_keyboard_focus`) inside `commit_inner` on every
  oversized/undersized/no-buffer commit (budget 3, 100 ms
  pacing). All smithay sub-steps inspect as enqueue-only,
  so the exact sleeper inside that call during Wine's
  launch burst remains unproven — but it is the only
  reference-divergent synchronous work in the handler.

## Fix (in tree, run-7 candidate)

- Size-resend branches in `commit_inner` no longer call
  `apply_layout` synchronously: they set `layout_due`, and
  the main loop drains it before dispatch (outside any
  handler) — Hyprland's deferred-configure shape. Budget,
  pacing, logs, and fill-scale recording unchanged.
- Broadcast hardening above kept.
- Run-7 segment markers inside `apply_layout` retained for
  the confirmation run; removal follows operator PASS
  (round-9 pattern). If run 7 still hangs, markers name the
  segment in loop context.

## Diagnostic run 7 (2026-12-13 00:46 IST) — apply_layout innocent, block downstream

Windowed, hung again (boot -1 ended 00:47:26 orderly, kernel
silent incl. i915). Log stops 19:17:12.699Z. Deferral proven:
both deferred `apply_layout` runs complete ALL segments in
<1 ms in loop context (enter→decoration→dock lock→configures
→focus), commit#2 returns, render#2 begins (entry throttle-
suppressed from there). Zero slow warns all session; render
stats healthy (1–2 ms) to 1.5 s before the stop. Block is in
a loop step after commit#2 with no surviving marker:
`flush_events` (snapshot syncs / broadcast fixed / Lua hooks
empty — all inspect clean), next dispatch batch remainder,
`flush_clients` (MSG_DONTWAIT), or render#2 prep/queue
frame (throttle-blind zone).

## Diagnostic run 8 prep (2026-12-13, binary built 00:51)

Step markers (1/s pair): `tick flush_events done` /
`tick dispatch+flush done`; warns: `slow queue_frame`
(>100 ms), `slow surface prep` per window (>100 ms, both
bands). Discrimination: flush_events-done absent = stuck in
flush_events; dispatch+flush-done absent = stuck in
dispatch/flush_clients; both present + no render progress =
prep/queue (warn names it if it ever returns).

## Diagnostic run 8 (2026-12-13 00:52 IST) — block at flush_events/dispatch boundary

Windowed, hung again (boot -1 ended 00:53:43 orderly). Last
complete tick pair: flush_events done 19:23:07.737Z →
dispatch+flush done .824863Z (oversized#2 inside) → deferred
apply_layout .826614–.826795Z (all segments, <1 ms) → silence.
Zero slow warns all session (dispatch/queue/prep/commit all
<100 ms when they return). The shared 1 s tick throttle makes
flush_events vs next-dispatch indistinguishable from logs
alone: both inspect clean (broadcast non-blocking since run 6,
hooks empty, syncs enqueue-only, flush MSG_DONTWAIT).

## Next evidence: SysRq kernel stack (no new code)

During the freeze the kernel still answers SysRq input.
Operator: `sudo sysctl -w kernel.sysrq=1` before launch
(current mask 16 lacks the keyboard bit), restart eswm is NOT
needed (run-8 binary already running), launch Cyberpunk
windowed, and on freeze press Alt+SysRq+T (stack dump to
journal, kernel-level, works while compositor is stuck),
wait ~5 s, then Alt+SysRq+O to reboot. Post-reboot:
`journalctl -b -1` eswm thread stack names the wait
(futex = lock deadlock, ioctl/wait = driver, pipe write =
socket) in one shot. Fallback if SysRq combo unreachable:
run 9 with per-step unthrottled markers.

## Diagnostic run 9 (2026-12-13 00:54 IST) — SysRq-T fired, no stacks captured

Operator enabled `kernel.sysrq=1` (00:57:25), launched
windowed, froze, Alt+SysRq+T at 00:58:29 — dump fired in
journal. But it contains only per-CPU runnable-task tables:
eswm's main thread is absent from every runnable list
(blocked ✓), its GL threads (eswm:sh0/gdrv0) idle in S, and
NO per-task call traces survived (sched-debug flood /
printk ratelimit dropped them). Session peak again 12.5G.
Next freeze: Alt+SysRq+W (show-blocked-tasks) instead —
blocked-only stacks, far less output, survives ratelimit.
Empty W for eswm = S-state (futex/lock) wait, itself a
valid discriminator vs D-state ioctl/write.

## 5. Verify

- `cargo test` 523 passed incl. stalled-subscriber regression.
- Operator SysRq-W capture on next hang; fix follows stack.

## December 17 diagnostic plan

The journal missed 27,271 kernel messages at 00:58:30 on December 13.
No main-thread stack survived. The underlying cause remains open.

1. Test that a stalled heartbeat triggers once, rearms after recovery and stops on disconnect. Verify with `cargo test watchdog`.
2. Feed the watchdog from the existing 500 ms calloop timer. After five seconds of silence, sync a private report with the main task's wait channel, syscall, stack and GPU information. Bound external probes and grant ptrace access only to the stack helper.
3. Verify with an isolated stalled test process using `cargo test watchdog::tests::capture_stall -- --ignored`. Run preflight. No live DRM launch.

## December 17 verified cause and regression plan

stall-1797522397-706247.log frames 0–6 show a futex wait in
PrivateSurfaceData::lock_user_data from window_id_of inside
focus_window_for_surface while with_pointer_constraint holds that surface.
Any local Wayland client requesting pointer lock can stall the session.

Replace the direct focus helper call in pointer_lock_focuses_its_window
with a real lock request. Verify timeout before the change. Return local
warp coordinates from constraint callbacks, then resolve surface coordinates,
focus and logging outside the lock. Cover both initial lock and motion.
Verify the same test completes with keyboard focus on the game, then preflight.

The protocol test timed out after 4 seconds before the patch and passed in
0.01 seconds afterward. Clippy and both builds succeeded. The suite passed
557 tests with 3 ignored. Live game verification remains pending.

## December 17 live launch and focus follow-up

Window 4 locked the pointer successfully at 15:51:17 UTC. Rendering continued.
Alt+Tab selected windows 2 and 4 while keyboard focus stayed on 5.
The unconditional lock guard in update_keyboard_focus prevents handoff,
and motion can reactivate a background lock. Extend the Wayland lock test
to switch to Alpha and assert keyboard handoff, cleared capture and inactive
constraint. Release on focus loss and only resume capture for focused games.

## December 17 live verification

The extended test failed before the focus fix and passed afterward. On
the patched DRM build, Alt+Tab moved keyboard focus from window 4 to
window 2 and back. The operator confirmed game launch, window switching
and touchpad input all worked. No new watchdog stall report appeared.
