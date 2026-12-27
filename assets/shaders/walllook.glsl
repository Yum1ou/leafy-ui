//_DEFINES_
#if defined(EXTERNAL)
#extension GL_OES_EGL_image_external : require
#endif
// Looks of the wallpaper: the picture itself drawn another way. One block
// (after its marker line) is compiled in: `vec3 look(vec2 uv)`, `uv` 0..1 on
// the screen.
precision highp float;
#if defined(EXTERNAL)
uniform samplerExternalOES tex;
#else
uniform sampler2D tex;
#endif
#if defined(DEBUG_FLAGS)
uniform float tint;
#endif
varying vec2 v_coords;
uniform float alpha;
uniform vec2 u_size;
uniform vec4 u_crop;
uniform float u_time;
uniform vec2 u_ptr;
uniform vec2 u_slow;
uniform vec3 u_acc;
uniform vec4 u_lo;
uniform vec4 u_hi;
uniform float u_beat;
uniform float u_k;

vec2 R;
vec3 at(vec2 uv) { return texture2D(tex, u_crop.xy + clamp(uv, 0.0, 1.0) * u_crop.zw).rgb; }
// The middle of a cell `c` big (in 1/1080 units) about `p`.
vec3 cell(vec2 p, float c) {
    vec2 d = vec2(c * 0.25);
    return (at((p + d) / R) + at((p - d) / R) + at((p + vec2(d.x, -d.y)) / R) + at((p + vec2(-d.x, d.y)) / R)) * 0.25;
}
float lum(vec3 c) { return dot(c, vec3(0.3, 0.59, 0.11)); }
float hash(vec2 p) { return fract(sin(dot(p, vec2(127.1, 311.7))) * 43758.5453); }
float noise(vec2 p) {
    vec2 i = floor(p), f = fract(p);
    f = f * f * (3.0 - 2.0 * f);
    return mix(mix(hash(i), hash(i + vec2(1.0, 0.0)), f.x), mix(hash(i + vec2(0.0, 1.0)), hash(i + 1.0), f.x), f.y);
}
// The music: eight bands, low to high.
float band(float i) {
    if (i < 4.0) return i < 1.0 ? u_lo.x : i < 2.0 ? u_lo.y : i < 3.0 ? u_lo.z : u_lo.w;
    return i < 5.0 ? u_hi.x : i < 6.0 ? u_hi.y : i < 7.0 ? u_hi.z : u_hi.w;
}
// The same without steps, `t` 0..1 through all of them.
float tone(float t) {
    float x = clamp(t, 0.0, 1.0) * 7.0, i = floor(x);
    return mix(band(i), band(min(i + 1.0, 7.0)), smoothstep(0.0, 1.0, x - i));
}
mat2 turn(float a) { float c = cos(a), s = sin(a); return mat2(c, -s, s, c); }

//@ dots
vec3 look(vec2 uv) {
    vec2 p = uv * R;
    float c = 13.5;
    vec2 mid = (floor(p / c) + 0.5) * c;
    float l = pow(clamp(lum(cell(mid, c)) * 1.12, 0.0, 1.0), 0.8);
    // A slow swell goes through the matrix; under the pointer it lights up.
    float wave = 0.5 + 0.5 * sin(mid.x * 0.006 + mid.y * 0.004 - u_time * 0.7 + noise(mid * 0.004) * 5.0);
    float near = smoothstep(210.0, 0.0, length(mid - u_ptr));
    float r = c * 0.5 * clamp(0.13 + 0.8 * l * (0.86 + 0.2 * wave) + near * 0.2 + 0.34 * tone(length(mid - R * 0.5) / R.x * 1.7), 0.0, 0.94);
    float d = smoothstep(r + 0.7, r - 0.7, length(p - mid));
    vec3 ink = mix(vec3(0.93), u_acc, near * 0.85) * (0.24 + 0.76 * l);
    return vec3(0.035) + ink * d;
}

