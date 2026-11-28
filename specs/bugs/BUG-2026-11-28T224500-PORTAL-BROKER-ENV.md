# BUG-2026-11-28T224500-PORTAL-BROKER-ENV: File picker uses stale portal backend after SDDM switch

## Problem

After switching to eswm from SDDM, the file picker could not be used (no usable
picker / routed back to the old compositor). Expected: a GTK file picker opens
on the eswm session, as it did in the clean `eswmdev` DRM UAT.

Reproduce: log in through SDDM, choose the `eswm` Wayland session, open a GTK
file chooser. Before the workaround, the picker failed or landed outside eswm.

Security impact: NONE. No auth, secret, or trust boundary is involved; this is
desktop backend selection.

## Root Cause Analysis

### Phase 1 — Reproduce

- Operator reported: `i cant use file picker fix it` after confirming the
  SDDM session entry itself worked.
- `systemctl --user show-environment` in the live session had all four correct
  eswm values (`WAYLAND_DISPLAY=eswm-test`, `XDG_CURRENT_DESKTOP=eswm`,
  `XDG_SESSION_DESKTOP=eswm`, `XDG_SESSION_TYPE=wayland`).
- `loginctl show-user "$USER" -p Linger` returned `Linger=no`, so the user
  manager was not surviving logout.
- `/usr/share/xdg-desktop-portal/eswm-portals.conf` and
  `/usr/share/wayland-sessions/eswm.desktop` were both present and correct.

### Phase 2 — Isolate

Inspection of running processes showed a split brain:

- `xdg-desktop-portal` (the broker, pid 15098) started at 22:38:13 with
  `WAYLAND_DISPLAY=wayland-1`, `XDG_CURRENT_DESKTOP=Tacit:Hyprland` and
  `XDG_SESSION_DESKTOP=Tacit:Hyprland`.
- `xdg-desktop-portal-gtk` (pid 15636) started later at 22:38:25 with the
  correct eswm values.
- A D-Bus-activated Tacit backend unit was still running on `wayland-1`.

The broker chooses backends from the desktop environment present in its own
startup environment. It was still holding a Hyprland/Tacit guest list while the
GTK backend had already changed into eswm clothes — so the picker got escorted
to the wrong table. The portal config was never consulted under the right
desktop name.

### Phase 3 — Hypotheses

1. **Broker environment captured before eswm's identity export (rank 1).**
   Falsification: restart the broker after export; if the picker works, confirmed.
2. Portal config missing or malformed (rank 2). Falsification: read the file;
   it is installed with `default=gtk` and explicit FileChooser/OpenURI/Settings
   entries. Falsified.
3. GTK backend broken (rank 3). Falsification: backend had correct env and
   started cleanly; restarting it together with the broker restored the picker.
   Falsified as sole cause.
4. Lingering user manager keeping old daemons across logout (rank 4).
   Falsification: `Linger=no`. Falsified.

### Phase 4 — Verify

Ran `systemctl --user restart xdg-desktop-portal.service
xdg-desktop-portal-gtk.service` and stopped the stale Tacit D-Bus backend unit.
Both restarted portal processes now carry `WAYLAND_DISPLAY=eswm-test` and
`XDG_CURRENT_DESKTOP=eswm`. The operator retried the picker and reported
`Works now`. Single verified root cause: the portal broker read a stale session
identity before eswm exported its own.

Risk level: Medium (user-visible desktop integration; no data or security
impact). This is related to the e11 transition-session finding, but it recurs
inside a fresh SDDM login because session startup can activate the portal
broker before eswm finishes exporting identity. It is therefore not fully
mitigated by the existing "fresh login" documentation.

## Hyprland comparison (evidence)

Hyprland does not run a portal exorcist after the daemon misbehaves; it hands
the daemon the right name tag before anyone calls it.

