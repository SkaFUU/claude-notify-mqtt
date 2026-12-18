#![cfg_attr(windows, windows_subsystem = "windows")]
// the build without tray program leaves menu texts etc. unused
#![cfg_attr(not(feature = "tray"), allow(dead_code, unused_imports))]
//! Claude Notify MQTT: reports Claude Code events (done / waiting for input)
//! via MQTT, with optional Home Assistant discovery.
//!
//!   claude-notify-mqtt                       tray program
//!   claude-notify-mqtt hook <prompt|notification|stop|permission|question|continue>   Claude Code hook (stdin: hook JSON)
//!   claude-notify-mqtt install-hooks|uninstall-hooks [settings.json]
//!   claude-notify-mqtt test [waiting|done]   send a test notification
//!   claude-notify-mqtt automation            print the Home Assistant automation template
//!   claude-notify-mqtt config [show|path|set key=value …|password]
//!   claude-notify-mqtt quit                  end a running tray program cleanly

mod config;
mod core;
mod direct;
mod hook;
mod hooks_install;
mod i18n;
#[cfg(feature = "tray")]
mod icons;
mod ipc;
mod mqtt;
mod platform;
mod remote;
#[cfg(all(windows, feature = "tray"))]
mod settings;
mod text;
#[cfg(feature = "tray")]
mod tray;
#[cfg(all(unix, feature = "tray"))]
mod tray_unix;
#[cfg(all(windows, feature = "tray"))]
mod tray_win;
mod update;

pub const APP_NAME: &str = "Claude Notify MQTT";

use std::time::{Duration, Instant};

const HELP: &str = "\
claude-notify-mqtt – Claude Code notifications via MQTT / Home Assistant

usage:
  claude-notify-mqtt                          start the tray program
  claude-notify-mqtt install-hooks [file]     register the hooks in ~/.claude/settings.json
  claude-notify-mqtt uninstall-hooks [file]   remove them again
  claude-notify-mqtt config show|path         show the settings / settings file
  claude-notify-mqtt config set key=value …   e.g. host=192.168.1.10 user=claude direct=true
  claude-notify-mqtt config password          read the MQTT password from stdin
  claude-notify-mqtt test [waiting|done]      send a test notification
  claude-notify-mqtt automation               print a Home Assistant automation template
  claude-notify-mqtt automation answers       … the one for answering from the phone
  claude-notify-mqtt mute \"<session name>\"     no notifications from this session
  claude-notify-mqtt unmute \"<session name>\"   notifications again (no name = all)
  claude-notify-mqtt update [--check]         install the latest version from GitHub
  claude-notify-mqtt quit                     end a running tray program
  claude-notify-mqtt hook <prompt|notification|stop|permission|question|continue>   (used by Claude Code)

keys for config set: host port user password tls topic_base discovery
  discovery_prefix direct notifications notify_waiting notify_done done_min
  muted_sessions (comma separated) update_check auto_update
  remote_answer away send_details answer_wait_s away_idle_min
";

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let a = |i: usize| args.get(i).map(|s| s.as_str());
    match a(1) {
        Some("hook") if a(2) == Some("permission") => remote::run_permission(),
        Some("hook") if a(2) == Some("question") => remote::run_question(),
        Some("hook") if a(2) == Some("continue") => remote::run_continue(),
        Some("hook") => hook::run(a(2).unwrap_or("")),
        Some("direct") => {
            // started detached by the hook (hook-only mode)
            if let Some(m) = a(2).and_then(hook::decode) {
                let _ = direct::run(m);
            }
        }
        // started by an update: wait for the old version to end, then run
        Some("--after-update") => run_tray(true),
        Some(cmd) => {
            platform::attach_console();
            // `… | head` / `grep -q`: end quietly like other CLI tools instead of panicking
            #[cfg(unix)]
            unsafe {
                libc::signal(libc::SIGPIPE, libc::SIG_DFL);
            }
            std::process::exit(cli(cmd, &args[2..]));
        }
        None => run_tray(false),
    }
}

#[cfg(all(windows, feature = "tray"))]
fn run_tray(wait: bool) {
    tray_win::run(wait);
}

#[cfg(all(unix, feature = "tray"))]
fn run_tray(wait: bool) {
    tray_unix::run(wait);
}

#[cfg(not(feature = "tray"))]
fn run_tray(_wait: bool) {
    platform::attach_console();
    print!("{HELP}");
    println!("\n(built without tray program – hook-only mode: set direct=true)");
}

