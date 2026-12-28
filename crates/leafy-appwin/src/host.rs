//! One app in one xdg toplevel: the compositor draws the title bar (server
//! side decorations), so these windows look and behave like every other
//! one — same bar, buttons, dragging, minimise animation, blur behind.
//!
//! Painting is the shell's own `Scene` rasterised on the CPU into a shared
//! memory buffer. The window background is the theme's glass tint with the
//! glass opacity: the compositor blurs what is behind it, as for kitty.
//! The buffer is only redrawn when something changed: an event, a theme
//! change, or an animation (paced by frame callbacks).

use crate::app::{App, Cursor, Cx, Ev, Finger, Fx, Key, Pen, Tip, Ui};
use leafy_core::layout::Rect;
use leafy_core::theme::Theme;
use leafy_render::software::Canvas;
use leafy_render::{Scene, TextEngine, TextQuad};
use smithay_client_toolkit::reexports::calloop::EventLoop;
use smithay_client_toolkit::reexports::calloop_wayland_source::WaylandSource;
use smithay_client_toolkit::reexports::protocols::wp::cursor_shape::v1::client::wp_cursor_shape_device_v1::{Shape, WpCursorShapeDeviceV1};
use smithay_client_toolkit::reexports::protocols::wp::tablet::zv2::client::{
    zwp_tablet_manager_v2::{self, ZwpTabletManagerV2},
    zwp_tablet_pad_group_v2::{self, ZwpTabletPadGroupV2},
    zwp_tablet_pad_ring_v2::{self, ZwpTabletPadRingV2},
    zwp_tablet_pad_strip_v2::{self, ZwpTabletPadStripV2},
    zwp_tablet_pad_v2::{self, ZwpTabletPadV2},
    zwp_tablet_seat_v2::{self, ZwpTabletSeatV2},
    zwp_tablet_tool_v2::{self, ZwpTabletToolV2},
    zwp_tablet_v2::{self, ZwpTabletV2},
};
use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState},
    data_device_manager::{data_device::{DataDevice, DataDeviceHandler}, data_offer::{DataOfferHandler, DragOffer}, data_source::DataSourceHandler, DataDeviceManagerState, WritePipe},
    delegate_compositor, delegate_data_device, delegate_output, delegate_pointer, delegate_registry, delegate_seat, delegate_shm, delegate_xdg_shell,
    delegate_xdg_window,
    output::{OutputHandler, OutputState},
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        pointer::{cursor_shape::CursorShapeManager, PointerEvent, PointerEventKind, PointerHandler},
        Capability, SeatHandler, SeatState,
    },
    shell::{
        xdg::{
            window::{Window, WindowConfigure, WindowDecorations, WindowHandler},
            XdgShell,
        },
        WaylandSurface,
    },
    shm::{
        slot::{Buffer, SlotPool},
        Shm, ShmHandler,
    },
};
use std::time::{Duration, Instant, SystemTime};
use wayland_client::{
    globals::registry_queue_init,
    protocol::{wl_keyboard, wl_output, wl_pointer, wl_seat, wl_shm, wl_surface, wl_touch},
    Connection, Dispatch, QueueHandle, WEnum,
};
use xkbcommon::xkb;

/// The theme the shell would use now (same config, same wallpaper seed).
pub struct Look {
    pub theme: Theme,
    pub ui_scale: f32,
    /// Window frame settings, so the background matches the frame.
    pub decor: leafy_core::config::DecorConfig,
    /// Content stretches past its end (`[input] bounce`).
    pub bounce: bool,
    config_stamp: Option<SystemTime>,
    light: bool,
}

impl Look {
    fn load() -> Look {
        let path = leafy_core::paths::config_file();
        let config = leafy_core::config::Config::load(&path).unwrap_or_default();
        leafy_core::i18n::set(leafy_core::i18n::resolve(&config.theme.language));
        leafy_shell::iconfont::set_style(config.theme.icon_style);
        leafy_core::spring::set_motion(config.theme.motion, &config.theme.motion_curve, config.theme.motion_speed);
        leafy_shell::iconfont::set_filled(config.theme.icon_weight);
        leafy_shell::icons::set_pride(&config.theme.pride);
        let light = leafy_shell::shell::auto_light_now();
        let theme = leafy_shell::shell::theme_for(&config, light);
        leafy_shell::iconcache::share_look(leafy_shell::shell::app_icon_look(&config.theme, &theme));
        Look {
            ui_scale: config.theme.ui_scale.clamp(0.5, 3.0),
            theme,
            decor: config.decor.clone(),
            bounce: config.input.bounce && config.theme.animations,
            config_stamp: std::fs::metadata(&path).and_then(|m| m.modified()).ok(),
            light,
        }
    }

    /// Reload when the config file changed or day turned to night.
    fn refresh(&mut self) -> bool {
        let stamp = std::fs::metadata(leafy_core::paths::config_file()).and_then(|m| m.modified()).ok();
        if stamp != self.config_stamp || leafy_shell::shell::auto_light_now() != self.light {
            *self = Look::load();
            return true;
        }
        false
    }
}

struct Keyboard {
    ctx: xkb::Context,
    keymap: Option<xkb::Keymap>,
    state: Option<xkb::State>,
    /// (rate per second, delay ms)
    repeat: (i32, i32),
    held: Option<(u32, Instant)>,
}

pub struct Host {
    registry: RegistryState,
    seat: SeatState,
    outputs: OutputState,
    shm: Shm,
    pool: SlotPool,
    buffer: Option<Buffer>,
    /// The buffer before `buffer` (the compositor may still hold that one)
    /// and what changed since the frame it holds.
    spare: Option<(Buffer, Vec<[i32; 4]>)>,
    window: Window,
    cursor_shapes: Option<CursorShapeManager>,
    cursor_device: Option<WpCursorShapeDeviceV1>,
    pointer: Option<wl_pointer::WlPointer>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    data_manager: Option<DataDeviceManagerState>,
    data_device: Option<DataDevice>,
    /// Where files are being dragged over the window.
    drag_at: (f32, f32),
    touch_dev: Option<wl_touch::WlTouch>,
    /// The finger on the window (one at a time), see `Touch`.
    touch: Option<Touch>,
    /// Fingers on the app's canvas, each as it is.
    raw: Vec<(i32, (f32, f32))>,
    pens: Pens,
    /// The finger left: what it pressed looks pressed until then.
    touch_glow: Option<Instant>,
    /// Scrolling that goes on by itself.
    glide: crate::glide::Glide,
    /// What was asked of the content since the last frame (notches down).
    fed: f32,
    stretch: crate::glide::Stretch,
    kb: Keyboard,
    enter_serial: u32,

    app: Box<dyn App>,
    look: Look,
    text: TextEngine,
    quads: Vec<TextQuad>,
    scene: Scene,
    canvas: Canvas,
    fx: Fx,
    /// Logical size and buffer scale.
    size: (u32, u32),
    buffer_scale: i32,
    configured: bool,
    activated: bool,
    dirty: bool,
    frame_pending: bool,
    last_frame: Instant,
    hover: Option<(f32, f32)>,
    pressed: bool,
    cursor: Cursor,
    exit: bool,
    /// What each command of the last frame looked like, and where.
    prev_sigs: Vec<Sig>,
    /// The length of a frame, evened out: what moves goes by it, not by when
    /// each frame happened to be drawn.
    pace: f32,
    /// Movement drawn last frame, so the time since then counts.
    running: bool,
    /// Part of a pixel the scrolling still owes.
    owed: (f32, f32),
    /// The title last sent (only changes go to the compositor).
    title: String,
    full: bool,
    /// The app's wake fd turned readable: poll now.
    poke: bool,
}

impl Host {
    fn scale(&self) -> f32 {
        self.buffer_scale as f32 * self.look.ui_scale
    }

    /// A finger down at `p` (buffer px). Nothing is pressed yet: it becomes
    /// a tap, a scroll or a press (`touch_motion`, `touch_up`, `touch_hold`).
    fn touch_down(&mut self, id: i32, p: (f32, f32)) {
        if self.touch.is_some() {
            return;
        }
        self.touch = Some(Touch { id, start: p, last: p, at: Instant::now(), mode: TouchMode::Pending });
        if self.glide.moving() {
            // The finger catches moving content: it presses nothing.
            self.glide.stop();
            if let Some(t) = self.touch.as_mut() {
                t.mode = TouchMode::Scroll;
            }
            return;
        }
        self.glide.stop();
        // Seen as pressed at once, as with a mouse; the app hears of it when
        // it is known to be a press.
        self.touch_glow = None;
        self.hover = Some(p);
        self.pressed = true;
        self.dirty = true;
    }

    fn touch_unlit(&mut self) {
        self.touch_glow = None;
        self.hover = None;
        self.pressed = false;
        self.dirty = true;
    }

    fn touch_press(&mut self) {
        let Some(t) = self.touch.as_mut() else { return };
        t.mode = TouchMode::Press;
        let (x, y) = t.start;
        self.pressed = true;
        self.handle(Ev::Move(x, y));
        self.handle(Ev::Down { x, y, button: crate::app::BTN_LEFT });
    }

