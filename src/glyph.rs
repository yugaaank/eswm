//! Titlebar glyphs: minimize (line), maximize (square), close (x).
//!
//! Adapted from cosmic-comp's `PixelShaderElement` (GPL-3.0-only, Copyright
//! (C) 2023 System76, Inc.).
//!
//! The old titlebar painted three solid colour squares — red, yellow, grey —
//! which is the visual language of a 1998 tiling experiment, not a desktop.
//! These are single-stroke line icons drawn by a pixel shader, so there is
//! still no texture and still nothing rasterised on the CPU during a resize
//! (see `border.rs` for why that matters). The three shapes share one shader
//! and differ only in the `kind` uniform.

use smithay::backend::renderer::gles::{GlesPixelProgram, Uniform, UniformName, UniformType};
use smithay::utils::{Physical, Rectangle};

use crate::pixel::PixelElement;
use crate::rounded_surface::AsGlRenderer;

static GLYPH_SHADER: &str = include_str!("shaders/glyph.frag");

/// Stroke half-width in logical pixels. A 0.75 half-width is a 1.5px line,
/// which reads as a crisp hairline on both 1x and 2x outputs once the shader
/// scales it.
pub const GLYPH_STROKE_HALF_WIDTH: f32 = 0.75;

/// Which glyph to draw. The discriminants are the shader's `kind` uniform, so
/// reordering these silently draws the wrong icon — the test below pins them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Glyph {
    Minimize,
    Maximize,
    Close,
}

impl Glyph {
    /// The shader's `kind` uniform: 0 = minimize, 1 = maximize, 2 = close.
    pub fn kind(self) -> f32 {
        match self {
            Glyph::Minimize => 0.0,
            Glyph::Maximize => 1.0,
            Glyph::Close => 2.0,
        }
    }
}

struct GlyphShader(GlesPixelProgram);

/// Compile the glyph shader once and cache it in the EGL context, the same
/// place `border.rs` and `rounded_surface.rs` keep theirs.
fn program<R: AsGlRenderer>(renderer: &mut R) -> Option<GlesPixelProgram> {
    if let Some(cached) = renderer
        .gl_renderer()
        .egl_context()
        .user_data()
        .get::<GlyphShader>()
    {
        return Some(cached.0.clone());
    }

    let gl = renderer.gl_renderer();
    let compiled = gl
        .compile_custom_pixel_shader(
            GLYPH_SHADER,
            &[
                UniformName::new("color", UniformType::_3f),
                UniformName::new("kind", UniformType::_1f),
                UniformName::new("thickness", UniformType::_1f),
                UniformName::new("scale", UniformType::_1f),
            ],
        )
        .map_err(|err| tracing::warn!(?err, "glyph shader compile failed"))
        .ok()?;

    gl.egl_context()
        .user_data()
        .insert_if_missing(|| GlyphShader(compiled.clone()));
    Some(compiled)
}

/// Shader inputs for one glyph. Pure, so the derivation is testable without a
/// GL context.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlyphUniforms {
    /// RGB in 0..=1; alpha is the built-in uniform.
    pub color: [f32; 3],
    /// 0 = minimize, 1 = maximize, 2 = close.
    pub kind: f32,
    /// Stroke half-width in buffer pixels.
    pub thickness: f32,
    /// Device pixels per logical pixel, used for the antialias band.
    pub scale: f32,
}

/// Rec. 709 luma of an sRGB colour, 0..=1. Green carries most of perceived
/// brightness, so a naive R+G+B average calls saturated blue "light" and paints
/// near-invisible dark icons on it.
pub(crate) fn luma(color: [u8; 4]) -> f32 {
    0.2126 * (color[0] as f32 / 255.0)
        + 0.7152 * (color[1] as f32 / 255.0)
        + 0.0722 * (color[2] as f32 / 255.0)
}

/// Pick ink that stays legible on `bg`: dark ink on light titlebars, light ink
/// on dark ones.
pub fn icon_color(bg: [u8; 4]) -> [u8; 4] {
    if luma(bg) > 0.5 {
        [48, 48, 48, 255]
    } else {
        [216, 216, 216, 255]
    }
}

/// Brighter ink for the button under the pointer, so hover reads as "this one".
pub fn hover_icon_color(bg: [u8; 4]) -> [u8; 4] {
    if luma(bg) > 0.5 {
        [0, 0, 0, 255]
    } else {
        [255, 255, 255, 255]
    }
}

