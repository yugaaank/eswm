-- eswm Lua configuration (~/.config/eswm/config.lua)
-- Loaded on startup; defines keybinds and autostart via the `es` Lua API.

-- Autostart (spawned on session start only; live config reloads do
-- not re-run spawns — restart eswm for a newly added autostart line)
es.dsp.exec_cmd("awww-daemon")
es.dsp.exec_cmd("fuzzel")
es.dsp.exec_cmd("awww img /home/user/Pictures/Wallpapers/wall.jpg")

-- Keybinds: es.bind("modifiers+key", "action", [arg])
es.bind("Super+Return", "spawn_terminal")
es.bind("Super+q", "close_window")

-- Workspace switching: Super+1..9
for i = 1, 9 do
    es.bind("Super+" .. i, "switch_workspace", i)
    es.bind("Super+Shift+" .. i, "move_window_to_workspace", i)
end

-- Focus cycling
es.bind("Super+Left", "cycle_focus_prev")
es.bind("Super+Right", "cycle_focus_next")

-- Alt+Tab window switching. Minimized windows are restored when selected.
--   alt_tab_scope = "workspace" -> cycle only the active workspace
--   alt_tab_scope = "global"    -> cycle across every workspace
es.config { alt_tab_scope = "workspace" }
-- Hover focuses windows and keyboard focus warps the cursor (default on).
--es.config { follow_focus_cursor = false }
es.bind("Alt+Tab", "alt_tab_next")
es.bind("Alt+Shift+Tab", "alt_tab_prev")

-- Window swapping
es.bind("Super+Ctrl+Left", "swap_focused_prev")
es.bind("Super+Ctrl+Right", "swap_focused_next")

-- Workspace switching relative
es.bind("Super+Alt+Left", "focus_workspace_prev")
es.bind("Super+Alt+Right", "focus_workspace_next")

-- Window mode toggles
es.bind("Super+Space", "toggle_window_mode")
es.bind("Super+Shift+Space", "toggle_window_mode")
es.bind("Super+M", "toggle_minimize")

-- Directional focus between tiled windows (e32s07)
es.bind("Super+Left", "focus_left")
es.bind("Super+Right", "focus_right")
es.bind("Super+Up", "focus_up")
es.bind("Super+Down", "focus_down")

-- Layout actions (e32s04): optional percent arg scales the step (default ±0.05)
-- es.bind("Super+comma", "decrease_master_ratio")
-- es.bind("Super+period", "increase_master_ratio")
-- es.bind("Super+Alt+comma", "cycle_master_orientation_prev")
-- es.bind("Super+Alt+period", "cycle_master_orientation_next")
-- Dwindle only:
-- es.bind("Super+Alt+T", "dwindle_toggle_split")
-- es.bind("Super+Alt+S", "dwindle_swap_split")
-- es.bind("Super+Alt+minus", "dwindle_split_decrease")
-- es.bind("Super+Alt+equal", "dwindle_split_increase")
-- es.bind("Super+Alt+V", "dwindle_preselect", 0)  -- next split vertical
-- es.bind("Super+Alt+H", "dwindle_preselect", 1)  -- next split horizontal
-- Multiple masters (master layout only):
-- es.bind("Super+Alt+M", "add_master")     -- focused window joins the master area
-- es.bind("Super+Alt+Shift+M", "remove_master")

-- Quit eswm
es.bind("Super+Alt+Backspace", "quit")

