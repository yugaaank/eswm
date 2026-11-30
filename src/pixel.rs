//! One GPU pixel-shader rectangle, shared by decorations and titlebar glyphs.
//!
//! `border.rs` and `glyph.rs` differ only in the shader program and its
//! uniforms. The `Element` / `RenderElement` plumbing — and the decision to
//! keep geometry in physical pixels and never advertise underlying storage —
//! lives here once.

use smithay::backend::renderer::Renderer;
use smithay::backend::renderer::element::{Element, Id, Kind, RenderElement, UnderlyingStorage};
use smithay::backend::renderer::gles::{GlesPixelProgram, Uniform};
use smithay::backend::renderer::utils::{CommitCounter, OpaqueRegions};
use smithay::utils::{Buffer as BufferCoords, Physical, Rectangle, Scale, Size};

use crate::rounded_surface::AsGlRenderer;

/// A shader-drawn rectangle. `geometry` is already in physical pixels.
pub struct PixelElement {
    program: GlesPixelProgram,
    id: Id,
    geometry: Rectangle<i32, Physical>,
    size: Size<i32, BufferCoords>,
    alpha: f32,
    uniforms: Vec<Uniform<'static>>,
}

impl PixelElement {
    /// `geometry` is the final physical rect and `alpha` is the element alpha
    /// (also the shader's built-in `alpha` uniform). Returns `None` for an
    /// empty rect; a missing decoration is better than a degenerate draw.
    pub fn new(
        program: GlesPixelProgram,
        geometry: Rectangle<i32, Physical>,
        alpha: f32,
        uniforms: Vec<Uniform<'static>>,
    ) -> Option<Self> {
        if geometry.size.w <= 0 || geometry.size.h <= 0 {
            return None;
        }
        Some(Self {
            program,
            id: Id::new(),
            geometry,
            size: Size::from((geometry.size.w, geometry.size.h)),
            alpha,
            uniforms,
        })
    }
}

impl Element for PixelElement {
    fn id(&self) -> &Id {
        &self.id
    }

    fn current_commit(&self) -> CommitCounter {
        CommitCounter::default()
    }

    fn src(&self) -> Rectangle<f64, BufferCoords> {
        Rectangle::from_size(Size::from((
            self.geometry.size.w as f64,
            self.geometry.size.h as f64,
        )))
    }

    fn geometry(&self, _scale: Scale<f64>) -> Rectangle<i32, Physical> {
        // Already in physical pixels; the damage tracker must not scale it
        // again (BUG-2026-12-01T00-00-00-GTK-RENDERING's double-scale trap).
        self.geometry
    }

    fn opaque_regions(&self, _scale: Scale<f64>) -> OpaqueRegions<i32, Physical> {
        // Conservative: the shader's antialiased edges mean no pixel is
        // guaranteed opaque, so never over-claim occlusion.
        OpaqueRegions::default()
    }

    fn alpha(&self) -> f32 {
        self.alpha
    }

    fn kind(&self) -> Kind {
        Kind::Unspecified
    }
}

impl<R> RenderElement<R> for PixelElement
where
    R: Renderer + AsGlRenderer,
{
    fn draw(
        &self,
        frame: &mut R::Frame<'_, '_>,
        src: Rectangle<f64, BufferCoords>,
        dst: Rectangle<i32, Physical>,
        damage: &[Rectangle<i32, Physical>],
        _opaque_regions: &[Rectangle<i32, Physical>],
    ) -> Result<(), R::Error> {
        R::render_pixel_shader(
            frame,
            &self.program,
            src,
            dst,
            self.size,
            damage,
            self.alpha,
            &self.uniforms,
        )
    }

    fn underlying_storage(&self, _renderer: &mut R) -> Option<UnderlyingStorage<'_>> {
        None
    }
}
