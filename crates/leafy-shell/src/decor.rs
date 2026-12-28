//! Window decorations (Glitter103 `desktop/Decor*.qml` + `DecorLogic.js`).
//! 1:1 source: QML103 `/tmp/spec103x/yumi/quickshell/desktop/Decor*.qml`.
//! Not built: blur behind frame (Hyprland layer rule), SVG icons, tweened
//! topA/cp/fill/scale/opacity, pen drag, multi-monitor bounds union,
//! side/bottom resize cursors, pinned/special/snapped tags (no model).

use leafy_core::config::DecorConfig;
use leafy_core::layout::Rect;
use leafy_core::glass::Glass;
use leafy_core::snap::{drop_target_at, DropTarget};
use leafy_core::state::{Window, WindowId, WindowMode, Wm};
use leafy_core::theme::Theme;
use leafy_render::{Corners, Scene, TextEngine, TextQuad};
use std::time::{Instant, Duration};

pub const MAX_PIECES: usize = 16;
pub const MAX_HITS: usize = 24;
pub const MAX_ITEMS: usize = 24;
pub const BTN_ORDER: [&str; 3] = ["close", "max", "min"];
pub const PRESS_WATCHDOG_MS: u64 = 20_000;
pub const DBLCLICK_MS: u64 = 400;
const DRAG_THRESHOLD: f32 = 4.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Zone {
    Btn, T, Tl, Tr, Drag, Exp, Shadow,
    /// Edges a client's own (CSD) frame resizes from (`xdg_toplevel.resize`).
    L, R, B, Bl, Br,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hit {
    pub id: WindowId,
    pub zone: Zone,
    pub btn: u8, // 0 close,1 max,2 min, 255 none
}

#[derive(Clone, Debug)]
pub struct Frame {
    pub b: f32,
    pub bar: bool,
    pub comp: bool,
    pub top: f32,
    pub ox: f32, pub oy: f32, pub ow: f32, pub oh: f32,
    /// 0 = the compact handle, 1 = the full title bar (cross-fades while
    /// the bar grows or shrinks).
    pub mix: f32,
}

/// Glass the compositor draws under one window, in stacking order: the
/// frame (title bar and border) tinted like every panel, the client area
/// only blurred (a translucent client adds its own tint).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Backdrop {
    pub outer: Rect,
    pub hole: Rect,
    pub radius: f32,
    /// The client area's corners (`content_radii`).
    pub hole_radii: [f32; 4],
    pub glass: Glass,
    /// The outermost pixels of `outer` in the accent colour.
    pub accent: Option<(leafy_core::Color, f32)>,
}

#[derive(Clone, Debug)]
pub struct Btn {
    pub k: u8,
    pub x: f32, pub y: f32, pub w: f32, pub h: f32,
    pub hx: f32, pub hy: f32, pub hw: f32, pub hh: f32,
}

#[derive(Clone, Debug)]
struct Drag {
    id: WindowId,
    mode: Zone, // Drag/T/Tl/Tr
    px: f32, py: f32,
    wx: f32, wy: f32, ww: f32, wh: f32,
    started: bool,
    at: Instant,
    /// Recent pointer positions, for the speed it is let go at.
    trail: std::collections::VecDeque<(f32, f32, Instant)>,
}

/// A window let go while moving fast, sliding to a stop.
#[derive(Clone, Debug)]
struct Glide {
    id: WindowId,
    vx: f32,
    vy: f32,
    /// Exactly where it is; the window stands on whole pixels.
    at: Option<(f32, f32)>,
}

#[derive(Clone, Debug)]
struct Press {
    id: WindowId,
    zone: Zone,
    btn: u8,
    x: f32, y: f32,
    at: Instant,
}

#[derive(Clone, Debug)]
pub struct Decor {
    pub cfg: DecorConfig,
    pub hover: Option<Hit>,
    pub pressed_btn: Option<(WindowId, u8)>,
    drag: Option<Drag>,
    press: Option<Press>,
    /// Snap target under the pointer while a move drag is active.
    snap_target: Option<DropTarget>,
    /// Rect of the target, painted as a translucent preview.
    pub snap_preview: Option<Rect>,
    /// The preview as drawn: it grows out of the window, springs from zone
    /// to zone and fades away.
    preview: Option<Preview>,
    /// Drawn rounded though it is "maximized" (a tablet's open bubble).
    pub round: Option<WindowId>,
    pub exp_addr: Option<WindowId>,
    pub closing: Option<WindowId>,
    /// Moment the pointer left the expanded compact bar; collapse happens
    /// only after `cfg.compact` seconds (QML 1/3/5s), not immediately.
    pub exp_since: Option<Instant>,
    /// Bottom edge of the shell's top bar reserve in screen coordinates. The
    /// shell writes this before painting, so a window dragged under the bar
    /// hides its Decor title instead of painting over the clock. It replaces
    /// the old hard-coded 80px guess, which hid title bars on every window
    /// whose work area started above 80px.
    pub top_reserved: f32,
    /// Gap kept around a maximized window (logical px, the inset of the
    /// top bar's elements; `Shell::window_gap`). Above 0 such a window is
    /// rounded like a floating one; 0 = edge to edge, square.
    pub max_gap: f32,
    /// No bar has the window buttons: a maximized window keeps its title
    /// bar, as on Windows (`Shell::max_area_of` leaves room for it).
    pub max_bars: bool,
    /// Arranged windows go without title bars (`[decor] tiled_bars`).
    pub bare: bool,
    last_click: Option<(WindowId, Instant)>,
    /// Windows dropped on a snap zone (Glitter's `glitter_snapped` tag):
    /// `autohide` takes their title bar away.
    pub snapped: Vec<WindowId>,
    /// Size each snapped window had before, given back when it is dragged
    /// out of its zone (as on Windows and GNOME).
    snap_restore: Vec<(WindowId, f32, f32)>,
    /// Title bar height and handle/title mix as drawn, per window: they
    /// follow `frame_target` smoothly (Glitter switched at once).
    shown: Vec<(WindowId, f32, f32)>,
    /// The same height for arranged windows, in whole pixels: they give
    /// their bar as much room as it takes (`tile_top`).
    pub tops: Vec<(WindowId, f32)>,
    frames_moving: bool,
    /// How far a window let go slides on (0 = not at all; the shell sets
    /// it from `window_glide`).
    pub glide: f32,
    glides: Vec<Glide>,
    /// Windows drawn deformed by the compositor (jelly, genie): their frames
    /// are painted into their own pictures (`paint_one`), not here.
    pub warped: Vec<WindowId>,
    /// Output pixels to a desktop one.
    pub px: f32,
    /// The compositor draws frame shadows under each window, in stacking
    /// order (`window_shadow`): the frames layer, above all windows, must
    /// not (a back window's shadow would darken the one in front).
    pub compositor_shadows: bool,
    /// The last input was a finger or a pen: wider edges to resize from.
    pub coarse: bool,
    /// Title-bar buttons in motion: (window, button, scale, its velocity,
    /// hover mix). Springs, like the dock and the bar.
    btn_fx: Vec<BtnFx>,
}

#[derive(Clone, Copy, Debug)]
struct BtnFx {
    id: WindowId,
    k: u8,
    scale: f32,
    vel: f32,
    mix: f32,
}

impl Default for Decor {
    fn default() -> Self { Self::new(DecorConfig::default()) }
}

impl Decor {
    pub fn new(cfg: DecorConfig) -> Self {
        Self { tops: Vec::new(), cfg, compositor_shadows: false, hover: None, pressed_btn: None, drag: None, press: None,
            snap_target: None, snap_preview: None, preview: None,
            round: None, exp_addr: None, closing: None, exp_since: None, top_reserved: 0.0, max_gap: 0.0, max_bars: false, bare: false, last_click: None,
            snapped: Vec::new(), snap_restore: Vec::new(), shown: Vec::new(), frames_moving: false, glide: 0.0, glides: Vec::new(), warped: Vec::new(), px: 1.0, coarse: false, btn_fx: Vec::new() }
    }

    pub fn sync_cfg(&mut self, cfg: DecorConfig) {
        self.cfg = cfg.sanitized();
        if self.cfg.compact == 0 { self.exp_addr = None; self.closing = None; self.exp_since = None; }
    }

    pub fn is_dragging(&self) -> bool { self.drag.as_ref().map_or(false, |d| d.started) }
    pub fn has_press(&self) -> bool { self.press.is_some() }

    /// The edge or corner a resize would take at (`x`, `y`), or the one
    /// being dragged: for the pointer's shape.
    pub fn resize_zone(&self, wm: &Wm, screen: Rect, x: f32, y: f32, scale: f32) -> Option<Zone> {
        let resize = |z: Zone| matches!(z, Zone::T | Zone::Tl | Zone::Tr | Zone::L | Zone::R | Zone::B | Zone::Bl | Zone::Br);
        if let Some(d) = self.drag.as_ref().filter(|d| d.started) {
            return resize(d.mode).then_some(d.mode);
        }
        if let Some(p) = self.press.as_ref() {
            return resize(p.zone).then_some(p.zone);
        }
        self.hit_test(wm, screen, x, y, scale).map(|h| h.zone).filter(|z| resize(*z))
    }

    /// The frame as drawn now (mid-animation while a bar grows or hides).
    pub fn frame_of(&self, w: &Window, screen: Rect, scale: f32) -> Frame {
        let target = self.frame_target(w, screen, scale);
        let Some(&(_, mut top, mix)) = self.shown.iter().find(|s| s.0 == w.id) else { return target };
        if let Some(t) = self.tops.iter().find(|t| t.0 == w.id && !w.maximized && !w.fullscreen) {
            top = t.1;
        }
        if (top - target.top).abs() < 0.25 && (mix - target.mix).abs() < 0.01 {
            return target;
        }
        let bar = target.bar || top > target.b + 0.5;
        Frame {
            top,
            bar,
            comp: bar && mix < 0.5,
            mix,
            oy: w.rect.y - top,
            oh: w.rect.h + target.b + top,
            ..target
        }
    }

    /// How tall the bar of arranged window `w` is now, and at the least.
    pub fn tile_top(&self, w: &Window, screen: Rect, scale: f32) -> (f32, f32) {
        let over = w.maximized || w.fullscreen;
        let probe = Window { maximized: false, fullscreen: false, rect: if over { w.saved_rect } else { w.rect }, ..w.clone() };
        let to = self.frame_target(&probe, screen, scale).top;
        match self.shown.iter().find(|s| s.0 == w.id && !over) {
            Some(s) if (s.1 - to).abs() >= 0.25 => (s.1.round(), s.1.min(to).min((self.cfg.bar_c() * scale).round())),
            _ => (to, to),
        }
    }

    /// The frame and the window in it moved onto the output's own pixels, where
    /// the window's picture is drawn (they differ at a scale like 1.25).
    fn settle(&self, w: &Window, mut f: Frame) -> (Frame, Rect) {
        let on = |v: f32| (v * self.px).round() / self.px;
        let r = Rect::new(on(w.rect.x), on(w.rect.y), on(w.rect.w), on(w.rect.h));
        f.ox += r.x - w.rect.x;
        f.oy += r.y - w.rect.y;
        f.ow += r.w - w.rect.w;
        f.oh += r.h - w.rect.h;
        (f, r)
    }

    /// Frames are still growing or shrinking, or a window is sliding.
    pub fn frames_moving(&self) -> bool {
        self.frames_moving || !self.glides.is_empty()
    }

    /// The window being moved and where it is held (pointer minus the
    /// window's corner), for the jelly effect.
    pub fn held(&self, wm: &Wm) -> Option<(WindowId, f32, f32)> {
        let d = self.drag.as_ref().filter(|d| d.started && d.mode == Zone::Drag)?;
        let w = wm.window(d.id)?;
        let &(x, y, _) = d.trail.back()?;
        Some((d.id, x - w.rect.x, y - w.rect.y))
    }

