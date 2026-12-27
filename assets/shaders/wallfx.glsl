// Effects over the wallpaper. Only the chosen ones are compiled in
// (`wallfx::shader`): every block below its marker line is one effect, `fx_*`
// returning a premultiplied colour. `p` is the place in units of 1/1080 of
// the screen's height, `R` the screen in the same units.
precision highp float;
varying vec2 v_coords;
uniform vec2 size;
uniform float alpha;
uniform float u_time;
uniform vec2 u_ptr;
uniform vec4 u_tail0;
uniform vec4 u_tail1;
uniform vec3 u_acc;
uniform vec3 u_acc2;
uniform vec3 u_ink;
uniform vec4 u_lo;
uniform vec4 u_hi;
uniform float u_k;
uniform float u_beat;
uniform vec4 u_clock;

float h1(float n) { return fract(sin(n * 127.1 + 3.7) * 43758.5453); }
float h2(vec2 p) { return fract(sin(dot(mod(p, 977.0), vec2(127.1, 311.7))) * 43758.5453); }
vec4 ink(vec3 c, float a) { a = clamp(a, 0.0, 1.0); return vec4(c * a, a); }
vec4 over(vec4 a, vec4 b) { return a + b * (1.0 - a.a); }
float disc(vec2 d, float r) { return smoothstep(r + 1.0, r - 1.0, length(d)); }
mat2 turn(float a) { float c = cos(a), s = sin(a); return mat2(c, -s, s, c); }
vec3 party(float n) {
    return n < 0.25 ? u_acc : n < 0.5 ? u_acc2 : n < 0.75 ? mix(u_acc, vec3(1.0, 0.75, 0.55), 0.6) : mix(u_acc2, vec3(0.6, 0.95, 0.75), 0.6);
}
float band(float i) {
    if (i < 4.0) return i < 1.0 ? u_lo.x : i < 2.0 ? u_lo.y : i < 3.0 ? u_lo.z : u_lo.w;
    return i < 5.0 ? u_hi.x : i < 6.0 ? u_hi.y : i < 7.0 ? u_hi.z : u_hi.w;
}
// The same without steps, `t` 0..1 through all of them.
float tone(float t) {
    float x = clamp(t, 0.0, 1.0) * 7.0, i = floor(x);
    return mix(band(i), band(min(i + 1.0, 7.0)), smoothstep(0.0, 1.0, x - i));
}
float noise(vec2 p) {
    vec2 i = floor(p), f = fract(p);
    f = f * f * (3.0 - 2.0 * f);
    return mix(mix(h2(i), h2(i + vec2(1.0, 0.0)), f.x), mix(h2(i + vec2(0.0, 1.0)), h2(i + 1.0), f.x), f.y);
}
// Falling (or, with a negative speed, rising) things on a grid of cells: the
// place inside the nearest one, and its random number in `id`.
vec2 fall(vec2 p, float cell, float speed, float sway, float layer, out float id) {
    float col = floor(p.x / cell);
    float n = h1(col + layer * 57.0);
    float y = p.y - u_time * speed * (0.7 + 0.6 * n) + n * 700.0;
    float row = floor(y / cell);
    id = h2(vec2(col + layer * 31.0, row));
    vec2 c = vec2(fract(p.x / cell) - 0.5, fract(y / cell) - 0.5) * cell;
    float r = fract(id * 7.31);
    c.x -= (r - 0.5) * cell * 0.5 + sin(u_time * (0.4 + r) + id * 6.28) * sway;
    c.y -= (fract(id * 13.7) - 0.5) * cell * 0.5;
    return c;
}

//@ snow
vec4 fx_snow(vec2 p, vec2 R) {
    float a = 0.0;
    for (int i = 0; i < 3; i++) {
        float l = float(i), id;
        vec2 d = fall(p, 90.0 + l * 45.0, 34.0 + l * 26.0, 12.0, l, id);
        float r = 1.6 + l * 1.4 + id * 1.6;
        a = max(a, smoothstep(r * 1.6, r * 0.4, length(d)) * (0.35 + 0.2 * l) * step(0.25, id));
    }
    return ink(mix(vec3(1.0), u_ink, 0.3), a);
}

//@ rain
vec4 fx_rain(vec2 p, vec2 R) {
    vec2 q = vec2(p.x + p.y * 0.2, p.y);
    float a = 0.0;
    for (int i = 0; i < 2; i++) {
        float l = float(i), id;
        vec2 d = fall(q * vec2(1.0, 0.45), 58.0 + l * 34.0, 330.0 + l * 170.0, 0.0, l, id);
        float len = 5.0 + id * 7.0;
        a = max(a, smoothstep(1.3, 0.3, abs(d.x)) * smoothstep(len, len * 0.2, abs(d.y)) * (0.22 + 0.14 * l) * step(0.35, id));
    }
    return ink(mix(u_ink, u_acc, 0.35), a);
}

//@ stars
vec4 fx_stars(vec2 p, vec2 R) {
    vec2 c = floor(p / 74.0);
    float n = h2(c);
    vec2 d = (fract(p / 74.0) - 0.5) * 74.0 - (vec2(fract(n * 9.1), fract(n * 17.3)) - 0.5) * 50.0;
    float tw = 0.5 + 0.5 * sin(u_time * (0.5 + n * 1.6) + n * 40.0);
    float r = 0.9 + fract(n * 31.0) * 1.5;
    float glow = exp(-dot(d, d) / (r * r * 14.0)) * 0.25;
    return ink(mix(vec3(1.0), u_acc, fract(n * 5.0) * 0.5), (disc(d, r) * 0.8 + glow) * tw * step(0.35, n));
}

