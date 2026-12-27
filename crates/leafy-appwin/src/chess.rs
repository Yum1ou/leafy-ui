//! Chess: all the rules, a partner that thinks on its own thread, or two
//! people at one board. The game is there again next time.

use crate::app::{sym, App, Cursor, Cx, Ev, Ui, BTN_LEFT};
use crate::games::{load, store};
use crate::kit::{self, Hits, Rng};
use crate::ui::{self, glyph};
use leafy_core::i18n::t;
use leafy_core::json::J;
use leafy_core::layout::Rect;
use leafy_core::Color;
use leafy_render::{png::Image, Corners};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

const PAWN: i8 = 1;
const KNIGHT: i8 = 2;
const BISHOP: i8 = 3;
const ROOK: i8 = 4;
const QUEEN: i8 = 5;
const KING: i8 = 6;

/// Square 0 is a8, 63 is h1. White pieces are positive.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Pos {
    at: [i8; 64],
    /// 1 = white to move, -1 = black.
    side: i8,
    /// White king's side, queen's side, then black's.
    castle: [bool; 4],
    /// The square a pawn has just jumped over.
    passed: Option<u8>,
    /// Half moves since a capture or a pawn move.
    quiet: u32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct Move {
    from: u8,
    to: u8,
    /// What a pawn turns into, or 0.
    into: i8,
}

const STRAIGHT: [(i8, i8); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];
const SLANTED: [(i8, i8); 4] = [(1, 1), (1, -1), (-1, 1), (-1, -1)];
const JUMPS: [(i8, i8); 8] = [(1, 2), (2, 1), (-1, 2), (-2, 1), (1, -2), (2, -1), (-1, -2), (-2, -1)];

fn step(from: u8, (dx, dy): (i8, i8)) -> Option<u8> {
    let (x, y) = (from as i8 % 8 + dx, from as i8 / 8 + dy);
    ((0..8).contains(&x) && (0..8).contains(&y)).then_some((y * 8 + x) as u8)
}

impl Pos {
    fn start() -> Pos {
        let back = [ROOK, KNIGHT, BISHOP, QUEEN, KING, BISHOP, KNIGHT, ROOK];
        let mut at = [0; 64];
        for (i, p) in back.into_iter().enumerate() {
            (at[i], at[8 + i], at[48 + i], at[56 + i]) = (-p, -PAWN, PAWN, p);
        }
        Pos { at, side: 1, castle: [true; 4], passed: None, quiet: 0 }
    }

    /// Does `by` attack `sq`?
    fn attacked(&self, sq: u8, by: i8) -> bool {
        let is = |to: Option<u8>, p: i8| to.is_some_and(|t| self.at[t as usize] == p * by);
        // (A white pawn stands below what it attacks.)
        if is(step(sq, (-1, by)), PAWN) || is(step(sq, (1, by)), PAWN) {
            return true;
        }
        if JUMPS.iter().any(|d| is(step(sq, *d), KNIGHT)) || STRAIGHT.iter().chain(&SLANTED).any(|d| is(step(sq, *d), KING)) {
            return true;
        }
        let ray = |dirs: &[(i8, i8)], piece: i8| {
            dirs.iter().any(|d| {
                let mut s = sq;
                while let Some(n) = step(s, *d) {
                    let p = self.at[n as usize] * by;
                    if p != 0 {
                        return p == piece || p == QUEEN;
                    }
                    s = n;
                }
                false
            })
        };
        ray(&STRAIGHT, ROOK) || ray(&SLANTED, BISHOP)
    }

    fn check(&self, side: i8) -> bool {
        self.at.iter().position(|p| *p == KING * side).is_some_and(|k| self.attacked(k as u8, -side))
    }

