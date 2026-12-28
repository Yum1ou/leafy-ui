//! Settings as a real window: the shell's settings pages
//! (`leafy_shell::settings`) drawn in an xdg toplevel, so it has the same
//! title bar as every app, shows in the dock and stays open when the
//! desktop is clicked. Every change is written to the config file and the
//! shell is asked to reload it.

use crate::app::{sym, App, Cx, Ev, Ui, BTN_LEFT};
use crate::ui;
use leafy_core::config::Config;
use leafy_core::i18n::t;
use leafy_core::layout::Rect;
use leafy_shell::settings::{self, Control, Hit, RowKind, Section, SettingsAction, SettingsPanel};
use std::time::{Duration, Instant, SystemTime};

/// A page with a life of its own, opened from a row.
enum Guest {
    Keys(crate::keys::Keys),
    Auto(crate::auto::Auto),
}

impl Guest {
    fn app(&mut self) -> &mut dyn App {
        match self {
            Guest::Keys(k) => k,
            Guest::Auto(a) => a,
        }
    }
    fn app_ref(&self) -> &dyn App {
        match self {
            Guest::Keys(k) => k,
            Guest::Auto(a) => a,
        }
    }
    fn left(&self) -> bool {
        match self {
            Guest::Keys(k) => k.left,
            Guest::Auto(a) => a.left,
        }
    }
}

pub struct SettingsWin {
    guest: Option<Guest>,
    panel: SettingsPanel,
    /// Scroll steps not yet used (a finger sends fractions).
    page_acc: f32,
    config: Config,
    /// Config mtime as we last read or wrote it.
    stamp: Option<SystemTime>,
    page_at: Option<Instant>,
    glide: Option<(Section, Instant)>,
    /// A change waits to be written (writes are spaced while dragging).
    unsaved: bool,
    /// What the shells' start files were set up for.
    fetch: leafy_core::fetch::FetchConfig,
    last_save: Instant,
    /// `sysstate::generation` last painted.
    sys_gen: u64,
    drag: Option<RowKind>,
    /// A press on the sidebar: where, the scroll then, and whether it moved
    /// (a drag scrolls the list; a tap picks the page on release).
    side_drag: Option<(f32, f32, f32, bool)>,
    /// Bring the current page's sidebar item into view on the next paint
    /// (opened on a page, or the page changed by key or wheel).
    side_follow: bool,
    area: Rect,
    scale: f32,
    knob_t: Instant,
    /// The list of a row's values, open over the page.
    pick: Option<(RowKind, crate::pick::Picker)>,
    /// Looking for a file with emoji.
    browse: Option<crate::kit::Browse>,
    emoji_turn: u32,
    ask: Option<(RowKind, crate::pick::Ask)>,
    /// Bring the selected row into view (it was searched for).
    seek: bool,
    /// The app whose name is asked for.
    renaming: String,
    /// Where the page glides to by itself (keys, a searched option).
    scroll_to: Option<f32>,
    /// The option a search led to, lit for a moment.
    lit: Option<Instant>,
    find: crate::kit::Line,
    found: Vec<(String, Section)>,
    found_at: usize,
    found_scroll: crate::kit::Scroll,
    hits: crate::kit::Hits<usize>,
}

const PAGE_S: f32 = 0.32;
const GLIDE_S: f32 = 0.38;
const LIT_S: f32 = 1.6;

fn config_stamp() -> Option<SystemTime> {
    std::fs::metadata(leafy_core::paths::config_file()).and_then(|m| m.modified()).ok()
}

/// Where a second launch leaves the page it was asked for.
fn wish() -> std::path::PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, Into::into);
    dir.join("leafy-settings.page")
}

/// Raise a settings window that is already open (on `page`); `true` when
/// there was one.
pub fn raise_running(page: Option<&str>) -> bool {
    let there = crate::app::raise_running("leafy-settings");
    if let Some(p) = page.filter(|_| there) {
        let _ = std::fs::write(wish(), p);
    }
    there
}

