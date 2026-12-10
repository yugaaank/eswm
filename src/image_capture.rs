//! Ext image-copy-capture (`ext_image_copy_capture_manager_v1` +
//! `ext_image_capture_source_v1` source managers) — per-window and
//! per-output capture sessions for portal screen sharing (e27).
//!
//! smithay 0.7 ships no image-capture state, so the protocol is
//! hand-rolled here from the `wayland-protocols` staging bindings,
//! mirroring `src/screen_capture.rs`. Execution (drawing into
//! client buffers) lives in the udev render hook.

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_constraints_offer_dmabuf_only_when_normal() {
        let offered = session_constraints((1920, 1200), true, Some(DMABUF_FORMAT_XRGB8888));
        assert_eq!((offered.width, offered.height), (1920, 1200));
        assert_eq!(offered.dmabuf_format, Some(DMABUF_FORMAT_XRGB8888));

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
