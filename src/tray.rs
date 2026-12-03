//! Tray program logic shared by Windows, macOS and Linux: menu, state,
//! reactions to hook events, MQTT notes and menu clicks. The platform loops
//! (tray_win.rs / tray_unix.rs) only deliver `UiEvent`s and act on `Action`s.

use crate::config::{self, Config};
use crate::core::{self, Core, Out};
use crate::i18n;
use crate::icons::{self, Look};
use crate::ipc::HookMsg;
use crate::mqtt::{self, Ids, Mqtt, Note};
use crate::platform;
use crate::text;
use tray_icon::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{TrayIcon, TrayIconBuilder};

pub const REPO_URL: &str = "https://github.com/SkaFUU/claude-notify-mqtt";
const MIN_CHOICES: [u32; 8] = [0, 1, 2, 5, 10, 15, 30, 60];

/// Connection settings edited in a settings window.
pub struct ConnSettings {
    pub host: String,
    pub port: u16,
    pub user: String,
    /// None = unchanged
    pub password: Option<String>,
    pub tls: bool,
    pub topic_base: String,
    pub discovery: bool,
    pub discovery_prefix: String,
    pub direct: bool,
}

pub enum UiEvent {
    Hook(HookMsg),
    Mqtt(Note),
    Menu(String),
    /// from the Windows settings window
    Settings(ConnSettings),
    /// the settings file was changed outside (macOS/Linux editor)
    Reload,
}

/// Polls the settings file; changes made outside (editor, `config set`) are applied.
pub fn watch_config(post: impl Fn(UiEvent) + Send + 'static) {
    let mtime = || std::fs::metadata(config::path()).and_then(|m| m.modified()).ok();
    std::thread::spawn(move || {
        let mut last = mtime();
        loop {
            std::thread::sleep(std::time::Duration::from_secs(2));
            let now = mtime();
            if now != last {
                last = now;
                post(UiEvent::Reload);
            }
        }
    });
}

pub enum Action {
    None,
    OpenSettings,
    Quit,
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

pub struct App {
    pub cfg: Config,
    ids: Ids,
    mqtt: Mqtt,
    tray: TrayIcon,
    pub menu: Menu,
    items: Items,
    conn: Conn,
    look: Option<Look>,
    core: Core,
}

impl App {
    /// `post` delivers MQTT notes back to the UI thread.
    pub fn new(post: impl Fn(UiEvent) + Send + Sync + 'static) -> App {
        let cfg = config::load();
        let ids = Ids::new(&cfg);
        let (menu, items) = build_menu(&cfg);
        let tray = TrayIconBuilder::new()
            .with_menu(Box::new(menu.clone()))
            .with_menu_on_left_click(true)
            .with_tooltip(crate::APP_NAME)
            .with_icon(icons::icon(Look::Error))
            .build()
            .expect("tray icon");
        let mqtt = Mqtt::new(move |n| post(UiEvent::Mqtt(n)));
        let mut app = App { cfg, ids, mqtt, tray, menu, items, conn: Conn::Connecting, look: None, core: Core::new() };
        app.mqtt.start(&app.cfg, &app.ids);
        app.refresh_ui();
        app
    }

    pub fn shutdown(&mut self) {
        self.mqtt.shutdown(&self.ids);
    }

    pub fn needs_login(&self) -> bool {
        self.cfg.user.trim().is_empty()
    }

    fn send(&self, outs: &[Out]) {
        for o in outs {
            self.mqtt.publish(&o.topic, &o.payload, o.retain);
        }
    }

    pub fn handle(&mut self, ev: UiEvent) -> Action {
        match ev {
            UiEvent::Hook(m) => {
                if m.ev == "quit" {
                    return Action::Quit;
                }
                let outs = self.core.on_hook(&m, &self.cfg, &self.ids);
                self.send(&outs);
            }
            UiEvent::Mqtt(n) => self.on_mqtt(n),
            UiEvent::Menu(id) => return self.on_menu(&id),
            UiEvent::Settings(s) => {
                let mut c = self.cfg.clone();
                c.host = s.host;
                c.port = s.port;
                c.user = s.user;
                c.tls = s.tls;
                c.topic_base = s.topic_base;
                c.discovery = s.discovery;
                c.discovery_prefix = s.discovery_prefix;
                c.direct = s.direct;
                if let Some(pw) = s.password {
                    c.set_password(&pw);
                }
                config::save(&c);
                self.apply_config(c);
            }
            UiEvent::Reload => {
                let c = config::load();
                if c != self.cfg {
                    self.apply_config(c);
                }
            }
        }
        self.refresh_ui();
        Action::None
    }

