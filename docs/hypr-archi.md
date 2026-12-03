# Hyprland Architecture

Mermaid diagrams showing how Hyprland fits together. Source: `/home/yugaaank/Projects/Hyprland` at `HEAD`. Independent compositor, ~150k LOC C++, CMake, Aquamarine backend.

---

## 1. Module Dependency Graph

```mermaid
graph TD
    %% Entry
    main["src/main.cpp"]
    main --> Compositor["src/Compositor.hpp/cpp"]
    
    %% Core managers
    Compositor --> ProtocolMgr["managers/ProtocolManager"]
    Compositor --> SeatMgr["managers/SeatManager"]
    Compositor --> SessionLock["managers/SessionLockManager"]
    Compositor --> XWayland["managers/XWaylandManager"]
    Compositor --> Cursor["managers/XCursorManager"]
    Compositor --> Version["managers/VersionKeeperManager"]
    Compositor --> Welcome["managers/WelcomeManager"]
    Compositor --> Donation["managers/DonationNagManager"]
    Compositor --> ANR["managers/ANRManager"]
    Compositor --> Token["managers/TokenManager"]
    Compositor --> Permissions["managers/permissions"]
    Compositor --> Fullscreen["managers/fullscreen"]
    Compositor --> Input["managers/input"]
    Compositor --> EventLoop["managers/eventLoop"]
    Compositor --> Layout["layout/LayoutManager"]
    
    %% Desktop
    Compositor --> Desktop["desktop/"]
    Desktop --> Window["view/Window"]
    Desktop --> Workspace["workspace/"]
    Desktop --> Layer["state/LayerState"]
    Desktop --> View["state/ViewState"]
    Desktop --> Fading["state/FadingOutState"]
    Desktop --> Types["types/"]
    Desktop --> History["history/"]
    Desktop --> Rule["rule/"]
    Desktop --> Reserved["reserved/"]
    
    %% Input
    Compositor --> InputDev["input/"]
    InputDev --> Keyboard["Keyboard.cpp"]
    InputDev --> Pointer["Pointer.cpp"]
    InputDev --> Touch["Touch.cpp"]
    InputDev --> Tablet["Tablet.cpp"]
    InputDev --> Switch["Switch.cpp"]
    InputDev --> IKeyboard.hpp["IKeyboard.hpp"]
    InputDev --> IPointer.hpp["IPointer.hpp"]
    
    %% Render
    Compositor --> Render["render/"]
    Render --> GLRenderer["GLRenderer"]
    Render --> Scene["scene/"]
    Render --> Shaders["shaders/"]
    Render --> Blur["blur/"]
    Render --> Decorations["decorations/"]
    Render --> Transformer["transformer/"]
    Render --> Pass["pass/"]
    Render --> Alpha["AlphaModifier"]
    Render --> Background["BackgroundEffect"]
    Render --> ColorMgmt["ColorManagement"]
    Render --> CommitTiming["CommitTiming"]
    Render --> ContentType["ContentType"]
    
    %% Protocols
    Compositor --> Protocols["protocols/"]
    Protocols --> Core["core/"]
    Protocols --> DataDevice["DataDeviceWlr"]
    Protocols --> DRMLease["DRMLease"]
    Protocols --> ExtDataDevice["ExtDataDevice"]
    Protocols --> ExtWorkspace["ExtWorkspace"]
    Protocols --> ForeignToplevel["ForeignToplevel"]
    Protocols --> FractionalScale["FractionalScale"]
    Protocols --> Gamma["GammaControl"]
    Protocols --> GlobalShortcuts["GlobalShortcuts"]
    Protocols --> IdleInhibit["IdleInhibit"]
    Protocols --> PointerConstraints["PointerConstraints"]
    Protocols --> RelativePointer["RelativePointer"]
    Protocols --> Screencopy["Screencopy"]
    Protocols --> Security["SecurityContext"]
    Protocols --> SinglePixelBuffer["SinglePixelBuffer"]
    Protocols --> Touch["Touch"]
    Protocols --> VirtualKeyboard["VirtualKeyboard"]
    Protocols --> Vulkan["Vulkan"]
    Protocols --> WlrCompositor["WlrCompositor"]
    Protocols --> WlrDataControl["WlrDataControl"]
    Protocols --> WlrForeignToplevel["WlrForeignToplevel"]
    Protocols --> WlrLayerShell["WlrLayerShell"]
    Protocols --> WlrOutputMgmt["WlrOutputMgmt"]
    Protocols --> WlrScreencopy["WlrScreencopy"]
    Protocols --> XDGActivation["XDGActivation"]
    Protocols --> XDGDecoration["XDGDecoration"]
    Protocols --> XDGDesktopPortal["XDGDesktopPortal"]
    Protocols --> XDGOutput["XDGOutput"]
    Protocols --> XDGShell["XDGShell"]
    Protocols --> XDGShortcutsInhibit["XDGShortcutsInhibit"]
    
    %% Aquamarine backend
    Compositor --> Aquamarine["aquamarine (external)"]
    Aquamarine --> Backend["Backend"]
    Aquamarine --> Output["Output"]
    Aquamarine --> DRM["DRM/KMS"]
    Aquamarine --> GBM["GBM"]
    Aquamarine --> EGL["EGL"]
    
    %% IPC
    Compositor --> IPC["ipc/"]
    IPC --> hyprctl["hyprctl/"]
    IPC --> hyprctl --> Socket["Unix socket"]
    IPC --> hyprpm["hyprpm/"]
    IPC --> hyprtester["hyprtester/"]
```

