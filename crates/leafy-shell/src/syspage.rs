//! Settings rows made from the system: networks, DNS, VPN and the firewall,
//! disks and printers, default apps and autostart, the locale, private data,
//! what this computer is. Each page's rows are read by a thread while the
//! page is open; what a row does runs on a thread too and the page is read
//! again when it ends (a failure is shown as the page's last row).

use leafy_core::proc::on_path as tool;
use leafy_core::services;
use crate::settings::{Choice, Section};
use leafy_core::i18n::t;
use leafy_core::json::{self, J};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// What a row runs. Text that was asked for is in `$LEAFY_ASK` (never on a
/// command line, where other users could read it).
#[derive(Clone, Debug, PartialEq)]
pub enum Do {
    Sh(String),
    Autostart(String, bool),
    AddAutostart(String),
    /// A new password, asked for twice.
    Password,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Act {
    None,
    Run(Do),
    Toggle(Do, Do),
    Pick(Vec<(String, Do, bool)>),
    Ask { hint: &'static str, secret: bool, run: Do },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub label: String,
    pub value: String,
    pub on: bool,
    pub act: Act,
}

struct Page {
    section: Section,
    items: Vec<Item>,
    read: Option<Instant>,
    busy: bool,
    error: Option<String>,
    /// The language its labels are in.
    lang: leafy_core::i18n::Lang,
}

static PAGES: Mutex<Vec<Page>> = Mutex::new(Vec::new());

/// A list or a question about a row is open: rows are named by their place,
/// so they must not move until it is answered.
static HELD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn hold(on: bool) {
    HELD.store(on, std::sync::atomic::Ordering::Relaxed);
}

fn held() -> bool {
    HELD.load(std::sync::atomic::Ordering::Relaxed)
}

/// How long a page's rows stay fresh while it is open.
fn fresh(section: Section) -> Duration {
    match section {
        Section::Network => Duration::from_secs(6),
        _ => Duration::from_secs(30),
    }
}

pub fn has(section: Section) -> bool {
    matches!(section, Section::Network | Section::Power | Section::Apps | Section::Language | Section::Login | Section::Privacy | Section::About)
}

fn with<T>(section: Section, f: impl FnOnce(&mut Page) -> T) -> Option<T> {
    let mut pages = PAGES.lock().ok()?;
    if !pages.iter().any(|p| p.section == section) {
        pages.push(Page { section, items: Vec::new(), read: None, busy: false, error: None, lang: Default::default() });
    }
    pages.iter_mut().find(|p| p.section == section).map(f)
}

/// The page is on screen: read it when it is due.
pub fn touch(section: Section) {
    if cfg!(test) || !has(section) || held() {
        return;
    }
    let due = with(section, |p| {
        let due = !p.busy && (p.read.is_none_or(|r| r.elapsed() > fresh(section)) || p.lang != leafy_core::i18n::current());
        p.busy |= due;
        due
    });
    if due == Some(true) {
        std::thread::spawn(move || read(section));
    }
}

fn read(section: Section) {
    let lang = leafy_core::i18n::current();
    let items = match section {
        Section::Network => network(),
        Section::Power => power(),
        Section::Apps => apps(),
        Section::Language => language(),
        Section::Login => privacy(),
        Section::Privacy => login(),
        Section::About => about(),
        _ => Vec::new(),
    };
    let changed = with(section, |p| {
        if held() && p.read.is_some() {
            p.busy = false;
            return false;
        }
        let changed = p.items != items || p.read.is_none();
        (p.items, p.read, p.busy, p.lang) = (items, Some(Instant::now()), false, lang);
        changed
    });
    if changed == Some(true) {
        crate::sysstate::bump();
    }
}

pub fn items(section: Section) -> Vec<Item> {
    with(section, |p| {
        let mut v = p.items.clone();
        if let Some(e) = &p.error {
            v.push(Item { label: t("It did not work").into(), value: e.clone(), on: false, act: Act::None });
        }
        v
    })
    .unwrap_or_default()
}

pub fn item(section: Section, i: u8) -> Option<Item> {
    items(section).into_iter().nth(i as usize)
}

pub fn busy() -> bool {
    PAGES.lock().is_ok_and(|p| p.iter().any(|p| p.busy))
}

/// Run what a row does; `text` answers its question.
pub fn run(section: Section, act: Do, text: Option<String>) {
    if cfg!(test) {
        return;
    }
    with(section, |p| (p.busy, p.error) = (true, None));
    std::thread::spawn(move || {
        let done = match act {
            Do::Autostart(id, on) => leafy_core::autostart::set(&id, on).map_err(|e| e.to_string()),
            Do::AddAutostart(path) => leafy_core::autostart::add(Path::new(&path)).map_err(|e| e.to_string()),
            Do::Password => new_password(text.unwrap_or_default()),
            Do::Sh(line) => {
                let mut c = Command::new("sh");
                c.arg("-c").arg(line).env("LEAFY_ASK", text.unwrap_or_default()).stdin(std::process::Stdio::null());
                match c.output() {
                    Ok(o) if o.status.success() => Ok(()),
                    Ok(o) => {
                        let all = format!("{}\n{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
                        Err(all.lines().map(str::trim).rfind(|l| !l.is_empty()).unwrap_or("?").to_string())
                    }
                    Err(e) => Err(e.to_string()),
                }
            }
        };
        with(section, |p| p.error = done.err());
        read(section);
        crate::sysstate::bump();
    });
}

/// Flip or run row `i` (Enter, a click).
pub fn activate(section: Section, i: u8) {
    if let Some(item) = item(section, i) {
        match item.act {
            Act::Run(d) => run(section, d, None),
            Act::Toggle(on, off) => {
                // The switch moves at once.
                with(section, |p| {
                    if let Some(x) = p.items.get_mut(i as usize) {
                        x.on = !item.on;
                    }
                });
                run(section, if item.on { off } else { on }, None);
            }
            _ => {}
        }
    }
}

pub fn choices(section: Section, i: u8) -> Vec<Choice> {
    match item(section, i).map(|x| x.act) {
        Some(Act::Pick(list)) => list.into_iter().enumerate().map(|(n, (label, _, on))| Choice { label, id: n.to_string(), find: String::new(), on, dots: Vec::new() }).collect(),
        _ => Vec::new(),
    }
}

pub fn choose(section: Section, i: u8, choice: &Choice) {
    if let Some(Act::Pick(list)) = item(section, i).map(|x| x.act) {
        if let Some((_, d, _)) = choice.id.parse::<usize>().ok().and_then(|n| list.into_iter().nth(n)) {
            run(section, d, None);
        }
    }
}

/// The new password typed once, waiting for the second time.
static TYPED: Mutex<Option<(String, Instant)>> = Mutex::new(None);

fn half_typed() -> bool {
    TYPED.lock().is_ok_and(|t| t.as_ref().is_some_and(|t| t.1.elapsed() < Duration::from_secs(120)))
}

/// First time: remember it. Second time: the same, so set it, through
/// polkit; it goes to `chpasswd` on its standard input.
fn new_password(mut text: String) -> Result<(), String> {
    let before = TYPED.lock().ok().and_then(|mut t| t.take()).filter(|t| t.1.elapsed() < Duration::from_secs(120));
    let Some((mut first, _)) = before else {
        if text.is_empty() {
            return Err(t("Empty").into());
        }
        if let Ok(mut t) = TYPED.lock() {
            *t = Some((text, Instant::now()));
        }
        return Ok(());
    };
    let same = first == text;
    crate::lock::wipe(&mut first);
    if !same {
        crate::lock::wipe(&mut text);
        return Err(t("The passwords differ, start again").into());
    }
    let mut line = format!("{}:{text}\n", crate::lock::current_username());
    crate::lock::wipe(&mut text);
    let mut child = Command::new("pkexec").arg("chpasswd").stdin(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn().map_err(|e| e.to_string())?;
    if let Some(mut i) = child.stdin.take() {
        use std::io::Write;
        let _ = i.write_all(line.as_bytes());
    }
    crate::lock::wipe(&mut line);
    let out = child.wait_with_output().map_err(|e| e.to_string())?;
    if out.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&out.stderr).lines().last().unwrap_or("?").to_string()) }
}

// ------------------------------------------------------------------ helpers

fn capture(args: &[&str]) -> Option<String> {
    let mut c = Command::new(args[0]);
    c.args(&args[1..]).env("LC_ALL", "C");
    leafy_core::proc::run_capture(&mut c, Duration::from_secs(6))
}

fn q(s: &str) -> String {
    leafy_core::proc::quote(s)
}

fn sh(s: impl Into<String>) -> Do {
    Do::Sh(s.into())
}

fn info(label: &str, value: impl Into<String>) -> Item {
    Item { label: t(label).into(), value: value.into(), on: false, act: Act::None }
}


pub fn size(bytes: u64) -> String {
    let (mut v, mut u) = (bytes as f64, 0);
    while v >= 1000.0 && u < 4 {
        v /= 1000.0;
        u += 1;
    }
    let s = if u == 0 || v >= 100.0 { format!("{v:.0}") } else { format!("{v:.1}") };
    format!("{} {}", if leafy_core::i18n::current() != leafy_core::i18n::Lang::En { s.replace('.', ",") } else { s }, ["B", "kB", "MB", "GB", "TB"][u])
}

// ------------------------------------------------------------------ network

/// A line of `nmcli -t`: fields split at `:`, `\:` is a colon.
fn fields(line: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut it = line.chars();
    while let Some(c) = it.next() {
        match c {
            '\\' => out.last_mut().unwrap().extend(it.next()),
            ':' => out.push(String::new()),
            c => out.last_mut().unwrap().push(c),
        }
    }
    out
}

/// Networks by name: the strongest of each, the one in use first.
fn wifi_list(text: &str) -> Vec<(bool, String, u32, bool)> {
    let mut out: Vec<(bool, String, u32, bool)> = Vec::new();
    for f in text.lines().map(fields).filter(|f| f.len() >= 4 && !f[1].is_empty()) {
        let (used, signal, locked) = (f[0] == "*", f[2].parse().unwrap_or(0), !f[3].is_empty() && f[3] != "--");
        match out.iter_mut().find(|n| n.1 == f[1]) {
            Some(n) => (n.0, n.2) = (n.0 || used, n.2.max(signal)),
            None => out.push((used, f[1].clone(), signal, locked)),
        }
    }
    out.sort_by_key(|n| (!n.0, std::cmp::Reverse(n.2)));
    out
}

const DNS: [(&str, &str, &str); 5] = [
    ("From the network", "", ""),
    ("Cloudflare", "1.1.1.1 1.0.0.1", "2606:4700:4700::1111 2606:4700:4700::1001"),
    ("Google", "8.8.8.8 8.8.4.4", "2001:4860:4860::8888 2001:4860:4860::8844"),
    ("Quad9", "9.9.9.9 149.112.112.112", "2620:fe::fe 2620:fe::9"),
    ("AdGuard", "94.140.14.14 94.140.15.15", "2a10:50c0::ad1:ff 2a10:50c0::ad2:ff"),
];

fn network() -> Vec<Item> {
    let mut v = Vec::new();
    if !tool("nmcli") {
        return vec![info("NetworkManager", t("Not installed"))];
    }
    let radio = capture(&["nmcli", "radio", "wifi"]).is_some_and(|r| r.trim() == "enabled");
    v.push(Item { label: "Wi-Fi".into(), value: String::new(), on: radio, act: Act::Toggle(sh("nmcli radio wifi on"), sh("nmcli radio wifi off")) });
    let saved: Vec<Vec<String>> = capture(&["nmcli", "-t", "-f", "NAME,TYPE,DEVICE", "connection", "show"]).unwrap_or_default().lines().map(fields).filter(|f| f.len() >= 3).collect();
    if radio {
        let list = wifi_list(&capture(&["nmcli", "-t", "-f", "IN-USE,SSID,SIGNAL,SECURITY", "device", "wifi", "list"]).unwrap_or_default());
        for (used, name, signal, locked) in list.into_iter().take(12) {
            let known = saved.iter().any(|f| f[0] == name && f[1].contains("wireless"));
            let state = if used { t("Connected") } else if known { t("Saved") } else if locked { t("Password needed") } else { t("Open network") };
            let id = q(&name);
            let forget = (t("Forget").to_string(), sh(format!("nmcli connection delete id {id}")), false);
            let act = if used {
                Act::Pick(vec![(t("Disconnect").into(), sh(format!("nmcli connection down id {id}")), false), forget])
            } else if known {
                Act::Pick(vec![(t("Connect").into(), sh(format!("nmcli connection up id {id}")), false), forget])
            } else if locked {
                // The password goes in through standard input.
                Act::Ask { hint: "Password", secret: true, run: sh(format!("printf '%s\\n' \"$LEAFY_ASK\" | nmcli --ask device wifi connect {id}")) }
            } else {
                Act::Run(sh(format!("nmcli device wifi connect {id}")))
            };
            v.push(Item { label: name, value: format!("{state} · {signal}%"), on: used, act });
        }
        v.push(Item { label: t("Search for networks").into(), value: t("Refresh ›").into(), on: false, act: Act::Run(sh("nmcli device wifi rescan; sleep 3")) });
    }
    if tool("bluetoothctl") {
        let on = capture(&["bluetoothctl", "show"]).unwrap_or_default().contains("Powered: yes");
        v.push(Item { label: "Bluetooth".into(), value: String::new(), on, act: Act::Toggle(sh("rfkill unblock bluetooth; bluetoothctl power on"), sh("bluetoothctl power off")) });
        if on {
            let names = |what: &str| -> Vec<(String, String)> {
                let text = capture(&["bluetoothctl", "devices", what]).unwrap_or_default();
                text.lines().filter_map(|l| l.strip_prefix("Device ")?.split_once(' ')).map(|(a, b)| (a.to_string(), b.to_string())).collect()
            };
            let linked = names("Connected");
            for (mac, name) in names("Paired") {
                let on = linked.iter().any(|d| d.0 == mac);
                let (verb, cmd) = if on { ("Disconnect", "disconnect") } else { ("Connect", "connect") };
                v.push(Item {
                    label: name,
                    value: t(if on { "Connected" } else { "Saved" }).into(),
                    on,
                    act: Act::Pick(vec![(t(verb).into(), sh(format!("bluetoothctl {cmd} {mac}")), false), (t("Forget").into(), sh(format!("bluetoothctl remove {mac}")), false)]),
                });
            }
        }
    }
    // DNS of the connection the internet comes through.
    if let Some(con) = saved.iter().find(|f| !f[2].is_empty() && (f[1].contains("wireless") || f[1].contains("ethernet"))) {
        let name = q(&con[0]);
        let get = |k: &str| capture(&["nmcli", "-g", k, "connection", "show", &con[0]]).unwrap_or_default().trim().replace([',', '|'], " ");
        let now = get("ipv4.dns").split_whitespace().collect::<Vec<_>>().join(" ");
        let set = |v4: &str, v6: &str| {
            let own = if v4.is_empty() { "no" } else { "yes" };
            sh(format!(
                "nmcli connection modify {name} ipv4.ignore-auto-dns {own} ipv4.dns '{v4}' ipv6.ignore-auto-dns {} ipv6.dns '{v6}' && nmcli connection up {name}",
                if v6.is_empty() { "no" } else { "yes" }
            ))
        };
        let list = DNS.iter().map(|(n, v4, v6)| (t(n).to_string(), set(v4, v6), *v4 == now)).collect();
        let value = DNS.iter().find(|d| d.1 == now).map_or(now.clone(), |d| t(d.0).to_string());
        v.push(Item { label: "DNS".into(), value, on: false, act: Act::Pick(list) });
        v.push(Item {
            label: t("Own DNS server").into(),
            value: t("Type ›").into(),
            on: false,
            act: Act::Ask { hint: "Addresses, e.g. 1.1.1.1 9.9.9.9", secret: false, run: sh(format!("nmcli connection modify {name} ipv4.ignore-auto-dns yes ipv4.dns \"$LEAFY_ASK\" && nmcli connection up {name}")) },
        });
    }
    for f in saved.iter().filter(|f| f[1] == "vpn" || f[1] == "wireguard") {
        let id = q(&f[0]);
        v.push(Item { label: format!("VPN · {}", f[0]), value: String::new(), on: !f[2].is_empty(), act: Act::Toggle(sh(format!("nmcli connection up id {id}")), sh(format!("nmcli connection down id {id}"))) });
    }
    v.push(Item {
        label: t("Add a VPN from a file").into(),
        value: t("Type ›").into(),
        on: false,
        act: Act::Ask {
            hint: "Path of a .conf (WireGuard) or .ovpn file",
            secret: false,
            run: sh("f=$LEAFY_ASK; case $f in '~/'*) f=$HOME/${f#??};; esac; case $f in *.ovpn) k=openvpn;; *) k=wireguard;; esac; nmcli connection import type $k file \"$f\""),
        },
    });
    if tool("ufw") {
        let init = services::init();
        let start = |on| init.and_then(|i| Some(i.switch(i.find(&["ufw.service", "ufw"])?, on, true))).unwrap_or_else(|| "true".into());
        let on = std::fs::read_to_string("/etc/ufw/ufw.conf").is_ok_and(|t| t.lines().any(|l| l.trim() == "ENABLED=yes"));
        v.push(Item {
            label: t("Firewall").into(),
            value: String::new(),
            on,
            act: Act::Toggle(
                sh(format!("pkexec sh -c {}", q(&format!("ufw default deny incoming; ufw default allow outgoing; ufw --force enable; {}", start(true))))),
                sh(format!("pkexec sh -c {}", q(&format!("ufw --force disable; {}", start(false))))),
            ),
        });
    }
    v
}

// -------------------------------------------------------------------- power

fn power() -> Vec<Item> {
    let mut v = Vec::new();
    let disks = capture(&["findmnt", "-J", "-b", "--real", "-o", "SOURCE,TARGET,USED,SIZE,FSTYPE"]).and_then(|t| json::parse(&t));
    let mut seen: Vec<String> = Vec::new();
    fn walk(j: &J, out: &mut Vec<J>) {
        for f in j.arr().into_iter().flatten() {
            out.push(f.clone());
            if let Some(c) = f.get("children") {
                walk(c, out);
            }
        }
    }
    let mut all = Vec::new();
    if let Some(f) = disks.as_ref().and_then(|d| d.get("filesystems")) {
        walk(f, &mut all);
    }
    for d in all {
        let s = |k: &str| d.get(k).and_then(J::str).unwrap_or("").to_string();
        let n = |k: &str| d.get(k).and_then(J::num).unwrap_or(0.0) as u64;
        // One row per device: subvolumes and bind mounts repeat it.
        let src = s("source").split('[').next().unwrap_or("").to_string();
        if !src.starts_with("/dev/") || seen.contains(&src) || n("size") == 0 {
            continue;
        }
        seen.push(src.clone());
        let place = s("target");
        let name = if place == "/" { t("System disk").to_string() } else { place.rsplit('/').next().unwrap_or(&place).to_string() };
        let value = format!("{} {} {}", size(n("used")), t("of"), size(n("size")));
        v.push(Item { label: format!("{name} ({})", s("fstype")), value, on: false, act: Act::None });
    }
    if tool("lpstat") {
        let default = capture(&["lpstat", "-d"]).and_then(|t| Some(t.split_once(": ")?.1.trim().to_string())).unwrap_or_default();
        let names: Vec<String> = capture(&["lpstat", "-e"]).unwrap_or_default().lines().map(str::to_string).filter(|l| !l.is_empty()).collect();
        if !names.is_empty() {
            let list = names.iter().map(|n| (n.clone(), sh(format!("lpoptions -d {}", q(n))), *n == default)).collect();
            v.push(Item { label: t("Default printer").into(), value: if default.is_empty() { "—".into() } else { default }, on: false, act: Act::Pick(list) });
        }
        v.push(Item { label: t("Printers").into(), value: t("Open ›").into(), on: false, act: Act::Run(sh("xdg-open http://localhost:631/printers")) });
    }
    v
}

// --------------------------------------------------------------------- apps

/// What the default apps are for: a name and its types, the first decides.
const ROLES: [(&str, &[&str]); 9] = [
    ("Web browser", &["x-scheme-handler/https", "x-scheme-handler/http", "text/html"]),
    ("Mail", &["x-scheme-handler/mailto"]),
    ("Folders", &["inode/directory"]),
    ("Pictures", &["image/png", "image/jpeg", "image/webp", "image/gif", "image/bmp", "image/avif"]),
    ("Films", &["video/mp4", "video/x-matroska", "video/webm", "video/quicktime", "video/x-msvideo"]),
    ("Music", &["audio/mpeg", "audio/flac", "audio/ogg", "audio/x-wav", "audio/mp4"]),
    ("Documents (PDF)", &["application/pdf"]),
    ("Text files", &["text/plain", "text/markdown"]),
    ("Archives", &["application/zip", "application/x-tar", "application/x-compressed-tar", "application/x-7z-compressed"]),
];

fn data_dirs() -> Vec<PathBuf> {
    let home = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()).map_or_else(|| leafy_core::paths::home().join(".local/share"), PathBuf::from);
    let rest = std::env::var("XDG_DATA_DIRS").ok().filter(|v| !v.is_empty()).unwrap_or("/usr/local/share:/usr/share".into());
    std::iter::once(home).chain(rest.split(':').map(PathBuf::from)).collect()
}