//@ led
vec3 look(vec2 uv) {
    vec2 p = uv * R;
    float c = 9.0;
    vec2 mid = (floor(p / c) + 0.5) * c;
    vec3 col = cell(mid, c);
    float beat = 0.9 + 0.16 * sin(u_time * 0.9 + mid.x * 0.011 + noise(mid * 0.006) * 6.0) + 0.25 * smoothstep(170.0, 0.0, length(mid - u_ptr)) + 0.7 * smoothstep(0.0, 60.0, mid.y - R.y * (1.0 - 0.75 * tone(mid.x / R.x))) * tone(mid.x / R.x);
    float d = length(p - mid);
    return col * (smoothstep(c * 0.44, c * 0.3, d) * 1.18 + 0.1) * beat;
}

//@ flute
vec3 look(vec2 uv) {
    vec2 p = uv * R;
    float w = 54.0, x = fract(p.x / w) - 0.5;
    // Each rib is a lens: steeper towards its edges.
    float bend = x * abs(x) * 2.0 * w * (2.3 + 2.2 * tone(p.x / R.x)) + (u_slow.x / R.x - 0.5) * 26.0;
    vec2 q = vec2(p.x - bend, p.y);
    vec3 c = vec3(at((q + vec2(2.2, 0.0)) / R).r, at(q / R).g, at((q - vec2(2.2, 0.0)) / R).b);
    float lit = smoothstep(0.5, 0.1, abs(x + 0.24)) * 0.1 - smoothstep(0.3, 0.5, abs(x)) * 0.17;
    return c * (1.0 + lit) + max(lit, 0.0) * 0.14;
}

//@ water
vec3 look(vec2 uv) {
    vec2 p = uv * R;
    float t = u_time * 0.55;
    vec2 g = vec2(0.0);
    for (int i = 0; i < 5; i++) {
        float n = float(i), a = n * 1.31 + 0.4, f = 0.0065 + n * 0.0043;
        vec2 dir = vec2(cos(a), sin(a));
        g += dir * cos(dot(p, dir) * f * 6.28 * 0.3 + t * (1.1 + n * 0.37) + noise(p * 0.004 + n) * 3.0) / (1.0 + n * 0.45);
    }
    // Rings run out from the pointer.
    vec2 d = p - u_ptr;
    float l = length(d);
    g += d / max(l, 1.0) * sin(l * 0.075 - u_time * 3.4) * exp(-l / 130.0) * 1.7;
    // And from the middle with the bass.
    d = p - R * 0.5;
    l = length(d);
    g += d / max(l, 1.0) * sin(l * 0.045 - u_time * 5.0) * exp(-l / 520.0) * 2.4 * u_beat;
    vec3 c = at((p + g * 7.0) / R);
    return c * (1.0 + g.y * 0.035) + pow(max(g.x * 0.36 + g.y * 0.4, 0.0), 5.0) * 0.14;
}

//@ lens
vec3 look(vec2 uv) {
    vec2 p = uv * R, d = p - u_slow;
    float r = 172.0 + 30.0 * u_beat, l = length(d) / r;
    if (l >= 1.0) return at(uv) * (1.0 - 0.22 * exp(-(l - 1.0) * 7.0));
    // Thick glass: magnifies in the middle, bends hard at the rim.
    float edge = pow(l, 7.0), k = 0.74 + 0.12 * l * l - edge * 1.25;
    vec2 q = d * k;
    float s = edge * 9.0;
    vec2 n = d / max(length(d), 1.0);
    vec3 c = vec3(at((u_slow + q + n * s) / R).r, at((u_slow + q) / R).g, at((u_slow + q - n * s) / R).b);
    float rim = smoothstep(0.93, 0.995, l) * (0.35 + 0.65 * abs(dot(n, vec2(0.7, 0.7))));
    return c * 1.05 + rim * 0.32 + smoothstep(0.5, 0.0, length(d / r + vec2(0.36, 0.46))) * 0.05;
}

