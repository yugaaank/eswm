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

/// Evaluate a CSS/Hyprland cubic-bezier curve `(p1x, p1y, p2x, p2y)` at
/// normalized time `t` in `[0, 1]`. Uses Newton-Raphson with bisection
/// fallback for `x(u) = t`, then returns `y(u)`.
pub fn cubic_bezier(p1x: f32, p1y: f32, p2x: f32, p2y: f32, t: f32) -> f32 {
    let t = linear(t);
    if t <= 0.0 {
        return 0.0;
    }
    if t >= 1.0 {
        return 1.0;
    }
    let sample_x = |u: f32| -> f32 {
        let inv = 1.0 - u;
        3.0 * inv * inv * u * p1x + 3.0 * inv * u * u * p2x + u * u * u
    };
    let sample_dx = |u: f32| -> f32 {
        let inv = 1.0 - u;
        3.0 * inv * inv * p1x + 6.0 * inv * u * (p2x - p1x) + 3.0 * u * u * (1.0 - p2x)
    };
    let sample_y = |u: f32| -> f32 {
        let inv = 1.0 - u;
        3.0 * inv * inv * u * p1y + 3.0 * inv * u * u * p2y + u * u * u
    };

    let mut lo = 0.0_f32;
    let mut hi = 1.0_f32;
    let mut u = t;
    for _ in 0..8 {
        let x = sample_x(u) - t;
        if x.abs() < 1e-5 {
            return sample_y(u);
        }
        if x < 0.0 {
            lo = u;
        } else {
            hi = u;
        }
        let dx = sample_dx(u);
        if dx.abs() > 1e-5 {
            let next = u - x / dx;
            if next > lo && next < hi {
                u = next;
                continue;
            }
        }
        u = 0.5 * (lo + hi);
    }
    sample_y(u)
}

/// Hyprland `easeOutQuint`: bezier `(0.23, 1, 0.32, 1)`.
pub fn ease_out_quint(t: f32) -> f32 {
    cubic_bezier(0.23, 1.0, 0.32, 1.0, t)
}