struct App {
    id: String,
    name: String,
    types: Vec<String>,
    hidden: bool,
    path: PathBuf,
}

fn app_of(id: String, text: &str, path: PathBuf, lang: &str) -> Option<App> {
    let main = text.split_once("[Desktop Entry]")?.1.split("\n[").next()?;
    let get = |k: &str| main.lines().find_map(|l| l.split_once('=').filter(|x| x.0.trim() == k).map(|x| x.1.trim().to_string()));
    if get("Hidden").as_deref() == Some("true") {
        return None;
    }
    Some(App {
        id,
        name: get(&format!("Name[{lang}]")).or_else(|| get("Name"))?,
        types: get("MimeType").unwrap_or_default().split(';').filter(|t| !t.is_empty()).map(str::to_string).collect(),
        hidden: get("NoDisplay").as_deref() == Some("true"),
        path,
    })
}

fn all_apps() -> Vec<App> {
    let mut out: Vec<App> = Vec::new();
    for dir in data_dirs() {
        for e in std::fs::read_dir(dir.join("applications")).into_iter().flatten().flatten() {
            let id = e.file_name().to_string_lossy().into_owned();
            if id.ends_with(".desktop") && !out.iter().any(|a| a.id == id) {
                let text = std::fs::read_to_string(e.path()).unwrap_or_default();
                out.extend(app_of(id, &text, e.path(), leafy_core::i18n::current().code()));
            }
        }
    }
    out.sort_by_key(|a| a.name.to_lowercase());
    out
}