//@ fireflies
vec4 fx_fireflies(vec2 p, vec2 R) {
    float a = 0.0, core = 0.0;
    for (int i = 0; i < 16; i++) {
        float n = float(i), t = u_time * (0.05 + 0.05 * h1(n + 9.0));
        vec2 c = R * vec2(0.5 + 0.48 * sin(t * 1.3 + h1(n) * 6.28 + 0.4 * sin(t * 3.1 + n)), 0.55 + 0.42 * sin(t * 1.7 + h1(n + 40.0) * 6.28));
        float on = smoothstep(-0.2, 0.9, sin(u_time * (0.6 + h1(n + 3.0)) + n * 2.4));
        vec2 d = p - c;
        a += exp(-dot(d, d) / 420.0) * 0.5 * on;
        core += exp(-dot(d, d) / 7.0) * on;
    }
    return ink(mix(vec3(1.0, 0.87, 0.45), vec3(1.0), clamp(core, 0.0, 1.0) * 0.6), a + core * 0.8);
}

//@ petals
vec4 fx_petals(vec2 p, vec2 R) {
    vec4 o = vec4(0.0);
    for (int i = 0; i < 2; i++) {
        float l = float(i), id;
        vec2 d = fall(p - vec2(u_time * 14.0, 0.0), 150.0 + l * 60.0, 38.0 + l * 18.0, 30.0, l, id);
        d = turn(u_time * (0.4 + id) + id * 6.28) * d;
        d.y /= 0.45 + 0.35 * abs(sin(u_time * 0.8 + id * 9.0));
        float r = 7.0 + l * 3.0;
        // A petal: two circles crossing, with a notch.
        float s = max(length(d - vec2(0.0, r * 0.45)), length(d + vec2(0.0, r * 0.45))) - r;
        s = max(s, 2.5 - length(d - vec2(r * 0.95, 0.0)));
        o = over(ink(mix(vec3(1.0, 0.72, 0.8), vec3(1.0, 0.87, 0.91), id), smoothstep(1.0, -1.0, s) * 0.62 * step(0.35, id)), o);
    }
    return o;
}

//@ bubbles
vec4 fx_bubbles(vec2 p, vec2 R) {
    float a = 0.0;
    for (int i = 0; i < 2; i++) {
        float l = float(i), id;
        vec2 d = fall(p, 210.0 + l * 90.0, -30.0 - l * 16.0, 18.0, l, id);
        float r = 12.0 + id * 26.0 + l * 10.0, k = length(d);
        float rim = smoothstep(2.2, 0.0, abs(k - r)) * 0.4 + smoothstep(r, 0.0, r - k) * step(k, r) * 0.13;
        a = max(a, (rim + disc(d + vec2(r * 0.38, r * 0.4), r * 0.13) * 0.5) * step(0.4, id));
    }
    return ink(mix(vec3(1.0), u_acc, 0.4), a);
}

//@ aurora
vec4 fx_aurora(vec2 p, vec2 R) {
    vec4 o = vec4(0.0);
    float x = p.x / R.y;
    for (int i = 0; i < 3; i++) {
        float n = float(i), t = u_time * (0.05 + 0.016 * n);
        float y = R.y * (0.16 + 0.09 * n) + sin(x * 2.1 + t * 4.0 + n * 2.0) * 70.0 + sin(x * 4.7 - t * 6.0 + n) * 28.0;
        float d = p.y - y;
        float rays = 0.72 + 0.28 * sin(x * 38.0 + sin(x * 7.0 + t * 9.0) * 3.0 + n * 5.0);
        float a = (d < 0.0 ? exp(d / 16.0) : exp(-d / (190.0 + 60.0 * n))) * rays;
        o = over(ink(n < 1.0 ? u_acc : n < 2.0 ? u_acc2 : mix(u_acc, vec3(0.45, 1.0, 0.75), 0.6), a * 0.24), o);
    }
    return o;
}

//@ meteors
vec4 fx_meteors(vec2 p, vec2 R) {
    float a = 0.0;
    for (int i = 0; i < 4; i++) {
        float n = float(i), T = 7.0 + n * 2.6, t = u_time / T + h1(n), k = floor(t), f = fract(t) * T / 1.5;
        if (f > 1.0) continue;
        vec2 dir = normalize(vec2(-1.0, 0.52));
        vec2 head = vec2(R.x * (0.35 + 0.75 * h1(k + n * 13.0)), R.y * 0.45 * h1(k * 3.0 + n)) + dir * f * 760.0;
        vec2 d = p - head;
        float along = -dot(d, dir), side = abs(dot(d, vec2(dir.y, -dir.x)));
        float len = 190.0 * smoothstep(0.0, 0.3, f);
        a += step(0.0, along) * smoothstep(len, 0.0, along) * smoothstep(1.7, 0.2, side) * sin(f * 3.14159);
        a += exp(-dot(d, d) / 14.0) * sin(f * 3.14159);
    }
    return ink(mix(vec3(1.0), u_acc, 0.25), a * 0.85);
}

//@ confetti
vec4 fx_confetti(vec2 p, vec2 R) {
    vec4 o = vec4(0.0);
    for (int i = 0; i < 2; i++) {
        float l = float(i), id;
        vec2 d = fall(p, 105.0 + l * 40.0, 62.0 + l * 30.0, 14.0, l, id);
        d = turn(u_time * (id - 0.5) * 4.0 + id * 6.28) * d;
        d.y /= 0.25 + 0.75 * abs(cos(u_time * (1.0 + id * 2.0) + id * 20.0));
        vec2 b = abs(d) - vec2(3.4, 5.6);
        o = over(ink(party(fract(id * 11.0)), smoothstep(1.0, -0.6, max(b.x, b.y)) * 0.7 * step(0.35, id)), o);
    }
    return o;
}

