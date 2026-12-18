use base64::Engine;
use std::path::{Path, PathBuf};

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

pub fn config_base() -> PathBuf {
    std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."))
}

/// Per-user folder for small state files (hook-only mode).
pub fn state_base() -> PathBuf {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(config_base)
}

pub fn write_private(p: &Path, data: &[u8]) -> std::io::Result<()> {
    // %APPDATA% is already private to the user
    std::fs::write(p, data)
}

pub fn local_time_text() -> String {
    let t = unsafe {
        let mut st = std::mem::zeroed();
        windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut st);
        st
    };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    )
}

/// PC name in its real spelling ("My-PC"); COMPUTERNAME is upper case.
pub fn host_name() -> String {
    use windows_sys::Win32::System::SystemInformation::{ComputerNameDnsHostname, GetComputerNameExW};
    let mut buf = [0u16; 256];
    let mut n = buf.len() as u32;
    if unsafe { GetComputerNameExW(ComputerNameDnsHostname, buf.as_mut_ptr(), &mut n) } != 0 && n > 0 {
        return String::from_utf16_lossy(&buf[..n as usize]);
    }
    std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC".into())
}

pub fn ui_is_german() -> bool {
    let id = unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() };
    (id & 0x3ff) == 0x07 // LANG_GERMAN
}

// ---- DPAPI ----

pub fn protect(pw: &str) -> Option<String> {
    dpapi(pw.as_bytes(), true).map(|b| base64::engine::general_purpose::STANDARD.encode(b))
}

pub fn unprotect(blob: &str) -> Option<String> {
    base64::engine::general_purpose::STANDARD
        .decode(blob)
        .ok()
        .and_then(|b| dpapi(&b, false))
        .and_then(|b| String::from_utf8(b).ok())
}

fn dpapi(data: &[u8], protect: bool) -> Option<Vec<u8>> {
    use windows_sys::Win32::Foundation::{LocalFree, HLOCAL};
    use windows_sys::Win32::Security::Cryptography::*;
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
    let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
    let ok = unsafe {
        if protect {
            CryptProtectData(&input, std::ptr::null(), std::ptr::null(), std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        } else {
            CryptUnprotectData(&input, std::ptr::null_mut(), std::ptr::null(), std::ptr::null(), std::ptr::null(), CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        }
    };
    if ok == 0 || out.pbData.is_null() {
        return None;
    }
    let v = unsafe { std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec() };
    unsafe { LocalFree(out.pbData as HLOCAL) };
    Some(v)
}

// ---- autostart (HKCU\...\Run) ----

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

fn run_value_name() -> String {
    format!("Claude Notify MQTT{}", crate::ipc::instance_suffix())
}

pub fn autostart_enabled() -> bool {
    let hk = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER);
    hk.open_subkey(RUN_KEY).and_then(|k| k.get_value::<String, _>(run_value_name())).is_ok()
}

pub fn set_autostart(on: bool) -> std::io::Result<()> {
    let hk = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER);
    let (k, _) = hk.create_subkey(RUN_KEY)?;
    if on {
        let exe = std::env::current_exe()?;
        k.set_value(run_value_name(), &format!("\"{}\"", exe.display()))
    } else {
        match k.delete_value(run_value_name()) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            r => r,
        }
    }
}

// ---- small UI helpers ----

pub fn message_box(t: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONWARNING};
    unsafe { MessageBoxW(std::ptr::null_mut(), wide(t).as_ptr(), wide(crate::APP_NAME).as_ptr(), MB_ICONWARNING) };
}

/// Yes/no question. true = yes.
pub fn confirm(t: &str) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{IDYES, MB_ICONQUESTION, MB_YESNO, MessageBoxW};
    unsafe { MessageBoxW(std::ptr::null_mut(), wide(t).as_ptr(), wide(crate::APP_NAME).as_ptr(), MB_YESNO | MB_ICONQUESTION) == IDYES }
}

pub fn open_url(url: &str) {
    unsafe {
        windows_sys::Win32::UI::Shell::ShellExecuteW(
            std::ptr::null_mut(),
            wide("open").as_ptr(),
            wide(url).as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
        );
    }
}

pub fn set_clipboard(text: &str) -> bool {
    use windows_sys::Win32::Foundation::HANDLE;
    use windows_sys::Win32::System::DataExchange::*;
    use windows_sys::Win32::System::Memory::*;
    const CF_UNICODETEXT: u32 = 13;
    let data = wide(&text.replace("\r\n", "\n").replace('\n', "\r\n"));
    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return false;
        }
        EmptyClipboard();
        let mut ok = false;
        let hmem = GlobalAlloc(GMEM_MOVEABLE, data.len() * 2);
        if !hmem.is_null() {
            let p = GlobalLock(hmem) as *mut u16;
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
                GlobalUnlock(hmem);
                if SetClipboardData(CF_UNICODETEXT, hmem as HANDLE).is_null() {
                    windows_sys::Win32::Foundation::GlobalFree(hmem);
                } else {
                    ok = true;
                }
            }
        }
        CloseClipboard();
        ok
    }
}

/// Starts this exe again, fully detached (no console, not waited for).
pub fn spawn_detached(args: &[&str]) -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    spawn_detached_path(&exe, args)
}

pub fn spawn_detached_path(exe: &std::path::Path, args: &[&str]) -> bool {
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
    let mk = |flags: u32| {
        std::process::Command::new(exe)
            .args(args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .creation_flags(flags)
            .spawn()
    };
    // leave a job object of the caller if allowed, so we are not killed with it
    mk(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB)
        .or_else(|_| mk(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP))
        .is_ok()
}

/// Seconds since the last keyboard/mouse input of this user session.
pub fn idle_secs() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::GetTickCount;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    let mut li = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    if unsafe { GetLastInputInfo(&mut li) } == 0 {
        return None;
    }
    let now = unsafe { GetTickCount() };
    Some(now.wrapping_sub(li.dwTime) as u64 / 1000)
}

/// For console output of a GUI-subsystem exe (CLI commands).
/// Only if stdout is not redirected already (redirect wins).
pub fn attach_console() {
    use windows_sys::Win32::System::Console::*;
    unsafe {
        let h = GetStdHandle(STD_OUTPUT_HANDLE);
        if h.is_null() || h == windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}
