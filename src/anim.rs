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

/// A value one animation can move between. The trait keeps `Animation` timing
/// in one place instead of duplicating start/progress/restart for f32, rects
/// and later workspace offsets.
pub trait Lerp: Copy {
    fn lerp(self, to: Self, progress: f32) -> Self;
}

impl Lerp for f32 {
    fn lerp(self, to: Self, progress: f32) -> Self {
        lerp_f32(self, to, progress)
    }
}

impl Lerp for Rect {
    fn lerp(self, to: Self, progress: f32) -> Self {
        lerp_rect(self, to, progress)
    }
}

/// One linear animation from `from` to `to`, starting at `start`.
#[derive(Clone, Copy, Debug)]
pub struct Animation<T: Lerp> {
    pub start: Instant,
    pub from: T,
    pub to: T,
}

impl<T: Lerp> Animation<T> {
    pub fn new(from: T, to: T, start: Instant) -> Self {
        Self { start, from, to }
    }

    pub fn progress_at(&self, now: Instant) -> f32 {
        progress(self.start, now)
    }

    pub fn value_at(&self, now: Instant) -> T {
        self.from.lerp(self.to, self.progress_at(now))
    }

    /// True only after the fixed duration has elapsed. An animation that has
    /// not started yet is not done — a clock skew is not a finished transition.
    pub fn is_done(&self, now: Instant) -> bool {
        self.progress_at(now) >= 1.0
    }

    /// Restart toward `to` starting from `from`, which callers pass as the
    /// value currently on screen. This is what stops a second transition from
    /// rewinding to the first transition's source rectangle.
    pub fn restart_from(&mut self, from: T, to: T, now: Instant) {
        self.start = now;
        self.from = from;
        self.to = to;
    }
}

/// Direction of a window presence transition. Opening and closing share one
/// duration but move alpha and scale in opposite directions.
/// The render-only visual and damage rects for one animated element.
#[derive(Clone, Copy, Debug)]
pub struct AnimatedTransform {
    pub visual_rect: Rect,
    pub damage_rect: Rect,
    pub alpha: f32,
    pub scale: f32,
}

/// Damage must cover both the old and new painted rect. A smaller animated
/// frame leaves the un-scaled tail on screen if damage follows only the visual
/// rect, which is exactly how a fade becomes a permanent smear.
fn union_rect(a: Rect, b: Rect) -> Rect {
    if a.width == 0 || a.height == 0 {
        return b;
    }
    if b.width == 0 || b.height == 0 {
        return a;
    }
    let x = a.x.min(b.x);
    let y = a.y.min(b.y);
    let right = a
        .x
        .saturating_add(a.width as i32)
        .max(b.x.saturating_add(b.width as i32));
    let bottom = a
        .y
        .saturating_add(a.height as i32)
        .max(b.y.saturating_add(b.height as i32));
    Rect {
        x,
        y,
        width: right.saturating_sub(x).max(0) as u32,
        height: bottom.saturating_sub(y).max(0) as u32,
    }
}

