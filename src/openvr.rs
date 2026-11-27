#![allow(dead_code)]

use core::ffi::c_void;
use core::mem::{offset_of, size_of, transmute};

pub const VR_APPLICATION_BACKGROUND: i32 = 3;
pub const VR_APPLICATION_UTILITY: i32 = 4;
pub const VR_INIT_ERROR_NONE: i32 = 0;
pub const VR_SETTINGS_ERROR_NONE: i32 = 0;
pub const VR_APPLICATION_ERROR_NONE: i32 = 0;
pub const VR_EVENT_QUIT: u32 = 700;

const FNTABLE_IVR_SETTINGS_003: &[u8] = b"FnTable:IVRSettings_003\0";
const FNTABLE_IVR_SYSTEM_022: &[u8] = b"FnTable:IVRSystem_022\0";
const FNTABLE_IVR_APPLICATIONS_007: &[u8] = b"FnTable:IVRApplications_007\0";

const SECTION_STEAMVR: &[u8] = b"steamvr\0";
const KEY_COLOR_GAIN_R: &[u8] = b"hmdDisplayColorGainR\0";
const KEY_COLOR_GAIN_G: &[u8] = b"hmdDisplayColorGainG\0";
const KEY_COLOR_GAIN_B: &[u8] = b"hmdDisplayColorGainB\0";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenVrError {
    LibraryNotFound,
    MissingSymbol,
    InitFailed(i32),
    InterfaceFailed(i32),
    SettingsError(i32),
    ApplicationError(i32),
}

#[repr(C)]
pub struct VrIvrSettingsFnTable {
    pub get_settings_error_name_from_enum: unsafe extern "system" fn(i32) -> *const u8,
    pub set_bool: unsafe extern "system" fn(*const u8, *const u8, bool, *mut i32),
    pub set_int32: unsafe extern "system" fn(*const u8, *const u8, i32, *mut i32),
    pub set_float: unsafe extern "system" fn(*const u8, *const u8, f32, *mut i32),
    pub set_string: unsafe extern "system" fn(*const u8, *const u8, *const u8, *mut i32),
    pub get_bool: unsafe extern "system" fn(*const u8, *const u8, *mut i32) -> bool,
    pub get_int32: unsafe extern "system" fn(*const u8, *const u8, *mut i32) -> i32,
    pub get_float: unsafe extern "system" fn(*const u8, *const u8, *mut i32) -> f32,
    pub get_string: unsafe extern "system" fn(*const u8, *const u8, *mut u8, u32, *mut i32),
    pub remove_section: unsafe extern "system" fn(*const u8, *mut i32),
    pub remove_key_in_section: unsafe extern "system" fn(*const u8, *const u8, *mut i32),
}

#[cfg(target_os = "windows")]
#[repr(C)]
#[derive(Clone, Copy)]
pub struct VREvent {
    pub event_type: u32,
    pub tracked_device_index: u32,
    pub event_age_seconds: f32,
    pub data: [u64; 6],
}

#[cfg(not(target_os = "windows"))]
#[repr(C, packed(4))]
#[derive(Clone, Copy)]
pub struct VREvent {
    pub event_type: u32,
    pub tracked_device_index: u32,
    pub event_age_seconds: f32,
    pub data: [u64; 6],
}

#[repr(C)]
pub struct VrIvrSystemFnTable {
    pub _slots_0_to_28: [usize; 29],
    pub poll_next_event: unsafe extern "system" fn(*mut VREvent, u32) -> bool,
    pub _slots_30_to_42: [usize; 13],
    pub acknowledge_quit_exiting: unsafe extern "system" fn(),
    pub _slots_44_to_45: [usize; 2],
}

#[repr(C)]
pub struct VrIvrApplicationsFnTable {
    pub add_application_manifest: unsafe extern "system" fn(*const u8, bool) -> i32,
    pub remove_application_manifest: unsafe extern "system" fn(*const u8) -> i32,
    pub is_application_installed: unsafe extern "system" fn(*const u8) -> bool,
    pub _slots_3_to_16: [usize; 14],
    pub set_application_auto_launch: unsafe extern "system" fn(*const u8, bool) -> i32,
    pub get_application_auto_launch: unsafe extern "system" fn(*const u8) -> bool,
    pub _slots_19_to_29: [usize; 11],
}