/// Fill behind the hovered button: lift a dark bar toward its icon ink, shade a
/// light one toward black. Saturated colours keep their hue because the same
/// delta is applied to every channel.
pub fn hover_fill(bg: [u8; 4]) -> [u8; 4] {
    let delta: i16 = if luma(bg) > 0.5 { -28 } else { 30 };
    let shift = |channel: u8| (channel as i16 + delta).clamp(0, 255) as u8;
    [shift(bg[0]), shift(bg[1]), shift(bg[2]), 255]
}

/// Map a glyph and its ink colour onto shader uniforms.
pub fn glyph_uniforms(glyph: Glyph, color: [u8; 4], scale: f64) -> GlyphUniforms {
    GlyphUniforms {
        color: [
            color[0] as f32 / 255.0,
            color[1] as f32 / 255.0,
            color[2] as f32 / 255.0,
        ],
        kind: glyph.kind(),
        thickness: GLYPH_STROKE_HALF_WIDTH * scale as f32,
        scale: scale as f32,
    }
}

/// Build one glyph element. `geometry` is the final physical button rect.
/// Returns `None` for an empty rect or if the shader cannot compile.
pub fn glyph_element<R: AsGlRenderer>(
    renderer: &mut R,
    geometry: Rectangle<i32, Physical>,
    glyph: Glyph,
    color: [u8; 4],
    scale: f64,
) -> Option<PixelElement> {
    let program = program(renderer)?;
    let u = glyph_uniforms(glyph, color, scale);
    let uniforms = vec![
        Uniform::new("color", u.color),
        Uniform::new("kind", u.kind),
        Uniform::new("thickness", u.thickness),
        Uniform::new("scale", u.scale),
    ];
    PixelElement::new(program, geometry, color[3] as f32 / 255.0, uniforms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kind_matches_shader_branches() {
        // If someone reorders the enum, the shader's if-chain draws a
        // different icon than the button slot expects.
        assert_eq!(Glyph::Minimize.kind(), 0.0);
        assert_eq!(Glyph::Maximize.kind(), 1.0);
        assert_eq!(Glyph::Close.kind(), 2.0);
    }

    #[test]
    fn dark_titlebar_gets_light_ink() {
        // Muted-grey default: light ink.
        assert_eq!(icon_color([56, 58, 62, 255]), [216, 216, 216, 255]);
        assert_eq!(icon_color([42, 44, 47, 255]), [216, 216, 216, 255]);
    }

    #[test]
    fn light_titlebar_gets_dark_ink() {
        assert_eq!(icon_color([230, 230, 230, 255]), [48, 48, 48, 255]);
        assert_eq!(icon_color([200, 200, 200, 255]), [48, 48, 48, 255]);
    }

    #[test]
    fn saturated_blue_counts_as_dark_not_light() {
        // R+G+B average would be ~0.33... but luma is ~0.07, so this is dark.
        // A naive average would paint dark ink on a dark blue bar.
        assert_eq!(icon_color([0, 0, 255, 255]), [216, 216, 216, 255]);
    }

    #[test]
    fn stroke_scales_with_output() {
        let one = glyph_uniforms(Glyph::Close, [216, 216, 216, 255], 1.0);
        let two = glyph_uniforms(Glyph::Close, [216, 216, 216, 255], 2.0);
        assert_eq!(one.thickness, GLYPH_STROKE_HALF_WIDTH);
        assert_eq!(two.thickness, GLYPH_STROKE_HALF_WIDTH * 2.0);
        assert_eq!(two.scale, 2.0);
    }

    #[test]
    fn color_is_normalised_and_alpha_is_split_out() {
        let u = glyph_uniforms(Glyph::Maximize, [255, 128, 0, 128], 1.0);
        assert_eq!(u.color, [1.0, 128.0 / 255.0, 0.0]);
        assert_eq!(u.kind, 1.0);
    }

    #[test]
    fn hover_ink_is_brighter_than_resting_ink() {
        let dark = [56, 58, 62, 255];
        assert_eq!(icon_color(dark), [216, 216, 216, 255]);
        assert_eq!(hover_icon_color(dark), [255, 255, 255, 255]);

        let light = [230, 230, 230, 255];
        assert_eq!(icon_color(light), [48, 48, 48, 255]);
        assert_eq!(hover_icon_color(light), [0, 0, 0, 255]);
    }

    #[test]
    fn hover_fill_lightens_dark_bars_and_darkens_light_bars() {
        assert_eq!(hover_fill([56, 58, 62, 255]), [86, 88, 92, 255]);
        assert_eq!(hover_fill([230, 230, 230, 255]), [202, 202, 202, 255]);
    }
}
