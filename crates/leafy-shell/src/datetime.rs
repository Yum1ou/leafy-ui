//! Calendar maths and a tiny `strftime` subset, without `chrono`.
//!
//! Time zone comes from libc's `localtime_r` (already linked by std), which
//! honours `/etc/localtime` and `TZ` on glibc and musl alike. Dates are
//! converted with Howard Hinnant's civil-from-days algorithm, so no lookup
//! tables and no allocation.

use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DateTime {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    pub weekday: u32, // 0 = Sunday
    /// Offset from UTC in seconds.
    pub utc_offset: i32,
}

/// Days from 1970-01-01 to `y-m-d` (proleptic Gregorian).
pub fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y } as i64;
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as i64; // [0, 399]
    let mp = (m as i64 + 9) % 12; // [0, 11]
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Inverse of [`days_from_civil`].
pub fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    ((if m <= 2 { y + 1 } else { y }) as i32, m as u32, d as u32)
}

fn local_offset(epoch: i64) -> i32 {
    // SAFETY: `localtime_r` writes into a caller-owned `tm`; the pointer is
    // valid for the duration of the call and the input is a plain time_t.
    #[cfg(unix)]
    unsafe {
        let t = epoch as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&t, &mut tm).is_null() {
            return 0;
        }
        tm.tm_gmtoff as i32
    }
    #[cfg(not(unix))]
    {
        let _ = epoch;
        0
    }
}

impl DateTime {
    pub fn from_unix(epoch: i64) -> Self {
        let offset = local_offset(epoch);
        let local = epoch + offset as i64;
        let days = local.div_euclid(86_400);
        let secs = local.rem_euclid(86_400);
        let (year, month, day) = civil_from_days(days);
        // 1970-01-01 was a Thursday (4).
        let weekday = (days + 4).rem_euclid(7) as u32;
        Self {
            year,
            month,
            day,
            hour: (secs / 3600) as u32,
            minute: ((secs % 3600) / 60) as u32,
            second: (secs % 60) as u32,
            weekday,
            utc_offset: offset,
        }
    }

    pub fn now() -> Self {
        let epoch = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        Self::from_unix(epoch)
    }

    pub fn month_name(&self, short: bool) -> &'static str {
        const LONG: [&str; 12] = [
            "January",
            "February",
            "March",
            "April",
            "May",
            "June",
            "July",
            "August",
            "September",
            "October",
            "November",
            "December",
        ];
        const SHORT: [&str; 12] = [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ];
        let index = (self.month.saturating_sub(1) as usize).min(11);
        if short {
            SHORT[index]
        } else {
            LONG[index]
        }
    }

    pub fn weekday_name(&self, short: bool) -> &'static str {
        const LONG: [&str; 7] = [
            "Sunday",
            "Monday",
            "Tuesday",
            "Wednesday",
            "Thursday",
            "Friday",
            "Saturday",
        ];
        const SHORT: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
        let index = (self.weekday as usize).min(6);
        if short {
            SHORT[index]
        } else {
            LONG[index]
        }
    }

    /// `strftime` subset: `%H %I %M %S %p %d %e %m %b %B %a %A %Y %y %%`.
    /// Unknown specifiers are emitted literally instead of panicking.
    pub fn format(&self, fmt: &str) -> String {
        let mut out = String::with_capacity(fmt.len() + 8);
        let mut chars = fmt.chars();
        while let Some(c) = chars.next() {
            if c != '%' {
                out.push(c);
                continue;
            }
            match chars.next() {
                Some('H') => out.push_str(&format!("{:02}", self.hour)),
                Some('I') => {
                    let h = if self.hour % 12 == 0 {
                        12
                    } else {
                        self.hour % 12
                    };
                    out.push_str(&format!("{h:02}"));
                }
                Some('M') => out.push_str(&format!("{:02}", self.minute)),
                Some('S') => out.push_str(&format!("{:02}", self.second)),
                Some('p') => out.push_str(if self.hour < 12 { "AM" } else { "PM" }),
                Some('d') => out.push_str(&format!("{:02}", self.day)),
                Some('e') => out.push_str(&format!("{:>2}", self.day)),
                Some('m') => out.push_str(&format!("{:02}", self.month)),
                Some('b') => out.push_str(self.month_name(true)),
                Some('B') => out.push_str(self.month_name(false)),
                Some('a') => out.push_str(self.weekday_name(true)),
                Some('A') => out.push_str(self.weekday_name(false)),
                Some('Y') => out.push_str(&self.year.to_string()),
                Some('y') => out.push_str(&format!("{:02}", self.year.rem_euclid(100))),
                Some('%') => out.push('%'),
                Some(other) => {
                    out.push('%');
                    out.push(other);
                }
                None => out.push('%'),
            }
        }
        out
    }
}

/// Whole hours offset, for display in settings.
pub fn utc_offset_label(offset_seconds: i32) -> String {
    let sign = if offset_seconds < 0 { '-' } else { '+' };
    let abs = offset_seconds.abs();
    format!("UTC{sign}{:02}:{:02}", abs / 3600, (abs % 3600) / 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_round_trip() {
        for (y, m, d) in [
            (1970, 1, 1),
            (2000, 2, 29),
            (2026, 12, 10),
            (1999, 12, 31),
            (2100, 3, 1),
        ] {
            let days = days_from_civil(y, m, d);
            assert_eq!(civil_from_days(days), (y, m, d));
        }
    }

    #[test]
    fn epoch_is_thursday() {
        let dt = DateTime::from_unix(0);
        // Offset-independent fields: epoch is 1970-01-01.
        assert_eq!((dt.year, dt.month, dt.day), (1970, 1, 1));
        assert_eq!(dt.weekday_name(false), "Thursday");
    }

    #[test]
    fn formats_known_instant() {
        // 2026-12-10T00:00:00Z; choose an offset-free way: derive from
        // components using the same offset libc reports.
        let epoch = days_from_civil(2026, 12, 10) * 86_400 + 13 * 3600 + 5 * 60 + 9;
        let dt = DateTime::from_unix(epoch);
        // The local wall clock is shifted by the local offset, so compare
        // against the offset-adjusted expectation instead of a fixed string.
        let expected_hour = (13 + dt.utc_offset / 3600).rem_euclid(24) as u32;
        assert_eq!(dt.hour, expected_hour);
        assert_eq!(dt.month_name(true), "Dec");
        assert_eq!(dt.weekday_name(true), "Thu");
        assert_eq!(dt.format("%M:%S"), "05:09");
    }

    #[test]
    fn unknown_specifiers_are_literal() {
        let dt = DateTime::from_unix(0);
        assert_eq!(dt.format("%Q"), "%Q");
        assert_eq!(dt.format("100%%"), "100%");
        assert_eq!(dt.format("%"), "%");
    }

    #[test]
    fn twelve_hour_clock() {
        let midnight = DateTime::from_unix(0);
        assert_eq!(midnight.format("%I %p").ends_with("AM"), true);
    }

    #[test]
    fn offset_label() {
        assert_eq!(utc_offset_label(7200), "UTC+02:00");
        assert_eq!(utc_offset_label(-18000), "UTC-05:00");
        assert_eq!(utc_offset_label(0), "UTC+00:00");
    }
}