/// Scale a rect about its center and clamp alpha. Non-finite or non-positive
/// scale is neutral, so a poisoned value cannot collapse a window to zero
/// size or spread it across the output.
pub fn animated_transform(rect: Rect, alpha: f32, scale: f32) -> AnimatedTransform {
    let alpha = linear(alpha);
    let scale = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
    let visual_rect = if scale == 1.0 || rect.width == 0 || rect.height == 0 {
        rect
    } else {
        let width = (rect.width as f64 * scale as f64).round().max(0.0);
        let height = (rect.height as f64 * scale as f64).round().max(0.0);
        let center_x = rect.x as f64 + rect.width as f64 / 2.0;
        let center_y = rect.y as f64 + rect.height as f64 / 2.0;
        Rect {
            x: (center_x - width / 2.0).round() as i32,
            y: (center_y - height / 2.0).round() as i32,
            width: width as u32,
            height: height as u32,
        }
    };
    AnimatedTransform {
        visual_rect,
        damage_rect: union_rect(rect, visual_rect),
        alpha,
        scale,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Presence {
    Opening,
    Closing,
}

/// A live presence state on one window: which way it is going and when it
/// started. Kept beside the window so the transition is render-only and never
/// changes client geometry or input.
#[derive(Clone, Copy, Debug)]
pub struct PresenceMotion {
    pub direction: Presence,
    pub start: Instant,
}

impl PresenceMotion {
    pub fn new(direction: Presence, start: Instant) -> Self {
        Self { direction, start }
    }

    pub fn progress_at(&self, now: Instant) -> f32 {
        progress(self.start, now)
    }

    pub fn is_done(&self, now: Instant) -> bool {
        self.progress_at(now) >= 1.0
    }

    pub fn alpha_at(&self, now: Instant) -> f32 {
        presence_alpha(self.direction, self.progress_at(now))
    }

    pub fn scale_at(&self, now: Instant) -> f32 {
        presence_scale(self.direction, self.progress_at(now))
    }
}

/// Alpha for a presence transition at `progress`: opening fades in, closing
/// fades out. Progress is clamped so a late frame cannot make alpha negative
/// or above 1.
pub fn presence_alpha(transition: Presence, progress: f32) -> f32 {
    match transition {
        Presence::Opening => lerp_f32(0.0, 1.0, progress),
        Presence::Closing => lerp_f32(1.0, 0.0, progress),
    }
}

/// Scale for a presence transition at `progress`. The "slight" scale is 0.90
/// at the visual endpoint and 1.0 once the transition is complete.
pub fn presence_scale(transition: Presence, progress: f32) -> f32 {
    match transition {
        Presence::Opening => lerp_f32(0.9, 1.0, progress),
        Presence::Closing => lerp_f32(1.0, 0.9, progress),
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

    #[test]
    fn open_close_alpha_and_scale() {
        assert_eq!(presence_alpha(Presence::Opening, 0.0), 0.0);
        assert_eq!(presence_alpha(Presence::Opening, 0.5), 0.5);
        assert_eq!(presence_alpha(Presence::Opening, 1.0), 1.0);
        assert_eq!(presence_alpha(Presence::Closing, 0.0), 1.0);
        assert_eq!(presence_alpha(Presence::Closing, 0.5), 0.5);
        assert_eq!(presence_alpha(Presence::Closing, 1.0), 0.0);

        assert_eq!(presence_scale(Presence::Opening, 0.0), 0.9);
        assert!((presence_scale(Presence::Opening, 0.5) - 0.95).abs() < 0.000_001);
        assert_eq!(presence_scale(Presence::Opening, 1.0), 1.0);
        assert_eq!(presence_scale(Presence::Closing, 0.0), 1.0);
        assert!((presence_scale(Presence::Closing, 0.5) - 0.95).abs() < 0.000_001);
        assert_eq!(presence_scale(Presence::Closing, 1.0), 0.9);
    }

    #[test]
    fn animated_element_transform() {
        let rect = Rect {
            x: 100,
            y: 50,
            width: 200,
            height: 100,
        };

        let opening_mid = animated_transform(rect, 0.5, presence_scale(Presence::Opening, 0.5));
        assert_eq!(opening_mid.alpha, 0.5);
        assert_eq!(
            opening_mid.visual_rect,
            Rect {
                x: 105,
                y: 53,
                width: 190,
                height: 95
            }
        );
        assert_eq!(
            opening_mid.damage_rect, rect,
            "damage must cover the old content while scaling"
        );

        let opening_start = animated_transform(rect, 0.0, presence_scale(Presence::Opening, 0.0));
        assert_eq!(opening_start.alpha, 0.0);
        assert_eq!(
            opening_start.visual_rect,
            Rect {
                x: 110,
                y: 55,
                width: 180,
                height: 90
            }
        );

        let done = animated_transform(rect, 1.0, 1.0);
        assert_eq!(done.visual_rect, rect);
        assert_eq!(done.damage_rect, rect);

        let clamped = animated_transform(rect, f32::NAN, f32::INFINITY);
        assert_eq!(clamped.alpha, 0.0);
        assert_eq!(clamped.scale, 1.0);
    }
}