/// The app a type opens with, by the lists' order of precedence.
fn default_for(lists: &[String], mime: &str, apps: &[App]) -> Option<String> {
    lists.iter().find_map(|text| {
        let part = text.split_once("[Default Applications]")?.1.split("\n[").next()?;
        let line = part.lines().find_map(|l| l.split_once('=').filter(|x| x.0.trim() == mime))?;
        line.1.split(';').map(str::trim).find(|id| apps.iter().any(|a| a.id == *id)).map(str::to_string)
    })
}

/// The lists of default apps, the first decides.
fn mime_lists() -> Vec<String> {
    let config = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()).map_or_else(|| leafy_core::paths::home().join(".config"), PathBuf::from);
    let mut files = vec![config.clone(), PathBuf::from("/etc/xdg")];
    files.extend(data_dirs().into_iter().map(|d| d.join("applications")));
    files.iter().flat_map(|d| [d.join("leafyui-mimeapps.list"), d.join("mimeapps.list")]).filter_map(|p| std::fs::read_to_string(p).ok()).collect()
}

/// The command of the default browser, without the place for an address.
pub fn default_browser() -> Option<String> {
    let list = all_apps();
    let id = default_for(&mime_lists(), "x-scheme-handler/https", &list)?;
    let text = std::fs::read_to_string(&list.iter().find(|a| a.id == id)?.path).ok()?;
    let exec = text.split_once("[Desktop Entry]")?.1.lines().find_map(|l| l.strip_prefix("Exec="))?;
    Some(exec.split_whitespace().filter(|w| !w.starts_with('%') && !w.starts_with("@@")).collect::<Vec<_>>().join(" "))
}