impl SettingsWin {
    pub fn new(page: Option<&str>) -> SettingsWin {
        let config = Config::load(&leafy_core::paths::config_file()).unwrap_or_default();
        leafy_core::i18n::set(leafy_core::i18n::resolve(&config.theme.language));
        let panel = SettingsPanel { open: true, windowed: true, ..SettingsPanel::default() };
        let mut start = String::new();
        if let Some(p) = page {
            start = p.to_string();
        }
        let mut w = SettingsWin {
            guest: None,
            page_acc: 0.0,
            side_drag: None,
            side_follow: true,
            panel,
            fetch: config.fetch.clone(),
            config,
            stamp: config_stamp(),
            page_at: None,
            glide: None,
            unsaved: false,
            last_save: Instant::now() - Duration::from_secs(1),
            sys_gen: leafy_shell::sysstate::generation(),
            drag: None,
            area: Rect::default(),
            scale: 1.0,
            knob_t: Instant::now(),
            pick: None,
            browse: None,
            emoji_turn: 0,
            ask: None,
            seek: false,
            renaming: String::new(),
            scroll_to: None,
            lit: None,
            find: crate::kit::Line::new("", "Search settings", leafy_shell::iconfont::glyph::MAGNIFYING_GLASS),
            found: Vec::new(),
            found_at: 0,
            found_scroll: Default::default(),
            hits: crate::kit::Hits::new(),
        };
        w.show(&start);
        // The shells may have been set up since.
        if w.fetch != Default::default() && !cfg!(test) {
            w.install_fetch();
        }
        w.page_at = None;
        w.glide = None;
        w.sync_knobs(true);
        w
    }

    /// Open `page` or `page/Name of an option` (its group unfolds).
    fn show(&mut self, at: &str) {
        self.leave();
        match at {
            "keys" => {
                self.goto(Section::Input);
                return self.invite(Guest::Keys(crate::keys::Keys::new()));
            }
            "auto" => {
                self.goto(Section::Apps);
                return self.invite(Guest::Auto(crate::auto::Auto::new()));
            }
            _ => {}
        }
        if let Some((id, name)) = at.strip_prefix("rename:").and_then(|r| r.split_once('=')) {
            self.goto(Section::Apps);
            leafy_shell::syspage::hold(true);
            self.renaming = id.to_string();
            self.ask = Some((RowKind::AppsHint, crate::pick::Ask::new(t("Name of the app").to_string(), "Name of the app", false).with(name)));
            return;
        }
        let (page, option) = at.split_once('/').unwrap_or((at, ""));
        let Some(section) = Section::by_name(page) else { return };
        self.goto(section);
        if !option.is_empty() {
            if let Some(i) = settings::reveal(&self.config, section, option) {
                self.panel.selected = i;
                self.seek = true;
                self.lit = Some(Instant::now());
            }
        }
    }

    /// Open a page of its own. It writes the config itself.
    fn invite(&mut self, guest: Guest) {
        self.flush(true);
        self.guest = Some(guest);
    }

    /// Close it and take over what it wrote.
    fn leave(&mut self) {
        let Some(mut g) = self.guest.take() else { return };
        g.app().closing();
        self.reread();
    }

    fn reread(&mut self) {
        self.stamp = config_stamp();
        if let Ok(c) = Config::load(&leafy_core::paths::config_file()) {
            self.config = c;
            self.sync_knobs(false);
        }
    }

    /// Where it is: the page's part of the window (it has its own margins).
    fn guest_area(&self) -> Rect {
        let (c, pad) = (self.layout().content, 16.0 * self.scale);
        Rect::new(c.x - pad, self.area.y, c.w + pad * 2.0, self.area.h)
    }

    fn guest_event(&mut self, cx: &mut Cx, ev: &Ev) -> bool {
        if self.guest.is_none() || self.panel.searching || self.side_drag.is_some() {
            return false;
        }
        let area = self.guest_area();
        let mine = match ev {
            Ev::Down { x, .. } | Ev::Scroll { x, .. } => *x >= area.x,
            Ev::Key(k) => !self.find.focused && !(k.ctrl && k.sym == 0x66),
            _ => true,
        };
        if !mine {
            return false;
        }
        if matches!(ev, Ev::Down { .. }) {
            self.find.focused = false;
        }
        if let Some(g) = self.guest.as_mut() {
            g.app().event(cx, area, ev);
        }
        if self.guest.as_ref().is_some_and(Guest::left) {
            self.leave();
        }
        cx.redraw();
        true
    }

    fn layout(&self) -> settings::Layout {
        settings::layout_for(self.area, &self.config, &self.panel, self.scale)
    }

    fn goto(&mut self, section: Section) {
        if section == self.panel.section {
            return;
        }
        self.glide = Some((self.panel.section, Instant::now()));
        self.page_at = Some(Instant::now());
        self.panel.section = section;
        self.panel.selected = 0;
        self.panel.anim.scroll = 0.0;
        self.scroll_to = None;
        self.side_follow = true;
        self.sync_knobs(true);
    }

    /// Switch knobs follow their state; `snap` jumps (a new page).
    fn sync_knobs(&mut self, snap: bool) {
        let rows = settings::visible_rows(&self.config, self.panel.section);
        if snap {
            self.panel.anim.knobs.clear();
        }
        for row in rows.iter().filter(|r| r.control == Control::Switch) {
            let target = if row.on { 1.0 } else { 0.0 };
            let v = self.panel.anim.knobs.entry(row.kind).or_insert(target);
            if snap {
                *v = target;
            }
        }
    }

