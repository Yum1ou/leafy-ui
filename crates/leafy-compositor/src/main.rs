//! LeafyUI compositor — nested (winit) backend.
//!
//! This is the development backend: it runs as a Wayland client inside an
//! existing session, so the compositor and shell can be iterated on without
//! giving up a VT. The DRM/udev session backend shares `session.rs`, `control.rs`
//! and the shell; only the output/input source differs and is the next
//! milestone (see docs/ROADMAP.md).
//!
//! Protocol plumbing follows Smithay's minimal compositor example, extended
//! with: in-process LeafyUI shell, control socket, config bootstrap and
//! spring-driven panel animation.

mod access;
mod macros;
mod desk;
mod clients;
mod control;
mod cursor;
mod gpu_selftest;
mod gpu_shell;
mod notifyd;
mod pad;
mod polkitd;
mod sleepd;
mod tray;
mod pen;
mod gate;
mod protocols;
mod screenshot;
mod wallfx;
mod wallpic;
mod warp;
mod xwayland;
mod sesslog;
mod session;
mod textinput;
mod udev;
mod thumbs;
mod window_glass;

#[cfg(test)]
mod e2e;

use std::os::unix::io::OwnedFd;
use std::sync::Arc;
use std::time::{Duration, Instant};

use leafy_core::layout::Rect as LeafyRect;
use leafy_core::wallpaper::Wallpaper;
use leafy_core::time::FrameClock;
use leafy_shell::Shell;
use smithay::backend::session::Session;
use smithay::delegate_output;
use smithay::{
    backend::{
        allocator::Fourcc,
        input::{
            AbsolutePositionEvent, ButtonState, InputEvent, KeyboardKeyEvent, PointerButtonEvent,
        },
        renderer::{
            element::{
                memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement},
                surface::{render_elements_from_surface_tree, WaylandSurfaceRenderElement},
                Kind,
            },
            gles::{
                element::PixelShaderElement, GlesPixelProgram, GlesRenderer, GlesTexProgram,
                GlesTexture, Uniform, UniformName, UniformType, UniformValue,
            },
            utils::{draw_render_elements, on_commit_buffer_handler},
            Bind, Color32F, Frame, ImportAll, ImportMem, Offscreen, Renderer,
        },
        winit::{self, WinitEvent},
    },
    delegate_compositor, delegate_data_device, delegate_seat, delegate_shm, delegate_xdg_shell,
    input::{
        Seat, SeatHandler, SeatState,
    },
    reexports::{
        wayland_server::{
            backend::{ClientData, ClientId, DisconnectReason},
            protocol::{
                wl_buffer,
                wl_surface::{self, WlSurface},
            },
            Client, Display, DisplayHandle, ListeningSocket,
        },
        winit::platform::pump_events::PumpStatus,
    },
    utils::{Logical, Point, Rectangle, Size, Transform},
    wayland::{
        buffer::BufferHandler,
        compositor::{
            with_surface_tree_downward, CompositorClientState, CompositorHandler, CompositorState,
            SurfaceAttributes, TraversalAction,
        },
        selection::{
            data_device::{
                DataDeviceHandler, DataDeviceState,
            },
            SelectionHandler,
        },
        shell::xdg::{
            decoration::{XdgDecorationHandler, XdgDecorationState},
            PopupSurface, ToplevelSurface, XdgShellState,
        },
        shm::{ShmHandler, ShmState},
    },
};

use smithay::reexports::wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1 as xdg_decoration;

impl BufferHandler for App {
    fn buffer_destroyed(&mut self, _buffer: &wl_buffer::WlBuffer) {}
}

/// The shell draws every title bar itself (Glitter-style frames), so clients
/// must be told to drop their own client-side decorations; without this Qt
/// and Electron apps draw a second header bar plus their own shadows inside
/// our frame.
impl XdgDecorationHandler for App {
    fn new_decoration(&mut self, toplevel: ToplevelSurface) {
        server_side(&toplevel);
    }
    fn request_mode(&mut self, toplevel: ToplevelSurface, _mode: xdg_decoration::Mode) {
        server_side(&toplevel);
    }
    fn unset_mode(&mut self, toplevel: ToplevelSurface) {
        server_side(&toplevel);
    }
}

/// GTK 3/4 learn from this protocol's default (Server) that plain windows
/// need no header bar. Windows built around one (GNOME apps, Firefox) answer
/// `Client`: those keep their own title bar and get no frame of ours.
impl smithay::wayland::shell::kde::decoration::KdeDecorationHandler for App {
    fn kde_decoration_state(&self) -> &smithay::wayland::shell::kde::decoration::KdeDecorationState {
        &self.kde_decoration_state
    }

    fn request_mode(
        &mut self,
        surface: &WlSurface,
        decoration: &smithay::reexports::wayland_protocols_misc::server_decoration::server::org_kde_kwin_server_decoration::OrgKdeKwinServerDecoration,
        mode: smithay::reexports::wayland_server::WEnum<
            smithay::reexports::wayland_protocols_misc::server_decoration::server::org_kde_kwin_server_decoration::Mode,
        >,
    ) {
        use smithay::reexports::wayland_protocols_misc::server_decoration::server::org_kde_kwin_server_decoration::Mode;
        let smithay::reexports::wayland_server::WEnum::Value(mode) = mode else {
            return;
        };
        // Echo the mode once: answering with another would loop (GTK asks
        // again on every `mode` event that differs from its choice).
        decoration.mode(mode);
        let csd = mode == Mode::Client;
        self.csd_surfaces.retain(|s| smithay::reexports::wayland_server::Resource::is_alive(s) && s != surface);
        if csd {
            self.csd_surfaces.push(surface.clone());
        }
        if let Some(id) = self.window_id_of(surface) {
            self.shell.wm.set_csd(id, csd);
            self.client_dirty = true;
        }
    }

    fn release(
        &mut self,
        _decoration: &smithay::reexports::wayland_protocols_misc::server_decoration::server::org_kde_kwin_server_decoration::OrgKdeKwinServerDecoration,
        surface: &WlSurface,
    ) {
        self.csd_surfaces.retain(|s| smithay::reexports::wayland_server::Resource::is_alive(s) && s != surface);
    }
}

fn server_side(toplevel: &ToplevelSurface) {
    toplevel.with_pending_state(|state| {
        state.decoration_mode = Some(xdg_decoration::Mode::ServerSide);
    });
    if toplevel.is_initial_configure_sent() {
        toplevel.send_pending_configure();
    }
}

impl SelectionHandler for App {
    /// A screenshot the compositor put on the clipboard (PNG bytes).
    type SelectionUserData = Option<std::sync::Arc<Vec<u8>>>;

    fn new_selection(&mut self, ty: smithay::wayland::selection::SelectionTarget, source: Option<smithay::wayland::selection::SelectionSource>, _seat: Seat<Self>) {
        if ty != smithay::wayland::selection::SelectionTarget::Clipboard {
            return;
        }
        let types = source.map(|s| s.mime_types()).unwrap_or_default();
        // Password managers mark what must not be remembered.
        let secret = types.iter().any(|m| m == "x-kde-passwordManagerHint");
        let text = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"].into_iter().find(|w| types.iter().any(|m| m == w));
        // The selection is set after this returns: asked for on the next pass.
        self.clip_wanted = text.filter(|_| !secret).map(str::to_string);
    }

    fn send_selection(
        &mut self,
        _ty: smithay::wayland::selection::SelectionTarget,
        mime_type: String,
        fd: OwnedFd,
        _seat: Seat<Self>,
        user_data: &Self::SelectionUserData,
    ) {
        if let (Some(png), "image/png") = (user_data, mime_type.as_str()) {
            screenshot::send_png(fd, png.clone());
        }
    }
}

impl smithay::wayland::selection::primary_selection::PrimarySelectionHandler for App {
    fn primary_selection_state(&self) -> &smithay::wayland::selection::primary_selection::PrimarySelectionState {
        &self.primary_selection_state
    }
}

impl smithay::wayland::selection::wlr_data_control::DataControlHandler for App {
    fn data_control_state(&self) -> &smithay::wayland::selection::wlr_data_control::DataControlState {
        &self.data_control_state
    }
}

impl DataDeviceHandler for App {
    fn data_device_state(&self) -> &DataDeviceState {
        &self.data_device_state
    }
}

impl CompositorHandler for App {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor_state
    }

    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        // Xwayland is a client with Smithay's own data.
        if let Some(x) = client.get_data::<smithay::xwayland::XWaylandClientData>() {
            return &x.compositor_state;
        }
        &client.get_data::<ClientState>().expect("every client is inserted with ClientState").compositor_state
    }

    fn commit(&mut self, surface: &WlSurface) {
        on_commit_buffer_handler::<Self>(surface);
        self.client_dirty = true;
        self.commit_seq = self.commit_seq.wrapping_add(1);
        self.surface_committed(surface);
    }
}

impl ShmHandler for App {
    fn shm_state(&self) -> &ShmState {
        &self.shm_state
    }
}

impl SeatHandler for App {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;

    fn seat_state(&mut self) -> &mut SeatState<Self> {
        &mut self.seat_state
    }

    fn focus_changed(&mut self, seat: &Seat<Self>, focused: Option<&WlSurface>) {
        clients::focus_changed(self, seat, focused);
    }
    fn cursor_image(
        &mut self,
        _seat: &Seat<Self>,
        image: smithay::input::pointer::CursorImageStatus,
    ) {
        // Both backends draw LeafyUI's own themed cursor; a client asking for
        // Hidden (e.g. a fullscreen app) hides it, a named shape (text beam,
        // hand, resize) comes from the theme, a client-drawn cursor surface
        // falls back to the arrow.
        use smithay::input::pointer::{CursorIcon, CursorImageStatus};
        self.cursor_hidden = matches!(image, CursorImageStatus::Hidden);
        self.cursor_icon = match image {
            CursorImageStatus::Named(icon) => icon,
            _ => CursorIcon::Default,
        };
    }
}

/// Offscreen scene plus two downscaled copies, used as the glass backdrop.
/// `a` is the sharp composite, `d` is the blurred (1/8) texture drawn with a
/// rounded-rect mask under each panel.
pub(crate) struct GlassBlur {
    pub(crate) w: i32,
    pub(crate) h: i32,
    b: (i32, i32),
    c: (i32, i32),
    d: (i32, i32),
    pub(crate) a: GlesTexture,
    tex_b: GlesTexture,
    tex_c: GlesTexture,
    pub(crate) tex_d: GlesTexture,
    program: GlesTexProgram,
}

impl GlassBlur {
    /// Render the desktop (wallpaper + windows, via `draw`) into the sharp
    /// texture and run the three down-sample steps into `tex_d`.
    pub(crate) fn compose<F>(
        &mut self,
        renderer: &mut GlesRenderer,
        bg: Color32F,
        blur: bool,
        draw: F,
    ) -> Result<(), Box<dyn std::error::Error>>
    where
        F: FnOnce(&mut smithay::backend::renderer::gles::GlesFrame<'_, '_>) -> Result<(), Box<dyn std::error::Error>>,
    {
        let size: Size<i32, smithay::utils::Physical> = Size::from((self.w, self.h));
        let damage = Rectangle::from_size(size);
        {
            let mut target = renderer.bind(&mut self.a)?;
            let mut f = renderer.render(&mut target, size, Transform::Normal)?;
            f.clear(bg, &[damage])?;
            draw(&mut f)?;
            let _ = f.finish();
        }
        // Opaque panels (Ultra Leafy) have nothing to show it through.
        if !blur {
            return Ok(());
        }
        let (siz, b, c) = ((self.w, self.h), self.b, self.c);
        blur_step(renderer, &self.a, &mut self.tex_b, siz, b, false)?;
        blur_step(renderer, &self.tex_b, &mut self.tex_c, b, c, true)?;
        blur_step(renderer, &self.tex_c, &mut self.tex_d, c, self.d, true)?;
        Ok(())
    }

    pub(crate) fn new(renderer: &mut GlesRenderer, w: i32, h: i32) -> Result<Self, Box<dyn std::error::Error>> {
        let program = renderer.compile_custom_texture_shader(
            include_str!("../../../assets/shaders/glass_mask.frag"),
            &[
                UniformName::new("u_size", UniformType::_2f),
                UniformName::new("u_radius", UniformType::_1f),
                UniformName::new("u_n", UniformType::_1f),
            ],
        )?;
        Self::with_program(renderer, w, h, program)
    }

    /// Another chain, with this one's program.
    pub(crate) fn sibling(&self, renderer: &mut GlesRenderer, w: i32, h: i32) -> Result<Self, Box<dyn std::error::Error>> {
        Self::with_program(renderer, w, h, self.program.clone())
    }

    fn with_program(renderer: &mut GlesRenderer, w: i32, h: i32, program: GlesTexProgram) -> Result<Self, Box<dyn std::error::Error>> {
        let b = ((w / 2).max(1), (h / 2).max(1));
        let c = ((w / 4).max(1), (h / 4).max(1));
        let d = ((w / 8).max(1), (h / 8).max(1));
        let mk = |r: &mut GlesRenderer, s: (i32, i32)| {
            let tex: GlesTexture = r.create_buffer(Fourcc::Abgr8888, Size::from(s))?;
            // `blur_step` reads past the edges: they go on, not round.
            let id = tex.tex_id();
            r.with_context(|gl| unsafe {
                use smithay::backend::renderer::gles::ffi;
                gl.BindTexture(ffi::TEXTURE_2D, id);
                gl.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_WRAP_S, ffi::CLAMP_TO_EDGE as i32);
                gl.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_WRAP_T, ffi::CLAMP_TO_EDGE as i32);
                gl.BindTexture(ffi::TEXTURE_2D, 0);
            })?;
            Ok::<_, smithay::backend::renderer::gles::GlesError>(tex)
        };
        Ok(Self {
            w: w.max(1),
            h: h.max(1),
            b,
            c,
            d,
            a: mk(renderer, (w.max(1), h.max(1)))?,
            tex_b: mk(renderer, b)?,
            tex_c: mk(renderer, c)?,
            tex_d: mk(renderer, d)?,
            program,
        })
    }
}

