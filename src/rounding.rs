//! Rounded window corners.
//!
//! Both decoration pieces are drawn by GPU pixel shaders now: the border ring
//! and titlebar by `border.rs`, the client surface by `rounded_surface.rs`
//! (both adapted from cosmic-comp). The client is masked by a texture shader,
//! so a thin border can no longer leave square client corners showing, and no
//! decoration is rasterised on the CPU during a resize.
//!
//! This module owns only the geometry policy: which corners round, at what
//! radius, and how the ring's inner hole nests inside its outer silhouette.
//!
//! Corner policy (operator spec, 2026-11-24):
//! - titlebar present: round the titlebar's two top corners and the window's
//!   two bottom corners. The surface top is hidden behind the opaque titlebar.
//! - no titlebar: round all four corners.
//! - fullscreen windows and popups are never rounded.
//! - `corner_radius == 0` disables rounding entirely.

/// Radii for the four corners, in pixels. Independent so a titlebar can round
/// only its top edge while the client below rounds only its bottom edge.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Corners {
    pub tl: u32,
    pub tr: u32,
    pub bl: u32,
    pub br: u32,
}

impl Corners {
    pub fn all(r: u32) -> Self {
        Self { tl: r, tr: r, bl: r, br: r }
    }
}

/// Which corners of a window are rounded for one frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RingPlan {
    /// Outer silhouette of the border ring.
    pub outer: Corners,
    /// Inner hole of the ring; paints over the client's square corners.
    pub inner: Corners,
    /// Titlebar background; only its top corners are rounded.
    pub titlebar: Corners,
}

/// Compute the corner policy from config and window state.
pub fn ring_plan(
    radius: u32,
    border_size: u32,
    titlebar_height: u32,
    fullscreen: bool,
    popup: bool,
) -> RingPlan {
    ring_plan_with_bottom(
        radius,
        radius,
        border_size,
        titlebar_height,
        fullscreen,
        popup,
    )
}

/// `ring_plan` with independent bottom-corner radii. Maximizing a window
/// flattens its bottom two corners (they meet the screen edge) while the top
/// stays rounded, and the animation interpolates only the bottom pair.
pub fn ring_plan_with_bottom(
    radius: u32,
    bottom_radius: u32,
    border_size: u32,
    titlebar_height: u32,
    fullscreen: bool,
    popup: bool,
) -> RingPlan {
    if radius == 0 || fullscreen || popup {
        return RingPlan::default();
    }
    let Some(inner_radius) = radius.checked_sub(border_size) else {
        return RingPlan::default();
    };
    let bottom_radius = bottom_radius.min(radius);
    let mut inner = Corners::all(inner_radius);
    // A titlebar shorter than the arc owns the top of the hole: clamp both
    // sides to the same limit so the titlebar and the ring meet seamlessly.
    if titlebar_height > 0 && inner_radius > titlebar_height {
        inner.tl = titlebar_height;
        inner.tr = titlebar_height;
    }
    inner.bl = bottom_radius.saturating_sub(border_size);
    inner.br = bottom_radius.saturating_sub(border_size);
    let titlebar = if titlebar_height > 0 {
        Corners { tl: inner.tl, tr: inner.tr, bl: 0, br: 0 }
    } else {
        Corners::default()
    };
    RingPlan {
        outer: Corners {
            bl: bottom_radius,
            br: bottom_radius,
            ..Corners::all(radius)
        },
        titlebar,
        inner,
    }
}

/// Corner radii for the client surface itself, which the shader clips.
///
/// With a titlebar the client's top corners are interior (hidden behind the
/// titlebar's square bottom edge), so only its bottom corners round. Without a
/// titlebar all four are outer corners. The radius follows the ring's inner
/// hole (`radius - border_size`) so the surface arc nests inside the border's
/// outer arc. `radius <= border_size` stays degenerate and disables rounding,
/// matching `ring_plan`.
/// Corner radii for the client surface with the bottom pair left at the
/// configured radius. Kept for callers that do not animate a maximize; the
/// render path uses `client_corners_with_bottom`.
#[allow(dead_code)]
pub fn client_corners(
    radius: u32,
    border_size: u32,
    titlebar_height: u32,
    fullscreen: bool,
    popup: bool,
) -> Corners {
    client_corners_with_bottom(
        radius,
        radius,
        border_size,
        titlebar_height,
        fullscreen,
        popup,
    )
}