//@ glitter
vec4 fx_glitter(vec2 p, vec2 R) {
    vec2 c = floor(p / 118.0);
    float n = h2(c), t = u_time * (0.22 + 0.2 * n) + n * 20.0;
    float k = h2(c + floor(t) * 7.0), f = sin(fract(t) * 3.14159);
    vec2 d = abs((fract(p / 118.0) - 0.5) * 118.0 - (vec2(k, fract(k * 17.0)) - 0.5) * 78.0);
    float r = (5.0 + 9.0 * fract(k * 41.0)) * f;
    // A four-pointed star: the inside of a hyperbola.
    float a = smoothstep(1.3, 0.5, (d.x * d.y * 5.0 + d.x + d.y) / max(r, 0.01)) + exp(-dot(d, d) / (r * r + 1.0)) * 0.3 * f;
    return ink(mix(vec3(1.0), party(fract(k * 5.0)), 0.55), a * 0.75 * step(0.3, k));
}

//@ glow
vec4 fx_glow(vec2 p, vec2 R) {
    float d = length(p - u_ptr) / 290.0;
    float s = clamp(1.0 - d, 0.0, 1.0);
    return ink(u_acc, s * s * (3.0 - 2.0 * s) * 0.24);
}

//@ trail
float seg(vec2 p, vec2 a, vec2 b) {
    vec2 q = b - a;
    return length(p - a - q * clamp(dot(p - a, q) / max(dot(q, q), 0.001), 0.0, 1.0));
}
vec4 fx_trail(vec2 p, vec2 R) {
    float a = 0.0;
    a = max(a, 0.5 * smoothstep(9.0, 0.0, seg(p, u_ptr, u_tail0.xy)));
    a = max(a, 0.36 * smoothstep(7.0, 0.0, seg(p, u_tail0.xy, u_tail0.zw)));
    a = max(a, 0.22 * smoothstep(5.0, 0.0, seg(p, u_tail0.zw, u_tail1.xy)));
    a = max(a, 0.12 * smoothstep(4.0, 0.0, seg(p, u_tail1.xy, u_tail1.zw)));
    // Nothing while the pointer rests.
    a *= smoothstep(2.0, 40.0, length(u_ptr - u_tail1.zw));
    return ink(mix(u_acc, u_ink, 0.25), a);
}

//@ repel
vec4 fx_repel(vec2 p, vec2 R) {
    float a = 0.0, hot = 0.0;
    vec2 g = vec2(118.0), c = floor(p / g);
    for (int y = -1; y <= 1; y++) for (int x = -1; x <= 1; x++) {
        vec2 k = c + vec2(float(x), float(y)), home = (k + 0.5) * g, away = home - u_ptr;
        float d = max(length(away), 1.0), push = max(0.0, 200.0 - d) * 0.5;
        float r = 2.6 + 2.0 * h2(k) + push * 0.03;
        float m = disc(p - home - away / d * push, r) * (0.2 + min(0.5, push / 110.0));
        a = max(a, m);
        hot = max(hot, step(0.75, h2(k + 5.0)) * step(0.001, m));
    }
    return ink(mix(u_ink, u_acc, hot), a);
}

//@ equalizer
vec4 fx_equalizer(vec2 p, vec2 R) {
    float w = R.x / 32.0, i = floor(p.x / w), x = i / 4.0;
    float lv = mix(band(floor(x)), band(min(floor(x) + 1.0, 7.0)), fract(x)) * (0.85 + 0.3 * h1(i));
    float hh = 6.0 + lv * R.y * 0.32, r = w * 0.5 - 3.0;
    vec2 d = vec2(p.x - (i + 0.5) * w, R.y + r - p.y);
    d.y = d.y - max(hh, r) + r;
    d.y = max(d.y, 0.0);
    return ink(u_acc, disc(d, r) * (0.2 + lv * 0.42));
}

//@ rings
vec4 fx_rings(vec2 p, vec2 R) {
    float b = max(u_lo.x, u_lo.y), d = length(p - R * 0.5), a = 0.0;
    for (int i = 0; i < 4; i++) {
        float n = float(i), r = (130.0 + n * 85.0) * (1.0 + b * (0.28 - n * 0.04));
        a += smoothstep(2.4, 0.6, abs(d - r)) * (0.09 + b * 0.5 / (1.0 + n * 0.6));
    }
    return ink(u_acc, a);
}

//@ orbs
vec4 fx_orbs(vec2 p, vec2 R) {
    vec4 o = vec4(0.0);
    float w = R.x / 24.0, i0 = floor(p.x / w);
    for (int k = -1; k <= 1; k++) {
        float i = i0 + float(k);
        if (i < 0.0 || i > 23.0) continue;
        float lv = band(mod(i, 8.0)), r = 6.0 + lv * 18.0;
        vec2 c = vec2((i + 0.5) * w, R.y * 0.84 - lv * R.y * 0.42 - mod(i, 3.0) * 26.0 + sin(u_time * 0.8 + i) * 5.0);
        o = over(ink(mod(i, 3.0) < 0.5 ? u_ink : u_acc, disc(p - c, r) * (0.18 + lv * 0.55)), o);
    }
    return o;
}

//@ xmb
vec4 fx_xmb(vec2 p, vec2 R) {
    float x = p.x / R.x, t = u_time * 0.25;
    vec4 o = vec4(0.0);
    for (int i = 0; i < 3; i++) {
        float n = float(i);
        float y = R.y * (0.56 + n * 0.05) + sin(x * (3.2 + n * 0.7) + t * (1.0 + n * 0.3) + n * 1.9) * 66.0 + sin(x * 7.3 - t * 1.4 + n) * 20.0;
        float d = p.y - y;
        o = over(ink(mix(u_ink, u_acc, 0.45), smoothstep(-1.2, 1.2, d) * exp(-max(d, 0.0) / 210.0) * 0.17 + smoothstep(2.6, 0.0, abs(d)) * 0.3), o);
    }
    return o;
}

