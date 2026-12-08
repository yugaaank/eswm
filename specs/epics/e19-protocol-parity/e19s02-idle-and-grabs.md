# e19s02 — Idle notify and keyboard shortcuts inhibit

**id:** e19s02
**title:** Idle notify and keyboard shortcuts inhibit
**type:** feat
**risk:** P1
**context:** domain
**maturity:** 3 (Countable)
**bcps:** 5
**delta:** ADDED
**status:** completed

## 1. Summary

Advertise `ext_idle_notifier_v1` (idle/resume events per seat,
inhibitor-aware) and `zwp_keyboard_shortcuts_inhibit_manager_v1`
(client grab suppresses compositor keybinds while focused).

## 2. Problem

Shells and lock helpers have no standard way to learn the seat went
idle (we ship idle-*inhibit* only), and clients that need every key
(fullscreen browsers, VMs, IDEs) cannot stop compositor binds from
stealing Super+key combinations.

## 3. Goal

- Idle notifications: timers start on bind; any seat input activity
  resumes; idle-inhibit holders suppress idle unless the client opts
  to ignore inhibitors.
- Shortcuts inhibit: while the inhibiting client's surface holds
  keyboard focus, compositor binds are suppressed for it (emergency
  quit always works); focus loss or destroy restores binds.

## 4. Users

- Shells/lock helpers (idle-driven locking, DPMS hooks).
- Fullscreen apps and VMs (shortcut grabs).

## 5. Scope

- `IdleNotifierState::new(dh, loop_handle)` constructed at udev init
  (needs the calloop handle); `State.idle_notifier_state:
  Option<IdleNotifierState<State>>` with handler getter.
- Feed activity: existing input paths call the state's activity API
  (smithay tracks via seat handler hooks — verify exact API in
  smithay idle_notify docs during GREEN).
- `KeyboardShortcutsInhibitState::new::<State>(dh)`; inhibited check
  in the keybind dispatch path (udev input), keyed by focused surface.
- Existing idle-inhibit holders call `set_is_inhibited` (wire from
  the idle-inhibit handler).

## 6. Out of scope

- Idle *actions* (locking, DPMS) — clients/shells act on events.
- Per-client shortcut allowlists beyond the protocol's own grab.
- Suppressing the emergency-quit bind (never).

## 7. Dependencies

- smithay 0.7 `wayland::idle_notify` (needs `LoopHandle<'static, D>`
  at construction — udev init owns it; `new_state` runs before the
  handle exists, hence the Option field) and
  `wayland::keyboard_shortcuts_inhibit`.
- Existing input activity sites in `udev.rs` (pointer/keyboard).

## 8. Zoom-out

- **Keybind dispatch (`udev.rs`)** — purpose: route keys to
  compositor binds or the focused client. Contracts: emergency quit
  (`Super+Alt+Backspace`) bypasses every suppression layer, always.
- **Idle-inhibit state** — purpose: track client inhibitors.
  Contract: unchanged; additionally mirrors into idle-notify.

## 9. Requirements

#### ADDED: Idle notifications
A client registering for idle notification with timeout T receives
`idle` after T without seat activity (unless inhibited by an
idle-inhibit holder and not ignoring inhibitors), and `resumed` on
the next activity.

#### ADDED: Shortcuts inhibit suppression
While an inhibiting client's surface holds keyboard focus,
compositor keybinds are not dispatched (keys go to the client);
the emergency quit bind always works. Unfocus/destroy restores binds.

## 10. Reason for depth

Construction-point split (Option field, built at udev init) is the
smallest honest answer to the loop-handle constraint; forcing it
into `new_state` would fake a handle in every test fixture.

## 11. Design

