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

mod control;
mod gpu_selftest;
mod gpu_shell;
mod session;
mod udev;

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
        keyboard::FilterResult,
        pointer::{ButtonEvent, MotionEvent},
        Seat, SeatHandler, SeatState,
    },
    reexports::{
        wayland_protocols::xdg::shell::server::xdg_toplevel,
        wayland_server::{
            self,
            backend::{ClientData, ClientId, DisconnectReason},
            protocol::{
                wl_buffer,
                wl_surface::{self, WlSurface},
            },
            Client, Display, DisplayHandle, ListeningSocket, Resource,
        },
        winit::platform::pump_events::PumpStatus,
    },
    utils::{Logical, Point, Rectangle, Serial, Size, Transform},
    wayland::{
        buffer::BufferHandler,
        compositor::{
            with_surface_tree_downward, CompositorClientState, CompositorHandler, CompositorState,
            SurfaceAttributes, TraversalAction,
        },
        selection::{
            data_device::{
                ClientDndGrabHandler, DataDeviceHandler, DataDeviceState, ServerDndGrabHandler,
            },
            SelectionHandler,
        },
        shell::xdg::{
            PopupSurface, PositionerState, ToplevelSurface, XdgShellHandler, XdgShellState,
        },
        shm::{ShmHandler, ShmState},
    },
};

impl BufferHandler for App {
    fn buffer_destroyed(&mut self, _buffer: &wl_buffer::WlBuffer) {}
}

impl XdgShellHandler for App {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg_shell_state
    }

    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        surface.with_pending_state(|state| {
            state.states.set(xdg_toplevel::State::Activated);
        });
        surface.send_configure();
        let id = self.shell.wm.open("app", "Untitled");
        self.windows.push((surface.wl_surface().clone(), id));
        // The shell has no output size at protocol time (the backend knows it
        // later); do not hardcode a 1600x860 work area here. The layout pass
        // that created the bars already arranged windows for the real screen
        // size, and subsequent layout() calls re-arrange. If this is the
        // very first window and no layout happened yet, arrange over the
        // default screen rect the shell was constructed with (1920x1080) so
        // the window gets a sane rect instead of 0x0.
        let work = self.shell.screen;
        self.shell.wm.arrange(work, leafy_core::state::Arrange::default());
    }

    fn new_popup(&mut self, _surface: PopupSurface, _positioner: PositionerState) {}

    fn grab(
        &mut self,
        _surface: PopupSurface,
        _seat: wayland_server::protocol::wl_seat::WlSeat,
        _serial: Serial,
    ) {
    }

    fn reposition_request(
        &mut self,
        _surface: PopupSurface,
        _positioner: PositionerState,
        _token: u32,
    ) {
    }
}

impl SelectionHandler for App {
    type SelectionUserData = ();
}

impl DataDeviceHandler for App {
    fn data_device_state(&self) -> &DataDeviceState {
        &self.data_device_state
    }
}

impl ClientDndGrabHandler for App {}
impl ServerDndGrabHandler for App {
    fn send(&mut self, _mime_type: String, _fd: OwnedFd, _seat: Seat<Self>) {}
}