    fn touch_motion(&mut self, id: i32, p: (f32, f32)) {
        let Some(t) = self.touch else { return };
        if t.id != id {
            return;
        }
        let slop = TOUCH_SLOP * self.scale();
        let (dx, dy) = (p.0 - t.start.0, p.1 - t.start.1);
        let mut mode = t.mode;
        if mode == TouchMode::Pending && dx.hypot(dy) > slop {
            // Sideways: a drag (sliders follow the finger); up or down: the
            // content scrolls and nothing under the finger is pressed.
            if dx.abs() > dy.abs() || self.app.touch_drags() {
                self.touch_press();
                mode = TouchMode::Press;
            } else {
                mode = TouchMode::Scroll;
                self.touch_unlit();
            }
        }
        match mode {
            TouchMode::Press => {
                self.hover = Some(p);
                self.handle(Ev::Move(p.0, p.1));
            }
            TouchMode::Scroll => {
                // Follows the finger 1:1: apps move 48 px per wheel notch.
                let k = 1.0 / (48.0 * self.scale());
                let (sx, sy) = (-(p.0 - t.last.0) * k, -(p.1 - t.last.1) * k);
                if sx != 0.0 || sy != 0.0 {
                    // What was under the finger at first scrolls, wherever
                    // it goes.
                    self.scroll(t.start, sx, sy);
                    self.glide.follow(t.start, sx, sy, Instant::now());
                }
            }
            TouchMode::Pending => {}
        }
        if let Some(t) = self.touch.as_mut() {
            t.last = p;
            t.mode = mode;
        }
    }

    fn touch_up(&mut self, id: i32) {
        let Some(t) = self.touch else { return };
        if t.id != id {
            return;
        }
        if t.mode == TouchMode::Pending {
            // A tap: press and release where the finger was.
            self.touch_press();
        }
        let (x, y) = t.last;
        if t.mode != TouchMode::Scroll {
            self.handle(Ev::Up { x, y, button: crate::app::BTN_LEFT });
            // A quick tap still shows the whole change of shape.
            self.touch_glow = Some((t.at + TOUCH_GLOW).max(Instant::now()));
        }
        if t.mode == TouchMode::Scroll {
            self.glide.let_go(Instant::now());
            self.dirty = true;
        }
        // A finger leaves no hover behind.
        self.handle(Ev::Leave);
        self.touch = None;
    }

    /// Hand a movement to the app in steps it follows exactly (below one
    /// notch: files, gallery and music read a whole one as a wheel's), and
    /// in whole pixels: a picture moved by those is shifted, not painted
    /// again (`Shift`), and its letters stay sharp.
    fn scroll(&mut self, at: (f32, f32), dx: f32, dy: f32) {
        let px = 48.0 * self.scale();
        let whole = |owed: &mut f32, d: f32| {
            *owed += d * px;
            let w = owed.round();
            *owed -= w;
            w / px
        };
        let (dx, dy) = (whole(&mut self.owed.0, dx), whole(&mut self.owed.1, dy));
        if dx == 0.0 && dy == 0.0 {
            return;
        }
        self.fed += dy;
        let n = (dx.abs().max(dy.abs()) / 0.9).ceil().clamp(1.0, 40.0);
        for _ in 0..n as usize {
            self.handle(Ev::Scroll { x: at.0, y: at.1, dx: dx / n, dy: dy / n });
        }
    }

    fn touch_cancel(&mut self) {
        if self.touch.take().is_some() {
            self.touch_unlit();
            self.handle(Ev::Leave);
        }
    }

    /// A finger held still: pressed (long press, or a drag in any
    /// direction after it).
    fn touch_hold(&mut self) {
        if self.touch.is_some_and(|t| t.mode == TouchMode::Pending && t.at.elapsed() >= TOUCH_HOLD) {
            if self.app.holds_menu() {
                let Some(t) = self.touch.as_mut() else { return };
                // The rest of this touch does nothing.
                t.mode = TouchMode::Scroll;
                let (x, y) = t.start;
                self.touch_unlit();
                self.handle(Ev::Move(x, y));
                self.handle(Ev::Down { x, y, button: crate::app::BTN_RIGHT });
                self.handle(Ev::Up { x, y, button: crate::app::BTN_RIGHT });
            } else {
                self.touch_press();
            }
        }
        if self.touch_glow.is_some_and(|t| t <= Instant::now()) {
            self.touch_unlit();
        }
    }

    fn area(&self) -> Rect {
        let s = self.buffer_scale as f32;
        Rect::new(0.0, 0.0, self.size.0 as f32 * s, self.size.1 as f32 * s)
    }

    fn retitle(&mut self) {
        let title = self.app.title();
        if title != self.title {
            self.window.set_title(title.clone());
            self.title = title;
        }
    }

    fn handle(&mut self, ev: Ev) {
        let hovers = matches!(ev, Ev::Move(..) | Ev::Leave | Ev::Down { .. } | Ev::Up { .. });
        self.with_app(hovers, |app, cx, area| app.event(cx, area, &ev));
    }

    fn with_app(&mut self, hovers: bool, act: impl FnOnce(&mut dyn App, &mut Cx, Rect)) {
        let area = self.area();
        let scale = self.scale();
        let (ctrl, shift) = self.kb.state.as_ref().map_or((false, false), |s| {
            (s.mod_name_is_active(xkb::MOD_NAME_CTRL, xkb::STATE_MODS_EFFECTIVE), s.mod_name_is_active(xkb::MOD_NAME_SHIFT, xkb::STATE_MODS_EFFECTIVE))
        });
        let mut cx = Cx { theme: &self.look.theme, text: &mut self.text, scale, repaint: false, close: false, cursor: self.cursor, ctrl, shift };
        act(&mut *self.app, &mut cx, area);
        let (repaint, close, cursor) = (cx.repaint, cx.close, cx.cursor);
        if close {
            self.app.closing();
            self.exit = true;
        }
        // Hover feedback needs a frame on every move over the window.
        if repaint || hovers {
            self.dirty = true;
        }
        if cursor != self.cursor {
            self.cursor = cursor;
            self.apply_cursor();
        }
        if self.app.full() != self.full {
            self.full = !self.full;
            if self.full { self.window.set_fullscreen(None) } else { self.window.unset_fullscreen() }
        }
        self.retitle();
    }

    fn apply_cursor(&self) {
        if let Some(dev) = &self.cursor_device {
            let shape = match self.cursor {
                Cursor::Default => Shape::Default,
                Cursor::Pointer => Shape::Pointer,
                Cursor::Text => Shape::Text,
                Cursor::Grab => Shape::Grab,
                Cursor::Grabbing => Shape::Grabbing,
            };
            dev.set_shape(self.enter_serial, shape);
        }
    }

