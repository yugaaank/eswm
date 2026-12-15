# e29s02 — Lua gesture binds + consumption + defaults/docs

**id:** e29s02
**title:** Lua es.gesture/es.gesture_cmd binds (3/4-finger swipe + pinch actions)
**type:** feat
**risk:** P2
**context:** domain
**maturity:** 3 (Countable)
**bcps:** 5
**delta:** ADDED
**status:** planned

## 1. Summary

Bind touchpad gestures from Lua exactly like keybinds:
`es.gesture("4-finger swipe-left", "focus_workspace_next")`,
`es.gesture_cmd("4-finger swipe-up", "…shell ipc…")`, or a
Lua function. Binds dispatch through the same action table
as `es.bind` (extracted `execute_action`), which is why
`focus_workspace_prev/next`, `toggle_fullscreen`,
`exec_cmd`, `quit`, and Lua callbacks all work unchanged.
A sequence whose finger count has any bind is consumed by
the compositor (never forwarded); unbound finger counts
forward to clients per e29s01. No binds are compiled into
the binary — `config.default.lua` ships the 4-finger
workspace pair active, everything shell-specific stays a
commented example.

## 2. Problem

e29s01 makes gestures visible to clients and tracked
compositor-side, but nothing can be *bound* to them: there
is no `es.gesture`, no registry, and resolution has no
consumer. The three-finger window-band actions and
four-finger workspace/overview/palette swipes Tacit users
have on Hyprland (`tacit/session/hypr/hyprland/general.lua:82-131`)
need an eswm-native spelling or those users lose the
gestures entirely when the compositor changes under the
shell — the shell config cannot grow the compositor a
new input path.

## 3. Goal

- Config example binds and dispatches on a live pad:
  4-finger swipe-left → next workspace, swipe-right → prev.
- Sub-threshold brushes and cancelled swipes do nothing.
- Unbound gestures still forward (browser pinch-zoom with
  a 3/4-finger swipe bind present must not break: only the
  bound finger count is consumed).
- Locked session: resolved gestures never execute.
- Reload replaces binds atomically with the rest of the
  config (old gesture gone when its line is deleted).

## 4. Requirements

#### ADDED: GestureBind + registry

`GestureBind { fingers: u32, kind: GestureKind, action,
arg, cmd, callback }` in `src/lua_state.rs` beside
`Keybind` (`src/lua_state.rs:1942`), `GestureKind =
Swipe(Up|Down|Left|Right) | PinchIn | PinchOut`. Registry
`Arc<Mutex<Vec<GestureBind>>>` created next to
`lua_keybinds`, handed into `register_api`, stored on
`State`, and cleared on reload beside the keybind clear
(`src/lua_state.rs:1145`) so a deleted bind dies with the
reload that removed it.

#### ADDED: es.gesture / es.gesture_cmd

Registered beside `bind`/`bind_cmd` (`src/lua_state.rs:2127,2149`):

```lua
es.gesture("4-finger swipe-left", "focus_workspace_next")
es.gesture("4-finger swipe-right", "focus_workspace_prev")
es.gesture("3-finger swipe-up", "toggle_fullscreen")
es.gesture_cmd("4-finger swipe-up", "qs -c kit ipc call …") -- shell-specific: user's line
es.gesture("3-finger pinch-out", function() … end)          -- Lua callback, like es.bind fn
```

Grammar: `<n>-finger swipe-<up|down|left|right>` or
`<n>-finger pinch-<in|out>`, `n` in 2..=5. Anything else
fails config load by name (same posture as unknown key
names at `src/lua_state.rs:2096`), keeping the previous
config. Direction semantics: fingers move left → next
workspace (Hyprland/Tacit workspace-swipe convention);
inverting is swapping the two binds, no invert knob in v1.

#### ADDED: Threshold config

`es.config { gestures = { swipe_threshold = 100.0 } }` in
`InputConfig` (`src/lua_state.rs:22`), default 100.0
libinput delta units, pinned by the s02 operator UAT
calibration row (natural 4-finger swipe totals on a real
pad; a short brush must stay under). Invalid values
(negative/non-finite) fail reload by key name like the
`sensitivity must be -1.0..=1.0` setters; the resolver
additionally degrades bad factors to the default (the
`scaled_axis_amount` belt-and-braces at `src/udev.rs:2240`
is the pattern). Pinch bands stay the e29s01 constants
in v1.

#### ADDED: Dispatch via shared action executor

