#version 100
// A window's picture (its frame and surfaces, drawn into a texture) put
// back on screen deformed:
//  - mode 0: onto any four corners (jelly while dragged, open/close and the
//    Android-style shrink into the dock), by inverse bilinear mapping;
//  - mode 1: poured into its dock icon (macOS's genie).
// Works in the frame's pixels (y down, rotation undone by u_mx/u_my) and
// samples the picture by where each pixel came from, so the quad drawn only
// has to cover the shape. Smithay prepends `tex`, `alpha` (and `tint`).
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
uniform float u_mode;
// Mode 0: corners top-left, top-right, bottom-right, bottom-left.
uniform vec4 u_ab;
uniform vec4 u_cd;
// Mode 1, in "genie space" (the icon below the window): window and icon
// rects (x, y, w, h), progress, and how genie space maps back (swap, flip).
uniform vec4 u_src;
uniform vec4 u_dst;
uniform vec3 u_genie;

float cross2(vec2 a, vec2 b) {
    return a.x * b.y - a.y * b.x;
}

float solve_u(vec2 h, vec2 e, vec2 f, vec2 g, float v) {
    vec2 den = e + g * v;
    return abs(den.x) > abs(den.y) ? (h.x - f.x * v) / den.x : (h.y - f.y * v) / den.y;
}

// Where p lies in the quad a b c d (top-left, top-right, bottom-right,
// bottom-left), as (u, v) in 0..1; outside when it is not inside. Solves
// k2 v^2 + k1 v + k0 = 0 in the quad's own units with the stable form of the
// quadratic: a near-rectangle (k2 ~ 0) otherwise loses all precision.
vec2 inv_bilinear(vec2 p, vec2 a, vec2 b, vec2 c, vec2 d) {
    float n = 1.0 / max(max(length(b - a), length(d - a)), 1.0);
    vec2 e = (b - a) * n;
    vec2 f = (d - a) * n;
    vec2 g = (a - b + c - d) * n;
    vec2 h = (p - a) * n;
    float k2 = cross2(g, f);
    float k1 = cross2(e, f) + cross2(h, g);
    float k0 = cross2(h, e);
    float w = k1 * k1 - 4.0 * k0 * k2;
    if (w < 0.0) {
        return vec2(-1.0);
    }
    w = sqrt(w);
    float q = -0.5 * (k1 + (k1 < 0.0 ? -w : w));
    float v = abs(q) > 1e-7 ? k0 / q : -1.0;
    float u = solve_u(h, e, f, g, v);
    if ((u < 0.0 || u > 1.0 || v < 0.0 || v > 1.0) && abs(k2) > 1e-7) {
        v = q / k2;
        u = solve_u(h, e, f, g, v);
    }
    return vec2(u, v);
}

float ease(float t) {
    return t * t * (3.0 - 2.0 * t);
}

vec2 genie(vec2 p) {
    vec2 q = u_genie.y > 0.5 ? p.yx : p;
    if (u_genie.z > 0.5) {
        q.y = -q.y;
    }
    float t = u_genie.x;
    float src_b = u_src.y + u_src.w;
    float dst_b = u_dst.y + u_dst.w;
    // The bottom reaches the icon first, the top follows.
    float bottom = mix(src_b, dst_b, ease(clamp(t / 0.6, 0.0, 1.0)));
    float top = mix(u_src.y, u_dst.y, ease(clamp((t - 0.3) / 0.7, 0.0, 1.0)));
    float v = (q.y - top) / max(bottom - top, 1e-3);
    // The sides curve in toward the icon, more the further down.
    float a = ease(clamp((q.y - u_src.y) / max(dst_b - u_src.y, 1.0), 0.0, 1.0));
    float squeeze = clamp(t / 0.45, 0.0, 1.0);
    float settle = ease(clamp((t - 0.3) / 0.7, 0.0, 1.0));
    float k = clamp(mix(a * squeeze, 1.0, settle), 0.0, 1.0);
    float left = mix(u_src.x, u_dst.x, k);
    float right = mix(u_src.x + u_src.z, u_dst.x + u_dst.z, k);
    float u = (q.x - left) / max(right - left, 1e-3);
    if (u_genie.z > 0.5) {
        v = 1.0 - v;
    }
    return u_genie.y > 0.5 ? vec2(v, u) : vec2(u, v);
}

void main() {
    vec3 fc = vec3(gl_FragCoord.xy, 1.0);
    vec2 p = vec2(dot(u_mx, fc), dot(u_my, fc));
    vec2 uv = u_mode < 0.5 ? inv_bilinear(p, u_ab.xy, u_ab.zw, u_cd.xy, u_cd.zw) : genie(p);
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0) {
        discard;
    }
    vec4 color = texture2D(tex, uv);
#if defined(NO_ALPHA)
    color = vec4(color.rgb, 1.0);
#endif
    color *= alpha;
#if defined(DEBUG_FLAGS)
    if (tint == 1.0)
        color = vec4(0.0, 0.2, 0.0, 0.2) + color * 0.8;
#endif
    gl_FragColor = color;
}
