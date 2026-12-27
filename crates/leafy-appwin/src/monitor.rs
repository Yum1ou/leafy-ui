//! Task manager: what uses the processor, memory, network and disks, app by
//! app, and a way to pause or end it. Everything is read straight from
//! `/proc` and `/sys`, only as often as the window shows it.

use crate::app::{sym, App, Cx, Ev, Ui, BTN_LEFT};
use crate::kit::{self, Hits, Line, Scroll};
use crate::ui::{self, glyph};
use leafy_core::i18n::t;
use leafy_core::layout::Rect;
use leafy_core::Color;
use leafy_render::Corners;
use leafy_shell::iconcache::IconCache;
use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

extern "C" {
    fn kill(pid: i32, sig: i32) -> i32;
    fn getuid() -> u32;
    fn sysconf(name: i32) -> i64;
}

const SIGKILL: i32 = 9;
const SIGTERM: i32 = 15;
const SIGCONT: i32 = 18;
const SIGSTOP: i32 = 19;
const SC_PAGESIZE: i32 = 30;

/// Samples a graph keeps.
const PAST: usize = 90;

#[derive(Clone, Debug, PartialEq)]
struct Proc {
    pid: i32,
    /// When it started (clock ticks): with the pid it names one process.
    start: u64,
    ppid: i32,
    state: char,
    ticks: u64,
    uid: u32,
    key: String,
    command: String,
    /// Share of the whole processor, 0..1.
    cpu: f32,
    mem: u64,
}

/// Fields of `/proc/PID/stat`: parent, state, ticks used, start.
fn read_stat(text: &str) -> Option<(char, i32, u64, u64)> {
    // The name is in brackets and may hold anything, brackets too.
    let rest = text.get(text.rfind(')')? + 1..)?;
    let f: Vec<&str> = rest.split_ascii_whitespace().collect();
    let n = |i: usize| f.get(i)?.parse::<u64>().ok();
    Some((f.first()?.chars().next()?, f.get(1)?.parse().ok()?, n(11)? + n(12)?, n(19)?))
}

/// What a process is called: its program, or the script an interpreter runs.
fn key_of(args: &[&str], comm: &str) -> String {
    let base = |s: &str| s.rsplit('/').next().unwrap_or(s).trim_start_matches('-').to_string();
    let Some(first) = args.first() else { return comm.to_string() };
    // Some write a whole command line over their name.
    let own = base(first.split(' ').next().unwrap_or(first));
    if own == "leafy-app" {
        return format!("leafy-{}", args.get(1).copied().unwrap_or("app"));
    }
    let runs = ["python", "node", "sh", "bash", "zsh", "fish", "perl", "ruby", "java", "electron", "gjs", "qs", "quickshell"];
    if runs.iter().any(|r| own.strip_prefix(r).is_some_and(|v| v.chars().all(|c| c.is_ascii_digit() || c == '.'))) {
        if let Some(script) = args.iter().skip(1).find(|a| !a.starts_with('-') && a.contains(['/', '.']) && !a.contains(' ')) {
            return base(script);
        }
    }
    if own.is_empty() { comm.to_string() } else { own }
}

/// Sums of (received, sent) bytes over the real network cards.
fn net_bytes(text: &str, real: impl Fn(&str) -> bool) -> (u64, u64) {
    let mut sum = (0, 0);
    for l in text.lines() {
        let Some((name, rest)) = l.split_once(':') else { continue };
        if real(name.trim()) {
            let f: Vec<u64> = rest.split_ascii_whitespace().filter_map(|x| x.parse().ok()).collect();
            if f.len() > 8 {
                sum = (sum.0 + f[0], sum.1 + f[8]);
            }
        }
    }
    sum
}

/// Sums of (read, written) bytes over the whole disks.
fn disk_bytes(text: &str, whole: impl Fn(&str) -> bool) -> (u64, u64) {
    let mut sum = (0, 0);
    for l in text.lines() {
        let f: Vec<&str> = l.split_ascii_whitespace().collect();
        if f.len() > 9 && whole(f[2]) {
            let n = |i: usize| f[i].parse::<u64>().unwrap_or(0) * 512;
            sum = (sum.0 + n(5), sum.1 + n(9));
        }
    }
    sum
}

/// (busy, all) ticks: the whole processor first, then every core.
fn cpu_ticks(text: &str) -> Vec<(u64, u64)> {
    text.lines()
        .take_while(|l| l.starts_with("cpu"))
        .map(|l| {
            let f: Vec<u64> = l.split_ascii_whitespace().skip(1).take(8).filter_map(|x| x.parse().ok()).collect();
            let all: u64 = f.iter().sum();
            (all - f.get(3).unwrap_or(&0) - f.get(4).unwrap_or(&0), all)
        })
        .collect()
}

#[derive(Default, Clone, Copy)]
struct Memory {
    total: u64,
    used: u64,
    cache: u64,
    swap: u64,
    swap_all: u64,
}

fn memory(text: &str) -> Memory {
    let kb = |name: &str| text.lines().find_map(|l| l.strip_prefix(name)?.strip_prefix(':')?.trim().trim_end_matches(" kB").parse::<u64>().ok()).unwrap_or(0) * 1024;
    let (total, free, there) = (kb("MemTotal"), kb("MemFree"), kb("MemAvailable"));
    Memory { total, used: total.saturating_sub(there), cache: there.saturating_sub(free), swap: kb("SwapTotal").saturating_sub(kb("SwapFree")), swap_all: kb("SwapTotal") }
}

fn number(path: impl AsRef<Path>) -> Option<f64> {
    std::fs::read_to_string(path).ok()?.trim().parse().ok()
}

/// 1.2 GB and the like.
fn bytes(n: f64) -> String {
    let (mut n, mut i) = (n, 0);
    while n >= 1000.0 && i < 4 {
        n /= 1024.0;
        i += 1;
    }
    let unit = ["B", "KB", "MB", "GB", "TB"][i];
    if i > 1 && n < 10.0 { format!("{n:.1} {unit}") } else { format!("{n:.0} {unit}") }
}

