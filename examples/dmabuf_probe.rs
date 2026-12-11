//! Throwaway nested probe for BUG-2026-12-11-VIDEO-LAG.
//!
//! Advertises the same dmabuf feedback eswm advertises (Intel main device +
//! optional NVIDIA linear preference tranche), accepts a real client
//! (Helium) on a private Wayland socket, and logs every dmabuf the client
//! creates plus which GPU can actually import it. No DRM, no seat, no render.
//!
//! Run:
//!   cargo run --example dmabuf_probe -- --nvidia-tranche
//!   WAYLAND_DISPLAY=<printed socket> helium-browser --ozone-platform=wayland ...
//!
//! The point is to reproduce Helium's allocation choice against eswm's
//! feedback while Hyprland is still the session compositor.

use std::{
    os::fd::OwnedFd,
    sync::Arc,
    time::{Duration, Instant},
};

use smithay::{
    backend::{
        allocator::{
            dmabuf::Dmabuf, format::FormatSet, gbm::GbmDevice, Format, Fourcc, Modifier,
        },
        drm::{DrmDeviceFd, DrmNode},
        egl::context::ContextPriority,
        renderer::{
            gles::GlesRenderer,
            multigpu::{gbm::GbmGlesBackend, ApiDevice, GpuManager},
            ImportDma,
        },
    },
    delegate_compositor, delegate_dmabuf, delegate_output, delegate_seat, delegate_shm,
    delegate_xdg_shell,
    input::{Seat, SeatHandler, SeatState},
    output::{Mode, Output, PhysicalProperties, Subpixel},
    reexports::{
        calloop::{
            generic::Generic, timer::{Timer, TimeoutAction}, EventLoop, Interest,
            Mode as CalloopMode, PostAction,
        },
        wayland_protocols::wp::linux_dmabuf::zv1::server::zwp_linux_dmabuf_feedback_v1::TrancheFlags,
        wayland_server::{
            backend::{ClientData, ClientId, DisconnectReason},
            protocol::{wl_buffer, wl_surface::WlSurface},
            Display, DisplayHandle, Resource,
        },
    },
    utils::{DeviceFd, Size},
    wayland::{
        buffer::BufferHandler,
        compositor::{self, CompositorClientState, CompositorHandler, CompositorState},
        dmabuf::{DmabufFeedbackBuilder, DmabufGlobal, DmabufHandler, DmabufState, ImportNotifier},
        output::{OutputHandler, OutputManagerState},
        shell::xdg::{PopupSurface, PositionerState, ToplevelSurface, XdgShellHandler, XdgShellState},
        shm::{ShmHandler, ShmState},
        socket::ListeningSocketSource,
    },
};

type Gpus = GpuManager<GbmGlesBackend<GlesRenderer, DrmDeviceFd>>;

struct Probe {
    compositor_state: CompositorState,
    xdg_shell_state: XdgShellState,
    shm_state: ShmState,
    _output_manager_state: OutputManagerState,
    seat_state: SeatState<Self>,
    dmabuf_state: DmabufState,
    gpus: Gpus,
    sources: Vec<(DrmNode, FormatSet)>,
    intel: DrmNode,
    nvidia: DrmNode,
    start: Instant,
    imported: u64,
}

#[derive(Default)]
struct ClientState {
    compositor_state: CompositorClientState,
}

impl ClientData for ClientState {
    fn initialized(&self, _id: ClientId) {}
    fn disconnected(&self, _id: ClientId, _reason: DisconnectReason) {}
}

impl BufferHandler for Probe {
    fn buffer_destroyed(&mut self, _buffer: &wl_buffer::WlBuffer) {}
}

impl CompositorHandler for Probe {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor_state
    }
    fn client_compositor_state<'a>(&self, client: &'a wayland_server::Client) -> &'a CompositorClientState {
        &client.get_data::<ClientState>().unwrap().compositor_state
    }
    fn commit(&mut self, surface: &WlSurface) {
        let has_buffer = compositor::with_states(surface, |data| {
            data.cached_state
                .get::<compositor::SurfaceAttributes>()
                .current()
                .buffer
                .is_some()
        });
        println!("COMMIT surface={:?} buffer={has_buffer}", surface.id());
        smithay::backend::renderer::utils::on_commit_buffer_handler::<Self>(surface);
        send_frames(surface, self.start.elapsed().as_millis() as u32);
    }
}

impl XdgShellHandler for Probe {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg_shell_state
    }
    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        println!("TOPLEVEL {:?}", surface.wl_surface().id());
        surface.with_pending_state(|state| {
            state.size = Some(Size::from((1280, 800)));
        });
        surface.send_configure();
    }
    fn new_popup(&mut self, _surface: PopupSurface, _positioner: PositionerState) {}
    fn grab(&mut self, _surface: PopupSurface, _seat: wayland_server::protocol::wl_seat::WlSeat, _serial: smithay::utils::Serial) {}
    fn reposition_request(&mut self, _surface: PopupSurface, _positioner: PositionerState, _token: u32) {}
}

