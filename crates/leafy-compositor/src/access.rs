//! Accessibility over the finished picture: a colour filter and the
//! magnifier (`[access]`). Both are one more pass: the frame is copied into a
//! texture and drawn back through a shader. Off, nothing here runs.
//!
//! And the pointer moved with keys.

use leafy_core::config::AccessConfig;
use smithay::backend::renderer::gles::ffi::{self, Gles2};
use smithay::backend::renderer::gles::GlesFrame;
use smithay::backend::renderer::Frame as _;
use std::time::{Duration, Instant};

const VERT: &str = "attribute vec2 a;varying vec2 v;void main(){v=a*.5+.5;gl_Position=vec4(a,0.,1.);}";
// The simulated-to-corrected matrices are the usual daltonisation: what the
// eye cannot tell apart is moved into the channels it can.
const FRAG: &str = "precision highp float;varying vec2 v;uniform sampler2D t;uniform vec2 c;uniform float z;uniform float f;
void main(){
 vec3 p=texture2D(t,c+(v-c)/z).rgb;
 float y=dot(p,vec3(.2126,.7152,.0722));
 if(f<.5){}
 else if(f<1.5)p=1.-p;
 else if(f<2.5)p=vec3(y);
 else if(f<3.5)p=(p-.5)*1.6+.5;
 else{
  vec3 s;
  if(f<4.5)s=vec3(.567*p.r+.433*p.g,.558*p.r+.442*p.g,.242*p.g+.758*p.b);
  else if(f<5.5)s=vec3(.625*p.r+.375*p.g,.7*p.r+.3*p.g,.3*p.g+.7*p.b);
  else s=vec3(.95*p.r+.05*p.g,.433*p.g+.567*p.b,.475*p.g+.525*p.b);
  vec3 e=p-s;
  if(f<5.5)p+=vec3(0.,.7*e.r+e.g,.7*e.r+e.b);
  else p+=vec3(e.r+.7*e.b,e.g+.7*e.b,0.);
 }
 gl_FragColor=vec4(clamp(p,0.,1.),1.);
}";

/// The GL objects, one set per renderer.
#[derive(Default)]
pub(crate) struct Lens {
    program: u32,
    texture: u32,
    size: (i32, i32),
    broken: bool,
}

pub(crate) fn wanted(cfg: &AccessConfig) -> bool {
    cfg.zoom > 1.001 || filter(cfg) > 0
}

fn filter(cfg: &AccessConfig) -> usize {
    leafy_core::config::FILTERS.iter().position(|f| f.0 == cfg.filter).unwrap_or(0)
}

impl Lens {
    /// Draw the frame again through the filter. `size` is the buffer's,
    /// `pointer` in the frame's own pixels (after any rotation).
    pub fn draw(&mut self, frame: &mut GlesFrame<'_, '_>, cfg: &AccessConfig, size: (i32, i32), pointer: (f32, f32)) {
        if self.broken || !wanted(cfg) {
            return;
        }
        // Where the pointer is in the buffer, 0..1.
        let m = *frame.projection();
        let phys = frame.transformation().transform_size(smithay::utils::Size::<i32, smithay::utils::Physical>::from(size));
        let (x, y) = (pointer.0.clamp(0.0, phys.w as f32), pointer.1.clamp(0.0, phys.h as f32));
        let at = |row: usize| (m[row] * x + m[3 + row] * y + m[6 + row]) * 0.5 + 0.5;
        let centre = (at(0).clamp(0.0, 1.0), at(1).clamp(0.0, 1.0));
        let (zoom, filter) = (cfg.zoom.max(1.0), filter(cfg) as f32);
        let done = frame.with_context(|gl| unsafe { self.pass(gl, size, centre, zoom, filter) });
        if let Ok(Err(err)) = done {
            eprintln!("leafyui: colour filter: {err}");
            self.broken = true;
        }
    }

