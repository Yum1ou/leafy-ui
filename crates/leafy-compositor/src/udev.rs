//! Hardware backend: DRM/KMS + libinput through libseat.
//!
//! This is the backend a login screen starts. It takes DRM master through
//! libseat (logind, seatd or the builtin seat), scans the GPUs itself with udev,
//! and renders each connected output into a GBM buffer that KMS scans out.
//! Input comes from libinput, and everything runs on one calloop loop, so there
//! is no thread doing work behind the shell's back.
//!
//! Deliberately small: no multi-GPU copies, no dmabuf feedback, no cursor plane.
//! Software-rendered clients and the shell are what this milestone needs; the
//! rest is in `docs/ROADMAP.md`.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use leafy_core::layout::Rect as LeafyRect;
use leafy_core::time::FrameClock;
use leafy_core::wallpaper::Wallpaper;
use smithay::backend::allocator::gbm::{GbmAllocator, GbmBufferFlags, GbmDevice};
use smithay::backend::allocator::Fourcc;
use smithay::backend::drm::{DrmDevice, DrmDeviceFd, DrmEvent, GbmBufferedSurface};
use smithay::backend::egl::{EGLContext, EGLDisplay};
use smithay::backend::libinput::{LibinputInputBackend, LibinputSessionInterface};
use smithay::backend::renderer::element::{
    surface::{render_elements_from_surface_tree, WaylandSurfaceRenderElement},
    Kind,
};
use smithay::backend::renderer::gles::{
    element::PixelShaderElement, GlesPixelProgram, GlesRenderer, Uniform, UniformName, UniformType,
};
use smithay::backend::renderer::utils::draw_render_elements;
use smithay::backend::renderer::{Bind, Color32F, ExportMem, Frame, Renderer};
use smithay::backend::session::{
    libseat::{LibSeatSession, LibSeatSessionNotifier},
    Event as SessionEvent, Session,
};
use smithay::backend::udev::{UdevBackend, UdevEvent};
use smithay::output::{Mode, Output, PhysicalProperties, Scale, Subpixel};
use smithay::reexports::calloop::generic::Generic;
use smithay::reexports::calloop::{Interest, Mode as PollMode, PostAction};
use smithay::reexports::calloop::{EventLoop, LoopHandle};
use smithay::reexports::drm::control::{connector, crtc, Device as DrmControlDevice};
use smithay::utils::DeviceFd;
use smithay::reexports::rustix::fs::OFlags;
use smithay::reexports::wayland_server::{Display, ListeningSocket};
use smithay::utils::{Logical, Point, Rectangle, Size, Transform};
use smithay::wayland::output::OutputHandler;

use crate::control::Control;
use crate::{
    smithay_transform, App, ShellOverlay,
};

const MAX_FRAME: Duration = Duration::from_millis(8);
/// Closest two shell ticks may follow each other. Every event source wakes
/// the loop, so a 1000 Hz mouse would otherwise run the shell 1000×/s.
const MIN_TICK: Duration = Duration::from_millis(4);
/// Longest sleep while windows are mapped: the frame-callback fallback below.
const FRAME_CB_FALLBACK: Duration = Duration::from_millis(100);
/// Longest sleep at all (clock seconds, battery, module polling).
const IDLE_TICK: Duration = Duration::from_secs(1);

struct OutputSurface {
    /// The finished wallpaper, when it has a look or effects.
    paper: crate::wallfx::WallCache,
    /// Kept alive for as long as the output is scanned out: dropping it would
    /// remove the wl_output global clients are bound to.
    _output: Output,
    crtc: crtc::Handle,
    /// Physical (mode) size.
    size: (i32, i32),
    /// Every mode the connector offers, and the panel's preferred one.
    modes: Vec<smithay::reexports::drm::control::Mode>,
    preferred: smithay::reexports::drm::control::Mode,
    /// Connector name (e.g. `eDP-1`), used as the shell layout key.
    name: String,
    /// The wl_output global: removed when the monitor is unplugged.
    global: smithay::reexports::wayland_server::backend::GlobalId,
    /// This screen's own rotation and scale (`OutputSettings::plan`).
    rotation: leafy_core::output::Rotation,
    scale: f32,
    /// Top-left corner in the desktop, logical pixels.
    origin: (i32, i32),
    surface: GbmBufferedSurface<GbmAllocator<DrmDeviceFd>, ()>,
    /// Wallpaper photo for this output, keyed by path + size.
    pic: crate::wallpic::WallPic,
    /// A queued frame has not been flipped yet; do not render this output
    /// again until its vblank (keeps the swapchain from starving).
    pending: Option<Instant>,
    /// Offscreen desktop + blur chain that the GPU shell's glass samples.
    blur: Option<crate::GlassBlur>,
    /// What `blur` was composed from: the same desktop again is not drawn
    /// and blurred again.
    blur_key: Option<BackdropKey>,
    /// Blurred wallpaper under the windows' glass.
    wall: crate::window_glass::WallBlur,
    /// What lies beneath each window, blurred (`[decor] see_windows`).
    under: crate::window_glass::Under,
    /// When `blur` was blurred last (`glass_fps`).
    glass_at: Option<Instant>,
}

/// Everything the desktop under the shell is made of. A frame where only
/// the shell, the cursor or a recents card moved (a clock tick, a hover, a
/// panel sliding) reuses the last blurred desktop: one full-screen pass
/// instead of a full redraw plus three blur passes.
#[derive(Clone, PartialEq)]
struct BackdropKey {
    commits: u64,
    windows: Vec<(smithay::reexports::wayland_server::protocol::wl_surface::WlSurface, (i32, i32), u32)>,
    window_glass: Vec<Option<(leafy_shell::decor::Backdrop, f32, (f32, f32))>>,
    wallpaper: Option<String>,
    /// Animated wallpaper: the time, so every frame differs.
    wallpaper_time: Option<u128>,
    /// Where a moving picture stands.
    motion: Option<leafy_shell::walls::WallMotion>,
    size: (i32, i32),
    scale: u64,
    background: leafy_core::Color,
    glass: bool,
    blurred: bool,
    desk: u64,
}

struct Device {
    /// Kept so the device can give up DRM master when the session is paused
    /// (VT switch) and take it back when it returns.
    drm: DrmDevice,
    /// Allocates the scanout buffers of a monitor plugged in later.
    gbm: GbmDevice<DrmDeviceFd>,
    renderer: GlesRenderer,
    wallpaper: Option<GlesPixelProgram>,
    wall_fx: crate::wallfx::WallFx,
    desk_layer: crate::desk::DeskLayer,
    wall_look: crate::wallfx::WallLook,
    /// GPU renderer for the shell scene; `None` when unavailable (CPU overlay).
    gpu_shell: Option<crate::gpu_shell::GpuShell>,
    /// The colour filter and the magnifier.
    lens: crate::access::Lens,
    gpu_shell_failed: bool,
    /// Glass under windows (`window_glass`); `None` until first needed.
    window_glass: Option<crate::window_glass::WindowGlass>,
    window_glass_failed: bool,
    clip_program: Option<crate::window_glass::ClipProgram>,
    clip_failed: bool,
    shadow_program: Option<crate::window_glass::ShadowProgram>,
    shadow_failed: bool,
    thumb_programs: Option<crate::thumbs::ThumbPrograms>,
    thumb_programs_failed: bool,
    outputs: Vec<OutputSurface>,
}

struct TtyState {
    app: App,
    /// Xwayland and the X11 window manager run on this loop (it takes the
    /// `App`, not the whole state); the main loop wakes it when it has work.
    xloop: EventLoop<'static, App>,
    session: LibSeatSession,
    /// libinput context, suspended while another VT owns the seat.
    libinput: smithay::reexports::input::Libinput,
    /// The session is on another VT: no DRM calls, no rendering.
    paused: bool,
    handle: LoopHandle<'static, TtyState>,
    control: Option<Control>,
    listener: ListeningSocket,
    display: Display<App>,
    devices: HashMap<u64, Device>,
    /// Mice, touchpads and keyboards, configured from `[input]` when they
    /// appear and again when it changes.
    input_devices: Vec<smithay::reexports::input::Device>,
    applied_input: Option<leafy_core::config::InputConfig>,
    pointer: (f64, f64),
    start: Instant,
    clock: FrameClock,
    media: crate::session::MediaWatcher,
    /// Set when a session action asked us to leave the loop.
    running: bool,
    /// Last on-screen render; gates the frame timer to the slow idle cadence.
    last_render: Option<Instant>,
    /// Pointer moved since the last render (cursor must repaint).
    input_dirty: bool,
    /// A vblank happened: clients may be told to draw their next frame.
    frame_cb_due: bool,
    last_frame_cb: Instant,
    last_tick: Instant,
    /// Rotation, scale and mode the outputs were last set up with.
    applied_output: Option<(leafy_core::output::Rotation, u32, Option<String>, Vec<leafy_core::output::MonitorSettings>)>,
    /// Night light temperature in the CRTC gamma tables (`Some(None)` =
    /// neutral); `None` = not written yet (startup, after a VT switch).
    applied_gamma: Option<Option<u32>>,
    /// Last input event: the screen goes off after the configured timeout.
    last_input: Instant,
    /// The screen is off; the backlight level to bring back.
    blanked: Option<f32>,
    /// Nothing has played since then, with the screen off for sleep.
    quiet_since: Option<Instant>,
    sleep: Option<crate::sleepd::Sleep>,
}

impl OutputHandler for App {}

