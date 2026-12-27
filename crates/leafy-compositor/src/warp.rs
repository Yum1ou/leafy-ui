//! Windows drawn deformed: a little jelly while dragged or sliding, the
//! open/close animation's scale, and minimizing into the dock (macOS's
//! genie, or Android's shrink). A deformed window is drawn into a picture
//! first — its frame (painted by the shell alone, `decor::paint_one`) and
//! its surfaces — and the picture is put on screen by `warp.frag`. Only
//! windows that are moving get a picture; the rest are drawn as usual.

use leafy_core::spring::lerp;
use std::collections::HashMap;
use std::time::Instant;

use leafy_core::config::MinimizeEffect;
use leafy_core::layout::Rect;
use leafy_core::state::WindowId;
use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::element::memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement};
use smithay::backend::renderer::element::surface::{render_elements_from_surface_tree, WaylandSurfaceRenderElement};
use smithay::backend::renderer::element::utils::RescaleRenderElement;
use smithay::backend::renderer::element::Kind;
use smithay::backend::renderer::gles::{GlesFrame, GlesRenderer, GlesTexProgram, GlesTexture, Uniform, UniformName, UniformType};
use smithay::backend::renderer::utils::draw_render_elements;
use smithay::backend::renderer::{Bind, Color32F, Frame, Offscreen, Renderer};
use smithay::utils::{Buffer, Physical, Rectangle, Size, Transform};

type Error = Box<dyn std::error::Error>;

/// How a picture goes back on screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Shape {
    /// Onto four corners (top-left, top-right, bottom-right, bottom-left),
    /// desktop px.
    Quad([(f32, f32); 4]),
    /// Into `target` (the dock icon), `t` from 0 (window) to 1 (icon).
    Genie { target: Rect, t: f32 },
}

/// A window drawn deformed this frame.
#[derive(Clone, Debug)]
pub(crate) struct Plan {
    pub id: WindowId,
    /// What the picture holds: the window's frame, desktop px.
    pub frame: Rect,
    pub shape: Shape,
    pub alpha: f32,
    /// How far the shape moved since the last frame (desktop px), for the
    /// motion-blur trail.
    pub trail: (f32, f32),
}

/// Between two workspaces on the move, desktop px.
const SLIDE_GAP: f32 = 40.0;

/// Jelly: each corner lags behind where the window is and springs back.
#[derive(Clone, Debug, Default)]
struct Jelly {
    off: [(f32, f32); 4],
    vel: [(f32, f32); 4],
    last: Option<(f32, f32)>,
}

impl Jelly {
    fn moving(&self) -> bool {
        self.off.iter().chain(self.vel.iter()).any(|&(x, y)| x.abs() > 0.25 || y.abs() > 0.25)
    }

    /// The window moved by `d` (desktop px): the corners lag behind, the
    /// more the further they are from where it is held (`anchor`, inside a
    /// window of `size`); a sliding window (not held) trails its back.
    fn push(&mut self, d: (f32, f32), size: (f32, f32), anchor: (f32, f32), held: bool, k: f32) {
        let local = corners(Rect::new(0.0, 0.0, size.0, size.1));
        let far = local.iter().map(|c| (c.0 - anchor.0).hypot(c.1 - anchor.1)).fold(1.0, f32::max);
        let len = d.0.hypot(d.1).max(1e-3);
        for (i, c) in local.iter().enumerate() {
            let (nx, ny) = ((c.0 - anchor.0) / far, (c.1 - anchor.1) / far);
            let w = if held { nx.hypot(ny) } else { (0.5 - 0.5 * (nx * d.0 + ny * d.1) / len).clamp(0.0, 1.0) };
            self.off[i].0 -= d.0 * w * k * 0.9;
            self.off[i].1 -= d.1 * w * k * 0.9;
        }
    }

    /// Springs back, in small steps: stiff and lightly damped, so it wobbles
    /// once or twice. Offsets stay within `limit`.
    fn step(&mut self, dt: f32, limit: f32) {
        let k = 320.0f32;
        let c = 2.0 * 0.30 * k.sqrt();
        let mut left = dt;
        while left > 0.0 {
            let h = left.min(0.008);
            left -= h;
            for i in 0..4 {
                let a = (-k * self.off[i].0 - c * self.vel[i].0, -k * self.off[i].1 - c * self.vel[i].1);
                self.vel[i].0 += a.0 * h;
                self.vel[i].1 += a.1 * h;
                self.off[i].0 = (self.off[i].0 + self.vel[i].0 * h).clamp(-limit, limit);
                self.off[i].1 = (self.off[i].1 + self.vel[i].1 * h).clamp(-limit, limit);
            }
        }
    }
}

/// A window that got another place at once: it is shown where it was and
/// springs over. Kept as the four edges' distance from the real frame, so
/// it can be dragged meanwhile.
#[derive(Clone, Copy, Debug, Default)]
struct Morph {
    off: [f32; 4],
    vel: [f32; 4],
    /// The real frame last time.
    last: Rect,
}

impl Morph {
    fn moving(&self) -> bool {
        self.off != [0.0; 4]
    }

