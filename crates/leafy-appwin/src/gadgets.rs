//! Two small tools that work with the session: the colour picker (codes of
//! a colour picked from the screen) and the auto clicker with macros (run by
//! the compositor, `macros.rs`; this window only sets them up).

use crate::app::{session_ask, session_request, sym, App, Cx, Ev, Ui, BTN_LEFT};
use crate::kit::{self, Hits, Line, Scroll};
use crate::textedit::clipboard_set;
use crate::ui::{self, glyph};
use leafy_core::i18n::{self, t};
use leafy_core::json::{self, J};
use leafy_core::layout::Rect;
use leafy_core::Color;
use std::path::PathBuf;
use std::time::{Duration, Instant};

// ----------------------------------------------------------------- picker

pub struct Picker {
    color: Color,
    recent: Vec<Color>,
    copied: Option<(usize, Instant)>,
    /// Rows, then recent colours (100…), then "pick another".
    hits: Hits<usize>,
    scroll: Scroll,
}

const AGAIN: usize = 1000;

fn recent_file() -> PathBuf {
    leafy_core::paths::data_dir().join("colors")
}

/// (name, code) in every format on offer.
fn codes(c: Color) -> Vec<(&'static str, String)> {
    let f = |v: u8| v as f32 / 255.0;
    let (r, g, b) = (f(c.r), f(c.g), f(c.b));
    let (hi, lo) = (r.max(g).max(b), r.min(g).min(b));
    let d = hi - lo;
    let h = if d == 0.0 { 0.0 } else if hi == r { 60.0 * ((g - b) / d).rem_euclid(6.0) } else if hi == g { 60.0 * ((b - r) / d + 2.0) } else { 60.0 * ((r - g) / d + 4.0) };
    let l = (hi + lo) / 2.0;
    let sl = if d == 0.0 { 0.0 } else { d / (1.0 - (2.0 * l - 1.0).abs()) };
    let sv = if hi == 0.0 { 0.0 } else { d / hi };
    let k = 1.0 - hi;
    let ink = |v: f32| if k >= 1.0 { 0.0 } else { (1.0 - v - k) / (1.0 - k) * 100.0 };
    let ok = c.to_oklch();
    let hex = format!("{:02X}{:02X}{:02X}", c.r, c.g, c.b);
    vec![
        ("HEX", format!("#{hex}")),
        (t("HEX without #"), hex),
        ("RGB", format!("{}, {}, {}", c.r, c.g, c.b)),
        ("CSS rgb()", format!("rgb({}, {}, {})", c.r, c.g, c.b)),
        ("CSS hsl()", format!("hsl({:.0}, {:.0}%, {:.0}%)", h % 360.0, sl * 100.0, l * 100.0)),
        ("HSV", format!("{:.0}°, {:.0}%, {:.0}%", h % 360.0, sv * 100.0, hi * 100.0)),
        ("CMYK", format!("{:.0}%, {:.0}%, {:.0}%, {:.0}%", ink(r), ink(g), ink(b), k * 100.0)),
        ("OKLCH", format!("oklch({:.3} {:.3} {:.1})", ok.l, ok.c, ok.hue_deg().rem_euclid(360.0))),
        ("Qt / QML", format!("Qt.rgba({r:.3}, {g:.3}, {b:.3}, 1)")),
        (t("Number"), ((c.r as u32) << 16 | (c.g as u32) << 8 | c.b as u32).to_string()),
    ]
}

impl Picker {
    pub fn new(hex: Option<&str>) -> Picker {
        let mut recent: Vec<Color> = std::fs::read_to_string(recent_file()).unwrap_or_default().lines().filter_map(Color::from_hex).collect();
        let picked = hex.and_then(Color::from_hex);
        let color = picked.or(recent.first().copied()).unwrap_or(Color::rgb(203, 166, 247));
        if picked.is_some() {
            recent.retain(|c| *c != color);
            recent.insert(0, color);
            recent.truncate(14);
            let _ = std::fs::create_dir_all(leafy_core::paths::data_dir());
            let _ = std::fs::write(recent_file(), recent.iter().map(|c| c.to_hex() + "\n").collect::<String>());
        }
        Picker { color, recent, copied: None, hits: Hits::new(), scroll: Scroll::default() }
    }
}