---

## 2. Wayland Globals → Handlers

```mermaid
graph LR
    subgraph "Registered via ProtocolManager"
        G["wl_display globals"]
    end
    
    G -->|wl_compositor| C["WlrCompositor"]
    G -->|wl_subcompositor| C
    G -->|wl_shm| SHM["wl_shm"]
    G -->|wp_viewporter| V["Viewporter"]
    G -->|zwlr_layer_shell_v1| L["WlrLayerShell"]
    G -->|zxdg_decoration_manager_v1| D["XDGDecoration"]
    G -->|wl_seat| S["SeatManager"]
    G -->|wl_data_device_manager| DD["DataDeviceWlr"]
    G -->|zwp_primary_selection_device_manager_v1| PD["PrimarySelection"]
    G -->|ext_data_control_manager_v1| EDC["WlrDataControl"]
    G -->|xdg_activation_v1| XA["XDGActivation"]
    G -->|ext_session_lock_v1| SL["SessionLockManager"]
    G -->|xdg_wm_base| XS["XDGShell"]
    G -->|wl_output / zxdg_output_v1| O["Output"]
    G -->|zwp_linux_dmabuf_v1| DMA["DMAbuf"]
    G -->|wp_fractional_scale_v1| FS["FractionalScale"]
    G -->|wp_cursor_shape_v1| CS["CursorShape"]
    G -->|wp_presentation| P["Presentation"]
    G -->|zwp_pointer_constraints_v1| PC["PointerConstraints"]
    G -->|zwp_relative_pointer_v1| RP["RelativePointer"]
    G -->|wlr_screencopy| SC["Screencopy"]
    G -->|ext_image_copy_capture| ICC["ImageCopyCapture"]
    G -->|ext_workspace| EW["ExtWorkspace"]
    G -->|hyprland_toplevel_export| HTE["ToplevelExport"]
    G -->|hyprland_global_shortcuts| HGS["GlobalShortcuts"]
```

---

## 3. Frame Loop (EventLoopManager + OutputCommitCoordinator)