    /// The frame is `now`. `jumps`: a new place is a jump to be softened
    /// (not a hand moving it); a new size always is.
    fn step(&mut self, now: Rect, jumps: bool, far: f32, dt: f32) {
        let l = self.last;
        self.last = now;
        let size = (now.w - l.w).abs() > far || (now.h - l.h).abs() > far;
        let place = jumps && ((now.x - l.x).abs() > far || (now.y - l.y).abs() > far);
        if size || place {
            let edges = |r: Rect| [r.x, r.y, r.right(), r.bottom()];
            let (a, b) = (edges(l), edges(now));
            for i in 0..4 {
                self.off[i] += a[i] - b[i];
            }
            return;
        }
        if self.moving() {
            leafy_shell::decor::settle(&mut self.off, &mut self.vel, [0.0; 4], 420.0, 0.82, dt);
        }
    }

    /// `picture` (the frame and the room around it) as the frame is shown.
    fn shown(&self, frame: Rect, picture: Rect) -> Rect {
        let (x0, y0) = (frame.x + self.off[0], frame.y + self.off[1]);
        let w = (frame.right() + self.off[2] - x0).max(8.0);
        let h = (frame.bottom() + self.off[3] - y0).max(8.0);
        let (kx, ky) = (w / frame.w.max(1.0), h / frame.h.max(1.0));
        Rect::new(x0 + (picture.x - frame.x) * kx, y0 + (picture.y - frame.y) * ky, picture.w * kx, picture.h * ky)
    }
}

/// A window `t` of the way (0 → 1) into its dock icon `target`.
fn minimize_shape(effect: MinimizeEffect, frame: Rect, target: Rect, t: f32) -> Shape {
    match effect {
        MinimizeEffect::Genie => Shape::Genie { target, t },
        MinimizeEffect::Hybrid => {
            // The bottom edge leads and the top follows: a soft trapezoid
            // flowing into the icon, rounder than a genie, livelier than a
            // plain shrink.
            let to = fit_into(frame, target);
            let ease = |x: f32| {
                let x = x.clamp(0.0, 1.0);
                1.0 - (1.0 - x).powi(3)
            };
            let (eb, et) = (ease(t * 1.3), ease((t - 0.08) / 0.92));
            let (fc, tc) = (corners(frame), corners(to));
            let at = |i: usize, e: f32| (lerp(fc[i].0, tc[i].0, e), lerp(fc[i].1, tc[i].1, e));
            Shape::Quad([at(0, et), at(1, et), at(2, eb), at(3, eb)])
        }
        MinimizeEffect::Fade => {
            // Sinks a quarter of the way to the dock at 92 %.
            let e = 1.0 - (1.0 - t).powi(2);
            let k = 1.0 - 0.08 * e;
            let dy = (target.y - frame.y).max(0.0) * 0.12 * e;
            let (w, h) = (frame.w * k, frame.h * k);
            Shape::Quad(corners(Rect::new(frame.x + (frame.w - w) * 0.5, frame.y + (frame.h - h) * 0.5 + dy, w, h)))
        }
        _ => {
            // Android: shrinks into the icon keeping its shape.
            let to = fit_into(frame, target);
            let e = 1.0 - (1.0 - t).powi(3);
            Shape::Quad(corners(Rect::new(lerp(frame.x, to.x, e), lerp(frame.y, to.y, e), lerp(frame.w, to.w, e), lerp(frame.h, to.h, e))))
        }
    }
}

/// `frame` scaled to fit in `target`, centred on it.
fn fit_into(frame: Rect, target: Rect) -> Rect {
    let k = (target.w / frame.w).min(target.h / frame.h).min(1.0);
    let (tw, th) = (frame.w * k, frame.h * k);
    Rect::new(target.x + (target.w - tw) * 0.5, target.y + (target.h - th) * 0.5, tw, th)
}

/// How visible a minimizing window is: it fades only at the very end
/// (all the way for `Fade`).
fn minimize_fade(effect: MinimizeEffect, t: f32) -> f32 {
    let from = match effect {
        MinimizeEffect::Genie => 0.85,
        MinimizeEffect::Hybrid => 0.7,
        MinimizeEffect::Fade => 0.0,
        _ => 0.55,
    };
    1.0 - ((t - from) / (1.0 - from)).clamp(0.0, 1.0)
}

/// A window's picture.
struct Layer {
    tex: GlesTexture,
    size: (i32, i32),
    /// The frame painted on the CPU, kept while it looks the same.
    frame: Option<(u64, MemoryRenderBuffer, (u32, u32))>,
}

#[derive(Default)]
pub(crate) struct Warps {
    jelly: HashMap<WindowId, Jelly>,
    layers: HashMap<WindowId, Layer>,
    program: Option<GlesTexProgram>,
    /// Cuts the surfaces in a picture round, like on screen.
    clip: Option<crate::window_glass::ClipProgram>,
    failed: bool,
    ticked: Option<Instant>,
    /// Where each deformed window's shape was last frame.
    centers: HashMap<WindowId, (f32, f32)>,
    pub plans: Vec<Plan>,
    /// Windows on their way to a new place or size (snapped, maximized,
    /// restored, arranged).
    morphs: HashMap<WindowId, Morph>,
    /// Tablet: the app under a finger dragging the gesture handle (shrinks
    /// and follows it), and how far: lift and sideways offset, px.
    follow: Option<(WindowId, f32, f32)>,
    /// Between two workspaces, and the one shown last time.
    slide: Option<Slide>,
    active: u8,
}

