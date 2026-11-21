//! Local named pipe between the hook process and the tray program.
//! The pipe only accepts local clients; the default DACL lets only the
//! creating user (and admins/SYSTEM) write to it.

use serde::{Deserialize, Serialize};
use std::io::Write;
use std::time::{Duration, Instant};

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct HookMsg {
    /// "prompt" | "notification" | "stop"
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
}

pub fn instance_suffix() -> String {
    match std::env::var("CLAUDE_NOTIFY_INSTANCE") {
        Ok(s) if !s.trim().is_empty() => format!("-{}", s.trim()),
        _ => String::new(),
    }
}

pub fn pipe_name() -> String {
    let user = std::env::var("USERNAME").unwrap_or_default();
    let user: String = user
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    format!(r"\\.\pipe\claude-notify-mqtt-{user}{}", instance_suffix())
}

/// Client side: deliver one message, give up quickly.
pub fn send(msg: &HookMsg, deadline: Instant) -> bool {
    let data = match serde_json::to_vec(msg) {
        Ok(d) => d,
        Err(_) => return false,
    };
    let name = pipe_name();
    loop {
        match std::fs::OpenOptions::new().write(true).open(&name) {
            Ok(mut f) => return f.write_all(&data).is_ok(),
            Err(e) => {
                // 231 = ERROR_PIPE_BUSY: all instances busy, retry briefly.
                if e.raw_os_error() == Some(231) && Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(15));
                    continue;
                }
                // not running (file not found) or anything else: give up
                return false;
            }
        }
    }
}

#[cfg(windows)]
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
                let r = unsafe {
                    ReadFile(h, buf.as_mut_ptr(), buf.len() as u32, &mut n, std::ptr::null_mut())
                };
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
