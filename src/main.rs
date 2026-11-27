#![cfg_attr(not(feature = "control"), no_std)]
#![cfg_attr(not(feature = "control"), no_main)]
#![cfg_attr(
    all(feature = "control", target_os = "windows"),
    windows_subsystem = "windows"
)]

#[cfg(not(feature = "control"))]
mod headless {
    use core::panic::PanicInfo;
    use nocturn_vr::color::RgbGain;
    use nocturn_vr::openvr::{OpenVr, VR_EVENT_QUIT};
    use nocturn_vr::reactor::{KernelReactor, WakeReason, enter_low_power_mode};
    use nocturn_vr::schedule::{ScheduleConfig, local_minutes_since_midnight};

    #[cfg(all(target_os = "windows", target_env = "msvc"))]
    mod msvc_shims {
        use core::ffi::c_void;

        #[unsafe(no_mangle)]
        pub static _fltused: i32 = 0;

        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn memcpy(
            dest: *mut c_void,
            src: *const c_void,
            n: usize,
        ) -> *mut c_void {
            let d = dest as *mut u8;
            let s = src as *const u8;
            let mut i = 0usize;
            while i < n {
                unsafe {
                    let b = core::ptr::read_volatile(s.add(i));
                    core::ptr::write_volatile(d.add(i), b);
                }
                i += 1;
            }
            dest
        }

        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn memset(dest: *mut c_void, c: i32, n: usize) -> *mut c_void {
            let d = dest as *mut u8;
            let byte = c as u8;
            let mut i = 0usize;
            while i < n {
                unsafe {
                    core::ptr::write_volatile(d.add(i), byte);
                }
                i += 1;
            }
            dest
        }

        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn memcmp(s1: *const c_void, s2: *const c_void, n: usize) -> i32 {
            let p1 = s1 as *const u8;
            let p2 = s2 as *const u8;
            let mut i = 0usize;
            while i < n {
                let a = unsafe { core::ptr::read_volatile(p1.add(i)) };
                let b = unsafe { core::ptr::read_volatile(p2.add(i)) };
                if a != b {
                    return (a as i32) - (b as i32);
                }
                i += 1;
            }
            0
        }
    }

    #[cfg(target_os = "windows")]
    mod sys {
        use windows_sys::Win32::System::Threading::ExitProcess;

        pub fn exit(code: u32) -> ! {
            unsafe { ExitProcess(code) }
        }
    }

    #[cfg(target_os = "linux")]
    mod sys {
        unsafe extern "C" {
            fn _exit(status: i32) -> !;
        }

        pub fn exit(code: u32) -> ! {
            unsafe { _exit(code as i32) }
        }
    }

    fn run_daemon() -> u32 {
        enter_low_power_mode();
        let Ok(vr) = OpenVr::init_background() else {
            return 1;
        };
        let Some(mut reactor) = KernelReactor::new(false) else {
            vr.shutdown();
            return 2;
        };
        reactor.attach_steamvr_processes();

        let mut prev_gains: Option<RgbGain> = None;

        loop {
            let now_min = local_minutes_since_midnight();
            let (cct, lum) = ScheduleConfig::DEFAULT.evaluate(now_min);
            let gains = nocturn_vr::color::cct_to_rgb_gain(cct, lum);
            let changed = match prev_gains {
                Some(prev) => gains.differs_from(prev, 0.002),
                None => true,
            };
            if changed && vr.set_color_gains(gains.r, gains.g, gains.b).is_ok() {
                prev_gains = Some(gains);
            }

            let reference = prev_gains.unwrap_or(gains);
            if let Some(delay_ms) =
                ScheduleConfig::DEFAULT.next_wake_delay_ms(now_min, reference, 0.002)
            {
                reactor.arm_timer_ms(delay_ms);
            } else {
                reactor.disarm_timer();
            }

            match reactor.wait_blocking() {
                WakeReason::Timer => {}
                WakeReason::VrMonitorExited => {
                    let mut quit = false;
                    while let Some(ev) = vr.poll_next_event() {
                        if ev.event_type == VR_EVENT_QUIT {
                            quit = true;
                        }
                    }
                    if quit {
                        let _ = vr.set_color_gains(1.0, 1.0, 1.0);
                        vr.acknowledge_quit_exiting();
                        vr.shutdown();
                        return 0;
                    }
                    reactor.detach_vrmonitor();
                }
                WakeReason::VrServerExited => {
                    let _ = vr.set_color_gains(1.0, 1.0, 1.0);
                    vr.shutdown();
                    return 0;
                }
                WakeReason::Signal | WakeReason::SteamVrDirChanged => {}
            }
        }
    }

    #[cfg(target_os = "windows")]
    #[unsafe(no_mangle)]
    pub extern "system" fn WinMainCRTStartup() -> ! {
        let code = run_daemon();
        sys::exit(code);
    }

    #[cfg(target_os = "linux")]
    #[unsafe(no_mangle)]
    pub extern "C" fn main(_argc: i32, _argv: *const *const u8) -> i32 {
        run_daemon() as i32
    }

    #[panic_handler]
    fn panic(_info: &PanicInfo) -> ! {
        sys::exit(255);
    }
}

#[cfg(feature = "control")]
fn main() -> std::process::ExitCode {
    use std::process::ExitCode;
    use nocturn_vr::{cli, daemon, ipc, tray};

    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(first) = args.first()
        && first != "daemon"
        && first != "--autolaunch"
    {
        #[cfg(target_os = "windows")]
        unsafe {
            windows_sys::Win32::System::Console::AttachConsole(
                windows_sys::Win32::System::Console::ATTACH_PARENT_PROCESS,
            );
        }
        return cli::run_cli(&args);
    }

    nocturn_vr::reactor::enter_low_power_mode();
    nocturn_vr::manifest::ensure_auto_installed();
    let autolaunch = args.iter().any(|a| a == "--autolaunch");
    let state = daemon::SharedState::new(autolaunch);

    let ipc_state = state.clone();
    let _ipc_handle = ipc::spawn_server(move |line| daemon::handle_ipc_line(&ipc_state, line));

    let vr_state = state.clone();
    let vr_handle = std::thread::spawn(move || daemon::run_vr_loop(vr_state));

    tray::run_tray(state.clone());

    state.request_quit();
    let _ = vr_handle.join();
    ExitCode::SUCCESS
}
