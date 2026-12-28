//! Windows that share the screen instead of lying on each other.
//!
//! Tiling is Hyprland's dwindle: every desktop has a tree of splits, a new
//! window takes half of the focused one, and what the user did to a split
//! stays. Scrolling is niri's strip: columns side by side, as wide as they
//! like, and a view that moves no further than it has to.

use super::{Arrange, Direction, Rect, Window, WindowId, WindowMode, Wm};

/// Widths a column (or a split) goes through on its key.
const WIDTHS: [f32; 3] = [1.0 / 3.0, 0.5, 2.0 / 3.0];
/// What a split keeps for its smaller side.
const LEAST: f32 = 0.1;

#[derive(Clone, Debug, PartialEq)]
enum Node {
    Leaf(WindowId),
    Split(Box<Split>),
}

#[derive(Clone, Debug, PartialEq)]
struct Split {
    /// Side by side; otherwise one above the other.
    across: bool,
    /// The share of `a`.
    ratio: f32,
    a: Node,
    b: Node,
}

impl Split {
    fn parts(&self, r: Rect, gap: f32) -> (Rect, Rect) {
        if self.across {
            let w = ((r.w - gap) * self.ratio).max(1.0);
            (Rect::new(r.x, r.y, w, r.h), Rect::new(r.x + w + gap, r.y, (r.w - w - gap).max(1.0), r.h))
        } else {
            let h = ((r.h - gap) * self.ratio).max(1.0);
            (Rect::new(r.x, r.y, r.w, h), Rect::new(r.x, r.y + h + gap, r.w, (r.h - h - gap).max(1.0)))
        }
    }

    /// `a` ends at `at`.
    fn cut(&mut self, at: f32, r: Rect, gap: f32) {
        let (from, whole) = if self.across { (r.x, r.w) } else { (r.y, r.h) };
        self.ratio = ((at - from) / (whole - gap).max(1.0)).clamp(LEAST, 1.0 - LEAST);
    }
}

impl Node {
    fn ids(&self, out: &mut Vec<WindowId>) {
        match self {
            Node::Leaf(id) => out.push(*id),
            Node::Split(s) => {
                s.a.ids(out);
                s.b.ids(out);
            }
        }
    }

    fn place(&self, r: Rect, gap: f32, out: &mut Vec<(WindowId, Rect)>) {
        match self {
            Node::Leaf(id) => out.push((*id, r)),
            Node::Split(s) => {
                let (a, b) = s.parts(r, gap);
                s.a.place(a, gap, out);
                s.b.place(b, gap, out);
            }
        }
    }

    /// Without `id`: its neighbour takes the room.
    fn without(self, id: WindowId) -> Option<Node> {
        match self {
            Node::Leaf(w) => (w != id).then_some(Node::Leaf(w)),
            Node::Split(s) => {
                let Split { across, ratio, a, b } = *s;
                match (a.without(id), b.without(id)) {
                    (Some(a), Some(b)) => Some(Node::Split(Box::new(Split { across, ratio, a, b }))),
                    (a, b) => a.or(b),
                }
            }
        }
    }

    fn split(&mut self, target: WindowId, new: WindowId, across: bool, first: bool) -> bool {
        match self {
            Node::Leaf(w) if *w == target => {
                let (a, b) = if first { (new, target) } else { (target, new) };
                *self = Node::Split(Box::new(Split { across, ratio: 0.5, a: Node::Leaf(a), b: Node::Leaf(b) }));
                true
            }
            Node::Leaf(_) => false,
            Node::Split(s) => s.a.split(target, new, across, first) || s.b.split(target, new, across, first),
        }
    }

    fn swap(&mut self, x: WindowId, y: WindowId) {
        match self {
            Node::Leaf(w) if *w == x => *w = y,
            Node::Leaf(w) if *w == y => *w = x,
            Node::Leaf(_) => {}
            Node::Split(s) => {
                s.a.swap(x, y);
                s.b.swap(x, y);
            }
        }
    }

    /// The split `id` is a side of, and whether it is the first.
    fn parent(&mut self, id: WindowId) -> Option<(&mut Split, bool)> {
        let Node::Split(s) = self else { return None };
        if s.a == Node::Leaf(id) {
            return Some((s, true));
        }
        if s.b == Node::Leaf(id) {
            return Some((s, false));
        }
        let Split { a, b, .. } = &mut **s;
        a.parent(id).or_else(|| b.parent(id))
    }

    /// The nearest split whose line is at `side` of `id`, given to `act`
    /// with its room. (Holds `id`, found.)
    fn line(&mut self, id: WindowId, side: Direction, r: Rect, gap: f32, act: &mut dyn FnMut(&mut Split, Rect)) -> (bool, bool) {
        let s = match self {
            Node::Leaf(w) => return (*w == id, false),
            Node::Split(s) => s,
        };
        let (ra, rb) = s.parts(r, gap);
        let (mut held, mut done) = s.a.line(id, side, ra, gap, act);
        let mine = if held {
            side == if s.across { Direction::Right } else { Direction::Down }
        } else {
            (held, done) = s.b.line(id, side, rb, gap, act);
            side == if s.across { Direction::Left } else { Direction::Up }
        };
        if held && !done && mine {
            act(s, r);
            done = true;
        }
        (held, done)
    }
}

/// One column of the strip: its windows from the top, each with its share.
#[derive(Clone, Debug, PartialEq)]
struct Column {
    wins: Vec<(WindowId, f32)>,
    width: f32,
    full: bool,
}

impl Column {
    fn new(id: WindowId, width: f32) -> Self {
        Self { wins: vec![(id, 1.0)], width, full: false }
    }

    fn w(&self, room: f32, gap: f32) -> f32 {
        if self.full { room } else { ((room + gap) * self.width - gap).clamp(120.0_f32.min(room), room) }
    }

