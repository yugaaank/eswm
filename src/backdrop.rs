//! Backdrop frost for translucent windows (e18s02, promoted from
//! the spike in specs/archive/spikes/SPIKE-backdrop-blur.md).
//!
//! The render stack below a frosted window is snapshotted into a
//! downscaled texture (refreshed only when the `BackdropKey`
//! changes), then composited back under the window clipped to its
//! rounded rect. e22s01 adds the liquid-glass optical terms
//! (grading, tint, rim light, refraction) to the same shader.

use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::element::{
    Element, Id, Kind, RenderElement, UnderlyingStorage,
    texture::{TextureBuffer, TextureRenderElement},
};
use smithay::backend::renderer::gles::{
    GlesRenderer, GlesTexProgram, GlesTexture, Uniform, UniformName, UniformType,
};
use smithay::backend::renderer::utils::{
    CommitCounter, DamageSet, OpaqueRegions, draw_render_elements,
};
use smithay::backend::renderer::{Bind, Color32F, Frame as _, Offscreen, Renderer, Texture};
use smithay::utils::{
    Buffer as BufferCoords, Logical, Physical, Point, Rectangle, Scale, Size, Transform,
};

use crate::lua_state::GlassSettings;
use crate::rounded_surface::AsGlRenderer;
use crate::rounding::Corners;

static BACKDROP_BLUR_SHADER: &str = include_str!("shaders/backdrop_blur.frag");

/// Snapshot downscale factor: the backdrop texture is this many times
/// smaller than the window it frosts (rune's pyramid discipline —
/// blur at reduced res, upscale once).
///
/// 1 (full res) since the Lerp liquid-glass UAT: at 4x the snapshot
/// destroyed thin backdrop detail (wallpaper veins went sub-texel)
/// and, after blur+tint, glass read as flat black instead of liquid
/// — hyprlerp blurs the live framebuffer at full res for the same
/// reason. Cost is bounded by the key-change gate + 100 ms capture
/// throttle; window frost gets the fidelity too.
pub const BACKDROP_DOWNSCALE: i32 = 1;

/// Whether a window gets a frosted backdrop (e18s02): blur must be
/// enabled (radius > 0) and the window either listed by app_id or
/// rendered translucent for its focus state (opacity < 1.0). Opaque
/// unlisted windows stay sharp — there is nothing to frost behind.
pub fn window_backdrop_blur_gates_on_config(
    focused: bool,
    active_opacity: f32,
    inactive_opacity: f32,
    blur_radius: f32,
    app_id: &str,
    blur_app_ids: &[String],
) -> bool {
    let effective_opacity = if focused {
        active_opacity
    } else {
        inactive_opacity
    };
    blur_radius > 0.0
        && (blur_app_ids.iter().any(|listed| listed == app_id) || effective_opacity < 1.0)
}

/// The resolved glass for a layer namespace (e22s03 family lookup):
/// an exact entry wins, otherwise the longest family entry —
/// `quickshell` covers the bare namespace and every `quickshell:...`
/// descendant, the same colon fence as `layer_shadow_skipped`. One
/// config line frosts a whole shell; `quickshellian` keeps its
/// sharp edges and its dignity, unfrosted.
pub fn layer_glass_for_namespace<'a>(
    namespace: &str,
    resolved: &'a std::collections::HashMap<String, GlassSettings>,
) -> Option<&'a GlassSettings> {
    if let Some(exact) = resolved.get(namespace) {
        return Some(exact);
    }
    resolved
        .iter()
        .filter(|(entry, _)| {
            namespace
                .strip_prefix(entry.as_str())
                .is_some_and(|rest| rest.starts_with(':'))
        })
        .max_by_key(|(entry, _)| entry.len())
        .map(|(_, glass)| glass)
}

/// Whether the shared backdrop snapshot is worth capturing this
/// frame: a placed window wants frost, or a layer surface wants
/// glass. Layer-only frames (bare desktop, kit shell up, no window
/// yet) capture too — before this, the first window was the
/// gatekeeper of all frost, and desktops without one stayed sharp.
pub fn backdrop_capture_wanted(window_eligible: bool, layer_glass_wanted: bool) -> bool {
    window_eligible || layer_glass_wanted
}

/// Bounding hull of a wl_surface input region's Add rects, in
/// surface-local logical coords (BUG-2026-12-11-LAYER-GLASS-INPUT-CLIP).
/// Subtract rects are ignored: the hull is the conservative union,
/// holes and all — the glass quad it clips to may frost a hole's
/// worth of nothing, but never a drawn pixel's worth of less.
pub fn input_region_bounds(
    rects: &[(
        smithay::wayland::compositor::RectangleKind,
        Rectangle<i32, Logical>,
    )],
) -> Option<Rectangle<i32, Logical>> {
    use smithay::wayland::compositor::RectangleKind;
    let mut hull: Option<Rectangle<i32, Logical>> = None;
    for (kind, rect) in rects {
        if !matches!(*kind, RectangleKind::Add) {
            continue;
        }
        hull = Some(match hull {
            None => *rect,
            Some(h) => {
                let x0 = h.loc.x.min(rect.loc.x);
                let y0 = h.loc.y.min(rect.loc.y);
                let x1 = (h.loc.x + h.size.w).max(rect.loc.x + rect.size.w);
                let y1 = (h.loc.y + h.size.h).max(rect.loc.y + rect.size.h);
                Rectangle::new((x0, y0).into(), (x1 - x0, y1 - y0).into())
            }
        });
    }
    hull
}

/// The glass rect for a layer surface, clipped to where it draws
/// (`input_bounds`, surface-local, translated by `surface_loc`).
/// No input bounds (client set no mask: the whole surface is
/// sensitive) keeps the band rect as-is; an empty intersection
/// frosts nothing. Container hosts — a small widget floating in a
/// fixed transparent window — frost their widget, not their sea.
pub fn clipped_layer_glass_rect(
    glass_rect: crate::wm::Rect,
    surface_loc: Point<i32, Logical>,
    input_bounds: Option<Rectangle<i32, Logical>>,
) -> Option<crate::wm::Rect> {
    let Some(bounds) = input_bounds else {
        return Some(glass_rect);
    };
    let band = Rectangle::new(
        (glass_rect.x, glass_rect.y).into(),
        (glass_rect.width as i32, glass_rect.height as i32).into(),
    );
    let drawn = Rectangle::new(
        (bounds.loc.x + surface_loc.x, bounds.loc.y + surface_loc.y).into(),
        bounds.size,
    );
    band.intersection(drawn).map(|r| crate::wm::Rect {
        x: r.loc.x,
        y: r.loc.y,
        width: r.size.w.max(0) as u32,
        height: r.size.h.max(0) as u32,
    })
}

