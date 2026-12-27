//! Leafy Login's own parts of the lock screen (`lock`): who logs in and to
//! what, the language, the PIN pad, widgets, and putting it all where the
//! user wants it. Everything painted that can be pressed is noted in
//! `LockPanel::zones` as it is painted.

use crate::fonts::{BOLD, MEDIUM, REGULAR};
use crate::iconfont::{self, glyph};
use crate::lock::{ease_out_back, ease_out_cubic, Extras, LockPanel};
use leafy_core::config::IconWeight;
use leafy_core::i18n::{self, t};
use leafy_core::layout::Rect;
use leafy_core::login::{Answer, Choice, Greet, LoginConfig, Session, Spot, User, WIDGETS};
use leafy_core::theme::Theme;
use leafy_core::Color;
use leafy_render::scene::Corners;
use leafy_render::{Scene, TextEngine, TextQuad};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// greetd waits for us.
    Real,
    /// Inside a session: nobody is logged in.
    Preview,
    /// Moving things about.
    Edit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum List {
    Sessions,
    Langs,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Prev,
    Next,
    Open(List),
    Session(usize),
    Lang(usize),
    /// The next keyboard layout.
    Layout,
    Pad,
    Keys,
    /// The PIN pad: a digit, `<` or `>`.
    Key(char),
    Close,
    Spot(usize),
    /// Part of a panel, but nothing to press.
    Nothing,
    Size,
    Turn,
    Show,
    Stack,
    Straight,
    Remove,
    Add(usize),
    Reset,
    Cancel,
    Save,
}

/// What the shell does about a press.
#[derive(Clone, Debug, PartialEq)]
pub enum Out {
    Nothing,
    Lang(&'static str),
    Layout,
    Keys,
    Close,
    Save(Vec<Spot>),
}

#[derive(Clone, Copy, Debug)]
enum Grab {
    Spot(usize, f32, f32),
    Size(Rect),
    Turn(Rect),
}

pub struct Login {
    pub mode: Mode,
    pub users: Vec<User>,
    pub user: usize,
    pub sessions: Vec<Session>,
    pub session: usize,
    choice: Choice,
    pub list: Option<List>,
    list_at: Option<Instant>,
    greet: Option<Greet>,
    /// The preview's pretended check.
    pretend: Option<Instant>,
    pub busy: bool,
    /// PAM's further question.
    pub prompt: Option<String>,
    pub note: String,
    /// Logged in: the picture goes, then this process ends.
    pub leaving: Option<Instant>,
    pub spots: Vec<Spot>,
    selected: Option<usize>,
    grab: Option<Grab>,
}

impl Login {
    pub fn new(mode: Mode, me: &str, look: &LoginConfig) -> Self {
        Self::with(mode, me, look, leafy_core::login::users(), leafy_core::login::sessions(), if mode == Mode::Real { Choice::load() } else { Choice::default() })
    }

    pub fn with(mode: Mode, me: &str, look: &LoginConfig, users: Vec<User>, sessions: Vec<Session>, choice: Choice) -> Self {
        let last = if choice.user.is_empty() { me } else { &choice.user };
        let user = users.iter().position(|u| u.login == last).unwrap_or(0);
        let mut l = Self {
            mode,
            users,
            user,
            sessions,
            session: 0,
            choice,
            list: None,
            list_at: None,
            greet: None,
            pretend: None,
            busy: false,
            prompt: None,
            note: String::new(),
            leaving: None,
            spots: look.spots.clone(),
            selected: None,
            grab: None,
        };
        l.pick_session();
        l
    }

    pub fn login(&self) -> &str {
        self.users.get(self.user).map_or("", |u| &u.login)
    }

    pub fn name(&self) -> &str {
        self.users.get(self.user).map_or("", |u| &u.name)
    }

    pub fn lang(&self) -> Option<&str> {
        Some(self.choice.lang.as_str()).filter(|l| !l.is_empty())
    }

    /// The user's last session, else LeafyUI.
    fn pick_session(&mut self) {
        let last = self.choice.session_of(self.login());
        let at = |id: &str| self.sessions.iter().position(|s| s.id == id);
        self.session = last.and_then(at).or_else(|| at("leafyui")).unwrap_or(0);
    }

    fn set_user(&mut self, step: usize) {
        let n = self.users.len().max(1);
        self.user = (self.user + step) % n;
        self.pick_session();
        // An unfinished question was the other one's.
        (self.greet, self.prompt, self.busy) = (None, None, false);
        self.note.clear();
    }

    pub fn is_dragging(&self) -> bool {
        self.grab.is_some()
    }

    /// `true`: taken; the panel shows it is being checked.
    fn submit(&mut self, text: String) -> bool {
        if self.busy || self.leaving.is_some() {
            return false;
        }
        self.list = None;
        self.note.clear();
        match self.mode {
            Mode::Edit => return false,
            Mode::Preview => self.pretend = Some(Instant::now()),
            Mode::Real => {
                if self.prompt.take().is_some() {
                    if let Some(g) = &self.greet {
                        g.say(text);
                    }
                } else {
                    let Some(session) = self.sessions.get(self.session).cloned() else {
                        self.note = t("No desktop to start was found").into();
                        return false;
                    };
                    self.greet = Some(Greet::start(self.login().to_string(), text, session));
                }
            }
        }
        self.busy = true;
        true
    }

    pub fn is_moving(&self) -> bool {
        self.busy || self.leaving.is_some() || self.grab.is_some() || self.list_at.is_some_and(|t| t.elapsed().as_secs_f32() < 0.6)
    }
}

/// What came of an attempt.
pub(crate) enum Verdict {
    None,
    Changed,
    /// Empty the field; an error, when there is one, shakes it.
    Again(Option<String>),
}

impl Login {
    pub(crate) fn poll(&mut self) -> Verdict {
        if self.pretend.is_some_and(|t| t.elapsed() > Duration::from_millis(700)) {
            (self.pretend, self.busy) = (None, false);
            return Verdict::Again(Some("This is a preview: nobody is logged in".into()));
        }
        let Some(answer) = self.greet.as_ref().map(|g| g.news.try_recv()) else { return Verdict::None };
        match answer {
            Ok(Answer::Note(s)) => {
                self.note = s;
                Verdict::Changed
            }
            Ok(Answer::Ask(text)) => {
                self.prompt = Some(text.trim().trim_end_matches(':').to_string());
                self.busy = false;
                Verdict::Again(None)
            }
            Ok(Answer::In) => {
                let (user, id) = (self.login().to_string(), self.sessions.get(self.session).map(|s| s.id.clone()).unwrap_or_default());
                self.choice.set_session(&user, &id);
                self.choice.user = user;
                self.choice.save();
                self.greet = None;
                self.leaving = Some(Instant::now());
                Verdict::Changed
            }
            Ok(Answer::Wrong) => {
                (self.greet, self.busy, self.prompt) = (None, false, None);
                Verdict::Again(Some("Incorrect password".into()))
            }
            Ok(Answer::Failed(e)) => {
                (self.greet, self.busy, self.prompt) = (None, false, None);
                eprintln!("leafyui: login: {e}");
                Verdict::Again(Some(e))
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => Verdict::None,
            Err(_) => {
                (self.greet, self.busy) = (None, false);
                Verdict::Changed
            }
        }
    }
}

const LANGS: usize = i18n::Lang::SETTINGS.len() - 1;

impl LockPanel {
    pub fn is_login(&self) -> bool {
        self.login.is_some()
    }

