# eswm tech stack and architecture map

Reason for existence: one page that answers "what is eswm built on and where
does each concern live" for a new contributor or an AI agent, with grep-able
proof that the constraints are present.

## Stack

| Layer | Choice | Why |
|---|---|---|
| Language / edition | Rust 2024 (`Cargo.toml: edition = "2024"`) | single binary, no runtime |
| Compositor framework | smithay 0.7 (`backend_egl`, `use_system_lib`) | DRM/KMS + input + render |
| Wayland server | wayland-server 0.31, wayland-protocols 0.32 | protocol globals |
| Config | mlua 0.12 with `lua54` (Lua 5.4) | Lua-only config, no JSON path |
| Session / DRM | libseat (logind or seatd) + libdrm/gbm | the only runtime backend; VT grab from a TTY |
| Serialization | serde/serde_json | control socket + event stream |
| Logging | tracing + tracing-subscriber | `RUST_LOG=eswm=...` |
| Tests | inline `#[cfg(test)]` in `src/*.rs` | 410 tests, no TTY needed |
| Specs | YAML under `specs/` + `scripts/spec-lint.py` | 43 task files, 14 epics |
| CI | GitHub Actions, Arch container (`.github/workflows/ci.yml`) | runs clippy + tests + spec-lint |

Never: hand-edit `Cargo.lock` (use `cargo add`/`cargo update`), add a JSON
config path, run the DRM backend inside an existing Wayland/X11 session, or
copy Pinnacle source/assets.

## Source modules

| File | Owns |
|---|---|
| `src/main.rs` | `State`, global registration, xdg/layer/seat/compositor/`ext_session_lock_v1` handlers, render entry, layout application |
| `src/udev.rs` | DRM/KMS + libinput backend, per-connector outputs, input dispatch, keybinds, frame scheduling, damage |
| `src/wm.rs` | `WindowManager`: outputs, workspaces, windows, tiling/floating placement, MRU focus history, window state |
| `src/anim.rs` | fixed 150 ms linear clock; presence (fade/scale/slide) and workspace-slide motions; render-only |
| `src/lua_state.rs` | `es` Lua API: `es.bind`, `es.bind_cmd`, `es.config`, `es.dsp.*`, `es.on` |
| `src/control.rs` | control socket `$XDG_RUNTIME_DIR/eswm-<display>.sock`, newline JSON |
| `src/ipc.rs` | hyprctl-compatible socket + `eswm-<display>.events.sock` NDJSON event stream (0600, subscribe-on-connect) |

## Wayland globals advertised

compositor, shm, viewporter, `zwlr_layer_shell_v1`, `zxdg_decoration_manager_v1`,
seat, data-device, primary-selection, `ext_data_control_manager_v1`,
`xdg_activation_v1`, `ext_session_lock_manager_v1`, xdg-shell, output/xdg-output.
Linux-dmabuf via smithay's EGL backend.

verify: `grep -c "State::new::<State>(dh)" src/main.rs` (expect 8)

## Runtime model

- One process, one Wayland display socket named `eswm-<name>`
  (default `eswm-test`), plus `eswm-<name>.sock` (control) and
  `eswm-<name>.events.sock` (events), both mode 0600 with live-peer refusal.
- DRM/libseat backend only. Run from a TTY; it grabs the VT. The virtual
  output exists for tests only (ADR-0002).
- Render loop: damage-tracked frames on the DRM compositor; animations request
  frames only while inside the 150 ms window; an empty frame during a live
  animation arms one bounded one-refresh wake so the clock advances.
- Input while session-locked is gated to lock surfaces only; unlock is
  confirmed only after every output presented a cleared frame.

## Window model

- `ClientMode { placement: Tiled|Floating, presentation: Normal|Maximized|Fullscreen }`,
  plus `mapped` (has buffer) separate from `minimized` (user-hidden).
- One global `focused: Option<WindowId>` with MRU `focus_history`.
- Closing the focused window restores focus via MRU preferring the closed
  window's workspace.

verify: `grep -c "focus_from_mru_preferring" src/wm.rs` (expect >= 2)

## Config surface

`es.config { ... }` keys are validated against `CONFIG_KEYS` in
`src/lua_state.rs` and applied atomically; a rejected value leaves the live
config untouched. Notable keys: `alt_tab_scope` (`workspace` default, `global`),
`wm_mode`, gaps, border/titlebar colors, `dock_height`, `keymap`, `touchpad`.

verify: `grep -n "alt_tab_scope" src/lua_state.rs | head -1`

## Specs and planning

`specs/state.yaml` is the runtime source of truth; epics live in
`specs/epics/eNN-*/` with one `-tasks.yaml` per story; `specs/release-plan.yaml`
and `specs/execution-status.yaml` track the release; `scripts/spec-lint.py`
validates the YAML (43 task files, 14 epics).

verify: `python3 scripts/spec-lint.py` prints `spec-lint: ok`
