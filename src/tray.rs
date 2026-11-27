use std::sync::Arc;

use crate::daemon::SharedState;

/// Generates a 16x16 RGBA crescent moon icon.
fn moon_icon_rgba() -> [u8; 16 * 16 * 4] {
    let mut out = [0u8; 16 * 16 * 4];
    let mut y = 0usize;
    while y < 16 {
        let mut x = 0usize;
        while x < 16 {
            let fx = x as f32 + 0.5;
            let fy = y as f32 + 0.5;
            let dx_outer = fx - 8.0;
            let dy_outer = fy - 8.0;
            let d_outer = dx_outer * dx_outer + dy_outer * dy_outer;

            let dx_cut = fx - 10.6;
            let dy_cut = fy - 6.2;
            let d_cut = dx_cut * dx_cut + dy_cut * dy_cut;

            let idx = (y * 16 + x) * 4;
            if d_outer <= 39.0 && d_cut >= 24.5 {
                out[idx] = 255;
                out[idx + 1] = 192;
                out[idx + 2] = 64;
                out[idx + 3] = 255;
            }
            x += 1;
        }
        y += 1;
    }
    out
}

pub fn run_tray(state: Arc<SharedState>) {
    platform::run_tray(state);
}

#[cfg(target_os = "windows")]
mod platform {
    use core::ffi::c_void;
    use std::sync::atomic::{AtomicIsize, Ordering};
    use std::sync::{Arc, OnceLock};

    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Shell::{
        NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
        Shell_NotifyIconW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreateIcon, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon,
        DestroyMenu, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW, HWND_MESSAGE,
        IDC_ARROW, LoadCursorW, MF_CHECKED, MF_GRAYED, MF_SEPARATOR, MF_STRING, MSG, PostMessageW,
        PostQuitMessage, RegisterClassW, SetForegroundWindow, TPM_BOTTOMALIGN, TPM_LEFTALIGN,
        TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage, WM_APP, WM_CLOSE, WM_COMMAND,
        WM_DESTROY, WM_LBUTTONUP, WM_NULL, WM_POWERBROADCAST, WM_RBUTTONUP, WM_TIMECHANGE,
        WNDCLASSW,
    };

    use super::moon_icon_rgba;
    use crate::daemon::SharedState;
    use crate::manifest;
    use crate::schedule::LightingMode;

    const WM_TRAY_ICON: u32 = WM_APP + 1;
    const WM_TRAY_SYNC: u32 = WM_APP + 2;
    const TRAY_ICON_ID: u32 = 1;

    const CMD_AUTO: usize = 1001;
    const CMD_DAY: usize = 1002;
    const CMD_EVENING: usize = 1003;
    const CMD_NIGHT: usize = 1004;
    const CMD_SLEEP: usize = 1005;
    const CMD_OFF: usize = 1006;
    const CMD_REGISTER: usize = 1010;
    const CMD_UNREGISTER: usize = 1011;
    const CMD_QUIT: usize = 1099;

    static STATE: OnceLock<Arc<SharedState>> = OnceLock::new();
    static TRAY_HWND: AtomicIsize = AtomicIsize::new(0);
    static TRAY_ICON: AtomicIsize = AtomicIsize::new(0);

    fn wide_z(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(core::iter::once(0)).collect()
    }

    fn fill_tip(dst: &mut [u16; 128], text: &str) {
        dst.fill(0);
        for (i, unit) in text.encode_utf16().take(127).enumerate() {
            dst[i] = unit;
        }
    }

    fn build_tooltip(state: &SharedState) -> String {
        let snap = state.snapshot();
        let vr = if snap.connected { "SteamVR" } else { "Waiting" };
        format!(
            "NocturnVR - {} ({:.0}K, {:.0}%) [{}]",
            snap.mode.label(),
            snap.last_cct,
            snap.last_lum * 100.0,
            vr
        )
    }