    pub(crate) fn login_submit(&mut self) {
        let text = std::mem::take(&mut self.password);
        let n = text.chars().count();
        let Some(l) = &mut self.login else { return };
        if l.submit(text) {
            self.password = "\u{2022}".repeat(n);
            self.error.clear();
        } else {
            self.typed_at.clear();
        }
    }

    /// What is under the pointer, the last painted first.
    pub fn zone(&self, x: f32, y: f32) -> Option<Hit> {
        self.zones.iter().rev().find(|z| z.0.contains(x, y)).map(|z| z.1)
    }

    /// Somebody is there: the field comes back, the computer stays awake.
    pub fn activity(&mut self) {
        let now = Instant::now();
        self.quiet = Some(now);
        self.dark = None;
        if self.away_at.take().is_some() {
            self.back_at = Some(now);
        }
    }

    pub fn toggle_pad(&mut self) {
        self.pad = if self.pad.is_some() { None } else { Some(Instant::now()) };
    }

    /// A press on [`LockPanel::zone`].
    pub fn press(&mut self, hit: Hit, x: f32, y: f32) -> Out {
        match hit {
            Hit::Key('<') => {
                self.backspace();
                self.pad_down = Some(('<', Instant::now()));
                return Out::Nothing;
            }
            Hit::Key('>') => {
                self.submit();
                return Out::Nothing;
            }
            Hit::Key(c) => {
                self.push_char(c);
                self.pad_down = Some((c, Instant::now()));
                return Out::Nothing;
            }
            Hit::Pad => {
                self.menu_open = false;
                self.toggle_pad();
                return Out::Nothing;
            }
            _ => {}
        }
        let area = self.zones.iter().rev().find(|z| z.1 == hit).map(|z| z.0).unwrap_or_default();
        let screen = self.area;
        let Some(l) = &mut self.login else { return Out::Nothing };
        let mut fresh = false;
        let out = match hit {
            Hit::Prev | Hit::Next => {
                l.set_user(if hit == Hit::Next { 1 } else { l.users.len().max(1) - 1 });
                fresh = true;
                Out::Nothing
            }
            Hit::Open(list) => {
                l.list = if l.list == Some(list) { None } else { Some(list) };
                l.list_at = Some(Instant::now());
                self.menu_open = false;
                self.pad = None;
                Out::Nothing
            }
            Hit::Session(i) => {
                (l.session, l.list) = (i, None);
                Out::Nothing
            }
            Hit::Lang(i) => {
                l.list = None;
                let code = i18n::Lang::SETTINGS.get(i + 1).copied().unwrap_or("en");
                l.choice.lang = code.into();
                l.choice.save();
                Out::Lang(code)
            }
            Hit::Layout => Out::Layout,
            Hit::Keys => {
                self.pad = None;
                Out::Keys
            }
            Hit::Close | Hit::Cancel => Out::Close,
            Hit::Spot(i) => {
                l.selected = Some(i);
                if let Some(s) = l.spots.get(i) {
                    l.grab = Some(Grab::Spot(i, x - screen.x - s.x * screen.w, y - screen.y - s.y * screen.h));
                }
                Out::Nothing
            }
            Hit::Size => {
                l.grab = Some(Grab::Size(area));
                l.drag(screen, x, y);
                Out::Nothing
            }
            Hit::Turn => {
                l.grab = Some(Grab::Turn(area));
                l.drag(screen, x, y);
                Out::Nothing
            }
            Hit::Show | Hit::Stack | Hit::Straight => {
                if let Some(s) = l.selected.and_then(|i| l.spots.get_mut(i)) {
                    match hit {
                        Hit::Show => s.show = !s.show,
                        Hit::Stack => s.stack = !s.stack,
                        _ => s.rot = 0.0,
                    }
                }
                Out::Nothing
            }
            Hit::Remove => {
                if let Some(i) = l.selected.take().filter(|i| l.spots.get(*i).is_some_and(Spot::is_widget)) {
                    l.spots.remove(i);
                }
                Out::Nothing
            }
            Hit::Add(i) => {
                if let Some((id, _)) = WIDGETS.get(i) {
                    l.spots.push(Spot::widget(id));
                    l.selected = Some(l.spots.len() - 1);
                }
                Out::Nothing
            }
            Hit::Reset => {
                (l.spots, l.selected) = (Spot::defaults(), None);
                Out::Nothing
            }
            Hit::Save => Out::Save(l.spots.clone()),
            Hit::Nothing | Hit::Pad | Hit::Key(_) => Out::Nothing,
        };
        if fresh {
            crate::lock::wipe(&mut self.password);
            self.typed_at.clear();
            self.error.clear();
        }
        out
    }

    /// A press beside everything.
    pub fn press_beside(&mut self) {
        self.pad = None;
        if let Some(l) = &mut self.login {
            (l.list, l.selected) = (None, None);
        }
    }

    /// `true` when something moved.
    pub fn drag(&mut self, x: f32, y: f32) -> bool {
        let area = self.area;
        self.login.as_mut().is_some_and(|l| l.drag(area, x, y))
    }

    pub fn drop_it(&mut self) {
        if let Some(l) = &mut self.login {
            l.grab = None;
        }
    }

    /// Arrows and Tab, with a real keyboard. `true`: taken.
    pub fn arrow(&mut self, dx: i32, dy: i32, tab: bool) -> bool {
        let Some(l) = &mut self.login else { return false };
        if tab {
            if l.sessions.len() > 1 {
                l.list = if l.list.is_some() { None } else { Some(List::Sessions) };
                l.list_at = Some(Instant::now());
            }
            return true;
        }
        if l.list == Some(List::Sessions) && dy != 0 {
            let n = l.sessions.len();
            l.session = (l.session + if dy > 0 { 1 } else { n - 1 }) % n;
            return true;
        }
        if dx != 0 && l.users.len() > 1 {
            self.press(if dx > 0 { Hit::Next } else { Hit::Prev }, 0.0, 0.0);
            return true;
        }
        false
    }
}

impl Login {
    fn drag(&mut self, screen: Rect, x: f32, y: f32) -> bool {
        let part = |r: Rect| ((x - r.x) / r.w.max(1.0)).clamp(0.0, 1.0);
        match self.grab {
            Some(Grab::Spot(i, dx, dy)) => {
                let Some(s) = self.spots.get_mut(i) else { return false };
                // The middle of the screen holds it a little.
                let near = |v: f32| if (v - 0.5).abs() < 0.008 { 0.5 } else { v.clamp(0.02, 0.98) };
                s.x = near((x - dx - screen.x) / screen.w.max(1.0));
                s.y = near((y - dy - screen.y) / screen.h.max(1.0));
                true
            }
            Some(Grab::Size(r)) => {
                if let Some(s) = self.selected.and_then(|i| self.spots.get_mut(i)) {
                    s.scale = 0.3 + part(r) * 2.7;
                }
                true
            }
            Some(Grab::Turn(r)) => {
                if let Some(s) = self.selected.and_then(|i| self.spots.get_mut(i)) {
                    s.rot = (part(r) * 360.0 - 180.0).round();
                    if s.rot.abs() < 4.0 {
                        s.rot = 0.0;
                    }
                }
                true
            }
            None => false,
        }
    }
}

// ------------------------------------------------------------------ painting

/// The tools every part paints with.
pub(crate) struct Pen<'a> {
    pub theme: &'a Theme,
    pub text: &'a mut TextEngine,
    pub quads: &'a mut Vec<TextQuad>,
    pub scene: &'a mut Scene,
    pub s: f32,
    pub pointer: Option<(f32, f32)>,
}

impl Pen<'_> {
    fn over(&self, r: Rect) -> bool {
        self.pointer.is_some_and(|p| r.contains(p.0, p.1))
    }

