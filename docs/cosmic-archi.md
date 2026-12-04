# Cosmic Architecture (cosmic-comp)

Mermaid diagrams showing how cosmic-comp fits together. Source: `/home/yugaaank/Projects/cosmic-comp` at `HEAD`. Independent compositor for COSMIC desktop, ~120k LOC Rust, Cargo, Smithay + calloop, Aquamarine-style KMS/GBM/EGL backend.

---

## 1. Module Dependency Graph

```mermaid
graph TD
    %% Entry
    main["src/main.rs"]
    main --> lib["src/lib.rs: run()"]
    
    %% Core modules
    lib --> state["src/state.rs: State"]
    lib --> backend["src/backend/"]
    lib --> shell["src/shell/"]
    lib --> wayland["src/wayland/"]
    lib --> input["src/input/"]
    lib --> config["src/config/"]
    lib --> dbus["src/dbus.rs"]
    lib --> session["src/session.rs"]
    lib --> xwayland["src/xwayland.rs"]
    lib --> libei["src/libei.rs"]
    lib --> theme["src/theme.rs"]
    lib --> hooks["src/hooks.rs"]
    lib --> utils["src/utils/"]
    lib --> logger["src/logger.rs"]
    
    %% Backend
    backend --> kms["kms/: KmsState, Device, Surface"]
    backend --> render["render/: GlMultiError, RendererRef, animations"]
    backend --> winit["winit.rs: WinitState (nested)"]
    backend --> x11["x11.rs: X11State"]
    
    %% Shell
    shell --> element["element/: Window, Stack, Surface"]
    shell --> focus["focus/: FocusTarget, Stage, WindowGroup"]
    shell --> layout["layout/: Tiling, Floating, ResizeIndicator"]
    shell --> grabs["grabs/: MoveGrab, MenuGrab"]
    shell --> workspace["workspace.rs"]
    shell --> seats["seats.rs"]
    shell --> zoom["zoom.rs"]
    
    %% Wayland
    wayland --> handlers["handlers/: compositor, xdg_shell, data_device, ..."]
    wayland --> protocols["protocols/: 30+ protocol implementations"]
    wayland --> compositor["compositor/: CompositorState, SurfaceData"]
    
    %% Input
    input --> gestures["gestures/"]
    input --> tablet_emu["tablet_emu.rs"]
    input --> key_bindings["key_bindings.rs"]
    input --> input_config["input_config.rs"]
    
    %% Config
    config --> cosmic_comp_config["cosmic-comp-config crate"]
    
    %% IPC
    lib --> cosmic_comp_ipc["cosmic-comp-ipc crate"]
    
    %% External deps
    lib --> smithay["smithay 0.7+"]
    lib --> calloop["calloop"]
    lib --> cosmic_config["cosmic_config"]
    lib --> cosmic_protocols["cosmic_protocols"]
```

---

## 2. Wayland Globals → Handlers

