use std::sync::{Arc, Condvar, Mutex};

use crate::color::RgbGain;
use crate::openvr::{OpenVr, VR_EVENT_QUIT, steamvr_log_dir};
use crate::reactor::{
    KernelReactor, WakeReason, WakeSignal, enter_low_power_mode, vrserver_log_stamp,
};
use crate::schedule::{LightingMode, ScheduleConfig, local_minutes_since_midnight};

#[derive(Clone, Copy, PartialEq)]
struct TraySig {
    mode: LightingMode,
    connected: bool,
    cct_rounded: i32,
    lum_pct: i32,
}

impl TraySig {
    fn from_parts(mode: LightingMode, connected: bool, cct: f32, lum: f32) -> Self {
        Self {
            mode,
            connected,
            cct_rounded: (cct + 0.5) as i32,
            lum_pct: (lum * 100.0 + 0.5) as i32,
        }
    }
}

pub struct DaemonSnapshot {
    pub mode: LightingMode,
    pub connected: bool,
    pub running: bool,
    pub last_cct: f32,
    pub last_lum: f32,
    pub last_gains: RgbGain,
}

pub struct DaemonState {
    pub mode: LightingMode,
    pub connected: bool,
    pub running: bool,
    pub dirty: bool,
    pub autolaunch: bool,
    pub last_cct: f32,
    pub last_lum: f32,
    pub last_gains: RgbGain,
    pub last_applied: Option<RgbGain>,
    last_tray_sig: Option<TraySig>,
    pub wakeup: Option<Box<dyn Fn() + Send + Sync>>,
    pub vr_signal: Option<WakeSignal>,
}

pub struct SharedState {
    inner: Mutex<DaemonState>,
    cv: Condvar,
}

impl SharedState {
    pub fn new(autolaunch: bool) -> Arc<Self> {
        let (cct, lum, gains) =
            LightingMode::Auto.evaluate(&ScheduleConfig::DEFAULT, local_minutes_since_midnight());
        Arc::new(Self {
            inner: Mutex::new(DaemonState {
                mode: LightingMode::Auto,
                connected: false,
                running: true,
                dirty: true,
                autolaunch,
                last_cct: cct,
                last_lum: lum,
                last_gains: gains,
                last_applied: None,
                last_tray_sig: None,
                wakeup: None,
                vr_signal: None,
            }),
            cv: Condvar::new(),
        })
    }

    pub fn set_wakeup<F: Fn() + Send + Sync + 'static>(&self, f: F) {
        let mut guard = self.inner.lock().unwrap();
        guard.wakeup = Some(Box::new(f));
    }

    pub fn clear_wakeup(&self) {
        let mut guard = self.inner.lock().unwrap();
        guard.wakeup = None;
    }

    pub fn snapshot(&self) -> DaemonSnapshot {
        let g = self.inner.lock().unwrap();
        DaemonSnapshot {
            mode: g.mode,
            connected: g.connected,
            running: g.running,
            last_cct: g.last_cct,
            last_lum: g.last_lum,
            last_gains: g.last_gains,
        }
    }

    pub fn set_mode(&self, mode: LightingMode) {
        let (wakeup, vr_signal) = {
            let mut g = self.inner.lock().unwrap();
            g.mode = mode;
            g.dirty = true;
            let (cct, lum, gains) =
                mode.evaluate(&ScheduleConfig::DEFAULT, local_minutes_since_midnight());
            g.last_cct = cct;
            g.last_lum = lum;
            g.last_gains = gains;
            self.cv.notify_all();
            (
                g.wakeup.as_ref().map(|cb| cb.as_ref() as *const dyn Fn()),
                g.vr_signal,
            )
        };
        if let Some(sig) = vr_signal {
            sig.wake();
        }
        if let Some(cb) = wakeup {
            unsafe { (*cb)() };
        }
    }

    pub fn notify_system_time_change(&self) {
        let (wakeup, vr_signal) = {
            let mut g = self.inner.lock().unwrap();
            g.dirty = true;
            let (cct, lum, gains) =
                g.mode
                    .evaluate(&ScheduleConfig::DEFAULT, local_minutes_since_midnight());
            g.last_cct = cct;
            g.last_lum = lum;
            g.last_gains = gains;
            self.cv.notify_all();
            (
                g.wakeup.as_ref().map(|cb| cb.as_ref() as *const dyn Fn()),
                g.vr_signal,
            )
        };
        if let Some(sig) = vr_signal {
            sig.wake();
        }
        if let Some(cb) = wakeup {
            unsafe { (*cb)() };
        }
    }

    pub fn request_quit(&self) {
        let (wakeup, vr_signal) = {
            let mut g = self.inner.lock().unwrap();
            g.running = false;
            self.cv.notify_all();
            (
                g.wakeup.as_ref().map(|cb| cb.as_ref() as *const dyn Fn()),
                g.vr_signal,
            )
        };
        if let Some(sig) = vr_signal {
            sig.wake();
        }
        if let Some(cb) = wakeup {
            unsafe { (*cb)() };
        }
    }

    pub fn wait_while_running(&self) {
        let mut g = self.inner.lock().unwrap();
        while g.running {
            g = self.cv.wait(g).unwrap();
        }
    }

    fn notify_tray_if_changed(&self) {
        let wakeup = {
            let mut g = self.inner.lock().unwrap();
            let sig = TraySig::from_parts(g.mode, g.connected, g.last_cct, g.last_lum);
            if g.last_tray_sig == Some(sig) && g.running {
                None
            } else {
                g.last_tray_sig = Some(sig);
                g.wakeup.as_ref().map(|cb| cb.as_ref() as *const dyn Fn())
            }
        };
        if let Some(cb) = wakeup {
            unsafe { (*cb)() };
        }
    }
}

