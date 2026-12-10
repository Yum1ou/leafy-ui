#version 300 es
// LeafyUI wallpaper effect.
//
// One fullscreen pass, no borders and no liquid-glass rim. The pointer ripple is
// an optional layer: when u_ripple < 0 it is skipped entirely.
precision highp float;

uniform vec2 u_resolution;
uniform vec3 u_tint;
uniform float u_time;
uniform float u_speed;
uniform float u_intensity;
uniform float u_scale;
uniform float u_ripple;

out vec4 out_color;

float hash(vec2 p) {
    return fract(sin(dot(p, vec2(127.1, 311.7))) * 43758.5453);
}

float noise(vec2 p) {
    vec2 i = floor(p);
    vec2 f = fract(p);
    vec2 u = f * f * (3.0 - 2.0 * f);
    return mix(
        mix(hash(i), hash(i + vec2(1.0, 0.0)), u.x),
        mix(hash(i + vec2(0.0, 1.0)), hash(i + vec2(1.0, 1.0)), u.x),
        u.y
    );
}

// Four rotated sine bands read as slow aurora curtains without a texture.
vec3 aurora(vec2 uv, float t) {
    float a = sin(uv.x * 2.4 + t * 0.8) * 0.5 + 0.5;
    float b = sin(uv.y * 3.1 - t * 0.6 + a) * 0.5 + 0.5;
    float c = sin((uv.x + uv.y) * 2.0 + t * 0.4) * 0.5 + 0.5;
    vec3 deep = vec3(0.035, 0.045, 0.07);
    vec3 mid = mix(u_tint * 0.35, vec3(0.09, 0.12, 0.2), 0.55);
    vec3 high = u_tint * 0.55 + vec3(0.05);
    return mix(deep, mix(mid, high, b * 0.7 + c * 0.3), a * u_intensity);
}

void main() {
    vec2 uv = gl_FragCoord.xy / u_resolution;
    vec2 p = (uv - 0.5) * vec2(u_resolution.x / u_resolution.y, 1.0) * u_scale;
    float t = u_time * u_speed;

    vec3 color;
#if defined(EFFECT_AURORA)
    color = aurora(uv, t);
#elif defined(EFFECT_MESH)
    float m = noise(p * 1.7 + t * 0.15) * noise(p * 2.9 - t * 0.1);
    color = mix(vec3(0.03, 0.04, 0.06), u_tint * 0.5, m * u_intensity);
#else
    color = mix(vec3(0.02, 0.03, 0.05), u_tint * 0.28, uv.y);
#endif

    // Pointer ripple: expanding rings that fade with age, added after the base
    // field so they never tint the whole desktop.
    if (u_ripple >= 0.0) {
        vec2 pointer = vec2(0.5);
        float d = length(p - pointer * u_scale);
        float ring = sin(d * 9.0 - u_ripple * 18.0) * exp(-d * 1.4);
        color += u_tint * ring * 0.12 * u_intensity * exp(-u_ripple * 1.7);
    }

    // One cheap grain value hides 8-bit banding; it is static per pixel.
    color += (hash(gl_FragCoord.xy + 0.5) - 0.5) * 0.012;
    out_color = vec4(color, 1.0);
}