    fn at(&self, id: WindowId) -> Option<usize> {
        self.wins.iter().position(|w| w.0 == id)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Strip {
    cols: Vec<Column>,
    /// How far the view is from the first column's left edge.
    view: f32,
}

impl Strip {
    fn col_of(&self, id: WindowId) -> Option<usize> {
        self.cols.iter().position(|c| c.at(id).is_some())
    }

    /// Left edge of column `i` on the strip.
    fn x(&self, i: usize, room: f32, gap: f32) -> f32 {
        self.cols[..i].iter().map(|c| c.w(room, gap) + gap).sum()
    }

    /// The furthest the view goes.
    fn end(&self, room: f32, gap: f32) -> f32 {
        (self.x(self.cols.len(), room, gap) - gap - room).max(0.0)
    }

    fn take(&mut self, id: WindowId) -> Option<f32> {
        let i = self.col_of(id)?;
        let c = &mut self.cols[i];
        c.wins.retain(|w| w.0 != id);
        let width = c.width;
        if c.wins.is_empty() {
            self.cols.remove(i);
        }
        Some(width)
    }

    /// Column `i` is seen whole, by the shortest way.
    fn reveal(&mut self, i: usize, room: f32, gap: f32) {
        let (x, w) = (self.x(i, room, gap), self.cols[i].w(room, gap));
        if x < self.view || w >= room {
            self.view = x;
        } else if x + w > self.view + room {
            self.view = x + w - room;
        }
    }

    fn place(&self, r: Rect, gap: f32, out: &mut Vec<(WindowId, Rect)>) {
        let mut x = r.x - self.view;
        for c in &self.cols {
            let w = c.w(r.w, gap);
            let all: f32 = c.wins.iter().map(|w| w.1).sum();
            let room = r.h - gap * (c.wins.len() as f32 - 1.0);
            let mut y = r.y;
            for (id, share) in &c.wins {
                let h = (room * share / all.max(0.01)).max(1.0);
                out.push((*id, Rect::new(x, y, w, h)));
                y += h + gap;
            }
            x += w + gap;
        }
    }
}

/// Where a window held by its title bar would go.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Spot {
    Beside(WindowId, Direction),
    Column(usize),
    Alone,
}

/// The arrangement of one desktop.
#[derive(Clone, Debug, Default)]
struct Desk {
    workspace: u8,
    tree: Option<Node>,
    strip: Strip,
}

/// What [`Wm`] keeps for the arranged modes.
#[derive(Clone, Debug, Default)]
pub(super) struct Tiles {
    desks: Vec<Desk>,
    area: Rect,
    opts: Arrange,
    /// The window carried by its title bar, and the width of its column.
    held: Option<(WindowId, f32)>,
    spot: Option<(Spot, Rect)>,
    /// The view goes to the focused column at the next arrangement.
    pub(super) reveal: bool,
    /// A hand moves the view or a split: nothing springs behind it.
    hand: bool,
    /// Where windows lay (or how big they wanted to be) before.
    free: Vec<(WindowId, Rect)>,
}

impl Tiles {
    pub(super) fn forget(&mut self, id: WindowId) {
        self.free.retain(|f| f.0 != id);
        if self.held.is_some_and(|h| h.0 == id) {
            (self.held, self.spot) = (None, None);
        }
    }

    pub(super) fn remember(&mut self, id: WindowId, r: Rect) {
        if !r.is_empty() {
            self.free.retain(|f| f.0 != id);
            self.free.push((id, r));
        }
    }

    fn desk(&mut self, workspace: u8) -> &mut Desk {
        let i = self.desks.iter().position(|d| d.workspace == workspace).unwrap_or_else(|| {
            self.desks.push(Desk { workspace, ..Desk::default() });
            self.desks.len() - 1
        });
        &mut self.desks[i]
    }

    fn inner(&self) -> Rect {
        let (a, o) = (self.area, self.opts.outer);
        Rect::new(a.x + o, a.y + o, (a.w - o * 2.0).max(1.0), (a.h - o * 2.0).max(1.0))
    }
}

impl Window {
    /// Lies over the arranged ones, where it was put.
    pub fn loose(&self) -> bool {
        self.floating || self.transient
    }
}

impl Wm {
    /// Windows of `workspace` that have a place of their own.
    fn tiled(&self, workspace: u8) -> Vec<WindowId> {
        let held = self.tiles.held.map(|h| h.0);
        let mut ids: Vec<WindowId> = self.windows.iter().filter(|w| w.workspace == workspace && !w.minimized && !w.closing && !w.loose() && held != Some(w.id)).map(|w| w.id).collect();
        ids.sort_unstable();
        ids
    }

    /// Whether `id` has its place given by the arrangement.
    pub fn is_tiled(&self, id: WindowId) -> bool {
        self.mode != WindowMode::Floating && self.window(id).is_some_and(|w| !w.loose() && !w.minimized && !w.closing && !w.maximized && !w.fullscreen)
    }

    /// A hand moves the view or a split.
    pub fn by_hand(&self) -> bool {
        self.tiles.hand
    }

    pub fn let_go(&mut self) {
        self.tiles.hand = false;
    }

    /// Free places are kept going in and given back coming out.
    pub(super) fn change_mode(&mut self, mode: WindowMode) {
        if self.mode == WindowMode::Floating {
            for w in &self.windows {
                self.tiles.remember(w.id, if w.maximized || w.fullscreen { w.saved_rect } else { w.rect });
            }
        }
        self.mode = mode;
        self.tiles.desks.clear();
        (self.tiles.held, self.tiles.spot, self.tiles.hand, self.tiles.reveal) = (None, None, false, true);
        if mode == WindowMode::Floating {
            for (id, r) in std::mem::take(&mut self.tiles.free) {
                if let Some(w) = self.window_mut(id).filter(|w| !w.loose()) {
                    if w.maximized || w.fullscreen { w.saved_rect = r } else { w.rect = r }
                }
            }
        }
    }