impl ShmHandler for Probe {
    fn shm_state(&self) -> &ShmState {
        &self.shm_state
    }
}

impl SeatHandler for Probe {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;
    fn seat_state(&mut self) -> &mut SeatState<Self> {
        &mut self.seat_state
    }
    fn focus_changed(&mut self, _seat: &Seat<Self>, _focused: Option<&WlSurface>) {}
    fn cursor_image(&mut self, _seat: &Seat<Self>, _image: smithay::input::pointer::CursorImageStatus) {}
}

fn source_node(format: &Format, sources: &[(DrmNode, FormatSet)]) -> Option<DrmNode> {
    sources
        .iter()
        .find(|(_, formats)| formats.contains(format))
        .map(|(node, _)| *node)
}

impl DmabufHandler for Probe {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        &mut self.dmabuf_state
    }

    fn dmabuf_imported(&mut self, _global: &DmabufGlobal, dmabuf: Dmabuf, notifier: ImportNotifier) {
        use smithay::backend::allocator::Buffer as _;
        self.imported += 1;
        let format = dmabuf.format();
        let size = dmabuf.size();
        let mut candidates: Vec<DrmNode> = Vec::new();
        if let Some(node) = source_node(&format, &self.sources) {
            candidates.push(node);
        }
        for node in [self.intel, self.nvidia] {
            if !candidates.contains(&node) {
                candidates.push(node);
            }
        }
        let mut found = None;
        let mut trials = Vec::new();
        for node in &candidates {
            let devices = self.gpus.devices_mut().expect("devices");
            let Some(dev) = devices.into_iter().find(|d| d.node() == node) else {
                trials.push((*node, "NO_DEVICE".to_string()));
                continue;
            };
            let res = dev.renderer_mut().import_dmabuf(&dmabuf, None);
            trials.push((*node, format!("{:?}", res.as_ref().err())));
            if res.is_ok() {
                found = Some(*node);
                break;
            }
        }
        let hint = found.or_else(|| source_node(&format, &self.sources));
        if let Some(node) = hint {
            dmabuf.set_node(node);
        }
        let multi = self
            .gpus
            .single_renderer(&self.intel)
            .map(|mut r| r.import_dmabuf(&dmabuf, None))
            .map(|r| format!("{:?}", r.err()))
            .unwrap_or_else(|e| format!("{e:?}"));
        println!(
            "DMABUF #{num} fmt={code:?}/{modifier:#x} size={w}x{h} planes={planes} src={src:?} trials={trials:?} hint={hint:?} multi_intel={multi}",
            num = self.imported,
            code = format.code,
            modifier = u64::from(format.modifier),
            w = size.w,
            h = size.h,
            planes = dmabuf.num_planes(),
            src = source_node(&format, &self.sources),
        );
        let _ = notifier.successful::<Self>();
    }
}

fn send_frames(surface: &WlSurface, time: u32) {
    compositor::with_surface_tree_downward(
        surface,
        (),
        |_, _, _| compositor::TraversalAction::DoChildren(()),
        |_, states, _| {
            for callback in states
                .cached_state
                .get::<compositor::SurfaceAttributes>()
                .current()
                .frame_callbacks
                .drain(..)
            {
                callback.done(time);
            }
        },
        |_, _, _| true,
    );
}