//@ psp
vec4 fx_psp(vec2 p, vec2 R) {
    float x = p.x / R.x;
    vec4 o = vec4(0.0);
    for (int i = 0; i < 5; i++) {
        float n = float(i), ph = u_time * 0.3 * (0.7 + n * 0.2) + n * 1.3, amp = R.y * (0.1 + n * 0.02);
        float s = sin(x * 3.6 + ph), w = sin(x * 3.14159);
        float y = R.y * (0.3 + n * 0.1) + (x - 0.5) * R.y * 0.25 + s * amp * w;
        // Divided by the slope, so steep parts are no thicker.
        float dy = (R.y * 0.25 + amp * (3.6 * cos(x * 3.6 + ph) * w + s * 3.14159 * cos(x * 3.14159))) / R.x;
        float d = abs(p.y - y) / sqrt(1.0 + dy * dy), th = 1.1 + n * 0.25;
        o = over(ink(mod(n, 2.0) > 0.5 ? u_ink : u_acc, smoothstep(th + 1.0, th - 0.6, d) * 0.34 + exp(-d / 14.0) * 0.05), o);
    }
    float id;
    vec2 d = fall(p, 170.0, 9.0, 20.0, 3.0, id);
    return over(ink(u_ink, disc(d, 1.2 + id * 2.0) * (0.12 + 0.2 * abs(sin(u_time * 0.6 + id * 20.0))) * step(0.4, id)), o);
}

//@ ps4
vec4 fx_ps4(vec2 p, vec2 R) {
    vec4 o = vec4(0.0);
    vec2 look = (u_ptr / R - 0.5) * 46.0;
    for (int i = 0; i < 2; i++) {
        float l = float(i), id, r = 15.0 + l * 9.0;
        vec2 d = fall(p + look * (0.5 + l), 200.0 + l * 90.0, -26.0 - l * 13.0, 9.0, l, id);
        d = turn(u_time * (id - 0.5) * 0.7) * d;
        float k = floor(fract(id * 23.0) * 4.0), s;
        if (k < 1.0) s = abs(length(d) - r);
        else if (k < 2.0) s = abs(max(abs(d.x), abs(d.y)) - r * 0.88);
        else if (k < 3.0) { vec2 q = abs(d); s = max(abs(q.x - q.y) * 0.7071, max(q.x, q.y) - r * 0.85); }
        else s = abs(max(abs(d.x) * 0.866 + d.y * 0.5, -d.y) - r * 0.55);
        vec3 c = k < 1.0 ? vec3(1.0, 0.5, 0.5) : k < 2.0 ? vec3(0.95, 0.6, 0.85) : k < 3.0 ? vec3(0.55, 0.7, 1.0) : vec3(0.45, 0.9, 0.8);
        o = over(ink(mix(c, u_ink, 0.25), smoothstep(2.4, 1.0, s) * (0.3 + 0.16 * l) * step(0.3, id)), o);
    }
    return o;
}

//@ shapes
vec4 fx_shapes(vec2 p, vec2 R) {
    vec4 o = vec4(0.0);
    vec2 g = vec2(290.0), c = floor(p / g);
    for (int y = -1; y <= 1; y++) for (int x = -1; x <= 1; x++) {
        vec2 k = c + vec2(float(x), float(y));
        float n = h2(k + 3.0);
        vec2 home = (k + 0.5 + (vec2(n, fract(n * 19.0)) - 0.5) * 0.55) * g, away = home - u_ptr;
        float d = max(length(away), 1.0);
        vec2 q = p - home - away / d * max(0.0, 330.0 - d) * 0.28;
        float a = atan(q.y, q.x) + u_time * (n > 0.5 ? 0.09 : -0.09), r = (34.0 + 50.0 * fract(n * 7.0)) * (1.0 + 0.06 * sin(u_time * 0.6 + n * 9.0));
        float m = floor(fract(n * 29.0) * 6.0);
        // Expressive shapes as a radius that depends on the angle.
        float e = m < 1.0 ? 1.0 : m < 2.0 ? 1.0 + 0.09 * cos(a * 4.0) : m < 3.0 ? 1.0 + 0.06 * cos(a * 12.0) : m < 4.0 ? 0.88 + 0.2 * abs(cos(a * 2.0)) : m < 5.0 ? 1.0 + 0.13 * cos(a * 8.0) : 0.86 + 0.18 * abs(cos(a * 3.0));
        o = over(ink(party(fract(n * 13.0)), smoothstep(1.2, -1.2, length(q) - r * e) * 0.2 * step(0.3, n)), o);
    }
    return o;
}

//@ emoji
float heart(vec2 d) {
    d.x = abs(d.x); d.y = -d.y + 0.05;
    if (d.y + d.x > 1.0) return length(d - vec2(0.25, 0.75)) - 0.3536;
    float m = max(d.x + d.y, 0.0) * 0.5;
    return sqrt(min(dot(d - vec2(0.0, 1.0), d - vec2(0.0, 1.0)), dot(d - m, d - m))) * sign(d.x - d.y);
}
vec4 fx_emoji(vec2 p, vec2 R) {
    float id;
    vec2 d = fall(p, 190.0, -34.0, 16.0, 0.0, id) / 17.0;
    d = turn(sin(u_time * 0.7 + id * 20.0) * 0.3) * d;
    float k = floor(fract(id * 37.0) * 4.0), e = 1.2 / 17.0;
    vec4 o;
    if (k < 1.0) o = ink(vec3(0.95, 0.3, 0.38), smoothstep(e, -e, heart(d * 0.6 + vec2(0.0, -0.5))));
    else if (k < 2.0) {
        // Five points: one corner folded onto all.
        float w = 0.6283, a = mod(atan(d.x, -d.y) + w, 2.0 * w) - w;
        vec2 q = length(d) * vec2(cos(a), abs(sin(a)));
        float s = dot(q - vec2(1.08, 0.0), normalize(vec2(0.55 * sin(w), 1.08 - 0.55 * cos(w))));
        o = ink(vec3(1.0, 0.82, 0.3), smoothstep(e, -e, s));
    } else {
        // A face: smiling, or with hearts for eyes.
        o = ink(vec3(1.0, 0.83, 0.33), smoothstep(1.0 + e, 1.0 - e, length(d)));
        vec2 q = vec2(abs(d.x) - 0.36, d.y + 0.22);
        float eye = k < 3.0 ? smoothstep(0.15, 0.09, length(q * vec2(1.0, 0.75))) : smoothstep(e, -e, heart(q * 2.6 + vec2(0.0, -0.5)));
        o = over(ink(k < 3.0 ? vec3(0.3, 0.2, 0.1) : vec3(0.92, 0.25, 0.33), eye), o);
        float smile = smoothstep(0.09, 0.03, abs(length(d - vec2(0.0, 0.02)) - 0.6)) * smoothstep(0.12, 0.22, d.y);
        o = over(ink(vec3(0.3, 0.2, 0.1), smile), o);
    }
    return o * 0.62 * step(0.35, id);
}