const _: () = {
    assert!(size_of::<VrIvrSettingsFnTable>() == 11 * size_of::<usize>());
    assert!(offset_of!(VrIvrSettingsFnTable, set_float) == 3 * size_of::<usize>());
    assert!(offset_of!(VrIvrSettingsFnTable, get_float) == 7 * size_of::<usize>());

    assert!(size_of::<VrIvrSystemFnTable>() == 46 * size_of::<usize>());
    assert!(offset_of!(VrIvrSystemFnTable, poll_next_event) == 29 * size_of::<usize>());
    assert!(offset_of!(VrIvrSystemFnTable, acknowledge_quit_exiting) == 43 * size_of::<usize>());

    assert!(size_of::<VrIvrApplicationsFnTable>() == 30 * size_of::<usize>());
    assert!(offset_of!(VrIvrApplicationsFnTable, add_application_manifest) == 0);
    assert!(
        offset_of!(VrIvrApplicationsFnTable, remove_application_manifest) == size_of::<usize>()
    );
    assert!(
        offset_of!(VrIvrApplicationsFnTable, set_application_auto_launch) == 17 * size_of::<usize>()
    );
    assert!(
        offset_of!(VrIvrApplicationsFnTable, get_application_auto_launch) == 18 * size_of::<usize>()
    );

    #[cfg(target_os = "windows")]
    assert!(size_of::<VREvent>() == 64);
    #[cfg(not(target_os = "windows"))]
    assert!(size_of::<VREvent>() == 60);
};

type FnVrInitInternal = unsafe extern "C" fn(*mut i32, i32) -> isize;
type FnVrShutdownInternal = unsafe extern "C" fn();
type FnVrGetGenericInterface = unsafe extern "C" fn(*const u8, *mut i32) -> isize;

pub struct OpenVr {
    lib_handle: *mut c_void,
    shutdown_internal: FnVrShutdownInternal,
    settings: *const VrIvrSettingsFnTable,
    system: *const VrIvrSystemFnTable,
    applications: *const VrIvrApplicationsFnTable,
}

impl OpenVr {
    pub fn init_background() -> Result<Self, OpenVrError> {
        Self::init_with_type(VR_APPLICATION_BACKGROUND, true, false)
    }

    pub fn init_utility() -> Result<Self, OpenVrError> {
        Self::init_with_type(VR_APPLICATION_UTILITY, false, true)
    }

    fn init_with_type(
        app_type: i32,
        need_settings: bool,
        need_applications: bool,
    ) -> Result<Self, OpenVrError> {
        let lib_handle = load_openvr_library().ok_or(OpenVrError::LibraryNotFound)?;

        let init_internal: FnVrInitInternal = unsafe {
            let Some(sym) = get_symbol(lib_handle, b"VR_InitInternal\0") else {
                close_library(lib_handle);
                return Err(OpenVrError::MissingSymbol);
            };
            transmute(sym)
        };
        let shutdown_internal: FnVrShutdownInternal = unsafe {
            let Some(sym) = get_symbol(lib_handle, b"VR_ShutdownInternal\0") else {
                close_library(lib_handle);
                return Err(OpenVrError::MissingSymbol);
            };
            transmute(sym)
        };
        let get_generic_interface: FnVrGetGenericInterface = unsafe {
            let Some(sym) = get_symbol(lib_handle, b"VR_GetGenericInterface\0") else {
                close_library(lib_handle);
                return Err(OpenVrError::MissingSymbol);
            };
            transmute(sym)
        };

        let mut init_err: i32 = 0;
        let token = unsafe { init_internal(&mut init_err, app_type) };
        if init_err != VR_INIT_ERROR_NONE || token == 0 {
            unsafe { close_library(lib_handle) };
            return Err(OpenVrError::InitFailed(init_err));
        }

        let settings = if need_settings {
            let mut iface_err: i32 = 0;
            let ptr =
                unsafe { get_generic_interface(FNTABLE_IVR_SETTINGS_003.as_ptr(), &mut iface_err) };
            if iface_err != VR_INIT_ERROR_NONE || ptr == 0 {
                unsafe {
                    shutdown_internal();
                    close_library(lib_handle);
                }
                return Err(OpenVrError::InterfaceFailed(iface_err));
            }
            ptr as *const VrIvrSettingsFnTable
        } else {
            core::ptr::null()
        };

        let applications = if need_applications {
            let mut app_err: i32 = 0;
            let ptr = unsafe {
                get_generic_interface(FNTABLE_IVR_APPLICATIONS_007.as_ptr(), &mut app_err)
            };
            if app_err != VR_INIT_ERROR_NONE || ptr == 0 {
                unsafe {
                    shutdown_internal();
                    close_library(lib_handle);
                }
                return Err(OpenVrError::InterfaceFailed(app_err));
            }
            ptr as *const VrIvrApplicationsFnTable
        } else {
            core::ptr::null()
        };

        let system = if app_type == VR_APPLICATION_BACKGROUND {
            let mut sys_err: i32 = 0;
            let ptr =
                unsafe { get_generic_interface(FNTABLE_IVR_SYSTEM_022.as_ptr(), &mut sys_err) };
            if sys_err == VR_INIT_ERROR_NONE && ptr != 0 {
                ptr as *const VrIvrSystemFnTable
            } else {
                core::ptr::null()
            }
        } else {
            core::ptr::null()
        };

        Ok(Self {
            lib_handle,
            shutdown_internal,
            settings,
            system,
            applications,
        })
    }

