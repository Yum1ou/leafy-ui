//! The Sandbox: a whole LeafyUI desktop in a window, for trying programs one
//! does not trust. It sees none of the user's files and forgets everything
//! when it is closed. The walls are in `jail.rs`.

use crate::app::{App, Cx, Ev, Ui, BTN_LEFT};
use crate::jail::{self, Plan};
use crate::kit::{Browse, Browsed, Hits, Out, Scroll, Task};
use crate::ui::{self, glyph};
use crate::video::lines;
use leafy_core::i18n::t;
use leafy_core::layout::Rect;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Hit {
    Switch(usize),
    Add,
    Remove(usize),
    Go,
}

/// (icon, name, what it means)
const SWITCHES: [(char, &str, &str); 3] = [
    ('\u{e288}', "Internet", "To download and install; also reaches other devices in your network"),
    ('\u{e44a}', "Sound and microphone", "Programs inside can play and listen"),
    (glyph::FOLDER, "Shared folder", "Sandbox in your home folder: what is put there stays"),
];

pub struct Sandbox {
    on: [bool; 3],
    files: Vec<PathBuf>,
    browse: Option<Browse>,
    task: Option<Task>,
    /// What it said last, to explain a failure.
    said: String,
    note: String,
    hits: Hits<Hit>,
    scroll: Scroll,
}

fn shared() -> PathBuf {
    leafy_core::paths::home().join("Sandbox")
}

/// What changes in a sandbox lies here until it is closed (on the disk: whole
/// programs may be installed).
fn layers() -> PathBuf {
    leafy_core::paths::cache_dir().join("sandbox")
}

/// Remove a layer; the overlay leaves folders nobody may enter.
fn erase(layer: &Path) {
    fn open(dir: &Path) {
        let _ = std::fs::set_permissions(dir, std::os::unix::fs::PermissionsExt::from_mode(0o700));
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())) {
            open(&e.path());
        }
    }
    // (Always one of ours: the name is a process number.)
    if layer.starts_with(layers()) && std::fs::remove_dir_all(layer).is_err() {
        open(layer);
        let _ = std::fs::remove_dir_all(layer);
    }
}

/// Layers left by a power cut or a crash.
fn sweep() {
    for e in std::fs::read_dir(layers()).into_iter().flatten().flatten() {
        let alive = e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()).is_some_and(|p| Path::new(&format!("/proc/{p}")).exists());
        if !alive {
            erase(&e.path());
        }
    }
}

/// The command line of `leafy-app sandbox run`.
fn words(on: [bool; 3], files: &[PathBuf]) -> Vec<std::ffi::OsString> {
    let mut v: Vec<std::ffi::OsString> = ["sandbox", "run"].map(Into::into).to_vec();
    v.extend(["--network", "--sound", "--shared"].iter().zip(on).filter(|(_, on)| *on).map(|(n, _)| n.into()));
    v.push("--".into());
    v.extend(files.iter().map(|f| f.into()));
    v
}

fn own_config() -> leafy_core::config::Config {
    leafy_core::config::Config::load(&leafy_core::paths::config_file()).unwrap_or_default()
}

/// The look of the desktop outside, without what it does by itself.
fn config(wall: Option<&Path>) -> String {
    let mut c = own_config();
    let plain = leafy_core::config::Config::default();
    c.apps.clear();
    c.browser.clear();
    c.addons.clear();
    (c.auto, c.fetch, c.sounds, c.hot_command) = (plain.auto, plain.fetch, plain.sounds, plain.hot_command);
    c.update_check = false;
    c.theme.tablet_mode = false;
    // What is dropped on it has to be seen.
    c.theme.desktop_icons = true;
    c.wallpaper_image = wall.map(|w| format!("{}/{}", jail::HOME, jail::wallpaper_name(w))).unwrap_or_default();
    c.to_doc().to_string()
}

