//! Window/workspace model.
//!
//! Deliberately data-only: the compositor owns protocol objects and surfaces,
//! this owns the *arrangement*, so it can be unit-tested, serialised for
//! session restore and read by the UI without touching Wayland state.
//!
//! Windows are stored in a `Vec` and looked up linearly. A desktop has tens of
//! windows, not thousands; a `HashMap` would cost more memory than it saves.

use crate::layout::Rect;
use crate::spring::{tokens, Spring, SpringState};

pub type WindowId = u64;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowStyle {
    /// Scale-and-fade from just above the final size (macOS-like).
    Macos,
    /// Fade with a larger scale and upward travel (Android-like).
    Android,
    /// Small scale, short horizontal travel and fade: between the two.
    Hybrid,
}

impl WindowStyle {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "macos" | "mac" | "gentle" => WindowStyle::Macos,
            "android" | "expressive" => WindowStyle::Android,
            "hybrid" | "leafy" | "balanced" => WindowStyle::Hybrid,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            WindowStyle::Macos => "macos",
            WindowStyle::Android => "android",
            WindowStyle::Hybrid => "hybrid",
        }
    }
}

/// Per-window animation output, consumed by the compositor or the software
/// painter. `velocity` is the spring velocity of the appear animation; motion
/// blur offsets ghost frames by it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowTransform {
    pub scale: f32,
    pub dx: f32,
    pub dy: f32,
    pub alpha: f32,
    pub velocity: f32,
}

impl WindowTransform {
    pub const IDENTITY: WindowTransform = WindowTransform {
        scale: 1.0,
        dx: 0.0,
        dy: 0.0,
        alpha: 1.0,
        velocity: 0.0,
    };

    /// The same transform reflected across a screen edge, used for the trailing
    /// motion-blur copy (cheap: no extra buffers).
    pub fn trail(&self, strength: f32) -> WindowTransform {
        let offset = (self.velocity * 0.0035 * strength).clamp(-14.0, 14.0);
        WindowTransform {
            scale: self.scale,
            dx: self.dx + offset,
            dy: self.dy + offset * 0.4,
            alpha: self.alpha * 0.22,
            velocity: self.velocity,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    pub id: WindowId,
    pub app_id: String,
    pub title: String,
    pub workspace: u8,
    pub rect: Rect,
    /// Saved geometry for restore from maximized (Glitter snap/max toggle).
    pub saved_rect: Rect,
    pub floating: bool,
    pub fullscreen: bool,
    pub maximized: bool,
    pub minimized: bool,
    pub urgent: bool,
    /// True when the window is a dialog/popup that should not be tiled or
    /// listed in the taskbar.
    pub transient: bool,
    /// 0 → hidden, 1 → fully shown.
    pub appear: SpringState,
    /// 1 → normal, 0 → minimized/restoring.
    pub shrink: SpringState,
    /// Closing windows animate out and are then removed.
    pub closing: bool,
    /// The app draws its own title bar and border (an X11 app that asked
    /// for no window-manager frame): the shell adds none.
    pub csd: bool,
}

impl Window {
    pub fn is_visible(&self, active_workspace: u8) -> bool {
        self.workspace == active_workspace && !self.minimized && !self.closing
    }

    /// Scale, travel and opacity for the current frame.
    pub fn transform(&self, style: WindowStyle) -> WindowTransform {
        let p = self.appear.position.clamp(0.0, 1.0);
        let s = self.shrink.position.clamp(0.0, 1.0);
        let (scale, dx, dy) = match style {
            WindowStyle::Macos => (0.92 + 0.08 * p, 0.0, (1.0 - p) * 10.0),
            WindowStyle::Android => (0.85 + 0.15 * p, 0.0, (1.0 - p) * 34.0),
            WindowStyle::Hybrid => (0.94 + 0.06 * p, (1.0 - p) * 26.0, (1.0 - p) * 8.0),
        };
        WindowTransform {
            scale: (scale * (0.86 + 0.14 * s)).max(0.01),
            dx,
            dy: dy + (1.0 - s) * 70.0,
            alpha: (p * s).clamp(0.0, 1.0),
            velocity: self.appear.velocity,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Workspace {
    pub id: u8,
    pub name: String,
    pub windows: Vec<WindowId>,
}

impl Workspace {
    pub fn new(id: u8) -> Self {
        Self {
            id,
            name: id.to_string(),
            windows: Vec::new(),
        }
    }
}

/// How windows are arranged on the active workspace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowMode {
    /// Free placement with a cascade for new windows.
    Floating,
    /// Dwindle: every split halves the longer axis, focused window kept in view.
    Tiling,
    /// One column per window; columns scroll horizontally as focus moves.
    Scrolling,
}

impl WindowMode {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "floating" | "float" => WindowMode::Floating,
            "tiling" | "tile" => WindowMode::Tiling,
            "scrolling" | "scroll" => WindowMode::Scrolling,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            WindowMode::Floating => "floating",
            WindowMode::Tiling => "tiling",
            WindowMode::Scrolling => "scrolling",
        }
    }
}

/// Geometry options for [`Wm::arrange`]. Logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Arrange {
    pub gap: f32,
    /// Space kept free around the whole work area.
    pub outer: f32,
    /// Column width as a fraction of the work area (scrolling mode).
    pub scroll_ratio: f32,
    /// Width of the window frame on the left, right and bottom. A window's
    /// `rect` is its client area; the shell draws the frame *around* it.
    pub frame_side: f32,
    /// Height of the title bar above the client area. Placed rectangles are
    /// shrunk by the frame so the whole frame — title bar included — fits in
    /// the slot (and below the top bar) instead of sticking out of it.
    pub frame_top: f32,
}

impl Default for Arrange {
    fn default() -> Self {
        Self {
            gap: 8.0,
            outer: 8.0,
            scroll_ratio: 0.58,
            frame_side: 0.0,
            frame_top: 0.0,
        }
    }
}

impl Arrange {
    /// The same options with the window frame accounted for.
    pub fn with_frame(mut self, side: f32, top: f32) -> Self {
        self.frame_side = side.max(0.0);
        self.frame_top = top.max(0.0);
        self
    }