impl CompositorHandler for App {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor_state
    }

    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        &client.get_data::<ClientState>().unwrap().compositor_state
    }

    fn commit(&mut self, surface: &WlSurface) {
        on_commit_buffer_handler::<Self>(surface);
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

    fn focus_changed(&mut self, _seat: &Seat<Self>, _focused: Option<&WlSurface>) {}
    fn cursor_image(
        &mut self,
        _seat: &Seat<Self>,
        image: smithay::input::pointer::CursorImageStatus,
    ) {
        // Both backends draw LeafyUI's own themed cursor; a client asking for
        // Hidden (e.g. a fullscreen app) hides it, anything else shows ours.
        self.cursor_hidden = matches!(image, smithay::input::pointer::CursorImageStatus::Hidden);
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
        let (siz, b, c) = ((self.w, self.h), self.b, self.c);
        blur_step(renderer, &self.a, &mut self.tex_b, siz, b)?;
        blur_step(renderer, &self.tex_b, &mut self.tex_c, b, c)?;
        blur_step(renderer, &self.tex_c, &mut self.tex_d, c, self.d)?;
        Ok(())
    }

    pub(crate) fn new(renderer: &mut GlesRenderer, w: i32, h: i32) -> Result<Self, Box<dyn std::error::Error>> {
        let b = ((w / 2).max(1), (h / 2).max(1));
        let c = ((w / 4).max(1), (h / 4).max(1));
        let d = ((w / 8).max(1), (h / 8).max(1));
        let mk = |r: &mut GlesRenderer, s: (i32, i32)| {
            r.create_buffer(Fourcc::Abgr8888, Size::from(s))
        };
        let program = renderer.compile_custom_texture_shader(
            include_str!("../../../assets/shaders/glass_mask.frag"),
            &[
                UniformName::new("u_size", UniformType::_2f),
                UniformName::new("u_radius", UniformType::_1f),
            ],
        )?;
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

fn blur_step(
    renderer: &mut GlesRenderer,
    src: &GlesTexture,
    dst: &mut GlesTexture,
    src_size: (i32, i32),
    dst_size: (i32, i32),
) -> Result<(), Box<dyn std::error::Error>> {
    let mut target = renderer.bind(dst)?;
    let mut frame = renderer.render(&mut target, Size::from(dst_size), Transform::Normal)?;
    let damage = Rectangle::from_size(Size::from(dst_size));
    let src_rect = Rectangle::<f64, smithay::utils::Buffer>::from_size(Size::from((
        src_size.0 as f64,
        src_size.1 as f64,
    )));
    frame.render_texture_from_to(
        src,
        src_rect,
        damage,
        &[damage],
        &[],
        Transform::Normal,
        1.0,
        None,
        &[],
    )?;
    let _ = frame.finish();
    Ok(())
}

struct App {
    compositor_state: CompositorState,
    xdg_shell_state: XdgShellState,
    shm_state: ShmState,
    seat_state: SeatState<Self>,
    data_device_state: DataDeviceState,
    seat: Seat<Self>,
    shell: Shell,
    /// Wayland surface → window, so arranged geometry reaches clients.
    windows: Vec<(wl_surface::WlSurface, leafy_core::state::WindowId)>,
    /// Compiled once, reused every frame; `None` when compilation failed.
    wallpaper: Option<GlesPixelProgram>,
    /// Uploaded wallpaper image, keyed by path + output size. A photo is
    /// static, so it costs one upload per resize and zero GPU work after.
    pub(crate) wallpaper_image: Option<(String, MemoryRenderBuffer)>,
    /// CPU copy of the wallpaper at 1/3 size, pre-blurred, for glass.
    pub(crate) wallpaper_cpu: Option<(String, leafy_render::png::Image)>,
    /// Offscreen scene + blur chain for `glass.gpu_backdrop`.
    blur: Option<GlassBlur>,
    /// GPU renderer for the shell scene (nested backend). `None` until first
    /// use or when shader creation failed (then the CPU overlay is used).
    gpu_shell: Option<gpu_shell::GpuShell>,
    gpu_shell_failed: bool,
    /// Per-window last drawn position/delta/time for motion blur ghosts.
    motion_prev: std::collections::HashMap<leafy_core::state::WindowId, MotionTrack>,
    /// Software-painted shell overlay, one per output name. Owned by `App` so
    /// both backends can reuse it across frames (and so the TTY backend does
    /// not need a static).
    pub(crate) overlays: std::collections::HashMap<String, ShellOverlay>,
    /// Themed cursor image, drawn by the backends themselves (the host
    /// compositor's cursor is not used in nested mode; see `cursor_image`).
    pub(crate) cursor_hidden: bool,
    /// Cached cursor image; rebuilt only when the theme accent changes
    /// (the buffer itself is one 32x32 rasterisation — never per frame).
    pub(crate) cursor: Option<(leafy_core::Color, MemoryRenderBuffer)>,
}

impl App {
    fn new(dh: &DisplayHandle) -> Self {
        let compositor_state = CompositorState::new::<App>(dh);
        let shm_state = ShmState::new::<App>(dh, vec![]);
        let mut seat_state = SeatState::new();
        let seat = seat_state.new_wl_seat(dh, "leafyui");
        Self {
            compositor_state,
            xdg_shell_state: XdgShellState::new::<App>(dh),
            shm_state,
            seat_state,
            data_device_state: DataDeviceState::new::<App>(dh),
            seat,
            shell: {
                let config = session::load_config();
                // Glitter Gamepad.qml: LazyLoader active=Theme.gamepad spawns
                // the external pad daemon. LeafyUI does not fake it: spawn
                // only the user's existing script, otherwise stay silent.
                if config.theme.gamepad {
                    let script = leafy_core::paths::config_dir()
                        .join("../../.local/share/glitter/glitter-pad.py");
                    let script = std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".local/share/glitter/glitter-pad.py")).unwrap_or(script);
                    if script.exists() {
                        let speed = config.theme.pad_speed.max(0.0);
                        let _ = std::process::Command::new("python3")
                            .arg(&script).arg("--speed").arg(format!("{speed}"))
                            .spawn();
                    } else {
                        eprintln!("leafyui: gamepad enabled but {} not found; pad disabled", script.display());
                    }
                }
                Shell::new(config)
            },
            windows: Vec::new(),
            wallpaper: None,
            wallpaper_image: None,
            wallpaper_cpu: None,
            blur: None,
            gpu_shell: None,
            gpu_shell_failed: false,
            motion_prev: std::collections::HashMap::new(),
            overlays: std::collections::HashMap::new(),
            cursor_hidden: false,
            cursor: None,
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("leafyui {}", leafy_core::VERSION);
        return Ok(());
    }
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!(
            "leafyui {} — LeafyUI compositor\n\n\
             Usage: leafyui [--nested|--tty]\n\
             \n\
             \x20 --tty                  drive the hardware from a free VT (default\n\
             \x20                      when no WAYLAND_DISPLAY/DISPLAY is set)\n\
             \x20 --nested               open a window inside the current session\n\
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
    if std::env::var_os("XDG_CURRENT_DESKTOP").is_none() {
        std::env::set_var("XDG_CURRENT_DESKTOP", "LeafyUI");
    }
    println!("LeafyUI listening on WAYLAND_DISPLAY={socket_name}");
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
    let (session, _notifier) = smithay::backend::session::libseat::LibSeatSession::new()
        .map_err(|err| format!("cannot open a seat ({err}). Are you on a free TTY \
with permission to /dev/dri and /dev/input?"))?;
    println!("LeafyUI hardware session on {}", session.seat());
    udev::run(session, display, listener, control)
}

/// Render a representative frame with the software painter. This is the only
/// way to inspect the shell on machines without a display, and it exercises
/// the exact same `Scene` the GL backend consumes.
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
    if std::env::var_os("LEAFY_PREVIEW_CC").is_some() {
        shell.open_cc();
    }
    if std::env::var_os("LEAFY_PREVIEW_BARED").is_some() {
        shell.bared.open = true;
    }
    // OSD is opt-in (`LEAFY_PREVIEW_OSD=1`): a volume card anchored under the
    // bell covered the right window's title bar in every desktop shot.
    if std::env::var_os("LEAFY_PREVIEW_OSD").is_some() {
        shell.show_osd("Volume", 0.62);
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
        shell.open_music();
        shell.music.ensure_library();
        if let Some(track) = shell
            .music
            .track_list
            .iter()
            .find(|t| t.path.with_extension("lrc").is_file())
            .cloned()
        {
            shell.music.note_playing(&track.path);
            shell.media.title = track.title.clone();
            shell.media.artist = track.artist.clone();
            shell.media.playing = true;
            shell.media.progress = 0.4;
            shell.media.position = 88.0;
            shell.media.length = 220.0;
        }
    }
    if std::env::var_os("LEAFY_PREVIEW_MUSIC").is_some() {
        shell.media.title = "Midnight Drive".to_string();
        shell.media.artist = "Leafy Ensemble".to_string();
        shell.media.playing = true;
        shell.media.progress = 0.42;
        shell.media.position = 105.0;
        shell.media.length = 250.0;
        shell.open_music();
    }
    if std::env::var_os("LEAFY_PREVIEW_FILES").is_some() {
        shell.files.open = true;
    }
    if std::env::var_os("LEAFY_PREVIEW_NOTES").is_some() {
        shell.notes.open = true;
        shell.notes.new_note();
    }
    if std::env::var_os("LEAFY_PREVIEW_GALLERY").is_some() {
        shell.open_gallery();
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
        shell.open_settings();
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
    if std::env::var_os("LEAFY_PREVIEW_LOCK").is_some() {
        shell.lock.lock();
        shell.lock.push_char('a');
        shell.lock.push_char('b');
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
        // Let the open spring and the card cascade settle.
        for frame in 70..145 {
            shell.tick(start + Duration::from_millis(frame * 16), 1.0 / 60.0);
        }
        shell.launcher.opened_at = Some(Instant::now() - Duration::from_secs(2));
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
    if std::env::var_os("LEAFY_PREVIEW_TABLET").is_some() {
        shell.config.theme.tablet_mode = true;
        shell.tablet.recents_open = true;
        shell.theme = shell.theme.clone();
    }
    // AltTab on demand only (LEAFY_PREVIEW_ALTTAB=1): an open switcher in
    // the default shot hid the Decor frames it was supposed to show off.
    if std::env::var_os("LEAFY_PREVIEW_ALTTAB").is_some() {
        shell.alt_tab.step(&shell.wm, 1);
    }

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
    // Text for the placeholder windows is painted into its own scene before
    // the shell scene, so Decor/panels stay on top.
    let mut content = Scene::new();
    content.clear(screen.w, screen.h);
    // Placeholder windows: the same transform the compositor applies, so the
    // open animation and motion blur are visible in the shot.
    for window in shell.wm.windows() {
        if window.rect.is_empty() {
            continue;
        }
        let t = window.transform(shell.config.window_style);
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
        canvas.rounded_rect(
            rect,
            18.0,
            shell.theme.roles.container.with_alpha(t.alpha * 0.92),
        );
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
            canvas.rounded_rect(pane, 12.0, shell.theme.roles.surface.with_alpha(t.alpha * 0.92));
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
            canvas.rounded_rect(
                ghost,
                18.0,
                shell.theme.roles.primary.with_alpha(trail.alpha * 0.35),
            );
        }
    }
    canvas.paint(&content, shell.text.atlas());
    // GPU check: same scene through the GL renderer on a headless context,
    // over the CPU-painted desktop so glass has something to sample.
    if let Some(gpu_path) = std::env::var_os("LEAFY_GPU_PNG") {
        let (w, h) = (canvas.width, canvas.height);
        let background = leafy_render::png::Image { width: w, height: h, rgba: canvas.pixels.clone() };
        let blurred = leafy_render::png::box_blur(&background, 6);
        let flip: f32 = std::env::var("LEAFY_GPU_FLIP").ok().and_then(|v| v.parse().ok()).unwrap_or(1.0);
        let t0 = Instant::now();
        let mut atlas = shell.text.atlas_mut();
        match gpu_selftest::render(&scene, &mut atlas, &background, &blurred, flip) {
            Ok(bytes) => {
                let mut out = Canvas::new(w, h);
                let n = out.pixels.len().min(bytes.len());
                out.pixels[..n].copy_from_slice(&bytes[..n]);
                std::fs::write(&gpu_path, out.to_png())?;
                println!("gpu preview: {} ({:?})", std::path::Path::new(&gpu_path).display(), t0.elapsed());
            }
            Err(e) => eprintln!("gpu preview failed: {e}"),
        }
    }
    canvas.paint(&scene, shell.text.atlas());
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
        backdrop: Option<(&leafy_render::png::Image, u64)>,
    ) -> Option<MemoryRenderBufferRenderElement<R>>
    where
        R: ImportAll + ImportMem,
        <R as smithay::backend::renderer::RendererSuper>::TextureId: Clone + Send + 'static,
    {
        use leafy_render::{Cmd, Scene};

        self.resize(screen.w.round().max(1.0) as u32, screen.h.round().max(1.0) as u32);

        let mut scene = Scene::new();
        scene.clear(screen.w, screen.h);
        shell.draw_on(monitor, screen, &mut scene);
        let generation = shell.text.atlas().generation();
        self.shapes.clear();
        for cmd in &scene.cmds {
            if let Cmd::Glass(g) = cmd {
                self.shapes.push((g.rect, g.radius));
            }
        }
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
                        let pad = 14.0;
                        canvas.draw_backdrop(
                            LeafyRect::new(
                                g.rect.x - pad,
                                g.rect.y - pad,
                                g.rect.w + pad * 2.0,
                                g.rect.h + pad * 2.0,
                            ),
                            img,
                            screen,
                        );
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

/// Physical cursor arrow (32x32, ABGR = RGBA byte order) drawn as a buffer
/// shared by both backends. Themed: primary-coloured fill with a dark outline
/// so it is visible on both light and dark wallpapers (the old plain-white
/// 20x20 arrow read as a "white basic cursor" on a bright wallpaper).
pub(crate) fn cursor_buffer(primary: leafy_core::Color) -> MemoryRenderBuffer {
    const N: i32 = 32;
    // Classic arrowhead polygon, hotspot at (1,1).
    const POINTS: [(f64, f64); 7] = [
        (1.0, 1.0),
        (1.0, 25.0),
        (7.5, 19.0),
        (11.5, 29.0),
        (16.0, 27.0),
        (12.0, 17.5),
        (20.5, 17.0),
    ];
    let mut pixels = vec![0u8; (N * N * 4) as usize];
    let inside = |x: f64, y: f64| -> bool {
        let mut hit = false;
        let mut j = POINTS.len() - 1;
        for i in 0..POINTS.len() {
            let (xi, yi) = POINTS[i];
            let (xj, yj) = POINTS[j];
            if (yi > y) != (yj > y) && x < (xj - xi) * (y - yi) / (yj - yi) + xi {
                hit = !hit;
            }
            j = i;
        }
        hit
    };
    for y in 0..N as i32 {
        for x in 0..N as i32 {
            let px = x as f64 + 0.5;
            let py = y as f64 + 0.5;
            let center = inside(px, py);
            let edge = !center
                && (inside(px + 1.0, py)
                    || inside(px - 1.0, py)
                    || inside(px, py + 1.0)
                    || inside(px, py - 1.0));
            if !center && !edge {
                continue;
            }
            let off = ((y * N + x) * 4) as usize;
            let (r, g, b) = if center {
                (primary.r, primary.g, primary.b)
            } else {
                (18, 20, 26)
            };
            // ABGR8888 = RGBA byte order (smithay maps Abgr8888 -> GL RGBA).
            pixels[off] = r;
            pixels[off + 1] = g;
            pixels[off + 2] = b;
            pixels[off + 3] = 255;
        }
    }
    MemoryRenderBuffer::from_slice(
        &pixels,
        Fourcc::Abgr8888,
        (N, N),
        1,
        Transform::Normal,
        None,
    )
}

/// Ask the focused client to close (Super+Q). Closing goes through the
/// protocol so the app can prompt about unsaved work.
pub(crate) fn close_focused_window(app: &mut App) {
    let Some(id) = app.shell.wm.focused() else {
        return;
    };
    let Some(surface) = app
        .windows
        .iter()
        .find(|(_, wid)| *wid == id)
        .map(|(s, _)| s.clone())
    else {
        return;
    };
    let sid = surface.id();
    for toplevel in app.xdg_shell_state.toplevel_surfaces() {
        if toplevel.wl_surface().id() == sid {
            toplevel.send_close();
        }
    }
}

fn execute_pending(mut actions: Vec<leafy_shell::Action>, app: &mut App) -> bool {
    let mut running = true;
    for action in actions.drain(..) {
        if matches!(action, leafy_shell::Action::CloseFocused) {
            close_focused_window(app);
            continue;
        }
        running &= session::execute(action, &mut app.shell);
    }
    running
}

pub fn run_nested() -> Result<(), Box<dyn std::error::Error>> {
    let (mut display, listener, control) = setup()?;
    let dh = display.handle();
    let mut state = App::new(&dh);
    let (mut backend, mut winit) = winit::init::<GlesRenderer>()?;
    if std::env::var_os("LEAFY_GPU_BACKDROP").is_some() {
        state.shell.config.glass.gpu_backdrop = true;
    }
    let keyboard = state
        .seat
        .add_keyboard(Default::default(), 200, 200)
        .expect("keyboard");

    let pointer_handle = state.seat.add_pointer();
    let start_time = Instant::now();
    let mut frame_clock = FrameClock::new();
    let mut media_watch = session::MediaWatcher::new();
    let mut pointer = (0.0f64, 0.0f64);
    let mut serial: u32 = 1;
    let mut last_size: Option<(i32, i32)> = None;
    let mut running = true;
    // Frame pacing: render immediately while animating; when idle, render at
    // most every 250 ms (clock minute/second text, battery %, slow wallpaper
    // drift still update). Input/control dispatch still happens every loop.
    let mut last_render: Option<Instant> = None;
    let mut input_dirty = true;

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
                    let mut action = None;
                    keyboard.input::<(), _>(
                        &mut state,
                        event.key_code(),
                        event.state(),
                        0.into(),
                        0,
                        |app, mods, key| {
                            app.shell.set_ctrl(mods.ctrl);
                            match app.shell.key(
                                key.modified_sym().raw(),
                                event.state()
                                    == smithay::backend::input::KeyState::Pressed,
                            ) {
                                leafy_shell::Key::Unhandled => FilterResult::Forward,
                                leafy_shell::Key::Handled => FilterResult::Intercept(()),
                                leafy_shell::Key::Run(pending) => {
                                    action = Some(pending);
                                    FilterResult::Intercept(())
                                }
                            }
                        },
                    );
                    if let Some(action) = action {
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
                    state
                        .shell
                        .pointer_move(logical.0 as f32, logical.1 as f32);
                    let focus = state
                        .xdg_shell_state
                        .toplevel_surfaces()
                        .first()
                        .map(|s| s.wl_surface().clone())
                        .map(|surface| {
                            (
                                surface,
                                Point::<f64, Logical>::from(logical),
                            )
                        });
                    pointer_handle.motion(
                        &mut state,
                        focus,
                        &MotionEvent {
                            location: Point::from(logical),
                            serial: Serial::from(serial),
                            time: start_time.elapsed().as_millis() as u32,
                        },
                    );
                    serial = serial.wrapping_add(1);
                    if let Some(surface) = state
                        .xdg_shell_state
                        .toplevel_surfaces()
                        .first()
                        .map(|s| s.wl_surface().clone())
                    {
                        keyboard.set_focus(&mut state, Some(surface), 0.into());
                    }
                }
                InputEvent::PointerButton { event } => {
                    had_input = true;
                    // Glitter Seg press feedback on both edges (0.955/0.92 squash).
                    state.shell.pointer_button(
                        pointer.0 as f32,
                        pointer.1 as f32,
                        event.state() == ButtonState::Pressed,
                    );
                    // The bar gets the click first; anything it does not claim
                    // is forwarded to the client under the cursor.
                    let consumed = event.state() == ButtonState::Pressed
                        && state
                            .shell
                            .click(pointer.0 as f32, pointer.1 as f32)
                            .map(|action| pending.push(action))
                            .is_some();
                    if !consumed && state.xdg_shell_state.toplevel_surfaces().first().is_some() {
                        pointer_handle.button(
                            &mut state,
                            &ButtonEvent {
                                serial: Serial::from(serial),
                                time: start_time.elapsed().as_millis() as u32,
                                button: event.button_code(),
                                state: event.state(),
                            },
                        );
                        serial = serial.wrapping_add(1);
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

        let now = Instant::now();
        let dt = frame_clock.tick(now);
        let shell_before = state.shell.is_animating();
        let still_moving = state.shell.tick(now, dt);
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
        let resized = last_size != Some((size.w, size.h));
        if resized || state.shell.bars.is_empty() {
            last_size = Some((size.w, size.h));
            input_dirty = true;
            let scale = state.shell.config.output.scale.max(0.5);
            let logical = LeafyRect::new(
                0.0,
                0.0,
                (size.w as f32 / scale).max(1.0),
                (size.h as f32 / scale).max(1.0),
            );
            state.shell.layout("nested", logical);
        }
        let scale = state.shell.config.output.scale.max(0.5);
        let logical_size: Size<i32, Logical> = Size::from((
            ((size.w as f32 / scale).round().max(1.0)) as i32,
            ((size.h as f32 / scale).round().max(1.0)) as i32,
        ));
        let logical_rect = LeafyRect::new(0.0, 0.0, logical_size.w as f32, logical_size.h as f32);

        let damage = Rectangle::from_size(size);
        let _ = logical_rect;
        let animating = shell_before || still_moving || state.shell.is_animating();
        // Idle cadence from Claude wallpaper pacing: an animated wallpaper
        // keeps the slow drift at its interval; a Solid wallpaper (or one
        // covered by a fullscreen window) sleeps — the 1 s tick below is then
        // only the clock/battery refresh, and only while not animating.
        let wallpaper_due = {
            let wp = state.shell.config.wallpaper;
            let fullscreen = state.shell.wm.windows().iter().any(|w| w.fullscreen);
            // A photo is static: no need to wake up for the drift.
            let motion = if leafy_core::wallpaper::resolve_image(&state.shell.config.wallpaper_image).is_some() {
                leafy_core::wallpaper::Motion::Idle
            } else {
                wp.motion()
            };
            let interval = leafy_core::wallpaper::frame_interval(
                motion,
                &leafy_core::wallpaper::PacingContext { fullscreen_app: fullscreen, ..Default::default() },
                &leafy_core::wallpaper::PacingPolicy::default(),
            );
            interval.is_some_and(|d| last_render.is_none_or(|t| now.duration_since(t) >= d))
        };
        let due = last_render.is_none()
            || now.duration_since(last_render.unwrap()) >= Duration::from_secs(1)
            || wallpaper_due;
        let resize_dirty = resized;
        // Mouse motion can arrive far above refresh rate. Redrawing the whole
        // scene for every event made the nested window stutter; cap
        // input-only frames at 60 fps.
        let input_frame = input_dirty
            && last_render.is_none_or(|t| now.duration_since(t) >= Duration::from_millis(16));
        if !(animating || input_frame || !pending.is_empty() || resize_dirty || due) {
            // No idle frames (Claude Wm::tick contract): skip GL submit.
            // Input/control above already ran this loop.
            running &= execute_pending(pending, &mut state);
            std::thread::sleep(Duration::from_millis(8));
            continue;
        }
        input_dirty = false;
        last_render = Some(now);
        {
            let (renderer, mut framebuffer) = backend.bind()?;
            // Window frames: base transform plus an optional motion-blur trail
            // derived from spring velocity (no framebuffer copies).
            let window_frames = state.window_frames();
            let elements = window_frames
                .iter()
                .flat_map(|(wl, location, alpha)| {
                    render_elements_from_surface_tree(
                        renderer,
                        wl,
                        *location,
                        1.0,
                        alpha.clamp(0.0, 1.0),
                        Kind::Unspecified,
                    )
                })
                .collect::<Vec<WaylandSurfaceRenderElement<GlesRenderer>>>();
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
            let gpu_backdrop = state.shell.config.glass.gpu_backdrop
                && matches!(rotation, leafy_core::output::Rotation::Normal);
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
                let el = overlay.element(renderer, &mut state.shell, "nested", rotated_rect, use_cpu);
                (el, overlay.shapes().to_vec())
            };
            let cursor = if state.cursor_hidden {
                None
            } else {
                state.shell.pointer.and_then(|(x, y)| {
                    let primary = state.shell.theme.roles.primary;
                    let buf = &state
                        .cursor
                        .get_or_insert_with(|| (primary, cursor_buffer(primary)));
                    // Rebuild only on accent change (theme switch), not per frame.
                    let buf = if buf.0 == primary {
                        buf
                    } else {
                        state.cursor = Some((primary, cursor_buffer(primary)));
                        state.cursor.as_ref().unwrap()
                    };
                    MemoryRenderBufferRenderElement::from_buffer(
                        renderer,
                        (x as f64 - 1.0, y as f64 - 1.0),
                        &buf.1,
                        None,
                        None,
                        None,
                        Kind::Unspecified,
                    )
                    .ok()
                })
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
            let wallpaper_path =
                leafy_core::wallpaper::resolve_image(&state.shell.config.wallpaper_image);
            let wallpaper_key = wallpaper_path.as_ref().map(|p| {
                format!("{}@{}x{}", p.display(), size.w, size.h)
            });
            if wallpaper_key.as_deref()
                != state.wallpaper_image.as_ref().map(|(k, _)| k.as_str())
            {
                state.wallpaper_image = wallpaper_key.as_ref().and_then(|key| {
                    let img = leafy_render::png::load_image(wallpaper_path.as_ref()?)?;
                    let scaled = leafy_render::png::resize_cover(
                        &img,
                        size.w.max(1) as u32,
                        size.h.max(1) as u32,
                    );
                    let buf = MemoryRenderBuffer::from_slice(
                        &scaled.rgba,
                        Fourcc::Abgr8888,
                        (scaled.width as i32, scaled.height as i32),
                        1,
                        Transform::Normal,
                        None,
                    );
                    let mut backdrop = leafy_render::png::box_blur(
                        &leafy_render::png::resize_cover(
                            &img,
                            (size.w / 3).max(1) as u32,
                            (size.h / 3).max(1) as u32,
                        ),
                        3,
                    );
                    leafy_render::png::dim(&mut backdrop, 0.42);
                    state.wallpaper_cpu = Some((key.clone(), backdrop));
                    Some((key.clone(), buf))
                });
                if state.wallpaper_image.is_none() {
                    state.wallpaper_cpu = None;
                }
            }
            if wallpaper_key.is_none() {
                let seed = state.shell.theme.roles.primary;
                let key = format!(
                    "field-{:02x}{:02x}{:02x}@{}x{}",
                    seed.r, seed.g, seed.b, size.w, size.h
                );
                if state.wallpaper_cpu.as_ref().map(|(k, _)| k.as_str()) != Some(key.as_str()) {
                    let img = procedural_backdrop(
                        (size.w / 3).max(1) as u32,
                        (size.h / 3).max(1) as u32,
                        &state.shell.theme,
                    );
                    let mut backdrop = leafy_render::png::box_blur(&img, 2);
                    leafy_render::png::dim(&mut backdrop, 0.42);
                    state.wallpaper_cpu = Some((key, backdrop));
                }
            }
            let image_element = state.wallpaper_image.as_ref().and_then(|(_, buf)| {
                MemoryRenderBufferRenderElement::from_buffer(
                    renderer,
                    (0.0, 0.0),
                    buf,
                    None,
                    None,
                    None,
                    Kind::Unspecified,
                )
                .ok()
            });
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
                    Size::from((size.w, size.h)),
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

            // GPU glass backdrop: composite the scene offscreen, then blur it.
            let use_blur = if gpu_backdrop {
                let siz = (size.w, size.h);
                if state.blur.as_ref().map(|b| (b.w, b.h)) != Some(siz) {
                    state.blur = GlassBlur::new(renderer, siz.0, siz.1).ok();
                    if state.blur.is_none() {
                        eprintln!("leafyui: gpu glass backdrop unavailable, using tint");
                    }
                }
                if let Some(bl) = state.blur.as_mut() {
                    let bg = state.shell.theme.roles.surface;
                    {
                        let mut target = renderer.bind(&mut bl.a)?;
                        let mut f = renderer.render(&mut target, size, Transform::Normal)?;
                        f.clear(
                            Color32F::new(bg.r as f32 / 255.0, bg.g as f32 / 255.0, bg.b as f32 / 255.0, 1.0),
                            &[damage],
                        )?;
                        if let Some(el) = &image_element {
                            draw_render_elements(&mut f, 1.0, std::slice::from_ref(el), &[damage])?;
                        } else if let Some(el) = &wallpaper_element {
                            draw_render_elements(&mut f, 1.0, std::slice::from_ref(el), &[damage])?;
                        }
                        draw_render_elements(&mut f, 1.0, &elements, &[damage])?;
                        let _ = f.finish();
                    }
                    blur_step(renderer, &bl.a, &mut bl.tex_b, siz, bl.b)?;
                    blur_step(renderer, &bl.tex_b, &mut bl.tex_c, bl.b, bl.c)?;
                    blur_step(renderer, &bl.tex_c, &mut bl.tex_d, bl.c, bl.d)?;
                    true
                } else {
                    false
                }
            } else {
                false
            };

            let background = state.shell.theme.roles.surface;
            let transform = smithay_transform(rotation);
            let mut frame = renderer.render(&mut framebuffer, size, transform)?;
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
                        Rectangle::from_size(size),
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
                        ];
                        frame.render_texture_from_to(
                            &bl.tex_d,
                            src,
                            dst,
                            &[dst],
                            &[],
                            Transform::Normal,
                            1.0,
                            Some(&bl.program),
                            &uniforms,
                        )?;
                    }
                }
            } else {
                if let Some(element) = image_element {
                    draw_render_elements(&mut frame, 1.0, &[element], &[damage])?;
                } else if let Some(element) = wallpaper_element {
                    draw_render_elements(&mut frame, 1.0, &[element], &[damage])?;
                }
                draw_render_elements(&mut frame, 1.0, &elements, &[damage])?;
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
            if let Some(c) = &cursor {
                draw_render_elements(&mut frame, 1.0, std::slice::from_ref(c), &[damage])?;
            }
            let _ = frame.finish();

            for surface in state.xdg_shell_state.toplevel_surfaces() {
                send_frames_surface_tree(
                    surface.wl_surface(),
                    start_time.elapsed().as_millis() as u32,
                );
            }

            if let Some(stream) = listener.accept()? {
                match display
                    .handle()
                    .insert_client(stream, Arc::new(ClientState::default()))
                {
                    Ok(_client) => {}
                    // Client rejection is non-fatal: another client can connect next
                    // frame.
                    Err(err) => eprintln!("client refused: {err}"),
                }
            }

            display.dispatch_clients(&mut state)?;
            display.flush_clients()?;
        }
        backend.submit(Some(&[damage]))?;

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
delegate_output!(App);
delegate_compositor!(App);
delegate_shm!(App);
delegate_seat!(App);
delegate_data_device!(App);

/// Replay a recorded shell scene inside `frame` with the GPU renderer.
pub(crate) fn draw_gpu_shell(
    frame: &mut smithay::backend::renderer::gles::GlesFrame<'_, '_>,
    gpu: &mut gpu_shell::GpuShell,
    scene: &leafy_render::Scene,
    atlas: &mut leafy_render::atlas::Atlas,
    size: (i32, i32),
    backdrop: Option<u32>,
) -> Result<(), Box<dyn std::error::Error>> {
    frame.with_context(|gl| gpu.draw(gl, scene, atlas, size, backdrop))?;
    Ok(())
}

/// `LEAFY_SHELL_RENDERER=cpu` forces the old software-rasterised overlay.
/// Last drawn position of a window plus the displacement of the previous frame.
#[derive(Clone, Copy)]
pub(crate) struct MotionTrack {
    pos: (f32, f32),
    delta: (f32, f32),
    at: Instant,
}

impl App {
    /// Window draw list (front to back): the window itself, then — when
    /// `motion_blur` > 0 and it moved this frame — a few fading copies along
    /// the path it just travelled. Displacement is measured from the real
    /// drawn positions, so drags and spring animations blur the same way and
    /// nothing extra is rendered for still windows.
    pub(crate) fn window_frames(&mut self) -> Vec<(wl_surface::WlSurface, (i32, i32), f32)> {
        const GHOSTS: usize = 4;
        let style = self.shell.config.window_style;
        let blur = self.shell.config.motion_blur.clamp(0.0, 2.0);
        let now = Instant::now();
        let mut out = Vec::with_capacity(self.windows.len() * 2);
        let mut seen = Vec::with_capacity(self.windows.len());
        for (surface, id) in &self.windows {
            let Some(window) = self.shell.wm.window(*id) else {
                continue;
            };
            let t = window.transform(style);
            if t.alpha <= 0.01 {
                continue;
            }
            let pos = (window.rect.x + t.dx, window.rect.y + t.dy);
            seen.push(*id);
            let delta = match self.motion_prev.get_mut(id) {
                Some(p) if now.duration_since(p.at) < Duration::from_millis(3) => p.delta,
                Some(p) => {
                    p.delta = (pos.0 - p.pos.0, pos.1 - p.pos.1);
                    p.pos = pos;
                    p.at = now;
                    p.delta
                }
                None => {
                    self.motion_prev
                        .insert(*id, MotionTrack { pos, delta: (0.0, 0.0), at: now });
                    (0.0, 0.0)
                }
            };
            out.push((
                surface.clone(),
                (pos.0.round() as i32, pos.1.round() as i32),
                t.alpha,
            ));
            let len = (delta.0 * delta.0 + delta.1 * delta.1).sqrt();
            if blur > 0.01 && len > 1.5 {
                // Trail stretches with speed (x blur), capped so a fling
                // doesn't smear across the screen.
                let k = (blur * 1.6).min((140.0 / len).max(0.5));
                for i in 1..=GHOSTS {
                    let f = i as f32 / GHOSTS as f32;
                    let a = t.alpha * 0.30 * blur.min(1.0) * (1.0 - f * 0.75) / (1.0 + len / 90.0);
                    out.push((
                        surface.clone(),
                        (
                            (pos.0 - delta.0 * k * f * GHOSTS as f32 * 0.5).round() as i32,
                            (pos.1 - delta.1 * k * f * GHOSTS as f32 * 0.5).round() as i32,
                        ),
                        a,
                    ));
                }
            }
        }
        self.motion_prev.retain(|id, _| seen.contains(id));
        out
    }
}

pub(crate) fn gpu_shell_allowed() -> bool {
    !matches!(std::env::var("LEAFY_SHELL_RENDERER").as_deref(), Ok("cpu"))
}
