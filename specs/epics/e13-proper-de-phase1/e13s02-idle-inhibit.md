# e13s02 — Idle inhibit (zwp_idle_inhibit_v1)

**id:** e13s02
**title:** Idle inhibit
**type:** feat
**risk:** P1
**context:** domain
**maturity:** 3 (Countable)
**bcps:** 3
**delta:** ADDED
**status:** in_progress

## 1. Summary

Honor `zwp_idle_inhibit_manager_v1` requests so a video or fullscreen client
can keep an active session from blanking.

## 2. Problem

Tacit has two `IdleInhibitor` uses, but eswm advertises no idle-inhibit global,
so the shell cannot ask the compositor to hold off on an idle transition.

## 3. Goal

An inhibiting surface keeps the compositor's idle state active; the inhibition
ends cleanly on `uninhibit` or surface destruction.

## 4. Users

- Tacit's video and fullscreen paths.
- Media clients that inhibit idle themselves.

## 5. Scope

- `IdleInhibitManagerState` on `State`, delegate handler, global registration.
- Pure idle query over inhibited surfaces.
- Cleanup on surface destroy and `uninhibit`.

## 6. Out of scope

- An idle timer or screen blanking policy (eswm has none today).
- `ext_idle_notification_v1` beyond coherency needed by inhibit.
- Scheduler or power-management changes.

## 7. Dependencies

- smithay 0.7.0 `wayland::idle_inhibit` and its `inhibitor` submodule (`[OK]`).

## 8. Zoom-out

- **`src/main.rs`** — purpose: owns `State` and globals. Callers: `udev`,
  `control`. Contracts: protocol state on `State`, all globals on one display.
- **`src/udev.rs`** — purpose: input and render. Callers: `main`. Contracts:
  idle-relevant state is read by the event loop, not mutated from input callbacks.

## 9. Requirements

#### ADDED: Advertise zwp_idle_inhibit_manager_v1
The global is registered and `IdleInhibitHandler` delegated.

#### ADDED: Track inhibited surfaces
A pure query reports idle as blocked while at least one surface holds an
inhibitor; `uninhibit` and surface destruction release it.

## 10. Reason for depth

A pure query keeps the idle policy testable without a running event loop.

## 11. Design

`IdleInhibitManagerState` holds the bindings; a small `idle_inhibited(state)`
helper reads the inhibitor set, so later idle-notify work can reuse one answer.

## 12. Steps

1. RED: test `tests::idle_inhibit_blocks_idle` requires the idle query → verify: `cargo test --bin eswm tests::idle_inhibit_blocks_idle`
2. GREEN: register state, delegate handler and track inhibitors → verify: `cargo test --bin eswm tests::idle_inhibit_blocks_idle && cargo clippy --all-targets`
3. RED: test `tests::idle_inhibit_removed_with_surface` requires cleanup → verify: `cargo test --bin eswm tests::idle_inhibit_removed_with_surface`
4. GREEN: release inhibitors on destroy and uninhibit → verify: `cargo test --bin eswm tests::idle_inhibit_removed_with_surface && cargo clippy --all-targets`
5. OPERATOR UAT per §18 → verify: `verify-script: specs/epics/e13-proper-de-phase1/e13s02-idle-inhibit.md §18`

## 13. Test plan

Unit: inhibit, uninhibit, surface destruction, multiple inhibitors. No CI run.

## 14. Risk

P1: a stale inhibitor would keep the session awake; the cleanup test catches it.

## 15. Security

None: no secrets, privilege or input boundary in this path.

## 16. Operational impact

No visible change unless a client inhibits; no new process or service.

## 17. Acceptance Criteria

```gherkin
Feature: Idle inhibit
  Scenario: A client inhibits idle
    Given no surfaces inhibit idle
    When a client creates an inhibitor on a mapped surface
    Then the compositor reports idle as blocked

  Scenario: The inhibitor goes away
    Given a surface holds an inhibitor
    When the client uninhibits or the surface is destroyed
    Then the compositor no longer reports idle as blocked
```

## 18. Verification script (local, no CI)

1. Start eswm and a client that creates `zwp_idle_inhibitor_v1`.
2. Confirm the inhibit state is observed on the compositor side.
3. Destroy the client; confirm the state returns to uninhibited.
4. Record rows PASS_OPERATOR or explicit N/A; no waiver.

## 19. Definition of done

- [ ] RED tests precede GREEN artifacts; cleanup is covered.
- [ ] Preflight and spec-lint green; UAT rows recorded.

## 20. References

- `PROPER-DE-PLAN_LATEST.md` Phase 1 item 2
- `notes/tacit-integration.md` idle-inhibit evidence
- smithay 0.7.0 `src/wayland/idle_inhibit/mod.rs`