    fn draw(&mut self, qh: &QueueHandle<Self>) {
        if !self.configured {
            return;
        }
        let now = Instant::now();
        let since = now.saturating_duration_since(self.last_frame).as_secs_f32();
        self.last_frame = now;
        // A frame drawn a little early or late is still shown on the beat of
        // the screen; one after a rest starts from standing.
        if self.running && since > self.pace * 0.4 && since < self.pace * 1.6 {
            self.pace += (since - self.pace) * 0.08;
        }
        let dt = if !self.running || since < self.pace * 1.6 { self.pace } else { since.min(0.05) };
        self.running = self.fx.moving() || self.glide.moving() || self.stretch.moving() || self.app.animating();
        self.fx.tick(dt);
        self.app.tick(dt);
        if self.glide.moving() {
            let (dx, dy) = self.glide.step(dt);
            self.scroll(self.glide.at, dx, dy);
        }

        let s = self.buffer_scale.max(1);
        let (w, h) = (self.size.0 as i32 * s, self.size.1 as i32 * s);
        if w <= 0 || h <= 0 {
            return;
        }
        let area = self.area();
        let scale = self.scale();
        let theme = &self.look.theme;
        self.scene.clear(w as f32, h as f32);
        self.scene.squircle = theme.fx.squircle.max(2.0);
        // The window's own glass: the compositor blurs what is behind it
        // and clips the corners, so this is a plain full fill.
        self.scene.push_solid(area, 0.0, window_fill(theme, &self.look.decor, self.activated));
        let mut ui = Ui {
            theme,
            text: &mut self.text,
            quads: &mut self.quads,
            scene: &mut self.scene,
            scale,
            hover: self.hover,
            pressed: self.pressed,
            fx: &mut self.fx,
        };
        let t_paint = Instant::now();
        self.app.paint(&mut ui, area);
        crate::ui::paint_tip(&mut ui, area);
        let t_sigs = Instant::now();

        // Redraw only what changed since the last frame (a hover is a few
        // hundred pixels, not the whole window).
        let sigs = signatures(&self.scene);
        if std::env::var_os("LEAFY_APP_TIMING").is_some() {
            eprintln!(
                "leafy-app: draw: tick {:?}, scene {:?} ({} cmds), sigs {:?}",
                t_paint - now,
                t_sigs - t_paint,
                self.scene.cmds.len(),
                t_sigs.elapsed()
            );
        }
        let resized = self.canvas.width != w as u32 || self.canvas.height != h as u32;
        if resized {
            self.canvas = Canvas::new(w as u32, h as u32);
        }
        let full = [0, 0, w, h];
        let fresh = resized || self.prev_sigs.is_empty();
        let shift = if fresh { None } else { shifted(&self.prev_sigs, &sigs, w, h) };
        let mut boxes = match &shift {
            _ if fresh => vec![full],
            Some(s) => s.boxes.clone(),
            None => damage(&self.prev_sigs, &sigs, w, h),
        };
        self.prev_sigs = sigs;
        // Past the end the content stretches: the app was asked to scroll
        // and nothing moved, there where it did move before.
        let fed = std::mem::take(&mut self.fed);
        let was = self.stretch.shown();
        if self.look.bounce && fed != 0.0 {
            let held = self.touch.is_some_and(|t| t.mode == TouchMode::Scroll);
            let moved: Vec<_> = shift.iter().map(|s| s.region).chain(boxes.iter().copied()).collect();
            if self.stretch.fed(self.glide.at, fed, &moved, held.then_some(48.0 * scale), self.glide.speed_y(), (w, h)) {
                self.glide.stop();
            }
        }
        self.stretch.tick(dt, self.touch.is_some());
        let stretched = was.or(self.stretch.shown());
        if boxes.is_empty() && shift.is_none() && stretched.is_none() {
            // Nothing visible changed.
            self.dirty = false;
            if self.fx.moving() || self.glide.moving() || self.stretch.moving() || self.app.animating() {
                let surface = self.window.wl_surface();
                surface.frame(qh, surface.clone());
                surface.commit();
                self.frame_pending = true;
            }
            return;
        }
        // Separate changes stay separate boxes (a playing song moves the
        // list's equalizer and the progress wave, far apart); only when they
        // cover half the window is all of it painted.
        let area_of = |b: &[i32; 4]| (b[2] - b[0]) as i64 * (b[3] - b[1]) as i64;
        boxes = if boxes.iter().map(area_of).sum::<i64>() * 2 > w as i64 * h as i64 { vec![full] } else { boxes };
        if let Some(s) = &shift {
            self.canvas.shift(s.region, s.by);
        }
        for b in &boxes {
            if *b == full {
                self.canvas.clear();
                self.canvas.clip = None;
            } else {
                self.canvas.clear_box(*b);
                self.canvas.clip = Some(*b);
            }
            self.canvas.paint(&self.scene, self.text.atlas());
        }
        self.canvas.clip = None;
        if let Some(s) = shift.filter(|_| !boxes.contains(&full)) {
            boxes.push(s.region);
        }
        // The stretched part goes out anew, on its way and when it is over.
        if let Some((region, _)) = stretched {
            if !boxes.contains(&full) {
                boxes.push(region);
            }
        }
        if std::env::var_os("LEAFY_APP_TIMING").is_some() {
            eprintln!("leafy-app: {:?} of {}×{} painted in {:?}", boxes, w, h, now.elapsed());
        }

        // Two buffers take turns. The one committed last holds the last
        // frame: when the compositor has let go of it, only this frame's
        // boxes need copying. When it still holds it, the other one is used
        // with everything it missed since its own frame. (Before, a busy
        // buffer meant a new one and the whole window copied, every frame.)
        let stride = w * 4;
        let fits = |b: &Buffer| b.height() == h && b.stride() == stride;
        if !self.buffer.as_ref().is_some_and(fits) {
            self.buffer = None;
        }
        if !self.spare.as_ref().is_some_and(|(b, _)| fits(b)) {
            self.spare = None;
        }
        let last = self.buffer.take();
        let last_free = last.as_ref().is_some_and(|b| self.pool.canvas(b).is_some());
        let (buffer, copy) = if last_free {
            // `last` holds the previous frame; the spare falls one more behind.
            if let Some((_, debt)) = &mut self.spare {
                owe(debt, &boxes, full);
            }
            (last.expect("checked"), boxes.clone())
        } else {
            let spare_free = self.spare.as_ref().is_some_and(|(b, _)| self.pool.canvas(b).is_some());
            let (buffer, mut copy) = if spare_free {
                let (b, mut debt) = self.spare.take().expect("checked");
                owe(&mut debt, &boxes, full);
                (b, debt)
            } else {
                match self.pool.create_buffer(w, h, stride, wl_shm::Format::Argb8888) {
                    Ok((b, _)) => (b, vec![full]),
                    Err(err) => {
                        eprintln!("leafy-app: buffer: {err}");
                        self.buffer = last;
                        return;
                    }
                }
            };
            // The busy one becomes the spare: it lacks only this frame.
            self.spare = last.map(|b| (b, boxes.clone()));
            if copy.contains(&full) {
                copy = vec![full];
            }
            (buffer, copy)
        };
        let Some(pixels) = self.pool.canvas(&buffer) else {
            self.buffer = Some(buffer);
            return;
        };
        // Straight RGBA → premultiplied ARGB8888 (little endian BGRA).
        let src = &self.canvas.pixels;
        for c in &copy {
            let line = stride as usize;
            let (top, left, right) = (c[1] as usize, c[0] as usize * 4, c[2] as usize * 4);
            leafy_render::software::each_rows(&mut pixels[top * line..c[3] as usize * line], line, |first, rows| {
                for (i, row) in rows.chunks_exact_mut(line).enumerate() {
                    let at = (top + first + i) * line;
                    for (dst, px) in row[left..right].chunks_exact_mut(4).zip(src[at + left..at + right].chunks_exact(4)) {
                        let al = px[3] as u32;
                        dst[0] = by_alpha(px[2], al);
                        dst[1] = by_alpha(px[1], al);
                        dst[2] = by_alpha(px[0], al);
                        dst[3] = al as u8;
                    }
                }
            });
        }
        if let Some((r, k)) = self.stretch.shown() {
            // Pinned at the end it was pulled at, drawn out from there.
            for y in r[1]..r[3] {
                if !copy.iter().any(|c| y >= c[1] && y < c[3] && c[0] <= r[0] && c[2] >= r[2]) {
                    continue;
                }
                let at = if k > 0.0 { r[3] as f32 - (r[3] - y) as f32 / (1.0 + k) } else { r[1] as f32 + (y - r[1]) as f32 / (1.0 - k) };
                let at = at.clamp(r[1] as f32, (r[3] - 1) as f32);
                let (y0, f) = (at as i32, ((at - at.floor()) * 256.0) as u32);
                let y1 = (y0 + 1).min(r[3] - 1);
                let row = |y: i32| ((y * w + r[0]) * 4) as usize..((y * w + r[2]) * 4) as usize;
                for ((dst, up), down) in pixels[row(y)].chunks_exact_mut(4).zip(src[row(y0)].chunks_exact(4)).zip(src[row(y1)].chunks_exact(4)) {
                    let al = [up[3] as u32, down[3] as u32];
                    for (d, c) in [(0, 2), (1, 1), (2, 0)] {
                        dst[d] = ((by_alpha(up[c], al[0]) as u32 * (256 - f) + by_alpha(down[c], al[1]) as u32 * f) >> 8) as u8;
                    }
                    dst[3] = ((al[0] * (256 - f) + al[1] * f) >> 8) as u8;
                }
            }
        }
        if std::env::var_os("LEAFY_APP_TIMING").is_some() {
            eprintln!("leafy-app: whole frame {:?}", now.elapsed());
        }
        let surface = self.window.wl_surface();
        surface.set_buffer_scale(s);
        for c in &copy {
            surface.damage_buffer(c[0], c[1], c[2] - c[0], c[3] - c[1]);
        }
        if buffer.attach_to(surface).is_err() {
            return;
        }
        // Always wait for the compositor's go before the next frame: it
        // paces windows on screen to the display and hidden ones to once a
        // second, so a playing song does not keep painting a minimized
        // window 30 times a second.
        surface.frame(qh, surface.clone());
        self.frame_pending = true;
        self.window.commit();
        self.buffer = Some(buffer);
        self.dirty = false;
    }

    fn key(&mut self, raw: u32, pressed: bool, repeat: bool) {
        let Some(state) = self.kb.state.as_ref() else { return };
        let code = xkb::Keycode::new(raw + 8);
        if !pressed {
            if self.kb.held.is_some_and(|(k, _)| k == raw) {
                self.kb.held = None;
            }
            self.app.key_up(state.key_get_one_sym(code).raw());
            return;
        }
        let sym = state.key_get_one_sym(code).raw();
        let ctrl = state.mod_name_is_active(xkb::MOD_NAME_CTRL, xkb::STATE_MODS_EFFECTIVE);
        let shift = state.mod_name_is_active(xkb::MOD_NAME_SHIFT, xkb::STATE_MODS_EFFECTIVE);
        let alt = state.mod_name_is_active(xkb::MOD_NAME_ALT, xkb::STATE_MODS_EFFECTIVE);
        if !repeat {
            let base = state.get_keymap().key_get_syms_by_level(code, 0, 0).first().map_or(0, |s| s.raw());
            let logo = state.mod_name_is_active(xkb::MOD_NAME_LOGO, xkb::STATE_MODS_EFFECTIVE);
            if self.app.raw_key(crate::app::RawKey { code: raw, base, mods: [logo, ctrl, alt, shift] }) {
                self.dirty = true;
                return;
            }
        }
        let mut text = if ctrl || alt { String::new() } else { state.key_get_utf8(code) };
        if text.chars().any(|c| c.is_control()) {
            text.clear();
        }
        if self.kb.keymap.as_ref().is_some_and(|k| k.key_repeats(code)) && self.kb.repeat.0 > 0 {
            self.kb.held = Some((raw, Instant::now() + Duration::from_millis(self.kb.repeat.1.max(0) as u64)));
        }
        self.handle(Ev::Key(Key { sym, text, ctrl, shift, alt, repeat }));
    }

    /// Key repeat, from the main loop.
    fn repeat(&mut self) {
        let Some((raw, at)) = self.kb.held else { return };
        let now = Instant::now();
        if now < at {
            return;
        }
        let every = Duration::from_millis((1000 / self.kb.repeat.0.max(1)) as u64);
        self.kb.held = Some((raw, now + every));
        self.key(raw, true, true);
        // `key` re-armed the delay; keep the repeat rate instead.
        if let Some((k, _)) = self.kb.held {
            self.kb.held = Some((k, now + every));
        }
    }

    fn next_timeout(&self) -> Duration {
        let mut t = Duration::from_millis(1000);
        if let Some(touch) = self.touch.filter(|t| t.mode == TouchMode::Pending) {
            t = t.min(TOUCH_HOLD.saturating_sub(touch.at.elapsed()));
        }
        if let Some(at) = self.touch_glow {
            t = t.min(at.saturating_duration_since(Instant::now()));
        }
        if let Some((_, at)) = self.kb.held {
            t = t.min(at.saturating_duration_since(Instant::now()));
        }
        if let Some(w) = self.app.wakeup() {
            t = t.min(w);
        }
        t
    }
}

