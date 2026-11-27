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

    /// Compute exact milliseconds until the schedule's gains next differ from `current_gains`
    /// by more than `threshold` (or the next phase boundary). Returns `Some(ms >= 1000)`.
    pub fn next_wake_delay_ms(
        &self,
        minutes_since_midnight: f32,
        current_gains: RgbGain,
        threshold: f32,
    ) -> Option<u64> {
        let start = self.ramp_start_min as f32;
        let end = self.ramp_end_min as f32;
        let hold_end = self.hold_end_min as f32;

        let ramp_dur = circular_distance(start, end);
        let hold_dur = circular_distance(end, hold_end);
        let elapsed = circular_distance(start, minutes_since_midnight);

        if ramp_dur > 0.0 && elapsed < ramp_dur {
            let night_gains = cct_to_rgb_gain(self.night_cct, self.night_lum);
            if !night_gains.differs_from(current_gains, threshold) {
                return Some(mins_to_ms(ramp_dur + hold_dur - elapsed));
            }

            let mut lo = elapsed;
            let mut hi = ramp_dur;
            let mut i = 0;
            while i < 18 {
                let mid = 0.5 * (lo + hi);
                let t = clamp_f32(mid / ramp_dur, 0.0, 1.0);
                let s = t * t * (3.0 - 2.0 * t);
                let cct = self.day_cct + (self.night_cct - self.day_cct) * s;
                let lum = self.day_lum + (self.night_lum - self.day_lum) * s;
                if cct_to_rgb_gain(cct, lum).differs_from(current_gains, threshold) {
                    hi = mid;
                } else {
                    lo = mid;
                }
                i += 1;
            }

            return Some(mins_to_ms((hi - elapsed) + (0.05 / 60.0)));
        }

        if elapsed < ramp_dur + hold_dur {
            Some(mins_to_ms(ramp_dur + hold_dur - elapsed))
        } else {
            Some(mins_to_ms(MINUTES_PER_DAY - elapsed))
        }
    }
}

#[inline]
fn mins_to_ms(mins: f32) -> u64 {
    if mins <= 0.0 {
        return 1000;
    }
    let ms = (mins * 60_000.0 + 0.5) as u64;
    if ms < 1000 { 1000 } else { ms }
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

    /// Returns `None` for fixed modes so the kernel reactor sleeps indefinitely with zero timer wakeups.
    pub fn next_wake_delay_ms(
        self,
        cfg: &ScheduleConfig,
        minutes_since_midnight: f32,
        current_gains: RgbGain,
        threshold: f32,
    ) -> Option<u64> {
        match self {
            Self::Auto => cfg.next_wake_delay_ms(minutes_since_midnight, current_gains, threshold),
            Self::Day
            | Self::Evening
            | Self::Night
            | Self::DeepSleep
            | Self::Off
            | Self::Custom { .. } => None,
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

    #[test]
    fn fixed_modes_disarm_timer() {
        let cfg = ScheduleConfig::DEFAULT;
        for mode in [
            LightingMode::Day,
            LightingMode::Evening,
            LightingMode::Night,
            LightingMode::DeepSleep,
            LightingMode::Off,
            LightingMode::Custom {
                cct: 3000.0,
                lum: 0.7,
            },
        ] {
            assert_eq!(
                mode.next_wake_delay_ms(&cfg, 105.0, RgbGain::NEUTRAL, 0.002),
                None
            );
        }
    }

    #[test]
    fn day_and_night_holds_sleep_until_exact_boundaries() {
        let cfg = ScheduleConfig::DEFAULT;
        let day_gains = cct_to_rgb_gain(DAY_CCT, DAY_LUM);
        let delay_day = cfg.next_wake_delay_ms(12.0 * 60.0, day_gains, 0.002).unwrap();
        assert!(
            delay_day >= 44_999_000 && delay_day <= 45_001_000,
            "delay_day={delay_day}"
        );

        let night_gains = cct_to_rgb_gain(NIGHT_CCT, NIGHT_LUM);
        let delay_night = cfg
            .next_wake_delay_ms(4.0 * 60.0, night_gains, 0.002)
            .unwrap();
        assert!(
            delay_night >= 21_599_000 && delay_night <= 21_601_000,
            "delay_night={delay_night}"
        );
    }

    #[test]
    fn mid_ramp_computes_exact_threshold_crossing() {
        let cfg = ScheduleConfig::DEFAULT;
        let now = 105.0_f32; // 01:45, midpoint of 00:30..03:00
        let (cct, lum) = cfg.evaluate(now);
        let current = cct_to_rgb_gain(cct, lum);

        let delay_ms = cfg.next_wake_delay_ms(now, current, 0.002).unwrap();
        assert!(delay_ms > 1000 && delay_ms < 600_000, "delay_ms={delay_ms}");

        let wake_min = now + (delay_ms as f32) / 60_000.0;
        let (wc, wl) = cfg.evaluate(wake_min);
        assert!(
            cct_to_rgb_gain(wc, wl).differs_from(current, 0.002),
            "at wake_min={wake_min}, gains did not cross 0.002"
        );

        let pre_min = wake_min - (2.0 / 60.0);
        let (pc, pl) = cfg.evaluate(pre_min);
        assert!(
            !cct_to_rgb_gain(pc, pl).differs_from(current, 0.002),
            "at pre_min={pre_min}, gains crossed 0.002 too early"
        );
    }
}