    fn knobs_moving(&self) -> bool {
        let rows = settings::visible_rows(&self.config, self.panel.section);
        rows.iter().filter(|r| r.control == Control::Switch).any(|r| {
            let target = if r.on { 1.0 } else { 0.0 };
            self.panel.anim.knobs.get(&r.kind).is_some_and(|v| (v - target).abs() > 0.002)
        })
    }

    /// Into the shells' start files.
    fn install_fetch(&self) {
        let home = leafy_core::paths::home();
        let config = std::env::var_os("XDG_CONFIG_HOME").map_or_else(|| home.join(".config"), Into::into);
        if let Ok(app) = std::env::current_exe() {
            if let Err(e) = leafy_core::fetch::install(&self.fetch, &home, &config, &app, &leafy_core::fetch::shells()) {
                eprintln!("leafy-app: fastfetch: {e}");
            }
        }
    }

    fn changed(&mut self) {
        self.unsaved = true;
        if self.fetch != self.config.fetch && !cfg!(test) {
            self.fetch = self.config.fetch.clone();
            self.install_fetch();
        }
        self.flush(false);
    }

    /// Run what the system rows asked for (volume, devices, profile, time;
    /// brightness when the backlight file is not writable).
    fn run_system(&mut self) {
        let mut cmds = leafy_shell::sysstate::take_commands();
        cmds.extend(leafy_shell::display::take_command());
        for cmd in cmds {
            crate::app::spawn(&format!("sh -c {}", leafy_core::proc::quote(&cmd)));
        }
    }

    /// Write the config and have the shell reload it (spaced 60 ms apart
    /// while a slider is dragged; the last value always lands).
    fn flush(&mut self, force: bool) {
        if !self.unsaved || (!force && self.last_save.elapsed() < Duration::from_millis(60)) {
            return;
        }
        self.unsaved = false;
        self.last_save = Instant::now();
        let path = leafy_core::paths::config_file();
        if self.config.save(&path).is_ok() {
            self.stamp = config_stamp();
            crate::app::session_request("reload");
        }
    }

    fn run(&mut self, action: SettingsAction) {
        let exe = std::env::current_exe().unwrap_or_else(|_| "leafy-app".into());
        let q = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
        match action {
            SettingsAction::ResetPage => {
                settings::reset_section(&mut self.config, self.panel.section);
                self.changed();
                self.sync_knobs(false);
            }
            SettingsAction::Ask(kind) => {
                let (title, hint, secret) = settings::question(&self.config, kind);
                leafy_shell::syspage::hold(true);
                self.ask = Some((kind, crate::pick::Ask::new(title, hint, secret)));
            }
            SettingsAction::PickWallpaper => crate::app::spawn(&format!("{} walls", q(&exe.display().to_string()))),
            SettingsAction::Automations => self.show("auto"),
            SettingsAction::Update => crate::app::spawn(&format!("{} store update", q(&exe.display().to_string()))),
            SettingsAction::OpenStore => crate::app::spawn(&format!("{} store", q(&exe.display().to_string()))),
            SettingsAction::OpenVolumeMixer => crate::app::spawn("pavucontrol"),
            SettingsAction::OpenNetwork => crate::app::spawn("nm-connection-editor"),
            SettingsAction::Shortcuts => self.show("keys"),
            SettingsAction::SoundFx => crate::app::spawn(&format!("{} fx", q(&exe.display().to_string()))),
            SettingsAction::Addons { new } => {
                let dir = if new { leafy_core::addons::write_example() } else { Ok(leafy_core::addons::folder()) };
                if let Ok(dir) = dir {
                    let _ = std::fs::create_dir_all(&dir);
                    crate::app::spawn(&format!("{} files {}", q(&exe.display().to_string()), q(&dir.display().to_string())));
                }
            }
            SettingsAction::OpenFiles => crate::app::spawn(&format!("{} files", q(&exe.display().to_string()))),
            SettingsAction::OpenPower => {
                crate::app::session_request("open power");
            }
            SettingsAction::OpenStart => {
                crate::app::session_request("open start");
            }
            SettingsAction::EditBars => {
                crate::app::session_request("open bars");
            }
            SettingsAction::OpenCalendar => {
                crate::app::session_request("open calendar");
            }
            SettingsAction::PickCursor => {
                crate::app::session_request("open cursor");
            }
            SettingsAction::Lock => {
                crate::app::session_request("open lock");
            }
            SettingsAction::Login { edit } => {
                crate::app::session_request(if edit { "open login-edit" } else { "open login" });
            }
            SettingsAction::ClearNotifications => {
                crate::app::session_request("open clear-notifications");
            }
        }
    }

