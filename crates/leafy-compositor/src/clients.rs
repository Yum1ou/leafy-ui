//! Real client windows.
//!
//! Everything between a Wayland client's `xdg_toplevel` and the window model
//! the shell draws: when a window appears, how big it is, what it is called,
//! how it is asked to close, how popups (menus, drop-downs) are placed, and how
//! the keyboard and pointer reach it.
//!
//! The DRM and the nested backend both go through this module, so they behave
//! the same way — and so a headless test client can drive it (see `e2e`).
//!
//! The model in short:
//! * A toplevel becomes a window when it first attaches a buffer (not when the
//!   protocol object is created), and is removed again when it unmaps or is
//!   destroyed. No ghost frames for apps that are still starting up.
//! * The window model owns the geometry. Every tick [`App::sync_toplevels`]
//!   tells each client its size and state (activated / maximized / fullscreen).
//!   A client that cannot honour the size (a dialog with a fixed size, a
//!   minimum size) wins: the frame is resized to what it really drew.
//! * Closing is a request (`xdg_toplevel.close`): the app decides.

use std::time::Instant;
use leafy_core::keys::Code;
use leafy_core::layout::Rect;
use leafy_core::state::WindowId;
use leafy_shell::{Action, Key};
use smithay::backend::input::KeyState;
use smithay::backend::renderer::utils::with_renderer_surface_state;
use smithay::input::keyboard::{FilterResult, Keycode, Keysym};
use smithay::input::pointer::{ButtonEvent, MotionEvent};
use smithay::input::Seat;
use smithay::reexports::wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1 as xdg_decoration;
use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel;
use smithay::reexports::wayland_server::protocol::{wl_output, wl_seat, wl_surface::WlSurface};
use smithay::reexports::wayland_server::Resource;
use smithay::utils::{Logical, Point, Rectangle, Serial, Size, SERIAL_COUNTER};
use smithay::wayland::compositor::with_states;
use smithay::wayland::selection::data_device::set_data_device_focus;
use smithay::wayland::shell::xdg::{
    PopupSurface, PositionerState, SurfaceCachedState, ToplevelStateSet, ToplevelSurface,
    XdgShellHandler, XdgShellState, XdgToplevelSurfaceData,
};

use crate::{session, App};

/// Repeat delay (ms) and rate (keys per second) announced to clients.
/// The longest text the clipboard history keeps, bytes.
const CLIP_MAX: u64 = 256 * 1024;
const REPEAT_DELAY: i32 = 400;
const REPEAT_RATE: i32 = 30;

fn set_flag(states: &mut ToplevelStateSet, state: xdg_toplevel::State, on: bool) {
    if on {
        states.set(state);
    } else {
        states.unset(state);
    }
}

/// `(title, app_id)` as the client set them (empty when it did not).
fn toplevel_strings(surface: &WlSurface) -> (String, String) {
    with_states(surface, |states| {
        states
            .data_map
            .get::<XdgToplevelSurfaceData>()
            .and_then(|data| {
                data.lock()
                    .ok()
                    .map(|d| (d.title.clone().unwrap_or_default(), d.app_id.clone().unwrap_or_default()))
            })
            .unwrap_or_default()
    })
}

/// What the shell shows for a window: never both empty (an empty app id *and*
/// title is how the shell recognises X11 tooltips and does not decorate them).
fn display_strings(title: String, app_id: String) -> (String, String) {
    let app_id = if app_id.is_empty() { "app".to_string() } else { app_id };
    let title = if title.is_empty() {
        if app_id == "app" {
            "Untitled".to_string()
        } else {
            app_id.clone()
        }
    } else {
        title
    };
    (title, app_id)
}

/// Window geometry of a mapped surface, in surface-local logical pixels: what
/// `xdg_surface.set_window_geometry` says, else the whole surface. `None`
/// while no buffer is attached (the surface is not mapped).
pub(crate) fn client_geometry(surface: &WlSurface) -> Option<Rectangle<i32, Logical>> {
    let size = with_renderer_surface_state(surface, |s| s.buffer().and_then(|_| s.surface_size())).flatten()?;
    let whole = Rectangle::new(Point::from((0, 0)), size);
    let set = with_states(surface, |states| {
        states.cached_state.get::<SurfaceCachedState>().current().geometry
    });
    Some(match set {
        Some(g) if g.size.w > 0 && g.size.h > 0 => g,
        _ => whole,
    })
}

/// As good as opaque, but drawn blended: Smithay skips blending where a
/// client says it is opaque.
pub(crate) const BLENDED: f32 = 0.999;

impl App {
    /// Give the seat a keyboard and a pointer. Without them the seat
    /// advertises no input capabilities at all and no client receives a key or
    /// a click — the DRM backend never did this.
    pub(crate) fn init_seat(&mut self) {
        let xkb = session::XkbSettings::detect();
        let added = self
            .seat
            .add_keyboard(xkb.config(), REPEAT_DELAY, REPEAT_RATE)
            .or_else(|err| {
                eprintln!("leafyui: keyboard layout {:?} rejected ({err:?}); using the default", xkb.layout);
                self.seat
                    .add_keyboard(session::XkbSettings::default().config(), REPEAT_DELAY, REPEAT_RATE)
            });
        if let Err(err) = added {
            eprintln!("leafyui: no keyboard: {err:?}");
        }
        self.seat.add_pointer();
        // Touchscreens (Surface): clients get wl_touch, the shell gets the
        // first finger as a mouse (see `touch_down`).
        self.seat.add_touch();
    }

    pub(crate) fn window_id_of(&self, surface: &WlSurface) -> Option<WindowId> {
        self.windows.iter().find(|(s, _)| s == surface).map(|(_, id)| *id)
    }

    pub(crate) fn surface_of_window(&self, id: WindowId) -> Option<&WlSurface> {
        self.windows.iter().find(|(_, w)| *w == id).map(|(s, _)| s)
    }

    pub(crate) fn toplevel_of(&self, surface: &WlSurface) -> Option<ToplevelSurface> {
        self.xdg_shell_state
            .toplevel_surfaces()
            .iter()
            .find(|t| t.wl_surface() == surface)
            .cloned()
    }

    pub(crate) fn toplevel_of_window(&self, id: WindowId) -> Option<ToplevelSurface> {
        let surface = self.surface_of_window(id)?.clone();
        self.toplevel_of(&surface)
    }

    // ---- window lifecycle -------------------------------------------------

    /// First commit of a toplevel: answer with the initial configure.
    fn configure_initial(&mut self, toplevel: &ToplevelSurface) {
        let work = self.shell.work_area();
        toplevel.with_pending_state(|state| {
            state.states.set(xdg_toplevel::State::Activated);
            state.bounds = Some(Size::from((work.w as i32, work.h as i32)));
            state.decoration_mode = Some(xdg_decoration::Mode::ServerSide);
        });
        toplevel.send_configure();
    }

    /// The toplevel drew its first buffer: it is a window now.
    fn map_toplevel(&mut self, toplevel: &ToplevelSurface, geometry: Rectangle<i32, Logical>) {
        let surface = toplevel.wl_surface().clone();
        let (title, app_id) = {
            let (t, a) = toplevel_strings(&surface);
            display_strings(t, a)
        };
        // What the client asked for before it was mapped (xdg_toplevel
        // set_maximized / set_fullscreen are only recorded as pending state).
        let (want_max, want_full) = toplevel.with_pending_state(|s| {
            (
                s.states.contains(xdg_toplevel::State::Maximized),
                s.states.contains(xdg_toplevel::State::Fullscreen),
            )
        });
        let id = self.shell.wm.open(&app_id, &title);
        self.windows.push((surface.clone(), id));
        if self.csd_surfaces.contains(&surface) {
            self.shell.wm.set_csd(id, true);
        }
        // A window of one size only is not for the layout to stretch.
        let (min, max) = with_states(&surface, |s| {
            let mut c = s.cached_state.get::<smithay::wayland::shell::xdg::SurfaceCachedState>();
            let c = c.current();
            (c.min_size, c.max_size)
        });
        if min.w > 0 && min.h > 0 && min == max {
            if let Some(w) = self.shell.wm.window_mut(id) {
                w.floating = true;
            }
        }
        let parent = toplevel.parent().and_then(|p| self.window_id_of(&p));
        if toplevel.parent().is_some() {
            self.shell.wm.set_transient(id, true);
        }
        self.shell
            .place_window(id, Some((geometry.size.w as f32, geometry.size.h as f32)));
        if let Some(parent) = parent {
            self.center_over(id, parent);
        }
        if want_full {
            let screen = self.shell.screen_of(id);
            self.shell.wm.set_fullscreen(id, true, screen);
        } else if want_max || (self.shell.config.theme.tablet_mode && parent.is_none()) {
            // Tablet mode (Glitter `tabletMode`): apps open full screen like
            // on Android; dialogs keep their size over their parent.
            let work = self.shell.max_area_of(id);
            self.shell.wm.set_maximized(id, true, work);
        }
        self.client_dirty = true;
        self.sync_toplevels();
    }

