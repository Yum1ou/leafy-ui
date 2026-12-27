//! Calculator window: basic, scientific and unit converter modes over
//! `leafy_apps::calc` (its evaluator, conversions and currency rates),
//! with a history sheet, keyboard input and M3 Expressive keys that square
//! up while pressed.

use crate::app::{sym, App, Cx, Ev, Key, Ui, BTN_LEFT};
use crate::textedit::{clipboard_get, clipboard_set};
use crate::ui::{self, glyph, BOLD, REGULAR};
use leafy_apps::calc::{CalcPanel, CATEGORIES};
use leafy_core::i18n::t;
use leafy_core::layout::Rect;
use leafy_core::Color;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const BASIC: &[&str] = &["C", "DEL", "%", "÷", "7", "8", "9", "×", "4", "5", "6", "−", "1", "2", "3", "+", "±", "0", ",", "="];
const SCI: &[&str] = &["Deg", "sin", "cos", "tan", "π", "ln", "log", "√", "x²", "e", "xʸ", "!", "(", ")", "1/x"];
const HISTORY_MAX: usize = 60;

#[derive(Clone, Debug, PartialEq)]
enum Hit {
    Mode(usize),
    Key(String),
    History,
    HistoryRow(usize),
    HistoryClear,
    HistoryScrim,
    Cat(usize),
    From(usize),
    To(usize),
    Swap,
    Copy,
}

pub struct Calc {
    mine: leafy_core::appset::Mine,
    panel: CalcPanel,
    history: Vec<(String, String)>,
    history_open: bool,
    history_scroll: f32,
    hits: Vec<(Rect, Hit)>,
    /// "=" pressed: the answer rises into the expression line.
    rise: Option<(Instant, String)>,
    /// The key the keyboard pressed last, lit for a moment.
    flash: Option<(Instant, String)>,
    copied: Option<Instant>,
    cat_scroll: f32,
    /// The mode left and when: one gives way to the other (`paint`).
    turn: Option<(usize, Instant)>,
    /// The mode of the last frame.
    seen_mode: usize,
}

/// A change of mode, seconds; the old one is gone by `TURN_OUT` of it.
const TURN_S: f32 = 0.38;
const TURN_OUT: f32 = 0.32;

/// Height of the part between the display and the keypad, logical px.
fn middle(mode: usize, units: usize) -> f32 {
    match mode {
        1 => 3.0 * 44.0 + 6.0,
        2 => 48.0 + 2.0 * (24.0 + units.div_ceil(6) as f32 * 37.0),
        _ => 0.0,
    }
}

fn history_file() -> PathBuf {
    let base = std::env::var_os("XDG_STATE_HOME")
        .filter(|x| !x.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default().join(".local/state"));
    base.join("leafy-calc-history")
}

/// English name of a converter category (the table itself is Polish).
fn cat_label(id: &str) -> &'static str {
    match id {
        "length" => "Length",
        "mass" => "Mass",
        "volume" => "Volume",
        "area" => "Area",
        "speed" => "Speed",
        "time" => "Time",
        "data" => "Data",
        "energy" => "Energy",
        "pressure" => "Pressure",
        "power" => "Power",
        "angle" => "Angle",
        "temp" => "Temperature",
        "currency" => "Currencies",
        _ => "Units",
    }
}

/// The expression as people write it.
fn pretty(expr: &str) -> String {
    expr.replace("sqrt(", "√(").replace("pi", "π").replace('*', "×").replace('/', "÷").replace('-', "−")
}