pub fn run(
    session: LibSeatSession,
    notifier: LibSeatSessionNotifier,
    display: Display<App>,
    listener: ListeningSocket,
    control: Option<Control>,
    log: Option<crate::sesslog::Log>,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut event_loop: EventLoop<TtyState> = EventLoop::try_new()?;
    let handle = event_loop.handle();

    let udev = UdevBackend::new(session.seat())?;

    // Input. `LibinputSessionInterface` keeps libinput's device fds valid
    // across VT switches, which FDs opened by hand would not.
    let mut libinput_context =
        smithay::reexports::input::Libinput::new_with_udev::<
            LibinputSessionInterface<LibSeatSession>,
        >(session.clone().into());
    libinput_context
        .udev_assign_seat(&session.seat())
        .map_err(|_| "cannot assign the seat to libinput")?;

    let xloop: EventLoop<'static, App> = EventLoop::try_new()?;
    let xloop_fd = std::os::fd::AsFd::as_fd(&xloop).try_clone_to_owned()?;
    let mut state = TtyState {
        app: App::new(&display.handle()),
        xloop,
        libinput: libinput_context.clone(),
        paused: false,
        session,
        handle: handle.clone(),
        control,
        listener,
        display,
        devices: HashMap::new(),
        input_devices: Vec::new(),
        applied_input: None,
        pointer: (0.0, 0.0),
        start: Instant::now(),
        clock: FrameClock::new(),
        media: crate::session::MediaWatcher::new(),
        running: true,
        last_render: None,
        input_dirty: true,
        frame_cb_due: false,
        last_frame_cb: Instant::now(),
        last_tick: Instant::now() - MIN_TICK,
        applied_output: None,
        applied_gamma: None,
        last_input: Instant::now(),
        blanked: None,
        quiet_since: None,
        sleep: None,
    };
    let login = leafy_core::login::on();
    crate::session::on_hardware();
    // Glitter: a chime when the session comes up (System sounds settings).
    state.app.shell.sfx("startup");
    if !login {
        crate::session::announce(&[]);
    }
    // The programs the user starts with the session.
    for e in leafy_core::autostart::entries().into_iter().filter(|e| e.on && !login) {
        if let Err(err) = leafy_core::proc::spawn_detached(&e.exec) {
            eprintln!("leafyui: autostart `{}`: {err}", e.id);
        }
    }
    if !login {
        state.app.shell.restore_session();
        // The network needs a moment, and so does the desktop.
        state.app.shell.update_at = Some(leafy_core::clock::now_ms() + 45_000);
    }
    // The seat needs a keyboard and a pointer, or no client ever gets input.
    state.app.init_seat();
    state.app.xw.handle = Some(state.xloop.handle());
    handle.insert_source(Generic::new(xloop_fd, Interest::READ, PollMode::Level), |_, _, state: &mut TtyState| {
        let TtyState { xloop, app, .. } = state;
        let _ = xloop.dispatch(Some(Duration::ZERO), app);
        Ok(PostAction::Continue)
    })?;
    state.app.sync_xwayland();

    // A snapshot first: on a normal machine the GPU already exists, so no
    // udev hotplug event is coming to tell us about it.
    for (device_id, path) in udev.device_list() {
        if let Err(err) = state.add_device(device_id, path) {
            eprintln!("leafyui: cannot use {}: {err}", path.display());
        }
    }

    state.first_scale();

    handle.insert_source(udev, |event, _, state: &mut TtyState| match event {
        UdevEvent::Added { device_id, path } => {
            let _ = state.add_device(device_id, &path);
        }
        UdevEvent::Changed { device_id } => {
            state.rescan_outputs(device_id);
        }
        UdevEvent::Removed { device_id } => {
            state.devices.remove(&device_id);
        }
    })?;

    let libinput = LibinputInputBackend::new(libinput_context);
    handle.insert_source(libinput, |event, _, state: &mut TtyState| {
        state.input(event);
    })?;

    // Another VT took the seat (Ctrl+Alt+Fn, a second session) or gave it
    // back. The notifier used to be dropped unregistered, so a VT switch
    // left LeafyUI drawing into a device it no longer owned and the screen
    // stayed black on return.
    handle.insert_source(notifier, |event, _, state: &mut TtyState| {
        state.session_event(event);
    })?;

    // Client sockets wake the loop directly. The loop used to poll them from
    // an 8 ms timer: 125 wake-ups a second on an idle desktop, and up to 8 ms
    // added to every request.
    use std::os::fd::AsFd;
    let wayland_fd = state.display.backend().poll_fd().try_clone_to_owned()?;
    handle.insert_source(
        Generic::new(wayland_fd, Interest::READ, PollMode::Level),
        |_, _, state: &mut TtyState| {
            state.serve_clients();
            Ok(PostAction::Continue)
        },
    )?;
    let listener_fd = state.listener.as_fd().try_clone_to_owned()?;
    handle.insert_source(
        Generic::new(listener_fd, Interest::READ, PollMode::Level),
        |_, _, state: &mut TtyState| {
            state.accept_clients();
            Ok(PostAction::Continue)
        },
    )?;
    if let Some(control) = &state.control {
        let control_fd = control.listener_fd().try_clone_to_owned()?;
        handle.insert_source(
            Generic::new(control_fd, Interest::READ, PollMode::Level),
            |_, _, state: &mut TtyState| {
                state.poll_control();
                Ok(PostAction::Continue)
            },
        )?;
    }

    // Notifications arrive on their own thread; the ping wakes this loop so
    // the card shows at once instead of on the next idle tick.
    let (ping, ping_source) = smithay::reexports::calloop::ping::make_ping()?;
    handle.insert_source(ping_source, |_, _, state: &mut TtyState| {
        state.input_dirty = true;
    })?;
    let tray_ping = ping.clone();
    let polkit_ping = ping.clone();
    let pad_ping = ping.clone();
    let sleep_ping = ping.clone();
    state.sleep = crate::sleepd::Sleep::start(move || sleep_ping.ping());
    if !login {
        leafy_browser::allow();
        leafy_core::fx::allow();
        // A game stopped by a session that died goes on.
        leafy_shell::freeze::thaw();
        state.app.pad.waker = Some(std::sync::Arc::new(move || pad_ping.ping()));
        state.app.notifyd = crate::notifyd::Daemon::start(Box::new(move || ping.ping()));
        state.app.tray = crate::tray::Host::start(std::sync::Arc::new(move || tray_ping.ping()));
        state.app.polkit = crate::polkitd::Agent::start(&mut state.app.shell, std::sync::Arc::new(move || polkit_ping.ping()));
    }

    // Slow frames are worth a line in the log, but not a thousand.
    let mut slow_left = 40;
    let mut log_checked = Instant::now();
    while state.running {
        let timeout = state.next_wakeup(Instant::now());
        event_loop.dispatch(Some(timeout), &mut state)?;
        if !state.running {
            break;
        }
        if state.last_tick.elapsed() >= MIN_TICK {
            let began = Instant::now();
            state.tick();
            let took = began.elapsed();
            if slow_left > 0 && took > Duration::from_millis(60) {
                slow_left -= 1;
                eprintln!("leafyui: {} s: a frame took {} ms", state.start.elapsed().as_secs(), took.as_millis());
            }
            if log_checked.elapsed() > Duration::from_secs(60) {
                log_checked = Instant::now();
                if let Some(log) = &log {
                    log.trim();
                }
            }
        }
    }
    Ok(())
}

impl TtyState {
    fn add_device(
        &mut self,
        device_id: u64,
        path: &std::path::Path,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let fd = self.session.open(
            path,
            OFlags::RDWR | OFlags::CLOEXEC | OFlags::NOCTTY | OFlags::NONBLOCK,
        )?;
        let fd = DrmDeviceFd::new(DeviceFd::from(fd));
        let (mut drm, notifier) = DrmDevice::new(fd.clone(), true)?;

        // Vblanks are what return scanout buffers to the swapchain. Without
        // this the third frame would starve and the screen would freeze.
        self.handle.insert_source(notifier, move |event, _, state: &mut TtyState| {
            if let DrmEvent::VBlank(crtc) = event {
                state.frame_submitted(device_id, crtc);
            }
        })?;

        let gbm = GbmDevice::new(fd)?;
        let renderer = unsafe {
            let display = EGLDisplay::new(gbm.clone())?;
            let context = EGLContext::new(&display)?;
            // No fence after every picture drawn: each one sent the GPU its
            // work so far (a quarter of the time spent here), and with one
            // context nobody waits for them. Frames keep theirs.
            let mut can = GlesRenderer::supported_capabilities(&context)?;
            if !context.is_shared() {
                can.retain(|c| *c != smithay::backend::renderer::gles::Capability::Fencing);
            }
            GlesRenderer::with_capabilities(context, can)?
        };

        // GPU buffers from clients, announced with this device's render node
        // so Mesa in the apps picks the same GPU.
        let render_node = smithay::backend::drm::DrmNode::from_dev_id(device_id)
            .ok()
            .and_then(|n| n.node_with_type(smithay::backend::drm::NodeType::Render).and_then(Result::ok))
            .map(|n| n.dev_id());
        self.app.init_dmabuf(&renderer, render_node);

        let render_formats = renderer
            .egl_context()
            .display()
            .dmabuf_render_formats()
            .iter()
            .copied()
            .collect::<Vec<_>>();

        let resources = drm.resource_handles()?;
        let has_builtin = connected_names(&drm, &resources, false).iter().any(|n| leafy_core::output::is_builtin(n))
            || self.devices.values().flat_map(|d| d.outputs.iter()).any(|o| leafy_core::output::is_builtin(&o.name));
        let mut used_crtcs: Vec<crtc::Handle> = Vec::new();
        let mut outputs = Vec::new();
        for connector_handle in resources.connectors() {
            if let Some(out) = open_output(
                &mut drm,
                &gbm,
                &render_formats,
                &resources,
                *connector_handle,
                &mut used_crtcs,
                &self.app.shell.config.output,
                has_builtin,
                &self.display.handle(),
                false,
            ) {
                outputs.push(out);
            }
        }

        if outputs.is_empty() {
            // Keep the fd alive until here: closing it releases DRM master,
            // which is the right thing when no connector is usable yet.
            return Err("no connected display".into());
        }

        self.devices.insert(
            device_id,
            Device {
                drm,
                gbm,
                renderer,
                wallpaper: None,
                wall_fx: Default::default(),
                desk_layer: Default::default(),
                wall_look: Default::default(),
                gpu_shell: None,
                lens: Default::default(),
                gpu_shell_failed: false,
                window_glass: None,
                window_glass_failed: false,
                clip_program: None,
                clip_failed: false,
                shadow_program: None,
                shadow_failed: false,
                thumb_programs: None,
                thumb_programs_failed: false,
                outputs,
            },
        );

        // Lay the shell out for every output, not just the first one.
        self.place_outputs();
        self.layout_all_outputs();
        self.render_all();
        Ok(())
    }

    /// Give every screen its rotation, scale and place in the desktop, and
    /// tell the clients (wl_output).
    fn place_outputs(&mut self) {
        let settings = self.app.shell.config.output.clone();
        let has_builtin = self.devices.values().flat_map(|d| d.outputs.iter()).any(|o| leafy_core::output::is_builtin(&o.name));
        let mut screens = Vec::new();
        for device in self.devices.values_mut() {
            for out in &mut device.outputs {
                let plan = settings.plan(&out.name, has_builtin);
                out.rotation = plan.rotation;
                out.scale = plan.scale.max(0.5);
                screens.push((out.name.clone(), leafy_core::output::logical_size(out.size, out.rotation, out.scale)));
            }
        }
        let places = leafy_core::output::arrange(&screens, &settings);
        for device in self.devices.values_mut() {
            for out in &mut device.outputs {
                let Some(i) = screens.iter().position(|(n, _)| n == &out.name) else { continue };
                out.origin = places[i];
                out._output.change_current_state(
                    None,
                    Some(crate::smithay_transform(out.rotation)),
                    Some(smithay_scale(out.scale)),
                    Some(Point::from(out.origin)),
                );
            }
        }
    }

    /// Where the screen `name` sits in the desktop.
    fn output_origin(&self, name: &str) -> (i32, i32) {
        self.devices
            .values()
            .flat_map(|d| d.outputs.iter())
            .find(|o| o.name == name)
            .map(|o| o.origin)
            .unwrap_or((0, 0))
    }

    /// Every screen's rectangle in the desktop, logical pixels.
    fn output_rects(&self) -> Vec<(String, LeafyRect)> {
        self.devices
            .values()
            .flat_map(|d| d.outputs.iter())
            .map(|o| {
                let (w, h) = self.logical_size(o);
                (o.name.clone(), LeafyRect::new(o.origin.0 as f32, o.origin.1 as f32, w as f32, h as f32))
            })
            .collect()
    }

    /// Logical (post-scale, post-rotation) size of one output.
    fn logical_size(&self, out: &OutputSurface) -> (i32, i32) {
        leafy_core::output::logical_size(out.size, out.rotation, out.scale)
    }

    /// Layout bars for every connected output, keyed by connector name.
    /// Settings or the accelerometer changed rotation, scale or mode: set
    /// the outputs up again and lay the shell out for the new size.
    /// The first start on this screen: a size that suits how dense it is.
    /// Afterwards it is what the settings say.
    fn first_scale(&mut self) {
        if self.app.shell.config.output.scale_chosen {
            return;
        }
        let found = self
            .devices
            .values()
            .flat_map(|d| d.outputs.iter())
            .map(|o| (leafy_core::output::is_builtin(&o.name), o.size, o._output.physical_properties().size))
            .max_by_key(|o| o.0);
        let Some((builtin, px, mm)) = found else { return };
        let scale = leafy_core::output::fitting_scale(px, (mm.w, mm.h), builtin);
        // Values already used by the outputs, then the change.
        self.apply_output_config();
        let out = &mut self.app.shell.config.output;
        out.scale_chosen = true;
        if out.scale == 1.0 {
            out.scale = scale;
        }
        if !leafy_core::login::on() {
            crate::session::save_config(&self.app.shell.config);
        }
        self.apply_output_config();
    }

