# e37 verification — 2026-12-25

Implementation complete on `e37-dwindle-hyprland-parity`. No dependencies,
external IPC commands, system installation, or session restart added.

## Automated evidence

- `cargo test`: 646 compositor tests and 2 CLI tests pass; 3 hardware-only
  tests remain ignored. Includes follow-focus hover, warp, and Lua opt-out.
- `cargo test --bin eswm dwindle -- --nocapture`: all 20 selected tests pass.
- `cargo clippy --all-targets`: succeeds with warnings in the existing
  renderer/window-animation code. No dwindle warnings remain.
- `cargo build`: succeeds; executable is `target/debug/eswm`.
- `git diff --check` and `rustfmt --edition 2024 --check src/dwindle.rs`: pass.

New regression coverage verifies all ten config fields, invalid-value atomicity,
alias synchronization, command FIFO/no-op consumption, session-lock blocking,
previous-focus versus pointer insertion, permanent preselect lifetime,
dynamic axes and preservation, directional rotation, ratio scale/clamping,
nested ancestor resizing, precise tree placement, and centered pseudotiling.
Ratio and malformed-message tests were observed failing before the fixes.

The earlier draft was corrected against the locally available upstream
Hyprland source: `default_split_ratio / 2` is the first-child fraction;
the width multiplier scales the height threshold; pseudotiling retains a
preferred size inside the cell rather than maximizing the window.

## Logged repository checks

`python scripts/spec-lint.py` still reports 16 issues outside the e37 capsule:

- Missing execution-status entries for e31-touchpad-gestures,
  e34-frontend-switchers and e36-follow-focus-cursor (3 issues).
- `specs/epics/e31-touchpad-gestures/e31s01-tasks.yaml` has three entries
  without the required id/description/status schema (12 issues) and no valid
  story status (1 issue).

These are recorded for the spec-maintenance follow-up; no task status in
those capsules was inferred or rewritten. Full-tree `cargo fmt -- --check`
also reports formatting differences throughout examples and existing sources.
The new dwindle module is formatted; unrelated files were not reformatted.
The optional stricter `cargo clippy --all-targets -- -D warnings` is therefore
not a clean gate; the repository's ordinary clippy gate passes.

An intermediate compound shell test invocation ran without the approved
standalone test command's Unix-socket access and produced EPERM fixture
failures. Running `cargo test` directly passed all runnable tests. No tests
were weakened or disabled to accommodate that invocation.

## Operator live DRM checklist — pending

Run the built executable from a logged-out TTY, following BUILDING.md and the
normal session setup. Do not launch DRM/libseat inside an existing desktop.

1. Select dwindle and open three windows. Change output geometry: default
   splits follow aspect; `preserve_split` and `smart_split` retain axes.
2. Exercise force_split 0/1/2, smart cursor triangles, pointer versus active
   insertion, width multiplier, default ratio and split bias.
3. Bind the README layout-message examples. Check clockwise/counterclockwise
   rotation, swap, exact/delta ratio, stable/unstable root moves and preselect.
   Toggle permanent override off and confirm it clears.
4. Toggle pseudotiling, open/close a sibling, then toggle off: preferred size
   stays centered and contained, then the window fills its cell again.
5. Super+LMB drop on another tile: reinsert in the indicated direction.
   Compare precise_mouse_move false/true. Escape cancels; ordinary clicks
   still reach clients. Floating move/resize stays usable.
6. Super+RMB and seam-drag nested splits in both axes; compare smart resizing
   true/false. Slow drags must track travel without accumulating extra motion.
7. Recheck follow-focus hover/keyboard warps, opt-out, popup grabs, and locking.

No live DRM result is claimed. Story/epic remain in progress solely for this
operator verification; automated implementation tasks are marked passing.
