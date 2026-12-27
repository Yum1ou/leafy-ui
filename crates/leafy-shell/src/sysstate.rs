//! System state the settings show and change: audio devices and levels,
//! the power profile, the clock's time zone and NTP. It is read by a worker
//! thread (never while painting) only while a page that shows it is open,
//! and changed through commands that the shell or the settings window run
//! (`take_commands`). A change shows at once (the cached value is updated);
//! the next read confirms it.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// An audio device (`wpctl status`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Device {
    pub id: u32,
    pub name: String,
    pub default: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SysState {
    /// At least one read finished.
    pub loaded: bool,
    /// Default output: level 0..1 (wpctl allows more; the slider stops at
    /// 100 % as in Glitter) and muted.
    pub volume: Option<(f32, bool)>,
    /// Default input.
    pub mic: Option<(f32, bool)>,
    pub sinks: Vec<Device>,
    /// Apps that play (`parse_playing`).
    pub playing: Vec<(u32, String, f32)>,
    pub sources: Vec<Device>,
    /// power-profiles-daemon: the active profile and those offered.
    pub profile: Option<String>,
    pub profiles: Vec<String>,
    pub timezone: Option<String>,
    pub ntp: Option<bool>,
    /// Apps that sent notifications (`notification_apps_file`, kept by the
    /// shell, which the settings window does not share memory with).
    pub notif_apps: Vec<String>,
}

static STATE: Mutex<Option<SysState>> = Mutex::new(None);
/// Bumped whenever `STATE` changes (the settings window repaints).
static GENERATION: AtomicU64 = AtomicU64::new(0);
/// Bumped on every local change: a read that started before one is
/// stale (it would put a dragged slider back).
static WRITES: AtomicU64 = AtomicU64::new(0);
static BUSY: AtomicBool = AtomicBool::new(false);
static NEXT_READ: Mutex<Option<Instant>> = Mutex::new(None);
static QUEUE: Mutex<Vec<(&'static str, String)>> = Mutex::new(Vec::new());

/// How long a read stays fresh while its page is open.
const FRESH: Duration = Duration::from_secs(3);

pub fn get() -> SysState {
    STATE.lock().ok().and_then(|s| s.clone()).unwrap_or_default()
}

pub fn generation() -> u64 {
    GENERATION.load(Ordering::Relaxed)
}

/// Something else on a settings page changed (`syspage`).
pub fn bump() {
    GENERATION.fetch_add(1, Ordering::Relaxed);
}

/// The default microphone is muted, asked right now (a few ms).
pub fn mic_muted() -> bool {
    !cfg!(test)
        && std::process::Command::new("wpctl")
            .args(["get-volume", "@DEFAULT_AUDIO_SOURCE@"])
            .output()
            .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("MUTED"))
}

/// A page showing system state is on screen: read it again when the last
/// read is older than a few seconds. Cheap when fresh.
pub fn touch() {
    if cfg!(test) {
        return;
    }
    let now = Instant::now();
    {
        let Ok(mut next) = NEXT_READ.lock() else { return };
        if next.is_some_and(|at| now < at) || BUSY.load(Ordering::Relaxed) {
            return;
        }
        *next = Some(now + FRESH);
    }
    BUSY.store(true, Ordering::Relaxed);
    let started = WRITES.load(Ordering::Relaxed);
    let spawned = std::thread::Builder::new().name("leafy-sysstate".into()).spawn(move || {
        let fresh = read_all();
        if WRITES.load(Ordering::Relaxed) == started {
            store(fresh);
        } else if let Ok(mut next) = NEXT_READ.lock() {
            // Changed meanwhile: read again soon, after the command ran.
            *next = Some(Instant::now() + Duration::from_millis(500));
        }
        BUSY.store(false, Ordering::Relaxed);
    });
    if spawned.is_err() {
        BUSY.store(false, Ordering::Relaxed);
    }
}

