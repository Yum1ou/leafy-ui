#version 300 es
precision highp float;

// Analytic shadow: no blur texture, no render-to-texture, one quad. Panels and
// popups get their elevation for free.

in vec2 v_local;

uniform vec4 u_shape;   // width, height, radius, unused
uniform vec4 u_color;   // rgb + alpha
uniform float u_blur;   // shadow radius in px

out vec4 fragColor;

float sd_round_box(vec2 p, vec2 b, float r) {
    vec2 q = abs(p) - b + r;
    return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
}

void main() {
    vec2 half_size = max(u_shape.xy * 0.5, vec2(0.5));
    float radius = clamp(u_shape.z, 0.0, min(half_size.x, half_size.y));
    vec2 p = v_local - half_size;
    float d = sd_round_box(p, half_size, radius);

    // Squared falloff reads closer to Material elevation than a linear ramp.
    float t = clamp(d / max(u_blur, 0.001), 0.0, 1.0);
    float a = u_color.a * (1.0 - t) * (1.0 - t);
    if (a <= 0.002) {
        discard;
    }
    fragColor = vec4(u_color.rgb * a, a);
}
