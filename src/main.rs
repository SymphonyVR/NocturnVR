#![no_std]
#![no_main]

mod openvr;

use core::panic::PanicInfo;
use openvr::{OpenVr, OpenVrError};

#[cfg(all(target_os = "windows", target_env = "msvc"))]
mod msvc_shims {
    use core::ffi::c_void;

    #[unsafe(no_mangle)]
    pub static _fltused: i32 = 0;

    #[unsafe(no_mangle)]
    pub unsafe extern "C" fn memcpy(dest: *mut c_void, src: *const c_void, n: usize) -> *mut c_void {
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
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::Storage::FileSystem::WriteFile;
    use windows_sys::Win32::System::Console::{
        ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_OUTPUT_HANDLE,
    };
    use windows_sys::Win32::System::Threading::{ExitProcess, Sleep};

    pub fn init_console() {
        unsafe {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }

    pub fn log_bytes(bytes: &[u8]) {
        let handle = unsafe { GetStdHandle(STD_OUTPUT_HANDLE) };
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            return;
        }
        let mut written: u32 = 0;
        unsafe {
            WriteFile(
                handle,
                bytes.as_ptr(),
                bytes.len() as u32,
                &mut written,
                core::ptr::null_mut(),
            );
        }
    }

    pub fn sleep_ms(ms: u32) {
        unsafe {
            Sleep(ms);
        }
    }

    pub fn exit(code: u32) -> ! {
        unsafe { ExitProcess(code) }
    }
}

#[cfg(target_os = "linux")]
mod sys {
    use core::ffi::c_void;

    #[repr(C)]
    struct Timespec {
        tv_sec: isize,
        tv_nsec: isize,
    }

    unsafe extern "C" {
        fn write(fd: i32, buf: *const c_void, count: usize) -> isize;
        fn nanosleep(req: *const Timespec, rem: *mut Timespec) -> i32;
        fn _exit(status: i32) -> !;
    }

    pub fn init_console() {}

    pub fn log_bytes(bytes: &[u8]) {
        unsafe {
            write(1, bytes.as_ptr() as *const c_void, bytes.len());
        }
    }

    pub fn sleep_ms(ms: u32) {
        let req = Timespec {
            tv_sec: (ms / 1000) as isize,
            tv_nsec: ((ms % 1000) as isize) * 1_000_000,
        };
        unsafe {
            nanosleep(&req, core::ptr::null_mut());
        }
    }

    pub fn exit(code: u32) -> ! {
        unsafe { _exit(code as i32) }
    }
}

fn log_i32(mut n: i32) {
    let mut buf = [0u8; 12];
    let mut idx = buf.len();
    let neg = n < 0;
    if n == 0 {
        sys::log_bytes(b"0");
        return;
    }
    let mut mag: u32 = if neg { n.wrapping_neg() as u32 } else { n as u32 };
    while mag > 0 {
        idx -= 1;
        buf[idx] = b'0' + (mag % 10) as u8;
        mag /= 10;
    }
    if neg {
        idx -= 1;
        buf[idx] = b'-';
    }
    let _ = &mut n;
    sys::log_bytes(&buf[idx..]);
}

fn run_probe() -> u32 {
    sys::init_console();
    sys::log_bytes(b"NocturnVR Phase 1 Probe (Pico 3 Pro hmdDisplayColorGain test)\r\n");

    let vr = match OpenVr::init_background() {
        Ok(vr) => vr,
        Err(OpenVrError::LibraryNotFound) => {
            sys::log_bytes(b"ERROR: openvr_api library not found.\r\n");
            return 1;
        }
        Err(OpenVrError::MissingSymbol) => {
            sys::log_bytes(b"ERROR: missing OpenVR entry point symbol.\r\n");
            return 2;
        }
        Err(OpenVrError::InitFailed(code)) => {
            sys::log_bytes(b"ERROR: VR_InitInternal failed with EVRInitError ");
            log_i32(code);
            sys::log_bytes(b" (is SteamVR running?).\r\n");
            return 3;
        }
        Err(OpenVrError::InterfaceFailed(code)) => {
            sys::log_bytes(b"ERROR: VR_GetGenericInterface failed with code ");
            log_i32(code);
            sys::log_bytes(b".\r\n");
            return 4;
        }
        Err(OpenVrError::SettingsError(code)) => {
            sys::log_bytes(b"ERROR: OpenVR settings error ");
            log_i32(code);
            sys::log_bytes(b".\r\n");
            return 5;
        }
    };

    if let Err(OpenVrError::SettingsError(code)) = vr.set_color_gains(1.0, 0.50, 0.23) {
        sys::log_bytes(b"ERROR: SetFloat failed with EVRSettingsError ");
        log_i32(code);
        sys::log_bytes(b".\r\n");
        vr.shutdown();
        return 5;
    }

    sys::log_bytes(b"Applied warm gains (1.00, 0.50, 0.23) - holding for 5 seconds...\r\n");
    sys::sleep_ms(5000);

    if let Err(OpenVrError::SettingsError(code)) = vr.set_color_gains(1.0, 1.0, 1.0) {
        sys::log_bytes(b"ERROR: Failed to restore neutral gains, EVRSettingsError ");
        log_i32(code);
        sys::log_bytes(b".\r\n");
        vr.shutdown();
        return 6;
    }

    sys::log_bytes(b"Restored gains (1.00, 1.00, 1.00) and shutting down.\r\n");
    vr.shutdown();
    0
}

#[cfg(target_os = "windows")]
#[unsafe(no_mangle)]
pub extern "system" fn WinMainCRTStartup() -> ! {
    let code = run_probe();
    sys::exit(code);
}

#[cfg(target_os = "linux")]
#[unsafe(no_mangle)]
pub extern "C" fn main(_argc: i32, _argv: *const *const u8) -> i32 {
    run_probe() as i32
}

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    sys::exit(255);
}