    /// Moves by the way pieces go; the king may be left in check.
    fn rough(&self, captures: bool, out: &mut Vec<Move>) {
        let us = self.side;
        for from in 0..64u8 {
            let p = self.at[from as usize] * us;
            if p <= 0 {
                continue;
            }
            let mut add = |to: u8| {
                let taken = self.at[to as usize] * us;
                if taken <= 0 && (!captures || taken < 0) {
                    out.push(Move { from, to, into: 0 });
                }
                taken == 0
            };
            match p {
                PAWN => {
                    let last = |to: u8| to < 8 || to >= 56;
                    let mut pawn = |to: u8| {
                        if last(to) {
                            out.extend([QUEEN, KNIGHT, ROOK, BISHOP].map(|into| Move { from, to, into }));
                        } else {
                            out.push(Move { from, to, into: 0 });
                        }
                    };
                    for dx in [-1, 1] {
                        if let Some(to) = step(from, (dx, -us)).filter(|to| self.at[*to as usize] * us < 0 || self.passed == Some(*to)) {
                            pawn(to);
                        }
                    }
                    if let Some(to) = step(from, (0, -us)).filter(|to| self.at[*to as usize] == 0 && (!captures || last(*to))) {
                        pawn(to);
                        let home = from / 8 == if us > 0 { 6 } else { 1 };
                        if let Some(two) = step(to, (0, -us)).filter(|two| home && !captures && self.at[*two as usize] == 0) {
                            pawn(two);
                        }
                    }
                }
                KNIGHT => JUMPS.iter().filter_map(|d| step(from, *d)).for_each(|to| {
                    add(to);
                }),
                KING => {
                    STRAIGHT.iter().chain(&SLANTED).filter_map(|d| step(from, *d)).for_each(|to| {
                        add(to);
                    });
                    let c = if us > 0 { 0 } else { 2 };
                    let free = |a: u8, b: u8| (a..=b).all(|s| self.at[s as usize] == 0);
                    let safe = |a: u8, b: u8| (a..=b).all(|s| !self.attacked(s, -us));
                    if !captures && self.castle[c] && free(from + 1, from + 2) && safe(from, from + 2) {
                        out.push(Move { from, to: from + 2, into: 0 });
                    }
                    if !captures && self.castle[c + 1] && free(from - 3, from - 1) && safe(from - 2, from) {
                        out.push(Move { from, to: from - 2, into: 0 });
                    }
                }
                _ => {
                    let dirs = [(p != BISHOP).then_some(STRAIGHT), (p != ROOK).then_some(SLANTED)];
                    for d in dirs.iter().flatten().flatten() {
                        let mut s = from;
                        while let Some(n) = step(s, *d) {
                            if !add(n) {
                                break;
                            }
                            s = n;
                        }
                    }
                }
            }
        }
    }

    fn after(&self, m: Move) -> Pos {
        let mut n = *self;
        let (from, to) = (m.from as usize, m.to as usize);
        let p = self.at[from];
        n.quiet = if p.abs() == PAWN || self.at[to] != 0 { 0 } else { self.quiet + 1 };
        n.at[to] = if m.into != 0 { m.into * self.side } else { p };
        n.at[from] = 0;
        n.passed = None;
        if p.abs() == PAWN {
            if self.passed == Some(m.to) {
                n.at[(m.to as i8 + 8 * self.side) as usize] = 0;
            }
            if from.abs_diff(to) == 16 {
                n.passed = Some(((from + to) / 2) as u8);
            }
        }
        if p.abs() == KING && from.abs_diff(to) == 2 {
            let (rook, beside) = if to > from { (from + 3, from + 1) } else { (from - 4, from - 1) };
            n.at[beside] = n.at[rook];
            n.at[rook] = 0;
        }
        // A king or rook that moved, or a rook taken, ends castling there.
        for (c, squares) in [[60, 63], [60, 56], [4, 7], [4, 0]].iter().enumerate() {
            n.castle[c] &= !squares.contains(&from) && !squares.contains(&to);
        }
        n.side = -self.side;
        n
    }

    fn moves(&self) -> Vec<Move> {
        let mut all = Vec::with_capacity(48);
        self.rough(false, &mut all);
        all.retain(|m| !self.after(*m).check(self.side));
        all
    }

    /// Too few pieces left for anyone to win.
    fn bare(&self) -> bool {
        let left: Vec<i8> = self.at.iter().map(|p| p.abs()).filter(|p| *p != 0 && *p != KING).collect();
        left.is_empty() || (left.len() == 1 && matches!(left[0], KNIGHT | BISHOP))
    }

    /// How good it is for the side to move, in hundredths of a pawn.
    fn worth(&self) -> i32 {
        let heavy: i32 = self.at.iter().map(|p| match p.abs() { QUEEN => 9, ROOK => 5, KNIGHT | BISHOP => 3, _ => 0 }).sum();
        let late = heavy <= 20;
        let mut sum = 0;
        for (i, &p) in self.at.iter().enumerate() {
            if p == 0 {
                continue;
            }
            let own = p.signum() as i32;
            let (x, y) = ((i % 8) as i32, if p > 0 { 7 - (i / 8) as i32 } else { (i / 8) as i32 });
            // 0 at the edge … 6 in the middle.
            let mid = 7 - ((2 * x - 7).abs() + (2 * y - 7).abs()) / 2;
            sum += own
                * match p.abs() {
                    PAWN => {
                        let centre = if (2..=5).contains(&x) { y * 4 } else { 0 };
                        100 + if late { y * y * 3 } else { y * 3 + centre }
                    }
                    KNIGHT => 300 + mid * 8,
                    BISHOP => 318 + mid * 4 + if y == 0 { -8 } else { 0 },
                    ROOK => 500 + if y == 6 { 20 } else { 0 } + if (3..=4).contains(&x) { 8 } else { 0 },
                    QUEEN => 900 + mid * 2,
                    _ if late => mid * 10,
                    _ => -y * 25 + if y == 0 && (x <= 2 || x == 6) { 30 } else { 0 },
                };
        }
        sum * self.side as i32
    }
}

