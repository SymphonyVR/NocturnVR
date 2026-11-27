use std::sync::Arc;
use std::thread;

pub fn spawn_server<F>(handler: F) -> thread::JoinHandle<()>
where
    F: Fn(&str) -> String + Send + Sync + 'static,
{
    let handler = Arc::new(handler);
    thread::spawn(move || {
        platform::run_server(handler);
    })
}

pub fn send_command(cmd: &str) -> Result<String, String> {
    platform::send_command(cmd)
}

#[cfg(target_os = "windows")]
mod platform {
    use std::sync::Arc;
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_PIPE_CONNECTED, GENERIC_READ, GENERIC_WRITE, GetLastError,
        INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileA, FlushFileBuffers, OPEN_EXISTING, PIPE_ACCESS_DUPLEX, ReadFile, WriteFile,
    };
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeA, DisconnectNamedPipe, PIPE_READMODE_BYTE,
        PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
    };

    const PIPE_NAME: &[u8] = b"\\\\.\\pipe\\nocturnvr\0";

    pub fn run_server<F>(handler: Arc<F>)
    where
        F: Fn(&str) -> String + Send + Sync + 'static,
    {
        loop {
            let pipe = unsafe {
                CreateNamedPipeA(
                    PIPE_NAME.as_ptr(),
                    PIPE_ACCESS_DUPLEX,
                    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                    PIPE_UNLIMITED_INSTANCES,
                    1024,
                    1024,
                    0,
                    core::ptr::null(),
                )
            };
            if pipe == INVALID_HANDLE_VALUE {
                std::thread::sleep(std::time::Duration::from_millis(250));
                continue;
            }

            let connected = unsafe { ConnectNamedPipe(pipe, core::ptr::null_mut()) } != 0
                || unsafe { GetLastError() } == ERROR_PIPE_CONNECTED;
            if connected {
                let mut req_buf = [0u8; 512];
                let mut total = 0usize;
                while total < req_buf.len() {
                    let mut n: u32 = 0;
                    let ok = unsafe {
                        ReadFile(
                            pipe,
                            req_buf[total..].as_mut_ptr(),
                            (req_buf.len() - total) as u32,
                            &mut n,
                            core::ptr::null_mut(),
                        )
                    };
                    if ok == 0 || n == 0 {
                        break;
                    }
                    total += n as usize;
                    if req_buf[..total].contains(&b'\n') {
                        break;
                    }
                }

                let line = String::from_utf8_lossy(&req_buf[..total]);
                let mut resp = handler(line.trim());
                if !resp.ends_with('\n') {
                    resp.push('\n');
                }
                let mut written: u32 = 0;
                unsafe {
                    WriteFile(
                        pipe,
                        resp.as_ptr(),
                        resp.len() as u32,
                        &mut written,
                        core::ptr::null_mut(),
                    );
                    FlushFileBuffers(pipe);
                    DisconnectNamedPipe(pipe);
                }
            }

            unsafe {
                CloseHandle(pipe);
            }
        }
    }

    pub fn send_command(cmd: &str) -> Result<String, String> {
        let handle = unsafe {
            CreateFileA(
                PIPE_NAME.as_ptr(),
                GENERIC_READ | GENERIC_WRITE,
                0,
                core::ptr::null(),
                OPEN_EXISTING,
                0,
                core::ptr::null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err("NocturnVR daemon is not running (failed to connect to pipe)".to_string());
        }

        let mut payload = cmd.trim().to_string();
        payload.push('\n');
        let mut written: u32 = 0;
        let write_ok = unsafe {
            WriteFile(
                handle,
                payload.as_ptr(),
                payload.len() as u32,
                &mut written,
                core::ptr::null_mut(),
            )
        };
        if write_ok == 0 {
            unsafe { CloseHandle(handle) };
            return Err("failed to send command to NocturnVR daemon".to_string());
        }

        let mut resp_buf = [0u8; 1024];
        let mut total = 0usize;
        while total < resp_buf.len() {
            let mut n: u32 = 0;
            let ok = unsafe {
                ReadFile(
                    handle,
                    resp_buf[total..].as_mut_ptr(),
                    (resp_buf.len() - total) as u32,
                    &mut n,
                    core::ptr::null_mut(),
                )
            };
            if ok == 0 || n == 0 {
                break;
            }
            total += n as usize;
            if resp_buf[..total].contains(&b'\n') {
                break;
            }
        }
        unsafe { CloseHandle(handle) };

        Ok(String::from_utf8_lossy(&resp_buf[..total])
            .trim()
            .to_string())
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::PathBuf;
    use std::sync::Arc;

    fn socket_path() -> PathBuf {
        if let Ok(dir) = std::env::var("XDG_RUNTIME_DIR")
            && !dir.is_empty()
        {
            return PathBuf::from(dir).join("nocturnvr.sock");
        }
        PathBuf::from("/tmp/nocturnvr.sock")
    }

    pub fn run_server<F>(handler: Arc<F>)
    where
        F: Fn(&str) -> String + Send + Sync + 'static,
    {
        let path = socket_path();
        if path.exists() {
            if UnixStream::connect(&path).is_ok() {
                return;
            }
            let _ = std::fs::remove_file(&path);
        }

        let Ok(listener) = UnixListener::bind(&path) else {
            return;
        };

        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(&stream);
            let mut line = String::new();
            if reader.read_line(&mut line).is_ok() {
                let mut resp = handler(line.trim());
                if !resp.ends_with('\n') {
                    resp.push('\n');
                }
                let mut writer = stream;
                let _ = writer.write_all(resp.as_bytes());
                let _ = writer.flush();
            }
        }
    }

    pub fn send_command(cmd: &str) -> Result<String, String> {
        let path = socket_path();
        let mut stream = UnixStream::connect(&path)
            .map_err(|_| "NocturnVR daemon is not running (failed to connect to socket)".to_string())?;
        let mut payload = cmd.trim().to_string();
        payload.push('\n');
        stream
            .write_all(payload.as_bytes())
            .map_err(|e| format!("failed to send command: {e}"))?;
        let _ = stream.flush();

        let mut reader = BufReader::new(stream);
        let mut resp = String::new();
        reader
            .read_line(&mut resp)
            .map_err(|e| format!("failed to read daemon response: {e}"))?;
        Ok(resp.trim().to_string())
    }
}