//@ fog
vec3 look(vec2 uv) {
    vec2 p = uv * R;
    float t = u_time * 0.07;
    vec2 w = vec2(noise(p * 0.0021 + t), noise(p * 0.0021 + 7.3 - t)) - 0.5;
    w += (vec2(noise(p * 0.005 - t * 1.6 + w * 2.0), noise(p * 0.005 + 3.1 + t * 1.3)) - 0.5) * 0.5;
    p += w * (330.0 + 260.0 * u_beat);
    vec3 c = vec3(0.0);
    float a = hash(gl_FragCoord.xy) * 6.28;
    // A golden spiral with a start of its own at every pixel: a wide blur
    // whose noise reads as film grain.
    for (int i = 0; i < 14; i++) {
        float n = float(i) + 0.5;
        c += at((p + vec2(cos(a + n * 2.4), sin(a + n * 2.4)) * sqrt(n / 14.0) * 64.0) / R);
    }
    c /= 14.0;
    return mix(vec3(lum(c)), c, 1.18) + (hash(gl_FragCoord.xy + 3.0) - 0.5) * 0.045;
}

//@ mosaic
vec3 look(vec2 uv) {
    vec2 p = uv * R;
    float c = 22.0;
    vec2 k = floor(p / c), f = fract(p / c) - 0.5;
    float up = tone(hash(k + 5.0));
    vec3 col = cell((k + 0.5) * c, c);
    // Tiles with round corners, each a hair different, lit from above.
    vec2 b = abs(f) - 0.33;
    float d = length(max(b, 0.0)) - 0.13;
    return mix(col * 0.55, col * (0.95 + 0.1 * hash(k) + 0.65 * up * up) + (0.5 - f.y) * 0.035, smoothstep(0.04, -0.03, d));
}

//@ crt
vec3 look(vec2 uv) {
    vec2 q = uv * 2.0 - 1.0;
    q *= 1.0 + dot(q.yx, q.yx) * vec2(0.022, 0.03);
    vec2 e = smoothstep(vec2(1.0), vec2(0.985), abs(q));
    uv = q * 0.5 + 0.5;
    vec2 s = vec2((1.6 + 7.0 * u_beat) / R.x, 0.0);
    vec3 c = vec3(at(uv + s).r, at(uv).g, at(uv - s).b);
    float y = uv.y * R.y, x = uv.x * R.x;
    c *= 0.8 + 0.28 * sin(y * 2.094);
    float m = mod(x, 3.0);
    c *= vec3(m < 1.0 ? 1.12 : 0.9, m >= 1.0 && m < 2.0 ? 1.12 : 0.9, m >= 2.0 ? 1.12 : 0.9);
    return c * e.x * e.y * (1.12 - 0.3 * dot(q, q) * 0.5);
}

//@ print
float screen(vec2 p, float a, float ink) {
    vec2 q = turn(a) * p / 8.5;
    float r = sqrt(clamp(ink, 0.0, 1.0)) * (0.68 + 0.16 * u_beat);
    return smoothstep(r + 0.09, r - 0.09, length(fract(q) - 0.5)) * step(0.02, ink);
}
vec3 look(vec2 uv) {
    vec2 p = uv * R;
    vec3 c = 1.0 - cell(p, 7.0);
    float k = min(c.r, min(c.g, c.b)) * 0.85;
    c -= k;
    vec3 paper = vec3(0.955, 0.94, 0.905);
    paper *= mix(vec3(1.0), vec3(0.1, 0.66, 0.9), screen(p, 0.26, c.r));
    paper *= mix(vec3(1.0), vec3(0.92, 0.2, 0.52), screen(p, 1.31, c.g));
    paper *= mix(vec3(1.0), vec3(1.0, 0.88, 0.16), screen(p, 0.0, c.b));
    return paper * mix(vec3(1.0), vec3(0.13), screen(p, 0.785, k));
}

