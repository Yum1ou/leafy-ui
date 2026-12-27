//! Output geometry and tablet rotation.
//!
//! The compositor owns DRM modes and connectors; this module owns the policy
//! that must be identical between backends: rotation, scale, adaptive sync and
//! automatic rotation from an accelerometer (Surface Pro 7 and similar tablets).
//!
//! Auto-rotation reads the kernel's IIO angle channel directly
//! (`in_angl1_raw` + `in_angl1_scale`) instead of depending on iio-sensor-proxy
//! and D-Bus, so it works on a bare runit/openrc install.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rotation {
    Normal,
    R90,
    R180,
    R270,
}

impl Rotation {
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "normal" | "0" | "none" => Rotation::Normal,
            "90" | "right" => Rotation::R90,
            "180" | "inverted" | "upside-down" => Rotation::R180,
            "270" | "left" => Rotation::R270,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Rotation::Normal => "normal",
            Rotation::R90 => "90",
            Rotation::R180 => "180",
            Rotation::R270 => "270",
        }
    }

    pub fn quarter_turns(self) -> u8 {
        match self {
            Rotation::Normal => 0,
            Rotation::R90 => 1,
            Rotation::R180 => 2,
            Rotation::R270 => 3,
        }
    }

    /// Logical size after rotation. 90° and 270° swap width and height.
    pub fn rotate_size(self, width: i32, height: i32) -> (i32, i32) {
        match self {
            Rotation::R90 | Rotation::R270 => (height, width),
            _ => (width, height),
        }
    }

    /// Transform used by the renderer for this rotation (0/1/2/3 quarter
    /// turns; the backend maps this to its own enum).
    pub fn quarter_turns_f32(self) -> f32 {
        self.quarter_turns() as f32 * 90.0
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct OutputSettings {
    pub rotation: Rotation,
    /// Read the accelerometer and override `rotation` when the device moves.
    pub auto_rotate: bool,
    /// Degrees of slack before switching; stops jitter at ~45°.
    pub hysteresis_deg: f32,
    pub scale: f32,
    pub adaptive_sync: bool,
    /// Mirror the content of another output by connector name.
    pub mirror: Option<String>,
    /// Night light: warmer colours through the CRTC gamma table.
    pub night_light: bool,
    /// The screen does not go off by itself for now.
    pub awake: bool,
    /// Warn when the battery is this low (percent; 0: never).
    pub low_battery: u32,
    /// `scale` was fitted to the screen once, or picked.
    pub scale_chosen: bool,
    /// 0 = Android's coolest night temperature (4082 K), 1 = warmest (2596 K).
    pub night_warmth: f32,
    /// Turn night light on by itself between these hours (from, to).
    pub night_schedule: Option<(u8, u8)>,
    /// Turn the screen off after this many seconds without input (0 = never).
    pub screen_off_s: u32,
    /// Display mode "WIDTHxHEIGHT@HZ"; `None` = the panel's preferred mode.
    pub mode: Option<String>,
    /// `[monitor.NAME]`: settings of one more screen (an external monitor).
    pub monitors: Vec<MonitorSettings>,
}

/// One screen's own settings (`[monitor.HDMI-A-1]` and so on). Anything left
/// out falls back to the rules in [`OutputSettings::plan`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MonitorSettings {
    /// Connector name, as DRM calls it: `HDMI-A-1`, `DP-2`, `eDP-1`.
    pub name: String,
    pub scale: Option<f32>,
    pub rotation: Option<Rotation>,
    pub mode: Option<String>,
    /// Top-left corner in the desktop, logical pixels; `None` = to the
    /// right of the screens before it.
    pub position: Option<(i32, i32)>,
}

/// What one connected screen uses.
#[derive(Clone, Debug, PartialEq)]
pub struct OutputPlan {
    pub rotation: Rotation,
    pub scale: f32,
    pub mode: Option<String>,
    pub position: Option<(i32, i32)>,
}