    fn write(&mut self, s: &str, font: u8, px: f32, x: f32, mid: f32, color: Color, clip: Option<Rect>) -> f32 {
        self.quads.clear();
        self.text.layout(s, font, px, x, mid + px * 0.36, color, self.quads);
        self.scene.push_text(self.quads, clip);
        self.text.measure(s, font, px)
    }

    fn icon(&mut self, c: char, r: Rect, px: f32, color: Color) {
        iconfont::draw(self.scene, self.text, Rect::new(r.x + (r.w - px) * 0.5, r.y + (r.h - px) * 0.5, px, px), c, IconWeight::Bold, color);
    }

    /// A button on the glass.
    fn button(&mut self, r: Rect, on: bool, round: f32) -> Color {
        let c = &self.theme.roles;
        let (fill, ink) = if on { (c.primary.with_alpha(0.88), c.on_primary) } else if self.over(r) { (c.container_highest.with_alpha(0.9), c.on_surface) } else { (c.container_high.with_alpha(0.72), c.on_surface) };
        crate::pane(self.scene, self.theme, r, Corners::uniform(round), fill);
        ink
    }

    /// A chip of the editor; its width.
    fn chip(&mut self, zones: &mut Vec<(Rect, Hit)>, x: f32, y: f32, label: &str, on: bool, hit: Hit) -> f32 {
        let s = self.s;
        let px = 14.0 * s;
        let r = Rect::new(x, y, self.text.measure(label, MEDIUM, px) + 28.0 * s, 36.0 * s);
        let ink = self.button(r, on, r.h * 0.3);
        self.write(label, MEDIUM, px, r.x + 14.0 * s, r.y + r.h * 0.5, ink, Some(r));
        zones.push((r, hit));
        r.w
    }

    fn chip_w(&self, label: &str) -> f32 {
        self.text.measure(label, MEDIUM, 14.0 * self.s) + 28.0 * self.s
    }
}

/// `scene` (w × h, at the origin) as a picture turned by `rot` degrees.
fn turned(scene: &Scene, text: &TextEngine, w: f32, h: f32, rot: f32) -> leafy_render::png::Image {
    let mut canvas = leafy_render::software::Canvas::new(w.ceil().max(1.0) as u32, h.ceil().max(1.0) as u32);
    canvas.paint(scene, text.atlas());
    let (sw, sh) = (canvas.width as i32, canvas.height as i32);
    let (sin, cos) = rot.to_radians().sin_cos();
    let (ow, oh) = turned_size(sw as f32, sh as f32, rot);
    let (ow, oh) = (ow.ceil() as u32, oh.ceil() as u32);
    let mut out = vec![0u8; (ow * oh * 4) as usize];
    let px = |x: i32, y: i32| -> [f32; 4] {
        if x < 0 || y < 0 || x >= sw || y >= sh {
            return [0.0; 4];
        }
        let i = ((y * sw + x) * 4) as usize;
        let p = &canvas.pixels[i..i + 4];
        let a = p[3] as f32 / 255.0;
        [p[0] as f32 * a, p[1] as f32 * a, p[2] as f32 * a, a]
    };
    for oy in 0..oh {
        for ox in 0..ow {
            let (dx, dy) = (ox as f32 + 0.5 - ow as f32 * 0.5, oy as f32 + 0.5 - oh as f32 * 0.5);
            let (x, y) = (dx * cos + dy * sin + sw as f32 * 0.5 - 0.5, -dx * sin + dy * cos + sh as f32 * 0.5 - 0.5);
            let (fx, fy) = (x - x.floor(), y - y.floor());
            let (x, y) = (x.floor() as i32, y.floor() as i32);
            let mut sum = [0.0f32; 4];
            for (dx, dy, k) in [(0, 0, (1.0 - fx) * (1.0 - fy)), (1, 0, fx * (1.0 - fy)), (0, 1, (1.0 - fx) * fy), (1, 1, fx * fy)] {
                let p = px(x + dx, y + dy);
                (0..4).for_each(|i| sum[i] += p[i] * k);
            }
            if sum[3] > 0.002 {
                let i = ((oy * ow + ox) * 4) as usize;
                (0..3).for_each(|c| out[i + c] = (sum[c] / sum[3]).clamp(0.0, 255.0) as u8);
                out[i + 3] = (sum[3] * 255.0).clamp(0.0, 255.0) as u8;
            }
        }
    }
    leafy_render::png::Image { width: ow, height: oh, rgba: out }
}

fn turned_size(w: f32, h: f32, rot: f32) -> (f32, f32) {
    let (sin, cos) = rot.to_radians().sin_cos();
    (w * cos.abs() + h * sin.abs(), w * sin.abs() + h * cos.abs())
}

/// Pictures of turned texts, painted again when what they show changes.
pub(crate) type Turned = std::collections::HashMap<String, (String, Arc<leafy_render::png::Image>)>;

