//! Lock screen: password entry verified through real PAM (`pam_authenticate`
//! with service "leafy-lock", falling back to "login"). No password is ever
//! stored or compared in Rust; a wrong password simply fails PAM and the
//! screen stays locked. PassShapes shows how many characters were typed
//! (count only, never the characters themselves).

pub(crate) use leafy_core::spring::ease_out_cubic;
use leafy_core::layout::Rect;
use leafy_core::theme::Theme;
use leafy_core::Color;
use leafy_render::{Scene, TextEngine, TextQuad};
use std::ffi::CString;
use std::os::raw::{c_char, c_int, c_void};
use std::time::Instant;

#[repr(C)]
struct PamMessage { msg_style: c_int, msg: *const c_char }
#[repr(C)]
struct PamResponse { resp: *mut c_char, resp_retcode: c_int }
#[repr(C)]
struct PamConv { conv: Option<unsafe extern "C" fn(c_int, *const *const PamMessage, *mut *mut PamResponse, *mut c_void) -> c_int>, appdata_ptr: *mut c_void }

#[link(name = "pam")]
extern "C" {
    fn pam_start(service: *const c_char, user: *const c_char, conv: *const PamConv, pamh: *mut *mut c_void) -> c_int;
    fn pam_authenticate(pamh: *mut c_void, flags: c_int) -> c_int;
    fn pam_end(pamh: *mut c_void, status: c_int) -> c_int;
}

/// PAM conversation: answers every prompt with the password passed through
/// `appdata_ptr` (a `*const CString` owned by `verify_with_service`).
///
/// The password used to live in a global `Mutex` that `verify_with_service`
/// kept locked across `pam_authenticate`, while this callback locked it
/// again on the same thread: std's mutex is not re-entrant, so the first
/// Enter on the lock screen deadlocked and the session could never unlock.
unsafe extern "C" fn conv_fn(num_msg: c_int, msg: *const *const PamMessage, resp: *mut *mut PamResponse, appdata: *mut c_void) -> c_int {
    const PAM_CONV_ERR: c_int = 19;
    if num_msg <= 0 || msg.is_null() || resp.is_null() || appdata.is_null() { return PAM_CONV_ERR; }
    let password = unsafe { &*(appdata as *const CString) };
    let responses = unsafe { libccalloc(num_msg as usize) };
    if responses.is_null() { return PAM_CONV_ERR; }
    for i in 0..num_msg as usize {
        let m = unsafe { *msg.add(i) };
        if m.is_null() { continue; }
        // PAM_PROMPT_ECHO_OFF = 1, PAM_PROMPT_ECHO_ON = 2: answer both with the typed password.
        let style = unsafe { (*m).msg_style };
        if style == 1 || style == 2 {
            let dup = unsafe { libcstrdup(password.as_ptr()) };
            unsafe { (*responses.add(i)).resp = dup; }
        }
    }
    unsafe { *resp = responses; }
    0
}

// Minimal libc shims via std's linked libc symbols (no extra crate needed).
extern "C" { fn calloc(n: usize, size: usize) -> *mut c_void; fn strdup(s: *const c_char) -> *mut c_char; }
unsafe fn libccalloc(n: usize) -> *mut PamResponse { unsafe { calloc(n, std::mem::size_of::<PamResponse>()) as *mut PamResponse } }
unsafe fn libcstrdup(s: *const c_char) -> *mut c_char { unsafe { strdup(s) } }

/// Verify `password` for the current user through PAM. Returns true only on
/// PAM_SUCCESS. Service "leafy-lock" when it is installed, else "login".
pub fn verify_password(password: &str) -> bool {
    // One service, one attempt: asking both counted every typo twice, and
    // `pam_faillock` locks the account after three.
    let own = ["/etc/pam.d/leafy-lock", "/usr/lib/pam.d/leafy-lock"].iter().any(|p| std::path::Path::new(p).exists());
    verify_with_service(if own { "leafy-lock" } else { "login" }, &current_username(), password)
}

fn verify_with_service(service: &str, user: &str, password: &str) -> bool {
    let Ok(secret) = CString::new(password) else { return false; };
    let conv = PamConv { conv: Some(conv_fn), appdata_ptr: &secret as *const CString as *mut c_void };
    let c_service = CString::new(service).unwrap_or_default();
    let c_user = CString::new(user).unwrap_or_default();
    let mut pamh: *mut c_void = std::ptr::null_mut();
    let rc = unsafe { pam_start(c_service.as_ptr(), c_user.as_ptr(), &conv, &mut pamh) };
    let auth = if rc != 0 || pamh.is_null() {
        -1
    } else {
        let auth = unsafe { pam_authenticate(pamh, 0) };
        unsafe { pam_end(pamh, auth) };
        auth
    };
    // `secret` outlives every use of `conv`; wipe it before it is freed.
    let mut bytes = secret.into_bytes_with_nul();
    bytes.fill(0);
    auth == 0 // PAM_SUCCESS
}