impl Calc {
    /// `mode`: "sci"/"scientific", "conv"/"converter", else basic.
    pub fn new(mode: Option<&str>) -> Calc {
        let history = std::fs::read_to_string(history_file())
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.split_once('\t').map(|(a, b)| (a.to_string(), b.to_string())))
            .collect();
        let mine = crate::kit::mine();
        let panel = CalcPanel { open: true, mode: mine.index("calc_mode"), deg: mine.index("calc_angle") == 0, ..CalcPanel::default() };
        Calc {
            mine,
            panel,
            history,
            history_open: false,
            history_scroll: 0.0,
            hits: Vec::new(),
            rise: None,
            flash: None,
            copied: None,
            cat_scroll: 0.0,
            turn: None,
            seen_mode: 0,
        }
        .with_mode(mode)
    }

    fn with_mode(mut self, mode: Option<&str>) -> Calc {
        match mode {
            Some("sci" | "scientific") => self.panel.set_mode(1),
            Some("conv" | "converter" | "units") => self.panel.set_mode(2),
            _ => {}
        }
        self.seen_mode = self.panel.mode;
        self
    }

    fn save_history(&self) {
        let path = history_file();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let body: String = self.history.iter().map(|(a, b)| format!("{a}\t{b}\n")).collect();
        let _ = std::fs::write(path, body);
    }

    fn press(&mut self, key: &str) {
        if key == "=" && self.panel.mode != 2 {
            let before = self.panel.expr.clone();
            self.panel.press("=");
            if self.panel.just_evaluated && !before.is_empty() && before != self.panel.expr {
                let answer = self.panel.expr.clone();
                self.history.insert(0, (before, answer.clone()));
                self.history.truncate(HISTORY_MAX);
                self.save_history();
                self.rise = Some((Instant::now(), answer));
            }
            return;
        }
        self.panel.press(key);
        if self.panel.mode == 2 && CATEGORIES[self.panel.conv_cat].id == "currency" {
            self.panel.refresh_currency();
        }
    }

    fn key(&mut self, cx: &mut Cx, k: &Key) {
        if k.ctrl {
            match k.sym {
                0x63 | 0x43 => {
                    let v = if self.panel.result.is_empty() || self.panel.mode != 2 && self.panel.result == t("Error") { self.panel.expr.clone() } else { self.panel.result.clone() };
                    clipboard_set(&pretty(&v));
                    self.copied = Some(Instant::now());
                }
                0x76 | 0x56 => {
                    if let Some(s) = clipboard_get() {
                        for ch in s.trim().chars() {
                            let ch = match ch {
                                '×' => '*',
                                '÷' => '/',
                                '−' => '-',
                                c => c,
                            };
                            self.panel.input(ch);
                        }
                    }
                }
                0x68 | 0x48 => self.history_open = !self.history_open,
                0x31..=0x33 => self.panel.set_mode((k.sym - 0x31) as usize),
                _ => return,
            }
            cx.redraw();
            return;
        }
        let key = match k.sym {
            sym::RETURN | sym::KP_ENTER => Some("="),
            sym::BACKSPACE => Some("DEL"),
            sym::ESCAPE => {
                if self.history_open {
                    self.history_open = false;
                    cx.redraw();
                    return;
                }
                Some("C")
            }
            sym::DELETE => Some("C"),
            _ => None,
        };
        if let Some(key) = key {
            self.press(key);
            self.flash = Some((Instant::now(), key.to_string()));
            cx.redraw();
            return;
        }
        let Some(ch) = k.text.chars().next() else { return };
        let label = match ch {
            '*' | 'x' => "×".to_string(),
            '/' => "÷".to_string(),
            '-' => "−".to_string(),
            '.' => ",".to_string(),
            c => c.to_string(),
        };
        if ch == '=' {
            self.press("=");
        } else if !self.panel.input(ch) {
            return;
        }
        self.flash = Some((Instant::now(), label));
        cx.redraw();
    }

    fn click(&mut self, cx: &mut Cx, x: f32, y: f32) {
        let Some(hit) = self.hits.iter().rev().find(|(r, _)| r.contains(x, y)).map(|(_, h)| h.clone()) else { return };
        match hit {
            Hit::Mode(m) => {
                self.panel.set_mode(m);
                if m == 2 && CATEGORIES[self.panel.conv_cat].id == "currency" {
                    self.panel.refresh_currency();
                }
            }
            Hit::Key(k) => self.press(&k),
            Hit::History => self.history_open = !self.history_open,
            Hit::HistoryScrim => self.history_open = false,
            Hit::HistoryRow(i) => {
                if let Some((_, answer)) = self.history.get(i).cloned() {
                    if self.panel.mode == 2 {
                        self.panel.set_mode(0);
                    }
                    self.panel.expr = answer;
                    self.panel.result.clear();
                    self.panel.just_evaluated = true;
                    self.history_open = false;
                }
            }
            Hit::HistoryClear => {
                self.history.clear();
                self.save_history();
            }
            Hit::Cat(i) => {
                self.panel.set_category(i);
                if CATEGORIES[i].id == "currency" {
                    self.panel.refresh_currency();
                }
            }
            Hit::From(i) => self.panel.set_from(i),
            Hit::To(i) => self.panel.set_to(i),
            Hit::Swap => {
                let (f, to) = (self.panel.conv_from, self.panel.conv_to);
                self.panel.set_from(to);
                self.panel.set_to(f);
            }
            Hit::Copy => {
                let v = if self.panel.result.is_empty() { self.panel.expr.clone() } else { self.panel.result.clone() };
                clipboard_set(&pretty(&v));
                self.copied = Some(Instant::now());
            }
        }
        cx.redraw();
    }

    /// One keypad key: round at rest, squares up while held (M3 Expressive).
    fn key_button(&mut self, ui: &mut Ui, r: Rect, label: &str, small: bool) {
        let t = &ui.theme.roles;
        let id = format!("k:{label}");
        let hov = ui.hover_mix(&id, r);
        let held_mouse = ui.pressed && ui.hovered(r);
        let flash = self.flash.as_ref().is_some_and(|(at, k)| k == label && at.elapsed() < Duration::from_millis(140));
        let held = ui.fx.spring(&format!("{id}:held"), if held_mouse || flash { 1.0 } else { 0.0 });
        let d = ui::scaled(r, 1.0 - 0.05 * held.clamp(0.0, 1.2));
        let (bg, fg) = match label {
            "=" => (t.primary, t.on_primary),
            "C" | "DEL" => (t.container_highest, t.primary),
            "÷" | "×" | "−" | "+" | "%" => (t.secondary_container, t.on_secondary_container),
            _ if small => (ui.theme.control(), t.on_surface),
            _ => (t.container_highest.with_alpha(0.85), t.on_surface),
        };
        let lit = bg.mix(fg, 0.10 * hov + 0.12 * held.clamp(0.0, 1.0));
        let round = d.h.min(d.w) * 0.5;
        let radius = round - (round - d.h.min(d.w) * 0.3) * held.clamp(0.0, 1.0);
        leafy_shell::pane(ui.scene, ui.theme, d, leafy_render::Corners::uniform(radius), lit);
        let shown = match label {
            "Deg" => if self.panel.deg { "Deg" } else { "Rad" },
            l => l,
        };
        let px = if small { 15.0 } else { (d.h / ui.scale * 0.36).clamp(18.0, 30.0) };
        match label {
            "DEL" => ui::icon(ui, d, glyph::BACKSPACE, px * 0.9, fg),
            "÷" => ui::icon(ui, d, glyph::DIVIDE, px * 0.85, fg),
            "×" => ui::icon(ui, d, glyph::X, px * 0.8, fg),
            "−" => ui::icon(ui, d, glyph::MINUS, px * 0.85, fg),
            "+" => ui::icon(ui, d, glyph::PLUS, px * 0.85, fg),
            "=" => ui::icon(ui, d, glyph::EQUALS, px * 0.85, fg),
            "±" => ui::icon(ui, d, glyph::PLUS_MINUS, px * 0.8, fg),
            "%" => ui::icon(ui, d, glyph::PERCENT, px * 0.8, fg),
            "π" => ui::icon(ui, d, '\u{ec80}', px, fg),
            "√" => ui::icon(ui, d, '\u{e3ea}', px, fg),
            "xʸ" => {
                // No superscript y in the face: a small raised y by hand.
                let (big, small) = (px * ui.scale, px * 0.62 * ui.scale);
                let w = ui.text.measure("x", REGULAR, big) + ui.text.measure("y", REGULAR, small);
                let x0 = d.x + (d.w - w) * 0.5;
                let end = ui::label(ui, "x", REGULAR, px, x0, d.y + d.h * 0.5, fg, d);
                ui::label(ui, "y", REGULAR, px * 0.62, end, d.y + d.h * 0.5 - big * 0.32, fg, d);
            }
            _ => ui::label_centered(ui, shown, if small { REGULAR } else { BOLD }, px, d, fg),
        }
        self.hits.push((r, Hit::Key(label.to_string())));
    }

    fn paint_display(&mut self, ui: &mut Ui, r: Rect) {
        let s = ui.scale;
        let c = &ui.theme.roles;
        // History and copy in the corners (the sheet behind is the caller's).
        let hb = Rect::new(r.x + 10.0 * s, r.y + 10.0 * s, 40.0 * s, 40.0 * s);
        ui::icon_button(ui, "hist", hb, glyph::HISTORY, self.history_open, true);
        self.hits.push((hb, Hit::History));
        let copied = self.copied.is_some_and(|at| at.elapsed() < Duration::from_millis(1200));
        let cb = Rect::new(r.right() - 50.0 * s, r.y + 10.0 * s, 40.0 * s, 40.0 * s);
        ui::icon_button(ui, "copy", cb, if copied { glyph::CHECK } else { glyph::COPY }, copied, true);
        self.hits.push((cb, Hit::Copy));
        if self.panel.mode == 1 {
            let label = if self.panel.deg { "DEG" } else { "RAD" };
            ui::label(ui, label, BOLD, 12.0, hb.right() + 10.0 * s, hb.y + hb.h * 0.5, c.primary, r);
        }

        let right = r.right() - 22.0 * s;
        let max_w = r.w - 44.0 * s;
        if self.panel.mode == 2 {
            self.paint_conv_display(ui, r, right, max_w);
            return;
        }
        let expr = pretty(&self.panel.expr);
        let expr = if expr.is_empty() { "0".to_string() } else { expr };
        // Shrink to fit before cutting (like Android's calculator).
        let mut px = 54.0;
        while px > 28.0 && ui.text.measure(&expr, BOLD, px * s) > max_w {
            px -= 2.0;
        }
        let shown = if ui.text.measure(&expr, BOLD, px * s) > max_w {
            // Keep the end of a long expression in view.
            let chars: Vec<char> = expr.chars().collect();
            let mut start = 0;
            while start < chars.len() && ui.text.measure(&format!("…{}", chars[start..].iter().collect::<String>()), BOLD, px * s) > max_w {
                start += 1;
            }
            format!("…{}", chars[start..].iter().collect::<String>())
        } else {
            expr.clone()
        };
        let expr_y = r.bottom() - 70.0 * s;
        let res_y = r.bottom() - 28.0 * s;
        // The answer rising into the expression line after "=".
        let rise = self.rise.as_ref().map(|(at, _)| (at.elapsed().as_secs_f32() / 0.32).min(1.0));
        let (ey, epx, ea) = match rise {
            Some(p) if p < 1.0 => {
                let e = 1.0 - (1.0 - p).powi(3);
                (res_y + (expr_y - res_y) * e, 24.0 + (px - 24.0) * e, 0.6 + 0.4 * e)
            }
            _ => (expr_y, px, 1.0),
        };
        let w = ui.text.measure(&shown, BOLD, epx * s);
        ui::label(ui, &shown, BOLD, epx, right - w, ey, c.on_surface.with_alpha(ea), r);
        if !self.panel.result.is_empty() {
            let error = self.panel.result == t("Error");
            let res = format!("= {}", self.panel.result);
            let res = ui::fit(ui, &res, REGULAR, 24.0, max_w);
            let w = ui.text.measure(&res, REGULAR, 24.0 * s);
            ui::label(ui, &res, REGULAR, 24.0, right - w, res_y, if error { c.error } else { c.on_surface_variant }, r);
        }
    }

    fn paint_conv_display(&mut self, ui: &mut Ui, r: Rect, right: f32, max_w: f32) {
        let s = ui.scale;
        let c = &ui.theme.roles;
        let cat = &CATEGORIES[self.panel.conv_cat];
        let from_u = cat.units[self.panel.conv_from].0;
        let to_u = cat.units[self.panel.conv_to].0;
        let amount = if self.panel.expr.is_empty() { "0".to_string() } else { self.panel.expr.clone() };
        let top = format!("{amount} {from_u}");
        let top = ui::fit(ui, &top, BOLD, 40.0, max_w);
        let w = ui.text.measure(&top, BOLD, 40.0 * s);
        ui::label(ui, &top, BOLD, 40.0, right - w, r.bottom() - 70.0 * s, c.on_surface, r);
        let res = if self.panel.result.is_empty() { format!("— {to_u}") } else { self.panel.result.clone() };
        let res = ui::fit(ui, &res, REGULAR, 26.0, max_w - 52.0 * s);
        let w = ui.text.measure(&res, REGULAR, 26.0 * s);
        ui::label(ui, &res, REGULAR, 26.0, right - w, r.bottom() - 24.0 * s, c.primary, r);
        let sw = Rect::new(r.x + 10.0 * s, r.bottom() - 50.0 * s, 40.0 * s, 40.0 * s);
        ui::icon_button(ui, "swap", sw, glyph::ARROWS_DOWN_UP, false, true);
        self.hits.push((sw, Hit::Swap));
        if cat.id == "currency" {
            let note = self.panel.currency.lock().ok().map(|c| if !c.error.is_empty() && c.rates.is_empty() { t("Offline: no rates yet").to_string() } else if c.updated.is_empty() { String::new() } else { format!("{} {}", t("Rates from"), c.updated) }).unwrap_or_default();
            if !note.is_empty() {
                let w = ui.text.measure(&note, REGULAR, 11.5 * s);
                ui::label(ui, &note, REGULAR, 11.5, right - w, r.y + 30.0 * s, c.on_surface_variant, r);
            }
        }
    }

    /// Category chips and the two unit rows. Returns the y below them.
    fn paint_conv(&mut self, ui: &mut Ui, area: Rect, y: f32) -> f32 {
        let s = ui.scale;
        let c = &ui.theme.roles;
        // Categories: one scrolling row of chips.
        let row = Rect::new(area.x, y, area.w, 36.0 * s);
        let mut x = row.x - self.cat_scroll;
        let mut total = 0.0;
        for (i, cat) in CATEGORIES.iter().enumerate() {
            // The table's own names are Polish.
            let label = match (leafy_core::i18n::current(), cat.id) {
                (leafy_core::i18n::Lang::Pl, _) => cat.label,
                (leafy_core::i18n::Lang::En, id) => cat_label(id),
                // These two English words mean something else on their own.
                (lang, "volume") => ["Volumen", "Volume", "Volumen", "Volume", "Objem", "Volume", "Об'єм", "Объём"][lang as usize - 2],
                (lang, "power") => ["Leistung", "Puissance", "Potencia", "Potenza", "Výkon", "Potência", "Потужність", "Мощность"][lang as usize - 2],
                (_, id) => t(cat_label(id)),
            };
            let w = ui.text.measure(label, BOLD, 13.0 * s) + 28.0 * s;
            let chip = Rect::new(x, row.y, w, row.h);
            let on = i == self.panel.conv_cat;
            if chip.right() > row.x && chip.x < row.right() {
                chip_paint(ui, &format!("cat:{i}"), chip, label, on, row);
                self.hits.push((chip.intersection(row), Hit::Cat(i)));
            }
            x += w + 6.0 * s;
            total += w + 6.0 * s;
        }
        self.cat_scroll = self.cat_scroll.clamp(0.0, (total - row.w).max(0.0));
        let mut y = row.bottom() + 12.0 * s;
        let cat = &CATEGORIES[self.panel.conv_cat];
        for (lbl, from) in [(t("From"), true), (t("To"), false)] {
            ui::label(ui, lbl, BOLD, 12.0, area.x + 4.0 * s, y + 8.0 * s, c.on_surface_variant, area);
            y += 18.0 * s;
            let cols = 6usize.min(cat.units.len()).max(1);
            let gap = 5.0 * s;
            let w = (area.w - gap * (cols as f32 - 1.0)) / cols as f32;
            let h = 32.0 * s;
            for (i, (unit, _)) in cat.units.iter().enumerate() {
                let r = Rect::new(area.x + (i % cols) as f32 * (w + gap), y + (i / cols) as f32 * (h + gap), w, h);
                let on = if from { i == self.panel.conv_from } else { i == self.panel.conv_to };
                chip_paint(ui, &format!("{}:{i}", if from { "from" } else { "to" }), r, unit, on, area);
                self.hits.push((r, if from { Hit::From(i) } else { Hit::To(i) }));
            }
            y += cat.units.len().div_ceil(cols) as f32 * (h + gap) + 6.0 * s;
        }
        y
    }

    fn paint_history(&mut self, ui: &mut Ui, area: Rect, open: f32) {
        let s = ui.scale;
        let c = &ui.theme.roles;
        ui.scene.push_solid(area, 0.0, Color::BLACK.with_alpha(0.25 * open));
        self.hits.push((area, Hit::HistoryScrim));
        // The sheet drops from under the display.
        let h = (area.h * 0.78).max(200.0 * s);
        let sheet = Rect::new(area.x, area.y - h * (1.0 - open), area.w, h);
        let start = ui.scene.cmds.len();
        ui::pane(ui.scene, ui.theme, sheet, leafy_render::Corners::uniform(26.0 * s), c.container_high);
        self.hits.push((sheet, Hit::HistoryScrim));
        let head = Rect::new(sheet.x + 20.0 * s, sheet.y + 8.0 * s, sheet.w - 40.0 * s, 40.0 * s);
        ui::label(ui, t("History"), BOLD, 16.0, head.x, head.y + head.h * 0.5, c.on_surface, sheet);
        if !self.history.is_empty() {
            let clear = Rect::new(sheet.right() - 130.0 * s, head.y + 2.0 * s, 116.0 * s, 36.0 * s);
            ui::pill_button(ui, "hclear", clear, Some(glyph::TRASH), t("Clear"), false);
            self.hits.push((clear, Hit::HistoryClear));
        }
        let list = Rect::new(sheet.x + 10.0 * s, head.bottom() + 6.0 * s, sheet.w - 20.0 * s, sheet.bottom() - head.bottom() - 16.0 * s);
        if self.history.is_empty() {
            ui::label_centered(ui, t("No calculations yet"), REGULAR, 14.0, list, c.on_surface_variant);
        }
        let row_h = 60.0 * s;
        let gap = 3.0 * s;
        self.history_scroll = self.history_scroll.clamp(0.0, (self.history.len() as f32 * (row_h + gap) - list.h).max(0.0));
        let n = self.history.len();
        for i in 0..n {
            let y = list.y + i as f32 * (row_h + gap) - self.history_scroll;
            if y + row_h < list.y || y > list.bottom() {
                continue;
            }
            let row = Rect::new(list.x, y, list.w, row_h);
            let hov = ui.hover_mix(&format!("h:{i}"), row);
            ui::pane(ui.scene, ui.theme, row, ui::row_corners(i, n, 20.0 * s, 6.0 * s), c.container_highest.with_alpha(0.55 + 0.45 * hov));
            let (expr, ans) = self.history[i].clone();
            let e = ui::fit(ui, &pretty(&expr), REGULAR, 13.0, row.w - 32.0 * s);
            let ew = ui.text.measure(&e, REGULAR, 13.0 * s);
            ui::label(ui, &e, REGULAR, 13.0, row.right() - 16.0 * s - ew, row.y + 20.0 * s, c.on_surface_variant, row.intersection(list));
            let a = format!("= {}", pretty(&ans));
            let aw = ui.text.measure(&a, BOLD, 18.0 * s);
            ui::label(ui, &a, BOLD, 18.0, row.right() - 16.0 * s - aw, row.y + 42.0 * s, c.on_surface, row.intersection(list));
            self.hits.push((row.intersection(list), Hit::HistoryRow(i)));
        }
        ui.scene.fade_from(start, open.clamp(0.0, 1.0));
    }
}

