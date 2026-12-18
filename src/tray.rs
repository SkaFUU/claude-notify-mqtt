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
use crate::update::{self, Release};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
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
    Update(UpdNote),
}

pub enum UpdNote {
    Checked { res: Result<Release, String>, manual: bool },
    Installed(Result<PathBuf, String>),
}

type Post = Arc<dyn Fn(UiEvent) + Send + Sync>;

/// Looks for updates 30 s after the start and then every 6 hours
/// (only if `update_check` is on).
fn update_timer(post: Post) {
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(30));
        loop {
            if config::load().update_check {
                post(UiEvent::Update(UpdNote::Checked { res: update::latest(), manual: false }));
            }
            std::thread::sleep(Duration::from_secs(6 * 3600));
        }
    });
}

/// Message box in its own thread: the UI thread must not block in a modal
/// loop while it holds the App (a nested event would find it borrowed).
fn show_box(text: String) {
    std::thread::spawn(move || platform::message_box(&text));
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
    /// a new version was installed: end and start it from this path
    Restart(PathBuf),
}

/// Starts the freshly installed program; it waits until this one has ended.
pub fn start_new_version(exe: &std::path::Path) {
    platform::spawn_detached_path(exe, &["--after-update"]);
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
    sess_sub: Submenu,
    /// (name, item) of the session list
    sess: Vec<(String, CheckMenuItem)>,
    /// what the session list currently shows: (name, muted)
    sess_key: Vec<(String, bool)>,
    upd_sub: Submenu,
    upd_info: MenuItem,
    upd_install: MenuItem,
    upd_auto_check: CheckMenuItem,
    upd_auto: CheckMenuItem,
    rem_on: CheckMenuItem,
    rem_away: CheckMenuItem,
    rem_details: CheckMenuItem,
    rem_idle: Vec<(u32, CheckMenuItem)>,
}

/// Choices for "away automatically after" (minutes, 0 = never).
const IDLE_CHOICES: [u32; 5] = [0, 5, 10, 30, 60];

/// Checks the input idle time every 5 s (automatic "away").
fn idle_timer(post: Post) {
    if platform::idle_secs().is_none() {
        return;
    }
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(5));
        post(UiEvent::Menu("tick:idle".into()));
    });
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
    post: Post,
    /// newer, installable release
    latest: Option<Release>,
    updating: bool,
    /// install automatically as soon as Claude is not working
    pending_auto: bool,
    /// "away" was set by the idle timer (and is cleared again on input)
    auto_away: bool,
    last_idle: u64,
}

impl App {
    /// `post` delivers events of other threads back to the UI thread.
    pub fn new(post: impl Fn(UiEvent) + Send + Sync + 'static) -> App {
        let post: Post = Arc::new(post);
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
        let p = post.clone();
        let mqtt = Mqtt::new(move |n| p(UiEvent::Mqtt(n)));
        let mut core = Core::new();
        // session list of the last run (names + times only)
        if let Some(r) = std::fs::read(recent_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()) {
            core.recent = r;
        }
        let mut app = App {
            cfg,
            ids,
            mqtt,
            tray,
            menu,
            items,
            conn: Conn::Connecting,
            look: None,
            core,
            post: post.clone(),
            latest: None,
            updating: false,
            pending_auto: false,
            auto_away: false,
            last_idle: 0,
        };
        app.mqtt.start(&app.cfg, &app.ids);
        app.refresh_ui();
        update::cleanup_old();
        // after an update: register hooks added by the new version
        if app.cfg.remote_answer {
            let _ = crate::hooks_install::ensure();
        }
        idle_timer(post.clone());
        update_timer(post);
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
                self.maybe_auto_install();
            }
            UiEvent::Update(n) => {
                let a = self.on_update(n);
                self.refresh_ui();
                return a;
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
            || c.done_min != self.cfg.done_min
            || c.away != self.cfg.away;
        let remote_changed = c.remote_answer != self.cfg.remote_answer;
        if reconnect {
            // leaving the old topics: mark them offline first
            self.mqtt.publish(&self.ids.avail(), "offline", true);
            self.cfg = c;
            self.ids = Ids::new(&self.cfg);
            self.conn = Conn::Connecting;
            self.mqtt.start(&self.cfg, &self.ids);
        } else {
            self.cfg = c;
            if remote_changed {
                // away switch appears in / disappears from HA
                self.send(&self.core.connect_msgs(&self.cfg, &self.ids, false, true));
            } else if switches_changed {
                self.send(&self.core.state_msgs(&self.cfg, &self.ids));
            }
        }
    }

    fn set_away(&mut self, on: bool) {
        self.cfg.away = on && self.cfg.remote_answer;
        config::save(&self.cfg);
        self.send(&[core::switch_msg(&self.cfg, &self.ids, mqtt::SW_AWAY)]);
    }