fn store(fresh: SysState) {
    if let Ok(mut s) = STATE.lock() {
        if s.as_ref() != Some(&fresh) {
            *s = Some(fresh);
            GENERATION.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// Change the cached state at once and run `cmd` (the latest command of
/// the same `key` wins: a dragged slider sends only where it ended up).
pub fn change(key: &'static str, cmd: String, update: impl FnOnce(&mut SysState)) {
    WRITES.fetch_add(1, Ordering::Relaxed);
    if let Ok(mut s) = STATE.lock() {
        let st = s.get_or_insert_with(SysState::default);
        update(st);
    }
    GENERATION.fetch_add(1, Ordering::Relaxed);
    if let Ok(mut q) = QUEUE.lock() {
        q.retain(|(k, _)| *k != key);
        q.push((key, cmd));
    }
    if let Ok(mut next) = NEXT_READ.lock() {
        *next = Some(Instant::now() + Duration::from_millis(600));
    }
}

/// Commands waiting to run (the shell turns them into `Action::Spawn`, the
/// settings window spawns them).
pub fn take_commands() -> Vec<String> {
    // A dragged slider: at most one command per key every 60 ms; the
    // last one stays queued until then.
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    if !cfg!(test) {
        let Ok(mut last) = LAST.lock() else { return Vec::new() };
        if last.is_some_and(|at| at.elapsed() < Duration::from_millis(60)) {
            return Vec::new();
        }
        if QUEUE.lock().map_or(true, |q| q.is_empty()) {
            return Vec::new();
        }
        *last = Some(Instant::now());
    }
    QUEUE.lock().map(|mut q| q.drain(..).map(|(_, c)| c).collect()).unwrap_or_default()
}

/// A read is running (its result lands soon).
pub fn reading() -> bool {
    BUSY.load(Ordering::Relaxed) || crate::syspage::busy()
}

/// Commands are waiting (poll again soon).
pub fn pending() -> bool {
    QUEUE.lock().is_ok_and(|q| !q.is_empty())
}

fn run(args: &[&str]) -> Option<String> {
    let mut cmd = std::process::Command::new(args[0]);
    cmd.args(&args[1..]).env("LC_ALL", "C");
    leafy_core::proc::run_capture(&mut cmd, Duration::from_millis(1500))
}

fn read_all() -> SysState {
    let mut s = SysState { loaded: true, ..SysState::default() };
    s.volume = run(&["wpctl", "get-volume", "@DEFAULT_AUDIO_SINK@"]).and_then(|t| parse_volume(&t));
    s.mic = run(&["wpctl", "get-volume", "@DEFAULT_AUDIO_SOURCE@"]).and_then(|t| parse_volume(&t));
    if let Some(status) = run(&["wpctl", "status"]) {
        let (sinks, sources) = parse_status(&status);
        s.sinks = sinks;
        s.sources = sources;
    }
    s.playing = run(&["pactl", "list", "sink-inputs"]).map(|t| parse_playing(&t)).unwrap_or_default();
    if let Some(list) = run(&["powerprofilesctl", "list"]) {
        s.profiles = parse_profiles(&list);
        s.profile = run(&["powerprofilesctl", "get"]).map(|t| t.trim().to_string()).filter(|p| !p.is_empty());
    }
    s.notif_apps = load_notification_apps();
    if let Some(t) = run(&["timedatectl", "show", "-p", "Timezone", "-p", "NTP"]) {
        for line in t.lines() {
            match line.split_once('=') {
                Some(("Timezone", v)) if !v.is_empty() => s.timezone = Some(v.to_string()),
                Some(("NTP", v)) => s.ntp = Some(v == "yes"),
                _ => {}
            }
        }
    }
    if s.timezone.is_none() {
        // No systemd: the link says it, and the clock is a service.
        s.timezone = std::fs::canonicalize("/etc/localtime").ok().and_then(|p| Some(p.to_string_lossy().split_once("zoneinfo/")?.1.to_string()));
        s.ntp = clock_service().map(|(i, n)| i.on(n));
    }
    s
}

fn clock_service() -> Option<(leafy_core::services::Init, &'static str)> {
    let i = leafy_core::services::init().filter(|i| *i != leafy_core::services::Init::Systemd)?;
    Some((i, i.find(leafy_core::services::CLOCKS)?))
}

/// Apps that sent notifications, one per line.
pub fn notification_apps_file() -> std::path::PathBuf {
    leafy_core::paths::cache_dir().join("notification-apps")
}

/// The list as saved (the shell starts with it).
pub fn load_notification_apps() -> Vec<String> {
    if cfg!(test) {
        return Vec::new();
    }
    std::fs::read_to_string(notification_apps_file())
        .map(|t| t.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect())
        .unwrap_or_default()
}

/// The shell saw a new app (rare: written whole each time).
pub fn save_notification_apps(apps: &[String]) {
    if cfg!(test) {
        return;
    }
    let path = notification_apps_file();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, apps.join("\n") + "\n");
}

/// `wpctl get-volume`: "Volume: 0.45" or "Volume: 0.45 [MUTED]".
pub fn parse_volume(text: &str) -> Option<(f32, bool)> {
    let rest = text.trim().strip_prefix("Volume:")?.trim();
    let level = rest.split_whitespace().next()?.parse::<f32>().ok()?;
    Some((level.clamp(0.0, 1.0), rest.contains("[MUTED]")))
}

/// The Audio part of `wpctl status`: sinks and sources, `*` = default.
pub fn parse_status(text: &str) -> (Vec<Device>, Vec<Device>) {
    let (mut sinks, mut sources) = (Vec::new(), Vec::new());
    let mut audio = false;
    let mut list: Option<bool> = None; // Some(true) sinks, Some(false) sources
    for line in text.lines() {
        if !line.starts_with(' ') && !line.starts_with('│') && !line.trim().is_empty() {
            audio = line.trim() == "Audio";
            list = None;
            continue;
        }
        if !audio {
            continue;
        }
        let body = line.trim_start_matches([' ', '│', '├', '└', '─']).trim_end();
        if body.ends_with(':') {
            list = match body {
                "Sinks:" => Some(true),
                "Sources:" => Some(false),
                _ => None,
            };
            continue;
        }
        let Some(is_sink) = list else { continue };
        let (default, body) = match body.strip_prefix('*') {
            Some(rest) => (true, rest.trim_start()),
            None => (false, body),
        };
        let Some((id, rest)) = body.split_once(". ") else { continue };
        let Ok(id) = id.trim().parse::<u32>() else { continue };
        let name = rest.split(" [vol:").next().unwrap_or(rest).trim().to_string();
        if name.is_empty() {
            continue;
        }
        let dev = Device { id, name, default };
        if is_sink { sinks.push(dev) } else { sources.push(dev) }
    }
    (sinks, sources)
}

/// `powerprofilesctl list`: "* balanced:" headers, details indented.
pub fn parse_profiles(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        // Profiles sit at column 2 ("* " marks the active one), their
        // details deeper.
        let t = line.trim_start_matches(['*', ' ']);
        if line.len() - t.len() > 2 {
            continue;
        }
        if let Some(name) = t.trim_end().strip_suffix(':') {
            if !name.is_empty() && !name.contains(' ') {
                out.push(name.to_string());
            }
        }
    }
    // Lowest power first, as the slider in Glitter.
    let rank = |p: &str| match p {
        "power-saver" => 0,
        "balanced" => 1,
        "performance" => 2,
        _ => 3,
    };
    out.sort_by_key(|p| rank(p));
    out
}

/// What plays now, from `pactl list sink-inputs`: its number, name, volume.
pub fn parse_playing(text: &str) -> Vec<(u32, String, f32)> {
    let mut out: Vec<(u32, String, f32)> = Vec::new();
    for line in text.lines() {
        if let Some(id) = line.strip_prefix("Sink Input #").and_then(|v| v.trim().parse().ok()) {
            out.push((id, String::new(), 1.0));
        }
        let (Some(last), line) = (out.last_mut(), line.trim()) else { continue };
        if let Some(v) = line.strip_prefix("Volume:").and_then(|v| v.split('%').next()?.split_whitespace().last()?.parse::<f32>().ok()) {
            last.2 = v / 100.0;
        } else if let Some(v) = line.strip_prefix("application.name = ") {
            last.1 = v.trim_matches('"').to_string();
        }
    }
    out.retain(|p| !p.1.is_empty());
    out
}

/// The volume of one app that plays.
pub fn set_app_volume(at: usize, level: f32) {
    let level = level.clamp(0.0, 1.0);
    if let Some(id) = get().playing.get(at).map(|p| p.0) {
        change("app-volume", format!("pactl set-sink-input-volume {id} {:.0}%", level * 100.0), |s| {
            if let Some(p) = s.playing.iter_mut().find(|p| p.0 == id) {
                p.2 = level;
            }
        });
    }
}

pub fn set_volume(level: f32) {
    let level = level.clamp(0.0, 1.0);
    let pct = (level * 100.0).round() as u32;
    change("volume", format!("wpctl set-volume @DEFAULT_AUDIO_SINK@ {pct}%"), |s| {
        let muted = s.volume.is_some_and(|v| v.1);
        s.volume = Some((level, muted));
    });
}

pub fn set_muted(muted: bool) {
    change("mute", format!("wpctl set-mute @DEFAULT_AUDIO_SINK@ {}", muted as u8), |s| {
        let level = s.volume.map_or(0.5, |v| v.0);
        s.volume = Some((level, muted));
    });
}

pub fn set_mic(level: f32) {
    let level = level.clamp(0.0, 1.0);
    let pct = (level * 100.0).round() as u32;
    change("mic", format!("wpctl set-volume @DEFAULT_AUDIO_SOURCE@ {pct}%"), |s| {
        let muted = s.mic.is_some_and(|v| v.1);
        s.mic = Some((level, muted));
    });
}

pub fn set_mic_muted(muted: bool) {
    change("mic-mute", format!("wpctl set-mute @DEFAULT_AUDIO_SOURCE@ {}", muted as u8), |s| {
        let level = s.mic.map_or(0.5, |v| v.0);
        s.mic = Some((level, muted));
    });
}

/// Make device `id` the default output or input.
pub fn set_default(id: u32) {
    change("default-device", format!("wpctl set-default {id}"), |s| {
        for list in [&mut s.sinks, &mut s.sources] {
            if list.iter().any(|d| d.id == id) {
                for d in list.iter_mut() {
                    d.default = d.id == id;
                }
            }
        }
    });
}

pub fn set_profile(profile: &str) {
    let p = profile.to_string();
    change("profile", format!("powerprofilesctl set {}", leafy_core::proc::quote(profile)), move |s| s.profile = Some(p));
}

pub fn set_ntp(on: bool) {
    let cmd = clock_service().map_or_else(|| format!("timedatectl set-ntp {on}"), |(i, n)| i.switch(n, on, false));
    change("ntp", cmd, |s| s.ntp = Some(on));
}

pub fn set_timezone(zone: &str) {
    let z = zone.to_string();
    let q = leafy_core::proc::quote;
    let cmd = if cfg!(test) || leafy_core::proc::on_path("timedatectl") { format!("timedatectl set-timezone {}", q(zone)) } else { format!("pkexec ln -sfn {} /etc/localtime", q(&format!("/usr/share/zoneinfo/{zone}"))) };
    change("timezone", cmd, move |s| s.timezone = Some(z));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wpctl_output_is_read() {
        assert_eq!(parse_volume("Volume: 0.45\n"), Some((0.45, false)));
        assert_eq!(parse_volume("Volume: 0.30 [MUTED]"), Some((0.30, true)));
        assert_eq!(parse_volume("Volume: 1.40"), Some((1.0, false)));
        assert_eq!(parse_volume("error"), None);
        let status = "PipeWire 'pipewire-0' [1.4.9, yumi@surface, cookie:1]\n \
└─ Clients:\n        33. pipewire\n\nAudio\n ├─ Devices:\n │      44. Built-in Audio                  [alsa]\n │  \n \
├─ Sinks:\n │  *   51. Built-in Audio Analog Stereo [vol: 0.45]\n │      60. HDMI Output [vol: 1.00 MUTED]\n │  \n \
├─ Sources:\n │  *   52. Built-in Audio Analog Stereo [vol: 1.00]\n │  \n ├─ Filters:\n │  \n └─ Streams:\n        70. Firefox\n\n\
Video\n ├─ Devices:\n │      45. Camera\n ├─ Sinks:\n │      99. Not audio\n";
        let (sinks, sources) = parse_status(status);
        assert_eq!(sinks.len(), 2);
        assert_eq!(sinks[0], Device { id: 51, name: "Built-in Audio Analog Stereo".into(), default: true });
        assert_eq!(sinks[1].name, "HDMI Output");
        assert!(!sinks[1].default);
        assert_eq!(sources, vec![Device { id: 52, name: "Built-in Audio Analog Stereo".into(), default: true }]);
    }

    #[test]
    fn power_profiles_are_listed_lowest_first() {
        let list = "  performance:\n    CpuDriver:\tintel_pstate\n    Degraded:   no\n\n* balanced:\n    CpuDriver:\tintel_pstate\n    PlatformDriver:\tplatform_profile\n\n  power-saver:\n    CpuDriver:\tintel_pstate\n";
        assert_eq!(parse_profiles(list), vec!["power-saver", "balanced", "performance"]);
    }

    #[test]
    fn playing_apps_are_read() {
        let text = "Sink Input #91\n\tDriver: PipeWire\n\tMute: no\n\tVolume: front-left: 45875 /  70% / -9.29 dB,   front-right: 45875 /  70% / -9.29 dB\n\t        balance 0.00\n\tProperties:\n\t\tapplication.name = \"LibreWolf\"\nSink Input #95\n\tVolume: mono: 65536 / 100% / 0.00 dB\n";
        assert_eq!(parse_playing(text), vec![(91, "LibreWolf".to_string(), 0.7)]);
        assert!(parse_playing("").is_empty());
    }

    #[test]
    fn a_change_shows_at_once_and_queues_one_command_per_key() {
        let _ = take_commands();
        set_volume(0.2);
        set_volume(0.35);
        set_mic_muted(true);
        let s = get();
        assert_eq!(s.volume.map(|v| (v.0 * 100.0).round()), Some(35.0));
        assert_eq!(s.mic.map(|v| v.1), Some(true));
        let cmds = take_commands();
        assert_eq!(cmds, vec!["wpctl set-volume @DEFAULT_AUDIO_SINK@ 35%".to_string(), "wpctl set-mute @DEFAULT_AUDIO_SOURCE@ 1".to_string()]);
        assert!(take_commands().is_empty());
        set_timezone("Europe/Warsaw");
        assert_eq!(take_commands(), vec!["timedatectl set-timezone 'Europe/Warsaw'".to_string()]);
    }
}
