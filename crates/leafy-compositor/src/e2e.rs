//! Headless end-to-end tests: a real `wayland-client` talks to the real `App`
//! (the compositor state both backends share) over a socket pair.
//!
//! No GPU, no display, no libinput: the test plays the part of the backend —
//! it feeds pointer and key events into `App` the way `udev.rs` does and pumps
//! the Wayland display — while a client thread behaves like a toolkit
//! application (creates windows, draws shm buffers, sets titles, asks for
//! maximize, opens popups, answers configures). What the client *observes*
//! (configure sizes and states, pointer/keyboard events, close requests) and
//! what the shell *ends up with* (windows, titles, geometry, focus) are
//! asserted.
//!
//! What this does not prove: anything about real hardware (DRM, libinput,
//! GPU rendering) or about how a particular toolkit reacts.

use std::io::Write;
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use leafy_core::config::Config;
use leafy_core::layout::Rect;
use leafy_shell::{Action, Shell};
use smithay::input::keyboard::Keycode;
use smithay::reexports::wayland_server::Display;
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{
    wl_buffer, wl_callback, wl_compositor, wl_keyboard, wl_pointer, wl_registry, wl_seat, wl_shm,
    wl_shm_pool, wl_surface, wl_touch,
};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum};
use wayland_protocols::xdg::decoration::zv1::client::{
    zxdg_decoration_manager_v1, zxdg_toplevel_decoration_v1,
};
use wayland_protocols::xdg::shell::client::{xdg_popup, xdg_positioner, xdg_surface, xdg_toplevel, xdg_wm_base};
use wayland_protocols::wp::text_input::zv3::client::{zwp_text_input_manager_v3, zwp_text_input_v3};
use wayland_protocols::wp::fractional_scale::v1::client::{wp_fractional_scale_manager_v1, wp_fractional_scale_v1};
use wayland_protocols::xdg::activation::v1::client::{xdg_activation_token_v1, xdg_activation_v1};

use crate::{App, ClientState};

const POPUP_BASE: usize = 100;

// ---- what the client reports -------------------------------------------------

/// Window `n` is tag `n`; popup `n` is tag `POPUP_BASE + n`.
type Tag = usize;

#[derive(Clone, Debug, PartialEq)]
enum Ev {
    Configure { tag: Tag, w: i32, h: i32, states: Vec<xdg_toplevel::State> },
    Close(Tag),
    Decoration(zxdg_toplevel_decoration_v1::Mode),
    PopupConfigure { tag: Tag, x: i32, y: i32, w: i32, h: i32 },
    PopupDone(Tag),
    PointerEnter { tag: Tag, x: f64, y: f64 },
    PointerLeave(Tag),
    PointerMotion { x: f64, y: f64 },
    PointerButton { button: u32, pressed: bool },
    PointerFrame,
    KeyboardEnter(Tag),
    KeyboardLeave(Tag),
    Key { code: u32, pressed: bool },
    RepeatInfo { rate: i32, delay: i32 },
    SeatCaps { pointer: bool, keyboard: bool },
    TouchCap,
    TouchDown { tag: Tag, id: i32, x: f64, y: f64 },
    TouchMotion { id: i32, x: f64, y: f64 },
    TouchUp { id: i32 },
    TouchFrame,
    /// Interfaces of every global the compositor advertised.
    Globals(Vec<String>),
    TextEnter(Tag),
    TextLeave,
    CommitString(String),
    TextDone(u32),
    /// A frame callback of window `tag` fired.
    FrameDone(Tag),
    /// wl_surface.preferred_buffer_scale (wl_compositor v6).
    BufferScale(Tag, i32),
    /// wp_fractional_scale_v1.preferred_scale, in 120ths.
    FractionalScale(Tag, u32),
}

type Log = Arc<Mutex<Vec<Ev>>>;

// ---- commands the test sends to the client thread --------------------------------

