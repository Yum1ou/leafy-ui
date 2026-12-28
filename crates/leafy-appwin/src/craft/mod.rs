//! `leafy-app craft`: a light launcher for Minecraft (Java Edition). Setups
//! on the left, the one picked on the right with its mods; the work itself
//! is in `engine.rs`.

mod engine;

use crate::app::{sym, App, Cx, Ev, Ui};
use crate::kit::{self, Hits, Line, Scroll};
use crate::ui::{self, glyph};
use engine::{Account, Found, Res, Say, Setup, Version};
use leafy_core::i18n::t;
use leafy_core::layout::Rect;
use leafy_core::Color;
use leafy_render::Corners;
use std::path::PathBuf;
use std::process::Child;
use std::sync::mpsc::Receiver;
use std::sync::Mutex;
use std::time::Duration;

#[derive(Clone, PartialEq, Debug)]
enum Hit {
    Nothing,
    Setup(usize),
    New,
    Play,
    Stop,
    Folder,
    Delete,
    Mem,
    Mod(usize),
    ModDrop(usize),
    Take(usize),
    Faster,
    Account,
    // The windows inside.
    Version(usize),
    Fabric,
    WithFaster,
    Beta,
    Create,
    Close,
    SignIn,
    SignOut,
    Page,
}

/// What a finished job brings.
enum Out {
    Versions(Vec<Version>),
    Made(Setup),
    Started(String, Child),
    Mods,
    Found(String, Vec<Found>),
    Account(Account),
}

struct Job {
    say: Say,
    rx: Mutex<Receiver<Res<Out>>>,
}

enum Dialog {
    New { line: Line, picked: Option<String>, fabric: bool, faster: bool, beta: bool },
    Account(Line),
}

pub struct Craft {
    setups: Vec<Setup>,
    at: usize,
    mods: Vec<(PathBuf, bool)>,
    versions: Vec<Version>,
    who: Option<Account>,
    /// Work with a bar of its own, and quiet work (lists, searches).
    job: Option<Job>,
    quiet: Option<Job>,
    game: Option<(String, Child)>,
    search: Line,
    /// Words typed and not looked for yet.
    typed: Option<std::time::Instant>,
    found: Option<(String, Vec<Found>)>,
    dialog: Option<Dialog>,
    note: Option<String>,
    /// Pressed once: the next press deletes.
    sure: Option<std::time::Instant>,
    hits: Hits<Hit>,
    left: Scroll,
    right: Scroll,
    list: Scroll,
    drag: bool,
    /// The most memory a game may be given, MiB.
    most: u32,
}

fn job(f: impl FnOnce(&Say) -> Res<Out> + Send + 'static) -> Job {
    let say = Say::default();
    let theirs = say.clone();
    Job { say, rx: kit::background(move || f(&theirs)).into() }
}

impl Craft {
    pub fn new() -> Craft {
        let mut c = Craft {
            setups: Setup::all(),
            at: 0,
            mods: Vec::new(),
            versions: Vec::new(),
            who: Account::read(),
            job: None,
            quiet: None,
            game: None,
            search: Line::new("", "Search for mods on Modrinth", glyph::MAGNIFYING_GLASS),
            typed: None,
            found: None,
            dialog: None,
            note: None,
            sure: None,
            hits: Hits::new(),
            left: Scroll::default(),
            right: Scroll::default(),
            list: Scroll::default(),
            drag: false,
            most: engine::all_mem(),
        };
        c.pick(0);
        c
    }

    fn pick(&mut self, i: usize) {
        self.at = i;
        self.mods = self.setups.get(i).map(engine::mods).unwrap_or_default();
        self.search = Line::new("", "Search for mods on Modrinth", glyph::MAGNIFYING_GLASS);
        (self.found, self.typed, self.sure) = (None, None, None);
        self.right.at = 0.0;
    }

    fn open_new(&mut self) {
        self.dialog = Some(Dialog::New { line: Line::new("", "Version, e.g. 1.21.1", glyph::MAGNIFYING_GLASS), picked: None, fabric: true, faster: true, beta: false });
        self.list.at = 0.0;
        if self.versions.is_empty() && self.quiet.is_none() {
            self.quiet = Some(job(|_| engine::versions().map(Out::Versions)));
        }
    }

    /// The versions the dialog shows.
    fn shown(&self) -> Vec<&Version> {
        let Some(Dialog::New { line, beta, .. }) = &self.dialog else { return Vec::new() };
        self.versions.iter().filter(|v| (v.release || *beta) && v.id.contains(line.text())).take(300).collect()
    }

