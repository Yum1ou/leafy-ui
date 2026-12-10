#version 300 es
precision highp float;

// Second half of the blur chain: a 9-tap tent upsample. Tent weights produce a
// smoother result than bilinear upsampling and still cost one pass per level.

in vec2 v_uv;
uniform sampler2D u_src;
uniform vec2 u_texel;
uniform float u_spread;

out vec4 fragColor;

void main() {
    vec2 o = u_texel * (0.5 + u_spread);
    vec4 sum = texture(u_src, v_uv) * 4.0;
    sum += texture(u_src, v_uv + vec2(-o.x, 0.0)) * 2.0;
    sum += texture(u_src, v_uv + vec2(o.x, 0.0)) * 2.0;
    sum += texture(u_src, v_uv + vec2(0.0, -o.y)) * 2.0;
    sum += texture(u_src, v_uv + vec2(0.0, o.y)) * 2.0;
    sum += texture(u_src, v_uv + vec2(-o.x, -o.y));
    sum += texture(u_src, v_uv + vec2(o.x, -o.y));
    sum += texture(u_src, v_uv + vec2(-o.x, o.y));
    sum += texture(u_src, v_uv + vec2(o.x, o.y));
    fragColor = sum / 16.0;
}
