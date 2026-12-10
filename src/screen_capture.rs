//! Wlr screencopy (`zwlr_screencopy_manager_v1`) — capture negotiation
//! and frame lifecycle (e25s01, shm frames).
//!
//! smithay 0.7 ships no screencopy handler, so the protocol is
//! implemented here from the `wayland-protocols-wlr` bindings,
//! mirroring the e17 foreign-toplevel shape (manager global, one
//! frame resource per capture, inert after destroy). Capture
//! *execution* — drawing the scanout element list into the client
//! buffer — lives in the udev render hook; this module owns
//! negotiation math, the pending queue, and protocol events.
//! Technique reference: Hyprland screenshare (research doc in
//! specs/tech-architecture/SCREEN-CAPTURE-HYPRLAND-RESEARCH.md).

use std::time::{SystemTime, UNIX_EPOCH};

use wayland_server::{
    backend::{ClientId, GlobalId},
    protocol::{wl_buffer::WlBuffer, wl_output::WlOutput},
    Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
};
use wayland_protocols_wlr::screencopy::v1::server::{
    zwlr_screencopy_frame_v1::{self as frame_proto, ZwlrScreencopyFrameV1},
    zwlr_screencopy_manager_v1::{self as manager_proto, ZwlrScreencopyManagerV1},
};

/// Version advertised to clients (protocol is at v3; shm-only
/// negotiation in s01 finishes with `buffer_done`, dmabuf lands in s02).
pub const SCREENCOPY_VERSION: u32 = 3;

/// The dmabuf format announced for full-output captures
/// (DRM_FORMAT_XRGB8888, "XR24"): universally importable by GLES clients.
pub const DMABUF_FORMAT_XRGB8888: u32 = 0x3432_5258;

/// Pending captures per output before new frames answer `failed`.
/// A recording client holds one in flight; four leaves room for a
/// screenshot on top without letting a stuck client queue forever.
pub const MAX_PENDING_PER_OUTPUT: usize = 4;

pub fn pending_slot_available(pending_for_output: usize) -> bool {
    pending_for_output < MAX_PENDING_PER_OUTPUT
}

/// Everything negotiation needs to know about an output, resolved
/// by the handler (smithay `Output` in production, fixed in tests).
#[derive(Clone, Debug, PartialEq)]
pub struct CaptureOutputInfo {
    pub name: String,
    pub mode_size: (u32, u32),
    pub scale: f64,
    pub transform_normal: bool,
    /// Dmabuf format this output can announce, if any.
    pub dmabuf_format: Option<u32>,
}

/// The dmabuf format to advertise for this capture, if any:
/// full-output captures on normal-transform outputs only —
/// region captures stay shm in s02.
pub fn dmabuf_format_for(
    info: &CaptureOutputInfo,
    region: Option<ScreencopyRegion>,
) -> Option<u32> {
    if region.is_some() || !info.transform_normal {
        return None;
    }
    info.dmabuf_format
}

/// A `capture_output_region` request, in output logical coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScreencopyRegion {
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
}

/// The announced client buffer geometry for one capture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CaptureGeometry {
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    /// Physical origin inside the full output (readback crop).
    pub phys_x: u32,
    pub phys_y: u32,
}

/// Negotiate buffer geometry for a capture. `None` means the frame
/// must answer `failed`: rotated output (v1 limitation), a
/// zero/negative/out-of-bounds region, or a degenerate mode.
pub fn capture_geometry(
    info: &CaptureOutputInfo,
    region: Option<ScreencopyRegion>,
) -> Option<CaptureGeometry> {
    if !info.transform_normal
        || info.mode_size.0 == 0
        || info.mode_size.1 == 0
        || info.scale <= 0.0
        || !info.scale.is_finite()
    {
        return None;
    }
    let (mode_w, mode_h) = info.mode_size;
    let (phys_x, phys_y, width, height) = match region {
        None => (0, 0, mode_w, mode_h),
        Some(r) => {
            if r.w == 0 || r.h == 0 || r.x < 0 || r.y < 0 {
                return None;
            }
            let phys_x = (r.x as f64 * info.scale).round() as i64;
            let phys_y = (r.y as f64 * info.scale).round() as i64;
            let width = ((r.w as f64 * info.scale).round() as i64).max(1);
            let height = ((r.h as f64 * info.scale).round() as i64).max(1);
            if phys_x + width > mode_w as i64 || phys_y + height > mode_h as i64 {
                return None;
            }
            (phys_x as u32, phys_y as u32, width as u32, height as u32)
        }
    };
    Some(CaptureGeometry {
        width,
        height,
        stride: width * 4,
        phys_x,
        phys_y,
    })
}