    /// Give every window its place. True: some window got another one.
    pub(super) fn arrange_tiles(&mut self, area: Rect, opts: Arrange) -> bool {
        (self.tiles.area, self.tiles.opts) = (area, opts);
        let (r, gap) = (self.tiles.inner(), opts.gap);
        let mut placed = Vec::new();
        for ws in 1..=self.workspace_count() {
            let ids = self.tiled(ws);
            if ids.is_empty() && !self.tiles.desks.iter().any(|d| d.workspace == ws) {
                continue;
            }
            if self.mode == WindowMode::Tiling {
                self.grow_tree(ws, &ids, r, gap);
            } else {
                self.grow_strip(ws, &ids, r.w, gap);
            }
            let desk = self.tiles.desk(ws);
            match &desk.tree {
                Some(t) => t.place(r, gap, &mut placed),
                None => desk.strip.place(r, gap, &mut placed),
            }
        }
        self.tiles.reveal = false;
        let mut changed = self.layer();
        for (id, slot) in placed {
            let top = self.tops.iter().find(|t| t.0 == id).map_or(opts.frame_top, |t| t.1);
            let to = super::whole(Arrange { frame_top: top, ..opts }.client_in(slot));
            let Some(w) = self.window_mut(id) else { continue };
            // (A window over the whole screen comes back to its place.)
            let at = if w.maximized || w.fullscreen { &mut w.saved_rect } else { &mut w.rect };
            changed |= *at != to;
            *at = to;
        }
        changed
    }

    fn grow_tree(&mut self, ws: u8, ids: &[WindowId], r: Rect, gap: f32) {
        let mut tree = self.tiles.desk(ws).tree.take();
        let mut old = Vec::new();
        if let Some(t) = &tree {
            t.ids(&mut old);
        }
        for gone in old.iter().filter(|id| !ids.contains(id)) {
            tree = tree.and_then(|t| t.without(*gone));
        }
        old.retain(|id| ids.contains(id));
        for new in ids.iter().filter(|id| !old.contains(id)).copied().collect::<Vec<_>>() {
            let Some(t) = &mut tree else {
                tree = Some(Node::Leaf(new));
                old.push(new);
                continue;
            };
            let target = self.recent(&old).unwrap_or(old[old.len() - 1]);
            let mut slots = Vec::new();
            t.place(r, gap, &mut slots);
            let slot = slots.iter().find(|s| s.0 == target).map_or(r, |s| s.1);
            // The longer side is halved; it goes to the half the pointer is in.
            let across = slot.w > slot.h;
            let half = if across { Rect::new(slot.x, slot.y, slot.w * 0.5, slot.h) } else { Rect::new(slot.x, slot.y, slot.w, slot.h * 0.5) };
            let first = self.pointer.is_some_and(|(x, y)| half.contains(x, y));
            t.split(target, new, across, first);
            old.push(new);
        }
        self.tiles.desk(ws).tree = tree;
    }

    fn grow_strip(&mut self, ws: u8, ids: &[WindowId], room: f32, gap: f32) {
        let mut strip = std::mem::take(&mut self.tiles.desk(ws).strip);
        let mut old: Vec<WindowId> = strip.cols.iter().flat_map(|c| c.wins.iter().map(|w| w.0)).collect();
        let gone: Vec<WindowId> = old.iter().copied().filter(|id| !ids.contains(id)).collect();
        old.retain(|id| ids.contains(id));
        if !gone.is_empty() {
            // What is left stays where it is seen.
            let stays = self.recent(&old);
            let x = |s: &Strip| stays.and_then(|id| s.col_of(id)).map(|i| s.x(i, room, gap));
            let before = x(&strip);
            for id in gone {
                strip.take(id);
            }
            if let (Some(a), Some(b)) = (before, x(&strip)) {
                strip.view += b - a;
            }
            strip.view = strip.view.clamp(0.0, strip.end(room, gap));
        }
        for new in ids {
            if !old.contains(new) {
                let at = self.recent(&old).and_then(|id| strip.col_of(id)).map_or(strip.cols.len(), |i| i + 1);
                strip.cols.insert(at, Column::new(*new, self.tiles.opts.scroll_ratio));
                old.push(*new);
            }
        }
        if self.tiles.reveal && !self.tiles.hand {
            if let Some(i) = self.recent(&old).and_then(|id| strip.col_of(id)) {
                strip.reveal(i, room, gap);
            }
        }
        self.tiles.desk(ws).strip = strip;
    }

    /// Arranged windows lie under the loose ones; one over the whole screen
    /// goes under them when one of them is in use.
    fn layer(&mut self) -> bool {
        let focus = self.focused();
        let tile = focus.is_some_and(|id| self.is_tiled(id));
        let key = |w: &Window| match (w.fullscreen || w.maximized, w.loose()) {
            (true, _) if w.fullscreen && focus == Some(w.id) => 4,
            (_, true) => 3,
            (true, _) => if tile { 0 } else { 2 },
            _ => 1,
        };
        if self.windows.is_sorted_by_key(key) {
            return false;
        }
        self.windows.sort_by_key(key);
        self.restack();
        true
    }

    /// Changes the tree of the desktop shown.
    fn tree<R>(&mut self, act: impl FnOnce(&mut Node, Rect, f32) -> R) -> Option<R> {
        let (r, gap, ws) = (self.tiles.inner(), self.tiles.opts.gap, self.active);
        self.tiles.desk(ws).tree.as_mut().map(|t| act(t, r, gap))
    }

    fn slots(&mut self) -> Vec<(WindowId, Rect)> {
        let (r, gap, ws) = (self.tiles.inner(), self.tiles.opts.gap, self.active);
        let mut out = Vec::new();
        let desk = self.tiles.desk(ws);
        match &desk.tree {
            Some(t) => t.place(r, gap, &mut out),
            None => desk.strip.place(r, gap, &mut out),
        }
        out
    }