    /// The window is sliding after being let go.
    pub fn is_gliding(&self, id: WindowId) -> bool {
        self.glides.iter().any(|g| g.id == id)
    }

    /// The window is being resized by its edge: it follows the pointer.
    pub fn is_resizing(&self, id: WindowId) -> bool {
        self.drag.as_ref().is_some_and(|d| d.id == id && d.started && d.mode != Zone::Drag)
    }

    /// `true` while the snap preview still moves or fades.
    fn tick_preview(&mut self, wm: &Wm, dt: f32, animate: bool) -> bool {
        if !animate {
            self.preview = self.snap_preview.map(|r| Preview { at: [r.x, r.y, r.w, r.h], vel: [0.0; 4], a: 1.0 });
            return false;
        }
        let Some(to) = self.snap_preview else {
            let Some(p) = &mut self.preview else { return false };
            p.a -= dt / 0.12;
            if p.a <= 0.0 {
                self.preview = None;
            }
            return true;
        };
        let from = self.drag.as_ref().and_then(|d| wm.window(d.id)).map_or(to, |w| w.rect);
        let p = self.preview.get_or_insert(Preview { at: [from.x, from.y, from.w, from.h], vel: [0.0; 4], a: 0.0 });
        p.a = (p.a + dt / 0.10).min(1.0);
        let moving = settle(&mut p.at, &mut p.vel, [to.x, to.y, to.w, to.h], 700.0, 0.86, dt);
        moving || p.a < 1.0
    }

    /// A snapped window whose edge is pulled is an ordinary one again: its
    /// title bar is back (inside the place it had) and it keeps the new size
    /// when it is moved. Its rect, when it was snapped.
    fn unsnap(&mut self, wm: &mut Wm, screen: Rect, id: WindowId, scale: f32) -> Option<Rect> {
        self.snap_restore.retain(|r| r.0 != id);
        let i = self.snapped.iter().position(|s| *s == id)?;
        self.snapped.remove(i);
        let mut r = wm.window(id)?.rect;
        let bar = if self.cfg.compact > 0 { self.cfg.bar_c() } else { self.cfg.bar_h() };
        let top = screen.y.max(self.top_reserved) + (bar * scale).round();
        if r.y < top {
            r.h = (r.h - (top - r.y)).max(120.0);
            r.y = top;
            wm.set_rect(id, r);
        }
        Some(r)
    }

    /// A client asked to be moved or resized from its own frame (CSD): the
    /// pointer drags it until the button comes up, like a title bar.
    pub fn begin_drag(&mut self, wm: &mut Wm, id: WindowId, zone: Zone, x: f32, y: f32) {
        let Some(w) = wm.window(id) else { return };
        let (mut wx, wy, mut ww, mut wh) = (w.rect.x, w.rect.y, w.rect.w, w.rect.h);
        self.glides.retain(|g| g.id != id);
        if zone == Zone::Drag {
            self.snapped.retain(|s| *s != id);
            // Out of its zone: the size from before snapping comes back.
            if let Some(i) = self.snap_restore.iter().position(|r| r.0 == id) {
                let (_, w0, h0) = self.snap_restore.remove(i);
                let along = ((x - wx) / ww.max(1.0)).clamp(0.0, 1.0);
                wx = x - along * w0;
                ww = w0;
                wh = h0;
                wm.set_rect(id, Rect::new(wx, wy, ww, wh));
            }
        }
        if zone != Zone::Drag {
            // (Its app draws its own title bar: nothing to make room for.)
            self.snapped.retain(|s| *s != id);
            self.snap_restore.retain(|r| r.0 != id);
        }
        let now = Instant::now();
        self.press = Some(Press { id, zone, btn: 255, x, y, at: now });
        self.drag = Some(Drag { id, mode: zone, px: x, py: y, wx, wy, ww, wh, started: true, at: now, trail: [(x, y, now)].into() });
    }

    /// Slide windows that were let go: they slow down by friction (less
    /// with a stronger `glide`) and stop at the screen's edges.
    pub fn tick_glides(&mut self, wm: &mut Wm, bounds: Rect, dt: f32) {
        if self.glides.is_empty() {
            return;
        }
        let friction = 14.0 - 10.0 * self.glide.clamp(0.0, 1.0);
        let bar_top_h = if self.cfg.compact > 0 { self.cfg.bar_c() } else { self.cfg.bar_h() };
        let top = bounds.y + bar_top_h;
        let decay = (-friction * dt).exp();
        self.glides.retain_mut(|g| {
            let Some(w) = wm.window(g.id).cloned() else { return false };
            if w.maximized || w.fullscreen || w.minimized || w.closing {
                return false;
            }
            let (x, y) = g.at.unwrap_or((w.rect.x, w.rect.y));
            let mut x = x + g.vx * dt;
            let mut y = y + g.vy * dt;
            // The edges stop it (no bounce: calm, like Android's).
            let (lo_x, hi_x) = (bounds.x - w.rect.w + 80.0, bounds.right() - 80.0);
            if x < lo_x || x > hi_x {
                x = x.clamp(lo_x, hi_x);
                g.vx = 0.0;
            }
            let hi_y = bounds.bottom() - 40.0;
            if y < top || y > hi_y {
                y = y.clamp(top, hi_y);
                g.vy = 0.0;
            }
            wm.set_rect(g.id, Rect::new(x, y, w.rect.w, w.rect.h));
            g.at = Some((x, y));
            g.vx *= decay;
            g.vy *= decay;
            g.vx.hypot(g.vy) > 20.0
        });
    }

    /// Move every drawn title bar toward its target height. New windows
    /// start at their target (no animation when a window maps).
    pub fn tick_frames(&mut self, wm: &Wm, screen: Rect, scale: f32, dt: f32, animate: bool) -> bool {
        let k = if animate { 1.0 - (-dt * 16.0).exp() } else { 1.0 };
        // The title's melt into the handle is slower than the bar's height,
        // so the blur reads (≈ 0.35 s).
        let km = if animate { 1.0 - (-dt * 9.0).exp() } else { 1.0 };
        let mut moving = false;
        let mut seen = Vec::with_capacity(self.shown.len());
        for w in wm.windows() {
            let t = self.frame_target(w, screen, scale);
            seen.push(w.id);
            match self.shown.iter_mut().find(|s| s.0 == w.id) {
                Some(s) => {
                    s.1 += (t.top - s.1) * k;
                    s.2 += (t.mix - s.2) * km;
                    if (t.top - s.1).abs() < 0.25 && (t.mix - s.2).abs() < 0.01 {
                        s.1 = t.top;
                        s.2 = t.mix;
                    } else {
                        moving = true;
                    }
                }
                None => self.shown.push((w.id, t.top, t.mix)),
            }
        }
        self.shown.retain(|s| seen.contains(&s.0));
        self.snapped.retain(|id| seen.contains(id));
        if self.tick_buttons(dt, animate) {
            moving = true;
        }
        if self.tick_preview(wm, dt, animate) {
            moving = true;
        }
        self.frames_moving = moving;
        moving
    }

    /// Spring the title-bar buttons toward hover (bigger, coloured) and
    /// press (smaller); a little overshoot, like M3 Expressive's fast
    /// spatial spring. `true` while one still moves.
    fn tick_buttons(&mut self, dt: f32, animate: bool) -> bool {
        let dots = self.cfg.style != "icons";
        let hovered = self.hover.filter(|h| h.zone == Zone::Btn).map(|h| (h.id, h.btn));
        let pressed = self.pressed_btn;
        // The compact bar's handle (key 254) grows under the pointer.
        let handle = self.hover.filter(|h| h.zone == Zone::Drag).map(|h| (h.id, HANDLE_FX));
        let held = self.press.as_ref().filter(|p| p.zone == Zone::Drag).map(|p| (p.id, HANDLE_FX))
            .or_else(|| self.drag.as_ref().filter(|d| d.mode == Zone::Drag).map(|d| (d.id, HANDLE_FX)));
        for key in [hovered, pressed, handle, held].into_iter().flatten() {
            if !self.btn_fx.iter().any(|f| (f.id, f.k) == key) {
                self.btn_fx.push(BtnFx { id: key.0, k: key.1, scale: 1.0, vel: 0.0, mix: 0.0 });
            }
        }
        let (stiff, damp) = (900.0f32, 2.0 * 0.62 * 900.0f32.sqrt());
        let mut moving = false;
        for f in &mut self.btn_fx {
            let key = Some((f.id, f.k));
            let (target, mix) = if f.k == HANDLE_FX {
                if held == key {
                    (1.5, 1.0)
                } else if handle == key {
                    (1.32, 1.0)
                } else {
                    (1.0, 0.0)
                }
            } else if pressed == key {
                (0.84, 1.0)
            } else if hovered == key {
                (if dots { 1.22 } else { 1.06 }, 1.0)
            } else {
                (1.0, 0.0)
            };
            if !animate {
                f.scale = target;
                f.vel = 0.0;
                f.mix = mix;
                continue;
            }
            // Semi-implicit Euler in small steps stays stable at any frame time.
            let mut left = dt.clamp(0.0, 0.1);
            while left > 0.0 {
                let h = left.min(1.0 / 240.0);
                f.vel += (stiff * (target - f.scale) - damp * f.vel) * h;
                f.scale += f.vel * h;
                left -= h;
            }
            f.mix += (mix - f.mix) * (1.0 - (-dt * 18.0).exp());
            if (f.scale - target).abs() < 0.002 && f.vel.abs() < 0.02 && (f.mix - mix).abs() < 0.01 {
                f.scale = target;
                f.vel = 0.0;
                f.mix = mix;
            } else {
                moving = true;
            }
        }
        self.btn_fx.retain(|f| f.mix > 0.0 || (f.scale - 1.0).abs() > 0.0 || f.vel != 0.0);
        moving
    }

    /// A title-bar button's spring scale and hover mix as drawn now.
    fn button_fx(&self, id: WindowId, k: u8) -> (f32, f32) {
        self.btn_fx.iter().find(|f| f.id == id && f.k == k).map_or((1.0, 0.0), |f| (f.scale, f.mix))
    }

    /// The frame a window should have (what `frame_of` animates toward).
    pub fn frame_target(&self, w: &Window, screen: Rect, scale: f32) -> Frame {
        let b = if edge_to_edge(w) { 0.0 } else { (self.cfg.border * scale).round().max(0.0) };
        let maxed = is_maxed(w, screen) || w.fullscreen || w.maximized;
        if maxed && self.max_bars && !w.fullscreen && w.fs() < 2 {
            let top = (self.cfg.bar_h() * scale).round();
            return Frame { b: 0.0, bar: true, comp: false, top, ox: w.rect.x, oy: w.rect.y - top, ow: w.rect.w, oh: w.rect.h + top, mix: 1.0 };
        }
        if maxed {
            return Frame { b: 0.0, bar: false, comp: false, top: 0.0, ox: w.rect.x, oy: w.rect.y, ow: w.rect.w, oh: w.rect.h, mix: 1.0 };
        }
        // A window whose top sits inside the shell top-bar reserve would
        // paint its Decor title over the bar. Hide the Decor bar in that
        // zone; the window frame still wraps the sides/bottom. The reserve
        // comes from the bars themselves (Shell sets `top_reserved`), not a
        // magic constant — that constant is why preview9 windows had no
        // title bars at all.
        let _ = screen;
        // The window being dragged keeps its bar: the finger holds it.
        let dragged = self.drag.as_ref().is_some_and(|d| d.id == w.id);
        let collides_top_bar = !dragged && self.top_reserved > 0.0 && w.rect.y < self.top_reserved - 1.0;
        let bar_h = (self.cfg.bar_h() * scale).round().max(b);
        let bar_c = (self.cfg.bar_c() * scale).round().min(bar_h);
        let compact = self.cfg.compact > 0 && self.exp_addr != Some(w.id) && self.closing != Some(w.id);
        let top_h = if compact { bar_c } else { bar_h };
        // Autohide (QML snapped/maxed): LeafyUI has no snap tag, so only a
        // maximized/fullscreen window loses its bar (handled above). A plain
        // `autohide = true` on a normal window keeps the bar height — the
        // QML only hides snapped/maximized windows, never every window.
        // Glitter autohide: snapped windows lose their title bar.
        // Only while a bar shows the buttons in its place.
        let hidden = (self.bare && !w.loose()) || (self.cfg.autohide && !self.max_bars && self.snapped.contains(&w.id));
        let bar = w.fs() < 2 && top_h > 0.0 && !collides_top_bar && !hidden;
        let comp = bar && compact;
        let top = if bar { top_h } else { b };
        Frame { b, bar, comp, top, ox: w.rect.x - b, oy: w.rect.y - top, ow: w.rect.w + 2.0 * b, oh: w.rect.h + b + top, mix: if comp { 0.0 } else { 1.0 } }
    }

