//! GPU renderer for the shell `Scene`.
//!
//! The shell records bars, panels, glass, shadows, icons and text into a
//! `Scene` (see `leafy-render`). Until now that scene was rasterised on the
//! CPU into a full-screen buffer and uploaded every time anything changed,
//! which is what made animations stutter. This module replays the very same
//! scene with one GLSL ES 1.00 program: every shape is an analytic signed
//! distance field evaluated per pixel, so the picture matches the CPU painter
//! (per-corner radii, squircle exponent, rings, Gaussian shadows with a cut
//! under the caster) and the cost no longer depends on how many pixels the
//! panels cover.
//!
//! Glass samples the already blurred backdrop texture (the compositor's
//! down-sampled scene) with a few jittered taps, so the blur-size and quality
//! sliders, refraction, colour refraction, glass border, grain, brightness,
//! contrast and vibrancy all run on the GPU as well.
//!
//! State discipline: everything this module touches is restored (program,
//! buffers, attributes, blend, active texture) so Smithay's own draw calls
//! keep working in the same frame.

use std::collections::HashMap;

use leafy_render::atlas::Atlas;
use leafy_render::scene::{Cmd, Corners, Scene};
use smithay::backend::renderer::gles::ffi::{self, types::*, Gles2};

const VERT: &str = r#"#version 100
precision highp float;
attribute vec2 a_pos;
attribute vec2 a_uv;
attribute vec4 a_col;
uniform vec2 u_screen;
uniform float u_flip;
// Smithay's projection for the frame (output size and transform) and the
// logical → physical scale: the scene lands exactly where Smithay's own
// draws would, on a rotated output too. u_use_proj = 0: the old mapping.
uniform mat3 u_proj;
uniform vec2 u_scale;
uniform float u_use_proj;
varying vec2 v_pos;
varying vec2 v_uv;
varying vec4 v_col;
void main() {
    v_pos = a_pos;
    v_uv = a_uv;
    v_col = a_col;
    if (u_use_proj > 0.5) {
        vec3 p = u_proj * vec3(a_pos * u_scale, 1.0);
        gl_Position = vec4(p.xy, 0.0, 1.0);
    } else {
        float nx = a_pos.x / u_screen.x * 2.0 - 1.0;
        float ny = (1.0 - a_pos.y / u_screen.y * 2.0) * u_flip;
        gl_Position = vec4(nx, ny, 0.0, 1.0);
    }
}
"#;

const FRAG: &str = r#"#version 100
precision highp float;
varying vec2 v_pos;
varying vec2 v_uv;
varying vec4 v_col;

uniform float u_mode;      // 0 solid, 1 shadow, 2 glass, 3 image, 4 text
uniform vec2 u_screen;
uniform float u_flip;
uniform vec4 u_rect;       // x y w h
uniform vec4 u_corners;    // tl tr br bl
uniform float u_n;         // squircle exponent
uniform vec4 u_color;      // straight rgba
uniform vec4 u_hole;       // x y w h (w <= 0: none)
uniform vec4 u_hole_c;
uniform vec4 u_clip;       // x y x2 y2 (x2 <= x: none)
uniform vec4 u_cut;        // shadow cut rect
uniform vec4 u_cut_c;
uniform float u_blur;      // shadow blur / glass blur px
uniform vec4 u_g0;         // glass: refraction, dispersion, slab, tint_strength
uniform vec4 u_g1;         // glass: saturation, contrast, brightness, noise
uniform vec4 u_g2;         // glass: taps, border, has_backdrop, opacity
uniform vec4 u_goo;        // glass: shape it melts into (w <= 0: none)
uniform vec4 u_goo_c;
uniform float u_goo_k;     // smooth-min radius, px
uniform float u_rim_a;     // glass: how much of the rim shows (its fade)
uniform sampler2D u_tex;
uniform sampler2D u_bd;

// A smooth corner as round to the eye as a circle of `r`: the curve
// (|x|^n + |y|^n = R^n) starts further out (R > r) and cuts the corner just
// as deep. A corner with no room for that gets a smaller n; a pill, a circle.
// The same as `leafy_render::software::smooth_corner`.
float corner(vec2 l, vec2 hs, float r, float n) {
    float room = max(min(hs.x, hs.y), 0.001);
    r = clamp(r, 0.0, room);
    vec2 e = abs(l) - hs;
    if (n > 2.001 && r > 0.0) {
        float most = -min(r * 2.7, room);
        if (e.x <= most || e.y <= most) return max(e.x, e.y);
        n = clamp(-1.0 / log2(1.0 - max(0.29289322 * r / room, 0.001)), 2.0, min(n, 6.0));
        r = min(r * 0.29289322 / (1.0 - exp2(-1.0 / n)), room);
    }
    vec2 q = e + r;
    vec2 o = max(q, 0.0);
    float outer = (o.x <= 0.0 || o.y <= 0.0 || n <= 2.001) ? length(o) : pow(pow(o.x, n) + pow(o.y, n), 1.0 / n);
    return outer + min(max(q.x, q.y), 0.0) - r;
}

