//! Tray program: owns all state on the UI thread. Other threads (pipe server,
//! MQTT) send `UiEvent`s through a channel and wake the UI thread with a
//! window message to a message-only window.

use crate::config::{self, Config};
use crate::i18n;
use crate::icons::{self, Look};
use crate::ipc::HookMsg;
use crate::mqtt::{self, Ids, Mqtt, Note};
use crate::settings;
use crate::text;
use serde_json::json;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;
use tray_icon::menu::{CheckMenuItem, ContextMenu, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{TrayIcon, TrayIconBuilder};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub const APP_NAME: &str = "Claude Notify MQTT";
pub const REPO_URL: &str = "https://github.com/SkaFUU/claude-notify-mqtt";

pub enum UiEvent {
    Hook(HookMsg),
    Mqtt(Note),
    Menu(String),
    Settings(settings::Saved),
}

const WM_APP_EVENT: u32 = WM_APP + 1;
const TIMER_DEVMENU: usize = 1;
const TIMER_DEVMENU_END: usize = 2;
const TIMER_DEVMENU_SUB: usize = 3;
static DEV_SUB: AtomicIsize = AtomicIsize::new(0);
const MIN_CHOICES: [u32; 8] = [0, 1, 2, 5, 10, 15, 30, 60];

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

enum Conn {
    Connected,
    Connecting,
    Error(String),
}

struct Items {
    conn: MenuItem,
    status: MenuItem,
    enabled: CheckMenuItem,
    waiting: CheckMenuItem,
    done: CheckMenuItem,
    min_sub: Submenu,
    mins: Vec<(u32, CheckMenuItem)>,
    autostart: CheckMenuItem,
    info: Vec<MenuItem>,
}

struct App {
    cfg: Config,
    ids: Ids,
    mqtt: Mqtt,
    tray: TrayIcon,
    menu: Menu,
    items: Items,
    conn: Conn,
    look: Option<Look>,
    // current status (MQTT values: idle | working | waiting | done)
    status: String,
    project: String,
    text: String,
    session: String,
    time: String,
    duration_min: Option<u64>,
    last_msg: String,
    starts: HashMap<String, Instant>,
    last_ev: HashMap<String, String>,
}

fn dev_env(name: &str) -> Option<String> {
    std::env::var(format!("CLAUDE_NOTIFY_{name}")).ok()
}

pub fn run() {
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

    let cfg = config::load();
    let ids = Ids::new(&cfg);
    let (menu, items) = build_menu(&cfg);
    let tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu.clone()))
        .with_menu_on_left_click(true)
        .with_tooltip(APP_NAME)
        .with_icon(icons::icon(Look::Error))
        .build()
        .expect("tray icon");
    let mqtt = Mqtt::new(|n| post(UiEvent::Mqtt(n)));

    let mut app = App {
        cfg,
        ids,
        mqtt,
        tray,
        menu,
        items,
        conn: Conn::Connecting,
        look: None,
        status: "idle".into(),
        project: String::new(),
        text: String::new(),
        session: String::new(),
        time: now_text(),
        duration_min: None,
        last_msg: String::new(),
        starts: HashMap::new(),
        last_ev: HashMap::new(),
    };
    app.mqtt.start(&app.cfg, &app.ids);
    app.refresh_ui();
    let cfg = app.cfg.clone();
    APP.with(|a| *a.borrow_mut() = Some(app));

    // pipe server for the hook processes
    crate::ipc::serve(|mut m| {
        if m.ev == "stop" && m.last_assistant_message.is_empty() && !m.transcript_path.is_empty() {
            // older Claude Code without last_assistant_message: read the transcript
            std::thread::sleep(std::time::Duration::from_millis(300));
            m.last_assistant_message = text::last_assistant_text(&m.transcript_path).unwrap_or_default();
        }
        post(UiEvent::Hook(m));
    });

    // dev aids for screenshots (no input, no focus change):
    // CLAUDE_NOTIFY_DEVMENU=x,y shows the menu, CLAUDE_NOTIFY_DEVSETTINGS=1 the settings window
    if dev_env("DEVMENU").is_some() {
        unsafe { SetTimer(hwnd, TIMER_DEVMENU, 2500, None) };
    }
    if dev_env("DEVSETTINGS").is_some() {
        settings::open(&cfg, "", false, |s| post(UiEvent::Settings(s)));
    } else if cfg.user.trim().is_empty() {
        // first start: ask for the MQTT login right away
        settings::open(&cfg, i18n::c_enter_login(), true, |s| post(UiEvent::Settings(s)));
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
            app.mqtt.shutdown(&app.ids);
            drop(app.tray);
        }
    });
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