    fn apply_output_config(&mut self) {
        let cfg = self.app.shell.config.output.clone();
        let key = (cfg.rotation, cfg.scale.to_bits(), cfg.mode.clone(), cfg.monitors.clone());
        if self.applied_output.as_ref() == Some(&key) {
            return;
        }
        let first = self.applied_output.is_none();
        self.applied_output = Some(key);
        if first || self.paused || self.devices.is_empty() {
            // Startup already used these values.
            return;
        }
        let has_builtin = self.devices.values().flat_map(|d| d.outputs.iter()).any(|o| leafy_core::output::is_builtin(&o.name));
        for device in self.devices.values_mut() {
            for out in &mut device.outputs {
                let plan = cfg.plan(&out.name, has_builtin);
                let want = plan
                    .mode
                    .as_deref()
                    .and_then(|w| out.modes.iter().find(|m| mode_name(m) == w).copied())
                    .unwrap_or(out.preferred);
                let (mw, mh) = want.size();
                if (mw as i32, mh as i32) != out.size || out.surface.current_mode() != want {
                    match out.surface.use_mode(want) {
                        Ok(()) => {
                            out.size = (mw as i32, mh as i32);
                            let m = Mode::from(want);
                            out._output.add_mode(m);
                            out._output.change_current_state(Some(m), None, None, None);
                        }
                        Err(err) => eprintln!("leafyui: cannot switch {} to {}: {err}", out.name, mode_name(&want)),
                    }
                }
                out.blur = None;
                out.blur_key = None;
                out.pic = Default::default();
            }
        }
        self.place_outputs();
        // Shell buffers are sized per output: start them again.
        self.app.overlays.clear();
        self.layout_all_outputs();
        self.input_dirty = true;
        self.last_render = None;
    }

    /// Night light: warm the CRTC gamma tables (on, or inside the schedule).
    fn apply_night_light(&mut self) {
        if self.paused {
            return;
        }
        let o = &self.app.shell.config.output;
        let hour = leafy_shell::datetime::DateTime::now().hour as u8;
        let want = o.night_active(hour).then(|| o.night_kelvin().round() as u32);
        if self.applied_gamma == Some(want) {
            return;
        }
        self.applied_gamma = Some(want);
        let mult = want.map(|k| leafy_core::output::kelvin_rgb(k as f32)).unwrap_or([1.0; 3]);
        for device in self.devices.values() {
            for out in &device.outputs {
                let len = device.drm.get_crtc(out.crtc).map(|c| c.gamma_length() as usize).unwrap_or(0);
                if len < 2 {
                    continue;
                }
                let [r, g, b] = leafy_core::output::gamma_ramp(len, mult);
                if let Err(err) = device.drm.set_gamma(out.crtc, &r, &g, &b) {
                    eprintln!("leafyui: night light on {}: {err}", out.name);
                }
            }
        }
    }

    /// Screen timeout: backlight off after `[output] screen_off` seconds
    /// without input, unless something is playing.
    fn screen_timeout(&mut self, now: Instant) {
        let unattended = now.saturating_duration_since(self.last_input) > Duration::from_secs(60);
        if unattended && !std::mem::replace(&mut self.app.shell.unattended, unattended) {
            // A good moment to hand back memory that was freed meanwhile.
            leafy_core::mem::trim();
        }
        self.app.shell.unattended = unattended;
        let asked = std::mem::take(&mut self.app.shell.sleep_asked) && self.blanked.is_none() && !self.paused;
        if asked {
            return self.blank_screen();
        }
        let after = self.app.shell.screen_off_after();
        if self.blanked.is_some() {
            // Put to sleep while something played: sleep a minute after it
            // ends (a pause between songs is not the end).
            if self.app.shell.sleep_after && !self.app.shell.media.playing {
                if now.saturating_duration_since(*self.quiet_since.get_or_insert(now)) > Duration::from_secs(60) {
                    self.app.shell.sleep_after = false;
                    self.quiet_since = None;
                    self.app.shell.pending_actions.push(leafy_shell::Action::Spawn(leafy_shell::power::PowerAction::Suspend.command().to_string()));
                }
            } else {
                self.quiet_since = None;
            }
            return;
        }
        // A film in full screen keeps the screen on; music alone does not.
        let film = self.app.shell.media.playing && self.app.shell.wm.windows().iter().any(|w| w.fullscreen && !w.minimized);
        if after == 0 || self.paused || film {
            return;
        }
        // A video or a game on screen asked to keep it on (idle-inhibit).
        if self.app.shell.config.output.awake || self.app.idle_inhibited() {
            self.last_input = now;
            return;
        }
        if now.saturating_duration_since(self.last_input) < Duration::from_secs(after as u64) {
            return;
        }
        if self.app.shell.config.lock.on_blank {
            self.app.shell.lock.lock();
        }
        self.blank_screen();
    }

    /// Going to sleep, and the lid while something plays.
    fn sleep_events(&mut self) {
        let one = self.output_rects().len() == 1;
        let shell = &self.app.shell;
        let hold = shell.config.lock.play_on && one && (shell.media.playing || shell.sleep_after);
        let Some(sleep) = &mut self.sleep else { return };
        sleep.hold_lid(hold);
        if sleep.going() {
            self.app.shell.lock.lock();
            self.input_dirty = true;
        }
    }

    fn blank_screen(&mut self) {
        let level = leafy_shell::display::backlight_level().unwrap_or(1.0);
        // One black frame, then the backlight goes off and drawing stops.
        self.app.shell.screen_off = true;
        let _ = self.render_all();
        leafy_shell::display::set_backlight_level(0.0);
        self.blanked = Some(level);
    }

    fn wake_screen(&mut self) {
        if let Some(level) = self.blanked.take() {
            leafy_shell::display::set_backlight_level(level.max(0.02));
        }
        self.app.shell.screen_off = false;
        self.app.shell.sleep_after = false;
        self.last_render = None;
        self.input_dirty = true;
    }

    fn layout_all_outputs(&mut self) {
        let rects = self.output_rects();
        let names: Vec<String> = rects.iter().map(|(n, _)| n.clone()).collect();
        self.app.shell.retain_outputs(&names);
        self.app.overlays.retain(|name, _| names.contains(name));
        for (name, rect) in rects {
            self.app.shell.layout(&name, rect);
        }
    }

    fn session_event(&mut self, event: SessionEvent) {
        match event {
            SessionEvent::PauseSession => {
                self.paused = true;
                self.libinput.suspend();
                for device in self.devices.values_mut() {
                    device.drm.pause();
                    // The flip in flight will never be reported.
                    for out in &mut device.outputs {
                        out.pending = None;
                    }
                }
                // Keys held during the switch never send their release here.
                self.app.suppressed_keys.clear();
            }
            SessionEvent::ActivateSession => {
                if self.libinput.resume().is_err() {
                    eprintln!("leafyui: cannot resume input devices after a VT switch");
                }
                for device in self.devices.values_mut() {
                    if let Err(err) = device.drm.activate(false) {
                        eprintln!("leafyui: cannot take the display back: {err}");
                    }
                    for out in &mut device.outputs {
                        // The console changed the CRTC while we were away:
                        // commit a full state with fresh buffers.
                        if let Err(err) = out.surface.surface().reset_state() {
                            eprintln!("leafyui: cannot reset {}: {err}", out.name);
                        }
                        out.surface.reset_buffers();
                        out.pending = None;
                    }
                }
                self.paused = false;
                self.input_dirty = true;
                self.last_render = None;
                // The console reset the gamma tables.
                self.applied_gamma = None;
            }
        }
    }

    fn frame_submitted(&mut self, device_id: u64, crtc: crtc::Handle) {
        if let Some(device) = self.devices.get_mut(&device_id) {
            if let Some(out) = device.outputs.iter_mut().find(|o| o.crtc == crtc) {
                let _ = out.surface.frame_submitted();
                out.pending = None;
                self.frame_cb_due = true;
            }
        }
    }

    /// A monitor was plugged in or pulled out: open the new one, drop the
    /// one that is gone, and lay the desktop out again.
    fn rescan_outputs(&mut self, device_id: u64) {
        if self.paused {
            return;
        }
        let dh = self.display.handle();
        let settings = self.app.shell.config.output.clone();
        let others_builtin = self
            .devices
            .iter()
            .filter(|(id, _)| **id != device_id)
            .flat_map(|(_, d)| d.outputs.iter())
            .any(|o| leafy_core::output::is_builtin(&o.name));
        let Some(device) = self.devices.get_mut(&device_id) else { return };
        let Ok(resources) = device.drm.resource_handles() else { return };
        let connected = connected_names(&device.drm, &resources, true);
        let before: Vec<String> = device.outputs.iter().map(|o| o.name.clone()).collect();
        device.outputs.retain(|o| {
            let keep = connected.contains(&o.name);
            if !keep {
                eprintln!("leafyui: {} disconnected", o.name);
                dh.remove_global::<App>(o.global.clone());
            }
            keep
        });
        let has_builtin = others_builtin || connected.iter().any(|n| leafy_core::output::is_builtin(n));
        let render_formats: Vec<_> = device.renderer.egl_context().display().dmabuf_render_formats().iter().copied().collect();
        let mut used: Vec<crtc::Handle> = device.outputs.iter().map(|o| o.crtc).collect();
        let known: Vec<String> = device.outputs.iter().map(|o| o.name.clone()).collect();
        for handle in resources.connectors() {
            let Ok(info) = device.drm.get_connector(*handle, false) else { continue };
            let name = format!("{}-{}", connector_interface(&info), info.interface_id());
            if known.contains(&name) {
                continue;
            }
            if let Some(out) = open_output(
                &mut device.drm,
                &device.gbm,
                &render_formats,
                &resources,
                *handle,
                &mut used,
                &settings,
                has_builtin,
                &dh,
                false,
            ) {
                eprintln!("leafyui: {} connected", out.name);
                device.outputs.push(out);
            }
        }
        let after: Vec<String> = device.outputs.iter().map(|o| o.name.clone()).collect();
        if after != before {
            self.place_outputs();
            self.layout_all_outputs();
            self.clamp_pointer();
            self.input_dirty = true;
            self.last_render = None;
        }
    }