//@ clouds
vec4 fx_clouds(vec2 p, vec2 R) {
    float a = 0.0;
    for (int i = 0; i < 7; i++) {
        float n = float(i), w = 230.0 + h1(n) * 200.0, h = w * 0.5;
        float x = mod(u_time * (9.0 + h1(n + 5.0) * 7.0) + h1(n + 11.0) * (R.x + w), R.x + w) - w;
        vec2 q = p - vec2(x, R.y * 0.72 * h1(n + 23.0));
        float s = min(length(q - vec2(w * 0.28, h * 0.66)) - h * 0.3, min(length(q - vec2(w * 0.5, h * 0.42)) - h * 0.4, length(q - vec2(w * 0.72, h * 0.6)) - h * 0.34));
        vec2 b = abs(q - vec2(w * 0.5, h * 0.76)) - vec2(w * 0.22, h * 0.2);
        s = min(s, max(b.x, b.y));
        a = max(a, smoothstep(5.0, -5.0, s) * (0.12 + 0.05 * h1(n + 2.0)));
    }
    return ink(u_ink, a);
}

//@ flow
vec4 fx_flow(vec2 p, vec2 R) {
    vec4 o = vec4(0.0);
    for (int i = 0; i < 3; i++) {
        float n = float(i), t = u_time * (0.075 - 0.012 * n);
        vec2 c = R * vec2(0.2 + n * 0.3 + 0.17 * sin(t + n * 2.0), 0.3 + mod(n, 2.0) * 0.35 + 0.18 * sin(t * 1.23 + n));
        float s = clamp(1.0 - length(p - c) / (R.x * 0.36), 0.0, 1.0);
        o = over(ink(n < 1.0 ? u_acc : n < 2.0 ? u_acc2 : party(0.6), s * s * (3.0 - 2.0 * s) * 0.26), o);
    }
    // Dithered: wide soft blobs band on 8 bits.
    return o * (1.0 + (h2(p) - 0.5) * 0.06);
}

//@ dotclock
// 5x7 digits, rows packed in fives: 0..2, 3..5 and 6.
vec3 glyph(float d) {
    if (d < 0.5) return vec3(14899.0, 22321.0, 14.0);
    if (d < 1.5) return vec3(4484.0, 4228.0, 14.0);
    if (d < 2.5) return vec3(14881.0, 6416.0, 31.0);
    if (d < 3.5) return vec3(14881.0, 6193.0, 14.0);
    if (d < 4.5) return vec3(2250.0, 19426.0, 2.0);
    if (d < 5.5) return vec3(32286.0, 1073.0, 14.0);
    if (d < 6.5) return vec3(14864.0, 31281.0, 14.0);
    if (d < 7.5) return vec3(31778.0, 4360.0, 8.0);
    if (d < 8.5) return vec3(14897.0, 14897.0, 14.0);
    return vec3(14897.0, 15393.0, 14.0);
}
float lamp(float d, vec2 c) {
    if (c.x < 0.0 || c.x > 4.0 || c.y < 0.0 || c.y > 6.0) return 0.0;
    vec3 g = glyph(d);
    float rows = c.y < 3.0 ? g.x : c.y < 6.0 ? g.y : g.z;
    float up = c.y < 3.0 ? 2.0 - c.y : c.y < 6.0 ? 5.0 - c.y : 0.0;
    return mod(floor(rows / exp2(up * 5.0 + 4.0 - c.x) + 0.0001), 2.0);
}
vec4 fx_dotclock(vec2 p, vec2 R) {
    // 27 dots wide (four digits, a colon), a quarter down the screen.
    float c = min(26.0, R.x * 0.72 / 27.0);
    vec2 o = vec2(R.x * 0.5 - 13.5 * c, R.y * 0.27 - 3.5 * c), q = (p - o) / c, k = floor(q);
    if (k.x < -3.0 || k.x > 29.0 || k.y < -3.0 || k.y > 9.0) return vec4(0.0);
    float on = lamp(u_clock.x, k) + lamp(u_clock.y, k - vec2(6.0, 0.0)) + lamp(u_clock.z, k - vec2(16.0, 0.0)) + lamp(u_clock.w, k - vec2(22.0, 0.0));
    float colon = step(abs(k.x - 13.0), 0.5) * (step(abs(k.y - 2.0), 0.5) + step(abs(k.y - 4.0), 0.5));
    float d = length(fract(q) - 0.5) * c, far = smoothstep(3.6, 0.0, max(abs(k.x - 13.0) - 12.0, abs(k.y - 3.0) - 3.0));
    float r = on + colon > 0.5 ? c * 0.41 : c * 0.13;
    float a = smoothstep(r + 0.8, r - 0.8, d) * (on + colon > 0.5 ? 0.95 : 0.2 * far);
    return ink(colon > 0.5 ? u_acc : u_ink, a);
}