impl App for Picker {
    fn app_id(&self) -> &'static str {
        "leafy-picker"
    }
    fn title(&self) -> String {
        t("Colour picker").into()
    }
    fn size(&self) -> (u32, u32) {
        (440, 680)
    }

    fn paint(&mut self, ui: &mut Ui, area: Rect) {
        self.hits.clear();
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        let pad = 16.0 * s;
        let a = Rect::new(area.x + pad, area.y + pad, area.w - 2.0 * pad, area.h - 2.0 * pad);
        let big = Rect::new(a.x, a.y, a.w, 130.0 * s);
        ui::pane(ui.scene, ui.theme, big, leafy_render::Corners::uniform(28.0 * s), self.color);
        let ink = if self.color.luminance() > 0.3 { Color::rgb(17, 17, 17) } else { Color::WHITE };
        ui::label_centered(ui, &self.color.to_hex().to_uppercase(), ui::BOLD, 32.0, big, ink);
        let mut y = big.bottom() + 12.0 * s;
        if self.recent.len() > 1 {
            let d = ((a.w - 6.0 * 13.0 * s) / 14.0).min(34.0 * s);
            for (i, col) in self.recent.iter().enumerate() {
                let r = Rect::new(a.x + i as f32 * (d + 6.0 * s), y, d, d);
                let k = ui.press_scale(&format!("rc{i}"), r);
                leafy_shell::pane(ui.scene, ui.theme, ui::scaled(r, k), leafy_render::Corners::uniform(d * k * if *col == self.color { 0.3 } else { 0.5 }), *col);
                self.hits.add(r, 100 + i);
            }
            y += d + 12.0 * s;
        }
        let again = Rect::new(a.x, a.bottom() - 46.0 * s, a.w, 46.0 * s);
        ui::pill_button(ui, "again", again, Some('\u{e568}'), t("Pick another"), true);
        self.hits.add(again, AGAIN);
        let list = Rect::new(a.x, y, a.w, again.y - y - 12.0 * s);
        let rows = codes(self.color);
        let row = 48.0 * s;
        let n = rows.len();
        self.scroll.fit(list, n as f32 * (row + 3.0 * s));
        let start = ui.scene.cmds.len();
        for (i, (name, code)) in rows.into_iter().enumerate() {
            let r = Rect::new(list.x, list.y + i as f32 * (row + 3.0 * s) - self.scroll.at, list.w, row);
            let hov = ui.hover_mix(&format!("row{i}"), r);
            let done = self.copied.is_some_and(|x| x.0 == i);
            let bg = c.container_high.with_alpha(0.75).mix(c.container_highest, hov);
            ui::pane(ui.scene, ui.theme, r, ui::row_corners(i, n, 20.0 * s, 6.0 * s), if done { c.primary_container } else { bg });
            let fg = if done { c.on_primary_container } else { c.on_surface };
            ui::label(ui, name, ui::REGULAR, 12.0, r.x + 18.0 * s, r.y + r.h * 0.5, if done { fg } else { c.on_surface_variant }, list);
            let text = if done { t("Copied").to_string() } else { code };
            let w = kit::text_width(ui, &text, ui::BOLD, 14.0);
            ui::label(ui, &text, ui::BOLD, 14.0, r.right() - w - 46.0 * s, r.y + r.h * 0.5, fg, list);
            ui::icon(ui, Rect::new(r.right() - 38.0 * s, r.y, 22.0 * s, r.h), if done { glyph::CHECK } else { glyph::COPY }, 16.0, fg);
            self.hits.add_in(r, list, i);
        }
        crate::ui::clip_page(ui, start, list);
        self.scroll.bar(ui);
    }

    fn event(&mut self, cx: &mut Cx, _area: Rect, ev: &Ev) {
        if self.scroll.event(cx, ev) {
            return;
        }
        match ev {
            Ev::Up { x, y, .. } if !self.scroll.dragged() => match self.hits.at(*x, *y) {
                Some(AGAIN) => {
                    // The next colour opens a window of its own.
                    session_request("app picker");
                    cx.close = true;
                }
                Some(i) if i >= 100 => self.color = self.recent[i - 100],
                Some(i) => {
                    clipboard_set(&codes(self.color)[i].1);
                    self.copied = Some((i, Instant::now()));
                }
                None => {}
            },
            Ev::Key(k) if k.sym == sym::ESCAPE => cx.close = true,
            _ => {}
        }
        cx.redraw();
    }

    fn wakeup(&self) -> Option<Duration> {
        self.copied.map(|_| Duration::from_millis(300))
    }
    fn poll(&mut self) -> bool {
        let over = self.copied.is_some_and(|c| c.1.elapsed() > Duration::from_millis(1400));
        if over {
            self.copied = None;
        }
        over
    }
}

