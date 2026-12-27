//! Leafy Login: LeafyUI as the login screen of `greetd`. What it can show
//! (`[login]`, shared with the lock screen), who can log in and to what, the
//! talk with greetd, and the copy of the user's look the login screen reads:
//! it runs as its own user, before anybody's home is open to it.
//!
//! What the user's folder holds is data written by that user, and passwords
//! of others are typed on this screen. So nothing from there is ever run:
//! the look is read into a fresh config, field by field ([`look_of`]).

use crate::config::{Config, Section, Value};
use crate::json::{self, J};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};

pub const LIB: &str = "/usr/local/lib/leafy-login";
pub const VAR: &str = "/var/lib/leafy-login";
/// Installs, switches on and takes away; run as root.
pub const SCRIPT: &str = include_str!("../../../assets/login/login.sh");

static ON: AtomicBool = AtomicBool::new(false);

/// This process is the login screen: nobody is logged in, nothing is run.
pub fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

pub fn set_on() {
    ON.store(true, Ordering::Relaxed);
}

// ------------------------------------------------------------------ [login]

/// Something on the login screen that can be put anywhere.
#[derive(Clone, Debug, PartialEq)]
pub struct Spot {
    /// `clock`, `date`, `user` (always there) or a widget's id.
    pub id: String,
    /// The middle, as a part of the screen.
    pub x: f32,
    pub y: f32,
    /// Degrees, clockwise.
    pub rot: f32,
    pub scale: f32,
    pub show: bool,
    /// The clock: hours over minutes.
    pub stack: bool,
}

/// Widgets of the login screen: id, name.
pub const WIDGETS: [(&str, &str); 6] = [
    ("widget:clock", "Clock"),
    ("widget:date", "Date"),
    ("widget:battery", "Battery"),
    ("month", "Calendar"),
    ("host", "This computer"),
    ("message", "Your message"),
];

impl Spot {
    fn new(id: &str, x: f32, y: f32) -> Self {
        Self { id: id.into(), x, y, rot: 0.0, scale: 1.0, show: true, stack: false }
    }

    pub fn defaults() -> Vec<Spot> {
        vec![Spot::new("clock", 0.5, 0.2), Spot::new("date", 0.5, 0.335), Spot::new("user", 0.5, 0.485)]
    }

    pub fn widget(id: &str) -> Spot {
        Spot::new(id, 0.18, 0.5)
    }

    pub fn is_widget(&self) -> bool {
        WIDGETS.iter().any(|w| w.0 == self.id)
    }

    fn parse(text: &str) -> Option<Spot> {
        let mut f = text.split_whitespace();
        let id = f.next()?;
        let base = Spot::defaults().into_iter().find(|s| s.id == id).or_else(|| WIDGETS.iter().any(|w| w.0 == id).then(|| Spot::widget(id)))?;
        let mut n = |d: f32, lo: f32, hi: f32| f.next().and_then(|v| v.parse::<f32>().ok()).filter(|v| v.is_finite()).unwrap_or(d).clamp(lo, hi);
        let (x, y, rot, scale) = (n(base.x, 0.0, 1.0), n(base.y, 0.0, 1.0), n(0.0, -180.0, 180.0), n(1.0, 0.3, 3.0));
        let rest: Vec<&str> = f.collect();
        Some(Spot { x, y, rot, scale, show: !rest.contains(&"off"), stack: rest.contains(&"stack"), ..base })
    }

    fn text(&self) -> String {
        format!("{} {:.4} {:.4} {:.0} {:.3}{}{}", self.id, self.x, self.y, self.rot, self.scale, if self.show { "" } else { " off" }, if self.stack { " stack" } else { "" })
    }
}

/// `[login]`: the look of the login screen, and of the lock screen with
/// `on_lock`.
#[derive(Clone, Debug, PartialEq)]
pub struct LoginConfig {
    pub spots: Vec<Spot>,
    pub blur: bool,
    /// How much darker the wallpaper is, 0..0.8.
    pub dim: f32,
    /// Seconds without a move until the password field hides (0: never).
    pub hide_s: u32,
    /// Minutes until the computer sleeps on the login screen (0: never).
    pub idle_min: u32,
    /// A finger on the field opens the PIN pad, not the keyboard.
    pub pin: bool,
    pub message: String,
    pub on_lock: bool,
}

