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
    memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement},
    surface::{render_elements_from_surface_tree, WaylandSurfaceRenderElement},
    Kind,
};
use smithay::backend::renderer::gles::{
    element::PixelShaderElement, GlesPixelProgram, GlesRenderer, Uniform, UniformName, UniformType,
};
use smithay::backend::renderer::utils::draw_render_elements;
use smithay::backend::renderer::{Bind, Color32F, Frame, Renderer};
use smithay::backend::session::{libseat::LibSeatSession, Session};
use smithay::backend::udev::{UdevBackend, UdevEvent};
use smithay::input::keyboard::FilterResult;
use smithay::input::pointer::{ButtonEvent, MotionEvent};
use smithay::output::{Mode, Output, PhysicalProperties, Scale, Subpixel};
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay::reexports::calloop::{EventLoop, LoopHandle};
use smithay::reexports::drm::control::{connector, crtc, Device as DrmControlDevice};
use smithay::utils::DeviceFd;
use smithay::reexports::rustix::fs::OFlags;
use smithay::reexports::wayland_server::{Display, ListeningSocket};
use smithay::utils::{Logical, Point, Rectangle, Serial, Size, Transform};
use smithay::wayland::output::OutputHandler;
use smithay::backend::input::KeyState;

use crate::control::Control;
use crate::{
    cursor_buffer, send_frames_surface_tree, smithay_transform, App, ShellOverlay,
};

const MAX_FRAME: Duration = Duration::from_millis(8);

struct OutputSurface {
    /// Kept alive for as long as the output is scanned out: dropping it would
    /// remove the wl_output global clients are bound to.
    _output: Output,
    crtc: crtc::Handle,
    /// Physical (mode) size.
    size: (i32, i32),
    /// Connector name (e.g. `eDP-1`), used as the shell layout key.
    name: String,
    surface: GbmBufferedSurface<GbmAllocator<DrmDeviceFd>, ()>,
    /// Wallpaper photo for this output, keyed by path + size.
    wallpaper_image: Option<(String, MemoryRenderBuffer)>,
    /// Pre-blurred CPU copy at 1/3 size, used as the glass backdrop.
    wallpaper_cpu: Option<(String, leafy_render::png::Image)>,
    /// Offscreen desktop + blur chain that the GPU shell's glass samples.
    blur: Option<crate::GlassBlur>,
}

struct Device {
    renderer: GlesRenderer,
    wallpaper: Option<GlesPixelProgram>,
    /// GPU renderer for the shell scene; `None` when unavailable (CPU overlay).
    gpu_shell: Option<crate::gpu_shell::GpuShell>,
    gpu_shell_failed: bool,
    outputs: Vec<OutputSurface>,
}

struct TtyState {
    app: App,
    session: LibSeatSession,
    handle: LoopHandle<'static, TtyState>,
    control: Option<Control>,
    listener: ListeningSocket,
    display: Display<App>,
    devices: HashMap<u64, Device>,
    pointer: (f64, f64),
    serial: u32,
    start: Instant,
    clock: FrameClock,
    media: crate::session::MediaWatcher,
    /// Set when a session action asked us to leave the loop.
    running: bool,
    /// Last on-screen render; gates the frame timer to the slow idle cadence.
    last_render: Option<Instant>,
    /// Pointer moved since the last render (cursor must repaint).
    input_dirty: bool,
}

impl OutputHandler for App {}

