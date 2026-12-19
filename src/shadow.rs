//! Soft window drop shadows.
//!
//! One GPU pixel-shader quad per window, drawn *under* the window so only the
//! halo outside its frame is visible. The profile lives in `shadow.frag`: a
//! logistic falloff from opaque inside to nothing far outside, which reads as
//! depth instead of as a painted drop shadow.
//!
//! Geometry is pure and tested here; the shader program is compiled once and
//! cached in the EGL context exactly like `border.rs`.

use smithay::backend::renderer::gles::{GlesPixelProgram, Uniform, UniformName, UniformType};
use smithay::utils::{Physical, Rectangle};

use crate::pixel::PixelElement;
use crate::rounded_surface::AsGlRenderer;
use crate::rounding::Corners;
use crate::wm::Rect;

static SHADOW_SHADER: &str = include_str!("shaders/shadow.frag");

/// How far the shader quad reaches past the window shape, in multiples of the
/// blur radius. The shader fades to zero by 2.5x, so 2.6 leaves a little air.
const SPREAD_FACTOR: f32 = 2.6;

/// Maximum blur accepted by `shadow_geometry`. Anything wider is not a shadow,
/// it is a fog bank, and it would allocate an enormous quad per window.
pub const MAX_BLUR: u32 = 256;

struct ShadowShader(GlesPixelProgram);

fn program<R: AsGlRenderer>(renderer: &mut R) -> Option<GlesPixelProgram> {
    if let Some(cached) = renderer
        .gl_renderer()
        .egl_context()
        .user_data()
        .get::<ShadowShader>()
    {
        return Some(cached.0.clone());
    }

    let gl = renderer.gl_renderer();
    let compiled = gl
        .compile_custom_pixel_shader(
            SHADOW_SHADER,
            &[
                UniformName::new("color", UniformType::_3f),
                UniformName::new("radius", UniformType::_4f),
                UniformName::new("shape", UniformType::_4f),
                UniformName::new("frame_origin", UniformType::_2f),
                UniformName::new("blur", UniformType::_1f),
            ],
        )
        .map_err(|err| tracing::warn!(?err, "shadow shader compile failed"))
        .ok()?;

    gl.egl_context()
        .user_data()
        .insert_if_missing(|| ShadowShader(compiled.clone()));
    Some(compiled)
}

/// The quad and the window shape inside it, both in logical pixels.
///
/// `element` is the full shadow quad; `shape` is (x, y, w, h) of the window
/// frame relative to the quad's top-left, offset by the configured drop.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShadowGeometry {
    frame_origin: [f32; 2],
    pub element: Rect,
    pub shape: [f32; 4],
    pub radius: [f32; 4],
    pub blur: f32,
}

/// Fit one shadow around `frame` (the decorated window rect). Returns `None`
/// when there is nothing to draw: zero blur, a zero-sized frame, or a frame
/// that would overflow the coordinate range.
pub fn shadow_geometry(
    frame: Rect,
    corners: Corners,
    blur: u32,
    offset: (i32, i32),
) -> Option<ShadowGeometry> {
    if blur == 0 || frame.width == 0 || frame.height == 0 {
        return None;
    }
    let blur = blur.min(MAX_BLUR);
    let spread = (blur as f32 * SPREAD_FACTOR).ceil() as i32;

    let w = frame.width as i32;
    let h = frame.height as i32;
    // The shadow shape is the window frame shifted by the drop. The quad is
    // the union of both, plus the blur tail on every side, so a negative or
    // zero offset needs no special case.
    let shape_x = frame.x.checked_add(offset.0)?;
    let shape_y = frame.y.checked_add(offset.1)?;
    let left = frame.x.min(shape_x).checked_sub(spread)?;
    let top = frame.y.min(shape_y).checked_sub(spread)?;
    let right = frame.x.max(shape_x).checked_add(w)?.checked_add(spread)?;
    let bottom = frame.y.max(shape_y).checked_add(h)?.checked_add(spread)?;

    Some(ShadowGeometry {
        frame_origin: [(frame.x - left) as f32, (frame.y - top) as f32],
        element: Rect {
            x: left,
            y: top,
            width: (right - left) as u32,
            height: (bottom - top) as u32,
        },
        shape: [
            (shape_x - left) as f32,
            (shape_y - top) as f32,
            w as f32,
            h as f32,
        ],
        radius: [
            corners.tl as f32,
            corners.tr as f32,
            corners.br as f32,
            corners.bl as f32,
        ],
        blur: blur as f32,
    })
}

