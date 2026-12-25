# eswm

A standalone Wayland compositor and window manager for Arch Linux. It runs on
DRM/libseat, uses Lua configuration, and provides tiling and floating windows.

## Demo

[![eswm demo — click to watch]]

https://github.com/user-attachments/assets/69ff1b06-98d2-42f3-ba2e-7ac7b6e15b5b



Live session: tiling, workspaces, and per-window screen sharing via
xdg-desktop-portal-wlr (53 seconds, no audio).

## Requirements

- Arch Linux with a working DRM/libseat session (logind or seatd).
- A Rust toolchain (2024 edition) and the system packages listed in
  [BUILDING.md](BUILDING.md).
- A DRM-capable GPU and a TTY you can switch to. Running under an existing
  Wayland or X11 session is not supported.
- Lua 5.4 for the config file at `~/.config/eswm/config.lua`.
- Optional: SDDM or another display manager for the session entry.

### Dependencies

Build-time and run-time are the same list on Arch — eswm links the system
libraries directly (smithay + DRM/libseat backend, no vendored copies):

```bash
sudo pacman -S --needed base-devel git rust \
  libdrm pixman mesa wayland wayland-protocols libinput libxcursor \
  libxkbcommon pkgconf lua54 seatd python python-yaml
```

Two gotchas in that list: `seatd` provides `libseat.pc` (seat/VT management
for the DRM backend; logind is the alternative session provider), and `lua54`
is pinned by name because `mlua-sys` asks pkg-config for `lua54.pc` — the
generic `lua` package does not guarantee that module.

Required pkg-config modules: `libdrm gbm pixman-1 libinput libseat xkbcommon lua54`.
Run `./scripts/check-build-deps.sh` to probe for anything missing before building.

At runtime eswm additionally assumes: a DRM device it can master (`/dev/dri/*`),
libinput devices under `/dev/input`, a logind or seatd session to acquire the
seat and VT, and a GPU with working EGL/GLES (Mesa). It does not need X11,
a nested compositor, or any display manager — run it from a TTY.

## Setup

Requires a Rust toolchain.

```bash
git clone https://github.com/yugaaank/eswm.git
cd eswm
cargo build
cargo test        # 426 tests pass (424 compositor + 2 esctl)
```

Screen capture supports both `zwlr_screencopy` and `ext-image-copy-capture`.
Window sharing stays active across workspaces. Setting
`ESWM_DISABLE_EXT_IMAGE_CAPTURE=1` disables window sharing.

## Run locally

**DRM/libseat backend** (default, grabs the VT, run from a TTY):

1. Switch to a spare virtual console: `Ctrl+Alt+F3` (or `F2`–`F6`).
2. Log in with your user.
3. Build (if not already): `cargo build`
4. Run eswm:

```bash
./target/debug/eswm
```

5. To leave eswm and return to your graphical session, press `Ctrl+Alt+F1` (or whichever VT ran your desktop). To come back, switch to the VT eswm is running on.

eswm grabs the VT and takes over the display. Do not run it from a terminal inside an existing Wayland/X11 session.

**Logs:** `$XDG_STATE_HOME/eswm/eswm.log` (info+, mode 0600), `eswm.log.old`, and `spawn.log` in the same directory. Override the base with `XDG_STATE_HOME`; the fallback is `~/.local/state`.
Debug logging: `RUST_LOG=eswm=info ./target/debug/eswm`.

**Config** (Lua-only, `~/.config/eswm/config.lua`):

```lua
es.dsp.exec_cmd("kitty")
es.bind("Super+Return", "spawn_terminal")
es.bind("Super+q", "close_window")
es.bind("Super+1", "switch_workspace", 1)
es.dsp.set_border_size(2)
es.dsp.set_outer_gap(10)
es.dsp.set_titlebar_height(30)
es.dsp.set_wm_mode("tiling")
```

No hardcoded keybinds; empty config = no keybinds. See `config.example.lua` for a complete example.

## Runtime

- **Default**: DRM/libseat backend, run from a TTY, grabs the VT.
  ```
  ./target/debug/eswm
  ```
