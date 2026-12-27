//! Automations, after the Shortcuts app of iOS: something happens, then a
//! list of steps runs. Everything one can choose is in two tables; the
//! Automations window draws them and the shell (`auto.rs`) carries them out.
//! In `[auto]` one is one line: `time 22:30 12345 > dnd on ⇒ volume 20`.

/// What stands after a step's name.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Arg {
    None,
    OnOff,
    /// A whole number up to this, its unit.
    Number(u32, &'static str),
    Pick(&'static [(&'static str, &'static str)]),
    /// `22:30`, and days of the week (0 = Sunday); without: every day.
    Time,
    /// An app's id.
    App,
    File,
    /// Words, with this hint; `true`: they may be left out.
    Text(&'static str, bool),
}

pub struct Kind {
    pub id: &'static str,
    pub label: &'static str,
    pub arg: Arg,
    /// What it starts with.
    pub first: &'static str,
}

const fn k(id: &'static str, label: &'static str, arg: Arg, first: &'static str) -> Kind {
    Kind { id, label, arg, first }
}

pub const WHEN: &[Kind] = &[
    k("time", "At an hour", Arg::Time, "22:00"),
    k("app", "An app is opened", Arg::App, "firefox"),
    k("closed", "An app is closed", Arg::App, "firefox"),
    k("plug", "The charger is plugged in", Arg::None, ""),
    k("unplug", "The charger is unplugged", Arg::None, ""),
    k("below", "The battery falls below", Arg::Number(100, "%"), "20"),
    k("above", "The battery rises above", Arg::Number(100, "%"), "80"),
    k("wifi", "Joined a Wi-Fi network", Arg::Text("Any network", true), ""),
    k("bt", "A Bluetooth device connected", Arg::Text("Any device", true), ""),
    k("music", "Music", Arg::Pick(&[("on", "starts"), ("off", "stops")]), "on"),
    k("dnd", "Do not disturb", Arg::OnOff, "on"),
    k("locked", "The screen is", Arg::Pick(&[("on", "locked"), ("off", "unlocked")]), "off"),
    k("tablet", "Tablet mode", Arg::OnOff, "on"),
    k("screen", "Another screen is", Arg::Pick(&[("on", "connected"), ("off", "disconnected")]), "on"),
    k("start", "LeafyUI starts", Arg::None, ""),
    k("tap", "Only when I run it", Arg::Text("Name", false), "Shortcut"),
];

pub const DO: &[Kind] = &[
    k("open", "Open an app", Arg::App, "leafy-music"),
    k("close", "Close an app", Arg::App, "firefox"),
    k("web", "Open a page", Arg::Text("https://…", false), "https://"),
    k("notify", "Show a notification", Arg::Text("What it says", false), "Hello"),
    k("dnd", "Do not disturb", Arg::OnOff, "on"),
    k("mode", "Colours", Arg::Pick(&[("dark", "Dark"), ("light", "Light")]), "dark"),
    k("night", "Night light", Arg::OnOff, "on"),
    k("volume", "Volume", Arg::Number(100, "%"), "40"),
    k("brightness", "Brightness", Arg::Number(100, "%"), "50"),
    k("media", "Music", Arg::Pick(&[("play", "Play"), ("pause", "Pause"), ("next", "Next"), ("previous", "Previous")]), "pause"),
    k("wifi", "Wi-Fi", Arg::OnOff, "off"),
    k("bluetooth", "Bluetooth", Arg::OnOff, "off"),
    k("plane", "Aeroplane mode", Arg::OnOff, "on"),
    k("saver", "Battery saver", Arg::OnOff, "on"),
    k("tablet", "Tablet mode", Arg::OnOff, "on"),
    k("wallpaper", "Wallpaper", Arg::File, ""),
    k("timer", "Start a timer", Arg::Number(1440, "min"), "10"),
    k("pomodoro", "Start pomodoro", Arg::None, ""),
    k("shot", "Take a screenshot", Arg::None, ""),
    k("macro", "Play a macro", Arg::Text("Name of the macro", false), ""),
    k("wait", "Wait", Arg::Number(3600, "s"), "5"),
    k("lock", "Lock the screen", Arg::None, ""),
    k("sleep", "Go to sleep", Arg::None, ""),
    k("run", "Run a command", Arg::Text("Command", false), ""),
];

/// One entry of a table with what was chosen for it.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub kind: &'static str,
    pub arg: String,
}

/// Minutes since midnight, and the days as bits (all of them: every day).
pub fn time_of(arg: &str) -> Option<(u32, u8)> {
    let (at, days) = arg.split_once(' ').unwrap_or((arg, ""));
    let (h, m) = at.split_once(':')?;
    let (h, m) = (h.trim().parse::<u32>().ok()?, m.trim().parse::<u32>().ok()?);
    let days = days.bytes().filter(|b| (b'0'..b'7').contains(b)).fold(0, |a, b| a | 1u8 << (b - b'0'));
    (h < 24 && m < 60).then_some((h * 60 + m, if days == 0 { 127 } else { days }))
}

pub fn time_text((at, days): (u32, u8)) -> String {
    let list: String = (0..7).filter(|d| days >> d & 1 == 1).map(|d| char::from(b'0' + d)).collect();
    let time = format!("{:02}:{:02}", at / 60, at % 60);
    if days & 127 == 127 || days == 0 { time } else { format!("{time} {list}") }
}

impl Kind {
    pub fn step(&self) -> Step {
        Step { kind: self.id, arg: self.first.into() }
    }

    fn takes(&self, arg: &str) -> bool {
        match self.arg {
            Arg::None => arg.is_empty(),
            Arg::OnOff => matches!(arg, "on" | "off"),
            Arg::Number(max, _) => arg.parse::<u32>().is_ok_and(|n| n <= max),
            Arg::Pick(list) => list.iter().any(|l| l.0 == arg),
            Arg::Time => time_of(arg).is_some(),
            Arg::App => !arg.is_empty(),
            Arg::File => true,
            Arg::Text(_, free) => free || !arg.is_empty(),
        }
    }
}

impl Step {
    fn read(table: &'static [Kind], text: &str) -> Option<Step> {
        let (kind, arg) = text.trim().split_once(' ').unwrap_or((text.trim(), ""));
        let k = table.iter().find(|k| k.id == kind)?;
        let arg = match k.arg {
            Arg::Time => time_text(time_of(arg.trim())?),
            _ => arg.trim().to_string(),
        };
        k.takes(&arg).then_some(Step { kind: k.id, arg })
    }

    pub fn when(text: &str) -> Option<Step> {
        Step::read(WHEN, text)
    }

    /// Anything that is not a step is a command.
    pub fn act(text: &str) -> Step {
        Step::read(DO, text).unwrap_or(Step { kind: "run", arg: text.trim().into() })
    }

    pub fn on(&self) -> bool {
        self.arg == "on"
    }

    pub fn num(&self) -> u32 {
        self.arg.parse().unwrap_or(0)
    }
}

impl std::fmt::Display for Step {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{}{}{}", self.kind, if self.arg.is_empty() { "" } else { " " }, self.arg)
    }
}

