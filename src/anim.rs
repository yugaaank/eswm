// Animation clock and interpolation helpers for e15. Durations and pop-in
// scales come from `AnimConfig` (defaults mirror the Hyprland setup in
// ~/.config/hypr/port/hyprland/general.lua + port/tacit/general.lua;
// `es.config { animation = {...} }` overrides them). Motions snapshot the
// duration (and pop-in scale) in force when they start, so a config reload
// mid-flight never changes a transition already on screen.
// The interpolation helpers are called by later e15 renderer work; until then
// the allowance keeps a shared API from looking like dead weight.
#![allow(dead_code)]

use std::sync::{OnceLock, RwLock};
use std::time::{Duration, Instant};

use crate::wm::Rect;

/// Animation durations (ms) and pop-in scales, one entry per Hyprland leaf:
/// `open` = windowsIn/fadeIn (speed 3 -> 1000/3 ms, popin 80%), `move` =
/// windowsMove (tacit speed 3.4 -> 294 ms), `workspace` = workspaces (tacit
/// speed 6 -> 167 ms). Hyprland speed converts as duration_ms = 1000 / speed.
/// `close` departs from the Hyprland windowsOut port (speed 2, popin 90%) at
/// the user's request: a shorter 320 ms pop-out to 80% on the time-reversed
/// expressive curve, mirroring the opening bounce.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AnimConfig {
    pub open_ms: u64,
    pub close_ms: u64,
    pub move_ms: u64,
    pub workspace_ms: u64,
    pub popin_open: f32,
    pub popin_close: f32,
    pub presence_curve: PresenceCurve,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresenceCurve {
    EaseOut,
    EmphasizedDecel,
    Expressive,
}

impl Default for AnimConfig {
    fn default() -> Self {
        Self {
            open_ms: 333,
            close_ms: 320,
            move_ms: 294,
            workspace_ms: 167,
            popin_open: 0.80,
            popin_close: 0.80,
            presence_curve: PresenceCurve::EaseOut,
        }
    }
}

static ANIM_CONFIG: OnceLock<RwLock<AnimConfig>> = OnceLock::new();

fn anim_config_store() -> &'static RwLock<AnimConfig> {
    ANIM_CONFIG.get_or_init(|| RwLock::new(AnimConfig::default()))
}

/// The animation config currently in force. Motions snapshot what they need
/// from it at creation; this is the live value between reloads.
pub fn anim_config() -> AnimConfig {
    *anim_config_store().read().unwrap_or_else(|e| e.into_inner())
}

/// Replace the live animation config (called from `es.config` apply).
pub fn set_anim_config(config: AnimConfig) {
    *anim_config_store().write().unwrap_or_else(|e| e.into_inner()) = config;
}