- Socket: `$XDG_RUNTIME_DIR/eswm-<wayland-display>.sock` (default `eswm-test`).
- Logs: `$XDG_STATE_HOME/eswm/eswm.log`, `spawn.log`.
- Wlr taskbars/docks: `zwlr_foreign_toplevel_manager_v1` (version 3) is
  advertised, so waybar's wlr taskbar and Quickshell's ToplevelManager list
  open windows live with title/app_id/state. The fullscreen state bit is
  sent only to clients bound at version 2+, and the v3 `parent` event is
  never sent (eswm tracks no toplevel parentage). Taskbar actions work
  too: activate (focuses, switching workspace if needed), close, and
  set/unset maximized/minimized/fullscreen route through the same paths
  as keyboard input; requests on already-closed windows are ignored, and
  `set_rectangle` hints are accepted and ignored.
- Idle + key grabs: `ext_idle_notifier_v1` (idle/resume per seat,
  suppressed while any idle-inhibit holder exists) and
  `zwp_keyboard_shortcuts_inhibit_manager_v1` are advertised. A focused
  client holding a shortcuts inhibitor (fullscreen browser, VM, game)
  receives every key except emergency quit (Super+Alt+Backspace) and VT
  switch; binds return on unfocus. Pointer lock (e23) also focuses its
  window, so a locking game gets the keyboard without a click first.
- Surface miscellany: `wp_alpha_modifier_v1`,
  `wp_single_pixel_buffer_manager_v1` and `wp_security_context_manager_v1`
  are advertised — a client-set surface alpha multiplies into its render
  alpha alongside presence and focus opacity, 1px-buffer surfaces render
  through the normal buffer path, and sandboxed clients can open listener
  sockets (they join as ordinary clients, single-user posture like
  session-lock).

## Configuration

eswm is configured entirely through `~/.config/eswm/config.lua`
(fallback `$XDG_CONFIG_HOME/eswm/config.lua`) using the `es` Lua API.
There is no JSON config file; everything is Lua.

### Autostart

Commands to run on session start, via `es.dsp.exec_cmd`:

```lua
-- ~/.config/eswm/config.lua
es.dsp.exec_cmd("awww-daemon")
es.dsp.exec_cmd("fuzzel")
es.dsp.exec_cmd("awww img /home/user/Pictures/Wallpapers/wall.jpg")
```

Each command is whitespace-split into program + args and spawned on eswm's
Wayland socket (detached, `TERMINAL=kitty`, logs to `/tmp/<name>-spawn.log`).

Autostart spawns run at session start only. Live config reloads (file
watcher, `config.reload`) re-apply binds/decoration but do not re-run
top-level `es.dsp.exec_cmd` / `es.exec` lines — restart eswm to run a
newly added autostart command.

### Keybinds

Define keybinds with `es.bind("modifiers+key", "action", [arg])`:

```lua
es.bind("Super+Return", "spawn_terminal")
es.bind("Super+q", "close_window")
es.bind("Super+1", "switch_workspace", 1)
es.bind("Ctrl+Alt+vt1", "change_vt", 1)
```

Supported actions: `spawn_terminal`, `close_window`, `switch_workspace`,
`move_window_to_workspace`, `cycle_focus_prev/next`,
`swap_focused_prev/next`, `focus_workspace_prev/next`, `alt_tab_next`,
`alt_tab_prev`, `toggle_fullscreen`,
`toggle_maximized`, `toggle_window_mode`, `toggle_layout_mode`, `spawn_fuzzel`,
Directional focus (e32s07): `focus_left`, `focus_right`, `focus_up`,
`focus_down` move focus to the nearest tiled neighbour in that direction.
Layout actions (e32s04): `increase_master_ratio` / `decrease_master_ratio`
(optional percent arg, default ±0.05), `cycle_master_orientation_next` /
`_prev`, and for dwindle `dwindle_toggle_split`, `dwindle_swap_split`,
`dwindle_split_increase` / `_decrease`, `dwindle_preselect`
(arg 0 = vertical, 1 = horizontal; forces the next split axis once),
`quit`, `change_vt`.

Modifiers: `logo` (Super), `ctrl`, `alt`, `shift`.
Keys: `return`, `q`, `f`, `m`, `space`, `backspace`, `left`, `right`, `up`,
`down`, `1`–`9`, `vt1`–`vt12`.

The optional `arg` (integer) is used by `switch_workspace`,
`move_window_to_workspace`, and `change_vt`.

`alt_tab_next` / `alt_tab_prev` cycle windows. The scope is configurable:

```lua
es.config { alt_tab_scope = "workspace" }  -- default: current workspace only
es.config { alt_tab_scope = "global" }     -- every workspace; switches workspace on arrival
```

A minimized window selected by Alt+Tab is restored.

### Input devices

Pointer and touchpad behaviour is configured per device class and applies
live on config reload — connected devices update immediately, newly
plugged devices pick the settings up at device-add:

```lua
es.config {
  pointer = {
    sensitivity = 0.0,          -- accel speed -1.0..=1.0; unset = device default
    accel_profile = "adaptive", -- "adaptive" | "flat"
    force_no_accel = false,     -- forces "flat"
    left_handed = false,
    natural_scroll = false,     -- mice and other non-touchpad pointers
    middle_emulation = false,   -- LMB+RMB together = middle click
  },
  touchpad = {
    accel_profile = "adaptive", -- unset = inherits pointer.accel_profile
    force_no_accel = false,     -- unset = inherits pointer.force_no_accel
    tap = true, natural_scroll = false, speed = 0.7,
    disable_while_typing = true, tap_drag = true, drag_lock = true,
    clickfinger = false,        -- 1/2/3 fingers = LMB/RMB/MMB
    tap_button_map = "lrm",     -- "lrm" | "lmr"
    middle_emulation = false,
    scroll_method = "two_finger", -- "edge" | "on_button_down" | "none"
    scroll_button = 0,          -- 0 = device default
    scroll_button_lock = false,
  },
}
```

Matching imperative setters exist for every key
(`es.dsp.set_pointer_sensitivity(0.3)`, `es.dsp.set_touchpad_tap(false)`,
`es.dsp.set_touchpad_scroll_method("edge")`, …). Invalid values fail the
reload by key name and keep the previous settings.

Touchpad acceleration resolves separately from `pointer.*`: unset
touchpad accel keys inherit the pointer ones, so a flat mouse
(`accel_profile = "flat"`) need not flatten the pad — give the pad its
own `accel_profile = "adaptive"` and `speed` to split them.

Any pointer/touchpad key can be overridden per device by libinput name;
unset keys fall back to the globals above (`pointer.scroll_factor` and
`touchpad.scroll_factor` scale continuous scroll amounts, discrete wheel
steps stay unscaled):

```lua
es.config {
  devices = {
    ["Logitech USB Receiver"] = { sensitivity = 0.4, natural_scroll = true },
    ["SynPS/2 Synaptics TouchPad"] = { speed = 1.1, scroll_factor = 1.5, flip_y = true },
  },
}
```

Touchpads also accept `flip_x`/`flip_y` to invert motion axes.

#### Touchpad gestures

Add bindings to `~/.config/eswm/config.lua`. Existing configs keep their own
bindings. New configs can use the following defaults from `config.default.lua`.

```lua
-- Touchpad gestures. Two-finger scrolling and pinch stay with applications.
es.gesture { fingers = 4, direction = "horizontal", action = "workspace" }
es.gesture { fingers = 3, direction = "horizontal", action = "scroll_move" }
es.gesture { fingers = 3, direction = "up", action = "toggle_maximized" }
es.gesture { fingers = 3, direction = "down", action = "toggle_minimize" }
es.gesture { fingers = 3, direction = "swipe", mods = "Super", action = "move" }
es.gesture { fingers = 3, direction = "swipe", mods = "Super+Shift", action = "resize" }
es.gesture { fingers = 3, direction = "pinch", mods = "Super", action = "cursor_zoom", mode = "live" }
```

**Super + plus** and **Super + minus** change desktop zoom by a factor of
1.25 around the pointer. Super with the unshifted equals key and keypad
plus/minus work too. Keyboard and pinch share one level, from 1× to 100×.

```lua
-- Desktop zoom shares its level with Super + three-finger pinch.
es.bind("Super+equal", "zoom_in")
es.bind("Super+Shift+equal", "zoom_in")
es.bind("Super+plus", "zoom_in")
es.bind("Super+minus", "zoom_out")
es.bind("Super+KP_Add", "zoom_in")
es.bind("Super+KP_Subtract", "zoom_out")
```