impl Default for LoginConfig {
    fn default() -> Self {
        Self { spots: Spot::defaults(), blur: true, dim: 0.12, hide_s: 12, idle_min: 5, pin: false, message: String::new(), on_lock: true }
    }
}

impl LoginConfig {
    pub const KEYS: &'static [&'static str] = &["layout", "blur", "dim", "hide_s", "idle_min", "pin", "message", "on_lock"];

    pub fn read(s: &Section) -> Self {
        let d = Self::default();
        let on = |k: &str, d: bool| s.get(k).and_then(|v| v.as_bool()).unwrap_or(d);
        let num = |k: &str, d: f32, hi: f32| s.get(k).and_then(|v| v.as_f32()).filter(|v| v.is_finite()).unwrap_or(d).clamp(0.0, hi);
        Self {
            spots: spots(s.get("layout").and_then(|v| v.as_str()).unwrap_or("")),
            blur: on("blur", d.blur),
            dim: num("dim", d.dim, 0.8),
            hide_s: num("hide_s", d.hide_s as f32, 600.0) as u32,
            idle_min: num("idle_min", d.idle_min as f32, 240.0) as u32,
            pin: on("pin", d.pin),
            message: s.get("message").and_then(|v| v.as_str()).unwrap_or("").chars().take(200).collect(),
            on_lock: on("on_lock", d.on_lock),
        }
    }

    pub fn write(&self, s: &mut Section) {
        let layout = if self.spots == Spot::defaults() { String::new() } else { self.spots.iter().map(Spot::text).collect::<Vec<_>>().join("; ") };
        s.set("layout", Value::Str(layout));
        s.set("dim", Value::Num((self.dim as f64 * 100.0).round() / 100.0));
        s.set("hide_s", Value::Num(self.hide_s as f64));
        s.set("idle_min", Value::Num(self.idle_min as f64));
        s.set("message", Value::Str(self.message.clone()));
        for (k, v) in [("blur", self.blur), ("pin", self.pin), ("on_lock", self.on_lock)] {
            s.set(k, Value::Bool(v));
        }
    }

    pub fn has(&self, id: &str) -> bool {
        self.spots.iter().any(|s| s.id == id)
    }
}

/// The three that are always there first, then the widgets.
fn spots(text: &str) -> Vec<Spot> {
    let mut out = Spot::defaults();
    for s in text.split(';').filter_map(Spot::parse).take(20) {
        match out.iter_mut().find(|o| o.id == s.id) {
            Some(o) => *o = s,
            None => out.push(s),
        }
    }
    out
}

// ------------------------------------------------------- who and to what

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct User {
    pub login: String,
    /// The full name, or the login when there is none.
    pub name: String,
}

/// Ordinary accounts with a shell, from the text of `/etc/passwd`.
pub fn users_in(passwd: &str) -> Vec<User> {
    passwd
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            let [login, _, uid, _, gecos, _, shell] = f[..] else { return None };
            let uid: u32 = uid.parse().ok()?;
            if !(1000..60000).contains(&uid) || shell.ends_with("nologin") || shell.ends_with("/false") || login.is_empty() {
                return None;
            }
            let full = gecos.split(',').next().unwrap_or("").trim();
            Some(User { login: login.into(), name: if full.is_empty() { login.into() } else { full.into() } })
        })
        .collect()
}

