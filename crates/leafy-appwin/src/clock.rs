//! The Clock app: alarms, timers, pomodoro, a stopwatch and other cities.
//! It only changes `leafy_core::clock`'s file; the shell rings.

use crate::app::{sym, App, Cx, Ev, Ui, BTN_LEFT};
use crate::kit::{self, Hits, Line, Scroll};
use crate::ui::{self, glyph};
use leafy_core::clock::{self, digits, Alarm, Clock, Phase, What};
use leafy_core::i18n::{self, t};
use leafy_core::layout::Rect;
use leafy_render::Corners;
use std::time::{Duration, Instant};

const TIMER: char = '\u{e492}';
const ALARM: char = '\u{e006}';
const COFFEE: char = '\u{e1c2}';
const HOURGLASS: char = '\u{e2b2}';
const GLOBE: char = '\u{e288}';

pub const TABS: [&str; 5] = ["alarm", "timer", "pomodoro", "stopwatch", "world"];
const QUICK: [u32; 6] = [1, 3, 5, 10, 25, 60];
/// Monday first.
const DAYS: [u32; 7] = [1, 2, 3, 4, 5, 6, 0];

#[derive(Clone, Debug, PartialEq)]
enum Hit {
    Tab(usize),
    AddAlarm,
    Alarm(usize),
    DropAlarm(usize),
    Day(usize, u32),
    Quick(u32),
    StartTimer,
    Hold(usize),
    Again(usize),
    DropTimer(usize),
    Pomo,
    Skip,
    StopPomo,
    Plan(usize, i32),
    Watch,
    Lap,
    Reset,
    Zone(String),
    DropZone(usize),
}

pub struct ClockWin {
    tab: usize,
    c: Clock,
    seen: Option<std::time::SystemTime>,
    /// Alarm's time and name; the timer's h, min, s and name; a city.
    fields: Vec<Line>,
    zones: Vec<String>,
    /// Offsets of the chosen cities from UTC, in minutes.
    offsets: Vec<Option<i32>>,
    asked: Option<Instant>,
    hits: Hits<Hit>,
    scroll: Scroll,
}

fn stamp() -> Option<std::time::SystemTime> {
    std::fs::metadata(clock::file()).and_then(|m| m.modified()).ok()
}

/// What `date` says a zone's offset is now ("+0530").
fn offset(zone: &str) -> Option<i32> {
    let out = std::process::Command::new("date").arg("+%z").env("TZ", zone).output().ok()?;
    let s = String::from_utf8(out.stdout).ok()?;
    let n: i32 = s.trim().parse().ok()?;
    Some(n / 100 * 60 + n % 100)
}

fn city(zone: &str) -> String {
    zone.rsplit('/').next().unwrap_or(zone).replace('_', " ")
}

/// "7", "7:30", "730", "07.30": a minute of the day.
fn minute_of(s: &str) -> Option<u16> {
    let s = s.trim();
    let (h, m) = match s.split_once([':', '.', ' ']) {
        Some((h, m)) => (h.parse::<u16>().ok()?, m.trim().parse::<u16>().ok()?),
        None if s.len() > 2 && s.is_ascii() => (s[..s.len() - 2].parse().ok()?, s[s.len() - 2..].parse().ok()?),
        None => (s.parse().ok()?, 0),
    };
    (h < 24 && m < 60).then_some(h * 60 + m)
}

impl ClockWin {
    pub fn new(tab: Option<&str>) -> ClockWin {
        let line = |v: &str, hint: &str| Line::new(v, hint, '\0');
        let c = Clock::load();
        let first = match c.shown(clock::now_ms()).map(|s| s.what) {
            Some(What::Timer) => 1,
            Some(What::Pomodoro(_)) => 2,
            Some(What::Watch) => 3,
            None => 0,
        };
        let mut w = ClockWin {
            tab: tab.and_then(|t| TABS.iter().position(|x| *x == t)).unwrap_or(first),
            c,
            seen: stamp(),
            fields: vec![line("", "7:30"), line("", "Name"), line("0", "h"), line("5", "min"), line("0", "s"), line("", "Name"), Line::new("", "Add a city", glyph::MAGNIFYING_GLASS)],
            zones: Vec::new(),
            offsets: Vec::new(),
            asked: None,
            hits: Hits::new(),
            scroll: Scroll::default(),
        };
        w.look_up();
        w
    }