    fn press(&mut self, h: Hit) {
        let setup = self.setups.get(self.at).cloned();
        let busy = self.job.is_some();
        if h != Hit::Delete {
            self.sure = None;
        }
        match h {
            Hit::Setup(i) => self.pick(i),
            Hit::New => self.open_new(),
            Hit::Account => self.dialog = Some(Dialog::Account(Line::new(&engine::client().unwrap_or_default(), "Application (client) ID", '\u{e2fa}'))),
            Hit::Close => self.dialog = None,
            Hit::Folder => {
                if let Some(s) = setup {
                    crate::app::open_path(&s.dir());
                }
            }
            Hit::Play if !busy && self.game.is_none() => {
                if let Some(s) = setup {
                    let who = self.who.clone();
                    self.note = None;
                    self.job = Some(job(move |say| engine::play(&s, who, say).map(|c| Out::Started(s.name.clone(), c))));
                }
            }
            Hit::Stop => {
                // Asked, not killed: Java then runs what it has to at the end.
                if let Some((_, c)) = self.game.as_ref() {
                    let _ = std::process::Command::new("kill").arg(c.id().to_string()).status();
                }
            }
            Hit::Delete => {
                if self.sure.is_none_or(|t| t.elapsed() > Duration::from_secs(5)) {
                    self.sure = Some(std::time::Instant::now());
                    self.note = Some(t("Its worlds go to the trash too. Press once more to delete").into());
                } else if let Some(s) = setup.filter(|_| !busy && self.game.is_none()) {
                    match leafy_core::fsio::trash(&s.dir()) {
                        Ok(_) => {
                            self.note = None;
                            self.setups.remove(self.at);
                            self.pick(0);
                        }
                        Err(e) => self.note = Some(e.to_string()),
                    }
                }
            }
            Hit::Mod(i) => {
                if let (Some((p, on)), Some(s)) = (self.mods.get(i), setup) {
                    engine::switch(p, !on);
                    self.mods = engine::mods(&s);
                }
            }
            Hit::ModDrop(i) => {
                if let (Some((p, _)), Some(s)) = (self.mods.get(i), setup) {
                    let _ = leafy_core::fsio::trash(p);
                    self.mods = engine::mods(&s);
                }
            }
            Hit::Take(i) if !busy => {
                if let (Some(s), Some(m)) = (setup, self.found.as_ref().and_then(|f| f.1.get(i)).map(|m| m.slug.clone())) {
                    self.job = Some(job(move |say| engine::add_mod(&s, &m, say).map(|_| Out::Mods)));
                }
            }
            Hit::Faster if !busy => {
                if let Some(s) = setup {
                    self.job = Some(job(move |say| {
                        let got = engine::FASTER.iter().filter(|m| engine::add_mod(&s, m, say).is_ok()).count();
                        if got > 0 { Ok(Out::Mods) } else { Err(t("Not made for this version").into()) }
                    }));
                }
            }
            Hit::Version(i) => {
                let id = self.shown().get(i).map(|v| v.id.clone());
                if let Some(Dialog::New { picked, .. }) = self.dialog.as_mut() {
                    *picked = id;
                }
            }
            Hit::Fabric | Hit::WithFaster | Hit::Beta => {
                if let Some(Dialog::New { fabric, faster, beta, .. }) = self.dialog.as_mut() {
                    let b = match h { Hit::Fabric => fabric, Hit::Beta => beta, _ => faster };
                    *b = !*b;
                }
            }
            Hit::Create if !busy => {
                if let Some(Dialog::New { picked: Some(id), fabric, faster, .. }) = &self.dialog {
                    if let Some(v) = self.versions.iter().find(|v| v.id == *id).cloned() {
                        let (fabric, faster) = (*fabric, *faster);
                        self.note = None;
                        self.job = Some(job(move |say| engine::create(&v, fabric, faster, say).map(Out::Made)));
                        self.dialog = None;
                    }
                }
            }
            Hit::SignIn if !busy => {
                if let Some(Dialog::Account(l)) = &self.dialog {
                    if engine::set_client(l.text()) {
                        self.note = None;
                        self.job = Some(job(|say| engine::sign_in(say).map(Out::Account)));
                    } else {
                        self.note = Some(t("That is not an application number").into());
                    }
                }
            }
            Hit::SignOut => {
                Account::forget();
                self.who = None;
            }
            Hit::Page => crate::app::open_url("https://www.microsoft.com/link"),
            _ => {}
        }
    }