fn apps() -> Vec<Item> {
    let list = all_apps();
    let lists = mime_lists();
    let mut v = Vec::new();
    for (role, types) in ROLES {
        let now = default_for(&lists, types[0], &list);
        let fits: Vec<&App> = list.iter().filter(|a| a.types.iter().any(|m| m == types[0])).collect();
        if fits.is_empty() {
            continue;
        }
        let name = |id: &str| list.iter().find(|a| a.id == id).map_or(id.to_string(), |a| a.name.clone());
        let pick = fits
            .iter()
            .map(|a| {
                // Only the types it says it opens.
                let its: Vec<&str> = types.iter().copied().filter(|m| a.types.iter().any(|x| x == m)).collect();
                (a.name.clone(), sh(format!("xdg-mime default {} {}", q(&a.id), its.join(" "))), Some(&a.id) == now.as_ref())
            })
            .collect();
        v.push(Item { label: t(role).into(), value: now.as_deref().map_or(t("Not chosen").into(), name), on: false, act: Act::Pick(pick) });
    }
    let started = leafy_core::autostart::entries();
    let add = list
        .iter()
        .filter(|a| !a.hidden && !started.iter().any(|e| e.id == a.id && e.on))
        .map(|a| (a.name.clone(), Do::AddAutostart(a.path.to_string_lossy().into_owned()), false))
        .collect();
    v.push(Item { label: t("Start an app with the session").into(), value: t("Add ›").into(), on: false, act: Act::Pick(add) });
    for e in started {
        v.push(Item { label: format!("{}: {}", t("Autostart"), e.name), value: String::new(), on: e.on, act: Act::Toggle(Do::Autostart(e.id.clone(), true), Do::Autostart(e.id, false)) });
    }
    v
}

