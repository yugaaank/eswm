//! Titlebar colour inheritance (e20s01): the server-side titlebar
//! paints a blurred clone of the window's own top rows instead of a
//! sheen-gradient grey sticker.
//!
//! The clone samples the per-window offscreen texture eswm already
//! captures on every commit (`capture_window_texture` in udev.rs),
//! so inheriting a colour costs one textured quad — no CPU readback,
//! no fence wait. The e18s02 spike measured per-window snapshots at
//! 59ms frames; this module exists so we never pay that toll twice.
//!
//! The pure policy (strip height, focus tint, blur step, src rect,
//! uniform values) is testable without a GL context; the element
//! wraps a `TextureRenderElement<GlesTexture>` exactly like
//! `backdrop::BlurElement`, with `titlebar_clone.frag` doing the
//! blur, hue-preserving luma compression, lift, and corner mask.

use smithay::backend::renderer::element::{
    Element, Id, Kind, RenderElement, UnderlyingStorage,
    texture::{TextureBuffer, TextureRenderElement},
};
use smithay::backend::renderer::gles::{
    GlesRenderer, GlesTexProgram, GlesTexture, Uniform, UniformName, UniformType,
};
use smithay::backend::renderer::utils::{CommitCounter, DamageSet, OpaqueRegions};
use smithay::backend::renderer::Renderer;
use smithay::utils::{
    Buffer as BufferCoords, Logical, Physical, Point, Rectangle, Scale, Size, Transform,
};

use crate::rounded_surface::AsGlRenderer;
use crate::rounding::Corners;

static CLONE_SHADER: &str = include_str!("shaders/titlebar_clone.frag");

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

/// Focus tint for a clone: brighter, fully saturated, lifted a
/// little harder — the focused window gets the good jacket.
pub fn clone_tint(focused: bool) -> CloneTint {
    if focused {
        CloneTint {
            luma_base: 0.07,
            luma_gain: 0.27,
            desaturation: 0.0,
            lift: 0.06,
        }
    } else {
        CloneTint {
            luma_base: 0.045,
            luma_gain: 0.17,
            desaturation: 0.35,
            lift: 0.04,
        }
    }
}

/// Rows of the window texture the clone samples: twice the titlebar
/// height, clamped to a sane band and to the texture itself. A window
/// shorter than the band clones its whole height — borrowing a
/// jacket two sizes too big still beats a gradient sticker.
pub fn clone_strip_height(tex_h: u32, titlebar_h: u32) -> u32 {
    titlebar_h
        .saturating_mul(2)
        .clamp(8, 64)
        .min(tex_h.max(1))
}

/// Blur tap spacing in UV units: a wide horizontal smear (28 texture
/// px) so app text dissolves into colour, a gentle vertical one
/// (6 px) because the strip is already stretched over the titlebar.
/// Zero-sized textures step nowhere instead of dividing by zero and
/// producing NaNs with main-character energy.
pub fn clone_blur_step(tex_w: u32, tex_h: u32) -> [f32; 2] {
    [
        if tex_w > 0 { 28.0 / tex_w as f32 } else { 0.0 },
        if tex_h > 0 { 6.0 / tex_h as f32 } else { 0.0 },
    ]
}

/// The sampled region: the full-width top strip of the window
/// texture, in buffer pixels.
pub fn clone_src_rect(tex_w: u32, tex_h: u32, titlebar_h: u32) -> Rectangle<f64, Logical> {
    Rectangle::new(
        Point::from((0.0, 0.0)),
        Size::from((tex_w as f64, clone_strip_height(tex_h, titlebar_h) as f64)),
    )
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
    let tint = clone_tint(focused);
    CloneUniforms {
        geo_origin: [geometry.loc.x as f32, geometry.loc.y as f32],
        geo_size: [geometry.size.w as f32, geometry.size.h as f32],
        corner_radius: [
            corners.tl as f32,
            corners.tr as f32,
            corners.br as f32,
            corners.bl as f32,
        ],
        fallback: [
            fallback[0] as f32 / 255.0,
            fallback[1] as f32 / 255.0,
            fallback[2] as f32 / 255.0,
        ],
        blur_step: clone_blur_step(tex_w, tex_h),
        luma_base: tint.luma_base,
        luma_gain: tint.luma_gain,
        desaturation: tint.desaturation,
        lift: tint.lift,
    }
}

struct CloneShader(GlesTexProgram);

/// Compile the clone shader once and cache it in the EGL context,
/// the same place `border.rs` and `backdrop.rs` keep theirs.
fn program<R: AsGlRenderer>(renderer: &mut R) -> Option<GlesTexProgram> {
    if let Some(cached) = renderer
        .gl_renderer()
        .egl_context()
        .user_data()
        .get::<CloneShader>()
    {
        return Some(cached.0.clone());
    }

    let gl = renderer.gl_renderer();
    let compiled = gl
        .compile_custom_texture_shader(
            CLONE_SHADER,
            &[
                UniformName::new("geo_origin", UniformType::_2f),
                UniformName::new("geo_size", UniformType::_2f),
                UniformName::new("corner_radius", UniformType::_4f),
                UniformName::new("fallback", UniformType::_3f),
                UniformName::new("blur_step", UniformType::_2f),
                UniformName::new("luma_base", UniformType::_1f),
                UniformName::new("luma_gain", UniformType::_1f),
                UniformName::new("desaturation", UniformType::_1f),
                UniformName::new("lift", UniformType::_1f),
            ],
        )
        .map_err(|err| tracing::warn!(?err, "titlebar clone shader compile failed"))
        .ok()?;

    gl.egl_context()
        .user_data()
        .insert_if_missing(|| CloneShader(compiled.clone()));
    Some(compiled)
}