pub fn users() -> Vec<User> {
    let mut v = users_in(&std::fs::read_to_string("/etc/passwd").unwrap_or_default());
    if v.is_empty() {
        // Accounts kept on a server (LDAP), or none but root.
        let all = std::process::Command::new("getent").arg("passwd").output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        v = users_in(&all);
    }
    if v.is_empty() {
        v.push(User { login: "root".into(), name: "root".into() });
    }
    v
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Session {
    /// The file's name, to remember it by.
    pub id: String,
    pub name: String,
    pub exec: String,
    pub desktop: String,
}

fn session_in(id: &str, text: &str) -> Option<Session> {
    let mut main = false;
    let (mut name, mut exec, mut try_exec, mut desktop) = (String::new(), String::new(), String::new(), String::new());
    for l in text.lines().map(str::trim) {
        if l.starts_with('[') {
            main = l == "[Desktop Entry]";
            continue;
        }
        let Some((k, v)) = l.split_once('=').filter(|_| main) else { continue };
        let v = v.trim();
        match k.trim() {
            "Name" => name = v.into(),
            "Exec" => exec = v.into(),
            "TryExec" => try_exec = v.into(),
            "DesktopNames" => desktop = v.trim_end_matches(';').replace(';', ":"),
            "Hidden" | "NoDisplay" if v.eq_ignore_ascii_case("true") => return None,
            _ => {}
        }
    }
    let words: Vec<&str> = exec.split_whitespace().filter(|w| !(w.len() == 2 && w.starts_with('%'))).collect();
    if name.is_empty() || words.is_empty() || (!try_exec.is_empty() && !Path::new(&try_exec).is_file() && !crate::proc::on_path(&try_exec)) {
        return None;
    }
    Some(Session { id: id.into(), name, exec: words.join(" "), desktop })
}

/// Desktops that can be started, by name.
pub fn sessions_in(dirs: &[PathBuf]) -> Vec<Session> {
    let mut out: Vec<Session> = Vec::new();
    for dir in dirs {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let path = e.path();
            if path.extension().is_none_or(|x| x != "desktop") {
                continue;
            }
            let id = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            // The first folder wins (`/usr/local` over `/usr`).
            if out.iter().any(|s| s.id == id) {
                continue;
            }
            out.extend(std::fs::read_to_string(&path).ok().and_then(|t| session_in(&id, &t)));
        }
    }
    out.sort_by_key(|s| (s.name.to_lowercase(), s.id.clone()));
    // Two files that start the same thing under one name are one choice.
    out.dedup_by(|a, b| a.name == b.name && a.exec == b.exec);
    out
}

pub fn sessions() -> Vec<Session> {
    let mut dirs = vec![PathBuf::from("/usr/local/share/wayland-sessions"), PathBuf::from("/usr/share/wayland-sessions")];
    if on() {
        // (NixOS and the like say where.)
        dirs.extend(std::env::var("XDG_DATA_DIRS").unwrap_or_default().split(':').filter(|d| d.starts_with('/')).map(|d| Path::new(d).join("wayland-sessions")));
    }
    sessions_in(&dirs)
}

/// What was chosen the last time.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Choice {
    pub user: String,
    pub lang: String,
    /// The user's session: login, id.
    pub sessions: Vec<(String, String)>,
}

impl Choice {
    fn file() -> PathBuf {
        crate::paths::data_dir().join("login-choice")
    }

    fn parse(text: &str) -> Self {
        let mut c = Self::default();
        for l in text.lines() {
            let f: Vec<&str> = l.split_whitespace().collect();
            match f[..] {
                ["user", u] => c.user = u.into(),
                ["lang", l] => c.lang = l.into(),
                ["session", u, s] => c.sessions.push((u.into(), s.into())),
                _ => {}
            }
        }
        c
    }

    fn text(&self) -> String {
        let mut s = format!("user {}\nlang {}\n", self.user, self.lang);
        for (u, x) in &self.sessions {
            s.push_str(&format!("session {u} {x}\n"));
        }
        s
    }

    pub fn load() -> Self {
        Self::parse(&std::fs::read_to_string(Self::file()).unwrap_or_default())
    }

    pub fn save(&self) {
        if on() {
            let _ = crate::fsio::save(&Self::file(), self.text().as_bytes());
        }
    }

    pub fn session_of(&self, user: &str) -> Option<&str> {
        self.sessions.iter().find(|s| s.0 == user).map(|s| s.1.as_str())
    }