const NEXT: &str = " ⇒ ";

#[derive(Clone, Debug, PartialEq)]
pub struct Rule {
    pub on: bool,
    pub when: Step,
    pub acts: Vec<Step>,
}

impl Rule {
    pub fn parse(line: &str) -> Option<Rule> {
        let (when, acts) = line.split_once('>')?;
        let when = when.trim();
        let (on, when) = when.strip_prefix("off ").map_or((true, when), |w| (false, w));
        let when = Step::when(when)?;
        let acts: Vec<Step> = acts.split(NEXT.trim()).map(str::trim).filter(|a| !a.is_empty()).map(Step::act).collect();
        (!line.contains('\n')).then_some(Rule { on, when, acts })
    }
}

impl std::fmt::Display for Rule {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let acts: Vec<String> = self.acts.iter().map(Step::to_string).collect();
        // `>` ends the trigger: a name cannot have it.
        write!(f, "{}{} > {}", if self.on { "" } else { "off " }, self.when.to_string().replace('>', ""), acts.join(NEXT))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_survive_being_written() {
        for l in ["time 22:30 > dnd on", "off time 07:05 12345 > mode light ⇒ volume 40 ⇒ wait 5 ⇒ open firefox", "wifi > web https://a.b/?c=1", "tap Night, night > lock", "plug > run notify-send \"a, b\" 'c > d'; echo # x"] {
            assert_eq!(Rule::parse(l).unwrap().to_string(), l);
        }
        // From before there were steps.
        assert_eq!(Rule::parse("unplug > notify-send hi").unwrap().acts, [Step { kind: "run", arg: "notify-send hi".into() }]);
        assert_eq!(Rule::parse("plug > volume loud").unwrap().acts[0].kind, "run", "not a number: a command");
        for l in ["time 25:00 > x", "app > x", "below 101 > x", "nothing"] {
            assert!(Rule::parse(l).is_none(), "{l}");
        }
    }

    #[test]
    fn every_kind_starts_with_something_it_takes() {
        for k in WHEN {
            assert!(k.takes(k.first), "{}", k.id);
        }
        assert_eq!(time_of("8:05 06"), Some((485, 0b1000001)));
        assert_eq!(time_text((485, 127)), "08:05");
    }
}