/// One command of a frame, for comparing it with the next.
#[derive(Clone, Copy)]
struct Sig {
    /// Everything about it, and the pixels it can touch.
    full: u64,
    bounds: [i32; 4],
    /// The same without how far down it is; none: it cannot be moved.
    look: Option<u64>,
    top: f32,
    clip: Option<[i32; 4]>,
    /// One colour all over: where, and its roundest corner.
    flat: Option<(Rect, f32)>,
}

/// A part of the window that only moved since the last frame.
struct Shift {
    region: [i32; 4],
    /// Pixels down (up: below zero).
    by: i32,
    /// What has to be painted after moving it, in it and outside.
    boxes: Vec<[i32; 4]>,
}

/// Did a list scroll? Its picture is then moved, and only what came into view
/// (and what stands still over it) is painted: a tenth of the window instead
/// of all of it.
fn shifted(prev: &[Sig], next: &[Sig], w: i32, h: i32) -> Option<Shift> {
    use std::collections::HashMap;
    // How far each thing that looks the same went, by the area it is cut to.
    let mut was: HashMap<(u64, Option<[i32; 4]>), Vec<f32>> = HashMap::new();
    for s in prev {
        if let Some(look) = s.look {
            was.entry((look, s.clip)).or_default().push(s.top);
        }
    }
    let mut votes: HashMap<(Option<[i32; 4]>, i32), u32> = HashMap::new();
    for s in next {
        let Some(tops) = s.look.and_then(|l| was.get(&(l, s.clip))) else { continue };
        for t in tops {
            let d = s.top - t;
            if d.abs() >= 0.9 && (d - d.round()).abs() < 0.03 {
                *votes.entry((s.clip, d.round() as i32)).or_default() += 1;
            }
        }
    }
    let ((clip, by), n) = votes.into_iter().max_by_key(|((_, d), n)| (*n, -d.abs()))?;
    if n < 4 {
        return None;
    }
    let meet = |a: [i32; 4], b: [i32; 4]| [a[0].max(b[0]), a[1].max(b[1]), a[2].min(b[2]), a[3].min(b[3])];
    let some = |b: &[i32; 4]| b[2] > b[0] && b[3] > b[1];
    let went = |s: &Sig, t: &Sig| s.look.is_some() && s.look == t.look && s.clip == clip && t.clip == clip && (t.top - s.top - by as f32).abs() < 0.03;
    // Pair what moved, in order (a list keeps its order).
    let (mut gone, mut come) = (vec![false; prev.len()], vec![false; next.len()]);
    let mut by_look: HashMap<u64, std::collections::VecDeque<usize>> = HashMap::new();
    for (i, s) in prev.iter().enumerate().filter(|(_, s)| s.clip == clip) {
        if let Some(l) = s.look {
            by_look.entry(l).or_default().push_back(i);
        }
    }
    let mut order = 0;
    for (j, t) in next.iter().enumerate().filter(|(_, t)| t.clip == clip) {
        let Some(q) = t.look.and_then(|l| by_look.get_mut(&l)) else { continue };
        if let Some(at) = q.iter().position(|i| *i >= order && went(&prev[*i], t)) {
            let i = q.remove(at)?;
            (gone[i], come[j], order) = (true, true, i);
        }
    }
    // Cut to an area, that is what moves; else as wide as what does.
    let window = [0, 0, w, h];
    let region = match clip {
        Some(c) => meet(c, window),
        None => {
            let all = prev.iter().zip(&gone).chain(next.iter().zip(&come)).filter(|(_, m)| **m).map(|(s, _)| s.bounds);
            let x = all.fold((w, 0), |x, b| (x.0.min(b[0]), x.1.max(b[2])));
            meet([x.0, 0, x.1, h], window)
        }
    };
    if !some(&region) || by.abs() * 2 > region[3] - region[1] {
        return None;
    }
    // One colour under all of it stays as it is wherever it is moved from.
    let even = |s: &Sig| {
        s.flat.is_some_and(|(r, k)| {
            let (x0, y0, x1, y1) = (region[0] as f32, region[1] as f32, region[2] as f32, region[3] as f32);
            let inside = x0 >= r.x && x1 <= r.right() && y0 >= r.y && y1 <= r.bottom();
            inside && (y0 >= r.y + k && y1 <= r.bottom() - k || x0 >= r.x + k && x1 <= r.right() - k)
        }) && s.clip.is_none_or(|c| meet(c, region) == region)
    };
    let mut boxes = Vec::new();
    // What came into view.
    boxes.push(if by > 0 { [region[0], region[1], region[2], region[1] + by] } else { [region[0], region[3] + by, region[2], region[3]] });
    let mut count: HashMap<(u64, [i32; 4]), i32> = HashMap::new();
    for s in prev.iter().zip(&gone).filter(|(_, m)| !**m).map(|(s, _)| s) {
        *count.entry((s.full, s.bounds)).or_default() += 1;
        if !even(s) {
            // Its picture went along: gone from there.
            let b = meet(s.bounds, region);
            boxes.push(meet([b[0], b[1] + by, b[2], b[3] + by], region));
        }
    }
    for s in next.iter().zip(&come).filter(|(_, m)| !**m).map(|(s, _)| s) {
        *count.entry((s.full, s.bounds)).or_default() -= 1;
        if !even(s) {
            boxes.push(meet(s.bounds, region));
        }
    }
    // Changes anywhere, as in `damage`.
    boxes.extend(count.into_iter().filter(|(_, n)| *n != 0).map(|((_, b), _)| meet(b, window)));
    boxes.retain(some);
    let boxes = merged(boxes);
    let area = |b: &[i32; 4]| (b[2] - b[0]) as i64 * (b[3] - b[1]) as i64;
    (boxes.iter().map(area).sum::<i64>() * 2 <= w as i64 * h as i64).then_some(Shift { region, by, boxes })
}

/// A quick hash of a few numbers (the standard one resists attackers, which
/// nobody needs here, and took most of the time of a small change).
struct Quick(u64);

impl std::hash::Hasher for Quick {
    fn write(&mut self, bytes: &[u8]) {
        bytes.iter().for_each(|b| self.write_u32(*b as u32));
    }
    fn write_u8(&mut self, v: u8) {
        self.write_u32(v as u32);
    }
    fn write_u32(&mut self, v: u32) {
        self.0 = (self.0.rotate_left(5) ^ v as u64).wrapping_mul(0x517c_c1b7_2722_0a95);
    }
    fn write_usize(&mut self, v: usize) {
        self.write_u32(v as u32);
        self.write_u32((v as u64 >> 32) as u32);
    }
    fn finish(&self) -> u64 {
        self.0 ^ self.0 >> 32
    }
}