```mermaid
graph LR
    subgraph "Registered in State (state.rs ~400 lines of globals)"
        G["wl_display globals via Smithay"]
    end
    
    G -->|wl_compositor| C["CompositorState"]
    G -->|wl_subcompositor| C
    G -->|wl_shm| SHM["ShmState"]
    G -->|wp_viewporter| V["ViewporterState"]
    G -->|zwlr_layer_shell_v1| L["WlrLayerShellState"]
    G -->|zxdg_decoration_manager_v1| D["XdgDecorationState"]
    G -->|org_kde_kwin_server_decoration| KD["KdeDecorationState"]
    G -->|wl_seat| S["SeatState + WaylandFocus"]
    G -->|wl_data_device_manager| DD["DataDeviceState"]
    G -->|zwp_primary_selection_v1| PS["PrimarySelectionState"]
    G -->|ext_data_control_v1| EDC["ExtDataControlState"]
    G -->|wlr_data_control| WDC["WlrDataControlState"]
    G -->|xdg_activation_v1| XA["XdgActivationState"]
    G -->|ext_session_lock_v1| SL["SessionLockManagerState + SessionLockLayerState"]
    G -->|xdg_wm_base| XS["XdgShellState + XdgDialogState"]
    G -->|wl_output / zxdg_output_v1| O["OutputManagerState"]
    G -->|zwp_linux_dmabuf_v1| DMA["DmabufState + DmabufGlobal"]
    G -->|wp_fractional_scale_v1| FS["FractionalScaleManagerState"]
    G -->|wp_cursor_shape_v1| CS["CursorShapeManagerState"]
    G -->|wp_presentation| P["PresentationState"]
    G -->|zwp_pointer_constraints_v1| PC["PointerConstraintsState"]
    G -->|zwp_relative_pointer_v1| RP["RelativePointerManagerState"]
    G -->|wlr_screencopy| SC["Screencopy (multiple)"]
    G -->|ext_image_copy_capture| ICC["ImageCopyCaptureState"]
    G -->|zcosmic_workspace_v2| CW["WorkspaceState"]
    G -->|ext_workspace| EW["OutputConfigurationState"]
    G -->|toplevel_management| TM["ToplevelManagementState"]
    G -->|toplevel_info| TI["ToplevelInfoState"]
    G -->|keyboard_layout| KL["KeyboardLayoutState"]
    G -->|output_power| OP["OutputPowerState"]
    G -->|overlap_notify| ON["OverlapNotifyState"]
    G -->|corner_radius| CR["CornerRadiusState"]
    G -->|alpha_modifier| AM["AlphaModifierState"]
    G -->|background_effect| BE["BackgroundEffectState"]
    G -->|idle_inhibit| II["IdleInhibitManagerState"]
    G -->|idle_notify| IN["IdleNotifierState"]
    G -->|image_capture_source| ICS["OutputCaptureSourceState + ToplevelCaptureSourceState"]
    G -->|input_method| IM["InputMethodManagerState"]
    G -->|keyboard_shortcuts_inhibit| KSI["KeyboardShortcutsInhibitState"]
    G -->|pointer_gestures| PG["PointerGesturesState"]
    G -->|pointer_warp| PW["PointerWarpManager"]
    G -->|security_context| SEC["SecurityContextState"]
    G -->|single_pixel_buffer| SPB["SinglePixelBufferState"]
    G -->|tablet_manager| TAB["TabletManagerState"]
    G -->|text_input| TI2["TextInputManagerState"]
    G -->|viewporter| VP["ViewporterState"]
    G -->|virtual_keyboard| VK["VirtualKeyboardManagerState"]
    G -->|xdg_foreign| XF["XdgForeignState"]
    G -->|xwayland_keyboard_grab| XKG["XWaylandKeyboardGrabState"]
    G -->|xwayland_shell| XWS["XWaylandShellState"]
    G -->|drm| DRM["WlDrmState"]
    G -->|fixes| FIX["FixesState"]
    G -->|relative_pointer| REL["RelativePointerManagerState"]
```

---

## 3. Frame Loop (state.rs + backend/kms/)