/// `leafy-app sandbox run [--network] [--sound] [--shared] -- FILE…`: the
/// sandbox itself, until its window is closed.
pub fn run(args: Vec<std::ffi::OsString>) -> std::io::Result<i32> {
    let cut = args.iter().position(|a| a == "--").unwrap_or(args.len());
    let has = |n: &str| args[..cut].iter().any(|a| a == n);
    let files: Vec<PathBuf> = args.iter().skip(cut + 1).filter_map(|f| std::fs::canonicalize(f).ok()).collect();
    let own = Some(own_config().wallpaper_image).filter(|w| !w.is_empty()).map(PathBuf::from);
    let wall = own.or_else(|| leafy_core::wallpaper::bundled());
    if has("--shared") {
        std::fs::create_dir_all(shared())?;
    }
    let config = config(wall.as_deref());
    let plan = Plan { network: has("--network"), sound: has("--sound"), shared: has("--shared").then(shared), wallpaper: wall, files };
    // A program put in alone starts by itself, else the files are shown.
    let first = match plan.files.as_slice() {
        [] => String::new(),
        [f] if jail::is_program(f) && f.is_file() => {
            let q = leafy_core::proc::quote(&format!("{}/Files/{}", jail::HOME, f.file_name().unwrap_or_default().to_string_lossy()));
            let ext = f.extension().unwrap_or_default().to_string_lossy().to_lowercase();
            if ext == "exe" || ext == "msi" { format!("wine start /unix {q}") } else { q }
        }
        _ => format!("leafy-app files {}/Files", jail::HOME),
    };
    // Only the desktop keeps the connections to the outside (numbers 3 and 4); a
    // message bus of its own, where there is one, for programs that want it.
    let script = r#"export DBUS_SESSION_BUS_ADDRESS="unix:path=$XDG_RUNTIME_DIR/bus"
(unset WAYLAND_SOCKET; exec dbus-daemon --session --nofork --nopidfile --address="$DBUS_SESSION_BUS_ADDRESS" 3>&- 4>&- >/dev/null 2>&1) &
[ -z "$1" ] || (exec 3>&- 4>&-; unset WAYLAND_SOCKET; export WAYLAND_DISPLAY=wayland-leafy-1; n=0
while [ ! -S "$XDG_RUNTIME_DIR/$WAYLAND_DISPLAY" ] && [ $n -lt 100 ]; do n=$((n+1)); sleep 0.1; done; sleep 1; cd Files; eval "$1") &
exec leafyui --nested"#;
    sweep();
    let layer = layers().join(std::process::id().to_string());
    std::fs::create_dir_all(&layer)?;
    // The work is a child's: this process outlives a request to stop, to
    // clear up after it.
    // SAFETY: no other thread exists yet.
    let worker = unsafe {
        libc::signal(libc::SIGTERM, libc::SIG_IGN);
        libc::fork()
    };
    if worker > 0 {
        let code = jail::wait(worker);
        erase(&layer);
        return Ok(code);
    }
    unsafe { libc::signal(libc::SIGTERM, libc::SIG_DFL) };
    let (ours, theirs) = std::os::unix::net::UnixStream::pair()?;
    let at = layer.clone();
    let theirs = std::os::fd::IntoRawFd::into_raw_fd(theirs);
    let code = jail::run(&plan, &config, &layer, theirs, &["sh", "-c", script, "sh", &first], move || crate::gate::serve(at, ours));
    std::process::exit(code.unwrap_or_else(|e| {
        eprintln!("leafy-app sandbox: {e}");
        125
    }))
}

impl Sandbox {
    pub fn new(files: Vec<PathBuf>) -> Sandbox {
        let note = if jail::allowed() { "" } else { t("This system does not let programs make a sandbox (user namespaces are switched off).") };
        Sandbox { on: [true, false, false], files, browse: None, task: None, said: String::new(), note: note.into(), hits: Hits::new(), scroll: Scroll::default() }
    }

    fn add(&mut self, f: PathBuf) {
        if !self.files.contains(&f) {
            self.files.push(f);
        }
    }