/// The v1 damage set: the whole buffer. (Tracker-accurate damage
/// is e25s03 polish; Hyprland ships the same approximation today.)
pub fn full_frame_damage(width: u32, height: u32) -> (u32, u32, u32, u32) {
    (0, 0, width, height)
}

/// Global user data marker (mirrors the foreign-toplevel pattern).
pub struct ScreencopyGlobalData;

/// Per-frame user data: which capture record this resource speaks for.
pub struct FrameData {
    pub id: u64,
}

#[derive(Debug)]
enum FrameStatus {
    AwaitingCopy,
    Ready { buffer: WlBuffer, with_damage: bool },
}

struct FrameRecord {
    id: u64,
    frame: ZwlrScreencopyFrameV1,
    output_name: String,
    mode_size: (u32, u32),
    geometry: CaptureGeometry,
    dmabuf_format: Option<u32>,
    overlay_cursor: bool,
    status: FrameStatus,
}

/// One capture handed to the render hook for execution.
pub struct PendingCapture {
    pub frame: ZwlrScreencopyFrameV1,
    /// Full output physical size (offscreen target size).
    pub mode_size: (u32, u32),
    pub geometry: CaptureGeometry,
    /// Announced dmabuf format (drm fourcc), if one was offered.
    pub dmabuf_format: Option<u32>,
    pub overlay_cursor: bool,
    pub with_damage: bool,
    pub buffer: WlBuffer,
}

/// Manager instances plus live frame records.
pub struct ScreencopyState {
    #[allow(dead_code)]
    global: GlobalId,
    #[allow(dead_code)]
    dh: DisplayHandle,
    instances: Vec<ZwlrScreencopyManagerV1>,
    frames: Vec<FrameRecord>,
    next_id: u64,
}

pub trait ScreencopyHandler:
    GlobalDispatch<ZwlrScreencopyManagerV1, ScreencopyGlobalData>
    + Dispatch<ZwlrScreencopyManagerV1, ()>
    + Dispatch<ZwlrScreencopyFrameV1, FrameData>
    + 'static
{
    fn screencopy_state(&mut self) -> &mut ScreencopyState;
    fn screencopy_output_info(&self, output: &WlOutput) -> Option<CaptureOutputInfo>;
}

impl ScreencopyState {
    pub fn new<D: ScreencopyHandler>(dh: &DisplayHandle) -> Self {
        let global = dh.create_global::<D, ZwlrScreencopyManagerV1, _>(
            SCREENCOPY_VERSION,
            ScreencopyGlobalData,
        );
        Self {
            global,
            dh: dh.clone(),
            instances: Vec::new(),
            frames: Vec::new(),
            next_id: 1,
        }
    }

    fn pending_count(&self, output_name: &str) -> usize {
        self.frames
            .iter()
            .filter(|f| f.output_name == output_name)
            .count()
    }

    fn remove_frame(&mut self, id: u64) {
        self.frames.retain(|f| f.id != id);
    }

    /// Take every copy-ready capture for `output_name` out of the
    /// queue (called from the render hook when this output draws).
    pub fn take_ready_for_output(&mut self, output_name: &str) -> Vec<PendingCapture> {
        let mut ready = Vec::new();
        let mut keep = Vec::with_capacity(self.frames.len());
        for record in self.frames.drain(..) {
            let matches = record.output_name == output_name
                && matches!(record.status, FrameStatus::Ready { .. });
            if matches {
                let FrameStatus::Ready { buffer, with_damage } = record.status else {
                    unreachable!();
                };
                ready.push(PendingCapture {
                    frame: record.frame,
                    mode_size: record.mode_size,
                    geometry: record.geometry,
                    dmabuf_format: record.dmabuf_format,
                    overlay_cursor: record.overlay_cursor,
                    with_damage,
                    buffer,
                });
            } else {
                keep.push(record);
            }
        }
        self.frames = keep;
        ready
    }
}