```mermaid
flowchart TD
    A["EventLoop<State>::run"] --> B["loop {\n  dispatch sources\n  process timers\n}"]
    B --> C["LibSeatSession\n→ session pause/resume"]
    B --> D["LibinputInputBackend\n→ pointer/keyboard/touch events"]
    B --> E["UdevBackend\n→ DRM hotplug, connector changes"]
    B --> F["ListeningSocketSource\n→ Wayland client connections"]
    B --> G["Timer sources\n→ animations, frame callbacks"]
    B --> H["Generic source\n→ Wayland display fd"]
    
    subgraph "Render path"
        G --> Anim["AnimationManager::tick"]
        Anim --> Anim2["progress → redraw_needed"]
        Anim2 --> Output["OutputManagerState\n→ schedule_output_repaint"]
        Output --> Commit["OutputCommitCoordinator\n→ commit_output"]
        Commit --> Kms["KmsState::render_output"]
        Kms --> Scene["build_output_scene"]
        Scene --> Elements["CosmicMappedRenderElement\nWorkspaceRenderElement\nSurfaceRenderElement"]
        Elements --> GLRenderer["GlowRenderer / GlesRenderer\n→ MultiRenderer"]
        GLRenderer --> Damage["OutputDamageTracker"]
        Damage --> Flip["page_flip / commit DRM atomic"]
        Flip --> VBlank["vblank / frame event"]
        VBlank --> Callback["frame callbacks\n→ send_frames_surface_tree"]
    end
    
    subgraph "Animations (spring physics)"
        Anim --> Spring["Spring::tick\nkeyframe::EaseInOutCubic"]
        Spring --> Workspace["WorkspaceDelta\n→ slide/zoom/fade"]
        Spring --> Window["Window open/close/minimize\n→ spring scale/alpha"]
        Spring --> Overview["OverviewMode\n→ grid zoom"]
        Spring --> Zoom["ZoomState\n→ magnifier"]
    end
```

---

## 4. Window Lifecycle (shell/ + wayland/handlers/xdg_shell/)

```mermaid
stateDiagram-v2
    [*] --> PendingCommit: XDG toplevel created
    PendingCommit --> Mapped: first commit with buffer
    Mapped --> Tiled: layout assigns tile
    Mapped --> Floating: toggle_floating / rule
    Tiled --> Maximized: toggle_maximized
    Tiled --> Fullscreen: toggle_fullscreen
    Floating --> Maximized: toggle_maximized
    Floating --> Fullscreen: toggle_fullscreen
    Maximized --> Tiled: toggle_maximized
    Fullscreen --> Tiled: toggle_fullscreen
    Tiled --> Minimized: toggle_minimize
    Floating --> Minimized: toggle_minimize
    Minimized --> Tiled: toggle_minimize (restore)
    Minimized --> Floating: toggle_minimize (restore)
    Tiled --> Closing: close button / kill
    Floating --> Closing: close button / kill
    Maximized --> Closing: close button / kill
    Fullscreen --> Closing: close button / kill
    Minimized --> Closing: close button / kill
    Closing --> FadingOut: spring animation
    FadingOut --> [*]: animation done
```

---

## 5. Window State Model

```mermaid
classDiagram
    class CosmicSurface {
        +window: CosmicWindow
        +popup: Option<PopupKind>
        +layer: Option<LayerSurface>
        +xdg_toplevel: XdgToplevelSurfaceData
        +pending_states: Vec<XdgToplevelState>
        +current_states: Vec<XdgToplevelState>
        +geometry: Rectangle
        +window_geometry: Rectangle
        +maximized: bool
        +fullscreen: bool
        +minimized: bool
        +tiled: bool
        +floating: bool
        +workspace: WorkspaceId
        +output: OutputId
        +decoration: DecorationMode
        +alpha: f32
        +scale: f32
        +z_index: i32
        +spring: Spring
    }
    
    class CosmicWindow {
        +surface: CosmicSurface
        +app_id: String
        +title: String
        +pid: u32
        +window_type: WindowType
        +rules: ApplicationException
        +decoration: Option<CosmicDecoration>
        +blur: bool
        +opacity: f32
        +corner_radius: u32
    }
    
    class Workspace {
        +id: WorkspaceId
        +name: String
        +output: OutputId
        +mode: WorkspaceMode
        +layout: WorkspaceLayout
        +elements: Vec<CosmicSurface>
        +tiling: TilingLayout
        +pinned: Vec<PinnedWorkspace>
        +active_window: Option<CosmicSurface>
        +overview: bool
        +animation: WorkspaceDelta
    }
    
    class Output {
        +id: OutputId
        +name: String
        +mode: OutputMode
        +scale: Scale
        +transform: Transform
        +position: Point
        +workspace: WorkspaceId
        +workspace_history: Vec<WorkspaceId>
        +damage_tracker: OutputDamageTracker
        +frame_scheduler: MonitorFrameScheduler
    }
    
    class State {
        +surfaces: IndexMap<SurfaceId, CosmicSurface>
        +windows: IndexMap<WindowId, CosmicWindow>
        +workspaces: IndexMap<WorkspaceId, Workspace>
        +outputs: IndexMap<OutputId, Output>
        +focus: FocusTarget
        +seat: Seat
        +backend: BackendData
        +shell: Shell
        +animations: AnimationManager
    }
    
    State --> CosmicSurface
    State --> CosmicWindow
    State --> Workspace
    State --> Output
    CosmicSurface --> CosmicWindow
    Workspace --> CosmicSurface
    Output --> Workspace
```