const WON: i32 = 100_000;

/// The one that thinks.
struct Thinker<'a> {
    stop: &'a AtomicBool,
    until: Instant,
    nodes: u32,
    /// Positions of the game so far: going back to one is a draw.
    seen: &'a [Pos],
}

impl Thinker<'_> {
    fn late(&mut self) -> bool {
        self.nodes += 1;
        self.nodes % 1024 == 0 && (self.stop.load(Ordering::Relaxed) || Instant::now() > self.until)
    }

    fn order(pos: &Pos, all: &mut [Move], first: Option<Move>) {
        let gain = |m: &Move| {
            let (p, taken) = (pos.at[m.from as usize].abs() as i32, pos.at[m.to as usize].abs() as i32);
            if Some(*m) == first { 1000 } else if taken != 0 { 100 + taken * 10 - p } else { m.into as i32 * 10 }
        };
        all.sort_by_key(|m| -gain(m));
    }

    /// Only captures, until the board is calm. `None`: out of time.
    fn calm(&mut self, pos: &Pos, mut low: i32, high: i32, depth: u32) -> Option<i32> {
        if self.late() {
            return None;
        }
        let now = pos.worth();
        if now >= high || depth == 0 {
            return Some(now);
        }
        low = low.max(now);
        let mut all = Vec::with_capacity(16);
        pos.rough(true, &mut all);
        Self::order(pos, &mut all, None);
        for m in all {
            let next = pos.after(m);
            if next.check(pos.side) {
                continue;
            }
            let v = -self.calm(&next, -high, -low, depth - 1)?;
            if v >= high {
                return Some(v);
            }
            low = low.max(v);
        }
        Some(low)
    }

    fn search(&mut self, pos: &Pos, depth: u32, mut low: i32, high: i32, ply: i32) -> Option<i32> {
        if self.late() {
            return None;
        }
        if ply > 0 && (pos.quiet >= 100 || pos.bare() || self.seen.iter().any(|p| p.at == pos.at && p.side == pos.side)) {
            return Some(0);
        }
        let check = pos.check(pos.side);
        if depth == 0 && !check {
            return self.calm(pos, low, high, 6);
        }
        let mut all = Vec::with_capacity(48);
        pos.rough(false, &mut all);
        Self::order(pos, &mut all, None);
        let mut any = false;
        for m in all {
            let next = pos.after(m);
            if next.check(pos.side) {
                continue;
            }
            any = true;
            let v = -self.search(&next, depth.saturating_sub(1), -high, -low, ply + 1)?;
            if v >= high {
                return Some(v);
            }
            low = low.max(v);
        }
        Some(if any { low } else if check { ply - WON } else { 0 })
    }
}

/// Levels: (depth, random hundredths of a pawn, time).
const LEVELS: [(u32, f32, u64); 3] = [(1, 140.0, 300), (3, 25.0, 1500), (32, 0.0, 2200)];

fn think(pos: &Pos, seen: &[Pos], level: usize, stop: &AtomicBool) -> Option<Move> {
    let (deepest, slack, ms) = LEVELS[level.min(2)];
    let mut rng = Rng::new();
    let mut all = pos.moves();
    let mut th = Thinker { stop, until: Instant::now() + Duration::from_millis(ms), nodes: 0, seen };
    let mut best = *all.first()?;
    for depth in 1..=deepest {
        Thinker::order(pos, &mut all, Some(best));
        let mut top = (-2 * WON, best);
        for m in &all {
            let noise = (rng.next() * slack) as i32;
            // (With noise every value has to be exact.)
            let low = if slack > 0.0 { -2 * WON } else { top.0 };
            let Some(v) = th.search(&pos.after(*m), depth - 1, -2 * WON, -low, 1) else {
                // Out of time: what was found deeper so far still counts.
                return Some(if top.0 > -2 * WON { top.1 } else { best });
            };
            if -v + noise > top.0 {
                top = (-v + noise, *m);
            }
        }
        best = top.1;
        if top.0.abs() > WON - 100 {
            break;
        }
    }
    Some(best)
}

fn name(m: Move) -> String {
    let sq = |s: u8| format!("{}{}", (b'a' + s % 8) as char, 8 - s / 8);
    let into = ["", "", "n", "b", "r", "q", ""][m.into as usize];
    format!("{}{}{into}", sq(m.from), sq(m.to))
}