-- Window decorations (border size/gaps/colors, corner radius, titlebar)
es.dsp.set_border_size(2)
es.dsp.set_min_window_size(200, 150)             -- min (width, height) in px for resized/moved windows
es.dsp.set_outer_gap(10)
es.dsp.set_inner_gap(10)
es.dsp.set_border_color_focused(0, 200, 0, 255)   -- green
es.dsp.set_border_color_unfocused(80, 80, 80, 255) -- gray
es.dsp.set_titlebar_color_focused(40, 40, 60, 255)   -- dark slate when focused (fallback when inheriting)
es.dsp.set_titlebar_color_unfocused(30, 30, 30, 255) -- dark gray when unfocused (fallback when inheriting)
es.dsp.set_titlebar_inherit_window(false)             -- opt-in: titlebar = blurred clone of the window's top rows, flat dark chrome (default off = flat opaque colours above)
--es.dsp.set_titlebar_palette_path("~/.local/state/quickshell/kit/user/generated/colors.json") -- opt-in (e30s01): inherit wallpaper palette like GTK/KDE apps, darkened (focused x0.70, unfocused x0.52, luma-capped); wins over the manual colours above; "" clears
es.dsp.set_corner_radius(0)                        -- stored; renderer clipping TBD
es.dsp.set_maximize_mode("edge")                   -- "edge" = no gaps/border + flat bottom corners when maximized; "default" = normal rules
-- Window drop shadow: wide and faint, just enough to lift the window off the
-- wallpaper. 0 blur turns drawing off.
es.dsp.set_shadow_enabled(true)
es.dsp.set_shadow_blur(32)                         -- softness in px
es.dsp.set_shadow_offset(0, 8)                     -- x, y drop (positive y = down)
es.dsp.set_shadow_color(0, 0, 0, 150)              -- RGBA; alpha = peak edge opacity
es.dsp.set_window_opacity_active(1.0)              -- focused window alpha; <1 makes active windows translucent too
es.dsp.set_window_opacity_inactive(1.0)            -- unfocused window alpha; <1 dims inactive windows
es.dsp.set_decoration_sheen(0.2)                   -- glass sheen on borders; 0 = flat (titlebars are flat regardless)
-- Window animation timing (ms) and pop-in scales; defaults shown. Open/close
-- ride the Hyprland emphasizedDecel curve (front-loaded, snappy), moves too;
-- workspace slides use menu_decel. The opening pop-in scale rides an
-- overshooting bezier, so windows pass just past full size and settle.
-- es.config { animation = { open_ms = 240, close_ms = 180, move_ms = 240,
--   workspace_ms = 220, popin_open = 0.96, popin_close = 0.96,
--   presence_curve = "ease_out" } }
-- Closing rides the opening overshoot curve time-reversed: swell, then pop-out.
es.dsp.set_backdrop_blur(0.0)                      -- frosted backdrop radius px for dimmed inactive windows; 0 = off
-- es.dsp.set_blur_app_ids({ "Alacritty" })        -- apps that always frost, even focused
-- Liquid glass optics over the frost (all identity by default):
-- es.config { glass = { tint = { 136, 153, 170, 0 }, brightness = 1.0, contrast = 1.0,
--   saturation = 1.0, vibrancy = 0.0, adaptive_dim = 0.0, adaptive_boost = 0.0,
--   noise = 0.0, fresnel = 0.0, specular = 0.0, specular_angle = 0,
--   chromatic = 0.0, refraction = 0.0, refraction_spread = 1.0, bevel = 0.0, bevel_angle = 315,
--   self_sample = 0.0, xray = false } }
-- es.config { glass_presets = { clear = { refraction = 0.5, chromatic = 0.1, bevel = 0.55, bevel_angle = 315,
--   fresnel = 0.3, specular = 0.4, tint = { 136, 153, 170, 17 } } },
--   glass_apps = { ["kitty"] = "clear" },
--   glass_layers = { ["waybar"] = "clear" } }
-- glass_layers entries are namespace families: "quickshell" frosts the
-- bare namespace and every quickshell:* descendant (colon fence), an
-- exact entry wins over its family. The built-in "frost" preset is
-- plain blur with identity optics — gaussian frost, nothing staged.
-- Layer glass needs set_backdrop_blur > 0 and captures its snapshot
-- even with no window open, so a bare desktop frosts its shell too:
-- es.dsp.set_backdrop_blur(24)
-- es.config { glass_layers = { ["quickshell"] = "frost" } }

