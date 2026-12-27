//! One app in one xdg toplevel: the compositor draws the title bar (server
//! side decorations), so these windows look and behave like every other
//! one — same bar, buttons, dragging, minimise animation, blur behind.
//!
//! Painting is the shell's own `Scene` rasterised on the CPU into a shared
//! memory buffer. The window background is the theme's glass tint with the
//! glass opacity: the compositor blurs what is behind it, as for kitty.
//! The buffer is only redrawn when something changed: an event, a theme
//! change, or an animation (paced by frame callbacks).

use crate::app::{App, Cursor, Cx, Ev, Fx, Key, Ui};
use leafy_core::layout::Rect;
use leafy_core::theme::Theme;
use leafy_render::software::Canvas;
use leafy_render::{Scene, TextEngine, TextQuad};
use smithay_client_toolkit::reexports::calloop::EventLoop;
use smithay_client_toolkit::reexports::calloop_wayland_source::WaylandSource;
use smithay_client_toolkit::reexports::protocols::wp::cursor_shape::v1::client::wp_cursor_shape_device_v1::{Shape, WpCursorShapeDeviceV1};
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
    prev_sigs: Vec<(u64, [i32; 4])>,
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
    /// notch: files, gallery and music read a whole one as a wheel's).
    fn scroll(&mut self, at: (f32, f32), dx: f32, dy: f32) {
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
        let area = self.area();
        let scale = self.scale();
        let (ctrl, shift) = self.kb.state.as_ref().map_or((false, false), |s| {
            (s.mod_name_is_active(xkb::MOD_NAME_CTRL, xkb::STATE_MODS_EFFECTIVE), s.mod_name_is_active(xkb::MOD_NAME_SHIFT, xkb::STATE_MODS_EFFECTIVE))
        });
        let mut cx = Cx { theme: &self.look.theme, text: &mut self.text, scale, repaint: false, close: false, cursor: self.cursor, ctrl, shift };
        self.app.event(&mut cx, area, &ev);
        let (repaint, close, cursor) = (cx.repaint, cx.close, cx.cursor);
        if close {
            self.app.closing();
            self.exit = true;
        }
        // Hover feedback needs a frame on every move over the window.
        if repaint || matches!(ev, Ev::Move(..) | Ev::Leave | Ev::Down { .. } | Ev::Up { .. }) {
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
        let dt = now.saturating_duration_since(self.last_frame).as_secs_f32().min(0.05);
        self.last_frame = now;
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
        let mut boxes = if resized || self.prev_sigs.is_empty() { vec![full] } else { damage(&self.prev_sigs, &sigs, w, h) };
        self.prev_sigs = sigs;
        // Past the end the content stretches: the app was asked to scroll
        // and nothing moved, there where it did move before.
        let fed = std::mem::take(&mut self.fed);
        let was = self.stretch.shown();
        if self.look.bounce && fed != 0.0 {
            let held = self.touch.is_some_and(|t| t.mode == TouchMode::Scroll);
            if self.stretch.fed(self.glide.at, fed, &boxes, held.then_some(48.0 * scale), self.glide.speed_y(), (w, h)) {
                self.glide.stop();
            }
        }
        self.stretch.tick(dt, self.touch.is_some());
        let stretched = was.or(self.stretch.shown());
        if boxes.is_empty() && stretched.is_none() {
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
fn signatures(scene: &Scene) -> Vec<(u64, [i32; 4])> {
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
        match cmd {
            Cmd::Glass(c) => {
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
                }
                rect(&mut h, c.rect);
                corners(&mut h, c.corners);
                c.alpha.to_bits().hash(&mut h);
            }
            Cmd::Text(c) => {
                4u8.hash(&mut h);
                rect(&mut h, c.rect);
                color(&mut h, c.color);
                let end = (c.first + c.vertices) as usize;
                // A glyph is a rectangle: two corners and one colour say it all.
                for q in scene.vertices[(c.first as usize).min(end)..end.min(scene.vertices.len())].chunks_exact(4) {
                    for f in q[0].pos.iter().chain(&q[3].pos).chain(&q[0].uv).chain(&q[3].uv).chain(&q[0].color) {
                        h.write_u32(f.to_bits());
                    }
                }
            }
        }
        let r = cmd.rect();
        let mut b = [(r.x - grow).floor() as i32, (r.y - grow).floor() as i32, (r.right() + grow).ceil() as i32, (r.bottom() + grow).ceil() as i32];
        if let Some(c) = cmd.clip() {
            rect(&mut h, c);
            b = [b[0].max(c.x.floor() as i32), b[1].max(c.y.floor() as i32), b[2].min(c.right().ceil() as i32), b[3].min(c.bottom().ceil() as i32)];
        }
        out.push((h.finish(), b));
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
fn damage(prev: &[(u64, [i32; 4])], next: &[(u64, [i32; 4])], w: i32, h: i32) -> Vec<[i32; 4]> {
    const MAX_BOXES: usize = 4;
    // Closer than this, two boxes are cheaper painted as one.
    const NEAR: i32 = 24;
    // Most frames begin and end like the one before.
    let same = prev.iter().zip(next).take_while(|(a, b)| a == b).count();
    let (prev, next) = (&prev[same..], &next[same..]);
    let same = prev.iter().rev().zip(next.iter().rev()).take_while(|(a, b)| a == b).count();
    let (prev, next) = (&prev[..prev.len() - same], &next[..next.len() - same]);
    let mut count: std::collections::HashMap<(u64, [i32; 4]), i32> = std::collections::HashMap::new();
    for s in prev {
        *count.entry(*s).or_default() += 1;
    }
    for s in next {
        *count.entry(*s).or_default() -= 1;
    }
    let mut boxes: Vec<[i32; 4]> = count
        .into_iter()
        .filter(|(_, n)| *n != 0)
        .map(|((_, b), _)| [b[0].max(0), b[1].max(0), b[2].min(w), b[3].min(h)])
        .filter(|b| b[2] > b[0] && b[3] > b[1])
        .collect();
    let union = |a: [i32; 4], b: [i32; 4]| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])];
    let area = |b: [i32; 4]| (b[2] - b[0]) as i64 * (b[3] - b[1]) as i64;
    let near = |a: [i32; 4], b: [i32; 4]| a[0] - NEAR < b[2] && b[0] - NEAR < a[2] && a[1] - NEAR < b[3] && b[1] - NEAR < a[3];
    // One pass: each change joins the first group it touches (a moving
    // wave is hundreds of dots, so no pairwise search over all of them).
    let mut groups: Vec<[i32; 4]> = Vec::new();
    for b in boxes.drain(..) {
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
    boxes = groups;
    boxes
}

/// The window background: what the compositor's frame lays over the same
/// blur (`decor::window_backdrop` → `panel_glass(container)`), so title bar,
/// border and content read as one sheet. Inactive windows follow the
/// frame's fade and dimming.
#[cfg(test)]
mod tests {
    use super::damage;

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
        let prev = [(1, [10, 10, 20, 20]), (2, [500, 500, 520, 510]), (3, [0, 0, 5, 5])];
        let next = [(9, [12, 10, 22, 20]), (8, [500, 500, 530, 510]), (3, [0, 0, 5, 5])];
        let mut boxes = damage(&prev, &next, 1000, 1000);
        boxes.sort();
        assert_eq!(boxes, vec![[10, 10, 22, 20], [500, 500, 530, 510]]);
        assert!(damage(&prev, &prev, 1000, 1000).is_empty());
        // Many scattered changes come down to a few boxes.
        let scattered: Vec<(u64, [i32; 4])> = (0..20).map(|i| (i, [i as i32 * 45, 0, i as i32 * 45 + 10, 10])).collect();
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
                if &surface == state.window.wl_surface() {
                    state.touch_down(id, (x as f32 * s, y as f32 * s));
                }
            }
            wl_touch::Event::Motion { id, x, y, .. } => state.touch_motion(id, (x as f32 * s, y as f32 * s)),
            wl_touch::Event::Up { id, .. } => state.touch_up(id),
            wl_touch::Event::Cancel => state.touch_cancel(),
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