/// The tablet's or laptop's own panel (it has the accelerometer and the
/// touchscreen), by connector name.
pub fn is_builtin(name: &str) -> bool {
    ["eDP", "LVDS", "DSI"].iter().any(|p| name.starts_with(p))
}

/// How big things should be on a screen of `px` pixels and `mm` millimetres:
/// quarters, a laptop's own screen being closer to the eyes.
pub fn fitting_scale(px: (i32, i32), mm: (i32, i32), builtin: bool) -> f32 {
    let (w, wmm) = (px.0.max(px.1) as f32, mm.0.max(mm.1) as f32);
    if wmm < 50.0 {
        // (Not told.)
        return if builtin && w >= 2560.0 { 2.0 } else { 1.0 };
    }
    let dpi = w * 25.4 / wmm;
    let scale = dpi / if builtin { 134.0 } else { 110.0 };
    ((scale * 4.0).round() / 4.0).clamp(1.0, 3.0)
}

/// Logical (rotated, scaled) size of a mode.
pub fn logical_size(mode: (i32, i32), rotation: Rotation, scale: f32) -> (i32, i32) {
    let (rw, rh) = rotation.rotate_size(mode.0, mode.1);
    let s = scale.max(0.5);
    (((rw as f32 / s).round().max(1.0)) as i32, ((rh as f32 / s).round().max(1.0)) as i32)
}

/// Where each screen sits in the desktop: the built-in panel first, then
/// the others by name, each to the right of the one before, top edges
/// aligned; a screen with its own `position` goes there. `screens` is
/// (name, logical size); the result is in the same order.
pub fn arrange(screens: &[(String, (i32, i32))], settings: &OutputSettings) -> Vec<(i32, i32)> {
    let mut order: Vec<usize> = (0..screens.len()).collect();
    order.sort_by(|&a, &b| {
        let (na, nb) = (&screens[a].0, &screens[b].0);
        (!is_builtin(na), na).cmp(&(!is_builtin(nb), nb))
    });
    let mut out = vec![(0, 0); screens.len()];
    let mut x = 0;
    for i in order {
        let (name, (w, _)) = &screens[i];
        let fixed = settings.monitors.iter().find(|m| &m.name == name).and_then(|m| m.position);
        match fixed {
            Some(p) => out[i] = p,
            None => {
                out[i] = (x, 0);
                x += w;
            }
        }
    }
    out
}

/// Android `config_nightDisplayColorTemperatureMax` / `Min`.
pub const NIGHT_KELVIN_COOL: f32 = 4082.0;
pub const NIGHT_KELVIN_WARM: f32 = 2596.0;
/// Screen timeout choices, seconds (0 = never), like Android's list.
pub const SCREEN_OFF_CHOICES: [u32; 8] = [30, 60, 120, 300, 600, 1800, 3600, 0];
/// Night light schedules offered in settings.
pub const NIGHT_SCHEDULES: [Option<(u8, u8)>; 5] = [None, Some((22, 7)), Some((21, 6)), Some((23, 7)), Some((20, 6))];

impl OutputSettings {
    /// Rotation, scale and mode of the screen `name`. `[output]` is the
    /// built-in panel (its accelerometer turns it), or every screen on a
    /// machine without one. Another screen next to the panel is upright at
    /// 100 % unless its `[monitor.NAME]` says otherwise.
    pub fn plan(&self, name: &str, has_builtin: bool) -> OutputPlan {
        let main = is_builtin(name) || !has_builtin;
        let mut plan = if main {
            OutputPlan { rotation: self.rotation, scale: self.scale, mode: self.mode.clone(), position: None }
        } else {
            OutputPlan { rotation: Rotation::Normal, scale: 1.0, mode: None, position: None }
        };
        if let Some(m) = self.monitors.iter().find(|m| m.name == name) {
            if let Some(r) = m.rotation {
                plan.rotation = r;
            }
            if let Some(s) = m.scale {
                plan.scale = s.clamp(0.5, 4.0);
            }
            if m.mode.is_some() {
                plan.mode = m.mode.clone();
            }
            plan.position = m.position;
        }
        plan
    }

