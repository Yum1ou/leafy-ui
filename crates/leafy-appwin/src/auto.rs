//! Automations, after the Shortcuts app of iOS: when something happens, a
//! list of steps runs. What there is to choose comes from the tables of
//! `leafy_core::automation`; the shell carries it out.

use crate::app::{sym, App, Cx, Ev, Ui, BTN_LEFT};
use crate::kit::{self, Browse, Browsed, Hits, Line, Scroll};
use crate::pick::{Picked, Picker};
use crate::ui;
use leafy_core::automation::{time_of, time_text, Arg, Kind, Rule, Step, DO, WHEN};
use leafy_core::config::Config;
use leafy_core::i18n::{self, t};
use leafy_core::layout::Rect;
use leafy_render::Corners;
use leafy_shell::iconfont::glyph;
use leafy_shell::settings::Choice;
use std::time::{Duration, Instant};

const CLOCK: char = '\u{e19a}';
const DAYS: [u32; 7] = [1, 2, 3, 4, 5, 6, 0];
const UP: char = '\u{e08e}';

/// Ready ones to begin with.
const IDEAS: [(&str, &str, char); 6] = [
    ("Evening", "time 22:00 > dnd on ⇒ mode dark ⇒ night on ⇒ volume 20", glyph::MOON_STARS),
    ("Morning", "time 07:00 12345 > dnd off ⇒ mode light ⇒ night off", glyph::SUN),
    ("Save the battery", "below 25 > saver on ⇒ brightness 35 ⇒ notify Battery saver", '\u{e808}'),
    ("Back on the charger", "plug > saver off ⇒ brightness 80", glyph::LIGHTNING),
    ("Quiet when I leave", "locked on > media pause", glyph::LOCK),
    ("Time to focus", "tap Focus > dnd on ⇒ media pause ⇒ pomodoro", '\u{ee40}'),
];

/// One of them, its own words in the user's language.
fn idea(i: usize) -> Option<Rule> {
    let mut r = Rule::parse(IDEAS[i].1)?;
    for s in r.acts.iter_mut().chain([&mut r.when]).filter(|s| matches!(s.kind, "notify" | "tap")) {
        s.arg = t(if s.arg == "Focus" { "Focus" } else { "Battery saver" }).into();
    }
    Some(r)
}

pub(crate) fn icon(step: &Step) -> char {
    match step.kind {
        "time" => CLOCK,
        "app" | "open" => glyph::SQUARES,
        "closed" | "close" => glyph::X,
        "plug" | "unplug" => glyph::LIGHTNING,
        "below" | "above" => glyph::BATTERY_EMPTY,
        "wifi" => glyph::WIFI_HIGH,
        "bt" | "bluetooth" => glyph::BLUETOOTH,
        "music" | "media" => glyph::MUSIC_NOTES,
        "dnd" => glyph::BELL_SLASH,
        "locked" | "lock" => glyph::LOCK,
        "tablet" | "screen" => glyph::DESKTOP,
        "start" => glyph::LEAF,
        "tap" => glyph::PLAY,
        "web" => glyph::GLOBE,
        "notify" => glyph::BELL,
        "mode" => glyph::CIRCLE_HALF,
        "night" => glyph::MOON_STARS,
        "volume" => glyph::SPEAKER_HIGH,
        "brightness" => glyph::SUN,
        "plane" => glyph::AIRPLANE,
        "saver" => '\u{e808}',
        "wallpaper" => glyph::IMAGE,
        "timer" => '\u{ec8e}',
        "pomodoro" => '\u{ee40}',
        "shot" => glyph::CAMERA,
        "macro" => '\u{e3ee}',
        "wait" => glyph::PAUSE,
        "sleep" => glyph::MOON,
        _ => glyph::TERMINAL,
    }
}