pub fn current_username() -> String {
    if let Some(u) = std::env::var_os("USER") {
        let s = u.to_string_lossy().into_owned();
        if !s.is_empty() { return s; }
    }
    // Fallback: /proc/self/loginuid is numeric; read passwd by uid instead.
    if let Ok(status) = std::fs::read_to_string("/proc/self/status") {
        for line in status.lines() {
            if let Some(rest) = line.strip_prefix("Uid:") {
                if let Some(uid) = rest.split_whitespace().next() {
                    if let Ok(pw) = std::fs::read_to_string("/etc/passwd") {
                        for entry in pw.lines() {
                            let mut f = entry.split(':');
                            let name = f.next().unwrap_or("");
                            let _pw = f.next();
                            let u = f.next().unwrap_or("");
                            if u == uid && !name.is_empty() { return name.to_string(); }
                        }
                    }
                }
            }
        }
    }
    "user".into()
}

/// Rows of the lock screen's power menu.
pub use crate::homewidgets::Hit as MediaHit;

/// Cards under the password.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Card {
    Media,
    Notifs,
    Battery,
    Date,
}

/// What the lock screen shows besides the password. Of the notifications
/// only the apps' names are here, never a word of what they say.
pub struct Extras {
    pub look: leafy_core::config::LockConfig,
    pub ctx: crate::homewidgets::Ctx,
    pub notifs: usize,
    pub apps: Vec<String>,
    pub caps: bool,
    pub online: bool,
    pub signal: Option<u8>,
    pub percent_inside: bool,
    pub weight: leafy_core::config::IconWeight,
    /// The user's own picture.
    pub face: Option<std::sync::Arc<leafy_render::png::Image>>,
    /// The on-screen keyboard needs the room.
    pub crowded: bool,
    pub login: leafy_core::login::LoginConfig,
    /// Keyboard layouts, the one in use first.
    pub layouts: String,
    pub pointer: Option<(f32, f32)>,
}

/// Where the user's picture is kept (the settings put it there).
pub fn face_file() -> std::path::PathBuf {
    leafy_core::paths::data_dir().join("face.png")
}