float sdf_n(vec2 p, vec4 rect, vec4 c, float n) {
    vec2 hs = rect.zw * 0.5;
    vec2 l = p - (rect.xy + hs);
    float r = (l.x < 0.0) ? ((l.y < 0.0) ? c.x : c.w) : ((l.y < 0.0) ? c.y : c.z);
    return corner(l, hs, r, n);
}

// Glass outline: the panel, melted into its goo shape (smooth minimum).
float glass_sdf(vec2 p, float n) {
    float d = sdf_n(p, u_rect, u_corners, n);
    if (u_goo_k > 0.0 && u_goo.z > 0.0) {
        float b = sdf_n(p, u_goo, u_goo_c, 2.0);
        float h = clamp(0.5 + 0.5 * (b - d) / u_goo_k, 0.0, 1.0);
        d = mix(b, d, h) - u_goo_k * h * (1.0 - h);
    }
    return d;
}

float erf_approx(float x) {
    float s = x < 0.0 ? -1.0 : 1.0;
    float a = abs(x);
    float t = 1.0 / (1.0 + 0.3275911 * a);
    float y = 1.0 - (((((1.061405429 * t - 1.453152027) * t) + 1.421413741) * t - 0.284496736) * t + 0.254829592) * t * exp(-a * a);
    return s * y;
}

float hash12(vec2 p) {
    vec3 p3 = fract(vec3(p.xyx) * 0.1031);
    p3 += dot(p3, p3.yzx + 33.33);
    return fract((p3.x + p3.y) * p3.z);
}

// Backdrop lookup in screen pixels. The texture is the compositor's blurred
// scene; `u_flip` tells where logical y = 0 lives in texture space.
vec3 backdrop(vec2 p) {
    vec2 uv = vec2(p.x / u_screen.x, 0.5 + u_flip * (0.5 - p.y / u_screen.y));
    return texture2D(u_bd, clamp(uv, vec2(0.001), vec2(0.999))).rgb;
}

vec3 blurred(vec2 p, float radius, float taps, float rot) {
    vec3 acc = backdrop(p);
    float total = 1.0;
    for (int i = 0; i < 16; i++) {
        float fi = float(i);
        if (fi >= taps) break;
        float rr = sqrt((fi + 0.5) / taps) * radius;
        float a = fi * 2.39996323 + rot;
        acc += backdrop(p + vec2(cos(a), sin(a)) * rr);
        total += 1.0;
    }
    return acc / total;
}

