//! Windows message loop for the tray program. Other threads (pipe server,
//! MQTT) send `UiEvent`s through a channel and wake the UI thread with a
//! window message to a message-only window.

use crate::settings;
use crate::tray::{Action, App, UiEvent};
use std::cell::RefCell;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Mutex, OnceLock};
use tray_icon::menu::{ContextMenu, MenuEvent};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const WM_APP_EVENT: u32 = WM_APP + 1;
const TIMER_DEVMENU: usize = 1;
const TIMER_DEVMENU_END: usize = 2;
const TIMER_DEVMENU_SUB: usize = 3;
static DEV_SUB: AtomicIsize = AtomicIsize::new(0);
const MSG_CLASS: &str = "ClaudeNotifyMqttMsg";

static MSG_HWND: AtomicIsize = AtomicIsize::new(0);
static TX: OnceLock<Mutex<Sender<UiEvent>>> = OnceLock::new();

pub fn post(ev: UiEvent) {
    if let Some(tx) = TX.get() {
        if tx.lock().map(|t| t.send(ev).is_ok()).unwrap_or(false) {
            let h = MSG_HWND.load(Ordering::SeqCst);
            if h != 0 {
                unsafe { PostMessageW(h as HWND, WM_APP_EVENT, 0, 0) };
            }
        }
    }
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
    static RX: RefCell<Option<Receiver<UiEvent>>> = const { RefCell::new(None) };
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn dev_env(name: &str) -> Option<String> {
    std::env::var(format!("CLAUDE_NOTIFY_{name}")).ok()
}

/// Only one tray program per user (and test instance).
fn single_instance() -> bool {
    use windows_sys::Win32::System::Threading::CreateMutexW;
    let name = wide(&format!("Local\\claude-notify-mqtt{}", crate::ipc::instance_suffix()));
    let h = unsafe { CreateMutexW(std::ptr::null(), 0, name.as_ptr()) };
    if h.is_null() {
        return false;
    }
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        // our handle would keep the mutex alive: close it before trying again
        unsafe { CloseHandle(h) };
        return false;
    }
    true
}

static RESTART: Mutex<Option<std::path::PathBuf>> = Mutex::new(None);