fn chip_paint(ui: &mut Ui, id: &str, r: Rect, label: &str, on: bool, clip: Rect) {
    let c = &ui.theme.roles;
    let hov = ui.hover_mix(id, r);
    let m = ui.fx.mix(&format!("{id}:on"), if on { 1.0 } else { 0.0 });
    let radius = r.h * (0.5 - 0.2 * m);
    let bg = ui.theme.control().mix(c.primary, m);
    leafy_shell::pane(ui.scene, ui.theme, r, leafy_render::Corners::uniform(radius), bg.mix(c.container_highest, hov * (1.0 - m)));
    let fg = c.on_surface.mix(c.on_primary, m);
    let w = ui.text.measure(label, BOLD, 13.0 * ui.scale);
    ui::label(ui, label, BOLD, 13.0, r.x + (r.w - w) * 0.5, r.y + r.h * 0.5, fg, r.intersection(clip));
}

impl App for Calc {
    fn app_id(&self) -> &'static str {
        "leafy-calc"
    }

    fn title(&self) -> String {
        t("Calculator").to_string()
    }

    fn size(&self) -> (u32, u32) {
        (400, 660)
    }

    fn min_size(&self) -> (u32, u32) {
        (320, 500)
    }

    fn paint(&mut self, ui: &mut Ui, area: Rect) {
        self.hits.clear();
        let s = ui.scale;
        let pad = 14.0 * s;
        let inner = Rect::new(area.x + pad, area.y + pad, area.w - pad * 2.0, area.h - pad * 2.0);
        let tabs = Rect::new(inner.x, inner.y, inner.w, 40.0 * s);
        // A new mode: what the old one showed slides out and fades, then the
        // new one comes in from the other side; the keypad and the display
        // change size under them.
        let real = self.panel.mode;
        if real != self.seen_mode {
            self.turn = Some((self.seen_mode, Instant::now()));
            self.seen_mode = real;
        }
        let (mode, alpha, dx) = match self.turn {
            Some((from, at)) if at.elapsed().as_secs_f32() < TURN_S => {
                let p = at.elapsed().as_secs_f32() / TURN_S;
                let way = if real > from { 1.0 } else { -1.0 };
                if p < TURN_OUT {
                    let q = p / TURN_OUT;
                    (from, 1.0 - q, -way * 24.0 * s * q * q)
                } else {
                    let q = 1.0 - (1.0 - (p - TURN_OUT) / (1.0 - TURN_OUT)).powi(3);
                    (real, q, way * 48.0 * s * (1.0 - q))
                }
            }
            _ => {
                self.turn = None;
                (real, 1.0, 0.0)
            }
        };
        let turning = self.turn.is_some();
        let from = self.turn.map_or(real, |t| t.0);
        let disp_h = ui.fx.mix("disp", if real == 2 { 140.0 } else { 170.0 }) * s;
        let disp_h = disp_h.min(inner.h * 0.3);
        // The display runs to the window's edges, rounded only at the bottom
        // (Android's calculator); the mode tabs sit on it.
        let card = Rect::new(area.x, area.y, area.w, tabs.bottom() + 4.0 * s + disp_h - area.y);
        let big = (36.0 * s).min(card.h * 0.5);
        ui::pane(ui.scene, ui.theme, card, leafy_render::Corners { tl: 0.0, tr: 0.0, br: big, bl: big }, ui.theme.card());
        let segs = ui::segmented(ui, "mode", tabs, &[(t("Basic"), '\u{e538}'), (t("Scientific"), '\u{ebe4}'), (t("Converter"), '\u{e6b8}')], real);
        for (i, r) in segs.into_iter().enumerate() {
            self.hits.push((r, Hit::Mode(i)));
        }
        let tab_hits = self.hits.len();
        let display = Rect::new(inner.x, tabs.bottom() + 4.0 * s, inner.w, disp_h);
        self.panel.mode = mode;
        let start = ui.scene.cmds.len();
        self.paint_display(ui, display);
        // Between the two without a converter the display stays as it is.
        if from == 2 || real == 2 {
            ui.scene.fade_from(start, alpha);
        }
        let y0 = display.bottom() + 16.0 * s;
        let units = CATEGORIES[self.panel.conv_cat].units.len();
        let y = y0 + ui.fx.mix("middle", middle(real, units)) * s;
        let start = ui.scene.cmds.len();
        if mode == 1 {
            let cols = 5;
            let gap = 6.0 * s;
            let w = (inner.w - gap * (cols as f32 - 1.0)) / cols as f32;
            let h = 38.0 * s;
            for (i, k) in SCI.iter().enumerate() {
                let r = Rect::new(inner.x + (i % cols) as f32 * (w + gap), y0 + (i / cols) as f32 * (h + gap), w, h);
                self.key_button(ui, r, k, true);
            }
        } else if mode == 2 {
            self.paint_conv(ui, inner, y0);
        }
        if turning {
            ui.scene.transform_from(start, (0.0, 0.0), 1.0, dx, 0.0);
            ui.scene.clip_from(start, Rect::new(area.x, y0, area.w, (y - y0).max(0.0)));
            ui.scene.fade_from(start, alpha);
        }
        // Keypad: fills what is left. The converter's has no operators:
        // (label, column, row, columns spanned).
        let gap = 8.0 * s;
        let cols = 4;
        let keys: Vec<(&str, usize, usize, usize)> = if mode == 2 {
            vec![
                ("7", 0, 0, 1), ("8", 1, 0, 1), ("9", 2, 0, 1), ("DEL", 3, 0, 1),
                ("4", 0, 1, 1), ("5", 1, 1, 1), ("6", 2, 1, 1), ("C", 3, 1, 1),
                ("1", 0, 2, 1), ("2", 1, 2, 1), ("3", 2, 2, 1), ("±", 3, 2, 1),
                ("0", 0, 3, 3), (",", 3, 3, 1),
            ]
        } else {
            BASIC.iter().enumerate().map(|(i, k)| (*k, i % cols, i / cols, 1)).collect()
        };
        let rows = keys.iter().map(|k| k.2 + 1).max().unwrap_or(1);
        let w = (inner.w - gap * (cols as f32 - 1.0)) / cols as f32;
        let h = ((inner.bottom() - y - gap * (rows as f32 - 1.0)) / rows as f32).clamp(30.0 * s, w);
        let top = inner.bottom() - rows as f32 * h - (rows as f32 - 1.0) * gap;
        let start = ui.scene.cmds.len();
        for (k, col, row, span) in keys {
            let kw = w * span as f32 + gap * (span as f32 - 1.0);
            let r = Rect::new(inner.x + col as f32 * (w + gap), top + row as f32 * (h + gap), kw, h);
            self.key_button(ui, r, k, false);
        }
        if from == 2 || real == 2 {
            ui.scene.fade_from(start, alpha);
        }
        self.panel.mode = real;
        if mode != real {
            // Nothing of the mode on its way out can be pressed.
            self.hits.truncate(tab_hits);
        }
        let open = ui.fx.spring("history", if self.history_open { 1.0 } else { 0.0 });
        if open > 0.005 {
            let below = Rect::new(area.x, display.bottom() + 6.0 * s, area.w, area.bottom() - display.bottom() - 6.0 * s);
            let sheet_area = Rect::new(below.x + pad, below.y, below.w - pad * 2.0, below.h - pad);
            // Keys below the sheet must not take clicks while it is open.
            if self.history_open {
                self.hits.retain(|(r, _)| r.bottom() <= below.y);
            }
            self.paint_history(ui, sheet_area, open.clamp(0.0, 1.05));
        }
    }

    fn event(&mut self, cx: &mut Cx, _area: Rect, ev: &Ev) {
        match ev {
            Ev::Down { x, y, button } if *button == BTN_LEFT => self.click(cx, *x, *y),
            Ev::Up { .. } => cx.redraw(),
            Ev::Scroll { dx, dy, .. } => {
                if self.history_open {
                    self.history_scroll = (self.history_scroll + dy * 48.0 * cx.scale).max(0.0);
                } else if self.panel.mode == 2 {
                    self.cat_scroll = (self.cat_scroll + (dy + dx) * 48.0 * cx.scale).max(0.0);
                }
                cx.redraw();
            }
            Ev::Key(k) => self.key(cx, k),
            _ => {}
        }
    }

    fn animating(&self) -> bool {
        self.turn.is_some() || self.rise.as_ref().is_some_and(|(at, _)| at.elapsed() < Duration::from_millis(340))
            || self.flash.as_ref().is_some_and(|(at, _)| at.elapsed() < Duration::from_millis(400))
            || self.copied.is_some_and(|at| at.elapsed() < Duration::from_millis(1300))
    }

    fn closing(&mut self) {
        crate::kit::keep(&self.mine, &[("calc_angle", leafy_core::appset::Change::Index(!self.panel.deg as usize))]);
    }

    fn wakeup(&self) -> Option<Duration> {
        // Currency rates arrive from a background thread.
        (self.panel.mode == 2 && CATEGORIES[self.panel.conv_cat].id == "currency").then_some(Duration::from_millis(500))
    }

    fn poll(&mut self) -> bool {
        if self.panel.mode == 2 && CATEGORIES[self.panel.conv_cat].id == "currency" {
            let before = self.panel.result.clone();
            let (f, to) = (self.panel.conv_from, self.panel.conv_to);
            self.panel.set_to(to);
            self.panel.set_from(f);
            return before != self.panel.result;
        }
        false
    }
}