/// Half the size. `soft`: four shifted copies averaged, so that neighbours
/// share what they cover; plain halving leaves stairs along slanted edges.
fn blur_step(
    renderer: &mut GlesRenderer,
    src: &GlesTexture,
    dst: &mut GlesTexture,
    src_size: (i32, i32),
    dst_size: (i32, i32),
    soft: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut target = renderer.bind(dst)?;
    let mut frame = renderer.render(&mut target, Size::from(dst_size), Transform::Normal)?;
    let damage = Rectangle::from_size(Size::from(dst_size));
    let size = Size::from((src_size.0 as f64, src_size.1 as f64));
    let shifts: &[(f64, f64)] = if soft { &[(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] } else { &[(0.0, 0.0)] };
    for (i, shift) in shifts.iter().enumerate() {
        let from = Rectangle::<f64, smithay::utils::Buffer>::new((*shift).into(), size);
        frame.render_texture_from_to(src, from, damage, &[damage], &[], Transform::Normal, 1.0 / (i + 1) as f32, None, &[])?;
    }
    let _ = frame.finish();
    Ok(())
}

struct App {
    /// Needed to resolve a surface to its client (clipboard focus).
    pub(crate) dh: DisplayHandle,
    compositor_state: CompositorState,
    /// A client surface committed since the last render.
    pub(crate) client_dirty: bool,
    pub(crate) xdg_shell_state: XdgShellState,
    #[allow(dead_code)]
    xdg_decoration_state: XdgDecorationState,
    /// KDE's older decoration protocol: the one GTK 3/4 speak.
    kde_decoration_state: smithay::wayland::shell::kde::decoration::KdeDecorationState,
    /// Surfaces that asked (through the KDE protocol) to draw their own
    /// title bar: GTK header bars. They get no frame of ours.
    pub(crate) csd_surfaces: Vec<WlSurface>,
    shm_state: ShmState,
    seat_state: SeatState<Self>,
    data_device_state: DataDeviceState,
    /// Middle-click paste (the "primary" selection terminals rely on).
    primary_selection_state: smithay::wayland::selection::primary_selection::PrimarySelectionState,
    /// `wl-copy` / `wl-paste` and clipboard managers talk to the selection
    /// without owning a focused window.
    data_control_state: smithay::wayland::selection::wlr_data_control::DataControlState,
    pub(crate) seat: Seat<Self>,
    pub(crate) shell: Shell,
    /// Wayland surface → window, so arranged geometry reaches clients.
    pub(crate) windows: Vec<(wl_surface::WlSurface, leafy_core::state::WindowId)>,
    /// Open xdg popups (menus, drop-downs), oldest first.
    pub(crate) popups: Vec<PopupSurface>,
    /// Popups that asked for a grab: a press outside them dismisses them.
    pub(crate) popup_grabs: Vec<wl_surface::WlSurface>,
    /// Window that holds the keyboard focus (see `sync_keyboard_focus`).
    pub(crate) kb_focus: Option<leafy_core::state::WindowId>,
    /// The current press was used by the shell, so its release is too.
    pub(crate) press_consumed: bool,
    /// Files being dragged by the pointer, and those let go last.
    pub(crate) dragged: Vec<std::path::PathBuf>,
    pub(crate) dropped: Vec<std::path::PathBuf>,
    desk_layer: desk::DeskLayer,
    pub(crate) gate: gate::Gate,
    /// Nested: the scale of the window we are in.
    pub(crate) host_scale: f64,
    /// The finger the shell owns (its slot and last position): it drives the
    /// shell like a mouse. Every other finger goes to clients as wl_touch.
    pub(crate) touch_shell: Option<(i32, f64, f64)>,
    /// The first finger on an app (slot, position): taken over when the
    /// app asks to be moved with it.
    pub(crate) client_touch: Option<(i32, f64, f64)>,
    /// A finger is down on a client surface and no cursor should be drawn.
    pub(crate) touching: bool,
    /// Time base for input the compositor makes up itself (the Back key);
    /// created with the backends' own clocks, so the bases agree to a few ms.
    pub(crate) start_time: Instant,
    /// Keys whose press the shell took: their release is not a client's either.
    pub(crate) suppressed_keys: Vec<smithay::input::keyboard::Keycode>,
    /// Remapped keys held now, and what each was pressed as.
    pub(crate) remap_held: Vec<(leafy_core::keys::Code, Vec<leafy_core::keys::Code>)>,
    /// Ctrl+Alt+Fn asked for this virtual terminal; the DRM backend switches
    /// on its next tick (the nested backend has no VTs and ignores it).
    pub(crate) pending_vt: Option<i32>,
    /// `org.freedesktop.Notifications` server, when this session owns it.
    pub(crate) notifyd: Option<notifyd::Daemon>,
    pub(crate) polkit: Option<polkitd::Agent>,
    /// StatusNotifierItem host (`tray.rs`).
    pub(crate) tray: Option<tray::Host>,
    /// Compiled once, reused every frame; `None` when compilation failed.
    wallpaper: Option<GlesPixelProgram>,
    wall_fx: wallfx::WallFx,
    wall_look: wallfx::WallLook,
    paper: wallfx::WallCache,
    /// Uploaded wallpaper image (none: it could not be read), keyed by path +
    /// output size. A photo is
    /// static, so it costs one upload per resize and zero GPU work after.
    /// CPU copy of the wallpaper at 1/3 size, pre-blurred, for glass.
    pub(crate) wallpaper_cpu: Option<(String, leafy_render::png::Image)>,
    pub(crate) pic: wallpic::WallPic,
    /// Text fields of clients (`zwp_text_input_v3`), for the on-screen keyboard.
    pub(crate) text_inputs: textinput::TextInputs,
    _text_input_global: textinput::TextInputGlobal,
    /// What the user touched last: the keyboard comes up only for a
    /// finger, the pen or the pad, not for the mouse.
    pub(crate) last_input: InputKind,
    /// The `[input]` keyboard settings last given to the seat's keyboard.
    pub(crate) applied_keyboard: Option<leafy_core::config::InputConfig>,
    /// When a finger/pen/pad last pressed on a window (tapping a field that
    /// already has focus brings the keyboard back).
    pub(crate) tapped_at: Option<Instant>,
    /// Fingers on the on-screen keyboard: (slot, x, y).
    pub(crate) osk_touches: Vec<(i32, f64, f64)>,
    /// Nested backend: glass under windows and the blurred wallpaper it uses.
    pub(crate) window_glass: Option<window_glass::WindowGlass>,
    pub(crate) window_glass_failed: bool,
    /// Recents thumbnail shaders (nested backend; udev keeps one per GPU).
    pub(crate) thumb_programs: Option<thumbs::ThumbPrograms>,
    pub(crate) thumb_programs_failed: bool,
    pub(crate) wall: window_glass::WallBlur,
    /// What lies beneath each window, blurred (`[decor] see_windows`).
    pub(crate) under: window_glass::Under,
    /// Some glass waits for its turn to be blurred again (`glass_fps`).
    pub(crate) glass_waits: bool,
    glass_at: Option<Instant>,
    /// A turned wheel on its way to the app under the pointer.
    pub(crate) wheel: Option<WheelGlide>,
    /// Glass under each entry of the last `window_frames()` (aligned with it).
    pub(crate) frame_backdrops: Vec<Option<(leafy_shell::decor::Backdrop, f32, (f32, f32))>>,
    /// Rounded corners of each entry of `window_frames` (frame pixels at
    /// scale 1; `None`: square or not a window).
    pub(crate) frame_clips: Vec<Option<window_glass::Clip>>,
    /// Each entry's frame shadow, drawn under it (`window_frames`).
    pub(crate) frame_shadows: Vec<Option<window_glass::Shadow>>,
    pub(crate) shadow_program: Option<window_glass::ShadowProgram>,
    pub(crate) shadow_failed: bool,
    /// The program that cuts window surfaces round (per renderer: nested).
    pub(crate) clip_program: Option<window_glass::ClipProgram>,
    pub(crate) clip_failed: bool,
    /// Offscreen scene + blur chain for `glass.gpu_backdrop`.
    blur: Option<GlassBlur>,
    /// GPU renderer for the shell scene (nested backend). `None` until first
    /// use or when shader creation failed (then the CPU overlay is used).
    gpu_shell: Option<gpu_shell::GpuShell>,
    gpu_shell_failed: bool,
    /// Per-window last drawn position/delta/time for motion blur ghosts.
    pub(crate) motion_prev: std::collections::HashMap<leafy_core::state::WindowId, MotionTrack>,
    /// Software-painted shell overlay, one per output name. Owned by `App` so
    /// both backends can reuse it across frames (and so the TTY backend does
    /// not need a static).
    pub(crate) overlays: std::collections::HashMap<String, ShellOverlay>,
    /// Themed cursor image, drawn by the backends themselves (the host
    /// compositor's cursor is not used in nested mode; see `cursor_image`).
    pub(crate) cursor_hidden: bool,
    /// The pointer picture now on screen (`cursor.rs`).
    pub(crate) cursor_image: Option<cursor::CursorImage>,
    /// Shake to grow, motion blur samples, the user's PNG.
    pub(crate) cursor_fx: cursor::CursorFx,
    /// Shape the app under the pointer asked for (`cursor-shape` or a named
    /// cursor); the shell's own surfaces always get the arrow.
    pub(crate) cursor_icon: smithay::input::pointer::CursorIcon,
    /// Built cursors by key: switching between a beam and a hand must not
    /// read the theme from disk every time.
    pub(crate) cursor_cache: Vec<cursor::CursorImage>,
    pub(crate) protocols: protocols::Protocols,
    /// wlr-screencopy and the built-in screenshot.
    pub(crate) screencopy: screenshot::Screencopy,
    pub(crate) macros: macros::Macros,
    pub(crate) pad: pad::Pad,
    pub(crate) mouse_keys: access::MouseKeys,
    /// The colour filter and magnifier of the nested window.
    lens: access::Lens,
    /// The kind of text just copied, to be read into the history.
    clip_wanted: Option<String>,
    clip_rx: Option<std::sync::mpsc::Receiver<String>>,
    /// Surface Pen: as a pen in apps that take it, as a mouse elsewhere.
    pub(crate) pen: pen::Pen,
    /// Outputs the windows can be on, kept up to date by the backend.
    pub(crate) outputs: Vec<smithay::output::Output>,
    /// Last frame callback round for windows that are not on screen.
    pub(crate) hidden_frame_cb: Instant,
    /// Windows the last frame drew (`window_frames`): they draw every refresh.
    pub(crate) drawn_windows: Vec<leafy_core::state::WindowId>,
    /// Counts client commits: new content somewhere under the shell.
    pub(crate) commit_seq: u64,
    /// The pointer needs more frames (shake animation, motion blur, busy
    /// spinner).
    pub(crate) cursor_trail_live: bool,
    /// Windows drawn deformed (jelly, genie, open/close scale).
    pub(crate) warps: warp::Warps,
    /// X11 apps through Xwayland (`[wm] xwayland`).
    pub(crate) xw: xwayland::Xw,
    /// Which window each entry of the last `window_frames()` is (its own
    /// surface; popups and motion-blur copies are `None`).
    pub(crate) frame_ids: Vec<Option<leafy_core::state::WindowId>>,
}

impl App {
    fn new(dh: &DisplayHandle) -> Self {
        // v6: surfaces hear the preferred buffer scale (`send_surface_state`).
        let compositor_state = CompositorState::new_v6::<App>(dh);
        let shm_state = ShmState::new::<App>(dh, vec![]);
        let mut seat_state = SeatState::new();
        let seat = seat_state.new_wl_seat(dh, "leafyui");
        // One global each: the data-control manager borrows the primary
        // selection's client filter, so the latter is created first.
        let primary_selection_state =
            smithay::wayland::selection::primary_selection::PrimarySelectionState::new::<App>(dh);
        let data_control_state = smithay::wayland::selection::wlr_data_control::DataControlState::new::<App, _>(
            dh,
            Some(&primary_selection_state),
            |_| true,
        );
        Self {
            dh: dh.clone(),
            compositor_state,
            client_dirty: false,
            xdg_shell_state: XdgShellState::new::<App>(dh),
            xdg_decoration_state: XdgDecorationState::new::<App>(dh),
            kde_decoration_state: smithay::wayland::shell::kde::decoration::KdeDecorationState::new::<App>(
                dh,
                smithay::reexports::wayland_protocols_misc::server_decoration::server::org_kde_kwin_server_decoration_manager::Mode::Server,
            ),
            csd_surfaces: Vec::new(),
            shm_state,
            seat_state,
            data_device_state: DataDeviceState::new::<App>(dh),
            primary_selection_state,
            data_control_state,
            seat,
            shell: {
                if leafy_core::login::on() {
                    let mut shell = Shell::new(leafy_core::login::look(&leafy_core::login::Choice::load().user));
                    shell.open_login(leafy_shell::login::Mode::Real);
                    shell
                } else {
                    let config = session::load_config();
                    let fetch = config.fetch.clone();
                    std::thread::spawn(move || {
                        if let Ok(me) = std::env::current_exe() {
                            leafy_core::fetch::refresh(&fetch, &me.with_file_name("leafy-app"));
                        }
                    });
                    Shell::new(config)
                }
            },
            windows: Vec::new(),
            popups: Vec::new(),
            popup_grabs: Vec::new(),
            kb_focus: None,
            press_consumed: false,
            dragged: Vec::new(),
            dropped: Vec::new(),
            gate: gate::Gate::new(),
            host_scale: 1.0,
            desk_layer: Default::default(),
            touch_shell: None,
            client_touch: None,
            touching: false,
            start_time: Instant::now(),
            frame_backdrops: Vec::new(),
            frame_clips: Vec::new(),
            frame_shadows: Vec::new(),
            shadow_program: None,
            shadow_failed: false,
            clip_program: None,
            clip_failed: false,
            text_inputs: Default::default(),
            _text_input_global: textinput::TextInputGlobal::new::<App>(dh),
            last_input: InputKind::Mouse,
            applied_keyboard: None,
            tapped_at: None,
            osk_touches: Vec::new(),
            window_glass: None,
            window_glass_failed: false,
            thumb_programs: None,
            thumb_programs_failed: false,
            wall: Default::default(),
            under: Default::default(),
            glass_waits: false,
            glass_at: None,
            wheel: None,
            suppressed_keys: Vec::new(),
            remap_held: Vec::new(),
            pending_vt: None,
            notifyd: None,
            polkit: None,
            tray: None,
            wallpaper: None,
            wall_fx: Default::default(),
            wall_look: Default::default(),
            paper: Default::default(),
            pic: Default::default(),
            wallpaper_cpu: None,
            blur: None,
            gpu_shell: None,
            gpu_shell_failed: false,
            motion_prev: std::collections::HashMap::new(),
            overlays: std::collections::HashMap::new(),
            cursor_hidden: false,
            cursor_fx: cursor::CursorFx::default(),
            cursor_image: None,
            cursor_icon: smithay::input::pointer::CursorIcon::Default,
            cursor_cache: Vec::new(),
            protocols: protocols::Protocols::new(dh),
            screencopy: screenshot::Screencopy::new(dh),
            macros: macros::Macros::default(),
            pad: pad::Pad::default(),
            mouse_keys: Default::default(),
            lens: Default::default(),
            clip_wanted: None,
            clip_rx: None,
            pen: pen::Pen::default(),
            outputs: Vec::new(),
            hidden_frame_cb: Instant::now(),
            drawn_windows: Vec::new(),
            commit_seq: 0,
            cursor_trail_live: false,
            warps: warp::Warps::default(),
            xw: xwayland::Xw::new(dh),
            frame_ids: Vec::new(),
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    leafy_core::mem::lean();
    leafy_core::proc::usual_disk_class();
    leafy_apps::files::share_clipboard();
    // `[theme] language = auto` follows LC_ALL / LC_MESSAGES / LANG.
    leafy_core::i18n::init_from_env();
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("leafyui {}", leafy_core::VERSION);
        return Ok(());
    }
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!(
            "leafyui {} — LeafyUI compositor\n\n\
             Usage: leafyui [--nested|--tty|--login]\n\
             \n\
             \x20 --tty                  drive the hardware from a free VT (default\n\
             \x20                      when no WAYLAND_DISPLAY/DISPLAY is set)\n\
             \x20 --nested               open a window inside the current session\n\
             \x20 --login                the login screen, started by greetd\n\
             \x20 --write-default-config[=PATH]\n\
             \x20                      write the default config and exit\n\
             \x20 --preview[=PATH]       render one frame to PNG and exit\n\
             \x20                      (works without a display or GPU)\n\
             \x20 --version              print the version\n",
            leafy_core::VERSION
        );
        return Ok(());
    }
    if let Some(pos) = args
        .iter()
        .position(|a| a == "--write-default-config" || a.starts_with("--write-default-config="))
    {
        let path = match args[pos].split_once('=') {
            Some((_, value)) => std::path::PathBuf::from(value),
            None => args
                .get(pos + 1)
                .map(std::path::PathBuf::from)
                .unwrap_or_else(leafy_core::paths::config_file),
        };
        leafy_core::config::Config::default().save(&path)?;
        println!("wrote {}", path.display());
        return Ok(());
    }
    if let Some(pos) = args
        .iter()
        .position(|a| a == "--preview" || a.starts_with("--preview="))
    {
        let arg = &args[pos];
        let path = match arg.split_once('=') {
            Some((_, value)) => std::path::PathBuf::from(value),
            None => args
                .get(pos + 1)
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| std::path::PathBuf::from("leafyui-preview.png")),
        };
        return preview(&path);
    }
    // A nested session is only possible when there already is a display
    // server. Without one we are on a VT, which is the normal case when the
    // login screen starts us: take DRM master and drive the hardware.
    let login = args.iter().any(|a| a == "--login");
    if login {
        leafy_core::login::set_on();
        // Passwords of others are typed here.
        leafy_core::proc::hide();
    }
    let force_nested = args.iter().any(|a| a == "--nested");
    let force_tty = args.iter().any(|a| a == "--tty");
    let in_graphical_session =
        std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var_os("DISPLAY").is_some();
    if force_nested || (in_graphical_session && !force_tty) {
        return run_nested();
    }
    run_tty()
}

/// Shared start-up for both backends: one wayland display, one listening
/// socket, one control socket, one shell.
fn setup() -> Result<(Display<App>, ListeningSocket, Option<control::Control>), Box<dyn std::error::Error>>
{
    let display: Display<App> = Display::new()?;
    let listener = ListeningSocket::bind_auto("wayland-leafy", 1..33)?;
    let socket_name = listener
        .socket_name()
        .map(|name| name.to_string_lossy().to_string())
        .ok_or("Wayland socket name is unavailable")?;
    std::env::set_var("WAYLAND_DISPLAY", &socket_name);
    // XDG_SESSION_TYPE is what portals and toolkits check to pick a backend.
    std::env::set_var("XDG_SESSION_TYPE", "wayland");
    // Ours in the shells' start files (`leafy_core::fetch`); Glitter's own
    // greeting would come on top of it.
    std::env::set_var("LEAFY_SESSION", "1");
    std::env::set_var("GLITTER_FETCH_DONE", "1");
    if std::env::var_os("XDG_CURRENT_DESKTOP").is_none() {
        std::env::set_var("XDG_CURRENT_DESKTOP", "LeafyUI");
    }
    println!("LeafyUI listening on WAYLAND_DISPLAY={socket_name}");
    if leafy_core::login::on() {
        // Nobody gives orders to the login screen.
        return Ok((display, listener, None));
    }
    let control = match control::Control::bind() {
        Ok(control) => {
            println!("leafyctl socket: {}", control.socket_path().display());
            Some(control)
        }
        Err(err) => {
            eprintln!("leafyui: control socket unavailable: {err}");
            None
        }
    };
    Ok((display, listener, control))
}

fn run_tty() -> Result<(), Box<dyn std::error::Error>> {
    let (display, listener, control) = setup()?;
    let (session, notifier) = smithay::backend::session::libseat::LibSeatSession::new()
        .map_err(|err| format!("cannot open a seat ({err}). Are you on a free TTY \
with permission to /dev/dri and /dev/input?"))?;
    println!("LeafyUI hardware session on {}", session.seat());
    // (The login screen is run by greetd's own user: its log is greetd's.)
    let log = if leafy_core::login::on() { None } else { sesslog::start() };
    let logged = log.is_some();
    let done = udev::run(session, notifier, display, listener, control, log);
    if let (Err(err), true) = (&done, logged) {
        println!("leafyui: {err}");
    }
    done
}

/// Render a representative frame with the software painter. This is the only
/// way to inspect the shell on machines without a display, and it exercises
/// the exact same `Scene` the GL backend consumes.
/// The wallpaper photo on the GPU only: no copy of it stays in memory.
pub(crate) type WallpaperTexture = smithay::backend::renderer::element::texture::TextureBuffer<smithay::backend::renderer::gles::GlesTexture>;

/// A side of the picture: a little more than the screen's when it moves.
pub(crate) fn wall_size(px: i32, moves: bool) -> i32 {
    if moves { (px as f32 * leafy_shell::walls::OVER).ceil() as i32 } else { px }
}