    fn slider_at(&mut self, kind: RowKind, x: f32, y: f32) -> bool {
        let layout = self.layout();
        let Some(r) = layout.rows.iter().find(|(k, _)| *k == kind).map(|(_, r)| *r) else { return false };
        if kind == RowKind::MotionCurve {
            if settings::set_curve(&mut self.config, r, self.scale, x, y) {
                self.changed();
            }
            return true;
        }
        let track = settings::slider_track(r, self.scale);
        let f = ((x - track.x) / track.w).clamp(0.0, 1.0);
        if settings::set_fraction(&mut self.config, kind, f) {
            self.changed();
        }
        self.run_system();
        true
    }

    fn click(&mut self, cx: &mut Cx, x: f32, y: f32) {
        let layout = self.layout();
        match settings::hit(&layout, x, y) {
            Hit::Section(section) => {
                self.stop_search();
                self.leave();
                self.goto(section);
            }
            Hit::Row(kind) => {
                let rows = settings::visible_rows(&self.config, self.panel.section);
                if let Some(i) = rows.iter().position(|r| r.kind == kind) {
                    self.panel.selected = i;
                }
                if let Some(action) = settings::action(kind) {
                    self.run(action);
                    cx.redraw();
                    return;
                }
                let control = rows.iter().find(|r| r.kind == kind).map(|r| r.control);
                let rect = layout.rows.iter().find(|(k, _)| *k == kind).map(|(_, r)| *r);
                if control == Some(Control::Slider) {
                    if let Some(r) = rect {
                        let track = settings::slider_track(r, self.scale);
                        if x >= track.x - 12.0 * self.scale {
                            self.drag = Some(kind);
                            self.slider_at(kind, x, y);
                            cx.redraw();
                            return;
                        }
                    }
                }
                if control == Some(Control::Curve) {
                    self.drag = Some(kind);
                    self.slider_at(kind, x, y);
                    cx.redraw();
                    return;
                }
                if control == Some(Control::Swatches) {
                    if rect.is_some_and(|r| settings::click_swatch(&mut self.config, r, self.scale, x)) {
                        self.changed();
                    }
                    cx.redraw();
                    return;
                }
                if control == Some(Control::Choice) && self.open_pick(kind) {
                    cx.redraw();
                    return;
                }
                let delta = match control {
                    Some(Control::Switch) => 1,
                    _ => {
                        if rect.is_none_or(|r| x < r.x + r.w * 0.6) {
                            -1
                        } else {
                            1
                        }
                    }
                };
                if settings::adjust(&mut self.config, kind, delta) {
                    self.changed();
                }
                self.run_system();
            }
            _ => {}
        }
        cx.redraw();
    }

    /// The list of `kind`'s values; `false` when two are simply switched.
    fn open_pick(&mut self, kind: RowKind) -> bool {
        let items = settings::choices(&self.config, kind);
        let system = matches!(kind, RowKind::Sys(..));
        if items.is_empty() || items.len() < 3 && !system {
            return false;
        }
        let Some(row) = self.layout().rows.iter().find(|(k, _)| *k == kind).map(|(_, r)| *r) else { return false };
        leafy_shell::syspage::hold(true);
        self.pick = Some((kind, crate::pick::Picker::new(row, items)));
        true
    }

    /// What was typed changed.
    fn search(&mut self) {
        self.found = settings::find_options(self.find.text(), 60);
        self.found_at = 0;
        self.found_scroll.at = 0.0;
        self.panel.searching = !self.find.text().is_empty();
    }

    fn stop_search(&mut self) {
        self.find.edit = crate::textedit::TextEdit::new("", false);
        self.find.focused = false;
        self.search();
    }

    /// Go to a result.
    fn take(&mut self, i: usize) {
        let Some((label, section)) = self.found.get(i).cloned() else { return };
        self.stop_search();
        self.show(&format!("{}/{label}", format!("{section:?}").to_lowercase()));
    }