    /// The settings entry of screen `name`, made when missing.
    pub fn monitor_mut(&mut self, name: &str) -> &mut MonitorSettings {
        if let Some(i) = self.monitors.iter().position(|m| m.name == name) {
            return &mut self.monitors[i];
        }
        self.monitors.push(MonitorSettings { name: name.to_string(), ..Default::default() });
        self.monitors.last_mut().expect("just pushed")
    }

    pub fn night_kelvin(&self) -> f32 {
        NIGHT_KELVIN_COOL + (NIGHT_KELVIN_WARM - NIGHT_KELVIN_COOL) * self.night_warmth.clamp(0.0, 1.0)
    }

    /// Night light is on now: switched on, or inside its schedule (`hour`
    /// is the local hour 0..23).
    pub fn night_active(&self, hour: u8) -> bool {
        if self.night_light {
            return true;
        }
        match self.night_schedule {
            Some((from, to)) if from > to => hour >= from || hour < to,
            Some((from, to)) => hour >= from && hour < to,
            None => false,
        }
    }
}

pub fn parse_schedule(s: &str) -> Option<(u8, u8)> {
    let (a, b) = s.trim().split_once('-')?;
    let (a, b) = (a.trim().parse::<u8>().ok()?, b.trim().parse::<u8>().ok()?);
    (a < 24 && b < 24 && a != b).then_some((a, b))
}

pub fn schedule_name(s: Option<(u8, u8)>) -> String {
    match s {
        Some((a, b)) => format!("{a}-{b}"),
        None => "off".into(),
    }
}

/// RGB multipliers of a black body at `kelvin`, relative to 6500 K (Tanner
/// Helland's fit, as redshift-style night lights use).
pub fn kelvin_rgb(kelvin: f32) -> [f32; 3] {
    fn raw(k: f32) -> [f32; 3] {
        let t = k / 100.0;
        let r = if t <= 66.0 { 255.0 } else { 329.698_73 * (t - 60.0).powf(-0.133_204_76) };
        let g = if t <= 66.0 { 99.470_8 * t.ln() - 161.119_57 } else { 288.122_17 * (t - 60.0).powf(-0.075_514_85) };
        let b = if t >= 66.0 {
            255.0
        } else if t <= 19.0 {
            0.0
        } else {
            138.517_73 * (t - 10.0).ln() - 305.044_8
        };
        [r.clamp(0.0, 255.0), g.clamp(0.0, 255.0), b.clamp(0.0, 255.0)]
    }
    let w = raw(6500.0);
    let c = raw(kelvin.clamp(1000.0, 6500.0));
    [c[0] / w[0], c[1] / w[1], c[2] / w[2]].map(|v| v.clamp(0.0, 1.0))
}

/// A CRTC gamma ramp of `len` entries per channel for these multipliers.
pub fn gamma_ramp(len: usize, mult: [f32; 3]) -> [Vec<u16>; 3] {
    let len = len.max(2);
    let ch = |m: f32| -> Vec<u16> {
        (0..len).map(|i| ((i as f32 / (len - 1) as f32) * m * 65535.0).round().clamp(0.0, 65535.0) as u16).collect()
    };
    [ch(mult[0]), ch(mult[1]), ch(mult[2])]
}

impl Default for OutputSettings {
    fn default() -> Self {
        Self {
            rotation: Rotation::Normal,
            auto_rotate: false,
            hysteresis_deg: 12.0,
            scale: 1.0,
            adaptive_sync: true,
            mirror: None,
            night_light: false,
            awake: false,
            low_battery: 15,
            scale_chosen: false,
            night_warmth: 0.5,
            night_schedule: None,
            screen_off_s: 600,
            mode: None,
            monitors: Vec::new(),
        }
    }
}

