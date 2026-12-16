#version 100
// Texture shader used to draw the blurred scene clipped to a rounded panel.
// Smithay prepends `#version` and the uniforms `tex`/`alpha`; we add u_size
// (panel size in px) and u_radius (corner radius).
//_DEFINES_

precision mediump float;

varying vec2 v_coords;
uniform sampler2D tex;
uniform float alpha;
uniform vec2 u_size;
uniform float u_radius;

void main() {
    vec2 p = v_coords * u_size;
    vec2 half_size = u_size * 0.5;
    float r = min(u_radius, min(half_size.x, half_size.y));
    vec2 q = abs(p - half_size) - (half_size - vec2(r));
    float d = length(max(q, vec2(0.0))) + min(max(q.x, q.y), 0.0) - r;
    float cov = clamp(0.5 - d, 0.0, 1.0);
    if (cov <= 0.002) {
        discard;
    }
    vec4 c = texture2D(tex, v_coords);
#ifdef NO_ALPHA
    c.a = 1.0;
#endif
    gl_FragColor = c * (cov * alpha);
}
