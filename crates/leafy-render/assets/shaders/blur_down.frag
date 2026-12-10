#version 300 es
precision highp float;

// First half of the blur chain: a 4-tap box downsample. Running the chain at
// half, quarter and eighth resolution is what makes a 24 px blur cost about
// the same as a 6 px one.

in vec2 v_uv;
uniform sampler2D u_src;
uniform vec2 u_texel;   // 1 / destination size
uniform float u_spread; // extra offset in destination texels

out vec4 fragColor;

void main() {
    vec2 o = u_texel * (0.5 + u_spread);
    vec4 sum = texture(u_src, v_uv + vec2(-o.x, -o.y));
    sum += texture(u_src, v_uv + vec2(o.x, -o.y));
    sum += texture(u_src, v_uv + vec2(-o.x, o.y));
    sum += texture(u_src, v_uv + vec2(o.x, o.y));
    fragColor = sum * 0.25;
}