/// What a spot says: the size of its box and its painting at (x, y).
fn paint_text_spot(pen: &mut Pen, id: &str, spot: &Spot, parts: (&str, &str, &str), roll: Option<(&str, f32)>, stack: bool, at: Option<(f32, f32)>, screen_h: f32, screen_w: f32) -> (f32, f32) {
    let c = &on_wall(&pen.theme.roles);
    let s = pen.s;
    match id {
        "clock" => {
            let (hh, mm) = parts.0.split_once(':').unwrap_or((parts.0, ""));
            if stack {
                let px = (screen_h * 0.17).min(screen_w * 0.42) * spot.scale;
                let step = px * 0.82;
                let w = pen.text.measure("00", BOLD, px).max(pen.text.measure(hh, BOLD, px)).max(pen.text.measure(mm, BOLD, px));
                if let Some((x, y)) = at {
                    for (i, (part, ink)) in [(hh, c.primary), (mm, c.tertiary)].into_iter().enumerate() {
                        let pw = pen.text.measure(part, BOLD, px);
                        pen.write(part, BOLD, px, x + (w - pw) * 0.5, y + step * (i as f32 + 0.5), ink, None);
                    }
                }
                return (w, step * 2.0);
            }
            let px = (screen_h * 0.17).min(screen_w * 0.3) * spot.scale;
            let (hw, cw, mw) = (pen.text.measure(hh, REGULAR, px), pen.text.measure(":", REGULAR, px), pen.text.measure(mm, REGULAR, px));
            if let Some((x, y)) = at {
                let mid = y + px * 0.5;
                let (was, k) = roll.unwrap_or(("", 1.0));
                let (oh, om) = was.split_once(':').unwrap_or((hh, mm));
                for (now, old, x) in [(hh, oh, x), (mm, om, x + hw + cw)] {
                    // The old one leaves upwards, the new one comes from below.
                    let k = if now == old { 1.0 } else { k };
                    if k < 1.0 {
                        pen.write(old, REGULAR, px, x, mid - k * px * 0.28, c.on_surface.with_alpha(1.0 - k), None);
                    }
                    pen.write(now, REGULAR, px, x, mid + (1.0 - k) * px * 0.28, c.on_surface.with_alpha(k), None);
                }
                pen.write(":", REGULAR, px, x + hw, mid, c.on_surface.with_alpha(0.6), None);
            }
            (hw + cw + mw, px)
        }
        "date" => {
            let px = 24.0 * s * spot.scale;
            if let Some((x, y)) = at {
                pen.write(parts.1, REGULAR, px, x, y + px * 0.6, c.on_surface_variant, None);
            }
            (pen.text.measure(parts.1, REGULAR, px), px * 1.2)
        }
        _ => {
            let px = 20.0 * s * spot.scale;
            if let Some((x, y)) = at {
                pen.write(parts.2, MEDIUM, px, x, y + px * 0.6, c.on_surface, None);
            }
            (pen.text.measure(parts.2, MEDIUM, px), px * 1.2)
        }
    }
}

fn widget_size(id: &str, s: f32) -> (f32, f32) {
    let (w, h) = match id {
        "widget:clock" => (300.0, 150.0),
        "widget:date" => (150.0, 150.0),
        "widget:battery" => (176.0, 84.0),
        "month" => (300.0, 280.0),
        "host" => (300.0, 84.0),
        _ => (360.0, 84.0),
    };
    (w * s, h * s)
}

fn host() -> &'static (String, String) {
    static HOST: std::sync::OnceLock<(String, String)> = std::sync::OnceLock::new();
    HOST.get_or_init(|| {
        let name = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default().trim().to_string();
        let os = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
        let os = os.lines().find_map(|l| l.strip_prefix("PRETTY_NAME=")).unwrap_or("Linux").trim_matches('"').to_string();
        (name, os)
    })
}

fn paint_widget(pen: &mut Pen, id: &str, r: Rect, s: f32, message: &str, e: &Extras) {
    use crate::homewidgets::{self, Kind};
    if let Some(kind) = Kind::ALL.into_iter().find(|k| k.id() == id) {
        homewidgets::paint(kind, r, &e.ctx, pen.theme, pen.text, pen.quads, pen.scene, s, e.weight);
        return;
    }
    let c = &pen.theme.roles;
    let round = homewidgets::card_radius(r, s);
    crate::pane(pen.scene, pen.theme, r, Corners::uniform(round), c.container_high.with_alpha(0.94));
    match id {
        "month" => {
            let now = crate::datetime::DateTime::now();
            let lang = i18n::current();
            let pad = 18.0 * s;
            let title = format!("{} {}", i18n::month(lang, now.month, false, true), now.year);
            pen.write(&title, BOLD, 17.0 * s, r.x + pad, r.y + 28.0 * s, c.on_surface, Some(r));
            let (cw, top) = ((r.w - 2.0 * pad) / 7.0, r.y + 48.0 * s);
            let ch = (r.bottom() - pad * 0.6 - top) / 7.0;
            let put = |pen: &mut Pen, text: &str, col: i64, row: i64, ink: Color| {
                let px = 13.0 * s;
                let w = pen.text.measure(text, MEDIUM, px);
                pen.write(text, MEDIUM, px, r.x + pad + cw * (col as f32 + 0.5) - w * 0.5, top + ch * (row as f32 + 0.5), ink, Some(r));
            };
            for (i, h) in i18n::calendar_heads(lang).iter().enumerate() {
                put(pen, h, i as i64, 0, c.on_surface_variant);
            }
            let first = crate::datetime::days_from_civil(now.year, now.month, 1);
            let next = if now.month == 12 { crate::datetime::days_from_civil(now.year + 1, 1, 1) } else { crate::datetime::days_from_civil(now.year, now.month + 1, 1) };
            // 1970-01-01 was a Thursday.
            let lead = (first + 3).rem_euclid(7);
            for d in 0..next - first {
                let (col, row) = ((lead + d) % 7, 1 + (lead + d) / 7);
                let today = d + 1 == now.day as i64;
                if today {
                    let m = cw.min(ch) * 0.94;
                    pen.scene.push_solid(Rect::new(r.x + pad + cw * (col as f32 + 0.5) - m * 0.5, top + ch * (row as f32 + 0.5) - m * 0.5, m, m), m * 0.3, c.primary);
                }
                put(pen, &(d + 1).to_string(), col, row, if today { c.on_primary } else { c.on_surface });
            }
        }
        _ => {
            let own = id == "message";
            let (icon, one, two) = if own { (glyph::QUOTES, if message.is_empty() { t("Your message") } else { message }, "") } else { (glyph::DESKTOP, host().0.as_str(), host().1.as_str()) };
            let d = r.h - 28.0 * s;
            let disc = Rect::new(r.x + 14.0 * s, r.y + 14.0 * s, d, d);
            pen.scene.push_solid(disc, d * 0.3, c.primary_container);
            iconfont::draw(pen.scene, pen.text, Rect::new(disc.x + d * 0.27, disc.y + d * 0.27, d * 0.46, d * 0.46), icon, IconWeight::Fill, c.on_primary_container);
            let x = disc.right() + 14.0 * s;
            let room = r.right() - 14.0 * s - x;
            if two.is_empty() {
                // Two lines at most.
                let px = 15.0 * s;
                let (mut a, mut b) = (String::new(), String::new());
                for w in one.split_whitespace() {
                    let to = if b.is_empty() && (a.is_empty() || pen.text.measure(&format!("{a} {w}"), MEDIUM, px) <= room) { &mut a } else { &mut b };
                    if !to.is_empty() {
                        to.push(' ');
                    }
                    to.push_str(w);
                }
                let (a, b) = (crate::widgets::fit_text(pen.text, &a, MEDIUM, px, room), crate::widgets::fit_text(pen.text, &b, MEDIUM, px, room));
                let mid = r.y + r.h * 0.5;
                if b.is_empty() {
                    pen.write(&a, MEDIUM, px, x, mid, c.on_surface, Some(r));
                } else {
                    pen.write(&a, MEDIUM, px, x, mid - 11.0 * s, c.on_surface, Some(r));
                    pen.write(&b, MEDIUM, px, x, mid + 11.0 * s, c.on_surface, Some(r));
                }
            } else {
                let (one, two) = (crate::widgets::fit_text(pen.text, one, BOLD, 17.0 * s, room), crate::widgets::fit_text(pen.text, two, REGULAR, 13.0 * s, room));
                pen.write(&one, BOLD, 17.0 * s, x, r.y + r.h * 0.5 - 11.0 * s, c.on_surface, Some(r));
                pen.write(&two, REGULAR, 13.0 * s, x, r.y + r.h * 0.5 + 12.0 * s, c.on_surface_variant, Some(r));
            }
        }
    }
}

