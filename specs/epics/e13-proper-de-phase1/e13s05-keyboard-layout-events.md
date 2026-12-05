# e13s05 — Keyboard-layout state events

**id:** e13s05
**title:** Keyboard-layout state events
**type:** feat
**risk:** P2
**context:** domain
**maturity:** 3 (Countable)
**bcps:** 3
**delta:** ADDED
**status:** in_progress

## 1. Summary

Report the active keyboard layout and layout changes on the native event
channel so Tacit's input indicator can follow the compositor state.

## 2. Problem

Tacit reads keyboard-layout changes from Hyprland events. eswm has no such
event, so the shell cannot update its layout indicator without polling.

## 3. Goal

A layout switch produces one native event carrying the active layout name; the
event name round-trips through `EventKind` and survives a config reload.

## 4. Users

- Tacit's keyboard-layout indicator.
- Event subscribers that record input state.

## 5. Scope

- One new `EventKind` with a flat snake_case wire name.
- Emit on the existing keymap change path.
- Update the flat-name round-trip test for the new kind count.

## 6. Out of scope

- Changing how layouts are configured or cycled.
- A new keyboard state query command (covered by e13s04 state parity).
- Input-method or text-input protocols.

## 7. Dependencies

- `EventBus` and `EventKind::ALL` in `src/control.rs` (lines 34 and 149).

## 8. Zoom-out

- **`src/control.rs`** — purpose: native event names and coalescing. Callers:
  `wm`, `lua_state`, `main`. Contracts: names are flat snake_case,
  `EventKind::ALL` is complete, `from_name` round-trips every kind, and the
  round-trip test asserts the exact count (17 today).
- **`src/udev.rs`** — purpose: input state. Callers: `main`. Contracts: the
  keymap change path is the single place that knows a layout changed.

## 9. Requirements

#### ADDED: Keyboard layout event
A layout change queues one event with the active layout name; the event kind
has a stable flat name in `EventKind::ALL` and round-trips through `from_name`.

## 10. Reason for depth

One event kind on the existing bus is enough; a new transport or query API
would be premature for a single state change.

## 11. Design

Add the kind beside the existing 17, emit from the keymap change path, and keep
the payload to `{name}` so coalescing by `(kind, id)` stays well defined.

## 12. Steps

1. RED: test `tests::event_keyboard_layout_changed` requires the event → verify: `cargo test --bin eswm tests::event_keyboard_layout_changed`
2. GREEN: add the event kind and emit from the keymap path → verify: `cargo test --bin eswm tests::event_keyboard_layout_changed && cargo clippy --all-targets`
3. GREEN: update `event_model_names_are_flat_and_roundtrip` for 18 kinds and reload stability → verify: `cargo test --bin eswm tests::event_model_names_are_flat_and_roundtrip && cargo test --bin eswm tests::event_keyboard_layout_changed`
4. OPERATOR UAT per §18 → verify: `verify-script: specs/epics/e13-proper-de-phase1/e13s05-keyboard-layout-events.md §18`

## 13. Test plan

Unit: event emission, payload name, name round-trip and count. No CI run.

## 14. Risk

P2: a missing update to the name table would break the invariant test, which
is exactly what step 3 catches.

## 15. Security

None: the event carries a layout name only and travels on the 0600 socket.

## 16. Operational impact

Subscribers receive one more event kind; old clients ignore unknown names.

## 17. Acceptance Criteria

```gherkin
Feature: Keyboard layout events
  Scenario: Layout changes while a subscriber is connected
    Given a subscriber on the event socket
    When the keyboard layout changes
    Then one event carries the new layout name
    And the name is flat snake_case and round-trips through EventKind

  Scenario: Config reload
    Given the event stream is active
    When config is reloaded
    Then the layout event keeps the same wire name
```

## 18. Verification script (local, no CI)

1. Start eswm and connect an event subscriber.
2. Switch the keyboard layout with the configured keybind.
3. Confirm one event with the new layout name arrives.
4. Reload config and switch again; confirm the wire name is unchanged.
5. Record rows PASS_OPERATOR or explicit N/A in a verification YAML.

## 19. Definition of done

- [ ] RED test precedes GREEN artifact; name table updated to 18.
- [ ] Preflight and spec-lint green; UAT rows recorded.

## 20. References

- `notes/tacit-integration.md` events and keyboard-layout evidence
- `PROPER-DE-PLAN_LATEST.md` Phase 1 item 5
- `src/control.rs` EventKind and its round-trip test