/// Another workspace comes in: both move by, side by side, or one under
/// another when their element stands.
#[derive(Clone, Copy, Debug)]
struct Slide {
    from: u8,
    to: u8,
    /// 0 = `from` on the screen, 1 = `to`.
    at: f32,
    vel: f32,
    down: bool,
}

impl Slide {
    /// How far workspace `ws` is from its place, in screens.
    fn off(&self, ws: u8) -> Option<f32> {
        let way = if self.to > self.from { 1.0 } else { -1.0 };
        match ws {
            w if w == self.to => Some((1.0 - self.at) * way),
            w if w == self.from => Some(-self.at * way),
            _ => None,
        }
    }

    fn step(&mut self, dt: f32) {
        // Critically damped, quick: about a third of a second.
        let (k, mut left) = (190.0f32, dt);
        let c = 2.0 * 0.94 * k.sqrt();
        while left > 0.0 {
            let h = left.min(0.008);
            left -= h;
            self.vel += (k * (1.0 - self.at) - c * self.vel) * h;
            self.at += self.vel * h;
        }
    }

    fn done(&self) -> bool {
        (1.0 - self.at).abs() < 0.0008 && self.vel.abs() < 0.02
    }
}

/// Where the app sits while the handle is dragged `lift` px up and `dx`
/// sideways: smaller the higher it goes, its bottom under the finger
/// (Launcher3's swipe-up), corners rounding in.
fn follow_rect(frame: Rect, screen_h: f32, lift: f32, dx: f32) -> Rect {
    let p = (lift / (screen_h * 0.55)).clamp(0.0, 1.0);
    let k = 1.0 - 0.5 * (1.0 - (1.0 - p).powi(2));
    let (w, h) = (frame.w * k, frame.h * k);
    let cx = frame.x + frame.w * 0.5 + dx * 0.8;
    let bottom = frame.bottom() - lift * 0.85;
    Rect::new(cx - w * 0.5, bottom - h, w, h)
}

/// One window's picture, ready to go on screen.
#[derive(Clone)]
pub(crate) struct Draw {
    /// Which `window_frames` entry it replaces.
    pub entry: usize,
    tex: GlesTexture,
    shape: Shape,
    alpha: f32,
    /// Desktop → this output's frame pixels.
    origin: (f32, f32),
    scale: f32,
    frame: Rect,
    trail: (f32, f32),
    blur: f32,
}

fn corners(r: Rect) -> [(f32, f32); 4] {
    [(r.x, r.y), (r.right(), r.y), (r.right(), r.bottom()), (r.x, r.bottom())]
}