/// `client_corners` with independent bottom-corner radii, matching
/// `ring_plan_with_bottom` so the client arc always nests in the ring hole.
pub fn client_corners_with_bottom(
    radius: u32,
    bottom_radius: u32,
    border_size: u32,
    titlebar_height: u32,
    fullscreen: bool,
    popup: bool,
) -> Corners {
    let plan = ring_plan_with_bottom(
        radius,
        bottom_radius,
        border_size,
        titlebar_height,
        fullscreen,
        popup,
    );
    if plan.inner == Corners::default() {
        return Corners::default();
    }
    if titlebar_height > 0 {
        Corners { tl: 0, tr: 0, bl: plan.inner.bl, br: plan.inner.br }
    } else {
        plan.inner
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_plan_rounds_titlebar_top_and_window_bottom() {
        // Titlebar present: the titlebar is rounded at the top only, and the
        // client's visible bottom corners follow the ring's bottom arc.
        let plan = ring_plan(12, 2, 24, false, false);
        assert_eq!(
            plan.outer,
            Corners { tl: 12, tr: 12, bl: 12, br: 12 }
        );
        assert_eq!(
            plan.inner,
            Corners { tl: 10, tr: 10, bl: 10, br: 10 }
        );
        assert_eq!(plan.titlebar, Corners { tl: 10, tr: 10, bl: 0, br: 0 });
    }

    #[test]
    fn ring_plan_rounds_all_four_without_titlebar() {
        let plan = ring_plan(12, 2, 0, false, false);
        assert_eq!(
            plan.inner,
            Corners { tl: 10, tr: 10, bl: 10, br: 10 }
        );
        assert_eq!(plan.titlebar, Corners::default());
    }

    #[test]
    fn client_corners_round_bottom_only_with_titlebar() {
        // Titlebar owns the top arcs; the client only exposes bottom corners,
        // at the ring's inner radius so the arc nests inside the border.
        assert_eq!(
            client_corners(12, 2, 24, false, false),
            Corners { tl: 0, tr: 0, bl: 10, br: 10 }
        );
    }

    #[test]
    fn client_corners_round_all_four_without_titlebar() {
        assert_eq!(
            client_corners(12, 2, 0, false, false),
            Corners { tl: 10, tr: 10, bl: 10, br: 10 }
        );
    }

    #[test]
    fn client_corners_always_match_the_ring_inner_hole() {
        // The invariant that keeps a rounded client from leaving a
        // background-coloured sliver between its arc and the border ring:
        // the client's radius is the ring's inner-hole radius, never more.
        for radius in [2u32, 5, 8, 12, 20] {
            for border in [0u32, 1, 2, 5, 12, 20] {
                for titlebar in [0u32, 20] {
                    let plan = ring_plan(radius, border, titlebar, false, false);
                    let corners = client_corners(radius, border, titlebar, false, false);
                    if titlebar > 0 {
                        assert_eq!(corners.tl, 0);
                        assert_eq!(corners.tr, 0);
                        assert_eq!(corners.bl, plan.inner.bl);
                        assert_eq!(corners.br, plan.inner.br);
                    } else {
                        assert_eq!(corners, plan.inner);
                    }
                }
            }
        }
    }

    #[test]
    fn client_corners_stay_square_when_the_hole_is_square() {
        // A border at least as thick as the radius leaves a square hole in the
        // ring; rounding the client there would expose the background through
        // the corner, so the client stays square too. The outer border arc
        // still rounds — that is `ring_plan::outer`.
        assert_eq!(client_corners(12, 20, 24, false, false), Corners::default());
        assert_eq!(client_corners(8, 8, 0, false, false), Corners::default());
    }

    #[test]
    fn client_corners_can_round_without_a_border() {
        // The shader clips the surface, so the old "needs a border to hide the
        // corner" rule is gone.
        assert_eq!(
            client_corners(12, 0, 0, false, false),
            Corners { tl: 12, tr: 12, bl: 12, br: 12 }
        );
    }

    #[test]
    fn client_corners_disable_for_fullscreen_and_popups() {
        assert_eq!(client_corners(12, 2, 24, true, false), Corners::default());
        assert_eq!(client_corners(12, 2, 24, false, true), Corners::default());
        assert_eq!(client_corners(0, 2, 24, false, false), Corners::default());
        // border == radius leaves a square hole, so the client is square too.
        assert_eq!(client_corners(2, 2, 24, false, false), Corners::default());
    }

    #[test]
    fn bottom_radius_flattens_only_the_bottom_corners() {
        // Maximized: bottom pair is 0, top keeps the configured radius.
        let plan = ring_plan_with_bottom(12, 0, 0, 24, false, false);
        assert_eq!(plan.outer, Corners { tl: 12, tr: 12, bl: 0, br: 0 });
        assert_eq!(plan.inner, Corners { tl: 12, tr: 12, bl: 0, br: 0 });
        assert_eq!(
            plan.titlebar,
            Corners { tl: 12, tr: 12, bl: 0, br: 0 },
            "the titlebar keeps its rounded top edge"
        );

        // Mid-animation: bottom is part-way, top is untouched.
        let half = ring_plan_with_bottom(12, 6, 0, 24, false, false);
        assert_eq!(half.outer.bl, 6);
        assert_eq!(half.outer.br, 6);
        assert_eq!(half.outer.tl, 12);
        assert_eq!(half.titlebar.tl, 12);

        // The client follows the ring's bottom hole, top stays interior.
        assert_eq!(
            client_corners_with_bottom(12, 0, 0, 24, false, false),
            Corners { tl: 0, tr: 0, bl: 0, br: 0 }
        );
        assert_eq!(
            client_corners_with_bottom(12, 6, 0, 24, false, false),
            Corners { tl: 0, tr: 0, bl: 6, br: 6 }
        );

        // Fullscreen and zero radius still disable everything.
        assert_eq!(
            ring_plan_with_bottom(12, 0, 0, 24, true, false),
            RingPlan::default()
        );
    }
}