/// Protocol flags type re-exported for the render hook.
pub type CaptureFlags = frame_proto::Flags;

/// Protocol `flags` for an executed capture: Y-invert only when
/// the target buffer's memory is y-inverted (dmabuf path).
pub fn capture_flags(y_inverted: bool) -> frame_proto::Flags {
    if y_inverted {
        frame_proto::Flags::from_bits_truncate(1)
    } else {
        frame_proto::Flags::empty()
    }
}

/// `flags` + optional full-frame `damage` + `ready` for an executed
/// capture. Caller guarantees the pixels are in the buffer.
pub fn complete_capture(
    capture: &PendingCapture,
    timestamp: SystemTime,
    flags: frame_proto::Flags,
) {
    capture.frame.flags(flags);
    if capture.with_damage {
        let (x, y, w, h) = full_frame_damage(capture.geometry.width, capture.geometry.height);
        capture.frame.damage(x, y, w, h);
    }
    let dur = timestamp
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let sec = dur.as_secs();
    capture
        .frame
        .ready((sec >> 32) as u32, sec as u32, dur.subsec_nanos());
}

/// Answer `failed` on a capture the render hook could not execute.
pub fn fail_capture(capture: &PendingCapture) {
    capture.frame.failed();
}

fn handle_capture<D: ScreencopyHandler>(
    state: &mut D,
    data_init: &mut DataInit<'_, D>,
    frame: New<ZwlrScreencopyFrameV1>,
    output: &WlOutput,
    region: Option<ScreencopyRegion>,
    overlay_cursor: bool,
) {
    let info = state.screencopy_output_info(output);
    let geometry = info.as_ref().and_then(|i| capture_geometry(i, region));
    let dmabuf_offer = info.as_ref().and_then(|i| dmabuf_format_for(i, region));
    let ss = state.screencopy_state();
    let id = ss.next_id;
    ss.next_id += 1;
    let frame_res = data_init.init(frame, FrameData { id });
    let refused = match (&info, &geometry) {
        (Some(i), Some(_)) => !pending_slot_available(ss.pending_count(&i.name)),
        _ => true,
    };
    if refused {
        frame_res.failed();
        return;
    }
    let info = info.expect("geometry resolved");
    let geometry = geometry.expect("geometry resolved");
    frame_res.buffer(
        wayland_server::protocol::wl_shm::Format::Argb8888,
        geometry.width,
        geometry.height,
        geometry.stride,
    );
    if frame_res.version() >= 3 {
        if let Some(format) = dmabuf_offer {
            frame_res.linux_dmabuf(format, geometry.width, geometry.height);
        }
        frame_res.buffer_done();
    }
    ss.frames.push(FrameRecord {
        id,
        frame: frame_res,
        output_name: info.name,
        mode_size: info.mode_size,
        geometry,
        dmabuf_format: dmabuf_offer,
        overlay_cursor,
        status: FrameStatus::AwaitingCopy,
    });
}

impl<D: ScreencopyHandler>
    GlobalDispatch<ZwlrScreencopyManagerV1, ScreencopyGlobalData, D> for ScreencopyState
{
    fn bind(
        state: &mut D,
        _dh: &DisplayHandle,
        _client: &Client,
        resource: New<ZwlrScreencopyManagerV1>,
        _global_data: &ScreencopyGlobalData,
        data_init: &mut DataInit<'_, D>,
    ) {
        let instance = data_init.init(resource, ());
        let ss = state.screencopy_state();
        ss.instances.retain(|held| held.is_alive());
        ss.instances.push(instance);
    }
}

impl<D: ScreencopyHandler> Dispatch<ZwlrScreencopyManagerV1, (), D> for ScreencopyState {
    fn request(
        state: &mut D,
        _client: &Client,
        _manager: &ZwlrScreencopyManagerV1,
        request: manager_proto::Request,
        _data: &(),
        _dh: &DisplayHandle,
        data_init: &mut DataInit<'_, D>,
    ) {
        match request {
            manager_proto::Request::CaptureOutput {
                overlay_cursor,
                output,
                frame,
            } => handle_capture(state, data_init, frame, &output, None, overlay_cursor != 0),
            manager_proto::Request::CaptureOutputRegion {
                overlay_cursor,
                output,
                x,
                y,
                width,
                height,
                frame,
            } => handle_capture(
                state,
                data_init,
                frame,
                &output,
                Some(ScreencopyRegion {
                    x,
                    y,
                    w: width.max(0) as u32,
                    h: height.max(0) as u32,
                }),
                overlay_cursor != 0,
            ),
            manager_proto::Request::Destroy => {}
            _ => {}
        }
    }