/// The wallpaper photo as something to draw over the whole output.
pub(crate) fn wallpaper_element(texture: &WallpaperTexture, size: (i32, i32), motion: Option<&leafy_shell::walls::WallMotion>, out: (i32, i32)) -> smithay::backend::renderer::element::texture::TextureRenderElement<smithay::backend::renderer::gles::GlesTexture> {
    // A picture that moves is bigger than the screen: this part of it. (A
    // film is decoded smaller, so in its own pixels.)
    let part = motion.map(|m| {
        let (w0, h0) = (wall_size(out.0, true) as f64, wall_size(out.1, true) as f64);
        let (kx, ky) = (size.0 as f64 / w0, size.1 as f64 / h0);
        let (x, y, w, h) = m.crop(w0, h0);
        smithay::utils::Rectangle::<f64, smithay::utils::Logical>::new((x * kx, y * ky).into(), (w * kx, h * ky).into())
    });
    // Smithay takes the element's own size for the part when none is given:
    // a rough picture or a film would show only its corner.
    let part = part.or((size != out).then(|| smithay::utils::Rectangle::from_size((size.0 as f64, size.1 as f64).into())));
    let size = part.is_some().then(|| smithay::utils::Size::from(out));
    smithay::backend::renderer::element::texture::TextureRenderElement::from_texture_buffer((0.0, 0.0), texture, None, part, size, Kind::Unspecified)
}

/// CPU copy of the procedural wallpaper, used as the glass backdrop when no
/// photo is configured. Rendered once at 1/3 size: the live wallpaper is a
/// GPU shader, but glass only needs the palette, not the drift.
fn procedural_backdrop(w: u32, h: u32, theme: &leafy_core::theme::Theme) -> leafy_render::png::Image {
    let mut out = leafy_render::png::Image { width: w.max(1), height: h.max(1), rgba: vec![0; (w.max(1) * h.max(1) * 4) as usize] };
    let pw = out.width as f32;
    let ph = out.height.max(1) as f32;
    let top = theme.roles.surface_dim;
    let bot = theme.roles.surface;
    let blobs = [
        (0.78f32, 0.72f32, 0.62f32, theme.roles.primary, 84.0f32),
        (0.16f32, 0.18f32, 0.52f32, theme.roles.tertiary, 46.0f32),
        (0.30f32, 1.05f32, 0.46f32, theme.roles.secondary, 34.0f32),
    ];
    let aspect = pw / ph;
    let mut seed: u32 = 0x9e37_79b9;
    for y in 0..out.height {
        let fy = y as f32 / (ph - 1.0).max(1.0);
        let base = top.mix(bot, fy);
        for x in 0..out.width {
            let fx = x as f32 / pw;
            let (mut r, mut g, mut b) = (base.r as f32, base.g as f32, base.b as f32);
            for (cx, cy, rad, col, peak) in blobs.iter() {
                let dx = (fx - cx) * aspect;
                let dy = fy - cy;
                let d = (dx * dx + dy * dy).sqrt() / rad;
                let s = 1.0 - d.clamp(0.0, 1.0);
                let f = s * s * (3.0 - 2.0 * s);
                let a = peak * f;
                r += col.r as f32 * a / 255.0;
                g += col.g as f32 * a / 255.0;
                b += col.b as f32 * a / 255.0;
            }
            let vx = fx - 0.5;
            let vy = fy - 0.5;
            let vig = 1.0 - 0.42 * (vx * vx + vy * vy);
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let n = ((seed >> 24) & 3) as f32 - 1.0;
            let i = ((y * out.width + x) * 4) as usize;
            out.rgba[i] = (r * vig + n).clamp(0.0, 255.0) as u8;
            out.rgba[i + 1] = (g * vig + n).clamp(0.0, 255.0) as u8;
            out.rgba[i + 2] = (b * vig + n).clamp(0.0, 255.0) as u8;
            out.rgba[i + 3] = 255;
        }
    }
    out
}