    fn paint_found(&mut self, ui: &mut Ui, content: Rect) {
        let s = ui.scale;
        let r = ui.theme.roles.clone();
        let top = content.y + 74.0 * s;
        ui::label(ui, t("Search results"), ui::BOLD, 28.0, content.x + 4.0 * s, content.y + 24.0 * s, r.on_surface, content);
        self.hits.clear();
        if self.found.is_empty() {
            ui::label(ui, t("Nothing found"), ui::REGULAR, 14.0, content.x + 4.0 * s, top, r.on_surface_variant, content);
            return;
        }
        let area = Rect::new(content.x, top, content.w, (self.area.bottom() - 12.0 * s - top).max(0.0));
        let (h, gap) = (60.0 * s, 3.0 * s);
        let n = self.found.len();
        self.found_scroll.fit(area, n as f32 * (h + gap) - gap);
        let start = ui.scene.cmds.len();
        for i in 0..n {
            let row = Rect::new(area.x, area.y + i as f32 * (h + gap) - self.found_scroll.at, area.w, h);
            if row.bottom() < area.y || row.y > area.bottom() {
                continue;
            }
            let (label, section) = self.found[i].clone();
            let on = i == self.found_at || (ui.hovered(row) && ui.hovered(area));
            let bg = if on { r.container_high.with_alpha(0.8) } else { r.container_low.with_alpha(0.6) };
            ui::pane(ui.scene, ui.theme, row, ui::row_corners(i, n, 22.0 * s, 6.0 * s), bg);
            let d = 36.0 * s;
            let dot = Rect::new(row.x + 14.0 * s, row.y + (h - d) * 0.5, d, d);
            ui.scene.push_solid(dot, d * 0.5, section.tint());
            ui::icon(ui, dot, settings::section_glyph(section), 18.0, leafy_core::Color::rgb(34, 34, 48));
            let x = dot.right() + 14.0 * s;
            let room = row.right() - 16.0 * s - x;
            let name = ui::fit(ui, &label, ui::BOLD, 14.5, room);
            ui::label(ui, &name, ui::BOLD, 14.5, x, row.y + h * 0.34, r.on_surface, area);
            let page = ui::fit(ui, section.name(), ui::REGULAR, 12.0, room);
            ui::label(ui, &page, ui::REGULAR, 12.0, x, row.y + h * 0.68, r.on_surface_variant, area);
            self.hits.add_in(row, area, i);
        }
        ui.scene.clip_from(start, area);
        self.found_scroll.bar(ui);
    }

    /// Events of the search field and its results; `true`: taken.
    fn find_event(&mut self, cx: &mut Cx, ev: &Ev) -> bool {
        match ev {
            Ev::Down { x, y, button } if *button == BTN_LEFT => {
                if self.find.press(cx, *x, *y) {
                    return true;
                }
                if self.panel.searching && !self.layout().side_area.contains(*x, *y) {
                    self.found_scroll.event(cx, ev);
                    return true;
                }
                // A page picked from the list ends the search.
                false
            }
            Ev::Up { x, y, .. } if self.panel.searching && self.side_drag.is_none() => {
                self.found_scroll.event(cx, ev);
                if !self.found_scroll.dragged() {
                    if let Some(i) = self.hits.at(*x, *y) {
                        self.take(i);
                    }
                }
                cx.redraw();
                true
            }
            Ev::Move(..) | Ev::Scroll { .. } if self.panel.searching && self.side_drag.is_none() => {
                cx.redraw();
                self.found_scroll.event(cx, ev)
            }
            Ev::Key(k) if self.panel.searching && matches!(k.sym, sym::UP | sym::DOWN | sym::RETURN | sym::KP_ENTER | sym::ESCAPE) => {
                let last = self.found.len().saturating_sub(1);
                match k.sym {
                    sym::UP => self.found_at = self.found_at.saturating_sub(1),
                    sym::DOWN => self.found_at = (self.found_at + 1).min(last),
                    sym::ESCAPE => self.stop_search(),
                    _ => self.take(self.found_at),
                }
                let (step, h) = (63.0 * self.scale, self.found_scroll.area.h);
                let y = self.found_at as f32 * step;
                self.found_scroll.at = self.found_scroll.at.clamp((y + step - h).max(0.0), y.max(0.0));
                cx.redraw();
                true
            }
            Ev::Key(k) => {
                // Typing anywhere searches.
                let letter = !k.ctrl && !k.alt && k.text.chars().next().is_some_and(|c| !c.is_control() && c != ' ');
                if !self.find.focused && letter {
                    self.find.focused = true;
                }
                if k.ctrl && k.sym == 0x66 {
                    self.find.focused = true;
                    cx.redraw();
                    return true;
                }
                if self.find.key(cx, k) {
                    self.search();
                    return true;
                }
                false
            }
            _ => false,
        }
    }

    fn content_height(&self) -> f32 {
        self.layout().content_h
    }
}