    pub fn set_session(&mut self, user: &str, id: &str) {
        self.sessions.retain(|s| s.0 != user);
        self.sessions.push((user.into(), id.into()));
    }
}

// ------------------------------------------------------------------ greetd

pub enum Answer {
    /// The session starts as soon as this process ends.
    In,
    Wrong,
    /// PAM wants something more (a code): show the text, send [`Greet::say`].
    Ask(String),
    Note(String),
    Failed(String),
}

/// One attempt to log in, on its own thread.
pub struct Greet {
    say: Sender<String>,
    pub news: Receiver<Answer>,
}

fn send(sock: &mut (impl Read + Write), msg: J) -> Result<J, String> {
    let text = msg.to_json();
    let mut all = (text.len() as u32).to_ne_bytes().to_vec();
    all.extend_from_slice(text.as_bytes());
    let mut text = text.into_bytes();
    let done = sock.write_all(&all).and_then(|_| sock.flush());
    // (A password may be in there.)
    all.fill(0);
    text.fill(0);
    done.map_err(|e| e.to_string())?;
    let mut len = [0u8; 4];
    sock.read_exact(&mut len).map_err(|e| e.to_string())?;
    let len = u32::from_ne_bytes(len) as usize;
    if len > 1 << 20 {
        return Err("greetd: too long an answer".into());
    }
    let mut body = vec![0u8; len];
    sock.read_exact(&mut body).map_err(|e| e.to_string())?;
    json::parse(&String::from_utf8_lossy(&body)).ok_or_else(|| "greetd: not understood".into())
}

/// The whole talk: `ask` gives the answer to a further question.
fn talk(sock: &mut (impl Read + Write), user: &str, password: String, start: &Session, tell: &dyn Fn(Answer), ask: &dyn Fn(String) -> Option<String>) -> Answer {
    let kind = |k: &str| ("type", J::s(k));
    let mut password = Some(password);
    let mut answer = send(sock, J::obj_from([kind("create_session"), ("username", J::s(user))]));
    let mut started = false;
    loop {
        let a = match answer {
            Ok(a) => a,
            Err(e) => return Answer::Failed(e),
        };
        let of = |k: &str| a.get(k).and_then(|v| v.str()).unwrap_or("").to_string();
        answer = match of("type").as_str() {
            "success" if started => return Answer::In,
            "success" => {
                started = true;
                let mut env = vec![J::s("XDG_SESSION_TYPE=wayland"), J::s(format!("XDG_SESSION_DESKTOP={}", start.id))];
                if !start.desktop.is_empty() {
                    env.push(J::s(format!("XDG_CURRENT_DESKTOP={}", start.desktop)));
                }
                let cmd = start.exec.split_whitespace().map(J::s).collect();
                send(sock, J::obj_from([kind("start_session"), ("cmd", J::Arr(cmd)), ("env", J::Arr(env))]))
            }
            "auth_message" => {
                let text = of("auth_message");
                let reply = match of("auth_message_type").as_str() {
                    // The password answers the first secret question.
                    "secret" if password.as_ref().is_some_and(|p| !p.is_empty()) => password.take(),
                    "secret" | "visible" => {
                        password = None;
                        match ask(text) {
                            Some(t) => Some(t),
                            None => {
                                let _ = send(sock, J::obj_from([kind("cancel_session")]));
                                return Answer::Note(String::new());
                            }
                        }
                    }
                    _ => {
                        tell(Answer::Note(text));
                        None
                    }
                };
                send(sock, J::obj_from([kind("post_auth_message_response"), ("response", reply.map_or(J::Null, J::Str))]))
            }
            _ => {
                let _ = send(sock, J::obj_from([kind("cancel_session")]));
                return if of("error_type") == "auth_error" { Answer::Wrong } else { Answer::Failed(of("description")) };
            }
        };
    }
}

