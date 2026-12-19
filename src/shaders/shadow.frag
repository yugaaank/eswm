// eswm window drop shadow.
//
// A wide, soft, barely-there halo behind each window. This is the macOS look:
// you do not see a shadow, you see the window sitting *above* the desktop. A
// hard offset or a visible dark band gives the game away, so the profile here
// is a logistic (erf-like) falloff: 1.0 deep inside the window, 0.5 exactly at
// the edge, and a long tail that reaches zero well before the element rect.
//
// A translucent terminal should not need sunglasses to see its wallpaper.
//
// Uniforms supplied by smithay: `size`, `alpha`, `v_coords`.
// Additional uniforms: `color` (rgb), `radius` (tl, tr, br, bl),
// `shape` (x, y, w, h of the window inside this element), `blur` (logical px).

precision highp float;

uniform float alpha;
#if defined(DEBUG_FLAGS)
uniform float tint;
#endif
uniform vec2 size;
varying vec2 v_coords;

uniform vec3 color;
uniform vec4 radius;
uniform vec4 shape;
uniform vec2 frame_origin;
uniform float blur;

// Signed distance from `p` to a rounded box centred at the origin. Negative
// inside, zero on the edge, positive outside. `r` is tl, tr, br, bl and the
// coordinates are y-down, matching eswm's render space.
float sd_rounded_box(vec2 p, vec2 half_size, vec4 r) {
    float rad = (p.x > 0.0)
        ? ((p.y > 0.0) ? r.z : r.y)
        : ((p.y > 0.0) ? r.w : r.x);
    vec2 d = abs(p) - half_size + vec2(rad);
    return length(max(d, 0.0)) + min(max(d.x, d.y), 0.0) - rad;
}

void main() {
    vec2 p = v_coords * size;
    vec2 centre = shape.xy + shape.zw * 0.5;
    vec2 half_size = max(shape.zw * 0.5, vec2(0.0));
    if (frame_origin.x >= 0.0 &&
        sd_rounded_box(p - frame_origin - half_size, half_size, radius) <= 0.0)
        discard;

    float d = sd_rounded_box(p - centre, half_size, radius);
    float sigma = max(blur, 0.0001);
    float t = d / sigma;

    // Logistics: 0.5 at the window edge, approaching 1.0 inside and 0 outside.
    // The 1.6 slope is the same soft shoulder a gaussian blur of the window
    // produces, without the cost of actually convolving anything.
    float falloff = 1.0 / (1.0 + exp(1.6 * t));
    // Force a clean zero before the element rect ends, otherwise the quad
    // edge clips the tail into a faint square. Nothing haunts a desktop like
    // a shadow with corners.
    falloff *= 1.0 - smoothstep(2.0, 2.5, t);

    float a = alpha * falloff;
    // Smithay blends with ONE, ONE_MINUS_SRC_ALPHA: premultiplied output.
    gl_FragColor = vec4(color * a, a);
}
