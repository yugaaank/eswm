//! Ext image copy capture (`ext_image_copy_capture_manager_v1` +
//! `ext_image_capture_source_v1` source managers) — per-output and
//! per-window capture sessions for portal screen sharing (e27s01).
//!
//! smithay 0.7 ships no image-capture state, so the protocol is
//! hand-rolled here from the `wayland-protocols` staging bindings,
//! mirroring `src/screen_capture.rs`. Execution (drawing into
//! client buffers) lives in the udev render hook and reuses the
//! screencopy engine generalized per source kind.

use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use smithay::wayland::foreign_toplevel_list::ForeignToplevelHandle;
use wayland_server::{
    backend::{ClientId, GlobalId},
    protocol::{wl_buffer::WlBuffer, wl_output::WlOutput, wl_pointer::WlPointer},
    Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
};
use wayland_protocols::ext::image_capture_source::v1::server::{
    ext_foreign_toplevel_image_capture_source_manager_v1::{
        self as toplevel_manager_proto, ExtForeignToplevelImageCaptureSourceManagerV1,
    },
    ext_image_capture_source_v1::ExtImageCaptureSourceV1,
    ext_output_image_capture_source_manager_v1::{
        self as output_manager_proto, ExtOutputImageCaptureSourceManagerV1,
    },
};
use wayland_protocols::ext::image_copy_capture::v1::server::{
    ext_image_copy_capture_cursor_session_v1::{
        self as cursor_session_proto, ExtImageCopyCaptureCursorSessionV1,
    },
    ext_image_copy_capture_frame_v1::{self as frame_proto, ExtImageCopyCaptureFrameV1},
    ext_image_copy_capture_manager_v1::{self as manager_proto, ExtImageCopyCaptureManagerV1},
    ext_image_copy_capture_session_v1::{self as session_proto, ExtImageCopyCaptureSessionV1},
};

use crate::screen_capture::{CaptureGeometry, CaptureOutputInfo};
use crate::wm::WindowId;

/// The dmabuf format announced for offered captures (shared with screencopy).
pub const DMABUF_FORMAT_XRGB8888: u32 = crate::screen_capture::DMABUF_FORMAT_XRGB8888;

/// Modifiers advertised in `dmabuf_format` events: LINEAR only.
/// (INVALID is a sentinel, not a queryable modifier — advertising
/// it segfaults portal-wlr's GBM probe; see
/// BUG-2026-12-11-PORTAL-WLR-MODIFIER-SEGV.)
pub fn advertised_dmabuf_modifiers() -> Vec<u64> {
    vec![0]
}

/// Pending image captures across all sessions before new frames fail.
pub const MAX_PENDING_IMAGE_CAPTURES: usize = 16;

/// Buffer constraints negotiated for one capture session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionConstraints {
    pub width: u32,
    pub height: u32,
    pub dmabuf_format: Option<u32>,
}

/// Constraints for a source of physical size `phys_size`: dmabuf is
/// offered only on normal-transform sources with an advertised format.
pub fn session_constraints(
    phys_size: (u32, u32),
    transform_normal: bool,
    dmabuf_format: Option<u32>,
) -> SessionConstraints {
    SessionConstraints {
        width: phys_size.0,
        height: phys_size.1,
        dmabuf_format: if transform_normal { dmabuf_format } else { None },
    }
}

/// Physical pixel size of a toplevel's logical rect at `scale`.
/// Retained for fractional-scale capture sizing (test-pinned);
/// execution currently renders at logical size (see handler impl).
#[allow(dead_code)]
pub fn toplevel_phys_size(width: u32, height: u32, scale: f64) -> (u32, u32) {
    let scale = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
    (
        ((width as f64 * scale).round() as u32).max(1),
        ((height as f64 * scale).round() as u32).max(1),
    )
}

/// What a toplevel capture should do about its announced size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToplevelCaptureDecision {
    Proceed,
    RefreshConstraints,
    Stopped,
}

