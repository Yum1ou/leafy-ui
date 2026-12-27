//! Shortcuts and keys: every keyboard shortcut and what it does, set by
//! pressing it; and keys or mouse buttons that act as others. The shell runs
//! them (`run_binding`), the compositor turns the keys (`remapped`).

use crate::app::{sym, App, Cx, Ev, RawKey, Ui, BTN_LEFT};
use crate::auto::{app_list, app_name, kind, words, Auto};
use crate::kit::{self, Browse, Browsed, Hits, Line, Scroll};
use crate::pick::{Picked, Picker};
use crate::ui;
use leafy_core::automation::{Arg, Step, DO};
use leafy_core::config::{Config, KeyBind};
use leafy_core::i18n::t;
use leafy_core::keys::{code_list, key_list, key_name, Chord, Code, Remap, ACTIONS, BUILT_IN, LEFT_BUTTON};
use leafy_core::layout::Rect;
use leafy_render::Corners;
use leafy_shell::iconfont::glyph;
use leafy_shell::settings::Choice;
use std::time::{Duration, Instant};

const ARROW: &str = "→";
/// How long a key is waited for (the shell gives up at 20 s).
const PATIENCE: Duration = Duration::from_secs(18);

/// An action of `[keys]` as a step of the automations, unless it is one of
/// LeafyUI's own.
fn step_of(action: &str) -> Option<Step> {
    if ACTIONS.iter().any(|a| a.0 == action) {
        return None;
    }
    match action.split_once(':') {
        Some(("do", s)) => Some(Step::act(s)),
        Some(("spawn", c)) => Some(Step { kind: "run", arg: c.trim().into() }),
        _ => None,
    }
}

fn action_words(apps: &[(String, String)], action: &str) -> String {
    match (ACTIONS.iter().find(|a| a.0 == action), step_of(action)) {
        (Some(a), _) => t(a.1).into(),
        (_, Some(s)) => words(apps, DO, &s),
        _ => action.into(),
    }
}

fn same(a: &str, b: &str) -> bool {
    match (Chord::parse(a), Chord::parse(b)) {
        (Some(a), Some(b)) => a.to_string().eq_ignore_ascii_case(&b.to_string()),
        _ => a == b,
    }
}

/// Everything that works now: the user's shortcuts and the built-in ones
/// left as they were.
fn shown(binds: &[KeyBind]) -> Vec<KeyBind> {
    let built = BUILT_IN.iter().filter(|b| !binds.iter().any(|k| same(&k.chord, b.0))).map(|b| KeyBind { chord: b.0.into(), action: b.1.into() });
    binds.iter().filter(|b| b.action != "none").cloned().chain(built).collect()
}

