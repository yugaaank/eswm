// e20s01 titlebar clone: the app's own top rows, blurred flat.
//
// Sampled GPU-side from the per-window offscreen texture eswm already
// captures every commit (see capture_window_texture in udev.rs), so
// inheriting a colour costs no readback and no fence wait — the
// 59ms/frame lesson from the e18s02 spike, applied before we could
// repeat it. A 9-tap gaussian smears the strip's text into a colour
// wash; luma compression then squeezes any app brightness into dark
// chrome while preserving hue, and a small lift keeps pure-black apps
// a little lighter than plain black. Where the strip is transparent
// (CSD apps, see-through tops) the configured titlebar colour shows
// through by sampled alpha. The rounded-corner SDF mask follows the
// titlebar corners so the clone never pokes past the ring.
//
// Uniforms supplied by smithay: `tex`, `alpha`, `v_coords`.
// Additional: `geo_origin`, `geo_size`, `corner_radius` (tl, tr, br,
// bl), `blur_step`, `fallback` (rgb), `luma_base`, `luma_gain`,
// `desaturation`, `lift` — all derived in titlebar_clone.rs.

precision highp float;

uniform sampler2D tex;
uniform float alpha;
varying vec2 v_coords;

uniform vec2 geo_origin;
uniform vec2 geo_size;
uniform vec4 corner_radius;
uniform vec2 blur_step;
uniform vec3 fallback;
uniform float luma_base;
uniform float luma_gain;
uniform float desaturation;
uniform float lift;

// A function, not a global const: some ES 1.00 drivers side-eye
// global initializers, and this shader has enough to prove already.
vec3 luma_weights() {
    return vec3(0.2126, 0.7152, 0.0722);
}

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
    vec4 c = texture2D(tex, clamp(uv, 0.0, 1.0)) * 4.0;
    c += texture2D(tex, clamp(uv + vec2( s.x, 0.0), 0.0, 1.0)) * 2.0;
    c += texture2D(tex, clamp(uv + vec2(-s.x, 0.0), 0.0, 1.0)) * 2.0;
    c += texture2D(tex, clamp(uv + vec2(0.0,  s.y), 0.0, 1.0)) * 2.0;
    c += texture2D(tex, clamp(uv + vec2(0.0, -s.y), 0.0, 1.0)) * 2.0;
    c += texture2D(tex, clamp(uv + vec2( s.x,  s.y), 0.0, 1.0)) * 1.0;
    c += texture2D(tex, clamp(uv + vec2(-s.x,  s.y), 0.0, 1.0)) * 1.0;
    c += texture2D(tex, clamp(uv + vec2( s.x, -s.y), 0.0, 1.0)) * 1.0;
    c += texture2D(tex, clamp(uv + vec2(-s.x, -s.y), 0.0, 1.0)) * 1.0;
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

    // The captured texture is premultiplied; un-premultiply, then
    // blend toward the configured colour where the app is see-through.
    vec4 sampled = blur_sample(clamp(v_coords, 0.001, 0.999));
    vec3 straight = sampled.a > 0.001 ? sampled.rgb / sampled.a : fallback;
    vec3 rgb = mix(fallback, straight, clamp(sampled.a, 0.0, 1.0));

    // Hue-preserving luma compression into dark chrome. Pure black
    // has no hue to preserve, so it borrows the fallback colour's
    // tint and lands at luma_base — a little lighter than black,
    // which is the whole point of a titlebar you can find again.
    vec3 base = mix(fallback, rgb, clamp(dot(rgb, luma_weights()) * 8.0, 0.0, 1.0));
    float target = luma_base + luma_gain * dot(rgb, luma_weights());
    vec3 tinted = base * (target / max(dot(base, luma_weights()), 0.0001));

    tinted = mix(tinted, vec3(dot(tinted, luma_weights())), desaturation);
    tinted += (1.0 - tinted) * lift;

    // Premultiplied output, like every other eswm shader: rgb * a, a.
    float out_alpha = alpha * coverage;
    gl_FragColor = vec4(tinted * out_alpha, out_alpha);
}