    pub fn set_color_gains(&self, r: f32, g: f32, b: f32) -> Result<(), OpenVrError> {
        self.set_float(SECTION_STEAMVR, KEY_COLOR_GAIN_R, r)?;
        self.set_float(SECTION_STEAMVR, KEY_COLOR_GAIN_G, g)?;
        self.set_float(SECTION_STEAMVR, KEY_COLOR_GAIN_B, b)?;
        Ok(())
    }

    pub fn get_color_gains(&self) -> Result<(f32, f32, f32), OpenVrError> {
        let r = self.get_float(SECTION_STEAMVR, KEY_COLOR_GAIN_R)?;
        let g = self.get_float(SECTION_STEAMVR, KEY_COLOR_GAIN_G)?;
        let b = self.get_float(SECTION_STEAMVR, KEY_COLOR_GAIN_B)?;
        Ok((r, g, b))
    }

    pub fn poll_next_event(&self) -> Option<VREvent> {
        if self.system.is_null() {
            return None;
        }
        let mut event = VREvent {
            event_type: 0,
            tracked_device_index: 0,
            event_age_seconds: 0.0,
            data: [0; 6],
        };
        let has_event = unsafe {
            ((*self.system).poll_next_event)(&mut event, size_of::<VREvent>() as u32)
        };
        if has_event { Some(event) } else { None }
    }

    pub fn acknowledge_quit_exiting(&self) {
        if !self.system.is_null() {
            unsafe {
                ((*self.system).acknowledge_quit_exiting)();
            }
        }
    }

    pub fn add_application_manifest(
        &self,
        path_z: &[u8],
        temporary: bool,
    ) -> Result<(), OpenVrError> {
        if self.applications.is_null() {
            return Err(OpenVrError::InterfaceFailed(0));
        }
        let err = unsafe {
            ((*self.applications).add_application_manifest)(path_z.as_ptr(), temporary)
        };
        if err == VR_APPLICATION_ERROR_NONE {
            Ok(())
        } else {
            Err(OpenVrError::ApplicationError(err))
        }
    }

    pub fn remove_application_manifest(&self, path_z: &[u8]) -> Result<(), OpenVrError> {
        if self.applications.is_null() {
            return Err(OpenVrError::InterfaceFailed(0));
        }
        let err = unsafe { ((*self.applications).remove_application_manifest)(path_z.as_ptr()) };
        if err == VR_APPLICATION_ERROR_NONE {
            Ok(())
        } else {
            Err(OpenVrError::ApplicationError(err))
        }
    }

    pub fn set_application_auto_launch(
        &self,
        app_key_z: &[u8],
        auto_launch: bool,
    ) -> Result<(), OpenVrError> {
        if self.applications.is_null() {
            return Err(OpenVrError::InterfaceFailed(0));
        }
        let err = unsafe {
            ((*self.applications).set_application_auto_launch)(app_key_z.as_ptr(), auto_launch)
        };
        if err == VR_APPLICATION_ERROR_NONE {
            Ok(())
        } else {
            Err(OpenVrError::ApplicationError(err))
        }
    }

    pub fn is_application_installed(&self, app_key_z: &[u8]) -> bool {
        if self.applications.is_null() {
            return false;
        }
        unsafe { ((*self.applications).is_application_installed)(app_key_z.as_ptr()) }
    }