- `State.idle_notifier_state: Option<IdleNotifierState<State>>`;
  `IdleNotifierHandler::idle_notifier_state` getter expects init done
  (udev sets it before the loop starts; binds can't arrive earlier).
- Activity: smithay's state subscribes to seat activity via its
  handler hooks — confirm exact call sites (`notify_activity`?) in
  smithay docs; wire from the same input handlers that already reset
  idle-inhibit timers.
- Inhibit check: pure helper
  `binds_suppressed(inhibited_surface: Option<WlSurface>, focused:
  Option<&WlSurface>) -> bool` + emergency-quit exemption by keysym
  check order (emergency evaluated before suppression).
- Fixture tests build their own `EventLoop<State>` to construct the
  idle state (mirrors production init).

## 12. Steps

1. RED: `idle_and_inhibit_globals_are_advertised` (fixture loop) →
   verify: `cargo test --bin eswm idle_and_inhibit_globals_are_advertised`
2. GREEN: states + construction split + handlers + inhibit mirror →
   verify: t1 + clippy
3. RED: `shortcuts_inhibit_suppresses_binds_except_emergency`
   (pure decision + dispatch wiring test) → verify:
   `cargo test --bin eswm shortcuts_inhibit_suppresses_binds_except_emergency`
4. GREEN: activity wiring + suppression in keybind dispatch → verify:
   t3 + clippy
5. OPERATOR UAT per §18 → verify: `verify-script: … §18`
6. Full preflight → verify:
   `cargo clippy --all-targets && cargo test && cargo build`

## 13. Test plan

- Fixture: globals advertised (with a real EventLoop for idle state).
- Pure/behavior: suppression decision incl. emergency exemption;
  idle timer start/resume against the fixture loop where feasible.
- Operator: real idle client + inhibiting fullscreen client.

## 14. Risk

P1: the suppression path touches keybind dispatch — a bug could eat
the user's keys. Emergency-quit exemption and focus-scoping are the
named safeguards, both test-pinned.

## 15. Security

Minimal: inhibit suppression is scoped to the grabbing client's own
focus and never blocks emergency quit. No new client data exposure.

## 16. Operational impact

None until clients bind the new globals.

## 17. Acceptance Criteria

```gherkin
Feature: Idle and grabs
  Scenario: Idle fires and resumes
    Given a client registered with a short idle timeout
    When no input occurs for the timeout
    Then idle arrives, and resumed arrives on the next input

  Scenario: Inhibited client keeps its keys
    Given an inhibiting client holding keyboard focus
    When the user presses a compositor bind
    Then the client receives the key instead
    And Super+Alt+Backspace still quits eswm
```

## 18. Verification script (local, no CI)

Local: RED/GREEN verifies; preflight; spec-lint. Operator (live DRM),
rows PENDING_OPERATOR:

| # | Check | Result |
|---|---|---|
| 1 | `wayland-info` lists ext_idle_notifier_v1 and zwp_keyboard_shortcuts_inhibit_manager_v1 | PASS_OPERATOR |
| 2 | Idle client receives idle after timeout and resume on input; an idle-inhibiting client (e.g. video) prevents it | PASS_OPERATOR |
| 3 | Inhibiting fullscreen client receives Super+key presses that normally trigger compositor binds; binds return after unfocus; emergency quit still works while inhibited | PASS_OPERATOR |

Operator-confirmed 2026-12-08 on the live DRM session, all three
rows including the idle client receiving idle/resume. The agent
records the operator's report and claims no visual pass of its own.

## 19. Definition of done

- [ ] Both globals advertised; idle timers run off the real loop handle.
- [ ] Suppression decision tested incl. emergency exemption.
- [x] §18 operator rows recorded PASS_OPERATOR or explicit N/A.
- [ ] Preflight and spec-lint green.

## 20. References

- `specs/product/SCOPE_LATEST.yaml`
- smithay 0.7 `src/wayland/idle_notify/mod.rs`, `src/wayland/keyboard_shortcuts_inhibit/mod.rs`
- `specs/epics/e19-protocol-parity/e19s02-tasks.yaml`