enum Cmd {
    /// Create an xdg_toplevel and do the initial (buffer-less) commit.
    Toplevel {
        title: Option<&'static str>,
        app_id: Option<&'static str>,
        /// Tag of the parent window, for dialogs.
        parent: Option<Tag>,
        /// Ask for client-side decorations (the compositor must override).
        client_side: bool,
    },
    /// Attach a `w`x`h` buffer and commit.
    Draw(Tag, i32, i32),
    /// Attach a null buffer and commit (unmap).
    Unmap(Tag),
    /// Commit without a buffer: the "initial commit" that starts (or
    /// restarts, after an unmap) the configure handshake.
    Commit(Tag),
    SetTitle(Tag, &'static str),
    SetAppId(Tag, &'static str),
    SetMaximized(Tag, bool),
    SetFullscreen(Tag, bool),
    SetMinimized(Tag),
    /// Create a popup of window `parent` and do its initial commit.
    Popup { parent: Tag, anchor: (i32, i32, i32, i32), size: (i32, i32), grab: bool },
    /// Destroy a window (xdg_toplevel + xdg_surface + wl_surface).
    Destroy(Tag),
    Sync,
    /// The focused text field: enable (with a content purpose) and commit.
    TextEnable(zwp_text_input_v3::ContentPurpose),
    TextDisable,
    /// Ask for a frame callback on window `tag` and commit.
    Frame(Tag),
    /// Ask for the window's fractional scale (before its first buffer).
    FractionalScale(Tag),
    /// Get an xdg-activation token and use it to activate window `tag`.
    Activate(Tag),
}

enum Reply {
    Done,
}

// ---- the client ----------------------------------------------------------------

struct Win {
    surface: wl_surface::WlSurface,
    xdg: xdg_surface::XdgSurface,
    top: Option<xdg_toplevel::XdgToplevel>,
    popup: Option<xdg_popup::XdgPopup>,
    deco: Option<zxdg_toplevel_decoration_v1::ZxdgToplevelDecorationV1>,
}

struct Client {
    log: Log,
    compositor: wl_compositor::WlCompositor,
    shm: wl_shm::WlShm,
    wm_base: xdg_wm_base::XdgWmBase,
    deco_mgr: Option<zxdg_decoration_manager_v1::ZxdgDecorationManagerV1>,
    seat: wl_seat::WlSeat,
    text_input: Option<zwp_text_input_v3::ZwpTextInputV3>,
    fractional: Option<wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1>,
    activation: Option<xdg_activation_v1::XdgActivationV1>,
    wins: Vec<Option<Win>>,
    popups: Vec<Option<Win>>,
    /// Buffers must outlive the commit that uses them.
    keep: Vec<(wl_buffer::WlBuffer, std::fs::File)>,
}

impl Client {
    fn push(&self, ev: Ev) {
        self.log.lock().unwrap().push(ev);
    }

    fn tag_of(&self, surface: &wl_surface::WlSurface) -> Tag {
        for (i, w) in self.wins.iter().enumerate() {
            if w.as_ref().is_some_and(|w| &w.surface == surface) {
                return i;
            }
        }
        for (i, w) in self.popups.iter().enumerate() {
            if w.as_ref().is_some_and(|w| &w.surface == surface) {
                return POPUP_BASE + i;
            }
        }
        usize::MAX
    }

    fn win(&self, tag: Tag) -> &Win {
        let slot = if tag >= POPUP_BASE { &self.popups[tag - POPUP_BASE] } else { &self.wins[tag] };
        slot.as_ref().expect("window exists")
    }

    fn draw(&mut self, qh: &QueueHandle<Client>, tag: Tag, w: i32, h: i32) {
        let size = (w * h * 4) as u64;
        let mut file = tempfile::tempfile().unwrap();
        file.set_len(size).unwrap();
        file.write_all(&vec![0x80u8; size as usize]).unwrap();
        let pool = self.shm.create_pool(file.as_fd(), size as i32, qh, ());
        let buffer = pool.create_buffer(0, w, h, w * 4, wl_shm::Format::Argb8888, qh, ());
        pool.destroy();
        let surface = self.win(tag).surface.clone();
        surface.attach(Some(&buffer), 0, 0);
        surface.damage_buffer(0, 0, w, h);
        surface.commit();
        self.keep.push((buffer, file));
    }

    fn run(&mut self, qh: &QueueHandle<Client>, cmd: Cmd) {
        match cmd {
            Cmd::Toplevel { title, app_id, parent, client_side } => {
                let tag = self.wins.len();
                let surface = self.compositor.create_surface(qh, ());
                let xdg = self.wm_base.get_xdg_surface(&surface, qh, tag);
                let top = xdg.get_toplevel(qh, tag);
                if let Some(t) = title {
                    top.set_title(t.into());
                }
                if let Some(a) = app_id {
                    top.set_app_id(a.into());
                }
                if let Some(p) = parent {
                    top.set_parent(self.win(p).top.as_ref());
                }
                let deco = self.deco_mgr.as_ref().map(|m| {
                    let d = m.get_toplevel_decoration(&top, qh, tag);
                    if client_side {
                        d.set_mode(zxdg_toplevel_decoration_v1::Mode::ClientSide);
                    }
                    d
                });
                surface.commit();
                self.wins.push(Some(Win { surface, xdg, top: Some(top), popup: None, deco }));
            }
            Cmd::Draw(tag, w, h) => self.draw(qh, tag, w, h),
            Cmd::Unmap(tag) => {
                let s = self.win(tag).surface.clone();
                s.attach(None, 0, 0);
                s.commit();
            }
            Cmd::Commit(tag) => self.win(tag).surface.commit(),
            Cmd::SetTitle(tag, t) => self.win(tag).top.as_ref().unwrap().set_title(t.into()),
            Cmd::SetAppId(tag, a) => self.win(tag).top.as_ref().unwrap().set_app_id(a.into()),
            Cmd::SetMaximized(tag, on) => {
                let t = self.win(tag).top.as_ref().unwrap();
                if on {
                    t.set_maximized()
                } else {
                    t.unset_maximized()
                }
            }
            Cmd::SetFullscreen(tag, on) => {
                let t = self.win(tag).top.as_ref().unwrap();
                if on {
                    t.set_fullscreen(None)
                } else {
                    t.unset_fullscreen()
                }
            }
            Cmd::SetMinimized(tag) => self.win(tag).top.as_ref().unwrap().set_minimized(),
            Cmd::Popup { parent, anchor, size, grab } => {
                let tag = POPUP_BASE + self.popups.len();
                let surface = self.compositor.create_surface(qh, ());
                let xdg = self.wm_base.get_xdg_surface(&surface, qh, tag);
                let positioner = self.wm_base.create_positioner(qh, ());
                positioner.set_size(size.0, size.1);
                positioner.set_anchor_rect(anchor.0, anchor.1, anchor.2, anchor.3);
                positioner.set_anchor(xdg_positioner::Anchor::BottomLeft);
                positioner.set_gravity(xdg_positioner::Gravity::BottomRight);
                // What GTK and Qt ask for: move the popup instead of letting
                // it leave the screen. (The protocol default is "never adjust".)
                positioner.set_constraint_adjustment(
                    xdg_positioner::ConstraintAdjustment::SlideX
                        | xdg_positioner::ConstraintAdjustment::SlideY
                        | xdg_positioner::ConstraintAdjustment::FlipX
                        | xdg_positioner::ConstraintAdjustment::FlipY,
                );
                let popup = xdg.get_popup(Some(&self.win(parent).xdg), &positioner, qh, tag);
                if grab {
                    popup.grab(&self.seat, 1);
                }
                positioner.destroy();
                surface.commit();
                self.popups.push(Some(Win { surface, xdg, top: None, popup: Some(popup), deco: None }));
            }
            Cmd::Destroy(tag) => {
                let slot = if tag >= POPUP_BASE { &mut self.popups[tag - POPUP_BASE] } else { &mut self.wins[tag] };
                if let Some(w) = slot.take() {
                    if let Some(d) = w.deco {
                        d.destroy();
                    }
                    if let Some(t) = w.top {
                        t.destroy();
                    }
                    if let Some(p) = w.popup {
                        p.destroy();
                    }
                    w.xdg.destroy();
                    w.surface.destroy();
                }
            }
            Cmd::Sync => {}
            Cmd::TextEnable(purpose) => {
                if let Some(ti) = &self.text_input {
                    ti.enable();
                    ti.set_content_type(zwp_text_input_v3::ContentHint::AutoCapitalization, purpose);
                    ti.set_surrounding_text(String::new(), 0, 0);
                    ti.commit();
                }
            }
            Cmd::TextDisable => {
                if let Some(ti) = &self.text_input {
                    ti.disable();
                    ti.commit();
                }
            }
            Cmd::Frame(tag) => {
                let surface = self.win(tag).surface.clone();
                surface.frame(qh, tag);
                surface.commit();
            }
            Cmd::FractionalScale(tag) => {
                let surface = self.win(tag).surface.clone();
                if let Some(m) = &self.fractional {
                    m.get_fractional_scale(&surface, qh, tag);
                }
            }
            Cmd::Activate(tag) => {
                if let Some(a) = &self.activation {
                    let token = a.get_activation_token(qh, tag);
                    token.commit();
                }
            }
        }
    }
}

fn client_main(sock: UnixStream, cmds: Receiver<Cmd>, replies: Sender<Reply>, log: Log) {
    let conn = Connection::from_socket(sock).expect("client connection");
    let (globals, mut queue) = registry_queue_init::<Client>(&conn).expect("registry");
    let qh = queue.handle();
    let mut client = Client {
        log,
        compositor: globals.bind(&qh, 4..=6, ()).expect("wl_compositor"),
        shm: globals.bind(&qh, 1..=1, ()).expect("wl_shm"),
        wm_base: globals.bind(&qh, 1..=6, ()).expect("xdg_wm_base"),
        deco_mgr: globals.bind(&qh, 1..=1, ()).ok(),
        seat: globals.bind(&qh, 5..=7, ()).expect("wl_seat"),
        text_input: None,
        fractional: globals.bind(&qh, 1..=1, ()).ok(),
        activation: globals.bind(&qh, 1..=1, ()).ok(),
        wins: Vec::new(),
        popups: Vec::new(),
        keep: Vec::new(),
    };
    if let Ok(mgr) = globals.bind::<zwp_text_input_manager_v3::ZwpTextInputManagerV3, _, _>(&qh, 1..=1, ()) {
        client.text_input = Some(mgr.get_text_input(&client.seat, &qh, ()));
    }
    queue.roundtrip(&mut client).expect("first roundtrip");
    let interfaces: Vec<String> = globals.contents().with_list(|list| list.iter().map(|g| g.interface.clone()).collect());
    client.push(Ev::Globals(interfaces));
    let _ = replies.send(Reply::Done);
    while let Ok(cmd) = cmds.recv() {
        client.run(&qh, cmd);
        if queue.roundtrip(&mut client).is_err() {
            return;
        }
        let _ = replies.send(Reply::Done);
    }
}

// ---- client-side protocol handling -----------------------------------------------

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Client {
    fn event(_: &mut Self, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}

macro_rules! ignore_events {
    ($($iface:ty, $data:ty;)*) => {$(
        impl Dispatch<$iface, $data> for Client {
            fn event(_: &mut Self, _: &$iface, _: <$iface as Proxy>::Event, _: &$data, _: &Connection, _: &QueueHandle<Self>) {}
        }
    )*};
}

impl Dispatch<wl_callback::WlCallback, Tag> for Client {
    fn event(state: &mut Self, _: &wl_callback::WlCallback, event: wl_callback::Event, tag: &Tag, _: &Connection, _: &QueueHandle<Self>) {
        if let wl_callback::Event::Done { .. } = event {
            state.push(Ev::FrameDone(*tag));
        }
    }
}

impl Dispatch<wl_surface::WlSurface, ()> for Client {
    fn event(state: &mut Self, surface: &wl_surface::WlSurface, event: wl_surface::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let wl_surface::Event::PreferredBufferScale { factor } = event {
            let tag = state.tag_of(surface);
            state.push(Ev::BufferScale(tag, factor));
        }
    }
}

impl Dispatch<wp_fractional_scale_v1::WpFractionalScaleV1, Tag> for Client {
    fn event(state: &mut Self, _: &wp_fractional_scale_v1::WpFractionalScaleV1, event: wp_fractional_scale_v1::Event, tag: &Tag, _: &Connection, _: &QueueHandle<Self>) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
            state.push(Ev::FractionalScale(*tag, scale));
        }
    }
}

impl Dispatch<xdg_activation_token_v1::XdgActivationTokenV1, Tag> for Client {
    fn event(state: &mut Self, _: &xdg_activation_token_v1::XdgActivationTokenV1, event: xdg_activation_token_v1::Event, tag: &Tag, _: &Connection, _: &QueueHandle<Self>) {
        if let xdg_activation_token_v1::Event::Done { token } = event {
            let surface = state.win(*tag).surface.clone();
            if let Some(a) = &state.activation {
                a.activate(token, &surface);
            }
        }
    }
}

ignore_events! {
    wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1, ();
    xdg_activation_v1::XdgActivationV1, ();
    wl_compositor::WlCompositor, ();
    wl_shm::WlShm, ();
    wl_shm_pool::WlShmPool, ();
    wl_buffer::WlBuffer, ();
    xdg_positioner::XdgPositioner, ();
    zxdg_decoration_manager_v1::ZxdgDecorationManagerV1, ();
}

impl Dispatch<xdg_wm_base::XdgWmBase, ()> for Client {
    fn event(_: &mut Self, base: &xdg_wm_base::XdgWmBase, event: xdg_wm_base::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let xdg_wm_base::Event::Ping { serial } = event {
            base.pong(serial);
        }
    }
}

impl Dispatch<xdg_surface::XdgSurface, Tag> for Client {
    fn event(_: &mut Self, xdg: &xdg_surface::XdgSurface, event: xdg_surface::Event, _: &Tag, _: &Connection, _: &QueueHandle<Self>) {
        // A well-behaved client acknowledges every configure.
        if let xdg_surface::Event::Configure { serial } = event {
            xdg.ack_configure(serial);
        }
    }
}

impl Dispatch<xdg_toplevel::XdgToplevel, Tag> for Client {
    fn event(state: &mut Self, _: &xdg_toplevel::XdgToplevel, event: xdg_toplevel::Event, tag: &Tag, _: &Connection, _: &QueueHandle<Self>) {
        match event {
            xdg_toplevel::Event::Configure { width, height, states } => {
                let states = states
                    .chunks_exact(4)
                    .filter_map(|c| xdg_toplevel::State::try_from(u32::from_le_bytes([c[0], c[1], c[2], c[3]])).ok())
                    .collect();
                state.push(Ev::Configure { tag: *tag, w: width, h: height, states });
            }
            xdg_toplevel::Event::Close => state.push(Ev::Close(*tag)),
            _ => {}
        }
    }
}

impl Dispatch<xdg_popup::XdgPopup, Tag> for Client {
    fn event(state: &mut Self, _: &xdg_popup::XdgPopup, event: xdg_popup::Event, tag: &Tag, _: &Connection, _: &QueueHandle<Self>) {
        match event {
            xdg_popup::Event::Configure { x, y, width, height } => {
                state.push(Ev::PopupConfigure { tag: *tag, x, y, w: width, h: height })
            }
            xdg_popup::Event::PopupDone => state.push(Ev::PopupDone(*tag)),
            _ => {}
        }
    }
}

impl Dispatch<zxdg_toplevel_decoration_v1::ZxdgToplevelDecorationV1, Tag> for Client {
    fn event(state: &mut Self, _: &zxdg_toplevel_decoration_v1::ZxdgToplevelDecorationV1, event: zxdg_toplevel_decoration_v1::Event, _: &Tag, _: &Connection, _: &QueueHandle<Self>) {
        if let zxdg_toplevel_decoration_v1::Event::Configure { mode: WEnum::Value(mode) } = event {
            state.push(Ev::Decoration(mode));
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for Client {
    fn event(state: &mut Self, seat: &wl_seat::WlSeat, event: wl_seat::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        if let wl_seat::Event::Capabilities { capabilities: WEnum::Value(caps) } = event {
            let pointer = caps.contains(wl_seat::Capability::Pointer);
            let keyboard = caps.contains(wl_seat::Capability::Keyboard);
            state.push(Ev::SeatCaps { pointer, keyboard });
            if pointer {
                seat.get_pointer(qh, ());
            }
            if keyboard {
                seat.get_keyboard(qh, ());
            }
            if caps.contains(wl_seat::Capability::Touch) {
                state.push(Ev::TouchCap);
                seat.get_touch(qh, ());
            }
        }
    }
}

impl Dispatch<zwp_text_input_manager_v3::ZwpTextInputManagerV3, ()> for Client {
    fn event(_: &mut Self, _: &zwp_text_input_manager_v3::ZwpTextInputManagerV3, _: zwp_text_input_manager_v3::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<zwp_text_input_v3::ZwpTextInputV3, ()> for Client {
    fn event(state: &mut Self, _: &zwp_text_input_v3::ZwpTextInputV3, event: zwp_text_input_v3::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            zwp_text_input_v3::Event::Enter { surface } => {
                let tag = state.tag_of(&surface);
                state.push(Ev::TextEnter(tag));
            }
            zwp_text_input_v3::Event::Leave { .. } => state.push(Ev::TextLeave),
            zwp_text_input_v3::Event::CommitString { text } => state.push(Ev::CommitString(text.unwrap_or_default())),
            zwp_text_input_v3::Event::Done { serial } => state.push(Ev::TextDone(serial)),
            _ => {}
        }
    }
}

impl Dispatch<wl_touch::WlTouch, ()> for Client {
    fn event(state: &mut Self, _: &wl_touch::WlTouch, event: wl_touch::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_touch::Event::Down { surface, id, x, y, .. } => {
                let tag = state.tag_of(&surface);
                state.push(Ev::TouchDown { tag, id, x, y });
            }
            wl_touch::Event::Motion { id, x, y, .. } => state.push(Ev::TouchMotion { id, x, y }),
            wl_touch::Event::Up { id, .. } => state.push(Ev::TouchUp { id }),
            wl_touch::Event::Frame => state.push(Ev::TouchFrame),
            _ => {}
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for Client {
    fn event(state: &mut Self, _: &wl_pointer::WlPointer, event: wl_pointer::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_pointer::Event::Enter { surface, surface_x, surface_y, .. } => {
                let tag = state.tag_of(&surface);
                state.push(Ev::PointerEnter { tag, x: surface_x, y: surface_y });
            }
            wl_pointer::Event::Leave { surface, .. } => {
                let tag = state.tag_of(&surface);
                state.push(Ev::PointerLeave(tag));
            }
            wl_pointer::Event::Motion { surface_x, surface_y, .. } => {
                state.push(Ev::PointerMotion { x: surface_x, y: surface_y })
            }
            wl_pointer::Event::Button { button, state: WEnum::Value(s), .. } => {
                state.push(Ev::PointerButton { button, pressed: s == wl_pointer::ButtonState::Pressed })
            }
            wl_pointer::Event::Frame => state.push(Ev::PointerFrame),
            _ => {}
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for Client {
    fn event(state: &mut Self, _: &wl_keyboard::WlKeyboard, event: wl_keyboard::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        match event {
            wl_keyboard::Event::Enter { surface, .. } => {
                let tag = state.tag_of(&surface);
                state.push(Ev::KeyboardEnter(tag));
            }
            wl_keyboard::Event::Leave { surface, .. } => {
                let tag = state.tag_of(&surface);
                state.push(Ev::KeyboardLeave(tag));
            }
            wl_keyboard::Event::Key { key, state: WEnum::Value(s), .. } => {
                state.push(Ev::Key { code: key, pressed: s == wl_keyboard::KeyState::Pressed })
            }
            wl_keyboard::Event::RepeatInfo { rate, delay } => state.push(Ev::RepeatInfo { rate, delay }),
            _ => {}
        }
    }
}

// ---- the harness: server side + client thread ------------------------------------------

struct Harness {
    display: Display<App>,
    app: App,
    cmds: Option<Sender<Cmd>>,
    replies: Receiver<Reply>,
    log: Log,
    thread: Option<JoinHandle<()>>,
    start: Instant,
    windows_opened: usize,
}

/// One process-wide, empty config directory: `App::new` loads (and, when
/// missing, writes) the user config, and the test must neither read nor touch
/// the real one.
fn hermetic_config_dir() {
    use std::sync::OnceLock;
    static DIR: OnceLock<tempfile::TempDir> = OnceLock::new();
    let dir = DIR.get_or_init(|| tempfile::tempdir().expect("temp dir"));
    std::env::set_var("XDG_CONFIG_HOME", dir.path());
    std::env::set_var("XDG_CACHE_HOME", dir.path());
    // Toasts and volume steps must not chime through the speakers.
    leafy_core::sounds::silence();
}

impl Harness {
    fn new() -> Self {
        hermetic_config_dir();
        let display = Display::<App>::new().expect("display");
        let mut app = App::new(&display.handle());
        // No host probing, no animations: windows are at full opacity at once.
        app.shell = {
            let mut config = Config::default();
            config.modules.clear();
            Shell::new(config)
        };
        app.shell.wm.animations = false;
        app.init_seat();
        app.shell.layout("test", Rect::new(0.0, 0.0, 1280.0, 720.0));
        let (server, client) = UnixStream::pair().expect("socket pair");
        display
            .handle()
            .insert_client(server, Arc::new(ClientState::default()))
            .expect("insert client");
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (reply_tx, reply_rx) = mpsc::channel();
        let log: Log = Arc::default();
        let thread = {
            let log = log.clone();
            std::thread::spawn(move || client_main(client, cmd_rx, reply_tx, log))
        };
        let mut h = Self {
            display,
            app,
            cmds: Some(cmd_tx),
            replies: reply_rx,
            log,
            thread: Some(thread),
            start: Instant::now(),
            windows_opened: 0,
        };
        h.wait(); // the client has bound all globals
        h
    }

    /// What the real backends do each pass: serve clients, keep keyboard focus
    /// and configures in step with the window model.
    fn pump(&mut self) {
        self.display.dispatch_clients(&mut self.app).expect("dispatch");
        self.app.update_surface_outputs();
        self.app.sync_keyboard_focus();
        self.app.sync_toplevels();
        self.display.flush_clients().expect("flush");
    }

    /// An output like a backend's, at `scale`; windows are shown on it.
    fn add_output(&mut self, scale: f64) {
        self.add_output_at(scale, (0, 0));
    }

    /// One more screen, 1280×720 logical, with its top-left at `at`.
    fn add_output_at(&mut self, scale: f64, at: (i32, i32)) {
        let output = smithay::output::Output::new(
            "test".into(),
            smithay::output::PhysicalProperties {
                size: (0, 0).into(),
                subpixel: smithay::output::Subpixel::Unknown,
                make: "test".into(),
                model: "test".into(),
            },
        );
        output.create_global::<App>(&self.display.handle());
        let mode = smithay::output::Mode { size: ((1280.0 * scale) as i32, (720.0 * scale) as i32).into(), refresh: 60_000 };
        output.change_current_state(Some(mode), None, Some(smithay::output::Scale::Fractional(scale)), Some(at.into()));
        self.app.outputs.push(output);
    }

    fn wait(&mut self) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            self.pump();
            match self.replies.try_recv() {
                Ok(Reply::Done) => break,
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => panic!("client thread died; log: {:?}", self.events()),
            }
            assert!(Instant::now() < deadline, "timed out; log: {:?}", self.events());
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Send a command, wait until the client has done it and the compositor's
    /// answers have reached it.
    fn cmd(&mut self, cmd: Cmd) {
        self.cmds.as_ref().unwrap().send(cmd).unwrap();
        self.wait();
        self.settle();
    }

    /// Two empty roundtrips: whatever the compositor sent in reaction to the
    /// last request (a configure after a commit, say) has arrived.
    fn settle(&mut self) {
        for _ in 0..2 {
            self.cmds.as_ref().unwrap().send(Cmd::Sync).unwrap();
            self.wait();
        }
    }

    fn events(&self) -> Vec<Ev> {
        self.log.lock().unwrap().clone()
    }

    fn clear(&mut self) {
        self.log.lock().unwrap().clear();
    }

    fn time(&self) -> u32 {
        self.start.elapsed().as_millis() as u32
    }

    /// A window the way a toolkit makes one: create, wait for the configure,
    /// draw. Returns its tag.
    fn open(&mut self, title: &'static str, app_id: &'static str, size: (i32, i32)) -> Tag {
        let tag = self.windows_opened;
        self.windows_opened += 1;
        self.cmd(Cmd::Toplevel { title: Some(title), app_id: Some(app_id), parent: None, client_side: false });
        self.cmd(Cmd::Draw(tag, size.0, size.1));
        tag
    }

    fn window(&self, title: &str) -> leafy_core::state::Window {
        self.app
            .shell
            .wm
            .windows()
            .iter()
            .find(|w| w.title == title)
            .unwrap_or_else(|| panic!("no window titled {title:?}; have {:?}", self.app.shell.wm.windows().iter().map(|w| &w.title).collect::<Vec<_>>()))
            .clone()
    }

    fn last_configure(&self, tag: Tag) -> Option<(i32, i32, Vec<xdg_toplevel::State>)> {
        self.events().into_iter().rev().find_map(|e| match e {
            Ev::Configure { tag: t, w, h, states } if t == tag => Some((w, h, states)),
            _ => None,
        })
    }

    fn move_pointer(&mut self, x: f64, y: f64) {
        let t = self.time();
        self.app.pointer_motion(x, y, t);
        self.pump();
        self.settle();
    }

    /// Press and release at (x, y); returns the shell actions produced.
    fn click(&mut self, x: f64, y: f64) -> Vec<Action> {
        let mut actions = Vec::new();
        for pressed in [true, false] {
            let t = self.time();
            if let Some(a) = self.app.pointer_button(x, y, 0x110, pressed, t) {
                actions.push(a);
            }
        }
        self.pump();
        self.settle();
        actions
    }

    /// One finger: down at `from`, moved to `to`, lifted. Returns the shell
    /// actions produced.
    fn tap(&mut self, slot: u32, from: (f64, f64), to: (f64, f64)) -> Vec<Action> {
        let slot = smithay::backend::input::TouchSlot::from(Some(slot));
        let mut actions = Vec::new();
        let t = self.time();
        if let Some(a) = self.app.touch_down(slot, from.0, from.1, t) {
            actions.push(a);
        }
        self.app.touch_frame();
        if to != from {
            let t = self.time();
            self.app.touch_motion(slot, to.0, to.1, t);
            self.app.touch_frame();
        }
        let t = self.time();
        self.app.touch_up(slot, t);
        self.app.touch_frame();
        self.pump();
        self.settle();
        actions
    }

    fn key(&mut self, evdev: u32) {
        for state in [smithay::backend::input::KeyState::Pressed, smithay::backend::input::KeyState::Released] {
            let t = self.time();
            // xkb keycodes are evdev + 8.
            if let Some(action) = self.app.keyboard_input(Keycode::new(evdev + 8), state, t) {
                self.app.handle_action(action);
            }
        }
        self.pump();
        self.settle();
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        self.cmds.take(); // ends the client loop
        if let Some(t) = self.thread.take() {
            // The client may be mid-roundtrip: keep serving it until it exits.
            let deadline = Instant::now() + Duration::from_secs(5);
            while !t.is_finished() && Instant::now() < deadline {
                let _ = self.display.dispatch_clients(&mut self.app);
                let _ = self.display.flush_clients();
                std::thread::sleep(Duration::from_millis(1));
            }
            let _ = t.join();
        }
    }
}

// ---- the tests ---------------------------------------------------------------------------

const BTN_LEFT: u32 = 0x110;
const KEY_A: u32 = 30;
const KEY_ESC: u32 = 1;

fn inside(r: Rect, dx: f32, dy: f32) -> (f64, f64) {
    ((r.x + dx) as f64, (r.y + dy) as f64)
}

#[test]
fn the_seat_offers_a_keyboard_and_a_pointer() {
    let mut h = Harness::new();
    h.settle();
    let ev = h.events();
    assert!(
        ev.contains(&Ev::SeatCaps { pointer: true, keyboard: true }),
        "a seat without capabilities delivers no input to any client: {ev:?}"
    );
    assert!(
        ev.iter().any(|e| matches!(e, Ev::RepeatInfo { rate: 30, delay: 400 })),
        "key repeat is announced: {ev:?}"
    );
}

#[test]
fn the_seat_offers_touch_and_a_finger_on_a_window_is_real_touch() {
    let mut h = Harness::new();
    h.open("Dotyk", "x", (640, 400));
    assert!(h.events().contains(&Ev::TouchCap), "the seat advertises touch: {:?}", h.events());
    let r = h.window("Dotyk").rect;
    h.clear();
    let (x, y) = inside(r, 100.0, 80.0);
    let actions = h.tap(3, (x, y), (x + 20.0, y + 10.0));
    assert!(actions.is_empty(), "{actions:?}");
    let ev = h.events();
    let down = ev.iter().find_map(|e| match e {
        Ev::TouchDown { tag: 0, id: 3, x, y } => Some((*x, *y)),
        _ => None,
    });
    let (dx, dy) = down.unwrap_or_else(|| panic!("the client gets wl_touch.down: {ev:?}"));
    assert!((dx - 100.0).abs() < 1.0 && (dy - 80.0).abs() < 1.0, "surface-local: {dx},{dy}");
    assert!(ev.iter().any(|e| matches!(e, Ev::TouchMotion { id: 3, x, .. } if (*x - 120.0).abs() < 1.0)), "{ev:?}");
    assert!(ev.contains(&Ev::TouchUp { id: 3 }) && ev.contains(&Ev::TouchFrame), "{ev:?}");
    assert!(
        !ev.iter().any(|e| matches!(e, Ev::PointerButton { .. })),
        "a finger is not a mouse click for the app: {ev:?}"
    );
    assert!(h.app.touching, "no cursor while touching");
}

#[test]
fn a_finger_on_shell_ui_is_the_shells_and_moves_like_a_mouse() {
    let mut h = Harness::new();
    h.open("Pod palcem", "x", (640, 400));
    let r = h.window("Pod palcem").rect;
    let mut scene = leafy_render::Scene::new();
    h.app.shell.draw(Rect::new(0.0, 0.0, 1280.0, 720.0), &mut scene);
    h.clear();
    // The title bar is the shell's: a drag there moves the window.
    let (x, y) = inside(r, 200.0, -10.0);
    let actions = h.tap(0, (x, y), (x + 60.0, y + 40.0));
    assert_eq!(actions, vec![Action::Handled], "the shell takes the finger");
    assert!(
        !h.events().iter().any(|e| matches!(e, Ev::TouchDown { .. } | Ev::PointerButton { .. })),
        "nothing reaches the client: {:?}",
        h.events()
    );
    let moved = h.window("Pod palcem").rect;
    assert!(
        (moved.x - r.x - 60.0).abs() < 2.0 && (moved.y - r.y - 40.0).abs() < 2.0,
        "the title-bar drag moved the window: {r:?} -> {moved:?}"
    );
    assert!(h.app.touch_shell.is_none(), "the finger is released");
}

#[test]
fn a_second_finger_goes_to_the_app_while_the_first_holds_shell_ui() {
    let mut h = Harness::new();
    h.open("Dwa palce", "x", (640, 400));
    let r = h.window("Dwa palce").rect;
    let mut scene = leafy_render::Scene::new();
    h.app.shell.draw(Rect::new(0.0, 0.0, 1280.0, 720.0), &mut scene);
    h.clear();
    let first = smithay::backend::input::TouchSlot::from(Some(0));
    let second = smithay::backend::input::TouchSlot::from(Some(1));
    let (tx, ty) = inside(r, 200.0, -10.0);
    let t = h.time();
    h.app.touch_down(first, tx, ty, t);
    let (x, y) = inside(r, 50.0, 50.0);
    let t = h.time();
    h.app.touch_down(second, x, y, t);
    h.app.touch_frame();
    let t = h.time();
    h.app.touch_up(second, t);
    h.app.touch_up(first, t);
    h.app.touch_frame();
    h.pump();
    h.settle();
    let ev = h.events();
    assert!(ev.iter().any(|e| matches!(e, Ev::TouchDown { tag: 0, id: 1, .. })), "{ev:?}");
    assert!(!ev.iter().any(|e| matches!(e, Ev::TouchDown { id: 0, .. })), "{ev:?}");
}

#[test]
fn a_swipe_in_from_the_edge_is_back_for_the_app_in_tablet_mode() {
    let mut h = Harness::new();
    h.app.shell.config.theme.tablet_mode = true;
    h.app.shell.layout("test", Rect::new(0.0, 0.0, 1280.0, 720.0));
    h.open("Wstecz", "x", (640, 400));
    assert!(h.events().contains(&Ev::KeyboardEnter(0)));
    h.clear();
    // Too short: nothing.
    h.tap(0, (3.0, 300.0), (30.0, 302.0));
    assert!(h.app.shell.pending_actions.is_empty(), "{:?}", h.app.shell.pending_actions);
    assert!(!h.events().iter().any(|e| matches!(e, Ev::Key { .. } | Ev::TouchDown { .. })), "{:?}", h.events());
    // Past the trigger: XF86Back (evdev 158), press and release.
    let actions = h.tap(0, (3.0, 300.0), (90.0, 305.0));
    assert!(actions.is_empty());
    let pending = std::mem::take(&mut h.app.shell.pending_actions);
    assert_eq!(pending, vec![Action::Back]);
    for a in pending {
        h.app.handle_action(a);
    }
    h.pump();
    h.settle();
    let ev = h.events();
    assert!(ev.contains(&Ev::Key { code: 158, pressed: true }) && ev.contains(&Ev::Key { code: 158, pressed: false }), "{ev:?}");
    assert!(!ev.iter().any(|e| matches!(e, Ev::TouchDown { .. })), "the edge finger is not the app's: {ev:?}");
    // The mouse never starts it: a click at the edge goes to the window.
    h.move_pointer(3.0, 300.0);
    h.clear();
    h.click(3.0, 300.0);
    assert!(h.events().iter().any(|e| matches!(e, Ev::PointerButton { pressed: true, .. })), "{:?}", h.events());
}

#[test]
fn a_finger_on_a_text_field_brings_up_the_keyboard_and_keys_type_into_it() {
    use zwp_text_input_v3::ContentPurpose;
    let mut h = Harness::new();
    h.app.shell.config.theme.tablet_mode = true;
    h.app.shell.layout("test", Rect::new(0.0, 0.0, 1280.0, 720.0));
    h.open("Pole", "x", (640, 400));
    assert!(h.events().contains(&Ev::TextEnter(0)), "the field's client got enter with focus: {:?}", h.events());
    let r = h.window("Pole").rect;
    let work_before = h.app.shell.work_area();
    // The mouse clicks into the field: no keyboard (a real one is at hand).
    h.move_pointer(r.x as f64 + 100.0, r.y as f64 + 100.0);
    h.click(r.x as f64 + 100.0, r.y as f64 + 100.0);
    h.cmd(Cmd::TextEnable(ContentPurpose::Normal));
    h.settle();
    h.app.process_text_input();
    assert!(!h.app.shell.osk.open, "not for the mouse");
    h.cmd(Cmd::TextDisable);
    h.settle();
    h.app.process_text_input();
    // A finger taps into it: the keyboard comes up and the window ends above it.
    h.tap(0, (r.x as f64 + 100.0, r.y as f64 + 100.0), (r.x as f64 + 100.0, r.y as f64 + 100.0));
    h.cmd(Cmd::TextEnable(ContentPurpose::Normal));
    h.settle();
    h.app.process_text_input();
    assert!(h.app.shell.osk.open, "a finger on a text field shows the keyboard");
    assert!(h.app.shell.work_area().h < work_before.h - 200.0, "adjustResize: {:?} -> {:?}", work_before, h.app.shell.work_area());
    // Lay the keyboard out (as a frame would) and finish the slide in.
    let mut scene = leafy_render::Scene::new();
    for _ in 0..90 {
        h.app.shell.tick(std::time::Instant::now(), 1.0 / 60.0);
        scene.clear(1280.0, 720.0);
        h.app.shell.draw(Rect::new(0.0, 0.0, 1280.0, 720.0), &mut scene);
    }
    h.clear();
    let q = h.app.shell.osk.keys.iter().find(|k| k.kind == leafy_shell::osk::KeyKind::Char("q".into())).expect("q key").rect;
    let (qx, qy) = ((q.x + q.w * 0.5) as f64, (q.y + q.h * 0.5) as f64);
    assert!(h.tap(1, (qx, qy), (qx, qy)).is_empty());
    h.app.shell.tick(std::time::Instant::now(), 1.0 / 60.0);
    for a in std::mem::take(&mut h.app.shell.pending_actions) {
        h.app.handle_action(a);
    }
    h.pump();
    h.settle();
    let ev = h.events();
    // An empty field starts a sentence: capital Q, through text-input.
    assert!(ev.contains(&Ev::CommitString("Q".into())), "{ev:?}");
    assert!(ev.iter().any(|e| matches!(e, Ev::TextDone(_))), "{ev:?}");
    assert!(!ev.iter().any(|e| matches!(e, Ev::TouchDown { .. })), "the keyboard's finger is not the app's: {ev:?}");
    // Backspace goes as a key.
    h.clear();
    let b = h.app.shell.osk.keys.iter().find(|k| k.kind == leafy_shell::osk::KeyKind::Backspace).unwrap().rect;
    let (bx, by) = ((b.x + 5.0) as f64, (b.y + 5.0) as f64);
    h.tap(1, (bx, by), (bx, by));
    h.app.shell.tick(std::time::Instant::now(), 1.0 / 60.0);
    for a in std::mem::take(&mut h.app.shell.pending_actions) {
        h.app.handle_action(a);
    }
    h.pump();
    h.settle();
    assert!(h.events().contains(&Ev::Key { code: 14, pressed: true }), "{:?}", h.events());
    // The field goes away: so does the keyboard, and the window gets its room back.
    h.cmd(Cmd::TextDisable);
    h.settle();
    h.app.process_text_input();
    assert!(!h.app.shell.osk.open);
    assert_eq!(h.app.shell.work_area(), work_before);
}

#[test]
fn a_finger_on_the_dock_does_not_bring_up_the_keyboard_for_the_app_it_opens() {
    use zwp_text_input_v3::ContentPurpose;
    let mut h = Harness::new();
    h.app.shell.layout("test", Rect::new(0.0, 0.0, 1280.0, 720.0));
    h.open("Terminal", "x", (640, 400));
    let r = h.window("Terminal").rect;
    // The last finger was on shell UI (the dock icon that opened it).
    h.app.last_input = crate::InputKind::Touch;
    h.app.tapped_at = None;
    h.cmd(Cmd::TextEnable(ContentPurpose::Terminal));
    h.settle();
    h.app.process_text_input();
    assert!(!h.app.shell.osk.open, "a field focused on start waits for a tap");
    // A tap into the terminal: its field is already on, nothing new is sent.
    h.tap(0, (r.x as f64 + 100.0, r.y as f64 + 100.0), (r.x as f64 + 100.0, r.y as f64 + 100.0));
    h.settle();
    h.app.process_text_input();
    assert!(h.app.shell.osk.open, "tapping the app brings the keyboard up");
}

#[test]
fn recents_puts_the_apps_on_cards_a_flick_closes_one_and_a_tap_opens_one() {
    let mut h = Harness::new();
    h.app.shell.config.theme.tablet_mode = true;
    let screen = Rect::new(0.0, 0.0, 1280.0, 720.0);
    h.app.shell.layout("test", screen);
    h.open("Pierwsze", "a", (640, 400));
    h.open("Drugie", "b", (640, 400));
    let first = h.window("Pierwsze").id;
    let second = h.window("Drugie").id;
    h.app.shell.open_recents();
    let mut scene = leafy_render::Scene::new();
    let mut frames = |h: &mut Harness, n: u32| {
        for _ in 0..n {
            h.app.shell.tick(Instant::now(), 1.0 / 60.0);
            scene.clear(1280.0, 720.0);
            h.app.shell.draw(screen, &mut scene);
            std::thread::sleep(Duration::from_millis(2));
        }
    };
    frames(&mut h, 120);
    // Fully open: the windows give way to their pictures on the cards.
    assert!(h.app.window_frames().is_empty(), "windows hidden behind the overview");
    let thumbs = h.app.shell.window_thumbs().to_vec();
    assert_eq!(thumbs.len(), 2, "{thumbs:?}");
    let big = *thumbs.iter().max_by(|a, b| a.rect.w.total_cmp(&b.rect.w)).unwrap();
    assert_eq!(big.id, second, "the last app is the big card");
    let small = *thumbs.iter().find(|t| t.id == first).unwrap();
    // Flick the big card up: its client is asked to close.
    h.clear();
    let (cx, cy) = ((big.clip.x + big.clip.w * 0.5) as f64, (big.clip.y + big.clip.h * 0.5) as f64);
    h.tap(0, (cx, cy), (cx, cy - 300.0));
    let pending = std::mem::take(&mut h.app.shell.pending_actions);
    assert_eq!(pending, vec![Action::CloseWindow(second)], "{pending:?}");
    for a in pending {
        h.app.handle_action(a);
    }
    h.pump();
    h.settle();
    assert!(h.events().contains(&Ev::Close(1)), "{:?}", h.events());
    assert!(!h.events().iter().any(|e| matches!(e, Ev::TouchDown { .. })), "the overview's finger is not the app's");
    // A tap on the other card brings it back and closes the overview.
    let (sx, sy) = ((small.clip.x + small.clip.w * 0.5) as f64, (small.clip.y + small.clip.h * 0.7) as f64);
    h.tap(0, (sx, sy), (sx, sy));
    assert!(!h.app.shell.tablet.recents_open);
    assert_eq!(h.app.shell.wm.focused(), Some(first));
    frames(&mut h, 120);
    assert!(h.app.shell.window_thumbs().is_empty(), "no pictures once closed");
    assert!(!h.app.window_frames().is_empty(), "the windows are drawn again");
}

#[test]
fn apps_hear_the_output_scale_before_their_first_frame() {
    let mut h = Harness::new();
    h.add_output(1.5);
    h.cmd(Cmd::Toplevel { title: Some("Ostre"), app_id: Some("sharp"), parent: None, client_side: false });
    h.cmd(Cmd::FractionalScale(0));
    // 1.5 = 180/120, before any buffer: the first frame is already sharp.
    assert!(h.events().contains(&Ev::FractionalScale(0, 180)), "{:?}", h.events());
    h.cmd(Cmd::Draw(0, 640, 400));
    h.settle();
    // Apps without fractional-scale render at 2× and are scaled down.
    assert!(h.events().contains(&Ev::BufferScale(0, 2)), "{:?}", h.events());
}

#[test]
fn a_window_moved_to_a_sharper_screen_renders_at_that_screens_scale() {
    let mut h = Harness::new();
    h.add_output_at(1.0, (0, 0));
    h.add_output_at(2.0, (1280, 0));
    h.cmd(Cmd::Toplevel { title: Some("Wędrowne"), app_id: Some("move"), parent: None, client_side: false });
    h.cmd(Cmd::FractionalScale(0));
    h.cmd(Cmd::Draw(0, 400, 300));
    h.settle();
    let id = h.window("Wędrowne").id;
    h.app.shell.wm.set_rect(id, leafy_core::layout::Rect::new(100.0, 100.0, 400.0, 300.0));
    h.pump();
    h.settle();
    assert!(h.events().contains(&Ev::FractionalScale(0, 120)), "{:?}", h.events());
    h.clear();
    // Dragged onto the 200 % screen: it hears 2× and draws sharp there.
    h.app.shell.wm.set_rect(id, leafy_core::layout::Rect::new(1400.0, 100.0, 400.0, 300.0));
    h.pump();
    h.settle();
    assert!(h.events().contains(&Ev::FractionalScale(0, 240)), "{:?}", h.events());
    assert!(h.events().contains(&Ev::BufferScale(0, 2)), "{:?}", h.events());
}

#[test]
fn a_minimised_app_gets_one_frame_a_second_instead_of_every_refresh() {
    let mut h = Harness::new();
    h.open("Widoczne", "a", (400, 300));
    h.open("Schowane", "b", (400, 300));
    let hidden = h.window("Schowane").id;
    assert!(h.app.shell.wm.set_minimized(hidden, true));
    h.app.hidden_frame_cb = Instant::now();
    h.cmd(Cmd::Frame(0));
    h.cmd(Cmd::Frame(1));
    h.clear();
    // What a render does: decide which windows are on screen.
    let _ = h.app.window_frames();
    h.app.send_frame_callbacks(16, true);
    h.pump();
    h.settle();
    let done: Vec<Ev> = h.events().into_iter().filter(|e| matches!(e, Ev::FrameDone(_))).collect();
    assert_eq!(done, vec![Ev::FrameDone(0)], "only the visible window draws");
    // A second later the hidden one gets its turn (it can still answer).
    h.app.hidden_frame_cb = Instant::now() - Duration::from_secs(2);
    h.app.send_frame_callbacks(32, true);
    h.pump();
    h.settle();
    assert!(h.events().contains(&Ev::FrameDone(1)), "{:?}", h.events());
    // Screen off: nobody draws every refresh.
    h.cmd(Cmd::Frame(0));
    h.clear();
    h.app.send_frame_callbacks(48, false);
    h.pump();
    h.settle();
    assert!(!h.events().contains(&Ev::FrameDone(0)), "{:?}", h.events());
}

#[test]
fn an_activation_token_brings_a_minimised_window_back() {
    let mut h = Harness::new();
    h.open("Przeglądarka", "firefox", (400, 300));
    h.open("Czat", "chat", (400, 300));
    let browser = h.window("Przeglądarka").id;
    assert!(h.app.shell.wm.set_minimized(browser, true));
    // What Firefox does when another app opens a link in it.
    h.cmd(Cmd::Activate(0));
    h.settle();
    assert_eq!(h.app.shell.wm.focused(), Some(browser));
    assert!(!h.window("Przeglądarka").minimized);
}

#[test]
fn the_globals_apps_expect_are_advertised() {
    let mut h = Harness::new();
    h.settle();
    let globals = h
        .events()
        .into_iter()
        .find_map(|e| match e {
            Ev::Globals(g) => Some(g),
            _ => None,
        })
        .expect("the client listed the globals");
    // Windows, decorations, input and the clipboard (copy/paste, middle-click
    // paste, and `wl-copy` / clipboard managers via wlr-data-control).
    for wanted in [
        "wl_compositor",
        "wl_shm",
        "wl_seat",
        "xdg_wm_base",
        "zxdg_decoration_manager_v1",
        "wl_data_device_manager",
        "zwp_primary_selection_device_manager_v1",
        "zwlr_data_control_manager_v1",
        "zwp_text_input_manager_v3",
        // Sharp apps at 150 %, the app's own cursor shapes, links that
        // focus the browser, videos that keep the screen on.
        "wp_viewporter",
        "wp_fractional_scale_manager_v1",
        "wp_cursor_shape_manager_v1",
        "xdg_activation_v1",
        "zwp_idle_inhibit_manager_v1",
    ] {
        assert!(globals.iter().any(|g| g == wanted), "{wanted} missing; have {globals:?}");
    }
}

#[test]
fn a_window_appears_when_the_client_draws_and_carries_its_title() {
    let mut h = Harness::new();
    // Creating the toplevel alone must not produce a window (no ghost frame).
    h.cmd(Cmd::Toplevel { title: Some("Notatki"), app_id: Some("org.test.notes"), parent: None, client_side: false });
    assert_eq!(h.app.shell.wm.windows().len(), 0, "unmapped until the first buffer");
    // …but the initial configure has to arrive so the client can draw.
    assert!(h.last_configure(0).is_some(), "initial configure: {:?}", h.events());

    h.cmd(Cmd::Draw(0, 640, 400));
    let w = h.window("Notatki");
    assert_eq!(w.app_id, "org.test.notes");
    assert_eq!((w.rect.w, w.rect.h), (640.0, 400.0), "keeps the size the client drew");
    // The frame (title bar above the client area) is below the top bar.
    let (border, bar) = h.app.shell.frame_metrics();
    let work = h.app.shell.work_area();
    assert!(w.rect.y - bar >= work.y, "title bar {} below the bar {}", w.rect.y - bar, work.y);
    assert!(w.rect.x - border >= work.x);
    // The frame is really drawn: a title bar exists for this window.
    let mut scene = leafy_render::Scene::new();
    let screen = Rect::new(0.0, 0.0, 1280.0, 720.0);
    h.app.shell.draw(screen, &mut scene);
    let frame = h.app.shell.decor.frame_of(&w, screen, h.app.shell.theme.density.scale);
    assert!(frame.bar, "window has a title bar");
    // It is focused and told so.
    assert_eq!(h.app.shell.wm.focused(), Some(w.id));
    let (cw, ch, states) = h.last_configure(0).unwrap();
    assert_eq!((cw, ch), (640, 400));
    assert!(states.contains(&xdg_toplevel::State::Activated), "{states:?}");
}

#[test]
fn title_and_app_id_changes_reach_the_shell() {
    let mut h = Harness::new();
    h.open("Przed", "org.test.before", (400, 300));
    h.cmd(Cmd::SetTitle(0, "Po zmianie"));
    h.cmd(Cmd::SetAppId(0, "org.test.after"));
    let w = h.window("Po zmianie");
    assert_eq!(w.app_id, "org.test.after");
}

#[test]
fn a_client_that_sets_nothing_still_gets_a_decorated_window() {
    let mut h = Harness::new();
    h.cmd(Cmd::Toplevel { title: None, app_id: None, parent: None, client_side: false });
    h.cmd(Cmd::Draw(0, 320, 200));
    let w = h.app.shell.wm.windows()[0].clone();
    assert!(!(w.title.is_empty() && w.app_id.is_empty()), "the shell hides decorations of windows with neither");
    assert!(w.rect.w > 0.0 && w.rect.h > 0.0);
}

#[test]
fn clients_are_told_to_use_server_side_decorations() {
    let mut h = Harness::new();
    h.cmd(Cmd::Toplevel { title: Some("CSD"), app_id: Some("x"), parent: None, client_side: true });
    let modes: Vec<_> = h.events().into_iter().filter_map(|e| if let Ev::Decoration(m) = e { Some(m) } else { None }).collect();
    assert_eq!(
        modes.last(),
        Some(&zxdg_toplevel_decoration_v1::Mode::ServerSide),
        "a client asking for its own title bar is overruled: {modes:?}"
    );
}

#[test]
fn a_resize_by_the_shell_reaches_the_client_and_a_stubborn_client_wins() {
    let mut h = Harness::new();
    h.open("Rozmiar", "x", (640, 400));
    let id = h.window("Rozmiar").id;
    let r = h.app.shell.wm.window(id).unwrap().rect;

    // The shell resizes (a drag on the title bar, a tiling pass…).
    h.app.shell.wm.set_rect(id, Rect::new(r.x, r.y, 800.0, 500.0));
    h.pump();
    h.settle();
    let (w, hh, _) = h.last_configure(0).unwrap();
    assert_eq!((w, hh), (800, 500), "the client is told its new size");

    // A cooperative client draws at the new size: nothing changes.
    h.cmd(Cmd::Draw(0, 800, 500));
    assert_eq!(h.window("Rozmiar").rect.w, 800.0);

    // A fixed-size dialog ignores it and draws 300x200: the frame follows.
    h.app.shell.wm.set_rect(id, Rect::new(r.x, r.y, 900.0, 600.0));
    h.pump();
    h.settle();
    h.cmd(Cmd::Draw(0, 300, 200));
    let rect = h.window("Rozmiar").rect;
    assert_eq!((rect.w, rect.h), (300.0, 200.0), "the frame wraps what the client really drew");
}

#[test]
fn maximize_fullscreen_and_minimize_requests_are_honoured_and_reversible() {
    let mut h = Harness::new();
    h.open("Duże", "x", (640, 400));
    let before = h.window("Duże").rect;
    let full_work = h.app.shell.work_area();
    let screen = h.app.shell.full_screen();
    let id = h.window("Duże").id;
    let work = h.app.shell.max_area_of(id);
    // The gap of the floating top bar's elements on the sides and below;
    // under the bar its own margin.
    let gap = h.app.shell.window_gap_on(screen);
    assert!(gap > 0.0, "the default bar floats");
    assert_eq!(work, Rect::new(full_work.x + gap, full_work.y, full_work.w - 2.0 * gap, full_work.h - gap));

    h.cmd(Cmd::SetMaximized(0, true));
    let w = h.window("Duże");
    assert!(w.maximized);
    assert_eq!(w.rect, work, "maximized fills the work area (below the top bar) less the bar's gap");
    let (cw, ch, states) = h.last_configure(0).unwrap();
    assert_eq!((cw as f32, ch as f32), (work.w, work.h));
    assert!(states.contains(&xdg_toplevel::State::Maximized), "{states:?}");

    h.cmd(Cmd::SetMaximized(0, false));
    assert_eq!(h.window("Duże").rect, before, "restored to where it was");
    let (_, _, states) = h.last_configure(0).unwrap();
    assert!(!states.contains(&xdg_toplevel::State::Maximized));

    h.cmd(Cmd::SetFullscreen(0, true));
    let w = h.window("Duże");
    assert!(w.fullscreen);
    assert_eq!(w.rect, screen, "fullscreen covers the whole screen");
    let (cw, ch, states) = h.last_configure(0).unwrap();
    assert_eq!((cw as f32, ch as f32), (screen.w, screen.h));
    assert!(states.contains(&xdg_toplevel::State::Fullscreen));
    h.cmd(Cmd::SetFullscreen(0, false));
    assert_eq!(h.window("Duże").rect, before);

    h.cmd(Cmd::SetMinimized(0));
    assert!(h.window("Duże").minimized);
}

#[test]
fn a_toplevel_that_asks_for_maximized_before_it_is_mapped_starts_maximized() {
    let mut h = Harness::new();
    h.cmd(Cmd::Toplevel { title: Some("Start"), app_id: Some("x"), parent: None, client_side: false });
    h.cmd(Cmd::SetMaximized(0, true));
    h.cmd(Cmd::Draw(0, 500, 300));
    assert!(h.window("Start").maximized);
    let id = h.window("Start").id;
    assert_eq!(h.window("Start").rect, h.app.shell.max_area_of(id));
}

#[test]
fn closing_from_the_shell_is_a_request_the_client_answers() {
    let mut h = Harness::new();
    h.open("Zamknij mnie", "x", (400, 300));
    let id = h.window("Zamknij mnie").id;
    h.clear();

    // The title-bar button (or Super+Q) only asks…
    assert!(h.app.handle_action(Action::CloseWindow(id)));
    h.pump();
    h.settle();
    assert!(h.events().contains(&Ev::Close(0)), "xdg_toplevel.close reaches the client: {:?}", h.events());
    assert!(h.app.shell.wm.window(id).is_some(), "the window stays until the client is gone");
    assert!(!h.app.shell.wm.window(id).unwrap().closing);

    // …and the window goes when the client destroys it.
    h.cmd(Cmd::Destroy(0));
    assert!(h.app.shell.wm.window(id).is_none(), "destroyed windows leave the shell");
    assert!(h.app.windows.is_empty());
    assert_eq!(h.app.shell.wm.windows().len(), 0, "no ghost frame");
}

#[test]
fn closing_the_focused_window_with_the_shortcut_asks_it_too() {
    let mut h = Harness::new();
    h.open("A", "x", (400, 300));
    h.open("B", "x", (400, 300));
    h.clear();
    assert_eq!(h.window("B").id, h.app.shell.wm.focused().unwrap());
    assert!(h.app.handle_action(Action::CloseFocused));
    h.pump();
    h.settle();
    assert!(h.events().contains(&Ev::Close(1)), "the focused window (B) is asked: {:?}", h.events());
    assert!(!h.events().contains(&Ev::Close(0)));
}

#[test]
fn unmapping_removes_the_window_and_drawing_again_brings_it_back() {
    let mut h = Harness::new();
    h.open("Znika", "x", (400, 300));
    h.cmd(Cmd::Unmap(0));
    assert_eq!(h.app.shell.wm.windows().len(), 0);
    // Mapping again starts over like a new window: an initial commit, the
    // compositor's configure, then a buffer.
    h.clear();
    h.cmd(Cmd::Commit(0));
    assert!(h.last_configure(0).is_some(), "the initial configure is answered again: {:?}", h.events());
    assert_eq!(h.app.shell.wm.windows().len(), 0, "still unmapped without a buffer");
    h.cmd(Cmd::Draw(0, 400, 300));
    assert_eq!(h.app.shell.wm.windows().len(), 1);
    assert_eq!(h.window("Znika").app_id, "x");
}

#[test]
fn a_dialog_opens_centred_over_its_parent() {
    let mut h = Harness::new();
    h.open("Okno", "x", (800, 500));
    h.cmd(Cmd::Toplevel { title: Some("Dialog"), app_id: Some("x"), parent: Some(0), client_side: false });
    h.cmd(Cmd::Draw(1, 300, 200));
    let (p, d) = (h.window("Okno"), h.window("Dialog"));
    assert!(d.transient, "dialogs are not tiled or listed as apps");
    let (pc, dc) = ((p.rect.x + p.rect.w / 2.0, p.rect.y + p.rect.h / 2.0), (d.rect.x + d.rect.w / 2.0, d.rect.y + d.rect.h / 2.0));
    assert!((pc.0 - dc.0).abs() < 1.5 && (pc.1 - dc.1).abs() < 1.5, "parent centre {pc:?}, dialog centre {dc:?}");
}

#[test]
fn pointer_events_follow_the_window_under_the_cursor_and_are_framed() {
    let mut h = Harness::new();
    h.open("Mysz", "x", (640, 400));
    let r = h.window("Mysz").rect;
    h.clear();

    let (x, y) = inside(r, 30.0, 40.0);
    h.move_pointer(x, y);
    let ev = h.events();
    assert!(
        ev.contains(&Ev::PointerEnter { tag: 0, x: 30.0, y: 40.0 }),
        "enter with surface-local coordinates: {ev:?}"
    );
    assert!(
        ev.contains(&Ev::PointerFrame),
        "pointer events must be closed with wl_pointer.frame or toolkits ignore them: {ev:?}"
    );

    h.clear();
    h.click(x, y);
    let ev = h.events();
    assert!(ev.contains(&Ev::PointerButton { button: BTN_LEFT, pressed: true }), "{ev:?}");
    assert!(ev.contains(&Ev::PointerButton { button: BTN_LEFT, pressed: false }), "{ev:?}");

    // Leaving the window onto the desktop sends a leave.
    h.clear();
    h.move_pointer(2.0, 400.0);
    assert!(h.events().contains(&Ev::PointerLeave(0)), "{:?}", h.events());
}

#[test]
fn a_click_on_the_title_bar_belongs_to_the_shell_not_the_client() {
    let mut h = Harness::new();
    h.open("Pasek", "x", (640, 400));
    let r = h.window("Pasek").rect;
    let mut scene = leafy_render::Scene::new();
    h.app.shell.draw(Rect::new(0.0, 0.0, 1280.0, 720.0), &mut scene);
    h.clear();
    // Middle of the title bar, above the client area.
    let (x, y) = inside(r, 200.0, -10.0);
    let actions = h.click(x, y);
    assert_eq!(actions, vec![Action::Handled], "the shell takes the press");
    assert!(
        !h.events().iter().any(|e| matches!(e, Ev::PointerButton { .. })),
        "neither the press nor its release is forwarded: {:?}",
        h.events()
    );
}

#[test]
fn top_bar_clicks_never_reach_a_window_behind_them() {
    let mut h = Harness::new();
    h.open("Pod paskiem", "x", (640, 400));
    // A maximized window sits right under the bar.
    h.cmd(Cmd::SetMaximized(0, true));
    let bar = h
        .app
        .shell
        .bars
        .iter()
        .find(|b| b.spec.edge == leafy_core::layout::Edge::Top)
        .expect("top bar")
        .drawn_rect();
    let mut scene = leafy_render::Scene::new();
    h.app.shell.draw(Rect::new(0.0, 0.0, 1280.0, 720.0), &mut scene);
    h.clear();
    let (x, y) = ((bar.x + bar.w / 2.0) as f64, (bar.y + bar.h / 2.0) as f64);
    h.move_pointer(x, y);
    assert!(
        !h.events().iter().any(|e| matches!(e, Ev::PointerEnter { .. })),
        "a client under the bar does not get hover: {:?}",
        h.events()
    );
}

#[test]
fn keys_go_to_the_focused_window_and_shell_shortcuts_stay_in_the_shell() {
    let mut h = Harness::new();
    h.open("Klawisze", "x", (640, 400));
    assert!(h.events().contains(&Ev::KeyboardEnter(0)), "keyboard focus follows the new window: {:?}", h.events());
    h.clear();
    h.key(KEY_A);
    assert!(
        h.events().contains(&Ev::Key { code: KEY_A, pressed: true }),
        "a plain key reaches the app: {:?}",
        h.events()
    );

    // With the launcher open, Escape belongs to the shell.
    h.app.shell.open_launcher();
    h.clear();
    h.key(KEY_ESC);
    assert!(
        !h.events().iter().any(|e| matches!(e, Ev::Key { .. })),
        "the launcher swallows Escape: {:?}",
        h.events()
    );
    assert!(!h.app.shell.launcher.open, "…and uses it to close itself");
    // The release of a key the shell took must not leak to the client either,
    // and later keys flow normally again.
    h.clear();
    h.key(KEY_A);
    assert_eq!(
        h.events().iter().filter(|e| matches!(e, Ev::Key { code: KEY_A, .. })).count(),
        2,
        "press and release of an ordinary key: {:?}",
        h.events()
    );
}

#[test]
fn clicking_a_background_window_focuses_and_raises_it() {
    let mut h = Harness::new();
    h.open("Pierwsze", "x", (500, 300));
    h.open("Drugie", "x", (500, 300));
    let (a, b) = (h.window("Pierwsze"), h.window("Drugie"));
    assert_eq!(h.app.shell.wm.focused(), Some(b.id), "the newest window has focus");
    // Cascaded: the first window's top-left corner area is not covered.
    let (x, y) = inside(a.rect, 5.0, 5.0);
    assert!(!(x >= b.rect.x as f64 && y >= b.rect.y as f64), "test geometry: point is outside the second window");
    h.clear();
    h.click(x, y);
    assert_eq!(h.app.shell.wm.focused(), Some(a.id), "focus moved");
    assert_eq!(h.app.shell.wm.windows().last().unwrap().id, a.id, "and it was raised");
    let ev = h.events();
    assert!(ev.contains(&Ev::KeyboardLeave(1)) && ev.contains(&Ev::KeyboardEnter(0)), "keyboard focus moved too: {ev:?}");
    let (_, _, states) = h.last_configure(0).unwrap();
    assert!(states.contains(&xdg_toplevel::State::Activated), "activated state follows focus: {states:?}");
    let (_, _, states_b) = h.last_configure(1).unwrap();
    assert!(!states_b.contains(&xdg_toplevel::State::Activated), "{states_b:?}");
}

#[test]
fn a_popup_is_placed_next_to_its_anchor_and_receives_the_pointer() {
    let mut h = Harness::new();
    h.open("Menu", "x", (640, 400));
    let r = h.window("Menu").rect;
    h.clear();
    // A drop-down below a button at (20, 10) 80x24 inside the window.
    h.cmd(Cmd::Popup { parent: 0, anchor: (20, 10, 80, 24), size: (200, 150), grab: true });
    let configure = h
        .events()
        .into_iter()
        .find_map(|e| match e {
            Ev::PopupConfigure { x, y, w, h, .. } => Some((x, y, w, h)),
            _ => None,
        })
        .expect("popup configure");
    assert_eq!(configure, (20, 34, 200, 150), "anchored under the button");
    h.cmd(Cmd::Draw(POPUP_BASE, 200, 150));
    assert_eq!(h.app.popups.len(), 1);

    // The pointer over the popup goes to the popup, not to the window under it.
    h.clear();
    let (x, y) = inside(r, 40.0, 60.0);
    h.move_pointer(x, y);
    let ev = h.events();
    assert!(ev.iter().any(|e| matches!(e, Ev::PointerEnter { tag, .. } if *tag == POPUP_BASE)), "{ev:?}");
    // Pointer over the window outside the popup goes to the window again.
    h.clear();
    let (x, y) = inside(r, 400.0, 300.0);
    h.move_pointer(x, y);
    assert!(h.events().iter().any(|e| matches!(e, Ev::PointerEnter { tag: 0, .. })), "{:?}", h.events());

    // A click outside a grabbing popup dismisses it and is used up doing so.
    h.clear();
    h.click(x, y);
    let ev = h.events();
    assert!(ev.contains(&Ev::PopupDone(POPUP_BASE)), "popup_done is sent: {ev:?}");
    assert!(!ev.iter().any(|e| matches!(e, Ev::PointerButton { .. })), "the dismissing click is not forwarded: {ev:?}");
    h.cmd(Cmd::Destroy(POPUP_BASE));
    assert!(h.app.popups.is_empty(), "destroyed popups are forgotten");
}

#[test]
fn a_popup_that_would_leave_the_screen_is_moved_back_in() {
    let mut h = Harness::new();
    h.open("Rand", "x", (640, 400));
    let r = h.window("Rand").rect;
    let screen = h.app.shell.full_screen();
    h.clear();
    // Anchor near the bottom-right of the screen: the default placement
    // (below and to the right) would stick out.
    let ax = (screen.right() - r.x - 20.0) as i32;
    let ay = (screen.bottom() - r.y - 10.0) as i32;
    h.cmd(Cmd::Popup { parent: 0, anchor: (ax, ay, 10, 10), size: (300, 200), grab: false });
    let (x, y, w, hh) = h
        .events()
        .into_iter()
        .find_map(|e| match e {
            Ev::PopupConfigure { x, y, w, h, .. } => Some((x, y, w, h)),
            _ => None,
        })
        .expect("popup configure");
    let (gx, gy) = (r.x as i32 + x, r.y as i32 + y);
    assert!(gx >= 0 && gy >= 0, "({gx}, {gy})");
    assert!(gx + w <= screen.right() as i32 + 1, "right edge {} within {}", gx + w, screen.right());
    assert!(gy + hh <= screen.bottom() as i32 + 1, "bottom edge {} within {}", gy + hh, screen.bottom());
}

#[test]
fn a_window_closed_by_the_client_does_not_leave_the_keyboard_on_a_dead_surface() {
    let mut h = Harness::new();
    h.open("Jedno", "x", (400, 300));
    h.open("Drugie", "x", (400, 300));
    h.cmd(Cmd::Destroy(1));
    assert_eq!(h.app.shell.wm.windows().len(), 1);
    h.clear();
    h.key(KEY_A);
    assert!(
        h.events().contains(&Ev::Key { code: KEY_A, pressed: true }),
        "focus fell back to the remaining window: {:?}",
        h.events()
    );
}

#[test]
fn a_dragged_window_wobbles_then_settles_and_minimizing_pours_it_into_the_dock() {
    use crate::warp::Shape;
    let mut h = Harness::new();
    h.open("Galaretka", "a", (400, 300));
    let w = h.window("Galaretka");
    h.app.shell.config.theme.animations = true;
    h.app.shell.config.window_jelly = 0.6;
    let frame = h.app.shell.window_frame_rect(w.id).unwrap();
    assert!(frame.y < w.rect.y, "the window has a title bar");
    let mut now = Instant::now();
    h.app.plan_warps(now);
    assert!(h.app.warps.plans.is_empty(), "a window at rest is drawn as usual");
    // Grab the middle of the title bar and pull it to the right.
    let (x, y) = ((frame.x + frame.w * 0.5) as f64, ((frame.y + w.rect.y) * 0.5) as f64);
    h.app.pointer_button(x, y, 0x110, true, h.time());
    let mut bent = false;
    for i in 1..=8 {
        h.move_pointer(x + i as f64 * 25.0, y);
        now += Duration::from_millis(16);
        h.app.plan_warps(now);
        if let Some(Shape::Quad(q)) = h.app.warp_of(w.id).map(|p| p.shape) {
            // Held at the top: the bottom corners lag behind the top ones.
            let top = q[1].0 - q[0].0;
            let bottom = q[2].0 - q[3].0;
            bent |= (q[3].0 - q[0].0) < -1.0 && (top - bottom).abs() < frame.w;
        }
    }
    assert!(bent, "the bottom trails while the window is pulled");
    assert!(h.app.shell.decor.warped.contains(&w.id), "its frame is drawn with the picture, not by the shell");
    h.app.pointer_button(x + 200.0, y, 0x110, false, h.time());
    for _ in 0..180 {
        now += Duration::from_millis(16);
        h.app.plan_warps(now);
    }
    assert!(h.app.warp_of(w.id).is_none(), "it settles back into a rectangle");
    assert!(h.app.shell.decor.warped.is_empty());
    // Minimize: the window keeps being drawn while it pours into the dock.
    h.app.shell.config.minimize_effect = leafy_core::config::MinimizeEffect::Genie;
    h.app.shell.wm.animations = true;
    assert!(h.app.shell.wm.set_minimized(w.id, true));
    h.app.shell.wm.animate(0.05);
    now += Duration::from_millis(16);
    h.app.plan_warps(now);
    match h.app.warp_of(w.id).map(|p| p.shape) {
        Some(Shape::Genie { target, t }) => {
            assert!(t > 0.0 && t < 1.0, "{t}");
            assert_eq!(target, h.app.shell.minimize_target(w.id));
        }
        other => panic!("expected the genie, got {other:?}"),
    }
    let ids = |h: &mut Harness| {
        let _ = h.app.window_frames();
        h.app.frame_ids.iter().flatten().copied().collect::<Vec<_>>()
    };
    assert_eq!(ids(&mut h), vec![w.id], "drawn although minimized");
    for _ in 0..120 {
        h.app.shell.wm.animate(0.016);
    }
    now += Duration::from_millis(16);
    h.app.plan_warps(now);
    assert!(h.app.warp_of(w.id).is_none());
    assert!(ids(&mut h).is_empty(), "gone once it reached the dock");
    // Tablet: home shrinks the app the Android way.
    h.app.shell.config.theme.tablet_mode = true;
    assert!(h.app.shell.wm.set_minimized(w.id, false));
    h.app.shell.wm.animate(0.05);
    h.app.plan_warps(now + Duration::from_millis(16));
    assert!(matches!(h.app.warp_of(w.id).map(|p| p.shape), Some(Shape::Quad(_))));
}

#[test]
fn another_workspace_slides_in_along_the_bar_that_shows_them() {
    use crate::warp::Shape;
    let mut h = Harness::new();
    h.open("Pierwszy", "a", (400, 300));
    let id = h.window("Pierwszy").id;
    h.app.shell.config.theme.animations = true;
    let mut now = Instant::now();
    h.app.plan_warps(now);
    let mut run = |h: &mut Harness, to: u8| {
        h.app.shell.wm.switch_workspace(to);
        let (mut dx, mut dy, mut blurred) = (0.0f32, 0.0f32, false);
        for i in 0..200 {
            now += Duration::from_millis(16);
            h.app.plan_warps(now);
            let Some(p) = h.app.warp_of(id) else { return (dx, dy, blurred, i) };
            let Shape::Quad(q) = p.shape else { panic!("a flat picture") };
            let (x, y) = (q[0].0 - p.frame.x, q[0].1 - p.frame.y);
            dx = if x.abs() > dx.abs() { x } else { dx };
            dy = if y.abs() > dy.abs() { y } else { dy };
            blurred |= p.trail.0.hypot(p.trail.1) > 20.0;
            assert!(h.app.shell.decor.warped.contains(&id));
        }
        panic!("never settles");
    };
    let (dx, dy, blurred, frames) = run(&mut h, 2);
    assert!(dx < -h.app.shell.screen.w * 0.9 && dy == 0.0, "out to the left: {dx} {dy}");
    assert!(blurred && frames > 8 && frames < 60, "{frames}");
    let _ = h.app.window_frames();
    assert!(h.app.frame_ids.iter().flatten().next().is_none(), "gone with its workspace");
    for b in &mut h.app.shell.config.bars {
        b.edge = leafy_core::layout::Edge::Left;
    }
    let (dx, dy, ..) = run(&mut h, 1);
    assert!(dx == 0.0 && dy < -h.app.shell.screen.h * 0.5, "a standing bar: down from above: {dx} {dy}");
}

#[test]
fn in_tablet_mode_the_app_shrinks_under_a_finger_on_the_gesture_handle_and_springs_back() {
    use crate::warp::Shape;
    let mut h = Harness::new();
    h.app.shell.config.theme.tablet_mode = true;
    h.app.shell.config.theme.animations = true;
    h.open("Apka", "a", (640, 400));
    let screen = h.app.shell.screen;
    let id = h.window("Apka").id;
    let zone = leafy_shell::tablet::gesture_zone(screen, h.app.shell.theme.density.scale);
    let (x, y) = ((zone.x + zone.w * 0.5) as f64, (zone.y + zone.h * 0.5) as f64);
    // The shell's handle has the finger (its routing has its own tests).
    h.app.shell.tablet.gesture = Some(leafy_shell::tablet::Gesture::new(x as f32, y as f32, Instant::now()));
    let mut now = Instant::now();
    let frame = h.app.shell.window_picture_rect(id).unwrap();
    let mut widths = Vec::new();
    for i in 1..=4 {
        h.app.shell.pointer_move(x as f32, (y - 40.0 * i as f64) as f32);
        now += Duration::from_millis(16);
        h.app.plan_warps(now);
        match h.app.warp_of(id).map(|p| p.shape) {
            Some(Shape::Quad(q)) => widths.push(q[1].0 - q[0].0),
            other => panic!("the app follows the finger: {other:?}"),
        }
    }
    assert!(widths.windows(2).all(|w| w[1] < w[0]) && widths[3] < frame.w, "smaller the higher: {widths:?} of {}", frame.w);
    // Let go low and slow: not home, the app grows back to its place.
    h.app.shell.pointer_move(x as f32, (y - 10.0) as f32);
    std::thread::sleep(Duration::from_millis(400));
    h.app.shell.pointer_button(x as f32, (y - 10.0) as f32, false);
    for _ in 0..60 {
        now += Duration::from_millis(16);
        h.app.plan_warps(now);
    }
    assert!(h.app.warp_of(id).is_none(), "back at rest, drawn as usual");
}

#[test]
fn the_keyboard_moves_the_pointer_and_caps_lock_shows() {
    let mut h = Harness::new();
    h.open("Klawisze myszy", "x", (640, 400));
    h.key(58);
    assert!(h.app.shell.caps, "Caps Lock is on");
    h.key(58);
    assert!(!h.app.shell.caps);
    h.move_pointer(600.0, 400.0);
    h.clear();
    h.app.shell.config.access.mouse_keys = true;
    // The right arrow goes down: the pointer moves, the app gets no key.
    let t = h.time();
    h.app.keyboard_input(Keycode::new(106 + 8), smithay::backend::input::KeyState::Pressed, t);
    assert_eq!(h.app.run_macros((600.0, 400.0)), Some((604.0, 400.0)));
    h.app.keyboard_input(Keycode::new(106 + 8), smithay::backend::input::KeyState::Released, t);
    assert_eq!(h.app.run_macros((604.0, 400.0)), None);
    h.key(6);
    h.pump();
    assert!(!h.events().iter().any(|e| matches!(e, Ev::Key { .. })), "{:?}", h.events());
    h.key(KEY_ESC);
    assert!(!h.app.shell.config.access.mouse_keys, "Escape ends it");
    h.key(KEY_A);
    assert!(h.events().contains(&Ev::Key { code: KEY_A, pressed: true }));
}