    /// The client rectangle that leaves room for the frame inside `slot`.
    pub fn client_in(&self, slot: Rect) -> Rect {
        let w = (slot.w - 2.0 * self.frame_side).max(64.0);
        let h = (slot.h - self.frame_top - self.frame_side).max(48.0);
        Rect::new(slot.x + self.frame_side, slot.y + self.frame_top, w, h)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

impl Direction {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "left" | "prev" => Direction::Left,
            "right" | "next" => Direction::Right,
            "up" => Direction::Up,
            "down" => Direction::Down,
            _ => return None,
        })
    }
}

/// A window stands on whole pixels, as its picture does: on a fraction of
/// one a line showed between it and its frame.
fn whole(r: Rect) -> Rect {
    let (x, y) = (r.x.round(), r.y.round());
    Rect::new(x, y, (r.x + r.w).round() - x, (r.y + r.h).round() - y)
}

/// The arrangement model.
#[derive(Clone, Debug)]
pub struct Wm {
    workspaces: Vec<Workspace>,
    windows: Vec<Window>,
    /// Most-recently-focused first.
    history: Vec<WindowId>,
    active: u8,
    next_id: WindowId,
    /// Maximum windows kept in the focus history.
    history_limit: usize,
    mode: WindowMode,
    /// When false, windows appear instantly (accessibility / reduce motion).
    pub animations: bool,
}

impl Default for Wm {
    fn default() -> Self {
        Self::new(4)
    }
}

impl Wm {
    pub fn new(workspace_count: u8) -> Self {
        let count = workspace_count.clamp(1, 32);
        Self {
            workspaces: (1..=count).map(Workspace::new).collect(),
            windows: Vec::new(),
            history: Vec::new(),
            active: 1,
            next_id: 1,
            history_limit: 16,
            mode: WindowMode::Floating,
            animations: true,
        }
    }

    /// More or fewer desktops; windows of a removed one go to the last left.
    pub fn set_count(&mut self, count: u8) {
        let count = count.clamp(1, 32);
        if count == self.workspace_count() {
            return;
        }
        let moved: Vec<WindowId> = self.windows.iter().filter(|w| w.workspace > count).map(|w| w.id).collect();
        for id in moved {
            self.move_to_workspace(id, count);
        }
        self.workspaces.retain(|w| w.id <= count);
        for id in self.workspace_count() + 1..=count {
            self.workspaces.push(Workspace::new(id));
        }
        self.active = self.active.min(count);
    }

    pub fn mode(&self) -> WindowMode {
        self.mode
    }

    pub fn set_mode(&mut self, mode: WindowMode) {
        self.mode = mode;
    }

    /// Re-tile every non-floating window on the active workspace.
    pub fn arrange(&mut self, area: Rect, opts: Arrange) {
        let ids: Vec<WindowId> = self
            .workspaces
            .iter()
            .find(|w| w.id == self.active)
            .map(|w| w.windows.clone())
            .unwrap_or_default()
            .into_iter()
            .filter(|id| {
                self.window(*id).map_or(false, |w| {
                    !w.minimized && !w.transient && !w.floating && !w.maximized && !w.fullscreen
                })
            })
            .collect();
        if ids.is_empty() {
            return;
        }
        let inner = Rect::new(
            area.x + opts.outer,
            area.y + opts.outer,
            (area.w - opts.outer * 2.0).max(1.0),
            (area.h - opts.outer * 2.0).max(1.0),
        );
        match self.mode {
            WindowMode::Floating => {
                // Existing rects are user-owned; only place windows that have
                // never been positioned (e.g. restored sessions).
                let mut step = 0.0;
                for id in ids {
                    let needs_place = self.window(id).map_or(false, |w| w.rect.is_empty());
                    if needs_place {
                        // `w`/`h` is the whole frame; the client area is
                        // what is left inside it.
                        let w = (inner.w * 0.62).min(1100.0);
                        let h = (inner.h * 0.62).min(800.0);
                        let slot =
                            Rect::new(inner.x + step, inner.y + step, w, h).clamp_inside(inner);
                        self.set_rect(id, opts.client_in(slot));
                        step += 28.0;
                    }
                }
            }
            WindowMode::Tiling => {
                let mut placed = Vec::new();
                dwindle(&ids, inner, opts.gap, &mut placed);
                for (id, rect) in placed {
                    self.set_rect(id, opts.client_in(rect));
                }
            }
            WindowMode::Scrolling => {
                let focus_index = self
                    .focused()
                    .and_then(|f| ids.iter().position(|id| *id == f))
                    .unwrap_or(0);
                let col_w = (inner.w * opts.scroll_ratio).max(240.0);
                for (index, id) in ids.iter().enumerate() {
                    let offset = (index as f32 - focus_index as f32) * (col_w + opts.gap);
                    let rect = Rect::new(inner.x + offset, inner.y, col_w, inner.h);
                    self.set_rect(*id, opts.client_in(rect));
                }
            }
        }
    }

