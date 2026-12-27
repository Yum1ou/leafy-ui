//! Surface Pen (and any Wacom-style stylus) for the shell and the apps.
//!
//! An app that speaks `tablet-v2` (Krita, GIMP, Xournal++, Inkscape, GTK
//! and Qt apps, Firefox, Chromium) gets the pen as a pen: pressure, tilt,
//! distance, the eraser end and the barrel buttons. Every other app, and
//! the shell itself, get it as a mouse: the tip clicks, the barrel button is
//! the right button (like Windows), the second button the middle one. That
//! is what sway does too: a client that never asked for tablets is never
//! sent tablet events it would drop.

use smithay::backend::input::{ButtonState, TabletToolDescriptor};
use smithay::input::pointer::MotionEvent;
use smithay::reexports::wayland_protocols::wp::tablet::zv2::server::{
    zwp_tablet_manager_v2::{self, ZwpTabletManagerV2},
    zwp_tablet_seat_v2::ZwpTabletSeatV2,
    zwp_tablet_tool_v2::ZwpTabletToolV2,
    zwp_tablet_v2::ZwpTabletV2,
};
use smithay::reexports::wayland_server::backend::ClientId;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::wayland_server::{Client, DataInit, Dispatch, DisplayHandle, Resource};
use smithay::utils::{Logical, Point, SERIAL_COUNTER};
use smithay::wayland::tablet_manager::{
    TabletDescriptor, TabletManagerState, TabletSeatTrait, TabletSeatUserData, TabletToolUserData, TabletUserData,
};

use leafy_shell::Action;

use crate::App;

/// `BTN_STYLUS`, `BTN_STYLUS2`, `BTN_STYLUS3` (linux/input-event-codes.h).
const BTN_STYLUS: u32 = 0x14b;
const BTN_STYLUS2: u32 = 0x14c;
const BTN_STYLUS3: u32 = 0x149;
const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
const BTN_MIDDLE: u32 = 0x112;

/// What the pen reported besides its position (only what changed).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct PenAxes {
    pub pressure: Option<f64>,
    pub distance: Option<f64>,
    pub tilt: Option<(f64, f64)>,
    pub rotation: Option<f64>,
    pub slider: Option<f64>,
    pub wheel: Option<(f64, i32)>,
}

/// The pen's state between events.
#[derive(Default)]
pub(crate) struct Pen {
    /// Clients that asked for tablet events (bound a tablet seat).
    pub clients: Vec<ClientId>,
    /// The surface the pen talks to as a pen, and where its origin is.
    native: Option<(WlSurface, Point<f64, Logical>)>,
    /// The tip went down in a client as a pen: it stays there (strokes that
    /// leave the canvas keep drawing) until the tip lifts.
    native_down: bool,
    /// The tip went down as a mouse button (shell or a plain client).
    emulated_down: bool,
    /// The tip went down in one of Leafy's windows, as a finger: it scrolls
    /// and flings lists, and drags sliders.
    finger: Option<(f64, f64)>,
    tablet: Option<TabletDescriptor>,
    tool: Option<TabletToolDescriptor>,
}

/// The pen button as a mouse button, for clients without tablet support.
pub(crate) fn emulated_button(code: u32) -> u32 {
    match code {
        BTN_STYLUS => BTN_RIGHT,
        BTN_STYLUS2 | BTN_STYLUS3 => BTN_MIDDLE,
        other => other,
    }
}

/// The touch point a pen uses (fingers count from 0).
const PEN_SLOT: u32 = 60;

impl App {
    /// One of Leafy's own windows under (`x`, `y`), and no shell UI over it.
    fn leafy_window_at(&self, x: f64, y: f64) -> bool {
        if self.shell.lock.open || self.shell.captures_pointer(x as f32, y as f32) {
            return false;
        }
        let Some((Some(id), _, _)) = self.surface_at(x, y) else { return false };
        self.shell.wm.window(id).is_some_and(|w| w.app_id.starts_with("leafy-"))
    }

    pub(crate) fn pen_tablet_added(&mut self, desc: TabletDescriptor) {
        let dh = self.dh.clone();
        self.seat.tablet_seat().add_tablet::<App>(&dh, &desc);
    }

    pub(crate) fn pen_tablet_removed(&mut self, desc: &TabletDescriptor) {
        self.seat.tablet_seat().remove_tablet(desc);
        if self.pen.tablet.as_ref() == Some(desc) {
            self.pen.tablet = None;
            self.pen.native = None;
            self.pen.native_down = false;
        }
    }