/// A fingerprint of each command (what it draws, not where it sits in the
/// list) and the pixels it can touch.
fn signatures(scene: &Scene) -> Vec<Sig> {
    use leafy_render::{Cmd, Corners};
    use std::hash::{Hash, Hasher};
    // Fields hashed as bits, not through `Debug` text: this runs for every
    // command of every frame (a `format!` each was ~1 ms a frame).
    fn rect(h: &mut Quick, r: Rect) {
        [r.x, r.y, r.w, r.h].iter().for_each(|v| h.write_u32(v.to_bits()));
    }
    fn corners(h: &mut Quick, c: Corners) {
        [c.tl, c.tr, c.br, c.bl].iter().for_each(|v| h.write_u32(v.to_bits()));
    }
    fn color(h: &mut Quick, c: leafy_core::Color) {
        h.write_u32(u32::from_le_bytes([c.r, c.g, c.b, c.a]));
    }
    let mut out = Vec::with_capacity(scene.cmds.len());
    for cmd in &scene.cmds {
        let mut h = Quick(0);
        let mut grow = 2.0;
        // The same look wherever down the window it is: sizes and what is
        // inside, from the command's own top. Rounded, as moving a number
        // changes its last digits.
        let mut look = Quick(0);
        let top = cmd.rect().y;
        let mut loose = true;
        let mut flat = None;
        let near = |v: f32| (v * 32.0).round() as i32 as u32;
        match cmd {
            Cmd::Glass(c) => {
                // A rim looks the same anywhere, frosted glass has its grain.
                loose = c.glass.opacity <= 0.0 && c.glass.blur_radius <= 0.0 && c.goo.is_none();
                corners(&mut look, c.corners);
                look.write_u32(c.glass.border.to_bits());
                look.write_u32(c.glass.fade.to_bits());
                grow += c.glass.border.max(0.0);
                rect(&mut h, c.rect);
                h.write_u32(c.radius.to_bits());
                corners(&mut h, c.corners);
                // Every field by name: a new one must not be forgotten here.
                let leafy_core::glass::Glass { blur_radius, blur_passes, refraction, dispersion, thickness, tint, tint_strength, opacity, fade, saturation, brightness, contrast, noise, edge_softness, squircle, gpu_backdrop, border } = c.glass;
                for v in [blur_radius, refraction, dispersion, thickness, tint_strength, opacity, fade, saturation, brightness, contrast, noise, edge_softness, squircle, border] {
                    h.write_u32(v.to_bits());
                }
                h.write_u32(u32::from_le_bytes([tint[0], tint[1], tint[2], blur_passes]) ^ (gpu_backdrop as u32) << 31);
                if let Some(g) = &c.goo {
                    rect(&mut h, g.rect);
                    corners(&mut h, g.corners);
                    h.write_u32(g.k.to_bits());
                }
            }
            Cmd::Solid(c) => {
                1u8.hash(&mut h);
                1u8.hash(&mut look);
                corners(&mut look, c.corners);
                color(&mut look, c.color);
                if let Some((r, k)) = c.hole {
                    [r.x, r.y - top, r.w, r.h].iter().for_each(|v| look.write_u32(near(*v)));
                    corners(&mut look, k);
                } else {
                    flat = Some(c.corners.max());
                }
                rect(&mut h, c.rect);
                corners(&mut h, c.corners);
                color(&mut h, c.color);
                if let Some((r, k)) = c.hole {
                    rect(&mut h, r);
                    corners(&mut h, k);
                }
            }
            Cmd::Shadow(c) => {
                2u8.hash(&mut h);
                2u8.hash(&mut look);
                corners(&mut look, c.corners);
                color(&mut look, c.color);
                look.write_u32(c.blur.to_bits());
                if let Some((r, k)) = c.cut {
                    [r.x, r.y - top, r.w, r.h].iter().for_each(|v| look.write_u32(near(*v)));
                    corners(&mut look, k);
                }
                grow += c.blur.max(0.0);
                rect(&mut h, c.rect);
                corners(&mut h, c.corners);
                color(&mut h, c.color);
                c.blur.to_bits().hash(&mut h);
                if let Some((r, k)) = c.cut {
                    rect(&mut h, r);
                    corners(&mut h, k);
                }
            }
            Cmd::Image(c) => {
                3u8.hash(&mut h);
                if let Some(img) = scene.images.get(c.image as usize) {
                    (std::sync::Arc::as_ptr(img) as usize).hash(&mut h);
                    (std::sync::Arc::as_ptr(img) as usize).hash(&mut look);
                }
                3u8.hash(&mut look);
                corners(&mut look, c.corners);
                look.write_u32(c.alpha.to_bits());
                rect(&mut h, c.rect);
                corners(&mut h, c.corners);
                c.alpha.to_bits().hash(&mut h);
            }
            Cmd::Text(c) => {
                4u8.hash(&mut h);
                4u8.hash(&mut look);
                color(&mut look, c.color);
                rect(&mut h, c.rect);
                color(&mut h, c.color);
                let end = (c.first + c.vertices) as usize;
                // A glyph is a rectangle: two corners and one colour say it all.
                for q in scene.vertices[(c.first as usize).min(end)..end.min(scene.vertices.len())].chunks_exact(4) {
                    for f in q[0].pos.iter().chain(&q[3].pos).chain(&q[0].uv).chain(&q[3].uv).chain(&q[0].color) {
                        h.write_u32(f.to_bits());
                    }
                    for f in [q[0].pos[0], q[0].pos[1] - top, q[3].pos[0], q[3].pos[1] - top] {
                        look.write_u32(near(f));
                    }
                    q[0].uv.iter().chain(&q[3].uv).chain(&q[0].color).for_each(|f| look.write_u32(f.to_bits()));
                }
            }
        }
        let r = cmd.rect();
        let mut b = [(r.x - grow).floor() as i32, (r.y - grow).floor() as i32, (r.right() + grow).ceil() as i32, (r.bottom() + grow).ceil() as i32];
        [r.x, r.w, r.h].iter().for_each(|v| look.write_u32(near(*v)));
        let clip = cmd.clip().map(|c| [c.x.round() as i32, c.y.round() as i32, c.right().round() as i32, c.bottom().round() as i32]);
        if let Some(c) = cmd.clip() {
            rect(&mut h, c);
            b = [b[0].max(c.x.floor() as i32), b[1].max(c.y.floor() as i32), b[2].min(c.right().ceil() as i32), b[3].min(c.bottom().ceil() as i32)];
        }
        out.push(Sig { full: h.finish(), bounds: b, look: loose.then(|| look.finish()), top, clip, flat: flat.map(|k| (r, k)) });
    }
    out
}

/// `v × a / 255`, rounded, without dividing: many pixels at once.
#[inline(always)]
fn by_alpha(v: u8, a: u32) -> u8 {
    let x = v as u32 * a + 128;
    ((x + (x >> 8)) >> 8) as u8
}

/// The box around everything that differs between two frames, `None` when
/// nothing does.
/// Add `boxes` to what a buffer still lacks; many boxes become one.
fn owe(debt: &mut Vec<[i32; 4]>, boxes: &[[i32; 4]], full: [i32; 4]) {
    if debt.contains(&full) {
        return;
    }
    debt.extend_from_slice(boxes);
    if debt.contains(&full) {
        *debt = vec![full];
    } else if debt.len() > 8 {
        let all = debt.iter().fold(debt[0], |a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]);
        *debt = vec![all];
    }
}

/// What changed between two frames, as at most `MAX_BOXES` boxes: changes
/// near each other are merged, far ones kept apart. Empty: nothing changed.
fn damage(prev: &[Sig], next: &[Sig], w: i32, h: i32) -> Vec<[i32; 4]> {
    // Most frames begin and end like the one before.
    let same = prev.iter().zip(next).take_while(|(a, b)| a.full == b.full && a.bounds == b.bounds).count();
    let (prev, next) = (&prev[same..], &next[same..]);
    let same = prev.iter().rev().zip(next.iter().rev()).take_while(|(a, b)| a.full == b.full && a.bounds == b.bounds).count();
    let (prev, next) = (&prev[..prev.len() - same], &next[..next.len() - same]);
    let mut count: std::collections::HashMap<(u64, [i32; 4]), i32> = std::collections::HashMap::new();
    for s in prev {
        *count.entry((s.full, s.bounds)).or_default() += 1;
    }
    for s in next {
        *count.entry((s.full, s.bounds)).or_default() -= 1;
    }
    let boxes: Vec<[i32; 4]> = count
        .into_iter()
        .filter(|(_, n)| *n != 0)
        .map(|((_, b), _)| [b[0].max(0), b[1].max(0), b[2].min(w), b[3].min(h)])
        .filter(|b| b[2] > b[0] && b[3] > b[1])
        .collect();
    merged(boxes)
}

/// Few boxes that cover all of `boxes`.
fn merged(boxes: Vec<[i32; 4]>) -> Vec<[i32; 4]> {
    const MAX_BOXES: usize = 4;
    // Closer than this, two boxes are cheaper painted as one.
    const NEAR: i32 = 24;
    let union = |a: [i32; 4], b: [i32; 4]| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])];
    let area = |b: [i32; 4]| (b[2] - b[0]) as i64 * (b[3] - b[1]) as i64;
    let near = |a: [i32; 4], b: [i32; 4]| a[0] - NEAR < b[2] && b[0] - NEAR < a[2] && a[1] - NEAR < b[3] && b[1] - NEAR < a[3];
    // One pass: each change joins the first group it touches (a moving
    // wave is hundreds of dots, so no pairwise search over all of them).
    let mut groups: Vec<[i32; 4]> = Vec::new();
    for b in boxes {
        match groups.iter_mut().find(|g| near(**g, b)) {
            Some(g) => *g = union(*g, b),
            None => groups.push(b),
        }
    }
    // Grown groups can touch each other now; few are left, so pairs are fine.
    loop {
        let mut best: Option<(usize, usize, i64)> = None;
        for i in 0..groups.len() {
            for j in i + 1..groups.len() {
                let (a, b) = (groups[i], groups[j]);
                let waste = if near(a, b) { i64::MIN } else { area(union(a, b)) - area(a) - area(b) };
                if (waste == i64::MIN || groups.len() > MAX_BOXES) && best.is_none_or(|(_, _, w)| waste < w) {
                    best = Some((i, j, waste));
                }
            }
        }
        let Some((i, j, _)) = best else { break };
        let merged = union(groups[i], groups[j]);
        groups.swap_remove(j);
        groups[i] = merged;
    }
    groups
}

/// The window background: what the compositor's frame lays over the same
/// blur (`decor::window_backdrop` → `panel_glass(container)`), so title bar,
/// border and content read as one sheet. Inactive windows follow the
/// frame's fade and dimming.
#[cfg(test)]
mod tests {
    use super::{damage, shifted, signatures, Sig};

    fn sig(n: u64, bounds: [i32; 4]) -> Sig {
        Sig { full: n, bounds, look: None, top: 0.0, clip: None, flat: None }
    }

    /// Moving the picture gives what painting all of it does.
    #[test]
    fn a_scrolled_list_is_moved_and_looks_the_same() {
        use leafy_core::Color;
        use leafy_render::{Canvas, Rect, Scene, TextEngine};
        let (w, h) = (400, 600);
        let text = TextEngine::new(64);
        let scene = |at: f32| {
            let mut s = Scene::new();
            s.clear(w as f32, h as f32);
            s.push_solid(Rect::new(0.0, 0.0, w as f32, h as f32), 0.0, Color::rgba(20, 20, 30, 200));
            // A sidebar that stays, a list that moves and a button over it.
            s.push_solid(Rect::new(10.0, 40.0, 90.0, 30.0), 8.0, Color::rgba(90, 0, 0, 255));
            let start = s.cmds.len();
            for i in 0..30 {
                let y = 60.0 + i as f32 * 54.3 - at;
                s.push_solid(Rect::new(120.0, y, 260.0, 50.0), 12.0, Color::rgba(60, 60 + i as u8, 90, 160));
                s.push_solid(Rect::new(340.0, y + 15.0, 20.0, 20.0), 10.0, Color::rgba(200, (i * 8) as u8, 90, 255));
            }
            s.clip_from(start, Rect::new(110.0, 50.0, 280.0, 520.0));
            s.push_solid(Rect::new(300.0, 500.0, 60.0, 60.0), 20.0, Color::rgba(0, 200, 90, 230));
            s
        };
        let paint = |c: &mut Canvas, s: &Scene, b: [i32; 4]| {
            c.clear_box(b);
            c.clip = Some(b);
            c.paint(s, text.atlas());
            c.clip = None;
        };
        let whole = [0, 0, w, h];
        for (from, to) in [(0.0, 17.0), (300.0, 260.0), (5.0, 6.0)] {
            let (a, b) = (scene(from), scene(to));
            let s = shifted(&signatures(&a), &signatures(&b), w, h).expect("it only moved");
            assert_eq!(s.by, (from - to) as i32);
            assert!(s.boxes.iter().map(|b| (b[2] - b[0]) * (b[3] - b[1])).sum::<i32>() < w * h / 4, "{:?}", s.boxes);
            let (mut moved, mut anew) = (Canvas::new(w as u32, h as u32), Canvas::new(w as u32, h as u32));
            paint(&mut moved, &a, whole);
            moved.shift(s.region, s.by);
            s.boxes.iter().for_each(|q| paint(&mut moved, &b, *q));
            paint(&mut anew, &b, whole);
            let far = moved.pixels.iter().zip(&anew.pixels).map(|(x, y)| x.abs_diff(*y)).max();
            assert!(far <= Some(2), "{far:?}");
        }
        // Nothing moved, or it is another page: painted as ever.
        assert!(shifted(&signatures(&scene(0.0)), &signatures(&scene(0.0)), w, h).is_none());
    }