    pub fn workspace_count(&self) -> u8 {
        self.workspaces.len() as u8
    }

    pub fn active_workspace(&self) -> u8 {
        self.active
    }

    pub fn workspaces(&self) -> &[Workspace] {
        &self.workspaces
    }

    pub fn windows(&self) -> &[Window] {
        &self.windows
    }

    pub fn window(&self, id: WindowId) -> Option<&Window> {
        self.windows.iter().find(|w| w.id == id)
    }

    pub fn window_mut(&mut self, id: WindowId) -> Option<&mut Window> {
        self.windows.iter_mut().find(|w| w.id == id)
    }

    pub fn focused(&self) -> Option<WindowId> {
        self.history.first().copied()
    }

    /// Windows on the active workspace, bottom-to-top order.
    pub fn active_windows(&self) -> impl Iterator<Item = &Window> {
        let active = self.active;
        self.workspaces
            .iter()
            .find(|w| w.id == active)
            .into_iter()
            .flat_map(|w| w.windows.iter())
            .filter_map(move |id| {
                self.windows
                    .iter()
                    .find(|win| win.id == *id && win.is_visible(active))
            })
    }

    pub fn open(&mut self, app_id: &str, title: &str) -> WindowId {
        let id = self.next_id;
        self.next_id += 1;
        self.windows.push(Window {
            id,
            app_id: app_id.to_string(),
            title: title.to_string(),
            workspace: self.active,
            rect: Rect::default(),
            saved_rect: Rect::default(),
            floating: false,
            fullscreen: false,
            maximized: false,
            minimized: false,
            urgent: false,
            transient: false,
            appear: if self.animations {
                SpringState::at(0.0)
            } else {
                SpringState::at(1.0)
            },
            shrink: SpringState::at(1.0),
            closing: false,
            csd: false,
        });
        if self.animations {
            if let Some(w) = self.windows.last_mut() {
                w.appear.set_target(1.0);
            }
        }
        if let Some(ws) = self.workspaces.iter_mut().find(|w| w.id == self.active) {
            ws.windows.push(id);
        }
        self.push_history(id);
        id
    }

    /// Start the close animation; [`Wm::animate`] removes the window when the
    /// spring settles. Returns false when the id is unknown.
    pub fn close_window(&mut self, id: WindowId) -> bool {
        let animations = self.animations;
        let Some(w) = self.window_mut(id) else {
            return false;
        };
        w.closing = true;
        if !animations {
            return self.close(id);
        }
        w.appear.set_target(0.0);
        w.shrink.set_target(0.0);
        true
    }

    pub fn set_minimized(&mut self, id: WindowId, minimized: bool) -> bool {
        let Some(w) = self.window_mut(id) else {
            return false;
        };
        w.minimized = minimized;
        w.shrink.set_target(if minimized { 0.0 } else { 1.0 });
        if minimized {
            // Focus moves on to the most recent window still on screen; the
            // hidden one waits at the back of the Alt+Tab order.
            self.history.retain(|w| *w != id);
            self.history.push(id);
            let active = self.active;
            let next = self.history.iter().copied().find(|h| {
                self.window(*h).is_some_and(|w| w.workspace == active && !w.minimized && !w.closing)
            });
            if let Some(next) = next {
                self.push_history(next);
            }
        }
        true
    }

    /// Glitter snap.sh/max toggle equivalent: maximize to work area, or restore
    /// saved rect. Uses `saved_rect` (Leafy has no per-window Hyprland snap tag).
    pub fn toggle_maximize(&mut self, id: WindowId, work_area: Rect) -> bool {
        let Some(w) = self.window_mut(id) else {
            return false;
        };
        let near = |a: f32, b: f32| (a - b).abs() <= 6.0;
        let maxed = w.maximized
            || w.fullscreen
            || (near(w.rect.x, work_area.x)
                && near(w.rect.y, work_area.y)
                && near(w.rect.w, work_area.w)
                && near(w.rect.h, work_area.h));
        if maxed {
            w.maximized = false;
            w.fullscreen = false;
            if !w.saved_rect.is_empty() {
                w.rect = w.saved_rect;
                w.saved_rect = Rect::default();
            }
        } else {
            if !w.rect.is_empty() {
                w.saved_rect = w.rect;
            }
            w.rect = whole(work_area);
            w.maximized = true;
            w.fullscreen = false;
        }
        true
    }

    /// Advance window open/close/minimize springs. O(windows) per frame.
    /// Returns true while anything is still moving (Claude WM contract).
    pub fn animate(&mut self, dt: f32) -> bool {
        let spatial = Spring::token(tokens::SPATIAL_SLOW);
        let shrink = Spring::token(tokens::SPATIAL_DEFAULT);
        let mut moving = false;
        for w in &mut self.windows {
            w.appear.update(spatial, dt);
            w.shrink.update(shrink, dt);
            moving |= w.appear.is_moving() || w.shrink.is_moving();
        }
        let done: Vec<WindowId> = self
            .windows
            .iter()
            .filter(|w| w.closing && !w.appear.is_moving() && w.appear.position <= 0.01)
            .map(|w| w.id)
            .collect();
        for id in done {
            self.close(id);
        }
        moving
    }

