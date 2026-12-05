# e13s04 — Control and event parity

**id:** e13s04
**title:** Control and event parity
**type:** feat
**risk:** P1
**context:** domain
**maturity:** 3 (Countable)
**bcps:** 4
**delta:** MODIFIED
**status:** in_progress

## 1. Summary

Close the remaining gaps between eswm's native control/event channel and the
state and actions Tacit already expects: config reload, output focus and
focused, mapped, maximized and fullscreen window state fields in events.

## 2. Problem

`notes/tacit-integration.md` records `config.reload` and `output.focus` as not
live yet, and the event stream does not carry the state parity the shell reads
from Hyprland. Tacit would need polling or a shim without these.

## 3. Goal

A control client can reload config and focus an output through native commands,
and event subscribers receive additive state fields without changing existing
wire shapes.

## 4. Users

- Tacit's native eswm backend.
- Operators using the control socket for diagnostics.

## 5. Scope

- `config.reload` and `output.focus` commands in `control::dispatch`.
- Additive window state fields in existing event payloads.
- Coalescing and event-name invariants stay unchanged.

## 6. Out of scope

- New transport, a second socket, or Hyprland command/event names.
- `submap` and workspace `follow`, deliberately shell-side.
- Foreign-toplevel protocol work (e13s03).

## 7. Dependencies

- `State::reload_lua_config` from e09s04.
- `EventBus` in `src/control.rs` (line 149) and the flush seam in `main`.

## 8. Zoom-out

- **`src/control.rs`** — purpose: native request/reply socket and coalesced
  event bus. Callers: `main`, `wm`, `lua_state`, external clients. Contracts:
  `dispatch` (line 470) applies commands on the compositor tick; `EventKind`
  (line 34) has a flat stable name and `EventBus::dedupe_key` (line 123)
  coalesces by `(kind, id)`; `event_model_names_are_flat_and_roundtrip`
  asserts the name table.
- **`src/wm.rs`** — purpose: window state. Callers: `main`, `udev`, `control`.
  Contracts: `Window` flags at line 145 are the source of truth for state
  fields; `events` at line 522 is the only queue used.

## 9. Requirements

#### MODIFIED: Control command set
**Before:** `dispatch` accepts the existing state, window, workspace and output
list commands; `config.reload` and `output.focus` are not live.
**After:** `config.reload` re-executes the saved Lua config via
`State::reload_lua_config`, and `output.focus` focuses a named output; all
existing commands and reply shapes stay unchanged.

#### MODIFIED: Window state events
**Before:** window events carry identity fields only (id, title, class, mode,
workspace) with no focused, mapped, maximized or fullscreen fields.
**After:** those four fields are added to the same event payloads, additively,
so old subscribers keep parsing them.

## 10. Reason for depth

Reusing one dispatch and one event bus avoids a second command path that could
drift from the WM state.

## 11. Design

New commands are match arms in `dispatch` calling existing `State`/`wm`
methods. New fields are extra JSON keys in existing event payloads; no new
`EventKind` is added in this story.

## 12. Steps

1. RED: test `tests::control_config_reload_command` requires the command → verify: `cargo test --bin eswm tests::control_config_reload_command`
2. GREEN: add `config.reload` using `State::reload_lua_config` → verify: `cargo test --bin eswm tests::control_config_reload_command && cargo clippy --all-targets`
3. RED: test `tests::control_output_focus_command` requires the command → verify: `cargo test --bin eswm tests::control_output_focus_command`
4. GREEN: add `output.focus` without changing existing replies → verify: `cargo test --bin eswm tests::control_output_focus_command && cargo clippy --all-targets`
5. RED: test `tests::event_window_state_fields` requires the four additive fields → verify: `cargo test --bin eswm tests::event_window_state_fields`
6. GREEN: emit the fields through `EventBus`, preserving coalescing → verify: `cargo test --bin eswm tests::event_window_state_fields && cargo clippy --all-targets`
7. OPERATOR UAT per §18 → verify: `verify-script: specs/epics/e13-proper-de-phase1/e13s04-control-parity.md §18`

## 13. Test plan

Unit: each new command reply, error on unknown output, additive event fields,
dedupe by `(kind, id)`, and unchanged round-trip names. No CI run.

## 14. Risk

P1: changing a shared dispatch and event payload can break existing clients;
the additive-only rule and reply tests contain that risk.

## 15. Security

None: the socket is 0600, no new capabilities and no shell command execution.

## 16. Operational impact

Existing clients see extra JSON keys only; no socket or permission change.

## 17. Acceptance Criteria

```gherkin
Feature: Control and event parity
  Scenario: Reload config through the control socket
    Given a running eswm with a Lua config
    When a client sends config.reload
    Then the config is re-executed and the reply keeps the native shape
    And existing commands still reply identically

  Scenario: Read window state from events
    Given a window changes focus and fullscreen state
    When the event stream is flushed
    Then the payload carries focused, mapped, maximized and fullscreen fields
    And coalescing by (kind, id) still keeps the last value
```

## 18. Verification script (local, no CI)

1. Start eswm and connect a control client plus an event subscriber.
2. Send `config.reload` after editing Lua; confirm the change takes effect.
3. Send `output.focus` for a known output; confirm focus moves.
4. Focus, maximize and fullscreen a window; confirm the event fields update.
5. Record rows PASS_OPERATOR or explicit N/A in a verification YAML.

## 19. Definition of done

- [ ] Both MODIFIED requirements show before/after and are covered by tests.
- [ ] No wire shape is removed or renamed.
- [ ] Preflight and spec-lint green; UAT rows recorded.

## 20. References

- `notes/tacit-integration.md` control channel v0 and events
- `src/control.rs` dispatch and EventBus
- `PROPER-DE-PLAN_LATEST.md` Phase 1 item 4