impl crate::App {
    /// Once a frame, before `window_frames` lists the windows: move the
    /// jelly, decide which windows are drawn deformed and tell the shell to
    /// leave their frames out of its own picture.
    pub(crate) fn plan_warps(&mut self, now: Instant) {
        let dt = self.warps.ticked.map_or(0.0, |t| now.duration_since(t).as_secs_f32());
        self.warps.ticked = Some(now);
        let dt = dt.min(0.05) / leafy_shell::barfx::slow_motion();
        let cfg = &self.shell.config;
        let animations = cfg.theme.animations;
        let jelly_k = if animations { cfg.window_jelly.clamp(0.0, 1.0) } else { 0.0 };
        // Tablet: apps go home the Android way, whatever the desktop uses.
        let effect = match (animations, cfg.minimize_effect) {
            (false, _) | (_, MinimizeEffect::Off) => MinimizeEffect::Off,
            _ if cfg.theme.tablet_mode => MinimizeEffect::Scale,
            (_, effect) => effect,
        };
        let style = cfg.window_style;
        let held = self.shell.decor.held(&self.shell.wm);
        let active = self.shell.wm.active_workspace();
        let fade = self.shell.windows_alpha().clamp(0.0, 1.0);
        let mut plans = Vec::new();
        // The finger on the gesture handle: the focused app follows it; let
        // go without going home, it springs back.
        let screen_h = self.shell.screen.h.max(1.0);
        if cfg.theme.tablet_mode && animations {
            let scale = self.shell.theme.density.scale;
            match (self.shell.tablet.gesture.as_ref(), self.shell.wm.focused()) {
                (Some(g), Some(id)) => {
                    let lift = (self.shell.tablet.gesture_lift(scale).unwrap_or(0.0) * scale).max(0.0);
                    self.warps.follow = Some((id, lift, g.last.0 - g.start_x));
                }
                _ => {
                    if let Some((id, lift, dx)) = self.warps.follow {
                        let minimized = self.shell.wm.window(id).is_none_or(|w| w.minimized);
                        // Going home: kept where it was let go, the
                        // minimize starts from there (below).
                        let k = if minimized { 1.0 } else { (-dt * 14.0).exp() };
                        self.warps.follow = (lift * k > 0.5 && !(minimized && self.shell.wm.window(id).is_some_and(|w| w.shrink.position <= 0.01))).then_some((id, lift * k, dx * k));
                    }
                }
            }
        } else {
            self.warps.follow = None;
        }
        let windows: Vec<_> = self.shell.wm.windows().to_vec();
        // Another workspace: it slides in and the old one out.
        let last = std::mem::replace(&mut self.warps.active, active);
        if last != active && last != 0 && animations && !cfg.theme.tablet_mode {
            let down = self.shell.workspaces_stand();
            self.warps.slide = Some(match self.warps.slide {
                // Back while still on the way: from where it is.
                Some(s) if s.from == active && s.to == last => Slide { from: last, to: active, at: 1.0 - s.at, vel: -s.vel, down },
                _ => Slide { from: last, to: active, at: 0.0, vel: 0.0, down },
            });
        }
        if let Some(s) = self.warps.slide.as_mut() {
            s.step(dt);
            let empty = !windows.iter().any(|w| !w.minimized && s.off(w.workspace).is_some());
            if s.done() || empty || !animations || self.shell.lock.open {
                self.warps.slide = None;
            }
        }
        let slide = self.warps.slide;
        let whole = self.shell.screen;
        let by_hand = self.shell.wm.by_hand();
        let mut seen = Vec::with_capacity(windows.len());
        for w in &windows {
            let off = slide.and_then(|s| Some((s.off(w.workspace)?, s.down)));
            if (w.workspace != active && off.is_none()) || self.surface_of_window(w.id).is_none() || self.shell.lock.open {
                continue;
            }
            seen.push(w.id);
            // The picture: frame and shadow (its room past the frame).
            let Some(frame) = self.shell.window_picture_rect(w.id) else { continue };
            if frame.w < 2.0 || frame.h < 2.0 {
                continue;
            }
            if let Some((off, down)) = off {
                if !w.minimized && !w.closing {
                    let (dx, dy) = if down { (0.0, off * (whole.h + SLIDE_GAP)) } else { (off * (whole.w + SLIDE_GAP), 0.0) };
                    let r = Rect::new(frame.x + dx, frame.y + dy, frame.w, frame.h);
                    plans.push(Plan { id: w.id, frame, shape: Shape::Quad(corners(r)), alpha: w.transform(style).alpha * fade, trail: (0.0, 0.0) });
                }
                continue;
            }
            // On its way to a new place. A window that is only just opening,
            // or is put somewhere while hidden, has no old place.
            let real = self.shell.window_frame_rect(w.id).unwrap_or(frame);
            let calm = animations && !w.minimized && !w.appear.is_moving() && !w.shrink.is_moving() && !self.shell.decor.is_resizing(w.id) && !by_hand && !self.shell.places_window(w.id);
            let held_now = held.is_some_and(|h| h.0 == w.id) || self.shell.decor.is_gliding(w.id);
            let morph = match self.warps.morphs.get_mut(&w.id) {
                Some(m) if calm => {
                    m.step(real, !held_now && !by_hand, 24.0 * self.shell.theme.density.scale, dt);
                    *m
                }
                _ => {
                    self.warps.morphs.insert(w.id, Morph { last: real, ..Morph::default() });
                    Morph::default()
                }
            };
            // Minimizing / coming back from the dock.
            let s = w.shrink.position.clamp(0.0, 1.0);
            let minimizing = w.minimized && s > 0.01;
            let restoring = !w.minimized && s < 0.995 && w.shrink.is_moving();
            if (minimizing || restoring) && effect != MinimizeEffect::Off {
                let t = 1.0 - s;
                // Sent home by the gesture: from where the finger let go.
                let from = match self.warps.follow {
                    Some((id, lift, dx)) if id == w.id && minimizing => follow_rect(frame, screen_h, lift, dx),
                    _ => frame,
                };
                plans.push(Plan { id: w.id, frame, shape: minimize_shape(effect, from, self.shell.minimize_target(w.id), t), alpha: fade * minimize_fade(effect, t), trail: (0.0, 0.0) });
                continue;
            }
            if w.minimized {
                continue;
            }
            // Opening / closing: the window style's scale, around the middle.
            if animations && w.appear.is_moving() && w.appear.position < 0.995 {
                let tr = w.transform(style);
                let (cx, cy) = (frame.x + frame.w * 0.5 + tr.dx, frame.y + frame.h * 0.5 + tr.dy);
                let (hw, hh) = (frame.w * 0.5 * tr.scale, frame.h * 0.5 * tr.scale);
                let r = Rect::new(cx - hw, cy - hh, hw * 2.0, hh * 2.0);
                plans.push(Plan { id: w.id, frame, shape: Shape::Quad(corners(r)), alpha: tr.alpha * fade, trail: (0.0, 0.0) });
                continue;
            }
            // Following the finger on the gesture handle.
            if let Some((id, lift, dx)) = self.warps.follow {
                if id == w.id && lift > 0.5 {
                    let r = follow_rect(frame, screen_h, lift, dx);
                    plans.push(Plan { id: w.id, frame, shape: Shape::Quad(corners(r)), alpha: fade, trail: (0.0, 0.0) });
                    continue;
                }
            }
            // Jelly: dragged or sliding windows.
            let grab = held.filter(|h| h.0 == w.id).map(|h| (h.1, h.2));
            let gliding = self.shell.decor.is_gliding(w.id);
            let pos = (w.rect.x, w.rect.y);
            if jelly_k <= 0.0 || w.maximized || w.fullscreen || (grab.is_none() && !gliding && !self.warps.jelly.get(&w.id).is_some_and(Jelly::moving)) {
                // Rest: remember where it is, so the first step of a drag is
                // a move and not a jump from nowhere.
                self.warps.jelly.insert(w.id, Jelly { last: Some(pos), ..Jelly::default() });
                if morph.moving() {
                    let shape = Shape::Quad(corners(morph.shown(real, frame)));
                    plans.push(Plan { id: w.id, frame, shape, alpha: w.transform(style).alpha * fade, trail: (0.0, 0.0) });
                }
                continue;
            }
            let j = self.warps.jelly.entry(w.id).or_default();
            let d = j.last.map_or((0.0, 0.0), |l| (pos.0 - l.0, pos.1 - l.1));
            j.last = Some(pos);
            if grab.is_some() || gliding {
                let anchor = grab
                    .map(|(gx, gy)| (gx + (w.rect.x - frame.x), gy + (w.rect.y - frame.y)))
                    .unwrap_or((frame.w * 0.5, frame.h * 0.5));
                j.push(d, (frame.w, frame.h), anchor, grab.is_some(), jelly_k);
            }
            j.step(dt, 0.10 * frame.w.min(frame.h) * (0.5 + jelly_k));
            if j.moving() || morph.moving() {
                let base = corners(if morph.moving() { morph.shown(real, frame) } else { frame });
                let mut q = base;
                for i in 0..4 {
                    q[i] = (base[i].0 + j.off[i].0, base[i].1 + j.off[i].1);
                }
                plans.push(Plan { id: w.id, frame, shape: Shape::Quad(q), alpha: w.transform(style).alpha * fade, trail: (0.0, 0.0) });
            }
        }
        // Motion blur: how far each shape moved since last frame.
        let mut centers = HashMap::with_capacity(plans.len());
        for p in &mut plans {
            let c = match p.shape {
                Shape::Quad(q) => (q.iter().map(|c| c.0).sum::<f32>() * 0.25, q.iter().map(|c| c.1).sum::<f32>() * 0.25),
                Shape::Genie { .. } => continue,
            };
            if let Some(old) = self.warps.centers.get(&p.id) {
                p.trail = (c.0 - old.0, c.1 - old.1);
            }
            centers.insert(p.id, c);
        }
        self.warps.centers = centers;
        self.warps.jelly.retain(|id, _| seen.contains(id));
        self.warps.morphs.retain(|id, _| seen.contains(id));
        self.warps.layers.retain(|id, _| plans.iter().any(|p| p.id == *id));
        self.shell.decor.warped = plans.iter().map(|p| p.id).collect();
        self.warps.plans = plans;
    }