pub(crate) fn kind(table: &'static [Kind], step: &Step) -> &'static Kind {
    table.iter().find(|k| k.id == step.kind).unwrap_or(&table[0])
}

/// Ids and names of the installed apps.
pub(crate) fn app_list() -> Vec<(String, String)> {
    let mut index = leafy_shell::apps::AppIndex::new(leafy_shell::apps::default_dirs()).with_builtins();
    index.ensure_scanned();
    index.shown().map(|(_, e)| (e.id.clone(), e.name.clone())).collect()
}

pub(crate) fn app_name(apps: &[(String, String)], id: &str) -> String {
    apps.iter().find(|a| a.0.eq_ignore_ascii_case(id)).map_or(id.to_string(), |a| a.1.clone())
}

/// "Volume 20%", "At 22:00".
pub(crate) fn words(apps: &[(String, String)], table: &'static [Kind], s: &Step) -> String {
    let k = kind(table, s);
    let value = match k.arg {
        Arg::None => return t(k.label).into(),
        Arg::OnOff => t(if s.on() { "On" } else { "Off" }).to_string(),
        Arg::Number(_, unit) => format!("{} {unit}", s.arg),
        Arg::Pick(list) => list.iter().find(|l| l.0 == s.arg).map_or("", |l| t(l.1)).into(),
        Arg::Time => {
            let (at, days) = time_of(&s.arg).unwrap_or_default();
            let on: Vec<&str> = DAYS.iter().filter(|d| days >> **d & 1 == 1).map(|d| i18n::weekday(i18n::current(), *d, true)).collect();
            let when = if days == 127 { t("Every day").to_string() } else { on.join(", ") };
            return format!("{:02}:{:02}  ·  {when}", at / 60, at % 60);
        }
        Arg::App => app_name(apps, &s.arg),
        Arg::File => s.arg.rsplit('/').next().unwrap_or("").into(),
        Arg::Text(hint, _) => if s.arg.is_empty() { t(hint).into() } else { s.arg.clone() },
    };
    format!("{}: {value}", t(k.label))
}

/// What a line of text is for: the trigger or a step.
type Slot = Option<usize>;

#[derive(Clone, Debug, PartialEq)]
enum Hit {
    New,
    Idea(usize),
    Open(usize),
    Switch(usize),
    Back,
    Run,
    Delete,
    /// Choose another trigger or step; its value.
    Kind(Slot),
    Value(Slot),
    Set(Slot, String),
    Day(u32),
    Up(usize),
    Drop(usize),
    Add,
}

enum Choosing {
    Kind(Slot),
    App(Slot),
    Add,
}

pub struct Auto {
    rules: Vec<Rule>,
    /// The one being edited.
    at: Option<usize>,
    lines: Vec<(Slot, Line)>,
    pick: Option<(Choosing, Picker)>,
    browse: Option<(Slot, Browse)>,
    apps: Vec<(String, String)>,
    /// Changed, and when: written once it rests.
    dirty: Option<Instant>,
    note: String,
    hits: Hits<Hit>,
    scroll: Scroll,
    /// Back to the settings it was opened from.
    pub left: bool,
}

impl Auto {
    pub fn new() -> Auto {
        Auto {
            rules: Config::load(&leafy_core::paths::config_file()).map(|c| c.auto.rules).unwrap_or_default(),
            at: None,
            lines: Vec::new(),
            pick: None,
            browse: None,
            apps: app_list(),
            dirty: None,
            note: String::new(),
            hits: Hits::new(),
            scroll: Scroll::default(),
            left: false,
        }
    }

    fn save(&mut self) {
        self.dirty = None;
        let file = leafy_core::paths::config_file();
        // A config that cannot be read must not be replaced by the defaults.
        let saved = Config::load(&file).is_ok_and(|mut c| {
            c.auto.rules = self.rules.clone();
            c.save(&file).is_ok()
        });
        if saved {
            crate::app::session_request("reload");
        } else {
            self.note = t("Could not change the settings").into();
        }
    }

    fn touch(&mut self) {
        self.dirty = Some(Instant::now());
        self.note.clear();
    }

    /// The step a slot stands for.
    fn step(&mut self, s: Slot) -> Option<&mut Step> {
        let r = self.rules.get_mut(self.at?)?;
        match s {
            None => Some(&mut r.when),
            Some(i) => r.acts.get_mut(i),
        }
    }

    /// A line of text for everything that is typed.
    fn fields(&mut self) {
        self.lines.clear();
        let Some(r) = self.at.and_then(|i| self.rules.get(i)) else { return };
        let all = std::iter::once((None, &r.when, WHEN)).chain(r.acts.iter().enumerate().map(|(i, a)| (Some(i), a, DO)));
        for (slot, step, table) in all {
            let (text, hint) = match kind(table, step).arg {
                Arg::Time => (step.arg.split(' ').next().unwrap_or(""), "7:30"),
                Arg::Number(..) => (step.arg.as_str(), "0"),
                Arg::Text(hint, _) => (step.arg.as_str(), hint),
                _ => continue,
            };
            self.lines.push((slot, Line::new(text, hint, '\0')));
        }
    }

    fn open(&mut self, i: usize) {
        (self.at, self.scroll.at) = (Some(i), 0.0);
        self.note.clear();
        self.fields();
    }

    /// What was typed goes into the rule once it makes sense.
    fn typed(&mut self) {
        let Some((slot, text)) = self.lines.iter().find(|l| l.1.focused).map(|l| (l.0, l.1.text().to_string())) else { return };
        let Some(step) = self.step(slot) else { return };
        let arg = match kind(if slot.is_none() { WHEN } else { DO }, step).arg {
            Arg::Time => {
                let days = time_of(&step.arg).map_or(127, |d| d.1);
                match time_of(&text.replace('.', ":")) {
                    Some((at, _)) => time_text((at, days)),
                    None => return,
                }
            }
            Arg::Number(max, _) => match text.parse::<u32>() {
                Ok(n) => n.min(max).to_string(),
                Err(_) => return,
            },
            Arg::Text(_, free) if text.is_empty() && !free => return,
            _ => text,
        };
        if step.arg != arg {
            step.arg = arg;
            self.touch();
        }
    }

    fn name_of(&self, id: &str) -> String {
        app_name(&self.apps, id)
    }

    fn words(&self, table: &'static [Kind], s: &Step) -> String {
        words(&self.apps, table, s)
    }

    fn choose(&mut self, what: Choosing, from: Rect) {
        let choice = |id: &str, label: &str, on: bool| Choice { label: label.into(), id: id.into(), find: id.into(), on, dots: Vec::new() };
        let items: Vec<Choice> = match &what {
            Choosing::App(s) => {
                let now = self.step(*s).map(|x| x.arg.clone()).unwrap_or_default();
                self.apps.iter().map(|(id, name)| choice(id, name, *id == now)).collect()
            }
            Choosing::Add => DO.iter().map(|k| choice(k.id, t(k.label), false)).collect(),
            Choosing::Kind(s) => {
                let now = self.step(*s).map_or("", |x| x.kind);
                if s.is_none() { WHEN } else { DO }.iter().map(|k| choice(k.id, t(k.label), k.id == now)).collect()
            }
        };
        self.pick = Some((what, Picker::new(from, items)));
    }

    fn chosen(&mut self, what: Choosing, id: &str) {
        match what {
            Choosing::App(s) => {
                if let Some(x) = self.step(s) {
                    x.arg = id.into();
                }
            }
            Choosing::Kind(s) => {
                let table = if s.is_none() { WHEN } else { DO };
                if let (Some(x), Some(k)) = (self.step(s), table.iter().find(|k| k.id == id)) {
                    if x.kind != k.id {
                        *x = k.step();
                    }
                }
            }
            Choosing::Add => {
                let rule = self.at.and_then(|i| self.rules.get_mut(i));
                if let (Some(r), Some(k)) = (rule, DO.iter().find(|k| k.id == id)) {
                    r.acts.push(k.step());
                }
            }
        }
        self.fields();
        self.touch();
    }

    fn act(&mut self, h: Hit) {
        let from = self.hits.rect(|x| *x == h).unwrap_or_default();
        match h {
            Hit::New => {
                self.rules.push(Rule { on: true, when: WHEN[0].step(), acts: Vec::new() });
                self.open(self.rules.len() - 1);
                self.touch();
            }
            Hit::Idea(i) => {
                if let Some(r) = idea(i) {
                    self.rules.push(r);
                    self.open(self.rules.len() - 1);
                    self.touch();
                }
            }
            Hit::Open(i) => self.open(i),
            Hit::Switch(i) => {
                if let Some(r) = self.rules.get_mut(i) {
                    r.on = !r.on;
                    self.touch();
                }
            }
            Hit::Back if self.at.is_none() => self.left = true,
            Hit::Back => {
                (self.at, self.scroll.at) = (None, 0.0);
                self.note.clear();
                self.lines.clear();
            }
            Hit::Run => {
                self.save();
                if let Some(i) = self.at {
                    let ran = crate::app::session_request(&format!("auto #{}", i + 1));
                    self.note = t(if ran { "Done" } else { "LeafyUI is not running" }).into();
                }
            }
            Hit::Delete => {
                if let Some(i) = self.at.take().filter(|i| *i < self.rules.len()) {
                    self.rules.remove(i);
                }
                self.lines.clear();
                self.touch();
            }
            Hit::Kind(s) => self.choose(Choosing::Kind(s), from),
            Hit::Add => self.choose(Choosing::Add, from),
            Hit::Value(s) => {
                let file = self.step(s).is_some_and(|x| x.kind == "wallpaper");
                if file {
                    let dir = leafy_core::paths::user_dir("PICTURES", "Pictures");
                    self.browse = Some((s, Browse::open("Wallpaper", &dir, kit::PICTURES.to_vec())));
                } else {
                    self.choose(Choosing::App(s), from);
                }
            }
            Hit::Set(s, v) => {
                if let Some(x) = self.step(s) {
                    x.arg = v;
                }
                self.touch();
            }
            Hit::Day(d) => {
                if let Some(x) = self.step(None) {
                    let (at, days) = time_of(&x.arg).unwrap_or_default();
                    x.arg = time_text((at, days ^ 1 << d));
                }
                self.touch();
            }
            Hit::Up(i) => {
                if let Some(r) = self.at.and_then(|a| self.rules.get_mut(a)).filter(|r| i > 0 && i < r.acts.len()) {
                    r.acts.swap(i, i - 1);
                }
                self.fields();
                self.touch();
            }
            Hit::Drop(i) => {
                if let Some(r) = self.at.and_then(|a| self.rules.get_mut(a)).filter(|r| i < r.acts.len()) {
                    r.acts.remove(i);
                }
                self.fields();
                self.touch();
            }
        }
    }

    // ---- painting

    pub(crate) fn plate(ui: &mut Ui, r: Rect, step: &Step, n: usize) {
        let tint = ui::tint(ui.theme, n);
        ui.scene.push_solid(r, r.h * 0.5, tint);
        let dark = ui.theme.roles.container_lowest;
        let ink = if tint.luminance() > 0.3 { if dark.luminance() < 0.3 { dark } else { ui.theme.roles.on_surface } } else { leafy_core::Color::WHITE };
        ui::icon(ui, r, icon(step), r.h * 0.52 / ui.scale, ink);
    }

    fn paint_list(&mut self, ui: &mut Ui, a: Rect, mut y: f32) -> f32 {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        let n = self.rules.len();
        for i in 0..n {
            let r = Rect::new(a.x, y, a.w, 76.0 * s);
            y += 79.0 * s;
            if r.bottom() < a.y || r.y > a.bottom() {
                continue;
            }
            let rule = self.rules[i].clone();
            let hov = ui.hover_mix(&format!("rule{i}"), r);
            ui::pane(ui.scene, ui.theme, r, ui::row_corners(i, n, 24.0 * s, 6.0 * s), ui.theme.card().mix(c.container_highest, hov));
            self.hits.add_in(r, a, Hit::Open(i));
            let start = ui.scene.cmds.len();
            Self::plate(ui, Rect::new(r.x + 16.0 * s, r.y + 16.0 * s, 44.0 * s, 44.0 * s), &rule.when, i);
            let max = r.w - 160.0 * s;
            let title = ui::fit(ui, &self.words(WHEN, &rule.when), ui::BOLD, 15.0, max);
            ui::label(ui, &title, ui::BOLD, 15.0, r.x + 74.0 * s, r.y + 28.0 * s, c.on_surface, a);
            let steps = rule.acts.iter().map(|x| self.words(DO, x)).collect::<Vec<_>>().join("  →  ");
            let sub = ui::fit(ui, if steps.is_empty() { t("Does nothing yet") } else { &steps }, ui::REGULAR, 13.0, max);
            ui::label(ui, &sub, ui::REGULAR, 13.0, r.x + 74.0 * s, r.y + 50.0 * s, c.on_surface_variant, a);
            if !rule.on {
                ui.scene.fade_from(start, 0.5);
            }
            let sw = Rect::new(r.right() - 16.0 * s - 52.0 * s, r.y + 22.0 * s, 52.0 * s, 32.0 * s);
            let k = ui.fx.mix(&format!("sw{i}"), rule.on as u8 as f32);
            leafy_shell::settings::paint_switch(ui.scene, ui.theme, sw, k, s);
            self.hits.add_in(Rect::new(sw.x - 8.0 * s, r.y, sw.w + 24.0 * s, r.h), a, Hit::Switch(i));
        }
        if n > 0 {
            y += 20.0 * s;
        } else {
            y = crate::video::lines(ui, t("Leafy can do things by itself: at an hour, when an app opens, when the battery runs low."), Rect::new(a.x + 4.0 * s, y, a.w - 8.0 * s, 60.0 * s), 14.0) + 16.0 * s;
        }
        ui::label(ui, t("Ideas"), ui::BOLD, 14.0, a.x + 4.0 * s, y + 8.0 * s, c.primary, a);
        y += 26.0 * s;
        let gap = 8.0 * s;
        let cols = ((a.w + gap) / (230.0 * s)).floor().clamp(1.0, 3.0);
        let w = (a.w - gap * (cols - 1.0)) / cols;
        for (i, (name, _, ch)) in IDEAS.iter().enumerate() {
            let r = Rect::new(a.x + (i as f32 % cols) * (w + gap), y + (i as f32 / cols).floor() * (92.0 * s + gap), w, 92.0 * s);
            let k = ui.press_scale(&format!("idea{i}"), r);
            let hov = ui.hover_mix(&format!("idea{i}"), r);
            let d = ui::scaled(r, k);
            ui::pane(ui.scene, ui.theme, d, Corners::uniform(24.0 * s), ui.theme.card().mix(c.container_highest, hov));
            let tint = ui::tint(ui.theme, i + 1);
            ui::icon(ui, Rect::new(d.x + 14.0 * s, d.y + 12.0 * s, 26.0 * s, 26.0 * s), *ch, 22.0, tint);
            let name = ui::fit(ui, t(name), ui::BOLD, 14.0, w - 62.0 * s);
            ui::label(ui, &name, ui::BOLD, 14.0, d.x + 48.0 * s, d.y + 25.0 * s, c.on_surface, a);
            let about = idea(i).map(|r| self.words(WHEN, &r.when)).unwrap_or_default();
            for (k, l) in leafy_shell::notify::wrap_lines(ui.text, &about, ui::REGULAR, 12.0 * s, w - 28.0 * s, 2).iter().enumerate() {
                ui::label(ui, l, ui::REGULAR, 12.0, d.x + 14.0 * s, d.y + (54.0 + 17.0 * k as f32) * s, c.on_surface_variant, a);
            }
            self.hits.add_in(r, a, Hit::Idea(i));
        }
        y + (IDEAS.len() as f32 / cols).ceil() * (92.0 * s + gap)
    }

    /// A trigger or a step with what can be set about it. Returns its height.
    fn card(&mut self, ui: &mut Ui, a: Rect, y: f32, slot: Slot, corners: Corners) -> f32 {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        let table = if slot.is_none() { WHEN } else { DO };
        let Some(step) = self.step(slot).cloned() else { return 0.0 };
        let arg = kind(table, &step).arg;
        let more = match arg {
            Arg::None => 0.0,
            Arg::Time => 98.0,
            _ => 54.0,
        } * s;
        let r = Rect::new(a.x, y, a.w, 64.0 * s + more);
        ui::pane(ui.scene, ui.theme, r, corners, ui.theme.card());
        let n = slot.map_or(0, |i| i + 1);
        Self::plate(ui, Rect::new(r.x + 14.0 * s, y + 12.0 * s, 40.0 * s, 40.0 * s), &step, n);
        // The name is what changes it.
        let mut right = r.right() - 12.0 * s;
        if let Some(i) = slot {
            for (ch, hit, can) in [(ui::glyph::TRASH, Hit::Drop(i), true), (UP, Hit::Up(i), i > 0)] {
                let b = Rect::new(right - 38.0 * s, y + 13.0 * s, 38.0 * s, 38.0 * s);
                let at = ui.scene.cmds.len();
                ui::icon_button(ui, &format!("{hit:?}"), b, ch, false, can);
                if can {
                    self.hits.add_in(b, a, hit);
                } else {
                    ui.scene.fade_from(at, 0.35);
                }
                right = b.x - 5.0 * s;
            }
        }
        let label = ui::fit(ui, t(kind(table, &step).label), ui::BOLD, 15.0, right - r.x - 110.0 * s);
        let b = Rect::new(r.x + 62.0 * s, y + 13.0 * s, kit::text_width(ui, &label, ui::BOLD, 15.0) + 46.0 * s, 38.0 * s);
        let id = format!("kind{slot:?}");
        let (hov, k) = (ui.hover_mix(&id, b), ui.press_scale(&id, b));
        let d = ui::scaled(b, k);
        ui::pane(ui.scene, ui.theme, d, Corners::uniform(d.h * 0.5), ui.theme.control().mix(c.container_highest, hov));
        ui::label(ui, &label, ui::BOLD, 15.0, d.x + 14.0 * s, d.y + d.h * 0.5, c.on_surface, a);
        ui::icon(ui, Rect::new(d.right() - 32.0 * s, d.y, 26.0 * s, d.h), glyph::CARET_DOWN, 14.0, c.on_surface_variant);
        self.hits.add_in(b, a, Hit::Kind(slot));

        let (x, y2, w) = (r.x + 62.0 * s, y + 60.0 * s, r.w - 76.0 * s);
        let chips = |me: &mut Self, ui: &mut Ui, list: &[(&str, &str)]| {
            let mut x = x;
            for (v, name) in list {
                let r = kit::chip(ui, &format!("{id}{v}"), x, y2 + 6.0 * s, t(name), step.arg == *v);
                me.hits.add_in(r, a, Hit::Set(slot, v.to_string()));
                x = r.right() + 6.0 * s;
            }
        };
        match arg {
            Arg::None => {}
            Arg::OnOff => chips(self, ui, &[("on", "On"), ("off", "Off")]),
            Arg::Pick(list) => chips(self, ui, list),
            Arg::App | Arg::File => {
                let name = if arg == Arg::App { self.name_of(&step.arg) } else { step.arg.rsplit('/').next().filter(|f| !f.is_empty()).unwrap_or(t("Choose a file")).to_string() };
                let name = ui::fit(ui, &name, ui::BOLD, 13.0, w - 30.0 * s);
                let r = kit::chip(ui, &format!("{id}v"), x, y2 + 6.0 * s, &name, false);
                self.hits.add_in(r, a, Hit::Value(slot));
            }
            Arg::Number(..) | Arg::Time | Arg::Text(..) => {
                let r = Rect::new(x, y2, if matches!(arg, Arg::Text(..)) { w } else { 130.0 * s }, 42.0 * s);
                if let Some((_, l)) = self.lines.iter_mut().find(|l| l.0 == slot) {
                    l.paint(ui, &format!("{id}t"), r);
                }
                if let Arg::Number(_, unit) = arg {
                    let uw = kit::text_width(ui, unit, ui::REGULAR, 12.0);
                    ui::label(ui, unit, ui::REGULAR, 12.0, r.right() - uw - 14.0 * s, r.y + r.h * 0.5, c.on_surface_variant, a);
                }
                if arg == Arg::Time {
                    let days = time_of(&step.arg).map_or(127, |d| d.1);
                    let mut x = x;
                    for d in DAYS {
                        let r = kit::chip(ui, &format!("day{d}"), x, y2 + 52.0 * s, i18n::weekday(i18n::current(), d, true), days >> d & 1 == 1);
                        self.hits.add_in(r, a, Hit::Day(d));
                        x = r.right() + 5.0 * s;
                    }
                }
            }
        }
        r.h
    }

    fn paint_edit(&mut self, ui: &mut Ui, a: Rect, mut y: f32, i: usize) -> f32 {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        let head = |ui: &mut Ui, y: &mut f32, text: &str| {
            ui::label(ui, text, ui::BOLD, 14.0, a.x + 4.0 * s, *y + 8.0 * s, c.primary, a);
            *y += 26.0 * s;
        };
        head(ui, &mut y, t("When"));
        y += self.card(ui, a, y, None, Corners::uniform(24.0 * s)) + 18.0 * s;
        head(ui, &mut y, t("Do"));
        let n = self.rules[i].acts.len();
        for k in 0..n {
            y += self.card(ui, a, y, Some(k), ui::row_corners(k, n, 24.0 * s, 6.0 * s)) + 3.0 * s;
        }
        let add = Rect::new(a.x, y + 5.0 * s, a.w, 46.0 * s);
        ui::pill_button(ui, "add", add, Some(glyph::PLUS), t("Add a step"), n == 0);
        self.hits.add_in(add, a, Hit::Add);
        y = add.bottom() + 14.0 * s;
        if let Some(name) = (self.rules[i].when.kind == "tap").then(|| self.rules[i].when.arg.clone()) {
            let text = format!("{} leafyctl auto {name}", t("From a shortcut or a script:"));
            y = crate::video::lines(ui, &text, Rect::new(a.x + 4.0 * s, y, a.w - 8.0 * s, 60.0 * s), 13.0) + 8.0 * s;
        }
        y
    }
}

impl App for Auto {
    fn app_id(&self) -> &'static str {
        "leafy-auto"
    }
    fn title(&self) -> String {
        t("Automations").into()
    }
    fn size(&self) -> (u32, u32) {
        (720, 700)
    }

    fn paint(&mut self, ui: &mut Ui, area: Rect) {
        self.hits.clear();
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        let pad = 16.0 * s;
        let (x, w, h) = (area.x + pad, area.w - 2.0 * pad, 44.0 * s);
        // The bar over the page: back and what can be done, or a new one.
        let buttons = |me: &mut Self, ui: &mut Ui, mut right: f32, list: Vec<(&str, char, Hit, bool)>| {
            for (label, ch, hit, filled) in list {
                let bw = kit::text_width(ui, label, ui::BOLD, 14.0) + 58.0 * s;
                let r = Rect::new(right - bw, area.y + pad, bw, h);
                ui::pill_button(ui, &format!("top{hit:?}"), r, Some(ch), label, filled);
                me.hits.add(r, hit);
                right = r.x - 8.0 * s;
            }
            right
        };
        let b = Rect::new(x, area.y + pad, h, h);
        ui::icon_button(ui, "back", b, glyph::ARROW_LEFT, false, true);
        self.hits.add(b, Hit::Back);
        let title = if self.at.is_some() {
            let right = buttons(self, ui, x + w, vec![(t("Run now"), glyph::PLAY, Hit::Run, true), (t("Delete"), ui::glyph::TRASH, Hit::Delete, false)]);
            (b.right() + 12.0 * s, right, if self.note.is_empty() { t("Automation").to_string() } else { self.note.clone() })
        } else {
            let right = buttons(self, ui, x + w, vec![(t("New automation"), glyph::PLUS, Hit::New, true)]);
            (b.right() + 12.0 * s, right, if self.note.is_empty() { t("Automations").to_string() } else { self.note.clone() })
        };
        let text = ui::fit(ui, &title.2, ui::BOLD, 18.0, title.1 - title.0 - 8.0 * s);
        ui::label(ui, &text, ui::BOLD, 18.0, title.0, area.y + pad + h * 0.5, c.on_surface, area);

        let a = Rect::new(x, area.y + pad + h + 14.0 * s, w, area.h - pad - h - 14.0 * s);
        let start = ui.scene.cmds.len();
        let top = a.y - self.scroll.at;
        let y = match self.at.filter(|i| *i < self.rules.len()) {
            Some(i) => self.paint_edit(ui, a, top, i),
            None => self.paint_list(ui, a, top),
        };
        ui::clip_page(ui, start, a);
        self.scroll.fit(a, y + pad - top);
        self.scroll.bar(ui);
        if let Some((_, p)) = self.pick.as_mut() {
            p.paint(ui, area);
        }
        if let Some((_, b)) = self.browse.as_mut() {
            b.paint(ui, area);
        }
    }

    fn event(&mut self, cx: &mut Cx, area: Rect, ev: &Ev) {
        cx.redraw();
        if let Some((slot, b)) = self.browse.as_mut() {
            let slot = *slot;
            match b.event(cx, ev) {
                Browsed::No => {}
                Browsed::Cancel => self.browse = None,
                Browsed::Path(p) => {
                    self.browse = None;
                    self.act(Hit::Set(slot, p.display().to_string()));
                }
            }
            return;
        }
        if let Some((_, p)) = self.pick.as_mut() {
            match p.event(cx, area, ev) {
                Picked::No => {}
                Picked::Close => self.pick = None,
                Picked::Choice(c) => {
                    if let Some((what, _)) = self.pick.take() {
                        self.chosen(what, &c.id);
                    }
                }
            }
            return;
        }
        if self.scroll.event(cx, ev) {
            return;
        }
        match ev {
            Ev::Down { x, y, button } if *button == BTN_LEFT => {
                for (_, l) in &mut self.lines {
                    l.press(cx, *x, *y);
                }
            }
            Ev::Up { x, y, .. } if !self.scroll.dragged() => {
                if let Some(h) = self.hits.at(*x, *y) {
                    self.act(h);
                }
            }
            Ev::Key(k) if k.sym == sym::ESCAPE => self.act(Hit::Back),
            Ev::Key(k) => {
                let mut took = false;
                for (_, l) in &mut self.lines {
                    took |= l.key(cx, k);
                }
                if took {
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
        self.dirty.map(|_| Duration::from_millis(250))
    }
    fn poll(&mut self) -> bool {
        let rested = self.dirty.is_some_and(|d| d.elapsed() > Duration::from_millis(500));
        if rested {
            self.save();
        }
        rested
    }
    fn closing(&mut self) {
        if self.dirty.is_some() {
            self.save();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ideas_are_real_automations() {
        for (name, line, _) in IDEAS {
            let r = Rule::parse(line).unwrap();
            assert_eq!(r.to_string(), line, "{name}");
            assert!(r.acts.iter().all(|a| a.kind != "run"), "{name}");
        }
        // Every kind has a picture of its own; only commands show a terminal.
        assert!(WHEN.iter().chain(DO).all(|k| k.id == "run" || icon(&k.step()) != glyph::TERMINAL));
    }
}