```mermaid
flowchart TD
    A["wl_event_loop dispatch"] --> B["EventLoopManager::tick"]
    B --> C{"MonitorFrameScheduler\nnext frame time?"}
    C -- Not yet --> D["calloop wait until deadline"]
    C -- Yes --> E["OutputCommitCoordinator\ncommitOutput"]
    E --> F["for each output:\n  acquire next buffer\n  damage tracking\n  render scene"]
    F --> G["MonitorScene::render\n  GLRenderer::render"]
    G --> H{"frame_callback\nsent?"}
    H -- Yes --> I["wl_callback done"]
    H -- No --> J["reschedule"]
    I --> K["Aquamarine page flip\ncommit DRM atomic"]
    J --> K
    K --> L["vblank / frame event"]
    L --> M["frame callback handler\n→ schedule next"]
    M --> A
    
    subgraph "Damage tracking"
        F --> Dmg["SurfaceDamage::accumulate"]
        Dmg --> Dmg2["damage rects → buffer damage"]
    end
    
    subgraph "Animations"
        B --> Anim["AnimationManager::tick"]
        Anim --> Anim2["progress → redraw_needed"]
    end
```

---

## 4. Window Lifecycle (desktop/view/Window)

```mermaid
stateDiagram-v2
    [*] --> Pending: XDG toplevel created
    Pending --> Mapped: first commit with buffer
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
    Closing --> FadingOut: FadingOutState
    FadingOut --> [*]: animation done
```

---

## 5. Window State Model

```mermaid
classDiagram
    class CWindow {
        +m_workspace: PHLWORKSPACE
        +m_monitor: PHLMONITOR
        +m_realSize: Vector2D
        +m_realPos: Vector2D
        +m_size: Vector2D
        +m_position: Vector2D
        +m_isMapped: bool
        +m_isFloating: bool
        +m_isFullscreen: bool
        +m_isMaximized: bool
        +m_isMinimized: bool
        +m_fadingOut: FadingOutState
        +m_windowData: WindowData
        +m_xdgToplevel: SP<CWLSurfaceResource>
        +m_popupHead: PopupHead
        +m_decoration: SP<CHyprWindowDecoration>
        +m_rule: WindowRule
        +m_workspaceRule: WorkspaceRule
        +updateToplevel()
        +applyRules()
        +setFullscreen()
        +setMaximized()
        +setMinimized()
        +setFloating()
        +close()
        +updateWorkspace()
        +moveToWorkspace()
        +ensureBlur()
        +calculateWindowRect()
    }
    
    class CHLWorkspace {
        +m_windows: vector<PHLWINDOW>
        +m_monitor: PHLMONITOR
        +m_layout: LayoutManager
        +m_id: WORKSPACEID
        +m_name: string
        +m_hasFullscreen: bool
        +m_activeWindow: PHLWINDOW
        +addWindow()
        +removeWindow()
        +recalculateWindowPositions()
    }
    
    class CMonitor {
        +m_id: MONITORID
        +m_name: string
        +m_output: Aquamarine::Output
        +m_vecPosition: Vector2D
        +m_vecScale: float
        +m_transform: Transform
        +m_activeWorkspace: PHLWORKSPACE
        +m_specialWorkspace: PHLWORKSPACE
        +m_frameScheduler: MonitorFrameScheduler
        +m_scene: MonitorScene
        +m_zoomController: MonitorZoomController
        +m_damageRing: DamageRing
    }
    
    class CCompositor {
        +m_windows: vector<PHLWINDOW>
        +m_workspaces: vector<PHLWORKSPACE>
        +m_monitors: vector<PHLMONITOR>
        +m_activeMonitor: PHLMONITOR
        +m_lastWindow: PHLWINDOW
        +m_aqBackend: SP<Aquamarine::Backend>
        +m_monitors: OutputManager
    }
    
    CWindow --> CHLWorkspace
    CWindow --> CMonitor
    CCompositor --> CWindow
    CCompositor --> CHLWorkspace
    CCompositor --> CMonitor
    CHLWorkspace --> CMonitor
```

---

## 6. Focus Flow

```mermaid
sequenceDiagram
    participant User
    participant Seat as SeatManager
    participant Proto as Protocol handlers
    participant Comp as Compositor
    participant WS as Workspace
    
    User->>Seat: pointer move / key press
    Seat->>Seat: updateCapabilities / setKeyboard
    Seat->>Proto: layer surface focus?
    alt Exclusive layer
        Proto->>Proto: layer gets keyboard
    else OnDemand layer + click
        Proto->>Proto: layer gets keyboard
    else
        Proto->>Comp: focusWindow(window)
        Comp->>WS: workspace focus = window
        Comp->>Comp: m_lastWindow = window
        Comp->>Comp: xdg_activation request?
        Comp->>Proto: send xdg_toplevel.configure activated
        Comp->>Proto: set_data_device_focus
    end
```

