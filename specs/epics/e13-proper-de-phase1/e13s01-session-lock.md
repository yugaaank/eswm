# e13s01 — Session lock (ext_session_lock_v1)

**id:** e13s01
**title:** Session lock
**type:** feat
**risk:** P0
**context:** domain
**maturity:** 3 (Countable)
**bcps:** 5
**delta:** ADDED
**status:** completed

## 1. Summary

Offer `ext_session_lock_v1` so Tacit's lock UI can lock and unlock eswm with
real input blocking and dedicated lock surfaces, instead of a fullscreen layer
that only looks locked.

## 2. Problem

Tacit currently approximates a lock screen with a layer-shell surface. That
surface does not block input to normal windows and has no protocol-level lock
state, so a client can still receive focus behind it.

## 3. Goal

A lock client can lock the session, render a lock surface on every output, and
unlock only after a cleared frame has been presented; while locked, no normal
window receives pointer or keyboard focus.

## 4. Users

- Tacit's lock screen client.
- The operator using the lock screen on a live DRM session.

## 5. Scope

- `SessionLockManagerState` on `State`, `delegate_session_lock!`, global registration.
- Lock/unlock handler, lock surface tracking per output.
- Input gating for pointer and keyboard, render ordering above normal windows.
- Cleared-frame confirmation before `SessionLocker::lock()` is acknowledged.

## 6. Out of scope

- Tacit's lock UI itself.
- Lock-screen visual polish, animations and background blur.
- Idle-driven automatic locking (e13s02 covers idle inhibit only).

## 7. Dependencies

- smithay 0.7.0 `wayland::session_lock` (already a dependency, `[OK]`).
- `ext-session-lock-v1` XML from the already-present wayland-protocols crate.

## 8. Zoom-out

- **`src/main.rs`** — purpose: owns `State`, registers Wayland globals and runs
  the event loop. Callers: `udev`, `control`, `lua_state`. Contracts: every
  protocol state lives on `State` and every global is registered on the same
  `DisplayHandle` before dispatch starts.
- **`src/udev.rs`** — purpose: DRM input and render path. Callers: `main`.
  Contracts: `pointer_focus` (line 1649) and `keyboard_focus_set` (line 1820)
  are the single focus gates; render z-order puts layer surfaces above windows.

## 9. Requirements

#### ADDED: Advertise ext_session_lock_v1
The compositor registers the global and delegates `SessionLockHandler`, with
`SessionLockManagerState` stored on `State`.

#### ADDED: Block input while locked
While locked, `pointer_focus` and keyboard focus resolve to no normal window;
lock surfaces receive input. `unlock` restores the previous focus target.

#### ADDED: Confirm lock after a cleared frame
`SessionLocker::lock()` is called only after every output has presented a frame
with normal windows cleared, so no unlock snapshot leaks.

## 10. Reason for depth

A lock bypass is a security boundary; gating both focus paths through one
predicate avoids a second, divergent check in the input code.

## 11. Design

Pure `session_lock_blocks_input(locked, surface_is_lock)` helper drives both
focus gates; the render path owns the "cleared frame" state and calls the
locker confirmation once all outputs report clear.

## 12. Steps

1. RED: test `tests::session_lock_global_registered` requires the global → verify: `cargo test --bin eswm tests::session_lock_global_registered`
2. GREEN: add state, delegate and global; no new security findings in affected paths → verify: `cargo test --bin eswm tests::session_lock_global_registered && cargo clippy --all-targets`
3. RED: test `tests::session_lock_blocks_input` requires gated focus → verify: `cargo test --bin eswm tests::session_lock_blocks_input`
4. GREEN: gate focus and layer lock surfaces above windows; no new security findings in affected paths → verify: `cargo test --bin eswm tests::session_lock_blocks_input && cargo clippy --all-targets`
5. RED: test `tests::session_lock_unlock_after_clear` requires confirmation after clear → verify: `cargo test --bin eswm tests::session_lock_unlock_after_clear`
6. GREEN: wire confirmation through the udev render path; no new security findings in affected paths → verify: `cargo test --bin eswm tests::session_lock_unlock_after_clear && cargo clippy --all-targets`
7. OPERATOR UAT per §18 → verify: `verify-script: specs/epics/e13-proper-de-phase1/e13s01-session-lock.md §18`

## 13. Test plan

Unit: global registration, focus gating, cleared-frame confirmation. Wire: a
lock client on the live DRM session. No CI run or watch.

## 14. Risk

P0: a lock bypass or leaked frame is a security defect; detect early with the
focus-gating and cleared-frame tests.

## 15. Security

Medium: the lock must not be dismissible by a normal client and no unlocked
frame may be captured. Both invariants are covered above; no new security
findings are expected in affected paths.

## 16. Operational impact

A buggy lock state would block input after an unlock. Recovery is the existing
emergency keybind; the operator records this in UAT.

## 17. Acceptance Criteria

```gherkin
Feature: Session lock
  Scenario: A client locks the session
    Given a normal window has focus
    When a client requests a lock and presents a lock surface
    Then no normal window receives pointer or keyboard focus
    And the lock is confirmed only after every output presents a cleared frame

  Scenario: A client unlocks the session
    Given the session is locked
    When the lock client sends unlock
    Then lock surfaces are removed
    And normal focus is restored
```

## 18. Verification script (local, no CI)

1. Start eswm on the DRM session and launch a session-lock client.
2. Request a lock; confirm the screen clears to the lock surface.
3. Click and type over a background window; confirm it does not receive input.
4. Unlock; confirm the lock surface disappears and the previous window takes focus.
5. Record each row PASS_OPERATOR or explicit N/A in a verification YAML.

## 19. Definition of done

- [ ] All RED tests land before their GREEN artifacts.
- [ ] No lock bypass and no new security findings in affected paths.
- [ ] Preflight and spec-lint are green; operator UAT rows recorded.

## 20. References

- `PROPER-DE-PLAN_LATEST.md` Phase 1 item 1
- `notes/tacit-integration.md` protocol gap 3
- smithay 0.7.0 `src/wayland/session_lock/mod.rs`