    /// Remove a window and fix focus so it never points at a dead id.
    pub fn close(&mut self, id: WindowId) -> bool {
        let Some(pos) = self.windows.iter().position(|w| w.id == id) else {
            return false;
        };
        let ws_id = self.windows[pos].workspace;
        self.windows.remove(pos);
        if let Some(ws) = self.workspaces.iter_mut().find(|w| w.id == ws_id) {
            ws.windows.retain(|w| *w != id);
        }
        self.history.retain(|w| *w != id);
        if self.history.len() > self.history_limit {
            self.history.truncate(self.history_limit);
        }
        true
    }

    pub fn focus(&mut self, id: WindowId) -> bool {
        if !self.windows.iter().any(|w| w.id == id) {
            return false;
        }
        if let Some(w) = self.window_mut(id) {
            w.minimized = false;
            self.active = w.workspace;
        }
        self.push_history(id);
        true
    }

    /// Which of `ids` was in front last.
    pub fn recent(&self, ids: &[WindowId]) -> Option<WindowId> {
        self.history.iter().copied().find(|h| ids.contains(h))
    }

    fn push_history(&mut self, id: WindowId) {
        self.history.retain(|w| *w != id);
        self.history.insert(0, id);
        self.history.truncate(self.history_limit);
    }

    /// MRU cycle: forward picks the second-most-recent window (classic
    /// Alt+Tab), backward picks the least recent. Releasing the key commits;
    /// there is no separate preview state to leak.
    pub fn cycle(&mut self, forward: bool) -> Option<WindowId> {
        let next = if forward {
            *self.history.get(1)?
        } else {
            *self.history.last()?
        };
        if !self.focus(next) {
            return None;
        }
        Some(next)
    }

    /// Directional focus by window geometry (no tiling assumptions).
    pub fn focus_direction(&mut self, dir: Direction) -> Option<WindowId> {
        let current = self.focused()?;
        let origin = self.window(current)?.rect;
        let ox = origin.x + origin.w * 0.5;
        let oy = origin.y + origin.h * 0.5;
        let mut best: Option<(f32, WindowId)> = None;
        for w in self
            .windows
            .iter()
            .filter(|w| w.id != current && w.is_visible(self.active) && !w.transient)
        {
            let cx = w.rect.x + w.rect.w * 0.5;
            let cy = w.rect.y + w.rect.h * 0.5;
            let (dx, dy) = (cx - ox, cy - oy);
            let ok = match dir {
                Direction::Left => dx < -1.0,
                Direction::Right => dx > 1.0,
                Direction::Up => dy < -1.0,
                Direction::Down => dy > 1.0,
            };
            if !ok {
                continue;
            }
            let score = dx.abs() + dy.abs();
            if best.map_or(true, |(s, _)| score < s) {
                best = Some((score, w.id));
            }
        }
        let id = best?.1;
        self.focus(id);
        Some(id)
    }

    pub fn switch_workspace(&mut self, id: u8) -> bool {
        if !self.workspaces.iter().any(|w| w.id == id) {
            return false;
        }
        self.active = id;
        // Focus stays on the previously focused window of that workspace.
        let target = self
            .history
            .iter()
            .find(|wid| self.window(**wid).map_or(false, |w| w.workspace == id))
            .copied();
        if let Some(t) = target {
            self.push_history(t);
        }
        true
    }

    pub fn workspace_relative(&mut self, delta: i32) -> u8 {
        let count = self.workspace_count() as i32;
        let next = ((self.active as i32 - 1 + delta).rem_euclid(count)) + 1;
        self.active = next as u8;
        self.active
    }

    pub fn move_to_workspace(&mut self, id: WindowId, workspace: u8) -> bool {
        if !self.workspaces.iter().any(|w| w.id == workspace) {
            return false;
        }
        let Some(pos) = self.windows.iter().position(|w| w.id == id) else {
            return false;
        };
        let old = self.windows[pos].workspace;
        if old == workspace {
            return true;
        }
        self.windows[pos].workspace = workspace;
        if let Some(ws) = self.workspaces.iter_mut().find(|w| w.id == old) {
            ws.windows.retain(|w| *w != id);
        }
        if let Some(ws) = self.workspaces.iter_mut().find(|w| w.id == workspace) {
            ws.windows.push(id);
            // Keep stacking order consistent with the global order.
            let order: Vec<WindowId> = self
                .windows
                .iter()
                .filter(|w| w.workspace == workspace)
                .map(|w| w.id)
                .collect();
            ws.windows
                .sort_by_key(|w| order.iter().position(|o| o == w).unwrap_or(0));
        }
        true
    }

    /// Raise a window to the top of its workspace stack.
    pub fn raise(&mut self, id: WindowId) -> bool {
        let Some(pos) = self.windows.iter().position(|w| w.id == id) else {
            return false;
        };
        let window = self.windows.remove(pos);
        let ws_id = window.workspace;
        self.windows.push(window);
        if let Some(ws) = self.workspaces.iter_mut().find(|w| w.id == ws_id) {
            ws.windows.retain(|w| *w != id);
            ws.windows.push(id);
        }
        true
    }