/// Compare the size announced to the client against the window's
/// current size: unchanged captures proceed, a resize re-announces
/// constraints and fails this frame, a closed window (`None`) stops.
pub fn toplevel_capture_decision(
    announced: (u32, u32),
    current: Option<(u32, u32)>,
) -> ToplevelCaptureDecision {
    match current {
        None => ToplevelCaptureDecision::Stopped,
        Some(size) if size == announced => ToplevelCaptureDecision::Proceed,
        Some(_) => ToplevelCaptureDecision::RefreshConstraints,
    }
}

/// Validate client `damage_buffer` rects against the buffer size.
pub fn damage_buffers_valid(rects: &[(i32, i32, i32, i32)], width: u32, height: u32) -> bool {
    rects.iter().all(|&(x, y, w, h)| {
        x >= 0
            && y >= 0
            && w > 0
            && h > 0
            && x as i64 + w as i64 <= width as i64
            && y as i64 + h as i64 <= height as i64
    })
}

/// Global user data marker (one type serves all three managers).
pub struct ImageCaptureGlobalData;

/// Per-source user data.
pub struct SourceData {
    pub id: u64,
}

/// Per-session user data.
pub struct SessionData {
    pub id: u64,
}

/// Per-frame user data.
pub struct FrameData {
    pub id: u64,
}

/// Per-cursor-session user data.
pub struct CursorSessionData {
    pub id: u64,
}

#[derive(Clone, Debug)]
pub enum SourceKind {
    Output { info: Option<CaptureOutputInfo> },
    Toplevel { window_id: Option<WindowId>, phys_size: (u32, u32) },
}

impl SourceKind {
    fn constraints(&self) -> SessionConstraints {
        match self {
            SourceKind::Output { info: Some(info) } => {
                session_constraints(info.mode_size, info.transform_normal, info.dmabuf_format)
            }
            SourceKind::Output { info: None } => session_constraints((0, 0), false, None),
            SourceKind::Toplevel { phys_size, .. } => {
                session_constraints(*phys_size, true, Some(DMABUF_FORMAT_XRGB8888))
            }
        }
    }

    fn geometry(&self) -> CaptureGeometry {
        let c = self.constraints();
        CaptureGeometry {
            width: c.width,
            height: c.height,
            stride: c.width * 4,
            phys_x: 0,
            phys_y: 0,
        }
    }
}

struct SourceRecord {
    kind: SourceKind,
}

#[derive(Clone)]
struct SessionRecord {
    source_id: u64,
    resource: ExtImageCopyCaptureSessionV1,
    paint_cursors: bool,
    live_frame: Option<u64>,
}

struct FrameRecord {
    resource: ExtImageCopyCaptureFrameV1,
    session_id: u64,
    buffer: Option<WlBuffer>,
    #[allow(dead_code)]
    damage: Vec<(i32, i32, i32, i32)>,
    captured: bool,
}

struct CursorRecord {
    source_id: u64,
    #[allow(dead_code)]
    pointer: WlPointer,
    session_id: Option<u64>,
}

/// Execution-ready capture handed to the udev render hook.
pub struct PendingImageCapture {
    pub frame: ExtImageCopyCaptureFrameV1,
    pub kind: PendingKind,
    pub geometry: CaptureGeometry,
    pub buffer: WlBuffer,
}

#[derive(Clone, Copy, Debug)]
pub enum PendingKind {
    Output {
        mode_size: (u32, u32),
        overlay_cursor: bool,
        transform_normal: bool,
        dmabuf_format: Option<u32>,
    },
    Toplevel {
        window_id: WindowId,
    },
}

pub struct ImageCaptureState {
    #[allow(dead_code)]
    globals: [GlobalId; 3],
    sources: HashMap<u64, SourceRecord>,
    sessions: HashMap<u64, SessionRecord>,
    frames: HashMap<u64, FrameRecord>,
    cursor_sessions: HashMap<u64, CursorRecord>,
    pending: Vec<PendingImageCapture>,
    next_id: u64,
}

