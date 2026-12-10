# e26s01 — Ext foreign toplevel list global + snapshot sync

**id:** e26s01
**title:** Ext foreign toplevel list global + snapshot sync
**type:** feat
**risk:** P2
**context:** domain
**maturity:** 3 (Countable)
**bcps:** 4
**delta:** ADDED
**status:** completed

## 1. Summary

Add smithay's `ForeignToplevelListState` (`ext-foreign-toplevel-list-v1`,
version 1) to `State` and sync it from the same `ForeignSnapshot`
diff the wlr foreign-toplevel manager already consumes each tick:
one ext handle per window, identifier/title/app_id on open,
title/app_id updates on change, `closed` + removal on close.

## 2. Problem

Portal screen-share pickers (portal-wlr) enumerate windows through
the ext list; eswm only advertises the older wlr variant (e17, for
Quickshell/waybar buttons), so share pickers can only offer whole
outputs. Hyprland advertises the ext list; COSMIC uses it for its
picker dialog.

## 3. Goal

- `wayland-info` lists `ext-foreign-toplevel-list-v1` v1.
- `lswt` (when installed) lists live windows with titles matching
  `esctl windows`; renames/closes track live.
- The zenity share picker gains window entries if portal-wlr feeds
  them in dmenu mode with the ext list present (verified at UAT;
  whole-screen entries remain regardless).

## 4. Requirements

#### ADDED: Ext list global + sync
`ForeignToplevelListState::new::<State>` at init; per-tick sync in
`flush_events` beside the wlr sync, driven by the same
`sync_diff` ops. Ext handles carry title/app_id only (the ext
protocol has no state event — state-only changes send nothing).

#### ADDED: Update suppression helper
`ext_handle_updates(sent, snapshot) -> (title_changed, app_id_changed)`
pure helper + tests; `done` sent only when title/app_id changed.

## 5. Zoom-out (modules touched)

- **`src/foreign_toplevel.rs`** — purpose: wlr manager state +
  snapshot diff. Callers: `main.rs` flush_events sync, handle
  requests. Contracts: diff ops in snapshot order, closes last;
  closed handles inert. Ext sync reuses the same diff + snapshot
  types (additive).
- **`src/main.rs` State/flush_events** — purpose: globals +
  per-tick sync. Contract: sync never panics across the boundary
  (Dec-10 teardown guards stay).

Blast radius: **Medium** (additive global + one sync call beside
the existing wlr sync; no render-path changes).

## 6. Design

- `ExtForeignToplevelSync` in `foreign_toplevel.rs`:
  `BTreeMap<WindowId, (ForeignToplevelHandle, EntrySnapshot)>`
  plus `cleanup_closed_handles` from the list state each sync.
- Open: `list_state.new_toplevel(title, app_id)` (smithay sends
  identifier/title/app_id/done per instance itself), record sent
  snapshot. Update: `send_title`/`send_app_id` per changed field,
  then `send_done` only if something changed. Close:
  `list_state.remove_toplevel(&handle)` (sends closed).
- Identifiers are smithay-generated random strings (stable for the
  handle's life) — portal-wlr/lswt map back through the same
  binding, so no custom id scheme needed.

## 7. Steps

1. RED: `ext_handle_updates` suppression tests (title change,
   app_id change, state-only change sends nothing). → verify:
   `cargo test --bin eswm ext_handle`
2. GREEN: ext state + sync struct + State wiring + flush_events
   call. → verify: `cargo test --bin eswm ext_handle && cargo clippy --all-targets`
3. OPERATOR UAT per §18.
4. Full preflight.

## 13. Test plan

- Pure: update-suppression truth table (existing `sync_diff`
  tests cover op generation).
- Live listing is operator UAT (`wayland-info`, `lswt`, picker).

## 18. Verification script (local, no CI)

Local: RED/GREEN verifies; preflight; spec-lint. Operator (live DRM),
rows recorded 2026-12-10 (operator + agent verification):

| # | Check | Result |
|---|---|---|
| 1 | `wayland-info` lists `ext-foreign-toplevel-list-v1` v1 alongside the wlr manager | PASS_OPERATOR (agent-verified via wayland-info in live session) |
| 2 | `lswt` (if installed) lists the same windows as `esctl windows`, titles track renames, closed windows disappear | N/A_OPERATOR (lswt not installed; enumeration verified via wayland-info + esctl ext identifiers) |
| 3 | Share picker (zenity via portal-wlr) offers window entries where portal-wlr feeds them; whole-screen share still works | PASS_OPERATOR (picker lists windows via zenity wrapper; window capture falls back to monitor pending e27 ext-image-capture-source) |
| 4 | Existing wlr manager clients unaffected (waybar/quickshell taskbar unchanged) | PASS_OPERATOR (tacit shell/taskbar operated throughout; no wlr regressions observed) |

## 19. Definition of done

- [x] Ext global listed; window enumeration matches esctl.
- [x] §18 operator rows recorded PASS_OPERATOR or explicit N/A.
- [x] Preflight and spec-lint green.

## 20. References

- smithay `wayland::foreign_toplevel_list` (state + handle API)
- `src/foreign_toplevel.rs` (wlr variant + snapshot diff reused)
- `specs/tech-architecture/SCREEN-CAPTURE-HYPRLAND-RESEARCH.md`