// ----------------------------------------------------------------- language

fn language() -> Vec<Item> {
    let now = capture(&["localectl", "status"]).and_then(|t| Some(t.lines().find_map(|l| l.split_once("LANG="))?.1.trim().to_string())).unwrap_or_default();
    let list: Vec<(String, Do, bool)> = capture(&["localectl", "list-locales"])
        .unwrap_or_default()
        .lines()
        .map(|l| (l.to_string(), sh(format!("localectl set-locale LANG={}", q(l))), l == now))
        .collect();
    if list.is_empty() {
        return Vec::new();
    }
    vec![Item { label: t("System language (after logging in again)").into(), value: now, on: false, act: Act::Pick(list) }]
}

// ------------------------------------------------------------------ privacy

fn weight(p: &Path) -> u64 {
    match std::fs::symlink_metadata(p) {
        Ok(m) if m.is_dir() => std::fs::read_dir(p).into_iter().flatten().flatten().map(|e| weight(&e.path())).sum(),
        Ok(m) => m.len(),
        Err(_) => 0,
    }
}

fn privacy() -> Vec<Item> {
    let home = leafy_core::paths::home();
    let cache = std::env::var_os("XDG_CACHE_HOME").filter(|v| !v.is_empty()).map_or_else(|| home.join(".cache"), PathBuf::from);
    let data = data_dirs().remove(0);
    let clear = |label: &str, dirs: &[PathBuf]| {
        let n: u64 = dirs.iter().map(|d| weight(d)).sum();
        // The folders stay, what is in them goes.
        let cmd: Vec<String> = dirs
            .iter()
            .map(|d| {
                let p = q(&d.to_string_lossy());
                format!("if [ -d {p} ]; then find {p} -mindepth 1 -delete; else rm -f -- {p}; fi")
            })
            .collect();
        let value = if n == 0 { t("Empty").to_string() } else { format!("{} · {}", size(n), t("Clear ›")) };
        Item { label: t(label).into(), value, on: false, act: if n == 0 { Act::None } else { Act::Run(sh(cmd.join("; "))) } }
    };
    let face = q(&crate::lock::face_file().to_string_lossy());
    vec![
        Item {
            label: t(if half_typed() { "Repeat the new password" } else { "Change the password" }).into(),
            value: t("Type ›").into(),
            on: false,
            act: Act::Ask { hint: "New password", secret: true, run: Do::Password },
        },
        Item {
            label: t("Your picture").into(),
            value: t("Type ›").into(),
            on: false,
            act: Act::Ask {
                hint: "Path of a picture",
                secret: false,
                run: sh(format!("f=$LEAFY_ASK; case $f in '~/'*) f=$HOME/${{f#??}};; esac; mkdir -p \"$(dirname {face})\" && ffmpeg -v error -y -i \"$f\" -frames:v 1 -vf \"crop='min(iw,ih)':'min(iw,ih)',scale=256:256\" -pix_fmt rgba -f image2 -c:v png {face}")),
            },
        },
        clear("Recently used files", &[data.join("recently-used.xbel"), data.join("RecentDocuments")]),
        clear("File thumbnails", &[cache.join("thumbnails")]),
        clear("Gallery thumbnails", &[cache.join("leafyui/gallery-2")]),
    ]
}