    /// The plan for window `id` this frame.
    pub(crate) fn warp_of(&self, id: WindowId) -> Option<&Plan> {
        self.warps.plans.iter().find(|p| p.id == id)
    }

    /// Something is deformed: frames keep coming.
    pub(crate) fn warps_moving(&self) -> bool {
        !self.warps.plans.is_empty()
    }

    /// Draw this output's deformed windows into their pictures (before the
    /// output's own frame begins). `entries`: which `window_frames` entry
    /// each window is.
    pub(crate) fn prepare_warps(
        &mut self,
        renderer: &mut GlesRenderer,
        out_scale: f64,
        origin: (i32, i32),
        entries: &[(usize, WindowId)],
        glass: Option<(&crate::window_glass::WindowGlass, &crate::window_glass::WallBlur, &crate::window_glass::Under, (i32, i32))>,
    ) -> Vec<Draw> {
        if self.warps.plans.is_empty() || self.warps.failed {
            return Vec::new();
        }
        if self.warps.program.is_none() {
            let names = [
                UniformName::new("u_mx", UniformType::_3f),
                UniformName::new("u_my", UniformType::_3f),
                UniformName::new("u_mode", UniformType::_1f),
                UniformName::new("u_ab", UniformType::_4f),
                UniformName::new("u_cd", UniformType::_4f),
                UniformName::new("u_src", UniformType::_4f),
                UniformName::new("u_dst", UniformType::_4f),
                UniformName::new("u_genie", UniformType::_3f),
            ];
            match renderer.compile_custom_texture_shader(include_str!("../../../assets/shaders/warp.frag"), &names) {
                Ok(p) => {
                    self.warps.program = Some(p);
                    self.warps.clip = crate::window_glass::ClipProgram::new(renderer).ok();
                }
                Err(err) => {
                    eprintln!("leafyui: window effects unavailable ({err})");
                    self.warps.failed = true;
                    return Vec::new();
                }
            }
        }
        let s = out_scale as f32;
        let blur = if self.shell.config.theme.animations { self.shell.config.motion_blur.clamp(0.0, 1.0) } else { 0.0 };
        let mut out = Vec::new();
        for plan in self.warps.plans.clone() {
            let Some(&(entry, _)) = entries.iter().find(|(_, id)| *id == plan.id) else { continue };
            match self.draw_layer(renderer, &plan, s, origin, glass) {
                Ok(tex) => out.push(Draw {
                    entry,
                    tex,
                    shape: plan.shape,
                    alpha: plan.alpha,
                    origin: (origin.0 as f32, origin.1 as f32),
                    scale: s,
                    frame: plan.frame,
                    trail: plan.trail,
                    blur,
                }),
                Err(err) => eprintln!("leafyui: window picture failed: {err}"),
            }
        }
        out
    }

