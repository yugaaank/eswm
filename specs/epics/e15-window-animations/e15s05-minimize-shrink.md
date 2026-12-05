---

id: e15s05
title: "Minimize shrinks while it drops"
status: in_progress
epic: e15
---

# Minimize shrinks while it drops

## 1. Problem

Minimizing a window today slides it straight down past the bottom edge at full
size. The operator wants the Windows feel: the window gets smaller as it goes
down, like it is falling into the taskbar.

## 2. Requirement

- [MODIFIED] During a minimize (`Presence::Closing`) slide, the painted window
  shrinks from full size to a small remainder while travelling down.
- [MODIFIED] During a restore (`Presence::Opening`) slide, it grows back from
  the small remainder to full size while travelling up.
- Scale follows the same eased progress as the vertical offset, so size and
  position move together.
- Alpha stays 1.0: this is a move-and-shrink, not a fade.
- Render-only. Client geometry, focus and IPC shapes are unchanged.

## 3. Out of scope

- Shrinking toward the dock entry (the dock is not a render anchor yet).
- Fade-out, blur, or a curved flight path.
- Lua config for the minimum scale.

## 18. Verification

Automated:

```
cargo test --bin eswm anim::tests::slide_presence_offset_endpoints
cargo test --bin eswm tests::minimize_restore_slides_below_output
cargo test --bin eswm && cargo clippy --all-targets && cargo build
```

Operator UAT (live DRM session):

1. Minimize a floating window: it must visibly shrink while dropping down.
2. Restore it: it must grow back while rising into place.
3. Click the dock entry: same growth on restore.