fn preview(path: &std::path::Path) -> Result<(), Box<dyn std::error::Error>> {
    use leafy_core::layout::Rect;
    use leafy_render::software::Canvas;
    use leafy_render::Scene;

    let screen = Rect::new(0.0, 0.0, 1600.0, 900.0);
    let mut config = leafy_core::config::Config::default();
    // `LEAFY_PREVIEW_DYNAMIC=1` previews Material You seeding from the photo.
    if std::env::var_os("LEAFY_PREVIEW_DYNAMIC").is_some() {
        config.theme.dynamic = true;
    }
    // `LEAFY_PREVIEW_ICONS=material` previews Material Symbols and the
    // Android battery and Wi-Fi.
    if let Some(v) = std::env::var("LEAFY_PREVIEW_ICONS").ok().and_then(|v| leafy_core::config::IconStyle::parse(&v)) {
        config.theme.icon_style = v;
    }
    // `LEAFY_PREVIEW_MODE=light|dark` picks the theme mode.
    if let Ok(v) = std::env::var("LEAFY_PREVIEW_MODE") {
        if let Some(m) = leafy_core::config::ModeSetting::parse(&v) {
            config.theme.mode = m;
        }
    }
    // `LEAFY_PREVIEW_WINDOW_BLUR=0`: no glass behind windows.
    if std::env::var("LEAFY_PREVIEW_WINDOW_BLUR").is_ok_and(|v| v == "0") {
        config.decor.window_blur = false;
    }
    let mut shell = Shell::new(config);
    // `LEAFY_PREVIEW_SNAP=1` paints the snap target preview (left half), so
    // the overlay can be reviewed without a mouse drag.
    if std::env::var_os("LEAFY_PREVIEW_SNAP").is_some() {
        let top = shell.bars.first().map(|b| b.drawn_rect().bottom()).unwrap_or(0.0);
        shell.decor.snap_preview = Some(leafy_core::layout::Rect::new(
            0.0,
            top + 8.0,
            screen.w / 2.0 - 8.0,
            screen.h - top - 16.0,
        ));
    }
    shell.layout("PREVIEW-1", screen);
    // `LEAFY_PREVIEW_CONSOLE=xmb,2,1`: the console screen in this layout, on
    // this category and item.
    if let Ok(what) = std::env::var("LEAFY_PREVIEW_CONSOLE") {
        let mut what = what.split(',');
        shell.config.theme.pad_layout = what.next().unwrap_or("xmb").into();
        shell.open_console();
        let mut num = || what.next().and_then(|v| v.parse::<i32>().ok()).unwrap_or(0);
        shell.console.step_cat(num());
        for _ in 0..num() {
            shell.console.scroll(1);
        }
    }
    if std::env::var_os("LEAFY_PREVIEW_CC").is_some() {
        shell.open_cc();
        // `LEAFY_PREVIEW_CC_LAYOUT=wifi:2x1,vol:1x2,media:2x2`: other tiles;
        // `LEAFY_PREVIEW_CC_EDIT=1`: edit mode with its badges.
        if let Some(items) = std::env::var("LEAFY_PREVIEW_CC_LAYOUT").ok().and_then(|v| leafy_shell::cc::parse_items(&v.replace(',', "\n"))) {
            shell.cc.items = items;
        }
        shell.cc.editing = std::env::var_os("LEAFY_PREVIEW_CC_EDIT").is_some();
    }
    if std::env::var_os("LEAFY_PREVIEW_BARED").is_some() {
        shell.bared.start();
    }
    // OSD is opt-in (`LEAFY_PREVIEW_OSD=1`): a volume card anchored under the
    // bell covered the right window's title bar in every desktop shot.
    if std::env::var_os("LEAFY_PREVIEW_OSD").is_some() {
        shell.show_osd(leafy_shell::osd::OsdKind::Volume, 0.62);
    }
    // LEAFY_PREVIEW_OSD_ONLY=1: bare OSD shot without the toast card, so
    // the anchored slider can be inspected on its own.
    if std::env::var_os("LEAFY_PREVIEW_OSD_ONLY").is_none()
        && std::env::var_os("LEAFY_PREVIEW_TOAST").is_some()
    {
        // The toast used to cover the right window's title bar in every
        // desktop shot; it is opt-in now (`LEAFY_PREVIEW_TOAST=1`).
        shell.notify(
            "LeafyUI",
            "Nested compositor is running — this frame was rendered offscreen.",
        );
    }
    // LEAFY_PREVIEW_NOTIFS=1: a few app notifications (toast + list).
    if std::env::var_os("LEAFY_PREVIEW_NOTIFS").is_some() {
        let now = std::time::Instant::now();
        for (id, app, icon, title, body) in [
            (1, "Discord", "discord", "Ala", "Wysłałam ci ten plik, zobacz jak będziesz mieć chwilę"),
            (2, "Steam", "steam", "Pobieranie zakończone", "Hollow Knight jest gotowy do gry. Kliknij, aby uruchomić."),
            (3, "Firefox", "firefox", "Pobieranie zakończone", "leafy-ui-main.zip (4,2 MB)"),
        ] {
            shell.push_notification(leafy_shell::notify::Notification {
                id,
                app: app.into(),
                icon: icon.into(),
                title: title.into(),
                body: body.into(),
                actions: vec![("default".into(), "Open".into())],
                urgency: 1,
                resident: false,
                created: now,
                ttl: Some(leafy_shell::notify::TOAST_TIME),
            });
        }
        // Past the entrance animation, so the card is drawn settled.
        if let Some(t) = shell.toast.as_mut() {
            t.shown = now - std::time::Duration::from_secs(1);
        }
    }
    // Straight from Shell::new the settings panel stays closed so the shot is
    // the desktop itself, not an open Settings window.
    let _ = &shell.settings.open;

    let start = Instant::now();
    for frame in 0..60 {
        shell.tick(start + Duration::from_millis(frame * 16), 1.0 / 60.0);
    }
    // Open the windows mid-flight so the shot shows the animation, not its end.
    let term = shell.wm.open("terminal", "LeafyUI — terminal");
    let edit = shell.wm.open("editor", "src/main.rs — editor");
    // The same work area the real compositor hands the WM (bar struts
    // honoured) — the old hard-coded 40px let Decor title bars slide up
    // underneath the top bar in preview8.
    let refs: Vec<&leafy_core::layout::BarSpec> = shell
        .bars
        .iter()
        .filter(|b| b.monitor == "PREVIEW-1")
        .map(|b| &b.spec)
        .collect();
    let work = leafy_core::layout::work_area(screen, &refs);
    shell.wm.arrange(work, leafy_core::state::Arrange::default());
    // Floating windows keep their spawn rects; place them side by side in
    // the work area so their Decor title bars sit below the top bar.
    let top = work.y;
    shell.wm.set_rect(term, Rect::new(48.0, top + 56.0, 720.0, 470.0));
    shell.wm.set_rect(edit, Rect::new(832.0, top + 56.0, 720.0, 470.0));
    for frame in 60..70 {
        shell.tick(start + Duration::from_millis(frame * 16), 1.0 / 60.0);
    }
    // Preview variants: MUSIC opens Now Playing with fake playing media
    // (WaveSlide visible), TABLET enables gestures + recents overlay.
    if std::env::var_os("LEAFY_PREVIEW_MUSIC_REAL").is_some() {
        shell.open_music_panel();
        shell.music.ensure_library();
        shell.music.finish_loading();
        if let Some(track) = shell
            .music
            .track_list
            .iter()
            .find(|t| t.path.with_extension("lrc").is_file())
            .cloned()
        {
            shell.music.note_playing(&track.path);
            shell.music.finish_loading();
            shell.media.title = track.title.clone();
            shell.media.artist = track.artist.clone();
            shell.media.playing = true;
            shell.media.progress = 0.4;
            shell.media.position = 88.0;
            shell.media.length = 220.0;
        }
        // Dev-only knobs for looking at one state of the panel.
        let number = |name: &str| std::env::var(name).ok().and_then(|v| v.parse::<f32>().ok());
        if let Some(tab) = number("LEAFY_PREVIEW_MUSIC_TAB") {
            shell.music.set_tab(tab as usize);
        }
        if let Ok(filter) = std::env::var("LEAFY_PREVIEW_MUSIC_FILTER") {
            shell.music.set_filter(filter);
        }
        if let Some(row) = number("LEAFY_PREVIEW_MUSIC_SELECT") {
            shell.music.selected = row as usize;
        }
        if let Some(row) = number("LEAFY_PREVIEW_MUSIC_DRILL") {
            shell.music.activate_row(row as usize);
        }
        if let Some(notches) = number("LEAFY_PREVIEW_MUSIC_SCROLL") {
            shell.music.scroll_rows(notches);
        }
        if let Some(path) = std::env::var_os("LEAFY_PREVIEW_COVER") {
            if let Some(image) = leafy_render::png::load_image(std::path::Path::new(&path)) {
                shell.music.cover = Some(std::sync::Arc::new(image));
            }
        }
        if std::env::var_os("LEAFY_PREVIEW_PAUSED").is_some() {
            shell.media.playing = false;
        }
    }
    if std::env::var_os("LEAFY_PREVIEW_MUSIC").is_some() {
        shell.media.title = "Midnight Drive".to_string();
        shell.media.artist = "Leafy Ensemble".to_string();
        shell.media.playing = true;
        shell.media.progress = 0.42;
        shell.media.position = 105.0;
        shell.media.length = 250.0;
        shell.open_music_panel();
    }
    // A single frame never runs the easing that settles the progress wave, so
    // put it where it would be after a second of playing or of pause.
    if shell.music.open {
        shell.music.wave_amp = if shell.media.playing { 1.0 } else { 0.0 };
    }
    if std::env::var_os("LEAFY_PREVIEW_FILES").is_some() {
        shell.files.open = true;
    }
    if std::env::var_os("LEAFY_PREVIEW_NOTES").is_some() {
        shell.notes.open = true;
        shell.notes.new_note();
    }
    if std::env::var_os("LEAFY_PREVIEW_GALLERY").is_some() {
        shell.open_gallery_panel();
        // Thumbnails arrive from the background worker; a few repaints let a
        // preview/screenshot show real photos instead of placeholders.
        for _ in 0..10 {
            let mut warm = Scene::new();
            warm.clear(screen.w, screen.h);
            shell.draw(screen, &mut warm);
            std::thread::sleep(std::time::Duration::from_millis(120));
        }
    }
    if std::env::var_os("LEAFY_PREVIEW_TASKS").is_some() {
        shell.open_tasks();
        if shell.tasks.tasks.is_empty() {
            shell.tasks.tasks = vec![
                leafy_apps::tasks::Task { title: "Finish the Files rename flow".into(), done: true, priority: 1 },
                leafy_apps::tasks::Task { title: "Polish Material glass corners".into(), done: false, priority: 2 },
                leafy_apps::tasks::Task { title: "Add gallery thumbnails".into(), done: false, priority: 1 },
                leafy_apps::tasks::Task { title: "Write the weekly notes".into(), done: false, priority: 0 },
            ];
        }
    }
    if std::env::var_os("LEAFY_PREVIEW_SETTINGS").is_some() {
        shell.open_settings_panel();
        if let Some(index) = std::env::var("LEAFY_PREVIEW_SETTINGS_SECTION")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
        {
            shell.settings.section = leafy_shell::settings::Section::ALL
                [index.min(leafy_shell::settings::Section::ALL.len() - 1)];
        }
    }
    if std::env::var_os("LEAFY_PREVIEW_CALC").is_some() {
        shell.open_calc();
        for key in ["1", "2", "3", "×", "4"] {
            shell.calc.press(key);
        }
        if std::env::var_os("LEAFY_PREVIEW_CALC_SCI").is_some() {
            shell.calc.mode = 1;
        }
        if std::env::var_os("LEAFY_PREVIEW_CALC_CONV").is_some() {
            shell.calc.set_mode(2);
            shell.calc.expr = "5".into();
            shell.calc.set_category(0);
            shell.calc.set_from(1);
            shell.calc.set_to(3);
        }
        if std::env::var_os("LEAFY_PREVIEW_CALC_CURRENCY").is_some() {
            let mut rates = std::collections::HashMap::new();
            rates.insert("USD".to_string(), 1.0);
            rates.insert("EUR".to_string(), 0.92);
            rates.insert("PLN".to_string(), 3.65);
            rates.insert("GBP".to_string(), 0.79);
            rates.insert("JPY".to_string(), 155.0);
            rates.insert("CHF".to_string(), 0.88);
            rates.insert("CAD".to_string(), 1.36);
            rates.insert("AUD".to_string(), 1.52);
            rates.insert("CNY".to_string(), 7.2);
            rates.insert("UAH".to_string(), 41.0);
            rates.insert("SEK".to_string(), 10.5);
            rates.insert("CZK".to_string(), 23.0);
            shell.calc.set_mode(2);
            shell.calc.expr = "100".into();
            let currency = leafy_apps::calc::CATEGORIES
                .iter()
                .position(|cat| cat.id == "currency")
                .unwrap_or(0);
            shell.calc.set_category(currency);
            shell.calc.set_from(0);
            shell.calc.set_to(3);
            shell.calc.set_currency_rates(rates);
        }
    }
    if std::env::var_os("LEAFY_PREVIEW_GAME").is_some() {
        shell.game.open = true;
        shell.game.restart(7);
        shell.game.flip(0);
        shell.game.flip(1);
    }
    // `LEAFY_PREVIEW_AUTH=1`: the administrator's password dialog.
    if std::env::var_os("LEAFY_PREVIEW_AUTH").is_some() {
        use leafy_shell::auth::Event;
        shell.auth.event(Event::Begin { id: 1, message: "Authentication is required to set the system timezone.".into(), user: leafy_shell::lock::current_username() });
        shell.auth.event(Event::Prompt { id: 1, text: "Password: ".into(), echo: false });
        shell.auth.skip_intro();
    }
    // `LEAFY_PREVIEW_LOCK=1`: two characters typed; `=empty`: none; `=menu`:
    // the power menu with Restart waiting for its second tap.
    if let Some(v) = std::env::var_os("LEAFY_PREVIEW_LOCK") {
        shell.lock.lock();
        if v != "empty" {
            shell.lock.push_char('a');
            shell.lock.push_char('b');
        }
        if v == "menu" {
            shell.lock.toggle_menu();
            shell.lock.armed = Some(leafy_shell::power::PowerAction::Reboot);
        }
        shell.lock.skip_intro();
    }
    if std::env::var_os("LEAFY_PREVIEW_POWER").is_some() {
        shell.power.open = true;
    }
    // Calendar + notifications popup (clock click).
    if std::env::var_os("LEAFY_PREVIEW_CAL").is_some() {
        shell.notify("LeafyUI", "Nested compositor is running.");
        shell.notify("Battery", "62% remaining");
        shell.dt = leafy_shell::datetime::DateTime::now();
        shell.open_calendar();
        // Let the popup and its rows finish entering.
        let mut scene = Scene::new();
        scene.clear(screen.w, screen.h);
        shell.draw_on("", screen, &mut scene);
        for frame in 0..60 {
            shell.tick(start + Duration::from_millis(frame * 16), 1.0 / 60.0);
        }
        // `LEAFY_PREVIEW_NOTIF_DRAG=1`: the second row held and dragged
        // 70 px, to review the dynamic corners mid-swipe.
        if std::env::var_os("LEAFY_PREVIEW_NOTIF_DRAG").is_some() {
            shell.toast = None;
            let shown = shell.notifications.len().min(shell.config.theme.notif_max as usize);
            let layout = leafy_shell::calendar::layout_for(screen, shell.theme.density.scale, shown);
            if let Some(r) = layout.rows.get(1) {
                let (x, y) = (r.x + 60.0, r.y + r.h * 0.5);
                shell.pointer_button(x, y, true);
                shell.pointer_move(x + 70.0, y);
                for frame in 60..100 {
                    shell.tick(start + Duration::from_millis(frame * 16), 1.0 / 60.0);
                }
            }
        }
    }
    // Start menu (Super / dock star), category grid by default.
    if std::env::var_os("LEAFY_PREVIEW_START").is_some() {
        shell.open_launcher();
        // `LEAFY_PREVIEW_FOLDER=0..3` previews one category opened as a folder.
        if let Some(slot) = std::env::var("LEAFY_PREVIEW_FOLDER")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
        {
            shell.launcher.folder = Some(slot.min(3));
        }
        // `LEAFY_PREVIEW_START_MS=120` freezes the opening animation that many
        // milliseconds in (to review the enter transition); otherwise let the
        // open spring and the card cascade settle.
        if let Some(ms) = std::env::var("LEAFY_PREVIEW_START_MS").ok().and_then(|v| v.parse::<u64>().ok()) {
            for frame in 0..(ms / 4).max(1) {
                shell.tick(start + Duration::from_millis(frame * 4), 1.0 / 250.0);
            }
            shell.launcher.opened_at = Some(Instant::now() - Duration::from_millis(ms));
        } else {
            for frame in 70..145 {
                shell.tick(start + Duration::from_millis(frame * 16), 1.0 / 60.0);
            }
            shell.launcher.opened_at = Some(Instant::now() - Duration::from_secs(2));
        }
    }
    // Glitter-style global search. `LEAFY_PREVIEW_SEARCH=<query>` previews
    // typed results; plain `=1` shows the empty state.
    if let Some(value) = std::env::var_os("LEAFY_PREVIEW_SEARCH") {
        shell.open_search();
        let query = value.to_string_lossy();
        if query != "1" {
            shell.search_panel.query = query.to_string();
            shell.refresh_search();
        }
        for frame in 70..120 {
            shell.tick(start + Duration::from_millis(frame * 16), 1.0 / 60.0);
        }
        shell.search_panel.opened_at = Some(Instant::now() - Duration::from_secs(2));
    }
    // `LEAFY_PREVIEW_CC_T=0.6`: Control Center frozen part way out of its
    // bar chip (the liquid neck of `morph::emerge`).
    if let Some(t) = std::env::var("LEAFY_PREVIEW_CC_T").ok().and_then(|v| v.parse::<f32>().ok()) {
        shell.open_cc();
        shell.cc.spring.position = t;
        shell.cc.spring.velocity = 0.0;
    }
    // `LEAFY_PREVIEW_TABLET=1` (or `recents`) previews tablet mode; with
    // `recents` the recents overlay is open too.
    if let Ok(v) = std::env::var("LEAFY_PREVIEW_TABLET") {
        shell.config.theme.tablet_mode = true;
        shell.layout("PREVIEW-1", screen);
        // `recents` (Android), `recents-ios`, `recents-miui`: the overview.
        if let Some(style) = v.strip_prefix("recents") {
            shell.config.theme.recents_style = match style {
                "-ios" => leafy_core::config::RecentsStyle::Ios,
                "-miui" => leafy_core::config::RecentsStyle::Miui,
                _ => leafy_core::config::RecentsStyle::Android,
            };
            shell.open_recents();
            // `LEAFY_PREVIEW_RECENTS_T=0.5`: mid-way through opening.
            let t = std::env::var("LEAFY_PREVIEW_RECENTS_T").ok().and_then(|v| v.parse().ok()).unwrap_or(1.0);
            shell.tablet.recent_anim.reset_to(t);
        }
        // Like a freshly opened app: maximized, so the bars take its colour.
        if let Some(id) = shell.wm.focused() {
            let work = shell.work_area();
            shell.wm.set_maximized(id, true, work);
            shell.tablet.covered = true;
            shell.tablet.status_anim.reset_to(1.0);
        }
        // `LEAFY_PREVIEW_TABLET=back`: the back arrow, armed, mid-swipe.
        if v == "back" {
            let mut b = leafy_shell::tablet::BackSwipe::new(true, 2.0, 420.0);
            b.update(80.0, 440.0, shell.theme.density.scale);
            b.active_t = 1.0;
            shell.tablet.back = Some(b);
            let mut r = leafy_shell::tablet::BackSwipe::new(false, 1598.0, 300.0);
            r.update(1570.0, 300.0, shell.theme.density.scale);
            shell.tablet.back_exit = Some((r, false, 0.0));
        }
        // `shade`: the control sheet pulled down (`shade-pull`: half way).
        if v.starts_with("shade") {
            shell.open_cc();
            let p = if v == "shade-pull" { 0.55 } else { 1.0 };
            shell.cc.spring.reset_to(p);
            if p < 1.0 {
                shell.cc.pull = Some(p);
            }
        }
        // `home`: the home screen with its icons and the dock.
        if v.starts_with("home") {
            shell.apps.ensure_scanned();
            shell.go_home();
            shell.home.shown_t = 1.0;
            if v == "home-edit" {
                shell.home.editing = true;
                shell.home.edit_t = 1.0;
            }
            shell.tablet.show_taskbar(std::time::Instant::now());
            shell.tablet.taskbar_anim.reset_to(1.0);
            // `home-widgets`: every widget placed; `home-picker`: the picker.
            if v == "home-resize" {
                let mut warm = Scene::new();
                warm.clear(screen.w, screen.h);
                shell.draw(screen, &mut warm);
                shell.home.editing = true;
                shell.home.edit_t = 1.0;
                shell.home.selected = shell.home.items.iter().position(|i| i.id.starts_with("widget:clock"));
            }
            if v == "home-widgets" || v == "home-picker" {
                let mut warm = Scene::new();
                warm.clear(screen.w, screen.h);
                shell.draw(screen, &mut warm);
                if v == "home-widgets" {
                    for k in leafy_shell::homewidgets::Kind::ALL {
                        shell.home.add_widget(k);
                    }
                } else {
                    let opened = std::time::Instant::now().checked_sub(std::time::Duration::from_secs(1)).unwrap_or_else(std::time::Instant::now);
                    shell.home.picker = Some(leafy_shell::home::Picker { opened, sheet: Default::default(), cards: Vec::new() });
                }
            }
            let mut warm = Scene::new();
            for _ in 0..8 {
                warm.clear(screen.w, screen.h);
                shell.draw(screen, &mut warm);
                std::thread::sleep(std::time::Duration::from_millis(50));
                shell.icon_cache.poll();
            }
        }
        // `taskbar`: the transient taskbar raised over the app.
        if v == "taskbar" {
            shell.apps.ensure_scanned();
            shell.tablet.show_taskbar(std::time::Instant::now());
            shell.tablet.taskbar_anim.reset_to(1.0);
            let mut warm = Scene::new();
            for _ in 0..12 {
                warm.clear(screen.w, screen.h);
                shell.draw(screen, &mut warm);
                std::thread::sleep(std::time::Duration::from_millis(60));
                shell.icon_cache.poll();
            }
        }
        // `drawer` (all apps) and `drawer-menu` (with an icon's menu open),
        // over the home screen.
        if v.starts_with("osk") {
            // `osk`: letters with a key held; `osk-accents`: the ą á … popup;
            // `osk-sym`: symbols; `osk-num`: a number field.
            let purpose = if v == "osk-num" { leafy_shell::osk::Purpose::Digits } else { leafy_shell::osk::Purpose::Text };
            shell.osk_show(purpose, true, Some(""));
            let t0 = Instant::now();
            for i in 0..90 {
                shell.osk.tick(t0 + Duration::from_millis(i * 16), 1.0 / 60.0, true);
            }
            if v == "osk-sym" {
                shell.osk.page = leafy_shell::osk::Page::Symbols;
            }
            let bottom = screen.bottom() - leafy_shell::tablet::nav_height(shell.theme.density.scale);
            shell.osk.layout(screen, bottom, shell.theme.density.scale);
            let pick = if v == "osk-accents" { "a" } else { "g" };
            if let Some(k) = shell.osk.keys.iter().find(|k| k.kind == leafy_shell::osk::KeyKind::Char(pick.into())) {
                let (x, y) = (k.rect.x + k.rect.w * 0.5, k.rect.y + k.rect.h * 0.5);
                let at = Instant::now() - Duration::from_millis(if v == "osk-accents" { 400 } else { 200 });
                shell.osk.press(1, x, y, at);
                if v == "osk-accents" {
                    shell.osk.tick(Instant::now(), 0.016, true);
                }
            }
        }
        if v.starts_with("drawer") {
            // `drawer-cat`: the iOS-like categories; `drawer-cat-open`: one open.
            if v.starts_with("drawer-cat") {
                shell.config.theme.drawer_style = leafy_core::config::DrawerStyle::Categories;
            }
            shell.go_home();
            shell.tablet.covered = false;
            shell.tablet.status_anim.reset_to(0.0);
            shell.open_launcher();
            shell.launcher.open_spring.reset_to(1.0);
            // Icons load on a worker: draw, wait for them, draw again.
            let mut warm = Scene::new();
            for _ in 0..12 {
                warm.clear(screen.w, screen.h);
                shell.draw(screen, &mut warm);
                std::thread::sleep(std::time::Duration::from_millis(60));
                shell.icon_cache.poll();
            }
            if v == "drawer-cat-open" {
                shell.drawer.category = shell.drawer.tiles.first().map(|t| t.0);
                warm.clear(screen.w, screen.h);
                shell.draw(screen, &mut warm);
            }
            if v == "drawer-menu" {
                if let (Some(l), Some(&app)) = (shell.drawer.layout, shell.drawer.order.get(8)) {
                    let cell = l.cell(8, 0.0);
                    let scale = shell.theme.density.scale;
                    shell.drawer.menu = Some(leafy_shell::drawer::Menu {
                        app,
                        rows: leafy_shell::drawer::menu_rows(cell, &l, scale),
                        opened: std::time::Instant::now() - std::time::Duration::from_secs(1),
                        docked: false,
                    });
                }
            }
        }
    }
    // AltTab on demand only (LEAFY_PREVIEW_ALTTAB=1): an open switcher in
    // the default shot hid the Decor frames it was supposed to show off.
    if std::env::var_os("LEAFY_PREVIEW_ALTTAB").is_some() {
        shell.alt_tab.step(&shell.wm, 1);
    }

    // GPU preview with glass under windows (what the backends draw): the
    // shell then paints only titles and buttons of the frames.
    let glass_preview = std::env::var_os("LEAFY_GPU_PNG").is_some() && shell.config.decor.window_blur;
    shell.theme.window_backdrops = glass_preview;
    let mut scene = Scene::new();
    scene.clear(screen.w, screen.h);
    shell.draw(screen, &mut scene);
    let mut canvas = Canvas::new(screen.w as u32, screen.h as u32);
    let wallpaper_img = leafy_core::wallpaper::resolve_image(&shell.config.wallpaper_image)
        .and_then(|p| leafy_render::png::load_image(&p))
        .map(|img| leafy_render::png::resize_cover(&img, screen.w as u32, screen.h as u32));
    if let Some(img) = &wallpaper_img {
        canvas.draw_image(screen, img);
    } else {
    // Wallpaper: Catppuccin base with three very soft tonal glows (mauve
    // low-right, blue high-left, pink low-left) and film grain. Glitter ships
    // photographic wallpapers; until an image loader exists this is the
    // procedural stand-in, tuned to read like a blurred photo instead of the
    // flat purple blob it replaced (one giant disc centred on screen was the
    // single loudest "AI slop" cue in preview9).
    // Wallpaper: per-pixel Catppuccin field — base gradient plus three
    // additive tonal glows and a vignette. Computed analytically instead of
    // stacking translucent discs, because the discs left visible concentric
    // bands (the "AI render" tell) where the 8-bit edges added up.
    let pw = canvas.width as f32;
    let ph = canvas.height.max(1) as f32;
    let top = shell.theme.roles.surface_dim;
    let bot = shell.theme.roles.surface;
    let blobs = [
        (0.78f32, 0.72f32, 0.62f32, shell.theme.roles.primary, 84.0f32),
        (0.16f32, 0.18f32, 0.52f32, shell.theme.roles.tertiary, 46.0f32),
        (0.30f32, 1.05f32, 0.46f32, shell.theme.roles.secondary, 34.0f32),
    ];
    let aspect = pw / ph;
    let mut seed: u32 = 0x9e37_79b9;
    for y in 0..canvas.height {
        let fy = y as f32 / (ph - 1.0).max(1.0);
        let base = top.mix(bot, fy);
        for x in 0..canvas.width {
            let fx = x as f32 / pw;
            let mut r = base.r as f32;
            let mut g = base.g as f32;
            let mut b = base.b as f32;
            for (cx, cy, rad, col, peak) in blobs.iter() {
                let dx = (fx - cx) * aspect;
                let dy = fy - cy;
                let d = (dx * dx + dy * dy).sqrt() / rad;
                let t = d.clamp(0.0, 1.0);
                let s = 1.0 - t;
                let f = s * s * (3.0 - 2.0 * s);
                let a = peak * f;
                r += col.r as f32 * a / 255.0;
                g += col.g as f32 * a / 255.0;
                b += col.b as f32 * a / 255.0;
            }
            let vx = fx - 0.5;
            let vy = fy - 0.5;
            let vig = 1.0 - 0.42 * (vx * vx + vy * vy);
            // Static grain: hides 8-bit banding in the large gradient.
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            let n = ((seed >> 24) & 3) as f32 - 1.0;
            let i = ((y * canvas.width + x) * 4) as usize;
            canvas.pixels[i] = (r * vig + n).clamp(0.0, 255.0) as u8;
            canvas.pixels[i + 1] = (g * vig + n).clamp(0.0, 255.0) as u8;
            canvas.pixels[i + 2] = (b * vig + n).clamp(0.0, 255.0) as u8;
            canvas.pixels[i + 3] = 255;
        }
    }
    }
    // With window glass the windows go on their own layer: wallpaper, then
    // each window's glass, then the (translucent, like kitty) clients.
    let wall_px = glass_preview.then(|| canvas.pixels.clone());
    let mut layer = Canvas::new(canvas.width, canvas.height);
    let mut panes = Vec::new();
    let coverage = {
        let g = shell.theme.panel_glass(shell.theme.roles.container, 0.96);
        (g.tint_strength * g.opacity).clamp(0.0, 1.0)
    };
    // Tablet recents: the windows fade out and their pictures go on the
    // cards; a second pass paints them, unfaded, for those pictures.
    let thumbs: Vec<leafy_shell::recents::Thumb> = shell.window_thumbs().to_vec();
    let mut thumb_src = (!thumbs.is_empty()).then(|| Canvas::new(canvas.width, canvas.height));
    let windows_fade = shell.windows_alpha();
    for pass in 0..if thumb_src.is_some() { 2 } else { 1 } {
    // Text for the placeholder windows is painted into its own scene before
    // the shell scene, so Decor/panels stay on top.
    let mut content = Scene::new();
    content.clear(screen.w, screen.h);
    let win: &mut Canvas = if pass == 1 {
        thumb_src.as_mut().expect("second pass only with thumbnails")
    } else if glass_preview {
        &mut layer
    } else {
        &mut canvas
    };
    // Locked: the compositor draws no window (see `window_frames`).
    let fade = if shell.lock.open { 0.0 } else if pass == 1 { 1.0 } else { windows_fade };
    // Placeholder windows: the same transform the compositor applies, so the
    // open animation and motion blur are visible in the shot.
    for window in shell.wm.windows() {
        if window.rect.is_empty() {
            continue;
        }
        let mut t = window.transform(shell.config.window_style);
        t.alpha *= fade;
        if t.alpha <= 0.01 {
            continue;
        }
        let base = window.rect;
        let w = base.w * t.scale;
        let h = base.h * t.scale;
        let rect = Rect::new(
            base.x + t.dx + (base.w - w) * 0.5,
            base.y + t.dy + (base.h - h) * 0.5,
            w,
            h,
        );
        // The client surface only: Decor paints the frame, title bar and
        // traffic lights on top of it. The old square 3px ring drawn here
        // sat *inside* Decor's rounded frame and is what made every window
        // look like a pasted rectangle in preview9.
        if glass_preview {
            if pass == 0 {
                if let Some(b) = shell.window_backdrop(window.id) {
                    panes.push(window_glass::Pane::from_backdrop(&b, t.alpha, (t.dx, t.dy), 1.0));
                }
            }
            // A translucent client tinted like the panels (kitty, synced).
            win.rounded_rect(rect, 0.0, shell.theme.roles.container.with_alpha(t.alpha * coverage));
        } else {
            win.rounded_rect(
                rect,
                18.0,
                shell.theme.roles.container.with_alpha(t.alpha * 0.92),
            );
        }
        // Placeholder content: a real terminal/editor transcript rather than
        // grey skeleton bars. The old bars were the loudest "AI mockup" tell
        // in every screenshot; text in the app's own palette reads as a
        // running session.
        if rect.w > 180.0 && rect.h > 120.0 {
            // Start below Decor's 34px title bar + 6px border.
            // Decor's title bar sits *above* the client rect, so the content
            // pane starts at the client edge (6px = frame border). The old
            // +40 offset left an empty band under every title bar.
            let pane = Rect::new(rect.x + 6.0, rect.y + 6.0, rect.w - 12.0, rect.h - 12.0);
            if !glass_preview {
                win.rounded_rect(pane, 12.0, shell.theme.roles.surface.with_alpha(t.alpha * 0.92));
            }
            let mono = 3u8;
            let px = 13.0;
            let line_h = 20.0;
            let mut quads = Vec::new();
            let lines: &[&str] = if window.app_id.contains("editor") {
                &[
                    "fn main() {",
                    "    let theme = Theme::catppuccin(Mocha);",
                    "    let mut shell = Shell::new(theme);",
                    "    shell.run();",
                    "}",
                ]
            } else {
                &[
                    "yumi@leafy ~ % fastfetch",
                    "",
                    "OS       LeafyUI (Rust, Smithay)",
                    "Kernel   6.18-generic",
                    "Shell    leafy-shell",
                    "WM       leafy-compositor",
                    "CPU      Intel Core i5-1035G4",
                    "GPU      Iris Plus Graphics G4",
                    "Memory   812 MiB / 7.62 GiB",
                ]
            };
            for (i, line) in lines.iter().enumerate() {
                let col = if i == 0 {
                    shell.theme.roles.primary.with_alpha(t.alpha)
                } else {
                    shell.theme.roles.on_surface.with_alpha(t.alpha * 0.86)
                };
                quads.clear();
                shell.text.layout(line, mono, px, pane.x + 18.0, pane.y + 24.0 + i as f32 * line_h, col, &mut quads);
                content.push_text(&quads, Some(pane));
            }
        }
        if shell.config.motion_blur > 0.01 && t.velocity.abs() > 60.0 {
            let trail = t.trail(shell.config.motion_blur);
            let ghost = Rect::new(
                rect.x - t.dx + trail.dx,
                rect.y - t.dy + trail.dy,
                rect.w,
                rect.h,
            );
            win.rounded_rect(
                ghost,
                18.0,
                shell.theme.roles.primary.with_alpha(trail.alpha * 0.35),
            );
        }
    }
    win.paint(&content, shell.text.atlas());
    }
    let glass_layers = wall_px.map(|wall| {
        let w = canvas.width;
        let h = canvas.height;
        // The CPU picture: clients straight over the wallpaper.
        for i in (0..layer.pixels.len()).step_by(4) {
            let a = layer.pixels[i + 3] as f32 / 255.0;
            for c in 0..3 {
                let d = canvas.pixels[i + c] as f32;
                canvas.pixels[i + c] = (layer.pixels[i + c] as f32 * a + d * (1.0 - a)) as u8;
            }
        }
        // Premultiplied for the GPU.
        let mut pm = layer.pixels.clone();
        for px in pm.chunks_exact_mut(4) {
            let a = px[3] as f32 / 255.0;
            for c in 0..3 {
                px[c] = (px[c] as f32 * a) as u8;
            }
        }
        (
            leafy_render::png::Image { width: w, height: h, rgba: wall },
            leafy_render::png::Image { width: w, height: h, rgba: pm },
        )
    });
    // GPU check: same scene through the GL renderer on a headless context,
    // over the CPU-painted desktop so glass has something to sample.
    if let Some(gpu_path) = std::env::var_os("LEAFY_GPU_PNG") {
        let (w, h) = (canvas.width, canvas.height);
        let background = leafy_render::png::Image { width: w, height: h, rgba: canvas.pixels.clone() };
        let blurred = leafy_render::png::box_blur(&background, 6);
        // −1 is what the real backends use (`GpuShell::new`); the preview must
        // match them or the picture comes out upside down.
        let flip: f32 = std::env::var("LEAFY_GPU_FLIP").ok().and_then(|v| v.parse().ok()).unwrap_or(-1.0);
        let t0 = Instant::now();
        let mut atlas = shell.text.atlas_mut();
        let glass = glass_layers.as_ref().map(|(wall, layer)| (wall, layer, panes.as_slice()));
        match gpu_selftest::render(&scene, &mut atlas, &background, &blurred, flip, glass) {
            Ok(bytes) => {
                let mut out = Canvas::new(w, h);
                let n = out.pixels.len().min(bytes.len());
                out.pixels[..n].copy_from_slice(&bytes[..n]);
                if let Some(src) = &thumb_src {
                    paint_thumbs(&mut out, src, &thumbs, &shell);
                }
                std::fs::write(&gpu_path, out.to_png())?;
                println!("gpu preview: {} ({:?})", std::path::Path::new(&gpu_path).display(), t0.elapsed());
            }
            Err(e) => eprintln!("gpu preview failed: {e}"),
        }
    }
    canvas.paint(&scene, shell.text.atlas());
    if let Some(src) = &thumb_src {
        paint_thumbs(&mut canvas, src, &thumbs, &shell);
    }
    let png = canvas.to_png();
    std::fs::write(path, &png)?;
    println!(
        "preview: {} ({}×{}, {} bytes)",
        path.display(),
        screen.w,
        screen.h,
        png.len()
    );
    Ok(())
}

