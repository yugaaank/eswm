// Liquid glass over a Dual Kawase backdrop.
// Optical terms include edge refraction toward the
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
uniform vec3 pointer_light; // physical position and radius, zero radius disables
uniform vec3 optics; // lens size, spectral spread, pixel density
uniform vec2 slab_axis; // painted centre x and half width
uniform vec4 slab; // center y, bezel, physical scale, vertical sampling contraction
uniform float chromatic_aberration;
uniform float refraction_strength;
uniform float refraction_spread;
uniform float bevel_strength;
uniform vec2 bevel_dir;
// Alpha-mask mode (layer glass): mask_tex is the frosted surface's own
// rendered alpha, mask_blur_tex the cached interior distance field. Coverage
// and rim then follow the painted shape, not this rect.
uniform sampler2D mask_tex;
uniform sampler2D edge_tex;
uniform int edge_detail;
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

// Separable bounded Euclidean distance to transparent texels. Store the
// distance in red with opaque alpha so framebuffer blending preserves it.
// One extra texel beyond the bezel keeps central differences valid.
const float reach = 27.0;

float silhouetteDistance(vec2 uv) {
    vec2 stepUV = 1.0 / geo_size;
    if (use_mask == 3) {
        if (texture2D(tex, uv).a < 0.01) return 0.0;
        for (int i = 1; i <= 26; ++i) {
            vec2 d = vec2(float(i) * stepUV.x, 0.0);
            if (min(texture2D(tex, uv - d).a, texture2D(tex, uv + d).a) < 0.01)
                return float(i);
        }
        return reach;
    }
    float horizontal = floor(texture2D(tex, uv).r * reach + 0.5);
    float best = horizontal * horizontal;
    for (int i = 1; i <= 26; ++i) {
        float y = float(i);
        if (y * y >= best) break;
        vec2 d = vec2(0.0, y * stepUV.y);
        float x = floor(min(texture2D(tex, uv - d).r, texture2D(tex, uv + d).r) * reach + 0.5);
        best = min(best, x * x + y * y);
    }
    // The host boundary can itself be the edge of a painted panel.
    vec2 bounds = min(uv, 1.0 - uv) * geo_size;
    return max(0.0, min(sqrt(best) - 0.5, min(bounds.x, bounds.y)));
}

vec4 filter_tap(vec2 uv) {
    return texture2D(tex, clamp(uv, 0.0, 1.0));
}

