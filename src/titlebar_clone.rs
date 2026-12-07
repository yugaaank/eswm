//! Titlebar colour inheritance: pure policy for the blurred top-strip
//! clone (e20s01). The render element and shader live below this
//! policy surface; everything here is testable without a GL context.

use smithay::utils::{Logical, Physical, Rectangle};

use crate::rounding::Corners;

/// Per-focus chrome tint applied to the sampled strip: sampled luma
/// `l` is compressed to `luma_base + luma_gain * l` (hue preserved),
/// then lifted toward white by `lift` and, when unfocused, partly
/// desaturated. The compression keeps every titlebar in dark-chrome
/// territory, so the light glyph ink derived from the configured
/// fallback colour stays legible on white apps too.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CloneTint {
    pub luma_base: f32,
    pub luma_gain: f32,
    pub desaturation: f32,
    pub lift: f32,
}

/// Rows of the window texture the clone samples: twice the titlebar
/// height, clamped to a sane band and to the texture itself. A window
/// shorter than the band clones its whole height — borrowing a
/// jacket two sizes too big still beats a gradient sticker.
pub fn clone_strip_height(tex_h: u32, titlebar_h: u32) -> u32 {
    let _ = (tex_h, titlebar_h);
    0
}

/// Blur tap spacing in UV units: a wide horizontal smear (28 texture
/// px) so app text dissolves into colour, a gentle vertical one
/// (6 px) because the strip is already stretched over the titlebar.
/// Zero-sized textures step nowhere instead of dividing by zero and
/// producing NaNs with main-character energy.
pub fn clone_blur_step(tex_w: u32, tex_h: u32) -> [f32; 2] {
    let _ = (tex_w, tex_h);
    [0.0, 0.0]
}

/// The sampled region: the full-width top strip of the window
/// texture, in buffer pixels.
pub fn clone_src_rect(tex_w: u32, tex_h: u32, titlebar_h: u32) -> Rectangle<f64, Logical> {
    let _ = (tex_w, tex_h, titlebar_h);
    Rectangle::default()
}

/// Focus tint for the clone uniforms.
pub fn clone_tint(focused: bool) -> CloneTint {
    let _ = focused;
    CloneTint {
        luma_base: 0.0,
        luma_gain: 0.0,
        desaturation: 0.0,
        lift: 0.0,
    }
}

/// Shader inputs for one titlebar clone. Pure, so the derivation can
/// be checked without a GL context.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CloneUniforms {
    pub geo_origin: [f32; 2],
    pub geo_size: [f32; 2],
    /// Per-corner radii in tl, tr, br, bl order (shader order).
    pub corner_radius: [f32; 4],
    /// Configured titlebar colour, normalised; blended in where the
    /// sampled strip is transparent.
    pub fallback: [f32; 3],
    pub blur_step: [f32; 2],
    pub luma_base: f32,
    pub luma_gain: f32,
    pub desaturation: f32,
    pub lift: f32,
}

/// Map titlebar geometry + focus state onto the clone uniforms.
/// `geometry` is the final physical rect, like `border_element`.
pub fn clone_uniforms(
    geometry: Rectangle<i32, Physical>,
    corners: Corners,
    focused: bool,
    fallback: [u8; 4],
    tex_w: u32,
    tex_h: u32,
) -> CloneUniforms {
    let _ = (geometry, corners, focused, fallback, tex_w, tex_h);
    CloneUniforms {
        geo_origin: [0.0, 0.0],
        geo_size: [0.0, 0.0],
        corner_radius: [0.0; 4],
        fallback: [0.0; 3],
        blur_step: [0.0; 2],
        luma_base: 0.0,
        luma_gain: 0.0,
        desaturation: 0.0,
        lift: 0.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use smithay::utils::{Point, Size};

    #[test]
    fn titlebar_clone_strip_height_clamps_to_band_and_texture() {
        // Twice the titlebar height, inside the 8..=64 band.
        assert_eq!(clone_strip_height(1080, 20), 40);
        assert_eq!(clone_strip_height(1080, 100), 64, "capped at 64 rows");
        assert_eq!(clone_strip_height(1080, 0), 8, "floored at 8 rows");
        // Never taller than the texture being sampled.
        assert_eq!(clone_strip_height(30, 20), 30);
        assert_eq!(clone_strip_height(0, 20), 1, "empty texture still yields one row");
    }

    #[test]
    fn titlebar_clone_src_rect_is_the_full_width_top_strip() {
        let src = clone_src_rect(800, 600, 20);
        assert_eq!(src.loc, Point::from((0.0, 0.0)));
        assert_eq!(src.size, Size::from((800.0, 40.0)));
    }

    #[test]
    fn titlebar_clone_tint_keeps_chrome_dark_and_lighter_than_black() {
        let focused = clone_tint(true);
        let unfocused = clone_tint(false);
        // Focused reads brighter and fully saturated; unfocused is
        // darker and partly desaturated.
        assert!(focused.luma_base > unfocused.luma_base);
        assert!(focused.luma_gain > unfocused.luma_gain);
        assert_eq!(focused.desaturation, 0.0);
        assert!(unfocused.desaturation > 0.2 && unfocused.desaturation < 0.5);
        // Luma compression: any sampled luma lands in dark chrome,
        // and black itself lands a little lighter than plain black.
        for luma in [0.0f32, 0.5, 1.0] {
            let target = focused.luma_base + focused.luma_gain * luma;
            assert!(target > 0.04 && target < 0.45, "white apps stay dark chrome: {target}");
            let dim = unfocused.luma_base + unfocused.luma_gain * luma;
            assert!(dim > 0.03 && dim < target, "unfocused stays below focused: {dim}");
        }
        // The lift is small but present in both states.
        assert!(focused.lift > 0.03 && focused.lift < 0.12);
        assert!(unfocused.lift > 0.0 && unfocused.lift < focused.lift);
    }

    #[test]
    fn titlebar_clone_blur_step_scales_with_texture_size() {
        let step = clone_blur_step(800, 600);
        assert!((step[0] - 28.0 / 800.0).abs() < 1e-6);
        assert!((step[1] - 6.0 / 600.0).abs() < 1e-6);
        let bigger = clone_blur_step(1600, 1200);
        assert!(bigger[0] < step[0] && bigger[1] < step[1]);
        assert_eq!(clone_blur_step(0, 0), [0.0, 0.0], "no divide-by-zero NaNs");
    }

    #[test]
    fn titlebar_clone_uniforms_carry_geometry_fallback_and_tint() {
        let geometry = Rectangle::new(Point::from((10, 20)), Size::from((100, 30)));
        let corners = Corners { tl: 4, tr: 4, br: 0, bl: 0 };
        let u = clone_uniforms(geometry, corners, true, [56, 58, 62, 255], 800, 600);
        assert_eq!(u.geo_origin, [10.0, 20.0]);
        assert_eq!(u.geo_size, [100.0, 30.0]);
        assert_eq!(u.corner_radius, [4.0, 4.0, 0.0, 0.0]);
        assert_eq!(u.fallback, [56.0 / 255.0, 58.0 / 255.0, 62.0 / 255.0]);
        assert_eq!(u.blur_step, clone_blur_step(800, 600));
        let tint = clone_tint(true);
        assert_eq!(u.luma_base, tint.luma_base);
        assert_eq!(u.luma_gain, tint.luma_gain);
        assert_eq!(u.desaturation, tint.desaturation);
        assert_eq!(u.lift, tint.lift);
    }
}