    fn btn_dims(&self, scale: f32) -> (f32,f32,f32,f32,f32) {
        if self.cfg.style == "icons" { (30.0*scale, 24.0*scale, 2.0*scale, 8.0*scale, 0.0) }
        else { (14.0*scale, 14.0*scale, 8.0*scale, 14.0*scale, 4.0*scale) }
    }
    pub fn buttons_span(&self, scale: f32) -> f32 {
        let (w,_,gap,pad,_) = self.btn_dims(scale);
        pad + 3.0*w + 2.0*gap
    }
    fn buttons(&self, f: &Frame, scale: f32) -> Vec<Btn> {
        if !f.bar || f.comp { return Vec::new(); }
        let (bw,bh,gap,pad,pm) = self.btn_dims(scale);
        let y = ((f.top - bh) / 2.0).round();
        let mut out = Vec::with_capacity(3);
        for (i, _kname) in BTN_ORDER.iter().enumerate() {
            let k = i as u8;
            let i = i as f32;
            let x = if self.cfg.side == "right" {
                f.ow - pad - bw - i * (bw + gap)
            } else {
                pad + i * (bw + gap)
            };
            out.push(Btn { k, x, y, w: bw, h: bh, hx: x-pm, hy: y-pm, hw: bw+2.0*pm, hh: bh+2.0*pm });
        }
        out
    }

    pub fn hit_test(&self, wm: &Wm, screen: Rect, px: f32, py: f32, scale: f32) -> Option<Hit> {
        // topmost first in visual terms: iterate reverse (last in windows() is topmost)
        let wins: Vec<&Window> = wm.windows().iter().filter(|w| visible_for_decor(w, wm.active_workspace())).collect();
        // Edges to resize from: the border plus a margin outside the frame,
        // wide enough for a fingertip after touch or pen input.
        let (out, corner) = if self.coarse { (22.0 * scale, 40.0 * scale) } else { (6.0 * scale, 20.0 * scale) };
        for (k, w) in wins.iter().enumerate().rev() {
            // A window above that covers the point (its frame or margin
            // included) owns it.
            let above = &wins[k + 1..];
            if above.iter().any(|a| a.rect.contains(px, py)) {
                return None;
            }
            if !decoratable(w) { continue; }
            let f = self.frame_of(w, screen, scale);
            let lx = px - f.ox;
            let ly = py - f.oy;
            if f.bar && lx >= 0.0 && ly >= 0.0 && lx < f.ow && ly < f.top {
                for b in self.buttons(&f, scale) {
                    if lx >= b.hx && lx < b.hx + b.hw && ly >= b.hy && ly < b.hy + b.hh {
                        return Some(Hit { id: w.id, zone: Zone::Btn, btn: b.k });
                    }
                }
                if ly < 5.0 * scale && resizable(w) {
                    let zone = if lx < corner { Zone::Tl } else if lx >= f.ow - corner { Zone::Tr } else { Zone::T };
                    return Some(Hit { id: w.id, zone, btn: 255 });
                }
                if f.comp {
                    let cw = (260.0 * scale).min(f.ow * 0.5);
                    let c0 = (f.ow - cw) / 2.0;
                    let zone = if lx >= c0 && lx < c0 + cw { Zone::Drag } else { Zone::Exp };
                    return Some(Hit { id: w.id, zone, btn: 255 });
                }
                return Some(Hit { id: w.id, zone: Zone::Drag, btn: 255 });
            }
            if let Some(zone) = edge_zone(&f, w.rect, px, py, out, corner).filter(|_| resizable(w)) {
                return Some(Hit { id: w.id, zone, btn: 255 });
            }
            if w.rect.contains(px, py) {
                return None;
            }
        }
        None
    }

    pub fn pointer_move(&mut self, wm: &mut Wm, screen: Rect, x: f32, y: f32, scale: f32) {
        if let Some(mut d) = self.drag.clone() {
            if !d.started {
                if (x - d.px).abs() + (y - d.py).abs() < DRAG_THRESHOLD * scale { return; }
                if let Some(w) = wm.window(d.id) {
                    d.wx = w.rect.x; d.wy = w.rect.y; d.ww = w.rect.w; d.wh = w.rect.h;
                }
                d.started = true;
                if d.mode != Zone::Drag {
                    if let Some(r) = self.unsnap(wm, screen, d.id, scale) {
                        (d.wx, d.wy, d.ww, d.wh) = (r.x, r.y, r.w, r.h);
                    }
                }
                if d.mode == Zone::Drag {
                    // Dragged out of its snap zone: the title bar comes back
                    // and so does the size it had, under the same spot of
                    // the title bar.
                    self.snapped.retain(|id| *id != d.id);
                    if let Some(i) = self.snap_restore.iter().position(|r| r.0 == d.id) {
                        let (_, w0, h0) = self.snap_restore.remove(i);
                        if d.ww > 1.0 {
                            let along = ((d.px - d.wx) / d.ww).clamp(0.0, 1.0);
                            d.wx = d.px - along * w0;
                            d.ww = w0;
                            d.wh = h0;
                            wm.set_rect(d.id, Rect::new(d.wx, d.wy, w0, h0));
                        }
                    }
                }
                self.drag = Some(d.clone());
            }
            let now = Instant::now();
            d.trail.push_back((x, y, now));
            while d.trail.len() > 2 && d.trail.front().is_some_and(|t| now.duration_since(t.2) > Duration::from_millis(100)) {
                d.trail.pop_front();
            }
            self.drag = Some(d.clone());
            self.apply_drag(wm, screen, &d, x, y, scale);
            self.update_snap(wm, screen, &d, x, y, scale);
            return;
        }
        if let Some(p) = self.press.clone() {
            // Only the bar/drag zones may turn into a drag (QML DecorScreen:
            // drag only from the bar strip or the resize edge). Expanding a
            // compact bar (Exp) or the frame shadow never starts a drag.
            let drag_zone = matches!(p.zone, Zone::Drag | Zone::T | Zone::Tl | Zone::Tr | Zone::L | Zone::R | Zone::B | Zone::Bl | Zone::Br);
            if drag_zone && (x - p.x).abs() + (y - p.y).abs() >= DRAG_THRESHOLD * scale {
                if let Some(w) = wm.window(p.id) {
                    let now = Instant::now();
                    let (mut wx, mut wy, mut ww, mut wh) = (w.rect.x, w.rect.y, w.rect.w, w.rect.h);
                    if p.zone == Zone::Drag {
                        // Out of its snap zone: the title bar comes back and
                        // so does the size it had, under the same spot.
                        self.snapped.retain(|id| *id != p.id);
                        if let Some(i) = self.snap_restore.iter().position(|r| r.0 == p.id) {
                            let (_, w0, h0) = self.snap_restore.remove(i);
                            let along = ((p.x - wx) / ww.max(1.0)).clamp(0.0, 1.0);
                            wx = p.x - along * w0;
                            ww = w0;
                            wh = h0;
                            wm.set_rect(p.id, Rect::new(wx, wy, ww, wh));
                        }
                    }
                    if p.zone != Zone::Drag {
                        if let Some(r) = self.unsnap(wm, screen, p.id, scale) {
                            (wx, wy, ww, wh) = (r.x, r.y, r.w, r.h);
                        }
                    }
                    self.drag = Some(Drag { id: p.id, mode: p.zone, px: p.x, py: p.y, wx, wy, ww, wh, started: true, at: now, trail: [(p.x, p.y, p.at), (x, y, now)].into() });
                    let d = self.drag.clone().unwrap();
                    self.apply_drag(wm, screen, &d, x, y, scale);
                    return;
                }
            }
            return;
        }
        self.hover = self.hit_test(wm, screen, x, y, scale);
        self.update_compact_hover();
    }

    /// The pointer is over the shell, not a frame.
    pub fn clear_hover(&mut self) {
        if self.hover.is_some() {
            self.hover = None;
            self.update_compact_hover();
        }
    }

    fn update_compact_hover(&mut self) {
        if self.cfg.compact == 0 { self.exp_addr = None; self.closing = None; self.exp_since = None; return; }
        match self.hover {
            Some(h) if h.zone == Zone::Exp => { self.exp_addr = Some(h.id); self.closing = None; self.exp_since = None; }
            Some(h) if self.exp_addr == Some(h.id) => { self.closing = None; self.exp_since = None; }
            _ => {
                // Pointer left: start/keep the collapse timer, cleared in tick after cfg.compact seconds.
                if self.exp_addr.is_some() && self.exp_since.is_none() { self.exp_since = Some(Instant::now()); }
            }
        }
    }

    fn apply_drag(&self, wm: &mut Wm, screen: Rect, d: &Drag, gx: f32, gy: f32, scale: f32) {
        let Some(w) = wm.window(d.id).cloned() else { return; };
        let dx = gx - d.px;
        let dy = gy - d.py;
        if d.mode == Zone::Drag {
            wm.lift(d.id);
        } else if wm.is_tiled(d.id) {
            // The line between it and its neighbours goes with the pointer.
            use leafy_core::state::Direction as To;
            let pull = |zones: [Zone; 3]| zones.contains(&d.mode);
            if pull([Zone::L, Zone::Tl, Zone::Bl]) { wm.pull_edge(d.id, To::Left, d.wx + dx); }
            if pull([Zone::R, Zone::Tr, Zone::Br]) { wm.pull_edge(d.id, To::Right, d.wx + d.ww + dx); }
            if pull([Zone::T, Zone::Tl, Zone::Tr]) { wm.pull_edge(d.id, To::Up, d.wy + dy); }
            if pull([Zone::B, Zone::Bl, Zone::Br]) { wm.pull_edge(d.id, To::Down, d.wy + d.wh + dy); }
            return;
        }
        let min_w = 200.0_f32;
        let min_h = 120.0_f32;
        // The frame stops under the shell's top bar, title bar and all
        // (scaled like the frame): a window pushed under the bar used to
        // lose its title bar, and the handle the finger held, mid-drag.
        let bar_top_h = if self.cfg.compact > 0 { self.cfg.bar_c() } else { self.cfg.bar_h() };
        let top_limit = screen.y.max(self.top_reserved) + (bar_top_h * scale).round(); // bounds = screen (multi-monitor union not built)
        match d.mode {
            Zone::Drag => {
                let mut nx = d.wx + dx;
                let mut ny = d.wy + dy;
                ny = ny.max(top_limit);
                nx = nx.clamp(screen.x - d.ww + 80.0, screen.right() - 80.0);
                wm.set_rect(d.id, Rect::new(nx, ny, w.rect.w.max(min_w), w.rect.h.max(min_h)));
            }
            Zone::T => {
                let bottom = d.wy + d.wh;
                let ny = (d.wy + dy).clamp(top_limit, bottom - min_h);
                let nh = bottom - ny;
                wm.set_rect(d.id, Rect::new(d.wx, ny, d.ww.max(min_w), nh.max(min_h)));
            }
            Zone::Tl => {
                let bottom = d.wy + d.wh;
                let ny = (d.wy + dy).clamp(top_limit, bottom - min_h);
                let nh = bottom - ny;
                let nx = (d.wx + dx).min(d.wx + d.ww - min_w);
                let nw = d.wx + d.ww - nx;
                wm.set_rect(d.id, Rect::new(nx, ny, nw.max(min_w), nh.max(min_h)));
            }
            Zone::Tr => {
                let bottom = d.wy + d.wh;
                let ny = (d.wy + dy).clamp(top_limit, bottom - min_h);
                let nh = bottom - ny;
                let nw = (d.ww + dx).max(min_w);
                wm.set_rect(d.id, Rect::new(d.wx, ny, nw, nh.max(min_h)));
            }
            Zone::L | Zone::R | Zone::B | Zone::Bl | Zone::Br => {
                let (mut x, mut w_) = (d.wx, d.ww);
                if matches!(d.mode, Zone::L | Zone::Bl) {
                    x = (d.wx + dx).min(d.wx + d.ww - min_w);
                    w_ = d.wx + d.ww - x;
                }
                if matches!(d.mode, Zone::R | Zone::Br) {
                    w_ = (d.ww + dx).max(min_w);
                }
                let h_ = if matches!(d.mode, Zone::B | Zone::Bl | Zone::Br) { (d.wh + dy).max(min_h) } else { d.wh };
                wm.set_rect(d.id, Rect::new(x, d.wy, w_, h_));
            }
            _ => {}
        }
    }

