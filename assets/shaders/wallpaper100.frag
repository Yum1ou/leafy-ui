// LeafyUI wallpaper, GLSL ES 1.00 form used by Smithay's pixel-shader hook.
// No #version directive: the compositor prepends it. `size` and `v_coords` are
// provided by Smithay; everything else is an additional uniform.
//
// Three wide, very soft tonal blobs over the Catppuccin base, a gentle
// vignette and static grain. The old four huge sine bands read as one flat
// purple glow; this keeps the desktop dark so glass panels, the dock and the
// bar stay legible.
precision highp float;

varying vec2 v_coords;
uniform vec2 size;
uniform vec3 u_tint;
uniform float u_time;
uniform float u_speed;
uniform float u_intensity;
uniform float u_scale;

float hash(vec2 p) {
    return fract(sin(dot(p, vec2(127.1, 311.7))) * 43758.5453);
}

// Soft round glow: 1 at the centre, 0 at `radius`.
float glow(vec2 uv, vec2 c, float radius) {
    vec2 d = (uv - c) * vec2(size.x / size.y, 1.0);
    float t = clamp(length(d) / max(radius, 0.001), 0.0, 1.0);
    float s = 1.0 - t;
    return s * s * (3.0 - 2.0 * s);
}

void main() {
    vec2 uv = gl_FragCoord.xy / size;
    float t = u_time * u_speed;

    vec3 base = mix(vec3(0.075, 0.072, 0.105), vec3(0.105, 0.100, 0.145), uv.y);
    vec3 col = base;

    // Slight drift keeps a static wallpaper from looking dead, at a cost of
    // one sin per blob.
    float drift = sin(t * 0.35) * 0.015;
    float a = glow(uv, vec2(0.78 + drift, 0.72 - drift * 0.5), 0.62);
    float b = glow(uv, vec2(0.16 - drift, 0.18 + drift), 0.52);
    float c = glow(uv, vec2(0.30, 1.05), 0.46);
    col += u_tint * a * 0.34 * u_intensity;
    col += vec3(0.30, 0.42, 0.72) * b * 0.14 * u_intensity;
    col += vec3(0.55, 0.30, 0.45) * c * 0.10 * u_intensity;

    // Gentle vignette so the bar and dock read as floating over the desktop.
    vec2 v = uv - 0.5;
    col *= 1.0 - 0.42 * dot(v, v);

    // Static grain hides banding without a texture or per-frame CPU work.
    col += (hash(gl_FragCoord.xy + 0.5) - 0.5) * 0.018;
    gl_FragColor = vec4(max(col, vec3(0.0)), 1.0);
}