    /// The window at `dir` of `id` that shares a part of that edge: the one
    /// used last of the nearest.
    fn neighbour(&mut self, id: WindowId, dir: Direction) -> Option<WindowId> {
        let slots = self.slots();
        let r = slots.iter().find(|s| s.0 == id)?.1;
        let away = |o: &Rect| match dir {
            Direction::Left => (r.x - o.right(), o.y < r.bottom() && r.y < o.bottom()),
            Direction::Right => (o.x - r.right(), o.y < r.bottom() && r.y < o.bottom()),
            Direction::Up => (r.y - o.bottom(), o.x < r.right() && r.x < o.right()),
            Direction::Down => (o.y - r.bottom(), o.x < r.right() && r.x < o.right()),
        };
        let near = self.tiles.opts.gap + 2.0;
        let all: Vec<WindowId> = slots.iter().filter(|s| s.0 != id && matches!(away(&s.1), (d, true) if d > -2.0 && d < near)).map(|s| s.0).collect();
        self.recent(&all).or(all.first().copied())
    }

    /// The arranged window in use.
    fn tile_in_use(&self) -> Option<WindowId> {
        self.focused().filter(|id| self.mode != WindowMode::Floating && self.window(*id).is_some_and(|w| w.workspace == self.active && !w.loose() && !w.minimized && !w.closing))
    }

    /// Focus the arranged window at `dir`. `None`: not arranged.
    pub(super) fn focus_tile(&mut self, dir: Direction) -> Option<Option<WindowId>> {
        let id = self.tile_in_use()?;
        let next = if self.mode == WindowMode::Tiling {
            self.neighbour(id, dir)
        } else {
            let ws = self.active;
            let strip = &self.tiles.desk(ws).strip;
            let i = strip.col_of(id)?;
            let row = strip.cols[i].at(id)?;
            let col = |i: Option<usize>| i.and_then(|i| strip.cols.get(i)).map(|c| c.wins.iter().map(|w| w.0).collect::<Vec<_>>());
            match dir {
                Direction::Up => row.checked_sub(1).map(|r| strip.cols[i].wins[r].0),
                Direction::Down => strip.cols[i].wins.get(row + 1).map(|w| w.0),
                Direction::Left => col(i.checked_sub(1)).and_then(|c| self.recent(&c).or(c.first().copied())),
                Direction::Right => col(Some(i + 1)).and_then(|c| self.recent(&c).or(c.first().copied())),
            }
        };
        if let Some(n) = next {
            self.focus(n);
        }
        Some(next)
    }

    /// The first or the last column.
    pub fn focus_end(&mut self, last: bool) {
        let ws = self.active;
        let cols = &self.tiles.desk(ws).strip.cols;
        let col = if last { cols.last() } else { cols.first() };
        if let Some(ids) = col.map(|c| c.wins.iter().map(|w| w.0).collect::<Vec<_>>()) {
            if let Some(id) = self.recent(&ids).or(ids.first().copied()) {
                self.focus(id);
            }
        }
    }

    /// Move the window in use one place over (a column with all it holds).
    pub fn move_tile(&mut self, dir: Direction) -> bool {
        let Some(id) = self.tile_in_use() else { return false };
        self.tiles.reveal = true;
        let ws = self.active;
        if self.mode == WindowMode::Tiling {
            let Some(next) = self.neighbour(id, dir) else { return true };
            let pair = self.tree(|t, _, _| t.parent(id).is_some_and(|(s, first)| *(if first { &s.b } else { &s.a }) == Node::Leaf(next)));
            if pair == Some(true) {
                self.tree(|t, _, _| t.swap(id, next));
            } else {
                // Into the half of its neighbour that is nearer.
                let desk = self.tiles.desk(ws);
                desk.tree = desk.tree.take().and_then(|t| t.without(id));
                let across = matches!(dir, Direction::Left | Direction::Right);
                self.tree(|t, _, _| t.split(next, id, across, matches!(dir, Direction::Right | Direction::Down)));
            }
            return true;
        }
        let strip = &mut self.tiles.desk(ws).strip;
        let Some(i) = strip.col_of(id) else { return true };
        let row = strip.cols[i].at(id).unwrap_or(0);
        match dir {
            Direction::Left if i > 0 => strip.cols.swap(i, i - 1),
            Direction::Right if i + 1 < strip.cols.len() => strip.cols.swap(i, i + 1),
            Direction::Up if row > 0 => strip.cols[i].wins.swap(row, row - 1),
            Direction::Down if row + 1 < strip.cols[i].wins.len() => strip.cols[i].wins.swap(row, row + 1),
            _ => {}
        }
        true
    }

    /// Into the column at `dir`, or out of a shared one to that side.
    pub fn stack_tile(&mut self, dir: Direction) -> bool {
        let Some(id) = self.tile_in_use().filter(|_| self.mode == WindowMode::Scrolling) else { return false };
        self.tiles.reveal = true;
        let left = dir == Direction::Left;
        let ws = self.active;
        let strip = &mut self.tiles.desk(ws).strip;
        let Some(i) = strip.col_of(id) else { return true };
        if strip.cols[i].wins.len() > 1 {
            let width = strip.take(id).unwrap_or(0.5);
            strip.cols.insert(if left { i } else { i + 1 }, Column::new(id, width));
        } else if let Some(to) = if left { i.checked_sub(1) } else { Some(i + 1).filter(|i| *i < strip.cols.len()) } {
            strip.cols[to].wins.push((id, 1.0));
            strip.cols.remove(i);
        }
        true
    }

    /// Side by side instead of one above the other, and back.
    pub fn turn_split(&mut self) -> bool {
        let Some(id) = self.tile_in_use() else { return false };
        self.tree(|t, _, _| t.parent(id).map(|(s, _)| s.across = !s.across)).flatten().is_some()
    }

    /// The next of a third, a half and two thirds.
    pub fn next_width(&mut self) -> bool {
        let Some(id) = self.tile_in_use() else { return false };
        let next = |w: f32| WIDTHS.into_iter().find(|p| *p > w + 0.01).unwrap_or(WIDTHS[0]);
        self.tiles.reveal = true;
        if self.mode == WindowMode::Tiling {
            self.tree(|t, _, _| {
                if let Some((s, first)) = t.parent(id) {
                    s.ratio = if first { next(s.ratio) } else { 1.0 - next(1.0 - s.ratio) };
                }
            });
            return true;
        }
        let ws = self.active;
        let strip = &mut self.tiles.desk(ws).strip;
        if let Some(i) = strip.col_of(id) {
            let c = &mut strip.cols[i];
            c.width = if std::mem::take(&mut c.full) { WIDTHS[0] } else { next(c.width) };
        }
        true
    }

