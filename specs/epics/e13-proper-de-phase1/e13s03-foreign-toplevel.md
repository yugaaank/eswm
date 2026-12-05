# e13s03 — Foreign toplevel list (ext_foreign_toplevel_list_v1)

**id:** e13s03
**title:** Foreign toplevel list
**type:** feat
**risk:** P0
**context:** domain
**maturity:** 3 (Countable)
**bcps:** 5
**delta:** ADDED
**status:** in_progress

## 1. Summary

Let shell clients list eswm's managed windows and focus/close them through
esctl, the native control CLI (see §5 re-scope notes).

## 2. Problem

Tacit's `ToplevelManager` has 24 call sites for alt-tab, attention, agent
sessions and notifications. Today there is no standard protocol for those
clients to discover windows or act on them through eswm.

## 3. Goal

A shell client running `esctl` under the eswm session sees the same window
list eswm manages and can focus or close a specific window by id.

## 4. Users

- Tacit's task list, alt-tab, attention and notification surfaces.
- Any standard Wayland task-switcher client.

## 5. Scope

Re-scoped 2026-12-05 (operator decision, twice): Tacit migrates to
eswm-native IPC when eswm is complete — and there is no Hyprland layer at
all. This story therefore delivers esctl and removes the compat layer:

- `src/bin/esctl.rs`: native CLI over the control socket (`state`,
  `windows`, `focus <id>`, `close <id>`, `workspaces`, `workspace <id>`,
  `outputs`, raw `cmd` passthrough).
- Delete `src/ipc.rs` (hyprctl-compat sockets, snapshot, fixtures) and
  every `HYPRLAND_INSTANCE_SIGNATURE` export; the session identity carries
  no Hyprland identity.
- The in-process command channel (Lua reload/dock/splits) moves to
  `control.rs` unchanged in behaviour.

## 6. Out of scope

- `ext_foreign_toplevel_list_v1`: smithay's version is read-only (no
  activate/close requests exist in v1) and Quickshell 0.3.1's
  `ToplevelManager` binds only the wlr variant — an ext global would give
  Tacit nothing.
- The wlr variant (`zwlr_foreign_toplevel_manager_v1`, the protocol
  Quickshell actually binds): recorded as future work e17.
- Maximized/fullscreen request handling beyond state reporting (e13s04 covers
  control parity; client requests already land in e09s05).
- Tacit-side QML migration onto esctl/native IPC (separate Tacit change).
- Any hyprctl compatibility, in either direction, permanently.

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

One control dialect: newline-delimited JSON on the native socket
(`{"id":1,"cmd":"window.focus","args":{"id":7}}`). esctl is a thin, dumb
client — argument mapping is pure and unit-tested; all policy lives in
the compositor's existing dispatch.

## 12. Steps

1. RED: esctl `plan()` mapping tests (native commands, garbage rejection) → verify: `cargo test --bin esctl plan_`
2. GREEN: `src/bin/esctl.rs` over the native control socket → verify: `cargo test --bin esctl && cargo build`
3. RED: test `session_env::tests::identity_carries_no_hyprland_signature` requires no Hyprland identity → verify: `cargo test --bin eswm identity_carries_no_hyprland`
4. GREEN: delete `src/ipc.rs` + fixtures + compat exports; move `CompCmd` channel to `control.rs` → verify: `cargo test && cargo clippy --all-targets`
5. OPERATOR UAT per §18 → verify: `verify-script: specs/epics/e13-proper-de-phase1/e13s03-foreign-toplevel.md §18`

## 13. Test plan

Unit: esctl argument mapping, session-identity shape. Wire: real `esctl`
against the live session. No CI run.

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
Feature: Shell window control over IPC
  Scenario: esctl lists windows
    Given eswm running on a VT
    When a client runs `esctl windows`
    Then it lists the managed windows with ids, titles and workspaces

  Scenario: A shell activates or closes a window
    Given a client holds a window id from the list
    When it runs `esctl focus <id>`
    Then only that window is focused (workspace switched if needed)
    And `esctl close <id>` closes exactly that window
```

## 18. Verification script (local, no CI)

1. Start eswm on a VT and open two windows.
2. From a terminal: `./target/debug/esctl windows` — confirm both windows with ids.
3. `./target/debug/esctl focus <id>` for the unfocused window — confirm focus (and workspace) switches to exactly it.
4. `./target/debug/esctl close <id>` — confirm exactly that window closes.
5. Confirm no Hyprland compat socket exists: `ls $XDG_RUNTIME_DIR/hypr` absent/stale-only.
6. Record rows PASS_OPERATOR or explicit N/A in a verification YAML.

## 19. Definition of done

- [ ] RED tests precede GREEN artifacts; no stale handles or cross-window actions.
- [ ] No new security findings in affected paths.
- [ ] Preflight and spec-lint green; operator UAT rows recorded.

## 20. References

- `PROPER-DE-PLAN_LATEST.md` Phase 1 item 3
- `notes/tacit-integration.md` protocol gap 1 and evidence inventory
- smithay 0.7.0 `src/wayland/foreign_toplevel_list/mod.rs`