    /// The window's frame and surfaces into its picture.
    fn draw_layer(
        &mut self,
        renderer: &mut GlesRenderer,
        plan: &Plan,
        s: f32,
        origin: (i32, i32),
        glass: Option<(&crate::window_glass::WindowGlass, &crate::window_glass::WallBlur, &crate::window_glass::Under, (i32, i32))>,
    ) -> Result<GlesTexture, Error> {
        let size = ((plan.frame.w * s).round().max(1.0) as i32, (plan.frame.h * s).round().max(1.0) as i32);
        let surface = self.surface_of_window(plan.id).cloned().ok_or("no surface")?;
        let (sx, sy) = self.window_surface_home(plan.id).ok_or("not placed")?;
        // The window's glass (blurred wallpaper + tint) under the frame, as
        // on screen when still: else the bar turned flat and dark mid-move.
        let pane = match glass {
            Some(_) if self.shell.config.decor.window_blur => self.shell.window_backdrop(plan.id).map(|b| {
                // On whole pixels of this picture, where `home` puts the
                // surface: on the screen's, the edge shook while it moved.
                crate::window_glass::Pane::from_backdrop(&b, 1.0, (-plan.frame.x, -plan.frame.y), s)
                    .moved((plan.frame.x - origin.0 as f32) * s, (plan.frame.y - origin.1 as f32) * s)
            }),
            _ => None,
        };
        // The frame, painted on the CPU once while it looks the same.
        let frame_pic = match self.shell.window_frame_scene(plan.id, pane.is_some()) {
            Some((mut scene, rect)) if !scene.cmds.is_empty() => {
                // Onto the pixels the window's own picture lands on (`home`).
                let on = |v: f32| (v * s).round() / s - v;
                let (dx, dy) = self.shell.wm.window(plan.id).map_or((0.0, 0.0), |w| (on(w.rect.x - rect.x), on(w.rect.y - rect.y)));
                scene.translate(dx - rect.x, dy - rect.y);
                let sig = crate::scene_signature(&scene) ^ ((rect.w.to_bits() as u64) << 32 | rect.h.to_bits() as u64);
                Some((sig, scene, rect))
            }
            _ => None,
        };
        let layer = match self.warps.layers.remove(&plan.id) {
            Some(l) if l.size == size => l,
            _ => Layer {
                tex: Offscreen::<GlesTexture>::create_buffer(renderer, Fourcc::Abgr8888, Size::<i32, Buffer>::from(size))?,
                size,
                frame: None,
            },
        };
        let mut layer = layer;
        if let Some((sig, scene, rect)) = frame_pic {
            if layer.frame.as_ref().is_none_or(|(old, ..)| *old != sig) {
                // Painted at the output scale, so the bar stays sharp.
                let (w, h) = ((rect.w * s).round().max(1.0) as u32, (rect.h * s).round().max(1.0) as u32);
                let mut scene = scene;
                scene.transform_from(0, (0.0, 0.0), s, 0.0, 0.0);
                let mut canvas = leafy_render::software::Canvas::new(w, h);
                canvas.fill(leafy_core::Color::TRANSPARENT);
                canvas.paint(&scene, self.shell.text.atlas());
                let buf = MemoryRenderBuffer::from_slice(&canvas.premultiplied(), Fourcc::Abgr8888, (w as i32, h as i32), 1, Transform::Normal, None);
                layer.frame = Some((sig, buf, (w, h)));
            }
        } else {
            layer.frame = None;
        }
        let key = self.glass_key(plan.id);
        let elements: Vec<WaylandSurfaceRenderElement<GlesRenderer>> = render_elements_from_surface_tree(
            renderer,
            &surface,
            (((sx - plan.frame.x) * s).round() as i32, ((sy - plan.frame.y) * s).round() as i32),
            s as f64,
            if key.is_some() { crate::clients::BLENDED } else { 1.0 },
            Kind::Unspecified,
        );
        // A client asked for another size still shows the old one for a
        // frame or two: stretched over its new place meanwhile, so that a
        // morphing window never jumps.
        let stretch = match (self.warps.morphs.get(&plan.id).filter(|m| m.moving()), self.shell.wm.window(plan.id), crate::clients::client_geometry(&surface)) {
            (Some(_), Some(w), Some(g)) => (w.rect.w as f64 / g.size.w.max(1) as f64, w.rect.h as f64 / g.size.h.max(1) as f64),
            _ => (1.0, 1.0),
        };
        let stretch = if (stretch.0 - 1.0).abs() < 0.01 && (stretch.1 - 1.0).abs() < 0.01 { (1.0, 1.0) } else { stretch };
        let home = self.shell.wm.window(plan.id).map_or((0, 0), |w| (((w.rect.x - plan.frame.x) * s).round() as i32, ((w.rect.y - plan.frame.y) * s).round() as i32));
        let elements: Vec<RescaleRenderElement<WaylandSurfaceRenderElement<GlesRenderer>>> =
            elements.into_iter().map(|e| RescaleRenderElement::from_element(e, home.into(), stretch)).collect();
        // The client area's rounded corners, in the picture's pixels.
        let clip = self.shell.window_content_clip(plan.id).and_then(|(rect, radii)| {
            crate::window_glass::Clip::new(rect, radii, self.shell.config.glass.squircle, (-plan.frame.x, -plan.frame.y), s, key).map(|c| c.whole())
        });
        // The frame is painted in desktop px; the picture is in output px:
        // all of the painting (`src`) goes onto all of the picture (`size`).
        // Without `src` it defaulted to the picture's size, so at scale 2
        // the frame landed in its top-left quarter (the title bar's handle
        // jumped to the middle of the left half while dragging).
        let frame_el = match layer.frame.as_ref() {
            Some((_, buf, (w, h))) => {
                let src = Rectangle::<f64, smithay::utils::Logical>::from_size((*w as f64, *h as f64).into());
                MemoryRenderBufferRenderElement::from_buffer(renderer, (0.0, 0.0), buf, None, Some(src), Some(Size::from(size)), Kind::Unspecified).ok()
            }
            None => None,
        };
        {
            let mut target = renderer.bind(&mut layer.tex)?;
            let full = Rectangle::<i32, Physical>::from_size(Size::from(size));
            let mut f = renderer.render(&mut target, Size::from(size), Transform::Normal)?;
            f.clear(Color32F::new(0.0, 0.0, 0.0, 0.0), &[full])?;
            if let (Some(pane), Some((wg, wall, under, screen))) = (pane.as_ref(), glass) {
                let wall = under.get(plan.id).unwrap_or(wall);
                let shift = ((plan.frame.x - origin.0 as f32) * s, (plan.frame.y - origin.1 as f32) * s);
                wg.draw_shifted(&mut f, wall, screen, size, pane, shift)?;
            }
            if let Some(el) = &frame_el {
                draw_render_elements(&mut f, 1.0, std::slice::from_ref(el), &[full])?;
            }
            // The surfaces were laid out at the output scale: they must be
            // drawn at it too (1.0 drew them 1/scale small while moving).
            let es = s as f64;
            match (self.warps.clip.as_ref(), clip) {
                (Some(program), Some(clip)) => program.draw(&mut f, es, &elements, &clip, size, full)?,
                _ => {
                    draw_render_elements(&mut f, es, &elements, &[full])?;
                }
            }
            let _ = f.finish()?;
        }
        let tex = layer.tex.clone();
        self.warps.layers.insert(plan.id, layer);
        Ok(tex)
    }
}