    fn done(&mut self, out: Out) {
        match out {
            Out::Versions(v) => self.versions = v,
            Out::Made(s) => {
                self.setups.insert(0, s);
                self.pick(0);
            }
            Out::Started(name, c) => self.game = Some((name, c)),
            Out::Mods => self.mods = self.setups.get(self.at).map(engine::mods).unwrap_or_default(),
            Out::Found(words, f) => self.found = Some((words, f)),
            Out::Account(a) => {
                self.who = Some(a);
                self.dialog = None;
            }
        }
    }

    fn set_mem(&mut self, x: f32) {
        if let (Some(r), Some(s)) = (self.hits.rect(|h| *h == Hit::Mem), self.setups.get_mut(self.at)) {
            let f = ((x - r.x) / r.w).clamp(0.0, 1.0);
            let steps = (self.most - 1024) / 256;
            s.mem = 1024 + (f * steps as f32).round() as u32 * 256;
        }
    }

    fn paint_left(&mut self, ui: &mut Ui, r: Rect) {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        // Who plays.
        let who = Rect::new(r.x, r.y, r.w, 54.0 * s);
        let hov = ui.hover_mix("who", who);
        ui::pane(ui.scene, ui.theme, who, Corners::uniform(who.h * 0.5), ui.theme.control().mix(c.container_highest, hov));
        let d = 38.0 * s;
        let disc = Rect::new(who.x + 8.0 * s, who.y + 8.0 * s, d, d);
        ui.scene.push_solid(disc, d * 0.5, c.tertiary_container);
        ui::icon(ui, disc, '\u{e4c2}', 20.0, c.on_tertiary_container);
        let (name, sub) = match &self.who {
            Some(a) => (a.name.clone(), t("Microsoft account")),
            None => (t("Not signed in").to_string(), t("Plays the demo")),
        };
        let w = who.w - d - 34.0 * s;
        let name = ui::fit(ui, &name, ui::BOLD, 14.0, w);
        ui::label(ui, &name, ui::BOLD, 14.0, disc.right() + 10.0 * s, who.y + 19.0 * s, c.on_surface, who);
        let sub = ui::fit(ui, sub, ui::REGULAR, 12.0, w);
        ui::label(ui, &sub, ui::REGULAR, 12.0, disc.right() + 10.0 * s, who.y + 36.0 * s, c.on_surface_variant, who);
        self.hits.add(who, Hit::Account);

        let new = Rect::new(r.x, r.bottom() - 44.0 * s, r.w, 44.0 * s);
        ui::pill_button(ui, "new", new, Some(glyph::PLUS), t("New game"), self.setups.is_empty());
        self.hits.add(new, Hit::New);

        let area = Rect::new(r.x, who.bottom() + 12.0 * s, r.w, new.y - who.bottom() - 24.0 * s);
        let start = ui.scene.cmds.len();
        let mut y = area.y - self.left.at;
        let n = self.setups.len();
        for (i, set) in self.setups.iter().enumerate() {
            let q = Rect::new(area.x, y, area.w, 58.0 * s);
            y += 61.0 * s;
            if q.bottom() < area.y || q.y > area.bottom() {
                continue;
            }
            let on = i == self.at;
            let hov = ui.hover_mix(&format!("set{i}"), q);
            let bg = if on { c.primary_container } else { ui.theme.card().mix(c.container_highest, hov) };
            let fg = if on { c.on_primary_container } else { c.on_surface };
            ui::pane(ui.scene, ui.theme, q, ui::row_corners(i, n, 20.0 * s, 6.0 * s), bg);
            let name = ui::fit(ui, &set.name, ui::BOLD, 15.0, q.w - 32.0 * s);
            ui::label(ui, &name, ui::BOLD, 15.0, q.x + 16.0 * s, q.y + 21.0 * s, fg, area);
            let playing = self.game.as_ref().is_some_and(|g| g.0 == set.name);
            let sub = if playing { t("The game is running").to_string() } else { format!("Minecraft {}", set.version) };
            ui::label(ui, &sub, ui::REGULAR, 12.0, q.x + 16.0 * s, q.y + 40.0 * s, fg.with_alpha(0.75), area);
            self.hits.add_in(q, area, Hit::Setup(i));
        }
        ui.scene.clip_from(start, area);
        self.left.fit(area, y + self.left.at - area.y);
        self.left.bar(ui);
    }