fn read(pos: &Pos, text: &str) -> Option<Move> {
    pos.moves().into_iter().find(|m| name(*m) == text)
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum End {
    Mate,
    Stalemate,
    Draw,
}

#[derive(Clone, Copy)]
enum Hit {
    New,
    Undo,
    Turn,
    Level(usize),
    Into(i8),
}

pub struct Chess {
    /// Every position since the start; the last one is on the board.
    line: Vec<Pos>,
    done: Vec<Move>,
    /// 0..=2 = `LEVELS`, 3 = two people.
    level: usize,
    /// The person's side against the computer, and the side at the bottom.
    me: i8,
    end: Option<End>,
    picked: Option<u8>,
    /// Moves of the position on the board.
    can: Vec<Move>,
    /// A piece held by the pointer.
    held: bool,
    pointer: (f32, f32),
    /// A pawn at the end waits for what it becomes.
    becomes: Option<(u8, u8)>,
    /// The last move gliding: 0…1.
    glide: f32,
    board: Rect,
    hits: Hits<Hit>,
    thinking: Option<(mpsc::Receiver<Option<Move>>, Arc<AtomicBool>, Instant)>,
    pictures: Vec<(u32, Color, i8, Arc<Image>)>,
}

impl Chess {
    pub fn new() -> Chess {
        let mut c = Chess {
            line: vec![Pos::start()],
            done: Vec::new(),
            level: 1,
            me: 1,
            end: None,
            picked: None,
            can: Vec::new(),
            held: false,
            pointer: (0.0, 0.0),
            becomes: None,
            glide: 1.0,
            board: Rect::default(),
            hits: Hits::new(),
            thinking: None,
            pictures: Vec::new(),
        };
        if let Some(j) = load("chess.json") {
            c.level = j.get("level").and_then(|v| v.num()).map_or(1, |v| (v as usize).min(3));
            c.me = if j.get("black").and_then(|v| v.bool()) == Some(true) { -1 } else { 1 };
            for m in j.get("moves").and_then(|v| v.str()).unwrap_or("").split(' ') {
                let Some(m) = read(c.pos(), m) else { break };
                c.line.push(c.pos().after(m));
                c.done.push(m);
            }
        }
        c.settle();
        c
    }

    fn pos(&self) -> &Pos {
        self.line.last().expect("never empty")
    }

    fn save(&self) {
        let moves: Vec<String> = if self.end.is_some() { Vec::new() } else { self.done.iter().map(|m| name(*m)).collect() };
        store("chess.json", &J::obj_from([("level", J::Num(self.level as f64)), ("black", J::Bool(self.me < 0)), ("moves", J::s(moves.join(" ")))]));
    }

    /// After the board changed: what can be done, is it over, whose turn.
    fn settle(&mut self) {
        let pos = *self.pos();
        self.can = pos.moves();
        (self.picked, self.held, self.becomes) = (None, false, None);
        let again = self.line.iter().filter(|p| p.at == pos.at && p.side == pos.side && p.castle == pos.castle && p.passed == pos.passed).count() >= 3;
        self.end = if self.can.is_empty() {
            Some(if pos.check(pos.side) { End::Mate } else { End::Stalemate })
        } else {
            (again || pos.quiet >= 100 || pos.bare()).then_some(End::Draw)
        };
        self.hush();
        if self.end.is_none() && self.level < 3 && pos.side != self.me {
            let (tx, rx) = mpsc::channel();
            let stop = Arc::new(AtomicBool::new(false));
            let (seen, level, flag) = (self.line.clone(), self.level, stop.clone());
            std::thread::spawn(move || {
                let _ = tx.send(think(&pos, &seen, level, &flag));
            });
            self.thinking = Some((rx, stop, Instant::now()));
        }
    }

    fn hush(&mut self) {
        if let Some((_, stop, _)) = self.thinking.take() {
            stop.store(true, Ordering::Relaxed);
        }
    }

    fn play(&mut self, m: Move, glide: bool) {
        self.line.push(self.pos().after(m));
        self.done.push(m);
        self.glide = if glide { 0.0 } else { 1.0 };
        self.settle();
        self.save();
    }

    /// The person moves there, if they can.
    fn try_move(&mut self, from: u8, to: u8, glide: bool) -> bool {
        let all: Vec<Move> = self.can.iter().filter(|m| m.from == from && m.to == to).copied().collect();
        match all[..] {
            [] => return false,
            [m] => self.play(m, glide),
            _ => {
                self.becomes = Some((from, to));
                self.held = false;
            }
        }
        true
    }

    fn mine(&self, sq: u8) -> bool {
        let pos = self.pos();
        self.end.is_none() && self.thinking.is_none() && pos.at[sq as usize] * pos.side > 0
    }

    fn restart(&mut self) {
        self.line.truncate(1);
        self.done.clear();
        self.glide = 1.0;
        self.settle();
        self.save();
    }

    fn undo(&mut self) {
        // Against the computer: back to the person's own turn.
        let n = if self.level < 3 && self.pos().side == self.me { 2 } else { 1 };
        let keep = self.done.len().saturating_sub(n);
        self.done.truncate(keep);
        self.line.truncate(keep + 1);
        self.glide = 1.0;
        self.settle();
        self.save();
    }

    fn act(&mut self, h: Hit) {
        match h {
            Hit::New => self.restart(),
            Hit::Undo => self.undo(),
            Hit::Turn => {
                self.me = -self.me;
                self.settle();
                self.save();
            }
            Hit::Level(l) => {
                self.level = l;
                self.settle();
                self.save();
            }
            Hit::Into(into) => {
                if let Some((from, to)) = self.becomes.take() {
                    self.play(Move { from, to, into }, true);
                }
            }
        }
    }

    /// Where a square is, seen from the bottom player.
    fn square(&self, sq: u8) -> Rect {
        let s = self.board.w / 8.0;
        let i = if self.me > 0 { sq } else { 63 - sq };
        Rect::new(self.board.x + (i % 8) as f32 * s, self.board.y + (i / 8) as f32 * s, s, s)
    }

    fn square_at(&self, x: f32, y: f32) -> Option<u8> {
        self.board.contains(x, y).then(|| {
            let s = self.board.w / 8.0;
            let i = (((y - self.board.y) / s) as u8).min(7) * 8 + (((x - self.board.x) / s) as u8).min(7);
            if self.me > 0 { i } else { 63 - i }
        })
    }

    fn picture(&mut self, piece: i8, px: f32, color: Color) -> Arc<Image> {
        let px = px.round().max(1.0) as u32;
        if let Some(p) = self.pictures.iter().find(|p| (p.0, p.1, p.2) == (px, color, piece.abs())) {
            return p.3.clone();
        }
        let img = Arc::new(crate::shape::draw(crate::shape::PIECES[piece.unsigned_abs() as usize - 1], px, color));
        if self.pictures.len() > 40 {
            self.pictures.clear();
        }
        self.pictures.push((px, color, piece.abs(), img.clone()));
        img
    }

    /// A piece in the middle of `r`: its fill, and a rim that keeps it apart
    /// from any square.
    fn piece(&mut self, ui: &mut Ui, piece: i8, r: Rect) {
        let c = &ui.theme.roles;
        let dark = |a: Color, b: Color| if a.luminance() < b.luminance() { (a, b) } else { (b, a) };
        let (black, white) = dark(c.primary, c.on_primary);
        let (fill, rim) = if piece > 0 { (white.mix(Color::WHITE, 0.55), black.mix(Color::BLACK, 0.45)) } else { (black.mix(Color::BLACK, 0.62), white.mix(Color::WHITE, 0.3)) };
        let size = r.w * 0.8;
        let at = Rect::new((r.x + (r.w - size) * 0.5).round(), (r.y + (r.h - size) * 0.5).round(), size.round(), size.round());
        let edge = self.picture(piece, size, rim);
        let d = (1.3 * ui.scale).max(1.0);
        for (dx, dy) in [(-d, 0.0), (d, 0.0), (0.0, -d), (0.0, d), (-d * 0.7, -d * 0.7), (d * 0.7, -d * 0.7), (-d * 0.7, d * 0.7), (d * 0.7, d * 0.7)] {
            ui.scene.push_image(Rect::new(at.x + dx, at.y + dy, at.w, at.h), 0.0, edge.clone());
        }
        let body = self.picture(piece, size, fill);
        ui.scene.push_image(at, 0.0, body);
    }

    fn status(&self) -> String {
        let side = self.pos().side;
        let who = |side: i8| if self.level == 3 { t(if side > 0 { "White" } else { "Black" }) } else if side == self.me { t("You") } else { t("Computer") };
        match self.end {
            Some(End::Mate) => format!("{} · {}", t("Checkmate"), format_args!("{}: {}", t("Winner"), who(-side))),
            Some(End::Stalemate) => t("Stalemate: a draw").into(),
            Some(End::Draw) => t("A draw").into(),
            None if self.thinking.is_some() => t("The computer is thinking…").into(),
            None if self.pos().check(side) => format!("{} · {}", t("Check"), who(side)),
            None if self.level == 3 => t(if side > 0 { "White to move" } else { "Black to move" }).into(),
            None => t("Your move").into(),
        }
    }

    /// Pieces of `side` that are off the board, small ones first.
    fn lost(&self, side: i8) -> Vec<i8> {
        let mut out = Vec::new();
        for (p, n) in [(PAWN, 8), (KNIGHT, 2), (BISHOP, 2), (ROOK, 2), (QUEEN, 1)] {
            let left = self.pos().at.iter().filter(|x| **x == p * side).count();
            out.extend(std::iter::repeat_n(p * side, n - left.min(n)));
        }
        out
    }
}

impl App for Chess {
    fn app_id(&self) -> &'static str {
        "leafy-chess"
    }
    fn title(&self) -> String {
        t("Chess").into()
    }
    fn size(&self) -> (u32, u32) {
        (940, 680)
    }

    fn paint(&mut self, ui: &mut Ui, area: Rect) {
        self.hits.clear();
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        let pad = 16.0 * s;
        let wide = area.w > area.h * 1.12;
        let frame = 10.0 * s;
        let room = if wide { (area.h - 2.0 * pad).min(area.w - 300.0 * s - 3.0 * pad) } else { (area.w - 2.0 * pad).min(area.h - 236.0 * s - 3.0 * pad) }.max(160.0 * s);
        let cell = ((room - 2.0 * frame) / 8.0).floor();
        let side = cell * 8.0 + 2.0 * frame;
        let outer = if wide { Rect::new(area.x + pad, area.y + (area.h - side) * 0.5, side, side) } else { Rect::new(area.x + (area.w - side) * 0.5, area.y + pad, side, side) };
        ui::pane(ui.scene, ui.theme, outer, Corners::uniform(28.0 * s), ui.theme.card());
        self.board = Rect::new((outer.x + frame).round(), (outer.y + frame).round(), cell * 8.0, cell * 8.0);
        let (light, dark) = (c.surface.mix(c.primary, 0.42), c.surface.mix(c.primary, 0.2));
        let last = self.done.last().copied();
        let pos = *self.pos();
        for sq in 0..64u8 {
            let r = self.square(sq);
            let i = if self.me > 0 { sq } else { 63 - sq };
            // The board's own corners are round.
            let round = |on: bool| if on { 18.0 * s } else { 0.0 };
            let k = Corners { tl: round(i == 0), tr: round(i == 7), bl: round(i == 56), br: round(i == 63) };
            let mut col = if (i % 8 + i / 8) % 2 == 0 { light } else { dark };
            if last.is_some_and(|m| m.from == sq || m.to == sq) {
                col = col.mix(c.tertiary, 0.45);
            }
            if pos.at[sq as usize] == KING * pos.side && pos.check(pos.side) {
                col = col.mix(c.error, 0.6);
            }
            ui.scene.push_solid_corners(r, k, col);
            if i % 8 == 0 || i >= 56 {
                let ink = c.on_surface.with_alpha(0.65);
                if i % 8 == 0 {
                    ui::label(ui, &format!("{}", 8 - sq / 8), ui::BOLD, 10.0, r.x + 5.0 * s, r.y + if i == 0 { 14.0 } else { 10.0 } * s, ink, r);
                }
                if i >= 56 {
                    ui::label(ui, &format!("{}", (b'a' + sq % 8) as char), ui::BOLD, 10.0, r.right() - if i == 63 { 15.0 } else { 11.0 } * s, r.bottom() - 9.0 * s, ink, r);
                }
            }
        }
        if let Some(from) = self.picked {
            let r = self.square(from);
            ui.scene.push_solid(r, cell * 0.3, c.primary.with_alpha(0.55));
            for m in self.can.clone().iter().filter(|m| m.from == from) {
                let r = self.square(m.to);
                if ui.hovered(r) {
                    ui.scene.push_solid(r, cell * 0.3, c.primary.with_alpha(0.35));
                }
                if pos.at[m.to as usize] != 0 || pos.passed == Some(m.to) && pos.at[from as usize].abs() == PAWN {
                    let w = (cell * 0.07).max(2.0);
                    let hole = Rect::new(r.x + w, r.y + w, r.w - 2.0 * w, r.h - 2.0 * w);
                    ui.scene.push_ring_corners(r, Corners::uniform(cell * 0.3), hole, Corners::uniform(cell * 0.3 - w), c.primary);
                } else {
                    let d = cell * 0.26;
                    ui.scene.push_solid(Rect::new(r.x + (cell - d) * 0.5, r.y + (cell - d) * 0.5, d, d), d * 0.5, c.primary.with_alpha(0.8));
                }
            }
        }
        // Pieces; the one that moves is on top.
        let mut top = None;
        for sq in 0..64u8 {
            let p = pos.at[sq as usize];
            if p == 0 {
                continue;
            }
            let mut r = self.square(sq);
            if self.held && self.picked == Some(sq) {
                r = Rect::new(self.pointer.0 - cell * 0.6, self.pointer.1 - cell * 0.7, cell * 1.2, cell * 1.2);
                top = Some((p, r));
            } else if last.is_some_and(|m| m.to == sq) && self.glide < 1.0 {
                let from = self.square(last.map_or(sq, |m| m.from));
                let k = 1.0 - (1.0 - self.glide).powi(3);
                (r.x, r.y) = (from.x + (r.x - from.x) * k, from.y + (r.y - from.y) * k);
                top = Some((p, r));
            } else {
                self.piece(ui, p, r);
            }
        }
        if let Some((p, r)) = top {
            self.piece(ui, p, r);
        }

        // ---- the side panel
        let x = if wide { outer.right() + pad } else { area.x + pad };
        let w = area.right() - pad - x;
        let mut y = if wide { outer.y } else { outer.bottom() + pad };
        let card = Rect::new(x, y, w, 96.0 * s);
        let over = self.end.is_some();
        ui::pane(ui.scene, ui.theme, card, Corners::uniform(24.0 * s), if over { c.primary_container } else { ui.theme.card() });
        let ink = if over { c.on_primary_container } else { c.on_surface };
        let text = ui::fit(ui, &self.status(), ui::BOLD, 17.0, w - 32.0 * s);
        ui::label(ui, &text, ui::BOLD, 17.0, x + 16.0 * s, y + 26.0 * s, ink, card);
        for (row, side) in [self.me, -self.me].into_iter().enumerate() {
            let small = 20.0 * s;
            for (i, p) in self.lost(side).into_iter().enumerate() {
                let r = Rect::new(x + 14.0 * s + i as f32 * small * 0.74, y + (44.0 + 23.0 * row as f32) * s, small, small);
                if r.right() < card.right() {
                    self.piece(ui, p, r);
                }
            }
        }
        y += 96.0 * s + 10.0 * s;
        let names = [t("Easy"), t("Average"), t("Hard"), t("Two people")];
        y = kit::chips(ui, &mut self.hits, "level", Rect::new(x, y, w, 200.0 * s), y, "", &names, Some(self.level), Hit::Level);
        y += 4.0 * s;
        let gap = 8.0 * s;
        let half = (w - gap) * 0.5;
        let h = 42.0 * s;
        let new = Rect::new(x, y, if wide { w } else { half }, h);
        self.hits.add(new, Hit::New);
        ui::pill_button(ui, "new", new, Some(glyph::PLUS), t("New game"), true);
        if wide {
            y += h + gap;
        }
        let undo = Rect::new(if wide { x } else { x + half + gap }, y, half, h);
        self.hits.add(undo, Hit::Undo);
        ui::pill_button(ui, "undo", undo, Some(glyph::ARROW_LEFT), t("Undo"), false);
        if wide {
            let turn = Rect::new(x + half + gap, y, half, h);
            self.hits.add(turn, Hit::Turn);
            ui::pill_button(ui, "turn", turn, Some(leafy_shell::iconfont::glyph::REPEAT), t("Swap sides"), false);
        }

        if let Some((_, to)) = self.becomes {
            ui.scene.push_solid(outer, 28.0 * s, c.surface.with_alpha(0.6));
            let side = pos.side;
            let at = self.square(to);
            let w = cell * 4.4 + 32.0 * s;
            let r = Rect::new((at.x + cell * 0.5 - w * 0.5).clamp(outer.x, outer.right() - w), outer.y + (outer.h - cell * 1.2 - 32.0 * s) * 0.5, w, cell * 1.2 + 16.0 * s);
            ui::pane(ui.scene, ui.theme, r, Corners::uniform(24.0 * s), c.container);
            self.hits.clear();
            for (i, p) in [QUEEN, KNIGHT, ROOK, BISHOP].into_iter().enumerate() {
                let b = Rect::new(r.x + 10.0 * s + i as f32 * (cell * 1.1 + 4.0 * s), r.y + (r.h - cell * 1.1) * 0.5, cell * 1.1, cell * 1.1);
                if ui.hovered(b) {
                    ui.scene.push_solid(b, b.h * 0.3, c.primary.with_alpha(0.3));
                }
                self.piece(ui, p * side, b);
                self.hits.add(b, Hit::Into(p));
            }
        }
    }

    fn event(&mut self, cx: &mut Cx, _area: Rect, ev: &Ev) {
        match ev {
            Ev::Move(x, y) => {
                self.pointer = (*x, *y);
                let on = self.square_at(*x, *y).is_some_and(|sq| self.mine(sq));
                cx.cursor = if self.held { Cursor::Grabbing } else if self.hits.at(*x, *y).is_some() || on { Cursor::Pointer } else { Cursor::Default };
            }
            Ev::Down { x, y, button } if *button == BTN_LEFT && self.becomes.is_none() => {
                self.pointer = (*x, *y);
                if let Some(sq) = self.square_at(*x, *y) {
                    if self.mine(sq) {
                        self.held = true;
                        self.picked = Some(sq);
                    } else if let Some(from) = self.picked.take() {
                        self.try_move(from, sq, true);
                    }
                }
            }
            Ev::Up { x, y, button } if *button == BTN_LEFT => {
                if std::mem::take(&mut self.held) {
                    if let (Some(from), Some(to)) = (self.picked, self.square_at(*x, *y)) {
                        if from != to {
                            self.try_move(from, to, false);
                        }
                    }
                } else if let Some(h) = self.hits.at(*x, *y) {
                    self.act(h);
                } else if self.becomes.is_some() && self.square_at(*x, *y).is_some_and(|sq| self.becomes.is_some_and(|b| b.1 != sq)) {
                    self.becomes = None;
                }
            }
            Ev::Key(k) if k.sym == sym::ESCAPE => {
                if self.picked.take().is_none() && self.becomes.take().is_none() {
                    cx.close = true;
                }
            }
            Ev::Key(k) if k.ctrl && k.sym | 0x20 == 0x7a => self.undo(),
            _ => {}
        }
        cx.redraw();
    }

    fn animating(&self) -> bool {
        self.glide < 1.0
    }
    fn tick(&mut self, dt: f32) {
        self.glide = (self.glide + dt / 0.28).min(1.0);
    }
    fn wakeup(&self) -> Option<Duration> {
        self.thinking.as_ref().map(|_| Duration::from_millis(50))
    }
    fn poll(&mut self) -> bool {
        // An answer at once looks like a mistake: half a second at least.
        let Some((rx, _, since)) = &self.thinking else { return false };
        if since.elapsed() < Duration::from_millis(500) {
            return false;
        }
        let Ok(m) = rx.try_recv() else { return false };
        self.thinking = None;
        if let Some(m) = m {
            self.play(m, true);
        }
        true
    }
    fn touch_drags(&self) -> bool {
        true
    }
    fn closing(&mut self) {
        self.hush();
        self.save();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn from_fen(fen: &str) -> Pos {
        let f: Vec<&str> = fen.split(' ').collect();
        let mut p = Pos { at: [0; 64], side: if f[1] == "w" { 1 } else { -1 }, castle: ['K', 'Q', 'k', 'q'].map(|c| f[2].contains(c)), passed: None, quiet: 0 };
        let mut i = 0;
        for ch in f[0].chars().filter(|c| *c != '/') {
            if let Some(n) = ch.to_digit(10) {
                i += n as usize;
            } else {
                let k = "pnbrqk".find(ch.to_ascii_lowercase()).unwrap() as i8 + 1;
                p.at[i] = if ch.is_uppercase() { k } else { -k };
                i += 1;
            }
        }
        p
    }

    fn count(p: &Pos, depth: u32) -> u64 {
        if depth == 0 { 1 } else { p.moves().iter().map(|m| count(&p.after(*m), depth - 1)).sum() }
    }

    #[test]
    fn the_rules_are_right() {
        // The well-known numbers of positions ("perft").
        assert_eq!((count(&Pos::start(), 1), count(&Pos::start(), 2), count(&Pos::start(), 3), count(&Pos::start(), 4)), (20, 400, 8902, 197_281));
        let busy = from_fen("r3k2r/p1ppqpb1/bn2pnp1/3PN3/1p2P3/2N2Q1p/PPPBBPPP/R3K2R w KQkq -");
        assert_eq!((count(&busy, 1), count(&busy, 2), count(&busy, 3)), (48, 2039, 97_862));
        let ends = from_fen("8/2p5/3p4/KP5r/1R3p1k/8/4P1P1/8 w - -");
        assert_eq!((count(&ends, 1), count(&ends, 2), count(&ends, 3), count(&ends, 4)), (14, 191, 2812, 43_238));
        let into = from_fen("r3k2r/Pppp1ppp/1b3nbN/nP6/BBP1P3/q4N2/Pp1P2PP/R2Q1RK1 w kq -");
        assert_eq!((count(&into, 1), count(&into, 2), count(&into, 3)), (6, 264, 9467));
    }

    #[test]
    fn it_mates_when_it_can_and_takes_what_hangs() {
        let go = AtomicBool::new(false);
        let mate = from_fen("6k1/5ppp/8/8/8/8/5PPP/R5K1 w - -");
        assert_eq!(name(think(&mate, &[], 2, &go).unwrap()), "a1a8");
        let queen = from_fen("k7/8/8/3q4/8/2N5/8/K7 w - -");
        assert_eq!(name(think(&queen, &[], 1, &go).unwrap()), "c3d5");
    }

    #[test]
    fn a_game_ends_and_can_be_taken_back() {
        let mut c = Chess::new();
        c.level = 3;
        for m in ["f2f3", "e7e5", "g2g4", "d8h4"] {
            let m = read(c.pos(), m).unwrap();
            c.play(m, false);
        }
        assert_eq!(c.end, Some(End::Mate));
        c.undo();
        assert_eq!((c.end, c.done.len(), c.pos().side), (None, 3, -1));
        assert!(from_fen("8/8/4k3/8/8/3BK3/8/8 w - -").bare());
    }
}
