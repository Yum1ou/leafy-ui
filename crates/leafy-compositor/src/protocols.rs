//! Wayland protocols the applications expect beyond the core ones:
//!
//! - `linux-dmabuf` v4: GPU-rendered clients (Firefox, kitty, mpv, games)
//!   hand over GPU buffers. Without it Mesa fell back to llvmpipe and every
//!   such app rendered on the CPU.
//! - `wl_surface.enter`, preferred buffer scale, `fractional-scale` and
//!   `viewporter`: apps render at the output's scale instead of 1× and being
//!   stretched (blurry at 150 %/200 %).
//! - `cursor-shape`: the pointer becomes a text beam, a hand, a resize arrow
//!   over apps, from the user's XCursor theme.
//! - `xdg-activation`: a link opened from an app, or a notification click,
//!   brings the target window forward.
//! - `idle-inhibit`: a video or a game keeps the screen on.
//! - `tablet-v2`: the Surface Pen with pressure and tilt (`pen.rs`).

use smithay::backend::allocator::dmabuf::Dmabuf;
use smithay::backend::allocator::Format;
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::backend::renderer::ImportDma;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::wayland_server::{DisplayHandle, Resource};
use smithay::utils::Transform;
use smithay::wayland::compositor::{send_surface_state, with_surface_tree_downward, TraversalAction};
use smithay::wayland::dmabuf::{DmabufFeedbackBuilder, DmabufGlobal, DmabufHandler, DmabufState, ImportNotifier};
use smithay::wayland::fractional_scale::{with_fractional_scale, FractionalScaleHandler};
use smithay::wayland::idle_inhibit::IdleInhibitHandler;
use smithay::wayland::xdg_activation::{XdgActivationHandler, XdgActivationState, XdgActivationToken, XdgActivationTokenData};
use std::time::Duration;

use crate::App;

/// Everything here that lives as long as the display.
pub(crate) struct Protocols {
    pub dmabuf: DmabufState,
    pub dmabuf_global: Option<DmabufGlobal>,
    /// Buffers a client created; answered by the backend, which owns the
    /// renderer, right after the clients were served.
    pub dmabuf_pending: Vec<(Dmabuf, ImportNotifier)>,
    pub activation: XdgActivationState,
    /// Surfaces asking to keep the screen on.
    pub inhibitors: Vec<WlSurface>,
    _viewporter: smithay::wayland::viewporter::ViewporterState,
    _fractional: smithay::wayland::fractional_scale::FractionalScaleManagerState,
    _cursor_shape: smithay::wayland::cursor_shape::CursorShapeManagerState,
    _idle_inhibit: smithay::wayland::idle_inhibit::IdleInhibitManagerState,
    _tablet: smithay::wayland::tablet_manager::TabletManagerState,
    /// xdg-output: where each screen sits in the desktop and its logical
    /// size (grim, waybar, portals lay screens out with it).
    _xdg_output: smithay::wayland::output::OutputManagerState,
}

impl Protocols {
    pub fn new(dh: &DisplayHandle) -> Self {
        Self {
            dmabuf: DmabufState::new(),
            dmabuf_global: None,
            dmabuf_pending: Vec::new(),
            activation: XdgActivationState::new::<App>(dh),
            inhibitors: Vec::new(),
            _viewporter: smithay::wayland::viewporter::ViewporterState::new::<App>(dh),
            _fractional: smithay::wayland::fractional_scale::FractionalScaleManagerState::new::<App>(dh),
            _cursor_shape: smithay::wayland::cursor_shape::CursorShapeManagerState::new::<App>(dh),
            _idle_inhibit: smithay::wayland::idle_inhibit::IdleInhibitManagerState::new::<App>(dh),
            _tablet: smithay::wayland::tablet_manager::TabletManagerState::new::<App>(dh),
            _xdg_output: smithay::wayland::output::OutputManagerState::new_with_xdg_output::<App>(dh),
        }
    }
}