impl Draw {
    /// For a picture of the screen `k` times its size.
    pub(crate) fn scaled(&self, k: f32) -> Self {
        Draw { scale: self.scale * k, ..self.clone() }
    }
}

/// Put one deformed window on screen. `size`: the frame's size in pixels.
pub(crate) fn draw(f: &mut GlesFrame<'_, '_>, warps: &Warps, d: &Draw, size: (i32, i32), damage: Rectangle<i32, Physical>) -> Result<(), Error> {
    let Some(program) = warps.program.as_ref() else { return Ok(()) };
    // Motion blur: fading copies behind a moving picture, like the trail
    // of an undeformed window (`window_frames`).
    let len = d.trail.0.hypot(d.trail.1);
    if let (Shape::Quad(q), true) = (d.shape, d.blur > 0.01 && len > 1.5) {
        const GHOSTS: usize = 4;
        let k = (d.blur * 1.6).min((140.0 / len).max(0.5));
        for i in (1..=GHOSTS).rev() {
            let f_ = i as f32 / GHOSTS as f32;
            let (ox, oy) = (-d.trail.0 * k * f_ * GHOSTS as f32 * 0.5, -d.trail.1 * k * f_ * GHOSTS as f32 * 0.5);
            let a = d.alpha * 0.30 * d.blur.min(1.0) * (1.0 - f_ * 0.75) / (1.0 + len / 90.0);
            let moved = Shape::Quad(q.map(|c| (c.0 + ox, c.1 + oy)));
            draw_shape(f, program, d, moved, a, size, damage)?;
        }
    }
    draw_shape(f, program, d, d.shape, d.alpha, size, damage)
}