/// The cards, from the top: the player, then a row of small ones. What does
/// not fit above the bottom edge is left out.
pub fn cards(e: &Extras, screen: Rect, s: f32) -> Vec<(Card, Rect)> {
    let mut out = Vec::new();
    if e.crowded {
        return out;
    }
    let l = layout_for(screen, s);
    let bottom = screen.bottom() - 28.0 * s;
    let mut y = l.form.bottom() + 56.0 * s;
    // The power button's corner stays free on a narrow screen.
    let w = (460.0 * s).min(screen.w - 48.0 * s);
    let x = screen.x + (screen.w - w) * 0.5;
    let h = match e.look.media.as_str() {
        "small" => 76.0,
        "medium" => 156.0,
        "large" => 236.0,
        _ => 0.0,
    } * s;
    if e.ctx.media.is_some() && h > 0.0 {
        // A lower screen gets a smaller one.
        if let Some(h) = [h, 156.0 * s, 76.0 * s].into_iter().find(|v| *v <= h && y + v <= bottom) {
            out.push((Card::Media, Rect::new(x, y, w, h)));
            y += h + 12.0 * s;
        }
    }
    let mut small = Vec::new();
    if e.look.notifs != "off" && e.notifs > 0 {
        small.push(Card::Notifs);
    }
    if e.look.battery && e.ctx.battery.is_some() {
        small.push(Card::Battery);
    }
    if e.look.date {
        small.push(Card::Date);
    }
    let h = 76.0 * s;
    if !small.is_empty() && y + h <= bottom {
        let gap = 10.0 * s;
        let one = ((w - gap * (small.len() - 1) as f32) / small.len() as f32).min(w * 0.66);
        let mut x = screen.x + (screen.w - one * small.len() as f32 - gap * (small.len() - 1) as f32) * 0.5;
        for c in small {
            out.push((c, Rect::new(x, y, one, h)));
            x += one + gap;
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn paint_card(card: Card, r: Rect, e: &Extras, theme: &Theme, text: &mut TextEngine, quads: &mut Vec<TextQuad>, scene: &mut Scene, s: f32) {
    use crate::homewidgets::{self, Kind};
    let kind = match card {
        Card::Media => Kind::Media,
        Card::Battery => Kind::Battery,
        Card::Date => Kind::Date,
        Card::Notifs => {
            let c = &theme.roles;
            let round = homewidgets::card_radius(r, s);
            scene.push_solid(r, round, c.container_high.with_alpha(0.94));
            crate::rim(scene, theme, r, leafy_render::Corners::uniform(round), 1.0);
            let d = r.h - 24.0 * s;
            let disc = Rect::new(r.x + 12.0 * s, r.y + 12.0 * s, d, d);
            scene.push_solid(disc, d * 0.5, c.primary_container);
            let i = d * 0.46;
            crate::iconfont::draw(scene, text, Rect::new(disc.x + (d - i) * 0.5, disc.y + (d - i) * 0.5, i, i), crate::iconfont::glyph::BELL, leafy_core::config::IconWeight::Fill, c.on_primary_container);
            let x = disc.right() + 12.0 * s;
            let room = r.right() - 16.0 * s - x;
            let count = e.notifs.to_string();
            let sub = if e.look.notifs == "apps" && !e.apps.is_empty() { e.apps.join(", ") } else { leafy_core::i18n::t("Notifications").to_string() };
            quads.clear();
            text.layout(&count, crate::fonts::BOLD, 20.0 * s, x, r.y + r.h * 0.5 - 2.0 * s, c.on_surface, quads);
            let sub = crate::widgets::fit_text(text, &sub, crate::fonts::REGULAR, 13.0 * s, room);
            text.layout(&sub, crate::fonts::REGULAR, 13.0 * s, x, r.y + r.h * 0.5 + 17.0 * s, c.on_surface_variant, quads);
            scene.push_text(quads, Some(r));
            return;
        }
    };
    homewidgets::paint(kind, r, &e.ctx, theme, text, quads, scene, s, e.weight);
}

/// How long before going to sleep the screen gets darker, s.
const DUSK: f32 = 10.0;

pub const POWER_ROWS: [crate::power::PowerAction; 3] =
    [crate::power::PowerAction::Suspend, crate::power::PowerAction::Reboot, crate::power::PowerAction::Shutdown];

#[derive(Default)]
pub struct LockPanel {
    pub open: bool,
    pub password: String,
    pub error: String,
    pub attempts: u32,
    /// Answer for the submitted password. PAM sleeps for a couple of seconds
    /// after a wrong one (`pam_faildelay`), so it runs on its own thread:
    /// on the compositor thread that froze every frame, the cursor and all
    /// clients until PAM gave up.
    pub(crate) checking: Option<std::sync::mpsc::Receiver<bool>>,
    /// When it locked: the clock, date, name and form come in one by one.
    pub(crate) opened: Option<Instant>,
    /// When each shown shape was typed (it pops in); no secret in here.
    pub(crate) typed_at: Vec<Instant>,
    /// A wrong password: the form shakes and the field flashes red.
    pub(crate) error_at: Option<Instant>,
    /// The power menu (bottom right) and the row waiting for a second tap.
    pub menu_open: bool,
    pub(crate) menu_at: Option<Instant>,
    pub armed: Option<crate::power::PowerAction>,
    /// The cards as last painted.
    pub cards: Vec<(Card, Rect)>,
    /// Leafy Login, its preview or its editor (`login`).
    pub login: Option<crate::login::Login>,
    /// What can be pressed besides the fixed parts, as last painted.
    pub(crate) zones: Vec<(Rect, crate::login::Hit)>,
    /// The screen it was painted on.
    pub(crate) area: Rect,
    /// The PIN pad, since when; the key pressed last.
    pub(crate) pad: Option<Instant>,
    pub(crate) pad_down: Option<(char, Instant)>,
    /// The time shown, the one before, when it changed.
    pub(crate) clock: (String, String, Option<Instant>),
    /// The last sign of somebody; when the field went and came back.
    pub(crate) quiet: Option<Instant>,
    pub(crate) away_at: Option<Instant>,
    pub(crate) back_at: Option<Instant>,
    /// Going to sleep (Leafy Login).
    pub(crate) dark: Option<Instant>,
    pub(crate) turned: crate::login::Turned,
}

/// Where a click or tap on the lock screen lands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LockHit {
    None,
    Field,
    Go,
    Power,
    Menu(crate::power::PowerAction),
    Media(MediaHit),
    Login(crate::login::Hit),
}

/// Overwrite a secret before its memory is released.
pub fn wipe(secret: &mut String) {
    // SAFETY: zero bytes are valid UTF-8, and the string is cleared right after.
    unsafe { secret.as_bytes_mut().fill(0) };
    secret.clear();
}

impl LockPanel {
    pub fn lock(&mut self) {
        if !self.open {
            self.opened = Some(Instant::now());
        }
        self.open = true;
        wipe(&mut self.password);
        self.typed_at.clear();
        self.error.clear();
        self.menu_open = false;
        self.armed = None;
        self.pad = None;
        self.away_at = None;
        self.quiet = Some(Instant::now());
    }
    pub fn unlock(&mut self) {
        self.open = false;
        wipe(&mut self.password);
        self.typed_at.clear();
        self.error.clear();
        self.checking = None;
        self.menu_open = false;
        self.armed = None;
        self.login = None;
        self.pad = None;
        self.turned.clear();
        self.zones.clear();
    }
    /// True while PAM is still deciding about the submitted password.
    pub fn is_checking(&self) -> bool {
        self.checking.is_some() || self.login.as_ref().is_some_and(|l| l.busy)
    }
    /// Something on the lock screen is still moving (frames are needed).
    pub fn is_animating(&self) -> bool {
        if !self.open {
            return false;
        }
        let within = |t: Option<Instant>, s: f32| t.is_some_and(|t| t.elapsed().as_secs_f32() < s);
        within(self.opened, 1.4) || within(self.error_at, 0.7) || within(self.menu_at, 0.3)
            || within(self.pad, 0.7)
            || within(self.pad_down.map(|d| d.1), 0.25)
            || within(self.clock.2, 0.55)
            || within(self.away_at, 0.75)
            || within(self.back_at, 0.3)
            || self.dark.is_some()
            || self.login.as_ref().is_some_and(|l| l.is_moving())
            || self.typed_at.last().is_some_and(|t| t.elapsed().as_secs_f32() < 0.4)
    }
    pub fn push_char(&mut self, c: char) {
        if !self.is_checking() && self.password.len() < 128 {
            self.password.push(c);
            self.typed_at.push(Instant::now());
            self.error.clear();
        }
    }
    pub fn backspace(&mut self) {
        if !self.is_checking() {
            self.password.pop();
            self.typed_at.pop();
            self.error.clear();
        }
    }
    /// Escape: start the password over (and close the power menu).
    pub fn clear(&mut self) {
        self.menu_open = false;
        self.armed = None;
        if !self.is_checking() {
            wipe(&mut self.password);
            self.typed_at.clear();
            self.error.clear();
        }
    }
    /// Show the screen as it is after its entry animations (previews).
    pub fn skip_intro(&mut self) {
        let past = Instant::now().checked_sub(std::time::Duration::from_secs(3));
        if let Some(p) = past {
            self.opened = Some(p);
            self.menu_at = Some(p);
            self.typed_at.iter_mut().for_each(|t| *t = p);
        }
    }

    pub fn toggle_menu(&mut self) {
        self.menu_open = !self.menu_open;
        self.menu_at = Some(Instant::now());
        self.armed = None;
    }
    /// Time passes: the clock's digits, the field that hides when nobody is
    /// there, the computer that goes to sleep. `true`: put it to sleep now.
    pub fn tick(&mut self, clock: &str, look: &leafy_core::login::LoginConfig, keyboard: bool) -> bool {
        use crate::login::Mode;
        if !self.open {
            return false;
        }
        let now = Instant::now();
        if self.clock.0 != clock {
            let was = std::mem::replace(&mut self.clock.0, clock.to_string());
            self.clock.2 = (!was.is_empty()).then_some(now);
            self.clock.1 = was;
        }
        let quiet = now.saturating_duration_since(*self.quiet.get_or_insert(now)).as_secs_f32();
        let mode = self.login.as_ref().map(|l| l.mode);
        let waiting = self.login.as_ref().is_some_and(|l| l.list.is_some() || l.prompt.is_some() || l.leaving.is_some());
        let idle = self.password.is_empty() && !self.is_checking() && !waiting && !self.menu_open && self.pad.is_none() && !keyboard;
        let own = mode.is_some() || look.on_lock;
        if own && look.hide_s > 0 && idle && mode != Some(Mode::Edit) && quiet >= look.hide_s as f32 && self.away_at.is_none() {
            self.away_at = Some(now);
            self.error.clear();
        }
        if mode != Some(Mode::Real) || look.idle_min == 0 || self.is_checking() || waiting {
            return false;
        }
        match self.dark {
            None if quiet >= look.idle_min as f32 * 60.0 - DUSK => {
                self.dark = Some(now);
                false
            }
            // Black by now. (This clock stands still during sleep.)
            Some(d) if d.elapsed().as_secs_f32() >= DUSK => {
                self.dark = None;
                self.quiet = Some(now);
                self.opened = Some(now);
                true
            }
            _ => false,
        }
    }

    /// Hand the password to PAM on a worker thread; `poll` reports the result.
    pub fn submit(&mut self) {
        if self.login.is_some() {
            // (An empty one too: an account may have no password.)
            if !self.is_checking() {
                self.login_submit();
            }
            return;
        }
        if self.is_checking() || self.password.is_empty() {
            return;
        }
        let mut password = std::mem::take(&mut self.password);
        // Keep the shapes on screen while PAM works: same count, no secret.
        self.password = "\u{2022}".repeat(password.chars().count());
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("leafy-lock-pam".into())
            .spawn(move || {
                let ok = verify_password(&password);
                wipe(&mut password);
                let _ = tx.send(ok);
            });
        match spawned {
            Ok(_) => self.checking = Some(rx),
            Err(_) => {
                self.password.clear();
                self.typed_at.clear();
                self.error = "Could not check the password".into();
            }
        }
    }
    /// Collect PAM's answer. Returns true when something changed on screen.
    pub fn poll(&mut self) -> bool {
        if let Some(l) = &mut self.login {
            use crate::login::Verdict;
            return match l.poll() {
                Verdict::None => false,
                Verdict::Changed => true,
                Verdict::Again(error) => {
                    wipe(&mut self.password);
                    self.typed_at.clear();
                    if let Some(e) = error {
                        self.attempts += 1;
                        self.error = e;
                        self.error_at = Some(Instant::now());
                    }
                    true
                }
            };
        }
        let Some(rx) = &self.checking else { return false };
        match rx.try_recv() {
            Ok(true) => {
                self.unlock();
                true
            }
            Ok(false) | Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.checking = None;
                self.attempts += 1;
                self.password.clear();
                self.typed_at.clear();
                self.error = "Incorrect password".into();
                self.error_at = Some(Instant::now());
                true
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => false,
        }
    }

    pub fn hit(&self, screen: Rect, scale: f32, x: f32, y: f32) -> LockHit {
        // Over everything else but the power menu.
        let l = layout_for(screen, scale);
        if !self.menu_open {
            if let Some(h) = self.zone(x, y) {
                return LockHit::Login(h);
            }
            if self.login.as_ref().is_some_and(|l| l.mode == crate::login::Mode::Edit) {
                return LockHit::None;
            }
        }
        if self.menu_open {
            if let Some((_, a)) = l.menu.iter().find(|(r, _)| r.contains(x, y)) {
                return LockHit::Menu(*a);
            }
        }
        if l.power.contains(x, y) {
            return LockHit::Power;
        }
        if let Some((_, r)) = self.cards.iter().find(|(c, r)| *c == Card::Media && r.contains(x, y)) {
            return LockHit::Media(crate::homewidgets::hit(crate::homewidgets::Kind::Media, *r, scale, x, y));
        }
        if !self.password.is_empty() && l.go.contains(x, y) {
            return LockHit::Go;
        }
        if l.avatar.contains(x, y) || l.field.contains(x, y) {
            return LockHit::Field;
        }
        LockHit::None
    }
}

/// Glitter Login's screen: big clock, date and name over the blurred
/// wallpaper, then the avatar beside a pill password field; the power menu
/// in the bottom right corner.
pub struct Layout {
    pub form: Rect,
    pub avatar: Rect,
    /// The field when nothing is typed (it narrows for `go`).
    pub field: Rect,
    pub go: Rect,
    pub power: Rect,
    pub menu: Vec<(Rect, crate::power::PowerAction)>,
}

pub fn layout_for(screen: Rect, scale: f32) -> Layout {
    let s = scale;
    let h = screen.h;
    let form_w = (400.0 * s).min(screen.w - 48.0 * s);
    let form = Rect::new(screen.x + (screen.w - form_w) * 0.5, screen.y + h * 0.54, form_w, 58.0 * s);
    let avatar = Rect::new(form.x, form.y, 58.0 * s, 58.0 * s);
    let field = Rect::new(form.x + 70.0 * s, form.y, form.w - 70.0 * s, form.h);
    let go = Rect::new(form.right() - 58.0 * s, form.y, 58.0 * s, 58.0 * s);
    let power = Rect::new(screen.right() - 28.0 * s - 48.0 * s, screen.bottom() - 28.0 * s - 48.0 * s, 48.0 * s, 48.0 * s);
    let (row_h, row_w) = (46.0 * s, (320.0 * s).min(screen.w - 56.0 * s));
    let menu = POWER_ROWS
        .iter()
        .enumerate()
        .map(|(i, a)| {
            let y = power.y - 10.0 * s - (POWER_ROWS.len() - i) as f32 * row_h;
            (Rect::new(power.right() - row_w, y, row_w, row_h), *a)
        })
        .collect();
    Layout {
        form,
        avatar,
        field,
        go,
        power,
        menu,
    }
}

pub(crate) fn ease_out_back(t: f32, k: f32) -> f32 {
    let t = t.clamp(0.0, 1.0) - 1.0;
    1.0 + t * t * ((k + 1.0) * t + k)
}

/// Glitter's PassShapes: each character typed into `field` pops in as a
/// shape; how many, never which.
pub(crate) fn paint_typed(scene: &mut Scene, field: Rect, typed_at: &[Instant], typed: usize, color: Color, s: f32) {
    let unit = 20.0 * s;
    let gap = 6.0 * s;
    let room = (((field.w - 34.0 * s) + gap) / (unit + gap)).floor().max(1.0) as usize;
    let first = typed.saturating_sub(room);
    for i in first..typed {
        let at = typed_at.get(i).map(|t| t.elapsed().as_secs_f32()).unwrap_or(1.0);
        let k = ease_out_back(at / 0.26, 2.2).max(0.0);
        let x = field.x + 20.0 * s + (i - first) as f32 * (unit + gap);
        let c = Rect::new(x + unit * (1.0 - k) * 0.5, field.y + (field.h - unit * k) * 0.5, unit * k, unit * k);
        crate::pass_shapes::paint_shape(scene, c, crate::pass_shapes::kind_for(i), 1.0, color);
    }
}

#[allow(clippy::too_many_arguments)]
pub fn paint(panel: &mut LockPanel, user: &str, extras: &Extras, active: bool, screen: Rect, theme: &Theme, text: &mut TextEngine, quads: &mut Vec<TextQuad>, scene: &mut Scene, scale: f32) {
    if !panel.open {
        return;
    }
    let s = scale;
    let roles = &theme.roles;
    let l = layout_for(screen, s);
    let since = |t: Option<Instant>| t.map(|t| t.elapsed().as_secs_f32()).unwrap_or(10.0);
    let opened = since(panel.opened);
    // Glitter's stages: each part fades and rises in after its delay.
    let stage = |delay: f32, dur: f32| ease_out_cubic((opened - delay) / dur);
    // The whole output: the blurred wallpaper (while locked the compositor
    // draws no window, so nothing of the session is under it), lightly
    // tinted so the wallpaper's colours still show, as Glitter Login's.
    // Leafy Login's look, on the lock screen too unless that is off.
    let own = panel.is_login() || extras.login.on_lock;
    let plain = leafy_core::login::LoginConfig::default();
    let look = if own { &extras.login } else { &plain };
    let extras = &Extras { login: look.clone(), look: extras.look.clone(), ctx: extras.ctx.clone(), apps: extras.apps.clone(), face: extras.face.clone(), layouts: extras.layouts.clone(), ..*extras };
    let mode = panel.login.as_ref().map(|l| l.mode);
    let editing = mode == Some(crate::login::Mode::Edit);
    if active {
        panel.zones.clear();
        panel.area = screen;
    }
    if look.blur {
        let mut bg = crate::panel_glass(theme, roles.surface_dim, 0.96);
        bg.opacity = bg.opacity.min(0.4);
        scene.push_glass(screen, 0.0, bg);
    }
    scene.push_solid(screen, 0.0, Color::BLACK.with_alpha(look.dim));
    let body = scene.cmds.len();
    let wall = &crate::login::on_wall(roles);
    let cx = screen.x + screen.w * 0.5;
    let rise = |scene: &mut Scene, start: usize, a: f32| {
        if a < 0.999 {
            scene.fade_from(start, a.max(0.0));
            scene.transform_from(start, (cx, screen.y + screen.h * 0.5), 1.0, 0.0, (1.0 - a) * 30.0 * s);
        }
    };

    // Clock, date ("Wednesday, 23 December"), name, widgets.
    let dt = crate::datetime::DateTime::now();
    let lang = leafy_core::i18n::current();
    let wd = leafy_core::i18n::weekday(lang, dt.weekday, false);
    let mut cap = wd.chars();
    let wd: String = cap.next().map(|c| c.to_uppercase().chain(cap).collect()).unwrap_or_default();
    let date = format!("{wd}, {} {}", dt.day, leafy_core::i18n::month(lang, dt.month, false, false));
    {
        let mut pen = crate::login::Pen { theme, text, quads, scene, s, pointer: extras.pointer };
        crate::login::paint_spots(panel, extras, user, &date, screen, &mut pen, active, &stage);
    }

    // Nobody there: the field and all around it is away.
    let gone = match (panel.away_at, panel.back_at) {
        (Some(t), _) => ease_out_cubic(t.elapsed().as_secs_f32() / 0.7),
        (_, Some(t)) => 1.0 - ease_out_cubic(t.elapsed().as_secs_f32() / 0.26),
        _ => 0.0,
    };

    // The form: avatar, field, and the go button sliding out from behind it.
    let start = scene.cmds.len();
    let err = since(panel.error_at);
    let shake = if err < 0.3 { (err / 0.3 * std::f32::consts::TAU * 2.0).sin() * 14.0 * s * (1.0 - err / 0.3) } else { 0.0 };
    let flash = (1.0 - err / 0.6).clamp(0.0, 1.0);
    let typed = panel.password.chars().count();
    let go_t = if typed > 0 { ease_out_back(since(panel.typed_at.first().copied()) / 0.38, 1.1) } else { 0.0 };
    let mut av = l.avatar;
    if panel.is_checking() {
        // The picture breathes while it is being checked.
        let k = (opened * std::f32::consts::TAU / 0.84).sin().abs() * 0.08 * av.w;
        av = Rect::new(av.x - k * 0.5, av.y - k * 0.5, av.w + k, av.h + k);
    }
    scene.push_solid(av, av.w * 0.5, roles.primary);
    if let Some(face) = &extras.face {
        scene.push_image(av, av.w * 0.5, face.clone());
    } else {
    let initial: String = user.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_else(|| "?".into());
    let ipx = 26.0 * s;
    let iw = text.measure(&initial, crate::fonts::MEDIUM, ipx);
    quads.clear();
    text.layout(&initial, crate::fonts::MEDIUM, ipx, av.x + (av.w - iw) * 0.5, av.y + av.h * 0.5 + ipx * 0.36, roles.on_primary, quads);
    scene.push_text(quads, None);
    }
    let field = Rect::new(l.field.x, l.field.y, l.field.w - 62.0 * s * go_t.clamp(0.0, 1.05), l.field.h);
    if go_t > 0.01 {
        let g = Rect::new(field.right() + 4.0 * s - (1.0 - go_t) * (l.go.w + 4.0 * s), l.go.y, l.go.w, l.go.h);
        let r = l.go.h * 0.5;
        scene.push_solid_corners(g, leafy_render::scene::Corners { tl: 6.0 * s, bl: 6.0 * s, tr: r, br: r }, roles.primary.with_alpha(go_t.clamp(0.0, 1.0)));
        let gs = 24.0 * s * (0.6 + 0.4 * go_t.min(1.0));
        crate::iconfont::draw_mat(scene, text, Rect::new(g.x + (g.w - gs) * 0.5, g.y + (g.h - gs) * 0.5, gs, gs), crate::iconfont::mat::ARROW_RIGHT, true, roles.on_primary);
    }
    // Focused field: less round where it meets the button.
    let round = field.h * 0.5;
    let (lr, rr) = (round + (16.0 * s - round) * go_t.min(1.0), round + (6.0 * s - round) * go_t.min(1.0));
    let base_col = roles.container_high.with_alpha(0.82);
    scene.push_solid_corners(field, leafy_render::scene::Corners { tl: lr, bl: lr, tr: rr, br: rr }, base_col.mix(roles.error.with_alpha(0.85), flash * 0.55));
    if typed == 0 {
        let is = 20.0 * s;
        crate::iconfont::draw(scene, text, Rect::new(field.x + 18.0 * s, field.y + (field.h - is) * 0.5, is, is), crate::iconfont::glyph::LOCK, leafy_core::config::IconWeight::Fill, roles.on_surface_variant);
        let ppx = 18.0 * s;
        quads.clear();
        let ask = panel.login.as_ref().and_then(|l| l.prompt.as_deref()).filter(|p| !p.is_empty()).unwrap_or(leafy_core::i18n::t("Password"));
        text.layout(ask, crate::fonts::REGULAR, ppx, field.x + 50.0 * s, field.y + field.h * 0.5 + ppx * 0.36, roles.on_surface_variant.with_alpha(0.85), quads);
        scene.push_text(quads, Some(field));
    } else {
        paint_typed(scene, field, &panel.typed_at, typed, roles.primary, s);
    }
    let msg = if panel.is_checking() { leafy_core::i18n::t("Checking…") } else if !panel.error.is_empty() { leafy_core::i18n::t(&panel.error) } else if let Some(n) = panel.login.as_ref().map(|l| l.note.as_str()).filter(|n| !n.is_empty()) { n } else if extras.caps { leafy_core::i18n::t("Caps Lock is on") } else { "" };
    if !msg.is_empty() {
        let mpx = 15.0 * s;
        let mw = text.measure(msg, crate::fonts::REGULAR, mpx);
        let col = if panel.error.is_empty() { wall.on_surface_variant } else { wall.error };
        quads.clear();
        text.layout(msg, crate::fonts::REGULAR, mpx, cx - mw * 0.5, l.form.bottom() + 14.0 * s + mpx, col, quads);
        scene.push_text(quads, None);
    }
    let a = stage(0.38, 0.52);
    if a < 0.999 || shake.abs() > 0.01 {
        let lift = (1.0 - ease_out_back((opened - 0.38) / 0.76, 1.3)) * 40.0 * s;
        scene.fade_from(start, a.max(0.0));
        scene.transform_from(start, (cx, l.form.y), 1.0, shake, lift);
    }
    if editing {
        scene.fade_from(start, 0.35);
    } else if gone > 0.001 {
        scene.fade_from(start, 1.0 - gone);
        scene.transform_from(start, (cx, l.form.y), 1.0 - gone * 0.04, 0.0, gone * 14.0 * s);
    }
    {
        let mut pen = crate::login::Pen { theme, text, quads, scene, s, pointer: extras.pointer };
        crate::login::paint_pad(panel, l.form, screen, &mut pen, active);
    }

    // The cards, and the state of the computer in the corner.
    for (i, (card, r)) in if panel.is_login() || panel.pad.is_some() { Vec::new() } else { cards(extras, screen, s) }.into_iter().enumerate() {
        let start = scene.cmds.len();
        paint_card(card, r, extras, theme, text, quads, scene, s);
        rise(scene, start, stage(0.6 + i as f32 * 0.08, 0.5));
    }
    let start = scene.cmds.len();
    let row = Rect::new(screen.x, screen.y + 20.0 * s, screen.w - 28.0 * s, 28.0 * s);
    let mut right = row.right();
    if let Some(b) = extras.ctx.battery {
        let w = crate::widgets::battery_icon_w(s * 1.15);
        right -= w;
        crate::widgets::battery_icon(scene, text, Rect::new(right, row.y, w, row.h), s * 1.15, (b, extras.ctx.charging, extras.percent_inside), wall.on_surface, wall.surface);
        right -= 10.0 * s;
    }
    crate::widgets::network_icon(scene, text, Rect::new(right - 24.0 * s, row.y, 24.0 * s, row.h), s * 1.15, (extras.online, extras.signal), extras.weight, wall.on_surface);
    rise(scene, start, stage(0.94, 0.5));

    if panel.is_login() {
        let a = ease_out_back((opened - 0.7) / 0.7, 1.2).max(0.0);
        let mut pen = crate::login::Pen { theme, text, quads, scene, s, pointer: extras.pointer };
        crate::login::paint_corners(panel, extras, screen, l.power, &mut pen, active, a);
        crate::login::paint_editor(panel, screen, &mut pen, active);
    }
    let fade = |scene: &mut Scene| {
        // Logged in: the picture comes nearer and goes out. Before sleep it
        // gets dark in two steps, so that a move can still stop it.
        if let Some(t) = panel.login.as_ref().and_then(|l| l.leaving) {
            let k = (t.elapsed().as_secs_f32() / 0.5).clamp(0.0, 1.0);
            scene.transform_from(body, (cx, screen.y + screen.h * 0.5), 1.0 + 0.06 * k * k, 0.0, 0.0);
            scene.push_solid(screen, 0.0, Color::BLACK.with_alpha(k));
        }
        if let Some(t) = panel.dark {
            let t = t.elapsed().as_secs_f32();
            let k = if t < DUSK - 1.4 { t / (DUSK - 1.4) * 0.6 } else { 0.6 + (t - DUSK + 1.4) / 1.2 * 0.4 };
            scene.push_solid(screen, 0.0, Color::BLACK.with_alpha(k.clamp(0.0, 1.0)));
        }
    };
    if editing {
        return;
    }

    // Power: one round button, the menu above it.
    let start = scene.cmds.len();
    let p = l.power;
    let open = panel.menu_open;
    scene.push_solid(p, if open { 16.0 * s } else { p.h * 0.5 }, if open { roles.primary.with_alpha(0.85) } else { roles.container_high.with_alpha(0.7) });
    let ps = 22.0 * s;
    crate::iconfont::draw(scene, text, Rect::new(p.x + (p.w - ps) * 0.5, p.y + (p.h - ps) * 0.5, ps, ps), crate::iconfont::glyph::POWER, leafy_core::config::IconWeight::Bold, if open { roles.on_primary } else { roles.on_surface });
    rise(scene, start, stage(0.94, 0.5));
    if open {
        let start = scene.cmds.len();
        let first = l.menu.first().map(|m| m.0).unwrap_or_default();
        let last = l.menu.last().map(|m| m.0).unwrap_or_default();
        let card = Rect::new(first.x, first.y, first.w, last.bottom() - first.y);
        scene.push_shadow_off(card, 8.0 * s, 20.0 * s, Color::BLACK.with_alpha(0.3), 24.0 * s);
        scene.push_solid(card, 20.0 * s, roles.container_high.with_alpha(0.97));
        for (r, a) in &l.menu {
            let armed = panel.armed == Some(*a);
            if armed {
                scene.push_solid(Rect::new(r.x + 4.0 * s, r.y + 3.0 * s, r.w - 8.0 * s, r.h - 6.0 * s), (r.h - 6.0 * s) * 0.3, roles.error_container);
            }
            let fg = if armed { roles.on_error_container } else { roles.on_surface };
            let is = 20.0 * s;
            crate::iconfont::draw(scene, text, Rect::new(r.x + 18.0 * s, r.y + (r.h - is) * 0.5, is, is), a.glyph(), leafy_core::config::IconWeight::Bold, fg);
            let label = if armed { leafy_core::i18n::t("Tap again to confirm") } else { leafy_core::i18n::t(a.label()) };
            let lpx = 15.0 * s;
            quads.clear();
            text.layout(label, crate::fonts::REGULAR, lpx, r.x + 50.0 * s, r.y + r.h * 0.5 + lpx * 0.36, fg, quads);
            scene.push_text(quads, Some(*r));
        }
        let t = ease_out_cubic(since(panel.menu_at) / 0.22);
        if t < 0.999 {
            scene.fade_from(start, t);
            scene.transform_from(start, (p.right(), p.y), 0.92 + 0.08 * t, 0.0, (1.0 - t) * 8.0 * s);
        }
    }
    fade(scene);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lock_panel_buffers_and_clears_on_failure_path() {
        let mut p = LockPanel::default();
        p.lock();
        p.push_char('a'); p.push_char('b');
        assert_eq!(p.password, "ab");
        p.backspace();
        assert_eq!(p.password, "a");
        p.unlock();
        assert!(!p.open && p.password.is_empty());
    }
    #[test]
    fn username_is_nonempty() {
        assert!(!current_username().is_empty());
    }
}