/// The window-move duration as a `Duration` (geometry/maximize transitions).
pub fn anim_duration() -> Duration {
    Duration::from_millis(anim_config().move_ms)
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

/// Hyprland `emphasizedDecel`: bezier `(0.05, 0.7, 0.1, 1)`. Front-loaded:
/// ~62% of the travel is done by t=0.1, ~95% by t=0.5 — the snappy decel
/// behind windowsIn/fadeIn/windowsMove in the Hyprland setup.
pub fn emphasized_decel(t: f32) -> f32 {
    cubic_bezier(0.05, 0.7, 0.1, 1.0, t)
}

/// Hyprland `menu_decel`: bezier `(0.1, 1, 0, 1)`. Even more front-loaded;
/// drives workspace slides.
pub fn menu_decel(t: f32) -> f32 {
    cubic_bezier(0.1, 1.0, 0.0, 1.0, t)
}

/// Hyprland `expressiveDefaultSpatial` (tacit's `islandOvershoot`):
/// bezier `(0.38, 1.21, 0.22, 1)`. Overshoots past 1.0 mid-flight (peak
/// ~1.014) before settling — a slight bounce when used for pop-in scale.
pub fn expressive_default_spatial(t: f32) -> f32 {
    cubic_bezier(0.38, 1.21, 0.22, 1.0, t)
}

/// Time-reversed `expressive_default_spatial` for closing: starts at 0,
/// dips slightly negative mid-flight (the reverse of the opening overshoot
/// — a closing window swells a touch past full size), then rises to 1 with
/// the shrink/fade accelerating into the exit. No long faint tail.
pub fn expressive_reverse(t: f32) -> f32 {
    1.0 - expressive_default_spatial(1.0 - linear(t))
}

/// Controlled ease-out for window presence motion: slow start, smooth
/// acceleration, gentle settle, no overshoot — the same drawerOpen shape
/// Kit's drawers use, so windows and panels speak one motion language.
pub fn window_presence_ease(t: f32) -> f32 {
    cubic_bezier(0.35, 0.0, 0.35, 1.0, t)
}

fn configured_presence_ease(curve: PresenceCurve, t: f32) -> f32 {
    match curve {
        PresenceCurve::EaseOut => window_presence_ease(t),
        PresenceCurve::EmphasizedDecel => emphasized_decel(t),
        PresenceCurve::Expressive => expressive_default_spatial(t).clamp(0.0, 1.0),
    }
}

/// Convert an eased workspace position back to timeline progress so an
/// interactive touchpad preview can settle from the exact position under the
/// fingers instead of jumping back to the start of the animation.
pub fn inverse_presence_ease(value: f32) -> f32 {
    let target = if value.is_finite() { value.clamp(0.0, 1.0) } else { 0.0 };
    let curve = anim_config().presence_curve;
    let mut lo = 0.0;
    let mut hi = 1.0;
    for _ in 0..18 {
        let mid = (lo + hi) / 2.0;
        if configured_presence_ease(curve, mid) < target {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    (lo + hi) / 2.0
}

/// Progress from `start` to `now` over `duration_ms` milliseconds. A `now`
/// before `start` is a clock mismatch, not a negative animation, so it reads
/// as 0. A zero duration is clamped to 1 ms so progress can never divide by
/// zero into a non-finite value `linear` would read as "not started".
pub fn progress_ms(start: Instant, now: Instant, duration_ms: u64) -> f32 {
    let elapsed = now.saturating_duration_since(start);
    linear(elapsed.as_secs_f32() * 1000.0 / duration_ms.max(1) as f32)
}

/// Progress over the live window-move duration (geometry transitions).
pub fn progress(start: Instant, now: Instant) -> f32 {
    progress_ms(start, now, anim_config().move_ms)
}

/// Interpolation without the [0, 1] clamp `lerp_f32` applies: overshooting
/// curves (pop-in scale) must be allowed past the endpoint. Non-finite
/// progress falls back to `from`.
pub fn lerp_unclamped(from: f32, to: f32, progress: f32) -> f32 {
    let progress = if progress.is_finite() { progress } else { 0.0 };
    from + (to - from) * progress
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

/// One animation from `from` to `to`, starting at `start`, over a duration
/// snapshotted at creation. Values ride `emphasized_decel` (Hyprland's
/// windowsMove curve): most of the travel happens up front, then it settles.
#[derive(Clone, Copy, Debug)]
pub struct Animation<T: Lerp> {
    pub start: Instant,
    pub from: T,
    pub to: T,
    pub duration_ms: u64,
}

impl<T: Lerp> Animation<T> {
    pub fn new(from: T, to: T, start: Instant) -> Self {
        Self::with_duration(from, to, start, anim_config().move_ms)
    }

    pub fn with_duration(from: T, to: T, start: Instant, duration_ms: u64) -> Self {
        Self {
            start,
            from,
            to,
            duration_ms,
        }
    }

    pub fn progress_at(&self, now: Instant) -> f32 {
        progress_ms(self.start, now, self.duration_ms)
    }

    pub fn value_at(&self, now: Instant) -> T {
        self.from
            .lerp(self.to, emphasized_decel(self.progress_at(now)))
    }

    /// True only after the snapshotted duration has elapsed. An animation
    /// that has not started yet is not done — a clock skew is not a finished
    /// transition.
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
    /// Duration snapshotted at creation (open_ms opening, close_ms closing).
    pub duration_ms: u64,
    /// Pop-in scale endpoint snapshotted at creation (popin_open/popin_close).
    pub popin: f32,
    pub presence_curve: PresenceCurve,
    /// Dock slide endpoints (minimize/restore to a frontend-reported entry
    /// rect): the window's rect at the start and the dock entry's rect, in
    /// global coordinates. Both set together; neither for a plain slide.
    pub from_rect: Option<Rect>,
    pub to_rect: Option<Rect>,
}

impl PresenceMotion {
    pub fn new(direction: Presence, start: Instant) -> Self {
        Self::sized(direction, PresenceKind::Fade, start)
    }

    /// A minimize/restore motion: vertical slide, no fade and no scale.
    pub fn new_slide(direction: Presence, start: Instant) -> Self {
        Self::sized(direction, PresenceKind::SlideDown, start)
    }

    fn sized(direction: Presence, kind: PresenceKind, start: Instant) -> Self {
        let cfg = anim_config();
        let (duration_ms, popin) = match direction {
            Presence::Opening => (cfg.open_ms, cfg.popin_open),
            Presence::Closing => (cfg.close_ms, cfg.popin_close),
        };
        Self {
            direction,
            kind,
            start,
            duration_ms,
            popin,
            presence_curve: cfg.presence_curve,
            from_rect: None,
            to_rect: None,
        }
    }

    /// A minimize/restore slide between two rects: closing travels from the
    /// window's rect to its dock entry's rect, opening travels back. Wherever
    /// the frontend puts the dock (any edge), the endpoints already say so.
    pub fn new_to_dock(
        direction: Presence,
        start: Instant,
        from: Rect,
        to: Rect,
    ) -> Self {
        let mut motion = Self::new_slide(direction, start);
        motion.from_rect = Some(from);
        motion.to_rect = Some(to);
        motion
    }

    /// The interpolated rect at `now` when this slide has dock endpoints;
    /// None for fades, plain below-the-output slides, and finished slides
    /// (a done motion's record outlives the flight — returning its stale
    /// end rect would pin the window to an old position while input still
    /// hit-tests the live target rect).
    pub fn rect_at(&self, now: Instant) -> Option<Rect> {
        if self.is_done(now) {
            return None;
        }
        match (self.from_rect, self.to_rect) {
            (Some(from), Some(to)) => {
                Some(lerp_rect(from, to, ease_out_quint(self.progress_at(now))))
            }
            _ => None,
        }
    }

    /// Override the snapshotted duration (tests pin their own clock).
    pub fn with_duration(mut self, duration_ms: u64) -> Self {
        self.duration_ms = duration_ms;
        self
    }

    pub fn progress_at(&self, now: Instant) -> f32 {
        progress_ms(self.start, now, self.duration_ms)
    }

    pub fn is_done(&self, now: Instant) -> bool {
        self.progress_at(now) >= 1.0
    }

    pub fn alpha_at(&self, now: Instant) -> f32 {
        match self.kind {
            PresenceKind::Fade => presence_alpha_with_curve(
                self.direction,
                self.progress_at(now),
                self.presence_curve,
            ),
            PresenceKind::SlideDown => 1.0,
        }
    }

    pub fn scale_at(&self, now: Instant) -> f32 {
        match self.kind {
            PresenceKind::Fade => {
                presence_scale_with_curve(self.direction, self.progress_at(now), self.popin, self.presence_curve)
            }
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

/// Alpha for a presence transition at `progress` using the configured
/// presence curve. Opening and closing share the same monotonic timing so
/// opacity and scale arrive together without a hard-coded visual speed.
pub fn presence_alpha(transition: Presence, progress: f32) -> f32 {
    presence_alpha_with_curve(transition, progress, anim_config().presence_curve)
}

pub fn presence_alpha_with_curve(
    transition: Presence,
    progress: f32,
    curve: PresenceCurve,
) -> f32 {
    let eased = configured_presence_ease(curve, progress);
    match transition {
        Presence::Opening => lerp_f32(0.0, 1.0, eased),
        Presence::Closing => lerp_f32(1.0, 0.0, eased),
    }
}

/// Scale for a presence transition at `progress` towards or at `popin`.
/// Opening and closing use the same monotonic ease-out, so the window reaches
/// each endpoint once without a bounce.
pub fn presence_scale(transition: Presence, progress: f32, popin: f32) -> f32 {
    presence_scale_with_curve(transition, progress, popin, anim_config().presence_curve)
}

pub fn presence_scale_with_curve(
    transition: Presence,
    progress: f32,
    popin: f32,
    curve: PresenceCurve,
) -> f32 {
    let eased = configured_presence_ease(curve, progress);
    match transition {
        Presence::Opening => lerp_f32(popin, 1.0, eased),
        Presence::Closing => lerp_f32(1.0, popin, eased),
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
    // Workspace travel uses the same configured, non-overshooting curve as
    // window presence motion. This keeps keyboard switches and four-finger
    // swipes visually consistent without a second hard-coded timing profile.
    let p = configured_presence_ease(anim_config().presence_curve, progress);
    let outgoing = lerp_i32_clamped(0, -dir * width, p);
    let incoming = lerp_i32_clamped(dir * width, 0, p);
    (outgoing, incoming)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linear_progress_endpoints() {
        // Defaults mirror the Hyprland setup: speed -> ms is 1000 / speed
        // (windowsIn 3, windowsMove 3.4, workspaces 6); closing is custom.
        let cfg = AnimConfig::default();
        assert_eq!(cfg.open_ms, 333);
        assert_eq!(cfg.close_ms, 320);
        assert_eq!(cfg.move_ms, 294);
        assert_eq!(cfg.workspace_ms, 167);
        assert_eq!(cfg.popin_open, 0.80);
        assert_eq!(cfg.popin_close, 0.80);

        let start = Instant::now();
        let half = start + Duration::from_millis(75);
        let full = start + Duration::from_millis(150);
        let expired = full + Duration::from_secs(1);

        assert_eq!(linear(-1.0), 0.0);
        assert_eq!(linear(0.5), 0.5);
        assert_eq!(linear(2.0), 1.0);

        assert_eq!(progress_ms(start, start, 150), 0.0);
        assert_eq!(progress_ms(start, half, 150), 0.5);
        assert_eq!(progress_ms(start, full, 150), 1.0);
        assert_eq!(progress_ms(start, expired, 150), 1.0);
        assert_eq!(
            progress_ms(start, full, 0),
            1.0,
            "a zero duration clamps to 1 ms instead of dividing by zero"
        );
    }

    #[test]
    fn hyprland_curves_shape() {
        for curve in [emphasized_decel, menu_decel] as [fn(f32) -> f32; 2] {
            assert_eq!(curve(0.0), 0.0);
            assert_eq!(curve(1.0), 1.0);
        }
        // emphasizedDecel is front-loaded: most travel lands early.
        assert!(emphasized_decel(0.1) > 0.6, "snappy head");
        assert!(emphasized_decel(0.5) > 0.94);
        // menu_decel is further ahead still.
        assert!(menu_decel(0.5) > 0.98);
        // expressiveDefaultSpatial overshoots just past 1.0, then settles.
        assert_eq!(expressive_default_spatial(0.0), 0.0);
        assert_eq!(expressive_default_spatial(1.0), 1.0);
        assert!(expressive_default_spatial(0.5) > 1.0, "mid-flight overshoot");
        for i in 0..=100 {
            let v = expressive_default_spatial(i as f32 / 100.0);
            assert!(v <= 1.02, "overshoot stays a little bounce, got {v}");
        }
        // Reversed for closing: 0 -> 1 overall, dipping just below 0
        // mid-flight (the swell), never far.
        assert_eq!(expressive_reverse(0.0), 0.0);
        assert_eq!(expressive_reverse(1.0), 1.0);
        assert!(expressive_reverse(0.5) < 0.0, "mid-flight swell");
        for i in 0..=100 {
            let v = expressive_reverse(i as f32 / 100.0);
            assert!(v >= -0.02, "swell stays a little bounce, got {v}");
        }
        assert_eq!(window_presence_ease(0.0), 0.0);
        assert_eq!(window_presence_ease(1.0), 1.0);
        for i in 0..=100 {
            let v = window_presence_ease(i as f32 / 100.0);
            assert!((0.0..=1.0).contains(&v), "window presence stays monotonic, got {v}");
        }
    }

    #[test]
    fn anim_config_set_and_get() {
        let custom = AnimConfig {
            open_ms: 200,
            ..AnimConfig::default()
        };
        set_anim_config(custom);
        assert_eq!(anim_config().open_ms, 200);
        set_anim_config(AnimConfig::default());
        assert_eq!(anim_config(), AnimConfig::default());
    }

    #[test]
    fn animation_restart_uses_current_value() {
        let start = Instant::now();
        let mut anim = Animation::with_duration(0.0, 10.0, start, 150);
        let mid = start + Duration::from_millis(50);
        let mid_value = anim.value_at(mid);

        anim.restart_from(mid_value, 20.0, mid);
        let later = mid + Duration::from_millis(75);
        let end = mid + Duration::from_millis(150);

        assert!(!anim.is_done(later));
        let later_value = anim.value_at(later);
        assert!(
            later_value > mid_value && later_value < 20.0,
            "restarted animation travels on from the current value"
        );
        assert!(anim.is_done(end));
        assert_eq!(anim.value_at(end), 20.0);
    }

    #[test]
    fn open_close_alpha_and_scale() {
        assert_eq!(presence_alpha(Presence::Opening, 0.0), 0.0);
        let mid_open_alpha = presence_alpha(Presence::Opening, 0.5);
        assert!(
            (0.0..=1.0).contains(&mid_open_alpha),
            "opening opacity stays within its endpoints, got {mid_open_alpha}"
        );
        assert_eq!(presence_alpha(Presence::Opening, 1.0), 1.0);
        assert_eq!(presence_alpha(Presence::Closing, 0.0), 1.0);
        assert!(
            (0.0..=1.0).contains(&presence_alpha(Presence::Closing, 0.5)),
            "closing opacity stays within its endpoints"
        );
        assert_eq!(presence_alpha(Presence::Closing, 1.0), 0.0);

        // Opening pop-in (92%) reaches full size without overshooting.
        assert_eq!(presence_scale(Presence::Opening, 0.0, 0.92), 0.92);
        let mid_open = presence_scale(Presence::Opening, 0.5, 0.92);
        assert!(
            (0.92..=1.0).contains(&mid_open),
            "opening stays within its endpoints, got {mid_open}"
        );
        assert_eq!(presence_scale(Presence::Opening, 1.0, 0.92), 1.0);
        // Closing pop-out (92%) mirrors the same controlled curve.
        assert_eq!(presence_scale(Presence::Closing, 0.0, 0.92), 1.0);
        let mid_close = presence_scale(Presence::Closing, 0.5, 0.92);
        assert!(
            (0.92..=1.0).contains(&mid_close),
            "closing stays within its endpoints, got {mid_close}"
        );
        assert_eq!(presence_scale(Presence::Closing, 1.0, 0.92), 0.92);
    }

    #[test]
    fn slide_presence_offset_endpoints() {
        let start = Instant::now();
        let half = start + Duration::from_millis(75);
        let full = start + Duration::from_millis(150);
        let travel = 1080;

        let closing = PresenceMotion::new_slide(Presence::Closing, start).with_duration(150);
        assert_eq!(closing.kind, PresenceKind::SlideDown);
        assert_eq!(closing.offset_at(start, travel), 0);
        assert!(closing.offset_at(half, travel) > 0);
        assert!(closing.offset_at(half, travel) < travel);
        assert_eq!(closing.offset_at(full, travel), travel);
        assert_eq!(
            closing.alpha_at(half),
            1.0,
            "a slide moves, it does not fade"
        );
        assert_eq!(
            closing.scale_at(start),
            1.0,
            "a dropping window starts full size"
        );
        assert!(
            closing.scale_at(half) < 1.0,
            "a dropping window shrinks as it goes down"
        );
        assert!(closing.scale_at(half) > 0.2);
        assert!(
            (closing.scale_at(full) - 0.2).abs() < 1e-6,
            "it ends as a small remainder"
        );

        let opening = PresenceMotion::new_slide(Presence::Opening, start).with_duration(150);
        assert_eq!(opening.offset_at(start, travel), travel);
        assert!(opening.offset_at(half, travel) < travel);
        assert!(opening.offset_at(half, travel) > 0);
        assert_eq!(opening.offset_at(full, travel), 0);
        assert!(
            (opening.scale_at(start) - 0.2).abs() < 1e-6,
            "restoring grows back from small"
        );
        assert!(opening.scale_at(half) > 0.2 && opening.scale_at(half) < 1.0);
        assert!((opening.scale_at(full) - 1.0).abs() < 1e-6);

        let fade = PresenceMotion::new(Presence::Closing, start).with_duration(150);
        assert_eq!(fade.kind, PresenceKind::Fade);
        assert_eq!(fade.offset_at(half, travel), 0, "fade does not slide");

        assert_eq!(
            PresenceMotion::new_slide(Presence::Closing, start)
                .with_duration(150)
                .offset_at(full, -50),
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

        let opening_start =
            animated_transform(rect, 0.0, presence_scale(Presence::Opening, 0.0, 0.87));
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
        let quarter = start + Duration::from_millis(37);
        let half = start + Duration::from_millis(75);
        let full = start + Duration::from_millis(150);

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
        let mut anim = Animation::with_duration(from, to, start, 150);

        assert_eq!(anim.value_at(start), from);
        // emphasizedDecel is ahead of linear: a quarter of the time is most
        // of the travel, and by half time the rect is nearly settled.
        let at_quarter = anim.value_at(quarter);
        assert!(
            at_quarter.x > 25 && at_quarter.x < 100,
            "decel travels early, got x={}",
            at_quarter.x
        );
        let at_half = anim.value_at(half);
        assert!(
            at_half.x > 90 && at_half.x <= 100,
            "decel nearly settles by half time, got x={}",
            at_half.x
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
        assert!(!anim.is_done(mid + Duration::from_millis(75)));
        assert_eq!(anim.value_at(mid + Duration::from_millis(150)), third);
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
        let half = start + Duration::from_millis(83);
        let full = start + Duration::from_millis(167);
        let at = |when: Instant| progress_ms(start, when, 167);

        // Forward over 1000px width: outgoing 0 -> -1000, incoming +1000 -> 0
        assert_eq!(workspace_offsets(1, 1000, at(start)), (0, 1000));
        let (out_mid, in_mid) = workspace_offsets(1, 1000, at(half));
        assert!(out_mid < -500 && out_mid > -1000);
        assert!(in_mid > 0 && in_mid < 500);
        assert_eq!(workspace_offsets(1, 1000, at(full)), (-1000, 0));

        // Backward over 1000px width: outgoing 0 -> +1000, incoming -1000 -> 0
        assert_eq!(workspace_offsets(-1, 1000, at(start)), (0, -1000));
        let (out_back, in_back) = workspace_offsets(-1, 1000, at(half));
        assert!(out_back > 500 && out_back < 1000);
        assert!(in_back < 0 && in_back > -500);
        assert_eq!(workspace_offsets(-1, 1000, at(full)), (1000, 0));
    }
}