    /// Dialogs open centred over the window they belong to.
    fn center_over(&mut self, id: WindowId, parent: WindowId) {
        let (Some(p), Some(w)) = (self.shell.wm.window(parent), self.shell.wm.window(id)) else {
            return;
        };
        let (p, r) = (p.rect, w.rect);
        let work = self.shell.work_area();
        let (border, bar) = self.shell.frame_metrics();
        let x = (p.x + (p.w - r.w) * 0.5).clamp(work.x + border, (work.right() - border - r.w).max(work.x + border));
        let y = (p.y + (p.h - r.h) * 0.5).clamp(work.y + bar, (work.bottom() - border - r.h).max(work.y + bar));
        self.shell.wm.set_rect(id, Rect::new(x, y, r.w, r.h));
    }

    /// The toplevel attached a null buffer (or went away): no window.
    fn unmap_toplevel(&mut self, surface: &WlSurface) {
        if let Some(pos) = self.windows.iter().position(|(s, _)| s == surface) {
            let (_, id) = self.windows.remove(pos);
            self.shell.wm.close(id);
            self.client_dirty = true;
        }
        self.popups.retain(|p| p.get_parent_surface().as_ref() != Some(surface));
    }

    /// A mapped toplevel committed. If it did not follow the last size we
    /// asked for (fixed-size dialog, minimum size), the frame adopts what the
    /// client actually drew so the border never wraps empty space or clips
    /// content.
    fn adopt_client_size(&mut self, toplevel: &ToplevelSurface, id: WindowId, drawn: Size<i32, Logical>) {
        let Some(w) = self.shell.wm.window(id) else {
            return;
        };
        // (An arranged one has the room it has.)
        if w.maximized || w.fullscreen || w.closing || self.shell.wm.is_tiled(id) {
            return;
        }
        let want = Size::<i32, Logical>::from((w.rect.w.round() as i32, w.rect.h.round() as i32));
        if drawn == want {
            return;
        }
        // The client has applied our last configure only when the state it
        // last acknowledged carries the size we want; until then a different
        // size just means it has not caught up.
        let acked = toplevel.current_state().size;
        if acked != Some(want) {
            return;
        }
        let rect = Rect::new(w.rect.x, w.rect.y, drawn.w as f32, drawn.h as f32);
        let work = self.shell.work_area();
        let (border, bar) = self.shell.frame_metrics();
        // Keep the grown frame inside the work area.
        let x = rect.x.clamp(work.x + border, (work.right() - border - rect.w).max(work.x + border));
        let y = rect.y.clamp(work.y + bar, (work.bottom() - border - rect.h).max(work.y + bar));
        self.shell.wm.set_rect(id, Rect::new(x, y, rect.w, rect.h));
    }

    /// Called for every commit of any surface.
    pub(crate) fn surface_committed(&mut self, surface: &WlSurface) {
        let Some(toplevel) = self.toplevel_of(surface) else {
            return;
        };
        if !toplevel.is_initial_configure_sent() {
            self.configure_initial(&toplevel);
            return;
        }
        let geometry = client_geometry(surface);
        match (self.window_id_of(surface), geometry) {
            (None, Some(g)) => self.map_toplevel(&toplevel, g),
            (Some(_), None) => self.unmap_toplevel(surface),
            (Some(id), Some(g)) => self.adopt_client_size(&toplevel, id, g.size),
            (None, None) => {}
        }
    }

    /// Tell every client its size and state. Cheap: Smithay only sends a
    /// configure when something differs from the last one.
    pub(crate) fn sync_toplevels(&mut self) {
        // Windows the shell finished closing (animation done) lose their entry.
        let wm = &self.shell.wm;
        self.windows.retain(|(_, id)| wm.window(*id).is_some());
        let focused = wm.focused();
        let active = wm.active_workspace();
        let work = self.shell.work_area();
        let toplevels: Vec<ToplevelSurface> = self.xdg_shell_state.toplevel_surfaces().to_vec();
        for toplevel in toplevels {
            let Some(id) = self.window_id_of(toplevel.wl_surface()) else {
                continue;
            };
            let Some(w) = self.shell.wm.window(id) else {
                continue;
            };
            let size = (w.rect.w >= 1.0 && w.rect.h >= 1.0)
                .then(|| self.shell.asked_size(w))
                .map(|(w, h)| Size::<i32, Logical>::from((w.round() as i32, h.round() as i32)));
            let activated = focused == Some(id) && w.workspace == active && !w.minimized && !w.closing;
            let (maximized, fullscreen) = (w.maximized, w.fullscreen);
            let tiled = self.shell.wm.is_tiled(id);
            toplevel.with_pending_state(|state| {
                state.size = size;
                state.bounds = Some(Size::from((work.w as i32, work.h as i32)));
                state.decoration_mode = Some(xdg_decoration::Mode::ServerSide);
                set_flag(&mut state.states, xdg_toplevel::State::Activated, activated);
                set_flag(&mut state.states, xdg_toplevel::State::Maximized, maximized);
                set_flag(&mut state.states, xdg_toplevel::State::Fullscreen, fullscreen);
                // Tiled apps fill their room exactly (no whole-cell sizes,
                // no shadow of their own).
                if toplevel.version() >= 2 {
                    use xdg_toplevel::State as S;
                    for side in [S::TiledLeft, S::TiledRight, S::TiledTop, S::TiledBottom] {
                        set_flag(&mut state.states, side, tiled);
                    }
                }
            });
            toplevel.send_pending_configure();
        }
        self.sync_x11();
    }

    /// Android back for Linux apps: a press and release of XF86Back
    /// (evdev `KEY_BACK` 158) in the focused window. Browsers and file
    /// managers go back with it. Sent straight to the client, past the
    /// shell's shortcut filter.
    pub(crate) fn press_back(&mut self) {
        const KEY_BACK: u32 = 158;
        self.press_key(KEY_BACK, false);
    }

    /// Press and release evdev key `code` in the focused app (with Shift
    /// or AltGr held for `typed` characters).
    pub(crate) fn press_key(&mut self, code: u32, shift: bool) {
        self.press_chord(code, if shift { Some(42) } else { None });
    }

    fn press_chord(&mut self, code: u32, modifier: Option<u32>) {
        self.press_held(code, modifier.as_slice());
    }