---

## 6. Focus Flow (shell/focus/ + wayland/seat/)

```mermaid
sequenceDiagram
    participant User
    participant Input as input/
    participant Seat as SeatExt
    participant Focus as focus::FocusTarget
    participant Shell as Shell
    participant Wayland as wayland/seat/
    
    User->>Input: pointer move / key press / touch
    Input->>Seat: process_input_event
    Seat->>Focus: update_focus_target
    Focus->>Focus: hit_test_order()
    alt Exclusive layer (overlay/top)
        Focus->>Wayland: layer gets keyboard
    else OnDemand layer + click
        Focus->>Wayland: layer gets keyboard
    else Popup (xdg_popup)
        Focus->>Wayland: popup gets keyboard
    else
        Focus->>Shell: focus_window(window)
        Shell->>Shell: workspace.active_window = window
        Shell->>Wayland: xdg_toplevel.configure(activated)
        Shell->>Wayland: set_data_device_focus
        Shell->>Wayland: set_primary_focus
    end
```

---

## 7. Input Hit-Test Order (shell/focus/target.rs)

```mermaid
flowchart TD
    Pos["pointer position"]
    Pos --> OL["overlay layers\nlayer_map.layer_under"]
    OL -->|hit| LHit["layer surface"]
    OL -->|miss| FS["fullscreen window"]
    FS -->|hit| FHit["fullscreen window"]
    FS -->|miss| TL["top layers"]
    TL -->|hit| THit["layer surface"]
    TL -->|miss| ActiveWS["active workspace windows\nfront→back"]
    ActiveWS -->|hit| WHit["window + popups + subsurfaces"]
    ActiveWS -->|miss| BL["bottom + background layers"]
    BL -->|hit| BHit["layer surface"]
    BL -->|miss| NoHit["root / background"]
```

---

## 8. Animations (backend/render/animations/spring/)

```mermaid
graph LR
    subgraph "Spring Physics (keyframe::EaseInOutCubic)"
        Clock["AnimationManager::tick"]
    end
    
    Clock --> Workspace["WorkspaceDelta\nslide / crossfade / overview grid"]
    Clock --> Window["Window animation\nopen scale 0.8→1.0\nclose scale 1.0→0.8 + fade\nminimize slide down"]
    Clock --> Special["Special workspace\nslide from edge"]
    Clock --> Overview["OverviewMode\nwindow grid zoom"]
    Clock --> Zoom["ZoomState\nmagnifier follow cursor"]
    Clock --> Border["Border color spring"]
    Clock --> Blur["Blur radius spring"]
    Clock --> Decoration["Decoration spring"]
    
    subgraph "Durations"
        Workspace -.-> D1["~200ms (ANIMATION_DURATION)"]
        Window -.-> D2["~150-300ms"]
        Overview -.-> D3["~250ms"]
    end
    
    subgraph "Render integration"
        Workspace --> Scene["WorkspaceRenderElement\n→ x_offset in render"]
        Window --> Scene["CosmicMappedRenderElement\n→ alpha/scale/transform"]
        Overview --> Scene["OverviewRenderElement\n→ grid positions"]
    end
```

