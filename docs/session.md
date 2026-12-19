# Session identity and portals

eswm runs only on DRM/libseat. Start it from a TTY: switch with
`Ctrl+Alt+F3`, log in, then run `eswm`. Do **not** start it from inside an
existing Wayland or X11 session — the VT grab would take over that session.

## Start from SDDM

To make eswm selectable in the display-manager session picker, install a
Wayland session entry. SDDM reads `/usr/share/wayland-sessions/*.desktop`, and
the basename is the session name used for autologin:

```sh
sudo tee /usr/share/wayland-sessions/eswm.desktop >/dev/null <<'EOF'
[Desktop Entry]
Name=eswm
Comment=Easy Wayland compositor
Exec=/usr/bin/eswm
TryExec=/usr/bin/eswm
Type=Application
DesktopNames=eswm
EOF
```

`Type=Application` matches the other Wayland session entries on this machine;
SDDM classifies the file by its directory, not by that key. The desktop file is
a signpost, not a code-delivery service: rebuild and reinstall `/usr/bin/eswm`
after source changes, then log out and back in. Do not set
`DisplayServer=wayland` with `CompositorCommand=eswm` just to get a switchable
session — that changes the greeter compositor, not the user session list.

## What eswm announces

At startup eswm sets four variables in its own process and pushes them to the
systemd user environment and the D-Bus activation environment:

| Variable | Value | Why |
| --- | --- | --- |
| `WAYLAND_DISPLAY` | the eswm socket name (default `eswm-test`) | tells clients which compositor owns the display |
| `XDG_CURRENT_DESKTOP` | `eswm` | selects the portal config and desktop quirks |
| `XDG_SESSION_TYPE` | `wayland` | marks the session as Wayland |
| `XDG_SESSION_DESKTOP` | `eswm` | names the session for session managers |

Children started from keybinds or the Lua config inherit all four values.

Check the export from another TTY or a shell in the session:

```sh
systemctl --user show-environment | grep -E '^(WAYLAND_DISPLAY|XDG_CURRENT_DESKTOP|XDG_SESSION_TYPE|XDG_SESSION_DESKTOP)='
```

If `systemctl` or `dbus-update-activation-environment` is missing, or the user
bus is unavailable, eswm logs a warning and keeps running. Session export is
best-effort, not a startup gate.

## Opting out

Set `ESWM_NO_SD_VARS` before launching to skip the systemd and D-Bus exports:

```sh
ESWM_NO_SD_VARS=1 eswm
```

This is useful when another compositor owns the user session and you do not
want eswm to change its variables. eswm still sets its own in-process identity
so spawned children connect to the right socket; only the shared user
environment is left alone. The portal broker check is skipped too: eswm does
not restart portal services under this opt-out.

On a clean shutdown eswm restores the systemd user environment and clears the
D-Bus activation entries it added, but only for values that still match its
own. If you change one of them while eswm runs, your value wins and eswm leaves
it in place. D-Bus has no unset operation, so a variable that was absent before
eswm started is cleared to an empty string there; systemd unsets it outright.
This is why a file picker should stop RSVPing to the other compositor's party:
the session now says who is actually hosting.

## Portal backends

File choosers, URI opening and settings go to the GTK backend. Screen
sharing (`ScreenCast`) and portal screenshots go to the wlr backend,
which drives eswm's `zwlr_screencopy_manager_v1` (e25) into PipeWire —
that is what makes browser screen-share pickers offer the eswm screen.

Install the shipped config:

```sh
install -Dm644 resources/eswm-portals.conf \
  /usr/share/xdg-desktop-portal/eswm-portals.conf
```

Then give the wlr backend its chooser. Screen sharing picks a source through
`resources/portal-wlr-chooser.sh` (staged to `/usr/lib/eswm/portal-chooser.sh`
by `install-assets.sh`, driven by `esctl`):

```sh
mkdir -p ~/.config/xdg-desktop-portal-wlr
install -m644 resources/portal-wlr.conf ~/.config/xdg-desktop-portal-wlr/config
install -m644 resources/portal-wlr.conf ~/.config/xdg-desktop-portal-wlr/eswm
```

Beware a stale user override: `~/.config/xdg-desktop-portal/eswm-portals.conf`
outranks the system file above. An old copy that routes everything to GTK (or
omits `ScreenCast`) silently un-shares the screen — Discord opens its picker
and finds no sources. Keep it in step with `resources/eswm-portals.conf`, or
remove it and let the system file speak.

You need `xdg-desktop-portal`, `xdg-desktop-portal-gtk` and, for screen
sharing, `xdg-desktop-portal-wlr` plus a running PipeWire session
(`pipewire` + `wireplumber`). Qt applications normally use the Qt portal
frontend, which talks to the same backends; availability varies by
distribution.

After installing or changing the config, restart the portal services so
they re-read it (see the stale-broker section below):

```sh
systemctl --user restart xdg-desktop-portal.service \
  xdg-desktop-portal-wlr.service
```

Login race: if the wlr backend starts before eswm's socket exists it
crash-loops on `failed to connect to display` and hits systemd's start
limit, after which share requests fail instantly ("shared connection
ended before even starting" in Discord clients). Recover with:

```sh
systemctl --user reset-failed xdg-desktop-portal-wlr.service
systemctl --user start xdg-desktop-portal-wlr.service
```

Capture damage is full-frame for now (smithay 0.7 exposes no per-element
damage rects); sharing clients re-encode whole frames. Packaging of the
config is handled separately from the compositor (install-assets stages
it with the session entry).

## Stale portal brokers

Portal daemons are D-Bus-activated systemd user services. They read
`XDG_CURRENT_DESKTOP` and `eswm-portals.conf` once, when they start. Exporting
the session identity cannot change a portal daemon already started by another
compositor. This happens when the display manager activates the broker before
eswm announces itself.

When session export is enabled, eswm checks the running broker's environment.
If `XDG_CURRENT_DESKTOP` or `WAYLAND_DISPLAY` still names another
compositor, eswm restarts `xdg-desktop-portal.service`,
`xdg-desktop-portal-gtk.service` and `xdg-desktop-portal-wlr.service` (the
capture backend keeps its own cached identity too, so the broker alone is
not enough). A broker that already says `eswm` is left
alone, and an unreadable, absent or identity-free broker is not guessed at.
eswm does not try to stop dynamic D-Bus backend units by name; the restarted
broker chooses its backend from the fresh environment.

A fresh login is still the cleanest portal check, and a separate dev user on a
free VT gets its own systemd user manager and D-Bus session. To inspect the
broker by hand:

```sh
pid=$(systemctl --user show --property=MainPID --value xdg-desktop-portal.service)
tr '\0' '\n' < "/proc/$pid/environ" | grep -E '^(WAYLAND_DISPLAY|XDG_CURRENT_DESKTOP)='
```

## Verification from a live TTY

1. Start eswm with session export enabled.
2. Confirm the four variables with `systemctl --user show-environment`.
3. If a broker was already running, confirm its process environment now says
   `XDG_CURRENT_DESKTOP=eswm` and `WAYLAND_DISPLAY=<eswm socket>`.
4. Open a GTK or Qt application and trigger its file picker; it must stay in
   the eswm session without a manual portal restart.
5. Quit eswm cleanly and confirm only eswm-owned values were removed.
6. Restart with `ESWM_NO_SD_VARS=1` and confirm eswm starts, logs a skip warning,
   leaves the user environment untouched, and does not restart portals.