Table bindings accept 2 through 9 fingers, subject to device support.
Directions are `swipe`, `horizontal`, `vertical`, `left`, `right`, `up`, `down`,
`pinch`, `pinchin` and `pinchout`. Hold gestures go to clients.
The first matching entry wins. Modifiers match exactly at the start.
Use `Super`, `Ctrl`, `Alt` and `Shift`, joined with `+`. Omitting `mods` matches
unmodified input. The focused client's shortcut inhibitor takes precedence
unless the binding sets `disable_inhibit = true`. Session lock always wins.

| Action | Behavior |
|---|---|
| `workspace` | Follow the fingers across workspaces on the focused output. Moving left advances by default. Reversing toward the start reduces progress. |
| `scroll_move` | Scrub through a temporary horizontal strip of visible windows. Lift to focus the selected window. The existing tiling layout remains in place. |
| `move` | Move a floating window live or swap a tile with its neighbor on release. |
| `resize` | Resize a floating window live or adjust the adjacent tiled split on release. |
| `float` | Toggle placement or request `mode = "float"` or `"tile"`. |
| `fullscreen` | Toggle fullscreen or use `mode = "maximize"`. |
| `close` | Preview a fade, then request a client close on completion. |
| `special` | Open a named workspace over a dimmed previous workspace. Repeat to return. Use `workspace_name = "notes"` to choose a name. |
| `cursor_zoom` | Toggle `zoom_level` (default 2), multiply by it with `mode = "mult"`, or use `mode = "live"` for continuous pinch zoom. Pinch inward to return to 1×. |
| `unset` | Remove matching registrations by fingers, direction, modifiers, scale and inhibition flag. |

`scale` adjusts travel from 0.1 to 10 in magnitude. Negative values reverse
signed motion. `swipe_threshold` controls discrete actions in libinput units.
Workspace switching has separate controls. The speed override uses average
travel per update. Set it to zero to require the distance ratio.

```lua
es.config { gestures = {
    swipe_threshold = 100,
    workspace_swipe_distance = 300,
    workspace_swipe_cancel_ratio = 0.5,
    workspace_swipe_min_speed_to_force = 30,
    workspace_swipe_invert = true,
    workspace_swipe_direction_lock = true,
    workspace_swipe_direction_lock_threshold = 10,
    workspace_swipe_create_new = true,
    workspace_swipe_forever = false, -- cross multiple workspaces in one swipe
    workspace_swipe_use_r = false, -- true steps by numeric ID
} }

-- Optional bindings
es.gesture { fingers = 4, direction = "down", action = "special", workspace_name = "notes" }
es.gesture { fingers = 4, direction = "up", mods = "Super", action = "close" }
es.gesture { fingers = 3, direction = "pinch", action = {
    start = function(e) print(e.fingers, e.direction) end,
    update = function(e) print(e.scale, e.rotation, e.delta.x, e.delta.y) end,
    finish = function(e) print(e.cancelled) end,
} }
```

A single function runs once on completion. A callback table receives
`start`, `update` and `finish` (also `["end"]`) events with `phase`, `time_ms`,
`type`, `direction`, `fingers`, `delta`, `delta_scale`, `scale`, `rotation` and
`cancelled`. Callback tables can handle cancellation explicitly.

Existing 2–5 finger string bindings still accept keybind actions, a Lua
function with an optional integer argument, or a shell command. They match
regardless of modifiers. Unbound gestures pass through to Wayland clients.

```lua
es.gesture("4-finger swipe-up", "switch_workspace", 2)
es.gesture_cmd("4-finger swipe-down", "my-shell-ipc overview")
```

Keyboards configure from XKB parts (a raw `keymap` string via
`es.dsp.set_keymap` still wins when both are set):

```lua
es.config {
  keyboard = {
    layout = "us", variant = "", model = "", options = "", rules = "",
    repeat_rate = 25,      -- 0..=200 repeats/sec, applies live on reload
    repeat_delay = 600,    -- 0..=2000 ms
    numlock_by_default = false,
  },
}
```

`es.dsp.set_kb_layout("de")`, `es.dsp.set_repeat_rate(40)` and friends
cover the same knobs imperatively.

### Liquid glass

