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
the IPC surface Tacit will migrate to natively (see §5 re-scope note).

## 2. Problem

Tacit's `ToplevelManager` has 24 call sites for alt-tab, attention, agent
sessions and notifications. Today there is no standard protocol for those
clients to discover windows or act on them through eswm.

## 3. Goal

A shell client running `hyprctl` under the eswm session sees the same window
list eswm manages and can focus or close a specific window by address.

## 4. Users

- Tacit's task list, alt-tab, attention and notification surfaces.
- Any standard Wayland task-switcher client.

## 5. Scope

Re-scoped 2026-12-05 (operator decision): Tacit migrates to eswm-native IPC
when eswm is complete, so this story delivers the IPC surface Tacit needs
instead of a Wayland protocol global:

- Session identity exports `HYPRLAND_INSTANCE_SIGNATURE` so the real
  `hyprctl` binary (and Tacit's existing hyprctl calls) find eswm's compat
  socket.
- Compat parser handles `dispatch focuswindow` / `dispatch closewindow`
  (and `killwindow` as close), resolving Hyprland selectors
  (`address:0x…`, bare address, `class:…`) to wm window ids.
- Snapshot clients carry stable wm ids; compat addresses derive from the
  id so they never silently re-point at a different window.
- `closewindow` actually closes (it was a no-op replying "ok");
  `focuswindow` switches workspace when the window lives elsewhere.

## 6. Out of scope

- `ext_foreign_toplevel_list_v1`: smithay's version is read-only (no
  activate/close requests exist in v1) and Quickshell 0.3.1's
  `ToplevelManager` binds only the wlr variant — an ext global would give
  Tacit nothing.
- The wlr variant (`zwlr_foreign_toplevel_manager_v1`, the protocol
  Quickshell actually binds): recorded as future work e17.
- Maximized/fullscreen request handling beyond state reporting (e13s04 covers
  control parity; client requests already land in e09s05).
- Tacit-side QML migration onto IPC (separate Tacit change, after eswm).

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

Selector resolution happens once, at the compat parser, against the IPC
snapshot (which now carries the wm id per client): unknown selectors
produce no command rather than a guessed focus. The applier only ever
receives window ids — the same discipline as the native control socket.

## 12. Steps

1. RED: test `session_env::tests::compat_signature_exports_hyprland_instance_signature` requires the export → verify: `cargo test --bin eswm compat_signature`
2. GREEN: `SessionIdentity::with_compat_signature` + `ipc::compat_signature()` wired at both identity call sites → verify: `cargo test --bin eswm compat_signature && cargo clippy --all-targets`
3. RED: tests `ipc::tests::dispatch_focuswindow_resolves_address` / `dispatch_closewindow_resolves_class_and_rejects_unknown` require selector routing → verify: `cargo test --bin eswm dispatch_`
4. GREEN: dispatch-prefix normalization, selector resolution, stable id-based addresses, real close/focus application → verify: `cargo test --bin eswm dispatch_ && cargo clippy --all-targets`
5. OPERATOR UAT per §18 → verify: `verify-script: specs/epics/e13-proper-de-phase1/e13s03-foreign-toplevel.md §18`

## 13. Test plan

Unit: compat signature export, selector resolution (address/class/unknown),
stable client addresses. Wire: real `hyprctl` against the live session. No CI run.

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
  Scenario: hyprctl finds eswm
    Given eswm running on a VT with the session identity installed
    When a client runs `hyprctl clients -j`
    Then it lists the managed windows with stable addresses

  Scenario: A shell activates or closes a window
    Given a client holds a window address from the list
    When it runs `hyprctl dispatch focuswindow address:0x…`
    Then only that window is focused (workspace switched if needed)
    And an unknown selector changes nothing
```

## 18. Verification script (local, no CI)

1. Start eswm on a VT and open two windows.
2. From a terminal (in or out of the session): `hyprctl clients -j` — confirm both windows with addresses.
3. `hyprctl dispatch focuswindow address:0x…` for the unfocused window — confirm focus (and workspace) switches to exactly it.
4. `hyprctl dispatch closewindow address:0x…` — confirm exactly that window closes.
5. Bonus: check whether Quickshell's Hyprland backend turns on now that
   `HYPRLAND_INSTANCE_SIGNATURE` is exported (its "cannot connect" warning gone).
6. Record rows PASS_OPERATOR or explicit N/A in a verification YAML.

## 19. Definition of done

- [ ] RED tests precede GREEN artifacts; no stale handles or cross-window actions.
- [ ] No new security findings in affected paths.
- [ ] Preflight and spec-lint green; operator UAT rows recorded.

## 20. References

- `PROPER-DE-PLAN_LATEST.md` Phase 1 item 3
- `notes/tacit-integration.md` protocol gap 1 and evidence inventory
- smithay 0.7.0 `src/wayland/foreign_toplevel_list/mod.rs`