/// `wait`: started by an update – the old version is still ending.
pub fn run(wait: bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !single_instance() {
        if !wait || std::time::Instant::now() > deadline {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    let (tx, rx) = channel();
    let _ = TX.set(Mutex::new(tx));
    RX.with(|r| *r.borrow_mut() = Some(rx));

    unsafe {
        windows_sys::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
            windows_sys::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        );
    }
    let hwnd = create_msg_window();
    MSG_HWND.store(hwnd as isize, Ordering::SeqCst);

    MenuEvent::set_event_handler(Some(|e: MenuEvent| post(UiEvent::Menu(e.id.0.clone()))));

    let app = App::new(post);
    let needs_login = app.needs_login();
    let cfg = app.cfg.clone();
    APP.with(|a| *a.borrow_mut() = Some(app));

    // pipe server for the hook processes
    crate::ipc::serve(|mut m| {
        if m.ev == "stop" && m.last_assistant_message.is_empty() && !m.transcript_path.is_empty() {
            // older Claude Code without last_assistant_message: read the transcript
            std::thread::sleep(std::time::Duration::from_millis(300));
            m.last_assistant_message = crate::text::last_assistant_text(&m.transcript_path).unwrap_or_default();
        }
        post(UiEvent::Hook(m));
    });

    crate::tray::watch_config(post);

    // dev aids for screenshots (no input, no focus change):
    // CLAUDE_NOTIFY_DEVMENU=x,y[,n] shows the menu, CLAUDE_NOTIFY_DEVSETTINGS=1 the settings window
    if dev_env("DEVMENU").is_some() {
        unsafe { SetTimer(hwnd, TIMER_DEVMENU, 2500, None) };
    }
    if dev_env("DEVSETTINGS").is_some() {
        settings::open(&cfg, "", false, |s| post(UiEvent::Settings(s)));
    } else if needs_login {
        // first start: ask for the MQTT login right away
        settings::open(&cfg, crate::i18n::c_enter_login(), true, |s| post(UiEvent::Settings(s)));
    }

    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            if settings::is_dialog_message(&msg) {
                continue;
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    APP.with(|a| {
        if let Some(mut app) = a.borrow_mut().take() {
            app.shutdown();
        }
    });
    if let Some(exe) = RESTART.lock().ok().and_then(|mut r| r.take()) {
        crate::tray::start_new_version(&exe);
    }
}

fn msg_window_title() -> String {
    format!("ClaudeNotifyMqtt{}", crate::ipc::instance_suffix())
}

/// Asks a running tray program (also 0.2.0) to exit cleanly. true if found.
pub fn quit_running() -> bool {
    unsafe {
        let h = FindWindowExW(HWND_MESSAGE, std::ptr::null_mut(), wide(MSG_CLASS).as_ptr(), wide(&msg_window_title()).as_ptr());
        if h.is_null() {
            return false;
        }
        PostMessageW(h, WM_CLOSE, 0, 0);
        true
    }
}

fn create_msg_window() -> HWND {
    unsafe {
        let hinst = GetModuleHandleW(std::ptr::null());
        let class = wide(MSG_CLASS);
        let title = wide(&msg_window_title());
        let wc = WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(msg_wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hIcon: std::ptr::null_mut(),
            hCursor: std::ptr::null_mut(),
            hbrBackground: std::ptr::null_mut(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class.as_ptr(),
        };
        RegisterClassW(&wc);
        CreateWindowExW(0, class.as_ptr(), title.as_ptr(), 0, 0, 0, 0, 0, HWND_MESSAGE, std::ptr::null_mut(), hinst, std::ptr::null())
    }
}

unsafe extern "system" fn msg_wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_APP_EVENT => {
            drain();
            0
        }
        // `claude-notify-mqtt.exe quit` (e.g. from install.ps1): clean exit
        WM_CLOSE => {
            unsafe { PostQuitMessage(0) };
            0
        }
        WM_TIMER if wp == TIMER_DEVMENU => {
            unsafe { KillTimer(h, TIMER_DEVMENU) };
            dev_menu(h);
            0
        }
        WM_TIMER if wp == TIMER_DEVMENU_SUB => {
            unsafe {
                KillTimer(h, TIMER_DEVMENU_SUB);
                // our own popup menu window (#32768) – checked by process id
                let m = FindWindowW(wide("#32768").as_ptr(), std::ptr::null());
                let mut pid = 0u32;
                GetWindowThreadProcessId(m, &mut pid);
                if !m.is_null() && pid == std::process::id() {
                    const VK_DOWN: usize = 0x28;
                    const VK_RIGHT: usize = 0x27;
                    for _ in 0..DEV_SUB.load(Ordering::SeqCst) {
                        PostMessageW(m, WM_KEYDOWN, VK_DOWN, 0);
                    }
                    PostMessageW(m, WM_KEYDOWN, VK_RIGHT, 0);
                }
            }
            0
        }
        WM_TIMER if wp == TIMER_DEVMENU_END => {
            unsafe {
                KillTimer(h, TIMER_DEVMENU_END);
                EndMenu();
            }
            0
        }
        _ => unsafe { DefWindowProcW(h, msg, wp, lp) },
    }
}

fn drain() {
    loop {
        let ev = RX.with(|r| r.borrow().as_ref().and_then(|rx| rx.try_recv().ok()));
        let Some(ev) = ev else { break };
        // the settings window is opened outside of the APP borrow
        let action = APP.with(|a| a.borrow_mut().as_mut().map(|app| app.handle(ev)));
        match action {
            Some(Action::OpenSettings) => {
                let (cfg, info) = APP.with(|a| {
                    let b = a.borrow();
                    let app = b.as_ref().unwrap();
                    (app.cfg.clone(), app.conn_text())
                });
                settings::open(&cfg, &info, true, |s| post(UiEvent::Settings(s)));
            }
            Some(Action::Quit) => unsafe { PostQuitMessage(0) },
            Some(Action::Restart(exe)) => {
                if let Ok(mut r) = RESTART.lock() {
                    *r = Some(exe);
                }
                unsafe { PostQuitMessage(0) }
            }
            _ => {}
        }
    }
}

/// Shows the context menu without input or focus change (for screenshots).
/// CLAUDE_NOTIFY_DEVMENU=x,y[,n] – n>0 then opens the n-th item (a submenu) by
/// posting arrow keys to OUR menu window only (never to other windows).
fn dev_menu(h: HWND) {
    let pos = dev_env("DEVMENU").unwrap_or_default();
    let mut it = pos.split(',').filter_map(|v| v.trim().parse::<i32>().ok());
    let (x, y) = (it.next().unwrap_or(900), it.next().unwrap_or(500));
    let hmenu = APP.with(|a| a.borrow().as_ref().map(|app| app.menu.hpopupmenu()));
    if let Some(hm) = hmenu {
        unsafe {
            SetTimer(h, TIMER_DEVMENU_END, 6000, None);
            if let Some(n) = it.next().filter(|n| *n > 0) {
                DEV_SUB.store(n as isize, Ordering::SeqCst);
                SetTimer(h, TIMER_DEVMENU_SUB, 600, None);
            }
            TrackPopupMenu(hm as HMENU, TPM_RETURNCMD | TPM_NONOTIFY | TPM_BOTTOMALIGN | TPM_RIGHTALIGN, x, y, 0, h, std::ptr::null());
        }
    }
}
