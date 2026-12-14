# Lerp shell on eswm — port notes

**Date:** 2026-12-14
**Repos:** `~/Projects/lerp` (branch `eswm-support`), `~/Projects/mac`
(branch `eswm-support`), eswm branch `feat/lerp-eswm-support`.
**User config backup:** `~/.config/eswm/config.lua.bak-2026-12-14-214210-lerp-preport`
(+ full-dir `~/.config/eswm.bak-lerp-preport-2026-12-14-214210`). Swap back:
copy the `.bak` over `config.lua`, then `esctl reload`.

## What runs

Stock Quickshell 0.3.2 (`qs -p ~/Projects/mac/desktop/shell.qml`) on eswm,
with `QML_IMPORT_PATH` staging (`~/Projects/lerp/eswm/qml-import`) putting
the patched `Lerp.Core` / `Look.Surface` / `UI` modules first and the
installed share dir behind it for the C++ `Lerp.System/Settings/Files`
plugins. Launch and IPC use `--path` form because Quickshell ignores named
configs while `~/.config/quickshell/shell.qml` exists.

`~/.config/eswm/config.lua` (canonical: `~/Projects/lerp/eswm/config.lua`)
autostarts it, binds shell keys through the existing `qs ipc` targets
(spotlight/settings/switcher/overview/wallpapers/forcequit/screenshot/
hardware/bar), keeps eswm-native Alt+Tab, and turns on e22 layer glass for
the `lerp-*` namespaces (`liquid`/`liquidbar` presets, blur 24).

## Architecture

One new singleton, `Lerp.Core.CompositorBackend`
(`core/qml/Lerp/Core/CompositorBackend.qml`), presents the Hyprland-shaped
models Lerp services already read (`toplevels`/`monitors`/`workspaces`
with `lastIpcObject` geometry, `focusedWorkspace`, `focusedMonitor`,
`byWayland`, `monitorForScreen`, `dispatch`, `hyprRequest`).

- Hyprland mode: normalized views over the real `Quickshell.Hyprland`.
- eswm mode (`XDG_CURRENT_DESKTOP=eswm`): same shapes from `esctl state`
  polls (400 ms), `wayland` matched to `ToplevelManager` by appId+title,
  and `dispatch('hl.dsp.*')` strings translated to esctl commands
  (focus window/workspace/class, minimize set/unset, move, move_to,
  resize, float, fullscreen_state, toggle_special → un-minimize all).
  Hyprland-only verbs (`bring_to_top`, `set_prop`, `hl.config` pushes,
  dpms, `eval …`) are silent no-ops.

Load-bearing services migrated to the backend: ShellState, WorkspaceService,
SwitcherService, OverviewService, MenuService, DisplayService, Icons,
PrivacyService, PluginOverlay, GlassPolicy (eswm: `nativeLiquidSupported`
forced true so shell paints tint panes and eswm's e22 shader does the
refraction; no socket probes), GamingService, ForceQuitService (eswm:
synchronous `clientsIpc()`), KeyboardLayoutService / DesktopToolsService /
HyprConfigService / Idle / TitleBars (eswm guards; input ownership stays
in `config.lua`). Mac look migrated: Dock, DockWindowController,
DockTearWindow, DockMonitorTracker (eswm: backend monitors/clients with
fingerprint-gated `monData`), BarStrip, BarWindow, PolkitApp, SystemModal,
GlobalShortcutsDialog, DockWindow, WorkspaceTip, OverviewWindow,
DesktopSurface (workspace-change sheet closing via backend).

eswm-side additions (this branch):

- `window.minimize` control command `{id, minimized?}` — set-on-change
  semantics mirroring `should_toggle_minimize`; bare call toggles.
- `minimized` and `pid` (socket credentials) in `window.list` JSON.
- `esctl minimize <id> [set|unset]`.

