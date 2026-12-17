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
es.bind("Alt+Tab", "alt_tab_next")
es.bind("Alt+Shift+Tab", "alt_tab_prev")

es.bind("Super+Tab", "cycle_focus_next")
es.bind("Super+Shift+Tab", "cycle_focus_prev")
es.bind("Super+E", "focus_workspace_next")
es.bind("Super+W", "focus_workspace_prev")

-- Touchpad gestures: 4-finger swipe switches workspace
-- (fingers left = next workspace, right = prev — swap the
-- pair to invert). Same action table as es.bind.
es.gesture("4-finger swipe-left", "focus_workspace_next")
es.gesture("4-finger swipe-right", "focus_workspace_prev")

-- Quit
es.bind("Super+Shift+Q", "quit")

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