    fn press_held(&mut self, code: u32, held: &[u32]) {
        self.sync_keyboard_focus();
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };
        let time = self.start_time.elapsed().as_millis() as u32;
        let mut seq: Vec<_> = held.iter().map(|m| (*m, KeyState::Pressed)).collect();
        seq.extend([(code, KeyState::Pressed), (code, KeyState::Released)]);
        seq.extend(held.iter().rev().map(|m| (*m, KeyState::Released)));
        for (key, state) in seq {
            keyboard.input::<(), _>(
                self,
                Keycode::new(key + 8),
                state,
                SERIAL_COUNTER.next_serial(),
                time,
                |_, _, _| FilterResult::Forward,
            );
        }
    }

    /// On-screen keyboard text: through the field's text-input, or as key
    /// presses for apps without it (US/Polish-programmer letters, digits,
    /// punctuation, AltGr Polish letters).
    pub(crate) fn type_text(&mut self, text: &str) {
        if self.text_inputs.commit_string(text) {
            return;
        }
        for ch in text.chars() {
            if let Some((code, m)) = crate::textinput::key_for_char(ch) {
                self.press_chord(code, m);
            }
        }
    }

    /// Text-input changes since the last frame: show, update or hide the
    /// keyboard.
    /// Settings → Input: layout and key repeat on the seat's keyboard, when
    /// they change (both backends call this every tick; a compare is all it
    /// costs).
    pub(crate) fn sync_keyboard_config(&mut self) {
        let cfg = &self.shell.config.input;
        if self.applied_keyboard.as_ref().is_some_and(|a| !a.keyboard_differs(cfg)) {
            return;
        }
        let first = self.applied_keyboard.is_none();
        let cfg = cfg.clone();
        let Some(keyboard) = self.seat.get_keyboard() else { return };
        keyboard.change_repeat_info(cfg.repeat_rate as i32, cfg.repeat_delay as i32);
        // The layout only when one is set (or it was and is cleared): the
        // detected system layout stays otherwise.
        let custom = |c: &leafy_core::config::InputConfig| !c.kb_layout.is_empty() || !c.kb_options.is_empty();
        let had = self.applied_keyboard.as_ref().is_some_and(custom);
        if custom(&cfg) || (had && !first) {
            let mut xkb = session::XkbSettings::detect();
            if !cfg.kb_layout.is_empty() {
                xkb.layout = cfg.kb_layout.clone();
                xkb.variant = cfg.kb_variant.clone();
            }
            if !cfg.kb_options.is_empty() {
                xkb.options = Some(cfg.kb_options.clone());
            }
            if let Err(err) = keyboard.set_xkb_config(self, xkb.config()) {
                eprintln!("leafyui: keyboard layout {:?} rejected ({err:?})", xkb.layout);
            }
        }
        self.applied_keyboard = Some(cfg);
    }

    pub(crate) fn process_text_input(&mut self) {
        let events = std::mem::take(&mut self.text_inputs.events);
        let now = std::time::Instant::now();
        let tapped = self.tapped_at.is_some_and(|t| now.duration_since(t) < std::time::Duration::from_millis(600));
        for event in events {
            match event {
                crate::textinput::Event::Enabled(field, before) => {
                    // Like Android: the keyboard comes up for a tap into the
                    // field, not because an app opened with a focused one.
                    if tapped && self.last_input.wants_osk() {
                        self.shell.osk_show(field.osk_purpose(), field.auto_capital(), before.as_deref());
                        self.tapped_at = None;
                    }
                }
                crate::textinput::Event::Updated(field, before) => {
                    if self.shell.osk.open {
                        self.shell.osk_context(before.as_deref());
                    } else if tapped && self.last_input.wants_osk() {
                        // Tapped into the field again after hiding it.
                        self.shell.osk_show(field.osk_purpose(), field.auto_capital(), before.as_deref());
                        self.tapped_at = None;
                    }
                }
                crate::textinput::Event::Disabled => self.shell.osk_hide(),
            }
        }
        // A tap into an app whose field was already focused (a terminal
        // opened from the dock): it sends nothing new, the keyboard comes up.
        if self.tapped_at.is_some_and(|t| now.duration_since(t) < std::time::Duration::from_millis(600))
            && !self.shell.osk.open
            && self.last_input.wants_osk()
        {
            if let Some((field, before)) = self.text_inputs.active_field() {
                self.shell.osk_show(field.osk_purpose(), field.auto_capital(), before.as_deref());
                self.tapped_at = None;
            }
        }
    }

    /// Ask a window to close. Client windows get `xdg_toplevel.close` and
    /// decide for themselves (an unsaved document can say no); windows
    /// without a client are dropped by the shell.
    pub(crate) fn request_close(&mut self, id: WindowId) {
        if self.close_x11(id) {
            return;
        }
        match self.toplevel_of_window(id) {
            Some(toplevel) => toplevel.send_close(),
            None => {
                self.shell.wm.close_window(id);
            }
        }
    }

    /// Run a shell action; `false` means the session should end.
    pub(crate) fn handle_action(&mut self, action: Action) -> bool {
        if leafy_core::login::on() {
            return session::execute(action, &mut self.shell);
        }
        match action {
            Action::Dropped(files) => {
                self.came_out(files);
                true
            }
            Action::DragFiles(files) => {
                self.drag_files(files);
                true
            }
            Action::Back => {
                self.press_back();
                true
            }
            Action::OskText(text) => {
                self.type_text(&text);
                true
            }
            Action::Insert(text) => {
                self.sync_keyboard_focus();
                if self.text_inputs.commit_string(&text) {
                    return true;
                }
                let copy = self.shell.copy_and_paste(text, true);
                self.handle_action(copy)
            }
            Action::Paste => {
                let app = self.shell.wm.focused().and_then(|id| self.shell.wm.window(id)).map(|w| w.app_id.clone()).unwrap_or_default();
                // Terminals keep Ctrl+V for themselves.
                let terminal = leafy_shell::icons::app_glyph_kind(&app, "") == leafy_shell::icons::AppGlyph::Terminal;
                self.press_held(47, if terminal { &[29, 42] } else { &[29] });
                true
            }
            Action::OskKey(code) => {
                self.press_key(code, false);
                true
            }
            Action::CloseFocused => {
                crate::close_focused_window(self);
                true
            }
            Action::Freeze(id) => {
                self.freeze_window(id);
                true
            }
            Action::CloseWindow(id) => {
                self.request_close(id);
                true
            }
            Action::NotificationClosed { id, reason } => {
                if let Some(daemon) = &self.notifyd {
                    daemon.closed(id, reason);
                }
                true
            }
            Action::Screenshot { region, delay_ms } => {
                self.shell.shot.clear_preview();
                self.screencopy.request(region, delay_ms);
                self.client_dirty = true;
                true
            }
            Action::PickColor { x, y } => {
                self.screencopy.request_color(x, y);
                self.client_dirty = true;
                true
            }
            Action::Macro(line) => {
                self.macro_command(&line);
                true
            }
            Action::NotificationAction { id, key } => {
                if let Some(daemon) = &self.notifyd {
                    daemon.action(id, &key);
                }
                true
            }
            other => session::execute(other, &mut self.shell),
        }
    }

    /// Run a batch of actions; `false` as soon as one asks to quit.
    pub(crate) fn handle_actions(&mut self, actions: impl IntoIterator<Item = Action>) -> bool {
        let mut running = true;
        for action in actions {
            running &= self.handle_action(action);
        }
        running
    }

    /// Frame callbacks: every refresh for windows on screen, once a second
    /// for the rest (`protocols::HIDDEN_FRAME_INTERVAL`). `screen_on` false
    /// (backlight off) hides every window.
    pub(crate) fn send_frame_callbacks(&mut self, time: u32, screen_on: bool) {
        let now = Instant::now();
        let hidden_due = now.duration_since(self.hidden_frame_cb) >= crate::protocols::HIDDEN_FRAME_INTERVAL;
        if hidden_due {
            self.hidden_frame_cb = now;
        }
        // On screen = drawn in the last frame, or shown on a recents card.
        // A toplevel that is not a window yet is waiting for its first frame.
        let thumbs = self.shell.window_thumbs();
        for toplevel in self.xdg_shell_state.toplevel_surfaces() {
            let shown = screen_on
                && self
                    .window_id_of(toplevel.wl_surface())
                    .is_none_or(|id| self.drawn_windows.contains(&id) || thumbs.iter().any(|t| t.id == id));
            if shown || hidden_due {
                crate::send_frames_surface_tree(toplevel.wl_surface(), time);
            }
        }
        for popup in &self.popups {
            if screen_on || hidden_due {
                crate::send_frames_surface_tree(popup.wl_surface(), time);
            }
        }
        // X11 windows (Xwayland), the same way, and their menus.
        for (x, id) in &self.xw.managed {
            let Some(surface) = x.wl_surface() else { continue };
            let shown = screen_on && (self.drawn_windows.contains(id) || thumbs.iter().any(|t| t.id == *id));
            if shown || hidden_due {
                crate::send_frames_surface_tree(&surface, time);
            }
        }
        for o in &self.xw.overrides {
            if let (Some(surface), true) = (o.wl_surface(), screen_on || hidden_due) {
                crate::send_frames_surface_tree(&surface, time);
            }
        }
    }

    // ---- geometry ---------------------------------------------------------

    /// Where a window's surface origin (its buffer's top-left) is drawn, in
    /// global logical pixels: the client rect, minus the offset of the window
    /// geometry inside the surface, plus the appear/disappear travel.
    fn window_surface_origin(&self, id: WindowId) -> Option<(f32, f32)> {
        let w = self.shell.wm.window(id)?;
        let t = w.transform(self.shell.config.window_style);
        let surface = self.surface_of_window(id)?;
        let loc = client_geometry(surface).map(|g| g.loc).unwrap_or_default();
        Some((w.rect.x + t.dx - loc.x as f32, w.rect.y + t.dy - loc.y as f32))
    }

    /// Where a window's surface sits with no open/close animation applied.
    pub(crate) fn window_surface_home(&self, id: WindowId) -> Option<(f32, f32)> {
        let w = self.shell.wm.window(id)?;
        let surface = self.surface_of_window(id)?;
        let loc = client_geometry(surface).map(|g| g.loc).unwrap_or_default();
        Some((w.rect.x - loc.x as f32, w.rect.y - loc.y as f32))
    }

    /// Global position of the top-left corner of a surface's window geometry
    /// (what xdg popups are positioned against). Walks up popup parents.
    fn geometry_origin(&self, surface: &WlSurface, depth: u8) -> Option<(i32, i32)> {
        if depth > 8 {
            return None;
        }
        if let Some(id) = self.window_id_of(surface) {
            let (x, y) = self.window_surface_origin(id)?;
            let loc = client_geometry(surface).map(|g| g.loc).unwrap_or_default();
            return Some(((x.round() as i32) + loc.x, (y.round() as i32) + loc.y));
        }
        let popup = self.popups.iter().find(|p| p.wl_surface() == surface)?;
        let parent = popup.get_parent_surface()?;
        let (px, py) = self.geometry_origin(&parent, depth + 1)?;
        let geo = popup.with_pending_state(|s| s.geometry);
        Some((px + geo.loc.x, py + geo.loc.y))
    }

    /// The part of the screen a popup of `parent` may cover, in the parent's
    /// window-geometry coordinates.
    fn popup_target(&self, parent: &WlSurface) -> Rectangle<i32, Logical> {
        let screen = self.shell.full_screen();
        let (ox, oy) = self.geometry_origin(parent, 0).unwrap_or((0, 0));
        Rectangle::new(
            Point::from((screen.x as i32 - ox, screen.y as i32 - oy)),
            Size::from((screen.w as i32, screen.h as i32)),
        )
    }

    /// Surfaces to draw, front to back: popups, then windows by stacking
    /// order, each with an alpha, plus fading copies behind a moving window
    /// when motion blur is on.
    /// The entry of `window_frames` that hides all below it on an output of
    /// `size` pixels: a window in full screen, at rest and not see-through.
    pub(crate) fn solo<E: smithay::backend::renderer::element::Element>(&self, elements: &[E], ranges: &[std::ops::Range<usize>], size: (i32, i32), scale: f64) -> Option<usize> {
        let whole = Rectangle::<i32, smithay::utils::Physical>::from_size(size.into());
        (0..ranges.len().min(self.frame_ids.len())).find(|&i| {
            let full = self.frame_ids[i].and_then(|id| self.shell.wm.window(id)).is_some_and(|w| w.fullscreen);
            full && elements[ranges[i].clone()].iter().any(|e| {
                let at = e.geometry(scale.into()).loc;
                e.opaque_regions(scale.into()).iter().any(|r| Rectangle::new(r.loc + at, r.size).contains_rect(whole))
            })
        })
    }

    /// Windows under entry `i` on `screen` are not on screen after all: they
    /// get a frame a second, like minimized ones.
    pub(crate) fn under_solo(&mut self, i: usize, screen: leafy_core::layout::Rect) {
        let under: Vec<WindowId> = self.frame_ids[i + 1..].iter().flatten().copied().collect();
        let wm = &self.shell.wm;
        self.drawn_windows.retain(|id| {
            let inside = wm.window(*id).is_some_and(|w| w.rect.x >= screen.x && w.rect.y >= screen.y && w.rect.right() <= screen.right() && w.rect.bottom() <= screen.bottom());
            !(under.contains(id) && inside)
        });
    }

    /// The colour of a window that is to become glass: Chromium's background,
    /// which it cannot leave out by itself.
    pub(crate) fn glass_key(&self, id: WindowId) -> Option<[f32; 4]> {
        let w = self.shell.wm.window(id).filter(|w| !w.fullscreen)?;
        let c = leafy_browser::glass_key(&w.app_id, &self.shell.config.browser)?;
        let a = self.shell.theme.glass_coverage().clamp(0.45, 1.0);
        Some([c.r as f32 / 255.0, c.g as f32 / 255.0, c.b as f32 / 255.0, a])
    }

    pub(crate) fn window_frames(&mut self) -> Vec<(WlSurface, (i32, i32), f32)> {
        const GHOSTS: usize = 4;
        let style = self.shell.config.window_style;
        let blur = self.shell.config.motion_blur.clamp(0.0, 2.0);
        let now = std::time::Instant::now();
        let mut out = Vec::with_capacity(self.windows.len() * 2 + self.popups.len());
        // Glass under each entry (only a window's own surface has one).
        self.frame_backdrops.clear();
        self.frame_clips.clear();
        self.frame_shadows.clear();
        self.frame_ids.clear();
        // Locked: no window is drawn, so none shows through the lock card's
        // glass either, and the apps behind it get one frame a second.
        if self.shell.lock.open {
            self.drawn_windows.clear();
            return out;
        }
        let mut seen = Vec::with_capacity(self.windows.len());
        // Smithay wants front-to-back: follow the window manager's stack
        // (bottom-to-top, raised on click/focus) from the top.
        let order: Vec<WindowId> = self.shell.wm.windows().iter().rev().map(|w| w.id).collect();
        let active = self.shell.wm.active_workspace();
        // Tablet recents: the windows give way to their pictures in the cards
        // (and are not drawn at all while it is fully open).
        let fade = self.shell.windows_alpha().clamp(0.0, 1.0);

        // X11 menus and tooltips: above everything, topmost first.
        if fade > 0.01 {
            for (surface, at) in self.x11_overrides().into_iter().rev() {
                out.push((surface, at, fade));
                self.frame_backdrops.push(None);
                self.frame_shadows.push(None);
                self.frame_clips.push(None);
                self.frame_ids.push(None);
            }
        }

        // Popups sit above everything of their window. Newest first.
        for popup in self.popups.iter().rev() {
            let Some(origin) = self.geometry_origin(popup.wl_surface(), 0) else {
                continue;
            };
            // Unmapped or belonging to a window that is not on screen.
            let mut root = popup.get_parent_surface();
            let mut hops = 0;
            let visible = loop {
                let Some(r) = root.clone() else { break false };
                if let Some(id) = self.window_id_of(&r) {
                    break self
                        .shell
                        .wm
                        .window(id)
                        .is_some_and(|w| w.workspace == active && !w.minimized && !w.closing);
                }
                root = self
                    .popups
                    .iter()
                    .find(|p| p.wl_surface() == &r)
                    .and_then(|p| p.get_parent_surface());
                hops += 1;
                if hops > 8 {
                    break false;
                }
            };
            if !visible || fade <= 0.01 {
                continue;
            }
            let own = client_geometry(popup.wl_surface()).map(|g| g.loc).unwrap_or_default();
            out.push((popup.wl_surface().clone(), (origin.0 - own.x, origin.1 - own.y), fade));
            self.frame_backdrops.push(None);
            self.frame_shadows.push(None);
            self.frame_clips.push(None);
            self.frame_ids.push(None);
        }

        for id in &order {
            let Some(surface) = self.surface_of_window(*id).cloned() else {
                continue;
            };
            let Some(window) = self.shell.wm.window(*id) else {
                continue;
            };
            // Drawn deformed: one picture, no glass, no trail (a window going
            // into the dock is drawn although minimized).
            let warped = self.warp_of(*id).map(|p| p.alpha);
            // Windows on other workspaces / minimized ones are not drawn.
            if (window.workspace != active || window.minimized) && warped.is_none() {
                continue;
            }
            let mut t = window.transform(style);
            t.alpha *= fade;
            if let Some(alpha) = warped {
                seen.push(*id);
                self.motion_prev.remove(id);
                out.push((surface.clone(), (window.rect.x.round() as i32, window.rect.y.round() as i32), alpha));
                self.frame_backdrops.push(None);
                self.frame_shadows.push(None);
                self.frame_clips.push(None);
                self.frame_ids.push(Some(*id));
                continue;
            }
            if t.alpha <= 0.01 {
                continue;
            }
            let Some(origin) = self.window_surface_origin(*id) else {
                continue;
            };
            seen.push(*id);
            let delta = match self.motion_prev.get_mut(id) {
                Some(p) if now.duration_since(p.at) < std::time::Duration::from_millis(3) => p.delta,
                Some(p) => {
                    p.delta = (origin.0 - p.pos.0, origin.1 - p.pos.1);
                    p.pos = origin;
                    p.at = now;
                    p.delta
                }
                None => {
                    self.motion_prev
                        .insert(*id, crate::MotionTrack::new(origin, (0.0, 0.0), now));
                    (0.0, 0.0)
                }
            };
            let key = self.glass_key(*id);
            out.push((
                surface.clone(),
                (origin.0.round() as i32, origin.1.round() as i32),
                if key.is_some() { t.alpha.min(BLENDED) } else { t.alpha },
            ));
            self.frame_backdrops.push(self.shell.window_backdrop(*id).map(|b| (b, t.alpha, (t.dx, t.dy))));
            self.frame_shadows.push(
                self.shell.window_shadow(*id).map(|sh| crate::window_glass::Shadow::from_shell(&sh, (t.dx, t.dy), t.alpha)),
            );
            let clip = self
                .shell
                .window_content_clip(*id)
                .and_then(|(rect, radii)| crate::window_glass::Clip::new(rect, radii, self.shell.config.glass.squircle, (t.dx, t.dy), 1.0, key));
            self.frame_clips.push(clip);
            self.frame_ids.push(Some(*id));
            let len = (delta.0 * delta.0 + delta.1 * delta.1).sqrt();
            if blur > 0.01 && len > 1.5 {
                // Trail stretches with speed (x blur), capped so a fling
                // doesn't smear across the screen.
                let k = (blur * 1.6).min((140.0 / len).max(0.5));
                for i in 1..=GHOSTS {
                    let f = i as f32 / GHOSTS as f32;
                    let a = t.alpha * 0.30 * blur.min(1.0) * (1.0 - f * 0.75) / (1.0 + len / 90.0);
                    let (gx, gy) = (
                        (origin.0 - delta.0 * k * f * GHOSTS as f32 * 0.5).round(),
                        (origin.1 - delta.1 * k * f * GHOSTS as f32 * 0.5).round(),
                    );
                    out.push((surface.clone(), (gx as i32, gy as i32), a));
                    self.frame_backdrops.push(None);
                    self.frame_shadows.push(None);
                    self.frame_clips.push(clip.map(|c| c.shifted(gx - origin.0.round(), gy - origin.1.round())));
                    self.frame_ids.push(None);
                }
            }
        }
        self.motion_prev.retain(|id, _| seen.contains(id));
        self.drawn_windows = seen;
        out
    }

    /// What is under the pointer: popups first (newest on top), then the
    /// topmost visible window's client area. The surface origin is what
    /// Smithay's pointer focus wants.
    pub(crate) fn surface_at(&self, x: f64, y: f64) -> Option<(Option<WindowId>, WlSurface, Point<f64, Logical>)> {
        for (surface, (ox, oy)) in self.x11_overrides().into_iter().rev() {
            let size = smithay::wayland::compositor::with_states(&surface, |states| {
                states
                    .data_map
                    .get::<smithay::backend::renderer::utils::RendererSurfaceStateUserData>()
                    .and_then(|d| d.lock().ok().and_then(|d| d.surface_size()))
            });
            let Some(size) = size else { continue };
            let (ox, oy) = (ox as f64, oy as f64);
            if x >= ox && y >= oy && x < ox + size.w as f64 && y < oy + size.h as f64 {
                return Some((None, surface, Point::from((ox, oy))));
            }
        }
        for popup in self.popups.iter().rev() {
            let Some((ox, oy)) = self.geometry_origin(popup.wl_surface(), 0) else {
                continue;
            };
            let Some(g) = client_geometry(popup.wl_surface()) else {
                continue; // not mapped yet
            };
            let (ox, oy) = (ox as f64, oy as f64);
            if x >= ox && y >= oy && x < ox + g.size.w as f64 && y < oy + g.size.h as f64 {
                return Some((None, popup.wl_surface().clone(), Point::from((ox - g.loc.x as f64, oy - g.loc.y as f64))));
            }
        }
        self.window_at(x, y).map(|(id, s, o)| (Some(id), s, o))
    }

    /// Topmost visible window whose client area contains the logical point,
    /// with its surface and the surface origin.
    pub(crate) fn window_at(&self, x: f64, y: f64) -> Option<(WindowId, WlSurface, Point<f64, Logical>)> {
        let style = self.shell.config.window_style;
        let active = self.shell.wm.active_workspace();
        for w in self.shell.wm.windows().iter().rev() {
            if w.workspace != active || w.minimized || w.closing {
                continue;
            }
            let t = w.transform(style);
            if t.alpha <= 0.05 {
                continue;
            }
            let (rx, ry) = ((w.rect.x + t.dx) as f64, (w.rect.y + t.dy) as f64);
            if x >= rx && y >= ry && x < rx + w.rect.w as f64 && y < ry + w.rect.h as f64 {
                let surface = self.surface_of_window(w.id)?.clone();
                let (ox, oy) = self.window_surface_origin(w.id)?;
                return Some((w.id, surface, Point::from((ox as f64, oy as f64))));
            }
        }
        None
    }

    /// Surface of the window the window manager considers focused.
    pub(crate) fn focused_surface(&self) -> Option<(WindowId, WlSurface)> {
        let id = self.shell.wm.focused()?;
        let w = self.shell.wm.window(id)?;
        if w.minimized || w.closing || w.workspace != self.shell.wm.active_workspace() {
            return None;
        }
        Some((id, self.surface_of_window(id)?.clone()))
    }

    // ---- input ------------------------------------------------------------

    /// A key event from the backend. The shell sees it first (shortcuts,
    /// launcher, text fields); what it does not claim goes to the focused
    /// client. Returns the action the shell wants run, if any.
    /// `[remap]`: what a key or a button now stands for. `None`: itself.
    /// Let go, it is what it was when pressed.
    fn remapped(&mut self, from: Code, pressed: bool) -> Option<Vec<Code>> {
        let held = self.remap_held.iter().position(|h| h.0 == from);
        if !pressed {
            return held.map(|i| self.remap_held.swap_remove(i).1.into_iter().rev().collect());
        }
        if held.is_some() {
            return Some(Vec::new());
        }
        if self.shell.config.remap.is_empty() || self.shell.keys_raw() {
            return None;
        }
        let to = self.shell.config.remap.iter().find(|r| r.from == from)?.to.clone();
        // A password needs its keys: there one key may stand for another,
        // but none is switched off.
        if (self.shell.lock.open || self.shell.auth.open) && !matches!(to[..], [Code::Key(_)]) {
            return None;
        }
        self.remap_held.push((from, to.clone()));
        Some(to)
    }

    fn send_codes(&mut self, codes: Vec<Code>, pressed: bool, time: u32) -> Option<Action> {
        let mut first = None;
        for c in codes {
            let action = match c {
                Code::Key(k) => self.key_in(Keycode::new(k + 8), if pressed { KeyState::Pressed } else { KeyState::Released }, time),
                Code::Button(b) => {
                    let (x, y) = self.shell.pointer.map(|p| (p.0 as f64, p.1 as f64)).unwrap_or_default();
                    self.button_in(x, y, b, pressed, time)
                }
            };
            match action {
                Some(a) if first.is_some() => self.shell.pending_actions.push(a),
                Some(a) => first = Some(a),
                None => {}
            }
        }
        first
    }

    pub(crate) fn keyboard_input(&mut self, code: Keycode, state: KeyState, time: u32) -> Option<Action> {
        let pressed = state == KeyState::Pressed;
        match self.remapped(Code::Key(code.raw().saturating_sub(8)), pressed) {
            Some(to) => self.send_codes(to, pressed, time),
            None => self.key_in(code, state, time),
        }
    }

    /// A button of a mouse, remapped or not.
    pub(crate) fn pointer_button(&mut self, x: f64, y: f64, button: u32, pressed: bool, time: u32) -> Option<Action> {
        match self.remapped(Code::Button(button), pressed) {
            Some(to) => self.send_codes(to, pressed, time),
            None => self.button_in(x, y, button, pressed, time),
        }
    }

    fn key_in(&mut self, code: Keycode, state: KeyState, time: u32) -> Option<Action> {
        let keyboard = self.seat.get_keyboard()?;
        let pressed = state == KeyState::Pressed;
        if !self.shell.lock.open && !self.shell.auth.open {
            self.macros.note(crate::macros::What::Key(code.raw().saturating_sub(8), pressed));
        }
        if let Some(done) = self.mouse_key_input(code.raw().saturating_sub(8), pressed, time) {
            return done;
        }
        let mut action = None;
        keyboard.input::<(), _>(
            self,
            code,
            state,
            SERIAL_COUNTER.next_serial(),
            time,
            |app, mods, key| {
                app.shell.set_ctrl(mods.ctrl, mods.shift);
                app.shell.set_caps(mods.caps_lock);
                app.shell.set_chord(mods.alt, key.raw_latin_sym_or_raw_current_sym().map(|k| k.raw()));
                if pressed && app.shell.keys_raw() {
                    app.shell.key_passed();
                    return FilterResult::Forward;
                }
                // Ctrl+Alt+F1…F12 (XF86Switch_VT_n in every stock keymap) is
                // the way out to a text console when the desktop misbehaves;
                // it was passed to the shell and then to the focused app.
                let raw = key.modified_sym().raw();
                if (XF86_SWITCH_VT_1..=XF86_SWITCH_VT_12).contains(&raw) {
                    if pressed {
                        app.pending_vt = Some((raw - XF86_SWITCH_VT_1 + 1) as i32);
                    }
                    return FilterResult::Intercept(());
                }
                let handled = match app.shell.key(shell_keysym(key.modified_sym()), pressed) {
                    Key::Unhandled => false,
                    Key::Handled => true,
                    Key::Run(pending) => {
                        action = Some(pending);
                        true
                    }
                };
                // A client must never see the release of a key whose press it
                // did not get (the launcher took Escape, then closed itself:
                // the release is no longer "handled" by anyone).
                let was_taken = app.suppressed_keys.iter().position(|k| *k == code);
                match (pressed, handled, was_taken) {
                    (true, true, _) => {
                        if was_taken.is_none() {
                            app.suppressed_keys.push(code);
                        }
                        FilterResult::Intercept(())
                    }
                    (false, _, Some(at)) => {
                        app.suppressed_keys.swap_remove(at);
                        FilterResult::Intercept(())
                    }
                    // …and the converse: a client that got the press always
                    // gets the release, whatever the shell did with it. Alt,
                    // AltGr and Super releases commit Alt+Tab or toggle the
                    // launcher; intercepting them used to leave the modifier
                    // held in the client (Smithay only sends new modifiers
                    // with a forwarded key), so after one AltGr+a for "ą"
                    // every following letter reached the app as AltGr+letter.
                    (false, _, None) => FilterResult::Forward,
                    (true, false, _) => FilterResult::Forward,
                }
            },
        );
        action
    }

    /// `[access] mouse_keys`: the key moves or clicks the pointer. `None`:
    /// it is an ordinary key.
    fn mouse_key_input(&mut self, evdev: u32, pressed: bool, time: u32) -> Option<Option<Action>> {
        use crate::access::MouseKey;
        let held = self.mouse_keys.down.iter().position(|k| *k == evdev);
        let on = self.shell.config.access.mouse_keys && !self.shell.lock.open && !self.shell.auth.open;
        // What was pressed as a pointer key is let go as one.
        if !(on && pressed) && held.is_none() {
            return None;
        }
        let mods = self.seat.get_keyboard()?.modifier_state();
        if pressed && (mods.logo || mods.ctrl || mods.alt) {
            return None;
        }
        let key = crate::access::mouse_key(evdev)?;
        match held {
            Some(i) if !pressed => drop(self.mouse_keys.down.swap_remove(i)),
            None => self.mouse_keys.down.push(evdev),
            Some(_) => return Some(None),
        }
        Some(match key {
            MouseKey::Move(..) => None,
            MouseKey::Leave => {
                if pressed {
                    self.shell.config.access.mouse_keys = false;
                }
                None
            }
            MouseKey::Button(b) => {
                let at = self.shell.pointer.map(|p| (p.0 as f64, p.1 as f64))?;
                self.button_in(at.0, at.1, b, pressed, time)
            }
        })
    }

    /// Read a text just copied into the shell's history, and take in the one
    /// read before.
    pub(crate) fn poll_clipboard(&mut self) {
        if let Some(rx) = &self.clip_rx {
            match rx.try_recv() {
                Ok(text) => {
                    self.shell.clip_copied(text);
                    self.clip_rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.clip_rx = None,
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        let Some(mime) = self.clip_wanted.take() else { return };
        let Ok((mut from, to)) = std::io::pipe() else { return };
        if smithay::wayland::selection::data_device::request_data_device_client_selection(&self.seat, mime, to.into()).is_err() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.clip_rx = Some(rx);
        // On a thread: the app writes when it likes, or never.
        std::thread::spawn(move || {
            use std::io::Read;
            let mut bytes = Vec::new();
            let _ = (&mut from).take(CLIP_MAX + 1).read_to_end(&mut bytes);
            if bytes.len() as u64 <= CLIP_MAX {
                if let Ok(text) = String::from_utf8(bytes) {
                    let _ = tx.send(text);
                }
            }
        });
    }

    /// Keyboard focus follows the window manager's focused window.
    pub(crate) fn sync_keyboard_focus(&mut self) {
        let target = self.focused_surface();
        let id = target.as_ref().map(|(id, _)| *id);
        if id == self.kb_focus {
            return;
        }
        self.kb_focus = id;
        let surface = target.as_ref().map(|(_, s)| s.clone());
        if let Some(keyboard) = self.seat.get_keyboard() {
            keyboard.set_focus(self, target.map(|(_, s)| s), SERIAL_COUNTER.next_serial());
        }
        // Text fields follow keyboard focus (enter/leave).
        self.text_inputs.set_focus(surface);
    }

    /// The pointer moved to (`x`, `y`) in global logical pixels.
    pub(crate) fn pointer_motion(&mut self, x: f64, y: f64, time: u32) {
        self.macros.note(crate::macros::What::Move(x, y));
        self.shell.pointer_move(x as f32, y as f32);
        self.cursor_motion(x, y);
        let Some(pointer) = self.seat.get_pointer() else {
            return;
        };
        // Over shell UI no client has the pointer (no hover, no wheel).
        let focus = if self.shell.captures_pointer(x as f32, y as f32) {
            None
        } else {
            let under = self.surface_at(x, y);
            // `[wm] focus_follows`: focused, not raised; never mid-drag.
            if let Some((Some(id), _, _)) = under.as_ref().filter(|_| self.shell.config.focus_follows && !pointer.is_grabbed()) {
                if self.shell.wm.focused() != Some(*id) {
                    self.shell.wm.hover(*id);
                    self.sync_keyboard_focus();
                }
            }
            under.map(|(_, surface, origin)| (surface, origin))
        };
        pointer.motion(
            self,
            focus,
            &MotionEvent {
                location: Point::from((x, y)),
                serial: SERIAL_COUNTER.next_serial(),
                time,
            },
        );
        pointer.frame(self);
    }

    /// A pointer button at (`x`, `y`). The shell gets the press first; a press
    /// it claims (a bar widget, a title-bar button, an open panel) never
    /// reaches a client, and neither does the release that belongs to it.
    /// Returns the action the shell produced, if any.
    pub(crate) fn button_in(&mut self, x: f64, y: f64, button: u32, pressed: bool, time: u32) -> Option<Action> {
        self.macros.note(crate::macros::What::Button(button, pressed));
        // Glitter Seg press feedback on both edges (0.955/0.92 squash).
        self.shell.pointer_button(x as f32, y as f32, pressed);
        if button == 0x110 {
            self.held_at(x, y, pressed);
        }
        let mut action = None;
        let consumed = if pressed {
            // A click outside a popup that holds a grab dismisses it, and is
            // used up doing so.
            let dismissed = self.dismiss_popups_outside(x, y);
            // Super holds a window anywhere: left moves, right resizes.
            let held = (!dismissed && matches!(button, 0x110 | 0x111) && self.shell.takes_pointer()).then(|| self.surface_at(x, y)).flatten().and_then(|t| t.0);
            let claimed = if let Some(id) = held {
                self.shell.super_drag(id, button == 0x111, x as f32, y as f32);
                self.shell.wm.raise(id);
                if let Some(pointer) = self.seat.get_pointer() {
                    pointer.motion(self, None, &MotionEvent { location: Point::from((x, y)), serial: SERIAL_COUNTER.next_serial(), time });
                    pointer.frame(self);
                }
                true
            } else if dismissed {
                true
            } else {
                self.shell.pointer_btn = button;
                action = self.shell.click(x as f32, y as f32);
                action.is_some()
            };
            self.press_consumed = claimed;
            claimed
        } else {
            std::mem::take(&mut self.press_consumed)
        };
        if consumed {
            return action;
        }
        if pressed {
            let target = self.surface_at(x, y);
            if let Some((Some(id), _, _)) = target {
                self.shell.wm.focus(id);
                self.shell.wm.raise(id);
                self.sync_keyboard_focus();
            }
            // Pen or pad press inside an app (see `touch_down`).
            if target.is_some() && self.last_input.wants_osk() {
                self.tapped_at = Some(std::time::Instant::now());
            }
        }
        if let Some(pointer) = self.seat.get_pointer() {
            // A window that opened (or moved) under a still pointer has not
            // been entered yet: the press would go to nobody.
            if pressed && !pointer.is_grabbed() {
                let under = self.surface_at(x, y).map(|(_, surface, origin)| (surface, origin));
                if under.as_ref().map(|u| &u.0) != pointer.current_focus().as_ref() {
                    pointer.motion(self, under, &MotionEvent { location: Point::from((x, y)), serial: SERIAL_COUNTER.next_serial(), time });
                    pointer.frame(self);
                }
            }
            pointer.button(
                self,
                &ButtonEvent {
                    serial: SERIAL_COUNTER.next_serial(),
                    time,
                    button,
                    state: if pressed {
                        smithay::backend::input::ButtonState::Pressed
                    } else {
                        smithay::backend::input::ButtonState::Released
                    },
                },
            );
            pointer.frame(self);
        }
        action
    }

    // ---- touch ------------------------------------------------------------

    /// A finger went down at (`x`, `y`) in global logical pixels.
    ///
    /// The first finger is offered to the shell exactly like a mouse press:
    /// shell UI (bar, panels, title bars, the gesture strip) claims it and then
    /// gets its moves and its release as pointer events. A finger the shell
    /// does not claim, and every finger after it, goes to the client under it
    /// as wl_touch, so apps see real multi-touch.
    pub(crate) fn touch_down(&mut self, slot: smithay::backend::input::TouchSlot, x: f64, y: f64, time: u32) -> Option<Action> {
        let id = i32::from(slot);
        self.touching = true;
        self.last_input = crate::InputKind::Touch;
        self.shell.decor.coarse = true;
        // The on-screen keyboard takes every finger on it (fast typing puts
        // a second finger down before the first lifts).
        if self.shell.osk.contains(x as f32, y as f32) {
            self.shell.osk.press(id, x as f32, y as f32, std::time::Instant::now());
            self.osk_touches.push((id, x, y));
            return None;
        }
        if self.touch_shell.is_none() {
            // Tablet mode: a finger at a side edge is Android's back swipe.
            if self.shell.back_edge_at(x as f32, y as f32) {
                self.shell.begin_back(x as f32, y as f32);
                self.touch_shell = Some((id, x, y));
                return None;
            }
            self.shell.pointer_move(x as f32, y as f32);
            let dismissed = self.dismiss_popups_outside(x, y);
            let over_shell = self.shell.captures_pointer(x as f32, y as f32);
            if dismissed || over_shell || self.surface_at(x, y).is_none() {
                self.shell.pointer_button(x as f32, y as f32, true);
                let action = if dismissed { None } else { self.shell.click(x as f32, y as f32) };
                self.touch_shell = Some((id, x, y));
                return action;
            }
            // Title bars and window buttons are drawn by the shell over the
            // window: ask it before the client gets the finger.
            self.shell.pointer_button(x as f32, y as f32, true);
            if let Some(action) = self.shell.click(x as f32, y as f32) {
                self.touch_shell = Some((id, x, y));
                return Some(action);
            }
            self.shell.pointer_button(x as f32, y as f32, false);
        }
        let target = self.surface_at(x, y);
        if let Some((Some(win), _, _)) = target {
            self.shell.wm.focus(win);
            self.shell.wm.raise(win);
            self.sync_keyboard_focus();
        }
        // Only a finger inside the app counts as tapping its text field: the
        // tap on the dock icon that opened a terminal must not bring the
        // keyboard up when the terminal's field takes focus.
        if target.is_some() {
            self.tapped_at = Some(std::time::Instant::now());
        }
        // The app may ask to be moved with this finger (its own title bar).
        if self.client_touch.is_none() {
            self.client_touch = Some((id, x, y));
        }
        if let Some(touch) = self.seat.get_touch() {
            touch.down(
                self,
                target.map(|(_, surface, origin)| (surface, origin)),
                &smithay::input::touch::DownEvent {
                    slot,
                    location: Point::from((x, y)),
                    serial: SERIAL_COUNTER.next_serial(),
                    time,
                },
            );
        }
        None
    }

    pub(crate) fn touch_motion(&mut self, slot: smithay::backend::input::TouchSlot, x: f64, y: f64, time: u32) {
        let id = i32::from(slot);
        if let Some(t) = self.osk_touches.iter_mut().find(|t| t.0 == id) {
            *t = (id, x, y);
            self.shell.osk.motion(id, x as f32, y as f32, std::time::Instant::now());
            return;
        }
        if let Some((shell_id, _, _)) = self.touch_shell {
            if shell_id == id {
                self.touch_shell = Some((id, x, y));
                if self.dragged.is_empty() {
                    self.shell.pointer_move(x as f32, y as f32);
                } else {
                    // Files under the finger: the drag follows the pointer.
                    self.pointer_motion(x, y, time);
                }
                return;
            }
        }
        if let Some(t) = self.client_touch.as_mut().filter(|t| t.0 == id) {
            *t = (id, x, y);
        }
        let focus = self.surface_at(x, y).map(|(_, surface, origin)| (surface, origin));
        if let Some(touch) = self.seat.get_touch() {
            touch.motion(
                self,
                focus,
                &smithay::input::touch::MotionEvent { slot, location: Point::from((x, y)), time },
            );
        }
    }

    pub(crate) fn touch_up(&mut self, slot: smithay::backend::input::TouchSlot, time: u32) {
        let id = i32::from(slot);
        if let Some(i) = self.osk_touches.iter().position(|t| t.0 == id) {
            let (_, x, y) = self.osk_touches.remove(i);
            self.shell.osk.release(id, x as f32, y as f32, std::time::Instant::now());
            return;
        }
        if let Some((shell_id, x, y)) = self.touch_shell {
            if shell_id == id {
                self.touch_shell = None;
                if !self.dragged.is_empty() {
                    self.pointer_button(x, y, 0x110, false, time);
                    return;
                }
                self.shell.pointer_button(x as f32, y as f32, false);
                return;
            }
        }
        if self.client_touch.is_some_and(|t| t.0 == id) {
            self.client_touch = None;
        }
        if let Some(touch) = self.seat.get_touch() {
            touch.up(
                self,
                &smithay::input::touch::UpEvent { slot, serial: SERIAL_COUNTER.next_serial(), time },
            );
        }
    }

    pub(crate) fn touch_frame(&mut self) {
        if let Some(touch) = self.seat.get_touch() {
            touch.frame(self);
        }
    }

    /// libinput gave up on every finger (palm rejection, device gone).
    pub(crate) fn touch_cancel(&mut self) {
        for (id, x, y) in std::mem::take(&mut self.osk_touches) {
            self.shell.osk.release(id, x as f32, y as f32, std::time::Instant::now());
        }
        if let Some((_, x, y)) = self.touch_shell.take() {
            self.shell.pointer_button(x as f32, y as f32, false);
        }
        if let Some(touch) = self.seat.get_touch() {
            touch.cancel(self);
        }
    }

    // ---- popups -----------------------------------------------------------

    /// Dismiss every grabbing popup when a press lands outside all popups.
    /// Returns whether one was dismissed.
    fn dismiss_popups_outside(&mut self, x: f64, y: f64) -> bool {
        if self.popup_grabs.is_empty() {
            return false;
        }
        if matches!(self.surface_at(x, y), Some((None, _, _))) {
            return false; // inside a popup
        }
        let grabs = std::mem::take(&mut self.popup_grabs);
        let mut any = false;
        for popup in &self.popups {
            if grabs.contains(popup.wl_surface()) {
                popup.send_popup_done();
                any = true;
            }
        }
        any
    }

    fn place_popup(&mut self, surface: &PopupSurface, positioner: PositionerState) {
        let target = surface
            .get_parent_surface()
            .map(|parent| self.popup_target(&parent))
            .unwrap_or_else(|| Rectangle::from_size(Size::from((1920, 1080))));
        let geometry = positioner.get_unconstrained_geometry(target);
        surface.with_pending_state(|state| {
            state.geometry = geometry;
            state.positioner = positioner;
        });
    }
}

impl XdgShellHandler for App {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg_shell_state
    }

    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        // The window is created when the client first draws (see
        // `surface_committed`); the initial configure answers its first
        // commit, after it had the chance to set a title and an app id.
        surface.with_pending_state(|state| {
            state.decoration_mode = Some(xdg_decoration::Mode::ServerSide);
        });
    }

    fn new_popup(&mut self, surface: PopupSurface, positioner: PositionerState) {
        self.place_popup(&surface, positioner);
        let _ = surface.send_configure();
        self.popups.push(surface);
    }

    fn grab(&mut self, surface: PopupSurface, _seat: wl_seat::WlSeat, _serial: Serial) {
        self.popup_grabs.push(surface.wl_surface().clone());
    }

    fn reposition_request(&mut self, surface: PopupSurface, positioner: PositionerState, token: u32) {
        self.place_popup(&surface, positioner);
        surface.send_repositioned(token);
    }

    fn popup_destroyed(&mut self, surface: PopupSurface) {
        self.popups.retain(|p| p.wl_surface() != surface.wl_surface());
        self.popup_grabs.retain(|s| s != surface.wl_surface());
        self.client_dirty = true;
    }

    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        self.unmap_toplevel(surface.wl_surface());
    }

    fn title_changed(&mut self, surface: ToplevelSurface) {
        let Some(id) = self.window_id_of(surface.wl_surface()) else {
            return;
        };
        let (title, app_id) = {
            let (t, a) = toplevel_strings(surface.wl_surface());
            display_strings(t, a)
        };
        self.shell.wm.set_title(id, &title);
        self.shell.wm.set_app_id(id, &app_id);
        self.client_dirty = true;
    }

    fn app_id_changed(&mut self, surface: ToplevelSurface) {
        self.title_changed(surface);
    }

    fn parent_changed(&mut self, surface: ToplevelSurface) {
        if let Some(id) = self.window_id_of(surface.wl_surface()) {
            self.shell.wm.set_transient(id, surface.parent().is_some());
        }
    }

    fn maximize_request(&mut self, surface: ToplevelSurface) {
        match self.window_id_of(surface.wl_surface()) {
            Some(id) => {
                let work = self.shell.max_area_of(id);
                self.shell.wm.set_maximized(id, true, work);
                self.sync_toplevels();
            }
            // Not mapped yet: recorded in the pending state, applied at map.
            None => surface.with_pending_state(|s| {
                s.states.set(xdg_toplevel::State::Maximized);
            }),
        }
    }

    fn unmaximize_request(&mut self, surface: ToplevelSurface) {
        match self.window_id_of(surface.wl_surface()) {
            Some(id) => {
                let work = self.shell.work_area_of(id);
                self.shell.wm.set_maximized(id, false, work);
                self.sync_toplevels();
            }
            None => surface.with_pending_state(|s| {
                s.states.unset(xdg_toplevel::State::Maximized);
            }),
        }
    }

    fn fullscreen_request(&mut self, surface: ToplevelSurface, _output: Option<wl_output::WlOutput>) {
        match self.window_id_of(surface.wl_surface()) {
            Some(id) => {
                let screen = self.shell.screen_of(id);
                self.shell.wm.set_fullscreen(id, true, screen);
                self.sync_toplevels();
            }
            None => surface.with_pending_state(|s| {
                s.states.set(xdg_toplevel::State::Fullscreen);
            }),
        }
    }

    fn unfullscreen_request(&mut self, surface: ToplevelSurface) {
        match self.window_id_of(surface.wl_surface()) {
            Some(id) => {
                let screen = self.shell.screen_of(id);
                self.shell.wm.set_fullscreen(id, false, screen);
                self.sync_toplevels();
            }
            None => surface.with_pending_state(|s| {
                s.states.unset(xdg_toplevel::State::Fullscreen);
            }),
        }
    }

    fn minimize_request(&mut self, surface: ToplevelSurface) {
        if let Some(id) = self.window_id_of(surface.wl_surface()) {
            self.shell.wm.set_minimized(id, true);
        }
    }

    /// The app's own title bar (CSD: GTK4, libadwaita, Chromium) was
    /// dragged: the shell moves the window until the button comes up.
    fn move_request(&mut self, surface: ToplevelSurface, _seat: wl_seat::WlSeat, _serial: Serial) {
        self.client_drag(&surface, None);
    }

    /// …or one of its own edges.
    fn resize_request(&mut self, surface: ToplevelSurface, _seat: wl_seat::WlSeat, _serial: Serial, edges: xdg_toplevel::ResizeEdge) {
        use leafy_shell::decor::Zone;
        use xdg_toplevel::ResizeEdge as E;
        let zone = match edges {
            E::Top => Zone::T,
            E::TopLeft => Zone::Tl,
            E::TopRight => Zone::Tr,
            E::Left => Zone::L,
            E::Right => Zone::R,
            E::Bottom => Zone::B,
            E::BottomLeft => Zone::Bl,
            E::BottomRight => Zone::Br,
            _ => return,
        };
        self.client_drag(&surface, Some(zone));
    }
}

