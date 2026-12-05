//! GPU-drawn window decorations: the border ring and the titlebar fill.
//!
//! Adapted from cosmic-comp's `rounded_outline.frag` / `PixelShaderElement`
//! (GPL-3.0-only, Copyright (C) 2023 System76, Inc.).
//!
//! The CPU rasteriser this replaces built a whole frame's worth of pixels
//! (~1M px, ~3.6 MB) on every pointer motion during a resize, then uploaded it
//! as a fresh texture. The compositor spent its frame budget painting borders
//! instead of compositing windows, which is exactly what "resizing lags" feels
//! like. cosmic draws the same shapes with a pixel shader, so we do too:
//!
//! - `thickness == border_size` draws the border ring (a rounded outline).
//! - `thickness == 0` fills the rect, which is the titlebar.
//!
//! Nothing is allocated per size. A resize is a different `dst` rect and a
//! couple of uniform values, not a megabyte of byte-twiddling.

use smithay::backend::renderer::gles::{GlesPixelProgram, Uniform, UniformName, UniformType};
use smithay::utils::{Physical, Rectangle};

use crate::pixel::PixelElement;
use crate::rounded_surface::AsGlRenderer;
use crate::rounding::Corners;

static BORDER_SHADER: &str = include_str!("shaders/border.frag");

struct BorderShader(GlesPixelProgram);

/// Compile the border shader once and cache it in the EGL context, the same
/// place `rounded_surface.rs` keeps its texture program. The GL context owns
/// the program; we only hand out clones of the handle.
fn program<R: AsGlRenderer>(renderer: &mut R) -> Option<GlesPixelProgram> {
    if let Some(cached) = renderer
        .gl_renderer()
        .egl_context()
        .user_data()
        .get::<BorderShader>()
    {
        return Some(cached.0.clone());
    }

    let gl = renderer.gl_renderer();
    let compiled = gl
        .compile_custom_pixel_shader(
            BORDER_SHADER,
            &[
                UniformName::new("color", UniformType::_3f),
                UniformName::new("thickness", UniformType::_1f),
                UniformName::new("radius", UniformType::_4f),
                UniformName::new("scale", UniformType::_1f),
                UniformName::new("sheen", UniformType::_1f),
            ],
        )
        .map_err(|err| tracing::warn!(?err, "border shader compile failed"))
        .ok()?;

    gl.egl_context()
        .user_data()
        .insert_if_missing(|| BorderShader(compiled.clone()));
    Some(compiled)
}

/// The shader inputs for one decoration rectangle. Pure, so the derivation can
/// be checked without a GL context.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BorderUniforms {
    /// RGB in 0..=1; alpha is the built-in uniform.
    pub color: [f32; 3],
    /// Outline width in pixels. Zero fills the rect.
    pub thickness: f32,
    /// Per-corner radii in pixels, in tl, tr, br, bl order (shader order).
    pub radius: [f32; 4],
    /// Device pixels per logical pixel, used for the antialias band.
    pub scale: f32,
    /// Specular top sheen strength (e18s01 glass decorations). 0 = flat.
    pub sheen: f32,
}

/// Map decoration config onto the shader uniforms. `corners` and `thickness`
/// must already be in the same pixel space as the element geometry; keeping
/// that invariant here is what makes the ring's inner hole (`radius - thickness`)
/// land exactly on the client arc from `rounding::client_corners`.
pub fn border_uniforms(
    corners: Corners,
    thickness: u32,
    color: [u8; 4],
    scale: f64,
    sheen: f32,
) -> BorderUniforms {
    BorderUniforms {
        color: [
            color[0] as f32 / 255.0,
            color[1] as f32 / 255.0,
            color[2] as f32 / 255.0,
        ],
        thickness: thickness as f32,
        radius: [
            corners.tl as f32,
            corners.tr as f32,
            corners.br as f32,
            corners.bl as f32,
        ],
        scale: scale as f32,
        sheen,
    }
}

/// Build a border-ring or titlebar-fill element. `geometry` is the final
/// physical rect. `corners` and `thickness` are in the same pixel units, so the
/// shader's inner hole (`radius - thickness`) lands exactly on the client arc
/// from `rounding::client_corners`.
///
/// Returns `None` for an empty rect or if the shader cannot compile.
pub fn border_element<R: AsGlRenderer>(
    renderer: &mut R,
    geometry: Rectangle<i32, Physical>,
    corners: Corners,
    thickness: u32,
    color: [u8; 4],
    scale: f64,
    sheen: f32,
) -> Option<PixelElement> {
    let program = program(renderer)?;
    let u = border_uniforms(corners, thickness, color, scale, sheen);
    let uniforms = vec![
        Uniform::new("color", u.color),
        Uniform::new("thickness", u.thickness),
        Uniform::new("radius", u.radius),
        Uniform::new("scale", u.scale),
        Uniform::new("sheen", u.sheen),
    ];
    PixelElement::new(program, geometry, color[3] as f32 / 255.0, uniforms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn border_ring_uses_the_plan_outer_radius_and_border_thickness() {
        // Operator config: radius 5, border 1, titlebar 20. The ring is an
        // outline of 1px with outer radius 5; the shader's inner hole is
        // therefore 4px, which is exactly the client arc.
        let plan = crate::rounding::ring_plan(5, 1, 20, false, false);
        let u = border_uniforms(plan.outer, 1, [80, 80, 80, 255], 1.0, 0.2);
        assert_eq!(u.sheen, 0.2);
        assert_eq!(u.thickness, 1.0);
        assert_eq!(u.radius, [5.0, 5.0, 5.0, 5.0]);
        // Inner hole the shader computes: radius - thickness.
        assert_eq!(plan.inner, Corners::all(4));
    }

    #[test]
    fn titlebar_is_a_fill_with_only_its_top_corners_rounded() {
        let plan = crate::rounding::ring_plan(5, 1, 20, false, false);
        let u = border_uniforms(plan.titlebar, 0, [40, 40, 60, 255], 1.0, 0.0);
        assert_eq!(u.thickness, 0.0, "titlebar must fill, not outline");
        assert_eq!(u.radius, [4.0, 4.0, 0.0, 0.0]);
    }

    #[test]
    fn color_is_normalised_and_alpha_is_split_out() {
        let u = border_uniforms(Corners::all(0), 1, [255, 128, 0, 128], 2.0, 0.35);
        assert_eq!(u.color, [1.0, 128.0 / 255.0, 0.0]);
        assert_eq!(u.scale, 2.0);
    }

    #[test]
    fn square_ring_is_still_an_outline() {
        // radius == 0 leaves a square hole; the shader must still draw the
        // 1px ring instead of filling the frame.
        let plan = crate::rounding::ring_plan(0, 1, 20, false, false);
        let u = border_uniforms(plan.outer, 1, [0, 0, 0, 255], 1.0, 0.0);
        assert_eq!(u.radius, [0.0; 4]);
        assert_eq!(u.thickness, 1.0);
    }
}
