//! Local connection between the hook process and the tray program.
//! Windows: named pipe (local clients only; default DACL lets only the
//! creating user write). macOS/Linux: Unix socket with mode 0600.

use serde::{Deserialize, Serialize};
use std::io::Write;
use std::time::{Duration, Instant};

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct HookMsg {
    /// "prompt" | "notification" | "stop" | "test-waiting" | "test-done" | "quit"
    pub ev: String,
    #[serde(default)]
    pub session_id: String,
    #[serde(default)]
    pub cwd: String,
    #[serde(default)]
    pub transcript_path: String,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub notification_type: String,
    #[serde(default)]
    pub last_assistant_message: String,
    /// renamed session (Claude Code sends it with UserPromptSubmit)
    #[serde(default)]
    pub session_title: String,
}

pub fn instance_suffix() -> String {
    match std::env::var("CLAUDE_NOTIFY_INSTANCE") {
        Ok(s) if !s.trim().is_empty() => format!("-{}", s.trim()),
        _ => String::new(),
    }
}

/// Client side: deliver one message, give up quickly. false = no tray program.
pub fn send(msg: &HookMsg, deadline: Instant) -> bool {
    let data = match serde_json::to_vec(msg) {
        Ok(d) => d,
        Err(_) => return false,
    };
    sys::send(&data, deadline)
}

pub use sys::serve;

#[cfg(unix)]
pub use sys::{bind_or_running, Bound};

#[cfg(windows)]
mod sys {
    use super::*;

    pub fn pipe_name() -> String {
        let user = std::env::var("USERNAME").unwrap_or_default();
        let user: String = user.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
        format!(r"\\.\pipe\claude-notify-mqtt-{user}{}", instance_suffix())
    }

    pub fn send(data: &[u8], deadline: Instant) -> bool {
        let name = pipe_name();
        loop {
            match std::fs::OpenOptions::new().write(true).open(&name) {
                Ok(mut f) => return f.write_all(data).is_ok(),
                Err(e) => {
                    // 231 = ERROR_PIPE_BUSY: all instances busy, retry briefly.
                    if e.raw_os_error() == Some(231) && Instant::now() < deadline {
                        std::thread::sleep(Duration::from_millis(15));
                        continue;
                    }
                    return false; // not running (file not found) or anything else
                }
            }
        }
    }

    pub fn serve(on_msg: impl Fn(HookMsg) + Send + Sync + 'static) {
        use std::sync::Arc;
        use windows_sys::Win32::Foundation::*;
        use windows_sys::Win32::Storage::FileSystem::*;
        use windows_sys::Win32::System::Pipes::*;

        let on_msg = Arc::new(on_msg);
        let wname: Vec<u16> = pipe_name().encode_utf16().chain(Some(0)).collect();
        std::thread::spawn(move || loop {
            let h = unsafe {
                CreateNamedPipeW(
                    wname.as_ptr(),
                    PIPE_ACCESS_INBOUND,
                    PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                    PIPE_UNLIMITED_INSTANCES,
                    0,
                    64 * 1024,
                    0,
                    std::ptr::null(),
                )
            };
            if h == INVALID_HANDLE_VALUE {
                std::thread::sleep(Duration::from_secs(1));
                continue;
            }
            let ok = unsafe { ConnectNamedPipe(h, std::ptr::null_mut()) };
            if ok == 0 && unsafe { GetLastError() } != ERROR_PIPE_CONNECTED {
                unsafe { CloseHandle(h) };
                continue;
            }
            let hv = h as usize;
            let cb = on_msg.clone();
            std::thread::spawn(move || {
                let h = hv as HANDLE;
                let mut data = Vec::new();
                let mut buf = [0u8; 16 * 1024];
                loop {
                    let mut n = 0u32;
                    let r = unsafe { ReadFile(h, buf.as_mut_ptr(), buf.len() as u32, &mut n, std::ptr::null_mut()) };
                    if r == 0 || n == 0 {
                        break;
                    }
                    data.extend_from_slice(&buf[..n as usize]);
                    if data.len() > 1024 * 1024 {
                        break;
                    }
                }
                unsafe {
                    DisconnectNamedPipe(h);
                    CloseHandle(h);
                }
                if let Ok(m) = serde_json::from_slice::<HookMsg>(&data) {
                    cb(m);
                }
            });
        });
    }
}

#[cfg(unix)]
mod sys {
    use super::*;
    use std::io::Read;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::PathBuf;

    pub fn socket_path() -> PathBuf {
        let name = format!("claude-notify-mqtt{}.sock", instance_suffix());
        match std::env::var_os("XDG_RUNTIME_DIR") {
            Some(d) if !d.is_empty() => PathBuf::from(d).join(name),
            _ => {
                let uid = unsafe { libc::getuid() };
                std::env::temp_dir().join(format!("claude-notify-mqtt-{uid}{}.sock", instance_suffix()))
            }
        }
    }

    pub fn send(data: &[u8], deadline: Instant) -> bool {
        let _ = deadline;
        match UnixStream::connect(socket_path()) {
            Ok(mut s) => {
                let _ = s.set_write_timeout(Some(Duration::from_millis(500)));
                s.write_all(data).is_ok()
            }
            Err(_) => false,
        }
    }

    pub struct Bound(UnixListener);

    /// Single instance: Err(()) if another tray program answers on the socket.
    pub fn bind_or_running() -> Result<Bound, ()> {
        let p = socket_path();
        if UnixStream::connect(&p).is_ok() {
            return Err(());
        }
        let _ = std::fs::remove_file(&p); // stale socket of a crashed run
        let l = UnixListener::bind(&p).map_err(|_| ())?;
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600));
        Ok(Bound(l))
    }

    pub fn serve(bound: Bound, on_msg: impl Fn(HookMsg) + Send + Sync + 'static) {
        let on_msg = std::sync::Arc::new(on_msg);
        std::thread::spawn(move || {
            for s in bound.0.incoming() {
                let Ok(mut s) = s else { continue };
                let cb = on_msg.clone();
                std::thread::spawn(move || {
                    let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
                    let mut data = Vec::new();
                    let _ = (&mut s).take(1024 * 1024).read_to_end(&mut data);
                    if let Ok(m) = serde_json::from_slice::<HookMsg>(&data) {
                        cb(m);
                    }
                });
            }
        });
    }

    pub fn cleanup() {
        let _ = std::fs::remove_file(socket_path());
    }
}

#[cfg(unix)]
pub use sys::cleanup;