/// Colours for what stands right on the wallpaper, which is darkened in the
/// light theme too.
pub(crate) fn on_wall(c: &leafy_core::color::Roles) -> leafy_core::color::Roles {
    let light = |c: Color| c.r + c.g + c.b;
    let mut own = c.clone();
    if light(c.on_surface) < light(c.surface) {
        own.on_surface = c.surface;
        own.on_surface_variant = c.surface.with_alpha(0.85);
        own.surface = c.on_surface;
        own.primary = c.primary_container;
        own.tertiary = c.tertiary_container;
        own.error = c.error_container;
    }
    own
}

/// Clock, date, name and widgets, each where it was put.
pub(crate) fn paint_spots(panel: &mut LockPanel, e: &Extras, user: &str, date: &str, screen: Rect, pen: &mut Pen, active: bool, stage: &dyn Fn(f32, f32) -> f32) {
    let edit = panel.login.as_ref().is_some_and(|l| l.mode == Mode::Edit);
    let spots = if edit { panel.login.as_ref().map(|l| l.spots.clone()).unwrap_or_default() } else { e.login.spots.clone() };
    let many = panel.login.as_ref().is_some_and(|l| l.users.len() > 1) && !edit;
    let clock = panel.clock.0.clone();
    let k = panel.clock.2.map_or(1.0, |t| ease_out_cubic(t.elapsed().as_secs_f32() / 0.52));
    let was = panel.clock.1.clone();
    let parts = (clock.as_str(), date, user);
    for (i, spot) in spots.iter().enumerate() {
        if !spot.show && !edit {
            continue;
        }
        let a = stage(0.12 * i.min(5) as f32, 0.5) * if spot.show { 1.0 } else { 0.3 };
        let start = pen.scene.cmds.len();
        let (cx, cy) = (screen.x + spot.x * screen.w, screen.y + spot.y * screen.h);
        let r;
        if spot.is_widget() {
            let s = pen.s * spot.scale;
            let (w, h) = widget_size(&spot.id, s);
            r = Rect::new((cx - w * 0.5).clamp(screen.x, (screen.right() - w).max(screen.x)), (cy - h * 0.5).clamp(screen.y, (screen.bottom() - h).max(screen.y)), w, h);
            paint_widget(pen, &spot.id, r, s, &e.login.message, e);
        } else {
            let stack = spot.id == "clock" && (spot.stack || (!panel.is_login() && e.look.tall_clock));
            let (w, h) = paint_text_spot(pen, &spot.id, spot, parts, None, stack, None, screen.h, screen.w);
            if spot.rot == 0.0 {
                r = Rect::new(cx - w * 0.5, cy - h * 0.5, w, h);
                paint_text_spot(pen, &spot.id, spot, parts, Some((&was, k)), stack, Some((r.x, r.y)), screen.h, screen.w);
            } else {
                // The painter has no turned text: a picture of it.
                let c = &pen.theme.roles;
                let key = format!("{parts:?} {spot:?} {stack} {} {} {:?}{:?}{:?}", screen.w, screen.h, c.on_surface, c.primary, c.tertiary);
                let pad = h * 0.15;
                let image = match panel.turned.get(&spot.id).filter(|p| p.0 == key) {
                    Some(p) => p.1.clone(),
                    None => {
                        let mut own = Scene::new();
                        own.clear(w + 2.0 * pad, h + 2.0 * pad);
                        let mut quads = Vec::new();
                        let mut inner = Pen { theme: pen.theme, text: &mut *pen.text, quads: &mut quads, scene: &mut own, s: pen.s, pointer: None };
                        paint_text_spot(&mut inner, &spot.id, spot, parts, None, stack, Some((pad, pad)), screen.h, screen.w);
                        let image = Arc::new(turned(&own, pen.text, w + 2.0 * pad, h + 2.0 * pad, spot.rot));
                        panel.turned.insert(spot.id.clone(), (key, image.clone()));
                        image
                    }
                };
                let (iw, ih) = (image.width as f32, image.height as f32);
                pen.scene.push_image(Rect::new((cx - iw * 0.5).round(), (cy - ih * 0.5).round(), iw, ih), 0.0, image);
                let (tw, th) = turned_size(w, h, spot.rot);
                r = Rect::new(cx - tw * 0.5, cy - th * 0.5, tw, th);
            }
            if spot.id == "user" && many {
                let d = 36.0 * pen.s;
                for (hit, x, icon) in [(Hit::Prev, r.x - d - 8.0 * pen.s, leafy_apps::icon::CARET_LEFT), (Hit::Next, r.right() + 8.0 * pen.s, glyph::CARET_RIGHT)] {
                    let b = Rect::new(x, cy - d * 0.5, d, d);
                    let ink = pen.button(b, false, d * 0.3);
                    pen.icon(icon, b, 16.0 * pen.s, ink);
                    if active {
                        panel.zones.push((b, hit));
                    }
                }
            }
        }
        if edit {
            let c = &pen.theme.roles;
            let m = 8.0 * pen.s;
            let b = Rect::new(r.x - m, r.y - m, r.w + 2.0 * m, r.h + 2.0 * m);
            let on = panel.login.as_ref().is_some_and(|l| l.selected == Some(i));
            let line = 2.0 * pen.s;
            let hole = Rect::new(b.x + line, b.y + line, b.w - 2.0 * line, b.h - 2.0 * line);
            let round = 12.0 * pen.s;
            pen.scene.push_ring_corners(b, Corners::uniform(round), hole, Corners::uniform(round - line), if on { c.primary } else { c.on_surface_variant.with_alpha(0.45) });
            if active {
                panel.zones.push((b, Hit::Spot(i)));
            }
        }
        if a < 0.999 {
            pen.scene.fade_from(start, a.max(0.0));
            pen.scene.transform_from(start, (cx, cy), 1.0, 0.0, (1.0 - a.min(1.0)) * if spot.show { 30.0 * pen.s } else { 0.0 });
        }
    }
}

const PAD: [char; 12] = ['1', '2', '3', '4', '5', '6', '7', '8', '9', '<', '0', '>'];