---

## 9. Tiling Layout (shell/layout/tiling/)

```mermaid
graph TD
    Config["TileBehavior\nTileDirection\nTileGap"] --> Layout["TilingLayout"]
    Layout --> Master["Master area\nratio: 0.6 default"]
    Layout --> Stack["Stack area\nfair/equal split"]
    Layout --> Direction["Left/Right/Top/Bottom"]
    
    Workspace["Workspace"] --> Tiling["TilingLayout"]
    Tiling --> Place["place_windows()"]
    Place --> Rect["calculate_tile_rect()"]
    Rect --> Gaps["apply gaps"]
    Gaps --> Animate["spring to target"]
    
    subgraph "Operations"
        Split["split_ratio\nincrease/decrease"]
        Swap["swap_with_main"]
        Move["move_window\nfocus_direction"]
        Resize["resize_direction"]
        Flip["flip_layout"]
    end
    
    Tiling -.-> Exceptions["TilingExceptions\nfloating, fullscreen,\nmaximized, minimized"]
```

---

## 10. Config System (config/ + cosmic_comp_config + cosmic_config)

```mermaid
graph TD
    Files["~/.config/cosmic/comp.toml\n/etc/cosmic/comp.toml"] --> Load["cosmic_config::ConfigSet::load"]
    Load --> Watch["file watcher → reload"]
    Watch --> Schema["ConfigSchema\nappearance, shortcuts,\nwindow_rules, gestures"]
    
    Schema --> Appearance["AppearanceConfig\nborder, radius, blur,\nopacity, shadows, animations"]
    Schema --> Shortcuts["shortcuts::Config\nbindings, submaps,\nmouse, gestures"]
    Schema --> WindowRules["window_rules\nmatch: app_id, title\nproperties: float, tile,\nworkspace, size, opacity"]
    Schema --> Gestures["gestures\nswipe, pinch, hold,\nthresholds, actions"]
    Schema --> Workspace["workspace\npinned, default_layout,\nbehavior"]
    
    Appearance --> Runtime["Config::get"]
    Shortcuts --> KeyBindings["KeyBindings::handle"]
    WindowRules --> Rules["apply_rules()"]
    Gestures --> GestureState["GestureState::update"]
```

---

## 11. IPC (cosmic-comp-ipc crate)

```mermaid
graph LR
    subgraph "Client (cosmic-comp-ipc/src/)"
        CLI["IPC client"]
        CLI --> Request["JSON-RPC request"]
        Request --> Socket["Unix socket\n$XDG_RUNTIME_DIR/cosmic/comp.socket"]
    end
    
    subgraph "Server (src/shell/ + hooks.rs)"
        Socket --> Listener["IPC listener\ncalloop Generic source"]
        Listener --> Dispatch["dispatch_ipc"]
        Dispatch --> Actions["Actions\nget_workspaces\nget_windows\nfocus_window\nclose_window\nmove_window\nresize_window\nset_workspace\ntoggle_overview\n..."]
        Actions --> State["Shell / State mutation"]
        State --> Events["Events\nwindow_opened\nwindow_closed\nwindow_focused\nworkspace_changed\noutput_added\n..."]
        Events --> Subscribers["IPC subscribers\npush JSON"]
    end
    
    subgraph "Protocol"
        Proto["JSON-RPC 2.0\nmethod, params, id"]
    end
```

---

## 12. Render Pipeline (backend/render/ + shell/element/)

