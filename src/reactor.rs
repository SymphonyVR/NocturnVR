#![allow(dead_code)]

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WakeReason {
    Timer,
    Signal,
    VrMonitorExited,
    VrServerExited,
    SteamVrDirChanged,
}

pub use platform::{KernelReactor, WakeSignal, enter_low_power_mode, vrserver_log_stamp};

#[cfg(target_os = "windows")]
mod platform {
    use core::ffi::c_void;
    use core::mem::size_of;
    use windows_sys::Win32::Foundation::{
        CloseHandle, FILETIME, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_NOTIFY_CHANGE_FILE_NAME, FindCloseChangeNotification, FindFirstChangeNotificationA,
        FindNextChangeNotification, GetFileAttributesExA, GetFileExInfoStandard,
        WIN32_FILE_ATTRIBUTE_DATA,
    };
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32, Process32First, Process32Next, TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
    use windows_sys::Win32::System::Threading::{
        CancelWaitableTimer, CreateEventW, CreateWaitableTimerW, GetCurrentProcess,
        GetCurrentThread, IDLE_PRIORITY_CLASS, INFINITE, OpenProcess,
        PROCESS_POWER_THROTTLING_STATE, PROCESS_SYNCHRONIZE, ProcessPowerThrottling, SetEvent,
        SetPriorityClass, SetProcessInformation, SetThreadPriority, SetWaitableTimerEx,
        THREAD_PRIORITY_LOWEST, WaitForMultipleObjects,
    };

    use super::WakeReason;

    const PROCESS_POWER_THROTTLING_CURRENT_VERSION: u32 = 1;
    const PROCESS_POWER_THROTTLING_EXECUTION_SPEED: u32 = 0x1;
    const PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION: u32 = 0x4;