/// Everything read from the system.
struct Reader {
    last: Option<Instant>,
    cpu_was: Vec<(u64, u64)>,
    net_was: (u64, u64),
    disk_was: (u64, u64),
    procs: Vec<Proc>,
    cores: Vec<f32>,
    memory: Memory,
    /// Newest last: processor, memory (0..1), network and disks (bytes/s).
    past: [Vec<f32>; 6],
    heat: Option<f32>,
    watts: Option<f32>,
    heat_file: Option<std::path::PathBuf>,
}

/// Places in `Reader::past`.
const CPU: usize = 0;
const MEM: usize = 1;
const DOWN: usize = 2;
const UP: usize = 3;
const READ: usize = 4;
const WRITE: usize = 5;

impl Reader {
    fn new() -> Reader {
        let hw = std::fs::read_dir("/sys/class/hwmon").into_iter().flatten().flatten().map(|e| e.path());
        let heat_file = hw.filter(|p| std::fs::read_to_string(p.join("name")).is_ok_and(|n| ["coretemp", "k10temp", "zenpower", "cpu_thermal"].contains(&n.trim()))).map(|p| p.join("temp1_input")).find(|p| p.exists());
        Reader {
            last: None,
            cpu_was: Vec::new(),
            net_was: (0, 0),
            disk_was: (0, 0),
            procs: Vec::new(),
            cores: Vec::new(),
            memory: Memory::default(),
            past: Default::default(),
            heat: None,
            watts: None,
            heat_file,
        }
    }

    fn now(&self, what: usize) -> f32 {
        self.past[what].last().copied().unwrap_or(0.0)
    }

    fn read(&mut self) {
        let text = |p: &str| std::fs::read_to_string(p).unwrap_or_default();
        let dt = self.last.replace(Instant::now()).map(|l| l.elapsed().as_secs_f32().max(0.05));
        let ticks = cpu_ticks(&text("/proc/stat"));
        let share: Vec<f32> = ticks
            .iter()
            .enumerate()
            .map(|(i, (busy, all))| {
                let was = self.cpu_was.get(i).copied().unwrap_or((*busy, *all));
                (busy.saturating_sub(was.0)) as f32 / (all.saturating_sub(was.1)).max(1) as f32
            })
            .collect();
        self.memory = memory(&text("/proc/meminfo"));
        let net = net_bytes(&text("/proc/net/dev"), |n| Path::new("/sys/class/net").join(n).join("device").exists());
        let disk = disk_bytes(&text("/proc/diskstats"), |n| Path::new("/sys/block").join(n).join("device").exists());
        let rate = |now: u64, was: u64| dt.map_or(0.0, |dt| now.saturating_sub(was) as f32 / dt);
        let fresh = [
            share.first().copied().unwrap_or(0.0),
            self.memory.used as f32 / self.memory.total.max(1) as f32,
            rate(net.0, self.net_was.0),
            rate(net.1, self.net_was.1),
            rate(disk.0, self.disk_was.0),
            rate(disk.1, self.disk_was.1),
        ];
        for (list, v) in self.past.iter_mut().zip(fresh) {
            list.push(v);
            if list.len() > PAST {
                list.remove(0);
            }
        }
        self.cores = share.get(1..).unwrap_or_default().to_vec();
        self.heat = self.heat_file.as_ref().and_then(number).map(|v| v as f32 / 1000.0);
        self.watts = std::fs::read_dir("/sys/class/power_supply").into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.join("capacity").exists()).find_map(|p| {
            if std::fs::read_to_string(p.join("status")).is_ok_and(|s| s.trim() != "Discharging") {
                return None;
            }
            let v = number(p.join("power_now")).or_else(|| Some(number(p.join("current_now"))? * number(p.join("voltage_now"))? / 1e6))?;
            Some((v / 1e6).abs() as f32)
        });
        let all = ticks.first().map_or(0, |c| c.1).saturating_sub(self.cpu_was.first().map_or(0, |c| c.1));
        (self.cpu_was, self.net_was, self.disk_was) = (ticks, net, disk);
        self.read_procs(all);
    }

    fn read_procs(&mut self, all: u64) {
        let page = unsafe { sysconf(SC_PAGESIZE) }.max(1) as u64;
        let mut was: HashMap<i32, Proc> = std::mem::take(&mut self.procs).into_iter().map(|p| (p.pid, p)).collect();
        for e in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
            let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<i32>().ok()) else { continue };
            let dir = e.path();
            let Ok(stat) = std::fs::read_to_string(dir.join("stat")) else { continue };
            let Some((state, ppid, ticks, start)) = read_stat(&stat) else { continue };
            // Threads of the kernel are nobody's apps.
            if pid == 2 || ppid == 2 || state == 'Z' {
                continue;
            }
            let statm = std::fs::read_to_string(dir.join("statm")).unwrap_or_default();
            let f: Vec<u64> = statm.split(' ').take(3).filter_map(|x| x.trim().parse().ok()).collect();
            // Its own memory: without the libraries all of them share.
            let mem = if f.len() == 3 { f[1].saturating_sub(f[2]) * page } else { 0 };
            let old = was.remove(&pid).filter(|p| p.start == start);
            let cpu = old.as_ref().filter(|_| all > 0).map_or(0.0, |o| {
                let now = ticks.saturating_sub(o.ticks) as f32 / all as f32;
                // A little steadier than the last moment alone.
                o.cpu * 0.35 + now * 0.65
            });
            self.procs.push(match old {
                Some(o) => Proc { state, ppid, ticks, cpu, mem, ..o },
                None => {
                    use std::os::unix::fs::MetadataExt;
                    let raw = std::fs::read(dir.join("cmdline")).unwrap_or_default();
                    let line = String::from_utf8_lossy(&raw).into_owned();
                    let args: Vec<&str> = line.split('\0').filter(|a| !a.is_empty()).collect();
                    let comm = stat.split_once('(').and_then(|(_, r)| r.rsplit_once(')')).map_or("", |(c, _)| c);
                    Proc { pid, start, ppid, state, ticks, uid: std::fs::metadata(&dir).map_or(u32::MAX, |m| m.uid()), key: key_of(&args, comm), command: args.join(" "), cpu, mem }
                }
            });
        }
    }
}