//@ noir
vec3 look(vec2 uv) {
    vec3 c = at(uv);
    float l = lum(c);
    // Black and white with grain; only what is close to the accent stays.
    vec3 a = u_acc - lum(u_acc), b = c - l;
    float same = dot(a, b) / max(length(a) * length(b), 0.0001);
    float keep = smoothstep(0.86, 0.97, same) * smoothstep(0.05, 0.16, length(b));
    float g = clamp((l - 0.5) * 1.22 + 0.48, 0.0, 1.0) + (hash(gl_FragCoord.xy) - 0.5) * 0.06;
    return mix(vec3(g), mix(c, u_acc * (0.35 + l), 0.45) * (1.0 + 0.7 * u_beat), keep);
}

//@ engrave
vec3 look(vec2 uv) {
    vec2 p = uv * R;
    float l = lum(cell(p, 5.0));
    // Lines that follow the light and grow thick where it is bright.
    float bend = l * 9.0 + sin(p.x * 0.006 + (u_slow.x / R.x - 0.5) * 2.0) * 9.0 + sin(p.x * 0.05 + u_time * 4.0) * 16.0 * tone(p.y / R.y);
    float y = (p.y + bend) / 7.0, w = 0.06 + 0.4 * pow(l, 0.8);
    float d = abs(fract(y) - 0.5);
    return mix(vec3(0.045), mix(u_acc, vec3(0.95), 0.72), smoothstep(w + 0.1, w - 0.06, d) * (0.3 + 0.7 * l));
}

//@ glitch
vec3 look(vec2 uv) {
    float t = floor(u_time * 9.0), hit = step(0.86, hash(vec2(floor(u_time * 1.3), 4.0)));
    hit = max(hit, smoothstep(0.5, 0.75, u_beat));
    float y = uv.y * R.y;
    float band = floor(y / (16.0 + 60.0 * hash(vec2(t, 1.0))));
    float cut = step(0.8, hash(vec2(band, t))) * hit;
    float shift = cut * (hash(vec2(band + 9.0, t)) - 0.5) * 0.09, s = 0.0015 + hit * 0.006 * hash(vec2(t, 2.0));
    vec2 q = uv + vec2(shift, 0.0);
    vec3 c = vec3(at(q + vec2(s, 0.0)).r, at(q).g, at(q - vec2(s, 0.0)).b);
    return c * (0.96 + 0.04 * sin(y * 2.2)) + cut * 0.03;
}

//@ heat
vec3 look(vec2 uv) {
    // A thermal camera.
    float l = clamp(lum(cell(uv * R, 6.0)) * 1.1 + (noise(uv * R * 0.01 + u_time * 0.2) - 0.5) * 0.1 + 0.3 * u_beat * noise(uv * R * 0.006 - u_time * 0.4), 0.0, 1.0);
    vec3 a = vec3(0.03, 0.01, 0.14), b = vec3(0.5, 0.04, 0.5), c = vec3(0.96, 0.32, 0.2), d = vec3(1.0, 0.93, 0.5);
    return l < 0.35 ? mix(a, b, l / 0.35) : l < 0.7 ? mix(b, c, (l - 0.35) / 0.35) : mix(c, d, (l - 0.7) / 0.3);
}

