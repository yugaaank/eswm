// SPIKE e18s02t1 — throwaway prototype shader, NOT production.
// 9-tap gaussian blur over the backdrop snapshot texture, masked to a
// per-corner rounded rect (same SDF coverage as rounded_surface.frag).

precision highp float;

uniform sampler2D tex;
uniform float alpha;
varying vec2 v_coords;

uniform vec2 geo_origin;
uniform vec2 geo_size;
uniform vec4 corner_radius;
uniform vec2 blur_step;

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
        center = vec2(size.x - r, r);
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

    vec4 color = blur_sample(clamp(v_coords, 0.001, 0.999));

    vec2 coords = gl_FragCoord.xy - geo_origin;
    if (coords.x < 0.0 || geo_size.x < coords.x
            || coords.y < 0.0 || geo_size.y < coords.y) {
        discard;
    }
    color *= rounding_alpha(coords, geo_size, corner_radius);

    if (color.a <= 0.0) {
        discard;
    }

    gl_FragColor = color * alpha;
}