    fn input(&mut self, event: smithay::backend::input::InputEvent<LibinputInputBackend>) {
        use smithay::backend::input::{
            AbsolutePositionEvent, InputEvent, KeyboardKeyEvent, PointerButtonEvent,
            PointerMotionEvent,
        };
        if let InputEvent::SwitchToggle { event } = &event {
            use smithay::backend::input::{Switch, SwitchState, SwitchToggleEvent};
            if SwitchToggleEvent::switch(event) == Some(Switch::Lid) && SwitchToggleEvent::state(event) == SwitchState::On {
                // logind handles the lid, unless we hold it for the music.
                if self.sleep.as_ref().is_some_and(|s| s.holds_lid()) && self.blanked.is_none() {
                    self.app.shell.lock.lock();
                    self.app.shell.sleep_after = true;
                    self.blank_screen();
                }
                return;
            }
        }
        // Any device event can change what's on screen (clicks, keys, pen
        // buttons don't all go through motion()); mark dirty so the idle
        // gate repaints on the next tick instead of waiting out the 250 ms.
        self.input_dirty = true;
        self.last_input = Instant::now();
        if self.blanked.is_some() {
            self.wake_screen();
        }
        // Which device: the on-screen keyboard comes up for a finger, the
        // pen or the pad, not for the mouse; typing on a real keyboard puts
        // it away (Android).
        {
            use smithay::backend::input::Event as _;
            use crate::InputKind;
            let kind = match &event {
                InputEvent::Keyboard { event } => {
                    let device = event.device();
                    if InputKind::of_pointer(device.name()) == InputKind::Pad {
                        Some(InputKind::Pad)
                    } else {
                        let code = event.key_code().raw().saturating_sub(8);
                        let typing = (1..=88).contains(&code);
                        if typing && event.state() == smithay::backend::input::KeyState::Pressed && self.app.shell.osk.open {
                            self.app.shell.osk_hide();
                        }
                        typing.then_some(InputKind::Keyboard)
                    }
                }
                InputEvent::PointerMotion { event } => Some(InputKind::of_pointer(event.device().name())),
                InputEvent::PointerMotionAbsolute { event } => Some(InputKind::of_pointer(event.device().name())),
                InputEvent::PointerButton { event } => Some(InputKind::of_pointer(event.device().name())),
                InputEvent::PointerAxis { event } => Some(InputKind::of_pointer(event.device().name())),
                InputEvent::TabletToolAxis { .. }
                | InputEvent::TabletToolTip { .. }
                | InputEvent::TabletToolProximity { .. }
                | InputEvent::TabletToolButton { .. } => Some(InputKind::Pen),
                _ => None,
            };
            if let Some(kind) = kind {
                self.app.last_input = kind;
                // Fingers and pens get wider window edges to resize from.
                self.app.shell.decor.coarse = matches!(kind, InputKind::Touch | InputKind::Pen);
            }
            // `tapped_at` is set where a press reaches an app
            // (`pointer_button`, `touch_down`, `pen_tip`), not for shell UI.
        }
        match event {
            InputEvent::Keyboard { event } => {
                let time = self.start.elapsed().as_millis() as u32;
                if let Some(action) = self.app.keyboard_input(event.key_code(), event.state(), time) {
                    if !self.app.handle_action(action) {
                        self.running = false;
                    }
                }
            }
            InputEvent::PointerMotion { event } => {
                self.pointer.0 += event.delta_x();
                self.pointer.1 += event.delta_y();
                self.clamp_pointer();
                self.motion();
            }
            InputEvent::PointerMotionAbsolute { event } => {
                // (The plain position is in millimetres of the device.)
                if let Some((x, y)) = self.panel_point(|size| event.position_transformed(size)) {
                    self.pointer = (x, y);
                    self.clamp_pointer();
                    self.motion();
                }
            }
            // Surface Pen (and any Wacom-style stylus): libinput sends tablet
            // tool events, not pointer motion. Apps that take tablet events
            // get pressure and tilt, the shell and every other app get a
            // mouse (`pen.rs`). The digitizer is the built-in panel, so a
            // turned screen turns the pen's point too (like touch).
            InputEvent::DeviceAdded { mut device } => {
                use smithay::backend::input::{Device, DeviceCapability};
                if Device::has_capability(&device, DeviceCapability::TabletTool) {
                    self.app.pen_tablet_added(smithay::wayland::tablet_manager::TabletDescriptor::from(&device));
                }
                configure_libinput(&mut device, &self.app.shell.config.input);
                self.input_devices.push(device);
            }
            InputEvent::DeviceRemoved { device } => {
                use smithay::backend::input::{Device, DeviceCapability};
                if Device::has_capability(&device, DeviceCapability::TabletTool) {
                    self.app.pen_tablet_removed(&smithay::wayland::tablet_manager::TabletDescriptor::from(&device));
                }
                self.input_devices.retain(|d| d != &device);
            }
            InputEvent::TabletToolAxis { event } => {
                use smithay::backend::input::{Event as _, TabletToolEvent};
                if let Some((x, y)) = self.panel_point(|size| event.position_transformed(size)) {
                    let axes = crate::pen::PenAxes {
                        pressure: event.pressure_has_changed().then(|| event.pressure()),
                        distance: event.distance_has_changed().then(|| event.distance()),
                        tilt: event.tilt_has_changed().then(|| event.tilt()),
                        rotation: event.rotation_has_changed().then(|| event.rotation()),
                        slider: event.slider_has_changed().then(|| event.slider_position()),
                        wheel: event.wheel_has_changed().then(|| (event.wheel_delta(), event.wheel_delta_discrete())),
                    };
                    let tablet = smithay::wayland::tablet_manager::TabletDescriptor::from(&event.device());
                    self.pen_moved(tablet, event.tool(), x, y, axes);
                }
            }
            InputEvent::TabletToolProximity { event } => {
                use smithay::backend::input::{Event as _, ProximityState, TabletToolEvent, TabletToolProximityEvent};
                if event.state() == ProximityState::In {
                    if let Some((x, y)) = self.panel_point(|size| event.position_transformed(size)) {
                        let axes = crate::pen::PenAxes {
                            pressure: Some(event.pressure()),
                            distance: Some(event.distance()),
                            tilt: Some(event.tilt()),
                            ..Default::default()
                        };
                        let tablet = smithay::wayland::tablet_manager::TabletDescriptor::from(&event.device());
                        self.pen_moved(tablet, event.tool(), x, y, axes);
                    }
                } else {
                    let time = self.start.elapsed().as_millis() as u32;
                    self.app.pen_away(time);
                }
            }
            InputEvent::TabletToolTip { event } => {
                use smithay::backend::input::{TabletToolTipEvent, TabletToolTipState};
                if let Some((x, y)) = self.panel_point(|size| smithay::backend::input::AbsolutePositionEvent::position_transformed(&event, size)) {
                    self.pointer = (x, y);
                }
                let (x, y) = self.pointer;
                let time = self.start.elapsed().as_millis() as u32;
                let down = TabletToolTipEvent::tip_state(&event) == TabletToolTipState::Down;
                if down {
                    // How hard it came down is told here and not again until
                    // it changes: a stroke would begin (or stay) thin.
                    use smithay::backend::input::{Event as _, TabletToolEvent};
                    let axes = crate::pen::PenAxes { pressure: Some(event.pressure()), ..Default::default() };
                    let tablet = smithay::wayland::tablet_manager::TabletDescriptor::from(&event.device());
                    self.pen_moved(tablet, event.tool(), x, y, axes);
                }
                if let Some(action) = self.app.pen_tip(x, y, down, time) {
                    if !self.app.handle_action(action) {
                        self.running = false;
                    }
                }
                self.input_dirty = true;
            }
            InputEvent::TabletToolButton { event } => {
                use smithay::backend::input::TabletToolButtonEvent;
                let (x, y) = self.pointer;
                let time = self.start.elapsed().as_millis() as u32;
                let pressed = TabletToolButtonEvent::button_state(&event) == smithay::backend::input::ButtonState::Pressed;
                if let Some(action) = self.app.pen_button(x, y, TabletToolButtonEvent::button(&event), pressed, time) {
                    if !self.app.handle_action(action) {
                        self.running = false;
                    }
                }
                self.input_dirty = true;
            }
            InputEvent::PointerButton { event } => {
                let pressed = event.state() == smithay::backend::input::ButtonState::Pressed;
                self.button(event.button_code(), pressed);
            }
            // Touchscreen: the shell takes the first finger as a mouse, apps
            // get wl_touch (`App::touch_down`).
            InputEvent::TouchDown { event } => {
                use smithay::backend::input::TouchEvent;
                if let Some((x, y)) = self.touch_point(&event) {
                    let time = self.start.elapsed().as_millis() as u32;
                    if let Some(action) = self.app.touch_down(event.slot(), x, y, time) {
                        if !self.app.handle_action(action) {
                            self.running = false;
                        }
                    }
                }
            }
            InputEvent::TouchMotion { event } => {
                use smithay::backend::input::TouchEvent;
                if let Some((x, y)) = self.touch_point(&event) {
                    let time = self.start.elapsed().as_millis() as u32;
                    self.app.touch_motion(event.slot(), x, y, time);
                }
            }
            InputEvent::TouchUp { event } => {
                use smithay::backend::input::TouchEvent;
                let time = self.start.elapsed().as_millis() as u32;
                self.app.touch_up(event.slot(), time);
            }
            InputEvent::TouchFrame { .. } => self.app.touch_frame(),
            InputEvent::TouchCancel { .. } => self.app.touch_cancel(),
            // Mouse wheel / touchpad scroll. Over shell UI the shell uses it
            // (top-bar widgets, overlays swallow it); anywhere else it goes to
            // the client under the pointer. Nothing handled axis events before.
            InputEvent::PointerAxis { event } => {
                let (x, y) = (self.pointer.0 as f32, self.pointer.1 as f32);
                if self.app.shell.captures_pointer(x, y) {
                    let notches = crate::axis_notches(&event);
                    if notches != 0.0 {
                        self.app.shell.scroll(x, y, notches);
                    }
                } else {
                    crate::forward_axis(&mut self.app, &event, self.start.elapsed().as_millis() as u32);
                }
            }
            InputEvent::GestureSwipeBegin { event } if smithay::backend::input::GestureBeginEvent::fingers(&event) >= 3 => self.app.shell.swipe_begin(),
            InputEvent::GestureSwipeUpdate { event } => {
                use smithay::backend::input::GestureSwipeUpdateEvent;
                self.app.shell.swipe_move(event.delta_x() as f32, event.delta_y() as f32);
                self.input_dirty = true;
            }
            InputEvent::GestureSwipeEnd { .. } => {
                self.app.shell.swipe_end();
                self.input_dirty = true;
            }
            _ => {}
        }
    }

    /// Where a touch lands in global logical pixels. The touchscreen belongs
    /// to the built-in panel (eDP), and libinput reports it in the panel's
    /// own orientation, so a rotated output rotates the point too.
    fn touch_point<E: smithay::backend::input::AbsolutePositionEvent<LibinputInputBackend>>(&self, event: &E) -> Option<(f64, f64)> {
        self.panel_point(|size| event.position_transformed(size))
    }

    /// A point on the built-in panel's digitizer (touch or pen) in global
    /// logical pixels: `position` maps the device onto a size in the panel's
    /// own orientation; the output's rotation and position do the rest.
    fn panel_point(
        &self,
        position: impl FnOnce(smithay::utils::Size<i32, smithay::utils::Logical>) -> smithay::utils::Point<f64, smithay::utils::Logical>,
    ) -> Option<(f64, f64)> {
        let out = self
            .devices
            .values()
            .flat_map(|d| d.outputs.iter())
            .min_by_key(|o| !o.name.starts_with("eDP") as u8)?;
        let (lw, lh) = self.logical_size(out);
        let (ox, oy) = self.output_origin(&out.name);
        let transform = crate::smithay_transform(self.app.shell.config.output.rotation);
        let size = transform.invert().transform_size(smithay::utils::Size::<i32, smithay::utils::Logical>::from((lw, lh)));
        let p = position(size);
        let p = transform.transform_point_in(p, &size.to_f64());
        Some((ox as f64 + p.x.clamp(0.0, (lw - 1) as f64), oy as f64 + p.y.clamp(0.0, (lh - 1) as f64)))
    }

    /// The pen moved (or came into range) over the panel.
    fn pen_moved(
        &mut self,
        tablet: smithay::wayland::tablet_manager::TabletDescriptor,
        tool: smithay::backend::input::TabletToolDescriptor,
        x: f64,
        y: f64,
        axes: crate::pen::PenAxes,
    ) {
        self.pointer = (x, y);
        self.clamp_pointer();
        self.input_dirty = true;
        let time = self.start.elapsed().as_millis() as u32;
        let (x, y) = self.pointer;
        self.app.pen_motion(tablet, tool, x, y, axes, time);
        self.app.sync_keyboard_focus();
    }

    /// Keep the pointer on a screen: moving off one edge where no screen
    /// continues stops at that edge, like every desktop.
    fn clamp_pointer(&mut self) {
        let rects = self.output_rects();
        if let Some(p) = clamp_to_screens(self.pointer, &rects) {
            self.pointer = p;
        }
    }

    fn motion(&mut self) {
        let (x, y) = self.pointer;
        // A mouse or pen moved: show the cursor again after touch input.
        self.app.touching = false;
        self.input_dirty = true;
        self.app.pointer_motion(x, y, self.start.elapsed().as_millis() as u32);
        self.app.sync_keyboard_focus();
    }

    /// A pointer button (mouse, pen tip or pen button) at the pointer position.
    fn button(&mut self, code: u32, pressed: bool) {
        let (x, y) = self.pointer;
        let time = self.start.elapsed().as_millis() as u32;
        if let Some(action) = self.app.pointer_button(x, y, code, pressed, time) {
            if !self.app.handle_action(action) {
                self.running = false;
            }
        }
    }

