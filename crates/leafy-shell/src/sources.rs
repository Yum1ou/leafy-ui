//! Concrete modules backed by sysfs/procfs.
//!
//! Each one reads a tiny file on poll and keeps its snapshot in a flat buffer.
//! No watchers, no inotify handles: when the registry unloads a module,
//! `Drop` closes nothing because nothing stays open. The one exception is
//! audio, which needs a helper process and therefore a small worker thread
//! (it stops when the module is dropped). Paths are
//! injectable so tests never depend on the host hardware.

use leafy_core::config::ModuleConfig;
use leafy_core::modules::{Module, Registry, Snapshot};
use leafy_core::proc::run_capture;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const BATTERY: &str = "battery";
pub const NETWORK: &str = "network";
pub const AUDIO: &str = "audio";

pub struct BatteryModule {
    capacity_path: PathBuf,
    status_path: PathBuf,
    /// `online` of the chargers. Some firmware says "Discharging" now and
    /// then with the charger in and the battery full.
    mains: Vec<PathBuf>,
    snapshot: Snapshot,
    last_state: (String, String),
}

impl BatteryModule {
    pub fn new(capacity_path: PathBuf, status_path: PathBuf) -> Self {
        Self {
            capacity_path,
            status_path,
            mains: Vec::new(),
            snapshot: Snapshot::new(),
            last_state: (String::new(), String::new()),
        }
    }

    /// Locate the first battery under sysfs; `None` on desktops.
    pub fn discover() -> Option<Self> {
        let entries = std::fs::read_dir("/sys/class/power_supply").ok()?;
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with("BAT") {
                let base = entry.path();
                let mut found = Self::new(base.join("capacity"), base.join("status"));
                found.mains = chargers();
                return Some(found);
            }
        }
        None
    }
}

impl Module for BatteryModule {
    fn kind(&self) -> &'static str {
        BATTERY
    }

    fn poll(&mut self) -> bool {
        let capacity = std::fs::read_to_string(&self.capacity_path)
            .ok()
            .and_then(|s| s.trim().parse::<u8>().ok())
            .unwrap_or(0)
            .min(100);
        let status = std::fs::read_to_string(&self.status_path)
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|_| "Unknown".to_string());
        let plugged = || self.mains.iter().any(|p| std::fs::read_to_string(p).is_ok_and(|s| s.trim() == "1"));
        let status = match status.as_str() {
            "Discharging" | "Unknown" | "Not charging" if plugged() => if capacity >= 95 { "Full" } else { "Not charging" }.to_string(),
            _ => status,
        };
        if self.last_state.0 == capacity.to_string() && self.last_state.1 == status {
            return false;
        }
        self.last_state = (capacity.to_string(), status.clone());
        self.snapshot
            .set("capacity", capacity.to_string())
            .set("status", status);
        self.snapshot.progress = Some(capacity as f32 / 100.0);
        true
    }

    fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    fn heap_bytes(&self) -> usize {
        self.snapshot
            .rows
            .iter()
            .map(|(k, v)| k.len() + v.len() + 16)
            .sum::<usize>()
            + 128
    }
}

/// `online` files of what charges the battery.
fn chargers() -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir("/sys/class/power_supply") else { return Vec::new() };
    entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| std::fs::read_to_string(p.join("type")).is_ok_and(|t| matches!(t.trim(), "Mains" | "USB")))
        .map(|p| p.join("online"))
        .collect()
}

pub struct NetModule {
    state_path: PathBuf,
    /// Interface name, to find its row in `/proc/net/wireless`.
    iface: String,
    /// `/proc/net/wireless` for a Wi-Fi interface, `None` for a wired one.
    wireless: Option<PathBuf>,
    snapshot: Snapshot,
    last: String,
}

/// Signal level in dBm of `iface` from `/proc/net/wireless`
/// (`wlan0: 0000   58.  -52.  -256 ...`: status, link quality, level, noise).
pub fn parse_wireless(text: &str, iface: &str) -> Option<i32> {
    for line in text.lines().skip(2) {
        let (name, rest) = line.split_once(':')?;
        if name.trim() != iface {
            continue;
        }
        let level: f32 = rest.split_whitespace().nth(2)?.trim_end_matches('.').parse().ok()?;
        // Some drivers report an unsigned byte: 256 - |dBm|.
        let level = if level > 0.0 { level - 256.0 } else { level };
        return Some(level as i32);
    }
    None
}