    fn look_up(&mut self) {
        self.offsets = self.c.zones.iter().map(|z| offset(z)).collect();
        self.asked = Some(Instant::now());
    }

    fn edit(&mut self, f: impl FnOnce(&mut Clock)) {
        self.c = Clock::edit(f);
        self.seen = stamp();
    }

    /// Fields on this tab.
    fn shown(&self) -> &'static [usize] {
        match self.tab {
            0 => &[0, 1],
            1 => &[2, 3, 4, 5],
            4 => &[6],
            _ => &[],
        }
    }

    fn act(&mut self, h: Hit) {
        let now = clock::now_ms();
        match h {
            Hit::Tab(i) => (self.tab, self.scroll.at) = (i, 0.0),
            Hit::AddAlarm => {
                let Some(minute) = minute_of(self.fields[0].text()) else {
                    self.fields[0].focused = true;
                    return;
                };
                let name = self.fields[1].text().to_string();
                self.edit(|c| {
                    c.alarms.push(Alarm { minute, days: 0, on: true, name });
                    c.alarms.sort_by_key(|a| a.minute);
                });
                self.fields[0].edit.set("");
                self.fields[1].edit.set("");
            }
            Hit::Alarm(i) => self.edit(|c| c.alarms.get_mut(i).into_iter().for_each(|a| a.on = !a.on)),
            Hit::DropAlarm(i) => self.edit(|c| if i < c.alarms.len() { drop(c.alarms.remove(i)) }),
            Hit::Day(i, d) => self.edit(|c| c.alarms.get_mut(i).into_iter().for_each(|a| (a.days, a.on) = (a.days ^ 1 << d, true))),
            Hit::Quick(m) => self.edit(|c| c.start_timer(m * 60, "", now)),
            Hit::StartTimer => {
                let n = |i: usize| self.fields[i].text().parse::<u32>().unwrap_or(0).min(9999);
                let secs = n(2) * 3600 + n(3) * 60 + n(4);
                let name = self.fields[5].text().to_string();
                if secs > 0 {
                    self.edit(|c| c.start_timer(secs, &name, now));
                }
            }
            Hit::Hold(i) => self.edit(|c| c.timers.get_mut(i).into_iter().for_each(|x| x.run = x.run.toggled(now))),
            Hit::Again(i) => self.edit(|c| c.timers.get_mut(i).into_iter().for_each(|x| x.run = clock::Run::Until(now + x.total))),
            Hit::DropTimer(i) => self.edit(|c| if i < c.timers.len() { drop(c.timers.remove(i)) }),
            Hit::Pomo => self.edit(|c| match c.pomo {
                Some((p, run)) => c.pomo = Some((p, run.toggled(now))),
                None => c.start_pomodoro(now),
            }),
            Hit::Skip => self.edit(|c| {
                c.next_phase(now);
            }),
            Hit::StopPomo => self.edit(|c| (c.pomo, c.rounds) = (None, 0)),
            Hit::Plan(i, by) => self.edit(|c| {
                let step = if i == 0 || i == 2 { 5 } else { 1 };
                c.plan[i] = (c.plan[i] as i32 + by * step).clamp(step, if i == 3 { 12 } else { 180 }) as u32;
            }),
            Hit::Watch => self.edit(|c| c.toggle_watch(now)),
            Hit::Lap => self.edit(|c| c.laps.push(c.watch(now))),
            Hit::Reset => self.edit(|c| (c.since, c.kept, c.laps) = (None, 0, Vec::new())),
            Hit::Zone(z) => {
                self.edit(|c| c.zones.push(z));
                self.fields[6].edit.set("");
                self.look_up();
            }
            Hit::DropZone(i) => {
                self.edit(|c| if i < c.zones.len() { drop(c.zones.remove(i)) });
                self.look_up();
            }
        }
    }

    /// Cities whose name has what was typed.
    fn found(&mut self) -> Vec<String> {
        let q = self.fields[6].text().to_lowercase().replace(' ', "_");
        if q.chars().count() < 2 {
            return Vec::new();
        }
        if self.zones.is_empty() {
            let text = ["tzdata.zi", "zone1970.tab", "zone.tab"].iter().find_map(|f| std::fs::read_to_string(format!("/usr/share/zoneinfo/{f}")).ok()).unwrap_or_default();
            // "Z Europe/Warsaw …", "L Europe/Berlin Europe/Oslo", or tab columns.
            let mut all: Vec<String> = text
                .lines()
                .filter(|l| !l.starts_with('#'))
                .filter_map(|l| match l.split(' ').next() {
                    Some("Z") => l.split(' ').nth(1),
                    Some("L") => l.split(' ').nth(2),
                    _ => l.split('\t').nth(2),
                })
                .filter(|z| z.contains('/') && !z.starts_with("Etc/"))
                .map(str::to_string)
                .collect();
            all.sort();
            all.dedup();
            self.zones = all;
        }
        self.zones.iter().filter(|z| z.to_lowercase().contains(&q) && !self.c.zones.contains(z)).take(8).cloned().collect()
    }
}