```mermaid
flowchart LR
    subgraph "Scene Build (output_elements.rs)"
        Scene["build_output_scene"]
        Scene --> WorkspaceEl["WorkspaceRenderElement\n→ tiling/floating/overview"]
        Scene --> WindowEl["CosmicMappedRenderElement\n→ SurfaceRenderElement"]
        Scene --> LayerEl["LayerRenderElement\n→ wlr_layer_shell"]
        Scene --> PopupEl["PopupRenderElement"]
        Scene --> DecoEl["DecorationRenderElement"]
        Scene --> CursorEl["CursorRenderElement"]
        Scene --> ShadowEl["ShadowRenderElement"]
        Scene --> BlurEl["BlurRenderElement"]
        Scene --> BackgroundEl["BackgroundEffectRenderElement"]
    end
    
    subgraph "GLRenderer (multigpu)"
        Render["GlowRenderer / GlesRenderer\n→ MultiRenderer"]
        Render --> Pass["RenderPass"]
        Pass --> Opaque["Opaque pass"]
        Pass --> Translucent["Translucent pass"]
        Pass --> BlurPass["Blur pass\nBlurShaders"]
        Pass --> ShadowPass["Shadow pass\nSHADOW_SHADER"]
        Pass --> DecoPass["Decoration pass\nCLIPPING_SHADER"]
        Pass --> CursorPass["Cursor pass"]
    end
    
    subgraph "Shaders"
        Shader["Shader programs"]
        Shader --> Rounded["Rounded corners\nCLIPPING_SHADER"]
        Shader --> BlurShader["Gaussian blur\nBlurShaders"]
        Shader --> Deco["Decoration\nSHADOW_SHADER"]
        Shader --> Color["ColorManagement\nICC profiles"]
    end
    
    Scene --> Render
    Shader --> Render
```

---

## 13. Spawn / Exec Path

```mermaid
flowchart LR
    Config["exec / exec-once\nbind → dispatcher"] --> Exec["spawn_command"]
    Exec --> Shell["Command::new(sh).arg(-c).arg(cmd)"]
    Shell --> Env["WAYLAND_DISPLAY\nXDG_CURRENT_DESKTOP=Cosmic\nCOSMIC_SESSION=1"]
    Env --> Spawn["fork + exec"]
    Spawn --> Child["child process"]
    Child --> Log["stdout/stderr → journal"]
    Child --> Reaper["SIGCHLD handler"]
    Reaper --> Clean["waitpid loop"]
```

---

## 14. Backend Variants

```mermaid
graph TD
    BackendData["BackendData enum"] --> Kms["KmsState\nKMS/GBM/EGL\nprimary"]
    BackendData --> Winit["WinitState\nWayland/X11 nested"]
    BackendData --> X11["X11State\nX11 backend"]
    
    Kms --> Device["Device per GPU\nDrmDeviceFd + EGLDisplay"]
    Kms --> GpuMgr["GpuManager<GbmGlowBackend>\nmultigpu"]
    Kms --> Session["LibSeatSession\nlibseat/logind"]
    Kms --> Input["LibinputInputBackend"]
    Kms --> Udev["UdevBackend\nhotplug"]
    Kms --> Render["GlesRenderer / GlowRenderer"]
    
    Winit --> Wayland["wl_display connect"]
    Winit --> X11Nested["X11 nested"]
    
    X11 --> XConn["XCB connection"]
```

---

## 15. Build / CI Pipeline

```mermaid
graph TD
    Source["src/ + cosmic-comp-config + cosmic-comp-ipc"] --> Cargo["Cargo.toml workspace"]
    Cargo --> Build["just build-release"]
    Build --> Check["just check\nclippy pedantic"]
    Check --> Fmt["cargo fmt --check"]
    Fmt --> Test["cargo test"]
    Test --> CI["GitHub Actions\nubuntu + nix"]
    CI -->|green| Release["Release\nNix flake"]
```

---

## Verify Commands

```bash
# module count
find src -name "*.rs" | wc -l                    # expect ~200

# globals registered
grep -r "State::new" src/state.rs | wc -l        # expect 1

# protocols implemented
ls src/wayland/protocols/ | wc -l                # expect 30+

# build
just build-release

# check
just check

# run nested (for dev)
cosmic-comp --backend winit
```

---

All diagrams reflect current cosmic-comp at `HEAD` in `/home/yugaaank/Projects/cosmic-comp`. Update when the code changes.