/// An app: all its processes together.
#[derive(Clone, Debug)]
struct Group {
    key: String,
    name: String,
    icon: String,
    /// Places in `Reader::procs`, the busiest first.
    procs: Vec<usize>,
    cpu: f32,
    mem: u64,
    paused: bool,
    mine: bool,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum By {
    Name,
    Cpu,
    Mem,
}

#[derive(Clone, PartialEq, Debug)]
enum Hit {
    Card(usize),
    By(By),
    All,
    App(String),
    Open(String),
    One(i32),
    Pause,
    End,
    Force,
}

/// What is picked in the list.
#[derive(Clone, PartialEq, Debug)]
enum Pick {
    App(String),
    One(i32, u64),
}

pub struct Monitor {
    mine: leafy_core::appset::Mine,
    read: Reader,
    every: Duration,
    me: u32,
    /// Program (or desktop id) → (name, icon) of the installed apps.
    apps: HashMap<String, (String, String)>,
    icons: IconCache,
    groups: Vec<Group>,
    by: By,
    all: bool,
    find: Line,
    card: usize,
    open: Vec<String>,
    pick: Option<Pick>,
    /// "End" was pressed once; again within a moment does it.
    armed: Option<(Hit, Instant)>,
    note: String,
    hits: Hits<Hit>,
    scroll: Scroll,
    hovering: bool,
    pressed: Option<Hit>,
}

/// The desktop itself hangs on these.
const VITAL: [&str; 9] = ["leafyui", "Hyprland", "systemd", "dbus-daemon", "dbus-broker", "dbus-broker-launch", "pipewire", "wireplumber", "Xwayland"];

fn known_apps() -> HashMap<String, (String, String)> {
    let mut index = leafy_shell::apps::AppIndex::new(leafy_shell::apps::default_dirs()).with_builtins();
    index.ensure_scanned();
    let mut out = HashMap::new();
    for e in &index.entries {
        let id = e.id.trim_end_matches(".desktop").to_lowercase();
        let what = (e.name.clone(), e.icon.clone());
        let program = e.exec.split_ascii_whitespace().find(|w| !w.contains('=') && *w != "env").and_then(|w| w.rsplit('/').next()).unwrap_or("").to_lowercase();
        if !["flatpak", "sh", "bash", "leafy-app", ""].contains(&program.as_str()) && !program.starts_with("leafy:") {
            out.entry(program).or_insert_with(|| what.clone());
        }
        if let Some(last) = id.rsplit('.').next() {
            out.entry(last.to_string()).or_insert_with(|| what.clone());
        }
        out.insert(id, what);
    }
    out
}

impl Monitor {
    pub fn new() -> Monitor {
        let mine = kit::mine();
        let mut m = Monitor {
            read: Reader::new(),
            every: Duration::from_secs([1, 2, 5][mine.index("monitor_every")]),
            all: mine.on("monitor_all"),
            mine,
            me: unsafe { getuid() },
            apps: known_apps(),
            icons: IconCache::new("hicolor"),
            groups: Vec::new(),
            by: By::Cpu,
            find: Line::new("", "Search", glyph::MAGNIFYING_GLASS),
            card: 0,
            open: Vec::new(),
            pick: None,
            armed: None,
            note: String::new(),
            hits: Hits::new(),
            scroll: Scroll::default(),
            hovering: false,
            pressed: None,
        };
        m.read.read();
        m.regroup(true);
        m
    }

    /// Group the processes again; `sort` puts them in order, otherwise
    /// known ones keep their places (nothing jumps from under the pointer).
    fn regroup(&mut self, sort: bool) {
        let query = self.find.text().to_lowercase();
        let mut groups: HashMap<&str, Group> = HashMap::new();
        for (i, p) in self.read.procs.iter().enumerate() {
            let mine = p.uid == self.me;
            if !mine && !self.all {
                continue;
            }
            let g = groups.entry(&p.key).or_insert_with(|| {
                let (name, icon) = self.apps.get(&p.key.to_lowercase()).map(|(n, i)| (t(n).to_string(), i.clone())).unwrap_or_else(|| (if p.key == "leafyui" { "LeafyUI".into() } else { p.key.clone() }, String::new()));
                Group { key: p.key.clone(), name, icon, procs: Vec::new(), cpu: 0.0, mem: 0, paused: true, mine: false }
            });
            g.procs.push(i);
            g.cpu += p.cpu;
            g.mem += p.mem;
            g.paused &= p.state == 'T';
            g.mine |= mine;
        }
        let mut list: Vec<Group> = groups.into_values().filter(|g| query.is_empty() || g.name.to_lowercase().contains(&query) || g.key.to_lowercase().contains(&query) || g.procs.iter().any(|i| self.read.procs[*i].pid.to_string() == query)).collect();
        let by = self.by;
        list.sort_by(|a, b| {
            match by {
                By::Name => std::cmp::Ordering::Equal,
                // Idle ones do not dance around: below 0.1 % they are equal.
                By::Cpu => ((b.cpu * 1000.0) as u32).cmp(&((a.cpu * 1000.0) as u32)).then(b.mem.cmp(&a.mem)),
                By::Mem => b.mem.cmp(&a.mem),
            }
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.key.cmp(&b.key))
        });
        if !sort {
            let place: HashMap<&str, usize> = self.groups.iter().enumerate().map(|(i, g)| (g.key.as_str(), i)).collect();
            list.sort_by_key(|g| place.get(g.key.as_str()).copied().unwrap_or(usize::MAX));
        }
        for g in &mut list {
            let procs = &self.read.procs;
            g.procs.sort_by(|a, b| procs[*b].cpu.total_cmp(&procs[*a].cpu).then(procs[*b].mem.cmp(&procs[*a].mem)));
        }
        self.groups = list;
        // What was picked may be gone.
        let there = match &self.pick {
            Some(Pick::App(k)) => self.groups.iter().any(|g| g.key == *k),
            Some(Pick::One(pid, start)) => self.read.procs.iter().any(|p| p.pid == *pid && p.start == *start),
            None => true,
        };
        if !there {
            self.pick = None;
            self.armed = None;
        }
    }