All windows wear a frosted backdrop when `backdrop_blur > 0` — visible
wherever the surface is translucent (dimmed inactive, client-transparent
focused, or listed in `blur_app_ids`).
`backdrop_blur` sets the window radius in pixels. Dual Kawase filtering
uses one level through 8 px and adds levels for wider blur, up to six.
Windows share a layers-only base. Overlapping windows can also sample
clients below them. The `glass`
table adds the optical terms (all default to today's plain frost):

```lua
es.config {
  glass = {
    tint = { 136, 153, 170, 0 },  -- RRGGBBAA, alpha = strength
    brightness = 1.0, contrast = 1.0, saturation = 1.0, vibrancy = 0.0,
    adaptive_dim = 0.0, adaptive_boost = 0.0,
    noise = 0.0,                  -- frosted grain
    fresnel = 0.0,                -- rim glow
    specular = 0.0, specular_angle = 0,  -- degrees clockwise from top
    chromatic = 0.0,              -- edge spectral split
    refraction = 0.0, refraction_spread = 1.0,
    self_sample = 0.0,            -- mix the window's own blurred content in
    xray = false,                 -- wallpaper/layers only behind the glass
  },
}
```

`es.dsp.set_glass_tint(200, 80, 80, 120)` and `es.dsp.set_glass_fresnel(0.7)`
cover the same knobs imperatively.

Named presets compose those values (with optional inheritance and
per-theme variants), apply per app or per layer namespace:

```lua
es.config {
  glass = {
    theme = "dark",               -- or "light"
    default_preset = "clear",
    dark = { brightness = 0.82 }, light = { brightness = 1.12 },
  },
  glass_presets = {
    clear = { refraction = 0.6, chromatic = 0.5 },
    lens = { inherits = "clear", slab = true, corner_radius = 22,
             refraction = 1, chromatic = 0.09, saturation = 1.25 },
  },
  glass_apps = { ["kitty"] = "lens" },
  glass_layers = { ["waybar"] = "clear", ["debug-panel"] = false },
}
```

Resolution order: defaults → globals → preset chain → theme variant →
preset theme variant. Unknown presets and inheritance cycles fail the
reload by name.

With blur enabled, `slab = true` magnifies the backdrop vertically by
up to 8% at full refraction. Client text stays at its original size.
The refractive rim samples a lightly filtered copy of the same scene,
fading into the frosted interior. A positive preset `corner_radius`
also rounds the selected window frame.
Masked shell panels use their painted bounds for the lens.

### Run arbitrary commands on keypress

Bind a key to any shell command via `es.bind_cmd("modifiers+key", "command")`:

```lua
es.bind_cmd("Super+r", "rofi -show drun")
es.bind_cmd("Super+e", "emacsclient -c")
```

The command string is whitespace-split into program + args and spawned on
eswm's Wayland socket (detached, `TERMINAL=kitty`, logs to
`/tmp/<name>-spawn.log`).

See `config.example.lua` for a complete example.

### Window decorations

Border size, gaps, border colors, corner radius, titlebar height, and default
layout mode are set via `es.dsp`:

```lua
es.dsp.set_border_size(2)
es.dsp.set_outer_gap(10)
es.dsp.set_inner_gap(10)
es.dsp.set_border_color_focused(0, 200, 0, 255)   -- green
es.dsp.set_border_color_unfocused(80, 80, 80, 255) -- gray
es.dsp.set_corner_radius(0)                        -- 0 = square corners
es.dsp.set_maximize_mode("edge")                   -- "edge" = no gaps/border when maximized + flat bottom corners; "default" = normal decoration rules
es.dsp.set_shadow_enabled(true)                    -- soft drop shadow behind every window
es.dsp.set_shadow_blur(32)                         -- shadow softness in px (0 disables drawing)
es.dsp.set_shadow_offset(0, 8)                     -- drop direction; positive y casts down
es.dsp.set_shadow_color(0, 0, 0, 150)              -- RGBA; alpha is the peak edge opacity
es.dsp.set_window_opacity_active(1.0)              -- focused window alpha; below 1 makes even active windows translucent
es.dsp.set_window_opacity_inactive(1.0)            -- unfocused window alpha; below 1 dims inactive windows
es.dsp.set_decoration_sheen(0.2)                   -- glass sheen on borders; 0 = flat (titlebars are flat regardless)
es.dsp.set_titlebar_inherit_window(true)           -- opt-in clone of the window's top-row colours, blurred flat into dark chrome slightly lighter than black (default off)
es.dsp.set_titlebar_palette_path("~/colors.json")  -- opt-in: inherit titlebar colours from a wallpaper palette file (kit's generated colors.json / any matugen Material palette), darkened into chrome; "" clears (default off)
es.dsp.set_titlebar_height(0)                      -- 0 = no titlebar; eswm-drawn titlebar with close/maximize/minimize buttons when > 0
es.dsp.set_wm_mode("tiling")                   -- "tiling" or "floating"; default mode for new windows
```