    pub fn get_application_auto_launch(&self, app_key_z: &[u8]) -> bool {
        if self.applications.is_null() {
            return false;
        }
        unsafe { ((*self.applications).get_application_auto_launch)(app_key_z.as_ptr()) }
    }

    pub fn shutdown(self) {
        drop(self);
    }

    fn set_float(&self, section: &[u8], key: &[u8], value: f32) -> Result<(), OpenVrError> {
        if self.settings.is_null() {
            return Err(OpenVrError::InterfaceFailed(0));
        }
        let mut err: i32 = VR_SETTINGS_ERROR_NONE;
        unsafe {
            ((*self.settings).set_float)(section.as_ptr(), key.as_ptr(), value, &mut err);
        }
        if err == VR_SETTINGS_ERROR_NONE {
            Ok(())
        } else {
            Err(OpenVrError::SettingsError(err))
        }
    }

    fn get_float(&self, section: &[u8], key: &[u8]) -> Result<f32, OpenVrError> {
        if self.settings.is_null() {
            return Err(OpenVrError::InterfaceFailed(0));
        }
        let mut err: i32 = VR_SETTINGS_ERROR_NONE;
        let val = unsafe { ((*self.settings).get_float)(section.as_ptr(), key.as_ptr(), &mut err) };
        if err == VR_SETTINGS_ERROR_NONE {
            Ok(val)
        } else {
            Err(OpenVrError::SettingsError(err))
        }
    }
}

impl Drop for OpenVr {
    fn drop(&mut self) {
        unsafe {
            (self.shutdown_internal)();
            close_library(self.lib_handle);
        }
    }
}

/// Extract the first string entry inside a named JSON array (e.g. `"runtime"` or `"log"`)
/// in `openvrpaths.vrpath`.
fn extract_first_array_path(json: &[u8], key: &[u8], out: &mut [u8]) -> Option<usize> {
    let mut i = 0usize;
    let key_pos = loop {
        if i + key.len() > json.len() {
            return None;
        }
        if &json[i..i + key.len()] == key {
            break i + key.len();
        }
        i += 1;
    };

    let mut pos = key_pos;
    while pos < json.len() && json[pos] != b'[' {
        pos += 1;
    }
    if pos >= json.len() {
        return None;
    }
    pos += 1;

    while pos < json.len() && json[pos] != b'"' {
        if json[pos] == b']' {
            return None;
        }
        pos += 1;
    }
    if pos >= json.len() {
        return None;
    }
    pos += 1;

    let mut out_len = 0usize;
    while pos < json.len() {
        let ch = json[pos];
        if ch == b'"' {
            return Some(out_len);
        }
        let byte = if ch == b'\\' && pos + 1 < json.len() {
            pos += 1;
            match json[pos] {
                b'\\' => b'\\',
                b'/' => b'/',
                other => other,
            }
        } else {
            ch
        };
        if out_len >= out.len() {
            return None;
        }
        out[out_len] = byte;
        out_len += 1;
        pos += 1;
    }
    None
}

#[inline(never)]
fn read_vrpath_array_dir(key: &[u8], out: &mut [u8]) -> Option<usize> {
    let mut json_buf = [0u8; 2048];
    let json_len = platform::read_vrpath_file(&mut json_buf)?;
    let len = extract_first_array_path(&json_buf[..json_len], key, out)?;
    if len == 0 || len >= out.len() {
        return None;
    }
    out[len] = 0;
    Some(len)
}

/// Read the first SteamVR log directory from `openvrpaths.vrpath` into `out` as a
/// NUL-terminated path. Returns the byte length excluding the trailing NUL.
#[inline(never)]
pub fn steamvr_log_dir(out: &mut [u8]) -> Option<usize> {
    read_vrpath_array_dir(b"\"log\"", out)
}

/// Read the first SteamVR config directory from `openvrpaths.vrpath` into `out` as a
/// NUL-terminated path. Returns the byte length excluding the trailing NUL.
#[inline(never)]
pub fn steamvr_config_dir(out: &mut [u8]) -> Option<usize> {
    read_vrpath_array_dir(b"\"config\"", out)
}

fn append_bytes(dst: &mut [u8], pos: &mut usize, src: &[u8]) -> bool {
    if *pos + src.len() > dst.len() {
        return false;
    }
    let mut i = 0usize;
    while i < src.len() {
        dst[*pos + i] = src[i];
        i += 1;
    }
    *pos += src.len();
    true
}