    /// The column in use as wide as the screen, or back.
    pub fn fill_column(&mut self) -> bool {
        let Some(id) = self.tile_in_use().filter(|_| self.mode == WindowMode::Scrolling) else { return false };
        self.tiles.reveal = true;
        let ws = self.active;
        let strip = &mut self.tiles.desk(ws).strip;
        if let Some(i) = strip.col_of(id) {
            strip.cols[i].full = !strip.cols[i].full;
        }
        true
    }

    /// The column in use in the middle of the view.
    pub fn center_column(&mut self) -> bool {
        let Some(id) = self.tile_in_use().filter(|_| self.mode == WindowMode::Scrolling) else { return false };
        let (room, gap, ws) = (self.tiles.inner().w, self.tiles.opts.gap, self.active);
        let strip = &mut self.tiles.desk(ws).strip;
        if let Some(i) = strip.col_of(id) {
            strip.view = strip.x(i, room, gap) - (room - strip.cols[i].w(room, gap)) * 0.5;
        }
        true
    }

    /// Move the line at the side `dir` points to by a tenth of the screen; at
    /// the screen's edge the one across from it.
    pub fn resize_tile(&mut self, dir: Direction) -> bool {
        const STEP: f32 = 0.05;
        let Some(id) = self.tile_in_use() else { return false };
        let on = matches!(dir, Direction::Right | Direction::Down);
        let step = if on { STEP } else { -STEP };
        let across = matches!(dir, Direction::Left | Direction::Right);
        if self.mode == WindowMode::Tiling {
            let sides = if across { [Direction::Right, Direction::Left] } else { [Direction::Down, Direction::Up] };
            self.tree(|t, r, gap| {
                let mut act = |s: &mut Split, _: Rect| s.ratio = (s.ratio + step).clamp(LEAST, 1.0 - LEAST);
                let _ = t.line(id, sides[0], r, gap, &mut act).1 || t.line(id, sides[1], r, gap, &mut act).1;
            });
            return true;
        }
        self.tiles.reveal = true;
        let ws = self.active;
        let strip = &mut self.tiles.desk(ws).strip;
        let Some(i) = strip.col_of(id) else { return true };
        let c = &mut strip.cols[i];
        if across {
            c.width = (if std::mem::take(&mut c.full) { 1.0 } else { c.width } + step).clamp(LEAST, 1.0);
        } else if let Some(row) = c.at(id).filter(|_| c.wins.len() > 1) {
            let all: f32 = c.wins.iter().map(|w| w.1).sum();
            c.wins[row].1 = (c.wins[row].1 + step * all).max(LEAST);
        }
        true
    }

    /// A line that can be pulled is at `side` of `id`.
    pub fn has_line(&mut self, id: WindowId, side: Direction) -> bool {
        if self.mode == WindowMode::Tiling {
            return self.tree(|t, r, gap| t.line(id, side, r, gap, &mut |_, _| {}).1) == Some(true);
        }
        let ws = self.active;
        let strip = &self.tiles.desk(ws).strip;
        let Some(c) = strip.col_of(id).map(|i| &strip.cols[i]) else { return false };
        match side {
            Direction::Left | Direction::Right => true,
            Direction::Up => c.at(id).is_some_and(|r| r > 0),
            Direction::Down => c.at(id).is_some_and(|r| r + 1 < c.wins.len()),
        }
    }

    /// The pointer pulls the edge of `id` at `side` to `at`.
    pub fn pull_edge(&mut self, id: WindowId, side: Direction, at: f32) {
        self.tiles.hand = true;
        // The line lies past the window's frame.
        let o = self.tiles.opts;
        let at = match side {
            Direction::Left => at - o.frame_side,
            Direction::Up => at - o.frame_top,
            _ => at + o.frame_side,
        };
        if self.mode == WindowMode::Tiling {
            let second = matches!(side, Direction::Left | Direction::Up);
            self.tree(|t, r, gap| t.line(id, side, r, gap, &mut |s, r| s.cut(if second { at - gap } else { at }, r, gap)));
            return;
        }
        let (r, gap, ws) = (self.tiles.inner(), o.gap, self.active);
        let slots = self.slots();
        let Some(slot) = slots.iter().find(|s| s.0 == id).map(|s| s.1) else { return };
        let strip = &mut self.tiles.desk(ws).strip;
        let Some(i) = strip.col_of(id) else { return };
        let c = &mut strip.cols[i];
        let mut wide = |w: f32| {
            c.full = false;
            c.width = ((w + gap) / (r.w + gap)).clamp(LEAST, 1.0);
            c.w(r.w, gap)
        };
        match side {
            Direction::Right => {
                wide(at - slot.x);
            }
            Direction::Left => {
                // The other edge stays under the eye.
                let w = wide(slot.right() - at);
                strip.view += w - slot.w;
            }
            Direction::Up | Direction::Down => {
                let Some(row) = c.at(id) else { return };
                let other = if side == Direction::Up { row.checked_sub(1) } else { Some(row + 1).filter(|n| *n < c.wins.len()) };
                let Some(other) = other else { return };
                let near = slots.iter().find(|s| s.0 == c.wins[other].0).map_or(slot, |s| s.1);
                let both = slot.h + near.h;
                let h = (if side == Direction::Up { slot.bottom() - at } else { at - slot.y }).clamp(both * LEAST, both * (1.0 - LEAST));
                let shares = c.wins[row].1 + c.wins[other].1;
                c.wins[row].1 = shares * h / both;
                c.wins[other].1 = shares - c.wins[row].1;
            }
        }
    }

    /// A window is taken out by its title bar; the others close up.
    pub fn lift(&mut self, id: WindowId) {
        if self.is_tiled(id) {
            let (ws, new) = (self.active, self.tiles.opts.scroll_ratio);
            let strip = &self.tiles.desk(ws).strip;
            let width = strip.col_of(id).map_or(new, |i| strip.cols[i].width);
            self.tiles.held = Some((id, width));
            self.tiles.spot = None;
        }
    }

