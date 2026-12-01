// Fixed animation clock and interpolation helpers for e15. One duration keeps
// open/close, geometry and workspace transitions on the same visual beat.
// The interpolation helpers are called by later e15 renderer work; until then
// the allowance keeps a shared API from looking like dead weight.
#![allow(dead_code)]

use std::time::{Duration, Instant};

use crate::wm::Rect;

/// Fixed first-pass animation duration in milliseconds. No Lua or JSON config
/// exists on purpose; this pass proves the shape before adding settings.
pub const ANIM_DURATION_MS: u64 = 150;

/// The fixed animation duration as a `Duration`.
pub fn anim_duration() -> Duration {
    Duration::from_millis(ANIM_DURATION_MS)
}

/// Clamp a normalized progress value into [0, 1]. Non-finite values fall back
/// to 0 so a poisoned clock can never extrapolate a rect into hyperspace.
pub fn linear(progress: f32) -> f32 {
    if progress.is_finite() {
        progress.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Progress from `start` to `now` over the fixed duration. A `now` before
/// `start` is a clock mismatch, not a negative animation, so it reads as 0.
pub fn progress(start: Instant, now: Instant) -> f32 {
    let elapsed = now.saturating_duration_since(start);
    linear(elapsed.as_secs_f32() * 1000.0 / ANIM_DURATION_MS as f32)
}

/// Linear interpolation between two `f32` values.
pub fn lerp_f32(from: f32, to: f32, progress: f32) -> f32 {
    from + (to - from) * linear(progress)
}

/// Linear interpolation between two `i32` values with deterministic rounding.
/// The final f64 clamp keeps a saturated astronomical rect inside `i32`
/// before the cast, instead of wrapping to a small negative geometry.
pub fn lerp_i32_clamped(from: i32, to: i32, progress: f32) -> i32 {
    let from = from as f64;
    let to = to as f64;
    let value = from + (to - from) * linear(progress) as f64;
    value.round().clamp(i32::MIN as f64, i32::MAX as f64) as i32
}

/// Linear interpolation between two rectangles. X/Y use signed values; sizes
/// stay non-negative so an inverted mid-flight rect cannot invert the frame.
pub fn lerp_rect(from: Rect, to: Rect, progress: f32) -> Rect {
    Rect {
        x: lerp_i32_clamped(from.x, to.x, progress),
        y: lerp_i32_clamped(from.y, to.y, progress),
        width: lerp_i32_clamped(from.width as i32, to.width as i32, progress).max(0) as u32,
        height: lerp_i32_clamped(from.height as i32, to.height as i32, progress).max(0) as u32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linear_progress_endpoints() {
        assert_eq!(ANIM_DURATION_MS, 150);

        let start = Instant::now();
        let half = start + anim_duration() / 2;
        let full = start + anim_duration();
        let expired = full + Duration::from_secs(1);

        assert_eq!(linear(-1.0), 0.0);
        assert_eq!(linear(0.5), 0.5);
        assert_eq!(linear(2.0), 1.0);

        assert_eq!(progress(start, start), 0.0);
        assert_eq!(progress(start, half), 0.5);
        assert_eq!(progress(start, full), 1.0);
        assert_eq!(progress(start, expired), 1.0);
    }

    #[test]
    fn animation_restart_uses_current_value() {
        let start = Instant::now();
        let mut anim = Animation::new(0.0, 10.0, start);
        let mid = start + Duration::from_millis(50);
        let mid_value = anim.value_at(mid);

        anim.restart_from(mid_value, 20.0, mid);
        let later = mid + anim_duration() / 2;

        assert!(!anim.is_done(later));
        assert!((anim.value_at(later) - 11.666_667).abs() < 0.001);
        assert!(anim.is_done(later + anim_duration()));
        assert_eq!(anim.value_at(later + anim_duration()), 20.0);
    }
}