#[cfg(target_os = "windows")]
mod platform {
    use core::ffi::c_void;
    use windows_sys::Win32::Foundation::{
        CloseHandle, FreeLibrary, GENERIC_READ, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileA, FILE_ATTRIBUTE_NORMAL, FILE_SHARE_READ, OPEN_EXISTING, ReadFile,
    };
    use windows_sys::Win32::System::Environment::GetEnvironmentVariableA;
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryA};

    use super::{append_bytes, extract_first_array_path};

    #[inline(never)]
    pub fn load_openvr_library() -> Option<*mut c_void> {
        let handle = unsafe { LoadLibraryA(b"openvr_api.dll\0".as_ptr()) };
        if !handle.is_null() {
            return Some(handle);
        }

        if let Some(handle) = try_load_from_vrpath() {
            return Some(handle);
        }

        let fallback =
            b"C:\\Program Files (x86)\\Steam\\steamapps\\common\\SteamVR\\bin\\win64\\openvr_api.dll\0";
        let handle = unsafe { LoadLibraryA(fallback.as_ptr()) };
        if !handle.is_null() {
            return Some(handle);
        }

        None
    }

    #[inline(never)]
    pub fn read_vrpath_file(json_buf: &mut [u8]) -> Option<usize> {
        let mut vrpath_file = [0u8; 512];
        let env_len = unsafe {
            GetEnvironmentVariableA(
                b"LOCALAPPDATA\0".as_ptr(),
                vrpath_file.as_mut_ptr(),
                vrpath_file.len() as u32,
            )
        } as usize;
        if env_len == 0 || env_len >= vrpath_file.len() {
            return None;
        }
        let mut pos = env_len;
        if !append_bytes(&mut vrpath_file, &mut pos, b"\\openvr\\openvrpaths.vrpath\0") {
            return None;
        }
        read_file_prefix(vrpath_file.as_ptr(), json_buf)
    }

    #[inline(never)]
    fn try_load_from_vrpath() -> Option<*mut c_void> {
        let mut json_buf = [0u8; 2048];
        let json_len = read_vrpath_file(&mut json_buf)?;
        let mut dll_path = [0u8; 512];
        let rt_len = extract_first_array_path(&json_buf[..json_len], b"\"runtime\"", &mut dll_path)?;
        let mut dll_pos = rt_len;
        if !append_bytes(&mut dll_path, &mut dll_pos, b"\\bin\\win64\\openvr_api.dll\0") {
            return None;
        }

        let handle = unsafe { LoadLibraryA(dll_path.as_ptr()) };
        if handle.is_null() { None } else { Some(handle) }
    }

    #[inline(never)]
    fn read_file_prefix(path_z: *const u8, buf: &mut [u8]) -> Option<usize> {
        let file = unsafe {
            CreateFileA(
                path_z,
                GENERIC_READ,
                FILE_SHARE_READ,
                core::ptr::null(),
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                core::ptr::null_mut(),
            )
        };
        if file == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut bytes_read: u32 = 0;
        let ok = unsafe {
            ReadFile(
                file,
                buf.as_mut_ptr(),
                buf.len() as u32,
                &mut bytes_read,
                core::ptr::null_mut(),
            )
        };
        unsafe { CloseHandle(file) };
        if ok != 0 && bytes_read > 0 {
            Some(bytes_read as usize)
        } else {
            None
        }
    }

    pub unsafe fn get_symbol(handle: *mut c_void, name: &[u8]) -> Option<*const c_void> {
        let proc = unsafe { GetProcAddress(handle, name.as_ptr()) }?;
        Some(proc as *const c_void)
    }

    pub unsafe fn close_library(handle: *mut c_void) {
        if !handle.is_null() {
            unsafe {
                FreeLibrary(handle);
            }
        }
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use core::ffi::c_void;

    use super::{append_bytes, extract_first_array_path};

    const RTLD_LAZY: i32 = 1;
    const O_RDONLY: i32 = 0;

    unsafe extern "C" {
        fn dlopen(filename: *const u8, flags: i32) -> *mut c_void;
        fn dlsym(handle: *mut c_void, symbol: *const u8) -> *mut c_void;
        fn dlclose(handle: *mut c_void) -> i32;
        fn getenv(name: *const u8) -> *const u8;
        fn open(pathname: *const u8, flags: i32) -> i32;
        fn read(fd: i32, buf: *mut c_void, count: usize) -> isize;
        fn close(fd: i32) -> i32;
    }

    fn cstr_bytes<'a>(ptr: *const u8) -> &'a [u8] {
        if ptr.is_null() {
            return &[];
        }
        let mut len = 0usize;
        unsafe {
            while *ptr.add(len) != 0 {
                len += 1;
            }
            core::slice::from_raw_parts(ptr, len)
        }
    }

    #[inline(never)]
    pub fn load_openvr_library() -> Option<*mut c_void> {
        let handle = unsafe { dlopen(b"libopenvr_api.so\0".as_ptr(), RTLD_LAZY) };
        if !handle.is_null() {
            return Some(handle);
        }

        if let Some(handle) = try_load_from_vrpath() {
            return Some(handle);
        }

        let home_ptr = unsafe { getenv(b"HOME\0".as_ptr()) };
        let home = cstr_bytes(home_ptr);
        if !home.is_empty() {
            let mut fallback = [0u8; 512];
            let mut pos = 0usize;
            if append_bytes(&mut fallback, &mut pos, home)
                && append_bytes(
                    &mut fallback,
                    &mut pos,
                    b"/.local/share/Steam/steamapps/common/SteamVR/bin/linux64/libopenvr_api.so\0",
                )
            {
                let handle = unsafe { dlopen(fallback.as_ptr(), RTLD_LAZY) };
                if !handle.is_null() {
                    return Some(handle);
                }
            }
        }

        None
    }

    #[inline(never)]
    pub fn read_vrpath_file(json_buf: &mut [u8]) -> Option<usize> {
        let mut vrpath_file = [0u8; 512];
        let mut pos = 0usize;

        let xdg = cstr_bytes(unsafe { getenv(b"XDG_CONFIG_HOME\0".as_ptr()) });
        if !xdg.is_empty() {
            if !append_bytes(&mut vrpath_file, &mut pos, xdg)
                || !append_bytes(&mut vrpath_file, &mut pos, b"/openvr/openvrpaths.vrpath\0")
            {
                return None;
            }
        } else {
            let home = cstr_bytes(unsafe { getenv(b"HOME\0".as_ptr()) });
            if home.is_empty()
                || !append_bytes(&mut vrpath_file, &mut pos, home)
                || !append_bytes(
                    &mut vrpath_file,
                    &mut pos,
                    b"/.config/openvr/openvrpaths.vrpath\0",
                )
            {
                return None;
            }
        }

        read_file_prefix(vrpath_file.as_ptr(), json_buf)
    }

    #[inline(never)]
    fn try_load_from_vrpath() -> Option<*mut c_void> {
        let mut json_buf = [0u8; 2048];
        let json_len = read_vrpath_file(&mut json_buf)?;
        let mut so_path = [0u8; 512];
        let rt_len = extract_first_array_path(&json_buf[..json_len], b"\"runtime\"", &mut so_path)?;
        let mut so_pos = rt_len;
        if !append_bytes(&mut so_path, &mut so_pos, b"/bin/linux64/libopenvr_api.so\0") {
            return None;
        }

        let handle = unsafe { dlopen(so_path.as_ptr(), RTLD_LAZY) };
        if handle.is_null() { None } else { Some(handle) }
    }

    #[inline(never)]
    fn read_file_prefix(path_z: *const u8, buf: &mut [u8]) -> Option<usize> {
        let fd = unsafe { open(path_z, O_RDONLY) };
        if fd < 0 {
            return None;
        }
        let n = unsafe { read(fd, buf.as_mut_ptr() as *mut c_void, buf.len()) };
        unsafe { close(fd) };
        if n > 0 { Some(n as usize) } else { None }
    }

    pub unsafe fn get_symbol(handle: *mut c_void, name: &[u8]) -> Option<*const c_void> {
        let sym = unsafe { dlsym(handle, name.as_ptr()) };
        if sym.is_null() {
            None
        } else {
            Some(sym as *const c_void)
        }
    }

    pub unsafe fn close_library(handle: *mut c_void) {
        if !handle.is_null() {
            unsafe {
                dlclose(handle);
            }
        }
    }
}

use platform::{close_library, get_symbol, load_openvr_library};