fn draw_shape(
    f: &mut GlesFrame<'_, '_>,
    program: &GlesTexProgram,
    d: &Draw,
    shape: Shape,
    alpha: f32,
    size: (i32, i32),
    damage: Rectangle<i32, Physical>,
) -> Result<(), Error> {
    let (mx, my) = crate::window_glass::frag_to_frame(f, size);
    let to_px = |x: f32, y: f32| ((x - d.origin.0) * d.scale, (y - d.origin.1) * d.scale);
    let (mode, ab, cd, gsrc, gdst, genie, bounds) = match shape {
        Shape::Quad(q) => {
            let p: Vec<(f32, f32)> = q.iter().map(|c| to_px(c.0, c.1)).collect();
            let xs = p.iter().map(|c| c.0);
            let ys = p.iter().map(|c| c.1);
            let b = (xs.clone().fold(f32::MAX, f32::min), ys.clone().fold(f32::MAX, f32::min), xs.fold(f32::MIN, f32::max), ys.fold(f32::MIN, f32::max));
            (0.0f32, (p[0].0, p[0].1, p[1].0, p[1].1), (p[2].0, p[2].1, p[3].0, p[3].1), (0.0, 0.0, 0.0, 0.0), (0.0, 0.0, 0.0, 0.0), (0.0, 0.0, 0.0), b)
        }
        Shape::Genie { target, t } => {
            let (fx, fy) = to_px(d.frame.x, d.frame.y);
            let (fw, fh) = (d.frame.w * d.scale, d.frame.h * d.scale);
            let (tx, ty) = to_px(target.x, target.y);
            let (tw, th) = (target.w * d.scale, target.h * d.scale);
            // Genie space: the icon below the window. A dock at the side
            // swaps the axes; one above (or left) flips them.
            let (dx, dy) = ((tx + tw * 0.5) - (fx + fw * 0.5), (ty + th * 0.5) - (fy + fh * 0.5));
            let swap = dx.abs() > dy.abs();
            let flip = if swap { dx < 0.0 } else { dy < 0.0 };
            let g = |x: f32, y: f32, w: f32, h: f32| {
                let (x, y, w, h) = if swap { (y, x, h, w) } else { (x, y, w, h) };
                if flip { (x, -(y + h), w, h) } else { (x, y, w, h) }
            };
            let b = (fx.min(tx), fy.min(ty), (fx + fw).max(tx + tw), (fy + fh).max(ty + th));
            (1.0, (0.0, 0.0, 0.0, 0.0), (0.0, 0.0, 0.0, 0.0), g(fx, fy, fw, fh), g(tx, ty, tw, th), (t, swap as u8 as f32, flip as u8 as f32), b)
        }
    };
    let x0 = bounds.0.floor().max(damage.loc.x as f32).max(0.0);
    let y0 = bounds.1.floor().max(damage.loc.y as f32).max(0.0);
    let x1 = bounds.2.ceil().min((damage.loc.x + damage.size.w) as f32);
    let y1 = bounds.3.ceil().min((damage.loc.y + damage.size.h) as f32);
    if x1 <= x0 || y1 <= y0 || alpha <= 0.003 {
        return Ok(());
    }
    let dst = Rectangle::<i32, Physical>::new((x0 as i32, y0 as i32).into(), ((x1 - x0) as i32, (y1 - y0) as i32).into());
    let tex_size = smithay::backend::renderer::Texture::size(&d.tex);
    let src = Rectangle::<f64, Buffer>::from_size((tex_size.w as f64, tex_size.h as f64).into());
    f.render_texture_from_to(
        &d.tex,
        src,
        dst,
        &[Rectangle::from_size(dst.size)],
        &[],
        Transform::Normal,
        alpha.clamp(0.0, 1.0),
        Some(program),
        &[
            Uniform::new("u_mx", (mx[0], mx[1], mx[2])),
            Uniform::new("u_my", (my[0], my[1], my[2])),
            Uniform::new("u_mode", mode),
            Uniform::new("u_ab", ab),
            Uniform::new("u_cd", cd),
            Uniform::new("u_src", gsrc),
            Uniform::new("u_dst", gdst),
            Uniform::new("u_genie", genie),
        ],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_that_jumps_starts_where_it_was_and_ends_where_it_is() {
        let (old, new) = (Rect::new(100.0, 100.0, 400.0, 300.0), Rect::new(0.0, 40.0, 800.0, 900.0));
        let mut m = Morph { last: old, ..Morph::default() };
        m.step(new, true, 24.0, 0.016);
        let near = |a: Rect, b: Rect| (a.x - b.x).abs() < 0.01 && (a.y - b.y).abs() < 0.01 && (a.w - b.w).abs() < 0.01 && (a.h - b.h).abs() < 0.01;
        assert!(near(m.shown(new, new), old));
        for _ in 0..90 {
            m.step(new, true, 24.0, 0.016);
        }
        assert!(!m.moving() && near(m.shown(new, new), new));
        // Pulled by hand it is where the hand is.
        m.step(Rect::new(300.0, 40.0, 800.0, 900.0), false, 24.0, 0.016);
        assert!(!m.moving());
    }
}