//@ dotwave
vec4 fx_dotwave(vec2 p, vec2 R) {
    // A sheet of dots seen from above its edge, waving.
    float hz = R.y * 0.5, y = p.y - hz;
    if (y < 4.0) return vec4(0.0);
    float a = 0.0, hot = 0.0;
    // Rows nearer the horizon are closer together; a wave lifts them, so
    // the neighbours are looked at too.
    float z0 = R.y * 0.62 / y;
    for (int i = -3; i <= 3; i++) {
        float row = floor(z0 * 7.0) + float(i), z = (row + 0.5) / 7.0;
        if (z < 0.6) continue;
        float s = R.y * 0.62 / z, col = floor((p.x - R.x * 0.5) / (s * 0.085)) + 0.5;
        float w = sin(col * 0.33 + u_time * 0.8) * cos(row * 0.42 - u_time * 0.55) + 0.5 * sin(col * 0.15 - row * 0.25 + u_time * 0.4);
        vec2 q = vec2(R.x * 0.5 + col * s * 0.085, hz + s - w * s * 0.075);
        float r = clamp(s * 0.0075, 0.7, 4.6) * (1.0 + 0.4 * w), m = smoothstep(r + 0.8, r - 0.8, length(p - q)) * smoothstep(5.5, 1.5, z) * (0.42 + 0.3 * w);
        a = max(a, m);
        hot = max(hot, m * smoothstep(0.7, 1.3, w));
    }
    return ink(mix(u_ink, u_acc, clamp(hot * 1.6, 0.0, 1.0)), a);
}

//@ glyph
float strip(vec2 q, float r, float from, float to, float th) {
    // An arc of a ring, round at its ends.
    float a = atan(q.y, q.x), m = (from + to) * 0.5, h = (to - from) * 0.5;
    a = mod(a - m + 3.14159, 6.28318) - 3.14159;
    vec2 e = abs(a) < h ? q / max(length(q), 0.01) * r : r * vec2(cos(m + sign(a) * h), sin(m + sign(a) * h));
    return length(q - e) - th;
}
vec4 fx_glyph(vec2 p, vec2 R) {
    // Light strips that breathe, or go with the music.
    vec2 q = p - R * 0.5;
    vec4 o = vec4(0.0);
    for (int i = 0; i < 5; i++) {
        float n = float(i), d;
        if (i == 0) d = strip(q, 250.0, -2.75, -1.25, 6.0);
        else if (i == 1) d = strip(q, 250.0, -0.95, 0.55, 6.0);
        else if (i == 2) d = strip(q, 250.0, 0.95, 2.95, 6.0);
        else if (i == 3) d = strip(q, 150.0, -0.5, 1.9, 6.0);
        else d = strip(q, 150.0, 2.5, 4.6, 6.0);
        float heard = band(n * 1.6), slow = pow(0.5 + 0.5 * sin(u_time * 0.9 - n * 1.25), 3.0);
        float l = 0.1 + 0.9 * max(heard, slow * 0.55);
        vec3 c = i == 3 ? u_acc : vec3(1.0);
        o = over(ink(c, smoothstep(1.0, -1.0, d) * (0.16 + 0.8 * l) + exp(-max(d, 0.0) / 26.0) * 0.32 * l * l), o);
    }
    return o;
}

//@ matrix
vec4 fx_matrix(vec2 p, vec2 R) {
    vec2 c = vec2(17.0, 22.0), k = floor(p / c), f = fract(p / c);
    float n = h1(k.x), v = 5.0 + 9.0 * n, len = 11.0 + 16.0 * h1(k.x + 50.0);
    float y = mod(k.y - u_time * v + n * 300.0, R.y / c.y + len + 14.0);
    float tail = 1.0 - (R.y / c.y + len + 14.0 - y) / len;
    if (tail <= 0.0) return vec4(0.0);
    // Signs of 4x5 lamps, changing now and then.
    float seed = h2(k + floor(u_time * (0.6 + n) + n * 9.0) * 3.0);
    vec2 g = floor((f - vec2(0.12, 0.08)) / vec2(0.19, 0.17));
    float in_ = step(0.0, g.x) * step(g.x, 3.0) * step(0.0, g.y) * step(g.y, 4.0);
    float on = in_ * step(0.48, fract(seed * 91.7 + dot(g, vec2(0.618, 0.414)) * 7.7));
    vec2 b = abs(fract((f - vec2(0.12, 0.08)) / vec2(0.19, 0.17)) - 0.5);
    float head = smoothstep(0.93, 1.0, tail);
    return ink(mix(u_acc, vec3(1.0), head * 0.8), on * smoothstep(0.5, 0.36, max(b.x, b.y)) * (tail * tail * 0.5 + head * 0.4));
}

//@ web
vec2 knot(vec2 k) {
    float n = h2(k);
    return (k + 0.5 + 0.38 * vec2(sin(u_time * (0.2 + 0.2 * n) + n * 40.0), cos(u_time * (0.17 + 0.2 * fract(n * 7.0)) + n * 70.0))) * 135.0;
}
float thread(vec2 p, vec2 a, vec2 b) {
    vec2 q = b - a;
    float t = clamp(dot(p - a, q) / dot(q, q), 0.0, 1.0);
    return smoothstep(1.5, 0.3, length(p - a - q * t)) * smoothstep(195.0, 90.0, length(q));
}
vec4 fx_web(vec2 p, vec2 R) {
    vec2 k = floor(p / 135.0);
    float line = 0.0, dot_ = 0.0;
    vec2 m = knot(k);
    for (int y = -1; y <= 1; y++) for (int x = -1; x <= 1; x++) {
        vec2 c = knot(k + vec2(float(x), float(y)));
        line = max(line, thread(p, m, c));
        dot_ = max(dot_, disc(p - c, 2.6));
        // Everything near the pointer is tied to it.
        line = max(line, thread(p, c, u_ptr) * 1.4);
    }
    line = max(line, thread(p, knot(k + vec2(0.0, -1.0)), knot(k + vec2(1.0, 0.0))));
    line = max(line, thread(p, knot(k + vec2(1.0, 0.0)), knot(k + vec2(0.0, 1.0))));
    line = max(line, thread(p, knot(k + vec2(0.0, 1.0)), knot(k + vec2(-1.0, 0.0))));
    line = max(line, thread(p, knot(k + vec2(-1.0, 0.0)), knot(k + vec2(0.0, -1.0))));
    return over(ink(u_acc, dot_ * 0.75), ink(u_ink, line * 0.3));
}

