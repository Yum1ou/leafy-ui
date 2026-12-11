#version 300 es
// LeafyUI wallpaper effect.
//
// One fullscreen pass, no borders and no liquid-glass rim. Three wide, very
// soft tonal blobs over the Catppuccin base, a vignette and static grain; the
// pointer ripple is an optional layer and is skipped when u_ripple < 0.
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

float glow(vec2 uv, vec2 c, float radius) {
    vec2 d = (uv - c) * vec2(u_resolution.x / u_resolution.y, 1.0);
    float t = clamp(length(d) / max(radius, 0.001), 0.0, 1.0);
    float s = 1.0 - t;
    return s * s * (3.0 - 2.0 * s);
}

void main() {
    vec2 uv = gl_FragCoord.xy / u_resolution;
    float t = u_time * u_speed;

    vec3 base = mix(vec3(0.075, 0.072, 0.105), vec3(0.105, 0.100, 0.145), uv.y);
    vec3 color = base;

#if !defined(EFFECT_SOLID)
    // EFFECT_AURORA (default) and EFFECT_MESH share the soft tonal field;
    // MESH adds a faint low-frequency modulation so the two remain distinct.
    float drift = sin(t * 0.35) * 0.015;
    float a = glow(uv, vec2(0.78 + drift, 0.72 - drift * 0.5), 0.62 * u_scale);
    float b = glow(uv, vec2(0.16 - drift, 0.18 + drift), 0.52 * u_scale);
    float c = glow(uv, vec2(0.30, 1.05), 0.46 * u_scale);
    color += u_tint * a * 0.34 * u_intensity;
    color += vec3(0.30, 0.42, 0.72) * b * 0.14 * u_intensity;
    color += vec3(0.55, 0.30, 0.45) * c * 0.10 * u_intensity;
#if defined(EFFECT_MESH)
    color *= 0.94 + 0.06 * sin(uv.x * 11.0 + t * 0.2) * sin(uv.y * 9.0 - t * 0.15);
#endif
#endif

    // Pointer ripple: expanding rings that fade with age, added after the
    // base field so they never tint the whole desktop.
    if (u_ripple >= 0.0) {
        vec2 pointer = vec2(0.5);
        float d = length((uv - pointer) * vec2(u_resolution.x / u_resolution.y, 1.0));
        float ring = sin(d * 9.0 - u_ripple * 18.0) * exp(-d * 1.4);
        color += u_tint * ring * 0.10 * u_intensity * exp(-u_ripple * 1.7);
    }

    vec2 v = uv - 0.5;
    color *= 1.0 - 0.42 * dot(v, v);

    // One cheap grain value hides 8-bit banding; it is static per pixel.
    color += (hash(gl_FragCoord.xy + 0.5) - 0.5) * 0.018;
    out_color = vec4(max(color, vec3(0.0)), 1.0);
}
