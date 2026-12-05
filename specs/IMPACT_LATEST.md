# Impact — e17 wlr foreign toplevel manager

## Target

New protocol module `src/foreign_toplevel.rs` implementing
`zwlr_foreign_toplevel_manager_v1` from vendored XML
(`protocols/wlr-foreign-toplevel-management-unstable-v1.xml`,
wayland-scanner `generate_server_code!`): a manager global on `State`,
per-client handle resources synced by a per-tick diff of the WM window
set, and handle request dispatch (activate/close/presentation) in
e17s02. Supporting changes: `wayland-scanner` promoted to a direct
dependency at the already-locked 0.31.11.

## Dependents (additive; 4 files touched)

- `src/main.rs` — `State` gains the manager field (both constructors:
  real startup and `new_state` test fixture), the snapshot builder,
  one sync call inside `flush_events` (before its empty-queue early
  return so sync is diff-driven, not event-driven), and the
  `Dispatch` impls for manager/handle resources. Session-lock and
  layer handlers untouched.
- `src/wm.rs` — read-only consumption: `windows` iteration fields
  (title/app_id/mode.presentation/minimized/focused) plus existing
  mutators (`focus_window_or_restore`, `set_mode`, `toggle_minimize`)
  called by e17s02. No signature changes.
- `src/udev.rs` — none expected; close requests reuse the existing
  close-snapshot helper in `main.rs`, so animations behave as for
  titlebar closes.
- `Cargo.toml` / `Cargo.lock` — one direct dependency line
  (wayland-scanner 0.31, already locked transitively); no version
  churn intended (`cargo add` pinned, lock diff verified to be
  metadata-only for that edge).

## Affected Stories

- e17s01 (new): protocol vendor + codegen + global + list sync.
- e17s02 (new): handle requests + inert-closed-handle guarantees.
- e09s03 IPC event stream / e13s03 esctl: untouched; the manager is a
  parallel, independent consumer of the same WM state.
- e06 layer/input, e15 animations: untouched (close path reuses the
  snapshot helper, so presence animation still applies).

## Test Coverage

- Existing fixtures reused: `new_state`, `fixture_toplevel_client`,
  `fixture_pump_toplevel`, and the session-lock handshake pattern
  (real `wayland_client` Connection over a socket pair) cover bind +
  request round-trips without a GPU.
- New pure tests: sync diff truth table (open/update/close/no-op),
  state-mask mapping, presentation request routing, minimize toggle
  guard — all GPU-less and client-less.
- Gap: per-resource version gating (fullscreen bit below v2) and
  closed-handle inertness under a *real* disconnect churn can only be
  fully proven by a live client; mitigated by fixture tests binding
  at v1 and v3, plus operator UAT with waybar/Quickshell (§18 in both
  story specs).

## Risk: High

A new shared protocol surface (advertised global, versioned events,
client-driven requests mutating WM state) — the classic shared-API
blast radius. Mitigations: additive-only code (no existing behavior
changes), requests routed exclusively through existing WM APIs,
closed handles inert by construction (lookup-or-noop), version gating
at send time, and fixture + operator verification before merge.

## Recommended action

Proceed as two stories: e17s01 read path first (list sync provable by
fixture), e17s02 write path second (requests provable by fixture),
operator UAT with real wlr clients gating each story's close.
