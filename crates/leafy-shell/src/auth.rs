//! The administrator's password dialog (Glitter `PolkitUI.qml`): shown when
//! an app asks polkit for a right. The compositor's polkit agent
//! (`polkitd.rs`) sends what to show and takes the answer; the password is
//! wiped here as soon as it is handed over.

use crate::lock::wipe;
use leafy_core::i18n::t;
use leafy_core::layout::Rect;
use leafy_core::theme::Theme;
use leafy_core::Color;
use leafy_render::{Scene, TextEngine, TextQuad};
use std::sync::mpsc::Sender;
use std::time::Instant;

/// From the agent.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// A request: what for, and whose password it takes.
    Begin { id: u32, message: String, user: String },
    /// PAM asks for a line; `echo`: it may be seen (a name, a code).
    Prompt { id: u32, text: String, echo: bool },
    /// PAM says something ("Place your finger on the reader").
    Note { id: u32, text: String, error: bool },
    /// Wrong; a new prompt follows.
    Failed { id: u32 },
    /// Over: granted, given up or withdrawn by the app.
    End { id: u32 },
}

/// To the agent.
#[derive(Debug)]
pub enum Answer {
    Text(u32, String),
    Cancel(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthHit {
    None,
    Field,
    Cancel,
    Send,
}

#[derive(Debug, Default)]
pub struct AuthPanel {
    pub open: bool,
    id: u32,
    message: String,
    user: String,
    prompt: String,
    echo: bool,
    /// PAM waits for a line (else it is thinking).
    waiting: bool,
    input: String,
    typed_at: Vec<Instant>,
    note: String,
    note_error: bool,
    opened: Option<Instant>,
    error_at: Option<Instant>,
    answers: Option<Sender<Answer>>,
}

impl AuthPanel {
    pub fn connect(&mut self, answers: Sender<Answer>) {
        self.answers = Some(answers);
    }

    /// Take an event; the sound it makes, if any.
    pub fn event(&mut self, e: Event) -> Option<&'static str> {
        match e {
            Event::Begin { id, message, user } => {
                self.reset();
                self.open = true;
                self.id = id;
                self.message = message;
                self.user = user;
                self.opened = Some(Instant::now());
                return Some("auth");
            }
            Event::Prompt { id, text, echo } if id == self.id && self.open => {
                self.clear();
                self.prompt = text.trim_end().trim_end_matches(':').to_string();
                self.echo = echo;
                self.waiting = true;
            }
            Event::Note { id, text, error } if id == self.id && self.open => {
                self.note = text;
                self.note_error = error;
            }
            Event::Failed { id } if id == self.id && self.open => {
                self.clear();
                self.waiting = false;
                self.note = t("Incorrect password").into();
                self.note_error = true;
                self.error_at = Some(Instant::now());
                return Some("error");
            }
            Event::End { id } if id == self.id => self.reset(),
            _ => {}
        }
        None
    }

    fn reset(&mut self) {
        self.clear();
        self.open = false;
        self.waiting = false;
        self.note.clear();
        self.prompt.clear();
        self.error_at = None;
    }

    fn clear(&mut self) {
        wipe(&mut self.input);
        self.typed_at.clear();
    }

    pub fn push_char(&mut self, c: char) {
        if self.waiting && !c.is_control() && self.input.len() < 256 {
            // Room up front: a growing string would leave copies behind.
            self.input.reserve(if self.input.capacity() == 0 { 1024 } else { 0 });
            self.input.push(c);
            self.typed_at.push(Instant::now());
            self.note.clear();
        }
    }

    pub fn backspace(&mut self) {
        self.input.pop();
        self.typed_at.pop();
    }

    pub fn submit(&mut self) {
        if !self.waiting || self.input.is_empty() {
            return;
        }
        let text = std::mem::take(&mut self.input);
        // The shapes stay while PAM works: as many, without the secret.
        self.input = "•".repeat(text.chars().count());
        self.waiting = false;
        self.note.clear();
        self.send(Answer::Text(self.id, text));
    }

    pub fn cancel(&mut self) {
        self.send(Answer::Cancel(self.id));
        self.reset();
    }

    fn send(&self, a: Answer) {
        if let Some(tx) = &self.answers {
            let _ = tx.send(a);
        }
    }

    pub fn is_animating(&self) -> bool {
        let within = |t: Option<Instant>, s: f32| t.is_some_and(|t| t.elapsed().as_secs_f32() < s);
        self.open && (within(self.opened, 0.6) || within(self.error_at, 0.7) || within(self.typed_at.last().copied(), 0.4))
    }

    /// Settled, for previews.
    pub fn skip_intro(&mut self) {
        self.opened = Instant::now().checked_sub(std::time::Duration::from_secs(3));
    }

    pub fn hit(&self, screen: Rect, scale: f32, text: &TextEngine, x: f32, y: f32) -> AuthHit {
        let l = self.layout(screen, scale, text);
        [(l.cancel, AuthHit::Cancel), (l.send, AuthHit::Send), (l.field, AuthHit::Field)].into_iter().find(|(r, _)| r.contains(x, y)).map_or(AuthHit::None, |(_, h)| h)
    }

    fn layout(&self, screen: Rect, s: f32, text: &TextEngine) -> Layout {
        let w = (420.0 * s).min(screen.w - 32.0 * s);
        let pad = 24.0 * s;
        let inner = w - 2.0 * pad;
        let lines = crate::notify::wrap_lines(text, &self.message, crate::fonts::REGULAR, 14.0 * s, inner, 5);
        let note = crate::notify::wrap_lines(text, &self.note, crate::fonts::REGULAR, 13.0 * s, inner, 3);
        let title = 48.0 * s + 16.0 * s;
        let message = title + 28.0 * s;
        let field = message + lines.len() as f32 * 20.0 * s + 20.0 * s;
        let notes = field + 54.0 * s + 8.0 * s;
        let buttons = notes + note.len() as f32 * 18.0 * s + 10.0 * s;
        let h = buttons + 44.0 * s + 2.0 * pad;
        // A little above the middle, where the on-screen keyboard is not.
        let y = screen.y + ((screen.h - h) * 0.4).max(8.0 * s);
        let card = Rect::new(screen.x + (screen.w - w) * 0.5, y, w, h);
        let (x, top) = (card.x + pad, card.y + pad);
        let bw = |label: &str| text.measure(t(label), crate::fonts::MEDIUM, 14.0 * s) + 40.0 * s;
        let send = Rect::new(x + inner - bw(SEND), top + buttons, bw(SEND), 44.0 * s);
        Layout {
            card,
            icon: Rect::new(x, top, 48.0 * s, 48.0 * s),
            title: top + title,
            message: top + message,
            lines,
            field: Rect::new(x, top + field, inner, 54.0 * s),
            notes: top + notes,
            note,
            cancel: Rect::new(send.x - 10.0 * s - bw("Cancel"), send.y, bw("Cancel"), send.h),
            send,
        }
    }
}

const SEND: &str = "Authenticate";

struct Layout {
    card: Rect,
    icon: Rect,
    /// Tops of the title, the message and the notes.
    title: f32,
    message: f32,
    lines: Vec<String>,
    field: Rect,
    notes: f32,
    note: Vec<String>,
    cancel: Rect,
    send: Rect,
}

pub fn paint(panel: &AuthPanel, screen: Rect, theme: &Theme, text: &mut TextEngine, quads: &mut Vec<TextQuad>, scene: &mut Scene, s: f32) {
    if !panel.open {
        return;
    }
    let r = &theme.roles;
    let since = |t: Option<Instant>| t.map_or(10.0, |t| t.elapsed().as_secs_f32());
    let shown = crate::lock::ease_out_cubic(since(panel.opened) / 0.16);
    scene.push_solid(screen, 0.0, Color::BLACK.with_alpha(0.35 * shown));
    let start = scene.cmds.len();
    let l = panel.layout(screen, s, text);
    let round = theme.r(32.0) * s;
    scene.push_glass(l.card, round, crate::panel_glass(theme, r.surface, 0.92));
    // Denser than other panels: what it asks must be readable over anything.
    let edge = 1.5 * s;
    scene.push_solid(Rect::new(l.card.x + edge, l.card.y + edge, l.card.w - 2.0 * edge, l.card.h - 2.0 * edge), round - edge, r.surface.with_alpha(0.72));
    let mut line = |scene: &mut Scene, text: &mut TextEngine, value: &str, font: u8, px: f32, x: f32, base: f32, color: Color, clip: Rect| {
        quads.clear();
        text.layout(value, font, px, x, base, color, quads);
        scene.push_text(quads, Some(clip));
    };
    scene.push_solid(l.icon, l.icon.h * 0.3, r.primary_container);
    let g = 26.0 * s;
    let icon = Rect::new(l.icon.x + (l.icon.w - g) * 0.5, l.icon.y + (l.icon.h - g) * 0.5, g, g);
    crate::iconfont::draw(scene, text, icon, crate::iconfont::glyph::LOCK, leafy_core::config::IconWeight::Fill, r.on_primary_container);
    // Whose password, when it is not one's own.
    if panel.user != crate::lock::current_username() {
        let px = 14.0 * s;
        line(scene, text, &panel.user, crate::fonts::MEDIUM, px, l.icon.right() + 14.0 * s, l.icon.y + l.icon.h * 0.5 + px * 0.36, r.on_surface_variant, l.card);
    }
    line(scene, text, t("Authentication required"), crate::fonts::MEDIUM, 20.0 * s, l.icon.x, l.title + 17.0 * s, r.on_surface, l.card);
    for (i, m) in l.lines.iter().enumerate() {
        line(scene, text, m, crate::fonts::REGULAR, 14.0 * s, l.icon.x, l.message + (i as f32 * 20.0 + 14.0) * s, r.on_surface_variant, l.card);
    }

    let flash = (1.0 - since(panel.error_at) / 0.6).clamp(0.0, 1.0);
    // The field in use: less round, as every active thing.
    let round = if panel.waiting { l.field.h * 0.3 } else { l.field.h * 0.5 };
    if panel.waiting {
        let o = 2.0 * s;
        scene.push_solid(Rect::new(l.field.x - o, l.field.y - o, l.field.w + 2.0 * o, l.field.h + 2.0 * o), round + o, r.primary.mix(r.error, flash));
    }
    scene.push_solid(l.field, round, r.container_highest.mix(r.error, flash * 0.4));
    let px = 16.0 * s;
    let base = l.field.y + l.field.h * 0.5 + px * 0.36;
    let text_x = l.field.x + 20.0 * s;
    if panel.input.is_empty() {
        // PAM's own words, but its bare "Password" in the user's language.
        let hint = if panel.prompt.is_empty() || panel.prompt == "Password" { t("Password") } else { &panel.prompt };
        line(scene, text, hint, crate::fonts::REGULAR, px, text_x, base, r.on_surface_variant, l.field);
    } else if panel.echo {
        line(scene, text, &panel.input, crate::fonts::REGULAR, px, text_x, base, r.on_surface, l.field);
    } else {
        crate::lock::paint_typed(scene, l.field, &panel.typed_at, panel.input.chars().count(), r.primary, s);
    }
    let checking = [t("Checking…").to_string()];
    let (notes, color) = if !l.note.is_empty() {
        (&l.note[..], if panel.note_error { r.error } else { r.on_surface_variant })
    } else if !panel.waiting && !panel.input.is_empty() {
        (&checking[..], r.on_surface_variant)
    } else {
        (&[][..], r.on_surface_variant)
    };
    for (i, m) in notes.iter().enumerate() {
        line(scene, text, m, crate::fonts::REGULAR, 13.0 * s, l.icon.x, l.notes + (i as f32 * 18.0 + 13.0) * s, color, l.card);
    }

    let ready = panel.waiting && !panel.input.is_empty();
    for (rect, label, bg, fg) in [
        (l.cancel, "Cancel", r.container_highest, r.on_surface),
        (l.send, SEND, if ready { r.primary } else { r.primary.with_alpha(0.35) }, if ready { r.on_primary } else { r.on_surface }),
    ] {
        crate::pane(scene, theme, rect, leafy_render::Corners::uniform(rect.h * 0.5), bg);
        let px = 14.0 * s;
        line(scene, text, t(label), crate::fonts::MEDIUM, px, rect.x + 20.0 * s, rect.y + rect.h * 0.5 + px * 0.36, fg, rect);
    }

    let err = since(panel.error_at);
    let shake = if err < 0.3 { (err / 0.3 * std::f32::consts::TAU * 2.0).sin() * 12.0 * s * (1.0 - err / 0.3) } else { 0.0 };
    let grow = 0.9 + 0.1 * crate::lock::ease_out_back(since(panel.opened) / 0.38, 1.4);
    if shown < 0.999 || (grow - 1.0).abs() > 0.001 || shake != 0.0 {
        scene.fade_from(start, shown);
        scene.transform_from(start, (l.card.x + l.card.w * 0.5, l.card.y + l.card.h * 0.5), grow, shake, 0.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_password_goes_to_the_agent_once_and_is_not_kept() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut p = AuthPanel::default();
        p.connect(tx);
        assert_eq!(p.event(Event::Begin { id: 7, message: "Set the time zone".into(), user: "u".into() }), Some("auth"));
        p.push_char('x');
        p.submit();
        assert!(rx.try_recv().is_err(), "nothing is typed before PAM asks");
        p.event(Event::Prompt { id: 7, text: "Password: ".into(), echo: false });
        "ab\n".chars().for_each(|c| p.push_char(c));
        p.submit();
        p.submit();
        assert!(matches!(rx.try_recv(), Ok(Answer::Text(7, s)) if s == "ab"));
        assert!(rx.try_recv().is_err(), "sent once");
        assert_eq!(p.input, "••");
        assert_eq!(p.event(Event::Failed { id: 7 }), Some("error"));
        assert!(p.open && p.input.is_empty() && p.note_error);
        p.event(Event::End { id: 6 });
        assert!(p.open, "another request's end is not this one's");
        p.cancel();
        assert!(!p.open && matches!(rx.try_recv(), Ok(Answer::Cancel(7))));
    }

    #[test]
    fn the_dialog_fits_and_its_buttons_can_be_hit() {
        let mut text = TextEngine::new(256);
        crate::fonts::load_defaults(&mut text);
        let mut p = AuthPanel::default();
        p.event(Event::Begin { id: 1, message: "Authentication is required to ".repeat(12), user: "u".into() });
        for (w, h, s) in [(1366.0, 768.0, 1.0), (400.0, 640.0, 1.0), (1320.0, 1680.0, 2.0)] {
            let screen = Rect::new(0.0, 0.0, w, h);
            let l = p.layout(screen, s, &text);
            assert!(l.card.x >= 0.0 && l.card.right() <= w && l.card.bottom() <= h);
            assert!(l.notes >= l.field.bottom() && l.send.y >= l.notes && l.send.bottom() <= l.card.bottom());
            assert!(l.cancel.x >= l.card.x && l.cancel.right() <= l.send.x);
            assert_eq!(p.hit(screen, s, &text, l.send.x + 5.0, l.send.y + 5.0), AuthHit::Send);
            assert_eq!(p.hit(screen, s, &text, l.cancel.x + 5.0, l.cancel.y + 5.0), AuthHit::Cancel);
            assert_eq!(p.hit(screen, s, &text, 1.0, 1.0), AuthHit::None);
        }
    }
}