//@ glass
// Expressive shapes as a radius that depends on the angle.
float shape(vec2 q, float r, float m, float turned) {
    float a = atan(q.y, q.x) + turned;
    float e = m < 1.0 ? 1.0 + 0.055 * cos(a * 12.0) : m < 2.0 ? 0.98 + 0.12 * cos(a * 4.0) : m < 3.0 ? 1.0 + 0.09 * cos(a * 8.0) : m < 4.0 ? 0.97 + 0.12 * cos(a * 5.0) : m < 5.0 ? 1.0 : 0.98 + 0.13 * cos(a * 3.0);
    return (length(q) - r * e) * 0.9;
}
vec3 look(vec2 uv) {
    vec2 p = uv * R, g = vec2(330.0), c = floor(p / g);
    float best = 1.0e4, bm = 0.0, bt = 0.0, br = 1.0, shade = 0.0;
    vec2 bq = vec2(0.0);
    for (int y = -1; y <= 1; y++) for (int x = -1; x <= 1; x++) {
        vec2 k = c + vec2(float(x), float(y));
        float n = hash(k + 3.0), m = floor(fract(n * 29.0) * 6.0);
        vec2 home = (k + 0.5 + (vec2(n, fract(n * 19.0)) - 0.5) * 0.3) * g + 14.0 * vec2(sin(u_time * 0.3 + n * 40.0), cos(u_time * 0.24 + n * 70.0));
        vec2 away = home - u_slow;
        float l = max(length(away), 1.0);
        vec2 q = p - home - away / l * max(0.0, 330.0 - l) * 0.2;
        float r = (66.0 + 48.0 * fract(n * 7.0)) * (1.0 + 0.24 * band(floor(n * 8.0))), t = u_time * (n > 0.5 ? 0.1 : -0.1) + n * 6.0, d = shape(q, r, m, t);
        shade = max(shade, exp(-max(shape(q - vec2(0.0, 9.0), r, m, t), 0.0) / 16.0));
        if (d < best) { best = d; bm = m; bt = t; br = r; bq = q; }
    }
    vec3 under = at(uv) * (1.0 - 0.26 * shade);
    if (best > 1.0) return under;
    vec2 e = vec2(1.0, 0.0);
    vec2 n = vec2(shape(bq + e.xy, br, bm, bt) - shape(bq - e.xy, br, bm, bt), shape(bq + e.yx, br, bm, bt) - shape(bq - e.yx, br, bm, bt));
    n /= max(length(n), 0.001);
    // A rounded slab: flat and slightly magnifying inside, steep at the rim.
    float in_ = clamp(-best / 30.0, 0.0, 1.0), bend = (1.0 - in_) * (1.0 - in_);
    vec2 s = p - bq * 0.13 + n * bend * 52.0;
    float split = 1.0 + bend * 7.0;
    vec3 col = vec3(at((s + n * split) / R).r, at(s / R).g, at((s - n * split) / R).b);
    float face = dot(n, vec2(-0.5547, -0.8321));
    float rim = smoothstep(2.6, 0.4, -best) * (0.2 + 0.8 * face * face);
    col = mix(col, u_acc, 0.07) * 1.05 + 0.025 + rim * 0.55 + bend * max(face, 0.0) * 0.12;
    return mix(under, col, smoothstep(0.7, -0.7, best));
}

//@ stained
vec2 seed(vec2 k) { return k + 0.5 + 0.4 * vec2(sin(hash(k) * 40.0 + u_time * 0.12), cos(hash(k + 9.0) * 40.0 + u_time * 0.1)); }
vec3 look(vec2 uv) {
    vec2 p = uv * R / 74.0, c = floor(p), m = vec2(0.0), mk = c;
    float best = 9.0, edge = 9.0;
    for (int y = -1; y <= 1; y++) for (int x = -1; x <= 1; x++) {
        vec2 k = c + vec2(float(x), float(y)), d = seed(k) - p;
        float l = dot(d, d);
        if (l < best) { best = l; m = d; mk = k; }
    }
    // The lead: how far to the border with each neighbour.
    for (int y = -2; y <= 2; y++) for (int x = -2; x <= 2; x++) {
        vec2 k = mk + vec2(float(x), float(y)), d = seed(k) - p;
        if (dot(d - m, d - m) > 0.0001) edge = min(edge, dot(0.5 * (m + d), normalize(d - m)));
    }
    vec3 col = cell((p + m) * 74.0, 26.0);
    float l = lum(col), n = hash(mk + 2.0);
    col = mix(vec3(l), col, 1.55) * (0.85 + 0.35 * n) + 0.03;
    // Light behind the panes, in time with the music.
    col *= 0.95 + 0.22 * noise(uv * R * 0.02 + n * 30.0) + 1.1 * tone(n) * tone(n);
    float lead = smoothstep(0.03, 0.055, edge);
    return mix(vec3(0.035) + 0.09 * smoothstep(0.03, 0.0, edge), col * (0.72 + 0.28 * smoothstep(0.05, 0.2, edge)), lead);
}