    /// Automatic "away": on after N minutes without input, off again at the
    /// next input (only if it was switched on automatically).
    fn idle_tick(&mut self) {
        if !self.cfg.remote_answer || self.cfg.away_idle_min == 0 {
            self.auto_away = false;
            return;
        }
        let Some(idle) = platform::idle_secs() else { return };
        let thr = self.cfg.away_idle_min as u64 * 60;
        if !self.cfg.away && idle >= thr && self.last_idle < thr {
            self.auto_away = true;
            self.set_away(true);
        } else if self.cfg.away && self.auto_away && idle < 10 {
            self.auto_away = false;
            self.set_away(false);
        }
        self.last_idle = idle;
    }

    fn set_remote(&mut self, on: bool) {
        if on {
            if let Err(e) = crate::hooks_install::ensure() {
                show_box(format!("Claude settings.json: {e}"));
                return;
            }
            show_box(i18n::m_remote_info().into());
        }
        let mut c = self.cfg.clone();
        c.remote_answer = on;
        if !on {
            c.away = false;
            self.auto_away = false;
        }
        config::save(&c);
        self.apply_config(c);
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
                    show_box(format!("{}: {e}", i18n::d_autostart_err()));
                }
            }
            "sess:all" => {
                self.cfg.muted_sessions.clear();
                config::save(&self.cfg);
            }
            "upd:check" => {
                let post = self.post.clone();
                std::thread::spawn(move || {
                    post(UiEvent::Update(UpdNote::Checked { res: update::latest(), manual: true }));
                });
            }
            "upd:install" => self.start_install(),
            "tick:idle" => {
                let before = self.cfg.away;
                self.idle_tick();
                if before == self.cfg.away {
                    return Action::None; // nothing changed: no menu refresh every 5 s
                }
            }
            "rem:on" => self.set_remote(self.items.rem_on.is_checked()),
            "rem:away" => {
                self.auto_away = false;
                self.set_away(self.items.rem_away.is_checked());
            }
            "rem:details" => {
                self.cfg.send_details = self.items.rem_details.is_checked();
                config::save(&self.cfg);
            }
            "rem:automation" => {
                platform::set_clipboard(&core::answer_automation_yaml(&self.ids));
            }
            "upd:notes" => {
                let url = match &self.latest {
                    Some(r) if !r.url.is_empty() => r.url.clone(),
                    _ => format!("{REPO_URL}/releases"),
                };
                platform::open_url(&url);
            }
            "upd:auto_check" => {
                self.cfg.update_check = self.items.upd_auto_check.is_checked();
                config::save(&self.cfg);
            }
            "upd:auto" => {
                self.cfg.auto_update = self.items.upd_auto.is_checked();
                config::save(&self.cfg);
                if self.cfg.auto_update && self.latest.is_some() {
                    self.pending_auto = true;
                    self.maybe_auto_install();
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
                if let Some(m) = id.strip_prefix("idle:").and_then(|v| v.parse::<u32>().ok()) {
                    self.cfg.away_idle_min = m;
                    config::save(&self.cfg);
                } else if let Some(m) = id.strip_prefix("min:").and_then(|v| v.parse::<u32>().ok()) {
                    self.cfg.done_min = m.min(240);
                    config::save(&self.cfg);
                    self.send(&[core::number_msg(&self.cfg, &self.ids)]);
                } else if let Some(i) = id.strip_prefix("sess:").and_then(|v| v.parse::<usize>().ok()) {
                    if let Some((name, it)) = self.items.sess.get(i) {
                        let name = name.clone();
                        let on = it.is_checked();
                        if self.cfg.set_muted(&name, !on) {
                            config::save(&self.cfg);
                        }
                    }
                }
            }
        }
        self.refresh_ui();
        Action::None
    }

    fn update_out(&self) -> Out {
        core::update_msg(&self.ids, self.latest.as_ref(), self.updating)
    }

    fn on_update(&mut self, n: UpdNote) -> Action {
        match n {
            UpdNote::Checked { res: Ok(r), manual } => {
                if r.is_newer() && r.installable() {
                    let v = r.version.clone();
                    self.latest = Some(r);
                    self.send(&[self.update_out()]);
                    if self.cfg.auto_update {
                        self.pending_auto = true;
                        self.maybe_auto_install();
                    } else if manual {
                        // ask in a thread; "yes" comes back as a menu click
                        let post = self.post.clone();
                        let q = format!("{}?", i18n::upd_install(&v));
                        std::thread::spawn(move || {
                            if platform::confirm(&q) {
                                post(UiEvent::Menu("upd:install".into()));
                            }
                        });
                    }
                } else {
                    if !r.is_newer() && self.latest.is_some() {
                        self.latest = None;
                        self.send(&[self.update_out()]);
                    }
                    if manual {
                        show_box(if r.is_newer() { i18n::upd_not_ready(&r.version) } else { i18n::upd_up_to_date(&update::current()) });
                    }
                }
            }
            UpdNote::Checked { res: Err(e), manual } => {
                if manual {
                    show_box(format!("{}: {e}", i18n::u_check_failed()));
                }
            }
            UpdNote::Installed(Ok(exe)) => return Action::Restart(exe),
            UpdNote::Installed(Err(e)) => {
                self.updating = false;
                self.send(&[self.update_out()]);
                show_box(format!("{}: {e}", i18n::u_failed()));
            }
        }
        Action::None
    }

    /// Automatic update, but never in the middle of Claude's work.
    fn maybe_auto_install(&mut self) {
        if self.pending_auto && self.cfg.auto_update && self.core.status != "working" {
            self.pending_auto = false;
            self.start_install();
        }
    }

    fn start_install(&mut self) {
        if self.updating {
            return;
        }
        let Some(r) = self.latest.clone() else { return };
        self.updating = true;
        self.send(&[self.update_out()]);
        let post = self.post.clone();
        std::thread::spawn(move || post(UiEvent::Update(UpdNote::Installed(update::install(&r)))));
        self.refresh_ui();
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
                let outs = self.core.connect_msgs(&self.cfg, &self.ids, legacy, true);
                self.send(&outs);
                self.send(&[self.update_out()]);
                if legacy {
                    self.cfg.legacy_cleaned = true;
                    config::save(&self.cfg);
                }
                self.mqtt.subscribe(&self.ids.t("+/set"));
            }
            Note::Disconnected(e) => self.conn = Conn::Error(e),
            Note::Command { topic, payload } => {
                if topic == self.ids.t(&format!("{}/set", mqtt::UPDATE_KEY)) {
                    // "install" from the HA update entity
                    if payload.trim().is_empty() {
                        return;
                    }
                    self.send(&[Out { topic, payload: String::new(), retain: true }]);
                    if payload.trim() == "install" {
                        self.start_install();
                    }
                    return;
                }
                if let Some(outs) = core::apply_command(&mut self.cfg, &self.ids, &topic, &payload) {
                    if topic == self.ids.t(&format!("{}/set", mqtt::SW_AWAY)) {
                        self.auto_away = false; // set by hand in HA
                    }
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
        self.refresh_sessions();
        let latest = self.latest.as_ref().map(|r| r.version.as_str());
        self.items.upd_sub.set_text(i18n::upd_menu(latest));
        self.items.upd_info.set_text(i18n::upd_installed(&update::current(), latest));
        match (latest, self.updating) {
            (_, true) => {
                self.items.upd_install.set_text(i18n::m_upd_installing());
                self.items.upd_install.set_enabled(false);
            }
            (Some(v), false) => {
                self.items.upd_install.set_text(i18n::upd_install(v));
                self.items.upd_install.set_enabled(true);
            }
            (None, false) => {
                self.items.upd_install.set_text(i18n::upd_none());
                self.items.upd_install.set_enabled(false);
            }
        }
        self.items.upd_auto_check.set_checked(self.cfg.update_check);
        self.items.upd_auto.set_checked(self.cfg.auto_update);
        let r = self.cfg.remote_answer;
        self.items.rem_on.set_checked(r);
        self.items.rem_away.set_checked(self.cfg.away);
        self.items.rem_away.set_enabled(r);
        self.items.rem_details.set_checked(self.cfg.send_details);
        self.items.rem_details.set_enabled(r);
        for (m, it) in &self.items.rem_idle {
            it.set_checked(*m == self.cfg.away_idle_min);
            it.set_enabled(r);
        }
        let notif = if self.cfg.enabled { i18n::s_notif_on() } else { i18n::s_notif_off() };
        let notif = if r && self.cfg.away { format!("{notif}, {}", i18n::m_remote_away()) } else { notif.to_string() };
        let tip = format!("{} – {notif}\n{conn}\n{st}", crate::APP_NAME);
        let _ = self.tray.set_tooltip(Some(text::shorten(&tip, 120)));
        #[cfg(windows)]
        crate::settings::set_info(&conn);
    }

    /// Session list: recently active sessions plus muted ones. Rebuilt only
    /// when names or muted states change.
    fn refresh_sessions(&mut self) {
        let mut names = self.core.recent_names();
        for m in &self.cfg.muted_sessions {
            if !names.contains(m) {
                names.push(m.clone());
            }
        }
        let key: Vec<(String, bool)> = names.iter().map(|n| (n.clone(), self.cfg.is_muted(n))).collect();
        self.items.sess_sub.set_text(i18n::sessions_label(self.cfg.muted_sessions.len()));
        if key == self.items.sess_key {
            return;
        }
        let sub = &self.items.sess_sub;
        for it in sub.items() {
            let _ = if let Some(x) = it.as_check_menuitem() {
                sub.remove(x)
            } else if let Some(x) = it.as_menuitem() {
                sub.remove(x)
            } else if let Some(x) = it.as_predefined_menuitem() {
                sub.remove(x)
            } else {
                Ok(())
            };
        }
        self.items.sess.clear();
        if key.is_empty() {
            let _ = sub.append(&MenuItem::with_id("sess:none", i18n::m_sess_none(), false, None));
        } else {
            let _ = sub.append(&MenuItem::with_id("sess:hint", i18n::m_sess_hint(), false, None));
            let _ = sub.append(&PredefinedMenuItem::separator());
            for (i, (name, muted)) in key.iter().enumerate() {
                let label = text::shorten(name, 50);
                // "&" would become a keyboard shortcut in Windows menus
                let label = if cfg!(windows) { label.replace('&', "&&") } else { label };
                let it = CheckMenuItem::with_id(format!("sess:{i}"), label, true, !muted, None);
                let _ = sub.append(&it);
                self.items.sess.push((name.clone(), it));
            }
            if key.iter().any(|(_, m)| *m) {
                let _ = sub.append(&PredefinedMenuItem::separator());
                let _ = sub.append(&MenuItem::with_id("sess:all", i18n::m_sess_all(), true, None));
            }
        }
        self.items.sess_key = key;
        if let Ok(b) = serde_json::to_vec(&self.core.recent) {
            let _ = std::fs::create_dir_all(config::dir());
            let _ = std::fs::write(recent_path(), b);
        }
    }
}

