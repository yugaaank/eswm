# eswm Architecture

Mermaid diagrams showing how the compositor fits together. All code paths are from `main` @ `c168b0a`.

---

## 1. Module Dependency Graph

```mermaid
graph TD
    %% Entry
    main["src/main.rs: State"]

    %% Core modules
    main --> udev["src/udev.rs: DRM/libinput backend"]
    main --> wm["src/wm.rs: WindowManager"]
    main --> anim["src/anim.rs: Animations"]
    main --> lua["src/lua_state.rs: Lua API"]
    main --> control["src/control.rs: Control socket"]
    main --> ipc["src/ipc.rs: Event stream"]
    main --> session["src/session_env.rs: Session identity"]

    %% udev internal
    udev --> session
    udev --> wm
    udev --> anim
    udev --> shaders["src/shaders: GPU glyphs, rounded surfaces"]
    udev --> rounding["src/rounding.rs"]

    %% wm internal
    wm --> anim
    wm --> lua

    %% control/ipc talk to wm
    control --> wm
    ipc --> wm

    %% Lua config drives wm
    lua --> wm
    lua --> control

    %% Globals registered in main
    main --> globals["Wayland globals"]
    globals --> xdg["xdg-shell"]
    globals --> layer["zwlr_layer_shell_v1"]
    globals --> session_lock["ext_session_lock_v1"]
    globals --> activation["xdg_activation_v1"]
    globals --> data_ctrl["ext_data_control_manager_v1"]
    globals --> primary["zwp_primary_selection_v1"]
    globals --> seat["wl_seat"]
    globals --> output["wl_output + xdg_output"]
    globals --> dmabuf["zwp_linux_dmabuf_v1"]
    globals --> shm["wl_shm"]
    globals --> viewporter["wp_viewporter"]
    globals --> decoration["zxdg_decoration_v1"]
```

---

## 2. Wayland Globals → Handlers

```mermaid
graph LR
    subgraph "Registered in State::new (main.rs)"
        G["Globals"]
    end

    G -->|CompositorState| H["Client surfaces"]
    G -->|ShmState| I["SHM buffers"]
    G -->|ViewporterState| J["wp_viewporter"]
    G -->|WlrLayerShellState| K["Layer surfaces\n(main.rs:1470-1530)"]
    G -->|XdgDecorationState| L["zxdg_decoration_v1"]
    G -->|SeatState| M["Keyboard + pointer\n(main.rs:1270-1350)"]
    G -->|DataDeviceState| N["Clipboard\n(main.rs:1350-1380)"]
    G -->|PrimarySelectionState| O["Primary selection"]
    G -->|DataControlState| P["ext-data-control"]
    G -->|XdgActivationState| Q["xdg_activation_v1"]
    G -->|SessionLockManagerState| R["ext_session_lock_v1\n(main.rs:1200-1230)"]
    G -->|XdgShellState| S["xdg-shell toplevels\n(main.rs:800-970)"]
    G -->|OutputManagerState| T["wl_output + xdg_output\n(main.rs:1600-1700)"]
```

---

## 3. Frame Loop (udev.rs)

```mermaid
flowchart TD
    A["EventLoop dispatch"] --> B{"redraw_needed\nor vblank?"}
    B -- No --> A
    B -- Yes --> C["render_surface per output"]
    C --> D{"animations_live?"}
    D -- Yes --> E["queue_frame + timer\none-refresh wake"]
    D -- No --> F["queue_frame only"]
    E --> G["vblank callback\n→ redraw_needed = true"]
    F --> G
    G --> H["damage tracker\ndecides empty/presented"]
    H --> I{"frame_empty?"}
    I -- Yes, animation_live --> J["arm one-refresh timer"]
    I -- Yes, idle --> K["reschedule via calloop"]
    I -- No --> L["presented"]
    J --> A
    K --> A
    L --> A
```

---

## 4. Window Lifecycle (wm.rs + main.rs)

```mermaid
stateDiagram-v2
    [*] --> PendingCommit: new_toplevel
    PendingCommit --> Registered: first commit with buffer
    Registered --> Mapped: send_pending_configure
    Mapped --> Active: focus + layout
    Active --> Maximized: toggle_maximized
    Active --> Fullscreen: toggle_fullscreen
    Active --> Minimized: toggle_minimize
    Active --> Floating: toggle_window_mode
    Maximized --> Active: toggle_maximized
    Fullscreen --> Active: toggle_fullscreen
    Minimized --> Mapped: toggle_minimize (restore)
    Floating --> Active: toggle_window_mode
    Active --> Closing: close button / send_close
    Closing --> AnimatingClose: close snapshot created
    AnimatingClose --> [*]: 150 ms fade+scale done
```

---

## 5. Window State Model (wm.rs)