/// Pixel's PIN pad under the field.
pub(crate) fn paint_pad(panel: &mut LockPanel, form: Rect, screen: Rect, pen: &mut Pen, active: bool) {
    let Some(at) = panel.pad else { return };
    let s = pen.s;
    let gap = 10.0 * s;
    let (w, top) = (72.0 * s, form.bottom() + 48.0 * s);
    // A low screen gets flatter keys.
    let h = (58.0 * s).min((screen.bottom() - 24.0 * s - top - 3.0 * gap) / 4.0).max(30.0 * s);
    let x0 = form.x + (form.w - 3.0 * w - 2.0 * gap) * 0.5;
    let c = &pen.theme.roles;
    for (i, key) in PAD.into_iter().enumerate() {
        let (col, row) = (i % 3, i / 3);
        let r = Rect::new(x0 + col as f32 * (w + gap), top + row as f32 * (h + gap), w, h);
        let start = pen.scene.cmds.len();
        let down = panel.pad_down.filter(|d| d.0 == key).map_or(0.0, |d| (1.0 - d.1.elapsed().as_secs_f32() / 0.22).max(0.0));
        let round = h * (0.5 - 0.2 * down);
        let ink = if key == '>' {
            crate::pane(pen.scene, pen.theme, r, Corners::uniform(round), c.primary);
            c.on_primary
        } else {
            pen.button(r, false, round)
        };
        match key {
            '<' => iconfont::draw_mat(pen.scene, pen.text, Rect::new(r.x + (w - 24.0 * s) * 0.5, r.y + (h - 24.0 * s) * 0.5, 24.0 * s, 24.0 * s), iconfont::mat::BACKSPACE, true, ink),
            '>' => iconfont::draw_mat(pen.scene, pen.text, Rect::new(r.x + (w - 24.0 * s) * 0.5, r.y + (h - 24.0 * s) * 0.5, 24.0 * s, 24.0 * s), iconfont::mat::ARROW_RIGHT, true, ink),
            _ => {
                let text = key.to_string();
                let tw = pen.text.measure(&text, MEDIUM, 24.0 * s);
                pen.write(&text, MEDIUM, 24.0 * s, r.x + (w - tw) * 0.5, r.y + h * 0.5, ink, None);
            }
        }
        // One after another, from the upper left.
        let k = (at.elapsed().as_secs_f32() - (col + row) as f32 * 0.034) / 0.34;
        if k < 1.0 {
            pen.scene.fade_from(start, (k * 2.0).clamp(0.0, 1.0));
            pen.scene.transform_from(start, (r.x + w * 0.5, r.y + h * 0.5), ease_out_back(k, 1.4).max(0.01), 0.0, (1.0 - k.clamp(0.0, 1.0)) * 22.0 * s);
        } else if down > 0.0 {
            pen.scene.transform_from(start, (r.x + w * 0.5, r.y + h * 0.5), 1.0 - 0.08 * down, 0.0, 0.0);
        }
        if active {
            panel.zones.push((r, Hit::Key(key)));
        }
    }
}

/// The corners: session, language, layout; the pads. `power` is the power
/// button they line up with.
pub(crate) fn paint_corners(panel: &mut LockPanel, e: &Extras, screen: Rect, power: Rect, pen: &mut Pen, active: bool, a: f32) {
    let s = pen.s;
    let pad_open = panel.pad.is_some();
    let Some(l) = &panel.login else { return };
    if l.mode == Mode::Edit {
        return;
    }
    let mut zones: Vec<(Rect, Hit)> = Vec::new();
    let start = pen.scene.cmds.len();
    let mut x = screen.x + 28.0 * s;
    let (y, h) = (power.y, power.h);
    let small = 15.0 * s;
    let mut anchors = [Rect::default(); 2];
    // Which desktop, when there is a choice.
    if l.sessions.len() > 1 {
        let name = l.sessions.get(l.session).map_or("", |x| &x.name);
        let name = crate::widgets::fit_text(pen.text, name, MEDIUM, small, (screen.w * 0.3).max(120.0 * s));
        let w = pen.text.measure(&name, MEDIUM, small) + 82.0 * s;
        let r = Rect::new(x, y, w, h);
        let open = l.list == Some(List::Sessions);
        let ink = pen.button(r, open, h * 0.3);
        pen.icon(glyph::DESKTOP, Rect::new(r.x + 14.0 * s, r.y, 22.0 * s, h), 20.0 * s, ink);
        pen.write(&name, MEDIUM, small, r.x + 46.0 * s, r.y + h * 0.5, ink, Some(r));
        pen.icon(glyph::CARET_DOWN, Rect::new(r.right() - 32.0 * s, r.y, 18.0 * s, h), 14.0 * s, ink);
        zones.push((r, Hit::Open(List::Sessions)));
        anchors[0] = r;
        x = r.right() + 10.0 * s;
    }
    let r = Rect::new(x, y, h, h);
    let ink = pen.button(r, l.list == Some(List::Langs), h * 0.3);
    pen.icon(glyph::GLOBE, r, 20.0 * s, ink);
    zones.push((r, Hit::Open(List::Langs)));
    anchors[1] = r;
    x = r.right() + 10.0 * s;
    if let Some((first, _)) = e.layouts.split_once(',') {
        let label = first.trim().to_uppercase();
        let w = (pen.text.measure(&label, MEDIUM, small) + 28.0 * s).max(h);
        let r = Rect::new(x, y, w, h);
        let ink = pen.button(r, false, h * 0.3);
        let tw = pen.text.measure(&label, MEDIUM, small);
        pen.write(&label, MEDIUM, small, r.x + (w - tw) * 0.5, r.y + h * 0.5, ink, Some(r));
        zones.push((r, Hit::Layout));
    }
    // To the left of the power button.
    let r = Rect::new(power.x - 10.0 * s - h, y, h, h);
    let ink = pen.button(r, e.crowded, h * 0.3);
    iconfont::draw_mat(pen.scene, pen.text, Rect::new(r.x + (h - 24.0 * s) * 0.5, r.y + (h - 24.0 * s) * 0.5, 24.0 * s, 24.0 * s), iconfont::mat::KEYBOARD, true, ink);
    zones.push((r, Hit::Keys));
    let r = Rect::new(r.x - 10.0 * s - h, y, h, h);
    let ink = pen.button(r, pad_open, h * 0.3);
    let (dot, step) = (4.6 * s, 8.4 * s);
    for i in 0..9 {
        let (cx, cy) = (r.x + h * 0.5 + (i % 3 - 1) as f32 * step, r.y + h * 0.5 + (i / 3 - 1) as f32 * step);
        pen.scene.push_solid(Rect::new(cx - dot * 0.5, cy - dot * 0.5, dot, dot), dot * 0.5, ink);
    }
    zones.push((r, Hit::Pad));
    if a < 0.999 {
        pen.scene.fade_from(start, a.max(0.0));
        pen.scene.transform_from(start, (screen.x, y), 1.0, 0.0, (1.0 - a) * 40.0 * s);
    }

    // The open list, above its button; rows come up one after another.
    if let Some(list) = l.list {
        let labels: Vec<(String, bool)> = match list {
            List::Sessions => l.sessions.iter().enumerate().map(|(i, x)| (x.name.clone(), i == l.session)).collect(),
            List::Langs => i18n::Lang::SETTINGS[1..].iter().map(|c| (i18n::Lang::display(c).to_string(), i18n::current().code() == *c)).collect(),
        };
        let from = anchors[(list == List::Langs) as usize];
        // The look of the lists in Settings (`appwin/src/pick.rs`): no card,
        // the rows are one group, the chosen one a shape of its own.
        let (step, gap) = (48.0 * s, 2.0 * s);
        let cols = if labels.len() as f32 * step > (from.y - screen.y) * 0.8 || list == List::Langs { 2 } else { 1 };
        let per = labels.len().div_ceil(cols);
        let text = 15.0 * s;
        let w = labels.iter().map(|l| pen.text.measure(&l.0, MEDIUM, text)).fold(0.0, f32::max) + 66.0 * s;
        let w = w.max(if cols == 1 { from.w.max(220.0 * s) } else { 0.0 }).min((screen.w - 56.0 * s) / cols as f32);
        let tall = per as f32 * step - gap;
        let card = Rect::new(from.x, from.y - 8.0 * s - tall, w * cols as f32 + gap * (cols - 1) as f32, tall);
        let c = &pen.theme.roles;
        let start = pen.scene.cmds.len();
        let (big, small) = (pen.theme.r(24.0) * s, pen.theme.r(6.0) * s);
        pen.scene.push_shadow_off(card, 8.0 * s, 20.0 * s, Color::BLACK.with_alpha(0.3), big);
        zones.push((card, Hit::Nothing));
        let since = l.list_at.map_or(1.0, |t| t.elapsed().as_secs_f32());
        for (i, (label, on)) in labels.iter().enumerate() {
            let (col, row) = (i / per, i % per);
            let r = Rect::new(card.x + col as f32 * (w + gap), card.y + row as f32 * step, w, step - gap);
            let first = pen.scene.cmds.len();
            let end = i + 1 == labels.len();
            let at = |corner: bool| if corner { big } else { small };
            let corners = if *on {
                Corners::uniform(r.h * 0.3)
            } else {
                Corners {
                    tl: at(row == 0 && col == 0),
                    tr: at(row == 0 && col + 1 == cols),
                    bl: at(row + 1 == per && col == 0),
                    br: at(col + 1 == cols && (row + 1 == per || end)),
                }
            };
            let bg = if *on { c.primary } else if pen.over(r) { c.container_highest } else { c.container_high };
            crate::pane(pen.scene, pen.theme, r, corners, bg);
            let ink = if *on { c.on_primary } else { c.on_surface };
            if *on {
                pen.icon(glyph::CHECK, Rect::new(r.right() - 32.0 * s, r.y, 18.0 * s, r.h), 16.0 * s, ink);
            }
            let label = crate::widgets::fit_text(pen.text, label, MEDIUM, text, r.w - 58.0 * s);
            pen.write(&label, MEDIUM, text, r.x + 16.0 * s, r.y + r.h * 0.5, ink, Some(r));
            let k = ease_out_cubic((since - (per - 1 - row) as f32 * 0.03) / 0.22);
            if k < 0.999 {
                pen.scene.fade_from(first, k.max(0.0));
                pen.scene.transform_from(first, (r.x, r.y), 1.0, 0.0, (1.0 - k) * 14.0 * s);
            }
            zones.push((r, if list == List::Sessions { Hit::Session(i) } else { Hit::Lang(i) }));
        }
        let k = ease_out_cubic(since / 0.18);
        if k < 0.999 {
            pen.scene.fade_from(start, k);
            pen.scene.transform_from(start, (from.x, from.y), 0.94 + 0.06 * k, 0.0, 0.0);
        }
    }
    if l.mode == Mode::Preview {
        let mut x = screen.x + 28.0 * s;
        x += pen.chip(&mut zones, x, screen.y + 24.0 * s, t("Close the preview"), true, Hit::Close) + 12.0 * s;
        let c = on_wall(&pen.theme.roles).on_surface_variant;
        pen.write(t("This is a preview: nobody is logged in"), REGULAR, 14.0 * s, x, screen.y + 42.0 * s, c, None);
    }
    if active {
        panel.zones.append(&mut zones);
    }
}