    /// How long the loop may sleep before the next shell tick. Input, client
    /// requests, IPC and vblanks wake it earlier on their own.
    fn next_wakeup(&self, now: Instant) -> Duration {
        let since_tick = now.duration_since(self.last_tick);
        let busy = self.app.shell.is_animating()
            || self.input_dirty
            || self.app.client_dirty
            || self.frame_cb_due
            || !self.app.shell.pending_actions.is_empty()
            || self.app.pending_vt.is_some()
            || self.app.wheel.is_some();
        let wait = if self.paused {
            IDLE_TICK
        } else if busy {
            if self.input_dirty || self.app.client_dirty || self.frame_cb_due {
                MIN_TICK
            } else {
                MAX_FRAME
            }
        } else {
            let since_render = self.last_render.map_or(Duration::ZERO, |t| now.duration_since(t));
            let mut wait = IDLE_TICK.saturating_sub(since_render);
            if let Some(d) = self.app.shell.wallpaper_interval() {
                wait = wait.min(d.saturating_sub(since_render));
            }
            if self.app.glass_waits {
                wait = wait.min((Duration::from_secs(1) / self.app.shell.config.decor.glass_fps.max(1)).saturating_sub(since_render));
            }
            if self.app.shell.is_ambient() {
                let left = leafy_shell::shell::AMBIENT_INTERVAL.saturating_sub(since_render);
                // Past its time: there was nothing new to draw, look again later.
                wait = wait.min(if left.is_zero() { leafy_shell::shell::AMBIENT_INTERVAL } else { left });
            }
            if !self.app.shell.wm.windows().is_empty() {
                wait = wait.min(FRAME_CB_FALLBACK.saturating_sub(now.duration_since(self.last_frame_cb)));
            }
            wait
        };
        let wait = self.app.mouse_keys.deadline().map_or(wait, |d| wait.min(d.saturating_duration_since(now)));
        let wait = self.app.gate.deadline().map_or(wait, |d| wait.min(d.saturating_duration_since(now)));
        let wait = self.app.macros.deadline().map_or(wait, |d| wait.min(d.saturating_duration_since(now)));
        wait.max(MIN_TICK.saturating_sub(since_tick)).max(Duration::from_millis(1))
    }

    fn accept_clients(&mut self) {
        while let Ok(Some(stream)) = self.listener.accept() {
            if let Err(err) = self
                .display
                .handle()
                .insert_client(stream, Arc::new(crate::ClientState::default()))
            {
                eprintln!("leafyui: client refused: {err}");
            }
        }
    }

    /// Right after client requests were read: answer new GPU buffers with the
    /// renderer that will draw them, and tell new surfaces their output and
    /// scale.
    fn after_dispatch(&mut self) {
        if !self.app.protocols.dmabuf_pending.is_empty() {
            match self.devices.values_mut().next() {
                Some(device) => self.app.finish_dmabuf_imports(&mut device.renderer),
                None => self.app.protocols.dmabuf_pending.clear(),
            }
        }
        self.app.outputs.clear();
        self.app
            .outputs
            .extend(self.devices.values().flat_map(|d| d.outputs.iter().map(|o| o._output.clone())));
        self.app.update_surface_outputs();
    }

    /// Read client requests as soon as they arrive.
    fn serve_clients(&mut self) {
        if self.display.dispatch_clients(&mut self.app).is_err() {
            self.running = false;
            return;
        }
        self.after_dispatch();
        self.app.sync_toplevels();
        let _ = self.display.flush_clients();
    }

    fn poll_control(&mut self) {
        if let Some(control) = &self.control {
            let actions = control.poll(&mut self.app.shell);
            if !self.app.handle_actions(actions) {
                self.running = false;
            }
            self.input_dirty = true;
        }
    }

    fn tick(&mut self) {
        self.last_tick = Instant::now();
        if let Some(vt) = self.app.pending_vt.take() {
            if let Err(err) = self.session.change_vt(vt) {
                eprintln!("leafyui: cannot switch to VT {vt}: {err}");
            }
        }
        if self.app.shell.take_relayout() {
            self.layout_all_outputs();
            self.input_dirty = true;
        }
        self.app.sync_keyboard_focus();
        let now = Instant::now();
        let dt = self.clock.tick(now);
        let anim_before = self.app.shell.is_animating();
        // tick() returns whether springs/overlays are still moving (Claude
        // Wm::tick contract: false means "don't draw for animation").
        if let Some(daemon) = &self.app.notifyd {
            if daemon.poll(&mut self.app.shell) {
                self.input_dirty = true;
            }
        }
        if let Some(agent) = &self.app.polkit {
            if agent.poll(&mut self.app.shell) {
                self.input_dirty = true;
            }
        }
        if let Some(tray) = &self.app.tray {
            if tray.poll(&mut self.app.shell) {
                self.input_dirty = true;
            }
        }
        self.app.wheel_step(self.start.elapsed().as_millis() as u32, self.frame_cb_due);
        self.app.gate_step();
        if let Some(p) = self.app.run_macros(self.pointer) {
            self.pointer = p;
            self.clamp_pointer();
            self.input_dirty = true;
        }
        self.app.process_text_input();
        self.app.sync_keyboard_config();
        if self.applied_input.as_ref() != Some(&self.app.shell.config.input) {
            let cfg = self.app.shell.config.input.clone();
            for device in &mut self.input_devices {
                configure_libinput(device, &cfg);
            }
            self.applied_input = Some(cfg);
        }
        let still_moving = self.app.shell.tick(now, dt);
        // Clicks of this tick reach the apps now, not on the next wakeup.
        if let Some(tray) = &self.app.tray {
            if !self.app.shell.tray.requests.is_empty() && tray.poll(&mut self.app.shell) {
                self.input_dirty = true;
            }
        }
        self.apply_output_config();
        self.apply_night_light();
        self.app.shell.login_look(now);
        self.sleep_events();
        self.screen_timeout(now);
        if !self.app.shell.pending_actions.is_empty() {
            let actions = std::mem::take(&mut self.app.shell.pending_actions);
            if !self.app.handle_actions(actions) {
                self.running = false;
            }
        }
        self.media.poll(&mut self.app.shell);
        self.app.sync_xwayland();
        // A screenshot waiting for its frame (or its delay), a client's
        // screencopy: draw. Saved shots pop up in the corner.
        if self.app.screencopy.shot.as_ref().is_some_and(|s| now >= s.at) || !self.app.screencopy.pending.is_empty() {
            self.app.client_dirty = true;
        }
        self.app.finish_screenshots();
        self.app.poll_clipboard();

        // No idle frames (Claude Wm contract): render only while animating,
        // on input/layout, or at 1 Hz for clock minute / battery percent.
        // Input/control above still ran; client dispatch below always runs.
        let animating = anim_before || still_moving || self.app.shell.is_animating();
        // Wallpaper pacing (Claude contract): animated wallpaper drifts at
        // its interval; Solid or fullscreen-covered sleeps.
        let wallpaper_due = self.app.shell
            .wallpaper_interval()
            .is_some_and(|d| self.last_render.is_none_or(|t| now.duration_since(t) >= d));
        let due = self.last_render.is_none_or(|t| now.duration_since(t) >= Duration::from_secs(1))
            || wallpaper_due;
        // Pointer input used to force a full redraw on every event (125 Hz
        // timer): moving the mouse stuttered the whole desktop. Cap
        // input-only frames at 60 fps; animations and explicit changes still
        // render immediately.
        let input_frame = self.input_dirty
            && self
                .last_render
                .is_none_or(|t| now.duration_since(t) >= Duration::from_millis(16));
        // A client committed new content: show it (video, terminal output,
        // games). Before, only input/animation/1 Hz rendered, so client
        // windows updated about once a second while the shell was idle.
        let client_frame = std::mem::take(&mut self.app.client_dirty);
        // Ambient motion (playing track, toast waiting to expire) is drawn at
        // ~30 fps instead of every vblank.
        let ambient_due = self.last_render.is_none_or(|t| now.duration_since(t) >= leafy_shell::shell::AMBIENT_INTERVAL) && self.app.shell.ambient_due();
        let glass_due = self.app.glass_waits && crate::window_glass::due(self.last_render, self.app.shell.config.decor.glass_fps, now);
        if animating || input_frame || due || client_frame || ambient_due || glass_due || self.app.cursor_trail_live || self.app.warps_moving() {
            if self.render_all() {
                // An output still has a flip in flight: try again next tick.
                self.input_dirty = true;
                self.app.client_dirty |= client_frame;
            } else {
                self.last_render = Some(now);
                self.input_dirty = false;
            }
        }

        if self.display.dispatch_clients(&mut self.app).is_err() {
            self.running = false;
            return;
        }
        self.after_dispatch();
        // Sizes and states go out in the same pass as the requests that
        // changed them (a new window, a maximize), not one tick later.
        self.app.sync_toplevels();
        let _ = self.display.flush_clients();
        // Frame callbacks follow the display: clients are told to draw their
        // next frame once per vblank (not every 8 ms tick), with a 100 ms
        // fallback so a client never starves while nothing is scanned out.
        if self.frame_cb_due || now.duration_since(self.last_frame_cb) >= Duration::from_millis(100) {
            self.frame_cb_due = false;
            self.last_frame_cb = now;
            let screen_on = self.blanked.is_none() && !self.paused;
            self.app.send_frame_callbacks(self.start.elapsed().as_millis() as u32, screen_on);
        }
    }