    fn accepts_tablet(&self, surface: &WlSurface) -> bool {
        surface.client().is_some_and(|c| self.pen.clients.contains(&c.id()))
    }

    /// Where the pen would talk as a pen: over a client that takes tablet
    /// events, not over shell UI, not on the lock screen.
    fn pen_target(&self, x: f64, y: f64) -> Option<(WlSurface, Point<f64, Logical>)> {
        if self.shell.lock.open || self.shell.captures_pointer(x as f32, y as f32) {
            return None;
        }
        let (_, surface, origin) = self.surface_at(x, y)?;
        self.accepts_tablet(&surface).then_some((surface, origin))
    }

    /// The pen came near the screen or moved over it, at (`x`, `y`) in
    /// global logical pixels.
    pub(crate) fn pen_motion(
        &mut self,
        tablet: TabletDescriptor,
        tool: TabletToolDescriptor,
        x: f64,
        y: f64,
        axes: PenAxes,
        time: u32,
    ) {
        self.touching = false;
        if self.pen.finger.is_some() {
            self.pen.finger = Some((x, y));
            self.touch_motion(Some(PEN_SLOT).into(), x, y, time);
            self.touch_frame();
            return;
        }
        let dh = self.dh.clone();
        let seat = self.seat.tablet_seat();
        let handle = seat.add_tool::<App>(self, &dh, &tool);
        let tablet_handle = seat.get_tablet(&tablet);
        self.pen.tablet = Some(tablet);
        self.pen.tool = Some(tool);
        let pos = Point::from((x, y));
        // A stroke stays on the surface it started on; otherwise the target
        // follows the pen, and shell UI or a plain app take it as a mouse.
        let target = if self.pen.native_down {
            self.pen.native.clone()
        } else if self.pen.emulated_down {
            None
        } else {
            self.pen_target(x, y)
        };
        let Some(tablet_handle) = tablet_handle else {
            self.pointer_motion(x, y, time);
            return;
        };
        match target {
            Some(focus) => {
                if self.pen.native.is_none() {
                    // Over this app it is a pen now: the mouse pointer leaves
                    // it, so it sees one device, not two.
                    if let Some(pointer) = self.seat.get_pointer() {
                        pointer.motion(self, None, &MotionEvent { location: pos, serial: SERIAL_COUNTER.next_serial(), time });
                        pointer.frame(self);
                    }
                }
                self.shell.pointer_move(x as f32, y as f32);
                if let Some(p) = axes.pressure {
                    handle.pressure(p);
                }
                if let Some(d) = axes.distance {
                    handle.distance(d);
                }
                if let Some(t) = axes.tilt {
                    handle.tilt(t);
                }
                if let Some(r) = axes.rotation {
                    handle.rotation(r);
                }
                if let Some(s) = axes.slider {
                    handle.slider_position(s);
                }
                if let Some((deg, clicks)) = axes.wheel {
                    handle.wheel(deg, clicks);
                }
                handle.motion(pos, Some(focus.clone()), &tablet_handle, SERIAL_COUNTER.next_serial(), time);
                self.pen.native = Some(focus);
            }
            None => {
                if self.pen.native.take().is_some() {
                    handle.proximity_out(time);
                }
                self.pointer_motion(x, y, time);
            }
        }
    }

    /// The pen left the screen's range.
    pub(crate) fn pen_away(&mut self, time: u32) {
        if let Some(tool) = self.pen.tool.as_ref().and_then(|t| self.seat.tablet_seat().get_tool(t)) {
            if self.pen.native.take().is_some() {
                tool.proximity_out(time);
            }
        }
        self.pen.native_down = false;
        if self.pen.finger.take().is_some() {
            self.touch_up(Some(PEN_SLOT).into(), time);
            self.touch_frame();
        }
        if std::mem::take(&mut self.pen.emulated_down) {
            // Lifted out of range without a tip-up: release the button.
            let (x, y) = self.shell.pointer.unwrap_or((0.0, 0.0));
            let _ = self.pointer_button(x as f64, y as f64, BTN_LEFT, false, time);
        }
    }