Lock: `~/Projects/lerp/eswm/lock.sh` launches the one-shot LerpLock config
via `--path`; it requests `ext-session-lock` at startup. Upstream
`lock-via-ipc.sh`/watchdog target `qs -c LerpLock`, which this machine's
top-level `~/.config/quickshell/shell.qml` shadows.

## Verification (2026-12-14)

- eswm preflight: clippy clean for touched files, **525 tests pass**
  (incl. new `control_window_minimize_sets_state_and_reports_minimized`,
  esctl plan tests), build ok.
- Backend harness (fake `esctl` + canned state under live `qs`): models
  normalize correctly (bare-hex address, pid, workspace membership,
  focused output/monitor) and all 9 dispatch translations emitted the
  expected esctl commands; Hyprland-only verbs stayed silent.
- Shell load test under the Hyprland session, both backend modes:
  `Configuration Loaded`, no QML TypeError/ReferenceError except the
  pre-existing upstream `uiBoldFontLoader is not defined`
  (`mac/desktop/shell.qml:46`, unfixed upstream — defined nowhere).
- Live IPC: `spotlight toggle`, `switcher next/cancel`,
  `overview mission/close` via the exact `--path` commands the Lua binds
  use — all exit 0, no QML errors.
- `~/Projects/lerp`: `sh tests/run.sh` green.
- `~/Projects/mac`: full suite green except `lock-watchdog` /
  `lock-hardening`, which fail identically on clean `main` in this
  environment (`qs -c LerpLock` shadowed by top-level `shell.qml`) —
  pre-existing, not this port. Patched-service smokes (glass-policy 474,
  switcher 84, display 301, menu 302, privacy 142, keyboard 101,
  desktop-tools 264, titlebars 70 checks) pass with a new
  `CompositorBackend` test stub forwarding to the recording Hyprland stub.

Not verified: live eswm (DRM) session — cannot run nested (VT grab).
First eswm login is the real UAT: bar/dock paint, glass behind panes,
dock minimize/restore, lock screen, screenshot region, overview previews.

## Known gaps / follow-ups

- Genie minimize: eswm minimize shrinks toward the bottom edge (e15s05);
  warping into the dock icon needs a dock-anchor motion (separate story).
- Titlebars: eswm strip disabled (`titlebar_height(0)`); hyprlerp's
  floating mac-titlebar has no eswm equivalent yet.
- Glass shape: alpha-mask layer glass landed 2026-12-14 (same day
  follow-up, after rect-quad UAT looked bad): each glassed layer surface
  is rendered alone into a cached mask texture (hard alpha + blurred
  copy, keyed by commit, 50 ms throttle while animating), and the e22
  shader derives coverage/rim/bevel from the mask gradient — glass now
  follows the painted pill/bubble outline. Rect path remains as
  fallback when no mask renders. Still open: subsurface overflow
  outside the surface rect is clipped in the mask; backdrop snapshot
  does not track layer commits yet (`src/backdrop.rs` BackdropKey) —
  frost can lag one commit behind animating layer glass. First live
  UAT (2026-12-14) caught the mask V axis mirrored inside the surface
  rect — glass drawn a surface-height away from its pane — because the
  shader flipped Y against smithay's flip180 offscreen projection;
  fixed same day by sampling v with coords.y (gradient Y negated).
- Lerp switcher commits on key-release upstream; Lua binds have no
  release hook, so eswm-native Alt+Tab remains the daily driver and the
  Lerp switcher is bound to Super+Tab by press.
- Overview window previews degrade when the Wayland match misses
  (duplicate appId+title windows); actions still go by numeric id.
- Output scale/mode/position: `esctl state` carries geometry only —
  DisplayService mode edits are focus-only no-ops on eswm.
- Keyboard layout indicator: no `j/devices` equivalent; badge stays
  inactive on eswm until config.lua exposes layout state.
- `uiBoldFontLoader` ReferenceError is upstream mac `main` breakage,
  left untouched.