impl App {
    /// Advertise `linux-dmabuf` once the backend knows its GPU. `node` is the
    /// render node's device number (Mesa opens it from the default feedback).
    pub(crate) fn init_dmabuf(&mut self, renderer: &GlesRenderer, node: Option<u64>) {
        if self.protocols.dmabuf_global.is_some() {
            return;
        }
        let formats: Vec<Format> = renderer.dmabuf_formats().into_iter().collect();
        if formats.is_empty() {
            eprintln!("leafyui: the renderer imports no dmabuf formats; GPU clients will use shared memory");
            return;
        }
        let dh = self.dh.clone();
        let global = match node.map(|n| DmabufFeedbackBuilder::new(n, formats.clone()).build()) {
            Some(Ok(feedback)) => self.protocols.dmabuf.create_global_with_default_feedback::<App>(&dh, &feedback),
            Some(Err(err)) => {
                eprintln!("leafyui: dmabuf feedback unavailable ({err}); advertising v3");
                self.protocols.dmabuf.create_global::<App>(&dh, formats)
            }
            None => self.protocols.dmabuf.create_global::<App>(&dh, formats),
        };
        self.protocols.dmabuf_global = Some(global);
    }

    /// Answer the buffers clients created since the last pass. The import is
    /// cached by the renderer, so drawing the buffer later costs nothing more.
    pub(crate) fn finish_dmabuf_imports(&mut self, renderer: &mut GlesRenderer) {
        for (dmabuf, notifier) in self.protocols.dmabuf_pending.drain(..) {
            if renderer.import_dmabuf(&dmabuf, None).is_ok() {
                let _ = notifier.successful::<App>();
            } else {
                notifier.failed();
            }
        }
    }

    /// Tell every window's surfaces which output shows them and at what
    /// scale. Cheap when nothing changed: Smithay only sends differences.
    pub(crate) fn update_surface_outputs(&self) {
        if self.outputs.is_empty() {
            return;
        }
        let screens: Vec<(&smithay::output::Output, leafy_core::layout::Rect)> =
            self.outputs.iter().map(|o| (o, output_rect(o))).collect();
        let mut surfaces: Vec<WlSurface> =
            self.xdg_shell_state.toplevel_surfaces().iter().map(|t| t.wl_surface().clone()).collect();
        surfaces.extend(self.popups.iter().map(|p| p.wl_surface().clone()));
        for root in &surfaces {
            // A popup is where its window is.
            let mut top = root.clone();
            while let Some(parent) = smithay::wayland::compositor::get_parent(&top) {
                top = parent;
            }
            let window = self.window_id_of(&top).or_else(|| {
                // Up the popup chain to the window that opened it.
                let mut s = root.clone();
                for _ in 0..16 {
                    if let Some(id) = self.window_id_of(&s) {
                        return Some(id);
                    }
                    s = self.popups.iter().find(|p| p.wl_surface() == &s)?.get_parent_surface()?;
                }
                None
            });
            let rect = window.and_then(|id| self.shell.wm.window(id)).map(|w| w.rect);
            // On the screens it overlaps; its scale from the one holding most
            // of it (the first screen before it has a place).
            let overlap = |r: &leafy_core::layout::Rect| rect.map_or(0.0, |w| {
                let i = w.intersection(*r);
                i.w.max(0.0) * i.h.max(0.0)
            });
            let main = screens
                .iter()
                .max_by(|a, b| overlap(&a.1).total_cmp(&overlap(&b.1)))
                .map(|(o, _)| *o)
                .unwrap_or(&self.outputs[0]);
            let scale = main.current_scale().fractional_scale().max(0.5);
            with_surface_tree_downward(
                root,
                (),
                |_, _, &()| TraversalAction::DoChildren(()),
                |surface, states, &()| {
                    for (output, r) in &screens {
                        let on = std::ptr::eq(*output, main) || overlap(r) > 0.0;
                        if on {
                            output.enter(surface);
                        } else {
                            output.leave(surface);
                        }
                    }
                    // Integer scale for clients without fractional-scale:
                    // render at 2× and get scaled down rather than at 1× and
                    // stretched. Transform stays Normal: the compositor
                    // rotates the whole picture itself.
                    send_surface_state(surface, states, scale.ceil() as i32, Transform::Normal);
                    with_fractional_scale(states, |fractional| fractional.set_preferred_scale(scale));
                },
                |_, _, &()| true,
            );
        }
    }

