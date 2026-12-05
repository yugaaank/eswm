# e17s02 — Wlr foreign toplevel requests: activate, close, presentation

**id:** e17s02
**title:** Wlr foreign toplevel requests: activate, close, presentation
**type:** feat
**risk:** P1
**context:** domain
**maturity:** 3 (Countable)
**bcps:** 5
**delta:** MODIFIED
**status:** completed

## 1. Summary

Handle requests from wlr clients: `activate` focuses (switching
workspace when needed), `close` closes through the existing
close-snapshot path, and set/unset maximized/minimized/fullscreen
route through existing WM methods — with closed handles inert.

## 2. Problem

e17s01 gives taskbars a correct read-only list. A taskbar that cannot
activate or close windows is a poster, not a taskbar: Quickshell
ToplevelManager’s core interactions are exactly these requests.

## 3. Goal

- `activate(seat)`: focus the window, restoring it if minimized and
  switching to its workspace/output focus as needed.
- `close`: same code path as a titlebar close (close snapshot plays).
- `set_/unset_maximized`, `set_/unset_minimized` (idempotent),
  `set_/unset_fullscreen` (v2+ resources only).
- `set_rectangle`: accepted, ignored (advisory hint by design).
- Any request on a closed/destroyed handle: no-op, never routed to a
  recycled WindowId, never a panic.

## 4. Users

- Quickshell/waybar operators clicking taskbar entries.
- The clients themselves, which assume requests are fire-and-forget.

## 5. Scope

- `mode_for_request` + minimize-guard pure helpers in
  `src/foreign_toplevel.rs`.
- `Dispatch<ZwlrForeignToplevelHandleV1>` impl for `State` in
  `main.rs` (requests need `wm` + close helper access).
- `destroy` request: prune the resource from its entry.

## 6. Out of scope

- Using the seat argument beyond accepting it: activation applies to
  the compositor seat focus policy as-is (the protocol gives no
  activation guarantee).
- `set_rectangle` effects (minimize-throw gestures etc.).
- The v3 `parent` event; ext variant; IPC/esctl changes.

## 7. Dependencies

- e17s01 (manager, entries, resource user-data WindowId).
- `wm::focus_window_or_restore`, `wm::set_mode` + `ClientMode`,
  `wm::toggle_minimize`, `close_window_with_close_snapshot` — all
  existing, verified by grep in `src/wm.rs` / `src/main.rs`.

## 8. Zoom-out

- **Handle `Dispatch` (`main.rs`)** — purpose: apply client intent to
  WM state. Callers: wayland-backend request delivery. Contracts:
  lookup-or-noop on entry existence; activation never unmaps others;
  presentation changes preserve placement.
- **`wm` mutators** — purpose: single owners of focus/mode/minimize
  transitions. Contracts: unchanged; this story only calls them.

## 9. Requirements

#### MODIFIED: Clients can drive windows through handles
**Before:** Handles are display-only objects created by sync (e17s01);
the protocol’s requests have no server-side effect.
**After:** activate/close/set-unset presentation requests mutate WM
state through the existing APIs above, and the next sync tick reports
the resulting state back with `state`/`done` (or `closed`).

#### ADDED: Closed handles are inert
Once a window’s entry is closed (sync sent `closed`), further requests
on its handle resources — including a second `close` — do nothing.

#### ADDED: Idempotent minimize, gated fullscreen
`set_minimized` on a minimized window (and `unset_minimized` on a
mapped one) changes nothing; fullscreen requests are honored only
from resources bound at version ≥ 2.

## 10. Reason for depth

`mode_for_request` is pure because presentation routing (preserve
placement, clear only the matching presentation) is exactly the kind
of small matrix that rots when buried in a dispatch match arm — and
the fixture tests then only need to prove dispatch reaches it.

## 11. Design

In `src/foreign_toplevel.rs`:

- `pub enum PresentationRequest { SetMaximized, UnsetMaximized,
  SetFullscreen, UnsetFullscreen }`
- `pub fn mode_for_request(mode: ClientMode, req:
  PresentationRequest) -> ClientMode` — set replaces presentation
  keeping placement; unset clears presentation only when it currently
  matches that presentation (a stray unset must not un-fullscreen a
  maximized window).
- `pub fn should_toggle_minimize(currently_minimized: bool,
  want_minimized: bool) -> bool` — `currently != want`.

In `main.rs`, `Dispatch<ZwlrForeignToplevelHandleV1, ForeignHandleData,
State>`:

- Resolve `data.id → entry` in `state.foreign` (the `State` foreign
  field accessor pattern from e17s01); absent/closed ⇒ return.
- `Activate { seat }` ⇒ `wm.focus_window_or_restore(id)`; if the
  window lives on another workspace, first switch via the same API
  the keybind path uses (`set_active_workspace`-family — exact call
  pinned during implementation against the fixture test).
