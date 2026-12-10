// LeafyUI wallpaper, GLSL ES 1.00 form used by Smithay's pixel-shader hook.
// No #version directive: the compositor prepends it. `size` and `v_coords` are
// provided by Smithay; everything else is an additional uniform.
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

void main() {
    vec2 uv = gl_FragCoord.xy / size;
    vec2 p = (uv - 0.5) * vec2(size.x / size.y, 1.0) * u_scale;
    float t = u_time * u_speed;

    float a = sin(uv.x * 2.4 + t * 0.8) * 0.5 + 0.5;
    float b = sin(uv.y * 3.1 - t * 0.6 + a) * 0.5 + 0.5;
    float c = sin((uv.x + uv.y) * 2.0 + t * 0.4) * 0.5 + 0.5;

    vec3 deep = vec3(0.035, 0.045, 0.07);
    vec3 mid = mix(u_tint * 0.35, vec3(0.09, 0.12, 0.2), 0.55);
    vec3 high = u_tint * 0.55 + vec3(0.05);
    vec3 color = mix(deep, mix(mid, high, b * 0.7 + c * 0.3), a * u_intensity);

    // Static grain hides banding without a texture or per-frame CPU work.
    color += (hash(gl_FragCoord.xy + 0.5) - 0.5) * 0.012;
    gl_FragColor = vec4(color, 1.0);
}
