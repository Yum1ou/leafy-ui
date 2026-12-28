//! Sound effects: the equalizer, bass, width, the tablet's speakers, the
//! DAC's own equalizer and songs that overlap. It only changes `[fx]` in the
//! config; the shell (`leafy_core::fx`) and Leafy Music do the rest.

use crate::app::{App, Cursor, Cx, Ev, Ui, BTN_LEFT};
use crate::kit::{self, Hits, Scroll};
use crate::ui;
use leafy_core::config::Config;
use leafy_core::dacq::{self, Status};
use leafy_core::fx::{FxConfig, BANDS, FADES, FREQS, MOST, PRESETS};
use leafy_core::i18n::t;
use leafy_core::layout::Rect;
use leafy_render::png::Image;
use leafy_render::Corners;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Hit {
    On,
    Preset(usize),
    Band(usize),
    Bass,
    Clarity,
    Width,
    Crossfeed,
    Speaker,
    Dac,
    Fade(usize),
}

pub struct FxWin {
    c: FxConfig,
    seen: Option<SystemTime>,
    hits: Hits<Hit>,
    scroll: Scroll,
    /// The slider that is held, and its track.
    held: Option<(Hit, Rect)>,
    saved: Instant,
    late: bool,
    dac: Status,
    looked: Instant,
    curve: Option<(String, Arc<Image>)>,
}

fn stamp() -> Option<SystemTime> {
    std::fs::metadata(leafy_core::paths::config_file()).and_then(|m| m.modified()).ok()
}

fn load() -> FxConfig {
    Config::load(&leafy_core::paths::config_file()).map(|c| c.fx).unwrap_or_default()
}

fn hz(f: f32) -> String {
    if f >= 1000.0 { format!("{}k", f / 1000.0) } else { format!("{f:.0}") }
}

/// Where a band's slider is: 1 at the top.
fn part(gain: f32) -> f32 {
    (gain + MOST) / (2.0 * MOST)
}

impl FxWin {
    pub fn new() -> FxWin {
        FxWin {
            c: load(),
            seen: stamp(),
            hits: Hits::new(),
            scroll: Scroll::default(),
            held: None,
            saved: Instant::now(),
            late: false,
            dac: dacq::status(),
            looked: Instant::now(),
            curve: None,
        }
    }

    fn save(&mut self) {
        let file = leafy_core::paths::config_file();
        // A config that cannot be read must not be replaced by the defaults.
        if let Ok(mut c) = Config::load(&file) {
            c.fx = self.c.clone();
            if c.save(&file).is_ok() {
                crate::app::session_request("reload");
            }
        }
        (self.seen, self.saved, self.late) = (stamp(), Instant::now(), false);
    }

    fn slide(&mut self, what: Hit, track: Rect, x: f32, y: f32) {
        let f = ((x - track.x) / track.w).clamp(0.0, 1.0);
        let c = &mut self.c;
        match what {
            Hit::Band(i) => {
                let g = (1.0 - ((y - track.y) / track.h).clamp(0.0, 1.0)) * 2.0 * MOST - MOST;
                c.bands[i] = if g.abs() < 0.6 { 0.0 } else { (g * 2.0).round() / 2.0 };
            }
            Hit::Bass => c.bass = (f * 20.0).round() / 20.0,
            Hit::Clarity => c.clarity = (f * 20.0).round() / 20.0,
            Hit::Crossfeed => c.crossfeed = (f * 20.0).round() / 20.0,
            // (The middle is how it was recorded.)
            Hit::Width => c.width = if (f - 0.5).abs() < 0.03 { 1.0 } else { (f * 40.0).round() / 20.0 },
            _ => return,
        }
        c.on = true;
        if self.saved.elapsed() > Duration::from_millis(90) {
            self.save();
        } else {
            self.late = true;
        }
    }

    fn act(&mut self, h: Hit) {
        let c = &mut self.c;
        match h {
            Hit::On => c.on = !c.on,
            Hit::Preset(i) => (c.bands, c.on) = (PRESETS[i].1, true),
            Hit::Speaker => c.speaker = !c.speaker,
            Hit::Dac => c.dac = !c.dac,
            Hit::Fade(i) => {
                c.fade = FADES[i];
                leafy_core::mpv::fade(c.fade);
            }
            _ => return,
        }
        self.save();
    }