    /// Renders every output that has no flip in flight. Returns `true` when
    /// some output had to be skipped (the caller keeps its dirty flags).
    fn render_all(&mut self) -> bool {
        // On another VT the device is not ours: no DRM calls at all.
        if self.paused {
            return false;
        }
        // Screen off: the last (black) frame stays up, nothing is drawn.
        if self.blanked.is_some() {
            return false;
        }
        self.app.glass_waits = false;
        let mut skipped = false;
        let TtyState {
            app, devices, start, ..
        } = self;
        let scale = app.shell.theme.density.scale;
        // Deformed windows first: the shell leaves their frames out.
        app.plan_warps(Instant::now());
        app.shell.wall_pending = false;
        for device in devices.values_mut() {
            let wallpaper = app.shell.config.wallpaper;
            if device.wallpaper.is_none() {
                let names = [
                    UniformName::new("u_tint", UniformType::_3f),
                    UniformName::new("u_time", UniformType::_1f),
                    UniformName::new("u_speed", UniformType::_1f),
                    UniformName::new("u_intensity", UniformType::_1f),
                    UniformName::new("u_scale", UniformType::_1f),
                ];
                device.wallpaper = device
                    .renderer
                    .compile_custom_pixel_shader(Wallpaper::shader_legacy(), &names)
                    .ok();
            }
            let _ = scale;
            for out in device.outputs.iter_mut() {
                // A lost vblank must not freeze the output: give up after 200 ms.
                if out.pending.is_some_and(|t| t.elapsed() < Duration::from_millis(200)) {
                    skipped = true;
                    continue;
                }
                let (w, h) = out.size;
                // Smithay places everything in the frame's rotated space
                // (90°/270° swap width and height); only the buffer damage
                // handed to DRM is in the mode's own orientation. With the
                // mode's size as frame damage a turned screen left a band
                // unpainted.
                let (fw, fh) = out.rotation.rotate_size(w, h);
                let (ox, oy) = out.origin;
                let damage = Rectangle::from_size(Size::from((fw, fh)));
                let buffer_damage = Rectangle::from_size(Size::from((w, h)));
                // Client surfaces are collected *before* the framebuffer
                // borrows the renderer; Smithay's frame holds it mutably.
                let frames = app.window_frames();
                // Output scale: window positions are logical, Smithay wants
                // physical locations plus the scale for the surface tree.
                let out_scale = out.scale.max(0.5) as f64;
                let entries: Vec<_> = app.frame_ids.iter().enumerate().filter_map(|(i, id)| id.map(|id| (i, id))).collect();
                let glass = device.window_glass.as_ref().map(|g| (g, &out.wall, &out.under, (fw, fh)));
                let warp_draws = app.prepare_warps(&mut device.renderer, out_scale, (ox, oy), &entries, glass);
                let mut elements: Vec<WaylandSurfaceRenderElement<GlesRenderer>> = Vec::new();
                let mut ranges = Vec::with_capacity(frames.len());
                for (i, (surface, location, alpha)) in frames.iter().enumerate() {
                    let start = elements.len();
                    if warp_draws.iter().any(|d| d.entry == i) {
                        ranges.push(start..start);
                        continue;
                    }
                    elements.extend(render_elements_from_surface_tree(
                        &mut device.renderer,
                        surface,
                        // Desktop coordinates → this output's.
                        (
                            ((location.0 - ox) as f64 * out_scale).round() as i32,
                            ((location.1 - oy) as f64 * out_scale).round() as i32,
                        ),
                        out_scale,
                        alpha.clamp(0.0, 1.0),
                        Kind::Unspecified,
                    ));
                    ranges.push(start..elements.len());
                }
                // A game or a film over the whole screen: what is under it is
                // not drawn at all, and what is above goes on it directly.
                let solo = if warp_draws.is_empty() { app.solo(&elements, &ranges, (fw, fh), out_scale) } else { None };
                if let Some(i) = solo {
                    app.under_solo(i, LeafyRect::new(ox as f32, oy as f32, fw as f32 / out_scale as f32, fh as f32 / out_scale as f32));
                    for r in &mut ranges[i + 1..] {
                        *r = 0..0;
                    }
                }
                // Glass under the windows, when any window has one (any
                // rotation: the shader maps framebuffer pixels back).
                let mut use_glass = app.shell.config.decor.window_blur
                    && (app.warps_moving() || app.shell.wants_desk_glass() || app.frame_backdrops.iter().any(|b| b.is_some()))
                    && !device.window_glass_failed;
                if use_glass && device.window_glass.is_none() {
                    match crate::window_glass::WindowGlass::new(&mut device.renderer) {
                        Ok(g) => device.window_glass = Some(g),
                        Err(err) => {
                            eprintln!("leafyui: window glass unavailable ({err})");
                            device.window_glass_failed = true;
                            use_glass = false;
                        }
                    }
                }
                let glass_wanted = use_glass;
                if solo.is_some() {
                    // (The game itself has no frame either.)
                    app.frame_backdrops.iter_mut().for_each(|b| *b = None);
                    app.frame_shadows.iter_mut().for_each(|b| *b = None);
                }
                use_glass &= solo.is_none();
                let bar_panes: Vec<crate::window_glass::BarPane> = app
                    .shell
                    .system_bar_panes()
                    .into_iter()
                    .map(|(r, g, a)| crate::window_glass::BarPane::new(r, g, a, (ox as f32, oy as f32), out_scale as f32))
                    .collect();
                let panes: Vec<Option<crate::window_glass::Pane>> = app
                    .frame_backdrops
                    .iter()
                    .map(|b| {
                        b.as_ref().map(|(b, a, off)| {
                            crate::window_glass::Pane::from_backdrop(b, *a, (off.0 - ox as f32, off.1 - oy as f32), out_scale as f32)
                        })
                    })
                    .collect();
                // Rounded window corners, in this output's pixels.
                let clips: Vec<Option<crate::window_glass::Clip>> = app
                    .frame_clips
                    .iter()
                    .map(|c| c.map(|c| c.to_output((ox as f32, oy as f32), out_scale as f32)))
                    .collect();
                let shadows: Vec<Option<crate::window_glass::Shadow>> = app
                    .frame_shadows
                    .iter()
                    .map(|c| c.map(|c| c.to_output((ox as f32, oy as f32), out_scale as f32)))
                    .collect();
                if device.shadow_program.is_none() && !device.shadow_failed && app.shell.config.decor.frame_shadow {
                    match crate::window_glass::ShadowProgram::new(&mut device.renderer) {
                        Ok(p) => device.shadow_program = Some(p),
                        Err(err) => {
                            eprintln!("leafyui: window shadows on the GPU unavailable ({err})");
                            device.shadow_failed = true;
                        }
                    }
                }
                app.shell.decor.compositor_shadows = device.shadow_program.is_some();
                if device.clip_program.is_none() && !device.clip_failed && clips.iter().any(|c| c.is_some()) {
                    match crate::window_glass::ClipProgram::new(&mut device.renderer) {
                        Ok(p) => device.clip_program = Some(p),
                        Err(err) => {
                            eprintln!("leafyui: rounded windows unavailable ({err})");
                            device.clip_failed = true;
                        }
                    }
                }
                app.shell.theme.window_backdrops = glass_wanted && !device.window_glass_failed;
                // Real shell overlay for *this* output (per-output layout +
                // per-output buffer), replacing the solid-rect placeholder.
                let (lw, lh) = leafy_core::output::logical_size((w, h), out.rotation, out.scale);
                // Where this output sits in the desktop: the shell paints in
                // desktop coordinates and the scene is moved to this corner.
                let screen = LeafyRect::new(ox as f32, oy as f32, lw as f32, lh as f32);
                let lens_at = app.shell.pointer.map_or((0.0, 0.0), |p| ((p.0 - ox as f32) * out_scale as f32, (p.1 - oy as f32) * out_scale as f32));
                let overlay = app
                    .overlays
                    .entry(out.name.clone())
                    .or_insert_with(|| ShellOverlay::new(lw.max(1) as u32, lh.max(1) as u32));
                let tag = out
                    .pic
                    .cpu
                    .as_ref()
                    .map(|(k, _)| {
                        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
                        for b in k.bytes() {
                            h = (h ^ b as u64).wrapping_mul(0x100_0000_01b3);
                        }
                        h
                    })
                    .unwrap_or(0);
                // GPU shell on every output: it uses the frame's projection, and
                // the blur chain is kept in the screen's logical orientation.
                // (Rotated outputs used to fall back to the CPU overlay: a
                // full-screen software repaint and upload on every animated
                // frame.)
                let mut gpu_ui = crate::gpu_shell_allowed() && !device.gpu_shell_failed;
                if gpu_ui && device.gpu_shell.is_none() {
                    match device.renderer.with_context(|gl| crate::gpu_shell::GpuShell::new(gl)) {
                        Ok(Ok(g)) => device.gpu_shell = Some(g),
                        other => {
                            eprintln!(
                                "leafyui: gpu shell unavailable ({}), using CPU overlay",
                                other.err().map(|e| e.to_string()).unwrap_or_default()
                            );
                            device.gpu_shell_failed = true;
                        }
                    }
                }
                if gpu_ui && out.blur.as_ref().map(|b| (b.w, b.h)) != Some((fw, fh)) {
                    out.blur = crate::GlassBlur::new(&mut device.renderer, fw, fh).ok();
                    out.blur_key = None;
                    out.glass_at = None;
                }
                gpu_ui = gpu_ui && device.gpu_shell.is_some() && out.blur.is_some();
                app.shell.theme.gpu_backdrop = gpu_ui;
                let ui_overlay = if gpu_ui {
                    overlay.prepare_gpu(&mut app.shell, &out.name.clone(), screen);
                    None
                } else {
                    overlay.element(
                        &mut device.renderer,
                        &mut app.shell,
                        &out.name.clone(),
                        screen,
                        fw as f32 / lw.max(1) as f32,
                        out.pic.cpu.as_ref().map(|(_, img)| (img, tag)),
                    )
                };
                // Recents: the windows' live pictures go on the cards the
                // shell has just laid out.
                // Only the output the shell put the overview (or Alt+Tab) on.
                let thumb_draws = if app.shell.is_active_monitor(&out.name) {
                    app.thumb_draws(&mut device.renderer, out_scale, (ox, oy))
                } else {
                    Vec::new()
                };
                if !thumb_draws.is_empty() && device.thumb_programs.is_none() && !device.thumb_programs_failed {
                    match crate::thumbs::ThumbPrograms::new(&mut device.renderer) {
                        Ok(p) => device.thumb_programs = Some(p),
                        Err(err) => {
                            eprintln!("leafyui: recents thumbnails unavailable ({err})");
                            device.thumb_programs_failed = true;
                        }
                    }
                }
                // A screenshot (or a client's screencopy) is read back from
                // this frame; grim and the built-in shot want no cursor.
                let active = app.shell.is_active_monitor(&out.name);
                let read_back = app.screencopy.wants(&out.name, screen, active);
                let shot_hides_cursor = app.screencopy.hide_cursor(&out.name, screen, active);
                let cursors: Vec<_> = if app.cursor_hidden || app.touching || shot_hides_cursor {
                    Vec::new()
                } else {
                    // The pointer is drawn on the output it is on.
                    match app.shell.pointer.filter(|&(x, y)| screen.contains(x, y)) {
                        Some((x, y)) => {
                            let pos = ((x as f64 - ox as f64) * out_scale, (y as f64 - oy as f64) * out_scale);
                            app.cursor_elements(&mut device.renderer, pos, out_scale, Instant::now())
                        }
                        None => Vec::new(),
                    }
                };
                let transform = smithay_transform(out.rotation);

                // Photographic wallpaper: upload once per output size, then
                // one fullscreen quad per frame (no shader work).
                let (rw, rh) = out.rotation.rotate_size(w, h);
                let wall_moves = leafy_shell::walls::moves(&app.shell.config.wall);
                // Glass above the game (a panel, a notification) needs its
                // picture blurred: then the usual way, without the desktop.
                let direct = gpu_ui && solo.is_some() && !app.overlays.get(&out.name).and_then(|o| o.gpu_scene.as_ref()).is_some_and(|s| s.has_glass());
                let wp_path =
                    leafy_core::wallpaper::resolve_image(&app.shell.config.wallpaper_image);
                let wp_key = wp_path
                    .as_ref()
                    .map(|p| format!("{}@{}x{}{}", p.display(), rw, rh, if wall_moves { "+" } else { "" }));
                let wall_px = (crate::wall_size(rw, wall_moves), crate::wall_size(rh, wall_moves));
                // Only glass painted in software needs a copy it can read.
                if solo.is_none() {
                    out.pic.update(&mut device.renderer, wp_key.zip(wp_path.as_deref()), wall_px, !gpu_ui, app.shell.wall_live());
                }
                app.shell.wall_pending |= out.pic.pending();
                let image_element = out.pic.texture().filter(|_| solo.is_none()).map(|(t, size)| crate::wallpaper_element(t, size, wall_moves.then_some(&app.shell.wall_motion), (rw, rh))).map(|p| device.wall_look.wrap(&mut device.renderer, &app.shell, p, (rw, rh)));
                let fx_element = if solo.is_some() { Default::default() } else { device.wall_fx.elements(&mut device.renderer, &app.shell, (fw, fh)) };
                let desk_element = if solo.is_some() { Default::default() } else { device.desk_layer.elements(&mut device.renderer, &mut app.shell, LeafyRect::new(ox as f32, oy as f32, fw as f32 / out_scale as f32, fh as f32 / out_scale as f32), out_scale as f32) };
                let desk_panes = if solo.is_some() { Default::default() } else { crate::window_glass::desk_panes(&app.shell, (ox as f32, oy as f32), out_scale as f32) };

                // Procedural wallpaper element (when no photo is set), built once
                // per frame and drawn by whichever path runs below.
                let shader_element: Option<PixelShaderElement> = if image_element.is_some() || solo.is_some() {
                    None
                } else if let Some(program) = device.wallpaper.clone() {

                        let area = Rectangle::<i32, Logical>::new(
                            Point::from((0, 0)),
                            Size::from((fw, fh)),
                        );
                        Some(PixelShaderElement::new(
                            program,
                            area,
                            Some(vec![area]),
                            1.0,
                            vec![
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
                                        start.elapsed().as_secs_f32(),
                                    ),
                                ),
                                Uniform::new(
                                    "u_speed",
                                    smithay::backend::renderer::gles::UniformValue::_1f(
                                        wallpaper.speed,
                                    ),
                                ),
                                Uniform::new(
                                    "u_intensity",
                                    smithay::backend::renderer::gles::UniformValue::_1f(
                                        wallpaper.intensity,
                                    ),
                                ),
                                Uniform::new(
                                    "u_scale",
                                    smithay::backend::renderer::gles::UniformValue::_1f(
                                        wallpaper.scale,
                                    ),
                                ),
                            ],
                            Kind::Unspecified,
                        ))
                                        } else {
                    None
                };

                let paper = crate::wallfx::WallParts { image: image_element.as_ref(), shader: shader_element.as_ref(), fx: &fx_element };
                let paper_turn = {
                    let c = app.shell.theme.roles.surface;
                    let bg = Color32F::new(c.r as f32 / 255.0, c.g as f32 / 255.0, c.b as f32 / 255.0, 1.0);
                    out.paper.update(&mut device.renderer, &app.shell, out.pic.stamp().map(|s| s.to_string()), app.commit_seq, (fw, fh), bg, &paper)
                };
                let glass_fps = app.shell.config.decor.glass_fps;
                let mut wall_key = None;
                if use_glass {
                    let background = app.shell.theme.roles.surface;
                    let bg = Color32F::new(background.r as f32 / 255.0, background.g as f32 / 255.0, background.b as f32 / 255.0, 1.0);
                    let key = crate::window_glass::wall_key(paper_turn, app.shell.wallpaper_interval().is_some(), out.pic.stamp().map(|k| k.to_string()), wall_moves.then_some(&app.shell.wall_motion));
                    if let Err(err) = out.wall.update(&mut device.renderer, (fw, fh), key.clone(), glass_fps, bg, |f, s, d| {
                        if out.paper.draw_small(f, d)? { return Ok(()); }
                        crate::window_glass::draw_wallpaper(f, s, d, image_element.as_ref(), shader_element.as_ref())
                    }) {
                        eprintln!("leafyui: wallpaper blur: {err}");
                        use_glass = false;
                        app.shell.theme.window_backdrops = false;
                    }
                    wall_key = key;
                }
                match device.window_glass.as_ref() {
                    Some(g) if use_glass && app.shell.config.decor.see_windows => {
                        let bg = app.shell.theme.roles.surface;
                        let bg = Color32F::new(bg.r as f32 / 255.0, bg.g as f32 / 255.0, bg.b as f32 / 255.0, 1.0);
                        let windows = crate::window_glass::Windows {
                            ids: &app.frame_ids,
                            elements: &elements,
                            ranges: &ranges,
                            panes: &panes,
                            clips: (device.clip_program.as_ref(), &clips),
                            shadows: (device.shadow_program.as_ref(), &shadows),
                            warps: (&app.warps, &warp_draws),
                            scale: out_scale,
                            size: (fw, fh),
                        };
                        let base = wall_key.map(|k| format!("{k} {}", device.desk_layer.key()));
                        let drawn = out.under.update(&mut device.renderer, (g, &out.wall), &windows, glass_fps, base, !desk_element.is_empty(), bg, |f, s, d| {
                            if !out.paper.draw_small(f, d)? {
                                crate::window_glass::draw_wallpaper(f, s, d, image_element.as_ref(), shader_element.as_ref())?;
                            }
                            crate::window_glass::draw_panes_scaled(f, (g, &out.wall), &desk_panes, (fw, fh), s)?;
                        crate::window_glass::draw_scaled(f, s, d, &desk_element)
                        });
                        match drawn {
                            Ok(waits) => app.glass_waits |= waits,
                            Err(err) => eprintln!("leafyui: blur under windows: {err}"),
                        }
                    }
                    _ => out.under.clear(),
                }
                let glass_ref = if use_glass { device.window_glass.as_ref().map(|g| (g, &out.wall)) } else { None };
                let glass_all = glass_ref.map(|(g, w)| (g, w, &out.under));
                let frame = (|| -> Result<(), Box<dyn std::error::Error>> {
                    let background = app.shell.theme.roles.surface;
                    let bg = Color32F::new(
                        background.r as f32 / 255.0,
                        background.g as f32 / 255.0,
                        background.b as f32 / 255.0,
                        1.0,
                    );
                    if direct {
                        out.blur_key = None;
                    }
                    if gpu_ui && !direct {
                        // 1. desktop (wallpaper + windows) → offscreen → blur
                        // chain, unless it is the same desktop as last time.
                        let blurred = app.shell.config.glass.needs_backdrop();
                        let key = BackdropKey {
                            commits: app.commit_seq,
                            windows: frames.iter().map(|(s, l, a)| (s.clone(), *l, a.to_bits())).collect(),
                            window_glass: if glass_ref.is_some() { app.frame_backdrops.clone() } else { Vec::new() },
                            wallpaper: out.pic.stamp().map(|k| format!("{k} {}", app.shell.config.wall.look)),
                            wallpaper_time: paper_turn.map(u128::from).or_else(|| app.shell.wallpaper_interval().is_some().then(|| start.elapsed().as_millis())),
                            motion: (paper_turn.is_none() && wall_moves).then_some(app.shell.wall_motion),
                            size: (fw, fh),
                            scale: out_scale.to_bits(),
                            background,
                            glass: glass_ref.is_some(),
                            blurred,
                            desk: device.desk_layer.key(),
                        };
                        let fresh = out.blur_key.as_ref() != Some(&key) || !warp_draws.is_empty();
                        let bl = out.blur.as_mut().ok_or("blur missing")?;
                        if fresh {
                        // The sharp desktop is always up to date; its blur
                        // may wait for its turn.
                        let now = Instant::now();
                        let turn = crate::window_glass::due(out.glass_at, glass_fps, now);
                        app.glass_waits |= blurred && !turn;
                        if turn {
                            out.glass_at = Some(now);
                        }
                        bl.compose(&mut device.renderer, bg, blurred && turn, |f| {
                            out.paper.draw(f, damage, &paper)?;
                            crate::window_glass::draw_panes(f, glass_ref, &desk_panes, (fw, fh))?;
                            if !desk_element.is_empty() {
                                draw_render_elements::<GlesRenderer, _, _>(f, 1.0, &desk_element, &[damage])?;
                            }
                            crate::window_glass::draw_windows(
                                f,
                                out_scale,
                                &elements,
                                &ranges,
                                &panes,
                                glass_all,
                                &app.frame_ids,
                                (&app.warps, &warp_draws),
                                (device.clip_program.as_ref(), &clips),
                                (device.shadow_program.as_ref(), &shadows),
                                (fw, fh),
                                damage,
                            )?;
                            crate::window_glass::draw_panes(f, glass_ref, &bar_panes, (fw, fh))?;
                            Ok(())
                        })?;
                        // A deformed window changes without its key changing:
                        // the frame after the last one must be drawn again.
                        out.blur_key = (warp_draws.is_empty() && (turn || !blurred)).then_some(key);
                        }
                        // 2. sharp desktop + shell scene on the GPU + cursor
                        let (mut buffer, _age) = out.surface.next_buffer()?;
                        let mut target = device.renderer.bind(&mut buffer)?;
                        let mut frame = device
                            .renderer
                            .render(&mut target, Size::from((w, h)), transform)?;
                        frame.clear(bg, &[damage])?;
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
                        if let (Some(scene), Some(gpu)) = (
                            app.overlays.get_mut(&out.name).and_then(|o| o.gpu_scene.take()),
                            device.gpu_shell.as_mut(),
                        ) {
                            crate::draw_gpu_shell(
                                &mut frame,
                                gpu,
                                &scene,
                                app.shell.text.atlas_mut(),
                                (w, h),
                                blurred.then(|| bl.tex_d.tex_id()),
                            )?;
                        }
                        if let Some(p) = device.thumb_programs.as_ref() {
                            crate::thumbs::draw(&mut frame, p, &thumb_draws, if use_glass { device.window_glass.as_ref().map(|g| (g, &out.wall)) } else { None }, out_scale, (fw, fh), damage)?;
                        }
                        if !cursors.is_empty() {
                            draw_render_elements(&mut frame, 1.0, &cursors, &[damage])?;
                        }
                        device.lens.draw(&mut frame, &app.shell.config.access, (w, h), lens_at);
                        let projection = *frame.projection();
                        let done = frame.finish()?;
                        if read_back {
                            read_back_frame(app, &mut device.renderer, &target, &out.name, screen, out_scale as f32, active, (w, h), (fw, fh), projection);
                        }
                        drop(target);
                        out.surface.queue_buffer(Some(done), Some(vec![buffer_damage]), ())?;
                        out.pending = Some(Instant::now());
                        return Ok(());
                    }
                    let (mut buffer, _age) = out.surface.next_buffer()?;
                    let mut target = device.renderer.bind(&mut buffer)?;
                    let mut frame = device
                        .renderer
                        .render(&mut target, Size::from((w, h)), transform)?;
                    frame.clear(bg, &[damage])?;
                    out.paper.draw(&mut frame, damage, &paper)?;
                    crate::window_glass::draw_panes(&mut frame, glass_ref, &desk_panes, (fw, fh))?;
                    if !desk_element.is_empty() {
                        draw_render_elements::<GlesRenderer, _, _>(&mut frame, 1.0, &desk_element, &[damage])?;
                    }
                    crate::window_glass::draw_windows(
                        &mut frame,
                        out_scale,
                        &elements,
                        &ranges,
                        &panes,
                        glass_all,
                        &app.frame_ids,
                        (&app.warps, &warp_draws),
                        (device.clip_program.as_ref(), &clips),
                        (device.shadow_program.as_ref(), &shadows),
                        (fw, fh),
                        damage,
                    )?;
                    crate::window_glass::draw_panes(&mut frame, glass_ref, &bar_panes, (fw, fh))?;
                    if let Some(ui) = &ui_overlay {
                        draw_render_elements(&mut frame, 1.0, std::slice::from_ref(ui), &[damage])?;
                    }
                    if let (true, Some(scene), Some(gpu)) = (direct, app.overlays.get_mut(&out.name).and_then(|o| o.gpu_scene.take()), device.gpu_shell.as_mut()) {
                        crate::draw_gpu_shell(&mut frame, gpu, &scene, app.shell.text.atlas_mut(), (w, h), None)?;
                    }
                    if let Some(p) = device.thumb_programs.as_ref() {
                        crate::thumbs::draw(&mut frame, p, &thumb_draws, if use_glass { device.window_glass.as_ref().map(|g| (g, &out.wall)) } else { None }, out_scale, (fw, fh), damage)?;
                    }
                    if !cursors.is_empty() {
                        draw_render_elements(&mut frame, 1.0, &cursors, &[damage])?;
                    }
                    device.lens.draw(&mut frame, &app.shell.config.access, (w, h), lens_at);
                    let projection = *frame.projection();
                    let done = frame.finish()?;
                    if read_back {
                        read_back_frame(app, &mut device.renderer, &target, &out.name, screen, out_scale as f32, active, (w, h), (fw, fh), projection);
                    }
                    drop(target);
                    out.surface
                        .queue_buffer(Some(done), Some(vec![buffer_damage]), ())?;
                    out.pending = Some(Instant::now());
                    Ok(())
                })();
                if let Err(err) = frame {
                    eprintln!("leafyui: render failed: {err}");
                }
            }
        }
        skipped
    }
}

