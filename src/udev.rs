// Real DRM/libinput backend (M4 Option A), ported from Smithay 0.7's anvil udev.rs.
// Simplified for M4: single seat, no drm lease/syncobj, no tablet/touch/gestures,
// windows render full-window stacked at (0,0) on one output (layout = M5).
use std::{
    collections::{HashMap, HashSet},
    io,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use smithay::desktop::{
    WindowSurfaceType, layer_map_for_output,
    utils::{take_presentation_feedback_surface_tree, under_from_surface_tree},
};
pub use smithay::utils::SERIAL_COUNTER as SCOUNTER;
use smithay::wayland::shell::wlr_layer::Layer as WlrLayer;
use smithay::{
    backend::{
        SwapBuffersError,
        allocator::{
            Fourcc, Modifier,
            dmabuf::Dmabuf,
            format::FormatSet,
            gbm::{GbmAllocator, GbmBufferFlags, GbmDevice},
        },
        drm::{
            CreateDrmNodeError, DrmAccessError, DrmDevice, DrmDeviceFd, DrmError, DrmEvent,
            DrmEventMetadata, DrmEventTime, DrmNode, NodeType,
            compositor::{FrameError, FrameFlags},
            exporter::gbm::GbmFramebufferExporter,
            output::{DrmOutput, DrmOutputManager, DrmOutputRenderElements},
        },
        egl::{self, EGLDevice, EGLDisplay, context::ContextPriority},
        input::{
            self, AbsolutePositionEvent as _, Event as _, InputBackend, InputEvent,
            KeyboardKeyEvent, PointerAxisEvent, PointerButtonEvent, PointerMotionEvent,
        },
        libinput::{LibinputInputBackend, LibinputSessionInterface},
        renderer::{
            Bind, Color32F, ExportMem, Frame as _, ImportAll, ImportDma, ImportEgl, ImportMem,
            Offscreen, Renderer,
            damage::Error as OutputDamageTrackerError,
            element::{
                Element, Id, Kind, RenderElement, UnderlyingStorage,
                memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement},
                render_elements,
                surface::{WaylandSurfaceRenderElement, render_elements_from_surface_tree},
                texture::{TextureBuffer, TextureRenderElement},
            },
            gles::{GlesFrame, GlesRenderer, GlesTexture},
            multigpu::{GpuManager, MultiRenderer, gbm::GbmGlesBackend},
            utils::{CommitCounter, DamageSet, OpaqueRegions, draw_render_elements},
        },
        session::{Event as SessionEvent, Session, libseat::LibSeatSession},
        udev::{UdevBackend, UdevEvent, all_gpus, primary_gpu},
    },
    delegate_dmabuf,
    input::{
        keyboard::{FilterResult, KeysymHandle, ModifiersState},
        pointer::{AxisFrame, ButtonEvent, MotionEvent},
    },
    output::{Mode as WlMode, Output, PhysicalProperties},
    reexports::{
        calloop::{
            EventLoop, Interest, Mode, PostAction, RegistrationToken,
            generic::Generic,
            timer::{TimeoutAction, Timer},
        },
        drm::control::{Device, ModeTypeFlags, connector, crtc},
        input::{Device as LibinputDevice, DeviceCapability, Libinput},
        rustix::fs::OFlags,
        wayland_protocols::wp::presentation_time::server::wp_presentation_feedback,
        wayland_server::{
            Display, DisplayHandle, Resource,
            backend::{GlobalId, ObjectId},
            protocol::wl_surface::{self, WlSurface},
        },
    },
    utils::{DeviceFd, Logical, Physical, Point, Rectangle, Scale, Size, Time, Transform},
    wayland::{
        dmabuf::{DmabufFeedbackBuilder, DmabufGlobal, DmabufHandler, DmabufState, ImportNotifier},
        presentation::Refresh,
        socket::ListeningSocketSource,
    },
};
use tracing::{debug, error, info, trace, warn};
use wayland_protocols::wp::linux_dmabuf::zv1::server::zwp_linux_dmabuf_feedback_v1::TrancheFlags;

/// Texture-cache reclamation is maintenance, not a per-vblank requirement.
const GPU_TEXTURE_CLEANUP_INTERVAL: Duration = Duration::from_millis(100);
// e29s01: libinput gesture events expose fingers/delta/scale/cancelled
// through these backend traits; the concrete smithay input structs
// (same names, different module) are what PointerHandle takes.
use smithay::backend::input::{
    GestureBeginEvent as _, GestureEndEvent as _, GesturePinchUpdateEvent as _,
    GestureSwipeUpdateEvent as _,
};
use smithay::input::pointer::{
    GestureHoldBeginEvent, GestureHoldEndEvent, GesturePinchBeginEvent, GesturePinchEndEvent,
    GesturePinchUpdateEvent, GestureSwipeBeginEvent, GestureSwipeEndEvent, GestureSwipeUpdateEvent,
};
// e21s03: generic event devices expose name() through this trait
// (the libinput backend's inherent name() wins where both apply).
use smithay::backend::input::Device as _;

use smithay_drm_extras::drm_scanner::{DrmScanEvent, DrmScanner};

use crate::wm::border_frame;
use crate::{
    State,
    clip::ClippedSurfaceElement,
    lua_state,
    rounded_surface::{AsGlRenderer, RoundedElement},
    send_frames_surface_tree, wm,
};

type UdevRenderer<'a> = MultiRenderer<
    'a,
    'a,
    GbmGlesBackend<GlesRenderer, DrmDeviceFd>,
    GbmGlesBackend<GlesRenderer, DrmDeviceFd>,
>;

/// A below-band layer surface kept for backdrop snapshots (e18s02):
/// its wl_surface, output location and size in logical px.
type BelowLayerSurface = (
    WlSurface,
    Point<i32, Logical>,
    Size<i32, Logical>,
    CommitCounter,
);

render_elements! {
    pub EswmRenderElements<R> where
        R: Renderer + ImportAll + ImportMem + AsGlRenderer;
    Cursor = MemoryRenderBufferRenderElement<R>,
    Surface = WaylandSurfaceRenderElement<R>,
    ClippedSurface = ClippedSurfaceElement<R>,
    RoundedSurface = RoundedElement<ClippedSurfaceElement<R>>,
    Snapshot = SnapshotElement,
    Pixel = crate::pixel::PixelElement,
    TitlebarClone = crate::titlebar_clone::TitlebarCloneElement,
    Backdrop = crate::backdrop::BlurElement,
}

impl<'a> AsGlRenderer for UdevRenderer<'a> {
    fn gl_renderer(&mut self) -> &mut GlesRenderer {
        <Self as AsMut<GlesRenderer>>::as_mut(self)
    }

    fn gl_frame<'fr, 'f, 'b>(frame: &'fr mut Self::Frame<'f, 'b>) -> &'fr mut GlesFrame<'f, 'b>
    where
        'f: 'fr,
        'b: 'fr,
    {
        <Self::Frame<'f, 'b> as AsMut<GlesFrame<'f, 'b>>>::as_mut(frame)
    }

    fn render_pixel_shader(
        frame: &mut Self::Frame<'_, '_>,
        program: &smithay::backend::renderer::gles::GlesPixelProgram,
        src: Rectangle<f64, smithay::utils::Buffer>,
        dst: Rectangle<i32, Physical>,
        size: Size<i32, smithay::utils::Buffer>,
        damage: &[Rectangle<i32, Physical>],
        alpha: f32,
        uniforms: &[smithay::backend::renderer::gles::Uniform<'_>],
    ) -> Result<(), Self::Error> {
        Self::gl_frame(frame)
            .render_pixel_shader_to(program, src, dst, size, Some(damage), alpha, uniforms)
            .map_err(smithay::backend::renderer::multigpu::Error::Render)
    }
}

// Widely supported gbm formats; 8-bit only unless 10-bit is explicitly wanted.
const SUPPORTED_FORMATS: &[Fourcc] = &[
    Fourcc::Abgr2101010,
    Fourcc::Argb2101010,
    Fourcc::Abgr8888,
    Fourcc::Argb8888,
];
const SUPPORTED_FORMATS_8BIT_ONLY: &[Fourcc] = &[Fourcc::Abgr8888, Fourcc::Argb8888];

pub type OutputPresentationFeedback = smithay::desktop::utils::OutputPresentationFeedback;

#[derive(Debug, PartialEq)]
struct UdevOutputId {
    device_id: DrmNode,
    crtc: crtc::Handle,
}

#[derive(Clone, Copy)]
enum DragMode {
    Move,
    Resize,
    /// e10s02t7: dragging an internal tiling boundary changes split weights,
    /// not a window rect.
    TilingSplit,
    /// Commit tree placement only on release, so Escape needs no rollback.
    TiledMove,
}

#[derive(Clone, Copy)]
struct DragState {
    window: wm::WindowId,
    mode: DragMode,
    start: Point<f64, Logical>,
    orig_rect: wm::Rect,
    button: u32,
    /// Grabbed frame edge. Ignored for Move; Super+RMB stays SouthEast.
    edge: wm::ResizeEdge,
    /// Boundary being dragged. Only Some for `DragMode::TilingSplit`.
    split: Option<wm::TilingSplitEdge>,
    /// True once DRAG_THRESHOLD of travel is crossed; stays true after.
    armed: bool,
    /// Escape pressed: keep the record until button release so the release is
    /// still swallowed, but never touch geometry again (e10s01t6).
    cancelled: bool,
}

pub struct UdevData {
    pub session: LibSeatSession,
    pub primary_gpu: DrmNode,
    pub dmabuf_primary_gpu: DrmNode, // first GPU with hw accel; clients allocate here
    hybrid_gpu: bool,
    primary_device_id: Option<u64>,
    pub gpus: GpuManager<GbmGlesBackend<GlesRenderer, DrmDeviceFd>>,
    pub backends: HashMap<DrmNode, BackendData>,
    pub dmabuf_state: Option<(DmabufState, DmabufGlobal)>,
    cursor_images: HashMap<&'static str, xcursor::parser::Image>,
    /// Cached named cursor. The name is part of the key so switching from an
    /// arrow to a resize icon actually repaints instead of reusing the arrow.
    cursor_buffer: Option<(&'static str, MemoryRenderBuffer, (f64, f64))>,
    consumed_title_button: Option<u32>,
    title_hover: Option<(wm::WindowId, wm::TitlebarButton, Instant)>,
    pub(crate) title_fade_until: Option<Instant>,
    title_press: Option<(wm::WindowId, wm::TitlebarButton)>,
    title_click: Option<(wm::WindowId, Instant, Point<f64, Logical>)>,
    captions: HashMap<wm::WindowId, crate::titlebar::Caption>,
    // e24s02: cached banner texture per error message, rebuilt on change.
    config_banner: Option<(String, MemoryRenderBuffer)>,
    // Last layer namespace holding pointer focus (debug transition log).
    last_layer_hover: Option<String>,
    /// Latest cursor image requested by a client (e08s03t6).
    pub cursor_image: smithay::input::pointer::CursorImageStatus,
    /// e19s01: last client-requested cursor (legacy or cursor-shape),
    /// restored by the hover updater when no compositor affordance applies.
    pub client_cursor_image: smithay::input::pointer::CursorImageStatus,
    pub pointer_location: Point<f64, Logical>,
    /// Modifiers seen on the last key event (used to detect Super for drags)
    last_mods: ModifiersState,
    /// Window currently under the pointer (active workspace, hit-tested)
    pointer_focus: Option<wm::WindowId>,
    /// Window currently holding wl_keyboard focus
    keyboard_focus: Option<wm::WindowId>,
    /// e29s01: in-flight touchpad swipe/pinch tracked for gesture
    /// binds (e29s02); dropped with drags when the session locks.
    gesture: Option<crate::gesture::Run>,
    /// In-flight move/resize gesture started with Super+button
    drag: Option<DragState>,
    start: Instant,
    pub quit: AtomicBool,
    pub paused: bool,
    /// Rolling render stats, logged at INFO every ~5s so release runs can be
    /// measured without debug logging inflating the frame time.
    pub stats: RenderStats,
    /// BUG-2026-12-11-VIDEO-LAG-LOOP-CHURN: a flip wake timer is armed.
    flip_wake_armed: bool,
    /// When the most recent client commit arrived. Used to measure the wait the
    /// user feels between "key pressed" and "pixels on screen". Taken (not
    /// copied) when a present serves it, so an already-painted commit cannot
    /// keep aging and fake a hitch on every later present. (A commit that is
    /// never taken is the freeze: it waited for input to force a flip.)
    pub last_commit_at: Option<Instant>,
    /// Same, for the last input event. A cursor that does not move is the
    /// failure the user notices before anything else.
    pub last_input_at: Option<Instant>,
    /// Key codes whose press was intercepted by a shortcut; matching releases are intercepted too.
    intercepted_keys: HashSet<u32>,
    /// Shared cleanup cadence for all outputs; the texture janitor gets coffee
    /// breaks instead of showing up on every single vblank.
    last_texture_cleanup: Option<Instant>,
    /// Compositor-owned offscreen textures of live windows so close-snapshot
    /// fade-outs still paint after the client destroys its wl_surface/buffer.
    cached_window_textures: std::cell::RefCell<HashMap<wm::WindowId, CachedWindowTexture>>,
    /// e18s02: shared backdrop snapshot cache (one downscaled texture
    /// per output, refreshed only when `backdrop_key` changes).
    backdrop_texture: Option<GlesTexture>,
    backdrop_key: crate::backdrop::BackdropKey,
    backdrop_size: Size<i32, Physical>,
    /// e22s02: pre-blurred snapshot (two shared passes at refresh)
    /// plus its scratch texture and the key it was blurred under.
    backdrop_blur_texture: Option<GlesTexture>,
    liquid_levels: Vec<Option<GlesTexture>>,
    liquid_full: Option<GlesTexture>,
    backdrop_filters: (f32, f32),
    backdrop_levels: Vec<Option<GlesTexture>>,
    backdrop_blurred_key: crate::backdrop::BackdropKey,
    /// e22s04 xray: layers-only snapshot + its blur pair/key.
    backdrop_xray_texture: Option<GlesTexture>,
    backdrop_xray_blur_texture: Option<GlesTexture>,
    backdrop_xray_levels: Vec<Option<GlesTexture>>,
    backdrop_xray_size: Size<i32, Physical>,
    backdrop_xray_radius: f32,
    backdrop_xray_key: crate::backdrop::BackdropKey,
    backdrop_xray_blurred_key: crate::backdrop::BackdropKey,
    /// BUG-2026-12-08: last snapshot refresh times (throttle).
    backdrop_last_refresh: Option<Instant>,
    backdrop_xray_last_refresh: Option<Instant>,
    /// BUG-2026-12-10-HELIUM-DMABUF-IMPORT: signature-keyed dmabuf
    /// probe cache + per-surface failure backoff (replaces the
    /// per-buffer lists whose wholesale clear re-armed storms).
    dmabuf_probe: DmabufProbeState,
    /// BUG-2026-12-07: private backdrops for windows overlapping
    /// another window (below-stack excluding self), keyed per window.
    per_window_backdrops: HashMap<wm::WindowId, PerWindowBackdrop>,
    /// Alpha masks for layer glass, keyed by surface object id: the
    /// surface's own rendered alpha (+ distance field), regenerated on
    /// commit (see layer_glass_mask_texture).
    layer_glass_masks: HashMap<ObjectId, LayerGlassMask>,
    /// UAT diagnostic: surfaces whose glass gate was already logged.
    glass_gate_seen: HashSet<ObjectId>,

    /// Every libinput device seen since startup, kept so a config
    /// reload can re-apply input settings (e21s01) instead of waiting
    /// for a replug. Pruned on DeviceRemoved.
    input_devices: Vec<StoredInputDevice>,
}

/// One window's private backdrop cache (BUG-2026-12-07-GLASS-XRAY-LOOK):
/// the below-stack snapshot excluding the window itself, plus its
/// two-pass blur, keyed by the below-stack `BackdropKey`.
#[derive(Default)]
struct PerWindowBackdrop {
    key: crate::backdrop::BackdropKey,
    blurred_key: crate::backdrop::BackdropKey,
    texture: Option<GlesTexture>,
    blur_texture: Option<GlesTexture>,
    levels: Vec<Option<GlesTexture>>,
    size: Size<i32, Physical>,
    radius: f32,
    last_refresh: Option<Instant>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LayerMaskKey {
    commit: CommitCounter,
    size: Size<i32, Physical>,
}

struct LayerGlassMask {
    key: LayerMaskKey,
    bounds: Rectangle<i32, Physical>,
    mask: GlesTexture,
    blur: GlesTexture,
    blur_mid: GlesTexture,
}

fn mask_input_bounds(
    input: Option<Rectangle<i32, Logical>>,
    size: Size<i32, Physical>,
    scale: f64,
) -> Option<Rectangle<i32, Physical>> {
    let bounds = input?.to_physical_precise_up(scale);
    Rectangle::from_size(size).intersection(bounds)
}

/// A connected libinput device plus the facts the generic event path
/// needs later (e21s03): its name for override lookup and whether it
/// is a touchpad (tap-capable) for scroll-factor/flip routing.
struct StoredInputDevice {
    name: String,
    touchpad: bool,
    device: LibinputDevice,
}

struct CachedWindowTexture {
    texture: GlesTexture,
    commit_seq: u64,
    size: Size<i32, smithay::utils::Buffer>,
    captured_at: Instant,
}

// ABGR8888 payload only. Closing windows still pay rent until the fade ends.
const SNAPSHOT_BUDGET: u64 = 128 * 1024 * 1024;

fn snapshot_bytes(size: Size<i32, smithay::utils::Buffer>) -> u64 {
    size.w as u64 * size.h as u64 * 4
}

fn snapshot_total(
    used: u64,
    replaced: u64,
    size: Size<i32, smithay::utils::Buffer>,
) -> Option<u64> {
    if size.w <= 0 || size.h <= 0 {
        return None;
    }
    let total = used.checked_sub(replaced)?.checked_add(snapshot_bytes(size))?;
    (total <= SNAPSHOT_BUDGET).then_some(total)
}

pub struct SnapshotElement {
    physical_size: Option<Size<i32, Physical>>,
    inner: TextureRenderElement<GlesTexture>,
}

impl Element for SnapshotElement {
    fn id(&self) -> &Id {
        self.inner.id()
    }
    fn current_commit(&self) -> CommitCounter {
        self.inner.current_commit()
    }
    fn src(&self) -> Rectangle<f64, smithay::utils::Buffer> {
        self.inner.src()
    }
    fn geometry(&self, scale: Scale<f64>) -> Rectangle<i32, Physical> {
        self.physical_size
            .map(Rectangle::from_size)
            .unwrap_or_else(|| self.inner.geometry(scale))
    }
    fn location(&self, scale: Scale<f64>) -> Point<i32, Physical> {
        self.inner.location(scale)
    }
    fn transform(&self) -> Transform {
        self.inner.transform()
    }
    fn damage_since(
        &self,
        scale: Scale<f64>,
        commit: Option<CommitCounter>,
    ) -> DamageSet<i32, Physical> {
        if let Some(size) = self.physical_size {
            return DamageSet::from_slice(&[Rectangle::from_size(size)]);
        }
        self.inner.damage_since(scale, commit)
    }
    fn opaque_regions(&self, scale: Scale<f64>) -> OpaqueRegions<i32, Physical> {
        self.inner.opaque_regions(scale)
    }
    fn alpha(&self) -> f32 {
        self.inner.alpha()
    }
    fn kind(&self) -> Kind {
        self.inner.kind()
    }
}

impl<R: Renderer + AsGlRenderer> RenderElement<R> for SnapshotElement {
    fn draw(
        &self,
        frame: &mut R::Frame<'_, '_>,
        src: Rectangle<f64, smithay::utils::Buffer>,
        dst: Rectangle<i32, Physical>,
        damage: &[Rectangle<i32, Physical>],
        opaque_regions: &[Rectangle<i32, Physical>],
    ) -> Result<(), R::Error> {
        let _ = <TextureRenderElement<GlesTexture> as RenderElement<GlesRenderer>>::draw(
            &self.inner,
            R::gl_frame(frame),
            src,
            dst,
            damage,
            opaque_regions,
        );
        Ok(())
    }

    fn underlying_storage(&self, _renderer: &mut R) -> Option<UnderlyingStorage<'_>> {
        None
    }
}

#[derive(Default)]
pub struct RenderStats {
    frames: u64,
    ms: f64,
    /// Slowest single frame in the window: the "random lag" moments live here,
    /// not in the average.
    max_ms: f64,
    /// Frames that could not fit inside a 60Hz period.
    slow: u64,
    /// Time inside render_frame (element drawing / dmabuf import).
    prep_ms: f64,
    /// Time inside queue_frame (atomic commit / page-flip submission).
    queue_ms: f64,
    deferred: u64,
    empty: u64,
    /// Client commits seen in the window: demand for frames.
    pub commits: u64,
    /// queue_frame failures that are not EmptyFrame (e.g. swapchain starvation).
    queue_err: u64,
    /// Longest gap between presented frames: a "whole screen hitch" shows up
    /// here even when every individual frame is fast.
    max_gap_ms: f64,
    /// Slowest queue_frame -> vblank round trip.
    flip_max_ms: f64,
    /// Slowest commit -> present latency, the user-visible number.
    lat_max_ms: f64,
    /// Slowest input-event -> present latency (cursor/keypress feel);
    /// recorded even below the hitch warn threshold so sub-100ms
    /// stutter shows up as a number, not a vibe.
    input_max_ms: f64,
    last_present: Option<Instant>,
    since: Option<Instant>,
}

/// A frame-to-frame gap longer than this is visible as a hitch on 60Hz — the
/// screen equivalent of a conversational pause that lasts long enough for
/// everyone to notice.
const HITCH_GAP_MS: f64 = 100.0;

/// A frame slower than this misses the next 60Hz vblank.
const SLOW_FRAME_MS: f64 = 1000.0 / 60.0;

impl RenderStats {
    fn record_frame(&mut self, total_ms: f64, prep_ms: f64, queue_ms: f64) {
        self.frames += 1;
        self.ms += total_ms;
        self.prep_ms += prep_ms;
        self.queue_ms += queue_ms;
        self.max_ms = self.max_ms.max(total_ms);
        if total_ms >= SLOW_FRAME_MS {
            self.slow += 1;
        }
    }

    /// Record a presented frame and return the gap since the previous one, if
    /// any. The gap is what the user perceives, not the frame cost.
    fn record_present(&mut self, now: Instant) -> Option<f64> {
        let gap = self
            .last_present
            .map(|last| now.duration_since(last).as_secs_f64() * 1000.0);
        self.last_present = Some(now);
        if let Some(gap) = gap {
            self.max_gap_ms = self.max_gap_ms.max(gap);
        }
        gap
    }

    fn record_flip(&mut self, ms: f64) {
        self.flip_max_ms = self.flip_max_ms.max(ms);
    }

    fn record_latency(&mut self, ms: f64) {
        self.lat_max_ms = self.lat_max_ms.max(ms);
    }
}

impl DmabufHandler for State {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        &mut self.udev.as_mut().unwrap().dmabuf_state.as_mut().unwrap().0
    }

    fn dmabuf_imported(
        &mut self,
        _global: &DmabufGlobal,
        dmabuf: Dmabuf,
        notifier: ImportNotifier,
    ) {
        use smithay::backend::allocator::Buffer as _;
        let format = dmabuf.format();
        let size = dmabuf.size();
        // Game-hang RCA run 4: handler-entry line (unthrottled, bounded
        // per buffer creation like the trial starts below). Its absence
        // after a fullscreen resize acquits import entirely — the block
        // sits in an earlier dispatch item (destroy/commit) that never
        // let this handler run.
        info!(?format, ?size, "dmabuf import entered");
        // BUG-2026-12-11-VIDEO-LAG-LOOP-CHURN: the allocating GPU is not
        // knowable from a protocol buffer (smithay leaves node=None), and
        // a format table only proves what a device *advertises*, never
        // where this fd came from. Do what cosmic-comp does: try a real
        // import on the scanout render device first, then the other
        // render nodes, and keep the first device that actually accepts
        // the buffer. The per-wl_buffer node hint is the verdict; a
        // format+size cache is not, because it hands one buffer's device
        // to a later buffer of the same shape from a different GPU.
        let udev = self.udev.as_mut().unwrap();
        let primary = render_node_of(udev.dmabuf_primary_gpu);
        // Include every device the GpuManager knows, not just the ones with
        // an output: a dGPU without a connected display is still a valid
        // import fallback for a client that ignored the advertised device.
        let mut device_nodes = Vec::new();
        if let Ok(devices) = udev.gpus.devices_mut() {
            device_nodes.extend(devices.map(|dev| render_node_of(*dev.node())));
        }
        let candidates = dmabuf_import_candidates(
            primary,
            device_nodes
                .into_iter()
                .chain(udev.backends.keys().map(|n| render_node_of(*n))),
        );
        use smithay::backend::renderer::multigpu::ApiDevice as _;
        // Record every trial's verdict at INFO (bounded: once per
        // buffer creation). Smithay calls a failed GL bind "success"
        // (its glEGLImageTargetTexture2DOES result is never checked),
        // so a green trial is not proof the texture works — this log
        // is how we tell a real import from a hollow one.
        // BUG-2026-12-12-HELIUM-TEARING round 3: the trust gate that
        // lived here euthanized Chromium — smithay's failed() on a
        // create_immed buffer post-errors InvalidWlBuffer (client
        // death), and Chromium only ever asks via create_immed. A
        // hollow foreign import can tear; a dead browser just haunts
        // the terminal. Trial verdict is the real import again.
        use smithay::backend::renderer::ImportDma as _;
        let mut trials: Vec<(DrmNode, bool)> = Vec::new();
        let found = resolve_dmabuf_import(candidates.iter().copied(), |node| {
            let ok = (|| {
                let Ok(mut devices) = udev.gpus.devices_mut() else {
                    return false;
                };
                let Some(device) = devices.find(|dev| dev.node() == &node) else {
                    return false;
                };
                // A real import, not a PRIME-handle probe: the GlesRenderer
                // caches the texture, so the draw path reuses this verdict.
                // Game-launch hang RCA: log BEFORE the import — a hang
                // here otherwise vanishes without a forwarding address.
                info!(?node, ?format, ?size, "dmabuf trial start");
                device.renderer_mut().import_dmabuf(&dmabuf, None).is_ok()
            })();
            trials.push((node, ok));
            ok
        });
        if let Some(node) = found {
            dmabuf.set_node(node);
            info!(?format, ?size, ?trials, ?node, "dmabuf trial verdict");
            let _ = notifier.successful::<State>();
        } else {
            warn!(
                ?format,
                ?size,
                ?trials,
                planes = dmabuf.num_planes(),
                "dmabuf unimportable on every GPU; rejecting buffer"
            );
            notifier.failed();
        }
    }
}
delegate_dmabuf!(State);

/// e19s01: xcursor theme name for a smithay cursor icon, falling back
/// to the default arrow for unknown/empty names.
fn cursor_theme_name(icon: smithay::input::pointer::CursorIcon) -> &'static str {
    let name = icon.name();
    if name.is_empty() { "default" } else { name }
}

/// Every shape a client can request via cursor-shape (e19s01), for
/// eager theme loading at startup.
const ALL_CURSOR_ICONS: &[smithay::input::pointer::CursorIcon] = &[
    smithay::input::pointer::CursorIcon::Default,
    smithay::input::pointer::CursorIcon::ContextMenu,
    smithay::input::pointer::CursorIcon::Help,
    smithay::input::pointer::CursorIcon::Pointer,
    smithay::input::pointer::CursorIcon::Progress,
    smithay::input::pointer::CursorIcon::Wait,
    smithay::input::pointer::CursorIcon::Cell,
    smithay::input::pointer::CursorIcon::Crosshair,
    smithay::input::pointer::CursorIcon::Text,
    smithay::input::pointer::CursorIcon::VerticalText,
    smithay::input::pointer::CursorIcon::Alias,
    smithay::input::pointer::CursorIcon::Copy,
    smithay::input::pointer::CursorIcon::Move,
    smithay::input::pointer::CursorIcon::NoDrop,
    smithay::input::pointer::CursorIcon::NotAllowed,
    smithay::input::pointer::CursorIcon::Grab,
    smithay::input::pointer::CursorIcon::Grabbing,
    smithay::input::pointer::CursorIcon::EResize,
    smithay::input::pointer::CursorIcon::NResize,
    smithay::input::pointer::CursorIcon::NeResize,
    smithay::input::pointer::CursorIcon::NwResize,
    smithay::input::pointer::CursorIcon::SResize,
    smithay::input::pointer::CursorIcon::SeResize,
    smithay::input::pointer::CursorIcon::SwResize,
    smithay::input::pointer::CursorIcon::WResize,
    smithay::input::pointer::CursorIcon::EwResize,
    smithay::input::pointer::CursorIcon::NsResize,
    smithay::input::pointer::CursorIcon::NeswResize,
    smithay::input::pointer::CursorIcon::NwseResize,
    smithay::input::pointer::CursorIcon::ColResize,
    smithay::input::pointer::CursorIcon::RowResize,
    smithay::input::pointer::CursorIcon::AllScroll,
    smithay::input::pointer::CursorIcon::ZoomIn,
    smithay::input::pointer::CursorIcon::ZoomOut,
    smithay::input::pointer::CursorIcon::DndAsk,
    smithay::input::pointer::CursorIcon::AllResize,
];

fn load_cursor_images() -> HashMap<&'static str, xcursor::parser::Image> {
    let theme_name = std::env::var("XCURSOR_THEME")
        .ok()
        .unwrap_or_else(|| "default".into());
    let theme = xcursor::CursorTheme::load(&theme_name);
    let mut images = HashMap::new();
    // "default" is the fallback for client-requested icons we do not load.
    for name in ALL_CURSOR_ICONS
        .iter()
        .map(|icon| cursor_theme_name(*icon))
        .chain(RESIZE_CURSOR_NAMES.iter().copied())
    {
        let loaded = theme
            .load_icon(name)
            .and_then(|path| std::fs::read(path).ok())
            .and_then(|data| xcursor::parser::parse_xcursor(&data))
            // Only frame zero gets screen time. Send the extras home.
            .and_then(|frames| frames.into_iter().next());
        if let Some(image) = loaded {
            images.insert(name, image);
        }
    }
    if !images.contains_key("default") {
        warn!("no xcursor theme found, cursor will be invisible");
    }
    images
}

pub fn run_udev() -> Result<(), Box<dyn std::error::Error>> {
    // Announce the session before any client can ask a portal where it lives.
    // The guard restores only our own values on every exit path; a clean quit
    // is the common one, but an early error must not strand a stale display.
    let identity = crate::session_env::SessionIdentity::new(&crate::socket_name());
    let _session_scope = crate::session_env::SessionScope::install(identity.clone());
    let export_scope = crate::session_env::export_to_user_session(&identity);
    if export_scope.is_some() {
        crate::session_env::reconcile_portal_broker(&identity);
    }
    let _export_scope = export_scope;

    let mut event_loop = EventLoop::<'static, State>::try_new()?;
    let handle = event_loop.handle();
    let display: Display<State> = Display::new()?;
    let mut display_handle = display.handle();

    // Grab the seat before any DRM access (libseat/logind).
    let (session, notifier) = match LibSeatSession::new() {
        Ok(ret) => ret,
        Err(err) => return Err(format!("could not initialize a session: {err}").into()),
    };
    let seat_name = session.seat();

    let primary_gpu = if let Ok(var) = std::env::var("TACIT_DRM_DEVICE") {
        DrmNode::from_path(&var).map_err(|e| format!("invalid drm device path {var}: {e:?}"))?
    } else {
        primary_gpu(&seat_name)
            .unwrap()
            .and_then(|x| {
                DrmNode::from_path(&x)
                    .ok()?
                    .node_with_type(NodeType::Render)?
                    .ok()
            })
            .unwrap_or_else(|| {
                all_gpus(&seat_name)
                    .unwrap()
                    .into_iter()
                    .find_map(|x| DrmNode::from_path(&x).ok())
                    .expect("no usable GPU found")
            })
    };
    // Desktop mode keeps secondary GPU drivers asleep until explicitly enabled.
    let hybrid_gpu = std::env::var("ESWM_ENABLE_HYBRID_GPU").is_ok_and(|value| value == "1");
    info!("Using {primary_gpu} as primary gpu; hybrid={hybrid_gpu}");
    let force_mesa_egl = !hybrid_gpu
        && std::env::var_os("__EGL_VENDOR_LIBRARY_FILENAMES").is_none()
        && primary_gpu
            .dev_path()
            .and_then(|path| path.file_name().map(|name| name.to_owned()))
            .and_then(|name| {
                std::fs::read_to_string(Path::new("/sys/class/drm").join(name).join("device/vendor"))
                    .ok()
            })
            .is_some_and(|vendor| vendor.trim() == "0x8086");
    if force_mesa_egl {
        // GLVND otherwise maps every installed vendor while probing EGL.
        unsafe {
            std::env::set_var(
                "__EGL_VENDOR_LIBRARY_FILENAMES",
                "/usr/share/glvnd/egl_vendor.d/50_mesa.json",
            );
        }
    }

    let cursor_images = load_cursor_images();
    let state_u = UdevData {
        session,
        primary_gpu,
        dmabuf_primary_gpu: primary_gpu, // will be updated after hw accel detection
        hybrid_gpu,
        primary_device_id: None,

        gpus: GpuManager::new(GbmGlesBackend::with_context_priority(ContextPriority::High))?,
        backends: HashMap::new(),
        dmabuf_state: None,
        cursor_images,
        cursor_image: smithay::input::pointer::CursorImageStatus::default_named(),
        client_cursor_image: smithay::input::pointer::CursorImageStatus::default_named(),
        cursor_buffer: None,
        consumed_title_button: None,
        title_hover: None,
        title_fade_until: None,
        title_press: None,
        title_click: None,
        captions: HashMap::new(),
        config_banner: None,
        last_layer_hover: None,
        pointer_location: (0.0, 0.0).into(),
        last_mods: ModifiersState::default(),
        pointer_focus: None,
        keyboard_focus: None,
        drag: None,
        start: Instant::now(),
        quit: AtomicBool::new(false),
        paused: false,
        stats: RenderStats::default(),
        flip_wake_armed: false,
        last_commit_at: None,
        last_input_at: None,
        intercepted_keys: HashSet::new(),
        last_texture_cleanup: None,
        cached_window_textures: std::cell::RefCell::new(HashMap::new()),
        backdrop_texture: None,
        backdrop_key: crate::backdrop::BackdropKey::default(),
        backdrop_size: Size::from((0, 0)),
        backdrop_blur_texture: None,
        liquid_levels: Vec::new(),
        liquid_full: None,
        backdrop_filters: (0.0, 0.0),
        backdrop_levels: Vec::new(),
        backdrop_blurred_key: crate::backdrop::BackdropKey::default(),
        backdrop_xray_texture: None,
        backdrop_xray_blur_texture: None,
        backdrop_xray_levels: Vec::new(),
        backdrop_xray_size: Size::from((0, 0)),
        backdrop_xray_radius: 0.0,
        backdrop_xray_key: crate::backdrop::BackdropKey::default(),
        backdrop_xray_blurred_key: crate::backdrop::BackdropKey::default(),
        backdrop_last_refresh: None,
        backdrop_xray_last_refresh: None,
        dmabuf_probe: DmabufProbeState::default(),
        per_window_backdrops: HashMap::new(),
        layer_glass_masks: HashMap::new(),
        glass_gate_seen: HashSet::new(),
        input_devices: Vec::new(),
        gesture: None,
    };

    // Shared protocol/global/socket setup from main.rs.
    let mut state = crate::new_state(&seat_name, &display_handle, false);
    // e19s02: idle-notify timers need the real loop handle, born just above.
    state.init_idle_notifier(&display_handle, handle.clone());
    state.udev = Some(state_u);
    state.handle = Some(handle.clone());
    // e24s01: the config watcher needs its own heartbeat — the main
    // loop blocks in dispatch(None) when idle, and a file saved into
    // a sleeping loop stays a secret until the next keypress.
    let heartbeat = crate::watchdog::start();
    handle
        .insert_source(
            Timer::from_duration(Duration::from_millis(500)),
            move |_, _, data: &mut State| {
                let _ = heartbeat.try_send(());
                data.poll_config_reload_at(Instant::now());
                TimeoutAction::ToDuration(Duration::from_millis(500))
            },
        )
        .expect("failed to schedule config watch timer");
    // BUG-2026-12-08-GAME-FREEZE: explicit sync on the primary render
    // node. Without linux-drm-syncobj-v1, Vulkan/Wine dmabuf imports
    // on NVIDIA implicit-sync deadlock the main thread.
    let render_path = state
        .udev
        .as_ref()
        .and_then(|u| u.primary_gpu.node_with_type(NodeType::Render))
        .and_then(Result::ok)
        .and_then(|node| node.dev_path());
    let syncobj_fd = render_path.and_then(|path| {
        state
            .udev
            .as_mut()
            .unwrap()
            .session
            .open(&path, OFlags::RDWR | OFlags::CLOEXEC | OFlags::NONBLOCK)
            .ok()
    });
    if let Some(fd) = syncobj_fd {
        state.init_drm_syncobj(DrmDeviceFd::new(DeviceFd::from(fd)));
    }

    state.seat.add_pointer();
    // e21s02: sane repeat defaults (600ms delay, 25/sec) instead of the
    // old 200/200 — at 200 repeats a second, holding a key turns text
    // into modern art. Configured values apply right after config load.
    let kb_defaults = crate::lua_state::resolve_keyboard(&state.input_config.lock().unwrap());
    state
        .seat
        .add_keyboard(
            Default::default(),
            kb_defaults.repeat_delay,
            kb_defaults.repeat_rate,
        )
        .unwrap();

    /*
     * udev backend
     */
    let udev_backend = UdevBackend::new(&seat_name)?;

    /*
     * libinput backend
     */
    let mut libinput_context = Libinput::new_with_udev::<LibinputSessionInterface<LibSeatSession>>(
        state.udev.as_ref().unwrap().session.clone().into(),
    );
    libinput_context
        .udev_assign_seat(&seat_name)
        .expect("failed to assign seat");
    let libinput_backend = LibinputInputBackend::new(libinput_context.clone());

    event_loop
        .handle()
        .insert_source(libinput_backend, move |mut event, _, data: &mut State| {
            if let InputEvent::DeviceAdded { device } = &mut event {
                if device.has_capability(DeviceCapability::Keyboard)
                    && let Some(led_state) = data.seat.get_keyboard().map(|key| key.led_state())
                {
                    device.led_update(led_state.into());
                }
                // e21s01: every device gets the resolved pointer/
                // touchpad settings at add time (mice included, not
                // just tap-capable touchpads), and the handle is kept
                // so config reload can re-apply without a replug.
                let touchpad = apply_input_device(device, &data.input_config.lock().unwrap());
                let name = device.name();
                info!("input device configured: {name} (touchpad={touchpad})");
                if let Some(udev) = data.udev.as_mut() {
                    udev.input_devices.retain(|stored| stored.name != name);
                    udev.input_devices.push(StoredInputDevice {
                        name: name.to_string(),
                        touchpad,
                        device: device.clone(),
                    });
                }
            }
            if let InputEvent::DeviceRemoved { device } = &event {
                let name = device.name();
                if let Some(udev) = data.udev.as_mut() {
                    udev.input_devices.retain(|stored| stored.name != name);
                }
            }
            data.process_input_event(&event);
        })
        .unwrap();

    event_loop
        .handle()
        .insert_source(
            notifier,
            move |event, &mut (), data: &mut State| match event {
                SessionEvent::PauseSession => {
                    libinput_context.suspend();
                    info!("pausing session");
                    data.udev.as_mut().unwrap().paused = true;
                    for backend in data.udev.as_mut().unwrap().backends.values_mut() {
                        backend.drm_output_manager.pause();
                    }
                }
                SessionEvent::ActivateSession => {
                    info!("resuming session");
                    data.udev.as_mut().unwrap().paused = false;
                    if let Err(err) = libinput_context.resume() {
                        error!("failed to resume libinput context: {err:?}");
                    }
                    for (node, backend) in data
                        .udev
                        .as_mut()
                        .unwrap()
                        .backends
                        .iter_mut()
                        .map(|(node, backend)| (*node, backend))
                    {
                        // assume connector state survived; reset when queuing a frame fails
                        if let Err(err) = backend.drm_output_manager.activate(false) {
                            error!("failed to activate drm backend: {err:?}");
                        }
                        let handle = data.handle.clone().unwrap();
                        handle.insert_idle(move |data: &mut State| {
                            let now_ms = now(data);
                            data.render(node, None, now_ms);
                        });
                    }
                }
            },
        )
        .unwrap();

    // Initialize the primary node first so display-only nodes can fall back to it.
    let primary_node = primary_gpu
        .node_with_type(NodeType::Primary)
        .and_then(|node| node.ok());
    let primary_device = udev_backend.device_list().find(|(device_id, _)| {
        primary_node
            .map(|primary_node| *device_id == primary_node.dev_id())
            .unwrap_or(false)
            || *device_id == primary_gpu.dev_id()
    });

    if let Some((device_id, path)) = primary_device {
        let node = DrmNode::from_dev_id(device_id).expect("failed to get primary node");
        state
            .device_added(node, path)
            .expect("failed to initialize primary node");
    }

    let primary_device_id = primary_device.map(|(device_id, _)| device_id);
    state.udev.as_mut().unwrap().primary_device_id = primary_device_id;
    for (device_id, path) in udev_backend.device_list() {
        if Some(device_id) == primary_device_id {
            continue;
        }
        if !hybrid_gpu {
            info!("deferring secondary GPU device {device_id}");
            continue;
        }
        let node = match DrmNode::from_dev_id(device_id) {
            Ok(node) => node,
            Err(err) => {
                warn!("skipping device {device_id}: {err:?}");
                continue;
            }
        };
        if let Err(err) = state.device_added(node, path) {
            warn!("skipping device {device_id}: {err:?}");
        }
    }

    // Now all devices are added and their render nodes are registered in gpus.
    // Try hardware acceleration on each GPU that has an output (backend).
    let udev = state.udev.as_mut().unwrap();

    // Collect unique GPUs from backends (both render and primary nodes for multi-GPU import)
    let mut candidate_nodes: Vec<DrmNode> = udev
        .backends
        .values()
        .flat_map(|b| {
            let mut nodes = Vec::new();
            if let Some(rn) = b.render_node {
                nodes.push(rn);
            }
            // Also try primary node (for NVIDIA which doesn't expose extension on render node)
            if let Ok(primary) = DrmNode::from_dev_id(b.drm_output_manager.device().device_id()) {
                nodes.push(primary);
            }
            nodes
        })
        .collect();
    // Also add primary_gpu in case no backend has nodes yet
    candidate_nodes.push(primary_gpu);
    candidate_nodes.sort_by_key(|n| (n.dev_id(), n.ty() as u32));
    candidate_nodes.dedup_by(|a, b| a.dev_id() == b.dev_id() && a.ty() == b.ty());

    info!(
        "trying hardware acceleration on GPUs: {:?}",
        candidate_nodes
    );

    // Enable hw acceleration on ALL GPUs for multi-GPU dmabuf import. Only one
    // of them can bind the process-global wl_drm reader; the rest still supply
    // renderers for the cross-GPU Linear tranche.
    let renderer_nodes: Vec<DrmNode> = candidate_nodes
        .iter()
        .copied()
        .filter(|node| udev.gpus.single_renderer(node).is_ok())
        .collect();
    let hw_accel_gpus = bind_wl_display_once(&renderer_nodes, |node| {
        info!("trying GPU {} for hardware acceleration", node);
        let mut r = match udev.gpus.single_renderer(&node) {
            Ok(r) => r,
            Err(e) => {
                info!(?e, "GPU {} lost its renderer", node);
                return false;
            }
        };
        match r.bind_wl_display(&display_handle) {
            Ok(_) => {
                info!("egl hardware-acceleration enabled on {}", node);
                true
            }
            Err(e) => {
                info!(?e, "GPU {} cannot bind the Wayland display", node);
                false
            }
        }
    });

    // Use the scanout GPU as the dmabuf GPU: it is the only choice that lets
    // client buffers be imported without a cross-GPU or cpu copy. The GPU that
    // can `bind_wl_display` is not necessarily the one driving the panel.
    let scanout_render_node = udev
        .backends
        .values()
        .find(|backend| !backend.surfaces.is_empty())
        .and_then(|backend| {
            backend
                .surfaces
                .values()
                .find_map(|surface| surface.render_node)
        });
    let primary_for_dmabuf = choose_dmabuf_gpu(scanout_render_node, &hw_accel_gpus, primary_gpu);
    // Store for later use in render_surface and dmabuf_imported
    udev.dmabuf_primary_gpu = primary_for_dmabuf;
    info!(
        "dmabuf device: {primary_for_dmabuf} (scanout {:?}, hw-accel {:?})",
        scanout_render_node, hw_accel_gpus
    );

    // Create renderer for the primary GPU (used for dmabuf formats)
    // e08s01t5: propagate a renderer failure through init instead of panicking.
    let renderer = udev.gpus.single_renderer(&primary_for_dmabuf)?;

    // BUG-2026-12-11-VIDEO-LAG-LOOP-CHURN: Hyprland's model — advertise one
    // device, the one that scans out. Clients allocate there, so imports are
    // same-device and no advertised format can be rejected by the renderer.
    // Hybrid dGPU clients fall back to Linear buffers, which the scanout GPU
    // can import; the old second preference tranche is what let a client
    // allocate where the compositor could not draw.
    // Do not advertise multi-plane YUV formats to layer-shell clients yet.
    // skwd-wall-vk otherwise selects its NV12 zero-copy presentation path;
    // those buffers decode successfully but are not renderable through the
    // compositor's WaylandSurfaceRenderElement path on this GPU.  Restricting
    // feedback to RGB formats makes the client use its RGB conversion path,
    // which is handled by the same import/render pipeline as static wallpaper.
    let dmabuf_formats: Vec<_> = renderer
        .dmabuf_formats()
        .into_iter()
        .filter(|format| !matches!(format.code, Fourcc::Nv12 | Fourcc::P010))
        .collect();
    let mut builder =
        DmabufFeedbackBuilder::new(primary_for_dmabuf.dev_id(), dmabuf_formats.clone());
    if dmabuf_formats.iter().next().is_some() {
        builder = builder.add_preference_tranche(
            primary_for_dmabuf.dev_id(),
            Some(TrancheFlags::Scanout),
            dmabuf_formats,
        );
        info!("dmabuf feedback: scanout tranche on {primary_for_dmabuf}");
    }
    let default_feedback = builder.build()?;
    let mut dmabuf_state = DmabufState::new();
    let global = dmabuf_state
        .create_global_with_default_feedback::<State>(&display_handle, &default_feedback);
    state.udev.as_mut().unwrap().dmabuf_state = Some((dmabuf_state, global));
    if force_mesa_egl {
        unsafe {
            std::env::remove_var("__EGL_VENDOR_LIBRARY_FILENAMES");
        }
    }

    event_loop
        .handle()
        .insert_source(
            udev_backend,
            move |event, _, data: &mut State| match event {
                UdevEvent::Added { device_id, path } => {
                    if data
                        .udev
                        .as_ref()
                        .is_some_and(|u| !u.hybrid_gpu && u.primary_device_id != Some(device_id))
                    {
                        info!("deferring secondary GPU device {device_id}");
                        return;
                    }
                    let node = match DrmNode::from_dev_id(device_id) {
                        Ok(node) => node,
                        Err(err) => {
                            warn!("skipping device {device_id}: {err:?}");
                            return;
                        }
                    };
                    if let Err(err) = data.device_added(node, &path) {
                        warn!("skipping device {device_id}: {err:?}");
                    }
                }
                UdevEvent::Changed { device_id } => {
                    if let Ok(node) = DrmNode::from_dev_id(device_id) {
                        data.device_changed(node);
                    }
                }
                UdevEvent::Removed { device_id } => {
                    if let Ok(node) = DrmNode::from_dev_id(device_id) {
                        data.device_removed(node);
                    }
                }
            },
        )
        .unwrap();

    let listening_socket = ListeningSocketSource::with_name(&crate::socket_name())?;
    println!("listening on {:#?}", listening_socket.socket_name());
    event_loop
        .handle()
        .insert_source(
            listening_socket,
            move |stream, _, data: &mut State| match data
                .dh
                .insert_client(stream, Arc::new(crate::ClientState::default()))
            {
                Ok(_) => {}
                Err(e) => tracing::warn!("failed to insert wayland client: {e}"),
            },
        )
        .unwrap();

    // Client fds must be in the poll set, or commits sit unprocessed until some
    // unrelated event (a vblank or cursor motion) wakes the loop — the desktop
    // then looks frozen until the mouse moves. Hyprland gets this free from
    // wl_display_run; anvil registers the display as a calloop Generic. Same trick.
    event_loop
        .handle()
        .insert_source(
            Generic::new(display, Interest::READ, Mode::Level),
            |_, display, data: &mut State| {
                // SAFETY: the display lives for the whole event loop; this is
                // the same pattern anvil uses (NoIoDrop::get_mut is unsafe by design).
                let display = unsafe { display.get_mut() };
                tracing::debug!("wayland source fired");
                // Game-hang RCA run 5: dispatch watchdog. Run 4 died inside
                // a dispatch batch with no render entry after it; a start
                // line (throttled 1/s) as the last word plus no slow warn
                // on return = the batch never finished (handler or the
                // per-client flush smithay does inside dispatch_clients).
                thread_local! {
                    static DISPATCH_LOG_AT: std::cell::Cell<Option<Instant>> =
                        const { std::cell::Cell::new(None) };
                }
                let dispatch_due = DISPATCH_LOG_AT.with(|c| {
                    let due = c
                        .get()
                        .is_none_or(|t| t.elapsed() >= Duration::from_secs(1));
                    if due {
                        c.set(Some(Instant::now()));
                    }
                    due
                });
                if dispatch_due {
                    info!("wayland dispatch start");
                }
                let dispatch_started = Instant::now();
                if let Err(e) = display.dispatch_clients(data) {
                    tracing::warn!("failed to dispatch wayland clients: {e}");
                }
                let dispatch_ms = dispatch_started.elapsed().as_millis();
                if dispatch_ms > 100 {
                    warn!(ms = dispatch_ms, "slow wayland dispatch");
                }
                Ok(PostAction::Continue)
            },
        )
        .expect("failed to register wayland display source");

    // Single SIGCHLD source: reap exited children with waitpid(-1, WNOHANG) loop.
    // signalfd makes SIGCHLD pollable for calloop without per-child wait threads.
    {
        use std::os::unix::io::{AsRawFd, FromRawFd, OwnedFd};
        unsafe {
            let mut mask: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut mask);
            libc::sigaddset(&mut mask, libc::SIGCHLD);
            libc::sigprocmask(libc::SIG_BLOCK, &mask, std::ptr::null_mut());
            let sfd = libc::signalfd(-1, &mask, libc::SFD_NONBLOCK | libc::SFD_CLOEXEC);
            if sfd >= 0 {
                let fd = OwnedFd::from_raw_fd(sfd);
                if let Err(e) = event_loop.handle().insert_source(
                    Generic::new(fd, Interest::READ, Mode::Level),
                    |_, source, _data: &mut State| {
                        let mut buf = [0u8; 128];
                        loop {
                            let n = libc::read(
                                source.as_raw_fd(),
                                buf.as_mut_ptr() as *mut libc::c_void,
                                std::mem::size_of_val(&buf),
                            );
                            if n <= 0 {
                                break;
                            }
                        }
                        let _ = crate::reap_spawned_children();
                        Ok(PostAction::Continue)
                    },
                ) {
                    warn!("failed to register SIGCHLD source: {e}");
                }
            } else {
                warn!(
                    "failed to create SIGCHLD signalfd: {}",
                    io::Error::last_os_error()
                );
            }
        }
    }

    match crate::control::Control::start(&crate::socket_name()) {
        Ok(control) => state.control = Some(control),
        Err(err) => tracing::warn!("control socket disabled: {err}"),
    }

    // e09s03t8: subscribers can connect as soon as this listener exists; the
    // ready frame tells them the compositor is done dressing for the party.
    match crate::control::EventStream::start(&crate::socket_name()) {
        Ok(stream) => {
            state.events = Some(stream);
            crate::queue_ready(&mut state);
        }
        Err(err) => tracing::warn!("event socket disabled: {err}"),
    }

    // In-process command channel for Lua callbacks (reload, dock, splits).
    state.commands = Some(crate::control::CommandChannel::new());

    // Lua config API (es.dsp.exec_cmd, es.bind, etc.)
    let lua = crate::lua_state::init().unwrap_or_else(|_| mlua::Lua::new());
    let cmd_tx = state.commands.as_ref().unwrap().tx.clone();
    if let Err(e) = crate::lua_state::register_api(
        &lua,
        &cmd_tx,
        state.lua_keybinds.clone(),
        state.lua_hooks.clone(),
        state.window_rules.clone(),
        state.decoration.clone(),
        state.dock_entries.clone(),
        state.input_config.clone(),
        state.lua_gestures.clone(),
    ) {
        tracing::warn!("Lua API registration failed: {e}");
    }
    state.lua = Some(lua);

    // Load Lua config file (~/.config/eswm/config.lua) if it exists.
    let lua_config_path = std::env::var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            std::env::var("HOME")
                .map(|h| PathBuf::from(h).join(".config"))
                .unwrap_or_default()
        })
        .join("eswm")
        .join("config.lua");
    state.lua_config_path = Some(lua_config_path.clone());

    // A fresh load starts with an empty staging area; stale rules from a
    // failed startup attempt must not survive into this one.
    crate::lua_state::clear_window_rules(&state.window_rules);
    if lua_config_path.exists()
        && let Some(lua) = &state.lua
        && let Err(e) = crate::lua_state::_do_file(lua, lua_config_path.to_str().unwrap())
    {
        tracing::warn!(
            "Failed to load Lua config {}: {e}",
            lua_config_path.display()
        );
        // e24s01: a broken startup config gets the same banner as a
        // broken edit — silent defaults help nobody at 2 a.m.
        state.config_error = Some((e.to_string(), std::time::Instant::now()));
    }
    // Rules must be in the WM before the first client commits; otherwise a
    // configured app_id lands on the default workspace like a lost parcel.
    crate::lua_state::drain_window_rules(&mut state.wm, &state.window_rules);
    // e08s03t5/e09s02t4: outputs may have been set up before the config was read.
    state.apply_configured_scales();
    state.apply_configured_output_positions();
    // e21s02: one apply path for keymap (raw or compiled parts),
    // repeat and numlock — also used on every config reload.
    state.apply_keyboard_config();

    while !state.udev.as_ref().unwrap().quit.load(Ordering::SeqCst) {
        crate::control::drain(&mut state);
        // Drain in-process commands queued by Lua (reload, dock, splits).
        let cmds: Vec<crate::control::CompCmd> = if let Some(channel) = &state.commands {
            let mut cmds = Vec::new();
            while let Ok(cmd) = channel.rx.try_recv() {
                cmds.push(cmd);
            }
            cmds
        } else {
            Vec::new()
        };
        let channel_opt = state.commands.take();
        if channel_opt.is_some() {
            for cmd in cmds {
                crate::control::apply_cmd(&mut state, cmd);
            }
        }
        state.commands = channel_opt;
        // BUG-2026-12-12-GAME-LAUNCH-HANG: layout deferred from commit handlers
        // (size-resend branches) runs here, outside dispatch — configure is
        // never sent synchronously mid-commit (Hyprland idle-configure model).
        if state.layout_due {
            state.layout_due = false;
            crate::apply_layout(&mut state);
        }
        // e09s03t9: publish the tick's transitions after control commands have had
        // their say. Late arrivals wait for the next bus instead of sneaking into
        // an already-numbered batch.
        crate::flush_events(&mut state);
        // Game-hang RCA run 8 step markers (1/s pair): flush_events-done
        // without dispatch+flush-done = stuck in dispatch/flush_clients;
        // both present then silence = stuck in render prep/queue.
        thread_local! {
            static TICK_LOG_AT: std::cell::Cell<Option<Instant>> =
                const { std::cell::Cell::new(None) };
        }
        let tick_due = TICK_LOG_AT.with(|c| {
            let due = c
                .get()
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(1));
            if due {
                c.set(Some(Instant::now()));
            }
            due
        });
        if tick_due {
            debug!("tick flush_events done");
        }

        // A hitch with fast frames means the loop sat on a pending redraw. Time
        // the blocking dispatch: nothing pending = idle wait, work pending =
        // we are the ones holding the frame hostage.
        let pending_before = state.redraw_needed;
        let dispatch_started = Instant::now();
        match event_loop.dispatch(None, &mut state) {
            Ok(()) => {
                let blocked_ms = dispatch_started.elapsed().as_secs_f64() * 1000.0;
                if loop_stall(pending_before, blocked_ms) {
                    warn!("loop blocked {blocked_ms:.0} ms with redraw pending");
                }
                // client dispatch happens in the display-source callback; only
                // flush our outgoing events here.
                display_handle.flush_clients()?;
                if tick_due {
                    debug!("tick dispatch+flush done");
                }
                // e05s04t1: skip idle page-flips — only render when something
                // changed since the last frame (commit, cursor motion, layout).
                if !state.redraw_needed {
                    // BUG-2026-12-10-FLIP-STUCK-ON-SWITCH: this wake
                    // came from the flip wake timer or an unrelated
                    // event. Run the watchdog here too — a lost
                    // vblank must clear at ~150 ms, not at the next
                    // keypress (which used to do the watchdog's job).
                    let (cleared, waiting) = match state.udev.as_mut() {
                        Some(udev) => clear_stuck_flips(udev, Instant::now()),
                        None => (false, false),
                    };
                    if cleared {
                        state.redraw_needed = true;
                    } else {
                        if waiting {
                            arm_flip_wake_timer(&mut state);
                        }
                        continue;
                    }
                }
                // BUG-2026-12-11-VIDEO-LAG-LOOP-CHURN: a latched redraw with a
                // flip in flight must not attempt paints on every wake — the
                // loop used to knock on the vblank door ~50 times per frame
                // (one per trickled client message), found it shut every
                // time, and inserted a fresh wake timer for the trouble.
                // The door opens once, at vblank; knock there instead. The
                // watchdog still runs here so a stuck flip clears on time.
                if state.redraw_needed && flip_in_flight(&state) {
                    let (cleared, _waiting) = match state.udev.as_mut() {
                        Some(udev) => clear_stuck_flips(udev, Instant::now()),
                        None => (false, false),
                    };
                    if !loop_paint_gate(true, true, cleared) {
                        arm_flip_wake_timer(&mut state);
                        continue;
                    }
                }
                let nodes: Vec<DrmNode> = state
                    .udev
                    .as_ref()
                    .unwrap()
                    .backends
                    .keys()
                    .copied()
                    .collect();
                let t = now(&state);
                let mut painted_all = true;
                for node in &nodes {
                    painted_all &= state.render(*node, None, t);
                }
                // Keep redraw_needed when a frame was deferred (output busy):
                // the vblank completion will schedule the paint instead. No
                // retry timer here: one would be re-inserted on every failed
                // loop iteration and each copy reschedules itself, so pending
                // renders would grow the timer count without bound and slow
                // every later frame (the "each switch takes double time" bug).
                // A client commit wakes the display source, which sets
                // redraw_needed and drives the next paint naturally.
                if painted_all {
                    state.redraw_needed = false;
                    // The flip just queued is in flight: if its
                    // vblank is lost, dispatch(None) would sleep
                    // until the next input. Arm the wake timer so
                    // the watchdog above gets its say at ~150 ms.
                    if flip_in_flight(&state) {
                        arm_flip_wake_timer(&mut state);
                    }
                } else {
                    // Watchdog: a queued flip whose vblank never arrived
                    // (lost pageflip event, kernel stall) holds
                    // frame_in_flight=true forever, so every later render
                    // defers and a callback-gated client can never commit —
                    // the whole desktop freezes until an unrelated event
                    // unsticks it. A healthy flip completes within one
                    // refresh period (measured max 17 ms here); anything
                    // older than 150 ms is lost. Clear the gate so the retry
                    // below can queue a fresh frame.
                    let check_started = Instant::now();
                    let (unstuck, _waiting) = match state.udev.as_mut() {
                        Some(udev) => clear_stuck_flips(udev, check_started),
                        None => (false, false),
                    };
                    if unstuck {
                        let t = now(&state);
                        let mut repainted = true;
                        for node in &nodes {
                            repainted &= state.render(*node, None, t);
                        }
                        if repainted {
                            state.redraw_needed = false;
                        }
                    }
                    // One-shot wake timer: a deferred render with a callback-
                    // gated client means no commits, no vblanks, no input —
                    // dispatch(None) would block and the watchdog above would
                    // never run. The timer only wakes the loop; the main
                    // body re-runs the render and the watchdog.
                    arm_flip_wake_timer(&mut state);
                }
            }
            Err(e) => {
                tracing::error!("event loop error: {e}");
                std::process::exit(1);
            }
        }
    }

    // Round 8 finding: when shutdown hangs, the log stopping before
    // this line means the loop never exited (still painting/blocked).
    info!("udev main loop exited; tearing down");
    // BUG-2026-11-22-DRM-RESTORE-PERMISSION: UdevData::drop quiesces cards
    // that cannot restore, so no explicit teardown call is needed here.
    Ok(())
}

fn now(state: &State) -> u32 {
    state.udev.as_ref().unwrap().start.elapsed().as_millis() as u32
}

/// Every present delivers the frame callbacks that are pending. Pacing comes
/// from the output itself: only one flip is in flight, so presents cannot
/// outrun the refresh and a throttle on top of that can only lose callbacks.
fn callback_due(ms_since_last: u32, min_gap_ms: u32) -> bool {
    // Diagnostics only. This used to gate delivery, which deadlocked clients:
    // a suppressed callback leaves them waiting with nothing left to commit.
    trace!(ms_since_last, min_gap_ms, "delivering frame callbacks");
    true
}

/// A long gap between presents is only a hitch if a commit or an input event
/// actually waited for it. A commit that arrives just before the present ends
/// the gap and is served in a millisecond: the screen was simply idle, and
/// warning about it buries the real stalls in noise. A nap is not a coma.
fn is_hitch(waited_ms: Option<f64>) -> bool {
    matches!(waited_ms, Some(ms) if ms > HITCH_GAP_MS)
}

/// Time between an event the user is waiting on (a commit, an input event) and
/// the frame that answers it reaching the scanout. This is the wait the user
/// feels; a frame gap alone cannot tell an idle screen from a dropped frame.
fn latency_ms(event_at: Instant, presented_at: Instant) -> f64 {
    presented_at.duration_since(event_at).as_secs_f64() * 1000.0
}

/// Time between queue_frame and the matching vblank.
fn flip_latency_ms(queued_at: Instant, finished_at: Instant) -> f64 {
    finished_at.duration_since(queued_at).as_secs_f64() * 1000.0
}

/// Blocking the event loop is fine when there is nothing to paint. Blocking it
/// with a redraw pending is a hitch: the frame existed and we sat on it.
const LOOP_STALL_MS: f64 = 30.0;

fn loop_stall(pending: bool, blocked_ms: f64) -> bool {
    pending && blocked_ms >= LOOP_STALL_MS
}

/// A queued flip older than this has lost its vblank: a healthy flip
/// completes within one refresh period (measured max 17 ms here).
/// Anything past the threshold is gone; waiting longer just rents
/// the user's input back to the kernel one keypress at a time.
const STUCK_FLIP_MS: u128 = 150;

fn stuck_flip(queued_at: Option<Instant>, now: Instant) -> bool {
    queued_at.is_some_and(|queued| now.duration_since(queued).as_millis() > STUCK_FLIP_MS)
}

/// Clear the in-flight gate on every surface whose flip lost its
/// vblank. Returns `(cleared_any, still_waiting)`: `still_waiting`
/// means a live flip remains, so the caller should re-arm the wake
/// timer and check again instead of sleeping until input.
fn clear_stuck_flips(udev: &mut UdevData, now: Instant) -> (bool, bool) {
    let mut cleared = false;
    let mut still_waiting = false;
    for backend in udev.backends.values_mut() {
        for surface in backend.surfaces.values_mut() {
            if !surface.frame_in_flight {
                continue;
            }
            if stuck_flip(surface.queued_at, now) {
                let stuck_ms = surface
                    .queued_at
                    .map(|queued| now.duration_since(queued).as_millis())
                    .unwrap_or_default();
                warn!("flip stuck {stuck_ms} ms without a vblank; clearing in-flight gate");
                surface.frame_in_flight = false;
                cleared = true;
            } else {
                still_waiting = true;
            }
        }
    }
    (cleared, still_waiting)
}

fn flip_in_flight(state: &State) -> bool {
    state.udev.as_ref().is_some_and(|udev| {
        udev.backends.values().any(|backend| {
            backend
                .surfaces
                .values()
                .any(|surface| surface.frame_in_flight)
        })
    })
}

/// One-shot wake timer: it only wakes the loop so the body can
/// re-run the watchdog. It returns Drop, so each arm adds exactly
/// one bounded timer instead of a self-rescheduling pile.
/// BUG-2026-12-11-VIDEO-LAG-LOOP-CHURN: deduped via
/// `UdevData.flip_wake_armed` — while one is pending, further arms
/// are no-ops (the old code inserted a fresh source on every wake,
/// thousands per second during video playback).
fn arm_flip_wake_timer(state: &mut State) {
    let armed = match state.udev.as_mut() {
        Some(udev) if flip_wake_arm_due(udev.flip_wake_armed) => {
            udev.flip_wake_armed = true;
            true
        }
        _ => false,
    };
    if !armed {
        return;
    }
    let wake = Timer::from_duration(Duration::from_millis(50));
    state
        .handle
        .as_ref()
        .unwrap()
        .clone()
        .insert_source(wake, |_, _, data: &mut State| {
            if let Some(udev) = data.udev.as_mut() {
                udev.flip_wake_armed = false;
            }
            TimeoutAction::Drop
        })
        .expect("failed to schedule flip wake timer");
}

/// Only live toplevel windows receive server-side border/titlebar. A closing
/// snapshot or popup still paints its surface; it just has no compositor frame
/// to draw.
fn draws_window_decorations(has_window: bool, is_popup: bool) -> bool {
    has_window && !is_popup
}

/// Capture a live window's surface tree into a compositor-owned offscreen
/// texture so close-snapshot fade-outs still have pixels after the client
/// destroys its `wl_surface`/`wl_buffer`.
/// e18s02: (re)render the below-stack surfaces into the shared
/// downscaled snapshot texture. The texture is allocated once and
/// reused across frames; no fence wait — snapshot and composite are
/// enqueued on the same GL context in one frame submission, so
/// command ordering guarantees the composite sees this frame's
/// snapshot (the spike's per-frame `sync.wait()` was a top lag cause).
/// `below` entries carry output-physical locations/stretches; the
/// downscale is applied here.
fn snapshot_shared_backdrop(
    renderer: &mut UdevRenderer<'_>,
    cache: &mut Option<GlesTexture>,
    cache_size: &mut Size<i32, Physical>,
    output_phys: Size<i32, Physical>,
    below: &[(WlSurface, Point<i32, Physical>, Scale<f64>)],
) -> Option<GlesTexture> {
    let ds_i = crate::backdrop::BACKDROP_DOWNSCALE;
    let ds = ds_i as f64;
    let (tex_w, tex_h) = crate::backdrop::backdrop_texture_size(
        output_phys.w.max(0) as u32,
        output_phys.h.max(0) as u32,
        ds_i,
    );
    let tex_size = Size::<i32, Physical>::from((tex_w as i32, tex_h as i32));
    let gl = renderer.gl_renderer();
    let mut elements: Vec<WaylandSurfaceRenderElement<_>> = Vec::new();
    for (ws, loc, stretch) in below {
        let loc_tex = (
            (loc.x as f64 / ds).round() as i32,
            (loc.y as f64 / ds).round() as i32,
        );
        elements.extend(render_elements_from_surface_tree(
            gl,
            ws,
            loc_tex,
            Scale {
                x: stretch.x / ds,
                y: stretch.y / ds,
            },
            1.0,
            Kind::Unspecified,
        ));
    }
    if elements.is_empty() {
        return None;
    }
    if cache.is_none() || *cache_size != tex_size {
        *cache = Offscreen::<GlesTexture>::create_buffer(
            gl,
            Fourcc::Abgr8888,
            Size::<i32, smithay::utils::Buffer>::from((tex_size.w, tex_size.h)),
        )
        .ok();
        *cache_size = tex_size;
    }
    let mut tex = cache.clone()?;
    let damage = [Rectangle::from_size(tex_size)];
    {
        let mut target = gl.bind(&mut tex).ok()?;
        let mut frame = gl.render(&mut target, tex_size, Transform::Normal).ok()?;
        let _ = frame.clear(Color32F::TRANSPARENT, &damage);
        draw_render_elements(&mut frame, 1.0, &elements, &damage).ok()?;
        // Keep the snapshot on the GPU. Three diagnostic readbacks per
        // refresh were making the CPU queue for a wallpaper autograph.
        // No fence wait: snapshot and composite are submitted on the
        // same GL context in one frame, so ordering is guaranteed.
        // The sync point just needs to live until the block ends.
        let _sync_point = frame.finish().ok()?;
    }
    Some(tex)
}

/// e25s01: draw this frame's elements into one pending screencopy
/// capture's shm buffer, then complete the protocol exchange. Any
/// failure answers `failed` — a screenshot must never wedge the
/// frame it rode in on. (No fence waits: same-context ordering,
/// sync point kept alive to block end, like the snapshots above.)
fn execute_capture<'a>(
    renderer: &mut UdevRenderer<'a>,
    elements: &'a [EswmRenderElements<UdevRenderer<'a>>],
    capture: &crate::screen_capture::PendingCapture,
) {
    let timestamp = smithay::utils::Clock::<smithay::utils::Monotonic>::new()
        .now()
        .into();
    let result = execute_capture_inner(renderer, elements, capture);
    match result {
        Ok(flags) => crate::screen_capture::complete_capture(capture, timestamp, flags),
        Err(err) => {
            warn!("screencopy capture failed: {err}");
            crate::screen_capture::fail_capture(capture);
        }
    }
}

fn execute_capture_inner<'a>(
    renderer: &mut UdevRenderer<'a>,
    elements: &'a [EswmRenderElements<UdevRenderer<'a>>],
    capture: &crate::screen_capture::PendingCapture,
) -> Result<crate::screen_capture::CaptureFlags, String> {
    execute_buffer_capture(
        renderer,
        elements,
        capture.mode_size,
        capture.geometry,
        capture.overlay_cursor,
        capture.dmabuf_format,
        &capture.buffer,
    )
}

/// Shared shm/dmabuf execution for screencopy and ext-image-copy
/// output captures: dmabuf direct-draw when offered and the
/// client buffer is dmabuf, shm readback otherwise, dmabuf on a
/// shm-only capture fails.
fn execute_buffer_capture<'a>(
    renderer: &mut UdevRenderer<'a>,
    elements: &'a [EswmRenderElements<UdevRenderer<'a>>],
    mode_size: (u32, u32),
    geometry: crate::screen_capture::CaptureGeometry,
    overlay_cursor: bool,
    dmabuf_format: Option<u32>,
    buffer: &wayland_server::protocol::wl_buffer::WlBuffer,
) -> Result<crate::screen_capture::CaptureFlags, String> {
    let dmabuf = smithay::wayland::dmabuf::get_dmabuf(buffer).ok();
    match (dmabuf_format, dmabuf) {
        (Some(announced), Some(dmabuf)) => render_dmabuf_capture(
            renderer,
            elements,
            mode_size,
            geometry,
            overlay_cursor,
            dmabuf,
            announced,
        ),
        (Some(_), None) => {
            render_shm_capture(
                renderer,
                elements,
                mode_size,
                geometry,
                overlay_cursor,
                buffer,
            )?;
            Ok(crate::screen_capture::capture_flags(false))
        }
        (None, Some(_)) => Err("dmabuf buffer on shm-only (region) capture".to_string()),
        (None, None) => {
            render_shm_capture(
                renderer,
                elements,
                mode_size,
                geometry,
                overlay_cursor,
                buffer,
            )?;
            Ok(crate::screen_capture::capture_flags(false))
        }
    }
}

/// Elements drawn into a capture: everything, minus the cursor
/// element unless the client requested overlay.
fn capture_elements<'a>(
    elements: &'a [EswmRenderElements<UdevRenderer<'a>>],
    overlay_cursor: bool,
) -> Vec<&'a EswmRenderElements<UdevRenderer<'a>>> {
    elements
        .iter()
        .filter(|e| overlay_cursor || !matches!(e, EswmRenderElements::Cursor(_)))
        .collect()
}

/// e25s02: draw the frame directly into the client's dmabuf
/// (zero-copy: no readback). Format/size validated against the
/// negotiation; completion is fence-safe via the kept-alive sync
/// point, never an unbounded wait.
fn render_dmabuf_capture<'a>(
    renderer: &mut UdevRenderer<'a>,
    elements: &'a [EswmRenderElements<UdevRenderer<'a>>],
    mode_size: (u32, u32),
    geometry: crate::screen_capture::CaptureGeometry,
    overlay_cursor: bool,
    dmabuf: &Dmabuf,
    announced: u32,
) -> Result<crate::screen_capture::CaptureFlags, String> {
    use smithay::backend::allocator::Buffer as _;
    use smithay::backend::renderer::Renderer as _;
    let format = dmabuf.format();
    if format.code as u32 != announced {
        return Err(format!(
            "dmabuf format mismatch: buffer {:?}, announced {announced:#x}",
            format.code
        ));
    }
    let size = dmabuf.size();
    if size.w.max(0) as u32 != geometry.width || size.h.max(0) as u32 != geometry.height {
        return Err(format!(
            "dmabuf size mismatch: buffer {}x{}, announced {}x{}",
            size.w, size.h, geometry.width, geometry.height
        ));
    }
    // Import on the inner GLES renderer (MultiTexture has no Bind
    // impl in smithay's multigpu wrapper; GlesTexture binds fine).
    let mut tex = {
        let gl = renderer.gl_renderer();
        gl.import_dmabuf(dmabuf, None)
    }
    .map_err(|e| format!("dmabuf import: {e:?}"))?;
    let target_size = Size::<i32, Physical>::from((mode_size.0 as i32, mode_size.1 as i32));
    let filtered = capture_elements(elements, overlay_cursor);
    {
        let mut target = renderer
            .bind(&mut tex)
            .map_err(|e| format!("dmabuf bind: {e:?}"))?;
        let mut frame = renderer
            .render(&mut target, target_size, Transform::Normal)
            .map_err(|e| format!("dmabuf render: {e:?}"))?;
        let damage = [Rectangle::from_size(target_size)];
        frame
            .clear(Color32F::new(0.6, 0.6, 0.6, 1.0), &damage)
            .map_err(|e| format!("dmabuf clear: {e:?}"))?;
        draw_render_elements(&mut frame, 1.0, &filtered, &damage)
            .map_err(|e| format!("dmabuf draw: {e:?}"))?;
        let _sync_point = frame
            .finish()
            .map_err(|e| format!("dmabuf finish: {e:?}"))?;
    }
    Ok(crate::screen_capture::capture_flags(dmabuf.y_inverted()))
}

fn render_shm_capture<'a>(
    renderer: &mut UdevRenderer<'a>,
    elements: &'a [EswmRenderElements<UdevRenderer<'a>>],
    mode_size: (u32, u32),
    geometry: crate::screen_capture::CaptureGeometry,
    overlay_cursor: bool,
    buffer: &wayland_server::protocol::wl_buffer::WlBuffer,
) -> Result<(), String> {
    use smithay::backend::renderer::Renderer as _;
    let (mode_w, mode_h) = mode_size;
    let size = Size::<i32, Physical>::from((mode_w as i32, mode_h as i32));
    let mut tex = {
        let gl = renderer.gl_renderer();
        Offscreen::<GlesTexture>::create_buffer(
            gl,
            Fourcc::Abgr8888,
            Size::<i32, smithay::utils::Buffer>::from((mode_w as i32, mode_h as i32)),
        )
    }
    .map_err(|e| format!("offscreen create: {e:?}"))?;
    let filtered = capture_elements(elements, overlay_cursor);
    {
        let mut target = renderer
            .bind(&mut tex)
            .map_err(|e| format!("offscreen bind: {e:?}"))?;
        let mut frame = renderer
            .render(&mut target, size, Transform::Normal)
            .map_err(|e| format!("offscreen render: {e:?}"))?;
        let damage = [Rectangle::from_size(size)];
        frame
            .clear(Color32F::new(0.6, 0.6, 0.6, 1.0), &damage)
            .map_err(|e| format!("capture clear: {e:?}"))?;
        draw_render_elements(&mut frame, 1.0, &filtered, &damage)
            .map_err(|e| format!("capture draw: {e:?}"))?;
        let _sync_point = frame
            .finish()
            .map_err(|e| format!("capture finish: {e:?}"))?;
    }
    let gl = renderer.gl_renderer();
    let region = Rectangle::<i32, smithay::utils::Buffer>::new(
        Point::from((geometry.phys_x as i32, geometry.phys_y as i32)),
        Size::from((geometry.width as i32, geometry.height as i32)),
    );
    write_shm_from_texture(gl, &tex, region, buffer, geometry)
}

fn write_shm_from_texture(
    gl: &mut GlesRenderer,
    tex: &GlesTexture,
    region: Rectangle<i32, smithay::utils::Buffer>,
    buffer: &wayland_server::protocol::wl_buffer::WlBuffer,
    geom: crate::screen_capture::CaptureGeometry,
) -> Result<(), String> {
    let mapping = gl
        .copy_texture(tex, region, Fourcc::Argb8888)
        .map_err(|e| format!("capture readback: {e:?}"))?;
    // No row reversal: smithay renders FBO targets pre-flipped, so
    // readback rows are already top-down (grim UAT proved reversing
    // double-flips; GlesMapping::flipped() always says true).
    let pixels = gl
        .map_texture(&mapping)
        .map_err(|e| format!("capture map: {e:?}"))?;
    use smithay::wayland::shm::with_buffer_contents_mut;
    with_buffer_contents_mut(buffer, |ptr, len, data| {
        if data.width as u32 != geom.width
            || data.height as u32 != geom.height
            || (data.stride as u32) < geom.width.saturating_mul(4)
            || !matches!(
                data.format,
                wayland_server::protocol::wl_shm::Format::Argb8888
                    | wayland_server::protocol::wl_shm::Format::Xrgb8888
            )
        {
            return Err(format!(
                "shm buffer mismatch: {}x{} stride {} format {:?}, announced {}x{} minimum stride {} argb8888/xrgb8888",
                data.width, data.height, data.stride, data.format, geom.width, geom.height,
                geom.stride
            ));
        }
        // SAFETY: ptr/len valid for the callback duration per
        // with_buffer_contents_mut contract; copy_capture_rows
        // bounds-checks every slice before touching memory.
        let dst = unsafe { std::slice::from_raw_parts_mut(ptr, len) };
        crate::screen_capture::copy_capture_rows(
            dst,
            data.offset as usize,
            data.stride as usize,
            pixels,
            geom.width,
            geom.height,
        )
    })
    .map_err(|e| format!("shm access: {e:?}"))?
}

/// Hard alpha mask (+ distance field) for one layer surface's glass:
/// the surface tree rendered alone into an offscreen texture, so the
/// glass shader can frost exactly the painted shape (dock pill,
/// popover bubble) instead of the surface's bounding rect — the old
/// rounded-rect quad frosted bare wallpaper in every transparent
/// corner. Reuse the textures, never the previous frame's silhouette.
fn layer_glass_mask_texture(
    renderer: &mut UdevRenderer<'_>,
    masks: &mut HashMap<ObjectId, LayerGlassMask>,
    ws: &WlSurface,
    size: Size<i32, Physical>,
    scale: f64,
    input: Option<Rectangle<i32, Logical>>,
) -> Option<(GlesTexture, GlesTexture)> {
    let id = ws.id();
    // Live-UAT debugging (2026-12-14): a silently-None mask falls back
    // to rect glass, which reads as "glass displaced from its pane".
    // Warn on generation failure until one ever succeeds for a surface.
    let noisy = !masks.contains_key(&id);
    let gl = renderer.gl_renderer();
    let elements: Vec<WaylandSurfaceRenderElement<GlesRenderer>> =
        render_elements_from_surface_tree(gl, ws, (0, 0), scale, 1.0, Kind::Unspecified);
    let Some(commit) = elements.first().map(|e| e.current_commit()) else {
        if noisy {
            warn!("layer glass mask: empty surface tree for size {size:?}");
        }
        return None;
    };
    let key = LayerMaskKey { commit, size };
    let bounds = mask_input_bounds(input, size, scale);
    if let Some(cached) = masks.get_mut(&id)
        && cached.key == key
    {
        if let Some(rect) = bounds {
            cached.bounds = rect;
        }
        return Some((cached.mask.clone(), cached.blur.clone()));
    }
    let old = masks.remove(&id).filter(|entry| entry.key.size == size);
    let (mut mask_tex, mut mid, mut blur) = if let Some(old) = old {
        (old.mask, Some(old.blur_mid), Some(old.blur))
    } else {
        let mask = match Offscreen::<GlesTexture>::create_buffer(
            gl,
            Fourcc::Abgr8888,
            Size::<i32, smithay::utils::Buffer>::from((size.w, size.h)),
        ) {
            Ok(t) => t,
            Err(err) => {
                if noisy {
                    warn!("layer glass mask: create_buffer failed: {err:?}");
                }
                return None;
            }
        };
        (mask, None, None)
    };
    let mut mask_bounds = bounds.unwrap_or_default();
    {
        let damage = [Rectangle::from_size(size)];
        let rendered = (|| -> Result<(), String> {
            let mut target = gl.bind(&mut mask_tex).map_err(|e| format!("bind: {e:?}"))?;
            let mut frame = gl
                .render(&mut target, size, Transform::Normal)
                .map_err(|e| format!("render: {e:?}"))?;
            let _ = frame.clear(Color32F::TRANSPARENT, &damage);
            draw_render_elements(&mut frame, 1.0, &elements, &damage)
                .map_err(|e| format!("draw: {e:?}"))?;
            // Kit reports the moving panel through its input region. Avoid
            // blocking the GPU to rediscover that rectangle, pixel by pixel.
            let total = (size.w.max(0) as usize) * (size.h.max(0) as usize);
            if bounds.is_none() && total > 0 && total <= 16_777_216 {
                let mut px = vec![0u8; total * 4];
                let _ = frame.with_context(|gl| unsafe {
                    gl.ReadPixels(
                        0,
                        0,
                        size.w,
                        size.h,
                        smithay::backend::renderer::gles::ffi::RGBA,
                        smithay::backend::renderer::gles::ffi::UNSIGNED_BYTE,
                        px.as_mut_ptr() as *mut std::ffi::c_void,
                    );
                });
                let w_row = size.w.max(1) as usize;
                let (mut minx, mut miny, mut maxx, mut maxy) =
                    (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
                for (i, a) in px.iter().skip(3).step_by(4).enumerate() {
                    if *a > 10 {
                        let x = (i % w_row) as i32;
                        // GL row 0 is the framebuffer bottom = logical bottom.
                        let y = size.h - 1 - (i / w_row) as i32;
                        minx = minx.min(x);
                        maxx = maxx.max(x);
                        miny = miny.min(y);
                        maxy = maxy.max(y);
                    }
                }
                if maxx >= minx {
                    mask_bounds = Rectangle::new(
                        Point::from((minx, miny)),
                        Size::from((maxx - minx + 1, maxy - miny + 1)),
                    );
                }
            }
            let _sync = frame.finish().map_err(|e| format!("finish: {e:?}"))?;
            Ok(())
        })();
        if let Err(err) = rendered {
            if noisy {
                warn!("layer glass mask: offscreen render failed: {err}");
            }
            return None;
        }
    }
    drop(elements);
    // Cache the distance transform with the surface commit. Its two axes
    // use exact texel offsets, independent of the wallpaper blur radius.
    use crate::backdrop::FilterPass::{DistanceX, DistanceY, SmoothX, SmoothY};
    let mut field = mask_tex.clone();
    for (i, pass) in [DistanceX, DistanceY, SmoothX, SmoothY]
        .into_iter()
        .enumerate()
    {
        let target = if i % 2 == 0 { &mut mid } else { &mut blur };
        field = crate::backdrop::blur_texture_pass(renderer, field, target, size, 0.0, pass)?;
    }
    let entry = LayerGlassMask {
        key,
        bounds: mask_bounds,
        mask: mask_tex.clone(),
        blur: field.clone(),
        blur_mid: mid?,
    };
    if masks.len() >= 64 {
        masks.clear();
    }
    masks.insert(id, entry);
    Some((mask_tex, field))
}
/// e27s01: execute one ext-image-copy capture whose source is an
/// output — same paths as screencopy, image-copy completion events.
fn execute_image_output<'a>(
    renderer: &mut UdevRenderer<'a>,
    elements: &'a [EswmRenderElements<UdevRenderer<'a>>],
    capture: &crate::image_capture::PendingImageCapture,
    mode_size: (u32, u32),
    overlay_cursor: bool,
    transform_normal: bool,
    dmabuf_format: Option<u32>,
) {
    if !transform_normal {
        crate::image_capture::fail_image_capture_constraints(capture);
        return;
    }
    let timestamp = smithay::utils::Clock::<smithay::utils::Monotonic>::new()
        .now()
        .into();
    match execute_buffer_capture(
        renderer,
        elements,
        mode_size,
        capture.geometry,
        overlay_cursor,
        dmabuf_format,
        &capture.buffer,
    ) {
        Ok(_) => crate::image_capture::complete_image_capture(capture, timestamp),
        Err(err) => {
            warn!("image capture failed: {err}");
            crate::image_capture::fail_image_capture_unknown(capture);
        }
    }
}

/// e27s01: execute one toplevel capture — render only that
/// window's surface tree (content, no decorations) into the
/// client buffer, dmabuf direct-draw or shm via the close-snapshot
/// capture texture.
fn execute_image_toplevel(
    renderer: &mut UdevRenderer<'_>,
    ws: &WlSurface,
    target_rect: wm::Rect,
    xdg_offset: (i32, i32),
    fill_scale: (f64, f64),
    capture: &crate::image_capture::PendingImageCapture,
) {
    let timestamp = smithay::utils::Clock::<smithay::utils::Monotonic>::new()
        .now()
        .into();
    match render_toplevel_capture(renderer, ws, target_rect, xdg_offset, fill_scale, capture) {
        Ok(()) => crate::image_capture::complete_image_capture(capture, timestamp),
        Err(err) => {
            warn!("image capture failed: {err}");
            crate::image_capture::fail_image_capture_unknown(capture);
        }
    }
}

fn render_toplevel_capture(
    renderer: &mut UdevRenderer<'_>,
    ws: &WlSurface,
    target_rect: wm::Rect,
    xdg_offset: (i32, i32),
    fill_scale: (f64, f64),
    capture: &crate::image_capture::PendingImageCapture,
) -> Result<(), String> {
    use smithay::backend::allocator::Buffer as _;
    use smithay::backend::renderer::Renderer as _;
    use smithay::backend::renderer::Texture as _;
    let geom = capture.geometry;
    if let Ok(dmabuf) = smithay::wayland::dmabuf::get_dmabuf(&capture.buffer) {
        if dmabuf.format().code as u32 != crate::image_capture::DMABUF_FORMAT_XRGB8888 {
            return Err(format!(
                "dmabuf format mismatch: buffer {:?}, announced XR24",
                dmabuf.format().code
            ));
        }
        let size = dmabuf.size();
        if size.w.max(0) as u32 != geom.width || size.h.max(0) as u32 != geom.height {
            return Err(format!(
                "dmabuf size mismatch: buffer {}x{}, announced {}x{}",
                size.w, size.h, geom.width, geom.height
            ));
        }
        let ox = -(xdg_offset.0 as f64 * fill_scale.0).round() as i32;
        let oy = -(xdg_offset.1 as f64 * fill_scale.1).round() as i32;
        let stretch = Scale {
            x: fill_scale.0,
            y: fill_scale.1,
        };
        let gl = renderer.gl_renderer();
        let tree_elements: Vec<WaylandSurfaceRenderElement<_>> =
            render_elements_from_surface_tree(gl, ws, (ox, oy), stretch, 1.0, Kind::Unspecified);
        if tree_elements.is_empty() {
            return Err("window has no surface elements".to_string());
        }
        let mut tex = gl
            .import_dmabuf(dmabuf, None)
            .map_err(|e| format!("dmabuf import: {e:?}"))?;
        let target_size = Size::<i32, Physical>::from((geom.width as i32, geom.height as i32));
        {
            let mut target = gl
                .bind(&mut tex)
                .map_err(|e| format!("dmabuf bind: {e:?}"))?;
            let mut frame = gl
                .render(&mut target, target_size, Transform::Normal)
                .map_err(|e| format!("dmabuf render: {e:?}"))?;
            let damage = [Rectangle::from_size(target_size)];
            frame
                .clear(Color32F::new(0.6, 0.6, 0.6, 1.0), &damage)
                .map_err(|e| format!("dmabuf clear: {e:?}"))?;
            draw_render_elements(&mut frame, 1.0, &tree_elements, &damage)
                .map_err(|e| format!("dmabuf draw: {e:?}"))?;
            let _sync_point = frame
                .finish()
                .map_err(|e| format!("dmabuf finish: {e:?}"))?;
        }
        return Ok(());
    }
    let tex = capture_window_texture(renderer, ws, target_rect, xdg_offset, fill_scale)
        .ok_or_else(|| "window capture texture unavailable".to_string())?;
    if tex.width() != geom.width || tex.height() != geom.height {
        return Err(format!(
            "capture texture size mismatch: {}x{}, announced {}x{}",
            tex.width(),
            tex.height(),
            geom.width,
            geom.height
        ));
    }
    let gl = renderer.gl_renderer();
    let region = Rectangle::<i32, smithay::utils::Buffer>::new(
        Point::from((0, 0)),
        Size::from((geom.width as i32, geom.height as i32)),
    );
    write_shm_from_texture(gl, &tex, region, &capture.buffer, geom)
}

fn capture_window_texture(
    renderer: &mut UdevRenderer<'_>,
    ws: &WlSurface,
    target_rect: wm::Rect,
    xdg_offset: (i32, i32),
    fill_scale: (f64, f64),
) -> Option<GlesTexture> {
    let w = target_rect.width.max(1) as i32;
    let h = target_rect.height.max(1) as i32;
    let buf_size: Size<i32, smithay::utils::Buffer> = Size::from((w, h));
    let phys_size: Size<i32, Physical> = Size::from((w, h));
    let ox = -(xdg_offset.0 as f64 * fill_scale.0).round() as i32;
    let oy = -(xdg_offset.1 as f64 * fill_scale.1).round() as i32;
    let stretch = Scale {
        x: fill_scale.0,
        y: fill_scale.1,
    };
    let gl = renderer.gl_renderer();
    let elements: Vec<WaylandSurfaceRenderElement<_>> =
        render_elements_from_surface_tree(gl, ws, (ox, oy), stretch, 1.0, Kind::Unspecified);
    if elements.is_empty() {
        return None;
    }
    let mut tex: GlesTexture =
        match Offscreen::<GlesTexture>::create_buffer(gl, Fourcc::Abgr8888, buf_size) {
            Ok(t) => t,
            Err(err) => {
                tracing::warn!("capture_window_texture: create_buffer failed: {err:?}");
                return None;
            }
        };
    let damage = [Rectangle::from_size(phys_size)];
    {
        let mut target = match gl.bind(&mut tex) {
            Ok(t) => t,
            Err(err) => {
                tracing::warn!("capture_window_texture: bind failed: {err:?}");
                return None;
            }
        };
        let mut frame = match gl.render(&mut target, phys_size, Transform::Normal) {
            Ok(f) => f,
            Err(err) => {
                tracing::warn!("capture_window_texture: render failed: {err:?}");
                return None;
            }
        };
        let _ = frame.clear(Color32F::TRANSPARENT, &damage);
        if let Err(err) = draw_render_elements(&mut frame, 1.0, &elements, &damage) {
            tracing::warn!("capture_window_texture: draw_render_elements failed: {err:?}");
            return None;
        }
        // BUG-2026-12-08-GAME-FREEZE: no fence wait here. The cached
        // texture is only ever sampled by later draws on this same GL
        // context, so submission order already guarantees completion
        // (same reasoning as the backdrop snapshot fn above). Waiting
        // blocked the main thread on the game's presentation fence —
        // a fence that signals only after a frame callback the
        // blocked compositor never sends. Deadlock, politely invited.
        let _sync_point = match frame.finish() {
            Ok(s) => s,
            Err(err) => {
                tracing::warn!("capture_window_texture: finish failed: {err:?}");
                return None;
            }
        };
    }
    Some(tex)
}

/// Window shaders use native pixel coordinates. Magnify the finished scene
/// once so a border doesn't bring its extended family along for the ride.
fn zoom_source(
    (width, height): (i32, i32),
    (x, y): (f64, f64),
    zoom: f64,
) -> Rectangle<f64, Logical> {
    let (w, h) = (width as f64, height as f64);
    let fraction = 1. / zoom;
    Rectangle::new(
        (
            x.clamp(0., w) * (1. - fraction),
            y.clamp(0., h) * (1. - fraction),
        )
            .into(),
        (w * fraction, h * fraction).into(),
    )
}

fn zoom_frame<'a>(
    renderer: &mut UdevRenderer<'a>,
    elements: &[EswmRenderElements<UdevRenderer<'a>>],
    cache: &mut Option<GlesTexture>,
    output: &Output,
    pointer: Point<f64, Logical>,
    zoom: f64,
    clear: Color32F,
) -> Result<SnapshotElement, String> {
    use smithay::backend::renderer::Texture as _;
    let mode = output.current_mode().ok_or("missing output mode")?;
    let size = output.current_transform().transform_size(mode.size);
    let scale = output.current_scale().fractional_scale();
    let pixels = Size::<i32, smithay::utils::Buffer>::from((size.w, size.h));
    if cache.as_ref().is_none_or(|t| t.size() != pixels) {
        *cache = Some(
            Offscreen::<GlesTexture>::create_buffer(
                renderer.gl_renderer(),
                Fourcc::Abgr8888,
                pixels,
            )
            .map_err(|e| format!("zoom texture: {e:?}"))?,
        );
    }
    let texture = cache.as_mut().unwrap();
    {
        let mut target = renderer
            .bind(texture)
            .map_err(|e| format!("zoom bind: {e:?}"))?;
        let mut frame = renderer
            .render(&mut target, size, Transform::Normal)
            .map_err(|e| format!("zoom render: {e:?}"))?;
        let damage = [Rectangle::from_size(size)];
        frame
            .clear(clear, &damage)
            .map_err(|e| format!("zoom clear: {e:?}"))?;
        draw_render_elements(&mut frame, scale, elements, &damage)
            .map_err(|e| format!("zoom draw: {e:?}"))?;
        let _sync = frame.finish().map_err(|e| format!("zoom finish: {e:?}"))?;
    }
    let local = pointer - output.current_location().to_f64();
    let src = zoom_source((size.w, size.h), (local.x * scale, local.y * scale), zoom);
    let buffer = TextureBuffer::from_texture(
        renderer.gl_renderer(),
        texture.clone(),
        1,
        Transform::Normal,
        None,
    );
    Ok(SnapshotElement {
        physical_size: Some(size),
        inner: TextureRenderElement::from_texture_buffer(
            (0., 0.),
            &buffer,
            None,
            Some(src),
            Some((size.w, size.h).into()),
            Kind::Unspecified,
        ),
    })
}

fn snapshot_render_element(
    renderer: &mut UdevRenderer<'_>,
    texture: &GlesTexture,
    dst: Rectangle<i32, Logical>,
    output_scale: f64,
    alpha: f32,
) -> SnapshotElement {
    let buffer = TextureBuffer::from_texture(
        renderer.gl_renderer(),
        texture.clone(),
        1,
        Transform::Normal,
        None,
    );
    SnapshotElement {
        physical_size: None,
        inner: TextureRenderElement::from_texture_buffer(
            (
                dst.loc.x as f64 * output_scale,
                dst.loc.y as f64 * output_scale,
            ),
            &buffer,
            Some(alpha),
            None,
            Some(dst.size),
            Kind::Unspecified,
        ),
    }
}

/// Push the resolved pointer/touchpad settings into one libinput
/// device (e21s01). Called at device-add and on every config reload
/// for every stored device, so the settings on a device are always
/// the settings in the config file — no replug required, hotplug
/// included. Every setter is capability-gated by its `Unsupported`
/// error: a mouse asked for tap settings just shrugs.
///
/// Returns whether the device is a touchpad (tap-capable), for logs.
fn apply_input_device(device: &mut LibinputDevice, config: &crate::lua_state::InputConfig) -> bool {
    use crate::lua_state::{AccelProfileSetting, ScrollMethodSetting, TapButtonMapSetting};
    use smithay::reexports::input::{
        AccelProfile, ClickMethod, ScrollButtonLockState, ScrollMethod, TapButtonMap,
    };

    let device_name = device.name().to_string();
    let pointer = crate::lua_state::resolve_pointer_for(config, &device_name);
    let touchpad = crate::lua_state::resolve_touchpad_for(config, &device_name);
    let is_touchpad = device.config_tap_finger_count() > 0;

    // Accel speed/profile resolve per device class (e21s01 follow-up):
    // touchpads take the touchpad resolvers, everything else the pointer
    // ones — a flat mouse must not flatten the pad (the pad is not a
    // mouse in a trench coat, no matter what `pointer.*` says). Pointer
    // sensitivity is only pushed when configured — until then a mouse
    // keeps its libinput default speed (today's mouse behavior).
    let device_accel_configured = config
        .devices
        .get(&device_name)
        .is_some_and(|ov| ov.accel_profile.is_some() || ov.force_no_accel.unwrap_or(false));
    if is_touchpad {
        let _ = device.config_accel_set_speed(touchpad.speed);
        let profile_configured = config.touchpad_accel_profile.is_some()
            || config.touchpad_force_no_accel.is_some()
            || config.pointer_accel_profile.is_some()
            || config.pointer_force_no_accel.unwrap_or(false)
            || device_accel_configured;
        if profile_configured {
            let profile = match touchpad.accel_profile {
                AccelProfileSetting::Flat => AccelProfile::Flat,
                AccelProfileSetting::Adaptive => AccelProfile::Adaptive,
            };
            let _ = device.config_accel_set_profile(profile);
        }
    } else {
        if let Some(speed) = pointer.sensitivity {
            let _ = device.config_accel_set_speed(speed);
        }
        if config.pointer_accel_profile.is_some()
            || config.pointer_force_no_accel.unwrap_or(false)
            || device_accel_configured
        {
            let profile = match pointer.accel_profile {
                AccelProfileSetting::Flat => AccelProfile::Flat,
                AccelProfileSetting::Adaptive => AccelProfile::Adaptive,
            };
            let _ = device.config_accel_set_profile(profile);
        }
    }
    if device.config_left_handed_is_available() {
        let _ = device.config_left_handed_set(pointer.left_handed);
    }

    if is_touchpad {
        let _ = device.config_tap_set_enabled(touchpad.tap);
        let _ = device.config_tap_set_drag_enabled(touchpad.tap_drag);
        let _ = device.config_tap_set_drag_lock_enabled(touchpad.drag_lock);
        let _ = device.config_dwt_set_enabled(touchpad.disable_while_typing);
        let _ = device.config_scroll_set_method(match touchpad.scroll_method {
            ScrollMethodSetting::TwoFinger => ScrollMethod::TwoFinger,
            ScrollMethodSetting::Edge => ScrollMethod::Edge,
            ScrollMethodSetting::OnButtonDown => ScrollMethod::OnButtonDown,
            ScrollMethodSetting::NoScroll => ScrollMethod::NoScroll,
        });
        if let Some(button) = touchpad.scroll_button {
            let _ = device.config_scroll_set_button(button as u32);
        }
        let _ = device.config_scroll_set_button_lock(if touchpad.scroll_button_lock {
            ScrollButtonLockState::Enabled
        } else {
            ScrollButtonLockState::Disabled
        });
        if touchpad.clickfinger {
            let _ = device.config_click_set_method(ClickMethod::Clickfinger);
        }
        if let Some(map) = touchpad.tap_button_map {
            let _ = device.config_tap_set_button_map(match map {
                TapButtonMapSetting::LeftRightMiddle => TapButtonMap::LeftRightMiddle,
                TapButtonMapSetting::LeftMiddleRight => TapButtonMap::LeftMiddleRight,
            });
        }
        if device.config_middle_emulation_is_available() {
            let _ = device.config_middle_emulation_set_enabled(touchpad.middle_emulation);
        }
        if device.config_scroll_has_natural_scroll() {
            let _ = device.config_scroll_set_natural_scroll_enabled(touchpad.natural_scroll);
        }
        // Touchpad accel speed/profile were applied above with the
        // pointer-class settings (class split, e21s01 follow-up).
    } else {
        if device.config_middle_emulation_is_available() {
            let _ = device.config_middle_emulation_set_enabled(pointer.middle_emulation);
        }
        if device.config_scroll_has_natural_scroll() {
            let _ = device.config_scroll_set_natural_scroll_enabled(pointer.natural_scroll);
        }
    }
    is_touchpad
}

/// e21s03: scale a continuous axis amount by a scroll factor. The
/// resolver already degrades bad factors to 1.0; belt-and-braces
/// here too — a NaN factor must never turn scrolling into parkour.
pub(crate) fn scaled_axis_amount(amount: f64, factor: f64) -> f64 {
    let factor = if factor.is_finite() && factor >= 0.0 {
        factor
    } else {
        1.0
    };
    if amount.is_finite() {
        amount * factor
    } else {
        amount
    }
}

/// e21s03: flip touchpad motion deltas along the flagged axes.
pub(crate) fn flipped_motion_delta(delta: (f64, f64), flip_x: bool, flip_y: bool) -> (f64, f64) {
    (
        if flip_x { -delta.0 } else { delta.0 },
        if flip_y { -delta.1 } else { delta.1 },
    )
}

/// e29s01: a resolved touchpad gesture — finger count rides
/// along in `GestureTracker::finish`, the kind is the verdict.
/// Swipe directions name the fingers' travel (left = dx shrinks),
/// matching the Hyprland/Tacit workspace-swipe convention.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GestureKind {
    Swipe,
    Horizontal,
    Vertical,
    Pinch,
    SwipeUp,
    SwipeDown,
    SwipeLeft,
    SwipeRight,
    PinchIn,
    PinchOut,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum GestureSeqKind {
    Swipe,
    Pinch,
}

/// e29s01: pinch scale bands (absolute scale vs begin). Named
/// constants, calibrated with the swipe threshold in e29s02 UAT.
pub(crate) const PINCH_IN_SCALE_MAX: f64 = 0.85;
pub(crate) const PINCH_OUT_SCALE_MIN: f64 = 1.18;

/// e29s01: fallback swipe threshold in libinput delta units,
/// used until `gestures.swipe_threshold` config lands (e29s02)
/// and the operator UAT pins a real-pad default.
pub(crate) const DEFAULT_SWIPE_THRESHOLD: f64 = 100.0;

/// e29s01: resolve accumulated swipe totals. Direction comes
/// from the dominant axis by totals, not first movement —
/// a swipe up that set off a little sideways is still up
/// (Tacit's lesson, tacit general.lua swipeVerb). Cancelled,
/// non-finite, or sub-threshold brushes resolve to nothing.
pub(crate) fn resolve_swipe_kind(
    dx: f64,
    dy: f64,
    cancelled: bool,
    threshold: f64,
) -> Option<GestureKind> {
    if cancelled || !dx.is_finite() || !dy.is_finite() {
        return None;
    }
    let threshold = if threshold.is_finite() && threshold >= 0.0 {
        threshold
    } else {
        DEFAULT_SWIPE_THRESHOLD
    };
    if dy.abs() >= dx.abs() {
        if dy.abs() < threshold {
            None
        } else if dy < 0.0 {
            Some(GestureKind::SwipeUp)
        } else {
            Some(GestureKind::SwipeDown)
        }
    } else if dx.abs() < threshold {
        None
    } else if dx < 0.0 {
        Some(GestureKind::SwipeLeft)
    } else {
        Some(GestureKind::SwipeRight)
    }
}

/// e29s01: resolve a pinch by its final absolute scale.
pub(crate) fn resolve_pinch_kind(scale: f64, cancelled: bool) -> Option<GestureKind> {
    if cancelled || !scale.is_finite() {
        return None;
    }
    if scale <= PINCH_IN_SCALE_MAX {
        Some(GestureKind::PinchIn)
    } else if scale >= PINCH_OUT_SCALE_MIN {
        Some(GestureKind::PinchOut)
    } else {
        None
    }
}

/// e29s01: one in-flight swipe/pinch sequence. `consumed` is
/// decided at begin (e29s02: a bind claims this finger count);
/// consumed sequences resolve for dispatch and never forward.
#[derive(Debug, Clone)]
pub(crate) struct GestureTracker {
    pub(crate) kind: GestureSeqKind,
    pub(crate) fingers: u32,
    pub(crate) dx: f64,
    pub(crate) dy: f64,
    pub(crate) scale: f64,
    pub(crate) consumed: bool,
}

impl GestureTracker {
    pub(crate) fn swipe(fingers: u32) -> Self {
        Self {
            kind: GestureSeqKind::Swipe,
            fingers,
            dx: 0.0,
            dy: 0.0,
            scale: 1.0,
            consumed: false,
        }
    }

    pub(crate) fn pinch(fingers: u32) -> Self {
        Self {
            kind: GestureSeqKind::Pinch,
            fingers,
            dx: 0.0,
            dy: 0.0,
            scale: 1.0,
            consumed: false,
        }
    }

    pub(crate) fn add_swipe(&mut self, dx: f64, dy: f64) {
        self.dx += dx;
        self.dy += dy;
    }

    pub(crate) fn set_pinch_scale(&mut self, scale: f64) {
        self.scale = scale;
    }

    pub(crate) fn finish(
        &self,
        cancelled: bool,
        swipe_threshold: f64,
    ) -> Option<(u32, GestureKind)> {
        let kind = match self.kind {
            GestureSeqKind::Swipe => {
                resolve_swipe_kind(self.dx, self.dy, cancelled, swipe_threshold)?
            }
            GestureSeqKind::Pinch => resolve_pinch_kind(self.scale, cancelled)?,
        };
        Some((self.fingers, kind))
    }
}

/// e23s01: where a locked pointer warps back to between motion
/// events — client hint first, then region center, then stay put.
pub(crate) fn lock_warp_point(
    hint: Option<Point<f64, Logical>>,
    region_center: Option<Point<f64, Logical>>,
    current: Point<f64, Logical>,
) -> Point<f64, Logical> {
    hint.or(region_center).unwrap_or(current)
}

/// e23s01: clamp a screen-space point into a confined region.
pub(crate) fn clamp_point_to_region(
    location: Point<f64, Logical>,
    region: Rectangle<f64, Logical>,
) -> Point<f64, Logical> {
    Point::from((
        location.x.clamp(region.loc.x, region.loc.x + region.size.w),
        location.y.clamp(region.loc.y, region.loc.y + region.size.h),
    ))
}

/// BUG-2026-12-08: minimum interval between close-snapshot captures
/// and backdrop-snapshot refreshes. Both paths render offscreen and
/// fence-wait; at gameplay commit rates that is a stall per frame.
pub(crate) const CAPTURE_INTERVAL: Duration = Duration::from_millis(100);

pub(crate) fn window_capture_due(
    last: Option<Instant>,
    now: Instant,
    size_changed: bool,
    commit_changed: bool,
) -> bool {
    if size_changed {
        return true;
    }
    match last {
        None => true,
        Some(last) => commit_changed && now.duration_since(last) >= CAPTURE_INTERVAL,
    }
}

/// BUG-2026-12-08-GAME-FREEZE: fullscreen windows never get a close
/// snapshot captured. A 1080p offscreen re-render every 100 ms buys
/// a fade nobody sees mid-game — and fullscreen is precisely the
/// workload whose presentation fence the capture used to deadlock on.
pub(crate) fn close_capture_wanted(fullscreen: bool, due: bool) -> bool {
    due && !fullscreen
}

pub(crate) fn backdrop_refresh_due(last: Option<Instant>, now: Instant) -> bool {
    match last {
        None => true,
        Some(last) => now.duration_since(last) >= CAPTURE_INTERVAL,
    }
}

/// Throttled backdrop refresh is frozen while a presence animation runs:
/// the snapshot key embeds animating render positions, so refreshing
/// mid-flight re-freezes the frost every 100 ms under a fade that moves
/// every frame — a slideshow pretending to be a blur. Holding the last
/// settled snapshot until the animation ends keeps the frost still and
/// lets the window fade over it like a grown-up.
pub(crate) fn backdrop_refresh_allowed(due: bool, _animations_live: bool) -> bool {
    // Animated geometry changes the backdrop key. Do not hold an old
    // snapshot until the animation ends: that makes the blur visibly jump
    // when moving content passes behind it.
    due
}

/// BUG-2026-12-08: probe a surface buffer's dmabuf import once.
/// Bad buffers are remembered per (surface, buffer) so the render
/// loop skips the surface instead of retrying a doomed import (and
/// its error log) every frame. SHM buffers never probe-fail here.
/// BUG-2026-12-08-GAME-FREEZE follow-up: probe each dmabuf buffer
/// exactly once, good or bad. Re-importing known-good buffers every
/// frame (our probe plus smithay's own import) at gameplay commit
/// rates is churn the main thread cannot afford.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum DmabufProbe {
    Probe,
    SkipGood,
    SkipBad,
}

pub(crate) fn dmabuf_probe_decision(good: bool, bad: bool, backoff_active: bool) -> DmabufProbe {
    if bad || backoff_active {
        DmabufProbe::SkipBad
    } else if good {
        DmabufProbe::SkipGood
    } else {
        DmabufProbe::Probe
    }
}

/// BUG-2026-12-10-HELIUM-DMABUF-IMPORT: consecutive import failures
/// before a surface's probes back off, and how long the cooldown
/// lasts. Bounded attempts beat per-buffer retry storms.
const BACKOFF_FAILURE_THRESHOLD: u32 = 3;
const BACKOFF_COOLDOWN: Duration = Duration::from_secs(5);
const DMABUF_SIGNATURE_CAP: usize = 256;

fn probe_backoff_until(failures: u32, now: Instant) -> Option<Instant> {
    if failures >= BACKOFF_FAILURE_THRESHOLD {
        Some(now + BACKOFF_COOLDOWN)
    } else {
        None
    }
}

/// FIFO-bounded push: evict only the oldest entries past the cap.
/// (Wholesale clears re-arm probe storms — that was the Helium bug.)
fn push_bounded<T>(deque: &mut std::collections::VecDeque<T>, item: T, cap: usize) {
    deque.push_back(item);
    while deque.len() > cap {
        deque.pop_front();
    }
}

/// Identity of a dmabuf import attempt that matters: surface +
/// format/modifier/size + validated node. Buffer ObjectIds rotate
/// every frame on video clients; signatures do not, so one verdict
/// per signature ends the re-probe churn. The node is part of the
/// key so a later buffer of the same shape but a different device
/// cannot inherit an earlier verdict.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct DmabufSignature {
    pub surface: ObjectId,
    pub code: u32,
    pub modifier: u64,
    pub width: i32,
    pub height: i32,
    pub node: Option<DrmNode>,
}

impl DmabufSignature {
    fn from_dmabuf(surface: ObjectId, dmabuf: &Dmabuf) -> Self {
        use smithay::backend::allocator::Buffer as _;
        let format = dmabuf.format();
        let size = dmabuf.size();
        Self {
            surface,
            code: format.code as u32,
            modifier: u64::from(format.modifier),
            width: size.w,
            height: size.h,
            node: dmabuf.node(),
        }
    }
}

#[derive(Default)]
pub(crate) struct DmabufProbeState {
    /// Buffer objects the probe already imported into surface state
    /// (round 9): prep reuses those textures, so re-import is skipped.
    /// FIFO-capped; stale ids evict harmlessly (probe re-imports once).
    probed_buffers: std::collections::VecDeque<ObjectId>,
    bad_signatures: std::collections::VecDeque<DmabufSignature>,
    surface_failures: std::collections::HashMap<ObjectId, u32>,
    backoff_until: std::collections::HashMap<ObjectId, Instant>,
}

impl DmabufProbeState {
    fn retain_live(&mut self, live: &[ObjectId]) {
        // probed_buffers is FIFO-capped by insertion, not surface —
        // dead ids just waste cap slots until evicted.
        self.bad_signatures.retain(|s| live.contains(&s.surface));
        self.surface_failures.retain(|id, _| live.contains(id));
        self.backoff_until.retain(|id, _| live.contains(id));
    }
}

fn surface_buffer_import_bad(
    renderer: &mut UdevRenderer<'_>,
    probe: &mut DmabufProbeState,
    surface: &WlSurface,
) -> bool {
    // BUG-2026-12-11-VIDEO-LAG-LOOP-CHURN (15:32Z retest): walk the WHOLE
    // tree, not just the top surface. Chromium paints video into a
    // subsurface; probing only the top buffer seeded the node hint on the
    // wrong dmabuf, so smithay prep imported the video dmabuf on the
    // render GPU first (BAD_MATCH + stall per frame, RSS churn) even
    // though the probe itself succeeded. Seeding every dmabuf in the
    // tree sends prep straight to the source GPU — and a cache miss
    // here still bounds genuinely unimportable buffers via signature.
    //
    // Collect first, probe after: smithay's map_tree holds each
    // surface's lock across the processor callback, and the per-surface
    // probe re-locks via with_renderer_surface_state — probing inside
    // the walk deadlocks the compositor on the first window render
    // (15:38Z freeze). Cloning handles inside the walk is lock-free.
    let mut tree: Vec<WlSurface> = Vec::new();
    smithay::wayland::compositor::with_surface_tree_downward(
        surface,
        (),
        |_, _, _| smithay::wayland::compositor::TraversalAction::DoChildren(()),
        |surf, _, _| tree.push(surf.clone()),
        |_, _, _| true,
    );
    tree.iter()
        .any(|surf| dmabuf_import_bad_for_surface(renderer, probe, surf))
}

fn dmabuf_import_bad_for_surface(
    renderer: &mut UdevRenderer<'_>,
    probe: &mut DmabufProbeState,
    surface: &WlSurface,
) -> bool {
    let Some(Some(buffer)) =
        smithay::backend::renderer::utils::with_renderer_surface_state(surface, |state| {
            state.buffer().cloned()
        })
    else {
        return false;
    };
    // SHM buffers never probe-fail here; only dmabuf buffers probe.
    let Ok(dmabuf) = smithay::wayland::dmabuf::get_dmabuf(&buffer) else {
        return false;
    };
    let signature = DmabufSignature::from_dmabuf(surface.id(), dmabuf);
    let now = Instant::now();
    let backoff_active = probe
        .backoff_until
        .get(&surface.id())
        .is_some_and(|until| now < *until);
    // "Good" now means THIS buffer object was already imported into
    // surface state by an earlier probe — not merely that some earlier
    // buffer with the same signature imported once (round 9: that
    // shortcut left prep to re-import, and fail, on every new buffer).
    match dmabuf_probe_decision(
        probe.probed_buffers.contains(&buffer.id()),
        probe.bad_signatures.contains(&signature),
        backoff_active,
    ) {
        DmabufProbe::SkipBad => return true,
        DmabufProbe::SkipGood => return false,
        DmabufProbe::Probe => {}
    }
    let started = Instant::now();
    // Game-launch hang RCA: same deal as the trial log — announce the
    // import before making it, so a block here is attributable.
    info!(
        surface = ?surface.id(),
        buffer = ?buffer.id(),
        node = ?dmabuf.node(),
        "dmabuf probe start"
    );
    // Round 9: import through the surface (import_buffer) so a success
    // lands a render-ready texture in the surface state and prep reuses
    // it. The old import_dmabuf probe discarded its texture, so prep
    // re-imported with damage and failed every frame (the storm) while
    // the probe's own copy reported ok. Empty damage keeps the copy
    // full-frame, like the old probe.
    let imported = smithay::wayland::compositor::with_states(surface, |states| {
        renderer.import_buffer(&buffer, Some(states), &[])
    });
    match imported {
        Some(Ok(_)) => {
            let ms = started.elapsed().as_millis();
            if ms > 5 {
                tracing::warn!(
                    "slow dmabuf probe: {ms} ms surface={:?} buffer={:?}",
                    surface.id(),
                    buffer.id()
                );
            }
            push_bounded(&mut probe.probed_buffers, buffer.id(), DMABUF_SIGNATURE_CAP);
            probe.surface_failures.remove(&surface.id());
            probe.backoff_until.remove(&surface.id());
            false
        }
        // None = renderer does not know this buffer type; treat it as
        // bad too, so prep cannot storm on it every frame either.
        Some(Err(_)) | None => {
            tracing::warn!(
                "dmabuf import failed for surface {:?} buffer {:?} format {:#010x} modifier {:#x} {}x{} node_after={:?}; skipping surface",
                surface.id(),
                buffer.id(),
                signature.code,
                signature.modifier,
                signature.width,
                signature.height,
                dmabuf.node()
            );
            push_bounded(&mut probe.bad_signatures, signature, DMABUF_SIGNATURE_CAP);
            let failures = probe.surface_failures.entry(surface.id()).or_insert(0);
            *failures += 1;
            if let Some(until) = probe_backoff_until(*failures, now) {
                probe.backoff_until.insert(surface.id(), until);
            }
            true
        }
    }
}

/// e22s04: the backdrop element's alpha when self-sampling — the
/// complement of the own-content share. Out-of-range clamps; NaN
/// means "no self-sample" (full backdrop), never a NaN alpha.
pub(crate) fn backdrop_alpha_for_self_sample(self_sample: f32) -> f32 {
    if self_sample.is_finite() {
        1.0 - self_sample.clamp(0.0, 1.0)
    } else {
        1.0
    }
}

/// E22 layer glass clip: the exclusive-zone band of a layer surface
/// (e.g. rune-bar's 36px strip inside its full-height surface).
/// Meaningful only for single-edge anchors (optionally with both
/// perpendicular edges); anything else frosts the whole rect.
pub(crate) fn layer_glass_rect(
    geom: wm::Rect,
    anchor: smithay::wayland::shell::wlr_layer::Anchor,
    exclusive_zone: u32,
) -> wm::Rect {
    use smithay::wayland::shell::wlr_layer::Anchor;
    if exclusive_zone == 0 {
        return geom;
    }
    let top = anchor.contains(Anchor::TOP);
    let bottom = anchor.contains(Anchor::BOTTOM);
    let left = anchor.contains(Anchor::LEFT);
    let right = anchor.contains(Anchor::RIGHT);
    let mut out = geom;
    if top && !bottom && left == right {
        out.height = exclusive_zone.min(geom.height);
    } else if bottom && !top && left == right {
        out.height = exclusive_zone.min(geom.height);
        out.y = geom.y + geom.height as i32 - out.height as i32;
    } else if left && !right && top == bottom {
        out.width = exclusive_zone.min(geom.width);
    } else if right && !left && top == bottom {
        out.width = exclusive_zone.min(geom.width);
        out.x = geom.x + geom.width as i32 - out.width as i32;
    }
    out
}

/// BUG-2026-12-08-LAYER-GLASS-FULLSCREEN: layer glass paints an opaque
/// snapshot quad the size of the glass rect. For a fullscreen
/// transparent host panel (all-edge anchors, no exclusive zone — e.g.
/// Ambxst's unified panel, whose visible content is only bar/notch/
/// dock strips floating in a sea of transparency) that quad becomes a
/// stale refracted lens over the whole output: every window underneath
/// vanishes and the desktop looks frozen. Bars/docks with a reserved
/// strip are fine; host panels are not — a panel that big draws its own
/// backdrop or none at all.
pub(crate) fn layer_glass_is_fullscreen(
    anchor: smithay::wayland::shell::wlr_layer::Anchor,
    exclusive_zone: u32,
    glass_rect: wm::Rect,
    output: wm::Rect,
) -> bool {
    use smithay::wayland::shell::wlr_layer::Anchor;
    let all_edges = anchor.contains(Anchor::TOP)
        && anchor.contains(Anchor::BOTTOM)
        && anchor.contains(Anchor::LEFT)
        && anchor.contains(Anchor::RIGHT);
    if exclusive_zone == 0 && all_edges {
        return true;
    }
    // Belt and braces: whatever the anchors claim, a rect that covers
    // the whole output would frost over every window below the band.
    glass_rect.x <= output.x
        && glass_rect.y <= output.y
        && glass_rect.x as i64 + glass_rect.width as i64 >= output.x as i64 + output.width as i64
        && glass_rect.y as i64 + glass_rect.height as i64 >= output.y as i64 + output.height as i64
}

/// BUG-2026-12-07-GLASS-XRAY-LOOK: ids of windows *below* `target`
/// in stack order (top-first slice) whose titlebar-expanded rects
/// overlap the target's. Only those windows can show through its
/// glass, so only those belong in its private backdrop.
pub(crate) fn overlapping_below_windows(
    stack: &[(wm::WindowId, wm::Rect)],
    target: wm::WindowId,
    titlebar_height: u32,
) -> Vec<wm::WindowId> {
    let Some(pos) = stack.iter().position(|(id, _)| *id == target) else {
        return Vec::new();
    };
    let expanded = |rect: wm::Rect| {
        let tb = titlebar_height as i32;
        (
            rect.x,
            rect.y - tb,
            rect.x + rect.width as i32,
            rect.y + rect.height as i32,
        )
    };
    let (tx0, ty0, tx1, ty1) = expanded(stack[pos].1);
    stack[pos + 1..]
        .iter()
        .filter_map(|(id, rect)| {
            let (x0, y0, x1, y1) = expanded(*rect);
            (x0 < tx1 && tx0 < x1 && y0 < ty1 && ty0 < y1).then_some(*id)
        })
        .collect()
}

/// Multiply an RGBA color's alpha channel by `alpha`, so an animated window's
/// border, titlebar and glyphs fade with its client surface instead of looking
/// like a picture frame left behind by a fleeing painting.
/// e18s01: the alpha a window surface (and its shadow) renders at —
/// presence-animation alpha composed with the active/inactive opacity
/// for its focus state. Decorations keep presence alpha alone so the
/// focus cue (border color) stays readable on a dimmed window.
/// e19s03t4: the client's own alpha modifier multiplies in as one more
/// clamped factor — precedence stated once, here, so no call site can
/// invent its own order of operations.
fn window_surface_alpha(
    presence_alpha: f32,
    focused: bool,
    active_opacity: f32,
    inactive_opacity: f32,
    alpha_modifier: f32,
) -> f32 {
    let presence = if presence_alpha.is_finite() {
        presence_alpha.clamp(0.0, 1.0)
    } else {
        1.0
    };
    let clamp01 = |value: f32| {
        if value.is_finite() {
            value.clamp(0.0, 1.0)
        } else {
            1.0
        }
    };
    let focus_factor = if focused {
        clamp01(active_opacity)
    } else {
        clamp01(inactive_opacity)
    };
    presence * focus_factor * clamp01(alpha_modifier)
}

/// e19s03t4: client-requested alpha multiplier for a window's surface.
/// Unset means 1.0 exactly — clients that never bind the protocol
/// render precisely as before, which is rather the point of identity.
fn surface_alpha_modifier(surface: &WlSurface) -> f32 {
    smithay::wayland::compositor::with_states(surface, |states| {
        states
            .cached_state
            .get::<smithay::wayland::alpha_modifier::AlphaModifierSurfaceCachedState>()
            .current()
            .multiplier_f32()
            .unwrap_or(1.0)
    })
}

fn with_alpha(color: [u8; 4], alpha: f32) -> [u8; 4] {
    let alpha = if alpha.is_finite() {
        alpha.clamp(0.0, 1.0)
    } else {
        1.0
    };
    let value = (color[3] as f32 * alpha).round().clamp(0.0, 255.0) as u8;
    [color[0], color[1], color[2], value]
}

/// e20s01 operator correction: titlebars are flat and completely
/// opaque — a configured translucent titlebar colour is ignored in
/// steady state (a bar you can see through is a name tag made of
/// fog). Presence-animation alpha still folds in above the forced
/// 255, so open/close fades keep their manners. One helper covers
/// the flat fill, the glyph ink, and the clone's element alpha.
fn opaque_titlebar_color(color: [u8; 4], presence_alpha: f32) -> [u8; 4] {
    with_alpha([color[0], color[1], color[2], 255], presence_alpha)
}

fn render_timer_delay(redraw_needed: bool, _frame_duration: Duration) -> Option<Duration> {
    // Paint as soon as the vblank frees the output. The old 0.6-frame client
    // head start assumes a repaint under ~2ms; ours is ~15ms, so waiting meant
    // missing every second vblank and visibly skipping frames.
    redraw_needed.then_some(Duration::ZERO)
}

fn texture_cleanup_due(last: Option<Instant>, now: Instant) -> bool {
    last.is_none_or(|last| now.duration_since(last) >= GPU_TEXTURE_CLEANUP_INTERVAL)
}

// One frame in flight per output. Rendering while a flip is pending just
// queues work the panel cannot present — that was the 147fps stutter bug.
// Pattern cross-checked against Hyprland's m_pendingFrame and cosmic-comp's
// QueueState::WaitingForVBlank { redraw_needed }.
fn should_render(redraw_needed: bool, frame_in_flight: bool) -> bool {
    redraw_needed && !frame_in_flight
}

/// BUG-2026-12-11-VIDEO-LAG-LOOP-CHURN: may the main loop attempt a paint
/// this wake? While a flip is in flight the vblank timer paints instead;
/// only a watchdog clear (stuck flip) re-opens the gate immediately.
fn loop_paint_gate(redraw_needed: bool, frame_in_flight: bool, watchdog_cleared: bool) -> bool {
    redraw_needed && (!frame_in_flight || watchdog_cleared)
}

/// BUG-2026-12-11: arm the flip wake timer only when none is pending —
/// one bounded source at a time, not one per loop wake.
fn flip_wake_arm_due(armed: bool) -> bool {
    !armed
}

/// Log render cost every ~5s at INFO so release runs are measurable without
/// debug logging inflating the numbers (debug adds ~40 lines per frame).
fn render_stats_tick(u: &mut UdevData) {
    let now = Instant::now();
    let since = *u.stats.since.get_or_insert(now);
    if now.duration_since(since) < Duration::from_secs(5) {
        return;
    }
    let s = &mut u.stats;
    if s.frames > 0 || s.deferred > 0 || s.empty > 0 {
        let n = s.frames.max(1) as f64;
        info!(
            "render stats: {} frames, {:.1} avg ms (max {:.1}, {} slow), prep {:.1}, queue {:.1} ({} err), {} commits, late max {:.0} ms, input max {:.0} ms, gap max {:.0} ms, flip max {:.0} ms, {} deferred, {} empty",
            s.frames,
            s.ms / n,
            s.max_ms,
            s.slow,
            s.prep_ms / n,
            s.queue_ms / n,
            s.queue_err,
            s.commits,
            s.lat_max_ms,
            s.input_max_ms,
            s.max_gap_ms,
            s.flip_max_ms,
            s.deferred,
            s.empty
        );
    }
    *s = RenderStats {
        since: Some(now),
        ..RenderStats::default()
    };
}

// (render_now, keep_pending): a deferred redraw must survive the in-flight
// window, otherwise the commit is silently dropped (Hyprland learned this the
// hard way — see its "pending damage must keep the frame alive" comment).
#[cfg_attr(not(test), allow(dead_code))] // exercised by the redraw tests
fn next_redraw_state(redraw_needed: bool, frame_in_flight: bool) -> (bool, bool) {
    if should_render(redraw_needed, frame_in_flight) {
        (true, false)
    } else {
        (false, redraw_needed && frame_in_flight)
    }
}

/// What one render attempt achieved. Decides whether the pending redraw request
/// is satisfied and whether a retry timer is worth arming.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FrameOutcome {
    /// The frame reached the scanout.
    Presented,
    /// Nothing changed: the current scanout already shows this content.
    NothingToDo,
    /// A real failure (no free slot, device busy): retry on a timer.
    Retry,
}

impl FrameOutcome {
    /// True when the pending redraw request is done and must be cleared.
    fn satisfied(self) -> bool {
        !matches!(self, FrameOutcome::Retry)
    }
}

/// Refresh period for a mode, in ms. Used only to describe pacing in logs: the
/// real pacing is the one-frame-in-flight gate, which cannot outrun the panel.
fn callback_min_gap_ms(refresh_mhz: u32) -> u32 {
    // One refresh period. The old hard 33ms gave every callback-driven client
    // exactly every second frame on a 60Hz panel — i.e. visible frame skipping.
    // It was the compositor holding up a "no running by the pool" sign at 120Hz.
    if refresh_mhz == 0 {
        return 16;
    }
    (1_000_000 / refresh_mhz).max(1)
}

/// Pure, panic-safe dock segment geometry. Inset 1px on each side/top so the
/// base bar shows as separators; saturating on negative/tiny sizes.
fn dock_inner_size(w: i32, dock_h: i32) -> (usize, usize) {
    (
        w.saturating_sub(2).max(0) as usize,
        dock_h.saturating_sub(1).max(0) as usize,
    )
}

/// Glyph placement within a dock segment, computed without underflow. A scale
/// of 0 means no glyph is drawn (segment too small), which the renderer skips.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DockSegmentLayout {
    scale: usize,
    glyph_width: usize,
    glyph_height: usize,
    offset_x: usize,
    offset_y: usize,
}

fn dock_segment_layout(seg_w_in: usize, seg_h: usize) -> DockSegmentLayout {
    let scale = (seg_w_in / 5).min(seg_h.saturating_sub(2) / 7).min(3);
    let glyph_width = 5 * scale;
    let glyph_height = 7 * scale;
    DockSegmentLayout {
        scale,
        glyph_width,
        glyph_height,
        offset_x: seg_w_in.saturating_sub(glyph_width) / 2,
        offset_y: seg_h.saturating_sub(glyph_height) / 2,
    }
}

/// A lost GPU context is fatal: no frames can ever be presented again. e08s01t6
/// turns the old panic into one clear error log and a clean status-1 exit.
fn exit_on_context_lost(err: &dyn std::fmt::Display) -> ! {
    error!("GPU context lost: {err}; exiting so the session can recover");
    std::process::exit(1)
}

/// Index of the preferred DRM mode, or the first mode, or `None` when a
/// connector reports no modes at all. e08s01t4: indexing `modes()[0]` on an
/// empty list used to panic during connector setup.
fn preferred_mode_index(len: usize, is_preferred: impl Fn(usize) -> bool) -> Option<usize> {
    if len == 0 {
        return None;
    }
    Some((0..len).find(|&i| is_preferred(i)).unwrap_or(0))
}

/// Bind the Wayland display at most once across all candidate GPUs.
///
/// Smithay's `EGLBufferReader` is a process-wide singleton. A second
/// successful `bind_wl_display` warns and silently replaces the first
/// (smithay 0.7.0 `display.rs:857-864`), so binding one display per GPU is a
/// compositor wearing two hats and getting a stern letter from smithay about
/// it. Keep trying while binds fail, stop at the first success, and keep every
/// renderer-capable node in the usable set for dmabuf format advertising.
///
/// Reason for depth: hides the singleton rule behind one call so the DRM setup
/// loop cannot accidentally bind twice.
fn bind_wl_display_once<T: Copy>(nodes: &[T], mut bind: impl FnMut(T) -> bool) -> Vec<T> {
    let mut usable = Vec::with_capacity(nodes.len());
    let mut bound = false;
    for &node in nodes {
        let ok = if bound { true } else { bind(node) };
        if ok {
            bound = true;
            usable.push(node);
        }
    }
    usable
}

/// Pick the GPU whose formats the dmabuf global advertises.
///
/// It must be the GPU that scans out: clients allocate on the advertised
/// device, and any other choice means their buffers cross GPUs (or fall into
/// smithay's cpu-copy path) on every single frame. `bind_wl_display` is *not* a
/// good signal here — Mesa exposes EGL_WL_bind_wayland_display only on Wayland
/// platform displays, so it fails on the Intel GBM display that actually drives
/// the panel while succeeding on the idle NVIDIA one.
/// The render node of a GPU, falling back to the node itself when the
/// GPU has no render node path. GpuManager devices, dmabuf format
/// tables, and node hints must all speak Render nodes: a Primary node
/// never equals the Render node of the same GPU (derived PartialEq
/// over {dev, ty}, and the dev numbers differ too).
fn render_node_of(node: DrmNode) -> DrmNode {
    node.node_with_type(NodeType::Render)
        .and_then(Result::ok)
        .unwrap_or(node)
}

fn choose_dmabuf_gpu(scanout: Option<DrmNode>, hw_accel: &[DrmNode], fallback: DrmNode) -> DrmNode {
    scanout
        .or_else(|| hw_accel.first().copied())
        .unwrap_or(fallback)
}

/// BUG-2026-12-11-VIDEO-LAG-LOOP-CHURN: import candidates in preference
/// order. The scanout render device first (same-device import, no copy),
/// then every other render node as a fallback for clients that ignored
/// the advertised device. Duplicates are dropped, order is preserved.
fn dmabuf_import_candidates<N: Copy + PartialEq>(
    primary: N,
    others: impl IntoIterator<Item = N>,
) -> Vec<N> {
    let mut candidates = vec![primary];
    for node in others {
        if !candidates.contains(&node) {
            candidates.push(node);
        }
    }
    candidates
}

/// BUG-2026-12-11-VIDEO-LAG-LOOP-CHURN: first candidate whose real import
/// succeeds, or `None` if every device rejects the buffer. A failure is
/// terminal — the caller rejects the buffer once instead of letting the
/// draw path retry a doomed EGLImage every frame.
fn resolve_dmabuf_import<N: Copy>(
    candidates: impl IntoIterator<Item = N>,
    mut import: impl FnMut(N) -> bool,
) -> Option<N> {
    candidates.into_iter().find(|node| import(*node))
}

fn frame_outcome(empty_error: bool, queued: bool) -> FrameOutcome {
    if queued {
        // A flip happened. This includes cursor-plane-only updates: the damage
        // tracker calls those "empty" but the cursor plane still needs the
        // flip, and only queue_frame applies it.
        FrameOutcome::Presented
    } else if empty_error {
        // queue_frame said EmptyFrame: nothing changed, nothing to apply.
        // Request satisfied. Retrying here is what spun empty frames back to
        // back. Think of it as the compositor saying "I'm already wearing
        // that" — no need to ask again in 16ms.
        FrameOutcome::NothingToDo
    } else {
        FrameOutcome::Retry
    }
}

/// Whether an empty frame must still request another animation step.
/// `NothingToDo` is terminal for an idle desktop (retrying spun 317 empty
/// frames in 5 s), but not for a bounded animation: no page flip means no
/// vblank, and the vblank is what normally asks for the next step. Without
/// this wake a workspace switch freezes on its first offscreen frame until an
/// unrelated event arrives, then jumps to the final view.
fn empty_frame_keeps_animation(outcome: FrameOutcome, animations_going: bool) -> bool {
    outcome == FrameOutcome::NothingToDo && animations_going
}

// Parse a list of modifier strings ("logo", "ctrl", "alt", "shift") into a ModifiersState.
fn parse_mods(mods: &[String]) -> ModifiersState {
    let mut m = ModifiersState::default();
    for mod_str in mods {
        match mod_str.to_lowercase().as_str() {
            "logo" => m.logo = true,
            "ctrl" => m.ctrl = true,
            "alt" => m.alt = true,
            "shift" => m.shift = true,
            _ => {}
        }
    }
    m
}

/// Return the first Lua keybind whose mods and keysym match the current event.
/// Compares bind-relevant modifiers only (logo/ctrl/alt/shift), ignoring Caps/Num Lock.
fn find_lua_keybind<'a>(
    keybinds: &'a [lua_state::Keybind],
    mods: &ModifiersState,
    raw_sym: u32,
) -> Option<&'a lua_state::Keybind> {
    keybinds.iter().find(|kb| {
        let kb_mods = parse_mods(&kb.mods);
        let mods_match = kb_mods.logo == mods.logo
            && kb_mods.ctrl == mods.ctrl
            && kb_mods.alt == mods.alt
            && kb_mods.shift == mods.shift;
        mods_match && kb.keysym == raw_sym
    })
}

/// Execute a single keybind action.
fn execute_keybind(state: &mut State, kb: &lua_state::Keybind) -> FilterResult<()> {
    execute_action(state, &kb.action, kb.arg, &kb.cmd, &kb.callback)
}

/// e29s02: the shared action table behind es.bind and es.gesture.
/// Lua callbacks are real code now, not the old action-string
/// theatre: a callback error is logged and swallowed so one bad
/// function cannot take the compositor down mid-gesture.
pub(crate) fn execute_action(
    state: &mut State,
    action: &str,
    arg: Option<i32>,
    cmd: &Option<String>,
    callback: &Option<Arc<mlua::RegistryKey>>,
) -> FilterResult<()> {
    if let Some(key) = callback {
        if let Some(lua) = &state.lua
            && let Err(err) = crate::lua_state::call_registry_callback(lua, key, arg)
        {
            warn!("lua callback failed: {err}");
        }
        return FilterResult::Intercept(());
    }
    match action {
        "zoom_in" | "zoom_out" => {
            let level = state.touchpad.zoom.unwrap_or(1.);
            let next = if action == "zoom_in" {
                level * 1.25
            } else {
                level / 1.25
            };
            state.touchpad.zoom = Some(next.clamp(1., 100.));
            state.redraw_needed = true;
        }
        "spawn_terminal" => crate::spawn_terminal(),
        "spawn_fuzzel" => crate::spawn_on_socket("fuzzel", &[]),
        "close_window" => {
            if let Some(id) = state.wm.focused_id()
                && let Some(toplevel) = crate::toplevel_for_window(state, id)
            {
                toplevel.send_close();
            }
        }
        "switch_workspace" => {
            if let Some(ws) = arg {
                switch_workspace(state, ws);
            }
        }
        "move_window_to_workspace" => {
            if let Some(ws) = arg
                && let Some(id) = state.wm.focused_id()
            {
                state.wm.move_window_to_workspace(id, ws);
                crate::apply_layout(state);
            }
        }
        "cycle_focus_prev" => {
            if state.wm.cycle_focus(-1) {
                crate::apply_layout(state);
            }
        }
        "cycle_focus_next" => {
            if state.wm.cycle_focus(1) {
                crate::apply_layout(state);
            }
        }
        "alt_tab_next" | "alt_tab_prev" => {
            // Alt+Tab honours `es.config { alt_tab_scope = ... }`: workspace
            // keeps the cycle on the active workspace, global crosses them.
            let scope = state.input_config.lock().unwrap().alt_tab_scope;
            let delta = if action == "alt_tab_prev" { -1 } else { 1 };
            if state.wm.alt_tab(delta, scope) {
                crate::apply_layout(state);
                state.redraw_needed = true;
                if let Some(id) = state.wm.alt_tab_selected() {
                    state.wm.events.queue(crate::control::EventKind::AltTab, serde_json::json!({"id": id}));
                }
            }
        }
        "swap_focused_prev" => {
            if state.wm.swap_focused(-1) {
                crate::apply_layout(state);
            }
        }
        "swap_focused_next" => {
            if state.wm.swap_focused(1) {
                crate::apply_layout(state);
            }
        }
        "focus_workspace_prev" => {
            if state.wm.focus_workspace_relative(-1).is_some() {
                crate::apply_layout(state);
                state.redraw_needed = true;
            }
        }
        "focus_workspace_next" => {
            if state.wm.focus_workspace_relative(1).is_some() {
                crate::apply_layout(state);
                state.redraw_needed = true;
            }
        }
        "toggle_fullscreen" => {
            if let Some(id) = state.wm.focused_id() {
                state.wm.toggle_fullscreen(id);
                crate::apply_layout(state);
            }
        }
        "toggle_maximized" => {
            if let Some(id) = state.wm.focused_id() {
                state.wm.toggle_maximized(id);
                crate::apply_layout(state);
            }
        }
        "toggle_minimize" => {
            if let Some(id) = state.wm.focused_id() {
                state.wm.toggle_minimize(id);
                crate::apply_layout(state);
            }
        }
        "toggle_window_mode" => {
            if let Some(id) = state.wm.focused_id() {
                state.wm.toggle_window_mode(id);
            }
            crate::apply_layout(state);
        }
        "reset_tiling_splits" => {
            if let Some(output) = state.wm.focused_output_id() {
                state.wm.reset_tiling_splits(output);
                crate::apply_layout(state);
            }
        }
        // e32s04: layout actions. Optional arg is percent (10 -> ±0.10);
        // default step 0.05. Wrong-layout binds stay Intercept (a bind
        // must never leak the keypress to the focused client).
        // e32s07: Hyprland movefocus l/r/u/d.
        "focus_left" | "focus_right" | "focus_up" | "focus_down" => {
            let direction = match action {
                "focus_left" => wm::Direction::Left,
                "focus_right" => wm::Direction::Right,
                "focus_up" => wm::Direction::Up,
                _ => wm::Direction::Down,
            };
            if state.wm.focus_direction(direction) {
                crate::apply_layout(state);
            }
        }
        // e32s06: Hyprland addmaster/removemaster.
        "add_master" => {
            if state.wm.add_master() {
                crate::apply_layout(state);
            }
        }
        "remove_master" => {
            if state.wm.remove_master() {
                crate::apply_layout(state);
            }
        }
        "increase_master_ratio" | "decrease_master_ratio" => {
            let step = arg
                .filter(|a| *a != 0)
                .map(|a| a as f64 / 100.0)
                .unwrap_or(0.05);
            let delta = if action == "decrease_master_ratio" {
                -step.abs()
            } else {
                step.abs()
            };
            if state.wm.adjust_master_ratio(delta) {
                crate::apply_layout(state);
            }
        }
        "cycle_master_orientation_next" | "cycle_master_orientation_prev" => {
            let delta = if action.ends_with("_prev") { -1 } else { 1 };
            if state.wm.cycle_master_orientation(delta) {
                // apply_layout re-syncs decoration -> WM every pass, so the
                // new orientation must land in DecorationConfig too, or the
                // sync stomps it back to the config value instantly.
                if let Some(output) = state.wm.focused_output_id()
                    && let Some(entry) = state.wm.outputs().find(|o| o.id == output)
                {
                    let orientation = entry.master_orientation;
                    state.decoration.borrow_mut().master_orientation = orientation;
                }
                crate::apply_layout(state);
            }
        }
        "dwindle_toggle_split" => {
            if state.wm.toggle_focused_split() {
                crate::apply_layout(state);
            }
        }
        "togglesplit" | "swapsplit" | "rotatesplit" | "movetoroot" | "splitratio" => {
            use crate::dwindle::{Message, RatioChange};
            let message = match action {
                "togglesplit" => Message::ToggleSplit,
                "swapsplit" => Message::SwapSplit,
                "rotatesplit" => Message::RotateSplit(arg.unwrap_or(90)),
                "movetoroot" => Message::MoveToRoot {
                    window: arg.map(|id| id.to_string()), unstable: false,
                },
                _ => Message::SplitRatio(RatioChange::Delta(arg.unwrap_or(5) as f64 / 100.0)),
            };
            crate::control::apply_cmd(state, crate::control::CompCmd::Dwindle(message));
        }
        "window_pseudo" => {
            crate::control::apply_cmd(state, crate::control::CompCmd::TogglePseudo(arg.map(|id| id.to_string())));
        }
        "dwindle_swap_split" => {
            if state.wm.swap_focused_split() {
                crate::apply_layout(state);
            }
        }
        // e32s05: arg 0 = vertical split, 1 = horizontal; omitted = vertical.
        "dwindle_preselect" => {
            let axis = if arg == Some(1) {
                wm::SplitAxis::Horizontal
            } else {
                wm::SplitAxis::Vertical
            };
            state.wm.set_focused_preselect(axis);
        }
        "dwindle_split_increase" | "dwindle_split_decrease" => {
            let step = arg
                .filter(|a| *a != 0)
                .map(|a| a as f64 / 100.0)
                .unwrap_or(0.05);
            let delta = if action == "dwindle_split_decrease" {
                -step.abs()
            } else {
                step.abs()
            };
            if state.wm.adjust_focused_split_share(delta) {
                crate::apply_layout(state);
            }
        }
        "exec_cmd" => {
            if let Some(cmd) = cmd {
                let _ = crate::spawn_shell_command(cmd);
            }
        }
        "quit" => {
            info!("quit requested via keybind");
            state
                .udev
                .as_ref()
                .unwrap()
                .quit
                .store(true, Ordering::SeqCst);
        }
        "change_vt" => {
            if let Some(vt) = arg
                && let Err(err) = state.udev.as_mut().unwrap().session.change_vt(vt)
            {
                warn!("failed to switch to vt {vt}: {err:?}");
            }
        }
        _ => {
            warn!("unknown bind action: {action}");
            return FilterResult::Forward;
        }
    }
    FilterResult::Intercept(())
}

/// e29s02: configured swipe threshold, defaulting when unset or
/// invalid (config load already rejects bad values; belt-and-braces
/// like `scaled_axis_amount`).
pub(crate) fn resolved_swipe_threshold(state: &State) -> f64 {
    state
        .input_config
        .lock()
        .unwrap()
        .gesture_swipe_threshold
        .filter(|value| value.is_finite() && *value >= 0.0)
        .unwrap_or(DEFAULT_SWIPE_THRESHOLD)
}

/// e29s02: run the bind for a resolved gesture through the shared
/// action table. First registered bind wins (mirrors keybinds).
/// Locked sessions execute nothing — an exec bind firing under
/// the lock screen would be a lock escape with extra steps.
#[cfg(test)]
pub(crate) fn dispatch_resolved_gesture(state: &mut State, fingers: u32, kind: GestureKind) {
    // Drive the same selection and completion path as libinput in virtual tests.
    let (dx, dy) = match kind {
        GestureKind::SwipeLeft => (-150., 0.),
        GestureKind::SwipeDown => (0., 150.),
        GestureKind::SwipeUp => (0., -150.),
        _ => unreachable!(),
    };
    let mut run = crate::gesture::Run::begin(state, fingers, false, 0);
    run.update(
        state,
        crate::gesture::Sample {
            dx,
            dy,
            ..Default::default()
        },
    );
    run.finish(state, false, 1);
}

/// Track intercepted key presses so their releases are intercepted symmetrically.
fn key_filter_result(
    intercepted: &mut HashSet<u32>,
    key_code: u32,
    pressed: bool,
    shortcut: impl FnOnce() -> FilterResult<()>,
) -> FilterResult<()> {
    if pressed {
        let result = shortcut();
        if matches!(result, FilterResult::Intercept(())) {
            intercepted.insert(key_code);
        }
        result
    } else if intercepted.remove(&key_code) {
        FilterResult::Intercept(())
    } else {
        FilterResult::Forward
    }
}

/// Built-in shortcuts that are always active and cannot be removed/overridden by config.
/// Returns a synthetic keybind action for emergency quit and VT switching.
fn builtin_shortcut(mods: &ModifiersState, raw_sym: u32) -> Option<lua_state::Keybind> {
    use xkbcommon::xkb::keysyms;

    let logo = mods.logo;
    let ctrl = mods.ctrl;
    let alt = mods.alt;
    let shift = mods.shift;

    // Emergency quit: Super+Alt+Backspace (always on)
    if logo && alt && !ctrl && !shift && raw_sym == keysyms::KEY_BackSpace {
        return Some(lua_state::Keybind {
            mods: vec!["logo".into(), "alt".into()],
            key: "BackSpace".into(),
            keysym: raw_sym,
            action: "quit".into(),
            arg: None,
            cmd: None,
            callback: None,
        });
    }

    // VT switch: Ctrl+Alt+F1..F12 / XF86Switch_VT_1..12 (always on)
    if ctrl
        && alt
        && !logo
        && !shift
        && (keysyms::KEY_XF86Switch_VT_1..=keysyms::KEY_XF86Switch_VT_12).contains(&raw_sym)
    {
        let vt = (raw_sym - keysyms::KEY_XF86Switch_VT_1 + 1) as i32;
        return Some(lua_state::Keybind {
            mods: vec!["ctrl".into(), "alt".into()],
            key: format!("XF86Switch_VT_{vt}"),
            keysym: raw_sym,
            action: "change_vt".into(),
            arg: Some(vt),
            cmd: None,
            callback: None,
        });
    }

    None
}

/// e19s02t4: surface-scoped inhibit check, Hyprland-style — only the
/// surface actually holding wl_keyboard focus gets to swallow binds.
/// An inhibitor filed by some background surface changes nothing here.
pub(crate) fn shortcuts_inhibited_for_focused_surface(state: &State) -> bool {
    use smithay::wayland::keyboard_shortcuts_inhibit::KeyboardShortcutsInhibitorSeat;
    let Some(keyboard) = state.seat.get_keyboard() else {
        return false;
    };
    let Some(focus) = keyboard.current_focus() else {
        return false;
    };
    state
        .seat
        .keyboard_shortcuts_inhibitor_for_surface(&focus)
        .is_some_and(|inhibitor| inhibitor.is_active())
}

// All keybinds are driven from Lua es.bind() calls in ~/.config/eswm/config.lua.
// process_shortcut checks built-in always-on shortcuts first, then Lua keybinds;
// anything not configured is forwarded to clients.
pub(crate) fn process_shortcut(
    state: &mut State,
    mods: &ModifiersState,
    keysym: KeysymHandle,
) -> FilterResult<()> {
    crate::prune_dead_windows(state);
    let Some(raw_sym) = keysym.raw_latin_sym_or_raw_current_sym() else {
        return FilterResult::Forward;
    };
    let raw = raw_sym.raw();

    // e10s01t6: Escape is the drag's "never mind" — restore geometry and let
    // go, before any config keybind gets a chance to also fire. Tiny detail:
    // Escape only matters while a drag is live, so a plain Escape still reaches
    // the client untouched.
    if is_drag_cancel_key(raw) && cancel_active_drag(state) {
        return FilterResult::Intercept(());
    }

    // Always-on built-ins (emergency quit, VT switch) take precedence and cannot be removed.
    if let Some(kb) = builtin_shortcut(mods, raw) {
        return execute_keybind(state, &kb);
    }

    // e19s02t4: an inhibiting focused client (game, VM, fullscreen
    // browser) owns every remaining key — the fire escape and VT switch
    // already had their turn above, which is exactly the right order.
    if shortcuts_inhibited_for_focused_surface(state) {
        return FilterResult::Forward;
    }

    // e13s01: while locked, user Lua binds must not fire behind the lock
    // screen — Super+Return opening a terminal over the password prompt was
    // a security bug wearing a productivity hat.
    if state.session_locked {
        return FilterResult::Forward;
    }

    // Lua keybinds (from es.bind() in config.lua).
    let lua_kb = {
        let guard = state.lua_keybinds.lock().unwrap();
        find_lua_keybind(&guard, mods, raw).cloned()
    };
    if let Some(kb) = lua_kb {
        return execute_keybind(state, &kb);
    }

    // No keybind matched — forward to clients.
    FilterResult::Forward
}

// Linux input event codes for mouse buttons
use smithay::input::pointer::{CursorIcon, CursorImageStatus};

const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
const BTN_MIDDLE: u32 = 0x112;
/// Invisible grab zone outside a frame so edges are easy to catch (e10s01).
const RESIZE_HANDLE_PADDING: i32 = 6;
/// Logical pixels of travel before a move/resize drag engages (e10s01t6).
/// Below this a press is a click — the window must not jump on a twitchy hand.
const DRAG_THRESHOLD: f64 = 3.0;

/// Escape is the universal "never mind" for an in-flight drag (e10s01t6).
fn is_drag_cancel_key(raw_sym: u32) -> bool {
    raw_sym == xkbcommon::xkb::keysyms::KEY_Escape
}
/// Xcursor names loaded at startup; the four dual arrows cover eight handles.
const RESIZE_CURSOR_NAMES: [&str; 4] = ["ns-resize", "ew-resize", "nesw-resize", "nwse-resize"];

/// Xcursor icon for a grabbed handle (e10s01t5).
fn resize_cursor_icon(edge: wm::ResizeEdge) -> CursorIcon {
    use wm::ResizeEdge::*;
    match edge {
        North | South => CursorIcon::NsResize,
        East | West => CursorIcon::EwResize,
        NorthEast | SouthWest => CursorIcon::NeswResize,
        NorthWest | SouthEast => CursorIcon::NwseResize,
    }
}

/// Cursor for a tiling split boundary (e10s02t8): horizontal drags get the
/// east/west arrows, vertical drags the north/south arrows.
fn split_cursor_icon(axis: wm::SplitAxis) -> CursorIcon {
    match axis {
        wm::SplitAxis::Vertical => CursorIcon::EwResize,
        wm::SplitAxis::Horizontal => CursorIcon::NsResize,
    }
}

/// Point the compositor cursor at the hovered handle, or keep the icon of the
/// handle being dragged. A plain pointer over free space gets the default icon.
fn update_resize_cursor(state: &mut State) {
    // e13s01: no resize arrows peeking through the lock screen.
    if state.session_locked {
        return;
    }
    let Some(udev) = state.udev.as_ref() else {
        return;
    };
    let pos = udev.pointer_location;
    let drag = udev.drag;
    let hovered = match drag {
        Some(d) => match d.mode {
            DragMode::Resize => Some(resize_cursor_icon(d.edge)),
            DragMode::TilingSplit => d.split.map(|s| split_cursor_icon(s.axis)),
            DragMode::Move | DragMode::TiledMove => None,
        },
        None => {
            // A bar/launcher covers any window handle behind it; showing a
            // resize arrow through waybar is the cursor equivalent of a ghost.
            if [WlrLayer::Overlay, WlrLayer::Top]
                .into_iter()
                .any(|band| layer_surface_under(state, pos, band).is_some())
            {
                let status = CursorImageStatus::default_named();
                if let Some(udev) = state.udev.as_mut()
                    && udev.cursor_image != status
                {
                    udev.cursor_image = status;
                    state.redraw_needed = true;
                }
                return;
            }
            // Tiling boundaries win over floating frame handles: a tiled
            // window has no resize frame of its own.
            let split = state
                .wm
                .window_at((pos.x, pos.y), state.wm.border_size())
                .and_then(|id| state.wm.window(id))
                .and_then(|w| {
                    let rects = state.wm.tiled_split_rects(w.output);
                    wm::tiling_split_edge_at(&rects, (pos.x, pos.y), RESIZE_HANDLE_PADDING as f64)
                });
            if let Some(split) = split {
                Some(split_cursor_icon(split.axis))
            } else {
                let bs = state.wm.border_size();
                state
                    .wm
                    .window_at((pos.x, pos.y), bs)
                    .and_then(|id| state.wm.window(id))
                    .filter(|w| {
                        w.mode.placement == wm::Placement::Floating
                            && w.mode.presentation == wm::Presentation::Normal
                    })
                    .and_then(|w| {
                        wm::resize_edge_at(
                            wm::outer_frame(w.target_rect, bs, state.wm.titlebar_height_for(w)),
                            (pos.x, pos.y),
                            RESIZE_HANDLE_PADDING,
                        )
                    })
                    .map(resize_cursor_icon)
            }
        }
    };
    let status = hovered.map(CursorImageStatus::Named).unwrap_or_else(|| {
        // e19s01: no compositor affordance here — keep the client's last
        // requested cursor (legacy or cursor-shape) instead of clobbering
        // it back to the default arrow on every motion.
        state
            .udev
            .as_ref()
            .map(|udev| udev.client_cursor_image.clone())
            .unwrap_or_else(CursorImageStatus::default_named)
    });
    if let Some(udev) = state.udev.as_mut()
        && udev.cursor_image != status
    {
        udev.cursor_image = status;
        state.redraw_needed = true;
    }
}

/// A compositor-owned drag eats its initiating press and matching release.
/// Forwarding either lets the app start its own drag (hello, file selection)
/// while eswm moves the window. Other buttons still belong to the client.
fn drag_consumes_button(drag: Option<DragState>, button: u32) -> bool {
    drag.is_some_and(|drag| drag.button == button)
}

/// Hit-test layer-shell surfaces on the primary output, newest-first inside
/// `band`. Returns the root layer, the concrete surface under the pointer and
/// that surface's screen origin (what `pointer.motion` needs).
///
/// Layer surfaces are ordinary wl_surfaces; the compositor only has to route to
/// them. Hit-testing windows alone made waybar/fuzzel/notifications an input
/// black hole — the cursor moved but clicks landed in empty space. This is the
/// eswm equivalent of instantWM's `layer_surface_in_band`.
fn layer_surface_under(
    state: &State,
    pos: Point<f64, Logical>,
    band: WlrLayer,
) -> Option<(
    smithay::desktop::LayerSurface,
    wl_surface::WlSurface,
    Point<f64, Logical>,
)> {
    let id = state
        .wm
        .output_for_point(pos.x as i32, pos.y as i32)
        .or_else(|| state.wm.focused_output_id())?;
    let output = state.layer_outputs.get(&id)?.clone();
    let map = layer_map_for_output(&output);
    let output_origin = output.current_location().to_f64();
    // `layers_on` yields map/insertion order; the newest layer sits on top.
    for layer in map.layers_on(band).rev() {
        let Some(geom) = map.layer_geometry(layer) else {
            continue;
        };
        let rel = pos - output_origin - geom.loc.to_f64();
        if let Some((surface, loc)) = layer.surface_under(rel, WindowSurfaceType::ALL) {
            let origin = Point::from((
                loc.x as f64 + geom.loc.x as f64 + output_origin.x,
                loc.y as f64 + geom.loc.y as f64 + output_origin.y,
            ));
            return Some((layer.clone(), surface, origin));
        }
    }
    None
}

/// Root layer owning `surface` (top-level, subsurface or popup), if any.
fn layer_root_for_surface(
    state: &State,
    surface: &wl_surface::WlSurface,
) -> Option<smithay::desktop::LayerSurface> {
    for output in state.layer_outputs.values() {
        let map = layer_map_for_output(output);
        if let Some(layer) = map.layer_for_surface(surface, WindowSurfaceType::ALL) {
            return Some(layer.clone());
        }
    }
    None
}

/// Hit-test the lock surface on the output under `pos` (e13s01). While locked
/// this is the ONLY surface the pointer may talk to — windows behind the lock
/// are on the other side of a very polite but very firm door.
fn lock_surface_under(
    state: &State,
    pos: Point<f64, Logical>,
) -> Option<(wl_surface::WlSurface, Point<f64, Logical>)> {
    let id = state
        .wm
        .output_for_point(pos.x as i32, pos.y as i32)
        .or_else(|| state.wm.focused_output_id())?;
    let lock = state.lock_surfaces.get(&id)?;
    if !lock.alive() {
        return None;
    }
    let origin = state
        .layer_outputs
        .get(&id)
        .map(|o| o.current_location().to_f64())
        .or_else(|| {
            state
                .wm
                .output(id)
                .map(|o| Point::from((o.geometry.x as f64, o.geometry.y as f64)))
        })
        .unwrap_or(Point::from((0.0, 0.0)));
    let (surface, loc) = under_from_surface_tree(
        lock.wl_surface(),
        pos - origin,
        (0, 0),
        WindowSurfaceType::ALL,
    )?;
    Some((
        surface,
        Point::from((origin.x + loc.x as f64, origin.y + loc.y as f64)),
    ))
}

// Rendering walks the whole tree. The browser's kids get a vote at click time too.
fn client_tree_hit<T>(
    root: T,
    pos: Point<f64, Logical>,
    origin: Point<f64, Logical>,
    lookup: impl FnOnce(&T, Point<f64, Logical>) -> Option<(T, Point<i32, Logical>)>,
) -> (T, Point<f64, Logical>) {
    match lookup(&root, pos - origin) {
        Some((surface, offset)) => (surface, origin + offset.to_f64()),
        // Keep the existing geometry hit while renderer state is pending.
        None => (root, origin),
    }
}

fn popup_at(state: &State, pos: Point<f64, Logical>) -> Option<(WlSurface, Point<f64, Logical>)> {
    let popup = state.popups.iter().rev().find(|popup| {
        popup.surface.alive() && crate::rect_contains(popup.screen_rect, pos.x, pos.y)
    })?;
    Some((
        popup.surface.wl_surface().clone(),
        crate::popup_origin(popup.screen_rect, popup.xdg_offset),
    ))
}

/// Recompute pointer (hover/drag) focus from `pos` and return the surface-local
/// hit for `Pointer.motion`, or None when over empty space.
/// If a popup has an active grab, all pointer events go to the popup surface.
fn pointer_focus(
    state: &mut State,
    pos: Point<f64, Logical>,
) -> Option<(wl_surface::WlSurface, Point<f64, Logical>)> {
    use smithay::wayland::selection::primary_selection::set_primary_focus;

    // e13s01: while locked the pointer belongs to the lock surface alone.
    // Before this, locked meant "focus nobody" — password boxes stared at a
    // keyboard that never looked back.
    if state.session_locked {
        if let Some(udev) = state.udev.as_mut() {
            udev.pointer_focus = None;
        }
        return lock_surface_under(state, pos);
    }

    let target = |root, origin| {
        client_tree_hit(root, pos, origin, |surface, local| {
            under_from_surface_tree(surface, local, (0, 0), WindowSurfaceType::ALL)
        })
    };
    let focus = (|| {
        // Popup grab takes priority: route pointer input to the grabbed popup only
        // while the pointer is over it. Outside the popup we return None so the
        // motion does not leak into the surface underneath (the button handler
        // turns an outside press into a dismissal).
        if let Some(popup) = state.popup_grab.clone() {
            let data = state.popups.iter().find(|p| p.surface == popup)?;
            let rect = data.screen_rect;
            if crate::rect_contains(rect, pos.x, pos.y) {
                return Some(target(
                    popup.wl_surface().clone(),
                    // smithay computes surface-local coords as `event.location - loc`,
                    // so this must be the popup surface's origin (geometry rect
                    // origin minus the client's window-geometry inset).
                    crate::popup_origin(rect, data.xdg_offset),
                ));
            }
            return None;
        }

        if let Some((root, origin)) = popup_at(state, pos) {
            return Some(target(root, origin));
        }

        crate::prune_dead_windows(state);
        // While eswm owns a drag, the client must not see motion either: it
        // would keep updating its own drag-selection as the window slides.
        if state.udev.as_ref().unwrap().drag.is_some() {
            if let Some(udev) = state.udev.as_mut() {
                udev.pointer_focus = None;
            }
            return None;
        }
        // Overlay/Top layers render above windows, so they get the pointer
        // first. (Bottom/Background are below windows and fall through.)
        for band in [WlrLayer::Overlay, WlrLayer::Top] {
            if let Some((_, surface, origin)) = layer_surface_under(state, pos, band) {
                if let Some(udev) = state.udev.as_mut() {
                    udev.pointer_focus = None;
                }
                return Some((surface, origin));
            }
        }
        let hit = state
            .wm
            .surface_under((pos.x, pos.y))
            .map(|(id, local)| (id, Point::from((pos.x - local.0, pos.y - local.1))));
        let Some((id, origin)) = hit else {
            // No window under the pointer: Bottom/Background layers (wallpaper,
            // desktop widgets) are the last surfaces that may want input.
            for band in [WlrLayer::Bottom, WlrLayer::Background] {
                if let Some((_, surface, origin)) = layer_surface_under(state, pos, band) {
                    if let Some(udev) = state.udev.as_mut() {
                        udev.pointer_focus = None;
                    }
                    return Some((surface, origin));
                }
            }
            if let Some(udev) = state.udev.as_mut() {
                udev.pointer_focus = None;
            }
            return None;
        };
        if let Some(udev) = state.udev.as_mut() {
            udev.pointer_focus = Some(id);
        }
        let toplevel = crate::toplevel_for_window(state, id)?;
        Some(target(toplevel.wl_surface().clone(), origin))
    })();

    // e06s04t2: primary selection follows pointer focus (client under pointer).
    let primary_client = focus
        .as_ref()
        .and_then(|(surface, _)| state.dh.get_client(surface.id()).ok());
    set_primary_focus(&state.dh, &state.seat, primary_client);

    // Debug aid (MacShell dock autohide reveal): log layer-focus
    // transitions so a bottom-edge hover test shows whether the
    // pointer ever lands on the dock surface at debug level.
    let hover_ns = focus
        .as_ref()
        .and_then(|(surface, _)| layer_root_for_surface(state, surface))
        .map(|layer| layer.namespace().to_string());
    if let Some(udev) = state.udev.as_mut()
        && udev.last_layer_hover != hover_ns
    {
        tracing::debug!(from = ?udev.last_layer_hover, to = ?hover_ns, "layer pointer focus");
        udev.last_layer_hover = hover_ns;
    }

    focus
}

/// e36s01: shared guard for the bidirectional cursor/focus coupling.
#[derive(Debug, Clone, Copy)]
struct FollowFocusCursor {
    enabled: bool,
    blocked: bool,
}

impl State {
    fn follow_focus_cursor(&self) -> FollowFocusCursor {
        let enabled = self
            .input_config
            .lock()
            .unwrap()
            .follow_focus_cursor
            .unwrap_or(true);
        let blocked = self.session_locked
            || self.popup_grab.is_some()
            || self.locked_pointer_surface.is_some()
            || self.udev.as_ref().is_some_and(|u| u.drag.is_some());
        FollowFocusCursor { enabled, blocked }
    }
}

/// e36s01: hovering a window focuses it unless a keyboard-interactive layer
/// (launcher, bar) currently owns the keyboard.
fn hover_focus_id(
    follow: FollowFocusCursor,
    interactive_layer_focus: bool,
    hovered: Option<wm::WindowId>,
    focused: Option<wm::WindowId>,
) -> Option<wm::WindowId> {
    if !follow.enabled || follow.blocked || interactive_layer_focus {
        return None;
    }
    hovered.filter(|id| Some(*id) != focused)
}

/// e36s01: where the cursor lands when keyboard focus moves elsewhere.
/// A pointer already inside the focused window never needs to jump.
fn focus_warp_point(
    follow: FollowFocusCursor,
    pointer: (f64, f64),
    rect: wm::Rect,
    bounds: wm::Rect,
) -> Option<Point<f64, Logical>> {
    if !follow.enabled
        || follow.blocked
        || rect.width == 0
        || rect.height == 0
        || crate::rect_contains(rect, pointer.0, pointer.1)
    {
        return None;
    }
    let center = (
        rect.x as f64 + rect.width as f64 / 2.0,
        rect.y as f64 + rect.height as f64 / 2.0,
    );
    let (x, y) = wm::clamp_point_to_bounds(bounds, center);
    Some(Point::from((x, y)))
}

fn interactive_layer_holds_keyboard(state: &State) -> bool {
    use smithay::utils::IsAlive;
    state
        .seat
        .get_keyboard()
        .and_then(|keyboard| keyboard.current_focus())
        .is_some_and(|surface| {
            state.layer_wrappers.iter().any(|layer| {
                layer.alive()
                    && *layer.wl_surface() == surface
                    && layer.can_receive_keyboard_focus()
            })
        })
}

/// e36s01: focus follows the hovered toplevel, without clicking.
fn hover_focus(state: &mut State) {
    let follow = state.follow_focus_cursor();
    let interactive_layer = interactive_layer_holds_keyboard(state);
    let hovered = state.udev.as_ref().and_then(|udev| udev.pointer_focus);
    let Some(id) = hover_focus_id(follow, interactive_layer, hovered, state.wm.focused_id())
    else {
        return;
    };
    if state.wm.focus_window(id) {
        keyboard_focus_set(state, Some(id));
        state.redraw_needed = true;
    }
}

/// e36s01: cursor follows keyboard focus when the pointer was elsewhere.
/// The mouse finally learns to take directions instead of napping in the dock.
fn warp_cursor_to_focus(state: &mut State, id: wm::WindowId) {
    let follow = state.follow_focus_cursor();
    let Some(udev) = state.udev.as_ref() else {
        return;
    };
    let Some(window) = state.wm.window(id).cloned() else {
        return;
    };
    // Clicking the titlebar or border already puts the cursor on the window;
    // compare against the decorated frame so those clicks never jump.
    let titlebar = state.wm.titlebar_height_for(&window);
    let frame = wm::outer_frame(window.target_rect, state.wm.border_size(), titlebar);
    let Some(target) = focus_warp_point(
        follow,
        (udev.pointer_location.x, udev.pointer_location.y),
        frame,
        state.screen_bounds(),
    ) else {
        return;
    };
    let Some(pointer) = state.seat.get_pointer() else {
        return;
    };
    let focus = pointer_focus(state, target);
    state.wm.sync_pointer_output((target.x, target.y));
    if let Some(udev) = state.udev.as_mut() {
        udev.pointer_location = target;
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u32;
    pointer.motion(
        state,
        focus,
        &MotionEvent {
            location: target,
            serial: SCOUNTER.next_serial(),
            time: now,
        },
    );
    pointer.frame(state);
    state.redraw_needed = true;
    tracing::info!(
        "follow focus cursor -> ({:.0},{:.0})",
        target.x,
        target.y
    );
}

/// Render bands, listed top-first (smithay draws index 0 last / on top).
/// e08s02t3: the z-order policy is pure so it can be tested without a GPU.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RenderBand {
    Cursor,
    LockSurface,
    Fullscreen,
    OverlayTop,
    Dock,
    Windows,
    Bottom,
    Background,
}

/// Top-to-bottom render order. With a fullscreen window it sits above all
/// layer groups and the dock (operator decision), but below the cursor.
/// When the session is locked, lock surfaces sit above everything except
/// the cursor so they cover the entire screen.
/// Append one layer band's decorations after its surface trees
/// (BUG-2026-12-09-LAYER-GLASS-STACKING): smithay draws the element
/// slice in reverse (`insert(0)` per element), so a later push lands
/// underneath. Pushing glass/shadow after EVERY tree in the band
/// parks them under all same-band surfaces — including ones mapped
/// after the decoration's own host (MacShell's bar content over its
/// bg strip) — while glass-before-shadow push order keeps glass
/// above shadow in draw order, exactly as before.
fn append_layer_decorations<T>(target: &mut Vec<T>, glass: Vec<T>, shadow: Vec<T>) {
    target.extend(glass);
    target.extend(shadow);
}

fn render_band_order(fullscreen_active: bool, session_locked: bool) -> Vec<RenderBand> {
    let mut bands = vec![RenderBand::Cursor];
    if session_locked {
        bands.push(RenderBand::LockSurface);
    }
    if fullscreen_active {
        bands.push(RenderBand::Fullscreen);
    }
    bands.extend([
        RenderBand::OverlayTop,
        RenderBand::Dock,
        RenderBand::Windows,
        RenderBand::Bottom,
        RenderBand::Background,
    ]);
    bands
}

/// What the titlebar close button may do. e08s02t1: the decision is kept pure
/// so "never orphan a client" is a regression-testable policy, not a comment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TitlebarCloseAction {
    RequestClientClose,
    LeaveWindowUntouched,
}

fn titlebar_close_action(toplevel_present: bool) -> TitlebarCloseAction {
    if toplevel_present {
        TitlebarCloseAction::RequestClientClose
    } else {
        TitlebarCloseAction::LeaveWindowUntouched
    }
}

/// Perform a server-side titlebar button action and push the resulting state
/// to clients.
///
/// BUG-2026-11-19T235000: every branch must go through `apply_layout`. The old
/// inline handler called the WM directly, so the frame grew to the maximised
/// rect while the client kept its old size — a window wearing a suit two sizes
/// too big. (The suit has been tailored.)
pub fn apply_titlebar_action(state: &mut State, id: wm::WindowId, button: wm::TitlebarButton) {
    match button {
        wm::TitlebarButton::Close => {
            // e08s02t2: ask the client to close; its destroy path removes the
            // WM window. Removing it here orphaned the process (invisible app).
            let toplevel = crate::toplevel_for_window(state, id);
            match titlebar_close_action(toplevel.is_some()) {
                TitlebarCloseAction::RequestClientClose => {
                    if let Some(toplevel) = toplevel {
                        toplevel.send_close();
                    }
                }
                TitlebarCloseAction::LeaveWindowUntouched => {}
            }
            return;
        }
        wm::TitlebarButton::Maximize => {
            state.wm.toggle_maximized(id);
        }
        wm::TitlebarButton::Minimize => {
            state.wm.toggle_minimize(id);
        }
    }
    // This is the actual fix: without it the WM rect changes but no configure
    // reaches the client, so only the frame grows (BUG-2026-11-19T235000).
    crate::apply_layout(state);
    state.redraw_needed = true;
}

/// Point wl_keyboard at the lock surface for the focused output (e13s01).
/// Yes, the password field is a surface too — it finally gets its mail.
pub fn keyboard_focus_set_lock(state: &mut State) {
    let surface = state
        .wm
        .focused_output_id()
        .and_then(|id| state.lock_surfaces.get(&id))
        .or_else(|| state.lock_surfaces.values().next())
        .filter(|lock| lock.alive())
        .map(|lock| lock.wl_surface().clone());
    if let Some(keyboard) = state.seat.get_keyboard() {
        keyboard.set_focus(state, surface, SCOUNTER.next_serial());
    }
    if let Some(udev) = state.udev.as_mut() {
        udev.keyboard_focus = None;
    }
}

/// Send wl_keyboard leave/enter for `id`; None => just leave.
pub fn keyboard_focus_set(state: &mut State, id: Option<wm::WindowId>) {
    if crate::session_lock_blocks_input(state.session_locked, false) {
        keyboard_focus_set_lock(state);
        return;
    }
    let changed = state
        .udev
        .as_ref()
        .map(|udev| udev.keyboard_focus != id)
        .unwrap_or(true);
    let surface = id
        .and_then(|id| crate::toplevel_for_window(state, id))
        .map(|toplevel| toplevel.wl_surface().clone());
    if id.is_some() && surface.is_none() {
        tracing::warn!("keyboard focus id={id:?} resolved to no surface");
    }
    // No keyboard on the seat (teardown removed the devices): nothing to
    // focus. Runs inside layer-commit dispatch during shutdown drain,
    // where an unwrap here used to abort the compositor (2026-12-10).
    let Some(keyboard) = state.seat.get_keyboard() else {
        tracing::warn!("keyboard focus id={id:?} requested with no seat keyboard");
        return;
    };
    keyboard.set_focus(state, surface, SCOUNTER.next_serial());
    if let Some(udev) = state.udev.as_mut() {
        udev.keyboard_focus = id;
    }
    if changed {
        tracing::info!("keyboard focus -> {id:?}");
        if let Some(id) = id {
            warp_cursor_to_focus(state, id);
        }
    }
}

/// Clear tracked toplevel keyboard focus when a layer surface holds wl_keyboard
/// focus (e06s03).
pub fn keyboard_focus_set_layer(state: &mut State) {
    // e13s01: a layer shell surface must not steal the keyboard from the lock
    // screen just because it committed at an awkward moment.
    if state.session_locked {
        keyboard_focus_set_lock(state);
        return;
    }
    if let Some(udev) = state.udev.as_mut() {
        udev.keyboard_focus = None;
    }
}

/// Pure geometry for an in-flight drag. Output clamping stays in drag_update.
fn drag_rect(
    drag: DragState,
    pos: Point<f64, Logical>,
    min: (u32, u32),
    max: (u32, u32),
) -> wm::Rect {
    let dx = pos.x - drag.start.x;
    let dy = pos.y - drag.start.y;
    match drag.mode {
        DragMode::Move => wm::Rect {
            x: drag.orig_rect.x + dx as i32,
            y: drag.orig_rect.y + dy as i32,
            ..drag.orig_rect
        },
        DragMode::Resize => wm::resize_rect(drag.orig_rect, drag.edge, dx, dy, min, max),
        // Split drags never move a window rect; the branch in drag_update
        // handles them before this helper is called.
        DragMode::TilingSplit | DragMode::TiledMove => drag.orig_rect,
    }
}

/// Geometry a drag should apply, or None while it is still a click / cancelled
/// (e10s01t6). Pure so the threshold gate is testable without a compositor State.
fn drag_rect_if_armed(
    drag: DragState,
    pos: Point<f64, Logical>,
    min: (u32, u32),
    max: (u32, u32),
    threshold: f64,
) -> Option<wm::Rect> {
    if drag.cancelled {
        return None;
    }
    let dx = pos.x - drag.start.x;
    let dy = pos.y - drag.start.y;
    let past = dx * dx + dy * dy >= threshold * threshold;
    if drag.armed || past {
        Some(drag_rect(drag, pos, min, max))
    } else {
        None
    }
}

/// Escape drops an in-flight drag and restores its starting rect (e10s01t6).
/// The DragState is kept until button release so the matching release stays
/// swallowed — otherwise the app gets an orphan release and looks confused.
fn cancel_active_drag(state: &mut State) -> bool {
    let Some(drag) = state.udev.as_ref().and_then(|u| u.drag) else {
        return false;
    };
    if drag.cancelled {
        return true;
    }
    // A split drag has no window rect to restore; its weights stay put.
    if !matches!(drag.mode, DragMode::TilingSplit | DragMode::TiledMove)
        && state.wm.set_window_rect(drag.window, drag.orig_rect)
    {
        crate::apply_layout(state);
    }
    if let Some(udev) = state.udev.as_mut() {
        if let Some(d) = udev.drag.as_mut() {
            d.cancelled = true;
        }
        udev.cursor_image = CursorImageStatus::default_named();
    }
    state.redraw_needed = true;
    true
}

/// Advance an in-flight move/resize and return the dragged window id.
fn drag_update(state: &mut State, pos: Point<f64, Logical>) -> Option<wm::WindowId> {
    // e13s01: a drag started before the lock must not keep sliding windows
    // around behind it. Lock screen: hands off the furniture.
    if state.session_locked {
        return None;
    }
    let drag = state.udev.as_ref().unwrap().drag?;
    if matches!(drag.mode, DragMode::TiledMove) {
        let past_threshold = (pos.x - drag.start.x).hypot(pos.y - drag.start.y) >= DRAG_THRESHOLD;
        if !drag.cancelled && past_threshold
            && let Some(drag) = state.udev.as_mut().and_then(|u| u.drag.as_mut())
        { drag.armed = true; }
        return None;
    }
    // e10s02t7: split drags change layout inputs instead of a window rect.
    if matches!(drag.mode, DragMode::TilingSplit) {
        if drag.cancelled {
            return None;
        }
        let dx = pos.x - drag.start.x;
        let dy = pos.y - drag.start.y;
        if !drag.armed && dx * dx + dy * dy < DRAG_THRESHOLD * DRAG_THRESHOLD {
            return None;
        }
        if let Some(d) = state.udev.as_mut().and_then(|u| u.drag.as_mut()) {
            d.armed = true;
        }
        if let (Some(split), Some(output)) = (
            drag.split,
            state.wm.window(drag.window).map(|window| window.output),
        ) {
            let delta = match split.axis {
                wm::SplitAxis::Vertical => dx,
                wm::SplitAxis::Horizontal => dy,
            };
            if state.wm.adjust_split(output, split, delta) {
                // Split inputs already contain the previous motion. Charging
                // the whole journey again would turn a slow drag into a catapult.
                if let Some(drag) = state.udev.as_mut().and_then(|u| u.drag.as_mut()) {
                    drag.start = pos;
                }
                crate::apply_layout(state);
                state.redraw_needed = true;
            }
        }
        return None;
    }
    // e10s01t7: min sizes come from the shared config so es.dsp.set_min_window_size
    // takes effect on the very next motion event. max(1) guards a zero-valued
    // config from ever reaching the clamp math.
    let (mut min_w, mut min_h) = {
        let dec = state.decoration.borrow();
        (dec.min_window_width.max(1), dec.min_window_height.max(1))
    };
    let mut maximum = (u32::MAX, u32::MAX);
    if let Some(tl) = crate::toplevel_for_window(state, drag.window) {
        let limits = smithay::wayland::compositor::with_states(tl.wl_surface(), |s| {
            *s.cached_state
                .get::<smithay::wayland::shell::xdg::SurfaceCachedState>()
                .current()
        });
        if limits.min_size.w > 0 {
            min_w = limits.min_size.w as u32;
        }
        if limits.min_size.h > 0 {
            min_h = limits.min_size.h as u32;
        }
        if limits.max_size.w > 0 {
            maximum.0 = limits.max_size.w as u32;
            min_w = min_w.min(maximum.0);
        }
        if limits.max_size.h > 0 {
            maximum.1 = limits.max_size.h as u32;
            min_h = min_h.min(maximum.1);
        }
    }
    let mut rect = drag_rect_if_armed(drag, pos, (min_w, min_h), maximum, DRAG_THRESHOLD)?;
    // Crossed the threshold: latch it so later motion keeps tracking even if
    // the pointer wobbles back inside the dead zone.
    if !drag.armed
        && let Some(d) = state.udev.as_mut().and_then(|u| u.drag.as_mut())
    {
        d.armed = true;
    }
    // Keep the window on its output: an unbounded drag could wrap the i32
    // geometry used by hit-testing and leave the window unclickable.
    if let Some(geometry) = state
        .wm
        .window(drag.window)
        .and_then(|window| state.wm.output(window.output))
        .map(|output| output.geometry)
    {
        rect.x = rect.x.clamp(
            geometry.x,
            (geometry.x + geometry.width as i32 - min_w as i32).max(geometry.x),
        );
        rect.y = rect.y.clamp(
            geometry.y,
            (geometry.y + geometry.height as i32 - min_h as i32).max(geometry.y),
        );
        rect.width = rect.width.clamp(min_w, geometry.width.max(min_w));
        rect.height = rect.height.clamp(min_h, geometry.height.max(min_h));
    }
    if state.wm.set_window_rect(drag.window, rect) {
        crate::apply_layout(state);
    }
    Some(drag.window)
}

fn switch_workspace(state: &mut State, ws: i32) {
    let Some(output) = state.wm.focused_output_id() else {
        return;
    };
    state.wm.ensure_workspace(output, ws);
    if state.wm.focus_workspace(output, ws) {
        state.switch_paint_pending = Some(Instant::now());
        tracing::info!("workspace switch -> ws {ws}");
        crate::apply_layout(state);
        state.redraw_needed = true;
    }
}

/// Where a newly connected output belongs. Config wins; otherwise the next
/// free slot to the right. No output yet? The origin, like the good old days.
fn resolve_output_position(
    decoration: &wm::DecorationConfig,
    manager: &wm::WindowManager,
    name: &str,
) -> (i32, i32) {
    decoration
        .output_position(name)
        .unwrap_or_else(|| manager.auto_output_position())
}

impl State {
    pub(crate) fn cancel_touchpad(&mut self) {
        if let Some(run) = self.udev.as_mut().and_then(|u| u.gesture.take()) {
            run.finish(self, true, 0);
        }
    }

    // A static workspace may have no commits to drive a pending window copy.
    // Give a normal repaint first chance, then wake once if still needed.
    pub(crate) fn arm_window_capture_wake(&mut self) {
        let Some(handle) = self.handle.as_ref() else {
            self.redraw_needed = true;
            return;
        };
        let timer = Timer::from_duration(Duration::from_millis(16));
        if handle
            .insert_source(timer, |_, _, state: &mut State| {
                if state.image_capture_state.window_pending() {
                    state.redraw_needed = true;
                }
                TimeoutAction::Drop
            })
            .is_err()
        {
            self.redraw_needed = true;
        }
    }

    fn process_input_event<B: InputBackend>(&mut self, event: &InputEvent<B>) {
        // Input arriving while nothing presents is a freeze the user feels.
        // Record when it arrived so the next present can say how long it
        // waited, instead of guessing from "was there any input".
        if let Some(u) = self.udev.as_mut() {
            u.last_input_at = Some(Instant::now());
        }
        // e19s02t4: keys and pointer motion/buttons are seat activity —
        // idle watchers resume on any of it. Touch counts too, when it
        // lands; until then the pointer usually beat it there anyway.
        if matches!(
            event,
            InputEvent::Keyboard { .. }
                | InputEvent::PointerMotion { .. }
                | InputEvent::PointerMotionAbsolute { .. }
                | InputEvent::PointerButton { .. }
                // e29s01: an idle timer must not fire mid-swipe.
                | InputEvent::GestureSwipeBegin { .. }
                | InputEvent::GestureSwipeUpdate { .. }
                | InputEvent::GesturePinchBegin { .. }
                | InputEvent::GesturePinchUpdate { .. }
        ) {
            self.notify_idle_activity();
        }
        match event {
            InputEvent::Keyboard { event, .. } => {
                let keyboard = self.seat.get_keyboard().unwrap();
                // libinput/smithay call the filter for press *and* release;
                // shortcuts fire on press; consumed presses must also intercept release.
                let key_code = event.key_code();
                let key_code_u32: u32 = key_code.into();
                let pressed = event.state() == input::KeyState::Pressed;
                keyboard.input::<(), _>(
                    self,
                    key_code,
                    event.state(),
                    SCOUNTER.next_serial(),
                    event.time_msec(),
                    |state, mods, keysym| {
                        if let Some(udev) = state.udev.as_mut() {
                            udev.last_mods = *mods;
                        }
                        // BUG-2026-12-08 diagnostics: every press with
                        // its keysym, outcome, mods and both focus
                        // views (smithay's current wl_keyboard focus
                        // vs the WM's). One session of this names the
                        // culprit: intercept = bind collision,
                        // forward+focus = client-side, no line at all
                        // = key never reaches the compositor.
                        let focus_id = state
                            .seat
                            .get_keyboard()
                            .and_then(|kbd| kbd.current_focus())
                            .and_then(|surf| crate::window_id_of(&surf));
                        let mut intercepted = state
                            .udev
                            .as_mut()
                            .map(|u| std::mem::take(&mut u.intercepted_keys))
                            .unwrap_or_default();
                        if !mods.alt { state.wm.end_alt_tab(); }
                        let raw_sym = keysym
                            .raw_latin_sym_or_raw_current_sym()
                            .map(|sym| sym.raw())
                            .unwrap_or(0);
                        let result = key_filter_result(&mut intercepted, key_code_u32, pressed, || {
                            process_shortcut(state, mods, keysym)
                        });
                        if pressed {
                            let outcome = if matches!(result, FilterResult::Forward) {
                                "forward"
                            } else {
                                "intercept"
                            };
                            tracing::debug!(
                                "kbd press keycode={key_code_u32} keysym={raw_sym:#06x} {outcome} logo={} ctrl={} alt={} shift={} focus={focus_id:?} wm_focused={:?}",
                                mods.logo,
                                mods.ctrl,
                                mods.alt,
                                mods.shift,
                                state.wm.focused_id()
                            );
                        }
                        // BUG-2026-12-08 diagnostics: keybinds alive but
                        // typing dead — surface the two silent failure
                        // modes (no focus target, stuck modifiers).
                        if pressed && matches!(result, FilterResult::Forward) {
                            let no_focus = state
                                .seat
                                .get_keyboard()
                                .is_none_or(|kbd| kbd.current_focus().is_none());
                            if no_focus {
                                tracing::warn!(
                                    "kbd forwarded with no focused surface keycode={key_code_u32}"
                                );
                            } else if mods.logo || mods.ctrl || mods.alt {
                                tracing::info!(
                                    "kbd forwarded with mods logo={} ctrl={} alt={} shift={} keycode={key_code_u32}",
                                    mods.logo,
                                    mods.ctrl,
                                    mods.alt,
                                    mods.shift
                                );
                            }
                        }
                        if let Some(udev) = state.udev.as_mut() {
                            udev.intercepted_keys = intercepted;
                        }
                        result
                    },
                );
            }
            InputEvent::PointerMotion { event, .. } => {
                let serial = SCOUNTER.next_serial();
                let bounds = self.screen_bounds();
                // e21s03: touchpad flip_x/flip_y negate deltas here, at
                // the one door every motion event walks through.
                let (flip_x, flip_y) = self.touchpad_flip_for(&event.device().name());
                let delta = event.delta();
                let delta = Point::<f64, Logical>::from(flipped_motion_delta(
                    (delta.x, delta.y),
                    flip_x,
                    flip_y,
                ));
                // e23s01: locked pointer — relative deltas only, warp
                // back to the lock point, no absolute motion leaves
                // the compositor while a game holds the pointer.
                if let Some(locked_surface) = self.locked_pointer_surface.clone() {
                    let pointer = self.seat.get_pointer().unwrap();
                    let still_locked =
                        smithay::wayland::pointer_constraints::with_pointer_constraint(
                            &locked_surface,
                            &pointer,
                            |constraint| constraint.is_some_and(|c| c.is_active()),
                        );
                    if still_locked {
                        let warp = self
                            .locked_warp_point
                            .unwrap_or_else(|| self.udev.as_ref().unwrap().pointer_location);
                        let origin = self.surface_screen_origin(&locked_surface);
                        let local = Point::from((warp.x - origin.x, warp.y - origin.y));
                        pointer.relative_motion(
                            self,
                            Some((locked_surface, local)),
                            &smithay::input::pointer::RelativeMotionEvent {
                                delta,
                                delta_unaccel: delta,
                                utime: event.time_msec() as u64 * 1000,
                            },
                        );
                        self.udev.as_mut().unwrap().pointer_location = warp;
                        self.redraw_needed = true;
                        pointer.frame(self);
                        return;
                    }
                    // Lock ended (unlock/destroy): restore the cursor.
                    tracing::info!(
                        "pointer lock ended for window {:?}",
                        crate::window_id_of(&locked_surface)
                    );
                    self.release_pointer_lock();
                }
                let moved = self.udev.as_ref().unwrap().pointer_location + delta;
                let (x, y) = wm::clamp_point_to_bounds(bounds, (moved.x, moved.y));
                let mut pointer_location = Point::<f64, Logical>::from((x, y));
                self.udev.as_mut().unwrap().pointer_location = pointer_location;
                self.wm
                    .sync_pointer_output((pointer_location.x, pointer_location.y));
                drag_update(self, pointer_location);
                update_resize_cursor(self);
                self.redraw_needed = true;
                // Diagnostics: ~1 Hz pointer position in the log (helps spot a
                // stuck/invisible cursor); drop when focus is stable.
                if event.time_msec() % 1000 < 16 {
                    tracing::debug!(
                        "pointer at ({:.0},{:.0}) focus {:?}",
                        pointer_location.x,
                        pointer_location.y,
                        self.udev.as_ref().unwrap().pointer_focus
                    );
                }
                let focus = pointer_focus(self, pointer_location);
                let pointer = self.seat.get_pointer().unwrap();
                // e23s01: confined/locked constraints on the focus
                // surface. Locked activates + warps + suppresses
                // absolute motion; confined clamps and also gets
                // relative deltas.
                let mut skip_absolute = false;
                if let Some((focus_surface, _)) = &focus {
                    use smithay::wayland::pointer_constraints::PointerConstraint;
                    enum ConstraintProbe {
                        Locked,
                        Confined(Option<Rectangle<i32, Logical>>),
                    }
                    let probe = smithay::wayland::pointer_constraints::with_pointer_constraint(
                        focus_surface,
                        &pointer,
                        |constraint| {
                            let constraint = constraint?;
                            match &*constraint {
                                PointerConstraint::Locked(_) => Some(ConstraintProbe::Locked),
                                PointerConstraint::Confined(confined) => {
                                    Some(ConstraintProbe::Confined(
                                        confined.region().and_then(crate::constraint_region_bbox),
                                    ))
                                }
                            }
                        },
                    );
                    match probe {
                        Some(ConstraintProbe::Locked)
                            if self
                                .seat
                                .get_keyboard()
                                .and_then(|k| k.current_focus())
                                .as_ref()
                                != Some(focus_surface) => {}
                        Some(ConstraintProbe::Locked) => {
                            smithay::wayland::pointer_constraints::with_pointer_constraint(
                                focus_surface,
                                &pointer,
                                |constraint| {
                                    if let Some(constraint) = constraint {
                                        constraint.activate();
                                    }
                                },
                            );
                            let warp_target =
                                smithay::wayland::pointer_constraints::with_pointer_constraint(
                                    focus_surface,
                                    &pointer,
                                    |constraint| {
                                        constraint.and_then(|c| Self::local_warp_target(&c))
                                    },
                                )
                                .map(|p| self.surface_to_screen_point(focus_surface, p));
                            let warp = lock_warp_point(None, warp_target, pointer_location);
                            self.locked_pointer_surface = Some(focus_surface.clone());
                            self.locked_warp_point = Some(warp);
                            if let Some(udev) = self.udev.as_mut() {
                                udev.client_cursor_image =
                                    smithay::input::pointer::CursorImageStatus::Hidden;
                                udev.cursor_image =
                                    smithay::input::pointer::CursorImageStatus::Hidden;
                            }
                            let origin = self.surface_screen_origin(focus_surface);
                            let local = Point::from((warp.x - origin.x, warp.y - origin.y));
                            pointer.relative_motion(
                                self,
                                Some((focus_surface.clone(), local)),
                                &smithay::input::pointer::RelativeMotionEvent {
                                    delta,
                                    delta_unaccel: delta,
                                    utime: event.time_msec() as u64 * 1000,
                                },
                            );
                            pointer_location = warp;
                            self.udev.as_mut().unwrap().pointer_location = warp;
                            skip_absolute = true;
                        }
                        Some(ConstraintProbe::Confined(bbox)) => {
                            smithay::wayland::pointer_constraints::with_pointer_constraint(
                                focus_surface,
                                &pointer,
                                |constraint| {
                                    if let Some(constraint) = constraint {
                                        constraint.activate();
                                    }
                                },
                            );
                            let origin = self.surface_screen_origin(focus_surface);
                            if let Some(bbox) = bbox {
                                let region = Rectangle::<f64, Logical>::new(
                                    Point::from((
                                        origin.x + bbox.loc.x as f64,
                                        origin.y + bbox.loc.y as f64,
                                    )),
                                    Size::from((bbox.size.w as f64, bbox.size.h as f64)),
                                );
                                pointer_location = clamp_point_to_region(pointer_location, region);
                                self.udev.as_mut().unwrap().pointer_location = pointer_location;
                            }
                            let local = Point::from((
                                pointer_location.x - origin.x,
                                pointer_location.y - origin.y,
                            ));
                            pointer.relative_motion(
                                self,
                                Some((focus_surface.clone(), local)),
                                &smithay::input::pointer::RelativeMotionEvent {
                                    delta,
                                    delta_unaccel: delta,
                                    utime: event.time_msec() as u64 * 1000,
                                },
                            );
                        }
                        None => {}
                    }
                }
                if !skip_absolute {
                    pointer.motion(
                        self,
                        focus,
                        &MotionEvent {
                            location: pointer_location,
                            serial,
                            time: event.time_msec(),
                        },
                    );
                }
                pointer.frame(self);
                hover_focus(self);
            }
            InputEvent::PointerMotionAbsolute { event, .. } => {
                // Absolute coordinates are relative to the union's origin and
                // extent, not to a single imaginary screen at (0,0).
                let bounds = self.screen_bounds();
                let raw = Point::<f64, Logical>::from((
                    bounds.x as f64 + event.x_transformed(bounds.width as i32),
                    bounds.y as f64 + event.y_transformed(bounds.height as i32),
                ));
                let (x, y) = wm::clamp_point_to_bounds(bounds, (raw.x, raw.y));
                let location = Point::<f64, Logical>::from((x, y));
                let serial = SCOUNTER.next_serial();
                self.udev.as_mut().unwrap().pointer_location = location;
                self.wm.sync_pointer_output((location.x, location.y));
                drag_update(self, location);
                update_resize_cursor(self);
                // Same-class sibling of the freeze above: moving the pointer is
                // the user waiting for a new cursor pixel. Without this flag the
                // location updates in memory and no flip is ever queued, so an
                // absolute (tablet/touchpad-mapped) pointer could sit frozen
                // while the compositor believes it has nothing to do.
                self.redraw_needed = true;
                let focus = pointer_focus(self, location);
                let pointer = self.seat.get_pointer().unwrap();
                pointer.motion(
                    self,
                    focus,
                    &MotionEvent {
                        location,
                        serial,
                        time: event.time_msec(),
                    },
                );
                pointer.frame(self);
                hover_focus(self);
            }
            InputEvent::PointerButton { event, .. } => {
                let button = event.button_code();
                let button_state =
                    smithay::reexports::wayland_server::protocol::wl_pointer::ButtonState::from(
                        event.state(),
                    );
                crate::prune_dead_windows(self);
                // Whether this button belongs to a compositor drag and must not
                // be delivered to any client surface. Early-return paths (popups,
                // dock) forward their own events and never reach the assignment.
                let swallow_client_button: bool;
                if button_state
                    == smithay::reexports::wayland_server::protocol::wl_pointer::ButtonState::Pressed
                {
                    let location = self.udev.as_ref().unwrap().pointer_location;
                    // A click on the seam belongs to the monitor the cursor is
                    // actually on, not the one it was on at the last motion.
                    self.wm.sync_pointer_output((location.x, location.y));
                    // Refresh pointer focus first: the pointer may have been sitting
                    // still since the layout/workspace under it changed.
                    let serial = SCOUNTER.next_serial();
                    let focus = pointer_focus(self, location);
                    // A non-grabbing menu must also bypass the underlying frame and dock.
                    let popup_click = self.popup_grab.is_none() && popup_at(self, location).is_some();
                    // A press on an Overlay/Top layer (bar, launcher, OSD) belongs
                    // to that surface, not to whatever window it happens to cover.
                    // Without this the click-to-focus path below stole focus from
                    // the bar and started drags on hidden window handles.
                    let layer_click = focus
                        .as_ref()
                        .and_then(|(surface, _)| layer_root_for_surface(self, surface))
                        .filter(|layer| {
                            matches!(layer.layer(), WlrLayer::Overlay | WlrLayer::Top)
                        });
                    let pointer = self.seat.get_pointer().unwrap();
                    pointer.motion(
                        self,
                        focus,
                        &MotionEvent {
                            location,
                            serial,
                            time: event.time_msec(),
                        },
                    );
                    pointer.frame(self);

                    // e13s01: while locked the press (motion already targeted
                    // the lock surface via pointer_focus) goes straight to the
                    // lock client — no titlebar buttons, dock, Super+drag or
                    // click-to-focus behind the curtain. The lock screen is
                    // not a suggestion box.
                    if self.session_locked || popup_click {
                        let pointer = self.seat.get_pointer().unwrap();
                        pointer.button(
                            self,
                            &ButtonEvent {
                                button,
                                state: button_state.try_into().unwrap(),
                                serial: SCOUNTER.next_serial(),
                                time: event.time_msec(),
                            },
                        );
                        pointer.frame(self);
                        return;
                    }

                    let mods = self.udev.as_ref().unwrap().last_mods;
                    // Popup grab active: clicks inside the popup belong to it, a
                    // click anywhere else dismisses it (xdg-shell popup grab). This
                    // port follows Hyprland's seat-grab behaviour: outside press ->
                    // popup_done + focus back to the owning toplevel.
                    if let Some(popup) = self.popup_grab.clone() {
                        let inside = crate::popup_screen_rect(self, &popup)
                            .map(|rect| crate::rect_contains(rect, location.x, location.y))
                            .unwrap_or(false);
                        if inside {
                            // motion() above already targeted the popup surface, so
                            // the button is delivered to the client with popup-local
                            // coordinates.
                            let pointer = self.seat.get_pointer().unwrap();
                            pointer.button(
                                self,
                                &ButtonEvent {
                                    button,
                                    state: button_state.try_into().unwrap(),
                                    serial: SCOUNTER.next_serial(),
                                    time: event.time_msec(),
                                },
                            );
                            pointer.frame(self);
                            return;
                        }
                        // Outside: dismiss. popup_done tells the client its menu was
                        // closed; without it GTK keeps waiting for input that never
                        // comes (and the whole app looks like it froze — fun times).
                        // Then give keyboard focus back to the toplevel.
                        if popup.alive() {
                            popup.send_popup_done();
                        }
                        self.popup_grab = None;
                        let owner = crate::popup_owner_window(self, &popup);
                        keyboard_focus_set(self, owner.or(self.wm.focused_id()));
                        self.redraw_needed = true;
                        tracing::info!(
                            "popup dismissed on click outside at ({:.0},{:.0}) owner={owner:?}",
                            location.x,
                            location.y
                        );
                        // Don't forward this click to any surface — the popup is gone.
                        let pointer = self.seat.get_pointer().unwrap();
                        pointer.button(
                            self,
                            &ButtonEvent {
                                button,
                                state: button_state.try_into().unwrap(),
                                serial: SCOUNTER.next_serial(),
                                time: event.time_msec(),
                            },
                        );
                        pointer.frame(self);
                        return;
                    }
                    if let Some(layer) = layer_click {
                        // OnDemand layers (fuzzel, launcher menus) ask for
                        // keyboard on click; passive bars must leave the app's
                        // focus alone.
                        if layer.can_receive_keyboard_focus() {
                            let surface = layer.wl_surface().clone();
                            if let Some(keyboard) = self.seat.get_keyboard() {
                                keyboard.set_focus(self, Some(surface), SCOUNTER.next_serial());
                            }
                            keyboard_focus_set_layer(self);
                        }
                        tracing::debug!(
                            "click at ({:.0},{:.0}) -> layer {:?}",
                            location.x,
                            location.y,
                            layer.layer()
                        );
                    } else {
                        if mods.logo && (button == BTN_LEFT || button == BTN_RIGHT) {
                            // Super+drag keeps the old shortcut: left moves, right
                            // resizes from the bottom-right corner.
                            if let Some(id) = self.wm.window_at((location.x, location.y), self.wm.border_size())
                                && self.wm.window(id).is_some_and(|w| w.mode.presentation == wm::Presentation::Normal) {
                                    let rect = self.wm.window(id).unwrap().target_rect;
                                    let window = self.wm.window(id).unwrap();
                                    let floating = window.mode.placement == wm::Placement::Floating;
                                    let dwindle = self.wm.output(window.output).is_some_and(|out| out.tiling_layout == wm::TilingLayout::Dwindle);
                                    let split = if !floating && button == BTN_RIGHT {
                                        self.wm.dwindle_resize_edge(window.output, (location.x, location.y))
                                    } else { None };
                                    if floating || (dwindle && (button == BTN_LEFT || split.is_some())) {
                                    self.udev.as_mut().unwrap().drag = Some(DragState {
                                        window: id,
                                        mode: match (floating, button) {
                                            (true, BTN_LEFT) => DragMode::Move,
                                            (true, _) => DragMode::Resize,
                                            (false, BTN_LEFT) => DragMode::TiledMove,
                                            (false, _) => DragMode::TilingSplit,
                                        },
                                        start: location,
                                        orig_rect: rect,
                                        button,
                                        edge: wm::ResizeEdge::SouthEast,
                                        split,
                                        armed: false,
                                        cancelled: false,
                                    });
                                    }
                                }
                        } else if let Some(id) = self.wm.window_at((location.x, location.y), self.wm.border_size())
                            && let Some(window) = self.wm.window(id) {
                            // Priority on a plain press: titlebar buttons, then frame
                            // edges, then the free titlebar (move). Buttons win so the
                            // 6px grab zone can never swallow close/maximize/minimize.
                            let rect = window.target_rect;
                            let mode = window.mode;
                            let output = window.output;
                            let titlebar_height = self.wm.titlebar_height_for(window);
                            let tb = titlebar_height as f64;
                            let in_titlebar = location.y >= rect.y as f64 - tb && location.y < rect.y as f64
                                && location.x >= rect.x as f64 && location.x < rect.x as f64 + rect.width as f64;
                            let titlebar_button = if !in_titlebar || button != BTN_LEFT {
                                None
                            } else if let Some(config) = &self.wm.titlebar {
                                config.layout(rect, titlebar_height, &window.app_id).buttons.at((location.x, location.y))
                            } else {
                                wm::titlebar_button_at_point(rect, titlebar_height, (location.x, location.y))
                            };
                            let input = self.udev.as_mut().unwrap();
                            let previous = input.title_click.take();
                            if let Some(action) = titlebar_button {
                                // Activate on release, so dragging out cancels a close.
                                input.title_press = Some((id, action));
                                self.redraw_needed = true;
                                return;
                            }
                            if in_titlebar && let Some(cfg) = self.wm.titlebar.as_ref() {
                                let action = match button {
                                    BTN_MIDDLE => cfg.middle_click,
                                    BTN_RIGHT => cfg.right_click,
                                    BTN_LEFT if previous.is_some_and(|(old, at, p)| {
                                        old == id && at.elapsed() < Duration::from_millis(400)
                                            && (p.x-location.x).hypot(p.y-location.y) < 5.0
                                    }) => cfg.double_click,
                                    BTN_LEFT => {
                                        input.title_click = Some((id, Instant::now(), location));
                                        None
                                    }
                                    _ => None,
                                };
                                if let Some(action) = action {
                                    input.consumed_title_button = Some(button);
                                    apply_titlebar_action(self, id, action);
                                    return;
                                }
                            }
                            if in_titlebar && button != BTN_LEFT {
                                input.consumed_title_button = Some(button);
                                return;
                            } else if mode.placement == wm::Placement::Tiled
                                && mode.presentation == wm::Presentation::Normal {
                                // Internal boundaries own a 6px grab zone. Outer
                                // frame and window centres fall through to focus.
                                let rects = self.wm.tiled_split_rects(output);
                                let split = wm::tiling_split_edge_at(
                                    &rects, (location.x, location.y), RESIZE_HANDLE_PADDING as f64,
                                );
                                if let Some(split) = split {
                                    self.udev.as_mut().unwrap().drag = Some(DragState {
                                        window: id,
                                        mode: DragMode::TilingSplit,
                                        start: location,
                                        orig_rect: rect,
                                        button,
                                        edge: wm::ResizeEdge::SouthEast,
                                        split: Some(split),
                                        armed: false,
                                        cancelled: false,
                                    });
                                }
                            } else if mode.placement == wm::Placement::Floating
                                && mode.presentation == wm::Presentation::Normal {
                                let frame = wm::outer_frame(rect, self.wm.border_size(), titlebar_height);
                                if let Some(edge) = wm::resize_edge_at(
                                    frame,
                                    (location.x, location.y),
                                    RESIZE_HANDLE_PADDING,
                                ) {
                                    self.udev.as_mut().unwrap().drag = Some(DragState {
                                        window: id,
                                        mode: DragMode::Resize,
                                        start: location,
                                        orig_rect: rect,
                                        button,
                                        edge,
                                        split: None,
                                        armed: false,
                                        cancelled: false,
                                    });
                                } else if in_titlebar {
                                    self.udev.as_mut().unwrap().drag = Some(DragState {
                                        window: id,
                                        mode: DragMode::Move,
                                        start: location,
                                        orig_rect: rect,
                                        button,
                                        edge: wm::ResizeEdge::SouthEast,
                                        split: None,
                                        armed: false,
                                        cancelled: false,
                                    });
                                }
                            }
                        }
                        // Dock bar click-to-focus / toggle-minimize. Hit-test
                        // the strip of the output the pointer is actually on,
                        // not the primary output's, so a second monitor's dock
                        // does not steal clicks meant for its windows.
                        let dock_output = self
                            .wm
                            .output_for_point(location.x as i32, location.y as i32)
                            .or_else(|| self.wm.focused_output_id());
                        let dock = dock_output.and_then(|id| self.wm.dock_strip(id));
                        if let (Some(id), Some(strip)) = (dock_output, dock)
                            && crate::rect_contains(strip, location.x, location.y)
                        {
                                    let entries = self.wm.dock_entries_for(id);
                                    let n = entries.len();
                                    if n > 0 {
                                        let seg_w = strip.width as f64 / n as f64;
                                        let idx = ((location.x - strip.x as f64) / seg_w).floor() as usize;
                                        let idx = idx.min(n.saturating_sub(1));
                                        if let Some(entry) = entries.get(idx) {
                                            if button == BTN_LEFT {
                                                // Left click: focus, restoring from minimized if needed.
                                                self.wm.focus_window_or_restore(entry.id);
                                            } else if button == BTN_RIGHT {
                                                // Right click: toggle minimize.
                                                self.wm.toggle_minimize(entry.id);
                                            }
                                            // Push the new focus/state to the client. Without this a
                                            // restored dock window keeps stale xdg states on screen.
                                            crate::apply_layout(self);
                                            // Skip normal click-to-focus on windows behind the dock.
                                            let pointer = self.seat.get_pointer().unwrap();
                                            pointer.button(
                                                self,
                                                &ButtonEvent {
                                                    button,
                                                    state: button_state.try_into().unwrap(),
                                                    serial: SCOUNTER.next_serial(),
                                                    time: event.time_msec(),
                                                },
                                            );
                                            pointer.frame(self);
                                            return;
                                        }
                                    }
                        }
                        // click to focus + wl_keyboard enter (empty clicks keep focus)
                        let id = self.wm.window_at((location.x, location.y), self.wm.border_size());
                        if let Some(id) = id {
                            self.wm.focus_window(id);
                        }
                        let hit_rect = id.and_then(|id| self.wm.window(id)).map(|w| w.target_rect);
                        tracing::debug!(
                            "click at ({:.0},{:.0}) -> window {id:?} rect {hit_rect:?}",
                            location.x,
                            location.y
                        );
                        if let Some(id) = id {
                            keyboard_focus_set(self, Some(id));
                        }
                    }
                    // Any drag started above belongs to eswm, not the client.
                    swallow_client_button =
                        drag_consumes_button(self.udev.as_ref().unwrap().drag, button);
                } else {
                    if self.udev.as_ref().unwrap().consumed_title_button == Some(button) {
                        self.udev.as_mut().unwrap().consumed_title_button = None;
                        return;
                    }
                    if button == BTN_LEFT
                        && let Some((id, action)) = self.udev.as_mut().unwrap().title_press.take()
                    {
                        self.redraw_needed = true;
                        let p = self.udev.as_ref().unwrap().pointer_location;
                        if !self.session_locked
                            && popup_at(self,p).is_none()
                            && layer_surface_under(self,p,WlrLayer::Overlay).is_none()
                            && layer_surface_under(self,p,WlrLayer::Top).is_none()
                            && self.wm.window_at((p.x,p.y),self.wm.border_size()) == Some(id)
                            && let Some(w) = self.wm.window(id)
                        {
                            let h = self.wm.titlebar_height_for(w);
                            let hit = match &self.wm.titlebar {
                                Some(cfg) => cfg.layout(w.target_rect,h,&w.app_id).buttons.at((p.x,p.y)),
                                None => wm::titlebar_button_at_point(w.target_rect,h,(p.x,p.y)),
                            };
                            if hit == Some(action) { apply_titlebar_action(self,id,action); }
                        }
                        return;
                    }
                    // release: end drag if it matches this button, and swallow the
                    // matching client-facing release (its press was swallowed too).
                    swallow_client_button =
                        drag_consumes_button(self.udev.as_ref().unwrap().drag, button);
                    if swallow_client_button
                        && let Some(drag) = self.udev.as_mut().unwrap().drag.take()
                        && matches!(drag.mode, DragMode::TiledMove)
                        && drag.armed && !drag.cancelled && !self.session_locked
                    {
                        let pos = self.udev.as_ref().unwrap().pointer_location;
                        if self.wm.move_dwindle_window(drag.window, (pos.x, pos.y)) {
                            crate::apply_layout(self);
                        }
                    }
                    // e13s01: a release that lands after lock() must not leak
                    // to whatever surface held pointer focus before the lock —
                    // re-target the lock surface first, like the press path.
                    if self.session_locked {
                        let location = self.udev.as_ref().unwrap().pointer_location;
                        let focus = pointer_focus(self, location);
                        let pointer = self.seat.get_pointer().unwrap();
                        pointer.motion(
                            self,
                            focus,
                            &MotionEvent {
                                location,
                                serial: SCOUNTER.next_serial(),
                                time: event.time_msec(),
                            },
                        );
                        pointer.frame(self);
                        pointer.button(
                            self,
                            &ButtonEvent {
                                button,
                                state: button_state.try_into().unwrap(),
                                serial: SCOUNTER.next_serial(),
                                time: event.time_msec(),
                            },
                        );
                        pointer.frame(self);
                        return;
                    }
                }
                update_resize_cursor(self);
                if !swallow_client_button {
                    let pointer = self.seat.get_pointer().unwrap();
                    pointer.button(
                        self,
                        &ButtonEvent {
                            button,
                            state: button_state.try_into().unwrap(),
                            serial: SCOUNTER.next_serial(),
                            time: event.time_msec(),
                        },
                    );
                    pointer.frame(self);
                }
            }
            InputEvent::PointerAxis { event, .. } => {
                let horizontal_amount =
                    event.amount(input::Axis::Horizontal).unwrap_or_else(|| {
                        event.amount_v120(input::Axis::Horizontal).unwrap_or(0.0) * 15.0 / 120.
                    });
                let vertical_amount = event.amount(input::Axis::Vertical).unwrap_or_else(|| {
                    event.amount_v120(input::Axis::Vertical).unwrap_or(0.0) * 15.0 / 120.
                });
                let horizontal_discrete = event.amount_v120(input::Axis::Horizontal);
                let vertical_discrete = event.amount_v120(input::Axis::Vertical);

                // e21s03: scroll_factor scales continuous amounts per
                // device; discrete v120 wheel steps stay unscaled in v1.
                let scroll_factor = self.scroll_factor_for(&event.device().name());
                let horizontal_amount = scaled_axis_amount(horizontal_amount, scroll_factor);
                let vertical_amount = scaled_axis_amount(vertical_amount, scroll_factor);

                let mut frame = AxisFrame::new(event.time_msec()).source(event.source());
                if horizontal_amount != 0.0 {
                    frame = frame.value(input::Axis::Horizontal, horizontal_amount);
                    if let Some(discrete) = horizontal_discrete {
                        frame = frame.v120(input::Axis::Horizontal, discrete as i32);
                    }
                }
                if vertical_amount != 0.0 {
                    frame = frame.value(input::Axis::Vertical, vertical_amount);
                    if let Some(discrete) = vertical_discrete {
                        frame = frame.v120(input::Axis::Vertical, discrete as i32);
                    }
                }
                // Scroll must follow the surface actually under the pointer even
                // when the layout changed while the pointer sat still. The
                // button/motion paths refresh first; axis used to trust a stale
                // focus (BUG-2026-11-24-LAYER-INPUT).
                let location = self.udev.as_ref().unwrap().pointer_location;
                let expected = pointer_focus(self, location);
                let pointer = self.seat.get_pointer().unwrap();
                let current = pointer.current_focus();
                match &expected {
                    Some((surface, origin)) if current.as_ref() != Some(surface) => {
                        pointer.motion(
                            self,
                            Some((surface.clone(), *origin)),
                            &MotionEvent {
                                location,
                                serial: SCOUNTER.next_serial(),
                                time: event.time_msec(),
                            },
                        );
                        pointer.frame(self);
                    }
                    None if current.is_some() => {
                        pointer.motion(
                            self,
                            None,
                            &MotionEvent {
                                location,
                                serial: SCOUNTER.next_serial(),
                                time: event.time_msec(),
                            },
                        );
                        pointer.frame(self);
                    }
                    _ => {}
                }
                let pointer = self.seat.get_pointer().unwrap();
                pointer.axis(self, frame);
                pointer.frame(self);
            }
            // e29s01: touchpad gestures. The tracker always runs;
            // forwarding happens unless a bind claimed the sequence
            // at begin (e29s02 sets `consumed`), so clients keep
            // their own gestures (browser pinch-zoom) by default.
            InputEvent::GestureSwipeBegin { event, .. } => {
                let fingers = event.fingers();
                self.cancel_touchpad();
                let run = crate::gesture::Run::begin(self, fingers, false, event.time_msec());
                let consumed = run.consumed();
                if let Some(udev) = self.udev.as_mut() {
                    udev.gesture = Some(run);
                }
                if !consumed {
                    let pointer = self.seat.get_pointer().unwrap();
                    pointer.gesture_swipe_begin(
                        self,
                        &GestureSwipeBeginEvent {
                            serial: SCOUNTER.next_serial(),
                            time: event.time_msec(),
                            fingers,
                        },
                    );
                }
            }
            InputEvent::GestureSwipeUpdate { event, .. } => {
                let (dx, dy) = (event.delta_x(), event.delta_y());
                let Some(mut run) = self.udev.as_mut().and_then(|u| u.gesture.take()) else {
                    return;
                };
                let pending = run.consumed();
                run.update(
                    self,
                    crate::gesture::Sample {
                        dx,
                        dy,
                        scale: 1.,
                        rotation: 0.,
                        time: event.time_msec(),
                    },
                );
                let consumed = run.consumed();
                if pending && !consumed {
                    self.seat.get_pointer().unwrap().gesture_swipe_begin(
                        self,
                        &GestureSwipeBeginEvent {
                            serial: SCOUNTER.next_serial(),
                            time: run.start,
                            fingers: run.fingers(),
                        },
                    );
                }
                let delta = if pending {
                    (run.pending.dx, run.pending.dy)
                } else {
                    (dx, dy)
                };
                self.udev.as_mut().unwrap().gesture = Some(run);
                if !consumed {
                    let pointer = self.seat.get_pointer().unwrap();
                    pointer.gesture_swipe_update(
                        self,
                        &GestureSwipeUpdateEvent {
                            time: event.time_msec(),
                            delta: delta.into(),
                        },
                    );
                }
            }
            InputEvent::GestureSwipeEnd { event, .. } => {
                let cancelled = event.cancelled();
                let Some(run) = self.udev.as_mut().and_then(|u| u.gesture.take()) else {
                    return;
                };
                let consumed = run.consumed();
                run.finish(self, cancelled, event.time_msec());
                if !consumed {
                    let pointer = self.seat.get_pointer().unwrap();
                    pointer.gesture_swipe_end(
                        self,
                        &GestureSwipeEndEvent {
                            serial: SCOUNTER.next_serial(),
                            time: event.time_msec(),
                            cancelled,
                        },
                    );
                }
            }
            InputEvent::GesturePinchBegin { event, .. } => {
                let fingers = event.fingers();
                self.cancel_touchpad();
                let run = crate::gesture::Run::begin(self, fingers, true, event.time_msec());
                let consumed = run.consumed();
                if let Some(udev) = self.udev.as_mut() {
                    udev.gesture = Some(run);
                }
                if !consumed {
                    let pointer = self.seat.get_pointer().unwrap();
                    pointer.gesture_pinch_begin(
                        self,
                        &GesturePinchBeginEvent {
                            serial: SCOUNTER.next_serial(),
                            time: event.time_msec(),
                            fingers,
                        },
                    );
                }
            }
            InputEvent::GesturePinchUpdate { event, .. } => {
                let (dx, dy) = (event.delta_x(), event.delta_y());
                let scale = event.scale();
                let Some(mut run) = self.udev.as_mut().and_then(|u| u.gesture.take()) else {
                    return;
                };
                let pending = run.consumed();
                run.update(
                    self,
                    crate::gesture::Sample {
                        dx,
                        dy,
                        scale,
                        rotation: event.rotation(),
                        time: event.time_msec(),
                    },
                );
                let consumed = run.consumed();
                if pending && !consumed {
                    self.seat.get_pointer().unwrap().gesture_pinch_begin(
                        self,
                        &GesturePinchBeginEvent {
                            serial: SCOUNTER.next_serial(),
                            time: run.start,
                            fingers: run.fingers(),
                        },
                    );
                }
                let delta = if pending {
                    (run.pending.dx, run.pending.dy)
                } else {
                    (dx, dy)
                };
                let rotation = if pending {
                    run.pending.rotation
                } else {
                    event.rotation()
                };
                self.udev.as_mut().unwrap().gesture = Some(run);
                if !consumed {
                    let pointer = self.seat.get_pointer().unwrap();
                    pointer.gesture_pinch_update(
                        self,
                        &GesturePinchUpdateEvent {
                            time: event.time_msec(),
                            delta: delta.into(),
                            scale,
                            rotation,
                        },
                    );
                }
            }
            InputEvent::GesturePinchEnd { event, .. } => {
                let cancelled = event.cancelled();
                let Some(run) = self.udev.as_mut().and_then(|u| u.gesture.take()) else {
                    return;
                };
                let consumed = run.consumed();
                run.finish(self, cancelled, event.time_msec());
                if !consumed {
                    let pointer = self.seat.get_pointer().unwrap();
                    pointer.gesture_pinch_end(
                        self,
                        &GesturePinchEndEvent {
                            serial: SCOUNTER.next_serial(),
                            time: event.time_msec(),
                            cancelled,
                        },
                    );
                }
            }
            // e29s01: hold gestures forward only — no binds this epic.
            InputEvent::GestureHoldBegin { event, .. } => {
                let pointer = self.seat.get_pointer().unwrap();
                pointer.gesture_hold_begin(
                    self,
                    &GestureHoldBeginEvent {
                        serial: SCOUNTER.next_serial(),
                        time: event.time_msec(),
                        fingers: event.fingers(),
                    },
                );
            }
            InputEvent::GestureHoldEnd { event, .. } => {
                let pointer = self.seat.get_pointer().unwrap();
                pointer.gesture_hold_end(
                    self,
                    &GestureHoldEndEvent {
                        serial: SCOUNTER.next_serial(),
                        time: event.time_msec(),
                        cancelled: event.cancelled(),
                    },
                );
            }
            InputEvent::DeviceRemoved { .. } => {
                // e29s01: a pad unplugged mid-swipe sends no end
                // event; drop the tracker instead of haunting us.
                self.cancel_touchpad();
            }
            _ => {
                // touch/tablet intentionally unsupported until M5
            }
        }
    }

    /// Pointer travel area is the union of actual output rects. Summing widths
    /// treated two side-by-side monitors as one very wide, very short screen.
    fn screen_bounds(&self) -> wm::Rect {
        self.wm.outputs_bounds().unwrap_or(wm::Rect {
            x: 0,
            y: 0,
            width: 1,
            height: 1,
        })
    }

    fn device_added(&mut self, node: DrmNode, path: &Path) -> Result<(), DeviceAddError> {
        let udev = self.udev.as_mut().unwrap();
        let fd = udev
            .session
            .open(
                path,
                OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOCTTY | OFlags::NONBLOCK,
            )
            .map_err(|err| DeviceAddError::DeviceOpen(err.to_string()))?;
        let fd = DrmDeviceFd::new(DeviceFd::from(fd));
        // Repeat the ioctl smithay just tried in DrmDeviceFd::new. Re-acquiring
        // an already-held master is a no-op (smithay does it in activate too);
        // a failure here means this card can never do a drop-time restore.
        // Assumption: nothing can change master between the two adjacent calls.
        // Divergence would mirror smithay's private flag incorrectly and
        // reintroduce a double release at drop. — DRM-RESTORE-PERMISSION
        let drm_master = smithay::reexports::drm::Device::acquire_master_lock(&fd).is_ok();

        let (drm, notifier) =
            DrmDevice::new(fd.clone(), true).map_err(DeviceAddError::DrmDevice)?;
        let gbm = GbmDevice::new(fd).map_err(DeviceAddError::GbmDevice)?;

        let registration_token = self
            .handle
            .as_ref()
            .unwrap()
            .clone()
            .insert_source(
                notifier,
                move |event, metadata, data: &mut State| match event {
                    DrmEvent::VBlank(crtc) => data.frame_finish(node, crtc, metadata),
                    DrmEvent::Error(error) => error!("{error:?}"),
                },
            )
            .unwrap();

        let mut try_initialize_gpu = || {
            let display = unsafe { EGLDisplay::new(gbm.clone()).map_err(DeviceAddError::AddNode)? };
            let egl_device =
                EGLDevice::device_for_display(&display).map_err(DeviceAddError::AddNode)?;

            if egl_device.is_software() {
                return Err(DeviceAddError::NoRenderNode);
            }

            let render_node = egl_device
                .try_get_render_node()
                .ok()
                .flatten()
                .unwrap_or(node);
            self.udev
                .as_mut()
                .unwrap()
                .gpus
                .as_mut()
                .add_node(render_node, gbm.clone())
                .map_err(DeviceAddError::AddNode)?;

            // Also add the primary node for GPUs like NVIDIA that need EGL_WL_bind_wayland_display on primary
            if render_node != node {
                self.udev
                    .as_mut()
                    .unwrap()
                    .gpus
                    .as_mut()
                    .add_node(node, gbm.clone())
                    .map_err(DeviceAddError::AddNode)?;
            }

            Ok::<DrmNode, DeviceAddError>(render_node)
        };

        let render_node = try_initialize_gpu()
            .inspect_err(|err| warn!(?err, "failed to initialize gpu"))
            .ok();

        let allocator = render_node
            .is_some()
            .then(|| {
                GbmAllocator::new(
                    gbm.clone(),
                    GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT,
                )
            })
            .or_else(|| {
                let primary = self.udev.as_ref().unwrap().primary_gpu;
                self.udev
                    .as_ref()
                    .unwrap()
                    .backends
                    .get(&primary)
                    .or_else(|| {
                        self.udev
                            .as_ref()
                            .unwrap()
                            .backends
                            .values()
                            .find(|backend| backend.render_node == Some(primary))
                    })
                    .map(|backend| backend.drm_output_manager.allocator().clone())
            })
            .ok_or(DeviceAddError::PrimaryGpuMissing)?;

        let framebuffer_exporter = GbmFramebufferExporter::new(gbm.clone(), render_node);

        let color_formats = if std::env::var("TACIT_DISABLE_10BIT").is_ok() {
            SUPPORTED_FORMATS_8BIT_ONLY
        } else {
            SUPPORTED_FORMATS
        };
        let target = render_node.unwrap_or(self.udev.as_ref().unwrap().primary_gpu);
        // e08s01t5: a renderer failure here is a device-add failure, not a
        // compositor-wide panic. Propagate it through the existing error path.
        let mut renderer = self
            .udev
            .as_mut()
            .unwrap()
            .gpus
            .single_renderer(&target)
            .map_err(|err| DeviceAddError::Renderer(err.to_string()))?;
        let render_formats = renderer
            .as_mut()
            .egl_context()
            .dmabuf_render_formats()
            .iter()
            .filter(|format| render_node.is_some() || format.modifier == Modifier::Linear)
            .copied()
            .collect::<FormatSet>();

        let drm_output_manager = DrmOutputManager::new(
            drm,
            allocator,
            framebuffer_exporter,
            Some(gbm),
            color_formats.iter().copied(),
            render_formats,
        );

        self.udev.as_mut().unwrap().backends.insert(
            node,
            BackendData {
                registration_token,
                drm_output_manager,
                drm_scanner: DrmScanner::new(),
                render_node,
                surfaces: HashMap::new(),
                drm_master,
            },
        );

        self.device_changed(node);

        Ok(())
    }

    fn connector_connected(
        &mut self,
        node: DrmNode,
        connector: connector::Info,
        crtc: crtc::Handle,
    ) {
        let primary_gpu = self.udev.as_ref().unwrap().primary_gpu;
        let udev = self.udev.as_mut().unwrap();
        let device = match udev.backends.get_mut(&node) {
            Some(device) => device,
            None => return,
        };

        let render_node = device.render_node.unwrap_or(primary_gpu);
        let output_name = format!(
            "{}-{}",
            connector.interface().as_str(),
            connector.interface_id()
        );
        // e08s01t5: keep a dead GPU from taking down the whole compositor.
        let mut renderer = match udev.gpus.single_renderer(&render_node) {
            Ok(renderer) => renderer,
            Err(err) => {
                warn!(
                    ?err,
                    ?render_node,
                    "renderer unavailable, skipping connector {output_name}"
                );
                return;
            }
        };
        info!(?crtc, "trying to setup connector {output_name}");

        let drm_device = device.drm_output_manager.device();

        let non_desktop = drm_device
            .get_properties(connector.handle())
            .ok()
            .and_then(|props| {
                let (info, value) = props
                    .into_iter()
                    .filter_map(|(handle, value)| {
                        let info = drm_device.get_property(handle).ok()?;
                        Some((info, value))
                    })
                    .find(|(info, _)| info.name().to_str() == Ok("non-desktop"))?;
                info.value_type().convert_value(value).as_boolean()
            })
            .unwrap_or(false);

        if non_desktop {
            // e.g. VR headsets: no lease support yet, so skip them
            warn!("connector {output_name} is non-desktop, skipping");
            return;
        }

        let edid_data = drm_device
            .get_properties(connector.handle())
            .ok()
            .and_then(|props| {
                props.into_iter().find_map(|(handle, value)| {
                    let info = drm_device.get_property(handle).ok()?;
                    if info.name().to_str() == Ok("EDID") {
                        drm_device.get_property_blob(value).ok()
                    } else {
                        None
                    }
                })
            });

        let (make, model) = edid_data.as_deref().map_or_else(
            || ("Unknown".into(), "Unknown".into()),
            |edid| {
                let make =
                    crate::edid::edid_manufacturer_name(edid).unwrap_or_else(|| "Unknown".into());
                let model =
                    crate::edid::edid_monitor_name(edid).unwrap_or_else(|| "Unknown".into());
                (make, model)
            },
        );

        // e08s01t4: a connector with no modes cannot drive an output. Skip it
        // with a clear warning instead of panicking on `modes()[0]`.
        let mode_id = match preferred_mode_index(connector.modes().len(), |i| {
            connector.modes()[i]
                .mode_type()
                .contains(ModeTypeFlags::PREFERRED)
        }) {
            Some(id) => id,
            None => {
                warn!("connector {output_name} reports no modes, skipping");
                return;
            }
        };

        let drm_mode = connector.modes()[mode_id];
        let wl_mode = WlMode::from(drm_mode);

        let (phys_w, phys_h) = connector.size().unwrap_or((0, 0));
        let output = Output::new(
            output_name.clone(),
            PhysicalProperties {
                size: (phys_w as i32, phys_h as i32).into(),
                subpixel: connector.subpixel().into(),
                make,
                model,
            },
        );
        let global = output.create_global::<State>(&self.dh);

        output.set_preferred(wl_mode);
        // e08s03t5: apply the configured per-output scale before the first
        // frame; Scale::Fractional is what wl_output/fractional clients see.
        // Use the compositor's normal 1x scale until Lua configuration is
        // available. Starting at the backend's implicit scale and correcting
        // it a moment later emits two layer-shell configures (e.g. 960x581,
        // then 1920x1200); video presenters treat that as a resize loop and
        // never get a stable frame.
        let scale = self
            .input_config
            .lock()
            .unwrap()
            .output_scale(&output_name)
            .or(Some(smithay::output::Scale::Integer(1)));
        let (x, y) = resolve_output_position(&self.decoration.borrow(), &self.wm, &output_name);
        output.change_current_state(Some(wl_mode), None, scale, Some((x, y).into()));

        // register real output geometry + workspaces 1..=9 into the window manager
        // Geometry is LOGICAL (physical / scale), or arrangement at
        // fractional scales overflows right/bottom (BUG-2026-12-06).
        let mode_size = wl_mode.size;
        let (logical_w, logical_h) = wm::logical_size(
            mode_size.w.max(0) as u32,
            mode_size.h.max(0) as u32,
            scale.map(|s| s.fractional_scale()).unwrap_or(1.0),
        );
        let wm_output = self.wm.add_output(
            output_name.as_str(),
            wm::Rect {
                x,
                y,
                width: logical_w,
                height: logical_h,
            },
        );
        for i in 1..=9 {
            self.wm.add_workspace(wm_output, i, i.to_string());
        }
        self.wm.focus_workspace(wm_output, 1);

        output.user_data().insert_if_missing(|| UdevOutputId {
            device_id: node,
            crtc,
        });
        self.primary_output = Some(output.clone());
        // Every connected output gets a handle so layer surfaces can find the
        // map belonging to *their* monitor instead of the last one plugged in.
        self.layer_outputs.insert(wm_output, output.clone());

        let drm_output = match device
            .drm_output_manager
            .initialize_output::<_, EswmRenderElements<UdevRenderer<'_>>>(
                crtc,
                drm_mode,
                &[connector.handle()],
                &output,
                Some(device.drm_output_manager.device().planes(&crtc).unwrap()),
                &mut renderer,
                &DrmOutputRenderElements::default(),
            ) {
            Ok(drm_output) => drm_output,
            Err(err) => {
                warn!("failed to initialize drm output: {err:?}");
                return;
            }
        };

        let surface = SurfaceData {
            zoom_texture: None,
            dh: self.dh.clone(),
            render_node: device.render_node,
            global: Some(global),
            output: output.clone(),
            drm_output,
            last_presentation_time: None,
            vblank_throttle_timer: None,
            frame_in_flight: false,
            queued_at: None,
        };

        device.surfaces.insert(crtc, surface);

        // kick-off rendering
        let handle = self.handle.as_ref().unwrap().clone();
        handle.insert_idle(move |data: &mut State| {
            data.render(node, Some(crtc), 0);
        });
    }

    /// Re-apply configured origins once the Lua config is known (config may
    /// load after DRM outputs are created). Unconfigured outputs keep their
    /// auto-placed origin; reshuffling every monitor on reload would be a
    /// lovely way to lose every pointer grab in the building.
    pub(crate) fn apply_configured_output_positions(&mut self) {
        let configured: Vec<(String, i32, i32)> = {
            let decoration = self.decoration.borrow();
            let Some(udev) = self.udev.as_ref() else {
                return;
            };
            udev.backends
                .values()
                .flat_map(|backend| backend.surfaces.values())
                .filter_map(|surface| {
                    let name = surface.output.name();
                    decoration.output_position(&name).map(|(x, y)| (name, x, y))
                })
                .collect()
        };
        let mut moved = Vec::new();
        for (name, x, y) in configured {
            let Some(udev) = self.udev.as_ref() else {
                return;
            };
            for surface in udev.backends.values().flat_map(|b| b.surfaces.values()) {
                if surface.output.name() != name {
                    continue;
                }
                surface
                    .output
                    .change_current_state(None, None, None, Some((x, y).into()));
                if let Some(id) = self.wm.output_id_by_name(&name)
                    && let Some(output) = self.wm.output(id)
                {
                    let mut geometry = output.geometry;
                    geometry.x = x;
                    geometry.y = y;
                    moved.push((id, geometry));
                }
            }
        }
        for (id, geometry) in moved {
            self.wm.set_output_geometry(id, geometry);
        }
        if self.wm.focused_output_id().is_some() {
            let ids = self
                .wm
                .outputs()
                .map(|output| output.id)
                .collect::<Vec<_>>();
            self.wm.arrange_outputs(ids);
            crate::apply_layout(self);
        }
    }

    /// e21s03: scroll factor for the named device, touchpad-aware
    /// via the stored device list (the generic event path only
    /// knows the device by name).
    fn scroll_factor_for(&self, device_name: &str) -> f64 {
        let touchpad = self.udev.as_ref().is_some_and(|udev| {
            udev.input_devices
                .iter()
                .any(|stored| stored.name == device_name && stored.touchpad)
        });
        let config = self.input_config.lock().unwrap();
        if touchpad {
            crate::lua_state::resolve_touchpad_for(&config, device_name).scroll_factor
        } else {
            crate::lua_state::resolve_pointer_for(&config, device_name).scroll_factor
        }
    }

    /// e21s03: touchpad flip flags for the named device; non-touchpad
    /// and unknown devices never flip.
    fn touchpad_flip_for(&self, device_name: &str) -> (bool, bool) {
        let known_touchpad = self.udev.as_ref().is_some_and(|udev| {
            udev.input_devices
                .iter()
                .any(|stored| stored.name == device_name && stored.touchpad)
        });
        if !known_touchpad {
            return (false, false);
        }
        let config = self.input_config.lock().unwrap();
        let resolved = crate::lua_state::resolve_touchpad_for(&config, device_name);
        (resolved.flip_x, resolved.flip_y)
    }

    /// Apply the configured keyboard setup (e21s02): XKB parts compiled
    /// to a keymap (a raw `keymap` string still wins, e08s03t8
    /// precedence), live repeat rate/delay, and numlock-by-default.
    /// Called after the startup config load and on every reload.
    /// When the operator configured neither a raw keymap nor any XKB
    /// part, the seat's compile-time defaults (incl. XKB_DEFAULT_*
    /// env vars) stay untouched — defaults should not pick fights
    /// with the environment.
    pub(crate) fn apply_keyboard_config(&mut self) {
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };
        let config = self.input_config.lock().unwrap().clone();
        let settings = crate::lua_state::resolve_keyboard(&config);
        keyboard.change_repeat_info(settings.repeat_rate, settings.repeat_delay);

        let parts_configured = config.kb_layout.is_some()
            || config.kb_variant.is_some()
            || config.kb_model.is_some()
            || config.kb_options.is_some()
            || config.kb_rules.is_some();
        let keymap_text = if let Some(raw) = config.keymap.clone() {
            Some(Some(raw))
        } else if parts_configured {
            Some(crate::lua_state::compile_xkb_parts(&settings))
        } else {
            None
        };
        match keymap_text {
            Some(Some(text)) => match keyboard.set_keymap_from_string(self, text) {
                Ok(()) => {
                    info!("applied XKB keymap");
                    crate::queue_keyboard_layout_changed(self);
                }
                Err(err) => tracing::warn!("failed to apply XKB keymap: {err}"),
            },
            Some(None) => {
                tracing::warn!(
                    "XKB parts (layout={}, variant={}) did not compile; keeping current keymap",
                    settings.layout,
                    settings.variant
                );
            }
            None => {}
        }

        if settings.numlock_by_default {
            let mut mods = keyboard.modifier_state();
            if !mods.num_lock {
                mods.num_lock = true;
                let _ = keyboard.set_modifier_state(mods);
            }
        }
    }

    /// Re-apply the resolved pointer/touchpad settings to every
    /// connected device (e21s01). Called after a successful config
    /// reload, so toggles like `touchpad.tap` take effect without a
    /// replug or restart — devices that arrive later get the same
    /// settings at device-add through the backend callback.
    pub(crate) fn apply_input_settings(&mut self) {
        let config = self.input_config.lock().unwrap().clone();
        if let Some(udev) = self.udev.as_mut() {
            for stored in &mut udev.input_devices {
                apply_input_device(&mut stored.device, &config);
            }
        }
    }

    /// BUG-2026-12-07-GLASS-XRAY-LOOK: refresh (or reuse) one
    /// window's private backdrop — the below-stack snapshot
    /// excluding the window itself. Return frost and its matching raw
    /// source together so an overlapping lens never sees through a window.
    #[allow(clippy::too_many_arguments)]
    fn refresh_per_window_backdrop(
        backdrops: &mut HashMap<wm::WindowId, PerWindowBackdrop>,
        wm: &wm::WindowManager,
        renderer: &mut UdevRenderer<'_>,
        id: wm::WindowId,
        below_ids: &[wm::WindowId],
        placed: &[crate::PlacedWindow],
        below_layers: &[BelowLayerSurface],
        deco_scale: f64,
        out_size: Size<i32, Physical>,
        backdrop_blur: f32,
    ) -> Option<(GlesTexture, f32, Option<GlesTexture>)> {
        let mut key = crate::backdrop::BackdropKey::default();
        for t in placed.iter().filter(|t| below_ids.contains(&t.3)) {
            let commit = wm.window(t.3).map(|w| w.surface_commit_seq).unwrap_or(0);
            key.windows
                .push((t.3, commit, t.1, t.2, t.5.width as i32, t.5.height as i32));
        }
        for (surf, loc, size, commit) in below_layers {
            key.layers.push((
                surf.id().protocol_id(),
                *commit,
                loc.x,
                loc.y,
                size.w,
                size.h,
            ));
        }
        let entry = backdrops.entry(id).or_default();
        if entry.texture.is_none()
            || entry.radius != backdrop_blur
            || entry.size != out_size
            || (entry.key != key
                && backdrop_refresh_allowed(
                    backdrop_refresh_due(entry.last_refresh, Instant::now()),
                    wm.presence_animations_going(),
                ))
        {
            let mut below: Vec<(WlSurface, Point<i32, Physical>, Scale<f64>)> = Vec::new();
            for t in placed.iter().filter(|t| below_ids.contains(&t.3)) {
                below.push((
                    t.0.clone(),
                    Point::from((
                        (t.1 as f64 * deco_scale).round() as i32,
                        (t.2 as f64 * deco_scale).round() as i32,
                    )),
                    Scale {
                        x: t.6.0 * t.7.scale as f64 * deco_scale,
                        y: t.6.1 * t.7.scale as f64 * deco_scale,
                    },
                ));
            }
            for (surf, loc, _size, _commit) in below_layers {
                below.push((
                    surf.clone(),
                    Point::from((
                        (loc.x as f64 * deco_scale).round() as i32,
                        (loc.y as f64 * deco_scale).round() as i32,
                    )),
                    Scale {
                        x: deco_scale,
                        y: deco_scale,
                    },
                ));
            }
            entry.last_refresh = Some(Instant::now());
            entry.texture = snapshot_shared_backdrop(
                renderer,
                &mut entry.texture,
                &mut entry.size,
                out_size,
                &below,
            );
            entry.key = key.clone();
            entry.radius = backdrop_blur;
            entry.blur_texture = entry.texture.clone().and_then(|snap| {
                crate::backdrop::window_blur(
                    renderer,
                    snap,
                    &mut entry.levels,
                    &mut entry.blur_texture,
                    entry.size,
                    backdrop_blur,
                )
            });
            entry.blurred_key = key.clone();
        }
        if entry.blurred_key == key
            && let Some(tex) = entry.blur_texture.clone()
        {
            Some((tex, 0.0, entry.texture.clone()))
        } else {
            entry
                .texture
                .clone()
                .map(|tex| (tex, backdrop_blur, entry.texture.clone()))
        }
    }

    /// Apply configured scales to outputs created before the Lua config was
    /// loaded (e08s03t5). Hotplugged outputs get their scale at setup instead.
    /// BUG-2026-12-06: a scale change also recomputes the WM's LOGICAL
    /// output geometry (physical / scale) and re-arranges, or layout
    /// keeps overflowing the shrunken logical area.
    pub(crate) fn apply_configured_scales(&mut self) {
        // Collect first: applying needs &mut self.wm below.
        let mut planned: Vec<(
            String,
            smithay::output::Scale,
            smithay::output::Output,
            Size<i32, Physical>,
        )> = Vec::new();
        {
            let Some(udev) = self.udev.as_ref() else {
                return;
            };
            let config = self.input_config.lock().unwrap();
            for backend in udev.backends.values() {
                for surface in backend.surfaces.values() {
                    let name = surface.output.name();
                    if let Some(scale) = config.output_scale(&name) {
                        let mode_size = surface
                            .output
                            .current_mode()
                            .map(|mode| mode.size)
                            .unwrap_or_default();
                        planned.push((name, scale, surface.output.clone(), mode_size));
                    }
                }
            }
        }
        for (name, scale, output, mode_size) in planned {
            if (output.current_scale().fractional_scale() - scale.fractional_scale()).abs() < 0.0001 {
                continue;
            }
            output.change_current_state(None, None, Some(scale), None);
            info!("output {name} scale set to {}", scale.fractional_scale());
            let Some(output_id) = self.wm.output_id_by_name(&name) else {
                continue;
            };
            let (old_x, old_y) = self
                .wm
                .output(output_id)
                .map(|o| (o.geometry.x, o.geometry.y))
                .unwrap_or((0, 0));
            let (logical_w, logical_h) = wm::logical_size(
                mode_size.w.max(0) as u32,
                mode_size.h.max(0) as u32,
                scale.fractional_scale(),
            );
            if self.wm.set_output_geometry(
                output_id,
                wm::Rect {
                    x: old_x,
                    y: old_y,
                    width: logical_w,
                    height: logical_h,
                },
            ) {
                self.wm.arrange_output(output_id);
            }
            // e19s01: fractional-scale clients on this output learn the
            // new preferred scale with the change.
            for id in self.wm.window_ids() {
                let on_output = self
                    .wm
                    .window(id)
                    .is_some_and(|window| window.output == output_id);
                if on_output && let Some(toplevel) = crate::toplevel_for_window(self, id) {
                    let surface = toplevel.wl_surface().clone();
                    smithay::wayland::compositor::with_states(&surface, |states| {
                        if let Some(data) = states
                            .data_map
                            .get::<
                                smithay::wayland::fractional_scale::FractionalScaleStateUserData,
                            >()
                        {
                            data.borrow_mut()
                                .set_preferred_scale(scale.fractional_scale());
                        }
                    });
                }
            }
        }
    }

    fn connector_disconnected(
        &mut self,
        node: DrmNode,
        connector: connector::Info,
        crtc: crtc::Handle,
    ) {
        if let Some(device) = self.udev.as_mut().unwrap().backends.get_mut(&node) {
            device.surfaces.remove(&crtc);
        }
        // Drop the WM output too, otherwise its windows stay on a dead output and
        // become unreachable (no hit-test, no focus, never rendered).
        let output_name = format!(
            "{}-{}",
            connector.interface().as_str(),
            connector.interface_id()
        );
        if let Some(output) = self.wm.output_id_by_name(&output_name) {
            // Drop the stale smithay handle before the WM id disappears;
            // otherwise layer maps keep pointing at a monitor that left town.
            self.layer_outputs.remove(&output);
            self.wm.remove_output(output);
            crate::apply_layout(self);
        }
    }

    fn device_changed(&mut self, node: DrmNode) {
        let scan_result = {
            let device = match self.udev.as_mut().unwrap().backends.get_mut(&node) {
                Some(device) => device,
                None => return,
            };

            match device
                .drm_scanner
                .scan_connectors(device.drm_output_manager.device())
            {
                Ok(scan_result) => scan_result,
                Err(err) => {
                    warn!(?err, "failed to scan connectors");
                    return;
                }
            }
        };

        for event in scan_result {
            match event {
                DrmScanEvent::Connected {
                    connector,
                    crtc: Some(crtc),
                } => self.connector_connected(node, connector, crtc),
                DrmScanEvent::Disconnected {
                    connector,
                    crtc: Some(crtc),
                } => self.connector_disconnected(node, connector, crtc),
                _ => {}
            }
        }
    }

    fn device_removed(&mut self, node: DrmNode) {
        let crtcs: Vec<_> =
            if let Some(device) = self.udev.as_mut().unwrap().backends.get_mut(&node) {
                device
                    .drm_scanner
                    .crtcs()
                    .map(|(info, crtc)| (info.clone(), crtc))
                    .collect()
            } else {
                return;
            };

        for (connector, crtc) in crtcs {
            self.connector_disconnected(node, connector, crtc);
        }

        if let Some(backend_data) = self.udev.as_mut().unwrap().backends.remove(&node) {
            if let Some(render_node) = backend_data.render_node {
                self.udev
                    .as_mut()
                    .unwrap()
                    .gpus
                    .as_mut()
                    .remove_node(&render_node);
            }
            self.handle
                .as_ref()
                .unwrap()
                .clone()
                .remove(backend_data.registration_token);
            debug!("dropping device");
        }
    }

    fn frame_finish(
        &mut self,
        dev_id: DrmNode,
        crtc: crtc::Handle,
        metadata: &mut Option<DrmEventMetadata>,
    ) {
        let device_backend = match self.udev.as_mut().unwrap().backends.get_mut(&dev_id) {
            Some(backend) => backend,
            None => {
                error!("trying to finish frame on non-existent backend {dev_id}");
                return;
            }
        };

        let (last_presentation_time, timer_token, flip_ms) =
            if let Some(surface) = device_backend.surfaces.get_mut(&crtc) {
                // The vblank landed: this crtc is free to accept another frame.
                surface.frame_in_flight = false;
                // If the flip itself was slow, no amount of render-loop tuning
                // helps: the kernel/GPU is the one holding the picture hostage.
                let flip_ms = surface
                    .queued_at
                    .take()
                    .map(|queued| flip_latency_ms(queued, Instant::now()));
                (
                    surface.last_presentation_time,
                    surface.vblank_throttle_timer,
                    flip_ms,
                )
            } else {
                error!("trying to finish frame on non-existent crtc {crtc:?}");
                return;
            };

        if let Some(timer_token) = timer_token {
            self.handle.as_ref().unwrap().clone().remove(timer_token);
        }

        if let Some(ms) = flip_ms {
            if let Some(u) = self.udev.as_mut() {
                u.stats.record_flip(ms);
            }
            if ms > HITCH_GAP_MS {
                warn!("flip took {ms:.0} ms (vblank late)");
            }
        }

        let output = match self
            .udev
            .as_ref()
            .unwrap()
            .backends
            .get(&dev_id)
            .and_then(|b| b.surfaces.get(&crtc))
        {
            Some(surface) => surface.output.clone(),
            None => return,
        };

        let Some(frame_duration) = output
            .current_mode()
            .map(|mode| Duration::from_secs_f64(1_000f64 / mode.refresh as f64))
        else {
            return;
        };

        let tp = metadata.as_ref().and_then(|metadata| match metadata.time {
            DrmEventTime::Monotonic(tp) => (!tp.is_zero()).then_some(tp),
            DrmEventTime::Realtime(_) => None,
        });

        let seq = metadata
            .as_ref()
            .map(|metadata| metadata.sequence)
            .unwrap_or(0);

        let clock = tp.unwrap_or(Duration::from_millis(now(self) as u64));

        let vblank_remaining_time = last_presentation_time
            .map(|last| frame_duration.saturating_sub(clock.saturating_sub(last)));

        if let Some(vblank_remaining_time) = vblank_remaining_time
            && vblank_remaining_time > frame_duration / 2
        {
            static WARN_ONCE: std::sync::Once = std::sync::Once::new();
            WARN_ONCE.call_once(|| {
                warn!("display running faster than expected, throttling vblanks");
            });
            let throttled_time = tp
                .map(|tp| tp.saturating_add(vblank_remaining_time))
                .unwrap_or(Duration::ZERO);
            let throttled_metadata = DrmEventMetadata {
                sequence: seq,
                time: DrmEventTime::Monotonic(throttled_time),
            };
            let timer_token = self
                .handle
                .as_ref()
                .unwrap()
                .clone()
                .insert_source(
                    Timer::from_duration(vblank_remaining_time),
                    move |_, _, data: &mut State| {
                        data.frame_finish(dev_id, crtc, &mut Some(throttled_metadata));
                        TimeoutAction::Drop
                    },
                )
                .expect("failed to register vblank throttle timer");
            if let Some(surface) = self
                .udev
                .as_mut()
                .unwrap()
                .backends
                .get_mut(&dev_id)
                .and_then(|b| b.surfaces.get_mut(&crtc))
            {
                surface.vblank_throttle_timer = Some(timer_token);
            }
            return;
        }

        if let Some(surface) = self
            .udev
            .as_mut()
            .unwrap()
            .backends
            .get_mut(&dev_id)
            .and_then(|b| b.surfaces.get_mut(&crtc))
        {
            surface.last_presentation_time = Some(clock);
        }

        let submit_result = self
            .udev
            .as_mut()
            .unwrap()
            .backends
            .get_mut(&dev_id)
            .and_then(|b| b.surfaces.get_mut(&crtc))
            .map(|surface| {
                surface
                    .drm_output
                    .frame_submitted()
                    .map_err(Into::<SwapBuffersError>::into)
            });

        let schedule_render = match submit_result {
            Some(Ok(user_data)) => {
                if let Some(mut feedback) = user_data.flatten() {
                    let clock = Time::<smithay::utils::Monotonic>::from(clock);
                    feedback.presented(
                        clock,
                        Refresh::fixed(frame_duration),
                        seq as u64,
                        wp_presentation_feedback::Kind::Vsync,
                    );
                }
                true
            }
            Some(Err(err)) => {
                debug!("frame_finish render: {err:?}");
                match err {
                    SwapBuffersError::AlreadySwapped => true,
                    SwapBuffersError::TemporaryFailure(err)
                        if matches!(
                            err.downcast_ref::<DrmError>(),
                            Some(&DrmError::DeviceInactive)
                        ) =>
                    {
                        // session was deactivated; resumed via session notifier
                        false
                    }
                    SwapBuffersError::TemporaryFailure(err) => matches!(
                        err.downcast_ref::<DrmError>(),
                        Some(DrmError::Access(DrmAccessError { source, .. }))
                            if source.kind() == io::ErrorKind::PermissionDenied
                    ),
                    SwapBuffersError::ContextLost(err) => exit_on_context_lost(&err),
                }
            }
            None => false,
        };

        if schedule_render {
            let next_frame_target = clock + frame_duration;

            // e15s02: keep asking for frames exactly while a presence animation is live.
            // An expired animation leaves redraw_needed alone, so idle frames
            // stop instead of the compositor painting ghosts forever.
            if self.animations_going() {
                self.redraw_needed = true;
                self.anim_settle_pending = true;
            } else if self.anim_settle_pending {
                // Paint one final settled frame after all animations expire so
                // the screen never stays stuck on the last mid-flight frame.
                self.redraw_needed = true;
                self.anim_settle_pending = false;
            }
            let Some(repaint_delay) = render_timer_delay(self.redraw_needed, frame_duration) else {
                return;
            };
            // shortcut: no multi-gpu copy check; always schedule with the simple delay
            let timer = Timer::from_duration(repaint_delay);
            self.handle
                .as_ref()
                .unwrap()
                .clone()
                .insert_source(timer, move |_, _, data: &mut State| {
                    if render_timer_delay(data.redraw_needed, frame_duration).is_none() {
                        return TimeoutAction::Drop;
                    }
                    // Only consume the request once the frame actually hit the
                    // scanout; a deferred paint must stay queued.
                    if data.render(dev_id, Some(crtc), next_frame_target.as_millis() as u32) {
                        data.redraw_needed = false;
                    } else if data.animations_going() {
                        // No page flip was queued (e.g. empty workspace with
                        // incoming windows still offscreen); keep ticking.
                        return TimeoutAction::ToDuration(frame_duration);
                    }
                    TimeoutAction::Drop
                })
                .expect("failed to schedule frame timer");
        }
    }

    fn render(&mut self, node: DrmNode, crtc: Option<crtc::Handle>, _frame_target_ms: u32) -> bool {
        // DRM is suspended when the user VT-switched away; rendering here only
        // yields DeviceInactive warnings and CPU burn
        if self.udev.as_ref().map(|u| u.paused).unwrap_or(true) {
            return false;
        }
        if let Some(crtc) = crtc {
            self.render_surface(node, crtc)
        } else {
            let crtcs: Vec<_> = self
                .udev
                .as_ref()
                .unwrap()
                .backends
                .get(&node)
                .map(|b| b.surfaces.keys().copied().collect())
                .unwrap_or_default();
            let mut painted = true;
            for crtc in crtcs {
                painted &= self.render_surface(node, crtc);
            }
            painted
        }
    }

    fn render_surface(&mut self, node: DrmNode, crtc: crtc::Handle) -> bool {
        // e15s04: snapshot the animation state before the mutable udev borrow.
        // An empty frame is terminal for an idle desktop but must keep the
        // animation clock alive here.
        let animations_live = self.animations_going();
        // e15s02: a close snapshot is visual debt; pay it off at its deadline
        // before the frame is assembled so it cannot outlive the animation.
        self.prune_close_snapshots(Instant::now());
        let mut snapshot_usage = 0;
        if let Some(udev) = self.udev.as_ref() {
            udev.cached_window_textures.borrow_mut().retain(|id, cached| {
                let keep = self.wm.window(*id).is_some()
                    || self.close_snapshots.iter().any(|s| s.id == *id);
                if keep {
                    snapshot_usage += snapshot_bytes(cached.size);
                }
                keep
            });
        }
        // The snake cannot eat its own tail: one flip in flight per crtc.
        // Rendering while the previous frame is still heading for the panel
        // is what produced 147 fps worth of stutter on a 60 Hz screen.
        let in_flight = self
            .udev
            .as_ref()
            .and_then(|u| u.backends.get(&node))
            .and_then(|b| b.surfaces.get(&crtc))
            .map(|s| s.frame_in_flight)
            .unwrap_or(true);
        if !should_render(true, in_flight) {
            tracing::debug!("render deferred: frame in flight on {crtc:?}");
            if let Some(u) = self.udev.as_mut() {
                u.stats.deferred += 1;
                render_stats_tick(u);
            }
            return false;
        }
        let render_started = Instant::now();
        // Real tiling (M5): placement logic lives in placed_windows, shared with the
        // test fixtures. (The winit loop it once shared with has sailed away.)
        let mut placed = crate::placed_windows(self);
        if self.session_locked {
            // A lock must never leave a client's last frame on screen. The
            // lock surface is painted in its own band below, not here.
            placed.clear();
        }
        // NOTE: no "pending window" retry logic here. A window that has not
        // acknowledged its configure cannot be hurried by the compositor
        // re-rendering empty frames; its commit arrives on the Wayland socket,
        // wakes dispatch, sets redraw_needed and drives the next paint. Any
        // retry loop in the render path multiplied timers and slowed every
        // later workspace switch (each switch took double the previous time).
        // e05s04t3: collect surfaces that will be drawn this frame, so frame
        // callbacks go only to drawn surfaces (not hidden workspaces).
        // BUG-2026-12-08: forget import failures for gone surfaces.
        if let Some(udev) = self.udev.as_mut() {
            let live: Vec<ObjectId> = placed.iter().map(|t| t.0.id()).collect();
            udev.dmabuf_probe.retain_live(&live);
        }
        tracing::debug!("render frame: {} window(s) placed", placed.len());
        tracing::debug!(
            "render debug MARKER: debug block compiled in, placed.len()={}",
            placed.len()
        );
        if let Some(udev) = self.udev.as_ref() {
            tracing::debug!(
                "render debug: pointer=({:.0},{:.0}) cursor_buffer={} placed_windows={}",
                udev.pointer_location.x,
                udev.pointer_location.y,
                udev.cursor_buffer.is_some(),
                placed.len()
            );
            for (_ws, x, y, id, focused, rect, _, _) in &placed {
                tracing::debug!(
                    "render debug: window id={id:?} focused={focused} rect=({},{}) {}x{}",
                    x,
                    y,
                    rect.width,
                    rect.height
                );
            }
        }

        // Use dmabuf_primary_gpu (first hw-accel GPU) for importing client buffers
        let primary_gpu = self.udev.as_ref().unwrap().dmabuf_primary_gpu;

        let (output, render_node, format_needed, mode_size) = {
            let udev = self.udev.as_ref().unwrap();
            let device_backend = match udev.backends.get(&node) {
                Some(b) => b,
                None => return false,
            };
            let surface = match device_backend.surfaces.get(&crtc) {
                Some(s) => s,
                None => return false,
            };
            let render_node = surface.render_node.unwrap_or(udev.primary_gpu);
            (
                surface.output.clone(),
                render_node,
                surface.drm_output.format(),
                surface.output.current_mode().map(|m| m.size),
            )
        };
        // Game-hang RCA: throttled render-entry breadcrumb. If the last
        // line before a hang is this, render was entered; silence since
        // the previous breadcrumb means dispatch/flush blocked instead.
        thread_local! {
            static RENDER_ENTRY_AT: std::cell::Cell<Option<Instant>> =
                const { std::cell::Cell::new(None) };
        }
        let render_entry_due = RENDER_ENTRY_AT.with(|c| {
            let due = c
                .get()
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(1));
            if due {
                c.set(Some(Instant::now()));
            }
            due
        });
        if render_entry_due {
            info!(?node, ?crtc, "render_surface entry");
        }
        // Round 8 finding: quit only sets a flag and the loop
        // re-renders before rechecking it — if a frame ever runs after
        // quit, say so (the "cannot close" hang left no trace at all).
        if self
            .udev
            .as_ref()
            .is_some_and(|u| u.quit.load(Ordering::SeqCst))
        {
            info!("render_surface still running after quit requested");
        }

        let _time_ms = now(self); // must precede the mutable udev borrow below
        let udev = self.udev.as_mut().unwrap();
        if self.decoration.borrow().backdrop_blur <= 0.0 {
            udev.release_backdrops();
        }
        // Round 10: a foreign device's texture cleanup only runs when
        // asked — the render device cleans up on unbind every frame,
        // the others never do, so every dmabuf ever imported on them
        // (plus each shadow-copy attempt) stayed cached forever: one
        // ~9 MB driver mapping per buffer, growing without bound in
        // /dev/nvidiactl RSS (measured 6.8 GB in ~780 mappings).
        // Ask every device to collect at a bounded cadence. Reclamation is
        // important, but it does not need to spend CPU on every vblank.
        let cleanup_now = Instant::now();
        let cleanup_due = texture_cleanup_due(udev.last_texture_cleanup, cleanup_now);
        if cleanup_due {
            udev.last_texture_cleanup = Some(cleanup_now);
            use smithay::backend::renderer::Renderer as _;
            use smithay::backend::renderer::multigpu::ApiDevice as _;
            thread_local! {
                static CLEANUP_LOG_AT: std::cell::RefCell<std::collections::HashMap<DrmNode, Instant>> =
                    std::cell::RefCell::new(std::collections::HashMap::new());
            }
            if let Ok(mut devices) = udev.gpus.devices_mut() {
                for device in devices {
                    let node = *device.node();
                    // Game-hang RCA: announce before cleanup (throttled
                    // 1/s/device) — the slow-warn below can only fire on
                    // return, so a block here would hang anonymously.
                    CLEANUP_LOG_AT.with(|m| {
                        let mut m = m.borrow_mut();
                        let last = m.entry(node).or_insert_with(Instant::now);
                        if last.elapsed() >= Duration::from_secs(1) {
                            *last = Instant::now();
                            info!(?node, "GPU cleanup start");
                        }
                    });
                    // Game-launch hang RCA: a cleanup that blocks under
                    // driver-wide VRAM pressure must name itself.
                    let started = Instant::now();
                    let _ = device.renderer_mut().cleanup_texture_cache();
                    let ms = started.elapsed().as_millis();
                    if ms > 100 {
                        warn!(node = ?device.node(), ms, "slow GPU cleanup");
                    }
                }
            }
        }
        // e08s01t5: renderer acquisition can fail (GPU reset, device hotplug).
        // Panicking here took down the compositor on every frame; log and skip
        // this frame instead so the retry timer can try again later.
        // Game-hang RCA run 3: announce acquisition (throttled 1/s) — binding
        // a display/EGL context is a driver call that can block anonymously.
        thread_local! {
            static ACQUIRE_LOG_AT: std::cell::Cell<Option<Instant>> =
                const { std::cell::Cell::new(None) };
        }
        let acquire_due = ACQUIRE_LOG_AT.with(|c| {
            let due = c
                .get()
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(1));
            if due {
                c.set(Some(Instant::now()));
            }
            due
        });
        if acquire_due {
            info!(?node, ?crtc, "renderer acquire start");
        }
        let acquire_started = Instant::now();
        let mut renderer = match if primary_gpu == render_node {
            udev.gpus.single_renderer(&render_node)
        } else {
            udev.gpus
                .renderer(&primary_gpu, &render_node, format_needed)
        } {
            Ok(renderer) => renderer,
            Err(err) => {
                warn!(
                    ?err,
                    ?node,
                    ?crtc,
                    "renderer acquisition failed, skipping frame"
                );
                return false;
            }
        };
        let acquire_ms = acquire_started.elapsed().as_millis();
        if acquire_ms > 100 {
            warn!(?node, ?crtc, ms = acquire_ms, "slow renderer acquisition");
        }
        tracing::debug!(
            "render debug2: output_mode={:?} scale={:?} mode_size={:?} pointer=({:.0},{:.0}) cursor_buffer={}",
            mode_size.map(|s| (s.w, s.h)),
            output.current_scale(),
            mode_size,
            udev.pointer_location.x,
            udev.pointer_location.y,
            udev.cursor_buffer.is_some()
        );

        // Build the frame: placed client surfaces + cursor. e08s02t4: elements are
        // collected per band and assembled by `render_band_order` at the end.
        let mut elements: Vec<EswmRenderElements<UdevRenderer<'_>>> = Vec::new();
        let mut cursor_elements: Vec<EswmRenderElements<UdevRenderer<'_>>> = Vec::new();
        let mut fullscreen_elements: Vec<EswmRenderElements<UdevRenderer<'_>>> = Vec::new();

        // Cursor first so it renders on top (smithay renders elements top-to-bottom).
        // e08s03t6: a client-provided surface wins; Hidden removes the pointer;
        // Named keeps the Xcursor-derived buffer fallback.
        let pointer_location = udev.pointer_location;
        let cursor_decision = crate::cursor_render_decision(&udev.cursor_image);
        if cursor_decision == crate::CursorRenderDecision::ClientSurface {
            let surface = match &udev.cursor_image {
                smithay::input::pointer::CursorImageStatus::Surface(surface) => {
                    Some(surface.clone())
                }
                _ => None,
            };
            if let Some(surface) = surface {
                let hotspot = smithay::wayland::compositor::with_states(&surface, |states| {
                    use smithay::input::pointer::CursorImageSurfaceData;
                    states
                        .data_map
                        .get::<CursorImageSurfaceData>()
                        .map(|data| data.lock().unwrap().hotspot)
                })
                .unwrap_or_default();
                let pos = (pointer_location - Point::from((hotspot.x as f64, hotspot.y as f64)))
                    .to_physical(Scale::from(output.current_scale().fractional_scale()))
                    .to_i32_round();
                let tree = render_elements_from_surface_tree(
                    &mut renderer,
                    &surface,
                    pos,
                    1.0,
                    1.0,
                    Kind::Cursor,
                );
                cursor_elements.extend(tree.into_iter().map(EswmRenderElements::Surface));
            }
        } else if cursor_decision == crate::CursorRenderDecision::XcursorFallback {
            // e10s01t5: pick the named icon buffer. Client-requested names we
            // did not load fall back to the default arrow.
            let requested = match &udev.cursor_image {
                CursorImageStatus::Named(icon) => cursor_theme_name(*icon),
                _ => "default",
            };
            if let Some((&name, img)) = udev
                .cursor_images
                .get_key_value(requested)
                .or_else(|| udev.cursor_images.get_key_value("default"))
            {
                let hotspot = (img.xhot as f64, img.yhot as f64);
                if udev
                    .cursor_buffer
                    .as_ref()
                    .is_none_or(|(n, _, _)| *n != name)
                {
                    let buf = MemoryRenderBuffer::from_slice(
                        &img.pixels_rgba,
                        Fourcc::Argb8888,
                        (img.width as i32, img.height as i32),
                        1,
                        Transform::Normal,
                        None,
                    );
                    udev.cursor_buffer = Some((name, buf, hotspot));
                }
                let (_, buffer, hotspot) = udev.cursor_buffer.as_ref().unwrap();
                let pos = (pointer_location - Point::from(*hotspot))
                    .to_physical(Scale::from(output.current_scale().fractional_scale()))
                    .to_i32_round();
                // shortcut: cursor buffer import failure just drops the cursor for a frame
                if let Ok(cursor) = MemoryRenderBufferRenderElement::from_buffer(
                    &mut renderer,
                    pos,
                    buffer,
                    None,
                    None,
                    None,
                    Kind::Cursor,
                ) {
                    cursor_elements.push(EswmRenderElements::Cursor(cursor));
                }
            }
        }

        // e24s02: config-error banner, topmost band (rides Cursor).
        // Paint-only, no input surface; zero cost when there is no
        // error — the branch refuses to exist and so does the work.
        if let Some(message) = self
            .config_error
            .as_ref()
            .filter(|(_, raised)| raised.elapsed() < Duration::from_secs(15))
            .map(|(message, _)| message.clone())
        {
            let logical_w = output.current_mode().map_or(0, |mode| mode.size.w);
            if let Some(layout) = crate::banner::banner_layout(&message, logical_w.max(0) as u32) {
                let stale = udev
                    .config_banner
                    .as_ref()
                    .is_none_or(|(cached, _)| cached != &message);
                if stale {
                    let (pixels, (bw, bh)) = crate::banner::banner_pixels(&layout);
                    let buf = MemoryRenderBuffer::from_slice(
                        &pixels,
                        Fourcc::Argb8888,
                        (bw as i32, bh as i32),
                        1,
                        Transform::Normal,
                        None,
                    );
                    udev.config_banner = Some((message.clone(), buf));
                }
                let buffer = udev.config_banner.as_ref().unwrap().1.clone();
                let pos = Point::from(((logical_w - layout.width as i32).max(0) as f64 / 2.0, 8.0))
                    .to_physical(Scale::from(output.current_scale().fractional_scale()))
                    .to_i32_round();
                if let Ok(elem) = MemoryRenderBufferRenderElement::from_buffer(
                    &mut renderer,
                    pos,
                    &buffer,
                    None,
                    None,
                    None,
                    Kind::Unspecified,
                ) {
                    // Cursor variant reused on purpose: render_elements!
                    // forbids two variants sharing one payload type, and
                    // the banner rides the cursor band either way.
                    cursor_elements.push(EswmRenderElements::Cursor(elem));
                }
            }
        }

        // Shadow settings snapshot before the layer loop so layer surfaces
        // share them (e16s01); the window decoration code below reads the
        // same snapshot.
        let dec = self.decoration.borrow();
        let corner_radius = dec.corner_radius;
        let titlebar_height = dec.titlebar_height;
        let shadow_enabled = dec.shadow_enabled;
        let shadow_blur = dec.shadow_blur;
        let shadow_offset = (dec.shadow_offset_x, dec.shadow_offset_y);
        let shadow_color = dec.shadow_color;
        let layer_shadow_skip_namespaces = dec.layer_shadow_skip_namespaces.clone();
        let window_opacity_inactive = dec.window_opacity_inactive;
        let window_opacity_active = dec.window_opacity_active;
        let decoration_sheen = dec.decoration_sheen;
        let titlebar_inherit_window = dec.titlebar_inherit_window;
        let backdrop_blur = dec.backdrop_blur;
        // e22s04: does anything resolve to xray this frame? (global,
        // theme variants, or any preset) — gates the second snapshot.
        let glass_any_xray = dec.glass_xray
            || dec.glass_dark.xray.unwrap_or(false)
            || dec.glass_light.xray.unwrap_or(false)
            || dec.glass_presets.values().any(|preset| {
                preset.shared.xray.unwrap_or(false)
                    || preset.dark.xray.unwrap_or(false)
                    || preset.light.xray.unwrap_or(false)
            });
        // e22s03: per-namespace layer glass resolved once (settings
        // only; the texture comes from the previous frame's snapshot
        // in the layer loop below — one frame of lag, same class as
        // the titlebar clone).
        let glass_layers_resolved: HashMap<String, crate::lua_state::GlassSettings> = dec
            .glass_layers
            .iter()
            .filter_map(|(namespace, preset)| {
                preset.as_ref().map(|name| {
                    (
                        namespace.clone(),
                        crate::lua_state::resolve_glass_preset(&dec, Some(name)),
                    )
                })
            })
            .collect();
        let blur_app_ids = dec.blur_app_ids.clone();
        // Floor for layer-glass quad corners: a preset may name its own
        // radius (the built-in frost's 30px drawer token); otherwise the
        // decoration radius rounds the quad like every window frame.
        let decoration_corner_radius = dec.corner_radius;
        drop(dec);

        // Layer surfaces (wallpapers, fuzzel): positioned by their LayerMap
        // geometry. Overlay/top layers render above windows, bottom/background
        // below (elements list is top-to-bottom, cursor is pushed first).
        let mut layer_elements_above: Vec<EswmRenderElements<UdevRenderer<'_>>> = Vec::new();
        let mut layer_elements_bottom: Vec<EswmRenderElements<UdevRenderer<'_>>> = Vec::new();
        let mut layer_elements_background: Vec<EswmRenderElements<UdevRenderer<'_>>> = Vec::new();
        // BUG-2026-12-09-LAYER-GLASS-STACKING: per-band decoration scratch
        // vecs, appended after every tree via append_layer_decorations.
        // Set in the layer loop when any surface wants glass (texture
        // or not); wakes the shared snapshot capture below so a
        // windows-less desktop frosts its layers too.
        let mut layer_glass_wanted = false;
        let mut glass_above_windows = false;
        let mut glass_below_windows = false;
        let mut clear_wanted = false;
        let mut liquid_wanted = false;
        let mut frost_wanted = false;
        let optics =
            crate::backdrop::glass_scales(mode_size, output.current_scale().fractional_scale());
        let liquid_radius = (7.0 * optics[0]).min(backdrop_blur);
        let mut layer_glass_above: Vec<EswmRenderElements<UdevRenderer<'_>>> = Vec::new();
        let mut layer_glass_below: Vec<EswmRenderElements<UdevRenderer<'_>>> = Vec::new();
        let mut layer_shadow_above: Vec<EswmRenderElements<UdevRenderer<'_>>> = Vec::new();
        let mut layer_shadow_below: Vec<EswmRenderElements<UdevRenderer<'_>>> = Vec::new();
        // Below-band layer surfaces for backdrop snapshots (e18s02).
        let mut below_layer_surfaces: Vec<BelowLayerSurface> = Vec::new();
        let focused = self.wm.focused_output_id();
        let tagged: Vec<(wm::OutputId, smithay::desktop::LayerSurface)> = self
            .layer_wrappers
            .iter()
            .filter_map(|layer| {
                crate::layer_output_id(layer)
                    .or(focused)
                    .map(|id| (id, layer.clone()))
            })
            .collect();
        for (id, output) in &self.layer_outputs {
            let mut map = layer_map_for_output(output);
            let mut mapped_new_layer = false;
            for (layer_id, layer) in &tagged {
                if layer_id != id {
                    continue;
                }
                if map
                    .layer_for_surface(layer.wl_surface(), WindowSurfaceType::ALL)
                    .is_none()
                {
                    let _ = map.map_layer(layer);
                    mapped_new_layer = true;
                }
            }
            // map_layer() already arranges and sends the configure. Calling
            // arrange() again in the same frame emitted a second configure
            // with a different logical size, which makes video layer-shell
            // clients restart their renderer continuously.
            if !mapped_new_layer {
                map.arrange();
            }
            let origin = output.current_location();
            let out_scale = output.current_scale().fractional_scale();
            // Output rect in logical coords for the layer-cover test
            // (e16s01); no mode means unknown size, which covers nothing.
            let output_frame = {
                let scale = Scale::from(output.current_scale().fractional_scale());
                let logical = output
                    .current_mode()
                    .map(|mode| mode.size.to_f64().to_logical(scale).to_i32_round::<i32>());
                wm::Rect {
                    x: origin.x,
                    y: origin.y,
                    width: logical.map(|size| size.w.max(0) as u32).unwrap_or(0),
                    height: logical.map(|size| size.h.max(0) as u32).unwrap_or(0),
                }
            };
            // BUG-2026-12-09-LAYER-STACK-ORDER: iterate topmost-first.
            // Smithay draws the slice in reverse (insert(0) collection),
            // so pushing in map order would crown the first-mapped
            // surface — usually the wallpaper — king over everything
            // mapped later in the band. Flat IndexSet order, reversed
            // push, correct stacking: later-mapped stays on top.
            for layer in map.layers().rev() {
                let Some(geom) = map.layer_geometry(layer) else {
                    continue;
                };
                let global_loc =
                    Point::<i32, Logical>::from((origin.x + geom.loc.x, origin.y + geom.loc.y));
                let tree = render_elements_from_surface_tree(
                    &mut renderer,
                    layer.wl_surface(),
                    global_loc.to_physical_precise_round(out_scale),
                    out_scale,
                    1.0,
                    Kind::Unspecified,
                );
                if matches!(layer.layer(), WlrLayer::Bottom | WlrLayer::Background) {
                    let commit = tree
                        .first()
                        .map(|e: &WaylandSurfaceRenderElement<_>| e.current_commit())
                        .unwrap_or_default();
                    below_layer_surfaces.push((
                        layer.wl_surface().clone(),
                        global_loc,
                        geom.size,
                        commit,
                    ));
                }
                let target = match layer.layer() {
                    WlrLayer::Overlay | WlrLayer::Top => &mut layer_elements_above,
                    WlrLayer::Bottom => &mut layer_elements_bottom,
                    WlrLayer::Background => &mut layer_elements_background,
                };
                target.extend(tree.into_iter().map(EswmRenderElements::Surface));
                // e22s03: opt-in liquid glass under this layer surface,
                // sampling last frame's shared snapshot (the refresh
                // below has not run yet — one frame of lag, same class
                // as the titlebar clone). Collected into the band's
                // glass scratch vec; appended after every tree below
                // (BUG-2026-12-09-LAYER-GLASS-STACKING).
                // BUG-2026-12-08-LAYER-GLASS-FULLSCREEN: a fullscreen
                // transparent host panel gets no glass at all — its
                // output-sized quad would lens over every window.
                let layer_cached = layer.cached_state();
                let layer_zone = i32::from(layer_cached.exclusive_zone).max(0) as u32;
                let fullscreen_glass = layer_glass_is_fullscreen(
                    layer_cached.anchor,
                    layer_zone,
                    layer_glass_rect(
                        wm::Rect {
                            x: global_loc.x,
                            y: global_loc.y,
                            width: geom.size.w.max(0) as u32,
                            height: geom.size.h.max(0) as u32,
                        },
                        layer_cached.anchor,
                        layer_zone,
                    ),
                    output_frame,
                );
                let layer_glass_setting = crate::backdrop::layer_glass_for_namespace(
                    layer.namespace(),
                    &glass_layers_resolved,
                );
                // BUG-2026-12-11-LAYER-GLASS-INPUT-CLIP: frost only where the
                // surface draws (its input mask), not its whole host rect.
                // The band clip is the exclusive-zone strip (rune-bar's
                // surface is full-height for drawers, but only its reserved
                // strip may frost); the input clip is the drawn widget
                // inside the host (the island's chip in its 860x540 sea).
                let band_rect = layer_glass_rect(
                    wm::Rect {
                        x: global_loc.x,
                        y: global_loc.y,
                        width: geom.size.w.max(0) as u32,
                        height: geom.size.h.max(0) as u32,
                    },
                    layer_cached.anchor,
                    layer_zone,
                );
                let input_bounds =
                    smithay::wayland::compositor::with_states(layer.wl_surface(), |states| {
                        states
                            .cached_state
                            .get::<smithay::wayland::compositor::SurfaceAttributes>()
                            .current()
                            .input_region
                            .as_ref()
                            .and_then(|region| crate::backdrop::input_region_bounds(&region.rects))
                    });
                let clipped_rect =
                    crate::backdrop::clipped_layer_glass_rect(band_rect, global_loc, input_bounds);
                if backdrop_blur > 0.0
                    && let Some(settings) = layer_glass_setting
                {
                    layer_glass_wanted = true;
                    if matches!(layer.layer(), WlrLayer::Overlay | WlrLayer::Top) {
                        glass_above_windows = true;
                    } else {
                        glass_below_windows = true;
                    }
                    clear_wanted |= !settings.layer_blur;
                    liquid_wanted |= settings.layer_blur && settings.refraction > 0.0;
                    frost_wanted |= settings.layer_blur && settings.refraction <= 0.0;
                }
                // UAT diagnostic (once per surface): which gate keeps
                // bar/dock hosts out of mask generation entirely.
                if backdrop_blur > 0.0
                    && geom.size.w > 0
                    && geom.size.h > 0
                    && !udev.glass_gate_seen.contains(&layer.wl_surface().id())
                {
                    udev.glass_gate_seen.insert(layer.wl_surface().id());
                    warn!(
                        "layer glass gate: ns={} size={:?} setting={} snapshot={} fullscreen={} blur={backdrop_blur}",
                        layer.namespace(),
                        geom.size,
                        layer_glass_setting.is_some(),
                        udev.backdrop_blur_texture.is_some() || udev.backdrop_texture.is_some(),
                        fullscreen_glass,
                    );
                }
                // A bottom layer must never reflect windows stacked above it.
                let lower = matches!(layer.layer(), WlrLayer::Background | WlrLayer::Bottom);
                let (raw, frost, snap_size) = if lower {
                    (
                        &udev.backdrop_xray_texture,
                        &udev.backdrop_xray_blur_texture,
                        udev.backdrop_xray_size,
                    )
                } else {
                    (
                        &udev.backdrop_texture,
                        &udev.backdrop_blur_texture,
                        udev.backdrop_size,
                    )
                };
                if backdrop_blur > 0.0
                    && let Some(layer_glass) = layer_glass_setting
                    && let Some(snapshot_tex) = raw.clone()
                {
                    // Alpha-mask shape first: the surface's own rendered
                    // alpha decides where glass draws (dock pill, popover
                    // bubble), so no frost leaks onto bare wallpaper in
                    // the transparent corners of the host rect. The
                    // rounded-rect quad (band clip + preset radius) is
                    // only the fallback when no mask can be rendered.
                    let surf_loc_phys = global_loc.to_physical_precise_round(out_scale);
                    let surf_size_phys = Size::<i32, Physical>::from((
                        ((geom.size.w as f64 * out_scale).round() as i32).max(1),
                        ((geom.size.h as f64 * out_scale).round() as i32).max(1),
                    ));
                    let mask_pair = layer_glass_mask_texture(
                        &mut renderer,
                        &mut udev.layer_glass_masks,
                        layer.wl_surface(),
                        surf_size_phys,
                        out_scale,
                        input_bounds,
                    );
                    if !udev
                        .layer_glass_masks
                        .contains_key(&layer.wl_surface().id())
                    {
                        warn!(
                            "layer glass block: ns={} size={:?} mask={} fullscreen={}",
                            layer.namespace(),
                            surf_size_phys,
                            mask_pair.is_some(),
                            fullscreen_glass,
                        );
                    }
                    // Fullscreen hosts (bar/dock panels anchored on all
                    // edges) were excluded wholesale by the pre-mask
                    // guard: an opaque quad would lens the whole output.
                    // With an alpha mask the quad discards outside the
                    // painted shape, so mask glass is safe there; the
                    // rect fallback stays gated.
                    // Keep the wallpaper detail the lens needs, even with heavy window frost.
                    let glass_snap_size = snap_size;
                    let (glass_tex, glass_radius) = if !layer_glass.layer_blur {
                        (snapshot_tex, 0.0)
                    } else if layer_glass.refraction > 0.0 {
                        match udev.liquid_full.as_ref().filter(|_| !lower) {
                            Some(tex) => (tex.clone(), 0.0),
                            None => (snapshot_tex, liquid_radius),
                        }
                    } else if let Some(tex) = frost {
                        (tex.clone(), 0.0)
                    } else {
                        (snapshot_tex, backdrop_blur)
                    };
                    let geom_rect = match (&mask_pair, clipped_rect) {
                        (Some(_), _) => Some((
                            surf_loc_phys,
                            surf_size_phys,
                            Size::<i32, Logical>::from((geom.size.w.max(0), geom.size.h.max(0))),
                            crate::rounding::Corners::all(0),
                        )),
                        (None, Some(gr)) if !fullscreen_glass => Some((
                            Point::<i32, Physical>::from((
                                (gr.x as f64 * out_scale).round() as i32,
                                (gr.y as f64 * out_scale).round() as i32,
                            )),
                            Size::<i32, Physical>::from((
                                ((gr.width as f64 * out_scale).round() as i32).max(1),
                                ((gr.height as f64 * out_scale).round() as i32).max(1),
                            )),
                            Size::<i32, Logical>::from((gr.width as i32, gr.height as i32)),
                            // Rounded like the surface it frosts: preset
                            // radius floored by the decoration radius.
                            crate::rounding::Corners::all(
                                layer_glass
                                    .corner_radius
                                    .max(decoration_corner_radius as f64)
                                    .max(0.0) as u32,
                            ),
                        )),
                        _ => None,
                    };
                    if let Some((loc_phys, size_phys, logical_size, corners)) = geom_rect {
                        let ds = crate::backdrop::BACKDROP_DOWNSCALE as f64;
                        let src_rect = Rectangle::<f64, Logical>::new(
                            Point::from((loc_phys.x as f64 / ds, loc_phys.y as f64 / ds)),
                            Size::from((size_phys.w as f64 / ds, size_phys.h as f64 / ds)),
                        );
                        let buffer = TextureBuffer::from_texture(
                            renderer.gl_renderer(),
                            glass_tex,
                            1,
                            Transform::Normal,
                            None,
                        );
                        let tex_elem = TextureRenderElement::from_texture_buffer(
                            (loc_phys.x as f64, loc_phys.y as f64),
                            &buffer,
                            Some(1.0),
                            Some(src_rect),
                            Some(logical_size),
                            Kind::Unspecified,
                        );
                        let mut elem = crate::backdrop::BlurElement::new(
                            &mut renderer,
                            tex_elem,
                            Rectangle::new(loc_phys, size_phys),
                            corners,
                            glass_radius,
                            layer_glass,
                        );
                        elem = elem
                            .with_optics(pointer_location, out_scale, optics)
                            .with_source_scale([
                                src_rect.size.w as f32 / glass_snap_size.w.max(1) as f32,
                                src_rect.size.h as f32 / glass_snap_size.h.max(1) as f32,
                            ]);
                        let painted = mask_pair.as_ref().and_then(|_| {
                            udev.layer_glass_masks
                                .get(&layer.wl_surface().id())
                                .map(|m| m.bounds)
                        });
                        elem = elem.with_slab(layer_glass, out_scale, painted);
                        if let Some((mask, mask_blur)) = mask_pair {
                            // smithay v_coords fraction for this fragment:
                            // src_rect is already in downscaled snapshot
                            // px, so origin/scale over the snapshot size
                            // are plain fractions (an extra *ds here once
                            // pushed every sample outside the mask).
                            let uv_origin = [
                                (src_rect.loc.x / glass_snap_size.w.max(1) as f64) as f32,
                                (src_rect.loc.y / glass_snap_size.h.max(1) as f64) as f32,
                            ];
                            let uv_scale = [
                                (src_rect.size.w / glass_snap_size.w.max(1) as f64) as f32,
                                (src_rect.size.h / glass_snap_size.h.max(1) as f64) as f32,
                            ];
                            elem = elem.with_mask(
                                mask,
                                mask_blur,
                                surf_size_phys,
                                uv_origin,
                                uv_scale,
                            );
                        }
                        let glass_target = match layer.layer() {
                            WlrLayer::Overlay | WlrLayer::Top => &mut layer_glass_above,
                            WlrLayer::Bottom | WlrLayer::Background => &mut layer_glass_below,
                        };
                        glass_target.push(EswmRenderElements::Backdrop(elem));
                    }
                }
                // Rect shadow behind this layer (e16s01): collected into
                // the band's shadow scratch vec and appended after every
                // tree + glass (BUG-2026-12-09-LAYER-GLASS-STACKING) —
                // reversed, the halo would happily paint over the bar
                // it serves, and over its taller neighbours too.
                let shadow_frame = wm::Rect {
                    x: global_loc.x,
                    y: global_loc.y,
                    width: geom.size.w.max(0) as u32,
                    height: geom.size.h.max(0) as u32,
                };
                // Frame the shadow on the painted alpha (mask bounds),
                // not the transparent host rect: a dock pill gets a pill
                // shadow, not a full-width strip halo floating around
                // empty margins. Radius caps at half height (capsule).
                // Prefer the live input hull even when no glass is requested.
                let hull_shadow = input_bounds.map(|ib| {
                    let h_logical = ib.size.h.max(0);
                    (
                        wm::Rect {
                            x: global_loc.x + ib.loc.x,
                            y: global_loc.y + ib.loc.y,
                            width: ib.size.w.max(0) as u32,
                            height: h_logical.max(0) as u32,
                        },
                        (h_logical / 2).clamp(0, 40) as u32,
                        true,
                    )
                });
                let (shadow_frame, shadow_radius, shadow_enabled_here) = match hull_shadow {
                    Some(hull) => hull,
                    None => match udev.layer_glass_masks.get(&layer.wl_surface().id()) {
                        // Empty mask (panel still closed / first commit):
                        // no shadow until the mask has painted content,
                        // else the full-rect fallback halo flashes on
                        // open and vanishes at the next regeneration.
                        Some(cached) if cached.bounds.size.is_empty() => (shadow_frame, 0, false),
                        Some(cached) => {
                            let b = cached.bounds;
                            let h_logical = ((b.size.h as f64 / out_scale).round() as i32).max(0);
                            (
                                wm::Rect {
                                    x: global_loc.x + (b.loc.x as f64 / out_scale).round() as i32,
                                    y: global_loc.y + (b.loc.y as f64 / out_scale).round() as i32,
                                    width: ((b.size.w as f64 / out_scale).round() as i32).max(0)
                                        as u32,
                                    height: h_logical.max(0) as u32,
                                },
                                (h_logical / 2).clamp(0, 40) as u32,
                                true,
                            )
                        }
                        None => (shadow_frame, 0, true),
                    },
                };
                if let Some(shadow_geom) = crate::shadow::layer_shadow_geometry(
                    shadow_frame,
                    output_frame,
                    layer.namespace(),
                    &layer_shadow_skip_namespaces,
                    shadow_enabled && shadow_enabled_here,
                    shadow_blur,
                    shadow_offset,
                    shadow_radius,
                ) && let Some(elem) =
                    crate::shadow::shadow_element(&mut renderer, &shadow_geom, shadow_color, 1.0)
                {
                    let shadow_target = match layer.layer() {
                        WlrLayer::Overlay | WlrLayer::Top => &mut layer_shadow_above,
                        WlrLayer::Bottom | WlrLayer::Background => &mut layer_shadow_below,
                    };
                    shadow_target.push(EswmRenderElements::Pixel(elem));
                }
            }
        }
        // Decorations ride shotgun LAST so smithay's reverse-draw parks
        // them underneath — bandmates' content keeps its crown. (Yes,
        // the ordering logic really is "be late on purpose".)
        append_layer_decorations(
            &mut layer_elements_above,
            layer_glass_above,
            layer_shadow_above,
        );
        append_layer_decorations(
            &mut layer_elements_bottom,
            layer_glass_below,
            layer_shadow_below,
        );
        // Overlay/top layers are collected in `layer_elements_above` and appended
        // in band order after the frame is assembled (e08s02t4).

        // M5/P2: visible decorations around each window (Hyprland-style:
        // outside the rect, fullscreen windows skip them). The border ring and
        // titlebar are GPU pixel-shader elements; the titlebar carries the
        // window buttons.
        let border_size = self.wm.border_size();
        let color_focused = self.wm.border_color_focused();
        let color_unfocused = self.wm.border_color_unfocused();
        let titlebar_color_focused = self.wm.titlebar_color_focused();
        let titlebar_color_unfocused = self.wm.titlebar_color_unfocused();
        // Decorations are drawn by a GPU pixel shader (src/border.rs). No
        // per-size CPU rasterisation, so a resize drag costs a handful of
        // uniforms instead of a megabyte of pixels per pointer motion
        // (BUG-2026-12-01T00-00-01-RESIZE-LAG).
        let deco_scale = output.current_scale().fractional_scale();

        let physical = |r: Rectangle<i32, Logical>| -> Rectangle<i32, Physical> {
            r.to_physical_precise_round(deco_scale)
        };

        // e18s02: shared backdrop snapshot for frosted windows. One
        // downscaled texture per output, refreshed only when the
        // backdrop key (below-surface commits + rects) changes — the
        // spike's per-window snapshots cost 59ms frames; this does
        // the same work once per damaged frame at most.
        let mut blur_eligible: std::collections::HashSet<wm::WindowId> =
            std::collections::HashSet::new();
        let mut backdrop_texture: Option<GlesTexture> = None;
        // e22s02: 0.0 when the pre-blurred snapshot is sampled.
        // A titlebar can request frost independently of the client content.
        let title_glass = self.wm.titlebar.as_ref().is_some_and(|cfg| {
            placed.iter().any(|t| {
                self.wm.window(t.3).is_some_and(|w| {
                    self.wm.titlebar_height_for(w) > 0
                        && cfg
                            .apps
                            .get(&w.app_id)
                            .and_then(|a| a.glass)
                            .unwrap_or(cfg.glass)
                })
            })
        });
        let window_blur_enabled = backdrop_blur > 0.0;
        let backdrop_blur = if title_glass && !window_blur_enabled {
            12.0
        } else {
            backdrop_blur
        };
        let mut composite_blur_radius = backdrop_blur;
        // e22s04: this frame's xray key (layers-only), set in the
        // snapshot refresh below when any window is eligible.
        let mut frame_xray_key = crate::backdrop::BackdropKey::default();
        if backdrop_blur > 0.0 {
            // e22 operator call 2026-12-07: glass draws for ALL apps,
            // focused included — eligibility is no longer gated on
            // dimming/listing. (An opaque surface still hides its own
            // glass; a translucent one finally shows it while focused.)
            // Only window-only captures need to exclude the lens owner.
            let mut snapshot_excluded: std::collections::HashSet<wm::WindowId> =
                std::collections::HashSet::new();
            blur_eligible.reserve(placed.len());
            for t in &placed {
                blur_eligible.insert(t.3);
                let app_id = self.wm.window(t.3).map(|w| w.app_id.as_str()).unwrap_or("");
                if crate::backdrop::window_backdrop_blur_gates_on_config(
                    t.4,
                    window_opacity_active,
                    window_opacity_inactive,
                    backdrop_blur,
                    app_id,
                    &blur_app_ids,
                ) {
                    snapshot_excluded.insert(t.3);
                }
            }
            // BUG-2026-12-07: drop private backdrops of closed windows.
            // Reuse the eligibility set; the window list has already paid for
            // this membership work, so the second HashSet can stay unemployed.
            udev.per_window_backdrops
                .retain(|wid, _| blur_eligible.contains(wid));
            if crate::backdrop::backdrop_capture_wanted(
                !blur_eligible.is_empty(),
                layer_glass_wanted,
            ) && let Some(out_size) = mode_size
            {
                let mut key = crate::backdrop::BackdropKey::default();
                key.layers.reserve_exact(below_layer_surfaces.len());
                for t in &placed {
                    if !crate::backdrop::snapshot_includes_window(
                        glass_above_windows,
                        t.4,
                        snapshot_excluded.contains(&t.3),
                    ) {
                        continue;
                    }
                    let commit = self
                        .wm
                        .window(t.3)
                        .map(|w| w.surface_commit_seq)
                        .unwrap_or(0);
                    key.windows
                        .push((t.3, commit, t.1, t.2, t.5.width as i32, t.5.height as i32));
                }
                for (surf, loc, size, commit) in &below_layer_surfaces {
                    key.layers.push((
                        surf.id().protocol_id(),
                        *commit,
                        loc.x,
                        loc.y,
                        size.w,
                        size.h,
                    ));
                }
                let share_liquid =
                    liquid_wanted && liquid_radius == backdrop_blur && backdrop_blur <= 8.0;
                let frost = frost_wanted
                    || (!share_liquid && !blur_eligible.is_empty() && key.windows.is_empty());
                let filters = (
                    if liquid_wanted { liquid_radius } else { 0.0 },
                    if frost { backdrop_blur } else { 0.0 },
                );
                let needs = udev.backdrop_texture.is_none()
                    || udev.backdrop_filters != filters
                    || udev.backdrop_size != out_size
                    || (crate::backdrop::backdrop_needs_refresh(&udev.backdrop_key, &key)
                        && (clear_wanted
                            || liquid_wanted
                            || backdrop_refresh_allowed(
                                backdrop_refresh_due(
                                    udev.backdrop_last_refresh,
                                    Instant::now(),
                                ),
                                animations_live,
                            )));
                if needs {
                    let mut below = Vec::with_capacity(key.windows.len() + key.layers.len());
                    for t in &placed {
                        if !crate::backdrop::snapshot_includes_window(
                            glass_above_windows,
                            t.4,
                            snapshot_excluded.contains(&t.3),
                        ) {
                            continue;
                        }
                        below.push((
                            t.0.clone(),
                            Point::from((
                                (t.1 as f64 * deco_scale).round() as i32,
                                (t.2 as f64 * deco_scale).round() as i32,
                            )),
                            Scale {
                                x: t.6.0 * t.7.scale as f64 * deco_scale,
                                y: t.6.1 * t.7.scale as f64 * deco_scale,
                            },
                        ));
                    }
                    for (surf, loc, _size, _commit) in &below_layer_surfaces {
                        below.push((
                            surf.clone(),
                            Point::from((
                                (loc.x as f64 * deco_scale).round() as i32,
                                (loc.y as f64 * deco_scale).round() as i32,
                            )),
                            Scale {
                                x: deco_scale,
                                y: deco_scale,
                            },
                        ));
                    }
                    // Game-hang RCA run 3: backdrop capture preps
                    // surfaces itself (render_elements_from_surface_tree)
                    // before the per-window probe ever logs — announce it
                    // (throttled 1/s) so a block here cannot hide.
                    thread_local! {
                        static CAPTURE_LOG_AT: std::cell::Cell<Option<Instant>> =
                            const { std::cell::Cell::new(None) };
                    }
                    let capture_due = CAPTURE_LOG_AT.with(|c| {
                        let due = c
                            .get()
                            .is_none_or(|t| t.elapsed() >= Duration::from_secs(1));
                        if due {
                            c.set(Some(Instant::now()));
                        }
                        due
                    });
                    if capture_due {
                        info!("backdrop capture start");
                    }
                    let capture_started = Instant::now();
                    udev.backdrop_texture = snapshot_shared_backdrop(
                        &mut renderer,
                        &mut udev.backdrop_texture,
                        &mut udev.backdrop_size,
                        out_size,
                        &below,
                    );
                    let capture_ms = capture_started.elapsed().as_millis();
                    if capture_ms > 100 {
                        warn!(ms = capture_ms, "slow backdrop snapshot");
                    }
                    let capture_started = Instant::now();
                    // A six-pixel window and shell can reuse the same filtered image.
                    if liquid_wanted && let Some(raw) = udev.backdrop_texture.clone() {
                        udev.liquid_full = crate::backdrop::window_blur(
                            &mut renderer,
                            raw,
                            &mut udev.liquid_levels,
                            &mut udev.liquid_full,
                            udev.backdrop_size,
                            liquid_radius,
                        );
                    } else {
                        udev.liquid_full = None;
                        udev.liquid_levels.clear();
                    }
                    udev.backdrop_filters = filters;
                    if !frost {
                        udev.backdrop_blur_texture = None;
                        udev.backdrop_levels.clear();
                    } else {
                        udev.backdrop_blur_texture =
                            udev.backdrop_texture.clone().and_then(|snap| {
                                crate::backdrop::window_blur(
                                    &mut renderer,
                                    snap,
                                    &mut udev.backdrop_levels,
                                    &mut udev.backdrop_blur_texture,
                                    udev.backdrop_size,
                                    backdrop_blur,
                                )
                            });
                        udev.backdrop_blurred_key = key.clone();
                    }
                    let blur_ms = capture_started.elapsed().as_millis();
                    if blur_ms > 100 {
                        warn!(ms = blur_ms, "slow backdrop blur passes");
                    }
                    udev.backdrop_key = key.clone();
                    udev.backdrop_last_refresh = Some(Instant::now());
                }
                // Pre-blurred texture when its key matches; the
                // per-window tap radius drops to zero in that case.
                if share_liquid && let Some(tex) = udev.liquid_full.clone() {
                    backdrop_texture = Some(tex);
                    composite_blur_radius = 0.0;
                } else if udev.backdrop_blurred_key == key
                    && let Some(blurred) = udev.backdrop_blur_texture.clone()
                {
                    backdrop_texture = Some(blurred);
                    composite_blur_radius = 0.0;
                } else {
                    backdrop_texture = udev.backdrop_texture.clone();
                }
                // e22s04: xray snapshot (below-band layers only)
                // under its own key, blurred with the same two
                // shared passes. Windows under xray glass show only
                // wallpaper/layers through it.
                frame_xray_key = crate::backdrop::BackdropKey {
                    windows: Vec::new(),
                    // The shared cache has its copy. Xray can skip the photocopier.
                    layers: key.layers,
                };
                if (glass_below_windows
                    || (!blur_eligible.is_empty()
                        && udev.backdrop_key.requires_layers_only(glass_any_xray)))
                    && (udev.backdrop_xray_texture.is_none()
                        || udev.backdrop_xray_radius != backdrop_blur
                        || udev.backdrop_xray_size != out_size
                        || (udev.backdrop_xray_key != frame_xray_key
                            && backdrop_refresh_allowed(
                                backdrop_refresh_due(
                                    udev.backdrop_xray_last_refresh,
                                    Instant::now(),
                                ),
                                animations_live,
                            )))
                {
                    let mut below_xray = Vec::with_capacity(below_layer_surfaces.len());
                    for (surf, loc, _size, _commit) in &below_layer_surfaces {
                        below_xray.push((
                            surf.clone(),
                            Point::from((
                                (loc.x as f64 * deco_scale).round() as i32,
                                (loc.y as f64 * deco_scale).round() as i32,
                            )),
                            Scale {
                                x: deco_scale,
                                y: deco_scale,
                            },
                        ));
                    }
                    if below_xray.is_empty() {
                        udev.backdrop_xray_texture = None;
                        udev.backdrop_xray_blur_texture = None;
                    } else {
                        udev.backdrop_xray_texture = snapshot_shared_backdrop(
                            &mut renderer,
                            &mut udev.backdrop_xray_texture,
                            &mut udev.backdrop_xray_size,
                            out_size,
                            &below_xray,
                        );
                        udev.backdrop_xray_radius = backdrop_blur;
                        udev.backdrop_xray_blur_texture =
                            udev.backdrop_xray_texture.clone().and_then(|snap| {
                                crate::backdrop::window_blur(
                                    &mut renderer,
                                    snap,
                                    &mut udev.backdrop_xray_levels,
                                    &mut udev.backdrop_xray_blur_texture,
                                    udev.backdrop_xray_size,
                                    backdrop_blur,
                                )
                            });
                        udev.backdrop_xray_blurred_key = frame_xray_key.clone();
                    }
                    udev.backdrop_xray_key = frame_xray_key.clone();
                    udev.backdrop_xray_last_refresh = Some(Instant::now());
                }
            }
        }
        // Hover state is derived, not stored: the pointer location already
        // lives in UdevData and every motion sets redraw_needed, so the frame
        // that follows a move is the frame that shows the hover.
        let pointer_pos = (udev.pointer_location.x, udev.pointer_location.y);
        let hover_window = self.wm.window_at(pointer_pos, border_size);
        if udev
            .title_hover
            .is_some_and(|(id, _, _)| hover_window != Some(id))
        {
            udev.title_hover = None;
        }
        // Titlebar height and border size are independent: a titlebar can be
        // drawn even when the border is disabled (border_size == 0). The titlebar
        // strip overlaps the top of the client surface by design (the client
        // fills target_rect; its top zone is hidden behind the titlebar).
        // Built once per frame (not per glass window): the below-stack for
        // overlapping-window backdrop lookups.
        let window_stack: Vec<(wm::WindowId, wm::Rect)> =
            placed.iter().map(|t| (t.3, t.7.visual_rect)).collect();
        udev.captions.retain(|id, _| {
            self.wm
                .window(*id)
                .is_some_and(|w| self.wm.titlebar_height_for(w) > 0)
        });
        let decorations_on = border_size > 0 || titlebar_height > 0;
        for (ws, x, y, id, focused, _rect, fill_scale, transform) in &placed {
            // Popups are not wm windows: no server-side border or titlebar.
            // They render as a plain surface tree at the positioner-resolved
            // origin (GTK draws its own menu frame and shadow).
            let is_popup = *id == crate::POPUP_FAKE_ID;
            let titlebar_height = self.wm.window(*id).map_or(0, |w| self.wm.titlebar_height_for(w));
            let has_window = self.wm.window(*id).is_some();
            // A closing snapshot keeps its last surface but has no live WM
            // window to frame, so it skips decorations yet still paints.
            let decorated = draws_window_decorations(has_window, is_popup);
            let mode = self
                .wm
                .window(*id)
                .map(|w| w.mode)
                .unwrap_or(wm::ClientMode::tiled());
            // A maximized window depends on the configured maximize mode:
            // Edge hides its border and flattens its bottom corners as it
            // expands; Default keeps the normal border and all four
            // corners. Both are per window; global config is untouched.
            let now = Instant::now();
            let maximized = mode.presentation == wm::Presentation::Maximized;
            let glass_settings = (decorations_on
                && window_blur_enabled
                && blur_eligible.contains(id)
                && decorated
                && mode.presentation != wm::Presentation::Fullscreen)
                .then(|| {
                    let app = self.wm.window(*id).map(|w| w.app_id.as_str());
                    crate::lua_state::resolve_glass(&self.decoration.borrow(), app)
                });
            let corner_radius = glass_settings
                .as_ref()
                .filter(|g| g.slab && g.corner_radius > 0.0)
                .map_or(corner_radius, |g| g.corner_radius.round() as u32);
            let (win_border, bottom_radius) = wm::maximized_decoration(
                self.wm.maximize_mode(),
                maximized,
                border_size,
                corner_radius,
                self.wm
                    .window(*id)
                    .map(|w| w.bottom_corner_scale_at(now))
                    .unwrap_or(1.0),
            );
            // Presence animation moves the visible frame; the final rect in
            // `rect` remains authoritative for clients and input.
            let rect = transform.visual_rect;
            let alpha = transform.alpha;
            let alpha_modifier = self
                .toplevels
                .get(id)
                .map_or(1.0, |tl| surface_alpha_modifier(tl.wl_surface()));
            let surface_alpha = window_surface_alpha(
                alpha,
                *focused,
                window_opacity_active,
                window_opacity_inactive,
                alpha_modifier,
            );
            if decorations_on {
                // Smithay draws input[0] last (on top), so the focused window
                // (first in `placed`) paints on top overall. Within each window
                // the order is [borders, titlebar, surface]: borders pushed
                // first (index 0 -> drawn last -> on top, frame the window),
                // titlebar next (middle, drawn above the window frame, no
                // overlap with client content), surface pushed last (drawn
                // first -> bottom layer = client content).
                let mut border_elements: Vec<EswmRenderElements<UdevRenderer>> = Vec::new();
                // Border ring, titlebar, then surface. The ring is drawn last
                // (on top) so it frames both the titlebar and the client.
                if decorated && mode.presentation != wm::Presentation::Fullscreen && win_border > 0
                {
                    let color = if *focused {
                        with_alpha(color_focused, alpha)
                    } else {
                        with_alpha(color_unfocused, alpha)
                    };
                    let plan = crate::rounding::ring_plan_with_bottom(
                        corner_radius,
                        bottom_radius,
                        win_border,
                        titlebar_height,
                        false,
                        is_popup,
                    );
                    // One shader element replaces the four strips and the baked
                    // ring. Its inner hole is `radius - thickness`, i.e. the
                    // client arc, so the ring and the surface stay nested.
                    let frame = border_frame(rect, win_border, titlebar_height);
                    let frame_h = frame.bottom.y + win_border as i32 - frame.top.y;
                    let geometry = Rectangle::<i32, Physical>::new(
                        Point::from((frame.top.x, frame.top.y)),
                        Size::from((frame.top.width as i32, frame_h)),
                    );
                    if let Some(elem) = crate::border::border_element(
                        &mut renderer,
                        geometry,
                        plan.outer,
                        win_border,
                        color,
                        deco_scale,
                        decoration_sheen,
                    ) {
                        border_elements.push(EswmRenderElements::Pixel(elem));
                    }
                }
                // Borders pushed first -> index 0 -> drawn last -> on top (capture titlebar edges).
                elements.extend(border_elements);
                // Titlebar strip (middle layer: on top of surface, under borders).
                if decorated
                    && titlebar_height > 0
                    && mode.presentation != wm::Presentation::Fullscreen
                {
                    // e20s01: flat and completely opaque by default;
                    // the opt-in clone borrows the app's top rows.
                    let tb_px = if *focused {
                        opaque_titlebar_color(titlebar_color_focused, alpha)
                    } else {
                        opaque_titlebar_color(titlebar_color_unfocused, alpha)
                    };
                    // Button elements collected first so they draw on top of
                    // the titlebar background (smithay draws index 0 last).
                    let mut button_elements: Vec<EswmRenderElements<UdevRenderer>> = Vec::new();
                    // One geometry source for render, hover and hit test, so
                    // the pill a user sees is the target their click lands on.
                    let minimal = self.wm.titlebar.as_ref().zip(self.wm.window(*id));
                    let layout =
                        minimal.map(|(cfg, w)| cfg.layout(rect, titlebar_height, &w.app_id));
                    let buttons = match &layout {
                        Some(l) => Some(l.buttons),
                        None => wm::titlebar_buttons(rect, titlebar_height),
                    };
                    let hovered = buttons
                        .filter(|_| hover_window == Some(*id))
                        .and_then(|b| b.at(pointer_pos));
                    let mut hover_alpha = alpha;
                    if let Some(button) = hovered {
                        let duration = Duration::from_millis(
                            minimal.map_or(0, |(cfg, _)| cfg.buttons.hover_ms),
                        );
                        if !udev
                            .title_hover
                            .is_some_and(|(win, b, _)| win == *id && b == button)
                        {
                            udev.title_hover = Some((*id, button, now));
                            udev.title_fade_until = Some(now + duration);
                        }
                        if let Some((_, _, start)) = udev.title_hover
                            && !duration.is_zero()
                        {
                            let t = (now.duration_since(start).as_secs_f32()
                                / duration.as_secs_f32())
                            .min(1.0);
                            hover_alpha *= crate::anim::ease_out_quint(t);
                        }
                    } else if hover_window == Some(*id) {
                        udev.title_hover = None;
                    }
                    if let (Some((cfg, w)), Some(l)) = (minimal, &layout) {
                        let caption = udev.captions.entry(*id).or_default();
                        let ink = crate::glyph::icon_color(tb_px);
                        for (r, buf) in caption
                            .buffers(w, l, cfg.font_size, ink, deco_scale)
                            .into_iter()
                            .flatten()
                        {
                            let pos = (
                                (r.x as f64 * deco_scale).round(),
                                (r.y as f64 * deco_scale).round(),
                            );
                            if let Ok(elem) = MemoryRenderBufferRenderElement::from_buffer(
                                &mut renderer,
                                pos,
                                &buf,
                                Some(if *focused { alpha } else { alpha * 0.72 }),
                                None,
                                Some(Size::from((r.width as i32, r.height as i32))),
                                Kind::Unspecified,
                            ) {
                                elements.push(EswmRenderElements::Cursor(elem));
                            }
                        }
                    }
                    let ink = with_alpha(crate::glyph::icon_color(tb_px), alpha);
                    let hover_ink = with_alpha(crate::glyph::hover_icon_color(tb_px), alpha);
                    if let Some(buttons) = buttons {
                        for (button, brect) in buttons.iter() {
                            if brect.width == 0 {
                                continue;
                            }
                            let glyph = match button {
                                wm::TitlebarButton::Close => crate::glyph::Glyph::Close,
                                wm::TitlebarButton::Maximize => crate::glyph::Glyph::Maximize,
                                wm::TitlebarButton::Minimize => crate::glyph::Glyph::Minimize,
                            };
                            let color = if hovered == Some(button) {
                                hover_ink
                            } else {
                                ink
                            };
                            let mut side = minimal.map_or(brect.width, |(cfg, _)| {
                                (cfg.buttons.icon_size + 2).min(brect.width)
                            });
                            if udev.title_press == Some((*id, button)) && hovered == Some(button) {
                                side = side.saturating_sub(2).max(1);
                            }
                            let offset = ((brect.width - side) / 2) as i32;
                            let geometry = Rectangle::<i32, Logical>::new(
                                Point::from((brect.x + offset, brect.y + offset)),
                                Size::from((side as i32, side as i32)),
                            );
                            if let Some(elem) = crate::glyph::glyph_element(
                                &mut renderer,
                                physical(geometry),
                                glyph,
                                color,
                                deco_scale,
                            ) {
                                button_elements.push(EswmRenderElements::Pixel(elem));
                            }
                        }
                        // Hover fill goes after the glyphs, so it is drawn
                        // underneath them and behind the icon, not over it.
                        // A button that never acknowledges the pointer is just
                        // a rumour of a button; this one waves back.
                        if let Some(button) = hovered {
                            let brect = buttons.rect(button);
                            let radius = (brect.width / 2)
                                .min(minimal.map_or(4, |(cfg, _)| cfg.buttons.radius));
                            let geometry = Rectangle::<i32, Logical>::new(
                                Point::from((brect.x, brect.y)),
                                Size::from((brect.width as i32, brect.height as i32)),
                            );
                            if let Some(elem) = crate::border::border_element(
                                &mut renderer,
                                physical(geometry),
                                crate::rounding::Corners::all(radius),
                                0,
                                with_alpha(
                                    if button == wm::TitlebarButton::Close && minimal.is_some() {
                                        [188, 54, 62, 255]
                                    } else {
                                        crate::glyph::hover_fill(tb_px)
                                    },
                                    hover_alpha,
                                ),
                                deco_scale,
                                0.0,
                            ) {
                                button_elements.push(EswmRenderElements::Pixel(elem));
                            }
                        }
                    }
                    // Titlebar fill: thickness 0 makes the border shader paint
                    // the whole rect, rounding only the top corners to follow
                    // the ring's inner arc.
                    let plan = crate::rounding::ring_plan(
                        corner_radius,
                        win_border,
                        titlebar_height,
                        false,
                        false,
                    );
                    let tb_geometry = Rectangle::<i32, Logical>::new(
                        Point::from((rect.x, rect.y - titlebar_height as i32)),
                        Size::from((rect.width as i32, titlebar_height as i32)),
                    );
                    // Borders pushed earlier are at low index (on top). Buttons next,
                    // then titlebar background last (below buttons, above surface).
                    elements.extend(button_elements);
                    // e20s01: the titlebar inherits the app's own top-row
                    // colours, blurred flat into dark chrome — it wears
                    // the window's jacket instead of a white-to-black
                    // gradient hand-me-down. The clone samples the
                    // already-cached window texture, so it costs one
                    // quad and zero readbacks; until the first capture
                    // lands (or when inherit is off) the flat configured
                    // colour paints instead, sheen 0 — titlebars gave
                    // up gradients, borders kept theirs.
                    let glass = layout.as_ref().is_some_and(|l| l.glass);
                    let frost = backdrop_texture.as_ref().filter(|_| glass);
                    let cloned = if titlebar_inherit_window && frost.is_none() {
                        udev.cached_window_textures.borrow().get(id).map(|c| {
                            (
                                c.texture.clone(),
                                c.size.w.max(0) as u32,
                                c.size.h.max(0) as u32,
                            )
                        })
                    } else {
                        None
                    };
                    if let Some(tex) = frost {
                        let phys = physical(tb_geometry);
                        let loc = phys.loc;
                        let size = phys.size;
                        let ds = crate::backdrop::BACKDROP_DOWNSCALE as f64;
                        let src = Rectangle::<f64, Logical>::new(
                            (loc.x as f64 / ds, loc.y as f64 / ds).into(),
                            (size.w as f64 / ds, size.h as f64 / ds).into(),
                        );
                        let buffer = TextureBuffer::from_texture(
                            renderer.gl_renderer(),
                            tex.clone(),
                            1,
                            Transform::Normal,
                            None,
                        );
                        let inner = TextureRenderElement::from_texture_buffer(
                            (loc.x as f64, loc.y as f64),
                            &buffer,
                            Some(alpha),
                            Some(src),
                            Some(tb_geometry.size),
                            Kind::Unspecified,
                        );
                        let settings = crate::lua_state::GlassSettings {
                            tint: [
                                tb_px[0],
                                tb_px[1],
                                tb_px[2],
                                if *focused { 152 } else { 188 },
                            ],
                            ..Default::default()
                        };
                        let elem = crate::backdrop::BlurElement::new(
                            &mut renderer,
                            inner,
                            Rectangle::new(loc, size),
                            plan.titlebar,
                            composite_blur_radius,
                            &settings,
                        );
                        elements.push(EswmRenderElements::Backdrop(elem));
                    } else if let Some((texture, tex_w, tex_h)) = cloned {
                        let phys = physical(tb_geometry);
                        let elem = crate::titlebar_clone::TitlebarCloneElement::new(
                            &mut renderer,
                            texture,
                            phys,
                            plan.titlebar,
                            *focused,
                            tb_px,
                            alpha * (tb_px[3] as f32 / 255.0),
                            tex_w,
                            tex_h,
                            titlebar_height,
                            Size::<i32, Logical>::from((rect.width as i32, titlebar_height as i32)),
                        );
                        elements.push(EswmRenderElements::TitlebarClone(elem));
                    } else if let Some(elem) = crate::border::border_element(
                        &mut renderer,
                        physical(tb_geometry),
                        plan.titlebar,
                        0,
                        tb_px,
                        deco_scale,
                        0.0,
                    ) {
                        elements.push(EswmRenderElements::Pixel(elem));
                    }
                }
            }
            // Always render the window surface tree. e08s02t4: a fullscreen
            // window's tree goes to its own band so it can paint above all
            // layers and the dock.
            //
            // BUG-2026-11-22-OVERSIZE-RETRY-CAP follow-up: clients that
            // ignore the size configure commit a buffer larger than the
            // frame. Clipping keeps their content inside the border.
            // Stretch a mismatched client buffer to the frame. Subsurface
            // offsets use the same scale so child surfaces stay aligned.
            let stretch = Scale {
                x: fill_scale.0 * transform.scale as f64 * deco_scale,
                y: fill_scale.1 * transform.scale as f64 * deco_scale,
            };
            let rect = transform.visual_rect;
            let commit_seq = self
                .wm
                .window(*id)
                .map(|w| w.surface_commit_seq)
                .unwrap_or(0);
            let target_rect = self.wm.window(*id).map(|w| w.target_rect).unwrap_or(rect);
            let xdg_offset = self.wm.window(*id).map(|w| w.xdg_offset).unwrap_or((0, 0));
            if !has_window
                && !is_popup
                && let Some(cached) = udev.cached_window_textures.borrow().get(id)
            {
                let dst: Rectangle<i32, Logical> = Rectangle::new(
                    Point::from((rect.x, rect.y)),
                    Size::from((rect.width.max(1) as i32, rect.height.max(1) as i32)),
                );
                let elem = snapshot_render_element(
                    &mut renderer,
                    &cached.texture,
                    dst,
                    deco_scale,
                    surface_alpha,
                );
                elements.push(EswmRenderElements::Snapshot(elem));
                continue;
            }
            // BUG-2026-12-08: skip surfaces whose current dmabuf
            // buffer already failed import once (no per-frame
            // retry storm / log spam).
            let prep_started = Instant::now();
            let tree_elements: Vec<WaylandSurfaceRenderElement<_>> =
                if surface_buffer_import_bad(&mut renderer, &mut udev.dmabuf_probe, ws) {
                    Vec::new()
                } else {
                    render_elements_from_surface_tree(
                        &mut renderer,
                        ws,
                        (
                            (*x as f64 * deco_scale).round() as i32,
                            (*y as f64 * deco_scale).round() as i32,
                        ),
                        stretch,
                        surface_alpha,
                        Kind::Unspecified,
                    )
                };
            let prep_ms = prep_started.elapsed().as_millis();
            if prep_ms > 100 {
                warn!(surface = ?ws.id(), ms = prep_ms, "slow surface prep");
            }
            if has_window && !is_popup && target_rect.width > 0 && target_rect.height > 0 {
                // Saturate before constructing Size. Oversized targets fail the byte budget.
                let target_size = Size::from((
                    i32::try_from(target_rect.width).unwrap_or(i32::MAX),
                    i32::try_from(target_rect.height).unwrap_or(i32::MAX),
                ));
                let (last_capture, commit_changed, size_changed, old_bytes) = {
                    let cache = udev.cached_window_textures.borrow();
                    match cache.get(id) {
                        None => (None, true, true, 0),
                        Some(c) => (
                            Some(c.captured_at),
                            c.commit_seq != commit_seq,
                            c.size != target_size,
                            snapshot_bytes(c.size),
                        ),
                    }
                };
                let fullscreen = matches!(
                    self.wm.window(*id).map(|w| w.mode.presentation),
                    Some(wm::Presentation::Fullscreen)
                );
                let needs_capture = close_capture_wanted(
                    fullscreen,
                    window_capture_due(last_capture, Instant::now(), size_changed, commit_changed),
                );
                let total = snapshot_total(snapshot_usage, old_bytes, target_size);
                if needs_capture && total.is_none() && old_bytes > 0 {
                    udev.cached_window_textures.borrow_mut().remove(id);
                    snapshot_usage -= old_bytes;
                } else if needs_capture
                    && let Some(total) = total
                    && let Some(tex) = capture_window_texture(
                        &mut renderer,
                        ws,
                        target_rect,
                        xdg_offset,
                        self.wm
                            .window(*id)
                            .map(|w| w.fill_scale)
                            .unwrap_or((1.0, 1.0)),
                    )
                {
                    snapshot_usage = total;
                    udev.cached_window_textures.borrow_mut().insert(
                        *id,
                        CachedWindowTexture {
                            texture: tex,
                            commit_seq,
                            size: target_size,
                            captured_at: Instant::now(),
                        },
                    );
                }
            }
            let tree_target = if matches!(
                self.wm.window(*id).map(|w| w.mode.presentation),
                Some(wm::Presentation::Fullscreen)
            ) {
                &mut fullscreen_elements
            } else {
                &mut elements
            };
            if *id == crate::POPUP_FAKE_ID {
                // Popups own their shadows; let them paint past the frame.
                tree_target.extend(tree_elements.into_iter().map(EswmRenderElements::Surface));
            } else {
                let clip = Rectangle::new(
                    Point::from((rect.x, rect.y)),
                    Size::from((rect.width as i32, rect.height as i32)),
                );
                let scale = Scale::from(output.current_scale().fractional_scale());
                let fullscreen = matches!(
                    self.wm.window(*id).map(|w| w.mode.presentation),
                    Some(wm::Presentation::Fullscreen)
                );
                let radii = crate::rounding::client_corners_with_bottom(
                    corner_radius,
                    bottom_radius,
                    win_border,
                    titlebar_height,
                    fullscreen,
                    false,
                );
                for elem in tree_elements {
                    let clipped = ClippedSurfaceElement::with_stretch(elem, clip, scale, stretch);
                    if radii == crate::rounding::Corners::default() {
                        tree_target.push(EswmRenderElements::ClippedSurface(clipped));
                    } else {
                        // Clip the real surface pixels, cosmic-style, so no
                        // square client corner survives under the ring.
                        tree_target.push(EswmRenderElements::RoundedSurface(RoundedElement::new(
                            &mut renderer,
                            clipped,
                            clip,
                            radii,
                        )));
                    }
                }
            }
            // Frame background: fill the whole frame rect under the
            // surface so transparent client corners (GTK headerbar
            // arcs) blend into the frame instead of showing the
            // wallpaper wedge between the titlebar strip's square
            // bottom corners and the app's own arc. Pushed after
            // the surface, so it draws underneath it (and above
            // the shadow pushed next).
            if decorated
                && self.wm.titlebar.is_none()
                && titlebar_height > 0
                && mode.presentation != wm::Presentation::Fullscreen
            {
                let frame = border_frame(rect, win_border, titlebar_height);
                let frame_h = frame.bottom.y + win_border as i32 - frame.top.y;
                let bg_geometry = Rectangle::<i32, Physical>::new(
                    Point::from((frame.top.x, frame.top.y)),
                    Size::from((frame.top.width as i32, frame_h)),
                );
                let bg_plan = crate::rounding::ring_plan_with_bottom(
                    corner_radius,
                    bottom_radius,
                    win_border,
                    titlebar_height,
                    false,
                    is_popup,
                );
                let bg_color = if *focused {
                    opaque_titlebar_color(titlebar_color_focused, alpha)
                } else {
                    opaque_titlebar_color(titlebar_color_unfocused, alpha)
                };
                if let Some(elem) = crate::border::border_element(
                    &mut renderer,
                    bg_geometry,
                    bg_plan.outer,
                    0,
                    bg_color,
                    deco_scale,
                    0.0,
                ) {
                    elements.push(EswmRenderElements::Pixel(elem));
                }
            }
            // Soft drop shadow, pushed after the surface so it draws
            // underneath this window (and therefore over the windows
            // below it in the stack). Fullscreen and popups skip it, and
            // so does an edge-to-edge maximized window: it touches every
            // screen edge, so the shadow would be invisible *and* cost a
            // full-screen quad every frame.
            let edge_maximized = maximized && self.wm.maximize_mode() == wm::MaximizeMode::Edge;
            if shadow_enabled
                && has_window
                && !is_popup
                && mode.presentation != wm::Presentation::Fullscreen
                && !edge_maximized
            {
                let frame = border_frame(rect, win_border, titlebar_height);
                let frame_height = (frame.bottom.y + win_border as i32 - frame.top.y).max(0) as u32;
                let frame_rect = wm::Rect {
                    x: frame.top.x,
                    y: frame.top.y,
                    width: frame.top.width,
                    height: frame_height,
                };
                let plan = crate::rounding::ring_plan_with_bottom(
                    corner_radius,
                    bottom_radius,
                    win_border,
                    titlebar_height,
                    false,
                    false,
                );
                if let Some(geom) = crate::shadow::shadow_geometry(
                    frame_rect,
                    plan.outer,
                    shadow_blur,
                    shadow_offset,
                ) && let Some(elem) =
                    crate::shadow::shadow_element(&mut renderer, &geom, shadow_color, surface_alpha)
                {
                    elements.push(EswmRenderElements::Pixel(elem));
                }
            }
            if decorations_on {
                // e18s02: frosted backdrop under eligible windows,
                // sampled from the shared snapshot (spike verdict in
                // specs/archive/spikes/SPIKE-backdrop-blur.md).
                if let Some(glass_settings) = glass_settings {
                    let win_loc = Point::<i32, Physical>::from((
                        (rect.x as f64 * deco_scale).round() as i32,
                        (rect.y as f64 * deco_scale).round() as i32,
                    ));
                    let win_size = Size::<i32, Physical>::from((
                        ((rect.width as f64 * deco_scale).round() as i32).max(1),
                        ((rect.height as f64 * deco_scale).round() as i32).max(1),
                    ));
                    let ds = crate::backdrop::BACKDROP_DOWNSCALE as f64;
                    let corners = crate::rounding::ring_plan_with_bottom(
                        corner_radius,
                        bottom_radius,
                        win_border,
                        titlebar_height,
                        false,
                        false,
                    )
                    .outer;
                    // e22s04: xray windows sample the layers-only
                    // snapshot; everyone else the shared one.
                    let (mut window_tex, mut window_radius, mut edge_tex) =
                        if udev.backdrop_key.requires_layers_only(glass_settings.xray) {
                            if udev.backdrop_xray_blurred_key == frame_xray_key
                                && let Some(tex) = udev.backdrop_xray_blur_texture.clone()
                            {
                                (Some(tex), 0.0, udev.backdrop_xray_texture.clone())
                            } else {
                                (
                                    udev.backdrop_xray_texture.clone(),
                                    backdrop_blur,
                                    udev.backdrop_xray_texture.clone(),
                                )
                            }
                        } else {
                            (
                                backdrop_texture.clone(),
                                composite_blur_radius,
                                udev.backdrop_texture.clone(),
                            )
                        };
                    // BUG-2026-12-07-GLASS-XRAY-LOOK: a window
                    // overlapping another gets a private backdrop
                    // (below-stack excluding itself) instead of the
                    // shared snapshot, whose source exclusion would
                    // otherwise make it look xray (wallpaper-only).
                    if !glass_settings.xray {
                        let below_ids =
                            overlapping_below_windows(&window_stack, *id, titlebar_height);
                        if !below_ids.is_empty()
                            && let Some(out_size) = mode_size
                            && let Some((tex, radius, raw)) = Self::refresh_per_window_backdrop(
                                &mut udev.per_window_backdrops,
                                &self.wm,
                                &mut renderer,
                                *id,
                                &below_ids,
                                &placed,
                                &below_layer_surfaces,
                                deco_scale,
                                out_size,
                                backdrop_blur,
                            )
                        {
                            window_tex = Some(tex);
                            window_radius = radius;
                            edge_tex = raw;
                        }
                    }
                    if let Some(backdrop_tex) = window_tex {
                        use smithay::backend::renderer::Texture;
                        let frost_size = (backdrop_tex.width(), backdrop_tex.height());
                        let snapshot_scale = [
                            win_size.w as f32 / (ds as f32 * backdrop_tex.width().max(1) as f32),
                            win_size.h as f32 / (ds as f32 * backdrop_tex.height().max(1) as f32),
                        ];
                        // e22s04 self-sample: the window's own blurred
                        // content goes UNDER the backdrop element
                        // (pushed first = drawn below it), and the
                        // backdrop alpha drops to the complement so
                        // premultiplied blending yields
                        // backdrop*(1-self) + own*self.
                        let mut backdrop_alpha = 1.0f32;
                        if glass_settings.self_sample > 0.0
                            && let Some(own_tex) = udev
                                .cached_window_textures
                                .borrow()
                                .get(id)
                                .map(|cached| cached.texture.clone())
                        {
                            let own_buffer = TextureBuffer::from_texture(
                                renderer.gl_renderer(),
                                own_tex,
                                1,
                                Transform::Normal,
                                None,
                            );
                            let own_inner = TextureRenderElement::from_texture_buffer(
                                (win_loc.x as f64, win_loc.y as f64),
                                &own_buffer,
                                Some(1.0),
                                None,
                                Some(Size::<i32, Logical>::from((
                                    rect.width as i32,
                                    rect.height as i32,
                                ))),
                                Kind::Unspecified,
                            );
                            let own_elem = crate::backdrop::BlurElement::new(
                                &mut renderer,
                                own_inner,
                                Rectangle::new(win_loc, win_size),
                                corners,
                                backdrop_blur,
                                &glass_settings,
                            );
                            elements.push(EswmRenderElements::Backdrop(own_elem));
                            backdrop_alpha =
                                backdrop_alpha_for_self_sample(glass_settings.self_sample as f32);
                        }
                        let src_rect = Rectangle::<f64, Logical>::new(
                            Point::from((win_loc.x as f64 / ds, win_loc.y as f64 / ds)),
                            Size::from((win_size.w as f64 / ds, win_size.h as f64 / ds)),
                        );
                        let buffer = TextureBuffer::from_texture(
                            renderer.gl_renderer(),
                            backdrop_tex,
                            1,
                            Transform::Normal,
                            None,
                        );
                        let tex_elem = TextureRenderElement::from_texture_buffer(
                            (win_loc.x as f64, win_loc.y as f64),
                            &buffer,
                            Some(backdrop_alpha),
                            Some(src_rect),
                            Some(Size::<i32, Logical>::from((
                                rect.width as i32,
                                rect.height as i32,
                            ))),
                            Kind::Unspecified,
                        );
                        let blur_elem = crate::backdrop::BlurElement::new(
                            &mut renderer,
                            tex_elem,
                            Rectangle::new(win_loc, win_size),
                            corners,
                            window_radius,
                            &glass_settings,
                        )
                        .with_source_scale(snapshot_scale)
                        .with_optics(pointer_location, deco_scale, optics)
                        .with_slab(&glass_settings, deco_scale, None)
                        .with_edge_detail(
                            &glass_settings,
                            frost_size,
                            edge_tex.as_ref(),
                        );
                        elements.push(EswmRenderElements::Backdrop(blur_elem));
                    }
                }
            }
        }

        // Dock bar at bottom of output (DRM primary path). Click-to-focus /
        // toggle-minimize handled in udev input handler.
        // Rendered into dock_elements and spliced to the FRONT of `elements`
        // afterwards: smithay draws index 0 last (on top), so windows pushed
        // earlier must not cover the dock strip.
        let mut dock_elements: Vec<EswmRenderElements<UdevRenderer<'_>>> = Vec::new();

        /// Embedded 5x7 bitmap font for dock labels (no external crate, no panic risk).
        /// Each glyph is 5 columns x 7 rows, 1 bit per pixel, MSB-first bytes.
        const FONT_5X7: &[(char, [u8; 7])] = &[
            (
                'A',
                [
                    0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001,
                ],
            ),
            (
                'B',
                [
                    0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110,
                ],
            ),
            (
                'C',
                [
                    0b01110, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b01110,
                ],
            ),
            (
                'D',
                [
                    0b11110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b11110,
                ],
            ),
            (
                'E',
                [
                    0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111,
                ],
            ),
            (
                'F',
                [
                    0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000,
                ],
            ),
            (
                'G',
                [
                    0b01110, 0b10000, 0b10000, 0b10011, 0b10101, 0b10001, 0b01110,
                ],
            ),
            (
                'H',
                [
                    0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001,
                ],
            ),
            (
                'I',
                [
                    0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b11111,
                ],
            ),
            (
                'J',
                [
                    0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b10100, 0b01110,
                ],
            ),
            (
                'K',
                [
                    0b10001, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010, 0b10001,
                ],
            ),
            (
                'L',
                [
                    0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111,
                ],
            ),
            (
                'M',
                [
                    0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001,
                ],
            ),
            (
                'N',
                [
                    0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001, 0b10001,
                ],
            ),
            (
                'O',
                [
                    0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110,
                ],
            ),
            (
                'P',
                [
                    0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000,
                ],
            ),
            (
                'Q',
                [
                    0b01110, 0b10001, 0b10001, 0b10001, 0b10101, 0b11010, 0b01110,
                ],
            ),
            (
                'R',
                [
                    0b11110, 0b10001, 0b10001, 0b11110, 0b11000, 0b10100, 0b10010,
                ],
            ),
            (
                'S',
                [
                    0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b10001, 0b01110,
                ],
            ),
            (
                'T',
                [
                    0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100,
                ],
            ),
            (
                'U',
                [
                    0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110,
                ],
            ),
            (
                'V',
                [
                    0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100,
                ],
            ),
            (
                'W',
                [
                    0b10001, 0b10001, 0b10001, 0b10101, 0b10101, 0b11011, 0b10001,
                ],
            ),
            (
                'X',
                [
                    0b10001, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001, 0b10001,
                ],
            ),
            (
                'Y',
                [
                    0b10001, 0b10001, 0b01010, 0b00100, 0b00100, 0b00100, 0b00100,
                ],
            ),
            (
                'Z',
                [
                    0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b11111,
                ],
            ),
            (
                '0',
                [
                    0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110,
                ],
            ),
            (
                '1',
                [
                    0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
                ],
            ),
            (
                '2',
                [
                    0b01110, 0b10001, 0b00001, 0b00110, 0b01000, 0b10000, 0b11111,
                ],
            ),
            (
                '3',
                [
                    0b01110, 0b10001, 0b00001, 0b00110, 0b00001, 0b10001, 0b01110,
                ],
            ),
            (
                '4',
                [
                    0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010,
                ],
            ),
            (
                '5',
                [
                    0b11111, 0b10000, 0b10000, 0b11110, 0b00001, 0b10001, 0b01110,
                ],
            ),
            (
                '6',
                [
                    0b01110, 0b10000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110,
                ],
            ),
            (
                '7',
                [
                    0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000,
                ],
            ),
            (
                '8',
                [
                    0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110,
                ],
            ),
            (
                '9',
                [
                    0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b10001, 0b01110,
                ],
            ),
            (
                ' ',
                [
                    0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b00000,
                ],
            ),
            (
                '.',
                [
                    0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b00011,
                ],
            ),
            (
                ':',
                [
                    0b00000, 0b00000, 0b00011, 0b00000, 0b00011, 0b00000, 0b00000,
                ],
            ),
            (
                '-',
                [
                    0b00000, 0b00000, 0b00000, 0b01110, 0b00000, 0b00000, 0b00000,
                ],
            ),
            (
                '/',
                [
                    0b00000, 0b00000, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000,
                ],
            ),
            (
                '?',
                [
                    0b01110, 0b10001, 0b00001, 0b00110, 0b00100, 0b00000, 0b00100,
                ],
            ),
        ];

        // Dock geometry belongs to *this* output: its height, work area and
        // entries. The old code drew the primary dock on every monitor.
        let dock_output = self.wm.output_id_by_name(&output.name());
        let dock_height = dock_output
            .map(|id| self.wm.dock_height_for_output(id))
            .unwrap_or(0);
        let strip = dock_output.and_then(|id| self.wm.dock_strip(id));
        tracing::debug!(
            "dock debug: dock_height={} mode_size={:?} entries={}",
            dock_height,
            mode_size.map(|s| (s.w, s.h)),
            dock_output
                .map(|id| self.wm.dock_entries_for(id).len())
                .unwrap_or(0)
        );
        if let (Some(id), Some(strip)) = (dock_output, strip) {
            let entries = self.wm.dock_entries_for(id);
            let n = entries.len() as u32;
            tracing::debug!(
                "dock debug: drawing dock at y={} h={} n={} strip={:?}",
                strip.y,
                strip.height,
                n,
                strip
            );
            if n > 0 {
                let dock_y = strip.y as f64;
                let dock_h = strip.height as i32;
                let total_w = strip.width as i32;
                let seg_w = total_w / n as i32;

                // Z-order (smithay: earlier index = on top): segments are
                // pushed first, the base bar LAST so it sits at the BOTTOM
                // and shows through the 1px gaps between segments. Pushing
                // it first made it cover everything (black dock bug).

                // Buffer cache: rebuild only when geometry or entry states
                // change. Same MemoryRenderBuffer across frames = smithay
                // texture cache hit = no per-frame upload (the lag cause).
                let sig = crate::dock_buffer_signature(id, &entries, total_w, dock_h);
                let rebuild = {
                    let cached = self.dock_buffers.lock().unwrap();
                    match &*cached {
                        Some((old_sig, _)) => *old_sig != sig,
                        None => true,
                    }
                };
                if rebuild {
                    let mut bufs = Vec::with_capacity(entries.len() + 1);
                    for (i, entry) in entries.iter().enumerate() {
                        let w = if i as u32 == n.saturating_sub(1) {
                            total_w.saturating_sub(seg_w * (n.saturating_sub(1) as i32))
                        } else {
                            seg_w
                        };
                        if w <= 2 {
                            continue;
                        }
                        // Inset 1px left/right/top so the base bar shows as
                        // separators; bottom stays flush with the screen edge.
                        // e08s01t2: use saturating helper — subtraction used
                        // to underflow and panic on tiny dock heights.
                        let (seg_w_in, seg_h) = dock_inner_size(w, dock_h);
                        let color: [u8; 4] = if entry.focused {
                            [70u8, 110, 170, 255] // focused: clearly blue
                        } else if entry.minimized {
                            [30u8, 30, 30, 255] // minimized: near-black
                        } else {
                            [70u8, 70, 70, 255] // active: medium gray
                        };
                        let mut pix = Vec::with_capacity(seg_w_in * seg_h * 4);
                        for _ in 0..(seg_w_in * seg_h) {
                            pix.extend_from_slice(&color);
                        }
                        // Stamp the label glyph directly into the segment
                        // pixels (white on the segment color, fully opaque).
                        let label = entry
                            .app_id
                            .chars()
                            .next()
                            .or_else(|| entry.title.chars().next())
                            .unwrap_or('?')
                            .to_ascii_uppercase();
                        let rows = FONT_5X7
                            .iter()
                            .find(|(g, _)| *g == label)
                            .map(|(_, r)| *r)
                            .unwrap_or([0; 7]);
                        let layout = dock_segment_layout(seg_w_in, seg_h);
                        let s = layout.scale;
                        let ox = layout.offset_x;
                        let oy = layout.offset_y;
                        for (ry, &bits) in rows.iter().enumerate() {
                            for rx in 0..5u32 {
                                if bits & (1 << (4 - rx)) != 0 {
                                    for sy in 0..s {
                                        for sx in 0..s {
                                            let x = ox + rx as usize * s + sx;
                                            let y = oy + ry * s + sy;
                                            let idx = (y * seg_w_in + x) * 4;
                                            pix[idx] = 255;
                                            pix[idx + 1] = 255;
                                            pix[idx + 2] = 255;
                                        }
                                    }
                                }
                            }
                        }
                        bufs.push(MemoryRenderBuffer::from_slice(
                            &pix,
                            Fourcc::Argb8888,
                            (seg_w_in as i32, seg_h as i32),
                            1,
                            Transform::Normal,
                            None,
                        ));
                    }
                    // Base bar LAST = bottom z: shows through the 1px gaps
                    // between segments so they read as separate buttons.
                    {
                        let mut pix = Vec::with_capacity(total_w as usize * dock_h as usize * 4);
                        for _ in 0..(total_w as usize * dock_h as usize) {
                            pix.extend_from_slice(&[15u8, 15, 15, 255]);
                        }
                        bufs.push(MemoryRenderBuffer::from_slice(
                            &pix,
                            Fourcc::Argb8888,
                            (total_w, dock_h),
                            1,
                            Transform::Normal,
                            None,
                        ));
                    }
                    *self.dock_buffers.lock().unwrap() = Some((sig, bufs));
                }
                let dock_buffers = self.dock_buffers.lock().unwrap();
                if let Some((_, bufs)) = dock_buffers.as_ref() {
                    for (i, buf) in bufs.iter().enumerate() {
                        let pos = if i < entries.len() {
                            let seg_x = strip.x as f64 + i as f64 * seg_w as f64 + 1.0;
                            Point::from((seg_x, dock_y))
                        } else {
                            Point::from((strip.x as f64, dock_y))
                        };
                        if let Ok(elem) = MemoryRenderBufferRenderElement::from_buffer(
                            &mut renderer,
                            pos,
                            buf,
                            None,
                            None,
                            None,
                            Kind::Unspecified,
                        ) {
                            dock_elements.push(EswmRenderElements::Cursor(elem));
                        }
                    }
                }
            }
        }
        // e08s02t4: assemble bands in the policy order. Index 0 draws last
        // (on top): cursor, lock surface, fullscreen, overlay/top, dock, windows, background.
        let session_locked = self.session_locked;
        let fullscreen_active = placed.iter().any(|(_, _, _, id, _, _, _, _)| {
            matches!(
                self.wm.window(*id).map(|w| w.mode.presentation),
                Some(wm::Presentation::Fullscreen)
            )
        });
        // Collect lock surface elements when session is locked. The surface
        // tree carries subsurfaces too, so use the same helper as client
        // windows instead of poking one surface and hoping for the best.
        let mut lock_surface_elements: Vec<EswmRenderElements<UdevRenderer<'_>>> = Vec::new();
        if session_locked {
            let output_id = self
                .wm
                .outputs()
                .find(|o| o.name == output.name())
                .map(|o| o.id);
            if let Some(lock_surface) = output_id.and_then(|id| self.lock_surfaces.get(&id)) {
                let location = output
                    .current_location()
                    .to_f64()
                    .to_physical(output.current_scale().fractional_scale())
                    .to_i32_round();
                let tree = render_elements_from_surface_tree(
                    &mut renderer,
                    lock_surface.wl_surface(),
                    location,
                    Scale::from(output.current_scale().fractional_scale()),
                    1.0,
                    Kind::Unspecified,
                );
                lock_surface_elements.extend(tree.into_iter().map(EswmRenderElements::Surface));
            }
        }
        let mut frame_elements: Vec<EswmRenderElements<UdevRenderer<'_>>> = Vec::new();
        for band in render_band_order(fullscreen_active, session_locked) {
            match band {
                RenderBand::Cursor => frame_elements.append(&mut cursor_elements),
                RenderBand::LockSurface => frame_elements.append(&mut lock_surface_elements),
                RenderBand::Fullscreen => frame_elements.append(&mut fullscreen_elements),
                RenderBand::OverlayTop => frame_elements.append(&mut layer_elements_above),
                RenderBand::Dock => frame_elements.append(&mut dock_elements),
                RenderBand::Windows => frame_elements.append(&mut elements),
                RenderBand::Bottom => frame_elements.append(&mut layer_elements_bottom),
                RenderBand::Background => frame_elements.append(&mut layer_elements_background),
            }
        }
        elements = frame_elements;

        // shortcut: with no clients AND no cursor the damage tracker marks the
        // frame empty and it never scans out; prime it with a 1x1 element
        // (upgrade: proper cursor always present)
        if elements.is_empty() {
            let blank = MemoryRenderBuffer::from_slice(
                &[1, 0, 0, 255],
                Fourcc::Argb8888,
                (1, 1),
                1,
                Transform::Normal,
                None,
            );
            if let Ok(primed) = MemoryRenderBufferRenderElement::from_buffer(
                &mut renderer,
                Point::from((0f64, 0f64)),
                &blank,
                None,
                None,
                None,
                Kind::Unspecified,
            ) {
                elements.push(EswmRenderElements::Cursor(primed));
            }
        }

        // e25s01: screencopy captures ride this frame's element list
        // (drawn into client buffers before the scanout submit).
        // Empty queue is one vec partition — the common case stays
        // free; screenshots are rare, frames are not.
        let ready_captures = self
            .screencopy_state
            .take_ready_for_output(&output.name().to_string());
        for capture in ready_captures {
            execute_capture(&mut renderer, &elements, &capture);
        }
        // e27s01: ext-image-copy captures ride the same frame
        // (output sources) or their window's own tree (toplevels).
        let image_captures = self.image_capture_state.take_pending();
        for capture in image_captures {
            match capture.kind {
                crate::image_capture::PendingKind::Output {
                    mode_size,
                    overlay_cursor,
                    transform_normal,
                    dmabuf_format,
                } => execute_image_output(
                    &mut renderer,
                    &elements,
                    &capture,
                    mode_size,
                    overlay_cursor,
                    transform_normal,
                    dmabuf_format,
                ),
                crate::image_capture::PendingKind::Toplevel { window_id } => {
                    let resolved = (|| {
                        let window = self.wm.window(window_id)?;
                        let tl = self.toplevels.get(&window_id)?;
                        Some((
                            tl.wl_surface().clone(),
                            window.target_rect,
                            window.xdg_offset,
                            window.fill_scale,
                        ))
                    })();
                    match resolved {
                        Some((ws, target_rect, xdg_offset, fill_scale)) => {
                            execute_image_toplevel(
                                &mut renderer,
                                &ws,
                                target_rect,
                                xdg_offset,
                                fill_scale,
                                &capture,
                            );
                            // The copy consumes a frame even if the display has
                            // no damage. Hidden trees miss the presentation callbacks.
                            if !self.session_locked {
                                // Draining here also covers an occluded window.
                                // A later display callback sees an empty queue.
                                send_frames_surface_tree(
                                    &ws,
                                    udev.start.elapsed().as_millis() as u32,
                                );
                            }
                        }
                        None => crate::image_capture::fail_image_capture_stopped(&capture),
                    }
                }
            }
        }

        let device_backend = match udev.backends.get_mut(&node) {
            Some(b) => b,
            None => return false,
        };
        let surface = match device_backend.surfaces.get_mut(&crtc) {
            Some(s) => s,
            None => return false,
        };

        tracing::debug!(
            "render debug: output.current_location={:?} output.current_transform={:?} output.current_scale={:?} output.current_mode={:?}",
            output.current_location(),
            output.current_transform(),
            output.current_scale(),
            output.current_mode()
        );
        let _ = mode_size;

        let prep_started = Instant::now();
        let zoom = self.touchpad.zoom.unwrap_or(1.);
        let clear = smithay::backend::renderer::Color32F::new(0.6, 0.6, 0.6, 1.0);
        let magnified = if zoom > 1. && !self.session_locked {
            zoom_frame(
                &mut renderer,
                &elements,
                &mut surface.zoom_texture,
                &output,
                pointer_location,
                zoom,
                clear,
            )
            .inspect_err(|why| warn!("desktop zoom skipped: {why}"))
            .ok()
        } else {
            surface.zoom_texture = None;
            None
        };
        let result = if let Some(scene) = magnified {
            surface
                .drm_output
                .render_frame(&mut renderer, &[scene], clear, FrameFlags::empty())
                .map(|r| (!r.is_empty, r.states))
        } else {
            surface
                .drm_output
                .render_frame(
                    &mut renderer,
                    &elements,
                    clear,
                    FrameFlags::ALLOW_PRIMARY_PLANE_SCANOUT_ANY
                        | FrameFlags::ALLOW_CURSOR_PLANE_SCANOUT,
                )
                .map(|r| (!r.is_empty, r.states))
        }
        .map_err(|err| match err {
            smithay::backend::drm::compositor::RenderFrameError::PrepareFrame(err) => {
                SwapBuffersError::from(err)
            }
            smithay::backend::drm::compositor::RenderFrameError::RenderFrame(
                OutputDamageTrackerError::Rendering(err),
            ) => SwapBuffersError::from(err),
            _ => unreachable!(),
        });

        let prep_ms = prep_started.elapsed().as_secs_f64() * 1000.0;

        let mut sent_callbacks = false;
        let mut queued_ok = false;
        let mut stat_frame = false;
        let mut stat_empty = false;
        let mut stat_ms = 0.0f64;
        let mut stat_queue_ms = 0.0f64;
        let mut stat_queue_err = false;
        let mut pending_animation_wake = false;
        let reschedule = match result {
            Ok((_is_empty, _states)) => {
                // Only tell clients "your frame is on screen" when a flip
                // actually happened; a callback for unchanged content invites a
                // pointless commit.
                sent_callbacks = false;
                // queue_frame is what page-flips the prepared buffer, and it is
                // also what applies cursor-plane-only updates. Never skip it on
                // the strength of render_frame's is_empty hint: a pointer-only
                // change has no primary-plane damage yet still moves the cursor,
                // and skipping the flip made the cursor vanish.
                let mut empty_error = false;
                // Collect wp_presentation feedback from every surface drawn in
                // this frame and hand it to queue_frame as user-data; the
                // frame_finish handler marks it presented on the flip (and
                // dropping it marks it discarded). Without this, self-
                // presenting clients (skwd-wall-vk video wallpapers) stall
                // at presented=0 and never show frames.
                let mut feedback = OutputPresentationFeedback::new(&output);
                for wl_surface in placed.iter().map(|t| &t.0) {
                    take_presentation_feedback_surface_tree(
                        wl_surface,
                        &mut feedback,
                        |_, _| Some(output.clone()),
                        |_, _| wp_presentation_feedback::Kind::empty(),
                    );
                }
                for layer in self.layer_shell_state.layer_surfaces() {
                    take_presentation_feedback_surface_tree(
                        layer.wl_surface(),
                        &mut feedback,
                        |_, _| Some(output.clone()),
                        |_, _| wp_presentation_feedback::Kind::empty(),
                    );
                }
                for lock_surface in self.lock_surfaces.values() {
                    take_presentation_feedback_surface_tree(
                        lock_surface.wl_surface(),
                        &mut feedback,
                        |_, _| Some(output.clone()),
                        |_, _| wp_presentation_feedback::Kind::empty(),
                    );
                }
                let queue_started = Instant::now();
                let queued = match surface.drm_output.queue_frame(Some(feedback)) {
                    Ok(()) => {
                        surface.frame_in_flight = true;
                        surface.queued_at = Some(queue_started);
                        true
                    }
                    Err(err) => {
                        // EmptyFrame is benign: nothing changed, so there is
                        // nothing to present. Any other error deserves a retry.
                        if matches!(err, FrameError::EmptyFrame) {
                            empty_error = true;
                        } else {
                            stat_queue_err = true;
                            debug!("queue_frame: {err:?}");
                        }
                        false
                    }
                };
                stat_queue_ms = queue_started.elapsed().as_secs_f64() * 1000.0;
                if stat_queue_ms > 100.0 {
                    warn!(ms = stat_queue_ms, "slow queue_frame");
                }
                let outcome = frame_outcome(empty_error, queued);
                pending_animation_wake = empty_frame_keeps_animation(outcome, animations_live);
                if queued {
                    stat_frame = true;
                    stat_ms = render_started.elapsed().as_secs_f64() * 1000.0;
                    // The flip is queued, so the buffer is committed: this is
                    // the moment the client may render its next frame while
                    // ours is in flight (Hyprland sends callbacks here too).
                    sent_callbacks = true;
                    tracing::debug!(
                        "render: {} elements, queued (placed={})",
                        elements.len(),
                        placed.len()
                    );
                    // First paint after a workspace switch: measure the
                    // user-perceived keypress -> window-visible latency.
                    if let Some(switch_at) = self.switch_paint_pending.take() {
                        let ms = switch_at.elapsed().as_secs_f64() * 1000.0;
                        let out = self
                            .udev
                            .as_ref()
                            .and_then(|u| u.backends.get(&node))
                            .and_then(|b| b.surfaces.get(&crtc))
                            .and_then(|s| self.wm.output_id_by_name(&s.output.name()));
                        let ws = out
                            .and_then(|id| self.wm.output(id))
                            .map(|o| o.active_workspace);
                        let ws_windows = ws
                            .and_then(|w| self.wm.workspace(w))
                            .map(|w| w.windows.len())
                            .unwrap_or(0);
                        tracing::info!(
                            "workspace switch paint: {ms:.1} ms after keypress, ws={:?} windows={} placed={}",
                            ws,
                            ws_windows,
                            placed.len(),
                        );
                    }
                } else if empty_error {
                    stat_empty = true;
                }
                queued_ok = outcome.satisfied();
                // Retry only on a real failure; an empty frame is already done.
                !outcome.satisfied()
            }
            Err(err) => {
                debug!("error during rendering: {err:#?}");
                match err {
                    SwapBuffersError::AlreadySwapped => false,
                    SwapBuffersError::TemporaryFailure(err) => match err.downcast_ref::<DrmError>()
                    {
                        Some(DrmError::DeviceInactive) => true,
                        Some(DrmError::Access(DrmAccessError { source, .. })) => {
                            source.kind() == io::ErrorKind::PermissionDenied
                        }
                        _ => false,
                    },
                    SwapBuffersError::ContextLost(err) => match err.downcast_ref::<DrmError>() {
                        Some(DrmError::TestFailed(_)) => {
                            // reset state after a tty switch broke crtc <-> connector bindings
                            let res = self
                                .udev
                                .as_mut()
                                .unwrap()
                                .backends
                                .get_mut(&node)
                                .map(|b| b.drm_output_manager.device_mut().reset_state());
                            if let Some(res) = res {
                                res.expect("failed to reset drm device");
                            }
                            true
                        }
                        _ => exit_on_context_lost(&err),
                    },
                }
            }
        };

        // frame callbacks were previously sent inline; the udev mutable borrow
        // (needed for queue_frame) is live here, so send after the match instead.
        if sent_callbacks {
            let gap = output
                .current_mode()
                .map(|m| callback_min_gap_ms(m.refresh as u32))
                .unwrap_or(16);
            self.frame_callbacks(gap, placed.iter().map(|t| &t.0));
        }

        if reschedule {
            let output_refresh = output.current_mode().map(|m| m.refresh).unwrap_or(60_000);
            let wait = Duration::from_millis(1_000_000 / output_refresh as u64);
            let timer = Timer::from_duration(wait);
            self.handle
                .as_ref()
                .unwrap()
                .clone()
                .insert_source(timer, move |_, _, data: &mut State| {
                    if !data.redraw_needed {
                        return TimeoutAction::Drop;
                    }
                    if data.render(node, Some(crtc), now(data)) {
                        data.redraw_needed = false;
                    }
                    TimeoutAction::Drop
                })
                .expect("failed to schedule damage test timer");
        }

        // BUG-2026-12-03: an empty frame during a bounded animation asks for no
        // page flip, so no vblank will request the next step. Wake after one
        // refresh so the clock advances; each wake returns Drop, so at most one
        // timer exists per empty animation step. No pixels changed, but the
        // show is not over — someone still has to call the next beat.
        if pending_animation_wake {
            let output_refresh = output
                .current_mode()
                .map(|m| m.refresh)
                .filter(|refresh| *refresh > 0)
                .unwrap_or(60_000);
            let wait = Duration::from_millis(1_000_000 / output_refresh as u64);
            let timer = Timer::from_duration(wait);
            self.handle
                .as_ref()
                .unwrap()
                .clone()
                .insert_source(timer, |_, _, data: &mut State| {
                    data.redraw_needed = true;
                    TimeoutAction::Drop
                })
                .expect("failed to schedule animation wake timer");
        }

        if let Some(u) = self.udev.as_mut() {
            if stat_frame {
                u.stats.record_frame(stat_ms, prep_ms, stat_queue_ms);
                // How long did the user wait for this frame? A commit that
                // arrived just before the present waited a millisecond; one
                // that sat through the whole gap is the stall we care about.
                let presented = Instant::now();
                let commit_wait = u.last_commit_at.take().map(|at| latency_ms(at, presented));
                if let Some(ms) = commit_wait {
                    u.stats.record_latency(ms);
                    if is_hitch(commit_wait) {
                        warn!("presented {ms:.0} ms after commit (late)");
                    }
                }
                // Input that waited is a frozen cursor / unresponsive keys,
                // which is a different failure from a late client frame.
                let input_wait = u.last_input_at.take().map(|at| latency_ms(at, presented));
                if let Some(ms) = input_wait {
                    u.stats.input_max_ms = u.stats.input_max_ms.max(ms);
                }
                if is_hitch(input_wait) {
                    let ms = input_wait.unwrap_or_default();
                    warn!("presented {ms:.0} ms after input (late)");
                }
                // Keep the gap for the stats line; it is only a hitch if one of
                // the waits above says something was actually queued.
                if let Some(gap) = u.stats.record_present(presented) {
                    if is_hitch(commit_wait) || is_hitch(input_wait) {
                        warn!("frame gap {gap:.0} ms had work waiting");
                    } else {
                        debug!("frame gap {gap:.0} ms (idle)");
                    }
                }
            }
            if stat_empty {
                u.stats.empty += 1;
            }
            if stat_queue_err {
                u.stats.queue_err += 1;
            }
            render_stats_tick(u);
        }
        // An accepted empty frame is clear too: no client pixels were painted.
        if queued_ok {
            self.mark_session_output_cleared(&output.name());
        }

        queued_ok
    }

    // e05s04t3: send frame callbacks only to surfaces drawn this frame, paced by
    // the panel refresh (see callback_min_gap_ms).
    fn frame_callbacks<'a, I>(&mut self, min_gap_ms: u32, surfaces: I)
    where
        I: Iterator<Item = &'a WlSurface>,
    {
        // One clock, always. render() takes its timestamp from the caller, and
        // the two callers use different epochs: the event loop passes ms since
        // start while the vblank timer passes the DRM event's ms since boot.
        // Mixing them made the pacing gate read 0 and drop every callback, so
        // animated clients went quiet and then burst. Derive the time here from
        // the same clock that stamps last_frame_callback_ms.
        // Two clocks, two opinions on what time it is, and the client pays for
        // the argument. One clock from now on.
        let time = now(self);
        let elapsed = time.saturating_sub(self.last_frame_callback_ms);
        if !callback_due(elapsed, min_gap_ms) {
            return;
        }
        self.last_frame_callback_ms = time;
        for surface in surfaces {
            send_frames_surface_tree(surface, time);
        }
        for surface in self.layer_shell_state.layer_surfaces() {
            send_frames_surface_tree(surface.wl_surface(), time);
        }
        // e13s01: lock surfaces are drawn too, and their clients pace
        // rendering (fade-in!) on frame callbacks. Skipping them left
        // hyprlock stuck at alpha≈0 — an invisible lock screen over a
        // perfectly visible desktop. The password worked; nobody could
        // see where to type it.
        for surface in self.lock_surfaces.values() {
            send_frames_surface_tree(surface.wl_surface(), time);
        }
    }
}

struct SurfaceData {
    zoom_texture: Option<GlesTexture>,
    dh: DisplayHandle,
    render_node: Option<DrmNode>,
    global: Option<GlobalId>,
    output: Output,
    drm_output: DrmOutput<
        GbmAllocator<DrmDeviceFd>,
        GbmFramebufferExporter<DrmDeviceFd>,
        Option<OutputPresentationFeedback>,
        DrmDeviceFd,
    >,
    last_presentation_time: Option<Duration>,
    vblank_throttle_timer: Option<RegistrationToken>,
    /// True between queue_frame and the matching vblank (see frame_finish).
    frame_in_flight: bool,
    /// When queue_frame accepted the flip; the vblank latency is measured from
    /// here so a slow flip can be blamed on the kernel rather than on us.
    queued_at: Option<Instant>,
}

impl Drop for SurfaceData {
    fn drop(&mut self) {
        if let Some(global) = self.global.take() {
            self.dh.remove_global::<State>(global);
        }
    }
}

pub(crate) struct BackendData {
    surfaces: HashMap<crtc::Handle, SurfaceData>,
    drm_output_manager: DrmOutputManager<
        GbmAllocator<DrmDeviceFd>,
        GbmFramebufferExporter<DrmDeviceFd>,
        Option<OutputPresentationFeedback>,
        DrmDeviceFd,
    >,
    drm_scanner: DrmScanner,
    render_node: Option<DrmNode>,
    registration_token: RegistrationToken,
    /// True when this fd held DRM master. smithay's `is_privileged()` is
    /// crate-private, so eswm records the same ioctl result at device open.
    drm_master: bool,
}

/// Teardown seam for BUG-2026-11-22-DRM-RESTORE-PERMISSION. smithay restores
/// the previous DRM mode on drop only while the device is still active. A card
/// that never acquired master cannot perform that ioctl, so it is paused
/// before drop. A privileged card keeps the restore AND the single master
/// release in `DrmDeviceFd::drop`; pausing it would skip the getty restore and
/// release master twice. — we only tuck in the GPUs that own nothing.
trait Quiesce {
    fn drm_master(&self) -> bool;
    fn quiesce(&mut self);
}

impl Quiesce for BackendData {
    fn drm_master(&self) -> bool {
        self.drm_master
    }

    fn quiesce(&mut self) {
        self.drm_output_manager.pause();
    }
}

/// Visit every backend, not just those present when the session was paused:
/// a card hot-added while paused is still active and would log the ERROR.
fn quiesce_unprivileged<'a, I, D>(backends: I)
where
    I: IntoIterator<Item = &'a mut D>,
    D: Quiesce + 'a,
{
    for backend in backends {
        if !backend.drm_master() {
            backend.quiesce();
        }
    }
}

impl UdevData {
    pub(crate) fn forget_layer_glass(&mut self, id: ObjectId) {
        // A departed panel doesn't need a lifetime supply of masks.
        self.layer_glass_masks.remove(&id);
        self.glass_gate_seen.remove(&id);
    }

    fn release_backdrops(&mut self) {
        // Live layer masks still supply shadow bounds with blur disabled.
        self.backdrop_texture = None;
        self.backdrop_blur_texture = None;
        self.backdrop_levels.clear();
        self.liquid_full = None;
        self.liquid_levels.clear();
        self.backdrop_xray_texture = None;
        self.backdrop_xray_blur_texture = None;
        self.backdrop_xray_levels.clear();
        self.per_window_backdrops.clear();
    }

    /// Drop every in-flight pointer gesture (e13s01). Locking the session
    /// mid-drag must park the window where it is — no drag ghosts allowed.
    pub fn clear_pointer_gestures(&mut self) {
        self.drag = None;
        // e29s01: and the pad's half-finished swipe — locking
        // mid-flick resolves nothing, ghosts stay ghosted.
        self.gesture = None;
        self.pointer_focus = None;
        self.cursor_image = CursorImageStatus::default_named();
        // intercepted_keys deliberately NOT cleared: a key intercepted
        // before the lock (Super+L!) must have its release intercepted too,
        // or the lock client gets a stray release for a press it never saw.
    }
}

impl Drop for UdevData {
    fn drop(&mut self) {
        // Covers every teardown, including early `?` returns during setup that
        // bypass the end-of-loop path. `state` drops before `display`, so the
        // globals removed by pause() are still alive here.
        // Past this line the GL contexts drop too; a hang stops the
        // log between the two lines (round 8's silent exit).
        info!("UdevData drop: quiescing backends");
        quiesce_unprivileged(self.backends.values_mut());
        info!("UdevData drop: quiesce done (renderer field drops follow)");
    }
}

#[derive(Debug)]
#[allow(dead_code)] // payloads exist to make hotplug failure logs useful
enum DeviceAddError {
    DeviceOpen(String),
    DrmDevice(DrmError),
    GbmDevice(std::io::Error),
    DrmNode(CreateDrmNodeError),
    AddNode(egl::Error),
    NoRenderNode,
    PrimaryGpuMissing,
    Renderer(String),
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn browser_child_surface_receives_local_pointer() {
        let pos = Point::from((150.5, 97.25));
        let origin = Point::from((10.25, 20.0));
        let hit = client_tree_hit(1, pos, origin, |_, local| {
            assert_eq!(local, Point::from((140.25, 77.25)));
            Some((2, Point::from((120, 60))))
        });
        assert_eq!(hit, (2, Point::from((130.25, 80.0))));
        assert_eq!(client_tree_hit(1, pos, origin, |_, _| None), (1, origin));
    }

    #[test]
    fn layer_mask_tracks_each_commit_and_resize() {
        let size = Size::from((960, 581));
        let mut commit = CommitCounter::default();
        let old = LayerMaskKey { commit, size };
        assert_eq!(old, LayerMaskKey { commit, size });
        assert_ne!(
            old,
            LayerMaskKey {
                commit,
                size: Size::from((960, 600))
            }
        );
        commit.increment();
        assert_ne!(old, LayerMaskKey { commit, size });
    }

    #[test]
    fn layer_mask_uses_clipped_physical_input_bounds() {
        let size = Size::from((960, 581));
        let rect = Rectangle::new((300, -8).into(), (400, 108).into());
        assert_eq!(
            mask_input_bounds(Some(rect), size, 1.5),
            Some(Rectangle::new((450, 0).into(), (510, 150).into()))
        );
        assert_eq!(mask_input_bounds(None, size, 1.0), None);
        let outside = Rectangle::new((980, 0).into(), (16, 16).into());
        assert_eq!(mask_input_bounds(Some(outside), size, 1.0), None);
    }

    #[test]
    fn desktop_zoom_keeps_pointer_fixed_and_samples_inside_frame() {
        for factor in [1., 1.25, 2., 100.] {
            for (x, y) in [(0., 0.), (431.25, 670.5), (1919., 1199.), (-10., 1300.)] {
                let src = zoom_source((1920, 1200), (x, y), factor);
                assert!(src.loc.x >= 0. && src.loc.y >= 0.);
                assert!(src.loc.x + src.size.w <= 1920.00001);
                assert!(src.loc.y + src.size.h <= 1200.00001);
                let (px, py) = (x.clamp(0., 1920.), y.clamp(0., 1200.));
                assert!(((px - src.loc.x) * factor - px).abs() < 0.00001);
                assert!(((py - src.loc.y) * factor - py).abs() < 0.00001);
            }
        }
    }

    #[test]
    fn keyboard_zoom_uses_current_pinch_level() {
        let display = wayland_server::Display::<State>::new().unwrap();
        let mut state = crate::new_state("test", &display.handle(), true);
        state.touchpad.zoom = Some(1.6);
        for (action, expected) in [
            ("zoom_in", 2.),
            ("zoom_out", 1.6),
            ("zoom_out", 1.28),
            ("zoom_out", 1.024),
            ("zoom_out", 1.),
        ] {
            let _ = execute_action(&mut state, action, None, &None, &None);
            assert!((state.touchpad.zoom.unwrap() - expected).abs() < 1e-8);
            assert!(state.redraw_needed);
        }
    }
    // e32s04t5: the 8 layout actions route through execute_action; percent
    // arg scales the step, default step is 0.05.
    #[test]
    fn layout_actions_dispatch_through_execute_action() {
        let display = wayland_server::Display::<State>::new().unwrap();
        let mut state = crate::new_state("test", &display.handle(), true);
        let output = state.wm.add_output(
            "test",
            wm::Rect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
        );
        let master = state.wm.add_window(output, "kitty", "one").unwrap();
        let _stack = state.wm.add_window(output, "kitty", "two").unwrap();
        let before = state.wm.window(master).unwrap().target_rect.width;
        let result = execute_action(&mut state, "increase_master_ratio", None, &None, &None);
        assert!(matches!(result, FilterResult::Intercept(())));
        assert!(state.wm.window(master).unwrap().target_rect.width > before);
        // Percent arg: +20 -> +0.20 share.
        let mid = state.wm.window(master).unwrap().target_rect.width;
        let _ = execute_action(&mut state, "increase_master_ratio", Some(20), &None, &None);
        assert!(state.wm.window(master).unwrap().target_rect.width > mid);
        let _ = execute_action(
            &mut state,
            "cycle_master_orientation_next",
            None,
            &None,
            &None,
        );
        assert_eq!(
            state
                .wm
                .outputs()
                .find(|o| o.id == output)
                .unwrap()
                .master_orientation,
            wm::MasterOrientation::Right
        );
        // Dwindle ops: no tree under master layout is a clean no-op intercept.
        for action in [
            "dwindle_toggle_split",
            "dwindle_swap_split",
            "dwindle_split_increase",
            "dwindle_split_decrease",
        ] {
            let result = execute_action(&mut state, action, None, &None, &None);
            assert!(matches!(result, FilterResult::Intercept(())), "{action}");
        }
    }

    // e32s05t3: dwindle_preselect arg encoding (0=vertical, 1=horizontal,
    // omitted = vertical).
    #[test]
    fn preselect_dispatch_maps_arg_to_axis() {
        let display = wayland_server::Display::<State>::new().unwrap();
        let mut state = crate::new_state("test", &display.handle(), true);
        let output = state.wm.add_output(
            "test",
            wm::Rect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
        );
        let _w = state.wm.add_window(output, "kitty", "one").unwrap();
        let stored = |state: &State| {
            state
                .wm
                .workspaces()
                .find(|w| !w.windows.is_empty())
                .and_then(|w| w.preselect)
        };
        let _ = execute_action(&mut state, "dwindle_preselect", Some(1), &None, &None);
        assert_eq!(stored(&state), Some(crate::dwindle::PreselectDir::Bottom));
        let _ = execute_action(&mut state, "dwindle_preselect", None, &None, &None);
        assert_eq!(stored(&state), Some(crate::dwindle::PreselectDir::Right));
    }

    // e32s06t3: add_master/remove_master dispatch through execute_action.
    #[test]
    fn multi_master_dispatch_through_execute_action() {
        let display = wayland_server::Display::<State>::new().unwrap();
        let mut state = crate::new_state("test", &display.handle(), true);
        let output = state.wm.add_output(
            "test",
            wm::Rect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
        );
        let w1 = state.wm.add_window(output, "kitty", "one").unwrap();
        let w2 = state.wm.add_window(output, "kitty", "two").unwrap();
        let _w3 = state.wm.add_window(output, "kitty", "three").unwrap();
        assert!(state.wm.focus_window(w2));
        for action in ["add_master", "remove_master"] {
            let result = execute_action(&mut state, action, None, &None, &None);
            assert!(matches!(result, FilterResult::Intercept(())), "{action}");
        }
        // add+remove round-trip: back to one full-height master.
        // (Fixture defaults: outer/inner 10 + border 2 -> inner height 1056.)
        assert_eq!(state.wm.window(w1).unwrap().target_rect.height, 1056);
    }

    // e32s07t3: focus_left/right/up/down dispatch through execute_action.
    #[test]
    fn directional_focus_dispatch_through_execute_action() {
        let display = wayland_server::Display::<State>::new().unwrap();
        let mut state = crate::new_state("test", &display.handle(), true);
        let output = state.wm.add_output(
            "test",
            wm::Rect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
        );
        let master = state.wm.add_window(output, "kitty", "one").unwrap();
        let stack = state.wm.add_window(output, "kitty", "two").unwrap();
        assert!(state.wm.focus_window(master));
        for (action, expected) in [("focus_right", stack), ("focus_left", master)] {
            let result = execute_action(&mut state, action, None, &None, &None);
            assert!(matches!(result, FilterResult::Intercept(())), "{action}");
            assert_eq!(state.wm.focused_id(), Some(expected), "{action}");
        }
    }

    use smithay::backend::allocator::Format;

    // e09s02t4 — a configured origin beats auto placement, and the first
    // output still sits exactly at (0,0) like it always did.
    #[test]
    fn output_connect_position_uses_config_then_auto_placement() {
        let mut manager = wm::WindowManager::new();
        let mut decoration = wm::DecorationConfig::standard();
        assert_eq!(
            resolve_output_position(&decoration, &manager, "eDP-1"),
            (0, 0)
        );

        manager.add_output(
            "eDP-1",
            wm::Rect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            },
        );
        assert_eq!(
            resolve_output_position(&decoration, &manager, "HDMI-A-1"),
            (1920, 0)
        );

        assert!(decoration.set_output_position("HDMI-A-1", 800, 120));
        assert_eq!(
            resolve_output_position(&decoration, &manager, "HDMI-A-1"),
            (800, 120)
        );
        assert_eq!(
            resolve_output_position(&decoration, &manager, "DP-1"),
            (1920, 0),
            "an unrelated new output still auto-places beside connected ones"
        );
    }

    #[test]
    fn split_cursor_icon_matches_drag_axis() {
        assert!(matches!(
            split_cursor_icon(wm::SplitAxis::Vertical),
            CursorIcon::EwResize
        ));
        assert!(matches!(
            split_cursor_icon(wm::SplitAxis::Horizontal),
            CursorIcon::NsResize
        ));
    }

    // BUG-2026-11-24-SUPER-DRAG-LEAK: the compositor must swallow the button
    // that starts a move/resize drag. Otherwise the app sees its own click and
    // starts selecting files while eswm moves the window — two drivers, one
    // pointer, and nobody agreed who was steering.
    #[test]
    fn super_drag_consumes_only_its_own_button() {
        let drag = DragState {
            window: 1,
            mode: DragMode::Move,
            start: Point::from((0.0, 0.0)),
            orig_rect: wm::Rect {
                x: 0,
                y: 0,
                width: 100,
                height: 100,
            },
            button: BTN_LEFT,
            edge: wm::ResizeEdge::SouthEast,
            split: None,
            armed: false,
            cancelled: false,
        };
        assert!(drag_consumes_button(Some(drag), BTN_LEFT));
        assert!(
            !drag_consumes_button(Some(drag), BTN_RIGHT),
            "other buttons still belong to the app"
        );
        assert!(!drag_consumes_button(None, BTN_LEFT));
    }

    // e10s01t3: the grabbed edge travels with the drag. Resize must use it
    // instead of the old bottom-right-only growth; move must ignore it.
    #[test]
    fn drag_rect_resize_follows_the_carried_edge() {
        let orig = wm::Rect {
            x: 100,
            y: 200,
            width: 300,
            height: 200,
        };
        let bounds = (200, 150);
        let limit = (u32::MAX, u32::MAX);
        let drag = |mode, edge| DragState {
            window: 1,
            mode,
            start: Point::from((100.0, 200.0)),
            orig_rect: orig,
            button: BTN_LEFT,
            edge,
            split: None,
            armed: false,
            cancelled: false,
        };
        let at = Point::from((60.0, 170.0));

        assert_eq!(
            drag_rect(
                drag(DragMode::Resize, wm::ResizeEdge::NorthWest),
                at,
                bounds,
                limit
            ),
            wm::Rect {
                x: 60,
                y: 170,
                width: 340,
                height: 230
            }
        );
        assert_eq!(
            drag_rect(
                drag(DragMode::Move, wm::ResizeEdge::SouthEast),
                at,
                bounds,
                limit
            ),
            wm::Rect {
                x: 60,
                y: 170,
                width: 300,
                height: 200
            }
        );
    }

    // e10s01t6: a click must not jerk the window on a one-pixel twitch. The
    // drag only engages after 3px of travel; Escape cancels and restores.
    #[test]
    fn drag_threshold_gates_geometry_and_escape_cancels() {
        let orig = wm::Rect {
            x: 100,
            y: 100,
            width: 300,
            height: 200,
        };
        let start = Point::from((100.0, 100.0));
        let mk = |armed: bool, cancelled: bool| DragState {
            window: 1,
            mode: DragMode::Move,
            start,
            orig_rect: orig,
            button: BTN_LEFT,
            edge: wm::ResizeEdge::SouthEast,
            split: None,
            armed,
            cancelled,
        };
        let limits = (u32::MAX, u32::MAX);

        // Two pixels: still a click, geometry untouched.
        let two_px = Point::from((102.0, 100.0));
        assert_eq!(
            drag_rect_if_armed(mk(false, false), two_px, limits, limits, DRAG_THRESHOLD),
            None
        );
        // Three pixels: engage, applying the full delta.
        let three_px = Point::from((103.0, 100.0));
        assert_eq!(
            drag_rect_if_armed(mk(false, false), three_px, limits, limits, DRAG_THRESHOLD),
            Some(wm::Rect {
                x: 103,
                y: 100,
                width: 300,
                height: 200
            })
        );
        // Once armed, even a 1px move tracks the pointer.
        assert_eq!(
            drag_rect_if_armed(mk(true, false), two_px, limits, limits, DRAG_THRESHOLD),
            Some(wm::Rect {
                x: 102,
                y: 100,
                width: 300,
                height: 200
            })
        );
        // Escape: no geometry change however far the pointer travels.
        assert_eq!(
            drag_rect_if_armed(
                mk(true, true),
                Point::from((400.0, 400.0)),
                limits,
                limits,
                DRAG_THRESHOLD
            ),
            None
        );
    }

    #[test]
    fn only_escape_cancels_a_drag() {
        let esc = xkbcommon::xkb::keysyms::KEY_Escape;
        assert!(is_drag_cancel_key(esc));
        assert!(!is_drag_cancel_key(xkbcommon::xkb::keysyms::KEY_a));
    }

    // e10s01t5: eight handles need only four Xcursor icons. Mapping them from
    // one place keeps the hover cursor and the dragged cursor identical.
    #[test]
    fn resize_edge_cursor_icons_cover_all_handles() {
        use wm::ResizeEdge::*;
        let name = |e| resize_cursor_icon(e).name();
        assert_eq!(name(North), "ns-resize");
        assert_eq!(name(South), "ns-resize");
        assert_eq!(name(East), "ew-resize");
        assert_eq!(name(West), "ew-resize");
        assert_eq!(name(NorthEast), "nesw-resize");
        assert_eq!(name(SouthWest), "nesw-resize");
        assert_eq!(name(NorthWest), "nwse-resize");
        assert_eq!(name(SouthEast), "nwse-resize");
    }

    #[test]
    fn idle_frame_skips_render_timer() {
        assert!(render_timer_delay(false, Duration::from_millis(16)).is_none());
    }

    #[test]
    fn active_frame_schedules_render_timer() {
        // A paint must start right after vblank: a 0.6-frame head start for
        // clients pushed our ~15ms software repaint past the next vblank, so
        // every other frame was dropped (measured 26fps on a 60Hz panel).
        let delay = render_timer_delay(true, Duration::from_millis(16));
        assert_eq!(delay, Some(Duration::ZERO));
    }

    #[test]
    fn texture_cleanup_runs_immediately_then_at_interval() {
        let now = Instant::now();
        assert!(texture_cleanup_due(None, now), "startup cleanup must not wait");
        assert!(texture_cleanup_due(
            Some(now - GPU_TEXTURE_CLEANUP_INTERVAL),
            now
        ));
        assert!(!texture_cleanup_due(
            Some(now - GPU_TEXTURE_CLEANUP_INTERVAL + Duration::from_millis(1)),
            now
        ));
    }

    // BUG-2026-11-17T00:30:00 — at most one frame in flight per output.
    // Measured 147 renders/s on a 60 Hz panel before this gate existed.
    #[test]
    fn window_surface_alpha_dims_only_inactive() {
        // (presence, focused, active_opacity, inactive_opacity)
        assert!(
            (window_surface_alpha(1.0, true, 0.85, 0.7, 1.0) - 0.85).abs() < 1e-6,
            "focused windows take the active opacity"
        );
        assert!((window_surface_alpha(1.0, false, 0.85, 0.7, 1.0) - 0.7).abs() < 1e-6);
        assert!(
            (window_surface_alpha(0.5, false, 0.85, 0.7, 1.0) - 0.35).abs() < 1e-6,
            "presence fade multiplies the dim, never replaces it"
        );
        assert_eq!(
            window_surface_alpha(1.0, false, 1.0, 1.0, 1.0),
            1.0,
            "default opacities are identity"
        );
        assert_eq!(
            window_surface_alpha(2.0, false, 0.85, 0.7, 1.0),
            0.7,
            "presence alpha clamps"
        );
        assert_eq!(
            window_surface_alpha(f32::NAN, false, 0.85, 0.7, 1.0),
            0.7,
            "non-finite presence counts as opaque, then dims"
        );
        assert_eq!(
            window_surface_alpha(1.0, false, 0.85, 1.5, 1.0),
            1.0,
            "opacity clamps at 1"
        );
        assert_eq!(
            window_surface_alpha(1.0, true, 1.5, 0.7, 1.0),
            1.0,
            "active opacity clamps at 1"
        );
        assert_eq!(
            window_surface_alpha(1.0, false, 0.85, -0.5, 1.0),
            0.0,
            "opacity clamps at 0"
        );
    }

    // e19s03t3: the client alpha modifier composes multiplicatively
    // with presence and focus opacity — it never replaces them.
    #[test]
    fn surface_alpha_composes_modifier_with_opacity() {
        // Acceptance: inactive 0.7 × modifier 0.5 = 0.35.
        assert!((window_surface_alpha(1.0, false, 0.85, 0.7, 0.5) - 0.35).abs() < 1e-6);
        assert!((window_surface_alpha(1.0, true, 0.85, 0.7, 0.5) - 0.425).abs() < 1e-6);
        assert!((window_surface_alpha(0.5, false, 0.85, 0.7, 0.5) - 0.175).abs() < 1e-6);
        // Absent modifier (1.0) is exactly the pre-e19s03 behavior.
        assert_eq!(window_surface_alpha(1.0, false, 0.85, 0.7, 1.0), 0.7);
        assert_eq!(window_surface_alpha(0.5, false, 0.85, 0.7, 1.0), 0.35);
        // The modifier clamps like every other factor in the chain.
        assert_eq!(
            window_surface_alpha(1.0, false, 0.85, 0.7, 1.5),
            0.7,
            "modifier clamps at 1"
        );
        assert_eq!(
            window_surface_alpha(1.0, false, 0.85, 0.7, -0.5),
            0.0,
            "modifier clamps at 0"
        );
        assert_eq!(
            window_surface_alpha(1.0, false, 0.85, 0.7, f32::NAN),
            0.7,
            "non-finite modifier counts as opaque"
        );
        assert_eq!(
            window_surface_alpha(1.0, false, 0.85, 0.7, 0.0),
            0.0,
            "zero modifier hides the surface"
        );
    }

    // e21s03 — axis scaling helpers: bad factors degrade to 1.0, never NaN.
    #[test]
    fn scaled_axis_amount_by_factor() {
        assert_eq!(scaled_axis_amount(10.0, 2.0), 20.0);
        assert_eq!(scaled_axis_amount(-3.0, 0.5), -1.5);
        assert_eq!(scaled_axis_amount(10.0, 0.0), 0.0);
        assert_eq!(scaled_axis_amount(10.0, 1.0), 10.0);
        assert_eq!(
            scaled_axis_amount(10.0, -1.0),
            10.0,
            "negative factor falls back to 1"
        );
        assert_eq!(
            scaled_axis_amount(10.0, f64::NAN),
            10.0,
            "NaN factor falls back to 1"
        );
        assert_eq!(
            scaled_axis_amount(10.0, f64::INFINITY),
            10.0,
            "infinite factor falls back to 1"
        );
    }

    #[test]
    fn flipped_motion_delta_by_axis() {
        assert_eq!(flipped_motion_delta((3.0, -4.0), false, false), (3.0, -4.0));
        assert_eq!(flipped_motion_delta((3.0, -4.0), true, false), (-3.0, -4.0));
        assert_eq!(flipped_motion_delta((3.0, -4.0), false, true), (3.0, 4.0));
        assert_eq!(flipped_motion_delta((3.0, -4.0), true, true), (-3.0, 4.0));
    }

    // e29s01t3: direction by accumulated totals (dominant axis),
    // sub-threshold brushes and cancelled swipes resolve to nothing.
    #[test]
    fn resolve_swipe_picks_dominant_axis() {
        let t = 100.0;
        assert_eq!(
            resolve_swipe_kind(0.0, -150.0, false, t),
            Some(GestureKind::SwipeUp)
        );
        assert_eq!(
            resolve_swipe_kind(0.0, 150.0, false, t),
            Some(GestureKind::SwipeDown)
        );
        assert_eq!(
            resolve_swipe_kind(-150.0, 0.0, false, t),
            Some(GestureKind::SwipeLeft)
        );
        assert_eq!(
            resolve_swipe_kind(150.0, 0.0, false, t),
            Some(GestureKind::SwipeRight)
        );
        // A swipe up that set off a little sideways is still up:
        // totals beat first movement (Tacit's swipeVerb lesson).
        assert_eq!(
            resolve_swipe_kind(80.0, -200.0, false, t),
            Some(GestureKind::SwipeUp)
        );
        assert_eq!(
            resolve_swipe_kind(-200.0, 80.0, false, t),
            Some(GestureKind::SwipeLeft)
        );
        // Short brush: dominant axis under threshold.
        assert_eq!(resolve_swipe_kind(30.0, -40.0, false, t), None);
        // Exactly at threshold resolves.
        assert_eq!(
            resolve_swipe_kind(0.0, -100.0, false, t),
            Some(GestureKind::SwipeUp)
        );
        // Cancelled never resolves, however far it travelled.
        assert_eq!(resolve_swipe_kind(0.0, -500.0, true, t), None);
        // NaN totals never resolve (no parkour from bad deltas).
        assert_eq!(resolve_swipe_kind(f64::NAN, -500.0, false, t), None);
        // Bad threshold falls back to the default instead of panicking.
        assert_eq!(
            resolve_swipe_kind(0.0, -150.0, false, f64::NAN),
            Some(GestureKind::SwipeUp)
        );
    }

    #[test]
    fn resolve_pinch_uses_scale_bands() {
        assert_eq!(resolve_pinch_kind(0.85, false), Some(GestureKind::PinchIn));
        assert_eq!(resolve_pinch_kind(0.5, false), Some(GestureKind::PinchIn));
        assert_eq!(resolve_pinch_kind(1.18, false), Some(GestureKind::PinchOut));
        assert_eq!(resolve_pinch_kind(2.0, false), Some(GestureKind::PinchOut));
        assert_eq!(resolve_pinch_kind(1.0, false), None);
        assert_eq!(resolve_pinch_kind(0.5, true), None);
        assert_eq!(resolve_pinch_kind(f64::NAN, false), None);
    }

    #[test]
    fn gesture_tracker_accumulates_and_finishes() {
        // Swipe: deltas accumulate across updates; finish reports
        // (fingers, kind) and cancelled sequences resolve to None.
        let mut tracker = GestureTracker::swipe(4);
        tracker.add_swipe(-60.0, 10.0);
        tracker.add_swipe(-80.0, 5.0);
        assert_eq!(
            tracker.finish(false, 100.0),
            Some((4, GestureKind::SwipeLeft))
        );
        assert_eq!(tracker.finish(true, 100.0), None);

        // Pinch: latest absolute scale wins.
        let mut tracker = GestureTracker::pinch(3);
        tracker.set_pinch_scale(1.4);
        tracker.set_pinch_scale(0.7);
        assert_eq!(
            tracker.finish(false, 100.0),
            Some((3, GestureKind::PinchIn))
        );
    }

    // BUG-2026-12-08-DMABUF-RETRY-STORM: capture/refresh throttles.
    // BUG-2026-12-08-GAME-FREEZE follow-up: a buffer that probed good
    // once must not be re-imported every frame — at gameplay commit
    // rates the probe+import churn is itself a stall source.
    #[test]
    fn dmabuf_probe_cached_after_first_import() {
        assert_eq!(
            dmabuf_probe_decision(false, false, false),
            DmabufProbe::Probe
        );
        assert_eq!(
            dmabuf_probe_decision(true, false, false),
            DmabufProbe::SkipGood,
            "known-good signature: no re-import"
        );
        assert_eq!(
            dmabuf_probe_decision(false, true, false),
            DmabufProbe::SkipBad,
            "known-bad signature: skip surface"
        );
        assert_eq!(
            dmabuf_probe_decision(true, true, false),
            DmabufProbe::SkipBad,
            "bad wins if a signature somehow lands in both lists"
        );
        assert_eq!(
            dmabuf_probe_decision(false, false, true),
            DmabufProbe::SkipBad,
            "surface in probe backoff: skip without importing"
        );
    }

    // BUG-2026-12-10-HELIUM-DMABUF-IMPORT: backoff engages only
    // after repeated consecutive failures, for a bounded cooldown.
    #[test]
    fn dmabuf_probe_backoff_after_consecutive_failures() {
        let t0 = Instant::now();
        assert_eq!(probe_backoff_until(0, t0), None);
        assert_eq!(probe_backoff_until(2, t0), None, "two failures still probe");
        assert_eq!(
            probe_backoff_until(3, t0),
            Some(t0 + Duration::from_secs(5)),
            "third consecutive failure backs the surface off"
        );
        assert_eq!(
            probe_backoff_until(9, t0),
            Some(t0 + Duration::from_secs(5)),
            "further failures keep the same bounded cooldown"
        );
    }

    #[test]
    fn dmabuf_probe_cache_evicts_oldest_not_everything() {
        // Wholesale clears re-arm probe storms (the Helium bug):
        // eviction drops only the oldest entries past the cap.
        let mut cache: std::collections::VecDeque<u32> = std::collections::VecDeque::new();
        for i in 0..5 {
            push_bounded(&mut cache, i, 3);
        }
        assert_eq!(
            cache.iter().copied().collect::<Vec<_>>(),
            vec![2, 3, 4],
            "cap keeps the newest entries, drops the oldest"
        );
    }

    // BUG-2026-12-08-GAME-FREEZE: fullscreen windows must never get a
    // close-snapshot capture — that capture path is what deadlocked
    // the compositor on the game's first fullscreen frames.
    #[test]
    fn close_capture_skips_fullscreen() {
        assert!(
            close_capture_wanted(false, true),
            "due capture for a normal window"
        );
        assert!(
            !close_capture_wanted(true, true),
            "fullscreen capture is never wanted, however due"
        );
        assert!(!close_capture_wanted(false, false));
        assert!(!close_capture_wanted(true, false));
    }

    #[test]
    fn snapshot_budget_counts_replacements_and_rejects_oversize() {
        let full = 128 * 1024 * 1024;
        assert_eq!(snapshot_total(full - 4, 0, (1, 1).into()), Some(full));
        assert_eq!(snapshot_total(full, 0, (1, 1).into()), None);
        assert_eq!(snapshot_total(full, 8, (1, 1).into()), Some(full - 4));
        assert_eq!(snapshot_total(0, 0, (i32::MAX, i32::MAX).into()), None);
        assert_eq!(snapshot_total(0, 0, (0, 1).into()), None);
    }

    #[test]
    fn window_capture_throttle_decision() {
        let now = Instant::now();
        let recent = now - Duration::from_millis(50);
        let old = now - Duration::from_millis(150);
        assert!(
            window_capture_due(None, now, false, false),
            "first capture always"
        );
        assert!(
            window_capture_due(Some(recent), now, true, false),
            "resize always"
        );
        assert!(
            !window_capture_due(Some(recent), now, false, false),
            "no new commit"
        );
        assert!(
            !window_capture_due(Some(recent), now, false, true),
            "50ms-old capture is fresh enough"
        );
        assert!(
            window_capture_due(Some(old), now, false, true),
            "150ms-old capture refreshes on new commit"
        );
    }

    #[test]
    fn backdrop_refresh_throttle_decision() {
        let now = Instant::now();
        // Animation must not suppress a due refresh: moving content changes
        // the sampled backdrop and stale frost produces visible glitches.
        assert!(backdrop_refresh_allowed(true, false));
        assert!(backdrop_refresh_allowed(true, true));
        assert!(!backdrop_refresh_allowed(false, false));
        assert!(backdrop_refresh_due(None, now), "first refresh always");
        assert!(
            !backdrop_refresh_due(Some(now - Duration::from_millis(50)), now),
            "50ms is too soon to re-render the snapshot"
        );
        assert!(
            backdrop_refresh_due(Some(now - Duration::from_millis(150)), now),
            "150ms is due"
        );
    }

    // e23s01: locked-pointer warp target priority hint > center > current.
    #[test]
    fn lock_warp_point_prefers_hint_then_center() {
        let current = Point::<f64, Logical>::from((1.0, 2.0));
        let center = Point::<f64, Logical>::from((50.0, 60.0));
        let hint = Point::<f64, Logical>::from((10.0, 20.0));
        assert_eq!(lock_warp_point(Some(hint), Some(center), current), hint);
        assert_eq!(lock_warp_point(None, Some(center), current), center);
        assert_eq!(lock_warp_point(None, None, current), current);
    }

    // e36s01t2: hover focus only for a real transition to another toplevel.
    #[test]
    fn hover_focus_id_requires_motion_into_another_window() {
        let on = FollowFocusCursor {
            enabled: true,
            blocked: false,
        };
        assert_eq!(hover_focus_id(on, false, Some(2), Some(1)), Some(2));
        assert_eq!(
            hover_focus_id(on, false, Some(1), Some(1)),
            None,
            "already focused"
        );
        assert_eq!(hover_focus_id(on, false, None, Some(1)), None);
        assert_eq!(
            hover_focus_id(on, true, Some(2), Some(1)),
            None,
            "interactive layer owns the keyboard"
        );
        assert_eq!(
            hover_focus_id(FollowFocusCursor { enabled: false, ..on }, false, Some(2), Some(1)),
            None,
            "opt-out"
        );
        assert_eq!(
            hover_focus_id(FollowFocusCursor { blocked: true, ..on }, false, Some(2), Some(1)),
            None,
            "locked/drag/popup/pointer-capture guard"
        );
    }

    // e36s01t2: cursor jumps to center only when focus moved elsewhere.
    #[test]
    fn focus_warp_point_only_when_pointer_outside_focused_window() {
        let on = FollowFocusCursor {
            enabled: true,
            blocked: false,
        };
        let rect = wm::Rect {
            x: 100,
            y: 100,
            width: 400,
            height: 300,
        };
        let bounds = wm::Rect {
            x: 0,
            y: 0,
            width: 1280,
            height: 800,
        };
        assert_eq!(focus_warp_point(on, (150.0, 150.0), rect, bounds), None);
        assert_eq!(
            focus_warp_point(on, (10.0, 10.0), rect, bounds),
            Some(Point::from((300.0, 250.0)))
        );
        assert_eq!(
            focus_warp_point(
                FollowFocusCursor { enabled: false, ..on },
                (10.0, 10.0),
                rect,
                bounds
            ),
            None
        );
        assert_eq!(
            focus_warp_point(
                FollowFocusCursor { blocked: true, ..on },
                (10.0, 10.0),
                rect,
                bounds
            ),
            None
        );
        assert_eq!(
            focus_warp_point(
                on,
                (10.0, 10.0),
                wm::Rect {
                    x: 100,
                    y: 100,
                    width: 0,
                    height: 300,
                },
                bounds
            ),
            None,
            "unmapped window has no target"
        );
    }

    #[test]
    fn clamp_point_to_region_clamps_each_axis() {
        let region =
            Rectangle::<f64, Logical>::new(Point::from((100.0, 100.0)), Size::from((200.0, 150.0)));
        assert_eq!(
            clamp_point_to_region(Point::from((150.0, 120.0)), region),
            Point::from((150.0, 120.0)),
            "inside stays"
        );
        assert_eq!(
            clamp_point_to_region(Point::from((-5.0, 999.0)), region),
            Point::from((100.0, 250.0)),
            "outside clamps per axis"
        );
        let degenerate =
            Rectangle::<f64, Logical>::new(Point::from((100.0, 100.0)), Size::from((0.0, 0.0)));
        assert_eq!(
            clamp_point_to_region(Point::from((500.0, 500.0)), degenerate),
            Point::from((100.0, 100.0)),
            "zero-size region pins to its origin"
        );
    }

    // e22 layer glass clips to the exclusive-zone band (rune-bar's
    // surface is full-height; only its 36px strip may frost).
    #[test]
    fn layer_glass_rect_clips_to_exclusive_band() {
        use smithay::wayland::shell::wlr_layer::Anchor;
        let geom = wm::Rect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1200,
        };
        // Top-anchored bar, zone 36: only the strip frosts.
        assert_eq!(
            layer_glass_rect(geom, Anchor::TOP | Anchor::LEFT | Anchor::RIGHT, 36),
            wm::Rect {
                x: 0,
                y: 0,
                width: 1920,
                height: 36
            }
        );
        // Bottom band anchors at the bottom edge.
        assert_eq!(
            layer_glass_rect(geom, Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT, 48),
            wm::Rect {
                x: 0,
                y: 1152,
                width: 1920,
                height: 48
            }
        );
        // Left dock.
        assert_eq!(
            layer_glass_rect(geom, Anchor::LEFT | Anchor::TOP | Anchor::BOTTOM, 300),
            wm::Rect {
                x: 0,
                y: 0,
                width: 300,
                height: 1200
            }
        );
        // Zone larger than the surface clamps to the surface.
        assert_eq!(layer_glass_rect(geom, Anchor::TOP, 5000), geom);
        // No zone / corner anchor: exclusive zone is meaningless, full rect.
        assert_eq!(
            layer_glass_rect(geom, Anchor::TOP | Anchor::LEFT | Anchor::RIGHT, 0),
            geom
        );
        assert_eq!(
            layer_glass_rect(geom, Anchor::TOP | Anchor::LEFT, 36),
            geom,
            "corner-anchored surfaces ignore the zone"
        );
    }

    // BUG-2026-12-08-LAYER-GLASS-FULLSCREEN: a fullscreen transparent
    // host panel (all-edge anchors, no exclusive zone) must never get
    // layer glass — the quad would cover the whole output.
    #[test]
    fn layer_glass_is_fullscreen_detects_host_panels() {
        use smithay::wayland::shell::wlr_layer::Anchor;
        let output = wm::Rect {
            x: 0,
            y: 0,
            width: 1920,
            height: 1200,
        };
        let all = Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT;
        // Ambxst unified panel: all anchors, zone 0, rect == output.
        assert!(layer_glass_is_fullscreen(all, 0, output, output));
        // Any surface whose glass rect covers the output, whatever the
        // anchors say, is a takeover waiting to happen.
        assert!(layer_glass_is_fullscreen(Anchor::TOP, 0, output, output));
        // Offset output (second monitor): cover is relative to it.
        let out2 = wm::Rect {
            x: 1920,
            y: 0,
            width: 1920,
            height: 1200,
        };
        assert!(layer_glass_is_fullscreen(all, 0, out2, out2));
        // Top bar strip with a reserved zone: the rune-bar shape.
        assert!(!layer_glass_is_fullscreen(
            Anchor::TOP | Anchor::LEFT | Anchor::RIGHT,
            36,
            wm::Rect {
                x: 0,
                y: 0,
                width: 1920,
                height: 36
            },
            output
        ));
        // Bottom strip with no zone is still just a strip.
        assert!(!layer_glass_is_fullscreen(
            Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
            0,
            wm::Rect {
                x: 0,
                y: 1152,
                width: 1920,
                height: 48
            },
            output
        ));
        // All anchors but a real zone band: rect no longer covers output.
        assert!(!layer_glass_is_fullscreen(
            all,
            48,
            wm::Rect {
                x: 0,
                y: 1152,
                width: 1920,
                height: 48
            },
            output
        ));
    }

    // BUG-2026-12-09-LAYER-GLASS-STACKING: smithay draws the element
    // slice in reverse (insert(0) per element), so decorations must
    // be pushed AFTER every same-band tree to land underneath them.
    #[test]
    fn layer_decorations_append_after_trees_glass_before_shadow() {
        let mut band = vec!["bg-tree", "bar-tree"];
        append_layer_decorations(&mut band, vec!["bg-glass"], vec!["bg-shadow"]);
        assert_eq!(band, ["bg-tree", "bar-tree", "bg-glass", "bg-shadow"]);
        // Simulated smithay draw order (reverse of push order).
        let mut drawn = band.clone();
        drawn.reverse();
        let glass_at = drawn.iter().position(|e| *e == "bg-glass").unwrap();
        let bar_at = drawn.iter().position(|e| *e == "bar-tree").unwrap();
        let shadow_at = drawn.iter().position(|e| *e == "bg-shadow").unwrap();
        assert!(
            shadow_at < glass_at && glass_at < bar_at,
            "draw order must be shadow, glass, then trees: {drawn:?}"
        );
    }

    // BUG-2026-12-07-GLASS-XRAY-LOOK: per-window backdrops include
    // only windows *below* in stack order that actually overlap.
    #[test]
    fn overlapping_below_windows_only_below_and_overlapping() {
        let stack = vec![
            (
                1,
                wm::Rect {
                    x: 0,
                    y: 100,
                    width: 400,
                    height: 300,
                },
            ),
            (
                2,
                wm::Rect {
                    x: 200,
                    y: 250,
                    width: 400,
                    height: 300,
                },
            ),
            (
                3,
                wm::Rect {
                    x: 900,
                    y: 600,
                    width: 200,
                    height: 200,
                },
            ),
        ];
        assert_eq!(overlapping_below_windows(&stack, 1, 20), vec![2]);
        assert_eq!(
            overlapping_below_windows(&stack, 2, 20),
            Vec::<wm::WindowId>::new(),
            "windows above in the stack are never backdrop sources"
        );
        assert_eq!(
            overlapping_below_windows(&stack, 3, 20),
            Vec::<wm::WindowId>::new()
        );
        assert_eq!(
            overlapping_below_windows(&stack, 99, 20),
            Vec::<wm::WindowId>::new(),
            "unknown window has no below-stack"
        );
    }

    #[test]
    fn overlapping_below_windows_counts_titlebar_zone() {
        // Window 2's body starts 10px below window 1's bottom edge;
        // only window 1's titlebar zone (20px above its rect) bridges
        // the gap — through the titlebar you still see window 2.
        let stack = vec![
            (
                1,
                wm::Rect {
                    x: 0,
                    y: 100,
                    width: 400,
                    height: 100,
                },
            ),
            (
                2,
                wm::Rect {
                    x: 0,
                    y: 210,
                    width: 400,
                    height: 100,
                },
            ),
        ];
        assert_eq!(
            overlapping_below_windows(&stack, 1, 0),
            Vec::<wm::WindowId>::new()
        );
        assert_eq!(overlapping_below_windows(&stack, 1, 20), vec![2]);
    }

    // e22s04 — the backdrop element fades by exactly the self-sample
    // share, so premultiplied compositing yields the intended mix.
    #[test]
    fn self_sample_alpha_complements_backdrop() {
        assert_eq!(backdrop_alpha_for_self_sample(0.0), 1.0);
        assert!((backdrop_alpha_for_self_sample(0.7) - 0.3).abs() < 1e-6);
        assert_eq!(backdrop_alpha_for_self_sample(1.0), 0.0);
        assert_eq!(
            backdrop_alpha_for_self_sample(1.5),
            0.0,
            "clamps at full self"
        );
        assert_eq!(
            backdrop_alpha_for_self_sample(-0.5),
            1.0,
            "clamps at no self"
        );
        assert_eq!(
            backdrop_alpha_for_self_sample(f32::NAN),
            1.0,
            "NaN means no self-sample"
        );
    }

    #[test]
    fn titlebar_color_is_forced_opaque_before_presence_fade() {
        // e20s01 operator correction: the default titlebar is flat and
        // completely opaque — a configured translucent titlebar colour
        // must not make the bar see-through in steady state. Presence
        // animation alpha still folds in on top of the forced 255.
        assert_eq!(
            opaque_titlebar_color([56, 58, 62, 150], 1.0),
            [56, 58, 62, 255]
        );
        assert_eq!(
            opaque_titlebar_color([56, 58, 62, 255], 1.0),
            [56, 58, 62, 255]
        );
        assert_eq!(
            opaque_titlebar_color([30, 30, 30, 0], 1.0),
            [30, 30, 30, 255]
        );
        assert_eq!(
            opaque_titlebar_color([56, 58, 62, 150], 0.5),
            [56, 58, 62, 128],
            "presence fade halves the forced alpha, not the configured one"
        );
    }

    #[test]
    fn cursor_shape_maps_to_theme_names() {
        use smithay::input::pointer::CursorIcon;
        // Every CursorIcon variant smithay can hand us must resolve to
        // its xcursor theme name (e19s01) — a missing mapping silently
        // degrades some client's cursor to the default arrow.
        for (icon, expected) in [
            (CursorIcon::Default, "default"),
            (CursorIcon::ContextMenu, "context-menu"),
            (CursorIcon::Help, "help"),
            (CursorIcon::Pointer, "pointer"),
            (CursorIcon::Progress, "progress"),
            (CursorIcon::Wait, "wait"),
            (CursorIcon::Cell, "cell"),
            (CursorIcon::Crosshair, "crosshair"),
            (CursorIcon::Text, "text"),
            (CursorIcon::VerticalText, "vertical-text"),
            (CursorIcon::Alias, "alias"),
            (CursorIcon::Copy, "copy"),
            (CursorIcon::Move, "move"),
            (CursorIcon::NoDrop, "no-drop"),
            (CursorIcon::NotAllowed, "not-allowed"),
            (CursorIcon::Grab, "grab"),
            (CursorIcon::Grabbing, "grabbing"),
            (CursorIcon::EResize, "e-resize"),
            (CursorIcon::NResize, "n-resize"),
            (CursorIcon::NeResize, "ne-resize"),
            (CursorIcon::NwResize, "nw-resize"),
            (CursorIcon::SResize, "s-resize"),
            (CursorIcon::SeResize, "se-resize"),
            (CursorIcon::SwResize, "sw-resize"),
            (CursorIcon::WResize, "w-resize"),
            (CursorIcon::EwResize, "ew-resize"),
            (CursorIcon::NsResize, "ns-resize"),
            (CursorIcon::NeswResize, "nesw-resize"),
            (CursorIcon::NwseResize, "nwse-resize"),
            (CursorIcon::ColResize, "col-resize"),
            (CursorIcon::RowResize, "row-resize"),
            (CursorIcon::AllScroll, "all-scroll"),
            (CursorIcon::ZoomIn, "zoom-in"),
            (CursorIcon::ZoomOut, "zoom-out"),
            (CursorIcon::DndAsk, "dnd-ask"),
            (CursorIcon::AllResize, "all-resize"),
        ] {
            assert_eq!(cursor_theme_name(icon), expected, "{icon:?}");
        }
    }

    #[test]
    fn should_render_truth_table() {
        assert!(!should_render(false, false), "idle, nothing in flight");
        assert!(should_render(true, false), "pending redraw, free to paint");
        assert!(
            !should_render(true, true),
            "pending redraw but a flip is in flight"
        );
        assert!(
            !should_render(false, true),
            "flip in flight, nothing pending"
        );
    }

    /// BUG-2026-11-17T00:30:00 — an empty frame means "nothing changed", not
    /// "paint failed". Treating it as failure kept redraw_needed set, so the
    /// loop re-rendered empty frames back to back (317 in 5s, one every
    /// 0.4ms) and each one armed another retry timer. That is the spin that
    /// froze the desktop until the pointer moved.
    #[test]
    fn empty_frame_is_satisfied_not_retried() {
        assert_eq!(frame_outcome(true, false), FrameOutcome::NothingToDo);
        assert_eq!(frame_outcome(false, true), FrameOutcome::Presented);
        assert_eq!(frame_outcome(false, false), FrameOutcome::Retry);
    }

    #[test]
    fn satisfied_outcomes_consume_the_redraw_request() {
        assert!(frame_outcome(true, false).satisfied(), "empty is done");
        assert!(frame_outcome(false, true).satisfied(), "presented is done");
        assert!(
            !frame_outcome(false, false).satisfied(),
            "real error retries"
        );
    }

    /// BUG-2026-12-03-WORKSPACE-SWITCH-FREEZE: an empty frame during a
    /// workspace switch ends the animation chain because no page flip means no
    /// vblank, and the vblank is what asks for the next step. While a bounded
    /// animation is live the empty step must keep the clock advancing; an idle
    /// empty frame must still stay quiet so the desktop does not spin.
    #[test]
    fn empty_frame_keeps_live_animation_woken() {
        assert!(empty_frame_keeps_animation(FrameOutcome::NothingToDo, true));
        assert!(!empty_frame_keeps_animation(
            FrameOutcome::NothingToDo,
            false
        ));
        assert!(!empty_frame_keeps_animation(FrameOutcome::Presented, true));
        assert!(!empty_frame_keeps_animation(FrameOutcome::Retry, true));
    }

    /// Frame callbacks must be paced by the panel, not by a hard 33ms: on a
    /// 60Hz output that halves every callback-driven animation to 30fps, which
    /// reads as skipped frames. 60001 mHz is a 16.6ms period.
    #[test]
    fn frame_callback_gap_follows_refresh_rate() {
        assert_eq!(callback_min_gap_ms(60_001), 16);
        assert_eq!(callback_min_gap_ms(143_981), 6);
        assert_eq!(
            callback_min_gap_ms(0),
            16,
            "unknown refresh falls back to 60Hz"
        );
    }

    /// A cursor-plane-only update can still be worth flipping even when the
    /// damage tracker reported nothing for the primary plane. `queue_frame`
    /// succeeding is the authority here; the caller's `is_empty` hint is not.
    #[test]
    fn cursor_only_update_still_presents() {
        assert_eq!(frame_outcome(true, true), FrameOutcome::Presented);
    }

    /// The lag the user feels lives in the outliers, not the mean: track the
    /// slowest frame and how often a frame misses the 16.7ms budget, plus where
    /// the time goes (render vs DRM submission).
    #[test]
    fn render_stats_track_outliers_and_breakdown() {
        let mut s = RenderStats::default();
        s.record_frame(8.0, 5.0, 1.0);
        s.record_frame(25.0, 15.0, 6.0);
        assert_eq!(s.frames, 2);
        assert_eq!(s.max_ms, 25.0);
        assert_eq!(s.slow, 1, "25ms misses a 60Hz vblank");
        assert_eq!(s.ms, 33.0);
        assert_eq!(s.prep_ms, 20.0);
        assert_eq!(s.queue_ms, 7.0);
    }

    /// A "whole screen hitch" is a gap *between* frames, not a slow frame: every
    /// individual render can be 1ms and the screen still freezes for 200ms while
    /// the loop is blocked or a flip is refused. Track the gap, keep the worst.
    #[test]
    fn render_stats_measure_frame_gaps() {
        let mut s = RenderStats::default();
        let t0 = Instant::now();
        assert_eq!(s.record_present(t0), None, "first frame has no gap");
        let gap = s.record_present(t0 + Duration::from_millis(16)).unwrap();
        assert!((gap - 16.0).abs() < 0.01);
        assert!((s.max_gap_ms - 16.0).abs() < 0.01);
        // A hitch shows up as a long gap; max keeps the worst one seen.
        s.record_present(t0 + Duration::from_millis(216));
        assert!((s.max_gap_ms - 200.0).abs() < 0.01);
        s.record_present(t0 + Duration::from_millis(232));
        assert!((s.max_gap_ms - 200.0).abs() < 0.01, "max never shrinks");
    }

    /// A hitch has two possible owners: the compositor held the frame, or the
    /// kernel/GPU held the flip. Comparing queue-to-vblank time against render
    /// time says which one owes the user an apology.
    #[test]
    fn render_stats_track_flip_latency() {
        let mut s = RenderStats::default();
        assert_eq!(s.flip_max_ms, 0.0);
        s.record_flip(16.0);
        s.record_flip(4.0);
        assert_eq!(s.flip_max_ms, 16.0);
        s.record_flip(320.0);
        assert_eq!(s.flip_max_ms, 320.0);
    }

    #[test]
    fn a_hitch_needs_something_that_waited() {
        assert!(!is_hitch(None), "no commit and no input: an idle screen");
        assert!(
            !is_hitch(Some(2.0)),
            "commit arrived right before the present"
        );
        assert!(is_hitch(Some(1500.0)), "a commit waited 1.5s");
    }

    /// The frame gap cannot tell an idle screen from a dropped frame. Latency
    /// from the client's commit to the present can: it is the wait the user
    /// experiences after pressing a key.
    #[test]
    fn render_stats_track_commit_to_present_latency() {
        let mut s = RenderStats::default();
        s.record_latency(12.0);
        s.record_latency(400.0);
        s.record_latency(8.0);
        assert_eq!(s.lat_max_ms, 400.0);
        let t0 = Instant::now();
        let ms = latency_ms(t0, t0 + Duration::from_millis(25));
        assert!((ms - 25.0).abs() < 0.01);
    }

    /// A frame callback is the client's permission to draw. Dropping one does
    /// not delay the client, it *blocks* it: the client has committed its frame
    /// and has nothing else to do, so it stops committing. With no commits
    /// there is no damage, so no flip happens, so no callback is ever delivered
    /// — a deadlock that freezes the whole screen (cursor plane included, since
    /// the pointer only moves when a flip commits) until unrelated input forces
    /// a present. Back-to-back presents must both deliver.
    #[test]
    fn every_present_delivers_pending_callbacks() {
        assert!(callback_due(0, 16), "same-millisecond present still owes");
        assert!(callback_due(5, 16), "early present still owes");
        assert!(callback_due(16, 16));
        assert!(callback_due(1_000, 16));
    }

    #[test]
    fn loop_stall_only_counts_blocked_work() {
        assert!(!loop_stall(false, 500.0), "idle blocking is not a hitch");
        assert!(!loop_stall(true, 16.0), "waiting for a vblank is normal");
        assert!(loop_stall(true, 120.0));
        assert!(
            (flip_latency_ms(Instant::now(), Instant::now() + Duration::from_millis(16)) - 16.0)
                .abs()
                < 0.01
        );
    }

    // BUG-2026-12-10-FLIP-STUCK-ON-SWITCH: a flip whose vblank never
    // arrives must be declared stuck past the threshold so the loop
    // can clear the in-flight gate instead of sleeping until input.
    #[test]
    fn stuck_flip_only_after_threshold() {
        let t0 = Instant::now();
        assert!(!stuck_flip(None, t0), "no flip queued, nothing stuck");
        assert!(!stuck_flip(Some(t0), t0), "just queued");
        assert!(
            !stuck_flip(Some(t0), t0 + Duration::from_millis(STUCK_FLIP_MS as u64)),
            "at the threshold the vblank still gets its chance"
        );
        assert!(
            stuck_flip(
                Some(t0),
                t0 + Duration::from_millis(STUCK_FLIP_MS as u64 + 1)
            ),
            "past the threshold the vblank is lost"
        );
    }

    /// Smithay's EGL wl_drm reader is a process-wide singleton. A second bind
    /// warns and silently replaces the first — a compositor trying to wear two
    /// hats and getting a stern letter from smithay about it.
    #[test]
    fn bind_wl_display_once_stops_after_first_success() {
        let mut attempts = Vec::new();
        let usable = bind_wl_display_once(&[1, 2, 3], |node| {
            attempts.push(node);
            node != 1
        });
        assert_eq!(attempts, [1, 2], "no bind attempts after the first success");
        assert_eq!(usable, [2, 3], "nodes after the bound one remain usable");
    }

    /// The 08:01:29 log bound card0, then card1 and renderD128 failed, then
    /// renderD129 succeeded and triggered smithay's global-reader warning.
    /// With the fix, only card0 is ever handed to `bind_wl_display`.
    #[test]
    fn bind_wl_display_once_matches_double_bind_log() {
        let mut attempts = Vec::new();
        let usable = bind_wl_display_once(&[0, 1, 128, 129], |minor| {
            attempts.push(minor);
            matches!(minor, 0 | 129)
        });
        assert_eq!(attempts, [0], "renderD129 must never bind after card0");
        assert_eq!(
            usable,
            [0, 1, 128, 129],
            "all renderer-capable nodes stay usable"
        );
    }

    #[test]
    fn bind_wl_display_once_tries_every_node_when_all_fail() {
        let mut attempts = Vec::new();
        let usable = bind_wl_display_once(&[1, 2, 3], |node| {
            attempts.push(node);
            false
        });
        assert_eq!(
            attempts,
            [1, 2, 3],
            "every node is tried while no bind succeeds"
        );
        assert!(usable.is_empty(), "a failed bind leaves no usable GPU");
    }

    #[test]
    fn bind_wl_display_once_accepts_empty_candidates() {
        assert!(bind_wl_display_once(&[] as &[u8], |_| true).is_empty());
    }

    /// Clients allocate dmabufs on the GPU the feedback advertises. If that is
    /// not the GPU that scans out, every client frame crosses GPUs or lands in
    /// the cpu-copy fallback — measured here as 6-15ms per frame in
    /// render_frame while the DRM submit took 0.4ms.
    #[test]
    fn dmabuf_gpu_follows_the_scanout_gpu() {
        // CI containers have no /dev/dri, so the nodes cannot be constructed.
        // Skip there rather than fail: the selection logic is pure and runs on
        // any host that has a DRM device (this used to be the only red test).
        let (Ok(intel), Ok(nvidia)) = (
            DrmNode::from_dev_id(libc::makedev(226, 0) as u64),
            DrmNode::from_dev_id(libc::makedev(226, 1) as u64),
        ) else {
            return;
        };
        // Hybrid laptop: Intel drives eDP-1, but primary_gpu() picked NVIDIA.
        assert_eq!(choose_dmabuf_gpu(Some(intel), &[nvidia], nvidia), intel);
        // No output up yet: first hw-accel GPU, then the primary as last resort.
        assert_eq!(choose_dmabuf_gpu(None, &[nvidia], intel), nvidia);
        assert_eq!(choose_dmabuf_gpu(None, &[], intel), intel);
    }

    #[test]
    fn deferred_redraw_keeps_pending_flag() {
        // (render_now, keep_pending)
        assert_eq!(
            next_redraw_state(true, true),
            (false, true),
            "defer, keep the request"
        );
        assert_eq!(
            next_redraw_state(true, false),
            (true, false),
            "paint, consume the request"
        );
        assert_eq!(
            next_redraw_state(false, false),
            (false, false),
            "nothing to do"
        );
        assert_eq!(
            next_redraw_state(false, true),
            (false, false),
            "flip in flight, nothing pending"
        );
    }

    #[test]
    fn loop_paint_gate_truth_table() {
        // BUG-2026-12-11-VIDEO-LAG-LOOP-CHURN: while a flip is in flight the
        // loop must not attempt paints at all — the vblank timer paints.
        assert!(
            !loop_paint_gate(true, true, false),
            "latched + in flight + healthy: skip attempt"
        );
        assert!(
            loop_paint_gate(true, true, true),
            "watchdog just cleared the stuck flip: paint now"
        );
        assert!(loop_paint_gate(true, false, false), "output free: paint");
        assert!(
            !loop_paint_gate(false, false, false),
            "nothing pending: no paint"
        );
        assert!(
            !loop_paint_gate(false, true, true),
            "nothing pending stays nothing, even after a clear"
        );
    }

    #[test]
    fn flip_wake_arm_due_only_when_unarmed() {
        assert!(flip_wake_arm_due(false), "no wake pending: arm one");
        assert!(
            !flip_wake_arm_due(true),
            "wake already pending: never pile a second source"
        );
    }

    /// Super+Alt+Backspace must always trigger quit (built-in, config-independent).
    #[test]
    fn quit_keybind_matches_super_alt_backspace() {
        let mods = ModifiersState {
            logo: true,
            alt: true,
            ..Default::default()
        };
        let raw = xkbcommon::xkb::keysyms::KEY_BackSpace;
        let kb = builtin_shortcut(&mods, raw).expect("Super+Alt+Backspace should always quit");
        assert_eq!(kb.action, "quit");
        // Wrong modifiers must not trigger.
        let wrong = ModifiersState {
            logo: true,
            ..Default::default()
        };
        assert!(builtin_shortcut(&wrong, raw).is_none());
    }

    #[test]
    fn keybind_match_uses_stored_keysym_for_shifted_number() {
        let kb = lua_state::Keybind {
            mods: vec!["logo".into(), "shift".into()],
            key: "1".into(),
            keysym: xkbcommon::xkb::keysyms::KEY_1,
            arg: Some(1),
            cmd: None,
            action: "move_window_to_workspace".into(),
            callback: None,
        };
        let mods = ModifiersState {
            logo: true,
            shift: true,
            ..Default::default()
        };
        // Raw sym for the physical '1' key remains KEY_1 even when shift is held.
        let matched = find_lua_keybind(
            std::slice::from_ref(&kb),
            &mods,
            xkbcommon::xkb::keysyms::KEY_1,
        );
        assert!(matched.is_some(), "Super+Shift+1 should match stored KEY_1");
    }

    #[test]
    fn keybind_match_ignores_caps_and_num_lock() {
        let kb = lua_state::Keybind {
            mods: vec!["logo".into()],
            key: "r".into(),
            keysym: xkbcommon::xkb::keysyms::KEY_r,
            arg: None,
            cmd: None,
            action: "spawn_terminal".into(),
            callback: None,
        };
        let mods = ModifiersState {
            logo: true,
            caps_lock: true,
            num_lock: true,
            ..Default::default()
        };
        let matched = find_lua_keybind(
            std::slice::from_ref(&kb),
            &mods,
            xkbcommon::xkb::keysyms::KEY_r,
        );
        assert!(
            matched.is_some(),
            "Caps/Num Lock must not break keybind matching"
        );
    }

    #[test]
    fn emergency_quit_super_alt_backspace_is_builtin() {
        let mods = ModifiersState {
            logo: true,
            alt: true,
            ..Default::default()
        };
        let kb = builtin_shortcut(&mods, xkbcommon::xkb::keysyms::KEY_BackSpace)
            .expect("Super+Alt+Backspace must be built-in quit");
        assert_eq!(kb.action, "quit");
        // Must not depend on config; wrong modifiers must not trigger.
        let wrong = ModifiersState {
            logo: true,
            ..Default::default()
        };
        assert!(builtin_shortcut(&wrong, xkbcommon::xkb::keysyms::KEY_BackSpace).is_none());
    }

    #[test]
    fn emergency_quit_ctrl_alt_f_keys_switch_vt_builtin() {
        let mods = ModifiersState {
            ctrl: true,
            alt: true,
            ..Default::default()
        };
        let kb = builtin_shortcut(&mods, xkbcommon::xkb::keysyms::KEY_XF86Switch_VT_1)
            .expect("Ctrl+Alt+F1 must be built-in VT switch");
        assert_eq!(kb.action, "change_vt");
        assert_eq!(kb.arg, Some(1));
        let kb12 = builtin_shortcut(&mods, xkbcommon::xkb::keysyms::KEY_XF86Switch_VT_12)
            .expect("Ctrl+Alt+F12 must be built-in VT switch");
        assert_eq!(kb12.arg, Some(12));
        // Ctrl+Alt alone on non-VT key must not trigger.
        assert!(builtin_shortcut(&mods, xkbcommon::xkb::keysyms::KEY_a).is_none());
    }

    #[test]
    fn emergency_quit_builtin_ignores_caps_num_lock() {
        let mods = ModifiersState {
            logo: true,
            alt: true,
            caps_lock: true,
            num_lock: true,
            ..Default::default()
        };
        let kb = builtin_shortcut(&mods, xkbcommon::xkb::keysyms::KEY_BackSpace)
            .expect("Caps/Num Lock must not break emergency quit");
        assert_eq!(kb.action, "quit");
    }

    #[test]
    fn intercept_release_consumed_press_intercepts_matching_release() {
        let mut intercepted = std::collections::HashSet::new();
        let key_code = 42u32;

        let press = key_filter_result(&mut intercepted, key_code, true, || {
            FilterResult::Intercept(())
        });
        assert!(matches!(press, FilterResult::Intercept(())));
        assert!(intercepted.contains(&key_code));

        let release =
            key_filter_result(&mut intercepted, key_code, false, || FilterResult::Forward);
        assert!(matches!(release, FilterResult::Intercept(())));
        assert!(
            !intercepted.contains(&key_code),
            "release must clear intercepted key"
        );
    }

    #[test]
    fn intercept_release_forwarded_press_does_not_intercept_release() {
        let mut intercepted = std::collections::HashSet::new();
        let key_code = 7u32;

        let press = key_filter_result(&mut intercepted, key_code, true, || FilterResult::Forward);
        assert!(matches!(press, FilterResult::Forward));
        assert!(intercepted.is_empty());

        let release =
            key_filter_result(&mut intercepted, key_code, false, || FilterResult::Forward);
        assert!(matches!(release, FilterResult::Forward));
    }

    // e08s01t4 — connectors reporting no modes must be skipped, not indexed.
    #[test]
    fn preferred_mode_index_none_for_empty_modes() {
        assert_eq!(
            preferred_mode_index(0, |_| false),
            None,
            "no modes -> skip connector"
        );
    }

    #[test]
    fn preferred_mode_index_prefers_flagged_mode() {
        assert_eq!(preferred_mode_index(3, |i| i == 2), Some(2));
        assert_eq!(
            preferred_mode_index(3, |_| false),
            Some(0),
            "fallback to first mode"
        );
    }

    // e08s01t1 — dock segment/layout math must never underflow or panic,
    // including absurdly small docks and many windows. Integers are
    // surprisingly good at finding the floor when nobody gives them a handrail.
    #[test]
    fn dock_segment_layout_never_underflows_for_edge_sizes() {
        for dock_h in 0..=10i32 {
            for n in 1..=20u32 {
                let total_w = 1920i32;
                let seg_w = total_w / n as i32;
                for i in 0..n {
                    let w = if i == n.saturating_sub(1) {
                        total_w.saturating_sub(seg_w * (n.saturating_sub(1) as i32))
                    } else {
                        seg_w
                    };
                    let (seg_w_in, seg_h) = dock_inner_size(w, dock_h);
                    let layout = dock_segment_layout(seg_w_in, seg_h);
                    // Offsets and glyph geometry must stay inside the segment.
                    if layout.scale > 0 {
                        assert!(layout.offset_x + layout.glyph_width <= seg_w_in);
                        assert!(layout.offset_y + layout.glyph_height <= seg_h);
                    }
                    assert!(layout.scale <= 3);
                }
            }
        }
    }

    #[test]
    fn dock_inner_size_clamps_to_zero_for_tiny_docks() {
        assert_eq!(dock_inner_size(1, 0), (0, 0));
        assert_eq!(dock_inner_size(1, 1), (0, 0));
        assert_eq!(dock_inner_size(1, 2), (0, 1));
        assert_eq!(dock_inner_size(100, 7), (98, 6));
        assert_eq!(dock_inner_size(-5, -5), (0, 0));
    }

    #[test]
    fn dock_segment_layout_keeps_hint_scale_in_bounds() {
        // Normal-size segment: scale clamps to 3 and glyph fits.
        let l = dock_segment_layout(60, 40);
        assert_eq!(l.scale, 3);
        assert_eq!(l.glyph_width, 15);
        assert_eq!(l.glyph_height, 21);
        assert!(l.offset_x + l.glyph_width <= 60);
        assert!(l.offset_y + l.glyph_height <= 40);

        // Tiny segment: scale collapses to 0, no glyph drawn, no underflow.
        let tiny = dock_segment_layout(2, 1);
        assert_eq!(tiny.scale, 0);
        assert_eq!(tiny.glyph_width, 0);
        assert_eq!(tiny.glyph_height, 0);
    }

    // e08s02t1 — close button must never orphan the client: with no toplevel
    // to send close to, leaving the WM window alone is the only safe action.
    #[test]
    fn titlebar_close_without_toplevel_leaves_window_untouched() {
        assert_eq!(
            titlebar_close_action(false),
            TitlebarCloseAction::LeaveWindowUntouched,
            "no toplevel -> do not remove the WM window"
        );
    }

    #[test]
    fn titlebar_close_with_toplevel_requests_client_close() {
        assert_eq!(
            titlebar_close_action(true),
            TitlebarCloseAction::RequestClientClose,
            "a live toplevel must get xdg_toplevel.close"
        );
    }

    // e08s02t3 — z-order is a policy decision, tested without a GPU.
    #[test]
    fn render_order_puts_overlay_above_dock() {
        let order = render_band_order(false, false);
        let overlay = order
            .iter()
            .position(|b| *b == RenderBand::OverlayTop)
            .unwrap();
        let dock = order.iter().position(|b| *b == RenderBand::Dock).unwrap();
        assert!(
            overlay < dock,
            "overlay/top layers must paint above the dock"
        );
    }

    #[test]
    fn render_order_puts_fullscreen_above_layers_and_dock() {
        let order = render_band_order(true, false);
        let fullscreen = order
            .iter()
            .position(|b| *b == RenderBand::Fullscreen)
            .unwrap();
        for other in [
            RenderBand::OverlayTop,
            RenderBand::Dock,
            RenderBand::Windows,
            RenderBand::Background,
        ] {
            let pos = order.iter().position(|b| *b == other).unwrap();
            assert!(fullscreen < pos, "fullscreen must paint above {other:?}");
        }
        let cursor = order.iter().position(|b| *b == RenderBand::Cursor).unwrap();
        assert!(cursor < fullscreen, "cursor stays topmost overall");
    }

    #[test]
    fn render_order_without_fullscreen_has_no_fullscreen_band() {
        assert!(!render_band_order(false, false).contains(&RenderBand::Fullscreen));
    }

    #[test]
    fn render_order_puts_lock_surface_above_windows_below_cursor() {
        let order = render_band_order(false, true);
        let cursor = order.iter().position(|b| *b == RenderBand::Cursor).unwrap();
        let lock = order
            .iter()
            .position(|b| *b == RenderBand::LockSurface)
            .unwrap();
        let windows = order
            .iter()
            .position(|b| *b == RenderBand::Windows)
            .unwrap();
        assert!(
            cursor < lock,
            "only the cursor may paint over a lock surface"
        );
        assert!(
            lock < windows,
            "a locked session must hide every client window"
        );
    }

    #[test]
    fn render_order_without_lock_has_no_lock_surface_band() {
        assert!(!render_band_order(false, false).contains(&RenderBand::LockSurface));
    }

    #[test]
    fn close_snapshot_paints_surface_without_window_decorations() {
        assert!(
            draws_window_decorations(true, false),
            "live windows keep their frame"
        );
        assert!(
            !draws_window_decorations(false, false),
            "a closing snapshot must still paint its surface, but not draw a border"
        );
        assert!(
            !draws_window_decorations(false, true),
            "popups draw their own frame outside the compositor"
        );
    }

    // BUG-2026-12-11-VIDEO-LAG-LOOP-CHURN: candidates are the scanout
    // render node first, then every other render node exactly once.
    #[test]
    fn dmabuf_import_candidates_put_scanout_first_and_dedup() {
        assert_eq!(
            dmabuf_import_candidates(128u32, [129, 128, 130, 129]),
            vec![128, 129, 130]
        );
        assert_eq!(dmabuf_import_candidates(7u32, []), vec![7]);
    }

    // BUG-2026-12-11-VIDEO-LAG-LOOP-CHURN: resolution is first-success and
    // a total failure is terminal. No fallback to a format-table guess.
    #[test]
    fn dmabuf_import_resolution_is_first_success_or_terminal() {
        assert_eq!(
            resolve_dmabuf_import([1u32, 2, 3], |node| node == 2),
            Some(2)
        );
        assert_eq!(
            resolve_dmabuf_import([1u32, 2, 3], |node| node == 1),
            Some(1),
            "the scanout device wins when it can import"
        );
        assert_eq!(resolve_dmabuf_import([1u32, 2, 3], |_| false), None);
        assert_eq!(resolve_dmabuf_import(Vec::<u32>::new(), |_| true), None);
    }

    /// RCA experiment (BUG-2026-12-11): Helium on this machine allocates
    /// AB24 with INTEL_Y_TILED_GEN12_RC_CCS_CC (0x0100000000000008), not
    /// NVIDIA NV16 modifiers. Prove which device can actually import that
    /// buffer and whether a doomed NVIDIA import still returns Ok.
    /// Run: cargo test --bin eswm experiment_intel_ccs -- --ignored --nocapture
    #[test]
    #[ignore = "needs hybrid GPU + /dev/dri render nodes"]
    fn experiment_intel_ccs_import() {
        use smithay::backend::allocator::Buffer as _;
        use smithay::backend::renderer::gles::ffi as gles_ffi;
        use smithay::backend::renderer::multigpu::ApiDevice as _;
        let nvidia_render = DrmNode::from_path("/dev/dri/renderD129").expect("renderD129");
        let intel_render = DrmNode::from_path("/dev/dri/renderD128").expect("renderD128");
        let card0 = DrmNode::from_dev_id(libc::makedev(226, 0) as u64).expect("card0");
        let card1 = DrmNode::from_dev_id(libc::makedev(226, 1) as u64).expect("card1");
        let intel_ccs = Format {
            code: Fourcc::Abgr8888,
            modifier: Modifier::from(0x0100000000000008u64),
        };
        let intel_linear = Format {
            code: Fourcc::Abgr8888,
            modifier: Modifier::Linear,
        };
        let nvidia_mod = Format {
            code: Fourcc::Abgr8888,
            modifier: Modifier::from(0x0300000000606014u64),
        };
        let mut gpus = GpuManager::new(GbmGlesBackend::<
            GlesRenderer,
            smithay::backend::drm::DrmDeviceFd,
        >::with_context_priority(ContextPriority::High))
        .expect("GpuManager");
        for (node, path) in [
            (card0, "/dev/dri/card0"),
            (card1, "/dev/dri/card1"),
            (intel_render, "/dev/dri/renderD128"),
            (nvidia_render, "/dev/dri/renderD129"),
        ] {
            let file = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(path)
                .expect("open dri node");
            let gbm = GbmDevice::new(DrmDeviceFd::new(DeviceFd::from(
                std::os::fd::OwnedFd::from(file),
            )))
            .expect("gbm device");
            gpus.as_mut().add_node(node, gbm).expect("add_node");
        }
        let key_formats = [
            ("AB24+ccs", intel_ccs),
            ("AB24+linear", intel_linear),
            ("AB24+nvidia", nvidia_mod),
            (
                "NV12+linear",
                Format {
                    code: Fourcc::Nv12,
                    modifier: Modifier::Linear,
                },
            ),
            (
                "NV12+intel-ytile",
                Format {
                    code: Fourcc::Nv12,
                    modifier: Modifier::from(0x0100000000000002u64),
                },
            ),
            (
                "P010+linear",
                Format {
                    code: Fourcc::P010,
                    modifier: Modifier::Linear,
                },
            ),
        ];
        for (label, node) in [("intel", intel_render), ("nvidia", nvidia_render)] {
            let r = gpus.single_renderer(&node).expect("single_renderer");
            let f = r.dmabuf_formats();
            let nv12: Vec<_> = f
                .iter()
                .filter(|x| matches!(x.code, Fourcc::Nv12 | Fourcc::P010))
                .map(|x| format!("{:?}/{:x}", x.code, u64::from(x.modifier)))
                .collect();
            eprintln!(
                "{label} ({node}) formats: count={} checks={:?} yuv={nv12:?}",
                f.iter().count(),
                key_formats
                    .iter()
                    .map(|(name, fmt)| (*name, f.contains(fmt)))
                    .collect::<Vec<_>>()
            );
        }
        let damage = [Rectangle::new((0, 0).into(), (256, 256).into())];
        for (label, fmt) in [("intel-ccs", intel_ccs), ("intel-linear", intel_linear)] {
            let dmabuf = {
                let devices = gpus.devices_mut().expect("devices");
                let dev = devices
                    .into_iter()
                    .find(|d| d.node() == &intel_render)
                    .expect("intel device");
                dev.allocator()
                    .create_buffer(256, 256, Fourcc::Abgr8888, &[fmt.modifier])
                    .expect("alloc intel dmabuf")
            };
            eprintln!(
                "alloc {label}: node={:?} planes={} format={:?}",
                dmabuf.node(),
                dmabuf.num_planes(),
                dmabuf.format()
            );
            for (dev_label, node) in [("intel", intel_render), ("nvidia", nvidia_render)] {
                let devices = gpus.devices_mut().expect("devices");
                let dev = devices
                    .into_iter()
                    .find(|d| d.node() == &node)
                    .expect("device");
                unsafe {
                    let _ = dev.renderer_mut().egl_context().make_current();
                    let gl = gles_ffi::Gles2::load_with(|s| {
                        smithay::backend::egl::get_proc_address(s) as *const _
                    });
                    let _ = gl.GetError();
                }
                let ok = dev.renderer_mut().import_dmabuf(&dmabuf, None).is_ok();
                let err = unsafe {
                    let _ = dev.renderer_mut().egl_context().make_current();
                    let gl = gles_ffi::Gles2::load_with(|s| {
                        smithay::backend::egl::get_proc_address(s) as *const _
                    });
                    gl.GetError()
                };
                eprintln!("direct {dev_label} import {label}: ok={ok} glError={err:#x}");
            }
            for hint in [None, Some(nvidia_render), Some(intel_render)] {
                dmabuf.set_node(hint);
                let mut r = gpus.single_renderer(&intel_render).expect("multi");
                let ok = r.import_dmabuf(&dmabuf, Some(&damage)).is_ok();
                let node_after = dmabuf.node();
                eprintln!("multi(intel) {label} hint={hint:?}: ok={ok} node_after={node_after:?}");
            }
        }
    }

    /// RCA experiment (BUG-2026-12-11): which hint makes smithay prep-import
    /// an NVIDIA AB24+NV-modifier dmabuf succeed, and what device nodes
    /// does GpuManager actually enumerate?
    /// Run: cargo test --bin eswm experiment_cross_gpu -- --ignored --nocapture
    #[test]
    #[ignore = "needs hybrid GPU + /dev/dri render nodes"]
    fn experiment_cross_gpu_import() {
        use smithay::backend::renderer::multigpu::ApiDevice as _;
        let nvidia_render = DrmNode::from_path("/dev/dri/renderD129").expect("renderD129");
        let intel_render = DrmNode::from_path("/dev/dri/renderD128").expect("renderD128");
        let card0 = DrmNode::from_dev_id(libc::makedev(226, 0) as u64).expect("card0");
        let card1 = DrmNode::from_dev_id(libc::makedev(226, 1) as u64).expect("card1");
        let probe_format = Format {
            code: Fourcc::Abgr8888,
            modifier: Modifier::from(0x300000000606014u64),
        };
        let mut gpus = GpuManager::new(GbmGlesBackend::<
            GlesRenderer,
            smithay::backend::drm::DrmDeviceFd,
        >::with_context_priority(ContextPriority::High))
        .expect("GpuManager");
        // Mirror device_added: register every node eswm registers.
        for (node, path) in [
            (card0, "/dev/dri/card0"),
            (card1, "/dev/dri/card1"),
            (intel_render, "/dev/dri/renderD128"),
            (nvidia_render, "/dev/dri/renderD129"),
        ] {
            let file = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(path)
                .expect("open dri node");
            let gbm = GbmDevice::new(DrmDeviceFd::new(DeviceFd::from(
                std::os::fd::OwnedFd::from(file),
            )))
            .expect("gbm device");
            gpus.as_mut().add_node(node, gbm).expect("add_node");
        }
        let nodes: Vec<DrmNode> = gpus
            .devices_mut()
            .expect("devices")
            .map(|d| *d.node())
            .collect();
        eprintln!("devices: {nodes:?}");
        for node in [card0, card1, intel_render, nvidia_render] {
            match gpus.single_renderer(&node) {
                Ok(r) => eprintln!(
                    "formats {node}: has AB24+NVmod = {}",
                    r.dmabuf_formats().contains(&probe_format)
                ),
                Err(e) => eprintln!("formats {node}: single_renderer Err {e:?}"),
            }
        }
        let dmabuf = {
            let devices = gpus.devices_mut().expect("devices");
            let dev = devices
                .into_iter()
                .find(|d| d.node() == &nvidia_render)
                .expect("nvidia device");
            dev.allocator()
                .create_buffer(
                    64,
                    64,
                    Fourcc::Abgr8888,
                    &[Modifier::from(0x300000000606014u64)],
                )
                .expect("alloc nvidia dmabuf")
        };
        eprintln!("allocated dmabuf node={:?}", dmabuf.node());
        for node in [intel_render, nvidia_render] {
            let devices = gpus.devices_mut().expect("devices");
            match devices.into_iter().find(|d| d.node() == &node) {
                Some(dev) => eprintln!(
                    "trial GlesRenderer {node}: ok={}",
                    dev.renderer_mut().import_dmabuf(&dmabuf, None).is_ok()
                ),
                None => eprintln!("trial GlesRenderer {node}: NO DEVICE"),
            }
        }
        for (label, hint) in [
            ("None", None),
            ("card0P", Some(card0)),
            ("card1P", Some(card1)),
            ("renderD128", Some(intel_render)),
            ("renderD129", Some(nvidia_render)),
        ] {
            dmabuf.set_node(hint);
            let ok = gpus
                .single_renderer(&intel_render)
                .map(|mut r| r.import_dmabuf(&dmabuf, None).is_ok())
                .unwrap_or(false);
            eprintln!("trial Multi(Intel) hint={label}: ok={ok}");
            // Prep imports with damage (import_buffer -> import_on_src_node
            // passes Some(damage) to the device import). Damage may
            // discriminate where None does not.
            let damage = [Rectangle::new((0, 0).into(), (64, 64).into())];
            let ok_d = gpus
                .single_renderer(&intel_render)
                .map(|mut r| r.import_dmabuf(&dmabuf, Some(&damage)).is_ok())
                .unwrap_or(false);
            eprintln!("trial Multi(Intel) hint={label} damage: ok={ok_d}");
        }
    }

    // BUG-2026-11-22-DRM-RESTORE-PERMISSION: only a card that never held DRM
    // master has an impossible drop-time restore. Quiescing a privileged card
    // would skip the getty restore AND release master twice (smithay's flag
    // stays true), trading one ERROR for another.
    struct FakeBackend {
        quiesced: bool,
        drm_master: bool,
    }

    impl Quiesce for FakeBackend {
        fn drm_master(&self) -> bool {
            self.drm_master
        }

        fn quiesce(&mut self) {
            self.quiesced = true;
        }
    }

    #[test]
    fn quit_quiesces_every_unprivileged_card() {
        // Two cards, two ERROR lines in the baseline. Neither may survive.
        let mut backends = [
            FakeBackend {
                quiesced: false,
                drm_master: false,
            },
            FakeBackend {
                quiesced: false,
                drm_master: false,
            },
        ];
        quiesce_unprivileged(backends.iter_mut());
        assert!(
            backends.iter().all(|backend| backend.quiesced),
            "every unprivileged card must skip its impossible drop-time restore"
        );
    }

    #[test]
    fn privileged_card_keeps_its_drop_time_restore() {
        // A real TTY did acquire master. Keeping the device active preserves
        // smithay's getty restore and the single master release in fd drop.
        let mut backends = [FakeBackend {
            quiesced: false,
            drm_master: true,
        }];
        quiesce_unprivileged(backends.iter_mut());
        assert!(
            backends.iter().all(|backend| !backend.quiesced),
            "a privileged card must not be paused on quit"
        );
    }

    #[test]
    fn mixed_cards_quiesce_only_the_unprivileged_ones() {
        let mut backends = [
            FakeBackend {
                quiesced: false,
                drm_master: false,
            },
            FakeBackend {
                quiesced: false,
                drm_master: true,
            },
        ];
        quiesce_unprivileged(backends.iter_mut());
        assert!(backends[0].quiesced, "card0 never held master");
        assert!(!backends[1].quiesced, "card1 did hold master");
    }

    #[test]
    fn empty_backend_set_does_not_panic() {
        // Smoke test only: there is no observable effect to assert on.
        let mut backends: [FakeBackend; 0] = [];
        quiesce_unprivileged(backends.iter_mut());
    }
}