```mermaid
classDiagram
    class Window {
        +id: WindowId
        +output: OutputId
        +workspace: WorkspaceId
        +mode: ClientMode
        +mapped: bool
        +minimized: bool
        +focused: bool
        +rect: Rect
        +target_rect: Rect
        +saved_rect: Option<Rect>
        +app_id: String
        +title: String
        +presentation: Presence
    }

    class ClientMode {
        <<value struct>>
        +placement: Tiled | Floating
        +presentation: Normal | Maximized | Fullscreen
    }

    class WindowManager {
        +windows: BTreeMap<WindowId, Window>
        +outputs: BTreeMap<OutputId, OutputState>
        +workspaces: BTreeMap<WorkspaceId, Workspace>
        +focused: Option<WindowId>
        +focus_history: Vec<WindowId>
        +focus_from_mru_preferring(exclude, preferred_ws)
        +arrange_output(output)
        +cycle_focus_scoped(scope, delta)
    }

    Window --> ClientMode
    WindowManager --> Window
```

---

## 6. Focus Flow

```mermaid
sequenceDiagram
    participant User
    participant udev as udev.rs:process_shortcut
    participant wm as wm.rs:WindowManager
    participant main as main.rs:State

    User->>udev: Key press (Super+Tab)
    udev->>udev: parse_mods + keysym
    udev->>wm: cycle_focus_scoped(scope, delta)
    wm->>wm: build candidate list
    alt scope = workspace
        wm->>wm: filter focus_history by workspace
    else scope = global
        wm->>wm: filter focus_history all outputs
    end
    wm->>wm: append never-focused windows
    wm->>wm: focus_window(id)
    wm->>main: redraw_needed = true
    main->>main: render_surface → damage tracker
```

---

## 7. Session Lock (main.rs)

```mermaid
stateDiagram-v2
    [*] --> Unlocked
    Unlocked --> LockRequested: lock client calls Lock()
    LockRequested --> Locked: session_locked = true
    Locked --> LockConfirmed: all outputs presented cleared frame
    LockConfirmed --> Unlocked: unlock() called
    Unlocked --> [*]: session ends

    note right of Locked
      Input gated: session_lock_blocks_input()
      Lock surfaces render above all
      Normal windows hidden from render
    end note

    note right of LockConfirmed
      pending_lock.lock() sent to client
      Only then lock surface draws
    end note
```

---

## 8. Animations (anim.rs)

```mermaid
graph LR
    subgraph "Fixed 150 ms linear clock"
        Clock["AnimationClock\n(now - start) / 150ms"]
    end

    Clock --> Fade["PresenceFade\nalpha: 0→1 (open), 1→0 (close)\nscale: 0.9→1.0 / 1.0→0.9"]
    Clock --> Slide["PresenceSlide\nvertical: 0→travel (minimize)\ntravel→0 (restore)\nalpha/scale = 1.0"]
    Clock --> Workspace["WorkspaceSlide\noutgoing: 0→-output_width\nincoming: +output_width→0\nwraparound via signed dir"]

    subgraph "Render path (udev.rs)"
        Fade --> Apply["window.presence\n→ alpha/scale in render"]
        Slide --> Apply
        Workspace --> Apply["output.workspace_motion\n→ x offset in render"]
    end
```

---

## 9. Lua Config API (lua_state.rs)

```mermaid
graph TD
    Config["es.config {...}"] --> Validate["validate against CONFIG_KEYS"]
    Validate --> Atomic["atomic apply: all or nothing"]

    Bind["es.bind(mods+key, action, arg?)"]
    BindCmd["es.bind_cmd(mods+key, shell)"]
    DSP["es.dsp.* setters"]

    Validate --> Bind
    Validate --> BindCmd
    Validate --> DSP

    subgraph "Keys"
        K1["alt_tab_scope: workspace|global"]
        K2["wm_mode: tiling|floating"]
        K3["border_size, outer_gap, inner_gap"]
        K4["titlebar_height, dock_height"]
        K5["border_color_*, titlebar_color_*"]
        K6["corner_radius, min_window_size"]
        K7["output_scale, output_position"]
        K8["touchpad, keymap"]
    end

    Atomic -.-> K1
    Atomic -.-> K2
    Atomic -.-> K3
    Atomic -.-> K4
    Atomic -.-> K5
    Atomic -.-> K6
    Atomic -.-> K7
    Atomic -.-> K8
```

---

## 10. Control + Event Sockets