pub trait ImageCaptureHandler:
    GlobalDispatch<ExtOutputImageCaptureSourceManagerV1, ImageCaptureGlobalData>
    + GlobalDispatch<ExtForeignToplevelImageCaptureSourceManagerV1, ImageCaptureGlobalData>
    + GlobalDispatch<ExtImageCopyCaptureManagerV1, ImageCaptureGlobalData>
    + Dispatch<ExtOutputImageCaptureSourceManagerV1, ()>
    + Dispatch<ExtForeignToplevelImageCaptureSourceManagerV1, ()>
    + Dispatch<ExtImageCaptureSourceV1, SourceData>
    + Dispatch<ExtImageCopyCaptureManagerV1, ()>
    + Dispatch<ExtImageCopyCaptureSessionV1, SessionData>
    + Dispatch<ExtImageCopyCaptureFrameV1, FrameData>
    + Dispatch<ExtImageCopyCaptureCursorSessionV1, CursorSessionData>
    + 'static
{
    fn image_capture_state(&mut self) -> &mut ImageCaptureState;
    fn capture_output_info(&self, output: &WlOutput) -> Option<CaptureOutputInfo>;
    fn toplevel_window_for_handle(&self, handle: &ForeignToplevelHandle) -> Option<WindowId>;
    fn toplevel_capture_size(&self, id: WindowId) -> Option<(u32, u32)>;
}

impl ImageCaptureState {
    pub fn new<D: ImageCaptureHandler>(dh: &DisplayHandle) -> Self {
        let globals = [
            dh.create_global::<D, ExtOutputImageCaptureSourceManagerV1, _>(
                1,
                ImageCaptureGlobalData,
            ),
            dh.create_global::<D, ExtForeignToplevelImageCaptureSourceManagerV1, _>(
                1,
                ImageCaptureGlobalData,
            ),
            dh.create_global::<D, ExtImageCopyCaptureManagerV1, _>(
                1,
                ImageCaptureGlobalData,
            ),
        ];
        Self {
            globals,
            sources: HashMap::new(),
            sessions: HashMap::new(),
            frames: HashMap::new(),
            cursor_sessions: HashMap::new(),
            pending: Vec::new(),
            next_id: 1,
        }
    }

    fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    fn send_constraints(session: &ExtImageCopyCaptureSessionV1, kind: &SourceKind) {
        let c = kind.constraints();
        session.buffer_size(c.width, c.height);
        session.shm_format(wayland_server::protocol::wl_shm::Format::Argb8888);
        session.shm_format(wayland_server::protocol::wl_shm::Format::Xrgb8888);
        if let Some(format) = c.dmabuf_format {
            let modifiers: Vec<u8> = advertised_dmabuf_modifiers()
                .iter()
                .flat_map(|m| m.to_le_bytes())
                .collect();
            session.dmabuf_format(format, modifiers);
        }
        session.done();
    }

    fn remove_frame(&mut self, id: u64) {
        if let Some(frame) = self.frames.remove(&id) {
            self.pending.retain(|p| p.frame.id() != frame.resource.id());
            if let Some(session) = self.sessions.get_mut(&frame.session_id)
                && session.live_frame == Some(id)
            {
                session.live_frame = None;
            }
        }
    }

    fn remove_session(&mut self, id: u64) {
        let frame_ids: Vec<u64> = self
            .frames
            .iter()
            .filter(|(_, f)| f.session_id == id)
            .map(|(fid, _)| *fid)
            .collect();
        for fid in frame_ids {
            self.remove_frame(fid);
        }
        self.sessions.remove(&id);
    }

    /// Drain copy-ready captures for the render hook (all kinds).
    pub fn take_pending(&mut self) -> Vec<PendingImageCapture> {
        std::mem::take(&mut self.pending)
    }
}

/// `transform` + full-frame `damage` + `presentation_time` + `ready`.
pub fn complete_image_capture(capture: &PendingImageCapture, timestamp: SystemTime) {
    capture
        .frame
        .transform(wayland_server::protocol::wl_output::Transform::Normal);
    let (x, y, w, h) =
        crate::screen_capture::full_frame_damage(capture.geometry.width, capture.geometry.height);
    capture.frame.damage(x as i32, y as i32, w as i32, h as i32);
    let dur = timestamp.duration_since(UNIX_EPOCH).unwrap_or_default();
    let sec = dur.as_secs();
    capture
        .frame
        .presentation_time((sec >> 32) as u32, sec as u32, dur.subsec_nanos());
    capture.frame.ready();
}