    fn destroyed(
        state: &mut D,
        _client: ClientId,
        resource: &ZwlrScreencopyManagerV1,
        _data: &(),
    ) {
        state
            .screencopy_state()
            .instances
            .retain(|instance| instance != resource);
    }
}

impl<D: ScreencopyHandler> Dispatch<ZwlrScreencopyFrameV1, FrameData, D> for ScreencopyState {
    fn request(
        state: &mut D,
        _client: &Client,
        frame: &ZwlrScreencopyFrameV1,
        request: frame_proto::Request,
        data: &FrameData,
        _dh: &DisplayHandle,
        _data_init: &mut DataInit<'_, D>,
    ) {
        let ss = state.screencopy_state();
        match request {
            frame_proto::Request::Copy { buffer } => {
                attach_buffer(ss, frame, data.id, buffer, false);
            }
            frame_proto::Request::CopyWithDamage { buffer, .. } => {
                attach_buffer(ss, frame, data.id, buffer, true);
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
        _resource: &ZwlrScreencopyFrameV1,
        data: &FrameData,
    ) {
        state.screencopy_state().remove_frame(data.id);
    }
}

fn attach_buffer(
    ss: &mut ScreencopyState,
    frame: &ZwlrScreencopyFrameV1,
    id: u64,
    buffer: WlBuffer,
    with_damage: bool,
) {
    match ss.frames.iter_mut().find(|f| f.id == id) {
        Some(record) if matches!(record.status, FrameStatus::AwaitingCopy) => {
            record.status = FrameStatus::Ready {
                buffer,
                with_damage,
            };
        }
        _ => frame.failed(),
    }
}

/// Copy captured rows into a client shm buffer slice, top-down:
/// readback row 0 lands in destination row 0 (grim-proven against
/// the pre-flipped FBO render; reversing here double-flips).
pub fn copy_capture_rows(
    dst: &mut [u8],
    dst_offset: usize,
    dst_stride: usize,
    src: &[u8],
    width: u32,
    height: u32,
) -> Result<(), String> {
    let row_bytes = (width as usize)
        .checked_mul(4)
        .ok_or_else(|| "capture row overflow".to_string())?;
    let height = height as usize;
    if row_bytes == 0 || height == 0 {
        return Err("zero-size capture".to_string());
    }
    if dst_stride < row_bytes {
        return Err(format!(
            "stride {dst_stride} smaller than row {row_bytes}"
        ));
    }
    let src_needed = row_bytes
        .checked_mul(height)
        .ok_or_else(|| "capture overflow".to_string())?;
    if src.len() < src_needed {
        return Err(format!(
            "source too small: need {src_needed}, have {}",
            src.len()
        ));
    }
    let dst_needed = dst_offset
        .checked_add(dst_stride * (height - 1))
        .and_then(|v| v.checked_add(row_bytes))
        .ok_or_else(|| "capture overflow".to_string())?;
    if dst.len() < dst_needed {
        return Err(format!(
            "destination too small: need {dst_needed}, have {}",
            dst.len()
        ));
    }
    for row in 0..height {
        let s = row * row_bytes;
        let d = dst_offset + row * dst_stride;
        dst[d..d + row_bytes].copy_from_slice(&src[s..s + row_bytes]);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(scale: f64, transform_normal: bool) -> CaptureOutputInfo {
        CaptureOutputInfo {
            name: "eDP-1".to_string(),
            mode_size: (1920, 1200),
            scale,
            transform_normal,
            dmabuf_format: Some(DMABUF_FORMAT_XRGB8888),
        }
    }

    #[test]
    fn dmabuf_offered_only_for_full_normal_captures() {
        assert_eq!(
            dmabuf_format_for(&info(1.0, true), None),
            Some(DMABUF_FORMAT_XRGB8888),
            "full capture on a normal output advertises dmabuf"
        );
        let region = ScreencopyRegion { x: 0, y: 0, w: 100, h: 100 };
        assert_eq!(
            dmabuf_format_for(&info(1.0, true), Some(region)),
            None,
            "region captures stay shm in s02"
        );
        assert_eq!(
            dmabuf_format_for(&info(1.0, false), None),
            None,
            "rotated outputs never advertise dmabuf"
        );
        let mut no_dmabuf = info(1.0, true);
        no_dmabuf.dmabuf_format = None;
        assert_eq!(
            dmabuf_format_for(&no_dmabuf, None),
            None,
            "an output without dmabuf support stays shm-only"
        );
    }

    #[test]
    fn capture_geometry_full_output_tight_stride() {
        let g = capture_geometry(&info(1.0, true), None).expect("full capture");
        assert_eq!((g.width, g.height), (1920, 1200));
        assert_eq!(g.stride, 1920 * 4, "argb8888 tight stride");
        assert_eq!((g.phys_x, g.phys_y), (0, 0));
    }

    #[test]
    fn capture_geometry_region_scales_logical_to_physical() {
        let region = ScreencopyRegion { x: 100, y: 50, w: 640, h: 360 };
        let g = capture_geometry(&info(1.25, true), Some(region)).expect("region capture");
        assert_eq!((g.phys_x, g.phys_y), (125, 63), "logical origin x scale, rounded");
        assert_eq!((g.width, g.height), (800, 450));
        assert_eq!(g.stride, 800 * 4);
    }

    #[test]
    fn capture_geometry_rejects_rotated_and_out_of_bounds() {
        let region = ScreencopyRegion { x: 0, y: 0, w: 100, h: 100 };
        assert!(
            capture_geometry(&info(1.0, false), Some(region)).is_none(),
            "rotated output answers no capture in v1"
        );
        assert!(
            capture_geometry(&info(1.0, false), None).is_none(),
            "rotated full capture too"
        );
        let oob = ScreencopyRegion { x: 1800, y: 0, w: 200, h: 100 };
        assert!(
            capture_geometry(&info(1.0, true), Some(oob)).is_none(),
            "region past the logical right edge"
        );
        let neg = ScreencopyRegion { x: -10, y: 0, w: 100, h: 100 };
        assert!(
            capture_geometry(&info(1.0, true), Some(neg)).is_none(),
            "negative origin"
        );
        let zero = ScreencopyRegion { x: 0, y: 0, w: 0, h: 100 };
        assert!(
            capture_geometry(&info(1.0, true), Some(zero)).is_none(),
            "zero-size region"
        );
    }

    #[test]
    fn pending_cap_refuses_the_fifth_capture() {
        assert!(pending_slot_available(0));
        assert!(pending_slot_available(MAX_PENDING_PER_OUTPUT - 1));
        assert!(
            !pending_slot_available(MAX_PENDING_PER_OUTPUT),
            "a sixth pending capture gets a failed frame, not a queue"
        );
    }

    #[test]
    fn capture_rows_copy_top_down_with_stride_and_offset() {
        // Two rows of 2px (8 bytes), dst stride padded to 12, offset 4.
        let src: Vec<u8> = vec![1, 1, 1, 1, 1, 1, 1, 1, 2, 2, 2, 2, 2, 2, 2, 2];
        let mut dst = vec![0u8; 4 + 12 * 2];
        copy_capture_rows(&mut dst, 4, 12, &src, 2, 2).expect("rows copy");
        assert_eq!(&dst[4..12], &src[0..8], "first source row stays first");
        assert_eq!(&dst[16..24], &src[8..16], "second source row stays second");
        assert_eq!(&dst[0..4], &[0, 0, 0, 0], "offset padding untouched");
        assert_eq!(&dst[12..16], &[0, 0, 0, 0], "stride padding untouched");
    }

    #[test]
    fn capture_rows_reject_short_buffers() {
        let src = vec![0u8; 16];
        let mut dst = vec![0u8; 8];
        assert!(
            copy_capture_rows(&mut dst, 0, 8, &src, 2, 2).is_err(),
            "destination too small"
        );
        let mut big = vec![0u8; 64];
        assert!(
            copy_capture_rows(&mut big, 0, 8, &src[..8], 2, 2).is_err(),
            "source too small"
        );
    }

    #[test]
    fn full_frame_damage_covers_the_buffer() {
        assert_eq!(full_frame_damage(1920, 1200), (0, 0, 1920, 1200));
    }
}