/// The preview's stand-in for `thumbs::draw`: each recents card gets its
/// window (painted unfaded into `src`) scaled in, over the backing, with the
/// card's rounded corners.
fn paint_thumbs(out: &mut leafy_render::software::Canvas, src: &leafy_render::software::Canvas, thumbs: &[leafy_shell::recents::Thumb], shell: &Shell) {
    let (w, h) = (out.width as i32, out.height as i32);
    let get = |x: i32, y: i32| -> [f32; 4] {
        let x = x.clamp(0, src.width as i32 - 1) as usize;
        let y = y.clamp(0, src.height as i32 - 1) as usize;
        let i = (y * src.width as usize + x) * 4;
        [src.pixels[i] as f32, src.pixels[i + 1] as f32, src.pixels[i + 2] as f32, src.pixels[i + 3] as f32 / 255.0]
    };
    for t in thumbs {
        let Some(win) = shell.wm.window(t.id) else { continue };
        let k = t.rect.w / win.rect.w.max(1.0);
        let x0 = t.pic.x.max(t.bounds.x).floor().max(0.0) as i32;
        let y0 = t.pic.y.max(t.bounds.y).floor().max(0.0) as i32;
        let x1 = (t.pic.right().min(t.bounds.right()).ceil() as i32).min(w);
        let y1 = (t.pic.bottom().min(t.bounds.bottom()).ceil() as i32).min(h);
        let hs = (t.clip.w * 0.5, t.clip.h * 0.5);
        let r = t.radius.min(hs.0).min(hs.1).max(0.0);
        let c = (t.clip.x + hs.0, t.clip.y + hs.1);
        for y in y0..y1 {
            for x in x0..x1 {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let q = ((px - c.0).abs() - (hs.0 - r), (py - c.1).abs() - (hs.1 - r));
                let outside = (q.0.max(0.0).powi(2) + q.1.max(0.0).powi(2)).sqrt() + q.0.max(q.1).min(0.0) - r;
                let m = (0.5 - outside).clamp(0.0, 1.0) * t.alpha;
                if m <= 0.0 {
                    continue;
                }
                // Backing, then the window (four taps: it shrinks a lot).
                let b = t.backing;
                let mut col = [b.r as f32, b.g as f32, b.b as f32];
                if t.rect.contains(px, py) {
                    let sx = win.rect.x + (px - t.rect.x) / k;
                    let sy = win.rect.y + (py - t.rect.y) / k;
                    let d = (0.5 / k).max(0.5);
                    let mut acc = [0.0f32; 4];
                    for (ox, oy) in [(-d, -d), (d, -d), (-d, d), (d, d)] {
                        let s = get((sx + ox) as i32, (sy + oy) as i32);
                        for i in 0..3 {
                            acc[i] += s[i] * s[3] * 0.25;
                        }
                        acc[3] += s[3] * 0.25;
                    }
                    for i in 0..3 {
                        col[i] = acc[i] + col[i] * (1.0 - acc[3]);
                    }
                }
                let i = ((y * w + x) * 4) as usize;
                for ch in 0..3 {
                    let d = out.pixels[i + ch] as f32;
                    out.pixels[i + ch] = (col[ch] * m + d * (1.0 - m)).clamp(0.0, 255.0) as u8;
                }
            }
        }
    }
}

/// One reusable overlay buffer per output size. Keys are output names so a
/// second monitor does not reuse the first monitor's image (that was the
/// "same scene copied to every output" bug). Each entry is recreated only
/// when its size changes.
pub(crate) struct ShellOverlay {
    size: (u32, u32),
    buffer: MemoryRenderBuffer,
    canvas: Option<leafy_render::software::Canvas>,
    signature: u64,
    last_generation: u32,
    /// Glass rects + radii from the last painted scene, for the GPU blur mask.
    shapes: Vec<(LeafyRect, f32)>,
    /// Scene recorded for the GPU renderer this frame (taken by the backend).
    pub(crate) gpu_scene: Option<leafy_render::Scene>,
}

impl ShellOverlay {
    pub fn new(w: u32, h: u32) -> Self {
        Self {
            size: (w.max(1), h.max(1)),
            buffer: MemoryRenderBuffer::new(
                Fourcc::Abgr8888,
                (w.max(1) as i32, h.max(1) as i32),
                1,
                Transform::Normal,
                None,
            ),
            canvas: None,
            signature: 0,
            last_generation: u32::MAX,
            shapes: Vec::new(),
            gpu_scene: None,
        }
    }

    /// GPU path: record the scene only; the backend replays it with
    /// `GpuShell` inside its frame. Nothing is rasterised on the CPU.
    pub fn prepare_gpu(&mut self, shell: &mut Shell, monitor: &str, screen: LeafyRect) {
        let mut scene = leafy_render::Scene::new();
        scene.clear(screen.w, screen.h);
        shell.draw_on(monitor, screen, &mut scene);
        // `screen` is where this output sits in the desktop; it draws from
        // its own corner.
        scene.translate(-screen.x, -screen.y);
        self.shapes.clear();
        self.gpu_scene = Some(scene);
    }

    #[allow(dead_code)]
    pub fn size(&self) -> (u32, u32) {
        self.size
    }

    pub fn shapes(&self) -> &[(LeafyRect, f32)] {
        &self.shapes
    }

    pub fn resize(&mut self, w: u32, h: u32) {
        if (w.max(1), h.max(1)) != self.size {
            self.size = (w.max(1), h.max(1));
            self.buffer = MemoryRenderBuffer::new(
                Fourcc::Abgr8888,
                (self.size.0 as i32, self.size.1 as i32),
                1,
                Transform::Normal,
                None,
            );
            self.canvas = None;
            self.signature = 0;
            self.last_generation = u32::MAX;
        }
    }

    /// Paint `shell` at `screen` into the buffer (only when dirty) and return
    /// a render element positioned at the output origin. `monitor` filters
    /// bars to this output only (empty = all, for the single-output nested
    /// backend whose layout key cannot be a connector name).
    pub fn element<R>(
        &mut self,
        renderer: &mut R,
        shell: &mut Shell,
        monitor: &str,
        screen: LeafyRect,
        scale: f32,
        backdrop: Option<(&leafy_render::png::Image, u64)>,
    ) -> Option<MemoryRenderBufferRenderElement<R>>
    where
        R: ImportAll + ImportMem,
        <R as smithay::backend::renderer::RendererSuper>::TextureId: Clone + Send + 'static,
    {
        use leafy_render::{Cmd, Scene};

        // The buffer is in the output's own pixels.
        let full = LeafyRect::new(0.0, 0.0, screen.w * scale, screen.h * scale);
        self.resize(full.w.round().max(1.0) as u32, full.h.round().max(1.0) as u32);

        let mut scene = Scene::new();
        scene.clear(screen.w, screen.h);
        shell.draw_on(monitor, screen, &mut scene);
        scene.translate(-screen.x, -screen.y);
        let generation = shell.text.atlas().generation();
        self.shapes.clear();
        for cmd in &scene.cmds {
            if let Cmd::Glass(g) = cmd {
                self.shapes.push((g.rect, g.radius));
                // The goo shape a popup is melting out of gets the blur too.
                if let Some(o) = g.goo.filter(|o| o.k > 0.0) {
                    self.shapes.push((o.rect, o.corners.max()));
                }
            }
        }
        scene.transform_from(0, (0.0, 0.0), scale, 0.0, 0.0);
        scene.size = (full.w, full.h);
        let signature = scene_signature(&scene)
            ^ ((generation as u64) << 56)
            ^ backdrop.map(|(_, tag)| tag).unwrap_or(0);
        let dirty = self.canvas.is_none() || signature != self.signature;
        self.last_generation = generation;

        if dirty {
            self.signature = signature;
            let mut canvas = std::mem::replace(
                &mut self.canvas,
                Some(leafy_render::software::Canvas::new(self.size.0, self.size.1)),
            )
            .unwrap_or_else(|| leafy_render::software::Canvas::new(self.size.0, self.size.1));
            canvas.fill(leafy_core::Color::TRANSPARENT);
            // Glass samples the canvas underneath; in the compositor the
            // overlay starts empty, so give every glass shape its blurred
            // wallpaper patch before painting. Without this the pills fell
            // back to a flat tint.
            if let Some((img, _)) = backdrop {
                for cmd in &scene.cmds {
                    if let Cmd::Glass(g) = cmd {
                        canvas.draw_backdrop(g, img, full);
                    }
                }
            }
            canvas.paint(&scene, shell.text.atlas());
            let (w, h) = (self.size.0 as i32, self.size.1 as i32);
            let mut context = self.buffer.render();
            let pixels_ref = &canvas.pixels;
            let _ = context.draw(|pixels| {
                let len = pixels.len().min(pixels_ref.len());
                if len > 0 {
                    pixels[..len].copy_from_slice(&pixels_ref[..len]);
                }
                Result::<_, ()>::Ok(vec![Rectangle::from_size(Size::from((w, h)))])
            });
            context.update_opaque_regions(None);
            self.canvas = Some(canvas);
        }

        MemoryRenderBufferRenderElement::from_buffer(
            renderer,
            (0.0, 0.0),
            &self.buffer,
            Some(1.0),
            None,
            None,
            Kind::Unspecified,
        )
        .ok()
    }
}

fn scene_signature(scene: &leafy_render::Scene) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut mix = |v: u64| {
        hash ^= v.wrapping_add(0x9e37_79b9_7f4a_7c15);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        hash ^= hash >> 29;
    };
    mix(scene.cmds.len() as u64);
    mix((scene.size.0.to_bits() as u64) << 32 | scene.size.1.to_bits() as u64);
    for v in &scene.vertices {
        mix((v.pos[0].to_bits() as u64) << 32 | v.pos[1].to_bits() as u64);
        mix((v.local[0].to_bits() as u64) << 32 | v.local[1].to_bits() as u64);
        mix((v.uv[0].to_bits() as u64) << 32 | v.uv[1].to_bits() as u64);
        mix(((v.color[0] * 255.0) as u64) << 48 | ((v.color[1] * 255.0) as u64) << 32 | ((v.color[2] * 255.0) as u64) << 16 | ((v.color[3] * 255.0) as u64));
    }
    mix(scene.squircle.to_bits() as u64);
    for cmd in &scene.cmds {
        let r = cmd.rect();
        mix((r.x.to_bits() as u64) << 32 | r.y.to_bits() as u64);
        mix((r.w.to_bits() as u64) << 32 | r.h.to_bits() as u64);
        match cmd {
            leafy_render::Cmd::Glass(c) => mix(((c.glass.refraction * 1000.0) as u64) ^ ((c.glass.dispersion * 1000.0) as u64) << 8 ^ ((c.glass.thickness * 100.0) as u64) << 16 ^ ((c.glass.blur_radius * 10.0) as u64) << 24 ^ ((c.glass.border * 100.0) as u64) << 40 ^ c.radius.to_bits() as u64 ^ ((c.glass.tint[0] as u64) << 32) ^ ((c.glass.tint[1] as u64) << 16) ^ c.glass.tint[2] as u64 ^ ((c.glass.opacity * 1000.0) as u64) ^ ((c.glass.tint_strength * 1000.0) as u64)),
            leafy_render::Cmd::Solid(c) => {
                mix(c.radius.to_bits() as u64 ^ c.color.a as u64);
                if let Some((h, hc)) = c.hole {
                    mix((h.x.to_bits() as u64) << 32 | h.y.to_bits() as u64);
                    mix((h.w.to_bits() as u64) << 32 | h.h.to_bits() as u64);
                    mix(hc.max().to_bits() as u64);
                }
            }
            leafy_render::Cmd::Shadow(c) => mix(c.radius.to_bits() as u64 ^ c.blur.to_bits() as u64 ^ c.color.a as u64),
            leafy_render::Cmd::Image(c) => mix(c.image as u64 ^ (c.radius.to_bits() as u64)),
            leafy_render::Cmd::Text(_) => {}
        }
    }
    hash
}