//@ blackhole
vec3 look(vec2 uv) {
    vec2 mid = vec2(R.x * 0.5, R.y * 0.42) + (u_slow - R * 0.5) * 0.12, d = uv * R - mid;
    float hole = 92.0 + 22.0 * u_beat, l = length(d);
    // Light goes round the hole: what is close to it comes from the other side.
    float pull = hole * hole * 2.1 / max(l, 1.0);
    vec2 q = turn(-pull / 260.0) * d;
    q -= d / max(l, 1.0) * pull;
    vec3 c = at((mid + q) / R) * smoothstep(hole * 0.98, hole * 1.35, l);
    // The disc: seen edge on in front, and its far side bent over the top.
    float a = atan(d.y, d.x), ring = exp(-pow((l - hole * 1.12) / (hole * 0.07), 2.0));
    float swirl = 0.62 + 0.38 * noise(vec2(a * 3.0 - u_time * 0.8, l * 0.05));
    vec2 f = vec2(d.x, d.y * 5.2 - d.x * 0.5);
    float fl = length(f), disc = smoothstep(hole * 1.05, hole * 1.5, fl) * smoothstep(hole * 3.6, hole * 1.4, fl);
    disc *= 0.5 + 0.5 * noise(vec2(atan(f.y, f.x) * 4.0 - u_time * 1.4, fl * 0.07));
    if (d.y < d.x * 0.1 && l < hole * 1.02) disc = 0.0;
    float side = 1.0 - 0.45 * d.x / max(l, 1.0);
    vec3 hot = mix(u_acc, vec3(1.0, 0.93, 0.85), 0.55);
    return c + hot * side * (ring * swirl * 1.1 + disc * 0.85) * (0.9 + 0.8 * u_beat);
}

//@ bricks
vec3 look(vec2 uv) {
    vec2 p = uv * R;
    float c = 27.0;
    vec2 k = floor(p / c), f = (fract(p / c) - 0.5) * c;
    vec3 col = cell((k + 0.5) * c, c);
    float hop = tone(hash(k + 1.0));
    col *= 1.0 + 0.55 * hop * hop;
    // The brick's own edges, then the stud with its shadow and its light.
    vec2 e = c * 0.5 - abs(f);
    float side = min(e.x, e.y);
    col *= 0.72 + 0.28 * smoothstep(0.0, 1.8, side);
    float r = c * 0.31, l = length(f);
    col *= 1.0 - 0.34 * smoothstep(r + 4.5, r - 1.0, length(f - vec2(1.8, 3.0))) * smoothstep(r - 0.7, r + 0.7, l);
    float in_ = smoothstep(r + 0.7, r - 0.7, l), rim = in_ * smoothstep(r - 3.0, r - 0.8, l);
    float lit = dot(f / max(l, 0.1), vec2(-0.6, -0.8));
    return col * (1.0 + 0.1 * in_) + rim * lit * 0.17;
}