impl App for SettingsWin {
    fn app_id(&self) -> &'static str {
        "leafy-settings"
    }

    fn title(&self) -> String {
        format!("{} — {}", self.panel.section.name(), t("Settings"))
    }

    fn size(&self) -> (u32, u32) {
        (1000, 720)
    }

    fn min_size(&self) -> (u32, u32) {
        (720, 480)
    }

    fn paint(&mut self, ui: &mut Ui, area: Rect) {
        // A resized window brings the page's sidebar item back into view.
        if area != self.area {
            self.side_follow = true;
        }
        self.area = area;
        self.scale = ui.scale;
        self.panel.anim.hover = ui.hover;
        self.panel.anim.page = self.page_at.map_or(1.0, |at| (at.elapsed().as_secs_f32() / PAGE_S).min(1.0));
        self.panel.anim.from = self.glide.map(|(s, at)| (s, (at.elapsed().as_secs_f32() / GLIDE_S).min(1.0)));
        if std::mem::take(&mut self.seek) {
            // The option that was searched for, in the middle of the page.
            let l = self.layout();
            if let Some((_, r)) = l.rows.get(self.panel.selected) {
                self.scroll_to = Some((self.panel.anim.scroll + r.y - area.y - area.h * 0.4).max(0.0));
            }
        }
        let layout = self.layout();
        let max = (self.content_height() - (area.bottom() - layout.content.y)).max(0.0);
        self.panel.anim.scroll = self.panel.anim.scroll.clamp(0.0, max);
        self.scroll_to = self.scroll_to.map(|v| v.min(max));
        self.panel.anim.side_scroll = self.panel.anim.side_scroll.clamp(0.0, layout.side_max);
        if std::mem::take(&mut self.side_follow) {
            let i = Section::ALL.iter().position(|s| *s == self.panel.section).unwrap_or(0);
            let (item, sa) = (layout.sidebar[i], layout.side_area);
            let pad = 8.0 * self.scale;
            if item.bottom() > sa.bottom() - pad {
                self.panel.anim.side_scroll += item.bottom() - (sa.bottom() - pad);
            } else if item.y < sa.y + pad {
                self.panel.anim.side_scroll -= sa.y + pad - item.y;
            }
            self.panel.anim.side_scroll = self.panel.anim.side_scroll.clamp(0.0, layout.side_max);
        }
        // (Without its rows, as when the results of a search lie there.)
        let searching = self.panel.searching;
        self.panel.searching |= self.guest.is_some();
        settings::paint(&self.panel, &self.config, area, ui.theme, ui.text, ui.quads, ui.scene, ui.scale);
        self.panel.searching = searching;
        self.find.paint(ui, "settings:search", settings::search_field(&layout, ui.scale));
        if self.panel.searching {
            self.paint_found(ui, layout.content);
        } else if self.guest.is_some() {
            let at = self.guest_area();
            if let Some(g) = self.guest.as_mut() {
                g.app().paint(ui, at);
            }
        } else if let Some(at) = self.lit {
            // The searched option glows and fades.
            let k = 1.0 - (at.elapsed().as_secs_f32() / LIT_S).min(1.0);
            if let Some((_, r)) = layout.rows.get(self.panel.selected) {
                ui.scene.push_solid(*r, (r.h * 0.5).min(27.0 * ui.scale), ui.theme.roles.primary.with_alpha(0.32 * k.min(0.6) / 0.6));
            }
        }
        if let Some((_, p)) = self.pick.as_mut() {
            p.paint(ui, area);
        }
        if let Some((_, a)) = self.ask.as_mut() {
            a.paint(ui, area);
        }
        if let Some(b) = self.browse.as_mut() {
            b.paint(ui, area);
        }
    }

    fn event(&mut self, cx: &mut Cx, area: Rect, ev: &Ev) {
        if !matches!(ev, Ev::Scroll { .. } | Ev::Move(..) | Ev::Leave) {
            settings::forget_rows();
        }
        if let Some(b) = self.browse.as_mut() {
            match b.event(cx, ev) {
                crate::kit::Browsed::No => {}
                crate::kit::Browsed::Cancel => self.browse = None,
                crate::kit::Browsed::Path(p) => {
                    self.browse = None;
                    leafy_shell::emojiset::from_file(p);
                }
            }
            cx.redraw();
            return;
        }
        if let Some((kind, p)) = self.pick.as_mut() {
            let kind = *kind;
            match p.event(cx, area, ev) {
                crate::pick::Picked::No => {}
                crate::pick::Picked::Close => {
                    self.pick = None;
                    leafy_shell::syspage::hold(false);
                }
                crate::pick::Picked::Choice(c) => {
                    self.pick = None;
                    if kind == RowKind::Emoji && c.id == "pick" {
                        self.browse = Some(crate::kit::Browse::open(t("A font with emoji"), &leafy_core::paths::user_dir("DOWNLOAD", "Downloads"), vec!["ttf", "ttc", "otf"]));
                    } else if settings::choose(&mut self.config, kind, &c) {
                        self.changed();
                    }
                    self.run_system();
                    leafy_shell::syspage::hold(false);
                }
            }
            return;
        }
        if let Some((kind, a)) = self.ask.as_mut() {
            let kind = *kind;
            let done = a.event(cx, area, ev);
            if !matches!(done, crate::pick::Asked::No) {
                self.ask = None;
            }
            if let (crate::pick::Asked::Text(text), RowKind::AppsHint) = (&done, kind) {
                let id = std::mem::take(&mut self.renaming);
                self.config.theme.app_names.retain(|n| n.0 != id);
                self.config.theme.app_names.push((id, text.trim().replace(['|', '=', '"'], " ")));
                self.changed();
            } else if let crate::pick::Asked::Text(text) = &done {
                if settings::answer(&mut self.config, kind, text) {
                    self.changed();
                }
            }
            if self.ask.is_none() {
                leafy_shell::syspage::hold(false);
            }
            return;
        }
        if self.guest_event(cx, ev) || self.find_event(cx, ev) {
            return;
        }
        match ev {
            Ev::Down { x, y, button } if *button == BTN_LEFT => {
                if self.layout().side_area.contains(*x, *y) {
                    self.side_drag = Some((*x, *y, self.panel.anim.side_scroll, false));
                } else {
                    self.click(cx, *x, *y);
                }
            }
            Ev::Move(x, y) => {
                if let Some(kind) = self.drag {
                    self.slider_at(kind, *x, *y);
                }
                if let Some((_, y0, s0, moved)) = self.side_drag.as_mut() {
                    if *moved || (*y - *y0).abs() > 8.0 * self.scale {
                        *moved = true;
                        self.panel.anim.side_scroll = *s0 - (*y - *y0);
                    }
                }
                cx.redraw();
            }
            Ev::Up { .. } => {
                if self.drag.take().is_some() {
                    self.flush(true);
                }
                if let Some((x0, y0, _, moved)) = self.side_drag.take() {
                    if !moved {
                        self.click(cx, x0, y0);
                    }
                }
                cx.redraw();
            }
            Ev::Leave => cx.redraw(),
            Ev::Scroll { x, dy, .. } => {
                self.scroll_to = None;
                let layout = self.layout();
                if *x >= layout.content.x - 12.0 * self.scale {
                    self.panel.anim.scroll = (self.panel.anim.scroll + dy * 48.0 * cx.scale).max(0.0);
                } else if layout.side_max > 0.0 {
                    // A list too long for the window scrolls.
                    self.panel.anim.side_scroll = (self.panel.anim.side_scroll + dy * 48.0 * cx.scale).clamp(0.0, layout.side_max);
                } else {
                    // Over the sidebar the wheel turns pages (a finger's small
                    // steps add up to one).
                    self.page_acc += dy;
                    if self.page_acc.abs() >= crate::glide::WHEEL * 0.95 {
                        let i = Section::ALL.iter().position(|s| *s == self.panel.section).unwrap_or(0) as i32;
                        let next = (i + self.page_acc.signum() as i32).clamp(0, Section::ALL.len() as i32 - 1) as usize;
                        self.page_acc = 0.0;
                        self.goto(Section::ALL[next]);
                    }
                }
                cx.redraw();
            }
            Ev::Key(k) => {
                let visible = settings::visible_rows(&self.config, self.panel.section);
                let i = Section::ALL.iter().position(|s| *s == self.panel.section).unwrap_or(0);
                match k.sym {
                    sym::TAB if k.shift => self.goto(Section::ALL[(i + Section::ALL.len() - 1) % Section::ALL.len()]),
                    sym::TAB => self.goto(Section::ALL[(i + 1) % Section::ALL.len()]),
                    sym::PAGE_UP => self.goto(Section::ALL[i.saturating_sub(1)]),
                    sym::PAGE_DOWN => self.goto(Section::ALL[(i + 1).min(Section::ALL.len() - 1)]),
                    sym::UP => self.panel.selected = settings::step(&visible, self.panel.selected, -1),
                    sym::DOWN => self.panel.selected = settings::step(&visible, self.panel.selected, 1),
                    sym::LEFT | sym::RIGHT | sym::RETURN | sym::KP_ENTER => {
                        if let Some(row) = visible.get(self.panel.selected) {
                            let enter = matches!(k.sym, sym::RETURN | sym::KP_ENTER);
                            if enter && row.control == Control::Choice && self.open_pick(row.kind) {
                                cx.redraw();
                                return;
                            }
                            if let Some(action) = settings::action(row.kind) {
                                if enter {
                                    self.run(action);
                                }
                            } else {
                                let delta = if k.sym == sym::LEFT { -1 } else { 1 };
                                if settings::adjust(&mut self.config, row.kind, delta) {
                                    self.changed();
                                }
                                self.run_system();
                            }
                        }
                    }
                    _ => return,
                }
                // Keep the keyboard row in view.
                let layout = self.layout();
                if let Some((_, r)) = layout.rows.get(self.panel.selected) {
                    if r.bottom() > self.area.bottom() {
                        self.scroll_to = Some(self.panel.anim.scroll + r.bottom() - self.area.bottom() + 12.0 * self.scale);
                    } else if r.y < layout.content.y + 74.0 * self.scale && self.panel.anim.scroll > 0.0 {
                        self.scroll_to = Some((self.panel.anim.scroll - (layout.content.y + 74.0 * self.scale - r.y)).max(0.0));
                    }
                }
                cx.redraw();
            }
            _ => {}
        }
    }

    fn raw_key(&mut self, key: crate::app::RawKey) -> bool {
        self.guest.as_mut().is_some_and(|g| g.app().raw_key(key))
    }

    fn key_up(&mut self, sym: u32) {
        if let Some(g) = self.guest.as_mut() {
            g.app().key_up(sym);
        }
    }

    fn animating(&self) -> bool {
        self.guest.as_ref().is_some_and(|g| g.app_ref().animating()) ||
        self.page_at.is_some_and(|at| at.elapsed().as_secs_f32() < PAGE_S + 0.02)
            || self.glide.is_some_and(|(_, at)| at.elapsed().as_secs_f32() < GLIDE_S + 0.02)
            || self.knobs_moving()
            || self.scroll_to.is_some()
            || self.lit.is_some()
            || self.pick.as_ref().is_some_and(|(_, p)| p.animating())
            || self.ask.as_ref().is_some_and(|(_, a)| a.animating())
    }

    fn tick(&mut self, _dt: f32) {
        // Knobs ease toward their state (critically damped feel).
        let dt = self.knob_t.elapsed().as_secs_f32().min(0.05);
        self.knob_t = Instant::now();
        let rows = settings::visible_rows(&self.config, self.panel.section);
        let k = 1.0 - (-dt * 18.0).exp();
        for row in rows.iter().filter(|r| r.control == Control::Switch) {
            let target = if row.on { 1.0 } else { 0.0 };
            let v = self.panel.anim.knobs.entry(row.kind).or_insert(target);
            *v += (target - *v) * k;
            if (*v - target).abs() < 0.002 {
                *v = target;
            }
        }
        if let Some(to) = self.scroll_to {
            let left = to - self.panel.anim.scroll;
            if left.abs() < 0.5 {
                self.panel.anim.scroll = to;
                self.scroll_to = None;
            } else {
                self.panel.anim.scroll += left * (1.0 - (-dt * 14.0).exp());
            }
        }
        if self.lit.is_some_and(|at| at.elapsed().as_secs_f32() >= LIT_S) {
            self.lit = None;
        }
        if self.page_at.is_some_and(|at| at.elapsed().as_secs_f32() >= PAGE_S) {
            self.page_at = None;
        }
        if self.glide.is_some_and(|(_, at)| at.elapsed().as_secs_f32() >= GLIDE_S) {
            self.glide = None;
        }
    }

    fn wakeup(&self) -> Option<Duration> {
        // Also watch the file for edits made elsewhere.
        let busy = self.unsaved || leafy_shell::sysstate::pending() || leafy_shell::sysstate::reading();
        let guest = self.guest.as_ref().and_then(|g| g.app_ref().wakeup());
        Some(if guest.is_some() { Duration::from_millis(250) } else if busy { Duration::from_millis(70) } else { Duration::from_secs(1) })
    }

    fn poll(&mut self) -> bool {
        settings::forget_rows();
        if let Ok(page) = std::fs::read_to_string(wish()) {
            let _ = std::fs::remove_file(wish());
            self.show(page.trim());
            return true;
        }
        if self.guest.as_mut().is_some_and(|g| g.app().poll()) {
            self.reread();
            return true;
        }
        if self.unsaved {
            self.flush(true);
        }
        self.run_system();
        let emoji = leafy_shell::emojiset::turn();
        if emoji != self.emoji_turn {
            self.emoji_turn = emoji;
            return true;
        }
        // A system page re-reads its state while it is open (`touch` is
        // cheap when fresh): repaint when it changed.
        let _ = settings::visible_rows(&self.config, self.panel.section);
        let gen = leafy_shell::sysstate::generation();
        if gen != self.sys_gen {
            self.sys_gen = gen;
            return true;
        }
        // Someone else changed the config (the shell, a text editor).
        let now = config_stamp();
        if now != self.stamp {
            self.stamp = now;
            if let Ok(c) = Config::load(&leafy_core::paths::config_file()) {
                self.config = c;
                self.sync_knobs(false);
                return true;
            }
        }
        false
    }

    fn closing(&mut self) {
        self.leave();
        self.flush(true);
    }
}
