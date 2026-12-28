//! X11 apps through Xwayland, when `[wm] xwayland = true` (off by default:
//! the X server costs memory even with no X11 app open). The X server and
//! Smithay's X11 window manager run on a small calloop loop of their own
//! (`EventLoop<App>`), which each backend drives next to its own loop.
//!
//! An X11 window becomes an ordinary window of the shell: it is listed in
//! `App::windows` under its wl_surface once Xwayland ties the two together,
//! so drawing, input, focus and frame callbacks treat it like any Wayland
//! window. Menus and tooltips (override-redirect windows) are drawn where X
//! puts them, above everything.

use std::process::Stdio;

use leafy_core::layout::Rect;
use leafy_core::state::WindowId;
use smithay::reexports::calloop::{LoopHandle, RegistrationToken};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::utils::{Logical, Rectangle};
use smithay::wayland::xwayland_shell::{XWaylandShellHandler, XWaylandShellState};
use smithay::xwayland::xwm::{Reorder, ResizeEdge, WmWindowProperty, X11Window, XwmId};
use smithay::xwayland::{X11Surface, X11Wm, XWayland, XWaylandEvent, XwmHandler};

use crate::App;

pub(crate) struct Xw {
    pub shell: XWaylandShellState,
    /// The loop the X server and the window manager run on.
    pub handle: Option<LoopHandle<'static, App>>,
    wm: Option<X11Wm>,
    server: Option<RegistrationToken>,
    /// `:N` once the X server is up.
    pub display: Option<u32>,
    /// X11 windows the shell manages, with their window.
    pub managed: Vec<(X11Surface, WindowId)>,
    /// Menus, tooltips, drop-downs: drawn where X puts them.
    pub overrides: Vec<X11Surface>,
}

impl Xw {
    pub fn new(dh: &smithay::reexports::wayland_server::DisplayHandle) -> Self {
        Self {
            shell: XWaylandShellState::new::<App>(dh),
            handle: None,
            wm: None,
            server: None,
            display: None,
            managed: Vec::new(),
            overrides: Vec::new(),
        }
    }

    pub fn running(&self) -> bool {
        self.server.is_some()
    }

    pub fn window_of(&self, x: &X11Surface) -> Option<WindowId> {
        self.managed.iter().find(|(m, _)| m == x).map(|(_, id)| *id)
    }

    pub fn surface_of(&self, id: WindowId) -> Option<&X11Surface> {
        self.managed.iter().find(|(_, w)| *w == id).map(|(m, _)| m)
    }
}

/// The X11 edges as the shell's frame zones.
fn zone(edge: ResizeEdge) -> leafy_shell::decor::Zone {
    use leafy_shell::decor::Zone;
    match edge {
        ResizeEdge::Top => Zone::T,
        ResizeEdge::Bottom => Zone::B,
        ResizeEdge::Left => Zone::L,
        ResizeEdge::Right => Zone::R,
        ResizeEdge::TopLeft => Zone::Tl,
        ResizeEdge::TopRight => Zone::Tr,
        ResizeEdge::BottomLeft => Zone::Bl,
        ResizeEdge::BottomRight => Zone::Br,
    }
}

fn rect_of(r: Rect) -> Rectangle<i32, Logical> {
    Rectangle::new((r.x.round() as i32, r.y.round() as i32).into(), ((r.w.round() as i32).max(1), (r.h.round() as i32).max(1)).into())
}