    /// The tip touched (`down`) or left the screen at (`x`, `y`).
    pub(crate) fn pen_tip(&mut self, x: f64, y: f64, down: bool, time: u32) -> Option<Action> {
        let tool = self.pen.tool.as_ref().and_then(|t| self.seat.tablet_seat().get_tool(t));
        if down {
            if let (Some(tool), Some((surface, _))) = (tool.as_ref(), self.pen.native.clone()) {
                // A pen stroke in an app: it gets the focus like a click
                // (and a tap into its text field brings the keyboard up).
                self.tapped_at = Some(std::time::Instant::now());
                if let Some(id) = self.window_id_of(&surface) {
                    self.shell.wm.focus(id);
                    self.shell.wm.raise(id);
                    self.sync_keyboard_focus();
                }
                tool.tip_down(SERIAL_COUNTER.next_serial(), time);
                self.pen.native_down = true;
                return None;
            }
            if self.leafy_window_at(x, y) {
                self.pen.finger = Some((x, y));
                let input = self.last_input;
                let action = self.touch_down(Some(PEN_SLOT).into(), x, y, time);
                self.touch_frame();
                self.last_input = input;
                // The pointer stays in sight, unlike under a finger.
                self.touching = false;
                return action;
            }
            self.pen.emulated_down = true;
            return self.pointer_button(x, y, BTN_LEFT, true, time);
        }
        if self.pen.finger.take().is_some() {
            self.touch_up(Some(PEN_SLOT).into(), time);
            self.touch_frame();
            return None;
        }
        if std::mem::take(&mut self.pen.native_down) {
            if let Some(tool) = tool {
                tool.tip_up(time);
            }
            return None;
        }
        if std::mem::take(&mut self.pen.emulated_down) {
            return self.pointer_button(x, y, BTN_LEFT, false, time);
        }
        None
    }

    /// A barrel button.
    pub(crate) fn pen_button(&mut self, x: f64, y: f64, code: u32, pressed: bool, time: u32) -> Option<Action> {
        if self.pen.native.is_some() {
            if let Some(tool) = self.pen.tool.as_ref().and_then(|t| self.seat.tablet_seat().get_tool(t)) {
                let state = if pressed { ButtonState::Pressed } else { ButtonState::Released };
                tool.button(code, state, SERIAL_COUNTER.next_serial(), time);
                return None;
            }
        }
        self.pointer_button(x, y, emulated_button(code), pressed, time)
    }
}

impl smithay::wayland::tablet_manager::TabletSeatHandler for App {
    fn tablet_tool_image(&mut self, _tool: &TabletToolDescriptor, image: smithay::input::pointer::CursorImageStatus) {
        // The app's cursor for the pen (a brush outline is drawn by the app
        // itself; it usually asks for a crosshair or hides ours).
        use smithay::input::pointer::{CursorIcon, CursorImageStatus};
        self.cursor_hidden = matches!(image, CursorImageStatus::Hidden);
        self.cursor_icon = match image {
            CursorImageStatus::Named(icon) => icon,
            _ => CursorIcon::Default,
        };
    }
}

/// `get_tablet_seat` marks the client as one that takes tablet events.
impl Dispatch<ZwpTabletManagerV2, ()> for App {
    fn request(
        state: &mut Self,
        client: &Client,
        resource: &ZwpTabletManagerV2,
        request: zwp_tablet_manager_v2::Request,
        data: &(),
        dh: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        if matches!(request, zwp_tablet_manager_v2::Request::GetTabletSeat { .. }) {
            let id = client.id();
            // Clients that are gone leave the list here.
            state.pen.clients.retain(|c| dh.backend_handle().get_client_credentials(c.clone()).is_ok());
            if !state.pen.clients.contains(&id) {
                state.pen.clients.push(id);
            }
        }
        <TabletManagerState as Dispatch<ZwpTabletManagerV2, (), Self>>::request(
            state, client, resource, request, data, dh, data_init,
        );
    }
}

smithay::reexports::wayland_server::delegate_global_dispatch!(App: [ZwpTabletManagerV2: ()] => TabletManagerState);
smithay::reexports::wayland_server::delegate_dispatch!(App: [ZwpTabletSeatV2: TabletSeatUserData] => TabletManagerState);
smithay::reexports::wayland_server::delegate_dispatch!(App: [ZwpTabletToolV2: TabletToolUserData] => TabletManagerState);
smithay::reexports::wayland_server::delegate_dispatch!(App: [ZwpTabletV2: TabletUserData] => TabletManagerState);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_barrel_buttons_are_the_right_and_middle_mouse_buttons() {
        assert_eq!(emulated_button(BTN_STYLUS), BTN_RIGHT);
        assert_eq!(emulated_button(BTN_STYLUS2), BTN_MIDDLE);
        assert_eq!(emulated_button(BTN_STYLUS3), BTN_MIDDLE);
        assert_eq!(emulated_button(BTN_LEFT), BTN_LEFT);
    }
}