/// Map a logical rotation to Smithay's transform.
pub(crate) fn smithay_transform(rotation: leafy_core::output::Rotation) -> Transform {
    use leafy_core::output::Rotation;
    match rotation {
        Rotation::Normal => Transform::Normal,
        Rotation::R90 => Transform::_90,
        Rotation::R180 => Transform::_180,
        Rotation::R270 => Transform::_270,
    }
}


/// Vertical scroll of an axis event in wheel notches (positive = down, like
/// `wl_pointer.axis`). Wheels report 120 per notch (`v120`); touchpads report
/// a continuous value where libinput counts 15 per notch.
pub(crate) fn axis_notches<B: smithay::backend::input::InputBackend>(
    event: &impl smithay::backend::input::PointerAxisEvent<B>,
) -> f32 {
    use smithay::backend::input::Axis;
    match event.amount_v120(Axis::Vertical) {
        Some(v) => (v / 120.0) as f32,
        None => (event.amount(Axis::Vertical).unwrap_or(0.0) / 15.0) as f32,
    }
}

/// Browsers and what is built on one.
fn glides_itself(app_id: &str) -> bool {
    let id = app_id.to_lowercase();
    ["firefox", "librewolf", "zen", "waterfox", "floorp", "mozilla", "thunderbird", "chrom", "brave", "vivaldi", "opera", "edge", "helium", "electron", "code", "discord", "vesktop", "spotify", "slack", "signal", "obsidian"]
        .iter()
        .any(|n| id.contains(n))
}

/// What is left of wheel notches, sent in small steps.
pub(crate) struct WheelGlide {
    to: WlSurface,
    /// Across and down, 15 a notch.
    left: (f64, f64),
    at: Instant,
}

impl App {
    /// May the wheel glide into the app under the pointer? Not into Leafy's
    /// own apps and browsers (they glide themselves, and two glides over each
    /// other stutter), X11 (counts notches) or a game.
    fn wheel_glides(&self) -> Option<WlSurface> {
        if !self.shell.config.input.smooth_wheel || !self.shell.config.theme.animations {
            return None;
        }
        let to = self.seat.get_pointer()?.current_focus()?;
        let mut root = to.clone();
        while let Some(up) = smithay::wayland::compositor::get_parent(&root) {
            root = up;
        }
        if let Some(id) = self.window_id_of(&root) {
            let w = self.shell.wm.window(id)?;
            if w.app_id.starts_with("leafy") || glides_itself(&w.app_id) || w.fullscreen || self.xw.surface_of(id).is_some() {
                return None;
            }
        }
        Some(to)
    }

    /// Take a wheel's turn (15 a notch) for gliding; `false`: send it as is.
    pub(crate) fn wheel_turned(&mut self, dx: f64, dy: f64) -> bool {
        let Some(to) = self.wheel_glides() else { return false };
        let old = self.wheel.take().filter(|w| w.to == to);
        let (left, at) = old.map_or(((0.0, 0.0), Instant::now()), |w| (w.left, w.at));
        // Turned back: what was left the other way is dropped.
        let add = |l: f64, d: f64| if l * d < 0.0 { d } else { l + d };
        self.wheel = Some(WheelGlide { to, left: (add(left.0, dx), add(left.1, dy)), at });
        true
    }

    /// One step of it a frame: `shown` right after one was put on the screen.
    pub(crate) fn wheel_step(&mut self, time: u32, shown: bool) {
        use smithay::backend::input::{Axis, AxisSource};
        let Some(mut w) = self.wheel.take() else { return };
        let Some(pointer) = self.seat.get_pointer() else { return };
        if pointer.current_focus().as_ref() != Some(&w.to) {
            return;
        }
        let dt = w.at.elapsed().as_secs_f64();
        if dt < if shown { 0.005 } else { 0.019 } {
            self.wheel = Some(w);
            return;
        }
        w.at = Instant::now();
        let k = 1.0 - (-dt.min(0.05) * 15.0).exp();
        let part = |l: &mut f64| {
            let d = if l.abs() < 0.4 { *l } else { *l * k };
            *l -= d;
            d
        };
        let (dx, dy) = (part(&mut w.left.0), part(&mut w.left.1));
        // `Continuous`: followed exactly, with no fling after it.
        let mut frame = smithay::input::pointer::AxisFrame::new(time).source(AxisSource::Continuous);
        for (axis, d) in [(Axis::Horizontal, dx), (Axis::Vertical, dy)] {
            if d != 0.0 {
                frame = frame.value(axis, d);
            }
        }
        if w.left != (0.0, 0.0) {
            self.wheel = Some(w);
        }
        pointer.axis(self, frame);
        pointer.frame(self);
    }
}

/// Hand a scroll event to the client that holds the pointer focus.
pub(crate) fn forward_axis<B: smithay::backend::input::InputBackend>(
    app: &mut App,
    event: &impl smithay::backend::input::PointerAxisEvent<B>,
    time: u32,
) {
    use smithay::backend::input::{Axis, AxisSource};
    use smithay::input::pointer::AxisFrame;
    let Some(pointer) = app.seat.get_pointer() else {
        return;
    };
    if app.seat.get_keyboard().is_some_and(|k| k.modifier_state().ctrl) {
        let (n, (x, y)) = (axis_notches(event), app.shell.pointer_at());
        if n != 0.0 && app.shell.desk_zoom(x, y, n) {
            return;
        }
    }
    if app.shell.takes_pointer() {
        app.shell.super_wheel(axis_notches(event));
        return;
    }
    let source = event.source();
    if source == AxisSource::Wheel {
        let turn = |axis| event.amount(axis).or_else(|| event.amount_v120(axis).map(|v| v * 15.0 / 120.0)).unwrap_or(0.0);
        if app.wheel_turned(turn(Axis::Horizontal), turn(Axis::Vertical)) {
            return;
        }
    }
    // Settings → Input: touchpad scroll distance (wheels keep their notches).
    let speed = if source == AxisSource::Finger { app.shell.config.input.scroll_speed as f64 } else { 1.0 };
    let mut frame = AxisFrame::new(time).source(source);
    for axis in [Axis::Horizontal, Axis::Vertical] {
        let v120 = event.amount_v120(axis);
        // Continuous value (libinput: 15 per wheel notch); wheels that only
        // report discrete steps are converted to the same scale.
        let amount = event
            .amount(axis)
            .or_else(|| v120.map(|v| v * 15.0 / 120.0))
            .unwrap_or(0.0)
            * speed;
        if amount != 0.0 {
            frame = frame
                .relative_direction(axis, event.relative_direction(axis))
                .value(axis, amount);
            if let Some(v) = v120 {
                frame = frame.v120(axis, v as i32);
            }
        }
        // A finger lifting off ends the scroll (required for kinetic scroll).
        if source == AxisSource::Finger && event.amount(axis) == Some(0.0) {
            frame = frame.stop(axis);
        }
    }
    pointer.axis(app, frame);
    pointer.frame(app);
}

/// Ask the focused client to close (Super+Q). Closing goes through the
/// protocol so the app can prompt about unsaved work.
pub(crate) fn close_focused_window(app: &mut App) {
    if let Some(id) = app.shell.wm.focused() {
        app.request_close(id);
    }
}

fn execute_pending(actions: Vec<leafy_shell::Action>, app: &mut App) -> bool {
    app.handle_actions(actions)
}