void main() {
    if (u_clip.z > u_clip.x && (v_pos.x < u_clip.x || v_pos.y < u_clip.y || v_pos.x > u_clip.z || v_pos.y > u_clip.w)) discard;
    float n = u_n;
    if (u_mode < 0.5) {
        float d = sdf_n(v_pos, u_rect, u_corners, n);
        float cov = clamp(0.5 - d, 0.0, 1.0);
        if (u_hole.z > 0.0) {
            float dh = sdf_n(v_pos, u_hole, u_hole_c, n);
            cov *= 1.0 - clamp(0.5 - dh, 0.0, 1.0);
        }
        float a = u_color.a * cov;
        if (a <= 0.001) discard;
        gl_FragColor = vec4(u_color.rgb * a, a);
    } else if (u_mode < 1.5) {
        float blur = clamp(u_blur, 1.0, 96.0);
        float sigma = blur / 3.0;
        float k = 1.0 / (sigma * 1.41421356);
        float keep = 1.0;
        if (u_cut.z > 0.0) {
            float dc = sdf_n(v_pos, u_cut, u_cut_c, n);
            if (dc < -1.0) discard;
            keep = clamp(dc + 0.5, 0.0, 1.0);
        }
        float d = sdf_n(v_pos, u_rect, u_corners, 2.0);
        if (d > blur) discard;
        float cov = 0.5 * (1.0 - erf_approx(d * k));
        float a = u_color.a * cov * keep;
        if (a <= 0.002) discard;
        gl_FragColor = vec4(u_color.rgb * a, a);
    } else if (u_mode < 2.5) {
        float d = glass_sdf(v_pos, n);
        float cov = clamp(0.5 - d, 0.0, 1.0);
        if (cov <= 0.0) discard;
        vec3 tint = u_color.rgb;
        vec3 bg = tint;
        if (u_g2.z > 0.5) {
            vec2 sp = v_pos;
            float disp = 0.0;
            float refr_k = u_g0.x;
            if (refr_k > 0.001) {
                float slab = u_g0.z;
                float rim = clamp(-d / slab, 0.0, 1.0);
                if (rim > 0.01) {
                    vec2 e = vec2(1.0, 0.0);
                    float gx = glass_sdf(v_pos + e.xy, n) - glass_sdf(v_pos - e.xy, n);
                    float gy = glass_sdf(v_pos + e.yx, n) - glass_sdf(v_pos - e.yx, n);
                    vec2 g = vec2(gx, gy);
                    g /= max(length(g), 0.0001);
                    float kk = (1.0 - rim) * (1.0 - rim);
                    sp += g * (refr_k * slab * kk * 0.9);
                    disp = u_g0.y * 6.0 * kk;
                }
            }
            float rot = hash12(floor(v_pos)) * 6.2831853;
            float radius = u_blur;
            if (disp > 0.05) {
                float rr = blurred(sp + vec2(disp, 0.0), radius, u_g2.x, rot).r;
                float gg = blurred(sp, radius, u_g2.x, rot).g;
                float bb = blurred(sp - vec2(disp, 0.0), radius, u_g2.x, rot).b;
                bg = vec3(rr, gg, bb);
            } else {
                bg = blurred(sp, radius, u_g2.x, rot);
            }
            // saturation, contrast, brightness (same order as the CPU painter)
            float luma = dot(bg, vec3(0.2126, 0.7152, 0.0722));
            bg = vec3(luma) + (bg - vec3(luma)) * u_g1.x;
            bg = (bg - 0.5) * u_g1.y + 0.5;
            if (u_g1.z < 1.0) { bg *= u_g1.z; } else { bg += (1.0 - bg) * (u_g1.z - 1.0); }
            bg = clamp(bg, 0.0, 1.0);
            bg = bg + (tint - bg) * u_g0.w;
        }
        float grain = hash12(floor(v_pos)) - 0.5;
        bg = clamp(bg + grain * u_g1.w, 0.0, 1.0);
        float alpha = clamp(u_g2.w, 0.0, 1.0) * cov;
        vec3 outc = bg * alpha;
        float border = u_g2.y;
        if (border > 0.0 && -d < border + 0.5) {
            // Liquid Glass rim (opt-in, 0 = off): a thin specular line
            // where the edge faces the light (top left) or its reflection
            // (bottom right), dimmer on the sides, a soft glow inward.
            vec2 e = vec2(1.0, 0.0);
            vec2 gn = vec2(glass_sdf(v_pos + e.xy, n) - glass_sdf(v_pos - e.xy, n),
                           glass_sdf(v_pos + e.yx, n) - glass_sdf(v_pos - e.yx, n));
            gn /= max(length(gn), 0.0001);
            float spec = abs(dot(gn, vec2(-0.5547, -0.8321)));
            spec = 0.18 + 0.82 * spec * spec;
            float edge = clamp(1.0 + d / border, 0.0, 1.0);
            float line = clamp(1.0 + d / max(border * 0.35, 0.75), 0.0, 1.0);
            // Fades with the glass (a panel sliding out of the bar).
            float ra = min((line * 0.7 + edge * edge * 0.25) * spec, 0.85) * cov * u_rim_a;
            outc = vec3(ra) + outc * (1.0 - ra);
            alpha = ra + alpha * (1.0 - ra);
        }
        gl_FragColor = vec4(outc, alpha);
    } else if (u_mode < 3.5) {
        float d = sdf_n(v_pos, u_rect, u_corners, n);
        float cov = clamp(0.5 - d, 0.0, 1.0);
        if (cov <= 0.0) discard;
        vec2 uv = (v_pos - u_rect.xy) / max(u_rect.zw, vec2(1.0));
        vec4 t = texture2D(u_tex, uv);
        float a = t.a * cov * v_col.a;
        gl_FragColor = vec4(t.rgb * a, a);
    } else {
        float cov = texture2D(u_tex, v_uv).r;
        float a = v_col.a * cov;
        gl_FragColor = vec4(v_col.rgb * a, a);
    }
}
"#;

#[derive(Clone, Copy)]
struct Locs {
    screen: GLint,
    flip: GLint,
    proj: GLint,
    scale: GLint,
    use_proj: GLint,
    mode: GLint,
    rect: GLint,
    corners: GLint,
    n: GLint,
    color: GLint,
    hole: GLint,
    hole_c: GLint,
    clip: GLint,
    cut: GLint,
    cut_c: GLint,
    blur: GLint,
    g0: GLint,
    g1: GLint,
    g2: GLint,
    goo: GLint,
    goo_c: GLint,
    goo_k: GLint,
    rim_a: GLint,
    tex: GLint,
    bd: GLint,
}

