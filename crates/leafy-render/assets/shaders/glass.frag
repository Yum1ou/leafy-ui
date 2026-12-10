#version 300 es
precision highp float;

// Refractive glass. There is deliberately NO rim highlight and NO border
// stroke: the edge is defined only by geometry and refraction.
//
// Uniform block layout is produced by leafy_core::glass::Glass::uniforms():
//   u_glass  = (refraction, dispersion, thickness, tint_strength)
//   u_glass2 = (opacity, saturation, brightness, contrast)
//   u_shape  = (width, height, radius_unused, squircle_exponent)
//   u_tint   = (r, g, b, noise)
//   u_extra  = (edge_softness, blur_radius, time_seconds, density_scale)

in vec2 v_local;
in vec2 v_uv;

uniform sampler2D u_backdrop;
uniform vec4 u_glass;
uniform vec4 u_glass2;
uniform vec4 u_shape;
uniform vec4 u_tint;
uniform vec4 u_extra;
uniform vec2 u_screen;

out vec4 fragColor;

// Superellipse ratio: 1.0 exactly on the boundary, >1 outside.
float superellipse(vec2 p, vec2 b, float n) {
    vec2 q = abs(p) / max(b, vec2(1.0));
    return pow(pow(q.x, n) + pow(q.y, n), 1.0 / n);
}

float hash(vec2 p) {
    return fract(sin(dot(p, vec2(12.9898, 78.233))) * 43758.5453);
}

vec2 sample_offset(vec2 refr, float channel_scale) {
    // Coloured fringing is strongest where the slab is thickest.
    vec2 o = refr * channel_scale;
    return clamp(v_uv + o, vec2(0.0), vec2(1.0));
}

void main() {
    vec2 half_size = max(u_shape.xy * 0.5, vec2(0.5));
    float n = max(u_shape.w, 2.0);
    vec2 p = v_local - half_size;

    float f = superellipse(p, half_size, n);

    // Finite-difference gradient of the superellipse field gives the surface
    // normal used for refraction.
    float e = 1.0;
    float fx = superellipse(p + vec2(e, 0.0), half_size, n)
             - superellipse(p - vec2(e, 0.0), half_size, n);
    float fy = superellipse(p + vec2(0.0, e), half_size, n)
             - superellipse(p - vec2(0.0, e), half_size, n);
    vec2 grad = vec2(fx, fy) / (2.0 * e);
    float glen = max(length(grad), 1e-4);
    vec2 normal = grad / glen;

    // Approximate signed distance in pixels (positive outside).
    float sdf = (f - 1.0) / glen;
    float soft = max(u_extra.x, 0.35);
    float coverage = 1.0 - smoothstep(-soft, soft, sdf);
    if (coverage <= 0.001) {
        discard;
    }

    // Bend grows towards the rim; the centre stays undistorted so text above
    // glass is never warped.
    float rim = 1.0 - smoothstep(-u_glass.z, 0.0, sdf);
    vec2 refr = normal * (u_glass.z * u_glass.x) / max(u_screen, vec2(1.0));
    refr *= rim;

    float dispersion = u_glass.y * 0.35;
    vec3 bg;
    bg.r = texture(u_backdrop, sample_offset(refr, 1.0 + dispersion)).r;
    bg.g = texture(u_backdrop, sample_offset(refr, 1.0)).g;
    bg.b = texture(u_backdrop, sample_offset(refr, 1.0 - dispersion)).b;

    // Saturation -> contrast -> brightness, in that order, so a vibrancy
    // slider does not clip highlights before the contrast curve.
    float luma = dot(bg, vec3(0.2126, 0.7152, 0.0722));
    bg = mix(vec3(luma), bg, u_glass2.y);
    bg = (bg - 0.5) * u_glass2.w + 0.5;
    bg *= u_glass2.z;
    bg = mix(bg, u_tint.rgb, clamp(u_glass.w, 0.0, 1.0));

    // Dither hides 8-bit banding in large, softly tinted panels.
    float grain = (hash(gl_FragCoord.xy + vec2(u_extra.z * 13.0, u_extra.z * 7.0)) - 0.5);
    bg += grain * u_tint.w;

    float alpha = clamp(u_glass2.x, 0.0, 1.0) * coverage;
    fragColor = vec4(clamp(bg, 0.0, 1.0) * alpha, alpha);
}