//@ ascii
vec3 look(vec2 uv) {
    vec2 p = uv * R, c = vec2(9.0, 14.0), k = floor(p / c), f = (fract(p / c) - 0.5) * vec2(1.0, 1.55);
    vec3 col = cell((k + 0.5) * c, 9.0);
    float l = clamp(lum(col) * 1.15 + 0.5 * tone(k.x * c.x / R.x) * step(R.y * (1.0 - 0.7 * tone(k.x * c.x / R.x)), k.y * c.y), 0.0, 1.0);
    // Signs that grow with the light:  . : - + = x # @
    float w = 0.075, d = 1.0;
    vec2 a = abs(f);
    float h = max(a.x - 0.28, a.y - w), v = max(a.x - w, a.y - 0.3);
    if (l > 0.06) d = length(f - vec2(0.0, 0.32)) - 0.1;
    if (l > 0.14) d = min(length(f - vec2(0.0, 0.26)), length(f + vec2(0.0, 0.26))) - 0.1;
    if (l > 0.24) d = h;
    if (l > 0.35) d = min(h, v);
    if (l > 0.47) d = max(a.x - 0.3, abs(a.y - 0.15) - w);
    if (l > 0.6) d = min(max(abs(a.x - 0.15) - w, a.y - 0.42), max(a.x - 0.36, abs(a.y - 0.17) - w));
    if (l > 0.78) d = max(max(a.x - 0.38, a.y - 0.5), 0.13 - length(f - vec2(0.08, 0.05)));
    return vec3(0.03) + mix(col, vec3(lum(col)), 0.15) * 1.35 * smoothstep(0.06, -0.06, d) * (0.45 + 0.75 * l);
}

//@ holo
vec3 look(vec2 uv) {
    vec2 p = uv * R;
    vec3 c = at(uv);
    // Foil: the colour follows the tilt (the pointer) and the relief.
    float gx = lum(at((p + vec2(3.0, 0.0)) / R)) - lum(at((p - vec2(3.0, 0.0)) / R)), gy = lum(at((p + vec2(0.0, 3.0)) / R)) - lum(at((p - vec2(0.0, 3.0)) / R));
    vec2 tilt = (u_slow / R - 0.5) * 2.0;
    float t = dot(p, vec2(0.0031, 0.0019)) + gx * 1.7 + gy * 1.3 + tilt.x * 0.9 + tilt.y * 0.6 + 0.35 * noise(p * 0.004) + u_beat * 0.35;
    vec3 rain = 0.5 + 0.5 * cos(6.28318 * (t + vec3(0.0, 0.33, 0.67)));
    float band_ = 0.5 + 0.5 * sin(dot(p, vec2(0.009, -0.006)) + tilt.x * 5.0 + u_time * 0.25), spark = hash(floor(p / 2.0));
    spark = smoothstep(0.985, 1.0, fract(spark + tilt.x * 0.7 + tilt.y * 0.4 + u_time * 0.02));
    vec3 screen = 1.0 - (1.0 - c) * (1.0 - rain * (0.1 + 0.2 * band_ * band_ + 0.3 * u_beat));
    return screen + spark * rain * 0.6;
}

//@ blinds
vec3 look(vec2 uv) {
    // Strips of the picture that dance, each to its own tone.
    vec2 p = uv * R;
    float w = R.x / 40.0, k = floor(p.x / w), x = fract(p.x / w);
    float m = tone(abs(k / 39.0 - 0.5) * 2.0), rest = 0.07 * sin(u_time * 0.8 + k * 0.45);
    float up = (rest + m) * 150.0 * (mod(k, 2.0) < 1.0 ? 1.0 : -1.0);
    vec3 c = at(vec2(p.x, p.y + up) / R);
    float e = smoothstep(0.0, 0.07, x) * smoothstep(1.0, 0.93, x);
    return mix(c * 0.55, c * (0.93 + 0.5 * m + 0.1 * (0.5 - x)), e);
}