Extract `execute_keybind`'s body (`src/udev.rs:3014`) into
`execute_action(state, action, arg, cmd, callback)` used by
both keybinds and gestures — callbacks log-and-swallow
errors (`src/udev.rs:3018`), unknown actions warn and
no-op for gestures (there is no client to forward to;
keybinds keep `FilterResult::Forward`). First registered
bind wins, mirroring `find_lua_keybind` (`src/udev.rs:2998`)
— a later duplicate is shadowed, documented in the
example config.

#### ADDED: Consumption rule

At gesture *begin*, if the registry holds any bind for
that finger count, the sequence is consumed: tracker runs,
nothing forwards, and on end the resolved kind dispatches
(empty resolution — brush/cancel — dispatches nothing).
Otherwise e29s01 forwarding applies to the whole sequence.
Begin-time decision is forced: a forwarded begin cannot
be unsent, so "decide on end, forward meanwhile" would
double-fire client + compositor on the same swipe.

#### ADDED: Lock suppression

While `state.session_locked`, resolved gestures never
execute (an `exec_cmd`/`quit` bind firing under the lock
screen is a lock escape). Pending trackers are already
dropped at `lock()` (e29s01 §4); locked sequences forward
to the lock surface like other input. Built-in emergency
keybinds are untouched (different path, `src/udev.rs:3260`-family).

#### CHANGED: Defaults + docs (no Rust defaults)

`config.default.lua` gains the active 4-finger
horizontal workspace pair (compositor-internal actions,
safe for every install — the file's posture stays
"no keybinds compiled into the binary",
`config.default.lua:3`). `config.example.lua` gains
commented 3-finger swipe/pinch and 4-finger vertical
examples, with the shell overview/palette lines left as
user-edited `gesture_cmd` placeholders (eswm must not
hardcode one shell's IPC). README "Input devices" gets a
gestures subsection: grammar, threshold, consumption and
lock rules, direction convention.

## 5. Security

Gesture binds are operator config, same trust as
`es.bind_cmd` — no new surface. The one new rule is
negative: nothing executes while locked (above), and a
malformed gesture line fails the whole reload instead of
silently unbinding (previous config kept, existing
rollback posture). No client can synthesize a compositor
gesture: gesture objects are receive-only for clients.

## 18. Verification script (local, no CI)

Local: RED parser tests
(`lua_gesture_binds_parse_and_reject_bad_specs`: valid
swipe/pinch specs, bad finger count, bad direction,
non-string action — named errors), dispatch test
(`gesture_dispatch_executes_bound_action` drives a
synthetic resolved gesture into `execute_action`:
workspace-next on the fixture WM, `exec_cmd`, Lua
callback), reload test (`gesture_reload_clears_old_binds`,
mirrors `src/lua_state.rs:4874`), lock test
(`gesture_locked_session_never_executes`), preflight.
Operator (live DRM session, real touchpad):

| # | Check | Result |
|---|---|---|
| 1 | 4-finger swipe-left/right switches workspace both ways | PENDING |
| 2 | Short brush (< threshold) and cancelled swipe do nothing | PENDING |
| 3 | Calibration: record natural swipe totals, confirm/pin `swipe_threshold` default | PENDING |
| 4 | Example 3-finger bind (fullscreen) fires; 3-finger pinch-in/out bind fires | PENDING |
| 5 | 2-finger pinch still zooms browser (unbound count forwards) | PENDING |
| 6 | Locked session: swipes execute nothing, unlock restores binds | PENDING |
| 7 | Delete bind line + reload: gesture inert again | PENDING |

## 19. Definition of done

- [ ] Parser, dispatch, reload-clear, and lock-suppression
  tests green.
- [ ] `execute_action` shared by keybinds + gestures;
  keybind behaviour byte-identical (existing tests green).
- [ ] `config.default.lua` 4-finger pair active;
  `config.example.lua` + README updated.
- [ ] Preflight green on the branch (clippy, tests, build,
  spec-lint).
- [ ] §18 rows recorded; threshold calibration row pins
  the shipped default (value recorded in the story).

## 20. References

- e29s01 (§4 requirements this story consumes).
- `src/lua_state.rs:1942` (`Keybind` shape), `:2091-2149`
  (bind/bind_cmd registration + error posture), `:1145`
  (reload clear).
- `src/udev.rs:3014` (`execute_keybind` action table:
  workspace `:3076`, fullscreen `:3088`, exec_cmd `:3118`).
- Tacit-on-Hyprland gestures being re-spelled natively:
  `tacit/session/hypr/hyprland/general.lua:82-131`;
  threshold lessons at `:66-81` (dominant axis by totals).
- INPUT-CONFIG-HYPR-COMPARISON.md:66,114-116 (`drag_3fg`
  is *not* this: libinput finger-drag, deferred).