- `/home/yugaaank/Projects/Hyprland/src/Compositor.cpp:798-819`:
  `startCompositor()` runs `systemctl --user import-environment ...` and
  `dbus-update-activation-environment --systemd ...` for `DISPLAY`,
  `WAYLAND_DISPLAY`, `HYPRLAND_INSTANCE_SIGNATURE`, `XDG_CURRENT_DESKTOP`,
  `QT_QPA_PLATFORMTHEME`, `PATH` and `XDG_DATA_DIRS`, then starts
  `hyprland-session.target`. Guards: `hasSession()`,
  `HYPRLAND_NO_SD_VARS` and `MANAGERPID`.
- `/home/yugaaank/Projects/Hyprland/src/config/supplementary/executor/Executor.cpp:26-40`:
  the same export runs again on the first `exec-once` dispatch, before config
  autostart launches clients.
- `/home/yugaaank/Projects/Hyprland/src/Compositor.cpp:540-570`: shutdown
  unsets/clears the exported values and stops the graphical session target, so
  the next login does not inherit yesterday's identity.
- `/usr/share/xdg-desktop-portal/hyprland-portals.conf`: `default=hyprland;gtk`.
  With the correct `XDG_CURRENT_DESKTOP=Hyprland`, the broker loads that config
  and prefers the Hyprland backend with GTK fallback.
- Official wiki: `hyprland-session.target` is integrated into Hyprland and
  exists for services such as `xdg-desktop-portal`
  (https://wiki.hypr.land/configuring/extra/systemd/).

This means eswm already matches the *kind* of export Hyprland does, through
`src/session_env.rs`, but that export happens only after the compositor process
starts. SDDM/login autostart can activate the broker first; it then caches
`Tacit:Hyprland` for its process lifetime. A later systemd/D-Bus export cannot
retroactively change that running broker. Hyprland avoids the race by exporting
before `exec-once` and by session-target ordering, not by detecting and
restarting an already-stale broker.

## TDD Fix Plan

The immediate operator-side workaround is complete and verified. The operator
chose the durable fix: after eswm exports its identity, reconcile a stale portal
broker by checking its environment and restarting portal services only when the
broker still carries a different desktop or Wayland socket. The whole step must
be skipped by `ESWM_NO_SD_VARS`.

1. **RED**: Add a testable pure predicate that decides whether a captured
   portal-broker environment matches eswm's session identity (expected desktop
   name and Wayland socket). It must reject `Tacit:Hyprland` / `wayland-1` and
   accept `eswm` / `eswm-test`.
   **GREEN**: Implement the predicate in a small session/portal helper module.
   **verify**: `cargo test portal_env`.

2. **RED**: Add a test that the chosen remediation command is an explicit,
   opt-out-guarded action and never runs when the broker already matches.
   **GREEN**: Wire a reconciliation step that runs only after successful
   identity export, logs what it did, and respects `ESWM_NO_SD_VARS`.
   **verify**: `cargo test portal_reconcile`.

3. **RED**: Add a live UAT row for SDDM login with portal autostart: broker
   env matches eswm before the first picker request.
   **GREEN**: Operator confirms picker works without a manual restart.
   **verify**: updated `specs/verifications/uat-2026-11-28-e11-phase0-live-drm.md`.

**REFACTOR**: Keep the reconciliation behind a small adapter so no
distro-specific command leaks into the compositor core.

## Acceptance Criteria

- [x] Immediate workaround restores the picker; operator confirmed.
- [x] Hyprland comparison recorded with source and wiki evidence.
- [x] Durable remediation chosen by operator: startup reconciliation after identity export.
- [ ] Broker environment matches eswm on a fresh SDDM login before first picker use.
- [ ] `ESWM_NO_SD_VARS=1` still skips external changes.
- [ ] All new tests pass and existing tests stay green.

## Resolution

Immediate workaround applied 2026-11-28: restarted `xdg-desktop-portal.service`
and `xdg-desktop-portal-gtk.service`, stopped the stale Tacit D-Bus backend,
and verified both portal processes carry eswm identity. Operator confirmed the
file picker works again. Durable fix chosen: guarded startup reconciliation of
a stale portal broker; implementation pending on `fix-portal-broker-env`.
