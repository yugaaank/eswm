# BUG-2026-12-08-DMABUF-RETRY-STORM: unimportable buffers retried every frame; capture fences stall gameplay

## Report (operator logs, sessions of 2026-12-07 evening)

1. Previous session: `Failed to create EGLImage from the buffer`
   **26,650 times** — one surface (window 8, a game/splash dmabuf
   surface) failed import every frame for ~7 minutes: invisible
   surface, log spam (18MB log), wasted GPU/CPU per frame.
2. Current session: `loop blocked 229 ms` + `flip stuck 242/446 ms`
   during gaming at 20:37–20:38, with zero import failures.

## Root causes

1. **Import retry storm:** smithay re-attempts dmabuf→EGLImage
   import on every render of a surface whose buffer format/modifier
   negotiation failed once (e.g. Vulkan clients on multi-GPU
   NVIDIA/Intel setups picking modifiers our EGL cannot import).
   Nothing in eswm remembers the failure.
2. **Capture fence stalls:** `capture_window_texture` (close-
   snapshot cache) ran on *every commit* of every window —
   during gameplay that is a full-res offscreen render +
   `sync.wait()` fence stall per frame. The shared backdrop
   snapshot refresh has the same shape (re-render + 2 blur passes
   on every `BackdropKey` change; an animating window below the
   game retriggers it constantly).

## Fix

- Probe each new dmabuf buffer once with `import_dmabuf`; remember
  failures per (surface, buffer) and skip that surface tree until
  the buffer changes. Log once per bad buffer.
- Throttle capture: `window_capture_due` — immediate on size
  change, otherwise at most every 100ms per window (close-snapshot
  staleness ≤100ms is invisible in a 150ms fade).
- Throttle shared snapshot refresh: `backdrop_refresh_due` —
  at most every 100ms; stale snapshot reused between refreshes
  (frost lags ≤100ms, imperceptible).

## Verify

- Pure tests for both throttle decisions.
- Operator: relaunch the same game; log must show at most one
  import-failure warn per bad buffer and no flip-stuck storms
  during gameplay.

## Resolution (2026-12-08)

- `surface_buffer_import_bad` probes each new dmabuf buffer once
  via `import_dmabuf`; failures cached per (surface, buffer) in
  `UdevData::dmabuf_bad_buffers` and the surface tree skipped
  until the buffer changes (one warn per bad buffer).
- `window_capture_due` / `backdrop_refresh_due` throttle
  close-snapshot capture and shared/per-window/xray backdrop
  refreshes to one per 100ms (size changes still immediate).
- Tests: `window_capture_throttle_decision`,
  `backdrop_refresh_throttle_decision`; full suite 482 green,
  clippy at 4-warning baseline. Live UAT pending operator
  (same game relaunch; expect ≤1 import warn per bad buffer).
