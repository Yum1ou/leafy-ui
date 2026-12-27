// A window's drop shadow, drawn by the compositor right under the window
// (in stacking order: a window behind never darkens one in front). Gaussian
// rounded box from its signed distance, as the shell's CPU shadow
// (`software.rs paint_shadow`); nothing under the frame itself.
//_DEFINES_

#ifdef GL_FRAGMENT_PRECISION_HIGH
precision highp float;
#else
precision mediump float;
#endif

varying vec2 v_coords;
uniform vec2 size;
uniform float alpha;
#if defined(DEBUG_FLAGS)
uniform float tint;
#endif
uniform vec3 u_mx;     // framebuffer px -> frame px (any rotation)
uniform vec3 u_my;
uniform vec4 u_rect;   // the frame, frame px
uniform float u_radius;
uniform float u_dy;    // shadow pushed down by
uniform float u_blur;  // full extent (about three sigma)
uniform float u_a;     // shadow strength
uniform float u_n;     // corner exponent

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


float sdf(vec2 p, vec4 rect, float r) {
    vec2 hs = rect.zw * 0.5;
    r = min(r, min(hs.x, hs.y));
    vec2 q = abs(p - (rect.xy + hs)) - (hs - r);
    return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
}

float erf_(float x) {
    float s = sign(x);
    x = abs(x);
    float t = 1.0 / (1.0 + 0.3275911 * x);
    float y = 1.0 - (((((1.061405429 * t - 1.453152027) * t) + 1.421413741) * t - 0.284496736) * t + 0.254829592) * t * exp(-x * x);
    return s * y;
}

void main() {
    vec3 fc = vec3(gl_FragCoord.xy, 1.0);
    vec2 p = vec2(dot(u_mx, fc), dot(u_my, fc));
    float keep = clamp(corner(p - (u_rect.xy + u_rect.zw * 0.5), u_rect.zw * 0.5, u_radius, u_n) + 0.5, 0.0, 1.0);
    if (keep <= 0.0) {
        discard;
    }
    float sigma = max(u_blur, 1.0) / 3.0;
    float d = sdf(p - vec2(0.0, u_dy), u_rect, u_radius);
    float a = u_a * 0.5 * (1.0 - erf_(d / (sigma * 1.41421356))) * keep * alpha;
    gl_FragColor = vec4(0.0, 0.0, 0.0, a);
#if defined(DEBUG_FLAGS)
    if (tint == 1.0)
        gl_FragColor = vec4(0.0, 0.2, 0.0, 0.2) + gl_FragColor * 0.8;
#endif
}