    fn create_moon_hicon() -> *mut c_void {
        let rgba = moon_icon_rgba();
        let mut bgra = [0u8; 16 * 16 * 4];
        let mut and_mask = [0u8; 16 * 2];
        for i in 0..(16 * 16) {
            let r = rgba[i * 4];
            let g = rgba[i * 4 + 1];
            let b = rgba[i * 4 + 2];
            let a = rgba[i * 4 + 3];
            bgra[i * 4] = b;
            bgra[i * 4 + 1] = g;
            bgra[i * 4 + 2] = r;
            bgra[i * 4 + 3] = a;
            if a == 0 {
                let row = i / 16;
                let col = i % 16;
                and_mask[row * 2 + (col / 8)] |= 1 << (7 - (col % 8));
            }
        }
        unsafe {
            CreateIcon(
                core::ptr::null_mut(),
                16,
                16,
                1,
                32,
                and_mask.as_ptr(),
                bgra.as_ptr(),
            )
        }
    }

    fn make_nid(hwnd: HWND, hicon: *mut c_void, tip: &str) -> NOTIFYICONDATAW {
        let mut nid: NOTIFYICONDATAW = unsafe { core::mem::zeroed() };
        nid.cbSize = core::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = TRAY_ICON_ID;
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
        nid.uCallbackMessage = WM_TRAY_ICON;
        nid.hIcon = hicon;
        fill_tip(&mut nid.szTip, tip);
        nid
    }

