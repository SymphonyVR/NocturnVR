#![allow(dead_code)]

use crate::color::{RgbGain, cct_to_rgb_gain, clamp_f32};

pub const MINUTES_PER_DAY: f32 = 1440.0;

pub const RAMP_START_MIN: u16 = 30; // 00:30
pub const RAMP_END_MIN: u16 = 180; // 03:00
pub const HOLD_END_MIN: u16 = 600; // 10:00
pub const DAY_CCT: f32 = 6500.0;
pub const NIGHT_CCT: f32 = 2500.0;
pub const DAY_LUM: f32 = 1.0;
pub const NIGHT_LUM: f32 = 0.65;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScheduleConfig {
    pub ramp_start_min: u16,
    pub ramp_end_min: u16,
    pub hold_end_min: u16,
    pub day_cct: f32,
    pub night_cct: f32,
    pub day_lum: f32,
    pub night_lum: f32,
}

impl ScheduleConfig {
    pub const DEFAULT: Self = Self {
        ramp_start_min: RAMP_START_MIN,
        ramp_end_min: RAMP_END_MIN,
        hold_end_min: HOLD_END_MIN,
        day_cct: DAY_CCT,
        night_cct: NIGHT_CCT,
        day_lum: DAY_LUM,
        night_lum: NIGHT_LUM,
    };

