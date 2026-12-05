# Feature gap audit — eswm vs cosmic-comp vs Hyprland (2026-12-06)

Method: protocol inventories from the local clones
(`~/Projects/cosmic-comp/src/wayland/{protocols,handlers}`,
`~/Projects/Hyprland/src/protocols/`) and smithay 0.7's module list,
against eswm's actual globals (`new_state` in `src/main.rs` plus the
udev DMABUF global) and shipped epics e02–e18 (`specs/release-plan.yaml`).
Effort column: **S** = smithay 0.7 ships a ready state (integration
only), **V** = needs vendored XML + custom state (like e17), **C** =
custom-protocol design work.

## What eswm already implements

| Surface | Evidence |
|---|---|
| wl_compositor, wl_shm, wl_output + xdg-output, wp_viewporter | `new_state` |
| xdg-shell (toplevel/popup), xdg-decoration | `new_state` |
| wl_seat (keyboard/pointer; **no touch device**) | `SeatState`, udev comment "no tablet/touch/gestures" |
| wl_data_device, primary selection, ext-data-control | `new_state` |
| xdg-activation, ext-session-lock, wp_idle_inhibit | `new_state` |
| zwlr_foreign_toplevel_manager v3 (custom, e17) | `src/foreign_toplevel.rs` |
| linux-dmabuf feedback, presentation feedback objects on frames | udev globals / `Kind::Vsync` |
| WM: master+equal layouts, floating, per-output workspaces, MRU alt-tab, Lua config/rules/binds, fixed 150 ms animations, shadows, inactive opacity + backdrop blur (e18), esctl IPC + event stream | epics e02–e18 |

## Protocol gaps (both references have them; eswm doesn't)

| Protocol | Cosmic | Hyprland | Smithay 0.7 | Effort | Why it matters |
|---|---|---|---|---|---|
| wp_fractional_scale_v1 | fractional_scale handler | FractionalScale | **ships state** | S | Correct 125%/150% scaling hints; eswm tracks fractional internally but never advertises the manager |
| wp_cursor_shape_v1 | (via smithay) | CursorShape | **ships state** | S | Modern clients (GTK4/Qt6) request shapes; legacy fallback works but is poorer |
| wp_pointer_constraints_v1 + relative_pointer | handlers present | PointerConstraints/RelativePointer | **ships both** | S | Games, VMs, portals — confinement + raw motion |
| text-input v1/v3 + input-method v2 | handlers present | TextInputV1/V3, InputMethodV2 | **ships states** | S–M | IME (CJK) in clients; biggest functional hole for daily use |
| virtual-keyboard / virtual-pointer | virtual_keyboard | VirtualKeyboard/VirtualPointer | **ships keyboard** (pointer via seat) | S | Remote desktop, OSK, automation, KVM |
| tablet manager (tool/pad) | tablet_manager | Tablet | **ships state** | M | Drawing tablets; udev.rs:2 already flags "no tablet" |
| pointer gestures (swipe/pinch) | — | PointerGestures | **ships state** | S | Touchpad workspace switching |
| ext-idle-notify (idle actions) | idle_notify | IdleNotify | **ships state** | S | Auto-lock/idle hooks for shells (we have inhibit only) |
| keyboard-shortcuts-inhibit | handler | ShortcutsInhibit | **ships state** | S | Clients/shells grabbing shortcuts (e.g. browser fullscreen) |
| wlr-screencopy + image-capture-source | image_capture_source (custom) | Screencopy, ImageCopyCapture, InputCapture | **absent** (capture is desktop-side) | V/C | Screenshots, screen-share portals, OBS — Tacit screenshot/share features |
| wp_security_context_v1 | handler | SecurityContext | **ships state** | S | Sandboxed-client identification (portals) |
| wp_alpha_modifier_v1 | — | AlphaModifier | **ships state** | S | Client-driven per-surface alpha; pairs with e18 transparency |
| wp_single_pixel_buffer_v1 | (smithay) | SinglePixel | **ships state** | S | Cheap solid surfaces (shells/menus) |
| wp_content_type_v1 | (smithay) | ContentType | **ships state** | S | Game/video latency hints |
| wp_commit_timing_v1 + wp_fifo_v1 | — | CommitTiming, Fifo | **ships both** | S | Low-latency frame pacing for games |
| wp_tearing_control_v1 | — | TearingControl | absent | V | Tearing for competitive games (Hyprland headline feature) |
| wlr-output-management / cosmic output_configuration | custom protocol | OutputManagement | absent (xdg-output only) | C | Display config from shells/GUI; eswm outputs are config-file only today |
| ext-workspace / cosmic workspace protocol | custom workspace protocol | ExtWorkspace | absent | C | Native workspace UI in shells (Tacit currently polls esctl IPC) |
| idle, lock_notify extras | idle_notify, session_lock_layer | LockNotify | partial | S | Lock-screen polish (lock surfaces on layer bands) |
| xdg-foreign-v2 | (smithay xdg_foreign) | XDGForeignV2 | **ships state** | S | Cross-client popup parenting |
| xdg dialog / toplevel tag / system bell | — | XDGDialog, XDGTag, XDGBell | **ships tag+bell** | S | Windowbell, tagged windows, dialogs |
| global shortcuts (wp_global_shortcuts, xx-hotkey) | — | GlobalShortcuts, XXHotkey | absent | V/C | Client-defined shortcuts (Discord, Steam, slicers) |
| gamma control (wlr-gamma-control) | drm.rs | GammaControl | absent | V | Night-light / color calibration clients |
| color management (wp_color_management_v1) | — | ColorManagement | absent | V/C | HDR pipelines |
| DRM lease + syncobj timeline | handlers | DRMLease, DRMSyncobj | **ships both** | M | VR/headset passthrough, implicit-sync correctness |
| kde server-decoration + background-effect (blur) | background_effect handler | ServerDecorationKDE, BackgroundEffect | absent | V | Client-requested decorations/blur regions (our blur is config-driven instead) |
| toplevel export (dma-buf capture per-window) | — | ToplevelExport | absent | V | OBS per-window capture |
| cosmic custom: toplevel-info, toplevel-management, overlap-notify, keyboard-layout, corner-radius, a11y, session-lock-layer | protocols/ dir | — | absent | C | Richer shell integration (corner-radius protocol = clients requesting rounding; overlap-notify for shadows) |
| XWayland | xwayland.rs | built-in | smithay XWaylandShellState **ships** | M–L | X11-only apps; big chunk, deliberate omission so far |