impl NetModule {
    pub fn new(state_path: PathBuf) -> Self {
        Self {
            state_path,
            iface: String::new(),
            wireless: None,
            snapshot: Snapshot::new(),
            last: String::new(),
        }
    }

    /// Also read the Wi-Fi signal of `iface` from `wireless`.
    pub fn with_wireless(mut self, iface: &str, wireless: PathBuf) -> Self {
        self.iface = iface.to_string();
        self.wireless = Some(wireless);
        self
    }

    /// Pick a physical interface (the one with the default route is usually
    /// `wlan0`/`enp*`; taking the first non-loopback is enough and costs one
    /// directory read).
    pub fn discover() -> Option<Self> {
        let entries = std::fs::read_dir("/sys/class/net").ok()?;
        let mut best: Option<(i32, Self)> = None;
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name == "lo" || name.starts_with("veth") || name.starts_with("docker") {
                continue;
            }
            let path = entry.path();
            let up = std::fs::read_to_string(path.join("operstate")).map_or(false, |s| s.trim() == "up");
            let wifi = path.join("wireless").is_dir();
            // A connected interface first, then Wi-Fi over wired.
            let rank = up as i32 * 2 + wifi as i32;
            if best.as_ref().map_or(true, |(r, _)| rank > *r) {
                let mut module = Self::new(path.join("operstate"));
                if wifi {
                    module = module.with_wireless(&name, PathBuf::from("/proc/net/wireless"));
                }
                best = Some((rank, module));
            }
        }
        best.map(|(_, m)| m)
    }
}

impl Module for NetModule {
    fn kind(&self) -> &'static str {
        NETWORK
    }

    fn poll(&mut self) -> bool {
        let state = std::fs::read_to_string(&self.state_path)
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|_| "down".to_string());
        let online = state == "up" || state == "unknown";
        // Wi-Fi bars 0..=4 (Android `calculateSignalLevel`), empty when wired.
        let signal = self
            .wireless
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|t| parse_wireless(&t, &self.iface))
            .filter(|_| online)
            .map(|dbm| crate::iconfont::wifi_level_from_rssi(dbm).to_string())
            .unwrap_or_default();
        let key = format!("{state}/{signal}");
        if self.last == key {
            return false;
        }
        self.last = key;
        self.snapshot
            .set("state", state)
            .set("online", if online { "1" } else { "0" })
            .set("wifi", if self.wireless.is_some() { "1" } else { "0" })
            .set("signal", signal);
        true
    }

    fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }

    fn heap_bytes(&self) -> usize {
        96
    }
}

/// Audio via `wpctl get-volume` when present (PipeWire/WirePlumber).
///
/// `wpctl` is a separate process, so a worker thread runs it and `poll` only
/// reads the latest answer — the frame thread never forks. The worker asks
/// again only when `pactl subscribe` reports a sink or server change; before,
/// it started `wpctl` every second all day. Without `pactl` it falls back to
/// asking every 2 s. Missing `wpctl` = stable zeros. The worker ends when the
/// module is dropped (at the next event or poll).
pub struct AudioStub {
    snapshot: Snapshot,
    shared: Arc<Mutex<AudioSlot>>,
    seen: u64,
}

#[derive(Default)]
struct AudioSlot {
    generation: u64,
    /// `(percent, muted)`; `None` = `wpctl` missing or failed.
    reading: Option<(i32, bool)>,
}

/// `pactl subscribe` lines that can change the volume shown: the sinks and
/// the server (default sink switched). Clients and streams come and go all
/// the time — our own `wpctl` is one — and must not trigger a new query.
pub fn is_volume_event(line: &str) -> bool {
    line.contains(" on sink #") || line.contains(" on server")
}

/// Parse `wpctl get-volume` output: "Volume: 0.62" or "Volume: 0.62 [MUTED]".
pub fn parse_wpctl_volume(text: &str) -> (i32, bool) {
    let muted = text.contains("[MUTED]");
    let vol = text
        .split_whitespace()
        .filter_map(|t| t.parse::<f32>().ok())
        .next()
        .unwrap_or(0.0);
    (((vol * 100.0).round() as i32).clamp(0, 100), muted)
}