    fn slider(&mut self, ui: &mut Ui, a: Rect, card: Rect, y: f32, what: Hit, title: &str, value: &str, f: f32) {
        let s = ui.scale;
        let r = kit::slider(ui, Rect::new(card.x + 20.0 * s, a.y, card.w - 40.0 * s, a.h), y, t(title), value, f);
        self.hits.add_in(Rect::new(r.x, r.y - 6.0 * s, r.w, r.h + 12.0 * s), a, what);
    }

    /// A row with a switch and what it does; returns the next one's top.
    #[allow(clippy::too_many_arguments)]
    fn switch(&mut self, ui: &mut Ui, a: Rect, y: f32, at: (usize, usize), what: Hit, title: &str, about: &str, on: bool) -> f32 {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        let w = a.w - 112.0 * s;
        let lines = leafy_shell::notify::wrap_lines(ui.text, about, ui::REGULAR, 13.0 * s, w, 4);
        let r = Rect::new(a.x, y, a.w, (44.0 + 18.0 * lines.len() as f32).max(56.0) * s);
        ui::pane(ui.scene, ui.theme, r, ui::row_corners(at.0, at.1, 22.0 * s, 6.0 * s), ui.theme.card());
        let top = if lines.is_empty() { r.y + r.h * 0.5 } else { r.y + 21.0 * s };
        ui::label(ui, t(title), ui::BOLD, 15.0, r.x + 20.0 * s, top, c.on_surface, a);
        for (i, l) in lines.iter().enumerate() {
            ui::label(ui, l, ui::REGULAR, 13.0, r.x + 20.0 * s, r.y + (41.0 + 18.0 * i as f32) * s, c.on_surface_variant, a);
        }
        let k = ui.fx.mix(&format!("{what:?}"), if on { 1.0 } else { 0.0 });
        let track = Rect::new(r.right() - 72.0 * s, r.y + (r.h - 32.0 * s) * 0.5, 52.0 * s, 32.0 * s);
        leafy_shell::settings::paint_switch(ui.scene, ui.theme, track, k, s);
        self.hits.add_in(r, a, what);
        r.bottom() + 3.0 * s
    }

    fn paint_bands(&mut self, ui: &mut Ui, a: Rect, card: Rect) {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        let col = (card.w - 24.0 * s) / BANDS as f32;
        let (top, h) = (card.y + 40.0 * s, card.h - 78.0 * s);
        let at = |i: usize| card.x + 12.0 * s + (i as f32 + 0.5) * col;
        // The whole curve, bass and clarity too, behind the sliders.
        let (w, ph) = ((card.w - 24.0 * s) as usize, h as usize);
        let key = format!("{w} {ph} {:?} {:?}", self.c, c.primary);
        if self.curve.as_ref().is_none_or(|p| p.0 != key) {
            let points: Vec<(f32, f32)> = (0..=w / 4)
                .map(|i| {
                    let x = (i * 4) as f32;
                    let f = FREQS[0] * 2f32.powf(x / col - 0.5);
                    (x, (1.0 - part(self.c.response(f, false).clamp(-MOST, MOST))) * h)
                })
                .collect();
            let picture = kit::lines(w, ph, 2.5 * s, &[(points, c.primary.with_alpha(if self.c.on { 0.55 } else { 0.25 }))]);
            self.curve = Some((key, Arc::new(picture)));
        }
        for db in [-6.0, 0.0, 6.0] {
            let y = top + (1.0 - part(db)) * h;
            ui.scene.push_solid(Rect::new(card.x + 12.0 * s, y, card.w - 24.0 * s, s.max(1.0)), 0.0, c.outline.with_alpha(if db == 0.0 { 0.45 } else { 0.2 }));
        }
        if let Some((_, p)) = &self.curve {
            ui.scene.push_image(Rect::new(card.x + 12.0 * s, top, w as f32, ph as f32), 0.0, p.clone());
        }
        for i in 0..BANDS {
            let g = self.c.bands[i];
            let x = at(i);
            let held = self.held.is_some_and(|h| h.0 == Hit::Band(i));
            let cell = Rect::new(x - col * 0.5, top - 14.0 * s, col, h + 28.0 * s);
            let hov = ui.hover_mix(&format!("band{i}"), cell).max(held as u8 as f32);
            let bar = Rect::new(x - 3.0 * s, top, 6.0 * s, h);
            ui::pane(ui.scene, ui.theme, bar, Corners::uniform(3.0 * s), ui.theme.control());
            let y = top + (1.0 - part(g)) * h;
            let zero = top + h * 0.5;
            let ink = if self.c.on { c.primary } else { c.on_surface_variant };
            if (y - zero).abs() > 1.0 {
                ui.scene.push_solid(Rect::new(bar.x, y.min(zero), bar.w, (y - zero).abs()), 3.0 * s, ink);
            }
            let (kw, kh) = ((22.0 + 4.0 * hov) * s, (12.0 + 2.0 * hov) * s);
            let knob = Rect::new(x - kw * 0.5, y - kh * 0.5, kw, kh);
            ui::pane(ui.scene, ui.theme, knob, Corners::uniform(kh * 0.3), ink);
            let text = if g == 0.0 { "0".into() } else { format!("{g:+}").replace('-', "−") };
            ui::label_centered(ui, &text, ui::BOLD, 12.0, Rect::new(cell.x, card.y + 8.0 * s, col, 18.0 * s), if g == 0.0 { c.on_surface_variant } else { c.on_surface });
            ui::label_centered(ui, &hz(FREQS[i]), ui::REGULAR, 12.0, Rect::new(cell.x, card.bottom() - 26.0 * s, col, 18.0 * s), c.on_surface_variant);
            self.hits.add_in(cell, a, Hit::Band(i));
        }
    }
}