---

## 7. Session Lock (SessionLockManager)

```mermaid
stateDiagram-v2
    [*] --> Unlocked
    Unlocked --> LockRequested: client calls Lock()
    LockRequested --> Locked: lock surface created
    Locked --> LockConfirmed: lock client confirms
    LockConfirmed --> Unlocked: unlock() / client dies
    
    note right of Locked
      Input gated to lock surfaces
      lock surfaces render above all
      normal windows hidden
    end note
    
    note right of LockConfirmed
      lock client told session is locked
      only then it draws its UI
    end note
```

---

## 8. Animations (animation/ + LayoutManager)

```mermaid
graph LR
    subgraph "AnimationManager"
        Clock["AnimationTick\nprogress 0→1"]
    end
    
    Clock --> Workspace["Workspace animation\nslide / fade / crossfade"]
    Clock --> Window["Window animation\nopen / close / minimize / maximize"]
    Clock --> Special["Special workspace\nslide from edge"]
    Clock --> Border["Border color interpolation"]
    Clock --> Blur["Blur size animation"]
    Clock --> Decoration["Decoration animation"]
    
    subgraph "LayoutManager"
        Workspace --> Layout["recalculateWindowPositions"]
        Window --> Layout
        Layout --> Output["OutputCommitCoordinator\nredraw_needed = true"]
    end
```

---

## 9. Config System

```mermaid
graph TD
    File["~/.config/hypr/hyprland.conf"] --> Parse["ConfigManager::parseConfig"]
    Parse --> Vars["OptionMap<string, string>"]
    Parse --> Binds["binds: key → dispatcher"]
    Parse --> BindsMouse["bindm: mouse → dispatcher"]
    Parse --> BindsMod["binde: modmask → dispatcher"]
    Parse --> WindowRules["windowrule: match → action"]
    Parse --> WindowRulesV2["windowrulev2: match → property"]
    Parse --> LayerRules["layerrule: namespace → property"]
    Parse --> MonitorRules["monitor: name → config"]
    Parse --> EnvVars["env: VAR=value"]
    Parse --> Exec["exec = command"]
    Parse --> ExecOnce["exec-once = command"]
    Parse --> Submap["submap: name → binds"]
    
    Vars --> Runtime["ConfigManager::getOption"]
    Binds --> Dispatcher["KeybindManager::handleKey"]
    Dispatcher --> Actions["Hyprland.dispatch(action, arg)"]
    
    subgraph "Reload"
        Reload["config.reload"] --> Parse
        Reload --> Signals["emit ConfigReloaded"]
    end
```

---

## 10. IPC: hyprctl + Socket

```mermaid
graph LR
    subgraph "hyprctl (src/hyprctl/)"
        CLI["CLI parser"]
        CLI --> Dispatcher["IPC::dispatch"]
        Dispatcher --> Socket["Unix socket\n$XDG_RUNTIME_DIR/hypr/$HYPRLAND_INSTANCE_SIGNATURE/.socket.sock"]
    end
    
    subgraph "Compositor (src/ipc/)"
        Socket --> Listener["IPC::Listener"]
        Listener --> Commands["Commands.cpp"]
        Commands --> Dispatch["Hyprland.dispatch"]
        Dispatch --> State["read / write State"]
        State --> Reply["JSON reply"]
        Reply --> Socket
    end
    
    subgraph "Event Stream (socket2.sock)"
        ES["IPC::EventManager"]
        ES --> Events["windowopen, windowclose, windowmove,\nworkspace, monitor, activewindow,\nlayoutchange, urgents, submap,\nconfigreloaded, etc."]
        Events --> Subscribers["0600, subscribe-on-connect"]
    end
    
    subgraph "hyprpm (plugin manager)"
        PM["hyprpm/"]
        PM --> Load["load/unload .so"]
        Load --> Plugin["CPluginManager"]
    end
```