impl Default for AudioStub {
    fn default() -> Self {
        let mut snapshot = Snapshot::new();
        snapshot.set("volume", "0").set("muted", "1");
        let shared = Arc::new(Mutex::new(AudioSlot::default()));
        let worker = shared.clone();
        let _ = std::thread::Builder::new().name("leafy-audio".into()).spawn(move || {
            let publish = |worker: &Arc<Mutex<AudioSlot>>| {
                let reading = run_capture(
                    Command::new("wpctl").args(["get-volume", "@DEFAULT_AUDIO_SINK@"]),
                    Duration::from_millis(1500),
                )
                .map(|text| parse_wpctl_volume(&text));
                if let Ok(mut slot) = worker.lock() {
                    slot.generation += 1;
                    slot.reading = reading;
                }
            };
            publish(&worker);
            while Arc::strong_count(&worker) > 1 {
                let Some(events) = leafy_core::proc::follow_lines(Command::new("pactl").arg("subscribe"), is_volume_event)
                else {
                    std::thread::sleep(Duration::from_secs(2));
                    publish(&worker);
                    continue;
                };
                loop {
                    match events.recv_timeout(Duration::from_secs(30)) {
                        Ok(_) => {
                            // A slider drag sends a burst: answer it once.
                            std::thread::sleep(Duration::from_millis(60));
                            while events.try_recv().is_ok() {}
                            publish(&worker);
                        }
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                    }
                    if Arc::strong_count(&worker) <= 1 {
                        return;
                    }
                }
                // `pactl` ended (sound server restarted): catch up, then listen again.
                std::thread::sleep(Duration::from_secs(2));
                publish(&worker);
            }
        });
        Self { snapshot, shared, seen: 0 }
    }
}

impl Module for AudioStub {
    fn kind(&self) -> &'static str {
        AUDIO
    }
    fn poll(&mut self) -> bool {
        let reading = match self.shared.lock() {
            Ok(slot) if slot.generation != self.seen => {
                self.seen = slot.generation;
                slot.reading
            }
            _ => return false,
        };
        let Some((pct, muted)) = reading else { return false };
        let pct = pct.to_string();
        let muted = if muted { "1" } else { "0" };
        let changed = self.snapshot.get("volume") != Some(pct.as_str()) || self.snapshot.get("muted") != Some(muted);
        if changed {
            self.snapshot.set("volume", pct).set("muted", muted);
        }
        changed
    }
    fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }
}

/// Register everything the shell can display. Only registered kinds can be
/// subscribed to by widgets, so an unused module costs zero bytes.
pub fn register(registry: &mut Registry, config: &ModuleConfig, kind: &str) {
    match kind {
        BATTERY => {
            if let Some(module) = BatteryModule::discover() {
                registry.register(
                    BATTERY,
                    config.clone(),
                    Box::new(move |_| Box::new(module.clone_shallow())),
                );
            }
        }
        NETWORK => {
            if let Some(module) = NetModule::discover() {
                registry.register(
                    NETWORK,
                    config.clone(),
                    Box::new(move |_| Box::new(module.clone_shallow())),
                );
            }
        }
        AUDIO => {
            registry.register(
                AUDIO,
                config.clone(),
                Box::new(|_| Box::new(AudioStub::default())),
            );
        }
        _ => {}
    }
}

// Factories need to construct a fresh module each load. Cloning the sysfs path
// is enough; the snapshot is rebuilt on first poll.
impl BatteryModule {
    fn clone_shallow(&self) -> Self {
        Self { mains: self.mains.clone(), ..Self::new(self.capacity_path.clone(), self.status_path.clone()) }
    }
}