impl Greet {
    pub fn start(user: String, password: String, session: Session) -> Greet {
        let (say, said) = std::sync::mpsc::channel::<String>();
        let (tx, news) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let path = std::env::var_os("GREETD_SOCK").unwrap_or_default();
            let end = match std::os::unix::net::UnixStream::connect(path) {
                Ok(mut sock) => talk(
                    &mut sock,
                    &user,
                    password,
                    &session,
                    &|a| drop(tx.send(a)),
                    // Dropping the `Greet` (another user was picked) gives up.
                    &|text| tx.send(Answer::Ask(text)).ok().and_then(|_| said.recv().ok()),
                ),
                Err(e) => Answer::Failed(format!("greetd: {e}")),
            };
            let _ = tx.send(end);
        });
        Greet { say, news }
    }

    pub fn say(&self, text: String) {
        let _ = self.say.send(text);
    }
}

// ---------------------------------------------------------------- the look

/// Only what is drawn on the login screen and how it is typed on: colours,
/// glass, the wallpaper, the screens, the keyboard. No commands, no paths.
pub fn look_of(from: &Config) -> Config {
    let mut c = Config::default();
    c.theme = from.theme.clone();
    c.theme.rom_dir = String::new();
    // (Everybody can read the folder.)
    c.theme.apps_hidden.clear();
    c.theme.app_names.clear();
    c.theme.notif_blocked.clear();
    c.glass = from.glass;
    c.wallpaper = from.wallpaper;
    c.output = from.output.clone();
    c.input = from.input.clone();
    c.access = from.access.clone();
    c.lock.tall_clock = from.lock.tall_clock;
    c.lock.media = "off".into();
    c.lock.notifs = "off".into();
    c.login = from.login.clone();
    c.motion_blur = from.motion_blur;
    c.cursor_cutout = from.cursor_cutout;
    c.cursor_stem = from.cursor_stem;
    c.cursor_size = from.cursor_size;
    c.cursor_light = from.cursor_light;
    c.sounds.enabled = false;
    c.xwayland = false;
    c.update_check = false;
    c
}

pub fn user_dir(user: &str) -> PathBuf {
    Path::new(VAR).join("users").join(user)
}

/// A plain file of a sensible size: not a pipe or a device that would keep
/// the login screen waiting.
fn plain(path: PathBuf, max: u64) -> Option<PathBuf> {
    std::fs::symlink_metadata(&path).ok().filter(|m| m.is_file() && m.len() <= max)?;
    Some(path)
}

pub fn face_of(user: &str) -> Option<PathBuf> {
    plain(user_dir(user).join("face.png"), 8 << 20)
}

/// The look of `user`, else of anybody who has one, else LeafyUI's own.
pub fn look(user: &str) -> Config {
    let read = |u: &str| {
        let dir = user_dir(u);
        let mut c = look_of(&Config::load(&plain(dir.join("look.conf"), 1 << 20)?).ok()?);
        c.wallpaper_image = plain(dir.join("wallpaper"), 80 << 20).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        Some(c)
    };
    read(user).or_else(|| users().iter().find_map(|u| read(&u.login))).unwrap_or_else(|| look_of(&Config::default()))
}

/// Copies the look for the login screen, when it is installed. `config` is
/// the desktop's; the pictures are copied only when they changed.
pub fn sync(config: &Config, user: &str, face: &Path) {
    sync_to(&user_dir(user), config, face);
}

fn sync_to(dir: &Path, config: &Config, face: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if !dir.is_dir() {
        return;
    }
    // Readable by the login screen whatever the umask says.
    let put = |name: &str, bytes: &[u8]| {
        let tmp = dir.join(format!("{name}.new"));
        let done = std::fs::write(&tmp, bytes)
            .and_then(|_| std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o644)))
            .and_then(|_| std::fs::rename(&tmp, dir.join(name)));
        if let Err(e) = done {
            eprintln!("leafyui: login screen's {name}: {e}");
        }
    };
    let wall = crate::wallpaper::resolve_image(&config.wallpaper_image);
    for (name, from) in [("wallpaper", wall.as_deref()), ("face.png", Some(face))] {
        let stamp = dir.join(format!("{name}.of"));
        let meta = from.and_then(|f| Some((f, std::fs::metadata(f).ok().filter(|m| m.is_file() && m.len() <= 80 << 20)?)));
        let Some((from, m)) = meta else {
            let _ = std::fs::remove_file(dir.join(name));
            let _ = std::fs::remove_file(stamp);
            continue;
        };
        // (Not the path: the folder can be read by everybody.)
        let at = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
        let now = format!("{} {at}", m.len());
        if std::fs::read_to_string(&stamp).is_ok_and(|was| was == now) && dir.join(name).is_file() {
            continue;
        }
        if let Ok(bytes) = std::fs::read(from) {
            put(name, &bytes);
            put(&format!("{name}.of"), now.as_bytes());
        }
    }
    let text = look_of(config).to_text();
    if std::fs::read_to_string(dir.join("look.conf")).ok().as_deref() != Some(&text) {
        put("look.conf", text.as_bytes());
    }
}