    /// The processes picked that are ours to end.
    fn picked(&self) -> Vec<(i32, u64)> {
        let own = |p: &Proc| p.uid == self.me && p.pid > 1;
        match &self.pick {
            Some(Pick::App(k)) => self.groups.iter().filter(|g| g.key == *k).flat_map(|g| &g.procs).map(|i| &self.read.procs[*i]).filter(|p| own(p)).map(|p| (p.pid, p.start)).collect(),
            Some(Pick::One(pid, start)) => self.read.procs.iter().filter(|p| p.pid == *pid && p.start == *start && own(p)).map(|p| (p.pid, p.start)).collect(),
            None => Vec::new(),
        }
    }

    fn picked_group(&self) -> Option<&Group> {
        match self.pick.as_ref()? {
            Pick::App(k) => self.groups.iter().find(|g| g.key == *k),
            Pick::One(pid, _) => self.groups.iter().find(|g| g.procs.iter().any(|i| self.read.procs[*i].pid == *pid)),
        }
    }

    fn signal(&mut self, sig: i32) {
        let list = self.picked();
        if list.is_empty() {
            self.note = t("This one belongs to the system, not to you").into();
            return;
        }
        let mut done = 0;
        for (pid, start) in &list {
            // Still the same process, not another one with its number.
            let same = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok().and_then(|s| read_stat(&s)).is_some_and(|s| s.3 == *start);
            if same && unsafe { kill(*pid, sig) } == 0 {
                done += 1;
                // A paused one hears "end" only once it runs again.
                if sig == SIGTERM {
                    unsafe { kill(*pid, SIGCONT) };
                }
            }
        }
        let name = self.picked_group().map_or(String::new(), |g| g.name.clone());
        let what = match sig {
            SIGSTOP => "Paused",
            SIGCONT => "Running again",
            _ => "Asked to end",
        };
        self.note = if done == 0 { t("It did not work").into() } else { format!("{}: {name}", t(what)) };
        self.read.last = None;
    }

    fn act(&mut self, cx: &mut Cx, hit: Hit) {
        if !matches!(hit, Hit::End | Hit::Force) {
            self.armed = None;
        }
        match hit {
            Hit::Card(i) => {
                self.card = i;
                match i {
                    0 => self.by = By::Cpu,
                    1 => self.by = By::Mem,
                    _ => {}
                }
                self.regroup(true);
            }
            Hit::By(b) => {
                self.by = b;
                self.scroll.at = 0.0;
                self.regroup(true);
            }
            Hit::All => {
                self.all = !self.all;
                self.regroup(true);
            }
            Hit::App(k) => {
                self.note.clear();
                self.pick = if self.pick == Some(Pick::App(k.clone())) { None } else { Some(Pick::App(k)) };
            }
            Hit::Open(k) => match self.open.iter().position(|o| *o == k) {
                Some(i) => drop(self.open.remove(i)),
                None => self.open.push(k),
            },
            Hit::One(pid) => {
                self.note.clear();
                self.pick = self.read.procs.iter().find(|p| p.pid == pid).map(|p| Pick::One(p.pid, p.start));
            }
            Hit::Pause => {
                let paused = self.picked_group().is_some_and(|g| g.paused);
                self.signal(if paused { SIGCONT } else { SIGSTOP });
            }
            Hit::End | Hit::Force => {
                let sure = self.armed.take().is_some_and(|(h, at)| h == hit && at.elapsed() < Duration::from_secs(4));
                if sure {
                    self.signal(if hit == Hit::End { SIGTERM } else { SIGKILL });
                } else {
                    self.armed = Some((hit, Instant::now()));
                    let vital = self.picked_group().is_some_and(|g| VITAL.contains(&g.key.as_str()));
                    self.note = t(if vital { "The desktop needs this one: ending it can close everything" } else { "What is not saved in it will be lost" }).into();
                }
            }
        }
        cx.redraw();
    }

    fn paint_card(&mut self, ui: &mut Ui, r: Rect, i: usize) {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        let on = i == self.card;
        let id = format!("card{i}");
        let hov = ui.hover_mix(&id, r);
        let mix = ui.fx.mix(&format!("{id}:on"), on as u8 as f32);
        let k = ui.press_scale(&id, r);
        let d = ui::scaled(r, 1.0 + (k - 1.0) * 0.4);
        ui::pane(ui.scene, ui.theme, d, Corners::uniform(20.0 * s), ui.theme.card().mix(c.container_highest, hov * 0.6).mix(c.secondary_container, mix));
        let m = self.read.memory;
        let (name, value, lines): (&str, String, Vec<(usize, Color)>) = match i {
            0 => ("Processor", format!("{:.0}%", self.read.now(CPU) * 100.0), vec![(CPU, c.primary)]),
            1 => ("Memory", bytes(m.used as f64), vec![(MEM, c.tertiary)]),
            2 => ("Network", format!("{}/s", bytes((self.read.now(DOWN) + self.read.now(UP)) as f64)), vec![(DOWN, c.primary), (UP, c.tertiary)]),
            _ => ("Disks", format!("{}/s", bytes((self.read.now(READ) + self.read.now(WRITE)) as f64)), vec![(READ, c.primary), (WRITE, c.tertiary)]),
        };
        let x = d.x + 16.0 * s;
        let fg = c.on_surface.mix(c.on_secondary_container, mix);
        ui::label(ui, t(name), ui::REGULAR, 12.5, x, d.y + 20.0 * s, fg.with_alpha(0.8), d);
        ui::label(ui, &value, ui::BOLD, 20.0, x, d.y + 43.0 * s, fg, d);
        self.graph(ui, Rect::new(x, d.y + 60.0 * s, d.w - 32.0 * s, d.h - 74.0 * s), &lines, 30);
        self.hits.add(r, Hit::Card(i));
    }

