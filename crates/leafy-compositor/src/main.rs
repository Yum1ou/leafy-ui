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
                element::PixelShaderElement, GlesPixelProgram, GlesRenderer, Uniform, UniformName,
                UniformType,
            },
            utils::{draw_render_elements, on_commit_buffer_handler},
            Color32F, Frame, ImportAll, ImportMem, Renderer,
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
            Client, Display, DisplayHandle, ListeningSocket,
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
fn preview(path: &std::path::Path) -> Result<(), Box<dyn std::error::Error>> {
    use leafy_core::layout::Rect;
    use leafy_render::software::Canvas;
    use leafy_render::Scene;

    let screen = Rect::new(0.0, 0.0, 1600.0, 900.0);
    let mut shell = Shell::new(leafy_core::config::Config::default());
    shell.layout("PREVIEW-1", screen);
    shell.show_osd("Volume", 0.62);
    // LEAFY_PREVIEW_OSD_ONLY=1: bare OSD shot without the toast card, so
    // the anchored slider can be inspected on its own.
    if std::env::var_os("LEAFY_PREVIEW_OSD_ONLY").is_none() {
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
    canvas.gradient(shell.theme.roles.surface, shell.theme.roles.surface_dim);
    // Temporary default wallpaper so the desktop never reads as a void:
    // two large soft discs (drawn as many faint concentric rings) in the
    // theme's primary/secondary_container tones — flat M3 shapes, no image.
    for (cx, cy, r0, col) in [
        (1180.0f32, 210.0f32, 300.0f32, shell.theme.roles.primary),
        (300.0f32, 640.0f32, 240.0f32, shell.theme.roles.secondary_container),
    ] {
        let steps = 24;
        for i in (0..steps).rev() {
            let f = i as f32 / steps as f32;
            let r = r0 * (0.25 + 0.75 * f);
            canvas.rounded_rect(Rect::new(cx - r, cy - r, r * 2.0, r * 2.0), r, col.with_alpha(0.05 + 0.05 * f));
        }
    }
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
        canvas.rounded_rect(
            rect,
            14.0,
            shell.theme.roles.container.with_alpha(t.alpha * 0.9),
        );
        // Visible frame + title strip so placeholder windows read as
        // windows (the Decor ring alone was too subtle over canvas).
        let ring = shell.theme.roles.primary.with_alpha(t.alpha * 0.55);
        canvas.rounded_rect(Rect::new(rect.x, rect.y, rect.w, 3.0), 1.5, ring);
        canvas.rounded_rect(Rect::new(rect.x, rect.bottom() - 3.0, rect.w, 3.0), 1.5, ring);
        canvas.rounded_rect(Rect::new(rect.x, rect.y, 3.0, rect.h), 1.5, ring);
        canvas.rounded_rect(Rect::new(rect.right() - 3.0, rect.y, 3.0, rect.h), 1.5, ring);
        canvas.rounded_rect(Rect::new(rect.x + 6.0, rect.y + 6.0, rect.w - 12.0, 26.0), 8.0, shell.theme.roles.container_high.with_alpha(t.alpha * 0.9));
        // Placeholder content so a window reads as a window, not an empty
        // slab: an inset pane with a few text lines (widths differ per
        // window, like real terminal/editor output would).
        if rect.w > 180.0 && rect.h > 120.0 {
            let pane = Rect::new(rect.x + 14.0, rect.y + 40.0, rect.w - 28.0, rect.h - 54.0);
            canvas.rounded_rect(pane, 8.0, shell.theme.roles.container_high.with_alpha(t.alpha));
            let widths = [0.42f32, 0.68, 0.55, 0.31, 0.6];
            for (i, frac) in widths.iter().enumerate() {
                let ly = pane.y + 16.0 + i as f32 * 22.0;
                if ly + 8.0 > pane.bottom() - 10.0 {
                    break;
                }
                let col = if i == 0 {
                    shell.theme.roles.primary.with_alpha(t.alpha * 0.85)
                } else {
                    shell.theme.roles.on_surface_variant.with_alpha(t.alpha * 0.55)
                };
                canvas.rounded_rect(
                    Rect::new(pane.x + 14.0, ly, (pane.w - 28.0) * frac, 8.0),
                    4.0,
                    col,
                );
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
                14.0,
                shell.theme.roles.primary.with_alpha(trail.alpha * 0.35),
            );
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
        }
    }

    #[allow(dead_code)]
    pub fn size(&self) -> (u32, u32) {
        self.size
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
    ) -> Option<MemoryRenderBufferRenderElement<R>>
    where
        R: ImportAll + ImportMem,
        <R as smithay::backend::renderer::RendererSuper>::TextureId: Clone + Send + 'static,
    {
        use leafy_render::Scene;

        self.resize(screen.w.round().max(1.0) as u32, screen.h.round().max(1.0) as u32);

        let mut scene = Scene::new();
        scene.clear(screen.w, screen.h);
        shell.draw_on(monitor, screen, &mut scene);
        let generation = shell.text.atlas().generation();
        let signature = scene_signature(&scene) ^ ((generation as u64) << 56);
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
    for cmd in &scene.cmds {
        let r = cmd.rect();
        mix((r.x.to_bits() as u64) << 32 | r.y.to_bits() as u64);
        mix((r.w.to_bits() as u64) << 32 | r.h.to_bits() as u64);
        match cmd {
            leafy_render::Cmd::Glass(c) => mix(c.radius.to_bits() as u64 ^ ((c.glass.tint[0] as u64) << 32) ^ ((c.glass.tint[1] as u64) << 16) ^ c.glass.tint[2] as u64 ^ ((c.glass.opacity * 1000.0) as u64) ^ ((c.glass.tint_strength * 1000.0) as u64)),
            leafy_render::Cmd::Solid(c) => mix(c.radius.to_bits() as u64 ^ c.color.a as u64),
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

fn execute_pending(mut actions: Vec<leafy_shell::Action>, shell: &mut Shell) -> bool {
    let mut running = true;
    for action in actions.drain(..) {
        running &= session::execute(action, shell);
    }
    running
}

pub fn run_nested() -> Result<(), Box<dyn std::error::Error>> {
    let (mut display, listener, control) = setup()?;
    let dh = display.handle();
    let mut state = App::new(&dh);
    let (mut backend, mut winit) = winit::init::<GlesRenderer>()?;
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
                        |app, _, key| {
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
            let interval = leafy_core::wallpaper::frame_interval(
                wp.motion(),
                &leafy_core::wallpaper::PacingContext { fullscreen_app: fullscreen, ..Default::default() },
                &leafy_core::wallpaper::PacingPolicy::default(),
            );
            interval.is_some_and(|d| last_render.is_none_or(|t| now.duration_since(t) >= d))
        };
        let due = last_render.is_none()
            || now.duration_since(last_render.unwrap()) >= Duration::from_secs(1)
            || wallpaper_due;
        let resize_dirty = resized;
        if !(animating || input_dirty || !pending.is_empty() || resize_dirty || due) {
            // No idle frames (Claude Wm::tick contract): skip GL submit.
            // Input/control above already ran this loop.
            running &= execute_pending(pending, &mut state.shell);
            std::thread::sleep(Duration::from_millis(8));
            continue;
        }
        input_dirty = false;
        last_render = Some(now);
        {
            let (renderer, mut framebuffer) = backend.bind()?;
            // Window frames: base transform plus an optional motion-blur trail
            // derived from spring velocity (no framebuffer copies).
            let style = state.shell.config.window_style;
            let blur = state.shell.config.motion_blur;
            let mut window_frames: Vec<(wl_surface::WlSurface, (i32, i32), f32)> = Vec::new();
            for (surface, id) in &state.windows {
                let Some(window) = state.shell.wm.window(*id) else {
                    continue;
                };
                let transform = window.transform(style);
                if transform.alpha <= 0.01 {
                    continue;
                }
                let location = (
                    (window.rect.x + transform.dx).round() as i32,
                    (window.rect.y + transform.dy).round() as i32,
                );
                window_frames.push((surface.clone(), location, transform.alpha));
                if blur > 0.01 && transform.velocity.abs() > 60.0 {
                    let trail = transform.trail(blur);
                    window_frames.push((
                        surface.clone(),
                        (
                            (window.rect.x + trail.dx).round() as i32,
                            (window.rect.y + trail.dy).round() as i32,
                        ),
                        trail.alpha * blur,
                    ));
                }
            }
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
            let ui_overlay = overlay.element(renderer, &mut state.shell, "nested", rotated_rect);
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
            if let Some(element) = wallpaper_element {
                draw_render_elements(&mut frame, 1.0, &[element], &[damage])?;
            }
            draw_render_elements(&mut frame, 1.0, &elements, &[damage])?;
            if let Some(ui) = &ui_overlay {
                draw_render_elements(&mut frame, 1.0, std::slice::from_ref(ui), &[damage])?;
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

        running &= execute_pending(pending, &mut state.shell);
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