    #[test]
    fn alpha_is_exact_without_dividing() {
        for v in 0..=255u8 {
            for a in 0..=255u32 {
                assert_eq!(super::by_alpha(v, a) as u32, (v as u32 * a + 127) / 255, "{v} {a}");
            }
        }
    }

    #[test]
    fn far_changes_stay_apart_and_near_ones_merge() {
        let prev = [sig(1, [10, 10, 20, 20]), sig(2, [500, 500, 520, 510]), sig(3, [0, 0, 5, 5])];
        let next = [sig(9, [12, 10, 22, 20]), sig(8, [500, 500, 530, 510]), sig(3, [0, 0, 5, 5])];
        let mut boxes = damage(&prev, &next, 1000, 1000);
        boxes.sort();
        assert_eq!(boxes, vec![[10, 10, 22, 20], [500, 500, 530, 510]]);
        assert!(damage(&prev, &prev, 1000, 1000).is_empty());
        // Many scattered changes come down to a few boxes.
        let scattered: Vec<Sig> = (0..20).map(|i| sig(i, [i as i32 * 45, 0, i as i32 * 45 + 10, 10])).collect();
        assert!(damage(&[], &scattered, 1000, 1000).len() <= 4);
    }
}

pub fn window_fill(theme: &Theme, decor: &leafy_core::config::DecorConfig, active: bool) -> leafy_core::Color {
    let mut c = theme.roles.container;
    let mut a = theme.glass_coverage();
    if !active {
        if decor.dim_inactive {
            let k = 1.0 - decor.dim_strength;
            c = leafy_core::Color::rgba((c.r as f32 * k) as u8, (c.g as f32 * k) as u8, (c.b as f32 * k) as u8, 255);
        }
        a *= decor.inact_opacity;
    }
    c.with_alpha(a.clamp(0.0, 1.0))
}

pub fn run(app: Box<dyn App>) -> Result<(), Box<dyn std::error::Error>> {
    let conn = Connection::connect_to_env()?;
    let (globals, queue) = registry_queue_init(&conn)?;
    let qh = queue.handle();
    let mut event_loop: EventLoop<Host> = EventLoop::try_new()?;
    WaylandSource::new(conn.clone(), queue).insert(event_loop.handle()).map_err(|e| format!("wayland source: {e}"))?;

    let compositor = CompositorState::bind(&globals, &qh)?;
    let xdg = XdgShell::bind(&globals, &qh)?;
    let shm = Shm::bind(&globals, &qh)?;
    let surface = compositor.create_surface(&qh);
    let window = xdg.create_window(surface, WindowDecorations::RequestServer, &qh);
    let look = Look::load();
    window.set_title(app.title());
    window.set_app_id(app.app_id());
    let (mw, mh) = app.min_size();
    window.set_min_size(Some((mw, mh)));
    window.commit();

    let mut text = TextEngine::new(1024);
    let _ = leafy_shell::fonts::load_defaults(&mut text);
    leafy_shell::iconfont::load(&mut text);
    let size = app.size();
    let tablets = app.takes_pen().then(|| globals.bind::<ZwpTabletManagerV2, _, _>(&qh, 1..=1, ()).ok()).flatten();
    let pool = SlotPool::new((size.0 * size.1 * 16) as usize, &shm)?;
    let mut host = Host {
        registry: RegistryState::new(&globals),
        seat: SeatState::new(&globals, &qh),
        outputs: OutputState::new(&globals, &qh),
        shm,
        pool,
        buffer: None,
        spare: None,
        window,
        cursor_shapes: CursorShapeManager::bind(&globals, &qh).ok(),
        data_manager: DataDeviceManagerState::bind(&globals, &qh).ok(),
        data_device: None,
        drag_at: (0.0, 0.0),
        cursor_device: None,
        pointer: None,
        keyboard: None,
        touch_dev: None,
        touch: None,
        raw: Vec::new(),
        pens: Pens { manager: tablets, ..Default::default() },
        touch_glow: None,
        glide: Default::default(),
        fed: 0.0,
        stretch: Default::default(),
        kb: Keyboard { ctx: xkb::Context::new(xkb::CONTEXT_NO_FLAGS), keymap: None, state: None, repeat: (25, 400), held: None },
        enter_serial: 0,
        app,
        look,
        text,
        quads: Vec::new(),
        scene: Scene::new(),
        canvas: Canvas::new(1, 1),
        fx: Fx::default(),
        size,
        buffer_scale: 1,
        configured: false,
        activated: true,
        dirty: true,
        frame_pending: false,
        last_frame: Instant::now(),
        hover: None,
        pressed: false,
        cursor: Cursor::Default,
        exit: false,
        prev_sigs: Vec::new(),
        pace: 1.0 / 60.0,
        running: false,
        owed: (0.0, 0.0),
        title: String::new(),
        full: false,
        poke: false,
    };
    if let Some(fd) = host.app.wake_fd() {
        use smithay_client_toolkit::reexports::calloop::{generic::Generic, Interest, Mode, PostAction};
        // A duplicate the loop owns; level-triggered until the app reads it.
        if let Ok(owned) = unsafe { std::os::fd::BorrowedFd::borrow_raw(fd) }.try_clone_to_owned() {
            let _ = event_loop.handle().insert_source(Generic::new(owned, Interest::READ, Mode::Level), |_, _, host: &mut Host| {
                host.poke = true;
                Ok(PostAction::Continue)
            });
        }
    }
    let mut last_poll = Instant::now();
    let mut last_look = Instant::now();
    while !host.exit {
        let timeout = host.next_timeout();
        event_loop.dispatch(Some(timeout), &mut host)?;
        host.repeat();
        host.touch_hold();
        let now = Instant::now();
        if std::mem::take(&mut host.poke) || host.app.wakeup().is_some_and(|w| now.duration_since(last_poll) >= w) || host.app.wakeup().is_none() && now.duration_since(last_poll) >= Duration::from_secs(1) {
            last_poll = now;
            if host.app.poll() {
                host.dirty = true;
                host.retitle();
            }
        }
        if now.duration_since(last_look) >= Duration::from_secs(1) {
            last_look = now;
            if host.look.refresh() {
                host.dirty = true;
            }
        }
        if host.dirty && !host.frame_pending {
            host.draw(&qh);
        }
    }
    Ok(())
}

impl CompositorHandler for Host {
    fn scale_factor_changed(&mut self, _: &Connection, qh: &QueueHandle<Self>, _: &wl_surface::WlSurface, factor: i32) {
        if factor != self.buffer_scale {
            self.buffer_scale = factor.max(1);
            self.buffer = None;
            self.spare = None;
            self.dirty = true;
            self.frame_pending = false;
            self.draw(qh);
        }
    }

    fn transform_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: wl_output::Transform) {}

    fn frame(&mut self, _: &Connection, qh: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {
        self.frame_pending = false;
        if self.dirty || self.fx.moving() || self.glide.moving() || self.stretch.moving() || self.app.animating() {
            self.draw(qh);
        }
    }

    fn surface_enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}

    fn surface_leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: &wl_output::WlOutput) {}
}

impl OutputHandler for Host {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl WindowHandler for Host {
    fn request_close(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Window) {
        self.app.closing();
        self.exit = true;
    }