    unsafe fn pass(&mut self, gl: &Gles2, size: (i32, i32), centre: (f32, f32), zoom: f32, filter: f32) -> Result<(), String> {
        if self.program == 0 {
            let vs = crate::gpu_shell::compile(gl, ffi::VERTEX_SHADER, VERT)?;
            let fs = crate::gpu_shell::compile(gl, ffi::FRAGMENT_SHADER, FRAG)?;
            let program = gl.CreateProgram();
            gl.AttachShader(program, vs);
            gl.AttachShader(program, fs);
            gl.BindAttribLocation(program, 0, c"a".as_ptr());
            gl.LinkProgram(program);
            gl.DeleteShader(vs);
            gl.DeleteShader(fs);
            let mut ok = 0;
            gl.GetProgramiv(program, ffi::LINK_STATUS, &mut ok);
            if ok == 0 {
                gl.DeleteProgram(program);
                return Err("the shader does not link".into());
            }
            self.program = program;
            gl.GenTextures(1, &mut self.texture);
        }
        gl.ActiveTexture(ffi::TEXTURE0);
        gl.BindTexture(ffi::TEXTURE_2D, self.texture);
        if self.size != size {
            self.size = size;
            // RGB: a screen's buffer may have no alpha to copy.
            gl.CopyTexImage2D(ffi::TEXTURE_2D, 0, ffi::RGB, 0, 0, size.0, size.1, 0);
            for (k, v) in [
                (ffi::TEXTURE_MIN_FILTER, ffi::LINEAR),
                (ffi::TEXTURE_MAG_FILTER, ffi::LINEAR),
                (ffi::TEXTURE_WRAP_S, ffi::CLAMP_TO_EDGE),
                (ffi::TEXTURE_WRAP_T, ffi::CLAMP_TO_EDGE),
            ] {
                gl.TexParameteri(ffi::TEXTURE_2D, k, v as i32);
            }
        } else {
            gl.CopyTexSubImage2D(ffi::TEXTURE_2D, 0, 0, 0, 0, 0, size.0, size.1);
        }
        gl.UseProgram(self.program);
        let loc = |n: &std::ffi::CStr| gl.GetUniformLocation(self.program, n.as_ptr());
        gl.Uniform1i(loc(c"t"), 0);
        gl.Uniform2f(loc(c"c"), centre.0, centre.1);
        gl.Uniform1f(loc(c"z"), zoom);
        gl.Uniform1f(loc(c"f"), filter);
        gl.Disable(ffi::BLEND);
        gl.Disable(ffi::SCISSOR_TEST);
        gl.Viewport(0, 0, size.0, size.1);
        gl.BindBuffer(ffi::ARRAY_BUFFER, 0);
        let quad: [f32; 8] = [-1.0, -1.0, 1.0, -1.0, -1.0, 1.0, 1.0, 1.0];
        gl.EnableVertexAttribArray(0);
        gl.VertexAttribDivisor(0, 0);
        gl.VertexAttribPointer(0, 2, ffi::FLOAT, ffi::FALSE, 0, quad.as_ptr() as *const _);
        gl.DrawArrays(ffi::TRIANGLE_STRIP, 0, 4);
        gl.DisableVertexAttribArray(0);
        gl.UseProgram(0);
        gl.BindTexture(ffi::TEXTURE_2D, 0);
        gl.Enable(ffi::BLEND);
        gl.BlendFunc(ffi::ONE, ffi::ONE_MINUS_SRC_ALPHA);
        Ok(())
    }
}

/// What a key does while the pointer listens to the keyboard.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum MouseKey {
    Move(i8, i8),
    /// evdev button.
    Button(u32),
    Leave,
}

/// Arrows, the digits and the keypad, as in Glitter: 8/2/4/6 and the corners
/// move, 5, Enter and Space click, 0 and minus are the right button.
pub(crate) fn mouse_key(evdev: u32) -> Option<MouseKey> {
    use MouseKey::*;
    Some(match evdev {
        1 => Leave,
        103 | 9 | 72 => Move(0, -1),
        108 | 3 | 80 => Move(0, 1),
        105 | 5 | 75 => Move(-1, 0),
        106 | 7 | 77 => Move(1, 0),
        8 | 71 => Move(-1, -1),
        10 | 73 => Move(1, -1),
        2 | 79 => Move(-1, 1),
        4 | 81 => Move(1, 1),
        6 | 76 | 28 | 96 | 57 => Button(0x110),
        11 | 82 | 12 | 74 => Button(0x111),
        _ => return None,
    })
}

/// Keys held down now, and how long they have been pushing the pointer.
#[derive(Debug, Default)]
pub(crate) struct MouseKeys {
    pub down: Vec<u32>,
    since: Option<Instant>,
    last: Option<Instant>,
}

const STEP: Duration = Duration::from_millis(8);

impl MouseKeys {
    pub fn deadline(&self) -> Option<Instant> {
        self.last.map(|l| l + STEP)
    }

    /// How far the pointer goes now, logical px: slow for a tap, faster and
    /// faster while held.
    pub fn step(&mut self, now: Instant) -> Option<(f64, f64)> {
        let (mut x, mut y) = (0i32, 0i32);
        for k in &self.down {
            if let Some(MouseKey::Move(dx, dy)) = mouse_key(*k) {
                (x, y) = (x + dx as i32, y + dy as i32);
            }
        }
        if (x, y) == (0, 0) {
            (self.since, self.last) = (None, None);
            return None;
        }
        let since = *self.since.get_or_insert(now);
        let Some(last) = self.last else {
            // A tap moves a little by itself.
            self.last = Some(now);
            return Some((x.signum() as f64 * 4.0, y.signum() as f64 * 4.0));
        };
        if now < last + STEP {
            return None;
        }
        self.last = Some(now);
        let dt = (now - last).as_secs_f64().min(0.05);
        let held = (now - since).as_secs_f64();
        let speed = 90.0 + 1300.0 * ((held - 0.15) / 1.2).clamp(0.0, 1.0).powi(2);
        let k = speed * dt / if x != 0 && y != 0 { std::f64::consts::SQRT_2 } else { 1.0 };
        Some((x.signum() as f64 * k, y.signum() as f64 * k))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn held_keys_push_the_pointer_faster_and_faster() {
        let (mut m, t0) = (MouseKeys::default(), Instant::now());
        assert_eq!(m.step(t0), None);
        m.down = vec![106];
        assert_eq!(m.step(t0), Some((4.0, 0.0)));
        assert_eq!(m.step(t0 + Duration::from_millis(2)), None);
        let slow = m.step(t0 + Duration::from_millis(10)).unwrap().0;
        let mut fast = 0.0;
        for i in 2..160 {
            fast = m.step(t0 + Duration::from_millis(10 * i)).unwrap().0;
        }
        assert!(slow > 0.0 && fast > slow * 5.0, "{slow} {fast}");
        m.down.push(105);
        assert_eq!(m.step(t0 + Duration::from_secs(3)), None, "left and right together stand still");
        assert!(m.deadline().is_none());
    }
}