pub fn fail_image_capture_stopped(capture: &PendingImageCapture) {
    capture.frame.failed(frame_proto::FailureReason::Stopped);
}

pub fn fail_image_capture_constraints(capture: &PendingImageCapture) {
    capture.frame.failed(frame_proto::FailureReason::BufferConstraints);
}

pub fn fail_image_capture_unknown(capture: &PendingImageCapture) {
    capture.frame.failed(frame_proto::FailureReason::Unknown);
}

fn make_session<D: ImageCaptureHandler>(
    state: &mut D,
    data_init: &mut DataInit<'_, D>,
    session: New<ExtImageCopyCaptureSessionV1>,
    source_id: u64,
    paint_cursors: bool,
) -> (ExtImageCopyCaptureSessionV1, u64) {
    let ss = state.image_capture_state();
    let id = ss.alloc_id();
    let resource = data_init.init(session, SessionData { id });
    let kind = ss.sources.get(&source_id).map(|r| r.kind.clone());
    ss.sessions.insert(
        id,
        SessionRecord {
            source_id,
            resource: resource.clone(),
            paint_cursors,
            live_frame: None,
        },
    );
    match &kind {
        Some(kind) => ImageCaptureState::send_constraints(&resource, kind),
        None => {
            let empty = SourceKind::Output { info: None };
            ImageCaptureState::send_constraints(&resource, &empty);
        }
    }
    (resource, id)
}

impl<D: ImageCaptureHandler>
    GlobalDispatch<ExtOutputImageCaptureSourceManagerV1, ImageCaptureGlobalData, D>
    for ImageCaptureState
{
    fn bind(
        _state: &mut D,
        _dh: &DisplayHandle,
        _client: &Client,
        resource: New<ExtOutputImageCaptureSourceManagerV1>,
        _global_data: &ImageCaptureGlobalData,
        data_init: &mut DataInit<'_, D>,
    ) {
        let _ = data_init.init(resource, ());
    }
}

impl<D: ImageCaptureHandler>
    GlobalDispatch<ExtForeignToplevelImageCaptureSourceManagerV1, ImageCaptureGlobalData, D>
    for ImageCaptureState
{
    fn bind(
        _state: &mut D,
        _dh: &DisplayHandle,
        _client: &Client,
        resource: New<ExtForeignToplevelImageCaptureSourceManagerV1>,
        _global_data: &ImageCaptureGlobalData,
        data_init: &mut DataInit<'_, D>,
    ) {
        let _ = data_init.init(resource, ());
    }
}

impl<D: ImageCaptureHandler> GlobalDispatch<ExtImageCopyCaptureManagerV1, ImageCaptureGlobalData, D>
    for ImageCaptureState
{
    fn bind(
        _state: &mut D,
        _dh: &DisplayHandle,
        _client: &Client,
        resource: New<ExtImageCopyCaptureManagerV1>,
        _global_data: &ImageCaptureGlobalData,
        data_init: &mut DataInit<'_, D>,
    ) {
        let _ = data_init.init(resource, ());
    }
}

impl<D: ImageCaptureHandler> Dispatch<ExtOutputImageCaptureSourceManagerV1, (), D>
    for ImageCaptureState
{
    fn request(
        state: &mut D,
        _client: &Client,
        _manager: &ExtOutputImageCaptureSourceManagerV1,
        request: output_manager_proto::Request,
        _data: &(),
        _dh: &DisplayHandle,
        data_init: &mut DataInit<'_, D>,
    ) {
        if let output_manager_proto::Request::CreateSource { source, output } = request {
            let info = state.capture_output_info(&output);
            let ss = state.image_capture_state();
            let id = ss.alloc_id();
            let _ = data_init.init(source, SourceData { id });
            ss.sources.insert(id, SourceRecord { kind: SourceKind::Output { info } });
        }
    }
}

