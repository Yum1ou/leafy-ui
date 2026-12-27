#version 100
// A window drawn into a recents card: the client's own texture, clipped to
// the card's rounded rect (`u_clip`, `u_radius`) and to the visible strip of
// the overview (`u_bounds`). Coordinates are the frame's pixels (y down,
// rotation undone by `u_mx`/`u_my`), like `window_glass.frag`. Smithay prepends `tex`, `alpha` (and `tint`).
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

uniform vec4 u_clip;
uniform float u_radius;
uniform float u_n;
uniform vec4 u_bounds;
uniform vec4 u_hole;   // left out (w = 0: none)
uniform float u_hole_r;
uniform vec4 u_pill;   // the same, fully round
uniform vec3 u_mx;     // framebuffer px -> frame px (any rotation),
uniform vec3 u_my;     // rows of a 2x3 affine map

vec2 frame_px() {
    vec3 f = vec3(gl_FragCoord.xy, 1.0);
    return vec2(dot(u_mx, f), dot(u_my, f));
}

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

float inside(vec2 p) {
    vec2 hs = u_clip.zw * 0.5;
    float d = corner(p - (u_clip.xy + hs), hs, u_radius, u_n);
    float m = clamp(0.5 - d, 0.0, 1.0);
    if (u_hole.z > 0.0) {
        vec2 hh = u_hole.zw * 0.5;
        m *= clamp(0.5 + corner(p - (u_hole.xy + hh), hh, u_hole_r, u_n), 0.0, 1.0);
    }
    if (u_pill.z > 0.0) {
        vec2 hp = u_pill.zw * 0.5;
        m *= clamp(0.5 + corner(p - (u_pill.xy + hp), hp, hp.y, u_n), 0.0, 1.0);
    }
    vec2 lo = step(u_bounds.xy, p);
    vec2 hi = step(p, u_bounds.xy + u_bounds.zw);
    return m * lo.x * lo.y * hi.x * hi.y;
}

void main() {
    vec4 color = texture2D(tex, v_coords);
#if defined(NO_ALPHA)
    color = vec4(color.rgb, 1.0);
#endif
    color *= alpha * inside(frame_px());
#if defined(DEBUG_FLAGS)
    if (tint == 1.0)
        color = vec4(0.0, 0.2, 0.0, 0.2) + color * 0.8;
#endif
    gl_FragColor = color;
}