/// Large digits in the middle of a card, with how much is left as a bar.
fn dial(ui: &mut Ui, a: Rect, y: f32, text: &str, over: &str, part: f32) -> f32 {
    let s = ui.scale;
    let c = ui.theme.roles.clone();
    let r = Rect::new(a.x, y, a.w, 176.0 * s);
    ui::pane(ui.scene, ui.theme, r, Corners::uniform(28.0 * s), ui.theme.card());
    ui::label_centered(ui, over, ui::REGULAR, 14.0, Rect::new(r.x, r.y + 14.0 * s, r.w, 24.0 * s), c.on_surface_variant);
    ui::label_centered(ui, text, ui::BOLD, 64.0, Rect::new(r.x, r.y + 38.0 * s, r.w, 92.0 * s), c.primary);
    let track = Rect::new(r.x + 28.0 * s, r.bottom() - 32.0 * s, r.w - 56.0 * s, 10.0 * s);
    kit::bar(ui, track, part, c.primary);
    r.bottom() + 12.0 * s
}

impl App for ClockWin {
    fn app_id(&self) -> &'static str {
        "leafy-clock"
    }
    fn title(&self) -> String {
        t("Clock").into()
    }
    fn size(&self) -> (u32, u32) {
        (560, 660)
    }

    fn paint(&mut self, ui: &mut Ui, mut area: Rect) {
        self.hits.clear();
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        let now = clock::now_ms();
        let pad = 16.0 * s;
        let names = [(t("Alarms"), ALARM), (t("Timer"), HOURGLASS), (t("Pomodoro"), COFFEE), (t("Stopwatch"), TIMER), (t("World"), GLOBE)];
        for (i, r) in ui::nav_bar(ui, &mut area, &names, self.tab).into_iter().enumerate() {
            self.hits.add(r, Hit::Tab(i));
        }
        let a = Rect::new(area.x + pad, area.y + pad, area.w - 2.0 * pad, area.h - pad);
        let start = ui.scene.cmds.len();
        let mut y = a.y - self.scroll.at;
        let gap = 8.0 * s;
        let wide = |ui: &mut Ui, hits: &mut Hits<Hit>, y: f32, buttons: &[(&str, char, bool, Hit)]| {
            let w = (a.w - gap * (buttons.len() as f32 - 1.0)) / buttons.len() as f32;
            for (i, (text, ch, main, hit)) in buttons.iter().enumerate() {
                let r = Rect::new(a.x + i as f32 * (w + gap), y, w, 50.0 * s);
                ui::pill_button(ui, &format!("{hit:?}"), r, Some(*ch), t(text), *main);
                hits.add_in(r, a, hit.clone());
            }
            y + 62.0 * s
        };
        // A row of a list: big text, small text under it, buttons at its end.
        let row = |ui: &mut Ui, hits: &mut Hits<Hit>, y: f32, h: f32, at: (usize, usize), big: &str, small: &str, lit: bool, buttons: &[(char, bool, Hit)]| {
            let r = Rect::new(a.x, y, a.w, h);
            ui::pane(ui.scene, ui.theme, r, ui::row_corners(at.0, at.1, 22.0 * s, 6.0 * s), ui.theme.card());
            let mut right = r.right() - 12.0 * s;
            for (ch, on, hit) in buttons.iter().rev() {
                let b = Rect::new(right - 40.0 * s, r.y + 13.0 * s, 40.0 * s, 40.0 * s);
                ui::icon_button(ui, &format!("{hit:?}"), b, *ch, *on, true);
                hits.add_in(b, a, hit.clone());
                right = b.x - 6.0 * s;
            }
            let fg = if lit { c.on_surface } else { c.on_surface_variant };
            let mid = r.y + if small.is_empty() { 33.0 } else { 25.0 } * s;
            ui::label(ui, big, ui::BOLD, 24.0, r.x + 20.0 * s, mid, fg, a);
            let small = ui::fit(ui, small, ui::REGULAR, 13.0, right - r.x - 28.0 * s);
            ui::label(ui, &small, ui::REGULAR, 13.0, r.x + 20.0 * s, r.y + 48.0 * s, c.on_surface_variant, a);
        };
        match self.tab {
            0 => {
                let bw = kit::text_width(ui, t("Add"), ui::BOLD, 14.0) + 40.0 * s;
                self.fields[0].paint(ui, "at", Rect::new(a.x, y, 110.0 * s, 44.0 * s));
                self.fields[1].paint(ui, "name", Rect::new(a.x + 110.0 * s + gap, y, a.w - 110.0 * s - bw - 2.0 * gap, 44.0 * s));
                let b = Rect::new(a.right() - bw, y, bw, 44.0 * s);
                ui::pill_button(ui, "add", b, None, t("Add"), true);
                self.hits.add_in(b, a, Hit::AddAlarm);
                y += 58.0 * s;
                let n = self.c.alarms.len();
                for (i, al) in self.c.alarms.iter().enumerate() {
                    let h = 104.0 * s;
                    let when = if al.days == 0 { t("Once") } else if al.days == 127 { t("Every day") } else { "" };
                    let small = [al.name.as_str(), when].iter().filter(|v| !v.is_empty()).copied().collect::<Vec<_>>().join("  ·  ");
                    row(ui, &mut self.hits, y, h, (i, n), &format!("{:02}:{:02}", al.minute / 60, al.minute % 60), &small, al.on, &[(glyph::TRASH, false, Hit::DropAlarm(i)), (ALARM, al.on, Hit::Alarm(i))]);
                    let mut x = a.x + 16.0 * s;
                    for d in DAYS {
                        let name = i18n::weekday(i18n::current(), d, true);
                        let r = kit::chip(ui, &format!("day{i}:{d}"), x, y + 64.0 * s, name, al.days >> d & 1 == 1);
                        self.hits.add_in(r, a, Hit::Day(i, d));
                        x = r.right() + 5.0 * s;
                    }
                    y += h + 3.0 * s;
                }
                if n == 0 {
                    ui::label(ui, t("No alarms yet"), ui::REGULAR, 14.0, a.x + 4.0 * s, y + 10.0 * s, c.on_surface_variant, a);
                    y += 26.0 * s;
                }
                y = crate::video::lines(ui, t("Alarms ring in the LeafyUI session while the computer is awake."), Rect::new(a.x + 4.0 * s, y + 10.0 * s, a.w - 8.0 * s, 60.0 * s), 13.0);
            }
            1 => {
                y = kit::chips(ui, &mut self.hits, "quick", a, y, t("Start at once"), &QUICK.map(|m| format!("{m} min")).iter().map(String::as_str).collect::<Vec<_>>(), None, |i| Hit::Quick(QUICK[i]));
                // Hours, minutes and seconds are one field in three parts.
                let join = 3.0 * s;
                let w = (a.w - 3.0 * gap) / 5.0;
                for (k, unit) in ["h", "min", "s"].iter().enumerate() {
                    let r = Rect::new(a.x + k as f32 * (w + join), y, w, 44.0 * s);
                    self.fields[2 + k].paint_joined(ui, &format!("f{k}"), r, k == 0, k == 2);
                    let uw = kit::text_width(ui, unit, ui::REGULAR, 12.0);
                    ui::label(ui, unit, ui::REGULAR, 12.0, r.right() - uw - 14.0 * s, r.y + r.h * 0.5, c.on_surface_variant, a);
                }
                let x = a.x + 3.0 * w + 2.0 * join + gap;
                self.fields[5].paint(ui, "tname", Rect::new(x, y, a.right() - x, 44.0 * s));
                y = wide(ui, &mut self.hits, y + 54.0 * s, &[("Start", glyph::PLAY, true, Hit::StartTimer)]);
                let n = self.c.timers.len();
                for (i, x) in self.c.timers.iter().enumerate() {
                    let left = x.run.left(now);
                    let of = digits((x.total / 1000) as u32);
                    let small = if x.name.is_empty() { of } else { format!("{}  ·  {of}", x.name) };
                    row(ui, &mut self.hits, y, 78.0 * s, (i, n), &digits(((left + 999) / 1000) as u32), &small, !x.run.paused(), &[(if x.run.paused() { glyph::PLAY } else { glyph::PAUSE }, !x.run.paused(), Hit::Hold(i)), (glyph::ROTATE, false, Hit::Again(i)), (glyph::TRASH, false, Hit::DropTimer(i))]);
                    kit::bar(ui, Rect::new(a.x + 20.0 * s, y + 66.0 * s, a.w - 40.0 * s, 4.0 * s), left as f32 / x.total as f32, c.primary);
                    y += 81.0 * s;
                }
            }
            2 => {
                let (phase, left, paused) = self.c.pomo.map_or((Phase::Work, self.c.length(Phase::Work), true), |(p, r)| (p, r.left(now), r.paused()));
                let round = format!("{}  ·  {} {}", t(phase.label()), t("round"), self.c.rounds + (phase == Phase::Work) as u32);
                y = dial(ui, a, y, &digits(((left + 999) / 1000) as u32), &round, left as f32 / self.c.length(phase) as f32);
                let go = (if paused { "Start" } else { "Pause" }, if paused { glyph::PLAY } else { glyph::PAUSE }, true, Hit::Pomo);
                y = if self.c.pomo.is_some() {
                    wide(ui, &mut self.hits, y, &[go, ("Skip", glyph::SKIP_FORWARD, false, Hit::Skip), ("Stop", '\u{e46c}', false, Hit::StopPomo)])
                } else {
                    wide(ui, &mut self.hits, y, &[go])
                };
                for (i, name) in ["Work", "Break", "Long break", "Rounds before the long break"].iter().enumerate() {
                    let r = Rect::new(a.x, y, a.w, 54.0 * s);
                    ui::pane(ui.scene, ui.theme, r, ui::row_corners(i, 4, 22.0 * s, 6.0 * s), ui.theme.card());
                    let mid = r.y + r.h * 0.5;
                    ui::label(ui, t(name), ui::REGULAR, 15.0, r.x + 20.0 * s, mid, c.on_surface, a);
                    let more = Rect::new(r.right() - 48.0 * s, r.y + 8.0 * s, 38.0 * s, 38.0 * s);
                    let less = Rect::new(more.x - 118.0 * s, more.y, more.w, more.h);
                    let v = if i == 3 { self.c.plan[i].to_string() } else { format!("{} min", self.c.plan[i]) };
                    ui::label_centered(ui, &v, ui::BOLD, 14.0, Rect::new(less.right(), r.y, more.x - less.right(), r.h), c.on_surface);
                    for (b, ch, by) in [(less, glyph::MINUS, -1), (more, glyph::PLUS, 1)] {
                        ui::icon_button(ui, &format!("plan{i}{by}"), b, ch, false, true);
                        self.hits.add_in(b, a, Hit::Plan(i, by));
                    }
                    y += 57.0 * s;
                }
            }
            3 => {
                let ms = self.c.watch(now);
                let on = self.c.since.is_some();
                y = dial(ui, a, y, &format!("{}.{}", digits((ms / 1000) as u32), ms / 100 % 10), t(if on { "Running" } else { "Stopwatch" }), (ms % 60_000) as f32 / 60_000.0);
                let go = (if on { "Pause" } else { "Start" }, if on { glyph::PAUSE } else { glyph::PLAY }, true, Hit::Watch);
                y = if on {
                    wide(ui, &mut self.hits, y, &[go, ("Lap", glyph::FLAG, false, Hit::Lap)])
                } else if ms > 0 {
                    wide(ui, &mut self.hits, y, &[go, ("Reset", glyph::ROTATE, false, Hit::Reset)])
                } else {
                    wide(ui, &mut self.hits, y, &[go])
                };
                let n = self.c.laps.len();
                let tell = |ms: i64| format!("{}.{:02}", digits((ms / 1000) as u32), ms / 10 % 100);
                for (k, i) in (0..n).rev().enumerate() {
                    let before = if i > 0 { self.c.laps[i - 1] } else { 0 };
                    let r = Rect::new(a.x, y, a.w, 46.0 * s);
                    ui::pane(ui.scene, ui.theme, r, ui::row_corners(k, n, 22.0 * s, 6.0 * s), ui.theme.card());
                    let mid = r.y + r.h * 0.5;
                    ui::label(ui, &format!("{}", i + 1), ui::REGULAR, 14.0, r.x + 20.0 * s, mid, c.on_surface_variant, a);
                    ui::label(ui, &tell(self.c.laps[i] - before), ui::BOLD, 15.0, r.x + 64.0 * s, mid, c.on_surface, a);
                    let all = tell(self.c.laps[i]);
                    let w = kit::text_width(ui, &all, ui::REGULAR, 14.0);
                    ui::label(ui, &all, ui::REGULAR, 14.0, r.right() - w - 20.0 * s, mid, c.on_surface_variant, a);
                    y += 49.0 * s;
                }
            }
            _ => {
                self.fields[6].paint(ui, "city", Rect::new(a.x, y, a.w, 44.0 * s));
                y += 54.0 * s;
                let found = self.found();
                if !found.is_empty() {
                    y = kit::chips(ui, &mut self.hits, "zone", a, y, "", &found.iter().map(|z| city(z)).collect::<Vec<_>>().iter().map(String::as_str).collect::<Vec<_>>(), None, |i| Hit::Zone(found[i].clone()));
                }
                let n = self.c.zones.len();
                let here = leafy_shell::datetime::DateTime::now().utc_offset / 60;
                for (i, z) in self.c.zones.iter().enumerate() {
                    let off = self.offsets.get(i).copied().flatten();
                    let time = off.map_or("–:–".into(), |o| {
                        let m = (now / 60_000 + o as i64).rem_euclid(1440);
                        format!("{:02}:{:02}", m / 60, m % 60)
                    });
                    let than = off.map_or(String::new(), |o| {
                        let d = o - here;
                        let m = if d % 60 == 0 { String::new() } else { format!(":{:02}", d.abs() % 60) };
                        if d == 0 { t("Same time as here").into() } else { format!("{}{}{m} h", if d > 0 { "+" } else { "−" }, d.abs() / 60) }
                    });
                    row(ui, &mut self.hits, y, 66.0 * s, (i, n), &time, &format!("{}  ·  {than}", city(z)), true, &[(glyph::TRASH, false, Hit::DropZone(i))]);
                    y += 69.0 * s;
                }
            }
        }
        let height = y + self.scroll.at - a.y;
        ui::clip_page(ui, start, a);
        self.scroll.fit(a, height);
        self.scroll.bar(ui);
    }

    fn event(&mut self, cx: &mut Cx, _area: Rect, ev: &Ev) {
        if self.scroll.event(cx, ev) {
            return;
        }
        let shown = self.shown();
        match ev {
            Ev::Down { x, y, button } if *button == BTN_LEFT => {
                for (i, f) in self.fields.iter_mut().enumerate() {
                    if shown.contains(&i) {
                        f.press(cx, *x, *y);
                    } else {
                        f.focused = false;
                    }
                }
            }
            Ev::Up { x, y, .. } if !self.scroll.dragged() => {
                if let Some(h) = self.hits.at(*x, *y) {
                    self.act(h);
                }
            }
            Ev::Key(k) if k.sym == sym::TAB && !shown.is_empty() => {
                let at = shown.iter().position(|i| self.fields[*i].focused).map_or(0, |p| (p + 1) % shown.len());
                self.fields.iter_mut().for_each(|f| f.focused = false);
                self.fields[shown[at]].focused = true;
            }
            Ev::Key(k) if matches!(k.sym, sym::RETURN | sym::KP_ENTER) => match self.tab {
                0 => self.act(Hit::AddAlarm),
                1 => self.act(Hit::StartTimer),
                2 => self.act(Hit::Pomo),
                3 => self.act(Hit::Watch),
                _ => {
                    if let Some(z) = self.found().into_iter().next() {
                        self.act(Hit::Zone(z));
                    }
                }
            },
            Ev::Key(k) => {
                if let Some(i) = self.fields.iter().position(|f| f.focused) {
                    self.fields[i].key(cx, k);
                }
            }
            _ => {}
        }
        cx.redraw();
    }

    fn wakeup(&self) -> Option<Duration> {
        Some(Duration::from_millis(match self.tab {
            3 if self.c.since.is_some() => 100,
            1 | 2 => 250,
            _ => 1000,
        }))
    }

    fn poll(&mut self) -> bool {
        let at = stamp();
        let fresh = at != self.seen;
        if fresh {
            (self.c, self.seen) = (Clock::load(), at);
            self.look_up();
        }
        // Daylight saving time comes and goes.
        if self.tab == 4 && self.asked.is_some_and(|a| a.elapsed() > Duration::from_secs(600)) {
            self.look_up();
        }
        let runs = match self.tab {
            1 => self.c.timers.iter().any(|x| !x.run.paused()),
            2 => self.c.pomo.is_some_and(|p| !p.1.paused()),
            3 => self.c.since.is_some(),
            4 => clock::now_ms() / 1000 % 60 < 2,
            _ => false,
        };
        fresh || runs
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_read_as_people_write_them() {
        for (s, m) in [("7", Some(420)), ("7:30", Some(450)), ("07.05", Some(425)), ("730", Some(450)), ("2359", Some(1439)), ("24:00", None), ("7:60", None), ("", None), ("ą", None)] {
            assert_eq!(minute_of(s), m, "{s}");
        }
    }
}