/// Whether `namespace` is on the layer-shadow skip list. Entries name
/// namespace *families*: `quickshell` skips the bare namespace and every
/// `quickshell:...` descendant, but never `quickshellian` — the colon is
/// the fence. (The e16 exact list named island/islandAway/… and missed
/// every surface actually deployed, settings-card included; exact names
/// are how pill surfaces sneak back in.)
pub fn layer_shadow_skipped(namespace: &str, skip: &[String]) -> bool {
    skip.iter().any(|entry| {
        namespace == entry
            || namespace
                .strip_prefix(entry.as_str())
                .is_some_and(|rest| rest.starts_with(':'))
    })
}

/// Whether `frame` encloses the whole `output` rect. A wallpaper layer
/// filling the screen would cast its halo entirely offscreen, so the
/// caller skips the quad instead of paying full-screen prices for
/// invisible fog. A zero-size output (unknown mode) is covered by
/// nothing, so shadows still show over a mode-less output.
pub fn layer_covers_output(frame: Rect, output: Rect) -> bool {
    if output.width == 0 || output.height == 0 {
        return false;
    }
    let right = |r: Rect| r.x as i64 + r.width as i64;
    let bottom = |r: Rect| r.y as i64 + r.height as i64;
    frame.x <= output.x
        && frame.y <= output.y
        && right(frame) >= right(output)
        && bottom(frame) >= bottom(output)
}

/// Whether `frame` occupies nearly the whole output height while
/// touching its top or bottom edge. Such surfaces are containers
/// (reservation strips, OSD shells, drawer reservoirs sized to the
/// tallest the panel can ever get) whose visible component floats
/// inside them — a rect shadow around the container bands the whole
/// vertical screen, so callers skip it. The 90% bar leaves genuinely
/// tall-but-floating panels and short drawers shadowed. A zero-size
/// output (unknown mode) is spanned by nothing.
pub fn layer_spans_near_full_height(frame: Rect, output: Rect) -> bool {
    if output.height == 0 {
        return false;
    }
    let frame_bottom = frame.y as i64 + frame.height as i64;
    let output_bottom = output.y as i64 + output.height as i64;
    let touches_edge = frame.y <= output.y || frame_bottom >= output_bottom;
    touches_edge && (frame.height as i64) * 10 >= (output.height as i64) * 9
}

/// The full layer-shadow decision in one pure call (e16s01): `None` when
/// shadows are off, the namespace is skipped, the frame covers the
/// output, or the frame spans nearly its full height at an edge;
/// otherwise the square-cornered geometry behind the surface.
/// Keeping every gate here means the render loop never branches on
/// policy — it just asks, and draws what it is given.
#[allow(clippy::too_many_arguments)]
pub fn layer_shadow_geometry(
    frame: Rect,
    output: Rect,
    namespace: &str,
    skip: &[String],
    enabled: bool,
    blur: u32,
    offset: (i32, i32),
    corner_radius: u32,
) -> Option<ShadowGeometry> {
    if !enabled
        || layer_shadow_skipped(namespace, skip)
        || layer_covers_output(frame, output)
        || layer_spans_near_full_height(frame, output)
    {
        return None;
    }
    let mut geometry = shadow_geometry(frame, Corners::all(corner_radius), blur, offset)?;
    // A layer's bounding box need not follow its painted silhouette.
    geometry.frame_origin = [-1.0; 2];
    Some(geometry)
}

/// The shader inputs for one shadow. Pure, so it can be checked without a GL
/// context.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShadowUniforms {
    pub frame_origin: [f32; 2],
    pub color: [f32; 3],
    pub radius: [f32; 4],
    pub shape: [f32; 4],
    pub blur: f32,
}

pub fn shadow_uniforms(geometry: &ShadowGeometry, color: [u8; 4]) -> ShadowUniforms {
    ShadowUniforms {
        frame_origin: geometry.frame_origin,
        color: [
            color[0] as f32 / 255.0,
            color[1] as f32 / 255.0,
            color[2] as f32 / 255.0,
        ],
        radius: geometry.radius,
        shape: geometry.shape,
        blur: geometry.blur,
    }
}