/// Rotation for a gravity vector reported by the sensor, in degrees
/// (0 = landscape with the kickstand down, 90 = portrait).
///
/// The current rotation is passed so the result only changes once the angle is
/// clearly inside the next quadrant, which is what stops a tablet lying at 45°
/// from flickering between orientations.
pub fn rotation_for_angle(angle_deg: f32, current: Rotation, hysteresis: f32) -> Rotation {
    let angle = angle_deg.rem_euclid(360.0);
    let quadrant = ((angle + 45.0) / 90.0).floor() as i32 % 4;
    let target = match quadrant {
        0 => Rotation::Normal,
        1 => Rotation::R90,
        2 => Rotation::R180,
        _ => Rotation::R270,
    };
    if target == current {
        return current;
    }
    // Distance to the nearest quadrant boundary (45° + 90°k). Near it, keep
    // the current orientation instead of flickering.
    let k = ((angle - 45.0) / 90.0).round();
    let boundary = (angle - (45.0 + 90.0 * k)).abs();
    if boundary < hysteresis.max(0.0) {
        current
    } else {
        target
    }
}

/// Read the tilt angle in degrees from an IIO device directory. Returns `None`
/// when the kernel exposes no angle channel (most desktops).
pub fn read_tilt(dir: &std::path::Path) -> Option<f32> {
    let read = |name: &str| -> Option<f32> {
        std::fs::read_to_string(dir.join(name))
            .ok()?
            .trim()
            .parse::<f32>()
            .ok()
    };
    let raw = read("in_angl1_raw")?;
    let scale = read("in_angl1_scale").unwrap_or(1.0);
    let offset = read("in_angl1_offset").unwrap_or(0.0);
    let deg = raw * scale + offset;
    deg.is_finite().then_some(deg)
}

/// First accelerometer angle found under `/sys/bus/iio/devices`.
pub fn system_tilt() -> Option<f32> {
    let root = std::path::Path::new("/sys/bus/iio/devices");
    for entry in std::fs::read_dir(root).ok()?.flatten() {
        if let Some(angle) = read_tilt(&entry.path()) {
            return Some(angle);
        }
    }
    None
}

/// Which edge of the device points up, as iio-sensor-proxy names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Orientation {
    Normal,
    BottomUp,
    LeftUp,
    RightUp,
}

impl Orientation {
    /// The output transform that shows the picture upright (mutter's map:
    /// left edge up → 90°, right edge up → 270°).
    pub fn rotation(self) -> Rotation {
        match self {
            Orientation::Normal => Rotation::Normal,
            Orientation::BottomUp => Rotation::R180,
            Orientation::LeftUp => Rotation::R90,
            Orientation::RightUp => Rotation::R270,
        }
    }
}

/// iio-sensor-proxy's `orientation_calc` (src/orientation.c), unchanged:
/// a side is "up" once gravity leans more than 35° towards it; between two
/// thresholds (a corner up) and within 5° of flat on the same axis the
/// previous orientation stays. Units do not matter, only the direction.
pub fn orientation_calc(prev: Option<Orientation>, x: f64, y: f64, z: f64) -> Option<Orientation> {
    const SAME_AXIS_LIMIT: f64 = 5.0;
    const THRESHOLD_LANDSCAPE: f64 = 35.0;
    const THRESHOLD_PORTRAIT: f64 = 35.0;
    let deg = |v: f64| v.to_degrees().round();
    let portrait = deg(x.atan2((y * y + z * z).sqrt()));
    let landscape = deg(y.atan2((x * x + z * z).sqrt()));
    if portrait.abs() > THRESHOLD_PORTRAIT && landscape.abs() > THRESHOLD_LANDSCAPE {
        return prev;
    }
    let mut ret = prev;
    if portrait.abs() > THRESHOLD_PORTRAIT {
        ret = Some(if portrait > 0.0 { Orientation::LeftUp } else { Orientation::RightUp });
        if matches!(prev, Some(Orientation::LeftUp | Orientation::RightUp)) && portrait.abs() < SAME_AXIS_LIMIT {
            ret = prev;
        }
    } else if landscape.abs() > THRESHOLD_LANDSCAPE {
        ret = Some(if landscape > 0.0 { Orientation::BottomUp } else { Orientation::Normal });
        if matches!(prev, Some(Orientation::BottomUp | Orientation::Normal)) && landscape.abs() < SAME_AXIS_LIMIT {
            ret = prev;
        }
    }
    ret
}

