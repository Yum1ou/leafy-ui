//! Timers, pomodoro, stopwatch and alarms: one small file in the data
//! folder, which the Clock app (`leafy-app clock`), the bar's element and the
//! Control Center's tile all change. Times are kept as moments of the wall
//! clock, so nothing counts while nothing is shown and a restart loses
//! nothing. Only the shell asks [`Clock::due`], and rings.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

pub fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

pub fn file() -> PathBuf {
    crate::paths::data_dir().join("clock")
}

/// Counting down: the moment it ends, or what was left when it was paused.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Run {
    Until(i64),
    Paused(i64),
}

impl Run {
    pub fn left(self, now: i64) -> i64 {
        match self {
            Run::Until(t) => (t - now).max(0),
            Run::Paused(l) => l,
        }
    }

    pub fn paused(self) -> bool {
        matches!(self, Run::Paused(_))
    }

    pub fn toggled(self, now: i64) -> Run {
        match self {
            Run::Until(_) => Run::Paused(self.left(now)),
            Run::Paused(l) => Run::Until(now + l),
        }
    }

    fn text(self) -> String {
        match self {
            Run::Until(t) => format!("until {t}"),
            Run::Paused(l) => format!("paused {l}"),
        }
    }

    fn parse(how: &str, n: &str) -> Option<Run> {
        let n = n.parse().ok()?;
        match how {
            "until" => Some(Run::Until(n)),
            "paused" => Some(Run::Paused(n)),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Timer {
    /// Milliseconds.
    pub total: i64,
    pub run: Run,
    pub name: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Work,
    Break,
    LongBreak,
}

impl Phase {
    const ALL: [(Phase, &'static str); 3] = [(Phase::Work, "work"), (Phase::Break, "break"), (Phase::LongBreak, "long")];

    pub fn label(self) -> &'static str {
        match self {
            Phase::Work => "Work",
            Phase::Break => "Break",
            Phase::LongBreak => "Long break",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Alarm {
    /// Of the day.
    pub minute: u16,
    /// Bit 0 is Sunday; none: once.
    pub days: u8,
    pub on: bool,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// A timer ended (its name).
    Timer(String),
    /// A pomodoro phase began.
    Phase(Phase),
    Alarm(String),
}

/// What the bar shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum What {
    Timer,
    Pomodoro(Phase),
    Watch,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shown {
    pub what: What,
    /// Seconds left (of the stopwatch: passed).
    pub secs: u32,
    /// How much of it is left, 0..1.
    pub part: f32,
    pub paused: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Clock {
    pub timers: Vec<Timer>,
    pub pomo: Option<(Phase, Run)>,
    /// Work phases finished.
    pub rounds: u32,
    /// Minutes of work, break, long break; the long one after so many rounds.
    pub plan: [u32; 4],
    /// Stopwatch: running since, and what it had before.
    pub since: Option<i64>,
    pub kept: i64,
    pub laps: Vec<i64>,
    pub alarms: Vec<Alarm>,
    /// Time zones ("Europe/London").
    pub zones: Vec<String>,
}

impl Default for Clock {
    fn default() -> Self {
        Clock { timers: Vec::new(), pomo: None, rounds: 0, plan: [25, 5, 15, 4], since: None, kept: 0, laps: Vec::new(), alarms: Vec::new(), zones: Vec::new() }
    }
}

impl Clock {
    pub fn load() -> Clock {
        std::fs::read_to_string(file()).map(|t| Clock::parse(&t)).unwrap_or_default()
    }

    pub fn save(&self) {
        let path = file();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Err(e) = crate::fsio::save(&path, self.text().as_bytes()) {
            eprintln!("leafyui: clock: {e}");
        }
    }

    /// Read, change, write: another program may have written meanwhile.
    pub fn edit(change: impl FnOnce(&mut Clock)) -> Clock {
        let mut c = Clock::load();
        let was = c.clone();
        change(&mut c);
        if c != was {
            c.save();
        }
        c
    }

    fn text(&self) -> String {
        let name = |n: &str| n.replace('\n', " ");
        let mut out = String::new();
        for t in &self.timers {
            out += &format!("timer {} {} {}\n", t.total, t.run.text(), name(&t.name));
        }
        out += &format!("plan {} {} {} {}\nrounds {}\n", self.plan[0], self.plan[1], self.plan[2], self.plan[3], self.rounds);
        if let Some((p, run)) = self.pomo {
            let p = Phase::ALL.iter().find(|x| x.0 == p).map_or("work", |x| x.1);
            out += &format!("pomodoro {p} {}\n", run.text());
        }
        if self.since.is_some() || self.kept > 0 {
            out += &format!("watch {} {}\n", self.since.unwrap_or(0), self.kept);
        }
        out.extend(self.laps.iter().map(|l| format!("lap {l}\n")));
        out.extend(self.alarms.iter().map(|a| format!("alarm {} {} {} {}\n", a.minute, a.days, a.on as u8, name(&a.name))));
        out.extend(self.zones.iter().map(|z| format!("zone {z}\n")));
        out
    }

    fn parse(text: &str) -> Clock {
        let mut c = Clock::default();
        for line in text.lines() {
            let _ = c.line(line);
        }
        c
    }

    fn line(&mut self, line: &str) -> Option<()> {
        let (key, rest) = line.split_once(' ')?;
        let part = |n: usize| rest.split(' ').nth(n).unwrap_or("");
        // What follows the first `n` words.
        let tail = |n: usize| rest.splitn(n + 1, ' ').nth(n).unwrap_or("").to_string();
        match key {
            "timer" => self.timers.push(Timer { total: part(0).parse::<i64>().ok()?.max(1), run: Run::parse(part(1), part(2))?, name: tail(3) }),
            "plan" => {
                for (i, v) in self.plan.iter_mut().enumerate() {
                    *v = part(i).parse::<u32>().ok()?.clamp(1, 600);
                }
            }
            "rounds" => self.rounds = rest.parse().ok()?,
            "pomodoro" => self.pomo = Some((Phase::ALL.iter().find(|p| p.1 == part(0))?.0, Run::parse(part(1), part(2))?)),
            "watch" => (self.since, self.kept) = (part(0).parse().ok().filter(|v| *v > 0), part(1).parse().ok()?),
            "lap" => self.laps.push(rest.parse().ok()?),
            "alarm" => self.alarms.push(Alarm { minute: part(0).parse::<u16>().ok()?.min(1439), days: part(1).parse().ok()?, on: part(2) == "1", name: tail(3) }),
            "zone" => self.zones.push(rest.to_string()),
            _ => {}
        }
        Some(())
    }

    pub fn start_timer(&mut self, secs: u32, name: &str, now: i64) {
        let total = secs.max(1) as i64 * 1000;
        self.timers.push(Timer { total, run: Run::Until(now + total), name: name.into() });
    }

    pub fn length(&self, p: Phase) -> i64 {
        self.plan[match p {
            Phase::Work => 0,
            Phase::Break => 1,
            Phase::LongBreak => 2,
        }] as i64
            * 60_000
    }

    /// Minute of the day of the alarm that rings next.
    pub fn next_alarm(&self, day: u32, minute: u32) -> Option<u32> {
        let ahead = |a: &Alarm| {
            let at = a.minute as u32;
            (0..=7u32).find(|d| (*d > 0 || at > minute) && (a.days == 0 || a.days >> ((day + d) % 7) & 1 == 1)).map(|d| (d * 1440 + at, at))
        };
        self.alarms.iter().filter(|a| a.on).filter_map(ahead).min().map(|a| a.1)
    }

    pub fn start_pomodoro(&mut self, now: i64) {
        (self.rounds, self.pomo) = (0, Some((Phase::Work, Run::Until(now + self.length(Phase::Work)))));
    }

    /// On to the next phase (it ended, or was skipped).
    pub fn next_phase(&mut self, now: i64) -> Option<Phase> {
        let next = match self.pomo?.0 {
            Phase::Work => {
                self.rounds += 1;
                if self.rounds % self.plan[3].max(1) == 0 { Phase::LongBreak } else { Phase::Break }
            }
            _ => Phase::Work,
        };
        self.pomo = Some((next, Run::Until(now + self.length(next))));
        Some(next)
    }

    pub fn watch(&self, now: i64) -> i64 {
        self.kept + self.since.map_or(0, |s| (now - s).max(0))
    }

    pub fn toggle_watch(&mut self, now: i64) {
        self.kept = self.watch(now);
        self.since = if self.since.is_some() { None } else { Some(now) };
    }

    /// What ended by `now`. `minute`: (weekday, minute of the day), given
    /// once when it has just begun.
    pub fn due(&mut self, now: i64, minute: Option<(u32, u32)>) -> Vec<Event> {
        let mut out = Vec::new();
        self.timers.retain(|t| {
            let over = matches!(t.run, Run::Until(e) if e <= now);
            if over {
                out.push(Event::Timer(t.name.clone()));
            }
            !over
        });
        if matches!(self.pomo, Some((_, Run::Until(e))) if e <= now) {
            // (Asleep through several: just the next one, from now.)
            out.extend(self.next_phase(now).map(Event::Phase));
        }
        if let Some((day, minute)) = minute {
            for a in self.alarms.iter_mut().filter(|a| a.on && a.minute as u32 == minute && (a.days == 0 || a.days >> day & 1 == 1)) {
                a.on = a.days != 0;
                out.push(Event::Alarm(a.name.clone()));
            }
        }
        out
    }

    /// The one thing worth showing: what runs before what waits, and of
    /// several timers the first to end.
    pub fn shown(&self, now: i64) -> Option<Shown> {
        let down = |what, run: Run, total: i64| {
            let left = run.left(now);
            Shown { what, secs: ((left + 999) / 1000) as u32, part: (left as f32 / total.max(1) as f32).clamp(0.0, 1.0), paused: run.paused() }
        };
        let timers = self.timers.iter().map(|t| down(What::Timer, t.run, t.total)).min_by_key(|s| (s.paused, s.secs));
        let pomo = self.pomo.map(|(p, run)| down(What::Pomodoro(p), run, self.length(p)));
        let watch = (self.since.is_some() || self.kept > 0).then(|| Shown { what: What::Watch, secs: (self.watch(now) / 1000) as u32, part: 1.0, paused: self.since.is_none() });
        [timers, pomo, watch].into_iter().flatten().min_by_key(|s| s.paused)
    }

    /// Hold or go on with what is shown.
    pub fn toggle_shown(&mut self, now: i64) {
        match self.shown(now).map(|s| s.what) {
            Some(What::Timer) => {
                if let Some(t) = self.timers.iter_mut().min_by_key(|t| (t.run.paused(), t.run.left(now))) {
                    t.run = t.run.toggled(now);
                }
            }
            Some(What::Pomodoro(_)) => self.pomo = self.pomo.map(|(p, r)| (p, r.toggled(now))),
            Some(What::Watch) => self.toggle_watch(now),
            None => {}
        }
    }
}

/// "4:05", "1:02:09".
pub fn digits(s: u32) -> String {
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_next_alarm_is_the_soonest_one_that_is_on() {
        let a = |minute, days, on| Alarm { minute, days, on, name: String::new() };
        let c = Clock { alarms: vec![a(420, 0, true), a(400, 0, false), a(600, 1 << 2, true)], ..Default::default() };
        assert_eq!(c.next_alarm(1, 300), Some(420));
        assert_eq!(c.next_alarm(1, 500), Some(420), "tomorrow at seven comes before ten");
        assert_eq!(c.next_alarm(2, 500), Some(600));
        assert_eq!(Clock::default().next_alarm(0, 0), None);
    }

    #[test]
    fn it_is_kept_as_it_was() {
        let mut c = Clock { rounds: 2, kept: 1500, laps: vec![700], zones: vec!["Asia/Tokyo".into()], ..Clock::default() };
        c.start_timer(300, "tea for two", 1000);
        c.alarms.push(Alarm { minute: 450, days: 0b0111110, on: true, name: "Work day".into() });
        c.alarms.push(Alarm { minute: 0, days: 0, on: false, name: String::new() });
        c.pomo = Some((Phase::LongBreak, Run::Paused(5000)));
        assert_eq!(Clock::parse(&c.text()), c);
        assert_eq!(Clock::parse("timer x\nalarm\nplan 1\nwhat 1 2\n").timers.len(), 0);
    }

    #[test]
    fn timers_and_alarms_ring_once() {
        let mut c = Clock::default();
        c.start_timer(5, "a", 0);
        c.start_timer(9, "b", 0);
        c.timers[1].run = c.timers[1].run.toggled(1000);
        assert_eq!(c.shown(1000).map(|s| (s.secs, s.paused)), Some((4, false)));
        assert!(c.due(4999, None).is_empty());
        assert_eq!(c.due(60_000, None), [Event::Timer("a".into())]);
        assert_eq!(c.shown(60_000).map(|s| (s.secs, s.paused)), Some((8, true)));
        c.alarms = vec![Alarm { minute: 60, days: 0, on: true, name: "once".into() }, Alarm { minute: 60, days: 0b10, on: true, name: "Mondays".into() }];
        assert_eq!(c.due(0, Some((0, 60))), [Event::Alarm("once".into())]);
        assert_eq!(c.due(0, Some((1, 60))), [Event::Alarm("Mondays".into())]);
    }

    #[test]
    fn pomodoro_takes_its_breaks() {
        let mut c = Clock { plan: [25, 5, 15, 2], ..Clock::default() };
        c.start_pomodoro(0);
        let mut now = 0;
        let mut seen = Vec::new();
        for _ in 0..4 {
            now += c.length(c.pomo.unwrap().0);
            seen.extend(c.due(now, None));
        }
        assert_eq!(seen, [Phase::Break, Phase::Work, Phase::LongBreak, Phase::Work].map(Event::Phase));
        c.toggle_shown(now + 60_000);
        assert_eq!(c.shown(now + 900_000).map(|s| (s.secs, s.paused)), Some((24 * 60, true)));
    }

    #[test]
    fn the_stopwatch_adds_up() {
        let mut c = Clock::default();
        c.toggle_watch(1000);
        c.toggle_watch(4000);
        c.toggle_watch(10_000);
        assert_eq!(c.watch(12_000), 5000);
        assert_eq!(digits(3729), "1:02:09");
    }
}