    pub fn lifted(&self) -> Option<WindowId> {
        self.tiles.held.map(|h| h.0)
    }

    /// The place the lifted window would get at (`x`, `y`).
    pub fn aim(&mut self, x: f32, y: f32) -> Option<Rect> {
        self.tiles.held?;
        let (all, gap, ws) = (self.tiles.inner(), self.tiles.opts.gap, self.active);
        let slots = self.slots();
        let half = |r: Rect, d: Direction, k: f32| match d {
            Direction::Left => Rect::new(r.x, r.y, r.w * k, r.h),
            Direction::Right => Rect::new(r.right() - r.w * k, r.y, r.w * k, r.h),
            Direction::Up => Rect::new(r.x, r.y, r.w, r.h * k),
            Direction::Down => Rect::new(r.x, r.bottom() - r.h * k, r.w, r.h * k),
        };
        let wide = |r: Rect| Rect::new(r.x - gap * 0.5, r.y - gap * 0.5, r.w + gap, r.h + gap);
        let spot = if slots.is_empty() {
            Some((Spot::Alone, all))
        } else if self.mode == WindowMode::Tiling {
            slots.iter().find(|s| wide(s.1).contains(x, y)).map(|(id, r)| {
                let (fx, fy) = ((x - r.x) / r.w, (y - r.y) / r.h);
                let sides = [(fx, Direction::Left), (1.0 - fx, Direction::Right), (fy, Direction::Up), (1.0 - fy, Direction::Down)];
                let d = sides.into_iter().min_by(|a, b| a.0.total_cmp(&b.0)).map_or(Direction::Right, |s| s.1);
                (Spot::Beside(*id, d), half(*r, d, 0.5))
            })
        } else {
            let strip = &self.tiles.desk(ws).strip;
            let cols: Vec<Rect> = (0..strip.cols.len()).map(|i| Rect::new(all.x - strip.view + strip.x(i, all.w, gap), all.y, strip.cols[i].w(all.w, gap), all.h)).collect();
            match cols.iter().position(|c| x < c.right() + gap * 0.5) {
                None => cols.last().map(|c| (Spot::Column(cols.len()), Rect::new(c.right() + gap, c.y, (all.right() - c.right() - gap).max(c.w * 0.25), c.h))),
                Some(i) => {
                    let c = cols[i];
                    let f = (x - c.x) / c.w;
                    if f < 0.25 {
                        Some((Spot::Column(i), half(c, Direction::Left, 0.25)))
                    } else if f > 0.75 {
                        Some((Spot::Column(i + 1), half(c, Direction::Right, 0.25)))
                    } else {
                        let inside: Vec<&(WindowId, Rect)> = slots.iter().filter(|s| strip.cols[i].at(s.0).is_some()).collect();
                        let at = inside.iter().find(|s| y < s.1.bottom() + gap * 0.5).or(inside.last());
                        at.map(|(id, r)| {
                            let d = if y < r.y + r.h * 0.5 { Direction::Up } else { Direction::Down };
                            (Spot::Beside(*id, d), half(*r, d, 0.5))
                        })
                    }
                }
            }
        };
        self.tiles.spot = spot;
        spot.map(|s| s.1)
    }

    /// Let go of the lifted window: it goes where it was aimed.
    pub fn drop_lifted(&mut self) {
        let Some((id, width)) = self.tiles.held.take() else { return };
        let spot = self.tiles.spot.take().map(|s| s.0);
        self.tiles.reveal = true;
        let ws = self.active;
        let tiling = self.mode == WindowMode::Tiling;
        match spot {
            Some(Spot::Beside(to, d)) if tiling => {
                self.tree(|t, _, _| t.split(to, id, matches!(d, Direction::Left | Direction::Right), matches!(d, Direction::Left | Direction::Up)));
            }
            Some(Spot::Beside(to, d)) => {
                let strip = &mut self.tiles.desk(ws).strip;
                if let Some(c) = strip.col_of(to).map(|i| &mut strip.cols[i]) {
                    let row = c.at(to).unwrap_or(0) + (d == Direction::Down) as usize;
                    c.wins.insert(row, (id, 1.0));
                }
            }
            Some(Spot::Column(i)) => {
                let strip = &mut self.tiles.desk(ws).strip;
                let i = i.min(strip.cols.len());
                strip.cols.insert(i, Column::new(id, width));
            }
            // (It gets a place beside the one used last.)
            _ => {}
        }
    }

    /// Take a window out of the arrangement for good, or put it back.
    pub fn toggle_float(&mut self, id: WindowId) {
        let all = self.tiles.inner();
        let opts = self.tiles.opts;
        let kept = self.tiles.free.iter().find(|f| f.0 == id).map(|f| f.1);
        let arranged = self.mode != WindowMode::Floating;
        let Some(w) = self.window_mut(id) else { return };
        w.floating = !w.floating;
        if !arranged || w.maximized || w.fullscreen {
            return;
        }
        if w.floating {
            let r = kept.unwrap_or(w.rect);
            let (cw, ch) = (r.w.min(all.w * 0.7), r.h.min(all.h * 0.7));
            w.rect = super::whole(Rect::new(all.x + (all.w - cw) * 0.5, all.y + (all.h - ch + opts.frame_top) * 0.5, cw, ch));
        } else {
            let r = w.rect;
            self.tiles.remember(id, r);
        }
        self.tiles.reveal = true;
    }

    /// Fingers move the strip by `dx`.
    pub fn scroll_strip(&mut self, dx: f32) {
        let (room, gap, ws) = (self.tiles.inner().w, self.tiles.opts.gap, self.active);
        self.tiles.hand = true;
        let strip = &mut self.tiles.desk(ws).strip;
        strip.view = (strip.view + dx).clamp(0.0, strip.end(room, gap));
    }