    /// The last `n` samples as thin rounded columns; two lists stand on
    /// each other. Memory goes up to 100 %, the rest to the highest one seen.
    fn graph(&self, ui: &mut Ui, r: Rect, lines: &[(usize, Color)], n: usize) {
        let step = r.w / n as f32;
        let w = (step * 0.62).max(1.0);
        let past = |what: usize, back: usize| self.read.past[what].len().checked_sub(back + 1).map(|i| self.read.past[what][i]);
        let top = if lines[0].0 == MEM {
            1.0
        } else if lines[0].0 == CPU {
            // A quiet processor would be a flat line: a fifth is the least.
            (0..n).filter_map(|b| past(CPU, b)).fold(0.2, f32::max)
        } else {
            (0..n).map(|b| lines.iter().filter_map(|l| past(l.0, b)).sum::<f32>()).fold(64.0 * 1024.0, f32::max)
        };
        for back in 0..n {
            let x = r.right() - step * (back + 1) as f32 + (step - w);
            // Nothing measured yet: a dot on the floor.
            let mut y = r.bottom();
            let sum: f32 = lines.iter().filter_map(|l| past(l.0, back)).sum();
            if sum / top * r.h < w {
                ui.scene.push_solid(Rect::new(x, r.bottom() - w, w, w), w * 0.5, lines[0].1.with_alpha(0.3));
                continue;
            }
            for (what, color) in lines {
                let h = (past(*what, back).unwrap_or(0.0) / top).min(1.0) * r.h;
                if h >= 1.0 {
                    ui.scene.push_solid(Rect::new(x, y - h, w, h), (w * 0.5).min(h * 0.5), *color);
                    y -= h;
                }
            }
        }
    }

    /// The picked card in detail.
    fn paint_detail(&mut self, ui: &mut Ui, r: Rect) {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        ui::pane(ui.scene, ui.theme, r, Corners::uniform(20.0 * s), ui.theme.card());
        let a = Rect::new(r.x + 16.0 * s, r.y + 12.0 * s, r.w - 32.0 * s, r.h - 24.0 * s);
        let left = Rect::new(a.x, a.y, a.w * 0.5 - 10.0 * s, a.h);
        let right = Rect::new(a.x + a.w * 0.5 + 10.0 * s, a.y, a.w * 0.5 - 10.0 * s, a.h);
        let m = self.read.memory;
        let facts: Vec<(String, String, Option<Color>)> = match self.card {
            0 => {
                // Every core a column.
                let n = self.read.cores.len().max(1) as f32;
                let gap = (6.0 * s).min(right.w / n * 0.3);
                let w = (right.w - gap * (n - 1.0)) / n;
                for (i, f) in self.read.cores.iter().enumerate() {
                    let b = Rect::new(right.x + (w + gap) * i as f32, right.y, w, right.h);
                    let radius = (w * 0.3).min(8.0 * s);
                    ui.scene.push_solid(b, radius, c.surface_variant.with_alpha(0.5));
                    let h = (b.h * f).max(radius * 2.0).min(b.h);
                    ui.scene.push_solid(Rect::new(b.x, b.bottom() - h, w, h), radius, c.primary);
                }
                let mut v = vec![(t("Cores").to_string(), self.read.cores.len().to_string(), None)];
                v.extend(self.read.heat.map(|h| (t("Temperature").to_string(), format!("{h:.0} °C"), None)));
                v.extend(self.read.watts.map(|w| (t("Whole computer draws").to_string(), format!("{w:.1} W"), None)));
                v.push((t("Processes").to_string(), self.read.procs.len().to_string(), None));
                v
            }
            1 => {
                self.graph(ui, right, &[(MEM, c.tertiary)], 45);
                let mut v = vec![
                    (t("Used").to_string(), format!("{} / {}", bytes(m.used as f64), bytes(m.total as f64)), Some(c.tertiary)),
                    (t("Files kept at hand").to_string(), bytes(m.cache as f64), None),
                ];
                if m.swap_all > 0 {
                    v.push((t("Swapped out").to_string(), format!("{} / {}", bytes(m.swap as f64), bytes(m.swap_all as f64)), None));
                }
                v
            }
            _ => {
                let (one, two, names) = if self.card == 2 { (DOWN, UP, ["Downloading", "Sending"]) } else { (READ, WRITE, ["Reading", "Writing"]) };
                self.graph(ui, right, &[(one, c.primary), (two, c.tertiary)], 45);
                vec![
                    (t(names[0]).to_string(), format!("{}/s", bytes(self.read.now(one) as f64)), Some(c.primary)),
                    (t(names[1]).to_string(), format!("{}/s", bytes(self.read.now(two) as f64)), Some(c.tertiary)),
                ]
            }
        };
        let step = (left.h / facts.len().max(1) as f32).min(28.0 * s);
        for (i, (name, value, dot)) in facts.into_iter().enumerate() {
            let y = left.y + step * (i as f32 + 0.5);
            let mut x = left.x;
            if let Some(d) = dot {
                ui.scene.push_solid(Rect::new(x, y - 4.0 * s, 8.0 * s, 8.0 * s), 4.0 * s, d);
                x += 14.0 * s;
            }
            let w = kit::text_width(ui, &value, ui::BOLD, 13.0);
            let name = ui::fit(ui, &name, ui::REGULAR, 13.0, left.right() - x - w - 10.0 * s);
            ui::label(ui, &name, ui::REGULAR, 13.0, x, y, c.on_surface_variant, left);
            ui::label(ui, &value, ui::BOLD, 13.0, left.right() - w, y, c.on_surface, left);
        }
    }

