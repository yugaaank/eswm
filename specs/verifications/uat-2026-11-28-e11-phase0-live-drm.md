# UAT handoff — e11 Phase 0 session identity (live DRM)

Date prepared: 2026-11-28
Branch: `e11-proper-de-phase0` (HEAD `1ce9ff1`)
Operator: **you**. Unit tests prove the command shapes, ownership tracking and
child env; only a real session proves a GTK/Qt file picker picks eswm.

## Safety first

- Run from a real TTY (VT), **not** inside an existing Wayland/X11 session.
  eswm grabs the VT; two compositors in one session is a bad time for everyone.
- Keep a second TTY (Ctrl+Alt+F3) open for recovery.
- Nothing is pushed or merged. The branch stays local until you say otherwise.

## Setup (once)

```sh
cd /home/yugaaank/Projects/eswm
cargo build
install -Dm644 resources/eswm-portals.conf \
  /usr/share/xdg-desktop-portal/eswm-portals.conf
command -v systemctl dbus-update-activation-environment xdg-desktop-portal-gtk
```

If a portal backend package is missing, install it first; the config only
selects a backend, it does not provide one.

## Run A — normal startup

On the TTY, with `ESWM_NO_SD_VARS` unset:

```sh
cd /home/yugaaank/Projects/eswm
./target/debug/eswm
```

In a second TTY, logged in as the same user:

```sh
systemctl --user show-environment | grep -E '^(WAYLAND_DISPLAY|XDG_CURRENT_DESKTOP|XDG_SESSION_TYPE|XDG_SESSION_DESKTOP)='
tail -f "${XDG_STATE_HOME:-$HOME/.local/state}/eswm/eswm.log"
```

Optional D-Bus activation env check (needs a recent dbus-daemon):

```sh
dbus-send --session --dest=org.freedesktop.DBus --type=method_call --print-reply \
  /org/freedesktop/DBus org.freedesktop.DBus.GetEnvironment
```

## Run B — opt-out

Quit Run A, then start with the escape hatch:

```sh
ESWM_NO_SD_VARS=1 ./target/debug/eswm
```

Expect a `skipping systemd/D-Bus session export` warning in the log and no
change to `systemctl --user show-environment`.

## Checklist — record PASS / FAIL / N_A for each

| # | Check | Expected | Result |
|---|-------|----------|--------|
| 1 | eswm starts on a TTY | No VT grab conflict; compositor reaches its normal ready state | PASS (agent: pid 413364, layers and toplevels in log) |
| 2 | systemd user env | All four vars listed with `eswm-test` / `eswm` / `wayland` / `eswm` | PASS (agent: `show-environment`) |
| 3 | D-Bus activation env | Same four vars in the activation environment | PARTIAL (agent: `dbus-update-activation-environment` returned success with no warning; `org.freedesktop.DBus.GetEnvironment` is unsupported by this dbus-daemon, so direct read was impossible) |
| 4 | Child identity | Keybind-spawned app inherits eswm values | PASS (agent: kitty pid 414464 has all four vars plus `TERMINAL=kitty`; pre-existing kitty 62834 keeps its Hyprland values as expected) |
| 5 | File picker stays home | GTK/Qt pickers appear on eswm | PASS (operator: clean `eswmdev` session, Super+V check; picker on eswm) |
| 6 | Portal backend | Picker uses the GTK backend from `eswm-portals.conf` | PASS in clean `eswmdev` session (operator: portal daemons show `eswm` / `eswm-test`) |
| 7 | Capture claim | A screen-share request gets no backend from eswm | PASS (operator: `Super+s` call failed with "No such interface ... ScreenCast", so no backend is exported) |
| 8 | Clean shutdown | Quit with Super+Alt+Backspace; only eswm-owned vars disappear | PASS (operator: pre-restore build showed no eswm vars after `Super+Alt+Backspace`; post-review build restored the external systemd/D-Bus values too, operator reported `its working i have confirmed`). |
| 9 | Opt-out startup | `ESWM_NO_SD_VARS=1` starts, logs the skip warning, leaves env untouched | N_A — operator explicitly skipped; no PASS claimed |
| 10 | Missing tool degradation | If a tool is unavailable, eswm still runs and logs a warning | N_A (both tools installed; no export warnings in log) |
| 11 | Stale broker reconciliation on SDDM login | Broker env says eswm before first picker; no manual restart | PASS_OPERATOR (2026-11-29: operator reported `working` after the rebuilt `fix-portal-broker-env` build; no manual portal restart used as proof) |
| 12 | Opt-out portal skip | `ESWM_NO_SD_VARS=1` leaves broker and portal services untouched | N_A — live opt-out startup skipped in row 9; unit-covered by `portal_reconcile_is_opt_out_guarded_and_restarts_only_stale` |

## Finding 1 — stale portal daemons bypass eswm-portals.conf

`xdg-desktop-portal` (pid 1383), `xdg-desktop-portal-gtk` (pid 1431) and
`xdg-desktop-portal-hyprland` (pid 1555) all started at 18:13, over two hours
before eswm (20:46). Their environments still say
`XDG_CURRENT_DESKTOP=Tacit:Hyprland` and `WAYLAND_DISPLAY=wayland-1`.
There is no `tacit-portals.conf`, so the portal falls back to
`hyprland-portals.conf` (`default=hyprland;gtk`) and the Hyprland backend is
already connected to `wayland-1`.

