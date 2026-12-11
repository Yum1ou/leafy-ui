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
pub enum Zone { Btn, T, Tl, Tr, Drag, Exp, Shadow }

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
    last_click: Option<(WindowId, Instant)>,
}

impl Default for Decor {
    fn default() -> Self { Self::new(DecorConfig::default()) }
}

impl Decor {
    pub fn new(cfg: DecorConfig) -> Self {
        Self { cfg, hover: None, pressed_btn: None, drag: None, press: None,
            snap_target: None, snap_preview: None,
            exp_addr: None, closing: None, exp_since: None, top_reserved: 0.0, last_click: None }
    }

    pub fn sync_cfg(&mut self, cfg: DecorConfig) {
        self.cfg = cfg.sanitized();
        if self.cfg.compact == 0 { self.exp_addr = None; self.closing = None; self.exp_since = None; }
    }

    pub fn is_dragging(&self) -> bool { self.drag.as_ref().map_or(false, |d| d.started) }
    pub fn has_press(&self) -> bool { self.press.is_some() }

    pub fn frame_of(&self, w: &Window, screen: Rect, scale: f32) -> Frame {
        let b = (self.cfg.border * scale).round().max(0.0);
        let maxed = is_maxed(w, screen) || w.fullscreen || w.maximized;
        if maxed {
            return Frame { b: 0.0, bar: false, comp: false, top: 0.0, ox: w.rect.x, oy: w.rect.y, ow: w.rect.w, oh: w.rect.h };
        }
        // A window whose top sits inside the shell top-bar reserve would
        // paint its Decor title over the bar. Hide the Decor bar in that
        // zone; the window frame still wraps the sides/bottom. The reserve
        // comes from the bars themselves (Shell sets `top_reserved`), not a
        // magic constant — that constant is why preview9 windows had no
        // title bars at all.
        let _ = screen;
        let collides_top_bar = self.top_reserved > 0.0 && w.rect.y < self.top_reserved - 1.0;
        let bar_h = (self.cfg.bar_h() * scale).round().max(b);
        let bar_c = (self.cfg.bar_c() * scale).round().min(bar_h);
        let compact = self.cfg.compact > 0 && self.exp_addr != Some(w.id) && self.closing != Some(w.id);
        let top_h = if compact { bar_c } else { bar_h };
        // Autohide (QML snapped/maxed): LeafyUI has no snap tag, so only a
        // maximized/fullscreen window loses its bar (handled above). A plain
        // `autohide = true` on a normal window keeps the bar height — the
        // QML only hides snapped/maximized windows, never every window.
        let bar = w.fs() < 2 && top_h > 0.0 && !collides_top_bar;
        let comp = bar && compact;
        let top = if bar { top_h } else { b };
        Frame { b, bar, comp, top, ox: w.rect.x - b, oy: w.rect.y - top, ow: w.rect.w + 2.0 * b, oh: w.rect.h + b + top }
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
        for w in wins.iter().rev() {
            if !decoratable(w) { continue; }
            let f = self.frame_of(w, screen, scale);
            if !f.bar { continue; }
            let lx = px - f.ox;
            let ly = py - f.oy;
            // must be inside top bar band of this frame
            if lx < 0.0 || ly < 0.0 || lx >= f.ow || ly >= f.top { continue; }
            // occlusion: if a higher window covers this point, skip. But we are
            // iterating topmost-first; instead check no later (higher) window rect contains point.
            let mut occluded = false;
            for above in wins.iter().rev() {
                if above.id == w.id { break; }
                if above.rect.contains(px, py) { occluded = true; break; }
            }
            if occluded { continue; }
            for b in self.buttons(&f, scale) {
                if lx >= b.hx && lx < b.hx + b.hw && ly >= b.hy && ly < b.hy + b.hh {
                    return Some(Hit { id: w.id, zone: Zone::Btn, btn: b.k });
                }
            }
            if ly < 5.0 * scale {
                let zone = if lx < 14.0 * scale { Zone::Tl } else if lx >= f.ow - 14.0 * scale { Zone::Tr } else { Zone::T };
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
                self.drag = Some(d.clone());
            }
            self.apply_drag(wm, screen, &d, x, y);
            self.update_snap(wm, screen, &d, x, y, scale);
            return;
        }
        if let Some(p) = self.press.clone() {
            // Only the bar/drag zones may turn into a drag (QML DecorScreen:
            // drag only from the bar strip or the resize edge). Expanding a
            // compact bar (Exp) or the frame shadow never starts a drag.
            let drag_zone = matches!(p.zone, Zone::Drag | Zone::T | Zone::Tl | Zone::Tr);
            if drag_zone && (x - p.x).abs() + (y - p.y).abs() >= DRAG_THRESHOLD * scale {
                if let Some(w) = wm.window(p.id) {
                    self.drag = Some(Drag { id: p.id, mode: p.zone, px: p.x, py: p.y, wx: w.rect.x, wy: w.rect.y, ww: w.rect.w, wh: w.rect.h, started: true, at: Instant::now() });
                    let d = self.drag.clone().unwrap();
                    self.apply_drag(wm, screen, &d, x, y);
                    return;
                }
            }
            return;
        }
        self.hover = self.hit_test(wm, screen, x, y, scale);
        self.update_compact_hover();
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

    fn apply_drag(&self, wm: &mut Wm, screen: Rect, d: &Drag, gx: f32, gy: f32) {
        let Some(w) = wm.window(d.id).cloned() else { return; };
        let dx = gx - d.px;
        let dy = gy - d.py;
        let min_w = 200.0_f32;
        let min_h = 120.0_f32;
        let bar_top_h = if self.cfg.compact > 0 { self.cfg.bar_c() } else { self.cfg.bar_h() };
        let top_limit = screen.y + bar_top_h; // bounds = screen (multi-monitor union not built)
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
            _ => {}
        }
    }