struct ImageTex {
    tex: GLuint,
    used: u64,
    _keep: std::sync::Arc<leafy_render::png::Image>,
}

pub struct GpuShell {
    program: GLuint,
    vbo: GLuint,
    atlas_tex: GLuint,
    atlas_size: (u32, u32),
    locs: Locs,
    /// Textures by image allocation (`Arc` address). The entry keeps its own
    /// `Arc`, so an address cannot be recycled while the texture is cached.
    images: HashMap<usize, ImageTex>,
    frame_no: u64,
    verts: Vec<f32>,
    /// +1 when logical y = 0 is the top row of NDC (set by the self test).
    /// With `proj` it only says how the backdrop texture is laid out.
    pub flip: f32,
    /// The frame's projection and the frame size in its transformed
    /// (logical-orientation) physical pixels; set per draw.
    pub proj: Option<([f32; 9], (f32, f32))>,
}

pub(crate) fn compile(gl: &Gles2, kind: GLenum, src: &str) -> Result<GLuint, String> {
    unsafe {
        let shader = gl.CreateShader(kind);
        let ptr = src.as_ptr() as *const GLchar;
        let len = src.len() as GLint;
        gl.ShaderSource(shader, 1, &ptr, &len);
        gl.CompileShader(shader);
        let mut ok = 0;
        gl.GetShaderiv(shader, ffi::COMPILE_STATUS, &mut ok);
        if ok == 0 {
            let mut log = vec![0u8; 2048];
            let mut n = 0;
            gl.GetShaderInfoLog(shader, 2048, &mut n, log.as_mut_ptr() as *mut GLchar);
            gl.DeleteShader(shader);
            return Err(String::from_utf8_lossy(&log[..n.max(0) as usize]).into_owned());
        }
        Ok(shader)
    }
}

fn loc(gl: &Gles2, program: GLuint, name: &str) -> GLint {
    let c = std::ffi::CString::new(name).unwrap();
    unsafe { gl.GetUniformLocation(program, c.as_ptr()) }
}

impl GpuShell {
    pub fn new(gl: &Gles2) -> Result<Self, String> {
        unsafe {
            let vs = compile(gl, ffi::VERTEX_SHADER, VERT).map_err(|e| format!("vertex: {e}"))?;
            let fs = compile(gl, ffi::FRAGMENT_SHADER, FRAG).map_err(|e| format!("fragment: {e}"))?;
            let program = gl.CreateProgram();
            gl.AttachShader(program, vs);
            gl.AttachShader(program, fs);
            for (i, name) in ["a_pos", "a_uv", "a_col"].iter().enumerate() {
                let c = std::ffi::CString::new(*name).unwrap();
                gl.BindAttribLocation(program, i as GLuint, c.as_ptr());
            }
            gl.LinkProgram(program);
            gl.DeleteShader(vs);
            gl.DeleteShader(fs);
            let mut ok = 0;
            gl.GetProgramiv(program, ffi::LINK_STATUS, &mut ok);
            if ok == 0 {
                let mut log = vec![0u8; 2048];
                let mut n = 0;
                gl.GetProgramInfoLog(program, 2048, &mut n, log.as_mut_ptr() as *mut GLchar);
                gl.DeleteProgram(program);
                return Err(format!("link: {}", String::from_utf8_lossy(&log[..n.max(0) as usize])));
            }
            let locs = Locs {
                screen: loc(gl, program, "u_screen"),
                flip: loc(gl, program, "u_flip"),
                proj: loc(gl, program, "u_proj"),
                scale: loc(gl, program, "u_scale"),
                use_proj: loc(gl, program, "u_use_proj"),
                mode: loc(gl, program, "u_mode"),
                rect: loc(gl, program, "u_rect"),
                corners: loc(gl, program, "u_corners"),
                n: loc(gl, program, "u_n"),
                color: loc(gl, program, "u_color"),
                hole: loc(gl, program, "u_hole"),
                hole_c: loc(gl, program, "u_hole_c"),
                clip: loc(gl, program, "u_clip"),
                cut: loc(gl, program, "u_cut"),
                cut_c: loc(gl, program, "u_cut_c"),
                blur: loc(gl, program, "u_blur"),
                g0: loc(gl, program, "u_g0"),
                g1: loc(gl, program, "u_g1"),
                g2: loc(gl, program, "u_g2"),
                goo: loc(gl, program, "u_goo"),
                goo_c: loc(gl, program, "u_goo_c"),
                goo_k: loc(gl, program, "u_goo_k"),
                rim_a: loc(gl, program, "u_rim_a"),
                tex: loc(gl, program, "u_tex"),
                bd: loc(gl, program, "u_bd"),
            };
            let mut vbo = 0;
            gl.GenBuffers(1, &mut vbo);
            let mut atlas_tex = 0;
            gl.GenTextures(1, &mut atlas_tex);
            Ok(Self {
                program,
                vbo,
                atlas_tex,
                atlas_size: (0, 0),
                locs,
                images: HashMap::new(),
                frame_no: 0,
                verts: Vec::new(),
                flip: -1.0,
                proj: None,
            })
        }
    }