// ---------------------------------------------------------------- clicker

const BUTTONS: [&str; 3] = ["Left button", "Right button", "Middle button"];
const SPEEDS: [f32; 5] = [0.5, 1.0, 2.0, 5.0, 10.0];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Hit {
    Tab(usize),
    Button(usize),
    Double,
    Fixed,
    Grab,
    Click,
    Record,
    Play,
    Speed(usize),
    Save,
    Load(usize),
    Delete(usize),
}

pub struct Clicker {
    tab: usize,
    /// Hours, minutes, seconds, milliseconds, count, x, y, rounds, name.
    fields: Vec<Line>,
    button: usize,
    double: bool,
    fixed: bool,
    speed: usize,
    saved: Vec<String>,
    /// From `macro status`.
    clicking: bool,
    recording: bool,
    playing: bool,
    events: usize,
    pointer: (f64, f64),
    /// Taking the pointer's place when this passes.
    grab: Option<Instant>,
    asked: Instant,
    note: String,
    hits: Hits<Hit>,
    scroll: Scroll,
}

fn saved_macros() -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(leafy_core::paths::data_dir().join("macros"))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_string_lossy().strip_suffix(".json").map(str::to_string))
        .collect();
    v.sort();
    v
}

impl Clicker {
    pub fn new() -> Clicker {
        let line = |v: &str, hint: &str| Line::new(v, hint, '\0');
        let mut c = Clicker {
            tab: 0,
            fields: vec![line("0", "h"), line("0", "min"), line("0", "s"), line("100", "ms"), line("0", "0"), line("0", "x"), line("0", "y"), line("1", "1"), line("", "Name of the macro")],
            button: 0,
            double: false,
            fixed: false,
            speed: 1,
            saved: saved_macros(),
            clicking: false,
            recording: false,
            playing: false,
            events: 0,
            pointer: (0.0, 0.0),
            grab: None,
            asked: Instant::now(),
            note: String::new(),
            hits: Hits::new(),
            scroll: Scroll::default(),
        };
        c.send();
        c.ask();
        c
    }

    fn num(&self, i: usize) -> f64 {
        self.fields[i].text().replace(',', ".").parse::<f64>().ok().filter(|v| v.is_finite() && *v >= 0.0).unwrap_or(0.0)
    }

    /// Tell the session what the shortcuts should do.
    fn send(&mut self) {
        let ms = ((self.num(0) * 60.0 + self.num(1)) * 60.0 + self.num(2)) * 1000.0 + self.num(3);
        let at = if self.fixed { format!(" {} {}", self.num(5), self.num(6)) } else { String::new() };
        session_request(&format!("macro set {} {} {} {}{at}", ms.max(1.0), self.button, self.double as u8, self.num(4) as u32));
        session_request(&format!("macro speed {} {}", SPEEDS[self.speed], self.num(7) as u32));
    }

    fn ask(&mut self) -> bool {
        self.asked = Instant::now();
        let Some(j) = session_ask("macro status").and_then(|r| json::parse(&r)) else { return false };
        // Replies come wrapped in `ok`/`data` or plain.
        let j = j.get("data").cloned().unwrap_or(j);
        let on = |k: &str| j.get(k).and_then(J::bool).unwrap_or(false);
        let n = |k: &str| j.get(k).and_then(J::num).unwrap_or(0.0);
        let new = (on("clicking"), on("recording"), on("playing"), n("events") as usize);
        let changed = new != (self.clicking, self.recording, self.playing, self.events);
        (self.clicking, self.recording, self.playing, self.events) = new;
        self.pointer = (n("x"), n("y"));
        changed
    }