/// Read the frame just drawn on `target` back and hand it to screencopy
/// clients and the built-in screenshot.
#[allow(clippy::too_many_arguments)]
fn read_back_frame(
    app: &mut App,
    renderer: &mut GlesRenderer,
    target: &smithay::backend::renderer::gles::GlesTarget<'_>,
    name: &str,
    screen: LeafyRect,
    scale: f32,
    active: bool,
    buffer: (i32, i32),
    frame: (i32, i32),
    projection: [f32; 9],
) {
    let region = Rectangle::from_size(Size::from(buffer));
    let mapping = match renderer.copy_framebuffer(target, region, Fourcc::Abgr8888) {
        Ok(m) => m,
        Err(err) => {
            eprintln!("leafyui: screenshot read-back failed: {err}");
            return;
        }
    };
    match renderer.map_texture(&mapping) {
        Ok(pixels) => {
            let rb = crate::screenshot::Readback { pixels, buffer, projection, frame };
            app.deliver_screencopy(name, screen, scale, active, &rb);
        }
        Err(err) => eprintln!("leafyui: screenshot read-back failed: {err}"),
    }
}

/// "WIDTHxHEIGHT@HZ" of a DRM mode.
fn mode_name(m: &smithay::reexports::drm::control::Mode) -> String {
    let (w, h) = m.size();
    format!("{w}x{h}@{}", m.vrefresh())
}