pub fn handle_ipc_line(state: &SharedState, line: &str) -> String {
    let mut parts = line.split_whitespace();
    let Some(cmd) = parts.next() else {
        return "ERR empty command".to_string();
    };

    if cmd.eq_ignore_ascii_case("STATUS") {
        let snap = state.snapshot();
        let vr = if snap.connected {
            "connected"
        } else {
            "waiting"
        };
        return format!(
            "OK mode={} cct={:.0} lum={:.2} rgb={:.3},{:.3},{:.3} steamvr={}",
            snap.mode.label(),
            snap.last_cct,
            snap.last_lum,
            snap.last_gains.r,
            snap.last_gains.g,
            snap.last_gains.b,
            vr
        );
    }

    if cmd.eq_ignore_ascii_case("MODE") {
        let Some(arg) = parts.next() else {
            return "ERR usage: MODE <auto|day|evening|night|sleep|off>".to_string();
        };
        let Some(mode) = parse_mode(arg) else {
            return format!("ERR unknown mode '{arg}'");
        };
        state.set_mode(mode);
        return format!("OK mode={}", mode.label());
    }

    if cmd.eq_ignore_ascii_case("SET") {
        let Some(cct_str) = parts.next() else {
            return "ERR usage: SET <cct> [lum]".to_string();
        };
        let Ok(cct) = cct_str.parse::<f32>() else {
            return format!("ERR invalid CCT '{cct_str}'");
        };
        if !(1667.0..=25000.0).contains(&cct) {
            return "ERR CCT must be between 1667 and 25000".to_string();
        }
        let lum = if let Some(lum_str) = parts.next() {
            let Ok(v) = lum_str.parse::<f32>() else {
                return format!("ERR invalid luminance '{lum_str}'");
            };
            if !(0.05..=1.0).contains(&v) {
                return "ERR luminance must be between 0.05 and 1.0".to_string();
            }
            v
        } else {
            1.0
        };
        let mode = LightingMode::Custom { cct, lum };
        state.set_mode(mode);
        return format!("OK mode=Custom cct={cct:.0} lum={lum:.2}");
    }

    if cmd.eq_ignore_ascii_case("QUIT") {
        state.request_quit();
        return "OK shutting_down".to_string();
    }

    format!("ERR unknown command '{cmd}'")
}

pub fn parse_mode(arg: &str) -> Option<LightingMode> {
    if arg.eq_ignore_ascii_case("auto") {
        Some(LightingMode::Auto)
    } else if arg.eq_ignore_ascii_case("day") || arg.eq_ignore_ascii_case("daylight") {
        Some(LightingMode::Day)
    } else if arg.eq_ignore_ascii_case("evening") || arg.eq_ignore_ascii_case("warm") {
        Some(LightingMode::Evening)
    } else if arg.eq_ignore_ascii_case("night") {
        Some(LightingMode::Night)
    } else if arg.eq_ignore_ascii_case("sleep") || arg.eq_ignore_ascii_case("deepsleep") {
        Some(LightingMode::DeepSleep)
    } else if arg.eq_ignore_ascii_case("off") || arg.eq_ignore_ascii_case("bypass") {
        Some(LightingMode::Off)
    } else {
        None
    }
}