pub fn run(
    session: LibSeatSession,
    display: Display<App>,
    listener: ListeningSocket,
    control: Option<Control>,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut event_loop: EventLoop<TtyState> = EventLoop::try_new()?;
    let handle = event_loop.handle();

    let udev = UdevBackend::new(session.seat())?;

    let mut state = TtyState {
        app: App::new(&display.handle()),
        session,
        handle: handle.clone(),
        control,
        listener,
        display,
        devices: HashMap::new(),
        pointer: (0.0, 0.0),
        serial: 1,
        start: Instant::now(),
        clock: FrameClock::new(),
        media: crate::session::MediaWatcher::new(),
        running: true,
        last_render: None,
        input_dirty: true,
    };

    // A snapshot first: on a normal machine the GPU already exists, so no
    // udev hotplug event is coming to tell us about it.
    for (device_id, path) in udev.device_list() {
        if let Err(err) = state.add_device(device_id, path) {
            eprintln!("leafyui: cannot use {}: {err}", path.display());
        }
    }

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

    // Input. `LibinputSessionInterface` keeps libinput's device fds valid
    // across VT switches, which FDs opened by hand would not.
    let mut libinput_context =
        smithay::reexports::input::Libinput::new_with_udev::<
            LibinputSessionInterface<LibSeatSession>,
        >(state.session.clone().into());
    libinput_context
        .udev_assign_seat(&state.session.seat())
        .map_err(|_| "cannot assign the seat to libinput")?;
    let libinput = LibinputInputBackend::new(libinput_context);
    handle.insert_source(libinput, |event, _, state: &mut TtyState| {
        state.input(event);
    })?;

    let timer = Timer::from_duration(MAX_FRAME);
    handle.insert_source(timer, |_, _, state: &mut TtyState| {
        state.tick();
        if state.running {
            TimeoutAction::ToDuration(MAX_FRAME)
        } else {
            TimeoutAction::Drop
        }
    })?;

    while state.running {
        event_loop.dispatch(Duration::from_millis(16), &mut state)?;
        if !state.running {
            break;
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
            GlesRenderer::new(context)?
        };

        let render_formats = renderer
            .egl_context()
            .display()
            .dmabuf_render_formats()
            .iter()
            .copied()
            .collect::<Vec<_>>();
        let formats = [Fourcc::Argb8888, Fourcc::Xrgb8888];

        let resources = drm.resource_handles()?;
        let mut used_crtcs: Vec<crtc::Handle> = Vec::new();
        let mut outputs = Vec::new();

        for connector_handle in resources.connectors() {
            let info = match drm.get_connector(*connector_handle, false) {
                Ok(info) => info,
                Err(_) => continue,
            };
            if info.state() != connector::State::Connected {
                continue;
            }
            let Some(mode) = info
                .modes()
                .iter()
                .find(|m| m.mode_type().contains(smithay::reexports::drm::control::ModeTypeFlags::PREFERRED))
                .or_else(|| info.modes().first())
                .copied()
            else {
                continue;
            };

            let Some(crtc) = pick_crtc(&drm, &info, &resources, &used_crtcs) else {
                eprintln!(
                    "leafyui: no free CRTC for connector {:?}",
                    connector_handle
                );
                continue;
            };
            used_crtcs.push(crtc);

            let surface = match drm.create_surface(crtc, mode, &[*connector_handle]) {
                Ok(surface) => surface,
                Err(err) => {
                    eprintln!("leafyui: cannot create DRM surface: {err}");
                    continue;
                }
            };
            let allocator =
                GbmAllocator::new(gbm.clone(), GbmBufferFlags::RENDERING | GbmBufferFlags::SCANOUT);
            let surface: GbmBufferedSurface<_, ()> = match GbmBufferedSurface::new(
                surface,
                allocator,
                &formats,
                render_formats.iter().copied(),
            ) {
                Ok(surface) => surface,
                Err(err) => {
                    eprintln!("leafyui: cannot allocate scanout buffer: {err}");
                    continue;
                }
            };

            let name = format!(
                "{}-{}",
                connector_interface(&info),
                info.interface_id()
            );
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
            output.create_global::<App>(&self.display.handle());
            let mode = Mode::from(mode);
            output.set_preferred(mode);
            output.add_mode(mode);
            // Logical size honours config scale + rotation. Positions are
            // assigned later (once all connectors are known) so outputs do
            // not all sit at (0,0) overlapping each other — that overlap is
            // what made clients render a quarter-screen image.
            let cfg_scale = self.app.shell.config.output.scale.max(0.5) as f64;
            let scale = if (cfg_scale - cfg_scale.round()).abs() < f64::EPSILON && cfg_scale >= 1.0 {
                Scale::Integer(cfg_scale as i32)
            } else if cfg_scale > 0.0 {
                Scale::Fractional(cfg_scale)
            } else {
                Scale::Integer(1)
            };
            let (w, h) = (mode.size.w, mode.size.h);
            let rotation = self.app.shell.config.output.rotation;
            let (rw, rh) = rotation.rotate_size(w, h);
            let (lw, lh) = (
                ((rw as f64 / cfg_scale).round().max(1.0)) as i32,
                ((rh as f64 / cfg_scale).round().max(1.0)) as i32,
            );
            output.change_current_state(Some(mode), None, Some(scale), Some(Point::from((0, 0))));
            // Provisional position; fixed up below once every connector is in.
            outputs.push(OutputSurface {
                _output: output.clone(),
                crtc,
                size: (w, h),
                name: name.clone(),
                surface,
                wallpaper_image: None,
                wallpaper_cpu: None,
                blur: None,
            });
            let _ = (lw, lh);
        }

        if outputs.is_empty() {
            // Keep the fd alive until here: closing it releases DRM master,
            // which is the right thing when no connector is usable yet.
            return Err("no connected display".into());
        }

        // Assign disjoint logical positions left-to-right (first connector at
        // 0, each next one right after the previous one's logical width).
        {
            let cfg_scale = self.app.shell.config.output.scale.max(0.5);
            let rotation = self.app.shell.config.output.rotation;
            let mut x = 0i32;
            for out in &outputs {
                let (rw, _rh) = rotation.rotate_size(out.size.0, out.size.1);
                let lw = ((rw as f32 / cfg_scale).round().max(1.0)) as i32;
                out._output.change_current_state(None, None, None, Some(Point::from((x, 0))));
                x += lw;
            }
        }

        self.devices.insert(
            device_id,
            Device {
                renderer,
                wallpaper: None,
                gpu_shell: None,
                gpu_shell_failed: false,
                outputs,
            },
        );

        // Lay the shell out for every output, not just the first one.
        self.layout_all_outputs();
        self.render_all();
        Ok(())
    }

    /// Logical (post-scale, post-rotation) size of one output.
    fn logical_size(&self, out: &OutputSurface) -> (i32, i32) {
        let cfg = &self.app.shell.config.output;
        let scale = cfg.scale.max(0.5);
        let (rw, rh) = cfg.rotation.rotate_size(out.size.0, out.size.1);
        (
            ((rw as f32 / scale).round().max(1.0)) as i32,
            ((rh as f32 / scale).round().max(1.0)) as i32,
        )
    }

    /// Layout bars for every connected output, keyed by connector name.
    fn layout_all_outputs(&mut self) {
        let outputs: Vec<(String, (i32, i32))> = self
            .devices
            .values()
            .flat_map(|d| d.outputs.iter())
            .map(|o| (o.name.clone(), self.logical_size(o)))
            .collect();
        for (name, (w, h)) in outputs {
            self.app
                .shell
                .layout(&name, LeafyRect::new(0.0, 0.0, w as f32, h as f32));
        }
    }

    fn output_size(&self) -> Option<(i32, i32)> {
        // Pointer clamping uses the *global* logical area: all outputs side by
        // side. Returning only the first mode size is what cut the pointer
        // (and the visible quarter) off on multi-monitor setups.
        let mut total_w = 0;
        let mut max_h = 0;
        let mut any = false;
        for device in self.devices.values() {
            for out in &device.outputs {
                let (lw, lh) = self.logical_size(out);
                total_w += lw;
                max_h = max_h.max(lh);
                any = true;
            }
        }
        any.then_some((total_w, max_h))
    }

    /// Pointer coordinates in *global* logical space → (output, local point).
    #[allow(dead_code)]
    fn locate_pointer(&self, x: f64, y: f64) -> Option<(String, (i32, i32), (f64, f64))> {
        let mut cursor_x = 0i32;
        for device in self.devices.values() {
            for out in &device.outputs {
                let (lw, lh) = self.logical_size(out);
                let xi = x as i32;
                if xi >= cursor_x && xi < cursor_x + lw || cursor_x == 0 && xi < lw {
                    let local = ((xi - cursor_x) as f64, y.clamp(0.0, (lh - 1) as f64));
                    return Some((out.name.clone(), (lw, lh), local));
                }
                cursor_x += lw;
            }
        }
        None
    }

    fn frame_submitted(&mut self, device_id: u64, crtc: crtc::Handle) {
        if let Some(device) = self.devices.get_mut(&device_id) {
            if let Some(out) = device.outputs.iter_mut().find(|o| o.crtc == crtc) {
                let _ = out.surface.frame_submitted();
            }
        }
    }

    fn rescan_outputs(&mut self, device_id: u64) {
        // A monitor was plugged or unplugged: rebuild this GPU's outputs.
        if self.devices.contains_key(&device_id) {
            self.render_all();
        }
    }

    fn input(&mut self, event: smithay::backend::input::InputEvent<LibinputInputBackend>) {
        use smithay::backend::input::{
            AbsolutePositionEvent, InputEvent, KeyboardKeyEvent, PointerButtonEvent,
            PointerMotionEvent,
        };
        // Any device event can change what's on screen (clicks, keys, pen
        // buttons don't all go through motion()); mark dirty so the idle
        // gate repaints on the next tick instead of waiting out the 250 ms.
        self.input_dirty = true;
        match event {
            InputEvent::Keyboard { event } => {
                if let Some(keyboard) = self.app.seat.get_keyboard() {
                    let serial = Serial::from(self.serial);
                    let time = self.start.elapsed().as_millis() as u32;
                    let mut action = None;
                    keyboard.input::<(), _>(
                        &mut self.app,
                        event.key_code(),
                        event.state(),
                        serial,
                        time,
                        |app, mods, key| {
                            app.shell.set_ctrl(mods.ctrl);
                            match app.shell.key(
                                key.modified_sym().raw(),
                                event.state() == KeyState::Pressed,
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
                        if matches!(action, leafy_shell::Action::CloseFocused) {
                            crate::close_focused_window(&mut self.app);
                        } else if !crate::session::execute(action, &mut self.app.shell) {
                            self.running = false;
                        }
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
                let position = event.position();
                self.pointer = (position.x, position.y);
                self.clamp_pointer();
                self.motion();
            }
            // Surface Pen (and any Wacom-style stylus): libinput sends tablet
            // tool events, NOT pointer motion, so the pen appeared dead while
            // the mouse worked. Map the tool onto the pointer: absolute
            // position over the primary output, tip-down = click.
            InputEvent::TabletToolAxis { event } => {
                use smithay::reexports::input::event::tablet_tool::TabletToolEventTrait;
                if let Some((w, h)) = self.output_size() {
                    self.pointer = (
                        TabletToolEventTrait::x_transformed(&event, w as u32),
                        TabletToolEventTrait::y_transformed(&event, h as u32),
                    );
                    self.clamp_pointer();
                    self.motion();
                }
            }
            InputEvent::TabletToolProximity { event } => {
                use smithay::reexports::input::event::tablet_tool::{
                    ProximityState, TabletToolEventTrait,
                };
                if event.proximity_state() == ProximityState::In {
                    if let Some((w, h)) = self.output_size() {
                        self.pointer = (
                            TabletToolEventTrait::x_transformed(&event, w as u32),
                            TabletToolEventTrait::y_transformed(&event, h as u32),
                        );
                        self.clamp_pointer();
                        self.motion();
                    }
                }
            }
            InputEvent::TabletToolTip { event } => {
                use smithay::backend::input::ButtonState as Bs;
                use smithay::reexports::input::event::tablet_tool::{
                    TabletToolEventTrait, TipState,
                };
                if let Some((w, h)) = self.output_size() {
                    self.pointer = (
                        TabletToolEventTrait::x_transformed(&event, w as u32),
                        TabletToolEventTrait::y_transformed(&event, h as u32),
                    );
                    self.clamp_pointer();
                    self.motion();
                }
                let pressed = event.tip_state() == TipState::Down;
                let consumed = pressed
                    && self
                        .app
                        .shell
                        .click(self.pointer.0 as f32, self.pointer.1 as f32)
                        .map(|action| {
                            if !crate::session::execute(action, &mut self.app.shell) {
                                self.running = false;
                            }
                        })
                        .is_some();
                if let Some(pointer) = self.app.seat.get_pointer() {
                    let _ = consumed;
                    pointer.button(
                        &mut self.app,
                        &ButtonEvent {
                            serial: Serial::from(self.serial),
                            time: self.start.elapsed().as_millis() as u32,
                            button: 0x110,
                            state: if pressed { Bs::Pressed } else { Bs::Released },
                        },
                    );
                    self.serial = self.serial.wrapping_add(1);
                }
            }
            InputEvent::TabletToolButton { event } => {
                if let Some(pointer) = self.app.seat.get_pointer() {
                    pointer.button(
                        &mut self.app,
                        &ButtonEvent {
                            serial: Serial::from(self.serial),
                            time: self.start.elapsed().as_millis() as u32,
                            button: 0x110 + event.button(),
                            state: event.button_state().into(),
                        },
                    );
                    self.serial = self.serial.wrapping_add(1);
                }
            }
            InputEvent::PointerButton { event } => {
                // Glitter Seg press feedback on both edges (0.955/0.92 squash).
                self.app.shell.pointer_button(
                    self.pointer.0 as f32,
                    self.pointer.1 as f32,
                    event.state() == smithay::backend::input::ButtonState::Pressed,
                );
                let consumed = event.state()
                    == smithay::backend::input::ButtonState::Pressed
                    && self
                        .app
                        .shell
                        .click(self.pointer.0 as f32, self.pointer.1 as f32)
                        .map(|action| {
                            if !crate::session::execute(action, &mut self.app.shell) {
                                self.running = false;
                            }
                        })
                        .is_some();
                if !consumed {
                    if let Some(pointer) = self.app.seat.get_pointer() {
                        let serial = Serial::from(self.serial);
                        pointer.button(
                            &mut self.app,
                            &ButtonEvent {
                                serial,
                                time: self.start.elapsed().as_millis() as u32,
                                button: event.button_code(),
                                state: event.state(),
                            },
                        );
                        self.serial = self.serial.wrapping_add(1);
                    }
                }
            }
            _ => {}
        }
    }

    fn clamp_pointer(&mut self) {
        if let Some((w, h)) = self.output_size() {
            self.pointer.0 = self.pointer.0.clamp(0.0, (w - 1) as f64);
            self.pointer.1 = self.pointer.1.clamp(0.0, (h - 1) as f64);
        }
    }

    fn motion(&mut self) {
        let (x, y) = self.pointer;
        self.input_dirty = true;
        self.app.shell.pointer_move(x as f32, y as f32);
        if let Some(pointer) = self.app.seat.get_pointer() {
            let focus = self
                .app
                .xdg_shell_state
                .toplevel_surfaces()
                .first()
                .map(|surface| (surface.wl_surface().clone(), Point::<f64, Logical>::from((x, y))));
            pointer.motion(
                &mut self.app,
                focus,
                &MotionEvent {
                    location: Point::from((x, y)),
                    serial: Serial::from(self.serial),
                    time: self.start.elapsed().as_millis() as u32,
                },
            );
            self.serial = self.serial.wrapping_add(1);
        }
        if let Some(surface) = self
            .app
            .xdg_shell_state
            .toplevel_surfaces()
            .first()
            .map(|surface| surface.wl_surface().clone())
        {
            if let Some(keyboard) = self.app.seat.get_keyboard() {
                keyboard.set_focus(&mut self.app, Some(surface), Serial::from(self.serial));
            }
        }
    }

    fn tick(&mut self) {
        if self.app.shell.bars.is_empty() {
            self.layout_all_outputs();
            self.input_dirty = true;
        }
        let now = Instant::now();
        let dt = self.clock.tick(now);
        let anim_before = self.app.shell.is_animating();
        // tick() returns whether springs/overlays are still moving (Claude
        // Wm::tick contract: false means "don't draw for animation").
        let still_moving = self.app.shell.tick(now, dt);
        if !self.app.shell.pending_actions.is_empty() {
            for action in std::mem::take(&mut self.app.shell.pending_actions) {
                if !crate::session::execute(action, &mut self.app.shell) { self.running = false; }
            }
        }
        self.media.poll(&mut self.app.shell);

        if let Some(control) = &self.control {
            for action in control.poll(&mut self.app.shell) {
                if !crate::session::execute(action, &mut self.app.shell) {
                    self.running = false;
                    return;
                }
            }
        }

        // Accept clients at frame rate; the socket is non-blocking.
        if let Ok(Some(stream)) = self.listener.accept() {
            match self
                .display
                .handle()
                .insert_client(stream, Arc::new(crate::ClientState::default()))
            {
                Ok(_) => {}
                Err(err) => eprintln!("leafyui: client refused: {err}"),
            }
        }

        // No idle frames (Claude Wm contract): render only while animating,
        // on input/layout, or at 1 Hz for clock minute / battery percent.
        // Input/control above still ran; client dispatch below always runs.
        let animating = anim_before || still_moving || self.app.shell.is_animating();
        // Wallpaper pacing (Claude contract): animated wallpaper drifts at
        // its interval; Solid or fullscreen-covered sleeps.
        let wallpaper_due = {
            let wp = self.app.shell.config.wallpaper;
            let fullscreen = self.app.shell.wm.windows().iter().any(|w| w.fullscreen);
            // A photo is static: no need to wake up for the drift.
            let motion = if leafy_core::wallpaper::resolve_image(&self.app.shell.config.wallpaper_image).is_some() {
                leafy_core::wallpaper::Motion::Idle
            } else {
                wp.motion()
            };
            let interval = leafy_core::wallpaper::frame_interval(
                motion,
                &leafy_core::wallpaper::PacingContext { fullscreen_app: fullscreen, ..Default::default() },
                &leafy_core::wallpaper::PacingPolicy::default(),
            );
            interval.is_some_and(|d| self.last_render.is_none_or(|t| now.duration_since(t) >= d))
        };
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
        if animating || input_frame || due {
            self.render_all();
            self.last_render = Some(now);
            self.input_dirty = false;
        }

        if self.display.dispatch_clients(&mut self.app).is_err() {
            self.running = false;
            return;
        }
        let _ = self.display.flush_clients();
        for surface in self.app.xdg_shell_state.toplevel_surfaces() {
            send_frames_surface_tree(
                surface.wl_surface(),
                self.start.elapsed().as_millis() as u32,
            );
        }
    }

    fn render_all(&mut self) {
        let TtyState {
            app, devices, start, ..
        } = self;
        let scale = app.shell.theme.density.scale;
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
                let (w, h) = out.size;
                let damage = Rectangle::from_size(Size::from((w, h)));
                // Client surfaces are collected *before* the framebuffer
                // borrows the renderer; Smithay's frame holds it mutably.
                let frames = app.window_frames();
                let elements = frames
                    .iter()
                    .flat_map(|(surface, location, alpha)| {
                        render_elements_from_surface_tree(
                            &mut device.renderer,
                            surface,
                            *location,
                            1.0,
                            alpha.clamp(0.0, 1.0),
                            Kind::Unspecified,
                        )
                    })
                    .collect::<Vec<WaylandSurfaceRenderElement<GlesRenderer>>>();
                // Real shell overlay for *this* output (per-output layout +
                // per-output buffer), replacing the solid-rect placeholder.
                let (lw, lh) = {
                    let cfg = &app.shell.config.output;
                    let s = cfg.scale.max(0.5);
                    let (rw, rh) = cfg.rotation.rotate_size(w, h);
                    (
                        ((rw as f32 / s).round().max(1.0)) as i32,
                        ((rh as f32 / s).round().max(1.0)) as i32,
                    )
                };
                let screen = LeafyRect::new(0.0, 0.0, lw as f32, lh as f32);
                let overlay = app
                    .overlays
                    .entry(out.name.clone())
                    .or_insert_with(|| ShellOverlay::new(lw.max(1) as u32, lh.max(1) as u32));
                let tag = out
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
                // GPU shell: only for an unrotated, unscaled output (the blur
                // chain and the shader share the framebuffer's pixel grid).
                let mut gpu_ui = crate::gpu_shell_allowed()
                    && !device.gpu_shell_failed
                    && matches!(app.shell.config.output.rotation, leafy_core::output::Rotation::Normal)
                    && lw == w
                    && lh == h;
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
                if gpu_ui && out.blur.as_ref().map(|b| (b.w, b.h)) != Some((w, h)) {
                    out.blur = crate::GlassBlur::new(&mut device.renderer, w, h).ok();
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
                        out.wallpaper_cpu.as_ref().map(|(_, img)| (img, tag)),
                    )
                };
                let cursor = if app.cursor_hidden {
                    None
                } else {
                    app.shell.pointer.and_then(|(x, y)| {
                        let primary = app.shell.theme.roles.primary;
                        let buf = &app
                            .cursor
                            .get_or_insert_with(|| (primary, cursor_buffer(primary)));
                        let buf = if buf.0 == primary {
                            buf
                        } else {
                            app.cursor = Some((primary, cursor_buffer(primary)));
                            app.cursor.as_ref().unwrap()
                        };
                        MemoryRenderBufferRenderElement::from_buffer(
                            &mut device.renderer,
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
                let transform = smithay_transform(app.shell.config.output.rotation);

                // Photographic wallpaper: upload once per output size, then
                // one fullscreen quad per frame (no shader work).
                let (rw, rh) = app.shell.config.output.rotation.rotate_size(w, h);
                let wp_path =
                    leafy_core::wallpaper::resolve_image(&app.shell.config.wallpaper_image);
                let wp_key = wp_path
                    .as_ref()
                    .map(|p| format!("{}@{}x{}", p.display(), rw, rh));
                if wp_key.as_deref()
                    != out.wallpaper_image.as_ref().map(|(k, _)| k.as_str())
                {
                    out.wallpaper_image = wp_key.as_ref().and_then(|key| {
                        let img = leafy_render::png::load_image(wp_path.as_ref()?)?;
                        let scaled = leafy_render::png::resize_cover(
                            &img,
                            rw.max(1) as u32,
                            rh.max(1) as u32,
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
                                (rw / 3).max(1) as u32,
                                (rh / 3).max(1) as u32,
                            ),
                            3,
                        );
                        leafy_render::png::dim(&mut backdrop, 0.42);
                        out.wallpaper_cpu = Some((key.clone(), backdrop));
                        Some((key.clone(), buf))
                    });
                    if out.wallpaper_image.is_none() {
                        out.wallpaper_cpu = None;
                    }
                }
                let image_element = out.wallpaper_image.as_ref().and_then(|(_, buf)| {
                    MemoryRenderBufferRenderElement::from_buffer(
                        &mut device.renderer,
                        (0.0, 0.0),
                        buf,
                        None,
                        None,
                        None,
                        Kind::Unspecified,
                    )
                    .ok()
                });

                // Procedural wallpaper element (when no photo is set), built once
                // per frame and drawn by whichever path runs below.
                let shader_element: Option<PixelShaderElement> = if image_element.is_some() {
                    None
                } else if let Some(program) = device.wallpaper.clone() {

                        let area = Rectangle::<i32, Logical>::new(
                            Point::from((0, 0)),
                            Size::from((w, h)),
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

                let frame = (|| -> Result<(), Box<dyn std::error::Error>> {
                    let background = app.shell.theme.roles.surface;
                    let bg = Color32F::new(
                        background.r as f32 / 255.0,
                        background.g as f32 / 255.0,
                        background.b as f32 / 255.0,
                        1.0,
                    );
                    if gpu_ui {
                        // 1. desktop (wallpaper + windows) → offscreen → blur chain
                        let bl = out.blur.as_mut().ok_or("blur missing")?;
                        bl.compose(&mut device.renderer, bg, |f| {
                            if let Some(el) = &image_element {
                                draw_render_elements(f, 1.0, std::slice::from_ref(el), &[damage])?;
                            } else if let Some(el) = &shader_element {
                                draw_render_elements(f, 1.0, std::slice::from_ref(el), &[damage])?;
                            }
                            draw_render_elements(f, 1.0, &elements, &[damage])?;
                            Ok(())
                        })?;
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
                            Rectangle::from_size(Size::from((w, h))),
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
                                Some(bl.tex_d.tex_id()),
                            )?;
                        }
                        if let Some(cursor) = &cursor {
                            draw_render_elements(&mut frame, 1.0, std::slice::from_ref(cursor), &[damage])?;
                        }
                        let _ = frame.finish()?;
                        out.surface.queue_buffer(None, Some(vec![damage]), ())?;
                        return Ok(());
                    }
                    let (mut buffer, _age) = out.surface.next_buffer()?;
                    let mut target = device.renderer.bind(&mut buffer)?;
                    let mut frame = device
                        .renderer
                        .render(&mut target, Size::from((w, h)), transform)?;
                    frame.clear(bg, &[damage])?;
                    if let Some(element) = &image_element {
                        draw_render_elements(&mut frame, 1.0, std::slice::from_ref(element), &[damage])?;
                    } else if let Some(element) = &shader_element {
                        draw_render_elements(&mut frame, 1.0, std::slice::from_ref(element), &[damage])?;
                    }
                    draw_render_elements(&mut frame, 1.0, &elements, &[damage])?;
                    if let Some(ui) = &ui_overlay {
                        draw_render_elements(&mut frame, 1.0, std::slice::from_ref(ui), &[damage])?;
                    }
                    if let Some(cursor) = &cursor {
                        draw_render_elements(&mut frame, 1.0, std::slice::from_ref(cursor), &[damage])?;
                    }
                    let _ = frame.finish()?;
                    out.surface
                        .queue_buffer(None, Some(vec![damage]), ())?;
                    Ok(())
                })();
                if let Err(err) = frame {
                    eprintln!("leafyui: render failed: {err}");
                }
            }
        }
    }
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

