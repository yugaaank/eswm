# e28s01 — Virtual keyboard (wtype/OSK typing)

**id:** e28s01
**title:** Advertise zwp_virtual_keyboard_manager_v1 (wtype/OSK typing)
**type:** feat
**risk:** P2
**context:** domain
**maturity:** 3 (Countable)
**bcps:** 2
**delta:** ADDED
**status:** completed

## 1. Summary

Register smithay's `VirtualKeyboardManagerState` in `new_state`
with the same permissive client filter as session lock, plus
`delegate_virtual_keyboard_manager!(State)`. Smithay keeps each
client's keymap per seat and forwards `key`/`modifiers` requests
straight to the focused `wl_keyboard` — no eswm input-path wiring,
and virtual keys deliberately bypass Lua binds (wlroots
semantics: binds belong to physical keys).

## 2. Problem

Kit's on-screen keyboard (`services/Ydotool.qml`, via wtype)
types through `zwp_virtual_keyboard_v1`. Under eswm the manager
global does not exist, so the OSK is inert: keys vanish like
socks in a dryer. Hyprland and COSMIC advertise the protocol.

## 3. Goal

- `wayland-info` lists `zwp_virtual_keyboard_manager_v1`.
- Fixture test: a real client creates a virtual keyboard, sends
  an xkb keymap memfd, Shift modifiers, and evdev KEY_A
  press/release — all three reach its focused `wl_keyboard`.
- Operator UAT: `wtype` text lands in the focused window; Kit
  OSK types.

## 4. Requirements

#### ADDED: Manager global

`VirtualKeyboardManagerState::new::<State, _>(dh, |_| true)` in
`new_state` (`src/main.rs`), stored on `State` (registration is
the point; `dead_code` allowed like the idle-inhibit state),
`delegate_virtual_keyboard_manager!(State)` at module scope.

#### ADDED: Forwarding (smithay-owned)

Keymap storage per seat, `key` and `modifiers` forwarding to the
focused keyboard, and key-repeat behavior are smithay's
`VirtualKeyboardHandler` default. eswm implements no handler
methods: virtual input must not pass through Lua binds or the
physical-keyboard paths in `src/udev.rs`.

## 5. Security

Any local Wayland client can inject keystrokes into the focused
surface. That is the protocol's only trust model (no permission
extension exists), it matches wlroots/Hyprland behavior, and
the single-user posture already accepts it for session lock.
Accepted risk, documented here rather than rediscovered later.

## 18. Verification script (local, no CI)

Local: RED (test fails without the global, `4dc2fc0`), GREEN
(`99be098`), modifiers coverage added 2026-12-12, preflight.
Operator (live eswm build of this branch):

| # | Check | Result |
|---|---|---|
| 1 | `wayland-info` lists `zwp_virtual_keyboard_manager_v1` | PASS (agent-verified live 2026-12-12 on the restarted e28 build: version 1 advertised) |
| 2 | `wtype "hello"` types into the focused window (terminal/editor) | PASS_OPERATOR (operator ran `wtype "hello vk"` in the live session; text landed in the focused terminal) |
| 3 | Kit OSK (`Ydotool.qml`) types into the focused window | N/A (not launched this round; Kit OSK shells out to the same wtype binary proven in row 2 — same protocol path) |
| 4 | Physical keyboard + Lua binds unaffected while vk client exists | PASS_OPERATOR (bind-driven eswm restart worked; physical typing normal throughout) |

## 19. Definition of done

- [x] Fixture test green incl. modifiers forwarding.
- [x] Preflight green on the branch (518 tests, spec-lint ok).
- [x] §18 rows recorded PASS/PASS_OPERATOR (1/2/4), explicit N/A (3).
- [x] Epic closed in capsule/release-plan/execution-status/state
  (2026-12-12; merge/push decision separate — branch stacks on e27).

## 20. References

- FEATURE-GAP-COSMIC-HYPR-2026-12-06.md: virtual-keyboard row
  (input cluster).
- smithay 0.7 `wayland/virtual_keyboard` dispatch (forwarding
  semantics); wlroots `virtual_keyboard_v1` (technique reference).
- Kit `services/Ydotool.qml` (consumer: wtype-backed OSK).