/// Shortcut `chord` is no more; a built-in one has to be told so.
fn take_off(binds: &mut Vec<KeyBind>, chord: &str) {
    binds.retain(|b| !same(&b.chord, chord));
    if BUILT_IN.iter().any(|b| same(b.0, chord)) {
        binds.push(KeyBind { chord: chord.into(), action: "none".into() });
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Hit {
    AddShortcut,
    AddRemap,
    Shortcut(usize),
    Remap(usize),
    Back,
    Delete,
    Wait(Wait),
    Kind,
    Value,
    Set(String),
    Target(Option<Code>),
    /// Choose the key from a list instead of pressing it.
    List(Wait),
    /// Super, Ctrl, Alt or Shift beside it.
    Mod(usize),
}

/// What the open list is for.
#[derive(Clone, Copy, PartialEq)]
enum Asked {
    Kind,
    App,
    Key(Wait),
}

/// The modifiers in the order of `Chord`, and their keys.
const MODS: [(&str, u32); 4] = [("Super", 125), ("Ctrl", 29), ("Alt", 56), ("Shift", 42)];

/// What the next key is for.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Wait {
    Chord,
    From,
    To,
}

enum Page {
    List,
    /// The chord it had (none: a new one), and as it is now.
    Shortcut { was: Option<String>, now: KeyBind },
    Remap { was: Option<Code>, from: Option<Code>, to: Option<Vec<Code>> },
}

pub struct Keys {
    binds: Vec<KeyBind>,
    remap: Vec<Remap>,
    page: Page,
    wait: Option<(Wait, Instant)>,
    /// Pressed so far while waiting: modifiers, or codes.
    mods: [bool; 4],
    codes: Vec<Code>,
    line: Option<Line>,
    pick: Option<(Asked, Picker)>,
    /// The chord as it is being put together.
    draft: Chord,
    /// Back to the settings it was opened from.
    pub left: bool,
    browse: Option<Browse>,
    apps: Vec<(String, String)>,
    dirty: Option<Instant>,
    note: String,
    hits: Hits<Hit>,
    scroll: Scroll,
}

impl Keys {
    pub fn new() -> Keys {
        let c = Config::load(&leafy_core::paths::config_file()).unwrap_or_default();
        Keys::with(c.keys, c.remap, app_list())
    }

    fn with(binds: Vec<KeyBind>, remap: Vec<Remap>, apps: Vec<(String, String)>) -> Keys {
        Keys { binds, remap, page: Page::List, wait: None, mods: [false; 4], codes: Vec::new(), line: None, pick: None, draft: Chord::default(), left: false, browse: None, apps, dirty: None, note: String::new(), hits: Hits::new(), scroll: Scroll::default() }
    }

    fn save(&mut self) {
        self.dirty = None;
        let file = leafy_core::paths::config_file();
        // A config that cannot be read must not be replaced by the defaults.
        let saved = Config::load(&file).is_ok_and(|mut c| {
            c.keys = self.binds.clone();
            c.remap = self.remap.clone();
            c.save(&file).is_ok()
        });
        if saved {
            crate::app::session_request("reload");
        } else {
            self.note = t("Could not change the settings").into();
        }
    }

    /// What the open page says goes into the lists, once it makes sense.
    fn put(&mut self) {
        match &mut self.page {
            Page::List => return,
            Page::Shortcut { was, now } => {
                if now.chord.is_empty() {
                    return;
                }
                if let Some(old) = was.as_ref().filter(|w| !same(w, &now.chord)) {
                    take_off(&mut self.binds, old);
                }
                let at = self.binds.iter().position(|b| same(&b.chord, &now.chord));
                match at {
                    Some(i) => self.binds[i] = now.clone(),
                    None => self.binds.push(now.clone()),
                }
                *was = Some(now.chord.clone());
            }
            Page::Remap { was, from, to } => {
                let (Some(from), Some(to)) = (*from, to.clone()) else { return };
                self.remap.retain(|r| Some(r.from) != *was && r.from != from);
                self.remap.push(Remap { from, to });
                *was = Some(from);
            }
        }
        self.dirty = Some(Instant::now());
    }

    fn listen(&mut self, what: Option<Wait>) {
        if self.wait.is_some() != what.is_some() {
            crate::app::session_request(if what.is_some() { "keys raw" } else { "keys free" });
        }
        self.wait = what.map(|w| (w, Instant::now()));
        self.mods = [false; 4];
        self.codes.clear();
    }

    /// The keys waited for are there.
    fn heard(&mut self) {
        let Some((what, _)) = self.wait else { return };
        let codes = std::mem::take(&mut self.codes);
        match (&mut self.page, what) {
            (Page::Remap { from, .. }, Wait::From) => *from = codes.first().copied(),
            (Page::Remap { to, .. }, Wait::To) => *to = Some(codes),
            _ => {}
        }
        self.listen(None);
        self.put();
    }

    fn heard_chord(&mut self, chord: Chord) {
        self.draft = chord.clone();
        if !chord.fits() {
            self.note = t("Add Super, Ctrl or Alt: this key alone is for typing").into();
            return;
        }
        let text = chord.to_string();
        let taken = shown(&self.binds).into_iter().find(|b| same(&b.chord, &text));
        if let Page::Shortcut { was, now } = &mut self.page {
            self.note = match taken.filter(|_| !was.as_ref().is_some_and(|w| same(w, &text))) {
                Some(b) => format!("{} {}", t("Until now it was:"), action_words(&self.apps, &b.action)),
                None => String::new(),
            };
            now.chord = text;
        }
        self.listen(None);
        self.put();
    }

    fn step(&self) -> Option<Step> {
        match &self.page {
            Page::Shortcut { now, .. } => step_of(&now.action),
            _ => None,
        }
    }

    fn set_action(&mut self, action: String) {
        if let Page::Shortcut { now, .. } = &mut self.page {
            now.action = action;
        }
        self.put();
    }

    /// The line of text for what is typed.
    fn field(&mut self) {
        self.line = self.step().and_then(|s| {
            let hint = match kind(DO, &s).arg {
                Arg::Number(..) => "0",
                Arg::Text(hint, _) => hint,
                _ => return None,
            };
            Some(Line::new(&s.arg, hint, '\0'))
        });
    }

    fn typed(&mut self) {
        let (Some(line), Some(mut s)) = (&self.line, self.step()) else { return };
        let text = line.text().trim().to_string();
        s.arg = match kind(DO, &s).arg {
            Arg::Number(max, _) => match text.parse::<u32>() {
                Ok(n) => n.min(max).to_string(),
                Err(_) => return,
            },
            _ if text.is_empty() || text.contains('\n') => return,
            _ => text,
        };
        self.set_action(format!("do:{s}"));
    }

    fn go(&mut self, page: Page) {
        self.listen(None);
        self.draft = match &page {
            Page::Shortcut { now, .. } => Chord::parse(&now.chord).unwrap_or_default(),
            _ => Chord::default(),
        };
        self.page = page;
        self.scroll.at = 0.0;
        self.note.clear();
        self.field();
    }

    fn act(&mut self, h: Hit) {
        let from = self.hits.rect(|x| *x == h).unwrap_or_default();
        match h {
            Hit::AddShortcut => {
                self.go(Page::Shortcut { was: None, now: KeyBind { chord: String::new(), action: "launcher".into() } });
                self.listen(Some(Wait::Chord));
            }
            Hit::AddRemap => {
                self.go(Page::Remap { was: None, from: None, to: None });
                self.listen(Some(Wait::From));
            }
            Hit::Shortcut(i) => {
                if let Some(b) = shown(&self.binds).into_iter().nth(i) {
                    self.go(Page::Shortcut { was: Some(b.chord.clone()), now: b });
                }
            }
            Hit::Remap(i) => {
                if let Some(r) = self.remap.get(i).cloned() {
                    self.go(Page::Remap { was: Some(r.from), from: Some(r.from), to: Some(r.to) });
                }
            }
            Hit::Back if matches!(self.page, Page::List) => self.left = true,
            Hit::Back => self.go(Page::List),
            Hit::List(what) => {
                self.listen(None);
                let now = match (&self.page, what) {
                    (Page::Remap { from, .. }, Wait::From) => *from,
                    (Page::Remap { to: Some(to), .. }, _) => to.iter().copied().find(|c| !MODS.iter().any(|m| Code::Key(m.1) == *c)),
                    _ => None,
                };
                let choice = |id: String, label: String, on: bool| {
                    let name = if label == "Shift" { label.clone() } else { t(&label).to_string() };
                    Choice { find: format!("{id} {label}"), label: name, id, on, dots: Vec::new() }
                };
                let items = if what == Wait::Chord {
                    key_list().into_iter().map(|(id, cap)| choice(id.clone(), cap, id == self.draft.key)).collect()
                } else {
                    // Without the left button there would be no way back.
                    code_list().into_iter().filter(|c| what == Wait::To || *c != Code::Button(LEFT_BUTTON)).map(|c| choice(c.to_string(), c.label(), now == Some(c))).collect()
                };
                self.pick = Some((Asked::Key(what), Picker::new(from, items)));
            }
            Hit::Mod(i) => {
                self.listen(None);
                if let Page::Remap { to, .. } = &mut self.page {
                    let code = Code::Key(MODS[i].1);
                    let list = to.get_or_insert_default();
                    match list.iter().position(|c| *c == code) {
                        Some(at) => drop(list.remove(at)),
                        None => list.insert(0, code),
                    }
                    if list.is_empty() {
                        *to = None;
                    }
                    self.put();
                } else {
                    let d = &mut self.draft;
                    let m = [&mut d.sup, &mut d.ctrl, &mut d.alt, &mut d.shift].into_iter().nth(i);
                    if let Some(m) = m {
                        *m = !*m;
                    }
                    self.draft_done();
                }
            }
            Hit::Delete => {
                match &self.page {
                    Page::Shortcut { was: Some(c), .. } => take_off(&mut self.binds, &c.clone()),
                    Page::Remap { was: Some(c), .. } => {
                        let c = *c;
                        self.remap.retain(|r| r.from != c);
                    }
                    _ => {}
                }
                self.dirty = Some(Instant::now());
                self.go(Page::List);
            }
            Hit::Wait(w) => {
                self.note.clear();
                self.listen(Some(w));
            }
            Hit::Kind => {
                let choice = |id: String, label: &str, on: bool| Choice { label: label.into(), find: id.clone(), id, on, dots: Vec::new() };
                let (now, step) = match &self.page {
                    Page::Shortcut { now, .. } => (now.action.clone(), self.step()),
                    _ => return,
                };
                let own = ACTIONS.iter().map(|a| choice(a.0.into(), t(a.1), a.0 == now));
                let steps = DO.iter().map(|k| choice(format!("do:{}", k.id), t(k.label), step.as_ref().is_some_and(|s| s.kind == k.id)));
                let items = own.chain(steps).collect();
                self.pick = Some((Asked::Kind, Picker::new(from, items)));
            }
            Hit::Value => {
                let Some(s) = self.step() else { return };
                if s.kind == "wallpaper" {
                    self.browse = Some(Browse::open("Wallpaper", &leafy_core::paths::user_dir("PICTURES", "Pictures"), kit::PICTURES.to_vec()));
                } else {
                    let items = self.apps.iter().map(|(id, name)| Choice { label: name.clone(), id: id.clone(), find: id.clone(), on: *id == s.arg, dots: Vec::new() }).collect();
                    self.pick = Some((Asked::App, Picker::new(from, items)));
                }
            }
            Hit::Set(v) => {
                if let Some(mut s) = self.step() {
                    s.arg = v;
                    self.set_action(format!("do:{s}"));
                }
            }
            Hit::Target(c) => {
                self.listen(None);
                if let Page::Remap { to, .. } = &mut self.page {
                    *to = Some(c.into_iter().collect());
                }
                self.put();
            }
        }
    }

    /// The chord was put together by hand: it counts once it has a key.
    fn draft_done(&mut self) {
        self.note.clear();
        if !self.draft.key.is_empty() {
            self.heard_chord(self.draft.clone());
        }
    }

    fn chosen(&mut self, what: Asked, id: &str) {
        match (what, &mut self.page) {
            (Asked::App, _) => return self.act(Hit::Set(id.into())),
            (Asked::Key(Wait::Chord), _) => {
                self.draft.key = id.into();
                return self.draft_done();
            }
            (Asked::Key(Wait::From), Page::Remap { from, .. }) => {
                *from = Code::parse(id);
                return self.put();
            }
            (Asked::Key(_), Page::Remap { to, .. }) => {
                // The modifiers chosen before stay in front of it.
                let mut list: Vec<Code> = to.take().unwrap_or_default().into_iter().filter(|c| MODS.iter().any(|m| Code::Key(m.1) == *c)).collect();
                list.extend(Code::parse(id).filter(|c| !list.contains(c)));
                *to = Some(list);
                return self.put();
            }
            _ => {}
        }
        let action = match id.strip_prefix("do:").and_then(|k| DO.iter().find(|d| d.id == k)) {
            Some(k) if self.step().is_some_and(|s| s.kind == k.id) => return,
            Some(k) => format!("do:{}", k.step()),
            None => id.into(),
        };
        self.set_action(action);
        self.field();
    }

    // ---- painting

    /// Key caps from `x` on; returns where they end.
    fn caps(ui: &mut Ui, caps: &[String], x: f32, cy: f32, h: f32, clip: Rect) -> f32 {
        let s = ui.scale;
        let mut x = x;
        for cap in caps {
            // (Elsewhere "Shift" is a word of its own.)
            let cap = if cap == "Shift" { cap } else { t(cap) };
            let w = (kit::text_width(ui, cap, ui::BOLD, 13.0) + 18.0 * s).max(h);
            let r = Rect::new(x, cy - h * 0.5, w, h);
            ui::pane(ui.scene, ui.theme, r, Corners::uniform(h * 0.3), ui.theme.roles.container_highest);
            let tw = kit::text_width(ui, cap, ui::BOLD, 13.0);
            ui::label(ui, cap, ui::BOLD, 13.0, r.x + (r.w - tw) * 0.5, cy, ui.theme.roles.on_surface, clip);
            x = r.right() + 4.0 * s;
        }
        x
    }

    fn row(&mut self, ui: &mut Ui, a: Rect, y: f32, (i, n): (usize, usize), hit: Hit) -> Option<Rect> {
        let s = ui.scale;
        let r = Rect::new(a.x, y, a.w, 58.0 * s);
        if r.bottom() < a.y || r.y > a.bottom() {
            return None;
        }
        let hov = ui.hover_mix(&format!("{hit:?}"), r);
        ui::pane(ui.scene, ui.theme, r, ui::row_corners(i, n, 24.0 * s, 6.0 * s), ui.theme.card().mix(ui.theme.roles.container_highest, hov * 0.6));
        self.hits.add_in(r, a, hit);
        Some(r)
    }

    fn head(ui: &mut Ui, a: Rect, y: f32, text: &str) -> f32 {
        let s = ui.scale;
        ui::label(ui, text, ui::BOLD, 14.0, a.x + 4.0 * s, y + 8.0 * s, ui.theme.roles.primary, a);
        y + 26.0 * s
    }

    fn paint_list(&mut self, ui: &mut Ui, a: Rect, y: f32) -> f32 {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        // Side by side while their words fit.
        let adds = [(t("Add a shortcut"), Hit::AddShortcut, true), (t("Change a key or a button"), Hit::AddRemap, false)];
        let wide = adds.iter().map(|b| kit::text_width(ui, b.0, ui::BOLD, 14.0)).fold(0.0, f32::max) + 58.0 * s;
        let two = wide * 2.0 + 8.0 * s <= a.w;
        let w = if two { (a.w - 8.0 * s) * 0.5 } else { a.w };
        let mut end = y;
        for (i, (label, hit, filled)) in adds.into_iter().enumerate() {
            let k = i as f32;
            let r = if two { Rect::new(a.x + k * (w + 8.0 * s), y, w, 46.0 * s) } else { Rect::new(a.x, y + k * 54.0 * s, w, 46.0 * s) };
            ui::pill_button(ui, &format!("{hit:?}"), r, Some(glyph::PLUS), label, filled);
            self.hits.add_in(r, a, hit);
            end = r.bottom();
        }
        let y = end + 18.0 * s;
        let mut y = Self::head(ui, a, y, t("Shortcuts"));
        let list = shown(&self.binds);
        for (i, b) in list.iter().enumerate() {
            if let Some(r) = self.row(ui, a, y, (i, list.len()), Hit::Shortcut(i)) {
                let caps = Chord::parse(&b.chord).map_or(vec![b.chord.clone()], |c| c.caps());
                let end = Self::caps(ui, &caps, r.x + 14.0 * s, r.y + r.h * 0.5, 30.0 * s, a);
                let x = end.max(r.x + r.w * 0.42) + 10.0 * s;
                let text = ui::fit(ui, &action_words(&self.apps, &b.action), ui::REGULAR, 14.0, r.right() - x - 16.0 * s);
                ui::label(ui, &text, ui::REGULAR, 14.0, x, r.y + r.h * 0.5, c.on_surface, a);
            }
            y += 61.0 * s;
        }
        y = Self::head(ui, a, y + 18.0 * s, t("Changed keys and buttons"));
        if self.remap.is_empty() {
            y = crate::video::lines(ui, t("Any key or mouse button can act as another: Caps Lock as Esc, a side button as Ctrl+C."), Rect::new(a.x + 4.0 * s, y, a.w - 8.0 * s, 60.0 * s), 14.0) + 6.0 * s;
        }
        let list = self.remap.clone();
        for (i, m) in list.iter().enumerate() {
            if let Some(r) = self.row(ui, a, y, (i, list.len()), Hit::Remap(i)) {
                let cy = r.y + r.h * 0.5;
                let x = Self::caps(ui, &[m.from.label()], r.x + 14.0 * s, cy, 30.0 * s, a).max(r.x + r.w * 0.42);
                ui::label(ui, ARROW, ui::BOLD, 16.0, x - 22.0 * s, cy, c.primary, a);
                let x = x + 10.0 * s;
                if m.to.is_empty() {
                    ui::label(ui, t("Nothing"), ui::REGULAR, 14.0, x, cy, c.on_surface_variant, a);
                } else {
                    Self::caps(ui, &m.to.iter().map(|c| c.label()).collect::<Vec<_>>(), x, cy, 30.0 * s, a);
                }
            }
            y += 61.0 * s;
        }
        y
    }

    /// The box that waits for keys.
    fn well(&mut self, ui: &mut Ui, a: Rect, y: f32, what: Wait, caps: Vec<String>, about: &str) -> f32 {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        let r = Rect::new(a.x, y, a.w, 104.0 * s);
        let on = self.wait.is_some_and(|w| w.0 == what);
        let (hov, lit) = (ui.hover_mix(about, r), ui.fx.mix(&format!("{about}on"), on as u8 as f32));
        let bg = ui.theme.card().mix(c.container_highest, hov * 0.6).mix(c.primary_container, lit);
        ui::pane(ui.scene, ui.theme, r, Corners::uniform(24.0 * s), bg);
        self.hits.add_in(r, a, Hit::Wait(what));
        let ink = c.on_surface_variant.mix(c.on_primary_container, lit);
        ui::label(ui, about, ui::BOLD, 13.0, r.x + 18.0 * s, r.y + 24.0 * s, ink, a);
        let live: Vec<String> = match (on, what) {
            (false, _) => caps,
            (true, Wait::Chord) => Chord { sup: self.mods[0], ctrl: self.mods[1], alt: self.mods[2], shift: self.mods[3], key: String::new() }.caps(),
            (true, _) => self.codes.iter().map(|c| c.label()).collect(),
        };
        if live.is_empty() {
            let hint = match (on, what) {
                (true, Wait::Chord) => t("Press the keys…"),
                (true, _) => t("Press a key or a mouse button…"),
                _ if what == Wait::To && matches!(self.page, Page::Remap { to: Some(_), .. }) => t("Nothing"),
                _ => t("Click here and press"),
            };
            ui::label(ui, hint, ui::REGULAR, 17.0, r.x + 18.0 * s, r.y + 64.0 * s, c.on_surface.mix(c.on_primary_container, lit), a);
        } else {
            Self::caps(ui, &live, r.x + 18.0 * s, r.y + 65.0 * s, 40.0 * s, a);
        }
        let label = t("Choose from a list");
        let w = kit::text_width(ui, label, ui::BOLD, 13.0) + 24.0 * s;
        let b = kit::chip(ui, &format!("list{about}"), r.right() - w - 12.0 * s, r.y + 10.0 * s, label, false);
        self.hits.add_in(b, a, Hit::List(what));
        r.bottom() + 14.0 * s
    }

    /// Super, Ctrl, Alt and Shift, on or off.
    fn mods(&mut self, ui: &mut Ui, a: Rect, y: f32, on: [bool; 4]) -> f32 {
        let s = ui.scale;
        let mut x = a.x;
        for (i, (name, _)) in MODS.iter().enumerate() {
            let label = if *name == "Shift" { name } else { t(name) };
            let r = kit::chip(ui, &format!("mod{i}"), x, y, label, on[i]);
            self.hits.add_in(r, a, Hit::Mod(i));
            x = r.right() + 6.0 * s;
        }
        y + 44.0 * s
    }

    fn paint_shortcut(&mut self, ui: &mut Ui, a: Rect, y: f32, now: KeyBind) -> f32 {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        let y = self.well(ui, a, y, Wait::Chord, self.draft.caps(), t("Shortcut"));
        let d = &self.draft;
        let y = self.mods(ui, a, y, [d.sup, d.ctrl, d.alt, d.shift]);
        let y = Self::head(ui, a, y + 6.0 * s, t("Do"));
        let step = self.step();
        let arg = step.as_ref().map_or(Arg::None, |st| kind(DO, st).arg);
        let r = Rect::new(a.x, y, a.w, (64.0 + if arg == Arg::None { 0.0 } else { 54.0 }) * s);
        ui::pane(ui.scene, ui.theme, r, Corners::uniform(24.0 * s), ui.theme.card());
        let label = match &step {
            Some(st) => {
                Auto::plate(ui, Rect::new(r.x + 14.0 * s, y + 12.0 * s, 40.0 * s, 40.0 * s), st, 1);
                t(kind(DO, st).label).to_string()
            }
            None => {
                let d = Rect::new(r.x + 14.0 * s, y + 12.0 * s, 40.0 * s, 40.0 * s);
                ui.scene.push_solid(d, d.h * 0.5, c.primary);
                ui::icon(ui, d, glyph::LEAF, 21.0, c.on_primary);
                action_words(&self.apps, &now.action)
            }
        };
        let label = ui::fit(ui, &label, ui::BOLD, 15.0, r.w - 130.0 * s);
        let b = Rect::new(r.x + 62.0 * s, y + 13.0 * s, kit::text_width(ui, &label, ui::BOLD, 15.0) + 46.0 * s, 38.0 * s);
        let (hov, k) = (ui.hover_mix("kind", b), ui.press_scale("kind", b));
        let d = ui::scaled(b, k);
        ui::pane(ui.scene, ui.theme, d, Corners::uniform(d.h * 0.5), ui.theme.control().mix(c.container_highest, hov));
        ui::label(ui, &label, ui::BOLD, 15.0, d.x + 14.0 * s, d.y + d.h * 0.5, c.on_surface, a);
        ui::icon(ui, Rect::new(d.right() - 32.0 * s, d.y, 26.0 * s, d.h), glyph::CARET_DOWN, 14.0, c.on_surface_variant);
        self.hits.add_in(b, a, Hit::Kind);
        let Some(step) = step else { return r.bottom() };
        let (x, y2) = (b.x, y + 60.0 * s);
        let list: &[(&str, &str)] = match arg {
            Arg::OnOff => &[("on", "On"), ("off", "Off")],
            Arg::Pick(l) => l,
            _ => &[],
        };
        let mut cx = x;
        for (v, name) in list {
            let r = kit::chip(ui, &format!("v{v}"), cx, y2 + 6.0 * s, t(name), step.arg == *v);
            self.hits.add_in(r, a, Hit::Set(v.to_string()));
            cx = r.right() + 6.0 * s;
        }
        match arg {
            Arg::App | Arg::File => {
                let name = if arg == Arg::App { app_name(&self.apps, &step.arg) } else { step.arg.rsplit('/').next().filter(|f| !f.is_empty()).unwrap_or(t("Choose a file")).to_string() };
                let name = ui::fit(ui, &name, ui::BOLD, 13.0, r.w - 110.0 * s);
                let r = kit::chip(ui, "value", x, y2 + 6.0 * s, &name, false);
                self.hits.add_in(r, a, Hit::Value);
            }
            Arg::Number(..) | Arg::Text(..) => {
                let f = Rect::new(x, y2, if matches!(arg, Arg::Text(..)) { r.w - 76.0 * s } else { 130.0 * s }, 42.0 * s);
                if let Some(l) = &mut self.line {
                    l.paint(ui, "text", f);
                }
                if let Arg::Number(_, unit) = arg {
                    ui::label(ui, unit, ui::REGULAR, 13.0, f.right() + 8.0 * s, f.y + f.h * 0.5, c.on_surface_variant, a);
                }
            }
            _ => {}
        }
        r.bottom()
    }

    fn paint_remap(&mut self, ui: &mut Ui, a: Rect, y: f32, from: Option<Code>, to: Option<Vec<Code>>) -> f32 {
        let s = ui.scale;
        let y = self.well(ui, a, y, Wait::From, from.map(|c| c.label()).into_iter().collect(), t("This key or button"));
        let y = self.well(ui, a, y, Wait::To, to.iter().flatten().map(|c| c.label()).collect(), t("acts as"));
        let y = self.mods(ui, a, y, MODS.map(|m| to.iter().flatten().any(|c| *c == Code::Key(m.1))));
        let options = [None, Some(Code::Button(LEFT_BUTTON)), Some(Code::Button(0x111)), Some(Code::Button(0x112)), Some(Code::Button(0x113)), Some(Code::Button(0x114))];
        let (mut x, mut y) = (a.x, y);
        for c in options {
            let name = c.map_or("Nothing".into(), |c: Code| c.label());
            let w = kit::text_width(ui, t(&name), ui::BOLD, 13.0) + 24.0 * s;
            if x + w > a.right() {
                (x, y) = (a.x, y + 38.0 * s);
            }
            let on = to.as_deref() == Some(c.as_slice());
            let r = kit::chip(ui, &name, x, y, t(&name), on);
            self.hits.add_in(r, a, Hit::Target(c));
            x = r.right() + 6.0 * s;
        }
        y + 38.0 * s
    }
}

impl App for Keys {
    fn app_id(&self) -> &'static str {
        "leafy-keys"
    }
    fn title(&self) -> String {
        t("Shortcuts and keys").into()
    }
    fn size(&self) -> (u32, u32) {
        (680, 700)
    }

    fn paint(&mut self, ui: &mut Ui, area: Rect) {
        self.hits.clear();
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        let pad = 16.0 * s;
        let (x, w, h) = (area.x + pad, area.w - 2.0 * pad, 44.0 * s);
        let (mut left, mut right) = (x + 4.0 * s, x + w);
        let title = match &self.page {
            Page::List => "Shortcuts and keys",
            Page::Shortcut { .. } => "Shortcut",
            Page::Remap { .. } => "Changed key",
        };
        let b = Rect::new(x, area.y + pad, h, h);
        ui::icon_button(ui, "back", b, glyph::ARROW_LEFT, false, true);
        self.hits.add(b, Hit::Back);
        left = left.max(b.right() + 12.0 * s);
        if !matches!(self.page, Page::List) {
            let bw = kit::text_width(ui, t("Delete"), ui::BOLD, 14.0) + 58.0 * s;
            let r = Rect::new(right - bw, area.y + pad, bw, h);
            ui::pill_button(ui, "delete", r, Some(ui::glyph::TRASH), t("Delete"), false);
            self.hits.add(r, Hit::Delete);
            right = r.x - 8.0 * s;
        }
        let noted = !self.note.is_empty();
        let text = ui::fit(ui, if noted { &self.note } else { t(title) }, ui::BOLD, if noted { 14.0 } else { 18.0 }, right - left - 8.0 * s);
        ui::label(ui, &text, ui::BOLD, if noted { 14.0 } else { 18.0 }, left, area.y + pad + h * 0.5, if noted { c.primary } else { c.on_surface }, area);

        let a = Rect::new(x, area.y + pad + h + 14.0 * s, w, area.h - pad - h - 14.0 * s);
        let start = ui.scene.cmds.len();
        let top = a.y - self.scroll.at;
        let y = match &self.page {
            Page::List => self.paint_list(ui, a, top),
            Page::Shortcut { now, .. } => {
                let now = now.clone();
                self.paint_shortcut(ui, a, top, now)
            }
            Page::Remap { from, to, .. } => {
                let (from, to) = (*from, to.clone());
                self.paint_remap(ui, a, top, from, to)
            }
        };
        ui::clip_page(ui, start, a);
        self.scroll.fit(a, y + pad - top);
        self.scroll.bar(ui);
        if let Some((_, p)) = self.pick.as_mut() {
            p.paint(ui, area);
        }
        if let Some(b) = self.browse.as_mut() {
            b.paint(ui, area);
        }
    }

    fn raw_key(&mut self, k: RawKey) -> bool {
        let Some((what, _)) = self.wait else { return false };
        const HELD: [(u32, usize); 8] = [(29, 1), (97, 1), (42, 3), (54, 3), (56, 2), (100, 2), (125, 0), (126, 0)];
        let modifier = HELD.iter().find(|m| m.0 == k.code).map(|m| m.1);
        if what == Wait::Chord {
            self.mods = k.mods;
            if let Some(m) = modifier {
                self.mods[m] = true;
            } else if k.base == sym::ESCAPE && k.mods == [false; 4] {
                self.listen(None);
            } else if let Some(key) = key_name(k.base) {
                self.heard_chord(Chord { sup: k.mods[0], ctrl: k.mods[1], alt: k.mods[2], shift: k.mods[3], key });
            }
            return true;
        }
        let code = Code::Key(k.code);
        if !self.codes.contains(&code) {
            self.codes.push(code);
        }
        // A modifier may be the first of several; let go, it was meant alone.
        if what == Wait::From || modifier.is_none() {
            self.heard();
        }
        true
    }

    fn key_up(&mut self, _sym: u32) {
        match self.wait {
            Some((Wait::Chord, _)) => self.mods = [false; 4],
            Some(_) if !self.codes.is_empty() => self.heard(),
            _ => {}
        }
    }

    fn event(&mut self, cx: &mut Cx, area: Rect, ev: &Ev) {
        cx.redraw();
        if let Some(b) = self.browse.as_mut() {
            match b.event(cx, ev) {
                Browsed::No => {}
                Browsed::Cancel => self.browse = None,
                Browsed::Path(p) => {
                    self.browse = None;
                    self.act(Hit::Set(p.display().to_string()));
                }
            }
            return;
        }
        if let Some((_, p)) = self.pick.as_mut() {
            match p.event(cx, area, ev) {
                Picked::No => {}
                Picked::Close => self.pick = None,
                Picked::Choice(c) => {
                    if let Some((app, _)) = self.pick.take() {
                        self.chosen(app, &c.id);
                    }
                }
            }
            return;
        }
        if self.scroll.event(cx, ev) {
            return;
        }
        match ev {
            Ev::Down { button, .. } if *button != BTN_LEFT && matches!(self.wait, Some((Wait::From | Wait::To, _))) => {
                if (0x110..0x120).contains(button) {
                    self.codes.push(Code::Button(*button));
                    self.heard();
                }
            }
            Ev::Down { x, y, button } if *button == BTN_LEFT => {
                if let Some(l) = &mut self.line {
                    l.press(cx, *x, *y);
                }
            }
            Ev::Up { x, y, button } if *button == BTN_LEFT && !self.scroll.dragged() => match self.hits.at(*x, *y) {
                Some(Hit::Wait(w)) if self.wait.is_some_and(|n| n.0 == w) => self.listen(None),
                Some(h) => self.act(h),
                None => self.listen(None),
            },
            Ev::Key(k) if k.sym == sym::ESCAPE => self.act(Hit::Back),
            Ev::Key(k) => {
                if self.line.as_mut().is_some_and(|l| l.key(cx, k)) {
                    self.typed();
                }
            }
            _ => {}
        }
    }

    fn animating(&self) -> bool {
        self.pick.as_ref().is_some_and(|p| p.1.animating())
    }
    fn wakeup(&self) -> Option<Duration> {
        (self.dirty.is_some() || self.wait.is_some()).then_some(Duration::from_millis(250))
    }
    fn poll(&mut self) -> bool {
        let tired = self.wait.is_some_and(|w| w.1.elapsed() > PATIENCE);
        if tired {
            self.listen(None);
        }
        let rested = self.dirty.is_some_and(|d| d.elapsed() > Duration::from_millis(400));
        if rested {
            self.save();
        }
        rested || tired
    }
    fn closing(&mut self) {
        self.listen(None);
        if self.dirty.is_some() {
            self.save();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bind(c: &str, a: &str) -> KeyBind {
        KeyBind { chord: c.into(), action: a.into() }
    }

    #[test]
    fn a_built_in_shortcut_taken_off_stays_off() {
        let mut b = vec![bind("Super+T", "spawn:kitty")];
        assert_eq!(shown(&b).len(), BUILT_IN.len() + 1);
        take_off(&mut b, "Super+Q");
        take_off(&mut b, "Super+T");
        assert_eq!(b, [bind("Super+Q", "none")]);
        assert!(!shown(&b).iter().any(|k| k.chord == "Super+Q") && shown(&b).len() == BUILT_IN.len() - 1);
    }

    #[test]
    fn a_moved_shortcut_leaves_its_old_keys() {
        let mut k = Keys::with(Vec::new(), Vec::new(), Vec::new());
        k.page = Page::Shortcut { was: Some("Super+D".into()), now: bind("Super+D", "launcher") };
        k.heard_chord(Chord::parse("A").unwrap());
        assert!(k.binds.is_empty() && !k.note.is_empty(), "a letter alone is refused");
        k.heard_chord(Chord::parse("Ctrl+Alt+D").unwrap());
        assert_eq!(k.binds, [bind("Super+D", "none"), bind("Ctrl+Alt+D", "launcher")]);
        k.chosen(Asked::Kind, "do:volume");
        assert_eq!(k.binds[1].action, "do:volume 40");
    }

    #[test]
    fn keys_are_put_together_without_pressing_them() {
        let mut k = Keys::with(Vec::new(), Vec::new(), Vec::new());
        k.page = Page::Shortcut { was: None, now: bind("", "launcher") };
        k.chosen(Asked::Key(Wait::Chord), "PageUp");
        assert!(k.binds.is_empty() && !k.note.is_empty());
        k.act(Hit::Mod(1));
        assert_eq!(k.binds, [bind("Ctrl+PageUp", "launcher")]);
        k.page = Page::Remap { was: None, from: None, to: None };
        k.chosen(Asked::Key(Wait::From), "key58");
        k.act(Hit::Mod(1));
        k.chosen(Asked::Key(Wait::To), "key46");
        assert_eq!(k.remap, [Remap::parse("key58", "key29+key46").unwrap()]);
        k.chosen(Asked::Key(Wait::To), "key45");
        k.act(Hit::Mod(1));
        assert_eq!(k.remap, [Remap::parse("key58", "key45").unwrap()]);
    }

    #[test]
    fn a_key_is_turned_into_another_or_several() {
        let mut k = Keys::with(Vec::new(), Vec::new(), Vec::new());
        k.page = Page::Remap { was: None, from: Some(Code::Key(58)), to: None };
        k.wait = Some((Wait::To, Instant::now()));
        let press = |code| RawKey { code, base: 0, mods: [false; 4] };
        k.raw_key(press(29));
        assert!(k.remap.is_empty(), "Ctrl may be the first of several");
        k.raw_key(press(46));
        assert_eq!(k.remap, [Remap::parse("key58", "key29+key46").unwrap()]);
    }
}
