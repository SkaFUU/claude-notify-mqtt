# Claude Notify MQTT

Get a push notification on your phone when **Claude Code** is **done** or **waiting for your input**, sent through **MQTT** and **Home Assistant**.

Claude Notify MQTT is a small Windows tray program (a single ~1 MB `.exe`, no runtime needed). Claude Code hooks hand each event to the tray program, which publishes it to your MQTT broker. Home Assistant MQTT discovery then creates a device with sensors, an event entity and switches, so a one-step automation can send the push to your phone.

*Deutsche Kurzanleitung: [weiter unten](#deutsch).*

![Tray menu](docs/menu-en.png)

```
Claude Code ──hook──► claude-notify-mqtt.exe hook … ──named pipe──► tray program ──MQTT──► broker / Home Assistant ──► phone
```

## Features

- **Events**: `waiting` (permission prompt, question) and `done` (Claude finished its turn).
- **On/off from both sides**: toggle notifications, the event types and the minimum duration in the tray menu or in Home Assistant. Both sides stay in sync.
- **"Done" only after X minutes of work**, so quick answers don't buzz your phone. Default is 2 minutes.
- **Home Assistant discovery**, on by default and switchable. The device *Claude Code (&lt;PC&gt;)* appears automatically. It goes to *unavailable* when the program stops (last will).
- **Plain MQTT** works too. Turn discovery off and use the topics directly (Node-RED, ioBroker, openHAB, …).
- **Never blocks Claude.** The hook always exits with code 0 within ~0.9 s. If the tray program isn't running, it exits immediately.
- **Privacy**: only the project name (git repo or folder name) and the first sentence of Claude's last answer are sent. Markdown and code are stripped, paths are reduced to file names, and the text is cut at 120 characters. Your prompts, file contents and full paths are never sent. The password is stored encrypted with Windows DPAPI.
- English and German UI, following the Windows display language.

## Install

1. Download `claude-notify-mqtt.exe` from [Releases](https://github.com/SkaFUU/claude-notify-mqtt/releases). Put it somewhere permanent, e.g. `%LOCALAPPDATA%\Programs\claude-notify-mqtt\`.
2. Register the Claude Code hooks. Run in PowerShell from that folder:
   ```powershell
   Start-Process .\claude-notify-mqtt.exe -ArgumentList install-hooks -Wait -NoNewWindow -RedirectStandardOutput "$env:TEMP\hooks.txt"; Get-Content "$env:TEMP\hooks.txt"
   ```
   This adds `UserPromptSubmit`, `Notification` and `Stop` hooks to `%USERPROFILE%\.claude\settings.json`:
   - It makes a backup first.
   - It keeps all your existing settings and hooks.
   - It prints the file before and after the change.

   Hooks take effect in **new** Claude Code sessions. That applies to the terminal, the VS Code extension and the desktop app, as long as they run locally on this PC.
3. Start `claude-notify-mqtt.exe`. The settings window opens on first start. Enter your broker and MQTT login.
4. Optional: tick **Start with Windows** in the tray menu.

Building from source needs Rust. `.\install.ps1 -Hooks` builds the program, copies it to `%LOCALAPPDATA%\Programs\claude-notify-mqtt`, registers the hooks and starts it. To remove the hooks again, run `claude-notify-mqtt.exe uninstall-hooks` the same way as in step 2.

### Home Assistant side

You need the **Mosquitto broker** add-on and the **MQTT** integration. Discovery is on by default in Home Assistant. Create a Home Assistant user for MQTT (e.g. `claude`) and enter it in the settings.

![Settings](docs/settings-en.png)

| Setting | Default |
|---|---|
| Broker | `homeassistant.local`, port `1883` (TLS usually `8883`, certificate checked against the Windows store) |
| Topic base | `claude_notify_mqtt/<pc>` |
| Home Assistant discovery | on, prefix `homeassistant` |

The settings are stored in `%APPDATA%\claude-notify-mqtt\config.json`.

## Entities (discovery)

`<pc>` is your computer name in lower case, e.g. `mypc`.

| Entity | Content |
|---|---|
| `sensor.claude_code_<pc>_status` | `idle` / `working` / `waiting` / `done`. Attributes: `project`, `text`, `session`, `time`, `duration_min`, `title`, `message` |
| `sensor.claude_code_<pc>_last_message` | e.g. `my-project: waiting – Claude needs your permission to use Bash` |
| `event.claude_code_<pc>_event` | event types `waiting`, `done`, same attributes |
| `switch.claude_code_<pc>_notifications` | master on/off |
| `switch.claude_code_<pc>_notify_waiting` | report `waiting` |
| `switch.claude_code_<pc>_notify_done` | report `done` |
| `number.claude_code_<pc>_done_after_min` | minimum working minutes before `done` is reported (0–240) |

The **event** fires only when all of these are true:
- Notifications are on.
- The event type is enabled.
- For `done`, the minimum duration was reached.

The status sensor always updates.

Two special cases:
- If the program was started in the middle of a task, the duration is unknown. That counts as long enough.
- Claude's idle reminder ("waiting for your input" after 60 s) is not reported again after a `done`.

`title` and `message` are ready-made texts for the notification, translated to the UI language. Example: title `✅ my-project: done`, message `All tests pass.`

## Phone notification (automation)

*Settings → Automations → Create → ⋮ → Edit in YAML*. Paste the following and replace `mobile_app_my_phone` with your phone. Find the name under *Developer tools → Actions* by typing `notify.mobile_app`. Also replace `mypc` with your computer name.

```yaml
alias: Claude Code → phone
mode: queued
triggers:
  - trigger: state
    entity_id: event.claude_code_mypc_event
    not_from: [unavailable, unknown]
    not_to: [unavailable, unknown]
actions:
  - action: notify.mobile_app_my_phone
    data:
      title: "{{ trigger.to_state.attributes.title }}"
      message: "{{ trigger.to_state.attributes.message }}"
      data:
        tag: "claude-{{ trigger.to_state.attributes.project }}"
```

`tag` replaces an older notification of the same project. To react only to one type, add a condition on `trigger.to_state.attributes.event_type` (`waiting` or `done`).

## MQTT topics

The topic base defaults to `claude_notify_mqtt/<pc>`. The tray menu shows the active topics under *Info / topics* and can copy them to the clipboard.

![Info menu](docs/info-en.png)

| Topic | Payload | Retained |
|---|---|---|
| `<base>/availability` | `online` / `offline` (last will) | yes |
| `<base>/status` | `idle` / `working` / `waiting` / `done` | yes |
| `<base>/status/attributes` | JSON: `project`, `text`, `session`, `time`, `duration_min`, `title`, `message` | yes |
| `<base>/last_message` | text | yes |
| `<base>/event` | JSON like the attributes plus `event_type` (`waiting` / `done`) | no |
| `<base>/notifications`, `<base>/notify_waiting`, `<base>/notify_done` | `ON` / `OFF` | yes |
| `<base>/done_after_min` | minutes | yes |
| `<base>/<switch or done_after_min>/set` | commands to the program (`ON`/`OFF`, number) | – |

## Command line

```
claude-notify-mqtt.exe                       tray program
claude-notify-mqtt.exe hook <prompt|notification|stop>   used by Claude Code (reads hook JSON from stdin)
claude-notify-mqtt.exe install-hooks [settings.json]
claude-notify-mqtt.exe uninstall-hooks [settings.json]
claude-notify-mqtt.exe quit                  stop the running tray program cleanly
```

The hooks use the exec form (`command` = path of the exe, `args` = `["hook","stop"]`, …), so no shell is involved. This needs a recent Claude Code; tested with 2.1.330.

## Platforms

Windows 10/11 for now. macOS/Linux are planned, both a tray version and a "hook-only" mode without a background program.

## Development

```powershell
cargo test --bin claude-notify-mqtt          # unit tests
cargo run --example testbroker               # local test broker on 127.0.0.1:18830 (test/test123), prints every message
cargo run --example mqttpub -- <topic> <payload>   # simulate Home Assistant commands
```

Environment variables for a separate test instance:
- `CLAUDE_NOTIFY_INSTANCE=test`: own pipe, mutex and topics.
- `CLAUDE_NOTIFY_DIR=<dir>`: own config file.
- `CLAUDE_NOTIFY_LANG=en|de`: force the UI language.

For screenshots (no input, no focus change):
- `CLAUDE_NOTIFY_DEVMENU=x,y[,n]` shows the menu.
- `CLAUDE_NOTIFY_DEVSETTINGS=1` shows the settings window.
- `CLAUDE_NOTIFY_PCNAME=MyPC` sets a neutral PC name.

## License

MIT. This is a community project, not affiliated with Anthropic.

---

<a id="deutsch"></a>
## Deutsch

![Menü](docs/menu-de.png)

Push aufs Handy, wenn **Claude Code fertig ist** oder **auf deine Eingabe wartet**, über **MQTT** und **Home Assistant**. Das Programm ist ein kleines Taskleisten-Programm für Windows: eine einzige exe, Oberfläche auf Deutsch.

**Installation**
1. Die exe von [Releases](https://github.com/SkaFUU/claude-notify-mqtt/releases) laden und z. B. nach `%LOCALAPPDATA%\Programs\claude-notify-mqtt\` legen.
2. Hooks eintragen. Dazu in PowerShell im exe-Ordner den Befehl `install-hooks` ausführen, siehe Schritt 2 oben:
   - Vorher wird eine Sicherung angelegt.
   - Bestehende Einträge bleiben erhalten.
   - Die Hooks gelten ab der nächsten Claude-Sitzung: im Terminal, in VS Code und in der Desktop-App, sofern Claude lokal auf diesem PC läuft.
3. exe starten. Im Einstellungsfenster Broker und MQTT-Benutzer eintragen. Das Passwort wird mit Windows DPAPI verschlüsselt gespeichert.
4. Optional im Menü **Mit Windows starten** anhaken.

**In Home Assistant** erscheint das Gerät *Claude Code (&lt;PC&gt;)* automatisch, falls Discovery an ist (Standard):
- Status
- Letzte Meldung
- Ereignis
- die Schalter Benachrichtigungen, Meldung bei wartet und Meldung bei fertig
- die Zahl „fertig ab Minuten“

Die Schalter wirken in beide Richtungen, also im Menü und in HA. Ist alles aus, kommt kein Ereignis, der Status läuft aber weiter. Wird das Programm beendet, steht das Gerät auf „nicht verfügbar“.

**Automatisierung**: Die YAML oben einfügen und `mobile_app_my_phone` sowie `mypc` anpassen. `title` und `message` kommen schon fertig auf Deutsch, z. B. „✅ mein-projekt: fertig“. Die MQTT-Werte selbst sind sprachunabhängig englisch (`waiting` / `done`), damit Automatisierungen in jeder Sprache gleich funktionieren.

**Datenschutz**: Übertragen werden nur der Projektname und der erste Satz von Claudes letzter Antwort, ohne Markdown und Code, Pfade gekürzt auf den Dateinamen, höchstens 120 Zeichen. Keine Prompts, keine Dateiinhalte, keine Pfade, kein Passwort im Klartext.

**Umstieg von „Claude-Melder“ (0.1.0)**:
- Die Einstellungen werden automatisch übernommen.
- `install-hooks` ersetzt die alten Hook-Einträge.
- Das alte HA-Gerät wird beim ersten Verbinden entfernt.
- Die Entitäten und Werte heißen jetzt englisch, also `event.claude_code_<pc>_event` und `waiting`/`done`. Bestehende Automatisierungen deshalb anpassen.