impl NetModule {
    fn clone_shallow(&self) -> Self {
        let mut m = Self::new(self.state_path.clone());
        m.iface = self.iface.clone();
        m.wireless = self.wireless.clone();
        m
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn temp_file(name: &str, content: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "leafy-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let mut f = std::fs::File::create(&path).unwrap();
        f.write_all(content.as_bytes()).unwrap();
        path
    }

    #[test]
    fn wpctl_output_is_parsed() {
        assert_eq!(parse_wpctl_volume("Volume: 0.62\n"), (62, false));
        assert_eq!(parse_wpctl_volume("Volume: 0.35 [MUTED]\n"), (35, true));
        assert_eq!(parse_wpctl_volume("Volume: 1.20\n"), (100, false));
        assert_eq!(parse_wpctl_volume("garbage"), (0, false));
    }

    #[test]
    fn audio_poll_never_blocks_and_reports_changes_once() {
        // The constructor starts a worker; `poll` must return immediately
        // whatever the worker is doing (it only reads a mutex).
        let mut module = AudioStub::default();
        let start = std::time::Instant::now();
        for _ in 0..1000 {
            let _ = module.poll();
        }
        assert!(start.elapsed() < Duration::from_millis(250));
        // Inject a reading the way the worker would.
        {
            let mut slot = module.shared.lock().unwrap();
            slot.generation += 1_000;
            slot.reading = Some((42, true));
        }
        assert!(module.poll());
        assert_eq!(module.snapshot().get("volume"), Some("42"));
        assert_eq!(module.snapshot().get("muted"), Some("1"));
        assert!(!module.poll(), "same generation must not dirty the UI again");
    }

    #[test]
    fn battery_reports_capacity_and_change() {
        let cap = temp_file("bat-cap", "82\n");
        let status = temp_file("bat-status", "Discharging\n");
        let mut module = BatteryModule::new(cap.clone(), status.clone());
        assert!(module.poll());
        assert_eq!(module.snapshot().get("capacity"), Some("82"));
        assert_eq!(module.snapshot().progress, Some(0.82));
        assert!(!module.poll(), "unchanged data must not dirty the UI");
        std::fs::write(&cap, "81").unwrap();
        assert!(module.poll());
        assert_eq!(module.snapshot().get("capacity"), Some("81"));
        // The charger is in: whatever the battery makes of it, no change.
        let mains = temp_file("bat-mains", "1\n");
        module.mains = vec![mains.clone()];
        assert!(module.poll());
        assert_eq!(module.snapshot().get("status"), Some("Not charging"));
        std::fs::write(&status, "Unknown").unwrap();
        assert!(!module.poll(), "a flapping battery is not a charger plugged in and out");
        std::fs::write(&mains, "0").unwrap();
        std::fs::write(&status, "Discharging").unwrap();
        assert!(module.poll());
        assert_eq!(module.snapshot().get("status"), Some("Discharging"));
        let _ = std::fs::remove_file(mains);
        let _ = std::fs::remove_file(cap);
        let _ = std::fs::remove_file(status);
    }

    #[test]
    fn battery_survives_missing_files() {
        let mut module = BatteryModule::new(
            PathBuf::from("/nonexistent/capacity"),
            PathBuf::from("/nonexistent/status"),
        );
        assert!(module.poll());
        assert_eq!(module.snapshot().get("capacity"), Some("0"));
        assert_eq!(module.snapshot().get("status"), Some("Unknown"));
    }

    #[test]
    fn network_tracks_operstate() {
        let path = temp_file("net", "up\n");
        let mut module = NetModule::new(path.clone());
        assert!(module.poll());
        assert_eq!(module.snapshot().get("online"), Some("1"));
        std::fs::write(&path, "down").unwrap();
        assert!(module.poll());
        assert_eq!(module.snapshot().get("online"), Some("0"));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn network_reads_the_wifi_signal() {
        let table = "Inter-| sta-|   Quality        |   Discarded packets\n face | tus | link level noise |  nwid\n wlan0: 0000   58.  -52.  -256        0      0      0      0    259        0\n";
        assert_eq!(parse_wireless(table, "wlan0"), Some(-52));
        assert_eq!(parse_wireless(table, "wlan1"), None);
        assert_eq!(parse_wireless(&table.replace("-52.", "196."), "wlan0"), Some(-60));
        let state = temp_file("netw", "up\n");
        let wireless = temp_file("netw-proc", table);
        let mut module = NetModule::new(state.clone()).with_wireless("wlan0", wireless.clone());
        assert!(module.poll());
        assert_eq!(module.snapshot().get("signal"), Some("4"));
        std::fs::write(&wireless, table.replace("-52.", "-80.")).unwrap();
        assert!(module.poll(), "a weaker signal is a change");
        assert_eq!(module.snapshot().get("signal"), Some("1"));
        std::fs::write(&state, "down").unwrap();
        assert!(module.poll());
        assert_eq!(module.snapshot().get("signal"), Some(""));
        let _ = std::fs::remove_file(state);
        let _ = std::fs::remove_file(wireless);
    }

    #[test]
    fn audio_poll_settles() {
        let mut module = AudioStub::default();
        let _ = module.poll();
        assert!(!module.poll());
        assert!(matches!(module.snapshot().get("muted"), Some("0") | Some("1")));
    }

    #[test]
    fn registering_unknown_kind_is_a_noop() {
        let mut reg = Registry::new(1 << 20);
        register(&mut reg, &ModuleConfig::new("nope"), "nope");
        assert!(!reg.is_registered("nope"));
    }
}
