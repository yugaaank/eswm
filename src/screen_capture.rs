//! Wlr screencopy (`zwlr_screencopy_manager_v1`) — capture negotiation.
//!
//! Protocol state machine for e25s01 (shm frames). Capture execution
//! (drawing the scanout element list into the client buffer) lives in
//! the udev render hook; this module owns negotiation math, pending
//! captures, and the frame lifecycle so both are testable without a GPU.

#[cfg(test)]
mod tests {
    use super::*;

    fn info(scale: f64, transform_normal: bool) -> CaptureOutputInfo {
        CaptureOutputInfo {
            name: "eDP-1".to_string(),
            mode_size: (1920, 1200),
            scale,
            transform_normal,
        }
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
    fn full_frame_damage_covers_the_buffer() {
        assert_eq!(full_frame_damage(1920, 1200), (0, 0, 1920, 1200));
    }
}