/// Snapshot texture dimensions for a `width`×`height` surface at
/// `downscale`: ceil-divided, never zero, downscale < 1 means 1.
pub fn backdrop_texture_size(width: u32, height: u32, downscale: i32) -> (u32, u32) {
    let ds = downscale.max(1) as u32;
    (width.div_ceil(ds).max(1), height.div_ceil(ds).max(1))
}

/// Cache key for the shared snapshot: every below-stack surface that
/// contributes pixels, with the commit sequence and rect that would
/// change its rendering. Layer commits are not tracked (v1: layer
/// animations behind a frosted window lag until a window commit or
/// rect change refreshes the snapshot).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BackdropKey {
    /// (window id, surface commit seq, x, y, w, h) in logical px.
    pub windows: Vec<(u64, u64, i32, i32, i32, i32)>,
    /// (surface protocol id, commit counter, x, y, w, h) in logical px.
    /// The commit counter is load-bearing: without it a layer surface
    /// that only changes content (awww wallpaper swap, same rect)
    /// never invalidates the snapshot and glass frosts a stale
    /// startup frame forever.
    pub layers: Vec<(u32, CommitCounter, i32, i32, i32, i32)>,
}

impl BackdropKey {
    /// Only the private overlap pass knows which clients are below a window.
    /// The shell cache can contain Kitty itself. No terminal hall of mirrors.
    pub fn requires_layers_only(&self, xray: bool) -> bool {
        xray || !self.windows.is_empty()
    }
}

/// A top layer sits above the entire stack. Window glass switches to the
/// layers-only base whenever this key contains clients (no hall of mirrors).
pub fn snapshot_includes_window(above_windows: bool, focused: bool, eligible: bool) -> bool {
    above_windows || backdrop_source_window(focused, eligible)
}

/// Window-only capture. The focused window stacks above every inactive
/// frosted window, so including it would smear its edges through
/// their frost as a grown ghost shadow (BUG-2026-12-06-FROST-FOCUSED-GHOST);
/// eligible windows are excluded because they sample the snapshot
/// rather than appear in it.
pub fn backdrop_source_window(focused: bool, eligible: bool) -> bool {
    !focused && !eligible
}

/// Whether the cached snapshot is stale for `current`.
pub fn backdrop_needs_refresh(cached: &BackdropKey, current: &BackdropKey) -> bool {
    cached != current
}

struct BackdropShader(GlesTexProgram);

/// Shader inputs for one glass element (e22s01). Pure, so the
/// derivation can be checked without a GL context.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassUniforms {
    pub geo_origin: [f32; 2],
    pub geo_size: [f32; 2],
    pub corner_radius: [f32; 4],
    pub blur_step: [f32; 2],
    /// RGBA normalised; alpha is the tint strength.
    pub tint_color: [f32; 4],
    pub brightness: f32,
    pub contrast: f32,
    pub saturation: f32,
    pub vibrancy: f32,
    pub adaptive_dim: f32,
    pub adaptive_boost: f32,
    pub noise: f32,
    pub fresnel: f32,
    pub specular: f32,
    /// Light direction in shader coords (y down): angle 0 = from the
    /// top (0,-1), 90 = from the right (1,0), clockwise.
    pub specular_dir: [f32; 2],
    pub chromatic: f32,
    pub refraction: f32,
    pub refraction_spread: f32,
    pub bevel: f32,
    /// Bevel light direction, same convention as specular_dir.
    pub bevel_dir: [f32; 2],
    /// Alpha-mask mode (layer glass): 1 samples `mask_tex`/`mask_blur_tex`
    /// for coverage and rim instead of the rounded-rect SDF. The mask is
    /// the surface's own rendered alpha, so glass follows the painted
    /// shape (pill, bubble) rather than its bounding rect.
    pub use_mask: i32,
    /// Mask texture size in physical px (the surface rect it covers).
    pub mask_size: [f32; 2],
    /// Element fraction from smithay's `v_coords`: the inner snapshot
    /// element samples a sub-rect of the snapshot texture, so mask UVs
    /// derive from `(v_coords - origin) / scale` — the exact mapping
    /// smithay itself used for this fragment's dst rect.
    pub mask_uv_origin: [f32; 2],
    pub mask_uv_scale: [f32; 2],
}

/// Map a resolved glass look onto shader uniforms. `geometry` is the
/// window's final physical rect; `blur_radius_px` is in destination
/// pixels (tap step derives from it exactly as before e22s01).
pub fn glass_uniforms(
    settings: &GlassSettings,
    geometry: Rectangle<i32, Physical>,
    corners: Corners,
    blur_radius_px: f32,
) -> GlassUniforms {
    let angle = settings.specular_angle.to_radians() as f32;
    GlassUniforms {
        geo_origin: [geometry.loc.x as f32, geometry.loc.y as f32],
        geo_size: [geometry.size.w as f32, geometry.size.h as f32],
        corner_radius: [
            corners.tl as f32,
            corners.tr as f32,
            corners.br as f32,
            corners.bl as f32,
        ],
        blur_step: blur_pass_step(
            geometry.size.w.max(0) as u32,
            geometry.size.h.max(0) as u32,
            blur_radius_px,
        ),
        tint_color: [
            settings.tint[0] as f32 / 255.0,
            settings.tint[1] as f32 / 255.0,
            settings.tint[2] as f32 / 255.0,
            settings.tint[3] as f32 / 255.0,
        ],
        brightness: settings.brightness as f32,
        contrast: settings.contrast as f32,
        saturation: settings.saturation as f32,
        vibrancy: settings.vibrancy as f32,
        adaptive_dim: settings.adaptive_dim as f32,
        adaptive_boost: settings.adaptive_boost as f32,
        noise: settings.noise as f32,
        fresnel: settings.fresnel as f32,
        specular: settings.specular as f32,
        specular_dir: [angle.sin(), -angle.cos()],
        chromatic: settings.chromatic as f32,
        refraction: settings.refraction as f32,
        refraction_spread: settings.refraction_spread as f32,
        bevel: settings.bevel as f32,
        bevel_dir: {
            let a = settings.bevel_angle.to_radians() as f32;
            [a.sin(), -a.cos()]
        },
        use_mask: 0,
        mask_size: [geometry.size.w.max(0) as f32, geometry.size.h.max(0) as f32],
        mask_uv_origin: [0.0, 0.0],
        mask_uv_scale: [1.0, 1.0],
    }
}

