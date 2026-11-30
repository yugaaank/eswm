// eswm titlebar glyphs: minimize (v), maximize (^), close (x).
//
// Drawn as signed-distance strokes on the GPU so the buttons need no texture
// and nothing is rasterised on the CPU. The three shapes differ only in their
// endpoints, so one shader covers all of them.
//
// Uniforms supplied by smithay: `size`, `alpha`, `v_coords`.
// Additional uniforms: `color` (rgb), `kind` (0 = minimize, 1 = maximize,
// 2 = close), `thickness` (stroke half-width in buffer pixels), `scale`
// (device pixels per logical pixel, for the antialias band).

precision highp float;

uniform float alpha;
#if defined(DEBUG_FLAGS)
uniform float tint;
#endif
uniform vec2 size;
varying vec2 v_coords;

uniform vec3 color;
uniform float kind;
uniform float thickness;
uniform float scale;

// Coverage of a stroke of half-width `w` from `a` to `b`.
float stroke(vec2 p, vec2 a, vec2 b, float w) {
    vec2 pa = p - a;
    vec2 ba = b - a;
    float h = clamp(dot(pa, ba) / dot(ba, ba), 0.0, 1.0);
    float d = length(pa - ba * h);
    float aa = 0.5 / scale;
    return 1.0 - smoothstep(w - aa, w + aa, d);
}

void main() {
    vec2 p = v_coords * size;
    vec2 c = size * 0.5;
    // Glyph half-width: a little under a third of the button, leaving the
    // click target larger than the ink (as every good UI does).
    float s = min(size.x, size.y) * 0.30;
    float m = 0.0;

    if (kind < 0.5) {
        // Minimize: a shallow down chevron.
        m = max(stroke(p, c + vec2(-s, -s * 0.6), c + vec2(0.0, s * 0.6), thickness),
                stroke(p, c + vec2(0.0, s * 0.6), c + vec2(s, -s * 0.6), thickness));
    } else if (kind < 1.5) {
        // Maximize: the same chevron pointing up.
        m = max(stroke(p, c + vec2(-s, s * 0.6), c + vec2(0.0, -s * 0.6), thickness),
                stroke(p, c + vec2(0.0, -s * 0.6), c + vec2(s, s * 0.6), thickness));
    } else {
        // Close: two crossing diagonals.
        m = max(stroke(p, c + vec2(-s, -s), c + vec2(s, s), thickness),
                stroke(p, c + vec2(-s, s), c + vec2(s, -s), thickness));
    }

    // Smithay blends with ONE, ONE_MINUS_SRC_ALPHA, so the output must be
    // premultiplied: rgb * alpha, alpha.
    vec4 mix_color = mix(vec4(0.0, 0.0, 0.0, 0.0), vec4(color * alpha, alpha), m);

    #if defined(DEBUG_FLAGS)
    if (tint == 1.0)
        mix_color = vec4(0.0, 0.3, 0.0, 0.2) + mix_color * 0.8;
    #endif

    gl_FragColor = mix_color;
}