- `Close` ⇒ `close_window_with_close_snapshot(state, id)` path.
- Presentation requests ⇒ `wm.set_mode(id, mode_for_request(...))`;
  fullscreen arms check `resource.version() >= 2`.
- Minimize arms ⇒ guarded `wm.toggle_minimize(id)`.
- `SetRectangle` ⇒ ignore. `Destroy` ⇒ prune resource from entry.

The next `flush_events` sync emits the resulting state/closed events;
no request handler sends foreign events itself.

## 12. Steps

1. RED: pure tests `foreign_mode_for_request_preserves_placement`,
   `foreign_minimize_guard_toggles_only_on_change` → verify:
   `cargo test --bin eswm foreign_mode_for_request_preserves_placement`
2. GREEN: helpers + Dispatch skeleton (activate, destroy prune,
   inert guard) → verify: t1 + clippy
3. RED: fixture tests `foreign_activate_request_switches_workspace_and_focuses`,
   `foreign_close_and_presentation_requests_apply` (incl. post-close
   no-op) → verify:
   `cargo test --bin eswm foreign_activate_request_switches_workspace_and_focuses`
4. GREEN: full routing (close snapshot, presentation, minimize,
   rectangle ignore, v2 gate) → verify: t3 + clippy
5. README requests note → verify: `grep -q set_rectangle README.md`
6. OPERATOR UAT per §18 → verify: `verify-script: … §18`
7. Full preflight → verify:
   `cargo clippy --all-targets && cargo test && cargo build`

## 13. Test plan

- Pure: mode routing matrix, minimize guard.
- Integration (fixture client, generated bindings): activate across
  workspaces, close, presentation set/unset, minimized idempotence,
  closed-handle no-ops — all asserting `wm` state.
- Operator: real Quickshell/waybar interactions (§18).

## 14. Risk

P1: client-driven WM mutation is the sharp end of the epic. Hazards:
routing to a stale window (mitigated by inert lookup), workspace
switch semantics differing from keybind focus (fixture test pins it),
and blind toggles (guarded). No protocol-version hazard beyond the
v2 fullscreen gate.

## 15. Security

Requests arrive from same-user Wayland clients that can already send
the same intents via keyboard focus paths (becoming a mapped toplevel
grants more). No new privilege boundary; malformed/foreign resources
are rejected by the backend’s type checks before dispatch.
No new security findings are expected in affected paths.

## 16. Operational impact

Taskbars gain working buttons; nothing changes for clients that bind
read-only. Close keeps the e15 close animation via the snapshot path.

## 17. Acceptance Criteria

```gherkin
Feature: Foreign toplevel requests
  Scenario: Activate across workspaces
    Given a window on workspace 2 while workspace 1 is active
    When the client sends activate on its handle
    Then workspace 2 is active and the window is focused

  Scenario: Presentation requests apply and revert
    Given a mapped tiled window
    When the client sets maximized, then unsets it
    Then the window maximizes, then returns to its prior mode

  Scenario: Closed handles are inert
    Given a handle whose window was closed
    When the client sends activate and close again
    Then nothing changes and nothing panics
```

## 18. Verification script (local, no CI)

Local (agent): RED/GREEN verifies per §12; preflight; spec-lint.
Operator (live DRM, VT only), rows PENDING_OPERATOR until recorded:

| # | Check | Result |
|---|---|---|
| 1 | Clicking a Quickshell/waybar taskbar entry activates its window, including across workspaces | PASS_OPERATOR |
| 2 | Taskbar close button closes the window (with the usual close animation) | PASS_OPERATOR |
| 3 | Taskbar maximize/minimize toggles take effect and the entry’s state follows | PASS_OPERATOR |
| 4 | Works at the client’s bound version (v1 Quickshell: no fullscreen claim needed; v2+ fullscreen request if the client offers it) | PASS_OPERATOR |

Closed 2026-12-06 on branch `e17-wlr-foreign-toplevel`: RED/GREEN pairs
`0f1a173`/`39a36ab` (routing helpers + activate/inert dispatch),
`7d98ddf`/`bc739a3` (close/presentation fixtures + routing), docs
`54b5449`. Preflight green: clippy `--all-targets` (baseline warnings
only), 436 inline tests, build. The operator ran the live DRM session
and confirmed all four §18 rows (PASS_OPERATOR above); the agent
records the operator's report and claims no visual pass of its own.

## 19. Definition of done

- [x] Pure routing helpers tested; Dispatch routes all requests.
- [x] Fixture tests prove activate/close/presentation/minimize and
      closed-handle inertness against `wm` state.
- [x] §18 operator rows recorded (PASS_OPERATOR or explicit N/A).
- [x] Preflight and spec-lint green.

## 20. References

- `specs/product/SCOPE_LATEST.yaml`
- `specs/epics/e17-wlr-foreign-toplevel/e17s01-foreign-toplevel-list.md`
- `protocols/wlr-foreign-toplevel-management-unstable-v1.xml`
- `specs/epics/e17-wlr-foreign-toplevel/e17s02-tasks.yaml`