impl<D: ImageCaptureHandler> Dispatch<ExtForeignToplevelImageCaptureSourceManagerV1, (), D>
    for ImageCaptureState
{
    fn request(
        state: &mut D,
        _client: &Client,
        _manager: &ExtForeignToplevelImageCaptureSourceManagerV1,
        request: toplevel_manager_proto::Request,
        _data: &(),
        _dh: &DisplayHandle,
        data_init: &mut DataInit<'_, D>,
    ) {
        if let toplevel_manager_proto::Request::CreateSource {
            source,
            toplevel_handle,
        } = request
        {
                let window_id = ForeignToplevelHandle::from_resource(&toplevel_handle)
                    .and_then(|handle| state.toplevel_window_for_handle(&handle));
                let phys_size = window_id
                    .and_then(|id| state.toplevel_capture_size(id))
                    .unwrap_or((0, 0));
                let ss = state.image_capture_state();
                let id = ss.alloc_id();
                let _ = data_init.init(source, SourceData { id });
            ss.sources.insert(
                id,
                SourceRecord {
                    kind: SourceKind::Toplevel { window_id, phys_size },
                },
            );
        }
    }
}

impl<D: ImageCaptureHandler> Dispatch<ExtImageCaptureSourceV1, SourceData, D> for ImageCaptureState {
    fn request(
        state: &mut D,
        _client: &Client,
        _source: &ExtImageCaptureSourceV1,
        request: wayland_protocols::ext::image_capture_source::v1::server::ext_image_capture_source_v1::Request,
        data: &SourceData,
        _dh: &DisplayHandle,
        _data_init: &mut DataInit<'_, D>,
    ) {
        if let wayland_protocols::ext::image_capture_source::v1::server::ext_image_capture_source_v1::Request::Destroy =
            request
        {
            state.image_capture_state().sources.remove(&data.id);
        }
    }

    fn destroyed(
        state: &mut D,
        _client: ClientId,
        _resource: &ExtImageCaptureSourceV1,
        data: &SourceData,
    ) {
        state.image_capture_state().sources.remove(&data.id);
    }
}

impl<D: ImageCaptureHandler> Dispatch<ExtImageCopyCaptureManagerV1, (), D> for ImageCaptureState {
    fn request(
        state: &mut D,
        _client: &Client,
        manager: &ExtImageCopyCaptureManagerV1,
        request: manager_proto::Request,
        _data: &(),
        _dh: &DisplayHandle,
        data_init: &mut DataInit<'_, D>,
    ) {
        match request {
            manager_proto::Request::CreateSession {
                session,
                source,
                options,
            } => {
                let paint = match options.into_result() {
                    Ok(o) => o.contains(manager_proto::Options::PaintCursors),
                    Err(_) => {
                        manager.post_error(
                            manager_proto::Error::InvalidOption,
                            "unknown session options",
                        );
                        return;
                    }
                };
                let source_id = source.data::<SourceData>().map(|d| d.id).unwrap_or(0);
                let _ = make_session(state, data_init, session, source_id, paint);
            }
            manager_proto::Request::CreatePointerCursorSession {
                session,
                source,
                pointer,
            } => {
                let source_id = source.data::<SourceData>().map(|d| d.id).unwrap_or(0);
                let ss = state.image_capture_state();
                let id = ss.alloc_id();
                let _ = data_init.init(session, CursorSessionData { id });
                ss.cursor_sessions.insert(
                    id,
                    CursorRecord {
                        source_id,
                        pointer,
                        session_id: None,
                    },
                );
            }
            _ => {}
        }
    }
}

