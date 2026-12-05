# e17s01 — Wlr foreign toplevel manager: protocol, global and list sync

**id:** e17s01
**title:** Wlr foreign toplevel manager: protocol, global and list sync
**type:** feat
**risk:** P1
**context:** domain
**maturity:** 3 (Countable)
**bcps:** 5
**delta:** ADDED
**status:** completed

## 1. Summary

Advertise `zwlr_foreign_toplevel_manager_v1` (version 3) and keep every
bound wlr client’s toplevel list in sync with the WM window set:
initial replay on bind, then diffs (open / title / app_id / state /
closed) batched with `done`.

## 2. Problem

smithay 0.7 ships only `ext_foreign_toplevel_list_v1` — read-only in
v1, and Quickshell 0.3.1 does not bind it. wlr-native taskbars
(Quickshell ToplevelManager, waybar wlr taskbar) speak the wlr
variant; without it they see no windows at all.

## 3. Goal

- Vendored protocol XML + generated server bindings, no build.rs.
- A manager global whose bind replays all open toplevels.
- A per-tick diff sync so lists stay live with zero idle traffic.
- Version-correct events: fullscreen bit only on v2+ resources.

## 4. Users

- Quickshell/waybar operators: a taskbar that lists eswm windows.
- Future e17s02: the handle objects created here take requests.

## 5. Scope

- `protocols/wlr-foreign-toplevel-management-unstable-v1.xml` vendored
  verbatim (license header intact).
- `wayland-scanner` direct dependency at the locked 0.31.11;
  `generate_server_code!` (+ `#[cfg(test)] generate_client_code!`).
- `src/foreign_toplevel.rs`: `ForeignToplevelState`, snapshot + diff +
  sync, `GlobalDispatch` bind replay, manager `stop` handling.
- `State` field + constructor wiring; snapshot built from `wm` in
  `main.rs`; sync called from `flush_events` before its early return.

## 6. Out of scope

- Handle requests (activate/close/presentation): e17s02.
- The v3 `parent` event: never sent (no toplevel parentage tracked).
- ext_foreign_toplevel_list_v1, esctl/IPC changes, Tacit changes.

## 7. Dependencies

- wayland-scanner 0.31.11 proc macros (`generate_server_code!` /
  `generate_client_code!`, verified in the locked crate) — already
  transitive via smithay; promoting to a direct dep adds no new download.
- smithay 0.7 dispatch idioms (`GlobalDispatch::bind`, `DataInit`,
  `Client::create_resource`) as used by its ext list module — API
  usage, reimplemented for the wlr types.
- Existing fixture stack in `main.rs` tests (`new_state`,
  `wayland_client::Connection::from_socket`, registry probe,
  session-lock handshake) for global/bind integration tests.

## 8. Zoom-out

- **`src/foreign_toplevel.rs` (new)** — purpose: own manager instances,
  handle resources and the entry/snapshot diff. Callers: `main.rs`
  (`State`, `flush_events`). Contracts: closed handles receive
  `closed` exactly once and become inert; `done` follows each handle’s
  change batch; no event is sent on a resource below its version gate.
- **`State` (`main.rs`)** — purpose: compositor-wide state. Contracts:
  sync is read-only over `wm` in this story; silence when unchanged.

## 9. Requirements

#### ADDED: The manager global exists and replays the list
Binding `zwlr_foreign_toplevel_manager_v1` (max version 3) yields, for
every open toplevel, a `toplevel` event followed on the handle by
`title`, `app_id`, `state` and `done`.

#### ADDED: Live diffs with done batching
New windows produce `toplevel` + initial events + `done`; title/app_id
changes produce the changed event(s) + `done`; state changes produce
`state` + `done`; removed windows produce `closed` once. Unchanged
ticks send nothing.

#### ADDED: Version gating
The fullscreen bit (value 3, since v2) is included in `state` events
only on handle resources bound at version ≥ 2. The `parent` event
(since v3) is never sent.

## 10. Reason for depth

The snapshot→diff→ops step is pure and separately testable because the
resource-sending half needs real Wayland clients to observe. Without
the split, sync correctness could only be checked end-to-end per
change — slow and blind to which gate failed.

## 11. Design

`src/foreign_toplevel.rs`:

- `protocol` module: `generate_server_code!` on the vendored XML;
  `#[cfg(test)] client` module: `generate_client_code!` for fixtures.
- `ForeignSnapshot { id: WindowId, title, app_id, maximized,
  minimized, activated, fullscreen }` — built in `main.rs` from
  `wm` windows each tick (`activated` = `window.focused`).
- `state_mask(&ForeignSnapshot) -> u32` — bits 0..3 per the XML enum.
- `sync_diff(known: &BTreeMap<WindowId, EntrySnapshot>, snap:
  &[ForeignSnapshot]) -> Vec<SyncOp>` — pure; `EntrySnapshot` mirrors
  the last-sent title/app_id/mask per window.
- `ForeignToplevelState { global, dh, instances:
  Vec<ZwlrForeignToplevelManagerV1>, entries: BTreeMap<WindowId,
  HandleEntry> }`; `HandleEntry { resources:
  Vec<ZwlrForeignToplevelHandleV1>, sent: EntrySnapshot, closed:
  bool }`. Resource user data carries the `WindowId` for e17s02.