impl App {
    fn client_drag(&mut self, surface: &ToplevelSurface, edge: Option<leafy_shell::decor::Zone>) {
        let Some(id) = self.window_id_of(surface.wl_surface()) else { return };
        self.drag_window(id, edge);
    }

    /// Move (or, from `edge`, resize) window `id` with the pointer or finger
    /// that is down, as if its title bar or border had been grabbed.
    pub(crate) fn drag_window(&mut self, id: WindowId, edge: Option<leafy_shell::decor::Zone>) {
        // A finger on the app: the shell takes it over from the client.
        let at = if let (true, Some((slot, x, y))) = (self.touch_shell.is_none(), self.client_touch) {
            if let Some(touch) = self.seat.get_touch() {
                touch.cancel(self);
            }
            self.touch_shell = Some((slot, x, y));
            self.client_touch = None;
            Some((x, y))
        } else {
            // The button that is down stays with the shell: its release
            // ends the drag, and the client loses the pointer meanwhile.
            self.press_consumed = true;
            self.shell.pointer.map(|(x, y)| (x as f64, y as f64))
        };
        let Some((x, y)) = at else { return };
        self.shell.begin_client_drag(id, edge, x as f32, y as f32);
        if let Some(pointer) = self.seat.get_pointer() {
            let time = self.start_time.elapsed().as_millis() as u32;
            pointer.motion(self, None, &MotionEvent { location: Point::from((x, y)), serial: SERIAL_COUNTER.next_serial(), time });
            pointer.frame(self);
        }
    }
}