    /// The screen stays on while a visible window asks for it.
    pub(crate) fn idle_inhibited(&mut self) -> bool {
        self.protocols.inhibitors.retain(|s| s.is_alive());
        let inhibitors = std::mem::take(&mut self.protocols.inhibitors);
        let any = inhibitors.iter().any(|surface| self.surface_visible(surface));
        self.protocols.inhibitors = inhibitors;
        any
    }

    /// The window that owns `surface` is on screen (not minimised, on the
    /// active workspace). Surfaces of no window (popups) count as visible.
    fn surface_visible(&self, surface: &WlSurface) -> bool {
        let mut root = surface.clone();
        while let Some(parent) = smithay::wayland::compositor::get_parent(&root) {
            root = parent;
        }
        match self.window_id_of(&root).and_then(|id| self.shell.wm.window(id)) {
            Some(w) => !w.minimized && !w.closing && w.workspace == self.shell.wm.active_workspace(),
            None => true,
        }
    }
}

impl DmabufHandler for App {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        &mut self.protocols.dmabuf
    }

    fn dmabuf_imported(&mut self, _global: &DmabufGlobal, dmabuf: Dmabuf, notifier: ImportNotifier) {
        self.protocols.dmabuf_pending.push((dmabuf, notifier));
    }
}
smithay::delegate_dmabuf!(App);

impl FractionalScaleHandler for App {
    fn new_fractional_scale(&mut self, surface: WlSurface) {
        // Before the first buffer, so the app's first frame is already sharp.
        let Some(scale) = self.outputs.first().map(|o| o.current_scale().fractional_scale()) else { return };
        smithay::wayland::compositor::with_states(&surface, |states| {
            with_fractional_scale(states, |fractional| fractional.set_preferred_scale(scale.max(0.5)));
        });
    }
}
smithay::delegate_fractional_scale!(App);
smithay::delegate_viewporter!(App);

smithay::delegate_cursor_shape!(App);

impl IdleInhibitHandler for App {
    fn inhibit(&mut self, surface: WlSurface) {
        if !self.protocols.inhibitors.contains(&surface) {
            self.protocols.inhibitors.push(surface);
        }
    }

    fn uninhibit(&mut self, surface: WlSurface) {
        self.protocols.inhibitors.retain(|s| s != &surface);
    }
}
smithay::delegate_idle_inhibit!(App);

/// An output's rectangle in the desktop, logical pixels.
fn output_rect(o: &smithay::output::Output) -> leafy_core::layout::Rect {
    let loc = o.current_location();
    let size = o
        .current_mode()
        .map(|m| o.current_transform().transform_size(m.size).to_f64().to_logical(o.current_scale().fractional_scale()))
        .unwrap_or_default();
    leafy_core::layout::Rect::new(loc.x as f32, loc.y as f32, size.w as f32, size.h as f32)
}

/// How long a token stays good for an activation without a recent input.
const TOKEN_LIFETIME: Duration = Duration::from_secs(10);

impl XdgActivationHandler for App {
    fn activation_state(&mut self) -> &mut XdgActivationState {
        &mut self.protocols.activation
    }

    fn request_activation(&mut self, token: XdgActivationToken, token_data: XdgActivationTokenData, surface: WlSurface) {
        // A fresh token only: an old one would let a background app steal
        // the focus long after the click that asked for it.
        if token_data.timestamp.elapsed() < TOKEN_LIFETIME {
            if let Some(id) = self.window_id_of(&surface) {
                // Unminimises and switches to its workspace too.
                self.shell.wm.focus(id);
                self.client_dirty = true;
            }
        }
        self.protocols.activation.remove_token(&token);
    }
}
smithay::delegate_xdg_activation!(App);

/// Window surfaces that are not on screen (minimised, another workspace,
/// screen off) get one frame callback a second instead of one per refresh:
/// an animating app in the background stops burning the battery but still
/// answers (a close request, a title change).
pub(crate) const HIDDEN_FRAME_INTERVAL: Duration = Duration::from_secs(1);
