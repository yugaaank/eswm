// e22s01 liquid glass over the shared backdrop snapshot: gaussian
// blur sample, then optical terms — edge refraction toward the
// window center, chromatic split at the rim, fresnel glow, angled
// specular light, frosted grain, color grading and tint — masked to
// the per-corner rounded rect (same SDF coverage as
// rounded_surface.frag). Every term defaults to identity, so the
// pre-e22 frost is reproduced bit-for-bit in behavior.
//
// Interior pixels pay one blur sample; the rim band (within the
// edge falloff) is the only place refraction/chromatic fetch extra
// taps. Blur itself is baked per-window here until e22s02 moves it
// into the shared snapshot refresh.
//
// Uniforms supplied by smithay: `tex`, `alpha`, `v_coords`.
// Additional: `geo_origin`, `geo_size`, `corner_radius` (tl, tr, br,
// bl), `blur_step`, `tint_color` (rgba; a = strength), `brightness`,
// `contrast`, `saturation`, `vibrancy`, `adaptive_dim`,
// `adaptive_boost`, `noise_strength`, `fresnel_strength`,
// `specular_strength`, `specular_dir` (y-down, 0deg = from top),
// `chromatic_aberration`, `refraction_strength`, `refraction_spread`.

precision highp float;

uniform sampler2D tex;
uniform float alpha;
varying vec2 v_coords;

uniform vec2 geo_origin;
uniform vec2 geo_size;
uniform vec4 corner_radius;
uniform vec2 blur_step;
uniform vec4 tint_color;
uniform float brightness;
uniform float contrast;
uniform float saturation;
uniform float vibrancy;
uniform float adaptive_dim;
uniform float adaptive_boost;
uniform float noise_strength;
uniform float fresnel_strength;
uniform float specular_strength;
uniform vec2 specular_dir;
uniform float chromatic_aberration;
uniform float refraction_strength;
uniform float refraction_spread;
uniform float bevel_strength;
uniform vec2 bevel_dir;
// Alpha-mask mode (layer glass): mask_tex is the frosted surface's own
// rendered alpha, mask_blur_tex a blurred copy for rim falloff. Coverage
// and rim then follow the painted shape, not this rect.
uniform sampler2D mask_tex;
uniform sampler2D mask_blur_tex;
uniform int use_mask;
uniform vec2 mask_size;
uniform vec2 mask_uv_origin;
uniform vec2 mask_uv_scale;

const vec3 LUMA = vec3(0.2126, 0.7152, 0.0722);

float rounding_alpha(vec2 coords, vec2 size, vec4 radius) {
    vec2 center;
    float r;

    if (coords.x < radius.x && coords.y < radius.x) {
        r = radius.x;
        center = vec2(r, r);
    } else if (size.x - radius.y < coords.x && coords.y < radius.y) {
        r = radius.y;
        center = vec2(size.x - r, r);
    } else if (size.x - radius.z < coords.x && size.y - radius.z < coords.y) {
        r = radius.z;
        center = vec2(size.x - r, size.y - r);
    } else if (coords.x < radius.w && size.y - radius.w < coords.y) {
        r = radius.w;
        center = vec2(r, size.y - r);
    } else {
        return 1.0;
    }

    float dist = distance(coords, center);
    return 1.0 - smoothstep(r - 0.5, r + 0.5, dist);
}

vec4 blur_sample(vec2 uv) {
    vec2 s = blur_step;
    vec4 c = texture2D(tex, uv) * 4.0;
    c += texture2D(tex, uv + vec2( s.x, 0.0)) * 2.0;
    c += texture2D(tex, uv + vec2(-s.x, 0.0)) * 2.0;
    c += texture2D(tex, uv + vec2(0.0,  s.y)) * 2.0;
    c += texture2D(tex, uv + vec2(0.0, -s.y)) * 2.0;
    c += texture2D(tex, uv + vec2( s.x,  s.y)) * 1.0;
    c += texture2D(tex, uv + vec2(-s.x,  s.y)) * 1.0;
    c += texture2D(tex, uv + vec2( s.x, -s.y)) * 1.0;
    c += texture2D(tex, uv + vec2(-s.x, -s.y)) * 1.0;
    return c / 16.0;
}