/// Kernel/udev mount matrix "x1, y1, z1; x2, y2, z2; x3, y3, z3".
pub fn parse_mount_matrix(s: &str) -> Option<[[f64; 3]; 3]> {
    let rows: Vec<Vec<f64>> = s
        .trim()
        .split(';')
        .map(|r| r.split(',').filter_map(|v| v.trim().parse::<f64>().ok()).collect())
        .collect();
    if rows.len() != 3 || rows.iter().any(|r| r.len() != 3) {
        return None;
    }
    let mut m = [[0.0; 3]; 3];
    for (i, r) in rows.iter().enumerate() {
        m[i].copy_from_slice(r);
    }
    Some(m)
}

/// One accelerometer under `/sys/bus/iio/devices`, read by polling its raw
/// channels (iio-sensor-proxy's `iio-poll-accel` driver).
#[derive(Clone, Debug)]
pub struct Accelerometer {
    pub dir: std::path::PathBuf,
    pub matrix: [[f64; 3]; 3],
}

impl Accelerometer {
    /// The first IIO device with accelerometer channels; the HID sensor hub
    /// names it `accel_3d`.
    pub fn find() -> Option<Self> {
        Self::find_in(std::path::Path::new("/sys/bus/iio/devices"))
    }

    pub fn find_in(root: &std::path::Path) -> Option<Self> {
        let mut dirs: Vec<std::path::PathBuf> = std::fs::read_dir(root).ok()?.flatten().map(|e| e.path()).collect();
        dirs.sort();
        let dir = dirs.into_iter().find(|d| d.join("in_accel_x_raw").exists() && d.join("in_accel_y_raw").exists())?;
        let identity = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let matrix = std::fs::read_to_string(dir.join("in_accel_mount_matrix"))
            .ok()
            .and_then(|s| parse_mount_matrix(&s))
            .or_else(|| std::env::var("ACCEL_MOUNT_MATRIX").ok().and_then(|s| parse_mount_matrix(&s)))
            .unwrap_or(identity);
        Some(Self { dir, matrix })
    }