    /// New settings: reconnect only if connection-relevant fields changed.
    fn apply_config(&mut self, c: Config) {
        let reconnect = c.host != self.cfg.host
            || c.port != self.cfg.port
            || c.user != self.cfg.user
            || c.password() != self.cfg.password()
            || c.tls != self.cfg.tls
            || c.topic_base != self.cfg.topic_base
            || c.discovery != self.cfg.discovery
            || c.discovery_prefix != self.cfg.discovery_prefix
            || c.direct != self.cfg.direct;
        let switches_changed = c.enabled != self.cfg.enabled
            || c.notify_waiting != self.cfg.notify_waiting
            || c.notify_done != self.cfg.notify_done
            || c.done_min != self.cfg.done_min;
        if reconnect {
            // leaving the old topics: mark them offline first
            self.mqtt.publish(&self.ids.avail(), "offline", true);
            self.cfg = c;
            self.ids = Ids::new(&self.cfg);
            self.conn = Conn::Connecting;
            self.mqtt.start(&self.cfg, &self.ids);
        } else {
            self.cfg = c;
            if switches_changed {
                self.send(&self.core.state_msgs(&self.cfg, &self.ids));
            }
        }
    }

    fn on_menu(&mut self, id: &str) -> Action {
        match id {
            "enabled" => self.set_opt(mqtt::SW_NOTIFY, self.items.enabled.is_checked()),
            "waiting" => self.set_opt(mqtt::SW_WAITING, self.items.waiting.is_checked()),
            "done" => self.set_opt(mqtt::SW_DONE, self.items.done.is_checked()),
            "settings" => return Action::OpenSettings,
            "autostart" => {
                let want = self.items.autostart.is_checked();
                if let Err(e) = platform::set_autostart(want) {
                    self.items.autostart.set_checked(!want);
                    platform::message_box(&format!("{}: {e}", i18n::d_autostart_err()));
                }
            }
            "copy" => {
                platform::set_clipboard(&self.info_lines().join("\n"));
            }
            "automation" => {
                platform::set_clipboard(&core::automation_yaml(&self.ids));
            }
            "test:waiting" | "test:done" => {
                let m = HookMsg { ev: format!("test-{}", &id[5..]), ..Default::default() };
                let outs = self.core.on_hook(&m, &self.cfg, &self.ids);
                self.send(&outs);
            }
            "readme" => platform::open_url(REPO_URL),
            "quit" => return Action::Quit,
            _ => {
                if let Some(m) = id.strip_prefix("min:").and_then(|v| v.parse::<u32>().ok()) {
                    self.cfg.done_min = m.min(240);
                    config::save(&self.cfg);
                    self.send(&[core::number_msg(&self.cfg, &self.ids)]);
                }
            }
        }
        self.refresh_ui();
        Action::None
    }

    /// Change a switch from the menu, persist, update HA.
    fn set_opt(&mut self, key: &str, on: bool) {
        match key {
            mqtt::SW_NOTIFY => self.cfg.enabled = on,
            mqtt::SW_WAITING => self.cfg.notify_waiting = on,
            mqtt::SW_DONE => self.cfg.notify_done = on,
            _ => return,
        }
        config::save(&self.cfg);
        self.send(&[core::switch_msg(&self.cfg, &self.ids, key)]);
    }

    fn on_mqtt(&mut self, n: Note) {
        match n {
            Note::Connected => {
                self.conn = Conn::Connected;
                let legacy = !self.cfg.legacy_cleaned;
                let outs = self.core.connect_msgs(&self.cfg, &self.ids, legacy);
                self.send(&outs);
                if legacy {
                    self.cfg.legacy_cleaned = true;
                    config::save(&self.cfg);
                }
                self.mqtt.subscribe(&self.ids.t("+/set"));
            }
            Note::Disconnected(e) => self.conn = Conn::Error(e),
            Note::Command { topic, payload } => {
                if let Some(outs) = core::apply_command(&mut self.cfg, &self.ids, &topic, &payload) {
                    config::save(&self.cfg);
                    self.send(&outs);
                }
            }
        }
    }