    /// Work area for snapping: the screen minus the shell's top bar, so a
    /// snapped window never hides its title under the clock.
    fn snap_area(&self, screen: Rect, scale: f32) -> Rect {
        let top = self.top_reserved.max(self.cfg.bar_h() * scale).max(0.0);
        Rect::new(screen.x, screen.y + top, screen.w, (screen.h - top).max(1.0))
    }

    /// Where a window dropped on the top edge goes: the snap area less the
    /// maximized windows' gap (the bar's own margin already sits above).
    fn max_area(&self, screen: Rect, scale: f32) -> Rect {
        let a = self.snap_area(screen, scale);
        let g = self.max_gap;
        if g <= 0.0 {
            return a;
        }
        // `snap_area` starts where the bar is drawn to: the gap goes below it
        // as on the sides (the work area's top, with the bar's margin).
        Rect::new(a.x + g, a.y + g, (a.w - 2.0 * g).max(1.0), (a.h - 2.0 * g).max(1.0))
    }

    /// A maximized (not full-screen) window is drawn rounded.
    fn rounds_maxed(&self, w: &Window) -> bool {
        (self.max_gap > 0.0 || self.round == Some(w.id)) && !w.fullscreen
    }

    /// Pick the snap/maximize target from the pointer and stash its rect for
    /// the preview. Only free-floating windows snap; tiling/scrolling own the
    /// geometry and would overwrite the rect on the next arrange.
    fn update_snap(&mut self, wm: &mut Wm, screen: Rect, d: &Drag, x: f32, y: f32, scale: f32) {
        if d.mode != Zone::Drag || wm.mode() != WindowMode::Floating {
            self.snap_target = None;
            self.snap_preview = if d.mode == Zone::Drag && wm.lifted() == Some(d.id) { wm.aim(x, y) } else { None };
            return;
        }
        let area = self.snap_area(screen, scale);
        self.snap_target = drop_target_at(area, (x, y), 14.0 * scale, 110.0 * scale);
        // Snapped frames keep a small gap to the edges and to each other.
        let g = SNAP_GAP * scale;
        let max_area = self.max_area(screen, scale);
        self.snap_preview = self.snap_target.map(|t| match t {
            DropTarget::Maximize => max_area,
            DropTarget::Snap(z) => {
                let r = z.rect(area);
                Rect::new(r.x + g, r.y + g, (r.w - 2.0 * g).max(1.0), (r.h - 2.0 * g).max(1.0))
            }
        });
    }

    /// The client rect whose whole frame (title bar and border) fills
    /// `frame`: the zone is where the window is seen, not just its content.
    fn client_in_frame(&self, w: &Window, frame: Rect, screen: Rect, scale: f32) -> Rect {
        let probe = Window { rect: frame, maximized: false, fullscreen: false, ..w.clone() };
        let f = self.frame_target(&probe, screen, scale);
        Rect::new(
            frame.x + f.b,
            frame.y + f.top,
            (frame.w - 2.0 * f.b).max(1.0),
            (frame.h - f.top - f.b).max(1.0),
        )
    }

    /// Returns Some(action-like event) via out params; shell applies.
    pub fn pointer_press(&mut self, wm: &mut Wm, screen: Rect, x: f32, y: f32, scale: f32, now: Instant) -> Option<PressAction> {
        // watchdog reset is in tick; if stuck press exists, cancel it
        if self.press.is_some() { self.cancel_press(); }
        self.snap_target = None;
        self.snap_preview = None;
        let Some(h) = self.hit_test(wm, screen, x, y, scale) else { return None; };
        // focus on press (DecorScreen.qml: focusWin)
        let _ = wm.focus(h.id);
        self.press = Some(Press { id: h.id, zone: h.zone, btn: h.btn, x, y, at: now });
        if h.zone == Zone::Btn { self.pressed_btn = Some((h.id, h.btn)); }
        Some(PressAction::Consumed)
    }

    /// Release: may produce an action. `dbl` is whether this is a double click.
    pub fn pointer_release(&mut self, wm: &mut Wm, screen: Rect, x: f32, y: f32, scale: f32, now: Instant) -> Option<ReleaseAction> {
        let Some(p) = self.press.take() else { return None; };
        self.pressed_btn = None;
        if let Some(d) = self.drag.take() {
            let target = self.snap_target.take();
            let preview = self.snap_preview.take();
            if d.started {
                wm.drop_lifted();
                wm.let_go();
                if target.is_none() && d.mode == Zone::Drag && self.glide > 0.01 && wm.mode() == WindowMode::Floating {
                    // Let go while moving: keep the speed of the last ~80 ms.
                    if let (Some(&(x0, y0, t0)), Some(&(x1, y1, t1))) = (d.trail.front(), d.trail.back()) {
                        let dt = t1.duration_since(t0).as_secs_f32();
                        let fresh = now.duration_since(t1) < Duration::from_millis(60);
                        if dt > 0.012 && fresh {
                            let (vx, vy) = ((x1 - x0) / dt, (y1 - y0) / dt);
                            let speed = vx.hypot(vy);
                            if speed > 500.0 * scale {
                                // A stronger glide keeps more of the speed.
                                let k = 0.5 + 0.5 * self.glide.clamp(0.0, 1.0);
                                let cap = 4000.0 * scale / speed;
                                let k = k * cap.min(1.0);
                                self.glides.retain(|g| g.id != d.id);
                                self.glides.push(Glide { id: d.id, vx: vx * k, vy: vy * k, at: None });
                            }
                        }
                    }
                }
                if let (Some(target), Some(rect)) = (target, preview) {
                    match target {
                        DropTarget::Maximize => {
                            let area = self.max_area(screen, scale);
                            let _ = wm.toggle_maximize(d.id, area);
                        }
                        DropTarget::Snap(_) => {
                            if !self.snapped.contains(&d.id) {
                                self.snapped.push(d.id);
                                // The size from before the drag started.
                                self.snap_restore.retain(|r| r.0 != d.id);
                                self.snap_restore.push((d.id, d.ww, d.wh));
                            }
                            if let Some(w) = wm.window(d.id).cloned() {
                                let client = self.client_in_frame(&w, rect, screen, scale);
                                let _ = wm.set_rect(d.id, client);
                            }
                        }
                    }
                }
                return Some(ReleaseAction::DragEnded);
            }
        }
        // click: check hit at release point
        let h = self.hit_test(wm, screen, x, y, scale);
        match p.zone {
            Zone::Btn => {
                if let Some(h) = h {
                    if h.zone == Zone::Btn && h.id == p.id && h.btn == p.btn {
                        return Some(match p.btn {
                            0 => ReleaseAction::Close(p.id),
                            1 => ReleaseAction::Maximize(p.id),
                            2 => ReleaseAction::Minimize(p.id),
                            _ => ReleaseAction::Consumed,
                        });
                    }
                }
                Some(ReleaseAction::Consumed)
            }
            Zone::Drag => {
                // double click on bar drag area => maximize/restore
                let is_dbl = self.last_click.map_or(false, |(id,t)| id == p.id && now.duration_since(t) <= Duration::from_millis(DBLCLICK_MS));
                if is_dbl {
                    self.last_click = None;
                    return Some(ReleaseAction::Maximize(p.id));
                } else {
                    self.last_click = Some((p.id, now));
                    return Some(ReleaseAction::Consumed);
                }
            }
            _ => Some(ReleaseAction::Consumed),
        }
    }

    pub fn pointer_double(&mut self, wm: &mut Wm, screen: Rect, x: f32, y: f32, scale: f32) -> Option<ReleaseAction> {
        let h = self.hit_test(wm, screen, x, y, scale);
        self.cancel_press();
        if let Some(h) = h {
            if h.zone == Zone::Drag { return Some(ReleaseAction::Maximize(h.id)); }
        }
        None
    }

    pub fn cancel_press(&mut self) {
        self.press = None;
        self.pressed_btn = None;
        self.snap_target = None;
        self.snap_preview = None;
        self.drag = None;
    }