    /// Opt into Windows EcoQoS (Efficiency Mode), lowest scheduling priority,
    /// and never raise global OS timer tick resolution.
    pub fn enter_low_power_mode() {
        let state = PROCESS_POWER_THROTTLING_STATE {
            Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED
                | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
            StateMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED
                | PROCESS_POWER_THROTTLING_IGNORE_TIMER_RESOLUTION,
        };
        unsafe {
            let proc_handle = GetCurrentProcess();
            SetProcessInformation(
                proc_handle,
                ProcessPowerThrottling,
                &state as *const PROCESS_POWER_THROTTLING_STATE as *const c_void,
                size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32,
            );
            SetPriorityClass(proc_handle, IDLE_PRIORITY_CLASS);
            SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST);
        }
    }

    #[derive(Clone, Copy)]
    pub struct WakeSignal {
        handle: HANDLE,
    }

    unsafe impl Send for WakeSignal {}
    unsafe impl Sync for WakeSignal {}

    impl WakeSignal {
        pub fn wake(&self) {
            if !self.handle.is_null() {
                unsafe {
                    SetEvent(self.handle);
                }
            }
        }
    }

    pub struct KernelReactor {
        timer: HANDLE,
        signal: HANDLE,
        vrmonitor: HANDLE,
        vrserver: HANDLE,
        dir_watch: HANDLE,
    }

    impl KernelReactor {
        pub fn new(with_signal: bool) -> Option<Self> {
            let timer = unsafe { CreateWaitableTimerW(core::ptr::null(), 0, core::ptr::null()) };
            if timer.is_null() {
                return None;
            }
            let signal = if with_signal {
                let ev = unsafe { CreateEventW(core::ptr::null(), 0, 0, core::ptr::null()) };
                if ev.is_null() {
                    unsafe { CloseHandle(timer) };
                    return None;
                }
                ev
            } else {
                core::ptr::null_mut()
            };

            Some(Self {
                timer,
                signal,
                vrmonitor: core::ptr::null_mut(),
                vrserver: core::ptr::null_mut(),
                dir_watch: INVALID_HANDLE_VALUE,
            })
        }

        pub fn signal(&self) -> Option<WakeSignal> {
            if self.signal.is_null() {
                None
            } else {
                Some(WakeSignal {
                    handle: self.signal,
                })
            }
        }

        pub fn arm_timer_ms(&self, delay_ms: u64) {
            let tolerable_ms: u32 = if delay_ms >= 60_000 {
                15_000
            } else {
                let q = delay_ms / 4;
                if q < 1_000 {
                    1_000
                } else if q > 5_000 {
                    5_000
                } else {
                    q as u32
                }
            };
            self.arm_timer_ms_with_tolerance(delay_ms, tolerable_ms);
        }

        pub fn arm_timer_ms_with_tolerance(&self, delay_ms: u64, tolerable_ms: u32) {
            let mut ft = FILETIME {
                dwLowDateTime: 0,
                dwHighDateTime: 0,
            };
            unsafe {
                GetSystemTimeAsFileTime(&mut ft);
            }
            let now_100ns = ((ft.dwHighDateTime as i64) << 32) | (ft.dwLowDateTime as i64);
            let due_100ns = now_100ns.saturating_add((delay_ms as i64).saturating_mul(10_000));
            unsafe {
                SetWaitableTimerEx(
                    self.timer,
                    &due_100ns,
                    0,
                    None,
                    core::ptr::null(),
                    core::ptr::null(),
                    tolerable_ms,
                );
            }
        }

        pub fn disarm_timer(&self) {
            unsafe {
                CancelWaitableTimer(self.timer);
            }
        }

        pub fn attach_steamvr_processes(&mut self) {
            self.detach_steamvr_processes();
            let (mon_pid, srv_pid) = find_steamvr_pids();
            if mon_pid != 0 {
                let h = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, mon_pid) };
                if !h.is_null() {
                    self.vrmonitor = h;
                }
            }
            if srv_pid != 0 {
                let h = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, srv_pid) };
                if !h.is_null() {
                    self.vrserver = h;
                }
            }
        }

        pub fn detach_vrmonitor(&mut self) {
            if !self.vrmonitor.is_null() {
                unsafe {
                    CloseHandle(self.vrmonitor);
                }
                self.vrmonitor = core::ptr::null_mut();
            }
        }

        pub fn detach_steamvr_processes(&mut self) {
            self.detach_vrmonitor();
            if !self.vrserver.is_null() {
                unsafe {
                    CloseHandle(self.vrserver);
                }
                self.vrserver = core::ptr::null_mut();
            }
        }

        pub fn watch_steamvr_startup(&mut self, log_dir_z: &[u8]) -> bool {
            self.stop_watching_startup();
            let h = unsafe {
                FindFirstChangeNotificationA(log_dir_z.as_ptr(), 0, FILE_NOTIFY_CHANGE_FILE_NAME)
            };
            if h == INVALID_HANDLE_VALUE || h.is_null() {
                self.dir_watch = INVALID_HANDLE_VALUE;
                false
            } else {
                self.dir_watch = h;
                true
            }
        }

        pub fn stop_watching_startup(&mut self) {
            if self.dir_watch != INVALID_HANDLE_VALUE && !self.dir_watch.is_null() {
                unsafe {
                    FindCloseChangeNotification(self.dir_watch);
                }
                self.dir_watch = INVALID_HANDLE_VALUE;
            }
        }

        pub fn wait_blocking(&mut self) -> WakeReason {
            let mut handles: [HANDLE; 5] = [core::ptr::null_mut(); 5];
            let mut reasons: [WakeReason; 5] = [WakeReason::Timer; 5];
            let mut count: u32 = 0;

            if !self.signal.is_null() {
                handles[count as usize] = self.signal;
                reasons[count as usize] = WakeReason::Signal;
                count += 1;
            }
            if !self.vrmonitor.is_null() {
                handles[count as usize] = self.vrmonitor;
                reasons[count as usize] = WakeReason::VrMonitorExited;
                count += 1;
            }
            if !self.vrserver.is_null() {
                handles[count as usize] = self.vrserver;
                reasons[count as usize] = WakeReason::VrServerExited;
                count += 1;
            }
            if self.dir_watch != INVALID_HANDLE_VALUE && !self.dir_watch.is_null() {
                handles[count as usize] = self.dir_watch;
                reasons[count as usize] = WakeReason::SteamVrDirChanged;
                count += 1;
            }
            handles[count as usize] = self.timer;
            reasons[count as usize] = WakeReason::Timer;
            count += 1;

            let res = unsafe { WaitForMultipleObjects(count, handles.as_ptr(), 0, INFINITE) };
            let idx = res.wrapping_sub(WAIT_OBJECT_0);
            if idx < count {
                let reason = reasons[idx as usize];
                if reason == WakeReason::SteamVrDirChanged {
                    unsafe {
                        FindNextChangeNotification(self.dir_watch);
                    }
                }
                reason
            } else {
                WakeReason::Signal
            }
        }
    }

    impl Drop for KernelReactor {
        fn drop(&mut self) {
            self.stop_watching_startup();
            self.detach_steamvr_processes();
            if !self.signal.is_null() {
                unsafe {
                    CloseHandle(self.signal);
                }
            }
            if !self.timer.is_null() {
                unsafe {
                    CloseHandle(self.timer);
                }
            }
        }
    }

    #[inline(never)]
    pub fn vrserver_log_stamp(log_dir_z: &[u8]) -> Option<u64> {
        let mut path = [0u8; 512];
        let mut len = 0usize;
        while len < log_dir_z.len() && log_dir_z[len] != 0 {
            if len >= path.len() {
                return None;
            }
            path[len] = log_dir_z[len];
            len += 1;
        }
        while len > 0 && (path[len - 1] == b'\\' || path[len - 1] == b'/') {
            len -= 1;
        }
        let suffix = b"\\vrserver.txt\0";
        if len + suffix.len() > path.len() {
            return None;
        }
        let mut i = 0usize;
        while i < suffix.len() {
            path[len + i] = suffix[i];
            i += 1;
        }

        let mut data: WIN32_FILE_ATTRIBUTE_DATA = unsafe { core::mem::zeroed() };
        let ok = unsafe {
            GetFileAttributesExA(
                path.as_ptr(),
                GetFileExInfoStandard,
                &mut data as *mut WIN32_FILE_ATTRIBUTE_DATA as *mut c_void,
            )
        };
        if ok == 0 {
            return None;
        }
        Some(
            ((data.ftLastWriteTime.dwHighDateTime as u64) << 32)
                | (data.ftLastWriteTime.dwLowDateTime as u64),
        )
    }

    #[inline(never)]
    fn find_steamvr_pids() -> (u32, u32) {
        let snap = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snap == INVALID_HANDLE_VALUE || snap.is_null() {
            return (0, 0);
        }

        let mut entry: PROCESSENTRY32 = unsafe { core::mem::zeroed() };
        entry.dwSize = core::mem::size_of::<PROCESSENTRY32>() as u32;

        let mut mon_pid: u32 = 0;
        let mut srv_pid: u32 = 0;

        if unsafe { Process32First(snap, &mut entry) } != 0 {
            loop {
                if eq_ascii_icase_cstr(&entry.szExeFile, b"vrmonitor.exe") {
                    mon_pid = entry.th32ProcessID;
                } else if eq_ascii_icase_cstr(&entry.szExeFile, b"vrserver.exe") {
                    srv_pid = entry.th32ProcessID;
                }
                if (mon_pid != 0 && srv_pid != 0)
                    || unsafe { Process32Next(snap, &mut entry) } == 0
                {
                    break;
                }
            }
        }

        unsafe {
            CloseHandle(snap);
        }
        (mon_pid, srv_pid)
    }

    fn eq_ascii_icase_cstr(buf: &[i8], target: &[u8]) -> bool {
        let mut i = 0usize;
        while i < target.len() {
            if i >= buf.len() {
                return false;
            }
            let b = buf[i] as u8;
            if b == 0 || b.to_ascii_lowercase() != target[i] {
                return false;
            }
            i += 1;
        }
        i < buf.len() && buf[i] == 0
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use core::ffi::c_void;
    use core::mem::{offset_of, size_of};

    use super::WakeReason;

    const EPOLL_CLOEXEC: i32 = 0x80000;
    const EPOLL_CTL_ADD: i32 = 1;
    const EPOLL_CTL_DEL: i32 = 2;
    const EPOLLIN: u32 = 0x001;

    const CLOCK_REALTIME: i32 = 0;
    const TFD_NONBLOCK: i32 = 0o4000;
    const TFD_CLOEXEC: i32 = 0o2000000;
    const TFD_TIMER_ABSTIME: i32 = 1;
    const TFD_TIMER_CANCEL_ON_SET: i32 = 2;

    const EFD_NONBLOCK: i32 = 0o4000;
    const EFD_CLOEXEC: i32 = 0o2000000;

    const IN_NONBLOCK: i32 = 0o4000;
    const IN_CLOEXEC: i32 = 0o2000000;
    const IN_MOVED_TO: u32 = 0x0000_0080;
    const IN_CREATE: u32 = 0x0000_0100;

    const O_RDONLY: i32 = 0;
    const EINTR: i32 = 4;
    const AT_FDCWD: i64 = -100;
    const SYS_NEWFSTATAT: i64 = 262;
    const SYS_PIDFD_OPEN: i64 = 434;

    const PR_SET_TIMERSLACK: i32 = 29;
    const PRIO_PROCESS: i32 = 0;
    const SCHED_IDLE: i32 = 5;

    const TAG_TIMER: u64 = 1;
    const TAG_SIGNAL: u64 = 2;
    const TAG_VRMONITOR: u64 = 3;
    const TAG_VRSERVER: u64 = 4;
    const TAG_INOTIFY: u64 = 5;

    #[repr(C, packed)]
    #[derive(Clone, Copy)]
    struct EpollEvent {
        events: u32,
        data: u64,
    }

    const _: () = assert!(size_of::<EpollEvent>() == 12);

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Timespec {
        tv_sec: i64,
        tv_nsec: i64,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Itimerspec {
        it_interval: Timespec,
        it_value: Timespec,
    }

    #[repr(C)]
    struct SchedParam {
        sched_priority: i32,
    }

    #[repr(C)]
    struct KernelStat {
        st_dev: u64,
        st_ino: u64,
        st_nlink: u64,
        st_mode: u32,
        st_uid: u32,
        st_gid: u32,
        _pad0: u32,
        st_rdev: u64,
        st_size: i64,
        st_blksize: i64,
        st_blocks: i64,
        st_atime: i64,
        st_atime_nsec: i64,
        st_mtime: i64,
        st_mtime_nsec: i64,
        st_ctime: i64,
        st_ctime_nsec: i64,
        _unused: [i64; 3],
    }

    const _: () = {
        assert!(size_of::<KernelStat>() == 144);
        assert!(offset_of!(KernelStat, st_mtime) == 88);
    };

    #[repr(C)]
    struct Dirent {
        d_ino: u64,
        d_off: i64,
        d_reclen: u16,
        d_type: u8,
        d_name: [u8; 256],
    }

    unsafe extern "C" {
        fn epoll_create1(flags: i32) -> i32;
        fn epoll_ctl(epfd: i32, op: i32, fd: i32, event: *mut EpollEvent) -> i32;
        fn epoll_wait(epfd: i32, events: *mut EpollEvent, maxevents: i32, timeout: i32) -> i32;
        fn timerfd_create(clockid: i32, flags: i32) -> i32;
        fn timerfd_settime(
            fd: i32,
            flags: i32,
            new_value: *const Itimerspec,
            old_value: *mut Itimerspec,
        ) -> i32;
        fn clock_gettime(clk_id: i32, tp: *mut Timespec) -> i32;
        fn eventfd(initval: u32, flags: i32) -> i32;
        fn inotify_init1(flags: i32) -> i32;
        fn inotify_add_watch(fd: i32, pathname: *const u8, mask: u32) -> i32;
        fn open(pathname: *const u8, flags: i32) -> i32;
        fn read(fd: i32, buf: *mut c_void, count: usize) -> isize;
        fn write(fd: i32, buf: *const c_void, count: usize) -> isize;
        fn close(fd: i32) -> i32;
        fn opendir(name: *const u8) -> *mut c_void;
        fn readdir(dirp: *mut c_void) -> *mut Dirent;
        fn closedir(dirp: *mut c_void) -> i32;
        fn prctl(option: i32, arg2: usize, arg3: usize, arg4: usize, arg5: usize) -> i32;
        fn setpriority(which: i32, who: u32, prio: i32) -> i32;
        fn sched_setscheduler(pid: i32, policy: i32, param: *const SchedParam) -> i32;
        fn syscall(number: i64, ...) -> i64;
        fn __errno_location() -> *mut i32;
    }

    /// Maximize timer slack (1s) for tickless NO_HZ kernels and drop to idle scheduling priority.
    pub fn enter_low_power_mode() {
        let param = SchedParam { sched_priority: 0 };
        unsafe {
            prctl(PR_SET_TIMERSLACK, 1_000_000_000, 0, 0, 0);
            setpriority(PRIO_PROCESS, 0, 19);
            sched_setscheduler(0, SCHED_IDLE, &param);
        }
    }

    #[derive(Clone, Copy)]
    pub struct WakeSignal {
        fd: i32,
    }

    unsafe impl Send for WakeSignal {}
    unsafe impl Sync for WakeSignal {}

    impl WakeSignal {
        pub fn wake(&self) {
            if self.fd >= 0 {
                let val: u64 = 1;
                unsafe {
                    write(self.fd, &val as *const u64 as *const c_void, 8);
                }
            }
        }
    }

    pub struct KernelReactor {
        epfd: i32,
        tfd: i32,
        efd: i32,
        vrmonitor_fd: i32,
        vrserver_fd: i32,
        inotify_fd: i32,
    }

    impl KernelReactor {
        pub fn new(with_signal: bool) -> Option<Self> {
            let epfd = unsafe { epoll_create1(EPOLL_CLOEXEC) };
            if epfd < 0 {
                return None;
            }
            let tfd = unsafe { timerfd_create(CLOCK_REALTIME, TFD_NONBLOCK | TFD_CLOEXEC) };
            if tfd < 0 {
                unsafe { close(epfd) };
                return None;
            }
            epoll_add(epfd, tfd, TAG_TIMER);

            let efd = if with_signal {
                let fd = unsafe { eventfd(0, EFD_NONBLOCK | EFD_CLOEXEC) };
                if fd < 0 {
                    unsafe {
                        close(tfd);
                        close(epfd);
                    }
                    return None;
                }
                epoll_add(epfd, fd, TAG_SIGNAL);
                fd
            } else {
                -1
            };

            Some(Self {
                epfd,
                tfd,
                efd,
                vrmonitor_fd: -1,
                vrserver_fd: -1,
                inotify_fd: -1,
            })
        }

        pub fn signal(&self) -> Option<WakeSignal> {
            if self.efd < 0 {
                None
            } else {
                Some(WakeSignal { fd: self.efd })
            }
        }

        pub fn arm_timer_ms(&self, delay_ms: u64) {
            self.arm_timer_ms_with_tolerance(delay_ms, 0);
        }

        pub fn arm_timer_ms_with_tolerance(&self, delay_ms: u64, _tolerable_ms: u32) {
            let mut now = Timespec {
                tv_sec: 0,
                tv_nsec: 0,
            };
            unsafe {
                clock_gettime(CLOCK_REALTIME, &mut now);
            }
            let add_sec = (delay_ms / 1000) as i64;
            let add_nsec = ((delay_ms % 1000) * 1_000_000) as i64;
            let mut target_sec = now.tv_sec + add_sec;
            let mut target_nsec = now.tv_nsec + add_nsec;
            if target_nsec >= 1_000_000_000 {
                target_sec += 1;
                target_nsec -= 1_000_000_000;
            }

            let spec = Itimerspec {
                it_interval: Timespec {
                    tv_sec: 0,
                    tv_nsec: 0,
                },
                it_value: Timespec {
                    tv_sec: target_sec,
                    tv_nsec: target_nsec,
                },
            };
            let rc = unsafe {
                timerfd_settime(
                    self.tfd,
                    TFD_TIMER_ABSTIME | TFD_TIMER_CANCEL_ON_SET,
                    &spec,
                    core::ptr::null_mut(),
                )
            };
            if rc < 0 {
                unsafe {
                    timerfd_settime(
                        self.tfd,
                        TFD_TIMER_ABSTIME,
                        &spec,
                        core::ptr::null_mut(),
                    );
                }
            }
        }

        pub fn disarm_timer(&self) {
            let zero = Itimerspec {
                it_interval: Timespec {
                    tv_sec: 0,
                    tv_nsec: 0,
                },
                it_value: Timespec {
                    tv_sec: 0,
                    tv_nsec: 0,
                },
            };
            unsafe {
                timerfd_settime(self.tfd, 0, &zero, core::ptr::null_mut());
            }
        }

        pub fn attach_steamvr_processes(&mut self) {
            self.detach_steamvr_processes();
            let (mon_pid, srv_pid) = find_steamvr_pids();
            if mon_pid > 0 {
                let fd = unsafe { syscall(SYS_PIDFD_OPEN, mon_pid as i64, 0i64) as i32 };
                if fd >= 0 {
                    epoll_add(self.epfd, fd, TAG_VRMONITOR);
                    self.vrmonitor_fd = fd;
                }
            }
            if srv_pid > 0 {
                let fd = unsafe { syscall(SYS_PIDFD_OPEN, srv_pid as i64, 0i64) as i32 };
                if fd >= 0 {
                    epoll_add(self.epfd, fd, TAG_VRSERVER);
                    self.vrserver_fd = fd;
                }
            }
        }

        pub fn detach_vrmonitor(&mut self) {
            if self.vrmonitor_fd >= 0 {
                epoll_del_close(self.epfd, self.vrmonitor_fd);
                self.vrmonitor_fd = -1;
            }
        }

        pub fn detach_steamvr_processes(&mut self) {
            self.detach_vrmonitor();
            if self.vrserver_fd >= 0 {
                epoll_del_close(self.epfd, self.vrserver_fd);
                self.vrserver_fd = -1;
            }
        }

        pub fn watch_steamvr_startup(&mut self, log_dir_z: &[u8]) -> bool {
            self.stop_watching_startup();
            let fd = unsafe { inotify_init1(IN_NONBLOCK | IN_CLOEXEC) };
            if fd < 0 {
                return false;
            }
            let wd =
                unsafe { inotify_add_watch(fd, log_dir_z.as_ptr(), IN_CREATE | IN_MOVED_TO) };
            if wd < 0 {
                unsafe { close(fd) };
                return false;
            }
            epoll_add(self.epfd, fd, TAG_INOTIFY);
            self.inotify_fd = fd;
            true
        }

        pub fn stop_watching_startup(&mut self) {
            if self.inotify_fd >= 0 {
                epoll_del_close(self.epfd, self.inotify_fd);
                self.inotify_fd = -1;
            }
        }

        pub fn wait_blocking(&mut self) -> WakeReason {
            let mut ev = EpollEvent { events: 0, data: 0 };
            loop {
                let n = unsafe { epoll_wait(self.epfd, &mut ev, 1, -1) };
                if n < 0 {
                    if unsafe { *__errno_location() } == EINTR {
                        continue;
                    }
                    return WakeReason::Signal;
                }
                if n == 0 {
                    continue;
                }
                let tag = ev.data;
                return match tag {
                    TAG_SIGNAL => {
                        let mut val: u64 = 0;
                        unsafe {
                            read(self.efd, &mut val as *mut u64 as *mut c_void, 8);
                        }
                        WakeReason::Signal
                    }
                    TAG_TIMER => {
                        let mut expirations: u64 = 0;
                        unsafe {
                            read(self.tfd, &mut expirations as *mut u64 as *mut c_void, 8);
                        }
                        WakeReason::Timer
                    }
                    TAG_VRMONITOR => WakeReason::VrMonitorExited,
                    TAG_VRSERVER => WakeReason::VrServerExited,
                    TAG_INOTIFY => {
                        let mut buf = [0u8; 256];
                        loop {
                            let r = unsafe {
                                read(self.inotify_fd, buf.as_mut_ptr() as *mut c_void, buf.len())
                            };
                            if r <= 0 {
                                break;
                            }
                        }
                        WakeReason::SteamVrDirChanged
                    }
                    _ => WakeReason::Signal,
                };
            }
        }
    }

    impl Drop for KernelReactor {
        fn drop(&mut self) {
            self.stop_watching_startup();
            self.detach_steamvr_processes();
            if self.efd >= 0 {
                epoll_del_close(self.epfd, self.efd);
            }
            if self.tfd >= 0 {
                epoll_del_close(self.epfd, self.tfd);
            }
            if self.epfd >= 0 {
                unsafe {
                    close(self.epfd);
                }
            }
        }
    }

    fn epoll_add(epfd: i32, fd: i32, tag: u64) {
        let mut ev = EpollEvent {
            events: EPOLLIN,
            data: tag,
        };
        unsafe {
            epoll_ctl(epfd, EPOLL_CTL_ADD, fd, &mut ev);
        }
    }

    fn epoll_del_close(epfd: i32, fd: i32) {
        unsafe {
            epoll_ctl(epfd, EPOLL_CTL_DEL, fd, core::ptr::null_mut());
            close(fd);
        }
    }

    #[inline(never)]
    pub fn vrserver_log_stamp(log_dir_z: &[u8]) -> Option<u64> {
        let mut path = [0u8; 512];
        let mut len = 0usize;
        while len < log_dir_z.len() && log_dir_z[len] != 0 {
            if len >= path.len() {
                return None;
            }
            path[len] = log_dir_z[len];
            len += 1;
        }
        while len > 0 && (path[len - 1] == b'/' || path[len - 1] == b'\\') {
            len -= 1;
        }
        let suffix = b"/vrserver.txt\0";
        if len + suffix.len() > path.len() {
            return None;
        }
        let mut i = 0usize;
        while i < suffix.len() {
            path[len + i] = suffix[i];
            i += 1;
        }

        let mut st: KernelStat = unsafe { core::mem::zeroed() };
        let rc = unsafe {
            syscall(
                SYS_NEWFSTATAT,
                AT_FDCWD,
                path.as_ptr(),
                &mut st as *mut KernelStat,
                0i64,
            )
        };
        if rc < 0 {
            return None;
        }
        Some((st.st_mtime as u64) ^ ((st.st_mtime_nsec as u64) << 32))
    }

    #[inline(never)]
    fn find_steamvr_pids() -> (i32, i32) {
        let dir = unsafe { opendir(b"/proc\0".as_ptr()) };
        if dir.is_null() {
            return (0, 0);
        }

        let mut mon_pid = 0i32;
        let mut srv_pid = 0i32;

        loop {
            let ent = unsafe { readdir(dir) };
            if ent.is_null() {
                break;
            }
            let name = unsafe { &(*ent).d_name };
            if let Some((pid, name_len)) = parse_proc_pid(name) {
                let mut comm_path = [0u8; 64];
                if build_comm_path(&name[..name_len], &mut comm_path) {
                    let fd = unsafe { open(comm_path.as_ptr(), O_RDONLY) };
                    if fd >= 0 {
                        let mut comm = [0u8; 64];
                        let n = unsafe { read(fd, comm.as_mut_ptr() as *mut c_void, comm.len()) };
                        unsafe { close(fd) };
                        if n > 0 {
                            let mut len = n as usize;
                            while len > 0 && (comm[len - 1] == b'\n' || comm[len - 1] == 0) {
                                len -= 1;
                            }
                            if &comm[..len] == b"vrmonitor" {
                                mon_pid = pid;
                            } else if &comm[..len] == b"vrserver" {
                                srv_pid = pid;
                            }
                        }
                    }
                }
                if mon_pid > 0 && srv_pid > 0 {
                    break;
                }
            }
        }

        unsafe {
            closedir(dir);
        }
        (mon_pid, srv_pid)
    }

    fn parse_proc_pid(buf: &[u8]) -> Option<(i32, usize)> {
        let mut i = 0usize;
        let mut val = 0i32;
        while i < buf.len() && buf[i] != 0 {
            let b = buf[i];
            if !b.is_ascii_digit() {
                return None;
            }
            val = val.checked_mul(10)?.checked_add((b - b'0') as i32)?;
            i += 1;
        }
        if i == 0 || val <= 0 {
            None
        } else {
            Some((val, i))
        }
    }

    fn build_comm_path(pid_bytes: &[u8], out: &mut [u8; 64]) -> bool {
        let prefix = b"/proc/";
        let suffix = b"/comm\0";
        if prefix.len() + pid_bytes.len() + suffix.len() > out.len() {
            return false;
        }
        let mut pos = 0usize;
        for &b in prefix {
            out[pos] = b;
            pos += 1;
        }
        for &b in pid_bytes {
            out[pos] = b;
            pos += 1;
        }
        for &b in suffix {
            out[pos] = b;
            pos += 1;
        }
        true
    }
}
