//! UI language: German if the Windows UI language is German, else English.
//! MQTT payload values stay English (stable for automations); only texts
//! meant for humans (menu, dialog, entity names, title/message) are translated.

use std::sync::OnceLock;

static DE: OnceLock<bool> = OnceLock::new();

pub fn is_de() -> bool {
    *DE.get_or_init(|| {
        if let Ok(l) = std::env::var("CLAUDE_NOTIFY_LANG") {
            return l.to_ascii_lowercase().starts_with("de");
        }
        crate::platform::ui_is_german()
    })
}

macro_rules! tr {
    ($($name:ident = $de:expr, $en:expr;)*) => {
        $(pub fn $name() -> &'static str { if is_de() { $de } else { $en } })*
    };
}

tr! {
    // menu
    m_notifications = "Benachrichtigungen", "Notifications";
    m_events = "Ereignisse", "Events";
    m_ev_waiting = "wartet auf Eingabe", "waiting for input";
    m_ev_done = "fertig", "done";
    m_immediately = "sofort", "immediately";
    m_settings = "Einstellungen …", "Settings …";
    m_autostart_win = "Mit Windows starten", "Start with Windows";
    m_autostart_unix = "Beim Anmelden starten", "Start at login";
    m_info = "Info / Topics", "Info / topics";
    m_quit = "Beenden", "Quit";
    m_copy_topics = "Topics in Zwischenablage kopieren", "Copy topics to clipboard";
    m_readme = "Anleitung (GitHub) öffnen", "Open manual (GitHub)";
    m_copy_automation = "HA-Automatisierung kopieren (Vorlage)", "Copy HA automation (template)";
    m_test = "Testmeldung senden", "Send test notification";
    m_test_waiting = "„wartet“", "\"waiting\"";
    m_test_done = "„fertig“", "\"done\"";
    m_edit_config = "Einstellungsdatei öffnen …", "Open settings file …";
    // connection
    c_connecting = "Verbinde mit", "Connecting to";
    c_connected = "Verbunden mit", "Connected to";
    c_not_connected = "Nicht verbunden", "Not connected";
    c_no_broker = "kein Broker eingestellt", "no broker configured";
    c_no_login = "Zugangsdaten fehlen (Einstellungen …)", "login missing (Settings …)";
    c_bad_login = "Benutzer/Passwort abgelehnt", "user/password rejected";
    c_timeout = "Zeitüberschreitung", "timeout";
    c_network = "Netzwerk", "network";
    c_refused = "Broker lehnt ab", "broker refused";
    c_enter_login = "Bitte MQTT-Zugangsdaten eintragen.", "Please enter your MQTT login.";
    // status words (human)
    s_status = "Status", "Status";
    s_idle = "inaktiv", "idle";
    s_working = "arbeitet", "working";
    s_waiting = "wartet", "waiting";
    s_done = "fertig", "done";
    s_none_yet = "(noch keine)", "(none yet)";
    s_default_waiting = "Claude wartet auf dich.", "Claude is waiting for you.";
    s_default_done = "Claude ist fertig.", "Claude is done.";
    s_notif_on = "Meldungen ein", "notifications on";
    s_notif_off = "Meldungen AUS", "notifications OFF";
    // settings dialog
    d_title = "Claude Notify MQTT – Einstellungen", "Claude Notify MQTT – Settings";
    d_broker = "Broker (Host/IP)", "Broker (host/IP)";
    d_port = "Port", "Port";
    d_user = "Benutzer", "User";
    d_password = "Passwort", "Password";
    d_pw_saved = "gespeichert – leer lassen = unverändert", "saved – leave empty to keep";
    d_tls = "TLS verwenden (meist Port 8883)", "Use TLS (usually port 8883)";
    d_topic = "Topic-Basis", "Topic base";
    d_discovery = "Home Assistant Discovery", "Home Assistant discovery";
    d_disc_prefix = "Discovery-Präfix", "Discovery prefix";
    d_direct = "Auch ohne Taskleisten-Programm senden", "Also send when the tray program is not running";
    d_save = "Speichern", "Save";
    d_cancel = "Abbrechen", "Cancel";
    d_bad_port = "Bitte einen gültigen Port eingeben (z. B. 1883).", "Please enter a valid port (e.g. 1883).";
    d_bad_topic = "Topic-Basis und Präfix dürfen nicht leer sein und kein + oder # enthalten.", "Topic base and prefix must not be empty or contain + or #.";
    d_autostart_err = "Autostart konnte nicht geändert werden", "Could not change autostart";
    // HA entity names
    e_status = "Status", "Status";
    e_last = "Letzte Meldung", "Last message";
    e_event = "Ereignis", "Event";
    e_sw_notify = "Benachrichtigungen", "Notifications";
    e_sw_waiting = "Meldung bei wartet", "Notify when waiting";
    e_sw_done = "Meldung bei fertig", "Notify when done";
    e_min = "fertig ab Minuten", "Done after minutes";
}

pub fn min_label(m: u32) -> String {
    match (is_de(), m) {
        (true, 0) => "„fertig“ sofort melden".into(),
        (true, m) => format!("„fertig“ erst ab {m} min Arbeit"),
        (false, 0) => "Report \"done\" immediately".into(),
        (false, m) => format!("Report \"done\" after {m} min of work"),
    }
}

/// Human word for a status/event value.
pub fn status_word(v: &str) -> &'static str {
    match v {
        "working" => s_working(),
        "waiting" => s_waiting(),
        "done" => s_done(),
        _ => s_idle(),
    }
}