//@ paint
vec3 look(vec2 uv) {
    // Brush strokes: of four neighbouring patches the calmest one.
    vec2 p = uv * R;
    p += (vec2(noise(p * 0.05), noise(p * 0.05 + 40.0)) - 0.5) * (9.0 + 16.0 * u_beat);
    vec3 out_ = vec3(0.0);
    float least = 1.0e3;
    for (int s = 0; s < 4; s++) {
        vec2 q = vec2(mod(float(s), 2.0) * 2.0 - 1.0, s < 2 ? -1.0 : 1.0);
        vec3 m = vec3(0.0), v = vec3(0.0);
        for (int j = 0; j < 3; j++) for (int i = 0; i < 3; i++) {
            vec3 c = at((p + q * vec2(float(i), float(j)) * 4.0) / R);
            m += c;
            v += c * c;
        }
        m /= 9.0;
        v = abs(v / 9.0 - m * m);
        float t = v.r + v.g + v.b;
        if (t < least) { least = t; out_ = m; }
    }
    float weave = noise(vec2(p.x * 0.09, p.y * 0.55)) * 0.6 + noise(vec2(p.x * 0.5, p.y * 0.12)) * 0.4;
    return mix(vec3(lum(out_)), out_, 1.2) * (0.93 + 0.14 * weave);
}

//@ kaleido
vec3 look(vec2 uv) {
    vec2 d = uv * R - R * 0.5;
    float l = length(d) * (1.0 - 0.14 * u_beat), n = 0.523599, a = atan(d.y, d.x) + u_time * 0.03;
    a = abs(mod(a, 2.0 * n) - n);
    vec2 q = l * vec2(cos(a), sin(a));
    q = turn(u_time * 0.05) * q + R * 0.5 + (u_slow - R * 0.5) * 0.25;
    vec2 s = q / R;
    // Mirrored at the picture's edges.
    s = 1.0 - abs(1.0 - mod(s, 2.0));
    return at(s) * (1.0 + 0.35 * tone(l / R.x * 1.6)) * (0.94 + 0.06 * smoothstep(0.0, 0.03, min(a, n - a)));
}

//@ vinyl
vec3 look(vec2 uv) {
    vec2 mid = R * 0.5, d = uv * R - mid;
    float r = min(R.x, R.y) * 0.36, l = length(d);
    vec3 back = vec3(0.0);
    for (int i = 0; i < 12; i++) {
        float n = float(i) + 0.5;
        back += at(uv + vec2(cos(n * 2.4), sin(n * 2.4)) * sqrt(n / 12.0) * 34.0 / R);
    }
    back = back / 12.0 * (0.62 + 0.1 * u_beat) * (1.0 - 0.45 * exp(-max(length(d - vec2(0.0, 10.0)) - r, 0.0) / 30.0));
    // The sound stands round the record.
    float a = atan(d.x, -d.y), k = floor(abs(a) / 3.14159 * 36.0), up = tone(k / 36.0) * 95.0;
    float bar = step(abs(fract(abs(a) / 3.14159 * 36.0) - 0.5), 0.27) * smoothstep(r + 14.0, r + 15.0, l) * smoothstep(r + 19.0 + up, r + 18.0 + up, l);
    back = mix(back, u_acc, bar * 0.9);
    if (l > r + 1.0) return back;
    vec2 q = turn(-u_time * 0.5) * d;
    float label = r * 0.4;
    // Grooves, with two sheens that stand still while the record turns.
    float groove = 0.5 + 0.5 * sin(l * 2.1), sheen = pow(abs(cos(a - 0.7)), 26.0);
    vec3 c = vec3(0.045) + 0.02 * groove + sheen * (0.12 + 0.1 * groove) * smoothstep(label, label + 30.0, l);
    c = mix(c, at(0.5 + q / label * 0.5 * vec2(R.y / R.x, 1.0) * 0.9), smoothstep(label + 0.7, label - 0.7, l));
    c = mix(c, vec3(0.02), smoothstep(8.0, 6.6, l));
    return mix(back, c, smoothstep(r + 0.7, r - 0.7, l));
}
