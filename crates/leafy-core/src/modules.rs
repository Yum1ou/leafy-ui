//! Lazy module registry.
//!
//! Every piece of live system data (clock, battery, network, audio, media,
//! tray, power) is a module. Modules are created on first use and destroyed
//! again after a period with no subscribers — that is what keeps LeafyUI's RSS
//! flat over a week instead of creeping. There is no background thread per
//! module and no self-referential timer: the shell polls the registry, and only
//! loaded modules with subscribers are polled.

use crate::config::ModuleConfig;
use std::time::{Duration, Instant};

/// The data a module exposes to the UI. Flat key/value keeps it renderable
/// without per-module widget code, and cheap to copy into IPC replies.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub rows: Vec<(String, String)>,
    /// 0..1 progress for bars/gauges, if the module has one.
    pub progress: Option<f32>,
}

impl Snapshot {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set(&mut self, key: &str, value: impl Into<String>) -> &mut Self {
        let value = value.into();
        if let Some(slot) = self.rows.iter_mut().find(|(k, _)| k == key) {
            slot.1 = value;
        } else {
            self.rows.push((key.to_string(), value));
        }
        self
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.rows
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }
}

/// A live data source. Implementors must be cheap to drop: `Drop` is the
/// unload path, so closing files/sockets there is mandatory.
pub trait Module: Send {
    fn kind(&self) -> &'static str;
    /// Refresh internal state. Returns `true` when the snapshot changed so the
    /// shell can skip a redraw and the GPU can stay idle.
    fn poll(&mut self) -> bool;
    fn snapshot(&self) -> &Snapshot;
    /// Bytes of heap the module holds, used for the memory budget and for the
    /// `leafyctl modules` report.
    fn heap_bytes(&self) -> usize {
        0
    }
}

pub type Factory = Box<dyn Fn(&ModuleConfig) -> Box<dyn Module> + Send + Sync>;

struct Slot {
    kind: &'static str,
    factory: Factory,
    config: ModuleConfig,
    instance: Option<Box<dyn Module>>,
    subscribers: u32,
    /// When the last subscriber left; `None` while subscribed.
    idle_since: Option<Instant>,
    last_poll: Option<Instant>,
    polls: u64,
    loads: u64,
}

/// Registry statistics for `leafyctl modules`.
#[derive(Clone, Copy, Debug, Default)]
pub struct Stats {
    pub loaded: usize,
    pub registered: usize,
    pub heap_bytes: usize,
    pub polls: u64,
    pub loads: u64,
}

pub struct Registry {
    slots: Vec<Slot>,
    /// Hard cap: when exceeded, idle modules are evicted even if subscribed.
    budget_bytes: usize,
}

impl Registry {
    pub fn new(budget_bytes: usize) -> Self {
        Self {
            slots: Vec::new(),
            budget_bytes,
        }
    }

    /// Register a module kind. Re-registering replaces the factory but keeps a
    /// live instance, so a config reload does not flicker widgets.
    pub fn register(&mut self, kind: &'static str, config: ModuleConfig, factory: Factory) {
        if let Some(slot) = self.slots.iter_mut().find(|s| s.kind == kind) {
            slot.factory = factory;
            slot.config = config;
        } else {
            self.slots.push(Slot {
                kind,
                factory,
                config,
                instance: None,
                subscribers: 0,
                idle_since: None,
                last_poll: None,
                polls: 0,
                loads: 0,
            });
        }
    }

    pub fn is_registered(&self, kind: &str) -> bool {
        self.slots.iter().any(|s| s.kind == kind)
    }

    pub fn is_loaded(&self, kind: &str) -> bool {
        self.slots
            .iter()
            .find(|s| s.kind == kind)
            .map_or(false, |s| s.instance.is_some())
    }

