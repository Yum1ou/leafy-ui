#version 300 es
precision highp float;

// Alpha-only glyph atlas. Subpixel positioning comes from vertex coordinates,
// coverage from the 8-bit atlas, so text is crisp at any scale without
// signed-distance fields or per-size atlas copies.

in vec2 v_uv;
in vec4 v_color;

uniform sampler2D u_atlas;

out vec4 fragColor;

void main() {
    float a = texture(u_atlas, v_uv).r;
    float alpha = a * v_color.a;
    fragColor = vec4(v_color.rgb * alpha, alpha);
}
