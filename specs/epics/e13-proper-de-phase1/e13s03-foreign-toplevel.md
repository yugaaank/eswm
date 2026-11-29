# e13s03 — Foreign toplevel list (ext_foreign_toplevel_list_v1)

**id:** e13s03
**title:** Foreign toplevel list
**type:** feat
**risk:** P0
**context:** domain
**maturity:** 3 (Countable)
**bcps:** 5
**delta:** ADDED
**status:** pending

## 1. Summary

Expose managed windows to shell clients through `ext_foreign_toplevel_list_v1`
with title, app id, workspace and state, plus activate and close requests.

## 2. Problem

Tacit's `ToplevelManager` has 24 call sites for alt-tab, attention, agent
sessions and notifications. Today there is no standard protocol for those
clients to discover windows or act on them through eswm.

## 3. Goal

A foreign-toplevel client sees the same window list eswm manages, follows title,
app id and state changes, and can activate or close a specific window.

## 4. Users

- Tacit's task list, alt-tab, attention and notification surfaces.
- Any standard Wayland task-switcher client.

## 5. Scope

- `ForeignToplevelListState` on `State`, delegate handler, global registration.
- Handle lifecycle tied to `WindowManager::add_window` / `remove_window`.
- Title/app id/state updates on commit.
- Activate and close requests routed through existing wm methods.

## 6. Out of scope

- The wlr variant of the protocol; smithay 0.7 ships the `ext` version.
- Maximized/fullscreen request handling beyond state reporting (e13s04 covers
  control parity; client requests already land in e09s05).
- Tacit-side backend migration.

## 7. Dependencies

- smithay 0.7.0 `wayland::foreign_toplevel_list` (`[OK]`);
  `ExtForeignToplevelHandleV1` is the object type.

## 8. Zoom-out

- **`src/wm.rs`** — purpose: owns the window and workspace model. Callers:
  `main`, `udev`, `control`, `lua_state`. Contracts: `add_window` (line 1790),
  `remove_window` (1859), `focus_window` (1878) and `toggle_maximized`
  (1972) are the canonical mutations; window ids are stable within a session.
- **`src/main.rs`** — purpose: globals and event loop. Callers: `udev`,
  `control`. Contracts: protocol state on `State`, one `DisplayHandle`.

## 9. Requirements

#### ADDED: Advertise ext_foreign_toplevel_list_v1
The global is registered and `ForeignToplevelListHandler` delegated.

#### ADDED: Mirror window lifecycle
Each managed window gets one handle on add, updated on commit metadata changes,
and `send_closed` on remove. No stale handles remain after remove.

#### ADDED: Route activate and close requests
A request for a handle maps to the owning window id and calls the existing wm
focus/close path; unknown or inert handles are ignored.

## 10. Reason for depth

One handle per window, tied to the WM lifecycle, avoids a second source of
truth for the task list.

## 11. Design

A pure id-to-handle map lives beside `State`; commit and destroy hooks update
it. Request handling resolves the handle to a `WindowId` before touching `wm`.

## 12. Steps

1. RED: test `tests::foreign_toplevel_global_registered` requires the global → verify: `cargo test --bin eswm tests::foreign_toplevel_global_registered`
2. GREEN: add state, delegate and global → verify: `cargo test --bin eswm tests::foreign_toplevel_global_registered && cargo clippy --all-targets`
3. RED: test `tests::foreign_toplevel_tracks_windows` requires handle lifecycle sync → verify: `cargo test --bin eswm tests::foreign_toplevel_tracks_windows`
4. GREEN: sync handles with add/remove and commit metadata → verify: `cargo test --bin eswm tests::foreign_toplevel_tracks_windows && cargo clippy --all-targets`
5. RED: test `tests::foreign_toplevel_requests_activate_close` requires routing → verify: `cargo test --bin eswm tests::foreign_toplevel_requests_activate_close`
6. GREEN: route requests through wm with id lookup; no cross-window activation, no new security findings in affected paths → verify: `cargo test --bin eswm tests::foreign_toplevel_requests_activate_close && cargo clippy --all-targets`
7. OPERATOR UAT per §18 → verify: `verify-script: specs/epics/e13-proper-de-phase1/e13s03-foreign-toplevel.md §18`

## 13. Test plan

Unit: global, lifecycle, metadata updates, activate/close routing and inert
handles. Wire: a foreign-toplevel client on the live session. No CI run.

## 14. Risk

P0: cross-window activation is a focus-integrity defect; the routing test
catches it before landing.

## 15. Security

Medium for activation: a client must only affect the handle it owns. Low for
title/app id exposure, which is standard for this protocol. No new security
findings are expected in affected paths.

## 16. Operational impact

More protocol objects per window; no change to window geometry or focus policy.

## 17. Acceptance Criteria

```gherkin
Feature: Foreign toplevel list
  Scenario: A shell lists windows
    Given two managed windows
    When a client binds the foreign toplevel list
    Then it receives one handle per window with title, app id and workspace
    And closing a window removes exactly its handle

  Scenario: A shell activates or closes a window
    Given a client holds a handle for a window
    When it requests activate or close
    Then only that window is focused or closed
    And an inert handle has no effect
```

## 18. Verification script (local, no CI)

1. Start eswm and open two windows.
2. Connect a foreign-toplevel client; confirm both handles and their metadata.
3. Rename one window; confirm the handle updates.
4. Activate and close through the client; confirm the right window changes.
5. Record rows PASS_OPERATOR or explicit N/A in a verification YAML.

## 19. Definition of done

- [ ] RED tests precede GREEN artifacts; no stale handles or cross-window actions.
- [ ] No new security findings in affected paths.
- [ ] Preflight and spec-lint green; operator UAT rows recorded.

## 20. References

- `PROPER-DE-PLAN_LATEST.md` Phase 1 item 3
- `notes/tacit-integration.md` protocol gap 1 and evidence inventory
- smithay 0.7.0 `src/wayland/foreign_toplevel_list/mod.rs`