    pub fn tick(&mut self, now: Instant) {
        // watchdog 20s (QML: press 20s, drag 15s) — simplified to 20s for press/drag.
        if let Some(p) = &self.press {
            if now.duration_since(p.at) > Duration::from_millis(PRESS_WATCHDOG_MS) {
                self.cancel_press();
            }
        }
        if let Some(d) = &self.drag {
            if now.duration_since(d.at) > Duration::from_millis(PRESS_WATCHDOG_MS) {
                self.drag = None; self.press = None; self.pressed_btn = None;
            }
        }
        // compact collapse after cfg.compact seconds off the expanded bar (QML 1/3/5s timer).
        if self.cfg.compact > 0 {
            let over_exp = self.hover.map_or(false, |h| Some(h.id) == self.exp_addr);
            if over_exp {
                self.exp_since = None;
            } else if self.exp_addr.is_some() {
                if self.exp_since.is_none() { self.exp_since = Some(now); }
                else if now.duration_since(self.exp_since.unwrap()) >= Duration::from_secs(self.cfg.compact as u64) {
                    self.exp_addr = None;
                    self.exp_since = None;
                }
            }
        } else {
            self.exp_addr = None;
            self.closing = None;
            self.exp_since = None;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PressAction { Consumed }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReleaseAction { Consumed, DragEnded, Close(WindowId), Minimize(WindowId), Maximize(WindowId) }

pub trait FsLike { fn fs(&self) -> i32; }
impl FsLike for Window { fn fs(&self) -> i32 { if self.fullscreen { 2 } else { 0 } } }

pub fn is_maxed(w: &Window, work_area: Rect) -> bool {
    if w.fullscreen || w.maximized { return true; }
    let near = |a: f32, b: f32| (a - b).abs() <= 6.0;
    // A window whose RECT fills the whole screen is maxed; so is one whose
    // FRAME (rect + border + title bar) would fill the screen height — the
    // latter is what a tiled window under a 34px top bar looks like, and
    // giving it a title bar is exactly the preview8 overlap bug.
    if w.rect.w >= work_area.w - 12.0 && w.rect.h >= work_area.h - 12.0
        && near(w.rect.x, work_area.x) && near(w.rect.y, work_area.y) {
        return true;
    }
    // Frame taller than the work area -> treat as maxed (no bar).
    near(w.rect.x, work_area.x) && w.rect.w >= work_area.w - 12.0
        && w.rect.y - 34.0 <= work_area.y + 6.0
        && w.rect.h + 34.0 >= work_area.h - 12.0
}

pub fn visible_for_decor(w: &Window, active_ws: u8) -> bool {
    w.workspace == active_ws && !w.minimized && !w.closing && w.rect.w >= 2.0 && w.rect.h >= 2.0
}

pub fn decoratable(w: &Window) -> bool {
    // QML: !(desktop-|glitter-decor class) && not (empty class+title) && fs < 2
    // LeafyUI has no class/tag model; use app_id/title heuristics.
    let cls = w.app_id.as_str();
    let title = w.title.as_str();
    let excluded = cls.starts_with("desktop-") || cls.starts_with("glitter-decor");
    let empty_xtooltip = cls.is_empty() && title.is_empty();
    !excluded && !empty_xtooltip && !w.fullscreen && !w.csd
}

fn inter(a: Rect, b: Rect) -> Option<Rect> {
    let r = a.intersection(b);
    if r.is_empty() { None } else { Some(r) }
}

fn subtract(r: Rect, occ: &[Rect]) -> Vec<Rect> {
    let mut o: Vec<(f32,f32,f32,f32)> = Vec::new();
    for q in occ {
        if let Some(i) = inter(r, *q) {
            o.push((i.x, i.y, i.x + i.w, i.y + i.h));
        }
    }
    if o.is_empty() { return vec![r]; }
    let mut ys = vec![r.y, r.y + r.h];
    for q in &o { ys.push(q.1); ys.push(q.3); }
    ys.sort_by(|a, b| a.total_cmp(b));
    ys.dedup();
    let mut rects: Vec<Rect> = Vec::new();
    for s in 0..ys.len().saturating_sub(1) {
        let ya = ys[s]; let yb = ys[s+1];
        if yb <= ya { continue; }
        let mut iv: Vec<(f32,f32)> = Vec::new();
        for q in &o { if q.1 <= ya && q.3 >= yb { iv.push((q.0,q.2)); } }
        iv.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut cur = r.x; let endx = r.x + r.w;
        for (l,rr) in iv {
            if l > cur { rects.push(Rect::new(cur, ya, l-cur, yb-ya)); }
            if rr > cur { cur = rr; }
        }
        if cur < endx { rects.push(Rect::new(cur, ya, endx-cur, yb-ya)); }
    }
    // merge vertically adjacent with same x/w
    let mut merged: Vec<Rect> = Vec::new();
    for p in rects {
        let mut did = false;
        for m in &mut merged {
            if (m.x-p.x).abs()<0.5 && (m.w-p.w).abs()<0.5 && (m.y+m.h - p.y).abs()<0.5 { m.h += p.h; did=true; break; }
        }
        if !did { merged.push(p); }
    }
    merged
}

#[derive(Clone, Debug)]
pub struct PaintItem {
    pub id: WindowId,
    pub w: Window,
    pub f: Frame,
    pub pieces: Vec<Rect>, // in screen-local coords
    /// Painted into the window's own picture (it carries its shadow).
    pub picture: bool,
}

pub fn layout_items(decor: &Decor, wm: &Wm, screen: Rect, scale: f32) -> Vec<PaintItem> {
    let mut list: Vec<Window> = wm.windows().iter().filter(|w| visible_for_decor(w, wm.active_workspace())).cloned().collect();
    // keep order (bottom->top as stored); filter to those intersecting screen
    list.retain(|w| {
        let f = if decoratable(w) { decor.frame_of(w, screen, scale) } else { Frame{b:0.0,bar:false,comp:false,top:0.0,ox:w.rect.x,oy:w.rect.y,ow:w.rect.w,oh:w.rect.h,mix:1.0} };
        let rr = Rect::new(f.ox, f.oy, f.ow, f.oh);
        inter(rr, screen).is_some()
    });
    let mut occ: Vec<Rect> = Vec::new();
    let mut items: Vec<PaintItem> = Vec::new();
    // iterate top-to-bottom for occlusion accumulation
    for w in list.iter().rev() {
        let f = if decoratable(w) { decor.frame_of(w, screen, scale) } else { Frame{b:0.0,bar:false,comp:false,top:0.0,ox:w.rect.x,oy:w.rect.y,ow:w.rect.w,oh:w.rect.h,mix:1.0} };
        let r = Rect::new(f.ox, f.oy, f.ow, f.oh);
        if decoratable(w) && (f.bar || f.b > 0.0) {
            if let Some(area) = inter(r, screen) {
                let mut vis = subtract(area, &occ);
                if vis.len() > MAX_PIECES {
                    vis.sort_by(|a, b| (b.w * b.h).total_cmp(&(a.w * a.h)));
                    vis.truncate(MAX_PIECES);
                }
                if !vis.is_empty() {
                    items.push(PaintItem { id: w.id, w: w.clone(), f, pieces: vis, picture: false });
                }
            }
        }
        occ.push(r);
        if items.len() >= MAX_ITEMS { break; }
    }
    items.reverse(); // paint bottom->top
    items
}

fn soft(c: leafy_core::Color, a: f32) -> leafy_core::Color { c.with_alpha(a) }

#[allow(clippy::too_many_arguments)]
/// The backdrop of window `w` (not for windows the shell hides or leaves
/// undecorated, nor when the option is off).
pub fn backdrop(decor: &Decor, w: &Window, screen: Rect, theme: &Theme, focused: bool, scale: f32) -> Option<Backdrop> {
    if !decor.cfg.window_blur || w.rect.is_empty() {
        return None;
    }
    let f = if decor.cfg.live() && decoratable(w) {
        decor.frame_of(w, screen, scale)
    } else {
        Frame { b: 0.0, bar: false, comp: false, top: 0.0, ox: w.rect.x, oy: w.rect.y, ow: w.rect.w, oh: w.rect.h, mix: 1.0 }
    };
    let maxed = w.fullscreen || w.maximized || is_maxed(w, screen);
    let radius = if maxed && !decor.rounds_maxed(w) { 0.0 } else { outer_radius(decor, scale) };
    // Same recipe as the title bar always had (`panel_glass`), so the glass
    // sliders change windows and panels together.
    let mut glass = theme.panel_glass(theme.roles.container, if focused { 0.96 } else { 0.96 * decor.cfg.inact_opacity });
    if edge_to_edge(w) {
        // The app's sheet (0.6 of `container_low`) over the usual tint, as
        // one: only the title bar is tinted, and it continues the sheet.
        const SHEET: f32 = 0.6;
        let under = glass.tint_strength * glass.opacity * (1.0 - SHEET);
        let all = (under + SHEET).min(1.0);
        let low = theme.roles.container_low;
        let low = [low.r, low.g, low.b];
        for (c, l) in glass.tint.iter_mut().zip(low) {
            *c = ((*c as f32 * under + l as f32 * SHEET) / all).round() as u8;
        }
        glass.tint_strength = 1.0;
        glass.opacity = all;
    }
    if !focused && decor.cfg.dim_inactive {
        let k = 1.0 - decor.cfg.dim_strength;
        glass.brightness *= k;
        glass.tint = glass.tint.map(|c| (c as f32 * k) as u8);
    }
    let hole_radii = content_radii(decor, w, screen, scale);
    let (f, hole) = decor.settle(w, f);
    // Outside the frame, so it shows with the frame's own border at 0 too.
    let accent = accent_of(decor, w, screen, theme, focused, scale);
    let a = accent.map_or(0.0, |a| a.1);
    let radius = if radius > 0.0 { radius + a } else { 0.0 };
    Some(Backdrop { outer: Rect::new(f.ox - a, f.oy - a, f.ow + a * 2.0, f.oh + a * 2.0), hole, radius, hole_radii, glass, accent })
}

/// The second border: its colour and thickness. Not where the window fills
/// the screen, nor for apps that draw (and round) their own frame.
fn accent_of(decor: &Decor, w: &Window, screen: Rect, theme: &Theme, focused: bool, scale: f32) -> Option<(leafy_core::Color, f32)> {
    let px = decor.cfg.accent_border * scale;
    if px < 0.25 || !(focused || decor.cfg.accent_all) || w.csd || w.fullscreen || w.maximized || is_maxed(w, screen) || !decoratable(w) {
        return None;
    }
    Some((if focused { theme.roles.primary } else { theme.roles.primary.with_alpha(0.4) }, px))
}

/// Where window `w`'s own picture is cut round: radii of its client area's
/// corners (top-left, top-right, bottom-right, bottom-left), concentric with
/// the frame (its radius minus the border) so the border is equally thick
/// all round, corners included (under the title bar too, like Glitter's
/// Hyprland rounding: the frame fills the corners). Square when maximized
/// or full screen, and for apps that draw their own frame (CSD).
/// Floating windows resize from their edges; maximized, full-screen and
/// tiled ones do not.
fn resizable(w: &Window) -> bool {
    !w.maximized && !w.fullscreen
}

/// Which edge of frame `f` (around client `rect`) is at (`px`, `py`): the
/// border, the bottom of the frame and `out` pixels outside it; `corner`
/// pixels from a corner count as the corner.
fn edge_zone(f: &Frame, rect: Rect, px: f32, py: f32, out: f32, corner: f32) -> Option<Zone> {
    let (x0, y0, x1, y1) = (f.ox, f.oy, f.ox + f.ow, f.oy + f.oh);
    if px < x0 - out || px >= x1 + out || py < y0 - out || py >= y1 + out {
        return None;
    }
    if rect.contains(px, py) {
        return None;
    }
    let (left, right, bottom, top) = (px < rect.x, px >= rect.right(), py >= rect.bottom(), py < y0);
    let near_left = px < x0 + corner;
    let near_right = px >= x1 - corner;
    let near_bottom = py >= y1 - corner;
    let near_top = py < y0 + corner;
    Some(if (bottom || left) && near_left && near_bottom {
        Zone::Bl
    } else if (bottom || right) && near_right && near_bottom {
        Zone::Br
    } else if (top || left) && near_left && near_top {
        Zone::Tl
    } else if (top || right) && near_right && near_top {
        Zone::Tr
    } else if left {
        Zone::L
    } else if right {
        Zone::R
    } else if bottom {
        Zone::B
    } else if top {
        Zone::T
    } else {
        return None;
    })
}

/// Radius of a window's outer silhouette, px. Smoothing keeps corners as
/// round to the eye as this says (`leafy_render::software::smooth_corner`).
pub fn outer_radius(decor: &Decor, scale: f32) -> f32 {
    decor.cfg.rounding.max(0.0) * scale
}

/// Windows whose top sheet reaches every edge, as in Android: no border at
/// the sides, and the title bar in the sheet's colour (the calculator).
fn edge_to_edge(w: &Window) -> bool {
    w.app_id == "leafy-calc"
}

/// What cuts an `edge_to_edge` window's picture: the whole frame, whose curve
/// can reach below a low title bar.
pub fn sheet_clip(decor: &Decor, w: &Window, screen: Rect, scale: f32) -> Option<(Rect, [f32; 4])> {
    if !edge_to_edge(w) || w.csd || is_maxed(w, screen) || !(decor.cfg.live() && decoratable(w)) {
        return None;
    }
    let f = decor.frame_of(w, screen, scale);
    f.bar.then(|| (Rect::new(f.ox, f.oy, f.ow, f.oh), [decor.cfg.rounding.max(0.0) * scale; 4]))
}

pub fn content_radii(decor: &Decor, w: &Window, screen: Rect, scale: f32) -> [f32; 4] {
    if w.rect.is_empty() || decor.cfg.rounding <= 0.0 {
        return [0.0; 4];
    }
    let maxed = is_maxed(w, screen);
    if maxed {
        // Maximized with a gap: no frame, the window itself is round (an
        // app drawing its own frame draws square corners when maximized,
        // so it is cut too).
        let r = if decor.rounds_maxed(w) { decor.cfg.rounding * scale } else { 0.0 };
        return if decor.max_bars && !w.fullscreen { [0.0, 0.0, r, r] } else { [r; 4] };
    }
    if w.csd {
        return [0.0; 4];
    }
    let ro = decor.cfg.rounding * scale;
    if !(decor.cfg.live() && decoratable(w)) {
        return [ro; 4];
    }
    let f = decor.frame_of(w, screen, scale);
    let inner = (ro - f.b).max(0.0);
    if edge_to_edge(w) && f.bar {
        // Cut by the frame's own shape (`sheet_clip`).
        return [0.0, 0.0, inner, inner];
    }
    [inner; 4]
}

pub fn paint(
    decor: &Decor,
    wm: &Wm,
    screen: Rect,
    theme: &Theme,
    text: &mut TextEngine,
    quads: &mut Vec<TextQuad>,
    scene: &mut Scene,
    scale: f32,
) {
    if !decor.cfg.live() { return; }
    let items = layout_items(decor, wm, screen, scale);
    if items.is_empty() { return; }
    let focus = wm.focused();

    for it in &items {
        // A window being deformed (jelly, genie) draws its own frame.
        if decor.warped.contains(&it.id) {
            continue;
        }
        paint_item(decor, it, focus == Some(it.id), screen, theme, text, quads, scene, scale);
    }
    paint_snap_preview(decor, scene, theme, scale);
}

/// Gap around a snapped window's frame, logical px.
const SNAP_GAP: f32 = 4.0;

/// `btn_fx` key of the compact bar's drag handle.
const HANDLE_FX: u8 = 254;

/// How far a title blurs as it melts into the compact handle.
pub const TITLE_MAX_BLUR: u8 = 10;

/// The frame shadow's reach (`paint_item`): blur and its downward offset.
const SHADOW_BLUR: f32 = 30.0;
const SHADOW_DY: f32 = 6.0;

/// A window's frame shadow, for the compositor to draw under it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowShadow {
    pub rect: Rect,
    pub radius: f32,
    pub dy: f32,
    pub blur: f32,
    pub alpha: f32,
    /// Corner exponent.
    pub smooth: f32,
}

/// The shadow `paint_item` would paint for `w` (None: off, or no frame).
pub fn window_shadow(decor: &Decor, w: &Window, screen: Rect, theme: &Theme, focused: bool, scale: f32) -> Option<WindowShadow> {
    if !decor.cfg.frame_shadow || !decor.cfg.live() || !decoratable(w) || w.fullscreen {
        return None;
    }
    let f = decor.frame_of(w, screen, scale);
    if !(f.b > 0.0 || f.bar) {
        return None;
    }
    Some(WindowShadow {
        rect: Rect::new(f.ox, f.oy, f.ow, f.oh),
        radius: outer_radius(decor, scale),
        dy: SHADOW_DY * scale,
        blur: SHADOW_BLUR * scale,
        alpha: if focused { 0.34 } else { 0.22 },
        smooth: theme.fx.squircle,
    })
}

/// How far a window's frame shadow reaches past its frame (0: none). A
/// window drawn as a picture (moving, opening) needs that much room, or its
/// shadow is cut off at the frame.
pub fn shadow_pad(decor: &Decor, w: &Window, screen: Rect, scale: f32) -> f32 {
    // The accent border stands outside the frame as well.
    let accent = (decor.cfg.accent_border * scale).ceil() + 1.0;
    let accent = if decor.cfg.accent_border > 0.0 && decoratable(w) { accent } else { 0.0 };
    if !decor.cfg.frame_shadow || !decor.cfg.live() || !decoratable(w) {
        return accent;
    }
    let f = decor.frame_of(w, screen, scale);
    if f.b > 0.0 || f.bar {
        accent.max((SHADOW_BLUR + SHADOW_DY) * scale)
    } else {
        accent
    }
}

/// One window's frame and title bar on its own (a window drawn into a
/// picture to be deformed), as if nothing covered it, with the frame as a
/// plain tint (no glass behind a moving picture). Its frame rect.
#[allow(clippy::too_many_arguments)]
pub fn paint_one(
    decor: &Decor,
    wm: &Wm,
    id: WindowId,
    screen: Rect,
    theme: &Theme,
    text: &mut TextEngine,
    quads: &mut Vec<TextQuad>,
    scene: &mut Scene,
    scale: f32,
    backdrops: bool,
) -> Option<Rect> {
    let w = wm.window(id)?;
    if !decoratable(w) {
        return Some(w.rect);
    }
    let f = decor.frame_of(w, screen, scale);
    let r = Rect::new(f.ox, f.oy, f.ow, f.oh);
    if !decor.cfg.live() || !(f.bar || f.b > 0.0) {
        return Some(w.rect);
    }
    let it = PaintItem { id, w: w.clone(), f, pieces: vec![r], picture: true };
    let mut plain = theme.clone();
    // With the window glass drawn under the picture too, only the bar's
    // content: the frame then looks exactly as when still.
    plain.window_backdrops = backdrops;
    let big = Rect::new(r.x - 1.0e4, r.y - 1.0e4, r.w + 2.0e4, r.h + 2.0e4);
    paint_item(decor, &it, wm.focused() == Some(id), big, &plain, text, quads, scene, scale);
    Some(r)
}

#[allow(clippy::too_many_arguments)]
fn paint_item(
    decor: &Decor,
    it: &PaintItem,
    focused: bool,
    screen: Rect,
    theme: &Theme,
    text: &mut TextEngine,
    quads: &mut Vec<TextQuad>,
    scene: &mut Scene,
    scale: f32,
) {
    let (f, hole) = if it.picture { (it.f.clone(), it.w.rect) } else { decor.settle(&it.w, it.f.clone()) };
    let f = &f;
    // Without blur behind windows (switched off, or a rotated output) the
    // frame is a plain tint: as much of it as the glass sliders give the
    // blurred panels, so both look the same density.
    let fill_base = theme.roles.container.with_alpha(theme.glass_coverage());
    let fill = if focused {
        fill_base
    } else {
        let mut c = fill_base;
        // Ring must read against the wallpaper: nudge focused fill
        // toward the container tone so a framed window is visible.
        if focused {
            c = c.mix(theme.roles.container_high, 0.35);
        }
        if decor.cfg.dim_inactive {
            let k = 1.0 - decor.cfg.dim_strength;
            c = leafy_core::Color::rgba(((c.r as f32) * k) as u8, ((c.g as f32) * k) as u8, ((c.b as f32) * k) as u8, c.a);
        }
        let a = (c.a as f32 / 255.0) * decor.cfg.inact_opacity;
        c.with_alpha(a)
    };
    // One soft shadow under the whole frame (Glitter `Shadow` on the
    // window), not the old four concentric square rings that showed a
    // hard staircase around every title bar.
    if decor.cfg.frame_shadow && (f.b > 0.0 || f.bar) && (it.picture || !decor.compositor_shadows) {
        let blur = SHADOW_BLUR * scale;
        let alpha = if focused { 0.34 } else { 0.22 };
        scene.push_shadow_off(
            Rect::new(f.ox, f.oy, f.ow, f.oh),
            SHADOW_DY * scale,
            outer_radius(decor, scale),
            leafy_core::Color::BLACK.with_alpha(alpha),
            blur,
        );
    }
    // ring: outer rounded rect minus inner window hole, decomposed into rects
    let outer = Rect::new(f.ox, f.oy, f.ow, f.oh);
    // Glitter rounds the window itself (`decoration.rounding`, 18), so the
    // frame's outer silhouette uses that radius, not rounding + border.
    let ro = outer_radius(decor, scale);
    let frame_glass = theme.panel_glass(theme.roles.container, if focused { 0.96 } else { 0.84 });
    if !theme.window_backdrops {
        let radii = content_radii(decor, &it.w, screen, scale);
        // An opaque frame can reach a hair under the client's soft edge.
        let i = if theme.glass_coverage() > 0.99 && f.b > 1.0 { 0.75 * scale } else { 0.0 };
        let hole = Rect::new(hole.x + i, hole.y + i, hole.w - 2.0 * i, hole.h - 2.0 * i);
        paint_ring_rounded(scene, outer, hole, ro, f.top, radii, fill, Some(frame_glass));
        if let Some((color, a)) = accent_of(decor, &it.w, screen, theme, focused, scale) {
            let wide = Rect::new(outer.x - a, outer.y - a, outer.w + a * 2.0, outer.h + a * 2.0);
            scene.push_ring_corners(wide, leafy_render::Corners::uniform(ro + a), outer, leafy_render::Corners::uniform(ro), color);
        }
    }
    // With the frames drawn by the compositor in stacking order, a lower
    // window's title and buttons must not show through an upper window.
    let shown = |r: Rect| !theme.window_backdrops || it.pieces.iter().any(|p| p.x <= r.x + 0.5 && p.y <= r.y + 0.5 && p.right() >= r.right() - 0.5 && p.bottom() >= r.bottom() - 0.5);

    // Title bar content. `mix` runs 1 (full bar) → 0 (compact handle):
    // on the way the title blurs, shrinks and melts into the handle, which
    // condenses out of it; the buttons fade first.
    if f.bar {
        let bar_rect = Rect::new(f.ox, f.oy, f.ow, f.top);
        let m = f.mix.clamp(0.0, 1.0);
        let smooth = |a: f32, b: f32, x: f32| {
            let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        };
        let title_alpha = smooth(0.12, 0.8, m);
        let handle_alpha = 1.0 - smooth(0.08, 0.55, m);
        let buttons_alpha = smooth(0.5, 1.0, m);
        let span = decor.buttons_span(scale);
        let tx = f.ox + span + 8.0 * scale;
        let tw = (f.ow - 2.0 * (span + 8.0 * scale)).max(0.0);
        let title = if !it.w.title.is_empty() { it.w.title.as_str() } else { it.w.app_id.as_str() };
        let pxsz = 13.0 * scale;
        let cx = f.ox + f.ow * 0.5;
        let cy = bar_rect.y + bar_rect.h * 0.5;
        let mut title_w = 0.0;
        if title_alpha > 0.004 && !title.is_empty() && tw > 10.0 && shown(Rect::new(tx, bar_rect.y, tw, bar_rect.h)) {
            let start = scene.cmds.len();
            quads.clear();
            // Fit first, then centre: dropping whole glyphs after layout
            // cut words mid-letter ("LeafyUI — termina.").
            let fitted = fit_title(text, title, pxsz, tw);
            let wtxt = text.measure(&fitted, 1, pxsz).min(tw);
            title_w = wtxt;
            let baseline = cy + pxsz * 0.375;
            let tx0 = tx + (tw - wtxt) * 0.5;
            let color = if focused { theme.roles.on_surface } else { soft(theme.roles.on_surface, 0.62) };
            let blur = ((1.0 - m) * 1.4 * crate::decor::TITLE_MAX_BLUR as f32).round().min(crate::decor::TITLE_MAX_BLUR as f32) as u8;
            if blur > 0 {
                let _ = text.layout_blurred(&fitted, 1, pxsz, tx0, baseline, color, blur, quads);
            } else {
                let _ = text.layout(&fitted, 1, pxsz, tx0, baseline, color, quads);
            }
            // The fitted string already fits `tw`; clipping quads again
            // dropped the final glyph at fractional edges.
            scene.push_text(quads, None);
            let k = 1.0 - smooth(0.0, 1.0, 1.0 - m) * 0.45;
            scene.transform_from(start, (cx, cy), k, 0.0, 0.0);
            if title_alpha < 0.999 {
                scene.fade_from(start, title_alpha);
            }
        }
        if handle_alpha > 0.004 {
            // The handle condenses out of the title's width.
            // Hover: a springy stretch, brighter, a little thicker.
            let (hs, hm) = decor.button_fx(it.id, HANDLE_FX);
            let target_w = 44.0 * scale * hs;
            let from_w = if title_w > 0.0 { (title_w * 0.55).max(target_w) } else { target_w };
            let hw = from_w + (target_w - from_w) * smooth(0.0, 0.6, 1.0 - m);
            let hh = (4.0 + 1.5 * hm) * scale;
            let hx = cx - hw * 0.5;
            let hy = cy - hh * 0.5;
            let rest = if focused { 0.4 } else { 0.22 };
            let col = soft(theme.roles.on_surface, (rest + (0.75 - rest) * hm) * handle_alpha);
            if shown(Rect::new(hx, hy, hw, hh)) {
                scene.push_solid(Rect::new(hx, hy, hw, hh), hh * 0.5, col);
            }
        }
        if buttons_alpha > 0.004 {
            let start = scene.cmds.len();
            for b in decor.buttons(f, scale) {
                if shown(Rect::new(f.ox + b.x, f.oy + b.y, b.w, b.h)) {
                    paint_button(scene, text, quads, f, &b, focused, decor, theme, it.id, scale);
                }
            }
            if buttons_alpha < 0.999 {
                scene.fade_from(start, buttons_alpha);
            }
        }
    }
    let _ = it; // keep pieces conceptually for occlusion; paint used frame math
}

/// See `Decor::preview`: x, y, w, h.
#[derive(Clone, Copy, Debug)]
struct Preview {
    at: [f32; 4],
    vel: [f32; 4],
    a: f32,
}

/// Spring four numbers toward `to`, in small steps. `true` while they move;
/// at rest they are exactly `to`.
pub fn settle(at: &mut [f32; 4], vel: &mut [f32; 4], to: [f32; 4], stiffness: f32, damping: f32, dt: f32) -> bool {
    let c = 2.0 * damping * stiffness.sqrt();
    let mut left = dt;
    while left > 0.0 {
        let h = left.min(0.004);
        left -= h;
        for i in 0..4 {
            vel[i] += (stiffness * (to[i] - at[i]) - c * vel[i]) * h;
            at[i] += vel[i] * h;
        }
    }
    if (0..4).all(|i| (at[i] - to[i]).abs() < 0.4 && vel[i].abs() < 8.0) {
        *at = to;
        *vel = [0.0; 4];
        return false;
    }
    true
}

/// Where the window will go, while it is dragged to an edge.
fn paint_snap_preview(decor: &Decor, scene: &mut Scene, theme: &Theme, scale: f32) {
    let (r, a) = match (decor.preview, decor.snap_preview) {
        (Some(p), _) => (Rect::new(p.at[0], p.at[1], p.at[2].max(1.0), p.at[3].max(1.0)), p.a),
        (None, Some(r)) => (r, 1.0),
        _ => return,
    };
    let radius = theme.panel_radius() * scale;
    let edge = 2.0 * scale;
    scene.push_solid(r, radius, theme.roles.primary.with_alpha(0.22 * a));
    let hole = Rect::new(r.x + edge, r.y + edge, (r.w - edge * 2.0).max(1.0), (r.h - edge * 2.0).max(1.0));
    scene.push_ring_corners(r, Corners::uniform(radius), hole, Corners::uniform((radius - edge).max(0.0)), theme.roles.primary.with_alpha(0.75 * a));
}

fn paint_ring_rounded(scene: &mut Scene, outer: Rect, hole: Rect, ro: f32, top: f32, radii: [f32; 4], fill: leafy_core::Color, glass: Option<Glass>) {
    let ro = ro.min(outer.w * 0.5).min(outer.h * 0.5).max(0.0);
    let hole_c = Corners { tl: radii[0], tr: radii[1], br: radii[2], bl: radii[3] };
    // No title bar over the client (or one lower than the corner, like the
    // compact handle; a smooth corner is longer than its radius): one ring
    // all round.
    if top <= (hole.x - outer.x) + 0.5 || top < leafy_render::software::smooth_corner(ro, outer.w.min(outer.h) * 0.5, scene.squircle).0 {
        scene.push_ring_corners(outer, Corners::uniform(ro), hole, hole_c, fill);
        return;
    }
    // Bands between the outer frame and the window hole. The top band owns
    // both top corners (title bar height is larger than the radius in every
    // shipped config); the flat bands stay square so nothing is double-drawn.
    let top_h = top.max(0.0).min(outer.h);
    if top_h > 0.0 {
        let corners = Corners { tl: ro, tr: ro, br: 0.0, bl: 0.0 };
        let band = Rect::new(outer.x, outer.y, outer.w, top_h);
        // The title bar is the only band with real area: give it the blurred
        // backdrop so windows read as frosted glass, not flat paint.
        match glass {
            Some(g) => scene.push_glass_corners(band, corners, g),
            None => scene.push_solid_corners(band, corners, fill),
        }
    }
    // Left, right and bottom bands as ONE ring with rounded outer corners, so
    // the silhouette is a true rounded rectangle whatever the border width.
    let mid_y = outer.y + top_h;
    let h = (outer.bottom() - mid_y).max(0.0);
    if h > 0.0 {
        let c = Corners { tl: 0.0, tr: 0.0, br: ro, bl: ro };
        let side = Corners { tl: 0.0, tr: 0.0, ..hole_c };
        scene.push_ring_corners(Rect::new(outer.x, mid_y, outer.w, h), c, hole, side, fill);
    }
    // The client's rounded top corners under the title bar: the slivers
    // between the bar and the corner arcs.
    for (r, left) in [(radii[0], true), (radii[1], false)] {
        if r <= 0.25 {
            continue;
        }
        let x = if left { hole.x } else { hole.right() - r };
        let sliver = Rect::new(x, hole.y, r, r);
        let arc_box = Rect::new(if left { hole.x } else { hole.right() - 2.0 * r }, hole.y, 2.0 * r, 2.0 * r);
        let arc = if left { Corners { tl: r, ..Corners::uniform(0.0) } } else { Corners { tr: r, ..Corners::uniform(0.0) } };
        scene.push_ring_corners(sliver, Corners::uniform(0.0), arc_box, arc, fill);
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_button(
    scene: &mut Scene,
    text: &mut TextEngine,
    quads: &mut Vec<TextQuad>,
    f: &Frame,
    b: &Btn,
    focused: bool,
    decor: &Decor,
    theme: &Theme,
    win_id: WindowId,
    scale: f32,
) {
    let hovered = decor.hover.map_or(false, |h| h.id == win_id && h.zone == Zone::Btn && h.btn == b.k);
    let dots = decor.cfg.style != "icons";
    let hover_glyph = decor.cfg.style == "dotsx";
    let bx = f.ox + b.x;
    let by = f.oy + b.y;
    let rect = Rect::new(bx, by, b.w, b.h);
    // Spring scale about the centre and a colour mix (`tick_buttons`).
    let (sc, hm) = decor.button_fx(win_id, b.k);
    let (rw, rh) = (b.w * sc, b.h * sc);
    let rrect = Rect::new(bx + (b.w - rw) * 0.5, by + (b.h - rh) * 0.5, rw, rh);

    let hover_col = match b.k {
        0 => mix(theme.roles.primary, theme.roles.error, 0.6),
        2 => mix(theme.roles.primary, theme.roles.on_surface, 0.55),
        _ => theme.roles.primary,
    };
    let rest_col = if focused { theme.roles.primary } else { mix(theme.roles.primary, theme.roles.surface, 0.5) };
    let dot_col = mix(rest_col, hover_col, hm);
    let red_tile = !dots && b.k == 0;
    let glyph_rest = if focused { theme.roles.on_surface } else { soft(theme.roles.on_surface, 0.6) };
    let glyph_col = if dots { theme.roles.on_primary } else if red_tile { mix(glyph_rest, leafy_core::Color::WHITE, hm) } else { glyph_rest };

    let bg = if dots {
        dot_col
    } else if red_tile {
        soft(theme.roles.error, 0.9 * hm)
    } else {
        soft(theme.roles.on_surface, 0.11 * hm)
    };
    let radius = if dots { rrect.w * 0.5 } else { theme.r(8.0 * scale) };
    if bg.a > 0 { scene.push_solid(rrect, radius, bg); }

    // glyph
    let show_glyph = if dots { (hovered || hm > 0.3) && hover_glyph } else { true };
    if show_glyph {
        let gs = if dots { 7.0 * scale } else { 10.0 * scale };
        let lw = if dots { 1.6 * scale } else { 1.5 * scale };
        let cx = rect.x + rect.w * 0.5;
        let cy = rect.y + rect.h * 0.5;
        match b.k {
            0 => { // close X: two dot diagonals (no rotation primitive in Scene,
                // and no text glyph — matches the dotted-stroke icon style).
                let half = gs * 0.5;
                let steps = 5;
                for i in 0..steps {
                    let t = if steps > 1 { i as f32 / (steps - 1) as f32 } else { 0.5 };
                    let dx = -half + 2.0 * half * t;
                    let dy = -half + 2.0 * half * t;
                    let d = lw * 1.4;
                    scene.push_solid(Rect::new(cx + dx - d * 0.5, cy + dy - d * 0.5, d, d), d * 0.5, glyph_col);
                    scene.push_solid(Rect::new(cx + dx - d * 0.5, cy - dy - d * 0.5, d, d), d * 0.5, glyph_col);
                }
            }
            1 => { // max square
                let s = gs;
                let x0 = cx - s*0.5; let y0 = cy - s*0.5;
                // 4 edges
                scene.push_solid(Rect::new(x0, y0, s, lw), 0.0, glyph_col);
                scene.push_solid(Rect::new(x0, y0 + s - lw, s, lw), 0.0, glyph_col);
                scene.push_solid(Rect::new(x0, y0, lw, s), 0.0, glyph_col);
                scene.push_solid(Rect::new(x0 + s - lw, y0, lw, s), 0.0, glyph_col);
            }
            2 => { // min line
                scene.push_solid(Rect::new(cx - gs*0.5, cy - lw*0.5, gs, lw), lw*0.5, glyph_col);
            }
            _ => {}
        }
    }
    let _ = quads;
    let _ = text;
}

fn mix(a: leafy_core::Color, b: leafy_core::Color, t: f32) -> leafy_core::Color { a.mix(b, t) }

/// Truncate `value` with an ellipsis until it fits `max_width` at `px`.
fn fit_title(text: &TextEngine, value: &str, px: f32, max_width: f32) -> String {
    if text.measure(value, 1, px) <= max_width {
        return value.to_string();
    }
    let mut best = String::new();
    for ch in value.chars() {
        let candidate = format!("{best}{ch}...");
        if text.measure(&candidate, 1, px) > max_width {
            break;
        }
        best.push(ch);
    }
    if best.is_empty() { "...".to_string() } else { format!("{best}...") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use leafy_core::layout::Rect;
    use leafy_core::state::Wm;

    fn screen() -> Rect { Rect::new(0.0,0.0,1600.0,900.0) }

    #[test]
    fn a_window_snapped_to_a_half_fits_its_frame_in_it_and_gets_its_size_back() {
        let mut decor = Decor::new(DecorConfig { autohide: false, ..Default::default() });
        decor.top_reserved = 40.0;
        let mut wm = Wm::new(1);
        let id = wm.open("app", "t");
        wm.set_rect(id, Rect::new(500.0, 300.0, 600.0, 400.0));
        decor.tick_frames(&wm, screen(), 1.0, 0.016, true);
        let f = decor.frame_of(wm.window(id).unwrap(), screen(), 1.0);
        let t = Instant::now();
        // Grab the title bar and drop it on the left edge.
        let (gx, gy) = (f.ox + f.ow * 0.5, f.oy + f.top * 0.5);
        decor.pointer_press(&mut wm, screen(), gx, gy, 1.0, t);
        decor.pointer_move(&mut wm, screen(), gx - 40.0, gy, 1.0);
        decor.pointer_move(&mut wm, screen(), 2.0, 450.0, 1.0);
        assert!(decor.snap_preview.is_some());
        decor.pointer_release(&mut wm, screen(), 2.0, 450.0, 1.0, t + Duration::from_millis(400));
        let w = wm.window(id).unwrap().clone();
        decor.tick_frames(&wm, screen(), 1.0, 1.0, true);
        let f = decor.frame_target(&w, screen(), 1.0);
        // The whole frame is inside the left half, under the bar.
        assert!(f.ox >= 0.0 && f.oy >= 40.0, "{f:?}");
        assert!(f.ox + f.ow <= 800.0 + 0.5 && f.oy + f.oh <= 900.0 + 0.5, "{f:?}");
        assert!(f.ow > 780.0 && f.oh > 840.0, "fills the half: {f:?}");
        // Dragged out again: the size from before.
        let (gx, gy) = (f.ox + f.ow * 0.5, f.oy + f.top * 0.5);
        decor.pointer_press(&mut wm, screen(), gx, gy, 1.0, t + Duration::from_secs(2));
        decor.pointer_move(&mut wm, screen(), gx + 60.0, gy + 60.0, 1.0);
        let r = wm.window(id).unwrap().rect;
        assert_eq!((r.w, r.h), (600.0, 400.0));
        assert!(r.x < gx + 60.0 && r.right() > gx + 60.0, "still under the pointer: {r:?}");
        decor.pointer_release(&mut wm, screen(), gx + 60.0, gy + 60.0, 1.0, t + Duration::from_secs(3));
    }

    #[test]
    fn a_snapped_window_resized_by_its_edge_is_an_ordinary_one_again() {
        let mut decor = Decor::new(DecorConfig { autohide: true, ..Default::default() });
        decor.top_reserved = 40.0;
        let mut wm = Wm::new(1);
        let id = wm.open("app", "t");
        wm.set_rect(id, Rect::new(8.0, 48.0, 780.0, 840.0));
        decor.snapped.push(id);
        decor.snap_restore.push((id, 600.0, 400.0));
        decor.tick_frames(&wm, screen(), 1.0, 1.0, true);
        let t = Instant::now();
        let (x, y) = (789.0, 450.0);
        assert_eq!(decor.resize_zone(&wm, screen(), x, y, 1.0), Some(Zone::R));
        decor.pointer_press(&mut wm, screen(), x, y, 1.0, t);
        decor.pointer_move(&mut wm, screen(), x - 40.0, y, 1.0);
        decor.pointer_move(&mut wm, screen(), x - 200.0, y, 1.0);
        decor.pointer_release(&mut wm, screen(), x - 200.0, y, 1.0, t + Duration::from_millis(400));
        assert!(decor.snapped.is_empty() && decor.snap_restore.is_empty());
        let w = wm.window(id).unwrap().clone();
        assert!((w.rect.w - 580.0).abs() < 1.0, "{:?}", w.rect);
        decor.tick_frames(&wm, screen(), 1.0, 1.0, true);
        let f = decor.frame_target(&w, screen(), 1.0);
        assert!(f.top > 20.0 && f.oy >= 40.0, "its title bar is back, under the top bar: {f:?}");
    }

    #[test]
    fn a_window_dragged_by_its_compact_handle_keeps_it_under_the_finger_up_to_the_top_bar() {
        let mut cfg = DecorConfig::default();
        cfg.compact = 1;
        let mut decor = Decor::new(cfg);
        decor.top_reserved = 40.0;
        let mut wm = Wm::new(1);
        let id = wm.open("app", "t");
        wm.set_rect(id, Rect::new(500.0, 300.0, 600.0, 400.0));
        let scale = 2.0;
        decor.tick_frames(&wm, screen(), scale, 0.016, true);
        let f = decor.frame_of(wm.window(id).unwrap(), screen(), scale);
        let t0 = Instant::now();
        let (gx, gy) = (f.ox + f.ow * 0.5, f.oy + f.top * 0.5);
        decor.pointer_move(&mut wm, screen(), gx, gy, scale);
        decor.pointer_press(&mut wm, screen(), gx, gy, scale, t0);
        // Up past the top of the screen and around.
        for i in 0..240 {
            let k = i as f32 / 240.0;
            let (x, y) = (gx + (k * 6.0).sin() * 300.0, gy - k * 400.0);
            decor.pointer_move(&mut wm, screen(), x, y, scale);
            decor.tick(t0 + Duration::from_millis(16 * i as u64));
            decor.tick_frames(&wm, screen(), scale, 0.016, true);
            let w = wm.window(id).unwrap().clone();
            let f = decor.frame_of(&w, screen(), scale);
            assert!(f.bar && (f.top - f.b - 16.0 * scale).abs() < 0.6 || f.top >= 16.0 * scale, "step {i}: the bar stays: {f:?}");
            assert!(f.oy >= 40.0 - 0.5, "step {i}: under the shell's bar: {f:?}");
        }
        decor.pointer_release(&mut wm, screen(), gx, gy - 400.0, scale, t0 + Duration::from_secs(5));
    }

    #[test]
    fn hovering_where_the_buttons_were_opens_a_compact_bar_and_the_handle_springs() {
        let mut cfg = DecorConfig::default();
        cfg.compact = 1;
        let mut decor = Decor::new(cfg);
        let mut wm = Wm::new(1);
        let id = wm.open("app", "t");
        wm.set_rect(id, Rect::new(100.0, 100.0, 400.0, 300.0));
        decor.tick_frames(&wm, screen(), 1.0, 0.016, true);
        let f = decor.frame_of(wm.window(id).unwrap(), screen(), 1.0);
        assert!(f.comp);
        // Middle of the thin bar, over the handle: it grows.
        decor.pointer_move(&mut wm, screen(), f.ox + f.ow * 0.5, f.oy + f.top * 0.6, 1.0);
        for _ in 0..4 {
            decor.tick_frames(&wm, screen(), 1.0, 0.016, true);
        }
        assert!(decor.button_fx(id, HANDLE_FX).0 > 1.05, "the handle stretches under the pointer");
        // Left part, where the buttons sit when open: the bar opens.
        decor.pointer_move(&mut wm, screen(), f.ox + 30.0, f.oy + f.top * 0.6, 1.0);
        assert_eq!(decor.exp_addr, Some(id));
        for _ in 0..60 {
            decor.tick_frames(&wm, screen(), 1.0, 0.016, true);
        }
        assert!(!decor.frame_of(wm.window(id).unwrap(), screen(), 1.0).comp);
        decor.clear_hover();
        assert!(decor.hover.is_none());
    }

    #[test]
    fn the_title_bar_grows_and_hides_smoothly() {
        let mut cfg = DecorConfig::default();
        cfg.compact = 1;
        cfg.autohide = true;
        let mut decor = Decor::new(cfg);
        let mut wm = Wm::new(1);
        let id = wm.open("app", "t");
        wm.set_rect(id, Rect::new(100.0, 100.0, 400.0, 300.0));
        decor.tick_frames(&wm, screen(), 1.0, 0.016, true);
        assert_eq!(decor.frame_of(wm.window(id).unwrap(), screen(), 1.0).top, 16.0);
        // Hovering the handle expands it: half way after a few frames, then full.
        decor.exp_addr = Some(id);
        for _ in 0..3 {
            decor.tick_frames(&wm, screen(), 1.0, 0.016, true);
        }
        let f = decor.frame_of(wm.window(id).unwrap(), screen(), 1.0);
        assert!(f.top > 17.0 && f.top < 33.0, "mid-way: {}", f.top);
        assert!(f.mix > 0.0 && f.mix < 1.0);
        assert!(decor.frames_moving());
        for _ in 0..60 {
            decor.tick_frames(&wm, screen(), 1.0, 0.016, true);
        }
        let f = decor.frame_of(wm.window(id).unwrap(), screen(), 1.0);
        assert_eq!((f.top, f.comp, f.mix), (34.0, false, 1.0));
        assert!(!decor.frames_moving());
        // Snapped with autohide: the bar slides away instead of vanishing.
        decor.snapped.push(id);
        decor.tick_frames(&wm, screen(), 1.0, 0.016, true);
        let f = decor.frame_of(wm.window(id).unwrap(), screen(), 1.0);
        assert!(f.bar && f.top > 6.0 && f.top < 34.0, "{f:?}");
        for _ in 0..60 {
            decor.tick_frames(&wm, screen(), 1.0, 0.016, true);
        }
        let f = decor.frame_of(wm.window(id).unwrap(), screen(), 1.0);
        assert!(!f.bar && f.top == f.b, "{f:?}");
        // Without animations it switches at once.
        decor.snapped.clear();
        decor.tick_frames(&wm, screen(), 1.0, 0.016, false);
        assert_eq!(decor.frame_of(wm.window(id).unwrap(), screen(), 1.0).top, 34.0);
    }

    #[test]
    fn frame_compact_height_switches() {
        let mut cfg = DecorConfig::default();
        cfg.compact = 1;
        let decor = Decor::new(cfg);
        let mut wm = Wm::new(1);
        let id = wm.open("app","t");
        wm.set_rect(id, Rect::new(100.0,100.0,400.0,300.0));
        let w = wm.window(id).unwrap().clone();
        let f = decor.frame_of(&w, screen(), 1.0);
        assert!(f.comp);
        assert_eq!(f.top, 16.0);
        let mut decor2 = Decor::new(decor.cfg.clone());
        decor2.exp_addr = Some(id);
        let f2 = decor2.frame_of(&w, screen(), 1.0);
        assert!(!f2.comp);
        assert_eq!(f2.top, 34.0);
    }

    #[test]
    fn subtract_removes_occluder() {
        let r = Rect::new(0.0,0.0,100.0,100.0);
        let occ = vec![Rect::new(20.0,20.0,20.0,20.0)];
        let out = subtract(r, &occ);
        assert!(!out.is_empty());
        let area: f32 = out.iter().map(|p| p.w*p.h).sum();
        assert!((area - (10000.0 - 400.0)).abs() < 1.0);
    }

    #[test]
    fn hit_detects_close_button() {
        let mut wm = Wm::new(1);
        let id = wm.open("app","Title");
        wm.set_rect(id, Rect::new(100.0,100.0,400.0,300.0));
        let decor = Decor::new(DecorConfig::default());
        // bar is at y = 100-34 = 66; left side close button starts at pad 14
        let hit = decor.hit_test(&wm, screen(), 100.0 - 6.0 + 14.0 + 7.0, 66.0 + 17.0, 1.0);
        assert!(hit.is_some());
        let h = hit.unwrap();
        assert_eq!(h.id, id);
        assert_eq!(h.zone, Zone::Btn);
        assert_eq!(h.btn, 0);
    }

    #[test]
    fn a_maximized_window_is_round_only_with_the_bars_gap() {
        let mut wm = Wm::new(1);
        let id = wm.open("a", "b");
        wm.set_maximized(id, true, Rect::new(5.0, 48.0, 1590.0, 847.0));
        let mut decor = Decor::new(DecorConfig::default());
        let r = decor.cfg.rounding;
        assert!(r > 0.0);
        let w = wm.window(id).unwrap().clone();
        assert_eq!(content_radii(&decor, &w, screen(), 1.0), [0.0; 4], "no gap: edge to edge, square");
        decor.max_gap = 5.0;
        assert_eq!(content_radii(&decor, &w, screen(), 1.0), [r; 4]);
        // An app with its own frame draws square corners when maximized:
        // it is cut round too.
        let mut csd = w.clone();
        csd.csd = true;
        assert_eq!(content_radii(&decor, &csd, screen(), 1.0), [r; 4]);
        // Full screen stays square.
        let mut full = w.clone();
        full.fullscreen = true;
        assert_eq!(content_radii(&decor, &full, screen(), 1.0), [0.0; 4]);
        // Dropped on the top edge: the bar's gap all round.
        decor.top_reserved = 43.0;
        let a = decor.max_area(screen(), 1.0);
        assert_eq!((a.x, a.right()), (5.0, 1595.0));
        assert_eq!(a.bottom(), 895.0);
    }

    #[test]
    fn maxed_detection_geometry() {
        let mut wm = Wm::new(1);
        let id = wm.open("a","b");
        wm.set_rect(id, Rect::new(0.0,0.0,1600.0,900.0));
        let w = wm.window(id).unwrap();
        assert!(is_maxed(w, screen()));
    }
}
