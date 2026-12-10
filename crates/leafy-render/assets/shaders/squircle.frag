#version 300 es
precision highp float;

// Solid surfaces: cards, buttons, pressed states, tooltips.
// Same superellipse as glass, so corners always nest correctly.

in vec2 v_local;

uniform vec4 u_shape;   // width, height, radius, squircle
uniform vec4 u_color;   // straight rgba
uniform float u_soft;   // antialias width in px

out vec4 fragColor;

float sd_round_box(vec2 p, vec2 b, float r) {
    vec2 q = abs(p) - b + r;
    return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
}

float superellipse(vec2 p, vec2 b, float n) {
    vec2 q = abs(p) / max(b, vec2(1.0));
    return pow(pow(q.x, n) + pow(q.y, n), 1.0 / n);
}

void main() {
    vec2 half_size = max(u_shape.xy * 0.5, vec2(0.5));
    float n = u_shape.w;
    vec2 p = v_local - half_size;

    // Blending a circular corner into a superellipse keeps small controls
    // (chips, icon buttons) from looking too square at 8 px radius.
    float radius = clamp(u_shape.z, 0.0, min(half_size.x, half_size.y));
    float sdf_round = sd_round_box(p, half_size, radius);
    float f = superellipse(p, half_size, n);
    float e = 1.0;
    float fx = superellipse(p + vec2(e, 0.0), half_size, n)
             - superellipse(p - vec2(e, 0.0), half_size, n);
    float fy = superellipse(p + vec2(0.0, e), half_size, n)
             - superellipse(p - vec2(0.0, e), half_size, n);
    float glen = max(length(vec2(fx, fy)) / (2.0 * e), 1e-4);
    float sdf_super = (f - 1.0) / glen;

    float use = clamp(radius / max(min(half_size.x, half_size.y), 1.0), 0.0, 1.0);
    float sdf = mix(sdf_round, sdf_super, use * use);

    float soft = max(u_soft, 0.35);
    float coverage = 1.0 - smoothstep(-soft, soft, sdf);
    if (coverage <= 0.001) {
        discard;
    }
    float alpha = u_color.a * coverage;
    fragColor = vec4(u_color.rgb * alpha, alpha);
}