void main() {
    if (alpha <= 0.0) {
        discard;
    }

    vec2 coords = gl_FragCoord.xy - geo_origin;
    if (coords.x < 0.0 || geo_size.x < coords.x
            || coords.y < 0.0 || geo_size.y < coords.y) {
        discard;
    }
    float coverage = rounding_alpha(coords, geo_size, corner_radius);
    if (coverage <= 0.0) {
        discard;
    }

    // Edge band: rim pixels carry the lens optics, the interior is
    // a single sample. Distance is rectilinear (corner radius is
    // handled by the coverage mask above). BUG-2026-12-07: the band
    // is 12% of the smaller side and lit terms use rim = edge^2, so
    // fresnel/specular hug the border as a thin line instead of
    // washing a broad white gradient into the window. E22 follow-up:
    // band narrowed to 5% — real liquid glass bends light at a thin
    // bezel, not across a sixth of the window.
    float edge_dist = min(min(coords.x, coords.y),
                          min(geo_size.x - coords.x, geo_size.y - coords.y));
    float band = max(min(geo_size.x, geo_size.y) * 0.05, 2.0);
    float edge = 1.0 - smoothstep(0.0, band, edge_dist);
    float rim = edge * edge;
    vec2 to_center = normalize(geo_size * 0.5 - coords + vec2(0.0001));
    vec2 outward = normalize(coords - geo_size * 0.5 + vec2(0.0001));
    // hyprlerp liquidEffect outputs, filled by the mask branch below:
    // Snell-profile refraction displacement (px), its slope for the
    // dispersion gate, and the rim highlight amount.
    vec2 refr_disp_px = vec2(0.0);
    float refr_slope = 0.0;
    float mask_rim = 0.0;

    // Alpha-mask override: coverage is the surface's own alpha, rim
    // peaks inside the outline where the blurred alpha still falls
    // off, and the bevel normal comes from the mask gradient. Mask UV
    // derives from v_coords (smithay's own dst mapping, fraction 0 at
    // the element's top-left) rather than fragcoord math. Empirically
    // (live UAT, two rounds): smithay's offscreen FBO row 0 is the
    // logical top in this pipeline, so v runs with mf.y unflipped —
    // flipping here mirrored the shape inside the surface rect.
    if (use_mask == 1) {
        vec2 msize = max(mask_size, vec2(1.0));
        vec2 mf = (v_coords - mask_uv_origin) / max(mask_uv_scale, vec2(0.0001));
        vec2 muv = vec2(mf.x, mf.y);
        vec2 mc = clamp(muv, 0.0, 1.0);
        float ma = texture2D(mask_tex, mc).a;
        if (ma <= 0.001) {
            discard;
        }
        float mb = texture2D(mask_blur_tex, mc).a;
        // hyprlerp semantics: inside is binary, not the pane's own
        // alpha. Their SDF seeds from alpha>threshold with coverage
        // normalized to 1 inside (shape-color panes paint alpha
        // ~0.24 yet glass there is fully opaque); using raw ma as
        // coverage left the sharp backdrop 58% visible and put the
        // "rim" across the whole pane interior. Normalize both
        // masks by the same ramp: cov reaches 1 just inside the AA
        // edge, rim peaks only in the bezel band where the blurred
        // mask still falls off.
        float cov = smoothstep(0.01, 0.25, ma);
        float mbn = smoothstep(0.01, 0.25, mb);
        coverage = cov;
        rim = clamp(cov * (1.0 - mbn) * 1.6, 0.0, 1.0);
        edge = rim;
        vec2 e = vec2(1.0 / msize.x, 1.0 / msize.y);
        float gx = texture2D(mask_tex, clamp(muv + vec2(e.x, 0.0), 0.0, 1.0)).a
                 - texture2D(mask_tex, clamp(muv - vec2(e.x, 0.0), 0.0, 1.0)).a;
        float gy = texture2D(mask_tex, clamp(muv + vec2(0.0, e.y), 0.0, 1.0)).a
                 - texture2D(mask_tex, clamp(muv - vec2(0.0, e.y), 0.0, 1.0)).a;
        if (length(vec2(gx, gy)) > 0.0001) {
            // Gradient measured in mask UV space (v down with mf.y):
            // outward normal is its negation in the same space.
            outward = normalize(vec2(-gx, -gy));
        }

        // hyprlerp bezel optics (liquidEffect.glsl): u_depth is the
        // blurred-mask stand-in for SDF distance / bezel width (0 at
        // the outline, 1 at bezel depth). The circular-bezel slope
        // profile bends hardest at the edge and flattens inside;
        // Snell refraction through that normal displaces the backdrop
        // sample by up to ~thickness px at the rim, 0 in the interior.
        float u_depth = clamp((mbn - 0.5) * 2.0, 0.0, 1.0);
        float om = 1.0 - u_depth;
        float slope = min((om * sqrt(om)) / sqrt(max(u_depth * (2.0 - u_depth), 0.0001)), 4.0);
        vec2 g_in = -outward;
        vec3 nrm = normalize(vec3(g_in * slope, 1.0));
        vec3 rd = refract(vec3(0.0, 0.0, -1.0), nrm, 1.0 / 1.52);
        refr_disp_px = (rd.xy / max(-rd.z, 0.30))
            * (38.0 * refraction_strength * refraction_spread) * 1.35;
        refr_slope = slope;

        // Rim: hairline on the AA edge + fresnel bevel splay decaying
        // over the bezel, directionally lit from the top-left.
        float bezel_px = 26.0 * clamp(min(geo_size.x, geo_size.y) / 180.0, 0.45, 1.0);
        float dist_in = u_depth * bezel_px;
        float fres = pow(1.0 - clamp(nrm.z, 0.0, 1.0), 2.6);
        float decay = mix(2.2, max(bezel_px * 0.42, 6.0), 0.4);
        float bevel_splay = exp(-max(dist_in - 0.5, 0.0) / decay) * fres;
        float hairline = 4.0 * cov * (1.0 - cov);
        float ldot = dot(g_in, vec2(-0.70710678, -0.70710678));
        float dir_spec = pow(max(ldot, 0.0), 2.8) + pow(max(-ldot, 0.0), 3.2) * 0.6;
        mask_rim = clamp((hairline * 0.18 + bevel_splay * 0.55)
            * (0.35 + dir_spec) * (0.25 + fresnel_strength), 0.0, 0.9);
    }

    vec2 uv = clamp(v_coords, 0.001, 0.999);
    vec4 color;
    if (use_mask == 1) {
        // Snell-displaced sample (hyprlerp liquidEffect): flat in the
        // interior (slope -> 0), bent at the bezel; dispersion splits
        // RGB across the displacement like their multi-tap version.
        vec2 gsz = max(geo_size, vec2(1.0));
        vec2 base_uv = clamp(uv + refr_disp_px / gsz, 0.001, 0.999);
        float disperse = clamp(chromatic_aberration, 0.0, 0.5) * refraction_strength;
        if (disperse > 0.001 && refr_slope > 0.001) {
            vec4 mid = blur_sample(base_uv);
            color = vec4(
                blur_sample(clamp(uv + refr_disp_px * (1.0 - disperse) / gsz, 0.001, 0.999)).r,
                mid.g,
                blur_sample(clamp(uv + refr_disp_px * (1.0 + disperse) / gsz, 0.001, 0.999)).b,
                mid.a);
        } else {
            color = blur_sample(base_uv);
        }
    } else {
        // Rect path (windows): sample pulled toward the center near
        // the rim, quadratic in edge so the bend concentrates at the
        // border itself. Absolute pixels, NOT scaled by the band.
        float refr_px = refraction_strength * refraction_spread * rim * 38.0;
        vec2 sample_uv = clamp(uv + to_center * refr_px / max(geo_size, vec2(1.0)), 0.001, 0.999);
        if (chromatic_aberration > 0.001 && edge > 0.001) {
            vec2 off = to_center * (chromatic_aberration * rim * 10.0) / max(geo_size, vec2(1.0));
            vec4 mid = blur_sample(sample_uv);
            color = vec4(
                blur_sample(clamp(sample_uv + off, 0.001, 0.999)).r,
                mid.g,
                blur_sample(clamp(sample_uv - off, 0.001, 0.999)).b,
                mid.a);
        } else {
            color = blur_sample(sample_uv);
        }
    }

    // Color grading (premultiplied space; backdrop alpha is ~1 in
    // the regions that matter, so straight-space intuitions hold).
    float luma = dot(color.rgb, LUMA);
    color.rgb = mix(vec3(luma), color.rgb, saturation);
    float vib = vibrancy * (1.0 - luma);
    color.rgb = mix(vec3(luma), color.rgb, 1.0 + vib);
    color.rgb *= brightness;
    color.rgb = (color.rgb - 0.5) * contrast + 0.5;
    float graded_luma = dot(color.rgb, LUMA);
    color.rgb *= 1.0 - adaptive_dim * smoothstep(0.4, 1.0, graded_luma);
    color.rgb += vec3(adaptive_boost * 0.25) * (1.0 - smoothstep(0.0, 0.4, graded_luma));

    // Tint, then additive rim light terms. Both lit terms are
    // capped/concentrated (BUG-2026-12-07): fresnel at 35% strength
    // max, specular as a narrow streak — a lit glass line, not a
    // white wash inside the border.
    color.rgb = mix(color.rgb, tint_color.rgb, tint_color.a);
    if (use_mask == 1) {
        // hyprlerp spill rim: hairline + bevel splay blended toward a
        // near-white rim color tinted by the backdrop itself.
        vec3 spill = mix(vec3(0.98, 0.99, 1.0),
                         clamp(color.rgb * 1.45 + 0.22, 0.0, 1.0), 0.34);
        color.rgb = mix(color.rgb, spill, mask_rim * 0.4)
            + spill * mask_rim * 0.6 * (1.0 - clamp(color.rgb, vec3(0.0), vec3(1.0)) * 0.4);
    } else {
        color.rgb += vec3(fresnel_strength * 0.35) * rim;
        vec2 centered = coords / max(geo_size, vec2(1.0)) - 0.5;
        float spec_t = clamp(dot(centered, specular_dir) * 2.0 + 0.5, 0.0, 1.0);
        color.rgb += vec3(specular_strength * pow(spec_t, 6.0) * rim);
    }

    // Bevel (e22 follow-up): a thin lit line exactly on the border,
    // bright on the light side, shadowed on the far side — the
    // machined-glass edge that sells liquid glass more than any wash.
    // `outward` comes from the rect center, or the mask gradient in
    // alpha-mask mode (set above).
    float bevel_edge = use_mask == 1 ? rim : 1.0 - smoothstep(0.0, 3.0, edge_dist);
    float bevel_dot = dot(outward, bevel_dir);
    color.rgb += vec3(bevel_strength * bevel_edge * (0.25 + 0.75 * max(bevel_dot, 0.0)));
    color.rgb *= 1.0 - bevel_strength * 0.3 * bevel_edge * max(-bevel_dot, 0.0);

    // Frosted grain: screen-space hash, stable while the window sits.
    float grain = fract(sin(dot(gl_FragCoord.xy, vec2(12.9898, 78.233))) * 43758.5453);
    color.rgb += (grain - 0.5) * noise_strength * 0.08;

    color *= coverage;
    if (color.a <= 0.0) {
        discard;
    }

    gl_FragColor = color * alpha;
}
