//! On-screen keyboard, after Gboard on Android 16/17 (M3 Expressive).
//!
//! Shown when a text field gets focus and the last input was a finger, the
//! pen or the pad (`Shell::osk_show`), hidden when the field goes away, with
//! back, the hide key or a swipe down. Polish QWERTY with Gboard's long-press
//! accents and top-row digits, two symbol pages and a number pad for number
//! fields. The panel is the same glass as every shell panel (the sliders
//! change it too); keys are fully round at rest and morph to the active
//! radius (height × 0.3) under the finger.
//!
//! Output is `Out`: text goes to the field through text-input, Backspace
//! and Enter go as key events.

use leafy_core::spring::{tokens, Spring, SpringState};
use leafy_core::theme::Theme;
use leafy_render::{Corners, Rect, Scene, TextEngine, TextQuad};
use std::time::{Duration, Instant};

pub const KEY_BACKSPACE: u32 = 14;
pub const KEY_ENTER: u32 = 28;

/// Gboard's default long-press delay.
pub const LONG_PRESS: Duration = Duration::from_millis(300);
const REPEAT_DELAY: Duration = Duration::from_millis(400);
const DOUBLE_TAP: Duration = Duration::from_millis(300);
const MORPH_S: f32 = 0.09;

/// The panel's top corners, in dp.
const CORNER: f32 = 28.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Purpose {
    #[default]
    Text,
    Digits,
    Phone,
    Email,
    Url,
    Password,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Letters,
    Symbols,
    More,
    Numpad,
    Emoji,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shift {
    Off,
    Once,
    Locked,
}

#[derive(Clone, Debug, PartialEq)]
pub enum KeyKind {
    /// Lowercase for letters (shift applies), literal otherwise.
    Char(String),
    Shift,
    Backspace,
    Enter,
    Space,
    ToPage(Page),
    /// A kind of emoji (`emojipad::KINDS`).
    Kind(usize),
    Hide,
}

#[derive(Clone, Debug)]
pub struct Key {
    pub kind: KeyKind,
    pub rect: Rect,
    /// Long-press options (Gboard shows the top-row digit first).
    pub more: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Out {
    Text(String),
    Key(u32),
    Hide,
}

#[derive(Clone, Debug)]
struct Accents {
    options: Vec<String>,
    cells: Vec<Rect>,
    selected: usize,
}

#[derive(Clone, Debug)]
struct Press {
    id: i32,
    key: Option<usize>,
    at: Instant,
    y0: f32,
    accents: Option<Accents>,
    repeat_next: Option<Instant>,
    /// The long press already acted (digit typed or popup shown).
    long_done: bool,
    /// Started on the toolbar: a swipe down hides.
    toolbar: bool,
}

pub struct Osk {
    pub open: bool,
    anim: SpringState,
    pub page: Page,
    pub shift: Shift,
    /// Shift was set by auto-capitalisation (cleared by context, not kept).
    shift_auto: bool,
    pub purpose: Purpose,
    auto_cap: bool,
    last_shift_tap: Option<Instant>,
    presses: Vec<Press>,
    /// Keys and panel of the last layout (panel at rest, fully open).
    pub keys: Vec<Key>,
    pub panel: Rect,
    toolbar: Rect,
    hide_btn: Rect,
    key_h: f32,
    /// Keys that were let go, for the shape to spring back.
    released: Vec<(usize, Instant)>,
    out: Vec<Out>,
    pub emoji: crate::emojipad::EmojiPad,
}

impl Default for Osk {
    fn default() -> Self {
        Self {
            open: false,
            anim: SpringState::at(0.0),
            page: Page::Letters,
            shift: Shift::Off,
            shift_auto: false,
            purpose: Purpose::Text,
            auto_cap: false,
            last_shift_tap: None,
            presses: Vec::new(),
            keys: Vec::new(),
            panel: Rect::new(0.0, 0.0, 0.0, 0.0),
            toolbar: Rect::new(0.0, 0.0, 0.0, 0.0),
            hide_btn: Rect::new(0.0, 0.0, 0.0, 0.0),
            key_h: 0.0,
            released: Vec::new(),
            out: Vec::new(),
            emoji: Default::default(),
        }
    }
}

fn accents_for(c: &str) -> &'static [&'static str] {
    match c {
        "a" => &["ą", "á", "à", "â", "ä", "ã", "å", "æ"],
        "c" => &["ć", "č", "ç"],
        "e" => &["ę", "é", "è", "ê", "ë", "ě"],
        "i" => &["í", "ì", "î", "ï"],
        "l" => &["ł"],
        "n" => &["ń", "ñ", "ň"],
        "o" => &["ó", "ö", "ô", "ò", "õ", "ø", "œ"],
        "s" => &["ś", "š", "ß"],
        "u" => &["ú", "ü", "ù", "û", "ů"],
        "y" => &["ý", "ÿ"],
        "z" => &["ż", "ź", "ž"],
        "$" => &["zł", "€", "£", "¥", "¢"],
        "." => &["…", "?", "!", ",", "'", "\"", ":", ";", "/", "@", "-"],
        "-" => &["–", "—", "_"],
        "?" => &["¿"],
        "!" => &["¡"],
        "\"" => &["„", "”", "«", "»"],
        "'" => &["‚", "’", "‘"],
        _ => &[],
    }
}

/// One row: (key, width in units).
type Row = Vec<(KeyKind, f32)>;

fn chars(s: &str) -> Row {
    s.split(' ').map(|c| (KeyKind::Char(c.to_string()), 1.0)).collect()
}

impl Osk {
    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Finger `id` (-1: the pointer) is down on the keyboard.
    pub fn pressing(&self, id: i32) -> bool {
        self.presses.iter().any(|p| p.id == id)
    }

    /// 0 = hidden, 1 = fully up.
    pub fn t(&self) -> f32 {
        self.anim.position.clamp(0.0, 1.0)
    }

    pub fn is_moving(&self) -> bool {
        self.anim.is_moving() || self.emoji.is_moving() || !self.presses.is_empty() || !self.released.is_empty()
    }

    pub fn show(&mut self, purpose: Purpose, auto_cap: bool, before: Option<&str>) {
        let fresh = !self.open || self.purpose != purpose;
        self.open = true;
        self.purpose = purpose;
        self.auto_cap = auto_cap && matches!(purpose, Purpose::Text);
        if fresh || self.page == Page::Emoji {
            self.page = match purpose {
                Purpose::Digits | Purpose::Phone => Page::Numpad,
                _ => Page::Letters,
            };
            self.shift = Shift::Off;
            self.shift_auto = false;
        }
        self.context(before);
    }

    pub fn hide(&mut self) {
        self.open = false;
        self.presses.clear();
    }

    /// The text before the cursor changed: capitalise a new sentence.
    pub fn context(&mut self, before: Option<&str>) {
        if !self.auto_cap || self.page != Page::Letters || self.shift == Shift::Locked {
            return;
        }
        let Some(before) = before else { return };
        let t = before.trim_end_matches(' ');
        let sentence = t.is_empty() || (t.len() < before.len() && t.ends_with(['.', '!', '?'])) || before.ends_with('\n');
        if sentence && self.shift == Shift::Off {
            self.shift = Shift::Once;
            self.shift_auto = true;
        } else if !sentence && self.shift_auto {
            self.shift = Shift::Off;
            self.shift_auto = false;
        }
    }

    /// Height the keyboard takes at the bottom of `screen` (for the work
    /// area: windows end above it, like Android's adjustResize).
    pub fn height(screen: Rect, scale: f32) -> f32 {
        let (key_h, gap_y, toolbar, pad) = Self::metrics(screen, scale);
        (toolbar + 4.0 * key_h + 3.0 * gap_y + pad).round()
    }

    fn metrics(screen: Rect, scale: f32) -> (f32, f32, f32, f32) {
        let key_h = (screen.h * 0.068).clamp(42.0 * scale, 60.0 * scale);
        (key_h, 8.0 * scale, 44.0 * scale, 10.0 * scale)
    }

    /// Space reserved under the windows while the keyboard is (going) up.
    pub fn reserve(&self, screen: Rect, scale: f32) -> f32 {
        if self.open {
            Self::height(screen, scale)
        } else {
            0.0
        }
    }

    fn rows(&self) -> Vec<Row> {
        use KeyKind::*;
        let comma = match self.purpose {
            Purpose::Email => "@",
            Purpose::Url => "/",
            _ => ",",
        };
        let bottom = |page: Page, label_left: Page, a: &str, b: &str| -> Row {
            // Emoji where words are typed.
            if page == Page::Letters && self.purpose == Purpose::Text {
                return vec![(ToPage(label_left), 1.5), (Char(a.into()), 1.0), (ToPage(Page::Emoji), 1.0), (Space, 4.0), (Char(b.into()), 1.0), (Enter, 1.5)];
            }
            vec![(ToPage(label_left), 1.5), (Char(a.into()), 1.0), (Space, 5.0), (Char(b.into()), 1.0), (Enter, 1.5)]
        };
        match self.page {
            Page::Letters => {
                let mut r3 = vec![(Shift, 1.5)];
                r3.extend(chars("z x c v b n m"));
                r3.push((Backspace, 1.5));
                vec![chars("q w e r t y u i o p"), chars("a s d f g h j k l"), r3, bottom(Page::Letters, Page::Symbols, comma, ".")]
            }
            Page::Symbols => {
                let mut r3 = vec![(ToPage(Page::More), 1.5)];
                r3.extend(chars("* \" ' : ; ! ?"));
                r3.push((Backspace, 1.5));
                vec![chars("1 2 3 4 5 6 7 8 9 0"), chars("@ # $ _ & - + ( ) /"), r3, bottom(Page::Symbols, Page::Letters, comma, ".")]
            }
            Page::More => {
                let mut r3 = vec![(ToPage(Page::Symbols), 1.5)];
                r3.extend(chars("% © ® ™ ✓ [ ]"));
                r3.push((Backspace, 1.5));
                vec![chars("~ ` | • √ π ÷ × ¶ ∆"), chars("£ ¢ € ¥ ^ ° = { } \\"), r3, bottom(Page::More, Page::Letters, "<", ">")]
            }
            // The list takes the place of the upper rows.
            Page::Emoji => {
                let mut last = vec![(ToPage(Page::Letters), 1.4)];
                last.extend((0..crate::emojipad::KINDS.len()).map(|i| (Kind(i), 0.8)));
                last.push((Backspace, 1.4));
                vec![Vec::new(), Vec::new(), Vec::new(), last]
            }
            Page::Numpad => {
                let phone = self.purpose == Purpose::Phone;
                vec![
                    vec![(Char("1".into()), 1.0), (Char("2".into()), 1.0), (Char("3".into()), 1.0), (Char(if phone { "+" } else { "-" }.into()), 1.0)],
                    vec![(Char("4".into()), 1.0), (Char("5".into()), 1.0), (Char("6".into()), 1.0), (Space, 1.0)],
                    vec![(Char("7".into()), 1.0), (Char("8".into()), 1.0), (Char("9".into()), 1.0), (Backspace, 1.0)],
                    vec![
                        (Char(if phone { "*" } else { "," }.into()), 1.0),
                        (Char("0".into()), 1.0),
                        (Char(if phone { "#" } else { "." }.into()), 1.0),
                        (Enter, 1.0),
                    ],
                ]
            }
        }
    }

    /// Place the keys at the bottom of `screen`, above `bottom` (the gesture
    /// strip). Cheap; called every frame the keyboard is drawn.
    pub fn layout(&mut self, screen: Rect, bottom: f32, scale: f32) {
        let (key_h, gap_y, toolbar_h, pad) = Self::metrics(screen, scale);
        let h = Self::height(screen, scale);
        let panel = Rect::new(screen.x, bottom - h, screen.w, h + (screen.bottom() - bottom).max(0.0));
        let gap_x = 6.0 * scale;
        let rows = self.rows();
        let numpad = self.page == Page::Numpad;
        let units = if numpad { 4.0 } else { 10.0 };
        let max_unit = if numpad { 130.0 } else { 100.0 } * scale;
        let avail = screen.w - 16.0 * scale;
        let content_w = avail.min(units * max_unit + (units - 1.0) * gap_x);
        let unit = (content_w - (units - 1.0) * gap_x) / units;
        let x0 = screen.x + (screen.w - content_w) * 0.5;
        let toolbar = Rect::new(panel.x, panel.y, panel.w, toolbar_h);
        let hb = 40.0 * scale;
        self.hide_btn = Rect::new(x0, toolbar.y + (toolbar_h - hb) * 0.5, hb, hb);
        let first_y = panel.y + toolbar_h;
        let mut keys = Vec::with_capacity(40);
        let lang_digits = ["1", "2", "3", "4", "5", "6", "7", "8", "9", "0"];
        for (ri, row) in rows.iter().enumerate() {
            let row_units: f32 = row.iter().map(|(_, u)| *u).sum();
            // The middle letter row is centred (half a key in on each side).
            let mut x = x0 + (units - row_units) * 0.5 * (unit + gap_x);
            let y = first_y + ri as f32 * (key_h + gap_y);
            for (ki, (kind, u)) in row.iter().enumerate() {
                let w = u * unit + (u - 1.0) * gap_x;
                let mut more: Vec<String> = Vec::new();
                if let KeyKind::Char(c) = kind {
                    if self.page == Page::Letters && ri == 0 {
                        more.push(lang_digits[ki.min(9)].to_string());
                    }
                    more.extend(accents_for(c).iter().map(|s| s.to_string()));
                }
                keys.push(Key { kind: kind.clone(), rect: Rect::new(x, y, w, key_h), more });
                x += w + gap_x;
            }
        }
        let _ = pad;
        if self.page == Page::Emoji {
            // (Up over the toolbar's empty half too.)
            let area = Rect::new(x0, first_y, content_w, 3.0 * key_h + 2.0 * gap_y);
            self.emoji.place(area, (52.0 * scale).min(area.w / 7.0));
        }
        self.keys = keys;
        self.panel = panel;
        self.toolbar = toolbar;
        self.key_h = key_h;
    }

    /// Panel where it is drawn now (slides with the animation).
    fn panel_now(&self) -> Rect {
        let dy = (1.0 - self.t()) * self.panel.h;
        Rect::new(self.panel.x, self.panel.y + dy, self.panel.w, self.panel.h)
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        (self.open || self.t() > 0.02) && self.panel_now().contains(x, y)
    }

    /// The key a finger at (x, y) means: inside one, or the nearest in that
    /// row (the gaps belong to the keys, as in Gboard).
    fn key_at(&self, x: f32, y: f32) -> Option<usize> {
        let gap = 8.0;
        let mut best: Option<(usize, f32)> = None;
        for (i, k) in self.keys.iter().enumerate() {
            let r = k.rect;
            if y < r.y - gap * 0.5 - 1.0 || y > r.bottom() + gap * 0.5 + 1.0 {
                continue;
            }
            let dx = if x < r.x { r.x - x } else if x > r.right() { x - r.right() } else { 0.0 };
            if best.is_none_or(|(_, d)| dx < d) {
                best = Some((i, dx));
            }
        }
        best.filter(|(_, d)| *d < 40.0).map(|(i, _)| i)
    }

    fn label(&self, kind: &KeyKind) -> String {
        match kind {
            KeyKind::Char(c) if self.page == Page::Letters && self.shift != Shift::Off => c.to_uppercase(),
            KeyKind::Char(c) => c.clone(),
            KeyKind::ToPage(Page::Letters) => "ABC".into(),
            KeyKind::ToPage(Page::Symbols) => "?123".into(),
            KeyKind::ToPage(Page::More) => "=\\<".into(),
            _ => String::new(),
        }
    }

    fn type_text(&mut self, s: String) {
        let upper = self.page == Page::Letters && self.shift != Shift::Off;
        let text = if upper { s.to_uppercase() } else { s };
        self.out.push(Out::Text(text.clone()));
        if self.shift == Shift::Once {
            self.shift = Shift::Off;
            self.shift_auto = false;
        }
        // Gboard goes back to letters after a symbol and a space.
        if text == " " && matches!(self.page, Page::Symbols | Page::More) {
            self.page = Page::Letters;
        }
    }

    /// Finger (or pointer, id -1) down. `false`: not on the keyboard.
    pub fn press(&mut self, id: i32, x: f32, y: f32, now: Instant) -> bool {
        if !self.contains(x, y) {
            return false;
        }
        // Rollover: a second finger commits the key held by the first.
        let held: Vec<i32> = self.presses.iter().map(|p| p.id).collect();
        for other in held {
            if other != id {
                self.finish(other, now);
            }
        }
        let dy = (1.0 - self.t()) * self.panel.h;
        let (x, y) = (x, y - dy);
        if self.page == Page::Emoji && self.emoji.press(id, x, y, now) {
            self.presses.retain(|q| q.id != id);
            self.presses.push(Press { id, key: None, at: now, y0: y, accents: None, repeat_next: None, long_done: true, toolbar: false });
            return true;
        }
        let toolbar = self.toolbar.contains(x, y);
        let key = if toolbar { None } else { self.key_at(x, y) };
        let mut p = Press { id, key, at: now, y0: y, accents: None, repeat_next: None, long_done: false, toolbar };
        if let Some(k) = key {
            if self.keys[k].kind == KeyKind::Backspace {
                self.out.push(Out::Key(KEY_BACKSPACE));
                p.repeat_next = Some(now + REPEAT_DELAY);
            }
        }
        self.presses.retain(|q| q.id != id);
        self.presses.push(p);
        true
    }

    pub fn motion(&mut self, id: i32, x: f32, y: f32, now: Instant) {
        let dy = (1.0 - self.t()) * self.panel.h;
        let y = y - dy;
        self.emoji.motion(id, x, y, now);
        let key_under = self.key_at(x, y);
        let Some(p) = self.presses.iter_mut().find(|p| p.id == id) else { return };
        if let Some(a) = p.accents.as_mut() {
            // Slide along the popup to pick.
            if let Some(i) = a.cells.iter().position(|c| x >= c.x && x < c.right()) {
                a.selected = i;
            } else if let (Some(f), Some(l)) = (a.cells.first(), a.cells.last()) {
                a.selected = if x < f.x { 0 } else if x >= l.right() { a.cells.len() - 1 } else { a.selected };
            }
            return;
        }
        if p.toolbar {
            return;
        }
        // Before the long press the key follows the finger (Gboard).
        if !p.long_done && p.repeat_next.is_none() && key_under != p.key {
            if let Some(k) = key_under {
                if matches!(self.keys[k].kind, KeyKind::Char(_) | KeyKind::Space) {
                    if let Some(old) = p.key {
                        self.released.push((old, now));
                    }
                    p.key = Some(k);
                    p.at = now;
                }
            }
        }
    }

    pub fn release(&mut self, id: i32, x: f32, y: f32, now: Instant) {
        let dy = (1.0 - self.t()) * self.panel.h;
        let y = y - dy;
        if let Some(e) = self.emoji.release(id, x, y, now) {
            self.out.push(Out::Text(e));
        }
        if let Some(p) = self.presses.iter().find(|p| p.id == id) {
            if p.toolbar {
                let swipe = y - p.y0 > 24.0;
                let hide = self.hide_btn.contains(x, y);
                self.presses.retain(|p| p.id != id);
                if swipe || hide {
                    self.out.push(Out::Hide);
                }
                return;
            }
        }
        self.finish(id, now);
    }

    /// Act on press `id` as if let go now.
    fn finish(&mut self, id: i32, now: Instant) {
        let Some(i) = self.presses.iter().position(|p| p.id == id) else { return };
        let p = self.presses.remove(i);
        if let Some(k) = p.key {
            self.released.push((k, now));
        }
        if let Some(a) = p.accents {
            if let Some(s) = a.options.get(a.selected).cloned() {
                self.type_text(s);
            }
            return;
        }
        if p.long_done {
            return;
        }
        let Some(k) = p.key else { return };
        match self.keys[k].kind.clone() {
            KeyKind::Char(c) => self.type_text(c),
            KeyKind::Space => {
                self.type_text(" ".into());
            }
            KeyKind::Enter => self.out.push(Out::Key(KEY_ENTER)),
            KeyKind::Shift => {
                let double = self.last_shift_tap.is_some_and(|t| now.duration_since(t) < DOUBLE_TAP);
                self.shift = match (self.shift, double) {
                    (Shift::Once, true) => Shift::Locked,
                    (Shift::Off, _) => Shift::Once,
                    _ => Shift::Off,
                };
                self.shift_auto = false;
                self.last_shift_tap = Some(now);
            }
            KeyKind::ToPage(page) => {
                self.page = page;
                if page == Page::Emoji {
                    self.emoji.open();
                }
            }
            KeyKind::Kind(i) => self.emoji.pick(i),
            KeyKind::Hide => self.out.push(Out::Hide),
            KeyKind::Backspace => {}
        }
    }

    /// Timers: long press, Backspace repeat, animations. `true` while
    /// anything still needs frames.
    pub fn tick(&mut self, now: Instant, dt: f32, animate: bool) -> bool {
        self.anim.set_target(if self.open { 1.0 } else { 0.0 });
        if animate {
            self.anim.update(Spring::token(tokens::SPATIAL_DEFAULT), dt);
        } else {
            self.anim.reset_to(if self.open { 1.0 } else { 0.0 });
        }
        self.emoji.tick(dt);
        if self.page != Page::Emoji || (!self.open && !self.anim.is_moving()) {
            self.emoji.sleep();
        }
        self.released.retain(|(_, t)| now.duration_since(*t).as_secs_f32() < MORPH_S * 2.0);
        let scale = (self.key_h / 52.0).max(0.5);
        for i in 0..self.presses.len() {
            let p = &self.presses[i];
            let Some(k) = p.key else { continue };
            if let Some(mut next) = p.repeat_next {
                // Faster the longer it is held (Gboard); on schedule even
                // when frames are late (at most a few at once).
                let held = now.duration_since(p.at).as_secs_f32();
                let every = Duration::from_millis(if held > 2.0 { 30 } else { 60 });
                let mut n = 0;
                while now >= next && n < 4 {
                    self.out.push(Out::Key(KEY_BACKSPACE));
                    next += every;
                    n += 1;
                }
                if now >= next {
                    next = now + every;
                }
                self.presses[i].repeat_next = Some(next);
                continue;
            }
            if p.long_done || p.accents.is_some() || now.duration_since(p.at) < LONG_PRESS {
                continue;
            }
            let key = &self.keys[k];
            match &key.kind {
                KeyKind::Char(c) if !key.more.is_empty() => {
                    let upper = self.page == Page::Letters && self.shift != Shift::Off;
                    let options: Vec<String> = key.more.iter().map(|s| if upper { s.to_uppercase() } else { s.clone() }).collect();
                    let _ = c;
                    if options.len() == 1 {
                        // Only the digit: type it at once.
                        self.out.push(Out::Text(options[0].clone()));
                        self.presses[i].long_done = true;
                        continue;
                    }
                    let cell_w = key.rect.w.max(44.0 * scale);
                    let total = cell_w * options.len() as f32;
                    let x = (key.rect.x + key.rect.w * 0.5 - cell_w * 0.5).min(self.panel.right() - 8.0 - total).max(self.panel.x + 8.0);
                    let y = key.rect.y - key.rect.h - 10.0 * scale;
                    let cells = (0..options.len()).map(|j| Rect::new(x + j as f32 * cell_w, y, cell_w, key.rect.h)).collect();
                    self.presses[i].accents = Some(Accents { options, cells, selected: 0 });
                    self.presses[i].long_done = true;
                }
                KeyKind::Shift => {
                    self.shift = Shift::Locked;
                    self.shift_auto = false;
                    self.presses[i].long_done = true;
                }
                _ => {}
            }
        }
        self.is_moving()
    }

    pub fn take_out(&mut self) -> Vec<Out> {
        std::mem::take(&mut self.out)
    }

    /// 0 = at rest (round), 1 = pressed (active radius).
    fn press_t(&self, k: usize, now: Instant) -> f32 {
        if let Some(p) = self.presses.iter().find(|p| p.key == Some(k)) {
            return (now.duration_since(p.at).as_secs_f32() / MORPH_S).min(1.0);
        }
        if let Some((_, t)) = self.released.iter().rev().find(|(i, _)| *i == k) {
            return 1.0 - (now.duration_since(*t).as_secs_f32() / (MORPH_S * 2.0)).min(1.0);
        }
        0.0
    }

    #[allow(clippy::too_many_arguments)]
    pub fn paint(&self, theme: &Theme, text: &mut TextEngine, quads: &mut Vec<TextQuad>, scene: &mut Scene, scale: f32, now: Instant) {
        let t = self.t();
        if t <= 0.005 || self.keys.is_empty() {
            return;
        }
        let r = &theme.roles;
        let start = scene.cmds.len();
        let dy = (1.0 - t) * self.panel.h;
        let corner = CORNER * scale;
        let corners = Corners { tl: corner, tr: corner, br: 0.0, bl: 0.0 };
        scene.push_shadow_off(self.panel, -2.0 * scale, corner, leafy_core::Color::BLACK.with_alpha(0.22), 24.0 * scale);
        // Denser than other glass: keys have to stand out from what is behind.
        let mut glass = crate::panel_glass(theme, r.container, 0.97);
        glass.opacity = glass.opacity.max(0.86);
        scene.push_glass_corners(self.panel, corners, glass);
        // Toolbar: hide button on the left, handle in the middle.
        let hb = self.hide_btn;
        let hide_pressed = self.presses.iter().any(|p| p.toolbar);
        if hide_pressed {
            scene.push_solid(hb, hb.h * 0.3, r.on_surface.with_alpha(0.12));
        }
        let isz = 24.0 * scale;
        crate::iconfont::draw_mat(scene, text, Rect::new(hb.x + (hb.w - isz) * 0.5, hb.y + (hb.h - isz) * 0.5, isz, isz), crate::iconfont::mat::KEYBOARD_HIDE, false, r.on_surface_variant);
        let handle = Rect::new(self.toolbar.x + (self.toolbar.w - 32.0 * scale) * 0.5, self.toolbar.y + 10.0 * scale, 32.0 * scale, 4.0 * scale);
        scene.push_solid(handle, handle.h * 0.5, r.on_surface_variant.with_alpha(0.4));

        let label_px = (self.key_h * 0.42).clamp(16.0 * scale, 24.0 * scale);
        let small_px = (self.key_h * 0.3).clamp(12.0 * scale, 16.0 * scale);
        let hint_px = 10.0 * scale;
        for (i, k) in self.keys.iter().enumerate() {
            let rect = k.rect;
            let pt = self.press_t(i, now);
            // Fully round at rest, the active radius when pressed.
            let round = rect.h.min(rect.w) * 0.5;
            let radius = round + (rect.h * 0.3 - round) * pt;
            let (bg, fg) = match k.kind {
                KeyKind::Enter => (r.primary, r.on_primary),
                KeyKind::Kind(i) if i == self.emoji.kind => (r.primary_container, r.on_primary_container),
                KeyKind::Kind(_) => (r.on_surface.with_alpha(0.10 * pt), r.on_surface_variant),
                KeyKind::Shift if self.shift == Shift::Locked => (r.primary_container, r.on_primary_container),
                KeyKind::Shift if self.shift == Shift::Once => (r.secondary_container, r.on_secondary_container),
                KeyKind::Char(_) | KeyKind::Space => (r.on_surface.with_alpha(0.10 + 0.10 * pt), r.on_surface),
                _ => (r.on_surface.with_alpha(0.18 + 0.10 * pt), r.on_surface),
            };
            let bg = if matches!(k.kind, KeyKind::Enter | KeyKind::Shift) && pt > 0.0 { bg.mix(r.on_surface, 0.12 * pt) } else { bg };
            scene.push_solid(rect, radius, bg);
            let center_icon = |scene: &mut Scene, text: &mut TextEngine, cp: char, filled: bool| {
                crate::iconfont::draw_mat(scene, text, Rect::new(rect.x + (rect.w - isz) * 0.5, rect.y + (rect.h - isz) * 0.5, isz, isz), cp, filled, fg);
            };
            match &k.kind {
                KeyKind::ToPage(Page::Emoji) => crate::iconfont::draw_material(scene, text, Rect::new(rect.x + (rect.w - isz) * 0.5, rect.y + (rect.h - isz) * 0.5, isz, isz), '\u{e436}', false, fg),
                KeyKind::Kind(n) => {
                    let isz = isz.min(rect.w * 0.7);
                    crate::iconfont::draw_material(scene, text, Rect::new(rect.x + (rect.w - isz) * 0.5, rect.y + (rect.h - isz) * 0.5, isz, isz), crate::emojipad::KINDS[*n].0, *n == self.emoji.kind, fg);
                }
                KeyKind::Shift => center_icon(scene, text, if self.shift == Shift::Locked { crate::iconfont::mat::SHIFT_LOCK } else { crate::iconfont::mat::SHIFT }, self.shift == Shift::Once),
                KeyKind::Backspace => center_icon(scene, text, crate::iconfont::mat::BACKSPACE, false),
                KeyKind::Enter => center_icon(scene, text, crate::iconfont::mat::KEYBOARD_RETURN, false),
                KeyKind::Hide => center_icon(scene, text, crate::iconfont::mat::KEYBOARD_HIDE, false),
                KeyKind::Space if self.page == Page::Numpad => {
                    // ␣ drawn with three bars (no glyph for it in the fonts).
                    let w = (rect.w * 0.28).min(28.0 * scale);
                    let h = 6.0 * scale;
                    let th = 1.6 * scale;
                    let (cx, cy) = (rect.x + rect.w * 0.5, rect.y + rect.h * 0.5 + h * 0.5);
                    scene.push_solid(Rect::new(cx - w * 0.5, cy - th, w, th), th * 0.5, fg);
                    scene.push_solid(Rect::new(cx - w * 0.5, cy - h, th, h), th * 0.5, fg);
                    scene.push_solid(Rect::new(cx + w * 0.5 - th, cy - h, th, h), th * 0.5, fg);
                }
                KeyKind::Space => {}
                kind => {
                    let s = self.label(kind);
                    let (font, px) = if matches!(kind, KeyKind::ToPage(_)) { (crate::fonts::MEDIUM, small_px) } else { (crate::fonts::REGULAR, label_px) };
                    let w = text.measure(&s, font, px);
                    quads.clear();
                    text.layout(&s, font, px, rect.x + (rect.w - w) * 0.5, rect.y + rect.h * 0.5 + px * 0.36, fg, quads);
                    scene.push_text(quads, None);
                    // Top-row digit in the corner (what a long press types).
                    if self.page == Page::Letters && k.more.first().is_some_and(|m| m.len() == 1 && m.chars().all(|c| c.is_ascii_digit())) {
                        let d = &k.more[0];
                        quads.clear();
                        let dw = text.measure(d, crate::fonts::REGULAR, hint_px);
                        text.layout(d, crate::fonts::REGULAR, hint_px, rect.right() - dw - rect.h * 0.22, rect.y + hint_px + rect.h * 0.12, r.on_surface_variant, quads);
                        scene.push_text(quads, None);
                    }
                }
            }
        }
        if self.page == Page::Emoji {
            self.emoji.paint(scene, r.on_surface.with_alpha(0.14));
        }
        // Key preview above the finger, or the long-press options.
        for p in &self.presses {
            if let Some(a) = &p.accents {
                let first = a.cells[0];
                let last = a.cells[a.cells.len() - 1];
                let pop = Rect::new(first.x - 4.0 * scale, first.y - 4.0 * scale, last.right() - first.x + 8.0 * scale, first.h + 8.0 * scale);
                scene.push_shadow_off(pop, 4.0 * scale, pop.h * 0.3, leafy_core::Color::BLACK.with_alpha(0.3), 16.0 * scale);
                scene.push_solid(pop, (pop.h * 0.3).min(20.0 * scale), r.container_highest);
                for (j, (c, s)) in a.cells.iter().zip(&a.options).enumerate() {
                    let sel = j == a.selected;
                    if sel {
                        scene.push_solid(*c, c.h * 0.3, r.primary);
                    }
                    let w = text.measure(s, crate::fonts::REGULAR, label_px);
                    quads.clear();
                    text.layout(s, crate::fonts::REGULAR, label_px, c.x + (c.w - w) * 0.5, c.y + c.h * 0.5 + label_px * 0.36, if sel { r.on_primary } else { r.on_surface }, quads);
                    scene.push_text(quads, None);
                }
                continue;
            }
            let Some(k) = p.key.and_then(|k| self.keys.get(k)) else { continue };
            if p.repeat_next.is_some() || !matches!(k.kind, KeyKind::Char(_)) {
                continue;
            }
            let w = k.rect.w * 1.2;
            let h = k.rect.h * 1.25;
            let pop = Rect::new(k.rect.x + (k.rect.w - w) * 0.5, k.rect.y - h - 6.0 * scale, w, h);
            scene.push_shadow_off(pop, 4.0 * scale, h * 0.3, leafy_core::Color::BLACK.with_alpha(0.3), 16.0 * scale);
            scene.push_solid(pop, h * 0.3, r.container_highest);
            let s = self.label(&k.kind);
            let px = label_px * 1.35;
            let tw = text.measure(&s, crate::fonts::REGULAR, px);
            quads.clear();
            text.layout(&s, crate::fonts::REGULAR, px, pop.x + (pop.w - tw) * 0.5, pop.y + pop.h * 0.5 + px * 0.36, r.on_surface, quads);
            scene.push_text(quads, None);
        }
        if dy > 0.01 {
            scene.transform_from(start, (0.0, 0.0), 1.0, 0.0, dy);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn osk() -> (Osk, Instant) {
        let mut o = Osk::default();
        o.show(Purpose::Text, true, Some(""));
        let now = Instant::now();
        o.tick(now, 1.0, false);
        o.layout(Rect::new(0.0, 0.0, 1600.0, 900.0), 868.0, 1.0);
        (o, now)
    }

    fn tap(o: &mut Osk, kind: &KeyKind, now: Instant) {
        let k = o.keys.iter().find(|k| &k.kind == kind).expect("key").rect;
        let (x, y) = (k.x + k.w * 0.5, k.y + k.h * 0.5);
        assert!(o.press(1, x, y, now));
        o.release(1, x, y, now + Duration::from_millis(60));
    }

    fn ch(s: &str) -> KeyKind {
        KeyKind::Char(s.into())
    }

    #[test]
    fn a_new_sentence_starts_with_a_capital_and_shift_lasts_one_letter() {
        let (mut o, now) = osk();
        assert_eq!(o.shift, Shift::Once, "empty field: capital");
        tap(&mut o, &ch("h"), now);
        tap(&mut o, &ch("i"), now);
        assert_eq!(o.take_out(), vec![Out::Text("H".into()), Out::Text("i".into())]);
        o.context(Some("Hi. "));
        assert_eq!(o.shift, Shift::Once);
        o.context(Some("Hi. W"));
        o.shift = Shift::Off;
        // Double tap locks.
        tap(&mut o, &KeyKind::Shift, now);
        tap(&mut o, &KeyKind::Shift, now + Duration::from_millis(150));
        assert_eq!(o.shift, Shift::Locked);
    }

    #[test]
    fn long_press_types_the_digit_or_offers_polish_letters() {
        let (mut o, now) = osk();
        o.shift = Shift::Off;
        // 'q' has only its digit: typed at once.
        let q = o.keys.iter().find(|k| k.kind == ch("q")).unwrap().rect;
        o.press(1, q.x + 5.0, q.y + 5.0, now);
        o.tick(now + LONG_PRESS + Duration::from_millis(10), 0.016, true);
        o.release(1, q.x + 5.0, q.y + 5.0, now + Duration::from_millis(500));
        assert_eq!(o.take_out(), vec![Out::Text("1".into())]);
        // 'a' opens ą á …; sliding picks, releasing types.
        let a = o.keys.iter().find(|k| k.kind == ch("a")).unwrap().rect;
        o.press(2, a.x + 5.0, a.y + 5.0, now);
        o.tick(now + LONG_PRESS + Duration::from_millis(10), 0.016, true);
        let cells = o.presses[0].accents.as_ref().unwrap().cells.clone();
        assert_eq!(o.presses[0].accents.as_ref().unwrap().options[0], "ą");
        o.motion(2, cells[1].x + 3.0, cells[1].y, now);
        o.release(2, cells[1].x + 3.0, cells[1].y, now + Duration::from_millis(600));
        assert_eq!(o.take_out(), vec![Out::Text("á".into())]);
    }

    #[test]
    fn backspace_repeats_while_held() {
        let (mut o, now) = osk();
        let b = o.keys.iter().find(|k| k.kind == KeyKind::Backspace).unwrap().rect;
        o.press(1, b.x + 5.0, b.y + 5.0, now);
        assert_eq!(o.take_out(), vec![Out::Key(KEY_BACKSPACE)], "at once");
        let mut t = now;
        for _ in 0..20 {
            t += Duration::from_millis(50);
            o.tick(t, 0.05, true);
        }
        let n = o.take_out().len();
        assert!((10..=14).contains(&n), "{n} repeats in a second");
        o.release(1, b.x + 5.0, b.y + 5.0, t);
        o.tick(t + Duration::from_millis(500), 0.05, true);
        assert!(o.take_out().is_empty());
    }

    #[test]
    fn rollover_typing_keeps_every_letter_and_number_fields_get_the_pad() {
        let (mut o, now) = osk();
        o.shift = Shift::Off;
        let a = o.keys.iter().find(|k| k.kind == ch("a")).unwrap().rect;
        let s = o.keys.iter().find(|k| k.kind == ch("s")).unwrap().rect;
        o.press(1, a.x + 5.0, a.y + 5.0, now);
        o.press(2, s.x + 5.0, s.y + 5.0, now + Duration::from_millis(40));
        o.release(1, a.x + 5.0, a.y + 5.0, now + Duration::from_millis(60));
        o.release(2, s.x + 5.0, s.y + 5.0, now + Duration::from_millis(90));
        assert_eq!(o.take_out(), vec![Out::Text("a".into()), Out::Text("s".into())]);
        o.show(Purpose::Digits, false, None);
        o.layout(Rect::new(0.0, 0.0, 1600.0, 900.0), 868.0, 1.0);
        assert_eq!(o.page, Page::Numpad);
        assert_eq!(o.keys.len(), 16);
        // Email fields get '@' next to space.
        o.show(Purpose::Email, false, None);
        o.layout(Rect::new(0.0, 0.0, 1600.0, 900.0), 868.0, 1.0);
        assert!(o.keys.iter().any(|k| k.kind == ch("@")));
    }

    #[test]
    fn the_keyboard_fits_and_a_swipe_down_on_the_toolbar_hides_it() {
        let (mut o, now) = osk();
        let screen = Rect::new(0.0, 0.0, 1600.0, 900.0);
        for k in &o.keys {
            assert!(k.rect.x >= 0.0 && k.rect.right() <= 1600.0 && k.rect.bottom() <= 868.0, "{:?}", k.kind);
            assert!(k.rect.y >= o.panel.y);
        }
        assert!(o.reserve(screen, 1.0) > 250.0 && o.reserve(screen, 1.0) < 420.0);
        let tb = o.toolbar;
        assert!(o.press(1, tb.x + 800.0, tb.y + 10.0, now));
        o.release(1, tb.x + 800.0, tb.y + 60.0, now + Duration::from_millis(100));
        assert_eq!(o.take_out(), vec![Out::Hide]);
        // Portrait phone-ish width still fits ten keys.
        o.layout(Rect::new(0.0, 0.0, 800.0, 1280.0), 1248.0, 1.0);
        assert!(o.keys.iter().all(|k| k.rect.right() <= 800.0 && k.rect.w > 50.0));
    }
}