    fn configure(&mut self, _: &Connection, qh: &QueueHandle<Self>, _: &Window, configure: WindowConfigure, _: u32) {
        let (w, h) = (configure.new_size.0.map(|v| v.get()), configure.new_size.1.map(|v| v.get()));
        let def = self.app.size();
        let size = (w.unwrap_or(def.0).max(1), h.unwrap_or(def.1).max(1));
        if size != self.size || !self.configured {
            self.size = size;
            self.buffer = None;
        }
        self.configured = true;
        self.activated = configure.is_activated();
        self.dirty = true;
        self.frame_pending = false;
        self.draw(qh);
    }
}

impl SeatHandler for Host {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat
    }

    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}

    fn new_capability(&mut self, _: &Connection, qh: &QueueHandle<Self>, seat: wl_seat::WlSeat, capability: Capability) {
        if self.data_device.is_none() {
            self.data_device = self.data_manager.as_ref().map(|m| m.get_data_device(qh, &seat));
        }
        if capability == Capability::Keyboard && self.keyboard.is_none() {
            self.keyboard = Some(seat.get_keyboard(qh, ()));
        }
        if capability == Capability::Touch && self.touch_dev.is_none() {
            self.touch_dev = Some(seat.get_touch(qh, ()));
        }
        if self.pens.seat.is_none() {
            self.pens.seat = self.pens.manager.as_ref().map(|m| m.get_tablet_seat(&seat, qh, ()));
        }
        if capability == Capability::Pointer && self.pointer.is_none() {
            if let Ok(pointer) = self.seat.get_pointer(qh, &seat) {
                self.cursor_device = self.cursor_shapes.as_ref().map(|m| m.get_shape_device(&pointer, qh));
                self.pointer = Some(pointer);
            }
        }
    }

    fn remove_capability(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat, capability: Capability) {
        if capability == Capability::Keyboard {
            if let Some(k) = self.keyboard.take() {
                k.release();
            }
        }
        if capability == Capability::Touch {
            self.touch = None;
            if let Some(t) = self.touch_dev.take() {
                t.release();
            }
        }
        if capability == Capability::Pointer {
            self.cursor_device = None;
            if let Some(p) = self.pointer.take() {
                p.release();
            }
        }
    }

    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl PointerHandler for Host {
    fn pointer_frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_pointer::WlPointer, events: &[PointerEvent]) {
        let s = self.buffer_scale as f32;
        for event in events {
            if &event.surface != self.window.wl_surface() {
                continue;
            }
            let (x, y) = (event.position.0 as f32 * s, event.position.1 as f32 * s);
            self.touch_glow = None;
            match event.kind {
                PointerEventKind::Enter { serial } => {
                    self.enter_serial = serial;
                    self.hover = Some((x, y));
                    self.apply_cursor();
                    self.handle(Ev::Move(x, y));
                }
                PointerEventKind::Leave { .. } => {
                    self.hover = None;
                    self.pressed = false;
                    self.handle(Ev::Leave);
                }
                PointerEventKind::Motion { .. } => {
                    self.hover = Some((x, y));
                    self.handle(Ev::Move(x, y));
                }
                PointerEventKind::Press { button, .. } => {
                    self.glide.stop();
                    self.pressed = true;
                    self.handle(Ev::Down { x, y, button });
                }
                PointerEventKind::Release { button, .. } => {
                    self.pressed = false;
                    self.handle(Ev::Up { x, y, button });
                }
                PointerEventKind::Axis { horizontal, vertical, .. } => {
                    // Wheel clicks (discrete or v120), else 15 px per notch.
                    let notch = |a: smithay_client_toolkit::seat::pointer::AxisScroll| {
                        if a.discrete.abs() >= 60 {
                            // High-resolution wheels report 120 per notch.
                            a.discrete as f32 / 120.0
                        } else if a.discrete != 0 {
                            a.discrete as f32
                        } else {
                            a.absolute as f32 / 15.0
                        }
                    };
                    let (dx, dy) = (notch(horizontal), notch(vertical));
                    let wheel = horizontal.discrete != 0 || vertical.discrete != 0;
                    if wheel {
                        // Zooming keeps its step, scrolling goes further.
                        let ctrl = self.kb.state.as_ref().is_some_and(|s| s.mod_name_is_active(xkb::MOD_NAME_CTRL, xkb::STATE_MODS_EFFECTIVE));
                        let k = if ctrl || self.app.touch_drags() { 1.0 } else { crate::glide::WHEEL };
                        self.glide.wheel((x, y), dx * k, dy * k);
                        self.dirty = true;
                    } else if dx != 0.0 || dy != 0.0 {
                        self.scroll((x, y), dx, dy);
                        self.glide.follow((x, y), dx, dy, Instant::now());
                    }
                    if !wheel && (horizontal.stop || vertical.stop) {
                        self.glide.let_go(Instant::now());
                        self.dirty = true;
                    }
                }
            }
        }
    }
}

/// How far a finger may wander before a tap becomes a scroll or a drag
/// (logical px, Android's touch slop).
const TOUCH_SLOP: f32 = 8.0;
/// How long a still finger waits before it presses (long press, drags).
const TOUCH_HOLD: Duration = Duration::from_millis(180);

/// How long a tap looks pressed at least.
const TOUCH_GLOW: Duration = Duration::from_millis(170);

#[derive(Clone, Copy, Debug, PartialEq)]
enum TouchMode {
    /// Down, not yet a tap, scroll or press.
    Pending,
    /// Pressed: the app sees a left button held, and moves.
    Press,
    /// Scrolling the content under it.
    Scroll,
}

#[derive(Clone, Copy, Debug)]
struct Touch {
    id: i32,
    start: (f32, f32),
    last: (f32, f32),
    at: Instant,
    mode: TouchMode,
}

impl Dispatch<wl_touch::WlTouch, ()> for Host {
    fn event(state: &mut Self, _: &wl_touch::WlTouch, event: wl_touch::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        let s = state.buffer_scale as f32;
        match event {
            wl_touch::Event::Down { surface, id, x, y, .. } => {
                if &surface == state.window.wl_surface() && !state.pens.near() {
                    let p = (x as f32 * s, y as f32 * s);
                    if state.app.canvas(p.0, p.1) {
                        state.raw.push((id, p));
                        state.finger(id, Tip::Down, p);
                    } else {
                        state.touch_down(id, p);
                    }
                }
            }
            wl_touch::Event::Motion { id, x, y, .. } => {
                let p = (x as f32 * s, y as f32 * s);
                if let Some(f) = state.raw.iter_mut().find(|f| f.0 == id) {
                    f.1 = p;
                    state.finger(id, Tip::Move, p);
                } else {
                    state.touch_motion(id, p);
                }
            }
            wl_touch::Event::Up { id, .. } => {
                if let Some(i) = state.raw.iter().position(|f| f.0 == id) {
                    let p = state.raw.remove(i).1;
                    state.finger(id, Tip::Up, p);
                } else {
                    state.touch_up(id);
                }
            }
            wl_touch::Event::Cancel => state.fingers_off(),
            _ => {}
        }
    }
}

/// The touch point a pen uses where it is no canvas (fingers count from 0).
const PEN_ID: i32 = -7;
/// How long after the pen left fingers are still the hand that held it.
const PALM: Duration = Duration::from_millis(600);

/// The pens of the computer, for an app that takes them (`App::takes_pen`).
#[derive(Default)]
struct Pens {
    manager: Option<ZwpTabletManagerV2>,
    seat: Option<ZwpTabletSeatV2>,
    tablets: usize,
    /// A pen and its eraser end are two tools.
    tools: Vec<(ZwpTabletToolV2, Tool)>,
    left: Option<Instant>,
}

#[derive(Clone, Copy, Default)]
struct Tool {
    eraser: bool,
    over: bool,
    down: bool,
    barrel: bool,
    at: (f32, f32),
    pressure: f32,
    /// What the window was last told: over it, pressed on the canvas
    /// (`true`) or as a finger.
    was_over: bool,
    held: Option<bool>,
}

impl Pens {
    fn near(&self) -> bool {
        self.tools.iter().any(|t| t.1.over) || self.left.is_some_and(|t| t.elapsed() < PALM)
    }
}

impl Host {
    fn finger(&mut self, id: i32, tip: Tip, (x, y): (f32, f32)) {
        self.with_app(true, |app, cx, _| app.finger(cx, &Finger { id, tip, x, y }));
    }

    /// Every finger there is stops counting.
    fn fingers_off(&mut self) {
        for (id, p) in std::mem::take(&mut self.raw) {
            self.finger(id, Tip::Cancel, p);
        }
        self.touch_cancel();
    }

    /// Everything a pen reported at once.
    fn pen_frame(&mut self, i: usize) {
        let t = self.pens.tools[i].1;
        let pen = |tip| Pen { tip, x: t.at.0, y: t.at.1, pressure: t.pressure, eraser: t.eraser, barrel: t.barrel };
        if t.over && !t.was_over {
            // The palm often lands before the pen does.
            self.fingers_off();
            self.glide.stop();
        }
        self.pens.tools[i].1.was_over = t.over;
        match (t.down && t.over, t.held) {
            (true, None) => {
                let canvas = self.app.canvas(t.at.0, t.at.1);
                self.pens.tools[i].1.held = Some(canvas);
                if canvas {
                    self.with_app(true, |app, cx, _| app.pen(cx, &pen(Tip::Down)));
                } else {
                    self.touch_down(PEN_ID, t.at);
                }
            }
            (true, Some(true)) => self.with_app(true, |app, cx, _| app.pen(cx, &pen(Tip::Move))),
            (true, Some(false)) => self.touch_motion(PEN_ID, t.at),
            (false, Some(canvas)) => {
                self.pens.tools[i].1.held = None;
                if canvas {
                    self.with_app(true, |app, cx, _| app.pen(cx, &pen(Tip::Up)));
                } else {
                    self.touch_up(PEN_ID);
                }
            }
            (false, None) if t.over => {
                self.hover = Some(t.at);
                self.handle(Ev::Move(t.at.0, t.at.1));
            }
            _ => {}
        }
        if !t.over && t.was_over {
            self.pens.left = Some(Instant::now());
            self.hover = None;
            self.handle(Ev::Leave);
        }
    }
}