    fn paint_right(&mut self, ui: &mut Ui, r: Rect) {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        ui::pane(ui.scene, ui.theme, r, Corners::uniform(26.0 * s), ui.theme.card());
        let inner = Rect::new(r.x + 20.0 * s, r.y + 18.0 * s, r.w - 40.0 * s, r.h - 36.0 * s);
        let Some(set) = self.setups.get(self.at).cloned() else {
            let mid = inner.y + inner.h * 0.5;
            let d = 72.0 * s;
            let disc = Rect::new(inner.x + (inner.w - d) * 0.5, mid - d - 20.0 * s, d, d);
            ui.scene.push_solid(disc, d * 0.3, c.tertiary_container);
            ui::icon(ui, disc, '\u{e26e}', 36.0, c.on_tertiary_container);
            ui::label_centered(ui, t("Choose a version to play"), ui::BOLD, 20.0, Rect::new(inner.x, mid, inner.w, 30.0 * s), c.on_surface);
            let what = ui::fit(ui, t("The launcher fetches the game, Java and mods that make it lighter"), ui::REGULAR, 13.0, inner.w);
            ui::label_centered(ui, &what, ui::REGULAR, 13.0, Rect::new(inner.x, mid + 30.0 * s, inner.w, 24.0 * s), c.on_surface_variant);
            self.paint_work(ui, Rect::new(inner.x, inner.bottom() - 40.0 * s, inner.w, 40.0 * s));
            return;
        };

        // The name and what to do with it.
        let playing = self.game.is_some();
        let label = t(if playing { "Stop" } else { "Play the game" });
        let bw = kit::text_width(ui, label, ui::BOLD, 14.0) + 64.0 * s;
        let play = Rect::new(inner.right() - bw, inner.y, bw, 48.0 * s);
        ui::pill_button(ui, "play", play, Some(if playing { glyph::X } else { glyph::PLAY }), label, true);
        if self.job.is_none() {
            self.hits.add(play, if playing { Hit::Stop } else { Hit::Play });
        }
        let mut x = play.x - 10.0 * s;
        for (id, g, h) in [("del", glyph::TRASH, Hit::Delete), ("dir", glyph::FOLDER, Hit::Folder)] {
            x -= 40.0 * s;
            let q = Rect::new(x, inner.y + 4.0 * s, 40.0 * s, 40.0 * s);
            ui::icon_button(ui, id, q, g, id == "del" && self.sure.is_some(), true);
            self.hits.add(q, h);
            x -= 4.0 * s;
        }
        let name = ui::fit(ui, &set.name, ui::BOLD, 24.0, x - inner.x - 8.0 * s);
        ui::label(ui, &name, ui::BOLD, 24.0, inner.x, inner.y + 15.0 * s, c.on_surface, inner);
        let sub = match &set.fabric {
            Some(l) => format!("Minecraft {}  ·  Fabric {l}", set.version),
            None => format!("Minecraft {}", set.version),
        };
        let sub = ui::fit(ui, &sub, ui::REGULAR, 13.0, x - inner.x - 8.0 * s);
        ui::label(ui, &sub, ui::REGULAR, 13.0, inner.x, inner.y + 39.0 * s, c.on_surface_variant, inner);

        let mut y = inner.y + 60.0 * s;
        let work = ui.fx.mix("work", if self.job.is_some() || self.note.is_some() { 1.0 } else { 0.0 });
        if work > 0.9 {
            self.paint_work(ui, Rect::new(inner.x, y, inner.w, 34.0 * s));
        }
        y += 38.0 * s * work;
        let track = kit::slider(ui, inner, y, t("Memory"), &format!("{:.1} GB", set.mem as f32 / 1024.0), set.mem.saturating_sub(1024) as f32 / (self.most - 1024) as f32);
        self.hits.add(Rect::new(track.x, track.y - 6.0 * s, track.w, track.h + 12.0 * s), Hit::Mem);
        y += 60.0 * s;
        if set.fabric.is_none() {
            crate::video::lines(ui, t("Mods need Fabric. Make a new game with it."), Rect::new(inner.x, y, inner.w, 60.0 * s), 13.0);
            return;
        }

        // Mods: what is there, or what was looked for.
        let faster = kit::text_width(ui, t("Make it lighter"), ui::BOLD, 14.0) + 62.0 * s;
        let field = Rect::new(inner.x, y, inner.w - faster - 10.0 * s, 42.0 * s);
        self.search.paint(ui, "mods", field);
        let q = Rect::new(field.right() + 10.0 * s, y, faster, 42.0 * s);
        ui::pill_button(ui, "faster", q, Some('\u{e2da}'), t("Make it lighter"), false);
        self.hits.add(q, Hit::Faster);
        y += 54.0 * s;
        let area = Rect::new(inner.x, y, inner.w, (inner.bottom() - y).max(0.0));
        let start = ui.scene.cmds.len();
        let mut y = area.y - self.right.at;
        let h = 52.0 * s;
        if let Some((_, found)) = self.found.as_ref().filter(|_| !self.search.text().is_empty()) {
            let n = found.len();
            for (i, m) in found.iter().enumerate() {
                let q = Rect::new(area.x, y, area.w, h);
                y += h + 3.0 * s;
                if q.bottom() < area.y || q.y > area.bottom() {
                    continue;
                }
                ui::pane(ui.scene, ui.theme, q, ui::row_corners(i, n, 18.0 * s, 6.0 * s), ui.theme.control());
                let w = q.w - 76.0 * s;
                let title = ui::fit(ui, &m.title, ui::BOLD, 14.0, w);
                ui::label(ui, &title, ui::BOLD, 14.0, q.x + 16.0 * s, q.y + 18.0 * s, c.on_surface, area);
                let about = ui::fit(ui, &m.about, ui::REGULAR, 12.0, w);
                ui::label(ui, &about, ui::REGULAR, 12.0, q.x + 16.0 * s, q.y + 36.0 * s, c.on_surface_variant, area);
                let b = Rect::new(q.right() - 46.0 * s, q.y + 8.0 * s, 36.0 * s, 36.0 * s);
                ui::icon_button(ui, &format!("take{i}"), b, glyph::PLUS, false, self.job.is_none());
                self.hits.add_in(b, area, Hit::Take(i));
            }
            if n == 0 {
                ui::label(ui, t("Nothing found"), ui::REGULAR, 13.0, area.x, area.y + 14.0 * s, c.on_surface_variant, area);
            }
        } else {
            let n = self.mods.len();
            for (i, (p, on)) in self.mods.iter().enumerate() {
                let q = Rect::new(area.x, y, area.w, h);
                y += h + 3.0 * s;
                if q.bottom() < area.y || q.y > area.bottom() {
                    continue;
                }
                ui::pane(ui.scene, ui.theme, q, ui::row_corners(i, n, 18.0 * s, 6.0 * s), ui.theme.control());
                let name = p.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
                let name = ui::fit(ui, name.trim_end_matches(".off").trim_end_matches(".jar"), ui::REGULAR, 14.0, q.w - 130.0 * s);
                ui::label(ui, &name, ui::REGULAR, 14.0, q.x + 16.0 * s, q.y + h * 0.5, c.on_surface.with_alpha(if *on { 1.0 } else { 0.5 }), area);
                let b = Rect::new(q.right() - 46.0 * s, q.y + 8.0 * s, 36.0 * s, 36.0 * s);
                ui::icon_button(ui, &format!("drop{i}"), b, glyph::TRASH, false, true);
                self.hits.add_in(b, area, Hit::ModDrop(i));
                let sw = Rect::new(b.x - 60.0 * s, q.y + (h - 26.0 * s) * 0.5, 46.0 * s, 26.0 * s);
                let k = ui.fx.mix(&format!("sw{}", p.file_stem().map(|n| n.to_string_lossy().trim_end_matches(".jar").to_string()).unwrap_or_default()), if *on { 1.0 } else { 0.0 });
                leafy_shell::settings::paint_switch(ui.scene, ui.theme, sw, k, s);
                self.hits.add_in(Rect::new(sw.x - 8.0 * s, q.y, sw.w + 12.0 * s, h), area, Hit::Mod(i));
            }
            if n == 0 {
                ui::label(ui, t("No mods yet"), ui::REGULAR, 13.0, area.x, area.y + 14.0 * s, c.on_surface_variant, area);
            }
        }
        ui.scene.clip_from(start, area);
        self.right.fit(area, y + self.right.at - area.y);
        self.right.bar(ui);
    }

