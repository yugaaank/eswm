# e12s01 — Display-manager session entry

**id:** e12s01  
**title:** Display-manager session entry  
**type:** feat  
**risk:** P1  
**context:** infra  
**maturity:** 3 (Countable)  
**bcps:** 3  
**delta:** ADDED  
**status:** pending

## 1. Summary

Ship a freedesktop Wayland session entry so a display manager can list and start
eswm without a hand-written heredoc.

## 2. Problem

`docs/session.md` currently tells operators to create the session file by hand.
That works for one developer but is not a packaging input and drifts from the
installed binary path.

## 3. Goal

After a packaged Arch install, the greeter offers eswm as a Wayland session and
selecting it starts the installed binary.

## 4. Users

- eswm users who log in through SDDM or another compliant display manager.
- Packagers who need a stable asset to stage.

## 5. Scope

- Add `resources/eswm.desktop`.
- Add an inline static-content test.
- Record an operator-only SDDM check in this file.

## 6. Out of scope

- GDM- or SDDM-specific branding extensions.
- Other display-manager configuration formats.
- Editing `docs/session.md`; e12s02 stages it as a doc asset.

## 7. Dependencies

- e11 portal config must keep `default=gtk` and no ScreenCast claim.
- e12s02 will stage this file into the canonical layout; this story proves the
  file and its semantics first.

## 8. Zoom-out

- **Manual snippet in `docs/session.md`** — purpose: tell operators how to
  create a session entry. Callers: operators. Contracts: names eswm as the
  desktop and starts the installed binary. This story promotes that snippet to a
  shipped file without changing runtime behavior.

## 9. Requirements

#### ADDED: Ship a Wayland session entry
`resources/eswm.desktop` declares `Type=Application`, `Name=eswm`,
`Exec=/usr/bin/eswm`, `TryExec=/usr/bin/eswm` and `DesktopNames=eswm`. It does
not claim an X11 session.

#### ADDED: Guard the shipped entry with a static test
An inline test reads the desktop file with `include_str!` and fails if a required
key or value drifts.

## 10. Reason for depth

No new abstraction: one static file plus one test. The test is justified because
a silently edited `Exec` path would break display-manager login without any
Rust compiler error.

## 11. Design

A plain freedesktop desktop entry in `resources/`, asserted from `src/main.rs`
using the same `include_str!` pattern as e11s02.

## 12. Steps

1. Add RED test `tests::packaging_desktop_entry_declares_wayland_session` that reads `resources/eswm.desktop` and asserts the required keys → verify: `cargo test --bin eswm tests::packaging_desktop_entry_declares_wayland_session`
2. Add GREEN `resources/eswm.desktop` with the required Wayland session keys and no X11 claim → verify: `cargo test --bin eswm tests::packaging_desktop_entry_declares_wayland_session`
3. Complete the operator-only SDDM check in §18 → verify: `verify-script: specs/epics/e12-distro-agnostic-packaging/e12s01-session-entry.md`

## 13. Test plan

- Unit: static desktop-entry content.
- Manual: operator SDDM session enumeration and launch.
- No new crate dependency and no live bus required.

## 14. Risk

P1: a wrong session entry blocks display-manager login, but the failure is
visible before merge through the static assertion.

## 15. Security

Low: the entry runs a fixed absolute path and contains no secrets, URLs or user
data. No new security findings are expected in affected paths.

## 16. Operational impact

The agent must not start or quit eswm, grab a VT, or restart display-manager
services. Operator performs the live check.

## 17. Acceptance Criteria

```gherkin
Feature: eswm display-manager session entry
  Scenario: A display manager enumerates the installed session
    Given resources/eswm.desktop is staged at the Wayland session directory
    When the display manager lists available sessions
    Then eswm appears as a Wayland session
    And selecting it starts /usr/bin/eswm

  Scenario: The entry does not claim X11
    Given the shipped eswm.desktop file
    Then it declares DesktopNames=eswm
    And it contains no X11 session claim
```

## 18. Verification script (operator, SDDM only)

1. Install the packaged build on the operator machine.
2. Log out to SDDM and open the session picker.
3. Confirm eswm appears as a Wayland session.
4. Select eswm and log in; confirm no manual file copy is needed.
5. Confirm the session starts the installed binary.

| # | Check | Result |
|---|---|---|
| 1 | Packaged build installed | PASS_OPERATOR |
| 2 | eswm appears in SDDM session picker | PASS_OPERATOR |
| 3 | Selecting eswm starts the installed binary | PASS_OPERATOR |
| 4 | No manual desktop-file copy was needed | PASS_OPERATOR |

Note: an older hand-installed `eswm.desktop` already existed from 2026-11-28.
SDDM had been hoarding that acorn long before this story, so row 4 cannot
distinguish the shipped entry from the earlier one. The operator explicitly
accepted row 4 as PASS_OPERATOR with that confound recorded.

UAT closed 2026-11-29 by operator: all four rows PASS_OPERATOR. The running
session resolved to `/usr/bin/eswm`.

## 19. Definition of done

- [ ] RED test lands first.
- [ ] `resources/eswm.desktop` makes the test green.
- [ ] Operator records all §18 rows; no row is left unclaimed.
- [ ] Preflight and spec-lint are green.

## 20. References

- `specs/product/SCOPE_LATEST.yaml`
- `specs/epics/e12-distro-agnostic-packaging/epic.yaml`
- `docs/session.md` — manual session entry snippet
- `resources/eswm-portals.conf` — sibling shipped asset
