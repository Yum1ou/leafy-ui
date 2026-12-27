#version 100
// Texture shader used to draw the blurred scene clipped to a rounded panel.
// Smithay prepends `#version` and the uniforms `tex`/`alpha`; we add u_size
// (panel size in px) and u_radius (corner radius).
//_DEFINES_

#ifdef GL_FRAGMENT_PRECISION_HIGH
precision highp float;
#else
precision mediump float;
#endif

varying vec2 v_coords;
uniform sampler2D tex;
uniform float alpha;
uniform vec2 u_size;
uniform float u_radius;
uniform float u_n;

// A smooth corner as round to the eye as a circle of `r`: the curve
// (|x|^n + |y|^n = R^n) starts further out (R > r) and cuts the corner just
// as deep. A corner with no room for that gets a smaller n; a pill, a circle.
// The same as `leafy_render::software::smooth_corner`.
float corner(vec2 l, vec2 hs, float r, float n) {
    float room = max(min(hs.x, hs.y), 0.001);
    r = clamp(r, 0.0, room);
    vec2 e = abs(l) - hs;
    if (n > 2.001 && r > 0.0) {
        float most = -min(r * 2.7, room);
        if (e.x <= most || e.y <= most) return max(e.x, e.y);
        n = clamp(-1.0 / log2(1.0 - max(0.29289322 * r / room, 0.001)), 2.0, min(n, 6.0));
        r = min(r * 0.29289322 / (1.0 - exp2(-1.0 / n)), room);
    }
    vec2 q = e + r;
    vec2 o = max(q, 0.0);
    float outer = (o.x <= 0.0 || o.y <= 0.0 || n <= 2.001) ? length(o) : pow(pow(o.x, n) + pow(o.y, n), 1.0 / n);
    return outer + min(max(q.x, q.y), 0.0) - r;
}


void main() {
    vec2 p = v_coords * u_size;
    vec2 half_size = u_size * 0.5;
    float d = corner(p - half_size, half_size, u_radius, u_n);
    float cov = clamp(0.5 - d, 0.0, 1.0);
    if (cov <= 0.002) {
        discard;
    }
    vec4 c = texture2D(tex, v_coords);
#ifdef NO_ALPHA
    c.a = 1.0;
#endif
    gl_FragColor = c * (cov * alpha);
}