- `sync(&mut self, snapshot)`: prune dead instances/resources; apply
  `sync_diff` — create one handle resource per live instance per new
  window (at the instance’s version), send diffs, `done` per changed
  handle, `closed` + entry removal for vanished windows.
- `GlobalDispatch::bind`: register instance, replay existing entries
  through the same per-instance creation path.
- Manager `Dispatch` (in `main.rs`): `stop` → send `finished`
  (destructor event) and let `destroyed` prune the instance.

`flush_events` calls `state.foreign.sync(&snapshot)` first, then runs
its existing queue logic unchanged.

## 12. Steps

1. RED: registry-probe test `foreign_toplevel_global_is_advertised`
   → verify: `cargo test --bin eswm foreign_toplevel_global_is_advertised`
2. GREEN: vendor XML, add dep, protocol modules, state + global +
   bind tracking, `State` wiring → verify: t1 test + clippy
3. RED: pure tests `foreign_state_mask_maps_window_flags`,
   `foreign_sync_diff_covers_open_update_close` → verify:
   `cargo test --bin eswm foreign_sync_diff_covers_open_update_close`
4. GREEN: snapshot/mask/diff/sync + flush wiring → verify: t3 + clippy
5. RED: fixture test `foreign_bind_lists_existing_toplevels`
   (bind replay + live open arrives on sync) → verify:
   `cargo test --bin eswm foreign_bind_lists_existing_toplevels`
6. GREEN: bind replay + version gating + pruning until t5 passes →
   verify: t5 + clippy
7. README protocol note → verify: `grep -q zwlr_foreign_toplevel_manager_v1 README.md`
8. OPERATOR UAT per §18 → verify: `verify-script: … §18`
9. Full preflight → verify: `cargo clippy --all-targets && cargo test && cargo build`

## 13. Test plan

- Pure: mask mapping, diff truth table (open/update/close/no-op).
- Integration (fixture client, generated client bindings): global
  advertised; bind replays existing windows; sync delivers a new
  window live.
- Operator: real waybar/Quickshell list behavior (§18).

## 14. Risk

P1: new protocol surface, but read-only in this story — worst case is
a wrong/missing event, never WM corruption. Version gating and diff
batching are the named correctness hazards.

## 15. Security

None new: binding a public Wayland global exposes window titles/app_ids
to same-user wlr clients — the protocol’s purpose, same audience as the
existing event socket (0600, peer-checked). Requests are e17s02.
No new security findings are expected in affected paths.

## 16. Operational impact

One extra advertised global; clients that never bind it see no change.
Idle cost is one small snapshot diff per tick.

## 17. Acceptance Criteria

```gherkin
Feature: Wlr toplevel list
  Scenario: Bind replays open windows
    Given two windows are open
    When a client binds the manager
    Then it receives both handles with title, app_id, state and done

  Scenario: Live open and close
    Given a bound client
    When a window opens, then closes
    Then toplevel+initial events arrive for the open
    And closed arrives once for the close, with no idle traffic between

  Scenario: Version gating
    Given a client bound at version 1
    When a fullscreen window's state is sent
    Then the fullscreen bit is absent from its state events
```

## 18. Verification script (local, no CI)

Local (agent): RED/GREEN verify commands per §12; preflight;
`python3 scripts/spec-lint.py`. Operator (live DRM, VT only), rows
PENDING_OPERATOR until recorded:

| # | Check | Result |
|---|---|---|
| 1 | waybar wlr taskbar (or Quickshell ToplevelManager) lists all open windows with correct titles | PASS_OPERATOR |
| 2 | Opening/closing windows updates the list live without restarting the client | PASS_OPERATOR |
| 3 | Renaming a window (title change) updates the entry live | PASS_OPERATOR |
| 4 | Maximize/fullscreen from keyboard reflects in the client's window state | PASS_OPERATOR |

Closed 2026-12-06 on branch `e17-wlr-foreign-toplevel`: RED/GREEN pairs
`efac497`/`aee5af3` (vendor + codegen + global), `85c95cd`/`347cb11`
(diff sync), `2756770`/`d1633fc` (bind replay fixture), docs `0e44fd0`.
Preflight green: clippy `--all-targets` (baseline warnings only), 432
inline tests, build. The operator ran the live DRM session and
confirmed all four §18 rows (PASS_OPERATOR above); the agent records
the operator's report and claims no visual pass of its own.

## 19. Definition of done

- [x] XML vendored, bindings generated, global advertised at v3.
- [x] Bind replay + diff sync pass pure and fixture tests.
- [x] Fullscreen bit gated below v2; no parent events.
- [x] §18 operator rows recorded (PASS_OPERATOR or explicit N/A).
- [x] Preflight and spec-lint green.

## 20. References

- `specs/product/SCOPE_LATEST.yaml`
- `specs/IMPACT_LATEST.md`
- `protocols/wlr-foreign-toplevel-management-unstable-v1.xml`
- smithay 0.7 `src/wayland/foreign_toplevel_list/mod.rs` (API pattern)
- `specs/epics/e17-wlr-foreign-toplevel/e17s01-tasks.yaml`