    fn paint_list(&mut self, ui: &mut Ui, area: Rect) {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        // Heads of the columns: pressing one sorts by it.
        let head = Rect::new(area.x, area.y, area.w, 30.0 * s);
        let (cpu_x, mem_x) = (area.right() - 104.0 * s, area.right() - 18.0 * s);
        for (name, by, right) in [("Name", By::Name, None), ("Processor", By::Cpu, Some(cpu_x)), ("Memory", By::Mem, Some(mem_x))] {
            let on = self.by == by;
            let w = kit::text_width(ui, t(name), ui::BOLD, 12.5);
            let x = right.map_or(area.x + 18.0 * s, |r| r - w);
            ui::label(ui, t(name), ui::BOLD, 12.5, x, head.y + head.h * 0.5, if on { c.primary } else { c.on_surface_variant }, head);
            self.hits.add(Rect::new(x - 10.0 * s, head.y, w + 20.0 * s, head.h), Hit::By(by));
        }
        let list = Rect::new(area.x, head.bottom(), area.w, area.bottom() - head.bottom());
        let (row, sub, gap) = (48.0 * s, 34.0 * s, 3.0 * s);
        let height: f32 = self.groups.iter().map(|g| row + gap + if self.open.contains(&g.key) { g.procs.len() as f32 * (sub + gap) } else { 0.0 }).sum();
        self.scroll.fit(list, height);
        self.hovering = ui.hovered(list);
        if self.groups.is_empty() {
            ui::label_centered(ui, t("Nothing found"), ui::REGULAR, 14.0, Rect::new(list.x, list.y, list.w, 80.0 * s), c.on_surface_variant);
        }
        let n = self.groups.len();
        let mut y = list.y - self.scroll.at;
        let mark = ui.scene.cmds.len();
        for i in 0..n {
            let g = self.groups[i].clone();
            let r = Rect::new(list.x, y, list.w, row);
            y += row + gap;
            let open = self.open.contains(&g.key);
            if r.bottom() > list.y && r.y < list.bottom() {
                let on = self.pick == Some(Pick::App(g.key.clone()));
                let id = format!("g:{}", g.key);
                let hov = ui.hover_mix(&id, r) * ui.hovered(list) as u8 as f32;
                // The fuller the row, the more of the processor it takes.
                let bg = if on { c.secondary_container } else { ui.theme.card().mix(c.container_highest, hov * 0.7) };
                leafy_shell::pane(ui.scene, ui.theme, r, ui::row_corners(i, n, 18.0 * s, 5.0 * s), bg);
                let size = 30.0 * s;
                let ic = Rect::new(r.x + 12.0 * s, r.y + (row - size) * 0.5, size, size);
                match (!g.icon.is_empty()).then(|| self.icons.get(&g.icon)).flatten() {
                    Some(img) => {
                        ui.scene.push_image(ic, 0.0, img);
                    }
                    None => {
                        ui.scene.push_solid(ic, size * 0.3, c.surface_variant);
                        let first: String = g.name.chars().find(|c| c.is_alphanumeric()).into_iter().flat_map(char::to_uppercase).collect();
                        ui::label_centered(ui, &first, ui::BOLD, 14.0, ic, c.on_surface_variant);
                    }
                }
                let mut x = ic.right() + 12.0 * s;
                let mid = r.y + row * 0.5;
                let fg = if on { c.on_secondary_container } else { c.on_surface };
                let room = cpu_x - 70.0 * s - x - if g.procs.len() > 1 { 56.0 * s } else { 0.0 };
                let name = ui::fit(ui, &if g.paused { format!("{} · {}", g.name, t("paused")) } else { g.name.clone() }, ui::BOLD, 14.0, room);
                x = ui::label(ui, &name, ui::BOLD, 14.0, x, mid, if g.paused { fg.with_alpha(0.6) } else { fg }, list);
                self.hits.add_in(r, list, Hit::App(g.key.clone()));
                if g.procs.len() > 1 {
                    let count = g.procs.len().to_string();
                    let b = Rect::new(x + 8.0 * s, mid - 13.0 * s, kit::text_width(ui, &count, ui::BOLD, 12.0) + 34.0 * s, 26.0 * s);
                    let hov = ui.hover_mix(&format!("{id}:n"), b);
                    leafy_shell::pane(ui.scene, ui.theme, b, leafy_render::Corners::uniform(b.h * if open { 0.3 } else { 0.5 }), ui.theme.control().mix(c.container_highest, hov));
                    ui::label(ui, &count, ui::BOLD, 12.0, b.x + 10.0 * s, mid, fg, list);
                    ui::icon(ui, Rect::new(b.right() - 21.0 * s, b.y, 14.0 * s, b.h), if open { leafy_apps::icon::CARET_UP } else { glyph::CARET_RIGHT }, 12.0, fg);
                    self.hits.add_in(b, list, Hit::Open(g.key.clone()));
                }
                self.numbers(ui, g.cpu, g.mem, (cpu_x, mem_x, mid), fg, list);
            }
            if !open {
                continue;
            }
            for p in &g.procs {
                let p = self.read.procs[*p].clone();
                let r = Rect::new(list.x + 30.0 * s, y, list.w - 30.0 * s, sub);
                y += sub + gap;
                if r.bottom() < list.y || r.y > list.bottom() {
                    continue;
                }
                let on = self.pick == Some(Pick::One(p.pid, p.start));
                let hov = ui.hover_mix(&format!("p:{}", p.pid), r) * ui.hovered(list) as u8 as f32;
                leafy_shell::pane(ui.scene, ui.theme, r, leafy_render::Corners::uniform(8.0 * s), if on { c.secondary_container } else { ui.theme.card().with_alpha(0.3).mix(c.container_highest, hov * 0.6) });
                let mid = r.y + sub * 0.5;
                let fg = if on { c.on_secondary_container } else { c.on_surface_variant };
                let x = ui::label(ui, &p.pid.to_string(), ui::BOLD, 12.0, r.x + 12.0 * s, mid, fg, list) + 10.0 * s;
                let command = ui::fit(ui, &p.command, ui::REGULAR, 12.0, cpu_x - 60.0 * s - x);
                ui::label(ui, &command, ui::REGULAR, 12.0, x, mid, fg, list);
                self.numbers(ui, p.cpu, p.mem, (cpu_x, mem_x, mid), fg, list);
                self.hits.add_in(r, list, Hit::One(p.pid));
            }
        }
        ui.scene.clip_from(mark, list);
        self.scroll.bar(ui);
    }