fn cli(cmd: &str, rest: &[String]) -> i32 {
    match cmd {
        "install-hooks" => hooks_install::run(true, rest.first().map(|s| s.as_str())),
        "uninstall-hooks" => hooks_install::run(false, rest.first().map(|s| s.as_str())),
        "quit" => quit(),
        "test" => test(rest.first().map(|s| s.as_str()).unwrap_or("done")),
        "automation" => {
            let cfg = config::load();
            let ids = mqtt::Ids::new(&cfg);
            if rest.first().is_some_and(|s| s == "answers") {
                print!("{}", core::answer_automation_yaml(&ids));
            } else {
                print!("{}", core::automation_yaml(&ids));
            }
            0
        }
        "config" => config_cmd(rest),
        "mute" | "unmute" => mute_cmd(cmd == "mute", &rest.join(" ")),
        "update" => update_cmd(rest.iter().any(|a| a == "--check")),
        "--version" | "-V" | "version" => {
            println!("claude-notify-mqtt {}", env!("CARGO_PKG_VERSION"));
            0
        }
        "--help" | "-h" | "help" => {
            print!("{HELP}");
            0
        }
        _ => {
            eprint!("unknown command: {cmd}\n\n{HELP}");
            2
        }
    }
}

fn quit() -> i32 {
    if quit_running() { 0 } else { 1 }
}

/// Asks a running tray program to end. true if one was found.
fn quit_running() -> bool {
    #[cfg(all(windows, feature = "tray"))]
    if tray_win::quit_running() {
        return true;
    }
    let m = ipc::HookMsg { ev: "quit".into(), ..Default::default() };
    ipc::send(&m, Instant::now() + Duration::from_millis(500))
}

/// The running tray program notices the changed settings file by itself.
fn mute_cmd(mute: bool, name: &str) -> i32 {
    let mut cfg = config::load();
    let name = name.trim();
    if name.is_empty() {
        if mute {
            eprintln!("usage: claude-notify-mqtt mute \"<session name>\"");
            return 2;
        }
        cfg.muted_sessions.clear();
    } else {
        cfg.set_muted(name, mute);
    }
    config::save(&cfg);
    if cfg.muted_sessions.is_empty() {
        println!("all sessions send notifications");
    } else {
        println!("muted: {}", cfg.muted_sessions.join(", "));
    }
    0
}

fn update_cmd(check_only: bool) -> i32 {
    let cur = update::current();
    let r = match update::latest() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("update check failed: {e}");
            return 1;
        }
    };
    println!("installed {cur}, latest {}", r.version);
    if !r.is_newer() {
        println!("up to date");
        return 0;
    }
    if check_only {
        return 0;
    }
    if !r.installable() {
        eprintln!("the files of {} are not available yet – try again in a few minutes", r.version);
        return 1;
    }
    match update::install(&r) {
        Ok(exe) => {
            println!("updated to {} ({})", r.version, exe.display());
            // a running tray program is restarted with the new version
            if cfg!(feature = "tray") && quit_running() {
                platform::spawn_detached_path(&exe, &["--after-update"]);
                println!("tray program restarted");
            }
            0
        }
        Err(e) => {
            eprintln!("update failed: {e}");
            1
        }
    }
}

/// Test notification: through the tray program if it runs, else directly.
fn test(kind: &str) -> i32 {
    let kind = if kind.starts_with('w') { "waiting" } else { "done" };
    let cwd = std::env::current_dir().map(|p| p.display().to_string()).unwrap_or_default();
    let m = ipc::HookMsg { ev: format!("test-{kind}"), cwd, ..Default::default() };
    if ipc::send(&m, Instant::now() + Duration::from_millis(500)) {
        println!("sent to the running tray program");
        return 0;
    }
    match direct::run(m) {
        Ok(s) => {
            println!("{s}");
            0
        }
        Err(e) => {
            eprintln!("error: {e}");
            1
        }
    }
}

fn config_cmd(rest: &[String]) -> i32 {
    let mut cfg = config::load();
    match rest.first().map(|s| s.as_str()).unwrap_or("show") {
        "show" => {
            println!("{}", cfg.show());
            println!("# {}", config::path().display());
            0
        }
        "path" => {
            println!("{}", config::path().display());
            0
        }
        "set" => {
            for kv in &rest[1..] {
                let Some((k, v)) = kv.split_once('=') else {
                    eprintln!("expected key=value: {kv}");
                    return 2;
                };
                if let Err(e) = cfg.set_kv(k.trim(), v) {
                    eprintln!("{e}");
                    return 2;
                }
            }
            config::save(&cfg);
            println!("{}", cfg.show());
            0
        }
        "password" => {
            use std::io::Read;
            let mut s = String::new();
            let _ = std::io::stdin().read_to_string(&mut s);
            cfg.set_password(s.trim_end_matches(['\r', '\n']));
            config::save(&cfg);
            println!("password saved");
            0
        }
        other => {
            eprintln!("unknown: config {other}");
            2
        }
    }
}