    pub fn conn_text(&self) -> String {
        match &self.conn {
            Conn::Connected => format!("{} {}:{}", i18n::c_connected(), self.cfg.host, self.cfg.port),
            Conn::Connecting => format!("{} {}:{} …", i18n::c_connecting(), self.cfg.host, self.cfg.port),
            Conn::Error(e) => format!("{}: {e}", i18n::c_not_connected()),
        }
    }

    fn info_lines(&self) -> Vec<String> {
        let b = &self.ids.base;
        let de = i18n::is_de();
        let disc = if self.cfg.discovery {
            format!("HA Discovery: {} ({})", if de { "an" } else { "on" }, self.ids.discovery_prefix)
        } else {
            format!("HA Discovery: {}", if de { "aus" } else { "off" })
        };
        vec![
            format!("{} {}", crate::APP_NAME, env!("CARGO_PKG_VERSION")),
            format!("Topics: {b}/#"),
            format!("Event: {b}/event  (waiting | done)"),
            format!("Status: {b}/status  (+ /attributes)"),
            format!("Set: {b}/{{{}}}/set", [mqtt::SW_NOTIFY, mqtt::SW_WAITING, mqtt::SW_DONE, mqtt::NUMBER_KEY].join("|")),
            disc,
        ]
    }

    pub fn refresh_ui(&mut self) {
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
        let word = i18n::status_word(&self.core.status);
        let name = self.core.name();
        let st = if name.is_empty() {
            format!("{}: {word}", i18n::s_status())
        } else {
            format!("{}: {word} ({name})", i18n::s_status())
        };
        self.items.status.set_text(text::shorten(&st, 60));
        self.items.enabled.set_checked(self.cfg.enabled);
        self.items.waiting.set_checked(self.cfg.notify_waiting);
        self.items.done.set_checked(self.cfg.notify_done);
        self.items.min_sub.set_text(i18n::min_label(self.cfg.done_min));
        for (m, it) in &self.items.mins {
            it.set_checked(*m == self.cfg.done_min);
        }
        self.items.autostart.set_checked(platform::autostart_enabled());
        for (it, line) in self.items.info.iter().zip(self.info_lines()) {
            it.set_text(line);
        }
        let notif = if self.cfg.enabled { i18n::s_notif_on() } else { i18n::s_notif_off() };
        let tip = format!("{} – {notif}\n{conn}\n{st}", crate::APP_NAME);
        let _ = self.tray.set_tooltip(Some(text::shorten(&tip, 120)));
        #[cfg(windows)]
        crate::settings::set_info(&conn);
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
    let test_sub = Submenu::new(i18n::m_test(), true);
    let _ = test_sub.append_items(&[
        &MenuItem::with_id("test:waiting", i18n::m_test_waiting(), true, None),
        &MenuItem::with_id("test:done", i18n::m_test_done(), true, None),
    ]);
    let settings_label = if cfg!(windows) { i18n::m_settings() } else { i18n::m_edit_config() };
    let settings = MenuItem::with_id("settings", settings_label, true, None);
    let autostart_label = if cfg!(windows) { i18n::m_autostart_win() } else { i18n::m_autostart_unix() };
    let autostart = CheckMenuItem::with_id("autostart", autostart_label, true, platform::autostart_enabled(), None);
    let info_sub = Submenu::new(i18n::m_info(), true);
    let info: Vec<MenuItem> = (0..6).map(|i| MenuItem::with_id(format!("info:{i}"), "…", false, None)).collect();
    for i in &info {
        let _ = info_sub.append(i);
    }
    let _ = info_sub.append_items(&[
        &PredefinedMenuItem::separator(),
        &MenuItem::with_id("automation", i18n::m_copy_automation(), true, None),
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
        &test_sub,
        &PredefinedMenuItem::separator(),
        &settings,
        &autostart,
        &info_sub,
        &PredefinedMenuItem::separator(),
        &quit,
    ]);
    (menu, Items { conn, status, enabled, waiting, done, min_sub, mins, autostart, info })
}