//@ caustics
vec4 fx_caustics(vec2 p, vec2 R) {
    // Sunlight on the bottom of a pool.
    vec2 q = mod(p / 150.0, 6.28318) - 250.0, i = q;
    float c = 1.0, t = u_time * 0.32;
    for (int n = 0; n < 4; n++) {
        float k = t * (1.0 - 3.5 / float(n + 1));
        i = q + vec2(cos(k - i.x) + sin(k + i.y), sin(k - i.y) + cos(k + i.x));
        c += 1.0 / length(vec2(q.x / (sin(i.x + k) / 0.005), q.y / (cos(i.y + k) / 0.005)));
    }
    c = pow(abs(1.17 - pow(c / 4.0, 1.4)), 8.0);
    return ink(mix(vec3(1.0), u_acc, 0.35), min(c, 1.0) * 0.42);
}

//@ chrome
vec4 fx_chrome(vec2 p, vec2 R) {
    // Liquid metal: layers of folded sines, lit where they fold.
    vec2 q = p / 420.0;
    float t = u_time * 0.13;
    for (int i = 1; i < 6; i++) {
        float n = float(i);
        q.x += 0.6 / n * cos(n * 1.7 * q.y + t * 2.0 + n);
        q.y += 0.6 / n * cos(n * 1.4 * q.x + t * 1.4 + n * 2.0);
    }
    float l = 0.5 + 0.5 * sin(q.x * 2.0 + q.y * 3.0), s = pow(abs(cos(q.x * 2.6 - q.y)), 14.0);
    return over(ink(vec3(1.0), s * 0.34), ink(mix(u_acc, u_acc2, l), (0.12 + 0.4 * l * l) * 0.85));
}

//@ fireworks
vec4 fx_fireworks(vec2 p, vec2 R) {
    vec4 o = vec4(0.0);
    for (int i = 0; i < 4; i++) {
        float n = float(i), t = u_time * 0.42 + n * 0.25, k = floor(t), a = fract(t), id = h1(k * 7.0 + n * 31.0);
        vec2 at = vec2(R.x * (0.12 + 0.76 * h1(id * 91.0)), R.y * (0.14 + 0.36 * h1(id * 57.0)));
        vec3 c = mix(party(fract(id * 5.0)), vec3(1.0), 0.2);
        if (a < 0.28) {
            // The rocket goes up.
            float u = a / 0.28, y = mix(R.y, at.y, 1.0 - (1.0 - u) * (1.0 - u));
            vec2 d = p - vec2(at.x + sin(u * 9.0) * 3.0, y);
            o = over(ink(vec3(1.0, 0.9, 0.7), smoothstep(2.2, 0.0, abs(d.x)) * smoothstep(70.0, 0.0, d.y) * step(0.0, d.y) * (1.0 - u * 0.6)), o);
            continue;
        }
        float u = (a - 0.28) / 0.72, grow = 1.0 - pow(1.0 - u, 3.0), big = (130.0 + 120.0 * fract(id * 17.0)) * (1.0 + 0.5 * u_beat);
        vec2 d = p - at - vec2(0.0, 70.0 * u * u);
        // Two shells of sparks: the nearest one's place on its circle.
        for (int s = 0; s < 2; s++) {
            float many = s == 0 ? 26.0 : 15.0, r = big * grow * (s == 0 ? 1.0 : 0.58), w = 6.28318 / many;
            float g = (floor(atan(d.y, d.x) / w) + 0.5) * w, j = h1(floor(g / w) + id * 300.0 + float(s) * 50.0);
            vec2 q = d - vec2(cos(g), sin(g)) * r * (0.82 + 0.18 * j);
            vec2 dir = vec2(cos(g), sin(g));
            // A spark drags a tail towards the middle.
            float along = dot(q, -dir), off = length(q + dir * clamp(along, 0.0, 26.0 * (1.0 - u)));
            float glow = exp(-off * off / 5.0) + 0.35 * exp(-off / 7.0);
            o = over(ink(mix(vec3(1.0), c, 0.35 + 0.65 * u), glow * pow(1.0 - u, 1.3) * (0.7 + 0.3 * sin(u_time * 30.0 + j * 60.0) * u)), o);
        }
    }
    return o;
}

//@ nebula
vec4 fx_nebula(vec2 p, vec2 R) {
    vec2 q = p * 0.0024;
    float t = u_time * 0.035;
    vec2 w = vec2(noise(q * 1.4 + t), noise(q * 1.4 + 9.0 - t));
    w = vec2(noise(q * 2.6 + w * 2.2 - t), noise(q * 2.6 + w * 2.0 + 4.0 + t));
    float f = 0.0, k = 0.5;
    vec2 s = q * 2.0 + w * 2.1;
    for (int i = 0; i < 4; i++) { f += k * noise(s); s = s * 2.03 + 11.0; k *= 0.5; }
    float gas = smoothstep(0.38, 0.86, f + 0.18 * u_beat);
    vec3 c = mix(u_acc, u_acc2, smoothstep(0.3, 0.7, w.x)) * (0.65 + 0.9 * gas);
    c = mix(c, vec3(1.0), pow(gas, 4.0) * 0.5);
    float star = h2(floor(p / 5.0)), tw = 0.5 + 0.5 * sin(u_time * (1.0 + star * 3.0) + star * 700.0);
    float st = step(0.9965, star) * disc(fract(p / 5.0) * 5.0 - 2.5, 0.8) * tw;
    return over(ink(vec3(1.0), st), ink(c, gas * 0.72));
}