impl App for FxWin {
    fn app_id(&self) -> &'static str {
        "leafy-fx"
    }
    fn title(&self) -> String {
        t("Sound effects").into()
    }
    fn size(&self) -> (u32, u32) {
        (620, 760)
    }
    fn min_size(&self) -> (u32, u32) {
        (360, 420)
    }

    fn paint(&mut self, ui: &mut Ui, area: Rect) {
        self.hits.clear();
        let s = ui.scale;
        let pad = 16.0 * s;
        let a = Rect::new(area.x + pad, area.y + pad, area.w - 2.0 * pad, area.h - pad);
        let start = ui.scene.cmds.len();
        let mut y = a.y - self.scroll.at;
        y = self.switch(ui, a, y, (0, 1), Hit::On, "Sound effects", t("For everything that plays here"), self.c.on) + 11.0 * s;
        let names: Vec<&str> = PRESETS.iter().map(|p| t(p.0)).collect();
        y = kit::chips(ui, &mut self.hits, "preset", a, y, "", &names, self.c.preset(), Hit::Preset);
        let card = Rect::new(a.x, y, a.w, 250.0 * s);
        ui::pane(ui.scene, ui.theme, card, Corners::uniform(22.0 * s), ui.theme.card());
        self.paint_bands(ui, a, card);
        y = card.bottom() + 12.0 * s;

        let card = Rect::new(a.x, y, a.w, 4.0 * 52.0 * s + 26.0 * s);
        ui::pane(ui.scene, ui.theme, card, Corners::uniform(22.0 * s), ui.theme.card());
        let per = |v: f32| format!("{:.0}%", v * 100.0);
        let c = self.c.clone();
        let width = if c.width == 0.0 { t("Mono").to_string() } else if c.width == 1.0 { t("As recorded").to_string() } else { per(c.width) };
        let rows = [
            (Hit::Bass, "Bass", per(c.bass), c.bass),
            (Hit::Clarity, "Clarity", per(c.clarity), c.clarity),
            (Hit::Width, "Stereo width", width, c.width * 0.5),
            (Hit::Crossfeed, "Closer to speakers on headphones", per(c.crossfeed), c.crossfeed),
        ];
        for (i, (hit, title, value, f)) in rows.into_iter().enumerate() {
            self.slider(ui, a, card, card.y + (14.0 + 52.0 * i as f32) * s, hit, title, &value, f);
        }
        y = card.bottom() + 12.0 * s;

        y = self.switch(ui, a, y, (0, 2), Hit::Speaker, "Better built-in speakers", t("Clearer voices and fuller bass, only while the computer's own speakers play"), c.speaker);
        let about = match self.dac {
            Status::Missing => t("The curve goes into the DAC, also when music plays straight to it. Now: none with an equalizer is plugged in (SNOWSKY TINY A)."),
            Status::Old => t("This DAC's firmware is too old for that: update it to 1.3.0 or newer in FiiO Control."),
            Status::Closed => t("LeafyUI may not reach this DAC yet: plug it in again after an update of LeafyUI."),
            Status::Ready => t("The curve goes into the DAC, also when music plays straight to it. Its saved presets stay as they are."),
        };
        y = self.switch(ui, a, y, (1, 2), Hit::Dac, "Equalizer in the DAC", about, c.dac) + 9.0 * s;

        let fades: Vec<String> = FADES.iter().map(|n| if *n == 0 { t("Off").to_string() } else { format!("{n} s") }).collect();
        y = kit::chips(ui, &mut self.hits, "fade", a, y, t("Songs of Leafy Music overlap (not when it plays straight to a DAC)"), &fades.iter().map(String::as_str).collect::<Vec<_>>(), FADES.iter().position(|n| *n == c.fade), Hit::Fade);
        let height = y + self.scroll.at - a.y;
        ui::clip_page(ui, start, a);
        self.scroll.fit(a, height);
        self.scroll.bar(ui);
    }

    fn event(&mut self, cx: &mut Cx, _area: Rect, ev: &Ev) {
        if let Some((what, track)) = self.held {
            match ev {
                Ev::Move(x, y) => self.slide(what, track, *x, *y),
                Ev::Up { .. } => {
                    self.held = None;
                    self.save();
                }
                _ => return,
            }
            cx.cursor = Cursor::Grabbing;
            cx.redraw();
            return;
        }
        if let Ev::Down { x, y, button } = ev {
            if *button == BTN_LEFT {
                let what = self.hits.at(*x, *y).filter(|h| matches!(h, Hit::Band(_) | Hit::Bass | Hit::Clarity | Hit::Width | Hit::Crossfeed));
                if let Some(track) = what.and_then(|h| self.hits.rect(|r| *r == h)) {
                    let what = what.unwrap_or(Hit::On);
                    // A band's slider is shorter than what can be hit.
                    let more = if matches!(what, Hit::Band(_)) { 14.0 * cx.scale } else { 0.0 };
                    let track = Rect::new(track.x, track.y + more, track.w, track.h - 2.0 * more);
                    self.held = Some((what, track));
                    self.slide(what, track, *x, *y);
                    cx.redraw();
                    return;
                }
            }
        }
        // Over a band the wheel turns it.
        if let Ev::Scroll { x, y, dy, .. } = ev {
            if let (Some(Hit::Band(i)), true) = (self.hits.at(*x, *y), dy.abs() >= 0.99) {
                self.c.bands[i] = (self.c.bands[i] - dy.signum() * 0.5).clamp(-MOST, MOST);
                (self.c.on, self.late) = (true, true);
                cx.redraw();
                return;
            }
        }
        if self.scroll.event(cx, ev) {
            return;
        }
        if let Ev::Up { x, y, .. } = ev {
            if !self.scroll.dragged() {
                if let Some(h) = self.hits.at(*x, *y) {
                    self.act(h);
                }
            }
        }
        cx.redraw();
    }

    fn wakeup(&self) -> Option<Duration> {
        Some(Duration::from_millis(if self.late { 90 } else { 1000 }))
    }

    fn poll(&mut self) -> bool {
        if self.late && self.saved.elapsed() > Duration::from_millis(90) {
            self.save();
        }
        let mut fresh = false;
        if self.held.is_none() && !self.late && stamp() != self.seen {
            self.seen = stamp();
            let c = load();
            fresh = c != self.c;
            self.c = c;
        }
        if self.looked.elapsed() > Duration::from_secs(2) {
            self.looked = Instant::now();
            let dac = dacq::status();
            fresh |= dac != self.dac;
            self.dac = dac;
        }
        fresh
    }

    fn closing(&mut self) {
        if self.late {
            self.save();
        }
    }
}