const MSG_CLASS: &str = "ClaudeNotifyMqttMsg";

fn msg_window_title() -> String {
    format!("ClaudeNotifyMqtt{}", crate::ipc::instance_suffix())
}

/// Asks a running tray program to exit cleanly. Returns true if one was found.
pub fn quit_running() -> bool {
    unsafe {
        let h = FindWindowExW(
            HWND_MESSAGE,
            std::ptr::null_mut(),
            wide(MSG_CLASS).as_ptr(),
            wide(&msg_window_title()).as_ptr(),
        );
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
        CreateWindowExW(
            0,
            class.as_ptr(),
            title.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            std::ptr::null_mut(),
            hinst,
            std::ptr::null(),
        )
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
        // settings dialog is opened outside of the APP borrow
        let mut open_settings = false;
        APP.with(|a| {
            if let Some(app) = a.borrow_mut().as_mut() {
                open_settings = app.handle(ev);
            }
        });
        if open_settings {
            let (cfg, info) = APP.with(|a| {
                let b = a.borrow();
                let app = b.as_ref().unwrap();
                (app.cfg.clone(), app.conn_text())
            });
            settings::open(&cfg, &info, true, |s| post(UiEvent::Settings(s)));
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

fn build_menu(cfg: &Config) -> (Menu, Items) {
    let menu = Menu::new();
    let conn = MenuItem::with_id("conn", "…", false, None);
    let status = MenuItem::with_id("status", "…", false, None);
    let enabled = CheckMenuItem::with_id("enabled", i18n::m_notifications(), true, cfg.enabled, None);
    let ev_sub = Submenu::new(i18n::m_events(), true);
    let waiting = CheckMenuItem::with_id("waiting", i18n::m_ev_waiting(), true, cfg.notify_waiting, None);
    let done = CheckMenuItem::with_id("done", i18n::m_ev_done(), true, cfg.notify_done, None);
    let _ = ev_sub.append_items(&[&waiting, &done]);
    let min_sub = Submenu::new(i18n::min_label(cfg.done_min), true);
    let mut mins = Vec::new();
    for m in MIN_CHOICES {
        let label = if m == 0 { i18n::m_immediately().to_string() } else { format!("{m} min") };
        let it = CheckMenuItem::with_id(format!("min:{m}"), label, true, cfg.done_min == m, None);
        let _ = min_sub.append(&it);
        mins.push((m, it));
    }
    let settings = MenuItem::with_id("settings", i18n::m_settings(), true, None);
    let autostart = CheckMenuItem::with_id("autostart", i18n::m_autostart(), true, config::autostart_enabled(), None);
    let info_sub = Submenu::new(i18n::m_info(), true);
    let info: Vec<MenuItem> = (0..6).map(|i| MenuItem::with_id(format!("info:{i}"), "…", false, None)).collect();
    for i in &info {
        let _ = info_sub.append(i);
    }
    let _ = info_sub.append_items(&[
        &PredefinedMenuItem::separator(),
        &MenuItem::with_id("copy", i18n::m_copy_topics(), true, None),
        &MenuItem::with_id("readme", i18n::m_readme(), true, None),
    ]);
    let quit = MenuItem::with_id("quit", i18n::m_quit(), true, None);
    let _ = menu.append_items(&[
        &conn,
        &status,
        &PredefinedMenuItem::separator(),
        &enabled,
        &ev_sub,
        &min_sub,
        &PredefinedMenuItem::separator(),
        &settings,
        &autostart,
        &info_sub,
        &PredefinedMenuItem::separator(),
        &quit,
    ]);
    (menu, Items { conn, status, enabled, waiting, done, min_sub, mins, autostart, info })
}

pub fn now_text() -> String {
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

fn on_off(b: bool) -> &'static str {
    if b { "ON" } else { "OFF" }
}

impl App {
    /// Returns true if the settings window should be opened.
    fn handle(&mut self, ev: UiEvent) -> bool {
        match ev {
            UiEvent::Hook(m) => self.on_hook(m),
            UiEvent::Mqtt(n) => self.on_mqtt(n),
            UiEvent::Menu(id) => return self.on_menu(&id),
            UiEvent::Settings(s) => {
                // leaving the old topics: mark them offline first
                self.mqtt.publish(&self.ids.avail(), "offline", true);
                self.cfg.host = s.host;
                self.cfg.port = s.port;
                self.cfg.user = s.user;
                self.cfg.tls = s.tls;
                self.cfg.topic_base = s.topic_base;
                self.cfg.discovery = s.discovery;
                self.cfg.discovery_prefix = s.discovery_prefix;
                if let Some(pw) = s.password {
                    self.cfg.set_password(&pw);
                }
                config::save(&self.cfg);
                self.ids = Ids::new(&self.cfg);
                self.conn = Conn::Connecting;
                self.mqtt.start(&self.cfg, &self.ids);
                self.refresh_ui();
            }
        }
        false
    }

    fn on_menu(&mut self, id: &str) -> bool {
        match id {
            "enabled" => self.set_opt(mqtt::SW_NOTIFY, self.items.enabled.is_checked()),
            "waiting" => self.set_opt(mqtt::SW_WAITING, self.items.waiting.is_checked()),
            "done" => self.set_opt(mqtt::SW_DONE, self.items.done.is_checked()),
            "settings" => return true,
            "autostart" => {
                let want = self.items.autostart.is_checked();
                if let Err(e) = config::set_autostart(want) {
                    self.items.autostart.set_checked(!want);
                    message_box(&format!("{}: {e}", i18n::d_autostart_err()));
                }
            }
            "copy" => set_clipboard(&self.info_lines().join("\r\n")),
            "readme" => open_url(REPO_URL),
            "quit" => unsafe { PostQuitMessage(0) },
            _ => {
                if let Some(m) = id.strip_prefix("min:").and_then(|v| v.parse::<u32>().ok()) {
                    self.set_min(m);
                }
            }
        }
        false
    }

    /// Change a switch (from menu or HA), persist, update menu + HA.
    fn set_opt(&mut self, key: &str, on: bool) {
        match key {
            mqtt::SW_NOTIFY => self.cfg.enabled = on,
            mqtt::SW_WAITING => self.cfg.notify_waiting = on,
            mqtt::SW_DONE => self.cfg.notify_done = on,
            _ => return,
        }
        config::save(&self.cfg);
        self.mqtt.publish(&self.ids.t(key), on_off(on), true);
        self.refresh_ui();
    }

    fn set_min(&mut self, m: u32) {
        self.cfg.done_min = m.min(240);
        config::save(&self.cfg);
        self.mqtt.publish(&self.ids.t(mqtt::NUMBER_KEY), &self.cfg.done_min.to_string(), true);
        self.refresh_ui();
    }

    fn on_mqtt(&mut self, n: Note) {
        match n {
            Note::Connected => {
                self.conn = Conn::Connected;
                let ids = &self.ids;
                self.mqtt.publish(&ids.avail(), "online", true);
                if self.cfg.discovery {
                    for (t, p) in mqtt::discovery(ids) {
                        self.mqtt.publish(&t, &p, true);
                    }
                } else {
                    // remove entities that an earlier run may have announced
                    for t in mqtt::discovery_removal(ids) {
                        self.mqtt.publish(&t, "", true);
                    }
                }
                if !self.cfg.legacy_cleaned {
                    // predecessor "claude-melder" 0.1.0: remove its HA device once
                    for t in mqtt::legacy_topics(ids) {
                        self.mqtt.publish(&t, "", true);
                    }
                    self.cfg.legacy_cleaned = true;
                    config::save(&self.cfg);
                }
                self.mqtt.subscribe(&ids.t("+/set"));
                self.publish_all_state();
            }
            Note::Disconnected(e) => self.conn = Conn::Error(e),
            Note::Command { topic, payload } => {
                let Some(rest) = topic.strip_prefix(&format!("{}/", self.ids.base)) else { return };
                let Some(key) = rest.strip_suffix("/set") else { return };
                let p = payload.trim();
                if key == mqtt::NUMBER_KEY {
                    if let Ok(v) = p.parse::<f64>() {
                        if v.is_finite() {
                            self.set_min(v.round().clamp(0.0, 240.0) as u32);
                        }
                    }
                } else if mqtt::SWITCHES.contains(&key) {
                    match p.to_ascii_uppercase().as_str() {
                        "ON" | "1" | "TRUE" => self.set_opt(key, true),
                        "OFF" | "0" | "FALSE" => self.set_opt(key, false),
                        _ => {}
                    }
                }
            }
        }
        self.refresh_ui();
    }

    fn publish_all_state(&self) {
        let ids = &self.ids;
        self.mqtt.publish(&ids.t(mqtt::SW_NOTIFY), on_off(self.cfg.enabled), true);
        self.mqtt.publish(&ids.t(mqtt::SW_WAITING), on_off(self.cfg.notify_waiting), true);
        self.mqtt.publish(&ids.t(mqtt::SW_DONE), on_off(self.cfg.notify_done), true);
        self.mqtt.publish(&ids.t(mqtt::NUMBER_KEY), &self.cfg.done_min.to_string(), true);
        self.publish_status();
        let last = if self.last_msg.is_empty() { i18n::s_none_yet() } else { &self.last_msg };
        self.mqtt.publish(&ids.t("last_message"), last, true);
    }

    /// Attributes of status and event. `title`/`message` are ready-made,
    /// translated texts for a push notification.
    fn attrs(&self) -> serde_json::Value {
        let word = i18n::status_word(&self.status);
        let icon = match self.status.as_str() {
            "done" => "✅ ",
            "waiting" => "⏳ ",
            _ => "",
        };
        let title = if self.project.is_empty() {
            format!("{icon}Claude: {word}")
        } else {
            format!("{icon}{}: {word}", self.project)
        };
        let message = if !self.text.is_empty() {
            self.text.clone()
        } else {
            match self.status.as_str() {
                "waiting" => i18n::s_default_waiting().into(),
                "done" => i18n::s_default_done().into(),
                _ => String::new(),
            }
        };
        json!({
            "project": self.project,
            "text": self.text,
            "session": self.session,
            "time": self.time,
            "duration_min": self.duration_min,
            "title": title,
            "message": message,
        })
    }

    fn publish_status(&self) {
        self.mqtt.publish(&self.ids.t("status"), &self.status, true);
        self.mqtt.publish(&self.ids.t("status/attributes"), &self.attrs().to_string(), true);
    }

    fn on_hook(&mut self, m: HookMsg) {
        let sid = m.session_id.clone();
        let project = if m.cwd.is_empty() { "?".to_string() } else { text::project_name(&m.cwd) };
        let short_sid: String = sid.chars().take(8).collect();
        match m.ev.as_str() {
            "prompt" => {
                self.starts.insert(sid.clone(), Instant::now());
                self.set_status("working", &project, "", &short_sid, None);
            }
            "notification" => {
                // "waiting for your input" after an already reported finish: no 2nd message
                if m.notification_type == "idle_prompt" && self.last_ev.get(&sid).map(|s| s.as_str()) == Some("done") {
                    return;
                }
                let txt = text::clean_message(&m.message);
                let dur = self.starts.get(&sid).map(|s| s.elapsed().as_secs() / 60);
                self.set_status("waiting", &project, &txt, &short_sid, dur);
                if self.cfg.enabled && self.cfg.notify_waiting {
                    self.fire("waiting");
                }
            }
            "stop" => {
                let txt = text::first_sentence(&m.last_assistant_message);
                let secs = self.starts.remove(&sid).map(|s| s.elapsed().as_secs());
                self.set_status("done", &project, &txt, &short_sid, secs.map(|s| s / 60));
                // unknown duration (program started mid-task) counts as long enough
                let long_enough = secs.is_none_or(|s| s >= self.cfg.done_min as u64 * 60);
                if self.cfg.enabled && self.cfg.notify_done && long_enough {
                    self.fire("done");
                }
            }
            _ => return,
        }
        self.last_ev.insert(sid, self.status.clone());
        if self.last_ev.len() > 200 {
            self.last_ev.clear();
        }
        self.refresh_ui();
    }

    fn set_status(&mut self, status: &str, project: &str, txt: &str, sid: &str, dur: Option<u64>) {
        self.status = status.into();
        self.project = project.into();
        self.text = txt.into();
        self.session = sid.into();
        self.time = now_text();
        self.duration_min = dur;
        self.publish_status();
        if status != "working" {
            let word = i18n::status_word(status);
            self.last_msg = if txt.is_empty() {
                format!("{project}: {word}")
            } else {
                text::shorten(&format!("{project}: {word} – {txt}"), 250)
            };
            self.mqtt.publish(&self.ids.t("last_message"), &self.last_msg, true);
        }
    }

    fn fire(&self, kind: &str) {
        let mut v = self.attrs();
        v["event_type"] = json!(kind);
        self.mqtt.publish(&self.ids.t("event"), &v.to_string(), false);
    }

    fn conn_text(&self) -> String {
        match &self.conn {
            Conn::Connected => format!("{} {}:{}", i18n::c_connected(), self.cfg.host, self.cfg.port),
            Conn::Connecting => format!("{} {}:{} …", i18n::c_connecting(), self.cfg.host, self.cfg.port),
            Conn::Error(e) => format!("{}: {e}", i18n::c_not_connected()),
        }
    }

    fn info_lines(&self) -> Vec<String> {
        let b = &self.ids.base;
        let disc = if self.cfg.discovery {
            format!("HA Discovery: {} ({})", if i18n::is_de() { "an" } else { "on" }, self.ids.discovery_prefix)
        } else {
            format!("HA Discovery: {}", if i18n::is_de() { "aus" } else { "off" })
        };
        vec![
            format!("{APP_NAME} {}", env!("CARGO_PKG_VERSION")),
            format!("Topics: {b}/#"),
            format!("Event: {b}/event  (waiting | done)"),
            format!("Status: {b}/status  (+ /attributes)"),
            format!("Set: {b}/{{{}}}/set", [mqtt::SW_NOTIFY, mqtt::SW_WAITING, mqtt::SW_DONE, mqtt::NUMBER_KEY].join("|")),
            disc,
        ]
    }

    fn refresh_ui(&mut self) {
        let look = match (&self.conn, self.cfg.enabled) {
            (Conn::Connected, true) => Look::On,
            (Conn::Connected, false) => Look::Off,
            _ => Look::Error,
        };
        if self.look != Some(look) {
            let _ = self.tray.set_icon(Some(icons::icon(look)));
            self.look = Some(look);
        }
        let conn = self.conn_text();
        self.items.conn.set_text(text::shorten(&conn, 60));
        let word = i18n::status_word(&self.status);
        let st = if self.project.is_empty() {
            format!("{}: {word}", i18n::s_status())
        } else {
            format!("{}: {word} ({})", i18n::s_status(), self.project)
        };
        self.items.status.set_text(text::shorten(&st, 60));
        self.items.enabled.set_checked(self.cfg.enabled);
        self.items.waiting.set_checked(self.cfg.notify_waiting);
        self.items.done.set_checked(self.cfg.notify_done);
        self.items.min_sub.set_text(i18n::min_label(self.cfg.done_min));
        for (m, it) in &self.items.mins {
            it.set_checked(*m == self.cfg.done_min);
        }
        self.items.autostart.set_checked(config::autostart_enabled());
        for (it, line) in self.items.info.iter().zip(self.info_lines()) {
            it.set_text(line);
        }
        let notif = if self.cfg.enabled { i18n::s_notif_on() } else { i18n::s_notif_off() };
        let tip = format!("{APP_NAME} – {notif}\n{conn}\n{st}");
        let _ = self.tray.set_tooltip(Some(text::shorten(&tip, 120)));
        settings::set_info(&conn);
    }
}

fn message_box(t: &str) {
    unsafe { MessageBoxW(std::ptr::null_mut(), wide(t).as_ptr(), wide(APP_NAME).as_ptr(), MB_ICONWARNING) };
}

fn open_url(url: &str) {
    unsafe {
        windows_sys::Win32::UI::Shell::ShellExecuteW(
            std::ptr::null_mut(),
            wide("open").as_ptr(),
            wide(url).as_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            SW_SHOWNORMAL,
        );
    }
}

fn set_clipboard(text: &str) {
    use windows_sys::Win32::System::DataExchange::*;
    use windows_sys::Win32::System::Memory::*;
    const CF_UNICODETEXT: u32 = 13;
    let data = wide(text);
    unsafe {
        if OpenClipboard(MSG_HWND.load(Ordering::SeqCst) as HWND) == 0 {
            return;
        }
        EmptyClipboard();
        let bytes = data.len() * 2;
        let hmem = GlobalAlloc(GMEM_MOVEABLE, bytes);
        if !hmem.is_null() {
            let p = GlobalLock(hmem) as *mut u16;
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
                GlobalUnlock(hmem);
                if SetClipboardData(CF_UNICODETEXT, hmem as HANDLE).is_null() {
                    GlobalFree(hmem);
                }
            }
        }
        CloseClipboard();
    }
}
