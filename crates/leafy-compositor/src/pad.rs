//! The gamepad: the Guide button opens the console screen, there the pad
//! walks over it, and on the desktop it can be a mouse (`[theme] gamepad`).
//! Reading it is `leafy_shell::gamepad`; stopping a game `leafy_shell::freeze`.

use crate::macros::What;
use crate::App;
use leafy_core::state::WindowId;
use leafy_shell::freeze;
use leafy_shell::gamepad::{Button, Dir, Event, Mode, Reader};
use smithay::reexports::wayland_server::Resource;

#[derive(Default)]
pub(crate) struct Pad {
    reader: Option<Reader>,
    tried: bool,
    /// Wakes the event loop (none in a window: that loop never sleeps long).
    pub(crate) waker: Option<std::sync::Arc<dyn Fn() + Send + Sync>>,
    /// The window with the focus and whether it is a game.
    front: Option<(Option<WindowId>, bool, bool)>,
}

/// No game stays stopped when the compositor goes away.
impl Drop for Pad {
    fn drop(&mut self) {
        freeze::thaw();
    }
}

/// evdev codes of the mouse buttons and keys the pad stands for.
const LEFT: u32 = 0x110;
const RIGHT: u32 = 0x111;
const MIDDLE: u32 = 0x112;

/// Key code and keysym.
fn arrow(d: Dir) -> (u32, u32) {
    match d {
        Dir::Up => (103, 0xff52),
        Dir::Down => (108, 0xff54),
        Dir::Left => (105, 0xff51),
        Dir::Right => (106, 0xff53),
    }
}

impl App {
    fn pad_mode(&mut self) -> Mode {
        if self.shell.lock.open || self.shell.auth.open {
            return Mode::Quiet;
        }
        if self.shell.console.open {
            return Mode::Menu;
        }
        if !self.shell.config.theme.gamepad {
            return Mode::Quiet;
        }
        // A game has the pad for itself.
        let focus = self.shell.wm.focused();
        let full = focus.and_then(|id| self.shell.wm.windows().iter().find(|w| w.id == id)).is_some_and(|w| w.fullscreen);
        let game = match self.pad.front {
            Some((id, f, game)) if id == focus && f == full => game,
            _ => {
                let game = self.shell.game_in_front().is_some();
                self.pad.front = Some((focus, full, game));
                game
            }
        };
        if game { Mode::Quiet } else { Mode::Mouse }
    }

    /// What the pad did since the last time. Returns the pointer's place when
    /// something happened.
    pub(crate) fn run_pad(&mut self, pointer: (f64, f64)) -> Option<(f64, f64)> {
        let theme = &self.shell.config.theme;
        let speed = theme.pad_speed;
        if !(theme.pad_menu || theme.gamepad) {
            self.pad.reader = None;
            self.pad.tried = false;
            return None;
        }
        if self.pad.reader.is_none() && !std::mem::replace(&mut self.pad.tried, true) && !cfg!(test) {
            let waker = self.pad.waker.clone().unwrap_or_else(|| std::sync::Arc::new(|| {}));
            self.pad.reader = Reader::start(waker);
        }
        self.pad.reader.as_ref()?;
        let mode = self.pad_mode();
        let reader = self.pad.reader.as_ref()?;
        reader.set(mode, speed);
        let mut events = Vec::new();
        while let Some(e) = reader.next() {
            events.push(e);
        }
        if events.is_empty() {
            return None;
        }
        let mut at = pointer;
        for e in events {
            self.pad_event(e, &mut at);
        }
        Some(at)
    }

    pub(crate) fn pad_event(&mut self, event: Event, at: &mut (f64, f64)) {
        if let Event::Pads(names) = &event {
            self.shell.console.sony = names.first().map(|n| leafy_shell::gamepad::is_playstation(n));
            return;
        }
        // The lock screen is not worked from a pad.
        if self.shell.lock.open || self.shell.auth.open {
            return;
        }
        if event == Event::Guide {
            if self.shell.config.theme.pad_menu {
                self.shell.toggle_console();
            }
            return;
        }
        if self.shell.console.open {
            let action = match event {
                Event::Nav(d) => self.shell.console_nav(d),
                Event::Button(b, true) => self.shell.console_pad(b),
                _ => None,
            };
            self.shell.pending_actions.extend(action);
            return;
        }
        if !self.shell.config.theme.gamepad {
            return;
        }
        match event {
            Event::Move(dx, dy) => self.fake(What::Move(at.0 + dx as f64, at.1 + dy as f64), at),
            Event::Scroll(dy) => self.pad_scroll(*at, dy),
            Event::Nav(d) => self.pad_key(arrow(d), at),
            Event::Button(b, down) => match b {
                Button::A | Button::Rt => self.fake(What::Button(LEFT, down), at),
                Button::X | Button::Lt => self.fake(What::Button(RIGHT, down), at),
                Button::R3 => self.fake(What::Button(MIDDLE, down), at),
                Button::B if down => self.pad_key((1, 0xff1b), at),
                Button::Y if down => {
                    if self.shell.search_panel.open {
                        self.shell.close_search();
                    } else {
                        self.shell.open_search();
                    }
                }
                Button::Start if down => {
                    if self.shell.launcher.open {
                        self.shell.close_launcher();
                    } else {
                        self.shell.open_launcher();
                    }
                }
                Button::Select if down => {
                    if self.shell.cc.open {
                        self.shell.cc.close();
                    } else {
                        self.shell.open_cc();
                    }
                }
                Button::Lb | Button::Rb if down => {
                    let to = leafy_shell::scroll::next_workspace(self.shell.wm.active_workspace(), self.shell.wm.workspace_count(), if b == Button::Rb { 1 } else { -1 });
                    self.shell.wm.switch_workspace(to);
                }
                _ => {}
            },
            Event::Pads(_) | Event::Guide => {}
        }
    }

    /// One press of a key: to an open panel of the shell, else to the app.
    fn pad_key(&mut self, (code, keysym): (u32, u32), at: &mut (f64, f64)) {
        if self.shell.overlay_open() {
            if let leafy_shell::shell::Key::Run(action) = self.shell.key(keysym, true) {
                self.shell.pending_actions.push(action);
            }
            self.shell.key(keysym, false);
        } else {
            self.fake(What::Key(code, true), at);
            self.fake(What::Key(code, false), at);
        }
    }

    fn pad_scroll(&mut self, at: (f64, f64), notches: f32) {
        use smithay::backend::input::{Axis, AxisSource};
        if self.shell.scroll(at.0 as f32, at.1 as f32, notches) {
            return;
        }
        let Some(pointer) = self.seat.get_pointer() else { return };
        let time = self.start_time.elapsed().as_millis() as u32;
        let frame = smithay::input::pointer::AxisFrame::new(time).source(AxisSource::Continuous).value(Axis::Vertical, notches as f64 * 15.0);
        pointer.axis(self, frame);
        pointer.frame(self);
    }

    /// Stop the game in window `id`.
    pub(crate) fn freeze_window(&mut self, id: WindowId) {
        let pid = match self.xw.surface_of(id) {
            Some(x) => x.pid().or_else(|| x.get_client_pid().ok()).map(|p| p as i32),
            None => self.surface_of_window(id).and_then(|s| s.client()).and_then(|c| c.get_credentials(&self.dh).ok()).map(|c| c.pid),
        };
        let stopped = self.shell.console.open && pid.is_some_and(freeze::stop);
        self.shell.console.frozen = stopped;
    }
}