    fn act(&mut self, h: Hit) {
        match h {
            Hit::Switch(i) => self.on[i] = !self.on[i],
            Hit::Add => self.browse = Some(Browse::open("Choose a file", &leafy_core::paths::home().join("Downloads"), vec!["*"])),
            Hit::Remove(i) => {
                self.files.remove(i);
            }
            Hit::Go if self.task.is_some() => self.task = None,
            Hit::Go => {
                self.note.clear();
                let exe = std::env::current_exe().unwrap_or_else(|_| "leafy-app".into());
                match Task::start(Command::new(exe).args(words(self.on, &self.files))) {
                    Ok(task) => self.task = Some(task),
                    Err(e) => self.note = e.to_string(),
                }
            }
        }
    }
}

impl App for Sandbox {
    fn app_id(&self) -> &'static str {
        "leafy-sandbox"
    }
    fn title(&self) -> String {
        t("Sandbox").into()
    }
    fn size(&self) -> (u32, u32) {
        (520, 640)
    }
    fn takes_files(&self) -> bool {
        self.task.is_none()
    }

    fn paint(&mut self, ui: &mut Ui, area: Rect) {
        self.hits.clear();
        if let Some(b) = self.browse.as_mut() {
            return b.paint(ui, area);
        }
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        let pad = 16.0 * s;
        let foot = Rect::new(area.x + pad, area.bottom() - 66.0 * s, area.w - 2.0 * pad, 50.0 * s);
        let a = Rect::new(area.x + pad, area.y + pad, area.w - 2.0 * pad, foot.y - area.y - pad - 10.0 * s);
        let start = ui.scene.cmds.len();
        let mut y = a.y - self.scroll.at;
        y = lines(ui, t("A desktop in a window, for trying programs you do not trust. It cannot see your files, and closing it erases everything in it."), Rect::new(a.x + 4.0 * s, y, a.w - 8.0 * s, 100.0 * s), 14.0) + 14.0 * s;
        let busy = self.task.is_some();
        for (i, (icon, name, about)) in SWITCHES.iter().enumerate() {
            let r = Rect::new(a.x, y, a.w, 64.0 * s);
            let hov = ui.hover_mix(&format!("sw{i}"), r);
            ui::pane(ui.scene, ui.theme, r, ui::row_corners(i, SWITCHES.len(), 22.0 * s, 8.0 * s), ui.theme.card().mix(c.container_highest, if busy { 0.0 } else { hov }));
            ui::icon(ui, Rect::new(r.x + 10.0 * s, r.y, 40.0 * s, r.h), *icon, 20.0, c.primary);
            let max = r.w - 134.0 * s;
            let (name, about) = (ui::fit(ui, t(name), ui::BOLD, 14.0, max), ui::fit(ui, t(about), ui::REGULAR, 12.0, max));
            ui::label(ui, &name, ui::BOLD, 14.0, r.x + 58.0 * s, r.y + 23.0 * s, c.on_surface, a);
            ui::label(ui, &about, ui::REGULAR, 12.0, r.x + 58.0 * s, r.y + 43.0 * s, c.on_surface_variant, a);
            let k = ui.fx.spring(&format!("on{i}"), if self.on[i] { 1.0 } else { 0.0 });
            leafy_shell::settings::paint_switch(ui.scene, ui.theme, Rect::new(r.right() - 68.0 * s, r.y + 16.0 * s, 52.0 * s, 32.0 * s), k, s);
            if !busy {
                self.hits.add_in(r, a, Hit::Switch(i));
            }
            y += 67.0 * s;
        }
        y += 15.0 * s;
        ui::label(ui, t("Files to put inside (copies: yours stay as they are)"), ui::REGULAR, 12.0, a.x + 4.0 * s, y + 6.0 * s, c.on_surface_variant, a);
        y += 22.0 * s;
        let n = self.files.len() + 1;
        for i in 0..n {
            let r = Rect::new(a.x, y, a.w, 48.0 * s);
            let last = i + 1 == n;
            let hov = if last && !busy { ui.hover_mix("add", r) } else { 0.0 };
            ui::pane(ui.scene, ui.theme, r, ui::row_corners(i, n, 20.0 * s, 6.0 * s), ui.theme.card().mix(c.container_highest, hov));
            let icon = if last { glyph::PLUS } else { glyph::FILE };
            ui::icon(ui, Rect::new(r.x + 10.0 * s, r.y, 40.0 * s, r.h), icon, 18.0, c.primary);
            let name = if last { t("Add a file…").to_string() } else { self.files[i].file_name().unwrap_or_default().to_string_lossy().into_owned() };
            let name = ui::fit(ui, &name, ui::BOLD, 14.0, r.w - 116.0 * s);
            ui::label(ui, &name, ui::BOLD, 14.0, r.x + 58.0 * s, r.y + r.h * 0.5, c.on_surface, a);
            if busy {
                // It has them already.
            } else if last {
                self.hits.add_in(r, a, Hit::Add);
            } else {
                let bin = Rect::new(r.right() - 44.0 * s, r.y + 6.0 * s, 36.0 * s, 36.0 * s);
                ui::icon_button(ui, &format!("del{i}"), bin, glyph::X, false, true);
                self.hits.add_in(bin, a, Hit::Remove(i));
            }
            y += 51.0 * s;
        }
        if !self.note.is_empty() {
            y = lines(ui, &self.note, Rect::new(a.x + 4.0 * s, y + 10.0 * s, a.w - 8.0 * s, 100.0 * s), 13.0);
        }
        ui::clip_page(ui, start, a);
        self.scroll.fit(a, y + self.scroll.at - a.y);
        self.scroll.bar(ui);
        ui::pill_button(ui, "go", foot, Some(if busy { glyph::TRASH } else { glyph::PLAY }), t(if busy { "Close and erase" } else { "Start the sandbox" }), true);
        self.hits.add(foot, Hit::Go);
    }

    fn event(&mut self, cx: &mut Cx, _area: Rect, ev: &Ev) {
        if let Some(b) = self.browse.as_mut() {
            match b.event(cx, ev) {
                Browsed::Path(f) => {
                    self.browse = None;
                    self.add(f);
                }
                Browsed::Cancel => self.browse = None,
                Browsed::No => {}
            }
            return cx.redraw();
        }
        if self.scroll.event(cx, ev) {
            return;
        }
        match ev {
            Ev::Up { x, y, button: BTN_LEFT } if !self.scroll.dragged() => {
                if let Some(h) = self.hits.at(*x, *y) {
                    self.act(h);
                    cx.redraw();
                }
            }
            Ev::Drop { files, .. } => {
                files.iter().for_each(|f| self.add(f.clone()));
                cx.redraw();
            }
            // Hovering.
            _ => cx.redraw(),
        }
    }

    fn wakeup(&self) -> Option<Duration> {
        self.task.as_ref().map(|_| Duration::from_millis(400))
    }

    fn poll(&mut self) -> bool {
        while let Some(o) = self.task.as_mut().and_then(Task::next) {
            match o {
                Out::Line(l) => self.said = l,
                Out::End(code) => {
                    self.task = None;
                    self.note = if code == 0 { t("Closed. Nothing is left of it.").into() } else { format!("{}\n{}", t("It did not work"), self.said) };
                    return true;
                }
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_never_an_option() {
        let w = words([true, false, true], &[PathBuf::from("/a/--sound")]);
        assert_eq!(w, ["sandbox", "run", "--network", "--shared", "--", "/a/--sound"]);
    }

    #[test]
    fn nothing_of_the_outside_acts_inside() {
        let text = config(Some(Path::new("/home/me/My wall.jpg")));
        assert!(text.contains("/home/leafy/.wallpaper.jpg") && !text.contains("/home/me"));
    }
}