vec4 blur_sample(vec2 uv) {
    if (blur_step.x == 0.0 && blur_step.y == 0.0) return texture2D(tex, uv);
    vec2 s = blur_step * mask_uv_scale;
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

// A small disk over the cached backdrop softens masked controls. Rotate
// successive sample vectors to avoid a regular grid on thin wallpaper lines.
vec4 pane_sample(vec2 uv, vec2 pad, vec2 texel, float clarity) {
    vec2 p = clamp(uv, pad, 1.0 - pad);
    if (clarity > 0.0 && edge_detail == 1) {
        // Refract first, blur second (Mac's order): the disk is centred on
        // the bent coordinate over the sharp scene, so the lens actually
        // displaces detail instead of bending an already-flat frost.
        vec4 sum = vec4(0.0);
        vec2 axis = vec2(1.0, 0.0);
        const mat2 turn = mat2(-0.737369, 0.675490, -0.675490, -0.737369);
        for (int i = 0; i < 16; ++i) {
            vec2 delta = axis * sqrt((float(i) + 0.5) / 16.0) * (1.5 * slab.z) * texel;
            sum += texture2D(edge_tex, clamp(p + delta, pad, 1.0 - pad));
            axis = turn * axis;
        }
        return sum / 16.0;
    }
    if (slab.z == 0.0 || use_mask != 1 || blur_step.x > 0.0)
        return blur_sample(p);
    // Four bilinear lookups cover a 3 by 3 footprint at normal scale.
    vec2 d = 0.75 * slab.z * texel;
    vec2 other = vec2(d.x, -d.y);
    return 0.25 * (filter_tap(p + d) + filter_tap(p - d)
                 + filter_tap(p + other) + filter_tap(p - other));
}

vec3 straight_rgb(vec4 sample_color) {
    return sample_color.rgb / max(sample_color.a, 0.001);
}

void main() {
    // Liquid pyramid. A bar is a crop, not a very short monitor.
    if (use_mask == 5 || use_mask == 6) {
        vec2 p = v_coords;
        vec2 d = blur_step;
        vec2 other = vec2(d.x, -d.y);
        vec4 corners = filter_tap(p + d) + filter_tap(p - d)
                     + filter_tap(p + other) + filter_tap(p - other);
        if (use_mask == 5) {
            gl_FragColor = 0.5 * filter_tap(p) + 0.125 * corners;
        } else {
            vec2 x = vec2(2.0 * d.x, 0.0);
            vec2 y = vec2(0.0, 2.0 * d.y);
            vec4 axes = filter_tap(p + x) + filter_tap(p - x)
                      + filter_tap(p + y) + filter_tap(p - y);
            gl_FragColor = (axes + 2.0 * corners) / 12.0;
        }
        return;
    }
    // Lerp's separable lens profile. Keep the crisp distance in green
    // for the hairline while the normal follows the softened red channel.
    if (use_mask == 7) {
        vec2 d = blur_step;
        vec2 center = filter_tap(v_coords).rg;
        float lens = center.r * 0.2270270;
        // Linear filtering combines taps 1+2 and 3+4 with the same weights.
        vec2 nearTap = d * 1.3846154;
        vec2 farTap = d * 3.2307692;
        lens += (filter_tap(v_coords + nearTap).r + filter_tap(v_coords - nearTap).r) * 0.3162162;
        lens += (filter_tap(v_coords + farTap).r + filter_tap(v_coords - farTap).r) * 0.0702702;
        gl_FragColor = vec4(lens, center.g, 0.0, 1.0);
        return;
    }
    if (use_mask >= 3) {
        float dist = silhouetteDistance(v_coords) / reach;
        gl_FragColor = vec4(dist, dist, 0.0, 1.0);
        return;
    }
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

    float edge_dist = reach;
    float lens_dist = reach;
    vec2 outward = vec2(0.0);
    bool slab_active = slab.z > 0.0;
    float px = slab_active ? slab.z : optics.z;
    float shape_scale = clamp(min(geo_size.x, geo_size.y) / (180.0 * px), 0.45, 1.0);
    // Follow the rounded outline through each corner. The local normal
    // keeps a long edge straight even far from the middle of a window.
    if (use_mask == 0 && (refraction_strength > 0.0 || bevel_strength > 0.0
            || specular_strength > 0.0 || fresnel_strength > 0.0)) {
        vec2 half_size = geo_size * 0.5;
        vec2 p = coords - half_size;
        float radius = p.y < 0.0
            ? (p.x < 0.0 ? corner_radius.x : corner_radius.y)
            : (p.x < 0.0 ? corner_radius.w : corner_radius.z);
        radius = min(radius, min(half_size.x, half_size.y));
        vec2 q = abs(p) - half_size + radius;
        vec2 corner = max(q, vec2(0.0));
        float d = length(corner);
        edge_dist = max(0.0, radius - d - min(max(q.x, q.y), 0.0));
        vec2 quadrant = step(vec2(0.0), p) * 2.0 - 1.0;
        lens_dist = edge_dist;
        if (min(q.x, q.y) > 0.0) {
            outward = quadrant * corner / d;
        } else {
            // Blend adjacent face normals near a square corner without
            // rounding off the silhouette or moving the hairline.
            float width = clamp(10.4 * shape_scale, 4.0, 12.0);
            float h = clamp(0.5 + 0.5 * (q.x - q.y) / width, 0.0, 1.0);
            outward = quadrant * normalize(vec2(h, 1.0 - h));
            lens_dist = max(0.0, radius - mix(q.y, q.x, h) - width * h * (1.0 - h));
        }
    } else if (use_mask == 1) {
        vec2 local = clamp((v_coords - mask_uv_origin) / mask_uv_scale, 0.0, 1.0);
        coverage = smoothstep(0.01, 0.25, texture2D(mask_tex, local).a);
        if (coverage <= 0.0) discard;
        vec2 field = texture2D(mask_blur_tex, local).rg * reach;
        edge_dist = field.g;
        lens_dist = field.r;
        if (edge_dist < 26.0) {
            vec2 dx = vec2(1.0 / mask_size.x, 0.0);
            vec2 dy = vec2(0.0, 1.0 / mask_size.y);
            vec2 g = vec2(
                texture2D(mask_blur_tex, local - dx).r - texture2D(mask_blur_tex, local + dx).r,
                texture2D(mask_blur_tex, local - dy).r - texture2D(mask_blur_tex, local + dy).r);
            outward = g / max(length(g), 0.0001);
        }
    }

    // Circular bezel and Snell refraction, shared by analytic and sampled
    // silhouettes. Outside the bezel this reduces to one backdrop lookup.
    // A sampled silhouette runs out of distance before a large lens does.
    float window_lens = use_mask == 0 ? refraction_strength * refraction_spread : 0.0;
    float bezel = slab_active ? slab.y : 36.0 * optics.x * shape_scale;
    if (use_mask == 1) bezel = min(bezel, reach - 1.0);
    float depth = clamp(lens_dist / bezel, 0.0, 1.0);
    float remaining = 1.0 - depth;
    float slope = min(4.0, remaining * sqrt(remaining / max(depth * (2.0 - depth), 0.0001)));
    vec3 normal = normalize(vec3(outward * slope, 1.0));
    vec3 ray = refract(vec3(0.0, 0.0, -1.0), normal, 1.0 / 1.52);
    float lens_scale = slab_active ? slab.z : optics.x * shape_scale;
    float thickness = 38.4 * 1.35 * lens_scale * refraction_strength * refraction_spread;
    vec2 texel = mask_uv_scale / geo_size;
    vec2 offset = ray.xy * (thickness / max(-ray.z, 0.30)) * texel;
    vec2 pad = refraction_strength > 0.0 ? min(vec2(0.49), 1.5 * texel) : vec2(0.0);
    // Magnify the background about the pane center. Keep the text, mask
    // and spectral separation independent of this interior displacement.
    vec2 uv = v_coords + offset;
    uv.y += (slab.x - coords.y) * slab.w * texel.y;
    // A vertical stripe is immune to vertical magnification. Curve the
    // horizontal sampling across the rim, fading to unity in the centre.
    if (use_mask == 1 && slab_active && slab_axis.y > 0.0) {
        float across = clamp((slab_axis.x - coords.x) / slab_axis.y, -1.0, 1.0);
        float edge = 1.0 - smoothstep(0.0, 1.0, depth);
        float shift = min(slab_axis.y * slab.w, bezel * 0.55);
        uv.x += across * shift * edge * refraction_spread * texel.x;
    }
    // A slab is a pane, not just a 36px decorative rim: keep the raw scene
    // visible through its full area so the magnification bends recognizable
    // detail instead of leaving a uniformly frosted center.
    float clarity = edge_detail == 1 ? 0.88 * clamp(window_lens, 0.0, 1.0) : 0.0;
    vec4 color = pane_sample(uv, pad, texel, clarity);
    if (color.a <= 0.0) discard;
    color.rgb /= color.a;
    float dispersion = min(chromatic_aberration * (slab_active ? 1.0 : optics.y), 0.5) * refraction_strength;
    if (dispersion > 0.001 && length(ray.xy) * thickness >= 0.5 * max(-ray.z, 0.30)) {
        vec2 split = offset * dispersion;
        vec3 red = straight_rgb(pane_sample(uv - split, pad, texel, clarity));
        vec3 blue = straight_rgb(pane_sample(uv + split, pad, texel, clarity));
        color.rb = vec2(red.r, blue.b);
        if (slab_active && use_mask == 0) {
            vec3 a = straight_rgb(pane_sample(uv - split * 0.5, pad, texel, clarity));
            vec3 b = straight_rgb(pane_sample(uv + split * 0.5, pad, texel, clarity));
            color.rgb = 0.5 * (color.rgb + vec3(a.r, (a.g + b.g) * 0.5, b.b));
        }
    }

    // Grade straight RGB. A transparent edge shouldn't pay the alpha tax twice.
    float luma = dot(color.rgb, LUMA);
    color.rgb = mix(vec3(luma), color.rgb, saturation);
    float vib = vibrancy * (1.0 - luma);
    color.rgb = mix(vec3(luma), color.rgb, 1.0 + vib);
    color.rgb *= brightness;
    color.rgb = (color.rgb - 0.5) * contrast + 0.5;
    float graded_luma = dot(color.rgb, LUMA);
    color.rgb *= 1.0 - adaptive_dim * smoothstep(0.4, 1.0, graded_luma);
    color.rgb += vec3(adaptive_boost * 0.25) * (1.0 - smoothstep(0.0, 0.4, graded_luma));

    vec3 vivid = color.rgb;
    float tint = tint_color.a;
    if (refraction_strength > 0.0)
        tint = min(1.0, tint + 0.06 * clamp(luma, 0.0, 1.0) * smoothstep(0.0, 0.05, tint));
    color.rgb = mix(vivid, tint_color.rgb, tint);
    if (edge_dist < bezel) {
        vec2 illumination = specular_dir;
        vec2 toward = pointer_light.xy - geo_origin - geo_size * 0.5;
        float distance_to_center = length(toward);
        if (pointer_light.z > 0.0 && distance_to_center > 0.001 && refraction_strength > 0.0) {
            float extent = max(400.0 * px, 1.25 * max(geo_size.x, geo_size.y));
            float weight = 0.22 * exp(-distance_to_center / extent);
            illumination = normalize(mix(illumination, toward / distance_to_center, weight));
        }
        float facing = dot(outward, illumination);
        float light = pow(max(facing, 0.0), 2.605) + 0.6765 * pow(max(-facing, 0.0), 3.04);
        float line = smoothstep(0.0, max(0.45, 0.55 * px), edge_dist)
                   * (1.0 - smoothstep(max(0.7, 0.85 * px), max(1.55, 2.15 * px), edge_dist));
        float decay = mix(2.2 * px, max(bezel * 0.42, 6.0 * px), 0.55);
        float glow = exp(-max(edge_dist - 0.5 * px, 0.0) / decay) * pow(max(1.0 - normal.z, 0.0), 2.105);
        float rim = fresnel_strength * (0.166 * line + 0.06 * glow)
                  + specular_strength * light * (0.68 * line + 0.3385 * glow);
        if (refraction_strength > 0.0 && pointer_light.z > 0.0 && specular_strength > 0.0) {
            vec2 delta = (gl_FragCoord.xy - pointer_light.xy) / pointer_light.z;
            float proximity = exp(-dot(delta, delta));
            float reflection = 0.16 * line + 0.08 * glow + 0.09 * (1.0 - normal.z);
            rim += refraction_strength * specular_strength * proximity * reflection;
        }
        rim *= 1.0 - 0.35 * smoothstep(0.72, 0.98, luma);
        vec3 spill = mix(vec3(0.98, 0.99, 1.0), clamp(vivid * 1.45 + 0.22, 0.0, 1.0), 0.34);
        float shade = (1.0 - smoothstep(0.0, 1.1, edge_dist)) * (1.0 - light * 0.75);
        color.rgb *= 1.0 - 0.38 * shade * min(refraction_strength, 1.0);
        color.rgb += min(rim, 0.90) * (spill * (1.0 - 0.24 * color.rgb) - 0.40 * color.rgb);
        float bevel = bevel_strength * (1.0 - smoothstep(0.0, 3.0, edge_dist));
        // Carry the reflection down the curved face without painting a
        // second border. The hairline already owns the first pixel.
        float shoulder = smoothstep(0.5, 3.0, edge_dist)
                       * (1.0 - smoothstep(0.0, 0.55 * bezel, edge_dist));
        bevel += bevel_strength * window_lens * 0.46 * shoulder
               * (1.0 - smoothstep(0.55, 1.0, luma));
        color.rgb += vec3(bevel * (0.25 + 0.75 * max(dot(outward, bevel_dir), 0.0)));
    }

    // Frosted grain: screen-space hash, stable while the window sits.
    float grain = fract(sin(dot(gl_FragCoord.xy, vec2(12.9898, 78.233))) * 43758.5453);
    color.rgb += (grain - 0.5) * noise_strength * 0.08;

    color.rgb = clamp(color.rgb, 0.0, 1.0) * color.a;
    gl_FragColor = color * (alpha * coverage);
}