```mermaid
graph LR
    subgraph "Control socket ($XDG_RUNTIME_DIR/eswm-<disp>.sock)"
        CC["newline-delimited JSON"]
        CC --> Cmd["cmd: string"]
        CC --> Args["args: object"]
        CC --> ID["id: u64"]
    end

    Cmd -->|window.list| WM["WindowManager"]
    Cmd -->|workspace.list| WM
    Cmd -->|window.focus| WM
    Cmd -->|window.close| WM
    Cmd -->|window.move| WM
    Cmd -->|window.resize| WM
    Cmd -->|window.swap| WM
    Cmd -->|window.set_mode| WM
    Cmd -->|workspace.focus| WM
    Cmd -->|exec| Spawn["spawn_on_socket (sh -c)"]
    Cmd -->|config.reload| Lua["lua_state reload"]

    subgraph "Event socket (eswm-<disp>.events.sock, 0600)"
        ES["subscribe-on-connect hello"]
        ES --> Seq["gap-free seq per tick"]
        ES --> Kinds["17 flat event kinds"]
    end

    WM -->|EventBus| ES
    Kinds --> E1["window_open"]
    Kinds --> E2["window_close"]
    Kinds --> E3["window_active"]
    Kinds --> E4["window_title"]
    Kinds --> E5["window_class"]
    Kinds --> E6["window_mode"]
    Kinds --> E7["window_workspace"]
    Kinds --> E8["workspace_active"]
    Kinds --> E9["workspace_created"]
    Kinds --> E10["monitor_added"]
    Kinds --> E11["monitor_removed"]
    Kinds --> E12["monitor_active"]
    Kinds --> E13["monitor_layout"]
    Kinds --> E14["layer_opened"]
    Kinds --> E15["layer_closed"]
    Kinds --> E16["config_reloaded"]
    Kinds --> E17["ready"]
```

---

## 11. Input Hit-Test Order (wm.rs::surface_under)

```mermaid
flowchart TD
    Pos["pointer position"]
    Pos --> OL["overlay layers\n(layer_map.layer_under)"]
    OL -->|hit| LHit["layer surface"]
    OL -->|miss| FS["fullscreen window"]
    FS -->|hit| FHit["fullscreen window"]
    FS -->|miss| TL["top layers"]
    TL -->|hit| THit["layer surface"]
    TL -->|miss| ActiveWS["active workspace windows\nfront→back"]
    ActiveWS -->|hit| WHit["window + popups + subsurfaces"]
    ActiveWS -->|miss| BL["bottom + background layers"]
    BL -->|hit| BHit["layer surface"]
    BL -->|miss| NoHit["nothing"]
```

---

## 12. Close + Focus Handoff (wm.rs)

```mermaid
sequenceDiagram
    participant User
    participant udev
    participant wm as WindowManager
    participant main

    User->>udev: click close button
    udev->>wm: remove_window(id)
    wm->>wm: windows.remove(id)
    wm->>wm: workspace.windows.retain
    alt removed window was focused
        wm->>wm: focused = None
        wm->>wm: clear_focus_on_output(output)
        wm->>wm: focus_from_mru_preferring(id, workspace)
    else
        wm->>wm: no focus change
    end
    wm->>main: redraw_needed = true
    wm->>main: events.queue(WindowClose)
```

---

## 13. Spawn Path (main.rs)

```mermaid
flowchart LR
    Config["es.dsp.exec_cmd / es.bind_cmd"] -->|shell string| Parse["shell_command_argv"]
    Parse --> Argv["['sh', '-c', '<string>']"]
    Argv --> Spawn["spawn_on_socket"]
    Spawn --> Env["XDG_CURRENT_DESKTOP=eswm\nTERMINAL from config"]
    Spawn --> Child["Command::new(sh).args(argv).envs(Env).spawn()"]
    Child --> Log["stdout+stderr → $XDG_STATE_HOME/eswm/spawn.log (0600)"]
    Child --> Reaper["single SIGCHLD source\nwaitpid(-1, WNOHANG) loop"]
```

---

## 14. Build / Specs Pipeline

```mermaid
graph TD
    Source["src/*.rs"] --> Cargo["cargo build / clippy / test"]
    Specs["specs/*.yaml"] --> SpecLint["python3 scripts/spec-lint.py"]
    Cargo --> CI["GitHub Actions: archlinux container"]
    SpecLint --> CI
    CI -->|green| Push["origin/main"]
    Push --> Release["release.ci_verified = true"]
```

---

## Verify Commands

```bash
# module graph
grep -c "State::new::<State>(dh)" src/main.rs          # expect 8

# focus MRU
grep -c "focus_from_mru_preferring" src/wm.rs          # expect >= 2

# config key
grep -n "alt_tab_scope" src/lua_state.rs | head -1

# specs
python3 scripts/spec-lint.py                           # spec-lint: ok

# tests
cargo test 2>&1 | grep "^test result"                  # 410 passed
```

---

All diagrams reflect current `main` at `c168b0a`. Update when the code changes.