/// Clipboard follows keyboard focus; the client that gets focus is offered the
/// current selection. Without this copy and paste between windows is dead.
pub(crate) fn focus_changed(app: &mut App, seat: &Seat<App>, focused: Option<&WlSurface>) {
    let client = focused.and_then(|surface| app.dh.get_client(surface.id()).ok());
    set_data_device_focus(&app.dh, seat, client.clone());
    // Middle-click paste follows the same focus.
    smithay::wayland::selection::primary_selection::set_primary_focus(&app.dh, seat, client);
}

const XF86_SWITCH_VT_1: u32 = 0x1008_fe01;
const XF86_SWITCH_VT_12: u32 = 0x1008_fe0c;

/// Keysym handed to the shell's text fields and shortcuts. ASCII and Latin-1
/// keysyms already equal their code points; every other printable character
/// the layout produces (ą, ł, ż, č, ß from AltGr or a national layout) is
/// passed as its Unicode keysym (`0x0100_0000 + code point`), which the shell
/// decodes with `leafy_shell::shell::keysym_char`. Before, the shell only took
/// 0x20..0x7f, so Polish letters could not be typed into search, the lock
/// screen, Notes, Tasks or a rename.
pub(crate) fn shell_keysym(sym: Keysym) -> u32 {
    let raw = sym.raw();
    if raw < 0x100 || raw >= 0x0100_0000 {
        return raw;
    }
    match sym.key_char() {
        Some(c) if !c.is_control() && (c as u32) >= 0xa0 => 0x0100_0000 | c as u32,
        _ => raw,
    }
}