impl<D: ImageCaptureHandler> Dispatch<ExtImageCopyCaptureSessionV1, SessionData, D>
    for ImageCaptureState
{
    fn request(
        state: &mut D,
        _client: &Client,
        session: &ExtImageCopyCaptureSessionV1,
        request: session_proto::Request,
        data: &SessionData,
        _dh: &DisplayHandle,
        data_init: &mut DataInit<'_, D>,
    ) {
        let ss = state.image_capture_state();
        match request {
            session_proto::Request::CreateFrame { frame } => {
                let busy = ss
                    .sessions
                    .get(&data.id)
                    .is_some_and(|s| s.live_frame.is_some());
                if busy {
                    session.post_error(
                        session_proto::Error::DuplicateFrame,
                        "a frame is already live for this session",
                    );
                    return;
                }
                let fid = ss.alloc_id();
                let resource = data_init.init(frame, FrameData { id: fid });
                ss.frames.insert(
                    fid,
                    FrameRecord {
                        resource,
                        session_id: data.id,
                        buffer: None,
                        damage: Vec::new(),
                        captured: false,
                    },
                );
                if let Some(record) = ss.sessions.get_mut(&data.id) {
                    record.live_frame = Some(fid);
                }
            }
            session_proto::Request::Destroy => {
                ss.remove_session(data.id);
            }
            _ => {}
        }
    }

    fn destroyed(
        state: &mut D,
        _client: ClientId,
        _resource: &ExtImageCopyCaptureSessionV1,
        data: &SessionData,
    ) {
        state.image_capture_state().remove_session(data.id);
    }
}

impl<D: ImageCaptureHandler> Dispatch<ExtImageCopyCaptureFrameV1, FrameData, D> for ImageCaptureState {
    fn request(
        state: &mut D,
        _client: &Client,
        frame: &ExtImageCopyCaptureFrameV1,
        request: frame_proto::Request,
        data: &FrameData,
        _dh: &DisplayHandle,
        _data_init: &mut DataInit<'_, D>,
    ) {
        let ss = state.image_capture_state();
        match request {
            frame_proto::Request::AttachBuffer { buffer } => {
                match ss.frames.get_mut(&data.id) {
                    Some(record) if !record.captured => record.buffer = Some(buffer),
                    _ => frame.post_error(
                        frame_proto::Error::AlreadyCaptured,
                        "attach_buffer after capture",
                    ),
                }
            }
            frame_proto::Request::DamageBuffer { x, y, width, height } => {
                if ss.frames.get(&data.id).is_some_and(|record| record.captured) {
                    frame.post_error(
                        frame_proto::Error::AlreadyCaptured,
                        "damage_buffer after capture",
                    );
                    return;
                }
                let valid = ss.frames.get(&data.id).is_some_and(|record| {
                    let size = ss
                        .sessions
                        .get(&record.session_id)
                        .and_then(|s| ss.sources.get(&s.source_id))
                        .map(|src| src.kind.constraints())
                        .unwrap_or(SessionConstraints { width: 0, height: 0, dmabuf_format: None });
                    damage_buffers_valid(&[(x, y, width, height)], size.width, size.height)
                });
                if valid {
                    if let Some(record) = ss.frames.get_mut(&data.id) {
                        record.damage.push((x, y, width, height));
                    }
                } else {
                    frame.post_error(
                        frame_proto::Error::InvalidBufferDamage,
                        "damage rect outside the capture buffer",
                    );
                }
            }
            frame_proto::Request::Capture => {
                capture_frame(state, frame, data.id);
            }
            frame_proto::Request::Destroy => {
                ss.remove_frame(data.id);
            }
            _ => {}
        }
    }

    fn destroyed(
        state: &mut D,
        _client: ClientId,
        _resource: &ExtImageCopyCaptureFrameV1,
        data: &FrameData,
    ) {
        state.image_capture_state().remove_frame(data.id);
    }
}