/// The editor's bar at the bottom.
pub(crate) fn paint_editor(panel: &mut LockPanel, screen: Rect, pen: &mut Pen, active: bool) {
    let s = pen.s;
    let Some(l) = panel.login.as_ref().filter(|l| l.mode == Mode::Edit) else { return };
    let spot = l.selected.and_then(|i| l.spots.get(i)).cloned();
    let mut zones: Vec<(Rect, Hit)> = Vec::new();
    let w = (screen.w - 48.0 * s).min(1000.0 * s);
    let missing: Vec<usize> = (0..WIDGETS.len()).filter(|i| !l.spots.iter().any(|x| x.id == WIDGETS[*i].0)).collect();
    let (pad, gap, row) = (16.0 * s, 8.0 * s, 36.0 * s);
    let add = t("Add:");
    let add_w = pen.text.measure(add, REGULAR, 14.0 * s) + gap;
    // Chips wrap; how many lines they take makes the bar's height.
    let mut lines = 1;
    let mut x = add_w;
    for i in &missing {
        let cw = pen.chip_w(t(WIDGETS[*i].1));
        if x + cw > w - 2.0 * pad {
            (lines, x) = (lines + 1, 0.0);
        }
        x += cw + gap;
    }
    let lines = if missing.is_empty() { 0 } else { lines };
    let h = 2.0 * pad + (2 + lines) as f32 * row + (1 + lines) as f32 * gap;
    // Out of the way of what is being moved low on the screen.
    let up = spot.as_ref().is_some_and(|p| screen.y + p.y * screen.h > screen.bottom() - h - 60.0 * s);
    let r = Rect::new(screen.x + (screen.w - w) * 0.5, if up { screen.y + 24.0 * s } else { screen.bottom() - h - 24.0 * s }, w, h);
    let c = &pen.theme.roles;
    pen.scene.push_shadow_off(r, 8.0 * s, 24.0 * s, Color::BLACK.with_alpha(0.3), 24.0 * s);
    crate::pane(pen.scene, pen.theme, r, Corners::uniform(24.0 * s), c.surface_dim.with_alpha(0.97));
    zones.push((r, Hit::Nothing));
    let mut y = r.y + pad;
    match &spot {
        None => {
            let hint = crate::widgets::fit_text(pen.text, t("Pick the clock, the date, the name or a widget, and drag it where you want it"), REGULAR, 14.0 * s, w - 2.0 * pad);
            pen.write(&hint, REGULAR, 14.0 * s, r.x + pad, y + row * 0.5, c.on_surface_variant, Some(r));
        }
        Some(p) => {
            let label = match p.id.as_str() {
                "clock" => t("Clock"),
                "date" => t("Date"),
                "user" => t("User name"),
                id => WIDGETS.iter().find(|w| w.0 == id).map_or("", |w| t(w.1)),
            };
            // Buttons from the right, sliders in what is left.
            let mut buttons: Vec<(&str, Hit, bool)> = Vec::new();
            if p.is_widget() {
                buttons.push((t("Remove"), Hit::Remove, false));
            } else {
                if p.rot != 0.0 {
                    buttons.push((t("Straighten"), Hit::Straight, false));
                }
                if p.id == "clock" {
                    buttons.push((t("In two lines"), Hit::Stack, p.stack));
                }
                buttons.push((if p.show { t("Hide") } else { t("Show") }, Hit::Show, false));
            }
            let mut right = r.right() - pad;
            for (label, hit, on) in buttons.into_iter().rev() {
                right -= pen.chip_w(label);
                pen.chip(&mut zones, right, y, label, on, hit);
                right -= gap;
            }
            let mut x = r.x + pad;
            x += pen.write(label, BOLD, 16.0 * s, x, y + row * 0.5, c.on_surface, Some(r)) + 18.0 * s;
            let mut sliders = vec![(t("Size"), Hit::Size, (p.scale - 0.3) / 2.7)];
            if !p.is_widget() {
                sliders.push((t("Rotation"), Hit::Turn, (p.rot + 180.0) / 360.0));
            }
            let names: f32 = sliders.iter().map(|x| pen.text.measure(x.0, REGULAR, 13.0 * s) + 26.0 * s).sum();
            let each = ((right - x - names) / sliders.len() as f32).clamp(40.0 * s, 200.0 * s);
            for (name, hit, at) in sliders {
                x += pen.write(name, REGULAR, 13.0 * s, x, y + row * 0.5, c.on_surface_variant, Some(r)) + 10.0 * s;
                let bar = Rect::new(x, y + row * 0.5 - 4.0 * s, each, 8.0 * s);
                pen.scene.push_solid(bar, 4.0 * s, c.container_highest);
                let at = at.clamp(0.0, 1.0);
                pen.scene.push_solid(Rect::new(bar.x, bar.y, (bar.w * at).max(8.0 * s), bar.h), 4.0 * s, c.primary);
                pen.scene.push_solid(Rect::new(bar.x + (bar.w - 6.0 * s) * at, y + row * 0.5 - 12.0 * s, 6.0 * s, 24.0 * s), 3.0 * s, c.primary);
                zones.push((Rect::new(bar.x, y, bar.w, row), hit));
                x += each + 16.0 * s;
            }
        }
    }
    if lines > 0 {
        y += row + gap;
        pen.write(add, REGULAR, 14.0 * s, r.x + pad, y + row * 0.5, c.on_surface_variant, Some(r));
        let mut x = r.x + pad + add_w;
        for i in missing {
            let label = t(WIDGETS[i].1);
            let cw = pen.chip_w(label);
            if x + cw > r.right() - pad {
                y += row + gap;
                x = r.x + pad;
            }
            pen.chip(&mut zones, x, y, label, false, Hit::Add(i));
            x += cw + gap;
        }
    }
    y += row + gap;
    pen.chip(&mut zones, r.x + pad, y, t("Reset"), false, Hit::Reset);
    let mut right = r.right() - pad;
    for (label, hit, on) in [(t("Save"), Hit::Save, true), (t("Cancel"), Hit::Cancel, false)] {
        right -= pen.chip_w(label);
        pen.chip(&mut zones, right, y, label, on, hit);
        right -= gap;
    }
    if active {
        panel.zones.append(&mut zones);
    }
}