---

## 11. Input Hit-Test Order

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
    BL -->|miss| NoHit["nothing → root window"]
```

---

## 12. Render Pipeline (render/ + scene/)

```mermaid
flowchart LR
    subgraph "MonitorScene"
        Scene["Scene::build"]
        Scene --> Elements["SceneElements"]
        Elements --> Windows["Window elements"]
        Elements --> Layers["Layer elements"]
        Elements --> Popups["Popup elements"]
        Elements --> Decorations["Decoration elements"]
        Elements --> Cursor["Cursor element"]
        Elements --> Overlays["Overlay elements"]
        Elements --> Background["Background"]
    end
    
    subgraph "GLRenderer::render"
        Render["render pass"]
        Render --> Pass["RenderPass"]
        Pass --> Opaque["Opaque pass"]
        Pass --> Translucent["Translucent pass"]
        Pass --> Blur["Blur pass"]
        Pass --> Shadows["Shadow pass"]
        Pass --> Decorations["Decoration pass"]
        Pass --> Cursor["Cursor pass"]
    end
    
    subgraph "Shaders"
        Shader["Shader.cpp"]
        Shader --> Rounded["rounded_surface.frag"]
        Shader --> BlurShader["blur.frag"]
        Shader --> DecoShader["decoration.frag"]
        Shader --> ColorMgmt["ColorManagement"]
    end
    
    Elements --> Render
    Shader --> Render
```

---

## 13. Spawn / Exec Path

```mermaid
flowchart LR
    Config["exec / exec-once / bind → dispatcher"] --> Exec["Hyprland.dispatch exec"]
    Exec --> Shell["sh -c 'command'"]
    Shell --> Env["XDG_CURRENT_DESKTOP=Hyprland\nHYPRLAND_INSTANCE_SIGNATURE\nWAYLAND_DISPLAY"]
    Env --> Spawn["fork + execvp"]
    Spawn --> Child["child process"]
    Child --> Log["stdout/stderr → journald\n(or $XDG_RUNTIME_DIR/hypr/...)"]
    Child --> Reaper["SIGCHLD handler\nwaitpid loop"]
```

---

## 14. Plugin System

```mermaid
graph TD
    subgraph "hyprpm (src/hyprpm/)"
        CLI["CLI: add, remove, enable, disable, update"]
        CLI --> Fetch["git fetch / clone"]
        Fetch --> Build["CMake build .so"]
        Build --> Install["install to $XDG_DATA_HOME/hyprland/plugins"]
    end
    
    subgraph "Compositor"
        PluginMgr["CPluginManager"]
        PluginMgr --> Load["dlopen .so"]
        Load --> Symbol["onPluginLoad / onPluginUnload"]
        Symbol --> Hook["HyprSignalListener hooks"]
        Hook --> Events["any compositor signal"]
    end
    
    Install --> Load
```

---

## 15. Build / CI Pipeline

```mermaid
graph TD
    Source["src/ + protocols/ + subprojects/"] --> CMake["CMakeLists.txt"]
    CMake --> Build["make -j$(nproc)"]
    Build --> Test["hyprtester integration tests"]
    Build --> Lint["clang-format / clang-tidy"]
    Test --> CI["GitHub Actions"]
    Lint --> CI
    CI -->|green| Release["Release / Nix flake"]
```

---

## Verify Commands

```bash
# module count
find src -name "*.cpp" | wc -l                    # expect ~400

# globals registered
grep -r "wl_global_create" src/protocols | wc -l  # expect 30+

# configs
grep -c "bind\|exec\|windowrule\|monitor\|layerrule" ~/.config/hypr/hyprland.conf

# build
cmake -B build && make -j$(nproc) -C build

# tests
./build/hyprtester --help
```

---

All diagrams reflect current Hyprland at `HEAD` in `/home/yugaaank/Projects/Hyprland`. Update when the code changes.