    /// The fingers are off, the strip would run `on` further: the nearest
    /// column edge it can rest at, and a column in use that is seen.
    pub fn settle_strip(&mut self, on: f32) {
        self.tiles.hand = false;
        let (room, gap, ws) = (self.tiles.inner().w, self.tiles.opts.gap, self.active);
        let focus = self.focused();
        let strip = &mut self.tiles.desk(ws).strip;
        if strip.cols.is_empty() {
            return;
        }
        let (to, end) = (strip.view + on, strip.end(room, gap));
        let edges: Vec<(f32, f32)> = (0..strip.cols.len()).map(|i| (strip.x(i, room, gap), strip.cols[i].w(room, gap))).collect();
        let rests = edges.iter().flat_map(|(x, w)| [*x, x + w - room]).map(|v| v.clamp(0.0, end));
        strip.view = rests.min_by(|a, b| (a - to).abs().total_cmp(&(b - to).abs())).unwrap_or(0.0);
        let seen = |i: usize| (edges[i].0 + edges[i].1).min(strip.view + room) - edges[i].0.max(strip.view);
        let whole = |i: usize| seen(i) >= edges[i].1.min(room) - 1.0;
        let cur = focus.and_then(|id| strip.col_of(id));
        if cur.is_some_and(whole) {
            return;
        }
        // The one nearest to where the focus was.
        let from = cur.unwrap_or(0);
        let next = (0..edges.len()).filter(|i| whole(*i)).min_by_key(|i| i.abs_diff(from));
        let ids: Vec<WindowId> = next.map(|i| strip.cols[i].wins.iter().map(|w| w.0).collect()).unwrap_or_default();
        if let Some(id) = self.recent(&ids).or(ids.first().copied()) {
            self.focus(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect { x: 0.0, y: 0.0, w: 1200.0, h: 800.0 };

    fn opts() -> Arrange {
        Arrange { gap: 10.0, outer: 0.0, ..Arrange::default() }
    }

    fn wm(mode: WindowMode, n: usize) -> (Wm, Vec<WindowId>) {
        let mut m = Wm::new(4);
        m.set_mode(mode);
        let ids = (0..n)
            .map(|_| {
                let id = m.open("a", "");
                m.place(id, AREA, Some((300.0, 200.0)), opts());
                id
            })
            .collect();
        (m, ids)
    }

    fn at(m: &Wm, id: WindowId) -> Rect {
        m.window(id).unwrap().rect
    }

    #[test]
    fn a_new_window_halves_the_one_in_use_and_a_click_moves_nothing() {
        let (mut m, w) = wm(WindowMode::Tiling, 3);
        assert_eq!(at(&m, w[0]), Rect::new(0.0, 0.0, 595.0, 800.0));
        assert_eq!(at(&m, w[2]), Rect::new(605.0, 405.0, 595.0, 395.0));
        let before: Vec<Rect> = w.iter().map(|id| at(&m, *id)).collect();
        m.focus(w[0]);
        m.raise(w[0]);
        m.arrange(AREA, opts());
        assert_eq!(before, w.iter().map(|id| at(&m, *id)).collect::<Vec<_>>());
        // The left one is in use: it is the one that is halved.
        let d = m.open("d", "");
        m.arrange(AREA, opts());
        assert_eq!((at(&m, d), at(&m, w[1])), (Rect::new(0.0, 405.0, 595.0, 395.0), before[1]));
        // Closed, its neighbour takes the room back.
        m.close(d);
        m.arrange(AREA, opts());
        assert_eq!(at(&m, w[0]), before[0]);
    }

    #[test]
    fn a_new_window_goes_to_the_half_with_the_pointer() {
        let (mut m, w) = wm(WindowMode::Tiling, 1);
        m.pointer = Some((100.0, 400.0));
        let b = m.open("b", "");
        m.arrange(AREA, opts());
        assert!(at(&m, b).x < at(&m, w[0]).x);
    }

    #[test]
    fn splits_are_pulled_turned_and_kept() {
        let (mut m, w) = wm(WindowMode::Tiling, 2);
        m.pull_edge(w[0], Direction::Right, 300.0);
        m.arrange(AREA, opts());
        assert!(m.by_hand());
        m.let_go();
        assert_eq!((at(&m, w[0]).w, at(&m, w[1]).x), (300.0, 310.0));
        m.pull_edge(w[1], Direction::Left, 610.0);
        m.arrange(AREA, opts());
        assert_eq!((at(&m, w[0]).w, at(&m, w[1]).x), (600.0, 610.0));
        // An edge of the screen is nobody's line.
        assert!(m.has_line(w[0], Direction::Right) && !m.has_line(w[0], Direction::Left) && !m.has_line(w[0], Direction::Up));
        m.pull_edge(w[0], Direction::Left, 200.0);
        m.arrange(AREA, opts());
        assert_eq!(at(&m, w[0]).x, 0.0);
        m.resize_tile(Direction::Left);
        m.arrange(AREA, opts());
        assert!(at(&m, w[1]).x < 610.0);
        assert!(m.turn_split());
        m.arrange(AREA, opts());
        assert_eq!((at(&m, w[0]).w, at(&m, w[1]).w), (1200.0, 1200.0));
    }

    #[test]
    fn arranged_windows_move_and_swap_by_direction() {
        let (mut m, w) = wm(WindowMode::Tiling, 3);
        assert_eq!(m.focus_direction(Direction::Up), Some(w[1]));
        assert_eq!(m.focus_direction(Direction::Left), Some(w[0]));
        assert_eq!(m.focus_direction(Direction::Left), None);
        // Of two on the right, the one used last.
        assert_eq!(m.focus_direction(Direction::Right), Some(w[1]));
        // The pair swaps…
        m.move_tile(Direction::Down);
        m.arrange(AREA, opts());
        assert!(at(&m, w[1]).y > at(&m, w[2]).y);
        // …and across the screen it halves the other.
        m.move_tile(Direction::Left);
        m.arrange(AREA, opts());
        assert_eq!((at(&m, w[2]).h, at(&m, w[1]).h), (800.0, 800.0));
        assert!(at(&m, w[0]).x < at(&m, w[1]).x && at(&m, w[1]).x < at(&m, w[2]).x);
    }

    #[test]
    fn a_lifted_window_lands_where_it_is_aimed() {
        for mode in [WindowMode::Tiling, WindowMode::Scrolling] {
            let (mut m, w) = wm(mode, 2);
            m.lift(w[1]);
            m.arrange(AREA, opts());
            if mode == WindowMode::Tiling {
                assert_eq!(at(&m, w[0]).w, 1200.0);
            }
            let r = m.aim(300.0, 780.0).unwrap();
            assert!(r.y >= 400.0);
            m.drop_lifted();
            m.arrange(AREA, opts());
            assert_eq!((at(&m, w[0]).x, at(&m, w[0]).h), (at(&m, w[1]).x, 395.0));
            assert_eq!(at(&m, w[1]).y, 405.0);
            // Let go of with no aim, it still gets a place.
            m.lift(w[0]);
            m.arrange(AREA, opts());
            m.drop_lifted();
            m.arrange(AREA, opts());
            assert!(m.is_tiled(w[0]) && at(&m, w[0]) != at(&m, w[1]));
        }
    }

    #[test]
    fn the_strip_moves_only_as_far_as_it_has_to() {
        let (mut m, w) = wm(WindowMode::Scrolling, 4);
        let xs = |m: &Wm| w.iter().map(|id| at(m, *id).x).collect::<Vec<_>>();
        assert_eq!(xs(&m), [-1210.0, -605.0, 0.0, 605.0]);
        m.focus_direction(Direction::Left);
        m.arrange(AREA, opts());
        assert_eq!(xs(&m), [-1210.0, -605.0, 0.0, 605.0], "seen already");
        m.focus_direction(Direction::Left);
        m.arrange(AREA, opts());
        assert_eq!(xs(&m), [-605.0, 0.0, 605.0, 1210.0]);
        // Pointed at, a column does not run away.
        m.focus_end(true);
        m.arrange(AREA, opts());
        m.hover(w[0]);
        m.arrange(AREA, opts());
        assert_eq!(xs(&m)[3], 605.0);
        // A new one opens right of the one in use.
        m.focus(w[0]);
        m.arrange(AREA, opts());
        let e = m.open("e", "");
        m.arrange(AREA, opts());
        assert_eq!((at(&m, e).x, at(&m, w[0]).x, at(&m, w[1]).x), (605.0, 0.0, 1210.0));
        // Closed left of the view, nothing seen jumps.
        m.focus(w[3]);
        m.arrange(AREA, opts());
        let x = at(&m, w[3]).x;
        m.close(w[0]);
        m.arrange(AREA, opts());
        assert_eq!(at(&m, w[3]).x, x);
    }

    #[test]
    fn columns_share_widen_and_come_apart() {
        let (mut m, w) = wm(WindowMode::Scrolling, 2);
        assert!(m.stack_tile(Direction::Left));
        m.arrange(AREA, opts());
        assert_eq!((at(&m, w[0]), at(&m, w[1])), (Rect::new(0.0, 0.0, 595.0, 395.0), Rect::new(0.0, 405.0, 595.0, 395.0)));
        assert_eq!(m.focus_direction(Direction::Up), Some(w[0]));
        m.pull_edge(w[0], Direction::Down, 195.0);
        m.let_go();
        m.arrange(AREA, opts());
        assert!((at(&m, w[0]).h - 195.0).abs() <= 1.0);
        m.next_width();
        m.arrange(AREA, opts());
        assert!((at(&m, w[0]).w - 797.0).abs() <= 1.0);
        m.fill_column();
        m.arrange(AREA, opts());
        assert_eq!(at(&m, w[1]).w, 1200.0);
        m.stack_tile(Direction::Right);
        m.arrange(AREA, opts());
        assert!(at(&m, w[0]).x > at(&m, w[1]).x && at(&m, w[0]).h == 800.0);
    }

    #[test]
    fn fingers_scroll_the_strip_and_it_rests_at_a_column() {
        let (mut m, w) = wm(WindowMode::Scrolling, 4);
        m.scroll_strip(-500.0);
        m.arrange(AREA, opts());
        assert_eq!(at(&m, w[3]).x, 1105.0);
        m.settle_strip(0.0);
        m.arrange(AREA, opts());
        assert_eq!((at(&m, w[1]).x, m.focused()), (0.0, Some(w[2])));
        m.scroll_strip(-9999.0);
        m.settle_strip(0.0);
        m.arrange(AREA, opts());
        assert_eq!(at(&m, w[0]).x, 0.0);
        m.focus(w[1]);
        m.center_column();
        m.arrange(AREA, opts());
        assert_eq!(at(&m, w[1]).x, 303.0);
    }

    #[test]
    fn a_window_floats_over_the_others_and_free_places_come_back() {
        let mut m = Wm::new(4);
        let a = m.open("a", "");
        let r = Rect::new(50.0, 60.0, 400.0, 300.0);
        m.set_rect(a, r);
        let b = m.open("b", "");
        m.set_rect(b, r);
        m.set_mode(WindowMode::Tiling);
        m.arrange(AREA, opts());
        m.toggle_float(a);
        m.arrange(AREA, opts());
        assert_eq!((at(&m, a).w, at(&m, b).w), (400.0, 1200.0));
        m.focus(b);
        m.raise(b);
        m.arrange(AREA, opts());
        assert_eq!(m.windows().last().map(|w| w.id), Some(a));
        m.toggle_float(a);
        m.set_mode(WindowMode::Floating);
        assert_eq!(at(&m, b), r);
    }

    #[test]
    fn a_maximized_window_keeps_its_place() {
        let (mut m, w) = wm(WindowMode::Tiling, 2);
        let slot = at(&m, w[1]);
        m.set_maximized(w[1], true, AREA);
        m.arrange(AREA, opts());
        assert_eq!((at(&m, w[1]), at(&m, w[0]).w), (AREA, 595.0));
        m.set_maximized(w[1], false, AREA);
        m.arrange(AREA, opts());
        assert_eq!(at(&m, w[1]), slot);
    }
}