const _: () = assert!(LANGS == 10);

#[cfg(test)]
mod tests {
    use super::*;

    fn user(login: &str) -> User {
        User { login: login.into(), name: login.to_uppercase() }
    }

    fn session(id: &str) -> Session {
        Session { id: id.into(), name: id.into(), exec: id.into(), desktop: String::new() }
    }

    fn login(mode: Mode) -> Login {
        let mut choice = Choice::default();
        choice.set_session("bob", "plasma");
        Login::with(mode, "bob", &LoginConfig::default(), vec![user("ada"), user("bob")], vec![session("hyprland"), session("leafyui"), session("plasma")], choice)
    }

    #[test]
    fn each_user_gets_their_own_session() {
        let mut p = LockPanel { login: Some(login(Mode::Preview)), ..Default::default() };
        let now = |p: &LockPanel| p.login.as_ref().map(|l| (l.login().to_string(), l.session)).unwrap();
        assert_eq!(now(&p), ("bob".into(), 2));
        p.push_char('x');
        p.press(Hit::Next, 0.0, 0.0);
        assert_eq!(now(&p), ("ada".into(), 1), "LeafyUI when nothing was chosen before");
        assert!(p.password.is_empty(), "a half typed password is not the other one's");
    }

    #[test]
    fn a_preview_logs_nobody_in() {
        let mut p = LockPanel { login: Some(login(Mode::Preview)), ..Default::default() };
        p.lock();
        assert!(p.is_login(), "locking keeps it");
        p.push_char('x');
        p.submit();
        assert!(p.is_checking());
        std::thread::sleep(Duration::from_millis(720));
        assert!(p.poll());
        assert!(p.open && !p.is_checking() && !p.error.is_empty());
        assert!(p.login.as_ref().unwrap().leaving.is_none());
    }

    #[test]
    fn things_are_dragged_and_stay_on_the_screen() {
        let mut p = LockPanel { login: Some(login(Mode::Edit)), area: Rect::new(0.0, 0.0, 1000.0, 500.0), ..Default::default() };
        p.press(Hit::Spot(1), 510.0, 170.0);
        assert!(p.drag(210.0, 400.0));
        let s = p.login.as_ref().unwrap().spots[1].clone();
        assert!((s.x - 0.2).abs() < 0.001 && (s.y - 0.795).abs() < 0.001, "{s:?}");
        p.drag(-900.0, 9000.0);
        let s = p.login.as_ref().unwrap().spots[1].clone();
        assert_eq!((s.x, s.y), (0.02, 0.98));
        p.drop_it();
        assert!(!p.drag(500.0, 200.0));
        p.press(Hit::Add(3), 0.0, 0.0);
        assert!(p.login.as_ref().unwrap().spots.iter().any(|s| s.id == "month"));
        assert!(matches!(p.press(Hit::Save, 0.0, 0.0), Out::Save(s) if s.len() == 4));
    }

    #[test]
    fn a_turned_picture_has_room_for_its_corners() {
        let (w, h) = turned_size(100.0, 50.0, 90.0);
        assert!((w - 50.0).abs() < 0.01 && (h - 100.0).abs() < 0.01);
        let mut scene = Scene::new();
        scene.clear(40.0, 20.0);
        scene.push_solid(Rect::new(0.0, 0.0, 40.0, 20.0), 0.0, Color::WHITE);
        let img = turned(&scene, &TextEngine::new(64), 40.0, 20.0, 90.0);
        assert_eq!((img.width.abs_diff(20) <= 1, img.height.abs_diff(40) <= 1), (true, true));
        assert_eq!(img.rgba[((img.height / 2 * img.width + img.width / 2) * 4 + 3) as usize], 255);
    }
}