## WM-feature gaps (non-protocol)

| Feature | Cosmic | Hyprland | eswm |
|---|---|---|---|
| Layouts | horizontal/vertical/grid tiling, sticky, zoom | dwindle, master, scroll, monocle | master + equal only; no dwindle/scroll/grid/tabs/groups |
| Animations | spring system, per-effect | bezier/spring curves, per-effect config | fixed 150 ms linear, no Lua knobs (deliberate in e15) |
| Window rules depth | cosmic rules via config | rules v2 (dynamic, workspace/title/class/pid) | basic app_id/window_rule (e09) — no dynamic title/workspace rules |
| Workspace rules | per-output, always-on workspaces | named/persistent, per-ws gaps/layout, monitor assignment | numbered per output; no persistence-by-name rules |
| Gestures | touchpad swipe (libinputei?) | configurable gestures | none (touch unsupported) |
| VRR / adaptive sync | output config | VRR per output | fixed modes only |
| HDR output | color mgmt work | experimental HDR | SDR only |
| Blur/shadow config depth | theme-based | blur passes (xray, contrast, noise), glow, gradient borders | blur done (e18); no glow/gradient borders/blur-noise |
| Groups / pinning / locked windows | sticky windows | groups, supergroups, pin | none |
| Environ/embed | libei remote input, RDP plans, cosmic-store as shell services | hyprpaper, hyprlock, hypridle companions | none (compositor only; Tacit is the shell) |

## Recommended order (Tacit-first)

1. **Cheap smithay-state bundle** (S effort each, one epic of small
   integrations like e13): fractional-scale, cursor-shape,
   idle-notify, keyboard-shortcuts-inhibit, single-pixel,
   security-context, alpha-modifier.
2. **Input cluster**: text-input v3 + input-method v2, virtual-keyboard,
   pointer-constraints + relative-pointer, tablet manager, gestures.
3. **Capture cluster**: wlr-screencopy first (custom state on existing
   snapshot machinery from e18s02!), then image-copy-capture for portals.
4. **Shell-native protocols**: ext-workspace + wlr-output-management
   (replaces esctl polling for Tacit), kde-blur/background-effect
   (clients request their own frost regions).
5. **Gaming/HDR cluster**: tearing, commit-timing/fifo wiring,
   color-management, DRM lease.
6. **Big rocks, only if wanted**: XWayland, dwindle/scroll layouts,
   configurable animation curves, workspace rules v2.

## Not gaps (deliberate, keep)

- Lua-only config (both references use files too; eswm's is a product lock)
- esctl native IPC (Tacit route; wlr-foreign now covers generic clients)
- No compositor-companion daemons (wallpaper/lock/store are shells' jobs here)
