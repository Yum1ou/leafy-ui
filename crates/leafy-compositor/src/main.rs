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
        input::{
            AbsolutePositionEvent, ButtonState, InputEvent, KeyboardKeyEvent, PointerButtonEvent,
        },
        renderer::{
            element::{
                solid::SolidColorRenderElement,
                surface::{render_elements_from_surface_tree, WaylandSurfaceRenderElement},
                Id, Kind,
            },
            gles::{
                element::PixelShaderElement, GlesPixelProgram, GlesRenderer, Uniform, UniformName,
                UniformType,
            },
            utils::{draw_render_elements, on_commit_buffer_handler, CommitCounter},
            Color32F, Frame, Renderer,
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
    utils::{Logical, Physical, Point, Rectangle, Serial, Size, Transform},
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
        self.shell.wm.arrange(
            LeafyRect::new(0.0, 40.0, 1600.0, 860.0),
            leafy_core::state::Arrange::default(),
        );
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
        _image: smithay::input::pointer::CursorImageStatus,
    ) {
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
            shell: Shell::new(session::load_config()),
            windows: Vec::new(),
            wallpaper: None,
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
    shell.notify(
        "LeafyUI",
        "Nested compositor is running — this frame was rendered offscreen.",
    );
    shell.open_settings();

    let start = Instant::now();
    for frame in 0..60 {
        shell.tick(start + Duration::from_millis(frame * 16), 1.0 / 60.0);
    }
    // Open the windows mid-flight so the shot shows the animation, not its end.
    shell.wm.open("terminal", "LeafyUI — terminal");
    shell.wm.open("editor", "src/main.rs — editor");
    shell.wm.arrange(
        Rect::new(0.0, 40.0, 1600.0, 860.0),
        leafy_core::state::Arrange::default(),
    );
    for frame in 60..70 {
        shell.tick(start + Duration::from_millis(frame * 16), 1.0 / 60.0);
    }

    let mut scene = Scene::new();
    scene.clear(screen.w, screen.h);
    shell.draw(screen, &mut scene);
    let mut canvas = Canvas::new(screen.w as u32, screen.h as u32);
    canvas.gradient(shell.theme.roles.surface, shell.theme.roles.surface_dim);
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

/// Panel geometry as solid colour elements. Text and glass need the GL program
/// from `leafy-render`; this backend deliberately uses only what the nested
/// renderer exposes, so the session is runnable today.
pub(crate) fn ui_elements(shell: &Shell) -> Vec<SolidColorRenderElement> {
    let mut out = Vec::new();
    let color_to_f32 = |c: leafy_core::Color| -> Color32F {
        Color32F::new(
            c.r as f32 / 255.0,
            c.g as f32 / 255.0,
            c.b as f32 / 255.0,
            c.a as f32 / 255.0,
        )
    };
    let mut push = |rect: LeafyRect, color: leafy_core::Color| {
        if rect.w < 1.0 || rect.h < 1.0 {
            return;
        }
        let geometry: Rectangle<i32, Physical> = Rectangle::new(
            Point::from((rect.x.round() as i32, rect.y.round() as i32)),
            Size::from((rect.w.round() as i32, rect.h.round() as i32)),
        );
        out.push(SolidColorRenderElement::new(
            Id::new(),
            geometry,
            CommitCounter::default(),
            color_to_f32(color),
            Kind::Unspecified,
        ));
    };

    for bar in &shell.bars {
        let rect = bar.drawn_rect();
        push(rect, shell.theme.roles.container_high.with_alpha(0.94));
        let dx = rect.x - bar.resolved.rect.x;
        let dy = rect.y - bar.resolved.rect.y;
        for placed in &bar.resolved.placements {
            let mut w = placed.rect;
            w.x += dx;
            w.y += dy;
            push(w, shell.theme.roles.primary.with_alpha(0.25));
        }
    }
    out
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

    while running {
        let mut pending: Vec<leafy_shell::Action> = Vec::new();
        let status = winit.dispatch_new_events(|event| match event {
            WinitEvent::Resized { .. } => {}
            WinitEvent::CloseRequested => pending.push(leafy_shell::Action::Quit),
            WinitEvent::Input(event) => match event {
                InputEvent::Keyboard { event } => {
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
                    let position = event.position();
                    pointer = (position.x, position.y);
                    state
                        .shell
                        .pointer_move(position.x as f32, position.y as f32);
                    let focus = state
                        .xdg_shell_state
                        .toplevel_surfaces()
                        .first()
                        .map(|s| s.wl_surface().clone())
                        .map(|surface| {
                            (
                                surface,
                                Point::<f64, Logical>::from((position.x, position.y)),
                            )
                        });
                    pointer_handle.motion(
                        &mut state,
                        focus,
                        &MotionEvent {
                            location: Point::from((position.x, position.y)),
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
        state.shell.tick(now, dt);
        media_watch.poll(&mut state.shell);

        if let Some(control) = &control {
            let actions = control.poll(&mut state.shell);
            if !actions.is_empty() {
                pending.extend(actions);
            }
        }

        let size = backend.window_size();
        if last_size != Some((size.w, size.h)) || state.shell.bars.is_empty() {
            last_size = Some((size.w, size.h));
            state.shell.layout(
                "nested",
                LeafyRect::new(0.0, 0.0, size.w as f32, size.h as f32),
            );
        }

        let damage = Rectangle::from_size(size);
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
            let ui = ui_elements(&state.shell);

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
            let mut frame = renderer.render(&mut framebuffer, size, Transform::Flipped180)?;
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
            draw_render_elements::<GlesRenderer, f64, SolidColorRenderElement>(
                &mut frame,
                1.0,
                &ui,
                &[damage],
            )?;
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