    /// Subscribe a widget to a module, instantiating it on first use.
    /// Returns `false` when the kind is unknown or disabled.
    pub fn subscribe(&mut self, kind: &str) -> bool {
        let Some(slot) = self.slots.iter_mut().find(|s| s.kind == kind) else {
            return false;
        };
        if !slot.config.enabled {
            return false;
        }
        slot.subscribers = slot.subscribers.saturating_add(1);
        slot.idle_since = None;
        if slot.instance.is_none() {
            slot.instance = Some((slot.factory)(&slot.config));
            slot.loads += 1;
            slot.last_poll = None;
        }
        true
    }

    pub fn unsubscribe(&mut self, kind: &str) {
        self.unsubscribe_n(kind, 1);
    }

    pub fn unsubscribe_n(&mut self, kind: &str, n: u32) {
        if let Some(slot) = self.slots.iter_mut().find(|s| s.kind == kind) {
            slot.subscribers = slot.subscribers.saturating_sub(n);
            if slot.subscribers == 0 {
                slot.idle_since = Some(Instant::now());
            }
        }
    }

    pub fn subscribers(&self, kind: &str) -> u32 {
        self.slots
            .iter()
            .find(|s| s.kind == kind)
            .map_or(0, |s| s.subscribers)
    }

    pub fn snapshot(&self, kind: &str) -> Option<&Snapshot> {
        self.slots
            .iter()
            .find(|s| s.kind == kind)
            .and_then(|s| s.instance.as_ref())
            .map(|m| m.snapshot())
    }