/// Leafy Login: putting it in, using it, taking it away.
fn login() -> Vec<Item> {
    use leafy_core::login::{self, LIB, SCRIPT};
    let (installed, used) = login::state();
    let root = |what: &str| sh(format!("pkexec sh -c {} leafy-login {what}", q(SCRIPT)));
    let me = q(&crate::lock::current_username());
    let run = |label: &str, value: &str, what: Do| Item { label: t(label).into(), value: t(value).into(), on: false, act: Act::Run(what) };
    let bin = login::binary();
    let mut v = Vec::new();
    let Some(bin) = bin else {
        return vec![info("Login screen", t("Install LeafyUI first"))];
    };
    let path = q(&bin.to_string_lossy());
    if !installed {
        v.push(run("Install Leafy Login", "Install ›", root(&format!("install {me} {path}"))));
        return v;
    }
    v.push(Item {
        label: t("Leafy Login instead of the present login screen").into(),
        value: String::new(),
        on: used,
        act: Act::Toggle(root("enable"), root("disable")),
    });
    let size = |p: &Path| std::fs::metadata(p).map(|m| m.len()).ok();
    if size(&bin) != size(&Path::new(LIB).join("leafyui")) {
        v.push(run("The login screen has another version of LeafyUI", "Update ›", root(&format!("refresh {path}"))));
    }
    if !login::user_dir(&crate::lock::current_username()).is_dir() {
        v.push(run("Your look on the login screen", "Add ›", root(&format!("install {me} {path}"))));
    }
    v.push(run("Take Leafy Login off this computer", "Remove ›", root("remove")));
    v
}