    fn numbers(&self, ui: &mut Ui, cpu: f32, mem: u64, at: (f32, f32, f32), fg: Color, clip: Rect) {
        let c = &ui.theme.roles;
        let share = cpu * 100.0;
        // What works hard stands out.
        let hot = c.on_surface_variant.mix(c.primary, (cpu * 6.0).min(1.0));
        let color = if share >= 0.05 { hot } else { fg.with_alpha(0.5) };
        let text = if share >= 9.95 { format!("{share:.0}%") } else { format!("{share:.1}%") };
        let w = kit::text_width(ui, &text, ui::BOLD, 13.0);
        ui::label(ui, &text, ui::BOLD, 13.0, at.0 - w, at.2, color, clip);
        let text = bytes(mem as f64);
        let w = kit::text_width(ui, &text, ui::BOLD, 13.0);
        ui::label(ui, &text, ui::BOLD, 13.0, at.1 - w, at.2, fg, clip);
    }

    /// What can be done with the picked app.
    fn paint_actions(&mut self, ui: &mut Ui, r: Rect) {
        let s = ui.scale;
        let c = ui.theme.roles.clone();
        ui::pane(ui.scene, ui.theme, r, Corners::uniform(20.0 * s), ui.theme.card());
        let paused = self.picked_group().is_some_and(|g| g.paused);
        let ours = !self.picked().is_empty();
        let sure = |h: Hit| self.armed.as_ref().is_some_and(|(a, at)| *a == h && at.elapsed() < Duration::from_secs(4));
        let (end, force) = (sure(Hit::End), sure(Hit::Force));
        let mut x = r.right() - 10.0 * s;
        if ours {
            for (hit, name, on) in [
                (Hit::Force, if force { "Sure: force it" } else { "Force" }, force),
                (Hit::End, if end { "Sure: end it" } else { "End it" }, true),
                (Hit::Pause, if paused { "Resume" } else { "Pause" }, false),
            ] {
                let w = kit::text_width(ui, t(name), ui::BOLD, 14.0) + 32.0 * s;
                x -= w;
                let b = Rect::new(x, r.y + (r.h - 38.0 * s) * 0.5, w, 38.0 * s);
                ui::pill_button(ui, name, b, None, t(name), on);
                self.hits.add(b, hit);
                x -= 6.0 * s;
            }
        }
        let who = match (&self.pick, self.picked_group()) {
            (Some(Pick::One(pid, _)), Some(g)) => format!("{} · {pid}", g.name),
            (_, Some(g)) => g.name.clone(),
            _ => String::new(),
        };
        let note = if !ours { t("This one belongs to the system, not to you").to_string() } else { self.note.clone() };
        let room = x - r.x - 26.0 * s;
        let mid = r.y + r.h * 0.5;
        let who = ui::fit(ui, &who, ui::BOLD, 14.0, room);
        ui::label(ui, &who, ui::BOLD, 14.0, r.x + 18.0 * s, if note.is_empty() { mid } else { mid - 9.0 * s }, c.on_surface, r);
        let note = ui::fit(ui, &note, ui::REGULAR, 12.0, room);
        ui::label(ui, &note, ui::REGULAR, 12.0, r.x + 18.0 * s, mid + 10.0 * s, if end || force { c.error } else { c.on_surface_variant }, r);
    }
}