    /// The bar of the work under way, or the last word.
    fn paint_work(&mut self, ui: &mut Ui, r: Rect) {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        if let Some(j) = &self.job {
            let (what, f) = j.say.get();
            if f >= 0.0 {
                let what = ui::fit(ui, &what, ui::REGULAR, 13.0, r.w - 60.0 * s);
                ui::label(ui, &what, ui::REGULAR, 13.0, r.x, r.y + 8.0 * s, c.on_surface_variant, r);
                let p = format!("{:.0}%", f * 100.0);
                let w = kit::text_width(ui, &p, ui::BOLD, 13.0);
                ui::label(ui, &p, ui::BOLD, 13.0, r.right() - w, r.y + 8.0 * s, c.on_surface, r);
                kit::bar(ui, Rect::new(r.x, r.y + 22.0 * s, r.w, 8.0 * s), f, c.primary);
            }
        } else if let Some(n) = &self.note {
            let n = ui::fit(ui, n, ui::REGULAR, 13.0, r.w);
            ui::label(ui, &n, ui::REGULAR, 13.0, r.x, r.y + 14.0 * s, c.on_surface, r);
        }
    }

    fn paint_dialog(&mut self, ui: &mut Ui, area: Rect) {
        let Some(kind) = self.dialog.as_ref().map(|d| matches!(d, Dialog::New { .. })) else { return };
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        self.hits.clear();
        self.hits.add(area, Hit::Close);
        ui.scene.push_solid(area, 0.0, Color::BLACK.with_alpha(0.4));
        let (w, h) = ((460.0 * s).min(area.w - 24.0 * s), if kind { 560.0 } else { 330.0 } * s);
        let h = h.min(area.h - 24.0 * s);
        let card = Rect::new(area.x + (area.w - w) * 0.5, area.y + (area.h - h) * 0.5, w, h);
        ui::pane(ui.scene, ui.theme, card, Corners::uniform(28.0 * s), c.container_high);
        self.hits.add(card, Hit::Nothing);
        let inner = Rect::new(card.x + 24.0 * s, card.y + 20.0 * s, w - 48.0 * s, h - 40.0 * s);
        ui::label(ui, t(if kind { "New game" } else { "Microsoft account" }), ui::BOLD, 20.0, inner.x, inner.y + 12.0 * s, c.on_surface, card);
        let mut y = inner.y + 38.0 * s;
        let foot = inner.bottom() - 40.0 * s;
        let mut right = inner.right();
        let mut button = |hits: &mut Hits<Hit>, ui: &mut Ui, text: &str, filled: bool, h: Hit| {
            let bw = kit::text_width(ui, text, ui::BOLD, 14.0) + 40.0 * s;
            let q = Rect::new(right - bw, foot, bw, 40.0 * s);
            ui::pill_button(ui, text, q, None, text, filled);
            hits.add(q, h);
            right -= bw + 8.0 * s;
        };
        if kind {
            let list: Vec<String> = self.shown().iter().map(|v| v.id.clone()).collect();
            let Some(Dialog::New { line, picked, fabric, faster, beta }) = self.dialog.as_mut() else { return };
            line.paint(ui, "version", Rect::new(inner.x, y, inner.w, 42.0 * s));
            y += 52.0 * s;
            let rows = [(t("Fabric, for mods"), *fabric, Hit::Fabric), (t("Mods that make it lighter"), *faster && *fabric, Hit::WithFaster), (t("Also test versions"), *beta, Hit::Beta)];
            let switches = foot - 12.0 * s - 38.0 * s * 3.0;
            for (i, (name, on, h)) in rows.into_iter().enumerate() {
                let q = Rect::new(inner.x, switches + i as f32 * 38.0 * s, inner.w, 36.0 * s);
                ui::label(ui, name, ui::REGULAR, 14.0, q.x, q.y + q.h * 0.5, c.on_surface, card);
                let k = ui.fx.mix(&format!("row{i}"), if on { 1.0 } else { 0.0 });
                leafy_shell::settings::paint_switch(ui.scene, ui.theme, Rect::new(q.right() - 46.0 * s, q.y + 5.0 * s, 46.0 * s, 26.0 * s), k, s);
                self.hits.add(q, h);
            }
            let area = Rect::new(inner.x, y, inner.w, switches - 10.0 * s - y);
            let start = ui.scene.cmds.len();
            let n = list.len();
            let mut y = area.y - self.list.at;
            for (i, v) in list.iter().enumerate() {
                let q = Rect::new(area.x, y, area.w, 40.0 * s);
                y += 43.0 * s;
                if q.bottom() < area.y || q.y > area.bottom() {
                    continue;
                }
                let on = picked.as_ref() == Some(v);
                let hov = ui.hover_mix(&format!("v{i}"), q);
                ui::pane(ui.scene, ui.theme, q, ui::row_corners(i, n, 16.0 * s, 5.0 * s), if on { c.primary } else { ui.theme.control().mix(c.container_highest, hov) });
                ui::label(ui, v, ui::BOLD, 14.0, q.x + 16.0 * s, q.y + q.h * 0.5, if on { c.on_primary } else { c.on_surface }, area);
                self.hits.add_in(q, area, Hit::Version(i));
            }
            if n == 0 {
                let what = if self.quiet.is_some() { t("Loading…").to_string() } else { self.note.clone().unwrap_or_else(|| t("Nothing found").into()) };
                ui::label(ui, &what, ui::REGULAR, 13.0, area.x, area.y + 16.0 * s, c.on_surface_variant, area);
            }
            ui.scene.clip_from(start, area);
            self.list.fit(area, y + self.list.at - area.y);
            self.list.bar(ui);
            button(&mut self.hits, ui, t("Create"), picked.is_some() && self.job.is_none(), Hit::Create);
            button(&mut self.hits, ui, t("Cancel"), false, Hit::Close);
            return;
        }
        if let Some(a) = &self.who {
            ui::label(ui, &a.name.clone(), ui::BOLD, 18.0, inner.x, y + 14.0 * s, c.on_surface, card);
            button(&mut self.hits, ui, t("Close"), true, Hit::Close);
            button(&mut self.hits, ui, t("Sign out"), false, Hit::SignOut);
            return;
        }
        if let Some((code, f)) = self.job.as_ref().map(|j| j.say.get()) {
            // The code Microsoft gave.
            crate::video::lines(ui, t("Open Microsoft's page and type this code:"), Rect::new(inner.x, y, inner.w, 60.0 * s), 14.0);
            let q = Rect::new(inner.x, y + 40.0 * s, inner.w, 72.0 * s);
            ui.scene.push_solid(q, 22.0 * s, c.tertiary_container);
            ui::label_centered(ui, if f < 0.0 { &code } else { "…" }, ui::BOLD, 30.0, q, c.on_tertiary_container);
            button(&mut self.hits, ui, t("Open the page"), true, Hit::Page);
            button(&mut self.hits, ui, t("Close"), false, Hit::Close);
            return;
        }
        let end = crate::video::lines(ui, t("Mojang lets launchers in one by one, and this one is not in yet. Register your own application with Microsoft (Azure), ask Mojang for access, and paste its number here. Until then the game runs as the demo."), Rect::new(inner.x, y, inner.w, 200.0 * s), 13.0);
        if let Some(Dialog::Account(line)) = self.dialog.as_mut() {
            line.paint(ui, "client", Rect::new(inner.x, end + 12.0 * s, inner.w, 42.0 * s));
        }
        if let Some(n) = &self.note {
            let n = ui::fit(ui, n, ui::REGULAR, 13.0, inner.w);
            ui::label(ui, &n, ui::REGULAR, 13.0, inner.x, end + 70.0 * s, c.error, card);
        }
        button(&mut self.hits, ui, t("Sign in"), true, Hit::SignIn);
        button(&mut self.hits, ui, t("Cancel"), false, Hit::Close);
    }
}