fn wait_for_steamvr(reactor: &mut KernelReactor, state: &SharedState) -> Option<OpenVr> {
    reactor.disarm_timer();
    let mut log_dir = [0u8; 512];
    let log_dir_len = steamvr_log_dir(&mut log_dir);
    let mut last_stamp = log_dir_len.and_then(|len| vrserver_log_stamp(&log_dir[..len + 1]));
    if let Some(len) = log_dir_len {
        reactor.watch_steamvr_startup(&log_dir[..len + 1]);
    }

    let result = loop {
        if !state.snapshot().running {
            break None;
        }
        match reactor.wait_blocking() {
            WakeReason::SteamVrDirChanged => {
                if let Some(len) = log_dir_len {
                    let stamp = vrserver_log_stamp(&log_dir[..len + 1]);
                    if stamp == last_stamp {
                        continue;
                    }
                    last_stamp = stamp;
                }
                if let Ok(vr) = OpenVr::init_background() {
                    break Some(vr);
                }
                // vrserver.txt just appeared while vrserver is still booting; coalesce one 2s retry.
                reactor.arm_timer_ms_with_tolerance(2_000, 500);
            }
            WakeReason::Timer => {
                reactor.disarm_timer();
                if let Ok(vr) = OpenVr::init_background() {
                    break Some(vr);
                }
            }
            WakeReason::Signal => {
                if !state.snapshot().running {
                    break None;
                }
            }
            WakeReason::VrMonitorExited | WakeReason::VrServerExited => {}
        }
    };

    reactor.disarm_timer();
    reactor.stop_watching_startup();
    result
}

pub fn run_vr_loop(state: Arc<SharedState>) {
    enter_low_power_mode();
    let Some(mut reactor) = KernelReactor::new(true) else {
        return;
    };
    {
        let mut g = state.inner.lock().unwrap();
        g.vr_signal = reactor.signal();
    }

    loop {
        if !state.snapshot().running {
            break;
        }

        let vr = match OpenVr::init_background() {
            Ok(vr) => vr,
            Err(_) => {
                {
                    let mut g = state.inner.lock().unwrap();
                    g.connected = false;
                    g.last_applied = None;
                }
                state.notify_tray_if_changed();

                match wait_for_steamvr(&mut reactor, &state) {
                    Some(vr) => vr,
                    None => break,
                }
            }
        };

        reactor.stop_watching_startup();
        reactor.attach_steamvr_processes();

        {
            let mut g = state.inner.lock().unwrap();
            g.connected = true;
            g.dirty = true;
            g.last_applied = None;
        }
        state.notify_tray_if_changed();

        let mut steamvr_quit = false;

        loop {
            let (running, mode, prev_applied) = {
                let mut g = state.inner.lock().unwrap();
                g.dirty = false;
                (g.running, g.mode, g.last_applied)
            };

            if !running {
                let _ = vr.set_color_gains(1.0, 1.0, 1.0);
                break;
            }

            let now_min = local_minutes_since_midnight();
            let (cct, lum, gains) = mode.evaluate(&ScheduleConfig::DEFAULT, now_min);
            let changed = prev_applied.map_or(true, |prev| gains.differs_from(prev, 0.002));
            let applied = if changed {
                vr.set_color_gains(gains.r, gains.g, gains.b).is_ok()
            } else {
                false
            };

            let reference = if applied {
                gains
            } else {
                prev_applied.unwrap_or(gains)
            };
            if let Some(delay_ms) =
                mode.next_wake_delay_ms(&ScheduleConfig::DEFAULT, now_min, reference, 0.002)
            {
                reactor.arm_timer_ms(delay_ms);
            } else {
                reactor.disarm_timer();
            }

            {
                let mut g = state.inner.lock().unwrap();
                g.last_cct = cct;
                g.last_lum = lum;
                g.last_gains = gains;
                if applied {
                    g.last_applied = Some(gains);
                }
            }
            state.notify_tray_if_changed();

            match reactor.wait_blocking() {
                WakeReason::Timer | WakeReason::Signal => {}
                WakeReason::VrMonitorExited => {
                    let mut saw_quit = false;
                    while let Some(ev) = vr.poll_next_event() {
                        if ev.event_type == VR_EVENT_QUIT {
                            saw_quit = true;
                        }
                    }
                    if saw_quit {
                        let _ = vr.set_color_gains(1.0, 1.0, 1.0);
                        vr.acknowledge_quit_exiting();
                        steamvr_quit = true;
                        break;
                    }
                    reactor.detach_vrmonitor();
                }
                WakeReason::VrServerExited => {
                    let _ = vr.set_color_gains(1.0, 1.0, 1.0);
                    steamvr_quit = true;
                    break;
                }
                WakeReason::SteamVrDirChanged => {}
            }
        }

        reactor.disarm_timer();
        reactor.detach_steamvr_processes();
        vr.shutdown();

        let should_exit = {
            let mut g = state.inner.lock().unwrap();
            g.connected = false;
            g.last_applied = None;
            if steamvr_quit && g.autolaunch {
                g.running = false;
            }
            !g.running
        };
        state.notify_tray_if_changed();

        if should_exit {
            break;
        }
    }

    let mut g = state.inner.lock().unwrap();
    g.vr_signal = None;
}