pub fn run_nested() -> Result<(), Box<dyn std::error::Error>> {
    // The host window first: `setup` points WAYLAND_DISPLAY at our own
    // socket, and winit would then connect to itself and wait forever.
    let sandbox = std::env::var_os("LEAFY_SANDBOX").is_some();
    if sandbox {
        // Programs inside run as the same user: keep them out of this
        // process, which holds the connection to the desktop outside.
        leafy_core::proc::hide();
    }
    let (mut backend, mut winit) = {
        use smithay::reexports::winit::{dpi::LogicalSize, platform::wayland::WindowAttributesExtWayland, window::Window};
        let (title, name) = if sandbox { (leafy_core::i18n::t("Sandbox"), "leafy-sandbox") } else { ("LeafyUI", "leafyui") };
        winit::init_from_attributes::<GlesRenderer>(Window::default_attributes().with_inner_size(LogicalSize::new(1280.0, 800.0)).with_title(title).with_name(name, name))?
    };
    let (mut display, listener, control) = setup()?;
    let dh = display.handle();
    let mut state = App::new(&dh);
    if sandbox {
        // (The language is known only now.)
        backend.window().set_title(leafy_core::i18n::t("Sandbox"));
    }
    // GPU buffers from clients, on the GPU the host gave us.
    let render_node = smithay::backend::egl::EGLDevice::device_for_display(backend.renderer().egl_context().display())
        .ok()
        .and_then(|d| d.try_get_render_node().ok().flatten())
        .map(|n| n.dev_id());
    state.init_dmabuf(backend.renderer(), render_node);
    // The window is the output: clients learn its scale from it.
    let output = smithay::output::Output::new(
        "nested".into(),
        smithay::output::PhysicalProperties {
            size: (0, 0).into(),
            subpixel: smithay::output::Subpixel::Unknown,
            make: "LeafyUI".into(),
            model: "nested".into(),
        },
    );
    output.create_global::<App>(&dh);
    state.outputs.push(output.clone());
    state.init_seat();
    // The nested loop polls every pass, so it needs no waker.
    if !leafy_core::login::on() {
        state.notifyd = notifyd::Daemon::start(Box::new(|| {}));
        state.tray = tray::Host::start(std::sync::Arc::new(|| {}));
        state.polkit = polkitd::Agent::start(&mut state.shell, std::sync::Arc::new(|| {}));
    }
    let start_time = Instant::now();
    let mut frame_clock = FrameClock::new();
    let mut media_watch = session::MediaWatcher::new();
    let mut pointer = (0.0f64, 0.0f64);
    // Debugging aid (nested only): `LEAFY_DRAGSIM="x,y,dx,dy,ms,delay_ms"`
    // presses at (x, y) after `delay_ms`, moves by (dx, dy) over `ms` one
    // step per pass and lets go, through the same calls as the pointer, so
    // a window drag can be watched and captured without touching the mouse.
    // Several gestures, one after another: separated by `;` (each delay
    // counts from the start). A seventh number picks the button (273 =
    // right, 0 = a finger, 1 = the wheel, `dy` notches at once).
    let mut dragsim: std::collections::VecDeque<[f64; 7]> = std::env::var("LEAFY_DRAGSIM")
        .unwrap_or_default()
        .split(';')
        .filter_map(|g| {
            let n: Vec<f64> = g.split(',').filter_map(|p| p.trim().parse().ok()).collect();
            (n.len() >= 6).then(|| [n[0], n[1], n[2], n[3], n[4], n[5], n.get(6).copied().unwrap_or(272.0)])
        })
        .collect();
    let mut dragsim_down = false;
    let mut last_size: Option<(i32, i32, i32, i32)> = None;
    let mut running = true;
    // Frame pacing: render immediately while animating; when idle, render at
    // most every 250 ms (clock minute/second text, battery %, slow wallpaper
    // drift still update). Input/control dispatch still happens every loop.
    let mut last_render: Option<Instant> = None;
    let mut input_dirty = true;
    // The frame is drawn into this texture first, the way the hardware
    // backend's buffers are laid out (row 0 on top), so every shader that
    // reads gl_FragCoord behaves the same. A window's GL framebuffer has row
    // 0 at the bottom: the last step draws the texture flipped into it.
    let mut nested_target: Option<GlesTexture> = None;
    // Xwayland and the X11 window manager (when `[wm] xwayland` is on).
    let mut xloop: smithay::reexports::calloop::EventLoop<'static, App> = smithay::reexports::calloop::EventLoop::try_new()?;
    state.xw.handle = Some(xloop.handle());

    while running {
        let mut pending: Vec<leafy_shell::Action> = Vec::new();
        let mut had_input = false;
        let loop_start = Instant::now();
        let status = winit.dispatch_new_events(|event| match event {
            WinitEvent::Resized { .. } => {}
            WinitEvent::CloseRequested => pending.push(leafy_shell::Action::Quit),
            WinitEvent::Input(event) => match event {
                InputEvent::Keyboard { event } => {
                    had_input = true;
                    if let Some(action) = state.keyboard_input(
                        event.key_code(),
                        event.state(),
                        start_time.elapsed().as_millis() as u32,
                    ) {
                        pending.push(action);
                    }
                }
                InputEvent::PointerMotionAbsolute { event } => {
                    had_input = true;
                    // Winit reports physical pixels; the shell layout is in
                    // logical pixels (physical / output scale). Hit-testing
                    // with physical coords at scale != 1.0 offset every click
                    // — the same class of bug that clipped the TTY image.
                    let position = event.position();
                    let out_scale = state.shell.config.output.scale.max(0.5) as f64;
                    let logical = (position.x / out_scale, position.y / out_scale);
                    pointer = logical;
                    state.touching = false;
                    state.pointer_motion(
                        logical.0,
                        logical.1,
                        start_time.elapsed().as_millis() as u32,
                    );
                }
                // Touch on the nested window (a touchscreen under the host
                // compositor): same routing as on the TTY.
                InputEvent::TouchDown { event } => {
                    use smithay::backend::input::TouchEvent;
                    had_input = true;
                    let out_scale = state.shell.config.output.scale.max(0.5) as f64;
                    let p = event.position();
                    let time = start_time.elapsed().as_millis() as u32;
                    if let Some(action) = state.touch_down(event.slot(), p.x / out_scale, p.y / out_scale, time) {
                        pending.push(action);
                    }
                }
                InputEvent::TouchMotion { event } => {
                    use smithay::backend::input::TouchEvent;
                    had_input = true;
                    let out_scale = state.shell.config.output.scale.max(0.5) as f64;
                    let p = event.position();
                    state.touch_motion(event.slot(), p.x / out_scale, p.y / out_scale, start_time.elapsed().as_millis() as u32);
                }
                InputEvent::TouchUp { event } => {
                    use smithay::backend::input::TouchEvent;
                    had_input = true;
                    state.touch_up(event.slot(), start_time.elapsed().as_millis() as u32);
                }
                InputEvent::TouchFrame { .. } => state.touch_frame(),
                InputEvent::TouchCancel { .. } => {
                    had_input = true;
                    state.touch_cancel();
                }
                InputEvent::PointerButton { event } => {
                    had_input = true;
                    if let Some(action) = state.pointer_button(
                        pointer.0,
                        pointer.1,
                        event.button_code(),
                        event.state() == ButtonState::Pressed,
                        start_time.elapsed().as_millis() as u32,
                    ) {
                        pending.push(action);
                    }
                }
                InputEvent::PointerAxis { event } => {
                    had_input = true;
                    if state.shell.captures_pointer(pointer.0 as f32, pointer.1 as f32) {
                        let notches = axis_notches(&event);
                        if notches != 0.0 {
                            state.shell.scroll(pointer.0 as f32, pointer.1 as f32, notches);
                        }
                    } else {
                        forward_axis(&mut state, &event, start_time.elapsed().as_millis() as u32);
                    }
                }
                _ => {}
            },
            _ => (),
        });

        match status {
            PumpStatus::Continue => (),
            PumpStatus::Exit(_) => break,
        }
        if let Some(&[x, y, dx, dy, ms, delay, button]) = dragsim.front() {
            let t_ms = start_time.elapsed().as_secs_f64() * 1000.0 - delay;
            if t_ms >= 0.0 {
                let time = start_time.elapsed().as_millis() as u32;
                had_input = true;
                if !dragsim_down {
                    dragsim_down = true;
                    let action = if button == 1.0 {
                        state.pointer_motion(x, y, time);
                        if !state.shell.scroll(x as f32, y as f32, dy as f32) && !state.wheel_turned(0.0, dy * 15.0) {
                            use smithay::backend::input::{Axis, AxisSource};
                            let frame = smithay::input::pointer::AxisFrame::new(time).source(AxisSource::Wheel).value(Axis::Vertical, dy * 15.0).v120(Axis::Vertical, (dy * 120.0) as i32);
                            if let Some(p) = state.seat.get_pointer() {
                                p.axis(&mut state, frame);
                                p.frame(&mut state);
                            }
                        }
                        None
                    } else if button == 0.0 {
                        state.touch_down(Some(0).into(), x, y, time)
                    } else {
                        state.pointer_motion(x, y, time);
                        state.pointer_button(x, y, button as u32, true, time)
                    };
                    if let Some(action) = action {
                        pending.push(action);
                    }
                }
                let k = (t_ms / ms.max(1.0)).min(1.0);
                // Ease in-out, like a hand.
                let e = k * k * (3.0 - 2.0 * k);
                pointer = (x + dx * e, y + dy * e);
                let finger = button == 0.0;
                if button == 1.0 {
                    pointer = (x, y);
                } else if finger {
                    state.touch_motion(Some(0).into(), pointer.0, pointer.1, time);
                } else {
                    state.pointer_motion(pointer.0, pointer.1, time);
                }
                if k >= 1.0 {
                    if button == 1.0 {
                        // Turned already.
                    } else if finger {
                        state.touch_up(Some(0).into(), time);
                    } else if let Some(action) = state.pointer_button(pointer.0, pointer.1, button as u32, false, time) {
                        pending.push(action);
                    }
                    dragsim.pop_front();
                    dragsim_down = false;
                }
            }
        }

        state.wheel_step(start_time.elapsed().as_millis() as u32, false);
        state.host_scale = backend.window().scale_factor();
        state.gate_step();
        if let Some(p) = state.run_macros(pointer) {
            pointer = p;
            had_input = true;
        }

        // Clients are served on every pass, not only when a frame is drawn:
        // a request (a map, a title, a close) must not wait for the idle
        // redraw timer.
        if let Some(stream) = listener.accept()? {
            match display
                .handle()
                .insert_client(stream, Arc::new(ClientState::default()))
            {
                Ok(_client) => {}
                // Client rejection is non-fatal: another client can connect next
                // pass.
                Err(err) => eprintln!("client refused: {err}"),
            }
        }
        display.dispatch_clients(&mut state)?;
        let _ = xloop.dispatch(Some(Duration::ZERO), &mut state);
        state.sync_xwayland();
        state.finish_dmabuf_imports(backend.renderer());
        state.update_surface_outputs();
        state.sync_keyboard_focus();
        state.sync_toplevels();
        display.flush_clients()?;
        // A screenshot waiting for its frame (or its delay), a client's
        // screencopy: draw. Saved shots pop up in the corner.
        if state.screencopy.shot.as_ref().is_some_and(|s| Instant::now() >= s.at) || !state.screencopy.pending.is_empty() {
            state.client_dirty = true;
        }
        state.finish_screenshots();
        state.poll_clipboard();
        let client_frame = std::mem::take(&mut state.client_dirty);

        let now = Instant::now();
        let dt = frame_clock.tick(now);
        let shell_before = state.shell.is_animating();
        if let Some(daemon) = &state.notifyd {
            input_dirty |= daemon.poll(&mut state.shell);
        }
        if let Some(agent) = &state.polkit {
            input_dirty |= agent.poll(&mut state.shell);
        }
        if let Some(tray) = &state.tray {
            input_dirty |= tray.poll(&mut state.shell);
        }
        state.process_text_input();
        state.sync_keyboard_config();
        let still_moving = state.shell.tick(now, dt);
        if let Some(tray) = &state.tray {
            if !state.shell.tray.requests.is_empty() {
                input_dirty |= tray.poll(&mut state.shell);
            }
        }
        if !state.shell.pending_actions.is_empty() {
            pending.extend(std::mem::take(&mut state.shell.pending_actions));
        }
        if had_input {
            input_dirty = true;
        }
        let _ = loop_start;
        media_watch.poll(&mut state.shell);

        if let Some(control) = &control {
            let actions = control.poll(&mut state.shell);
            if !actions.is_empty() {
                pending.extend(actions);
            }
        }

        let size = backend.window_size();
        // Size, rotation and scale: any of them changes the logical screen.
        let out_cfg = &state.shell.config.output;
        let size_key = (size.w, size.h, out_cfg.rotation.quarter_turns() as i32, out_cfg.scale.to_bits() as i32);
        let resized = last_size != Some(size_key);
        if state.shell.take_relayout() || resized {
            last_size = Some(size_key);
            input_dirty = true;
            let scale = state.shell.config.output.scale.max(0.5);
            let (rw, rh) = state.shell.config.output.rotation.rotate_size(size.w, size.h);
            let logical = LeafyRect::new(
                0.0,
                0.0,
                (rw as f32 / scale).max(1.0),
                (rh as f32 / scale).max(1.0),
            );
            state.overlays.remove("nested");
            state.shell.layout("nested", logical);
            let mode = smithay::output::Mode { size, refresh: 60_000 };
            // The window is the panel: turned like it, so clients (grim,
            // xdg-output) see the same screen as on the real device.
            output.change_current_state(
                Some(mode),
                Some(smithay_transform(state.shell.config.output.rotation)),
                Some(smithay::output::Scale::Fractional(scale as f64)),
                Some((0, 0).into()),
            );
            output.set_preferred(mode);
        }
        let scale = state.shell.config.output.scale.max(0.5);
        let logical_size: Size<i32, Logical> = Size::from((
            ((size.w as f32 / scale).round().max(1.0)) as i32,
            ((size.h as f32 / scale).round().max(1.0)) as i32,
        ));
        let logical_rect = LeafyRect::new(0.0, 0.0, logical_size.w as f32, logical_size.h as f32);

        // Frame space is the rotated one (90°/270° swap width and height);
        // only the window's own buffer keeps the unrotated size.
        let (fw, fh) = state.shell.config.output.rotation.rotate_size(size.w, size.h);
        let damage = Rectangle::from_size(Size::from((fw, fh)));
        let window_damage = Rectangle::from_size(size);
        let _ = logical_rect;
        let animating = shell_before || still_moving || state.shell.is_animating() || state.warps_moving();
        // Idle cadence from Claude wallpaper pacing: an animated wallpaper
        // keeps the slow drift at its interval; a Solid wallpaper (or one
        // covered by a fullscreen window) sleeps — the 1 s tick below is then
        // only the clock/battery refresh, and only while not animating.
        let wallpaper_due = state.shell
            .wallpaper_interval()
            .is_some_and(|d| last_render.is_none_or(|t| now.duration_since(t) >= d));
        let due = last_render.is_none()
            || now.duration_since(last_render.unwrap()) >= Duration::from_secs(1)
            || wallpaper_due;
        let resize_dirty = resized;
        // Mouse motion can arrive far above refresh rate. Redrawing the whole
        // scene for every event made the nested window stutter; cap
        // input-only frames at 60 fps.
        let input_frame = input_dirty
            && last_render.is_none_or(|t| now.duration_since(t) >= Duration::from_millis(16));
        let ambient_due = last_render.is_none_or(|t| now.duration_since(t) >= leafy_shell::shell::AMBIENT_INTERVAL) && state.shell.ambient_due();
        let glass_due = state.glass_waits && window_glass::due(last_render, state.shell.config.decor.glass_fps, now);
        if !(animating || input_frame || glass_due || !pending.is_empty() || resize_dirty || due || ambient_due || client_frame) {
            // No idle frames (Claude Wm::tick contract): skip GL submit.
            // Input/control above already ran this loop.
            running &= execute_pending(pending, &mut state);
            std::thread::sleep(Duration::from_millis(8));
            continue;
        }
        input_dirty = false;
        last_render = Some(now);
        // Deformed windows first: the shell leaves their frames out.
        state.plan_warps(now);
        {
            let (renderer, mut framebuffer) = backend.bind()?;
            // Window frames: base transform plus an optional motion-blur trail
            // derived from spring velocity (no framebuffer copies).
            let window_frames = state.window_frames();
            let entries: Vec<_> = state.frame_ids.iter().enumerate().filter_map(|(i, id)| id.map(|id| (i, id))).collect();
            // The glass and the wallpaper blur are the app's own: lent out
            // for the pictures (last frame's blur, already up to date).
            let (wg, wall, under) = (state.window_glass.take(), std::mem::take(&mut state.wall), std::mem::take(&mut state.under));
            // Output scale: window positions are logical, the frame is in
            // the nested window's pixels (as on the TTY, `udev.rs`).
            let ws = scale as f64;
            let warp_draws = state.prepare_warps(renderer, ws, (0, 0), &entries, wg.as_ref().map(|g| (g, &wall, &under, (fw, fh))));
            state.window_glass = wg;
            state.wall = wall;
            state.under = under;
            let mut elements: Vec<WaylandSurfaceRenderElement<GlesRenderer>> = Vec::new();
            let mut ranges = Vec::with_capacity(window_frames.len());
            for (i, (wl, location, alpha)) in window_frames.iter().enumerate() {
                let start = elements.len();
                if !warp_draws.iter().any(|d| d.entry == i) {
                    elements.extend(render_elements_from_surface_tree(
                        renderer,
                        wl,
                        ((location.0 as f64 * ws).round() as i32, (location.1 as f64 * ws).round() as i32),
                        ws,
                        alpha.clamp(0.0, 1.0),
                        Kind::Unspecified,
                    ));
                }
                ranges.push(start..elements.len());
            }
            let mut use_glass = state.shell.config.decor.window_blur
                && (state.warps_moving() || state.shell.wants_desk_glass() || state.frame_backdrops.iter().any(|b| b.is_some()))
                && !state.window_glass_failed;
            if use_glass && state.window_glass.is_none() {
                match window_glass::WindowGlass::new(renderer) {
                    Ok(g) => state.window_glass = Some(g),
                    Err(err) => {
                        eprintln!("leafyui: window glass unavailable ({err})");
                        state.window_glass_failed = true;
                        use_glass = false;
                    }
                }
            }
            let bar_panes: Vec<window_glass::BarPane> =
                state.shell.system_bar_panes().into_iter().map(|(r, g, a)| window_glass::BarPane::new(r, g, a, (0.0, 0.0), ws as f32)).collect();
            let panes: Vec<Option<window_glass::Pane>> = state
                .frame_backdrops
                .iter()
                .map(|b| b.as_ref().map(|(b, a, off)| window_glass::Pane::from_backdrop(b, *a, *off, ws as f32)))
                .collect();
            let clips: Vec<Option<window_glass::Clip>> =
                state.frame_clips.iter().map(|c| c.map(|c| c.to_output((0.0, 0.0), ws as f32))).collect();
            // Frame shadows under each window (the frames layer leaves them
            // out once this program runs).
            if state.shadow_program.is_none() && !state.shadow_failed && state.shell.config.decor.frame_shadow {
                match window_glass::ShadowProgram::new(renderer) {
                    Ok(p) => state.shadow_program = Some(p),
                    Err(err) => {
                        eprintln!("leafyui: window shadows on the GPU unavailable ({err})");
                        state.shadow_failed = true;
                    }
                }
            }
            state.shell.decor.compositor_shadows = state.shadow_program.is_some();
            let shadows: Vec<Option<window_glass::Shadow>> =
                state.frame_shadows.iter().map(|c| c.map(|c| c.to_output((0.0, 0.0), ws as f32))).collect();
            state.shell.theme.window_backdrops = use_glass;
            // Real shell: software-painted Scene (text, icons, rounded glass,
            // dock, overlays) as one overlay buffer. This replaces the old
            // placeholder solid rects that rendered as empty square boxes.
            let rotation = state.shell.config.output.rotation;
            let (rw, rh) = rotation.rotate_size(logical_size.w, logical_size.h);
            let rotated_rect = LeafyRect::new(0.0, 0.0, rw as f32, rh as f32);
            let overlay = state
                .overlays
                .entry("nested".to_string())
                .or_insert_with(|| ShellOverlay::new(rw.max(1) as u32, rh.max(1) as u32));
            let tag = state
                .wallpaper_cpu
                .as_ref()
                .map(|(k, _)| {
                    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
                    for b in k.bytes() {
                        h = (h ^ b as u64).wrapping_mul(0x100_0000_01b3);
                    }
                    h
                })
                .unwrap_or(0);
            // As on the real screen. It used to follow a config switch, so any
            // option changed in Settings put the shell back on the slow CPU path.
            let gpu_backdrop = gpu_shell_allowed() && !state.gpu_shell_failed;
            state.shell.theme.gpu_backdrop = gpu_backdrop;
            // GPU shell: replay the scene with shaders inside the frame. Needs
            // the GPU backdrop chain (glass samples it); any failure falls back
            // to the CPU overlay below.
            let mut gpu_ui = gpu_backdrop && gpu_shell_allowed() && !state.gpu_shell_failed;
            if gpu_ui && state.gpu_shell.is_none() {
                match renderer.with_context(|gl| gpu_shell::GpuShell::new(gl)) {
                    Ok(Ok(g)) => state.gpu_shell = Some(g),
                    other => {
                        eprintln!("leafyui: gpu shell unavailable ({:?}), using CPU overlay", other.err().map(|e| e.to_string()).unwrap_or_default());
                        state.gpu_shell_failed = true;
                    }
                }
            }
            gpu_ui = gpu_ui && state.gpu_shell.is_some();
            let (ui_overlay, shapes) = if gpu_ui {
                overlay.prepare_gpu(&mut state.shell, "nested", rotated_rect);
                (None, Vec::new())
            } else {
                let use_cpu = if gpu_backdrop { None } else {
                    state.wallpaper_cpu.as_ref().map(|(_, img)| (img, tag))
                };
                let el = overlay.element(renderer, &mut state.shell, "nested", rotated_rect, size.w as f32 / logical_size.w.max(1) as f32, use_cpu);
                (el, overlay.shapes().to_vec())
            };
            // Recents: the windows' live pictures on the cards just laid out.
            let thumb_draws = state.thumb_draws(renderer, ws, (0, 0));
            if !thumb_draws.is_empty() && state.thumb_programs.is_none() && !state.thumb_programs_failed {
                match thumbs::ThumbPrograms::new(renderer) {
                    Ok(p) => state.thumb_programs = Some(p),
                    Err(err) => {
                        eprintln!("leafyui: recents thumbnails unavailable ({err})");
                        state.thumb_programs_failed = true;
                    }
                }
            }
            // Read back for a screenshot / screencopy, without the cursor.
            let shot_scale = state.shell.config.output.scale.max(0.5);
            let shot_screen = leafy_core::layout::Rect::new(0.0, 0.0, fw as f32 / shot_scale, fh as f32 / shot_scale);
            let read_back = state.screencopy.wants("nested", shot_screen, true);
            let shot_hides_cursor = state.screencopy.hide_cursor("nested", shot_screen, true);
            let cursor: Vec<_> = if state.cursor_hidden || state.touching || shot_hides_cursor {
                Vec::new()
            } else if let Some((x, y)) = state.shell.pointer {
                let k = fw as f64 / shot_screen.w.max(1.0) as f64;
                state.cursor_elements(renderer, (x as f64 * k, y as f64 * k), k, Instant::now())
            } else {
                Vec::new()
            };

            // Wallpaper: compile once, then one fullscreen quad per frame. Falls
            // back to the clear colour when the shader cannot compile.
            let wallpaper = state.shell.config.wallpaper;
            if state.wallpaper.is_none() {
                let names = [
                    UniformName::new("u_tint", UniformType::_3f),
                    UniformName::new("u_time", UniformType::_1f),
                    UniformName::new("u_speed", UniformType::_1f),
                    UniformName::new("u_intensity", UniformType::_1f),
                    UniformName::new("u_scale", UniformType::_1f),
                ];
                state.wallpaper = renderer
                    .compile_custom_pixel_shader(Wallpaper::shader_legacy(), &names)
                    .ok();
                if state.wallpaper.is_none() {
                    eprintln!("leafyui: wallpaper shader unavailable, using clear colour");
                }
            }
            let wall_moves = leafy_shell::walls::moves(&state.shell.config.wall);
            let wallpaper_path =
                leafy_core::wallpaper::resolve_image(&state.shell.config.wallpaper_image);
            let wallpaper_key = wallpaper_path.as_ref().map(|p| {
                format!("{}@{}x{}{}", p.display(), fw, fh, if wall_moves { "+" } else { "" })
            });
            // Only glass painted in software needs a copy it can read.
            let cpu_glass = !gpu_backdrop;
            let live = state.shell.wall_live();
            state.pic.update(renderer, wallpaper_key.clone().zip(wallpaper_path.as_deref()), (wall_size(fw, wall_moves), wall_size(fh, wall_moves)), cpu_glass, live);
            state.shell.wall_pending = state.pic.pending();
            if wallpaper_key.is_some() && state.pic.cpu.as_ref().map(|c| &c.0) != state.wallpaper_cpu.as_ref().map(|c| &c.0) {
                state.wallpaper_cpu = state.pic.cpu.clone();
            }
            if !cpu_glass {
                state.wallpaper_cpu = None;
            }
            if wallpaper_key.is_none() && cpu_glass {
                let seed = state.shell.theme.roles.primary;
                let key = format!(
                    "field-{:02x}{:02x}{:02x}@{}x{}",
                    seed.r, seed.g, seed.b, fw, fh
                );
                if state.wallpaper_cpu.as_ref().map(|(k, _)| k.as_str()) != Some(key.as_str()) {
                    let img = procedural_backdrop(
                        (fw / 3).max(1) as u32,
                        (fh / 3).max(1) as u32,
                        &state.shell.theme,
                    );
                    let mut backdrop = leafy_render::png::box_blur(&img, 2);
                    leafy_render::png::dim(&mut backdrop, 0.42);
                    state.wallpaper_cpu = Some((key, backdrop));
                }
            }
            let image_element = state.pic.texture().map(|(t, size)| crate::wallpaper_element(t, size, wall_moves.then_some(&state.shell.wall_motion), (fw, fh))).map(|p| state.wall_look.wrap(renderer, &state.shell, p, (fw, fh)));
            let fx_element = state.wall_fx.elements(renderer, &state.shell, (fw, fh));
            let desk_element = state.desk_layer.elements(renderer, &mut state.shell, LeafyRect::new(0.0, 0.0, fw as f32 / scale as f32, fh as f32 / scale as f32), scale as f32);
            let desk_panes = window_glass::desk_panes(&state.shell, (0.0, 0.0), scale as f32);
            let wallpaper_element = state.wallpaper.clone().map(|program| {
                let uniform_values = [
                    Uniform::new(
                        "u_tint",
                        smithay::backend::renderer::gles::UniformValue::_3f(
                            wallpaper.tint.r as f32 / 255.0,
                            wallpaper.tint.g as f32 / 255.0,
                            wallpaper.tint.b as f32 / 255.0,
                        ),
                    ),
                    Uniform::new(
                        "u_time",
                        smithay::backend::renderer::gles::UniformValue::_1f(
                            start_time.elapsed().as_secs_f32(),
                        ),
                    ),
                    Uniform::new(
                        "u_speed",
                        smithay::backend::renderer::gles::UniformValue::_1f(wallpaper.speed),
                    ),
                    Uniform::new(
                        "u_intensity",
                        smithay::backend::renderer::gles::UniformValue::_1f(wallpaper.intensity),
                    ),
                    Uniform::new(
                        "u_scale",
                        smithay::backend::renderer::gles::UniformValue::_1f(wallpaper.scale),
                    ),
                ];
                let area = Rectangle::<i32, Logical>::new(
                    Point::from((0, 0)),
                    Size::from((fw, fh)),
                );
                PixelShaderElement::new(
                    program,
                    area,
                    Some(vec![area]),
                    1.0,
                    uniform_values.to_vec(),
                    Kind::Unspecified,
                )
            });

            let paper = wallfx::WallParts { image: image_element.as_ref(), shader: wallpaper_element.as_ref(), fx: &fx_element };
            let paper_turn = {
                let c = state.shell.theme.roles.surface;
                let bg = Color32F::new(c.r as f32 / 255.0, c.g as f32 / 255.0, c.b as f32 / 255.0, 1.0);
                state.paper.update(renderer, &state.shell, state.pic.stamp().map(|s| s.to_string()), state.commit_seq, (fw, fh), bg, &paper)
            };
            let glass_fps = state.shell.config.decor.glass_fps;
            state.glass_waits = false;
            let mut wall_key = None;
            if use_glass {
                let bg = state.shell.theme.roles.surface;
                let bg = Color32F::new(bg.r as f32 / 255.0, bg.g as f32 / 255.0, bg.b as f32 / 255.0, 1.0);
                let key = window_glass::wall_key(paper_turn, state.shell.wallpaper_interval().is_some(), state.pic.stamp().map(|k| k.to_string()), wall_moves.then_some(&state.shell.wall_motion));
                if let Err(err) = state.wall.update(renderer, (fw, fh), key.clone(), glass_fps, bg, |f, s, d| {
                    if state.paper.draw_small(f, d)? { return Ok(()); }
                    window_glass::draw_wallpaper(f, s, d, image_element.as_ref(), wallpaper_element.as_ref())
                }) {
                    eprintln!("leafyui: wallpaper blur: {err}");
                    use_glass = false;
                }
                wall_key = key;
            }
            if state.clip_program.is_none() && !state.clip_failed && state.frame_clips.iter().any(|c| c.is_some()) {
                match window_glass::ClipProgram::new(renderer) {
                    Ok(p) => state.clip_program = Some(p),
                    Err(err) => {
                        eprintln!("leafyui: rounded windows unavailable ({err})");
                        state.clip_failed = true;
                    }
                }
            }
            match state.window_glass.as_ref() {
                Some(g) if use_glass && state.shell.config.decor.see_windows => {
                    let bg = state.shell.theme.roles.surface;
                    let bg = Color32F::new(bg.r as f32 / 255.0, bg.g as f32 / 255.0, bg.b as f32 / 255.0, 1.0);
                    let windows = window_glass::Windows {
                        ids: &state.frame_ids,
                        elements: &elements,
                        ranges: &ranges,
                        panes: &panes,
                        clips: (state.clip_program.as_ref(), &clips),
                        shadows: (state.shadow_program.as_ref(), &shadows),
                        warps: (&state.warps, &warp_draws),
                        scale: ws,
                        size: (fw, fh),
                    };
                    let base = wall_key.map(|k| format!("{k} {}", state.desk_layer.key()));
                    let drawn = state.under.update(renderer, (g, &state.wall), &windows, glass_fps, base, !desk_element.is_empty(), bg, |f, s, d| {
                        window_glass::draw_wallpaper(f, s, d, image_element.as_ref(), wallpaper_element.as_ref())?;
                        window_glass::draw_panes_scaled(f, (g, &state.wall), &desk_panes, (fw, fh), s)?;
                        window_glass::draw_scaled(f, s, d, &desk_element)
                    });
                    match drawn {
                        Ok(waits) => state.glass_waits |= waits,
                        Err(err) => eprintln!("leafyui: blur under windows: {err}"),
                    }
                }
                _ => state.under.clear(),
            }
            let glass_ref = if use_glass { state.window_glass.as_ref().map(|g| (g, &state.wall)) } else { None };
            let glass_all = glass_ref.map(|(g, w)| (g, w, &state.under));
            // GPU glass backdrop: composite the scene offscreen, then blur it.
            let use_blur = if gpu_backdrop {
                let siz = (fw, fh);
                if state.blur.as_ref().map(|b| (b.w, b.h)) != Some(siz) {
                    state.blur = GlassBlur::new(renderer, siz.0, siz.1).ok();
                    state.glass_at = None;
                    if state.blur.is_none() {
                        eprintln!("leafyui: gpu glass backdrop unavailable, using tint");
                    }
                }
                if let Some(bl) = state.blur.as_mut() {
                    let bg = state.shell.theme.roles.surface;
                    {
                        let mut target = renderer.bind(&mut bl.a)?;
                        let mut f = renderer.render(&mut target, Size::from((fw, fh)), Transform::Normal)?;
                        f.clear(
                            Color32F::new(bg.r as f32 / 255.0, bg.g as f32 / 255.0, bg.b as f32 / 255.0, 1.0),
                            &[damage],
                        )?;
                        state.paper.draw(&mut f, damage, &paper)?;
                        window_glass::draw_panes(&mut f, glass_ref, &desk_panes, (fw, fh))?;
                        if !desk_element.is_empty() {
                            draw_render_elements::<GlesRenderer, _, _>(&mut f, 1.0, &desk_element, &[damage])?;
                        }
                        window_glass::draw_windows(&mut f, ws, &elements, &ranges, &panes, glass_all, &state.frame_ids, (&state.warps, &warp_draws), (state.clip_program.as_ref(), &clips), (state.shadow_program.as_ref(), &shadows), (fw, fh), damage)?;
                        window_glass::draw_panes(&mut f, glass_ref, &bar_panes, (fw, fh))?;
                        let _ = f.finish();
                    }
                    let now = Instant::now();
                    if window_glass::due(state.glass_at, glass_fps, now) {
                        blur_step(renderer, &bl.a, &mut bl.tex_b, siz, bl.b, false)?;
                        blur_step(renderer, &bl.tex_b, &mut bl.tex_c, bl.b, bl.c, true)?;
                        blur_step(renderer, &bl.tex_c, &mut bl.tex_d, bl.c, bl.d, true)?;
                        state.glass_at = Some(now);
                    }
                    true
                } else {
                    false
                }
            } else {
                false
            };

            let background = state.shell.theme.roles.surface;
            let transform = smithay_transform(rotation);
            let buffer_size = Size::<i32, smithay::utils::Buffer>::from((size.w, size.h));
            if nested_target.as_ref().is_none_or(|t| smithay::backend::renderer::Texture::size(t) != buffer_size) {
                nested_target = Some(renderer.create_buffer(Fourcc::Abgr8888, buffer_size)?);
            }
            let Some(target_tex) = nested_target.as_mut() else { unreachable!() };
            let mut target = renderer.bind(target_tex)?;
            let mut frame = renderer.render(&mut target, size, transform)?;
            frame.clear(
                Color32F::new(
                    background.r as f32 / 255.0,
                    background.g as f32 / 255.0,
                    background.b as f32 / 255.0,
                    1.0,
                ),
                &[damage],
            )?;
            if use_blur {
                if let Some(bl) = state.blur.as_ref() {
                    let full_src = Rectangle::<f64, smithay::utils::Buffer>::from_size(Size::from((
                        bl.w as f64,
                        bl.h as f64,
                    )));
                    frame.render_texture_from_to(
                        &bl.a,
                        full_src,
                        Rectangle::from_size(Size::from((fw, fh))),
                        &[damage],
                        &[],
                        Transform::Normal,
                        1.0,
                        None,
                        &[],
                    )?;
                    let sx = bl.d.0 as f32 / bl.w as f32;
                    let sy = bl.d.1 as f32 / bl.h as f32;
                    for (rect, radius) in shapes.iter().filter(|_| !gpu_ui) {
                        if rect.w < 2.0 || rect.h < 2.0 {
                            continue;
                        }
                        let src = Rectangle::<f64, smithay::utils::Buffer>::new(
                            Point::from(((rect.x * sx) as f64, (rect.y * sy) as f64)),
                            Size::from(((rect.w * sx) as f64, (rect.h * sy) as f64)),
                        );
                        let dst = Rectangle::<i32, smithay::utils::Physical>::new(
                            Point::from((rect.x.round() as i32, rect.y.round() as i32)),
                            Size::from((rect.w.round() as i32, rect.h.round() as i32)),
                        );
                        let uniforms = [
                            Uniform::new("u_size", UniformValue::_2f(rect.w, rect.h)),
                            Uniform::new("u_radius", UniformValue::_1f(*radius)),
                            Uniform::new("u_n", UniformValue::_1f(state.shell.config.glass.squircle)),
                        ];
                        frame.render_texture_from_to(
                            &bl.tex_d,
                            src,
                            dst,
                            // Damage is relative to `dst` (Smithay clamps it
                            // into the destination): `&[dst]` drew nothing
                            // for any shape away from the top-left corner.
                            &[Rectangle::from_size(dst.size)],
                            &[],
                            Transform::Normal,
                            1.0,
                            Some(&bl.program),
                            &uniforms,
                        )?;
                    }
                }
            } else {
                state.paper.draw(&mut frame, damage, &paper)?;
                window_glass::draw_panes(&mut frame, glass_ref, &desk_panes, (fw, fh))?;
                if !desk_element.is_empty() {
                    draw_render_elements::<GlesRenderer, _, _>(&mut frame, 1.0, &desk_element, &[damage])?;
                }
                window_glass::draw_windows(&mut frame, ws, &elements, &ranges, &panes, glass_all, &state.frame_ids, (&state.warps, &warp_draws), (state.clip_program.as_ref(), &clips), (state.shadow_program.as_ref(), &shadows), (fw, fh), damage)?;
                window_glass::draw_panes(&mut frame, glass_ref, &bar_panes, (fw, fh))?;
            }
            if let Some(ui) = &ui_overlay {
                draw_render_elements(&mut frame, 1.0, std::slice::from_ref(ui), &[damage])?;
            }
            if gpu_ui {
                if let (Some(scene), Some(gpu)) = (
                    state.overlays.get_mut("nested").and_then(|o| o.gpu_scene.take()),
                    state.gpu_shell.as_mut(),
                ) {
                    let tex = if use_blur { state.blur.as_ref().map(|b| b.tex_d.tex_id()) } else { None };
                    draw_gpu_shell(&mut frame, gpu, &scene, state.shell.text.atlas_mut(), (size.w, size.h), tex)?;
                }
            }
            if let Some(p) = state.thumb_programs.as_ref() {
                let tg = if use_glass { state.window_glass.as_ref().map(|g| (g, &state.wall)) } else { None };
                thumbs::draw(&mut frame, p, &thumb_draws, tg, ws, (fw, fh), damage)?;
            }
            if !cursor.is_empty() {
                draw_render_elements(&mut frame, 1.0, &cursor, &[damage])?;
            }
            let at = (pointer.0 as f32 * ws as f32, pointer.1 as f32 * ws as f32);
            state.lens.draw(&mut frame, &state.shell.config.access, (size.w, size.h), at);
            let projection = *frame.projection();
            let _ = frame.finish();
            if read_back {
                use smithay::backend::renderer::ExportMem;
                let region = Rectangle::from_size(Size::from((size.w, size.h)));
                match renderer
                    .copy_framebuffer(&target, region, Fourcc::Abgr8888)
                    .and_then(|m| renderer.map_texture(&m).map(|p| p.to_vec()))
                {
                    Ok(pixels) => {
                        let rb = screenshot::Readback { pixels: &pixels, buffer: (size.w, size.h), projection, frame: (fw, fh) };
                        state.deliver_screencopy("nested", shot_screen, shot_scale, true, &rb);
                    }
                    Err(err) => eprintln!("leafyui: screenshot read-back failed: {err}"),
                }
            }
            drop(target);
            if let Some(tex) = nested_target.as_ref() {
                let mut frame = renderer.render(&mut framebuffer, size, Transform::Flipped180)?;
                frame.render_texture_from_to(
                    tex,
                    Rectangle::from_size(Size::from((size.w as f64, size.h as f64))),
                    Rectangle::from_size(size),
                    &[window_damage],
                    &[],
                    Transform::Normal,
                    1.0,
                    None,
                    &[],
                )?;
                let _ = frame.finish();
            }

            state.send_frame_callbacks(start_time.elapsed().as_millis() as u32, true);
            display.flush_clients()?;
        }
        backend.submit(Some(&[window_damage]))?;

        running &= execute_pending(pending, &mut state);
        // Nested backend has no vsync callback; pace at ~125 Hz to keep idle
        // CPU low while still animating springs smoothly.
        std::thread::sleep(Duration::from_millis(8));
    }

    Ok(())
}

