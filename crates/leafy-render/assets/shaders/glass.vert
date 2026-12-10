#version 300 es
// LeafyUI glass vertex stage.
// Geometry is expressed in surface pixels; `u_offset` places the surface on
// screen so the fragment stage can sample the full-screen backdrop exactly.
layout(location = 0) in vec2 a_pos;
layout(location = 1) in vec2 a_local;

uniform vec2 u_surface;
uniform vec2 u_offset;
uniform vec2 u_screen;

out vec2 v_local;
out vec2 v_uv;

void main() {
    vec2 ndc = vec2(
        a_pos.x / u_surface.x * 2.0 - 1.0,
        1.0 - a_pos.y / u_surface.y * 2.0
    );
    gl_Position = vec4(ndc, 0.0, 1.0);
    v_local = a_local;
    v_uv = (a_pos + u_offset) / u_screen;
}
