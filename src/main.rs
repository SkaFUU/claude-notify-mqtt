#![windows_subsystem = "windows"]
//! Claude Notify MQTT: reports Claude Code events (done / waiting for input)
//! via MQTT to Home Assistant.
//!
//!   claude-notify-mqtt.exe                      tray program
//!   claude-notify-mqtt.exe hook <stop|notification|prompt>   Claude Code hook
//!   claude-notify-mqtt.exe install-hooks|uninstall-hooks [settings.json]
//!   claude-notify-mqtt.exe quit                 ends a running tray program cleanly

mod app;
mod config;
mod hook;
mod hooks_install;
mod i18n;
mod icons;
mod ipc;
mod mqtt;
mod settings;
mod text;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(|s| s.as_str()) {
        Some("hook") => hook::run(args.get(2).map(|s| s.as_str()).unwrap_or("")),
        Some("install-hooks") => std::process::exit(hooks_install::run(true, args.get(2).map(|s| s.as_str()))),
        Some("uninstall-hooks") => std::process::exit(hooks_install::run(false, args.get(2).map(|s| s.as_str()))),
        Some("quit") => {
            std::process::exit(if app::quit_running() { 0 } else { 1 });
        }
        Some("--version") => {
            println!("claude-notify-mqtt {}", env!("CARGO_PKG_VERSION"));
        }
        _ => {
            if !single_instance() {
                return;
            }
            app::run();
        }
    }
}

/// Only one tray program per user (and test instance).
fn single_instance() -> bool {
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    use windows_sys::Win32::System::Threading::CreateMutexW;
    let name: Vec<u16> = format!("Local\\claude-notify-mqtt{}", ipc::instance_suffix())
        .encode_utf16()
        .chain(Some(0))
        .collect();
    let h = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    !h.is_null() && unsafe { GetLastError() } != ERROR_ALREADY_EXISTS
}