impl App {
    /// Start or stop Xwayland to match the setting. Called once a second and
    /// after the settings change.
    pub(crate) fn sync_xwayland(&mut self) {
        let want = self.shell.config.xwayland;
        if want == self.xw.running() {
            return;
        }
        let Some(handle) = self.xw.handle.clone() else { return };
        if !want {
            self.stop_xwayland(&handle);
            return;
        }
        let spawned = XWayland::spawn(
            &self.dh,
            None,
            std::iter::empty::<(String, String)>(),
            true,
            Stdio::null(),
            Stdio::null(),
            |_| (),
        );
        let (server, client) = match spawned {
            Ok(x) => x,
            Err(err) => {
                eprintln!("leafyui: Xwayland did not start ({err}); X11 apps stay off");
                self.shell.config.xwayland = false;
                return;
            }
        };
        let wm_handle = handle.clone();
        let inserted = handle.insert_source(server, move |event, _, app: &mut App| match event {
            XWaylandEvent::Ready { x11_socket, display_number } => match X11Wm::start_wm(wm_handle.clone(), x11_socket, client.clone()) {
                Ok(wm) => {
                    app.xw.wm = Some(wm);
                    app.xw.display = Some(display_number);
                    leafy_core::proc::set_x_display(Some(display_number));
                    if crate::session::is_hardware() {
                        crate::session::announce(&[format!("DISPLAY=:{display_number}")]);
                    }
                    eprintln!("leafyui: X11 apps on DISPLAY=:{display_number}");
                }
                Err(err) => eprintln!("leafyui: X11 window manager failed: {err}"),
            },
            XWaylandEvent::Error => {
                eprintln!("leafyui: Xwayland exited while starting");
                app.xw.server = None;
                app.shell.config.xwayland = false;
            }
        });
        match inserted {
            Ok(token) => self.xw.server = Some(token),
            Err(err) => eprintln!("leafyui: Xwayland not started: {err}"),
        }
    }

    fn stop_xwayland(&mut self, handle: &LoopHandle<'static, App>) {
        for (_, id) in std::mem::take(&mut self.xw.managed) {
            self.windows.retain(|(_, w)| *w != id);
            self.shell.wm.close(id);
        }
        self.xw.overrides.clear();
        self.xw.wm = None;
        if let Some(token) = self.xw.server.take() {
            // Dropping the server disconnects it: Xwayland exits, and with it
            // every X11 app.
            handle.remove(token);
        }
        self.xw.display = None;
        leafy_core::proc::set_x_display(None);
        self.client_dirty = true;
    }

    /// Tell X11 windows where they are and whether they are focused, as
    /// `sync_toplevels` does for Wayland windows.
    pub(crate) fn sync_x11(&mut self) {
        if self.xw.managed.is_empty() {
            return;
        }
        let wm = &self.shell.wm;
        self.xw.managed.retain(|(x, id)| x.alive() && wm.window(*id).is_some());
        let focused = wm.focused();
        let active = wm.active_workspace();
        let mut raise = None;
        for (x, id) in &self.xw.managed {
            let Some(w) = wm.window(*id) else { continue };
            let (width, height) = self.shell.asked_size(w);
            let want = rect_of(Rect::new(w.rect.x, w.rect.y, width, height));
            if x.geometry() != want {
                let _ = x.configure(want);
            }
            let activated = focused == Some(*id) && w.workspace == active && !w.minimized && !w.closing;
            if x.is_activated() != activated {
                let _ = x.set_activated(activated);
                if activated {
                    raise = Some(x.clone());
                }
            }
            if x.is_maximized() != w.maximized {
                let _ = x.set_maximized(w.maximized);
            }
            if x.is_fullscreen() != w.fullscreen {
                let _ = x.set_fullscreen(w.fullscreen);
            }
        }
        if let (Some(x), Some(xwm)) = (raise, self.xw.wm.as_mut()) {
            let _ = xwm.raise_window(&x);
        }
    }

    /// The X11 window becomes a window of the shell.
    fn manage_x11(&mut self, x: X11Surface) {
        if self.xw.window_of(&x).is_some() {
            return;
        }
        let geo = x.geometry();
        let class = x.class();
        let title = x.title();
        let id = self.shell.wm.open(if class.is_empty() { "x11" } else { &class }, &title);
        let parent = x
            .is_transient_for()
            .and_then(|p| self.xw.managed.iter().find(|(m, _)| m.window_id() == p).map(|(_, id)| *id));
        if parent.is_some() {
            self.shell.wm.set_transient(id, true);
        }
        if x.is_decorated() {
            self.shell.wm.set_csd(id, true);
        }
        let size = (geo.size.w > 1 && geo.size.h > 1).then(|| (geo.size.w as f32, geo.size.h as f32));
        self.shell.place_window(id, size);
        if x.is_fullscreen() {
            let screen = self.shell.screen_of(id);
            self.shell.wm.set_fullscreen(id, true, screen);
        } else if x.is_maximized() || (self.shell.config.theme.tablet_mode && parent.is_none()) {
            let work = self.shell.max_area_of(id);
            self.shell.wm.set_maximized(id, true, work);
        }
        self.xw.managed.push((x.clone(), id));
        if let Some(surface) = x.wl_surface() {
            self.tie_x11_surface(id, surface);
        }
        if let Some(w) = self.shell.wm.window(id) {
            let _ = x.configure(rect_of(w.rect));
        }
        self.client_dirty = true;
    }

