-- Default keybind template for eswm.
-- Copy to ~/.config/eswm/config.lua and edit as needed.
-- No keybinds are compiled into the binary; an empty config binds nothing.

-- Workspace switching: Super+1..9
es.bind("Super+1", "switch_workspace", 1)
es.bind("Super+2", "switch_workspace", 2)
es.bind("Super+3", "switch_workspace", 3)
es.bind("Super+4", "switch_workspace", 4)
es.bind("Super+5", "switch_workspace", 5)
es.bind("Super+6", "switch_workspace", 6)
es.bind("Super+7", "switch_workspace", 7)
es.bind("Super+8", "switch_workspace", 8)
es.bind("Super+9", "switch_workspace", 9)

-- Move window between workspaces: Super+Shift+1..9
es.bind("Super+Shift+1", "move_window_to_workspace", 1)
es.bind("Super+Shift+2", "move_window_to_workspace", 2)
es.bind("Super+Shift+3", "move_window_to_workspace", 3)
es.bind("Super+Shift+4", "move_window_to_workspace", 4)
es.bind("Super+Shift+5", "move_window_to_workspace", 5)
es.bind("Super+Shift+6", "move_window_to_workspace", 6)
es.bind("Super+Shift+7", "move_window_to_workspace", 7)
es.bind("Super+Shift+8", "move_window_to_workspace", 8)
es.bind("Super+Shift+9", "move_window_to_workspace", 9)

-- Common controls
es.bind("Super+Return", "spawn_terminal")
es.bind("Super+q", "close_window")
es.bind("Super+M", "toggle_minimize")
es.bind("Super+F", "toggle_fullscreen")
es.bind("Super+Space", "toggle_window_mode")

-- Alt+Tab window switching. Minimized windows are restored when selected.
--   alt_tab_scope = "workspace" -> cycle only the active workspace
--   alt_tab_scope = "global"    -> cycle across every workspace
es.config { alt_tab_scope = "workspace" }
-- Follow-focus cursor (default on): hover focuses a window; keyboard focus
-- warps the cursor into it. Set false to keep click-only focus.
--es.config { follow_focus_cursor = false }
es.bind("Alt+Tab", "alt_tab_next")
es.bind("Alt+Shift+Tab", "alt_tab_prev")

es.bind("Super+Tab", "cycle_focus_next")
es.bind("Super+Shift+Tab", "cycle_focus_prev")
es.bind("Super+E", "focus_workspace_next")
es.bind("Super+W", "focus_workspace_prev")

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

-- Directional focus between tiled windows (e32s07): geometric nearest-neighbour.
es.bind("Super+Left", "focus_left")
es.bind("Super+Right", "focus_right")
es.bind("Super+Up", "focus_up")
es.bind("Super+Down", "focus_down")

-- Layout actions (e32s04-s06). Harmless no-ops when the current layout
-- does not support them — binds never leak to the focused client.
-- Master ratio (mfact) and orientation edge:
es.bind("Super+period", "increase_master_ratio")
es.bind("Super+comma", "decrease_master_ratio")
es.bind("Super+Alt+period", "cycle_master_orientation_next")
es.bind("Super+Alt+comma", "cycle_master_orientation_prev")
-- Multiple masters share the master area:
es.bind("Super+Alt+M", "add_master")
es.bind("Super+Alt+Shift+M", "remove_master")
-- Dwindle split ops (no-ops outside the dwindle layout):
es.bind("Super+Alt+T", "dwindle_toggle_split")
es.bind("Super+Alt+S", "dwindle_swap_split")
es.bind("Super+Alt+equal", "dwindle_split_increase")
es.bind("Super+Alt+minus", "dwindle_split_decrease")
es.bind("Super+Alt+H", "dwindle_preselect", 1) -- next split horizontal
es.bind("Super+Alt+V", "dwindle_preselect", 0) -- next split vertical

-- Quit
es.bind("Super+Shift+Q", "quit")

-- Tiling layouts (e32): master (default), equal grid, or dwindle binary tree.
-- Master orientation picks the edge the master area hugs.
--es.dsp.set_tiling_layout("dwindle")
--es.dsp.set_master_orientation("right")        -- "left" | "right" | "top" | "bottom"
--es.dsp.set_dwindle_split_ratio(1.0)           -- 0.1..=1.9, 1.0 = even splits

-- Minimal floating titlebars. Use enabled = false to hide them.
es.titlebar { glass = false }

-- Titlebar colours from the wallpaper palette (e30s01, opt-in):
-- point eswm at the Material palette file your shell generates
-- (kit writes ~/.local/state/quickshell/kit/user/generated/colors.json;
-- matugen users: your colors.json output path works too). eswm
-- darkens its surface_container_high anchor into the focused bar
-- (x0.70) and unfocused bar (x0.52), luminance-capped so light
-- palettes still land in dark chrome, and re-reads the file on
-- change — the same live inheritance kit gives GTK/KDE apps.
-- When set, the palette wins over set_titlebar_color_* below.
--es.dsp.set_titlebar_palette_path("~/.local/state/quickshell/kit/user/generated/colors.json")
--es.dsp.set_titlebar_palette_focused_darkening(0.70)   -- 0.0..=1.0
--es.dsp.set_titlebar_palette_unfocused_darkening(0.52) -- 0.0..=1.0
--es.dsp.set_titlebar_color_focused(56, 58, 62, 255)    -- fallback colours when no palette is set
--es.dsp.set_titlebar_color_unfocused(42, 44, 47, 255)