-- Liquid glass for translucent Kit surfaces. Enable see-through in Kit.
-- es.dsp.set_backdrop_blur(4)
-- es.config {
--     glass_presets = {
--         liquid = {
--             saturation = 1.25, tint = { 23, 23, 26, 89 },
--             refraction = 1.0, refraction_spread = 1.0, chromatic = 0.06,
--             specular = 0.45, specular_angle = 315, fresnel = 0.45,
--             bevel = 0.0, noise = 0.0,
--         },
--     },
--     glass_layers = {
--         ["quickshell:newbar"] = "liquid",
--         ["quickshell:island"] = "liquid",
--         ["quickshell:sidebarRight"] = "liquid",
--     },
--     glass = { default_preset = "liquid" },
-- }
-- Layer surfaces (bars/panels) share this shadow, except skip-listed
-- namespaces (their visible shape is a pill, not the rect). An entry
-- skips its whole family (entry and entry:...). Replace via es.config;
-- {} skips nothing.
-- es.config { layer_shadow_skip_namespaces = { "quickshell", "ambxst" } }
-- Minimal titlebar. Glass frosts the desktop behind the strip only.
-- Heights 20..64. Set icon_size to 0 to hide the left icon. Fullscreen
-- never has a bar. Apps are matched by the exact app_id in esctl windows.
es.titlebar {
    enabled = true, height = 28, padding = 8, glass = false,
    title = true, font_size = 13, icon_size = 16,
    floating = true, tiled = false, maximized = false, client_decorated = false,
    buttons = {
        order = { "minimize", "maximize", "close" },
        size = 24, spacing = 3, radius = 6, icon_size = 12, hover_ms = 120,
    },
    double_click = "maximize", middle_click = "minimize",
    -- right_click = "maximize",
    apps = {
        kitty = { enabled = true, height = 26 },
        vesktop = { enabled = false },
        -- ["org.example.Editor"] = { glass = true, title = false },
    },
}
-- Input devices (apply live on reload; defaults shown):
-- es.config {
--   pointer  = { sensitivity = 0.0, accel_profile = "adaptive", force_no_accel = false,
--                left_handed = false, natural_scroll = false, middle_emulation = false },
--   touchpad = { accel_profile = "adaptive", force_no_accel = false,
--                tap = true, natural_scroll = false, speed = 0.7,
--                disable_while_typing = true, tap_drag = true, drag_lock = true,
--                clickfinger = false, tap_button_map = "lrm", middle_emulation = false,
--                scroll_method = "two_finger", scroll_button = 0, scroll_button_lock = false },
--   keyboard = { layout = "us", variant = "", model = "", options = "", rules = "",
--                repeat_rate = 25, repeat_delay = 600, numlock_by_default = false },
--   devices = { ["Logitech USB Receiver"] = { sensitivity = 0.4, natural_scroll = true } },
-- }
-- Desktop zoom shares its level with Super + three-finger pinch.
es.bind("Super+equal", "zoom_in")
es.bind("Super+Shift+equal", "zoom_in")
es.bind("Super+plus", "zoom_in")
es.bind("Super+minus", "zoom_out")
es.bind("Super+KP_Add", "zoom_in")
es.bind("Super+KP_Subtract", "zoom_out")

-- Touchpad gestures. Two-finger scrolling and pinch stay with applications.
es.gesture { fingers = 4, direction = "horizontal", action = "workspace" }
es.gesture { fingers = 3, direction = "horizontal", action = "scroll_move" }
es.gesture { fingers = 3, direction = "up", action = "toggle_maximized" }
es.gesture { fingers = 3, direction = "down", action = "toggle_minimize" }
es.gesture { fingers = 3, direction = "swipe", mods = "Super", action = "move" }
es.gesture { fingers = 3, direction = "swipe", mods = "Super+Shift", action = "resize" }
es.gesture { fingers = 3, direction = "pinch", mods = "Super", action = "cursor_zoom", mode = "live" }
-- Optional actions for a named workspace and closing a window.
-- es.gesture { fingers = 4, direction = "down", action = "special", workspace_name = "notes" }
-- es.gesture { fingers = 4, direction = "up", mods = "Super", action = "close" }
-- es.config { gestures = { swipe_threshold = 24, workspace_swipe_distance = 180,
--   workspace_swipe_cancel_ratio = 0.0, workspace_swipe_min_speed_to_force = 0,
--   workspace_swipe_direction_lock_threshold = 8, workspace_swipe_create_new = false } }
-- es.config { touchpad = { tap = true, natural_scroll = true, speed = 0.0,
--   accel_profile = "adaptive", disable_while_typing = true, tap_drag = true,
--   clickfinger = true, tap_button_map = "lrm", scroll_method = "two_finger",
--   scroll_factor = 1.0 } }

es.dsp.set_dock_height(0)                          -- 0 = no dock; bottom dock bar when > 0
es.dsp.set_wm_mode("tiling")                       -- "tiling" or "floating"; default mode for new windows
es.dsp.set_tiling_layout("master")                 -- "master" | "equal" | "dwindle" (per output)
es.dsp.set_master_orientation("left")              -- master area edge: "left" | "right" | "top" | "bottom"
es.dsp.set_dwindle_split_ratio(1.0)                -- dwindle first-child ratio input, 0.1..=1.9 (1.0 = even)

-- Tiling splits: drag within 6px of an internal boundary to resize adjacent
-- tiled windows. Ratios are per output and survive re-arrangements.
--   es.dsp.reset_tiling_splits() -> restore defaults (60% master, equal cells)
--   es.bind("Super+R", "reset_tiling_splits") -- optional keybind
-- Hover shows a left/right or up/down resize cursor on the boundary.

-- Dock (managed by eswm, rendered server-side):
--   es.dock.entries() -> [{id, app_id, title, minimized, focused}]
--   es.dock.activate(id)   -> focus/restore a docked window
--   es.dock.toggle_minimize(id) -> minimize/restore a docked window
-- Click in the dock bar: left-click focuses, right-click toggles minimize.
