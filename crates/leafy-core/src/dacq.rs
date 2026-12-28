//! The equalizer inside a DAC: FiiO's SNOWSKY TINY A, over its HID reports.
//! The protocol was worked out by the MIT-licensed "snowsky" project
//! (github.com/rfntnms/snowsky). Only its working copy is written, never its
//! memory: what was there is put back when we let go, and unplugging it does
//! the same. Needs read and write on its `hidraw` (`70-leafyui-dac.rules`).

use crate::fx::{BANDS, FREQS, Q};
use std::fs::File;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

const REPORT: u8 = 7;
const LONG: usize = 63;
const BAND: u8 = 0x15;
const PRESET: u8 = 0x16;
const GAIN: u8 = 0x17;
const COUNT: u8 = 0x18;
/// The first of the three presets that are the user's.
const OWN: u8 = 160;

/// Whether a sink's name is of a DAC this knows.
pub fn is_it(sink: &str) -> bool {
    sink.contains("SNOWSKY_TINY_A")
}

/// Its `/dev/hidraw…`.
pub fn find() -> Option<PathBuf> {
    std::fs::read_dir("/sys/class/hidraw").ok()?.flatten().find_map(|e| {
        let what = std::fs::read_to_string(e.path().join("device/uevent")).ok()?;
        ours(&what).then(|| PathBuf::from("/dev").join(e.file_name()))
    })
}

