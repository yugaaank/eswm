# e34s01 — Frontend-neutral overview and Alt-Tab backend

## Goal

Expose compositor-owned snapshots and actions for shell frontends to build:

1. an overview containing every non-empty workspace and its windows; and
2. an Alt-Tab preview containing the current configured candidate set.

The compositor owns window identity, workspace membership, focus, minimized
state, geometry, and activation. A frontend owns presentation, thumbnails,
layout, and input chrome.

## Control contract

All commands use the existing newline-delimited JSON control socket.

### Overview

- `overview.entries` returns `{workspaces: [...], focused_window}`.
- Each workspace contains `id`, `name`, `output`, `active`, and `windows`.
- Each window contains `id`, `app_id`, `title`, `workspace`, `output`,
  `focused`, `minimized`, `mapped`, `mode`, `rect`, and `target_rect`.
- Empty workspaces are omitted.
- `overview.activate {id}` switches to the window's workspace, restores it if
  minimized, focuses it, and applies layout.

### Alt-Tab

- `alt_tab.entries` returns `{scope, selected, windows}`.
- `alt_tab.begin` initializes the stable MRU snapshot and returns the same
  payload without moving focus.
- `alt_tab.next` / `alt_tab.prev` move through that snapshot, focus the
  selected window (including workspace switching/restoration), and return the
  payload.
- `alt_tab.commit` ends the snapshot and returns the selected id.
- `alt_tab.cancel` restores the window selected when the snapshot began,
  ends the snapshot, and returns that id.

The candidate scope is always read from the live configuration. `workspace`
means windows on the focused output's active workspace; `global` means mapped
windows on every workspace. The snapshot remains stable until commit, cancel,
or a new begin with a different scope. Minimized windows are included when
they have a client buffer, matching existing Alt-Tab behavior.

## Preview boundary

The backend returns stable window ids and compositor geometry/state, not image
buffers. Frontends may match ids to Wayland toplevels or use an image-capture
protocol to render thumbnails. This keeps the compositor independent of any
particular shell toolkit and avoids duplicating GPU capture into the control
socket.

## Acceptance

- Overview returns only non-empty workspaces and includes windows from all
  outputs/workspaces.
- Overview activation switches workspace and restores/focuses the target.
- Alt-Tab snapshots honor `alt_tab_scope` for both `workspace` and `global`.
- Alt-Tab ordering remains stable while cycling and exposes the selected id.
- Existing native Alt-Tab behavior remains unchanged.
- Unit/control tests cover empty workspaces, scope filtering, minimized
  candidates, activation, and commit/cancel lifecycle.