pub fn send_frames_surface_tree(surface: &wl_surface::WlSurface, time: u32) {
    with_surface_tree_downward(
        surface,
        (),
        |_, _, &()| TraversalAction::DoChildren(()),
        |_surf, states, &()| {
            for callback in states
                .cached_state
                .get::<SurfaceAttributes>()
                .current()
                .frame_callbacks
                .drain(..)
            {
                callback.done(time);
            }
        },
        |_, _, &()| true,
    );
}

#[derive(Default)]
struct ClientState {
    compositor_state: CompositorClientState,
}

impl ClientData for ClientState {
    fn initialized(&self, _client_id: ClientId) {}
    fn disconnected(&self, _client_id: ClientId, _reason: DisconnectReason) {}
}

delegate_xdg_shell!(App);
smithay::reexports::wayland_server::delegate_global_dispatch!(App: [
    smithay::reexports::wayland_protocols::wp::text_input::zv3::server::zwp_text_input_manager_v3::ZwpTextInputManagerV3: ()
] => textinput::TextInputGlobal);
smithay::reexports::wayland_server::delegate_dispatch!(App: [
    smithay::reexports::wayland_protocols::wp::text_input::zv3::server::zwp_text_input_manager_v3::ZwpTextInputManagerV3: ()
] => textinput::TextInputGlobal);
smithay::reexports::wayland_server::delegate_dispatch!(App: [
    smithay::reexports::wayland_protocols::wp::text_input::zv3::server::zwp_text_input_v3::ZwpTextInputV3: ()
] => textinput::TextInputGlobal);

impl textinput::TextInputHandler for App {
    fn text_inputs(&mut self) -> &mut textinput::TextInputs {
        &mut self.text_inputs
    }
}

/// The kind of device behind the last input event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InputKind {
    Mouse,
    Keyboard,
    Touch,
    Pen,
    /// Glitter's pad daemon drives a virtual mouse ("Glitter Pad").
    Pad,
}

impl InputKind {
    /// Input that brings the on-screen keyboard up on a text field.
    pub(crate) fn wants_osk(self) -> bool {
        matches!(self, InputKind::Touch | InputKind::Pen | InputKind::Pad)
    }

    /// A pointer device by its name: the pad daemon's virtual mouse, or a
    /// real mouse/touchpad.
    pub(crate) fn of_pointer(name: &str) -> Self {
        let n = name.to_ascii_lowercase();
        if n.contains("glitter pad") || n.contains("gamepad") || n.contains("joystick") {
            InputKind::Pad
        } else {
            InputKind::Mouse
        }
    }
}
smithay::delegate_xdg_decoration!(App);
smithay::delegate_kde_decoration!(App);
delegate_output!(App);
delegate_compositor!(App);
delegate_shm!(App);
delegate_seat!(App);
delegate_data_device!(App);
smithay::delegate_primary_selection!(App);
smithay::delegate_data_control!(App);

/// Replay a recorded shell scene inside `frame` with the GPU renderer.
/// `size` is the framebuffer (mode) size; the scene is placed with the
/// frame's own projection, so the output's rotation applies to it like to
/// everything Smithay draws. The backdrop texture is in logical orientation.
pub(crate) fn draw_gpu_shell(
    frame: &mut smithay::backend::renderer::gles::GlesFrame<'_, '_>,
    gpu: &mut gpu_shell::GpuShell,
    scene: &leafy_render::Scene,
    atlas: &mut leafy_render::atlas::Atlas,
    size: (i32, i32),
    backdrop: Option<u32>,
) -> Result<(), Box<dyn std::error::Error>> {
    use smithay::backend::renderer::Frame as _;
    let phys = frame.transformation().transform_size(Size::<i32, smithay::utils::Physical>::from(size));
    gpu.proj = Some((*frame.projection(), (phys.w as f32, phys.h as f32)));
    frame.with_context(|gl| gpu.draw(gl, scene, atlas, size, backdrop))?;
    Ok(())
}

/// `LEAFY_SHELL_RENDERER=cpu` forces the old software-rasterised overlay.
/// Last drawn position of a window plus the displacement of the previous frame.
#[derive(Clone, Copy)]
pub(crate) struct MotionTrack {
    pub(crate) pos: (f32, f32),
    pub(crate) delta: (f32, f32),
    pub(crate) at: Instant,
}

impl MotionTrack {
    pub(crate) fn new(pos: (f32, f32), delta: (f32, f32), at: Instant) -> Self {
        Self { pos, delta, at }
    }
}

pub(crate) fn gpu_shell_allowed() -> bool {
    !matches!(std::env::var("LEAFY_SHELL_RENDERER").as_deref(), Ok("cpu"))
}