fn ours(uevent: &str) -> bool {
    uevent.lines().filter_map(|l| l.strip_prefix("HID_ID=")).any(|id| {
        let id = id.to_uppercase();
        id.ends_with(":00002972:00000147") || id.ends_with(":00002972:00000146")
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// None is plugged in.
    Missing,
    /// Its firmware is older than the one this was worked out on. Written to
    /// (1.00, 28.12.2026) it stopped answering until it was unplugged: such
    /// a one is never written to.
    Old,
    /// We may not open it (no `70-leafyui-dac.rules` yet).
    Closed,
    Ready,
}

const OLDEST: u16 = 0x0130;

pub fn status() -> Status {
    let Some(p) = find() else { return Status::Missing };
    if version(&p).is_none_or(|v| v < OLDEST) {
        return Status::Old;
    }
    if std::fs::OpenOptions::new().read(true).write(true).open(p).is_ok() { Status::Ready } else { Status::Closed }
}

/// The firmware, as USB says it: 1.3.0 is 0x0130.
fn version(dev: &std::path::Path) -> Option<u16> {
    let hid = PathBuf::from("/sys/class/hidraw").join(dev.file_name()?).join("device");
    let usb = std::fs::canonicalize(hid).ok()?;
    let text = usb.ancestors().find_map(|d| std::fs::read_to_string(d.join("bcdDevice")).ok())?;
    u16::from_str_radix(text.trim(), 16).ok()
}

/// CRC-8/MAXIM.
fn crc(data: &[u8]) -> u8 {
    data.iter().fold(0, |c, b| (0..8).fold(c ^ b, |c, _| if c & 1 == 1 { c >> 1 ^ 0x8c } else { c >> 1 }))
}

fn frame(set: bool, seq: u16, cmd: u8, payload: &[u8]) -> Vec<u8> {
    let mut f = if set { vec![0xaa, 0x0a] } else { vec![0xbb, 0x0b] };
    f.extend(seq.to_be_bytes());
    f.extend([cmd, payload.len() as u8]);
    f.extend(payload);
    f.extend([crc(&f), 0xee]);
    f
}

/// The payload of an answer to `cmd`. (Not every answer has a right CRC, and
/// old bytes can follow it.)
fn answer(report: &[u8], set: bool, cmd: u8) -> Option<Vec<u8>> {
    let d = report.strip_prefix(&[REPORT]).unwrap_or(report);
    if set && d.starts_with(&[0, 0xee]) {
        return Some(Vec::new());
    }
    let head: [u8; 2] = if set { [0xaa, 0x0a] } else { [0xbb, 0x0b] };
    (d.starts_with(&head) && *d.get(4)? == cmd).then(|| d.get(6..6 + d[5] as usize).map(<[u8]>::to_vec))?
}

fn band(i: usize, freq: f32, gain: f32) -> Vec<u8> {
    let mut p = vec![i as u8];
    p.extend(((gain.clamp(-12.0, 12.0) * 10.0).round() as i16).to_be_bytes());
    p.extend((freq as u16).to_be_bytes());
    p.extend(((Q * 100.0).round() as u16).to_be_bytes());
    p.push(0);
    p
}

/// The same band, but for what the DAC rounds.
fn alike(a: &[u8], b: &[u8]) -> bool {
    let at = |v: &[u8], i: usize| i16::from_be_bytes([v[i], v[i + 1]]) as i32;
    a.len() >= 8 && b.len() >= 8 && a[0] == b[0] && a[7] == b[7] && (at(a, 1) - at(b, 1)).abs() <= 1 && (at(a, 3) - at(b, 3)).abs() <= 1 && (at(a, 5) - at(b, 5)).abs() <= 4
}

trait Port {
    fn send(&mut self, report: &[u8]) -> Option<()>;
    fn read(&mut self) -> Option<Vec<u8>>;
}

struct Raw(File);

impl Port for Raw {
    fn send(&mut self, report: &[u8]) -> Option<()> {
        self.0.write_all(report).ok()
    }
    fn read(&mut self) -> Option<Vec<u8>> {
        let mut b = [0; 64];
        let n = self.0.read(&mut b).ok()?;
        Some(b[..n].to_vec())
    }
}

struct Dac<P: Port> {
    port: P,
    seq: u16,
    wait: Duration,
}

impl<P: Port> Dac<P> {
    fn ask(&mut self, set: bool, cmd: u8, payload: &[u8]) -> Option<Vec<u8>> {
        // What came unasked.
        for _ in 0..64 {
            if self.port.read().is_none() {
                break;
            }
        }
        let mut r = vec![REPORT];
        r.extend(frame(set, self.seq, cmd, payload));
        r.resize(LONG + 1, 0);
        self.seq = self.seq.wrapping_add(1);
        self.port.send(&r)?;
        let until = Instant::now() + self.wait;
        while Instant::now() < until {
            match self.port.read() {
                Some(r) => {
                    // (An answer about another band is not this one's.)
                    if let Some(p) = answer(&r, set, cmd).filter(|p| set || cmd != BAND || p.first() == payload.first()) {
                        return Some(p);
                    }
                }
                None => std::thread::sleep(Duration::from_millis(3)),
            }
        }
        None
    }

    fn get(&mut self, cmd: u8, payload: &[u8]) -> Option<Vec<u8>> {
        self.ask(false, cmd, payload)
    }

    fn set(&mut self, cmd: u8, payload: &[u8]) -> Option<()> {
        self.ask(true, cmd, payload).map(|_| ())
    }

    fn state(&mut self) -> Option<State> {
        (self.get(COUNT, &[])?.first() == Some(&(BANDS as u8))).then_some(())?;
        let preset = *self.get(PRESET, &[])?.first()?;
        let gain = self.get(GAIN, &[])?;
        let bands = (0..BANDS as u8).map(|i| self.get(BAND, &[i]).filter(|b| b.len() >= 8)).collect::<Option<Vec<_>>>()?;
        (gain.len() >= 2).then_some(State { preset, gain, bands })
    }

    fn put(&mut self, gain: &[u8], bands: &[Vec<u8>]) -> Option<()> {
        self.set(GAIN, gain)?;
        // (A closed equalizer shows bands of 0 Hz: nothing to write.)
        bands.iter().filter(|b| b[3..5] != [0, 0]).try_for_each(|b| {
            let wait = std::mem::replace(&mut self.wait, Duration::from_millis(200));
            // (It need not answer; what counts is what is read back.)
            let _ = self.set(BAND, b);
            self.wait = wait;
            Some(())
        })
    }

    /// Another preset; it takes its time.
    fn choose(&mut self, preset: u8) -> Option<()> {
        self.set(PRESET, &[preset])?;
        (0..20).any(|_| {
            std::thread::sleep(self.wait / 3);
            self.get(PRESET, &[]).is_some_and(|p| p.first() == Some(&preset))
        }).then_some(())
    }

    fn apply(&mut self, bands: &[Vec<u8>], gain: &[u8], before: &mut Option<Before>) -> Option<()> {
        let now = self.state()?;
        let still = before.as_ref().is_some_and(|b| now.bands.iter().zip(&b.wrote).all(|(a, b)| alike(a, b)) && b.wrote.len() == BANDS);
        if !still {
            let own = [OWN, 161, 162, 10].contains(&now.preset);
            let mut old = now.clone();
            if !own {
                // Only the user's own can be changed.
                self.choose(OWN)?;
                // (What the preset we write over held.)
                old = State { preset: now.preset, ..self.state()? };
            }
            *before = Some(Before { old, wrote: Vec::new() });
        }
        self.put(gain, bands)?;
        // Believed only when it is read back.
        let ok = self.state()?.bands.iter().zip(bands).all(|(a, b)| alike(a, b));
        if let Some(b) = before {
            b.wrote = bands.to_vec();
        }
        ok.then_some(())
    }

    fn restore(&mut self, b: &Before) -> Option<()> {
        self.put(&b.old.gain, &b.old.bands)?;
        // 10 is what it calls a changed copy, not a preset to choose.
        if b.old.preset != 10 {
            self.choose(b.old.preset)?;
        }
        Some(())
    }
}

#[derive(Clone, Debug, PartialEq)]
struct State {
    preset: u8,
    gain: Vec<u8>,
    bands: Vec<Vec<u8>>,
}

/// What was in it before us, and what we put there.
#[derive(Clone, Debug, PartialEq)]
struct Before {
    old: State,
    wrote: Vec<Vec<u8>>,
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    (s.len() % 2 == 0 && s.is_ascii()).then(|| (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect())?
}

impl Before {
    fn text(&self) -> String {
        let list = |v: &[Vec<u8>]| v.iter().map(|b| hex(b)).collect::<Vec<_>>().join(" ");
        format!("{:02x}\n{}\n{}\n{}\n", self.old.preset, hex(&self.old.gain), list(&self.old.bands), list(&self.wrote))
    }

    fn parse(s: &str) -> Option<Before> {
        let mut l = s.lines();
        let preset = *unhex(l.next()?)?.first()?;
        let gain = unhex(l.next()?).filter(|g| g.len() == 2)?;
        let list = |s: &str| s.split_whitespace().map(unhex).collect::<Option<Vec<_>>>();
        let bands = list(l.next()?).filter(|b| b.len() == BANDS && b.iter().all(|b| b.len() >= 8))?;
        Some(Before { old: State { preset, gain, bands }, wrote: list(l.next()?)? })
    }

    fn file() -> PathBuf {
        crate::paths::cache_dir().join("dac-before")
    }
}

/// Keeps our curve in the DAC while it is wanted.
#[derive(Default)]
pub struct Keeper {
    /// The device (and when it was plugged in) and what it was given.
    done: Option<(PathBuf, SystemTime, Vec<Vec<u8>>, bool)>,
}

impl Keeper {
    fn open(p: &std::path::Path) -> Option<Dac<Raw>> {
        use std::os::unix::fs::OpenOptionsExt;
        const O_NONBLOCK: i32 = 0o4000;
        let file = std::fs::OpenOptions::new().read(true).write(true).custom_flags(O_NONBLOCK).open(p).ok()?;
        Some(Dac { port: Raw(file), seq: 0, wait: Duration::from_millis(900) })
    }

    /// `true` when the DAC is there and plays with this curve.
    pub fn on(&mut self, gains: &[f32; BANDS], headroom: f32) -> bool {
        let Some((path, since)) = find().filter(|p| version(p).is_some_and(|v| v >= OLDEST)).and_then(|p| Some((p.clone(), std::fs::metadata(&p).ok()?.modified().ok()?))) else {
            self.done = None;
            return false;
        };
        let bands: Vec<Vec<u8>> = gains.iter().enumerate().map(|(i, g)| band(i, FREQS[i], *g)).collect();
        if let Some(d) = &self.done {
            if (&d.0, &d.1, &d.2) == (&path, &since, &bands) {
                return d.3;
            }
        }
        let mut before = std::fs::read_to_string(Before::file()).ok().and_then(|t| Before::parse(&t));
        let gain = ((-headroom.min(12.0) * 10.0).round() as i16).to_be_bytes();
        let ok = Self::open(&path).and_then(|mut d| d.apply(&bands, &gain, &mut before)).is_some();
        if let Some(b) = before {
            let _ = std::fs::create_dir_all(crate::paths::cache_dir());
            let _ = std::fs::write(Before::file(), b.text());
        }
        self.done = Some((path, since, bands, ok));
        ok
    }

    /// Its own sound again.
    pub fn off(&mut self) {
        self.done = None;
        if find().is_some_and(|p| version(&p).is_none_or(|v| v < OLDEST)) {
            return;
        }
        let Some(b) = std::fs::read_to_string(Before::file()).ok().and_then(|t| Before::parse(&t)) else { return };
        let back = find().and_then(|p| Self::open(&p)).map(|mut d| d.restore(&b).is_some());
        // (Not there: it forgot our curve when it was unplugged.)
        if back != Some(false) {
            let _ = std::fs::remove_file(Before::file());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_are_as_the_real_one_was_sent() {
        assert_eq!(hex(&frame(false, 0, COUNT, &[])), "bb0b0000180015ee");
        assert_eq!(hex(&frame(false, 1, PRESET, &[])), "bb0b0001160062ee");
        assert_eq!(hex(&frame(false, 4, BAND, &[0])), "bb0b0004150100" .to_string() + "78ee");
        // -3.6 dB at 20 Hz, read from one.
        assert!(alike(&unhex("00ffdc0014006400").unwrap(), &unhex("00ffdc0014006600").unwrap()));
        assert_eq!(hex(&band(3, 250.0, -3.6)), "03ffdc00fa008d00");
        assert!(ours("DRIVER=hid-generic\nHID_ID=0003:00002972:00000147\n") && !ours("HID_ID=0003:00002972:00000001"));
    }

    /// Only looks at a real one.
    #[test]
    #[ignore]
    fn a_real_one() {
        let p = find().expect("no DAC");
        println!("{:?}, firmware {:04x?}", status(), version(&p));
        println!("{:?}", Keeper::open(&p).expect("not allowed").state());
    }

    /// Stands in for the DAC: a preset at a time, changed only in the user's.
    struct Fake {
        preset: u8,
        gain: Vec<u8>,
        bands: Vec<Vec<u8>>,
        out: Vec<Vec<u8>>,
        saved: bool,
    }

    impl Port for &mut Fake {
        fn send(&mut self, r: &[u8]) -> Option<()> {
            assert_eq!((r.len(), r[0]), (64, REPORT));
            let (set, cmd, p) = (r[1] == 0xaa, r[5], r[7..7 + r[6] as usize].to_vec());
            assert_eq!(r[7 + p.len()], crc(&r[1..7 + p.len()]));
            let mut a = p.clone();
            match (set, cmd) {
                (false, COUNT) => a = vec![10],
                (false, PRESET) => a = vec![self.preset],
                (false, GAIN) => a = self.gain.clone(),
                (false, BAND) => a = self.bands[p[0] as usize].clone(),
                (true, PRESET) => self.preset = p[0],
                (true, GAIN) => self.gain = p,
                (true, BAND) => {
                    assert!(self.preset >= 160);
                    let i = p[0] as usize;
                    self.bands[i] = p;
                }
                _ => self.saved = true,
            }
            let mut f = vec![REPORT];
            f.extend(frame(set, 77, cmd, &a));
            self.out.push(f);
            Some(())
        }
        fn read(&mut self) -> Option<Vec<u8>> {
            (!self.out.is_empty()).then(|| self.out.remove(0))
        }
    }

    #[test]
    fn what_was_in_it_comes_back_and_nothing_is_saved_there() {
        let first: Vec<Vec<u8>> = (0..10).map(|i| band(i, 100.0 * (i + 1) as f32, 1.0)).collect();
        let mut f = Fake { preset: 2, gain: vec![0, 0], bands: first.clone(), out: Vec::new(), saved: false };
        let mut before = None;
        let curve = |g: f32| (0..10).map(|i| band(i, FREQS[i], g)).collect::<Vec<_>>();
        let mut d = Dac { port: &mut f, seq: 0, wait: Duration::from_millis(50) };
        d.apply(&curve(3.0), &[0xff, 0xe2], &mut before).unwrap();
        // Another curve: what is remembered is still the first.
        d.apply(&curve(-2.0), &[0, 0], &mut before).unwrap();
        let b = before.unwrap();
        assert_eq!(Before::parse(&b.text()).unwrap(), b);
        assert_eq!((b.old.preset, &b.old.bands), (2, &first));
        assert_eq!(d.port.bands, curve(-2.0));
        d.restore(&b).unwrap();
        assert_eq!((f.preset, &f.bands, f.saved), (2, &first, false));
    }
}