    /// Work area for snapping: the screen minus the shell's top bar, so a
    /// snapped window never hides its title under the clock.
    fn snap_area(&self, screen: Rect, scale: f32) -> Rect {
        let top = self.top_reserved.max(self.cfg.bar_h() * scale).max(0.0);
        Rect::new(screen.x, screen.y + top, screen.w, (screen.h - top).max(1.0))
    }

    /// Pick the snap/maximize target from the pointer and stash its rect for
    /// the preview. Only free-floating windows snap; tiling/scrolling own the
    /// geometry and would overwrite the rect on the next arrange.
    fn update_snap(&mut self, wm: &Wm, screen: Rect, d: &Drag, x: f32, y: f32, scale: f32) {
        if d.mode != Zone::Drag || wm.mode() != WindowMode::Floating {
            self.snap_target = None;
            self.snap_preview = None;
            return;
        }
        let area = self.snap_area(screen, scale);
        self.snap_target = drop_target_at(area, (x, y), 14.0 * scale, 110.0 * scale);
        self.snap_preview = self.snap_target.map(|t| match t {
            DropTarget::Maximize => area,
            DropTarget::Snap(z) => z.rect(area),
        });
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
                if let (Some(target), Some(rect)) = (target, preview) {
                    match target {
                        DropTarget::Maximize => {
                            let area = self.snap_area(screen, scale);
                            let _ = wm.toggle_maximize(d.id, area);
                        }
                        DropTarget::Snap(_) => {
                            let _ = wm.set_rect(d.id, rect);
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
    !excluded && !empty_xtooltip && !w.fullscreen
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
    ys.sort_by(|a,b| a.partial_cmp(b).unwrap());
    ys.dedup();
    let mut rects: Vec<Rect> = Vec::new();
    for s in 0..ys.len().saturating_sub(1) {
        let ya = ys[s]; let yb = ys[s+1];
        if yb <= ya { continue; }
        let mut iv: Vec<(f32,f32)> = Vec::new();
        for q in &o { if q.1 <= ya && q.3 >= yb { iv.push((q.0,q.2)); } }
        iv.sort_by(|a,b| a.0.partial_cmp(&b.0).unwrap());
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
}

pub fn layout_items(decor: &Decor, wm: &Wm, screen: Rect, scale: f32) -> Vec<PaintItem> {
    let mut list: Vec<Window> = wm.windows().iter().filter(|w| visible_for_decor(w, wm.active_workspace())).cloned().collect();
    // keep order (bottom->top as stored); filter to those intersecting screen
    list.retain(|w| {
        let f = if decoratable(w) { decor.frame_of(w, screen, scale) } else { Frame{b:0.0,bar:false,comp:false,top:0.0,ox:w.rect.x,oy:w.rect.y,ow:w.rect.w,oh:w.rect.h} };
        let rr = Rect::new(f.ox, f.oy, f.ow, f.oh);
        inter(rr, screen).is_some()
    });
    let mut occ: Vec<Rect> = Vec::new();
    let mut items: Vec<PaintItem> = Vec::new();
    // iterate top-to-bottom for occlusion accumulation
    for w in list.iter().rev() {
        let f = if decoratable(w) { decor.frame_of(w, screen, scale) } else { Frame{b:0.0,bar:false,comp:false,top:0.0,ox:w.rect.x,oy:w.rect.y,ow:w.rect.w,oh:w.rect.h} };
        let r = Rect::new(f.ox, f.oy, f.ow, f.oh);
        if decoratable(w) && (f.bar || f.b > 0.0) {
            if let Some(area) = inter(r, screen) {
                let mut vis = subtract(area, &occ);
                if vis.len() > MAX_PIECES {
                    vis.sort_by(|a,b| (b.w*b.h).partial_cmp(&(a.w*a.h)).unwrap());
                    vis.truncate(MAX_PIECES);
                }
                if !vis.is_empty() {
                    items.push(PaintItem { id: w.id, w: w.clone(), f, pieces: vis });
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
        let f = &it.f;
        let focused = focus == Some(it.id);
        // Glitter gets its title-bar contrast from a real background blur.
        // Without one, 0.45 alpha left the bar invisible over a dark client;
        // 0.68 keeps the glass tint while the title stays readable.
        let fill_base = theme.glass_color(theme.roles.surface, theme.glass_alpha.max(0.68));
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
        if decor.cfg.frame_shadow && (f.b > 0.0 || f.bar) {
            let blur = 30.0 * scale;
            let alpha = if focused { 0.34 } else { 0.22 };
            scene.push_shadow(
                Rect::new(f.ox, f.oy + 6.0 * scale, f.ow, f.oh),
                (decor.cfg.rounding * scale).max(0.0),
                leafy_core::Color::BLACK.with_alpha(alpha),
                blur,
            );
        }
        // ring: outer rounded rect minus inner window hole, decomposed into rects
        let hole = Rect::new(it.w.rect.x, it.w.rect.y, it.w.rect.w, it.w.rect.h);
        let outer = Rect::new(f.ox, f.oy, f.ow, f.oh);
        // Glitter rounds the window itself (`decoration.rounding`, 18), so the
        // frame's outer silhouette uses that radius, not rounding + border.
        let ro = if decor.cfg.rounding > 0.0 { decor.cfg.rounding * scale } else { 0.0 };
        let frame_glass = theme.panel_glass(
            theme.roles.surface.mix(theme.roles.container_high, 0.25),
            (fill.a as f32 / 255.0).clamp(0.55, 0.9),
        );
        paint_ring_rounded(scene, outer, hole, ro, f.top, f.b, fill, Some(frame_glass), screen);

        // title bar content
        if f.bar {
            let bar_rect = Rect::new(f.ox, f.oy, f.ow, f.top);
            // compact handle
            if f.comp {
                let hw = 44.0 * scale; let hh = 4.0 * scale;
                let hx = f.ox + (f.ow - hw) * 0.5;
                let hy = f.oy + (f.top - hh) * 0.5;
                let col = soft(theme.roles.on_surface, if focused { 0.4 } else { 0.22 });
                scene.push_solid(Rect::new(hx, hy, hw, hh), hh * 0.5, col);
            } else {
                // title centered in remaining space
                let span = decor.buttons_span(scale);
                let tx = f.ox + span + 8.0 * scale;
                let tw = (f.ow - 2.0 * (span + 8.0 * scale)).max(0.0);
                let title = if !it.w.title.is_empty() { it.w.title.as_str() } else { it.w.app_id.as_str() };
                if !title.is_empty() && tw > 10.0 {
                    quads.clear();
                    let pxsz = 13.0 * scale;
                    let tclip = Rect::new(tx, bar_rect.y, tw, bar_rect.h);
                    // Fit first, then centre: dropping whole glyphs after
                    // layout cut words mid-letter ("LeafyUI — termina.").
                    let fitted = fit_title(text, title, pxsz, tw);
                    let wtxt = text.measure(&fitted, 1, pxsz).min(tw);
                    let baseline = bar_rect.y + (bar_rect.h + pxsz * 0.75) * 0.5;
                    let tx0 = tx + (tw - wtxt) * 0.5;
                    let color = if focused { theme.roles.on_surface } else { soft(theme.roles.on_surface, 0.62) };
                    let _ = text.layout(&fitted, 1, pxsz, tx0, baseline, color, quads);
                    // The fitted string already fits `tw`; clipping quads
                    // again dropped the final glyph (and two of the three
                    // ellipsis dots) at fractional edges.
                    scene.push_text(quads, None);
                    let _ = tclip;
                }
                // buttons
                for b in decor.buttons(f, scale) {
                    paint_button(scene, text, quads, f, &b, focused, decor, theme, it.id, scale);
                }
            }
        }
        let _ = it; // keep pieces conceptually for occlusion; paint used frame math
    }
    paint_snap_preview(decor, scene, theme, scale);
}

/// Translucent target rect while a window is dragged to an edge.
fn paint_snap_preview(decor: &Decor, scene: &mut Scene, theme: &Theme, scale: f32) {
    let Some(r) = decor.snap_preview else { return };
    let radius = theme.panel_radius() * scale;
    scene.push_solid(
        Rect::new(r.x - 2.0 * scale, r.y - 2.0 * scale, r.w + 4.0 * scale, r.h + 4.0 * scale),
        radius + 2.0 * scale,
        theme.roles.primary.with_alpha(0.40),
    );
    scene.push_solid(r, radius, theme.roles.primary.with_alpha(0.10));
}

fn paint_ring_rounded(scene: &mut Scene, outer: Rect, hole: Rect, ro: f32, top: f32, b: f32, fill: leafy_core::Color, glass: Option<Glass>, _screen: Rect) {
    let ro = ro.min(outer.w * 0.5).min(outer.h * 0.5).max(0.0);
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
    let bot_y = hole.bottom();
    let bot_h = (outer.bottom() - bot_y).max(0.0);
    let bot_h = bot_h.max(b.max(0.0));
    if bot_h > 0.0 {
        scene.push_solid(Rect::new(outer.x, bot_y, outer.w, bot_h), 0.0, fill);
    }
    let mid_y = outer.y + top_h;
    let mid_h = (bot_y - mid_y).max(0.0);
    let lx = (hole.x - outer.x).max(0.0);
    let rw = (outer.right() - hole.right()).max(0.0);
    if lx > 0.0 && mid_h > 0.0 { scene.push_solid(Rect::new(outer.x, mid_y, lx, mid_h), 0.0, fill); }
    if rw > 0.0 && mid_h > 0.0 { scene.push_solid(Rect::new(hole.right(), mid_y, rw, mid_h), 0.0, fill); }
    // Rounded outer corners at the bottom. The window client underneath is
    // square, so a corner square in the frame colour is exactly what turns
    // the silhouette into Glitter's rounded window (a 6px band is thinner
    // than the 18px radius and could not carry the curve on its own).
    if ro > 0.0 {
        let span = ro.min(outer.h * 0.5);
        let by = outer.bottom() - span;
        scene.push_solid_corners(
            Rect::new(outer.x, by, span, span),
            Corners { tl: 0.0, tr: 0.0, br: 0.0, bl: ro },
            fill,
        );
        scene.push_solid_corners(
            Rect::new(outer.right() - span, by, span, span),
            Corners { tl: 0.0, tr: 0.0, br: ro, bl: 0.0 },
            fill,
        );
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
    let is_pressed_btn = decor.pressed_btn.map_or(false, |(id,k)| id == win_id && k == b.k);
    let dots = decor.cfg.style != "icons";
    let hover_glyph = decor.cfg.style == "dotsx";
    let bx = f.ox + b.x;
    let by = f.oy + b.y;
    let rect = Rect::new(bx, by, b.w, b.h);
    // press scale approximation (no animation): shrink slightly when pressed
    let is_pressed = is_pressed_btn;
    let (rw, rh, rr_off) = if is_pressed { (b.w*0.86, b.h*0.86, (b.w*0.07)) } else if hovered && dots { (b.w*1.14, b.h*1.14, -(b.w*0.07)) } else { (b.w,b.h,0.0) };
    let rrect = Rect::new(bx - rr_off, by - rr_off, rw, rh);

    let hover_col = match b.k {
        0 => mix(theme.roles.primary, theme.roles.error, 0.6),
        2 => mix(theme.roles.primary, theme.roles.on_surface, 0.55),
        _ => theme.roles.primary,
    };
    let dot_col = if !focused && !hovered { mix(theme.roles.primary, theme.roles.surface, 0.5) } else if hovered { hover_col } else { theme.roles.primary };
    let red_tile = !dots && b.k == 0 && hovered;
    let glyph_col = if dots { theme.roles.on_primary } else if red_tile { leafy_core::Color::WHITE } else if focused { theme.roles.on_surface } else { soft(theme.roles.on_surface, 0.6) };

    let bg = if dots {
        dot_col
    } else if red_tile {
        soft(theme.roles.error, 0.9)
    } else if hovered {
        soft(theme.roles.on_surface, 0.11)
    } else {
        leafy_core::Color::TRANSPARENT
    };
    let radius = if dots { rrect.w * 0.5 } else { theme.r(8.0 * scale) };
    if bg.a > 0 { scene.push_solid(rrect, radius, bg); }

    // glyph
    let show_glyph = if dots { hovered && hover_glyph } else { true };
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
    fn maxed_detection_geometry() {
        let mut wm = Wm::new(1);
        let id = wm.open("a","b");
        wm.set_rect(id, Rect::new(0.0,0.0,1600.0,900.0));
        let w = wm.window(id).unwrap();
        assert!(is_maxed(w, screen()));
    }
}
