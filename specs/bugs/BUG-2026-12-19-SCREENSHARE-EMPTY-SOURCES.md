# BUG-2026-12-19-SCREENSHARE-EMPTY-SOURCES: Discord screen share finds no sources on eswm

title: screen sharing offers no sources (empty picker) under eswm
status: fixed in tree 2026-12-19 (live workaround applied same day; operator UAT pending on rebuilt binary)
severity: medium
risk: low
scope: portal routing + portal-wlr chooser (session_env.rs, resources/, install-assets.sh)
reported_by: operator
date: "2026-12-19"

## 1. Reproduce

eswm session, Discord/Vesktop → Share Screen: the picker opens but offers no
monitors or windows. Journal shows portal-wlr
`[ERROR] - wlroots: no output found` after the chooser dies (python
JSONDecodeError tracebacks).

## 2. Root cause (three stacked faults)

1. **Shadowing user portal config.** `~/.config/xdg-desktop-portal/eswm-portals.conf`
   (written when eswm had no screencopy) routed everything to GTK and omitted
   ScreenCast, outranking the correct system `/usr/share/xdg-desktop-portal/eswm-portals.conf`
   shipped by `resources/eswm-portals.conf`. GTK has no ScreenCast backend, so
   the picker had no sources before any chooser ran.
2. **Hand-made chooser, dead path.** The portal-wlr simple chooser lived only
   in `~/.config/xdg-desktop-portal-wlr/chooser.sh` and hardcoded
   `~/Projects/eswm/target/debug/esctl`, which does not exist. Every share
   attempt produced an empty source list (`no output found`). The chooser was
   in no repo and staged by no installer.
3. **Stale-broker restart missed the wlr backend.**
   `portal_restart_commands()` restarted only the broker and GTK backend; an
   already-running `xdg-desktop-portal-wlr` kept the previous compositor's
   cached identity/config.

ESWM itself advertises `zwlr_screencopy_manager_v1`,
`ext-output-image-capture-source`, `ext-foreign-toplevel-image-capture-source`
and `ext-image-copy-capture` (verified with `wayland-info`), and PipeWire was
running throughout — the compositor capture path was never the problem.

## 3. Fix

- `resources/portal-wlr-chooser.sh`: canonical chooser in-tree; resolves
  `esctl` via PATH then known install locations, fails quietly (exit 1, no
  tracebacks) on any parse problem. Staged by `scripts/install-assets.sh` to
  `/usr/lib/eswm/portal-chooser.sh`.
- `resources/portal-wlr.conf`: template for
  `~/.config/xdg-desktop-portal-wlr/{config,eswm}` with
  `chooser_cmd=/usr/lib/eswm/portal-chooser.sh`.
- `src/session_env.rs`: `portal_restart_commands()` now also restarts
  `xdg-desktop-portal-wlr.service`; unit tests updated (3 restarts).
- `docs/session.md`: chooser install steps + warning that a stale user
  `eswm-portals.conf` shadows the system routing.
- kit `install.sh`: installs the three portal packages plus `zenity`,
  restarts wlr in the generated autostart (fresh + upgraded configs, and
  adds the line where a hand-written config has none), writes the portal-wlr
  chooser config pointing at eswm's staged chooser or kit's bundled
  `scripts/portal-wlr-chooser.sh` (never clobbering a chooser_cmd the person
  already set), and warns on a shadowing user `eswm-portals.conf` without
  ScreenCast=wlr. Uninstall removes only kit-shaped portal config files.
- Packaging tests in `src/main.rs` pin the staged chooser path and the
  chooser/config contract.

## 4. Verify

- Live workaround (same day, pre-fix): user `eswm-portals.conf` rewritten to
  route ScreenCast/Screenshot to wlr, chooser ESCTL pointed at
  `~/.local/bin/esctl`, portal services restarted → chooser pipelines parse,
  ScreenCast `AvailableSourceTypes = 3` (monitor + window).
- `cargo test portal` + packaging tests green (see commit).
- Operator UAT pending: rebuilt binary + staged assets, fresh Discord share.