/// Hyprland `almostLinear`: bezier `(0.5, 0.5, 0.75, 1)`.
pub fn almost_linear(t: f32) -> f32 {
    cubic_bezier(0.5, 0.5, 0.75, 1.0, t)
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

    /// Restart toward `to` starting from the value currently on screen at `now`.
    pub fn restart_to(&mut self, to: T, now: Instant) {
        let current = self.value_at(now);
        self.restart_from(current, to, now);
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

/// How a presence transition is painted. Open/close use a fade plus a slight
/// scale; minimize/restore slide the whole window vertically past the output
/// edge, the way Windows moves a minimized window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresenceKind {
    Fade,
    SlideDown,
}

/// A live presence state on one window: which way it is going, how it is
/// painted and when it started. Kept beside the window so the transition is
/// render-only and never changes client geometry or input.
#[derive(Clone, Copy, Debug)]
pub struct PresenceMotion {
    pub direction: Presence,
    pub kind: PresenceKind,
    pub start: Instant,
}

impl PresenceMotion {
    pub fn new(direction: Presence, start: Instant) -> Self {
        Self {
            direction,
            kind: PresenceKind::Fade,
            start,
        }
    }

    /// A minimize/restore motion: vertical slide, no fade and no scale.
    pub fn new_slide(direction: Presence, start: Instant) -> Self {
        Self {
            direction,
            kind: PresenceKind::SlideDown,
            start,
        }
    }

    pub fn progress_at(&self, now: Instant) -> f32 {
        progress(self.start, now)
    }

    pub fn is_done(&self, now: Instant) -> bool {
        self.progress_at(now) >= 1.0
    }

    pub fn alpha_at(&self, now: Instant) -> f32 {
        match self.kind {
            PresenceKind::Fade => presence_alpha(self.direction, self.progress_at(now)),
            PresenceKind::SlideDown => 1.0,
        }
    }

    pub fn scale_at(&self, now: Instant) -> f32 {
        match self.kind {
            PresenceKind::Fade => presence_scale(self.direction, self.progress_at(now)),
            PresenceKind::SlideDown => slide_scale(self.direction, self.progress_at(now)),
        }
    }

    /// Vertical offset in pixels at `now`. A closing slide moves from rest to
    /// `travel` (down, below the output); an opening slide moves from
    /// `travel` back to rest. Fade motions never move. Negative travel is
    /// treated as zero so a poisoned geometry cannot pull a window upward.
    pub fn offset_at(&self, now: Instant, travel: i32) -> i32 {
        if self.kind == PresenceKind::Fade {
            return 0;
        }
        let travel = travel.max(0);
        let p = ease_out_quint(self.progress_at(now));
        match self.direction {
            Presence::Closing => lerp_i32_clamped(0, travel, p),
            Presence::Opening => lerp_i32_clamped(travel, 0, p),
        }
    }
}

/// Alpha for a presence transition at `progress`: opening fades in, closing
/// fades out using Hyprland's `almostLinear` curve.
pub fn presence_alpha(transition: Presence, progress: f32) -> f32 {
    let p = almost_linear(progress);
    match transition {
        Presence::Opening => lerp_f32(0.0, 1.0, p),
        Presence::Closing => lerp_f32(1.0, 0.0, p),
    }
}

/// Scale for a presence transition at `progress`: Hyprland `popin 87%`
/// (`0.87` at the visual endpoint, `1.0` when complete).
pub fn presence_scale(transition: Presence, progress: f32) -> f32 {
    match transition {
        Presence::Opening => lerp_f32(0.87, 1.0, ease_out_quint(progress)),
        Presence::Closing => lerp_f32(1.0, 0.87, linear(progress)),
    }
}

/// How small a minimized window gets before it is dropped: a thumbnail of the
/// frame, not a vanishing point. Hard-coded for the first pass, like the
/// duration; Lua settings come later.
pub const SLIDE_MIN_SCALE: f32 = 0.2;

/// Scale for a minimize/restore slide at `progress`. A closing window shrinks
/// from full size to `SLIDE_MIN_SCALE` while it falls; restoring grows back.
/// It shares the offset's eased clock so size and position move together.
pub fn slide_scale(transition: Presence, progress: f32) -> f32 {
    let p = ease_out_quint(progress);
    match transition {
        Presence::Closing => lerp_f32(1.0, SLIDE_MIN_SCALE, p),
        Presence::Opening => lerp_f32(SLIDE_MIN_SCALE, 1.0, p),
    }
}

/// Signed direction for a workspace switch: `+1` for forward, `-1` for
/// backward. Wraparound picks the shorter signed path around `total`.
pub fn workspace_direction(from: usize, to: usize, total: usize) -> i32 {
    if from == to || total <= 1 {
        return 1;
    }
    if to > from {
        if to - from > total / 2 { -1 } else { 1 }
    } else if from - to > total / 2 {
        1
    } else {
        -1
    }
}

/// Outgoing and incoming horizontal pixel offsets `(outgoing_dx, incoming_dx)`
/// for a workspace switch in `direction` (`+1` forward, `-1` backward).
pub fn workspace_offsets(direction: i32, output_width: i32, progress: f32) -> (i32, i32) {
    let dir = if direction < 0 { -1 } else { 1 };
    let width = output_width.max(0);
    let p = almost_linear(progress);
    let outgoing = lerp_i32_clamped(0, -dir * width, p);
    let incoming = lerp_i32_clamped(dir * width, 0, p);
    (outgoing, incoming)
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
        assert!((presence_alpha(Presence::Opening, 0.5) - 0.5).abs() < 0.1);
        assert_eq!(presence_alpha(Presence::Opening, 1.0), 1.0);
        assert_eq!(presence_alpha(Presence::Closing, 0.0), 1.0);
        assert!((presence_alpha(Presence::Closing, 0.5) - 0.5).abs() < 0.1);
        assert_eq!(presence_alpha(Presence::Closing, 1.0), 0.0);

        assert_eq!(presence_scale(Presence::Opening, 0.0), 0.87);
        assert!(presence_scale(Presence::Opening, 0.5) > 0.935);
        assert_eq!(presence_scale(Presence::Opening, 1.0), 1.0);
        assert_eq!(presence_scale(Presence::Closing, 0.0), 1.0);
        assert!((presence_scale(Presence::Closing, 0.5) - 0.935).abs() < 0.000_001);
        assert_eq!(presence_scale(Presence::Closing, 1.0), 0.87);
    }

    #[test]
    fn slide_presence_offset_endpoints() {
        let start = Instant::now();
        let half = start + anim_duration() / 2;
        let full = start + anim_duration();
        let travel = 1080;

        let closing = PresenceMotion::new_slide(Presence::Closing, start);
        assert_eq!(closing.kind, PresenceKind::SlideDown);
        assert_eq!(closing.offset_at(start, travel), 0);
        assert!(closing.offset_at(half, travel) > 0);
        assert!(closing.offset_at(half, travel) < travel);
        assert_eq!(closing.offset_at(full, travel), travel);
        assert_eq!(closing.alpha_at(half), 1.0, "a slide moves, it does not fade");
        assert_eq!(closing.scale_at(start), 1.0, "a dropping window starts full size");
        assert!(
            closing.scale_at(half) < 1.0,
            "a dropping window shrinks as it goes down"
        );
        assert!(closing.scale_at(half) > 0.2);
        assert!((closing.scale_at(full) - 0.2).abs() < 1e-6, "it ends as a small remainder");

        let opening = PresenceMotion::new_slide(Presence::Opening, start);
        assert_eq!(opening.offset_at(start, travel), travel);
        assert!(opening.offset_at(half, travel) < travel);
        assert!(opening.offset_at(half, travel) > 0);
        assert_eq!(opening.offset_at(full, travel), 0);
        assert!((opening.scale_at(start) - 0.2).abs() < 1e-6, "restoring grows back from small");
        assert!(opening.scale_at(half) > 0.2 && opening.scale_at(half) < 1.0);
        assert!((opening.scale_at(full) - 1.0).abs() < 1e-6);

        let fade = PresenceMotion::new(Presence::Closing, start);
        assert_eq!(fade.kind, PresenceKind::Fade);
        assert_eq!(fade.offset_at(half, travel), 0, "fade does not slide");

        assert_eq!(
            PresenceMotion::new_slide(Presence::Closing, start).offset_at(full, -50),
            0,
            "a negative travel cannot push a window upward"
        );
    }

    #[test]
    fn animated_element_transform() {
        let rect = Rect {
            x: 100,
            y: 50,
            width: 200,
            height: 100,
        };

        let opening_mid = animated_transform(rect, 0.5, 0.95);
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
                x: 113,
                y: 57,
                width: 174,
                height: 87
            }
        );

        let done = animated_transform(rect, 1.0, 1.0);
        assert_eq!(done.visual_rect, rect);
        assert_eq!(done.damage_rect, rect);

        let clamped = animated_transform(rect, f32::NAN, f32::INFINITY);
        assert_eq!(clamped.alpha, 0.0);
        assert_eq!(clamped.scale, 1.0);
    }

    #[test]
    fn rect_lerp_midflight_and_restart() {
        let start = Instant::now();
        let half = start + anim_duration() / 2;
        let full = start + anim_duration();

        let from = Rect {
            x: 0,
            y: 0,
            width: 400,
            height: 300,
        };
        let to = Rect {
            x: 100,
            y: 50,
            width: 800,
            height: 600,
        };
        let mut anim = Animation::new(from, to, start);

        assert_eq!(anim.value_at(start), from);
        assert_eq!(
            anim.value_at(half),
            Rect {
                x: 50,
                y: 25,
                width: 600,
                height: 450,
            }
        );
        assert_eq!(anim.value_at(full), to);
        assert!(anim.is_done(full));

        // Restart mid-flight toward a third rect; must start from the current
        // visual rect rather than rewinding to `from`.
        let mid = start + Duration::from_millis(50);
        let mid_rect = anim.value_at(mid);
        let third = Rect {
            x: 200,
            y: 100,
            width: 1000,
            height: 700,
        };
        anim.restart_to(third, mid);
        assert_eq!(anim.from, mid_rect);
        assert_eq!(anim.value_at(mid), mid_rect);
        assert!(!anim.is_done(mid + anim_duration() / 2));
        assert_eq!(anim.value_at(mid + anim_duration()), third);
    }

    #[test]
    fn workspace_offset_direction_and_wrap() {
        // Forward: 0 -> 1 on 4 workspaces
        assert_eq!(workspace_direction(0, 1, 4), 1);
        // Backward: 2 -> 1 on 4 workspaces
        assert_eq!(workspace_direction(2, 1, 4), -1);
        // Wrap forward: 3 -> 0 on 4 workspaces
        assert_eq!(workspace_direction(3, 0, 4), 1);
        // Wrap backward: 0 -> 3 on 4 workspaces
        assert_eq!(workspace_direction(0, 3, 4), -1);

        let start = Instant::now();
        let half = start + anim_duration() / 2;
        let full = start + anim_duration();

        // Forward over 1000px width: outgoing 0 -> -1000, incoming +1000 -> 0
        assert_eq!(workspace_offsets(1, 1000, progress(start, start)), (0, 1000));
        let (out_mid, in_mid) = workspace_offsets(1, 1000, progress(start, half));
        assert!(out_mid < -500 && out_mid > -1000);
        assert!(in_mid > 0 && in_mid < 500);
        assert_eq!(workspace_offsets(1, 1000, progress(start, full)), (-1000, 0));

        // Backward over 1000px width: outgoing 0 -> +1000, incoming -1000 -> 0
        assert_eq!(workspace_offsets(-1, 1000, progress(start, start)), (0, -1000));
        let (out_back, in_back) = workspace_offsets(-1, 1000, progress(start, half));
        assert!(out_back > 500 && out_back < 1000);
        assert!(in_back < 0 && in_back > -500);
        assert_eq!(workspace_offsets(-1, 1000, progress(start, full)), (1000, 0));
    }
}