fn capture_frame<D: ImageCaptureHandler>(
    state: &mut D,
    frame: &ExtImageCopyCaptureFrameV1,
    frame_id: u64,
) {
    let (buffer, session_id) = {
        let ss = state.image_capture_state();
        let Some(record) = ss.frames.get_mut(&frame_id) else {
            return;
        };
        if record.captured {
            frame.post_error(frame_proto::Error::AlreadyCaptured, "capture sent twice");
            return;
        }
        record.captured = true;
        let Some(buffer) = record.buffer.clone() else {
            frame.post_error(frame_proto::Error::NoBuffer, "capture without attach_buffer");
            return;
        };
        (buffer, record.session_id)
    };
    let (session, kind) = {
        let ss = state.image_capture_state();
        let Some(session) = ss.sessions.get(&session_id).cloned() else {
            frame.failed(frame_proto::FailureReason::Stopped);
            return;
        };
        let Some(source) = ss.sources.get(&session.source_id) else {
            frame.failed(frame_proto::FailureReason::Stopped);
            return;
        };
        (session, source.kind.clone())
    };
    let pending_kind = match &kind {
        SourceKind::Output { info: Some(info) } => {
            if !info.transform_normal {
                frame.failed(frame_proto::FailureReason::BufferConstraints);
                return;
            }
            PendingKind::Output {
                mode_size: info.mode_size,
                overlay_cursor: session.paint_cursors,
                transform_normal: true,
                dmabuf_format: info.dmabuf_format,
            }
        }
        SourceKind::Output { info: None } => {
            frame.failed(frame_proto::FailureReason::Stopped);
            return;
        }
        SourceKind::Toplevel { window_id: Some(id), phys_size } => {
            let current = state.toplevel_capture_size(*id);
            match toplevel_capture_decision(*phys_size, current) {
                ToplevelCaptureDecision::Stopped => {
                    frame.failed(frame_proto::FailureReason::Stopped);
                    return;
                }
                ToplevelCaptureDecision::Proceed => {}
                ToplevelCaptureDecision::RefreshConstraints => {
                    // The window sneaked a resize past its announced buffer
                    // size; re-announce constraints and fail this frame so
                    // the client re-tailors its buffer — cropping the share
                    // like a bad haircut photo helps no one.
                    let size = current.unwrap_or(*phys_size);
                    let ss = state.image_capture_state();
                    if let Some(source) = ss.sources.get_mut(&session.source_id)
                        && let SourceKind::Toplevel { phys_size: p, .. } = &mut source.kind
                    {
                        *p = size;
                    }
                    if let Some(source) = ss.sources.get(&session.source_id) {
                        let refreshed = source.kind.clone();
                        ImageCaptureState::send_constraints(&session.resource, &refreshed);
                    }
                    frame.failed(frame_proto::FailureReason::BufferConstraints);
                    return;
                }
            }
            PendingKind::Toplevel { window_id: *id }
        }
        SourceKind::Toplevel { window_id: None, .. } => {
            frame.failed(frame_proto::FailureReason::Stopped);
            return;
        }
    };
    let geometry = kind.geometry();
    if geometry.width == 0 || geometry.height == 0 {
        frame.failed(frame_proto::FailureReason::BufferConstraints);
        return;
    }
    let ss = state.image_capture_state();
    if ss.pending.len() >= MAX_PENDING_IMAGE_CAPTURES {
        frame.failed(frame_proto::FailureReason::BufferConstraints);
        return;
    }
    ss.pending.push(PendingImageCapture {
        frame: frame.clone(),
        kind: pending_kind,
        geometry,
        buffer,
    });
}