/// One blur pass's tap spacing in UV units (e22s02): half the
/// downscaled radius per axis. Two passes at this step approximate
/// a soft gaussian far better than one wide kernel.
pub fn blur_pass_step(tex_w: u32, tex_h: u32, radius_downscaled_px: f32) -> [f32; 2] {
    [
        if tex_w > 0 {
            radius_downscaled_px * 0.5 / tex_w as f32
        } else {
            0.0
        },
        if tex_h > 0 {
            radius_downscaled_px * 0.5 / tex_h as f32
        } else {
            0.0
        },
    ]
}

pub fn glass_scales(mode: Option<Size<i32, Physical>>, scale: f64) -> [f32; 3] {
    let Some(short) = mode.map(|s| s.w.min(s.h)).filter(|n| *n > 0) else {
        return [1.0; 3];
    };
    let resolution = short as f32 / 2160.0;
    let density = scale.max(0.5) as f32 / 1.5;
    [
        (resolution * density).sqrt().clamp(0.4, 1.5),
        resolution.clamp(0.45, 1.35),
        density.clamp(0.65, 2.0),
    ]
}

fn glass_pointer(cursor: Point<f64, Logical>, scale: f64, pixel: f32) -> [f32; 3] {
    let pos = cursor.to_physical(scale);
    [pos.x as f32, pos.y as f32, 120.0 * pixel]
}

fn slab_horizontal_axis(bounds: Rectangle<i32, Physical>) -> [f32; 2] {
    let half_width = bounds.size.w as f32 * 0.5;
    [bounds.loc.x as f32 + half_width, half_width]
}

fn slab_lens(bounds: Rectangle<i32, Physical>, scale: f32, strength: f32) -> [f32; 4] {
    let short = bounds.size.w.min(bounds.size.h);
    if short <= 0 || strength <= 0.0 {
        return [0.0; 4];
    }
    let center = bounds.loc.y as f32 + bounds.size.h as f32 * 0.5;
    let bezel = (short as f32 * 0.42).min(36.0 * scale);
    [center, bezel, scale, 1.0 - (1.0 + 0.08 * strength).recip()]
}

fn edge_detail(glass: &GlassSettings, _frost: (u32, u32), source: (u32, u32)) -> bool {
    // Both textures cover the same scene in normalized UV space; their pixel
    // dimensions need not match (the blur pyramid likes to travel light).
    glass.slab
        && glass.refraction > 0.0
        && glass.refraction_spread > 0.0
        && source.0 > 0
        && source.1 > 0
}

fn glass_uniform_list(u: &GlassUniforms) -> Vec<Uniform<'static>> {
    vec![
        Uniform::new("geo_origin", u.geo_origin),
        Uniform::new("geo_size", u.geo_size),
        Uniform::new("corner_radius", u.corner_radius),
        Uniform::new("blur_step", u.blur_step),
        Uniform::new("tint_color", u.tint_color),
        Uniform::new("brightness", u.brightness),
        Uniform::new("contrast", u.contrast),
        Uniform::new("saturation", u.saturation),
        Uniform::new("vibrancy", u.vibrancy),
        Uniform::new("adaptive_dim", u.adaptive_dim),
        Uniform::new("adaptive_boost", u.adaptive_boost),
        Uniform::new("noise_strength", u.noise),
        Uniform::new("fresnel_strength", u.fresnel),
        Uniform::new("specular_strength", u.specular),
        Uniform::new("specular_dir", u.specular_dir),
        Uniform::new("pointer_light", [0.0_f32; 3]),
        Uniform::new("optics", [1.0_f32; 3]),
        Uniform::new("slab", [0.0_f32; 4]),
        Uniform::new("slab_axis", [0.0_f32; 2]),
        Uniform::new("chromatic_aberration", u.chromatic),
        Uniform::new("refraction_strength", u.refraction),
        Uniform::new("refraction_spread", u.refraction_spread),
        Uniform::new("bevel_strength", u.bevel),
        Uniform::new("bevel_dir", u.bevel_dir),
        Uniform::new("mask_tex", 1i32),
        Uniform::new("edge_tex", 3i32),
        Uniform::new("edge_detail", 0i32),
        Uniform::new("mask_blur_tex", 2i32),
        Uniform::new("use_mask", u.use_mask),
        Uniform::new("mask_size", u.mask_size),
        Uniform::new("mask_uv_origin", u.mask_uv_origin),
        Uniform::new("mask_uv_scale", u.mask_uv_scale),
    ]
}

#[derive(Clone, Copy)]
pub enum FilterPass {
    LiquidDown,
    LiquidUp,
    DistanceX,
    DistanceY,
    SmoothX,
    SmoothY,
}

impl FilterPass {
    fn step(self, size: [f32; 2], radius: f32) -> [f32; 2] {
        let spacing = radius.max(0.0) / 4.0;
        match self {
            Self::LiquidDown | Self::LiquidUp => {
                let tap = if matches!(self, Self::LiquidDown) {
                    spacing * 2.0
                } else {
                    spacing * 0.5
                };
                size.map(|n| tap / n.max(1.0))
            }
            Self::SmoothX => [1.0 / size[0].max(1.0), 0.0],
            Self::SmoothY => [0.0, 1.0 / size[1].max(1.0)],
            Self::DistanceY => [0.0, spacing / size[1].max(1.0)],
            Self::DistanceX => [spacing / size[0].max(1.0), 0.0],
        }
    }
}

fn kawase_size(size: Size<i32, Physical>, level: usize) -> Size<i32, Physical> {
    let divisor = 1 << level;
    let scale = |n: i32| 1 + (n.max(1) - 1) / divisor;
    Size::from((scale(size.w), scale(size.h)))
}

fn kawase_levels(size: Size<i32, Physical>, radius: f32) -> usize {
    if radius <= 0.0 || size.w <= 0 || size.h <= 0 {
        return 0;
    }
    let mut levels = 1;
    while levels < 6 && radius > 8.0 * (1 << (levels - 1)) as f32 {
        levels += 1;
    }
    levels
}

/// Reuse each smaller target on ascent. Never read and write the same texture.
pub fn window_blur<R: AsGlRenderer>(
    renderer: &mut R,
    mut src: GlesTexture,
    levels: &mut Vec<Option<GlesTexture>>,
    output: &mut Option<GlesTexture>,
    size: Size<i32, Physical>,
    radius: f32,
) -> Option<GlesTexture> {
    let count = kawase_levels(size, radius);
    if count == 0 {
        return None;
    }
    levels.resize(count, None);
    let step = radius / (1 << (count - 1)) as f32;
    for (i, dst) in levels.iter_mut().enumerate() {
        src = blur_texture_pass(
            renderer,
            src,
            dst,
            kawase_size(size, i + 1),
            step,
            FilterPass::LiquidDown,
        )?;
    }
    for i in (0..count).rev() {
        let dst = if i == 0 {
            &mut *output
        } else {
            &mut levels[i - 1]
        };
        src = blur_texture_pass(
            renderer,
            src,
            dst,
            kawase_size(size, i),
            step,
            FilterPass::LiquidUp,
        )?;
    }
    Some(src)
}