fn make_gpus() -> (Gpus, DrmNode, DrmNode) {
    let intel = DrmNode::from_path("/dev/dri/renderD128").expect("intel render node");
    let nvidia = DrmNode::from_path("/dev/dri/renderD129").expect("nvidia render node");
    let card0 = DrmNode::from_path("/dev/dri/card0").expect("card0");
    let card1 = DrmNode::from_path("/dev/dri/card1").expect("card1");
    let mut gpus = GpuManager::new(
        GbmGlesBackend::<GlesRenderer, DrmDeviceFd>::with_context_priority(ContextPriority::High),
    )
    .expect("GpuManager");
    for (node, path) in [
        (card0, "/dev/dri/card0"),
        (card1, "/dev/dri/card1"),
        (intel, "/dev/dri/renderD128"),
        (nvidia, "/dev/dri/renderD129"),
    ] {
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .expect("open dri node");
        let gbm = GbmDevice::new(DrmDeviceFd::new(DeviceFd::from(OwnedFd::from(file))))
            .expect("gbm device");
        gpus.as_mut().add_node(node, gbm).expect("add_node");
    }
    (gpus, intel, nvidia)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .init();
    let nvidia_tranche = std::env::args().any(|a| a == "--nvidia-tranche");

    let (mut gpus, intel, nvidia) = make_gpus();
    let intel_formats = gpus.single_renderer(&intel)?.dmabuf_formats();
    let nvidia_formats = gpus.single_renderer(&nvidia)?.dmabuf_formats();
    let nvidia_linear: FormatSet = nvidia_formats
        .iter()
        .filter(|f| f.modifier == Modifier::Linear)
        .copied()
        .collect();
    println!(
        "FORMATS intel={} nvidia={} nvidia_linear={}",
        intel_formats.iter().count(),
        nvidia_formats.iter().count(),
        nvidia_linear.iter().count()
    );
    for name in ["AB24", "NV12", "P010"] {
        let code = match name {
            "AB24" => Fourcc::Abgr8888,
            "NV12" => Fourcc::Nv12,
            _ => Fourcc::P010,
        };
        for (dname, set) in [("intel", &intel_formats), ("nvidia-linear", &nvidia_linear)] {
            let hits = set
                .iter()
                .filter(|f| f.code == code)
                .map(|f| format!("{:#x}", u64::from(f.modifier)))
                .collect::<Vec<_>>();
            println!("  {name} on {dname}: {hits:?}");
        }
    }

    let nvidia_only: Vec<_> = nvidia_linear
        .iter()
        .filter(|f| !intel_formats.contains(f))
        .map(|f| format!("{:?}/{:#x}", f.code, u64::from(f.modifier)))
        .collect();
    println!("NVIDIA_ONLY_LINEAR {}: {nvidia_only:?}", nvidia_only.len());

    let display: Display<Probe> = Display::new()?;
    let dh = display.handle();
    let compositor_state = CompositorState::new::<Probe>(&dh);
    let xdg_shell_state = XdgShellState::new::<Probe>(&dh);
    let shm_state = ShmState::new::<Probe>(&dh, vec![]);
    let output_manager_state = OutputManagerState::new_with_xdg_output::<Probe>(&dh);
    let mut dmabuf_state = DmabufState::new();
    let mut seat_state = SeatState::new();
    let mut seat = seat_state.new_wl_seat(&dh, "probe");
    seat.add_keyboard(Default::default(), 200, 25)?;
    seat.add_pointer();

    let output = Output::new(
        "probe".into(),
        PhysicalProperties {
            size: (340, 220).into(),
            subpixel: Subpixel::Unknown,
            make: "eswm".into(),
            model: "probe".into(),
        },
    );
    let _global = output.create_global::<Probe>(&dh);
    output.change_current_state(
        Some(Mode { size: Size::from((1920, 1200)), refresh: 60_000 }),
        None,
        None,
        Some((0, 0).into()),
    );
    output.set_preferred(Mode { size: Size::from((1920, 1200)), refresh: 60_000 });

    let mut builder = DmabufFeedbackBuilder::new(intel.dev_id(), intel_formats.clone());
    builder = builder.add_preference_tranche(
        intel.dev_id(),
        Some(TrancheFlags::Scanout),
        intel_formats.clone(),
    );
    if nvidia_tranche {
        builder = builder.add_preference_tranche(nvidia.dev_id(), None, nvidia_linear.clone());
    }
    let feedback = builder.build()?;
    dmabuf_state
        .create_global_with_default_feedback::<Probe>(&dh, &feedback);

    let mut sources = vec![(intel, intel_formats)];
    if nvidia_tranche {
        sources.push((nvidia, nvidia_linear));
    }
    let state = Probe {
        compositor_state,
        xdg_shell_state,
        shm_state,
        _output_manager_state: output_manager_state,
        seat_state,
        dmabuf_state,
        gpus,
        sources,
        intel,
        nvidia,
        start: Instant::now(),
        imported: 0,
    };

    let mut event_loop: EventLoop<Data> = EventLoop::try_new()?;
    let mut data = Data { state, display_handle: dh };

    let listening = ListeningSocketSource::new_auto()?;
    println!("PROBE_SOCKET={}", listening.socket_name().to_string_lossy());
    let handle = event_loop.handle();
    handle.insert_source(listening, |stream, _, data: &mut Data| {
        println!("CLIENT connected");
        data.display_handle
            .insert_client(stream, Arc::new(ClientState::default()))
            .expect("insert client");
    })?;
    handle.insert_source(
        Generic::new(display, Interest::READ, CalloopMode::Level),
        |_, display, data: &mut Data| {
            // Safety: the display lives for the whole event loop.
            unsafe {
                display.get_mut().dispatch_clients(&mut data.state)?;
                display.get_mut().flush_clients()?;
            }
            Ok(PostAction::Continue)
        },
    )?;
    let timer = Timer::from_duration(Duration::from_millis(16));
    handle.insert_source(timer, |_, _, data: &mut Data| {
        let time = data.state.start.elapsed().as_millis() as u32;
        let toplevels: Vec<_> = data
            .state
            .xdg_shell_state
            .toplevel_surfaces()
            .iter()
            .map(|t| t.wl_surface().clone())
            .collect();
        for surface in toplevels {
            send_frames(&surface, time);
        }
        TimeoutAction::ToDuration(Duration::from_millis(16))
    })?;

    event_loop.run(None, &mut data, |_| {})?;
    Ok(())
}

struct Data {
    state: Probe,
    display_handle: DisplayHandle,
}

delegate_compositor!(Probe);
delegate_xdg_shell!(Probe);
delegate_shm!(Probe);
delegate_seat!(Probe);
impl OutputHandler for Probe {}
delegate_output!(Probe);
delegate_dmabuf!(Probe);
