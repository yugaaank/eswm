# e33s01 — Rate-limit GPU texture-cache cleanup

## Goal

Reduce compositor CPU time and driver-call churn on rendered frames without
allowing imported GPU textures to accumulate indefinitely.

## Evidence

`UdevData::render_surface` currently calls
`Renderer::cleanup_texture_cache()` for every GPU on every frame. The same
path already records cleanup calls taking longer than 100 ms, so this work is
not free and can directly extend frame time. The cleanup is reclamation work,
not a correctness operation that must run at refresh rate.

## Contract

- Run texture-cache cleanup at most once per 100 ms per `UdevData` instance.
- Always run the first cleanup opportunity immediately.
- Keep cleanup shared across outputs so a multi-output frame does not repeat
  the same maintenance work for each CRTC.
- Preserve the existing cleanup call and its error-tolerant behavior.
- Do not change texture ownership or cache eviction semantics.

## Verification

- Inline unit tests cover the first-call and interval boundary decisions.
- `cargo clippy --all-targets && cargo test && cargo build` must pass.
- Live DRM/perf capture remains operator-only because the project forbids
  taking the DRM/libseat backend from an existing Wayland/X11 session.

## Follow-up queue

After this low-risk guard lands, profile an idle desktop and an active glass
desktop from a local TTY. Use those captures to choose the next measured work:
scene-element reuse, output-precise invalidation, or backdrop allocation
reductions.