impl App for Monitor {
    fn app_id(&self) -> &'static str {
        "leafy-monitor"
    }
    fn title(&self) -> String {
        t("Task manager").into()
    }
    fn size(&self) -> (u32, u32) {
        (860, 720)
    }

    fn paint(&mut self, ui: &mut Ui, area: Rect) {
        self.icons.follow();
        self.hits.clear();
        let s = ui.scale;
        let pad = 16.0 * s;
        let body = Rect::new(area.x + pad, area.y + pad, area.w - 2.0 * pad, area.h - 2.0 * pad);
        let across = if body.w >= 620.0 * s { 4 } else { 2 };
        let gap = 8.0 * s;
        let (w, h) = ((body.w - gap * (across as f32 - 1.0)) / across as f32, if across == 4 { 104.0 * s } else { 92.0 * s });
        for i in 0..4 {
            let r = Rect::new(body.x + (w + gap) * (i % across) as f32, body.y + (h + gap) * (i / across) as f32, w, h);
            self.paint_card(ui, r, i);
        }
        let mut y = body.y + (h + gap) * (4 / across) as f32;
        // A short window has room for the list only.
        if body.bottom() - y > 420.0 * s {
            self.paint_detail(ui, Rect::new(body.x, y, body.w, 124.0 * s));
            y += 124.0 * s + gap;
        }
        y += 4.0 * s;
        let system = kit::text_width(ui, t("System too"), ui::BOLD, 13.0) + 24.0 * s;
        self.find.paint(ui, "find", Rect::new(body.x, y, body.w - system - 10.0 * s, 40.0 * s));
        let chip = kit::chip(ui, "all", body.right() - system, y + 4.0 * s, t("System too"), self.all);
        self.hits.add(chip, Hit::All);
        y += 46.0 * s;
        let mut list = Rect::new(body.x, y, body.w, body.bottom() - y);
        if self.pick.is_some() {
            list.h -= 64.0 * s;
            self.paint_actions(ui, Rect::new(body.x, body.bottom() - 56.0 * s, body.w, 56.0 * s));
        }
        self.paint_list(ui, list);
    }

    fn event(&mut self, cx: &mut Cx, _area: Rect, ev: &Ev) {
        if self.scroll.event(cx, ev) {
            return;
        }
        match ev {
            Ev::Down { x, y, button: BTN_LEFT } => {
                self.find.press(cx, *x, *y);
                self.pressed = self.hits.at(*x, *y);
                cx.redraw();
            }
            Ev::Up { x, y, button: BTN_LEFT } => {
                let from = self.pressed.take();
                if let Some(hit) = self.hits.at(*x, *y).filter(|h| Some(h) == from.as_ref() && !self.scroll.dragged()) {
                    self.act(cx, hit);
                }
                cx.redraw();
            }
            Ev::Move(..) | Ev::Leave => cx.redraw(),
            Ev::Key(k) => match k.sym {
                sym::ESCAPE if self.pick.is_some() => {
                    self.pick = None;
                    self.armed = None;
                    cx.redraw();
                }
                sym::DELETE if self.pick.is_some() => self.act(cx, if k.shift { Hit::Force } else { Hit::End }),
                sym::UP | sym::DOWN if !self.groups.is_empty() => {
                    let at = self.picked_group().and_then(|g| self.groups.iter().position(|x| x.key == g.key));
                    let i = match (at, k.sym == sym::DOWN) {
                        (None, _) => 0,
                        (Some(i), true) => (i + 1).min(self.groups.len() - 1),
                        (Some(i), false) => i.saturating_sub(1),
                    };
                    self.pick = Some(Pick::App(self.groups[i].key.clone()));
                    self.armed = None;
                    cx.redraw();
                }
                _ => {
                    self.find.focused = true;
                    if self.find.key(cx, k) {
                        self.scroll.at = 0.0;
                        self.regroup(true);
                        cx.redraw();
                    }
                }
            },
            _ => {}
        }
    }

    fn wakeup(&self) -> Option<Duration> {
        if self.armed.is_some() || self.icons.loading() {
            return Some(Duration::from_millis(250));
        }
        let due = self.read.last.map_or(Duration::from_millis(400), |l| self.every.saturating_sub(l.elapsed()));
        Some(due.max(Duration::from_millis(20)))
    }

    fn poll(&mut self) -> bool {
        let mut changed = self.icons.poll();
        if self.armed.as_ref().is_some_and(|(_, at)| at.elapsed() >= Duration::from_secs(4)) {
            self.armed = None;
            self.note.clear();
            changed = true;
        }
        if self.read.last.is_none_or(|l| l.elapsed() + Duration::from_millis(15) >= self.every) {
            self.read.read();
            self.regroup(!self.hovering);
            changed = true;
        }
        changed
    }

    fn closing(&mut self) {
        kit::keep(&self.mine, &[("monitor_all", leafy_core::appset::Change::On(self.all))]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_files_of_proc_are_understood() {
        let line = "812 (Web (x) Content) S 700 1 1 0 -1 4 9 0 0 0 150 50 0 0 20 0 9 0 123456 99 88";
        assert_eq!(read_stat(line), Some(('S', 700, 200, 123456)));
        assert_eq!(cpu_ticks("cpu  10 0 10 70 10 0 0 0 5 5\ncpu0 1 0 1 8 0 0 0 0\nintr 5"), vec![(20, 100), (2, 10)]);
        assert_eq!(net_bytes("Inter-|\n face |\n  lo: 9 0 0 0 0 0 0 0 9 0\nwlan0: 100 1 0 0 0 0 0 0 40 1", |n| n != "lo"), (100, 40));
        assert_eq!(disk_bytes("259 0 nvme0n1 1 0 4 0 1 0 2 0 0\n259 1 nvme0n1p1 1 0 4 0 1 0 2 0 0", |n| n == "nvme0n1"), (2048, 1024));
        let m = memory("MemTotal: 100 kB\nMemFree: 20 kB\nMemAvailable: 60 kB\nSwapTotal: 10 kB\nSwapFree: 4 kB\n");
        assert_eq!((m.used, m.cache, m.swap), (40 * 1024, 40 * 1024, 6 * 1024));
        assert_eq!((bytes(512.0), bytes(1536.0 * 1024.0), bytes(20.0 * 1024f64.powi(3))), ("512 B".into(), "1.5 MB".into(), "20 GB".into()));
    }

    #[test]
    fn processes_get_a_sensible_name() {
        assert_eq!(key_of(&["/usr/lib/firefox/firefox", "-contentproc"], "Web"), "firefox");
        assert_eq!(key_of(&["/usr/bin/python3.13", "-I", "/opt/tool/run.py"], "python3"), "run.py");
        assert_eq!(key_of(&["/x/leafy-app", "music"], "leafy-app"), "leafy-music");
        assert_eq!(key_of(&["-zsh"], "zsh"), "zsh");
        assert_eq!(key_of(&["sshd: user [priv]"], "sshd"), "sshd:");
    }

    #[test]
    fn it_sees_and_ends_only_the_picked_process() {
        // Our own two children: one is ended, the other lives on.
        let mut a = std::process::Command::new("sleep").arg("61").spawn().unwrap();
        let mut b = std::process::Command::new("sleep").arg("62").spawn().unwrap();
        let mut m = Monitor::new();
        m.read.read();
        m.regroup(true);
        let pid = a.id() as i32;
        let start = m.read.procs.iter().find(|p| p.pid == pid).unwrap().start;
        m.pick = Some(Pick::One(pid, start + 1));
        m.signal(SIGTERM);
        std::thread::sleep(Duration::from_millis(50));
        assert!(a.try_wait().unwrap().is_none(), "another process with that number is left alone");
        m.pick = Some(Pick::One(pid, start));
        m.signal(SIGTERM);
        assert!(!a.wait().unwrap().success());
        assert!(b.try_wait().unwrap().is_none());
        let _ = (b.kill(), b.wait());
    }
}