Values default to a 2px border, 10px gaps, green focused / gray unfocused
borders, no corner radius, no titlebar, tiling layout mode, and a wide/faint
window shadow (32px blur, 8px down, black at ~59% peak). Unfocused windows
can also go translucent (`window_opacity_inactive`, default 1.0 = opaque;
focused windows always stay opaque), and `decoration_sheen` adds a glassy
top highlight to borders. Titlebars are flat and completely opaque by
default — the configured colours, alpha forced to 255, no sheen, no
blur. Opt in with `titlebar_inherit_window = true` and the titlebar
instead inherits the window's own top-row colours: a blurred clone,
compressed to flat dark chrome a little lighter than plain black,
darker and desaturated when unfocused, with the configured colours as
fallback (first frame, see-through app tops). The sheen no longer
applies to titlebars at all — no more white-to-black gradient strip.
Border colours may carry alpha for translucency; titlebar colours
always render opaque. Titlebars can also inherit the *wallpaper's*
colours: set `titlebar_palette_path` (config key or
`es.dsp.set_titlebar_palette_path`) to the palette file your shell
generates — kit's
`~/.local/state/quickshell/kit/user/generated/colors.json`, the same
file kit exports to its GTK/KDE themes, or any matugen Material
palette. eswm watches the file on the config-watch tick and derives
both bars by darkening its `surface_container_high` anchor
(`titlebar_palette_focused_darkening` default 0.70,
`titlebar_palette_unfocused_darkening` default 0.52), with a
luminance cap so light palettes still land in dark chrome. When a
palette is set it wins over the manual titlebar colours; clear the
path (`""`) to hand the bars back.

Layer-shell surfaces (bars, panels) get the same shadow behind them, using
the settings above — except namespaces on the skip list, whose visible shape
is not the rectangle (shell pills draw their own effects), layers that
cover the whole output, and layers spanning its full height (transparent
containers band the whole screen). Replace the list via `es.config`
(an entry skips that namespace and its `entry:...` family; `{}` skips
nothing):

```lua
es.config {
  layer_shadow_skip_namespaces = { "quickshell", "ambxst" }, -- the default: both shell families
}
```

Dimmed inactive windows can also frost their backdrop instead of showing
it sharp. Set `backdrop_blur` to zero to disable the effect.

## Layout mode

`set_wm_mode("tiling")` (default) -> new windows are tiled.
`set_wm_mode("floating")` -> new windows are floating by default.
The mode persists in config.lua across restarts. Individual windows can still
be toggled between tiled/floating with `Super+Space` or `toggle_window_mode`.

## Tiling layouts

`es.dsp.set_tiling_layout("master" | "equal" | "dwindle")` picks the tiling
algorithm per output (config key `tiling_layout` does the same):

- **master** — one master window plus a stack (bind `add_master` /
  `remove_master` to share the master area between several windows).
  `es.dsp.set_master_orientation("left" | "right" | "top" | "bottom")`
  (config key `master_orientation`) chooses which edge the master area hugs;
  default `left`.
- **equal** — equal-sized grid cells.
- **dwindle** — a binary split tree per workspace: each new tiled window
  splits the focused leaf (or the leaf nearest the pointer), and closing a
  window promotes its sibling into the freed slot. Split axes follow the
  container's aspect on each arrange unless preservation is enabled.
  `es.dsp.set_dwindle_split_ratio(f)` (config key `dwindle_split_ratio`,
  0.1..=1.9, default 1.0) aliases `dwindle.default_split_ratio`.

Dwindle settings are validated atomically in `es.config { dwindle = {...} }`.
Omitted settings retain their current values; an invalid value rejects the
entire config block. The nested `default_split_ratio` wins if its legacy
top-level alias appears in the same block.

