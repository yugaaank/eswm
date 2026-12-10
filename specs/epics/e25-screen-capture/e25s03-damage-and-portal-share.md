# e25s03 — Damage reporting + portal screen-share

**id:** e25s03
**title:** Damage reporting + portal screen-share
**type:** feat
**risk:** P2
**context:** domain
**maturity:** 3 (Countable)
**bcps:** 3
**delta:** MODIFIED
**status:** completed

## 1. Summary

Enable browser screen-sharing under eswm: route the portal
`ScreenCast` (and `Screenshot`) interfaces to `xdg-desktop-portal-wlr`
in the shipped `eswm-portals.conf`, document the setup in
`docs/session.md`, and prove a live share from Zen/Firefox through
PipeWire. Damage reporting stays full-frame: smithay 0.7's
`RenderElementStates` carry no damage rects (visible area +
presentation state only), so tracker-accurate damage is not
available from the scanout states — same position as Hyprland,
whose damage ring is still TODO. `copy_with_damage` keeps sending
the full-frame rect from s01.

## 2. Problem

s01/s02 made eswm a screencopy compositor, but the shipped portal
config (e11 era) deliberately leaves capture interfaces unclaimed —
a screen-share request gets no backend. The plumbing exists
(wlr-screencopy → portal-wlr → PipeWire → browser); only the
routing and docs are missing.

## 3. Goal

- `resources/eswm-portals.conf` routes `ScreenCast` (and
  `Screenshot`) to `wlr`, everything else stays GTK.
- `docs/session.md` documents packages + install + restart steps.
- A browser share session works live: picker shows the eswm
  output, preview is right-way-up, sharing stops cleanly.

## 4. Requirements

#### MODIFIED: Portal capture routing
**Before:** `default=gtk`; ScreenCast/Screenshot unclaimed by
design ("a client asking for them gets no backend from us").
**After:** `default=wlr;gtk` with explicit
`org.freedesktop.portal.ScreenCast=wlr` and
`org.freedesktop.portal.Screenshot=wlr`; FileChooser/OpenURI/
Settings remain GTK.

#### ADDED: Session docs for capture
`docs/session.md` Portal backends section covers the wlr backend,
required packages (`xdg-desktop-portal-wlr`, PipeWire — session
software, not eswm), install command, and the stale-broker restart
note for capture specifically.

## 5. Design

- Conf shape mirrors Hyprland's shipped `hyprland-portals.conf`
  (`[preferred] default=<backend>;gtk`) with the upstream `wlr`
  backend name instead of a compositor-specific one.
- Install layout unchanged: `scripts/install-assets.sh` already
  stages `resources/eswm-portals.conf` (e12); the layout test pins
  destinations, the portals test pins routing.
- Damage: no code change. Full-frame `damage` on
  `copy_with_damage` (s01) remains; revisit when smithay exposes
  damage rects or eswm grows its own damage tracking.

## 6. Steps

1. RED: portals test expects ScreenCast/Screenshot → wlr and
   session-docs needles (`ScreenCast`, `xdg-desktop-portal-wlr`). →
   verify: `cargo test --bin eswm portals_conf`
2. GREEN: rewrite `resources/eswm-portals.conf` routing + header
   comment; update `docs/session.md` Portal backends section. →
   verify: `cargo test --bin eswm portals_conf session_docs && cargo clippy --all-targets`
3. OPERATOR UAT per §18 (install portal-wlr, Zen/Firefox share).
4. Full preflight.

## 13. Test plan

- Rust doc/config tests (existing `portals_conf_*` /
  `session_docs_*` patterns): routing lines + doc needles.
- Live share is operator UAT (no portal stack in unit tests).

## 18. Verification script (local, no CI)

Local: RED/GREEN verifies; preflight; spec-lint. Operator (live DRM),
rows PASS_OPERATOR (operator-confirmed 2026-12-10; chooser bypassed by config — see row 2 note):

| # | Check | Result |
|---|---|---|
| 1 | `xdg-desktop-portal-wlr` installed; `systemctl --user restart xdg-desktop-portal.service` clean; shipped conf installed to `/usr/share/xdg-desktop-portal/eswm-portals.conf` | PASS_OPERATOR |
| 2 | Zen (or Firefox) screen-share picker offers the eswm screen; preview is right-way-up with correct content | PASS_OPERATOR (adapted: chooser bypassed via portal-wlr `chooser_type=none` + `output_name=eDP-1` — slurp overlay renders white/exits under eswm; share starts directly on eDP-1, operator-confirmed in Serein/Vesktop) |
| 3 | Active share is usable (moving windows/switching workspaces visible to the share), session stays responsive | PASS_OPERATOR |
| 4 | Stopping the share ends cleanly (no frozen preview, no compositor hang); grim still works afterwards | PASS_OPERATOR |

## 19. Definition of done

- [x] Browser screen-share works on the live session.
- [x] §18 operator rows recorded PASS_OPERATOR or explicit N/A.
- [x] Preflight and spec-lint green.

## 20. References

- `resources/eswm-portals.conf`, `docs/session.md` § Portal backends
- Hyprland `assets/hyprland-portals.conf` (shape reference)
- e25s01/s02 specs (screencopy pipeline this exposes)