    fn act(&mut self, h: Hit) {
        match h {
            Hit::Tab(i) => self.tab = i,
            Hit::Button(i) => self.button = i,
            Hit::Double => self.double = !self.double,
            Hit::Fixed => self.fixed = !self.fixed,
            Hit::Grab => self.grab = Some(Instant::now() + Duration::from_secs(3)),
            Hit::Speed(i) => self.speed = i,
            Hit::Save => {
                let name = match self.fields[8].text() {
                    "" => format!("{} {}", t("macro"), self.saved.len() + 1),
                    n => n.replace('/', "-"),
                };
                session_request(&format!("macro save {name}"));
                self.saved = saved_macros();
                self.note = format!("{}{name}", t("Saved: "));
            }
            Hit::Load(i) => {
                session_request(&format!("macro load {}", self.saved[i]));
                self.note = format!("{}{}", t("Loaded: "), self.saved[i]);
            }
            Hit::Delete(i) => {
                let f = leafy_core::paths::data_dir().join("macros").join(format!("{}.json", self.saved[i]));
                let _ = leafy_core::fsio::trash(&f);
                self.saved = saved_macros();
            }
            _ => {}
        }
        self.send();
        // From the window there is time to move the pointer away; the
        // shortcuts act at once.
        match h {
            Hit::Click => session_request("macro click 2000"),
            Hit::Record => session_request("macro record"),
            Hit::Play => session_request("macro play 2000"),
            _ => false,
        };
        self.ask();
    }
}