/// Build the shadow element. `alpha` is an extra multiplier for presence
/// animations (fade in/out); the colour's own alpha is folded in here too.
pub fn shadow_element<R: AsGlRenderer>(
    renderer: &mut R,
    geometry: &ShadowGeometry,
    color: [u8; 4],
    alpha: f32,
) -> Option<PixelElement> {
    let program = program(renderer)?;
    let u = shadow_uniforms(geometry, color);
    let uniforms = vec![
        Uniform::new("color", u.color),
        Uniform::new("radius", u.radius),
        Uniform::new("shape", u.shape),
        Uniform::new("frame_origin", u.frame_origin),
        Uniform::new("blur", u.blur),
    ];
    let element_alpha = color[3] as f32 / 255.0 * alpha.clamp(0.0, 1.0);
    let rect = Rectangle::<i32, Physical>::new(
        smithay::utils::Point::from((geometry.element.x, geometry.element.y)),
        smithay::utils::Size::from((
            geometry.element.width as i32,
            geometry.element.height as i32,
        )),
    );
    PixelElement::new(program, rect, element_alpha, uniforms)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame() -> Rect {
        Rect { x: 100, y: 200, width: 400, height: 300 }
    }

    #[test]
    fn quad_surrounds_the_frame_and_its_offset_twin() {
        let g = shadow_geometry(frame(), Corners::all(12), 20, (0, 8)).unwrap();
        let spread = (20.0f32 * SPREAD_FACTOR).ceil() as i32; // 52
        assert_eq!(g.element.x, 100 - spread);
        assert_eq!(g.element.y, 200 - spread, "top of the unshifted frame wins");
        assert_eq!(
            g.element.width as i32,
            400 + 2 * spread,
            "horizontal spread is symmetric for a zero x offset"
        );
        // The shifted shape sits 8px below the frame inside the quad.
        assert_eq!(g.shape, [52.0, 60.0, 400.0, 300.0]);
        assert_eq!(g.radius, [12.0, 12.0, 12.0, 12.0]);
        assert_eq!(g.blur, 20.0);
    }

    #[test]
    fn negative_offset_expands_the_quad_on_that_side() {
        let g = shadow_geometry(frame(), Corners::default(), 10, (-6, -4)).unwrap();
        let spread = (10.0f32 * SPREAD_FACTOR).ceil() as i32; // 26
        assert_eq!(g.element.x, 100 - 6 - spread);
        assert_eq!(g.element.y, 200 - 4 - spread);
        assert_eq!(g.shape[0], spread as f32);
        assert_eq!(g.shape[1], spread as f32);
        assert_eq!(g.element.width as i32, 400 + 6 + 2 * spread);
        assert_eq!(g.element.height as i32, 300 + 4 + 2 * spread);
    }

    #[test]
    fn zero_blur_or_empty_frame_draws_nothing() {
        assert!(shadow_geometry(frame(), Corners::all(12), 0, (0, 8)).is_none());
        let empty = Rect { width: 0, height: 0, ..frame() };
        assert!(shadow_geometry(empty, Corners::all(12), 20, (0, 8)).is_none());
    }

    #[test]
    fn blur_is_capped_so_a_config_typo_cannot_allocate_a_fog_bank() {
        let g = shadow_geometry(frame(), Corners::default(), MAX_BLUR + 1, (0, 0)).unwrap();
        assert_eq!(g.blur, MAX_BLUR as f32);
    }

    #[test]
    fn uniforms_normalise_colour_and_keep_geometry() {
        let g = shadow_geometry(frame(), Corners::all(5), 16, (2, 3)).unwrap();
        let u = shadow_uniforms(&g, [0, 0, 0, 150]);
        assert_eq!(u.color, [0.0, 0.0, 0.0]);
        assert_eq!(u.radius, g.radius);
        assert_eq!(u.shape, g.shape);
        assert_eq!(u.frame_origin, [g.shape[0] - 2.0, g.shape[1] - 3.0]);
        assert_eq!(u.blur, 16.0);
    }

    #[test]
    fn layer_shadow_skipped_matches_exact_list() {
        let defaults: Vec<String> = ["quickshell", "ambxst"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        assert!(
            layer_shadow_skipped("quickshell", &defaults),
            "the bare family name skips itself"
        );
        assert!(layer_shadow_skipped("quickshell:island", &defaults));
        assert!(
            layer_shadow_skipped("quickshell:settings-card", &defaults),
            "family members skip too — settings-card snuck past the exact list"
        );
        assert!(layer_shadow_skipped(
            "quickshell:notification-toasts",
            &defaults
        ));
        assert!(
            layer_shadow_skipped("ambxst:reservation:left", &defaults),
            "the ambxst family ships skipped too"
        );
        assert!(
            !layer_shadow_skipped("quickshellian", &defaults),
            "no match across the colon boundary"
        );
        assert!(!layer_shadow_skipped("myquickshell:x", &defaults));
        assert!(!layer_shadow_skipped("waybar", &defaults));
        assert!(
            !layer_shadow_skipped("quickshell:island", &[]),
            "an empty list skips nothing"
        );
        let custom = vec!["waybar".to_string()];
        assert!(layer_shadow_skipped("waybar", &custom));
        assert!(
            layer_shadow_skipped("waybar:panel", &custom),
            "families apply to custom lists too"
        );
        assert!(!layer_shadow_skipped("waybarista", &custom));
        assert!(
            !layer_shadow_skipped("quickshell:island", &custom),
            "a replacement list no longer skips the defaults"
        );
    }

    #[test]
    fn layer_covers_output_detects_fullscreen_layer() {
        let output = Rect { x: 100, y: 50, width: 1920, height: 1080 };
        assert!(layer_covers_output(output, output));
        assert!(
            layer_covers_output(Rect { x: 0, y: 0, width: 3000, height: 2000 }, output),
            "a frame enclosing the output covers it"
        );
        assert!(
            !layer_covers_output(Rect { x: 100, y: 50, width: 1920, height: 32 }, output),
            "a top bar does not cover the output"
        );
        assert!(
            !layer_covers_output(Rect { x: 120, y: 50, width: 1920, height: 1080 }, output),
            "shifted right leaves an uncovered strip"
        );
        assert!(
            !layer_covers_output(Rect { x: 100, y: 60, width: 1920, height: 1080 }, output),
            "shifted down leaves an uncovered strip"
        );
        let unknown = Rect { x: 100, y: 50, width: 0, height: 0 };
        assert!(
            !layer_covers_output(output, unknown),
            "an unknown (zero-size) output is covered by nothing"
        );
    }

    #[test]
    fn layer_shadow_geometry_gates_on_skip_cover_and_enable() {
        let output = Rect { x: 0, y: 0, width: 1920, height: 1080 };
        let bar = Rect { x: 0, y: 0, width: 1920, height: 32 };
        let skip: Vec<String> = vec!["quickshell:island".to_string()];

        let g = layer_shadow_geometry(bar, output, "waybar", &skip, true, 20, (0, 8), 0)
            .expect("a bar layer earns its shadow");
        assert_eq!(g.radius, [0.0, 0.0, 0.0, 0.0], "layer shadows are square");
        assert_eq!(g.blur, 20.0);

        assert!(
            layer_shadow_geometry(bar, output, "quickshell:island", &skip, true, 20, (0, 8), 0)
                .is_none(),
            "a skipped namespace gets no square halo around its pill"
        );
        assert!(
            layer_shadow_geometry(output, output, "waybar", &skip, true, 20, (0, 8), 0).is_none(),
            "a wallpaper covering the output gets no offscreen halo"
        );
        assert!(
            layer_shadow_geometry(bar, output, "waybar", &skip, false, 20, (0, 8), 0).is_none(),
            "the global shadow switch governs layers too"
        );
        assert!(
            layer_shadow_geometry(bar, output, "waybar", &skip, true, 0, (0, 8), 0).is_none(),
            "zero blur draws nothing, same as windows"
        );
        assert!(
            layer_shadow_geometry(bar, output, "quickshell:island", &[], true, 20, (0, 8), 0)
                .is_some(),
            "an empty skip list shadows even the island"
        );

        let full_height_strip = Rect { x: 1620, y: 0, width: 300, height: 1080 };
        assert!(
            layer_shadow_geometry(full_height_strip, output, "somepanel", &[], true, 20, (0, 8), 0)
                .is_none(),
            "a frame spanning the full height gets no vertical shadow band, whatever its namespace"
        );

        // Drawer reservoirs: surface is sized to the tallest the
        // panel can ever get (tacit sidebarRight: screen minus the
        // bar band), anchored under the bar to the bottom edge,
        // with the visible panel animating inside it. A shadow
        // around the reservoir bands the whole vertical screen.
        let drawer_reservoir = Rect { x: 1520, y: 40, width: 400, height: 1040 };
        assert!(
            layer_shadow_geometry(drawer_reservoir, output, "somedrawer", &[], true, 20, (0, 8), 0)
                .is_none(),
            "a near-full-height drawer reservoir touching the bottom gets no shadow band"
        );
        let floating_tall_panel = Rect { x: 1400, y: 100, width: 400, height: 900 };
        assert!(
            layer_shadow_geometry(floating_tall_panel, output, "somedrawer", &[], true, 20, (0, 8), 0)
                .is_some(),
            "a tall panel floating clear of both edges still earns its shadow"
        );
        let drawer_460 = Rect { x: 1400, y: 48, width: 340, height: 472 };
        assert!(
            layer_shadow_geometry(drawer_460, output, "somedrawer", &[], true, 20, (0, 8), 0).is_some(),
            "a genuinely short drawer (460 px class) still earns its shadow"
        );
        assert!(
            layer_shadow_geometry(bar, output, "somepanel", &[], true, 20, (0, 8), 0).is_some(),
            "a full-width short bar still earns its shadow"
        );
    }
}