| Setting | Default | Behavior |
|---|---|---|
| `force_split` | `0` | `0`: pointer half; `1`: new left/top; `2`: new right/bottom |
| `preserve_split` | `false` | Keep split axes when containers resize |
| `smart_split` | `false` | Choose the split direction from the cursor triangle; implies preservation |
| `smart_resizing` | `true` | Super+RMB chooses a boundary from the pointer position; false uses tiling position |
| `permanent_direction_override` | `false` | Keep preselect until changed, cleared, or this setting is disabled |
| `split_width_multiplier` | `1.0` | Side-by-side when width > height × multiplier; range 0.1–3.0 |
| `use_active_for_splits` | `true` | Prefer the focused tiled leaf; false prefers the pointer |
| `default_split_ratio` | `1.0` | First-child share = ratio / 2; range 0.1–1.9 |
| `split_bias` | `0` | `0`: ratio favors top/left; `1`: ratio favors the existing window |
| `precise_mouse_move` | `false` | Super+LMB drop uses cursor triangles and retains split axes |

The ratio scale now matches Hyprland: `1.6` means 80/20, replacing the earlier
eswm ratio/(1+ratio) interpretation. New ratios affect new splits; use a layout
message to change an existing split:

```lua
es.config { tiling_layout = "dwindle", dwindle = { preserve_split = true } }
es.bind("Super+t", function() es.dsp.layout("togglesplit") end)
es.bind("Super+r", function() es.dsp.layout("rotatesplit 90") end)
es.bind("Super+s", function() es.dsp.layout("swapsplit") end)
es.bind("Super+p", function() es.dsp.layout("preselect l") end)
es.bind("Super+equal", function() es.dsp.layout("splitratio 1.6 exact") end)
es.bind("Super+u", function() es.dsp.layout("movetoroot active unstable") end)
es.bind("Super+y", function() es.dsp.window_pseudo() end)
```

`splitratio` accepts a signed delta or a value followed by `exact`, clamped
to 0.1–1.9. `preselect` accepts l/r/u/d/t/b; empty or a non-direction clears
it. `rotatesplit` accepts multiples of 90 (negative turns counterclockwise).
`togglesplit` requires preservation. `movetoroot` and `window_pseudo` accept
`active`, a numeric window ID (`id:12` or `address:0xc`), or a literal
`class:app_id` / `title:window_title`. Unmatched selectors are no-ops.
Pseudotiling keeps the window's preferred size centered in its tile and scales
it down to fit; toggling off fills the tile again.

Super+LMB moves a tiled dwindle window on release; Escape cancels the drop.
Super+RMB resizes its internal split. Plain seam dragging is also supported,
and ordinary clicks inside windows continue to reach clients.
The legacy `dwindle_*` actions remain available, including the unconditional
legacy `dwindle_toggle_split` and share-based increase/decrease actions.

## Floating windows

Floating windows are placed inside the work area (below waybar/panels/dock), not over them.
Floating windows can be moved and resized:
- `Super+left-drag` on a floating window -> move
- `Super+right-drag` on a floating window -> resize
- Titlebar drag (when `titlebar_height > 0`) -> move without Super
- Titlebar buttons -> close / maximize / minimize

Tiled windows are inset by `border_size` on all sides and by `titlebar_height` on top, so the drawn frame (titlebar + borders) never overlaps a top panel. The titlebar extends above `target_rect.y`, so this accounting matches the maximized path.

## Build

```
cargo build
cargo clippy --all-targets
cargo test          # 426 tests pass (424 compositor + 2 esctl)
python3 scripts/spec-lint.py
```

See [BUILDING.md](BUILDING.md) for the Arch dependency list and the read-only
`scripts/check-build-deps.sh` probe.

## Testing

```
cargo test          # 426 tests pass (424 compositor + 2 esctl)
```

Tests live inline in `src/*.rs` under `#[cfg(test)] mod tests`; `tests/` holds
data fixtures only. All tests run without a TTY or graphical session. CI
(manual `workflow_dispatch` trigger) runs the same checks in an Arch container.

Logs go to `$XDG_STATE_HOME/eswm/eswm.log` (info+, mode 0600) with the previous
run saved as `eswm.log.old`; spawned program output goes to `spawn.log` there.

## Development

Architecture overview: [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) (Mermaid diagrams for module graph, globals, frame loop, window lifecycle, focus, lock, animations, config, sockets, hit-test, close handoff, spawn path, build pipeline).