/// Services worth a switch, when they are installed.
/// (What systemd, OpenRC and runit call each.)
const SERVICES: &[(&[&str], &str)] = &[
    (&["bluetooth.service", "bluetoothd", "bluetooth"], "Bluetooth"),
    (&["cups.socket", "cupsd"], "Printing"),
    (&["sshd.service", "ssh.service", "sshd"], "Remote login (SSH)"),
    (&["avahi-daemon.service", "avahi-daemon"], "Finding devices in the network"),
    (&["docker.service", "docker"], "Docker"),
    (&["tailscaled.service", "tailscaled", "tailscale"], "Tailscale"),
    (&["libvirtd.service", "libvirtd"], "Virtual machines (libvirt)"),
];

/// Looking after the system without a terminal.
fn upkeep(v: &mut Vec<Item>) {
    if let Some(init) = services::init() {
        for (names, name) in SERVICES {
            let Some(unit) = init.find(names) else { continue };
            v.push(Item { label: format!("{}: {}", t("Service"), t(name)), value: String::new(), on: init.on(unit), act: Act::Toggle(sh(init.switch(unit, true, false)), sh(init.switch(unit, false, false))) });
        }
    }
    if tool("systemctl") {
        let failed: Vec<String> = capture(&["systemctl", "--failed", "--plain", "--no-legend"]).unwrap_or_default().lines().filter_map(|l| l.split_whitespace().next().map(str::to_string)).collect();
        if !failed.is_empty() {
            let list = failed.iter().map(|u| (format!("{} {u}", t("Start again:")), sh(format!("systemctl restart -- {}", q(u))), false)).collect();
            v.push(Item { label: t("Services that failed").into(), value: failed.len().to_string(), on: false, act: Act::Pick(list) });
        }
    }
    if let Some(pkgs) = leafy_core::pkgs::kind() {
        let line = |cmd: Vec<String>| sh(cmd.iter().map(|w| q(w)).collect::<Vec<_>>().join(" "));
        let (dir, clean) = pkgs.downloads();
        if Path::new(dir).is_dir() {
            v.push(Item { label: t("Downloaded packages").into(), value: format!("{} · {}", size(weight(Path::new(dir))), t("Clear ›")), on: false, act: Act::Run(line(clean)) });
        }
        let orphans = pkgs.orphans();
        if !orphans.is_empty() {
            // The list says what would go; choosing it is the consent.
            let shown = if orphans.len() > 4 { format!("{}… (+{})", orphans[..4].join(", "), orphans.len() - 4) } else { orphans.join(", ") };
            let names: Vec<&str> = orphans.iter().map(String::as_str).collect();
            v.push(Item { label: t("Packages nothing needs").into(), value: orphans.len().to_string(), on: false, act: Act::Pick(vec![(format!("{} {shown}", t("Remove:")), line(pkgs.remove(&names)), false)]) });
        }
        if Path::new("/var/lib/pacman/db.lck").exists() && capture(&["pgrep", "-x", "pacman"]).is_none_or(|o| o.trim().is_empty()) {
            v.push(Item { label: t("An update was cut off and blocks the next ones").into(), value: t("Repair ›").into(), on: false, act: Act::Run(sh("pgrep -x pacman >/dev/null || pkexec rm -f /var/lib/pacman/db.lck")) });
        }
    }
}

