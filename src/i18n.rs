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
    m_sessions = "Sessions", "Sessions";
    m_sess_none = "(noch keine Session gesehen)", "(no session seen yet)";
    m_sess_hint = "Haken = Meldungen von dieser Session", "checked = notifications from this session";
    m_sess_all = "Alle wieder melden", "Notify all again";
    m_updates = "Updates", "Updates";
    m_upd_check = "Jetzt nach Updates suchen", "Check for updates now";
    m_upd_notes = "Neuerungen anzeigen (GitHub)", "What's new (GitHub)";
    m_upd_auto_check = "Automatisch nach Updates suchen", "Check for updates automatically";
    m_upd_auto = "Updates automatisch installieren", "Install updates automatically";
    m_upd_installing = "Update wird installiert …", "Installing update …";
    u_failed = "Update fehlgeschlagen", "Update failed";
    u_check_failed = "Update-Suche fehlgeschlagen", "Update check failed";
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
    e_update = "Programm", "Program";
    e_sw_away = "Abwesend (Antworten am Handy)", "Away (answer on the phone)";
    // questions (AskUserQuestion) and "continue?" after a finished turn
    q_title = "Frage", "Question";
    q_reply = "Antworten …", "Reply …";
    q_reply_hint = "Nummer(n) oder eigene Antwort", "Number(s) or your own answer";
    c_title = "fertig – weiter?", "done – continue?";
    c_continue = "Weiter", "Continue";
    c_stop = "Fertig", "Done";
    c_reply = "Anweisung …", "Instruction …";
    c_reply_hint = "Was soll Claude als Nächstes tun?", "What should Claude do next?";
    c_reason_continue = "Antwort vom Handy: Mach mit dem nächsten sinnvollen Schritt weiter, den du vorgeschlagen hast.", "Answer from the phone: continue with the next sensible step you suggested.";
    c_reason_prefix = "Antwort vom Handy: ", "Answer from the phone: ";
    // answering from the phone
    r_title = "Freigabe?", "permission?";
    r_allow = "Erlauben", "Allow";
    r_deny = "Ablehnen", "Deny";
    r_denied_msg = "Am Handy abgelehnt (Claude Notify MQTT).", "Denied on the phone (Claude Notify MQTT).";
    m_remote = "Vom Handy antworten", "Answer from the phone";
    m_remote_on = "Einschalten (Fragen ans Handy, wenn abwesend)", "Switch on (questions to the phone while away)";
    m_remote_away = "Abwesend", "Away";
    m_remote_details = "Befehl / Dateiname mitsenden", "Include command / file name";
    m_remote_idle_hdr = "Automatisch abwesend nach:", "Away automatically after:";
    m_remote_idle_off = "nie", "never";
    m_remote_automation = "HA-Automatisierung für Antworten kopieren", "Copy HA automation for answers";
    m_remote_info = "Ein: Bei „Abwesend“ kommen Freigaben, Auswahlfragen und „fertig – weiter?“ aufs Handy. Claude wartet bis zu 5 min auf eine Antwort, danach erscheint der normale Dialog am PC.\n\nIn Home Assistant braucht es dafür die Automatisierung „für Antworten“ (Menü: Vom Handy antworten → HA-Automatisierung kopieren).\n\nDer Hook wurde in die Claude-Einstellungen eingetragen; er wirkt in neuen Claude-Sessions.", "On: while \"Away\", permission requests, choice questions and \"done – continue?\" go to the phone. Claude waits up to 5 min for an answer, then the normal dialog appears on the PC.\n\nHome Assistant needs the automation \"for answers\" (menu: Answer from the phone → Copy HA automation).\n\nThe hook was added to the Claude settings; it works in new Claude sessions.";
}

pub fn r_wants(tool: &str) -> String {
    if is_de() { format!("Claude möchte „{tool}“ verwenden.") } else { format!("Claude wants to use \"{tool}\".") }
}

pub fn sessions_label(muted: usize) -> String {
    match (is_de(), muted) {
        (_, 0) => m_sessions().into(),
        (true, n) => format!("Sessions ({n} stumm)"),
        (false, n) => format!("Sessions ({n} muted)"),
    }
}

pub fn upd_installed(cur: &str, latest: Option<&str>) -> String {
    match (is_de(), latest) {
        (true, None) => format!("Installiert: {cur} (aktuell)"),
        (true, Some(l)) => format!("Installiert: {cur} – neu: {l}"),
        (false, None) => format!("Installed: {cur} (up to date)"),
        (false, Some(l)) => format!("Installed: {cur} – new: {l}"),
    }
}

pub fn upd_menu(latest: Option<&str>) -> String {
    match (is_de(), latest) {
        (_, None) => m_updates().into(),
        (true, Some(l)) => format!("Update verfügbar: {l}"),
        (false, Some(l)) => format!("Update available: {l}"),
    }
}

pub fn upd_install(v: &str) -> String {
    if is_de() { format!("Update auf {v} installieren") } else { format!("Install update {v}") }
}

pub fn upd_none() -> &'static str {
    if is_de() { "Kein Update verfügbar" } else { "No update available" }
}

pub fn upd_up_to_date(v: &str) -> String {
    if is_de() { format!("Du hast die neueste Version ({v}).") } else { format!("You have the latest version ({v}).") }
}

pub fn upd_not_ready(v: &str) -> String {
    if is_de() {
        format!("Version {v} ist veröffentlicht, die Dateien werden noch gebaut – bitte in ein paar Minuten nochmal.")
    } else {
        format!("Version {v} is published, its files are still being built – please try again in a few minutes.")
    }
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