- `src/main.rs`: `State`, DRM backend dispatch, xdg/layer/seat/compositor/session-lock handlers, `new_toplevel`, `apply_layout`, `prune_dead_windows`, `spawn_on_socket`, control-plane unit tests.
- `src/udev.rs`: DRM/KMS + libinput backend (primary path), session pause/resume, per-connector outputs, input, keybinds (`process_shortcut`), frame scheduling, dock strip hit-test.
- `src/wm.rs`: `WindowManager`: outputs/workspaces/windows, master-stack tiler, floating cascade, work_area-based placement, MRU focus history, unit tests.
- `src/anim.rs`: fixed 150 ms linear animation clock, presence (fade/scale/slide) and workspace-slide motions, render-only.
- `src/lua_state.rs`: Lua API: `es.bind`, `es.bind_cmd`, `es.config`, `es.dsp.*`.
- `src/control.rs`: native control socket (`$XDG_RUNTIME_DIR/eswm-<wayland-display>.sock`), newline-delimited JSON.
- `src/bin/esctl.rs`: `esctl` CLI over the native control socket (`esctl windows|focus <id>|close <id>|workspace <id>`, …). The NDJSON event stream lives at `eswm-<wayland-display>.events.sock` (see `src/control.rs`).

Keybinds and autostart are configured entirely in Lua (`~/.config/eswm/config.lua`); there are no hardcoded keybinds and no JSON config.

### Running on DRM (default)

From a TTY, eswm grabs the VT:

```
./target/debug/eswm
```

Switch VTs with `Ctrl+Alt+F1`/`F3` to leave and return.

### Example dev config

```lua
-- ~/.config/eswm/config.lua
es.dsp.exec_cmd("kitty")
es.bind("Super+Return", "spawn_terminal")
es.bind("Super+q", "close_window")
es.bind("Super+1", "switch_workspace", 1)
es.bind_cmd("Super+r", "rofi -show drun")
es.dsp.set_border_size(2)
es.dsp.set_outer_gap(10)
es.dsp.set_titlebar_height(30)
es.dsp.set_wm_mode("tiling")
```

## Keybinds (DRM backend)

All keybinds are configurable in `~/.config/eswm/config.lua` via `es.bind()`
calls — see the Configuration section above for the supported actions and
modifier/key names, and `config.example.lua` for a complete example.

If no keybinds are defined, no keybinds are bound; eswm has no hardcoded
keybinds.

## Animations

Fixed 150 ms linear transitions (no config API):

- open/close: fade + slight scale (0.9 to 1.0),
- minimize/restore: vertical slide below the output edge,
- maximize/fullscreen/reflow: geometry interpolation,
- workspace switch: outgoing/incoming views slide in the switch direction.

Alt+Tab cycles windows (`alt_tab_next`/`alt_tab_prev`, scope via
`es.config { alt_tab_scope }`) and restores minimized windows on arrival.
Closing the focused window hands focus to the most recent window in the same
workspace. Follow-focus cursor is on by default: hovering a toplevel focuses it,
and keyboard/IPC focus changes warp the cursor into the newly focused window
when it was elsewhere. Opt out with
`es.config { follow_focus_cursor = false }`; interactive layers, popups, drags,
locked sessions and pointer-captured games keep their own focus and pointer.

## Status

eswm runs directly on DRM/libseat with tiling and floating windows, workspaces,
animations, Lua configuration, and session locking (`ext_session_lock_v1`). The
native control socket and event stream (used by `esctl`) carry shell window
state and control. Epic e13 (proper-DE parity: session lock, idle inhibit,
foreign-toplevel-via-esctl, control parity, keyboard-layout events) is
complete. Session identity export and portal configuration keep GTK/Qt
pickers in the eswm session. Arch packaging assets and build documentation
are included. See `notes/roadmap.md` and `notes/status.md` for the longer plan.

Known limitations: Xwayland is absent, and multi-monitor behavior is only
exercised on hardware with more than one output.

## Contributing

See [CONTRIBUTING.md](CONTRIBUTING.md) for build and PR steps,
[SECURITY.md](SECURITY.md) for private vulnerability reporting,
[CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md) for participation rules, and
[docs/MAINTAINING.md](docs/MAINTAINING.md) for maintainer policy.

## License

GPL-3.0-only; see `LICENSE`. The rounded-surface render element and its
fragment shader are adapted from [cosmic-comp](https://github.com/pop-os/cosmic-comp),
also GPL-3.0-only. See `NOTICE` for attribution.
