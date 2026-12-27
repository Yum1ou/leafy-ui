#version 100
//_DEFINES_
#if defined(EXTERNAL)
#extension GL_OES_EGL_image_external : require
#endif
// Emoji floating up over the wallpaper, making way for the pointer. The
// texture holds twelve of them, four to a row (`leafy_render::emoji::sheet`).
precision highp float;
#if defined(EXTERNAL)
uniform samplerExternalOES tex;
#else
uniform sampler2D tex;
#endif
uniform float alpha;
varying vec2 v_coords;
uniform vec2 u_size;
uniform float u_time;
uniform vec2 u_ptr;
uniform float u_k;

float h1(float n) { return fract(sin(n * 127.1 + 3.7) * 43758.5453); }

void main() {
    vec2 R = vec2(u_size.x / u_size.y, 1.0) * 1080.0;
    vec2 p = v_coords * R;
    vec4 o = vec4(0.0);
    for (int i = 0; i < 24; i++) {
        float n = float(i), r = 12.0 + h1(n) * 11.0;
        // A lane each, so they never pile up; every flight in another place.
        float t = u_time / (26.0 + h1(n + 40.0) * 18.0) + h1(n + 80.0), trip = floor(t);
        vec2 c = vec2((mod(n * 7.0, 24.0) + 0.2 + 0.6 * h1(n + trip * 31.0)) / 24.0 * R.x, mix(R.y + 60.0, -60.0, t - trip));
        c.x += sin(u_time * 0.6 + n * 2.0) * 12.0;
        vec2 away = c - u_ptr;
        float d = max(length(away), 1.0);
        c += away / d * max(240.0 - d, 0.0) * 0.35;
        vec2 q = p - c;
        if (dot(q, q) > r * r * 2.0) continue;
        float a = sin(u_time * (0.9 + 0.4 * h1(n + 9.0)) + n) * 0.25, s = sin(a), k = cos(a);
        q = vec2(k * q.x + s * q.y, k * q.y - s * q.x) / r * 0.5 + 0.5;
        if (q.x < 0.01 || q.y < 0.01 || q.x > 0.99 || q.y > 0.99) continue;
        float g = floor(mod(n + trip * 5.0, 12.0));
        vec4 e = texture2D(tex, (vec2(mod(g, 4.0), floor(g / 4.0)) + q) / vec2(4.0, 3.0));
        o = e + o * (1.0 - e.a);
    }
    gl_FragColor = o * clamp(0.9 * u_k, 0.0, 1.0) * alpha;
}