/// Smaller resolutions of a built-in screen in its own shape. Such panels
/// list only their full size (Surface: 2736×1824), and the usual sizes would
/// leave black bars; the graphics card enlarges these to the whole panel.
fn own_shape(full: &smithay::reexports::drm::control::Mode) -> Vec<smithay::reexports::drm::control::Mode> {
    let raw = drm_ffi::drm_mode_modeinfo::from(*full);
    let (w, h) = (raw.hdisplay as u32, raw.vdisplay as u32);
    let mut out = Vec::new();
    for (a, b) in [(5, 6), (3, 4), (2, 3), (1, 2)] {
        // Even, and exactly the same shape.
        if w * a % (2 * b) != 0 || h * a % (2 * b) != 0 || w * a / b < 1000 {
            continue;
        }
        let mut m = raw;
        let (nw, nh) = ((w * a / b) as u16, (h * a / b) as u16);
        let (dw, dh) = (raw.hdisplay - nw, raw.vdisplay - nh);
        (m.hdisplay, m.hsync_start, m.hsync_end, m.htotal) = (nw, raw.hsync_start - dw, raw.hsync_end - dw, raw.htotal - dw);
        (m.vdisplay, m.vsync_start, m.vsync_end, m.vtotal) = (nh, raw.vsync_start - dh, raw.vsync_end - dh, raw.vtotal - dh);
        // The same refresh rate, which the driver insists on.
        let dots = |m: &drm_ffi::drm_mode_modeinfo| m.htotal as u64 * m.vtotal as u64;
        m.clock = (raw.clock as u64 * dots(&m)).div_ceil(dots(&raw).max(1)) as u32;
        // Made by us: DRM_MODE_TYPE_USERDEF.
        m.type_ = 0x20;
        m.name = [0; 32];
        for (to, from) in m.name.iter_mut().zip(format!("{nw}x{nh}").bytes()) {
            *to = from as _;
        }
        out.push(m.into());
    }
    out
}

/// Distinct mode names, largest and fastest first.
fn mode_names(modes: &[smithay::reexports::drm::control::Mode]) -> Vec<String> {
    let mut list: Vec<(u32, u32, u32)> = modes.iter().map(|m| (m.size().0 as u32, m.size().1 as u32, m.vrefresh())).collect();
    list.sort_by(|a, b| (b.0 * b.1, b.2).cmp(&(a.0 * a.1, a.2)));
    list.dedup();
    list.into_iter().map(|(w, h, r)| format!("{w}x{h}@{r}")).collect()
}

pub(crate) fn pick_crtc(
    drm: &DrmDevice,
    info: &connector::Info,
    resources: &smithay::reexports::drm::control::ResourceHandles,
    used: &[crtc::Handle],
) -> Option<crtc::Handle> {
    let encoders: Vec<_> = info
        .encoders()
        .iter()
        .chain(info.current_encoder().iter())
        .filter_map(|handle| drm.get_encoder(*handle).ok())
        .collect();
    for encoder in encoders {
        for candidate in resources.filter_crtcs(encoder.possible_crtcs()) {
            if !used.contains(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

fn connector_interface(info: &connector::Info) -> &'static str {
    info.interface().as_str()
}

/// Names (`eDP-1`, `HDMI-A-1`) of the connectors with a screen on them.
/// `probe` asks the kernel to look again (after a hotplug event).
fn connected_names(drm: &DrmDevice, resources: &smithay::reexports::drm::control::ResourceHandles, probe: bool) -> Vec<String> {
    resources
        .connectors()
        .iter()
        .filter_map(|h| drm.get_connector(*h, probe).ok())
        .filter(|info| info.state() == connector::State::Connected && !info.modes().is_empty())
        .map(|info| format!("{}-{}", connector_interface(&info), info.interface_id()))
        .collect()
}

fn smithay_scale(s: f32) -> Scale {
    let s = s.max(0.5) as f64;
    if (s - s.round()).abs() < f64::EPSILON && s >= 1.0 {
        Scale::Integer(s as i32)
    } else {
        Scale::Fractional(s)
    }
}

/// The nearest point on any screen: off an edge with no screen beyond it
/// the pointer stops at the edge.
fn clamp_to_screens(p: (f64, f64), screens: &[(String, LeafyRect)]) -> Option<(f64, f64)> {
    screens
        .iter()
        .map(|(_, r)| {
            let x = p.0.clamp(r.x as f64, (r.right() - 1.0).max(r.x) as f64);
            let y = p.1.clamp(r.y as f64, (r.bottom() - 1.0).max(r.y) as f64);
            ((x - p.0).hypot(y - p.1), (x, y))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, q)| q)
}

/// Set up the screen on `connector_handle`, if one is connected: a CRTC,
/// scanout buffers and a wl_output, with the screen's own mode, rotation
/// and scale. Its place in the desktop comes later (`place_outputs`).
#[allow(clippy::too_many_arguments)]
fn open_output(
    drm: &mut DrmDevice,
    gbm: &GbmDevice<DrmDeviceFd>,
    render_formats: &[smithay::backend::allocator::Format],
    resources: &smithay::reexports::drm::control::ResourceHandles,
    connector_handle: connector::Handle,
    used_crtcs: &mut Vec<crtc::Handle>,
    settings: &leafy_core::output::OutputSettings,
    has_builtin: bool,
    dh: &smithay::reexports::wayland_server::DisplayHandle,
    probe: bool,
) -> Option<OutputSurface> {
    let info = drm.get_connector(connector_handle, probe).ok()?;
    if info.state() != connector::State::Connected {
        return None;
    }
    let preferred = info
        .modes()
        .iter()
        .find(|m| m.mode_type().contains(smithay::reexports::drm::control::ModeTypeFlags::PREFERRED))
        .or_else(|| info.modes().first())
        .copied()?;
    let name = format!("{}-{}", connector_interface(&info), info.interface_id());
    let plan = settings.plan(&name, has_builtin);
    let mut modes = info.modes().to_vec();
    if leafy_core::output::is_builtin(&name) {
        modes.extend(own_shape(&preferred).into_iter().filter(|m| !info.modes().iter().any(|o| o.size() == m.size())));
    }
    // `mode = WxH@HZ` when the screen has it.
    let mode = plan
        .mode
        .as_deref()
        .and_then(|w| modes.iter().find(|m| mode_name(m) == w).copied())
        .unwrap_or(preferred);
    if leafy_core::output::is_builtin(&name) || !has_builtin {
        // The Display page lists the main screen's modes.
        leafy_shell::display::set_modes(mode_names(&modes));
    }
    let Some(crtc) = pick_crtc(drm, &info, resources, used_crtcs) else {
        eprintln!("leafyui: no free CRTC for {name}");
        return None;
    };
    let mut mode = mode;
    let mut surface = drm.create_surface(crtc, mode, &[connector_handle]);
    if surface.is_err() && mode != preferred {
        eprintln!("leafyui: {name} refuses {}", mode_name(&mode));
        mode = preferred;
        surface = drm.create_surface(crtc, mode, &[connector_handle]);
    }
    let surface = match surface {
        Ok(surface) => surface,
        Err(err) => {
            eprintln!("leafyui: cannot create DRM surface for {name}: {err}");
            return None;
        }
    };
    let allocator = GbmAllocator::new(gbm.clone(), GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT);
    let formats = [Fourcc::Argb8888, Fourcc::Xrgb8888];
    let surface: GbmBufferedSurface<_, ()> =
        match GbmBufferedSurface::new(surface, allocator, &formats, render_formats.iter().copied()) {
            Ok(surface) => surface,
            Err(err) => {
                eprintln!("leafyui: cannot allocate scanout buffers for {name}: {err}");
                return None;
            }
        };
    used_crtcs.push(crtc);
    let (phys_w, phys_h) = info.size().unwrap_or((0, 0));
    let output = Output::new(
        name.clone(),
        PhysicalProperties {
            size: (phys_w as i32, phys_h as i32).into(),
            subpixel: subpixel(info.subpixel()),
            make: "LeafyUI".into(),
            model: "output".into(),
        },
    );
    let global = output.create_global::<App>(dh);
    let wl_mode = Mode::from(mode);
    output.set_preferred(Mode::from(preferred));
    output.add_mode(wl_mode);
    output.change_current_state(
        Some(wl_mode),
        Some(crate::smithay_transform(plan.rotation)),
        Some(smithay_scale(plan.scale)),
        Some(Point::from((0, 0))),
    );
    let (w, h) = mode.size();
    Some(OutputSurface {
        _output: output,
        crtc,
        size: (w as i32, h as i32),
        modes,
        preferred,
        name,
        global,
        rotation: plan.rotation,
        scale: plan.scale.max(0.5),
        origin: (0, 0),
        surface,
        pic: Default::default(),
        pending: None,
        blur: None,
        blur_key: None,
        wall: Default::default(),
        under: Default::default(),
        glass_at: None,
        paper: Default::default(),
    })
}

fn subpixel(subpixel: connector::SubPixel) -> Subpixel {
    use smithay::reexports::drm::control::connector::SubPixel as Drm;
    match subpixel {
        Drm::Unknown => Subpixel::Unknown,
        Drm::HorizontalRgb => Subpixel::HorizontalRgb,
        Drm::HorizontalBgr => Subpixel::HorizontalBgr,
        Drm::VerticalRgb => Subpixel::VerticalRgb,
        Drm::VerticalBgr => Subpixel::VerticalBgr,
        Drm::None => Subpixel::None,
        _ => Subpixel::Unknown,
    }
}


/// Settings → Input on one libinput device (what Hyprland's `input {}` set
/// in Glitter). Options a device does not have are skipped by libinput.
fn configure_libinput(device: &mut smithay::reexports::input::Device, cfg: &leafy_core::config::InputConfig) {
    use smithay::reexports::input::AccelProfile;
    if device.config_tap_finger_count() > 0 {
        let _ = device.config_tap_set_enabled(cfg.tap_to_click);
    }
    if device.config_scroll_has_natural_scroll() {
        let _ = device.config_scroll_set_natural_scroll_enabled(cfg.natural_scroll);
    }
    if device.config_dwt_is_available() {
        let _ = device.config_dwt_set_enabled(cfg.disable_while_typing);
    }
    if device.config_left_handed_is_available() {
        let _ = device.config_left_handed_set(cfg.left_handed);
    }
    if device.config_accel_is_available() {
        let profile = if cfg.accel { AccelProfile::Adaptive } else { AccelProfile::Flat };
        let _ = device.config_accel_set_profile(profile);
        let _ = device.config_accel_set_speed(cfg.pointer_speed as f64);
    }
}

#[cfg(test)]
mod mode_tests {
    use super::*;

    #[test]
    fn a_panel_gets_smaller_sizes_of_its_shape() {
        let raw = |w: u16, h: u16| drm_ffi::drm_mode_modeinfo {
            clock: 336_600, hdisplay: w, hsync_start: w + 48, hsync_end: w + 80, htotal: w + 160, hskew: 0,
            vdisplay: h, vsync_start: h + 3, vsync_end: h + 13, vtotal: h + 53, vscan: 0, vrefresh: 60, flags: 0, type_: 0x48, name: [0; 32],
        };
        let full = smithay::reexports::drm::control::Mode::from(raw(2736, 1824));
        let list = own_shape(&full);
        assert_eq!(list.iter().map(|m| m.size()).collect::<Vec<_>>(), [(2280, 1520), (2052, 1368), (1824, 1216), (1368, 912)]);
        let hz = |m: &smithay::reexports::drm::control::Mode| m.clock() as f64 * 1000.0 / (m.hsync().2 as f64 * m.vsync().2 as f64);
        for m in &list {
            assert!((hz(m) - hz(&full)).abs() < 0.05 && m.size().0 * 2 == m.size().1 * 3);
        }
    }
}