impl Dispatch<ZwpTabletManagerV2, ()> for Host {
    fn event(_: &mut Self, _: &ZwpTabletManagerV2, _: zwp_tablet_manager_v2::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<ZwpTabletSeatV2, ()> for Host {
    fn event(state: &mut Self, _: &ZwpTabletSeatV2, event: zwp_tablet_seat_v2::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            zwp_tablet_seat_v2::Event::TabletAdded { .. } => {
                state.pens.tablets += 1;
                state.app.pen_there(true);
            }
            zwp_tablet_seat_v2::Event::ToolAdded { id } => state.pens.tools.push((id, Tool::default())),
            _ => {}
        }
    }
    wayland_client::event_created_child!(Host, ZwpTabletSeatV2, [
        zwp_tablet_seat_v2::EVT_TABLET_ADDED_OPCODE => (ZwpTabletV2, ()),
        zwp_tablet_seat_v2::EVT_TOOL_ADDED_OPCODE => (ZwpTabletToolV2, ()),
        zwp_tablet_seat_v2::EVT_PAD_ADDED_OPCODE => (ZwpTabletPadV2, ()),
    ]);
}

impl Dispatch<ZwpTabletV2, ()> for Host {
    fn event(state: &mut Self, tablet: &ZwpTabletV2, event: zwp_tablet_v2::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if matches!(event, zwp_tablet_v2::Event::Removed) {
            tablet.destroy();
            state.pens.tablets = state.pens.tablets.saturating_sub(1);
            state.app.pen_there(state.pens.tablets > 0);
        }
    }
}

/// Buttons of a drawing pad: not used.
impl Dispatch<ZwpTabletPadV2, ()> for Host {
    fn event(_: &mut Self, _: &ZwpTabletPadV2, _: zwp_tablet_pad_v2::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
    wayland_client::event_created_child!(Host, ZwpTabletPadV2, [
        zwp_tablet_pad_v2::EVT_GROUP_OPCODE => (ZwpTabletPadGroupV2, ()),
    ]);
}
impl Dispatch<ZwpTabletPadGroupV2, ()> for Host {
    fn event(_: &mut Self, _: &ZwpTabletPadGroupV2, _: zwp_tablet_pad_group_v2::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
    wayland_client::event_created_child!(Host, ZwpTabletPadGroupV2, [
        zwp_tablet_pad_group_v2::EVT_RING_OPCODE => (ZwpTabletPadRingV2, ()),
        zwp_tablet_pad_group_v2::EVT_STRIP_OPCODE => (ZwpTabletPadStripV2, ()),
    ]);
}
impl Dispatch<ZwpTabletPadRingV2, ()> for Host {
    fn event(_: &mut Self, _: &ZwpTabletPadRingV2, _: zwp_tablet_pad_ring_v2::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}
impl Dispatch<ZwpTabletPadStripV2, ()> for Host {
    fn event(_: &mut Self, _: &ZwpTabletPadStripV2, _: zwp_tablet_pad_strip_v2::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<ZwpTabletToolV2, ()> for Host {
    fn event(state: &mut Self, tool: &ZwpTabletToolV2, event: zwp_tablet_tool_v2::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        use zwp_tablet_tool_v2::{ButtonState, Event as E, Type};
        let s = state.buffer_scale as f32;
        let Some(i) = state.pens.tools.iter().position(|t| t.0 == *tool) else { return };
        let ours = matches!(&event, E::ProximityIn { surface, .. } if surface == state.window.wl_surface());
        let t = &mut state.pens.tools[i].1;
        match event {
            E::Type { tool_type: WEnum::Value(k) } => t.eraser = k == Type::Eraser,
            E::ProximityIn { .. } => t.over = ours,
            E::ProximityOut => (t.over, t.barrel) = (false, false),
            E::Down { .. } => t.down = true,
            E::Up => t.down = false,
            E::Motion { x, y } => t.at = (x as f32 * s, y as f32 * s),
            E::Pressure { pressure } => t.pressure = pressure as f32 / 65535.0,
            E::Button { state, .. } => t.barrel = state == WEnum::Value(ButtonState::Pressed),
            E::Frame { .. } => state.pen_frame(i),
            E::Removed => {
                tool.destroy();
                state.pens.tools.remove(i);
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for Host {
    fn event(state: &mut Self, _: &wl_keyboard::WlKeyboard, event: wl_keyboard::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_keyboard::Event::Keymap { format: WEnum::Value(wl_keyboard::KeymapFormat::XkbV1), fd, size } => {
                let keymap = unsafe { xkb::Keymap::new_from_fd(&state.kb.ctx, fd, size as usize, xkb::KEYMAP_FORMAT_TEXT_V1, xkb::KEYMAP_COMPILE_NO_FLAGS) }
                    .ok()
                    .flatten();
                state.kb.state = keymap.as_ref().map(xkb::State::new);
                state.kb.keymap = keymap;
            }
            wl_keyboard::Event::Leave { .. } => state.kb.held = None,
            wl_keyboard::Event::Key { key, state: WEnum::Value(ks), .. } => {
                state.key(key, ks == wl_keyboard::KeyState::Pressed, false);
            }
            wl_keyboard::Event::Modifiers { mods_depressed, mods_latched, mods_locked, group, .. } => {
                if let Some(s) = state.kb.state.as_mut() {
                    s.update_mask(mods_depressed, mods_latched, mods_locked, 0, 0, group);
                }
            }
            wl_keyboard::Event::RepeatInfo { rate, delay } => state.kb.repeat = (rate, delay),
            _ => {}
        }
    }
}

impl ShmHandler for Host {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl ProvidesRegistryState for Host {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState, SeatState];
}

delegate_compositor!(Host);
delegate_output!(Host);
delegate_shm!(Host);
delegate_seat!(Host);
delegate_pointer!(Host);
delegate_xdg_shell!(Host);
delegate_xdg_window!(Host);
delegate_registry!(Host);
delegate_data_device!(Host);

type Actions = wayland_client::protocol::wl_data_device_manager::DndAction;
const URI_LIST: &str = "text/uri-list";

/// The files of a `text/uri-list`.
fn files_in(list: &str) -> Vec<std::path::PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let path = |l: &str| {
        let rest = l.trim().strip_prefix("file://")?;
        let rest = rest[rest.find('/')?..].as_bytes();
        let (mut out, mut i) = (Vec::new(), 0);
        while i < rest.len() {
            let hex = (rest[i] == b'%').then(|| rest.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok())).flatten();
            out.push(hex.unwrap_or(rest[i]));
            i += if hex.is_some() { 3 } else { 1 };
        }
        Some(std::path::PathBuf::from(std::ffi::OsString::from_vec(out)))
    };
    list.lines().filter_map(path).collect()
}

impl Host {
    fn offer(&self) -> Option<DragOffer> {
        self.data_device.as_ref()?.data().drag_offer()
    }

    fn drag_over(&mut self, x: f64, y: f64) {
        let s = self.buffer_scale as f32;
        self.drag_at = (x as f32 * s, y as f32 * s);
        let offer = self.offer().filter(|o| self.app.takes_files() && o.with_mime_types(|m| m.iter().any(|m| m == URI_LIST)));
        if let Some(o) = offer {
            o.accept_mime_type(o.serial, Some(URI_LIST.into()));
            o.set_actions(Actions::Copy | Actions::Move, Actions::Copy);
            self.handle(Ev::DragOver(self.drag_at.0, self.drag_at.1));
            self.dirty = true;
        }
    }
}

impl DataDeviceHandler for Host {
    fn enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wayland_client::protocol::wl_data_device::WlDataDevice, x: f64, y: f64, _: &wl_surface::WlSurface) {
        self.drag_over(x, y);
    }

    fn leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wayland_client::protocol::wl_data_device::WlDataDevice) {
        self.handle(Ev::Leave);
    }

    fn motion(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wayland_client::protocol::wl_data_device::WlDataDevice, x: f64, y: f64) {
        self.drag_over(x, y);
    }

    fn selection(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wayland_client::protocol::wl_data_device::WlDataDevice) {}

    fn drop_performed(&mut self, conn: &Connection, _: &QueueHandle<Self>, _: &wayland_client::protocol::wl_data_device::WlDataDevice) {
        use std::io::Read;
        use std::os::fd::{AsRawFd, OwnedFd};
        let Some(offer) = self.offer().filter(|_| self.app.takes_files()) else { return };
        let Ok(pipe) = offer.receive(URI_LIST.into()) else { return };
        let _ = conn.flush();
        // A list of names comes at once; one that doesn't is given up on.
        let mut file = std::fs::File::from(OwnedFd::from(pipe));
        let (mut bytes, mut buf) = (Vec::new(), [0u8; 8192]);
        loop {
            let mut fd = libc::pollfd { fd: file.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            // SAFETY: one valid pollfd.
            if unsafe { libc::poll(&mut fd, 1, 1500) } <= 0 {
                break;
            }
            match file.read(&mut buf) {
                Ok(n) if n > 0 && bytes.len() < 4 << 20 => bytes.extend_from_slice(&buf[..n]),
                _ => break,
            }
        }
        offer.finish();
        offer.destroy();
        let files = files_in(&String::from_utf8_lossy(&bytes));
        let (x, y) = self.drag_at;
        self.handle(Ev::Drop { x, y, files });
        self.dirty = true;
    }
}

impl DataOfferHandler for Host {
    fn source_actions(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &mut DragOffer, _: Actions) {}
    fn selected_action(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &mut DragOffer, _: Actions) {}
}

/// Never used (the compositor carries what is dragged out), but asked for.
impl DataSourceHandler for Host {
    fn accept_mime(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wayland_client::protocol::wl_data_source::WlDataSource, _: Option<String>) {}
    fn send_request(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wayland_client::protocol::wl_data_source::WlDataSource, _: String, _: WritePipe) {}
    fn cancelled(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wayland_client::protocol::wl_data_source::WlDataSource) {}
    fn dnd_dropped(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wayland_client::protocol::wl_data_source::WlDataSource) {}
    fn dnd_finished(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wayland_client::protocol::wl_data_source::WlDataSource) {}
    fn action(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wayland_client::protocol::wl_data_source::WlDataSource, _: Actions) {}
}