/// Installed, and the one in use.
pub fn state() -> (bool, bool) {
    let installed = Path::new(LIB).join("leafyui").is_file();
    (installed, installed && std::fs::read_to_string("/etc/greetd/config.toml").is_ok_and(|t| t.contains("leafy-login/start.sh")))
}

/// Where this LeafyUI is, for the login screen's own copy.
pub fn binary() -> Option<PathBuf> {
    let me = std::env::current_exe().ok()?;
    // Installed over while it runs: "/usr/local/bin/leafyui (deleted)".
    let me = PathBuf::from(me.to_string_lossy().trim_end_matches(" (deleted)").to_string());
    Some(me.with_file_name("leafyui")).filter(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ordinary_accounts_are_listed_with_their_names() {
        let v = users_in("root:x:0:0::/root:/bin/bash\nada:x:1000:1000:Ada L,,,:/home/ada:/bin/zsh\nbob:x:1001:1001::/home/bob:/usr/bin/fish\ngreeter:x:963:963::/:/usr/bin/nologin\nold:x:1002:1002::/:/bin/false\nbroken\n");
        assert_eq!(v, [User { login: "ada".into(), name: "Ada L".into() }, User { login: "bob".into(), name: "bob".into() }]);
    }

    #[test]
    fn sessions_come_from_their_files() {
        let s = session_in("plasma", "[Desktop Entry]\nName=Plasma\nName[pl]=Plazma\nExec=/usr/bin/startplasma-wayland %u\nDesktopNames=KDE;\n[Other]\nName=x\n").unwrap();
        assert_eq!((s.name.as_str(), s.exec.as_str(), s.desktop.as_str()), ("Plasma", "/usr/bin/startplasma-wayland", "KDE"));
        assert!(session_in("x", "[Desktop Entry]\nName=X\nExec=x\nHidden=true\n").is_none());
        assert!(session_in("x", "[Desktop Entry]\nName=X\nExec=x\nTryExec=/no/such/thing\n").is_none());
    }

    #[test]
    fn the_layout_survives_and_nonsense_does_not() {
        let c = LoginConfig { spots: spots("clock 0.2 0.3 -15 1.12 stack; month 0.8 0.5 0 1; user 9 nan 0 1 off; evil 1 1 1 1"), message: "Hi; there".into(), ..Default::default() };
        assert_eq!(c.spots.len(), 4);
        assert_eq!((c.spots[2].x, c.spots[2].y, c.spots[2].show), (1.0, 0.485, false));
        let mut cfg = Config::default();
        cfg.login = c.clone();
        let path = std::env::temp_dir().join(format!("leafy-login-{}.conf", std::process::id()));
        cfg.save(&path).unwrap();
        assert_eq!(Config::load(&path).unwrap().login, c);
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn choices_are_kept_for_each_user() {
        let mut c = Choice { user: "ada".into(), lang: "pl".into(), sessions: vec![] };
        c.set_session("ada", "plasma");
        c.set_session("bob", "leafyui");
        c.set_session("ada", "leafyui");
        assert_eq!(Choice::parse(&c.text()), c);
        assert_eq!(c.session_of("ada"), Some("leafyui"));
    }

    #[test]
    fn nothing_that_runs_gets_into_the_look() {
        let mut c = Config::default();
        c.hot_command = "evil".into();
        c.wallpaper_image = "/home/x/secret.png".into();
        c.cursor_image = "/home/x/c.png".into();
        c.lock.media = "large".into();
        let text = look_of(&c).to_text();
        assert!(!text.contains("evil") && !text.contains("/home/x"));
    }

    /// greetd as its manual describes it.
    fn fake(steps: Vec<(&'static str, &'static str)>) -> (std::os::unix::net::UnixStream, std::thread::JoinHandle<()>) {
        let (a, mut b) = std::os::unix::net::UnixStream::pair().unwrap();
        let h = std::thread::spawn(move || {
            for (want, reply) in steps {
                let mut len = [0u8; 4];
                b.read_exact(&mut len).unwrap();
                let mut body = vec![0u8; u32::from_ne_bytes(len) as usize];
                b.read_exact(&mut body).unwrap();
                assert_eq!(String::from_utf8(body).unwrap(), want);
                b.write_all(&(reply.len() as u32).to_ne_bytes()).unwrap();
                b.write_all(reply.as_bytes()).unwrap();
            }
        });
        (a, h)
    }

    fn leafy() -> Session {
        Session { id: "leafyui".into(), name: "LeafyUI".into(), exec: "leafyui --tty".into(), desktop: "LeafyUI".into() }
    }

    #[test]
    fn a_password_and_a_code_log_in() {
        let (mut s, h) = fake(vec![
            (r#"{"type":"create_session","username":"ada"}"#, r#"{"type":"auth_message","auth_message_type":"secret","auth_message":"Password:"}"#),
            (r#"{"type":"post_auth_message_response","response":"p\"w"}"#, r#"{"type":"auth_message","auth_message_type":"info","auth_message":"One more"}"#),
            (r#"{"type":"post_auth_message_response","response":null}"#, r#"{"type":"auth_message","auth_message_type":"visible","auth_message":"Code:"}"#),
            (r#"{"type":"post_auth_message_response","response":"123"}"#, r#"{"type":"success"}"#),
            (r#"{"type":"start_session","cmd":["leafyui","--tty"],"env":["XDG_SESSION_TYPE=wayland","XDG_SESSION_DESKTOP=leafyui","XDG_CURRENT_DESKTOP=LeafyUI"]}"#, r#"{"type":"success"}"#),
        ]);
        let end = talk(&mut s, "ada", "p\"w".into(), &leafy(), &|_| {}, &|q| (q == "Code:").then(|| "123".into()));
        assert!(matches!(end, Answer::In));
        h.join().unwrap();
    }

    #[test]
    fn a_wrong_password_ends_the_attempt() {
        let (mut s, h) = fake(vec![
            (r#"{"type":"create_session","username":"ada"}"#, r#"{"type":"auth_message","auth_message_type":"secret","auth_message":"Password:"}"#),
            (r#"{"type":"post_auth_message_response","response":"no"}"#, r#"{"type":"error","error_type":"auth_error","description":"x"}"#),
            (r#"{"type":"cancel_session"}"#, r#"{"type":"success"}"#),
        ]);
        assert!(matches!(talk(&mut s, "ada", "no".into(), &leafy(), &|_| {}, &|_| None), Answer::Wrong));
        h.join().unwrap();
    }

    #[test]
    fn the_look_is_copied_once_and_readable() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("leafy-login-sync-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("to")).unwrap();
        let wall = dir.join("w.png");
        std::fs::write(&wall, b"picture").unwrap();
        let mut c = Config::default();
        c.wallpaper_image = wall.to_string_lossy().into_owned();
        sync_to(&dir.join("to"), &c, &dir.join("no-face.png"));
        assert_eq!(std::fs::read(dir.join("to/wallpaper")).unwrap(), b"picture");
        assert_eq!(std::fs::metadata(dir.join("to/look.conf")).unwrap().permissions().mode() & 0o777, 0o644);
        assert!(!std::fs::read_to_string(dir.join("to/look.conf")).unwrap().contains("w.png"));
        assert!(!dir.join("to/face.png").exists());
        let _ = std::fs::remove_dir_all(dir);
    }
}