    /// Windows of apps in `top` stay over the others, those of `sticky` come
    /// along to every desktop. Called often: does nothing when all is so.
    pub fn keep(&mut self, top: &[String], sticky: &[String]) {
        let of = |list: &[String], w: &Window| list.iter().any(|a| a.eq_ignore_ascii_case(&w.app_id));
        if !top.is_empty() {
            // (A window in full screen covers them too.)
            let over = |w: &Window| (w.fullscreen || of(top, w)) as u8;
            if !self.windows.is_sorted_by_key(over) {
                self.windows.sort_by_key(over);
                let order: Vec<WindowId> = self.windows.iter().map(|w| w.id).collect();
                for ws in &mut self.workspaces {
                    ws.windows.sort_by_key(|w| order.iter().position(|o| o == w).unwrap_or(0));
                }
            }
        }
        if !sticky.is_empty() {
            let away: Vec<WindowId> = self.windows.iter().filter(|w| w.workspace != self.active && !w.closing && of(sticky, w)).map(|w| w.id).collect();
            for id in away {
                self.move_to_workspace(id, self.active);
            }
        }
    }

    pub fn set_rect(&mut self, id: WindowId, rect: Rect) -> bool {
        match self.window_mut(id) {
            Some(w) => {
                w.rect = whole(rect);
                true
            }
            None => false,
        }
    }

    pub fn set_title(&mut self, id: WindowId, title: &str) -> bool {
        match self.window_mut(id) {
            Some(w) => {
                if w.title != title {
                    w.title = title.to_string();
                }
                true
            }
            None => false,
        }
    }

    pub fn set_app_id(&mut self, id: WindowId, app_id: &str) -> bool {
        match self.window_mut(id) {
            Some(w) => {
                if w.app_id != app_id {
                    w.app_id = app_id.to_string();
                }
                true
            }
            None => false,
        }
    }

    /// The app draws its own frame (see `Window::csd`).
    pub fn set_csd(&mut self, id: WindowId, csd: bool) -> bool {
        let Some(w) = self.window_mut(id) else {
            return false;
        };
        w.csd = csd;
        true
    }

    pub fn set_transient(&mut self, id: WindowId, transient: bool) -> bool {
        match self.window_mut(id) {
            Some(w) => {
                w.transient = transient;
                true
            }
            None => false,
        }
    }

    /// Maximize to `area`, or restore the geometry the window had before. The
    /// request form of [`Wm::toggle_maximize`]: a client asking for the state
    /// it already has changes nothing.
    pub fn set_maximized(&mut self, id: WindowId, on: bool, area: Rect) -> bool {
        let Some(w) = self.window_mut(id) else {
            return false;
        };
        if on {
            if !w.maximized && !w.fullscreen && !w.rect.is_empty() {
                w.saved_rect = w.rect;
            }
            w.rect = whole(area);
            w.maximized = true;
            w.fullscreen = false;
        } else if w.maximized || w.fullscreen {
            w.maximized = false;
            w.fullscreen = false;
            if !w.saved_rect.is_empty() {
                w.rect = w.saved_rect;
                w.saved_rect = Rect::default();
            }
        }
        true
    }

    /// Fullscreen over the whole `screen` (bars included), or back to the
    /// geometry the window had before.
    pub fn set_fullscreen(&mut self, id: WindowId, on: bool, screen: Rect) -> bool {
        let Some(w) = self.window_mut(id) else {
            return false;
        };
        if on {
            if !w.maximized && !w.fullscreen && !w.rect.is_empty() {
                w.saved_rect = w.rect;
            }
            w.rect = whole(screen);
            w.fullscreen = true;
            w.maximized = false;
        } else if w.fullscreen {
            w.fullscreen = false;
            if !w.saved_rect.is_empty() {
                w.rect = w.saved_rect;
                w.saved_rect = Rect::default();
            }
        }
        true
    }

    /// Place a window that has just been mapped.
    ///
    /// Floating mode keeps the size the client picked for itself (that is what
    /// a dialog or a terminal expects) and only cascades it inside the work
    /// area, making room for the frame the shell draws around it; a client that
    /// reported no size gets 62 % of the area. Tiling and scrolling own the
    /// geometry, so they re-arrange everything.
    pub fn place(&mut self, id: WindowId, area: Rect, size: Option<(f32, f32)>, opts: Arrange) {
        if self.mode != WindowMode::Floating {
            self.arrange(area, opts);
            return;
        }
        let Some(window) = self.window(id) else {
            return;
        };
        if !window.rect.is_empty() || window.maximized || window.fullscreen {
            return;
        }
        let inner = Rect::new(
            area.x + opts.outer,
            area.y + opts.outer,
            (area.w - opts.outer * 2.0).max(1.0),
            (area.h - opts.outer * 2.0).max(1.0),
        );
        // Everything the frame takes comes out of the room the client has.
        let room_w = (inner.w - 2.0 * opts.frame_side).max(64.0);
        let room_h = (inner.h - opts.frame_top - opts.frame_side).max(48.0);
        let (w, h) = match size {
            Some((w, h)) if w >= 16.0 && h >= 16.0 => (w, h),
            _ => ((inner.w * 0.62).min(1100.0) - 2.0 * opts.frame_side,
                  (inner.h * 0.62).min(800.0) - opts.frame_top - opts.frame_side),
        };
        let w = w.clamp(64.0, room_w);
        let h = h.clamp(48.0, room_h);
        // Cascade by how many windows already sit on this workspace.
        let others = self
            .windows
            .iter()
            .filter(|o| {
                o.id != id
                    && o.workspace == self.active
                    && !o.minimized
                    && !o.transient
                    && !o.maximized
                    && !o.fullscreen
                    && !o.closing
            })
            .count();
        let step = (others % 8) as f32 * 28.0;
        let frame_w = w + 2.0 * opts.frame_side;
        let frame_h = h + opts.frame_top + opts.frame_side;
        let slot = Rect::new(inner.x + step, inner.y + step, frame_w, frame_h).clamp_inside(inner);
        let rect = Rect::new(
            slot.x + opts.frame_side,
            slot.y + opts.frame_top,
            w,
            h,
        );
        self.set_rect(id, rect);
    }