impl App for Clicker {
    fn app_id(&self) -> &'static str {
        "leafy-clicker"
    }
    fn title(&self) -> String {
        t("Auto clicker").into()
    }
    fn size(&self) -> (u32, u32) {
        (560, 640)
    }

    fn paint(&mut self, ui: &mut Ui, mut area: Rect) {
        self.hits.clear();
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        let pad = 16.0 * s;
        for (i, r) in ui::nav_bar(ui, &mut area, &[(t("Clicking"), glyph::CURSOR), (t("Macros"), '\u{e3ee}')], self.tab).into_iter().enumerate() {
            self.hits.add(r, Hit::Tab(i));
        }
        let a = Rect::new(area.x + pad, area.y + pad, area.w - 2.0 * pad, area.h - pad);
        let start = ui.scene.cmds.len();
        let mut y = a.y - self.scroll.at;
        let head = |ui: &mut Ui, y: &mut f32, text: &str| {
            ui::label(ui, text, ui::REGULAR, 12.0, a.x + 4.0 * s, *y + 8.0 * s, c.on_surface_variant, a);
            *y += 22.0 * s;
        };
        // Boxes with a unit inside at the right.
        let boxes = |ui: &mut Ui, f: &mut Vec<Line>, y: f32, x: f32, w: f32, which: &[(usize, &str)]| {
            let n = which.len() as f32;
            let bw = (w - 3.0 * s * (n - 1.0)) / n;
            for (k, (i, unit)) in which.iter().enumerate() {
                let r = Rect::new(x + k as f32 * (bw + 3.0 * s), y, bw, 44.0 * s);
                // One field in parts, as other joined groups.
                f[*i].paint_joined(ui, &format!("f{i}"), r, k == 0, k + 1 == which.len());
                let uw = kit::text_width(ui, unit, ui::REGULAR, 12.0);
                ui::label(ui, unit, ui::REGULAR, 12.0, r.right() - uw - 14.0 * s, r.y + r.h * 0.5, c.on_surface_variant, a);
            }
        };
        if self.tab == 0 {
            head(ui, &mut y, t("Time between clicks"));
            boxes(ui, &mut self.fields, y, a.x, a.w, &[(0, "h"), (1, "min"), (2, "s"), (3, "ms")]);
            y += 60.0 * s;
            let names: Vec<&str> = BUTTONS.iter().map(|b| t(b)).collect();
            y = kit::chips(ui, &mut self.hits, "btn", a, y, t("Button"), &names, Some(self.button), Hit::Button);
            let r = kit::chip(ui, "double", a.x, y, t("Double click"), self.double);
            self.hits.add_in(r, a, Hit::Double);
            y += 48.0 * s;
            head(ui, &mut y, t("How many times (0: until stopped)"));
            boxes(ui, &mut self.fields, y, a.x, a.w * 0.5, &[(4, "×")]);
            y += 60.0 * s;
            head(ui, &mut y, t("Where"));
            let r = kit::chip(ui, "fixed", a.x, y, t("Always in the same place"), self.fixed);
            self.hits.add_in(r, a, Hit::Fixed);
            let text = match self.grab {
                Some(g) => format!("{} {:.0} s", t("Point at the place…"), g.saturating_duration_since(Instant::now()).as_secs_f32().ceil()),
                None => t("Take the pointer's place").to_string(),
            };
            let r = kit::chip(ui, "grab", r.right() + 8.0 * s, y, &text, self.grab.is_some());
            self.hits.add_in(r, a, Hit::Grab);
            y += 42.0 * s;
            if self.fixed {
                boxes(ui, &mut self.fields, y, a.x, a.w * 0.5, &[(5, "x"), (6, "y")]);
                y += 56.0 * s;
            }
            let go = Rect::new(a.x, y + 6.0 * s, a.w, 50.0 * s);
            ui::pill_button(ui, "click", go, Some(if self.clicking { '\u{e46c}' } else { glyph::PLAY }), t(if self.clicking { "Stop clicking" } else { "Start clicking" }), true);
            self.hits.add_in(go, a, Hit::Click);
            y = go.bottom() + 18.0 * s;
            y = crate::video::lines(ui, t("Super+F6 starts and stops at once, from anywhere. The button here waits two seconds."), Rect::new(a.x + 4.0 * s, y, a.w - 8.0 * s, 100.0 * s), 13.0);
        } else {
            let w = (a.w - 8.0 * s) * 0.5;
            let can = self.events > 0 && !self.recording;
            let r = Rect::new(a.x, y, w, 50.0 * s);
            ui::pill_button(ui, "record", r, Some(if self.recording { '\u{e46c}' } else { '\u{e3ee}' }), t(if self.recording { "Stop recording" } else { "Start recording" }), !can || self.recording);
            self.hits.add_in(r, a, Hit::Record);
            let r = Rect::new(r.right() + 8.0 * s, y, w, 50.0 * s);
            let at = ui.scene.cmds.len();
            ui::pill_button(ui, "play", r, Some(if self.playing { '\u{e46c}' } else { glyph::PLAY }), t(if self.playing { "Stop" } else { "Play" }), can);
            if can {
                self.hits.add_in(r, a, Hit::Play);
            } else {
                ui.scene.fade_from(at, 0.5);
            }
            y += 62.0 * s;
            let n = i18n::counted(self.events, ["event", "events"], ["zdarzenie", "zdarzenia", "zdarzeń"]);
            let state = if self.recording { format!("{}  ·  {n}", t("Recording: pointer, buttons and keys")) } else if self.events > 0 { format!("{}{n}", t("In memory: ")) } else { t("Nothing recorded yet").to_string() };
            ui::label(ui, &state, ui::REGULAR, 13.0, a.x + 4.0 * s, y + 6.0 * s, if self.recording { c.error } else { c.on_surface_variant }, a);
            y += 30.0 * s;
            let speeds: Vec<String> = SPEEDS.iter().map(|v| format!("{v}×")).collect();
            y = kit::chips(ui, &mut self.hits, "speed", a, y, t("Speed"), &speeds.iter().map(String::as_str).collect::<Vec<_>>(), Some(self.speed), Hit::Speed);
            head(ui, &mut y, t("How many times (0: until stopped)"));
            boxes(ui, &mut self.fields, y, a.x, a.w * 0.5, &[(7, "×")]);
            y += 60.0 * s;
            head(ui, &mut y, t("Saved macros"));
            let sw = kit::text_width(ui, t("Save"), ui::BOLD, 14.0) + 40.0 * s;
            self.fields[8].paint(ui, "name", Rect::new(a.x, y, a.w - sw - 8.0 * s, 44.0 * s));
            let r = Rect::new(a.right() - sw, y, sw, 44.0 * s);
            let at = ui.scene.cmds.len();
            ui::pill_button(ui, "save", r, None, t("Save"), can);
            if can {
                self.hits.add_in(r, a, Hit::Save);
            } else {
                ui.scene.fade_from(at, 0.5);
            }
            y += 54.0 * s;
            let n = self.saved.len();
            for (i, name) in self.saved.iter().enumerate() {
                let r = Rect::new(a.x, y, a.w, 46.0 * s);
                let hov = ui.hover_mix(&format!("saved{i}"), r);
                ui::pane(ui.scene, ui.theme, r, ui::row_corners(i, n, 18.0 * s, 6.0 * s), ui.theme.card().mix(c.container_highest, hov));
                let name = ui::fit(ui, name, ui::BOLD, 14.0, r.w - 80.0 * s);
                ui::label(ui, &name, ui::BOLD, 14.0, r.x + 18.0 * s, r.y + r.h * 0.5, c.on_surface, a);
                self.hits.add_in(r, a, Hit::Load(i));
                let bin = Rect::new(r.right() - 42.0 * s, r.y + 5.0 * s, 36.0 * s, 36.0 * s);
                ui::icon_button(ui, &format!("del{i}"), bin, glyph::TRASH, false, true);
                self.hits.add_in(bin, a, Hit::Delete(i));
                y += 49.0 * s;
            }
            if !self.note.is_empty() {
                ui::label(ui, &self.note, ui::REGULAR, 13.0, a.x + 4.0 * s, y + 12.0 * s, c.on_surface_variant, a);
                y += 26.0 * s;
            }
            y += 8.0 * s;
            y = crate::video::lines(ui, t("Super+F8 records, Super+F9 plays. Keys are recorded too: do not type passwords meanwhile."), Rect::new(a.x + 4.0 * s, y, a.w - 8.0 * s, 100.0 * s), 13.0);
        }
        let height = y + self.scroll.at - a.y;
        crate::ui::clip_page(ui, start, a);
        self.scroll.fit(a, height);
        self.scroll.bar(ui);
    }

    fn event(&mut self, cx: &mut Cx, _area: Rect, ev: &Ev) {
        if self.scroll.event(cx, ev) {
            return;
        }
        let shown: &[usize] = match (self.tab, self.fixed) {
            (0, true) => &[0, 1, 2, 3, 4, 5, 6],
            (0, false) => &[0, 1, 2, 3, 4],
            _ => &[7, 8],
        };
        match ev {
            Ev::Down { x, y, button } if *button == BTN_LEFT => {
                for i in 0..self.fields.len() {
                    if shown.contains(&i) {
                        self.fields[i].press(cx, *x, *y);
                    } else {
                        self.fields[i].focused = false;
                    }
                }
            }
            Ev::Up { x, y, .. } if !self.scroll.dragged() => {
                if let Some(h) = self.hits.at(*x, *y) {
                    self.act(h);
                }
            }
            Ev::Key(k) => {
                let number = |k: &crate::app::Key| k.text.is_empty() || k.text.chars().all(|c| c.is_ascii_digit() || c == '.' || c == ',');
                if k.sym == sym::TAB {
                    let at = shown.iter().position(|i| self.fields[*i].focused).map_or(0, |p| (p + 1) % shown.len());
                    self.fields.iter_mut().for_each(|f| f.focused = false);
                    self.fields[shown[at]].focused = true;
                } else if let Some(i) = self.fields.iter().position(|f| f.focused) {
                    if (i == 8 || number(k)) && self.fields[i].key(cx, k) && i != 8 {
                        self.send();
                    }
                }
            }
            _ => {}
        }
        cx.redraw();
    }

    fn wakeup(&self) -> Option<Duration> {
        Some(Duration::from_millis(if self.grab.is_some() || self.recording || self.clicking || self.playing { 250 } else { 700 }))
    }
    fn poll(&mut self) -> bool {
        let mut changed = self.ask() || self.grab.is_some();
        if self.grab.is_some_and(|g| Instant::now() >= g) {
            self.grab = None;
            self.fixed = true;
            let (x, y) = self.pointer;
            self.fields[5].edit.set(&x.to_string());
            self.fields[6].edit.set(&y.to_string());
            self.send();
            changed = true;
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_say_the_same_colour() {
        let c = codes(Color::rgb(255, 128, 0));
        let get = |k: &str| c.iter().find(|x| x.0 == k).unwrap().1.clone();
        assert_eq!(get("HEX"), "#FF8000");
        assert_eq!(get("CSS hsl()"), "hsl(30, 100%, 50%)");
        assert_eq!(get("CMYK"), "0%, 50%, 100%, 0%");
        assert_eq!(get("Number"), "16744448");
        assert!(codes(Color::BLACK).iter().all(|x| !x.1.contains("NaN")));
    }
}