Exporting the session identity updates the user bus, but it cannot retroactively
change a daemon that is already running. `eswm-portals.conf` is installed
correctly; it only takes effect once the portal daemons are restarted with the
new environment. This reproduces the original "file picker opens in Hyprland"
symptom in a transition session where both compositors are alive.

Suggested experiment (operator, disruptive — restarts portal services):

```sh
systemctl --user restart xdg-desktop-portal.service xdg-desktop-portal-gtk.service xdg-desktop-portal-hyprland.service
tr '\0' '\n' < /proc/$(pgrep -n xdg-desktop-portal)/environ | grep -E '^(WAYLAND_DISPLAY|XDG_CURRENT_DESKTOP)='
```

After that, a GTK/Qt file picker should route through GTK on `eswm-test`.
The clean dev-user session below confirms the config works without restarting
anything. Phase 0 therefore documents the fresh-login requirement instead of
adding a startup portal restart (see `docs/session.md`).

Row 10 is N_A because both tools are installed. The "user edit wins"
rule is proven by unit test `session_env::tests::restore_only_owned_vars`, not
by this live run — do not try to fake it by editing the user manager mid-run.

## Clean dev-user session — rows 5-8 closed

The operator created a throwaway `eswmdev` user and copied the eswm and
Noctalia configs into its home. That gives a fresh `systemd --user` manager and
D-Bus session without ending the Hyprland session. `/usr/local/bin/eswm-dev` is
a shared copy of the built binary because `/home/yugaaank` is mode 700.

A one-key checker at `/usr/local/bin/eswm-check` is bound to `Super+V`. It
shows the session and portal environments in a Zenity dialog, then opens a GTK
file chooser with `GTK_USE_PORTAL=1`. The operator confirmed:

- dialog shows `XDG_CURRENT_DESKTOP=eswm` and `WAYLAND_DISPLAY=eswm-test`,
  with no `Tacit:Hyprland` or `wayland-1`;
- portal daemons carry the same eswm values;
- the file picker opens on eswm;
- `Super+s` gets "No such interface ... ScreenCast" at the portal object,
  so no screen-capture backend is claimed;
- `Super+Alt+Backspace` quits cleanly and `eswm-env` shows no identity vars.

Rows 5-8 are closed in a clean login session. Row 9 was explicitly skipped by
the operator; the opt-out path has no live PASS and no unit coverage. Finding 1 still describes
the transition-session caveat: stale Hyprland portal daemons survive a TTY
switch because `eswm-portals.conf` is read only at portal startup. No portal
services were restarted by the agent.

## Post-review addition (2026-11-28)

A release review found that the pre-restore build cleaned only eswm's own
process environment; the systemd user and D-Bus activation values survived a
quit. Steps 6-8 in `e11s01-session-identity.md` add caller-env preservation,
external snapshot/restore and guard-path coverage. Those paths are green under
`cargo test` (350 passing), and the operator subsequently ran the post-review
build in the clean `eswmdev` DRM session and reported `its working i have
confirmed`. Row 8 now records that operator PASS for the external restore. The
agent session still does not start or quit eswm: it would rather keep its VT
than become a brick (ADR-0002). The D-Bus empty-string caveat below remains
true for values that were absent before eswm started.

## SDDM session switch — operator confirmed (2026-11-28)

The operator installed the session entry manually as
`/usr/share/wayland-sessions/eswm.desktop` with `Exec=/usr/bin/eswm`, switched
to **eswm** from the SDDM greeter, and reported: `im in eswm by adding it to
sddm and switching to it, i can open file picker in it`. This extends rows 5
and 6 to the display-manager path: the clean SDDM login gives eswm the seat and
a fresh user manager, and the file picker stays on eswm. No portal services
were restarted by the agent, and no code changed for this check. The session
file itself is only a launch entry; binary updates still need a rebuild,
reinstall and fresh login.

## Durable stale-broker reconciliation — live UAT pending

Bug `BUG-2026-11-28T224500-PORTAL-BROKER-ENV` traced the SDDM picker failure to
a broker that cached `XDG_CURRENT_DESKTOP=Tacit:Hyprland` and
`WAYLAND_DISPLAY=wayland-1` before eswm exported its own identity. The operator
chose startup reconciliation. After identity export, eswm reads the running
broker's process environment and restarts the portal broker plus GTK backend
only when that environment still names another desktop or socket. A broker that
already matches eswm, an unreadable broker, and `ESWM_NO_SD_VARS=1` all skip
the restart.

Operator-only acceptance for row 11, after installing the new build and
logging in through SDDM:

```sh
pid=$(systemctl --user show --property=MainPID --value xdg-desktop-portal.service)
tr '\0' '\n' < "/proc/$pid/environ" | grep -E '^(WAYLAND_DISPLAY|XDG_CURRENT_DESKTOP)='
```

Expected: `WAYLAND_DISPLAY=<eswm socket>` and `XDG_CURRENT_DESKTOP=eswm` before
the first file picker request. Then open a GTK file picker without restarting
anything. Do not use the old manual restart command as the PASS proof: the
compositor must perform the reconciliation itself. The agent does not start or
quit eswm, grab the VT, or restart live portal services.

Operator evidence 2026-11-29: after installing the rebuilt `044a1de` build and
running the row 11 procedure, the operator reported `working`. This closes the
durable-fix behavioral gate; the unit suite supplies the guard against
recurrence.

## Evidence to attach

- `systemctl --user show-environment` output during Run A and after shutdown.
- `eswm.log` excerpts for the export warnings and the opt-out skip warning.
- Screenshot or window listing showing the file picker on eswm.