    unsafe fn setup_tex(gl: &Gles2, tex: GLuint, filter: GLenum) {
        gl.BindTexture(ffi::TEXTURE_2D, tex);
        gl.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_MIN_FILTER, filter as GLint);
        gl.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_MAG_FILTER, filter as GLint);
        gl.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_WRAP_S, ffi::CLAMP_TO_EDGE as GLint);
        gl.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_WRAP_T, ffi::CLAMP_TO_EDGE as GLint);
    }

    fn upload_atlas(&mut self, gl: &Gles2, atlas: &mut Atlas) {
        let (w, h) = (atlas.width(), atlas.height());
        let Some((full, (dx, dy, dw, dh))) = atlas.take_upload() else {
            if self.atlas_size != (w, h) {
                self.upload_full(gl, atlas);
            }
            return;
        };
        if full || self.atlas_size != (w, h) {
            self.upload_full(gl, atlas);
            return;
        }
        unsafe {
            gl.PixelStorei(ffi::UNPACK_ALIGNMENT, 1);
            gl.BindTexture(ffi::TEXTURE_2D, self.atlas_tex);
            let mut rows = Vec::with_capacity((dw * dh) as usize);
            for y in dy..(dy + dh).min(h) {
                let start = (y * w + dx) as usize;
                rows.extend_from_slice(&atlas.pixels()[start..start + dw as usize]);
            }
            gl.TexSubImage2D(
                ffi::TEXTURE_2D,
                0,
                dx as GLint,
                dy as GLint,
                dw as GLsizei,
                dh as GLsizei,
                ffi::LUMINANCE,
                ffi::UNSIGNED_BYTE,
                rows.as_ptr() as *const _,
            );
        }
    }

    fn upload_full(&mut self, gl: &Gles2, atlas: &Atlas) {
        unsafe {
            gl.PixelStorei(ffi::UNPACK_ALIGNMENT, 1);
            Self::setup_tex(gl, self.atlas_tex, ffi::LINEAR);
            gl.TexImage2D(
                ffi::TEXTURE_2D,
                0,
                ffi::LUMINANCE as GLint,
                atlas.width() as GLsizei,
                atlas.height() as GLsizei,
                0,
                ffi::LUMINANCE,
                ffi::UNSIGNED_BYTE,
                atlas.pixels().as_ptr() as *const _,
            );
        }
        self.atlas_size = (atlas.width(), atlas.height());
    }

    fn image_texture(&mut self, gl: &Gles2, img: &std::sync::Arc<leafy_render::png::Image>) -> GLuint {
        let key = std::sync::Arc::as_ptr(img) as usize;
        if let Some(entry) = self.images.get_mut(&key) {
            entry.used = self.frame_no;
            return entry.tex;
        }
        // Bounded: drop everything not used this frame once the cache is big.
        if self.images.len() > 160 {
            let frame = self.frame_no;
            self.images.retain(|_, e| {
                if e.used == frame {
                    true
                } else {
                    unsafe { gl.DeleteTextures(1, &e.tex) };
                    false
                }
            });
        }
        let mut tex = 0;
        unsafe {
            gl.GenTextures(1, &mut tex);
            Self::setup_tex(gl, tex, ffi::LINEAR);
            gl.PixelStorei(ffi::UNPACK_ALIGNMENT, 1);
            gl.TexImage2D(
                ffi::TEXTURE_2D,
                0,
                ffi::RGBA as GLint,
                img.width as GLsizei,
                img.height as GLsizei,
                0,
                ffi::RGBA,
                ffi::UNSIGNED_BYTE,
                img.rgba.as_ptr() as *const _,
            );
        }
        self.images.insert(
            key,
            ImageTex {
                tex,
                used: self.frame_no,
                _keep: img.clone(),
            },
        );
        tex
    }

    fn push_quad(v: &mut Vec<f32>, x0: f32, y0: f32, x1: f32, y1: f32, uv: [f32; 4], col: [f32; 4]) {
        let pts = [
            (x0, y0, uv[0], uv[1]),
            (x1, y0, uv[2], uv[1]),
            (x0, y1, uv[0], uv[3]),
            (x1, y0, uv[2], uv[1]),
            (x1, y1, uv[2], uv[3]),
            (x0, y1, uv[0], uv[3]),
        ];
        for (x, y, u, w) in pts {
            v.extend_from_slice(&[x, y, u, w, col[0], col[1], col[2], col[3]]);
        }
    }

    /// Draw `scene` into the currently bound framebuffer (size `fb`).
    /// `backdrop` is the GL texture of the blurred scene, if glass should
    /// sample it.
    pub fn draw(
        &mut self,
        gl: &Gles2,
        scene: &Scene,
        atlas: &mut Atlas,
        fb: (i32, i32),
        backdrop: Option<GLuint>,
    ) {
        self.frame_no += 1;
        self.upload_atlas(gl, atlas);

        // 1. Geometry for every command, in z order, as plain triangles.
        let mut verts = std::mem::take(&mut self.verts);
        verts.clear();
        // (first vertex, count) per command; text commands cover many quads.
        let mut ranges: Vec<(u32, u32)> = Vec::with_capacity(scene.cmds.len());
        let white = [1.0; 4];
        for cmd in &scene.cmds {
            let first = (verts.len() / 8) as u32;
            match cmd {
                Cmd::Glass(g) => {
                    let p = 1.0 + g.glass.border.max(0.0);
                    let r = g.bounds();
                    Self::push_quad(&mut verts, r.x - p, r.y - p, r.right() + p, r.bottom() + p, [0.0; 4], white);
                }
                Cmd::Solid(s) => {
                    let r = s.rect;
                    Self::push_quad(&mut verts, r.x - 1.0, r.y - 1.0, r.right() + 1.0, r.bottom() + 1.0, [0.0; 4], white);
                }
                Cmd::Shadow(s) => {
                    let b = s.blur.clamp(1.0, 96.0) + 1.0;
                    let r = s.rect;
                    Self::push_quad(&mut verts, r.x - b, r.y - b, r.right() + b, r.bottom() + b, [0.0; 4], white);
                }
                Cmd::Image(i) => {
                    let r = i.rect;
                    // Group fades ride on the vertex colour's alpha.
                    let tint = [1.0, 1.0, 1.0, i.alpha.clamp(0.0, 1.0)];
                    Self::push_quad(&mut verts, r.x - 1.0, r.y - 1.0, r.right() + 1.0, r.bottom() + 1.0, [0.0; 4], tint);
                }
                Cmd::Text(t) => {
                    let start = t.first as usize;
                    let end = (start + t.vertices as usize).min(scene.vertices.len());
                    let mut i = start;
                    while i + 3 < end {
                        let a = &scene.vertices[i];
                        let d = &scene.vertices[i + 3];
                        if d.pos[0] > a.pos[0] && d.pos[1] > a.pos[1] {
                            Self::push_quad(
                                &mut verts,
                                a.pos[0],
                                a.pos[1],
                                d.pos[0],
                                d.pos[1],
                                [a.uv[0], a.uv[1], d.uv[0], d.uv[1]],
                                a.color,
                            );
                        }
                        i += 4;
                    }
                }
            }
            ranges.push((first, (verts.len() / 8) as u32 - first));
        }

        unsafe {
            // Remember what we change.
            let mut prev_program = 0;
            gl.GetIntegerv(ffi::CURRENT_PROGRAM, &mut prev_program);
            let mut prev_active = 0;
            gl.GetIntegerv(ffi::ACTIVE_TEXTURE, &mut prev_active);

            gl.Viewport(0, 0, fb.0, fb.1);
            gl.Disable(ffi::SCISSOR_TEST);
            gl.Disable(ffi::DEPTH_TEST);
            gl.Disable(ffi::CULL_FACE);
            gl.Enable(ffi::BLEND);
            gl.BlendFunc(ffi::ONE, ffi::ONE_MINUS_SRC_ALPHA);
            gl.UseProgram(self.program);
            gl.BindBuffer(ffi::ARRAY_BUFFER, self.vbo);
            gl.BufferData(
                ffi::ARRAY_BUFFER,
                (verts.len() * 4) as isize,
                verts.as_ptr() as *const _,
                ffi::STREAM_DRAW,
            );
            let stride = 32;
            // Smithay draws with instanced attributes and leaves their
            // divisors set; reset them or every vertex reads element 0.
            for i in 0..3 {
                gl.VertexAttribDivisor(i, 0);
            }
            gl.EnableVertexAttribArray(0);
            gl.VertexAttribPointer(0, 2, ffi::FLOAT, ffi::FALSE, stride, std::ptr::null());
            gl.EnableVertexAttribArray(1);
            gl.VertexAttribPointer(1, 2, ffi::FLOAT, ffi::FALSE, stride, 8 as *const _);
            gl.EnableVertexAttribArray(2);
            gl.VertexAttribPointer(2, 4, ffi::FLOAT, ffi::FALSE, stride, 16 as *const _);

            let l = self.locs;
            gl.Uniform2f(l.screen, scene.size.0, scene.size.1);
            gl.Uniform1f(l.flip, self.flip);
            match self.proj {
                Some((m, phys)) => {
                    gl.UniformMatrix3fv(l.proj, 1, ffi::FALSE, m.as_ptr());
                    gl.Uniform2f(l.scale, phys.0 / scene.size.0.max(1.0), phys.1 / scene.size.1.max(1.0));
                    gl.Uniform1f(l.use_proj, 1.0);
                }
                None => gl.Uniform1f(l.use_proj, 0.0),
            }
            gl.Uniform1i(l.tex, 0);
            gl.Uniform1i(l.bd, 1);
            let n = if scene.squircle >= 2.0 { scene.squircle } else { 2.0 };
            gl.Uniform1f(l.n, n);
            gl.Uniform4f(l.hole, 0.0, 0.0, 0.0, 0.0);
            gl.Uniform4f(l.cut, 0.0, 0.0, 0.0, 0.0);
            if let Some(bd) = backdrop {
                gl.ActiveTexture(ffi::TEXTURE1);
                // The blur chain's last texture is only ever a render target:
                // nothing set its filter, and GL's default (mipmapped, with no
                // mipmaps) leaves it incomplete, so every glass sampled black
                // and panels came out as an opaque dark tint.
                Self::setup_tex(gl, bd, ffi::LINEAR);
            }
            gl.ActiveTexture(ffi::TEXTURE0);

            let corners = |c: &Corners, rect: &leafy_core::layout::Rect| {
                let half = (rect.w * 0.5).min(rect.h * 0.5).max(0.0);
                [c.tl.min(half), c.tr.min(half), c.br.min(half), c.bl.min(half)]
            };

            let mut last_mode = -1.0f32;
            let mut last_clip = None;
            gl.Uniform4f(l.clip, 0.0, 0.0, 0.0, 0.0);
            for (cmd, (first, count)) in scene.cmds.iter().zip(ranges.iter()) {
                if *count == 0 {
                    continue;
                }
                let mode;
                match cmd {
                    Cmd::Solid(s) => {
                        mode = 0.0;
                        let c = corners(&s.corners, &s.rect);
                        gl.Uniform4f(l.rect, s.rect.x, s.rect.y, s.rect.w, s.rect.h);
                        gl.Uniform4f(l.corners, c[0], c[1], c[2], c[3]);
                        gl.Uniform4f(
                            l.color,
                            s.color.r as f32 / 255.0,
                            s.color.g as f32 / 255.0,
                            s.color.b as f32 / 255.0,
                            s.color.a as f32 / 255.0,
                        );
                        match s.hole {
                            Some((h, hc)) => {
                                let c = corners(&hc, &h);
                                gl.Uniform4f(l.hole, h.x, h.y, h.w, h.h);
                                gl.Uniform4f(l.hole_c, c[0], c[1], c[2], c[3]);
                            }
                            None => gl.Uniform4f(l.hole, 0.0, 0.0, 0.0, 0.0),
                        }
                    }
                    Cmd::Shadow(s) => {
                        mode = 1.0;
                        let c = corners(&s.corners, &s.rect);
                        gl.Uniform4f(l.rect, s.rect.x, s.rect.y, s.rect.w, s.rect.h);
                        gl.Uniform4f(l.corners, c[0], c[1], c[2], c[3]);
                        gl.Uniform4f(
                            l.color,
                            s.color.r as f32 / 255.0,
                            s.color.g as f32 / 255.0,
                            s.color.b as f32 / 255.0,
                            s.color.a as f32 / 255.0,
                        );
                        gl.Uniform1f(l.blur, s.blur);
                        match s.cut {
                            Some((r, cc)) => {
                                let c = corners(&cc, &r);
                                gl.Uniform4f(l.cut, r.x, r.y, r.w, r.h);
                                gl.Uniform4f(l.cut_c, c[0], c[1], c[2], c[3]);
                            }
                            None => gl.Uniform4f(l.cut, 0.0, 0.0, 0.0, 0.0),
                        }
                    }
                    Cmd::Glass(g) => {
                        mode = 2.0;
                        let glass = g.glass.sanitized();
                        let c = corners(&g.corners, &g.rect);
                        gl.Uniform4f(l.rect, g.rect.x, g.rect.y, g.rect.w, g.rect.h);
                        gl.Uniform4f(l.corners, c[0], c[1], c[2], c[3]);
                        match g.goo.filter(|o| o.k > 0.0 && !o.rect.is_empty()) {
                            Some(o) => {
                                let oc = corners(&o.corners, &o.rect);
                                gl.Uniform4f(l.goo, o.rect.x, o.rect.y, o.rect.w, o.rect.h);
                                gl.Uniform4f(l.goo_c, oc[0], oc[1], oc[2], oc[3]);
                                gl.Uniform1f(l.goo_k, o.k);
                            }
                            None => gl.Uniform1f(l.goo_k, 0.0),
                        }
                        gl.Uniform4f(
                            l.color,
                            glass.tint[0] as f32 / 255.0,
                            glass.tint[1] as f32 / 255.0,
                            glass.tint[2] as f32 / 255.0,
                            1.0,
                        );
                        gl.Uniform1f(l.blur, glass.tap_radius());
                        // With a backdrop the blur fully covers what is under
                        // the panel and `opacity` is the tint on it; without
                        // one the tint is drawn translucent (see `Glass`).
                        let has_backdrop = backdrop.is_some() && glass.blur_radius > 0.0;
                        let (tint_mix, alpha) = if has_backdrop {
                            (glass.tint_strength * glass.opacity, glass.fade)
                        } else {
                            (glass.tint_strength, glass.opacity * glass.fade)
                        };
                        gl.Uniform4f(
                            l.g0,
                            glass.refraction,
                            glass.dispersion,
                            glass.thickness.max(10.0),
                            tint_mix,
                        );
                        gl.Uniform4f(l.g1, glass.saturation, glass.contrast, glass.brightness, glass.noise);
                        // Blur quality 1..5 → 4..16 jittered taps.
                        let taps = glass.taps();
                        gl.Uniform4f(
                            l.g2,
                            taps,
                            glass.border,
                            if has_backdrop { 1.0 } else { 0.0 },
                            alpha,
                        );
                        gl.Uniform1f(l.n, glass.squircle.max(2.0));
                        gl.Uniform1f(l.rim_a, glass.fade.clamp(0.0, 1.0));
                    }
                    Cmd::Image(i) => {
                        mode = 3.0;
                        let Some(img) = scene.images.get(i.image as usize) else {
                            continue;
                        };
                        let tex = self.image_texture(gl, img);
                        gl.BindTexture(ffi::TEXTURE_2D, tex);
                        let c = corners(&i.corners, &i.rect);
                        gl.Uniform4f(l.rect, i.rect.x, i.rect.y, i.rect.w, i.rect.h);
                        gl.Uniform4f(l.corners, c[0], c[1], c[2], c[3]);
                    }
                    Cmd::Text(_) => {
                        mode = 4.0;
                        gl.BindTexture(ffi::TEXTURE_2D, self.atlas_tex);
                    }
                }
                if mode != last_mode {
                    gl.Uniform1f(l.mode, mode);
                    last_mode = mode;
                }
                if cmd.clip() != last_clip {
                    last_clip = cmd.clip();
                    // Clipped to nothing is not the same as not clipped.
                    let c = last_clip.map_or([0.0; 4], |c| [c.x, c.y, c.right().max(c.x + 0.01), c.bottom()]);
                    gl.Uniform4f(l.clip, c[0], c[1], c[2], c[3]);
                }
                gl.DrawArrays(ffi::TRIANGLES, *first as GLint, *count as GLsizei);
                // The glass path overwrote the global exponent.
                if mode == 2.0 {
                    gl.Uniform1f(l.n, n);
                }
            }

            gl.DisableVertexAttribArray(0);
            gl.DisableVertexAttribArray(1);
            gl.DisableVertexAttribArray(2);
            gl.BindBuffer(ffi::ARRAY_BUFFER, 0);
            gl.BindTexture(ffi::TEXTURE_2D, 0);
            gl.ActiveTexture(ffi::TEXTURE1);
            gl.BindTexture(ffi::TEXTURE_2D, 0);
            gl.ActiveTexture(prev_active as GLenum);
            gl.UseProgram(prev_program as GLuint);
        }
        if std::env::var_os("LEAFY_GPU_DEBUG").is_some() {
            let e = unsafe { gl.GetError() };
            eprintln!("gpu draw: {} cmds, {} verts, gl error 0x{:x}", scene.cmds.len(), verts.len() / 8, e);
        }
        self.verts = verts;
    }

    #[allow(dead_code)]
    pub fn destroy(&mut self, gl: &Gles2) {
        unsafe {
            gl.DeleteProgram(self.program);
            gl.DeleteBuffers(1, &self.vbo);
            gl.DeleteTextures(1, &self.atlas_tex);
            for (_, e) in self.images.drain() {
                gl.DeleteTextures(1, &e.tex);
            }
        }
    }
}