/// The titlebar fill: the window texture's top strip, blurred and
/// tinted into flat dark chrome, clipped to the titlebar rect.
/// Concrete over `TextureRenderElement<GlesTexture>` like
/// `BlurElement`, since the multi-renderer's TextureId is not
/// `GlesTexture`.
pub struct TitlebarCloneElement {
    inner: TextureRenderElement<GlesTexture>,
    program: Option<GlesTexProgram>,
    uniforms: Vec<Uniform<'static>>,
    geometry: Rectangle<i32, Physical>,
}

impl TitlebarCloneElement {
    /// `geometry` is the titlebar's final physical rect (the clip);
    /// `texture` is the window's cached capture, `tex_w`/`tex_h` its
    /// buffer size, `titlebar_h` the logical titlebar height used to
    /// size the sampled strip, and `dst_size` the logical size the
    /// strip stretches over.
    #[allow(clippy::too_many_arguments)]
    pub fn new<R: AsGlRenderer>(
        renderer: &mut R,
        texture: GlesTexture,
        geometry: Rectangle<i32, Physical>,
        corners: Corners,
        focused: bool,
        fallback: [u8; 4],
        alpha: f32,
        tex_w: u32,
        tex_h: u32,
        titlebar_h: u32,
        dst_size: Size<i32, Logical>,
    ) -> Self {
        let program = program(renderer);
        let u = clone_uniforms(geometry, corners, focused, fallback, tex_w, tex_h);
        let uniforms = vec![
            Uniform::new("geo_origin", u.geo_origin),
            Uniform::new("geo_size", u.geo_size),
            Uniform::new("corner_radius", u.corner_radius),
            Uniform::new("fallback", u.fallback),
            Uniform::new("blur_step", u.blur_step),
            Uniform::new("luma_base", u.luma_base),
            Uniform::new("luma_gain", u.luma_gain),
            Uniform::new("desaturation", u.desaturation),
            Uniform::new("lift", u.lift),
        ];
        let buffer = TextureBuffer::from_texture(
            renderer.gl_renderer(),
            texture,
            1,
            Transform::Normal,
            None,
        );
        let inner = TextureRenderElement::from_texture_buffer(
            (geometry.loc.x as f64, geometry.loc.y as f64),
            &buffer,
            Some(alpha),
            Some(clone_src_rect(tex_w, tex_h, titlebar_h)),
            Some(dst_size),
            Kind::Unspecified,
        );
        Self {
            inner,
            program,
            uniforms,
            geometry,
        }
    }
}

impl Element for TitlebarCloneElement {
    fn id(&self) -> &Id {
        self.inner.id()
    }

    fn current_commit(&self) -> CommitCounter {
        self.inner.current_commit()
    }

    fn src(&self) -> Rectangle<f64, BufferCoords> {
        self.inner.src()
    }

    fn geometry(&self, _scale: Scale<f64>) -> Rectangle<i32, Physical> {
        self.geometry
    }

    fn location(&self, _scale: Scale<f64>) -> Point<i32, Physical> {
        self.geometry.loc
    }

    fn transform(&self) -> Transform {
        self.inner.transform()
    }

    fn damage_since(
        &self,
        scale: Scale<f64>,
        commit: Option<CommitCounter>,
    ) -> DamageSet<i32, Physical> {
        // The cached window texture refreshes on commit (the udev
        // capture path); element damage follows the texture buffer,
        // same contract as BlurElement.
        self.inner.damage_since(scale, commit)
    }

    fn opaque_regions(&self, _scale: Scale<f64>) -> OpaqueRegions<i32, Physical> {
        // Conservative: the fallback blend and corner mask mean no
        // pixel is guaranteed opaque, so never over-claim occlusion.
        OpaqueRegions::default()
    }

    fn alpha(&self) -> f32 {
        self.inner.alpha()
    }

    fn kind(&self) -> Kind {
        self.inner.kind()
    }
}

impl<R: Renderer + AsGlRenderer> RenderElement<R> for TitlebarCloneElement {
    fn draw(
        &self,
        frame: &mut R::Frame<'_, '_>,
        src: Rectangle<f64, BufferCoords>,
        dst: Rectangle<i32, Physical>,
        damage: &[Rectangle<i32, Physical>],
        opaque_regions: &[Rectangle<i32, Physical>],
    ) -> Result<(), R::Error> {
        if let Some(program) = self.program.as_ref() {
            R::gl_frame(frame).override_default_tex_program(program.clone(), self.uniforms.clone());
        }
        let result = <TextureRenderElement<GlesTexture> as RenderElement<GlesRenderer>>::draw(
            &self.inner,
            R::gl_frame(frame),
            src,
            dst,
            damage,
            opaque_regions,
        );
        R::gl_frame(frame).clear_tex_program_override();
        if let Err(err) = result {
            tracing::warn!("titlebar clone draw failed: {err:?}");
        }
        Ok(())
    }

    fn underlying_storage(&self, _renderer: &mut R) -> Option<UnderlyingStorage<'_>> {
        // The clone shader samples a sub-rect of the window texture;
        // direct scanout of the full window buffer here would paint
        // the entire app over its own titlebar. Enthusiasm noted,
        // scanout declined.
        None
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