    /// The X11 window's pixels arrived on a wl_surface: draw and focus it
    /// like any other window.
    fn tie_x11_surface(&mut self, id: WindowId, surface: WlSurface) {
        if !self.windows.iter().any(|(s, w)| *w == id && *s == surface) {
            self.windows.retain(|(_, w)| *w != id);
            self.windows.push((surface, id));
            self.client_dirty = true;
        }
    }

    fn forget_x11(&mut self, x: &X11Surface) {
        self.xw.overrides.retain(|o| o != x);
        if let Some(pos) = self.xw.managed.iter().position(|(m, _)| m == x) {
            let (_, id) = self.xw.managed.remove(pos);
            self.windows.retain(|(_, w)| *w != id);
            self.shell.wm.close(id);
        }
        self.client_dirty = true;
    }

    /// Ask an X11 window to close (WM_DELETE_WINDOW, or killed if it does
    /// not speak it). `false` when `id` is no X11 window.
    pub(crate) fn close_x11(&mut self, id: WindowId) -> bool {
        match self.xw.surface_of(id) {
            Some(x) => {
                let _ = x.close();
                true
            }
            None => false,
        }
    }

    /// Menus and tooltips of X11 apps on screen, topmost last: surface and
    /// where it goes.
    pub(crate) fn x11_overrides(&self) -> Vec<(WlSurface, (i32, i32))> {
        self.xw
            .overrides
            .iter()
            .filter(|o| o.is_mapped())
            .filter_map(|o| Some((o.wl_surface()?, (o.geometry().loc.x, o.geometry().loc.y))))
            .collect()
    }
}

impl XWaylandShellHandler for App {
    fn xwayland_shell_state(&mut self) -> &mut XWaylandShellState {
        &mut self.xw.shell
    }

    fn surface_associated(&mut self, _xwm: XwmId, wl_surface: WlSurface, surface: X11Surface) {
        if let Some(id) = self.xw.window_of(&surface) {
            self.tie_x11_surface(id, wl_surface);
        }
    }
}

impl XwmHandler for App {
    fn xwm_state(&mut self, _xwm: XwmId) -> &mut X11Wm {
        self.xw.wm.as_mut().expect("X11 events come only while the window manager runs")
    }

    fn new_window(&mut self, _xwm: XwmId, _window: X11Surface) {}

    fn new_override_redirect_window(&mut self, _xwm: XwmId, _window: X11Surface) {}

    fn map_window_request(&mut self, _xwm: XwmId, window: X11Surface) {
        if window.set_mapped(true).is_ok() {
            self.manage_x11(window);
            self.sync_x11();
        }
    }

    fn mapped_override_redirect_window(&mut self, _xwm: XwmId, window: X11Surface) {
        if !self.xw.overrides.contains(&window) {
            self.xw.overrides.push(window);
        }
        self.client_dirty = true;
    }

    fn unmapped_window(&mut self, _xwm: XwmId, window: X11Surface) {
        if !window.is_override_redirect() {
            let _ = window.set_mapped(false);
        }
        self.forget_x11(&window);
    }

    fn destroyed_window(&mut self, _xwm: XwmId, window: X11Surface) {
        self.forget_x11(&window);
    }