    /// Gravity in the device's frame (m/s²), mount matrix applied.
    pub fn read(&self) -> Option<(f64, f64, f64)> {
        let raw = |axis: &str| -> Option<f64> {
            std::fs::read_to_string(self.dir.join(format!("in_accel_{axis}_raw"))).ok()?.trim().parse::<f64>().ok()
        };
        let scale = std::fs::read_to_string(self.dir.join("in_accel_scale"))
            .ok()
            .and_then(|s| s.trim().parse::<f64>().ok())
            .unwrap_or(1.0);
        let v = [raw("x")? * scale, raw("y")? * scale, raw("z").unwrap_or(0.0) * scale];
        let m = &self.matrix;
        let out = |r: usize| m[r][0] * v[0] + m[r][1] * v[1] + m[r][2] * v[2];
        Some((out(0), out(1), out(2)))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn dense_screens_get_bigger_things() {
        for (px, mm, own, want) in [
            ((2736, 1824), (260, 173), true, 2.0),
            ((1920, 1080), (309, 174), true, 1.25),
            ((1366, 768), (344, 194), true, 1.0),
            ((3840, 2160), (597, 336), false, 1.5),
            ((1920, 1080), (531, 299), false, 1.0),
            ((2880, 1800), (0, 0), true, 2.0),
        ] {
            assert_eq!(super::fitting_scale(px, mm, own), want, "{px:?}");
        }
    }

    #[test]
    fn the_panel_turns_and_a_monitor_next_to_it_stays_upright() {
        let mut o = OutputSettings { rotation: Rotation::R90, scale: 2.0, ..Default::default() };
        let panel = o.plan("eDP-1", true);
        assert_eq!((panel.rotation, panel.scale), (Rotation::R90, 2.0));
        let hdmi = o.plan("HDMI-A-1", true);
        assert_eq!((hdmi.rotation, hdmi.scale), (Rotation::Normal, 1.0));
        // A desktop without a panel: [output] is every screen.
        assert_eq!(o.plan("DP-1", false).rotation, Rotation::R90);
        o.monitor_mut("HDMI-A-1").scale = Some(1.5);
        o.monitor_mut("HDMI-A-1").position = Some((-1920, 0));
        let hdmi = o.plan("HDMI-A-1", true);
        assert_eq!((hdmi.scale, hdmi.position), (1.5, Some((-1920, 0))));
    }

    #[test]
    fn screens_line_up_left_to_right_with_the_panel_first() {
        let o = OutputSettings::default();
        let screens = vec![("HDMI-A-1".to_string(), (1920, 1080)), ("eDP-1".to_string(), (1368, 912)), ("DP-1".to_string(), (2560, 1440))];
        assert_eq!(arrange(&screens, &o), vec![(1368 + 2560, 0), (0, 0), (1368, 0)]);
        assert_eq!(logical_size((2736, 1824), Rotation::R90, 2.0), (912, 1368));
    }

    use super::*;

    #[test]
    fn night_light_warms_and_follows_its_schedule() {
        let neutral = kelvin_rgb(6500.0);
        assert!(neutral.iter().all(|v| (v - 1.0).abs() < 1e-4));
        let warm = kelvin_rgb(2596.0);
        assert!(warm[0] > 0.99 && warm[1] < 0.75 && warm[2] < 0.45, "{warm:?}");
        let mut o = OutputSettings::default();
        assert_eq!(o.night_kelvin(), 4082.0 + (2596.0 - 4082.0) * 0.5);
        assert!(!o.night_active(23));
        o.night_schedule = Some((22, 7));
        assert!(o.night_active(23) && o.night_active(3) && !o.night_active(7) && !o.night_active(12));
        o.night_schedule = Some((1, 5));
        assert!(o.night_active(2) && !o.night_active(5));
        assert_eq!(parse_schedule("22-7"), Some((22, 7)));
        assert_eq!(parse_schedule("off"), None);
        assert_eq!(schedule_name(Some((21, 6))), "21-6");
        let ramp = gamma_ramp(256, [1.0, 0.5, 0.25]);
        assert_eq!((ramp[0][255], ramp[1][255], ramp[2][255]), (65535, 32768, 16384));
        assert_eq!(ramp[0][0], 0);
    }

    #[test]
    fn orientation_follows_iio_sensor_proxy() {
        // This Surface Pro standing in landscape: y ≈ −9.5 m/s².
        assert_eq!(orientation_calc(None, 0.1, -9.5, -2.6), Some(Orientation::Normal));
        assert_eq!(orientation_calc(None, 0.1, 9.5, -2.6), Some(Orientation::BottomUp));
        assert_eq!(orientation_calc(None, 9.5, 0.2, -2.0), Some(Orientation::LeftUp));
        assert_eq!(orientation_calc(None, -9.5, 0.2, -2.0), Some(Orientation::RightUp));
        // Lying flat: nothing new, the last orientation stays.
        assert_eq!(orientation_calc(Some(Orientation::LeftUp), 0.3, 0.2, -9.8), Some(Orientation::LeftUp));
        assert_eq!(orientation_calc(None, 0.3, 0.2, -9.8), None);
        // A corner up (both past 35°): keep.
        assert_eq!(orientation_calc(Some(Orientation::Normal), 6.5, -6.5, -1.0), Some(Orientation::Normal));
        assert_eq!(Orientation::LeftUp.rotation(), Rotation::R90);
        assert_eq!(Orientation::BottomUp.rotation(), Rotation::R180);
    }

    #[test]
    fn the_accelerometer_is_read_with_its_mount_matrix() {
        let root = std::env::temp_dir().join(format!("leafy-accel-{}", std::process::id()));
        let dev = root.join("iio:device3");
        std::fs::create_dir_all(&dev).unwrap();
        std::fs::create_dir_all(root.join("iio:device0")).unwrap();
        for (f, v) in [("in_accel_x_raw", "11746"), ("in_accel_y_raw", "-969631"), ("in_accel_z_raw", "-272050"), ("in_accel_scale", "0.000009806")] {
            std::fs::write(dev.join(f), v).unwrap();
        }
        let a = Accelerometer::find_in(&root).expect("found");
        let (x, y, z) = a.read().unwrap();
        assert!((y + 9.508).abs() < 0.01 && x.abs() < 0.2 && (z + 2.667).abs() < 0.01, "{x} {y} {z}");
        assert_eq!(orientation_calc(None, x, y, z), Some(Orientation::Normal));
        std::fs::write(dev.join("in_accel_mount_matrix"), "0, 1, 0; -1, 0, 0; 0, 0, 1").unwrap();
        let a = Accelerometer::find_in(&root).unwrap();
        let (x, y, _) = a.read().unwrap();
        assert!((x + 9.508).abs() < 0.01 && y.abs() < 0.2);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn rotation_names_round_trip() {
        for rotation in [
            Rotation::Normal,
            Rotation::R90,
            Rotation::R180,
            Rotation::R270,
        ] {
            assert_eq!(Rotation::parse(rotation.name()), Some(rotation));
        }
        assert_eq!(Rotation::parse("45"), None);
    }

    #[test]
    fn rotating_swaps_size_for_quarter_turns() {
        assert_eq!(Rotation::R90.rotate_size(2880, 1920), (1920, 2880));
        assert_eq!(Rotation::R180.rotate_size(2880, 1920), (2880, 1920));
        assert_eq!(Rotation::R270.rotate_size(1920, 1200), (1200, 1920));
    }

    #[test]
    fn angle_maps_to_four_orientations() {
        assert_eq!(
            rotation_for_angle(2.0, Rotation::Normal, 12.0),
            Rotation::Normal
        );
        assert_eq!(
            rotation_for_angle(88.0, Rotation::Normal, 12.0),
            Rotation::R90
        );
        assert_eq!(
            rotation_for_angle(182.0, Rotation::R90, 12.0),
            Rotation::R180
        );
        assert_eq!(
            rotation_for_angle(268.0, Rotation::R180, 12.0),
            Rotation::R270
        );
    }

    #[test]
    fn hysteresis_keeps_the_current_rotation_near_the_boundary() {
        // 44° is inside Normal's dead band when 12° of hysteresis is allowed.
        assert_eq!(
            rotation_for_angle(44.0, Rotation::Normal, 12.0),
            Rotation::Normal
        );
        // 60° is clearly in the next quadrant, so it switches.
        assert_eq!(
            rotation_for_angle(60.0, Rotation::Normal, 12.0),
            Rotation::R90
        );
    }

    #[test]
    fn reads_angle_from_iio_files() {
        let dir = std::env::temp_dir().join(format!("leafy-iio-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("in_angl1_raw"), "450\n").unwrap();
        std::fs::write(dir.join("in_angl1_scale"), "0.1\n").unwrap();
        std::fs::write(dir.join("in_angl1_offset"), "5\n").unwrap();
        let angle = read_tilt(&dir).unwrap();
        assert!((angle - 50.0).abs() < 0.001);
        std::fs::remove_dir_all(&dir).ok();
    }
}
