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

1. **[x] RED/GREEN**: A pure predicate decides whether a captured portal-broker
   environment matches eswm's desktop name and Wayland socket. It rejects
   `Tacit:Hyprland` / `wayland-1` and accepts `eswm` / `eswm-test`.
   **verify**: `cargo test portal_env` passed; RED gate verified in isolation.

2. **[x] RED/GREEN**: The remediation is an explicit, opt-out-guarded action
   that never runs when the broker already matches or cannot be read. The step
   is wired after identity export, logs what it did, and respects
   `ESWM_NO_SD_VARS`.
   **verify**: `cargo test portal_reconcile` passed; RED gate verified in
   isolation.

3. **[~] RED**: A live UAT row for SDDM login with portal autostart now exists:
   broker env matches eswm before the first picker request. **GREEN** remains
   operator-only after installing the new build.
   **verify**: `specs/verifications/uat-2026-11-28-e11-phase0-live-drm.md` rows
   11-12.

**REFACTOR**: The reconciliation stays in `src/session_env.rs`, the existing
external-environment adapter, so no distro-specific command leaks into the
compositor core. No dynamic D-Bus backend unit is guessed or stopped.

## Durable implementation (2026-11-28)

On branch `fix-portal-broker-env`:

- `PortalBrokerEnv::matches_identity` requires both `XDG_CURRENT_DESKTOP=eswm`
  and the eswm `WAYLAND_DISPLAY`.
- `portal_reconcile_action` returns `OptedOut`, `BrokerUnavailable`, `Current`
  or `Restart`. Only `Restart` runs commands. An empty or identity-free
  snapshot is `BrokerUnavailable`; a restart needs a contradicting identity
  key.
- `reconcile_portal_broker` reads `MainPID` from
  `xdg-desktop-portal.service`, parses `/proc/<pid>/environ`, and restarts
  `xdg-desktop-portal.service` and `xdg-desktop-portal-gtk.service` through
  `systemctl --user restart`. It never logs env values.
- `src/udev.rs` calls the step only after `export_to_user_session` returns an
  export scope; the opt-out returns no scope and the reconciler checks the
  opt-out again defensively.
- `docs/session.md` documents the new behavior and the operator-only broker
  check.

## Acceptance Criteria

- [x] Immediate workaround restores the picker; operator confirmed.
- [x] Hyprland comparison recorded with source and wiki evidence.
- [x] Durable remediation chosen by operator and implemented: startup reconciliation after identity export.
- [x] Broker environment matches eswm on a fresh SDDM login before first picker use (UAT row 11 PASS_OPERATOR 2026-11-29; operator reported `working` after installing the rebuilt build).
- [x] `ESWM_NO_SD_VARS=1` still skips external changes (unit-covered by `portal_reconcile_is_opt_out_guarded_and_restarts_only_stale`; live opt-out UAT rows 9 and 12 remain N_A).
- [x] All new tests pass and existing tests stay green.

## Validation (local, 2026-11-29)

- Originally failing tests now pass: `cargo test portal_env`,
  `cargo test portal_reconcile`.
- Full suite: `cargo test` — 357 passed, 0 failed.
- Lint/typecheck/build: `cargo clippy --all-targets`, `cargo build` — clean.
- Spec gates: `python3 scripts/spec-lint.py`, YAML parse for `state.yaml` and
  `bugs/registry.yaml`, and `git diff --check` — clean.
- Hardening: the broker snapshot keeps only the keys published by
  `SessionIdentity`, the decision keys live in one constant, the decision is
  pure, the action application takes an injectable runner, and
  `ESWM_NO_SD_VARS` is checked both in the caller and the decision helper. The
  opt-out test proves the observer is never called. Audit record:
  `specs/verifications/AUDIT-PORTAL-BROKER-ENV.md` — PASS.
- Defect-class sweep: eight production user-manager/D-Bus command sites
  reviewed; artifact at
  `specs/verifications/generalize-sweep-BUG-2026-11-28T224500-PORTAL-BROKER-ENV.json`
  and `verify-generalize-sweep.sh` PASS. No sibling stale-service case found.
- Independent review: dual-blind AND gate PASS at round 4/5 on
  `49480bf..d537a62`; both reviewers 100% with zero must-fix and zero should-fix.
  Response record: `specs/verifications/REVIEW-RESPONSE-PORTAL-BROKER-ENV.md`.
- Behavioral proof: UAT row 11 PASS_OPERATOR on 2026-11-29. The operator
  installed the rebuilt `044a1de` build, logged in through SDDM, checked the
  broker environment before first picker use, and reported `working`. No
  manual portal restart was used as the PASS proof.

## Resolution

**Fixed:** 2026-11-29T00:44:46+05:30

**Root cause confirmed:** the D-Bus-activated portal broker cached another
compositor's identity before eswm exported its own, so the broker chose a
backend connected to the old Wayland socket.

**Fix applied:** after identity export, eswm reads the broker's `MainPID` and
only the announced identity keys from `/proc/<pid>/environ`, then restarts only
`xdg-desktop-portal.service` and `xdg-desktop-portal-gtk.service` when a
contradicting identity key is present. Opt-out, unreadable and identity-free
snapshots skip the restart. No dynamic backend unit is guessed.

**Hardening added:** pure decision enum, single decision-key constant,
injectable observer and action runner, static command argv, identity-key-only
env parsing, defensive `MainPID` parsing, defect-class sweep, and dual-blind
review.

**Evidence:** targeted tests 1/1 + 1/1 + 18/18; full suite 357 passed;
`cargo clippy --all-targets`, `cargo build`, spec-lint, YAML/JSON parse, sweep
verifier and `git diff --check` clean. UAT row 11 PASS_OPERATOR after the
rebuilt `044a1de` build; operator reported `working`.

**Commit:** `044a1de` (`docs(bug): record dual-blind review PASS`), with the
production fix at `d537a62`. Branch `fix-portal-broker-env` is local; merge and
push decisions remain open.