    /// Evaluate `(cct, luminance)` for `minutes_since_midnight` in `[0, 1440)`.
    /// Handles midnight wrap-around cleanly even when `ramp_start_min > ramp_end_min`.
    pub fn evaluate(&self, minutes_since_midnight: f32) -> (f32, f32) {
        let start = self.ramp_start_min as f32;
        let end = self.ramp_end_min as f32;
        let hold_end = self.hold_end_min as f32;

        let ramp_dur = circular_distance(start, end);
        let hold_dur = circular_distance(end, hold_end);
        let elapsed = circular_distance(start, minutes_since_midnight);

        if ramp_dur > 0.0 && elapsed < ramp_dur {
            let t = clamp_f32(elapsed / ramp_dur, 0.0, 1.0);
            let s = t * t * (3.0 - 2.0 * t);
            let cct = self.day_cct + (self.night_cct - self.day_cct) * s;
            let lum = self.day_lum + (self.night_lum - self.day_lum) * s;
            (cct, lum)
        } else if elapsed < ramp_dur + hold_dur {
            (self.night_cct, self.night_lum)
        } else {
            (self.day_cct, self.day_lum)
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LightingMode {
    Auto,
    Day,
    Evening,
    Night,
    DeepSleep,
    Off,
    Custom { cct: f32, lum: f32 },
}

impl LightingMode {
    pub fn evaluate(self, cfg: &ScheduleConfig, minutes_since_midnight: f32) -> (f32, f32, RgbGain) {
        match self {
            Self::Auto => {
                let (cct, lum) = cfg.evaluate(minutes_since_midnight);
                (cct, lum, cct_to_rgb_gain(cct, lum))
            }
            Self::Day => (6500.0, 1.0, cct_to_rgb_gain(6500.0, 1.0)),
            Self::Evening => (3200.0, 0.85, cct_to_rgb_gain(3200.0, 0.85)),
            Self::Night => (2500.0, 0.65, cct_to_rgb_gain(2500.0, 0.65)),
            Self::DeepSleep => (1900.0, 0.45, cct_to_rgb_gain(1900.0, 0.45)),
            Self::Off => (6500.0, 1.0, RgbGain::NEUTRAL),
            Self::Custom { cct, lum } => {
                let c = clamp_f32(cct, 1667.0, 25000.0);
                let l = clamp_f32(lum, 0.05, 1.0);
                (c, l, cct_to_rgb_gain(c, l))
            }
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::Day => "Day",
            Self::Evening => "Evening",
            Self::Night => "Night",
            Self::DeepSleep => "DeepSleep",
            Self::Off => "Off",
            Self::Custom { .. } => "Custom",
        }
    }
}

#[inline]
fn circular_distance(from_min: f32, to_min: f32) -> f32 {
    let mut d = to_min - from_min;
    let cycles = (d / MINUTES_PER_DAY) as i32;
    d -= (cycles as f32) * MINUTES_PER_DAY;
    if d < 0.0 {
        d += MINUTES_PER_DAY;
    }
    if d >= MINUTES_PER_DAY {
        d -= MINUTES_PER_DAY;
    }
    d
}

#[cfg(target_os = "windows")]
pub fn local_minutes_since_midnight() -> f32 {
    use windows_sys::Win32::Foundation::SYSTEMTIME;
    use windows_sys::Win32::System::SystemInformation::GetLocalTime;

    let mut st = SYSTEMTIME {
        wYear: 0,
        wMonth: 0,
        wDayOfWeek: 0,
        wDay: 0,
        wHour: 0,
        wMinute: 0,
        wSecond: 0,
        wMilliseconds: 0,
    };
    unsafe {
        GetLocalTime(&mut st);
    }
    (st.wHour as f32) * 60.0 + (st.wMinute as f32) + (st.wSecond as f32) / 60.0
}

#[cfg(target_os = "linux")]
pub fn local_minutes_since_midnight() -> f32 {
    #[repr(C)]
    struct Tm {
        tm_sec: i32,
        tm_min: i32,
        tm_hour: i32,
        tm_mday: i32,
        tm_mon: i32,
        tm_year: i32,
        tm_wday: i32,
        tm_yday: i32,
        tm_isdst: i32,
        tm_gmtoff: isize,
        tm_zone: *const u8,
    }

    unsafe extern "C" {
        fn time(tloc: *mut isize) -> isize;
        fn localtime_r(timep: *const isize, result: *mut Tm) -> *mut Tm;
    }

    let now = unsafe { time(core::ptr::null_mut()) };
    let mut tm = Tm {
        tm_sec: 0,
        tm_min: 0,
        tm_hour: 0,
        tm_mday: 0,
        tm_mon: 0,
        tm_year: 0,
        tm_wday: 0,
        tm_yday: 0,
        tm_isdst: 0,
        tm_gmtoff: 0,
        tm_zone: core::ptr::null(),
    };
    let res = unsafe { localtime_r(&now, &mut tm) };
    if res.is_null() {
        return 0.0;
    }
    (tm.tm_hour as f32) * 60.0 + (tm.tm_min as f32) + (tm.tm_sec as f32) / 60.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx(a: f32, b: f32, eps: f32) -> bool {
        let d = a - b;
        (if d < 0.0 { -d } else { d }) <= eps
    }

    #[test]
    fn default_schedule_ramps_and_holds() {
        let cfg = ScheduleConfig::DEFAULT;
        assert_eq!(cfg.evaluate(0.0), (6500.0, 1.0));
        assert_eq!(cfg.evaluate(30.0), (6500.0, 1.0));

        let (mid_cct, mid_lum) = cfg.evaluate(105.0);
        assert!(approx(mid_cct, 4500.0, 0.01), "mid_cct={mid_cct}");
        assert!(approx(mid_lum, 0.825, 1e-4), "mid_lum={mid_lum}");

        assert_eq!(cfg.evaluate(180.0), (2500.0, 0.65));
        assert_eq!(cfg.evaluate(599.0), (2500.0, 0.65));
        assert_eq!(cfg.evaluate(600.0), (6500.0, 1.0));
    }

    #[test]
    fn midnight_wrap_around_schedule() {
        let cfg = ScheduleConfig {
            ramp_start_min: 23 * 60 + 30,
            ramp_end_min: 2 * 60 + 30,
            hold_end_min: 7 * 60,
            day_cct: 6500.0,
            night_cct: 2500.0,
            day_lum: 1.0,
            night_lum: 0.65,
        };
        assert_eq!(cfg.evaluate(23.0 * 60.0), (6500.0, 1.0));
        assert_eq!(cfg.evaluate(23.0 * 60.0 + 30.0), (6500.0, 1.0));

        let (mid_cct, mid_lum) = cfg.evaluate(60.0);
        assert!(approx(mid_cct, 4500.0, 0.01), "mid_cct={mid_cct}");
        assert!(approx(mid_lum, 0.825, 1e-4), "mid_lum={mid_lum}");

        assert_eq!(cfg.evaluate(150.0), (2500.0, 0.65));
        assert_eq!(cfg.evaluate(419.0), (2500.0, 0.65));
        assert_eq!(cfg.evaluate(420.0), (6500.0, 1.0));
    }

    #[test]
    fn off_mode_returns_neutral_gain() {
        let (_, _, gains) = LightingMode::Off.evaluate(&ScheduleConfig::DEFAULT, 200.0);
        assert_eq!(gains, RgbGain::NEUTRAL);
    }
}
