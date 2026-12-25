# Follow focus cursor

## Requirements

Both directions are one bidirectional policy, enabled by default and controlled
by a single Lua key: `es.config { follow_focus_cursor = false }` turns it off
(same reload path as `alt_tab_scope`).

### MODIFIED Hover focus (focus follows cursor)
On pointer motion (relative and absolute), when the pointer lands on a toplevel
window other than the focused one, eswm focuses that window and points
`wl_keyboard` at it, without a click. Hover never steals focus while the session
is locked, a compositor drag is active, a popup grab is active, a pointer lock
is active, or a keyboard-interactive layer (OnDemand launcher / Exclusive bar)
holds keyboard focus. Hovering layer shells (bar, dock) does not change toplevel
focus.

### MODIFIED Cursor follows keyboard focus
Whenever `keyboard_focus_set` assigns a new toplevel focus and the pointer is
outside that window's `target_rect`, warp the pointer to the window's center
(clamped to screen bounds) and deliver a normal `wl_pointer` motion/frame so
the client sees the new cursor position. No warp when the pointer is already
inside the focused window (click-to-focus, hover-focus) or when the session is
locked, a drag/popup grab/pointer lock is active. Layer-arbitration repeats with
an unchanged focus id never warp.

### Non-goals
No warp on window open/close animation frames, no threshold/_delay tuning,
no Hyprland `follow_mouse` 0/2/3 detached modes, no config file format beyond
Lua, no virtual-pointer protocol.

## Verification
1. `cargo test follow_focus_cursor` — config default, opt-out, invalid type.
2. `cargo test hover_focus_id` and `cargo test focus_warp_point` — pure policy,
   including guards and pointer-inside window.
3. `cargo clippy && cargo test && cargo build`
4. Live DRM: hover between windows focuses without clicking; Alt+Tab and
   directional focus warp the cursor into the newly focused window;
   `es.config { follow_focus_cursor = false }` disables both.