impl App for Craft {
    fn app_id(&self) -> &'static str {
        "leafy-craft"
    }
    fn title(&self) -> String {
        t("Block launcher").into()
    }
    fn size(&self) -> (u32, u32) {
        (940, 640)
    }
    fn min_size(&self) -> (u32, u32) {
        (620, 420)
    }
    fn paint(&mut self, ui: &mut Ui, area: Rect) {
        let s = ui.scale;
        self.hits.clear();
        let pad = 14.0 * s;
        let left = (area.w * 0.3).clamp(190.0 * s, 270.0 * s);
        self.paint_left(ui, Rect::new(area.x + pad, area.y + pad, left, area.h - 2.0 * pad));
        self.paint_right(ui, Rect::new(area.x + 2.0 * pad + left, area.y + pad, area.w - left - 3.0 * pad, area.h - 2.0 * pad));
        self.paint_dialog(ui, area);
    }

    fn event(&mut self, cx: &mut Cx, _area: Rect, ev: &Ev) {
        cx.redraw();
        let scroll = match (&self.dialog, self.left.area.contains(cx_x(ev), cx_y(ev))) {
            (Some(_), _) => &mut self.list,
            (None, true) => &mut self.left,
            _ => &mut self.right,
        };
        match ev {
            Ev::Down { x, y, .. } => {
                scroll.event(cx, ev);
                match self.dialog.as_mut() {
                    Some(Dialog::New { line, .. } | Dialog::Account(line)) => drop(line.press(cx, *x, *y)),
                    None => {
                        self.search.press(cx, *x, *y);
                        if self.hits.at(*x, *y) == Some(Hit::Mem) {
                            self.drag = true;
                            self.set_mem(*x);
                        }
                    }
                }
            }
            Ev::Move(x, _) if self.drag => self.set_mem(*x),
            Ev::Up { x, y, .. } => {
                let dragged = self.left.dragged() || self.right.dragged() || self.list.dragged();
                for l in [&mut self.left, &mut self.right, &mut self.list] {
                    l.event(cx, ev);
                }
                if std::mem::take(&mut self.drag) {
                    if let Some(s) = self.setups.get(self.at) {
                        let _ = s.save();
                    }
                } else if !dragged {
                    if let Some(h) = self.hits.at(*x, *y) {
                        self.press(h);
                    }
                }
            }
            Ev::Key(k) if self.dialog.is_some() => match k.sym {
                sym::ESCAPE => self.dialog = None,
                sym::RETURN | sym::KP_ENTER => self.press(if matches!(self.dialog, Some(Dialog::New { .. })) { Hit::Create } else { Hit::SignIn }),
                _ => {
                    if let Some(Dialog::New { line, .. } | Dialog::Account(line)) = self.dialog.as_mut() {
                        line.focused = true;
                        line.key(cx, k);
                        self.list.at = 0.0;
                    }
                }
            },
            Ev::Key(k) => {
                if self.search.key(cx, k) {
                    self.typed = Some(std::time::Instant::now());
                    self.right.at = 0.0;
                }
            }
            _ => {
                scroll.event(cx, ev);
            }
        }
    }

    fn wakeup(&self) -> Option<Duration> {
        if self.job.is_some() || self.quiet.is_some() || self.typed.is_some() {
            return Some(Duration::from_millis(120));
        }
        self.game.as_ref().map(|_| Duration::from_secs(1))
    }

    fn poll(&mut self) -> bool {
        let mut new = self.job.is_some();
        for quiet in [false, true] {
            let slot = if quiet { &mut self.quiet } else { &mut self.job };
            use std::sync::mpsc::TryRecvError::*;
            let got = match slot.as_mut().and_then(|j| Some(j.rx.get_mut().ok()?.try_recv())) {
                None | Some(Err(Empty)) => continue,
                Some(Err(Disconnected)) => Err(t("It stopped unexpectedly").to_string()),
                Some(Ok(r)) => r,
            };
            *slot = None;
            new = true;
            match got {
                Ok(o) => self.done(o),
                Err(e) => self.note = Some(e),
            }
        }
        // A moment after the last letter, one search at a time.
        if self.typed.is_some_and(|t| t.elapsed() > Duration::from_millis(400)) && self.quiet.is_none() {
            self.typed = None;
            let words = self.search.text().to_string();
            if let Some(s) = self.setups.get(self.at).filter(|_| !words.is_empty()) {
                let version = s.version.clone();
                self.quiet = Some(job(move |_| engine::search(&words, &version).map(|f| Out::Found(words, f))));
            }
            new = true;
        }
        if let Some((name, c)) = self.game.as_mut() {
            if let Ok(Some(end)) = c.try_wait() {
                self.note = (!end.success() && end.code().is_some_and(|c| c != 143)).then(|| format!("{}: {}/leafy-output.log", t("The game ended with an error, it is written down in"), name));
                self.game = None;
                new = true;
            }
        }
        new
    }
}

fn cx_x(ev: &Ev) -> f32 {
    match ev { Ev::Down { x, .. } | Ev::Up { x, .. } | Ev::Scroll { x, .. } | Ev::Move(x, _) => *x, _ => -1.0 }
}
fn cx_y(ev: &Ev) -> f32 {
    match ev { Ev::Down { y, .. } | Ev::Up { y, .. } | Ev::Scroll { y, .. } | Ev::Move(_, y) => *y, _ => -1.0 }
}
