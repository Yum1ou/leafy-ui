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

#[cfg(test)]
mod tests {
    use super::*;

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
