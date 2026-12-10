//! Concrete modules backed by sysfs/procfs.
//!
//! Each one reads a tiny file on poll and keeps its snapshot in a flat buffer.
//! No threads, no watchers, no inotify handles: when the registry unloads a
//! module, `Drop` closes nothing because nothing stays open. Paths are
//! injectable so tests never depend on the host hardware.

use leafy_core::config::ModuleConfig;
use leafy_core::modules::{Module, Registry, Snapshot};
use std::path::PathBuf;

pub const BATTERY: &str = "battery";
pub const NETWORK: &str = "network";
pub const AUDIO: &str = "audio";

pub struct BatteryModule {
    capacity_path: PathBuf,
    status_path: PathBuf,
    snapshot: Snapshot,
    last_state: (String, String),
}

impl BatteryModule {
    pub fn new(capacity_path: PathBuf, status_path: PathBuf) -> Self {
        Self {
            capacity_path,
            status_path,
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
                return Some(Self::new(base.join("capacity"), base.join("status")));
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

pub struct NetModule {
    state_path: PathBuf,
    snapshot: Snapshot,
    last: String,
}

impl NetModule {
    pub fn new(state_path: PathBuf) -> Self {
        Self {
            state_path,
            snapshot: Snapshot::new(),
            last: String::new(),
        }
    }

    /// Pick a physical interface (the one with the default route is usually
    /// `wlan0`/`enp*`; taking the first non-loopback is enough and costs one
    /// directory read).
    pub fn discover() -> Option<Self> {
        let entries = std::fs::read_dir("/sys/class/net").ok()?;
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name == "lo" || name.starts_with("veth") || name.starts_with("docker") {
                continue;
            }
            return Some(Self::new(entry.path().join("operstate")));
        }
        None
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
        if self.last == state {
            return false;
        }
        self.last = state.clone();
        self.snapshot
            .set("state", state)
            .set("online", if online { "1" } else { "0" });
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
/// Polling spawns one short-lived process per poll interval — same policy as
/// the compositor's `playerctl` watcher; missing binary = stable zeros.
pub struct AudioStub {
    snapshot: Snapshot,
}

impl Default for AudioStub {
    fn default() -> Self {
        let mut snapshot = Snapshot::new();
        snapshot.set("volume", "0").set("muted", "1");
        Self { snapshot }
    }
}

impl Module for AudioStub {
    fn kind(&self) -> &'static str {
        AUDIO
    }
    fn poll(&mut self) -> bool {
        let out = std::process::Command::new("wpctl").args(["get-volume", "@DEFAULT_AUDIO_SINK@"]).output();
        let Ok(out) = out else { return false };
        if !out.status.success() { return false; }
        let text = String::from_utf8_lossy(&out.stdout);
        // wpctl prints: "Volume: 0.62" or "Volume: 0.62 [MUTED]"
        let muted = text.contains("[MUTED]");
        let vol = text.split_whitespace().last().and_then(|t| t.parse::<f32>().ok()).unwrap_or(0.0);
        let pct = ((vol * 100.0).round() as i32).clamp(0, 100).to_string();
        let changed = self.snapshot.get("volume") != Some(pct.as_str()) || self.snapshot.get("muted") != Some(if muted { "1" } else { "0" });
        if changed {
            self.snapshot.set("volume", pct).set("muted", if muted { "1" } else { "0" });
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
        Self::new(self.capacity_path.clone(), self.status_path.clone())
    }
}

impl NetModule {
    fn clone_shallow(&self) -> Self {
        Self::new(self.state_path.clone())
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