    /// Poll only modules that someone is looking at.
    ///
    /// Returns the set of kinds whose data changed. The caller redraws only
    /// those regions, which is why a ticking clock does not cause a full-screen
    /// composite.
    pub fn poll(&mut self, now: Instant) -> Vec<&'static str> {
        let mut changed = Vec::new();
        for slot in &mut self.slots {
            if slot.subscribers == 0 {
                continue;
            }
            let interval = Duration::from_millis(slot.config.interval_ms.max(50) as u64);
            let due = slot
                .last_poll
                .map_or(true, |last| now.saturating_duration_since(last) >= interval);
            if !due {
                continue;
            }
            slot.last_poll = Some(now);
            slot.polls += 1;
            if let Some(instance) = slot.instance.as_mut() {
                if instance.poll() {
                    changed.push(slot.kind);
                }
            }
        }
        changed
    }

    /// Unload modules that have been unseen for their configured idle time.
    /// Returns the kinds that were freed.
    pub fn collect(&mut self, now: Instant) -> Vec<&'static str> {
        let mut freed = Vec::new();
        for slot in &mut self.slots {
            if slot.subscribers > 0 {
                continue;
            }
            let Some(idle_since) = slot.idle_since else {
                continue;
            };
            if slot.instance.is_none() {
                continue;
            }
            let limit = Duration::from_secs(slot.config.idle_unload_secs as u64);
            if limit.is_zero() || now.saturating_duration_since(idle_since) >= limit {
                slot.instance = None;
                slot.last_poll = None;
                freed.push(slot.kind);
            }
        }
        freed
    }

    /// Evict idle modules until the heap budget is respected, oldest first.
    /// Subscribed modules are never evicted; the UI must stay correct.
    pub fn enforce_budget(&mut self) -> usize {
        let mut freed = 0;
        while self.stats().heap_bytes > self.budget_bytes {
            let victim = self
                .slots
                .iter()
                .enumerate()
                .filter(|(_, s)| s.instance.is_some() && s.subscribers == 0)
                .min_by_key(|(_, s)| s.idle_since)
                .map(|(i, _)| i);
            let Some(index) = victim else {
                break;
            };
            self.slots[index].instance = None;
            self.slots[index].last_poll = None;
            freed += 1;
        }
        freed
    }

    /// Drop every instance; used when the compositor releases its GPU/session
    /// (VT switch away, screen locked, suspend).
    pub fn unload_all(&mut self) -> usize {
        let mut freed = 0;
        for slot in &mut self.slots {
            if slot.instance.take().is_some() {
                freed += 1;
            }
            slot.last_poll = None;
            if slot.subscribers == 0 {
                slot.idle_since = Some(Instant::now());
            }
        }
        freed
    }

    pub fn stats(&self) -> Stats {
        let loaded = self.slots.iter().filter(|s| s.instance.is_some()).count();
        let heap_bytes = self
            .slots
            .iter()
            .filter_map(|s| s.instance.as_ref())
            .map(|m| m.heap_bytes())
            .sum();
        Stats {
            loaded,
            registered: self.slots.len(),
            heap_bytes,
            polls: self.slots.iter().map(|s| s.polls).sum(),
            loads: self.slots.iter().map(|s| s.loads).sum(),
        }
    }

    /// Names of loaded modules, for IPC.
    pub fn loaded_kinds(&self) -> Vec<&'static str> {
        self.slots
            .iter()
            .filter(|s| s.instance.is_some())
            .map(|s| s.kind)
            .collect()
    }

    pub fn slots(&self) -> impl Iterator<Item = (&'static str, bool, u32)> + '_ {
        self.slots
            .iter()
            .map(|s| (s.kind, s.instance.is_some(), s.subscribers))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    struct Counter {
        kind: &'static str,
        alive: Arc<AtomicUsize>,
        value: Snapshot,
        ticks: u32,
    }

    impl Module for Counter {
        fn kind(&self) -> &'static str {
            self.kind
        }
        fn poll(&mut self) -> bool {
            self.ticks += 1;
            self.value.set("n", self.ticks.to_string());
            true
        }
        fn snapshot(&self) -> &Snapshot {
            &self.value
        }
        fn heap_bytes(&self) -> usize {
            512
        }
    }

    impl Drop for Counter {
        fn drop(&mut self) {
            self.alive.fetch_sub(1, Ordering::SeqCst);
        }
    }

    fn registry_with(kind: &'static str) -> (Registry, Arc<AtomicUsize>) {
        let alive = Arc::new(AtomicUsize::new(0));
        let mut reg = Registry::new(1 << 20);
        let a = alive.clone();
        reg.register(
            kind,
            ModuleConfig::new(kind),
            Box::new(move |_| {
                a.fetch_add(1, Ordering::SeqCst);
                Box::new(Counter {
                    kind,
                    alive: a.clone(),
                    value: Snapshot::new(),
                    ticks: 0,
                })
            }),
        );
        (reg, alive)
    }

    #[test]
    fn lazy_loads_on_subscribe() {
        let (mut reg, alive) = registry_with("clock");
        assert!(!reg.is_loaded("clock"));
        assert_eq!(alive.load(Ordering::SeqCst), 0);
        assert!(reg.subscribe("clock"));
        assert!(reg.is_loaded("clock"));
        assert_eq!(alive.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn refcounts_subscribers() {
        let (mut reg, _) = registry_with("clock");
        reg.subscribe("clock");
        reg.subscribe("clock");
        assert_eq!(reg.subscribers("clock"), 2);
        reg.unsubscribe("clock");
        assert!(reg.is_loaded("clock"));
        reg.unsubscribe("clock");
        assert_eq!(reg.subscribers("clock"), 0);
    }

    #[test]
    fn unloads_after_idle_timeout() {
        let (mut reg, alive) = registry_with("battery");
        reg.subscribe("battery");
        reg.unsubscribe("battery");
        // Default idle timeout is 60 s.
        let freed = reg.collect(Instant::now() + Duration::from_secs(61));
        assert_eq!(freed, vec!["battery"]);
        assert_eq!(alive.load(Ordering::SeqCst), 0);
        assert!(!reg.is_loaded("battery"));
    }

    #[test]
    fn does_not_unload_while_subscribed() {
        let (mut reg, _) = registry_with("battery");
        reg.subscribe("battery");
        let freed = reg.collect(Instant::now() + Duration::from_secs(3600));
        assert!(freed.is_empty());
    }

    #[test]
    fn idle_unload_zero_means_immediately() {
        let alive = Arc::new(AtomicUsize::new(0));
        let mut reg = Registry::new(1 << 20);
        let a = alive.clone();
        let mut cfg = ModuleConfig::new("tray");
        cfg.idle_unload_secs = 0;
        reg.register(
            "tray",
            cfg,
            Box::new(move |_| {
                a.fetch_add(1, Ordering::SeqCst);
                Box::new(Counter {
                    kind: "tray",
                    alive: a.clone(),
                    value: Snapshot::new(),
                    ticks: 0,
                })
            }),
        );
        reg.subscribe("tray");
        reg.unsubscribe("tray");
        assert_eq!(reg.collect(Instant::now()).len(), 1);
        assert_eq!(alive.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn reload_keeps_instance() {
        let (mut reg, alive) = registry_with("network");
        reg.subscribe("network");
        reg.register(
            "network",
            ModuleConfig::new("network"),
            Box::new(|_| unreachable!()),
        );
        assert!(reg.is_loaded("network"));
        assert_eq!(alive.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn polls_only_subscribed_and_respects_interval() {
        let (mut reg, _) = registry_with("clock");
        let now = Instant::now();
        assert!(
            reg.poll(now).is_empty(),
            "unsubscribed module must not poll"
        );
        reg.subscribe("clock");
        let changed = reg.poll(now);
        assert_eq!(changed, vec!["clock"]);
        // Default interval 1000 ms: an immediate second poll is skipped.
        assert!(reg.poll(now).is_empty());
        assert_eq!(reg.poll(now + Duration::from_millis(1000)), vec!["clock"]);
        assert_eq!(reg.snapshot("clock").unwrap().get("n"), Some("2"));
    }

    #[test]
    fn budget_evicts_idle_first() {
        let (mut reg, _) = registry_with("a");
        reg.register(
            "b",
            ModuleConfig::new("b"),
            Box::new(|_| {
                Box::new(Counter {
                    kind: "b",
                    alive: Arc::new(AtomicUsize::new(0)),
                    value: Snapshot::new(),
                    ticks: 0,
                })
            }),
        );
        reg.subscribe("a");
        reg.subscribe("b");
        reg.unsubscribe("a");
        let mut reg = Registry::new(600);
        // Rebuild with a small budget: both loaded, one subscribed.
        reg.register(
            "a",
            ModuleConfig::new("a"),
            Box::new(|_| {
                Box::new(Counter {
                    kind: "a",
                    alive: Arc::new(AtomicUsize::new(0)),
                    value: Snapshot::new(),
                    ticks: 0,
                })
            }),
        );
        reg.register(
            "b",
            ModuleConfig::new("b"),
            Box::new(|_| {
                Box::new(Counter {
                    kind: "b",
                    alive: Arc::new(AtomicUsize::new(0)),
                    value: Snapshot::new(),
                    ticks: 0,
                })
            }),
        );
        reg.subscribe("a");
        reg.subscribe("b");
        reg.unsubscribe("b");
        let freed = reg.enforce_budget();
        assert_eq!(freed, 1);
        assert!(reg.is_loaded("a"), "subscribed module must survive");
        assert!(!reg.is_loaded("b"));
    }

    #[test]
    fn unload_all_is_idempotent() {
        let (mut reg, alive) = registry_with("x");
        reg.subscribe("x");
        assert_eq!(reg.unload_all(), 1);
        assert_eq!(reg.unload_all(), 0);
        assert_eq!(alive.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn unknown_module_is_refused() {
        let (mut reg, _) = registry_with("x");
        assert!(!reg.subscribe("nope"));
        assert!(reg.snapshot("nope").is_none());
    }

    #[test]
    fn stats_report_loads_and_heap() {
        let (mut reg, _) = registry_with("x");
        reg.subscribe("x");
        let s = reg.stats();
        assert_eq!(s.loaded, 1);
        assert_eq!(s.loads, 1);
        assert_eq!(s.heap_bytes, 512);
    }
}