// Scale 1, normal transform. Smithay defaults a missing crop to the destination
// size, turning the last row and column into accidental stretch wallpaper.
fn filter_rects(
    input: Size<i32, BufferCoords>,
    output: Size<i32, Physical>,
) -> (Rectangle<f64, Logical>, Size<i32, Logical>) {
    let src = input.to_logical(1, Transform::Normal).to_f64();
    (Rectangle::from_size(src), Size::from((output.w, output.h)))
}

/// One filter pass over a whole texture: draws `src`
/// through the backdrop program (identity grading, square corners)
/// into the cached `dst` texture. Runs once per snapshot refresh —
/// the per-window cost afterwards is a single sample. Returns None
/// (callers fall back to per-window taps) if anything GL-side fails.
pub fn blur_texture_pass<R: AsGlRenderer>(
    renderer: &mut R,
    src: GlesTexture,
    dst: &mut Option<GlesTexture>,
    tex_size: Size<i32, Physical>,
    radius_downscaled_px: f32,
    pass: FilterPass,
) -> Option<GlesTexture> {
    let program = program(renderer)?;
    let gl = renderer.gl_renderer();
    if dst
        .as_ref()
        .is_none_or(|tex| tex.width() != tex_size.w as u32 || tex.height() != tex_size.h as u32)
    {
        *dst = Offscreen::<GlesTexture>::create_buffer(
            gl,
            Fourcc::Abgr8888,
            Size::<i32, smithay::utils::Buffer>::from((tex_size.w, tex_size.h)),
        )
        .ok();
    }
    let mut tex = dst.clone()?;
    let geometry = Rectangle::new(Point::from((0, 0)), tex_size);
    let mut u = glass_uniforms(
        &GlassSettings::default(),
        geometry,
        Corners::default(),
        radius_downscaled_px,
    );
    u.blur_step = pass.step(
        [src.width() as f32, src.height() as f32],
        radius_downscaled_px,
    );
    u.use_mask = match pass {
        FilterPass::LiquidDown => 5,
        FilterPass::LiquidUp => 6,
        FilterPass::DistanceX => 3,
        FilterPass::DistanceY => 4,
        FilterPass::SmoothX | FilterPass::SmoothY => 7,
    };
    let (source_rect, destination) = filter_rects(src.size(), tex_size);
    let buffer = TextureBuffer::from_texture(gl, src, 1, Transform::Normal, None);
    let elem = TextureRenderElement::from_texture_buffer(
        (0.0, 0.0),
        &buffer,
        Some(1.0),
        Some(source_rect),
        Some(destination),
        Kind::Unspecified,
    );
    let damage = [Rectangle::from_size(tex_size)];
    {
        let mut target = gl.bind(&mut tex).ok()?;
        let mut frame = gl.render(&mut target, tex_size, Transform::Normal).ok()?;
        let _ = frame.clear(Color32F::TRANSPARENT, &damage);
        frame.override_default_tex_program(program, glass_uniform_list(&u));
        let drawn = draw_render_elements::<GlesRenderer, f64, TextureRenderElement<GlesTexture>>(
            &mut frame,
            1.0,
            &[elem],
            &damage,
        );
        frame.clear_tex_program_override();
        drawn.ok()?;
        let _sync = frame.finish().ok()?;
    }
    Some(tex)
}

fn program<R: AsGlRenderer>(renderer: &mut R) -> Option<GlesTexProgram> {
    if let Some(cached) = renderer
        .gl_renderer()
        .egl_context()
        .user_data()
        .get::<BackdropShader>()
    {
        return Some(cached.0.clone());
    }

    let gl = renderer.gl_renderer();
    let compiled = gl
        .compile_custom_texture_shader(
            BACKDROP_BLUR_SHADER,
            &[
                UniformName::new("geo_origin", UniformType::_2f),
                UniformName::new("geo_size", UniformType::_2f),
                UniformName::new("corner_radius", UniformType::_4f),
                UniformName::new("blur_step", UniformType::_2f),
                UniformName::new("tint_color", UniformType::_4f),
                UniformName::new("brightness", UniformType::_1f),
                UniformName::new("contrast", UniformType::_1f),
                UniformName::new("saturation", UniformType::_1f),
                UniformName::new("vibrancy", UniformType::_1f),
                UniformName::new("adaptive_dim", UniformType::_1f),
                UniformName::new("adaptive_boost", UniformType::_1f),
                UniformName::new("noise_strength", UniformType::_1f),
                UniformName::new("fresnel_strength", UniformType::_1f),
                UniformName::new("specular_strength", UniformType::_1f),
                UniformName::new("specular_dir", UniformType::_2f),
                UniformName::new("pointer_light", UniformType::_3f),
                UniformName::new("optics", UniformType::_3f),
                UniformName::new("slab", UniformType::_4f),
                UniformName::new("slab_axis", UniformType::_2f),
                UniformName::new("chromatic_aberration", UniformType::_1f),
                UniformName::new("refraction_strength", UniformType::_1f),
                UniformName::new("refraction_spread", UniformType::_1f),
                UniformName::new("bevel_strength", UniformType::_1f),
                UniformName::new("bevel_dir", UniformType::_2f),
                UniformName::new("mask_tex", UniformType::_1i),
                UniformName::new("edge_tex", UniformType::_1i),
                UniformName::new("edge_detail", UniformType::_1i),
                UniformName::new("mask_blur_tex", UniformType::_1i),
                UniformName::new("use_mask", UniformType::_1i),
                UniformName::new("mask_size", UniformType::_2f),
                UniformName::new("mask_uv_origin", UniformType::_2f),
                UniformName::new("mask_uv_scale", UniformType::_2f),
            ],
        )
        .map_err(|err| tracing::warn!(?err, "backdrop-blur shader compile failed"))
        .ok()?;

    gl.egl_context()
        .user_data()
        .insert_if_missing(|| BackdropShader(compiled.clone()));
    Some(compiled)
}