impl<D: ImageCaptureHandler> Dispatch<ExtImageCopyCaptureCursorSessionV1, CursorSessionData, D>
    for ImageCaptureState
{
    fn request(
        state: &mut D,
        _client: &Client,
        cursor_session: &ExtImageCopyCaptureCursorSessionV1,
        request: cursor_session_proto::Request,
        data: &CursorSessionData,
        _dh: &DisplayHandle,
        data_init: &mut DataInit<'_, D>,
    ) {
        match request {
            cursor_session_proto::Request::GetCaptureSession { session } => {
                let (source_id, already_created) = {
                    let ss = state.image_capture_state();
                    let Some(record) = ss.cursor_sessions.get(&data.id) else {
                        return;
                    };
                    (record.source_id, record.session_id.is_some())
                };
                if already_created {
                    cursor_session.post_error(
                        cursor_session_proto::Error::DuplicateSession,
                        "capture session already created for this cursor session",
                    );
                    return;
                }
                let (_, sid) = make_session(state, data_init, session, source_id, false);
                if let Some(record) = state.image_capture_state().cursor_sessions.get_mut(&data.id) {
                    record.session_id = Some(sid);
                }
            }
            cursor_session_proto::Request::Destroy => {
                state.image_capture_state().cursor_sessions.remove(&data.id);
            }
            _ => {}
        }
    }

    fn destroyed(
        state: &mut D,
        _client: ClientId,
        _resource: &ExtImageCopyCaptureCursorSessionV1,
        data: &CursorSessionData,
    ) {
        state.image_capture_state().cursor_sessions.remove(&data.id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // BUG-2026-12-11-PORTAL-WLR-MODIFIER-SEGV (revised root cause):
    // the crash survives LINEAR-only modifiers — fault PC is
    // plane_count+0x2424, four bytes in, dereferencing portal-wlr's
    // GBM device, which is NULL (its gbm_create_device fails on the
    // Intel renderD128 node in its process; C probes show every
    // advertised format/modifier is healthy on a valid device).
    // Any dmabuf_format event triggers the probe, so ext sessions
    // offer shm only.
    #[test]
    fn session_constraints_offer_shm_only() {
        let offered = session_constraints((1920, 1200), true, Some(DMABUF_FORMAT_XRGB8888));
        assert_eq!((offered.width, offered.height), (1920, 1200));
        assert_eq!(
            offered.dmabuf_format, None,
            "ext sessions must not advertise dmabuf (portal-wlr GBM probe crashes)"
        );

        let rotated = session_constraints((1920, 1200), false, Some(DMABUF_FORMAT_XRGB8888));
        assert_eq!(rotated.dmabuf_format, None, "rotated outputs stay shm-only");

        let none = session_constraints((800, 600), true, None);
        assert_eq!(none.dmabuf_format, None, "no advertised format, no offer");
        assert_eq!((none.width, none.height), (800, 600));
    }

    #[test]
    fn toplevel_phys_size_scales_and_clamps() {
        assert_eq!(toplevel_phys_size(640, 360, 1.25), (800, 450));
        assert_eq!(toplevel_phys_size(640, 360, 1.0), (640, 360));
        assert_eq!(toplevel_phys_size(1, 1, 0.1), (1, 1), "never zero-sized");
        assert_eq!(toplevel_phys_size(0, 100, 1.0), (1, 100));
    }

    // A window resized mid-share keeps its announced buffer_size
    // frozen in the source record; executing at the new size against
    // the old buffer fails shm outright and crops dmabuf. The capture
    // must refresh constraints (and fail buffer_constraints) instead.
    #[test]
    fn toplevel_capture_decision_refreshes_on_resize() {
        use super::ToplevelCaptureDecision::{Proceed, RefreshConstraints, Stopped};
        assert_eq!(
            toplevel_capture_decision((800, 600), Some((800, 600))),
            Proceed,
            "unchanged size captures normally"
        );
        assert_eq!(
            toplevel_capture_decision((800, 600), Some((1024, 600))),
            RefreshConstraints,
            "wider window must re-announce buffer_size"
        );
        assert_eq!(
            toplevel_capture_decision((800, 600), Some((800, 500))),
            RefreshConstraints,
            "shorter window must re-announce buffer_size"
        );
        assert_eq!(
            toplevel_capture_decision((800, 600), None),
            Stopped,
            "closed window stops the share"
        );
    }

    #[test]
    fn damage_buffers_valid_checks_bounds() {
        assert!(damage_buffers_valid(&[], 100, 100), "no damage is valid");
        assert!(damage_buffers_valid(&[(0, 0, 100, 100)], 100, 100));
        assert!(damage_buffers_valid(&[(10, 10, 50, 50)], 100, 100));
        assert!(
            !damage_buffers_valid(&[(-1, 0, 10, 10)], 100, 100),
            "negative origin"
        );
        assert!(
            !damage_buffers_valid(&[(90, 0, 20, 10)], 100, 100),
            "rect past the right edge"
        );
        assert!(
            !damage_buffers_valid(&[(0, 0, 0, 10)], 100, 100),
            "zero-width rect"
        );
        assert!(
            !damage_buffers_valid(&[(0, 95, 10, 10)], 100, 100),
            "rect past the bottom edge"
        );
    }
}