fn recent_path() -> PathBuf {
    config::dir().join("sessions.json")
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
    // filled by refresh_sessions
    let sess_sub = Submenu::new(i18n::m_sessions(), true);
    let upd_sub = Submenu::new(i18n::m_updates(), true);
    let upd_info = MenuItem::with_id("upd:info", "…", false, None);
    let upd_install = MenuItem::with_id("upd:install", i18n::upd_none(), false, None);
    let upd_auto_check = CheckMenuItem::with_id("upd:auto_check", i18n::m_upd_auto_check(), true, cfg.update_check, None);
    let upd_auto = CheckMenuItem::with_id("upd:auto", i18n::m_upd_auto(), true, cfg.auto_update, None);
    let _ = upd_sub.append_items(&[
        &upd_info,
        &upd_install,
        &MenuItem::with_id("upd:check", i18n::m_upd_check(), true, None),
        &MenuItem::with_id("upd:notes", i18n::m_upd_notes(), true, None),
        &PredefinedMenuItem::separator(),
        &upd_auto_check,
        &upd_auto,
    ]);
    let rem_sub = Submenu::new(i18n::m_remote(), true);
    let rem_on = CheckMenuItem::with_id("rem:on", i18n::m_remote_on(), true, cfg.remote_answer, None);
    let rem_away = CheckMenuItem::with_id("rem:away", i18n::m_remote_away(), cfg.remote_answer, cfg.away, None);
    let rem_details =
        CheckMenuItem::with_id("rem:details", i18n::m_remote_details(), cfg.remote_answer, cfg.send_details, None);
    let _ = rem_sub.append_items(&[&rem_on, &rem_away, &rem_details]);
    let mut rem_idle = Vec::new();
    if platform::idle_secs().is_some() {
        let _ = rem_sub.append_items(&[
            &PredefinedMenuItem::separator(),
            &MenuItem::with_id("rem:idle_hdr", i18n::m_remote_idle_hdr(), false, None),
        ]);
        for m in IDLE_CHOICES {
            let label = if m == 0 { i18n::m_remote_idle_off().to_string() } else { format!("{m} min") };
            let it = CheckMenuItem::with_id(format!("idle:{m}"), label, cfg.remote_answer, cfg.away_idle_min == m, None);
            let _ = rem_sub.append(&it);
            rem_idle.push((m, it));
        }
    }
    let _ = rem_sub.append_items(&[
        &PredefinedMenuItem::separator(),
        &MenuItem::with_id("rem:automation", i18n::m_remote_automation(), true, None),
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
        &sess_sub,
        &rem_sub,
        &test_sub,
        &PredefinedMenuItem::separator(),
        &settings,
        &autostart,
        &upd_sub,
        &info_sub,
        &PredefinedMenuItem::separator(),
        &quit,
    ]);
    let items = Items {
        conn,
        status,
        enabled,
        waiting,
        done,
        min_sub,
        mins,
        autostart,
        info,
        sess_sub,
        sess: Vec::new(),
        // differs from every real list -> first refresh builds the submenu
        sess_key: vec![(String::new(), true)],
        upd_sub,
        upd_info,
        upd_install,
        upd_auto_check,
        upd_auto,
        rem_on,
        rem_away,
        rem_details,
        rem_idle,
    };
    (menu, items)
}