/// The downscaled backdrop snapshot texture, drawn blurred and
/// rounded-clipped to the window rect it frosts. Concrete over
/// `TextureRenderElement<GlesTexture>` like `SnapshotElement`, since
/// the multi-renderer’s TextureId is not `GlesTexture`.
pub struct BlurElement {
    inner: TextureRenderElement<smithay::backend::renderer::gles::GlesTexture>,
    program: Option<GlesTexProgram>,
    uniforms: Vec<Uniform<'static>>,
    geometry: Rectangle<i32, Physical>,
    corners: Corners,
    /// Alpha mask of the surface being frosted (layer glass): the
    /// surface's own rendered alpha + a blurred copy for rim falloff.
    /// None = rounded-rect coverage (windows, rect fallback).
    mask: Option<GlesTexture>,
    mask_blur: Option<GlesTexture>,
    edge: Option<GlesTexture>,
}

impl BlurElement {
    /// `geometry` is the window's physical rect (the clip), `inner`
    /// draws the snapshot texture stretched over it.
    /// `blur_radius_px` is the desired blur radius in destination px.
    /// `glass` carries the e22s01 optical terms (identity = plain blur).
    pub fn new<R: AsGlRenderer>(
        renderer: &mut R,
        inner: TextureRenderElement<smithay::backend::renderer::gles::GlesTexture>,
        geometry: Rectangle<i32, Physical>,
        corners: Corners,
        blur_radius_px: f32,
        glass: &GlassSettings,
    ) -> Self {
        let program = program(renderer);
        // Tap spacing in UV space: half the radius, per axis, so the
        // 3x3 kernel spans the requested radius across the element.
        let u = glass_uniforms(glass, geometry, corners, blur_radius_px);
        let uniforms = glass_uniform_list(&u);
        Self {
            inner,
            program,
            uniforms,
            geometry,
            corners,
            mask: None,
            mask_blur: None,
            edge: None,
        }
    }

    pub fn with_edge_detail(
        mut self,
        glass: &GlassSettings,
        frost: (u32, u32),
        raw: Option<&GlesTexture>,
    ) -> Self {
        if let Some(tex) = raw
            && edge_detail(glass, frost, (tex.width(), tex.height()))
            && let Some(flag) = self.uniforms.iter_mut().find(|u| u.name == "edge_detail")
        {
            self.edge = Some(tex.clone());
            flag.value = 1i32.into();
        }
        self
    }

    pub fn with_optics(
        mut self,
        cursor: Point<f64, Logical>,
        scale: f64,
        optics: [f32; 3],
    ) -> Self {
        for u in &mut self.uniforms {
            if u.name == "pointer_light" {
                u.value = glass_pointer(cursor, scale, optics[2]).into();
            } else if u.name == "optics" {
                u.value = optics.into();
            }
        }
        self
    }

    pub fn with_slab(
        mut self,
        settings: &GlassSettings,
        scale: f64,
        painted: Option<Rectangle<i32, Physical>>,
    ) -> Self {
        if settings.slab {
            // The painted panel can occupy only one side of a layer window.
            let bounds = painted.unwrap_or_else(|| Rectangle::from_size(self.geometry.size));
            for u in &mut self.uniforms {
                if u.name == "slab" {
                    u.value = slab_lens(bounds, scale as f32, settings.refraction as f32).into();
                } else if u.name == "slab_axis" {
                    u.value = slab_horizontal_axis(bounds).into();
                }
            }
        }
        self
    }

    /// Subrectangles sample an output-sized texture, not a window-sized one.
    pub fn with_source_scale(mut self, scale: [f32; 2]) -> Self {
        for uniform in &mut self.uniforms {
            if uniform.name == "mask_uv_scale" {
                uniform.value = scale.into();
            }
        }
        self
    }

    /// Switch this element to alpha-mask coverage: `mask` is the
    /// surface rendered alone (its alpha is the shape), `mask_blur`
    /// its interior distance field, both sized to the
    /// element geometry. The shader then frosts exactly the painted
    /// pixels — no bounding-rect corners leaking glass onto wallpaper.
    pub fn with_mask(
        mut self,
        mask: GlesTexture,
        mask_blur: GlesTexture,
        mask_size: Size<i32, Physical>,
        mask_uv_origin: [f32; 2],
        mask_uv_scale: [f32; 2],
    ) -> Self {
        for u in &mut self.uniforms {
            if u.name == "use_mask" {
                u.value = 1i32.into();
            } else if u.name == "mask_size" {
                u.value = [mask_size.w.max(0) as f32, mask_size.h.max(0) as f32].into();
            } else if u.name == "mask_uv_origin" {
                u.value = mask_uv_origin.into();
            } else if u.name == "mask_uv_scale" {
                u.value = mask_uv_scale.into();
            }
        }
        self.mask = Some(mask);
        self.mask_blur = Some(mask_blur);
        self
    }

    fn corner_rects(&self, elem_loc: Point<i32, Physical>) -> [Rectangle<i32, Physical>; 4] {
        let g = self.geometry;
        let tl = self.corners.tl as i32;
        let tr = self.corners.tr as i32;
        let br = self.corners.br as i32;
        let bl = self.corners.bl as i32;
        let mut rects = [
            Rectangle::new(g.loc, Size::from((tl, tl))),
            Rectangle::new(
                Point::from((g.loc.x + g.size.w - tr, g.loc.y)),
                Size::from((tr, tr)),
            ),
            Rectangle::new(
                Point::from((g.loc.x + g.size.w - br, g.loc.y + g.size.h - br)),
                Size::from((br, br)),
            ),
            Rectangle::new(
                Point::from((g.loc.x, g.loc.y + g.size.h - bl)),
                Size::from((bl, bl)),
            ),
        ];
        for rect in &mut rects {
            rect.loc -= elem_loc;
        }
        rects
    }
}

impl Element for BlurElement {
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
        // The shared snapshot's freshness is gated by BackdropKey in
        // the frame path; element damage follows the texture buffer.
        self.inner.damage_since(scale, commit)
    }

    fn opaque_regions(&self, scale: Scale<f64>) -> OpaqueRegions<i32, Physical> {
        // Masked glass covers only the surface's painted alpha; claiming
        // the full rect opaque would starve redraws outside the shape
        // (stale wallpaper ghosts where the pill is not).
        if self.mask.is_some() {
            return OpaqueRegions::default();
        }
        let elem_loc = self.geometry(scale).loc;
        let corners = self.corner_rects(elem_loc);
        let regions: Vec<_> = self.inner.opaque_regions(scale).into_iter().collect();
        OpaqueRegions::from_slice(&Rectangle::subtract_rects_many(regions, corners))
    }

    fn alpha(&self) -> f32 {
        self.inner.alpha()
    }

    fn kind(&self) -> Kind {
        self.inner.kind()
    }
}

