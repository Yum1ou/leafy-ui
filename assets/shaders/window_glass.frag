#version 100
// Glass under one window, drawn by the compositor in stacking order.
// Samples the blurred wallpaper (`tex`, the small end of a blur chain) with a
// few rotated taps, applies the glass sliders (saturation, contrast,
// brightness, grain) and tints the frame like every shell panel. The client
// area (`u_hole`) is left untinted: a translucent client adds its own.
// Smithay prepends the uniforms `tex` and `alpha`.
//_DEFINES_

#ifdef GL_FRAGMENT_PRECISION_HIGH
precision highp float;
#else
precision mediump float;
#endif

varying vec2 v_coords;
uniform sampler2D tex;
uniform float alpha;
uniform vec4 u_rect;   // frame, the frame's px, y down
uniform vec4 u_hole;   // client area, same space (w = 0: none)
uniform float u_radius;
uniform vec4 u_hole_r; // client area corners: tl, tr, br, bl
uniform float u_n;     // squircle exponent (2 = circle corners)
uniform vec3 u_mx;     // framebuffer px -> frame px (any rotation),
uniform vec3 u_my;     // rows of a 2x3 affine map
uniform vec4 u_tint;   // rgb, how much the tint covers the blur
uniform vec4 u_adj;    // saturation, contrast, brightness, grain
uniform vec2 u_px;     // one framebuffer px in texture coordinates
uniform vec2 u_blur;   // tap spread px, tap count
uniform vec4 u_accent;  // second border: its colour
uniform float u_accent_w; // and thickness, px (0 = off)
uniform float u_border; // Liquid Glass rim width, px (0 = off)
uniform vec3 u_refr;    // refraction, colour refraction, glass slab px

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

float sdf_n(vec2 p, vec4 rect, float r, float n) {
    vec2 hs = rect.zw * 0.5;
    return corner(p - (rect.xy + hs), hs, r, n);
}

float hash12(vec2 p) {
    vec3 p3 = fract(vec3(p.xyx) * 0.1031);
    p3 += dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}

// Rotated golden-angle taps over the already small texture: smooth
// without a second pass.
vec3 taps(vec2 uv, float rot) {
    vec3 acc = texture2D(tex, uv).rgb;
    for (int i = 0; i < 16; i++) {
        float fi = float(i);
        if (fi >= u_blur.y) break;
        float rr = sqrt((fi + 0.5) / u_blur.y) * u_blur.x;
        float a = fi * 2.39996323 + rot;
        acc += texture2D(tex, uv + vec2(cos(a), sin(a)) * rr * u_px).rgb;
    }
    return acc / (1.0 + u_blur.y);
}

void main() {
    vec3 fc = vec3(gl_FragCoord.xy, 1.0);
    vec2 p = vec2(dot(u_mx, fc), dot(u_my, fc));
    float d = sdf_n(p, u_rect, u_radius, u_n);
    float cov = clamp(0.5 - d, 0.0, 1.0);
    if (cov <= 0.002) {
        discard;
    }
    float rot = hash12(floor(p)) * 6.2831853;
    // The panels' lens (gpu_shell): near the edge the glass bends what is
    // behind it inward, splitting the colours a little.
    vec2 off = vec2(0.0);
    float disp = 0.0;
    if (u_refr.x > 0.001) {
        float slab = max(u_refr.z, 10.0);
        float rim = clamp(-d / slab, 0.0, 1.0);
        if (rim > 0.01) {
            vec2 e = vec2(1.0, 0.0);
            vec2 g = vec2(sdf_n(p + e.xy, u_rect, u_radius, u_n) - sdf_n(p - e.xy, u_rect, u_radius, u_n),
                          sdf_n(p + e.yx, u_rect, u_radius, u_n) - sdf_n(p - e.yx, u_rect, u_radius, u_n));
            g /= max(length(g), 0.0001);
            float kk = (1.0 - rim) * (1.0 - rim);
            off = g * (u_refr.x * slab * kk * 0.9);
            disp = u_refr.y * 6.0 * kk;
        }
    }
    vec2 uv = v_coords + off * u_px;
    vec3 bg;
    if (disp > 0.05) {
        vec2 dx = vec2(disp, 0.0) * u_px;
        bg = vec3(taps(uv + dx, rot).r, taps(uv, rot).g, taps(uv - dx, rot).b);
    } else {
        bg = taps(uv, rot);
    }
    float luma = dot(bg, vec3(0.2126, 0.7152, 0.0722));
    bg = vec3(luma) + (bg - vec3(luma)) * u_adj.x;
    bg = (bg - 0.5) * u_adj.y + 0.5;
    if (u_adj.z < 1.0) { bg *= u_adj.z; } else { bg += (1.0 - bg) * (u_adj.z - 1.0); }
    bg = clamp(bg, 0.0, 1.0);
    // Tint outside the client area only.
    float in_hole = 0.0;
    if (u_hole.z > 0.0) {
        vec2 hh = u_hole.zw * 0.5;
        vec2 hc = p - (u_hole.xy + hh);
        float hr = hc.x < 0.0 ? (hc.y < 0.0 ? u_hole_r.x : u_hole_r.w) : (hc.y < 0.0 ? u_hole_r.y : u_hole_r.z);
        float hd = corner(hc, hh, hr, u_n);
        in_hole = clamp(0.5 - hd, 0.0, 1.0);
    }
    // On the smoothed rim of that area the client covers a part of the pixel
    // and we the rest: together exactly one coat, or a pale line shows.
    float tint = 1.0 - (1.0 - u_tint.a) / max(1.0 - u_tint.a * in_hole, 0.001);
    bg = mix(bg, u_tint.rgb, in_hole > 0.999 ? 0.0 : clamp(tint, 0.0, 1.0));
    // The client lays its own tint (as much as ours) over the grain in its
    // area: that much more here, so the grain ends up the same.
    float grain = u_adj.w / max(1.0 - u_tint.a * in_hole, 0.2);
    bg = clamp(bg + (hash12(floor(p)) - 0.5) * grain, 0.0, 1.0);
    float a = cov * alpha;
    vec3 outc = bg * a;
    if (u_border > 0.0 && -d < u_border + 0.5) {
        // The rim of the shell's glass (gpu_shell): a thin specular line
        // where the edge faces the top-left light or its reflection.
        vec2 e = vec2(1.0, 0.0);
        vec2 gn = vec2(sdf_n(p + e.xy, u_rect, u_radius, u_n) - sdf_n(p - e.xy, u_rect, u_radius, u_n),
                       sdf_n(p + e.yx, u_rect, u_radius, u_n) - sdf_n(p - e.yx, u_rect, u_radius, u_n));
        gn /= max(length(gn), 0.0001);
        float spec = abs(dot(gn, vec2(-0.5547, -0.8321)));
        spec = 0.18 + 0.82 * spec * spec;
        float edge = clamp(1.0 + d / u_border, 0.0, 1.0);
        float line = clamp(1.0 + d / max(u_border * 0.35, 0.75), 0.0, 1.0);
        float ra = min((line * 0.7 + edge * edge * 0.25) * spec, 0.85) * cov * alpha;
        outc = vec3(ra) + outc * (1.0 - ra);
        a = ra + a * (1.0 - ra);
    }
    if (u_accent_w > 0.0) {
        float band = clamp(0.5 + d + u_accent_w, 0.0, 1.0) * u_accent.a;
        outc = mix(outc, u_accent.rgb * cov * alpha, band);
    }
    gl_FragColor = vec4(outc, a);
}
