---
bug_id: BUG-2026-12-12-HELIUM-TEARING
status: closed (operator UAT PASS 2026-12-12)
severity: medium
priority: p2
scope: rendering
title: Helium tears after a while under eswm (foreign-GPU dmabuf hollow imports + panicdbg spam)
---

# BUG-2026-12-12-HELIUM-TEARING — Helium tears after a while under eswm

**Status:** closed — operator UAT PASS 2026-12-12 (pixelation gone
after round-3 gate removal + render-node override with trailing
newline, full Helium restart)
**Discovered:** session log `~/.local/state/eswm/eswm.log`, eswm session
2026-12-12 01:41–09:21 IST (20:11Z–03:51Z). Operator confirms clean under
Hyprland on the same machine and flags file, so the defect is eswm-side.
**Security impact: NONE.** Local rendering path; no trust boundary crossed.

## Symptoms

Helium starts screen tearing "after a bit" under eswm: smooth at launch,
torn/stale rendering once video or heavy scrolling engages. No tearing
under Hyprland with identical `~/.config/helium-browser-flags.conf`.

## Log evidence (last session)

- UI buffers on Intel import cleanly (XR24/AR24, modifier
  `0x100000000000008` = Intel Y_TILED_GEN12_RC_CCS_CC): 28 trial verdicts
  on renderD128, 162 probe starts on node 57984 in the final hour.
- Video/subsurface buffers land on NVIDIA (modifier vendor 0x03,
  e.g. AB24 `0x300000000606014` 1908x1149): 103 probe starts on node
  57985 in the final hour, 0 probe failures (hollow success), but
  10,726x `Failed to import surface` + 10,831x EGL `BAD_MATCH` at draw
  time (03:36Z–03:51Z, exactly the Helium foreground window).
- 743,488 `panicdbg` INFO lines (src/main.rs commit path): arrange +
  send_configure to every layer surface per commit. Input-to-present
  median 336 ms, worst 93.7 s; flip 186 ms warn. Log file 93 MB.

## Root cause (verified by code inspection)

1. **Hollow foreign imports.** Smithay 0.7 `GlesRenderer::import_dmabuf`
   succeeds when `eglCreateImageKHR` succeeds, but
   `glEGLImageTargetTexture2DOES` failure is never checked
   (gles/mod.rs `import_egl_image`). The eswm trial in `dmabuf_imported`
   therefore assigns the NVIDIA node to buffers whose texture is a
   ghost. At draw time, smithay's cross-device `texture_copy` reads the
   source back through a TEXTURE_2D framebuffer, which external
   (non-renderable) textures cannot satisfy — prep fails every frame.
   Under Hyprland the same buffers either stay on the primary device
   (Vulkan renderer imports natively) or copy correctly.
2. **panicdbg storm.** Per-commit INFO logging plus configure-all-layers
   work on the main thread starves the render loop as the session ages.

Ruled out: refresh mismatch (60 Hz panel in both compositors), kernel
GPU errors (clean journal), compositor crash (keybind quit), and the
`--disable-gpu-vsync` flag alone (tearing absent under Hyprland with
the same flag; flag removal remains a user-side option).

## Fix (in tree)

- `dmabuf_trial_trusted` (src/udev.rs): a foreign-GPU trial success is
  trusted only when the format is in that renderer's
  `Bind::supported_formats` (renderable/copyable); primary-device
  success always trusted; unknown renderability keeps legacy accept.
  Untrusted-everywhere buffers hit the existing terminal
  `notifier.failed()`, sending the client to its SHM fallback with
  pixels intact instead of torn GL frames. Unit-tested truth table.
- Removed all 8 `panicdbg` INFO lines from src/main.rs (logic unchanged).

## Round 2/3 update (2026-12-12 afternoon, live eswm session)

- **Round 1 gate too weak:** trusted NVIDIA-renderable AB24, still
  failed landing on Intel every frame (618x `BAD_MATCH` in 2 min at
  13:57 IST; the black pixelated structures).
- **Round 2 gate fatal:** tightened to require the exact format on
  the scanout device too; untrusted buffers hit `notifier.failed()`.
  Smithay's `failed()` on an `Import::Infallible` (create_immed)
  buffer post-errors `InvalidWlBuffer` — "Failure causes client
  death" (`smithay-0.7.0/src/wayland/dmabuf/mod.rs`). Chromium
  creates via create_immed, so Helium aborted on launch
  (`libwayland: [destroyed object]: error 7: create_immed failed and
  produced an invalid wl_buffer`, trace trap, 13:59:30.991 IST —
  the same millisecond as eswm's third
  `dmabuf unimportable on every GPU; rejecting buffer` for
  AB24 1222x831 mod 216172782120099860). No public smithay API
  distinguishes create/create_immed in the handler, so a
  manufactured `failed()` is never safe here.
- **v3 hypothesis disproven:** live `wayland-info` under eswm shows
  `zwp_linux_dmabuf_v1` version 5, main device renderD128 (Intel),
  main + scanout tranches on Intel. Advertising is correct;
  Chromium still allocates NVIDIA Vulkan/GL buffers (allocation-side
  device choice, unaffected by tranches).
- **Round 3 fix:** trust gate removed; trial verdict is the real
  import again (terminal `failed()` only when every device's real
  import fails, pre-existing behavior). Helium pinned to Intel via
  `--render-node-override=/dev/dri/renderD128` in
  `~/.config/helium-browser-flags.conf` (round-9 proven: zero
  foreign buffers). Plain launches without the override keep the
  pre-Dec-12 limitation (hollow foreign imports can tear at draw
  time) but no longer crash on launch.
- **Round 3a (first UAT attempt):** override never reached Chromium
  — the flags file lacked a trailing newline, so the wrapper's
  `while read` loop dropped the last line; GPU process self-selected
  `--render-node-override=/dev/dri/renderD129`. Session log:
  0 unimportable (gate removal worked, Helium starts), but
  4,044x BAD_MATCH / 3,995x Failed to import surface in 5.5 min on
  NVIDIA AB24 buffers — pixelation reduced, not gone. Newline
  appended; wrapper read simulation now yields all 5 flags.

## Verify

- `cargo test` green (521 passed).
- Operator UAT in eswm: Helium with video 5+ min — success is smooth
  playback (SHM-backed video acceptable), zero `Failed to import
  surface` storm, log stays small, input latency back to single digits.