    pub fn set_urgent(&mut self, id: WindowId, urgent: bool) -> bool {
        match self.window_mut(id) {
            Some(w) => {
                w.urgent = urgent;
                true
            }
            None => false,
        }
    }

    /// Number of windows per workspace, for the workspace indicator.
    pub fn workspace_occupancy(&self) -> impl Iterator<Item = (u8, usize, bool)> + '_ {
        let active = self.active;
        self.workspaces
            .iter()
            .map(move |w| (w.id, w.windows.len(), w.id == active))
    }

    /// Drop everything, e.g. on session end. Releases all `String`s at once.
    pub fn clear(&mut self) {
        self.windows.clear();
        self.windows.shrink_to_fit();
        for ws in &mut self.workspaces {
            ws.windows.clear();
            ws.windows.shrink_to_fit();
        }
        self.history.clear();
        self.history.shrink_to_fit();
    }
}

fn dwindle(ids: &[WindowId], area: Rect, gap: f32, out: &mut Vec<(WindowId, Rect)>) {
    if ids.is_empty() {
        return;
    }
    if ids.len() == 1 {
        out.push((ids[0], area));
        return;
    }
    let (first, rest) = ids.split_at(1);
    if area.w >= area.h {
        let w = ((area.w - gap) * 0.5).max(1.0);
        dwindle(first, Rect::new(area.x, area.y, w, area.h), gap, out);
        dwindle(
            rest,
            Rect::new(
                area.x + w + gap,
                area.y,
                (area.w - w - gap).max(1.0),
                area.h,
            ),
            gap,
            out,
        );
    } else {
        let h = ((area.h - gap) * 0.5).max(1.0);
        dwindle(first, Rect::new(area.x, area.y, area.w, h), gap, out);
        dwindle(
            rest,
            Rect::new(
                area.x,
                area.y + h + gap,
                area.w,
                (area.h - h - gap).max(1.0),
            ),
            gap,
            out,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wm() -> Wm {
        Wm::new(4)
    }

    #[test]
    fn opens_on_active_workspace_and_focuses() {
        let mut m = wm();
        let a = m.open("foot", "shell");
        assert_eq!(m.focused(), Some(a));
        assert_eq!(m.workspace_occupancy().next().unwrap(), (1, 1, true));
        assert_eq!(m.active_windows().count(), 1);
    }

    #[test]
    fn close_fixes_focus_and_lists() {
        let mut m = wm();
        let a = m.open("a", "");
        let b = m.open("b", "");
        assert!(m.close(b));
        assert_eq!(m.focused(), Some(a));
        assert_eq!(m.windows().len(), 1);
        assert!(!m.close(b), "closing twice is a no-op");
    }

    #[test]
    fn cycle_is_mru_and_stable() {
        let mut m = wm();
        let a = m.open("a", "");
        let b = m.open("b", "");
        let c = m.open("c", "");
        assert_eq!(m.focused(), Some(c));
        assert_eq!(m.cycle(true), Some(b));
        assert_eq!(m.cycle(true), Some(c));
        // Backward walks to the least-recently used window.
        assert_eq!(m.cycle(false), Some(a));
        assert!(!m.history.contains(&999));
    }

    #[test]
    fn minimizing_hands_focus_to_the_next_window_on_screen() {
        let mut m = Wm::new(3);
        let a = m.open("a", "A");
        let b = m.open("b", "B");
        assert_eq!(m.focused(), Some(b));
        assert!(m.set_minimized(b, true));
        assert_eq!(m.focused(), Some(a));
        assert!(m.set_minimized(a, true));
        // Nothing left on screen: focus stays put but is not "on" anything new.
        assert!(m.window(m.focused().unwrap()).unwrap().minimized);
        m.focus(b);
        assert_eq!(m.focused(), Some(b));
        assert!(!m.window(b).unwrap().minimized);
    }

    #[test]
    fn switching_workspace_refocuses_its_window() {
        let mut m = wm();
        let a = m.open("a", "");
        m.switch_workspace(2);
        let b = m.open("b", "");
        assert_eq!(m.focused(), Some(b));
        m.switch_workspace(1);
        assert_eq!(m.focused(), Some(a));
        assert_eq!(m.active_windows().count(), 1);
    }

    #[test]
    fn workspace_relative_wraps() {
        let mut m = wm();
        assert_eq!(m.workspace_relative(1), 2);
        assert_eq!(m.workspace_relative(-5), 1);
        m.switch_workspace(4);
        assert_eq!(m.workspace_relative(1), 1);
    }

    #[test]
    fn moving_window_updates_both_workspaces() {
        let mut m = wm();
        let a = m.open("a", "");
        assert!(m.move_to_workspace(a, 3));
        let ws1 = m.workspaces().iter().find(|w| w.id == 1).unwrap();
        let ws3 = m.workspaces().iter().find(|w| w.id == 3).unwrap();
        assert!(ws1.windows.is_empty());
        assert_eq!(ws3.windows, vec![a]);
        assert_eq!(m.window(a).unwrap().workspace, 3);
    }

    #[test]
    fn kept_windows_stay_on_top_and_come_along() {
        let mut m = wm();
        let (a, b) = (m.open("Notes", ""), m.open("b", ""));
        let notes = ["notes".to_string()];
        m.keep(&notes, &[]);
        assert_eq!(m.windows().last().map(|w| w.id), Some(a));
        m.raise(b);
        m.keep(&notes, &[]);
        assert_eq!(m.workspaces()[0].windows, vec![b, a]);
        m.switch_workspace(2);
        m.keep(&notes, &notes);
        assert_eq!((m.window(a).unwrap().workspace, m.window(b).unwrap().workspace), (2, 1));
    }

    #[test]
    fn raise_puts_window_on_top() {
        let mut m = wm();
        let a = m.open("a", "");
        let b = m.open("b", "");
        assert!(m.raise(a));
        let ws = m.workspaces().iter().find(|w| w.id == 1).unwrap();
        assert_eq!(ws.windows, vec![b, a]);
    }

    #[test]
    fn directional_focus_picks_nearest() {
        let mut m = wm();
        let a = m.open("a", "");
        m.set_rect(a, Rect::new(0.0, 0.0, 100.0, 100.0));
        let far = m.open("far", "");
        m.set_rect(far, Rect::new(500.0, 0.0, 100.0, 100.0));
        let near = m.open("near", "");
        m.set_rect(near, Rect::new(200.0, 0.0, 100.0, 100.0));
        m.focus(a);
        assert_eq!(m.focus_direction(Direction::Right), Some(near));
    }

    #[test]
    fn closing_unknown_window_is_safe() {
        let mut m = wm();
        assert!(!m.close(42));
        assert!(!m.focus(42));
        assert_eq!(m.focus_direction(Direction::Left), None);
    }

    #[test]
    fn tiling_covers_the_work_area_without_overlap() {
        let mut m = wm();
        for _ in 0..3 {
            m.open("a", "");
        }
        m.set_mode(WindowMode::Tiling);
        let area = Rect::new(0.0, 40.0, 1920.0, 1040.0);
        m.arrange(area, Arrange::default());
        let rects: Vec<Rect> = m.active_windows().map(|w| w.rect).collect();
        assert_eq!(rects.len(), 3);
        for r in &rects {
            assert!(r.w > 0.0 && r.h > 0.0);
            assert!(r.right() <= area.right() + 0.5);
            assert!(r.bottom() <= area.bottom() + 0.5);
        }
        for (i, a) in rects.iter().enumerate() {
            for b in rects.iter().skip(i + 1) {
                assert!(a.intersection(*b).is_empty(), "windows overlap");
            }
        }
    }

    #[test]
    fn scrolling_keeps_focus_column_at_the_left() {
        let mut m = wm();
        let first = m.open("a", "");
        let second = m.open("b", "");
        m.set_mode(WindowMode::Scrolling);
        let area = Rect::new(0.0, 0.0, 1200.0, 800.0);
        m.arrange(area, Arrange::default());
        m.focus(first);
        m.arrange(area, Arrange::default());
        assert_eq!(m.window(first).unwrap().rect.x, area.x + 8.0);
        assert!(m.window(second).unwrap().rect.x > m.window(first).unwrap().rect.x);
    }

    #[test]
    fn tiling_skips_floating_windows() {
        let mut m = wm();
        let a = m.open("a", "");
        let b = m.open("b", "");
        m.window_mut(b).unwrap().floating = true;
        m.set_mode(WindowMode::Tiling);
        m.arrange(Rect::new(0.0, 0.0, 800.0, 600.0), Arrange::default());
        assert!(m.window(b).unwrap().rect.is_empty());
        assert!(!m.window(a).unwrap().rect.is_empty());
    }

    #[test]
    fn mode_parsing_round_trips() {
        for mode in [
            WindowMode::Floating,
            WindowMode::Tiling,
            WindowMode::Scrolling,
        ] {
            assert_eq!(WindowMode::parse(mode.name()), Some(mode));
        }
        assert_eq!(WindowMode::parse("nope"), None);
    }

    /// A frame is drawn around the client rect: `frame_top` above it,
    /// `frame_side` on the other three sides. Placing a window must leave room
    /// for all of it inside the slot — otherwise the title bar ends up under
    /// the top bar and its buttons cannot be clicked.
    #[test]
    fn placed_windows_keep_their_whole_frame_inside_the_work_area() {
        let area = Rect::new(0.0, 48.0, 1280.0, 672.0);
        let opts = Arrange::default().with_frame(6.0, 34.0);
        for mode in [WindowMode::Floating, WindowMode::Tiling, WindowMode::Scrolling] {
            let mut m = wm();
            m.set_mode(mode);
            let a = m.open("a", "");
            let b = m.open("b", "");
            m.arrange(area, opts);
            for id in [a, b] {
                let r = m.window(id).unwrap().rect;
                if r.is_empty() {
                    continue;
                }
                assert!(r.y - 34.0 >= area.y - 0.01, "{mode:?}: title bar above the work area: {r}");
                assert!(r.bottom() + 6.0 <= area.bottom() + 0.01, "{mode:?}: bottom border outside: {r}");
                // Scrolling lays columns out past the screen edges on purpose.
                if mode != WindowMode::Scrolling {
                    assert!(r.x - 6.0 >= area.x - 0.01, "{mode:?}: left border outside: {r}");
                    assert!(r.right() + 6.0 <= area.right() + 0.01, "{mode:?}: right border outside: {r}");
                }
            }
        }
    }

    #[test]
    fn a_new_window_keeps_the_size_its_client_chose() {
        let area = Rect::new(0.0, 48.0, 1280.0, 672.0);
        let opts = Arrange::default().with_frame(6.0, 34.0);
        let mut m = wm();
        let id = m.open("term", "");
        m.place(id, area, Some((640.0, 400.0)), opts);
        let r = m.window(id).unwrap().rect;
        assert_eq!((r.w, r.h), (640.0, 400.0));
        assert!(r.y - 34.0 >= area.y + opts.outer - 0.01, "frame below the bar: {r}");
        // Too big for the screen: shrinks to what fits, frame included.
        let big = m.open("big", "");
        m.place(big, area, Some((5000.0, 5000.0)), opts);
        let r = m.window(big).unwrap().rect;
        assert!(r.x - 6.0 >= area.x && r.right() + 6.0 <= area.right() + 0.01, "{r}");
        assert!(r.y - 34.0 >= area.y && r.bottom() + 6.0 <= area.bottom() + 0.01, "{r}");
        // No size reported: a sensible default instead of 0x0.
        let none = m.open("none", "");
        m.place(none, area, None, opts);
        let r = m.window(none).unwrap().rect;
        assert!(r.w > 300.0 && r.h > 200.0, "{r}");
    }

    #[test]
    fn new_floating_windows_cascade_instead_of_stacking_exactly() {
        let area = Rect::new(0.0, 48.0, 1280.0, 672.0);
        let opts = Arrange::default().with_frame(6.0, 34.0);
        let mut m = wm();
        let a = m.open("a", "");
        m.place(a, area, Some((500.0, 300.0)), opts);
        let b = m.open("b", "");
        m.place(b, area, Some((500.0, 300.0)), opts);
        let (ra, rb) = (m.window(a).unwrap().rect, m.window(b).unwrap().rect);
        assert!((rb.x - ra.x - 28.0).abs() < 0.01 && (rb.y - ra.y - 28.0).abs() < 0.01, "{ra} {rb}");
    }

    #[test]
    fn placing_does_not_move_a_window_the_user_already_positioned() {
        let area = Rect::new(0.0, 48.0, 1280.0, 672.0);
        let mut m = wm();
        let id = m.open("a", "");
        m.set_rect(id, Rect::new(300.0, 200.0, 400.0, 300.0));
        m.place(id, area, Some((900.0, 500.0)), Arrange::default().with_frame(6.0, 34.0));
        assert_eq!(m.window(id).unwrap().rect, Rect::new(300.0, 200.0, 400.0, 300.0));
    }

    #[test]
    fn maximize_and_fullscreen_requests_restore_the_old_geometry() {
        let work = Rect::new(0.0, 48.0, 1280.0, 672.0);
        let screen = Rect::new(0.0, 0.0, 1280.0, 720.0);
        let mut m = wm();
        let id = m.open("a", "");
        let before = Rect::new(100.0, 120.0, 500.0, 300.0);
        m.set_rect(id, before);

        assert!(m.set_maximized(id, true, work));
        let w = m.window(id).unwrap();
        assert!(w.maximized && !w.fullscreen);
        assert_eq!(w.rect, work);
        // Asking again does not overwrite the saved geometry with the maximized one.
        m.set_maximized(id, true, work);
        m.set_maximized(id, false, work);
        let w = m.window(id).unwrap();
        assert!(!w.maximized);
        assert_eq!(w.rect, before);

        assert!(m.set_fullscreen(id, true, screen));
        let w = m.window(id).unwrap();
        assert!(w.fullscreen && !w.maximized);
        assert_eq!(w.rect, screen);
        m.set_fullscreen(id, false, screen);
        let w = m.window(id).unwrap();
        assert!(!w.fullscreen);
        assert_eq!(w.rect, before);
        // Leaving a state the window is not in is a no-op.
        m.set_fullscreen(id, false, screen);
        m.set_maximized(id, false, work);
        assert_eq!(m.window(id).unwrap().rect, before);
        assert!(!m.set_maximized(999, true, work));
    }

    #[test]
    fn title_and_app_id_follow_the_client() {
        let mut m = wm();
        let id = m.open("app", "Untitled");
        assert!(m.set_title(id, "Dokument 1"));
        assert!(m.set_app_id(id, "org.gnome.TextEditor"));
        let w = m.window(id).unwrap();
        assert_eq!((w.title.as_str(), w.app_id.as_str()), ("Dokument 1", "org.gnome.TextEditor"));
        assert!(!m.set_title(42, "x") && !m.set_app_id(42, "x"));
    }

    #[test]
    fn clear_releases_everything() {
        let mut m = wm();
        m.open("a", "x");
        m.clear();
        assert_eq!(m.windows().len(), 0);
        assert!(m.active_windows().next().is_none());
        assert_eq!(m.focused(), None);
    }
}