impl<R: Renderer + AsGlRenderer> RenderElement<R> for BlurElement {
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
        if let Some(edge) = self.edge.as_ref() {
            use smithay::backend::renderer::gles::ffi;
            let _ = R::gl_frame(frame).with_context(|gl| unsafe {
                gl.ActiveTexture(ffi::TEXTURE3);
                gl.BindTexture(ffi::TEXTURE_2D, edge.tex_id());
                gl.ActiveTexture(ffi::TEXTURE0);
            });
        }
        if let Some(mask) = self.mask.as_ref() {
            // Bind hard alpha + interior distance masks to units 1/2 (the shader's
            // mask_tex samplers); unit 0 stays smithay's source texture.
            let hard = mask.tex_id();
            let blurred = self.mask_blur.as_ref().map_or(0, |t| t.tex_id());
            use smithay::backend::renderer::gles::ffi;
            let _ = R::gl_frame(frame).with_context(|gl| unsafe {
                gl.ActiveTexture(ffi::TEXTURE1);
                gl.BindTexture(ffi::TEXTURE_2D, hard);
                if blurred != 0 {
                    gl.ActiveTexture(ffi::TEXTURE2);
                    gl.BindTexture(ffi::TEXTURE_2D, blurred);
                    // Smithay sets filters only on unit zero. This distance field has
                    // no mipmaps, so the GL default turns every hill into a pancake.
                    gl.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_MIN_FILTER, ffi::LINEAR as i32);
                    for axis in [ffi::TEXTURE_WRAP_S, ffi::TEXTURE_WRAP_T] {
                        gl.TexParameteri(ffi::TEXTURE_2D, axis, ffi::CLAMP_TO_EDGE as i32);
                    }
                }
                gl.ActiveTexture(ffi::TEXTURE0);
            });
        }
        let result = <TextureRenderElement<
            smithay::backend::renderer::gles::GlesTexture,
        > as RenderElement<GlesRenderer>>::draw(
            &self.inner,
            R::gl_frame(frame),
            src,
            dst,
            damage,
            opaque_regions,
        );
        if self.edge.is_some() {
            // The next capture may render into this texture.
            use smithay::backend::renderer::gles::ffi;
            let _ = R::gl_frame(frame).with_context(|gl| unsafe {
                gl.ActiveTexture(ffi::TEXTURE3);
                gl.BindTexture(ffi::TEXTURE_2D, 0);
                gl.ActiveTexture(ffi::TEXTURE0);
            });
        }
        R::gl_frame(frame).clear_tex_program_override();
        if let Err(err) = result {
            tracing::warn!("backdrop blur draw failed: {err:?}");
        }
        Ok(())
    }

    fn underlying_storage(&self, _renderer: &mut R) -> Option<UnderlyingStorage<'_>> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_backdrop_blur_gates_on_config_cases() {
        // (focused, active_opacity, inactive_opacity, radius, app_id, list)
        let listed = vec!["Alacritty".to_string()];
        // Radius off: never blur, whatever else is configured.
        assert!(!window_backdrop_blur_gates_on_config(
            false, 1.0, 0.85, 0.0, "term", &listed
        ));
        assert!(!window_backdrop_blur_gates_on_config(
            true,
            0.85,
            0.7,
            0.0,
            "Alacritty",
            &listed
        ));
        // Inactive + dimmed (inactive opacity < 1): frosted glass.
        assert!(window_backdrop_blur_gates_on_config(
            false, 1.0, 0.7, 24.0, "term", &listed
        ));
        // Inactive but opaque: nothing to frost behind.
        assert!(!window_backdrop_blur_gates_on_config(
            false, 1.0, 1.0, 24.0, "term", &listed
        ));
        // Focused + translucent (active opacity < 1): frosted too.
        assert!(window_backdrop_blur_gates_on_config(
            true, 0.85, 0.7, 24.0, "term", &listed
        ));
        // Focused + opaque + listed app: blurs via the list.
        assert!(window_backdrop_blur_gates_on_config(
            true,
            1.0,
            0.7,
            24.0,
            "Alacritty",
            &listed
        ));
        // Focused + opaque + unlisted: sharp.
        assert!(!window_backdrop_blur_gates_on_config(
            true, 1.0, 0.7, 24.0, "term", &listed
        ));
        // List matching is exact.
        assert!(!window_backdrop_blur_gates_on_config(
            false,
            1.0,
            1.0,
            24.0,
            "Alacritty2",
            &listed
        ));
    }

    #[test]
    fn layer_glass_for_namespace_matches_family_with_colon_fence() {
        let frost = GlassSettings::default();
        let resolved: std::collections::HashMap<String, GlassSettings> =
            [("quickshell".to_string(), frost)].into_iter().collect();
        // Exact family name and every descendant frost alike.
        assert_eq!(
            layer_glass_for_namespace("quickshell", &resolved),
            Some(&frost)
        );
        assert_eq!(
            layer_glass_for_namespace("quickshell:island", &resolved),
            Some(&frost)
        );
        assert_eq!(
            layer_glass_for_namespace("quickshell:island:away", &resolved),
            Some(&frost)
        );
        // The colon is the fence: a longer word sharing the prefix
        // does not wear the family's frost.
        assert_eq!(layer_glass_for_namespace("quickshellian", &resolved), None);
        assert_eq!(layer_glass_for_namespace("myquickshell:x", &resolved), None);
        assert_eq!(layer_glass_for_namespace("waybar", &resolved), None);
        let empty: std::collections::HashMap<String, GlassSettings> =
            std::collections::HashMap::new();
        assert_eq!(layer_glass_for_namespace("quickshell:island", &empty), None);
    }

    #[test]
    fn layer_glass_for_namespace_prefers_exact_then_longest_family() {
        let family = GlassSettings::default();
        let island = GlassSettings {
            brightness: 0.5,
            ..Default::default()
        };
        let resolved: std::collections::HashMap<String, GlassSettings> = [
            ("quickshell".to_string(), family),
            ("quickshell:island".to_string(), island),
        ]
        .into_iter()
        .collect();
        // Exact beats family; family beats nothing; the longest
        // matching family wins for deeper descendants.
        assert_eq!(
            layer_glass_for_namespace("quickshell:island", &resolved),
            Some(&island)
        );
        assert_eq!(
            layer_glass_for_namespace("quickshell:dock", &resolved),
            Some(&family)
        );
        assert_eq!(
            layer_glass_for_namespace("quickshell:island:away", &resolved),
            Some(&island)
        );
    }

    #[test]
    fn input_region_bounds_unions_add_rects() {
        use smithay::wayland::compositor::RectangleKind;
        let rects = vec![
            (
                RectangleKind::Add,
                Rectangle::new((10, 20).into(), (100, 30).into()),
            ),
            (
                RectangleKind::Add,
                Rectangle::new((50, 5).into(), (80, 40).into()),
            ),
            (
                RectangleKind::Subtract,
                Rectangle::new((0, 0).into(), (500, 500).into()),
            ),
        ];
        assert_eq!(
            input_region_bounds(&rects),
            Some(Rectangle::new((10, 5).into(), (120, 45).into()))
        );
        assert_eq!(input_region_bounds(&[]), None);
        assert_eq!(
            input_region_bounds(&[(
                RectangleKind::Subtract,
                Rectangle::new((0, 0).into(), (10, 10).into()),
            )]),
            None,
            "subtract-only hulls nothing"
        );
    }

    #[test]
    fn clipped_layer_glass_rect_follows_the_drawn_area() {
        // The island shape: 860x540 host at top-center, chip (input
        // mask) a 300x34 strip in its middle.
        let host = crate::wm::Rect {
            x: 530,
            y: 0,
            width: 860,
            height: 540,
        };
        let chip = Rectangle::new((280, 0).into(), (300, 34).into());
        assert_eq!(
            clipped_layer_glass_rect(host, (530, 0).into(), Some(chip)),
            Some(crate::wm::Rect {
                x: 810,
                y: 0,
                width: 300,
                height: 34,
            })
        );
        // No mask set: the whole surface is sensitive, frost as today.
        assert_eq!(
            clipped_layer_glass_rect(host, (530, 0).into(), None),
            Some(host)
        );
        // Mask outside the band rect: nothing drawn, nothing frosted.
        let away = Rectangle::new((0, 600).into(), (100, 100).into());
        assert_eq!(
            clipped_layer_glass_rect(host, (530, 0).into(), Some(away)),
            None
        );
    }

    #[test]
    fn backdrop_capture_wanted_includes_layer_only_frames() {
        // Windows were the only reason to capture; a bare desktop
        // whose layers want glass must capture too.
        assert!(backdrop_capture_wanted(true, false));
        assert!(backdrop_capture_wanted(false, true));
        assert!(backdrop_capture_wanted(true, true));
        assert!(!backdrop_capture_wanted(false, false));
    }

    #[test]
    fn backdrop_texture_size_downscales_with_floor() {
        assert_eq!(backdrop_texture_size(1920, 1080, 4), (480, 270));
        assert_eq!(
            backdrop_texture_size(101, 53, 4),
            (26, 14),
            "rounds up, never zero"
        );
        assert_eq!(backdrop_texture_size(2, 2, 4), (1, 1));
        assert_eq!(
            backdrop_texture_size(800, 600, 0),
            (800, 600),
            "downscale < 1 means 1"
        );
    }

    #[test]
    fn window_base_rejects_shared_scene_with_clients() {
        let mut key = BackdropKey::default();
        assert!(!key.requires_layers_only(false));
        assert!(key.requires_layers_only(true));
        key.windows.push((2, 1, 0, 0, 900, 600));
        assert!(key.requires_layers_only(false));
    }

    #[test]
    fn blur_rects_skip_undamaged_regions() {
        // The cache contract (e18s02t4): identical keys reuse the
        // snapshot — no re-render, no alloc, no fence. Any commit or
        // rect change in the below-stack invalidates it.
        let base = BackdropKey {
            windows: vec![(7, 42, 100, 50, 800, 600)],
            layers: vec![(3, CommitCounter::default(), 0, 0, 1920, 40)],
        };
        assert!(
            !backdrop_needs_refresh(&base, &base.clone()),
            "unchanged backdrop reuses the snapshot"
        );
        let mut committed = base.clone();
        committed.windows[0].1 = 43;
        assert!(
            backdrop_needs_refresh(&base, &committed),
            "a new client commit under the frost refreshes"
        );
        let mut moved = base.clone();
        moved.windows[0].2 = 120;
        assert!(
            backdrop_needs_refresh(&base, &moved),
            "a moved below-window refreshes"
        );
        let mut layer_moved = base.clone();
        layer_moved.layers[0].4 = 48;
        assert!(
            backdrop_needs_refresh(&base, &layer_moved),
            "a layer rect change refreshes"
        );
        let empty = BackdropKey::default();
        assert!(
            backdrop_needs_refresh(&empty, &base),
            "the first eligible frame snapshots"
        );
        assert!(!backdrop_needs_refresh(&empty, &BackdropKey::default()));
    }

    // e22s01 — uniform derivation carries grading and edge terms.
    #[test]
    fn slab_edge_accepts_a_scaled_raw_snapshot() {
        let size = (1920, 1200);
        let mut glass = GlassSettings {
            slab: true,
            refraction: 1.0,
            ..Default::default()
        };
        assert!(edge_detail(&glass, size, size));
        assert!(edge_detail(&glass, size, (480, 300)));
        assert!(!edge_detail(&glass, size, (0, 300)));
        glass.refraction = 0.0;
        assert!(!edge_detail(&glass, size, size));
        glass.refraction = 1.0;
        glass.slab = false;
        assert!(!edge_detail(&glass, size, size));
    }

    #[test]
    fn slab_horizontal_axis_tracks_the_painted_panel() {
        let panel = Rectangle::new((80, 42).into(), (360, 352).into());
        assert_eq!(slab_horizontal_axis(panel), [260.0, 180.0]);
        let narrow = Rectangle::new((50, 4).into(), (1, 26).into());
        assert_eq!(slab_horizontal_axis(narrow), [50.5, 0.5]);
    }

    #[test]
    fn slab_lens_centers_on_painted_bounds_and_caps_bezel() {
        let bar = Rectangle::new((50, 4).into(), (300, 26).into());
        let [center, bezel, scale, shift] = slab_lens(bar, 1.0, 1.0);
        assert_eq!((center, scale), (17.0, 1.0));
        assert!((bezel - 10.92).abs() < 0.001);
        assert!(((1.0 - shift) * 1.08 - 1.0).abs() < 0.0001);
        let window = Rectangle::from_size((1898, 1141).into());
        assert_eq!(slab_lens(window, 1.5, 1.0)[1], 54.0);
        assert_eq!(slab_lens(window, 1.0, 0.0), [0.0; 4]);
    }

    #[test]
    fn glass_scales_separate_lens_dispersion_and_hairlines() {
        assert_eq!(glass_scales(None, 1.0), [1.0; 3]);
        assert_eq!(glass_scales(Some((3840, 2160).into()), 1.5), [1.0; 3]);
        let [lens, split, pixel] = glass_scales(Some((1920, 1200).into()), 1.0);
        assert!((lens - 0.60858).abs() < 0.0001);
        assert!((split - 0.55556).abs() < 0.0001);
        assert!((pixel - 0.66667).abs() < 0.0001);
    }

    #[test]
    fn glass_pointer_tracks_cursor_at_fractional_scale() {
        let cursor = Point::from((80.0, 36.0));
        assert_eq!(glass_pointer(cursor, 1.25, 5.0 / 6.0), [100.0, 45.0, 100.0]);
    }

    #[test]
    fn glass_uniforms_carry_grading_and_tint() {
        let mut settings =
            crate::lua_state::resolve_glass(&crate::wm::DecorationConfig::default(), None);
        settings.tint = [200, 80, 80, 120];
        settings.brightness = 0.8;
        settings.specular = 0.9;
        settings.specular_angle = 90.0;
        settings.bevel = 0.6;
        settings.bevel_angle = 315.0;
        settings.chromatic = 0.5;
        settings.refraction = 0.6;
        let geometry = Rectangle::new(Point::from((10, 20)), Size::from((100, 30)));
        let corners = Corners {
            tl: 4,
            tr: 4,
            br: 0,
            bl: 0,
        };
        let u = glass_uniforms(&settings, geometry, corners, 24.0);
        assert_eq!(u.geo_origin, [10.0, 20.0]);
        assert_eq!(u.geo_size, [100.0, 30.0]);
        assert_eq!(u.corner_radius, [4.0, 4.0, 0.0, 0.0]);
        assert_eq!(
            u.tint_color,
            [200.0 / 255.0, 80.0 / 255.0, 80.0 / 255.0, 120.0 / 255.0]
        );
        assert!((u.brightness - 0.8).abs() < 1e-6);
        assert!((u.chromatic - 0.5).abs() < 1e-6);
        assert!((u.refraction - 0.6).abs() < 1e-6);
        // 90 degrees clockwise from the top = light from the right.
        assert!(u.specular_dir[0] > 0.99 && u.specular_dir[1].abs() < 0.01);
        // Bevel: 315 degrees = top-left light, lit line on top/left.
        assert!((u.bevel - 0.6).abs() < 1e-6);
        assert!(u.bevel_dir[0] < -0.7 && u.bevel_dir[1] < -0.7);
        assert_eq!(u.blur_step, [24.0 * 0.5 / 100.0, 24.0 * 0.5 / 30.0]);
        // Mask mode defaults off (rect SDF); BlurElement::with_mask is
        // the only door to alpha-shaped coverage.
        assert_eq!(u.use_mask, 0);
        assert_eq!(u.mask_size, [100.0, 30.0]);
    }

    // e22s02 — per-pass tap step on the downscaled snapshot texture.
    #[test]
    fn kawase_maps_full_source_in_both_directions() {
        for (input, output) in [
            ((1920, 1200), (960, 600)),
            ((960, 600), (1920, 1200)),
            ((960, 540), (1919, 1079)),
        ] {
            let (src, dst) = filter_rects(input.into(), output.into());
            assert_eq!(
                src,
                Rectangle::from_size(Size::from((input.0 as f64, input.1 as f64)))
            );
            assert_eq!(dst, Size::from(output));
        }
    }

    #[test]
    fn window_kawase_tracks_radius_and_odd_sizes() {
        let size = Size::from((1919, 1079));
        assert_eq!(kawase_levels(size, 0.0), 0);
        assert_eq!(kawase_levels(size, 6.0), 1);
        assert_eq!(kawase_levels(size, 8.0), 1);
        assert_eq!(kawase_levels(size, 24.0), 3);
        assert_eq!(kawase_levels(size, 512.0), 6);
        assert_eq!(kawase_size(size, 1), Size::from((960, 540)));
        assert_eq!(kawase_size(Size::from((1, 3)), 2), Size::from((1, 1)));
    }

    #[test]
    fn liquid_taps_follow_source_resolution() {
        assert_eq!(
            FilterPass::LiquidDown.step([1920., 1080.], 6.),
            [3. / 1920., 3. / 1080.]
        );
        assert_eq!(
            FilterPass::LiquidUp.step([960., 540.], 6.),
            [0.75 / 960., 0.75 / 540.]
        );
    }

    #[test]
    fn glass_filter_offsets_are_in_source_pixels() {
        let size = [1920.0, 48.0];
        assert_eq!(FilterPass::DistanceX.step(size, 8.0), [2.0 / 1920.0, 0.0]);
        assert_eq!(FilterPass::DistanceY.step(size, 8.0), [0.0, 2.0 / 48.0]);
        assert_eq!(FilterPass::DistanceX.step(size, 0.0), [0.0; 2]);
    }

    #[test]
    fn blur_pass_step_scales_with_radius() {
        // Half the downscaled radius per axis, in UV units.
        assert_eq!(blur_pass_step(480, 270, 6.0), [3.0 / 480.0, 3.0 / 270.0]);
        assert_eq!(blur_pass_step(480, 270, 0.0), [0.0, 0.0]);
        assert_eq!(
            blur_pass_step(0, 0, 6.0),
            [0.0, 0.0],
            "no divide-by-zero NaNs"
        );
        let bigger = blur_pass_step(960, 540, 6.0);
        let step = blur_pass_step(480, 270, 6.0);
        assert!(bigger[0] < step[0] && bigger[1] < step[1]);
    }

    #[test]
    fn shell_lens_keeps_focused_clients_out_of_window_frost() {
        for eligible in [true, false] {
            assert!(snapshot_includes_window(true, true, eligible));
            assert!(!snapshot_includes_window(false, true, eligible));
        }
        assert!(snapshot_includes_window(true, false, true));
        let mut key = BackdropKey::default();
        key.windows.push((1, 1, 0, 0, 800, 600));
        assert!(key.requires_layers_only(false));
        let mut next = key.clone();
        next.windows[0].1 += 1;
        assert!(backdrop_needs_refresh(&key, &next));
    }

    #[test]
    fn shell_lens_smooths_one_texel_per_axis() {
        let size = [320.0, 80.0];
        assert_eq!(FilterPass::SmoothX.step(size, 0.0), [1.0 / 320.0, 0.0]);
        assert_eq!(FilterPass::SmoothY.step(size, 0.0), [0.0, 1.0 / 80.0]);
    }

    #[test]
    fn backdrop_source_window_excludes_focused() {
        // BUG-2026-12-06-FROST-FOCUSED-GHOST: the focused window stacks
        // above every inactive frosted window, so it must never be a
        // backdrop source — its smeared edges read as a grown shadow.
        assert!(
            !backdrop_source_window(true, false),
            "focused windows never contribute to the backdrop"
        );
        assert!(!backdrop_source_window(true, true));
        assert!(
            !backdrop_source_window(false, true),
            "eligible (frosted) windows never contribute either"
        );
        assert!(
            backdrop_source_window(false, false),
            "plain inactive windows are the backdrop"
        );
    }
}