// -------------------------------------------------------------------- about

fn about() -> Vec<Item> {
    let read = |p: &str| std::fs::read_to_string(p).unwrap_or_default();
    let mut v = Vec::new();
    let os = read("/etc/os-release");
    if let Some(n) = os.lines().find_map(|l| l.strip_prefix("PRETTY_NAME=")) {
        v.push(info("System", n.trim_matches('"')));
    }
    let id = |f: &str| read(&format!("/sys/class/dmi/id/{f}")).trim().to_string();
    let model = format!("{} {}", id("sys_vendor"), id("product_name"));
    if !model.trim().is_empty() {
        v.push(info("Device", model.trim()));
    }
    v.push(info("Kernel", read("/proc/sys/kernel/osrelease").trim()));
    if let Some(c) = read("/proc/cpuinfo").lines().find_map(|l| l.strip_prefix("model name")).and_then(|l| l.split_once(": ")) {
        v.push(info("Processor", c.1));
    }
    if let Some(g) = capture(&["lspci"]) {
        for l in g.lines().filter(|l| l.contains("VGA compatible") || l.contains("3D controller")) {
            // "Intel Corporation Alder Lake-UP3 GT2 [Iris Xe Graphics] (rev 0c)"
            let name = l.splitn(3, ": ").last().unwrap_or(l).split(" (rev").next().unwrap_or(l).splitn(2, ' ').last().unwrap_or(l);
            v.push(info("Graphics", l.split_once("controller: ").map_or(name, |x| x.1).split(" (rev").next().unwrap_or(name)));
        }
    }
    let mem = read("/proc/meminfo");
    let kb = |k: &str| mem.lines().find_map(|l| l.strip_prefix(k)?.split_whitespace().nth(0)?.parse::<u64>().ok()).unwrap_or(0) * 1024;
    let (total, free) = (kb("MemTotal:"), kb("MemAvailable:"));
    v.push(info("Memory", format!("{} {} {}", size(total.saturating_sub(free)), t("of"), size(total))));
    let up = read("/proc/uptime").split('.').next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    v.push(info("Running for", format!("{} h {} min", up / 3600, up % 3600 / 60)));
    {
        let set = if services::init() == Some(services::Init::Systemd) { "hostnamectl set-hostname -- \"$LEAFY_ASK\"" } else { "case $LEAFY_ASK in ''|-*|*[!A-Za-z0-9.-]*) exit 1;; esac; pkexec sh -c 'echo \"$1\" > /etc/hostname && hostname \"$1\"' sh \"$LEAFY_ASK\"" };
        v.push(Item {
            label: t("Name of the computer").into(),
            value: read("/proc/sys/kernel/hostname").trim().to_string(),
            on: false,
            act: Act::Ask { hint: "New name", secret: false, run: sh(set) },
        });
    }
    upkeep(&mut v);
    if tool("journalctl") {
        v.push(Item {
            label: t("Session log").into(),
            value: t("Open ›").into(),
            on: false,
            act: Act::Run(sh(format!("f=${{XDG_RUNTIME_DIR:-$HOME}}/leafyui-log.txt; umask 077; journalctl --user -b -n 2000 --no-pager > \"$f\" && (setsid {} notes \"$f\" >/dev/null 2>&1 &)", std::env::current_exe().map_or("leafy-app".into(), |e| q(&e.to_string_lossy()))))),
        });
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn networks_are_listed_once_and_colons_survive() {
        let l = wifi_list(" :dom:40:WPA2\n*:dom:70:WPA2\n :ka\\:wa:90:\n ::10:WPA2\n");
        assert_eq!(l, vec![(true, "dom".into(), 70, true), (false, "ka:wa".into(), 90, false)]);
    }

    #[test]
    fn the_default_app_is_the_first_one_installed() {
        let app = |id: &str| app_of(id.into(), "[Desktop Entry]\nName=X\nMimeType=a/b;\n[Desktop Action q]\nName=Y\n", PathBuf::new(), "en").unwrap();
        let apps = [app("x.desktop")];
        assert_eq!(apps[0].name, "X");
        let lists = ["[Added Associations]\na/b=no.desktop\n[Default Applications]\na/b=gone.desktop;x.desktop;\n".to_string()];
        assert_eq!(default_for(&lists, "a/b", &apps).as_deref(), Some("x.desktop"));
        assert_eq!(default_for(&lists, "c/d", &apps), None);
    }
}