    fn configure_request(
        &mut self,
        _xwm: XwmId,
        window: X11Surface,
        x: Option<i32>,
        y: Option<i32>,
        w: Option<u32>,
        h: Option<u32>,
        _reorder: Option<Reorder>,
    ) {
        let mut geo = window.geometry();
        match self.xw.window_of(&window) {
            // Not ours yet: it may be where and as big as it likes.
            None => {
                if let Some(x) = x {
                    geo.loc.x = x;
                }
                if let Some(y) = y {
                    geo.loc.y = y;
                }
                if let Some(w) = w {
                    geo.size.w = w as i32;
                }
                if let Some(h) = h {
                    geo.size.h = h as i32;
                }
                let _ = window.configure(geo);
            }
            // A floating window may change its size; the shell keeps the
            // position (and any tiled or maximized size).
            Some(id) => {
                let free = self.shell.wm.window(id).is_some_and(|win| win.floating && !win.maximized && !win.fullscreen);
                if let (true, Some(win)) = (free, self.shell.wm.window(id)) {
                    let r = win.rect;
                    let (nw, nh) = (w.map_or(r.w, |v| v as f32), h.map_or(r.h, |v| v as f32));
                    self.shell.wm.set_rect(id, Rect::new(r.x, r.y, nw.max(1.0), nh.max(1.0)));
                }
                if let Some(win) = self.shell.wm.window(id) {
                    let _ = window.configure(rect_of(win.rect));
                }
            }
        }
    }

    fn configure_notify(&mut self, _xwm: XwmId, _window: X11Surface, _geometry: Rectangle<i32, Logical>, _above: Option<X11Window>) {
        self.client_dirty = true;
    }

    fn property_notify(&mut self, _xwm: XwmId, window: X11Surface, property: WmWindowProperty) {
        let Some(id) = self.xw.window_of(&window) else { return };
        match property {
            WmWindowProperty::Title => {
                self.shell.wm.set_title(id, &window.title());
            }
            WmWindowProperty::Class => {
                self.shell.wm.set_app_id(id, &window.class());
            }
            WmWindowProperty::MotifHints => {
                self.shell.wm.set_csd(id, window.is_decorated());
            }
            _ => {}
        }
    }

    fn maximize_request(&mut self, _xwm: XwmId, window: X11Surface) {
        if let Some(id) = self.xw.window_of(&window) {
            let work = self.shell.max_area_of(id);
            self.shell.wm.set_maximized(id, true, work);
            self.sync_x11();
        }
    }

    fn unmaximize_request(&mut self, _xwm: XwmId, window: X11Surface) {
        if let Some(id) = self.xw.window_of(&window) {
            let work = self.shell.work_area_of(id);
            self.shell.wm.set_maximized(id, false, work);
            self.sync_x11();
        }
    }

    fn fullscreen_request(&mut self, _xwm: XwmId, window: X11Surface) {
        if let Some(id) = self.xw.window_of(&window) {
            let screen = self.shell.screen_of(id);
            self.shell.wm.set_fullscreen(id, true, screen);
            self.sync_x11();
        }
    }

    fn unfullscreen_request(&mut self, _xwm: XwmId, window: X11Surface) {
        if let Some(id) = self.xw.window_of(&window) {
            let screen = self.shell.screen_of(id);
            self.shell.wm.set_fullscreen(id, false, screen);
            self.sync_x11();
        }
    }

    fn minimize_request(&mut self, _xwm: XwmId, window: X11Surface) {
        if let Some(id) = self.xw.window_of(&window) {
            self.shell.wm.set_minimized(id, true);
        }
    }

    fn unminimize_request(&mut self, _xwm: XwmId, window: X11Surface) {
        if let Some(id) = self.xw.window_of(&window) {
            self.shell.wm.set_minimized(id, false);
            self.shell.wm.focus(id);
        }
    }

    fn resize_request(&mut self, _xwm: XwmId, window: X11Surface, _button: u32, edge: ResizeEdge) {
        if let Some(id) = self.xw.window_of(&window) {
            self.drag_window(id, Some(zone(edge)));
        }
    }

    fn move_request(&mut self, _xwm: XwmId, window: X11Surface, _button: u32) {
        if let Some(id) = self.xw.window_of(&window) {
            self.drag_window(id, None);
        }
    }
}

smithay::delegate_xwayland_shell!(App);
