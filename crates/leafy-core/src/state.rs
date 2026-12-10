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
}

impl Default for Arrange {
    fn default() -> Self {
        Self {
            gap: 8.0,
            outer: 8.0,
            scroll_ratio: 0.58,
        }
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
                        let w = (inner.w * 0.62).min(1100.0);
                        let h = (inner.h * 0.62).min(800.0);
                        let rect =
                            Rect::new(inner.x + step, inner.y + step, w, h).clamp_inside(inner);
                        self.set_rect(id, rect);
                        step += 28.0;
                    }
                }
            }
            WindowMode::Tiling => {
                let mut placed = Vec::new();
                dwindle(&ids, inner, opts.gap, &mut placed);
                for (id, rect) in placed {
                    self.set_rect(id, rect);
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
                    self.set_rect(*id, rect);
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
            w.rect = work_area;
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

    pub fn set_rect(&mut self, id: WindowId, rect: Rect) -> bool {
        match self.window_mut(id) {
            Some(w) => {
                w.rect = rect;
                true
            }
            None => false,
        }
    }

    pub fn set_title(&mut self, id: WindowId, title: &str) -> bool {
        match self.window_mut(id) {
            Some(w) => {
                w.title = title.to_string();
                true
            }
            None => false,
        }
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
