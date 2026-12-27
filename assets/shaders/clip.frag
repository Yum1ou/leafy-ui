#version 100
// A window's surfaces with their corners cut round: Smithay's texture
// shader times the coverage of the client area's rounded rectangle, worked
// out in the frame's pixels (u_mx/u_my undo the output's rotation). Corner
// radii are per corner (top-left, top-right, bottom-right, bottom-left), so
// the corners under a title bar stay square.
//_DEFINES_

#if defined(EXTERNAL)
#extension GL_OES_EGL_image_external : require
#endif

#ifdef GL_FRAGMENT_PRECISION_HIGH
precision highp float;
#else
precision mediump float;
#endif

#if defined(EXTERNAL)
uniform samplerExternalOES tex;
#else
uniform sampler2D tex;
#endif

uniform float alpha;
varying vec2 v_coords;

#if defined(DEBUG_FLAGS)
uniform float tint;
#endif

uniform vec3 u_mx;
uniform vec3 u_my;
uniform vec4 u_rect;
uniform vec4 u_r;
uniform float u_n;
// A colour that turns to glass, and how much of it stays (1: none does).
uniform vec4 u_key;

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
    vec2 fc = gl_FragCoord.xy;
    vec2 p = vec2(dot(u_mx, vec3(fc, 1.0)), dot(u_my, vec3(fc, 1.0)));
    vec2 half_size = u_rect.zw * 0.5;
    vec2 q = p - (u_rect.xy + half_size);
    float r = q.x < 0.0 ? (q.y < 0.0 ? u_r.x : u_r.w) : (q.y < 0.0 ? u_r.y : u_r.z);
    float dist = corner(q, half_size, r, u_n);
    float cov = clamp(0.5 - dist, 0.0, 1.0);

    vec4 color = texture2D(tex, v_coords);
#if defined(NO_ALPHA)
    color = vec4(color.rgb, 1.0) * alpha;
#else
    color = color * alpha;
#endif
    if (u_key.a < 1.0) {
        vec3 d = abs(color.rgb - u_key.rgb * alpha);
        cov *= mix(u_key.a, 1.0, smoothstep(0.006, 0.05, max(d.r, max(d.g, d.b))));
    }
    color *= cov;

#if defined(DEBUG_FLAGS)
    if (tint == 1.0)
        color = vec4(0.0, 0.2, 0.0, 0.2) + color * 0.8;
#endif

    gl_FragColor = color;
}