//@ globe
vec4 fx_globe(vec2 p, vec2 R) {
    // A ball of dots, turning; the sound pushes its rows out.
    float big = min(R.x, R.y) * 0.29;
    vec2 q = p - R * 0.5;
    if (length(q) > big * 1.6) return vec4(0.0);
    vec4 o = vec4(0.0);
    const float rows = 24.0;
    for (int side = 0; side < 2; side++) {
        float row = floor((q.y / big * 0.5 + 0.5) * rows);
        for (int j = -1; j <= 1; j++) {
            float rw = row + float(j);
            if (rw < 0.0 || rw >= rows) continue;
            float y = (rw + 0.5) / rows * 2.0 - 1.0, ring = sqrt(max(1.0 - y * y, 0.0));
            float m = tone(abs(y)), r = big * ring * (1.0 + 0.4 * m + 0.02 * sin(u_time + rw * 0.6)), many = max(floor(ring * 44.0), 4.0), step_ = 6.28318 / many;
            float x = clamp(q.x / max(r, 1.0), -1.0, 1.0), a = side == 0 ? asin(x) : 3.14159 - asin(x), sp = u_time * 0.22;
            float g = (floor((a - sp) / step_) + 0.5) * step_ + sp;
            vec2 at = vec2(sin(g) * r, y * big);
            float z = cos(g), near = 0.5 + 0.5 * z;
            float d = disc(q - at, 1.1 + 2.5 * near + 2.0 * m * near);
            o = over(ink(mix(u_ink, u_acc, clamp(m * 1.4 + (z < 0.0 ? 0.5 : 0.0), 0.0, 1.0)), d * (z < 0.0 ? 0.16 : 0.35 + 0.6 * near)), o);
        }
    }
    return o;
}

//@ dotbars
vec4 fx_dotbars(vec2 p, vec2 R) {
    // A spectrum on a matrix of dots, mirrored about the middle line.
    float c = 20.0, n = floor(R.x * 0.84 / c), left = (R.x - n * c) * 0.5;
    vec2 q = vec2(p.x - left, p.y - R.y * 0.56), k = floor(q / c);
    if (k.x < 0.0 || k.x >= n || abs(k.y + 0.5) > 11.0) return vec4(0.0);
    float t = abs((k.x + 0.5) / n - 0.5) * 2.0, rest = 0.9 + 0.8 * sin(u_time * 1.3 + k.x * 0.35) * sin(u_time * 0.7 - k.x * 0.12);
    float h = max(tone(t) * 11.0 * (0.8 + 0.4 * h1(k.x)), rest), y = abs(k.y + 0.5);
    float on = step(y, h), top = on * step(h, y + 1.0);
    float d = disc(fract(q / c) * c - c * 0.5, on > 0.5 ? c * 0.36 : c * 0.09);
    return ink(top > 0.5 ? u_acc : u_ink, d * (on > 0.5 ? 0.9 : 0.16 * smoothstep(11.0, 6.0, y)));
}

//@ lightning
vec4 fx_lightning(vec2 p, vec2 R) {
    vec4 o = vec4(0.0);
    for (int i = 0; i < 2; i++) {
        float n = float(i), t = u_time * 0.35 + n * 0.5, k = floor(t), a = fract(t), id = h1(k * 3.0 + n * 17.0);
        float live = max(step(id, 0.6) * smoothstep(0.16, 0.0, a) * (0.6 + 0.4 * step(0.5, fract(a * 40.0))), smoothstep(0.55, 0.85, u_beat));
        if (live < 0.01) continue;
        float x = R.x * (0.15 + 0.7 * h1(id * 77.0)), y = p.y / R.y, seed = id * 90.0;
        x += (noise(vec2(p.y * 0.012, seed)) - 0.5) * 210.0 + (noise(vec2(p.y * 0.05, seed + 5.0)) - 0.5) * 60.0 + (noise(vec2(p.y * 0.2, seed + 9.0)) - 0.5) * 16.0;
        float end = 0.55 + 0.35 * h1(id * 13.0), d = abs(p.x - x) + max(y - end, 0.0) * 400.0;
        // A branch leaves it on the way.
        float from = 0.15 + 0.25 * h1(id * 29.0), b = x + (y - from) * 420.0 * (id > 0.5 ? 1.0 : -1.0) + (noise(vec2(p.y * 0.06, seed + 20.0)) - 0.5) * 50.0;
        float db = abs(p.x - b) + (y < from || y > from + 0.25 ? 400.0 : 0.0);
        float core = smoothstep(2.6, 0.4, d) + 0.6 * smoothstep(1.8, 0.2, db), glow = exp(-d / 34.0) * 0.55 + exp(-db / 20.0) * 0.25;
        o = over(ink(mix(u_acc, vec3(1.0), clamp(core, 0.0, 1.0)), (core + glow + 0.07) * live), o);
    }
    return o;
}

//@ warp
vec4 fx_warp(vec2 p, vec2 R) {
    // Flying through stars; the bass is the throttle.
    vec2 q = p - R * 0.5 - (u_ptr - R * 0.5) * 0.1;
    vec4 o = vec4(0.0);
    for (int i = 0; i < 4; i++) {
        float n = float(i), many = 90.0, w = 6.28318 / many, a = atan(q.y, q.x) + n * 0.017;
        float k = floor(a / w), id = h2(vec2(k, n * 13.0 + 1.0));
        float z = fract(id * 9.0 - u_time * (0.1 + 0.12 * fract(id * 31.0))), near = 1.0 - z;
        float r = 40.0 + 40.0 * fract(id * 17.0) / max(z, 0.03), l = length(q), side = abs(fract(a / w) - 0.5 + (fract(id * 53.0) - 0.5) * 0.5) * w * l;
        float tail = (8.0 + 90.0 * near * near) * (1.0 + 1.6 * u_beat);
        float along = smoothstep(r, r - 2.0, l) * smoothstep(r - tail, r, l);
        o = over(ink(id > 0.8 ? u_acc : vec3(1.0), along * smoothstep(0.8 + 1.7 * near, 0.0, side) * near), o);
    }
    return o;
}
