# Impact — e15 Window and Workspace Animations

## Target

Visual-only animation layer for window and workspace transitions:

- New module `src/anim.rs`: fixed 150 ms linear clock, interpolation helpers,
  a pure `Animation` value and repaint-lifetime queries.
- New animation registry on `State` (`src/main.rs`) that drives extra frames.
- Presence, geometry and workspace call paths in `src/wm.rs`,
  `src/main.rs`, `src/udev.rs`, and their control/IPC/Lua callers.

This supersedes the e12 impact report; that report stays in git history.

## Zoom-out

- **`src/wm.rs`** — purpose: source of truth for windows, outputs, workspaces,
  layout and state transitions. Callers: `main.rs`, `udev.rs`, `control.rs`,
  `ipc.rs`, `lua_state.rs` and inline tests. Contracts: `target_rect` is the
  final geometry sent to clients; `arrange_output` owns tiled rects; `dirty`
  marks layout work; `focus_workspace`, `add_window`, `remove_window`,
  `toggle_maximized`, `toggle_fullscreen` and `toggle_minimize` are shared by
  keybind, control socket, IPC and Lua paths.
- **`src/main.rs`** — purpose: owns `State`, protocol handlers, `apply_layout`
  and `placed_windows`. Callers: `udev.rs`, tests, protocol callbacks.
  Contracts: `apply_layout` is the only path that sends xdg configures;
  `placed_windows` is the single render placement list; `redraw_needed` gates
  frame painting.
- **`src/udev.rs`** — purpose: DRM input and render execution. Callers: `main`
  (via `run_udev`) and the calloop event loop. Contracts: `render_surface`
  paints `placed_windows`; `frame_finish` schedules the next repaint only while
  `redraw_needed` is set; band order keeps cursor/lock/fullscreen/dock layering.
- **`src/control.rs`, `src/ipc.rs`, `src/lua_state.rs`** — purpose: external
  command, event and config surfaces. Callers: clients and `main.rs`.
  Contracts: existing command/event/Lua wire shapes must stay unchanged.

## Dependents (23 `arrange_output` call sites; 43 `redraw_needed` sites)

- `src/wm.rs:2479` — `arrange_output` and its 20+ internal/state callers own
  every tiled, maximized and fullscreen `target_rect`.
- `src/wm.rs:1587`, `2239` — `focus_workspace` and `focus_workspace_relative`
  are the workspace transition entry points.
- `src/wm.rs:1878`, `1947`, `2060`, `2049`, `2108`, `2154` — window open, close,
  maximize, fullscreen, minimize and restore.
- `src/main.rs:301` — `placed_windows` builds the render list; every visual
  animation must resolve before or inside this list.
- `src/main.rs:1737` — `apply_layout` is the client-configure boundary and must
  keep sending final geometry only.
- `src/udev.rs:3177` — `render_surface` is where animated visual rects, alpha
  and scale must affect pixels only.
- `src/udev.rs:3125`, `3137`, `4058` — frame scheduling must request extra
  frames while animations run and stop when they end.
- `src/control.rs:482`, `581`; `src/ipc.rs:199`, `210`, `214`;
  `src/udev.rs:2011`, `2775`; `src/lua_state.rs` — command/IPC/keybind/Lua
  callers reach the same state transitions.
- `src/wm.rs` hit-testing (`pointer_focus`, `window_at`,
  `tiled_split_rects`) reads `target_rect`; animation must not silently change
  input semantics.

## Affected Stories

- e15s01 — animation foundation: clock, interpolation, repaint query.
- e15s02 — window presence: open/close and minimize/restore.
- e15s03 — geometry transitions: maximize, fullscreen, tiled reflow.
- e15s04 — workspace switching.
- Prior contracts preserved: e05s04 (event-driven render loop), e08s02
  (layering and decorations), e09s01-s05 (state, outputs, IPC, Lua shapes),
  e10s01-s02 (floating resize and tiling splits), e13s01 (lock render band),
  e14 public docs and packaging.

## Test Coverage

- `src/udev.rs::tests::render_timer_delay*`, `should_render_truth_table`,
  `next_redraw_state*`, render-band-order tests — cover repaint scheduling and
  render z-order. Gap: no animation lifetime is represented yet.
- `src/wm.rs::tests::toggle_maximized_saves_and_restores_rect`,
  `toggle_maximized_restore_forces_size_configure`, tiling split and
  arrange-output tests — cover final geometry and client configure behavior.
  Gap: no visual interpolation contract exists yet.
- `src/main.rs::tests` — cover `placed_windows`, popups, event ordering and
  IPC/Lua shapes. Gap: no test pins animation-driven visual state separately
  from client geometry.
- `src/udev.rs` inline render tests — cover band order and lock rendering but
  not per-window alpha/scale. e15s02t7-t8 add that coverage.

## Risk: High

More than 10 callers across the WM, render loop, IPC, control and Lua paths
are affected, and animation lifetime touches the frame scheduler that previous
epics tuned for idle CPU and render stability.

## Recommended action

Proceed with tests first and keep every animation visual-only:

- Start each task RED against a named test, then GREEN.
- Never send intermediate rects to clients; `apply_layout` keeps final geometry.
- Keep input hit-testing, focus order, event order and IPC/Lua wire shapes
  unchanged; add regression tests for each claim.
- Use one fixed 150 ms linear constant and one registry that reports when more
  frames are needed.
- Operator verification of visual motion remains a live DRM task; automated
  tests prove timing, interpolation and state, not appearance.

No external package is proposed, so slopcheck is N/A.