    fn show_context_menu(hwnd: HWND) {
        let Some(state) = STATE.get() else {
            return;
        };
        let snap = state.snapshot();
        let menu = unsafe { CreatePopupMenu() };
        if menu.is_null() {
            return;
        }

        let header = wide_z(&format!(
            "NocturnVR: {} ({:.0}K, {:.0}%)",
            snap.mode.label(),
            snap.last_cct,
            snap.last_lum * 100.0
        ));
        unsafe {
            AppendMenuW(menu, MF_STRING | MF_GRAYED, 0, header.as_ptr());
            AppendMenuW(menu, MF_SEPARATOR, 0, core::ptr::null());
        }

        let modes = [
            (CMD_AUTO, "Auto Schedule", matches!(snap.mode, LightingMode::Auto)),
            (CMD_DAY, "Day (6500K)", matches!(snap.mode, LightingMode::Day)),
            (CMD_EVENING, "Evening (3200K)", matches!(snap.mode, LightingMode::Evening)),
            (CMD_NIGHT, "Night (2500K)", matches!(snap.mode, LightingMode::Night)),
            (CMD_SLEEP, "Deep Sleep (1900K)", matches!(snap.mode, LightingMode::DeepSleep)),
            (CMD_OFF, "Off (Bypass)", matches!(snap.mode, LightingMode::Off)),
        ];
        for (id, label, active) in modes {
            let flags = if active { MF_STRING | MF_CHECKED } else { MF_STRING };
            let w = wide_z(label);
            unsafe {
                AppendMenuW(menu, flags, id, w.as_ptr());
            }
        }

        let reg_label = wide_z("Install SteamVR Auto-Launch");
        let unreg_label = wide_z("Uninstall SteamVR Auto-Launch");
        let quit_label = wide_z("Quit");
        unsafe {
            AppendMenuW(menu, MF_SEPARATOR, 0, core::ptr::null());
            AppendMenuW(menu, MF_STRING, CMD_REGISTER, reg_label.as_ptr());
            AppendMenuW(menu, MF_STRING, CMD_UNREGISTER, unreg_label.as_ptr());
            AppendMenuW(menu, MF_STRING, CMD_QUIT, quit_label.as_ptr());
        }

        let mut pt = POINT { x: 0, y: 0 };
        unsafe {
            GetCursorPos(&mut pt);
            SetForegroundWindow(hwnd);
            TrackPopupMenu(
                menu,
                TPM_BOTTOMALIGN | TPM_LEFTALIGN | TPM_RIGHTBUTTON,
                pt.x,
                pt.y,
                0,
                hwnd,
                core::ptr::null(),
            );
            PostMessageW(hwnd, WM_NULL, 0, 0);
            DestroyMenu(menu);
        }
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_TRAY_ICON => {
                let event = (lparam & 0xFFFF) as u32;
                if event == WM_RBUTTONUP || event == WM_LBUTTONUP {
                    show_context_menu(hwnd);
                }
                0
            }
            WM_TRAY_SYNC => {
                if let Some(state) = STATE.get() {
                    if !state.snapshot().running {
                        unsafe { DestroyWindow(hwnd) };
                    } else {
                        let hicon = TRAY_ICON.load(Ordering::Relaxed) as *mut c_void;
                        let nid = make_nid(hwnd, hicon, &build_tooltip(state));
                        unsafe { Shell_NotifyIconW(NIM_MODIFY, &nid) };
                    }
                }
                0
            }
            WM_COMMAND => {
                let cmd = wparam & 0xFFFF;
                if let Some(state) = STATE.get() {
                    match cmd {
                        CMD_AUTO => state.set_mode(LightingMode::Auto),
                        CMD_DAY => state.set_mode(LightingMode::Day),
                        CMD_EVENING => state.set_mode(LightingMode::Evening),
                        CMD_NIGHT => state.set_mode(LightingMode::Night),
                        CMD_SLEEP => state.set_mode(LightingMode::DeepSleep),
                        CMD_OFF => state.set_mode(LightingMode::Off),
                        CMD_REGISTER => {
                            let _ = manifest::register_autolaunch();
                        }
                        CMD_UNREGISTER => {
                            let _ = manifest::unregister_autolaunch();
                        }
                        CMD_QUIT => {
                            state.request_quit();
                            unsafe { DestroyWindow(hwnd) };
                        }
                        _ => {}
                    }
                }
                0
            }
            WM_TIMECHANGE | WM_POWERBROADCAST => {
                if let Some(state) = STATE.get() {
                    state.notify_system_time_change();
                }
                0
            }
            WM_CLOSE => {
                unsafe { DestroyWindow(hwnd) };
                0
            }
            WM_DESTROY => {
                let mut nid: NOTIFYICONDATAW = unsafe { core::mem::zeroed() };
                nid.cbSize = core::mem::size_of::<NOTIFYICONDATAW>() as u32;
                nid.hWnd = hwnd;
                nid.uID = TRAY_ICON_ID;
                unsafe {
                    Shell_NotifyIconW(NIM_DELETE, &nid);
                    PostQuitMessage(0);
                }
                0
            }
            _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
        }
    }

    pub fn run_tray(state: Arc<SharedState>) {
        let _ = STATE.set(state.clone());

        let hinstance = unsafe { GetModuleHandleW(core::ptr::null()) };
        let class_name = wide_z("NocturnVRTrayClass");
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: core::ptr::null_mut(),
            hCursor: unsafe { LoadCursorW(core::ptr::null_mut(), IDC_ARROW) },
            hbrBackground: core::ptr::null_mut(),
            lpszMenuName: core::ptr::null(),
            lpszClassName: class_name.as_ptr(),
        };
        unsafe { RegisterClassW(&wc) };

        let hwnd = unsafe {
            CreateWindowExW(
                0,
                class_name.as_ptr(),
                class_name.as_ptr(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                core::ptr::null_mut(),
                hinstance,
                core::ptr::null(),
            )
        };
        if hwnd.is_null() {
            state.wait_while_running();
            return;
        }

        let hicon = create_moon_hicon();
        TRAY_HWND.store(hwnd as isize, Ordering::Relaxed);
        TRAY_ICON.store(hicon as isize, Ordering::Relaxed);

        let nid = make_nid(hwnd, hicon, &build_tooltip(&state));
        unsafe { Shell_NotifyIconW(NIM_ADD, &nid) };

        state.set_wakeup(|| {
            let raw = TRAY_HWND.load(Ordering::Relaxed);
            if raw != 0 {
                unsafe { PostMessageW(raw as HWND, WM_TRAY_SYNC, 0, 0) };
            }
        });

        if !state.snapshot().running {
            unsafe { DestroyWindow(hwnd) };
        }

        let mut msg: MSG = unsafe { core::mem::zeroed() };
        while unsafe { GetMessageW(&mut msg, core::ptr::null_mut(), 0, 0) } > 0 {
            unsafe {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        state.clear_wakeup();
        TRAY_HWND.store(0, Ordering::Relaxed);
        if !hicon.is_null() {
            unsafe { DestroyIcon(hicon) };
        }
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use std::sync::Arc;

    use ksni::blocking::TrayMethods;
    use ksni::{Icon, MenuItem, ToolTip};

    use super::moon_icon_rgba;
    use crate::daemon::SharedState;
    use crate::manifest;
    use crate::schedule::LightingMode;

    struct NocturnTray {
        state: Arc<SharedState>,
    }

    impl ksni::Tray for NocturnTray {
        fn id(&self) -> String {
            "nocturnvr".to_string()
        }

        fn title(&self) -> String {
            "NocturnVR".to_string()
        }

        fn icon_pixmap(&self) -> Vec<Icon> {
            let rgba = moon_icon_rgba();
            let mut argb = Vec::with_capacity(rgba.len());
            for px in rgba.chunks_exact(4) {
                argb.push(px[3]);
                argb.push(px[0]);
                argb.push(px[1]);
                argb.push(px[2]);
            }
            vec![Icon {
                width: 16,
                height: 16,
                data: argb,
            }]
        }

        fn tool_tip(&self) -> ToolTip {
            let snap = self.state.snapshot();
            let vr = if snap.connected { "SteamVR" } else { "Waiting" };
            ToolTip {
                title: format!(
                    "NocturnVR — {} ({:.0}K, {:.0}%)",
                    snap.mode.label(),
                    snap.last_cct,
                    snap.last_lum * 100.0
                ),
                description: format!("Status: {vr}"),
                ..Default::default()
            }
        }

        fn menu(&self) -> Vec<MenuItem<Self>> {
            use ksni::menu::*;
            let snap = self.state.snapshot();
            vec![
                StandardItem {
                    label: format!(
                        "{} ({:.0}K, {:.0}%)",
                        snap.mode.label(),
                        snap.last_cct,
                        snap.last_lum * 100.0
                    ),
                    enabled: false,
                    ..Default::default()
                }
                .into(),
                MenuItem::Separator,
                CheckmarkItem {
                    label: "Auto Schedule".into(),
                    checked: matches!(snap.mode, LightingMode::Auto),
                    activate: Box::new(|this: &mut Self| this.state.set_mode(LightingMode::Auto)),
                    ..Default::default()
                }
                .into(),
                CheckmarkItem {
                    label: "Day (6500K)".into(),
                    checked: matches!(snap.mode, LightingMode::Day),
                    activate: Box::new(|this: &mut Self| this.state.set_mode(LightingMode::Day)),
                    ..Default::default()
                }
                .into(),
                CheckmarkItem {
                    label: "Evening (3200K)".into(),
                    checked: matches!(snap.mode, LightingMode::Evening),
                    activate: Box::new(|this: &mut Self| {
                        this.state.set_mode(LightingMode::Evening)
                    }),
                    ..Default::default()
                }
                .into(),
                CheckmarkItem {
                    label: "Night (2500K)".into(),
                    checked: matches!(snap.mode, LightingMode::Night),
                    activate: Box::new(|this: &mut Self| this.state.set_mode(LightingMode::Night)),
                    ..Default::default()
                }
                .into(),
                CheckmarkItem {
                    label: "Deep Sleep (1900K)".into(),
                    checked: matches!(snap.mode, LightingMode::DeepSleep),
                    activate: Box::new(|this: &mut Self| {
                        this.state.set_mode(LightingMode::DeepSleep)
                    }),
                    ..Default::default()
                }
                .into(),
                CheckmarkItem {
                    label: "Off (Bypass)".into(),
                    checked: matches!(snap.mode, LightingMode::Off),
                    activate: Box::new(|this: &mut Self| this.state.set_mode(LightingMode::Off)),
                    ..Default::default()
                }
                .into(),
                MenuItem::Separator,
                StandardItem {
                    label: "Install SteamVR Auto-Launch".into(),
                    activate: Box::new(|_: &mut Self| {
                        let _ = manifest::register_autolaunch();
                    }),
                    ..Default::default()
                }
                .into(),
                StandardItem {
                    label: "Uninstall SteamVR Auto-Launch".into(),
                    activate: Box::new(|_: &mut Self| {
                        let _ = manifest::unregister_autolaunch();
                    }),
                    ..Default::default()
                }
                .into(),
                StandardItem {
                    label: "Quit".into(),
                    activate: Box::new(|this: &mut Self| this.state.request_quit()),
                    ..Default::default()
                }
                .into(),
            ]
        }
    }

    pub fn run_tray(state: Arc<SharedState>) {
        let tray = NocturnTray {
            state: state.clone(),
        };
        if let Ok(handle) = tray.spawn() {
            let h = handle.clone();
            state.set_wakeup(move || {
                h.update(|_| {});
            });
            state.wait_while_running();
            state.clear_wakeup();
            handle.shutdown();
        } else {
            state.wait_while_running();
        }
    }
}
